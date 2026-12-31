//! Earlier versions of a world, and going back to them.
//!
//! # Kinds of backups
//!
//! They're all in the folder `backups` of a world, and named after the time in UTC:
//!
//! - `<time>.save` is a copy of the save for each half hour of play. It's made right after the
//!   journal was merged into the save, so it needs no journal. Old ones are deleted.
//! - `materials-<time>-<n>/` has the save and journal from before the game's materials changed.
//! - `replaced-<time>-<n>/` has the save and journal from before a backup was restored.
//!
//! The game never deletes the folders by itself, as each may be the only copy of something. The
//! player can delete any backup.
//!
//! # Restoring
//!
//! 1. Lock the world, so that nobody has it open.
//! 2. Read the backup and check it.
//! 3. Copy the world's save and journal to a `replaced-` folder. It's called `.tmp` until it's
//!    complete, and [`list`] leaves those out.
//! 4. Move files that can't be read to that folder too. A failing disk may be why someone restores
//!    a backup.
//! 5. Replace the save, and then replace or remove the journal.
//!
//! This only reads the backup, so it can be restored again. Restoring the `replaced-` one undoes
//! it.
//!
//! # If it fails
//!
//! Up to step 3, the world is as it was. After an error, the unfinished folder is deleted, but a
//! crash leaves it behind.
//!
//! From step 4 on, the world may be partly restored, but everything it had is in the `replaced-`
//! folder, and restoring again works. An error says so with [`SaveError::PartlyRestored`]. A crash
//! can leave the world in two ways:
//!
//! - Without a save, if that had to be moved. The world can't be opened, but still be restored.
//! - With the new save and the old journal. A journal names the save it continues, so opening the
//!   world sets this one aside, unless it does continue the new save. Then nothing was restored
//!   yet. If the backup has a journal of its own, its edits are missing.
//!
//! Checksums find damaged backups, but not files that someone made to look valid. Those may be
//! restored and then refuse to open.

use super::{
    SaveError, clock,
    files::{self, JOURNAL, SAVE, rename, replace},
    format::{self, Header},
};
use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use nice_voxels_world::Registry;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

/// The folder of backups in a world's folder.
pub const FOLDER: &str = "backups";
/// The most recent backups are all kept.
const KEEP_NEWEST: usize = 20;
/// The last backup is kept of this many days, counting only days that have any.
const KEEP_DAYS: usize = 7;
/// The time in UTC, so that names sort by time even when clocks change.
const NAME: &str = "%Y-%m-%dT%H-%M-%SZ.save";
/// The time in the name of a copy that's a folder.
const FOLDER_TIME: &str = "%Y-%m-%dT%H-%M-%SZ";

/// Why a backup was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Another half hour of play was over.
    HalfHour,
    /// The game's materials had changed, so the world's were about to.
    MaterialsChanged,
    /// Another backup was about to replace the world.
    Restoring,
}

impl Reason {
    /// How the names of folders with such a backup start. `None` if it's a single file.
    fn label(self) -> Option<&'static str> {
        match self {
            Reason::HalfHour => None,
            Reason::MaterialsChanged => Some("materials"),
            Reason::Restoring => Some("replaced"),
        }
    }
}

/// What's in a backup.
struct Contents {
    header: Header,
    /// The bytes of the save.
    save: Vec<u8>,
    /// The bytes of the journal, if there is one that continues the save.
    journal: Option<Vec<u8>>,
}

/// An earlier version of a world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub time: Timestamp,
    pub reason: Reason,
    /// A save, or a folder with a save and its journal.
    path: PathBuf,
}

impl Backup {
    /// The backup at `path`, if it's named like one.
    fn at(path: PathBuf) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let (time, reason) = match parse(name, NAME) {
            Some(time) => (time, Reason::HalfHour),
            None => parse_folder(name)?,
        };
        Some(Self { time, reason, path })
    }

    /// When it was made, in local time. Has seconds, as a world may be restored twice in a minute.
    pub fn time_text(&self) -> String {
        local_time(self.time, "%Y-%m-%d %H:%M:%S")
    }

    fn save(&self) -> PathBuf {
        match self.reason {
            Reason::HalfHour => self.path.clone(),
            Reason::MaterialsChanged | Reason::Restoring => self.path.join(SAVE),
        }
    }

    /// Reads only the start of the save, so the rest may still turn out to be damaged.
    pub(super) fn read_header(&self, registry: &Registry) -> Result<Header, SaveError> {
        files::read_header(&self.save(), registry)
    }

    /// Reads all of it. Fails if checksums show that it's damaged.
    fn read(&self, registry: &Registry) -> Result<Contents, SaveError> {
        let path = self.save();
        let save = fs::read(&path).map_err(SaveError::io("Reading", &path))?;
        let header = format::read_save(&save, registry)?.header;

        let journal = match self.reason {
            Reason::HalfHour => None,
            Reason::MaterialsChanged | Reason::Restoring => {
                files::current_journal(&self.path, header.id)?
            }
        };

        Ok(Contents {
            header,
            save,
            journal,
        })
    }
}

/// A time for the player to read, in their time zone.
pub(super) fn local_time(time: Timestamp, format: &str) -> String {
    let local = TimeZone::system().to_datetime(time);
    local.strftime(format).to_string()
}

/// Backs up a world's save, which was made at `time`. Then deletes the backups that aren't worth
/// keeping.
pub(super) fn add(world: &Path, time: Timestamp) -> Result<(), SaveError> {
    let folder = world.join(FOLDER);
    fs::create_dir_all(&folder).map_err(SaveError::io("Creating", &folder))?;

    // A real copy: a hard link would change as well when someone writes into the save, as
    // restoring a backup by hand does.
    let save = world.join(SAVE);
    let bytes = fs::read(&save).map_err(SaveError::io("Reading", &save))?;
    replace(&path(world, time), &bytes)?;

    for backup in outdated(half_hours(world)) {
        let path = &backup.path;
        fs::remove_file(path).map_err(SaveError::io("Deleting", path))?;
    }

    Ok(())
}

/// Copies those of `files` that exist into a folder of their own. It's never deleted. Returns where
/// it is.
pub(super) fn keep_original(
    world: &Path,
    files: &[&str],
    reason: Reason,
) -> Result<PathBuf, SaveError> {
    let label = reason.label().expect("this kind of backup is a folder");
    let time = clock::now().strftime(FOLDER_TIME);
    let mut names = (1..).map(|i| world.join(FOLDER).join(format!("{label}-{time}-{i}")));
    let kept = names.find(|path| !path.exists());
    let kept = kept.expect("there's always another number");

    // Gets its name once it's complete.
    let unfinished = kept.with_extension("tmp");
    let copied = copy_files(world, files, &unfinished)
        .and_then(|()| rename(&unfinished, &kept).map_err(SaveError::io("Writing", &kept)));
    if let Err(error) = copied {
        // It would only take up space, which may be what's missing.
        let _ = fs::remove_dir_all(&unfinished);
        return Err(error);
    }

    Ok(kept)
}

/// Copies those of `files` that exist from one folder to another, which is made if there is none.
fn copy_files(from: &Path, files: &[&str], to: &Path) -> Result<(), SaveError> {
    fs::create_dir_all(to).map_err(SaveError::io("Creating", to))?;

    for name in files {
        let path = from.join(name);
        if path.exists() {
            let bytes = fs::read(&path).map_err(SaveError::io("Reading", &path))?;
            replace(&to.join(name), &bytes)?;
        }
    }

    Ok(())
}

/// Puts a backup in place of the world, which is kept as another backup first. Returns the header
/// of the restored save.
///
/// Refuses if the world is open, or if checksums show that the backup is damaged. Doesn't check
/// everything that opening a world does. Nothing has changed after an error, except after
/// [`SaveError::PartlyRestored`].
pub(super) fn restore(
    world: &Path,
    backup: &Backup,
    registry: &Registry,
) -> Result<Header, SaveError> {
    let _lock = files::lock(world)?;
    let contents = backup.read(registry)?;

    // The disk may be why a backup is needed, so a file that can't be read mustn't be in the way.
    let current = [SAVE, JOURNAL].into_iter();
    let current = current.filter(|name| world.join(name).exists());
    let (readable, unreadable): (Vec<_>, Vec<_>) =
        current.partition(|name| fs::read(world.join(name)).is_ok());
    let kept = if readable.is_empty() && unreadable.is_empty() {
        None
    } else {
        Some(keep_original(world, &readable, Reason::Restoring)?)
    };

    let replaced = replace_world(world, &unreadable, kept.as_deref(), &contents);
    replaced.map_err(|error| SaveError::PartlyRestored {
        kept,
        error: error.into(),
    })?;
    Ok(contents.header)
}

/// Moves the `unreadable` files to the folder `kept`, and then writes those of a backup.
fn replace_world(
    world: &Path,
    unreadable: &[&str],
    kept: Option<&Path>,
    contents: &Contents,
) -> Result<(), SaveError> {
    for name in unreadable {
        let from = world.join(name);
        let kept = kept.expect("there's a folder if there are files");
        rename(&from, &kept.join(name)).map_err(SaveError::io("Moving", &from))?;
    }

    replace(&world.join(SAVE), &contents.save)?;
    // The newest backup is often the same as the save, so the world's journal would continue it.
    let current_journal = world.join(JOURNAL);
    match &contents.journal {
        Some(journal) => replace(&current_journal, journal),
        None => remove(&current_journal),
    }
}

/// Deletes a backup for good. Refuses if the world is open.
pub(super) fn delete(world: &Path, backup: &Backup) -> Result<(), SaveError> {
    let _lock = files::lock(world)?;
    let path = &backup.path;
    let deleted = match backup.reason {
        Reason::HalfHour => fs::remove_file(path),
        Reason::MaterialsChanged | Reason::Restoring => fs::remove_dir_all(path),
    };
    deleted.map_err(SaveError::io("Deleting", path))
}

/// Deletes a file if it's there, and returns once that's on the disk.
fn remove(path: &Path) -> Result<(), SaveError> {
    let removed = match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(()) => path.parent().map_or(Ok(()), files::sync_folder),
    };
    removed.map_err(SaveError::io("Deleting", path))
}

/// Where a world's backup from this time is.
pub(super) fn path(world: &Path, time: Timestamp) -> PathBuf {
    world.join(FOLDER).join(time.strftime(NAME).to_string())
}

/// A world's backups, newest first. Leaves out files that aren't named like one.
pub fn list(world: &Path) -> Vec<Backup> {
    let Ok(entries) = fs::read_dir(world.join(FOLDER)) else {
        return Vec::new();
    };
    let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
    let mut backups: Vec<_> = paths.filter_map(Backup::at).collect();
    backups.sort_unstable_by(|a, b| (b.time, &b.path).cmp(&(a.time, &a.path)));
    backups
}

/// The backups for each half hour of play, newest first.
pub(super) fn half_hours(world: &Path) -> Vec<Backup> {
    let mut backups = list(world);
    backups.retain(|backup| backup.reason == Reason::HalfHour);
    backups
}

/// The time in a name with this format.
fn parse(name: &str, format: &str) -> Option<Timestamp> {
    let time = DateTime::strptime(format, name).ok()?;
    TimeZone::UTC.to_timestamp(time).ok()
}

/// When and why the backup in a folder with this name was made.
fn parse_folder(name: &str) -> Option<(Timestamp, Reason)> {
    let (label, rest) = name.split_once('-')?;
    let reason = [Reason::MaterialsChanged, Reason::Restoring]
        .into_iter()
        .find(|reason| reason.label() == Some(label))?;
    let (time, number) = rest.rsplit_once('-')?;
    // An unfinished one ends with `.tmp` instead.
    number.parse::<u32>().ok()?;
    Some((parse(time, FOLDER_TIME)?, reason))
}

/// Which of these backups, sorted from new to old, to delete: all but the newest, and the last of
/// each of the most recent days.
fn outdated(backups: Vec<Backup>) -> Vec<Backup> {
    let zone = TimeZone::system();
    let mut days = HashSet::new();
    let mut outdated = Vec::new();

    for (index, backup) in backups.into_iter().enumerate() {
        let last_of_day = days.insert(zone.to_datetime(backup.time).date());

        if index >= KEEP_NEWEST && !(last_of_day && days.len() <= KEEP_DAYS) {
            outdated.push(backup);
        }
    }

    outdated
}

#[cfg(test)]
mod tests {
    use jiff::ToSpan;

    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    /// This time in the computer's time zone.
    fn local(text: &str) -> Timestamp {
        let time: DateTime = text.parse().unwrap();
        TimeZone::system().to_timestamp(time).unwrap()
    }

    /// When the outdated ones of backups from these times were made, which go from old to new.
    fn outdated_times(times: &[Timestamp]) -> Vec<Timestamp> {
        let backups = times.iter().rev().map(|&time| Backup {
            time,
            reason: Reason::HalfHour,
            path: PathBuf::new(),
        });
        let outdated = outdated(backups.collect()).into_iter();
        outdated.map(|backup| backup.time).collect()
    }

    #[test]
    fn names_can_be_read_back() {
        let time = at("2026-12-23T21:30:05Z");
        let name = time.strftime(NAME).to_string();
        assert_eq!(name, "2026-12-23T21-30-05Z.save");
        assert_eq!(parse(&name, NAME), Some(time));

        let folder = |name: &str| Backup::at(name.into()).map(|b| (b.time, b.reason));
        let name = "replaced-2026-12-23T21-30-05Z-12";
        assert_eq!(folder(name), Some((time, Reason::Restoring)));
        let name = "materials-2026-12-23T21-30-05Z-1";
        assert_eq!(folder(name), Some((time, Reason::MaterialsChanged)));

        for other in [
            "notes.txt",
            "2026-12-23T21-30-05Z.tmp",
            "my copy.save",
            "",
            "replaced-2026-12-23T21-30-05Z-1.tmp",
            "replaced-2026-12-23T21-30-05Z",
            "mine-2026-12-23T21-30-05Z-1",
        ] {
            assert_eq!(Backup::at(other.into()), None, "{other}");
        }
    }

    #[test]
    fn keeps_the_newest_and_the_last_of_each_day() {
        // Ten days of twelve hours each, with a week off in between.
        let mut backups = Vec::new();
        for day in [1, 2, 3, 4, 5, 13, 14, 15, 16, 17] {
            let start = local(&format!("2026-03-{day:02}T08:00:00"));
            backups.extend((0..25).map(|i| start + (i * 30).minutes()));
        }
        let deleted = outdated_times(&backups);
        let mut kept = backups.clone();
        kept.retain(|time| !deleted.contains(time));
        let newest = &backups[backups.len() - 20..];
        assert!(newest.iter().all(|time| kept.contains(time)));
        let last = |day| local(&format!("2026-03-{day:02}T20:00:00"));
        let older: Vec<_> = kept
            .iter()
            .filter(|t| !newest.contains(t))
            .copied()
            .collect();
        // Seven days with backups, the newest of which is among the newest twenty.
        assert_eq!(older, [4, 5, 13, 14, 15, 16].map(last));
        // Nothing more to delete.
        assert!(outdated_times(&kept).is_empty());
    }

    #[test]
    fn only_backups_of_each_half_hour_are_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let world = temp.path();
        let save = world.join(SAVE);
        fs::write(&save, "a save").unwrap();
        let start = at("2026-03-02T12:00:00Z");
        for i in 0..KEEP_NEWEST as i64 + 5 {
            clock::set(start + i.seconds());
            keep_original(world, &[SAVE], Reason::Restoring).unwrap();
        }
        for i in 1..=KEEP_NEWEST as i64 + 1 {
            add(world, start - i.minutes()).unwrap();
        }

        assert_eq!(half_hours(world).len(), KEEP_NEWEST);
        assert_eq!(list(world).len(), 2 * KEEP_NEWEST + 5);
    }

    /// Someone may have named it by hand, without the zeros the game writes.
    #[test]
    fn an_outdated_backup_with_an_unusual_name_is_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let world = temp.path();
        let save = world.join(SAVE);
        fs::write(&save, "a save").unwrap();
        let unusual = world.join(FOLDER).join("2020-1-2T3-4-5Z.save");
        fs::create_dir(world.join(FOLDER)).unwrap();
        fs::copy(&save, &unusual).unwrap();
        assert_eq!(half_hours(world).len(), 1);

        let start = at("2026-03-02T12:00:00Z");
        for day in 0..KEEP_NEWEST as i64 {
            add(world, start + (day * 24).hours()).unwrap();
        }
        assert!(!unusual.exists());
        assert_eq!(half_hours(world).len(), KEEP_NEWEST);
    }

    #[test]
    fn days_are_local() {
        // Two local days, but the same day in UTC, unless that's the local time.
        let mut backups = vec![local("2026-03-02T23:45:00"), local("2026-03-03T00:15:00")];
        let newer = local("2026-03-10T12:00:00");
        backups.extend((0..KEEP_NEWEST as i64).map(|i| newer + i.seconds()));
        assert!(outdated_times(&backups).is_empty());
    }
}
