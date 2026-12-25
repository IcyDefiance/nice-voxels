//! Measures each scene, then scales the numbers up to a whole view distance.
//!
//! Run with `cargo run -p nice-voxels-world --release --example report -- [flags]`:
//!
//! - `--radius <m>`: view distance (default 512).
//! - `--height <m>`: world height (default 384).
//! - `--lod0 <m>`: radius drawn at full detail (default 64). Each further LOD level doubles it.
//! - `--relief <m>`: height range of the surface (default 30). Sets how many chunks in each
//!   column hold any surface; the rest are uniform air or stone.
//! - `--mix <scene=share,...>`: what surface chunks contain (default
//!   `terrain=0.9,house-1m=0.05,house-carved=0.05`).

#[path = "../benches/scenes/mod.rs"]
mod scenes;

use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::{Duration, Instant};

use glam::IVec3;
use nice_voxels_world::{AIR, CHUNK_SIZE, Chunk, ChunkMesher, Dirty, LocalPos, World};
use rayon::prelude::*;
use scenes::{Scene, material::STONE};

const LEVELS: u32 = 4;
const CHUNK_M: f64 = CHUNK_SIZE as f64 * 0.25;

struct Args {
    radius: f64,
    height: f64,
    lod0: f64,
    relief: f64,
    mix: Vec<(Scene, f64)>,
}

fn parse_args() -> Args {
    let mut args = Args {
        radius: 512.0,
        height: 384.0,
        lod0: 64.0,
        relief: 30.0,
        mix: vec![
            (Scene::Terrain, 0.9),
            (Scene::House1m, 0.05),
            (Scene::HouseCarved, 0.05),
        ],
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().unwrap_or_else(|| panic!("{flag} needs a value"));
        let num = || value.parse::<f64>().expect("expected a number");
        match flag.as_str() {
            "--radius" => args.radius = num(),
            "--height" => args.height = num(),
            "--lod0" => args.lod0 = num(),
            "--relief" => args.relief = num(),
            "--mix" => {
                args.mix = value
                    .split(',')
                    .map(|part| {
                        let (name, share) = part.split_once('=').expect("expected scene=share");
                        let scene = *Scene::ALL
                            .iter()
                            .find(|s| s.name() == name)
                            .unwrap_or_else(|| panic!("unknown scene {name}"));
                        (scene, share.parse().expect("expected a number"))
                    })
                    .collect();
            }
            _ => panic!("unknown flag {flag}"),
        }
    }
    let total: f64 = args.mix.iter().map(|m| m.1).sum();
    for m in &mut args.mix {
        m.1 /= total;
    }
    args
}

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

fn us(d: Duration) -> f64 {
    d.as_secs_f64() * 1e6
}

/// Measurements of a scene's centre chunk at one LOD level.
#[derive(Clone, Copy, Default)]
struct Stats {
    bytes: usize,
    lz4_bytes: usize,
    palette: usize,
    bits: u32,
    quads: usize,
    mesh_us: f64,
}

fn measure(world: &World) -> Stats {
    let chunk = world.chunk(IVec3::ZERO).unwrap();
    let mut mesher = ChunkMesher::new();
    let quads = mesher.mesh_chunk(world, IVec3::ZERO);
    let mesh = median(51, || {
        mesher.mesh_chunk(world, IVec3::ZERO);
    });
    Stats {
        bytes: size_of::<Chunk>() + chunk.heap_bytes(),
        lz4_bytes: lz4_flex::compress_prepend_size(&chunk.to_bytes()).len(),
        palette: chunk.palette_len(),
        bits: chunk.bits(),
        quads,
        mesh_us: us(mesh),
    }
}

/// Median time to toggle one voxel at local `(x, surface, 31)` of the centre chunk and remesh.
fn edit_us(world: &World, x: usize) -> f64 {
    let mut world = world.clone();
    let chunk = world.chunk(IVec3::ZERO).unwrap();
    let y = (0..CHUNK_SIZE)
        .rev()
        .find(|&y| chunk.get(LocalPos::new(x, y, 31)) != AIR)
        .unwrap_or(0);
    let p = IVec3::new(x as i32, y as i32, 31);
    let original = world.get_voxel(p);
    let values = [original, if original == AIR { STONE } else { AIR }];
    let mut mesher = ChunkMesher::new();
    let mut dirty = Dirty::default();
    let mut n = 0;
    us(median(201, || {
        n ^= 1;
        dirty.0.clear();
        world.set_voxel(p, values[n], &mut dirty);
        for &pos in &dirty.0 {
            mesher.mesh_chunk(&world, pos);
        }
    }))
}

fn mib(bytes: f64) -> String {
    format!("{:.1} MiB", bytes / (1024.0 * 1024.0))
}

fn main() {
    let args = parse_args();
    let threads = rayon::current_num_threads();

    println!("# Per-scene results, centre chunk of a 3×3×3 block\n");
    println!("Chunks are {CHUNK_SIZE}³ voxels ({CHUNK_M} m). Quads are 8 bytes each.\n");
    let mut stats: HashMap<(Scene, u32), Stats> = HashMap::new();
    let mut worlds: HashMap<Scene, World> = HashMap::new();
    for scene in Scene::ALL {
        for level in 0..LEVELS {
            let world = scene.region(level, 1);
            stats.insert((scene, level), measure(&world));
            if level == 0 {
                worlds.insert(scene, world);
            }
        }
    }

    println!(
        "| Scene | Bytes | LZ4 bytes | Materials | Bits/voxel | Quads | Mesh bytes | Mesh µs |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");
    for scene in Scene::ALL {
        let s = stats[&(scene, 0)];
        println!(
            "| {scene} | {} | {} | {} | {} | {} | {} | {:.1} |",
            s.bytes,
            s.lz4_bytes,
            s.palette,
            s.bits,
            s.quads,
            s.quads * 8,
            s.mesh_us
        );
    }

    println!("\n## By LOD level (quads / mesh µs)\n");
    println!("Level k samples the scene every 2ᵏ voxels; a chunk covers {CHUNK_M} m × 2ᵏ.\n");
    println!("| Scene | LOD 0 | LOD 1 | LOD 2 | LOD 3 |");
    println!("|---|---:|---:|---:|---:|");
    for scene in Scene::ALL {
        let cells: Vec<String> = (0..LEVELS)
            .map(|l| {
                let s = stats[&(scene, l)];
                format!("{} / {:.1}", s.quads, s.mesh_us)
            })
            .collect();
        println!("| {scene} | {} |", cells.join(" | "));
    }

    println!("\n## Edit to new mesh (median µs)\n");
    println!("| Scene | Inside chunk | On -x face (2 chunks) |");
    println!("|---|---:|---:|");
    for scene in Scene::ALL {
        let world = &worlds[&scene];
        println!(
            "| {scene} | {:.1} | {:.1} |",
            edit_us(world, 31),
            edit_us(world, 0)
        );
    }

    // Parallel meshing throughput, to turn single-thread times into load times.
    let terrain = &worlds[&Scene::Terrain];
    let jobs = threads * 200;
    let start = Instant::now();
    let total_quads: usize = (0..jobs)
        .into_par_iter()
        .map_init(ChunkMesher::new, |m, _| m.mesh_chunk(terrain, IVec3::ZERO))
        .sum();
    let parallel_us = us(start.elapsed()) / jobs as f64;
    std::hint::black_box(total_quads);
    let speedup = stats[&(Scene::Terrain, 0)].mesh_us / parallel_us;
    println!(
        "\nParallel meshing: {threads} threads, {parallel_us:.1} µs per terrain chunk, \
         {speedup:.1}× one thread.\n"
    );

    println!("# Whole view distance\n");
    println!(
        "View radius {} m, world height {} m, full detail to {} m, surface relief {} m.",
        args.radius, args.height, args.lod0, args.relief
    );
    let mix: Vec<String> = args
        .mix
        .iter()
        .map(|(s, f)| format!("{s} {:.0}%", f * 100.0))
        .collect();
    println!("Surface chunks: {}.\n", mix.join(", "));
    println!(
        "| LOD | Ring (m) | Chunk (m) | Columns | Chunks | Surface chunks | Quads | Mesh time (1 thread) |"
    );
    println!("|---:|---|---:|---:|---:|---:|---:|---:|");
    let (mut all_chunks, mut all_surface, mut all_quads, mut all_mesh_us, mut all_bytes) =
        (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut inner = 0.0;
    let mut level = 0;
    while inner < args.radius {
        let outer = (args.lod0 * f64::from(1 << level)).min(args.radius);
        let chunk_m = CHUNK_M * f64::from(1 << level);
        let columns = PI * (outer * outer - inner * inner) / (chunk_m * chunk_m);
        let per_column = (args.height / chunk_m).ceil();
        let surface_per_column = ((args.relief / chunk_m).ceil() + 1.0).min(per_column);
        let chunks = columns * per_column;
        let surface = columns * surface_per_column;
        // Levels past the measured ones reuse the last measurement.
        let measured = level.min(LEVELS - 1);
        let (mut quads, mut mesh_us, mut bytes) = (0.0, 0.0, 0.0);
        for &(scene, share) in &args.mix {
            let s = stats[&(scene, measured)];
            quads += share * s.quads as f64;
            mesh_us += share * s.mesh_us;
            bytes += share * s.bytes as f64;
        }
        let uniform_bytes = size_of::<Chunk>() as f64;
        println!(
            "| {level} | {inner:.0}–{outer:.0} | {chunk_m} | {columns:.0} | {chunks:.0} | {surface:.0} | {:.0} | {:.0} ms |",
            surface * quads,
            surface * mesh_us / 1e3
        );
        all_chunks += chunks;
        all_surface += surface;
        all_quads += surface * quads;
        all_mesh_us += surface * mesh_us;
        all_bytes += surface * bytes + (chunks - surface) * uniform_bytes;
        inner = outer;
        level += 1;
    }
    // A hash map entry is the 12-byte key and 16-byte chunk padded to 32, plus a control
    // byte: 17 bytes on top of the chunk, before the map's spare capacity.
    let map_bytes = all_chunks * 17.0;
    println!(
        "\nTotal: {all_chunks:.0} chunks, {all_surface:.0} with surface, {:.1} M quads.\n",
        all_quads / 1e6
    );

    let ram = all_bytes + map_bytes;
    let gpu = all_quads * 8.0;
    let load_s = all_mesh_us / 1e6 / speedup;
    let typical = stats[&(Scene::Terrain, 0)];
    let carved_edit = edit_us(&worlds[&Scene::HouseCarved], 0);

    println!("| Budget | Target | Result | |");
    println!("|---|---|---|---|");
    let row = |name: &str, target: &str, result: String, ok: bool| {
        println!(
            "| {name} | {target} | {result} | {} |",
            if ok { "within" } else { "OVER" }
        );
    };
    row(
        "Mesh a terrain chunk",
        "< 200 µs",
        format!("{:.1} µs", typical.mesh_us),
        typical.mesh_us < 200.0,
    );
    row(
        "Edit to mesh, carved house, on a border",
        "< 1 ms",
        format!("{carved_edit:.1} µs"),
        carved_edit < 1000.0,
    );
    let uniform = size_of::<Chunk>();
    row(
        "Uniform chunk",
        "≤ 16 bytes",
        format!("{uniform} bytes + ~17 bytes of map"),
        uniform <= 16,
    );
    row(
        "Voxel data in RAM, whole view",
        "< 2 GiB",
        mib(ram),
        ram < 2.0 * 1024.0 * 1024.0 * 1024.0,
    );
    row(
        "Quads, whole view",
        "< 20 M",
        format!("{:.1} M ({} on the GPU)", all_quads / 1e6, mib(gpu)),
        all_quads < 20e6,
    );
    println!(
        "\nMeshing the whole view at load: {:.0} ms on {threads} threads \
         (world generation not included).",
        load_s * 1e3
    );
}
