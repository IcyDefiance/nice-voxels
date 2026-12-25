//! What edits changed in a chunk, compared with the terrain as generated.
//!
//! This is how the edited world is sent to a joining client, which generates the terrain itself.
//! It can come from an untrusted peer, so [`ChunkDiff::apply_to`] checks everything.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::chunk::{AIR, CHUNK_VOLUME, Chunk, Voxel};
use crate::material::MaterialRegistry;

/// The voxels of a chunk that differ from the generated ones, as runs in
/// [`index`](crate::index) order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkDiff {
    runs: Vec<Run>,
}

/// `length` voxels of one material, after `skip` unchanged ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Run {
    skip: u32,
    length: u32,
    voxel: Voxel,
}

impl ChunkDiff {
    /// The changes that turn `generated` into `edited`.
    pub fn between(generated: &Chunk, edited: &Chunk) -> Self {
        let (mut from, mut to) = (vec![AIR; CHUNK_VOLUME], vec![AIR; CHUNK_VOLUME]);
        generated.unpack(&mut from);
        edited.unpack(&mut to);
        let mut runs: Vec<Run> = Vec::new();
        // The end of the last run.
        let mut end = 0;
        for (i, (&old, &new)) in from.iter().zip(&to).enumerate() {
            if old == new {
                continue;
            }
            match runs.last_mut() {
                Some(run) if end == i && run.voxel == new => run.length += 1,
                _ => runs.push(Run {
                    skip: (i - end) as u32,
                    length: 1,
                    voxel: new,
                }),
            }
            end = i + 1;
        }
        Self { runs }
    }

    /// The material of each run.
    pub(crate) fn voxels_mut(&mut self) -> impl Iterator<Item = &mut Voxel> {
        self.runs.iter_mut().map(|run| &mut run.voxel)
    }

    /// How many of the changed voxels are now of this material.
    pub fn count(&self, voxel: Voxel) -> usize {
        let runs = self.runs.iter().filter(|run| run.voxel == voxel);
        runs.map(|run| run.length as usize).sum()
    }

    /// Whether nothing differs.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Calls `f` with the start, end and material of each run, after checking them all.
    fn for_each_run(
        &self,
        materials: &MaterialRegistry,
        mut f: impl FnMut(usize, usize, Voxel),
    ) -> Result<(), DiffError> {
        let mut end = 0usize;
        for run in &self.runs {
            if run.voxel != AIR && materials.get(run.voxel).is_none() {
                return Err(DiffError::UnknownMaterial(run.voxel));
            }
            // Can't overflow: `end` is at most `CHUNK_VOLUME`, and `usize` has 64 bits.
            let start = end + run.skip as usize;
            end = start + run.length as usize;
            if end > CHUNK_VOLUME || run.length == 0 {
                return Err(DiffError::OutsideChunk);
            }
            f(start, end, run.voxel);
        }
        Ok(())
    }

    /// The edited chunk, given the generated one, and the indices of the voxels that differ. Every
    /// voxel must be of one of `materials`.
    pub fn apply_to(
        &self,
        generated: &Chunk,
        materials: &MaterialRegistry,
    ) -> Result<(Chunk, Vec<usize>), DiffError> {
        let mut voxels = vec![AIR; CHUNK_VOLUME];
        generated.unpack(&mut voxels);
        let mut changed = Vec::new();
        self.for_each_run(materials, |start, end, voxel| {
            voxels[start..end].fill(voxel);
            changed.extend(start..end);
        })?;
        Ok((Chunk::from_dense(&voxels), changed))
    }
}

/// Why a [`ChunkDiff`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffError {
    /// A run is empty or ends outside the chunk.
    OutsideChunk,
    /// The chunk is beyond [`WORLD_LIMIT`](crate::WORLD_LIMIT).
    OutsideWorld,
    /// The same chunk came twice.
    DuplicateChunk,
    /// A number without a material.
    UnknownMaterial(Voxel),
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiffError::OutsideChunk => write!(f, "a run doesn't fit in the chunk"),
            DiffError::OutsideWorld => write!(f, "a chunk is outside the world"),
            DiffError::DuplicateChunk => write!(f, "a chunk came twice"),
            DiffError::UnknownMaterial(v) => write!(f, "unknown material {}", v.number()),
        }
    }
}

impl std::error::Error for DiffError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::testing::{BRICK, LOCKED, STONE, WOOD, materials};

    const UNKNOWN: Voxel = Voxel::from_number(LOCKED.number() + 1);

    fn run(skip: u32, length: u32, voxel: Voxel) -> Run {
        Run {
            skip,
            length,
            voxel,
        }
    }

    #[test]
    fn turns_one_chunk_into_the_other() {
        let generated = Chunk::Uniform(STONE);
        let mut edited = generated.clone();
        let changed = [0, 1, 2, 500, 501, CHUNK_VOLUME - 1];
        for (i, voxel) in changed.into_iter().zip([WOOD, WOOD, BRICK, AIR, AIR, WOOD]) {
            edited.set(i, voxel);
        }
        let diff = ChunkDiff::between(&generated, &edited);
        assert_eq!(diff.runs.len(), 4);
        let (result, indices) = diff.apply_to(&generated, &materials()).unwrap();
        assert!((0..CHUNK_VOLUME).all(|i| result.get(i) == edited.get(i)));
        assert_eq!(indices, changed);
        assert!(ChunkDiff::between(&edited, &edited).is_empty());
    }

    #[test]
    fn refuses_bad_runs() {
        let volume = CHUNK_VOLUME as u32;
        for (runs, error) in [
            (vec![run(0, volume + 1, WOOD)], DiffError::OutsideChunk),
            (vec![run(volume, 1, WOOD)], DiffError::OutsideChunk),
            (vec![run(u32::MAX, u32::MAX, WOOD)], DiffError::OutsideChunk),
            (vec![run(0, 0, WOOD)], DiffError::OutsideChunk),
            (
                vec![run(0, 1, UNKNOWN)],
                DiffError::UnknownMaterial(UNKNOWN),
            ),
        ] {
            assert_eq!(
                ChunkDiff { runs }.apply_to(&Chunk::AIR, &materials()),
                Err(error)
            );
        }
        // Players can't place the last material, but it exists.
        let all = ChunkDiff {
            runs: vec![run(0, volume, LOCKED)],
        };
        assert_eq!(
            all.apply_to(&Chunk::AIR, &materials()).unwrap().0,
            Chunk::Uniform(LOCKED)
        );
    }
}
