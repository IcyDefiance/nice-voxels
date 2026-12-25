//! Storage, meshing and LOD benchmarks. Those of terrain and of editing it are in `crates/base`.
//!
//! Run with `cargo bench -p nice-voxels-world`. Each scene is a 3×3×3 block of chunks; the
//! benchmarks work on the centre chunk so its neighbours are real.

mod scenes;

use std::sync::LazyLock;

use divan::{Bencher, black_box, counter::ItemsCount};
use glam::IVec3;
use nice_voxels_world::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkMesher, Dirty, LocalPos, Voxel, VoxelPos, World,
    downsample, position,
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
fn toggled(v: Voxel) -> Voxel {
    if v == AIR { STONE } else { AIR }
}

/// The highest solid voxel in local column `(x, z)` of the centre chunk, or its bottom voxel.
fn surface(world: &World, x: usize, z: usize) -> VoxelPos {
    let chunk = world.chunk(IVec3::ZERO).unwrap();
    let y = (0..CHUNK_SIZE)
        .rev()
        .find(|&y| chunk.get(LocalPos::new(x, y, z)) != AIR)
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
        let positions: Vec<LocalPos> = (0..READS)
            .map(|_| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                position((seed >> 33) as usize % CHUNK_VOLUME)
            })
            .collect();
        bencher.counter(ItemsCount::new(READS)).bench_local(|| {
            positions
                .iter()
                .map(|&pos| u32::from(chunk.get(black_box(pos)).number()))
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
        let pos = LocalPos::splat(31);
        let values = [chunk.get(pos), toggled(chunk.get(pos))];
        let mut n = 0;
        bencher.bench_local(|| {
            n ^= 1;
            chunk.set(black_box(pos), values[n])
        });
    }

    /// Sets one voxel to a material new to the chunk, which may widen every index.
    #[divan::bench(args = Scene::ALL)]
    fn set_voxel_new_material(bencher: Bencher, scene: Scene) {
        let chunk = center(scene);
        bencher
            .with_inputs(|| chunk.clone())
            .bench_local_values(|mut c| {
                c.set(LocalPos::splat(31), Voxel::from_number(999));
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
