//! The bytes of saves and journals.
//!
//! Both start with a marker and [`VERSION`]. A save then has five sections in a fixed order:
//! header, materials, chunks, owner and the components of mods. A journal has the id of the save it
//! continues, then batches. Everything has a checksum.
//!
//! **Raise [`VERSION`] when anything here changes,** including the types it holds, such as
//! `ChunkDiff` and `EditCommand`, and what applying an edit does. A test notices when the layout
//! does. Files with another version are refused, so an older game never drops what it doesn't know.

use crc::{CRC_32_ISO_HDLC, Crc, Table};
use nice_voxels_world::{
    ChunkDiff, ChunkDiffs, ChunkPos, EditCommand, MaterialRegistry, Registry, is_valid_id,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use uuid::Uuid;

use super::SaveError;
use crate::protocol::{MAX_RELIEF, PlayerPose};

/// The usual CRC-32, as in zip files.
pub(super) static CRC: Crc<u32, Table<16>> = Crc::<u32, Table<16>>::new(&CRC_32_ISO_HDLC);

/// The version of the file format.
pub const VERSION: u32 = 4;
/// The most characters in a world's name.
pub const MAX_NAME: usize = 60;

const SAVE_MARKER: [u8; 8] = *b"NVXLSAVE";
const JOURNAL_MARKER: [u8; 8] = *b"NVXLJRNL";
/// Marker and version.
const START: usize = 12;
/// A section's tag, length and checksum.
const SECTION_START: usize = 16;
/// Enough of a save to read its header.
pub const HEADER_BYTES: u64 = 4096;
/// The start of a journal: marker, version, the save's id and its checksum.
pub const JOURNAL_START: usize = START + 20;
/// A batch's length, the length's checksum, and the contents' checksum.
const BATCH_START: usize = 12;
/// No world gets this many entities, so there are always numbers left for new ones.
const MAX_ENTITY: SavedEntity = SavedEntity(u64::MAX / 2);

/// What's known of a world without reading all of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub seed: u64,
    /// Metres between the lowest and highest possible ground.
    pub relief: f32,
    /// The id of the generator the edits belong to.
    pub generator: String,
    /// Its [`fingerprint`](nice_voxels_world::Generator::fingerprint) when the world was made.
    pub fingerprint: u64,
    /// Different for every save, so a journal can name the one it continues.
    pub id: Uuid,
    /// When it was saved, in seconds since 1970.
    pub saved_at: i64,
}

/// A whole world at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Save {
    pub header: Header,
    /// The ids of the materials when it was saved. The first had number 1.
    pub materials: Vec<String>,
    pub chunks: ChunkDiffs,
    /// Where the player who runs the world was.
    pub owner: Option<PlayerPose>,
    pub components: Components,
}

/// An entity with components of mods. In each session it's another [`Entity`](bevy::prelude::Entity),
/// but this number stays the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SavedEntity(pub u64);

/// What entities have of one kind of component.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComponentValues<V> {
    /// The version of the component's own format.
    pub version: u32,
    pub values: BTreeMap<SavedEntity, V>,
}

impl<V> Default for ComponentValues<V> {
    fn default() -> Self {
        Self {
            version: 0,
            values: BTreeMap::new(),
        }
    }
}

/// The bytes of mods' components, by their ids. [`components`](super::components) gives them a
/// meaning.
pub type Components = BTreeMap<String, ComponentValues<Vec<u8>>>;

/// New values of components, by their ids. `None` for those that were removed.
pub type ComponentChanges = BTreeMap<String, ComponentValues<Option<Vec<u8>>>>;

/// Changes the components of a save.
pub fn apply_changes(components: &mut Components, changes: &ComponentChanges) {
    for (id, changes) in changes {
        let stored = components.entry(id.clone()).or_default();
        stored.version = changes.version;

        for (entity, value) in &changes.values {
            match value {
                Some(value) => stored.values.insert(*entity, value.clone()),
                None => stored.values.remove(entity),
            };
        }
    }

    // A mod that's gone isn't missed if it left nothing.
    components.retain(|_, stored| !stored.values.is_empty());
}

/// What happened in about a second: one entry of a journal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub edits: Vec<EditCommand>,
    pub owner: Option<PlayerPose>,
    pub components: ComponentChanges,
}

impl Batch {
    /// Adds what happened after this batch.
    pub fn add(&mut self, later: Batch) {
        self.edits.extend(later.edits);
        self.owner = later.owner.or(self.owner);

        for (id, later) in later.components {
            let changes = self.components.entry(id).or_default();
            changes.version = later.version;
            changes.values.extend(later.values);
        }
    }
}

/// The contents of a journal.
#[derive(Clone, Debug, PartialEq)]
pub struct JournalContents {
    /// All batches together.
    pub batch: Batch,
    /// How many bytes are complete. Less than all of them if writing the last batch was cut short.
    pub complete: usize,
}

pub(super) fn damaged(what: impl Into<String>) -> SaveError {
    SaveError::Damaged(what.into())
}

pub(super) fn to_bytes(value: &impl Serialize) -> Vec<u8> {
    postcard::to_stdvec(value).expect("saved types can always be written")
}

/// Reads a value that takes up all of `bytes`.
pub(super) fn from_bytes<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, SaveError> {
    match postcard::take_from_bytes(bytes) {
        Ok((value, [])) => Ok(value),
        _ => Err(damaged("unreadable contents")),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The start of a file: the marker and the version.
fn start(marker: [u8; 8]) -> Vec<u8> {
    [&marker[..], &VERSION.to_le_bytes()].concat()
}

/// Checks the marker and the version.
fn check_start(bytes: &[u8], marker: [u8; 8]) -> Result<(), SaveError> {
    if !bytes.starts_with(&marker) {
        return Err(SaveError::NotASave);
    }
    match u32_at(bytes, marker.len()) {
        Some(VERSION) => Ok(()),
        Some(other) => Err(SaveError::Version(other)),
        None => Err(SaveError::NotASave),
    }
}

// ---- Saves ----

fn section_checksum(tag: [u8; 4], contents: &[u8]) -> u32 {
    let mut hasher = CRC.digest();
    hasher.update(&tag);
    hasher.update(&(contents.len() as u64).to_le_bytes());
    hasher.update(contents);
    hasher.finalize()
}

/// Adds a section to `out`: the tag, the length and the checksum, then the contents.
fn write_section(out: &mut Vec<u8>, tag: [u8; 4], value: &impl Serialize) {
    let contents = to_bytes(value);
    out.extend(tag);
    out.extend((contents.len() as u64).to_le_bytes());
    out.extend(section_checksum(tag, &contents).to_le_bytes());
    out.extend(contents);
}

/// Reads the section at the start of `bytes`, and moves past it.
fn read_section<T: DeserializeOwned>(bytes: &mut &[u8], tag: [u8; 4]) -> Result<T, SaveError> {
    let name = String::from_utf8_lossy(&tag).to_lowercase();

    if !bytes.starts_with(&tag) {
        return Err(damaged(format!("the {name} section is missing")));
    }

    let contents = u64_at(bytes, 4)
        .and_then(|length| usize::try_from(length).ok()?.checked_add(SECTION_START))
        .and_then(|end| bytes.get(SECTION_START..end))
        .ok_or_else(|| damaged(format!("the {name} section is cut short")))?;
    if u32_at(bytes, 12) != Some(section_checksum(tag, contents)) {
        return Err(damaged(format!("the {name} section has changed")));
    }

    *bytes = &bytes[SECTION_START + contents.len()..];
    from_bytes(contents)
}

/// The bytes of a save. The same world always gives the same bytes.
pub fn write_save(save: &Save) -> Vec<u8> {
    let mut chunks: Vec<(&ChunkPos, &ChunkDiff)> = save.chunks.iter().collect();
    chunks.sort_unstable_by_key(|(pos, _)| pos.to_array());

    let mut out = start(SAVE_MARKER);
    write_section(&mut out, *b"HEAD", &save.header);
    write_section(&mut out, *b"MATL", &save.materials);
    write_section(&mut out, *b"CHNK", &chunks);
    write_section(&mut out, *b"OWNR", &save.owner);
    write_section(&mut out, *b"MODS", &save.components);

    out
}

/// Reads the header from the first [`HEADER_BYTES`] of a save, or all of it. Checks that the game's
/// plugins still generate the world's terrain.
pub fn read_header(bytes: &[u8], registry: &Registry) -> Result<Header, SaveError> {
    start_of_save(bytes, registry).map(|(header, _)| header)
}

/// The header, and the sections after it.
fn start_of_save<'a>(
    bytes: &'a [u8],
    registry: &Registry,
) -> Result<(Header, &'a [u8]), SaveError> {
    check_start(bytes, SAVE_MARKER)?;
    let mut rest = &bytes[START..];
    let header: Header = read_section(&mut rest, *b"HEAD")?;

    if !(0.0..=MAX_RELIEF).contains(&header.relief)
        || header.name.chars().count() > MAX_NAME
        || !is_valid_id(&header.generator)
    {
        return Err(damaged("impossible settings"));
    }

    match registry.generator(&header.generator) {
        None => Err(SaveError::UnknownGenerator(header.generator)),
        Some(generator) if generator.fingerprint() != header.fingerprint => {
            Err(SaveError::ChangedGenerator(header.generator))
        }
        Some(_) => Ok((header, rest)),
    }
}

/// Reads a save. Doesn't check the list of materials, which `MaterialRegistry::renumber` does, the
/// chunks' contents, which `ChunkDiff` does when it's applied, or the components' bytes, which
/// `SavedTypes` does.
pub fn read_save(bytes: &[u8], registry: &Registry) -> Result<Save, SaveError> {
    let (header, mut rest) = start_of_save(bytes, registry)?;
    let materials = read_section(&mut rest, *b"MATL")?;
    let list: Vec<(ChunkPos, ChunkDiff)> = read_section(&mut rest, *b"CHNK")?;
    let owner = read_section(&mut rest, *b"OWNR")?;
    let components = read_section(&mut rest, *b"MODS")?;
    if !rest.is_empty() {
        return Err(damaged("there's something after its end"));
    }
    check_owner(owner)?;
    check_components(&components)?;

    let count = list.len();
    let chunks: ChunkDiffs = list.into_iter().collect();
    if chunks.len() != count {
        return Err(damaged("a chunk is there twice"));
    }

    Ok(Save {
        header,
        materials,
        chunks,
        owner,
        components,
    })
}

fn check_owner(owner: Option<PlayerPose>) -> Result<(), SaveError> {
    match owner {
        Some(pose) if !pose.is_valid() => Err(damaged("the owner's position is impossible")),
        _ => Ok(()),
    }
}

fn check_components<V>(components: &BTreeMap<String, ComponentValues<V>>) -> Result<(), SaveError> {
    let is_possible = |(id, stored): (&String, &ComponentValues<V>)| {
        is_valid_id(id) && stored.values.keys().all(|entity| *entity < MAX_ENTITY)
    };
    if !components.iter().all(is_possible) {
        return Err(damaged("the data of its mods makes no sense"));
    }

    Ok(())
}

// ---- Journals ----

/// The start of a journal that continues the save with this id.
pub fn start_journal(save: Uuid) -> Vec<u8> {
    let mut out = start(JOURNAL_MARKER);
    out.extend(save.as_bytes());
    out.extend(CRC.checksum(save.as_bytes()).to_le_bytes());
    out
}

/// The bytes of a batch, to add to the end of a journal.
pub fn write_batch(batch: &Batch) -> Vec<u8> {
    let contents = to_bytes(batch);
    let length = u32::try_from(contents.len()).expect("a batch is far smaller than 4 GiB");
    let mut out = length.to_le_bytes().to_vec();
    out.extend(CRC.checksum(&length.to_le_bytes()).to_le_bytes());
    out.extend(CRC.checksum(&contents).to_le_bytes());
    out.extend(contents);
    out
}

/// The contents of the batch at the start of `bytes`, if its length is intact and that many bytes
/// follow. They may be damaged.
fn batch_contents(bytes: &[u8]) -> Option<&[u8]> {
    let length = bytes.get(..4)?;
    if u32_at(bytes, 4)? != CRC.checksum(length) {
        return None;
    }

    let length = u32_at(bytes, 0)? as usize;
    bytes.get(BATCH_START..)?.get(..length)
}

/// The contents of the batch at the start of `bytes`, if it's complete.
fn complete_batch(bytes: &[u8]) -> Option<&[u8]> {
    batch_contents(bytes).filter(|contents| u32_at(bytes, 8) == Some(CRC.checksum(contents)))
}

/// Checks a journal's edits, with the numbers materials have now. They may have any of them, not
/// only those that players can place.
pub fn check_edits(edits: &[EditCommand], materials: &MaterialRegistry) -> Result<(), SaveError> {
    match edits.iter().all(|edit| edit.validate(materials).is_ok()) {
        true => Ok(()),
        false => Err(damaged("the journal has an impossible edit")),
    }
}

/// The id of the save that a journal continues.
pub fn continued_save(bytes: &[u8]) -> Result<Uuid, SaveError> {
    check_start(bytes, JOURNAL_MARKER)?;
    let id: &[u8; 16] = bytes[START..]
        .first_chunk()
        .ok_or_else(|| damaged("the journal is cut short"))?;
    if u32_at(bytes, START + id.len()) != Some(CRC.checksum(id)) {
        return Err(damaged("the start of the journal has changed"));
    }

    Ok(Uuid::from_bytes(*id))
}

/// Reads a journal.
///
/// Each batch reaches the disk before the next is written, so only the last can
/// be incomplete, after a crash. Anything wrong before another batch is damage.
///
/// Doesn't check the edits; see [`check_edits`].
pub fn read_journal(bytes: &[u8]) -> Result<JournalContents, SaveError> {
    continued_save(bytes)?;
    let mut journal = JournalContents {
        batch: Batch::default(),
        complete: JOURNAL_START,
    };

    while let Some(contents) = complete_batch(&bytes[journal.complete..]) {
        let batch: Batch = from_bytes(contents)?;
        check_owner(batch.owner)?;
        check_components(&batch.components)?;
        journal.batch.add(batch);
        journal.complete += BATCH_START + contents.len();
    }

    // Doesn't check the contents: a file could be made so that this takes minutes.
    let after = journal.complete + 1;
    if (after..bytes.len()).any(|at| batch_contents(&bytes[at..]).is_some()) {
        return Err(damaged("part of the journal has changed"));
    }

    Ok(journal)
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::{Arc, LazyLock};

    use bevy::{
        app::App,
        math::{IVec3, dvec3, ivec3},
    };
    use nice_voxels_base::terrain::Hills;
    use nice_voxels_modding::{Game, ModdingPlugin, registered_by};
    use nice_voxels_world::{EditOp, EditShape, MAX_ID_BYTES, MaterialRegistry, Voxel, replay};

    use super::*;
    use crate::save::components::tests::Furnace;

    /// Adds the base blocks and terrain.
    pub fn base(app: &mut App) {
        app.add_plugins((
            ModdingPlugin {
                game: Game {
                    name: "Test",
                    version: "1",
                },
                default_generator: nice_voxels_base::terrain::HILLS,
            },
            nice_voxels_base::blocks::plugin,
            nice_voxels_base::terrain::plugin,
        ));
    }

    /// The base blocks and terrain. One for all tests, as working out a fingerprint takes a moment.
    pub fn registry() -> Arc<Registry> {
        static REGISTRY: LazyLock<Arc<Registry>> = LazyLock::new(|| registered_by(base));
        REGISTRY.clone()
    }

    pub fn terrain(seed: u64, relief: f32) -> Hills {
        Hills::new(seed, relief, [2, 3, 4, 5].map(Voxel::from_number))
    }

    pub fn pose(x: f64) -> PlayerPose {
        PlayerPose {
            feet: dvec3(x, 2.0, 3.0),
            yaw: 1.0,
            pitch: -0.5,
            ..PlayerPose::default()
        }
    }

    pub fn edit(i: i32) -> EditCommand {
        EditCommand {
            shape: EditShape::Voxel(ivec3(i * 7, 200, i % 5)),
            op: EditOp::Place(Voxel::from_number(1 + (i % 8) as u16)),
        }
    }

    pub fn batch(range: std::ops::Range<i32>) -> Batch {
        Batch {
            owner: (range.start % 2 == 0).then(|| pose(range.start.into())),
            components: furnaces(range.start, |i| (i % 3 > 0).then(|| furnace(i))),
            edits: range.map(edit).collect(),
        }
    }

    fn furnace(i: i32) -> Vec<u8> {
        to_bytes(&Furnace {
            ore: Voxel::from_number(1 + (i % 8) as u16),
            amount: i as u32,
        })
    }

    /// What's stored for five entities, which `value` makes from different numbers.
    fn furnaces<V>(start: i32, value: fn(i32) -> V) -> BTreeMap<String, ComponentValues<V>> {
        let values = (0..5).map(|i| (SavedEntity(i as u64), value(start + i)));
        let stored = ComponentValues {
            version: 2,
            values: values.collect(),
        };
        BTreeMap::from([("my_mod:furnace".into(), stored)])
    }

    pub fn save() -> Save {
        let mut chunks = ChunkDiffs::default();
        let edits: Vec<_> = (0..40).map(edit).collect();
        replay(&terrain(3, 30.0), &mut chunks, &edits).unwrap();
        assert!(chunks.len() > 2);
        Save {
            header: Header {
                name: "Tëst".into(),
                seed: 3,
                relief: 30.0,
                generator: "base:hills".into(),
                fingerprint: registry().default_generator().fingerprint(),
                id: Uuid::from_u128(4),
                saved_at: 1_766_500_000,
            },
            materials: registry().materials().ids(),
            chunks,
            owner: Some(pose(1.0)),
            components: furnaces(0, furnace),
        }
    }

    /// If this fails, the layout has changed and saves that players have can't be loaded any more:
    /// raise [`VERSION`], and store the new checksum here.
    #[test]
    fn the_layout_stays_the_same() {
        let mut save = save();
        // Changes with the terrain, not the layout.
        save.header.fingerprint = 0;
        let journal = [
            start_journal(Uuid::from_u128(4)),
            write_batch(&batch(0..20)),
        ]
        .concat();
        let sums = [write_save(&save), journal].map(|bytes| CRC.checksum(&bytes));
        assert_eq!((VERSION, sums), (4, [2_751_609_449, 223_610_920]));
    }

    #[test]
    fn reads_what_it_wrote() {
        let save = save();
        let bytes = write_save(&save);
        assert_eq!(read_save(&bytes, &registry()).unwrap(), save);
        let part = &bytes[..bytes.len().min(HEADER_BYTES as usize)];
        assert_eq!(read_header(part, &registry()).unwrap(), save.header);
    }

    /// The longest name must still fit in what's read for a header.
    #[test]
    fn headers_fit() {
        let mut save = save();
        save.header.name = "\u{1F30B}".repeat(MAX_NAME);
        let bytes = write_save(&save);
        read_header(
            &bytes[..bytes.len().min(HEADER_BYTES as usize)],
            &registry(),
        )
        .unwrap();
        save.header.generator = "x".repeat(MAX_ID_BYTES);
        assert!(START + SECTION_START + to_bytes(&save.header).len() < HEADER_BYTES as usize);
    }

    #[test]
    fn a_changed_or_missing_byte_is_noticed_anywhere() {
        let bytes = write_save(&save());
        for i in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[i] ^= 1 << (i % 8);
            assert!(read_save(&changed, &registry()).is_err(), "byte {i}");
            assert!(read_save(&bytes[..i], &registry()).is_err(), "cut at {i}");
        }
        assert!(read_save(&[&bytes[..], &[0]].concat(), &registry()).is_err());
    }

    #[test]
    fn other_versions_and_generators_are_refused() {
        let mut bytes = write_save(&save());
        for (version, word) in [(0, "older"), (VERSION + 1, "newer")] {
            bytes[8..12].copy_from_slice(&version.to_le_bytes());
            let error = read_save(&bytes, &registry()).unwrap_err();
            assert!(matches!(error, SaveError::Version(v) if v == version));
            assert!(error.to_string().contains(word), "{error}");
        }
        let mut other = save();
        other.header.fingerprint ^= 1;
        let error = read_save(&write_save(&other), &registry()).unwrap_err();
        assert!(matches!(error, SaveError::ChangedGenerator(id) if id == "base:hills"));
        other.header.generator = "my_mod:islands".into();
        let error = read_save(&write_save(&other), &registry()).unwrap_err();
        assert!(matches!(error, SaveError::UnknownGenerator(id) if id == "my_mod:islands"));
    }

    #[test]
    fn impossible_values_are_refused() {
        for change in [
            |s: &mut Save| s.header.relief = f32::NAN,
            |s: &mut Save| s.header.relief = -1.0,
            |s: &mut Save| s.header.generator = "\u{1b}[2J".into(),
            |s: &mut Save| s.header.name = "x".repeat(MAX_NAME + 1),
            |s: &mut Save| s.owner = Some(pose(f64::INFINITY)),
            |s: &mut Save| _ = s.components.insert("\u{1b}[2J".into(), Default::default()),
            |s: &mut Save| {
                let furnaces = s.components.get_mut("my_mod:furnace").unwrap();
                furnaces.values.insert(SavedEntity(u64::MAX), vec![]);
            },
        ] {
            let mut bad = save();
            change(&mut bad);
            let error = read_save(&write_save(&bad), &registry()).unwrap_err();
            assert!(matches!(error, SaveError::Damaged(_)), "{error}");
        }
    }

    /// The journal of three batches, and where each ends.
    fn journal() -> (Vec<u8>, Vec<usize>) {
        let mut bytes = start_journal(Uuid::from_u128(4));
        let mut ends = vec![bytes.len()];
        for range in [0..3, 3..10, 10..11] {
            bytes.extend(write_batch(&batch(range)));
            ends.push(bytes.len());
        }
        (bytes, ends)
    }

    #[test]
    fn a_journal_cut_anywhere_keeps_its_complete_batches() {
        let (bytes, ends) = journal();
        let counts = [0, 3, 10, 11];
        for cut in ends[0]..=bytes.len() {
            let whole = ends.iter().rposition(|end| *end <= cut).unwrap();
            // What a crash leaves can also be zeros, or old contents of the disk.
            for tail in [0x00, 0xA7] {
                let mut left = bytes[..cut].to_vec();
                let filled = if cut == bytes.len() {
                    0
                } else {
                    bytes.len() - cut
                };
                left.extend(std::iter::repeat_n(tail, filled));
                // The padding may happen to be what was cut off.
                let next = ends.get(whole + 1).copied().unwrap_or(bytes.len());
                if left[..next] == bytes[..next] {
                    continue;
                }
                let read = read_journal(&left).unwrap();
                assert_eq!(read.batch.edits.len(), counts[whole], "cut at {cut}");
                assert_eq!(read.complete, ends[whole]);
            }
            let read = read_journal(&bytes[..cut]).unwrap();
            assert_eq!(
                read.batch.edits,
                (0..counts[whole])
                    .map(|i| edit(i as i32))
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(read_journal(&bytes).unwrap().batch.owner, Some(pose(10.0)));
        assert!((0..ends[0]).all(|cut| read_journal(&bytes[..cut]).is_err()));
    }

    #[test]
    fn damage_before_a_good_batch_is_an_error() {
        let (bytes, ends) = journal();
        for i in 0..ends[2] {
            let mut changed = bytes.clone();
            changed[i] ^= 0x10;
            assert!(read_journal(&changed).is_err(), "byte {i}");
        }
        // The last batch can't be told from one that wasn't finished.
        for i in ends[2]..bytes.len() {
            let mut changed = bytes.clone();
            changed[i] ^= 0x10;
            assert_eq!(read_journal(&changed).unwrap().batch.edits.len(), 10);
        }
        // Two damaged batches at the end aren't one that wasn't finished.
        let mut changed = bytes;
        changed[ends[2] - 1] ^= 0x10;
        changed[ends[3] - 1] ^= 0x10;
        assert!(read_journal(&changed).is_err());
    }

    #[test]
    fn impossible_edits_are_refused() {
        let far = EditCommand {
            shape: EditShape::Voxel(IVec3::MAX),
            ..edit(0)
        };
        let batch = Batch {
            edits: vec![far],
            ..Batch::default()
        };
        let bytes = [start_journal(Uuid::from_u128(1)), write_batch(&batch)].concat();
        assert!(matches!(
            check_edits(
                &read_journal(&bytes).unwrap().batch.edits,
                registry().materials()
            ),
            Err(SaveError::Damaged(_))
        ));
    }

    /// Someone may have placed them when that was still allowed.
    #[test]
    fn journals_keep_materials_that_players_can_no_longer_place() {
        let mut registry = MaterialRegistry::default();
        for mut material in nice_voxels_base::blocks::materials() {
            material.placeable = false;
            registry.register(material).unwrap();
        }
        let bytes = [start_journal(Uuid::from_u128(1)), write_batch(&batch(0..8))].concat();
        let read = read_journal(&bytes).unwrap().batch;
        assert_eq!(read.edits.len(), 8);
        check_edits(&read.edits, &registry).unwrap();
        let unknown = MaterialRegistry::default();
        assert!(matches!(
            check_edits(&read.edits, &unknown),
            Err(SaveError::Damaged(_))
        ));
    }
}
