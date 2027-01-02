//! Collecting the world while joining, and building it.

use super::{MAX_CLIENT_CHUNKS, WorldSettings};
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use nice_voxels_modding::Generator;
use nice_voxels_world::{
    ChunkDiff, ChunkPos, EditCommand, EditedWorld, MaterialRegistry, Registry,
};
use std::sync::Arc;

/// The most edits a client keeps while joining. With 16 players who all edit as fast as they may,
/// that's 13 minutes of them.
const MAX_JOIN_EDITS: usize = 1 << 18;

/// The world so far, while joining.
pub(super) struct Join {
    pub settings: WorldSettings,
    generator: Generator,
    /// How many chunks the server announced.
    expected: usize,
    chunks: Vec<(ChunkPos, ChunkDiff)>,
    /// Edits made since, to apply on top of the chunks.
    edits: Vec<EditCommand>,
    /// Builds the world, once all chunks are here.
    task: Option<Task<Result<EditedWorld, String>>>,
}

impl Join {
    pub fn new(settings: WorldSettings, generator: Generator, expected: usize) -> Self {
        Self {
            settings,
            generator,
            expected,
            chunks: Vec::new(),
            edits: Vec::new(),
            task: None,
        }
    }

    /// Whether chunks are still missing.
    pub fn is_waiting(&self) -> bool {
        self.task.is_none()
    }

    /// Adds chunks, unless they have unknown materials or there are too many.
    pub fn add_chunks(
        &mut self,
        chunks: Vec<(ChunkPos, ChunkDiff)>,
        materials: &MaterialRegistry,
    ) -> Result<(), &'static str> {
        let is_bad = |(_, diff): &(ChunkPos, ChunkDiff)| diff.validate(materials).is_err();
        if chunks.iter().any(is_bad) {
            return Err("the server sent an impossible chunk");
        }

        self.chunks.extend(chunks);
        if self.chunks.len() > self.expected || self.task.is_some() {
            return Err("the server sent too many chunks");
        }
        Ok(())
    }

    /// Adds a valid edit that isn't in the chunks.
    pub fn add_edit(&mut self, command: EditCommand) -> Result<(), &'static str> {
        if self.edits.len() == MAX_JOIN_EDITS {
            return Err("the server sent too many edits");
        }
        self.edits.push(command);
        Ok(())
    }

    /// Builds the world on other threads once all chunks are here. Returns it when it's done.
    pub fn build(&mut self, registry: &Arc<Registry>) -> Option<Result<EditedWorld, String>> {
        let Some(task) = &mut self.task else {
            if self.chunks.len() == self.expected {
                self.task = Some(self.start_building(registry.clone()));
            }
            return None;
        };

        let world = check_ready(task)?;
        // Only the edits that came while it was being built are left.
        Some(world.and_then(|world| apply_all(world, &self.edits)))
    }

    fn start_building(&mut self, registry: Arc<Registry>) -> Task<Result<EditedWorld, String>> {
        let WorldSettings { seed, relief, .. } = self.settings;
        let generator = self.generator.clone();
        let chunks = std::mem::take(&mut self.chunks);
        let edits = std::mem::take(&mut self.edits);

        AsyncComputeTaskPool::get().spawn(async move {
            let terrain = generator.build(seed, relief, registry.materials());
            let world = EditedWorld::from_diffs(terrain, chunks).map_err(|e| e.to_string())?;
            apply_all(world, &edits)
        })
    }
}

/// Fails if too many chunks are edited then.
fn apply_all(world: EditedWorld, edits: &[EditCommand]) -> Result<EditedWorld, String> {
    for command in edits {
        if !world.has_room_for(command, MAX_CLIENT_CHUNKS) {
            return Err("it's too large".into());
        }
        world.apply(command);
    }
    Ok(world)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PlayerPose;
    use bevy::{math::ivec3, tasks::TaskPool};
    use nice_voxels_modding::{Game, ModdingPlugin, registered_by};
    use nice_voxels_world::{ChunkSource, EditOp, EditShape, Voxel};

    fn registry() -> Arc<Registry> {
        registered_by(|app| {
            app.add_plugins((
                ModdingPlugin {
                    game: Game {
                        name: "Test",
                        version: "1",
                    },
                    default_generator: nice_voxels_base::terrain::HILLS,
                },
                nice_voxels_base::blocks::plugin,
                nice_voxels_base::terrain::plugin,
            ));
        })
    }

    fn join() -> Join {
        let registry = registry();
        let settings = WorldSettings {
            seed: 1,
            relief: 30.0,
            start: PlayerPose::default(),
            flying: true,
        };
        Join::new(settings, registry.default_generator().clone(), 0)
    }

    fn place(x: i32, material: u16) -> EditCommand {
        EditCommand {
            shape: EditShape::Voxel(ivec3(x, 1000, 0)),
            op: EditOp::Place(Voxel::from_number(material)),
        }
    }

    /// The first edit in each place wins, so this also notices a wrong order.
    #[test]
    fn edits_from_before_and_during_building_are_applied_in_order() {
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        let mut join = join();
        for edit in [place(0, 1), place(1, 1)] {
            join.add_edit(edit).unwrap();
        }
        assert!(join.build(&registry()).is_none());
        for edit in [place(1, 2), place(2, 2)] {
            join.add_edit(edit).unwrap();
        }

        let world = loop {
            if let Some(world) = join.build(&registry()) {
                break world.unwrap();
            }
            std::thread::yield_now();
        };
        let materials = [0, 1, 2].map(|x| world.voxel(0, ivec3(x, 1000, 0)).number());
        assert_eq!(materials, [1, 1, 2]);
    }

    #[test]
    fn a_server_cant_fill_the_memory_with_edits() {
        let mut join = join();
        for _ in 0..MAX_JOIN_EDITS {
            join.add_edit(place(0, 1)).unwrap();
        }
        assert!(join.add_edit(place(0, 1)).is_err());
    }

    /// Each edit is in a chunk of its own.
    #[test]
    fn worlds_that_get_too_large_are_refused() {
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        for count in [MAX_CLIENT_CHUNKS, MAX_CLIENT_CHUNKS + 1] {
            let mut join = join();
            for i in 0..count as i32 {
                // Above each other, as working out the ground below takes a while.
                let place = EditCommand {
                    shape: EditShape::Voxel(ivec3(0, 1000 + i * 62, 0)),
                    ..place(0, 1)
                };
                // Without its voxel again, the chunk hardly takes memory.
                let op = EditOp::Remove;
                for edit in [place, EditCommand { op, ..place }] {
                    join.add_edit(edit).unwrap();
                }
            }
            let world = loop {
                if let Some(world) = join.build(&registry()) {
                    break world;
                }
                std::thread::yield_now();
            };
            assert_eq!(world.is_ok(), count == MAX_CLIENT_CHUNKS);
        }
    }
}
