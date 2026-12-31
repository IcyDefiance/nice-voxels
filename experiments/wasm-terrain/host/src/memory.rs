//! What instances take, what replacing them gives back, and whether limits work.

use std::fs;
use std::time::Instant;

use nice_voxels_world::ChunkPos;
use wasmtime::Trap;

use crate::module::{Mod, Program, Setup};
use crate::{RELIEF, SEED, ground_chunks, materials, native};
use nice_voxels_world::ChunkSource;

/// Memory in use by the whole program, in MiB.
fn resident() -> f64 {
    let pages = fs::read_to_string("/proc/self/statm").unwrap();
    let pages: f64 = pages.split(' ').nth(1).unwrap().parse().unwrap();
    pages * 4096.0 / f64::from(1 << 20)
}

fn mib(module: &Mod) -> f64 {
    module.memory_bytes() as f64 / f64::from(1 << 20)
}

pub fn run() {
    for pooling in [false, true] {
        let program = Program::new(Setup {
            pooling,
            ..Setup::default()
        })
        .unwrap();
        instances(&program, pooling);
    }
    growth();
    limits();
}

fn instances(program: &Program, pooling: bool) {
    let start = || program.start(SEED, RELIEF, materials()).unwrap();
    println!("# 32 instances, pooling {pooling}");
    let before = resident();
    let used = |what: &str, one: &Mod| {
        let all = resident() - before;
        println!(
            "{what:<28}{:>8.1} MiB each{all:>8.1} MiB really used by all",
            mib(one)
        );
    };

    let mut modules: Vec<Mod> = (0..32).map(|_| start()).collect();
    used("started", &modules[0]);
    for (columns, name) in [(1, "after 1 chunk"), (100, "after 100 columns")] {
        for module in &mut modules {
            for pos in ground_chunks(columns) {
                module.chunk(0, pos);
            }
        }
        used(name, &modules[0]);
    }

    let started = Instant::now();
    modules.iter_mut().for_each(|module| *module = start());
    let each = started.elapsed() / 32;
    used("all replaced", &modules[0]);
    println!("replacing took {each:?} each");
    let pos = ground_chunks(1)[0];
    let started = Instant::now();
    modules[0].chunk(0, pos);
    println!("the first chunk after that took {:?}", started.elapsed());
    modules.clear();
    println!("all dropped: {:.1} MiB", resident() - before);
}

/// Goes through enough columns to fill the module's cache of height maps twice.
fn growth() {
    println!("# One instance, over many columns");
    let program = Program::new(Setup::default()).unwrap();
    let mut module = program.start(SEED, RELIEF, materials()).unwrap();
    // The same work, but the game keeps the height maps.
    let mut stateless = program.start(SEED, RELIEF, materials()).unwrap();
    let hills = native();
    let before = resident();
    for i in 0..=8192 {
        if i > 0 && (i & (i - 1)) == 0 && i >= 512 {
            println!(
                "{i:>6} columns: {:>6.1} MiB, stateless {:.1} MiB",
                mib(&module),
                mib(&stateless)
            );
        }
        let pos = ChunkPos::new(i % 97, 0, i / 97);
        module.voxel(0, pos.origin().x, 0, pos.origin().z);
        stateless.column(0, pos.x, pos.z);
        stateless.chunk_from_column(0, 0);
    }
    println!("really used: {:.1} MiB", resident() - before);

    let before = resident();
    for i in 0..8192 {
        hills.voxel(0, ChunkPos::new(i % 97, 0, i / 97).origin());
    }
    println!(
        "native, shared by all threads: {:.1} MiB",
        resident() - before
    );
}

fn limits() {
    println!("# Limits");
    let none = Setup::default();
    let start = |setup| {
        let program = Program::new(setup).unwrap();
        program.start(SEED, RELIEF, materials()).unwrap()
    };
    for (name, setup) in [
        ("fuel, 10 billion", Setup { fuel: true, ..none }),
        (
            "epochs, 1 s",
            Setup {
                epochs: true,
                ..none
            },
        ),
    ] {
        let mut module = start(setup);
        let started = Instant::now();
        let error = module.hang().unwrap_err();
        let trap = error.downcast_ref::<Trap>();
        println!(
            "{name}: a mod that hangs was stopped after {:?} ({trap:?})",
            started.elapsed()
        );
    }

    let mut module = start(Setup {
        memory_limit: Some(64 << 20),
        ..none
    });
    let blocks = module.hog().unwrap();
    println!(
        "limit of 64 MiB: a greedy mod got {blocks} MiB, its memory is {:.1} MiB",
        mib(&module)
    );
}
