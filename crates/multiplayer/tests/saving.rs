//! Worlds outlive the server, however it stops.

mod common;

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{
    client::{EditRequest, WorldSettings},
    link::local_link,
    movement::PredictedPlayer,
    protocol::{PlayerPose, VOXEL_SIZE},
    save::{files, worlds::Worlds},
    server,
};
use nice_voxels_world::{ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, material};

#[test]
fn players_rejoin_a_restarted_server() {
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let (terrain, mut random) = (terrain(), Random(1));
    let mut before: Option<std::sync::Arc<EditedWorld>> = None;
    for _ in 0..3 {
        let mut server = server::build(&config, []).unwrap();
        if let Some(before) = &before {
            assert!(same_worlds(before, &server_world(&server)));
        }
        let to = address(&server);
        let (mut a, mut b) = (join(&to), join(&to));
        run_until("joining", &mut [&mut server, &mut a, &mut b], |apps| {
            apps[1..].iter().all(|c| is_playing(c))
        });
        let world = server_world(&server);
        assert!(same_worlds(&world, &client_world(&a)));
        for _ in 0..200 {
            edit(&mut a, random.command(&terrain, 200));
            edit(&mut b, random.command(&terrain, 200));
            [&mut server, &mut a, &mut b]
                .into_iter()
                .for_each(App::update);
        }
        run_until("matching", &mut [&mut server, &mut a, &mut b], |apps| {
            apps[1..]
                .iter()
                .all(|c| same_worlds(&world, &client_world(c)))
        });
        server::shut_down(server).unwrap();
        before = Some(world);
    }
    assert!(before.unwrap().edited_full_detail().len() > 20);
}

/// The player in the server's own process returns to where they were. Guests don't, and don't
/// change it.
#[test]
fn only_the_owner_returns_to_their_place() {
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let start = |app: &App| app.world().resource::<WorldSettings>().start;
    let eye = Vec3::new(12.0, 50.0, -7.0);
    for returning in [false, true] {
        let (end, server_end) = local_link();
        let mut server = server::build(&config, [server_end]).unwrap();
        let (mut owner, mut guest) = (join_local(end), join(&address(&server)));
        let apps = &mut [&mut server, &mut owner, &mut guest];
        run_until("joining", apps, |apps| {
            apps[1..].iter().all(|c| is_playing(c))
        });
        assert!(!is_near(start(&guest).eye(), eye));
        assert_eq!(is_near(start(&owner).eye(), eye), returning);
        look_from(&mut owner, eye);
        look_from(&mut guest, eye * 2.0);
        let apps = &mut [&mut server, &mut owner, &mut guest];
        run_until("moving", apps, |apps| {
            let world = apps[0].world_mut();
            let mut poses = world.query::<&PlayerPose>();
            poses
                .iter(world)
                .all(|pose| is_near(pose.eye(), eye) || is_near(pose.eye(), eye * 2.0))
        });
        server::shut_down(server).unwrap();
    }
}

#[test]
fn a_world_that_cant_be_loaded_is_left_alone() {
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let folder = config.saved_world.clone().unwrap();
    let running = server::build(&config, []).unwrap();
    let error = server::build(&config, []).err().unwrap();
    assert!(error.contains("open in another"), "{error}");
    server::shut_down(running).unwrap();

    let path = folder.join("world.save");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[30] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let error = server::build(&config, []).err().unwrap();
    assert!(error.contains("damaged"), "{error}");
    assert!(error.contains(&*folder.to_string_lossy()), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

/// As when the disk is full: the player is told, and nothing is lost if there's room again.
#[test]
fn failing_to_save_is_reported_and_tried_again() {
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let folder = config.saved_world.clone().unwrap();
    // Takes the name of a file the server needs.
    let obstacle = folder.join("world.journal.tmp");
    std::fs::create_dir(&obstacle).unwrap();
    let (end, server_end) = local_link();
    let thread = start_thread(config.clone(), server_end);
    let mut app = join_local(end);
    run_until("joining", &mut [&mut app], |apps| is_playing(apps[0]));
    assert_eq!(thread.save_problem(), None);
    edit(&mut app, place(0));
    run_until("failing", &mut [&mut app], |_| {
        thread.save_problem().is_some()
    });
    std::fs::remove_dir(&obstacle).unwrap();
    run_until("trying again", &mut [&mut app], |_| {
        thread.save_problem().is_none()
    });
    drop(app);
    thread.stop().unwrap();
    assert_eq!(placed(&load(&folder)), 1);

    // If it never works, stopping says so.
    std::fs::remove_file(folder.join("world.journal")).unwrap();
    std::fs::create_dir(&obstacle).unwrap();
    let mut server = server::build(&config, []).unwrap();
    prepare(&mut server, 1, 5, 10);
    assert!(server::shut_down(server).is_err());
}

/// Edits that a player can make one after another without moving: a pillar in the air.
fn place(i: i32) -> EditCommand {
    EditCommand {
        shape: EditShape::Voxel(pillar() + IVec3::new(i % 8, i / 64, i / 8 % 8)),
        op: EditOp::Place(material::WOOD),
    }
}

fn pillar() -> IVec3 {
    IVec3::new(4, terrain().height(4, 4) + 12, 4)
}

/// How many of the edits by [`place`] a world has. None may be missing before the last.
#[track_caller]
fn placed(world: &EditedWorld) -> i32 {
    let has = |i: i32| match place(i).shape {
        EditShape::Voxel(at) => world.voxel(0, at) == material::WOOD,
        EditShape::Block(_) => unreachable!(),
    };
    let count = (0..).take_while(|i| has(*i)).count() as i32;
    assert!((count..count + 100).all(|i| !has(i)), "edits are missing");
    count
}

#[track_caller]
fn load(folder: &Path) -> EditedWorld {
    files::open(folder).unwrap().1.world
}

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
    let (mut app, mut witness) = (join(to), join(to));
    let eye = pillar().as_vec3() * VOXEL_SIZE + Vec3::Y;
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
            && world.voxel(0, at) == material::WOOD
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
    let folder = Worlds::new(temp.path())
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
    let folder = Worlds::new(temp.path())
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
        assert!(program.process.wait().unwrap().success());
        assert!(placed(&load(&folder)) >= before + confirmed.len() as i32);
    }
}

/// Worlds from before players could walk hold the place of a camera that went through everything.
#[test]
fn owners_saved_inside_the_ground_or_in_the_air_can_walk() {
    for height in [-40.0, -1.0, 60.0] {
        let temp = tempfile::tempdir().unwrap();
        let config = saved_config(temp.path());
        let ground = terrain().height(20, 20) as f32 * VOXEL_SIZE;
        let eye = Vec3::new(5.0, ground + height, 5.0);
        for returning in [false, true] {
            let (end, server_end) = local_link();
            let mut server = server::build(&config, [server_end]).unwrap();
            let mut app = join_local(end);
            run_until("joining", &mut [&mut server, &mut app], |apps| {
                is_playing(apps[1])
            });
            if !returning {
                look_from(&mut app, eye);
                run_until("flying", &mut [&mut server, &mut app], |apps| {
                    let world = apps[0].world_mut();
                    let mut poses = world.query::<&PlayerPose>();
                    is_near(poses.single(world).unwrap().eye(), eye)
                });
            } else {
                run_until("landing", &mut [&mut server, &mut app], |apps| {
                    let player = apps[1].world().resource::<PredictedPlayer>();
                    let world = client_world(apps[1]);
                    player.state().grounded && player.state().body().is_free(&*world)
                });
                let player = app.world().resource::<PredictedPlayer>();
                assert!((player.state().feet.y - f64::from(ground)).abs() < 6.0);
                assert_eq!(player.corrections(), 0);
            }
            server::shut_down(server).unwrap();
        }
    }
}
