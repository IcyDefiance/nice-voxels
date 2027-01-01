//! The folder that holds all worlds.

use super::{
    SaveError,
    backups::{self, Backup},
    clock,
    disk::{lock, replace, sync_folder},
    files::{self, JOURNAL, SAVE},
    format::{self, Header, MAX_NAME, Save},
};
use crate::protocol::MAX_RELIEF;
use jiff::Timestamp;
use nice_voxels_world::Registry;
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};
use thiserror::Error;
use uuid::Uuid;

/// Windows gives these names a special meaning, in any case.
const RESERVED: [&str; 6] = ["con", "prn", "aux", "nul", "com", "lpt"];

/// Metres between the lowest and highest ground of a new world, unless told otherwise.
pub const DEFAULT_RELIEF: f32 = 300.0;

/// A seed for a world whose player doesn't care.
pub fn random_seed() -> u64 {
    // The standard library makes these differ every time, to protect its hash maps.
    RandomState::new().hash_one(())
}

/// A world in the list.
#[derive(Debug)]
pub struct Listed {
    pub folder: PathBuf,
    /// The folder's name if the world can't be read.
    pub name: String,
    pub last_played: Option<SystemTime>,
    /// Its settings, or why it can't be played.
    pub header: Result<Header, SaveError>,
}

impl Listed {
    /// When it was last played, in local time.
    pub fn last_played_text(&self) -> String {
        let time = self.last_played.and_then(|t| Timestamp::try_from(t).ok());
        time.map_or("at an unknown time".into(), |time| {
            backups::local_time(time, "%Y-%m-%d %H:%M")
        })
    }
}

/// Why a world can't be made, or found by its name. Its text is for the player.
#[derive(Debug, Error)]
pub enum CreateError {
    #[error("a world's name needs 1 to {MAX_NAME} characters")]
    Name,
    #[error("the relief has to be from 0 to {MAX_RELIEF}")]
    Relief,
    /// There is one with this name, but not with the seed or relief asked for.
    #[error("the world \"{name}\" already exists, with seed {seed} and relief {relief}")]
    Different {
        name: String,
        seed: u64,
        relief: f32,
    },
    #[error(transparent)]
    Files(#[from] SaveError),
}

/// Where worlds are kept.
#[derive(Clone, Debug)]
pub struct Worlds {
    root: PathBuf,
    registry: Arc<Registry>,
}

impl Worlds {
    /// The worlds in a folder, for a program with these plugins.
    pub fn new(root: impl Into<PathBuf>, registry: Arc<Registry>) -> Self {
        Self {
            root: root.into(),
            registry,
        }
    }

    /// The usual place for this computer's user.
    pub fn default_root() -> Option<PathBuf> {
        Some(dirs::data_local_dir()?.join("nice-voxels/worlds"))
    }

    /// Every world, the last played first. Reads only the start of each, so a world may still turn
    /// out to be damaged.
    pub fn list(&self) -> Result<Vec<Listed>, SaveError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(SaveError::io("Reading", &self.root)(e)),
        };
        let folders = entries.filter_map(|entry| Some(entry.ok()?.path()));
        let is_world = |folder: &PathBuf| {
            [SAVE, JOURNAL, backups::FOLDER]
                .iter()
                .any(|name| folder.join(name).exists())
        };
        let mut worlds: Vec<_> = folders.filter(is_world).map(|f| self.listed(f)).collect();
        worlds.sort_by(|a, b| (b.last_played, &a.name).cmp(&(a.last_played, &b.name)));
        Ok(worlds)
    }

    /// The world called `name`, or the last played of several. One that can't be read is found by
    /// the folder that a world with this name gets.
    pub fn find(&self, name: &str) -> Result<Option<Listed>, SaveError> {
        let name = name.trim();
        let folder = folder_name(name);
        let is_wanted = |world: &Listed| match &world.header {
            Ok(header) => header.name.trim() == name,
            Err(_) => world.name == folder,
        };
        Ok(self.list()?.into_iter().find(is_wanted))
    }

    /// The folder of the world called `name`, which is made if there is none. Fails if there is one
    /// with another seed or relief than asked for.
    pub fn find_or_create(
        &self,
        name: &str,
        seed: Option<u64>,
        relief: Option<f32>,
    ) -> Result<PathBuf, CreateError> {
        let Some(found) = self.find(name)? else {
            let seed = seed.unwrap_or_else(random_seed);
            let relief = relief.unwrap_or(DEFAULT_RELIEF);
            return self.create(name, seed, relief);
        };

        // One that can't be read fails with a better message when it's opened.
        if let Ok(header) = &found.header
            && (seed.is_some_and(|s| s != header.seed)
                || relief.is_some_and(|r| r != header.relief))
        {
            return Err(CreateError::Different {
                name: header.name.clone(),
                seed: header.seed,
                relief: header.relief,
            });
        }

        Ok(found.folder)
    }

    /// Makes a world, and returns its folder. Several may have the same name.
    pub fn create(&self, name: &str, seed: u64, relief: f32) -> Result<PathBuf, CreateError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(CreateError::Name);
        }
        if !(0.0..=MAX_RELIEF).contains(&relief) {
            return Err(CreateError::Relief);
        }

        fs::create_dir_all(&self.root).map_err(SaveError::io("Creating", &self.root))?;
        let folder = self.create_folder(&folder_name(name))?;

        let generator = self.registry.default_generator();
        let save = Save {
            header: Header {
                name: name.into(),
                seed,
                relief,
                generator: generator.id().into(),
                fingerprint: generator.fingerprint(),
                id: Uuid::new_v4(),
                saved_at: clock::now().as_second(),
            },
            materials: self.registry.materials().ids(),
            chunks: Default::default(),
            owner: None,
            components: Default::default(),
        };

        replace(&folder.join(SAVE), &format::write_save(&save))?;
        Ok(folder)
    }

    /// Makes a folder called `name`, or `name 2` and so on if there is one.
    fn create_folder(&self, name: &str) -> Result<PathBuf, SaveError> {
        let mut folder = self.root.join(name);
        for number in 2.. {
            match fs::create_dir(&folder) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    folder = self.root.join(format!("{name} {number}"));
                }
                Err(e) => return Err(SaveError::io("Creating", &folder)(e)),
            }
        }

        sync_folder(&self.root).map_err(SaveError::io("Writing", &self.root))?;
        Ok(folder)
    }

    /// Deletes a world with its backups, for good. Refuses if it's open, or isn't in this folder.
    pub fn delete(&self, folder: &Path) -> Result<(), SaveError> {
        let inside = folder.file_name().is_some() && folder.parent() == Some(&self.root);
        if !inside || folder.is_symlink() {
            return Err(SaveError::NotASave);
        }
        // Windows doesn't delete open files, so let go of the lock just before.
        drop(lock(folder)?);
        fs::remove_dir_all(folder).map_err(SaveError::io("Deleting", folder))
    }

    /// A world's backups, the newest first, each with its header or why it can't be used. Reads
    /// only the start of each, so a backup may still turn out to be damaged.
    pub fn backups(&self, folder: &Path) -> Vec<(Backup, Result<Header, SaveError>)> {
        let with_header = |backup: Backup| {
            let header = backup.read_header(&self.registry);
            (backup, header)
        };
        backups::list(folder).into_iter().map(with_header).collect()
    }

    /// Goes back to a backup of a world. The world as it was becomes a backup too, so this can be
    /// undone. Returns the header of the restored save.
    ///
    /// Refuses if the world is open, or if checksums show that the backup is damaged. Nothing has
    /// changed after an error, except after [`SaveError::PartlyRestored`].
    pub fn restore(&self, folder: &Path, backup: &Backup) -> Result<Header, SaveError> {
        backups::restore(folder, backup, &self.registry)
    }

    /// Deletes a backup of a world for good. Refuses if the world is open.
    pub fn delete_backup(&self, folder: &Path, backup: &Backup) -> Result<(), SaveError> {
        backups::delete(folder, backup)
    }

    fn listed(&self, folder: PathBuf) -> Listed {
        let header = files::read_header(&folder.join(SAVE), &self.registry);
        let name = match &header {
            Ok(header) => header.name.clone(),
            Err(_) => folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
        };
        let changed = |name| fs::metadata(folder.join(name)).ok()?.modified().ok();
        Listed {
            last_played: [SAVE, JOURNAL].into_iter().filter_map(changed).max(),
            name,
            header,
            folder,
        }
    }
}

/// A name that's safe for a folder on every system, close to the world's own.
fn folder_name(name: &str) -> String {
    let safe = |c: char| {
        if c.is_alphanumeric() || " -_".contains(c) {
            c
        } else {
            '_'
        }
    };
    let folder: String = name.chars().map(safe).take(40).collect();
    let folder = folder.trim();
    let device = folder
        .trim_end_matches(|c: char| c.is_numeric())
        .to_lowercase();
    if RESERVED.contains(&device.as_str()) {
        return format!("_{folder}");
    }
    folder.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::{components::SavedTypes, format::tests::registry};
    use std::{fs::File, time::Duration};

    fn names(worlds: &Worlds) -> Vec<String> {
        let mut names: Vec<_> = worlds.list().unwrap().into_iter().map(|w| w.name).collect();
        names.sort();
        names
    }

    #[test]
    fn create_list_find_and_delete() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path().join("not there yet"), registry());
        assert!(names(&worlds).is_empty());
        let a = worlds.create(" My world ", 5, 30.0).unwrap();
        let b = worlds.create("My world", 6, 30.0).unwrap();
        worlds.create("Other", 7, 300.0).unwrap();
        assert_ne!(a, b);
        assert_eq!(names(&worlds), ["My world", "My world", "Other"]);
        let other = worlds.find("Other").unwrap().unwrap();
        assert_eq!(other.header.unwrap().seed, 7);
        assert!(other.last_played.is_some());
        assert!(worlds.find("other").unwrap().is_none());
        assert_eq!(
            worlds.find_or_create("Other", Some(7), None).unwrap(),
            other.folder
        );
        let error = worlds.find_or_create("Other", Some(8), None).unwrap_err();
        assert!(matches!(error, CreateError::Different { seed: 7, .. }));
        for name in [" ", &"x".repeat(MAX_NAME + 1)] {
            let result = worlds.create(name, 1, 1.0);
            assert!(matches!(result, Err(CreateError::Name)));
        }
        for relief in [-1.0, MAX_RELIEF + 1.0, f32::NAN] {
            let result = worlds.create("Other", 1, relief);
            assert!(matches!(result, Err(CreateError::Relief)));
        }

        let open = files::open(&a, &registry(), &SavedTypes::default()).unwrap();
        assert!(matches!(worlds.delete(&a), Err(SaveError::InUse)));
        drop(open);
        worlds.delete(&a).unwrap();
        assert_eq!(names(&worlds), ["My world", "Other"]);
        assert!(b.exists());
    }

    #[test]
    fn backups_are_listed_with_what_is_wrong_and_restored() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let folder = worlds.create("Mine", 5, 30.0).unwrap();
        assert!(worlds.backups(&folder).is_empty());
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        backups::add(&folder, now).unwrap();
        let older = now - jiff::SignedDuration::from_mins(30);
        fs::write(backups::path(&folder, older), "nonsense").unwrap();

        let listed = worlds.backups(&folder);
        let times: Vec<_> = listed.iter().map(|(backup, _)| backup.time).collect();
        assert_eq!(times, [now, older]);
        assert_eq!(listed[0].1.as_ref().unwrap().seed, 5);
        assert!(matches!(listed[1].1, Err(SaveError::NotASave)));
        assert!(worlds.restore(&folder, &listed[1].0).is_err());

        // This one was never played, so it has no journal to keep.
        worlds.restore(&folder, &listed[0].0).unwrap();
        assert_eq!(worlds.backups(&folder).len(), 3);

        // A world with nothing but backups is listed, so it can be restored.
        fs::remove_file(folder.join(SAVE)).unwrap();
        assert!(worlds.list().unwrap()[0].header.is_err());
        worlds.restore(&folder, &listed[0].0).unwrap();
        assert!(worlds.list().unwrap()[0].header.is_ok());
    }

    #[test]
    fn the_last_played_world_comes_first() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let now = SystemTime::now();
        let played = |file: PathBuf, minutes_ago: u64| {
            let file = File::options().append(true).open(file).unwrap();
            let time = now - Duration::from_secs(minutes_ago * 60);
            file.set_modified(time).unwrap();
        };
        let [old, new, newest] = [30, 20, 10].map(|minutes_ago| {
            let folder = worlds.create("Test", 1, 30.0).unwrap();
            played(folder.join(SAVE), minutes_ago);
            folder
        });
        let folders = || {
            let list = worlds.list().unwrap().into_iter();
            list.map(|world| world.folder).collect::<Vec<_>>()
        };
        assert_eq!(folders(), [&newest, &new, &old].map(PathBuf::clone));

        // Playing changes the journal long before the save.
        fs::write(old.join(JOURNAL), "").unwrap();
        played(old.join(JOURNAL), 5);
        assert_eq!(folders(), [&old, &newest, &new].map(PathBuf::clone));
        assert_eq!(worlds.find("Test").unwrap().unwrap().folder, old);
    }

    #[test]
    fn unreadable_worlds_are_listed_with_the_reason() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let folder = worlds.create("Mine", 5, 30.0).unwrap();
        fs::write(folder.join(SAVE), "nonsense").unwrap();
        fs::create_dir(temp.path().join("something else")).unwrap();
        fs::write(temp.path().join("a file"), "").unwrap();
        let list = worlds.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Mine");
        assert!(matches!(list[0].header, Err(SaveError::NotASave)));
        worlds.delete(&list[0].folder).unwrap();
        assert!(temp.path().join("something else").exists());
    }

    /// Otherwise a server would start with an empty world after an update that can't read the old
    /// one.
    #[test]
    fn an_unreadable_world_isnt_replaced_by_a_new_one() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let folder = worlds.create("Bob's world", 5, 30.0).unwrap();
        fs::write(folder.join(SAVE), "nonsense").unwrap();
        let found = worlds.find_or_create("Bob's world", None, None).unwrap();
        assert_eq!(found, folder);
    }

    #[test]
    fn spaces_around_a_name_dont_matter() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let folder = worlds.find_or_create(" Test ", None, None).unwrap();
        for name in [" Test ", "Test"] {
            assert_eq!(worlds.find_or_create(name, None, None).unwrap(), folder);
        }
    }

    /// Trying again would otherwise make a second one.
    #[cfg(unix)]
    #[test]
    fn a_world_that_wasnt_created_isnt_listed() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path(), registry());
        let allow = |mode| {
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        // Folders can be made in it, but it can't be opened to sync it.
        allow(0o300);
        let result = worlds.create("Test", 5, 30.0);
        allow(0o700);
        assert!(matches!(result, Err(CreateError::Files(_))));
        assert!(names(&worlds).is_empty());
    }

    #[test]
    fn deletes_nothing_outside_its_folder() {
        let temp = tempfile::tempdir().unwrap();
        let worlds = Worlds::new(temp.path().join("worlds"), registry());
        let inside = worlds.create("Inside", 1, 30.0).unwrap();
        let outside = Worlds::new(temp.path(), registry())
            .create("Outside", 1, 30.0)
            .unwrap();
        for folder in [
            outside.clone(),
            temp.path().join("worlds"),
            temp.path().join("worlds/.."),
            temp.path().join("worlds/../Outside"),
            inside.join("backups"),
            PathBuf::from("/"),
        ] {
            assert!(worlds.delete(&folder).is_err(), "{folder:?}");
        }
        #[cfg(unix)]
        {
            let link = temp.path().join("worlds/link");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(worlds.delete(&link).is_err());
        }
        assert!(outside.join(SAVE).exists() && inside.join(SAVE).exists());
    }

    #[test]
    fn folder_names_are_safe() {
        for (name, folder) in [
            ("My world-2", "My world-2"),
            ("../../etc/passwd", "______etc_passwd"),
            ("a/b\\c:d*e\0f", "a_b_c_d_e_f"),
            ("..", "__"),
            ("Näme 世界", "Näme 世界"),
            ("CON", "_CON"),
            ("com1", "_com1"),
            ("console", "console"),
        ] {
            assert_eq!(folder_name(name), folder);
        }
        assert_eq!(folder_name(&"x".repeat(60)).len(), 40);
    }
}
