//! Plain coloured materials: those of the terrain, and a few for building.

use bevy::prelude::*;
use nice_voxels_modding::{Material, RegisterExt};

/// Makes the materials available.
pub fn plugin(app: &mut App) {
    for material in materials() {
        app.register_material(material);
    }
}

/// The base materials, in the order players see them.
pub fn materials() -> [Material; 8] {
    [
        Material::new("base:stone", "Stone", [122, 122, 128]),
        Material::new("base:dirt", "Dirt", [120, 86, 58]),
        Material::new("base:grass", "Grass", [98, 148, 62]),
        Material::new("base:snow", "Snow", [232, 238, 244]),
        Material::new("base:wood", "Wood", [156, 112, 66]),
        Material::new("base:brick", "Brick", [158, 66, 50]),
        Material::new("base:white", "White", [240, 240, 236]),
        Material::new("base:dark_grey", "Dark grey", [52, 54, 58]),
    ]
}
