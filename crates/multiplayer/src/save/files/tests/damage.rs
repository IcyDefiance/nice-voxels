//! Opening files that are damaged, or made to cause trouble.

use super::*;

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

/// Damages a world's files at random, half of the time with the checksums made right again. The
/// result has to be an error that leaves the files alone, or a world. If the checksums are wrong, it
/// has to be the world as it was after one of the journal's batches.
fn check_damaged_files(seed: u64) {
    let (_temp, folder) = create();
    let (mut files, _) = open(&folder).unwrap();
    let mut edits = edits(7, 40, 40);
    let mut possible = vec![played(&edits)];
    write(&mut files, &edits);
    merge_at(&mut files, 0).unwrap();
    for batch in [batch(0..10), batch(10..20)] {
        files.write(&batch).unwrap();
        edits.extend(batch.edits);
        possible.push(played(&edits));
    }
    drop(files);
    fs::remove_dir_all(folder.join(backups::FOLDER)).unwrap();
    let original = contents(&folder);
    let mut random = random(seed);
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
        let fixed = round % 2 == 0;
        if fixed {
            fix_checksums(&mut bytes);
        }
        fs::write(path, &bytes).unwrap();
        let before = contents(&folder);
        match open(&folder) {
            Err(_) => {
                errors += 1;
                assert_eq!(contents(&folder), before, "round {round}");
            }
            Ok((_, loaded)) => {
                worlds += 1;
                let is_loaded = |world| difference(world, &loaded.world).is_none();
                assert!(fixed || possible.iter().any(is_loaded), "round {round}");
            }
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
    merge_at(&mut files, 0).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"mine");
}
