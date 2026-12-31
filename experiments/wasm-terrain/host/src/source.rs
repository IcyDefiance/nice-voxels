//! Three ways for the game to use a wasm module as its terrain.
//!
//! - [`Direct`] passes every question on to the module, which keeps height maps for itself. Each
//!   thread has an instance of its own, so they can't share them.
//! - [`Columns`] keeps the height maps in the game, where all threads share them, and hands them to
//!   the module when it needs one. The module keeps nothing.
//! - [`Chunks`] only ever asks for whole chunks, keeps them, and answers everything else from those.

use std::cell::RefCell;
use std::hash::Hash;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use nice_voxels_world::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, Face, FaceMask, Voxel, VoxelPos,
    split,
};
use rustc_hash::FxHashMap;

use crate::module::{Mod, Program};

/// Height maps to keep in each half of the cache, like the native terrain.
const COLUMNS_KEPT: usize = 2048;
/// Chunks to keep in each half of the cache: about 125 MB in all.
const CHUNKS_KEPT: usize = 1024;

/// An instance for each thread.
pub struct Instances(Vec<Mutex<Mod>>);

impl Instances {
    pub fn new(program: &Program, count: usize, seed: u64, relief: f32, m: [Voxel; 4]) -> Self {
        let start = |_| Mutex::new(program.start(seed, relief, m).unwrap());
        Self((0..count).map(start).collect())
    }

    /// The one of this thread, so nobody else is waiting for it.
    fn get(&self) -> MutexGuard<'_, Mod> {
        let thread = rayon::current_thread_index().unwrap_or(0);
        self.0[thread].lock().unwrap()
    }

    pub fn memory_bytes(&self) -> usize {
        self.0
            .iter()
            .map(|m| m.lock().unwrap().memory_bytes())
            .sum()
    }
}

/// Values used recently. Drops the older half when it's full, as the native terrain does.
struct Cache<K, V> {
    size: usize,
    halves: RwLock<[FxHashMap<K, Arc<V>>; 2]>,
}

impl<K: Copy + Eq + Hash, V> Cache<K, V> {
    fn new(size: usize) -> Self {
        let halves = RwLock::default();
        Self { size, halves }
    }

    fn get(&self, key: K, make: impl FnOnce() -> V) -> Arc<V> {
        {
            let [new, old] = &*self.halves.read().unwrap();
            if let Some(value) = new.get(&key).or_else(|| old.get(&key)) {
                return value.clone();
            }
        }
        let value = Arc::new(make());
        let [new, old] = &mut *self.halves.write().unwrap();
        if new.len() >= self.size {
            *old = std::mem::take(new);
        }
        new.insert(key, value.clone());
        value
    }
}

/// The native terrain, but keeping its buffer of voxels between chunks, as the module does. The
/// game's version asks the system for new memory each time, which is slow by itself.
pub struct Reusing(pub hills::Hills);

impl ChunkSource for Reusing {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        thread_local! {
            static VOXELS: RefCell<Vec<Voxel>> = RefCell::new(vec![AIR; CHUNK_VOLUME]);
        }
        VOXELS.with_borrow_mut(|voxels| match self.0.fill(level, pos, voxels) {
            Some(voxel) => Chunk::Uniform(voxel),
            None => Chunk::from_dense(voxels),
        })
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        self.0.face_mask(level, pos, face)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        self.0.voxel(level, p)
    }

    fn surface_range(&self) -> Range<i32> {
        self.0.surface_range()
    }
}

pub struct Direct {
    pub instances: Instances,
    pub surface: Range<i32>,
}

impl ChunkSource for Direct {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        self.instances.get().chunk(level, pos)
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        self.instances.get().face_mask(level, pos, face as u32)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        self.instances.get().voxel(level, p.x, p.y, p.z)
    }

    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        self.instances.get().any_solid(min, max)
    }

    fn surface_range(&self) -> Range<i32> {
        self.surface.clone()
    }
}

pub struct Columns {
    pub instances: Instances,
    pub surface: Range<i32>,
    columns: Cache<(u32, i32, i32), Box<[u8]>>,
}

impl Columns {
    pub fn new(instances: Instances, surface: Range<i32>) -> Self {
        Self {
            instances,
            surface,
            columns: Cache::new(COLUMNS_KEPT),
        }
    }

    /// The instance of this thread, with the heights that a chunk needs in place.
    fn with_column(&self, level: u32, pos: ChunkPos) -> MutexGuard<'_, Mod> {
        let mut instance = self.instances.get();
        let make = || instance.column(level, pos.x, pos.z);
        let column = self.columns.get((level, pos.x, pos.z), make);
        instance.put_column(&column);
        instance
    }
}

impl ChunkSource for Columns {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        self.with_column(level, pos).chunk_from_column(level, pos.y)
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        self.with_column(level, pos)
            .face_mask_from_column(level, pos.y, face as u32)
    }

    fn voxel(&self, _: u32, _: VoxelPos) -> Voxel {
        unimplemented!("not part of the comparison")
    }

    fn surface_range(&self) -> Range<i32> {
        self.surface.clone()
    }
}

pub struct Chunks<S> {
    pub inner: S,
    chunks: Cache<(u32, ChunkPos), Chunk>,
}

impl<S: ChunkSource> Chunks<S> {
    pub fn new(inner: S) -> Self {
        let chunks = Cache::new(CHUNKS_KEPT);
        Self { inner, chunks }
    }

    fn get(&self, level: u32, pos: ChunkPos) -> Arc<Chunk> {
        self.chunks
            .get((level, pos), || self.inner.chunk(level, pos))
    }
}

impl<S: ChunkSource> ChunkSource for Chunks<S> {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        (*self.get(level, pos)).clone()
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        self.get(level, pos).face_mask(face)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        let (pos, local) = split(p);
        self.get(level, pos).get(local)
    }

    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        let size = CHUNK_SIZE as i32;
        let chunks = |min: i32, max: i32| min.div_euclid(size)..=(max - 1).div_euclid(size);
        chunks(min.x, max.x).any(|x| {
            chunks(min.y, max.y).any(|y| {
                chunks(min.z, max.z).any(|z| {
                    let pos = ChunkPos::new(x, y, z);
                    let chunk = self.get(0, pos);
                    if let Chunk::Uniform(voxel) = *chunk {
                        return voxel != AIR;
                    }
                    let from = min.max(pos.origin()) - pos.origin();
                    let to = max.min(pos.origin() + size) - pos.origin();
                    (from.y..to.y).any(|y| {
                        (from.x..to.x).any(|x| {
                            (from.z..to.z).any(|z| {
                                let local = glam::ivec3(x, y, z).as_usizevec3();
                                chunk.get(local) != AIR
                            })
                        })
                    })
                })
            })
        })
    }

    fn surface_range(&self) -> Range<i32> {
        self.inner.surface_range()
    }
}
