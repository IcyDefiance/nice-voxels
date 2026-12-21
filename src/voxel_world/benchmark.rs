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
//! It loads the world, holds still, then flies straight at 50 m/s and 200 m/s.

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
use nice_voxels_world::Terrain;

use super::{
    VoxelViewSettings, WorldSettings,
    streaming::{ChunkStreamer, VOXEL_SIZE},
};
use crate::{AppSystems, screens::Screen};

/// Frames to draw before measuring, so one-off work like compiling shaders isn't counted.
const WARM_UP_FRAMES: u32 = 200;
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
    let mut world = WorldSettings {
        relief: 30.0,
        ..default()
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
        .insert_resource(world)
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
        .add_systems(OnEnter(Screen::Gameplay), start_clock)
        .add_systems(
            Update,
            run.before(AppSystems::Update)
                .run_if(resource_exists::<ChunkStreamer>),
        );
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Load,
    Still,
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
    mut screen: ResMut<NextState<Screen>>,
    adapter: Res<RenderAdapterInfo>,
) {
    let size = benchmark.size;
    let format = TextureFormat::Rgba8UnormSrgb;
    benchmark.target = images.add(Image::new_target_texture(size.x, size.y, format, None));
    commands
        .entity(*camera)
        .insert(RenderTarget::Image(benchmark.target.clone().into()));
    screen.set(Screen::Gameplay);
    println!("{} at {}x{}", adapter.name, size.x, size.y);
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
    mut camera: Single<&mut Transform, With<Camera3d>>,
    diagnostics: Res<DiagnosticsStore>,
    mut exit: MessageWriter<AppExit>,
    mut terrain: Local<Option<Terrain>>,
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
                let terrain = terrain.get_or_insert_with(|| Terrain::new(world.seed, world.relief));
                let voxel = (camera.translation / VOXEL_SIZE).as_ivec3();
                let target = terrain.height(voxel.x, voxel.z) as f32 * VOXEL_SIZE + 40.0;
                let blend = (frame.as_secs_f32() * 2.0).min(1.0);
                camera.translation.y += (target - camera.translation.y) * blend;
            }
            if elapsed < PHASE {
                return;
            }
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
        phase => format!("{phase:?}").to_lowercase(),
    };
    let count = benchmark.frames.len();
    benchmark.frames.sort_by(f64::total_cmp);
    let at = |share: f64| benchmark.frames[((count - 1) as f64 * share) as usize];
    println!(
        "{name}: {count} frames; median {:.2} ms, 99% {:.2} ms, worst {:.2} ms; {:.0} chunks behind",
        at(0.5),
        at(0.99),
        at(1.0),
        benchmark.backlog as f64 / count as f64,
    );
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
        Phase::Still => Phase::Fly(50.0),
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
