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

/// Voxels along one edge of the padded buffer.
const P: usize = CHUNK_SIZE + 2;
const P2: usize = P * P;
const P3: usize = P * P * P;

/// A quad: 8 bytes, as `binary-greedy-meshing` packs it.
pub type Quad = bgm::Quad;

/// Reusable buffers for meshing chunks. Keep one per thread.
pub struct ChunkMesher {
    voxels: Box<[Voxel]>,
    opaque: Box<[u64]>,
    transparent: Box<[u64]>,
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
            voxels: vec![AIR; P3].into_boxed_slice(),
            opaque: vec![0; P2].into_boxed_slice(),
            transparent: vec![0; P2].into_boxed_slice(),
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
    pub fn mesh_with_borders(&mut self, chunk: &Chunk, borders: &[FaceMask; 6]) -> usize {
        let buried = || borders.iter().all(|mask| *mask == FaceMask::FULL);
        if matches!(chunk, Chunk::Uniform(v) if *v == AIR || buried()) {
            for q in &mut self.mesher.quads {
                q.clear();
            }
            return 0;
        }
        let [nx, px, ny, py, nz, pz] = borders.each_ref().map(FaceMask::rows);
        for ly in 0..CHUNK_SIZE {
            for lx in 0..CHUNK_SIZE {
                self.fill_row(lx + 1, ly + 1, chunk, lx, ly);
                self.opaque[lx + 1 + (ly + 1) * P] |=
                    (nz[ly] >> lx & 1) | (pz[ly] >> lx & 1) << (P - 1);
            }
        }
        // Only the masks matter here: the mesher never reads the materials of border voxels.
        for l in 0..CHUNK_SIZE {
            self.opaque[(l + 1) * P] = nx[l] << 1;
            self.opaque[P - 1 + (l + 1) * P] = px[l] << 1;
            self.opaque[l + 1] = ny[l] << 1;
            self.opaque[l + 1 + (P - 1) * P] = py[l] << 1;
        }
        self.mesh();
        self.quad_count()
    }

    /// Copies local row `(lx, ly, 0..62)` of `src` into padded row `(px, py)` and sets that
    /// row's mask to just those voxels. Returns the padded index of the row's first voxel.
    #[inline]
    fn fill_row(&mut self, px: usize, py: usize, src: &Chunk, lx: usize, ly: usize) -> usize {
        let row = px * P + py * P2;
        let dst: &mut [Voxel; CHUNK_SIZE] = (&mut self.voxels[row + 1..row + 1 + CHUNK_SIZE])
            .try_into()
            .unwrap();
        self.opaque[px + py * P] = src.unpack_row(lx, ly, dst) << 1;
        row
    }

    /// Meshes what the buffers hold.
    pub fn mesh(&mut self) {
        self.mesher.clear();
        let numbers = Voxel::peel_slice(&self.voxels);
        self.mesher
            .fast_mesh(numbers, &self.opaque, &self.transparent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::testing::STONE;
    use crate::positions::{Face, LocalPos};

    /// Borders with air all around.
    const OPEN: [FaceMask; 6] = [FaceMask::EMPTY; 6];

    fn cube(pos: LocalPos) -> Chunk {
        let mut chunk = Chunk::AIR;
        chunk.set(pos, STONE);

        chunk
    }

    #[test]
    fn single_cube_has_six_quads() {
        let chunk = cube(LocalPos::new(10, 20, 30));
        assert_eq!(ChunkMesher::new().mesh_with_borders(&chunk, &OPEN), 6);
    }

    #[test]
    fn faces_between_chunks_are_culled() {
        let mut mesher = ChunkMesher::new();
        for face in Face::ALL {
            // A cube at the border, and one in the neighbour that may touch it.
            let axis = face.axis() as usize;
            let (mut near, mut far) = (LocalPos::new(5, 9, 17), LocalPos::new(5, 9, 17));
            (near[axis], far[axis]) = (face.layer(), face.opposite().layer());
            let mut quads = |far| {
                let mut borders = OPEN;
                borders[face as usize] = cube(far).face_mask(face.opposite());
                mesher.mesh_with_borders(&cube(near), &borders)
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
                    chunk.set(LocalPos::new(x, y, z), STONE);
                }
            }
        }
        // Top, bottom and four sides, each merged into one quad.
        assert_eq!(ChunkMesher::new().mesh_with_borders(&chunk, &OPEN), 6);
    }

    #[test]
    fn buried_chunks_have_no_faces() {
        let mut mesher = ChunkMesher::new();
        let chunk = Chunk::Uniform(STONE);
        let mut borders = [FaceMask::FULL; 6];
        assert_eq!(mesher.mesh_with_borders(&chunk, &borders), 0);

        // One voxel of air next to it.
        let air = LocalPos::new(20, 0, 40);
        borders[Face::PosY as usize] = FaceMask::from_fn(Face::NegY, |p| p != air);
        assert_eq!(mesher.mesh_with_borders(&chunk, &borders), 1);
    }
}
