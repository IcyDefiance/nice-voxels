//! What voxels can be made of.
//!
//! The game's plugins register their materials in a [`MaterialRegistry`] under permanent text ids.
//! Voxels hold numbers, which follow from the order of registering:
//!
//! | Number    | Meaning                                                   |
//! | --------- | --------------------------------------------------------- |
//! | 0         | [`AIR`], which isn't a material and isn't in the registry |
//! | 1         | [`MISSING`], which replaces materials whose mod is gone   |
//! | 2 onwards | what plugins registered, in that order                    |
//!
//! So numbers only have a meaning within one build of the game. Saved worlds have a list of ids to
//! go with theirs, and [`renumber`](MaterialRegistry::renumber) brings them up to date when they're
//! opened. For example:
//!
//! | Saved number | Saved id                            | New number  |
//! | ------------ | ----------------------------------- | ----------- |
//! | 2            | `base:stone`, now registered later  | 3           |
//! | 3            | `my_mod:old_ore`, renamed since     | 9           |
//! | 4            | `gone:brick`, whose mod was removed | 1, for good |

use crate::chunk::{AIR, Voxel};
use crate::diff::{ChunkDiff, ChunkDiffs};
use crate::edit::{EditCommand, EditOp};
use crate::generator::Fnv;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::fmt;
use thiserror::Error;

/// The most bytes in the id of a material or generator. A generator's id must fit in the start of a
/// save, which is all that the list of worlds reads.
pub const MAX_ID_BYTES: usize = 64;

/// The most materials there can be, including [`MISSING`]. Numbers up to here take at most two bytes
/// in a message. With three, what changed in a single chunk might not fit in one.
pub const MAX_MATERIALS: usize = (1 << 14) - 1;

/// The number of the material that replaces those whose mod is gone. Every registry has it.
pub const MISSING: Voxel = Voxel::from_number(1);

const MISSING_ID: MaterialId = MaterialId::new("base:missing");

/// The permanent id of a material: its mod and its name, such as `my_mod:copper_ore`.
///
/// A mod has a public constant for each of its materials, which other mods use to refer to it.
/// That way, a wrong or badly formed id doesn't compile:
///
/// ```
/// use nice_voxels_world::MaterialId;
///
/// pub const COPPER_ORE: MaterialId = MaterialId::new("my_mod:copper_ore");
/// ```
///
/// ```compile_fail
/// # use nice_voxels_world::MaterialId;
/// pub const COPPER_ORE: MaterialId = MaterialId::new("Copper ore");
/// ```
///
/// The material is only there if its mod is in the game, which is checked when the game starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MaterialId(&'static str);

impl MaterialId {
    /// # Panics
    ///
    /// If `id` isn't [valid](is_valid_id). In a constant, that's a compile error.
    #[track_caller]
    pub const fn new(id: &'static str) -> Self {
        assert!(
            is_valid_id(id),
            "an id needs the form my_mod:my_name, with only lower-case letters, digits and _, and at \
             most 64 bytes"
        );
        Self(id)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for MaterialId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Something voxels can be made of. All materials are opaque and solid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Material {
    /// Saved worlds refer to it, so changing it needs a [`rename`](MaterialRegistry::rename).
    pub id: MaterialId,
    /// For the player to read.
    pub name: String,
    /// In sRGB. Until there are textures.
    pub color: [u8; 3],
    /// Whether players can place it.
    pub placeable: bool,
}

impl Material {
    /// A material that players can place. For one they can't, set [`placeable`](Self::placeable) to
    /// false afterwards.
    pub fn new(id: MaterialId, name: impl Into<String>, color: [u8; 3]) -> Self {
        Self {
            id,
            name: name.into(),
            color,
            placeable: true,
        }
    }
}

/// Every material this program knows, and what the numbers in voxels mean. [`AIR`] isn't a material.
#[derive(Clone, Debug)]
pub struct MaterialRegistry {
    /// Material `n` is at `n - 1`, as 0 is air, which isn't in here.
    materials: Vec<Material>,
    /// By id.
    numbers: FxHashMap<&'static str, Voxel>,
    /// From old ids to new ones. Once resolved, each leads straight to a registered material.
    renames: FxHashMap<String, MaterialId>,
}

/// Only has [`MISSING`].
impl Default for MaterialRegistry {
    fn default() -> Self {
        let mut missing = Material::new(MISSING_ID, "Missing", [255, 0, 255]);
        missing.placeable = false;
        Self {
            numbers: FxHashMap::from_iter([(missing.id.as_str(), MISSING)]),
            materials: vec![missing],
            renames: FxHashMap::default(),
        }
    }
}

impl MaterialRegistry {
    /// Adds a material, with the next number. Its id must be new.
    pub fn register(&mut self, material: Material) -> Result<(), RegisterError> {
        if self.contains(material.id) {
            return Err(RegisterError::Duplicate(material.id.to_string()));
        }
        if self.materials.len() == MAX_MATERIALS {
            return Err(RegisterError::TooMany(material.id.to_string()));
        }

        let number = Voxel::from_number(self.materials.len() as u16 + 1);
        self.numbers.insert(material.id.as_str(), number);
        self.materials.push(material);

        Ok(())
    }

    /// Says that the material `new` used to be called `old`, so that saved worlds keep it. `new` may
    /// have been renamed again. A rename should stay for as long as there may be worlds with `old`.
    pub fn rename(&mut self, old: &str, new: MaterialId) -> Result<(), RegisterError> {
        if !is_valid_id(old) {
            return Err(RegisterError::BadId(old.into()));
        }

        if self.renames.contains_key(old) {
            return Err(RegisterError::RenamedTwice(old.into()));
        }

        self.renames.insert(old.into(), new);

        Ok(())
    }

    /// Makes every rename lead straight to a registered material, once everything is registered.
    pub(crate) fn resolve_renames(&mut self) -> Result<(), RegisterError> {
        let mut resolved = FxHashMap::default();

        for (old, &(mut new)) in &self.renames {
            if self.numbers.contains_key(old.as_str()) {
                return Err(RegisterError::RenamedButRegistered(old.clone()));
            }

            let mut steps = 1;

            while let Some(&next) = self.renames.get(new.as_str()) {
                new = next;
                steps += 1;

                if steps > self.renames.len() {
                    return Err(RegisterError::RenamedInCircle(old.clone()));
                }
            }

            if !self.contains(new) {
                return Err(RegisterError::RenamedToUnknown {
                    old: old.clone(),
                    new: new.to_string(),
                });
            }

            resolved.insert(old.clone(), new);
        }

        self.renames = resolved;

        Ok(())
    }

    /// Whether there's a material with this id.
    pub fn contains(&self, id: MaterialId) -> bool {
        self.numbers.contains_key(id.as_str())
    }

    /// The material with this number, if there is one. There is none for [`AIR`].
    pub fn get(&self, voxel: Voxel) -> Option<&Material> {
        self.materials
            .get(usize::from(voxel.number()).checked_sub(1)?)
    }

    /// The number of the material with this id.
    pub fn number(&self, id: MaterialId) -> Option<Voxel> {
        self.numbers.get(id.as_str()).copied()
    }

    /// Every material with its number, in order.
    pub fn iter(&self) -> impl Iterator<Item = (Voxel, &Material)> {
        (1..).map(Voxel::from_number).zip(&self.materials)
    }

    /// The materials players can place, with their numbers, in order.
    pub fn placeable(&self) -> impl Iterator<Item = (Voxel, &Material)> {
        self.iter().filter(|(_, material)| material.placeable)
    }

    /// The ids of all materials in order, to save next to voxels for [`renumber`](Self::renumber).
    pub fn ids(&self) -> Vec<String> {
        self.materials.iter().map(|m| m.id.to_string()).collect()
    }

    /// A hash of every material and its number, to notice a server or client with other mods.
    pub fn fingerprint(&self) -> u64 {
        let mut hash = Fnv::default();

        for material in &self.materials {
            // Names every field, so that a new one can't be forgotten here.
            let Material {
                id,
                name,
                color,
                placeable,
            } = material;

            for text in [id.as_str(), name] {
                hash.add(text.bytes());
                // Marks the end, as it's never in a text.
                hash.add([0xFF]);
            }

            hash.add(*color);
            hash.add([u8::from(*placeable)]);
        }

        hash.0
    }

    /// Changes the numbers in a saved world, in the edits made to it since, and in `others`, to those
    /// of this registry. `ids` is the list saved with the world: the first is what 1 meant.
    ///
    /// Renamed materials are found under their new ids. Those that aren't registered become
    /// [`MISSING`], for good. Returns the ids of those that were in use.
    ///
    /// `None` if the list is too long, has an id that's badly formed or there twice, or lacks a
    /// number that's in use. Some numbers may have changed by then.
    pub fn renumber(
        &self,
        ids: &[String],
        diffs: &mut ChunkDiffs,
        edits: &mut [EditCommand],
        others: Vec<&mut Voxel>,
    ) -> Option<Vec<String>> {
        let mut seen = FxHashSet::default();

        if ids.len() > MAX_MATERIALS || !ids.iter().all(|id| is_valid_id(id) && seen.insert(id)) {
            return None;
        }

        let number = |id: &String| {
            let id = self.renames.get(id).map_or(id.as_str(), |new| new.as_str());
            self.numbers.get(id).copied().unwrap_or(MISSING)
        };

        let numbers: Vec<Voxel> = ids.iter().map(number).collect();
        let mut lost = BTreeSet::new();

        let placed = edits.iter_mut().filter_map(|edit| match &mut edit.op {
            EditOp::Place(voxel) => Some(voxel),
            EditOp::Remove => None,
        });

        let in_chunks = diffs.values_mut().flat_map(ChunkDiff::voxels_mut);

        let voxels = in_chunks.chain(placed).chain(others);

        for voxel in voxels.filter(|voxel| **voxel != AIR) {
            let old = usize::from(voxel.number()) - 1;
            *voxel = *numbers.get(old)?;

            if *voxel == MISSING && ids[old] != MISSING_ID.as_str() {
                lost.insert(old);
            }
        }

        Some(lost.into_iter().map(|old| ids[old].clone()).collect())
    }
}

/// Whether `id` is `mod:name`, with lower-case letters, digits and `_` in both parts, and at most
/// [`MAX_ID_BYTES`].
pub const fn is_valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.len() > MAX_ID_BYTES {
        return false;
    }

    // Constants can't use iterators.
    let mut colon = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'a'..=b'z' | b'0'..=b'9' | b'_' => {}
            b':' if colon.is_none() => colon = Some(i),
            _ => return false,
        }
        i += 1;
    }

    matches!(colon, Some(at) if at > 0 && at + 1 < bytes.len())
}

/// Why something can't be registered. Holds its id.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum RegisterError {
    #[error(
        "\"{0}\" isn't a valid id: it needs the form my_mod:my_name, with only lower-case letters, \
         digits and _, and at most {MAX_ID_BYTES} bytes"
    )]
    BadId(String),
    #[error("\"{0}\" is registered twice")]
    Duplicate(String),
    /// There are [`MAX_MATERIALS`] already.
    #[error("\"{0}\" is one more than the {MAX_MATERIALS} allowed")]
    TooMany(String),
    /// A generator uses a material that isn't registered.
    #[error("the generator \"{generator}\" uses \"{material}\", which isn't registered")]
    UnknownMaterial { generator: String, material: String },
    /// The default generator isn't registered.
    #[error("the default generator \"{0}\" isn't registered")]
    UnknownGenerator(String),
    #[error("\"{0}\" is renamed twice")]
    RenamedTwice(String),
    /// Something new has the old id, or the old material is still there.
    #[error("\"{0}\" is renamed, but still registered")]
    RenamedButRegistered(String),
    #[error("\"{old}\" is renamed to \"{new}\", which isn't registered")]
    RenamedToUnknown { old: String, new: String },
    #[error("the renames of \"{0}\" lead in a circle")]
    RenamedInCircle(String),
}

/// Materials for this crate's own tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub const STONE: Voxel = Voxel::from_number(2);
    pub const WOOD: Voxel = Voxel::from_number(6);
    pub const BRICK: Voxel = Voxel::from_number(7);
    pub const WHITE: Voxel = Voxel::from_number(8);
    /// The numbers of the materials players can place.
    pub const PLACEABLE: std::ops::Range<u16> = 2..10;
    /// The last material. Players can't place it.
    pub const LOCKED: Voxel = Voxel::from_number(10);

    pub fn materials() -> MaterialRegistry {
        let mut registry = MaterialRegistry::default();
        for i in STONE.number()..=LOCKED.number() {
            let id = MaterialId::new(format!("test:m{i}").leak());
            let mut material = Material::new(id, format!("M{i}"), [0; 3]);
            material.placeable = PLACEABLE.contains(&i);
            registry.register(material).unwrap();
        }
        registry
    }
}

#[cfg(test)]
mod tests {
    use glam::IVec3;

    use super::{testing::*, *};
    use crate::{Chunk, ChunkPos, EditShape, Generator, Registry, bumps::Bumps, position};

    fn register(ids: &[&'static str]) -> Result<MaterialRegistry, RegisterError> {
        let mut registry = MaterialRegistry::default();
        for id in ids {
            registry.register(Material::new(MaterialId::new(id), "Name", [0; 3]))?;
        }
        Ok(registry)
    }

    #[test]
    fn ids_are_checked() {
        let longest = format!("a:{}", "x".repeat(MAX_ID_BYTES - 2));
        for good in ["base:stone", "my_mod2:copper_ore", &longest] {
            assert!(is_valid_id(good), "{good}");
        }
        let too_long = format!("{longest}x");
        for bad in [
            "", "stone", ":", "a:", ":a", "a:b:c", "A:b", "a:b c", "a:é", "a:b-c", &too_long,
        ] {
            assert!(!is_valid_id(bad), "{bad}");
        }
    }

    #[test]
    #[should_panic(expected = "an id needs the form my_mod:my_name")]
    fn material_ids_are_valid() {
        MaterialId::new("stone");
    }

    #[test]
    fn ids_are_registered_once() {
        for ids in [&["a:b", "a:c", "a:b"][..], &[MISSING_ID.as_str()]] {
            let last = ids.last().unwrap().to_string();
            assert_eq!(register(ids).unwrap_err(), RegisterError::Duplicate(last));
        }
    }

    #[test]
    fn there_is_a_limit() {
        let mut registry = MaterialRegistry::default();
        let material = |i| {
            let id = MaterialId::new(format!("a:m{i}").leak());
            Material::new(id, "", [0; 3])
        };
        for i in 1..MAX_MATERIALS {
            registry.register(material(i)).unwrap();
        }
        assert!(matches!(
            registry.register(material(MAX_MATERIALS)),
            Err(RegisterError::TooMany(_))
        ));
        let last = registry.iter().last().unwrap().0;
        assert_eq!(usize::from(last.number()), MAX_MATERIALS);
    }

    #[test]
    fn numbers_and_ids_match() {
        let registry = register(&["b:x", "a:y", "b:a"]).unwrap();
        for (number, id) in [(1, MISSING_ID.as_str()), (2, "b:x"), (3, "a:y"), (4, "b:a")] {
            let voxel = Voxel::from_number(number);
            assert_eq!(registry.number(MaterialId::new(id)), Some(voxel));
            assert_eq!(registry.get(voxel).unwrap().id.as_str(), id);
            assert_eq!(registry.ids()[usize::from(number) - 1], id);
        }
        assert_eq!(registry.number(MaterialId::new("a:x")), None);
        assert!(registry.get(AIR).is_none() && registry.get(Voxel::from_number(5)).is_none());
        assert!(registry.get(Voxel::from_number(u16::MAX)).is_none());
    }

    #[test]
    fn some_materials_are_not_for_players() {
        let materials = materials();
        assert_eq!(materials.iter().count(), usize::from(LOCKED.number()));
        assert!(materials.placeable().map(|(n, _)| n.number()).eq(PLACEABLE));
    }

    #[test]
    fn fingerprints_show_any_difference() {
        let original = Material::new(MaterialId::new("a:b"), "Name", [1, 2, 3]);
        let other = Material::new(MaterialId::new("a:c"), "Name", [1, 2, 3]);
        let fingerprint = |materials: &[&Material]| {
            let mut registry = MaterialRegistry::default();
            for material in materials {
                registry.register((*material).clone()).unwrap();
            }
            registry.fingerprint()
        };
        let mut changed = [(); 4].map(|_| original.clone());
        changed[0].id = MaterialId::new("a:d");
        changed[1].name = "Other".into();
        changed[2].color = [1, 2, 4];
        changed[3].placeable = false;
        let mut all: Vec<u64> = changed.iter().map(|m| fingerprint(&[m])).collect();
        all.extend([
            fingerprint(&[]),
            fingerprint(&[&original]),
            fingerprint(&[&original, &other]),
            fingerprint(&[&other, &original]),
        ]);
        assert_eq!(fingerprint(&[&original]), all[5]);
        let different: FxHashSet<u64> = all.iter().copied().collect();
        assert_eq!(different.len(), all.len());
    }

    fn renaming(
        ids: &[&'static str],
        renames: &[(&str, &'static str)],
    ) -> Result<Registry, RegisterError> {
        let mut materials = register(ids)?;
        for (old, new) in renames {
            materials.rename(old, MaterialId::new(new))?;
        }
        let solid = Generator::new("a:solid", [], |_, _, []| Bumps::new(1, 30.0));
        Registry::new(materials, vec![solid], "a:solid")
    }

    #[test]
    fn renames_are_checked() {
        let error = |ids: &[&'static str], renames: &[_]| renaming(ids, renames).unwrap_err();
        let id = String::from;
        assert_eq!(
            error(&["a:b"], &[("a", "a:b")]),
            RegisterError::BadId(id("a"))
        );
        assert_eq!(
            error(&["a:b", "a:c"], &[("a:a", "a:b"), ("a:a", "a:c")]),
            RegisterError::RenamedTwice(id("a:a"))
        );
        assert_eq!(
            error(&["a:a", "a:b"], &[("a:a", "a:b")]),
            RegisterError::RenamedButRegistered(id("a:a"))
        );
        assert_eq!(
            error(&["a:a"], &[("a:b", "a:c")]),
            RegisterError::RenamedToUnknown {
                old: id("a:b"),
                new: id("a:c")
            }
        );
        for circle in [&[("a:b", "a:b")][..], &[("a:b", "a:c"), ("a:c", "a:b")]] {
            let error = error(&["a:a"], circle);
            assert!(matches!(error, RegisterError::RenamedInCircle(_)));
        }
    }

    #[test]
    fn a_refused_rename_changes_nothing() {
        let mut registry = register(&["a:b", "a:c"]).unwrap();
        registry.rename("a:a", MaterialId::new("a:b")).unwrap();
        registry.rename("a:a", MaterialId::new("a:c")).unwrap_err();
        registry.resolve_renames().unwrap();
        let (after, _) = reopened(&registry, &["a:a"], &[1]).unwrap();
        assert_eq!(after, ["a:b"]);
    }

    /// Saves a world with `ids` and one voxel for each of `used`, renumbers it, and returns the ids
    /// of those voxels and of what was lost. `None` if it's refused.
    fn reopened(
        registry: &MaterialRegistry,
        ids: &[&str],
        used: &[u16],
    ) -> Option<(Vec<String>, Vec<String>)> {
        let ids: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
        let used: Vec<_> = used.iter().copied().map(Voxel::from_number).collect();
        let mut chunk = Chunk::AIR;
        for (i, &voxel) in used.iter().enumerate() {
            chunk.set(position(i), voxel);
        }
        let diff = ChunkDiff::between(&Chunk::AIR, &chunk);
        let mut diffs = ChunkDiffs::from_iter([(ChunkPos::ZERO, diff)]);
        let place = |&voxel: &Voxel| EditCommand {
            shape: EditShape::Voxel(IVec3::ZERO),
            op: EditOp::Place(voxel),
        };
        let mut edits: Vec<_> = used.iter().map(place).collect();
        let mut others = used.clone();
        let lost = registry.renumber(&ids, &mut diffs, &mut edits, others.iter_mut().collect())?;
        let chunk = diffs[&ChunkPos::ZERO].apply_to(&Chunk::AIR).unwrap();
        let after: Vec<Voxel> = (0..used.len()).map(|i| chunk.get(position(i))).collect();
        // Edits and others change in the same way.
        assert_eq!(edits, after.iter().map(place).collect::<Vec<_>>());
        assert_eq!(others, after);
        let id = |voxel| registry.get(voxel).unwrap().id.to_string();
        Some((after.into_iter().map(id).collect(), lost))
    }

    #[test]
    fn worlds_get_the_registrys_numbers() {
        let registry = register(&["a:a", "a:b", "a:c"]).unwrap();
        let open = |ids: &[&str], used: &[u16]| reopened(&registry, ids, used);
        let (after, lost) = open(&["a:c", "a:a", "a:b"], &[1, 2, 3, 1]).unwrap();
        assert_eq!(after, ["a:c", "a:a", "a:b", "a:c"]);
        assert!(lost.is_empty());

        // Two mods are gone, but only one had materials in this world.
        let gone = ["gone:x", "a:a", "gone:y"];
        let (after, lost) = open(&gone, &[1, 2, 1]).unwrap();
        assert_eq!(after, [MISSING_ID.as_str(), "a:a", MISSING_ID.as_str()]);
        assert_eq!(lost, ["gone:x"]);
        // Lost ids come in the order of the list, not in that of the voxels.
        let (_, lost) = open(&gone, &[3, 1]).unwrap();
        assert_eq!(lost, ["gone:x", "gone:y"]);
        // What's missing already isn't lost again.
        let (after, lost) = open(&[MISSING_ID.as_str(), "a:a"], &[1, 2]).unwrap();
        assert_eq!(after, [MISSING_ID.as_str(), "a:a"]);
        assert!(lost.is_empty());

        let too_many: Vec<_> = (0..=MAX_MATERIALS).map(|i| format!("a:m{i}")).collect();
        let too_many: Vec<_> = too_many.iter().map(|id| &**id).collect();
        for (ids, used) in [
            (&["a:a", "a:a"][..], &[1][..]),
            (&["gone:x", "gone:x"], &[1]),
            (&["a:a", "b"], &[1]),
            (&too_many, &[1]),
            (&["a:a", "", "a:b"], &[1]),
            // Numbers that aren't in the list.
            (&["a:a", "a:b"], &[1, 3]),
            (&["a:a"], &[u16::MAX]),
        ] {
            assert_eq!(open(ids, used), None);
        }
    }

    #[test]
    fn worlds_keep_renamed_materials() {
        let renames = [("a:old", "a:mid"), ("a:mid", "a:new")];
        let registry = renaming(&["a:x", "a:new"], &renames).unwrap();
        for ids in [
            ["a:old", "a:x", "gone:x"],
            // A world may have several of the ids. They become one material.
            ["a:old", "a:x", "a:new"],
            ["a:mid", "a:x", "a:old"],
        ] {
            let (after, lost) = reopened(registry.materials(), &ids, &[1, 2, 3]).unwrap();
            assert_eq!(after[..2], ["a:new", "a:x"]);
            assert_eq!(after[2] == MISSING_ID.as_str(), ids[2] == "gone:x");
            assert_eq!(lost.is_empty(), ids[2] != "gone:x");
        }
    }
}
