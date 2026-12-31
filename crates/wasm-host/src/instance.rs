//! A running module, and the functions it shares with the game.
//!
//! The module has to export `memory` and the functions in [`Functions`], besides `add_material` and
//! `start`. The game gives it those in [`linker`].
//!
//! Both sides only pass numbers. When the module returns a list, that's the address of the first item
//! in the lower 32 bits, and the number of items in the upper ones.

use crate::{cache::SharedCache, program::TICK};
use nice_voxels_world::{
    CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkPos, Face, FaceMask, Voxel, VoxelPos, WORLD_LIMIT,
};
use std::{ops::Range, sync::Arc, time::Duration};
use thiserror::Error;
use wasmtime::{
    Caller, Engine, Extern, InstancePre, Linker, Memory, Store, StoreLimits, StoreLimitsBuilder,
    Trap, TypedFunc, WasmParams, WasmResults,
};

/// How long a call may take. Usually it's less than a millisecond, but the computer may be busy with
/// something else.
const TIME_LIMIT: Duration = Duration::from_secs(5);
/// How much memory an instance may have.
const MEMORY_LIMIT: usize = 64 << 20;
/// How many items its table may have. Compilers put the functions there that are called through a
/// pointer.
const TABLE_LIMIT: usize = 10_000;
/// How many heights may lie between the lowest and the highest surface, which is 4 km. A world's relief
/// is at most half of that. The game tries one height after another to find the ground.
const MAX_HEIGHTS: i32 = 1 << 14;
/// The longest key in the cache, in bytes.
const MAX_KEY: usize = 1024;
/// How much of a module's own message to show.
const MAX_MESSAGE: usize = 300;

/// Why a call failed. Its text is for the player.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CallError {
    #[error("it took too long")]
    TooSlow,
    /// With the module's own message.
    #[error("{0}")]
    Panicked(String),
    /// It did something that isn't possible.
    #[error("it crashed ({0})")]
    Crashed(String),
    /// It answered with something that makes no sense.
    #[error("it returned {0}")]
    Nonsense(&'static str),
}

impl From<wasmtime::Error> for CallError {
    fn from(error: wasmtime::Error) -> Self {
        if let Some(error) = error.downcast_ref::<CallError>() {
            return error.clone();
        }

        match error.downcast_ref::<Trap>() {
            Some(Trap::Interrupt) => CallError::TooSlow,
            Some(trap) => CallError::Crashed(trap.to_string()),
            None => CallError::Crashed(error.root_cause().to_string()),
        }
    }
}

/// What belongs to an instance, on the game's side.
pub struct State {
    limits: StoreLimits,
    cache: Arc<SharedCache>,
}

/// The functions that the game gives to modules.
pub fn linker(engine: &Engine) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap("nice_voxels", "cache_get", cache_get)?;
    linker.func_wrap("nice_voxels", "cache_put", cache_put)?;
    linker.func_wrap("nice_voxels", "panicked", panicked)?;
    Ok(linker)
}

/// Copies the value under a key into the module, and returns whether there was one of that size.
fn cache_get(
    mut caller: Caller<'_, State>,
    key: u32,
    key_len: u32,
    value: u32,
    value_len: u32,
) -> wasmtime::Result<u32> {
    let memory = memory_of(&mut caller)?;
    let (memory, state) = memory.data_and_store_mut(&mut caller);

    let key = part(memory, key, key_len)?;
    let Some(found) = state.cache.get(key) else {
        return Ok(0);
    };
    let value = checked_range(memory.len(), value, value_len)?;
    if value.len() != found.len() {
        return Ok(0);
    }
    memory[value].copy_from_slice(&found);
    Ok(1)
}

/// Stores a value from the module, unless there is one under this key.
fn cache_put(
    mut caller: Caller<'_, State>,
    key: u32,
    key_len: u32,
    value: u32,
    value_len: u32,
) -> wasmtime::Result<()> {
    let memory = memory_of(&mut caller)?;
    let (memory, state) = memory.data_and_store_mut(&mut caller);

    let (key, value) = (part(memory, key, key_len)?, part(memory, value, value_len)?);
    if key.len() > MAX_KEY {
        return Err(CallError::Panicked("a key in its cache is too long".into()).into());
    }
    state.cache.put(key, value);
    Ok(())
}

/// Stops the module, which panicked with this message.
fn panicked(mut caller: Caller<'_, State>, message: u32, len: u32) -> wasmtime::Result<()> {
    let memory = memory_of(&mut caller)?;
    let message = part(memory.data(&caller), message, len)?;

    // It's shown to the player, so it must fit on the screen. The rest is cut off first, as it may be
    // very long. A character has up to 4 bytes.
    let message = String::from_utf8_lossy(&message[..message.len().min(4 * MAX_MESSAGE)]);
    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let printable = one_line.chars().filter(|c| !c.is_control());
    Err(CallError::Panicked(printable.take(MAX_MESSAGE).collect()).into())
}

fn memory_of(caller: &mut Caller<'_, State>) -> Result<Memory, CallError> {
    let memory = caller.get_export("memory").and_then(Extern::into_memory);
    memory.ok_or(CallError::Nonsense("no memory"))
}

/// Where `len` bytes from `start` are, if they're all inside a memory of this size.
fn checked_range(memory: usize, start: u32, len: u32) -> Result<Range<usize>, CallError> {
    let start = start as usize;
    let end = start.checked_add(len as usize);
    let end = end.filter(|&end| end <= memory);
    Ok(start..end.ok_or(CallError::Nonsense("an address outside of its memory"))?)
}

fn part(memory: &[u8], start: u32, len: u32) -> Result<&[u8], CallError> {
    Ok(&memory[checked_range(memory.len(), start, len)?])
}

/// A LOD level, and a position there.
type At = (u32, i32, i32, i32);

/// What the module can be asked. [`ChunkSource`](nice_voxels_world::ChunkSource) describes the
/// answers.
struct Functions {
    /// Returns the start in the lower 32 bits, and the end in the upper ones.
    surface_range: TypedFunc<(), u64>,
    /// Returns a list of 16-bit numbers: one for each voxel, or a single one if they're all the same.
    chunk: TypedFunc<At, u64>,
    /// Also takes the face's place in [`Face::ALL`]. Returns a list of 64-bit rows.
    face_mask: TypedFunc<(u32, i32, i32, i32, u32), u64>,
    voxel: TypedFunc<At, u32>,
    any_solid: TypedFunc<(i32, i32, i32, i32, i32, i32), u32>,
}

/// A module that's running, for one world.
pub struct Instance {
    store: Store<State>,
    memory: Memory,
    functions: Functions,
}

impl Instance {
    pub fn start(
        program: &InstancePre<State>,
        seed: u64,
        relief: f32,
        materials: &[Voxel],
        cache: Arc<SharedCache>,
    ) -> Result<Self, CallError> {
        // The sizes are for each memory and table, so their number matters too.
        let limits = StoreLimitsBuilder::new()
            .memories(1)
            .memory_size(MEMORY_LIMIT)
            .tables(1)
            .table_elements(TABLE_LIMIT)
            .build();
        let mut store = Store::new(program.module().engine(), State { limits, cache });
        store.limiter(|state| &mut state.limits);
        reset_time(&mut store);

        let instance = program.instantiate(&mut store)?;
        let memory = instance.get_memory(&mut store, "memory");
        let functions = Functions {
            surface_range: instance.get_typed_func(&mut store, "surface_range")?,
            chunk: instance.get_typed_func(&mut store, "chunk")?,
            face_mask: instance.get_typed_func(&mut store, "face_mask")?,
            voxel: instance.get_typed_func(&mut store, "voxel")?,
            any_solid: instance.get_typed_func(&mut store, "any_solid")?,
        };

        let add_material = instance.get_typed_func::<u32, ()>(&mut store, "add_material")?;
        for material in materials {
            add_material.call(&mut store, material.number().into())?;
        }
        let start = instance.get_typed_func::<(u64, f32), ()>(&mut store, "start")?;
        start.call(&mut store, (seed, relief))?;

        Ok(Self {
            store,
            memory: memory.ok_or(CallError::Nonsense("no memory"))?,
            functions,
        })
    }

    /// Calls one of the module's functions, which gets the whole [`TIME_LIMIT`].
    fn call<P: WasmParams, R: WasmResults>(
        &mut self,
        function: impl Fn(&Functions) -> &TypedFunc<P, R>,
        parameters: P,
    ) -> Result<R, CallError> {
        reset_time(&mut self.store);
        Ok(function(&self.functions).call(&mut self.store, parameters)?)
    }

    /// The items of a list that the module returned, where they are in its memory.
    fn list<T: bytemuck::AnyBitPattern>(&self, list: u64) -> Result<&[T], CallError> {
        let bytes = (list >> 32) * size_of::<T>() as u64;
        let bytes = u32::try_from(bytes).map_err(|_| CallError::Nonsense("too long a list"))?;
        let bytes = part(self.memory.data(&self.store), list as u32, bytes)?;
        bytemuck::try_cast_slice(bytes).map_err(|_| CallError::Nonsense("a crooked address"))
    }

    pub fn surface_range(&mut self) -> Result<Range<i32>, CallError> {
        let range = self.call(|f| &f.surface_range, ())?;
        let (start, end) = (range as i32, (range >> 32) as i32);

        let is_possible = start >= -WORLD_LIMIT && end <= WORLD_LIMIT && start < end;
        if !is_possible || end - start > MAX_HEIGHTS {
            return Err(CallError::Nonsense("an impossible range of heights"));
        }
        Ok(start..end)
    }

    /// The chunk at `pos`, whose materials aren't checked yet.
    pub fn chunk(&mut self, level: u32, pos: ChunkPos) -> Result<Chunk, CallError> {
        let numbers = self.call(|f| &f.chunk, (level, pos.x, pos.y, pos.z))?;

        match self.list::<u16>(numbers)? {
            &[number] => Ok(Chunk::Uniform(Voxel::from_number(number))),
            numbers if numbers.len() == CHUNK_VOLUME => Ok(Chunk::from_numbers(numbers)),
            _ => Err(CallError::Nonsense("a chunk of the wrong size")),
        }
    }

    pub fn face_mask(
        &mut self,
        level: u32,
        pos: ChunkPos,
        face: Face,
    ) -> Result<FaceMask, CallError> {
        let parameters = (level, pos.x, pos.y, pos.z, face as u32);
        let rows = self.call(|f| &f.face_mask, parameters)?;

        let rows: Option<[u64; CHUNK_SIZE]> = self.list(rows)?.try_into().ok();
        rows.and_then(FaceMask::from_untrusted_rows)
            .ok_or(CallError::Nonsense("an impossible side of a chunk"))
    }

    /// The voxel at `pos`, whose material isn't checked yet.
    pub fn voxel(&mut self, level: u32, pos: VoxelPos) -> Result<Voxel, CallError> {
        let number = self.call(|f| &f.voxel, (level, pos.x, pos.y, pos.z))?;
        let number = u16::try_from(number).map_err(|_| UNKNOWN_MATERIAL)?;
        Ok(Voxel::from_number(number))
    }

    pub fn any_solid(&mut self, min: VoxelPos, max: VoxelPos) -> Result<bool, CallError> {
        let parameters = (min.x, min.y, min.z, max.x, max.y, max.z);
        Ok(self.call(|f| &f.any_solid, parameters)? != 0)
    }
}

pub const UNKNOWN_MATERIAL: CallError = CallError::Nonsense("a material that isn't its own");

fn reset_time(store: &mut Store<State>) {
    // The first tick may come at once.
    let ticks = TIME_LIMIT.as_millis() / TICK.as_millis() + 1;
    store.set_epoch_deadline(ticks as u64);
}
