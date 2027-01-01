//! Changing files so that a crash or power cut does no harm, and keeping other programs out.

use super::{SaveError, clock};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) const LOCK: &str = "lock";
/// The time in UTC, as it's in the names of copies.
pub(super) const COPY_TIME: &str = "%Y-%m-%dT%H-%M-%SZ";

/// Keeps other programs from opening the world until the result is dropped.
pub(super) fn lock(folder: &Path) -> Result<File, SaveError> {
    let path = folder.join(LOCK);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path);
    let file = file.map_err(SaveError::io("Opening", &path))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(SaveError::InUse),
        Err(TryLockError::Error(error)) => Err(SaveError::io("Locking", &path)(error)),
    }
}

/// Puts `bytes` at `path` in one step. After a crash or power cut there's either the old file or
/// the new one, never a mix.
pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    let mut unfinished = OsString::from(path);
    unfinished.push(".tmp");
    let write = || {
        // What a crash left. It could also be a link in a world from someone else, and writing
        // into it would change another file.
        let _ = fs::remove_file(&unfinished);
        let mut file = File::create_new(&unfinished)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        rename(&unfinished, path)
    };
    write().map_err(SaveError::io("Writing", path))
}

/// Renames a file or folder, and returns once the new name is on the disk.
pub(super) fn rename(from: impl AsRef<Path>, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    to.parent().map_or(Ok(()), sync_folder)
}

/// Returns once the names of the files in a folder are on the disk.
pub(super) fn sync_folder(folder: &Path) -> io::Result<()> {
    // Windows can't open folders like this.
    if cfg!(unix) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// An unused path in `folder` to keep a copy at. Its name is `start`, the time and a number.
pub(super) fn unused_path(folder: &Path, start: &str) -> PathBuf {
    let time = clock::now().strftime(COPY_TIME);
    let mut paths = (1..).map(|i| folder.join(format!("{start}-{time}-{i}")));
    let unused = paths.find(|path| !path.exists());
    unused.expect("there's always another number")
}
