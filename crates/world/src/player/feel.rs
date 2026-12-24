//! How the player's body feels: sizes in metres, speeds in m/s, accelerations in m/s².
//!
//! Client and server must agree on these, so raise `PROTOCOL_VERSION` in the multiplayer crate
//! when releasing a change.

/// Ticks a second. Movement always advances by whole ticks, whatever the frame rate.
pub const TICK_RATE: f64 = 60.0;
/// Seconds in a tick.
pub const TICK: f64 = 1.0 / TICK_RATE;

pub const WIDTH: f64 = 0.6;
pub const HEIGHT: f64 = 1.8;
/// From the feet to the eye.
pub const EYE_HEIGHT: f64 = 1.6;
pub const CROUCHED_HEIGHT: f64 = 1.3;
pub const CROUCHED_EYE_HEIGHT: f64 = 1.1;

pub const WALK_SPEED: f64 = 4.5;
pub const SPRINT_SPEED: f64 = 7.0;
pub const CROUCH_SPEED: f64 = 1.8;
/// How quickly the player starts, stops and turns on the ground.
pub const GROUND_ACCELERATION: f64 = 50.0;
/// The same in the air, where there's less control.
pub const AIR_ACCELERATION: f64 = 15.0;

/// How high the feet get. It takes a little more than 1 m to get onto a 1 m block.
pub const JUMP_HEIGHT: f64 = 1.25;
/// Stronger than real gravity, as in most games, so that jumps don't float.
pub const GRAVITY: f64 = 24.0;
/// The fastest fall.
pub const TERMINAL_SPEED: f64 = 60.0;

/// The highest step walked up without jumping, and the deepest one walked down without falling.
pub const STEP_HEIGHT: f64 = 0.5;
/// How fast steps can be taken, up or down. Lets players sprint on stairs of 45 degrees, but slows them on
/// the way up steeper slopes, and makes them fall on the way down.
pub const CLIMB_SPEED: f64 = 8.0;
/// The furthest the view may lag behind the eye while it glides over steps. Players can reach this much
/// further than they should if they cheat, as the server has to allow for it.
pub const VIEW_LAG: f64 = 0.8;

pub const FLY_SPEED: f64 = 20.0;
pub const FAST_FLY_SPEED: f64 = 100.0;
/// The fastest anyone may fly, after changing the speed with the scroll wheel.
pub const MAX_FLY_SPEED: f64 = 2000.0;
