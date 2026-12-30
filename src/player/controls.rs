//! Turns the mouse and keys into what the body should do, and locks the cursor meanwhile.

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

use crate::{AppSystems, Pause, screens::Screen};

/// How far the view turns for each dot the mouse moves.
const RADIANS_PER_DOT: f32 = 0.2 / 180.0;
/// How much faster flying gets with each line scrolled.
const SCROLL_FACTOR: f32 = 1.05;
/// How far scrolling can slow flying down.
const SLOWEST_FLYING: f32 = 0.01;
/// How far scrolling can speed flying up. Together with sprinting, it reaches the limit.
const FASTEST_FLYING: f32 = (MAX_FLY_SPEED / FAST_FLY_SPEED) as f32;

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Controls>()
        .add_systems(OnEnter(Screen::Gameplay), reset)
        .add_systems(
            RunFixedMainLoop,
            (look_around.run_if(cursor_is_locked), read_keys)
                .chain()
                .in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop)
                .run_if(in_state(Screen::Gameplay).and_then(resource_exists::<PredictedPlayer>)),
        )
        .add_systems(FixedUpdate, forget_jump.after(MovementSystems))
        .add_systems(Update, lock_cursor.in_set(AppSystems::Update));
}

/// What the keys have done so far.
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

/// Whether the mouse controls the player. If not, it's for menus and other windows.
pub fn cursor_is_locked(cursor: Option<Single<&CursorOptions, With<PrimaryWindow>>>) -> bool {
    cursor.is_some_and(|cursor| cursor.grab_mode == CursorGrabMode::Locked)
}

/// Turns the view with the mouse.
fn look_around(motion: Res<AccumulatedMouseMotion>, mut control: ResMut<PlayerControl>) {
    let turn = motion.delta * RADIANS_PER_DOT;
    control.yaw -= turn.x;
    control.pitch = (control.pitch - turn.y).clamp(-FRAC_PI_2, FRAC_PI_2);
}

/// Turns the keys, and the scroll wheel while flying, into what the body should do.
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
        control.input = if controls.flying {
            PlayerInput::Fly(Vec3::ZERO)
        } else {
            PlayerInput::default()
        };
        return;
    }

    if keys.just_pressed(KeyCode::KeyF) {
        controls.flying = !controls.flying && player.flying_allowed();
    }
    controls.jump |= keys.just_pressed(KeyCode::Space);

    let axis = |forwards, backwards| {
        f32::from(keys.pressed(forwards)) - f32::from(keys.pressed(backwards))
    };
    let along = vec3(
        axis(KeyCode::KeyD, KeyCode::KeyA),
        0.0,
        axis(KeyCode::KeyS, KeyCode::KeyW),
    );
    let sprint = keys.pressed(KeyCode::ShiftLeft);

    control.input = if controls.flying {
        let lines = scroll.to_lines(&pixels_per_line).delta.y;
        controls.fly_speed =
            (controls.fly_speed * SCROLL_FACTOR.powf(lines)).clamp(SLOWEST_FLYING, FASTEST_FLYING);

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

/// Locks and hides the cursor while playing, and frees it in menus, while paused, and when the
/// window loses focus.
fn lock_cursor(
    screen: Res<State<Screen>>,
    pause: Res<State<Pause>>,
    mut window: Single<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
) {
    let (window, cursor) = &mut *window;
    let lock = *screen.get() == Screen::Gameplay && !pause.get().0 && window.focused;
    let grab_mode = if lock {
        CursorGrabMode::Locked
    } else {
        CursorGrabMode::None
    };

    // If the system refuses, Bevy changes this back, so it's tried again in the next frame.
    if cursor.grab_mode != grab_mode {
        cursor.grab_mode = grab_mode;
        cursor.visible = !lock;
    }
}

#[cfg(test)]
mod tests {
    use bevy::{
        ecs::system::RunSystemOnce, input::mouse::MouseScrollUnit, state::app::StatesPlugin,
    };

    use super::*;

    #[test]
    fn the_cursor_is_locked_only_while_playing() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin))
            .init_state::<Screen>()
            .init_state::<Pause>()
            .add_systems(Update, lock_cursor);
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        for (screen, paused, focused, locked) in [
            (Screen::Title, false, true, false),
            (Screen::Gameplay, false, true, true),
            (Screen::Gameplay, true, true, false),
            (Screen::Gameplay, false, true, true),
            (Screen::Gameplay, false, false, false),
            (Screen::Gameplay, false, true, true),
            (Screen::Title, false, true, false),
        ] {
            let world = app.world_mut();
            world.resource_mut::<NextState<Screen>>().set(screen);
            world.resource_mut::<NextState<Pause>>().set(Pause(paused));
            world.get_mut::<Window>(window).unwrap().focused = focused;
            app.update();
            let cursor = app.world().get::<CursorOptions>(window).unwrap();
            let is_locked = cursor.grab_mode == CursorGrabMode::Locked;
            assert_eq!((is_locked, cursor.visible), (locked, !locked));
        }
    }

    /// What the player looks at after moving the mouse.
    fn look(grab_mode: CursorGrabMode, delta: Vec2) -> (f32, f32) {
        let mut world = World::new();
        world.init_resource::<PlayerControl>();
        world.insert_resource(AccumulatedMouseMotion { delta });
        let cursor = CursorOptions {
            grab_mode,
            ..default()
        };
        world.spawn((cursor, PrimaryWindow));
        if world.run_system_once(cursor_is_locked).unwrap() {
            world.run_system_once(look_around).unwrap();
        }
        let control = world.resource::<PlayerControl>();
        (control.yaw, control.pitch)
    }

    #[test]
    fn the_mouse_turns_the_view_while_locked() {
        let (yaw, pitch) = look(CursorGrabMode::Locked, vec2(90.0, 90.0));
        // Right and down.
        assert!(yaw < 0.0 && pitch < 0.0);
        // Never past straight up.
        let (_, pitch) = look(CursorGrabMode::Locked, vec2(0.0, -1e6));
        assert_eq!(pitch, FRAC_PI_2);
        assert_eq!(look(CursorGrabMode::None, vec2(90.0, 90.0)), (0.0, 0.0));
    }

    /// What the body should do with these keys held, looking along `-z`.
    fn input(keys: &[KeyCode], flying: bool, lines: f32) -> PlayerInput {
        let mut world = World::new();
        let mut held = ButtonInput::default();
        keys.iter().for_each(|&key| held.press(key));
        world.insert_resource(held);
        world.insert_resource(AccumulatedMouseScroll {
            unit: MouseScrollUnit::Line,
            delta: Vec2::Y * lines,
        });
        world.init_resource::<MouseScrollPixelsPerLine>();
        world.insert_resource(State::new(Pause(false)));
        world.insert_resource(PredictedPlayer::new(default(), true));
        world.insert_resource(Controls {
            flying,
            ..default()
        });
        world.init_resource::<PlayerControl>();
        world.run_system_once(read_keys).unwrap();
        world.resource::<PlayerControl>().input
    }

    #[test]
    fn keys_walk() {
        use KeyCode::*;
        let walk = |keys: &[KeyCode]| match input(keys, false, 0.0) {
            PlayerInput::Walk(walk) => walk,
            fly => panic!("{fly:?}"),
        };
        for (key, direction) in [
            (KeyW, Vec2::NEG_Y),
            (KeyS, Vec2::Y),
            (KeyA, Vec2::NEG_X),
            (KeyD, Vec2::X),
        ] {
            assert_eq!(walk(&[key]).direction, direction);
        }
        // Not faster diagonally.
        assert!((walk(&[KeyW, KeyD]).direction.length() - 1.0).abs() < 1e-6);
        assert_eq!(walk(&[KeyA, KeyD]).direction, Vec2::ZERO);
        assert!(walk(&[ShiftLeft]).sprint);
        assert!(walk(&[ControlLeft]).crouch);
        assert!(walk(&[Space]).jump);
        assert_eq!(walk(&[]), WalkInput::default());
    }

    #[test]
    fn keys_fly() {
        use KeyCode::*;
        let fly = |keys: &[KeyCode], lines| match input(keys, true, lines) {
            PlayerInput::Fly(velocity) => velocity,
            walk => panic!("{walk:?}"),
        };
        let (normal, fast) = (FLY_SPEED as f32, FAST_FLY_SPEED as f32);
        assert_eq!(fly(&[KeyW], 0.0), Vec3::NEG_Z * normal);
        assert_eq!(fly(&[KeyE], 0.0), Vec3::Y * normal);
        assert_eq!(fly(&[KeyQ, ShiftLeft], 0.0), Vec3::NEG_Y * fast);
        assert!(fly(&[KeyW], 1.0).length() > normal);
        // The server doesn't allow more.
        let fastest = fly(&[KeyW, ShiftLeft], 1000.0).length();
        assert!((fastest - MAX_FLY_SPEED as f32).abs() < 0.1);
        assert!(fly(&[KeyW], -1000.0).length() > 0.0);
    }
}
