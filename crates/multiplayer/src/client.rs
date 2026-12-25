//! The client's side: connecting, joining, and keeping a copy of the world in step with the
//! server's.
//!
//! [`connect`] starts it. Once the client has joined, [`SimWorld`] exists, [`EditRequest`]s change
//! the world, and [`WorldChanged`] says what changed. [`SessionEnded`] says when it's over.

use std::{
    fmt,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

use bevy::{
    platform::time::Instant,
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
};
use bevy_replicon::{prelude::*, shared::protocol::ProtocolHash};
use nice_voxels_modding::{Game, Generator, Registered};
use nice_voxels_world::{
    ChunkDiff, ChunkPos, DiffError, EditCommand, EditResult, EditedWorld, Registry, WorldMaterials,
    player::{PlayerInput, feel::TICK_RATE},
};

use crate::{
    link::{self, ClientLink, LocalEnd},
    movement::PredictedPlayer,
    prediction::PredictedWorld,
    protocol::{
        self, ActionMessage, DEFAULT_PORT, Goodbye, Hello, JoinProgress, MAX_JOIN_CHUNKS,
        MAX_RELIEF, Player, PlayerId, PlayerPose, WorldMessage,
    },
};

/// How long the server may take to send anything new while joining.
const JOIN_TIMEOUT: Duration = Duration::from_secs(20);

/// Adds the client. The app needs Bevy's `StatesPlugin` and time, and the same mods as the server.
pub fn plugin(app: &mut App) {
    app.add_plugins((
        RepliconPlugins
            .set(RepliconSharedPlugin {
                auth_method: AuthMethod::Custom,
            })
            .disable::<ServerPlugin>()
            .disable::<ServerMessagePlugin>(),
        link::client_plugin,
    ));
    protocol::register(app);
    app.insert_resource(Time::<Fixed>::from_hz(TICK_RATE))
        .init_resource::<PlayerControl>()
        .add_message::<EditRequest>()
        .add_message::<WorldChanged>()
        .add_message::<SessionEnded>()
        .add_systems(OnEnter(ClientState::Connected), say_hello)
        .add_systems(
            PreUpdate,
            (finish_resolving, receive_world, finish_join, check_link)
                .chain()
                .after(ClientSystems::Receive)
                // Checked before each system: any of them may end the session.
                .distributive_run_if(resource_exists::<Session>),
        )
        .add_systems(
            FixedUpdate,
            predict_movement
                .in_set(MovementSystems)
                .run_if(resource_exists::<PredictedPlayer>),
        )
        .add_systems(
            Update,
            predict_edits
                .in_set(PredictionSystems)
                .run_if(resource_exists::<Session>),
        );
}

/// When the player's own edits are applied, in `Update`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PredictionSystems;

/// When the player's own body moves, in `FixedUpdate`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MovementSystems;

/// The world as the player sees it. Exists only while playing.
///
/// Others may read it, for example to draw it or aim at it, but only this module changes it.
#[derive(Resource, Clone)]
pub struct SimWorld(pub Arc<EditedWorld>);

/// What the numbers in [`SimWorld`] mean. Exists only while playing.
#[derive(Resource, Clone)]
pub struct SimMaterials(pub Arc<WorldMaterials>);

/// What the world was generated from. Exists only while playing.
#[derive(Resource, Clone, Copy, Debug)]
pub struct WorldSettings {
    pub seed: u64,
    /// Metres between the lowest and highest possible ground.
    pub relief: f32,
    /// Where the player started.
    pub start: PlayerPose,
    /// Whether players may fly.
    pub flying: bool,
}

/// The player's own id. Exists only while playing.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalPlayer(pub PlayerId);

/// What the player wants their body to do, in every tick until this changes, and where they look.
/// Joining a world resets it.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct PlayerControl {
    pub input: PlayerInput,
    pub yaw: f32,
    pub pitch: f32,
}

/// Asks for a change to the world. It shows at once, but the server may refuse it, and then it's
/// undone.
#[derive(Message, Clone, Copy, Debug)]
pub struct EditRequest(pub EditCommand);

/// A change to [`SimWorld`]: the player's own edit, someone else's, or one taken back.
#[derive(Message, Clone, Debug)]
pub struct WorldChanged {
    pub result: EditResult,
    /// When it was applied, to measure how long until it's visible.
    pub applied_at: Instant,
    /// How long applying it took.
    pub apply_time: Duration,
}

/// The connection ended without the player asking for it.
#[derive(Message, Clone, Debug)]
pub struct SessionEnded {
    /// Why, for the player to read.
    pub reason: String,
}

/// What to connect to.
pub enum ConnectTo {
    /// A server in this process.
    Local(LocalEnd),
    /// A host name or IP address, with or without a port.
    Address(String),
}

/// Being connected, or trying to be.
#[derive(Resource)]
struct Session {
    stage: Stage,
    /// When the server last sent something, or the session started.
    heard: Instant,
    /// Why the server says it's over.
    goodbye: Option<Goodbye>,
    /// The number of the next edit the server should send.
    next_edit: u64,
    player: PlayerId,
    /// The world's. Empty until the server has sent them.
    materials: Arc<WorldMaterials>,
    registry: Arc<Registry>,
}

enum Stage {
    /// Looking up the server's address.
    Resolving(Task<Result<SocketAddr, String>>),
    /// Waiting for the server to accept.
    Connecting,
    Joining(Join),
    Playing(PredictedWorld),
}

/// The world so far, while joining.
struct Join {
    settings: WorldSettings,
    generator: Generator,
    /// How many chunks the server announced.
    expected: usize,
    chunks: Vec<(ChunkPos, ChunkDiff)>,
    batches: u32,
    /// Edits made since, to apply once the chunks are complete.
    edits: Vec<EditCommand>,
    /// Rebuilding the world, once all chunks are here.
    task: Option<Task<Result<EditedWorld, DiffError>>>,
}

/// Starts connecting, ending any connection there was.
pub fn connect(world: &mut World, to: ConnectTo) {
    disconnect(world);
    let stage = match to {
        ConnectTo::Local(end) => {
            link::connect_local(world, end);
            Stage::Connecting
        }
        ConnectTo::Address(address) => {
            Stage::Resolving(IoTaskPool::get().spawn(async move { resolve(&address) }))
        }
    };
    let registry = world.resource::<Registered>().0.clone();
    world.insert_resource(Session {
        stage,
        heard: Instant::now(),
        goodbye: None,
        next_edit: 0,
        player: PlayerId(0),
        materials: default(),
        registry,
    });
}

/// Leaves the server, or stops trying to connect. Doesn't send [`SessionEnded`].
pub fn disconnect(world: &mut World) {
    world.remove_resource::<Session>();
    world.remove_resource::<SimWorld>();
    world.remove_resource::<SimMaterials>();
    world.remove_resource::<WorldSettings>();
    world.remove_resource::<LocalPlayer>();
    world.remove_resource::<PredictedPlayer>();
    link::disconnect(world);
    // Nothing from this connection may reach the next one.
    world.resource_mut::<Messages<WorldMessage>>().clear();
    world.resource_mut::<Messages<Goodbye>>().clear();
    let players: Vec<Entity> = world
        .query_filtered::<Entity, With<Player>>()
        .iter(world)
        .collect();
    for player in players {
        world.despawn(player);
    }
}

/// Finds the address to connect to. May wait for the network.
fn resolve(address: &str) -> Result<SocketAddr, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("Enter the server's address.".into());
    }
    // An IPv6 address without a port would otherwise read as having one.
    if let Ok(ip) = address.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }
    let found = address
        .to_socket_addrs()
        .or_else(|_| (address, DEFAULT_PORT).to_socket_addrs())
        .map_err(|_| format!("Couldn't find \"{address}\"."))?;
    // Servers listen on IPv4 unless told otherwise, so prefer that.
    found
        .min_by_key(SocketAddr::is_ipv6)
        .ok_or_else(|| format!("\"{address}\" has no address."))
}

fn end(commands: &mut Commands, reason: String) {
    commands.queue(|world: &mut World| {
        // Something else may have ended it in the same update.
        if !world.contains_resource::<Session>() {
            return;
        }
        info!("Disconnected: {reason}");
        disconnect(world);
        world.write_message(SessionEnded { reason });
    });
}

fn finish_resolving(mut commands: Commands, mut session: ResMut<Session>) {
    let Stage::Resolving(task) = &mut session.stage else {
        return;
    };
    match check_ready(task) {
        Some(Ok(address)) => {
            session.stage = Stage::Connecting;
            commands.queue(move |world: &mut World| link::connect_quic(world, address));
        }
        Some(Err(reason)) => end(&mut commands, reason),
        None => {}
    }
}

fn say_hello(game: Res<Game>, protocol: Res<ProtocolHash>, mut hellos: MessageWriter<Hello>) {
    hellos.write(Hello::new(&game, *protocol));
}

fn receive_world(
    mut commands: Commands,
    mut session: ResMut<Session>,
    mut goodbyes: MessageReader<Goodbye>,
    mut messages: ResMut<Messages<WorldMessage>>,
    mut progress: MessageWriter<JoinProgress>,
    mut changes: MessageWriter<WorldChanged>,
    mut player: Option<ResMut<PredictedPlayer>>,
) {
    let session = &mut *session;
    session.goodbye = goodbyes.read().last().copied().or(session.goodbye);
    for message in messages.drain() {
        session.heard = Instant::now();
        if let Err(problem) =
            session.receive(message, player.as_deref_mut(), &mut progress, &mut changes)
        {
            end(&mut commands, problem.to_string());
            return;
        }
    }
}

/// Why a message from the server ends the session.
enum Problem {
    /// The server has other mods, though it said nothing.
    DifferentVersion,
    /// The server did something wrong.
    Server(&'static str),
}

impl From<&'static str> for Problem {
    fn from(what: &'static str) -> Self {
        Problem::Server(what)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::DifferentVersion => Goodbye::DifferentVersion.fmt(f),
            Problem::Server(what) => write!(f, "Disconnected: {what}."),
        }
    }
}

impl Session {
    /// Handles a message, or says what's wrong with it.
    fn receive(
        &mut self,
        message: WorldMessage,
        body: Option<&mut PredictedPlayer>,
        progress: &mut MessageWriter<JoinProgress>,
        changes: &mut MessageWriter<WorldChanged>,
    ) -> Result<(), Problem> {
        const UNEXPECTED: &str = "the server sent something unexpected";
        if let WorldMessage::Edit {
            number, command, ..
        } = &message
        {
            if *number != self.next_edit {
                return Err("an edit from the server went missing".into());
            }
            self.next_edit += 1;
            command
                .validate(&self.materials)
                .map_err(|_| "the server sent an impossible edit")?;
        }
        match (&mut self.stage, message) {
            (
                Stage::Connecting,
                WorldMessage::Start {
                    player,
                    seed,
                    relief,
                    generator,
                    fingerprint,
                    materials,
                    start,
                    flying,
                    chunks,
                    next_edit,
                },
            ) => {
                let generator = self.registry.generator(&generator);
                let generator = generator
                    .filter(|generator| generator.fingerprint() == fingerprint)
                    .ok_or(Problem::DifferentVersion)?;
                let materials = WorldMaterials::from_ids(self.registry.materials(), &materials)
                    .filter(|materials| generator.can_build(materials));
                let Some(materials) = materials.filter(|_| {
                    (0.0..=MAX_RELIEF).contains(&relief)
                        && chunks <= MAX_JOIN_CHUNKS
                        && start.is_valid()
                }) else {
                    return Err("the server's world isn't valid".into());
                };
                self.materials = Arc::new(materials);
                self.player = player;
                self.next_edit = next_edit;
                self.stage = Stage::Joining(Join {
                    settings: WorldSettings {
                        seed,
                        relief,
                        start,
                        flying,
                    },
                    generator: generator.clone(),
                    expected: chunks as usize,
                    chunks: Vec::new(),
                    batches: 0,
                    edits: Vec::new(),
                    task: None,
                });
            }
            (Stage::Joining(join), WorldMessage::Chunks(chunks)) => {
                join.chunks.extend(chunks);
                if join.chunks.len() > join.expected || join.task.is_some() {
                    return Err("the server sent too many chunks".into());
                }
                join.batches += 1;
                progress.write(JoinProgress {
                    batches: join.batches,
                });
            }
            (Stage::Joining(join), WorldMessage::Edit { command, .. }) => join.edits.push(command),
            (
                Stage::Playing(world),
                WorldMessage::Edit {
                    by, id, command, ..
                },
            ) => {
                let own = by == self.player;
                apply(changes, || match own {
                    true => world.confirm_own(id, command),
                    false => world.apply_other(command),
                });
            }
            (Stage::Playing(world), WorldMessage::EditRefused { id }) => {
                debug!("The server refused edit {id}");
                apply(changes, || world.refuse(id));
            }
            (Stage::Playing(world), WorldMessage::Correction { ticks, state }) => {
                debug!("The server corrected the player's position");
                let body = body.ok_or(UNEXPECTED)?;
                body.correct(ticks, state, &**world.world())?;
            }
            _ => return Err(UNEXPECTED.into()),
        }
        Ok(())
    }
}

/// Makes a change to the world, and reports it if it changed anything.
fn apply(changes: &mut MessageWriter<WorldChanged>, change: impl FnOnce() -> EditResult) {
    let started = Instant::now();
    let result = change();
    if !result.is_empty() {
        changes.write(WorldChanged {
            result,
            applied_at: Instant::now(),
            apply_time: started.elapsed(),
        });
    }
}

/// Rebuilds the world once all of its chunks have arrived, then starts playing.
fn finish_join(mut commands: Commands, mut session: ResMut<Session>) {
    let session = &mut *session;
    let (player, materials) = (session.player, session.materials.clone());
    let Stage::Joining(join) = &mut session.stage else {
        return;
    };
    let Some(task) = &mut join.task else {
        if join.chunks.len() == join.expected {
            let chunks = std::mem::take(&mut join.chunks);
            let (seed, relief) = (join.settings.seed, join.settings.relief);
            let generator = join.generator.clone();
            join.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                let terrain = generator.build(seed, relief, &materials);
                EditedWorld::from_diffs(terrain, chunks, &materials)
            }));
        }
        return;
    };
    match check_ready(task) {
        Some(Ok(world)) => {
            for command in &join.edits {
                world.apply(command);
            }
            let world = PredictedWorld::new(world);
            let WorldSettings { start, flying, .. } = join.settings;
            commands.insert_resource(join.settings);
            commands.insert_resource(PredictedPlayer::new(start.feet, flying));
            commands.insert_resource(PlayerControl {
                yaw: start.yaw,
                pitch: start.pitch,
                ..default()
            });
            commands.insert_resource(SimWorld(world.world().clone()));
            commands.insert_resource(SimMaterials(materials));
            commands.insert_resource(LocalPlayer(player));
            session.stage = Stage::Playing(world);
        }
        Some(Err(error)) => end(
            &mut commands,
            format!("The server's world isn't valid: {error}."),
        ),
        None => {}
    }
}

fn check_link(mut commands: Commands, session: Res<Session>, link: Option<Res<ClientLink>>) {
    if let Some(goodbye) = session.goodbye {
        end(&mut commands, goodbye.to_string());
    } else if let Some(reason) = link.and_then(|l| l.closed.clone()) {
        end(&mut commands, reason);
    } else {
        let waiting = match &session.stage {
            Stage::Resolving(_) | Stage::Connecting => true,
            Stage::Joining(join) => join.task.is_none(),
            Stage::Playing(_) => false,
        };
        if waiting && session.heard.elapsed() > JOIN_TIMEOUT {
            end(&mut commands, "The server doesn't answer.".into());
        }
    }
}

/// Moves the player's own body at once, and tells the server.
fn predict_movement(
    control: Res<PlayerControl>,
    world: Res<SimWorld>,
    mut player: ResMut<PredictedPlayer>,
    mut messages: MessageWriter<ActionMessage>,
) {
    player.tick(control.input, &*world.0);
    messages.write_batch(player.unsent(false, control.yaw, control.pitch));
}

/// Whether an edit would put voxels where a player is, and will be refused for that.
pub fn fills_a_player<'a>(
    command: &EditCommand,
    own: &PredictedPlayer,
    id: LocalPlayer,
    players: impl IntoIterator<Item = (&'a Player, &'a PlayerPose)>,
) -> bool {
    let others = players.into_iter().filter(|(player, _)| player.0 != id.0);
    let own = PlayerPose::new(own.state(), 0.0, 0.0);
    let mut bodies = others.filter_map(|(_, pose)| pose.body()).chain(own.body());
    bodies.any(|body| body.is_filled_by(command))
}

/// Applies the player's own edits at once, and sends them to the server.
fn predict_edits(
    mut session: ResMut<Session>,
    control: Res<PlayerControl>,
    mut player: Option<ResMut<PredictedPlayer>>,
    mut requests: MessageReader<EditRequest>,
    mut messages: MessageWriter<ActionMessage>,
    mut changes: MessageWriter<WorldChanged>,
) {
    let session = &mut *session;
    let (Stage::Playing(world), Some(player)) = (&mut session.stage, &mut player) else {
        requests.clear();
        return;
    };
    for &EditRequest(command) in requests.read() {
        if let Err(error) = command.validate_request(&session.materials) {
            warn!("Refused {command:?}: {error}");
            continue;
        }
        apply(&mut changes, || {
            let Some((id, result)) = world.predict(command) else {
                return EditResult::default();
            };
            // The server has to know where the player is by now.
            messages.write_batch(player.unsent(true, control.yaw, control.pitch));
            messages.write(ActionMessage::Edit { id, command });
            result
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let port = |p| SocketAddr::from(([127, 0, 0, 1], p));
        assert_eq!(resolve(" 127.0.0.1 "), Ok(port(DEFAULT_PORT)));
        assert_eq!(resolve("127.0.0.1:5"), Ok(port(5)));
        assert_eq!(resolve("::1").unwrap().port(), DEFAULT_PORT);
        assert_eq!(resolve("[::1]:7").unwrap().port(), 7);
        assert!(resolve("").is_err());
        assert!(resolve("not an address").is_err());
    }
}
