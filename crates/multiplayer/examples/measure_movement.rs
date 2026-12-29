//! Measures what players who walk cost, on the client and on the server. Run with:
//!
//! ```sh
//! cargo run --release -p nice-voxels-multiplayer --example measure_movement
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use std::{hint::black_box, time::Duration};

use bevy::{math::DVec3, prelude::*};
use common::*;
use nice_voxels_multiplayer::{
    client::PlayerControl,
    link::{LocalEnd, local_link},
    movement::PredictedPlayer,
    server,
};
use nice_voxels_world::{
    EditedWorld,
    player::{PlayerInput, PlayerState, WalkInput, spawn_point, step},
};

/// 60 a second.
const FRAME: Duration = Duration::from_micros(16_667);

fn main() {
    println!("One tick of one player, sprinting and jumping:");
    measure_steps();
    println!("Choosing where a player starts:");
    measure_spawning();
    println!("Updates of the server, 60 times a second, and of one client:");
    for (players, moving) in [(1, false), (1, true), (16, false), (16, true)] {
        measure_updates(players, moving);
    }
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

fn report(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |share: f64| {
        let time = times[((times.len() - 1) as f64 * share) as usize];
        time.as_secs_f64() * 1e6
    };
    println!(
        "  {what}: median {:.2} µs, 99% {:.2} µs, worst {:.1} µs",
        at(0.5),
        at(0.99),
        at(1.0)
    );
}

fn measure_steps() {
    let ground = terrain();
    let edited = EditedWorld::new(terrain());
    let mut random = Random(1);
    for _ in 0..20_000 {
        edited.apply(&random.command(&ground, 400));
    }

    for (name, world, turn) in [
        ("generated ground", EditedWorld::new(terrain()), 0.005),
        ("edited ground", edited, 0.005),
        ("new ground all the time", EditedWorld::new(terrain()), 0.0),
    ] {
        let mut state = PlayerState::at(spawn_point(&world));
        let mut times = Vec::new();
        for tick in 0..60_000 {
            let (time, next) = timed(|| step(state, &input(tick, turn), &world));
            state = next;
            times.push(time);
        }
        report(name, times);
    }

    // The worst input: a player buried again in every tick.
    let world = EditedWorld::new(hills(2000.0));
    let state = PlayerState::at(spawn_point(&world) - DVec3::Y * 1000.0);
    let rise = || black_box(step(state, &PlayerInput::default(), &world));
    let times = (0..500).map(|_| timed(rise).0).collect();
    report("coming out of the ground from 1 km down", times);
}

fn measure_spawning() {
    let world = EditedWorld::new(terrain());
    let choose = || black_box(spawn_point(&world));
    let times = (0..200).map(|_| timed(choose).0).collect();
    report("untouched ground", times);
}

/// Passes everything on, and counts the bytes.
struct Counter {
    ends: [LocalEnd; 2],
    /// From the client, and from the server.
    bytes: [usize; 2],
}

impl Counter {
    /// The counter, the client's end and the server's end.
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

fn measure_updates(players: usize, moving: bool) {
    const FRAMES: u32 = 600;
    let (mut counters, mut clients, mut ends) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..players {
        let (counter, client, end) = Counter::new();
        counters.push(counter);
        clients.push(join_local(client));
        ends.push(end);
    }
    let mut server = server::build(&closed_config(), ends).unwrap();
    while !clients.iter().all(is_playing) {
        update_all(&mut clients.iter_mut().collect::<Vec<_>>());
        for counter in &mut counters {
            counter.step();
        }
        server.update();
    }

    for app in clients.iter_mut().chain([&mut server]) {
        fixed_time(app, FRAME);
    }
    for counter in &mut counters {
        counter.bytes = [0; 2];
    }

    let (mut server_times, mut client_times) = (Vec::new(), Vec::new());
    for tick in 0..FRAMES as usize {
        for (i, app) in clients.iter_mut().enumerate() {
            if moving {
                let mut control = app.world_mut().resource_mut::<PlayerControl>();
                control.input = input(tick + i * 200, 0.005);
            }
            let (time, ()) = timed(|| app.update());
            if i == 0 {
                client_times.push(time);
            }
        }
        for counter in &mut counters {
            counter.step();
        }
        server_times.push(timed(|| server.update()).0);
    }
    for app in &clients {
        let player = app.world().resource::<PredictedPlayer>();
        assert_eq!(player.corrections(), 0);
    }

    let how = if moving { "moving" } else { "standing" };
    report(&format!("server, {players} player(s) {how}"), server_times);
    report(&format!("client, {players} player(s) {how}"), client_times);
    let seconds = (FRAME * FRAMES).as_secs_f64();
    let [sent, received] = counters[0]
        .bytes
        .map(|bytes| bytes as f64 / seconds / 1000.0);
    println!("    one client sends {sent:.1} kB/s and receives {received:.1} kB/s, before QUIC");
}
