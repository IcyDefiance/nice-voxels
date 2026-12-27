//! Test scenes, shared by the benchmarks and `examples/report.rs`.
//!
//! Each scene is a function of world voxel position. A chunk at LOD level k samples it at the
//! centre of each 2ᵏ-voxel cell, the way far terrain would be generated straight from noise.

use std::fmt;
use std::ops::RangeInclusive;

use fastnoise_lite::{FastNoiseLite, FractalType, NoiseType};
use glam::IVec3;

use nice_voxels_world::{
    AIR, CHUNK_VOLUME, Chunk, ChunkMesher, ChunkPos, Face, FaceMask, LocalPos, Voxel, position,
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
        let sample: Box<dyn Fn(IVec3) -> Voxel> = match self {
            Scene::Air => return Chunk::AIR,
            Scene::Stone => return Chunk::Uniform(STONE),
            Scene::Terrain => Box::new(terrain(level)),
            Scene::House1m => Box::new(|p| house(p, false)),
            Scene::HouseCarved => Box::new(|p| house(p, true)),
            Scene::Noise => Box::new(noise),
        };
        let voxels: Vec<Voxel> = (0..CHUNK_VOLUME)
            .map(|i| sample(world_pos(level, pos, position(i))))
            .collect();

        Chunk::from_dense(&voxels)
    }

    /// Generates the chunk at the origin of LOD level `level`, and what surrounds it.
    pub fn centre(self, level: u32) -> Centre {
        let border = |face: Face| {
            let neighbour = self.chunk(level, ChunkPos(face.direction()));
            neighbour.face_mask(face.opposite())
        };

        Centre {
            chunk: self.chunk(level, ChunkPos::ZERO),
            borders: Face::ALL.map(border),
        }
    }
}

impl fmt::Display for Scene {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The world voxel a local voxel of an LOD-level chunk samples: the centre of its cell.
fn world_pos(level: u32, pos: ChunkPos, local: LocalPos) -> IVec3 {
    let half = (1 << level) >> 1;
    ((pos.origin() + local.as_ivec3()) << level) + half
}

/// Hills for chunks of LOD level `level`, whose topmost voxel is always grass.
fn terrain(level: u32) -> impl Fn(IVec3) -> Voxel {
    let mut noise = FastNoiseLite::new();
    noise.set_noise_type(Some(NoiseType::OpenSimplex2));
    noise.set_fractal_type(Some(FractalType::FBm));
    noise.set_fractal_octaves(Some(4));
    noise.set_frequency(Some(0.004));

    move |p| {
        // ±15 m of hills around y = 31 voxels.
        let height = (31.0 + 60.0 * noise.get_noise_2d(p.x as f32, p.z as f32)) as i32;

        if p.y >= height {
            AIR
        } else if p.y + (1 << level) >= height {
            GRASS
        } else if p.y >= height - 12 {
            DIRT
        } else {
            STONE
        }
    }
}

/// Top of the house scene's ground, in voxels.
const GROUND: i32 = 16;
/// The house's footprint along x and z, in 1 m cells. Voxels 40 to 79 cross the border at 62.
const LO: i32 = 10;
const HI: i32 = 19;
/// The same in voxels, up to the outer faces of the walls.
const OUTER_LO: i32 = LO * 4;
const OUTER_HI: i32 = HI * 4 + 3;

/// A house on flat ground, plain or `carved` with 0.25 m detail.
fn house(p: IVec3, carved: bool) -> Voxel {
    let cell = p.div_euclid(IVec3::splat(4));
    let inside = (LO..=HI).contains(&cell.x) && (LO..=HI).contains(&cell.z);
    let on_wall = [LO, HI].contains(&cell.x) || [LO, HI].contains(&cell.z);

    if p.y < GROUND - 1 {
        STONE
    } else if p.y < GROUND {
        GRASS
    } else if carved && is_ledge(p) {
        TRIM
    } else if inside && on_wall && (5..=12).contains(&cell.y) {
        wall(p, cell, carved)
    } else if inside && [4, 9].contains(&cell.y) {
        PLANKS
    } else {
        roof(cell)
    }
}

/// Whether `p` is in the ledge between the floors, one voxel out from the walls.
fn is_ledge(p: IVec3) -> bool {
    let beside = |c: i32| c == OUTER_LO - 1 || c == OUTER_HI + 1;
    let along = |c: i32| (OUTER_LO..=OUTER_HI).contains(&c);

    (36..=37).contains(&p.y) && (beside(p.x) && along(p.z) || beside(p.z) && along(p.x))
}

/// The voxel at `p` in the outer walls, which is in 1 m cell `cell`.
fn wall(p: IVec3, cell: IVec3, carved: bool) -> Voxel {
    let is_outer = |c: i32| c == OUTER_LO || c == OUTER_HI;
    if carved && is_outer(p.x) && is_outer(p.z) {
        return AIR; // bevelled corner
    }

    // Along the wall in cells and voxels, and how deep in the wall. Corners belong to the walls
    // along z, but not to any opening.
    let runs_along_x = !(cell.x == LO || cell.x == HI);
    let is_corner = !runs_along_x && (cell.z == LO || cell.z == HI);
    let (along_cell, along, across) = if runs_along_x || is_corner {
        (cell.x, p.x, if is_corner { p.x } else { p.z })
    } else {
        (cell.z, p.z, p.x)
    };
    let depth = (across - OUTER_LO).min(OUTER_HI - across);

    let front = runs_along_x && cell.z == LO;
    if !is_corner && let Some(opening) = Opening::at(along_cell, cell.y, front) {
        let is_framed = carved && (1..=2).contains(&depth) && opening.is_frame(along, p.y);
        return if is_framed { TRIM } else { AIR };
    }

    // Recessed mortar lines: bricks 2 m long and 1 m tall, offset each row.
    let offset = if cell.y % 2 == 0 { 0 } else { 4 };
    let is_mortar = p.y % 4 == 0 || (along + offset) % 8 == 0;
    if carved && depth == 0 && is_mortar {
        return AIR;
    }
    BRICK
}

/// A door or window opening in a wall, in 1 m cells.
struct Opening {
    along: RangeInclusive<i32>,
    height: RangeInclusive<i32>,
    window: bool,
}

impl Opening {
    /// The opening that a wall's cell belongs to, if any. `along` is the cell's position along its
    /// wall. Only the `front` has a door.
    fn at(along: i32, height: i32, front: bool) -> Option<Self> {
        let door = Self {
            along: 14..=15,
            height: 5..=6,
            window: false,
        };
        let windows = [
            (12..=13, 7..=8),
            (16..=17, 7..=8),
            (12..=13, 10..=11),
            (16..=17, 10..=11),
        ]
        .map(|(along, height)| Self {
            along,
            height,
            window: true,
        });

        front
            .then_some(door)
            .into_iter()
            .chain(windows)
            .find(|opening| opening.along.contains(&along) && opening.height.contains(&height))
    }

    /// Whether voxel `along`, `y` of the wall is in the opening's frame: around it, though not
    /// under a door, and down the middle of a window.
    fn is_frame(&self, along: i32, y: i32) -> bool {
        let (left, right) = (self.along.start() * 4, self.along.end() * 4 + 3);
        let (bottom, top) = (self.height.start() * 4, self.height.end() * 4 + 3);

        along == left
            || along == right
            || y == top
            || self.window && (y == bottom || along == (left + right) / 2)
    }
}

/// A stepped gable roof, ridge along x, overhanging the gable walls by one cell.
fn roof(cell: IVec3) -> Voxel {
    let step = cell.y - 13;
    if !(0..=4).contains(&step) {
        return AIR;
    }
    let (low, high) = (LO + step, HI - step);

    if (LO - 1..=HI + 1).contains(&cell.x) && [low, high].contains(&cell.z) {
        ROOF
    } else if [LO, HI].contains(&cell.x) && (low..=high).contains(&cell.z) {
        BRICK
    } else {
        AIR
    }
}

/// Random voxels: air for half of them, and four materials for the others.
fn noise(p: IVec3) -> Voxel {
    // 21 bits of each coordinate, which also tells negative ones apart.
    let [x, y, z] = p.to_array().map(|c| u64::from(c as u32 & 0x1F_FFFF));
    let mut h = x | y << 21 | z << 42;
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
    /// The solid voxels around it, one mask for each of [`Face::ALL`].
    borders: [FaceMask; 6],
}

impl Centre {
    /// Returns the number of quads.
    pub fn mesh(&self, mesher: &mut ChunkMesher) -> usize {
        mesher.mesh(&self.chunk, &self.borders)
    }
}
