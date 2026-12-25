//! The folder that holds all worlds.

use std::{
    fs::{self, File},
    hash::{BuildHasher, RandomState},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use jiff::Timestamp;
use nice_voxels_world::{Registry, WorldMaterials};

use super::{
    SaveError, backups,
    files::{self, JOURNAL, SAVE},
    format::{self, Header, MAX_NAME, Save},
};
use crate::protocol::MAX_RELIEF;

/// Windows gives these names a special meaning, in any case.
const RESERVED: [&str; 6] = ["con", "prn", "aux", "nul", "com", "lpt"];

/// Metres between the lowest and highest ground of a new world, unless told otherwise.
pub const DEFAULT_RELIEF: f32 = 300.0;

/// A seed for a world whose player doesn't care.
pub fn random_seed() -> u64 {
    // The standard library makes these differ every time, to protect its hash maps.
    RandomState::new().hash_one(())
}

/// Where worlds are kept.
#[derive(Clone, Debug)]
pub struct Worlds {
    root: PathBuf,
    registry: Arc<Registry>,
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
            let local = jiff::tz::TimeZone::system().to_datetime(time);
            local.strftime("%Y-%m-%d %H:%M").to_string()
        })
    }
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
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

    /// The world called `name`. One that can't be read goes by its folder's name.
    pub fn find(&self, name: &str) -> Result<Option<Listed>, SaveError> {
        Ok(self.list()?.into_iter().find(|world| world.name == name))
    }

    /// The folder of the world called `name`, which is made if there is none. Fails if there is one
    /// with another seed or relief than asked for.
    pub fn find_or_create(
        &self,
        name: &str,
        seed: Option<u64>,
        relief: Option<f32>,
    ) -> Result<PathBuf, String> {
        let Some(found) = self.find(name).map_err(|e| e.to_string())? else {
            let seed = seed.unwrap_or_else(random_seed);
            let relief = relief.unwrap_or(DEFAULT_RELIEF);
            return self.create(name, seed, relief).map_err(|e| e.to_string());
        };
        // One that can't be read fails with a better message when it's opened.
        if let Ok(header) = &found.header
            && (seed.is_some_and(|s| s != header.seed)
                || relief.is_some_and(|r| r != header.relief))
        {
            return Err(format!(
                "the world \"{name}\" already exists, with seed {} and relief {}",
                header.seed, header.relief
            ));
        }
        Ok(found.folder)
    }

    /// Makes a world, and returns its folder. Several may have the same name.
    pub fn create(&self, name: &str, seed: u64, relief: f32) -> Result<PathBuf, SaveError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            let problem = format!("a world's name needs 1 to {MAX_NAME} characters");
            return Err(SaveError::Io {
                doing: "Creating the world".into(),
                error: std::io::Error::other(problem),
            });
        }
        debug_assert!((0.0..=MAX_RELIEF).contains(&relief));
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
                number: 1,
                saved_at: Timestamp::now().as_second(),
            },
            materials: WorldMaterials::new(self.registry.materials()).ids(),
            chunks: Default::default(),
            owner: None,
        };
        files::replace(&folder.join(SAVE), &format::write_save(&save))?;
        Ok(folder)
    }

    /// Makes a folder called `name`, or `name 2` and so on if there is one.
    fn create_folder(&self, name: &str) -> Result<PathBuf, SaveError> {
        let mut folder = self.root.join(name);
        for number in 2.. {
            match fs::create_dir(&folder) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    folder = self.root.join(format!("{name} {number}"));
                }
                result => {
                    result.map_err(SaveError::io("Creating", &folder))?;
                    break;
                }
            }
        }
        Ok(folder)
    }

    /// Deletes a world with its backups, for good. Refuses if it's open, or isn't in this folder.
    pub fn delete(&self, folder: &Path) -> Result<(), SaveError> {
        let inside = folder.file_name().is_some() && folder.parent() == Some(&self.root);
        if !inside || folder.is_symlink() {
            return Err(SaveError::NotASave);
        }
        // Windows doesn't delete open files, so let go of the lock just before.
        drop(files::lock(folder)?);
        fs::remove_dir_all(folder).map_err(SaveError::io("Deleting", folder))
    }

    fn listed(&self, folder: PathBuf) -> Listed {
        let header = read_header(&folder.join(SAVE), &self.registry);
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

fn read_header(path: &Path, registry: &Registry) -> Result<Header, SaveError> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(format::HEADER_BYTES).read_to_end(&mut bytes))
        .map_err(SaveError::io("Reading", path))?;
    format::read_header(&bytes, registry)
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
    use crate::save::format::tests::registry;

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
        assert!(error.contains("seed 7"), "{error}");
        assert!(worlds.create(" ", 1, 1.0).is_err());
        assert!(worlds.create(&"x".repeat(MAX_NAME + 1), 1, 1.0).is_err());

        let open = files::open(&a, &registry()).unwrap();
        assert!(matches!(worlds.delete(&a), Err(SaveError::InUse)));
        drop(open);
        worlds.delete(&a).unwrap();
        assert_eq!(names(&worlds), ["My world", "Other"]);
        assert!(b.exists());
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
