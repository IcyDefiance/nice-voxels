//! How long single calls take, on one thread.

use std::hint::black_box;
use std::time::{Duration, Instant};

use glam::ivec3;
use nice_voxels_base::terrain::Hills;
use nice_voxels_world::{AIR, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, Face, VoxelPos};
use wasmtime::{Engine, Module};

use crate::component::ComponentMod;
use crate::module::{Mod, Program, Setup, read};
use crate::source::{Chunks, Direct, Instances};
use crate::{RELIEF, SEED, ground_chunks, materials, native, reusing};

/// Few enough that the height maps all stay in the cache.
const CHUNKS: i32 = 400;
/// How long to repeat each measurement.
const REPEAT: Duration = Duration::from_millis(400);

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_unstable_by(f64::total_cmp);
    times[times.len() / 2]
}

/// The median microseconds of `run`, over all of `inputs` again and again.
fn time<I: Copy, T>(inputs: &[I], mut run: impl FnMut(I) -> T) -> f64 {
    // Short calls are measured together, as reading the clock takes about 20 ns. The first round
    // only fills caches, so the second one shows how short they are.
    let mut each = Duration::ZERO;
    for _ in 0..2 {
        let started = Instant::now();
        for &input in inputs {
            black_box(run(black_box(input)));
        }
        each = started.elapsed() / inputs.len() as u32;
    }
    let batch = if each < Duration::from_micros(5) {
        inputs.len()
    } else {
        1
    };

    let mut times = Vec::new();
    let started = Instant::now();
    while started.elapsed() < REPEAT {
        for inputs in inputs.chunks_exact(batch) {
            let started = Instant::now();
            for &input in inputs {
                black_box(run(black_box(input)));
            }
            times.push(started.elapsed().as_secs_f64() * 1e6 / batch as f64);
        }
    }
    median(times)
}

/// The median microseconds of `run` when nothing is in a cache, as `new` makes a new state for
/// each round.
fn time_first<S>(chunks: &[ChunkPos], new: impl Fn() -> S, run: impl Fn(&mut S, ChunkPos)) -> f64 {
    let mut times = Vec::new();
    for _ in 0..3 {
        let mut state = new();
        // The first few also pay for memory that's used for the first time.
        for (i, &pos) in chunks.iter().enumerate() {
            let started = Instant::now();
            run(&mut state, pos);
            if i >= 10 {
                times.push(started.elapsed().as_secs_f64() * 1e6);
            }
        }
    }
    median(times)
}

fn row(name: &str, micros: f64) {
    if micros < 2.0 {
        println!("{name:<52}{:>10.1} ns", micros * 1e3);
    } else {
        println!("{name:<52}{micros:>10.1} µs");
    }
}

fn start(setup: Setup) -> Mod {
    let program = Program::new(setup).unwrap();
    program.start(SEED, RELIEF, materials()).unwrap()
}

pub fn run() {
    let ground = ground_chunks(CHUNKS);
    let simd = Setup {
        simd: true,
        ..Setup::default()
    };

    println!("# Whole chunks");
    let hills = native();
    let modules = [("wasm", Setup::default()), ("wasm with SIMD", simd)];
    let first = time_first(&ground, native, |hills, pos| {
        black_box(hills.chunk(0, pos));
    });
    row("native: ground, new column", first);
    let first = time_first(&ground, reusing, |hills, pos| {
        black_box(hills.chunk(0, pos));
    });
    row("native, reusing memory: ground, new column", first);
    for (name, setup) in modules {
        let program = Program::new(setup).unwrap();
        let new = || program.start(SEED, RELIEF, materials()).unwrap();
        let first = time_first(&ground, new, |module, pos| {
            black_box(module.chunk(0, pos));
        });
        row(&format!("{name}: ground, new column"), first);
    }
    for (kind, dy) in [("ground", 0), ("all air", 50), ("all stone", -50)] {
        let chunks: Vec<_> = ground
            .iter()
            .map(|pos| ChunkPos(pos.0 + ivec3(0, dy, 0)))
            .collect();
        let time_native = time(&chunks, |pos| hills.chunk(0, pos));
        row(&format!("native: {kind}, column known"), time_native);
        let hills = reusing();
        let time_reusing = time(&chunks, |pos| hills.chunk(0, pos));
        row(
            &format!("native, reusing memory: {kind}, column known"),
            time_reusing,
        );
        for (name, setup) in modules {
            let mut module = start(setup);
            let time_wasm = time(&chunks, |pos| module.chunk(0, pos));
            row(&format!("{name}: {kind}, column known"), time_wasm);
        }
    }

    println!("# Parts of a chunk at the ground, column known");
    parts(&ground);

    println!("# Small questions");
    small(&hills, &ground);

    println!("# Limits: a call that does nothing, a chunk with a known column, and a new one");
    limits(&ground);

    println!("# Starting");
    starting();
}

fn parts(ground: &[ChunkPos]) {
    let opened = hills::Hills::new(SEED, RELIEF, materials());
    let mut voxels = vec![AIR; CHUNK_VOLUME];
    let fill = time(ground, |pos| opened.fill(0, pos, &mut voxels));
    row("native: make voxels", fill);
    row(
        "native: store them",
        time(ground, |_| Chunk::from_dense(&voxels)),
    );

    for (name, simd) in [("wasm", false), ("wasm with SIMD", true)] {
        let mut module = start(Setup {
            simd,
            ..Setup::default()
        });
        row(
            &format!("{name}: make voxels"),
            time(ground, |pos| module.leave_dense(0, pos)),
        );
        row(
            &format!("{name}: make runs"),
            time(ground, |pos| module.leave_runs(0, pos)),
        );
        row(
            &format!("{name}: make palette"),
            time(ground, |pos| module.leave_palette(0, pos)),
        );
    }

    let mut module = start(Setup::default());
    let pos = ground[0];
    let list = module.leave_dense(0, pos);
    row(
        "host: check and store voxels",
        time(ground, |_| module.take_dense(list)),
    );
    let list = module.leave_runs(0, pos);
    println!("({} runs)", list >> 32);
    row(
        "host: check and store runs",
        time(ground, |_| module.take_runs(list)),
    );
    let list = module.leave_palette(0, pos);
    row(
        "host: check and copy palette",
        time(ground, |_| module.take_palette(list)),
    );

    let mut component = ComponentMod::new().unwrap();
    let copied = time(ground, |pos| component.copied(0, pos));
    row("component: make voxels, copied", copied);
    let borrowed = time(ground, |pos| component.borrowed(0, pos));
    row("component: make voxels, not copied", borrowed);
    let one = [(); 1000];
    row(
        "component: call that does nothing",
        time(&one, |()| component.nothing()),
    );
}

fn small(hills: &Hills, ground: &[ChunkPos]) {
    let program = Program::new(Setup::default()).unwrap();
    let direct = || Direct {
        instances: Instances::new(&program, 1, SEED, RELIEF, materials()),
        surface: hills.surface_range(),
    };
    let sources: [(&str, Box<dyn ChunkSource>); 3] = [
        ("native", Box::new(native())),
        ("wasm", Box::new(direct())),
        ("host, from kept chunks", Box::new(Chunks::new(direct()))),
    ];
    // Voxels around the ground, in 40 chunks.
    let voxels: Vec<VoxelPos> = (0..2000)
        .map(|i| ground[i % 40].origin() + ivec3(i as i32 % 61, i as i32 % 59, i as i32 % 53))
        .collect();
    let columns: Vec<VoxelPos> = voxels
        .iter()
        .map(|p| ivec3(p.x, hills.height(p.x, p.z) + 3, p.z))
        .collect();

    for (name, source) in &sources {
        row(
            &format!("{name}: voxel"),
            time(&voxels, |p| source.voxel(0, p)),
        );
        // The space a player takes up, just above the ground.
        let any = time(&columns, |p| source.any_solid(p, p + ivec3(3, 8, 3)));
        row(&format!("{name}: any_solid, player"), any);
        let masks = time(&ground[..40], |pos| source.face_mask(0, pos, Face::PosX));
        row(&format!("{name}: face_mask"), masks);
    }
    let mut module = start(Setup::default());
    row(
        "wasm: call that does nothing",
        time(&[(); 1000], |()| module.nothing()),
    );
}

fn limits(ground: &[ChunkPos]) {
    let none = Setup::default();
    let setups = [
        ("none", none),
        ("fuel", Setup { fuel: true, ..none }),
        (
            "epochs",
            Setup {
                epochs: true,
                ..none
            },
        ),
        (
            "memory limit",
            Setup {
                memory_limit: Some(128 << 20),
                ..none
            },
        ),
        (
            "same NaNs",
            Setup {
                same_nans: true,
                ..none
            },
        ),
        (
            "epochs, memory limit, SIMD, same NaNs",
            Setup {
                simd: true,
                epochs: true,
                memory_limit: Some(128 << 20),
                same_nans: true,
                ..none
            },
        ),
    ];
    for (name, setup) in setups {
        let program = Program::new(setup).unwrap();
        let new = || program.start(SEED, RELIEF, materials()).unwrap();
        let mut module = new();
        let nothing = time(&[(); 1000], |()| module.nothing());
        let known = time(ground, |pos| module.chunk(0, pos));
        let first = time_first(ground, new, |module, pos| {
            black_box(module.chunk(0, pos));
        });
        println!(
            "{name:<40}{:>8.1} ns{known:>10.1} µs{first:>10.1} µs",
            nothing * 1e3
        );
    }
}

fn starting() {
    let once = [(); 1];
    let engine = Engine::default();
    let bytes = read("plain.wasm");
    let compile = time(&once, |()| Module::new(&engine, &bytes).unwrap());
    row("compile", compile);
    let saved = Module::new(&engine, &bytes).unwrap().serialize().unwrap();
    println!(
        "({} KB of wasm, {} KB compiled)",
        bytes.len() / 1000,
        saved.len() / 1000
    );
    // SAFETY: it was just made by the same engine.
    let load = time(&once, |()| unsafe {
        Module::deserialize(&engine, &saved).unwrap()
    });
    row("load it compiled", load);

    for pooling in [false, true] {
        let program = Program::new(Setup {
            pooling,
            ..Setup::default()
        })
        .unwrap();
        let start = time(&once, |()| {
            program.start(SEED, RELIEF, materials()).unwrap()
        });
        row(
            &format!("start and drop an instance, pooling {pooling}"),
            start,
        );
    }
}
