//! Reading and writing the files of one world.

mod open;

use super::{
    SaveError, backups, clock,
    disk::replace,
    format::{self, Batch, Save},
};
use bevy::log::warn;
use jiff::{SignedDuration, Timestamp};
use nice_voxels_world::{ChunkSource, EditCommand, replay};
pub use open::{Loaded, open};
pub(super) use open::{current_journal, read_header};
use rayon::ThreadPoolBuilder;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    path::PathBuf,
    time::Duration,
};
use uuid::Uuid;

pub(crate) const SAVE: &str = "world.save";
pub(crate) const JOURNAL: &str = "world.journal";
/// How large the journal gets before it's merged early. Loading reads all of it, and machines that
/// change all the time can fill hundreds of MiB in half an hour.
const MAX_JOURNAL: u64 = 64 << 20;

/// Time between merging the journal into the save, which also makes a backup.
pub const MERGE_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// An open journal that continues the current save.
struct Journal {
    file: File,
    /// Where the last complete batch ends.
    end: u64,
}

impl Journal {
    /// Adds a batch, and returns once it's on the disk. After a failure, the next call overwrites
    /// whatever was written.
    fn add(&mut self, batch: &Batch) -> io::Result<()> {
        let bytes = format::write_batch(batch);
        self.file.set_len(self.end)?;
        self.file.seek(SeekFrom::Start(self.end))?;
        self.file.write_all(&bytes)?;
        self.file.sync_data()?;
        self.end += bytes.len() as u64;
        Ok(())
    }
}

/// The files of a world that this program has open.
pub struct WorldFiles {
    folder: PathBuf,
    /// Keeps other programs out for as long as it exists.
    _lock: File,
    terrain: Box<dyn ChunkSource>,
    /// The world as last merged, with the owner's latest position and the latest components.
    save: Save,
    /// Edits in the journal that aren't in `save` yet.
    journaled: Vec<EditCommand>,
    /// Whether the journal holds anything that `world.save` doesn't.
    unmerged: bool,
    /// Whether the last save still needs a backup.
    backup_due: bool,
    /// Missing if it has yet to be started, for example because the disk was full.
    journal: Option<Journal>,
}

impl WorldFiles {
    /// Adds what happened to the journal, and returns once it's on the disk.
    pub fn write(&mut self, batch: &Batch) -> Result<(), SaveError> {
        let path = self.folder.join(JOURNAL);
        let journal = match &mut self.journal {
            Some(journal) => journal,
            None => self.start_journal()?,
        };
        journal
            .add(batch)
            .map_err(SaveError::io("Writing", &path))?;
        self.journaled.extend(&batch.edits);
        self.save.owner = batch.owner.or(self.save.owner);
        format::apply_changes(&mut self.save.components, &batch.components);
        self.unmerged = true;
        Ok(())
    }

    /// How long until [`merge`](Self::merge) should be called. `None` if there's nothing to do.
    pub fn time_to_merge(&self) -> Option<Duration> {
        if self.backup_due {
            return Some(Duration::ZERO);
        }

        self.time_to_save()
    }

    /// How long until a new save is due. `None` if there's nothing new.
    fn time_to_save(&self) -> Option<Duration> {
        if !self.unmerged {
            return None;
        }
        if self.journal_is_full() {
            return Some(Duration::ZERO);
        }

        let age = clock::now().duration_since(self.saved_at());
        // A save from the future means that the clock was wrong, then or now.
        if age < SignedDuration::ZERO {
            return Some(Duration::ZERO);
        }
        Some(MERGE_INTERVAL.saturating_sub(age.unsigned_abs()))
    }

    fn journal_is_full(&self) -> bool {
        self.journal.as_ref().is_some_and(|j| j.end > MAX_JOURNAL)
    }

    /// Whether the last backup is from less than half an hour ago.
    fn has_recent_backup(&self) -> bool {
        backups::half_hours(&self.folder)
            .first()
            .is_some_and(|last| {
                let age = clock::now().duration_since(last.time);
                age >= SignedDuration::ZERO && age.unsigned_abs() < MERGE_INTERVAL
            })
    }

    fn saved_at(&self) -> Timestamp {
        Timestamp::from_second(self.save.header.saved_at).unwrap_or(Timestamp::MIN)
    }

    /// Merges the journal into a new save, and backs it up. If that's only because the journal got
    /// large, it makes no second backup within half an hour. After a failure, the next call goes on
    /// where this one stopped.
    ///
    /// The order matters: once the new save is there, the old journal is set aside when loading,
    /// as it continues another one.
    pub fn merge(&mut self) -> Result<(), SaveError> {
        // If only the backup failed, the save can wait for its time.
        if !self.backup_due || self.time_to_save() == Some(Duration::ZERO) {
            let early = self.journal_is_full();
            self.write_save()?;
            self.backup_due |= !early || !self.has_recent_backup();
        }
        if self.journal.is_none() {
            self.start_journal()?;
        }
        if !self.backup_due {
            return Ok(());
        }

        // Named after the save's own time, so that trying again doesn't make more of them.
        backups::add(&self.folder, self.saved_at())?;
        self.backup_due = false;
        Ok(())
    }

    /// Writes a new save with everything in the journal, which is no longer used after that.
    fn write_save(&mut self) -> Result<(), SaveError> {
        // The game is running, so leave most threads to it.
        let threads = (rayon::current_num_threads() / 4).max(1);
        let pool = ThreadPoolBuilder::new().num_threads(threads).build();
        let pool = pool.map_err(|error| SaveError::Io {
            doing: "Starting threads for saving".into(),
            error: io::Error::other(error),
        })?;

        pool.install(|| replay(&*self.terrain, &mut self.save.chunks, &self.journaled))
            .map_err(|e| SaveError::Damaged(e.to_string()))?;
        self.journaled.clear();

        let old_header = self.save.header.clone();
        self.save.header.id = Uuid::new_v4();
        self.save.header.saved_at = clock::now().as_second();
        let path = self.folder.join(SAVE);
        let bytes = format::write_save(&self.save);
        if let Err(error) = replace(&path, &bytes) {
            // It may have failed after the new save got its name, and then the old journal is over.
            let replaced = fs::read(&path).is_ok_and(|saved| saved == bytes);
            if !replaced {
                self.save.header = old_header;
                return Err(error);
            }
            warn!("The new save may not be on the disk yet: {error}");
        }

        // It would be set aside when loading, so nothing more may go in it.
        self.journal = None;
        self.unmerged = false;
        Ok(())
    }

    /// Replaces the journal with an empty one that continues the current save.
    fn start_journal(&mut self) -> Result<&mut Journal, SaveError> {
        let path = self.folder.join(JOURNAL);
        let bytes = format::start_journal(self.save.header.id);
        replace(&path, &bytes)?;
        let file = OpenOptions::new().write(true).open(&path);
        Ok(self.journal.insert(Journal {
            file: file.map_err(SaveError::io("Opening", &path))?,
            end: bytes.len() as u64,
        }))
    }
}

#[cfg(test)]
mod tests;
