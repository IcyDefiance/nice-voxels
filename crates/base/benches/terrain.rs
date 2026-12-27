//! Benchmarks of generating terrain, and of editing it.
//!
//! Run with `cargo bench -p nice-voxels-base`.

use bevy::math::ivec3;
use divan::Bencher;
use nice_voxels_base::terrain::Hills;
use nice_voxels_world::{CHUNK_SIZE, ChunkMesher, ChunkPos, ChunkSource, Voxel};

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

    const STONE: Voxel = Voxel::from_number(1);
    /// The coarsest level of a 16.4 km view.
    const TOP_LEVEL: u32 = 7;

    #[derive(Clone, Copy, Debug)]
    enum Case {
        VoxelInside,
        VoxelOnFace,
        BlockAtCorner,
    }

    const CASES: [Case; 3] = [Case::VoxelInside, Case::VoxelOnFace, Case::BlockAtCorner];

    /// Terrain without edits, and where each case edits: just above the ground.
    fn setup(case: Case) -> (EditedWorld, EditShape) {
        let terrain = hills();
        let size = CHUNK_SIZE as i32;
        let above = |x, z| ivec3(x, terrain.height(x, z) + 1, z);
        let shape = match case {
            Case::VoxelInside => EditShape::Voxel(above(31, 31)),
            Case::VoxelOnFace => EditShape::Voxel(above(size - 1, 31)),
            Case::BlockAtCorner => {
                // The 1 m cell around the corner of chunks (0..2)³ in the layer at the ground.
                let ground = terrain.height(size, size);
                let k = ground.div_euclid(2 * size) * 2 + 1;
                EditShape::block_at(ivec3(size, k * size, size))
            }
        };
        (EditedWorld::new(terrain), shape)
    }

    /// Places something and removes it again, over and over.
    fn edits(shape: EditShape) -> impl Iterator<Item = EditCommand> {
        [EditOp::Place(STONE), EditOp::Remove]
            .map(|op| EditCommand { shape, op })
            .into_iter()
            .cycle()
    }

    /// Like [`setup`], but the chunks to edit are stored already, and with what to do.
    fn setup_edited(case: Case) -> (EditedWorld, impl Iterator<Item = EditCommand>) {
        let (world, shape) = setup(case);
        let mut edits = edits(shape);
        for edit in edits.by_ref().take(2) {
            world.apply(&edit);
        }
        (world, edits)
    }

    fn full_detail(world: &EditedWorld, command: &EditCommand) -> Vec<Node> {
        let result = world.apply(command);
        let affected = affected_meshes(&result.changed);
        affected.into_iter().filter(|n| n.level == 0).collect()
    }

    fn mesh(mesher: &mut ChunkMesher, world: &EditedWorld, node: Node) -> usize {
        let borders = border_masks(world, 0, node.pos, TOP_LEVEL);
        mesher.mesh(&world.chunk(0, node.pos), &borders)
    }

    /// The first edit in a place, which generates and stores the chunks at every LOD level.
    #[divan::bench(args = CASES)]
    fn first_apply(bencher: Bencher, case: Case) {
        bencher
            .with_inputs(|| setup(case))
            .bench_local_values(|(world, shape)| {
                let changed = world.apply(&edits(shape).next().unwrap());
                (world, changed)
            });
    }

    /// Later edits, including carrying them up the LOD levels.
    #[divan::bench(args = CASES)]
    fn apply(bencher: Bencher, case: Case) {
        let (world, mut edits) = setup_edited(case);
        bencher.bench_local(|| world.apply(&edits.next().unwrap()));
    }

    /// Applying, then remeshing every affected chunk on one thread.
    #[divan::bench(args = CASES)]
    fn apply_and_remesh(bencher: Bencher, case: Case) {
        let (world, mut edits) = setup_edited(case);
        let mut mesher = ChunkMesher::new();
        bencher.bench_local(|| {
            let nodes = full_detail(&world, &edits.next().unwrap());
            nodes
                .iter()
                .map(|&node| mesh(&mut mesher, &world, node))
                .sum::<usize>()
        });
    }

    /// The same, remeshing on all threads as the game does.
    #[divan::bench(args = CASES)]
    fn apply_and_remesh_parallel(bencher: Bencher, case: Case) {
        let (world, mut edits) = setup_edited(case);
        bencher.bench_local(|| {
            let nodes = full_detail(&world, &edits.next().unwrap());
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
