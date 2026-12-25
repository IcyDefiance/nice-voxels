//! Measures drawing the voxel world, without a window. Run with:
//!
//! ```sh
//! cargo run --release --no-default-features --features benchmark -- --benchmark [flags]
//! ```
//!
//! - `--view <m>`: view radius (default 512).
//! - `--detail <m>`: full-detail radius (default 128).
//! - `--relief <m>`: height range of the terrain (default 30).
//! - `--shadows <m>`: shadow distance, 0 for none (default 300).
//! - `--size <width>x<height>`: resolution (default 2560x1440).
//! - `--screenshots <folder>`: save a picture from each phase.
//!
//! Set `WGPU_ADAPTER_NAME` to part of a GPU's name to choose between several.
//!
//! It loads the world, holds still, makes edits and times how long they take to show, then flies
//! straight at 50 m/s and 200 m/s.

use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

use bevy::{
    app::ScheduleRunnerPlugin,
    camera::RenderTarget,
    diagnostic::DiagnosticsStore,
    prelude::*,
    render::{
        diagnostic::{MeshAllocatorDiagnosticPlugin, RenderDiagnosticsPlugin},
        render_resource::TextureFormat,
        renderer::RenderAdapterInfo,
        view::screenshot::{Screenshot, save_to_disk},
    },
};
use nice_voxels_base::terrain::Hills;
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::{
    client::{EditRequest, WorldSettings},
    server::{EditLimits, ServerConfig},
};
use nice_voxels_world::{EditCommand, EditOp, EditShape, Voxel};

use super::streaming::EditTiming;
use super::{
    VoxelViewSettings,
    environment::set_up_camera,
    streaming::{ChunkStreamer, VOXEL_SIZE},
};
use crate::{
    AppSystems,
    player::CameraSystems,
    screens::Screen,
    session::{self, NewWorld, Play, WorldChoice},
};

/// Frames to draw before measuring, so one-off work like compiling shaders isn't counted.
const WARM_UP_FRAMES: u32 = 200;
/// How far above the ground the camera starts, in metres.
const START_HEIGHT: f32 = 20.0;
/// How long to measure each phase after loading.
const PHASE: Duration = Duration::from_secs(10);
/// Give up if the world hasn't loaded by then.
const LOAD_LIMIT: Duration = Duration::from_secs(300);

/// Whether the command line asks for a benchmark.
pub fn requested() -> bool {
    std::env::args().any(|a| a == "--benchmark")
}

/// Replaces the window and menus with a benchmark run.
pub fn plugin(app: &mut App) {
    let mut view = VoxelViewSettings {
        view_radius: 512.0,
        ..default()
    };
    let mut world = ServerConfig {
        relief: 30.0,
        // It edits from far away.
        edit_limits: EditLimits::NONE,
        ..NewWorld::default().0
    };
    let mut size = UVec2::new(2560, 1440);
    let mut screenshots = None;
    let mut args = std::env::args().skip(1).filter(|a| a != "--benchmark");
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} needs a value"));
        let number = || value.parse::<f32>().expect("expected a number");
        match flag.as_str() {
            "--view" => view.view_radius = number(),
            "--detail" => view.detail_radius = number(),
            "--relief" => world.relief = number(),
            "--shadows" => view.shadow_distance = number(),
            "--size" => {
                let (w, h) = value.split_once('x').expect("expected <width>x<height>");
                size = UVec2::new(w.parse().unwrap(), h.parse().unwrap());
            }
            "--screenshots" => screenshots = Some(PathBuf::from(value)),
            _ => panic!("unknown flag {flag}"),
        }
    }
    app.insert_resource(view)
        .insert_resource(NewWorld(world))
        .insert_resource(Benchmark {
            size,
            screenshots,
            target: Handle::default(),
            phase: Phase::Load,
            started: Instant::now(),
            last_frame: Instant::now(),
            warm_up: WARM_UP_FRAMES,
            frames: Vec::new(),
            backlog: 0,
            memory_before: gpu_memory(),
        })
        .add_plugins((
            ScheduleRunnerPlugin::run_loop(Duration::ZERO),
            RenderDiagnosticsPlugin,
            MeshAllocatorDiagnosticPlugin,
        ))
        .add_systems(PostStartup, start)
        // The benchmark moves the camera itself. The player stands on the ground meanwhile.
        .configure_sets(RunFixedMainLoop, CameraSystems.run_if(|| false))
        .add_systems(
            OnEnter(Screen::Gameplay),
            (place_camera.after(set_up_camera), start_clock),
        )
        .add_systems(
            Update,
            run.before(AppSystems::Simulate)
                .run_if(resource_exists::<ChunkStreamer>),
        );
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Load,
    Still,
    /// Editing, in one of [`EDIT_CASES`].
    Edit(usize),
    /// At this many metres per second.
    Fly(f32),
    Done,
}

#[derive(Resource)]
struct Benchmark {
    size: UVec2,
    screenshots: Option<PathBuf>,
    target: Handle<Image>,
    phase: Phase,
    started: Instant,
    last_frame: Instant,
    warm_up: u32,
    /// Frame times in this phase, in milliseconds.
    frames: Vec<f64>,
    /// Missing chunks, added up over this phase's frames.
    backlog: usize,
    /// In MiB.
    memory_before: Option<u32>,
}

/// Points the camera at an image and skips the menus.
fn start(
    mut commands: Commands,
    mut benchmark: ResMut<Benchmark>,
    mut images: ResMut<Assets<Image>>,
    camera: Single<Entity, With<Camera3d>>,
    adapter: Res<RenderAdapterInfo>,
) {
    let size = benchmark.size;
    let format = TextureFormat::Rgba8UnormSrgb;
    benchmark.target = images.add(Image::new_target_texture(size.x, size.y, format, None));
    commands
        .entity(*camera)
        .insert(RenderTarget::Image(benchmark.target.clone().into()));
    commands.queue(|world: &mut World| session::play(world, Play::Alone(WorldChoice::Unsaved)));
    println!("{} at {}x{}", adapter.name, size.x, size.y);
}

/// The untouched ground, only to know how high it is.
fn hills(world: &WorldSettings) -> Hills {
    const ANY: Voxel = Voxel::from_number(1);
    Hills::new(world.seed, world.relief, [ANY; 4])
}

fn place_camera(mut camera: Single<&mut Transform, With<Camera3d>>, world: Res<WorldSettings>) {
    let ground = hills(&world).height(0, 0) as f32 * VOXEL_SIZE;
    **camera = Transform::from_xyz(0.0, ground + START_HEIGHT, 0.0)
        .looking_to(Vec3::new(1.0, -0.15, 1.0), Vec3::Y);
}

fn start_clock(mut benchmark: ResMut<Benchmark>) {
    benchmark.started = Instant::now();
    benchmark.last_frame = Instant::now();
}

fn run(
    mut commands: Commands,
    mut benchmark: ResMut<Benchmark>,
    streamer: Res<ChunkStreamer>,
    world: Res<WorldSettings>,
    registered: Res<Registered>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
    diagnostics: Res<DiagnosticsStore>,
    mut exit: MessageWriter<AppExit>,
    mut terrain: Local<Option<Hills>>,
    mut edits: MessageWriter<EditRequest>,
    mut edit_frame: Local<u32>,
) {
    let now = Instant::now();
    let frame = now - benchmark.last_frame;
    benchmark.last_frame = now;
    let elapsed = now - benchmark.started;

    match benchmark.phase {
        Phase::Load => {
            benchmark.frames.push(frame.as_secs_f64() * 1e3);
            if streamer.is_settled() {
                let (chunks, quads) = streamer.drawn();
                println!(
                    "load: {:.2} s; {chunks} meshes, {:.2} M quads",
                    elapsed.as_secs_f64(),
                    quads as f64 / 1e6
                );
            } else if elapsed > LOAD_LIMIT {
                println!("load: gave up with {} chunks to go", streamer.backlog());
                exit.write(AppExit::error());
                return;
            } else {
                return;
            }
        }
        Phase::Still if benchmark.warm_up > 0 => {
            benchmark.warm_up -= 1;
            benchmark.started = now;
            benchmark.frames.clear();
            return;
        }
        Phase::Still | Phase::Fly(_) => {
            benchmark.frames.push(frame.as_secs_f64() * 1e3);
            benchmark.backlog += streamer.backlog();
            if let Phase::Fly(speed) = benchmark.phase {
                // Follow the ground from a steady height, and look along the path.
                let step = Vec3::new(1.0, 0.0, 0.3).normalize() * speed * frame.as_secs_f32();
                camera.translation += step;
                let terrain = terrain.get_or_insert_with(|| hills(&world));
                let voxel = (camera.translation / VOXEL_SIZE).as_ivec3();
                let target = terrain.height(voxel.x, voxel.z) as f32 * VOXEL_SIZE + 40.0;
                let blend = (frame.as_secs_f32() * 2.0).min(1.0);
                camera.translation.y += (target - camera.translation.y) * blend;
            }
            if elapsed < PHASE {
                return;
            }
        }
        Phase::Edit(case) => {
            let terrain = terrain.get_or_insert_with(|| hills(&world));
            if edit_frame.is_multiple_of(EDIT_EVERY) {
                let n = *edit_frame / EDIT_EVERY;
                if n < EDITS {
                    let brick = registered.0.materials().number("base:brick").unwrap();
                    let op = if n.is_multiple_of(2) {
                        EditOp::Place(brick)
                    } else {
                        EditOp::Remove
                    };
                    let shape = edit_shape(case, terrain);
                    edits.write(EditRequest(EditCommand { shape, op }));
                }
            }
            *edit_frame += 1;
            if *edit_frame < EDITS * EDIT_EVERY + EDIT_EVERY {
                return;
            }
            *edit_frame = 0;
            let timings = streamer.edit_timings();
            let recent = timings.len().saturating_sub(EDITS as usize);
            report_edits(EDIT_CASES[case], &timings[recent..]);
        }
        Phase::Done => {
            // Leave time to save the last screenshot.
            if elapsed > Duration::from_secs(2) {
                exit.write(AppExit::Success);
            }
            return;
        }
    }

    // The phase is over.
    let name = match benchmark.phase {
        Phase::Fly(speed) => format!("fly {speed} m/s"),
        Phase::Edit(case) => format!("edit {}", EDIT_CASES[case]),
        phase => format!("{phase:?}").to_lowercase(),
    };
    let count = benchmark.frames.len();
    if count > 0 {
        benchmark.frames.sort_by(f64::total_cmp);
        let at = |share: f64| benchmark.frames[((count - 1) as f64 * share) as usize];
        println!(
            "{name}: {count} frames; median {:.2} ms, 99% {:.2} ms, worst {:.2} ms; {:.0} chunks behind",
            at(0.5),
            at(0.99),
            at(1.0),
            benchmark.backlog as f64 / count as f64,
        );
    }
    if benchmark.phase == Phase::Still {
        report_gpu(&diagnostics, benchmark.memory_before);
    }
    if let Some(folder) = &benchmark.screenshots {
        let path = folder.join(format!("{}.png", name.replace([' ', '/'], "-")));
        commands
            .spawn(Screenshot::image(benchmark.target.clone()))
            .observe(save_to_disk(path));
    }
    benchmark.phase = match benchmark.phase {
        Phase::Load => Phase::Still,
        Phase::Still => Phase::Edit(0),
        Phase::Edit(case) if case + 1 < EDIT_CASES.len() => Phase::Edit(case + 1),
        Phase::Edit(_) => Phase::Fly(50.0),
        Phase::Fly(50.0) => Phase::Fly(200.0),
        _ => Phase::Done,
    };
    // Restart the clock, so the time spent reporting isn't counted as a slow frame.
    benchmark.started = Instant::now();
    benchmark.last_frame = benchmark.started;
    benchmark.frames.clear();
    benchmark.backlog = 0;
}

fn report_gpu(diagnostics: &DiagnosticsStore, memory_before: Option<u32>) {
    let slabs = MeshAllocatorDiagnosticPlugin::slabs_size_diagnostic_path();
    if let Some(bytes) = diagnostics.get(slabs).and_then(|d| d.value()) {
        println!("  mesh buffers: {:.0} MiB", bytes / f64::from(1 << 20));
    }
    if let (Some(before), Some(now)) = (memory_before, gpu_memory()) {
        println!(
            "  GPU memory: {} MiB more than before the start",
            i64::from(now) - i64::from(before)
        );
    }
    let mut passes: Vec<(f64, &str)> = diagnostics
        .iter()
        .filter_map(|d| {
            let name = d.path().as_str().strip_suffix("/elapsed_gpu")?;
            Some((d.average()?, name))
        })
        .collect();
    passes.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!(
        "  GPU time in passes: {:.2} ms",
        passes.iter().map(|p| p.0).sum::<f64>()
    );
    for (ms, name) in passes.iter().take(8) {
        println!("    {ms:.3} ms {name}");
    }
}

/// Memory in use on the first Nvidia GPU by all programs, in MiB.
fn gpu_memory() -> Option<u32> {
    let output = Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    text.lines().next()?.trim().parse().ok()
}

/// What the edit phases change, each [`EDITS`] times, alternately placing and removing.
const EDIT_CASES: [&str; 3] = [
    "voxel inside a chunk",
    "voxel on a chunk face",
    "1 m block where 8 chunks meet",
];
/// Edits in each edit phase.
const EDITS: u32 = 40;
/// Frames from one edit to the next. An edit shows in the frame after it's made.
const EDIT_EVERY: u32 = 3;

/// Where an edit phase edits, just above the ground near the starting point.
fn edit_shape(case: usize, terrain: &Hills) -> EditShape {
    let size = nice_voxels_world::CHUNK_SIZE as i32;
    let above = |x, z| IVec3::new(x, terrain.height(x, z) + 1, z);
    match case {
        0 => EditShape::Voxel(above(size / 2, size / 2)),
        1 => EditShape::Voxel(above(size - 1, size / 2)),
        _ => {
            // Only odd multiples of 62 fall inside a 1 m cell; even ones are on the 1 m grid.
            let ground = terrain.height(size, size);
            let mut k = (ground as f32 / size as f32).round() as i32;
            if k % 2 == 0 {
                k += if ground > k * size { 1 } else { -1 };
            }
            let corner = IVec3::new(size, k * size, size);
            EditShape::Block(EditShape::block_of(corner))
        }
    }
}

/// Prints the median and slowest of each part of the edits' times.
fn report_edits(name: &str, timings: &[EditTiming]) {
    if timings.is_empty() {
        println!("edit {name}: no edits shown");
        return;
    }
    let stats = |f: fn(&EditTiming) -> Duration| {
        let mut values: Vec<f64> = timings.iter().map(|t| f(t).as_secs_f64() * 1e6).collect();
        values.sort_by(f64::total_cmp);
        (values[values.len() / 2], values[values.len() - 1])
    };
    let (apply, apply_max) = stats(|t| t.apply);
    let (remesh, remesh_max) = stats(|t| t.remesh);
    let (visible, visible_max) = stats(|t| t.visible);
    let mut chunks: Vec<usize> = timings.iter().map(|t| t.chunks).collect();
    chunks.sort_unstable();
    println!(
        "edit {name}: {} edits; median / worst: apply {apply:.0} / {apply_max:.0} µs, \
         remesh {remesh:.0} / {remesh_max:.0} µs ({} chunks), shown after {:.2} / {:.2} ms",
        timings.len(),
        chunks[chunks.len() / 2],
        visible / 1e3,
        visible_max / 1e3,
    );
}
