//! Storage, meshing, editing, LOD and terrain benchmarks.
//!
//! Run with `cargo bench -p nice-voxels-world`. Each scene is a 3×3×3 block of chunks; the
//! benchmarks work on the centre chunk so its neighbours are real.

mod scenes;

use std::sync::LazyLock;

use divan::{Bencher, black_box, counter::ItemsCount};
use glam::IVec3;
use nice_voxels_world::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkMesher, Dirty, VoxelPos, World, downsample, index,
};
use scenes::{Scene, material::STONE};

fn main() {
    divan::main();
}

static WORLDS: LazyLock<Vec<World>> =
    LazyLock::new(|| Scene::ALL.iter().map(|s| s.region(0, 1)).collect());

fn world(scene: Scene) -> &'static World {
    &WORLDS[Scene::ALL.iter().position(|&s| s == scene).unwrap()]
}

fn center(scene: Scene) -> &'static Chunk {
    world(scene).chunk(IVec3::ZERO).unwrap()
}

/// The material an edit toggles to: stone where there's air, air where there's anything.
fn toggled(v: u16) -> u16 {
    if v == AIR { STONE } else { AIR }
}

/// The highest solid voxel in local column `(x, z)` of the centre chunk, or its bottom voxel.
fn surface(world: &World, x: usize, z: usize) -> VoxelPos {
    let chunk = world.chunk(IVec3::ZERO).unwrap();
    let y = (0..CHUNK_SIZE)
        .rev()
        .find(|&y| chunk.get(index(x, y, z)) != AIR)
        .unwrap_or(0);
    IVec3::new(x as i32, y as i32, z as i32)
}

/// Remeshes every dirty chunk; returns the total quads so the work isn't optimised away.
fn remesh(mesher: &mut ChunkMesher, world: &World, dirty: &Dirty) -> usize {
    dirty
        .0
        .iter()
        .map(|&pos| mesher.mesh_chunk(world, pos))
        .sum()
}

mod storage {
    use super::*;

    const READS: usize = 1024;

    #[divan::bench(args = Scene::ALL)]
    fn get_voxel(bencher: Bencher, scene: Scene) {
        let chunk = center(scene);
        let mut seed = 7u64;
        let indices: Vec<usize> = (0..READS)
            .map(|_| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (seed >> 33) as usize % CHUNK_VOLUME
            })
            .collect();
        bencher.counter(ItemsCount::new(READS)).bench_local(|| {
            indices
                .iter()
                .map(|&i| chunk.get(black_box(i)) as u32)
                .sum::<u32>()
        });
    }

    /// Unpacking every voxel of the chunk into a plain array.
    #[divan::bench(args = Scene::ALL)]
    fn unpack(bencher: Bencher, scene: Scene) {
        let chunk = center(scene);
        let mut out = vec![AIR; CHUNK_VOLUME];
        bencher
            .counter(ItemsCount::new(CHUNK_VOLUME))
            .bench_local(|| chunk.unpack(black_box(&mut out)));
    }

    /// Sets one voxel to a material already in the palette, and back, alternately.
    #[divan::bench(args = Scene::ALL)]
    fn set_voxel(bencher: Bencher, scene: Scene) {
        let mut chunk = center(scene).clone();
        let i = index(31, 31, 31);
        let values = [chunk.get(i), toggled(chunk.get(i))];
        let mut n = 0;
        bencher.bench_local(|| {
            n ^= 1;
            chunk.set(black_box(i), values[n])
        });
    }

    /// Sets one voxel to a material new to the chunk, which may widen every index.
    #[divan::bench(args = Scene::ALL)]
    fn set_voxel_new_material(bencher: Bencher, scene: Scene) {
        let chunk = center(scene);
        bencher
            .with_inputs(|| chunk.clone())
            .bench_local_values(|mut c| {
                c.set(index(31, 31, 31), 999);
                c
            });
    }

    /// Places a 1 m block inside the centre chunk, then removes it, alternately.
    #[divan::bench(args = Scene::ALL)]
    fn place_block_inside(bencher: Bencher, scene: Scene) {
        toggle_block(bencher, scene, IVec3::splat(5));
    }

    /// Places a 1 m block across the corner where eight chunks meet, then removes it.
    #[divan::bench(args = Scene::ALL)]
    fn place_block_corner(bencher: Bencher, scene: Scene) {
        toggle_block(bencher, scene, IVec3::splat(15));
    }

    fn toggle_block(bencher: Bencher, scene: Scene, cell: IVec3) {
        let mut world = world(scene).clone();
        let mut dirty = Dirty::default();
        let mut n = 0;
        bencher.bench_local(|| {
            n ^= 1;
            dirty.0.clear();
            world.place_block(cell, [AIR, STONE][n], &mut dirty);
        });
    }

    /// Fills a 4 m cube inside the centre chunk, then clears it, alternately.
    #[divan::bench(args = Scene::ALL)]
    fn fill_box_4m(bencher: Bencher, scene: Scene) {
        let mut world = world(scene).clone();
        let mut dirty = Dirty::default();
        let mut n = 0;
        bencher.bench_local(|| {
            n ^= 1;
            dirty.0.clear();
            world.fill_box(
                IVec3::splat(20),
                IVec3::splat(36),
                [AIR, STONE][n],
                &mut dirty,
            );
        });
    }
}

mod mesh {
    use super::*;

    /// Building the padded 64³ buffer and opaque mask from the chunk and its neighbours.
    #[divan::bench(args = Scene::ALL)]
    fn gather(bencher: Bencher, scene: Scene) {
        let mut mesher = ChunkMesher::new();
        bencher.bench_local(|| mesher.gather(world(scene), IVec3::ZERO));
    }

    /// `fast_mesh` alone, on an already gathered buffer.
    #[divan::bench(args = Scene::ALL)]
    fn fast_mesh(bencher: Bencher, scene: Scene) {
        let mut mesher = ChunkMesher::new();
        mesher.gather(world(scene), IVec3::ZERO);
        bencher.bench_local(|| {
            mesher.mesh();
            mesher.quad_count()
        });
    }

    /// The whole pipeline, including skipping chunks that can have no faces.
    #[divan::bench(args = Scene::ALL)]
    fn mesh_chunk(bencher: Bencher, scene: Scene) {
        let mut mesher = ChunkMesher::new();
        bencher.bench_local(|| mesher.mesh_chunk(world(scene), IVec3::ZERO));
    }
}

mod edit {
    use super::*;

    /// Carves (or fills) one surface voxel in the middle of the chunk, then remeshes.
    #[divan::bench(args = Scene::ALL)]
    fn voxel_inside(bencher: Bencher, scene: Scene) {
        toggle_voxel(bencher, scene, 31);
    }

    /// The same on the chunk's -x face, which also remeshes that neighbour.
    #[divan::bench(args = Scene::ALL)]
    fn voxel_border(bencher: Bencher, scene: Scene) {
        toggle_voxel(bencher, scene, 0);
    }

    fn toggle_voxel(bencher: Bencher, scene: Scene, x: usize) {
        let mut world = world(scene).clone();
        let p = surface(&world, x, 31);
        let values = [world.get_voxel(p), toggled(world.get_voxel(p))];
        let mut mesher = ChunkMesher::new();
        let mut dirty = Dirty::default();
        let mut n = 0;
        bencher.bench_local(|| {
            n ^= 1;
            dirty.0.clear();
            world.set_voxel(p, values[n], &mut dirty);
            remesh(&mut mesher, &world, &dirty)
        });
    }

    /// Places a 1 m block across an eight-chunk corner, then remeshes all eight.
    #[divan::bench(args = Scene::ALL)]
    fn block_corner(bencher: Bencher, scene: Scene) {
        let mut world = world(scene).clone();
        let mut mesher = ChunkMesher::new();
        let mut dirty = Dirty::default();
        let mut n = 0;
        bencher.bench_local(|| {
            n ^= 1;
            dirty.0.clear();
            world.place_block(IVec3::splat(15), [AIR, STONE][n], &mut dirty);
            remesh(&mut mesher, &world, &dirty)
        });
    }
}

mod lod {
    use super::*;

    /// Downsampling the eight chunks at (0..2)³ into one chunk of the next level.
    #[divan::bench(args = Scene::ALL)]
    fn downsample_8(bencher: Bencher, scene: Scene) {
        let world = world(scene);
        let children: [&Chunk; 8] = std::array::from_fn(|i| {
            world
                .chunk(IVec3::from([i & 1, (i >> 1) & 1, i >> 2].map(|c| c as i32)))
                .unwrap()
        });
        bencher.bench_local(|| downsample(black_box(children)));
    }
}

/// Edits as the game makes them: through [`EditCommand`]s on terrain plus edits, remeshing the
/// affected full-detail chunks with border masks, as the renderer does. Coarser chunks near an
/// edit are split into these, so the renderer has none of them loaded.
mod command {
    use nice_voxels_world::{
        ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, Node, Terrain, affected_meshes,
        border_masks,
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
        let terrain = Terrain::new(1, 30.0);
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
    use nice_voxels_world::{ChunkSource, Terrain};

    use super::*;

    /// Generating a full-detail chunk at the surface. Rebuilding a neighbour of an edit that has
    /// no edits of its own starts with this.
    #[divan::bench]
    fn generate_surface_chunk(bencher: Bencher) {
        let terrain = Terrain::new(1, 30.0);
        let y = terrain.height(31, 31).div_euclid(CHUNK_SIZE as i32);
        bencher.bench_local(|| terrain.chunk(0, IVec3::new(0, y, 0)));
    }
}
