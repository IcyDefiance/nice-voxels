//! The client's side: connecting, joining, and keeping a copy of the world in step with the
//! server's.
//!
//! [`connect`] starts it. Once the client has joined, [`SimWorld`] exists, [`EditRequest`]s change
//! the world, and [`WorldChanged`] says what changed. [`SessionEnded`] says when it's over.

mod joining;

use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::Arc,
    time::Duration,
};

use bevy::{
    platform::time::Instant,
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
};
use bevy_replicon::{prelude::*, shared::protocol::ProtocolHash};
use nice_voxels_modding::{Game, Registered};
use nice_voxels_world::{
    ChunkSource, EditCommand, EditResult, EditedWorld, Registry, SourceFailed,
    player::{PlayerInput, feel::TICK_RATE},
};
use thiserror::Error;

use crate::{
    link::{self, LocalEnd, client::ClientLink},
    movement::PredictedPlayer,
    prediction::PredictedWorld,
    protocol::{
        self, ActionMessage, DEFAULT_PORT, Goodbye, Hello, JoinProgress, MAX_EDITED_CHUNKS,
        MAX_RELIEF, Player, PlayerId, PlayerPose, WorldMessage,
    },
};

use joining::Join;

/// How long the server may take to send anything new while joining.
const JOIN_TIMEOUT: Duration = Duration::from_secs(20);

/// The most full-detail chunks that can be edited here. An edit that the server refuses leaves its
/// chunk behind, so there can be a few more than on the server.
const MAX_CLIENT_CHUNKS: usize = MAX_EDITED_CHUNKS + 1024;

/// Adds the client. The app needs Bevy's `StatesPlugin` and time, and the same mods as the server.
pub fn plugin(app: &mut App) {
    app.add_plugins((
        RepliconPlugins
            .set(RepliconSharedPlugin {
                auth_method: AuthMethod::Custom,
            })
            .disable::<ServerPlugin>()
            .disable::<ServerMessagePlugin>(),
        link::client::plugin,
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
            (
                finish_resolving,
                receive_world,
                finish_join,
                check_terrain,
                check_link,
            )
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
/// Others may read it, for example to draw it or aim at it, but only this module changes it. The
/// numbers of its materials are those in [`Registered`].
#[derive(Resource, Clone)]
pub struct SimWorld(pub Arc<EditedWorld>);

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

/// How far the connection has come.
enum Stage {
    /// Looking up the server's address.
    Resolving(Task<Result<SocketAddr, String>>),
    /// Waiting for the server to accept.
    Connecting,
    Joining(Join),
    Playing(PredictedWorld),
}

/// Being connected, or trying to be.
#[derive(Resource)]
struct Session {
    stage: Stage,
    /// When the server last sent something, or the session started.
    heard: Instant,
    /// Why the server says it's over.
    goodbye: Option<Goodbye>,
    /// Messages of chunks received while joining.
    batches: u32,
    /// The number of the next edit the server should send.
    next_edit: u64,
    player: PlayerId,
    registry: Arc<Registry>,
}

/// Starts connecting, ending any connection there was.
pub fn connect(world: &mut World, to: ConnectTo) {
    disconnect(world);

    let stage = match to {
        ConnectTo::Local(end) => {
            link::client::connect_local(world, end);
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
        batches: 0,
        next_edit: 0,
        player: PlayerId(0),
        registry,
    });
}

/// Leaves the server, or stops trying to connect. Doesn't send [`SessionEnded`].
pub fn disconnect(world: &mut World) {
    world.remove_resource::<Session>();
    world.remove_resource::<SimWorld>();
    world.remove_resource::<WorldSettings>();
    world.remove_resource::<LocalPlayer>();
    world.remove_resource::<PredictedPlayer>();
    link::client::disconnect(world);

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

    // An IPv6 address without a port would otherwise read as having one, unless it's in brackets.
    let bracketed = address.strip_prefix('[').and_then(|a| a.strip_suffix(']'));
    if let Ok(ip) = bracketed.unwrap_or(address).parse::<IpAddr>() {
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

/// Ends the session, and says why.
fn end_session(commands: &mut Commands, reason: String) {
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

/// Connects once the server's address is known.
fn finish_resolving(mut commands: Commands, mut session: ResMut<Session>) {
    let Stage::Resolving(task) = &mut session.stage else {
        return;
    };
    match check_ready(task) {
        Some(Ok(address)) => {
            session.stage = Stage::Connecting;
            commands.queue(move |world: &mut World| link::client::connect_quic(world, address));
        }
        Some(Err(reason)) => end_session(&mut commands, reason),
        None => {}
    }
}

/// The first thing to do once connected.
fn say_hello(game: Res<Game>, protocol: Res<ProtocolHash>, mut hellos: MessageWriter<Hello>) {
    hellos.write(Hello::new(&game, *protocol));
}

/// Handles what the server sent about the world, and remembers a goodbye.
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
            end_session(&mut commands, problem.to_string());
            return;
        }
    }
}

/// Why a message from the server ends the session.
#[derive(Debug, Error)]
enum Problem {
    /// The server has other mods, though it said nothing.
    #[error("{}", Goodbye::DifferentVersion)]
    DifferentVersion,
    /// This computer can't make the terrain.
    #[error("The world can't be shown, as {0}.")]
    Terrain(#[from] SourceFailed),
    /// The server did something wrong.
    #[error("Disconnected: {0}.")]
    Server(&'static str),
}

impl From<&'static str> for Problem {
    fn from(what: &'static str) -> Self {
        Problem::Server(what)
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
            // Only a bad server gets to the highest number.
            self.next_edit = self.next_edit.wrapping_add(1);
            command
                .validate(self.registry.materials())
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
                    .filter(|_| self.registry.materials().fingerprint() == materials)
                    .ok_or(Problem::DifferentVersion)?;
                if generator.fingerprint()? != fingerprint {
                    return Err(Problem::DifferentVersion);
                }

                if !(0.0..=MAX_RELIEF).contains(&relief)
                    || chunks as usize > MAX_EDITED_CHUNKS
                    || !start.is_valid()
                {
                    return Err("the server's world isn't valid".into());
                }

                self.player = player;
                self.next_edit = next_edit;

                let settings = WorldSettings {
                    seed,
                    relief,
                    start,
                    flying,
                };
                let join = Join::new(settings, generator.clone(), chunks as usize);
                self.stage = Stage::Joining(join);
            }
            (Stage::Joining(join), WorldMessage::Chunks(chunks)) => {
                let materials = self.registry.materials();
                if chunks
                    .iter()
                    .any(|(_, diff)| diff.validate(materials).is_err())
                {
                    return Err("the server sent an impossible chunk".into());
                }

                join.add_chunks(chunks)?;
                self.batches += 1;
                progress.write(JoinProgress {
                    batches: self.batches,
                });
            }
            (Stage::Joining(join), WorldMessage::Edit { command, .. }) => join.add_edit(command)?,
            (
                Stage::Playing(world),
                WorldMessage::Edit {
                    by, id, command, ..
                },
            ) => {
                if !world.world().has_room_for(&command, MAX_CLIENT_CHUNKS) {
                    return Err("the server's world is too large".into());
                }

                let started = Instant::now();
                let result = if by == self.player {
                    world.confirm_own(id, command)
                } else {
                    world.apply_other(command)
                };
                report(changes, started, result);
            }
            (Stage::Playing(world), WorldMessage::EditRefused { id }) => {
                debug!("The server refused edit {id}");
                let started = Instant::now();
                let result = world.refuse(id);
                report(changes, started, result);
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

/// Reports a change to the world that was begun at `started`, if it changed anything.
fn report(changes: &mut MessageWriter<WorldChanged>, started: Instant, result: EditResult) {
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
    let Stage::Joining(join) = &mut session.stage else {
        return;
    };

    match join.build(&session.registry) {
        Some(Ok(world)) => {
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
            commands.insert_resource(LocalPlayer(session.player));
            session.stage = Stage::Playing(world);
        }
        Some(Err(error)) => end_session(
            &mut commands,
            format!("The server's world isn't valid: {error}."),
        ),
        None => {}
    }
}

/// Ends the session if the mod that makes the terrain failed. What's drawn is wrong from then on.
fn check_terrain(mut commands: Commands, world: Option<Res<SimWorld>>) {
    if let Some(failure) = world.and_then(|world| world.0.failure()) {
        end_session(&mut commands, Problem::from(failure).to_string());
    }
}

/// Ends the session if the server said goodbye, is gone, or doesn't answer while joining.
fn check_link(mut commands: Commands, session: Res<Session>, link: Option<Res<ClientLink>>) {
    if let Some(goodbye) = session.goodbye {
        end_session(&mut commands, goodbye.to_string());
    } else if let Some(reason) = link.and_then(|l| l.closed.clone()) {
        end_session(&mut commands, reason);
    } else {
        let waiting = match &session.stage {
            Stage::Resolving(_) | Stage::Connecting => true,
            Stage::Joining(join) => join.is_waiting(),
            Stage::Playing(_) => false,
        };
        if waiting && session.heard.elapsed() > JOIN_TIMEOUT {
            end_session(&mut commands, "The server doesn't answer.".into());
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
    messages.write_batch(player.take_unsent(false, control.yaw, control.pitch));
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
        if let Err(error) = command.validate_request(session.registry.materials()) {
            warn!("Refused {command:?}: {error}");
            continue;
        }
        if !world.world().has_room_for(&command, MAX_EDITED_CHUNKS) {
            warn!("Refused {command:?}: the world is full");
            continue;
        }

        let started = Instant::now();
        let Some((id, result)) = world.predict(command) else {
            continue;
        };
        report(&mut changes, started, result);

        // The server has to know where the player is by now.
        messages.write_batch(player.take_unsent(true, control.yaw, control.pitch));
        messages.write(ActionMessage::Edit { id, command });
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let port = |p| SocketAddr::from(([127, 0, 0, 1], p));
        assert_eq!(resolve(" 127.0.0.1 "), Ok(port(DEFAULT_PORT)));
        assert_eq!(resolve("127.0.0.1:5"), Ok(port(5)));
        assert_eq!(resolve("::1").unwrap().port(), DEFAULT_PORT);
        assert_eq!(resolve("[::1]"), resolve("::1"));
        assert_eq!(resolve("[::1]:7").unwrap().port(), 7);
        assert!(resolve("").is_err());
        assert!(resolve("not an address").is_err());
    }
}
