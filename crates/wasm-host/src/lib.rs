//! Runs mods that are wasm modules.
//!
//! [`Program`] is a module that's compiled and ready to run, and [`Program::generator`] makes its
//! terrain available to the game. `nice-voxels-wasm-guest` is the other side, which mods are written
//! with. The two agree on the functions listed in `instance.rs`.
//!
//! # What a module can do
//!
//! Nobody has to trust a module. It only reaches its own memory and the few functions that the game
//! gives it, which are those of the [cache](#sharing-between-threads) and one to report a panic.
//! Besides that:
//!
//! - **Time:** a call that takes longer than a few seconds is stopped. Compiled modules check a
//!   counter in every loop and function, and a thread here raises it many times a second. Stopping
//!   happens at a slightly different moment each time, so it's always an error, never a result.
//! - **Memory:** each instance may only have so much, but there's one for each thread and world.
//! - **Answers** are checked: the materials of voxels, the length of lists, and that they're inside
//!   the module's memory.
//!
//! Its answers can still be wrong. But whoever looks for the ground relies on the
//! [`surface_range`](nice_voxels_world::ChunkSource::surface_range), so that can't be huge, and some
//! questions about what's outside of it never reach the module. Voxels, and chunks that are entirely
//! above it, are air there. And `any_solid` always finds something below it.
//!
//! One thing isn't covered yet: the time limit is for a single call. A module that takes seconds for
//! every voxel can keep the game waiting for hours, as finding the ground takes many calls.
//!
//! # Sharing between threads
//!
//! Every thread that asks for terrain gets a running instance of the module to itself. Instances
//! can't see each other's memory, so without more, each would work out the same height maps, for
//! example. Therefore the game keeps such things for them, in a cache for each world (`cache.rs`).
//! What's in there never changes, so instances need no locks.
//!
//! # When a module fails
//!
//! A [`ChunkSource`](nice_voxels_world::ChunkSource) always has to answer. After any error, the
//! terrain throws the instance away, never calls the module again, and answers that there's solid
//! ground everywhere. [`failure`](nice_voxels_world::ChunkSource::failure) then says why. The server
//! and the client look at that in every update, and close the world. The server saves no edits that
//! were made since.

mod cache;
mod instance;
mod program;
mod terrain;
#[cfg(test)]
mod tests;

pub use program::{LoadError, Program};
