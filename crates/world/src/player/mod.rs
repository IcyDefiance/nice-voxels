//! The player's body: how it walks, falls and collides with voxels.
//!
//! [`step`] moves a player by one tick. It's a plain function without Bevy, so that the client can
//! run it at once and the server can run it again with the same result. Everything uses `f64`
//! and only basic operations and `sqrt`, which give the same result on every machine.
//!
//! [`feel`] holds every value worth tuning.

mod collision;
pub mod feel;
mod place;
mod walk;

pub use collision::{Body, Solids, VOXEL_METRES};
pub use place::{free_spot, spawn_point};
pub use walk::{PlayerInput, PlayerState, WalkInput, eye_height, step};

#[cfg(test)]
mod tests;
