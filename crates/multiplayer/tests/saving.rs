//! Worlds outlive the server. The server program has more tests of this in its own crate.

mod common;

use bevy::prelude::*;
use common::*;
use nice_voxels_modding::{
    Generator, Material, ModdingPlugin, RegisterExt, Registered, registered_by,
};
use nice_voxels_multiplayer::{
    client::{self, ConnectTo, WorldSettings},
    link::local_link,
    movement::PredictedPlayer,
    protocol::PlayerPose,
    save::worlds::Worlds,
    server::{self, ServerConfig, ServerThread, ServerWorld},
};
use nice_voxels_world::{
    AIR, Chunk, ChunkPos, ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, VOXEL_SIZE_F32,
    Voxel, VoxelPos,
};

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
    let eye = vec3(12.0, 50.0, -7.0);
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

/// A mod is removed between two sessions, and its material becomes the one for what's missing.
#[test]
fn players_can_remove_missing_materials() {
    fn with_ore(app: &mut App) {
        app.register_material(Material::new("my_mod:ore", "Ore", [1, 2, 3]));
        mods(app);
    }
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let at = ivec3(0, 200, 0);
    let command = |op| EditCommand {
        shape: EditShape::Voxel(at),
        op,
    };
    for (mods, before, after) in [
        (with_ore as fn(&mut App), None, Some("Ore")),
        (mods, Some("Missing"), None),
    ] {
        let config = ServerConfig {
            mods,
            ..config.clone()
        };
        let (end, server_end) = local_link();
        let mut server = server::build(&config, [server_end]).unwrap();
        let mut app = client_app_with(mods);
        client::connect(app.world_mut(), ConnectTo::Local(end));
        run_until("joining", &mut [&mut server, &mut app], |apps| {
            is_playing(apps[1])
        });
        let registry = app.world().resource::<Registered>().0.clone();
        let name = |world: &EditedWorld| {
            let material = registry.materials().get(world.voxel(0, at));
            material.map(|material| &*material.name)
        };
        assert_eq!(name(&client_world(&app)), before);

        look_from(&mut app, at.as_vec3() * VOXEL_SIZE_F32 + Vec3::Y);
        run_until("moving", &mut [&mut server, &mut app], |apps| {
            let world = apps[0].world_mut();
            let mut poses = world.query::<&PlayerPose>();
            poses.iter(world).all(|p| p.eye().y > 49.0)
        });
        let ore = registry.materials().number("my_mod:ore");
        edit(&mut app, command(ore.map_or(EditOp::Remove, EditOp::Place)));
        run_until("editing", &mut [&mut server, &mut app], |apps| {
            name(&server_world(apps[0])) == after && name(&client_world(apps[1])) == after
        });
        server::shut_down(server).unwrap();
    }
}

/// Terrain of a mod's own.
struct Slab(Voxel);

impl ChunkSource for Slab {
    fn chunk(&self, _: u32, pos: ChunkPos) -> Chunk {
        Chunk::Uniform(if pos.y < 0 { self.0 } else { AIR })
    }

    fn voxel(&self, _: u32, p: VoxelPos) -> Voxel {
        if p.y < 0 { self.0 } else { AIR }
    }

    fn surface_range(&self) -> std::ops::Range<i32> {
        0..1
    }
}

/// New worlds use another generator by now, but this one keeps its own.
#[test]
fn a_world_keeps_its_generator() {
    fn with_slab(app: &mut App) {
        app.register_generator(Generator::new(
            "my_mod:slab",
            ["base:brick"],
            |_, _, [v]| Slab(v),
        ));
        app.add_plugins((
            nice_voxels_base::blocks::plugin,
            nice_voxels_base::terrain::plugin,
        ));
    }
    fn before(app: &mut App) {
        with_slab(app);
        app.add_plugins(ModdingPlugin {
            game: GAME,
            default_generator: "my_mod:slab",
        });
    }
    fn after(app: &mut App) {
        with_slab(app);
        app.add_plugins(ModdingPlugin {
            game: GAME,
            default_generator: "base:hills",
        });
    }
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path(), registered_by(before))
        .create("Test", SEED, RELIEF)
        .unwrap();
    let config = ServerConfig {
        saved_world: Some(folder),
        ..ServerConfig::new(after)
    };
    let (end, server_end) = local_link();
    let mut server = server::build(&config, [server_end]).unwrap();
    let mut app = client_app_with(after);
    client::connect(app.world_mut(), ConnectTo::Local(end));
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });
    let registry = app.world().resource::<Registered>().0.clone();
    for world in [server_world(&server), client_world(&app)] {
        let ground = world.voxel(0, ivec3(5, -1, 5));
        assert_eq!(registry.materials().get(ground).unwrap().id, "base:brick");
        assert_eq!(world.voxel(0, ivec3(5, 0, 5)), AIR);
    }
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

/// Worlds from before players could walk hold the place of a camera that went through everything.
#[test]
fn owners_saved_inside_the_ground_or_in_the_air_can_walk() {
    for height in [-40.0, -1.0, 60.0] {
        let temp = tempfile::tempdir().unwrap();
        let config = saved_config(temp.path());
        let ground = terrain().height(20, 20) as f32 * VOXEL_SIZE_F32;
        let eye = vec3(5.0, ground + height, 5.0);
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

/// After a mistake such as a port that's taken, the player can try again right away.
#[test]
fn a_server_that_cant_listen_lets_go_of_its_world() {
    let temp = tempfile::tempdir().unwrap();
    let taken = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut config = saved_config(temp.path());
    config.listen = Some(taken.local_addr().unwrap());
    assert!(server::build(&config, []).is_err());

    config.listen = Some("127.0.0.1:0".parse().unwrap());
    // Any number will do, even the largest.
    config.max_players = usize::MAX;
    server::shut_down(server::build(&config, []).unwrap()).unwrap();
}

/// Changes the world, and then crashes.
fn crash_after_an_edit(app: &mut App) {
    mods(app);
    app.add_systems(
        Update,
        |mut updates: Local<u32>, mut server: ResMut<ServerWorld>| {
            *updates += 1;
            if *updates == 3 {
                server.apply(&place(0)).unwrap();
                panic!("crashing on purpose");
            }
        },
    );
}

#[test]
fn a_crash_loses_no_edits() {
    let temp = tempfile::tempdir().unwrap();
    let config = saved_config(temp.path());
    let crashing = ServerConfig {
        mods: crash_after_an_edit,
        ..config.clone()
    };
    let (mut end, server_end) = local_link();
    let mut server = ServerThread::start(crashing, server_end).unwrap();
    // The connection ends when the server crashes.
    while end.receive().is_ok() {
        std::thread::yield_now();
    }
    assert_eq!(server.check_started(), Some(Ok(())));
    assert_eq!(
        server.stop(),
        Err("The server crashed. The world was saved.".into())
    );

    let server = server::build(&config, []).unwrap();
    assert_eq!(server_world(&server).edited_full_detail().len(), 1);
}

#[test]
fn a_crash_doesnt_hide_that_saving_failed() {
    let temp = tempfile::tempdir().unwrap();
    let config = ServerConfig {
        mods: crash_after_an_edit,
        ..saved_config(temp.path())
    };
    let folder = config.saved_world.clone().unwrap();
    // Takes the name of a file the server needs.
    std::fs::create_dir(folder.join("world.journal.tmp")).unwrap();
    let (mut end, server_end) = local_link();
    let mut server = ServerThread::start(config, server_end).unwrap();
    while end.receive().is_ok() {
        std::thread::yield_now();
    }
    assert_eq!(server.check_started(), Some(Ok(())));
    let error = server.stop().unwrap_err();
    assert!(error.contains("isn't being saved"), "{error}");
}
