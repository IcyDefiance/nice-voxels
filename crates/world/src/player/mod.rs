//! The player's body: how it walks, falls and collides with voxels.
//!
//! A player is an upright [box](Body). In each tick, [`step`] does this:
//!
//! 1. If the body is inside something solid, it's moved to a [free place](free_spot).
//! 2. The input changes the speed, and may start a jump.
//! 3. On the ground, the player follows it up and down low steps. In the air, they fall.
//!
//! The body moves along one axis at a time, up to the first solid voxel. So players slide along
//! walls, and can't pass through thin ones at any speed. Flying players pass through everything.
//!
//! [`step`] is a plain function without Bevy, so that the client can run it at once and the server
//! can run it again with the same result. Positions and speeds are `f64`, and it uses only basic
//! operations and `sqrt`, which give the same result on every machine.
//!
//! [`feel`] holds every value worth tuning.

mod collision;
pub mod feel;
mod place;
mod walk;

pub use collision::{Body, Solids};
pub use place::{free_spot, spawn_point};
pub use walk::{PlayerInput, PlayerState, WalkInput, eye_height, step};

#[cfg(test)]
mod tests;
