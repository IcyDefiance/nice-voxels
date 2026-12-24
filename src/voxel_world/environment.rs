//! Light, sky, fog, the camera's settings and the cursor.

use bevy::{
    camera::{ClearColorConfig, Hdr},
    light::{CascadeShadowConfigBuilder, light_consts::lux},
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use nice_voxels_multiplayer::client::WorldSettings;

use super::VoxelViewSettings;
use crate::{Pause, screens::Screen};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Gameplay), (spawn_sun, set_up_camera));
    app.add_systems(OnExit(Screen::Gameplay), reset_camera);
    app.add_systems(Update, lock_cursor);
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

pub(super) fn set_up_camera(
    mut commands: Commands,
    mut camera: Single<(Entity, &mut Camera), With<Camera3d>>,
    view: Res<VoxelViewSettings>,
    world: Res<WorldSettings>,
) {
    let sky = Color::srgb_u8(150, 190, 230);
    let start = world.start;
    let place = Transform::from_translation(start.eye().as_vec3()).with_rotation(Quat::from_euler(
        EulerRot::YXZ,
        start.yaw,
        start.pitch,
        0.0,
    ));
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Custom(sky);
    commands.entity(*entity).insert((
        place,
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
    ));
}

/// Leaves the camera as the menus expect it.
fn reset_camera(mut commands: Commands, mut camera: Single<(Entity, &mut Camera), With<Camera3d>>) {
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Default;
    commands
        .entity(*entity)
        .remove::<(DistanceFog, AmbientLight, Hdr)>();
}

/// Locks and hides the cursor while playing, and frees it in menus, while paused, and when the
/// window loses focus.
fn lock_cursor(
    screen: Res<State<Screen>>,
    pause: Res<State<Pause>>,
    mut windows: Query<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
) {
    for (window, mut cursor) in &mut windows {
        let lock = *screen.get() == Screen::Gameplay && !pause.get().0 && window.focused;
        let grab_mode = if lock {
            CursorGrabMode::Locked
        } else {
            CursorGrabMode::None
        };
        if cursor.grab_mode != grab_mode {
            cursor.grab_mode = grab_mode;
            cursor.visible = !lock;
        }
    }
}
