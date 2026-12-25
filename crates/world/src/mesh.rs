//! Meshing a chunk with `binary-greedy-meshing`.
//!
//! The mesher takes a 64³ buffer: the chunk's 62³ voxels plus a one-voxel border copied from
//! the six face neighbours. Edge and corner border voxels are never read for face culling, so
//! they stay air. Every non-air voxel counts as opaque; there is no transparency yet.

use binary_greedy_meshing as bgm;
use bytemuck::TransparentWrapper;
use glam::IVec3;

use crate::chunk::{AIR, CHUNK_SIZE, Chunk, Voxel};
use crate::source::{FULL_ROW, FaceMask};
use crate::world::{ChunkPos, FACES, LocalPos, World};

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

    /// Meshes the chunk at `pos`, skipping chunks that can have no faces. Returns the quad count.
    pub fn mesh_chunk(&mut self, world: &World, pos: ChunkPos) -> usize {
        if has_no_faces(world, pos) {
            for q in &mut self.mesher.quads {
                q.clear();
            }
            return 0;
        }
        self.gather(world, pos);
        self.mesh();
        self.quad_count()
    }

    /// Fills the padded buffer and opaque mask from the chunk at `pos` and its neighbours.
    pub fn gather(&mut self, world: &World, pos: ChunkPos) {
        let get = |d: IVec3| world.chunk(pos + d).unwrap_or(&Chunk::AIR);
        let center = get(IVec3::ZERO);
        let [nx, px, ny, py, nz, pz] = FACES.map(get);
        for ly in 0..CHUNK_SIZE {
            for lx in 0..CHUNK_SIZE {
                let row = self.fill_row(lx + 1, ly + 1, center, lx, ly);
                let below = nz.get(LocalPos::new(lx, ly, CHUNK_SIZE - 1));
                let above = pz.get(LocalPos::new(lx, ly, 0));
                self.voxels[row] = below;
                self.voxels[row + P - 1] = above;
                let r = row / P;
                self.opaque[r] |= (below != AIR) as u64 | ((above != AIR) as u64) << (P - 1);
            }
        }
        for l in 0..CHUNK_SIZE {
            self.fill_row(0, l + 1, nx, CHUNK_SIZE - 1, l);
            self.fill_row(P - 1, l + 1, px, 0, l);
            self.fill_row(l + 1, 0, ny, l, CHUNK_SIZE - 1);
            self.fill_row(l + 1, P - 1, py, l, 0);
        }
    }

    /// Meshes `chunk`, culling its border faces against `borders`: the solid voxels around it, one
    /// mask for each of [`FACES`]. See [`border_masks`](crate::source::border_masks). Returns the
    /// quad count.
    pub fn mesh_with_borders(&mut self, chunk: &Chunk, borders: &[FaceMask; 6]) -> usize {
        let buried = || borders.iter().flatten().all(|&row| row == FULL_ROW);
        if matches!(chunk, Chunk::Uniform(v) if *v == AIR || buried()) {
            for q in &mut self.mesher.quads {
                q.clear();
            }
            return 0;
        }
        let [nx, px, ny, py, nz, pz] = borders;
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

    /// Meshes the gathered buffer.
    pub fn mesh(&mut self) {
        self.mesher.clear();
        let numbers = Voxel::peel_slice(&self.voxels);
        self.mesher
            .fast_mesh(numbers, &self.opaque, &self.transparent);
    }
}

/// Whether the chunk at `pos` can't have any faces: it's air, or solid and walled in by solid
/// uniform neighbours.
fn has_no_faces(world: &World, pos: ChunkPos) -> bool {
    match world.chunk(pos) {
        None | Some(Chunk::Uniform(AIR)) => true,
        Some(Chunk::Uniform(_)) => FACES
            .iter()
            .all(|&d| matches!(world.chunk(pos + d), Some(Chunk::Uniform(v)) if *v != AIR)),
        Some(Chunk::Paletted(_)) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::testing::STONE;
    use crate::world::Dirty;

    #[test]
    fn single_cube_has_six_quads() {
        let mut world = World::new();
        world.set_voxel(IVec3::new(10, 20, 30), STONE, &mut Dirty::default());
        let mut mesher = ChunkMesher::new();
        assert_eq!(mesher.mesh_chunk(&world, IVec3::ZERO), 6);
    }

    #[test]
    fn faces_between_chunks_are_culled() {
        let mut world = World::new();
        let mut dirty = Dirty::default();
        // Two cubes touching across the border at x = 62.
        world.set_voxel(IVec3::new(61, 5, 5), STONE, &mut dirty);
        world.set_voxel(IVec3::new(62, 5, 5), STONE, &mut dirty);
        let mut mesher = ChunkMesher::new();
        assert_eq!(mesher.mesh_chunk(&world, IVec3::ZERO), 5);
        assert_eq!(mesher.mesh_chunk(&world, IVec3::X), 5);
    }

    #[test]
    fn border_masks_match_real_neighbours() {
        use crate::source::chunk_face_mask;
        use crate::{ChunkSource, bumps::Bumps};
        let terrain = Bumps::new(5, 30.0);
        let mut world = World::new();
        for d in FACES.into_iter().chain([IVec3::ZERO]) {
            world.insert(d, terrain.chunk(0, d));
        }
        let borders =
            std::array::from_fn(|f| chunk_face_mask(world.chunk(FACES[f]).unwrap(), f ^ 1));
        let (mut a, mut b) = (ChunkMesher::new(), ChunkMesher::new());
        a.mesh_chunk(&world, IVec3::ZERO);
        assert!(b.mesh_with_borders(world.chunk(IVec3::ZERO).unwrap(), &borders) > 0);
        assert_eq!(a.quads(), b.quads());
    }

    #[test]
    fn flat_slab_merges_into_few_quads() {
        let mut world = World::new();
        world.fill_box(
            IVec3::ZERO,
            IVec3::new(62, 4, 62),
            STONE,
            &mut Dirty::default(),
        );
        let mut mesher = ChunkMesher::new();
        // Top, bottom and four sides, each merged into one quad.
        assert_eq!(mesher.mesh_chunk(&world, IVec3::ZERO), 6);
    }

    #[test]
    fn buried_chunk_is_skipped() {
        let mut world = World::new();
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    world.insert(IVec3::new(x, y, z), Chunk::Uniform(STONE));
                }
            }
        }
        assert!(has_no_faces(&world, IVec3::ZERO));
        assert!(!has_no_faces(&world, IVec3::X));
    }
}
