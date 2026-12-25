//! Applying edits to a world kept as [`ChunkDiff`]s, without building the world itself.
//!
//! A saved world is made of diffs and the edits made since. [`EditedWorld::apply`] brings every
//! level of detail up to date after each edit, which takes long for many edits. Here only the
//! full-detail chunks matter, and each chunk's edits can be applied apart from the others.
//!
//! [`EditedWorld::apply`]: crate::EditedWorld::apply

use glam::IVec3;
use rustc_hash::FxHashMap;

use crate::chunk::{CHUNK_SIZE, index};
use crate::diff::{ChunkDiff, DiffError};
use crate::edit::EditCommand;
use crate::edited::{for_each_voxel, in_parallel};
use crate::material::MaterialRegistry;
use crate::source::ChunkSource;
use crate::world::{ChunkPos, split};

/// What edits changed in each full-detail chunk. With the generated terrain, it's the whole world.
pub type ChunkDiffs = FxHashMap<ChunkPos, ChunkDiff>;

/// Applies `commands`, in order, to the world that `diffs` make of `base`. Gives the same world as
/// [`EditedWorld::apply`](crate::EditedWorld::apply), and leaves `diffs` alone if it fails.
///
/// The commands must have passed [`EditCommand::validate`].
pub fn replay(
    base: &dyn ChunkSource,
    diffs: &mut ChunkDiffs,
    commands: &[EditCommand],
    materials: &MaterialRegistry,
    threads: usize,
) -> Result<(), DiffError> {
    let mut by_chunk: FxHashMap<ChunkPos, Vec<&EditCommand>> = FxHashMap::default();
    for command in commands {
        let (min, max) = command.shape.bounds();
        let (first, last) = (split(min).0, split(max - 1).0);
        for_each_voxel(first, last + 1, |pos| {
            by_chunk.entry(pos).or_default().push(command);
        });
    }
    let by_chunk: Vec<_> = by_chunk.into_iter().collect();
    let results = in_parallel(&by_chunk, threads, |(pos, commands)| {
        let generated = base.chunk(0, *pos);
        let mut chunk = match diffs.get(pos) {
            Some(diff) => diff.apply_to(&generated, materials)?.0,
            None => generated.clone(),
        };
        let origin = pos * CHUNK_SIZE as i32;
        for command in commands {
            let (min, max) = command.shape.bounds();
            let min = (min - origin).max(IVec3::ZERO);
            let max = (max - origin).min(IVec3::splat(CHUNK_SIZE as i32));
            for_each_voxel(min, max, |p| {
                let i = index(p.x as usize, p.y as usize, p.z as usize);
                chunk.set(i, command.op.apply(chunk.get(i)));
            });
        }
        Ok((*pos, ChunkDiff::between(&generated, &chunk)))
    });
    let results: Vec<_> = results.into_iter().collect::<Result<_, _>>()?;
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
    use super::*;
    use crate::EditedWorld;
    use crate::edit::EditShape;
    use crate::edited::tests::{Flat, place, random_commands, remove};
    use crate::material::testing::{STONE, WOOD, materials};

    fn diffs_of(world: &EditedWorld) -> ChunkDiffs {
        let chunks = world.edited_full_detail().into_iter();
        chunks
            .map(|(node, chunk)| (node.pos, world.diff(node.pos, &chunk)))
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
            replay(&Flat(0), &mut diffs, part, &materials(), 4).unwrap();
            assert_eq!(diffs, diffs_of(&world));
        }
        assert!(diffs.len() > 1);
    }

    #[test]
    fn chunks_restored_to_the_terrain_are_dropped() {
        // A block across the corner of eight chunks, partly in the ground.
        let cell = EditShape::Block(IVec3::splat(15));
        let base = Flat(62);
        let mut diffs = ChunkDiffs::default();
        replay(&base, &mut diffs, &[place(cell, WOOD)], &materials(), 1).unwrap();
        assert_eq!(diffs.len(), 4);
        replay(&base, &mut diffs, &[remove(cell)], &materials(), 1).unwrap();
        // The ground is dug out now.
        assert_eq!(diffs.len(), 4);
        let before = EditedWorld::from_diffs(Flat(62), diffs.clone(), &materials()).unwrap();
        assert!(before.voxel(0, IVec3::new(60, 61, 60)) != STONE);
        // Fill the ground, then clear what ended up above it.
        let fill = (60..62)
            .map(|y| (y, true))
            .chain((62..64).map(|y| (y, false)));
        let commands: Vec<_> = fill
            .flat_map(|(y, solid)| {
                (0..16).map(move |i| {
                    let voxel = EditShape::Voxel(IVec3::new(60 + i % 4, y, 60 + i / 4));
                    if solid {
                        place(voxel, STONE)
                    } else {
                        remove(voxel)
                    }
                })
            })
            .collect();
        replay(&base, &mut diffs, &commands, &materials(), 1).unwrap();
        assert!(diffs.is_empty());
    }
}
