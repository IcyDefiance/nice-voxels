use bevy::{app::App, math::IVec3};
use nice_voxels_modding::{Game, Material, ModdingPlugin, RegisterExt, registered_by};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, ChunkSource, EditOp, EditShape, MAX_MATERIALS, Voxel, split,
};
use tempfile::TempDir;

use super::*;
use crate::save::{
    format::tests::{batch, pose, registry, terrain},
    worlds::Worlds,
};

const SEED: u64 = 7;
const RELIEF: f32 = 30.0;
/// The number of `base:wood`.
const WOOD: Voxel = 5;

/// [`super::open`] with the base blocks.
fn open(folder: &Path) -> Result<(WorldFiles, Loaded), SaveError> {
    super::open(folder, &registry())
}

/// A new world in a temporary folder.
fn create() -> (TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path(), registry())
        .create("Test", SEED, RELIEF)
        .unwrap();
    (temp, folder)
}

fn time(minutes: i64) -> Timestamp {
    Timestamp::now() + SignedDuration::from_mins(minutes)
}

/// Random edits near the ground.
fn edits(seed: u64, count: usize, spread: i32) -> Vec<EditCommand> {
    let (terrain, mut state) = (terrain(SEED, RELIEF), seed);
    let mut next = |n: i32| {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        ((state >> 33) % n as u64) as i32
    };
    let one = |_| {
        let (x, z) = (next(spread), next(spread));
        let at = IVec3::new(x, terrain.height(x, z) + next(12) - 6, z);
        EditCommand {
            shape: match next(2) {
                0 => EditShape::Voxel(at),
                _ => EditShape::Block(EditShape::block_of(at)),
            },
            op: match next(3) {
                0 => EditOp::Remove,
                _ => EditOp::Place(1 + next(8) as Voxel),
            },
        }
    };
    (0..count).map(one).collect()
}

/// The world that `edits` make when applied one by one, as in the game.
fn played(edits: &[EditCommand]) -> EditedWorld {
    let world = EditedWorld::new(terrain(SEED, RELIEF));
    for edit in edits {
        world.apply(edit);
    }
    world
}

/// Every chunk either world stores is the same in both, at every level of detail.
#[track_caller]
fn assert_same(a: &EditedWorld, b: &EditedWorld) {
    for node in [a.edited_nodes(), b.edited_nodes()].concat() {
        let [mut x, mut y] = [(); 2].map(|_| vec![0; CHUNK_VOLUME]);
        a.chunk(node.level, node.pos).unpack(&mut x);
        b.chunk(node.level, node.pos).unpack(&mut y);
        assert!(x == y, "{node:?} differs");
    }
}

fn write(files: &mut WorldFiles, edits: &[EditCommand]) {
    let batch = Batch {
        edits: edits.to_vec(),
        owner: None,
    };
    files.write(&batch).unwrap();
}

fn load(folder: &Path) -> Loaded {
    open(folder).unwrap().1
}

/// Every file in a world's folder with its contents, except the lock.
fn contents(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let paths = fs::read_dir(folder).unwrap().map(|e| e.unwrap().path());
    let mut files: Vec<_> = paths
        .filter(|p| p.is_file() && !p.ends_with(LOCK))
        .map(|p| (p.clone(), fs::read(p).unwrap()))
        .collect();
    files.sort();
    files
}

#[test]
fn loads_the_same_world_through_journals_and_merges() {
    let (_temp, folder) = create();
    let edits = edits(1, 1500, 300);
    let mut done = 0;
    for (session, part) in edits.chunks(500).enumerate() {
        let (mut files, loaded) = open(&folder).unwrap();
        assert_eq!(loaded.notice, None);
        assert_eq!((loaded.seed, loaded.relief), (SEED, RELIEF));
        assert_same(&loaded.world, &played(&edits[..done]));
        for (i, batch) in part.chunks(100).enumerate() {
            write(&mut files, batch);
            if session == 1 && i == 2 {
                files.merge(time(40)).unwrap();
            }
        }
        done += part.len();
    }
    let loaded = load(&folder);
    assert!(loaded.world.edited_full_detail().len() > 30);
    assert_same(&loaded.world, &played(&edits));
}

#[test]
fn undone_edits_leave_nothing() {
    let (_temp, folder) = create();
    let at = EditShape::Block(IVec3::new(15, 200, 15));
    let [place, remove] =
        [EditOp::Place(WOOD), EditOp::Remove].map(|op| EditCommand { shape: at, op });
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &[place]);
    files.merge(time(1)).unwrap();
    assert!(!files.save.chunks.is_empty());
    write(&mut files, &[remove]);
    files.merge(time(2)).unwrap();
    assert!(files.save.chunks.is_empty());
    drop(files);
    assert_eq!(load(&folder).world.edited_count(), 0);
}

#[test]
fn the_owners_position_is_kept() {
    let (_temp, folder) = create();
    assert_eq!(load(&folder).owner, None);
    let (mut files, _) = open(&folder).unwrap();
    let owner = |x| Batch {
        owner: Some(pose(x)),
        ..Default::default()
    };
    files.write(&owner(1.0)).unwrap();
    files.write(&owner(2.0)).unwrap();
    drop(files);
    let (mut files, loaded) = open(&folder).unwrap();
    assert_eq!(loaded.owner, Some(pose(2.0)));
    files.merge(time(1)).unwrap();
    drop(files);
    assert_eq!(load(&folder).owner, Some(pose(2.0)));
}

/// Whatever step of a merge a crash comes after, the world loads complete, and can go on.
#[test]
fn a_merge_can_stop_at_every_step() {
    let steps: [(&str, fn(&mut WorldFiles)); 4] = [
        ("half a new save", |files| {
            let mut unfinished = format::write_save(&files.save);
            unfinished.truncate(unfinished.len() / 2);
            fs::write(files.folder.join("world.save.tmp"), unfinished).unwrap();
        }),
        ("the new save", |files| files.write_save(time(1)).unwrap()),
        ("half a new journal", |files| {
            files.write_save(time(1)).unwrap();
            fs::write(files.folder.join("world.journal.tmp"), "NVXL").unwrap();
        }),
        ("the new journal", |files| {
            files.write_save(time(1)).unwrap();
            files.start_journal().unwrap();
        }),
    ];
    let edits = edits(2, 300, 100);
    for (step, stop_after) in steps {
        let (_temp, folder) = create();
        let (mut files, _) = open(&folder).unwrap();
        write(&mut files, &edits[..100]);
        files.merge(time(0)).unwrap();
        write(&mut files, &edits[100..200]);
        stop_after(&mut files);
        drop(files);

        let (mut files, loaded) = open(&folder).unwrap();
        assert_eq!(loaded.notice, None, "{step}");
        assert_same(&loaded.world, &played(&edits[..200]));
        write(&mut files, &edits[200..]);
        drop(files);
        assert_same(&load(&folder).world, &played(&edits));
    }
}

#[test]
fn an_unfinished_batch_is_dropped_and_kept_aside() {
    let (_temp, folder) = create();
    let edits = edits(3, 30, 50);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..10]);
    let good = fs::read(folder.join(JOURNAL)).unwrap().len();
    write(&mut files, &edits[10..20]);
    drop(files);
    let whole = fs::read(folder.join(JOURNAL)).unwrap();
    for cut in good + 1..whole.len() {
        fs::write(folder.join(JOURNAL), &whole[..cut]).unwrap();
        let (mut files, loaded) = open(&folder).unwrap();
        let notice = loaded.notice.expect("the player is told");
        assert_same(&loaded.world, &played(&edits[..10]));
        let kept = contents(&folder)
            .into_iter()
            .find(|(path, _)| path.to_string_lossy().contains("unfinished"));
        let (kept, bytes) = kept.expect("the journal is kept");
        assert!(notice.contains(&*kept.to_string_lossy()));
        assert_eq!(bytes, whole[..cut]);
        fs::remove_file(kept).unwrap();

        // Going on overwrites the unfinished batch.
        write(&mut files, &edits[20..]);
        drop(files);
        let loaded = load(&folder);
        assert_eq!(loaded.notice, None);
        assert_same(
            &loaded.world,
            &played(&[&edits[..10], &edits[20..]].concat()),
        );
    }
}

#[test]
fn an_older_save_put_back_by_hand_is_used() {
    let (_temp, folder) = create();
    let edits = edits(4, 60, 50);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    files.merge(time(0)).unwrap();
    let backup = backups::list(&folder)[0]
        .strftime("%Y-%m-%dT%H-%M-%SZ.save")
        .to_string();
    write(&mut files, &edits[20..40]);
    files.merge(time(60)).unwrap();
    write(&mut files, &edits[40..]);
    drop(files);
    fs::copy(folder.join(backups::FOLDER).join(backup), folder.join(SAVE)).unwrap();
    let loaded = load(&folder);
    assert!(loaded.notice.unwrap().contains("newer save"));
    assert_same(&loaded.world, &played(&edits[..20]));
    assert_eq!(load(&folder).notice, None);
}

#[test]
fn merging_makes_a_backup_every_half_hour_of_play() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    assert_eq!(files.time_to_merge(time(99)), None, "nothing changed");
    write(&mut files, &edits(5, 5, 50));
    let wait = files.time_to_merge(time(10)).unwrap().as_secs();
    assert!((20 * 60 - 5..=20 * 60).contains(&wait), "{wait}");
    drop(files);
    // Time also passes between sessions.
    let (mut files, _) = open(&folder).unwrap();
    assert_eq!(files.time_to_merge(time(31)), Some(Duration::ZERO));
    // The clock was set back.
    assert_eq!(files.time_to_merge(time(-5)), Some(Duration::ZERO));
    let edits = edits(6, 30, 50);
    for (i, edit) in edits.iter().enumerate() {
        write(&mut files, &[*edit]);
        files.merge(time(30 * (i as i64 + 1))).unwrap();
        assert_eq!(files.time_to_merge(time(9999)), None);
    }
    let backups = backups::list(&folder);
    assert!((20..=22).contains(&backups.len()), "{}", backups.len());
    // A backup is a complete save.
    let newest = backups
        .iter()
        .max()
        .unwrap()
        .strftime("%Y-%m-%dT%H-%M-%SZ.save")
        .to_string();
    let backup = fs::read(folder.join(backups::FOLDER).join(newest)).unwrap();
    assert_eq!(format::read_save(&backup, &registry()).unwrap(), files.save);
}

#[test]
fn a_world_opens_only_once() {
    let (_temp, folder) = create();
    let first = open(&folder).unwrap();
    assert!(matches!(open(&folder), Err(SaveError::InUse)));
    drop(first);
    open(&folder).unwrap();
    assert!(open(&folder.join("missing")).is_err());
}

/// The world in `old/version_1`, which the game wrote before version 2 existed: 40 edits in the
/// save, and 20 in the journal with a position.
fn create_version_1() -> (TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Old world");
    fs::create_dir(&folder).unwrap();
    let [save, journal]: [&[u8]; 2] = [
        include_bytes!("../old/version_1/world.save"),
        include_bytes!("../old/version_1/world.journal"),
    ];
    fs::write(folder.join(SAVE), save).unwrap();
    fs::write(folder.join(JOURNAL), journal).unwrap();
    (temp, folder)
}

/// The edits in that world.
fn edits_of_version_1() -> Vec<EditCommand> {
    edits(9, 60, 40)
}

/// The folders with originals of converted worlds.
fn originals(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder.join(backups::FOLDER)) else {
        return Vec::new();
    };
    let paths = entries.map(|entry| entry.unwrap().path());
    paths.filter(|path| path.is_dir()).collect()
}

fn version_on_disk(folder: &Path) -> Option<u32> {
    format::version(&fs::read(folder.join(SAVE)).unwrap())
}

#[test]
fn a_version_1_world_is_converted_and_kept() {
    let (temp, folder) = create_version_1();
    let original = contents(&folder);
    let listed = Worlds::new(temp.path(), registry()).list().unwrap();
    assert_eq!(listed[0].name, "Old world");
    assert_eq!(listed[0].header.as_ref().unwrap().seed, SEED);
    assert_eq!(contents(&folder), original, "listing changes nothing");

    let edits = edits_of_version_1();
    let (mut files, loaded) = open(&folder).unwrap();
    assert_eq!(loaded.notice, None);
    assert_eq!((loaded.seed, loaded.relief), (SEED, RELIEF));
    assert_eq!(loaded.owner, Some(pose(5.0)));
    assert_same(&loaded.world, &played(&edits));
    assert_eq!(version_on_disk(&folder), Some(format::VERSION));
    let [kept] = &originals(&folder)[..] else {
        panic!("the original is kept once");
    };
    let bytes = |files: Vec<(PathBuf, Vec<u8>)>| files.into_iter().map(|f| f.1).collect::<Vec<_>>();
    assert_eq!(bytes(contents(kept)), bytes(original.clone()));

    // It goes on like any other world, and isn't converted again.
    let more = self::edits(10, 20, 40);
    write(&mut files, &more);
    drop(files);
    let all = [&edits[..], &more].concat();
    let loaded = load(&folder);
    assert_eq!(loaded.owner, Some(pose(5.0)));
    assert_same(&loaded.world, &played(&all));
    assert_eq!(originals(&folder).len(), 1);

    // The original can be put back.
    for (path, bytes) in &original {
        fs::write(path, bytes).unwrap();
    }
    assert_same(&load(&folder).world, &played(&edits));
    assert_eq!(originals(&folder).len(), 2);
}

/// A version 1 save from `backups` is put back, next to the journal of the converted world.
#[test]
fn an_old_backup_can_replace_a_converted_world() {
    let (_temp, folder) = create_version_1();
    let old_save = fs::read(folder.join(SAVE)).unwrap();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(10, 5, 40));
    drop(files);
    fs::write(folder.join(SAVE), old_save).unwrap();
    let loaded = load(&folder);
    assert!(loaded.notice.unwrap().contains("newer save"));
    assert_same(&loaded.world, &played(&edits_of_version_1()[..40]));
    assert_eq!(load(&folder).notice, None);
}

#[test]
fn converting_can_stop_at_every_step() {
    let edits = edits_of_version_1();
    let (_temp, folder) = create_version_1();
    let journal = fs::read(folder.join(JOURNAL)).unwrap();
    let before = contents(&folder);

    // The original can't be kept, so nothing changes.
    fs::write(folder.join(backups::FOLDER), "in the way").unwrap();
    assert!(matches!(open(&folder), Err(SaveError::Io { .. })));
    fs::remove_file(folder.join(backups::FOLDER)).unwrap();
    assert_eq!(contents(&folder), before);

    // The new save can't be written.
    fs::create_dir(folder.join("world.save.tmp")).unwrap();
    assert!(matches!(open(&folder), Err(SaveError::Io { .. })));
    fs::remove_dir(folder.join("world.save.tmp")).unwrap();
    assert_eq!(contents(&folder), before);

    // The new save is there, but the journal is still the old one.
    assert_same(&load(&folder).world, &played(&edits));
    fs::write(folder.join(JOURNAL), journal).unwrap();
    let loaded = load(&folder);
    assert_eq!((loaded.notice, loaded.owner), (None, Some(pose(5.0))));
    assert_same(&loaded.world, &played(&edits));
}

#[test]
fn a_worlds_materials_must_fit() {
    let (_temp, folder) = create();
    let good = open(&folder).unwrap().0.save;
    let open_with = |change: fn(&mut Vec<String>)| {
        let mut save = good.clone();
        change(&mut save.materials);
        fs::write(folder.join(SAVE), format::write_save(&save)).unwrap();
        let before = contents(&folder);
        let result = open(&folder).map(|(_, loaded)| loaded);
        assert_eq!(contents(&folder), before);
        result
    };
    // The world decides the numbers, not the order in which plugins register.
    let loaded = open_with(|m| m.reverse()).unwrap();
    assert_eq!(loaded.materials.number("base:stone"), Some(8));
    let deep = loaded.world.voxel(0, IVec3::new(0, -1000, 0));
    assert_eq!(loaded.materials.get(deep).unwrap().id, "base:stone");

    for change in [
        |m: &mut Vec<String>| m.push("base:wood".into()),
        |m: &mut Vec<String>| m.push("Not an id".into()),
        |m: &mut Vec<String>| m.extend((0..MAX_MATERIALS).map(|i| format!("a:m{i}"))),
    ] {
        assert!(matches!(open_with(change), Err(SaveError::Damaged(_))));
    }
    // One place is left, and a material of the terrain is new.
    let error = open_with(|m| {
        m.truncate(3);
        m.extend((4..MAX_MATERIALS).map(|i| format!("a:m{i}")));
    });
    assert!(matches!(error, Err(SaveError::TooManyMaterials)));
}

fn base(app: &mut App) {
    app.add_plugins((
        ModdingPlugin {
            game: Game {
                name: "Test",
                version: "1",
            },
            default_generator: "base:hills",
        },
        nice_voxels_base::blocks::plugin,
        nice_voxels_base::terrain::plugin,
    ));
}

/// The base blocks, and a mod that comes before them.
fn with_ore() -> Arc<Registry> {
    registered_by(|app| {
        app.register_material(Material::new("my_mod:ore", "Ore", [1, 2, 3]));
        base(app);
    })
}

fn materials_on_disk(folder: &Path) -> Vec<String> {
    let bytes = fs::read(folder.join(SAVE)).unwrap();
    format::read_save(&bytes, &registry()).unwrap().materials
}

#[test]
fn mods_can_come_and_go() {
    let (_temp, folder) = create();
    let edits = edits(11, 60, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits);
    drop(files);
    let before = contents(&folder);

    // The mod is added. That's on the disk before anything is played.
    let with_ore = with_ore();
    let (mut files, loaded) = super::open(&folder, &with_ore).unwrap();
    const ORE: Voxel = 9;
    assert_eq!(loaded.materials.number("my_mod:ore"), Some(ORE));
    assert_same(&loaded.world, &played(&edits));
    assert_eq!(materials_on_disk(&folder).last().unwrap(), "my_mod:ore");
    let [kept] = &originals(&folder)[..] else {
        panic!("the original is kept once");
    };
    let bytes = |files: Vec<(PathBuf, Vec<u8>)>| files.into_iter().map(|f| f.1).collect::<Vec<_>>();
    assert_eq!(bytes(contents(kept)), bytes(before));
    let block = |y, op| EditCommand {
        shape: EditShape::Block(IVec3::new(3, y, 3)),
        op,
    };
    let ores = [60, 61].map(|y| block(y, EditOp::Place(ORE)));
    write(&mut files, &ores);
    drop(files);

    // The mod is gone, with its ore in the journal and then in the save.
    let at = |y| IVec3::new(3, y, 3) * 4;
    for _ in 0..2 {
        let (mut files, loaded) = open(&folder).unwrap();
        assert_eq!(loaded.notice, None);
        assert_eq!(loaded.world.voxel(0, at(60)), ORE);
        assert_eq!(
            loaded.materials.get(ORE).unwrap().name,
            "Missing: my_mod:ore"
        );
        let [place, remove] = [ores[0], block(60, EditOp::Remove)];
        assert!(place.validate_request(&loaded.materials).is_err());
        assert!(remove.validate_request(&loaded.materials).is_ok());
        files.merge(time(1)).unwrap();
    }
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &[block(60, EditOp::Remove)]);
    drop(files);

    // The mod is back. What was removed stays gone, and nothing had to be added.
    let (_files, loaded) = super::open(&folder, &with_ore).unwrap();
    assert_eq!(loaded.world.voxel(0, at(60)), AIR);
    let ore = loaded.world.voxel(0, at(61));
    assert_eq!(loaded.materials.get(ore).unwrap().name, "Ore");
    assert_eq!(originals(&folder).len(), 1);
}

/// The registry of [`with_ore`], after the ore was renamed twice.
fn with_renamed_ore() -> Arc<Registry> {
    registered_by(|app| {
        app.rename_material("my_mod:ore", "my_mod:raw_ore");
        app.rename_material("my_mod:raw_ore", "my_mod:copper");
        app.register_material(Material::new("my_mod:copper", "Copper", [1, 2, 3]));
        base(app);
    })
}

/// The same, but its author forgot to say that it was renamed.
fn with_new_copper() -> Arc<Registry> {
    registered_by(|app| {
        app.register_material(Material::new("my_mod:copper", "Copper", [1, 2, 3]));
        base(app);
    })
}

/// Voxels in the air: of `material` in the save and in the journal, at the returned places.
fn place_in_both(files: &mut WorldFiles, material: Voxel, x: i32) -> [IVec3; 2] {
    let places = [200, 210].map(|y| IVec3::new(x, y, 0));
    let edits = places.map(|at| EditCommand {
        shape: EditShape::Voxel(at),
        op: EditOp::Place(material),
    });
    write(files, &edits[..1]);
    files.merge(time(0)).unwrap();
    write(files, &edits[1..]);
    places
}

#[test]
fn a_renamed_material_stays() {
    let (_temp, folder) = create();
    let (mut files, loaded) = super::open(&folder, &with_ore()).unwrap();
    let ore = loaded.materials.number("my_mod:ore").unwrap();
    let places = place_in_both(&mut files, ore, 0);
    drop(files);
    let kept = originals(&folder).len();
    for _ in 0..2 {
        let (_files, loaded) = super::open(&folder, &with_renamed_ore()).unwrap();
        assert_eq!(loaded.materials.number("my_mod:copper"), Some(ore));
        assert_eq!(places.map(|at| loaded.world.voxel(0, at)), [ore; 2]);
        assert_eq!(materials_on_disk(&folder)[8..], ["my_mod:copper"]);
        assert_eq!(originals(&folder).len(), kept + 1);
    }
}

#[test]
fn a_rename_declared_too_late_joins_both_materials() {
    let (_temp, folder) = create();
    let (mut files, _) = super::open(&folder, &with_ore()).unwrap();
    let old = place_in_both(&mut files, 9, 0);
    drop(files);
    let (mut files, loaded) = super::open(&folder, &with_new_copper()).unwrap();
    assert_eq!(loaded.materials.number("my_mod:copper"), Some(10));
    assert_eq!(loaded.world.voxel(0, old[0]), 9);
    let new = place_in_both(&mut files, 10, 5);
    // The last of the old ore is only in the journal.
    write(
        &mut files,
        &[EditCommand {
            shape: EditShape::Voxel(IVec3::new(9, 200, 0)),
            op: EditOp::Place(9),
        }],
    );
    drop(files);

    let places = [&old[..], &new, &[IVec3::new(9, 200, 0)]].concat();
    for _ in 0..2 {
        let (_files, loaded) = super::open(&folder, &with_renamed_ore()).unwrap();
        assert!(places.iter().all(|at| loaded.world.voxel(0, *at) == 10));
        assert_eq!(
            loaded.world.edited_full_detail().len(),
            chunk_count(&places)
        );
        assert_eq!(materials_on_disk(&folder)[8..], ["", "my_mod:copper"]);
    }
}

/// How many chunks these voxels are in.
fn chunk_count(places: &[IVec3]) -> usize {
    let mut chunks: Vec<_> = places.iter().map(|at| split(*at).0.to_array()).collect();
    chunks.sort_unstable();
    chunks.dedup();
    chunks.len()
}

/// The journal set aside has a material that the older save doesn't know.
#[test]
fn a_backup_from_before_a_mod_can_be_restored() {
    let (_temp, folder) = create();
    let old_save = fs::read(folder.join(SAVE)).unwrap();
    let (mut files, _) = super::open(&folder, &with_ore()).unwrap();
    write(
        &mut files,
        &[EditCommand {
            shape: EditShape::Voxel(IVec3::new(0, 200, 0)),
            op: EditOp::Place(9),
        }],
    );
    drop(files);
    fs::write(folder.join(SAVE), old_save).unwrap();
    let loaded = load(&folder);
    assert!(loaded.notice.unwrap().contains("newer save"));
    assert_eq!(loaded.world.edited_count(), 0);
}

/// Damages a world's files at random, half of the time with the checksums made right again. The
/// result has to be an error that leaves the files alone, or a world.
fn check_damaged_files(folder: &Path, seed: u64) {
    let original = contents(folder);
    let mut state = seed;
    let mut random = |n: usize| {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        (state >> 33) as usize % n
    };
    let (mut errors, mut worlds) = (0, 0);
    for round in 0..1000 {
        let (path, bytes) = &original[random(2)];
        let mut bytes = bytes.clone();
        for _ in 0..=random(4) {
            let at = random(bytes.len());
            match random(4) {
                0 => bytes[at] = random(256) as u8,
                1 => bytes[at] ^= 1 << random(8),
                2 => drop(bytes.drain(at..(at + random(20)).min(bytes.len()))),
                _ => bytes.insert(at, 0xFF),
            }
        }
        if round % 2 == 0 {
            fix_checksums(&mut bytes);
        }
        fs::write(path, &bytes).unwrap();
        let before = contents(folder);
        match open(folder) {
            Err(_) => {
                errors += 1;
                assert_eq!(contents(folder), before, "round {round}");
            }
            Ok(_) => worlds += 1,
        }
        for (path, _) in contents(folder) {
            fs::remove_file(path).unwrap();
        }
        for (path, bytes) in &original {
            fs::write(path, bytes).unwrap();
        }
    }
    // Both kinds have to come up for this to test anything.
    assert!(
        errors > 300 && worlds > 15,
        "{errors} errors, {worlds} worlds"
    );
}

/// The same, for a world of today's version.
fn check_damaged_new_files(seed: u64) {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(7, 40, 40));
    files.merge(time(0)).unwrap();
    files.write(&batch(0..10)).unwrap();
    files.write(&batch(10..20)).unwrap();
    drop(files);
    fs::remove_dir_all(folder.join(backups::FOLDER)).unwrap();
    check_damaged_files(&folder, seed);
}

// Several tests, so they run at the same time.

#[test]
fn damaged_old_files_never_panic_or_get_overwritten() {
    let (_temp, folder) = create_version_1();
    check_damaged_files(&folder, 4);
}

#[test]
fn damaged_files_never_panic_or_get_overwritten_1() {
    check_damaged_new_files(1);
}

#[test]
fn damaged_files_never_panic_or_get_overwritten_2() {
    check_damaged_new_files(2);
}

#[test]
fn damaged_files_never_panic_or_get_overwritten_3() {
    check_damaged_new_files(3);
}

/// Makes the checksums match the contents again, as far as the lengths still make sense.
fn fix_checksums(bytes: &mut [u8]) {
    let set = |bytes: &mut [u8], at: usize, sum: u32| {
        bytes[at..at + 4].copy_from_slice(&sum.to_le_bytes());
    };
    let mut at = 12;
    if bytes.starts_with(b"NVXLSAVE") {
        while bytes.len() >= at + 16 {
            let length = u64::from_le_bytes(bytes[at + 4..at + 12].try_into().unwrap());
            let end = (at + 16).saturating_add(length as usize);
            if end > bytes.len() {
                return;
            }
            let sum = format::CRC.checksum(&[&bytes[at..at + 12], &bytes[at + 16..end]].concat());
            set(bytes, at + 12, sum);
            at = end;
        }
    } else if bytes.len() >= format::JOURNAL_START {
        set(bytes, 20, format::CRC.checksum(&bytes[12..20]));
        at = format::JOURNAL_START;
        while bytes.len() >= at + 12 {
            let length = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let end = at + 12 + length as usize;
            if end > bytes.len() {
                return;
            }
            set(bytes, at + 4, format::CRC.checksum(&bytes[at..at + 4]));
            set(bytes, at + 8, format::CRC.checksum(&bytes[at + 12..end]));
            at = end;
        }
    }
}

#[test]
fn a_failed_write_is_repaired_by_the_next() {
    let (_temp, folder) = create();
    let edits = edits(8, 30, 50);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..10]);
    // Half a batch, as if the disk was full.
    let half = &format::write_batch(&batch(0..50))[..200];
    let mut file = OpenOptions::new()
        .append(true)
        .open(folder.join(JOURNAL))
        .unwrap();
    file.write_all(half).unwrap();
    write(&mut files, &edits[10..20]);

    // Neither a save nor a journal can be written.
    for name in ["world.save.tmp", "world.journal.tmp"] {
        fs::create_dir(folder.join(name)).unwrap();
    }
    assert!(files.merge(time(1)).is_err());
    write(&mut files, &edits[20..25]);
    // Only the journal can't. Nothing may go into the old one.
    fs::remove_dir(folder.join("world.save.tmp")).unwrap();
    assert!(files.merge(time(1)).is_err());
    let more = Batch {
        edits: edits[25..].to_vec(),
        owner: None,
    };
    assert!(files.write(&more).is_err());
    fs::remove_dir(folder.join("world.journal.tmp")).unwrap();
    files.write(&more).unwrap();
    drop(files);
    let loaded = load(&folder);
    assert_eq!(loaded.notice, None);
    assert_same(&loaded.world, &played(&edits));
}
