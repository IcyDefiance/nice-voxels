//! Plain coloured materials: those of the terrain, and a few for building.

use bevy::prelude::*;
use nice_voxels_modding::{Material, MaterialId, RegisterExt};

pub const STONE: MaterialId = MaterialId::new("base:stone");
pub const DIRT: MaterialId = MaterialId::new("base:dirt");
pub const GRASS: MaterialId = MaterialId::new("base:grass");
pub const SNOW: MaterialId = MaterialId::new("base:snow");
pub const WOOD: MaterialId = MaterialId::new("base:wood");
pub const BRICK: MaterialId = MaterialId::new("base:brick");
pub const WHITE: MaterialId = MaterialId::new("base:white");
pub const DARK_GREY: MaterialId = MaterialId::new("base:dark_grey");

/// Makes the materials available.
pub fn plugin(app: &mut App) {
    for material in materials() {
        app.register_material(material);
    }
}

/// The base materials, in the order players see them.
pub fn materials() -> [Material; 8] {
    [
        Material::new(STONE, "Stone", [122, 122, 128]),
        Material::new(DIRT, "Dirt", [120, 86, 58]),
        Material::new(GRASS, "Grass", [98, 148, 62]),
        Material::new(SNOW, "Snow", [232, 238, 244]),
        Material::new(WOOD, "Wood", [156, 112, 66]),
        Material::new(BRICK, "Brick", [158, 66, 50]),
        Material::new(WHITE, "White", [240, 240, 236]),
        Material::new(DARK_GREY, "Dark grey", [52, 54, 58]),
    ]
}
