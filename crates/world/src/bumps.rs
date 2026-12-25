//! Simple uneven ground, for this crate's own tests.

use std::ops::Range;

use glam::{IVec3, Vec2};

use crate::chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index};
use crate::positions::{ChunkPos, VoxelPos};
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
            max_height: relief * 4.0 / 2.0,
            materials,
        }
    }

    /// The first air voxel above the ground at column `(x, z)`, at full detail.
    pub fn height(&self, x: i32, z: i32) -> i32 {
        let p = Vec2::new(x as f32, z as f32);
        // Longer waves for higher ground, so that it doesn't get steeper.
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
        let (size, step) = (CHUNK_SIZE as i32, 1 << level);
        let origin = pos.origin();
        let column = |i: i32| centre(level, origin + IVec3::new(i / size, 0, i % size));
        let columns = (0..size * size).map(column);
        let heights: Vec<i32> = columns.map(|p| self.height(p.x, p.z)).collect();
        // Most chunks are only air or stone, and tests read many.
        let (bottom, top) = (centre(level, origin).y, centre(level, origin + size - 1).y);
        if heights.iter().all(|&height| height <= bottom) {
            return Chunk::AIR;
        }
        if heights
            .iter()
            .all(|&height| height - top > DIRT_DEPTH.max(step))
        {
            return Chunk::Uniform(self.materials[0]);
        }
        let mut dense = vec![AIR; CHUNK_VOLUME];
        for y in 0..CHUNK_SIZE {
            let at = bottom + y as i32 * step;
            let layer = &mut dense[index(0, y, 0)..];
            for (voxel, &height) in layer.iter_mut().zip(&heights) {
                *voxel = self.material_at(at, height, step);
            }
        }
        Chunk::from_dense(&dense)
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
