//! What voxels can be made of.
//!
//! This crate has no materials of its own. The game's plugins register them in a
//! [`MaterialRegistry`] under permanent text ids, and voxels hold numbers that only have a meaning
//! in one world, given by its [`WorldMaterials`].

use std::fmt;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::chunk::{AIR, Voxel};

/// The most bytes in a material's id.
pub const MAX_ID_BYTES: usize = 64;
/// The most materials in a world.
pub const MAX_MATERIALS: usize = 8192;

/// Something voxels can be made of. All materials are opaque and solid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Material {
    /// The mod and the material, such as `my_mod:copper_ore`: lower-case letters, digits and `_`.
    /// Saved worlds refer to it, so it must never change.
    pub id: String,
    /// For the player to read.
    pub name: String,
    /// In sRGB. Until there are textures.
    pub color: [u8; 3],
    /// Whether players can place it.
    pub placeable: bool,
}

impl Material {
    /// What stands in for a material whose mod is gone. Players can remove it.
    fn placeholder(id: &str) -> Self {
        Self {
            id: id.into(),
            name: format!("Missing: {id}"),
            color: [255, 0, 255],
            placeable: false,
        }
    }

    /// A material that players can place.
    pub fn new(id: impl Into<String>, name: impl Into<String>, color: [u8; 3]) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            color,
            placeable: true,
        }
    }
}

/// Every material this program knows, in the order they were registered.
#[derive(Clone, Debug, Default)]
pub struct MaterialRegistry {
    materials: Vec<Material>,
}

impl MaterialRegistry {
    /// Whether there's a material with this id.
    pub fn contains(&self, id: &str) -> bool {
        self.materials.iter().any(|m| m.id == id)
    }

    /// Adds a material. Its id must be well formed and new.
    pub fn register(&mut self, material: Material) -> Result<(), RegisterError> {
        if !is_valid_id(&material.id) {
            return Err(RegisterError::BadId(material.id));
        }
        if self.contains(&material.id) {
            return Err(RegisterError::Duplicate(material.id));
        }
        if self.materials.len() == MAX_MATERIALS {
            return Err(RegisterError::TooMany(material.id));
        }
        self.materials.push(material);
        Ok(())
    }
}

/// Whether `id` is `mod:name`, with lower-case letters, digits and `_` in both parts.
pub fn is_valid_id(id: &str) -> bool {
    let valid = |part: &str| {
        let mut bytes = part.bytes();
        !part.is_empty() && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    };
    id.len() <= MAX_ID_BYTES
        && id
            .split_once(':')
            .is_some_and(|(owner, name)| valid(owner) && valid(name))
}

/// Why something can't be registered. Holds its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegisterError {
    BadId(String),
    Duplicate(String),
    /// There are [`MAX_MATERIALS`] already.
    TooMany(String),
    /// A generator uses a material that isn't registered.
    UnknownMaterial {
        generator: String,
        material: String,
    },
    /// The default generator isn't registered.
    UnknownGenerator(String),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::BadId(id) => write!(
                f,
                "\"{id}\" isn't a valid id: it needs the form my_mod:my_name, with only \
                 lower-case letters, digits and _, and at most {MAX_ID_BYTES} bytes"
            ),
            RegisterError::Duplicate(id) => write!(f, "\"{id}\" is registered twice"),
            RegisterError::TooMany(id) => {
                write!(f, "\"{id}\" is one more than the {MAX_MATERIALS} allowed")
            }
            RegisterError::UnknownMaterial {
                generator,
                material,
            } => write!(
                f,
                "the generator \"{generator}\" uses \"{material}\", which isn't registered"
            ),
            RegisterError::UnknownGenerator(id) => {
                write!(f, "the default generator \"{id}\" isn't registered")
            }
        }
    }
}

impl std::error::Error for RegisterError {}

/// What each number in a world's voxels means. [`AIR`] isn't a material.
#[derive(Clone, Debug, Default)]
pub struct WorldMaterials {
    /// Material `n` is at `n - 1`.
    materials: Vec<Material>,
    numbers: FxHashMap<String, Voxel>,
}

impl WorldMaterials {
    /// The materials of a new world: all that are registered, numbered from 1 in that order.
    pub fn new(registry: &MaterialRegistry) -> Self {
        Self::numbered(registry.materials.clone())
    }

    /// The materials of a world that exists, from its list of ids. Those that aren't registered get a
    /// placeholder. `None` if the list is too long, or has an id that's badly formed or there twice.
    pub fn from_ids(registry: &MaterialRegistry, ids: &[String]) -> Option<Self> {
        let mut seen = FxHashSet::default();
        if ids.len() > MAX_MATERIALS || !ids.iter().all(|id| is_valid_id(id) && seen.insert(id)) {
            return None;
        }
        let known: FxHashMap<&str, &Material> =
            registry.materials.iter().map(|m| (&*m.id, m)).collect();
        let material = |id: &String| match known.get(&**id) {
            Some(material) => (*material).clone(),
            None => Material::placeholder(id),
        };
        Some(Self::numbered(ids.iter().map(material).collect()))
    }

    /// Adds the registered materials that the world doesn't have yet, after those it has. Returns
    /// how many, or an error if there's no room for them all.
    pub fn add_registered(&mut self, registry: &MaterialRegistry) -> Result<usize, RegisterError> {
        let before = self.materials.len();
        let new = registry
            .materials
            .iter()
            .filter(|m| self.number(&m.id).is_none());
        let new: Vec<_> = new.cloned().collect();
        if let Some(extra) = new.get(MAX_MATERIALS - before) {
            return Err(RegisterError::TooMany(extra.id.clone()));
        }
        self.materials.extend(new);
        *self = Self::numbered(std::mem::take(&mut self.materials));
        Ok(self.materials.len() - before)
    }

    /// The ids of materials that aren't registered in `registry`.
    pub fn missing<'a>(&'a self, registry: &MaterialRegistry) -> impl Iterator<Item = &'a str> {
        let ids = self.materials.iter().map(|m| &*m.id);
        ids.filter(|id| !registry.contains(id))
    }

    fn numbered(materials: Vec<Material>) -> Self {
        let numbers = (1..).zip(&materials).map(|(n, m)| (m.id.clone(), n));
        Self {
            numbers: numbers.collect(),
            materials,
        }
    }

    /// The ids of all materials, for [`from_ids`](Self::from_ids).
    pub fn ids(&self) -> Vec<String> {
        self.materials.iter().map(|m| m.id.clone()).collect()
    }

    /// The material with this number, if there is one. There is none for [`AIR`].
    pub fn get(&self, voxel: Voxel) -> Option<&Material> {
        self.materials.get(usize::from(voxel).checked_sub(1)?)
    }

    /// The number of the material with this id.
    pub fn number(&self, id: &str) -> Option<Voxel> {
        self.numbers.get(id).copied()
    }

    /// Every material with its number, in order.
    pub fn iter(&self) -> impl Iterator<Item = (Voxel, &Material)> {
        (AIR + 1..).zip(&self.materials)
    }

    /// The materials players can place, with their numbers, in order.
    pub fn placeable(&self) -> impl Iterator<Item = (Voxel, &Material)> {
        self.iter().filter(|(_, material)| material.placeable)
    }
}

/// Materials for this crate's own tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub const STONE: Voxel = 1;
    pub const WOOD: Voxel = 5;
    pub const BRICK: Voxel = 6;
    pub const WHITE: Voxel = 7;
    /// How many there are. Players can place all but the last.
    pub const COUNT: Voxel = 9;

    pub fn materials() -> WorldMaterials {
        let mut registry = MaterialRegistry::default();
        for i in 1..=COUNT {
            let mut material = Material::new(format!("test:m{i}"), format!("M{i}"), [0; 3]);
            material.placeable = i < COUNT;
            registry.register(material).unwrap();
        }
        WorldMaterials::new(&registry)
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::*, *};

    fn register(ids: &[&str]) -> Result<MaterialRegistry, RegisterError> {
        let mut registry = MaterialRegistry::default();
        for id in ids {
            registry.register(Material::new(*id, "Name", [0; 3]))?;
        }
        Ok(registry)
    }

    #[test]
    fn ids_are_checked() {
        let longest = format!("a:{}", "x".repeat(MAX_ID_BYTES - 2));
        for good in ["base:stone", "my_mod2:copper_ore", &longest] {
            assert!(register(&[good]).is_ok(), "{good}");
        }
        let too_long = format!("{longest}x");
        for bad in [
            "", "stone", ":", "a:", ":a", "a:b:c", "A:b", "a:b c", "a:é", "a:b-c", &too_long,
        ] {
            assert_eq!(
                register(&[bad]).unwrap_err(),
                RegisterError::BadId(bad.into())
            );
        }
        assert_eq!(
            register(&["a:b", "a:c", "a:b"]).unwrap_err(),
            RegisterError::Duplicate("a:b".into())
        );
    }

    #[test]
    fn saved_lists_decide_the_numbers() {
        let registry = register(&["a:a", "a:b", "a:c"]).unwrap();
        let list = |ids: &[&str]| {
            let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
            WorldMaterials::from_ids(&registry, &ids)
        };
        let materials = list(&["a:c", "a:a"]).unwrap();
        assert_eq!(materials.number("a:c"), Some(1));
        assert_eq!(materials.number("a:a"), Some(2));
        assert_eq!(materials.number("a:b"), None);
        assert_eq!(materials.get(1).unwrap().id, "a:c");
        assert!(materials.get(3).is_none());
        assert_eq!(materials.ids(), ["a:c", "a:a"]);

        let too_many: Vec<_> = (0..=MAX_MATERIALS).map(|i| format!("a:m{i}")).collect();
        let too_many: Vec<_> = too_many.iter().map(|id| &**id).collect();
        for impossible in [
            &["a:a", "a:a"][..],
            &["a:d", "a:d"],
            &["a:a", ""],
            &too_many,
        ] {
            assert!(list(impossible).is_none());
        }
    }

    #[test]
    fn worlds_outlive_mods() {
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let registry = register(&["new:x", "a:a", "new:y"]).unwrap();
        let mut materials = WorldMaterials::from_ids(&registry, &ids(&["a:a", "gone:b"])).unwrap();
        let placeholder = materials.get(2).unwrap().clone();
        assert_eq!(placeholder.name, "Missing: gone:b");
        assert_eq!(
            materials.placeable().map(|(n, _)| n).collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(materials.missing(&registry).collect::<Vec<_>>(), ["gone:b"]);

        assert_eq!(materials.add_registered(&registry), Ok(2));
        assert_eq!(materials.ids(), ["a:a", "gone:b", "new:x", "new:y"]);
        assert_eq!(materials.number("new:y"), Some(4));
        assert_eq!(materials.get(2), Some(&placeholder));
        assert_eq!(materials.add_registered(&registry), Ok(0));

        // There's room for one of the two.
        let full: Vec<_> = (1..MAX_MATERIALS).map(|i| format!("gone:m{i}")).collect();
        let mut materials = WorldMaterials::from_ids(&registry, &full).unwrap();
        let error = materials.add_registered(&registry).unwrap_err();
        assert_eq!(error, RegisterError::TooMany("a:a".into()));
        assert_eq!(materials.ids(), full);
        let one = register(&["new:x"]).unwrap();
        assert_eq!(materials.add_registered(&one), Ok(1));
    }

    #[test]
    fn there_is_a_limit() {
        let mut registry = MaterialRegistry::default();
        let material = |i| Material::new(format!("a:m{i}"), "", [0; 3]);
        for i in 0..MAX_MATERIALS {
            registry.register(material(i)).unwrap();
        }
        assert!(matches!(
            registry.register(material(MAX_MATERIALS)),
            Err(RegisterError::TooMany(_))
        ));
        let last = WorldMaterials::new(&registry).iter().last().unwrap().0;
        assert_eq!(usize::from(last), MAX_MATERIALS);
    }

    #[test]
    fn numbers_and_ids_match() {
        let registry = register(&["b:x", "a:y", "b:a"]).unwrap();
        let world = WorldMaterials::new(&registry);
        for (number, id) in [(1, "b:x"), (2, "a:y"), (3, "b:a")] {
            assert_eq!(world.number(id), Some(number));
            assert_eq!(world.get(number).unwrap().id, id);
        }
        assert_eq!(world.number("a:x"), None);
        assert!(world.get(AIR).is_none() && world.get(4).is_none());
        assert!(world.get(Voxel::MAX).is_none());
    }

    #[test]
    fn some_materials_are_not_for_players() {
        let world = materials();
        assert_eq!(world.iter().count(), usize::from(COUNT));
        assert!(world.placeable().map(|(n, _)| n).eq(1..COUNT));
    }
}
