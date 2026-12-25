//! A sparse map of chunks, and edits in world coordinates.

use glam::{IVec3, USizeVec3};
use rustc_hash::FxHashMap;

use crate::chunk::{CHUNK_SIZE, Chunk, Voxel, index};

/// A chunk's position, in chunks.
pub type ChunkPos = IVec3;
/// A voxel's position, in voxels (0.25 m each).
pub type VoxelPos = IVec3;
/// A position within a chunk, in voxels from its lowest corner.
pub type LocalPos = USizeVec3;

/// Voxels along one edge of a 1 m block.
pub const BLOCK: i32 = 4;

/// The six face directions, as chunk offsets.
pub const FACES: [IVec3; 6] = [
    IVec3::NEG_X,
    IVec3::X,
    IVec3::NEG_Y,
    IVec3::Y,
    IVec3::NEG_Z,
    IVec3::Z,
];

/// The chunk holding a voxel, and the voxel's local coordinates in it.
#[inline]
pub fn split(p: VoxelPos) -> (ChunkPos, LocalPos) {
    let size = IVec3::splat(CHUNK_SIZE as i32);
    (p.div_euclid(size), p.rem_euclid(size).as_usizevec3())
}

/// Chunks that need remeshing after an edit.
#[derive(Default, Debug)]
pub struct Dirty(pub Vec<ChunkPos>);

impl Dirty {
    fn push(&mut self, pos: ChunkPos) {
        if !self.0.contains(&pos) {
            self.0.push(pos);
        }
    }

    /// Marks `pos`, and each face neighbour whose shared face the edit touched.
    fn push_touching(&mut self, pos: ChunkPos, lo: LocalPos, hi: LocalPos) {
        self.push(pos);
        for axis in 0..3 {
            let d = IVec3::AXES[axis];
            if lo[axis] == 0 {
                self.push(pos - d);
            }
            if hi[axis] == CHUNK_SIZE {
                self.push(pos + d);
            }
        }
    }
}

/// The voxel world: chunks in a hash map. A missing chunk is air.
#[derive(Clone, Default, Debug)]
pub struct World {
    chunks: FxHashMap<ChunkPos, Chunk>,
}

impl World {
    /// An empty world.
    pub fn new() -> Self {
        Self::default()
    }

    /// The chunk at `pos`, if stored.
    #[inline]
    pub fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos)
    }

    /// Stores a chunk.
    pub fn insert(&mut self, pos: ChunkPos, chunk: Chunk) {
        self.chunks.insert(pos, chunk);
    }

    /// Stored chunks.
    pub fn chunks(&self) -> impl Iterator<Item = (&ChunkPos, &Chunk)> {
        self.chunks.iter()
    }

    /// The voxel at `p`.
    pub fn get_voxel(&self, p: VoxelPos) -> Voxel {
        let (pos, l) = split(p);
        self.chunk(pos)
            .map_or(crate::AIR, |c| c.get(index(l.x, l.y, l.z)))
    }

    /// Sets one voxel and marks the chunks to remesh.
    pub fn set_voxel(&mut self, p: VoxelPos, voxel: Voxel, dirty: &mut Dirty) {
        let (pos, l) = split(p);
        let chunk = self.chunks.entry(pos).or_insert(Chunk::AIR);
        if chunk.set(index(l.x, l.y, l.z), voxel) {
            dirty.push_touching(pos, l, l + 1);
        }
    }

    /// Fills the box from `min` (inclusive) to `max` (exclusive), across chunks as needed.
    pub fn fill_box(&mut self, min: VoxelPos, max: VoxelPos, voxel: Voxel, dirty: &mut Dirty) {
        let cs = CHUNK_SIZE as i32;
        let (cmin, _) = split(min);
        let (cmax, _) = split(max - 1);
        for cy in cmin.y..=cmax.y {
            for cx in cmin.x..=cmax.x {
                for cz in cmin.z..=cmax.z {
                    let pos = IVec3::new(cx, cy, cz);
                    let origin = pos * cs;
                    let lo = (min - origin).max(IVec3::ZERO).as_usizevec3();
                    let hi = (max - origin).min(IVec3::splat(cs)).as_usizevec3();
                    let chunk = self.chunks.entry(pos).or_insert(Chunk::AIR);
                    let mut changed = false;
                    if lo == LocalPos::ZERO && hi == LocalPos::splat(CHUNK_SIZE) {
                        changed = *chunk != Chunk::Uniform(voxel);
                        *chunk = Chunk::Uniform(voxel);
                    } else {
                        for y in lo.y..hi.y {
                            for x in lo.x..hi.x {
                                for z in lo.z..hi.z {
                                    changed |= chunk.set(index(x, y, z), voxel);
                                }
                            }
                        }
                    }
                    if changed {
                        dirty.push_touching(pos, lo, hi);
                    }
                }
            }
        }
    }

    /// Places a 1 m block: the 4×4×4 voxels of 1 m cell `cell`.
    pub fn place_block(&mut self, cell: IVec3, voxel: Voxel, dirty: &mut Dirty) {
        let min = cell * BLOCK;
        self.fill_box(min, min + BLOCK, voxel, dirty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::AIR;
    use crate::material::testing::{STONE, WOOD};

    #[test]
    fn negative_coordinates() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        world.set_voxel(IVec3::new(-1, -62, 62), WOOD, &mut dirty);
        assert_eq!(world.get_voxel(IVec3::new(-1, -62, 62)), WOOD);
        assert_eq!(
            split(IVec3::new(-1, -62, 62)),
            (IVec3::new(-1, -1, 1), LocalPos::new(61, 0, 0))
        );
        // x = 61 touches +x; y = 0 touches -y; z = 0 touches -z.
        assert_eq!(
            dirty.0,
            [[-1, -1, 1], [0, -1, 1], [-1, -2, 1], [-1, -1, 0]].map(IVec3::from)
        );
    }

    #[test]
    fn block_across_a_chunk_corner() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        // Cell 15 spans voxels 60..64, across the border at 62.
        world.place_block(IVec3::splat(15), STONE, &mut dirty);
        assert_eq!(dirty.0.len(), 8);
        for p in [[60, 60, 60], [63, 63, 63], [61, 62, 63]] {
            assert_eq!(world.get_voxel(p.into()), STONE);
        }
        assert_eq!(world.get_voxel(IVec3::new(64, 63, 63)), AIR);
        assert_eq!(world.get_voxel(IVec3::new(59, 63, 63)), AIR);
    }

    #[test]
    fn fill_whole_chunk_is_uniform() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        world.fill_box(IVec3::ZERO, IVec3::splat(62), WOOD, &mut dirty);
        assert_eq!(world.chunk(IVec3::ZERO), Some(&Chunk::Uniform(WOOD)));
        assert_eq!(dirty.0.len(), 7);
    }
}
