//! Saves the components of mods together with the edits, and brings them back.

use super::ServerWorld;
use crate::save::{
    components::{LoadedComponents, SavedTypes},
    format::{ComponentChanges, ComponentValues, SavedEntity},
};
use bevy::{
    ecs::{
        change_detection::Tick,
        entity::{EntityHashMap, EntityHashSet},
    },
    platform::time::Instant,
    prelude::*,
};
use std::{collections::BTreeMap, time::Duration};

/// Time between saving what happened: about what a crash loses.
const SAVE_INTERVAL: Duration = Duration::from_secs(1);

/// Knows what the save has of mods' components, to find out what changed.
#[derive(Resource)]
pub(super) struct ComponentTracker {
    types: SavedTypes,
    /// The entities that have each kind of component in the save, by its id.
    saved: BTreeMap<&'static str, EntityHashSet>,
    /// The number of each entity in the save.
    numbers: EntityHashMap<SavedEntity>,
    /// The number of the next new entity.
    next: SavedEntity,
    /// Changes up to here are saved.
    last: Tick,
}

impl ComponentTracker {
    /// Spawns the entities from a save.
    pub fn spawn(world: &mut World, types: SavedTypes, loaded: LoadedComponents) -> Self {
        let next = loaded.0.keys().next_back().map_or(0, |last| last.0 + 1);
        let mut saved: BTreeMap<_, EntityHashSet> = BTreeMap::new();
        let mut numbers = EntityHashMap::default();

        for (number, components) in loaded.0 {
            let entity = world.spawn_empty().id();
            numbers.insert(entity, number);

            for component in components {
                saved.entry(component.id()).or_default().insert(entity);
                // A mod may already have removed it because of an earlier component.
                if let Ok(mut entity) = world.get_entity_mut(entity) {
                    component.insert_into(&mut entity);
                }
            }
        }

        Self {
            types,
            saved,
            numbers,
            next: SavedEntity(next),
            last: world.increment_change_tick(),
        }
    }

    /// What changed since the last call.
    fn take_changes(&mut self, world: &mut World) -> ComponentChanges {
        let since = self.last;
        self.last = world.increment_change_tick();

        let mut changes = ComponentChanges::new();
        for (&id, saved_type) in &self.types.0 {
            let saved = self.saved.entry(id).or_default();
            let mut values = BTreeMap::new();

            for entity in saved.extract_if(|entity| !(saved_type.is_on)(world, *entity)) {
                values.insert(self.numbers[&entity], None);
            }

            for (entity, bytes) in (saved_type.changed)(world, since, self.last) {
                let number = *self.numbers.entry(entity).or_insert(self.next);
                if number == self.next {
                    self.next.0 += 1;
                }
                saved.insert(entity);
                values.insert(number, Some(bytes));
            }

            if !values.is_empty() {
                let version = saved_type.version();
                changes.insert(id.into(), ComponentValues { version, values });
            }
        }

        self.numbers
            .retain(|entity, _| world.get_entity(*entity).is_ok());
        changes
    }
}

/// Starts saving what happened since the last call, all in one batch.
pub(super) fn save_now(world: &mut World) {
    if !world.resource::<ServerWorld>().is_saved() {
        return;
    }

    let changes = world
        .resource_scope(|world, mut tracker: Mut<ComponentTracker>| tracker.take_changes(world));
    world.resource_mut::<ServerWorld>().save(changes);
}

/// Saves what happened, about once a second. Comes at the end of an update, so that what a mod does
/// in one update is saved together.
pub(super) fn save_regularly(world: &mut World, mut next: Local<Option<Instant>>) {
    let now = Instant::now();
    if next.is_none_or(|next| now >= next) {
        *next = Some(now + SAVE_INTERVAL);
        save_now(world);
    }
}
