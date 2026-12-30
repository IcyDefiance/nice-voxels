//! However the server program is stopped, its world survives.

#[path = "../../multiplayer/tests/common/mod.rs"]
mod common;

#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{client::EditRequest, save::worlds::Worlds};
use nice_voxels_world::{ChunkSource, EditShape, VOXEL_SIZE_F32};
#[cfg(unix)]
use nix::sys::signal::{SigHandler, Signal, signal};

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

    #[cfg(unix)]
    fn send(&self, signal: &str) {
        let id = self.process.id().to_string();
        let sent = Command::new("kill").args([signal, &id]).status();
        assert!(sent.unwrap().success());
    }

    /// Waits for the program to stop by itself.
    #[cfg(unix)]
    fn wait(&mut self) -> ExitStatus {
        let started = Instant::now();
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status;
            }
            assert!(started.elapsed() < TIME_LIMIT, "the server doesn't stop");
            std::thread::sleep(Duration::from_millis(5));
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

/// Sets whether a program starts with Ctrl+C and closed terminals ignored. Otherwise it would depend
/// on how the tests were started.
#[cfg(unix)]
fn ignore_signals(command: &mut Command, ignore: bool) {
    let handler = if ignore {
        SigHandler::SigIgn
    } else {
        SigHandler::SigDfl
    };
    let set = move || {
        for kind in [Signal::SIGINT, Signal::SIGHUP] {
            // SAFETY: neither of these handlers runs any code.
            unsafe { signal(kind, handler) }?;
        }
        Ok(())
    };
    // SAFETY: `set` only makes system calls, which is allowed between fork and exec.
    unsafe { command.pre_exec(set) };
}

/// However the system asks it to stop. With `nohup`, as in a script, the program ignores Ctrl+C and
/// closed terminals.
#[cfg(unix)]
#[test]
fn a_stopped_server_saves_everything() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path(), registry())
        .create("Test", SEED, RELIEF)
        .unwrap();
    for (nohup, signals) in [
        // Ctrl+C.
        (false, &["-INT"][..]),
        // A closed terminal.
        (false, &["-HUP"]),
        // `systemctl stop` and `docker stop`.
        (false, &["-TERM"]),
        // Logging out sends both. The second mustn't cut off the saving.
        (false, &["-TERM", "-HUP"]),
        (true, &["-TERM"]),
    ] {
        let case = format!("{signals:?}, nohup: {nohup}");
        let before = placed(&load(&folder));
        let mut command = Command::new(env!("CARGO_BIN_EXE_nice-voxels-server"));
        ignore_signals(&mut command, nohup);
        let mut program = Program::start_with(command, temp.path());
        if nohup {
            program.send("-INT");
            program.send("-HUP");
        }

        let confirmed = build_for(Duration::from_millis(800), &program.address, before);
        assert!(confirmed.len() > 5, "{case}: too few edits to test this");
        for signal in signals {
            program.send(signal);
        }
        let status = program.wait();
        assert!(status.success(), "{case}: {status}");
        let saved = placed(&load(&folder));
        assert!(saved >= before + confirmed.len() as i32, "{case}: {saved}");
    }
}
