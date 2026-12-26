//! Terrain generators, and everything the game's plugins registered.

use std::fmt;
use std::sync::{Arc, OnceLock};

use glam::IVec3;

use crate::chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Voxel};
use crate::material::{MaterialRegistry, RegisterError, is_valid_id};
use crate::positions::{ChunkPos, LocalPos, split};
use crate::source::ChunkSource;

/// Seed and relief of the terrain that fingerprints are made from.
const SAMPLE: (u64, f32) = (42, 300.0);
/// Columns of chunks to sample at each level, and how many levels.
const SAMPLE_COLUMNS: [(i32, i32); 3] = [(0, 0), (-3, 2), (40, -17)];
const SAMPLE_LEVELS: u32 = 6;

type Build = dyn Fn(u64, f32, &[Voxel]) -> Box<dyn ChunkSource> + Send + Sync;

/// A way to make terrain.
///
/// Saved worlds and joining clients hold only what differs from the terrain, so everyone has to
/// generate the same, always. **Once released, a generator must never give different voxels for the
/// same input.** Register a changed one under a new id, and keep the old one.
#[derive(Clone)]
pub struct Generator {
    id: String,
    materials: Vec<String>,
    build: Arc<Build>,
    fingerprint: OnceLock<u64>,
}

impl Generator {
    /// A generator with an id such as `my_mod:islands`, and the ids of the materials it uses.
    ///
    /// `build` makes the terrain of one world, from its seed, the metres between the lowest and
    /// highest possible ground, and the numbers of its materials, in the order given here.
    pub fn new<const N: usize, S: ChunkSource + 'static>(
        id: impl Into<String>,
        materials: [&str; N],
        build: impl Fn(u64, f32, [Voxel; N]) -> S + Send + Sync + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            materials: materials.map(String::from).into(),
            build: Arc::new(move |seed, relief, numbers| {
                let numbers = numbers.try_into().expect("there's a number for each id");
                Box::new(build(seed, relief, numbers))
            }),
            fingerprint: OnceLock::new(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The terrain of a world. `materials` must be of the same [`Registry`].
    pub fn build(
        &self,
        seed: u64,
        relief: f32,
        materials: &MaterialRegistry,
    ) -> Box<dyn ChunkSource> {
        let number = |id: &String| {
            let number = materials.number(id);
            number.unwrap_or_else(|| panic!("there is no \"{id}\", which {} uses", self.id))
        };
        let numbers: Vec<Voxel> = self.materials.iter().map(number).collect();
        (self.build)(seed, relief, &numbers)
    }

    /// A hash of sample terrain, to notice a generator that changed, or a computer that calculates
    /// differently. It can miss a change to something rare.
    ///
    /// Materials count by their place in the generator's list, so neither their ids nor their
    /// numbers matter. Worked out the first time it's asked for.
    pub fn fingerprint(&self) -> u64 {
        *self.fingerprint.get_or_init(|| {
            let numbers = (1..).map(Voxel::from_number);
            let numbers: Vec<Voxel> = numbers.take(self.materials.len()).collect();
            let (seed, relief) = SAMPLE;
            hash_samples(&*(self.build)(seed, relief, &numbers))
        })
    }
}

/// The FNV-1a hash, which is the same on every computer.
pub(crate) struct Fnv(pub u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xCBF2_9CE4_8422_2325)
    }
}

impl Fnv {
    pub fn add(&mut self, bytes: impl IntoIterator<Item = u8>) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
        }
    }
}

/// A hash of the voxels in chunks around the ground.
fn hash_samples(source: &dyn ChunkSource) -> u64 {
    let size = CHUNK_SIZE as i32;
    let mut hash = Fnv::default();
    let mut voxels = vec![AIR; CHUNK_VOLUME];
    for level in 0..SAMPLE_LEVELS {
        for (x, z) in SAMPLE_COLUMNS {
            let ground = ground(source, (x * size) << level, (z * size) << level) >> level;
            for dy in -1..=1 {
                let pos = ChunkPos::new(x, ground.div_euclid(size) + dy, z);
                source.chunk(level, pos).unpack(&mut voxels);

                // By runs, as that's much faster than each voxel by itself.
                for run in voxels.chunk_by(|a, b| a == b) {
                    hash.add(run[0].number().to_le_bytes());
                    hash.add((run.len() as u32).to_le_bytes());
                }
            }
        }
    }
    hash.0
}

/// The height above the highest solid voxel in a column. Uses only whole chunks, as reading single
/// voxels is slow for sources that don't have their own way to do it.
fn ground(source: &dyn ChunkSource, x: i32, z: i32) -> i32 {
    let range = source.surface_range();
    let (mut pos, l) = split(IVec3::new(x, range.end, z));
    while (pos.y + 1) * CHUNK_SIZE as i32 > range.start {
        let chunk = source.chunk(0, pos);
        let solid = |y: &usize| chunk.get(LocalPos::new(l.x, *y, l.z)) != AIR;
        if let Some(y) = (0..CHUNK_SIZE).rev().find(solid) {
            return pos.origin().y + y as i32 + 1;
        }
        pos = pos - IVec3::Y;
    }
    range.start
}

/// Everything the game's plugins registered. It no longer changes.
pub struct Registry {
    materials: MaterialRegistry,
    generators: Vec<Generator>,
    default_generator: usize,
}

impl Registry {
    /// `default_generator` is the id of the one that worlds use.
    pub fn new(
        mut materials: MaterialRegistry,
        generators: Vec<Generator>,
        default_generator: &str,
    ) -> Result<Self, RegisterError> {
        materials.resolve_renames()?;
        for (i, generator) in generators.iter().enumerate() {
            let id = &generator.id;
            if !is_valid_id(id) {
                return Err(RegisterError::BadId(id.clone()));
            }
            if generators[..i].iter().any(|g| g.id == *id) {
                return Err(RegisterError::Duplicate(id.clone()));
            }
            if let Some(missing) = generator.materials.iter().find(|m| !materials.contains(m)) {
                return Err(RegisterError::UnknownMaterial {
                    generator: id.clone(),
                    material: missing.clone(),
                });
            }
        }
        let default = generators.iter().position(|g| g.id == default_generator);
        Ok(Self {
            default_generator: default
                .ok_or_else(|| RegisterError::UnknownGenerator(default_generator.into()))?,
            materials,
            generators,
        })
    }

    pub fn materials(&self) -> &MaterialRegistry {
        &self.materials
    }

    /// The generator with this id.
    pub fn generator(&self, id: &str) -> Option<&Generator> {
        self.generators.iter().find(|g| g.id == id)
    }

    /// The generator of new worlds.
    pub fn default_generator(&self) -> &Generator {
        &self.generators[self.default_generator]
    }
}

impl fmt::Debug for Registry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let generators: Vec<_> = self.generators.iter().map(Generator::id).collect();
        f.debug_struct("Registry")
            .field("materials", &self.materials)
            .field("generators", &generators)
            .field("default_generator", &self.default_generator().id)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bumps::Bumps;
    use crate::chunk::Chunk;
    use crate::material::Material;
    use crate::positions::VoxelPos;

    const IDS: [&str; 3] = ["test:stone", "test:dirt", "test:grass"];

    fn bumps(id: &str) -> Generator {
        Generator::new(id, IDS, Bumps::with_materials)
    }

    fn materials(ids: &[&str]) -> MaterialRegistry {
        let mut registry = MaterialRegistry::default();
        for id in ids {
            registry.register(Material::new(*id, "", [0; 3])).unwrap();
        }
        registry
    }

    #[test]
    fn generators_get_their_materials() {
        let ids = ["test:grass", "test:other", "test:stone", "test:dirt"];
        let materials = materials(&ids);
        let source = bumps("test:bumps").build(1, 30.0, &materials);
        let top = ground(&*source, 5, 9) - 1;
        let id = |y| {
            &*materials
                .get(source.voxel(0, IVec3::new(5, y, 9)))
                .unwrap()
                .id
        };
        assert_eq!(top + 1, Bumps::new(1, 30.0).height(5, 9));
        assert_eq!(id(top), "test:grass");
        assert_eq!(id(top - 1), "test:dirt");
        assert_eq!(id(top - 100), "test:stone");
    }

    #[test]
    fn fingerprints_show_changes_but_not_names() {
        let original = bumps("test:bumps").fingerprint();
        let renamed = Generator::new("a:b", ["a:c", "a:d", "a:e"], Bumps::with_materials);
        assert_eq!(renamed.fingerprint(), original);
        let steeper = Generator::new("test:bumps", IDS, |seed, relief, materials| {
            Bumps::with_materials(seed, relief * 1.01, materials)
        });
        assert_ne!(steeper.fingerprint(), original);
        let swapped = Generator::new("test:bumps", IDS, |seed, relief, [a, b, c]| {
            Bumps::with_materials(seed, relief, [b, a, c])
        });
        assert_ne!(swapped.fingerprint(), original);
    }

    /// Terrain with the same voxels, but another palette in each chunk.
    struct OtherPalettes(Bumps);

    impl ChunkSource for OtherPalettes {
        fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
            let mut chunk = self.0.chunk(level, pos);
            let voxel = chunk.get(LocalPos::ZERO);
            chunk.set(LocalPos::ZERO, Voxel::from_number(99));
            chunk.set(LocalPos::ZERO, voxel);

            chunk
        }

        fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
            self.0.voxel(level, p)
        }

        fn surface_range(&self) -> std::ops::Range<i32> {
            self.0.surface_range()
        }
    }

    #[test]
    fn fingerprints_dont_depend_on_how_chunks_are_stored() {
        let original = bumps("test:bumps").fingerprint();
        let other = Generator::new("test:bumps", IDS, |seed, relief, materials| {
            OtherPalettes(Bumps::with_materials(seed, relief, materials))
        });
        assert_eq!(other.fingerprint(), original);
    }

    #[test]
    fn registries_are_checked() {
        let registry = |generators: &[&str], default: &str| {
            let generators = generators.iter().map(|id| bumps(id)).collect();
            Registry::new(materials(&IDS), generators, default)
        };
        let registered = registry(&["a:a", "a:b"], "a:b").unwrap();
        assert_eq!(registered.default_generator().id(), "a:b");
        assert_eq!(registered.generator("a:b").unwrap().id(), "a:b");
        assert!(registered.generator("a:x").is_none());
        for (generators, default, error) in [
            (&["Bad"][..], "Bad", RegisterError::BadId("Bad".into())),
            (
                &["a:a", "a:a"],
                "a:a",
                RegisterError::Duplicate("a:a".into()),
            ),
            (
                &["a:a"],
                "a:b",
                RegisterError::UnknownGenerator("a:b".into()),
            ),
        ] {
            assert_eq!(registry(generators, default).unwrap_err(), error);
        }
        assert_eq!(
            Registry::new(materials(&IDS[..2]), vec![bumps("a:a")], "a:a").unwrap_err(),
            RegisterError::UnknownMaterial {
                generator: "a:a".into(),
                material: "test:grass".into()
            }
        );
    }
}
