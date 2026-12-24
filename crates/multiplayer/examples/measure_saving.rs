//! Measures saving and loading worlds, and whether saving slows the server down. It writes to a
//! temporary folder in `target`, which it deletes. Takes about a minute. Run with:
//!
//! ```sh
//! cargo run --release -p nice-voxels-multiplayer --example measure_saving
//! ```

#[path = "../tests/common/mod.rs"]
mod common;

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use bevy::prelude::*;
use common::*;
use jiff::Timestamp;
use nice_voxels_multiplayer::{
    save::{
        files::{self, WorldFiles},
        format::Batch,
        worlds::Worlds,
    },
    server::{self, ServerConfig, ServerWorld},
};
use nice_voxels_world::EditCommand;

/// Updates to time for each case, at 60 a second.
const UPDATES: u32 = 600;

fn main() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let temp = tempfile::tempdir_in(target).unwrap();
    let worlds = Worlds::new(temp.path());
    println!("Files (random single voxels and 1 m blocks, near the ground):");
    let mut large = None;
    // Edits, and the width in voxels of the square they're spread over.
    for (edits, spread) in [(1_000, 400), (100_000, 400), (100_000, 4_000)] {
        large = Some(measure_files(&worlds, edits, spread));
    }
    measure_server(&large.unwrap());
}

fn random_edits(count: usize, spread: i32) -> Vec<EditCommand> {
    let (terrain, mut random) = (terrain(), Random(1));
    (0..count)
        .map(|_| random.command(&terrain, spread))
        .collect()
}

fn write(files: &mut WorldFiles, edits: &[EditCommand]) {
    let batch = Batch {
        edits: edits.to_vec(),
        owner: None,
    };
    files.write(&batch).unwrap();
}

/// Returns the folder of the world it made.
fn measure_files(worlds: &Worlds, count: usize, spread: i32) -> PathBuf {
    let folder = worlds.create("Measure", SEED, RELIEF).unwrap();
    let kib = |name| std::fs::metadata(folder.join(name)).unwrap().len() as f64 / 1024.0;
    let (mut files, _) = files::open(&folder).unwrap();
    random_edits(count, spread)
        .chunks(1_000)
        .for_each(|edits| write(&mut files, edits));
    let journal = kib("world.journal");
    drop(files);
    let (from_journal, (mut files, _)) = timed(|| files::open(&folder).unwrap());
    files.merge(Timestamp::now()).unwrap();
    // A second of building at the limit for one player.
    let second = random_edits(20, spread);
    let mut flushes: Vec<f64> = (0..100)
        .map(|_| timed(|| write(&mut files, &second)).0)
        .collect();
    flushes.sort_by(f64::total_cmp);
    files.merge(Timestamp::now()).unwrap();
    drop(files);
    let (from_save, _) = timed(|| files::open(&folder).unwrap());
    println!(
        "  {count} edits over {:.0} m: save {:.0} KiB, journal {journal:.0} KiB; loading {from_save:.0} ms, \
         or {from_journal:.0} ms if all are in the journal; \
         writing 20 edits {:.2} ms (worst of 100: {:.2} ms)",
        spread as f32 / 4.0,
        kib("world.save"),
        flushes[50],
        flushes[99],
    );
    folder
}

/// The time in milliseconds, and the result.
fn timed<T>(work: impl FnOnce() -> T) -> (f64, T) {
    let started = Instant::now();
    let result = work();
    (started.elapsed().as_secs_f64() * 1e3, result)
}

/// Times a server's updates in the large world while someone builds, with and without saving.
fn measure_server(folder: &Path) {
    println!("Server updates in the last world, with 20 edits a second:");
    let mut unsaved = server::build(&config(), []).unwrap();
    prepare(&mut unsaved, 1, 100_000, 4_000);
    time_updates("not saved", unsaved);
    let config = ServerConfig {
        saved_world: Some(folder.into()),
        ..config()
    };
    time_updates("saved", server::build(&config, []).unwrap());

    // Half an hour of building at the limit for one player, merged while the server runs. It has
    // files of its own here, to start the merge at a known time.
    let copy = folder.with_file_name("Copy");
    std::fs::create_dir(&copy).unwrap();
    std::fs::copy(folder.join("world.save"), copy.join("world.save")).unwrap();
    let (mut files, _) = files::open(&copy).unwrap();
    let edits = random_edits(36_000, 4_000);
    edits.chunks(1_000).for_each(|e| write(&mut files, e));
    let (start, started) = std::sync::mpsc::channel();
    let merge = std::thread::spawn(move || {
        started.recv().unwrap();
        timed(|| files.merge(Timestamp::now()).unwrap()).0
    });
    let server = server::build(&config, []).unwrap();
    start.send(()).unwrap();
    time_updates("while merging", server);
    println!(
        "  that merge, of 36,000 edits, took {:.0} ms",
        merge.join().unwrap()
    );
}

fn time_updates(case: &str, mut server: App) {
    let edits = random_edits(UPDATES as usize, 4_000);
    let mut next = Instant::now();
    let mut times: Vec<f64> = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        next += Duration::from_secs(1) / 60;
        let (time, ()) = timed(|| {
            if i % 3 == 0 {
                let mut world = server.world_mut().resource_mut::<ServerWorld>();
                world.apply(edit);
            }
            server.update();
        });
        times.push(time);
    }
    let (stopping, ()) = timed(|| server::shut_down(server).unwrap());
    let first: f64 = times[..60].iter().copied().fold(0.0, f64::max);
    times.sort_by(f64::total_cmp);
    println!(
        "  {case}: median {:.2} ms, 99% within {:.2} ms, worst {:.2} ms ({first:.2} ms in the first \
         second); stopping {stopping:.1} ms",
        times[times.len() / 2],
        times[times.len() * 99 / 100],
        times[times.len() - 1],
    );
}
