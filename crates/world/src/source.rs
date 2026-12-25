//! Where chunks come from, and how neighbouring chunks at different LOD levels fit together.
//!
//! The renderer, and later the server, ask a [`ChunkSource`] for voxels. They don't care whether
//! those come from the terrain generator or from saved edits.

use std::ops::Range;

use glam::IVec3;

use crate::chunk::{AIR, CHUNK_SIZE, Chunk, Voxel};
use crate::world::{ChunkPos, FACES, LocalPos, VoxelPos, split};

/// Which voxels in one outer layer of a chunk are solid: one bit per voxel, in 62 rows.
///
/// | Face | Row | Bit |
/// | --- | --- | --- |
/// | ±x | y | z |
/// | ±y | x | z |
/// | ±z | y | x |
pub type FaceMask = [u64; CHUNK_SIZE];

/// A row of a [`FaceMask`] with every voxel solid.
pub const FULL_ROW: u64 = (1 << CHUNK_SIZE) - 1;

/// Provides voxels at any LOD level.
///
/// A level k voxel is 2ᵏ voxels wide, and the level k chunk at `pos` covers the eight level k−1
/// chunks from `pos * 2`.
pub trait ChunkSource: Send + Sync {
    /// The chunk at `pos` of LOD level `level`.
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk;

    /// The solid voxels in the layer of that chunk facing `FACES[face]`.
    fn face_mask(&self, level: u32, pos: ChunkPos, face: usize) -> FaceMask {
        chunk_face_mask(&self.chunk(level, pos), face)
    }

    /// The voxel at `p`, in voxels of LOD level `level`.
    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        let (pos, l) = split(p);
        self.chunk(level, pos).get(l)
    }

    /// Whether any full-detail voxel from `min` (inclusive) to `max` (exclusive) is solid.
    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        (min.y..max.y).any(|y| {
            (min.x..max.x)
                .any(|x| (min.z..max.z).any(|z| self.voxel(0, IVec3::new(x, y, z)) != AIR))
        })
    }

    /// The heights, in full-detail voxels, that can hold any surface. Everything below is solid
    /// and everything from the end up is air.
    fn surface_range(&self) -> Range<i32>;
}

/// So that generators, which are chosen while running, fit where any other source does. Passes on
/// every method, as the trait's own versions of them are slower.
impl ChunkSource for Box<dyn ChunkSource> {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        (**self).chunk(level, pos)
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: usize) -> FaceMask {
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
}

/// The solid voxels in the layer of `chunk` facing `FACES[face]`.
pub fn chunk_face_mask(chunk: &Chunk, face: usize) -> FaceMask {
    if let Chunk::Uniform(v) = chunk {
        return [if *v == AIR { 0 } else { FULL_ROW }; CHUNK_SIZE];
    }
    let layer = if face & 1 == 0 { 0 } else { CHUNK_SIZE - 1 };
    // Rows of ±x and ±y faces run along z, the order voxels are stored in, so they unpack whole.
    if face / 2 < 2 {
        let mut voxels = [AIR; CHUNK_SIZE];
        return std::array::from_fn(|row| {
            let (x, y) = if face / 2 == 0 {
                (layer, row)
            } else {
                (row, layer)
            };
            chunk.unpack_row(x, y, &mut voxels)
        });
    }
    std::array::from_fn(|row| {
        (0..CHUNK_SIZE).fold(0, |bits, bit| {
            let pos = match face / 2 {
                0 => LocalPos::new(layer, row, bit),
                1 => LocalPos::new(row, layer, bit),
                _ => LocalPos::new(bit, row, layer),
            };
            bits | ((chunk.get(pos) != AIR) as u64) << bit
        })
    })
}

/// What a chunk should cull its border faces against, one mask for each of [`FACES`].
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
    std::array::from_fn(|face| {
        let neighbour = pos + FACES[face];
        // The neighbour's layer that touches this chunk.
        let touching = face ^ 1;
        let mut mask = source.face_mask(level, neighbour, touching);
        let two = IVec3::splat(2);
        // If both chunks share a parent, the neighbour can't be drawn at the coarser level.
        let parent = neighbour.div_euclid(two);
        if level < top_level && parent != pos.div_euclid(two) {
            let coarse = source.face_mask(level + 1, parent, touching);
            and_coarser(&mut mask, &coarse, row_bit(face, neighbour.rem_euclid(two)));
        }
        if level > 0 {
            for quadrant in 0..4 {
                let (row, bit) = (quadrant >> 1, quadrant & 1);
                let layer = touching as i32 & 1;
                let child = match face / 2 {
                    0 => IVec3::new(layer, row, bit),
                    1 => IVec3::new(row, layer, bit),
                    _ => IVec3::new(bit, row, layer),
                };
                let fine = source.face_mask(level - 1, neighbour * 2 + child, touching);
                and_finer(&mut mask, &fine, (row as usize, bit as usize));
            }
        }
        mask
    })
}

const HALF: usize = CHUNK_SIZE / 2;
const HALF_ROW: u64 = (1 << HALF) - 1;

/// The parts of `v` along a face mask's rows and bits.
fn row_bit(face: usize, v: IVec3) -> (usize, usize) {
    let (row, bit) = match face / 2 {
        0 => (v.y, v.z),
        1 => (v.x, v.z),
        _ => (v.y, v.x),
    };
    (row as usize, bit as usize)
}

/// Clears voxels of `mask` that are air in the given quadrant of a mask one level coarser.
fn and_coarser(mask: &mut FaceMask, coarse: &FaceMask, (row, bit): (usize, usize)) {
    for (r, bits) in mask.iter_mut().enumerate() {
        let spread = spread_bits(coarse[row * HALF + r / 2] >> (bit * HALF) & HALF_ROW);
        *bits &= spread | spread << 1;
    }
}

/// Clears voxels in the given quadrant of `mask` that aren't completely solid one level finer.
fn and_finer(mask: &mut FaceMask, fine: &FaceMask, (row, bit): (usize, usize)) {
    for r in 0..HALF {
        let both = fine[2 * r] & fine[2 * r + 1];
        let solid = compact_bits(both & both >> 1);
        mask[row * HALF + r] &= !((!solid & HALF_ROW) << (bit * HALF));
    }
}

/// Moves bit i to bit 2i, for the low 32 bits.
fn spread_bits(mut v: u64) -> u64 {
    v = (v | v << 16) & 0x0000_FFFF_0000_FFFF;
    v = (v | v << 8) & 0x00FF_00FF_00FF_00FF;
    v = (v | v << 4) & 0x0F0F_0F0F_0F0F_0F0F;
    v = (v | v << 2) & 0x3333_3333_3333_3333;
    (v | v << 1) & 0x5555_5555_5555_5555
}

/// Moves bit 2i to bit i, dropping odd bits.
fn compact_bits(mut v: u64) -> u64 {
    v &= 0x5555_5555_5555_5555;
    v = (v | v >> 1) & 0x3333_3333_3333_3333;
    v = (v | v >> 2) & 0x0F0F_0F0F_0F0F_0F0F;
    v = (v | v >> 4) & 0x00FF_00FF_00FF_00FF;
    v = (v | v >> 8) & 0x0000_FFFF_0000_FFFF;
    (v | v >> 16) & 0x0000_0000_FFFF_FFFF
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bumps::Bumps;
    use crate::mesh::ChunkMesher;

    #[test]
    fn bits_round_trip() {
        for v in [0, 1, 0x7FFF_FFFF, 0x1234_5678] {
            assert_eq!(compact_bits(spread_bits(v)), v);
        }
    }

    /// Which cells on the `face` side of a chunk have a face pointing out of it.
    fn drawn_faces(source: &dyn ChunkSource, level: u32, pos: ChunkPos, face: usize) -> FaceMask {
        let mut mesher = ChunkMesher::new();
        let borders = border_masks(source, level, pos, 9);
        mesher.mesh_with_borders(&source.chunk(level, pos), &borders);
        // The mesher's face order is +y, -y, +x, -x, +z, -z.
        let list = [3, 2, 1, 0, 5, 4][face];
        let plane = if face & 1 == 0 { 0 } else { CHUNK_SIZE as u32 };
        let mut mask = [0; CHUNK_SIZE];
        for quad in &mesher.quads()[list] {
            let corners = binary_greedy_meshing::Face::from(list as u8)
                .vertices_packed(*quad)
                .map(|v| glam::UVec3::from(v.xyz()));
            let min = corners.into_iter().reduce(|a, b| a.min(b)).unwrap();
            let max = corners.into_iter().reduce(|a, b| a.max(b)).unwrap();
            if min[face / 2] != plane {
                continue;
            }
            let (r0, b0) = row_bit(face, min.as_ivec3());
            let (r1, b1) = row_bit(face, max.as_ivec3());
            for row in &mut mask[r0..r1] {
                *row |= ((1 << (b1 - b0)) - 1) << b0;
            }
        }
        mask
    }

    /// Checks that every step between air and solid across the border has a face, for a chunk at
    /// `level` and the neighbour on its `face` side drawn `coarser` levels up. Returns the number
    /// of steps.
    fn check_border(
        source: &dyn ChunkSource,
        level: u32,
        pos: ChunkPos,
        face: usize,
        coarser: u32,
    ) -> u32 {
        let near = pos + FACES[face];
        let far = near.div_euclid(IVec3::splat(1 << coarser));
        let a = source.face_mask(level, pos, face);
        let b = source.face_mask(level + coarser, far, face ^ 1);
        let a_faces = drawn_faces(source, level, pos, face);
        let b_faces = drawn_faces(source, level + coarser, far, face ^ 1);
        let (row, bit) = row_bit(face, near.rem_euclid(IVec3::splat(1 << coarser)));
        let mut steps = 0;
        for r in 0..CHUNK_SIZE {
            for c in 0..CHUNK_SIZE {
                let fine = |m: &FaceMask| m[r] >> c & 1 == 1;
                let (fr, fc) = (row * CHUNK_SIZE + r, bit * CHUNK_SIZE + c);
                let coarse = |m: &FaceMask| m[fr >> coarser] >> (fc >> coarser) & 1 == 1;
                match (fine(&a), coarse(&b)) {
                    (true, false) => assert!(fine(&a_faces), "gap in {level} {pos} {face}"),
                    (false, true) => assert!(coarse(&b_faces), "gap in {level} {pos} {face}"),
                    _ => continue,
                }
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
                    let pos = IVec3::new(x, y + dy, z);
                    for (face, d) in FACES.into_iter().enumerate() {
                        steps[0] += check_border(&source, level, pos, face, 0);
                        let near = pos + d;
                        let two = IVec3::splat(2);
                        if near.div_euclid(two) != pos.div_euclid(two) {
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
        let corner = IVec3::new(size, h - h.rem_euclid(size) + size, size);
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
                    let cell = EditShape::block_of(corner) + IVec3::new(x, y, z);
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
            let around = corner.div_euclid(IVec3::splat(size << level));
            for x in -1..=0 {
                for y in -1..=0 {
                    for z in -1..=0 {
                        let pos = around + IVec3::new(x, y, z);
                        for (face, d) in FACES.into_iter().enumerate() {
                            steps += check_border(&world, level, pos, face, 0);
                            let two = IVec3::splat(2);
                            if (pos + d).div_euclid(two) != pos.div_euclid(two) {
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
