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
//! hidden, and swapped in the next frame, all together. Chunks still being loaded start again.

use std::{cell::RefCell, sync::Arc, time::Duration};

use bevy::{
    math::DVec3,
    platform::{collections::HashMap, time::Instant},
    prelude::*,
    tasks::{AsyncComputeTaskPool, ComputeTaskPool, Task, block_on},
};
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::client::{SimWorld, WorldChanged};
use nice_voxels_world::{
    AIR, Change, ChunkMesher, ChunkSource, LodSettings, LodTree, Node, VOXEL_SIZE, VOXEL_SIZE_F32,
    affected_meshes, border_masks,
};

use super::{
    VoxelViewSettings,
    chunk_mesh::{self, ChunkMesh, MaterialColors},
};
use crate::{AppSystems, screens::Screen};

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
            show_rebuilt,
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
    /// Meshes rebuilt after this frame's edits, to show in the next one.
    rebuilt: Option<Rebuilt>,
    /// Measurements of recent edits, oldest first.
    timings: Vec<EditTiming>,
}

/// A loaded chunk. One with no faces has no entity.
struct Loaded {
    entity: Option<Entity>,
    #[cfg_attr(not(feature = "benchmark"), expect(dead_code))]
    quads: usize,
}

/// The meshes that one frame's edits changed, spawned hidden to show all at once.
struct Rebuilt {
    chunks: Vec<(Node, Loaded)>,
    /// When the first of the edits was applied.
    applied_at: Instant,
    /// Complete except for `visible`.
    timing: EditTiming,
}

/// How long an edit took to show.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(feature = "benchmark"),
    expect(dead_code, reason = "otherwise only logged")
)]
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

impl ChunkStreamer {
    #[cfg(any(test, feature = "benchmark"))]
    /// Whether everything in view is loaded and drawn at the level it should be.
    pub fn is_settled(&self) -> bool {
        self.camera.is_some() && self.jobs.is_empty() && self.tree.is_settled()
    }
}

#[cfg(feature = "benchmark")]
impl ChunkStreamer {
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
    let voxels = |metres: f32| f64::from(metres) / VOXEL_SIZE;
    let settings = LodSettings {
        detail_radius: voxels(view.detail_radius),
        view_radius: voxels(view.view_radius),
    };
    let mut tree = LodTree::new(settings, source.surface_range());
    // Edits made before joining may reach above or below the terrain.
    for (pos, _) in world.0.edited_full_detail() {
        tree.add_content(pos);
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
        rebuilt: None,
        timings: Vec::new(),
    });
}

/// Chunk entities despawn by themselves. Dropping the jobs cancels them.
fn stop(mut commands: Commands) {
    commands.remove_resource::<ChunkStreamer>();
}

/// Replaces the meshes that last frame's edits changed by the rebuilt ones, which the GPU now has.
fn show_rebuilt(mut commands: Commands, mut streamer: ResMut<ChunkStreamer>) {
    let streamer = &mut *streamer;
    let Some(rebuilt) = streamer.rebuilt.take() else {
        return;
    };

    for (node, new) in rebuilt.chunks {
        let shown = streamer.tree.shown().contains(&node);
        // If it was unloaded since, the new mesh isn't needed either.
        let unneeded = match streamer.loaded.get_mut(&node) {
            Some(loaded) => {
                if let Some(entity) = new.entity
                    && shown
                {
                    commands.entity(entity).insert(Visibility::Visible);
                }
                std::mem::replace(loaded, new)
            }
            None => new,
        };
        if let Some(entity) = unneeded.entity {
            commands.entity(entity).despawn();
        }
    }

    let timing = EditTiming {
        visible: rebuilt.applied_at.elapsed(),
        ..rebuilt.timing
    };
    debug!("Edit shown: {timing:?}");
    if streamer.timings.len() == TIMINGS_KEPT {
        streamer.timings.remove(0);
    }
    streamer.timings.push(timing);
}

/// Rebuilds the meshes that this frame's edits changed.
///
/// That happens at once, spread over the compute threads, so an edit shows in the next frame. All
/// of them are swapped in together, so no frame shows a chunk that has changed next to a neighbour
/// that hasn't yet, which could leave a gap.
fn remesh_edits(
    mut commands: Commands,
    mut streamer: ResMut<ChunkStreamer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut changes: MessageReader<WorldChanged>,
) {
    let streamer = &mut *streamer;
    let mut changed = Vec::new();
    let mut apply = Duration::ZERO;
    let mut applied_at = None;
    for change in changes.read() {
        changed.extend_from_slice(&change.result.changed);
        apply += change.apply_time;
        applied_at.get_or_insert(change.applied_at);
    }
    let Some(applied_at) = applied_at else {
        return;
    };

    let started = Instant::now();
    for chunk in &changed {
        // Edits may reach above or below the terrain, where nothing was loaded.
        if chunk.node.level == 0 && streamer.tree.add_content(chunk.node.pos) {
            streamer.camera = None;
        }
    }

    let mut targets = Vec::new();
    for node in affected_meshes(&changed) {
        // The job may have read the voxels before the edit, so it has to start again.
        if streamer.jobs.remove(&node).is_some() {
            streamer.queue.push(node);
        }
        if streamer.loaded.contains_key(&node) {
            targets.push(node);
        }
    }

    let (source, colors) = (&*streamer.source, &*streamer.colors);
    let top_level = streamer.tree.top_level();
    let built = ComputeTaskPool::get().scope(|scope| {
        for &node in &targets {
            scope.spawn(async move { (node, load(source, colors, node, top_level)) });
        }
    });

    let mut chunks = Vec::with_capacity(built.len());
    for (node, mesh) in built {
        let loaded = spawn_hidden(&mut commands, &mut meshes, &streamer.material, node, mesh);
        chunks.push((node, loaded));
    }
    streamer.rebuilt = Some(Rebuilt {
        applied_at,
        timing: EditTiming {
            apply,
            remesh: started.elapsed(),
            chunks: chunks.len(),
            visible: Duration::ZERO,
        },
        chunks,
    });
}

/// Works out again which chunks to load, if the camera has moved far enough.
fn follow_camera(mut streamer: ResMut<ChunkStreamer>, camera: Single<&Transform, With<Camera3d>>) {
    let streamer = &mut *streamer;
    let position = camera.translation.as_dvec3() / VOXEL_SIZE;
    if let Some(last) = streamer.camera
        && last.distance(position) < UPDATE_DISTANCE
    {
        return;
    }

    streamer.camera = Some(position);
    streamer.tree.set_camera(position);

    let tree = &streamer.tree;
    streamer.jobs.retain(|&node, _| tree.is_useful(node));

    let (jobs, loaded) = (&streamer.jobs, &streamer.loaded);
    streamer.queue = tree.missing();
    streamer
        .queue
        .retain(|node| !jobs.contains_key(node) && !loaded.contains_key(node));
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
    for (node, job) in streamer.jobs.extract_if(|_, job| job.is_finished()) {
        let mesh = block_on(job);
        match &mesh {
            Some(mesh) => {
                bytes += mesh.bytes;
                streamer.uploading.push(node);
            }
            // Nothing to upload.
            None => streamer.tree.set_ready(node),
        }

        let loaded = spawn_hidden(&mut commands, &mut meshes, &streamer.material, node, mesh);
        streamer.loaded.insert(node, loaded);

        // The others stay for the next frame.
        if bytes >= settings.upload_bytes_per_frame {
            break;
        }
    }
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

/// Shows chunks that are ready, and removes those they replace or that left the view.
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

/// Starts loading the most urgent chunks, as many as keep the threads busy.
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
    if chunk.is_all(AIR) {
        return None;
    }
    let borders = border_masks(source, node.level, node.pos, top_level);
    MESHER.with_borrow_mut(|mesher| {
        mesher.mesh(&chunk, &borders);
        chunk_mesh::build(mesher.quads(), colors)
    })
}

/// Where to draw a chunk. The only place chunk positions become floats, so that the origin can be
/// moved here if the world outgrows `f32`.
fn transform(node: Node) -> Transform {
    Transform {
        translation: node.origin().as_vec3() * VOXEL_SIZE_F32,
        scale: Vec3::splat(VOXEL_SIZE_F32 * (1 << node.level) as f32),
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use bevy::{platform::collections::HashSet, state::app::StatesPlugin};
    use nice_voxels_world::{EditCommand, EditOp, EditShape, EditedWorld, Voxel, VoxelPos};

    use super::*;
    use crate::session::test_terrain;

    const STONE: Voxel = Voxel::from_number(2);

    fn terrain() -> Box<dyn ChunkSource> {
        test_terrain(1, 30.0)
    }

    fn ground(x: i32, z: i32) -> i32 {
        nice_voxels_world::ground(&*terrain(), x, z)
    }

    /// Gameplay in a small world, with the camera on the ground and nothing loaded yet.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin, nice_voxels_mods::plugin))
            .insert_state(Screen::Gameplay)
            .insert_resource(SimWorld(Arc::new(EditedWorld::new(terrain()))))
            .insert_resource(VoxelViewSettings {
                detail_radius: 64.0,
                view_radius: 200.0,
                ..default()
            })
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .add_message::<WorldChanged>()
            .add_plugins(plugin);
        app.finish();
        app.cleanup();
        let ground = ground(0, 0) as f32 * VOXEL_SIZE_F32;
        app.world_mut()
            .spawn((Camera3d::default(), Transform::from_xyz(0.0, ground, 0.0)));
        app
    }

    fn streamer(app: &App) -> &ChunkStreamer {
        app.world().resource::<ChunkStreamer>()
    }

    fn settle(app: &mut App) {
        let started = Instant::now();
        app.update();
        while !streamer(app).is_settled() {
            app.update();
            assert!(started.elapsed().as_secs() < 20, "gave up waiting");
        }
    }

    fn edit(app: &mut App, at: VoxelPos, op: EditOp) {
        let shape = EditShape::Voxel(at);
        let result = app
            .world()
            .resource::<SimWorld>()
            .0
            .apply(&EditCommand { shape, op });
        assert!(!result.is_empty());
        app.world_mut().write_message(WorldChanged {
            result,
            applied_at: Instant::now(),
            apply_time: Duration::ZERO,
        });
    }

    /// Checks that the visible meshes are those of the drawn chunks, made from the voxels as they
    /// are now. Returns how many there are.
    fn check_visible(app: &mut App) -> usize {
        let mut visible = HashMap::new();
        let mut entities = app.world_mut().query::<(Entity, &Mesh3d, &Visibility)>();
        for (entity, mesh, visibility) in entities.iter(app.world()) {
            if *visibility == Visibility::Visible {
                visible.insert(entity, mesh.0.clone());
            }
        }
        let count = visible.len();

        let meshes = app.world().resource::<Assets<Mesh>>();
        let streamer = streamer(app);
        for &node in streamer.tree.shown() {
            let top_level = streamer.tree.top_level();
            let expected = load(&*streamer.source, &streamer.colors, node, top_level);
            let mesh = streamer.loaded[&node]
                .entity
                .map(|entity| visible.remove(&entity).expect("it should be visible"));
            assert_eq!(mesh.is_some(), expected.is_some(), "{node:?}");
            if let (Some(mesh), Some(expected)) = (mesh, expected) {
                assert!(*meshes.get(&mesh).unwrap() == expected.mesh, "{node:?}");
            }
        }
        assert!(visible.is_empty(), "nothing else should be visible");

        count
    }

    fn move_camera(app: &mut App, by: Vec3) {
        let mut camera = app
            .world_mut()
            .query_filtered::<&mut Transform, With<Camera3d>>();
        camera.single_mut(app.world_mut()).unwrap().translation += by;
    }

    fn chunk_entities(app: &mut App) -> usize {
        app.world_mut().query::<&Mesh3d>().iter(app.world()).count()
    }

    #[test]
    fn everything_in_view_is_drawn_until_gameplay_ends() {
        let mut app = app();
        settle(&mut app);
        let visible = check_visible(&mut app);
        assert!(visible > 10);
        assert_eq!(chunk_entities(&mut app), visible);

        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Title);
        app.update();
        assert_eq!(chunk_entities(&mut app), 0);
        assert!(!app.world().contains_resource::<ChunkStreamer>());
    }

    /// What's drawn is right on the way too, and nothing is left behind.
    #[test]
    fn chunks_follow_the_camera() {
        let mut app = app();
        settle(&mut app);
        let before: Vec<Node> = streamer(&app).tree.shown().iter().copied().collect();
        // 600 m, three times as far as the view.
        for step in 0..60 {
            move_camera(&mut app, vec3(10.0, 0.0, 0.0));
            app.update();
            // Slow, so not every time.
            if step % 15 == 0 {
                check_visible(&mut app);
            }
        }
        settle(&mut app);
        let visible = check_visible(&mut app);
        assert_eq!(chunk_entities(&mut app), visible);
        let streamer = streamer(&app);
        assert_eq!(streamer.loaded.len(), streamer.tree.shown().len());
        assert!(
            before
                .iter()
                .all(|node| !streamer.loaded.contains_key(node))
        );
    }

    #[test]
    fn meshes_are_uploaded_a_few_at_a_time() {
        let mut app = app();
        app.world_mut()
            .resource_mut::<VoxelViewSettings>()
            .upload_bytes_per_frame = 1;
        let mut uploaded = 0;
        app.update();
        while !streamer(&app).is_settled() {
            app.update();
            let streamer = streamer(&app);
            assert!(streamer.uploading.len() <= 1);
            // They have to reach the GPU before they can be shown.
            let shown = streamer.tree.shown();
            assert!(streamer.uploading.iter().all(|node| !shown.contains(node)));
            uploaded += streamer.uploading.len();
        }
        assert!(uploaded > 10);
    }

    /// Edits at a corner of a chunk change its neighbours' meshes too.
    #[test]
    fn an_edit_shows_in_the_next_frame_all_at_once() {
        let mut app = app();
        settle(&mut app);
        let before = chunk_entities(&mut app);
        let top = ivec3(0, ground(0, 0) - 1, 0);
        // Digging down from the corner, one voxel each frame.
        for depth in 0..3 {
            edit(&mut app, top - IVec3::Y * depth, EditOp::Remove);
            app.update();
            // Not shown yet, as the GPU has to get them first.
            assert!(streamer(&app).rebuilt.is_some());
        }
        app.update();
        check_visible(&mut app);
        assert_eq!(chunk_entities(&mut app), before);
        let streamer = streamer(&app);
        assert!(streamer.rebuilt.is_none());
        assert_eq!(streamer.timings.len(), 3);
        assert!(streamer.timings.iter().all(|timing| timing.chunks >= 3));
    }

    /// Those chunks aren't loaded, as nothing generated reaches there.
    #[test]
    fn edits_high_above_the_ground_show() {
        let mut app = app();
        settle(&mut app);
        let sky = ivec3(5, ground(0, 0) + 200, 5);
        let node = Node {
            level: 0,
            pos: nice_voxels_world::split(sky).0,
        };
        assert!(!streamer(&app).loaded.contains_key(&node));
        edit(&mut app, sky, EditOp::Place(STONE));
        settle(&mut app);
        assert!(streamer(&app).loaded[&node].entity.is_some());
        check_visible(&mut app);
    }

    /// Whether a chunk was still waiting or already being loaded when the edit came.
    #[test]
    fn edits_while_loading_are_not_lost() {
        let mut app = app();
        // One mesh each frame, so that finished ones pile up.
        app.world_mut()
            .resource_mut::<VoxelViewSettings>()
            .upload_bytes_per_frame = 1;
        app.update();

        let nodes = streamer(&app).queue.clone();
        dig_in(&mut app, &nodes, 1);
        // Once a job has read a chunk's voxels, change them again. How many jobs run at once
        // depends on the computer.
        let mut seen = HashSet::new();
        let mut count = 0;
        while !streamer(&app).jobs.is_empty() {
            while !streamer(&app).jobs.values().all(Task::is_finished) {
                std::thread::sleep(Duration::from_millis(1));
            }
            let jobs = streamer(&app).jobs.keys().copied();
            let new: Vec<Node> = jobs.filter(|&node| seen.insert(node)).collect();
            count += dig_in(&mut app, &new, 2);
            app.update();
        }
        assert!(count > 10);

        settle(&mut app);
        app.update();
        check_visible(&mut app);
    }

    /// Removes a voxel of the ground, `depth` deep, in each full-detail chunk that has any.
    /// Returns how many.
    fn dig_in(app: &mut App, nodes: &[Node], depth: i32) -> usize {
        let mut count = 0;
        for node in nodes.iter().filter(|node| node.level == 0) {
            let middle = node.origin() + 31;
            let ground = ground(middle.x, middle.z) - depth;
            if (ground - middle.y).abs() < 30 {
                edit(app, middle.with_y(ground), EditOp::Remove);
                count += 1;
            }
        }
        count
    }
}
