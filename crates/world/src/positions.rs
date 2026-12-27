//! Positions of chunks and voxels, and how they relate.

use std::ops::{Add, Deref, Sub};

use enumset::EnumSetType;
use glam::{BVec3, IVec3, USizeVec3, ivec3, usizevec3};
use serde::{Deserialize, Serialize};

use crate::chunk::CHUNK_SIZE;

/// The width of a full-detail voxel, in metres. Positions of voxels are in voxels, and those of
/// players in metres.
pub const VOXEL_SIZE: f64 = 0.25;
/// [`VOXEL_SIZE`] for calculations that don't need as much precision, such as drawing.
pub const VOXEL_SIZE_F32: f32 = VOXEL_SIZE as f32;
/// How far from the origin edits may be along each axis, in voxels: about 1,000 km. It keeps
/// position arithmetic far from overflowing.
pub const WORLD_LIMIT: i32 = 1 << 22;

/// A voxel's position, in voxels of its level of detail. At level 0, they're
/// [`VOXEL_SIZE`] wide.
pub type VoxelPos = IVec3;
/// A position within a chunk, in voxels from its lowest corner.
pub type LocalPos = USizeVec3;

/// The position `(x, y, z)` in a chunk.
#[inline]
pub const fn local_pos(x: usize, y: usize, z: usize) -> LocalPos {
    usizevec3(x, y, z)
}

/// A chunk's position, in chunks of its level of detail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkPos(pub IVec3);

impl ChunkPos {
    pub const ZERO: Self = Self(IVec3::ZERO);

    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self(ivec3(x, y, z))
    }

    /// The chunk's lowest voxel.
    pub fn origin(self) -> VoxelPos {
        self.0 * CHUNK_SIZE as i32
    }

    /// Whether every voxel of the full-detail chunk here is within [`WORLD_LIMIT`], or nearly.
    pub(crate) fn is_in_world(self) -> bool {
        let limit = IVec3::splat(WORLD_LIMIT / CHUNK_SIZE as i32 + 1);
        self.0.cmpge(-limit).all() && self.0.cmple(limit).all()
    }

    /// The chunk one level coarser that contains this one.
    pub fn parent(self) -> Self {
        Self(self.0.div_euclid(IVec3::splat(2)))
    }

    /// Which half of its parent the chunk is in, along each axis: true for the upper one.
    pub fn half(self) -> BVec3 {
        (self.0 & 1).cmpeq(IVec3::ONE)
    }

    /// The eight chunks one level finer that cover this one.
    pub fn children(self) -> [Self; 8] {
        std::array::from_fn(|i| {
            let half = [i & 1, i >> 1 & 1, i >> 2].map(|c| c as i32);
            Self(self.0 * 2 + IVec3::from(half))
        })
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

/// One of the three axes, as an index into a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

/// A side of a voxel or chunk.
#[derive(Debug, EnumSetType)]
pub enum Face {
    NegX,
    PosX,
    NegY,
    PosY,
    NegZ,
    PosZ,
}

impl Face {
    pub const ALL: [Self; 6] = [
        Self::NegX,
        Self::PosX,
        Self::NegY,
        Self::PosY,
        Self::NegZ,
        Self::PosZ,
    ];

    /// The axis it points along.
    pub const fn axis(self) -> Axis {
        match self {
            Self::NegX | Self::PosX => Axis::X,
            Self::NegY | Self::PosY => Axis::Y,
            Self::NegZ | Self::PosZ => Axis::Z,
        }
    }

    /// The side facing the other way.
    pub const fn opposite(self) -> Self {
        match self {
            Self::NegX => Self::PosX,
            Self::PosX => Self::NegX,
            Self::NegY => Self::PosY,
            Self::PosY => Self::NegY,
            Self::NegZ => Self::PosZ,
            Self::PosZ => Self::NegZ,
        }
    }

    /// One step in the direction it points in.
    pub const fn direction(self) -> IVec3 {
        match self {
            Self::NegX => IVec3::NEG_X,
            Self::PosX => IVec3::X,
            Self::NegY => IVec3::NEG_Y,
            Self::PosY => IVec3::Y,
            Self::NegZ => IVec3::NEG_Z,
            Self::PosZ => IVec3::Z,
        }
    }

    /// The outer layer of a chunk on this side, as a coordinate along its axis.
    pub const fn layer(self) -> usize {
        match self {
            Self::NegX | Self::NegY | Self::NegZ => 0,
            Self::PosX | Self::PosY | Self::PosZ => CHUNK_SIZE - 1,
        }
    }
}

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

/// The voxels from `min` (inclusive) to `max` (exclusive), along `z` first.
pub(crate) fn voxels_in(min: VoxelPos, max: VoxelPos) -> impl Iterator<Item = VoxelPos> {
    (min.y..max.y).flat_map(move |y| {
        (min.x..max.x).flat_map(move |x| (min.z..max.z).map(move |z| ivec3(x, y, z)))
    })
}

/// The chunks with voxels from `min` (inclusive) to `max` (exclusive).
pub(crate) fn chunks_in(min: VoxelPos, max: VoxelPos) -> impl Iterator<Item = ChunkPos> {
    let (first, last) = (split(min).0, split(max - 1).0);

    voxels_in(*first, *last + 1).map(ChunkPos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_positions_add_up() {
        for i in [-125, -124, -63, -62, -61, -1, 0, 1, 61, 62, 123, 124] {
            let voxel = ivec3(i, -i, i + 7);
            let (chunk, local) = split(voxel);

            assert!(local.cmplt(LocalPos::splat(CHUNK_SIZE)).all());
            assert_eq!(chunk.origin() + local.as_ivec3(), voxel);
        }
    }

    #[test]
    fn negative_coordinates() {
        assert_eq!(
            split(ivec3(-1, -62, 62)),
            (ChunkPos::new(-1, -1, 1), local_pos(61, 0, 0))
        );
    }

    #[test]
    fn faces_agree_with_their_directions() {
        for face in Face::ALL {
            let (axis, direction) = (face.axis() as usize, face.direction());
            assert_eq!(direction.abs(), IVec3::AXES[axis]);
            assert_eq!(face.layer() > 0, direction[axis] > 0);
            assert_eq!(face.opposite().direction(), -direction);
        }
    }
}
