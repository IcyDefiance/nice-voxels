//! What edits changed in a chunk, compared with the terrain as generated.
//!
//! This is how the edited world is sent to a joining client, which generates the terrain itself.
//! It can come from an untrusted peer: [`ChunkDiff::validate`] checks the materials, and
//! [`ChunkDiff::apply_to`] everything else.

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::chunk::{AIR, CHUNK_VOLUME, Chunk, Voxel, position};
use crate::material::MaterialRegistry;
use crate::positions::ChunkPos;

/// A row of voxels that changed to the same material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Run {
    /// How many unchanged voxels come before it.
    skip: u32,
    /// How many voxels changed.
    length: u32,
    /// What they are now.
    voxel: Voxel,
}

/// The voxels of a chunk that differ from the generated ones, as runs in
/// [`index`](crate::index) order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkDiff {
    runs: Vec<Run>,
}

impl ChunkDiff {
    /// The changes that turn `generated` into `edited`.
    pub fn between(generated: &Chunk, edited: &Chunk) -> Self {
        let (generated, edited) = (generated.voxels(), edited.voxels());
        let mut runs: Vec<Run> = Vec::new();
        let mut end_of_last = 0;

        for (i, (&old, &new)) in generated.iter().zip(&edited).enumerate() {
            if old == new {
                continue;
            }

            match runs.last_mut() {
                Some(run) if end_of_last == i && run.voxel == new => run.length += 1,
                _ => runs.push(Run {
                    skip: (i - end_of_last) as u32,
                    length: 1,
                    voxel: new,
                }),
            }

            end_of_last = i + 1;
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

    /// Checks that every voxel is of one of `materials`, or air. Differences from an untrusted source
    /// need this before they're applied.
    pub fn validate(&self, materials: &MaterialRegistry) -> Result<(), DiffError> {
        for run in &self.runs {
            if run.voxel != AIR && materials.get(run.voxel).is_none() {
                return Err(DiffError::UnknownMaterial(run.voxel));
            }
        }

        Ok(())
    }

    /// The indices of the voxels that differ, in order, and what they become. Fails if a run doesn't fit
    /// in the chunk.
    pub(crate) fn changes(&self) -> Result<impl Iterator<Item = (usize, Voxel)>, DiffError> {
        let mut left = CHUNK_VOLUME;

        for run in &self.runs {
            // Can't overflow, as `usize` has 64 bits.
            let taken = run.skip as usize + run.length as usize;
            if taken > left || run.length == 0 {
                return Err(DiffError::OutsideChunk);
            }
            left -= taken;
        }

        let mut end = 0;
        Ok(self.runs.iter().flat_map(move |run| {
            let start = end + run.skip as usize;
            end = start + run.length as usize;
            (start..end).map(|i| (i, run.voxel))
        }))
    }

    /// The edited chunk, given the generated one. Fails if a run doesn't fit in the chunk, but doesn't
    /// check the materials, as [`validate`](Self::validate) does.
    pub fn apply_to(&self, generated: &Chunk) -> Result<Chunk, DiffError> {
        let mut chunk = generated.clone();

        for (i, voxel) in self.changes()? {
            chunk.set(position(i), voxel);
        }

        Ok(chunk)
    }
}

/// What edits changed in each full-detail chunk. With the generated terrain, it's the whole world.
pub type ChunkDiffs = FxHashMap<ChunkPos, ChunkDiff>;

/// Why a [`ChunkDiff`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum DiffError {
    /// A run is empty or ends outside the chunk.
    #[error("a run doesn't fit in the chunk")]
    OutsideChunk,
    /// The chunk is beyond [`WORLD_LIMIT`](crate::WORLD_LIMIT).
    #[error("a chunk is outside the world")]
    OutsideWorld,
    /// The same chunk came twice.
    #[error("a chunk came twice")]
    DuplicateChunk,
    /// A number without a material.
    #[error("unknown material {}", .0.number())]
    UnknownMaterial(Voxel),
}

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
            edited.set(position(i), voxel);
        }
        let diff = ChunkDiff::between(&generated, &edited);
        assert_eq!(diff.runs.len(), 4);
        let result = diff.apply_to(&generated).unwrap();
        assert!(result.voxels() == edited.voxels());
        assert!(diff.changes().unwrap().map(|(i, _)| i).eq(changed));
        assert!(ChunkDiff::between(&edited, &edited).is_empty());
    }

    #[test]
    fn refuses_bad_runs() {
        let volume = CHUNK_VOLUME as u32;
        for runs in [
            vec![run(0, volume + 1, WOOD)],
            vec![run(volume, 1, WOOD)],
            vec![run(u32::MAX, u32::MAX, WOOD)],
            vec![run(0, 0, WOOD)],
        ] {
            let result = ChunkDiff { runs }.apply_to(&Chunk::AIR);
            assert_eq!(result.unwrap_err(), DiffError::OutsideChunk);
        }

        let all = ChunkDiff {
            runs: vec![run(0, volume, WOOD)],
        };
        assert!(all.apply_to(&Chunk::AIR).unwrap().is_all(WOOD));
    }

    #[test]
    fn refuses_unknown_materials() {
        let check = |last| {
            let runs = vec![run(0, 1, WOOD), run(3, 2, AIR), run(0, 1, last)];
            ChunkDiff { runs }.validate(&materials())
        };

        // Players can't place this one, but it exists.
        assert_eq!(check(LOCKED), Ok(()));
        assert_eq!(check(UNKNOWN), Err(DiffError::UnknownMaterial(UNKNOWN)));
    }
}
