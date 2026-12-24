//! The server: owns the world, checks and applies every edit, and tells clients about them.

use std::{
    collections::VecDeque,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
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
use nice_voxels_world::{Chunk, ChunkDiff, ChunkPos, EditedWorld, Terrain};

use crate::{
    link::{self, LocalEnd},
    protocol::{
        self, DEFAULT_PORT, EditMessage, Goodbye, Hello, JoinProgress, Player, PlayerId,
        PlayerPose, PoseMessage, VOXEL_SIZE, WorldMessage,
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

/// What world to run, and who may join.
#[derive(Clone, Copy, Debug)]
pub struct ServerConfig {
    pub seed: u64,
    /// Metres between the lowest and highest possible ground.
    pub relief: f32,
    pub max_players: usize,
    pub edit_limits: EditLimits,
    /// Where to listen for clients from the network. `None` keeps the server closed.
    pub listen: Option<SocketAddr>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            seed: 1,
            relief: 300.0,
            max_players: 16,
            edit_limits: EditLimits::default(),
            listen: None,
        }
    }
}

/// Every address of this computer, over IPv4.
pub fn any_address(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)
}

impl ServerConfig {
    /// Listens on the default port, on every address of this computer.
    pub fn open(self) -> Self {
        Self {
            listen: Some(any_address(DEFAULT_PORT)),
            ..self
        }
    }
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
}

impl Default for EditLimits {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 40.0,
            reach: true,
        }
    }
}

impl EditLimits {
    /// No limits, for benchmarks and tests.
    pub const NONE: Self = Self {
        rate: f32::INFINITY,
        burst: f32::INFINITY,
        reach: false,
    };
}

/// Builds the server, ready to update. `local` connects clients in the same process.
///
/// Fails if it can't listen, for example because the port is taken.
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
        link::server_plugin,
    ));
    protocol::register(&mut app);
    app.insert_resource(ServerWorld {
        world: Arc::new(EditedWorld::new(Terrain::new(config.seed, config.relief))),
        seed: config.seed,
        relief: config.relief,
        next_edit: 0,
    })
    .insert_resource(config.edit_limits)
    .insert_resource(PlayerLimit(config.max_players))
    .init_resource::<NextPlayerId>()
    .add_observer(greet)
    .add_observer(remove_player)
    .add_systems(
        Update,
        (
            accept_hellos,
            move_players,
            apply_edits,
            send_joins,
            drop_silent_clients,
        )
            .chain(),
    );
    app.finish();
    app.cleanup();

    let world = app.world_mut();
    world
        .resource_mut::<NextState<ServerState>>()
        .set(ServerState::Running);
    if let Some(address) = config.listen {
        let max_connections = config.max_players + SPARE_CONNECTIONS;
        let address = link::listen(world, address, max_connections)?;
        world.insert_resource(ListenAddress(address));
        info!("Listening on {address}");
    }
    for end in local {
        link::add_local_client(world, end);
    }
    Ok(app)
}

/// Tells everyone the server is closing, and disconnects them.
pub fn shut_down(mut app: App) {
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
    if !clients.is_empty() && app.world().contains_resource::<ListenAddress>() {
        // Dropping the app stops the network at once, so give the goodbyes time to leave.
        std::thread::sleep(Duration::from_millis(100));
        link::stop_listening(app.world_mut());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Updates the server at a steady rate until `stop` returns true or the app is told to exit.
///
/// `stop` gets the time left until the next update, and has to wait that long.
pub fn run(mut app: App, mut stop: impl FnMut(Duration) -> bool) {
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
    shut_down(app);
}

/// A server on its own thread. Dropping it stops the server and waits for it to finish.
pub struct ServerThread {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    address: Option<SocketAddr>,
}

impl ServerThread {
    /// Starts a server and returns once it's ready. `local` connects this process's player.
    pub fn start(config: ServerConfig, local: LocalEnd) -> Result<Self, String> {
        let (stop, stopped) = mpsc::channel::<()>();
        let (ready, is_ready) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("server".into())
            .spawn(move || {
                // The app has to be made on the thread that uses it.
                let app = match build(&config, [local]) {
                    Ok(app) => app,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(address(&app)));
                run(app, |wait| {
                    !matches!(stopped.recv_timeout(wait), Err(RecvTimeoutError::Timeout))
                });
            })
            .map_err(|e| e.to_string())?;
        let address = is_ready
            .recv()
            .map_err(|_| "the server stopped while starting".to_string())??;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
            address,
        })
    }

    /// Where it listens, if it's open to the network.
    pub fn address(&self) -> Option<SocketAddr> {
        self.address
    }
}

impl Drop for ServerThread {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("The server had crashed");
        }
    }
}

#[derive(Resource)]
struct ListenAddress(SocketAddr);

/// Where the server listens, if it's open to the network.
pub fn address(app: &App) -> Option<SocketAddr> {
    app.world().get_resource::<ListenAddress>().map(|a| a.0)
}

/// The world everyone plays in.
#[derive(Resource)]
pub struct ServerWorld {
    pub world: Arc<EditedWorld>,
    seed: u64,
    relief: f32,
    /// The number the next edit gets.
    next_edit: u64,
}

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
    clients: Query<Has<Joined>, With<ConnectedClient>>,
    joined: Query<(), With<Joined>>,
    protocol: Res<ProtocolHash>,
    limit: Res<PlayerLimit>,
    server: Res<ServerWorld>,
    mut next_id: ResMut<NextPlayerId>,
    mut goodbyes: MessageWriter<ToClients<Goodbye>>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    let mut players = joined.iter().count();
    // Clients handled in this update, whose components aren't there yet.
    let mut handled: Vec<Entity> = Vec::new();
    for hello in hellos.read() {
        let Some(client) = hello.client_id.entity() else {
            continue;
        };
        if clients.get(client) != Ok(false) || handled.contains(&client) {
            continue;
        }
        handled.push(client);
        let targets = SendTargets::Single(hello.client_id);
        let refusal = Hello::new(*protocol)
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
        let player = commands
            .spawn((Player(id), PlayerPose::default(), Replicated))
            .id();
        let snapshot: Vec<_> = server
            .world
            .edited_full_detail()
            .into_iter()
            .map(|(node, chunk)| (node.pos, chunk))
            .collect();
        info!("Player {} joined; sending {} chunks", id.0, snapshot.len());
        messages.write(ToClients {
            targets,
            message: WorldMessage::Start {
                player: id,
                seed: server.seed,
                relief: server.relief,
                chunks: snapshot.len() as u32,
                next_edit: server.next_edit,
            },
        });
        commands.entity(client).remove::<DisconnectAt>().insert((
            AuthorizedClient,
            Joined {
                id,
                player,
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

fn move_players(
    mut messages: MessageReader<FromClient<PoseMessage>>,
    clients: Query<&Joined>,
    mut poses: Query<&mut PlayerPose>,
) {
    for message in messages.read() {
        let pose = message.message.0;
        if pose.is_valid()
            && let Some(client) = message.client_id.entity()
            && let Ok(joined) = clients.get(client)
            && let Ok(mut current) = poses.get_mut(joined.player)
        {
            current.set_if_neq(pose);
        }
    }
}

/// The one place the world changes.
fn apply_edits(
    mut requests: MessageReader<FromClient<EditMessage>>,
    mut server: ResMut<ServerWorld>,
    limits: Res<EditLimits>,
    mut clients: Query<(Entity, &mut Joined)>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    for request in requests.read() {
        let Some(sender) = request.client_id.entity() else {
            continue;
        };
        // Clients that haven't joined can't edit.
        let Ok((_, mut joined)) = clients.get_mut(sender) else {
            continue;
        };
        let by = joined.id;
        let EditMessage { id, eye, command } = request.message;
        let allowed = joined.may_edit(&limits)
            && command.validate().is_ok()
            && (!limits.reach || command.shape.within_reach(eye / VOXEL_SIZE));
        if !allowed || server.world.apply(&command).is_empty() {
            messages.write(ToClients {
                targets: SendTargets::Single(request.client_id),
                message: WorldMessage::EditRefused { id },
            });
            continue;
        }
        let number = server.next_edit;
        server.next_edit += 1;
        for (client, _) in &clients {
            messages.write(ToClients {
                targets: SendTargets::Single(client.into()),
                message: WorldMessage::Edit {
                    number,
                    by,
                    id,
                    command,
                },
            });
        }
    }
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
