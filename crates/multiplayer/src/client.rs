//! The client's side: connecting, joining, and keeping a copy of the world in step with the
//! server's.
//!
//! [`connect`] starts it. Once the client has joined, [`SimWorld`] exists, [`EditRequest`]s change
//! the world, and [`WorldChanged`] says what changed. [`SessionEnded`] says when it's over.

use std::{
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
use nice_voxels_world::{
    ChunkDiff, ChunkPos, DiffError, EditCommand, EditResult, EditedWorld, Terrain,
};

use crate::{
    link::{self, ClientLink, LocalEnd},
    prediction::PredictedWorld,
    protocol::{
        self, DEFAULT_PORT, EditMessage, Goodbye, Hello, JoinProgress, MAX_JOIN_CHUNKS, MAX_RELIEF,
        Player, PlayerId, PlayerPose, PoseMessage, WorldMessage,
    },
};

/// How long the server may take to send anything new while joining.
const JOIN_TIMEOUT: Duration = Duration::from_secs(20);
/// Time between sending the player's position.
const POSE_INTERVAL: Duration = Duration::from_millis(50);

/// Adds the client. The app needs Bevy's `StatesPlugin` and time.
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
    app.init_resource::<LocalPose>()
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
            Update,
            (
                predict_edits.in_set(PredictionSystems),
                send_pose.after(PredictionSystems),
            )
                .run_if(resource_exists::<Session>),
        );
}

/// When the player's own edits are applied, in `Update`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PredictionSystems;

/// The world as the player sees it. Exists only while playing.
///
/// Others may read it, for example to draw it or aim at it, but only this module changes it.
#[derive(Resource, Clone)]
pub struct SimWorld(pub Arc<EditedWorld>);

/// What the world was generated from. Exists only while playing.
#[derive(Resource, Clone, Copy, Debug)]
pub struct WorldSettings {
    pub seed: u64,
    /// Metres between the lowest and highest possible ground.
    pub relief: f32,
    /// Where the player was when they last played, if the server knows.
    pub start: Option<PlayerPose>,
}

/// The player's own id. Exists only while playing.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalPlayer(pub PlayerId);

/// Where the player's own eye is. Keep it up to date before [`PredictionSystems`]. Until it's set, the
/// server isn't told; [`connect`] clears it.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct LocalPose(pub Option<PlayerPose>);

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
    world.resource_mut::<LocalPose>().0 = None;
    let stage = match to {
        ConnectTo::Local(end) => {
            link::connect_local(world, end);
            Stage::Connecting
        }
        ConnectTo::Address(address) => {
            Stage::Resolving(IoTaskPool::get().spawn(async move { resolve(&address) }))
        }
    };
    world.insert_resource(Session {
        stage,
        heard: Instant::now(),
        goodbye: None,
        next_edit: 0,
        player: PlayerId(0),
    });
}

/// Leaves the server, or stops trying to connect. Doesn't send [`SessionEnded`].
pub fn disconnect(world: &mut World) {
    world.remove_resource::<Session>();
    world.remove_resource::<SimWorld>();
    world.remove_resource::<WorldSettings>();
    world.remove_resource::<LocalPlayer>();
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

fn say_hello(protocol: Res<ProtocolHash>, mut hellos: MessageWriter<Hello>) {
    hellos.write(Hello::new(*protocol));
}

fn receive_world(
    mut commands: Commands,
    mut session: ResMut<Session>,
    mut goodbyes: MessageReader<Goodbye>,
    mut messages: ResMut<Messages<WorldMessage>>,
    mut progress: MessageWriter<JoinProgress>,
    mut changes: MessageWriter<WorldChanged>,
) {
    let session = &mut *session;
    session.goodbye = goodbyes.read().last().copied().or(session.goodbye);
    for message in messages.drain() {
        session.heard = Instant::now();
        if let Err(problem) = session.receive(message, &mut progress, &mut changes) {
            end(&mut commands, format!("Disconnected: {problem}."));
            return;
        }
    }
}

impl Session {
    /// Handles a message, or says what's wrong with it.
    fn receive(
        &mut self,
        message: WorldMessage,
        progress: &mut MessageWriter<JoinProgress>,
        changes: &mut MessageWriter<WorldChanged>,
    ) -> Result<(), &'static str> {
        const UNEXPECTED: &str = "the server sent something unexpected";
        if let WorldMessage::Edit {
            number, command, ..
        } = &message
        {
            if *number != self.next_edit {
                return Err("an edit from the server went missing");
            }
            self.next_edit += 1;
            command
                .validate()
                .map_err(|_| "the server sent an impossible edit")?;
        }
        match (&mut self.stage, message) {
            (
                Stage::Connecting,
                WorldMessage::Start {
                    player,
                    seed,
                    relief,
                    start,
                    chunks,
                    next_edit,
                },
            ) => {
                if !(0.0..=MAX_RELIEF).contains(&relief)
                    || chunks > MAX_JOIN_CHUNKS
                    || start.is_some_and(|start| !start.is_valid())
                {
                    return Err("the server's world isn't valid");
                }
                self.player = player;
                self.next_edit = next_edit;
                self.stage = Stage::Joining(Join {
                    settings: WorldSettings {
                        seed,
                        relief,
                        start,
                    },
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
                    return Err("the server sent too many chunks");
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
            _ => return Err(UNEXPECTED),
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
    let player = session.player;
    let Stage::Joining(join) = &mut session.stage else {
        return;
    };
    let Some(task) = &mut join.task else {
        if join.chunks.len() == join.expected {
            let chunks = std::mem::take(&mut join.chunks);
            let (seed, relief) = (join.settings.seed, join.settings.relief);
            join.task =
                Some(AsyncComputeTaskPool::get().spawn(async move {
                    EditedWorld::from_diffs(Terrain::new(seed, relief), chunks)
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
            commands.insert_resource(join.settings);
            commands.insert_resource(SimWorld(world.world().clone()));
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

/// Applies the player's own edits at once, and sends them to the server.
fn predict_edits(
    mut session: ResMut<Session>,
    pose: Res<LocalPose>,
    mut requests: MessageReader<EditRequest>,
    mut messages: MessageWriter<EditMessage>,
    mut changes: MessageWriter<WorldChanged>,
) {
    let Stage::Playing(world) = &mut session.stage else {
        requests.clear();
        return;
    };
    for &EditRequest(command) in requests.read() {
        if let Err(error) = command.validate() {
            warn!("Refused {command:?}: {error}");
            continue;
        }
        apply(&mut changes, || {
            let Some((id, result)) = world.predict(command) else {
                return EditResult::default();
            };
            messages.write(EditMessage {
                id,
                eye: pose.0.unwrap_or_default().eye,
                command,
            });
            result
        });
    }
}

fn send_pose(
    session: Res<Session>,
    pose: Res<LocalPose>,
    mut messages: MessageWriter<PoseMessage>,
    mut last: Local<Option<Instant>>,
) {
    if let Some(pose) = pose.0
        && matches!(session.stage, Stage::Playing(_))
        && last.is_none_or(|at| at.elapsed() >= POSE_INTERVAL)
    {
        *last = Some(Instant::now());
        messages.write(PoseMessage(pose));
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
