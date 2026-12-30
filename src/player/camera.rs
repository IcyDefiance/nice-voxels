//! Keeps the camera at the player's eye, and smooth where the body isn't.

use bevy::{math::DVec3, prelude::*};
use nice_voxels_multiplayer::{
    client::{MovementSystems, PlayerControl},
    movement::PredictedPlayer,
};
use nice_voxels_world::player::{PlayerState, eye_height, feel::TICK};

use crate::screens::Screen;

/// How quickly the view catches up after a step, crouching or a correction, in seconds.
const SMOOTHING: f64 = 0.06;
/// The furthest the view may lag behind the eye while it glides over steps, in metres.
const VIEW_LAG: f64 = 0.8;
/// Players whom a correction moves further than this, in metres, see the new place right away.
const JUMP: f64 = 3.0;

/// Moving the camera with the player, in `RunFixedMainLoop`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CameraSystems;

pub(super) fn plugin(app: &mut App) {
    let playing = in_state(Screen::Gameplay)
        .and_then(resource_exists::<PredictedPlayer>)
        .and_then(resource_exists::<View>);
    app.add_systems(OnEnter(Screen::Gameplay), start)
        .add_systems(
            FixedUpdate,
            follow_body.after(MovementSystems).run_if(playing.clone()),
        )
        .add_systems(
            RunFixedMainLoop,
            place_camera
                .in_set(CameraSystems)
                .in_set(RunFixedMainLoopSystems::AfterFixedMainLoop)
                .run_if(playing),
        );
}

/// Where the view is, in metres.
#[derive(Resource, Debug, PartialEq)]
struct View {
    /// One tick before `current`.
    previous: DVec3,
    current: DVec3,
    /// From the player's eye to the view. Shrinks to nothing.
    offset: DVec3,
}

impl View {
    fn new(player: &PlayerState) -> Self {
        Self {
            previous: player.eye(),
            current: player.eye(),
            offset: DVec3::ZERO,
        }
    }

    /// Follows the player from one tick to the next. `shift` is how far a correction moved them
    /// back.
    fn follow(&mut self, before: &PlayerState, now: &PlayerState, shift: DVec3) {
        self.previous = self.current;

        // Leave the view where it was, and let it glide from there.
        let mut sudden = eye_height(now.crouching) - eye_height(before.crouching);
        if before.grounded && now.grounded {
            sudden += now.feet.y - before.feet.y;
        }
        self.offset.y = (self.offset.y - sudden).clamp(-VIEW_LAG, VIEW_LAG);
        self.offset += shift;
        if self.offset.length() > JUMP {
            *self = Self::new(now);
            return;
        }

        self.offset *= (-TICK / SMOOTHING).exp();
        self.current = now.eye() + self.offset;
    }
}

fn start(mut commands: Commands, player: Option<Res<PredictedPlayer>>) {
    if let Some(player) = player {
        commands.insert_resource(View::new(player.state()));
    }
}

fn follow_body(mut player: ResMut<PredictedPlayer>, mut view: ResMut<View>) {
    let shift = player.take_shift();
    view.follow(player.previous(), player.state(), shift);
}

fn place_camera(
    time: Res<Time<Fixed>>,
    view: Res<View>,
    control: Res<PlayerControl>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
) {
    let eye = view
        .previous
        .lerp(view.current, time.overstep_fraction_f64());
    camera.translation = eye.as_vec3();
    camera.rotation = Quat::from_euler(EulerRot::YXZ, control.yaw, control.pitch, 0.0);
}

#[cfg(test)]
mod tests {
    use nice_voxels_base::terrain::Hills;
    use nice_voxels_world::{
        ChunkSource, EditedWorld, Voxel,
        player::{PlayerInput, WalkInput, spawn_point, step},
    };

    use super::*;

    /// The furthest the view moved up or down in a tick while sprinting over steep ground.
    fn roughest(input: WalkInput) -> (f64, f64) {
        let world = EditedWorld::new(Hills::new(5, 300.0, [2, 3, 4, 5].map(Voxel::from_number)));
        assert!(!world.surface_range().is_empty());
        let mut state = PlayerState::at(spawn_point(&world));
        for _ in 0..30 {
            state = step(state, &PlayerInput::default(), &world);
        }
        let mut view = View::new(&state);
        let (mut body, mut seen): (f64, f64) = (0.0, 0.0);
        for _ in 0..1200 {
            let next = step(state, &PlayerInput::Walk(input), &world);
            view.follow(&state, &next, DVec3::ZERO);
            if state.grounded && next.grounded {
                body = body.max((next.feet.y - state.feet.y).abs());
                seen = seen.max((view.current.y - view.previous.y).abs());
                assert!(view.current.distance(next.eye()) <= VIEW_LAG);
            }
            state = next;
        }
        (body, seen)
    }

    #[test]
    fn steps_look_smooth() {
        let (body, seen) = roughest(WalkInput {
            direction: vec2(0.8, 0.6),
            sprint: true,
            ..default()
        });
        assert!(body >= 0.25, "never met a step: {body}");
        assert!(
            seen < body * 0.7,
            "the view jumps by {seen}, the body by {body}"
        );
    }

    #[test]
    fn corrections_glide_unless_they_are_far() {
        let state = |x| PlayerState::at(DVec3::X * x);
        let mut view = View::new(&state(1.0));
        view.follow(&state(0.0), &state(0.0), DVec3::X);
        assert!((0.6..1.0).contains(&view.current.x));
        for _ in 0..60 {
            view.follow(&state(0.0), &state(0.0), DVec3::ZERO);
        }
        assert!(view.current.x < 1e-3);

        // Flying or not.
        for flying in [false, true] {
            let now = PlayerState {
                flying,
                ..state(0.0)
            };
            let mut view = View::new(&state(4.0));
            view.follow(&now, &now, DVec3::X * 4.0);
            assert_eq!((view.previous.x, view.current.x), (0.0, 0.0));
        }
    }

    /// However fast, as that isn't a correction.
    #[test]
    fn the_view_keeps_up_with_flying() {
        let state = |x| PlayerState {
            flying: true,
            ..PlayerState::at(DVec3::X * x)
        };
        let mut view = View::new(&state(0.0));
        view.follow(&state(0.0), &state(33.0), DVec3::ZERO);
        assert_eq!((view.previous.x, view.current.x), (0.0, 33.0));
    }
}
