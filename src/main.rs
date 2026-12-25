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
    App::new().add_plugins(AppPlugin).run()
}

pub struct AppPlugin;

impl Plugin for AppPlugin {
    fn build(&self, app: &mut App) {
        // Add Bevy plugins.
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

        // Add other plugins.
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
            app.add_systems(PostStartup, move |mut commands: Commands| {
                let how = how.clone();
                commands.queue(|world: &mut World| session::play(world, how));
            });
        }

        // Order new `AppSystems` variants by adding them here:
        app.configure_sets(
            Update,
            (
                AppSystems::TickTimers,
                AppSystems::RecordInput,
                AppSystems::Simulate,
                AppSystems::Update,
            )
                .chain(),
        );

        // Set up the `Pause` state.
        app.init_state::<Pause>();
        app.configure_sets(Update, PausableSystems.run_if(in_state(Pause(false))));

        // Spawn the main camera.
        app.add_systems(Startup, spawn_camera.spawn());
    }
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

/// High-level groupings of systems for the app in the `Update` schedule.
/// When adding a new variant, make sure to order it in the `configure_sets`
/// call above.
#[derive(SystemSet, Debug, Clone, Copy, Eq, PartialEq, Hash, PartialOrd, Ord)]
enum AppSystems {
    /// Tick timers.
    TickTimers,
    /// Record player input.
    RecordInput,
    /// Change the world.
    Simulate,
    /// Do everything else (consider splitting this into further variants).
    Update,
}

/// Whether or not the game is paused.
#[derive(States, Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
struct Pause(pub bool);

/// A system set for systems that shouldn't run while the game is paused.
#[derive(SystemSet, Copy, Clone, Eq, PartialEq, Hash, Debug)]
struct PausableSystems;

fn spawn_camera() -> impl Scene {
    bsn! {
        #Camera
        Camera3d
    }
}
