//! Copies of a world's save, one for each half hour of play.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};

use super::{
    SaveError,
    files::{rename, replace},
};

/// The folder of backups in a world's folder.
pub const FOLDER: &str = "backups";
/// The most recent backups are all kept.
const KEEP_NEWEST: usize = 20;
/// The last backup is kept of this many days, counting only days that have any.
const KEEP_DAYS: usize = 7;
/// The time in UTC, so that names sort by time even when clocks change.
const NAME: &str = "%Y-%m-%dT%H-%M-%SZ.save";

/// Backs up the file `save`. Then deletes the backups that aren't worth keeping.
pub(super) fn add(world: &Path, save: &Path, now: Timestamp) -> Result<(), SaveError> {
    let folder = world.join(FOLDER);
    fs::create_dir_all(&folder).map_err(SaveError::io("Creating", &folder))?;

    // A real copy: a hard link would change as well when someone writes into the save, as
    // restoring a backup by hand does.
    let bytes = fs::read(save).map_err(SaveError::io("Reading", save))?;
    replace(&path(world, now), &bytes)?;

    for time in outdated(list(world), &TimeZone::system()) {
        let path = path(world, time);
        fs::remove_file(&path).map_err(SaveError::io("Deleting", &path))?;
    }

    Ok(())
}

/// Copies those of `files` that exist into a folder of their own, before opening a world changes
/// them. Its name starts with `label`, and it's never deleted. Returns where it is.
pub(super) fn keep_original(
    world: &Path,
    files: &[&str],
    label: &str,
    now: Timestamp,
) -> Result<PathBuf, SaveError> {
    let time = now.strftime("%Y-%m-%dT%H-%M-%SZ");
    let mut names = (1..).map(|i| world.join(FOLDER).join(format!("{label}-{time}-{i}")));
    let kept = names.find(|path| !path.exists());
    let kept = kept.expect("there's always another number");

    // Gets its name once it's complete.
    let unfinished = kept.with_extension("tmp");
    fs::create_dir_all(&unfinished).map_err(SaveError::io("Creating", &unfinished))?;
    for name in files {
        let path = world.join(name);
        if path.exists() {
            let bytes = fs::read(&path).map_err(SaveError::io("Reading", &path))?;
            replace(&unfinished.join(name), &bytes)?;
        }
    }

    rename(&unfinished, &kept).map_err(SaveError::io("Writing", &kept))?;
    Ok(kept)
}

/// Where a world's backup from this time is.
pub(super) fn path(world: &Path, time: Timestamp) -> PathBuf {
    world.join(FOLDER).join(time.strftime(NAME).to_string())
}

/// When each of a world's backups was made. Leaves out files that aren't named like one.
pub fn list(world: &Path) -> Vec<Timestamp> {
    let Ok(entries) = fs::read_dir(world.join(FOLDER)) else {
        return Vec::new();
    };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    names.filter_map(|name| parse(&name)).collect()
}

/// When the backup with this file name was made.
fn parse(name: &str) -> Option<Timestamp> {
    let time = DateTime::strptime(NAME, name).ok()?;
    TimeZone::UTC.to_timestamp(time).ok()
}

/// The backups to delete: all but the newest, and the last of each of the most recent days.
fn outdated(mut backups: Vec<Timestamp>, zone: &TimeZone) -> Vec<Timestamp> {
    backups.sort_unstable_by(|a, b| b.cmp(a));

    let mut days = HashSet::new();
    let mut outdated = Vec::new();

    for (index, time) in backups.into_iter().enumerate() {
        let last_of_day = days.insert(zone.to_datetime(time).date());

        if index >= KEEP_NEWEST && !(last_of_day && days.len() <= KEEP_DAYS) {
            outdated.push(time);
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

    #[test]
    fn names_can_be_read_back() {
        let time = at("2026-12-23T21:30:05Z");
        let name = time.strftime(NAME).to_string();
        assert_eq!(name, "2026-12-23T21-30-05Z.save");
        assert_eq!(parse(&name), Some(time));
        for other in ["notes.txt", "2026-12-23T21-30-05Z.tmp", "my copy.save", ""] {
            assert_eq!(parse(other), None);
        }
    }

    #[test]
    fn keeps_the_newest_and_the_last_of_each_day() {
        // Ten days of twelve hours each, with a week off in between.
        let mut backups = Vec::new();
        for day in [1, 2, 3, 4, 5, 13, 14, 15, 16, 17] {
            let start = at(&format!("2026-03-{day:02}T08:00:00Z"));
            backups.extend((0..25).map(|i| start + (i * 30).minutes()));
        }
        let deleted = outdated(backups.clone(), &TimeZone::UTC);
        let mut kept = backups.clone();
        kept.retain(|time| !deleted.contains(time));
        let newest = &backups[backups.len() - 20..];
        assert!(newest.iter().all(|time| kept.contains(time)));
        let last = |day| at(&format!("2026-03-{day:02}T20:00:00Z"));
        let older: Vec<_> = kept
            .iter()
            .filter(|t| !newest.contains(t))
            .copied()
            .collect();
        // Seven days with backups, the newest of which is among the newest twenty.
        assert_eq!(older, [4, 5, 13, 14, 15, 16].map(last));
        // Nothing more to delete.
        assert!(outdated(kept, &TimeZone::UTC).is_empty());
    }

    #[test]
    fn days_are_local() {
        let zone = TimeZone::fixed(jiff::tz::offset(-5));
        // 22:00 and 01:00 in this zone, but the same day in UTC.
        let mut backups = vec![at("2026-03-02T03:00:00Z"), at("2026-03-02T06:00:00Z")];
        let newer = at("2026-03-10T12:00:00Z");
        backups.extend((0..20).map(|i| newer + i.seconds()));
        assert!(outdated(backups.clone(), &zone).is_empty());
        assert_eq!(outdated(backups, &TimeZone::UTC).len(), 1);
    }
}
