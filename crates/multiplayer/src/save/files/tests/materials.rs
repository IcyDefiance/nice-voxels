//! Worlds whose materials change, as mods come and go.

use super::*;
use crate::save::{
    files::{self, open::first_few},
    format::tests::base,
};
use bevy::math::IVec3;
use nice_voxels_modding::{Material, MaterialId, RegisterExt, registered_by};
use nice_voxels_world::{MAX_MATERIALS, MISSING};
use std::collections::HashSet;

/// The folders with originals of worlds that were adapted to other mods.
pub fn originals(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder.join(backups::FOLDER)) else {
        return Vec::new();
    };
    let paths = entries.map(|entry| entry.unwrap().path());
    paths.filter(|path| path.is_dir()).collect()
}

const ORE: MaterialId = MaterialId::new("my_mod:ore");
const COPPER: MaterialId = MaterialId::new("my_mod:copper");

fn ore() -> Material {
    Material::new(ORE, "Ore", [1, 2, 3])
}

fn copper() -> Material {
    Material::new(COPPER, "Copper", [4, 5, 6])
}

/// The base blocks, and a mod that comes before them, so all of their numbers are different.
fn with_ore() -> Arc<Registry> {
    registered_by(|app| {
        app.register_material(ore());
        base(app);
    })
}

fn materials_on_disk(folder: &Path) -> Vec<String> {
    let bytes = fs::read(folder.join(SAVE)).unwrap();
    format::read_save(&bytes, &registry()).unwrap().materials
}

/// Every edited voxel is of the same material in both worlds, whatever its number.
#[track_caller]
fn assert_same_materials(a: (&EditedWorld, &Registry), b: (&EditedWorld, &Registry)) {
    let chunks = a.0.edited_full_detail();
    assert_eq!(chunks.len(), b.0.edited_full_detail().len());
    for (pos, chunk) in chunks {
        let [mut x, mut y] = [(); 2].map(|_| vec![AIR; CHUNK_VOLUME]);
        chunk.unpack(&mut x);
        b.0.chunk(0, pos).unpack(&mut y);
        let pairs: HashSet<_> = x.into_iter().zip(y).collect();
        for (x, y) in pairs {
            assert_eq!(a.1.materials().get(x), b.1.materials().get(y));
        }
    }
}

#[test]
fn a_worlds_materials_must_make_sense() {
    let (_temp, folder) = create();
    let good = open(&folder).unwrap().0.save;
    for change in [
        |m: &mut Vec<String>| m.push("base:wood".into()),
        |m: &mut Vec<String>| m.push("Not an id".into()),
        |m: &mut Vec<String>| m.extend((0..MAX_MATERIALS).map(|i| format!("a:m{i}"))),
    ] {
        let mut save = good.clone();
        change(&mut save.materials);
        fs::write(folder.join(SAVE), format::write_save(&save)).unwrap();
        let before = contents(&folder);
        assert!(matches!(open(&folder), Err(SaveError::Damaged(_))));
        assert_eq!(contents(&folder), before);
    }
}

#[test]
fn mods_can_come_and_go() {
    let (_temp, folder) = create();
    let edits = edits(11, 60, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits);
    drop(files);
    let before = contents(&folder);

    // The mod is added. The new numbers are on the disk before anything is played.
    let with_ore = with_ore();
    let ore = with_ore.materials().number(ORE).unwrap();
    let (mut files, loaded) = files::open(&folder, &with_ore, &types()).unwrap();
    assert_eq!(loaded.notice, None);
    assert_same_materials((&loaded.world, &with_ore), (&played(&edits), &registry()));
    assert_eq!(materials_on_disk(&folder), with_ore.materials().ids());
    let [kept] = &originals(&folder)[..] else {
        panic!("the original is kept once");
    };
    let bytes = |files: Vec<(PathBuf, Vec<u8>)>| files.into_iter().map(|f| f.1).collect::<Vec<_>>();
    assert_eq!(bytes(contents(kept)), bytes(before));
    let block = |y, op| EditCommand {
        shape: EditShape::Block(ivec3(3, y, 3)),
        op,
    };
    write(&mut files, &[60, 61].map(|y| block(y, EditOp::Place(ore))));
    drop(files);

    // The mod is gone. The player hears of it once.
    let at = |y| ivec3(3, y, 3) * 4;
    for first in [true, false] {
        let (mut files, loaded) = open(&folder).unwrap();
        assert_eq!(
            loaded.notice.is_some_and(|n| n.contains("my_mod:ore")),
            first
        );
        assert_eq!([60, 61].map(|y| loaded.world.voxel(0, at(y))), [MISSING; 2]);
        assert_eq!(originals(&folder).len(), 2);
        merge_at(&mut files, 1).unwrap();
    }
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &[block(60, EditOp::Remove)]);
    drop(files);

    // The mod is back, but the ore isn't. The rest is as it was.
    let (_files, loaded) = files::open(&folder, &with_ore, &types()).unwrap();
    assert_eq!(
        [60, 61].map(|y| loaded.world.voxel(0, at(y))),
        [AIR, MISSING]
    );
    assert_eq!(loaded.notice, None);
    let mut all = edits;
    all.push(block(61, EditOp::Place(MISSING)));
    let expected = played(&all);
    // The empty block's chunk was edited too.
    expected.apply(&block(60, EditOp::Place(MISSING)));
    expected.apply(&block(60, EditOp::Remove));
    assert_same_materials((&loaded.world, &with_ore), (&expected, &registry()));
}

#[test]
fn renumbering_can_stop_at_every_step() {
    let (_temp, folder) = create();
    let edits = edits(9, 20, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits);
    drop(files);
    let journal = fs::read(folder.join(JOURNAL)).unwrap();
    let before = contents(&folder);
    let with_ore = with_ore();

    // The original can't be kept, or the new save can't be written, so nothing changes.
    let _ = fs::remove_dir_all(folder.join(backups::FOLDER));
    fs::write(folder.join(backups::FOLDER), "in the way").unwrap();
    let result = files::open(&folder, &with_ore, &types());
    assert!(matches!(result, Err(SaveError::Io { .. })));
    fs::remove_file(folder.join(backups::FOLDER)).unwrap();
    assert_eq!(contents(&folder), before);

    fs::create_dir(folder.join("world.save.tmp")).unwrap();
    let result = files::open(&folder, &with_ore, &types());
    assert!(matches!(result, Err(SaveError::Io { .. })));
    fs::remove_dir(folder.join("world.save.tmp")).unwrap();
    assert_eq!(contents(&folder), before);

    // The new save is there, but the journal is still the old one.
    files::open(&folder, &with_ore, &types()).unwrap();
    fs::write(folder.join(JOURNAL), journal).unwrap();
    let (_files, loaded) = files::open(&folder, &with_ore, &types()).unwrap();
    assert!(loaded.notice.unwrap().contains("nothing is missing"));
    assert_same_materials((&loaded.world, &with_ore), (&played(&edits), &registry()));
}

/// Voxels in the air: of `material` in the save and in the journal, at the returned places.
fn place_in_both(files: &mut WorldFiles, material: Voxel, x: i32) -> [IVec3; 2] {
    let places = [200, 210].map(|y| ivec3(x, y, 0));
    let edits = places.map(|at| EditCommand {
        shape: EditShape::Voxel(at),
        op: EditOp::Place(material),
    });
    write(files, &edits[..1]);
    merge_at(files, 0).unwrap();
    write(files, &edits[1..]);
    places
}

/// The ore was renamed twice. One world has only the ore, and another has the copper too.
#[test]
fn renamed_materials_stay() {
    let with_both = registered_by(|app| {
        app.register_material(ore());
        app.register_material(copper());
        base(app);
    });
    let renamed = registered_by(|app| {
        base(app);
        app.rename_material("my_mod:ore", MaterialId::new("my_mod:raw_ore"));
        app.rename_material("my_mod:raw_ore", COPPER);
        app.register_material(copper());
    });
    let number = renamed.materials().number(COPPER).unwrap();
    for (before, ids) in [(with_ore(), &[ORE][..]), (with_both, &[ORE, COPPER])] {
        let (_temp, folder) = create();
        let mut places = Vec::new();
        for (x, id) in (0..).zip(ids.iter().copied()) {
            let (mut files, _) = files::open(&folder, &before, &types()).unwrap();
            let old = before.materials().number(id).unwrap();
            assert_ne!(old, number);
            places.extend(place_in_both(&mut files, old, x));
        }
        let kept = originals(&folder).len();
        for _ in 0..2 {
            let (_files, loaded) = files::open(&folder, &renamed, &types()).unwrap();
            assert_eq!(loaded.notice, None);
            assert!(places.iter().all(|at| loaded.world.voxel(0, *at) == number));
            assert_eq!(materials_on_disk(&folder), renamed.materials().ids());
            assert_eq!(originals(&folder).len(), kept + 1);
        }
    }
}

/// The journal set aside has a material that the older save doesn't know.
#[test]
fn a_backup_from_before_a_mod_can_be_restored() {
    let (_temp, folder) = create();
    let old_save = fs::read(folder.join(SAVE)).unwrap();
    let (mut files, _) = files::open(&folder, &with_ore(), &types()).unwrap();
    write(
        &mut files,
        &[EditCommand {
            shape: EditShape::Voxel(ivec3(0, 200, 0)),
            op: EditOp::Place(WOOD),
        }],
    );
    drop(files);
    fs::write(folder.join(SAVE), old_save).unwrap();
    let loaded = load(&folder);
    assert!(loaded.notice.unwrap().contains("another save"));
    assert_eq!(loaded.world.edited_count(), 0);
}

#[test]
fn long_lists_of_ids_are_cut_short() {
    let ids: Vec<_> = (1..=MAX_MATERIALS).map(|i| format!("a:m{i}")).collect();
    assert_eq!(first_few(&ids[..1]), "a:m1");
    assert_eq!(first_few(&ids[..5]), "a:m1, a:m2, a:m3, a:m4, a:m5");
    let six = first_few(&ids[..6]);
    assert_eq!(six, "a:m1, a:m2, a:m3, a:m4, a:m5 and 1 more");
    assert!(first_few(&ids).ends_with("a:m5 and 16378 more"));
}
