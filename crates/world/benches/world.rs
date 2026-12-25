//! Storage, meshing and LOD benchmarks. Those of terrain and of editing it are in `crates/base`.
//!
//! Run with `cargo bench -p nice-voxels-world`. They work on the chunk at the origin of
//! each scene, with real neighbours.

mod scenes;

use std::sync::LazyLock;

use divan::{Bencher, black_box, counter::ItemsCount};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, Chunk, ChunkMesher, ChunkPos, LocalPos, Voxel, downsample, position,
};
use scenes::{Centre, Scene, material::STONE};

fn main() {
    divan::main();
}

static CENTRES: LazyLock<Vec<Centre>> =
    LazyLock::new(|| Scene::ALL.iter().map(|s| s.centre(0)).collect());

fn centre(scene: Scene) -> &'static Centre {
    &CENTRES[Scene::ALL.iter().position(|&s| s == scene).unwrap()]
}

/// The material an edit toggles to: stone where there's air, air where there's anything.
fn toggled(v: Voxel) -> Voxel {
    if v == AIR { STONE } else { AIR }
}

mod storage {
    use super::*;

    const READS: usize = 1024;

    #[divan::bench(args = Scene::ALL)]
    fn get_voxel(bencher: Bencher, scene: Scene) {
        let chunk = &centre(scene).chunk;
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
        let chunk = &centre(scene).chunk;
        let mut out = vec![AIR; CHUNK_VOLUME];
        bencher
            .counter(ItemsCount::new(CHUNK_VOLUME))
            .bench_local(|| chunk.unpack(black_box(&mut out)));
    }

    /// Sets one voxel to a material already in the palette, and back, alternately.
    #[divan::bench(args = Scene::ALL)]
    fn set_voxel(bencher: Bencher, scene: Scene) {
        let mut chunk = centre(scene).chunk.clone();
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
        let chunk = &centre(scene).chunk;
        bencher
            .with_inputs(|| chunk.clone())
            .bench_local_values(|mut c| {
                c.set(LocalPos::splat(31), Voxel::from_number(999));
                c
            });
    }
}

mod mesh {
    use super::*;

    /// `fast_mesh` alone, on buffers that are already filled.
    #[divan::bench(args = Scene::ALL)]
    fn fast_mesh(bencher: Bencher, scene: Scene) {
        let mut mesher = ChunkMesher::new();
        centre(scene).mesh(&mut mesher);
        bencher.bench_local(|| {
            mesher.mesh();
            mesher.quad_count()
        });
    }

    /// The whole pipeline: filling the buffers from a chunk and its borders, then `fast_mesh`.
    #[divan::bench(args = Scene::ALL)]
    fn mesh_chunk(bencher: Bencher, scene: Scene) {
        let mut mesher = ChunkMesher::new();
        bencher.bench_local(|| centre(scene).mesh(&mut mesher));
    }
}

mod lod {
    use super::*;

    /// Downsampling the eight chunks at (0..2)³ into one chunk of the next level.
    #[divan::bench(args = Scene::ALL)]
    fn downsample_8(bencher: Bencher, scene: Scene) {
        let children: [Chunk; 8] = std::array::from_fn(|i| {
            let [x, y, z] = [i & 1, i >> 1 & 1, i >> 2].map(|c| c as i32);
            scene.chunk(0, ChunkPos::new(x, y, z))
        });
        bencher.bench_local(|| downsample(black_box(children.each_ref())));
    }
}
