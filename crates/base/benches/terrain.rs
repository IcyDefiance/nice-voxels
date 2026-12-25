//! Benchmarks of generating terrain, and of editing it.
//!
//! Run with `cargo bench -p nice-voxels-base`.

use bevy::math::IVec3;
use divan::Bencher;
use nice_voxels_base::terrain::Hills;
use nice_voxels_world::{CHUNK_SIZE, ChunkMesher, ChunkPos, ChunkSource, Voxel};

const STONE: Voxel = Voxel::from_number(1);

fn main() {
    divan::main();
}

/// Terrain with 30 m of relief.
fn hills() -> Hills {
    Hills::new(1, 30.0, [1, 2, 3, 4].map(Voxel::from_number))
}

/// Edits as the game makes them: through [`EditCommand`]s on terrain plus edits, remeshing the
/// affected full-detail chunks with border masks, as the renderer does. Coarser chunks near an
/// edit are split into these, so the renderer has none of them loaded.
mod command {
    use nice_voxels_world::{
        EditCommand, EditOp, EditShape, EditedWorld, Node, affected_meshes, border_masks,
    };
    use rayon::prelude::*;

    use super::*;

    /// The coarsest level of a 16.4 km view.
    const TOP_LEVEL: u32 = 7;

    #[derive(Clone, Copy, Debug)]
    enum Case {
        VoxelInside,
        VoxelOnFace,
        BlockAtCorner,
    }

    impl std::fmt::Display for Case {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            std::fmt::Debug::fmt(self, f)
        }
    }

    const CASES: [Case; 3] = [Case::VoxelInside, Case::VoxelOnFace, Case::BlockAtCorner];

    /// Terrain with 30 m of relief, and where each case edits: just above the ground.
    fn setup(case: Case) -> (EditedWorld, EditShape) {
        let terrain = hills();
        let size = CHUNK_SIZE as i32;
        let above = |x, z| IVec3::new(x, terrain.height(x, z) + 1, z);
        let shape = match case {
            Case::VoxelInside => EditShape::Voxel(above(31, 31)),
            Case::VoxelOnFace => EditShape::Voxel(above(size - 1, 31)),
            Case::BlockAtCorner => {
                // The 1 m cell around the corner of chunks (0..2)³ in the layer at the ground.
                let ground = terrain.height(size, size);
                let k = ground.div_euclid(2 * size) * 2 + 1;
                EditShape::Block(EditShape::block_of(IVec3::new(size, k * size, size)))
            }
        };
        (EditedWorld::new(terrain), shape)
    }

    fn toggle(n: &mut usize, shape: EditShape) -> EditCommand {
        *n ^= 1;
        let op = [EditOp::Remove, EditOp::Place(STONE)][*n];
        EditCommand { shape, op }
    }

    fn full_detail(world: &EditedWorld, command: &EditCommand) -> Vec<Node> {
        let result = world.apply(command);
        let affected = affected_meshes(&result.changed);
        affected.into_iter().filter(|n| n.level == 0).collect()
    }

    fn mesh(mesher: &mut ChunkMesher, world: &EditedWorld, node: Node) -> usize {
        let borders = border_masks(world, 0, node.pos, TOP_LEVEL);
        mesher.mesh_with_borders(&world.chunk(0, node.pos), &borders)
    }

    /// Applying the command, including carrying it up the LOD levels.
    #[divan::bench(args = CASES)]
    fn apply(bencher: Bencher, case: Case) {
        let (world, shape) = setup(case);
        let mut n = 0;
        bencher.bench_local(|| world.apply(&toggle(&mut n, shape)));
    }

    /// Applying, then remeshing every affected chunk on one thread.
    #[divan::bench(args = CASES)]
    fn apply_and_remesh(bencher: Bencher, case: Case) {
        let (world, shape) = setup(case);
        let mut mesher = ChunkMesher::new();
        let mut n = 0;
        bencher.bench_local(|| {
            let nodes = full_detail(&world, &toggle(&mut n, shape));
            nodes
                .iter()
                .map(|&node| mesh(&mut mesher, &world, node))
                .sum::<usize>()
        });
    }

    /// The same, remeshing on all threads as the game does.
    #[divan::bench(args = CASES)]
    fn apply_and_remesh_parallel(bencher: Bencher, case: Case) {
        let (world, shape) = setup(case);
        let mut n = 0;
        bencher.bench_local(|| {
            let nodes = full_detail(&world, &toggle(&mut n, shape));
            nodes
                .par_iter()
                .map_init(ChunkMesher::new, |mesher, &node| mesh(mesher, &world, node))
                .sum::<usize>()
        });
    }
}

mod terrain {
    use super::*;

    /// Generating a full-detail chunk at the surface. Rebuilding a neighbour of an edit that has
    /// no edits of its own starts with this.
    #[divan::bench]
    fn generate_surface_chunk(bencher: Bencher) {
        let terrain = hills();
        let y = terrain.height(31, 31).div_euclid(CHUNK_SIZE as i32);
        bencher.bench_local(|| terrain.chunk(0, ChunkPos::new(0, y, 0)));
    }

    /// Happens once when the game or a server starts using worlds.
    #[divan::bench]
    fn fingerprint() -> u64 {
        nice_voxels_base::terrain::hills().fingerprint()
    }
}
