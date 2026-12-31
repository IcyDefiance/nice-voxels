//! What a mod for Nice Voxels depends on.
//!
//! A mod is a Bevy plugin compiled into the game. In its `build`, it registers its materials and
//! terrain generators:
//!
//! ```
//! use bevy::prelude::*;
//! use nice_voxels_modding::{Material, MaterialId, RegisterExt};
//!
//! pub const COPPER_ORE: MaterialId = MaterialId::new("my_mod:copper_ore");
//!
//! pub fn plugin(app: &mut App) {
//!     app.register_material(Material::new(COPPER_ORE, "Copper ore", [184, 115, 51]));
//! }
//! ```
//!
//! Other mods can depend on this one, and use the constant to refer to its material.
//!
//! The game and its server are separate apps, even when playing alone, and both add every mod. So
//! a mod must not assume that there is a window or anything drawn. Its `build` can't read
//! resources of Bevy's plugins either, as [`registered_by`] runs it without them. Its systems can.

use std::sync::Arc;

use bevy::prelude::*;
pub use nice_voxels_world::{Generator, Material, MaterialId, MaterialRegistry, Registry};

/// Closes registration once every plugin is built. Every app with mods needs it, before or after
/// them.
///
/// # Panics
///
/// In `finish`, if the default generator isn't registered, a generator has a malformed or repeated
/// id or uses a material that isn't registered, or a rename doesn't lead to a registered material.
pub struct ModdingPlugin {
    pub game: Game,
    /// The id of the generator that new worlds use.
    pub default_generator: &'static str,
}

impl Plugin for ModdingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Registering>()
            .insert_resource(self.game.clone());
    }

    fn finish(&self, app: &mut App) {
        let registering = app.world_mut().remove_resource::<Registering>();
        let Registering {
            materials,
            generators,
        } = registering.unwrap_or_default();

        match Registry::new(materials, generators, self.default_generator) {
            Ok(registry) => app.insert_resource(Registered(Arc::new(registry))),
            Err(error) => panic!("can't use what the mods registered: {error}"),
        };
    }
}

/// Which game this is. Clients can only join servers of the same game and version.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct Game {
    /// Never changes, so that clients of another game can be told apart from outdated ones.
    pub name: &'static str,
    /// Has to change whenever the mods do, as nothing else notices most differences between them.
    pub version: &'static str,
}

/// What's registered so far, while plugins are being built.
#[derive(Resource, Default)]
struct Registering {
    materials: MaterialRegistry,
    generators: Vec<Generator>,
}

/// Everything the mods registered. Exists once the app is finished.
#[derive(Resource, Clone, Debug)]
pub struct Registered(pub Arc<Registry>);

/// What these mods register, for when there's no app yet. Builds them in an app of their own, without
/// any of Bevy's plugins.
///
/// # Panics
///
/// If `mods` doesn't include the [`ModdingPlugin`], or that finds a mistake.
pub fn registered_by(mods: fn(&mut App)) -> Arc<Registry> {
    let mut app = App::new();
    app.add_plugins(mods);
    app.finish();

    let registered = app.world().get_resource::<Registered>();
    registered
        .expect("the mods should include the `ModdingPlugin`")
        .0
        .clone()
}

/// Registering things from a plugin.
pub trait RegisterExt {
    /// Adds a material. Call it in a plugin's `build`.
    ///
    /// The order decides the order players see, and the numbers in voxels. Worlds that exist are
    /// adapted when it changes.
    ///
    /// # Panics
    ///
    /// If the id is taken, or the app is finished already.
    fn register_material(&mut self, material: Material) -> &mut Self;

    /// Says that a material's id was `old` before it became `new`. Call it in a plugin's `build`, and
    /// keep it for as long as players may have worlds with the old id: it does nothing in others.
    ///
    /// Worlds then keep the material. Without this, opening a world replaces `old` with a material
    /// called "Missing", for good. It also works for a world that has both.
    ///
    /// ```
    /// # use bevy::prelude::*;
    /// # use nice_voxels_modding::{Material, MaterialId, RegisterExt};
    /// # let mut app = App::new();
    /// const RAW_COPPER: MaterialId = MaterialId::new("my_mod:raw_copper");
    ///
    /// app.register_material(Material::new(RAW_COPPER, "Raw copper", [184, 115, 51]))
    ///     .rename_material("my_mod:copper_ore", RAW_COPPER);
    /// ```
    ///
    /// # Panics
    ///
    /// If `old` is malformed or was renamed before, or the app is finished already. The
    /// [`ModdingPlugin`] checks the rest once every plugin is built.
    fn rename_material(&mut self, old: &str, new: MaterialId) -> &mut Self;

    /// Adds a terrain generator. Call it in a plugin's `build`. The [`ModdingPlugin`] checks it once
    /// every plugin is built, so the materials it uses may come later.
    ///
    /// # Panics
    ///
    /// If the app is finished already.
    fn register_generator(&mut self, generator: Generator) -> &mut Self;
}

impl RegisterExt for App {
    #[track_caller]
    fn register_material(&mut self, material: Material) -> &mut Self {
        if let Err(error) = registering(self, material.id.as_str())
            .materials
            .register(material)
        {
            panic!("can't register a material: {error}");
        }
        self
    }

    #[track_caller]
    fn rename_material(&mut self, old: &str, new: MaterialId) -> &mut Self {
        if let Err(error) = registering(self, old).materials.rename(old, new) {
            panic!("can't rename a material: {error}");
        }
        self
    }

    #[track_caller]
    fn register_generator(&mut self, generator: Generator) -> &mut Self {
        registering(self, generator.id()).generators.push(generator);
        self
    }
}

/// Where to add the thing called `id`.
#[track_caller]
fn registering<'a>(app: &'a mut App, id: &str) -> Mut<'a, Registering> {
    assert!(
        !app.world().contains_resource::<Registered>(),
        "\"{id}\" is registered too late; do it in a plugin's `build`"
    );
    app.world_mut().get_resource_or_init::<Registering>()
}

#[cfg(test)]
mod tests {
    use nice_voxels_world::{Chunk, ChunkPos, ChunkSource, Voxel, VoxelPos};

    use super::*;

    const STONE: MaterialId = MaterialId::new("test:stone");
    const DIRT: MaterialId = MaterialId::new("test:dirt");
    const NOTHING: MaterialId = MaterialId::new("test:nothing");

    fn stone() -> Material {
        Material::new(STONE, "Stone", [0; 3])
    }

    fn dirt() -> Material {
        Material::new(DIRT, "Dirt", [0; 3])
    }

    /// A world of one material.
    struct Solid(Voxel);

    impl ChunkSource for Solid {
        fn chunk(&self, _: u32, _: ChunkPos) -> Chunk {
            Chunk::Uniform(self.0)
        }

        fn voxel(&self, _: u32, _: VoxelPos) -> Voxel {
            self.0
        }

        fn surface_range(&self) -> std::ops::Range<i32> {
            0..1
        }
    }

    fn solid(material: MaterialId) -> Generator {
        Generator::new("test:solid", [material], |_, _, [v]| Solid(v))
    }

    const MODDING: ModdingPlugin = ModdingPlugin {
        game: Game {
            name: "Test",
            version: "1",
        },
        default_generator: "test:solid",
    };

    #[test]
    fn mods_can_come_before_and_after() {
        fn stone_mod(app: &mut App) {
            app.register_material(stone());
            // Its material comes later.
            app.register_generator(solid(DIRT));
        }
        fn dirt_mod(app: &mut App) {
            app.register_material(dirt());
        }

        let registry = registered_by(|app| _ = app.add_plugins((stone_mod, MODDING, dirt_mod)));

        let materials = registry.materials();
        assert_eq!(materials.get(Voxel::from_number(2)), Some(&stone()));
        assert_eq!(materials.get(Voxel::from_number(3)), Some(&dirt()));

        let terrain = registry.default_generator().build(0, 0.0, materials);
        assert_eq!(terrain.voxel(0, IVec3::ZERO), Voxel::from_number(3));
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
        app.add_plugins(MODDING);
        app.register_material(dirt());
        app.register_generator(solid(DIRT));
        app.finish();
        app.register_material(stone());
    }

    #[test]
    #[should_panic(
        expected = "\"test:old\" is renamed to \"test:nothing\", which isn't registered"
    )]
    fn renames_need_a_material() {
        registered_by(|app| {
            app.add_plugins(MODDING);
            app.register_generator(solid(DIRT));
            app.register_material(dirt());
            app.rename_material("test:old", NOTHING);
        });
    }

    #[test]
    #[should_panic(expected = "uses \"test:nothing\", which isn't registered")]
    fn generators_need_their_materials() {
        registered_by(|app| {
            app.add_plugins(MODDING);
            app.register_generator(solid(NOTHING));
        });
    }
}
