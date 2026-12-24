//! Carries replicon's messages between client and server: over QUIC with `bevy_quinnet`, or
//! through memory when both are in the same process.
//!
//! This replaces the `bevy_replicon_quinnet` crate, which has no way to connect through memory, and
//! which (in 0.23) hands channel numbers from the network to replicon unchecked. Replicon panics if
//! there's no such channel, so any client could stop the server.

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::Duration,
};

use bevy::{platform::cell::SyncCell, prelude::*};
use bevy_quinnet::{
    client::{
        ClientConnectionConfiguration, ClientConnectionConfigurationDefaultables, QuinnetClient,
        QuinnetClientPlugin, QuinnetConnectionError,
        certificate::CertificateVerificationMode,
        connection::{ClientAddrConfiguration, ConnectionFailedEvent, ConnectionState},
    },
    server::{
        ConnectionEvent, ConnectionLostEvent, EndpointAddrConfiguration, QuinnetServer,
        QuinnetServerPlugin, ServerEndpointConfiguration, ServerEndpointConfigurationDefaultables,
        certificate::CertificateRetrievalMode,
    },
    shared::{
        QuinnetSyncPreUpdate,
        channels::{ChannelConfig, SendChannelsConfiguration},
        peer_connection::RecvChannelsConfiguration,
    },
};
use bevy_replicon::{
    client::ClientSystems,
    prelude::*,
    server::ServerSystems,
    shared::backend::connected_client::{NetworkId, NetworkIdMap},
};
use bytes::Bytes;

use crate::{
    protocol::{MAX_CLIENT_MESSAGE, MAX_SERVER_MESSAGE},
    replication,
};

/// How long a peer may stay silent before the connection counts as lost.
pub const TIMEOUT: Duration = Duration::from_secs(10);
const KEEP_ALIVE: Duration = Duration::from_secs(2);
/// Messages taken from each client per update. The rest wait, which slows the client down.
const MESSAGES_PER_UPDATE: usize = 256;
/// Replicon splits unreliable messages at this size.
const DATAGRAM_SIZE: usize = 1200;

/// A channel number and a message.
type Packet = (usize, Bytes);

/// One end of a connection through memory. Dropping it disconnects.
pub struct LocalEnd {
    send: Sender<Packet>,
    receive: SyncCell<Receiver<Packet>>,
}

/// Connects a client and a server in the same process.
pub fn local_link() -> (LocalEnd, LocalEnd) {
    let (to_server, from_client) = mpsc::channel();
    let (to_client, from_server) = mpsc::channel();
    let end = |send, receive| LocalEnd {
        send,
        receive: SyncCell::new(receive),
    };
    (end(to_server, from_server), end(to_client, from_client))
}

impl LocalEnd {
    /// Sends a message. Fails if the other end is gone.
    pub fn send(&self, channel: usize, message: Bytes) -> Result<(), Disconnected> {
        self.send.send((channel, message)).map_err(|_| Disconnected)
    }

    /// The next message, if one has arrived.
    pub fn receive(&mut self) -> Result<Option<Packet>, Disconnected> {
        match self.receive.get().try_recv() {
            Ok(packet) => Ok(Some(packet)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Disconnected),
        }
    }
}

/// The other end of a [`LocalEnd`] is gone.
#[derive(Debug)]
pub struct Disconnected;

fn channel_configs(channels: &[Channel], max_frame_size: usize) -> SendChannelsConfiguration {
    let mut configs = SendChannelsConfiguration::new();
    for channel in channels {
        configs.add(match channel {
            Channel::Unreliable => ChannelConfig::Unreliable,
            Channel::Unordered => ChannelConfig::UnorderedReliable { max_frame_size },
            Channel::Ordered => ChannelConfig::OrderedReliable { max_frame_size },
        });
    }
    configs
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config.keep_alive_interval(Some(KEEP_ALIVE));
    let timeout = quinn::IdleTimeout::try_from(TIMEOUT).expect("the timeout is short enough");
    config.max_idle_timeout(Some(timeout));
    Arc::new(config)
}

// ---- Server ----

pub(crate) fn server_plugin(app: &mut App) {
    app.add_plugins(QuinnetServerPlugin {
        // The network and its threads only start when a server opens to others.
        initialize_later: true,
        disable_recv_channels: true,
    })
    .configure_sets(
        PreUpdate,
        ServerSystems::ReceivePackets.after(QuinnetSyncPreUpdate),
    )
    .add_observer(close_connection)
    .add_systems(
        PreUpdate,
        (track_quic_clients, receive_from_quic, receive_from_local)
            .chain()
            .in_set(ServerSystems::ReceivePackets),
    )
    .add_systems(
        PostUpdate,
        (
            send_to_clients.in_set(ServerSystems::SendPackets),
            disconnect_on_request.after(ServerSystems::SendPackets),
        ),
    );
}

/// The server's end of a connection through memory.
#[derive(Component)]
pub(crate) struct LocalClient(LocalEnd);

/// Adds a client in the same process.
pub(crate) fn add_local_client(world: &mut World, end: LocalEnd) {
    let max_size = DATAGRAM_SIZE;
    world.spawn((ConnectedClient { max_size }, LocalClient(end)));
}

/// Opens the server to the network. Returns the address it listens on.
pub(crate) fn listen(
    world: &mut World,
    address: SocketAddr,
    max_connections: usize,
) -> Result<SocketAddr, String> {
    world.init_resource::<QuinnetServer>();
    let send_channels_cfg = channel_configs(
        world.resource::<RepliconChannels>().server_channels(),
        MAX_SERVER_MESSAGE,
    );
    let mut server = world.resource_mut::<QuinnetServer>();
    server
        .start_endpoint(ServerEndpointConfiguration {
            addr_config: EndpointAddrConfiguration::from_addr(address),
            // Encrypts the connection. Clients have no way to check who the server is yet.
            cert_mode: CertificateRetrievalMode::GenerateSelfSigned {
                server_hostname: "nice-voxels".into(),
            },
            defaultables: ServerEndpointConfigurationDefaultables {
                send_channels_cfg,
                recv_channels_cfg: RecvChannelsConfiguration {
                    max_frame_size: MAX_CLIENT_MESSAGE,
                    ..default()
                },
                transport_cfg: transport(),
                max_connections: Some(max_connections),
                ..default()
            },
        })
        .map_err(|e| e.to_string())?;
    Ok(server.endpoint().local_addr())
}

/// Stops listening and disconnects everyone who joined over the network.
pub(crate) fn stop_listening(world: &mut World) {
    if let Some(mut server) = world.get_resource_mut::<QuinnetServer>() {
        // Fails only if it isn't listening.
        let _ = server.stop_endpoint();
    }
}

fn track_quic_clients(
    mut commands: Commands,
    mut connected: MessageReader<ConnectionEvent>,
    mut lost: MessageReader<ConnectionLostEvent>,
    ids: Res<NetworkIdMap>,
) {
    for event in connected.read() {
        let max_size = DATAGRAM_SIZE;
        commands.spawn((ConnectedClient { max_size }, NetworkId::new(event.id)));
    }
    for event in lost.read() {
        if let Some(&client) = ids.get(&NetworkId::new(event.id)) {
            commands.entity(client).try_despawn();
        }
    }
}

fn receive_from_quic(
    mut commands: Commands,
    server: Option<ResMut<QuinnetServer>>,
    channels: Res<RepliconChannels>,
    mut messages: ResMut<ServerMessages>,
    clients: Query<(Entity, &NetworkId)>,
) {
    let Some(mut server) = server else {
        return;
    };
    let Some(endpoint) = server.get_endpoint_mut() else {
        return;
    };
    for (client, id) in &clients {
        let Some(connection) = endpoint.connection_mut(id.get()) else {
            continue;
        };
        for _ in 0..MESSAGES_PER_UPDATE {
            let Ok((channel, message)) = connection.dequeue_undispatched_bytes_from_peer() else {
                break;
            };
            let channel = usize::from(channel);
            if channel >= channels.client_channels().len() {
                warn!("Disconnecting {client}: it used channel {channel}, which doesn't exist");
                commands.entity(client).try_despawn();
                break;
            }
            messages.insert_received(client, channel, message);
        }
    }
}

fn receive_from_local(
    mut commands: Commands,
    channels: Res<RepliconChannels>,
    mut messages: ResMut<ServerMessages>,
    mut clients: Query<(Entity, &mut LocalClient)>,
) {
    for (client, mut end) in &mut clients {
        for _ in 0..MESSAGES_PER_UPDATE {
            match end.0.receive() {
                Ok(Some((channel, message))) if channel < channels.client_channels().len() => {
                    messages.insert_received(client, channel, message);
                }
                Ok(None) => break,
                Ok(Some(_)) | Err(Disconnected) => {
                    commands.entity(client).try_despawn();
                    break;
                }
            }
        }
    }
}

fn send_to_clients(
    mut commands: Commands,
    mut server: Option<ResMut<QuinnetServer>>,
    channels: Res<RepliconChannels>,
    mut messages: ResMut<ServerMessages>,
    clients: Query<(Option<&LocalClient>, Option<&NetworkId>)>,
) {
    let mut failed: Vec<Entity> = Vec::new();
    for (client, channel, message) in messages.drain_sent() {
        // After a gap, the rest would make no sense.
        if failed.contains(&client) {
            continue;
        }
        let result = match clients.get(client) {
            Ok((Some(end), _)) => end.0.send(channel, message).map_err(|_| "it left".into()),
            Ok((_, Some(id))) => {
                let endpoint = server.as_mut().and_then(|s| s.get_endpoint_mut());
                match endpoint {
                    Some(endpoint) => endpoint
                        .send_payload_on(id.get(), channel as u8, message)
                        .map_err(|e| e.to_string()),
                    None => Err("the server stopped listening".into()),
                }
            }
            _ => continue,
        };
        if let Err(error) = result
            && channels.server_channels()[channel] != Channel::Unreliable
        {
            info!("Disconnecting {client}, couldn't send to it: {error}");
            failed.push(client);
            commands.entity(client).try_despawn();
        }
    }
}

fn disconnect_on_request(mut commands: Commands, mut requests: MessageReader<DisconnectRequest>) {
    for request in requests.read() {
        commands.entity(request.client).try_despawn();
    }
}

/// Despawning a client disconnects it.
fn close_connection(
    remove: On<Remove<ConnectedClient>>,
    server: Option<ResMut<QuinnetServer>>,
    clients: Query<&NetworkId>,
) {
    if let Some(mut server) = server
        && let Some(endpoint) = server.get_endpoint_mut()
        && let Ok(id) = clients.get(remove.entity)
        && endpoint.connection(id.get()).is_some()
    {
        endpoint.try_disconnect_client(id.get());
    }
}

// ---- Client ----

pub(crate) fn client_plugin(app: &mut App) {
    app.add_plugins(QuinnetClientPlugin {
        initialize_later: true,
        disable_recv_channels: true,
    })
    .configure_sets(
        PreUpdate,
        ClientSystems::ReceivePackets.after(QuinnetSyncPreUpdate),
    )
    .add_systems(
        PreUpdate,
        receive_from_server
            .in_set(ClientSystems::ReceivePackets)
            .run_if(resource_exists::<ClientLink>),
    )
    .add_systems(
        PostUpdate,
        send_to_server
            .in_set(ClientSystems::SendPackets)
            .run_if(resource_exists::<ClientLink>),
    );
}

/// The client's connection. It exists from trying to connect until the client lets go of it.
#[derive(Resource)]
pub(crate) struct ClientLink {
    end: ClientEnd,
    /// Why the connection ended, once it has.
    pub closed: Option<String>,
}

enum ClientEnd {
    Local(LocalEnd),
    Quic,
}

/// Connects to a server in the same process.
pub(crate) fn connect_local(world: &mut World, end: LocalEnd) {
    world.insert_resource(ClientLink {
        end: ClientEnd::Local(end),
        closed: None,
    });
}

/// Starts connecting to a server over the network.
pub(crate) fn connect_quic(world: &mut World, server: SocketAddr) {
    world.init_resource::<QuinnetClient>();
    let send_channels_cfg = channel_configs(
        world.resource::<RepliconChannels>().client_channels(),
        MAX_CLIENT_MESSAGE,
    );
    let any: SocketAddr = match server {
        SocketAddr::V4(_) => ([0, 0, 0, 0], 0).into(),
        SocketAddr::V6(_) => ([0u16; 8], 0).into(),
    };
    let result =
        world
            .resource_mut::<QuinnetClient>()
            .open_connection(ClientConnectionConfiguration {
                addr_config: ClientAddrConfiguration::from_addrs(server, any),
                // There are no accounts or certificates yet, so nothing to check it against.
                cert_mode: CertificateVerificationMode::SkipVerification,
                defaultables: ClientConnectionConfigurationDefaultables {
                    send_channels_cfg,
                    recv_channels_cfg: RecvChannelsConfiguration {
                        max_frame_size: MAX_SERVER_MESSAGE,
                        ..default()
                    },
                    transport_cfg: transport(),
                    ..default()
                },
            });
    world.insert_resource(ClientLink {
        end: ClientEnd::Quic,
        closed: result.err().map(|e| e.to_string()),
    });
}

/// Closes the connection, if there is one.
pub(crate) fn disconnect(world: &mut World) {
    world.remove_resource::<ClientLink>();
    if let Some(mut client) = world.get_resource_mut::<QuinnetClient>() {
        client.close_all_connections();
    }
    world
        .resource_mut::<NextState<ClientState>>()
        .set(ClientState::Disconnected);
}

fn receive_from_server(
    mut link: ResMut<ClientLink>,
    quinnet: Option<ResMut<QuinnetClient>>,
    mut failures: MessageReader<ConnectionFailedEvent>,
    channels: Res<RepliconChannels>,
    mut messages: ResMut<ClientMessages>,
    state: Res<State<ClientState>>,
    mut next_state: ResMut<NextState<ClientState>>,
) {
    if link.closed.is_some() {
        return;
    }
    let safe = |channel, message: &Bytes| {
        channel < channels.server_channels().len() && replication::is_safe(channel, message.clone())
    };
    const NONSENSE: &str = "The server sent something that makes no sense.";
    let mut reached = ClientState::Connected;
    let mut closed = None;
    match &mut link.end {
        ClientEnd::Local(end) => loop {
            match end.receive() {
                Ok(Some((channel, message))) if safe(channel, &message) => {
                    messages.insert_received(channel, message);
                }
                Ok(None) => break,
                Ok(Some(_)) => {
                    closed = Some(NONSENSE.to_string());
                    break;
                }
                Err(Disconnected) => {
                    closed = Some("The server stopped.".to_string());
                    break;
                }
            }
        },
        ClientEnd::Quic => {
            let mut quinnet = quinnet;
            let Some(connection) = quinnet.as_mut().and_then(|q| q.get_connection_mut()) else {
                return;
            };
            match connection.state() {
                ConnectionState::Connecting => reached = ClientState::Connecting,
                ConnectionState::Connected => {}
                ConnectionState::Disconnected => {
                    closed = Some(match failures.read().last() {
                        Some(failure) => match &failure.err {
                            QuinnetConnectionError::QuicConnectionError(
                                quinn::ConnectionError::TimedOut,
                            ) => "Couldn't connect: the server didn't answer.".to_string(),
                            error => format!("Couldn't connect: {error}."),
                        },
                        None => "Lost the connection to the server.".to_string(),
                    });
                }
            }
            // Also after it closed, to hear why.
            while let Ok((channel, message)) = connection.dequeue_undispatched_bytes_from_peer() {
                if !safe(usize::from(channel), &message) {
                    closed = Some(NONSENSE.to_string());
                    break;
                }
                messages.insert_received(usize::from(channel), message);
            }
        }
    }
    link.closed = closed;
    // The state stays as it is after the connection closed, until the last messages are read.
    if link.closed.is_none() && *state.get() != reached {
        next_state.set(reached);
    }
}

fn send_to_server(
    mut link: ResMut<ClientLink>,
    quinnet: Option<ResMut<QuinnetClient>>,
    channels: Res<RepliconChannels>,
    mut messages: ResMut<ClientMessages>,
) {
    let mut quinnet = quinnet;
    let mut failed = false;
    for (channel, message) in messages.drain_sent() {
        let sent = match &link.end {
            ClientEnd::Local(end) => end.send(channel, message).is_ok(),
            ClientEnd::Quic => quinnet
                .as_mut()
                .and_then(|q| q.get_connection_mut())
                .is_some_and(|c| c.send_payload_on(channel as u8, message).is_ok()),
        };
        failed |= !sent && channels.client_channels()[channel] != Channel::Unreliable;
    }
    if failed && link.closed.is_none() {
        link.closed = Some("Lost the connection to the server.".to_string());
    }
}
