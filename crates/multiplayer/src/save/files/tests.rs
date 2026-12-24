use bevy::math::IVec3;
use nice_voxels_world::{CHUNK_VOLUME, ChunkSource, EditOp, EditShape, material};
use tempfile::TempDir;

use super::*;
use crate::save::{
    format::tests::{batch, pose},
    worlds::Worlds,
};

const SEED: u64 = 7;
const RELIEF: f32 = 30.0;

/// A new world in a temporary folder.
fn create() -> (TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path())
        .create("Test", SEED, RELIEF)
        .unwrap();
    (temp, folder)
}

fn time(minutes: i64) -> Timestamp {
    Timestamp::now() + SignedDuration::from_mins(minutes)
}

/// Random edits near the ground.
fn edits(seed: u64, count: usize, spread: i32) -> Vec<EditCommand> {
    let (terrain, mut state) = (Terrain::new(SEED, RELIEF), seed);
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
                _ => EditOp::Place(material::PLACEABLE[next(8) as usize]),
            },
        }
    };
    (0..count).map(one).collect()
}

/// The world that `edits` make when applied one by one, as in the game.
fn played(edits: &[EditCommand]) -> EditedWorld {
    let world = EditedWorld::new(Terrain::new(SEED, RELIEF));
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
        [EditOp::Place(material::WOOD), EditOp::Remove].map(|op| EditCommand { shape: at, op });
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
    assert_eq!(format::read_save(&backup).unwrap(), files.save);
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

/// Damages the files at random, half of the time with the checksums made right again. The result
/// has to be an error that leaves the files alone, or a world.
#[test]
fn damaged_files_never_panic_or_get_overwritten() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(7, 40, 40));
    files.merge(time(0)).unwrap();
    files.write(&batch(0..10)).unwrap();
    files.write(&batch(10..20)).unwrap();
    drop(files);
    fs::remove_dir_all(folder.join(backups::FOLDER)).unwrap();
    let original = contents(&folder);
    let mut state = 1_u64;
    let mut random = |n: usize| {
        state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        (state >> 33) as usize % n
    };
    let (mut errors, mut worlds) = (0, 0);
    for round in 0..3000 {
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
        errors > 1000 && worlds > 50,
        "{errors} errors, {worlds} worlds"
    );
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
            let sum = crc32fast::hash(&[&bytes[at..at + 12], &bytes[at + 16..end]].concat());
            set(bytes, at + 12, sum);
            at = end;
        }
    } else if bytes.len() >= format::JOURNAL_START {
        set(bytes, 20, crc32fast::hash(&bytes[12..20]));
        at = format::JOURNAL_START;
        while bytes.len() >= at + 12 {
            let length = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let end = at + 12 + length as usize;
            if end > bytes.len() {
                return;
            }
            set(bytes, at + 4, crc32fast::hash(&bytes[at..at + 4]));
            set(bytes, at + 8, crc32fast::hash(&bytes[at + 12..end]));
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

/// Files written by the first version of the format. If this fails, saves that players have can't
/// be loaded any more: raise `format::VERSION` and convert or refuse the old ones. Then store new
/// files with `cargo test -p nice-voxels-multiplayer store_example -- --ignored`.
#[test]
fn loads_stored_files() {
    let temp = tempfile::tempdir().unwrap();
    for (name, bytes) in [
        (SAVE, &include_bytes!("v1.save")[..]),
        (JOURNAL, &include_bytes!("v1.journal")[..]),
    ] {
        fs::write(temp.path().join(name), bytes).unwrap();
    }
    match open(temp.path()) {
        Ok((files, loaded)) => {
            assert_eq!(files.save.header.name, "Example");
            assert_eq!(loaded.owner, Some(pose(2.0)));
            assert_same(&loaded.world, &played(&edits(9, 60, 60)));
        }
        // Expected once the terrain generator has changed. The rest is still checked.
        Err(SaveError::Generator) => {}
        Err(error) => panic!("{error}"),
    }
    assert_eq!(
        format::read_journal(include_bytes!("v1.journal"))
            .unwrap()
            .edits
            .len(),
        30
    );
}

#[test]
#[ignore = "writes into the source folder"]
fn store_example() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Worlds::new(temp.path())
        .create("Example", SEED, RELIEF)
        .unwrap();
    let (mut files, _) = open(&folder).unwrap();
    let edits = edits(9, 60, 60);
    write(&mut files, &edits[..30]);
    files.merge(time(0)).unwrap();
    let last = Batch {
        edits: edits[30..].to_vec(),
        owner: Some(pose(2.0)),
    };
    files.write(&last).unwrap();
    let to = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/save/files");
    for (name, extension) in [(SAVE, "save"), (JOURNAL, "journal")] {
        let to = to.join(format!("v{}.{extension}", format::VERSION));
        fs::copy(folder.join(name), to).unwrap();
    }
}
