//! What mods can save in a world.
//!
//! A mod keeps its things as components on the server's entities. Those that implement
//! [`SavedComponent`] are saved with the world, once its plugin registers them with [`SaveExt`]:
//!
//! ```
//! use bevy::prelude::*;
//! use nice_voxels_multiplayer::{
//!     mods::{NetworkExt, Replicated},
//!     save::components::{SaveExt, SavedComponent},
//! };
//! use nice_voxels_world::{Voxel, VoxelPos};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Component, Serialize, Deserialize)]
//! #[require(Replicated)]
//! pub struct Furnace {
//!     at: VoxelPos,
//!     ore: Voxel,
//!     amount: u32,
//! }
//!
//! impl SavedComponent for Furnace {
//!     const ID: &str = "my_mod:furnace";
//!
//!     fn material_numbers(&mut self) -> Vec<&mut Voxel> {
//!         vec![&mut self.ore]
//!     }
//! }
//!
//! pub fn plugin(app: &mut App) {
//!     app.register_saved::<Furnace>()
//!         .register_replicated::<Furnace>();
//! }
//! ```
//!
//! - **Saving:** every entity on the server that has the component is saved, also while it's
//!   disabled. So are changes to the component, and that it was removed.
//! - **Loading:** the entities are back before `ServerState::Running` starts, so systems in
//!   `OnEnter(ServerState::Running)` can use them.
//! - **All fields are saved,** whatever they hold. `material_numbers` only says which of them are
//!   materials, as [their numbers can change](#mods-that-come-and-go). `#[serde(skip)]` leaves a field
//!   out, and `#[serde(into = "..", try_from = "..")]` saves the component as another type.
//! - **Only registered components come back.** Others can be added with `#[require(..)]`, as
//!   [`Replicated`](crate::mods::Replicated) is here. Without it, clients wouldn't see the furnace
//!   after a restart. Bevy's `Disabled` doesn't come back either, so a disabled entity is enabled
//!   after loading.
//!
//! # What can't be saved
//!
//! - **An [`Entity`],** as it's another one after loading. Refer to things by a position, or by an id
//!   that the mod gives them.
//! - **A resource.** Put the data in a component on an entity of its own.
//! - **A component from Bevy or another library,** such as `Transform`, as Rust only lets a mod
//!   implement [`SavedComponent`] for its own types. Save a component of your own with the position,
//!   and set the `Transform` from it in `OnEnter(ServerState::Running)`.
//! - **Components on a player's entity.** Players aren't recognised when they come back, so the
//!   component would return on an entity without a player.
//! - **Changes that Bevy doesn't notice,** such as those through `bypass_change_detection`, or inside
//!   a `Mutex` or an atomic.
//!
//! [Some types](#types-that-dont-work) don't work either.
//!
//! # Spawning things once
//!
//! If a mod spawns something each time the server starts, and it's also saved, there's one more after
//! every restart. So first check in `OnEnter(ServerState::Running)` whether it was loaded.
//!
//! # While loading
//!
//! The components of one entity are added one after another. That matters for observers, hooks and
//! required components:
//!
//! - **Some components may not be there yet** when an observer or hook runs.
//! - **A required component may have its default value at first.** If a chest requires a store, adding
//!   the chest also adds an empty store. The saved one then replaces it, without another `Add`.
//! - **A required component that was removed comes back,** with its default value.
//! - **If an observer or hook changes a component that came from the save, that isn't saved,** unless
//!   it changes again later. Components that they add are saved.
//!
//! So use `OnEnter(ServerState::Running)` for what reads or changes loaded components. Everything is
//! there by then.
//!
//! # What a crash loses
//!
//! About once a second, at the end of an update, the server takes all edits and changed components
//! together. They go into the journal as one batch, which is later read completely or not at all. A
//! crash loses what came after the last batch: about a second.
//!
//! So a furnace never loses its contents but keeps its blocks, **if the mod changes both in the same
//! update,** before the schedule `Last`.
//!
//! A component that changed is saved whole. If 10,000 machines change all the time, that's a lot of
//! data. Where possible, save when something started instead of how far it is.
//!
//! # Changing the format
//!
//! The bytes don't say which fields they belong to. So after any change to the fields or their types,
//! saved ones are misread. To change them:
//!
//! 1. Keep a copy of the old type.
//! 2. Raise [`SavedComponent::VERSION`].
//! 3. Say how to convert the old type with [`SaveExt::convert_saved`].
//!
//! ```
//! # use bevy::prelude::*;
//! # use nice_voxels_multiplayer::save::components::{SaveExt, SavedComponent};
//! # use nice_voxels_world::Voxel;
//! # use serde::{Deserialize, Serialize};
//! #[derive(Deserialize)]
//! struct LampV1 {
//!     on: bool,
//! }
//!
//! #[derive(Component, Serialize, Deserialize)]
//! struct Lamp {
//!     brightness: f32,
//! }
//!
//! impl SavedComponent for Lamp {
//!     const ID: &str = "my_mod:lamp";
//!     const VERSION: u32 = 2;
//!
//!     fn material_numbers(&mut self) -> Vec<&mut Voxel> {
//!         vec![]
//!     }
//! }
//!
//! # let mut app = App::new();
//! app.register_saved::<Lamp>()
//!     .convert_saved(1, |old: LampV1| Lamp {
//!         brightness: if old.on { 1.0 } else { 0.0 },
//!     });
//! ```
//!
//! Each conversion leads straight to the current version, so they all change when that does. A world
//! with a version that has no conversion can't be opened.
//!
//! A conversion gets material numbers as they were saved, which may mean other materials by now. They
//! change after it. So only pass them on: don't compare them with today's numbers, or add any of
//! those.
//!
//! # Types that don't work
//!
//! **A world can't be opened if one of its components can't be read.** In debug builds, the server
//! checks each component when it saves or converts it, and crashes with its id if it couldn't be
//! loaded. So try out every kind of value in a debug build. But it only notices what can't be read,
//! not what is read as another value. These don't work:
//!
//! - **Some serde attributes:** `flatten`, `untagged`, `tag` and `skip_serializing_if`. The bytes are
//!   in the format of `postcard`, which can't read them.
//! - **`#[serde(skip)]` on a variant of an enum.** The variants after it are read as others. On a field,
//!   it's fine.
//! - **Made-up material numbers,** such as `u16::MAX` for "nothing chosen". Use an `Option<Voxel>`.
//! - **Materials as the keys of a map, or in a set,** as `material_numbers` can't change those. Use a
//!   `Vec<(Voxel, u32)>`, for example. If mods were removed, several entries can have the same
//!   material after loading: the one called "Missing".
//!
//! # Mods that come and go
//!
//! When a world is opened, its data is brought up to date with the mods that are there:
//!
//! - **Components whose mod is gone** are deleted, for good.
//! - **Older versions** are converted.
//! - **Material numbers** are changed together with those in the world. That's what
//!   [`SavedComponent::material_numbers`] is for.
//!
//! The original world is copied to its backups before any of this is written.
//!
//! # Untrusted input
//!
//! Worlds may come from someone else. One is refused if a component can't be read as its type, or if
//! one of its materials isn't in the world's list. Otherwise **any value that the type can hold may
//! be loaded,** and the mod must not panic because of it. As with messages, don't save types that
//! contain themselves, or lists of values that take no bytes.

use super::{
    SaveError,
    format::{ComponentValues, Components, SavedEntity, damaged, from_bytes},
};
use bevy::{
    ecs::{change_detection::Tick, entity::EntityHashSet, resource::IS_RESOURCE},
    prelude::*,
};
use nice_voxels_modding::Registered;
use nice_voxels_world::{AIR, MaterialRegistry, Voxel, is_valid_id};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

/// A component that's saved with the world, with all of its fields.
pub trait SavedComponent: Component + Serialize + DeserializeOwned {
    /// A permanent id, such as `my_mod:furnace`. It must never change.
    const ID: &str;
    /// Has to be raised when the fields or their types change.
    const VERSION: u32 = 1;

    /// The fields that are material numbers, or nothing if there are none. This doesn't decide what's
    /// saved.
    ///
    /// The numbers depend on which mods there are, so the game changes them when it opens a world. One
    /// that's missing here may be another material after that.
    fn material_numbers(&mut self) -> Vec<&mut Voxel>;
}

/// Registering what a mod saves, from its plugin.
pub trait SaveExt {
    /// Saves a component with the world. Call it in a plugin's `build`.
    ///
    /// Doesn't compile if the id is malformed. `cargo check` doesn't notice that, but `cargo build`
    /// does.
    ///
    /// # Panics
    ///
    /// If the id is taken, the component is a resource, or the app is finished already.
    fn register_saved<C: SavedComponent>(&mut self) -> &mut Self;

    /// Says how to convert a component that was saved as an older version. Call it in a plugin's
    /// `build`, after [`register_saved`](Self::register_saved). Keep it for as long as players may
    /// have worlds with that version.
    ///
    /// # Panics
    ///
    /// If the component isn't registered, the version isn't an older one or has a conversion already,
    /// or the app is finished.
    fn convert_saved<Old: DeserializeOwned + 'static, C: SavedComponent>(
        &mut self,
        version: u32,
        convert: fn(Old) -> C,
    ) -> &mut Self;
}

impl SaveExt for App {
    #[track_caller]
    fn register_saved<C: SavedComponent>(&mut self) -> &mut Self {
        const {
            assert!(
                is_valid_id(C::ID),
                "an id needs the form my_mod:my_name, with only lower-case letters, digits and _"
            );
        }

        let id = C::ID;
        assert!(
            !is_resource::<C>(self.world_mut()),
            "\"{id}\" is a resource, which can't be saved; use a component on an entity"
        );

        let replaced = types(self, id).0.insert(id, SavedType::new::<C>());
        assert!(replaced.is_none(), "\"{id}\" is registered twice");

        self
    }

    #[track_caller]
    fn convert_saved<Old: DeserializeOwned + 'static, C: SavedComponent>(
        &mut self,
        version: u32,
        convert: fn(Old) -> C,
    ) -> &mut Self {
        let id = C::ID;
        assert!(
            version < C::VERSION,
            "version {version} of \"{id}\" isn't older than the current one, {}",
            C::VERSION
        );

        let mut types = types(self, id);
        let Some(saved) = types.0.get_mut(id) else {
            panic!("\"{id}\" needs to be registered before its conversions");
        };

        let read: Box<Read> = Box::new(move |bytes| Ok(Box::new(convert(from_bytes(bytes)?))));
        let replaced = saved.readers.insert(version, read);
        assert!(
            replaced.is_none(),
            "version {version} of \"{id}\" is converted twice"
        );

        self
    }
}

/// Whether a component is a resource. Bevy keeps those on entities too, but only one of each. If a
/// plugin adds one before the world is loaded, Bevy drops the one from the save.
fn is_resource<C: Component>(world: &mut World) -> bool {
    let id = world.register_component::<C>();
    let info = world.components().get_info(id);
    info.is_some_and(|info| {
        let mut required = info.required_components().iter_direct_ids();
        required.any(|id| id == IS_RESOURCE)
    })
}

/// Where to register the component called `id`.
#[track_caller]
fn types<'a>(app: &'a mut App, id: &str) -> Mut<'a, SavedTypes> {
    assert!(
        !app.world().contains_resource::<Registered>(),
        "\"{id}\" is registered too late; do it in a plugin's `build`"
    );
    app.world_mut().get_resource_or_init::<SavedTypes>()
}

/// Turns bytes into a component.
type Read = dyn Fn(&[u8]) -> Result<Box<dyn AnyComponent>, SaveError> + Send + Sync;

/// A kind of component that's saved.
pub(crate) struct SavedType {
    version: u32,
    /// By version: the current one, and those that can be converted to it.
    readers: BTreeMap<u32, Box<Read>>,
    /// The bytes of those that changed after the first tick, or aren't on one of the entities. The
    /// second tick is the current one.
    pub changed: fn(&mut World, &EntityHashSet, Tick, Tick) -> Vec<(Entity, Vec<u8>)>,
    /// Whether an entity exists and has one.
    pub is_on: fn(&World, Entity) -> bool,
}

impl SavedType {
    fn new<C: SavedComponent>() -> Self {
        let read: Box<Read> = Box::new(|bytes| Ok(Box::new(from_bytes::<C>(bytes)?)));
        Self {
            version: C::VERSION,
            readers: BTreeMap::from([(C::VERSION, read)]),
            changed: changed::<C>,
            is_on: |world, entity| world.get::<C>(entity).is_some(),
        }
    }

    pub fn version(&self) -> u32 {
        self.version
    }
}

/// See [`SavedType::changed`].
fn changed<C: SavedComponent>(
    world: &mut World,
    saved: &EntityHashSet,
    since: Tick,
    now: Tick,
) -> Vec<(Entity, Vec<u8>)> {
    let mut query = world.query::<(Entity, Ref<C>)>();
    let materials = world.resource::<Registered>().0.materials();

    query
        .iter(world)
        .filter(|(entity, component)| {
            !saved.contains(entity) || component.last_changed().is_newer_than(since, now)
        })
        .map(|(entity, component)| (entity, write(&*component, materials)))
        .collect()
}

/// The bytes of a component. Debug builds also check that they can be loaded.
fn write<C: SavedComponent>(component: &C, materials: &MaterialRegistry) -> Vec<u8> {
    let bytes = postcard::to_stdvec(component)
        .unwrap_or_else(|error| panic!("\"{}\" can't be saved: {error}", C::ID));

    if cfg!(debug_assertions) {
        check_loading::<C>(&bytes, materials);
    }

    bytes
}

/// Panics if the world couldn't be opened with these bytes in it. That's a mistake in the mod, which
/// its author should see before a world is lost.
fn check_loading<C: SavedComponent>(bytes: &[u8], materials: &MaterialRegistry) {
    let Ok(mut component) = from_bytes::<C>(bytes) else {
        panic!(
            "\"{}\" can't be read again after saving it; see the docs of `save::components` for types \
             that don't work",
            C::ID
        );
    };

    for voxel in SavedComponent::material_numbers(&mut component) {
        assert!(
            *voxel == AIR || materials.get(*voxel).is_some(),
            "\"{}\" has the material number {}, which doesn't exist",
            C::ID,
            voxel.number()
        );
    }
}

/// Every kind of component that mods save, by id.
#[derive(Resource, Default)]
pub struct SavedTypes(pub(crate) BTreeMap<&'static str, SavedType>);

impl SavedTypes {
    /// Reads the components in a save. Their materials still have the numbers they were saved with.
    pub(super) fn read(&self, saved: &Components) -> Result<ReadComponents, SaveError> {
        let mut read = ReadComponents::default();

        for (id, ComponentValues { version, values }) in saved {
            let Some(saved_type) = self.0.get(id.as_str()) else {
                read.lost.push(id.clone());
                continue;
            };
            if *version > saved_type.version {
                return Err(SaveError::NewerComponent(id.clone()));
            }
            let Some(read_one) = saved_type.readers.get(version) else {
                return Err(SaveError::OlderComponent(id.clone()));
            };
            read.converted |= *version != saved_type.version;

            for (entity, bytes) in values {
                let component = read_one(bytes)
                    .map_err(|_| damaged(format!("the data of \"{id}\" is unreadable")))?;
                let components = read.components.0.entry(*entity).or_default();
                components.push(component);
            }
        }

        Ok(read)
    }
}

/// The components of a save, and how they differ from it.
#[derive(Default)]
pub(super) struct ReadComponents {
    pub components: LoadedComponents,
    /// The ids of those that no mod registered. They aren't in `components`.
    pub lost: Vec<String>,
    /// Whether any had an older version.
    pub converted: bool,
}

/// Components from a save, by entity.
#[derive(Default)]
pub struct LoadedComponents(pub(crate) BTreeMap<SavedEntity, Vec<Box<dyn AnyComponent>>>);

impl LoadedComponents {
    /// Every material number in them.
    pub(super) fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        let components = self.0.values_mut().flatten();
        components.flat_map(|c| c.material_numbers()).collect()
    }

    /// Turns them into what's stored in a save, once they have today's material numbers.
    pub(super) fn to_saved(&self, materials: &MaterialRegistry) -> Components {
        let mut saved = Components::new();
        for (entity, components) in &self.0 {
            for component in components {
                let stored = saved.entry(component.id().into()).or_default();
                stored.version = component.version();
                stored.values.insert(*entity, component.to_bytes(materials));
            }
        }
        saved
    }
}

/// Any [`SavedComponent`], so that different ones fit in one list. `SavedComponent` itself can't be
/// used with `dyn`, as it has constants and creates values of its own type.
pub(crate) trait AnyComponent: Send + Sync {
    fn id(&self) -> &'static str;
    fn version(&self) -> u32;
    fn material_numbers(&mut self) -> Vec<&mut Voxel>;
    fn to_bytes(&self, materials: &MaterialRegistry) -> Vec<u8>;
    fn insert_into(self: Box<Self>, entity: &mut EntityWorldMut);
}

impl<C: SavedComponent> AnyComponent for C {
    fn id(&self) -> &'static str {
        C::ID
    }

    fn version(&self) -> u32 {
        C::VERSION
    }

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        SavedComponent::material_numbers(self)
    }

    fn to_bytes(&self, materials: &MaterialRegistry) -> Vec<u8> {
        write(self, materials)
    }

    fn insert_into(self: Box<Self>, entity: &mut EntityWorldMut) {
        entity.insert(*self);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
    pub struct Furnace {
        pub ore: Voxel,
        pub amount: u32,
    }

    impl SavedComponent for Furnace {
        const ID: &str = "my_mod:furnace";
        const VERSION: u32 = 2;

        fn material_numbers(&mut self) -> Vec<&mut Voxel> {
            vec![&mut self.ore]
        }
    }

    /// What these mods save.
    pub fn types_of(mods: fn(&mut App)) -> SavedTypes {
        let mut app = App::new();
        mods(&mut app);
        app.world_mut().remove_resource().unwrap_or_default()
    }

    /// Has the [`Furnace`].
    pub fn types() -> SavedTypes {
        types_of(|app| _ = app.register_saved::<Furnace>())
    }

    #[derive(Resource, Serialize, Deserialize)]
    struct NextId(u32);

    impl SavedComponent for NextId {
        const ID: &str = "test:next_id";

        fn material_numbers(&mut self) -> Vec<&mut Voxel> {
            vec![]
        }
    }

    #[test]
    #[should_panic(expected = "\"test:next_id\" is a resource")]
    fn resources_are_refused() {
        App::new().register_saved::<NextId>();
    }

    #[derive(Component, Serialize, Deserialize)]
    struct Lamp(u32);

    impl SavedComponent for Lamp {
        const ID: &str = "test:lamp";
        const VERSION: u32 = 2;

        fn material_numbers(&mut self) -> Vec<&mut Voxel> {
            vec![]
        }
    }

    #[test]
    #[should_panic(expected = "\"test:lamp\" is registered twice")]
    fn ids_are_registered_once() {
        App::new().register_saved::<Lamp>().register_saved::<Lamp>();
    }

    #[test]
    #[should_panic(expected = "version 2 of \"test:lamp\" isn't older")]
    fn only_older_versions_are_converted() {
        App::new()
            .register_saved::<Lamp>()
            .convert_saved(2, |old: u8| Lamp(old.into()));
    }

    #[test]
    #[should_panic(expected = "version 1 of \"test:lamp\" is converted twice")]
    fn versions_are_converted_once() {
        App::new()
            .register_saved::<Lamp>()
            .convert_saved(1, |old: u8| Lamp(old.into()))
            .convert_saved(1, |old: u16| Lamp(old.into()));
    }
}
