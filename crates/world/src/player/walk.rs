//! One tick of walking, falling or flying.

use glam::{DVec3, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use super::{
    collision::{Body, Solids, VOXEL_METRES},
    feel::*,
    place::free_spot,
};
use crate::{EditShape, WORLD_LIMIT};

/// How close, in metres, players get to the edge of the world.
const EDGE: f64 = 16.0;

/// Everything about a player that the next tick depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerState {
    /// The middle of the body's underside, in metres.
    pub feet: DVec3,
    /// In metres a second.
    pub velocity: DVec3,
    /// Whether the player stands on something.
    pub grounded: bool,
    pub crouching: bool,
    pub flying: bool,
    /// How far, in metres, steps have taken the player up ahead of [`CLIMB_SPEED`], or down if it's
    /// negative. The next step in the same direction has to wait until it's zero.
    pub climbed: f64,
}

/// What the player wants to do in one tick.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PlayerInput {
    Walk(WalkInput),
    /// Move through everything, at this many metres a second.
    Fly(Vec3),
}

impl Default for PlayerInput {
    fn default() -> Self {
        Self::Walk(WalkInput::default())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WalkInput {
    /// Where to, along the world's x and z. Longer than 1 counts as 1.
    pub direction: Vec2,
    pub sprint: bool,
    pub jump: bool,
    pub crouch: bool,
}

impl PlayerState {
    /// Standing still at `feet`.
    pub fn at(feet: DVec3) -> Self {
        Self {
            feet,
            ..Self::default()
        }
    }

    /// Whether a player can really be like this. Must hold before calling [`step`] on a state from an
    /// untrusted peer.
    pub fn is_valid(&self) -> bool {
        let limit = f64::from(WORLD_LIMIT) * VOXEL_METRES;
        self.feet.is_finite()
            && self.feet.abs().max_element() <= limit
            && self.velocity.is_finite()
            && self.velocity.abs().max_element() <= MAX_FLY_SPEED * 2.0
            && self.climbed.abs() <= STEP_HEIGHT + VOXEL_METRES
    }

    pub fn body(&self) -> Body {
        Body::new(self.feet, self.crouching)
    }

    pub fn eye(&self) -> DVec3 {
        self.feet + DVec3::Y * eye_height(self.crouching)
    }

    /// Whether the player can edit `shape`, which must have passed [`EditCommand::validate`]. Client
    /// and server both ask this, for the same tick, so they agree.
    ///
    /// [`EditCommand::validate`]: crate::EditCommand::validate
    pub fn can_reach(&self, shape: EditShape) -> bool {
        shape.within_reach(self.eye() / VOXEL_METRES)
    }

    fn moved(self, by: DVec3) -> Self {
        Self {
            feet: self.feet + by,
            ..self
        }
    }
}

/// From the feet to the eye.
pub fn eye_height(crouching: bool) -> f64 {
    if crouching {
        CROUCHED_EYE_HEIGHT
    } else {
        EYE_HEIGHT
    }
}

/// The player one tick later. Any input is safe, including one from an untrusted client.
pub fn step(state: PlayerState, input: &PlayerInput, solids: &impl Solids) -> PlayerState {
    let next = match input {
        PlayerInput::Walk(input) => walk(state, input, solids),
        PlayerInput::Fly(velocity) => fly(state, *velocity),
    };
    let limit = DVec3::splat(f64::from(WORLD_LIMIT) * VOXEL_METRES - EDGE);
    PlayerState {
        feet: next.feet.clamp(-limit, limit),
        ..next
    }
}

fn fly(state: PlayerState, velocity: Vec3) -> PlayerState {
    let velocity = if velocity.is_finite() {
        velocity.as_dvec3()
    } else {
        DVec3::ZERO
    };
    let velocity = velocity.clamp_length_max(MAX_FLY_SPEED);
    PlayerState {
        feet: state.feet + velocity * TICK,
        velocity,
        grounded: false,
        crouching: false,
        flying: true,
        climbed: 0.0,
    }
}

fn walk(mut state: PlayerState, input: &WalkInput, solids: &impl Solids) -> PlayerState {
    if state.flying {
        state.flying = false;
        state.velocity = DVec3::ZERO;
    }
    if !state.body().is_free(solids) {
        state = free_spot(state, solids);
    }
    state.crouching =
        input.crouch || (state.crouching && !Body::new(state.feet, false).is_free(solids));

    let rest = (state.climbed.abs() - CLIMB_SPEED * TICK).max(0.0);
    state.climbed = rest.copysign(state.climbed);
    accelerate(&mut state, input);
    if state.grounded && input.jump {
        state.grounded = false;
        state.velocity.y = (2.0 * GRAVITY * JUMP_HEIGHT).sqrt();
    }
    if state.grounded {
        walk_on_ground(state, solids)
    } else {
        move_through_air(state, solids)
    }
}

/// Changes the horizontal velocity towards what the player wants.
fn accelerate(state: &mut PlayerState, input: &WalkInput) {
    let direction = if input.direction.is_finite() {
        input.direction
    } else {
        Vec2::ZERO
    };
    let direction = direction.as_dvec2().clamp_length_max(1.0);
    let speed = match input {
        _ if state.crouching => CROUCH_SPEED,
        WalkInput { sprint: true, .. } => SPRINT_SPEED,
        _ => WALK_SPEED,
    };
    let acceleration = if state.grounded {
        GROUND_ACCELERATION
    } else {
        AIR_ACCELERATION
    };
    // Letting go in the air keeps the speed; there's nothing to brake against.
    if !state.grounded && direction == glam::DVec2::ZERO {
        return;
    }
    let wanted = DVec3::new(direction.x, 0.0, direction.y) * speed;
    let now = state.velocity.with_y(0.0);
    let new = now + (wanted - now).clamp_length_max(acceleration * TICK);
    state.velocity = new.with_y(state.velocity.y);
}

fn move_through_air(mut state: PlayerState, solids: &impl Solids) -> PlayerState {
    let start = state.velocity.y;
    state.velocity.y = (start - GRAVITY * TICK).max(-TERMINAL_SPEED);
    // The average speed over the tick, which gives the exact height of a jump.
    let wanted = (start + state.velocity.y) / 2.0 * TICK;
    let moved = state.body().sweep(solids, 1, wanted);
    state.feet.y += moved;
    if moved != wanted {
        state.grounded = wanted < 0.0;
        state.velocity.y = 0.0;
    }
    let moved = slide(&state, state.velocity * TICK, solids);
    stop_at_walls(&mut state, moved);
    state.moved(moved)
}

fn walk_on_ground(state: PlayerState, solids: &impl Solids) -> PlayerState {
    let wanted = state.velocity.with_y(0.0) * TICK;
    let ground = |wanted| follow_ground(slide_or_step_up(state, wanted, solids), solids);
    let mut next = ground(wanted);
    if state.crouching && !next.grounded {
        // Keep whatever part of the movement doesn't go over the edge.
        next = [wanted.with_z(0.0), wanted.with_x(0.0)]
            .into_iter()
            .filter(|&part| part != DVec3::ZERO)
            .map(ground)
            .find(|next| next.grounded)
            .unwrap_or(PlayerState {
                velocity: DVec3::ZERO,
                ..state
            });
    }
    next
}

/// Goes down with the ground if it's at most a step lower and not too steep. Otherwise the player
/// starts to fall.
fn follow_ground(mut state: PlayerState, solids: &impl Solids) -> PlayerState {
    // A little further, to tell ground exactly a step lower from none.
    let reach = -STEP_HEIGHT - VOXEL_METRES / 2.0;
    let down = state.body().sweep(solids, 1, reach);
    let is_step = down < -VOXEL_METRES / 2.0;
    state.grounded = down != reach && !(is_step && state.climbed < 0.0);
    if state.grounded {
        state.feet.y += down;
        if is_step {
            state.climbed = down;
        }
    }
    state
}

/// How far the body gets horizontally, sliding along what's in the way.
fn slide(state: &PlayerState, wanted: DVec3, solids: &impl Solids) -> DVec3 {
    // The main direction first, so that corners feel the same from both sides.
    let axes = if wanted.x.abs() >= wanted.z.abs() {
        [0, 2]
    } else {
        [2, 0]
    };
    let mut moved = DVec3::ZERO;
    for axis in axes {
        moved[axis] = state.moved(moved).body().sweep(solids, axis, wanted[axis]);
    }
    moved
}

/// Moves the player along the ground. Climbs steps in the way, and loses the speed towards walls.
fn slide_or_step_up(state: PlayerState, wanted: DVec3, solids: &impl Solids) -> PlayerState {
    let flat = slide(&state, wanted, solids);
    if flat == wanted {
        return state.moved(flat);
    }
    let up = DVec3::Y * state.body().sweep(solids, 1, STEP_HEIGHT);
    let across = slide(&state.moved(up), wanted, solids);
    if across.length_squared() <= flat.length_squared() {
        let mut stopped = state.moved(flat);
        stop_at_walls(&mut stopped, flat);
        return stopped;
    }
    if state.climbed > 0.0 {
        // Wait for the step, but keep the speed.
        return state.moved(flat);
    }
    let mut next = state.moved(up + across);
    next.feet.y += next.body().sweep(solids, 1, -up.y);
    next.climbed = next.feet.y - state.feet.y;
    stop_at_walls(&mut next, across);
    next
}

/// Loses the speed towards anything that stopped the player.
fn stop_at_walls(state: &mut PlayerState, moved: DVec3) {
    for axis in [0, 2] {
        let speed = moved[axis] / TICK;
        if speed.abs() < state.velocity[axis].abs() - 1e-6 {
            state.velocity[axis] = speed;
        }
    }
}
