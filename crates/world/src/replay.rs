//! Applying edits to a world kept as [`ChunkDiff`]s, without building the world itself.
//!
//! A saved world is made of diffs and the edits made since. [`EditedWorld::apply`] brings every
//! level of detail up to date after each edit, which takes long for many edits. Here only the
//! full-detail chunks matter, and each chunk's edits can be applied apart from the others.
//!
//! [`EditedWorld::apply`]: crate::EditedWorld::apply

use glam::IVec3;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::chunk::CHUNK_SIZE;
use crate::diff::{ChunkDiff, ChunkDiffs, DiffError};
use crate::edit::EditCommand;
use crate::positions::{ChunkPos, chunks_in, voxels_in};
use crate::source::ChunkSource;

/// Applies `commands`, in order, to the world that `diffs` make of `base`. Gives the same world as
/// [`EditedWorld::apply`](crate::EditedWorld::apply), and leaves `diffs` alone if it fails.
/// Runs on the threads of the current rayon pool.
///
/// The commands must have passed [`EditCommand::validate`], and the diffs
/// [`ChunkDiff::validate`].
pub fn replay(
    base: &dyn ChunkSource,
    diffs: &mut ChunkDiffs,
    commands: &[EditCommand],
) -> Result<(), DiffError> {
    // The edits to each chunk, in order.
    let mut by_chunk: FxHashMap<ChunkPos, Vec<&EditCommand>> = FxHashMap::default();
    for command in commands {
        let (min, max) = command.shape.bounds();
        for pos in chunks_in(min, max) {
            by_chunk.entry(pos).or_default().push(command);
        }
    }

    let results: Vec<_> = by_chunk
        .par_iter()
        .map(|(pos, commands)| {
            let generated = base.chunk(0, *pos);
            let mut chunk = match diffs.get(pos) {
                Some(diff) => diff.apply_to(&generated)?,
                None => generated.clone(),
            };

            let origin = pos.origin();
            for command in commands {
                let (min, max) = command.shape.bounds();
                // The part of the edit in this chunk.
                let min = (min - origin).max(IVec3::ZERO);
                let max = (max - origin).min(IVec3::splat(CHUNK_SIZE as i32));

                for local in voxels_in(min, max).map(|local| local.as_usizevec3()) {
                    chunk.set(local, command.op.apply(chunk.get(local)));
                }
            }

            Ok((*pos, ChunkDiff::between(&generated, &chunk)))
        })
        .collect::<Result<_, _>>()?;

    for (pos, diff) in results {
        if diff.is_empty() {
            diffs.remove(&pos);
        } else {
            diffs.insert(pos, diff);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use glam::ivec3;

    use super::*;
    use crate::EditedWorld;
    use crate::chunk::CHUNK_VOLUME;
    use crate::edit::EditShape;
    use crate::edited::tests::{Flat, place, random_commands, remove};
    use crate::material::testing::{STONE, WOOD};

    fn diffs_of(world: &EditedWorld) -> ChunkDiffs {
        let chunks = world.edited_full_detail().into_iter();
        chunks
            .map(|(pos, chunk)| (pos, world.diff(pos, &chunk)))
            .filter(|(_, diff)| !diff.is_empty())
            .collect()
    }

    #[test]
    fn gives_the_same_world_as_applying_one_by_one() {
        let commands = random_commands(5, 3000);
        let world = EditedWorld::new(Flat(0));
        let mut diffs = ChunkDiffs::default();
        // In parts, so that later ones start from earlier results.
        for part in commands.chunks(1100) {
            part.iter().for_each(|c| {
                world.apply(c);
            });
            replay(&Flat(0), &mut diffs, part).unwrap();
            assert_eq!(diffs, diffs_of(&world));
        }
        assert!(diffs.len() > 1);
    }

    #[test]
    fn chunks_restored_to_the_terrain_are_dropped() {
        // A block across the corner of eight chunks, with its lower half in the ground.
        let base = Flat(62);
        let block = EditShape::Block(IVec3::splat(15));
        let (min, max) = block.bounds();
        let mut diffs = ChunkDiffs::default();

        // Only the upper four chunks had room for it.
        replay(&base, &mut diffs, &[place(block, WOOD)]).unwrap();
        assert_eq!(diffs.len(), 4);

        // Leaves a hole in the lower four.
        replay(&base, &mut diffs, &[remove(block)]).unwrap();
        assert_eq!(diffs.len(), 4);
        assert!(diffs.keys().all(|pos| pos.y == 0));

        let fill: Vec<_> = voxels_in(min, max.with_y(62))
            .map(|voxel| place(EditShape::Voxel(voxel), STONE))
            .collect();
        replay(&base, &mut diffs, &fill).unwrap();
        assert!(diffs.is_empty());
    }

    #[test]
    fn a_bad_diff_changes_nothing() {
        // Two runs that together are longer than a chunk.
        let volume = CHUNK_VOLUME as u32;
        let bytes = postcard::to_stdvec(&[(0, volume, STONE), (0, 1, STONE)].to_vec()).unwrap();
        let bad: ChunkDiff = postcard::from_bytes(&bytes).unwrap();
        let mut diffs = ChunkDiffs::from_iter([(ChunkPos::ZERO, bad)]);
        let before = diffs.clone();

        let far = EditShape::Voxel(ivec3(500, 0, 0));
        let near = EditShape::Voxel(IVec3::ZERO);
        let result = replay(&Flat(0), &mut diffs, &[place(far, WOOD), place(near, WOOD)]);
        assert_eq!(result, Err(DiffError::OutsideChunk));
        assert_eq!(diffs, before);
    }
}
