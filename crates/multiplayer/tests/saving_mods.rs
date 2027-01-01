//! What a mod saves outlives the server.

mod common;

use bevy::{
    ecs::entity_disabling::{DefaultQueryFilters, Disabled},
    prelude::*,
};
use common::*;
use nice_voxels_multiplayer::{
    link::local_link,
    mods::{NetworkExt, Replicated, ServerState},
    save::{
        components::{SaveExt, SavedComponent},
        format::{self, ComponentValues, SavedEntity},
    },
    server::{self, ServerConfig, ServerThread, ServerWorld},
};
use nice_voxels_world::Voxel;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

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

#[test]
fn changes_to_disabled_entities_are_saved() {
    let temp = tempfile::tempdir().unwrap();
    let config = with_furnaces(temp.path());
    let mut server = server::build(&config, []).unwrap();
    server.world_mut().spawn((furnace(0), Heat(0)));
    server::shut_down(server).unwrap();

    let mut server = server::build(&config, []).unwrap();
    let world = server.world_mut();
    let mut query = world.query::<(Entity, &mut Heat)>();
    let (entity, mut heat) = query.single_mut(world).unwrap();
    heat.0 = 1;
    world.entity_mut(entity).insert(Disabled);
    // The first update saves.
    server.update();
    let world = server.world_mut();
    assert!(
        world.query::<&Heat>().iter(world).next().is_none(),
        "saving leaves it disabled"
    );
    world.entity_mut(entity).remove::<Disabled>();
    // Saving also works without the filters that hide disabled entities.
    world.remove_resource::<DefaultQueryFilters>();
    server::shut_down(server).unwrap();

    let mut server = server::build(&config, []).unwrap();
    assert_eq!(furnaces(&mut server), [(furnace(0), Some(Heat(1)))]);
}

/// Such as a new version of a mod, which gives old furnaces something they didn't have.
#[test]
fn components_added_while_loading_are_saved() {
    let temp = tempfile::tempdir().unwrap();
    let config = with_furnaces(temp.path());
    let mut server = server::build(&config, []).unwrap();
    server.world_mut().spawn(furnace(0));
    server::shut_down(server).unwrap();

    let adding = ServerConfig {
        mods: |app| {
            furnace_mods(app);
            app.add_observer(|add: On<Add<Furnace>>, mut commands: Commands| {
                commands.entity(add.entity).insert(Heat(5));
            });
        },
        ..config.clone()
    };
    server::shut_down(server::build(&adding, []).unwrap()).unwrap();

    let mut server = server::build(&config, []).unwrap();
    assert_eq!(furnaces(&mut server), [(furnace(0), Some(Heat(5)))]);
}

/// New entities mustn't replace those from the save, whatever their numbers are.
#[test]
fn new_entities_get_free_numbers() {
    let temp = tempfile::tempdir().unwrap();
    let config = with_furnaces(temp.path());
    let path = config.saved_world.as_ref().unwrap().join("world.save");
    let mut save = format::read_save(&std::fs::read(&path).unwrap(), &registry()).unwrap();
    let numbers = [0, 2, u64::MAX];
    let values = numbers.map(|number| (SavedEntity(number), vec![1]));
    let heat = ComponentValues {
        version: 1,
        values: BTreeMap::from(values),
    };
    save.components.insert(Heat::ID.into(), heat);
    std::fs::write(&path, format::write_save(&save)).unwrap();

    for count in [3, 6, 9] {
        let mut server = server::build(&config, []).unwrap();
        let world = server.world_mut();
        assert_eq!(world.query::<&Heat>().iter(world).count(), count);
        world.spawn_batch([Heat(2), Heat(2), Heat(2)]);
        server::shut_down(server).unwrap();
    }
}

/// Saves a component, on a server whose mod only has this one.
fn save_one<C: SavedComponent>(component: C) {
    let temp = tempfile::tempdir().unwrap();
    let config = ServerConfig {
        mods: |app| {
            app.register_saved::<C>();
            mods(app);
        },
        ..saved_config(temp.path())
    };
    let mut server = server::build(&config, []).unwrap();
    server.world_mut().spawn(component);
    server.update();
}

#[derive(Component, Serialize, Deserialize)]
struct Unreadable {
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<u32>,
}

impl SavedComponent for Unreadable {
    const ID: &str = "test:unreadable";

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        vec![]
    }
}

#[test]
#[should_panic(expected = "\"test:unreadable\" can't be read again")]
fn unreadable_components_are_noticed_when_saving() {
    save_one(Unreadable { value: None });
}

#[test]
#[should_panic(expected = "\"test:furnace\" has the material number 65535")]
fn unknown_materials_are_noticed_when_saving() {
    save_one(Furnace {
        id: 0,
        ore: Voxel::from_number(u16::MAX),
    });
}

#[derive(Component, Serialize, Deserialize)]
struct Unwritable {
    #[serde(flatten)]
    values: BTreeMap<String, u32>,
}

impl SavedComponent for Unwritable {
    const ID: &str = "test:unwritable";

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        vec![]
    }
}

#[test]
#[should_panic(expected = "\"test:unwritable\" can't be saved")]
fn unwritable_components_are_named() {
    save_one(Unwritable {
        values: BTreeMap::new(),
    });
}

/// Places a block with a furnace in each update, and crashes right after the second save.
fn crashing_mods(app: &mut App) {
    furnace_mods(app);
    app.add_systems(
        Update,
        |mut count: Local<u32>,
         mut second_update: Local<Option<Instant>>,
         mut saved_twice: Local<bool>,
         mut commands: Commands,
         mut server: ResMut<ServerWorld>| {
            server.apply(&place(*count as i32)).unwrap();
            assert!(!*saved_twice, "crashing on purpose");
            commands.spawn(furnace(*count));

            // The first update saves, and so does the first one that comes a second after that.
            if *count > 0 {
                let start = second_update.get_or_insert_with(Instant::now);
                *saved_twice = start.elapsed() >= Duration::from_secs(1);
            }
            *count += 1;
        },
    );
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
