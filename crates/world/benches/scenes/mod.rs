//! Test scenes, shared by the benchmarks and `examples/report.rs`.
//!
//! Each scene is a function of world voxel position. A chunk at LOD level k samples it at the
//! centre of each 2ᵏ-voxel cell, the way far terrain would be generated straight from noise.

use std::fmt;

use fastnoise_lite::{FastNoiseLite, FractalType, NoiseType};
use glam::IVec3;

use nice_voxels_world::{
    AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkMesher, ChunkPos, FACES, FaceMask, Voxel,
    chunk_face_mask, index,
};

/// Materials used by the scenes.
pub mod material {
    use nice_voxels_world::Voxel;

    pub const STONE: Voxel = Voxel::from_number(1);
    pub const DIRT: Voxel = Voxel::from_number(2);
    pub const GRASS: Voxel = Voxel::from_number(3);
    pub const PLANKS: Voxel = Voxel::from_number(4);
    pub const BRICK: Voxel = Voxel::from_number(5);
    pub const TRIM: Voxel = Voxel::from_number(6);
    pub const ROOF: Voxel = Voxel::from_number(7);
}
use material::*;

/// A benchmark scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scene {
    /// Nothing but air.
    Air,
    /// Nothing but stone.
    Stone,
    /// Rolling hills: grass over 3 m of dirt over stone.
    Terrain,
    /// A two-storey house of 1 m blocks on flat ground, crossing chunk borders.
    House1m,
    /// The same house with 0.25 m detail: brick grooves, window frames, a ledge, bevelled corners.
    HouseCarved,
    /// Half the voxels solid at random, in four materials. An upper bound, not a real world.
    Noise,
}

impl Scene {
    /// Every scene.
    pub const ALL: [Scene; 6] = [
        Scene::Air,
        Scene::Stone,
        Scene::Terrain,
        Scene::House1m,
        Scene::HouseCarved,
        Scene::Noise,
    ];

    /// A short name, used on the command line and in tables.
    pub fn name(self) -> &'static str {
        match self {
            Scene::Air => "air",
            Scene::Stone => "stone",
            Scene::Terrain => "terrain",
            Scene::House1m => "house-1m",
            Scene::HouseCarved => "house-carved",
            Scene::Noise => "noise",
        }
    }

    /// Generates the chunk at `pos` of LOD level `level`.
    pub fn chunk(self, level: u32, pos: ChunkPos) -> Chunk {
        let sample: &dyn Fn(IVec3) -> Voxel = match self {
            Scene::Air => return Chunk::AIR,
            Scene::Stone => return Chunk::Uniform(STONE),
            Scene::Terrain => return terrain_chunk(level, pos),
            Scene::House1m => &|p| house(p, false),
            Scene::HouseCarved => &|p| house(p, true),
            Scene::Noise => &noise,
        };
        let mut dense = vec![AIR; CHUNK_VOLUME];
        for y in 0..CHUNK_SIZE {
            for x in 0..CHUNK_SIZE {
                for z in 0..CHUNK_SIZE {
                    dense[index(x, y, z)] = sample(world_pos(level, pos, [x, y, z]));
                }
            }
        }
        Chunk::from_dense(&dense)
    }

    /// Generates the chunk at the origin of LOD level `level`, and what surrounds it.
    pub fn centre(self, level: u32) -> Centre {
        let border = |face: usize| {
            let neighbour = self.chunk(level, ChunkPos(FACES[face]));
            chunk_face_mask(&neighbour, face ^ 1)
        };

        Centre {
            chunk: self.chunk(level, ChunkPos::ZERO),
            borders: std::array::from_fn(border),
        }
    }
}

impl fmt::Display for Scene {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The world voxel a local voxel of an LOD-level chunk samples: the centre of its cell.
fn world_pos(level: u32, pos: ChunkPos, local: [usize; 3]) -> IVec3 {
    let half = (1 << level) >> 1;
    let local = IVec3::from(local.map(|c| c as i32));
    ((pos.origin() + local) << level) + half
}

fn terrain_chunk(level: u32, pos: ChunkPos) -> Chunk {
    let mut noise = FastNoiseLite::new();
    noise.set_noise_type(Some(NoiseType::OpenSimplex2));
    noise.set_fractal_type(Some(FractalType::FBm));
    noise.set_fractal_octaves(Some(4));
    noise.set_frequency(Some(0.004));
    let step = 1 << level;
    let mut dense = vec![AIR; CHUNK_VOLUME];
    for x in 0..CHUNK_SIZE {
        for z in 0..CHUNK_SIZE {
            let column = world_pos(level, pos, [x, 0, z]);
            // ±15 m of hills around y = 31 voxels.
            let height =
                (31.0 + 60.0 * noise.get_noise_2d(column.x as f32, column.z as f32)) as i32;
            for y in 0..CHUNK_SIZE {
                let wy = world_pos(level, pos, [x, y, z]).y;
                dense[index(x, y, z)] = if wy >= height {
                    AIR
                } else if wy + step >= height {
                    GRASS
                } else if wy >= height - 12 {
                    DIRT
                } else {
                    STONE
                };
            }
        }
    }
    Chunk::from_dense(&dense)
}

/// Top of the house scene's ground, in voxels.
const GROUND: i32 = 16;
/// The house's footprint, in 1 m cells, inclusive. Voxels 40..80 cross the border at 62.
const LO: i32 = 10;
const HI: i32 = 19;

/// A door or window opening in a wall, in 1 m cells: along-wall range and height range.
struct Opening {
    along: (i32, i32),
    height: (i32, i32),
    window: bool,
}

/// The opening a wall cell belongs to, if any. `along` is the cell's position along its wall.
fn opening(along: i32, cy: i32, front: bool) -> Option<Opening> {
    if front && (14..=15).contains(&along) && (5..=6).contains(&cy) {
        return Some(Opening {
            along: (14, 15),
            height: (5, 6),
            window: false,
        });
    }
    let height = [(7, 8), (10, 11)]
        .into_iter()
        .find(|h| (h.0..=h.1).contains(&cy))?;
    let along = [(12, 13), (16, 17)]
        .into_iter()
        .find(|a| (a.0..=a.1).contains(&along))?;
    Some(Opening {
        along,
        height,
        window: true,
    })
}

fn house(p: IVec3, carved: bool) -> Voxel {
    let [x, y, z] = p.to_array();
    if y < GROUND {
        return if y == GROUND - 1 { GRASS } else { STONE };
    }
    let [cx, cy, cz] = p.div_euclid(IVec3::splat(4)).to_array();
    let in_x = (LO..=HI).contains(&cx);
    let in_z = (LO..=HI).contains(&cz);
    // Outer faces of the walls, in voxels.
    let (outer_lo, outer_hi) = (LO * 4, HI * 4 + 3);

    if carved && (36..=37).contains(&y) {
        // A ledge one voxel out from the walls, between the floors.
        let ring_x = (x == outer_lo - 1 || x == outer_hi + 1) && (outer_lo..=outer_hi).contains(&z);
        let ring_z = (z == outer_lo - 1 || z == outer_hi + 1) && (outer_lo..=outer_hi).contains(&x);
        if ring_x || ring_z {
            return TRIM;
        }
    }

    if in_x && in_z {
        let on_x_wall = cx == LO || cx == HI;
        let on_z_wall = cz == LO || cz == HI;
        if (5..=12).contains(&cy) && (on_x_wall || on_z_wall) {
            if carved && (x == outer_lo || x == outer_hi) && (z == outer_lo || z == outer_hi) {
                return AIR; // bevelled corner
            }
            // Corner cells belong to no opening.
            let (along_cell, along, depth, outer) = if on_z_wall && !on_x_wall {
                let outer = if cz == LO { outer_lo } else { outer_hi };
                (cx, x, (z - outer).abs(), z == outer)
            } else if on_x_wall && !on_z_wall {
                let outer = if cx == LO { outer_lo } else { outer_hi };
                (cz, z, (x - outer).abs(), x == outer)
            } else {
                (i32::MIN, x, 0, x == outer_lo || x == outer_hi)
            };
            if let Some(o) = opening(along_cell, cy, cz == LO && !on_x_wall) {
                if carved && (1..=2).contains(&depth) {
                    let (a0, a1) = (o.along.0 * 4, o.along.1 * 4 + 3);
                    let (h0, h1) = (o.height.0 * 4, o.height.1 * 4 + 3);
                    let frame = along == a0
                        || along == a1
                        || y == h1
                        || (o.window && (y == h0 || along == (a0 + a1) / 2));
                    if frame {
                        return TRIM;
                    }
                }
                return AIR;
            }
            if carved && outer {
                // Recessed mortar lines: bricks 2 m long and 1 m tall, offset each row.
                let offset = if (y / 4) % 2 == 0 { 0 } else { 4 };
                if y % 4 == 0 || (along + offset) % 8 == 0 {
                    return AIR;
                }
            }
            return BRICK;
        }
        if cy == 4 || cy == 9 {
            return PLANKS;
        }
    }

    // A stepped gable roof, ridge along x, overhanging the gable walls by one cell.
    if (13..=17).contains(&cy) {
        let i = cy - 13;
        if (LO - 1..=HI + 1).contains(&cx) && (cz == LO + i || cz == HI - i) {
            return ROOF;
        }
        if (cx == LO || cx == HI) && cz > LO + i && cz < HI - i {
            return BRICK;
        }
    }
    AIR
}

fn noise(p: IVec3) -> Voxel {
    let mut h = (p.x as u32 as u64) | ((p.y as u32 as u64) << 21) ^ ((p.z as u32 as u64) << 42);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    if h & 1 == 0 {
        AIR
    } else {
        Voxel::from_number(1 + ((h >> 1) % 4) as u16)
    }
}

/// A chunk with real neighbours.
pub struct Centre {
    pub chunk: Chunk,
    /// The solid voxels around it, one mask for each of [`FACES`].
    borders: [FaceMask; 6],
}

impl Centre {
    /// Returns the number of quads.
    pub fn mesh(&self, mesher: &mut ChunkMesher) -> usize {
        mesher.mesh_with_borders(&self.chunk, &self.borders)
    }
}
