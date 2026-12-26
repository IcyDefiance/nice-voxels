//! Level of detail by downsampling.
//!
//! A chunk at LOD level k+1 covers 2×2×2 chunks of level k, at half the resolution. Each
//! coarse voxel takes the 2×2×2 voxels under it: solid if at least half are solid, using the
//! most common solid material. A 1 m block is 4 voxels, so it survives intact to level 2.

use crate::chunk::{AIR, Voxel};

/// The coarse voxel for eight fine ones: air if fewer than four are solid, and otherwise the most
/// common solid material. If some are equally common, it's the last of them.
#[inline]
pub(crate) fn coarse_voxel(cell: [Voxel; 8]) -> Voxel {
    let count = |material| cell.iter().filter(|&&v| v == material).count();
    if count(AIR) > 4 {
        return AIR;
    }

    // The upper voxel of each pair comes after the lower one, so grass wins from the dirt under it.
    let solid = cell.into_iter().filter(|&v| v != AIR);
    solid.max_by_key(|&v| count(v)).unwrap_or(AIR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::testing::{STONE, WOOD};

    #[test]
    fn half_solid_is_solid() {
        assert_eq!(
            coarse_voxel([WOOD, WOOD, AIR, AIR, WOOD, WOOD, AIR, AIR]),
            WOOD
        );
        assert_eq!(
            coarse_voxel([WOOD, WOOD, AIR, AIR, WOOD, AIR, AIR, AIR]),
            AIR
        );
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

    #[test]
    fn upper_material_wins_a_tie() {
        // Wood on stone. The voxels are in the order of `x`, then `y`, then `z`.
        let cell = [STONE, STONE, WOOD, WOOD, STONE, STONE, WOOD, WOOD];
        assert_eq!(coarse_voxel(cell), WOOD);
    }
}
