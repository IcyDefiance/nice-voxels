//! However the server program is stopped, its world survives.

#[path = "../../multiplayer/tests/common/mod.rs"]
mod common;

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{client::EditRequest, save::worlds::Worlds};
use nice_voxels_world::{ChunkSource, EditShape, VOXEL_SIZE_F32};

/// The real server program, on a free port.
struct Program {
    process: Child,
    address: String,
}

impl Program {
    fn start(worlds: &Path) -> Self {
        Self::start_with(
            Command::new(env!("CARGO_BIN_EXE_nice-voxels-server")),
            worlds,
        )
    }

    fn start_with(mut command: Command, worlds: &Path) -> Self {
        let mut process = command
            .args(["--bind", "127.0.0.1", "--port", "0", "--world", "Test"])
            .arg("--worlds")
            .arg(worlds)
            .env("RUST_LOG", "info")
            .env("NO_COLOR", "1")
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(process.stderr.take().unwrap()).lines();
        let address = lines.find_map(|line| {
            let line = line.unwrap();
            Some(line.split_once("Listening on ")?.1.trim().to_string())
        });
        // Keep reading, or the program would stop at a full pipe.
        std::thread::spawn(move || lines.for_each(drop));
        Self {
            process,
            address: address.expect("the server says where it listens"),
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Edits from `next` on for `time`, as fast as a server allows. Returns when each edit was
/// confirmed by the server.
fn build_for(time: Duration, to: &str, next: i32) -> Vec<Instant> {
    // The same game as the program, or it would refuse them.
    let [mut app, mut witness] = [(); 2].map(|_| join_with(to, nice_voxels_mods::plugin));
    let eye = pillar().as_vec3() * VOXEL_SIZE_F32 + Vec3::Y;
    look_from(&mut app, eye);
    run_until("joining", &mut [&mut app, &mut witness], |apps| {
        apps.iter().all(|c| is_playing(c))
    });
    let started = Instant::now();
    let (mut sent, mut confirmed) = (0, Vec::new());
    while started.elapsed() < time {
        // 16 a second, below the limit of 20.
        if started.elapsed().as_millis() as i32 / 62 > sent {
            app.world_mut()
                .write_message(EditRequest(place(next + sent)));
            sent += 1;
        }
        app.update();
        witness.update();
        // The other player sees only what the server accepted.
        let world = client_world(&witness);
        while let EditShape::Voxel(at) = place(next + confirmed.len() as i32).shape
            && world.voxel(0, at) == WOOD
        {
            confirmed.push(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    confirmed
}

/// Kills the server program at different moments. Only about the last second may be lost.
#[test]
fn a_killed_server_loses_about_a_second() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path(), registry())
        .create("Test", SEED, RELIEF)
        .unwrap();
    let mut saved = 0;
    for round in 0..6 {
        let mut program = Program::start(temp.path());
        let time = Duration::from_millis(1700 + 170 * round);
        let confirmed = build_for(time, &program.address, saved);
        program.process.kill().unwrap();
        let killed = Instant::now();
        program.process.wait().unwrap();
        let now = placed(&load(&folder));
        // Gathering edits takes a second; the rest is for a busy computer's disk.
        let safe = confirmed
            .iter()
            .filter(|at| killed - **at > Duration::from_millis(1500));
        let safe = saved + safe.count() as i32;
        assert!(now >= safe, "round {round}: {now} saved, {safe} expected");
        assert!(confirmed.len() > 10, "too few edits to test this");
        saved = now;
    }
    assert!(saved > 30);
}

/// What `systemctl stop` and `docker stop` do. Also for a server started with `nohup` in a script,
/// which ignores Ctrl+C and closed terminals.
#[cfg(unix)]
#[test]
fn a_terminated_server_saves_everything() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path(), registry())
        .create("Test", SEED, RELIEF)
        .unwrap();
    for ignored in ["", "trap '' INT HUP;"] {
        let before = placed(&load(&folder));
        let mut shell = Command::new("sh");
        shell
            .args(["-c", &format!("{ignored} exec \"$0\" \"$@\"")])
            .arg(env!("CARGO_BIN_EXE_nice-voxels-server"));
        let mut program = Program::start_with(shell, temp.path());
        let id = program.process.id().to_string();
        let send = |signal: &str| {
            let sent = Command::new("kill").args([signal, &id]).status();
            assert!(sent.unwrap().success());
        };
        if !ignored.is_empty() {
            send("-HUP");
        }
        let confirmed = build_for(Duration::from_millis(800), &program.address, before);
        assert!(confirmed.len() > 5);
        send("-TERM");
        // Logging out sends both. The second mustn't cut off the saving.
        send("-HUP");
        let status = program.process.wait().unwrap();
        assert!(status.success(), "{status}");
        assert!(placed(&load(&folder)) >= before + confirmed.len() as i32);
    }
}
