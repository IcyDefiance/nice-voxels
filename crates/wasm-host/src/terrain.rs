//! A module as the terrain of a world.

use crate::{
    cache::SharedCache,
    instance::{CallError, Instance, State, UNKNOWN_MATERIAL},
};
use nice_voxels_world::{
    AIR, Chunk, ChunkPos, ChunkSource, Face, FaceMask, MISSING, SourceFailed, Voxel, VoxelPos,
};
use std::{
    cell::RefCell,
    ops::Range,
    sync::{Arc, OnceLock},
};
use thread_local::ThreadLocal;
use wasmtime::InstancePre;

/// The terrain of one world, made by a module.
pub struct WasmTerrain {
    program: InstancePre<State>,
    generator: String,
    seed: u64,
    relief: f32,
    materials: Vec<Voxel>,
    surface: Range<i32>,
    /// One for each thread that asked for something. A thread that ended leaves its instance to a new
    /// one.
    instances: ThreadLocal<RefCell<Option<Instance>>>,
    /// Shared by all instances.
    cache: Arc<SharedCache>,
    failure: OnceLock<SourceFailed>,
}

impl WasmTerrain {
    /// Starts the module. If that doesn't work, [`failure`](ChunkSource::failure) says so.
    pub fn new(
        program: &InstancePre<State>,
        generator: &str,
        seed: u64,
        relief: f32,
        materials: &[Voxel],
    ) -> Self {
        let mut terrain = Self {
            program: program.clone(),
            generator: generator.into(),
            seed,
            relief,
            materials: materials.into(),
            // Until it's known. If starting fails, it stays like this.
            surface: 0..1,
            instances: ThreadLocal::new(),
            cache: Arc::default(),
            failure: OnceLock::new(),
        };

        if let Some(surface) = terrain.ask(Instance::surface_range) {
            terrain.surface = surface;
        }
        terrain
    }

    /// Asks this thread's instance, which is started if there is none. Returns `None` if the module
    /// failed, now or before.
    fn ask<T>(&self, question: impl FnOnce(&mut Instance) -> Result<T, CallError>) -> Option<T> {
        if self.failure.get().is_some() {
            return None;
        }

        let mut slot = self.instances.get_or_default().borrow_mut();
        let answer = match &mut *slot {
            Some(instance) => question(instance),
            None => self.start().and_then(|new| question(slot.insert(new))),
        };

        match answer {
            Ok(answer) => Some(answer),
            Err(error) => {
                // It may be in any state.
                *slot = None;
                // Another thread may have been first, and then its reason is as good.
                let _ = self.failure.set(SourceFailed {
                    generator: self.generator.clone(),
                    reason: error.to_string(),
                });
                None
            }
        }
    }

    fn start(&self) -> Result<Instance, CallError> {
        let cache = self.cache.clone();
        Instance::start(
            &self.program,
            self.seed,
            self.relief,
            &self.materials,
            cache,
        )
    }

    fn is_known(&self, voxel: Voxel) -> bool {
        voxel == AIR || self.materials.contains(&voxel)
    }

    /// Whether there can be anything at this height, in voxels of `level`.
    fn is_above_all(&self, level: u32, y: i32) -> bool {
        let centre = (i64::from(y) << level) + (1 << level >> 1);
        centre >= i64::from(self.surface.end)
    }

    /// What to answer once the module failed.
    fn stand_in(&self, level: u32, y: i32) -> Voxel {
        if self.is_above_all(level, y) {
            AIR
        } else {
            MISSING
        }
    }
}

impl ChunkSource for WasmTerrain {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        if self.is_above_all(level, pos.origin().y) {
            return Chunk::Uniform(AIR);
        }

        let chunk = self.ask(|instance| {
            let chunk = instance.chunk(level, pos)?;
            let is_known = chunk.has_only(|voxel| self.is_known(voxel));
            is_known.then_some(chunk).ok_or(UNKNOWN_MATERIAL)
        });
        chunk.unwrap_or_else(|| Chunk::Uniform(self.stand_in(level, pos.origin().y)))
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        if self.is_above_all(level, pos.origin().y) {
            return FaceMask::EMPTY;
        }

        let mask = self.ask(|instance| instance.face_mask(level, pos, face));
        mask.unwrap_or(FaceMask::FULL)
    }

    fn voxel(&self, level: u32, pos: VoxelPos) -> Voxel {
        if self.is_above_all(level, pos.y) {
            return AIR;
        }

        let voxel = self.ask(|instance| {
            let voxel = instance.voxel(level, pos)?;
            let is_known = self.is_known(voxel);
            is_known.then_some(voxel).ok_or(UNKNOWN_MATERIAL)
        });
        voxel.unwrap_or_else(|| self.stand_in(level, pos.y))
    }

    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        if min.cmpge(max).any() || min.y >= self.surface.end {
            return false;
        }
        // Whoever looks for the ground relies on this, so it doesn't depend on the module.
        if min.y < self.surface.start {
            return true;
        }

        self.ask(|instance| instance.any_solid(min, max))
            .unwrap_or(true)
    }

    fn surface_range(&self) -> Range<i32> {
        self.surface.clone()
    }

    fn failure(&self) -> Option<SourceFailed> {
        self.failure.get().cloned()
    }
}
