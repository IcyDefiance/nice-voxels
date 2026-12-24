//! Light, sky, fog and the flying camera.

use std::f32::consts::FRAC_PI_2;

use bevy::{
    camera::{ClearColorConfig, Hdr},
    camera_controller::free_camera::{FreeCamera, FreeCameraPlugin, FreeCameraState},
    input::mouse::AccumulatedMouseMotion,
    light::{CascadeShadowConfigBuilder, light_consts::lux},
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use nice_voxels_multiplayer::client::WorldSettings;
use nice_voxels_world::Terrain;

use super::{VoxelViewSettings, streaming::VOXEL_SIZE};
use crate::{AppSystems, Pause, screens::Screen};

/// How far above the ground the camera starts, in metres.
const START_HEIGHT: f32 = 20.0;

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(FreeCameraPlugin);
    app.add_systems(OnEnter(Screen::Gameplay), (spawn_sun, set_up_camera));
    app.add_systems(OnExit(Screen::Gameplay), reset_camera);
    app.add_systems(
        Update,
        (
            stop_camera_while_paused.run_if(state_changed::<Pause>),
            lock_cursor,
            look_around.in_set(AppSystems::RecordInput),
        ),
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
    let place = match world.start {
        Some(start) => Transform::from_translation(start.eye).with_rotation(Quat::from_euler(
            EulerRot::YXZ,
            start.yaw,
            start.pitch,
            0.0,
        )),
        None => {
            let ground = Terrain::new(world.seed, world.relief).height(0, 0) as f32 * VOXEL_SIZE;
            Transform::from_xyz(0.0, ground + START_HEIGHT, 0.0)
                .looking_to(Vec3::new(1.0, -0.15, 1.0), Vec3::Y)
        }
    };
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Custom(sky);
    commands.entity(*entity).insert((
        place,
        // Usually updated later in the frame, but the server is told where the player is before.
        GlobalTransform::from(place),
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
            // [`look_around`] turns the camera instead: the mouse buttons build, and the cursor
            // stays locked during play. Bind the camera's own grab to inputs nobody presses.
            mouse_key_cursor_grab: MouseButton::Other(u16::MAX),
            keyboard_key_toggle_cursor_grab: KeyCode::F35,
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

/// Turns the camera with the mouse while the cursor is locked.
pub fn look_around(
    motion: Res<AccumulatedMouseMotion>,
    windows: Query<&CursorOptions, With<PrimaryWindow>>,
    mut camera: Query<(&mut Transform, &mut FreeCameraState, &FreeCamera)>,
) {
    // The same rate as Bevy's free camera.
    const RADIANS_PER_DOT: f32 = 1.0 / 180.0;
    let locked = windows
        .iter()
        .any(|c| c.grab_mode == CursorGrabMode::Locked);
    if !locked || motion.delta == Vec2::ZERO {
        return;
    }
    for (mut transform, mut state, config) in &mut camera {
        // The free camera reads its starting angles before Update runs.
        if !state.enabled {
            continue;
        }
        let turn = motion.delta * RADIANS_PER_DOT * config.sensitivity;
        state.pitch = (state.pitch - turn.y).clamp(-FRAC_PI_2, FRAC_PI_2);
        state.yaw -= turn.x;
        transform.rotation = Quat::from_euler(EulerRot::ZYX, 0.0, state.yaw, state.pitch);
    }
}
