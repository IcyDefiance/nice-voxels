//! Reading and writing the files of one world.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use bevy::log::{info, warn};
use jiff::{SignedDuration, Timestamp};
use nice_voxels_world::{ChunkSource, EditCommand, EditedWorld, MISSING, Registry, replay};
use rayon::ThreadPoolBuilder;

use super::{
    SaveError, backups,
    format::{self, Batch, Save, SavedPose},
};

pub(super) const SAVE: &str = "world.save";
pub(super) const JOURNAL: &str = "world.journal";
const LOCK: &str = "lock";

/// Time between merging the journal into the save, which also makes a backup.
pub const MERGE_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// The files of a world that this program has open.
pub struct WorldFiles {
    folder: PathBuf,
    /// Keeps other programs out for as long as it exists.
    _lock: File,
    terrain: Box<dyn ChunkSource>,
    /// The world as last merged, with the owner's latest position.
    save: Save,
    /// Edits in the journal that aren't in `save` yet.
    journaled: Vec<EditCommand>,
    /// Whether the journal holds anything that `world.save` doesn't.
    unmerged: bool,
    /// Missing if it has yet to be started, for example because the disk was full.
    journal: Option<Journal>,
    merge_interval: Duration,
}

/// A world read from its files.
pub struct Loaded {
    pub world: EditedWorld,
    pub seed: u64,
    pub relief: f32,
    /// The id and fingerprint of the generator that made the terrain.
    pub generator: String,
    pub fingerprint: u64,
    pub owner: Option<SavedPose>,
    /// Something about the files that the player should know.
    pub notice: Option<String>,
}

/// An open journal that continues the current save.
struct Journal {
    file: File,
    /// Where the last complete batch ends.
    end: u64,
}

impl Journal {
    /// Adds a batch, and returns once it's on the disk. After a failure, the next call overwrites
    /// whatever was written.
    fn add(&mut self, batch: &Batch) -> std::io::Result<()> {
        let bytes = format::write_batch(batch);
        self.file.set_len(self.end)?;
        self.file.seek(SeekFrom::Start(self.end))?;
        self.file.write_all(&bytes)?;
        self.file.sync_data()?;
        self.end += bytes.len() as u64;
        Ok(())
    }
}

/// Keeps other programs from opening the world until the result is dropped.
pub(super) fn lock(folder: &Path) -> Result<File, SaveError> {
    let path = folder.join(LOCK);
    let options = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path);
    let file = options.map_err(SaveError::io("Opening", &path))?;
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
        let mut file = File::create(&unfinished)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        rename(&unfinished, path)
    };
    write().map_err(SaveError::io("Writing", path))
}

/// Renames a file or folder within its folder, and returns once that's on the disk.
pub(super) fn rename(from: impl AsRef<Path>, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)?;
    // Windows can't open folders like this.
    #[cfg(unix)]
    if let Some(folder) = to.parent() {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// Opens a world to play in, for a program with these plugins. Uses all of the computer's threads.
///
/// A world from an older version of the game is converted, and one from other plugins gets the numbers
/// that materials have now. Materials that are gone are replaced for good. All of this is saved before
/// this returns, and the original is kept with the backups. So a journal never holds a number that
/// means something else in the save next to it.
///
/// Changes nothing on the disk if it fails.
pub fn open(folder: &Path, registry: &Registry) -> Result<(WorldFiles, Loaded), SaveError> {
    let path = folder.join(SAVE);
    // First, so that a mistyped folder doesn't get a lock file.
    if !path.exists() {
        let missing = std::io::ErrorKind::NotFound.into();
        return Err(SaveError::io("Reading", &path)(missing));
    }
    let lock = lock(folder)?;
    let bytes = fs::read(&path).map_err(SaveError::io("Reading", &path))?;
    let mut save = format::read_save(&bytes, registry)?;
    let materials = registry.materials();
    let generator = registry.generator(&save.header.generator);
    let generator = generator.expect("reading the save checked it");
    let mut journal = read_journal(folder)?;

    let number = save.header.number;
    let continues = |found: &FoundJournal| found.contents.number == number;
    let edits = match &mut journal {
        Some(found) if continues(found) => &mut found.contents.edits[..],
        _ => &mut [],
    };
    let lost = materials
        .renumber(&save.materials, &mut save.chunks, edits)
        .ok_or_else(|| SaveError::Damaged("its materials make no sense".into()))?;
    format::check_edits(edits, materials)?;
    let ids = materials.ids();
    let renumbered = save.materials != ids;
    save.materials = ids;
    let (seed, relief) = (save.header.seed, save.header.relief);
    let generate = || generator.build(seed, relief, materials);
    let terrain = generate();
    let damaged = |error| SaveError::Damaged(format!("{error}"));
    replay(&*terrain, &mut save.chunks, edits).map_err(damaged)?;
    let world = EditedWorld::from_diffs(generate(), save.chunks.clone()).map_err(damaged)?;

    // Everything is fine, so files may change from here on.
    let old_version = format::version(&bytes).filter(|version| *version != format::VERSION);
    let change = match old_version {
        Some(version) => Some((
            format!("format-{version}"),
            format!(
                "Converting the world from save format {version} to {}",
                format::VERSION
            ),
        )),
        None if renumbered => Some((
            "materials".into(),
            "The game's materials have changed since the world was saved".into(),
        )),
        None => None,
    };
    let mut notices = Vec::new();
    if let Some((label, what)) = &change {
        let kept = backups::keep_original(folder, &[SAVE, JOURNAL], label, Timestamp::now())?;
        info!("{what}. The original is in {}.", kept.display());
        if !lost.is_empty() {
            let count: usize = save.chunks.values().map(|diff| diff.count(MISSING)).sum();
            let all = lost.join(", ");
            info!("Replaced {all}. The world has {count} voxels of missing materials now.");
            notices.push(format!(
                "Some of the world's materials aren't in the game any more, and were replaced: \
                 {}. The original world was kept as {}.",
                first_few(&lost),
                kept.display()
            ));
        }
    }
    let mut files = WorldFiles {
        folder: folder.into(),
        _lock: lock,
        terrain,
        save,
        journaled: Vec::new(),
        unmerged: false,
        journal: None,
        merge_interval: MERGE_INTERVAL,
    };
    match journal {
        Some(found) if continues(&found) => {
            notices.extend(files.continue_journal(found)?);
        }
        // Someone put an older save back. Its edits don't fit that save, but may be missed.
        Some(found) if found.contents.number > number => {
            let kept = files.set_aside_as("newer")?;
            fs::rename(&found.path, &kept).map_err(SaveError::io("Renaming", &found.path))?;
            notices.push(format!(
                "The world's journal belongs to a newer save, so it wasn't used. It was kept as {}.",
                kept.display()
            ));
        }
        // Everything in an older journal is in the save already.
        _ => {}
    }
    if change.is_some() {
        // The edits in the old journal are in `save.chunks` by now.
        files.write_save(Timestamp::now())?;
        files.start_journal()?;
    }
    for notice in &notices {
        warn!("{notice}");
    }
    let loaded = Loaded {
        world,
        seed,
        relief,
        generator: files.save.header.generator.clone(),
        fingerprint: files.save.header.fingerprint,
        owner: files.save.owner,
        notice: (!notices.is_empty()).then(|| notices.join(" ")),
    };
    Ok((files, loaded))
}

struct FoundJournal {
    path: PathBuf,
    contents: format::JournalContents,
    /// The size of the file, including any incomplete batch.
    size: usize,
}

fn read_journal(folder: &Path) -> Result<Option<FoundJournal>, SaveError> {
    let path = folder.join(JOURNAL);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(SaveError::io("Reading", &path)(e)),
    };
    Ok(Some(FoundJournal {
        contents: format::read_journal(&bytes)?,
        size: bytes.len(),
        path,
    }))
}

/// The first few ids, and how many more there are, as a message must fit on the screen.
fn first_few(ids: &[String]) -> String {
    const SHOWN: usize = 5;
    let shown = ids[..ids.len().min(SHOWN)].join(", ");
    match ids.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

impl WorldFiles {
    /// Carries on with the journal that was there. Returns what to tell the player if its last
    /// batch was incomplete.
    fn continue_journal(&mut self, found: FoundJournal) -> Result<Option<String>, SaveError> {
        let FoundJournal {
            path,
            contents,
            size,
        } = found;
        let mut notice = None;
        if contents.complete < size {
            let kept = self.set_aside_as("unfinished")?;
            fs::copy(&path, &kept).map_err(SaveError::io("Writing", &kept))?;
            notice = Some(format!(
                "The game stopped while saving, so the last second or so may be missing. The \
                 journal was kept as {}.",
                kept.display()
            ));
        }
        let file = OpenOptions::new().write(true).open(&path);
        self.journal = Some(Journal {
            file: file.map_err(SaveError::io("Opening", &path))?,
            end: contents.complete as u64,
        });
        self.save.owner = contents.owner.or(self.save.owner);
        self.unmerged = contents.complete > format::JOURNAL_START;
        Ok(notice)
    }

    /// An unused name to keep a journal under.
    fn set_aside_as(&self, why: &str) -> Result<PathBuf, SaveError> {
        let now = Timestamp::now().strftime("%Y-%m-%dT%H-%M-%SZ");
        let names = (1..).map(|i| self.folder.join(format!("{JOURNAL}.{why}-{now}-{i}")));
        let mut unused = names.filter(|path| !path.exists());
        Ok(unused.next().expect("there's always another number"))
    }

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
        self.unmerged = true;
        Ok(())
    }

    /// How long until the journal should be merged. `None` if there's nothing to merge.
    pub fn time_to_merge(&self, now: Timestamp) -> Option<Duration> {
        if !self.unmerged {
            return None;
        }
        let age = now.duration_since(
            Timestamp::from_second(self.save.header.saved_at).unwrap_or(Timestamp::MIN),
        );
        // A save from the future means that the clock was wrong, then or now.
        if age < SignedDuration::ZERO {
            return Some(Duration::ZERO);
        }
        Some(self.merge_interval.saturating_sub(age.unsigned_abs()))
    }

    /// Merges the journal into a new save, and backs it up.
    ///
    /// The order matters: once the new save is there, the old journal is ignored, as it continues
    /// an older one.
    pub fn merge(&mut self, now: Timestamp) -> Result<(), SaveError> {
        self.write_save(now)?;
        self.start_journal()?;
        backups::add(&self.folder, &self.folder.join(SAVE), now)
    }

    fn write_save(&mut self, now: Timestamp) -> Result<(), SaveError> {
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
        let mut header = self.save.header.clone();
        header.number += 1;
        header.saved_at = now.as_second();
        let previous = std::mem::replace(&mut self.save.header, header);
        let result = replace(&self.folder.join(SAVE), &format::write_save(&self.save));
        if result.is_err() {
            self.save.header = previous;
            return result;
        }
        // It would be ignored when loading, so nothing more may go in it.
        self.journal = None;
        self.unmerged = false;
        Ok(())
    }

    fn start_journal(&mut self) -> Result<&mut Journal, SaveError> {
        let path = self.folder.join(JOURNAL);
        let bytes = format::start_journal(self.save.header.number);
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
