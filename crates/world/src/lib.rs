//! The voxel world of Nice Voxels: storage, meshing, editing and player movement.
//!
//! Voxels are 0.25 m. Chunks are 62³ voxels (15.5 m), stored with a per-chunk palette, and
//! meshed with `binary-greedy-meshing`. Distant chunks have larger voxels; see [`LodTree`].
//!
//! An [`EditedWorld`] is terrain generated from a seed, plus the chunks players have edited.
//! Players change it only with [`EditCommand`]s. Saving or sending a world takes only what
//! differs from the generated terrain. Voxels are numbers; [`WorldMaterials`] says what they mean.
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
mod generator;
mod lod;
mod lod_tree;
mod material;
mod mesh;
mod packed;
pub mod player;
mod raycast;
mod replay;
mod source;
mod world;

pub use chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Paletted, Voxel, index};
pub use diff::{ChunkDiff, DiffError};
pub use edit::{EditCommand, EditError, EditOp, EditShape, REACH, WORLD_LIMIT};
pub use edited::{
    ChangedChunk, EditResult, EditedWorld, Overwritten, affected_meshes, all_threads,
};
pub use generator::{Generator, Registry};
pub use lod::downsample;
pub use lod_tree::{Change, LodSettings, LodTree, Node};
pub use material::{
    MAX_ID_BYTES, MAX_MATERIALS, Material, MaterialListError, MaterialRegistry, RegisterError,
    WorldMaterials, is_valid_id,
};
pub use mesh::{ChunkMesher, Quad};
pub use raycast::{Hit, raycast};
pub use replay::{ChunkDiffs, replay};
pub use source::{ChunkSource, FaceMask, border_masks, chunk_face_mask};
pub use world::{ChunkPos, Dirty, FACES, LocalPos, VoxelPos, World, split};
