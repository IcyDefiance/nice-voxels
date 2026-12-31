//! The hills as a plain wasm module, which the host calls through numbers and shared memory.
//!
//! Functions that give the host a list return where it is: the address in the lower 32 bits, and
//! the number of items in the upper ones. It stays valid until the next call.

use std::cell::RefCell;

use glam::ivec3;
use hills::{COLUMN_LEN, Hills};
use nice_voxels_world::{AIR, CHUNK_VOLUME, ChunkPos, ChunkSource, Face, FaceMask, Voxel};

struct State {
    hills: Hills,
    voxels: Vec<Voxel>,
    runs: Vec<u32>,
    bytes: Vec<u8>,
    mask: FaceMask,
    /// Heights that the host keeps, and hands back when they're needed.
    column: Box<[i32; COLUMN_LEN]>,
}

impl State {
    /// A chunk's voxels, or just one if they're all the same.
    fn fill(&mut self, level: u32, pos: ChunkPos) -> &[Voxel] {
        let uniform = self.hills.fill(level, pos, &mut self.voxels);
        self.filled(uniform)
    }

    fn filled(&mut self, uniform: Option<Voxel>) -> &[Voxel] {
        match uniform {
            Some(voxel) => {
                self.voxels[0] = voxel;
                &self.voxels[..1]
            }
            None => &self.voxels,
        }
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T>(run: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(|state| run(state.as_mut().expect("the host calls `start` first")))
}

fn list<T>(items: &[T]) -> u64 {
    items.as_ptr() as u64 | (items.len() as u64) << 32
}

#[unsafe(no_mangle)]
extern "C" fn start(seed: u64, relief: f32, stone: u32, dirt: u32, grass: u32, snow: u32) {
    let materials = [stone, dirt, grass, snow].map(|number| Voxel::from_number(number as u16));

    let state = State {
        hills: Hills::new(seed, relief, materials),
        voxels: vec![AIR; CHUNK_VOLUME],
        runs: Vec::new(),
        bytes: Vec::new(),
        mask: FaceMask::EMPTY,
        column: Box::new([0; COLUMN_LEN]),
    };
    STATE.set(Some(state));
}

#[unsafe(no_mangle)]
extern "C" fn nothing() {}

/// The voxels as 16-bit numbers.
#[unsafe(no_mangle)]
extern "C" fn chunk_dense(level: u32, x: i32, y: i32, z: i32) -> u64 {
    with(|state| list(state.fill(level, ChunkPos::new(x, y, z))))
}

/// The voxels as runs of the same material: 18 bits of length, then 14 of material.
#[unsafe(no_mangle)]
extern "C" fn chunk_runs(level: u32, x: i32, y: i32, z: i32) -> u64 {
    with(|state| {
        let mut runs = std::mem::take(&mut state.runs);
        runs.clear();
        let voxels = state.fill(level, ChunkPos::new(x, y, z));
        if let [voxel] = voxels {
            runs.push((CHUNK_VOLUME as u32) << 14 | u32::from(voxel.number()));
        } else {
            let run = |run: &[Voxel]| (run.len() as u32) << 14 | u32::from(run[0].number());
            runs.extend(voxels.chunk_by(|a, b| a == b).map(run));
        }
        state.runs = runs;
        list(&state.runs)
    })
}

/// The chunk as the game stores it, made by the unchanged `Hills::chunk`.
#[unsafe(no_mangle)]
extern "C" fn chunk_palette(level: u32, x: i32, y: i32, z: i32) -> u64 {
    with(|state| {
        state.bytes = state.hills.chunk(level, ChunkPos::new(x, y, z)).to_bytes();
        list(&state.bytes)
    })
}

#[unsafe(no_mangle)]
extern "C" fn voxel(level: u32, x: i32, y: i32, z: i32) -> u32 {
    with(|state| state.hills.voxel(level, ivec3(x, y, z)).number().into())
}

#[unsafe(no_mangle)]
extern "C" fn any_solid(x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) -> u32 {
    let (min, max) = (ivec3(x0, y0, z0), ivec3(x1, y1, z1));
    with(|state| state.hills.any_solid(min, max).into())
}

#[unsafe(no_mangle)]
extern "C" fn face_mask(level: u32, x: i32, y: i32, z: i32, face: u32) -> u64 {
    with(|state| {
        let pos = ChunkPos::new(x, y, z);
        state.mask = state.hills.face_mask(level, pos, Face::ALL[face as usize]);
        &raw const state.mask as u64
    })
}

/// Works out the heights of a column of chunks, for the host to keep. They're also in place for
/// the functions below.
#[unsafe(no_mangle)]
extern "C" fn column(level: u32, x: i32, z: i32) -> u64 {
    with(|state| {
        *state.column = state.hills.heights(level, x, z);
        list(&*state.column)
    })
}

/// Where the host puts the heights of a column before calling the functions below.
#[unsafe(no_mangle)]
extern "C" fn column_buffer() -> u64 {
    with(|state| list(&*state.column))
}

#[unsafe(no_mangle)]
extern "C" fn chunk_from_column(level: u32, y: i32) -> u64 {
    with(|state| {
        let uniform = state
            .hills
            .fill_from(level, y, &state.column, &mut state.voxels);
        list(state.filled(uniform))
    })
}

#[unsafe(no_mangle)]
extern "C" fn face_mask_from_column(level: u32, y: i32, face: u32) -> u64 {
    with(|state| {
        let face = Face::ALL[face as usize];
        state.mask = state.hills.face_mask_from(level, y, face, &state.column);
        &raw const state.mask as u64
    })
}

/// A mod that never returns.
#[unsafe(no_mangle)]
extern "C" fn hang() {
    let mut number = 1_u32;
    loop {
        number = std::hint::black_box(number.wrapping_mul(3));
    }
}

/// A mod that takes all the memory it can get, 1 MiB at a time. Returns how many it got.
#[unsafe(no_mangle)]
extern "C" fn hog() -> u32 {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    loop {
        let mut block = Vec::new();
        if block.try_reserve_exact(1 << 20).is_err() {
            return blocks.len() as u32;
        }
        block.resize(1 << 20, 1);
        blocks.push(block);
    }
}
