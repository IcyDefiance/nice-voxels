//! The server's side of its connections.

use std::{error::Error, net::SocketAddr};

use bevy::{ecs::system::SystemParam, prelude::*};
use bevy_quinnet::{
    server::{
        ConnectionEvent, ConnectionLostEvent, EndpointAddrConfiguration, QuinnetServer,
        QuinnetServerPlugin, ServerEndpointConfiguration, ServerEndpointConfigurationDefaultables,
        certificate::CertificateRetrievalMode,
    },
    shared::{QuinnetSyncPreUpdate, peer_connection::RecvChannelsConfiguration},
};
use bevy_replicon::{
    prelude::*,
    server::ServerSystems,
    shared::backend::connected_client::{NetworkId, NetworkIdMap},
};

use super::{DATAGRAM_SIZE, Disconnected, LocalEnd, Packet, channel_configs, fits, transport};
use crate::{
    mods::{ModAllowances, ModMessages},
    protocol::{MAX_CLIENT_MESSAGE, MAX_SERVER_MESSAGE},
};

/// Messages taken from each client per update. The rest wait, which slows the client down.
const MESSAGES_PER_UPDATE: usize = 256;

pub(crate) fn plugin(app: &mut App) {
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
    let client = ConnectedClient {
        max_size: DATAGRAM_SIZE,
    };
    world.spawn((client, LocalClient(end)));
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
        .map_err(|error| {
            // The error itself only says "I/O error".
            let cause = error
                .source()
                .map_or_else(|| error.to_string(), |e| e.to_string());
            format!("can't listen on {address}: {cause}")
        })?;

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
        let client = ConnectedClient {
            max_size: DATAGRAM_SIZE,
        };
        commands.spawn((client, NetworkId::new(event.id)));
    }

    for event in lost.read() {
        if let Some(&client) = ids.get(&NetworkId::new(event.id)) {
            commands.entity(client).try_despawn();
        }
    }
}

/// Takes in what clients send, however it gets here.
#[derive(SystemParam)]
struct Inbox<'w> {
    time: Res<'w, Time<Real>>,
    channels: Res<'w, RepliconChannels>,
    mods: Res<'w, ModMessages>,
    messages: ResMut<'w, ServerMessages>,
}

impl Inbox<'_> {
    /// Hands a message to replicon, or drops it if a mod's limit says so. Returns `false` if a real
    /// client can't have sent it.
    fn insert(
        &mut self,
        client: Entity,
        (channel, message): Packet,
        allowances: Option<&mut ModAllowances>,
    ) -> bool {
        let known = self.channels.client_channels().get(channel);
        if !known.is_some_and(|&known| fits(known, &message, MAX_CLIENT_MESSAGE)) {
            return false;
        }

        if self.mods.accepts(channel, self.time.elapsed(), allowances) {
            self.messages.insert_received(client, channel, message);
        }
        true
    }
}

fn receive_from_quic(
    mut commands: Commands,
    server: Option<ResMut<QuinnetServer>>,
    mut inbox: Inbox,
    mut clients: Query<(Entity, &NetworkId, Option<&mut ModAllowances>)>,
) {
    let Some(mut server) = server else {
        return;
    };
    let Some(endpoint) = server.get_endpoint_mut() else {
        return;
    };

    for (client, id, mut allowances) in &mut clients {
        let Some(connection) = endpoint.connection_mut(id.get()) else {
            continue;
        };

        for _ in 0..MESSAGES_PER_UPDATE {
            let Ok((channel, message)) = connection.dequeue_undispatched_bytes_from_peer() else {
                break;
            };
            let channel = usize::from(channel);
            if !inbox.insert(client, (channel, message), allowances.as_deref_mut()) {
                warn!("Disconnecting {client}: it sent something impossible on channel {channel}");
                commands.entity(client).try_despawn();
                break;
            }
        }
    }
}

fn receive_from_local(
    mut commands: Commands,
    mut inbox: Inbox,
    mut clients: Query<(Entity, &mut LocalClient, Option<&mut ModAllowances>)>,
) {
    for (client, mut end, mut allowances) in &mut clients {
        for _ in 0..MESSAGES_PER_UPDATE {
            let is_fine = match end.0.receive() {
                Ok(None) => break,
                Ok(Some(packet)) => inbox.insert(client, packet, allowances.as_deref_mut()),
                Err(Disconnected) => false,
            };
            if !is_fine {
                commands.entity(client).try_despawn();
                break;
            }
        }
    }
}

fn send_to_clients(
    mut commands: Commands,
    mut server: Option<ResMut<QuinnetServer>>,
    channels: Res<RepliconChannels>,
    mods: Res<ModMessages>,
    mut messages: ResMut<ServerMessages>,
    clients: Query<(Option<&LocalClient>, Option<&NetworkId>)>,
) {
    let mut failed: Vec<Entity> = Vec::new();
    for (client, channel, message) in messages.drain_sent() {
        // After a gap, the rest would make no sense.
        if failed.contains(&client) {
            continue;
        }

        let kind = channels.server_channels()[channel];
        let size = message.len();
        let result = match clients.get(client) {
            Ok(_) if !fits(kind, &message, MAX_SERVER_MESSAGE) => {
                if kind == Channel::Unreliable {
                    // Replicon tries again in every update.
                    error_once!(
                        "Not sending {size} bytes of changed components, as {DATAGRAM_SIZE} is the \
                         limit for an entity"
                    );
                    continue;
                }
                if let Some(name) = mods.server_message(channel) {
                    error!(
                        "Not sending a `{name}` of {size} bytes, as {MAX_SERVER_MESSAGE} is the limit"
                    );
                    continue;
                }
                error!(
                    "{size} bytes are too many for one message, as {MAX_SERVER_MESSAGE} is the limit"
                );
                Err("the message is too large".into())
            }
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
            && kind != Channel::Unreliable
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
