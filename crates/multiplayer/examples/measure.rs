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
use nice_voxels_multiplayer::{
    client::WorldChanged,
    server::{self, ServerConfig, ServerWorld},
};
use nice_voxels_world::{ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, VOXEL_SIZE_F32};

fn main() {
    joins();
    delay();
}

fn joins() {
    println!("Joining (random single voxels and 1 m blocks, near the ground):");
    // Edits, and the width in voxels of the square they're spread over.
    for (edits, spread) in [
        (1_000, 400),
        (10_000, 1_250),
        (100_000, 4_000),
        (100_000, 400),
    ] {
        let mut server = server::build(&config(), []).unwrap();
        prepare(&mut server, 1, edits, spread);
        let world = server_world(&server);
        let chunks = world.edited_full_detail();
        let diffs: Vec<_> = chunks
            .iter()
            .map(|(node, chunk)| (node.pos, world.diff(node.pos, chunk)))
            .collect();
        let size = postcard::to_stdvec(&diffs).unwrap().len();
        let started = Instant::now();
        let rebuilt = EditedWorld::from_diffs(
            terrain(),
            diffs,
            server
                .world()
                .resource::<ServerWorld>()
                .registry
                .materials(),
        )
        .unwrap();
        let rebuild = started.elapsed();
        assert!(same_worlds(&world, &rebuilt));

        // The server updates 60 times a second, as it does in the game, on its own thread.
        let mut times: Vec<Duration> = (0..5)
            .map(|_| {
                let started = Instant::now();
                let mut client = join(&address(&server));
                let mut next = Instant::now();
                while !is_playing(&client) {
                    if Instant::now() >= next {
                        next += Duration::from_secs(1) / 60;
                        server.update();
                    }
                    client.update();
                    std::thread::sleep(Duration::from_millis(1));
                }
                started.elapsed()
            })
            .collect();
        times.sort();
        println!(
            "  {edits} edits over {:.0} m: {} chunks, {:.0} KiB; joined after {:.0} ms \
             (worst of 5: {:.0} ms), of which {:.0} ms rebuilding",
            spread as f32 * VOXEL_SIZE_F32,
            chunks.len(),
            size as f64 / 1024.0,
            times[2].as_secs_f64() * 1e3,
            times[4].as_secs_f64() * 1e3,
            rebuild.as_secs_f64() * 1e3,
        );
    }
}

/// One player edits, and another waits for it. Both update every millisecond, and the server runs
/// on its own thread as in the game.
fn delay() {
    let (end, server_end) = nice_voxels_multiplayer::link::local_link();
    let config = ServerConfig { ..config() };
    let server = start_thread(config, server_end);
    let to = server.address().unwrap().to_string();
    let mut host = join_local(end);
    let (mut a, mut b) = (join(&to), join(&to));
    run_until("joining", &mut [&mut host, &mut a, &mut b], |apps| {
        apps.iter().all(|c| is_playing(c))
    });
    let at = IVec3::new(0, terrain().height(0, 0) + 10, 0);
    let mut random = Random(3);
    let mut times: Vec<f64> = (0..300)
        .map(|i| {
            let (op, voxel) = match i % 2 {
                0 => (EditOp::Place(WOOD), WOOD),
                _ => (EditOp::Remove, nice_voxels_world::AIR),
            };
            let shape = EditShape::Voxel(at);
            // Not in step with the server.
            for _ in 0..random.next(30) {
                [&mut a, &mut b].into_iter().for_each(App::update);
                std::thread::sleep(Duration::from_millis(1));
            }
            b.world_mut()
                .resource_mut::<Messages<WorldChanged>>()
                .clear();
            let started = Instant::now();
            edit(&mut a, EditCommand { shape, op });
            while client_world(&b).voxel(0, at) != voxel {
                [&mut a, &mut b].into_iter().for_each(App::update);
                std::thread::sleep(Duration::from_micros(200));
            }
            started.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!(
        "An edit reaches another player's world after {:.1} ms (median of {}), 99% within {:.1} ms.",
        times[times.len() / 2],
        times.len(),
        times[times.len() * 99 / 100],
    );
}
