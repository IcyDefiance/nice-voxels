//! Worlds outlive the server. The server program has more tests of this in its own crate.

mod common;

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{
    client::WorldSettings,
    link::local_link,
    movement::PredictedPlayer,
    protocol::{PlayerPose, VOXEL_SIZE},
    server,
};
use nice_voxels_world::EditedWorld;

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
