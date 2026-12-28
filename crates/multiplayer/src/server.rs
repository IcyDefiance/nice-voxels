//! The server: owns the world, checks and applies every edit, and tells clients about them.

use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    },
    thread::JoinHandle,
    time::Duration,
};

use bevy::{
    platform::time::Instant,
    prelude::*,
    state::app::StatesPlugin,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use bevy_replicon::{prelude::*, shared::protocol::ProtocolHash};
use nice_voxels_modding::{Game, Registered};
use nice_voxels_world::{
    Chunk, ChunkDiff, ChunkPos, EditCommand, EditedWorld, Registry, player::spawn_point,
};

use crate::{
    link::{self, LocalEnd, server::LocalClient},
    movement::SimulatedPlayer,
    protocol::{
        self, ActionMessage, DEFAULT_PORT, Goodbye, Hello, JoinProgress, Player, PlayerId,
        PlayerPose, WorldMessage,
    },
    save::{
        SaveError, backups,
        files::Loaded,
        saver::{Problem, Saver},
    },
};

/// Time between updates.
const TICK: Duration = Duration::from_micros(1_000_000 / 60);
/// How long a new client may take to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a goodbye gets to arrive before disconnecting.
const GOODBYE_TIME: Duration = Duration::from_millis(500);
/// Connections allowed on top of the player limit, so that a full server can still say so.
const SPARE_CONNECTIONS: usize = 8;
/// Edited chunks that one task compares with the terrain, for a joining client.
const CHUNKS_PER_TASK: usize = 16;
/// Such tasks running at once for each joining client.
const TASKS_PER_JOIN: usize = 32;
/// Roughly how large a message of chunks may be, unless a single chunk is larger.
const BATCH_BYTES: usize = 256 * 1024;
/// How much a joining client may be sent before it confirms having received any.
const JOIN_WINDOW_BYTES: usize = 4 * 1024 * 1024;
/// Time between saving where the world's owner is, if they moved.
const OWNER_INTERVAL: Duration = Duration::from_secs(60);
/// Where new players look: along the ground, to where both x and z grow.
const START_YAW: f32 = -0.75 * std::f32::consts::PI;

/// What world to run, and who may join.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// The plugin that adds every mod. The clients need the same ones.
    pub mods: fn(&mut App),
    /// The folder of the saved world to play in. `None` starts a new world that's never saved.
    pub saved_world: Option<PathBuf>,
    /// Only for a world that's not saved. A saved one has its own seed and relief.
    pub seed: u64,
    /// Metres between the lowest and highest possible ground.
    pub relief: f32,
    pub max_players: usize,
    pub edit_limits: EditLimits,
    /// Whether players may fly, through everything.
    pub flying: bool,
    /// Where to listen for clients from the network. `None` keeps the server closed.
    pub listen: Option<SocketAddr>,
}

impl ServerConfig {
    /// A new world that's never saved, closed to the network, with these mods.
    pub fn new(mods: fn(&mut App)) -> Self {
        Self {
            mods,
            saved_world: None,
            seed: 1,
            relief: 300.0,
            max_players: 16,
            edit_limits: EditLimits::default(),
            flying: true,
            listen: None,
        }
    }

    /// Listens on the default port, on every address of this computer.
    pub fn open(self) -> Self {
        Self {
            listen: Some(any_address(DEFAULT_PORT)),
            ..self
        }
    }
}

/// Every address of this computer, over IPv4.
pub fn any_address(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)
}

/// What each player is held to when editing.
#[derive(Resource, Clone, Copy, Debug)]
pub struct EditLimits {
    /// Edits a second, over time.
    pub rate: f32,
    /// Edits allowed at once after a pause.
    pub burst: f32,
    /// Whether players can only edit what they can reach.
    pub reach: bool,
    /// Whether players can't place anything where someone stands.
    pub keep_clear: bool,
}

impl Default for EditLimits {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 40.0,
            reach: true,
            keep_clear: true,
        }
    }
}

impl EditLimits {
    /// No limits, for benchmarks and tests.
    pub const NONE: Self = Self {
        rate: f32::INFINITY,
        burst: f32::INFINITY,
        reach: false,
        keep_clear: false,
    };
}

/// Builds the server, ready to update. `local` connects clients in the same process.
///
/// Fails if it can't load the world, or can't listen, for example because the port is taken.
pub fn build(
    config: &ServerConfig,
    local: impl IntoIterator<Item = LocalEnd>,
) -> Result<App, String> {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        RepliconPlugins
            .set(RepliconSharedPlugin {
                auth_method: AuthMethod::Custom,
            })
            .set(ServerPlugin::new(PostUpdate))
            .disable::<ClientPlugin>()
            .disable::<ClientMessagePlugin>(),
        link::server::plugin,
        config.mods,
    ));
    protocol::register(&mut app);
    app.insert_resource(config.edit_limits)
        .insert_resource(FlyingAllowed(config.flying))
        .insert_resource(PlayerLimit(config.max_players))
        .init_resource::<NextPlayerId>()
        .add_observer(greet)
        .add_observer(remove_player)
        .add_systems(
            Update,
            (
                accept_hellos,
                play,
                save_owner,
                send_joins,
                drop_silent_clients,
            )
                .chain(),
        );
    app.finish();
    app.cleanup();

    let world = app.world_mut();
    // The mods have registered everything by now.
    let registry = world.resource::<Registered>().0.clone();
    world.insert_resource(ServerWorld::open(config, registry)?);
    world
        .resource_mut::<NextState<ServerState>>()
        .set(ServerState::Running);
    if let Some(address) = config.listen {
        let max_connections = config.max_players + SPARE_CONNECTIONS;
        let address = link::server::listen(world, address, max_connections)?;
        world.insert_resource(ListenAddress(address));
        info!("Listening on {address}");
    }
    for end in local {
        link::server::add_local_client(world, end);
    }
    Ok(app)
}

/// Tells everyone the server is closing, saves the world and disconnects them. Fails if the last
/// edits couldn't be saved.
pub fn shut_down(mut app: App) -> Result<(), String> {
    let world = app.world_mut();
    let clients: Vec<Entity> = world
        .query_filtered::<Entity, With<ConnectedClient>>()
        .iter(world)
        .collect();
    for client in &clients {
        world.write_message(ToClients {
            targets: SendTargets::Single((*client).into()),
            message: Goodbye::Closing,
        });
    }
    app.update();
    // After the last edits that anyone was told of.
    let saved = app
        .world_mut()
        .resource_mut::<ServerWorld>()
        .finish_saving();
    if !clients.is_empty() && app.world().contains_resource::<ListenAddress>() {
        // Dropping the app stops the network at once, so give the goodbyes time to leave.
        std::thread::sleep(Duration::from_millis(100));
        link::server::stop_listening(app.world_mut());
        std::thread::sleep(Duration::from_millis(50));
    }
    saved
}

/// Updates the server at a steady rate until `stop` returns true or the app is told to exit.
///
/// `stop` gets the time left until the next update, and has to wait that long. The result is that of
/// [`shut_down`].
pub fn run(mut app: App, mut stop: impl FnMut(Duration) -> bool) -> Result<(), String> {
    let mut next = Instant::now();
    loop {
        app.update();
        next += TICK;
        let now = Instant::now();
        // After falling behind, carry on from now instead of catching up.
        next = next.max(now);
        if app.should_exit().is_some() || stop(next - now) {
            break;
        }
    }
    shut_down(app)
}

/// A server on its own thread. Dropping it stops the server, which saves its world, and waits for
/// that.
pub struct ServerThread {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<Result<(), String>>>,
    /// Gets a message once the server is ready, or failed to start.
    starting: Mutex<Receiver<Result<Started, String>>>,
    started: Option<Started>,
}

/// What's known once a server is ready.
#[derive(Default)]
struct Started {
    address: Option<SocketAddr>,
    notice: Option<String>,
    problem: Problem,
}

impl ServerThread {
    /// Starts a server. Loading a large world takes a while, so [`check_started`] says when it's
    /// ready. `local` connects this process's player.
    ///
    /// [`check_started`]: Self::check_started
    pub fn start(config: ServerConfig, local: LocalEnd) -> Result<Self, String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, starting) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("server".into())
            .spawn(move || {
                // The app has to be made on the thread that uses it.
                let app = match build(&config, [local]) {
                    Ok(app) => app,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return Ok(());
                    }
                };
                let server = app.world().resource::<ServerWorld>();
                let _ = ready.send(Ok(Started {
                    address: address(&app),
                    notice: server.notice.clone(),
                    problem: server
                        .saver
                        .as_ref()
                        .map(Saver::problem)
                        .unwrap_or_default(),
                }));
                run(app, |wait| {
                    !matches!(stopped.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
            starting: Mutex::new(starting),
            started: None,
        })
    }

    /// Whether the server is ready, or why it couldn't start. `None` if it's still starting.
    pub fn check_started(&mut self) -> Option<Result<(), String>> {
        if self.started.is_some() {
            return Some(Ok(()));
        }
        let starting = self.starting.get_mut().unwrap_or_else(|e| e.into_inner());
        let result = match starting.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the server crashed while starting".into()),
        };
        Some(result.map(|started| self.started = Some(started)))
    }

    /// Where it listens, if it's ready and open to the network.
    pub fn address(&self) -> Option<SocketAddr> {
        self.started.as_ref()?.address
    }

    /// Something about the world's files that the player should know.
    pub fn notice(&self) -> Option<String> {
        self.started.as_ref()?.notice.clone()
    }

    /// What the player should know if saving or making backups doesn't work at the moment.
    pub fn save_problem(&self) -> Option<String> {
        self.started.as_ref()?.problem.get()
    }

    /// Stops the server and waits for it to save. Fails if the last edits couldn't be saved.
    pub fn stop(mut self) -> Result<(), String> {
        self.join()
    }

    fn join(&mut self) -> Result<(), String> {
        self.stop = None;
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err("the server had crashed".into()),
            None => Ok(()),
        }
    }
}

impl Drop for ServerThread {
    fn drop(&mut self) {
        if let Err(error) = self.join() {
            error!("Stopping the server: {error}");
        }
    }
}

#[derive(Resource)]
struct ListenAddress(SocketAddr);

/// Where the server listens, if it's open to the network.
pub fn address(app: &App) -> Option<SocketAddr> {
    app.world().get_resource::<ListenAddress>().map(|a| a.0)
}

/// Says why a world can't be loaded, and what the player could do about it.
fn cant_load(folder: &Path, error: &SaveError) -> String {
    let backups = folder.join(backups::FOLDER);
    let hint = match error {
        SaveError::NotASave | SaveError::Damaged(_) if backups.exists() => {
            format!(" There are backups in {}.", backups.display())
        }
        _ => String::new(),
    };
    format!(
        "The world in {} can't be loaded: {error}.{hint}",
        folder.display()
    )
}

/// The world everyone plays in.
#[derive(Resource)]
pub struct ServerWorld {
    /// For reading. [`apply`](Self::apply) changes it, as only that saves the change.
    pub world: Arc<EditedWorld>,
    /// Has the materials that the numbers in `world` stand for.
    pub registry: Arc<Registry>,
    seed: u64,
    relief: f32,
    /// The id and fingerprint of the generator that made the terrain.
    generator: String,
    fingerprint: u64,
    /// The number the next edit gets.
    next_edit: u64,
    /// Where the player in this process is, or was when the world was last played.
    owner: Option<PlayerPose>,
    saved_owner: Option<PlayerPose>,
    /// Missing if the world isn't saved.
    saver: Option<Saver>,
    /// Something about the world's files that the player should know.
    notice: Option<String>,
}

impl ServerWorld {
    /// Loads the world, or makes a new one if it isn't to be saved.
    fn open(config: &ServerConfig, registry: Arc<Registry>) -> Result<Self, String> {
        let (saver, loaded) = match &config.saved_world {
            Some(folder) => {
                let (saver, loaded) =
                    Saver::open(folder, &registry).map_err(|e| cant_load(folder, &e))?;
                (Some(saver), loaded)
            }
            None => {
                let (seed, relief) = (config.seed, config.relief);
                let generator = registry.default_generator();
                let loaded = Loaded {
                    world: EditedWorld::new(generator.build(seed, relief, registry.materials())),
                    seed,
                    relief,
                    generator: generator.id().into(),
                    fingerprint: generator.fingerprint(),
                    owner: None,
                    notice: None,
                };
                (None, loaded)
            }
        };
        Ok(Self {
            world: Arc::new(loaded.world),
            registry,
            seed: loaded.seed,
            relief: loaded.relief,
            generator: loaded.generator,
            fingerprint: loaded.fingerprint,
            next_edit: 0,
            owner: loaded.owner,
            saved_owner: loaded.owner,
            saver,
            notice: loaded.notice,
        })
    }

    /// Applies an edit and saves it. Returns its number, or `None` if it changed nothing.
    pub fn apply(&mut self, command: &EditCommand) -> Option<u64> {
        if self.world.apply(command).is_empty() {
            return None;
        }
        if let Some(saver) = &self.saver {
            saver.edit(*command);
        }
        self.next_edit += 1;
        Some(self.next_edit - 1)
    }

    fn save_owner(&mut self) {
        if let Some(owner) = self.owner
            && let Some(saver) = &self.saver
            && self.saved_owner != self.owner
        {
            saver.owner(owner);
            self.saved_owner = self.owner;
        }
    }

    /// Saves everything that isn't yet, and lets go of the files.
    fn finish_saving(&mut self) -> Result<(), String> {
        self.save_owner();
        self.saver.take().map_or(Ok(()), Saver::finish)
    }
}

#[derive(Resource)]
struct FlyingAllowed(bool);

#[derive(Resource)]
struct PlayerLimit(usize);

#[derive(Resource, Default)]
struct NextPlayerId(u32);

/// A client that hasn't said hello, or was told goodbye. It's disconnected at this time.
#[derive(Component)]
struct DisconnectAt(Instant);

/// A client that was accepted.
#[derive(Component)]
struct Joined {
    id: PlayerId,
    /// Its entity in the world.
    player: Entity,
    body: SimulatedPlayer,
    /// Edits it may still make right now; refilled over time.
    allowance: f32,
    refilled: Instant,
}

/// The edited chunks still to be sent to a client that just joined.
#[derive(Component)]
struct Joining {
    /// Chunks as they were when it joined. Edits made since are sent separately.
    snapshot: std::vec::IntoIter<(ChunkPos, Arc<Chunk>)>,
    /// Comparing chunks with the terrain takes a while, so other threads do it.
    tasks: VecDeque<Task<Vec<Batch>>>,
    ready: VecDeque<Batch>,
    /// The sizes of messages it hasn't confirmed yet, oldest first.
    unconfirmed: VecDeque<usize>,
    /// Messages it has confirmed.
    confirmed: u32,
}

/// The contents of a [`WorldMessage::Chunks`], and roughly its size in bytes.
struct Batch {
    chunks: Vec<(ChunkPos, ChunkDiff)>,
    bytes: usize,
}

fn greet(add: On<Add<ConnectedClient>>, mut commands: Commands) {
    commands
        .entity(add.entity)
        .insert(DisconnectAt(Instant::now() + HELLO_TIMEOUT));
}

fn remove_player(
    remove: On<Remove<ConnectedClient>>,
    mut commands: Commands,
    clients: Query<&Joined>,
) {
    if let Ok(joined) = clients.get(remove.entity) {
        info!("Player {} left", joined.id.0);
        commands.entity(joined.player).try_despawn();
    }
}

fn accept_hellos(
    mut commands: Commands,
    mut hellos: MessageReader<FromClient<Hello>>,
    clients: Query<(Has<Joined>, Has<LocalClient>), With<ConnectedClient>>,
    joined: Query<(), With<Joined>>,
    game: Res<Game>,
    protocol: Res<ProtocolHash>,
    limit: Res<PlayerLimit>,
    flying: Res<FlyingAllowed>,
    server: Res<ServerWorld>,
    mut next_id: ResMut<NextPlayerId>,
    mut goodbyes: MessageWriter<ToClients<Goodbye>>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    let mut players = joined.iter().count();
    let expected = Hello::new(&game, *protocol);
    // Clients handled in this update, whose components aren't there yet.
    let mut handled: Vec<Entity> = Vec::new();
    for hello in hellos.read() {
        let Some(client) = hello.client_id.entity() else {
            continue;
        };
        let Ok((false, is_local)) = clients.get(client) else {
            continue;
        };
        if handled.contains(&client) {
            continue;
        }
        handled.push(client);
        let targets = SendTargets::Single(hello.client_id);
        let refusal = expected
            .mismatch(&hello.message)
            .or((players >= limit.0).then_some(Goodbye::Full));
        if let Some(message) = refusal {
            info!("Refused {client}: {message}");
            goodbyes.write(ToClients { targets, message });
            commands
                .entity(client)
                .insert(DisconnectAt(Instant::now() + GOODBYE_TIME));
            continue;
        }

        players += 1;
        let id = PlayerId(next_id.0);
        next_id.0 += 1;
        let start = match server.owner {
            // The first tick sorts out the rest: they fall to the ground, or are moved out of it.
            Some(owner) if is_local => PlayerPose {
                flying: false,
                ..owner
            },
            _ => PlayerPose {
                feet: spawn_point(&server.world),
                yaw: START_YAW,
                ..default()
            },
        };
        let player = commands.spawn((Player(id), start, Replicated)).id();
        let snapshot = server.world.edited_full_detail();
        info!("Player {} joined; sending {} chunks", id.0, snapshot.len());
        messages.write(ToClients {
            targets,
            message: WorldMessage::Start {
                player: id,
                seed: server.seed,
                relief: server.relief,
                generator: server.generator.clone(),
                fingerprint: server.fingerprint,
                materials: server.registry.materials().fingerprint(),
                start,
                flying: flying.0,
                chunks: snapshot.len() as u32,
                next_edit: server.next_edit,
            },
        });
        commands.entity(client).remove::<DisconnectAt>().insert((
            AuthorizedClient,
            Joined {
                id,
                player,
                body: SimulatedPlayer::new(start),
                allowance: f32::MAX,
                refilled: Instant::now(),
            },
            Joining {
                snapshot: snapshot.into_iter(),
                tasks: VecDeque::new(),
                ready: VecDeque::new(),
                unconfirmed: VecDeque::new(),
                confirmed: 0,
            },
        ));
    }
}

/// Sends joining clients the edited chunks, no faster than they confirm receiving them.
fn send_joins(
    mut commands: Commands,
    server: Res<ServerWorld>,
    mut progress: MessageReader<FromClient<JoinProgress>>,
    mut clients: Query<(Entity, &mut Joining)>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    for report in progress.read() {
        if let Some(client) = report.client_id.entity()
            && let Ok((_, mut joining)) = clients.get_mut(client)
        {
            // Ignores confirmations of messages that weren't sent.
            while joining.confirmed < report.batches && joining.unconfirmed.pop_front().is_some() {
                joining.confirmed += 1;
            }
        }
    }
    for (client, mut joining) in &mut clients {
        let joining = &mut *joining;
        while joining.tasks.len() < TASKS_PER_JOIN && joining.ready.len() < TASKS_PER_JOIN {
            let chunks: Vec<_> = joining.snapshot.by_ref().take(CHUNKS_PER_TASK).collect();
            if chunks.is_empty() {
                break;
            }
            let world = server.world.clone();
            let task = AsyncComputeTaskPool::get().spawn(async move { batches(&world, &chunks) });
            joining.tasks.push_back(task);
        }
        while let Some(batches) = joining.tasks.front_mut().and_then(check_ready) {
            joining.tasks.pop_front();
            joining.ready.extend(batches);
        }
        while joining.unconfirmed.iter().sum::<usize>() < JOIN_WINDOW_BYTES
            && let Some(batch) = joining.ready.pop_front()
        {
            joining.unconfirmed.push_back(batch.bytes);
            messages.write(ToClients {
                targets: SendTargets::Single(client.into()),
                message: WorldMessage::Chunks(batch.chunks),
            });
        }
        let sent = joining.ready.is_empty() && joining.tasks.is_empty();
        if sent && joining.snapshot.len() == 0 {
            commands.entity(client).remove::<Joining>();
        }
    }
}

/// Finds what edits changed in each chunk, and groups the results into messages.
fn batches(world: &EditedWorld, chunks: &[(ChunkPos, Arc<Chunk>)]) -> Vec<Batch> {
    let mut out: Vec<Batch> = Vec::new();
    for (pos, chunk) in chunks {
        let entry = (*pos, world.diff(*pos, chunk));
        let bytes = postcard::experimental::serialized_size(&entry).unwrap_or(BATCH_BYTES);
        match out.last_mut() {
            Some(batch) if batch.bytes + bytes <= BATCH_BYTES => {
                batch.chunks.push(entry);
                batch.bytes += bytes;
            }
            _ => out.push(Batch {
                chunks: vec![entry],
                bytes,
            }),
        }
    }
    out
}

/// Saves where the owner is now and then. Stopping the server also does.
fn save_owner(mut server: ResMut<ServerWorld>, mut next: Local<Option<Instant>>) {
    let now = Instant::now();
    if next.is_none_or(|next| now >= next) {
        *next = Some(now + OWNER_INTERVAL);
        server.save_owner();
    }
}

/// Does what players did, in the order they did it. The one place they change the world.
fn play(
    time: Res<Time<Real>>,
    mut actions: MessageReader<FromClient<ActionMessage>>,
    mut server: ResMut<ServerWorld>,
    limits: Res<EditLimits>,
    flying: Res<FlyingAllowed>,
    mut clients: Query<(Entity, &mut Joined, Has<LocalClient>)>,
    mut poses: Query<&mut PlayerPose>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    for action in actions.read() {
        // Clients that haven't joined can't do anything.
        if let Some(sender) = action.client_id.entity()
            && let Ok((_, mut joined, _)) = clients.get_mut(sender)
        {
            joined.body.receive(action.message.clone());
        }
    }
    let world = server.world.clone();
    let mut everyone: Vec<(Entity, PlayerPose)> = clients
        .iter()
        .map(|(client, joined, _)| (client, joined.body.pose()))
        .collect();
    for i in 0..everyone.len() {
        let client = everyone[i].0;
        let Ok((_, mut joined, is_local)) = clients.get_mut(client) else {
            continue;
        };
        joined.body.refill(time.delta());
        while let Some((id, command)) = joined.body.play(&*world, flying.0) {
            everyone[i].1 = joined.body.pose();
            let allowed = joined.may_edit(&limits)
                && command
                    .validate_request(server.registry.materials())
                    .is_ok()
                && (!limits.reach || joined.body.state().can_reach(command.shape))
                && !(limits.keep_clear && fills_anyone(&everyone, &command));
            let number = if allowed {
                server.apply(&command)
            } else {
                None
            };
            let Some(number) = number else {
                messages.write(ToClients {
                    targets: SendTargets::Single(client.into()),
                    message: WorldMessage::EditRefused { id },
                });
                continue;
            };
            for (client, _) in &everyone {
                messages.write(ToClients {
                    targets: SendTargets::Single((*client).into()),
                    message: WorldMessage::Edit {
                        number,
                        by: joined.id,
                        id,
                        command,
                    },
                });
            }
        }
        if let Some((ticks, state)) = joined.body.take_correction() {
            messages.write(ToClients {
                targets: SendTargets::Single(client.into()),
                message: WorldMessage::Correction { ticks, state },
            });
        }
        let pose = joined.body.pose();
        everyone[i].1 = pose;
        if is_local {
            server.owner = Some(pose);
        }
        if let Ok(mut current) = poses.get_mut(joined.player) {
            current.set_if_neq(pose);
        }
    }
}

fn fills_anyone(everyone: &[(Entity, PlayerPose)], command: &EditCommand) -> bool {
    let mut bodies = everyone.iter().filter_map(|(_, pose)| pose.body());
    bodies.any(|body| body.is_filled_by(command))
}

impl Joined {
    /// Uses up one edit of the player's allowance, if there's any left.
    fn may_edit(&mut self, limits: &EditLimits) -> bool {
        let now = Instant::now();
        let refill = (now - self.refilled).as_secs_f32() * limits.rate;
        self.refilled = now;
        // An infinite rate times no time at all isn't a number; `min` then gives the burst.
        self.allowance = (self.allowance + refill).min(limits.burst);
        let allowed = self.allowance >= 1.0;
        if allowed {
            self.allowance -= 1.0;
        }
        allowed
    }
}

fn drop_silent_clients(mut commands: Commands, clients: Query<(Entity, &DisconnectAt)>) {
    let now = Instant::now();
    for (client, at) in &clients {
        if now >= at.0 {
            commands.entity(client).try_despawn();
        }
    }
}
