//! Voxel storage, meshing and editing for Nice Voxels.
//!
//! Voxels are 0.25 m. Chunks are 62³ voxels (15.5 m), stored with a per-chunk palette, and
//! meshed with `binary-greedy-meshing`. Every change to the world is an [`EditCommand`] applied
//! to an [`EditedWorld`]. This crate has no Bevy dependency so it builds and benchmarks quickly;
//! see `benches/world.rs` and `examples/report.rs`.

pub mod chunk;
pub mod diff;
pub mod edit;
pub mod edited;
pub mod lod;
pub mod lod_tree;
pub mod material;
pub mod mesh;
mod packed;
pub mod player;
pub mod raycast;
pub mod replay;
pub mod source;
pub mod terrain;
pub mod world;

pub use chunk::{AIR, CHUNK_AREA, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index};
pub use diff::{ChunkDiff, DiffError};
pub use edit::{EditCommand, EditError, EditOp, EditShape, REACH, WORLD_LIMIT};
pub use edited::{
    ChangedChunk, EditResult, EditedWorld, Overwritten, affected_meshes, all_threads,
};
pub use lod::downsample;
pub use lod_tree::{Change, LodSettings, LodTree, Node};
pub use mesh::{ChunkMesher, Quad, has_no_faces};
pub use raycast::{Hit, raycast};
pub use replay::{ChunkDiffs, replay};
pub use source::{ChunkSource, FaceMask, border_masks};
pub use terrain::{TERRAIN_FINGERPRINT, Terrain};
pub use world::{BLOCK, ChunkPos, Dirty, FACES, LocalPos, VoxelPos, World, split};
