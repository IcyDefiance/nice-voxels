//! What a mod's terrain has to be able to do.

use nice_voxels_world::{AIR, CHUNK_VOLUME, ChunkPos, Face, FaceMask, Voxel, VoxelPos, position};
use std::ops::Range;

/// What [`Terrain::chunk`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filled {
    /// It wrote every voxel.
    All,
    /// It wrote nothing, as the whole chunk is made of this. That's much faster.
    With(Voxel),
}

/// The terrain of one world.
///
/// Only [`voxel`](Self::voxel) and [`surface_range`](Self::surface_range) are needed. The other
/// methods ask for one voxel at a time unless you replace them, which makes loading a world many times
/// faster. They must agree with `voxel`, or players bump into things that they can't see.
///
/// The game also asks for terrain far away, with less detail. At level k, a voxel is 2ᵏ voxels wide.
pub trait Terrain {
    /// Terrain from a world's seed, with about `relief` metres between the lowest and the highest
    /// ground. `materials` has the voxels of the generator's materials, in the order it lists them.
    fn new(seed: u64, relief: f32, materials: &[Voxel]) -> Self;

    /// The voxel at `pos`, in voxels of `level`.
    fn voxel(&self, level: u32, pos: VoxelPos) -> Voxel;

    /// The heights, in full-detail voxels, that can hold any surface. Everything below is solid, and
    /// everything from the end up is air.
    fn surface_range(&self) -> Range<i32>;

    /// Writes the chunk at `pos` to `voxels`, in the order of [`index`](crate::index). They still hold
    /// an earlier chunk.
    fn chunk(&self, level: u32, pos: ChunkPos, voxels: &mut [Voxel; CHUNK_VOLUME]) -> Filled {
        for (i, voxel) in voxels.iter_mut().enumerate() {
            *voxel = self.voxel(level, pos.origin() + position(i).as_ivec3());
        }
        Filled::All
    }

    /// Which voxels are solid in the outer layer on the `face` side of the chunk at `pos`. The game
    /// asks this about ten times for each chunk it draws.
    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        FaceMask::from_fn(face, |local| {
            self.voxel(level, pos.origin() + local.as_ivec3()) != AIR
        })
    }

    /// Whether any full-detail voxel from `min` to `max`, but not including `max`, is solid. The game
    /// asks this for everything that moves.
    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        (min.y..max.y).any(|y| {
            (min.x..max.x)
                .any(|x| (min.z..max.z).any(|z| self.voxel(0, VoxelPos::from((x, y, z))) != AIR))
        })
    }
}
