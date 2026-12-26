//! Simple uneven ground, for this crate's own tests.

use std::ops::Range;

use glam::Vec2;

use crate::chunk::{AIR, CHUNK_AREA, CHUNK_VOLUME, Chunk, Voxel, position};
use crate::positions::{ChunkPos, VOXEL_SIZE_F32, VoxelPos};
use crate::source::ChunkSource;

/// Depth of dirt over stone, in voxels.
const DIRT_DEPTH: i32 = 12;

/// Waves in a few directions: grass on dirt on stone.
pub(crate) struct Bumps {
    phase: f32,
    /// The surface stays within this many voxels of zero.
    max_height: f32,
    /// Stone, dirt and grass.
    materials: [Voxel; 3],
}

impl Bumps {
    /// Ground with at most `relief` metres between its lowest and highest places.
    pub fn new(seed: u64, relief: f32) -> Self {
        Self::with_materials(seed, relief, [2, 3, 4].map(Voxel::from_number))
    }

    pub fn with_materials(seed: u64, relief: f32, materials: [Voxel; 3]) -> Self {
        Self {
            phase: seed as f32 * 1.7,
            // Half of the relief is above zero, and half below.
            max_height: relief / 2.0 / VOXEL_SIZE_F32,
            materials,
        }
    }

    /// The first air voxel above the ground at column `(x, z)`, at full detail.
    pub fn height(&self, x: i32, z: i32) -> i32 {
        let p = Vec2::new(x as f32, z as f32);
        // Longer waves for higher ground, so that it doesn't get much steeper.
        let length = 100.0 + self.max_height;
        let wave = |direction: Vec2, share: f32| {
            (p.dot(direction) / (length * share) + self.phase).sin() * share
        };
        let waves = wave(Vec2::new(0.8, 0.6), 0.7)
            + wave(Vec2::new(-0.5, 0.9), 0.2)
            + wave(Vec2::new(0.9, -0.3), 0.1);
        (waves * self.max_height).floor() as i32
    }

    fn material_at(&self, y: i32, height: i32, step: i32) -> Voxel {
        let [stone, dirt, grass] = self.materials;
        let depth = height - y;
        if depth <= 0 {
            AIR
        } else if depth <= step {
            grass
        } else if depth <= DIRT_DEPTH {
            dirt
        } else {
            stone
        }
    }
}

/// The full-detail voxel at the centre of a level's voxel.
fn centre(level: u32, p: VoxelPos) -> VoxelPos {
    (p << level as i32) + ((1 << level) >> 1)
}

impl ChunkSource for Bumps {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        let origin = pos.origin();
        let at = |i| centre(level, origin + position(i).as_ivec3());
        // The ground is as high in every layer, and working it out is slow.
        let heights: Vec<i32> = (0..CHUNK_AREA)
            .map(|i| self.height(at(i).x, at(i).z))
            .collect();
        let voxels: Vec<Voxel> = (0..CHUNK_VOLUME)
            .map(|i| self.material_at(at(i).y, heights[i % CHUNK_AREA], 1 << level))
            .collect();

        Chunk::from_dense(&voxels)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        let p = centre(level, p);
        self.material_at(p.y, self.height(p.x, p.z), 1 << level)
    }

    fn surface_range(&self) -> Range<i32> {
        let max = self.max_height.ceil() as i32;
        -max - 1..max + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_voxels_match_chunks() {
        let bumps = Bumps::new(7, 30.0);
        for level in 0..4 {
            for y in -2..=1 {
                let pos = ChunkPos::new(3, y, -2);
                let chunk = bumps.chunk(level, pos);
                for i in 0..CHUNK_VOLUME {
                    let local = position(i);
                    let p = pos.origin() + local.as_ivec3();
                    assert_eq!(chunk.get(local), bumps.voxel(level, p), "{level} {p}");
                }
            }
        }
    }
}
