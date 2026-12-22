//! The world simulation: owns the world, and applies every change to it.
//!
//! Nothing here depends on drawing, so it can later run in a server without graphics. Changes
//! arrive as [`EditRequest`] messages, each carrying an [`EditCommand`], and leave as
//! [`WorldChanged`] messages for whoever shows the world. With networking, clients will send
//! their commands to the server, which runs this same code and sends back what it applied.

use std::{sync::Arc, time::Duration};

use bevy::{platform::time::Instant, prelude::*};
use nice_voxels_world::{EditCommand, EditResult, EditedWorld, Terrain};

use crate::{AppSystems, screens::Screen};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<WorldSettings>()
        .add_message::<EditRequest>()
        .add_message::<WorldChanged>();
    app.add_systems(OnEnter(Screen::Gameplay), create_world);
    app.add_systems(OnExit(Screen::Gameplay), remove_world);
    app.add_systems(
        Update,
        apply_edits
            .in_set(AppSystems::Simulate)
            .run_if(resource_exists::<SimWorld>),
    );
}

/// What the world is generated from.
#[derive(Resource, Clone, Copy, Debug)]
pub struct WorldSettings {
    pub seed: u64,
    /// Metres between the lowest and highest possible ground.
    pub relief: f32,
}

impl Default for WorldSettings {
    fn default() -> Self {
        Self {
            seed: 1,
            relief: 300.0,
        }
    }
}

/// The world being played. Exists only during gameplay.
///
/// Others may read it, for example to draw it or aim at it, but only [`apply_edits`] changes it.
#[derive(Resource, Clone)]
pub struct SimWorld(pub Arc<EditedWorld>);

/// Asks for a change to the world. It may be refused.
#[derive(Message, Clone, Copy, Debug)]
pub struct EditRequest(pub EditCommand);

/// A change that was applied.
#[derive(Message, Clone, Debug)]
pub struct WorldChanged {
    pub result: EditResult,
    /// When it was applied, to measure how long until it's visible.
    pub applied_at: Instant,
    /// How long applying it took.
    pub apply_time: Duration,
}

pub fn create_world(mut commands: Commands, settings: Res<WorldSettings>) {
    let terrain = Terrain::new(settings.seed, settings.relief);
    commands.insert_resource(SimWorld(Arc::new(EditedWorld::new(terrain))));
}

fn remove_world(mut commands: Commands) {
    commands.remove_resource::<SimWorld>();
}

/// The one place the world changes.
fn apply_edits(
    world: Res<SimWorld>,
    mut requests: MessageReader<EditRequest>,
    mut changes: MessageWriter<WorldChanged>,
) {
    for EditRequest(command) in requests.read() {
        if let Err(error) = command.validate() {
            warn!("Refused {command:?}: {error}");
            continue;
        }
        let started = Instant::now();
        let result = world.0.apply(command);
        let apply_time = started.elapsed();
        if !result.is_empty() {
            changes.write(WorldChanged {
                result,
                applied_at: Instant::now(),
                apply_time,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::state::app::StatesPlugin;
    use nice_voxels_world::{ChunkSource, EditOp, EditShape, material};

    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin))
            .init_state::<Screen>()
            .configure_sets(Update, AppSystems::Simulate)
            .add_plugins(plugin);
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Gameplay);
        app.update();
        app
    }

    fn changes(app: &mut App) -> Vec<WorldChanged> {
        let mut messages = app.world_mut().resource_mut::<Messages<WorldChanged>>();
        messages.drain().collect()
    }

    #[test]
    fn edits_go_through_the_command_path() {
        let mut app = app();
        let world = app.world().resource::<SimWorld>().0.clone();
        let terrain = Terrain::new(1, 300.0);
        let above = IVec3::new(3, terrain.height(3, 5) + 10, 5);
        let command = EditCommand {
            shape: EditShape::Block(EditShape::block_of(above)),
            op: EditOp::Place(material::WOOD),
        };
        app.world_mut().write_message(EditRequest(command));
        app.update();
        assert_eq!(world.voxel(0, above), material::WOOD);
        let changed = changes(&mut app);
        assert_eq!(changed.len(), 1);
        assert!(!changed[0].result.is_empty());
    }

    #[test]
    fn invalid_and_empty_edits_change_nothing() {
        let mut app = app();
        let sky = EditShape::Voxel(IVec3::new(0, 100_000, 0));
        for op in [EditOp::Place(0), EditOp::Place(999), EditOp::Remove] {
            app.world_mut()
                .write_message(EditRequest(EditCommand { shape: sky, op }));
        }
        app.update();
        assert!(changes(&mut app).is_empty());
        assert_eq!(app.world().resource::<SimWorld>().0.edited_count(), 0);
    }
}
