//! What a mod that's a wasm module depends on.
//!
//! So far, such a mod is the terrain of a world. It implements [`Terrain`], and passes that to
//! [`terrain!`]:
//!
//! ```
//! use nice_voxels_wasm_guest::{AIR, Terrain, Voxel, VoxelPos, terrain};
//! use std::ops::Range;
//!
//! /// The same material everywhere below zero.
//! struct Flat(Voxel);
//!
//! impl Terrain for Flat {
//!     fn new(_seed: u64, _relief: f32, materials: &[Voxel]) -> Self {
//!         Self(materials[0])
//!     }
//!
//!     fn voxel(&self, _level: u32, pos: VoxelPos) -> Voxel {
//!         if pos.y < 0 { self.0 } else { AIR }
//!     }
//!
//!     fn surface_range(&self) -> Range<i32> {
//!         0..1
//!     }
//! }
//!
//! terrain!(Flat);
//! ```
//!
//! # How the game runs it
//!
//! The game starts the module once on every thread that needs terrain, so there are many copies of a
//! [`Terrain`], and none of them can see the others' memory. The game may start another one at any
//! time. To let all of them use something that takes long to work out, put it in a [`Cache`].
//!
//! A module can only calculate. It has no files, network, clock or random numbers.
//!
//! If a mod panics, takes several seconds to answer or needs too much memory, the game closes the
//! world and tells the player why.
//!
//! # The same everywhere
//!
//! Each player's computer makes its own terrain, so all of them have to make the same. Whatever the
//! module answers may only depend on the question and on what [`Terrain::new`] got: not on earlier
//! questions, for example. Calculations with floats are the same on every computer, as long as you
//! don't look at the bits of a NaN.

mod cache;
#[doc(hidden)]
pub mod exports;
mod terrain;

pub use cache::Cache;
pub use nice_voxels_world::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, ChunkPos, Face, FaceMask, LocalPos, VOXEL_SIZE, VOXEL_SIZE_F32,
    Voxel, VoxelPos, index, local_pos, position,
};
pub use terrain::{Filled, Terrain};
