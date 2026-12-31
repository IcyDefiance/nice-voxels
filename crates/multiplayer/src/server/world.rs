//! The server's world, and saving it.

use std::{path::Path, sync::Arc};

use bevy::prelude::*;
use nice_voxels_world::{EditCommand, EditedWorld, Registry};

use super::ServerConfig;
use crate::{
    protocol::PlayerPose,
    save::{
        SaveError, backups,
        files::{JOURNAL, Loaded, SAVE},
        saver::{Problem, Saver},
    },
};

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
    pub(super) seed: u64,
    pub(super) relief: f32,
    /// The id and fingerprint of the generator that made the terrain.
    pub(super) generator: String,
    pub(super) fingerprint: u64,
    /// The number the next edit gets.
    pub(super) next_edit: u64,
    /// Where the player in this process is, or was when the world was last played.
    pub(super) owner: Option<PlayerPose>,
    saved_owner: Option<PlayerPose>,
    /// Missing if the world isn't saved.
    saver: Option<Saver>,
    /// Something about the world's files that the player should know.
    notice: Option<String>,
}

impl ServerWorld {
    /// Loads the world, or makes a new one if it isn't to be saved.
    pub(super) fn open(config: &ServerConfig, registry: Arc<Registry>) -> Result<Self, String> {
        let (saver, loaded) = match &config.saved_world {
            Some(folder) => {
                let (saver, loaded) =
                    Saver::open(folder, &registry).map_err(|e| cant_load(folder, &e))?;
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
                    notice: None,
                };
                (None, loaded)
            }
        };

        Ok(Self {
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
            notice: loaded.notice,
        })
    }

    /// Applies an edit and saves it. Returns its number, or `None` if it changed nothing.
    pub fn apply(&mut self, command: &EditCommand) -> Option<u64> {
        if self.world.apply(command).is_empty() {
            return None;
        }

        if let Some(saver) = &self.saver {
            saver.edit(*command);
        }

        let number = self.next_edit;
        self.next_edit += 1;
        Some(number)
    }

    /// Says at any time whether saving works. `None` if the world isn't saved.
    pub(super) fn save_problem(&self) -> Option<Problem> {
        self.saver.as_ref().map(Saver::problem)
    }

    /// Something about the world's files that the player should know.
    pub(super) fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Saves where the owner is, if they moved.
    pub(super) fn save_owner(&mut self) {
        if let Some(owner) = self.owner
            && let Some(saver) = &self.saver
            && self.saved_owner != self.owner
        {
            saver.owner(owner);
            self.saved_owner = self.owner;
        }
    }

    /// Saves everything that isn't yet, and lets go of the files.
    pub(super) fn finish_saving(&mut self) -> Result<(), String> {
        self.save_owner();
        self.saver.take().map_or(Ok(()), Saver::finish)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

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
