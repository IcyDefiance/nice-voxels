//! Loads chunks around the camera on background threads, and unloads those left behind.
//!
//! [`LodTree`] decides what to load and when it can be drawn. This module does the work:
//!
//! 1. When the camera has moved, ask the tree which chunks are missing.
//! 2. Generate and mesh them on Bevy's async compute threads.
//! 3. Spawn each finished mesh hidden, a limited number of bytes per frame.
//! 4. Once uploaded, show it in the same frame as the chunks it replaces are removed.

use std::{cell::RefCell, sync::Arc};

use bevy::{
    math::DVec3,
    platform::collections::HashMap,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use nice_voxels_world::{
    Change, ChunkMesher, ChunkSource, LodSettings, LodTree, Node, Terrain, border_masks,
};

use super::{
    VoxelViewSettings, WorldSettings,
    chunk_mesh::{self, ChunkMesh},
};
use crate::{AppSystems, screens::Screen};

/// The width of a full-detail voxel, in metres.
pub const VOXEL_SIZE: f32 = 0.25;
/// How far the camera moves before the wanted chunks are worked out again, in voxels.
const UPDATE_DISTANCE: f64 = 8.0;
/// Jobs queued for each worker thread. Many chunks turn out to be all air or stone and finish at
/// once, so it takes a lot to keep the threads busy until the next frame.
const JOBS_PER_THREAD: usize = 32;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Gameplay), start);
    app.add_systems(OnExit(Screen::Gameplay), stop);
    app.add_systems(
        Update,
        (follow_camera, collect_meshes, swap_chunks, start_jobs)
            .chain()
            .in_set(AppSystems::Update)
            .run_if(resource_exists::<ChunkStreamer>),
    );
}

/// The state of loading. Exists only during gameplay.
#[derive(Resource)]
pub struct ChunkStreamer {
    source: Arc<dyn ChunkSource>,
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
}

/// A loaded chunk. One with no faces has no entity.
struct Loaded {
    entity: Option<Entity>,
    #[cfg_attr(not(feature = "benchmark"), expect(dead_code))]
    quads: usize,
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
}

fn start(
    mut commands: Commands,
    world: Res<WorldSettings>,
    view: Res<VoxelViewSettings>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let source = Arc::new(Terrain::new(world.seed, world.relief));
    let voxels = |metres: f32| f64::from(metres / VOXEL_SIZE);
    let settings = LodSettings {
        detail_radius: voxels(view.detail_radius),
        view_radius: voxels(view.view_radius),
    };
    commands.insert_resource(ChunkStreamer {
        tree: LodTree::new(settings, source.surface_range()),
        source,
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
    });
}

/// Chunk entities despawn by themselves. Dropping the jobs cancels them.
fn stop(mut commands: Commands) {
    commands.remove_resource::<ChunkStreamer>();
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
    streamer.jobs.retain(|&node, job| {
        if bytes >= settings.upload_bytes_per_frame {
            return true;
        }
        let Some(result) = check_ready(job) else {
            return true;
        };
        let loaded = match result {
            Some(chunk) => {
                bytes += chunk.bytes;
                streamer.uploading.push(node);
                let entity = commands.spawn((
                    Mesh3d(meshes.add(chunk.mesh)),
                    MeshMaterial3d(streamer.material.clone()),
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
            None => {
                streamer.tree.set_ready(node);
                Loaded {
                    entity: None,
                    quads: 0,
                }
            }
        };
        streamer.loaded.insert(node, loaded);
        false
    });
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
        let source = streamer.source.clone();
        let top_level = streamer.tree.top_level();
        let job = pool.spawn(async move { load(&*source, node, top_level) });
        streamer.jobs.insert(node, job);
    }
}

/// Generates and meshes a chunk. Runs on a background thread.
fn load(source: &dyn ChunkSource, node: Node, top_level: u32) -> Option<ChunkMesh> {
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
        chunk_mesh::build(mesher.quads())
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
