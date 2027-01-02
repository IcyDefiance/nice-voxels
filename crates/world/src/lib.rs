//! The voxel world of Nice Voxels: storage, meshing, editing and player movement.
//!
//! Voxels are 0.25 m. Chunks are 62³ voxels (15.5 m), stored with a per-chunk palette, and
//! meshed with `binary-greedy-meshing`. Distant chunks have larger voxels; see [`LodTree`].
//!
//! An [`EditedWorld`] is terrain generated from a seed, plus the chunks players have edited.
//! Players change it only with [`EditCommand`]s. Saving or sending a world takes only what
//! differs from the generated terrain. Voxels are numbers; a
//! [`MaterialRegistry`] says what they mean.
//!
//! Materials and terrain generators come from the game's plugins, in a [`Registry`].
//!
//! This crate has no Bevy dependency so it builds and benchmarks quickly; see
//! `benches/world.rs` and `examples/report.rs`.

#[cfg(test)]
mod bumps;
mod chunk;
mod diff;
mod edit;
mod edited;
mod face_mask;
mod generator;
mod lod;
mod lod_tree;
mod material;
mod mesh;
mod node;
mod packed;
pub mod player;
mod positions;
mod raycast;
mod replay;
mod source;

pub use chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Paletted, Voxel, index, position};
pub use diff::{ChunkDiff, ChunkDiffs, DiffError};
pub use edit::{EditCommand, EditError, EditOp, EditShape, REACH};
pub use edited::{ChangedChunk, EditResult, EditedWorld, Overwritten, affected_meshes};
pub use face_mask::FaceMask;
pub use generator::{Generator, Registry};
pub use lod_tree::{Change, LodSettings, LodTree};
pub use material::{
    MAX_ID_BYTES, MAX_MATERIALS, MISSING, Material, MaterialId, MaterialRegistry, RegisterError,
    is_valid_id,
};
pub use mesh::{ChunkMesher, Quad};
pub use node::Node;
pub use positions::{
    Axis, ChunkPos, Face, LocalPos, VOXEL_SIZE, VOXEL_SIZE_F32, VoxelPos, WORLD_LIMIT, local_pos,
    split,
};
pub use raycast::{Hit, raycast};
pub use replay::replay;
pub use source::{ChunkSource, border_masks};
