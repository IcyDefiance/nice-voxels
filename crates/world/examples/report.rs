//! Measures the memory, quads and meshing time of a chunk of each benchmark scene.
//!
//! Run with `cargo run -p nice-voxels-world --release --example report`. It prints Markdown tables.

#[path = "../benches/scenes/mod.rs"]
mod scenes;

use std::hint::black_box;
use std::time::{Duration, Instant};

use nice_voxels_world::{CHUNK_SIZE, Chunk, ChunkMesher, VOXEL_SIZE};
use rayon::prelude::*;
use scenes::{Centre, Scene};

/// The LOD levels measured.
const LEVELS: usize = 4;

/// The median time of `runs` calls.
fn median(runs: usize, mut f: impl FnMut()) -> Duration {
    let mut times: Vec<Duration> = (0..runs)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[runs / 2]
}

fn microseconds(time: Duration) -> f64 {
    time.as_secs_f64() * 1e6
}

/// Measurements of a scene's centre chunk at one LOD level.
struct Stats {
    bytes: usize,
    lz4_bytes: usize,
    palette: usize,
    bits: u32,
    quads: usize,
    /// In microseconds.
    mesh_time: f64,
}

fn measure(centre: &Centre) -> Stats {
    let chunk = &centre.chunk;
    let mut mesher = ChunkMesher::new();
    let quads = centre.mesh(&mut mesher);
    let mesh_time = median(51, || {
        centre.mesh(&mut mesher);
    });

    Stats {
        bytes: size_of::<Chunk>() + chunk.heap_bytes(),
        lz4_bytes: lz4_flex::compress_prepend_size(&chunk.to_bytes()).len(),
        palette: chunk.palette_len(),
        bits: chunk.bits(),
        quads,
        mesh_time: microseconds(mesh_time),
    }
}

fn main() {
    let scenes: Vec<(Scene, [Stats; LEVELS])> = Scene::ALL
        .into_iter()
        .map(|scene| {
            (
                scene,
                std::array::from_fn(|level| measure(&scene.centre(level as u32))),
            )
        })
        .collect();

    let width = CHUNK_SIZE as f64 * VOXEL_SIZE;
    println!("# One chunk of each scene, with real neighbours\n");
    println!("Chunks are {CHUNK_SIZE}³ voxels ({width} m).\n");
    println!("| Scene | Bytes | LZ4 bytes | Materials | Bits/voxel | Quads | Mesh µs |");
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for (scene, [stats, ..]) in &scenes {
        let Stats {
            bytes,
            lz4_bytes,
            palette,
            bits,
            quads,
            mesh_time,
        } = stats;
        println!(
            "| {scene} | {bytes} | {lz4_bytes} | {palette} | {bits} | {quads} | {mesh_time:.1} |"
        );
    }

    println!("\n# By LOD level (quads / mesh µs)\n");
    println!("Level k samples the scene every 2ᵏ voxels; a chunk covers {width} m × 2ᵏ.\n");
    println!("| Scene | LOD 0 | LOD 1 | LOD 2 | LOD 3 |");
    println!("|---|---:|---:|---:|---:|");
    for (scene, levels) in &scenes {
        let cells = levels
            .each_ref()
            .map(|stats| format!("{} / {:.1}", stats.quads, stats.mesh_time));
        println!("| {scene} | {} |", cells.join(" | "));
    }

    let threads = rayon::current_num_threads();
    let terrain = Scene::Terrain.centre(0);
    let one = measure(&terrain).mesh_time;
    let all = parallel_mesh_time(&terrain, threads * 200);
    println!("\n# On all threads\n");
    println!(
        "{threads} threads mesh a terrain chunk every {all:.1} µs, {:.1}× as fast as one.",
        one / all
    );
}

/// How often a chunk is finished when all threads mesh `count` of them, in microseconds.
fn parallel_mesh_time(centre: &Centre, count: usize) -> f64 {
    let start = Instant::now();
    (0..count)
        .into_par_iter()
        .for_each_init(ChunkMesher::new, |mesher, _| {
            black_box(centre.mesh(mesher));
        });
    microseconds(start.elapsed()) / count as f64
}
