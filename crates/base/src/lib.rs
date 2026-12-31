//! What basically every game made with Nice Voxels has. Its ids start with `base:`.
//!
//! It's two plugins, [`blocks::plugin`] and [`terrain::plugin`]. The terrain needs the blocks, but
//! not the other way round. Mods that use the materials
//! depend on this crate, for the constants with their ids.

pub mod blocks;
pub mod terrain;
