//! Measures what players who walk cost, on the client and on the server. Run with:
//!
//! ```sh
//! cargo run --release -p nice-voxels-multiplayer --example measure_movement
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::{Duration, Instant};

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{
    client::PlayerControl,
    link::{LocalEnd, local_link},
    movement::PredictedPlayer,
    server,
};
use nice_voxels_world::{
    EditedWorld, Terrain,
    player::{PlayerInput, PlayerState, WalkInput, spawn_point, step},
};

fn main() {
    steps();
    spawning();
    servers();
}

/// Sprints and jumps, turning a little all the time so the path is a circle or, with `turn` 0, a
/// line.
fn input(tick: usize, turn: f32) -> PlayerInput {
    PlayerInput::Walk(WalkInput {
        direction: Vec2::from_angle(tick as f32 * turn),
        sprint: true,
        jump: tick % 90 < 5,
        crouch: false,
    })
}

fn report(what: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize];
    println!(
        "  {what}: median {:.2} µs, 99% {:.2} µs, worst {:.1} µs",
        at(0.5),
        at(0.99),
        at(1.0)
    );
}

fn steps() {
    println!("One tick of one player, sprinting and jumping:");
    let edited = || {
        let world = EditedWorld::new(terrain());
        let mut random = Random(1);
        for _ in 0..20_000 {
            world.apply(&random.command(&terrain(), 400));
        }
        world
    };
    for (name, world, turn) in [
        ("generated ground", EditedWorld::new(terrain()), 0.005),
        ("edited ground", edited(), 0.005),
        (
            "ground nobody was on before",
            EditedWorld::new(terrain()),
            0.0,
        ),
    ] {
        let mut state = PlayerState::at(spawn_point(&world));
        let times = (0..60_000)
            .map(|tick| {
                let started = Instant::now();
                state = step(state, &input(tick, turn), &world);
                started.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        report(name, times);
    }
    // The worst input: a player buried again in every tick.
    let world = EditedWorld::new(Terrain::new(SEED, 2000.0));
    let state = PlayerState::at(spawn_point(&world) - bevy::math::DVec3::Y * 1000.0);
    let times = (0..500)
        .map(|_| {
            let started = Instant::now();
            std::hint::black_box(step(state, &PlayerInput::default(), &world));
            started.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    report("coming out of the ground from 1 km down", times);
}

fn spawning() {
    println!("Choosing where a player starts:");
    let world = EditedWorld::new(terrain());
    let times = (0..200)
        .map(|_| {
            let started = Instant::now();
            std::hint::black_box(spawn_point(&world));
            started.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    report("untouched ground", times);
}

/// Passes everything on, and counts the bytes.
struct Counter {
    ends: [LocalEnd; 2],
    bytes: [usize; 2],
}

impl Counter {
    fn new() -> (Self, LocalEnd, LocalEnd) {
        let (client, near) = local_link();
        let (far, server) = local_link();
        let counter = Self {
            ends: [near, far],
            bytes: [0; 2],
        };
        (counter, client, server)
    }

    fn step(&mut self) {
        for from in 0..2 {
            while let Ok(Some((channel, message))) = self.ends[from].receive() {
                self.bytes[from] += message.len();
                let _ = self.ends[1 - from].send(channel, message);
            }
        }
    }
}

fn servers() {
    println!("Updates of the server, 60 times a second, and of one client:");
    const FRAMES: usize = 600;
    for (players, moving) in [(1, false), (1, true), (16, false), (16, true)] {
        let (mut counters, mut clients, mut ends) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..players {
            let (counter, client, end) = Counter::new();
            counters.push(counter);
            clients.push(join_local(client));
            ends.push(end);
        }
        let mut server = server::build(&closed_config(), ends).unwrap();
        while !clients.iter().all(is_playing) {
            clients.iter_mut().for_each(App::update);
            counters.iter_mut().for_each(Counter::step);
            server.update();
        }
        let frame = Duration::from_micros(16_667);
        fixed_time(&mut server, frame);
        clients.iter_mut().for_each(|app| fixed_time(app, frame));
        counters.iter_mut().for_each(|c| c.bytes = [0; 2]);
        let (mut server_times, mut client_times) = (Vec::new(), Vec::new());
        for tick in 0..FRAMES {
            for (i, app) in clients.iter_mut().enumerate() {
                if moving {
                    app.world_mut().resource_mut::<PlayerControl>().input =
                        input(tick + i * 200, 0.005);
                }
                let started = Instant::now();
                app.update();
                if i == 0 {
                    client_times.push(started.elapsed().as_secs_f64() * 1e6);
                }
            }
            counters.iter_mut().for_each(Counter::step);
            let started = Instant::now();
            server.update();
            server_times.push(started.elapsed().as_secs_f64() * 1e6);
        }
        let corrections: u32 = clients
            .iter()
            .map(|app| app.world().resource::<PredictedPlayer>().corrections())
            .sum();
        assert_eq!(corrections, 0);
        let how = if moving { "moving" } else { "standing" };
        report(&format!("server, {players} players {how}"), server_times);
        report(&format!("client, {players} players {how}"), client_times);
        let rate = |bytes: usize| bytes as f64 / (FRAMES as f64 / 60.0) / 1000.0;
        println!(
            "    each client sends {:.1} kB/s and receives {:.1} kB/s, before QUIC",
            rate(counters[0].bytes[0]),
            rate(counters[0].bytes[1]),
        );
    }
}
