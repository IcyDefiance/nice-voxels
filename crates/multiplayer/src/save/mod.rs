//! Saved worlds.
//!
//! A world is a folder. `world.save` holds the whole world at one moment, and is only ever
//! replaced by a newer one. `world.journal` holds the edits made since, added to the end about
//! once a second. Every half hour the two are merged into a new `world.save`, and a copy goes into
//! `backups`. A crash at any point leaves files that still load.
//!
//! - [`mod@format`] turns worlds into bytes and back, and trusts nothing it reads.
//! - [`files`] reads and writes a world's files.
//! - [`backups`] decides which backups to keep.
//! - [`saver`] writes on a thread of its own, so the server never waits for the disk.
//! - [`worlds`] lists, creates and deletes worlds.

pub mod backups;
pub mod files;
pub mod format;
pub mod saver;
pub mod worlds;

use std::{fmt, io, path::Path};

/// Why a world can't be loaded or saved. Its text is for the player.
#[derive(Debug)]
pub enum SaveError {
    /// Reading or writing failed.
    Io { doing: String, error: io::Error },
    /// The file isn't one of ours, or its first bytes are damaged.
    NotASave,
    /// Written by a version of the game with another file format.
    Version(u32),
    /// The world's terrain comes from another version of the terrain generator.
    Generator,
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
            SaveError::Generator => write!(
                f,
                "it was made with a version of the game that generates different terrain"
            ),
            SaveError::Damaged(what) => write!(f, "it's damaged: {what}"),
            SaveError::InUse => write!(f, "it's open in another game or server"),
        }
    }
}

impl std::error::Error for SaveError {}
