//! Storage, meshing and LOD benchmarks. Those of terrain and of editing it are in `crates/base`.
//!
//! Run with `cargo bench -p nice-voxels-world`, or only some with `-- <name>`. Those of chunks work
//! on the chunk at the origin of each scene, with real neighbours.

mod scenes;

use std::sync::LazyLock;

use divan::{Bencher, black_box, counter::ItemsCount};
use glam::{DVec3, dvec3};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, Chunk, ChunkMesher, Face, LocalPos, LodSettings, LodTree, VOXEL_SIZE, Voxel,
    position,
};
use scenes::{Centre, Scene, material::STONE};

fn main() {
    divan::main();
}

/// The chunk at the origin of `scene`. All of them are built only once.
fn centre(scene: Scene) -> &'static Centre {
    static CENTRES: LazyLock<[Centre; 6]> = LazyLock::new(|| Scene::ALL.map(|s| s.centre(0)));
    &CENTRES[scene as usize]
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

    /// Packing a plain array of voxels into a chunk.
    #[divan::bench(args = Scene::ALL)]
    fn pack(bencher: Bencher, scene: Scene) {
        let mut voxels = vec![AIR; CHUNK_VOLUME];
        centre(scene).chunk.unpack(&mut voxels);
        bencher
            .counter(ItemsCount::new(CHUNK_VOLUME))
            .bench_local(|| Chunk::from_dense(black_box(&voxels)));
    }

    /// The solid voxels on all six sides.
    #[divan::bench(args = Scene::ALL)]
    fn face_masks(bencher: Bencher, scene: Scene) {
        let chunk = &centre(scene).chunk;
        bencher.bench_local(|| Face::ALL.map(|face| black_box(chunk).face_mask(face)));
    }

    /// Changes one voxel between solid and air, back and forth. In a chunk of one material, that
    /// makes room for a second one and collapses it again.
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
            mesher.mesh_buffers();
            mesher.quad_count()
        });
    }

    /// The whole pipeline: filling the buffers from a chunk and its borders, then `fast_mesh`.
    #[divan::bench(args = Scene::ALL)]
    fn mesh_chunk(bencher: Bencher, scene: Scene) {
        let centre = centre(scene);
        let mut mesher = ChunkMesher::new();
        bencher.bench_local(|| centre.mesh(&mut mesher));
    }
}

/// Choosing what to draw, without loading it.
mod lod {
    use super::*;

    /// How far there's full detail, in metres.
    const DETAIL: f64 = 128.0;
    /// View distances in metres.
    const VIEWS: [u32; 3] = [1024, 4096, 16384];

    /// A tree over ground of 30 m relief.
    fn tree(view: u32) -> LodTree {
        let settings = LodSettings {
            detail_radius: DETAIL / VOXEL_SIZE,
            view_radius: f64::from(view) / VOXEL_SIZE,
        };
        LodTree::new(settings, -60..60)
    }

    /// Moves the camera, and draws everything as if it had loaded at once.
    fn draw_from(tree: &mut LodTree, camera: DVec3) {
        tree.set_camera(camera);
        while !tree.is_settled() {
            for node in tree.missing() {
                tree.set_ready(node);
            }
            black_box(tree.advance());
        }
    }

    /// The whole view, from nothing.
    #[divan::bench(args = VIEWS)]
    fn first_view(bencher: Bencher, view: u32) {
        bencher
            .with_inputs(|| tree(view))
            .bench_local_values(|mut tree| {
                draw_from(&mut tree, DVec3::ZERO);
                tree
            });
    }

    /// Flying at 100 m/s, 60 times a second.
    #[divan::bench(args = VIEWS)]
    fn fly(bencher: Bencher, view: u32) {
        let mut tree = tree(view);
        let mut camera = DVec3::ZERO;
        draw_from(&mut tree, camera);
        bencher.bench_local(|| {
            camera += dvec3(100.0 / 60.0 / VOXEL_SIZE, 0.0, 0.0);
            draw_from(&mut tree, camera);
        });
    }
}
