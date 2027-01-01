//! Building a world from its saved edits, all at once.

use super::{EditedWorld, Edits, MAX_LEVEL, coarse_voxel_in};
use crate::chunk::{CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index, position};
use crate::diff::{ChunkDiff, DiffError};
use crate::lod_tree::Node;
use crate::positions::ChunkPos;
use crate::source::ChunkSource;
use fixedbitset::FixedBitSet;
use glam::USizeVec3;
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::sync::Arc;

impl EditedWorld {
    /// The world with the edits in `diffs` already made.
    ///
    /// Coarser levels are rebuilt from the voxels that differ, and come out the same as if the
    /// edits had been applied one by one. Runs on the threads of the current rayon pool.
    ///
    /// The diffs must have passed [`ChunkDiff::validate`].
    pub fn from_diffs(
        base: impl ChunkSource + 'static,
        diffs: impl IntoIterator<Item = (ChunkPos, ChunkDiff)>,
    ) -> Result<Self, DiffError> {
        let diffs: Vec<_> = diffs.into_iter().collect();
        let positions: FxHashSet<_> = diffs.iter().map(|(pos, _)| pos).collect();
        if positions.len() < diffs.len() {
            return Err(DiffError::DuplicateChunk);
        }

        let rebuilt: Vec<_> = diffs
            .par_iter()
            .map(|(pos, diff)| {
                if !pos.is_in_world() {
                    return Err(DiffError::OutsideWorld);
                }

                Ok(rebuild(&base, 0, *pos, diff.changes()?))
            })
            .collect::<Result<_, _>>()?;

        let mut edits = Edits::default();
        let mut above = store(&mut edits, 0, rebuilt);

        for level in 1..=MAX_LEVEL {
            // Brings the changes to the same chunk together, to rebuild each chunk once.
            above.sort_unstable_by_key(|(pos, _)| pos.to_array());

            let rebuilt: Vec<_> = above
                .par_chunk_by(|a, b| a.0 == b.0)
                .map(|group| {
                    let changes = group.iter().flat_map(|(_, changes)| changes);
                    rebuild(&base, level, group[0].0, changes.copied())
                })
                .collect();

            above = store(&mut edits, level, rebuilt);
        }

        let world = Self::new(base);
        *world.write_edits() = edits;
        Ok(world)
    }
}

/// What changes in a chunk: the indices of voxels, and what they become.
type Changes = Vec<(usize, Voxel)>;

/// A chunk with edits made to it.
struct Rebuilt {
    pos: ChunkPos,
    chunk: Chunk,
    /// What the edits change in the chunk's parent.
    above: Changes,
}

/// The chunk at `pos` as generated, with `changes` made to it. `None` if they change nothing.
fn rebuild(
    base: &impl ChunkSource,
    level: u32,
    pos: ChunkPos,
    changes: impl Iterator<Item = (usize, Voxel)>,
) -> Option<Rebuilt> {
    let mut changes = changes.peekable();
    // Before generating the chunk, which takes much longer.
    changes.peek()?;

    let generated = base.chunk(level, pos);
    let mut chunk = generated.clone();
    let mut changed = Vec::new();

    for (i, voxel) in changes {
        if chunk.set(position(i), voxel) {
            changed.push(i);
        }
    }

    if changed.is_empty() {
        return None;
    }

    let above = changes_above(pos, &generated, &chunk, changed.into_iter());
    Some(Rebuilt { pos, chunk, above })
}

/// Stores the chunks of one level in `edits`. Returns what changes in the chunks above them, with the
/// positions of those.
fn store(edits: &mut Edits, level: u32, rebuilt: Vec<Option<Rebuilt>>) -> Vec<(ChunkPos, Changes)> {
    let mut changes = Vec::new();

    for Rebuilt { pos, chunk, above } in rebuilt.into_iter().flatten() {
        edits.insert(Node { level, pos }, Arc::new(chunk));
        changes.push((pos.parent(), above));
    }

    changes
}

/// What edits to the chunk at `pos` change in its parent: the indices of coarse voxels there, and what
/// they become. Each comes once, in order.
///
/// A coarse voxel is only listed if [`coarse_voxel`](crate::lod::coarse_voxel) makes something else of
/// the edited voxels than of the generated ones. `changed` has the indices of the voxels that differ.
fn changes_above(
    pos: ChunkPos,
    generated: &Chunk,
    edited: &Chunk,
    changed: impl Iterator<Item = usize>,
) -> Changes {
    // The parent is twice as wide, so the chunk covers one half of it along each axis.
    let corner = USizeVec3::select(
        pos.half(),
        USizeVec3::splat(CHUNK_SIZE / 2),
        USizeVec3::ZERO,
    );
    let mut above = FixedBitSet::with_capacity(CHUNK_VOLUME);

    for i in changed {
        let coarse = corner + position(i) / 2;
        above.insert(index(coarse.x, coarse.y, coarse.z));
    }

    let change = |i| {
        // The first of the eight voxels under it, in this chunk.
        let first = (position(i) - corner) * 2;
        let voxel = coarse_voxel_in(edited, first);
        let before = coarse_voxel_in(generated, first);

        (voxel != before).then_some((i, voxel))
    };
    above.ones().filter_map(change).collect()
}
