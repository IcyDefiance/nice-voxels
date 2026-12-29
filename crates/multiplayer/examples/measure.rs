//! Measures joining a world with many edits, and how long an edit takes to reach another player.
//! Everything runs on this computer, over the real network code. Run with:
//!
//! ```sh
//! cargo run --release -p nice-voxels-multiplayer --example measure
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::{Duration, Instant};

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{link::local_link, server};
use nice_voxels_world::{
    AIR, ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, VOXEL_SIZE_F32,
};

fn main() {
    println!("Joining (random single voxels and 1 m blocks, near the ground):");
    for (edits, spread) in [
        (1_000, 400),
        (10_000, 1_250),
        (100_000, 4_000),
        (100_000, 400),
    ] {
        measure_joining(edits, spread);
    }
    measure_delay();
}

/// Joins a world with this many edits, within a square that's `spread` voxels wide.
fn measure_joining(edits: usize, spread: i32) {
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let mut server = server::build(&config, []).unwrap();
    prepare(&mut server, 1, edits, spread);
    let world = server_world(&server);
    server::shut_down(server).unwrap();

    let diffs: Vec<_> = world
        .edited_full_detail()
        .iter()
        .map(|(pos, chunk)| (*pos, world.diff(*pos, chunk)))
        .collect();
    let chunks = diffs.len();
    let size = postcard::to_stdvec(&diffs).unwrap().len();

    let started = Instant::now();
    let rebuilt = EditedWorld::from_diffs(terrain(), diffs).unwrap();
    let rebuilding = started.elapsed();
    assert!(same_worlds(&world, &rebuilt));

    // On its own thread, as in the game.
    let server = start_thread(config, local_link().1);
    let to = server.address().unwrap().to_string();
    let mut times = [(); 5].map(|_| {
        let started = Instant::now();
        run_until("joining", &mut [&mut join(&to)], |apps| is_playing(apps[0]));
        started.elapsed()
    });
    times.sort();

    println!(
        "  {edits} edits over {:.0} m: {chunks} chunks, {:.0} KiB; joined after {:.0} ms \
         (worst of 5: {:.0} ms), of which {:.0} ms rebuilding",
        spread as f32 * VOXEL_SIZE_F32,
        size as f64 / 1024.0,
        ms(times[2]),
        ms(times[4]),
        ms(rebuilding),
    );
}

/// One player edits, and another waits for it.
fn measure_delay() {
    let server = start_thread(config(), local_link().1);
    let to = server.address().unwrap().to_string();
    let (mut a, mut b) = (join(&to), join(&to));
    run_until("joining", &mut [&mut a, &mut b], |apps| {
        apps.iter().all(|c| is_playing(c))
    });

    let at = ivec3(0, terrain().height(0, 0) + 10, 0);
    let mut random = Random(3);
    let mut times = Vec::new();
    for i in 0..300 {
        // Not in step with the server.
        for _ in 0..random.next(30) {
            update_all(&mut [&mut a, &mut b]);
            std::thread::sleep(Duration::from_millis(1));
        }

        let (op, voxel) = if i % 2 == 0 {
            (EditOp::Place(WOOD), WOOD)
        } else {
            (EditOp::Remove, AIR)
        };
        let shape = EditShape::Voxel(at);
        let started = Instant::now();
        edit(&mut a, EditCommand { shape, op });
        while client_world(&b).voxel(0, at) != voxel {
            update_all(&mut [&mut a, &mut b]);
            std::thread::sleep(Duration::from_micros(200));
        }
        times.push(started.elapsed());
    }
    times.sort();

    println!(
        "An edit reaches another player's world after {:.1} ms (median of {}), 99% within {:.1} ms.",
        ms(times[times.len() / 2]),
        times.len(),
        ms(times[times.len() * 99 / 100]),
    );
}
