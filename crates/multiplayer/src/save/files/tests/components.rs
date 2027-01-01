//! What mods save, through crashes and as mods come and go.

use super::{materials::originals, *};
use crate::save::{
    components::{SaveExt, SavedComponent, SavedTypes, tests::*},
    files,
    format::{ComponentChanges, ComponentValues, SavedEntity, tests::base, to_bytes},
};
use bevy::prelude::Component;
use nice_voxels_modding::{Material, MaterialId, RegisterExt, registered_by};
use nice_voxels_world::MISSING;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
};

const ID: &str = "my_mod:furnace";

fn furnace(ore: Voxel, amount: u32) -> Furnace {
    Furnace { ore, amount }
}

/// A batch with an edit, and the new state of some entities. `None` removes one.
fn change<const N: usize>(edit: EditCommand, furnaces: [(u64, Option<Furnace>); N]) -> Batch {
    let bytes = furnaces.map(|(entity, f)| (SavedEntity(entity), f.map(|f| to_bytes(&f))));
    Batch {
        edits: vec![edit],
        components: changes(ID, 2, BTreeMap::from(bytes)),
        ..Batch::default()
    }
}

fn changes(
    id: &str,
    version: u32,
    values: BTreeMap<SavedEntity, Option<Vec<u8>>>,
) -> ComponentChanges {
    BTreeMap::from([(id.into(), ComponentValues { version, values })])
}

/// The bytes of every furnace in a loaded world.
fn furnaces(loaded: &Loaded) -> Vec<(u64, Vec<u8>)> {
    let saved = loaded.components.to_saved(registry().materials());
    let values = saved.get(ID).map(|stored| stored.values.clone());
    let values = values.unwrap_or_default().into_iter();
    values.map(|(entity, bytes)| (entity.0, bytes)).collect()
}

fn expected<const N: usize>(furnaces: [(u64, Furnace); N]) -> Vec<(u64, Vec<u8>)> {
    furnaces.map(|(entity, f)| (entity, to_bytes(&f))).into()
}

#[test]
fn components_go_through_journals_and_merges() {
    let (_temp, folder) = create();
    let edits = edits(1, 2, 40);
    let (mut files, _) = open(&folder).unwrap();
    let [a, b, c] = [1, 2, 3].map(|amount| furnace(WOOD, amount));
    files
        .write(&change(
            edits[0],
            [(0, Some(a)), (1, Some(a)), (2, Some(a))],
        ))
        .unwrap();
    files
        .write(&change(edits[1], [(1, Some(b)), (2, None), (7, Some(c))]))
        .unwrap();
    drop(files);

    let after = expected([(0, a), (1, b), (7, c)]);
    for _ in 0..2 {
        let (mut files, loaded) = open(&folder).unwrap();
        assert_eq!(loaded.notice, None);
        assert_eq!(furnaces(&loaded), after);
        merge_at(&mut files, 1).unwrap();
    }
    assert!(originals(&folder).is_empty());
}

/// Wherever a crash cuts the journal, there are either both the edit and the furnace, or neither.
#[test]
fn a_crash_keeps_edits_and_components_together() {
    let (_temp, folder) = create();
    let edits = edits(2, 2, 40);
    let (mut files, _) = open(&folder).unwrap();
    let [a, b] = [1, 2].map(|amount| furnace(WOOD, amount));
    files.write(&change(edits[0], [(0, Some(a))])).unwrap();
    let first = fs::read(folder.join(JOURNAL)).unwrap().len();
    files.write(&change(edits[1], [(0, Some(b))])).unwrap();
    drop(files);

    let whole = fs::read(folder.join(JOURNAL)).unwrap();
    for cut in first..=whole.len() {
        fs::write(folder.join(JOURNAL), &whole[..cut]).unwrap();
        let loaded = load(&folder);
        let (edits, furnace) = if cut < whole.len() {
            (&edits[..1], a)
        } else {
            (&edits[..], b)
        };
        assert_same(&loaded.world, &played(edits));
        assert_eq!(furnaces(&loaded), expected([(0, furnace)]), "cut at {cut}");
    }
}

#[test]
fn material_numbers_change_with_the_world() {
    const ORE: MaterialId = MaterialId::new("my_mod:ore");
    let with_ore = registered_by(|app| {
        app.register_material(Material::new(ORE, "Ore", [1, 2, 3]));
        base(app);
    });
    let (_temp, folder) = create();
    let edit = edits(3, 1, 40)[0];
    let (mut files, _) = files::open(&folder, &with_ore, &types()).unwrap();
    let wood = with_ore.materials().number(nice_voxels_base::blocks::WOOD);
    let ore = with_ore.materials().number(ORE);
    let [wood, ore] = [wood, ore].map(Option::unwrap);
    assert_ne!(wood, WOOD);

    // One is in the save, and the others are in the journal.
    files
        .write(&change(edit, [(0, Some(furnace(wood, 1)))]))
        .unwrap();
    merge_at(&mut files, 0).unwrap();
    let rest = [(1, Some(furnace(ore, 2))), (2, Some(furnace(AIR, 3)))];
    files.write(&change(edit, rest)).unwrap();
    drop(files);

    for first in [true, false] {
        let loaded = load(&folder);
        let told = loaded
            .notice
            .as_ref()
            .is_some_and(|n| n.contains("my_mod:ore"));
        assert_eq!(told, first);
        assert_eq!(
            furnaces(&loaded),
            expected([
                (0, furnace(WOOD, 1)),
                (1, furnace(MISSING, 2)),
                (2, furnace(AIR, 3)),
            ])
        );
    }
}

#[test]
fn a_removed_mods_components_are_deleted_after_a_copy() {
    let (_temp, folder) = create();
    let edits = edits(4, 1, 40);
    let (mut files, _) = open(&folder).unwrap();
    files
        .write(&change(edits[0], [(0, Some(furnace(WOOD, 1)))]))
        .unwrap();
    drop(files);
    let before = [SAVE, JOURNAL].map(|name| fs::read(folder.join(name)).unwrap());

    let without = SavedTypes::default();
    for first in [true, false] {
        let (_files, loaded) = files::open(&folder, &registry(), &without).unwrap();
        assert_eq!(loaded.notice.is_some_and(|n| n.contains(ID)), first);
        assert_same(&loaded.world, &played(&edits));
    }
    let [kept] = &originals(&folder)[..] else {
        panic!("the original is kept once");
    };
    let copies = [SAVE, JOURNAL].map(|name| fs::read(kept.join(name)).unwrap());
    assert!(copies == before);

    // The mod is back, but what it had isn't.
    let loaded = load(&folder);
    assert_eq!(loaded.notice, None);
    assert!(furnaces(&loaded).is_empty());
}

/// A mod that saved something, but has nothing left, isn't missed.
#[test]
fn a_removed_mod_without_data_isnt_mentioned() {
    let (_temp, folder) = create();
    let edit = edits(5, 1, 40)[0];
    let (mut files, _) = open(&folder).unwrap();
    for furnace in [Some(furnace(WOOD, 1)), None] {
        files.write(&change(edit, [(0, furnace)])).unwrap();
    }
    drop(files);
    let (_files, loaded) = files::open(&folder, &registry(), &SavedTypes::default()).unwrap();
    assert_eq!(loaded.notice, None);
    assert!(originals(&folder).is_empty());
}

#[test]
fn older_versions_are_converted_and_others_refused() {
    let (_temp, folder) = create();
    let edit = edits(6, 1, 40)[0];
    let (mut files, _) = open(&folder).unwrap();
    // Version 1 had the fields the other way around.
    let old = to_bytes(&(5_u32, WOOD));
    let values = BTreeMap::from([(SavedEntity(0), Some(old))]);
    let batch = Batch {
        edits: vec![edit],
        components: changes(ID, 1, values),
        ..Batch::default()
    };
    files.write(&batch).unwrap();
    drop(files);

    let before = contents(&folder);
    assert!(matches!(open(&folder), Err(SaveError::OlderComponent(id)) if id == ID));
    assert_eq!(contents(&folder), before);

    let converting = types_of(|app| {
        app.register_saved::<Furnace>()
            .convert_saved(1, |(amount, ore): (u32, Voxel)| furnace(ore, amount));
    });
    let (_, loaded) = files::open(&folder, &registry(), &converting).unwrap();
    assert_eq!(loaded.notice, None);
    assert_eq!(furnaces(&loaded), expected([(0, furnace(WOOD, 5))]));
    assert_eq!(originals(&folder).len(), 1);

    // It's stored as version 2 by now.
    assert_eq!(furnaces(&load(&folder)), expected([(0, furnace(WOOD, 5))]));
    assert_eq!(originals(&folder).len(), 1);

    let mut save = open(&folder).unwrap().0.save;
    save.components.get_mut(ID).unwrap().version = 3;
    fs::write(folder.join(SAVE), format::write_save(&save)).unwrap();
    assert!(matches!(open(&folder), Err(SaveError::NewerComponent(id)) if id == ID));
}

/// A conversion that makes something unreadable must not replace the world.
#[test]
fn unreadable_conversions_are_noticed_before_files_change() {
    #[derive(Component, Serialize, Deserialize)]
    struct Filter {
        #[serde(skip_serializing_if = "Option::is_none")]
        only: Option<u32>,
    }

    impl SavedComponent for Filter {
        const ID: &str = "test:filter";
        const VERSION: u32 = 2;

        fn material_numbers(&mut self) -> Vec<&mut Voxel> {
            vec![]
        }
    }

    let (_temp, folder) = create();
    let values = BTreeMap::from([(SavedEntity(0), Some(to_bytes(&1_u32)))]);
    let batch = Batch {
        components: changes(Filter::ID, 1, values),
        ..Batch::default()
    };
    let (mut files, _) = open(&folder).unwrap();
    files.write(&batch).unwrap();
    drop(files);

    let types = types_of(|app| {
        app.register_saved::<Filter>()
            .convert_saved(1, |_: u32| Filter { only: None });
    });
    let before = contents(&folder);
    let opened = catch_unwind(AssertUnwindSafe(|| {
        files::open(&folder, &registry(), &types).map(drop)
    }));
    let message = *opened.unwrap_err().downcast::<String>().unwrap();
    assert!(message.contains("\"test:filter\" can't be read again"));
    assert_eq!(contents(&folder), before);
}

#[test]
fn damaged_components_are_refused() {
    let (_temp, folder) = create();
    let good = open(&folder).unwrap().0.save;
    let unknown = Voxel::from_number(500);
    let whole = to_bytes(&furnace(WOOD, 1));
    for (bytes, message) in [
        (vec![], "the data of \"my_mod:furnace\" is unreadable"),
        ([&whole[..], &[0]].concat(), "is unreadable"),
        (
            to_bytes(&furnace(unknown, 1)),
            "its materials make no sense",
        ),
    ] {
        let mut save = good.clone();
        let values = BTreeMap::from([(SavedEntity(0), bytes)]);
        let stored = ComponentValues { version: 2, values };
        save.components.insert(ID.into(), stored);
        fs::write(folder.join(SAVE), format::write_save(&save)).unwrap();
        let before = contents(&folder);
        let error = open(&folder).err().unwrap().to_string();
        assert!(error.contains(message), "{error}");
        assert_eq!(contents(&folder), before);
    }
}

/// Machines that change all the time fill the journal quickly.
#[test]
fn a_large_journal_is_merged_early_without_a_second_backup() {
    let (_temp, folder) = create();
    let mut files = open(&folder).unwrap().0;
    // Never read again, so it doesn't matter that these aren't furnaces.
    let values = BTreeMap::from([(SavedEntity(0), Some(vec![0; MAX_JOURNAL as usize]))]);
    let large = Batch {
        components: changes(ID, 2, values),
        ..Batch::default()
    };
    let small = Batch {
        components: changes(ID, 2, BTreeMap::from([(SavedEntity(0), None)])),
        ..Batch::default()
    };
    for (minutes, backups) in [(1, 1), (2, 1), (40, 2)] {
        set_time(minutes);
        files.write(&large).unwrap();
        assert_eq!(files.time_to_merge(), Some(Duration::ZERO));
        // Keeps the save small.
        files.write(&small).unwrap();
        files.merge().unwrap();
        assert_eq!(files.time_to_merge(), None);
        assert_eq!(backups::half_hours(&folder).len(), backups, "{minutes}");
    }
}
