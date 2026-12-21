//! Voxel storage and meshing for Nice Voxels.
//!
//! Voxels are 0.25 m. Chunks are 62³ voxels (15.5 m), stored with a per-chunk palette, and
//! meshed with `binary-greedy-meshing`. This crate has no Bevy dependency so it builds and
//! benchmarks quickly; see `benches/world.rs` and `examples/report.rs`.

pub mod chunk;
pub mod lod;
pub mod mesh;
mod packed;
pub mod scenes;
pub mod world;

pub use chunk::{AIR, CHUNK_AREA, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index};
pub use lod::downsample;
pub use mesh::{ChunkMesher, Quad, has_no_faces};
pub use scenes::{Scene, material};
pub use world::{BLOCK, ChunkPos, Dirty, VoxelPos, World, split};
