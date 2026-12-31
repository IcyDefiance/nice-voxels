//! The hills, which are a wasm module. Their source is in `mods/hills`, and this crate's build script
//! builds it.

use bevy::prelude::*;
use nice_voxels_modding::{Generator, RegisterExt};
use nice_voxels_wasm_host::Program;
use std::sync::LazyLock;

/// Makes the hills available, as `base:hills`.
pub fn plugin(app: &mut App) {
    app.register_generator(hills());
}

/// The ids of the materials the hills are made of, in the order that the module expects them.
const MATERIALS: [&str; 4] = ["base:stone", "base:dirt", "base:grass", "base:snow"];

/// The module. Compiling it takes a moment, so that's only done once.
static PROGRAM: LazyLock<Program> = LazyLock::new(|| {
    let module = include_bytes!(env!("HILLS_MODULE"));
    Program::new(module).expect("it was built together with this crate")
});

/// Rolling hills, with mountains when there's enough relief.
pub fn hills() -> Generator {
    PROGRAM.generator("base:hills", MATERIALS)
}

#[cfg(test)]
mod tests {
    use nice_voxels_modding::MaterialRegistry;
    use nice_voxels_world::{
        AIR, CHUNK_SIZE, CHUNK_VOLUME, ChunkPos, ChunkSource, Face, VOXEL_SIZE_F32, ground,
        position,
    };

    use super::*;

    /// The height above which there's snow, in voxels.
    const SNOW_HEIGHT: i32 = 280;

    fn materials() -> MaterialRegistry {
        let mut materials = MaterialRegistry::default();
        // Other numbers than usual.
        for material in crate::blocks::materials().into_iter().rev() {
            materials.register(material).unwrap();
        }
        materials
    }

    fn terrain(seed: u64, relief: f32) -> Box<dyn ChunkSource> {
        hills().build(seed, relief, &materials())
    }

    /// Chunks around the surface at several levels.
    fn positions(terrain: &dyn ChunkSource) -> Vec<(u32, ChunkPos)> {
        let mut out = Vec::new();
        for level in 0..6 {
            for (x, z) in [(0, 0), (-3, 2), (40, -17)] {
                let size = CHUNK_SIZE as i32;
                let y = ground(terrain, (x * size) << level, (z * size) << level) >> level;
                for dy in -1..=1 {
                    out.push((level, ChunkPos::new(x, y.div_euclid(size) + dy, z)));
                }
            }
        }
        out
    }

    /// If this fails, worlds that players have can't be loaded any more. Give the changed generator
    /// a new id, and keep this one.
    #[test]
    fn stays_the_same() {
        let fingerprint = hills().fingerprint().unwrap();
        assert_eq!(fingerprint, 0x7D80_400D_FDFE_6AC4, "{fingerprint:#x}");
    }

    #[test]
    fn is_made_of_the_right_materials() {
        let materials = materials();
        let terrain = terrain(1, 300.0);
        let height = |x, z| ground(&*terrain, x, z);
        let id = |x: i32, z: i32, depth: i32| {
            let at = ivec3(x, height(x, z) - depth, z);
            &*materials.get(terrain.voxel(0, at)).unwrap().id
        };
        assert_eq!(id(0, 0, 5), "base:dirt");
        assert_eq!(id(0, 0, 100), "base:stone");
        let columns = (0..400).map(|i| (i * 100, i * 37));
        let (high, low): (Vec<_>, Vec<_>) = columns.partition(|&(x, z)| height(x, z) > SNOW_HEIGHT);
        assert!(!high.is_empty() && !low.is_empty());
        assert!(high.iter().all(|&(x, z)| id(x, z, 1) == "base:snow"));
        assert!(low.iter().all(|&(x, z)| id(x, z, 1) == "base:grass"));
    }

    /// Also shows that the message of a panic gets from a module to the game.
    #[test]
    fn a_wrong_number_of_materials_is_an_error() {
        let generator = PROGRAM.generator("base:hills", ["base:stone"]);
        let reason = generator.fingerprint().unwrap_err().reason;
        let expected = "the hills are made of 4 materials, not 1";
        assert!(reason.ends_with(expected), "{reason}");
    }

    #[test]
    fn different_seeds_differ() {
        let heights = |seed| {
            let t = terrain(seed, 30.0);
            (0..100).map(|i| ground(&*t, i * 37, i)).collect::<Vec<_>>()
        };
        assert_ne!(heights(1), heights(2));
        // Seeds that differ only in the high bits differ too.
        assert_ne!(heights(1), heights(1 | 1 << 40));
    }

    #[test]
    fn face_masks_match_chunks() {
        let terrain = terrain(3, 300.0);
        for (level, pos) in positions(&*terrain) {
            let chunk = terrain.chunk(level, pos);
            for face in Face::ALL {
                assert_eq!(
                    terrain.face_mask(level, pos, face),
                    chunk.face_mask(face),
                    "level {level}, chunk {pos:?}, {face:?}"
                );
            }
        }
    }

    #[test]
    fn single_voxels_match_chunks() {
        let terrain = terrain(3, 300.0);
        for (level, pos) in positions(&*terrain) {
            let chunk = terrain.chunk(level, pos);
            for i in (0..CHUNK_VOLUME).step_by(97) {
                let l = position(i);
                let p = pos.origin() + l.as_ivec3();
                assert_eq!(
                    terrain.voxel(level, p),
                    chunk.get(l),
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
            assert!(range.len() as f32 <= relief / VOXEL_SIZE_F32 + 4.0);
            for i in 0..2_000 {
                let height = |y| ivec3(i * 113, y, i * -71);
                assert_ne!(terrain.voxel(0, height(range.start - 1)), AIR);
                assert_eq!(terrain.voxel(0, height(range.end - 1)), AIR);
            }
        }
    }
}
