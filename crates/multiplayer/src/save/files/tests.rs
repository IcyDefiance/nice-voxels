mod damage;
mod materials;
mod restoring;

use super::*;
use crate::save::{
    format::tests::{batch, pose, registry, terrain},
    worlds::Worlds,
};
use bevy::math::ivec3;
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, EditOp, EditShape, Node, SourceFailed, Voxel,
    VoxelPos, ground,
};
use std::{ops::Range, sync::Arc};
use tempfile::TempDir;

const SEED: u64 = 7;
const RELIEF: f32 = 30.0;
/// The number of `base:wood`.
const WOOD: Voxel = Voxel::from_number(6);

/// [`super::open`] with the base blocks.
fn open(folder: &Path) -> Result<(WorldFiles, Loaded), SaveError> {
    super::open(folder, &registry())
}

/// A new world in a temporary folder, made at [`time`] 0.
fn create() -> (TempDir, PathBuf) {
    set_time(0);
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path(), registry())
        .create("Test", SEED, RELIEF)
        .unwrap();
    (temp, folder)
}

fn time(minutes: i64) -> Timestamp {
    Timestamp::from_second(1_800_000_000).unwrap() + SignedDuration::from_mins(minutes)
}

fn set_time(minutes: i64) {
    clock::set(time(minutes));
}

fn merge_at(files: &mut WorldFiles, minutes: i64) -> Result<(), SaveError> {
    set_time(minutes);
    files.merge()
}

/// Returns random numbers below its argument, always the same ones for a seed.
fn random(seed: u64) -> impl FnMut(usize) -> usize {
    let mut state = seed;
    move |below| {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        (state >> 33) as usize % below
    }
}

/// Random edits near the ground.
fn edits(seed: u64, count: usize, spread: i32) -> Vec<EditCommand> {
    let terrain = terrain(SEED, RELIEF);
    let mut random = random(seed);
    let mut next = |n: i32| random(n as usize) as i32;
    let one = |_| {
        let (x, z) = (next(spread), next(spread));
        let at = ivec3(x, ground(&*terrain, x, z) + next(12) - 6, z);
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

/// A chunk that isn't the same in both worlds, at any level of detail.
fn difference(a: &EditedWorld, b: &EditedWorld) -> Option<Node> {
    let mut nodes = [a.edited_nodes(), b.edited_nodes()].concat().into_iter();
    nodes.find(|node| {
        let [mut x, mut y] = [(); 2].map(|_| vec![AIR; CHUNK_VOLUME]);
        a.chunk(node.level, node.pos).unpack(&mut x);
        b.chunk(node.level, node.pos).unpack(&mut y);
        x != y
    })
}

#[track_caller]
fn assert_same(a: &EditedWorld, b: &EditedWorld) {
    assert_eq!(difference(a, b), None, "this chunk differs");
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
                merge_at(&mut files, 40).unwrap();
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
    merge_at(&mut files, 1).unwrap();
    assert!(!files.save.chunks.is_empty());
    write(&mut files, &[remove]);
    merge_at(&mut files, 2).unwrap();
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
    merge_at(&mut files, 1).unwrap();
    drop(files);

    let (mut files, loaded) = open(&folder).unwrap();
    assert_eq!(loaded.owner, Some(pose(2.0)));
    files.write(&owner(3.0)).unwrap();
    merge_at(&mut files, 2).unwrap();
    drop(files);
    assert_eq!(load(&folder).owner, Some(pose(3.0)));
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
        ("the new save", |files| files.write_save().unwrap()),
        ("half a new journal", |files| {
            files.write_save().unwrap();
            fs::write(files.folder.join("world.journal.tmp"), "NVXL").unwrap();
        }),
        ("the new journal", |files| {
            files.write_save().unwrap();
            files.start_journal().unwrap();
        }),
    ];
    let edits = edits(2, 300, 100);
    for (step, stop_after) in steps {
        let (_temp, folder) = create();
        let (mut files, _) = open(&folder).unwrap();
        write(&mut files, &edits[..100]);
        merge_at(&mut files, 0).unwrap();
        write(&mut files, &edits[100..200]);
        set_time(1);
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
    let result = merge_at(&mut files, 0);
    allow(0o700);
    assert!(matches!(result, Err(SaveError::Io { .. })));
    assert_ne!(fs::read(folder.join(SAVE)).unwrap(), before);

    write(&mut files, &edits[20..]);
    drop(files);
    assert_same(&load(&folder).world, &played(&edits));
}

#[test]
fn a_world_opens_only_once() {
    let (_temp, folder) = create();
    let first = open(&folder).unwrap();
    assert!(matches!(open(&folder), Err(SaveError::InUse)));
    drop(first);
    open(&folder).unwrap();
}

#[test]
fn a_folder_without_a_world_stays_empty() {
    let temp = tempfile::tempdir().unwrap();
    assert!(matches!(open(temp.path()), Err(SaveError::Io { .. })));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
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
    assert!(merge_at(&mut files, 1).is_err());
    write(&mut files, &edits[20..25]);
    // Only the journal can't. Nothing may go into the old one.
    fs::remove_dir(folder.join("world.save.tmp")).unwrap();
    assert!(merge_at(&mut files, 1).is_err());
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

/// Terrain that a mod no longer makes.
struct Failed;

impl ChunkSource for Failed {
    fn chunk(&self, _: u32, _: ChunkPos) -> Chunk {
        Chunk::Uniform(MISSING)
    }

    fn voxel(&self, _: u32, _: VoxelPos) -> Voxel {
        MISSING
    }

    fn surface_range(&self) -> Range<i32> {
        0..1
    }

    fn failure(&self) -> Option<SourceFailed> {
        Some(SourceFailed {
            generator: "test:failed".into(),
            reason: "it took too long".into(),
        })
    }
}

#[test]
fn failed_terrain_never_gets_into_a_save() {
    let (_temp, folder) = create();
    let edits = edits(1, 200, 100);
    let before = fs::read(folder.join(SAVE)).unwrap();

    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..100]);
    files.terrain = Box::new(Failed);
    for minutes in [40, 80] {
        let error = merge_at(&mut files, minutes).unwrap_err();
        assert!(matches!(error, SaveError::Terrain(_)), "{error}");
    }
    assert!(fs::read(folder.join(SAVE)).unwrap() == before);

    // The journal goes on.
    write(&mut files, &edits[100..]);
    drop(files);
    assert_same(&load(&folder).world, &played(&edits));
}
