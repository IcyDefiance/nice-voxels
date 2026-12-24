//! Turns the mouse and keys into what the body should do.

use std::f32::consts::FRAC_PI_2;

use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollPixelsPerLine},
    prelude::*,
    window::{CursorGrabMode, CursorOptions, PrimaryWindow},
};
use nice_voxels_multiplayer::{
    client::{MovementSystems, PlayerControl},
    movement::PredictedPlayer,
};
use nice_voxels_world::player::{
    PlayerInput, WalkInput,
    feel::{FAST_FLY_SPEED, FLY_SPEED, MAX_FLY_SPEED},
};

use crate::{Pause, screens::Screen};

/// How far the view turns for each dot the mouse moves.
const RADIANS_PER_DOT: f32 = 0.2 / 180.0;
/// How much faster flying gets with each line scrolled.
const SCROLL_FACTOR: f32 = 1.05;

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Controls>()
        .add_systems(OnEnter(Screen::Gameplay), reset)
        .add_systems(
            RunFixedMainLoop,
            (look_around, read_keys)
                .chain()
                .in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop)
                .run_if(in_state(Screen::Gameplay).and_then(resource_exists::<PredictedPlayer>)),
        )
        .add_systems(FixedUpdate, forget_jump.after(MovementSystems));
}

#[derive(Resource)]
struct Controls {
    flying: bool,
    /// Multiplies the flying speed.
    fly_speed: f32,
    /// Whether jump was pressed since the last tick, however briefly.
    jump: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            flying: false,
            fly_speed: 1.0,
            jump: false,
        }
    }
}

fn reset(mut controls: ResMut<Controls>) {
    *controls = Controls::default();
}

fn forget_jump(mut controls: ResMut<Controls>) {
    controls.jump = false;
}

/// Turns the view with the mouse while the cursor is locked.
fn look_around(
    motion: Res<AccumulatedMouseMotion>,
    windows: Query<&CursorOptions, With<PrimaryWindow>>,
    mut control: ResMut<PlayerControl>,
) {
    let locked = windows
        .iter()
        .any(|c| c.grab_mode == CursorGrabMode::Locked);
    if locked {
        let turn = motion.delta * RADIANS_PER_DOT;
        control.yaw -= turn.x;
        control.pitch = (control.pitch - turn.y).clamp(-FRAC_PI_2, FRAC_PI_2);
    }
}

fn read_keys(
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    pixels_per_line: Res<MouseScrollPixelsPerLine>,
    pause: Res<State<Pause>>,
    player: Res<PredictedPlayer>,
    mut controls: ResMut<Controls>,
    mut control: ResMut<PlayerControl>,
) {
    // The world doesn't stop while paused, so the body still falls, but it does nothing itself.
    if pause.get().0 {
        controls.jump = false;
        control.input = match controls.flying {
            true => PlayerInput::Fly(Vec3::ZERO),
            false => PlayerInput::default(),
        };
        return;
    }
    if keys.just_pressed(KeyCode::KeyF) {
        controls.flying = !controls.flying && player.flying_allowed();
    }
    controls.jump |= keys.just_pressed(KeyCode::Space);
    let axis = |forwards, backwards| {
        f32::from(u8::from(keys.pressed(forwards))) - f32::from(u8::from(keys.pressed(backwards)))
    };
    let along = Vec3::new(
        axis(KeyCode::KeyD, KeyCode::KeyA),
        0.0,
        axis(KeyCode::KeyS, KeyCode::KeyW),
    );
    let sprint = keys.pressed(KeyCode::ShiftLeft);
    control.input = if controls.flying {
        let lines = scroll.to_lines(&pixels_per_line).delta.y;
        let slowest = 0.01;
        let fastest = (MAX_FLY_SPEED / FAST_FLY_SPEED) as f32;
        let speed = controls.fly_speed * SCROLL_FACTOR.powf(lines);
        controls.fly_speed = speed.clamp(slowest, fastest);
        let up = Vec3::Y * axis(KeyCode::KeyE, KeyCode::KeyQ);
        let view = Quat::from_euler(EulerRot::YXZ, control.yaw, control.pitch, 0.0);
        let speed = if sprint { FAST_FLY_SPEED } else { FLY_SPEED } as f32;
        PlayerInput::Fly((view * along + up).normalize_or_zero() * speed * controls.fly_speed)
    } else {
        let direction = Quat::from_rotation_y(control.yaw) * along;
        PlayerInput::Walk(WalkInput {
            direction: direction.xz().normalize_or_zero(),
            sprint,
            jump: controls.jump || keys.pressed(KeyCode::Space),
            crouch: keys.pressed(KeyCode::ControlLeft),
        })
    };
}
