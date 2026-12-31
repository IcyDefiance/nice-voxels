//! Measures drawing the voxel world, without a window. Run with:
//!
//! ```sh
//! cargo run --release --no-default-features --features benchmark -- --benchmark [flags]
//! ```
//!
//! With `--help`, it lists the flags. Set `WGPU_ADAPTER_NAME` to part of a GPU's name to choose
//! between several.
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
use clap::Parser;
use nice_voxels_base::terrain::Hills;
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::{
    client::{EditRequest, WorldSettings},
    server::{EditLimits, ServerConfig},
};
use nice_voxels_world::{CHUNK_SIZE, EditCommand, EditOp, EditShape, VOXEL_SIZE_F32, Voxel};

use super::{
    VoxelViewSettings,
    streaming::{ChunkStreamer, EditTiming},
};
use crate::{
    AppSystems,
    player::CameraSystems,
    screens::Screen,
    session::{self, LocalServerConfig, Notice, Play, WorldChoice},
};

/// Frames to draw after loading before measuring, so one-off work like compiling shaders isn't
/// counted.
const WARM_UP_FRAMES: u32 = 200;
/// How far above the ground the camera starts, in metres.
const START_HEIGHT: f32 = 20.0;
/// How far above the ground the camera flies, in metres.
const FLY_HEIGHT: f32 = 40.0;
/// How long to stand still, and to fly at each speed.
const PHASE: Duration = Duration::from_secs(10);
/// Give up if the world hasn't loaded by then.
const LOAD_LIMIT: Duration = Duration::from_secs(300);
/// Edits in each edit phase.
const EDITS: u32 = 40;
/// Frames from one edit to the next. An edit shows in the frame after it's made.
const EDIT_EVERY: u32 = 3;

// The comments on the fields are also what `--help` shows.
/// Measures drawing the voxel world, without a window
#[derive(Parser)]
struct Flags {
    /// Measure instead of starting the game
    #[arg(long)]
    benchmark: bool,
    /// View radius in metres
    #[arg(long, value_name = "METRES", default_value_t = 512.0)]
    view: f32,
    /// Full-detail radius in metres
    #[arg(long, value_name = "METRES", default_value_t = 128.0)]
    detail: f32,
    /// Height range of the terrain in metres
    #[arg(long, value_name = "METRES", default_value_t = 30.0)]
    relief: f32,
    /// Shadow distance in metres, 0 for none
    #[arg(long, value_name = "METRES", default_value_t = 300.0)]
    shadows: f32,
    /// Resolution
    #[arg(long, value_name = "WIDTHxHEIGHT", default_value = "2560x1440", value_parser = parse_size)]
    size: UVec2,
    /// Save a picture from each phase in this folder
    #[arg(long, value_name = "FOLDER")]
    screenshots: Option<PathBuf>,
}

fn parse_size(text: &str) -> Result<UVec2, &'static str> {
    let size = text.split_once('x').and_then(|(width, height)| {
        let size = uvec2(width.parse().ok()?, height.parse().ok()?);
        (size.min_element() > 0).then_some(size)
    });
    size.ok_or("expected something like 1920x1080")
}

/// Whether the command line asks for a benchmark.
pub fn requested() -> bool {
    std::env::args().any(|a| a == "--benchmark")
}

/// Replaces the window and menus with a benchmark run.
pub fn plugin(app: &mut App) {
    let flags = Flags::parse();
    debug_assert!(flags.benchmark);

    app.insert_resource(VoxelViewSettings {
        view_radius: flags.view,
        detail_radius: flags.detail,
        shadow_distance: flags.shadows,
        ..default()
    })
    .insert_resource(LocalServerConfig(ServerConfig {
        relief: flags.relief,
        // It edits from far away.
        edit_limits: EditLimits::NONE,
        ..LocalServerConfig::default().0
    }))
    .insert_resource(Benchmark {
        size: flags.size,
        screenshots: flags.screenshots,
        target: Handle::default(),
        phase: Phase::Load,
        started: Instant::now(),
        last_frame: Instant::now(),
        skip: 0,
        edit_frame: 0,
        frames: Vec::new(),
        backlog: 0,
        memory_before: None,
    })
    .add_plugins((
        ScheduleRunnerPlugin::run_loop(Duration::ZERO),
        RenderDiagnosticsPlugin,
        MeshAllocatorDiagnosticPlugin,
    ))
    .add_systems(PostStartup, start)
    // The benchmark moves the camera itself. The player stands on the ground meanwhile.
    .configure_sets(RunFixedMainLoop, CameraSystems.run_if(|| false))
    .add_systems(OnEnter(Screen::Gameplay), (find_ground, start_clock))
    .add_systems(
        Update,
        (
            run.before(AppSystems::Simulate)
                .run_if(resource_exists::<ChunkStreamer>),
            give_up.run_if(resource_changed::<Notice>),
        ),
    );
}

/// What an edit phase changes, [`EDITS`] times, alternately placing and removing.
#[derive(Clone, Copy, PartialEq, Debug)]
enum EditCase {
    Inside,
    Face,
    Corner,
}

impl EditCase {
    fn name(self) -> &'static str {
        match self {
            Self::Inside => "voxel inside a chunk",
            Self::Face => "voxel on a chunk face",
            Self::Corner => "1 m block where 8 chunks meet",
        }
    }

    /// Where to edit, just above the ground near the starting point.
    fn shape(self, terrain: &Hills) -> EditShape {
        let size = CHUNK_SIZE as i32;
        let above = |x, z| ivec3(x, terrain.height(x, z) + 1, z);
        match self {
            Self::Inside => EditShape::Voxel(above(size / 2, size / 2)),
            Self::Face => EditShape::Voxel(above(size - 1, size / 2)),
            Self::Corner => {
                // Only odd multiples of 62 fall inside a 1 m cell; even ones are on the 1 m grid.
                let ground = terrain.height(size, size);
                let mut k = (ground as f32 / size as f32).round() as i32;
                if k % 2 == 0 {
                    k += if ground > k * size { 1 } else { -1 };
                }
                EditShape::block_at(ivec3(size, k * size, size))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Load,
    Still,
    Edit(EditCase),
    /// At this many metres per second.
    Fly(u32),
    Done,
}

impl Phase {
    fn name(self) -> String {
        match self {
            Self::Load => "load".into(),
            Self::Still => "still".into(),
            Self::Edit(case) => format!("edit {}", case.name()),
            Self::Fly(speed) => format!("fly {speed} m/s"),
            Self::Done => "done".into(),
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Load => Self::Still,
            Self::Still => Self::Edit(EditCase::Inside),
            Self::Edit(EditCase::Inside) => Self::Edit(EditCase::Face),
            Self::Edit(EditCase::Face) => Self::Edit(EditCase::Corner),
            Self::Edit(EditCase::Corner) => Self::Fly(50),
            Self::Fly(50) => Self::Fly(200),
            Self::Fly(_) | Self::Done => Self::Done,
        }
    }
}

#[derive(Resource)]
struct Benchmark {
    size: UVec2,
    screenshots: Option<PathBuf>,
    target: Handle<Image>,
    phase: Phase,
    started: Instant,
    last_frame: Instant,
    /// Frames to draw before measuring.
    skip: u32,
    /// Frames since this edit phase began.
    edit_frame: u32,
    /// Frame times in this phase, in milliseconds.
    frames: Vec<f64>,
    /// Missing chunks, added up over this phase's frames.
    backlog: usize,
    /// In MiB.
    memory_before: Option<u32>,
}

impl Benchmark {
    /// Restarts the clock, so that whatever happened before isn't counted.
    fn restart_clock(&mut self) {
        self.started = Instant::now();
        self.last_frame = self.started;
    }

    /// Prints this phase's frame times, if it has any.
    fn report_frames(&mut self) {
        let count = self.frames.len();
        if count == 0 {
            return;
        }
        self.frames.sort_by(f64::total_cmp);
        let at = |share: f64| self.frames[((count - 1) as f64 * share) as usize];
        println!(
            "{}: {count} frames; median {:.2} ms, 99% {:.2} ms, worst {:.2} ms; {:.0} chunks behind",
            self.phase.name(),
            at(0.5),
            at(0.99),
            at(1.0),
            self.backlog as f64 / count as f64,
        );
    }

    fn start_next_phase(&mut self) {
        if self.phase == Phase::Load {
            self.skip = WARM_UP_FRAMES;
        }
        self.phase = self.phase.next();
        self.edit_frame = 0;
        self.frames.clear();
        self.backlog = 0;
        self.restart_clock();
    }
}

/// The untouched ground, only to know how high it is.
#[derive(Resource)]
struct Ground(Hills);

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

    println!("{} at {}x{}", adapter.name, size.x, size.y);
    if adapter.name.contains("NVIDIA") {
        benchmark.memory_before = gpu_memory();
    }

    commands.queue(|world: &mut World| session::play(world, Play::Alone(WorldChoice::Unsaved)));
}

/// Stops if the world couldn't start, or the server failed.
fn give_up(notice: Res<Notice>, mut exit: MessageWriter<AppExit>) {
    if let Some(problem) = &notice.0 {
        eprintln!("{problem}");
        exit.write(AppExit::error());
    }
}

/// Puts the camera above the ground.
fn find_ground(
    mut commands: Commands,
    mut camera: Single<&mut Transform, With<Camera3d>>,
    world: Res<WorldSettings>,
) {
    const ANY: Voxel = Voxel::from_number(1);
    let ground = Hills::new(world.seed, world.relief, [ANY; 4]);
    let height = ground.height(0, 0) as f32 * VOXEL_SIZE_F32;
    **camera = Transform::from_xyz(0.0, height + START_HEIGHT, 0.0)
        .looking_to(vec3(1.0, -0.15, 1.0), Vec3::Y);
    commands.insert_resource(Ground(ground));
}

fn start_clock(mut benchmark: ResMut<Benchmark>) {
    benchmark.restart_clock();
}

fn run(
    mut commands: Commands,
    mut benchmark: ResMut<Benchmark>,
    streamer: Res<ChunkStreamer>,
    ground: Res<Ground>,
    registered: Res<Registered>,
    mut camera: Single<&mut Transform, With<Camera3d>>,
    screenshots: Query<(), With<Screenshot>>,
    diagnostics: Res<DiagnosticsStore>,
    mut edits: MessageWriter<EditRequest>,
    mut exit: MessageWriter<AppExit>,
) {
    // Saving a screenshot stalls a frame, so skip that one too.
    if !screenshots.is_empty() {
        benchmark.skip = benchmark.skip.max(1);
        return;
    }
    if benchmark.skip > 0 {
        benchmark.skip -= 1;
        benchmark.restart_clock();
        return;
    }

    let now = Instant::now();
    let frame = now - benchmark.last_frame;
    let elapsed = now - benchmark.started;
    benchmark.last_frame = now;

    match benchmark.phase {
        Phase::Load => {
            benchmark.frames.push(frame.as_secs_f64() * 1e3);
            if !streamer.is_settled() {
                if elapsed > LOAD_LIMIT {
                    println!("load: gave up with {} chunks to go", streamer.backlog());
                    exit.write(AppExit::error());
                }
                return;
            }

            let (chunks, quads) = streamer.drawn();
            println!(
                "load: {:.2} s; {chunks} meshes, {:.2} M quads",
                elapsed.as_secs_f64(),
                quads as f64 / 1e6
            );
        }
        Phase::Still | Phase::Fly(_) => {
            benchmark.frames.push(frame.as_secs_f64() * 1e3);
            benchmark.backlog += streamer.backlog();
            if let Phase::Fly(speed) = benchmark.phase {
                fly(&mut camera, &ground.0, speed as f32, frame.as_secs_f32());
            }
            if elapsed < PHASE {
                return;
            }
        }
        Phase::Edit(case) => {
            let edit = benchmark.edit_frame / EDIT_EVERY;
            if edit < EDITS && benchmark.edit_frame.is_multiple_of(EDIT_EVERY) {
                let op = if edit.is_multiple_of(2) {
                    let brick = registered
                        .0
                        .materials()
                        .number(nice_voxels_base::blocks::BRICK);
                    EditOp::Place(brick.expect("the game has the base blocks"))
                } else {
                    EditOp::Remove
                };
                let shape = case.shape(&ground.0);
                edits.write(EditRequest(EditCommand { shape, op }));
            }

            // Leave time for the last one to show.
            benchmark.edit_frame += 1;
            if benchmark.edit_frame < (EDITS + 1) * EDIT_EVERY {
                return;
            }

            let timings = streamer.edit_timings();
            let recent = timings.len().saturating_sub(EDITS as usize);
            report_edits(case.name(), &timings[recent..]);
        }
        Phase::Done => {
            exit.write(AppExit::Success);
            return;
        }
    }

    benchmark.report_frames();
    if benchmark.phase == Phase::Still {
        report_gpu(&diagnostics, benchmark.memory_before);
    }
    if let Some(folder) = &benchmark.screenshots {
        let name = benchmark.phase.name().replace([' ', '/'], "-");
        commands
            .spawn(Screenshot::image(benchmark.target.clone()))
            .observe(save_to_disk(folder.join(format!("{name}.png"))));
    }
    benchmark.start_next_phase();
}

/// Moves the camera for a frame, following the ground from a steady height.
fn fly(camera: &mut Transform, ground: &Hills, speed: f32, seconds: f32) {
    camera.translation += vec3(1.0, 0.0, 0.3).normalize() * speed * seconds;
    let voxel = (camera.translation / VOXEL_SIZE_F32).as_ivec3();
    let target = ground.height(voxel.x, voxel.z) as f32 * VOXEL_SIZE_F32 + FLY_HEIGHT;
    let blend = (seconds * 2.0).min(1.0);
    camera.translation.y += (target - camera.translation.y) * blend;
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

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn flags_are_read() {
        Flags::command().debug_assert();
        let read = |flags: &str| Flags::try_parse_from(flags.split(' '));

        let flags = read("game --benchmark").unwrap();
        let normal = VoxelViewSettings::default();
        assert_eq!(flags.size, uvec2(2560, 1440));
        assert_eq!(flags.detail, normal.detail_radius);
        assert_eq!(flags.shadows, normal.shadow_distance);
        let flags = read("game --benchmark --size 640x360 --view 100").unwrap();
        assert_eq!((flags.size, flags.view), (uvec2(640, 360), 100.0));
        for wrong in ["--size 640", "--size 0x360", "--viw 100", "--view abc"] {
            assert!(read(&format!("game --benchmark {wrong}")).is_err());
        }
    }
}
