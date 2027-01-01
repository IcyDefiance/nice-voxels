//! Reading and writing journals. The docs of [`format`](super) describe their bytes.

use super::{
    CRC, ComponentChanges, START, check_components, check_owner, check_start, damaged, from_bytes,
    start, to_bytes, u32_at,
};
use crate::{protocol::PlayerPose, save::SaveError};
use nice_voxels_world::{EditCommand, MaterialRegistry};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const JOURNAL_MARKER: [u8; 8] = *b"NVXLJRNL";
/// The start of a journal: marker, version, the save's id and its checksum.
pub const JOURNAL_START: usize = START + 20;
/// A batch's length, the length's checksum, and the contents' checksum.
const BATCH_START: usize = 12;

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
