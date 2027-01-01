//! What a mod saves outlives the server.

mod common;

use bevy::prelude::*;
use common::*;
use nice_voxels_multiplayer::{
    link::local_link,
    mods::{NetworkExt, Replicated, ServerState},
    save::components::{SaveExt, SavedComponent},
    server::{self, ServerConfig, ServerThread, ServerWorld},
};
use nice_voxels_world::Voxel;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[require(Replicated)]
struct Furnace {
    id: u32,
    ore: Voxel,
}

impl SavedComponent for Furnace {
    const ID: &str = "test:furnace";

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        vec![&mut self.ore]
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Heat(u32);

impl SavedComponent for Heat {
    const ID: &str = "test:heat";

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        vec![]
    }
}

/// What was there when the server started.
#[derive(Resource)]
struct AtStart(Vec<(Furnace, Option<Heat>)>);

fn furnace_mods(app: &mut App) {
    app.register_saved::<Furnace>()
        .register_saved::<Heat>()
        .register_replicated::<Furnace>()
        .add_systems(
            OnEnter(ServerState::Running),
            |mut commands: Commands, furnaces: Query<(&Furnace, Option<&Heat>)>| {
                let all = furnaces.iter().map(|(f, h)| (*f, h.copied())).collect();
                commands.insert_resource(AtStart(all));
            },
        );
    mods(app);
}

fn with_furnaces(temp: &std::path::Path) -> ServerConfig {
    ServerConfig {
        mods: furnace_mods,
        ..saved_config(temp)
    }
}

fn furnace(id: u32) -> Furnace {
    Furnace { id, ore: WOOD }
}

fn furnaces(app: &mut App) -> Vec<(Furnace, Option<Heat>)> {
    let world = app.world_mut();
    let mut query = world.query::<(&Furnace, Option<&Heat>)>();
    let mut all: Vec<_> = query
        .iter(world)
        .map(|(furnace, heat)| (*furnace, heat.copied()))
        .collect();
    all.sort_by_key(|(furnace, _)| furnace.id);
    all
}

#[test]
fn components_outlive_the_server_and_reach_clients() {
    let temp = tempfile::tempdir().unwrap();
    let config = with_furnaces(temp.path());
    let mut server = server::build(&config, []).unwrap();
    let [changed, cooled, removed, _] = [0, 1, 2, 3].map(|id| {
        let world = server.world_mut();
        world.spawn((furnace(id), Heat(id))).id()
    });
    server.update();
    // Changed after the first save, so these are changes to what's saved already.
    let world = server.world_mut();
    world.get_mut::<Heat>(changed).unwrap().0 = 100;
    world.entity_mut(cooled).remove::<Heat>();
    world.despawn(removed);
    server::shut_down(server).unwrap();

    let expected = [
        (furnace(0), Some(Heat(100))),
        (furnace(1), None),
        (furnace(3), Some(Heat(3))),
    ];
    let (mut server, mut client) = server_and_client(&config);
    let mut at_start = server.world_mut().remove_resource::<AtStart>().unwrap().0;
    at_start.sort_by_key(|(furnace, _)| furnace.id);
    assert_eq!(at_start, expected);
    run_until("replicating", &mut [&mut server, &mut client], |apps| {
        furnaces(apps[1]).len() == 3
    });

    // Those that were loaded can be changed too, next to new ones.
    let world = server.world_mut();
    world.spawn(furnace(4));
    let mut query = world.query::<(Entity, &Furnace)>();
    let loaded = query.iter(world).find(|(_, f)| f.id == 3).unwrap().0;
    world.despawn(loaded);
    server::shut_down(server).unwrap();

    let mut server = server::build(&config, []).unwrap();
    assert_eq!(
        furnaces(&mut server),
        [expected[0], expected[1], (furnace(4), None)]
    );
}

/// Opening a world and doing nothing must not write all of it to the journal.
#[test]
fn loaded_components_arent_saved_again() {
    let temp = tempfile::tempdir().unwrap();
    let config = with_furnaces(temp.path());
    let journal = config.saved_world.as_ref().unwrap().join("world.journal");
    let size = || std::fs::metadata(&journal).unwrap().len();
    let mut server = server::build(&config, []).unwrap();
    server.world_mut().spawn_batch((0..100).map(furnace));
    server::shut_down(server).unwrap();

    let before = size();
    let mut server = server::build(&config, []).unwrap();
    server.update();
    server::shut_down(server).unwrap();
    assert_eq!(size(), before);
}

/// Places a block with a furnace in each update, and crashes after a while.
fn crashing_mods(app: &mut App) {
    furnace_mods(app);
    app.add_systems(
        Update,
        |mut count: Local<u32>,
         started: Local<Started>,
         mut commands: Commands,
         mut server: ResMut<ServerWorld>| {
            server.apply(&place(*count as i32)).unwrap();
            assert!(
                started.0.elapsed() < Duration::from_millis(1500),
                "crashing on purpose"
            );
            commands.spawn(furnace(*count));
            *count += 1;
        },
    );
}

struct Started(Instant);

impl Default for Started {
    fn default() -> Self {
        Self(Instant::now())
    }
}

/// The last update placed a block, but crashed before its furnace was there.
#[test]
fn a_crash_keeps_blocks_and_components_together() {
    let temp = tempfile::tempdir().unwrap();
    let config = with_furnaces(temp.path());
    let crashing = ServerConfig {
        mods: crashing_mods,
        ..config.clone()
    };
    let (mut end, server_end) = local_link();
    let mut server = ServerThread::start(crashing, server_end).unwrap();
    let started = Instant::now();
    // The connection ends when the server crashes.
    while end.receive().is_ok() {
        assert!(started.elapsed() < TIME_LIMIT, "the server never crashed");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(server.check_started(), Some(Ok(())));
    assert!(server.stop().unwrap_err().contains("The world was saved"));

    let mut server = server::build(&config, []).unwrap();
    let blocks = placed(&server_world(&server));
    assert!(blocks > 1, "the second save came before the crash");
    assert_eq!(furnaces(&mut server).len() as i32, blocks);
}
