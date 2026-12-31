//! Meshing a chunk with `binary-greedy-meshing`.
//!
//! The mesher takes a 64³ buffer: the chunk's 62³ voxels plus a one-voxel border. Only whether the
//! border is solid matters, which comes as a mask for each of the six neighbours. Edge and corner
//! border voxels are never read, so they stay air. Every non-air voxel counts as opaque; there is
//! no transparency yet.

use binary_greedy_meshing as bgm;
use bytemuck::TransparentWrapper;

use crate::chunk::{AIR, CHUNK_SIZE, Chunk, Voxel};
use crate::face_mask::FaceMask;

/// Voxels along one edge of a chunk with its border.
const PADDED_SIZE: usize = CHUNK_SIZE + 2;
/// Voxels in one horizontal layer of it.
const PADDED_AREA: usize = PADDED_SIZE * PADDED_SIZE;
/// Voxels in all of it.
const PADDED_VOLUME: usize = PADDED_SIZE * PADDED_SIZE * PADDED_SIZE;

/// A quad: 8 bytes, as `binary-greedy-meshing` packs it.
pub type Quad = bgm::Quad;

/// Reusable buffers for meshing chunks. Keep one per thread.
pub struct ChunkMesher {
    /// The chunk's voxels with a border around them, in the same order as in a chunk.
    voxels: Box<[Voxel]>,
    /// Which of `voxels` are solid: a number for each row along `z`, with a bit for each voxel.
    opaque: Box<[u64]>,
    /// The same for transparent voxels. There are none yet, so it's all zeros.
    transparent: Box<[u64]>,
    /// Holds the quads of the last mesh.
    mesher: bgm::Mesher<CHUNK_SIZE>,
}

impl Default for ChunkMesher {
    fn default() -> Self {
        Self::new()
    }
}

impl ChunkMesher {
    /// Allocates the buffers.
    pub fn new() -> Self {
        Self {
            voxels: vec![AIR; PADDED_VOLUME].into_boxed_slice(),
            opaque: vec![0; PADDED_AREA].into_boxed_slice(),
            transparent: vec![0; PADDED_AREA].into_boxed_slice(),
            mesher: bgm::Mesher::new(),
        }
    }

    /// Quads from the last mesh, one list per face: up, down, right, left, front, back.
    pub fn quads(&self) -> &[Vec<Quad>; 6] {
        &self.mesher.quads
    }

    /// Quads from the last mesh.
    pub fn quad_count(&self) -> usize {
        self.mesher.quads.iter().map(Vec::len).sum()
    }

    /// Meshes `chunk`, culling its border faces against `borders`: the solid voxels around it, one
    /// mask for each of [`Face::ALL`](crate::Face::ALL). See
    /// [`border_masks`](crate::source::border_masks). Returns the quad count.
    pub fn mesh(&mut self, chunk: &Chunk, borders: &[FaceMask; 6]) -> usize {
        let buried = || borders.iter().all(|mask| *mask == FaceMask::FULL);
        if matches!(chunk, Chunk::Uniform(v) if *v == AIR || buried()) {
            for quads in &mut self.mesher.quads {
                quads.clear();
            }
            return 0;
        }

        let row_index = |x: usize, y: usize| x + y * PADDED_SIZE;
        let last = PADDED_SIZE - 1;
        let [neg_x, pos_x, neg_y, pos_y, neg_z, pos_z] = borders.each_ref().map(FaceMask::rows);

        for y in 0..CHUNK_SIZE {
            for x in 0..CHUNK_SIZE {
                // The border comes first, so everything is one further along.
                let row = row_index(x + 1, y + 1);
                let start = row * PADDED_SIZE + 1;
                let voxels = self.voxels[start..].first_chunk_mut();
                let voxels = voxels.expect("the buffer is larger than the chunk");
                let inside = chunk.unpack_row(x, y, voxels);
                let before = neg_z[y] >> x & 1;
                let after = pos_z[y] >> x & 1;

                // The row's 64 bits: a border voxel, the chunk's 62, and the other border voxel.
                self.opaque[row] = before | inside << 1 | after << last;
            }
        }

        // Only the masks matter here: the mesher never reads the materials of border voxels.
        for y in 0..CHUNK_SIZE {
            self.opaque[row_index(0, y + 1)] = neg_x[y] << 1;
            self.opaque[row_index(last, y + 1)] = pos_x[y] << 1;
        }
        for x in 0..CHUNK_SIZE {
            self.opaque[row_index(x + 1, 0)] = neg_y[x] << 1;
            self.opaque[row_index(x + 1, last)] = pos_y[x] << 1;
        }

        self.mesh_buffers();
        self.quad_count()
    }

    /// Meshes what's in the buffers already.
    pub fn mesh_buffers(&mut self) {
        self.mesher.clear();
        let numbers = Voxel::peel_slice(&self.voxels);
        self.mesher
            .fast_mesh(numbers, &self.opaque, &self.transparent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::testing::{STONE, WOOD};
    use crate::positions::{Face, LocalPos, local_pos};

    /// Borders with air all around.
    const OPEN: [FaceMask; 6] = [FaceMask::EMPTY; 6];

    fn cube(pos: LocalPos) -> Chunk {
        let mut chunk = Chunk::AIR;
        chunk.set(pos, STONE);

        chunk
    }

    #[test]
    fn single_cube_has_six_quads() {
        let chunk = cube(local_pos(10, 20, 30));
        assert_eq!(ChunkMesher::new().mesh(&chunk, &OPEN), 6);
    }

    #[test]
    fn faces_between_chunks_are_culled() {
        let mut mesher = ChunkMesher::new();
        for face in Face::ALL {
            // A cube at the border, and one in the neighbour that may touch it.
            let axis = face.axis() as usize;
            let (mut near, mut far) = (local_pos(5, 9, 17), local_pos(5, 9, 17));
            (near[axis], far[axis]) = (face.layer(), face.opposite().layer());
            let mut quads = |far| {
                let mut borders = OPEN;
                borders[face as usize] = cube(far).face_mask(face.opposite());
                mesher.mesh(&cube(near), &borders)
            };

            assert_eq!(quads(far), 5, "{face:?}");
            for other in (0..3).filter(|&other| other != axis) {
                let mut beside = far;
                beside[other] += 1;
                assert_eq!(quads(beside), 6, "{face:?}");
            }
        }
    }

    #[test]
    fn flat_slab_merges_into_few_quads() {
        let mut chunk = Chunk::AIR;
        for x in 0..CHUNK_SIZE {
            for y in 0..4 {
                for z in 0..CHUNK_SIZE {
                    chunk.set(local_pos(x, y, z), STONE);
                }
            }
        }
        // Top, bottom and four sides, each merged into one quad.
        assert_eq!(ChunkMesher::new().mesh(&chunk, &OPEN), 6);
    }

    #[test]
    fn buried_chunks_have_no_faces() {
        let mut mesher = ChunkMesher::new();
        let chunk = Chunk::Uniform(STONE);
        let mut borders = [FaceMask::FULL; 6];
        assert_eq!(mesher.mesh(&chunk, &borders), 0);

        // One voxel of air next to it.
        let air = local_pos(20, 0, 40);
        borders[Face::PosY as usize] = FaceMask::from_fn(Face::NegY, |p| p != air);
        assert_eq!(mesher.mesh(&chunk, &borders), 1);
    }

    #[test]
    fn different_materials_stay_apart() {
        let mut chunk = cube(local_pos(10, 20, 30));
        chunk.set(local_pos(11, 20, 30), WOOD);
        let mut mesher = ChunkMesher::new();
        // Five faces each, as they cover each other's sixth.
        assert_eq!(mesher.mesh(&chunk, &OPEN), 10);

        for material in [STONE, WOOD] {
            let quads = mesher.quads().iter().flatten();
            let count = quads
                .filter(|quad| quad.voxel_id() == u64::from(material.number()))
                .count();
            assert_eq!(count, 5, "{material:?}");
        }
    }

    #[test]
    fn nothing_is_left_of_the_last_chunk() {
        let mut mesher = ChunkMesher::new();
        let stone = Chunk::Uniform(STONE);
        assert_eq!(mesher.mesh(&stone, &OPEN), 6);
        assert_eq!(mesher.mesh(&cube(LocalPos::ZERO), &OPEN), 6);

        mesher.mesh(&Chunk::AIR, &OPEN);
        assert_eq!(mesher.quad_count(), 0);
        mesher.mesh(&stone, &OPEN);
        mesher.mesh(&stone, &[FaceMask::FULL; 6]);
        assert_eq!(mesher.quad_count(), 0);
    }
}
