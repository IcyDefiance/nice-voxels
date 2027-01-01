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
use nice_voxels_multiplayer::{
    save::{
        components::{SaveExt, SavedComponent},
        files::WorldFiles,
        format::Batch,
        worlds::Worlds,
    },
    server::{self, ServerConfig, ServerWorld},
};
use nice_voxels_world::{EditCommand, VOXEL_SIZE_F32, Voxel};
use serde::{Deserialize, Serialize};

/// Updates to time for each case, at 60 a second.
const UPDATES: u32 = 600;

fn main() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&target).unwrap();
    let temp = tempfile::tempdir_in(target).unwrap();
    let worlds = Worlds::new(temp.path(), registry());

    println!("Files (random single voxels and 1 m blocks, near the ground):");
    let mut large = None;
    // Edits, and the width in voxels of the square they're spread over.
    for (edits, spread) in [(1_000, 400), (100_000, 400), (100_000, 4_000)] {
        large = Some(measure_files(&worlds, edits, spread));
    }
    measure_server(&large.unwrap());
    measure_machines(&worlds);
}

/// About what a simple machine would save.
#[derive(Component, Serialize, Deserialize)]
struct Machine {
    at: IVec3,
    ore: Voxel,
    amount: u32,
    progress: f32,
}

impl SavedComponent for Machine {
    const ID: &str = "measure:machine";

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        vec![&mut self.ore]
    }
}

/// Times a server's updates with machines that all change in every update.
fn measure_machines(worlds: &Worlds) {
    fn machines(app: &mut App) {
        mods(app);
        app.register_saved::<Machine>()
            .add_systems(Update, |mut machines: Query<&mut Machine>| {
                for mut machine in &mut machines {
                    machine.progress += 0.01;
                }
            });
    }

    const COUNT: i32 = 10_000;
    println!("The same with {COUNT} machines that always change:");
    let folder = worlds.create("Machines", SEED, RELIEF).unwrap();
    for (case, saved_world) in [("not saved", None), ("saved", Some(folder.clone()))] {
        let config = ServerConfig {
            mods: machines,
            saved_world,
            ..config()
        };
        let mut server = server::build(&config, []).unwrap();
        server.world_mut().spawn_batch((0..COUNT).map(|i| Machine {
            at: ivec3(i, 100, -i),
            ore: WOOD,
            amount: 64,
            progress: 0.0,
        }));
        measure_updates(case, server);
    }

    let journal = std::fs::metadata(folder.join("world.journal")).unwrap();
    let per_second = journal.len() as f64 / f64::from(UPDATES / 60);
    println!("  journal: {:.0} KiB a second", per_second / 1024.0);
}

fn random_edits(count: usize, spread: i32) -> Vec<EditCommand> {
    let (terrain, mut random) = (terrain(), Random(1));
    (0..count)
        .map(|_| random.command(&terrain, spread))
        .collect()
}

/// Writes edits to the journal, this many at a time.
fn write(files: &mut WorldFiles, edits: &[EditCommand], at_once: usize) {
    for edits in edits.chunks(at_once) {
        let batch = Batch {
            edits: edits.to_vec(),
            ..Batch::default()
        };
        files.write(&batch).unwrap();
    }
}

/// Saves a world with random edits and loads it again. Returns its folder.
fn measure_files(worlds: &Worlds, count: usize, spread: i32) -> PathBuf {
    let folder = worlds.create("Measure", SEED, RELIEF).unwrap();
    let kib = |name| std::fs::metadata(folder.join(name)).unwrap().len() as f64 / 1024.0;

    let (mut files, _) = open_files(&folder);
    write(&mut files, &random_edits(count, spread), 1_000);
    let journal = kib("world.journal");
    drop(files);
    let (from_journal, (mut files, _)) = timed(|| open_files(&folder));
    files.merge().unwrap();

    // A second of building at the limit for one player.
    let second = random_edits(20, spread);
    let mut writes = [(); 100].map(|_| timed(|| write(&mut files, &second, 20)).0);
    writes.sort();

    files.merge().unwrap();
    drop(files);
    let (from_save, _) = timed(|| open_files(&folder));

    println!(
        "  {count} edits over {:.0} m: save {:.0} KiB, journal {journal:.0} KiB; loading {:.0} ms, \
         or {:.0} ms if all are in the journal; \
         writing 20 edits {:.2} ms (worst of 100: {:.2} ms)",
        spread as f32 * VOXEL_SIZE_F32,
        kib("world.save"),
        ms(from_save),
        ms(from_journal),
        ms(writes[50]),
        ms(writes[99]),
    );
    folder
}

/// Times a server's updates in the large world while someone builds, with and without saving.
fn measure_server(folder: &Path) {
    println!("Server updates in the last world, with 20 edits a second:");
    let mut unsaved = server::build(&config(), []).unwrap();
    prepare(&mut unsaved, 1, 100_000, 4_000);
    measure_updates("not saved", unsaved);
    let config = ServerConfig {
        saved_world: Some(folder.into()),
        ..config()
    };
    measure_updates("saved", server::build(&config, []).unwrap());

    // Half an hour of building at the limit for one player, merged while the server runs. It has
    // files of its own here, to start the merge at a known time.
    let copy = folder.with_file_name("Copy");
    std::fs::create_dir(&copy).unwrap();
    std::fs::copy(folder.join("world.save"), copy.join("world.save")).unwrap();
    let (mut files, _) = open_files(&copy);
    write(&mut files, &random_edits(36_000, 4_000), 1_000);

    let (start, started) = std::sync::mpsc::channel();
    let merge = std::thread::spawn(move || {
        started.recv().unwrap();
        timed(|| files.merge().unwrap()).0
    });
    let server = server::build(&config, []).unwrap();
    start.send(()).unwrap();
    measure_updates("while merging", server);
    let merging = merge.join().unwrap();
    println!("  that merge, of 36,000 edits, took {:.0} ms", ms(merging));
}

/// Times updates while someone builds as fast as they may, and then stopping.
fn measure_updates(case: &str, mut server: App) {
    let edits = random_edits(UPDATES as usize, 4_000);
    let mut next = Instant::now();
    let mut times = Vec::new();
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

    let first = *times[..60].iter().max().unwrap();
    times.sort();
    println!(
        "  {case}: median {:.2} ms, 99% within {:.2} ms, worst {:.2} ms ({:.2} ms in the first \
         second); stopping {:.1} ms",
        ms(times[times.len() / 2]),
        ms(times[times.len() * 99 / 100]),
        ms(times[times.len() - 1]),
        ms(first),
        ms(stopping),
    );
}
