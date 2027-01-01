//! Opening a world, and reading parts of one.

use super::{JOURNAL, Journal, SAVE, WorldFiles};
use crate::{
    protocol::PlayerPose,
    save::{
        SaveError,
        backups::{self, Reason},
        clock,
        components::{LoadedComponents, SavedTypes},
        disk::{lock, rename},
        format::{self, Header, Save},
    },
};
use bevy::log::{info, warn};
use nice_voxels_world::{EditedWorld, MISSING, Registry, replay};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};
use uuid::Uuid;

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
pub(in crate::save) fn current_journal(
    folder: &Path,
    save: Uuid,
) -> Result<Option<Vec<u8>>, SaveError> {
    match read_journal(folder, save)? {
        FoundJournal::Current { bytes, .. } => Ok(Some(bytes)),
        FoundJournal::Foreign | FoundJournal::Missing => Ok(None),
    }
}

/// Reads the header of the save at `path`, and nothing after it.
pub(in crate::save) fn read_header(path: &Path, registry: &Registry) -> Result<Header, SaveError> {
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
pub(super) fn first_few(ids: &[String]) -> String {
    const SHOWN: usize = 5;
    let shown = ids[..ids.len().min(SHOWN)].join(", ");
    match ids.len().saturating_sub(SHOWN) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}
