//! What happens to a session when the mod that makes its terrain fails.

mod common;

use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bevy::{math::ivec3, prelude::*};
use common::*;
use nice_voxels_modding::{Generator, ModdingPlugin, RegisterExt, registered_by};
use nice_voxels_multiplayer::{
    protocol::Goodbye,
    save::{files, worlds::Worlds},
    server::{self, ServerConfig, ServerWorld},
};
use nice_voxels_world::{
    AIR, Chunk, ChunkPos, ChunkSource, EditCommand, EditOp, EditShape, SourceFailed, Voxel,
    VoxelPos,
};

/// Whether every [`Fragile`] on this thread, and what it started, has failed. Each test has its own.
#[derive(Clone, Default)]
struct Failed(Arc<AtomicBool>);

impl Failed {
    fn set(&self, failed: bool) {
        self.0.store(failed, Ordering::SeqCst);
    }
}

thread_local! {
    static FAILED: Failed = Failed::default();
}

/// Flat ground that can fail.
struct Fragile {
    stone: Voxel,
    failed: Failed,
}

impl ChunkSource for Fragile {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        Chunk::Uniform(self.voxel(level, pos.origin()))
    }

    fn voxel(&self, _level: u32, pos: VoxelPos) -> Voxel {
        if pos.y < 0 { self.stone } else { AIR }
    }

    fn surface_range(&self) -> Range<i32> {
        0..1
    }

    fn failure(&self) -> Option<SourceFailed> {
        let failed = self.failed.0.load(Ordering::SeqCst);
        failed.then(|| SourceFailed {
            generator: "test:fragile".into(),
            reason: "it took too long".into(),
        })
    }
}

fn fragile_mods(app: &mut App) {
    // Worlds are also built on other threads.
    let failed = FAILED.with(Failed::clone);
    app.add_plugins((
        ModdingPlugin {
            game: GAME,
            default_generator: "test:fragile",
        },
        nice_voxels_base::blocks::plugin,
    ))
    .register_generator(Generator::new(
        "test:fragile",
        ["base:stone"],
        move |_, _, [stone]| Fragile {
            stone,
            failed: failed.clone(),
        },
    ));
}

fn fragile_config() -> ServerConfig {
    ServerConfig {
        mods: fragile_mods,
        ..closed_config()
    }
}

fn fail() {
    FAILED.with(|failed| failed.set(true));
}

fn place(x: i32) -> EditCommand {
    EditCommand {
        shape: EditShape::Voxel(ivec3(x, 100, 0)),
        op: EditOp::Place(WOOD),
    }
}

const FAILURE: &str = "the terrain \"test:fragile\" stopped working: it took too long";

#[test]
fn a_client_leaves_when_its_terrain_fails() {
    let (_server, mut client) = server_and_client(&fragile_config());
    client.update();
    assert_eq!(ended(&client), None);

    fail();
    let reason = run_until_ended(&mut [&mut client]);
    assert_eq!(reason, format!("The world can't be shown, as {FAILURE}."));
    assert!(!is_playing(&client));
}

#[test]
fn a_server_stops_and_saves_nothing_that_came_after() {
    let temp = tempfile::tempdir().unwrap();
    let worlds = Worlds::new(temp.path(), registered_by(fragile_mods));
    let config = ServerConfig {
        saved_world: Some(worlds.create("Test", 1, 30.0).unwrap()),
        ..fragile_config()
    };

    let (mut server, mut client) = server_and_client(&config);
    let mut world = server.world_mut().resource_mut::<ServerWorld>();
    assert!(world.apply(&place(1)).is_some());
    fail();
    assert_eq!(world.apply(&place(2)), None);

    let error = server::run(server, |_| false).unwrap_err();
    let expected = "Everything before that was saved.";
    assert_eq!(
        error,
        format!("The server had to stop, as {FAILURE}. {expected}")
    );

    // The client's own terrain would have ended the session with another reason.
    FAILED.with(|failed| failed.set(false));
    let reason = run_until_ended(&mut [&mut client]);
    assert_eq!(reason, Goodbye::ModFailed.to_string());

    let server = server::build(&config, []).unwrap();
    let world = server_world(&server);
    assert_eq!(world.voxel(0, ivec3(1, 100, 0)), WOOD);
    assert_eq!(world.voxel(0, ivec3(2, 100, 0)), AIR);
}

#[test]
fn worlds_dont_open_and_arent_made_with_failed_terrain() {
    let temp = tempfile::tempdir().unwrap();
    let new_worlds = || Worlds::new(temp.path(), registered_by(fragile_mods));
    let registry = registered_by(fragile_mods);
    let worlds = Worlds::new(temp.path(), registry.clone());
    let folder = worlds.create("Test", 1, 30.0).unwrap();
    let config = ServerConfig {
        saved_world: Some(folder.clone()),
        ..fragile_config()
    };

    fail();
    // This registry worked out the fingerprint before, so only the world itself fails.
    let error = files::open(&folder, &registry).err().unwrap();
    assert_eq!(error.to_string(), FAILURE);

    for config in [config, fragile_config()] {
        let error = server::build(&config, []).err().unwrap();
        assert!(error.contains(FAILURE), "{error}");
    }
    let error = new_worlds().create("Other", 1, 30.0).unwrap_err();
    assert!(error.to_string().contains(FAILURE), "{error}");
    assert_eq!(new_worlds().list().unwrap().len(), 1);
}
