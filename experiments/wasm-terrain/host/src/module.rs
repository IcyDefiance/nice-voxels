//! Running the hills as a plain wasm module.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::{array, fs, thread};

use bytemuck::TransparentWrapper;
use nice_voxels_world::{CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkPos, FaceMask, Voxel};
use wasmtime::{
    Config, Engine, InstanceAllocationStrategy, InstancePre, Linker, Memory, Module,
    PoolingAllocationConfig, Result, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};

/// More than any call here needs, as running out would be an error.
const FUEL: u64 = 10_000_000_000;
/// How often a running mod checks the time, with epochs.
pub const TICK: Duration = Duration::from_millis(1);
/// How many ticks a call may take.
const TICKS: u64 = 1000;

/// How to run the module.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    pub simd: bool,
    pub fuel: bool,
    pub epochs: bool,
    pub memory_limit: Option<usize>,
    /// Make invalid float results the same on every kind of processor.
    pub same_nans: bool,
    /// Keep the memory of old instances ready for new ones.
    pub pooling: bool,
}

/// The module, compiled and ready to be started.
#[derive(Clone)]
pub struct Program {
    setup: Setup,
    instance: Arc<InstancePre<StoreLimits>>,
}

pub fn read(name: &str) -> Vec<u8> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/modules");
    fs::read(folder.join(name)).expect("run `build.sh` first")
}

impl Program {
    pub fn new(setup: Setup) -> Result<Self> {
        let mut config = Config::new();
        config.consume_fuel(setup.fuel);
        config.epoch_interruption(setup.epochs);
        // Its results depend on the processor, so clients could get other terrain than the server.
        config.wasm_relaxed_simd(false);
        config.cranelift_nan_canonicalization(setup.same_nans);
        if setup.pooling {
            let pool = PoolingAllocationConfig::new();
            config.allocation_strategy(InstanceAllocationStrategy::Pooling(pool));
        }
        let engine = Engine::new(&config)?;

        if setup.epochs {
            let engine = engine.weak();
            thread::spawn(move || {
                while let Some(engine) = engine.upgrade() {
                    engine.increment_epoch();
                    thread::sleep(TICK);
                }
            });
        }

        let name = if setup.simd {
            "simd.wasm"
        } else {
            "plain.wasm"
        };
        let module = Module::new(&engine, read(name))?;
        // The module gets no functions at all from the game.
        let instance = Linker::new(&engine).instantiate_pre(&module)?;

        Ok(Self {
            setup,
            instance: Arc::new(instance),
        })
    }

    pub fn start(&self, seed: u64, relief: f32, materials: [Voxel; 4]) -> Result<Mod> {
        let mut limits = StoreLimitsBuilder::new();
        if let Some(bytes) = self.setup.memory_limit {
            limits = limits.memory_size(bytes);
        }
        let mut store = Store::new(self.instance.module().engine(), limits.build());
        if self.setup.memory_limit.is_some() {
            store.limiter(|limits| limits);
        }
        if self.setup.fuel {
            store.set_fuel(FUEL)?;
        }
        if self.setup.epochs {
            store.set_epoch_deadline(TICKS);
        }

        let instance = self.instance.instantiate(&mut store)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .expect("the module has a memory");
        macro_rules! function {
            ($name:literal) => {
                instance.get_typed_func(&mut store, $name)?
            };
        }
        let functions = Functions {
            nothing: function!("nothing"),
            chunk_dense: function!("chunk_dense"),
            chunk_runs: function!("chunk_runs"),
            chunk_palette: function!("chunk_palette"),
            voxel: function!("voxel"),
            any_solid: function!("any_solid"),
            face_mask: function!("face_mask"),
            column: function!("column"),
            chunk_from_column: function!("chunk_from_column"),
            face_mask_from_column: function!("face_mask_from_column"),
            hang: function!("hang"),
            hog: function!("hog"),
        };
        let start =
            instance.get_typed_func::<(u64, f32, u32, u32, u32, u32), ()>(&mut store, "start")?;
        let [stone, dirt, grass, snow] = materials.map(|voxel| u32::from(voxel.number()));
        start.call(&mut store, (seed, relief, stone, dirt, grass, snow))?;
        let column_buffer = instance.get_typed_func::<(), u64>(&mut store, "column_buffer")?;
        let column_at = column_buffer.call(&mut store, ())? as u32 as usize;

        Ok(Mod {
            setup: self.setup,
            store,
            memory,
            functions,
            column_at,
            last_material: materials.map(Voxel::number).into_iter().max().unwrap_or(0),
            dense: vec![Voxel::from_number(0); CHUNK_VOLUME],
        })
    }
}

type At = (u32, i32, i32, i32);

struct Functions {
    nothing: TypedFunc<(), ()>,
    chunk_dense: TypedFunc<At, u64>,
    chunk_runs: TypedFunc<At, u64>,
    chunk_palette: TypedFunc<At, u64>,
    voxel: TypedFunc<At, u32>,
    any_solid: TypedFunc<(i32, i32, i32, i32, i32, i32), u32>,
    face_mask: TypedFunc<(u32, i32, i32, i32, u32), u64>,
    column: TypedFunc<(u32, i32, i32), u64>,
    chunk_from_column: TypedFunc<(u32, i32), u64>,
    face_mask_from_column: TypedFunc<(u32, i32, u32), u64>,
    hang: TypedFunc<(), ()>,
    hog: TypedFunc<(), u32>,
}

/// A running instance of the module.
pub struct Mod {
    setup: Setup,
    store: Store<StoreLimits>,
    memory: Memory,
    functions: Functions,
    /// Where the module wants the heights of a column.
    column_at: usize,
    /// The highest number that voxels may have.
    last_material: u16,
    /// For unpacking runs.
    dense: Vec<Voxel>,
}

/// Calls a function of the module with a fresh limit on how long it may run.
macro_rules! call {
    ($mod:ident.$function:ident($($argument:expr),*)) => {{
        if $mod.setup.fuel {
            $mod.store.set_fuel(FUEL).expect("fuel is on");
        }
        if $mod.setup.epochs {
            $mod.store.set_epoch_deadline(TICKS);
        }
        $mod.functions.$function.call(&mut $mod.store, ($($argument,)*))
    }};
}

impl Mod {
    /// The items of a list that the module returned, without copying them.
    fn list<T: bytemuck::AnyBitPattern>(&self, list: u64) -> &[T] {
        let start = list as u32 as usize;
        let bytes = (list >> 32) as usize * size_of::<T>();
        let memory = self.memory.data(&self.store);
        bytemuck::cast_slice(&memory[start..][..bytes])
    }

    pub fn memory_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    pub fn nothing(&mut self) {
        call!(self.nothing()).unwrap();
    }

    /// Only makes the voxels, and leaves them in the module.
    pub fn leave_dense(&mut self, level: u32, pos: ChunkPos) -> u64 {
        call!(self.chunk_dense(level, pos.x, pos.y, pos.z)).unwrap()
    }

    pub fn leave_runs(&mut self, level: u32, pos: ChunkPos) -> u64 {
        call!(self.chunk_runs(level, pos.x, pos.y, pos.z)).unwrap()
    }

    pub fn leave_palette(&mut self, level: u32, pos: ChunkPos) -> u64 {
        call!(self.chunk_palette(level, pos.x, pos.y, pos.z)).unwrap()
    }

    /// Stores voxels that the module left in its memory.
    pub fn take_dense(&self, list: u64) -> Chunk {
        let numbers: &[u16] = self.list(list);
        // Without stopping early, as that's faster.
        let highest = numbers.iter().fold(0, |highest, &n| highest.max(n));
        assert!(highest <= self.last_material);

        match Voxel::wrap_slice(numbers) {
            [voxel] => Chunk::Uniform(*voxel),
            voxels => Chunk::from_dense(voxels),
        }
    }

    pub fn take_runs(&mut self, list: u64) -> Chunk {
        let mut dense = std::mem::take(&mut self.dense);
        let runs: &[u32] = self.list(list);
        let voxel = |run: u32| {
            let number = run as u16 & 0x3FFF;
            assert!(number <= self.last_material);
            Voxel::from_number(number)
        };

        let chunk = if let [run] = runs {
            Chunk::Uniform(voxel(*run))
        } else {
            let mut rest = &mut dense[..];
            for &run in runs {
                let (part, others) = rest.split_at_mut((run >> 14) as usize);
                part.fill(voxel(run));
                rest = others;
            }
            assert!(rest.is_empty());
            Chunk::from_dense(&dense)
        };
        self.dense = dense;
        chunk
    }

    /// What the game would have to do to use a chunk that is stored already: copy it, check it and
    /// count its materials. The world crate has no way to make a `Chunk` from that yet.
    pub fn take_palette(&self, list: u64) -> (Vec<u64>, [u32; 16]) {
        let bytes: &[u8] = self.list(list);
        let mut counts = [0; 16];
        if bytes[0] == 0 {
            return (Vec::new(), counts);
        }
        let bits = usize::from(bytes[1]);
        assert!(
            matches!(bits, 1 | 2 | 4),
            "the hills have only a few materials"
        );
        let palette = u32::from_le_bytes(*bytes[2..].first_chunk().unwrap()) as usize;
        let words = bytes[6 + palette * 2..].as_chunks().0;
        let words: Vec<u64> = words.iter().map(|&word| u64::from_le_bytes(word)).collect();
        assert_eq!(words.len(), CHUNK_SIZE * CHUNK_SIZE * bits);

        // The lowest bit of each index.
        let lowest = u64::MAX / ((1 << bits) - 1);
        for (value, count) in counts.iter_mut().enumerate().take(palette) {
            for &word in &words {
                // An index is zero here where it has the value.
                let mut different = word ^ (lowest * value as u64);
                if bits == 4 {
                    different |= (different >> 2) & (lowest * 3);
                }
                if bits >= 2 {
                    different |= different >> 1;
                }
                *count += (!different & lowest).count_ones();
            }
            if value == 0 {
                // Each row ends with two unused places, which hold zeros.
                *count -= 2 * (CHUNK_SIZE * CHUNK_SIZE) as u32;
            }
        }
        // Any index outside the palette is missing here.
        assert_eq!(counts.iter().sum::<u32>(), CHUNK_VOLUME as u32);
        (words, counts)
    }

    pub fn chunk(&mut self, level: u32, pos: ChunkPos) -> Chunk {
        let list = self.leave_dense(level, pos);
        self.take_dense(list)
    }

    pub fn voxel(&mut self, level: u32, x: i32, y: i32, z: i32) -> Voxel {
        Voxel::from_number(call!(self.voxel(level, x, y, z)).unwrap() as u16)
    }

    pub fn any_solid(&mut self, min: glam::IVec3, max: glam::IVec3) -> bool {
        call!(self.any_solid(min.x, min.y, min.z, max.x, max.y, max.z)).unwrap() != 0
    }

    fn mask(&self, address: u64) -> FaceMask {
        let rows: &[u64] = self.list(address | (CHUNK_SIZE as u64) << 32);
        let rows: [u64; CHUNK_SIZE] = array::from_fn(|row| rows[row] & ((1 << CHUNK_SIZE) - 1));
        // SAFETY: a `FaceMask` is only this array, but the world crate has no public way to make one
        // from it. The size is checked by the compiler.
        unsafe { std::mem::transmute(rows) }
    }

    pub fn face_mask(&mut self, level: u32, pos: ChunkPos, face: u32) -> FaceMask {
        let mask = call!(self.face_mask(level, pos.x, pos.y, pos.z, face)).unwrap();
        self.mask(mask)
    }

    /// The heights of a column of chunks. The module keeps nothing but the last ones.
    pub fn column(&mut self, level: u32, x: i32, z: i32) -> Box<[u8]> {
        let list = call!(self.column(level, x, z)).unwrap();
        self.list(list).into()
    }

    pub fn put_column(&mut self, column: &[u8]) {
        let memory = self.memory.data_mut(&mut self.store);
        memory[self.column_at..][..column.len()].copy_from_slice(column);
    }

    pub fn chunk_from_column(&mut self, level: u32, y: i32) -> Chunk {
        let list = call!(self.chunk_from_column(level, y)).unwrap();
        self.take_dense(list)
    }

    pub fn face_mask_from_column(&mut self, level: u32, y: i32, face: u32) -> FaceMask {
        let mask = call!(self.face_mask_from_column(level, y, face)).unwrap();
        self.mask(mask)
    }

    pub fn hang(&mut self) -> Result<()> {
        call!(self.hang())
    }

    pub fn hog(&mut self) -> Result<u32> {
        call!(self.hog())
    }
}
