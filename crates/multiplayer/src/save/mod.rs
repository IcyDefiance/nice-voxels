//! Saved worlds.
//!
//! A world is a folder. `world.save` holds the whole world at one moment, and is only ever
//! replaced by a newer one. `world.journal` holds what happened since, added to the end about
//! once a second. Every half hour the two are merged into a new `world.save`, and a copy goes into
//! `backups`. A crash at any point leaves files that still load.
//!
//! - [`mod@format`] turns worlds into bytes and back, and trusts nothing it reads.
//! - [`files`] reads and writes a world's files.
//! - [`backups`] decides which backups to keep, and restores them.
//! - `clock` tells the time, which tests can choose.
//! - [`components`] is how mods save data of their own.
//! - [`saver`] writes on a thread of its own, so the server never waits for the disk.
//! - [`worlds`] lists, creates and deletes worlds.

pub mod backups;
mod clock;
pub mod components;
pub mod files;
pub mod format;
pub mod saver;
pub mod worlds;

use std::{
    io,
    path::{Path, PathBuf},
};
use thiserror::Error;

/// Why a world can't be loaded or saved. Its text is for the player.
#[derive(Debug, Error)]
pub enum SaveError {
    /// Reading or writing failed.
    #[error("{doing} failed: {error}")]
    Io { doing: String, error: io::Error },
    /// The file isn't one of ours, or its first bytes are damaged.
    #[error("it isn't a saved world, or it's damaged")]
    NotASave,
    /// Written by a version of the game with another file format.
    #[error(
        "it was saved by {age} version of the game (save format {0}, this is {current})",
        age = if *.0 > format::VERSION { "a newer" } else { "an older" },
        current = format::VERSION
    )]
    Version(u32),
    /// The world's terrain comes from a generator that this program doesn't have.
    #[error("its terrain comes from \"{0}\", which this version of the game doesn't have")]
    UnknownGenerator(String),
    /// The generator with this id makes other terrain than when the world was made.
    #[error("it was made with a version of the game whose \"{0}\" generates different terrain")]
    ChangedGenerator(String),
    /// It has a component with this id, in a version that the game doesn't know yet.
    #[error("its data of \"{0}\" was saved by a newer version of that mod")]
    NewerComponent(String),
    /// It has a component with this id, in a version that the mod no longer converts.
    #[error(
        "its data of \"{0}\" was saved by an older version of that mod, and can't be converted"
    )]
    OlderComponent(String),
    /// The contents make no sense.
    #[error("it's damaged: {0}")]
    Damaged(String),
    /// Something failed after restoring a backup had started to change the world's files.
    #[error(
        "{error}. The world may be only partly restored, so try again.{}",
        kept.as_ref().map_or(String::new(), |k| format!(" As it was before, it's in {}.", k.display()))
    )]
    PartlyRestored {
        /// Where the world is as it was, if there was anything of it.
        kept: Option<PathBuf>,
        error: Box<SaveError>,
    },
    /// Another program has the world open.
    #[error("it's open in another game or server")]
    InUse,
}

impl SaveError {
    /// Adds what failed to an error. `doing` is a word such as "Reading".
    fn io(doing: &str, path: &Path) -> impl FnOnce(io::Error) -> Self {
        let doing = format!("{doing} {}", path.display());
        move |error| SaveError::Io { doing, error }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_whether_the_save_is_older_or_newer() {
        let current = format::VERSION;
        let (older, newer) = (current - 1, current + 1);
        assert_eq!(
            SaveError::Version(older).to_string(),
            format!(
                "it was saved by an older version of the game (save format {older}, this is \
                 {current})"
            )
        );
        assert_eq!(
            SaveError::Version(newer).to_string(),
            format!(
                "it was saved by a newer version of the game (save format {newer}, this is \
                 {current})"
            )
        );
    }
}
