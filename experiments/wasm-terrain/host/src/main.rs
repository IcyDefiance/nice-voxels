//! Compares the game's hills with the same hills as a wasm module. Build the modules first, with
//! `build.sh`. Then, in release mode, run one of:
//!
//! - `check`: whether the voxels are the same.
//! - `time`: how long single calls take, on one thread.
//! - `memory`: what instances take, and whether limits work.
//! - `load`: loading the first view and flying, as the game does it, and chunks on all threads.

mod check;
mod component;
mod load;
mod memory;
mod module;
mod source;
mod time;

use nice_voxels_base::terrain::Hills;
use nice_voxels_world::{CHUNK_SIZE, ChunkPos, Voxel};

use source::Reusing;

const SEED: u64 = 1;
/// The height range of the terrain in metres, as in the game's benchmarks.
const RELIEF: f32 = 30.0;

fn materials() -> [Voxel; 4] {
    [1, 2, 3, 4].map(Voxel::from_number)
}

fn native() -> Hills {
    Hills::new(SEED, RELIEF, materials())
}

fn reusing() -> Reusing {
    Reusing(hills::Hills::new(SEED, RELIEF, materials()))
}

/// `count` chunks at the ground, each in a column of its own.
fn ground_chunks(count: i32) -> Vec<ChunkPos> {
    let hills = native();
    let size = CHUNK_SIZE as i32;
    let at = |i: i32| {
        let (x, z) = (i % 20, i / 20);
        let middle = |chunk: i32| chunk * size + size / 2;
        let y = hills.height(middle(x), middle(z)).div_euclid(size);
        ChunkPos::new(x, y, z)
    };
    (0..count).map(at).collect()
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("check") => check::run(),
        Some("time") => time::run(),
        Some("memory") => memory::run(),
        Some("load") => load::run(),
        _ => eprintln!("expected `check`, `time`, `memory` or `load`"),
    }
}
