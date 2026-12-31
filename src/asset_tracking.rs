//! Loads assets whose handles are kept in a resource. The resource is only inserted once they're
//! loaded, so that whoever uses it doesn't have to wait for them.

use bevy::{asset::RecursiveDependencyLoadState, prelude::*};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<LoadingResources>();
    app.add_systems(PreUpdate, insert_loaded_resources);
}

pub trait LoadResource {
    /// Starts loading the assets in this resource: its fields marked with `#[dependency]`. If one
    /// of them can't be loaded, the resource is never inserted.
    fn load_resource<T: Resource + Asset + Clone + FromWorld>(&mut self) -> &mut Self;
}

impl LoadResource for App {
    fn load_resource<T: Resource + Asset + Clone + FromWorld>(&mut self) -> &mut Self {
        self.init_asset::<T>();
        let world = self.world_mut();
        let value = T::from_world(world);
        // Bevy keeps track of what an asset depends on, so the resource is one for as long as it
        // loads.
        let handle = world.resource::<AssetServer>().add(value);
        let mut loading = world.resource_mut::<LoadingResources>();
        loading.0.push((handle.untyped(), insert::<T>));
        self
    }
}

fn insert<T: Resource + Asset + Clone>(world: &mut World, handle: &UntypedHandle) {
    let assets = world.resource::<Assets<T>>();
    if let Some(value) = assets.get(handle.id().typed::<T>()) {
        world.insert_resource(value.clone());
    }
}

/// The resources whose assets are still loading, and how to insert each.
#[derive(Resource, Default)]
pub struct LoadingResources(Vec<(UntypedHandle, fn(&mut World, &UntypedHandle))>);

impl LoadingResources {
    /// Whether nothing is loading any more. Some of it may have failed.
    pub fn is_done(&self) -> bool {
        self.0.is_empty()
    }
}

fn insert_loaded_resources(world: &mut World) {
    let loading = std::mem::take(&mut world.resource_mut::<LoadingResources>().0);
    let mut still_loading = Vec::new();
    for (handle, insert) in loading {
        let state = world
            .resource::<AssetServer>()
            .recursive_dependency_load_state(&handle);
        match state {
            RecursiveDependencyLoadState::Loaded => insert(world, &handle),
            // Bevy has already logged why.
            RecursiveDependencyLoadState::Failed(_) => {}
            _ => still_loading.push((handle, insert)),
        }
    }
    world.resource_mut::<LoadingResources>().0 = still_loading;
}

/// Loads assets in tests. Doesn't watch for changes, as Bevy would watch every folder in the
/// repository for each test, and the system only allows so many.
#[cfg(test)]
pub fn test_assets() -> AssetPlugin {
    AssetPlugin {
        watch_for_changes_override: Some(false),
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use bevy::audio::AudioLoader;

    use super::*;
    use crate::session::update_until;

    #[derive(Resource)]
    struct File(&'static str);

    #[derive(Resource, Asset, Clone, TypePath)]
    struct Sound(#[dependency] Handle<AudioSource>);

    impl FromWorld for Sound {
        fn from_world(world: &mut World) -> Self {
            let file = format!("audio/sound_effects/{}", world.resource::<File>().0);
            Self(world.resource::<AssetServer>().load(file))
        }
    }

    #[test]
    fn missing_files_dont_keep_anyone_waiting() {
        for (file, exists) in [("button_click.ogg", true), ("missing.ogg", false)] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, test_assets(), plugin))
                .init_asset::<AudioSource>()
                .init_asset_loader::<AudioLoader>()
                .insert_resource(File(file))
                .load_resource::<Sound>();
            assert!(!app.world().resource::<LoadingResources>().is_done());

            update_until(&mut app, |app| {
                app.world().resource::<LoadingResources>().is_done()
            });
            assert_eq!(app.world().contains_resource::<Sound>(), exists, "{file}");
            // It stays loaded.
            app.update();
            if let Some(sound) = app.world().get_resource::<Sound>() {
                let sounds = app.world().resource::<Assets<AudioSource>>();
                assert!(sounds.contains(&sound.0));
            }
        }
    }
}
