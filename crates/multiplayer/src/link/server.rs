//! The server's side of its connections.

use std::{error::Error, net::SocketAddr};

use bevy::prelude::*;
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

use super::{Disconnected, LocalEnd, channel_configs, transport};
use crate::{
    mods::{ModAllowances, ModMessages},
    protocol::{MAX_CLIENT_MESSAGE, MAX_SERVER_MESSAGE},
};

/// Messages taken from each client per update. The rest wait, which slows the client down.
const MESSAGES_PER_UPDATE: usize = 256;
/// Replicon splits unreliable messages at this size. Larger ones are lost without an error where the
/// network only carries packets of 1200 bytes, the least that QUIC needs: up to 39 of those are for
/// QUIC and quinnet.
const DATAGRAM_SIZE: usize = 1150;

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

fn receive_from_quic(
    mut commands: Commands,
    server: Option<ResMut<QuinnetServer>>,
    channels: Res<RepliconChannels>,
    mods: Res<ModMessages>,
    mut messages: ResMut<ServerMessages>,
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
            if channel >= channels.client_channels().len() {
                warn!("Disconnecting {client}: it used channel {channel}, which doesn't exist");
                commands.entity(client).try_despawn();
                break;
            }
            if mods.accepts(channel, allowances.as_deref_mut()) {
                messages.insert_received(client, channel, message);
            }
        }
    }
}

fn receive_from_local(
    mut commands: Commands,
    channels: Res<RepliconChannels>,
    mods: Res<ModMessages>,
    mut messages: ResMut<ServerMessages>,
    mut clients: Query<(Entity, &mut LocalClient, Option<&mut ModAllowances>)>,
) {
    for (client, mut end, mut allowances) in &mut clients {
        for _ in 0..MESSAGES_PER_UPDATE {
            match end.0.receive() {
                Ok(Some((channel, message))) if channel < channels.client_channels().len() => {
                    if mods.accepts(channel, allowances.as_deref_mut()) {
                        messages.insert_received(client, channel, message);
                    }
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
