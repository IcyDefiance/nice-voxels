//! Loading the first view and flying, with the same chunks in the same order as the game's
//! `voxel_world/streaming.rs`: generating, border masks and meshing, but no graphics card.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use glam::{DVec3, dvec3};
use nice_voxels_world::{
    AIR, ChunkMesher, ChunkPos, ChunkSource, LodSettings, LodTree, Node, border_masks,
};
use rayon::ThreadPoolBuilder;
use rayon::prelude::*;

use crate::module::{Program, Setup};
use crate::source::{Chunks, Columns, Direct, Instances};
use crate::{RELIEF, SEED, materials, native, reusing};

/// The game uses half of the 32 threads for this.
const THREADS: usize = 16;
/// The voxels in a metre.
const METRE: f64 = 4.0;
const SETTINGS: LodSettings = LodSettings {
    detail_radius: 128.0 * METRE,
    view_radius: 16_384.0 * METRE,
};
/// How far the camera moves before the game looks for missing chunks, in voxels.
const STEP: f64 = 8.0;
const FLIGHT_METRES: f64 = 2000.0;
/// In metres per second.
const SPEED: f64 = 200.0;

/// Makes terrain with nothing in its caches.
type NewSource<'a> = dyn Fn() -> Box<dyn ChunkSource> + 'a;

/// Nanoseconds of all threads together.
#[derive(Default)]
struct Work {
    terrain: AtomicU64,
    mesh: AtomicU64,
}

/// Loads chunks until nothing is missing. Returns how many.
fn load(tree: &mut LodTree, source: &dyn ChunkSource, work: &Work) -> usize {
    thread_local! {
        static MESHER: RefCell<ChunkMesher> = RefCell::new(ChunkMesher::new());
    }
    let mut count = 0;
    loop {
        let missing = tree.missing();
        if missing.is_empty() {
            return count;
        }
        count += missing.len();

        let top_level = tree.top_level();
        missing
            .par_iter()
            .with_max_len(1)
            .for_each(|&Node { level, pos }| {
                let started = Instant::now();
                let chunk = source.chunk(level, pos);
                let borders =
                    (!chunk.is_all(AIR)).then(|| border_masks(source, level, pos, top_level));
                let generated = Instant::now();
                if let Some(borders) = borders {
                    MESHER.with_borrow_mut(|mesher| mesher.mesh(&chunk, &borders));
                }
                let nanos = |duration: std::time::Duration| duration.as_nanos() as u64;
                work.terrain.fetch_add(nanos(generated - started), Relaxed);
                work.mesh.fetch_add(nanos(generated.elapsed()), Relaxed);
            });

        for node in missing {
            tree.set_ready(node);
        }
        tree.advance();
    }
}

struct Result {
    chunks: usize,
    /// All in milliseconds.
    load: f64,
    load_terrain: f64,
    load_mesh: f64,
    flight_chunks: usize,
    /// Work of all threads together for a second of flying.
    flight_terrain: f64,
    flight_mesh: f64,
    longest_step: f64,
}

fn replay(source: &dyn ChunkSource, start: DVec3) -> Result {
    let mut tree = LodTree::new(SETTINGS, source.surface_range());
    let millis = |nanos: &AtomicU64| nanos.load(Relaxed) as f64 / 1e6;

    let work = Work::default();
    let started = Instant::now();
    tree.set_camera(start);
    let chunks = load(&mut tree, source, &work);
    let load_time = started.elapsed().as_secs_f64() * 1e3;
    assert!(tree.is_settled());

    let flight = Work::default();
    let mut flight_chunks = 0;
    let mut longest_step: f64 = 0.0;
    let steps = (FLIGHT_METRES * METRE / STEP) as i32;
    for step in 1..=steps {
        let started = Instant::now();
        tree.set_camera(start + dvec3(0.0, 20.0 * METRE, f64::from(step) * STEP));
        flight_chunks += load(&mut tree, source, &flight);
        longest_step = longest_step.max(started.elapsed().as_secs_f64() * 1e3);
    }

    let seconds = FLIGHT_METRES / SPEED;
    Result {
        chunks,
        load: load_time,
        load_terrain: millis(&work.terrain),
        load_mesh: millis(&work.mesh),
        flight_chunks,
        flight_terrain: millis(&flight.terrain) / seconds,
        flight_mesh: millis(&flight.mesh) / seconds,
        longest_step,
    }
}

pub fn run() {
    let hills = native();
    let start = dvec3(0.0, f64::from(hills.height(0, 0)) + 20.0 * METRE, 0.0);
    let surface = hills.surface_range();
    let plain = Program::new(Setup::default()).unwrap();
    // What the game would really use.
    let safe = Program::new(Setup {
        simd: true,
        epochs: true,
        memory_limit: Some(128 << 20),
        ..Setup::default()
    })
    .unwrap();
    let instances = |program| Instances::new(program, THREADS, SEED, RELIEF, materials());
    let direct = |program| Direct {
        instances: instances(program),
        surface: surface.clone(),
    };

    let new: [(&str, &NewSource); 7] = [
        ("native", &|| Box::new(native())),
        ("native, reusing memory", &|| Box::new(reusing())),
        ("wasm, module keeps heights", &|| Box::new(direct(&plain))),
        ("same, SIMD and limits", &|| Box::new(direct(&safe))),
        ("wasm, game keeps heights, SIMD, limits", &|| {
            Box::new(Columns::new(instances(&safe), surface.clone()))
        }),
        ("native, game only asks for chunks", &|| {
            Box::new(Chunks::new(native()))
        }),
        ("wasm, game only asks for chunks", &|| {
            Box::new(Chunks::new(direct(&safe)))
        }),
    ];

    let pool = ThreadPoolBuilder::new()
        .num_threads(THREADS)
        .build()
        .unwrap();
    println!(
        "{:<40}{:>8}{:>9}{:>9}{:>8} |{:>8}{:>9}{:>8}{:>9}",
        "", "load ms", "terrain", "meshing", "chunks", "flying", "terrain", "meshing", "longest"
    );
    for (name, new) in new {
        let mut results: Vec<Result> = (0..3)
            .map(|_| {
                let source = new();
                pool.install(|| replay(&*source, start))
            })
            .collect();
        results.sort_unstable_by(|a, b| a.load.total_cmp(&b.load));
        let r = &results[1];
        println!(
            "{name:<40}{:>8.0}{:>9.0}{:>9.0}{:>8} |{:>8}{:>9.0}{:>8.0}{:>9.1}",
            r.load,
            r.load_terrain,
            r.load_mesh,
            r.chunks,
            r.flight_chunks,
            r.flight_terrain,
            r.flight_mesh,
            r.longest_step
        );
    }
    println!("(terrain and meshing: ms of all threads together, when flying for each second)");

    let source = direct(&safe);
    pool.install(|| replay(&source, start));
    let mib = source.instances.memory_bytes() >> 20;
    println!("memory of the {THREADS} instances after loading and flying: {mib} MiB");

    throughput(&safe);
}

/// New ground chunks in a second, in columns not seen before.
fn throughput(program: &Program) {
    println!("# Ground chunks per second, all in new columns");
    for threads in [1, 16, 32] {
        let pool = ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let count = 400 * threads as i32;
        let measure = |source: &dyn ChunkSource| {
            let chunk = |i: i32| {
                let pos = ChunkPos::new(i % 97, 0, i / 97);
                std::hint::black_box(source.chunk(0, pos));
            };
            pool.install(|| {
                // So that memory is in use already, and threads are awake.
                (100_000..100_000 + count / 4)
                    .into_par_iter()
                    .for_each(chunk);
                let started = Instant::now();
                (0..count).into_par_iter().for_each(chunk);
                f64::from(count) / started.elapsed().as_secs_f64()
            })
        };
        let native_rate = measure(&native());
        let reusing_rate = measure(&reusing());
        let wasm_rate = measure(&Direct {
            instances: Instances::new(program, threads, SEED, RELIEF, materials()),
            surface: 0..1,
        });
        println!(
            "{threads:>3} threads: native {native_rate:.0}, reusing memory {reusing_rate:.0}, \
             wasm {wasm_rate:.0}"
        );
    }
}
