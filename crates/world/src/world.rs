//! A sparse map of chunks, and edits in world coordinates.

use rustc_hash::FxHashMap;

use crate::chunk::{CS, Chunk, Voxel, index};

/// A chunk's position, in chunks.
pub type ChunkPos = [i32; 3];
/// A voxel's position, in voxels (0.25 m each).
pub type VoxelPos = [i32; 3];

/// Voxels along one edge of a 1 m block.
pub const BLOCK: i32 = 4;

/// The six face directions, as chunk offsets.
pub const FACES: [[i32; 3]; 6] = [
    [-1, 0, 0],
    [1, 0, 0],
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
];

/// Adds two positions.
#[inline]
pub fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// The chunk holding a voxel, and the voxel's local coordinates in it.
#[inline]
pub fn split(p: VoxelPos) -> (ChunkPos, [usize; 3]) {
    let cs = CS as i32;
    (
        p.map(|c| c.div_euclid(cs)),
        p.map(|c| c.rem_euclid(cs) as usize),
    )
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
    fn push_touching(&mut self, pos: ChunkPos, lo: [usize; 3], hi: [usize; 3]) {
        self.push(pos);
        for axis in 0..3 {
            let mut d = [0; 3];
            if lo[axis] == 0 {
                d[axis] = -1;
                self.push(add(pos, d));
            }
            if hi[axis] == CS {
                d[axis] = 1;
                self.push(add(pos, d));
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
        let (pos, [x, y, z]) = split(p);
        self.chunk(pos)
            .map_or(crate::AIR, |c| c.get(index(x, y, z)))
    }

    /// Sets one voxel and marks the chunks to remesh.
    pub fn set_voxel(&mut self, p: VoxelPos, voxel: Voxel, dirty: &mut Dirty) {
        let (pos, [x, y, z]) = split(p);
        let chunk = self.chunks.entry(pos).or_insert(Chunk::AIR);
        if chunk.set(index(x, y, z), voxel) {
            dirty.push_touching(pos, [x, y, z], [x + 1, y + 1, z + 1]);
        }
    }

    /// Fills the box from `min` (inclusive) to `max` (exclusive), across chunks as needed.
    pub fn fill_box(&mut self, min: VoxelPos, max: VoxelPos, voxel: Voxel, dirty: &mut Dirty) {
        let cs = CS as i32;
        let (cmin, _) = split(min);
        let (cmax, _) = split(max.map(|c| c - 1));
        for cy in cmin[1]..=cmax[1] {
            for cx in cmin[0]..=cmax[0] {
                for cz in cmin[2]..=cmax[2] {
                    let pos = [cx, cy, cz];
                    let lo: [usize; 3] =
                        std::array::from_fn(|a| (min[a] - pos[a] * cs).max(0) as usize);
                    let hi: [usize; 3] =
                        std::array::from_fn(|a| (max[a] - pos[a] * cs).min(cs) as usize);
                    let chunk = self.chunks.entry(pos).or_insert(Chunk::AIR);
                    let mut changed = false;
                    if lo == [0; 3] && hi == [CS; 3] {
                        changed = *chunk != Chunk::Uniform(voxel);
                        *chunk = Chunk::Uniform(voxel);
                    } else {
                        for y in lo[1]..hi[1] {
                            for x in lo[0]..hi[0] {
                                for z in lo[2]..hi[2] {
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
    pub fn place_block(&mut self, cell: [i32; 3], voxel: Voxel, dirty: &mut Dirty) {
        let min = cell.map(|c| c * BLOCK);
        self.fill_box(min, min.map(|c| c + BLOCK), voxel, dirty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_coordinates() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        world.set_voxel([-1, -62, 62], 5, &mut dirty);
        assert_eq!(world.get_voxel([-1, -62, 62]), 5);
        assert_eq!(split([-1, -62, 62]), ([-1, -1, 1], [61, 0, 0]));
        // x = 61 touches +x; y = 0 touches -y; z = 0 touches -z.
        assert_eq!(
            dirty.0,
            vec![[-1, -1, 1], [0, -1, 1], [-1, -2, 1], [-1, -1, 0]]
        );
    }

    #[test]
    fn block_across_a_chunk_corner() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        // Cell 15 spans voxels 60..64, across the border at 62.
        world.place_block([15, 15, 15], 1, &mut dirty);
        assert_eq!(dirty.0.len(), 8);
        for p in [[60, 60, 60], [63, 63, 63], [61, 62, 63]] {
            assert_eq!(world.get_voxel(p), 1);
        }
        assert_eq!(world.get_voxel([64, 63, 63]), 0);
        assert_eq!(world.get_voxel([59, 63, 63]), 0);
    }

    #[test]
    fn fill_whole_chunk_is_uniform() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        world.fill_box([0; 3], [62; 3], 2, &mut dirty);
        assert_eq!(world.chunk([0; 3]), Some(&Chunk::Uniform(2)));
        assert_eq!(dirty.0.len(), 7);
    }
}
