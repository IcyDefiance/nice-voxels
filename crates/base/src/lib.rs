//! What basically every game made with Nice Voxels has. Its ids start with `base:`.
//!
//! It's two plugins, [`blocks::plugin`] and [`terrain::plugin`]. The terrain needs the blocks, but
//! not the other way round. Mods can use the materials by id, without depending on this crate.

pub mod blocks;
pub mod terrain;
