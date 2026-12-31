//! Placeholder terrain: rolling hills, with mountains when there's enough relief.
//!
//! **What it generates must never change,** as worlds that players have depend on it. A test in
//! `crates/base` checks it.
//!
//! The terrain depends only on the seed, the relief and the position, so a client and a server
//! generate the same voxels. That relies on using only basic float operations and `sqrt`. Functions
//! like `sin` or `powf` could change with the version of Rust, so don't use them here.
//!
//! `crates/base` builds this as a wasm module, and puts it in the game.

use bytemuck::{Pod, Zeroable};
use fastnoise_lite::{FastNoiseLite, NoiseType};
use nice_voxels_wasm_guest::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, Cache, ChunkPos, Face, FaceMask, Filled, Terrain,
    VOXEL_SIZE_F32, Voxel, VoxelPos, terrain,
};
use std::{ops::Range, rc::Rc};

terrain!(Hills);

const CHUNK_AREA: usize = CHUNK_SIZE * CHUNK_SIZE;
/// Depth of dirt over stone, in voxels.
const DIRT_DEPTH: i32 = 12;
/// Height above which the ground is snow instead of grass, in voxels.
const SNOW_HEIGHT: i32 = 280;
/// The most relief that comes from hills, in metres. The rest comes from mountains.
const HILL_RELIEF: f32 = 30.0;
/// Hill wavelength, in voxels.
const HILL_WAVELENGTH: f32 = 250.0;
/// Octaves in each of the hills and mountains, each half the size of the last.
const OCTAVES: u32 = 4;

/// The terrain of one world.
pub struct Hills {
    materials: Materials,
    octaves: Vec<Octave>,
    /// The surface stays within this many voxels of zero.
    max_height: f32,
    /// By level, and the x and z of the chunks. Vertically stacked and neighbouring chunks share them.
    height_maps: Cache<[i32; 3], HeightMap>,
}

/// The world's voxels of the materials, in the order that `crates/base` lists them.
#[derive(Clone, Copy)]
struct Materials {
    stone: Voxel,
    dirt: Voxel,
    grass: Voxel,
    snow: Voxel,
}

impl Materials {
    /// The material `y` at a level where voxels are `step` wide, in a column of height `height`.
    fn at(self, y: i32, height: i32, step: i32) -> Voxel {
        if y >= height {
            AIR
        } else if y + step >= height {
            if height > SNOW_HEIGHT {
                self.snow
            } else {
                self.grass
            }
        } else if y >= height - DIRT_DEPTH {
            self.dirt
        } else {
            self.stone
        }
    }
}

struct Octave {
    noise: FastNoiseLite,
    wavelength: f32,
    /// In voxels.
    amplitude: f32,
}

/// Surface heights for one chunk's columns, indexed by `z + x * CHUNK_SIZE`.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct HeightMap {
    /// The first height, in full-detail voxels, that is air.
    heights: [i32; CHUNK_AREA],
    min: i32,
    max: i32,
}

impl Hills {
    /// The first height, in full-detail voxels, that is air in the column at `(x, z)`. Leaves out
    /// detail too fine for the level's voxels, which would only add noise.
    fn height(&self, level: u32, x: i32, z: i32) -> i32 {
        let finest = (4 << level) as f32;
        self.octaves
            .iter()
            .filter(|o| o.wavelength >= finest)
            .map(|o| o.amplitude * o.noise.get_noise_2d(x as f32, z as f32).clamp(-1.0, 1.0))
            .sum::<f32>()
            .floor() as i32
    }

    /// The heights of the chunks at `(x, _, z)`.
    fn height_map(&self, level: u32, x: i32, z: i32) -> Rc<HeightMap> {
        let make = || {
            let mut heights = [0; CHUNK_AREA];
            for (i, height) in heights.iter_mut().enumerate() {
                let x = voxel_centre(level, x, i / CHUNK_SIZE);
                let z = voxel_centre(level, z, i % CHUNK_SIZE);
                *height = self.height(level, x, z);
            }

            HeightMap {
                min: heights.iter().copied().fold(i32::MAX, i32::min),
                max: heights.iter().copied().fold(i32::MIN, i32::max),
                heights,
            }
        };
        self.height_maps.get_or_make([level as i32, x, z], make)
    }
}

/// A different noise seed for each octave.
fn octave_seed(seed: u64, octave: u64) -> i32 {
    // The SplitMix64 mixing function.
    let mut h = seed.wrapping_add((octave + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    h = (h ^ h >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ h >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    (h ^ h >> 31) as i32
}

/// Along one axis, the full-detail voxel at the centre of a level's voxel `local` in chunk
/// `chunk`.
fn voxel_centre(level: u32, chunk: i32, local: usize) -> i32 {
    ((chunk * CHUNK_SIZE as i32 + local as i32) << level) + ((1 << level) >> 1)
}

impl Terrain for Hills {
    fn new(seed: u64, relief: f32, materials: &[Voxel]) -> Self {
        let &[stone, dirt, grass, snow] = materials else {
            panic!("the hills are made of 4 materials, not {}", materials.len());
        };

        let hills = relief.min(HILL_RELIEF);
        let mountains = relief - hills;

        let mut octaves = Vec::new();
        // Mountains are 10 times as wide as they are tall.
        for (relief, wavelength) in [(hills, HILL_WAVELENGTH), (mountains, mountains * 40.0)] {
            // Amplitudes halve each octave; scale them to add up to half the relief.
            let mut amplitude =
                relief / 2.0 / VOXEL_SIZE_F32 / (2.0 - 0.5 / (1 << (OCTAVES - 2)) as f32);
            let mut wavelength = wavelength;

            for _ in 0..OCTAVES {
                if amplitude > 0.0 {
                    let mut noise =
                        FastNoiseLite::with_seed(octave_seed(seed, octaves.len() as u64));
                    noise.set_noise_type(Some(NoiseType::OpenSimplex2));
                    noise.set_frequency(Some(1.0 / wavelength));
                    octaves.push(Octave {
                        noise,
                        wavelength,
                        amplitude,
                    });
                }

                amplitude /= 2.0;
                wavelength /= 2.0;
            }
        }

        Self {
            materials: Materials {
                stone,
                dirt,
                grass,
                snow,
            },
            max_height: octaves.iter().map(|o| o.amplitude).sum(),
            octaves,
            height_maps: Cache::new("height maps"),
        }
    }

    fn chunk(&self, level: u32, pos: ChunkPos, voxels: &mut [Voxel; CHUNK_VOLUME]) -> Filled {
        let map = self.height_map(level, pos.x, pos.z);
        let step = 1 << level;
        let bottom = voxel_centre(level, pos.y, 0);
        let top = voxel_centre(level, pos.y, CHUNK_SIZE - 1);

        if bottom >= map.max {
            return Filled::With(AIR);
        }
        if top + step < map.min && top < map.min - DIRT_DEPTH {
            return Filled::With(self.materials.stone);
        }

        // Going through `self` for every voxel is slower.
        let materials = self.materials;
        for (y, layer) in voxels.chunks_exact_mut(CHUNK_AREA).enumerate() {
            let y = voxel_centre(level, pos.y, y);
            for (voxel, &height) in layer.iter_mut().zip(&map.heights) {
                *voxel = materials.at(y, height, step);
            }
        }
        Filled::All
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        let map = self.height_map(level, pos.x, pos.z);

        FaceMask::from_fn(face, |p| {
            voxel_centre(level, pos.y, p.y) < map.heights[p.z + p.x * CHUNK_SIZE]
        })
    }

    fn voxel(&self, level: u32, pos: VoxelPos) -> Voxel {
        let size = CHUNK_SIZE as i32;
        let map = self.height_map(level, pos.x.div_euclid(size), pos.z.div_euclid(size));
        let (x, z) = (
            pos.x.rem_euclid(size) as usize,
            pos.z.rem_euclid(size) as usize,
        );
        let y = (pos.y << level) + ((1 << level) >> 1);

        self.materials
            .at(y, map.heights[z + x * CHUNK_SIZE], 1 << level)
    }

    /// Only compares heights, so tall boxes cost no more than flat ones.
    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        if min.cmpge(max).any() {
            return false;
        }

        let size = CHUNK_SIZE as i32;
        let chunks = |min: i32, max: i32| min.div_euclid(size)..=(max - 1).div_euclid(size);
        chunks(min.x, max.x).any(|cx| {
            chunks(min.z, max.z).any(|cz| {
                let map = self.height_map(0, cx, cz);
                let local = |min: i32, max: i32, chunk: i32| {
                    let start = chunk * size;
                    (min - start).max(0) as usize..(max - start).min(size) as usize
                };
                local(min.x, max.x, cx).any(|x| {
                    let row = &map.heights[x * CHUNK_SIZE..][..CHUNK_SIZE];
                    row[local(min.z, max.z, cz)].iter().any(|&h| h > min.y)
                })
            })
        })
    }

    fn surface_range(&self) -> Range<i32> {
        let max = self.max_height.ceil() as i32;
        -max - 1..max + 1
    }
}
