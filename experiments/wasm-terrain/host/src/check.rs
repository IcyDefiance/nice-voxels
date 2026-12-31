//! Checks that wasm gives exactly the voxels of the game's own terrain.

use nice_voxels_base::terrain::{self, Hills};
use nice_voxels_world::{
    CHUNK_SIZE, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, Face, Generator, position,
};
use rayon::prelude::*;

use crate::component::ComponentMod;
use crate::module::{Mod, Program, Setup};
use crate::source::{Direct, Instances};
use crate::{RELIEF, SEED, materials, native};

const LEVELS: u32 = 8;
/// Columns of chunks for each world and level.
const COLUMNS: u64 = 60;

pub fn run() {
    for simd in [false, true] {
        let program = Program::new(Setup {
            simd,
            ..Setup::default()
        })
        .unwrap();
        let worlds = [(1, 30.0), (2, 30.0), (3, 300.0), (u64::MAX, 1000.0)];
        let work: Vec<_> = worlds
            .into_iter()
            .flat_map(|world| (0..LEVELS).map(move |level| (world, level)))
            .collect();

        let mixed: usize = work
            .par_iter()
            .map(|&((seed, relief), level)| {
                let hills = Hills::new(seed, relief, materials());
                let mut module = program.start(seed, relief, materials()).unwrap();
                chunks(&hills, level)
                    .filter(|&pos| compare(&hills, &mut module, level, pos))
                    .count()
            })
            .sum();
        let total = work.len() * COLUMNS as usize * 5;
        println!(
            "simd {simd}: {total} chunks are the same, {mixed} of them with several materials"
        );

        let expected = terrain::hills().fingerprint();
        let ids = ["base:stone", "base:dirt", "base:grass", "base:snow"];
        let generator = Generator::new("base:hills", ids, move |seed, relief, materials| Direct {
            instances: Instances::new(&program, 1, seed, relief, materials),
            surface: Hills::new(seed, relief, materials).surface_range(),
        });
        assert_eq!(generator.fingerprint(), expected);
        println!("simd {simd}: the fingerprint is the same, {expected:#X}");
    }

    let hills = native();
    let mut component = ComponentMod::new().unwrap();
    for pos in chunks(&hills, 0) {
        let voxels = component.copied(0, pos);
        let chunk = match bytemuck::TransparentWrapper::wrap_slice(&voxels) {
            [voxel] => Chunk::Uniform(*voxel),
            voxels => Chunk::from_dense(voxels),
        };
        assert_same(&chunk, &hills.chunk(0, pos));
    }
    println!("component: the same (seed {SEED}, relief {RELIEF})");
}

/// Five chunks around the ground, in columns that are up to 10,000 chunks from the middle.
fn chunks(hills: &Hills, level: u32) -> impl Iterator<Item = ChunkPos> {
    let size = CHUNK_SIZE as i32;
    (0..COLUMNS).flat_map(move |i| {
        let random = (i + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15 ^ u64::from(level) << 40);
        let far = 10_000 >> level;
        let [x, z] = [random >> 40, random >> 16].map(|r| (r as i32 & 0xFF_FFFF) % (2 * far) - far);
        let ground = hills.height((x * size) << level, (z * size) << level) >> level;
        (-2..=2).map(move |dy| ChunkPos::new(x, ground.div_euclid(size) + dy, z))
    })
}

/// Checks every way to get a chunk. Returns whether it has more than one material.
fn compare(hills: &Hills, module: &mut Mod, level: u32, pos: ChunkPos) -> bool {
    let expected = hills.chunk(level, pos);
    assert_same(&module.chunk(level, pos), &expected);

    let runs = module.leave_runs(level, pos);
    assert_same(&module.take_runs(runs), &expected);

    let bytes = expected.to_bytes();
    let palette = module.leave_palette(level, pos);
    let (words, counts) = module.take_palette(palette);
    if expected.bits() > 0 {
        let words = words.iter().flat_map(|word| word.to_le_bytes());
        assert!(
            bytes[bytes.len() - words.clone().count()..]
                .iter()
                .copied()
                .eq(words)
        );
        assert_eq!(counts.iter().sum::<u32>(), CHUNK_VOLUME as u32);
    }

    module.column(level, pos.x, pos.z);
    assert_same(&module.chunk_from_column(level, pos.y), &expected);

    for face in Face::ALL {
        let mask = expected.face_mask(face);
        assert_eq!(module.face_mask(level, pos, face as u32), mask);
        module.column(level, pos.x, pos.z);
        assert_eq!(
            module.face_mask_from_column(level, pos.y, face as u32),
            mask
        );
    }

    for i in (0..CHUNK_VOLUME).step_by(1009) {
        let p = pos.origin() + position(i).as_ivec3();
        assert_eq!(
            module.voxel(level, p.x, p.y, p.z),
            expected.get(position(i))
        );
        if level == 0 {
            let end = p + 5;
            assert_eq!(module.any_solid(p, end), hills.any_solid(p, end));
        }
    }

    expected.bits() > 0
}

fn assert_same(actual: &Chunk, expected: &Chunk) {
    assert!(actual.to_bytes() == expected.to_bytes());
}
