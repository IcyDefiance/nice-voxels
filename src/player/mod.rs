//! The player's own body: keys and mouse in, and the camera at its eye.
//!
//! The movement itself is in `nice_voxels_world::player`, and the client in `nice-voxels-multiplayer`
//! runs it 60 times a second. Each frame, in `RunFixedMainLoop`:
//!
//! 1. [`controls`] reads the mouse and keys.
//! 2. The body moves by as many ticks as are due.
//! 3. [`camera`] puts the camera between the last two ticks.

mod camera;
mod controls;

use bevy::prelude::*;

#[cfg(feature = "benchmark")]
pub use camera::CameraSystems;
pub use controls::cursor_is_locked;

pub(super) fn plugin(app: &mut App) {
    app.add_plugins((camera::plugin, controls::plugin));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{
        input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollPixelsPerLine},
        time::TimeUpdateStrategy,
        window::PrimaryWindow,
    };
    use nice_voxels_multiplayer::{client::SimWorld, movement::PredictedPlayer};
    use nice_voxels_world::player::{PlayerState, feel::EYE_HEIGHT};

    use super::*;
    use crate::{
        Pause,
        screens::Screen,
        session::{self, Play, WorldChoice},
    };

    const FRAME: Duration = Duration::from_micros(16_667);

    /// Right before gameplay starts.
    fn loaded() -> App {
        let mut app = session::test_app_with(|app: &mut App| {
            app.add_plugins(super::plugin)
                .init_resource::<ButtonInput<KeyCode>>()
                .init_resource::<AccumulatedMouseMotion>()
                .init_resource::<AccumulatedMouseScroll>()
                .init_resource::<MouseScrollPixelsPerLine>()
                .init_state::<Pause>();
        });
        app.world_mut().spawn(Camera3d::default());
        session::play(app.world_mut(), Play::Alone(WorldChoice::Unsaved));
        session::update_until(&mut app, |app| app.world().contains_resource::<SimWorld>());
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Gameplay);
        app.insert_resource(TimeUpdateStrategy::ManualDuration(FRAME));
        app
    }

    fn app() -> App {
        let mut app = loaded();
        run(&mut app, 30);
        app
    }

    /// In real time, as the server corrects players who are faster than that.
    fn run(app: &mut App, frames: usize) {
        for _ in 0..frames {
            std::thread::sleep(FRAME);
            app.update();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.clear();
        }
    }

    fn hold(app: &mut App, keys: &[KeyCode], frames: usize) {
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.iter().for_each(|&key| input.press(key));
        run(app, frames);
        let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.iter().for_each(|&key| input.release(key));
    }

    fn state(app: &App) -> PlayerState {
        *app.world().resource::<PredictedPlayer>().state()
    }

    fn camera(app: &mut App) -> Transform {
        let world = app.world_mut();
        let mut cameras = world.query_filtered::<&Transform, With<Camera3d>>();
        *cameras.single(world).unwrap()
    }

    /// Otherwise the wrong chunks would load first.
    #[test]
    fn the_first_frame_is_seen_from_the_player() {
        let mut app = loaded();
        let eye = state(&app).eye().as_vec3();
        run(&mut app, 1);
        assert!(camera(&mut app).translation.distance(eye) < 0.1);
    }

    #[test]
    fn keys_move_the_body_and_the_camera_follows() {
        let mut app = app();
        let start = state(&app);
        assert!(start.grounded);
        let forward = camera(&mut app).forward().as_dvec3();
        hold(&mut app, &[KeyCode::KeyW], 60);
        let moved = state(&app).feet - start.feet;
        assert!(moved.dot(forward) > 3.0, "{moved}");
        run(&mut app, 60);
        let end = state(&app);
        let eye = camera(&mut app).translation.as_dvec3() - end.feet;
        assert!((eye.y - EYE_HEIGHT).abs() < 1e-3, "{eye}");

        // However short the press, the player jumps, even if it ends before the next tick.
        app.insert_resource(TimeUpdateStrategy::ManualDuration(FRAME / 8));
        hold(&mut app, &[KeyCode::Space], 1);
        run(&mut app, 24);
        assert!(!state(&app).grounded);
    }

    #[test]
    fn f_flies_and_pausing_stops_that() {
        let mut app = app();
        hold(&mut app, &[KeyCode::KeyF], 1);
        let start = state(&app);
        hold(&mut app, &[KeyCode::KeyE], 30);
        let up = state(&app);
        assert!(up.flying && up.feet.y > start.feet.y + 8.0);
        app.world_mut()
            .resource_mut::<NextState<Pause>>()
            .set(Pause(true));
        run(&mut app, 2);
        let paused = state(&app);
        hold(&mut app, &[KeyCode::KeyE, KeyCode::KeyF], 10);
        assert_eq!(state(&app).feet, paused.feet);
        app.world_mut()
            .resource_mut::<NextState<Pause>>()
            .set(Pause(false));
        run(&mut app, 2);
        hold(&mut app, &[KeyCode::KeyF], 1);
        run(&mut app, 120);
        let landed = state(&app);
        assert!(landed.grounded && !landed.flying);
    }

    #[test]
    fn the_mouse_turns_the_view_only_in_the_focused_game() {
        let mut app = app();
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        // The cursor gets locked first.
        run(&mut app, 1);
        let before = camera(&mut app).rotation;
        app.world_mut()
            .resource_mut::<AccumulatedMouseMotion>()
            .delta = vec2(50.0, 0.0);
        run(&mut app, 1);
        let turned = camera(&mut app).rotation;
        assert!(before.angle_between(turned) > 0.01);

        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        run(&mut app, 1);
        let left = camera(&mut app).rotation;
        run(&mut app, 3);
        assert_eq!(camera(&mut app).rotation, left);
    }
}
