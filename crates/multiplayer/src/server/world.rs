//! The server's world, and saving it.

use super::ServerConfig;
use crate::{
    protocol::PlayerPose,
    save::{
        SaveError, backups,
        files::{JOURNAL, Loaded, SAVE},
        saver::{Problem, Saver},
    },
};
use bevy::prelude::*;
use nice_voxels_world::{ChunkSource, EditCommand, EditedWorld, Registry};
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
                let fingerprint = generator.fingerprint().map_err(|e| e.to_string())?;
                let loaded = Loaded {
                    world: EditedWorld::new(generator.build(seed, relief, registry.materials())),
                    seed,
                    relief,
                    generator: generator.id().into(),
                    fingerprint,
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

    /// Applies an edit and saves it. Returns its number, or `None` if it changed nothing or the terrain
    /// failed.
    pub fn apply(&mut self, command: &EditCommand) -> Option<u64> {
        if self.world.apply(command).is_empty() {
            return None;
        }
        // Not before, as this edit may be what it failed at.
        if self.world.failure().is_some() {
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

    /// Whether what happens in the world is saved.
    pub(super) fn is_saved(&self) -> bool {
        self.saver.is_some()
    }

    /// Saves where the owner is, if they moved. After the terrain failed they may have been moved out of
    /// ground that isn't there, so this no longer does anything.
    pub(super) fn save_owner(&mut self) {
        if self.world.failure().is_some() {
            return;
        }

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
    use crate::save::{
        format::tests::{Failed, base, pose, registry},
        worlds::Worlds,
    };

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

    #[test]
    fn the_owner_isnt_saved_after_the_terrain_failed() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let config = ServerConfig {
            saved_world: Some(worlds.create("Test", 1, 30.0).unwrap()),
            ..ServerConfig::new(base)
        };

        let mut server = ServerWorld::open(&config, registry()).unwrap();
        server.owner = Some(pose(1.0));
        server.save_owner();
        server.world = Arc::new(EditedWorld::new(Failed));
        server.owner = Some(pose(2.0));
        server.finish_saving().unwrap();

        let server = ServerWorld::open(&config, registry()).unwrap();
        assert_eq!(server.owner, Some(pose(1.0)));
    }
}
