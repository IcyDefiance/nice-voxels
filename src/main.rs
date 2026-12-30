//! The game: windows, menus, drawing and controls. Worlds and players are simulated by
//! `nice-voxels-multiplayer`, also when playing alone.
//!
//! These flags skip the title screen:
//!
//! ```sh
//! cargo run -- --world <name>           # play alone in a world, made if there is none
//! cargo run -- --host [port]            # let others join; add --world to choose the world
//! cargo run -- --join <address>[:port]  # join a server
//! ```
//!
//! With `--no-flying`, players in worlds that this game runs can only walk.

// Support configuring Bevy lints within code.
#![cfg_attr(bevy_lint, feature(register_tool), register_tool(bevy))]
// Disable console on Windows for non-dev builds.
#![cfg_attr(not(feature = "dev"), windows_subsystem = "windows")]

mod asset_tracking;
mod audio;
#[cfg(feature = "dev")]
mod dev_tools;
mod editing;
mod menus;
mod player;
mod players;
mod screens;
mod session;
mod theme;
mod voxel_world;

use bevy::{
    app::{TaskPoolOptions, TaskPoolPlugin, TaskPoolThreadAssignmentPolicy},
    prelude::*,
};

fn main() -> AppExit {
    let mut app = App::new();

    let plugins = DefaultPlugins
        .set(WindowPlugin {
            primary_window: Window {
                title: "Nice Voxels".to_string(),
                ..default()
            }
            .into(),
            ..default()
        })
        .set(task_pools());
    #[cfg(feature = "benchmark")]
    let plugins = if voxel_world::benchmark::requested() {
        plugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: bevy::window::ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
    } else {
        plugins
    };
    app.add_plugins(plugins);
    app.add_plugins(nice_voxels_multiplayer::signals::plugin);
    app.add_plugins(nice_voxels_mods::plugin);

    app.add_plugins((
        asset_tracking::plugin,
        audio::plugin,
        #[cfg(feature = "dev")]
        dev_tools::plugin,
        menus::plugin,
        player::plugin,
        players::plugin,
        screens::plugin,
        session::plugin,
        editing::plugin,
        theme::plugin,
        voxel_world::plugin,
    ));
    #[cfg(feature = "benchmark")]
    if voxel_world::benchmark::requested() {
        app.add_plugins(voxel_world::benchmark::plugin);
    }

    if std::env::args().any(|a| a == "--no-flying") {
        let mut world = app.world_mut().resource_mut::<session::NewWorld>();
        world.0.flying = false;
    }
    if let Some(how) = session::requested(std::env::args().skip(1)) {
        app.add_systems(PostStartup, move |world: &mut World| {
            session::play(world, how.clone());
        });
    }

    app.configure_sets(
        Update,
        (
            AppSystems::RecordInput,
            AppSystems::Simulate,
            AppSystems::Update,
        )
            .chain(),
    );

    app.init_state::<Pause>();
    app.configure_sets(Update, PausableSystems.run_if(in_state(Pause(false))));

    app.add_systems(Startup, spawn_camera.spawn());

    app.run()
}

/// Gives half the CPU's threads to background work such as loading chunks. Bevy's default is at most
/// four.
fn task_pools() -> TaskPoolPlugin {
    TaskPoolPlugin {
        task_pool_options: TaskPoolOptions {
            async_compute: TaskPoolThreadAssignmentPolicy {
                min_threads: 1,
                max_threads: usize::MAX,
                percent: 0.5,
                on_thread_spawn: None,
                on_thread_destroy: None,
            },
            ..default()
        },
    }
}

/// The parts of a frame's `Update` schedule, in this order.
#[derive(SystemSet, Debug, Clone, Copy, Eq, PartialEq, Hash)]
enum AppSystems {
    /// Record player input.
    RecordInput,
    /// Change the world.
    Simulate,
    /// Do everything else.
    Update,
}

/// Whether the player is in the pause menu. The world carries on meanwhile.
#[derive(States, Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
struct Pause(pub bool);

/// Systems that don't run in the pause menu.
#[derive(SystemSet, Copy, Clone, Eq, PartialEq, Hash, Debug)]
struct PausableSystems;

fn spawn_camera() -> impl Scene {
    bsn! {
        #Camera
        Camera3d
    }
}
