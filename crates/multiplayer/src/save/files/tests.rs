use std::collections::HashSet;
use std::sync::Arc;

use bevy::{
    app::App,
    math::{IVec3, ivec3},
};
use nice_voxels_modding::{Game, Material, ModdingPlugin, RegisterExt, registered_by};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, ChunkSource, EditOp, EditShape, MAX_MATERIALS, MISSING, Voxel,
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
const WOOD: Voxel = Voxel::from_number(6);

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
        let at = ivec3(x, terrain.height(x, z) + next(12) - 6, z);
        EditCommand {
            shape: match next(2) {
                0 => EditShape::Voxel(at),
                _ => EditShape::block_at(at),
            },
            op: match next(3) {
                0 => EditOp::Remove,
                _ => EditOp::Place(Voxel::from_number(2 + next(8) as u16)),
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
        let [mut x, mut y] = [(); 2].map(|_| vec![AIR; CHUNK_VOLUME]);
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
    let at = EditShape::Block(ivec3(15, 200, 15));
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
        // The old journal is kept, though everything in it is in the new save.
        let leftover = ["the new save", "half a new journal"].contains(&step);
        let told = loaded
            .notice
            .is_some_and(|notice| notice.contains("nothing is missing"));
        assert_eq!(told, leftover, "{step}");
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

/// Backups are restored by copying one over the save, which writes into the file that is there.
#[test]
fn restoring_a_backup_leaves_the_others_alone() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    for (i, edit) in edits(12, 2, 40).into_iter().enumerate() {
        write(&mut files, &[edit]);
        files.merge(time(i as i64)).unwrap();
    }
    drop(files);
    let backups = folder.join(backups::FOLDER);
    let before = contents(&backups);
    let older = before.iter().map(|(path, _)| path).min().unwrap();
    fs::copy(older, folder.join(SAVE)).unwrap();
    assert_eq!(contents(&backups), before);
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
    assert!(loaded.notice.unwrap().contains("another save"));
    assert_same(&loaded.world, &played(&edits[..20]));
    assert_eq!(load(&folder).notice, None);
}

/// A damaged journal is why someone would put a backup back, so it mustn't be in the way.
#[test]
fn a_backup_can_replace_a_world_with_a_damaged_journal() {
    let (_temp, folder) = create();
    let edits = edits(13, 40, 40);
    let (mut files, _) = open(&folder).unwrap();
    let backup = fs::read(folder.join(SAVE)).unwrap();
    write(&mut files, &edits[..10]);
    files.merge(time(0)).unwrap();
    write(&mut files, &edits[10..20]);
    write(&mut files, &edits[20..]);
    drop(files);
    let mut journal = fs::read(folder.join(JOURNAL)).unwrap();
    journal[format::JOURNAL_START + 20] ^= 1;
    fs::write(folder.join(JOURNAL), journal).unwrap();
    assert!(matches!(open(&folder), Err(SaveError::Damaged(_))));

    fs::write(folder.join(SAVE), backup).unwrap();
    let loaded = load(&folder);
    assert!(loaded.notice.unwrap().contains("another save"));
    assert_eq!(loaded.world.edited_count(), 0);
}

/// Going back to a backup and playing on makes saves with the same numbers as before.
#[test]
fn a_journal_only_continues_its_own_save() {
    let (_temp, folder) = create();
    let edits = edits(15, 60, 40);
    let read = || fs::read(folder.join(SAVE)).unwrap();
    let first = read();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    files.merge(time(0)).unwrap();
    let second = read();
    drop(files);

    // Back to the first, and on in another way.
    fs::write(folder.join(SAVE), first).unwrap();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[20..40]);
    files.merge(time(60)).unwrap();
    write(&mut files, &edits[40..]);
    drop(files);

    fs::write(folder.join(SAVE), second).unwrap();
    let loaded = load(&folder);
    assert_same(&loaded.world, &played(&edits[..20]));
    assert!(loaded.notice.unwrap().contains("another save"));
}

/// The first save's journal was merged into the second, but this is another journal.
#[test]
fn edits_after_going_back_are_kept_when_going_forward_again() {
    let (_temp, folder) = create();
    let edits = edits(16, 40, 40);
    let first = fs::read(folder.join(SAVE)).unwrap();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    files.merge(time(0)).unwrap();
    drop(files);
    let second = fs::read(folder.join(SAVE)).unwrap();

    fs::write(folder.join(SAVE), first).unwrap();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[20..]);
    drop(files);
    let journal = fs::read(folder.join(JOURNAL)).unwrap();

    fs::write(folder.join(SAVE), second).unwrap();
    let loaded = load(&folder);
    assert_same(&loaded.world, &played(&edits[..20]));
    assert!(loaded.notice.unwrap().contains("another save"));
    let mut files = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    assert!(files.any(|path| path.is_file() && fs::read(path).unwrap() == journal));
}

/// A world from someone else may have links where the game writes.
#[cfg(unix)]
#[test]
fn links_dont_make_the_game_write_elsewhere() {
    let (temp, folder) = create();
    let other = temp.path().join("notes.txt");
    fs::write(&other, "mine").unwrap();
    for name in ["world.save.tmp", "world.journal.tmp"] {
        std::os::unix::fs::symlink(&other, folder.join(name)).unwrap();
    }
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(14, 5, 40));
    files.merge(time(0)).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"mine");
}

/// The new save is in place, but the system couldn't confirm that it's on the disk.
#[cfg(unix)]
#[test]
fn a_merge_can_fail_after_replacing_the_save() {
    use std::os::unix::fs::PermissionsExt;

    let (_temp, folder) = create();
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    let edits = edits(17, 40, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    let before = fs::read(folder.join(SAVE)).unwrap();

    // Files can be changed, but the folder can't be opened to sync it.
    allow(0o300);
    let result = files.merge(time(0));
    allow(0o700);
    assert!(matches!(result, Err(SaveError::Io { .. })));
    assert_ne!(fs::read(folder.join(SAVE)).unwrap(), before);

    write(&mut files, &edits[20..]);
    drop(files);
    assert_same(&load(&folder).world, &played(&edits));
}

#[test]
fn a_failed_backup_is_tried_again() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(18, 5, 40));
    let in_the_way = folder.join(backups::FOLDER);
    fs::write(&in_the_way, "").unwrap();
    let start = Timestamp::from_second(time(0).as_second()).unwrap();
    let later = start + SignedDuration::from_mins(1);
    assert!(files.merge(start).is_err());
    fs::remove_file(&in_the_way).unwrap();

    assert_eq!(files.time_to_merge(later), Some(Duration::ZERO));
    files.merge(later).unwrap();
    assert_eq!(backups::list(&folder), [start]);
    assert_eq!(files.time_to_merge(later), None);
}

#[test]
fn saves_go_on_without_backups() {
    let (_temp, folder) = create();
    let edits = edits(19, 20, 40);
    let (mut files, _) = open(&folder).unwrap();
    fs::write(folder.join(backups::FOLDER), "").unwrap();

    write(&mut files, &edits[..10]);
    assert!(files.merge(time(0)).is_err());
    write(&mut files, &edits[10..]);
    let first = fs::read(folder.join(SAVE)).unwrap();
    // Only the backup is tried again, until the next save is due.
    assert!(files.merge(time(1)).is_err());
    assert_eq!(fs::read(folder.join(SAVE)).unwrap(), first);
    assert!(files.merge(time(31)).is_err());
    assert_ne!(fs::read(folder.join(SAVE)).unwrap(), first);

    drop(files);
    let journal = fs::metadata(folder.join(JOURNAL)).unwrap();
    assert_eq!(journal.len(), format::JOURNAL_START as u64);
    assert_same(&load(&folder).world, &played(&edits));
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

/// The folders with originals of worlds whose materials changed.
fn originals(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder.join(backups::FOLDER)) else {
        return Vec::new();
    };
    let paths = entries.map(|entry| entry.unwrap().path());
    paths.filter(|path| path.is_dir()).collect()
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

fn ore() -> Material {
    Material::new("my_mod:ore", "Ore", [1, 2, 3])
}

fn copper() -> Material {
    Material::new("my_mod:copper", "Copper", [4, 5, 6])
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
fn mods_can_come_and_go() {
    let (_temp, folder) = create();
    let edits = edits(11, 60, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits);
    drop(files);
    let before = contents(&folder);

    // The mod is added. The new numbers are on the disk before anything is played.
    let with_ore = with_ore();
    let ore = with_ore.materials().number("my_mod:ore").unwrap();
    let (mut files, loaded) = super::open(&folder, &with_ore).unwrap();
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
        files.merge(time(1)).unwrap();
    }
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &[block(60, EditOp::Remove)]);
    drop(files);

    // The mod is back, but the ore isn't. The rest is as it was.
    let (_files, loaded) = super::open(&folder, &with_ore).unwrap();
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
    let result = super::open(&folder, &with_ore);
    assert!(matches!(result, Err(SaveError::Io { .. })));
    fs::remove_file(folder.join(backups::FOLDER)).unwrap();
    assert_eq!(contents(&folder), before);

    fs::create_dir(folder.join("world.save.tmp")).unwrap();
    let result = super::open(&folder, &with_ore);
    assert!(matches!(result, Err(SaveError::Io { .. })));
    fs::remove_dir(folder.join("world.save.tmp")).unwrap();
    assert_eq!(contents(&folder), before);

    // The new save is there, but the journal is still the old one.
    super::open(&folder, &with_ore).unwrap();
    fs::write(folder.join(JOURNAL), journal).unwrap();
    let (_files, loaded) = super::open(&folder, &with_ore).unwrap();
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
    files.merge(time(0)).unwrap();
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
        app.rename_material("my_mod:ore", "my_mod:raw_ore");
        app.rename_material("my_mod:raw_ore", "my_mod:copper");
        app.register_material(copper());
    });
    let number = renamed.materials().number("my_mod:copper").unwrap();
    for (before, ids) in [
        (with_ore(), &["my_mod:ore"][..]),
        (with_both, &["my_mod:ore", "my_mod:copper"]),
    ] {
        let (_temp, folder) = create();
        let mut places = Vec::new();
        for (x, id) in (0..).zip(ids) {
            let (mut files, _) = super::open(&folder, &before).unwrap();
            let old = before.materials().number(id).unwrap();
            assert_ne!(old, number);
            places.extend(place_in_both(&mut files, old, x));
        }
        let kept = originals(&folder).len();
        for _ in 0..2 {
            let (_files, loaded) = super::open(&folder, &renamed).unwrap();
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
    let (mut files, _) = super::open(&folder, &with_ore()).unwrap();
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

/// Damages a world's files at random, half of the time with the checksums made right again. The
/// result has to be an error that leaves the files alone, or a world.
fn check_damaged_files(seed: u64) {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(7, 40, 40));
    files.merge(time(0)).unwrap();
    files.write(&batch(0..10)).unwrap();
    files.write(&batch(10..20)).unwrap();
    drop(files);
    fs::remove_dir_all(folder.join(backups::FOLDER)).unwrap();
    let original = contents(&folder);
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
        let before = contents(&folder);
        match open(&folder) {
            Err(_) => {
                errors += 1;
                assert_eq!(contents(&folder), before, "round {round}");
            }
            Ok(_) => worlds += 1,
        }
        for (path, _) in contents(&folder) {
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

// Several tests, so they run at the same time.

#[test]
fn damaged_files_never_panic_or_get_overwritten_1() {
    check_damaged_files(1);
}

#[test]
fn damaged_files_never_panic_or_get_overwritten_2() {
    check_damaged_files(2);
}

#[test]
fn damaged_files_never_panic_or_get_overwritten_3() {
    check_damaged_files(3);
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
        set(bytes, 28, format::CRC.checksum(&bytes[12..28]));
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

#[test]
fn long_lists_of_ids_are_cut_short() {
    let ids: Vec<_> = (1..=MAX_MATERIALS).map(|i| format!("a:m{i}")).collect();
    assert_eq!(first_few(&ids[..1]), "a:m1");
    assert_eq!(first_few(&ids[..5]), "a:m1, a:m2, a:m3, a:m4, a:m5");
    let six = first_few(&ids[..6]);
    assert_eq!(six, "a:m1, a:m2, a:m3, a:m4, a:m5 and 1 more");
    assert!(first_few(&ids).ends_with("a:m5 and 16378 more"));
}
