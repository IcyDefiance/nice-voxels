//! Making backups, and putting them back.

use super::*;
use crate::save::{
    backups::{Backup, Reason},
    format::Header,
};

#[test]
fn merging_makes_a_backup_every_half_hour_of_play() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    set_time(99);
    assert_eq!(files.time_to_merge(), None, "nothing changed");
    write(&mut files, &edits(5, 5, 50));
    set_time(10);
    assert_eq!(files.time_to_merge(), Some(Duration::from_secs(20 * 60)));
    drop(files);
    // Time also passes between sessions.
    let (mut files, _) = open(&folder).unwrap();
    set_time(31);
    assert_eq!(files.time_to_merge(), Some(Duration::ZERO));
    // The clock was set back.
    set_time(-5);
    assert_eq!(files.time_to_merge(), Some(Duration::ZERO));
    let edits = edits(6, 30, 50);
    for (i, edit) in edits.iter().enumerate() {
        write(&mut files, &[*edit]);
        merge_at(&mut files, 30 * (i as i64 + 1)).unwrap();
        set_time(9999);
        assert_eq!(files.time_to_merge(), None);
    }
    let backups = backups::half_hours(&folder);
    assert!((20..=22).contains(&backups.len()), "{}", backups.len());
    // A backup is a complete save.
    let backup = fs::read(backups::path(&folder, backups[0].time)).unwrap();
    assert_eq!(format::read_save(&backup, &registry()).unwrap(), files.save);
    drop(files);
    // Everything is merged, also for the next session.
    let (files, _) = open(&folder).unwrap();
    assert_eq!(files.time_to_merge(), None);
}

#[test]
fn a_failed_backup_is_tried_again() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(18, 5, 40));
    let in_the_way = folder.join(backups::FOLDER);
    fs::write(&in_the_way, "").unwrap();
    assert!(merge_at(&mut files, 0).is_err());
    fs::remove_file(&in_the_way).unwrap();

    set_time(1);
    assert_eq!(files.time_to_merge(), Some(Duration::ZERO));
    files.merge().unwrap();
    let [backup] = backups::half_hours(&folder).try_into().unwrap();
    assert_eq!(backup.time, time(0));
    assert_eq!(files.time_to_merge(), None);
}

#[test]
fn saves_go_on_without_backups() {
    let (_temp, folder) = create();
    let edits = edits(19, 20, 40);
    let (mut files, _) = open(&folder).unwrap();
    fs::write(folder.join(backups::FOLDER), "").unwrap();

    write(&mut files, &edits[..10]);
    assert!(merge_at(&mut files, 0).is_err());
    write(&mut files, &edits[10..]);
    let first = fs::read(folder.join(SAVE)).unwrap();
    // Only the backup is tried again, until the next save is due.
    assert!(merge_at(&mut files, 1).is_err());
    assert_eq!(fs::read(folder.join(SAVE)).unwrap(), first);
    assert!(merge_at(&mut files, 31).is_err());
    assert_ne!(fs::read(folder.join(SAVE)).unwrap(), first);

    drop(files);
    let journal = fs::metadata(folder.join(JOURNAL)).unwrap();
    assert_eq!(journal.len(), format::JOURNAL_START as u64);
    assert_same(&load(&folder).world, &played(&edits));
}

/// Backups are restored by copying one over the save, which writes into the file that is there.
#[test]
fn restoring_a_backup_leaves_the_others_alone() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    for (i, edit) in edits(12, 2, 40).into_iter().enumerate() {
        write(&mut files, &[edit]);
        merge_at(&mut files, i as i64).unwrap();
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
    merge_at(&mut files, 0).unwrap();
    let backup = backups::path(&folder, backups::half_hours(&folder)[0].time);
    write(&mut files, &edits[20..40]);
    merge_at(&mut files, 60).unwrap();
    write(&mut files, &edits[40..]);
    drop(files);
    fs::copy(backup, folder.join(SAVE)).unwrap();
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
    merge_at(&mut files, 0).unwrap();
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

/// Two saves that follow the same backup are still different ones.
#[test]
fn a_journal_only_continues_its_own_save() {
    let (_temp, folder) = create();
    let edits = edits(15, 60, 40);
    let read = || fs::read(folder.join(SAVE)).unwrap();
    let first = read();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    merge_at(&mut files, 0).unwrap();
    let second = read();
    drop(files);

    // Back to the first, and on in another way.
    fs::write(folder.join(SAVE), first).unwrap();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[20..40]);
    merge_at(&mut files, 60).unwrap();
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
    merge_at(&mut files, 0).unwrap();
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

fn restore(folder: &Path, backup: &Backup, minutes: i64) -> Result<Header, SaveError> {
    set_time(minutes);
    backups::restore(folder, backup, &registry())
}

/// The newest backup is the same as the save, whose journal would continue it.
#[test]
fn every_backup_can_be_restored_again_and_undone() {
    let (_temp, folder) = create();
    let edits = edits(20, 60, 50);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    merge_at(&mut files, 0).unwrap();
    write(&mut files, &edits[20..40]);
    merge_at(&mut files, 30).unwrap();
    write(&mut files, &edits[40..]);
    drop(files);
    let before = contents(&folder);
    let [newest, oldest] = backups::list(&folder).try_into().unwrap();

    for (i, (backup, count)) in [(&newest, 40), (&oldest, 20), (&newest, 40)]
        .into_iter()
        .enumerate()
    {
        restore(&folder, backup, 60 + i as i64).unwrap();
        let loaded = load(&folder);
        assert_eq!(loaded.notice, None);
        assert_same(&loaded.world, &played(&edits[..count]));
        // Playing on changes the world, but not the backup.
        let (mut files, _) = open(&folder).unwrap();
        write(&mut files, &edits[50..]);
    }

    let undo: Vec<_> = backups::list(&folder)
        .into_iter()
        .filter(|backup| backup.reason == Reason::Restoring)
        .collect();
    assert_eq!(undo.len(), 3);
    restore(&folder, &undo[2], 90).unwrap();
    assert_eq!(contents(&folder), before);
    let loaded = load(&folder);
    assert_eq!(loaded.notice, None);
    assert_same(&loaded.world, &played(&edits));
    assert_eq!(backups::list(&folder).len(), 6);
}

#[test]
fn restoring_a_damaged_backup_or_an_open_world_changes_nothing() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(21, 5, 40));
    merge_at(&mut files, 0).unwrap();
    write(&mut files, &edits(22, 5, 40));
    let backup = backups::list(&folder).remove(0);
    let before = contents(&folder);
    assert!(matches!(
        restore(&folder, &backup, 1),
        Err(SaveError::InUse)
    ));
    drop(files);

    // The start is fine, so only reading all of it shows the damage.
    let path = backups::path(&folder, backup.time);
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes).unwrap();
    assert!(restore(&folder, &backup, 1).is_err());
    assert_eq!(contents(&folder), before);
    assert_eq!(backups::list(&folder), [backup]);
}

/// A damaged save or journal is why someone would restore a backup.
#[test]
fn damaged_worlds_can_be_restored() {
    let (_temp, folder) = create();
    let edits = edits(23, 40, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    merge_at(&mut files, 0).unwrap();
    write(&mut files, &edits[20..]);
    drop(files);
    let backup = backups::list(&folder).remove(0);
    let journal = fs::read(folder.join(JOURNAL)).unwrap();

    let break_it: [fn(&Path); 4] = [
        |folder| fs::write(folder.join(SAVE), "nonsense").unwrap(),
        |folder| fs::write(folder.join(JOURNAL), "nonsense").unwrap(),
        |folder| fs::remove_file(folder.join(SAVE)).unwrap(),
        |folder| {
            fs::remove_file(folder.join(SAVE)).unwrap();
            fs::remove_file(folder.join(JOURNAL)).unwrap();
        },
    ];
    for (i, break_it) in break_it.into_iter().enumerate() {
        fs::write(folder.join(JOURNAL), &journal).unwrap();
        break_it(&folder);
        assert!(open(&folder).is_err());
        restore(&folder, &backup, i as i64).unwrap();
        assert_same(&load(&folder).world, &played(&edits[..20]));

        // What was left of it is kept, if there was anything.
        assert_eq!(backups::list(&folder).len(), 1 + (i + 1).min(3));
    }
}

/// A backup from before materials changed has a journal with their old numbers.
#[test]
fn a_backup_from_before_materials_changed_can_be_restored() {
    let (_temp, folder) = create();
    let edits = edits(24, 20, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits);
    drop(files);
    let files = [SAVE, JOURNAL];
    let kept = backups::keep_original(&folder, &files, Reason::ModsChanged).unwrap();
    let before = contents(&folder);
    fs::write(folder.join(SAVE), "nonsense").unwrap();

    let backup = backups::list(&folder).remove(0);
    assert_eq!(backup.reason, Reason::ModsChanged);
    restore(&folder, &backup, 1).unwrap();
    assert_eq!(contents(&folder), before);
    assert!(kept.join(SAVE).exists() && kept.join(JOURNAL).exists());
}

/// The old save's journal mustn't be lost either, and trying again must work.
#[test]
fn a_restore_that_stops_halfway_can_be_repeated_and_undone() {
    let (_temp, folder) = create();
    let edits = edits(25, 60, 40);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[..20]);
    drop(files);
    let world = [SAVE, JOURNAL];
    backups::keep_original(&folder, &world, Reason::ModsChanged).unwrap();
    let backup = backups::list(&folder).remove(0);
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits[20..40]);
    merge_at(&mut files, 1).unwrap();
    write(&mut files, &edits[40..]);
    drop(files);
    let before = contents(&folder);

    // The save can be replaced, but not the journal.
    let in_the_way = folder.join("world.journal.tmp");
    fs::create_dir(&in_the_way).unwrap();
    let error = restore(&folder, &backup, 2).unwrap_err();
    let text = error.to_string();
    let SaveError::PartlyRestored { kept, .. } = error else {
        panic!("{error}");
    };
    let kept = kept.unwrap();
    assert!(text.contains(kept.to_str().unwrap()), "{text}");
    assert_ne!(contents(&folder), before);

    fs::remove_dir(&in_the_way).unwrap();
    restore(&folder, &backup, 3).unwrap();
    assert_same(&load(&folder).world, &played(&edits[..20]));

    let mut undo = backups::list(&folder).into_iter();
    let undo = undo.rfind(|backup| backup.reason == Reason::Restoring);
    restore(&folder, &undo.unwrap(), 4).unwrap();
    assert_eq!(contents(&folder), before);
}

/// A failing disk is why someone would restore a backup.
#[test]
fn unreadable_files_dont_prevent_restoring() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    write(&mut files, &edits(26, 20, 40));
    merge_at(&mut files, 0).unwrap();
    drop(files);
    let backup = backups::list(&folder).remove(0);
    let good = fs::read(folder.join(SAVE)).unwrap();

    for (minutes, names) in [(1, &[JOURNAL][..]), (2, &[SAVE]), (3, &[SAVE, JOURNAL])] {
        fs::write(folder.join(JOURNAL), "a journal").unwrap();
        for name in names {
            // Folders can't be read as files.
            fs::remove_file(folder.join(name)).unwrap();
            fs::create_dir(folder.join(name)).unwrap();
        }
        restore(&folder, &backup, minutes).unwrap();
        assert_eq!(fs::read(folder.join(SAVE)).unwrap(), good);
        assert_eq!(load(&folder).notice, None);

        let backups = fs::read_dir(folder.join(backups::FOLDER)).unwrap();
        let kept = backups.map(|entry| entry.unwrap().path()).max().unwrap();
        for name in [SAVE, JOURNAL] {
            assert_eq!(kept.join(name).is_dir(), names.contains(&name), "{name}");
            assert!(kept.join(name).exists());
        }
    }
}

#[test]
fn a_failed_copy_of_the_original_leaves_nothing_behind() {
    let (_temp, folder) = create();
    fs::create_dir(folder.join(JOURNAL)).unwrap();
    let files = [SAVE, JOURNAL];
    let kept = backups::keep_original(&folder, &files, Reason::Restoring);
    assert!(kept.is_err());
    let backups = fs::read_dir(folder.join(backups::FOLDER)).unwrap();
    assert_eq!(backups.count(), 0);
}

#[test]
fn only_the_chosen_backup_is_deleted() {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    for minutes in [0, 30] {
        write(&mut files, &edits(27, 5, 40));
        merge_at(&mut files, minutes).unwrap();
    }
    let newest = backups::list(&folder).remove(0);
    let refused = backups::delete(&folder, &newest);
    assert!(matches!(refused, Err(SaveError::InUse)));
    drop(files);
    restore(&folder, &newest, 60).unwrap();
    restore(&folder, &newest, 90).unwrap();
    let world = contents(&folder);

    // Two folders, and then two files.
    let mut left = backups::list(&folder);
    assert_eq!(left.len(), 4);
    for i in [1, 1, 0, 0] {
        let deleted = left.remove(i);
        backups::delete(&folder, &deleted).unwrap();
        assert_eq!(backups::list(&folder), left);
        assert!(backups::delete(&folder, &deleted).is_err(), "it's gone");
    }
    assert_eq!(contents(&folder), world);
}
