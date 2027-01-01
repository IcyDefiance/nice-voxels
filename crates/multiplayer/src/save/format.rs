//! The bytes of saves and journals.
//!
//! `world.save` holds a whole world, and `world.journal` what happened since. Neither has the
//! generated terrain, only what differs from it. The game generates the rest again from the seed.
//!
//! **Raise [`VERSION`] when anything here changes,** including the types it holds, such as
//! `ChunkDiff` and `EditCommand`, and what applying an edit does. A test notices when the layout
//! does. Files with another version are refused, so an older game never drops what it doesn't know.
//!
//! # How values are written
//!
//! The marker, version, lengths and checksums that hold a file together have a fixed size, with the
//! lowest byte first. The contents between them are written by `serde` in the
//! [format of `postcard`](https://postcard.jamesmunns.com/wire-format), which is compact:
//!
//! | Value | Bytes |
//! | --- | --- |
//! | Whole number | 7 bits in each byte, lowest first. The highest bit says that another byte follows, so numbers below 128 take one. |
//! | Whole number that can be negative | The same, after turning 0, -1, 1, -2, 2 into 0, 1, 2, 3, 4 and so on. |
//! | `u8`, `i8` | One byte, as it is. |
//! | `f32`, `f64` | 4 or 8 bytes, lowest first. |
//! | `bool` | 0 or 1. |
//! | Text, bytes, list or map | How many bytes or entries, then those. |
//! | `Option` | 0 for nothing, or 1 and the value. |
//! | Enum | The number of the variant, from 0, then its fields. |
//! | Struct | Its fields in order. Nothing says what they're called. |
//!
//! Nothing is compressed. All checksums are CRC-32. They notice damage, but not changes made on
//! purpose, so everything is checked again when it's read.
//!
//! # A save
//!
//! | Bytes | Contents |
//! | --- | --- |
//! | 8 | `NVXLSAVE` |
//! | 4 | [`VERSION`] |
//! | the rest | Five sections, in the order below |
//!
//! Each section starts with 16 bytes:
//!
//! | Bytes | Contents |
//! | --- | --- |
//! | 4 | Its name |
//! | 8 | The length of its contents |
//! | 4 | The checksum of the name, the length and the contents |
//!
//! Then come the contents:
//!
//! | Name | Contents |
//! | --- | --- |
//! | `HEAD` | The [`Header`]: the world's name, its seed and generator, the save's id, and when it was saved. The id is written as bytes, so its length of 16 comes first. |
//! | `MATL` | A list of material ids, such as `base:stone`. The first is number 1, as 0 is air. All material numbers in the save and its journal refer to this list. |
//! | `CHNK` | A list of edited chunks, each with its position and its [`ChunkDiff`]. |
//! | `OWNR` | The [`PlayerPose`] of the player who runs the world, if it's known: where they stand and look, and whether they crouch or fly. |
//! | `MODS` | The [`Components`] of mods. |
//!
//! ## Edited chunks
//!
//! A chunk has 62 voxels on each side, and its position counts in chunks. Its voxels are in the
//! order of [`index`](nice_voxels_world::index): along z first, then x, then y, which is up.
//!
//! A [`ChunkDiff`] goes through them in that order, as a list of runs. Each run has three numbers:
//! how many voxels to skip because they're as generated, how many changed, and their material. Here
//! are two voxels of `base:grass` in the chunk at (-1, 0, 2), as all of `CHNK`:
//!
//! ```text
//! 01           one chunk
//! 01 00 04     at (-1, 0, 2)
//! 01           one run
//! 05 02 04     skip 5 voxels, then 2 are of material 4
//! ```
//!
//! ## Components of mods
//!
//! For each kind of component, there's its id, the version of its own format, and the bytes for
//! each entity that has one. Entities have numbers of their own here, as Bevy gives them others in
//! each session. The same number under two kinds is the same entity.
//!
//! Only the mod knows what a component's bytes mean. Here's a single furnace as all of `MODS`,
//! where the mod saves a material and an amount:
//!
//! ```text
//! 01                        one kind of component
//! 0e 6d 79 .. 63 65         its id, with 14 bytes: my_mod:furnace
//! 02                        version 2
//! 01                        one entity has it
//! 00                        entity 0
//! 03                        its component has 3 bytes:
//! 03 ac 02                  material 3, amount 300
//! ```
//!
//! # A journal
//!
//! | Bytes | Contents |
//! | --- | --- |
//! | 8 | `NVXLJRNL` |
//! | 4 | [`VERSION`] |
//! | 16 | The id of the save that it continues, without a length |
//! | 4 | The checksum of that id |
//! | the rest | Batches, each about a second of playing |
//!
//! Each batch starts with 12 bytes:
//!
//! | Bytes | Contents |
//! | --- | --- |
//! | 4 | The length of its contents |
//! | 4 | The checksum of the length |
//! | 4 | The checksum of the contents |
//!
//! Then comes a [`Batch`]: the edits in order, the owner's pose if it was saved then, and the
//! components that changed. Those look as in a save, except that each has an `Option`: 0 means that
//! the entity no longer has the component.
//!
//! Batches are only added to the end of the file, so a crash can only leave the last one incomplete.
//! It's then dropped. But if another batch follows an incomplete one, the file is damaged, and the
//! world is refused. The length has a checksum of its own so that such a later batch can be found.
//!
//! [`ChunkDiff`]: nice_voxels_world::ChunkDiff

mod journal;
mod save;

use super::SaveError;
use crate::protocol::PlayerPose;
use crc::{CRC_32_ISO_HDLC, Crc, Table};
pub use journal::{
    Batch, JOURNAL_START, JournalContents, check_edits, continued_save, read_journal,
    start_journal, write_batch,
};
use nice_voxels_world::is_valid_id;
pub use save::{HEADER_BYTES, Header, MAX_NAME, Save, read_header, read_save, write_save};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

/// The usual CRC-32, as in zip files.
pub(super) static CRC: Crc<u32, Table<16>> = Crc::<u32, Table<16>>::new(&CRC_32_ISO_HDLC);

/// The version of the file format.
pub const VERSION: u32 = 4;

/// Marker and version.
const START: usize = 12;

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

fn check_owner(owner: Option<PlayerPose>) -> Result<(), SaveError> {
    match owner {
        Some(pose) if !pose.is_valid() => Err(damaged("the owner's position is impossible")),
        _ => Ok(()),
    }
}

fn check_components<V>(components: &BTreeMap<String, ComponentValues<V>>) -> Result<(), SaveError> {
    if !components.keys().all(|id| is_valid_id(id)) {
        return Err(damaged("the data of its mods makes no sense"));
    }

    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
