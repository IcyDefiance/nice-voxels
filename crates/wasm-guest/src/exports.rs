//! The functions that the game calls. Only [`terrain!`](crate::terrain!) uses this.
//!
//! They take and return plain numbers. A list is returned as the address of its first item in the
//! lower 32 bits, and the number of items in the upper ones. It's valid until the next call.
//!
//! The game first calls `add_material` for each material, then `start`, then anything else.

use crate::{Filled, Terrain};
use nice_voxels_world::{AIR, CHUNK_VOLUME, ChunkPos, Face, FaceMask, Voxel, VoxelPos};
use std::cell::RefCell;

/// Makes a [`Terrain`] the one that the module has. Call it once, outside of any function.
#[macro_export]
macro_rules! terrain {
    ($terrain:ty) => {
        #[cfg(target_family = "wasm")]
        const _: () = {
            use $crate::exports::Module;

            thread_local! {
                static MODULE: Module<$terrain> = const { Module::new() };
            }

            #[unsafe(no_mangle)]
            extern "C" fn add_material(number: u32) {
                MODULE.with(|module| module.add_material(number))
            }

            #[unsafe(no_mangle)]
            extern "C" fn start(seed: u64, relief: f32) {
                MODULE.with(|module| module.start(seed, relief))
            }

            #[unsafe(no_mangle)]
            extern "C" fn surface_range() -> u64 {
                MODULE.with(|module| module.surface_range())
            }

            #[unsafe(no_mangle)]
            extern "C" fn chunk(level: u32, x: i32, y: i32, z: i32) -> u64 {
                MODULE.with(|module| module.chunk(level, [x, y, z]))
            }

            #[unsafe(no_mangle)]
            extern "C" fn face_mask(level: u32, x: i32, y: i32, z: i32, face: u32) -> u64 {
                MODULE.with(|module| module.face_mask(level, [x, y, z], face))
            }

            #[unsafe(no_mangle)]
            extern "C" fn voxel(level: u32, x: i32, y: i32, z: i32) -> u32 {
                MODULE.with(|module| module.voxel(level, [x, y, z]))
            }

            #[unsafe(no_mangle)]
            extern "C" fn any_solid(x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) -> u32 {
                MODULE.with(|module| module.any_solid([x0, y0, z0], [x1, y1, z1]))
            }
        };
    };
}

struct Started<T> {
    terrain: T,
    /// Where chunks are made.
    voxels: Box<[Voxel; CHUNK_VOLUME]>,
    mask: FaceMask,
}

/// Everything in the module's memory.
pub struct Module<T> {
    materials: RefCell<Vec<Voxel>>,
    started: RefCell<Option<Started<T>>>,
}

impl<T: Terrain> Module<T> {
    #[expect(clippy::new_without_default, reason = "it has to be const")]
    pub const fn new() -> Self {
        Self {
            materials: RefCell::new(Vec::new()),
            started: RefCell::new(None),
        }
    }

    pub fn add_material(&self, number: u32) {
        self.materials
            .borrow_mut()
            .push(Voxel::from_number(number as u16));
    }

    pub fn start(&self, seed: u64, relief: f32) {
        #[cfg(target_family = "wasm")]
        report_panics();

        let voxels = vec![AIR; CHUNK_VOLUME].into_boxed_slice();
        self.started.replace(Some(Started {
            terrain: T::new(seed, relief, &self.materials.borrow()),
            voxels: voxels.try_into().expect("it has this length"),
            mask: FaceMask::EMPTY,
        }));
    }

    fn with<R>(&self, answer: impl FnOnce(&mut Started<T>) -> R) -> R {
        let mut started = self.started.borrow_mut();
        answer(started.as_mut().expect("the game calls `start` first"))
    }

    /// The start in the lower 32 bits, and the end in the upper ones.
    pub fn surface_range(&self) -> u64 {
        let range = self.with(|started| started.terrain.surface_range());
        u64::from(range.start as u32) | u64::from(range.end as u32) << 32
    }

    /// A list of all voxels, or of a single one if they're all the same.
    pub fn chunk(&self, level: u32, pos: [i32; 3]) -> u64 {
        self.with(
            |Started {
                 terrain, voxels, ..
             }| {
                match terrain.chunk(level, ChunkPos(pos.into()), voxels) {
                    Filled::All => list(&voxels[..]),
                    Filled::With(voxel) => {
                        voxels[0] = voxel;
                        list(&voxels[..1])
                    }
                }
            },
        )
    }

    /// A list of the mask's rows.
    pub fn face_mask(&self, level: u32, pos: [i32; 3], face: u32) -> u64 {
        self.with(|Started { terrain, mask, .. }| {
            *mask = terrain.face_mask(level, ChunkPos(pos.into()), Face::ALL[face as usize]);
            list(mask.rows())
        })
    }

    pub fn voxel(&self, level: u32, pos: [i32; 3]) -> u32 {
        self.with(|started| started.terrain.voxel(level, pos.into()).number().into())
    }

    pub fn any_solid(&self, min: [i32; 3], max: [i32; 3]) -> u32 {
        let [min, max] = [min, max].map(VoxelPos::from);
        self.with(|started| started.terrain.any_solid(min, max).into())
    }
}

fn list<T>(items: &[T]) -> u64 {
    items.as_ptr() as u64 | (items.len() as u64) << 32
}

/// Passes the message of a panic on to the game, which stops the module.
#[cfg(target_family = "wasm")]
fn report_panics() {
    #[link(wasm_import_module = "nice_voxels")]
    unsafe extern "C" {
        fn panicked(message: *const u8, len: usize) -> !;
    }

    std::panic::set_hook(Box::new(|info| {
        let message = info.to_string();
        // SAFETY: the game only reads the message.
        unsafe { panicked(message.as_ptr(), message.len()) }
    }));
}
