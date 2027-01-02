//! The server's world, and saving it.

use super::ServerConfig;
use crate::{
    protocol::{PlayerId, PlayerPose, WorldStart},
    save::{
        SaveError, backups,
        components::{LoadedComponents, SavedTypes},
        files::{JOURNAL, Loaded, SAVE},
        format::{Batch, ComponentChanges},
        saver::{Problem, Saver},
    },
};
use bevy::prelude::*;
use nice_voxels_world::{EditCommand, EditedWorld, Registry};
use std::{path::Path, sync::Arc};

/// Says why a world can't be loaded, and what the player could do about it.
fn cant_load(folder: &Path, error: &SaveError) -> String {
    let backups = folder.join(backups::FOLDER);
    let hint = match error {
        SaveError::NotASave | SaveError::Damaged(_) if !backups::list(folder).is_empty() => {
            format!(
                " Its backups are in {}. To go back to one, use the game's list of worlds. Or move \
                 {SAVE} and {JOURNAL} away, and copy the backup to {SAVE}.",
                backups.display()
            )
        }
        _ => String::new(),
    };
    format!(
        "The world in {} can't be loaded: {error}.{hint}",
        folder.display()
    )
}

/// The world everyone plays in.
#[derive(Resource)]
pub struct ServerWorld {
    /// For reading. [`apply`](Self::apply) changes it, as only that saves the change.
    pub world: Arc<EditedWorld>,
    /// Has the materials that the numbers in `world` stand for.
    pub registry: Arc<Registry>,
    seed: u64,
    relief: f32,
    /// The id and fingerprint of the generator that made the terrain.
    generator: String,
    fingerprint: u64,
    /// The number the next edit gets.
    next_edit: u64,
    /// Where the player in this process is, or was when the world was last played.
    pub(super) owner: Option<PlayerPose>,
    saved_owner: Option<PlayerPose>,
    /// Missing if the world isn't saved.
    saver: Option<Saver>,
    /// What happened since the last [`save`](Self::save).
    unsaved: Batch,
    /// Something about the world's files that the player should know.
    notice: Option<String>,
}

impl ServerWorld {
    /// Loads the world with what mods saved in it, or makes a new one if it isn't to be saved.
    pub(super) fn open(
        config: &ServerConfig,
        registry: Arc<Registry>,
        types: &SavedTypes,
    ) -> Result<(Self, LoadedComponents), String> {
        let (saver, loaded) = match &config.saved_world {
            Some(folder) => {
                let (saver, loaded) =
                    Saver::open(folder, &registry, types).map_err(|e| cant_load(folder, &e))?;
                (Some(saver), loaded)
            }
            None => {
                let (seed, relief) = (config.seed, config.relief);
                let generator = registry.default_generator();
                let loaded = Loaded {
                    world: EditedWorld::new(generator.build(seed, relief, registry.materials())),
                    seed,
                    relief,
                    generator: generator.id().into(),
                    fingerprint: generator.fingerprint(),
                    owner: None,
                    components: LoadedComponents::default(),
                    notice: None,
                };
                (None, loaded)
            }
        };

        let server = Self {
            world: Arc::new(loaded.world),
            registry,
            seed: loaded.seed,
            relief: loaded.relief,
            generator: loaded.generator,
            fingerprint: loaded.fingerprint,
            next_edit: 0,
            owner: loaded.owner,
            saved_owner: loaded.owner,
            saver,
            unsaved: Batch::default(),
            notice: loaded.notice,
        };
        Ok((server, loaded.components))
    }

    /// Describes the world to `player`, who joins it now and is sent this many edited `chunks`.
    pub(super) fn describe(
        &self,
        player: PlayerId,
        start: PlayerPose,
        flying: bool,
        chunks: usize,
    ) -> WorldStart {
        WorldStart {
            player,
            seed: self.seed,
            relief: self.relief,
            generator: self.generator.clone(),
            fingerprint: self.fingerprint,
            materials: self.registry.materials().fingerprint(),
            start,
            flying,
            chunks: chunks as u32,
            next_edit: self.next_edit,
        }
    }

    /// Applies an edit, which is saved within about a second. Returns its number, or `None` if it
    /// changed nothing.
    pub fn apply(&mut self, command: &EditCommand) -> Option<u64> {
        if self.world.apply(command).is_empty() {
            return None;
        }

        if self.is_saved() {
            self.unsaved.edits.push(*command);
        }

        let number = self.next_edit;
        self.next_edit += 1;
        Some(number)
    }

    pub(super) fn is_saved(&self) -> bool {
        self.saver.is_some()
    }

    /// Starts saving everything that happened since the last call, with these changes to components.
    pub(super) fn save(&mut self, components: ComponentChanges) {
        let batch = Batch {
            components,
            ..std::mem::take(&mut self.unsaved)
        };
        if let Some(saver) = &self.saver
            && batch != Batch::default()
        {
            saver.save(batch);
        }
    }

    /// Says at any time whether saving works. `None` if the world isn't saved.
    pub(super) fn save_problem(&self) -> Option<Problem> {
        self.saver.as_ref().map(Saver::problem)
    }

    /// Something about the world's files that the player should know.
    pub(super) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Lets the next [`save`](Self::save) include where the owner is, if they moved.
    pub(super) fn save_owner(&mut self) {
        if self.saved_owner != self.owner {
            self.unsaved.owner = self.owner;
            self.saved_owner = self.owner;
        }
    }

    /// Waits until everything from [`save`](Self::save) is written, and lets go of the files.
    pub(super) fn finish_saving(&mut self) -> Result<(), String> {
        self.saver.take().map_or(Ok(()), Saver::finish)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_damaged_worlds_backups_are_only_mentioned_if_there_are_any() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join(backups::FOLDER);
        fs::create_dir(&folder).unwrap();
        let mentioned =
            || cant_load(temp.path(), &SaveError::NotASave).contains(folder.to_str().unwrap());
        assert!(!mentioned());
        fs::write(folder.join("2026-03-02T12-00-00Z.save"), "").unwrap();
        assert!(mentioned());
    }
}
