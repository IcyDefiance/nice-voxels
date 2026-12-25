//! Saved worlds.
//!
//! A world is a folder. `world.save` holds the whole world at one moment, and is only ever
//! replaced by a newer one. `world.journal` holds the edits made since, added to the end about
//! once a second. Every half hour the two are merged into a new `world.save`, and a copy goes into
//! `backups`. A crash at any point leaves files that still load.
//!
//! - [`mod@format`] turns worlds into bytes and back, and trusts nothing it reads.
//! - `old` converts what older versions of the game wrote.
//! - [`files`] reads and writes a world's files.
//! - [`backups`] decides which backups to keep.
//! - [`saver`] writes on a thread of its own, so the server never waits for the disk.
//! - [`worlds`] lists, creates and deletes worlds.

pub mod backups;
pub mod files;
pub mod format;
mod old;
pub mod saver;
pub mod worlds;

use std::{fmt, io, path::Path};

use nice_voxels_world::MAX_MATERIALS;

/// Why a world can't be loaded or saved. Its text is for the player.
#[derive(Debug)]
pub enum SaveError {
    /// Reading or writing failed.
    Io { doing: String, error: io::Error },
    /// The file isn't one of ours, or its first bytes are damaged.
    NotASave,
    /// Written by a version of the game with another file format.
    Version(u32),
    /// The world's terrain comes from a generator that this program doesn't have.
    UnknownGenerator(String),
    /// The generator with this id makes other terrain than when the world was made.
    ChangedGenerator(String),
    /// With the materials of all plugins, the world would have more than are allowed.
    TooManyMaterials,
    /// The contents make no sense.
    Damaged(String),
    /// Another program has the world open.
    InUse,
}

impl SaveError {
    fn io(doing: &str, path: &Path) -> impl FnOnce(io::Error) -> Self {
        let doing = format!("{doing} {}", path.display());
        move |error| SaveError::Io { doing, error }
    }
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Io { doing, error } => write!(f, "{doing} failed: {error}"),
            SaveError::NotASave => write!(f, "it isn't a saved world, or it's damaged"),
            SaveError::Version(v) if *v > format::VERSION => write!(
                f,
                "it was saved by a newer version of the game (save format {v}, this is {})",
                format::VERSION
            ),
            SaveError::Version(v) => write!(
                f,
                "it was saved by an older version of the game (save format {v}, this is {})",
                format::VERSION
            ),
            SaveError::UnknownGenerator(id) => write!(
                f,
                "its terrain comes from \"{id}\", which this version of the game doesn't have"
            ),
            SaveError::ChangedGenerator(id) => write!(
                f,
                "it was made with a version of the game whose \"{id}\" generates different terrain"
            ),
            SaveError::TooManyMaterials => write!(
                f,
                "it has no room for the game's new materials: a world can have {MAX_MATERIALS}, \
                 including those of mods that are gone"
            ),
            SaveError::Damaged(what) => write!(f, "it's damaged: {what}"),
            SaveError::InUse => write!(f, "it's open in another game or server"),
        }
    }
}

impl std::error::Error for SaveError {}
