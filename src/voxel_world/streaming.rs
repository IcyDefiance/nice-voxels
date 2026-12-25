//! Loads chunks around the camera on background threads, unloads those left behind, and rebuilds
//! those an edit changed.
//!
//! [`LodTree`] decides what to load and when it can be drawn. This module does the work:
//!
//! 1. When the camera has moved, ask the tree which chunks are missing.
//! 2. Generate and mesh them on Bevy's async compute threads.
//! 3. Spawn each finished mesh hidden, a limited number of bytes per frame.
//! 4. Once uploaded, show it in the same frame as the chunks it replaces are removed.
//!
//! After an edit, every loaded chunk whose mesh may have changed is rebuilt at once, spawned
//! hidden, and swapped in the next frame, all together.

use std::{cell::RefCell, sync::Arc, time::Duration};

use bevy::{
    math::DVec3,
    platform::{collections::HashMap, time::Instant},
    prelude::*,
    tasks::{AsyncComputeTaskPool, ComputeTaskPool, Task, futures::check_ready},
};
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::client::{SimWorld, WorldChanged};
use nice_voxels_world::{
    Change, ChunkMesher, ChunkSource, LodSettings, LodTree, Node, affected_meshes, border_masks,
};

use super::{
    VoxelViewSettings,
    chunk_mesh::{self, ChunkMesh, MaterialColors},
};
use crate::{AppSystems, screens::Screen};

/// The width of a full-detail voxel, in metres.
pub const VOXEL_SIZE: f32 = 0.25;
/// How far the camera moves before the wanted chunks are worked out again, in voxels.
const UPDATE_DISTANCE: f64 = 8.0;
/// Jobs queued for each worker thread. Many chunks turn out to be all air or stone and finish at
/// once, so it takes a lot to keep the threads busy until the next frame.
const JOBS_PER_THREAD: usize = 32;
/// How many edit measurements to keep.
const TIMINGS_KEPT: usize = 256;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Gameplay), start);
    app.add_systems(OnExit(Screen::Gameplay), stop);
    app.add_systems(
        Update,
        (
            remesh_edits,
            follow_camera,
            collect_meshes,
            swap_chunks,
            start_jobs,
        )
            .chain()
            .in_set(AppSystems::Update)
            .run_if(resource_exists::<ChunkStreamer>),
    );
}

/// The state of loading. Exists only during gameplay.
#[derive(Resource)]
pub struct ChunkStreamer {
    source: Arc<dyn ChunkSource>,
    colors: Arc<MaterialColors>,
    tree: LodTree,
    material: Handle<StandardMaterial>,
    /// Where the camera was when the wanted chunks were last worked out.
    camera: Option<DVec3>,
    /// Chunks to load, most urgent last.
    queue: Vec<Node>,
    jobs: HashMap<Node, Task<Option<ChunkMesh>>>,
    /// Meshes spawned this frame, which the GPU will have by the next one.
    uploading: Vec<Node>,
    loaded: HashMap<Node, Loaded>,
    /// Meshes rebuilt after edits last frame, which the GPU now has, to show all at once.
    replacing: Vec<Replacement>,
    /// Measurements of the edits in `replacing`, finished when they show.
    pending_timings: Vec<(Instant, EditTiming)>,
    /// Measurements of recent edits, oldest first.
    timings: Vec<EditTiming>,
}

/// A loaded chunk. One with no faces has no entity.
struct Loaded {
    entity: Option<Entity>,
    #[cfg_attr(not(feature = "benchmark"), expect(dead_code))]
    quads: usize,
}

/// A chunk mesh rebuilt after an edit, spawned hidden.
struct Replacement {
    node: Node,
    loaded: Loaded,
}

/// How long an edit took to show.
#[derive(Clone, Copy, Debug, Default)]
pub struct EditTiming {
    /// Applying the command to the world.
    pub apply: Duration,
    /// Working out which meshes changed and rebuilding them, on several threads.
    pub remesh: Duration,
    /// Meshes rebuilt.
    pub chunks: usize,
    /// From applying the command to the frame that shows the result.
    pub visible: Duration,
}

#[cfg(feature = "benchmark")]
impl ChunkStreamer {
    /// Whether everything in view is loaded and drawn at the level it should be.
    pub fn is_settled(&self) -> bool {
        self.camera.is_some() && self.jobs.is_empty() && self.tree.is_settled()
    }

    /// The number of drawn chunks that have a mesh, and their quads.
    pub fn drawn(&self) -> (usize, usize) {
        let loaded = self.tree.shown().iter().map(|n| &self.loaded[n]);
        loaded
            .filter(|l| l.entity.is_some())
            .fold((0, 0), |(n, quads), l| (n + 1, quads + l.quads))
    }

    /// Chunks still to be loaded.
    pub fn backlog(&self) -> usize {
        self.queue.len() + self.jobs.len()
    }

    /// Measurements of recent edits, oldest first.
    pub fn edit_timings(&self) -> &[EditTiming] {
        &self.timings
    }
}

fn start(
    mut commands: Commands,
    world: Res<SimWorld>,
    registered: Res<Registered>,
    view: Res<VoxelViewSettings>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let source: Arc<dyn ChunkSource> = world.0.clone();
    let voxels = |metres: f32| f64::from(metres / VOXEL_SIZE);
    let settings = LodSettings {
        detail_radius: voxels(view.detail_radius),
        view_radius: voxels(view.view_radius),
    };
    let mut tree = LodTree::new(settings, source.surface_range());
    // Edits made before joining may reach above or below the terrain.
    for (node, _) in world.0.edited_full_detail() {
        tree.add_content(node.pos);
    }
    commands.insert_resource(ChunkStreamer {
        tree,
        source,
        colors: Arc::new(MaterialColors::new(registered.0.materials())),
        // Mesh colours multiply the material's white.
        material: materials.add(StandardMaterial {
            perceptual_roughness: 1.0,
            reflectance: 0.1,
            ..default()
        }),
        camera: None,
        queue: Vec::new(),
        jobs: HashMap::default(),
        uploading: Vec::new(),
        loaded: HashMap::default(),
        replacing: Vec::new(),
        pending_timings: Vec::new(),
        timings: Vec::new(),
    });
}

/// Chunk entities despawn by themselves. Dropping the jobs cancels them.
fn stop(mut commands: Commands) {
    commands.remove_resource::<ChunkStreamer>();
}

/// Shows last frame's rebuilt meshes, then rebuilds the meshes this frame's edits changed.
///
/// Rebuilding happens at once, spread over the compute threads, so an edit shows in the next
/// frame. All replacements swap in together, so no frame shows a chunk that has changed next to a
/// neighbour that hasn't yet, which could leave a gap.
fn remesh_edits(
    mut commands: Commands,
    mut streamer: ResMut<ChunkStreamer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut changes: MessageReader<WorldChanged>,
) {
    let streamer = &mut *streamer;
    for replacement in streamer.replacing.drain(..) {
        let new = replacement.loaded.entity;
        match streamer.loaded.get_mut(&replacement.node) {
            Some(loaded) => {
                if let Some(old) = loaded.entity {
                    commands.entity(old).despawn();
                }
                if let Some(new) = new
                    && streamer.tree.shown().contains(&replacement.node)
                {
                    commands.entity(new).insert(Visibility::Visible);
                }
                *loaded = replacement.loaded;
            }
            // Unloaded since; the replacement isn't needed.
            None => {
                if let Some(new) = new {
                    commands.entity(new).despawn();
                }
            }
        }
    }
    let now = Instant::now();
    for (applied_at, mut timing) in streamer.pending_timings.drain(..) {
        timing.visible = now - applied_at;
        debug!("Edit shown: {timing:?}");
        if streamer.timings.len() == TIMINGS_KEPT {
            streamer.timings.remove(0);
        }
        streamer.timings.push(timing);
    }

    let mut changed = Vec::new();
    let mut timing = EditTiming::default();
    let mut applied_at = None;
    for change in changes.read() {
        changed.extend_from_slice(&change.result.changed);
        timing.apply += change.apply_time;
        applied_at.get_or_insert(change.applied_at);
        for c in &change.result.changed {
            // Edits may reach above or below the terrain, where nothing was loaded.
            if c.node.level == 0 && streamer.tree.add_content(c.node.pos) {
                streamer.camera = None;
            }
        }
    }
    let Some(applied_at) = applied_at else {
        return;
    };
    let started = Instant::now();
    let mut targets = Vec::new();
    for node in affected_meshes(&changed) {
        // A job that started before the edit may have read the old voxels.
        if streamer.jobs.remove(&node).is_some() && !streamer.queue.contains(&node) {
            streamer.queue.push(node);
        }
        if streamer.loaded.contains_key(&node) {
            targets.push(node);
        }
    }
    let (source, colors) = (&*streamer.source, &*streamer.colors);
    let top_level = streamer.tree.top_level();
    let rebuilt = ComputeTaskPool::get().scope(|scope| {
        for &node in &targets {
            scope.spawn(async move { (node, load(source, colors, node, top_level)) });
        }
    });
    for (node, mesh) in rebuilt {
        let loaded = spawn_hidden(&mut commands, &mut meshes, &streamer.material, node, mesh);
        streamer.replacing.push(Replacement { node, loaded });
    }
    timing.remesh = started.elapsed();
    timing.chunks = targets.len();
    streamer.pending_timings.push((applied_at, timing));
}

fn follow_camera(mut streamer: ResMut<ChunkStreamer>, camera: Single<&Transform, With<Camera3d>>) {
    let streamer = &mut *streamer;
    let position = camera.translation.as_dvec3() / f64::from(VOXEL_SIZE);
    if streamer
        .camera
        .is_some_and(|last| last.distance(position) < UPDATE_DISTANCE)
    {
        return;
    }
    streamer.camera = Some(position);
    streamer.tree.set_camera(position);
    let tree = &streamer.tree;
    streamer.jobs.retain(|&node, _| tree.is_useful(node));
    streamer.queue = tree.missing();
    let (jobs, uploading) = (&streamer.jobs, &streamer.uploading);
    streamer
        .queue
        .retain(|node| !jobs.contains_key(node) && !uploading.contains(node));
    streamer.queue.reverse();
}

/// Spawns finished meshes, hidden until [`swap_chunks`] shows them.
fn collect_meshes(
    mut commands: Commands,
    mut streamer: ResMut<ChunkStreamer>,
    mut meshes: ResMut<Assets<Mesh>>,
    settings: Res<VoxelViewSettings>,
) {
    let streamer = &mut *streamer;
    // Last frame's meshes are on the GPU now.
    for node in streamer.uploading.drain(..) {
        streamer.tree.set_ready(node);
    }

    let mut bytes = 0;
    let material = &streamer.material;
    streamer.jobs.retain(|&node, job| {
        if bytes >= settings.upload_bytes_per_frame {
            return true;
        }
        let Some(result) = check_ready(job) else {
            return true;
        };
        match &result {
            Some(chunk) => {
                bytes += chunk.bytes;
                streamer.uploading.push(node);
            }
            None => streamer.tree.set_ready(node),
        }
        let loaded = spawn_hidden(&mut commands, &mut meshes, material, node, result);
        streamer.loaded.insert(node, loaded);
        false
    });
}

/// Spawns a chunk's mesh, if it has one, hidden.
fn spawn_hidden(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    material: &Handle<StandardMaterial>,
    node: Node,
    mesh: Option<ChunkMesh>,
) -> Loaded {
    let Some(chunk) = mesh else {
        return Loaded {
            entity: None,
            quads: 0,
        };
    };
    let entity = commands.spawn((
        Mesh3d(meshes.add(chunk.mesh)),
        MeshMaterial3d(material.clone()),
        chunk.aabb,
        transform(node),
        Visibility::Hidden,
        DespawnOnExit(Screen::Gameplay),
    ));
    Loaded {
        entity: Some(entity.id()),
        quads: chunk.quads,
    }
}

fn swap_chunks(mut commands: Commands, mut streamer: ResMut<ChunkStreamer>) {
    for change in streamer.tree.advance() {
        match change {
            Change::Show(node) => {
                if let Some(entity) = streamer.loaded[&node].entity {
                    commands.entity(entity).insert(Visibility::Visible);
                }
            }
            Change::Remove(node) => {
                let loaded = streamer.loaded.remove(&node);
                if let Some(entity) = loaded.and_then(|l| l.entity) {
                    commands.entity(entity).despawn();
                }
            }
        }
    }
}

fn start_jobs(mut streamer: ResMut<ChunkStreamer>) {
    let streamer = &mut *streamer;
    let pool = AsyncComputeTaskPool::get();
    let max_jobs = pool.thread_num() * JOBS_PER_THREAD;
    while streamer.jobs.len() < max_jobs
        && let Some(node) = streamer.queue.pop()
    {
        // The drawn chunks may have changed since the queue was made.
        if !streamer.tree.is_useful(node) {
            continue;
        }
        let (source, colors) = (streamer.source.clone(), streamer.colors.clone());
        let top_level = streamer.tree.top_level();
        let job = pool.spawn(async move { load(&*source, &colors, node, top_level) });
        streamer.jobs.insert(node, job);
    }
}

/// Generates and meshes a chunk. Runs on a background thread.
fn load(
    source: &dyn ChunkSource,
    colors: &MaterialColors,
    node: Node,
    top_level: u32,
) -> Option<ChunkMesh> {
    thread_local! {
        static MESHER: RefCell<ChunkMesher> = RefCell::new(ChunkMesher::new());
    }
    let chunk = source.chunk(node.level, node.pos);
    if chunk == nice_voxels_world::Chunk::AIR {
        return None;
    }
    let borders = border_masks(source, node.level, node.pos, top_level);
    MESHER.with_borrow_mut(|mesher| {
        mesher.mesh_with_borders(&chunk, &borders);
        chunk_mesh::build(mesher.quads(), colors)
    })
}

/// Where to draw a chunk. The only place chunk positions become floats, so that the origin can be
/// moved here if the world outgrows `f32`.
fn transform(node: Node) -> Transform {
    Transform {
        translation: node.origin().as_vec3() * VOXEL_SIZE,
        scale: Vec3::splat(VOXEL_SIZE * (1 << node.level) as f32),
        ..default()
    }
}
