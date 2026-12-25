//! What a mod for Nice Voxels depends on.
//!
//! A mod is a Bevy plugin compiled into the game. In its `build`, it registers its materials:
//!
//! ```
//! use bevy::prelude::*;
//! use nice_voxels_modding::{Material, RegisterExt};
//!
//! pub fn plugin(app: &mut App) {
//!     app.register_material(Material::new("my_mod:copper_ore", "Copper ore", [184, 115, 51]));
//! }
//! ```
//!
//! The game and its server are separate apps, even when playing alone, and both add every mod. So
//! a mod must not assume that there is a window or anything drawn.

use std::sync::Arc;

use bevy::prelude::*;
pub use nice_voxels_world::{Material, MaterialRegistry};

/// Closes registration once every plugin is built. Every app with mods needs it, before or after
/// them.
pub struct ModdingPlugin;

impl Plugin for ModdingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Registering>();
    }

    fn finish(&self, app: &mut App) {
        let registering = app.world_mut().remove_resource::<Registering>();
        let materials = registering.unwrap_or_default().0;
        app.insert_resource(RegisteredMaterials(Arc::new(materials)));
    }
}

/// The materials so far, while plugins are being built.
#[derive(Resource, Default)]
struct Registering(MaterialRegistry);

/// Every material the mods registered. Exists once the app is finished.
#[derive(Resource, Clone, Debug)]
pub struct RegisteredMaterials(pub Arc<MaterialRegistry>);

/// Registering things from a plugin.
pub trait RegisterExt {
    /// Adds a material. Call it in a plugin's `build`.
    ///
    /// The order decides the numbers in new worlds and the order players see. It doesn't matter for
    /// worlds that exist.
    ///
    /// # Panics
    ///
    /// If the id is malformed or taken, or the app is finished already.
    fn register_material(&mut self, material: Material) -> &mut Self;
}

impl RegisterExt for App {
    #[track_caller]
    fn register_material(&mut self, material: Material) -> &mut Self {
        assert!(
            !self.world().contains_resource::<RegisteredMaterials>(),
            "\"{}\" is registered too late; do it in a plugin's `build`",
            material.id
        );
        let mut registering = self.world_mut().get_resource_or_init::<Registering>();
        if let Err(error) = registering.0.register(material) {
            panic!("can't register a material: {error}");
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use nice_voxels_world::WorldMaterials;

    use super::*;

    fn stone() -> Material {
        Material::new("test:stone", "Stone", [0; 3])
    }

    fn dirt() -> Material {
        Material::new("test:dirt", "Dirt", [0; 3])
    }

    #[test]
    fn mods_can_come_before_and_after() {
        fn stone_mod(app: &mut App) {
            app.register_material(stone());
        }
        fn dirt_mod(app: &mut App) {
            app.register_material(dirt());
        }
        let mut app = App::new();
        app.add_plugins((stone_mod, ModdingPlugin, dirt_mod));
        app.finish();
        let materials = WorldMaterials::new(&app.world().resource::<RegisteredMaterials>().0);
        assert_eq!(materials.get(1), Some(&stone()));
        assert_eq!(materials.get(2), Some(&dirt()));
    }

    #[test]
    #[should_panic(expected = "\"test:stone\" is registered twice")]
    fn ids_are_registered_once() {
        App::new()
            .register_material(stone())
            .register_material(stone());
    }

    #[test]
    #[should_panic(expected = "\"test:stone\" is registered too late")]
    fn registering_ends() {
        let mut app = App::new();
        app.add_plugins(ModdingPlugin);
        app.finish();
        app.register_material(stone());
    }
}
