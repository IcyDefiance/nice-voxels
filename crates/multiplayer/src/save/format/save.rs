//! Reading and writing saves. The docs of [`format`](super) describe their bytes.

use super::{
    CRC, Components, START, check_components, check_owner, check_start, damaged, from_bytes, start,
    to_bytes, u32_at, u64_at,
};
use crate::{
    protocol::{MAX_RELIEF, PlayerPose},
    save::SaveError,
};
use nice_voxels_world::{ChunkDiff, ChunkDiffs, ChunkPos, Registry, is_valid_id};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

/// The most characters in a world's name.
pub const MAX_NAME: usize = 60;

const SAVE_MARKER: [u8; 8] = *b"NVXLSAVE";
/// A section's tag, length and checksum.
pub(super) const SECTION_START: usize = 16;
/// Enough of a save to read its header.
pub const HEADER_BYTES: u64 = 4096;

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
