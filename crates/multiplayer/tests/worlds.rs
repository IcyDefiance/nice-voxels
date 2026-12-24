//! Every client ends up with the server's world.

mod common;

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{
    client::{self, ConnectTo, LocalPlayer},
    link::local_link,
    protocol::{Player, PlayerPose},
    server::{self, EditLimits, ServerConfig},
};
use nice_voxels_world::{ChunkSource, EditCommand, EditOp, EditShape, material};

/// Runs until every client has the same world as the server, the first app.
#[track_caller]
fn settle(apps: &mut [&mut App]) {
    run_until("the worlds never matched", apps, |apps| {
        let server = server_world(apps[0]);
        apps[1..]
            .iter()
            .all(|c| is_playing(c) && same_worlds(&server, &client_world(c)))
    });
    // They must also stay the same once everything has arrived.
    for _ in 0..50 {
        apps.iter_mut().for_each(|a| a.update());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let server = server_world(apps[0]);
    for client in &apps[1..] {
        assert!(same_worlds(&server, &client_world(client)));
    }
}

#[test]
fn clients_that_join_early_late_and_during_edits_get_the_same_world() {
    let mut server = server::build(&config(), []).unwrap();
    let to = address(&server);
    let (mut a, mut b) = (join(&to), join(&to));
    run_until("joining", &mut [&mut server, &mut a, &mut b], |apps| {
        apps[1..].iter().all(|c| is_playing(c))
    });

    let (terrain, mut random) = (terrain(), Random(1));
    // Both edit the same places at the same time.
    for _ in 0..150 {
        edit(&mut a, random.command(&terrain, 24));
        edit(&mut b, random.command(&terrain, 24));
        [&mut server, &mut a, &mut b]
            .into_iter()
            .for_each(App::update);
    }
    // Another joins while they carry on, over a wider area.
    let mut during = join(&to);
    let mut edits = 0;
    while !is_playing(&during) || edits < 150 {
        edit(&mut a, random.command(&terrain, 300));
        edit(&mut b, random.command(&terrain, 24));
        edits += 1;
        [&mut server, &mut a, &mut b, &mut during]
            .into_iter()
            .for_each(App::update);
        assert!(edits < 20_000, "never joined");
    }
    settle(&mut [&mut server, &mut a, &mut b, &mut during]);

    let mut late = join(&to);
    settle(&mut [&mut server, &mut a, &mut b, &mut during, &mut late]);
    assert!(server_world(&server).edited_full_detail().len() > 10);
}

/// The snapshot takes many updates to send, with edits to the same chunks going out in between.
#[test]
fn edits_during_a_long_join_arent_lost() {
    let mut server = server::build(&config(), []).unwrap();
    prepare(&mut server, 3, 20_000, 1500);
    assert!(server_world(&server).edited_full_detail().len() > 500);
    let to = address(&server);
    let mut a = join(&to);
    run_until("joining", &mut [&mut server, &mut a], |apps| {
        is_playing(apps[1])
    });
    let mut b = join(&to);
    let (terrain, mut random) = (terrain(), Random(5));
    let mut during = 0;
    run_until("joining", &mut [&mut server, &mut a, &mut b], |apps| {
        for _ in 0..5 {
            edit(apps[1], random.command(&terrain, 1500));
        }
        during += 1;
        is_playing(apps[2])
    });
    assert!(
        during > 5,
        "joined in {during} updates, too few to test this"
    );
    settle(&mut [&mut server, &mut a, &mut b]);
}

/// Edits overlap constantly and answers take up to eight updates each way, so predictions are often
/// wrong and have to be corrected.
#[test]
fn predictions_end_up_right_despite_delays() {
    for seed in 0..6 {
        // In some rounds the server also refuses edits once a burst is used up.
        let edit_limits = EditLimits {
            rate: 0.0,
            burst: if seed % 2 == 0 { f32::INFINITY } else { 60.0 },
            reach: false,
            keep_clear: false,
        };
        let config = ServerConfig {
            edit_limits,
            ..closed_config()
        };
        let (mut link_a, client_a, server_a) = SlowLink::new(seed);
        let (mut link_b, client_b, server_b) = SlowLink::new(seed + 100);
        let mut server = server::build(&config, [server_a, server_b]).unwrap();
        let (mut a, mut b) = (join_local(client_a), join_local(client_b));
        let (terrain, mut random) = (terrain(), Random(seed));
        let mut differed = 0;
        run_until("joining", &mut [&mut server, &mut a, &mut b], |apps| {
            link_a.step();
            link_b.step();
            apps[1..].iter().all(|c| is_playing(c))
        });
        for step in 0..400 {
            if step < 300 {
                edit(&mut a, random.command(&terrain, 6));
                edit(&mut b, random.command(&terrain, 6));
            }
            [&mut server, &mut a, &mut b]
                .into_iter()
                .for_each(App::update);
            link_a.step();
            link_b.step();
            if step % 20 == 0 && !same_worlds(&client_world(&a), &client_world(&b)) {
                differed += 1;
            }
        }
        assert!(differed > 3, "the delays never made a difference");
        let world = server_world(&server);
        assert!(same_worlds(&world, &client_world(&a)), "seed {seed}");
        assert!(same_worlds(&world, &client_world(&b)), "seed {seed}");
    }
}

#[test]
fn own_edits_show_at_once() {
    let (client, server_end) = local_link();
    let mut server = server::build(&closed_config(), [server_end]).unwrap();
    let mut app = join_local(client);
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });
    let at = IVec3::new(1, terrain().height(1, 1) + 5, 1);
    edit(
        &mut app,
        EditCommand {
            shape: EditShape::Voxel(at),
            op: EditOp::Place(material::WOOD),
        },
    );
    // The server doesn't get to run.
    app.update();
    assert_eq!(client_world(&app).voxel(0, at), material::WOOD);
    assert_ne!(server_world(&server).voxel(0, at), material::WOOD);
    settle(&mut [&mut server, &mut app]);
    assert_eq!(server_world(&server).voxel(0, at), material::WOOD);
}

/// What single-player does: the server on its own thread, connected through memory.
#[test]
fn a_server_thread_runs_until_dropped() {
    let (end, server_end) = local_link();
    let thread = start_thread(config(), server_end);
    let mut host = join_local(end);
    let mut guest = join(&thread.address().unwrap().to_string());
    run_until("joining", &mut [&mut host, &mut guest], |apps| {
        apps.iter().all(|c| is_playing(c))
    });
    let (terrain, mut random) = (terrain(), Random(9));
    for _ in 0..100 {
        edit(&mut host, random.command(&terrain, 20));
        edit(&mut guest, random.command(&terrain, 20));
        host.update();
        guest.update();
    }
    run_until("matching", &mut [&mut host, &mut guest], |apps| {
        same_worlds(&client_world(apps[0]), &client_world(apps[1]))
    });
    drop(thread);
    let mut reasons = [None, None];
    run_until("ending", &mut [&mut host, &mut guest], |apps| {
        for (reason, app) in reasons.iter_mut().zip(apps) {
            *reason = reason.take().or(ended(app));
        }
        reasons.iter().all(Option::is_some)
    });
    assert_eq!(
        reasons,
        [(); 2].map(|_| Some("The server was closed.".into()))
    );
    assert!(!is_playing(&host));
}

/// Joining again with the same app starts afresh.
#[test]
fn a_client_can_leave_and_join_another_server() {
    let mut app = client_app();
    for seed in [1, 2] {
        let config = ServerConfig { seed, ..config() };
        let mut server = server::build(&config, []).unwrap();
        prepare(&mut server, seed, 100, 50);
        client::connect(app.world_mut(), ConnectTo::Address(address(&server)));
        run_until("joining", &mut [&mut server, &mut app], |apps| {
            is_playing(apps[1])
        });
        settle(&mut [&mut server, &mut app]);
        client::disconnect(app.world_mut());
        assert!(!is_playing(&app));
        run_until("leaving", &mut [&mut server, &mut app], |apps| {
            let world = apps[0].world_mut();
            world.query::<&Player>().iter(world).count() == 0
        });
    }
}

#[test]
fn players_see_each_other_move_and_leave() {
    let mut server = server::build(&config(), []).unwrap();
    let to = address(&server);
    let (mut a, mut b) = (join(&to), join(&to));
    let eye = Vec3::new(10.0, 20.0, -30.0);
    look_from(&mut b, eye);
    let mut b_id = None;
    run_until("moving", &mut [&mut server, &mut a, &mut b], |apps| {
        b_id = apps[2].world().get_resource::<LocalPlayer>().map(|p| p.0);
        let world = apps[1].world_mut();
        let mut players = world.query::<(&Player, &PlayerPose)>();
        players
            .iter(world)
            .any(|(p, pose)| Some(p.0) == b_id && is_near(pose.eye(), eye))
    });
    // Positions that aren't real places are ignored.
    look_from(&mut b, Vec3::new(f32::NAN, 0.0, f32::INFINITY));
    for _ in 0..100 {
        [&mut server, &mut a, &mut b]
            .into_iter()
            .for_each(App::update);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let world = server.world_mut();
    assert!(
        world
            .query::<&PlayerPose>()
            .iter(world)
            .all(|p| p.is_valid())
    );

    client::disconnect(b.world_mut());
    run_until("leaving", &mut [&mut server, &mut a, &mut b], |apps| {
        let world = apps[1].world_mut();
        world.query::<&Player>().iter(world).count() == 1
    });
}
