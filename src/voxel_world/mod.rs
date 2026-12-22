//! Draws the voxel world around the camera during gameplay.
//!
//! This is only a view of the world: it asks a [`ChunkSource`](nice_voxels_world::ChunkSource)
//! for voxels, and the simulation must never depend on anything in here.

#[cfg(feature = "benchmark")]
pub mod benchmark;
mod chunk_mesh;
mod environment;
mod streaming;

use bevy::prelude::*;

pub use environment::look_around;
pub use streaming::VOXEL_SIZE;

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<VoxelViewSettings>()
        .add_plugins((environment::plugin, streaming::plugin));
}

/// How the world is drawn. Read when gameplay starts. Distances are in metres.
#[derive(Resource, Clone, Copy, Debug)]
pub struct VoxelViewSettings {
    /// The radius drawn at full detail, at least 64. Each coarser LOD level reaches twice as far.
    pub detail_radius: f32,
    /// The radius drawn at all.
    pub view_radius: f32,
    /// How far shadows reach; 0 turns them off.
    pub shadow_distance: f32,
    /// How many bytes of new meshes to send to the GPU each frame. The mesh that crosses the
    /// limit is still sent.
    pub upload_bytes_per_frame: usize,
}

impl Default for VoxelViewSettings {
    fn default() -> Self {
        Self {
            detail_radius: 128.0,
            view_radius: 16_384.0,
            shadow_distance: 300.0,
            upload_bytes_per_frame: 8 * 1024 * 1024,
        }
    }
}
