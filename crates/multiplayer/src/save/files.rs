//! Reading and writing the files of one world.

use super::{
    SaveError,
    backups::{self, Reason},
    clock,
    components::{LoadedComponents, SavedTypes},
    format::{self, Batch, Header, Save},
};
use crate::protocol::PlayerPose;
use bevy::log::{info, warn};
use jiff::{SignedDuration, Timestamp};
use nice_voxels_world::{ChunkSource, EditCommand, EditedWorld, MISSING, Registry, replay};
use rayon::ThreadPoolBuilder;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub(crate) const SAVE: &str = "world.save";
pub(crate) const JOURNAL: &str = "world.journal";
const LOCK: &str = "lock";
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
    /// Carries on with the journal that was there, a file of `size` bytes. Returns what to tell the
    /// player if its last batch was incomplete.
    fn continue_journal(
        &mut self,
        contents: &format::JournalContents,
        size: usize,
    ) -> Result<Option<String>, SaveError> {
        let path = self.folder.join(JOURNAL);
        let mut notice = None;
        if contents.complete < size {
            let kept = self.set_aside_as("unfinished");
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
        self.save.owner = contents.batch.owner.or(self.save.owner);
        self.unmerged = contents.complete > format::JOURNAL_START;
        Ok(notice)
    }

    /// Renames a journal that belongs to another save. Its edits may not fit this one, but may
    /// be missed. Returns what to tell the player.
    fn set_foreign_journal_aside(&self) -> Result<String, SaveError> {
        let path = self.folder.join(JOURNAL);
        let kept = self.set_aside_as("foreign");
        rename(&path, &kept).map_err(SaveError::io("Renaming", &path))?;
        Ok(format!(
            "The world's journal belongs to another save, so it wasn't used. If you didn't put a \
             backup back, nothing is missing. It was kept as {}.",
            kept.display()
        ))
    }

    /// An unused name to keep a journal under.
    fn set_aside_as(&self, why: &str) -> PathBuf {
        let now = clock::now().strftime("%Y-%m-%dT%H-%M-%SZ");
        let mut names = (1..).map(|i| self.folder.join(format!("{JOURNAL}.{why}-{now}-{i}")));
        let unused = names.find(|path| !path.exists());
        unused.expect("there's always another number")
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

/// A world read from its files.
pub struct Loaded {
    pub world: EditedWorld,
    pub seed: u64,
    pub relief: f32,
    /// The id and fingerprint of the generator that made the terrain.
    pub generator: String,
    pub fingerprint: u64,
    pub owner: Option<PlayerPose>,
    /// What mods saved.
    pub components: LoadedComponents,
    /// Something about the files that the player should know.
    pub notice: Option<String>,
}

/// Opens a world to play in, for a program whose plugins registered these things. Uses all of the
/// computer's threads.
///
/// A world from other plugins gets the numbers that materials have now, and components of older
/// versions are converted. Materials that are gone are replaced for good, and components that are gone
/// are deleted. All of this is saved before this returns, and the original is kept with the
/// backups. So a journal never holds a number that means something else in the save next to it.
///
/// If it fails, no edits are lost, but files may have been renamed or replaced.
pub fn open(
    folder: &Path,
    registry: &Registry,
    types: &SavedTypes,
) -> Result<(WorldFiles, Loaded), SaveError> {
    let path = folder.join(SAVE);
    // First, so that a mistyped folder doesn't get a lock file.
    if !path.exists() {
        let missing = io::ErrorKind::NotFound.into();
        return Err(SaveError::io("Reading", &path)(missing));
    }

    let lock = lock(folder)?;
    let bytes = fs::read(&path).map_err(SaveError::io("Reading", &path))?;
    let mut save = format::read_save(&bytes, registry)?;
    let mut journal = read_journal(folder, save.header.id)?;
    let edits = match &mut journal {
        FoundJournal::Current { contents, .. } => {
            format::apply_changes(&mut save.components, &contents.batch.components);
            &mut contents.batch.edits[..]
        }
        _ => &mut [],
    };

    let mut read = types.read(&save.components)?;
    let materials = registry.materials();
    let lost_materials = materials
        .renumber(
            &save.materials,
            &mut save.chunks,
            edits,
            read.components.material_numbers(),
        )
        .ok_or_else(|| SaveError::Damaged("its materials make no sense".into()))?;
    format::check_edits(edits, materials)?;
    let ids = materials.ids();
    let adapted = save.materials != ids || read.converted || !read.lost.is_empty();
    if adapted {
        save.materials = ids;
        save.components = read.components.to_saved(materials);
    }

    let (seed, relief) = (save.header.seed, save.header.relief);
    let generator = registry.generator(&save.header.generator);
    let generator = generator.expect("reading the save checked it");
    let generate = || generator.build(seed, relief, materials);
    let terrain = generate();
    let damaged = |error| SaveError::Damaged(format!("{error}"));
    replay(&*terrain, &mut save.chunks, edits).map_err(damaged)?;
    let world = EditedWorld::from_diffs(generate(), save.chunks.clone()).map_err(damaged)?;

    // Everything is fine, so files may change from here on.
    let mut notices = Vec::new();
    if adapted {
        let kept = backups::keep_original(folder, &[SAVE, JOURNAL], Reason::ModsChanged)?;
        info!(
            "The game's mods have changed since the world was saved. The original is in {}.",
            kept.display()
        );
        notices.extend(describe_lost(&lost_materials, &read.lost, &save, &kept));
    }

    let mut files = WorldFiles {
        folder: folder.into(),
        _lock: lock,
        terrain,
        save,
        journaled: Vec::new(),
        unmerged: false,
        backup_due: false,
        journal: None,
    };
    notices.extend(match journal {
        FoundJournal::Current { contents, bytes } => {
            files.continue_journal(&contents, bytes.len())?
        }
        FoundJournal::Foreign => Some(files.set_foreign_journal_aside()?),
        FoundJournal::Missing => None,
    });
    if adapted {
        // The edits in the old journal are in `save.chunks` by now.
        files.write_save()?;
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
        components: read.components,
        notice: (!notices.is_empty()).then(|| notices.join(" ")),
    };
    Ok((files, loaded))
}

/// The journal next to a save.
enum FoundJournal {
    /// It continues the save. `bytes` is the whole file, including any incomplete batch.
    Current {
        contents: format::JournalContents,
        bytes: Vec<u8>,
    },
    /// It continues another save. Either someone put a backup back, or the game stopped while
    /// merging and everything in it is in the save already.
    Foreign,
    Missing,
}

/// Reads the journal, but only if it continues the save with this id. Otherwise its contents may
/// be damaged, which can be why someone put a backup back.
fn read_journal(folder: &Path, save: Uuid) -> Result<FoundJournal, SaveError> {
    let path = folder.join(JOURNAL);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(FoundJournal::Missing),
        Err(e) => return Err(SaveError::io("Reading", &path)(e)),
    };

    if format::continued_save(&bytes)? != save {
        return Ok(FoundJournal::Foreign);
    }

    Ok(FoundJournal::Current {
        contents: format::read_journal(&bytes)?,
        bytes,
    })
}

/// The bytes of the journal in this folder, if it continues the save with this id. Fails if it's
/// damaged, but not if its last batch is incomplete.
pub(super) fn current_journal(folder: &Path, save: Uuid) -> Result<Option<Vec<u8>>, SaveError> {
    match read_journal(folder, save)? {
        FoundJournal::Current { bytes, .. } => Ok(Some(bytes)),
        FoundJournal::Foreign | FoundJournal::Missing => Ok(None),
    }
}

/// Reads the header of the save at `path`, and nothing after it.
pub(super) fn read_header(path: &Path, registry: &Registry) -> Result<Header, SaveError> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(format::HEADER_BYTES).read_to_end(&mut bytes))
        .map_err(SaveError::io("Reading", path))?;
    format::read_header(&bytes, registry)
}

/// Logs which materials were replaced in `save` and which components were deleted, and returns what
/// to tell the player, if there are any. The original world is in `kept`.
fn describe_lost(
    materials: &[String],
    components: &[String],
    save: &Save,
    kept: &Path,
) -> Option<String> {
    let mut lost = Vec::new();
    if !materials.is_empty() {
        let count: usize = save.chunks.values().map(|diff| diff.count(MISSING)).sum();
        let all = materials.join(", ");
        info!("Replaced {all}. The world has {count} voxels of missing materials now.");
        lost.push(format!(
            "Some of the world's materials aren't in the game any more, and were replaced: {}.",
            first_few(materials)
        ));
    }
    if !components.is_empty() {
        info!("Deleted the data of {}.", components.join(", "));
        lost.push(format!(
            "Some of the world's data is from mods that aren't in the game any more, and was \
             deleted: {}.",
            first_few(components)
        ));
    }

    if lost.is_empty() {
        return None;
    }
    lost.push(format!(
        "The original world was kept as {}.",
        kept.display()
    ));
    Some(lost.join(" "))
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

#[cfg(test)]
mod tests;
