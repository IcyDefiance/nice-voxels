//! Light, sky, fog and the flying camera.

use bevy::{
    camera::{ClearColorConfig, Hdr},
    camera_controller::free_camera::{FreeCamera, FreeCameraPlugin, FreeCameraState},
    light::{CascadeShadowConfigBuilder, light_consts::lux},
    prelude::*,
};
use nice_voxels_world::Terrain;

use super::{VoxelViewSettings, WorldSettings, streaming::VOXEL_SIZE};
use crate::{Pause, screens::Screen};

/// How far above the ground the camera starts, in metres.
const START_HEIGHT: f32 = 20.0;

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin);
    app.add_systems(OnEnter(Screen::Gameplay), (spawn_sun, set_up_camera));
    app.add_systems(OnExit(Screen::Gameplay), reset_camera);
    app.add_systems(
        Update,
        stop_camera_while_paused.run_if(state_changed::<Pause>),
    );
}

fn spawn_sun(mut commands: Commands, settings: Res<VoxelViewSettings>) {
    let shadows = settings.shadow_distance > 0.0;
    commands.spawn((
        Name::new("Sun"),
        DespawnOnExit(Screen::Gameplay),
        DirectionalLight {
            illuminance: lux::AMBIENT_DAYLIGHT,
            shadow_maps_enabled: shadows,
            ..default()
        },
        CascadeShadowConfigBuilder {
            first_cascade_far_bound: 20.0,
            maximum_distance: if shadows {
                settings.shadow_distance
            } else {
                100.0
            },
            ..default()
        }
        .build(),
        Transform::default().looking_to(Vec3::new(-0.6, -0.8, -0.35), Vec3::Y),
    ));
}

fn set_up_camera(
    mut commands: Commands,
    mut camera: Single<(Entity, &mut Camera), With<Camera3d>>,
    view: Res<VoxelViewSettings>,
    world: Res<WorldSettings>,
) {
    let sky = Color::srgb_u8(150, 190, 230);
    let ground = Terrain::new(world.seed, world.relief).height(0, 0) as f32 * VOXEL_SIZE;
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Custom(sky);
    commands.entity(*entity).insert((
        Transform::from_xyz(0.0, ground + START_HEIGHT, 0.0)
            .looking_to(Vec3::new(1.0, -0.15, 1.0), Vec3::Y),
        Projection::Perspective(PerspectiveProjection {
            fov: 60_f32.to_radians(),
            // Only used to cull chunks; the depth buffer has no far limit.
            far: view.view_radius * 2.0,
            ..default()
        }),
        AmbientLight {
            color: sky,
            brightness: 1500.0,
            ..default()
        },
        // Tone-maps the sky the same way as the fog, so distant ground fades into it.
        Hdr,
        // Hides the edge of the loaded world.
        DistanceFog {
            color: sky,
            falloff: FogFalloff::Linear {
                start: view.view_radius * 0.5,
                end: view.view_radius * 0.98,
            },
            ..default()
        },
        FreeCamera {
            walk_speed: 20.0,
            run_speed: 100.0,
            ..default()
        },
    ));
}

/// Leaves the camera as the menus expect it.
fn reset_camera(mut commands: Commands, mut camera: Single<(Entity, &mut Camera), With<Camera3d>>) {
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Default;
    commands
        .entity(*entity)
        .remove::<(FreeCamera, FreeCameraState, DistanceFog, AmbientLight, Hdr)>();
}

fn stop_camera_while_paused(pause: Res<State<Pause>>, mut cameras: Query<&mut FreeCameraState>) {
    for mut camera in &mut cameras {
        camera.enabled = !pause.get().0;
        // Don't drift on when unpaused.
        camera.velocity = Vec3::ZERO;
    }
}
