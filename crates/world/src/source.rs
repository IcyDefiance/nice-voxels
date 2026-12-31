//! Where chunks come from, and how neighbouring chunks at different LOD levels fit together.
//!
//! The renderer, and later the server, ask a [`ChunkSource`] for voxels. They don't care whether
//! those come from the terrain generator or from saved edits.

use std::ops::Range;

use glam::ivec3;
use thiserror::Error;

use crate::chunk::{AIR, Chunk, Voxel};
use crate::face_mask::FaceMask;
use crate::positions::{ChunkPos, Face, VoxelPos};

/// Why a [`ChunkSource`] can no longer make its voxels. Its text is for the player, as part of a
/// sentence.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("the terrain \"{generator}\" stopped working: {reason}")]
pub struct SourceFailed {
    /// The id of the generator that made the source.
    pub generator: String,
    pub reason: String,
}

/// Provides voxels at any LOD level.
///
/// A level k voxel is 2ᵏ voxels wide, and the level k chunk at `pos` covers the eight level k−1
/// chunks from `pos * 2`.
pub trait ChunkSource: Send + Sync {
    /// The chunk at `pos` of LOD level `level`.
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk;

    /// The solid voxels in the outer layer on the `face` side of that chunk.
    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        let origin = pos.origin();

        FaceMask::from_fn(face, |p| self.voxel(level, origin + p.as_ivec3()) != AIR)
    }

    /// The voxel at `p`, in voxels of LOD level `level`. Must be the same as in the chunk there.
    ///
    /// This has to be fast, so don't build a chunk for it.
    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel;

    /// Whether any full-detail voxel from `min` (inclusive) to `max` (exclusive) is solid.
    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        (min.y..max.y).any(|y| {
            (min.x..max.x).any(|x| (min.z..max.z).any(|z| self.voxel(0, ivec3(x, y, z)) != AIR))
        })
    }

    /// The heights, in full-detail voxels, that can hold any surface. Everything below is solid
    /// and everything from the end up is air.
    fn surface_range(&self) -> Range<i32>;

    /// Why the voxels can't be trusted, if the source stopped working. That's for good.
    ///
    /// A source that comes from a mod can fail at any time, but the methods above always answer:
    /// with solid ground up to the end of [`surface_range`](Self::surface_range), once it has. So
    /// whoever keeps something made from the voxels has to ask this afterwards, and throw it away.
    /// It's already known here when a wrong answer is returned.
    fn failure(&self) -> Option<SourceFailed> {
        None
    }
}

/// So that generators, which are chosen while running, fit where any other source does. Passes on
/// every method, as the trait's own versions of them are slower.
impl ChunkSource for Box<dyn ChunkSource> {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        (**self).chunk(level, pos)
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        (**self).face_mask(level, pos, face)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        (**self).voxel(level, p)
    }

    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        (**self).any_solid(min, max)
    }

    fn surface_range(&self) -> Range<i32> {
        (**self).surface_range()
    }

    fn failure(&self) -> Option<SourceFailed> {
        (**self).failure()
    }
}

/// The height above the highest solid full-detail voxel in a column. Tries every voxel from the top
/// of the [`surface_range`](ChunkSource::surface_range), so it isn't fast.
pub fn ground(source: &dyn ChunkSource, x: i32, z: i32) -> i32 {
    let range = source.surface_range();
    let solid = |&y: &i32| source.voxel(0, ivec3(x, y, z)) != AIR;

    range
        .clone()
        .rev()
        .find(solid)
        .map_or(range.start, |y| y + 1)
}

/// What a chunk should cull its border faces against, one mask for each of [`Face::ALL`].
///
/// A neighbour may be drawn at the same LOD level, one level finer or one coarser, and its
/// surface differs slightly between them. A voxel counts as solid here only if it's solid at all
/// of those levels. So whichever level the neighbour is drawn at, there is a face wherever it has
/// air, and no gap to see through. The mesh never depends on what is drawn next to it.
///
/// `top_level` is the coarsest level in use.
pub fn border_masks(
    source: &dyn ChunkSource,
    level: u32,
    pos: ChunkPos,
    top_level: u32,
) -> [FaceMask; 6] {
    Face::ALL.map(|face| {
        let axis = face.axis();
        let neighbour = pos + face.direction();
        // The neighbour's layer that touches this chunk.
        let touching = face.opposite();
        let mut mask = source.face_mask(level, neighbour, touching);

        // If both chunks share a parent, the neighbour can't be drawn at the coarser level.
        let parent = neighbour.parent();
        if level < top_level && parent != pos.parent() {
            let coarse = source.face_mask(level + 1, parent, touching);
            mask.and_coarser(&coarse, axis, neighbour.half());
        }

        if level > 0 {
            for child in neighbour.children() {
                // Only the four that touch this chunk.
                if (child + touching.direction()).parent() == pos {
                    let fine = source.face_mask(level - 1, child, touching);
                    mask.and_finer(&fine, axis, child.half());
                }
            }
        }

        mask
    })
}

#[cfg(test)]
mod tests {
    use glam::IVec3;

    use super::*;
    use crate::bumps::Bumps;
    use crate::chunk::CHUNK_SIZE;
    use crate::face_mask::row_bit;
    use crate::mesh::ChunkMesher;
    use crate::positions::{Axis, local_pos};

    #[test]
    fn face_masks_match_chunks() {
        let source = Bumps::new(7, 30.0);
        for level in 0..3 {
            for y in -1..=1 {
                let pos = ChunkPos::new(1, y, -2);
                let chunk = source.chunk(level, pos);
                for face in Face::ALL {
                    let mask = source.face_mask(level, pos, face);
                    assert_eq!(mask, chunk.face_mask(face), "{level} {pos:?} {face:?}");
                }
            }
        }
    }

    /// Checks every bit, so that no faces are drawn without need either.
    #[test]
    fn border_masks_are_solid_at_every_possible_level() {
        const TOP_LEVEL: u32 = 2;
        let source = Bumps::new(7, 30.0);
        let solid = |level, p| source.voxel(level, p) != AIR;
        // Voxels that are solid at their own level, but not at the coarser or finer one.
        let mut cleared = [0; 2];

        for level in 0..=TOP_LEVEL {
            for (x, y, z) in (-1..=0).flat_map(|x| (-1..=0).map(move |y| (x, y, 1 - x))) {
                let pos = ChunkPos::new(x, y, z);
                let masks = border_masks(&source, level, pos, TOP_LEVEL);

                for (face, mask) in Face::ALL.into_iter().zip(masks) {
                    let neighbour = pos + face.direction();
                    let coarser = level < TOP_LEVEL && neighbour.parent() != pos.parent();
                    let layer = face.opposite().layer();

                    for (row, bit) in
                        (0..CHUNK_SIZE).flat_map(|r| (0..CHUNK_SIZE).map(move |b| (r, b)))
                    {
                        let local = match face.axis() {
                            Axis::X => local_pos(layer, row, bit),
                            Axis::Y => local_pos(row, layer, bit),
                            Axis::Z => local_pos(bit, row, layer),
                        };
                        let p = neighbour.origin() + local.as_ivec3();
                        let same = solid(level, p);
                        let coarse = !coarser || solid(level + 1, p.div_euclid(IVec3::splat(2)));
                        // The finer voxels in `p` that touch the chunk.
                        let fine = level == 0
                            || (0..8)
                                .map(|i| p * 2 + ivec3(i & 1, i >> 1 & 1, i >> 2))
                                .filter(|&f| {
                                    let beside = f - face.direction();
                                    beside.div_euclid(IVec3::splat(2)) != p
                                })
                                .all(|f| solid(level - 1, f));

                        let expected = same && coarse && fine;
                        let actual = mask.get(row, bit);
                        assert_eq!(actual, expected, "{level} {p:?} {face:?}");
                        cleared[0] += u32::from(same && !coarse);
                        cleared[1] += u32::from(same && !fine);
                    }
                }
            }
        }

        assert!(cleared.iter().all(|&c| c > 100), "{cleared:?}");
    }

    /// Which cells on the `face` side of a chunk have a face pointing out of it.
    fn drawn_faces(source: &dyn ChunkSource, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        let mut mesher = ChunkMesher::new();
        let borders = border_masks(source, level, pos, 9);
        mesher.mesh(&source.chunk(level, pos), &borders);
        // The mesher has names of its own.
        let drawn = match face {
            Face::NegX => binary_greedy_meshing::Face::Left,
            Face::PosX => binary_greedy_meshing::Face::Right,
            Face::NegY => binary_greedy_meshing::Face::Down,
            Face::PosY => binary_greedy_meshing::Face::Up,
            Face::NegZ => binary_greedy_meshing::Face::Back,
            Face::PosZ => binary_greedy_meshing::Face::Front,
        };
        let axis = face.axis();
        let plane = if face.layer() == 0 {
            0
        } else {
            CHUNK_SIZE as u32
        };
        let mut rows = [0; CHUNK_SIZE];
        for quad in &mesher.quads()[drawn as usize] {
            let corners = drawn
                .vertices_packed(*quad)
                .map(|v| glam::UVec3::from(v.xyz()));
            let min = corners.into_iter().reduce(|a, b| a.min(b)).unwrap();
            let max = corners.into_iter().reduce(|a, b| a.max(b)).unwrap();
            if min[axis as usize] != plane {
                continue;
            }
            let (r0, b0) = row_bit(axis, min.as_ivec3());
            let (r1, b1) = row_bit(axis, max.as_ivec3());
            for row in &mut rows[r0..r1] {
                *row |= ((1 << (b1 - b0)) - 1) << b0;
            }
        }
        FaceMask::from_rows(rows)
    }

    /// Checks that every step between air and solid across the border has a face, for a chunk at
    /// `level` and the neighbour on its `face` side drawn `coarser` levels up. Returns the number
    /// of steps.
    fn check_border(
        source: &dyn ChunkSource,
        level: u32,
        pos: ChunkPos,
        face: Face,
        coarser: u32,
    ) -> u32 {
        let next = pos + face.direction();
        let other = ChunkPos(next.div_euclid(IVec3::splat(1 << coarser)));
        let touching = face.opposite();
        let solid = source.face_mask(level, pos, face);
        let other_solid = source.face_mask(level + coarser, other, touching);
        let drawn = drawn_faces(source, level, pos, face);
        let other_drawn = drawn_faces(source, level + coarser, other, touching);

        // Where this chunk's side starts on the other one's, in voxels of `level`.
        let start = next.rem_euclid(IVec3::splat(1 << coarser)) * CHUNK_SIZE as i32;
        let (start_row, start_bit) = row_bit(face.axis(), start);
        let mut steps = 0;

        for row in 0..CHUNK_SIZE {
            for bit in 0..CHUNK_SIZE {
                let other_row = (start_row + row) >> coarser;
                let other_bit = (start_bit + bit) >> coarser;

                let has_face = match (solid.get(row, bit), other_solid.get(other_row, other_bit)) {
                    (true, false) => drawn.get(row, bit),
                    (false, true) => other_drawn.get(other_row, other_bit),
                    _ => continue,
                };
                assert!(has_face, "gap in {level} {pos:?} {face:?}");
                steps += 1;
            }
        }

        steps
    }

    #[test]
    fn no_gaps_between_levels() {
        let source = Bumps::new(7, 300.0);
        let mut steps = [0; 2];
        for level in 0..5 {
            for (x, z) in [(0, 0), (-1, 5), (13, -8)] {
                let y = source.height(
                    (x * CHUNK_SIZE as i32) << level,
                    (z * CHUNK_SIZE as i32) << level,
                );
                let y = (y >> level).div_euclid(CHUNK_SIZE as i32);
                for dy in -1..=1 {
                    let pos = ChunkPos::new(x, y + dy, z);
                    for face in Face::ALL {
                        steps[0] += check_border(&source, level, pos, face, 0);
                        if (pos + face.direction()).parent() != pos.parent() {
                            steps[1] += check_border(&source, level, pos, face, 1);
                        }
                    }
                }
            }
        }
        // Make sure the test met real steps.
        assert!(steps.iter().all(|&s| s > 100), "{steps:?}");
    }

    #[test]
    fn no_gaps_around_edits() {
        use crate::edit::{EditCommand, EditOp, EditShape};
        use crate::edited::EditedWorld;
        use crate::material::testing::WOOD;

        let terrain = Bumps::new(7, 30.0);
        // The corner where eight chunks meet, in the chunk layer holding the ground there.
        let size = CHUNK_SIZE as i32;
        let h = terrain.height(size, size);
        let corner = ivec3(size, h - h.rem_euclid(size) + size, size);
        let world = EditedWorld::new(terrain);
        // Dig and build 1 m blocks all round the corner.
        let mut i = 0;
        for x in -3..3 {
            for y in -3..3 {
                for z in -3..3 {
                    i += 1;
                    let op = if i % 3 == 0 {
                        EditOp::Remove
                    } else {
                        EditOp::Place(WOOD)
                    };
                    let cell = EditShape::block_of(corner) + ivec3(x, y, z);
                    if (x + y + z) % 2 == 0 {
                        world.apply(&EditCommand {
                            shape: EditShape::Block(cell),
                            op,
                        });
                    }
                }
            }
        }
        let mut steps = 0;
        for level in 0..3 {
            let around = ChunkPos(corner.div_euclid(IVec3::splat(size << level)));
            for x in -1..=0 {
                for y in -1..=0 {
                    for z in -1..=0 {
                        let pos = around + ivec3(x, y, z);
                        for face in Face::ALL {
                            steps += check_border(&world, level, pos, face, 0);
                            if (pos + face.direction()).parent() != pos.parent() {
                                steps += check_border(&world, level, pos, face, 1);
                            }
                        }
                    }
                }
            }
        }
        assert!(steps > 100, "{steps}");
    }
}
