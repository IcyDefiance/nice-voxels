//! Positions of chunks and voxels, and how they relate.

use std::ops::{Add, Deref, Sub};

use glam::{IVec3, USizeVec3};
use serde::{Deserialize, Serialize};

use crate::chunk::CHUNK_SIZE;

/// A voxel's position, in voxels of its level of detail. At level 0, they're 0.25 m wide.
pub type VoxelPos = IVec3;
/// A position within a chunk, in voxels from its lowest corner.
pub type LocalPos = USizeVec3;

/// A chunk's position, in chunks of its level of detail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkPos(pub IVec3);

impl ChunkPos {
    pub const ZERO: Self = Self(IVec3::ZERO);

    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self(IVec3::new(x, y, z))
    }

    /// The chunk's lowest voxel.
    pub fn origin(self) -> VoxelPos {
        self.0 * CHUNK_SIZE as i32
    }

    /// The chunk one level coarser that contains this one.
    pub fn parent(self) -> Self {
        Self(self.0.div_euclid(IVec3::splat(2)))
    }

    /// One of the eight chunks one level finer that cover this one. Along each axis, `half` is 0
    /// for the lower half and 1 for the upper one.
    pub fn child(self, half: IVec3) -> Self {
        Self(self.0 * 2 + half)
    }
}

/// Moves by a number of chunks along each axis.
impl Add<IVec3> for ChunkPos {
    type Output = Self;

    fn add(self, chunks: IVec3) -> Self {
        Self(self.0 + chunks)
    }
}

/// Moves back by a number of chunks along each axis.
impl Sub<IVec3> for ChunkPos {
    type Output = Self;

    fn sub(self, chunks: IVec3) -> Self {
        Self(self.0 - chunks)
    }
}

/// For reading the coordinates.
impl Deref for ChunkPos {
    type Target = IVec3;

    fn deref(&self) -> &IVec3 {
        &self.0
    }
}

/// Voxels along one edge of a 1 m block.
pub const BLOCK: i32 = 4;

/// The six directions a face can point in. For an index `face`, `face / 2` is the axis, and
/// `face ^ 1` is the opposite direction.
pub const FACES: [IVec3; 6] = [
    IVec3::NEG_X,
    IVec3::X,
    IVec3::NEG_Y,
    IVec3::Y,
    IVec3::NEG_Z,
    IVec3::Z,
];

/// The chunk holding a voxel, and the voxel's position in that chunk.
///
/// Rounds down, also below zero: voxel -1 is the last one of chunk -1, not the first of chunk 0.
#[inline]
pub fn split(voxel: VoxelPos) -> (ChunkPos, LocalPos) {
    let size = IVec3::splat(CHUNK_SIZE as i32);
    let chunk = ChunkPos(voxel.div_euclid(size));
    let local = voxel.rem_euclid(size).as_usizevec3();

    (chunk, local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_positions_add_up() {
        for i in [-125, -124, -63, -62, -61, -1, 0, 1, 61, 62, 123, 124] {
            let voxel = IVec3::new(i, -i, i + 7);
            let (chunk, local) = split(voxel);

            assert!(local.cmplt(LocalPos::splat(CHUNK_SIZE)).all());
            assert_eq!(chunk.origin() + local.as_ivec3(), voxel);
        }
    }

    #[test]
    fn negative_coordinates() {
        assert_eq!(
            split(IVec3::new(-1, -62, 62)),
            (ChunkPos::new(-1, -1, 1), LocalPos::new(61, 0, 0))
        );
    }
}
