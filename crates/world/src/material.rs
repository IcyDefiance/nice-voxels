//! The placeholder material palette.
//!
//! Terrain uses the first four; the rest are plain colours for building. All are opaque. The
//! renderer gives each a colour; real materials and textures come later.

use crate::chunk::Voxel;

pub const STONE: Voxel = 1;
pub const DIRT: Voxel = 2;
pub const GRASS: Voxel = 3;
pub const SNOW: Voxel = 4;
pub const WOOD: Voxel = 5;
pub const BRICK: Voxel = 6;
pub const WHITE: Voxel = 7;
pub const DARK_GREY: Voxel = 8;

/// Every material a player can place, in the order the number keys pick them.
pub const PLACEABLE: [Voxel; 8] = [STONE, DIRT, GRASS, SNOW, WOOD, BRICK, WHITE, DARK_GREY];

/// A material's display name.
pub fn name(voxel: Voxel) -> &'static str {
    match voxel {
        STONE => "Stone",
        DIRT => "Dirt",
        GRASS => "Grass",
        SNOW => "Snow",
        WOOD => "Wood",
        BRICK => "Brick",
        WHITE => "White",
        DARK_GREY => "Dark grey",
        _ => "Unknown",
    }
}
