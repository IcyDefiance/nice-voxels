//! Placeholder terrain: rolling hills, with mountains when there's enough relief.
//!
//! **What it generates must never change**, as with any [`Generator`]. A test checks it.
//!
//! The terrain depends only on the seed, the relief and the position, so a client and a server
//! generate the same voxels. That relies on using only basic float operations and `sqrt`, which
//! give the same result on every machine. Don't use functions like `sin` or `powf` here.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use fastnoise_lite::{FastNoiseLite, NoiseType};
use nice_voxels_modding::{Generator, RegisterExt};
use nice_voxels_world::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, FaceMask, Voxel, VoxelPos, index,
};
use rustc_hash::FxHashMap;

/// Makes the hills available, as `base:hills`.
pub fn plugin(app: &mut App) {
    app.register_generator(hills());
}

/// The ids of the materials [`Hills`] are made of.
const MATERIALS: [&str; 4] = ["base:stone", "base:dirt", "base:grass", "base:snow"];

pub fn hills() -> Generator {
    Generator::new("base:hills", MATERIALS, Hills::new)
}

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
/// Heightmaps kept in each half of the cache; each is 15 KiB.
const CACHED_MAPS: usize = 2048;

/// The terrain of one world.
pub struct Hills {
    materials: Materials,
    octaves: Vec<Octave>,
    /// The surface stays within this many voxels of zero.
    max_height: f32,
    cache: Mutex<Cache>,
}

/// The world's numbers for [`MATERIALS`].
#[derive(Clone, Copy)]
struct Materials {
    stone: Voxel,
    dirt: Voxel,
    grass: Voxel,
    snow: Voxel,
}

struct Octave {
    noise: FastNoiseLite,
    wavelength: f32,
    /// In voxels.
    amplitude: f32,
}

/// Surface heights for one chunk's columns, indexed by `z + x * CHUNK_SIZE`.
struct HeightMap {
    /// The first height, in full-detail voxels, that is air.
    heights: [i32; CHUNK_AREA],
    min: i32,
    max: i32,
}

/// Recently used heightmaps. Vertically stacked and neighbouring chunks share them.
#[derive(Default)]
struct Cache {
    new: FxHashMap<(u32, i32, i32), Arc<HeightMap>>,
    /// Dropped when `new` fills up and replaces it.
    old: FxHashMap<(u32, i32, i32), Arc<HeightMap>>,
}

impl Hills {
    /// Terrain for a world seed, with `relief` metres between the lowest and highest possible
    /// ground, made of these numbers for stone, dirt, grass and snow.
    pub fn new(seed: u64, relief: f32, [stone, dirt, grass, snow]: [Voxel; 4]) -> Self {
        let hills = relief.min(HILL_RELIEF);
        let mountains = relief - hills;
        let mut octaves = Vec::new();
        // Mountains are 10 times as wide as they are tall.
        for (relief, wavelength) in [(hills, HILL_WAVELENGTH), (mountains, mountains * 40.0)] {
            // Amplitudes halve each octave; scale them to add up to half the relief.
            let mut amplitude = relief * 4.0 / 2.0 / (2.0 - 0.5 / (1 << (OCTAVES - 2)) as f32);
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
            cache: Mutex::default(),
        }
    }

    /// The first air voxel above the ground at column `(x, z)`, at full detail.
    pub fn height(&self, x: i32, z: i32) -> i32 {
        self.height_at_level(0, x, z)
    }

    /// Leaves out detail too fine for the level's voxels, which would only add noise.
    fn height_at_level(&self, level: u32, x: i32, z: i32) -> i32 {
        let finest = (4 << level) as f32;
        self.octaves
            .iter()
            .filter(|o| o.wavelength >= finest)
            .map(|o| o.amplitude * o.noise.get_noise_2d(x as f32, z as f32).clamp(-1.0, 1.0))
            .sum::<f32>()
            .floor() as i32
    }

    fn height_map(&self, level: u32, x: i32, z: i32) -> Arc<HeightMap> {
        let key = (level, x, z);
        {
            let cache = self.cache.lock().unwrap();
            if let Some(map) = cache.new.get(&key).or_else(|| cache.old.get(&key)) {
                return map.clone();
            }
        }
        let mut heights = [0; CHUNK_AREA];
        for (i, height) in heights.iter_mut().enumerate() {
            let x = voxel_centre(level, x, i / CHUNK_SIZE);
            let z = voxel_centre(level, z, i % CHUNK_SIZE);
            *height = self.height_at_level(level, x, z);
        }
        let map = Arc::new(HeightMap {
            min: *heights.iter().min().unwrap(),
            max: *heights.iter().max().unwrap(),
            heights,
        });
        let mut cache = self.cache.lock().unwrap();
        if cache.new.len() >= CACHED_MAPS {
            cache.old = std::mem::take(&mut cache.new);
        }
        cache.new.insert(key, map.clone());
        map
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

impl ChunkSource for Hills {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        let map = self.height_map(level, pos.x, pos.z);
        let step = 1 << level;
        let bottom = voxel_centre(level, pos.y, 0);
        let top = voxel_centre(level, pos.y, CHUNK_SIZE - 1);
        if bottom >= map.max {
            return Chunk::AIR;
        }
        if top + step < map.min && top < map.min - DIRT_DEPTH {
            return Chunk::Uniform(self.materials.stone);
        }
        // Going through `self` for every voxel is slower.
        let materials = self.materials;
        let mut dense = vec![AIR; CHUNK_VOLUME];
        for y in 0..CHUNK_SIZE {
            let wy = voxel_centre(level, pos.y, y);
            let layer = &mut dense[index(0, y, 0)..][..CHUNK_AREA];
            for (voxel, &height) in layer.iter_mut().zip(&map.heights) {
                *voxel = materials.at(wy, height, step);
            }
        }
        Chunk::from_dense(&dense)
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: usize) -> FaceMask {
        let map = self.height_map(level, pos.x, pos.z);
        let layer = if face & 1 == 0 { 0 } else { CHUNK_SIZE - 1 };
        std::array::from_fn(|row| {
            (0..CHUNK_SIZE).fold(0, |bits, bit| {
                let (x, y, z) = match face / 2 {
                    0 => (layer, row, bit),
                    1 => (row, layer, bit),
                    _ => (bit, row, layer),
                };
                let solid = voxel_centre(level, pos.y, y) < map.heights[z + x * CHUNK_SIZE];
                bits | (solid as u64) << bit
            })
        })
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        let size = CHUNK_SIZE as i32;
        let map = self.height_map(level, p.x.div_euclid(size), p.z.div_euclid(size));
        let (x, z) = (p.x.rem_euclid(size) as usize, p.z.rem_euclid(size) as usize);
        let y = (p.y << level) + ((1 << level) >> 1);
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

#[cfg(test)]
mod tests {
    use nice_voxels_modding::MaterialRegistry;
    use nice_voxels_world::{WorldMaterials, chunk_face_mask};

    use super::*;

    fn terrain(seed: u64, relief: f32) -> Hills {
        Hills::new(seed, relief, [1, 2, 3, 4])
    }

    /// Chunks around the surface at several levels.
    fn positions(terrain: &Hills) -> Vec<(u32, ChunkPos)> {
        let mut out = Vec::new();
        for level in 0..6 {
            for (x, z) in [(0, 0), (-3, 2), (40, -17)] {
                let size = CHUNK_SIZE as i32;
                let y = terrain.height((x * size) << level, (z * size) << level) >> level;
                for dy in -1..=1 {
                    out.push((level, IVec3::new(x, y.div_euclid(size) + dy, z)));
                }
            }
        }
        out
    }

    /// If this fails, worlds that players have can't be loaded any more. Give the changed generator
    /// a new id, and keep this one.
    #[test]
    fn stays_the_same() {
        let fingerprint = hills().fingerprint();
        assert_eq!(fingerprint, 0xEC20_E079_0B93_EBFB, "{fingerprint:#x}");
    }

    #[test]
    fn is_made_of_the_right_materials() {
        let mut registry = MaterialRegistry::default();
        // Other numbers than usual.
        for material in crate::blocks::materials().into_iter().rev() {
            registry.register(material).unwrap();
        }
        let materials = WorldMaterials::new(&registry);
        let ground = terrain(1, 300.0);
        let built = hills().build(1, 300.0, &materials);
        let id = |x: i32, z: i32, depth: i32| {
            let at = IVec3::new(x, ground.height(x, z) - depth, z);
            &*materials.get(built.voxel(0, at)).unwrap().id
        };
        assert_eq!(id(0, 0, 5), "base:dirt");
        assert_eq!(id(0, 0, 100), "base:stone");
        let columns = (0..400).map(|i| (i * 100, i * 37));
        let (high, low): (Vec<_>, Vec<_>) =
            columns.partition(|&(x, z)| ground.height(x, z) > SNOW_HEIGHT);
        assert!(!high.is_empty() && !low.is_empty());
        assert!(high.iter().all(|&(x, z)| id(x, z, 1) == "base:snow"));
        assert!(low.iter().all(|&(x, z)| id(x, z, 1) == "base:grass"));
    }

    #[test]
    fn different_seeds_differ() {
        let heights = |seed| {
            let t = terrain(seed, 30.0);
            (0..100).map(|i| t.height(i * 37, i)).collect::<Vec<_>>()
        };
        assert_ne!(heights(1), heights(2));
        // Seeds that differ only in the high bits differ too.
        assert_ne!(heights(1), heights(1 | 1 << 40));
    }

    #[test]
    fn face_masks_match_chunks() {
        let terrain = terrain(3, 300.0);
        for (level, pos) in positions(&terrain) {
            let chunk = terrain.chunk(level, pos);
            for face in 0..6 {
                assert_eq!(
                    terrain.face_mask(level, pos, face),
                    chunk_face_mask(&chunk, face),
                    "level {level}, chunk {pos}, face {face}"
                );
            }
        }
    }

    #[test]
    fn single_voxels_match_chunks() {
        let terrain = terrain(3, 300.0);
        for (level, pos) in positions(&terrain) {
            let chunk = terrain.chunk(level, pos);
            for i in (0..CHUNK_VOLUME).step_by(97) {
                let l = IVec3::new(
                    (i / CHUNK_SIZE % CHUNK_SIZE) as i32,
                    (i / CHUNK_AREA) as i32,
                    (i % CHUNK_SIZE) as i32,
                );
                let p = pos * CHUNK_SIZE as i32 + l;
                assert_eq!(
                    terrain.voxel(level, p),
                    chunk.get(i),
                    "level {level}, voxel {p}"
                );
            }
        }
    }

    #[test]
    fn surface_stays_in_range() {
        for relief in [30.0, 300.0] {
            let terrain = terrain(9, relief);
            let range = terrain.surface_range();
            assert!(range.len() as f32 <= relief * 4.0 + 4.0);
            for i in 0..20_000 {
                let h = terrain.height(i * 113, i * -71);
                assert!(range.contains(&h), "{h} outside {range:?}");
            }
        }
    }
}
