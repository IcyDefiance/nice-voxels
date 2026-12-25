//! Level of detail by downsampling.
//!
//! A chunk at LOD level k+1 covers 2×2×2 chunks of level k, at half the resolution. Each
//! coarse voxel takes the 2×2×2 voxels under it: solid if at least half are solid, using the
//! most common solid material. A 1 m block is 4 voxels, so it survives intact to level 2.

use glam::USizeVec3;

use crate::chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index};

const HALF: usize = CHUNK_SIZE / 2;

/// Downsamples eight chunks into one. Child `i` is the octant at offset
/// `(i & 1, (i >> 1) & 1, (i >> 2) & 1)`.
pub fn downsample(children: [&Chunk; 8]) -> Chunk {
    if let Chunk::Uniform(v) = children[0]
        && children.iter().all(|c| *c == &Chunk::Uniform(*v))
    {
        return Chunk::Uniform(*v);
    }
    let mut out = vec![AIR; CHUNK_VOLUME];
    let mut fine = vec![AIR; CHUNK_VOLUME];
    for (i, child) in children.iter().enumerate() {
        let off = USizeVec3::new(i & 1, (i >> 1) & 1, i >> 2) * HALF;
        if let Chunk::Uniform(v) = child {
            for y in 0..HALF {
                for x in 0..HALF {
                    let start = index(off.x + x, off.y + y, off.z);
                    out[start..start + HALF].fill(*v);
                }
            }
            continue;
        }
        child.unpack(&mut fine);
        for y in 0..HALF {
            for x in 0..HALF {
                for z in 0..HALF {
                    let mut cell = [AIR; 8];
                    for (j, c) in cell.iter_mut().enumerate() {
                        *c = fine[index(2 * x + (j & 1), 2 * y + ((j >> 1) & 1), 2 * z + (j >> 2))];
                    }
                    out[index(off.x + x, off.y + y, off.z + z)] = coarse_voxel(cell);
                }
            }
        }
    }
    Chunk::from_dense(&out)
}

/// The coarse voxel for eight fine ones.
#[inline]
pub(crate) fn coarse_voxel(cell: [Voxel; 8]) -> Voxel {
    let solid = cell.iter().filter(|&&v| v != AIR).count();
    if solid < 4 {
        return AIR;
    }
    let mut best = (AIR, 0);
    for &v in &cell {
        if v != AIR && v != best.0 {
            let n = cell.iter().filter(|&&w| w == v).count();
            if n > best.1 {
                best = (v, n);
            }
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use glam::IVec3;

    use super::*;
    use crate::material::testing::{STONE, WOOD};
    use crate::world::{Dirty, World};

    #[test]
    fn uniform_children_stay_uniform() {
        let stone = Chunk::Uniform(STONE);
        assert_eq!(downsample([&stone; 8]), stone);
    }

    #[test]
    fn half_solid_is_solid() {
        let mut world = World::new();
        // A floor 2 voxels thick across the bottom four children.
        world.fill_box(
            IVec3::ZERO,
            IVec3::new(124, 2, 124),
            WOOD,
            &mut Dirty::default(),
        );
        let children: [&Chunk; 8] = std::array::from_fn(|i| {
            world
                .chunk(IVec3::from([i & 1, (i >> 1) & 1, i >> 2].map(|c| c as i32)))
                .unwrap_or(&Chunk::AIR)
        });
        let coarse = downsample(children);
        assert_eq!(coarse.get(index(0, 0, 0)), WOOD);
        assert_eq!(coarse.get(index(61, 0, 61)), WOOD);
        assert_eq!(coarse.get(index(0, 1, 0)), AIR);
    }

    #[test]
    fn most_common_solid_wins() {
        assert_eq!(
            coarse_voxel([STONE, WOOD, WOOD, AIR, AIR, AIR, AIR, WOOD]),
            WOOD
        );
        assert_eq!(
            coarse_voxel([STONE, WOOD, AIR, AIR, AIR, AIR, AIR, AIR]),
            AIR
        );
    }
}
