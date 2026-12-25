//! Plain coloured materials: those of the terrain, and a few for building.

use bevy::prelude::*;
use nice_voxels_modding::{Material, RegisterExt};

pub fn plugin(app: &mut App) {
    for material in materials() {
        app.register_material(material);
    }
}

/// The base materials.
///
/// The terrain generator and saved worlds don't use ids yet. Until they do, these must be the first
/// materials registered, and keep their order.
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

#[cfg(test)]
mod tests {
    use nice_voxels_world::{ChunkSource, Terrain, WorldMaterials};

    use super::*;

    /// The terrain generator has these numbers built in for now.
    #[test]
    fn the_terrain_is_made_of_the_right_materials() {
        let mut registry = nice_voxels_modding::MaterialRegistry::default();
        for material in materials() {
            registry.register(material).unwrap();
        }
        let materials = WorldMaterials::new(&registry);
        let terrain = Terrain::new(1, 300.0);
        let id = |x: i32, z: i32, depth: i32| {
            let at = IVec3::new(x, terrain.height(x, z) - depth, z);
            &*materials.get(terrain.voxel(0, at)).unwrap().id
        };
        assert_eq!(id(0, 0, 5), "base:dirt");
        assert_eq!(id(0, 0, 100), "base:stone");
        let columns = (0..400).map(|i| (i * 100, i * 37));
        let (high, low): (Vec<_>, Vec<_>) = columns.partition(|&(x, z)| terrain.height(x, z) > 280);
        assert!(!high.is_empty() && !low.is_empty());
        assert!(high.iter().all(|&(x, z)| id(x, z, 1) == "base:snow"));
        assert!(low.iter().all(|&(x, z)| id(x, z, 1) == "base:grass"));
    }
}
