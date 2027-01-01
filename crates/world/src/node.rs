//! Chunks at any level of detail, and how they fit together.

use crate::chunk::CHUNK_SIZE;
use crate::positions::{ChunkPos, Face, VoxelPos};
use glam::DVec3;

/// A chunk at some LOD level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Node {
    /// The LOD level; 0 is full detail.
    pub level: u32,
    /// The position, in chunks of that level.
    pub pos: ChunkPos,
}

impl Node {
    /// The width in full-detail voxels.
    pub fn size(self) -> i32 {
        (CHUNK_SIZE as i32) << self.level
    }

    /// The lowest corner, in full-detail voxels.
    pub fn origin(self) -> VoxelPos {
        self.pos.origin() << self.level
    }

    /// The chunk one level coarser that contains this one.
    pub fn parent(self) -> Node {
        Node {
            level: self.level + 1,
            pos: self.pos.parent(),
        }
    }

    /// The chunk of a coarser `level` that contains this one, or the chunk itself at its own level.
    pub fn ancestor(self, level: u32) -> Node {
        let pos = ChunkPos(self.pos.0 >> (level - self.level));
        Node { level, pos }
    }

    /// The chunk of the same level that touches this one's `face` side.
    pub fn neighbour(self, face: Face) -> Node {
        Node {
            pos: self.pos + face.direction(),
            ..self
        }
    }

    /// The eight chunks one level finer that cover this one.
    ///
    /// # Panics
    ///
    /// In debug builds, if this is a chunk at level 0, as nothing is finer.
    pub fn children(self) -> [Node; 8] {
        let level = self.level - 1;
        self.pos.children().map(|pos| Node { level, pos })
    }

    /// The distance from a point to the nearest part of the chunk, in full-detail voxels.
    pub fn distance(self, point: DVec3) -> f64 {
        let min = self.origin().as_dvec3();
        point.distance(point.clamp(min, min + f64::from(self.size())))
    }
}
