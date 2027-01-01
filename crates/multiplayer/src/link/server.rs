//! The server's side of its connections.

use std::{error::Error, net::SocketAddr, time::Duration};

use bevy::{ecs::system::SystemParam, platform::collections::HashMap, prelude::*};
use bevy_quinnet::{
    server::{
        ConnectionEvent, ConnectionLostEvent, EndpointAddrConfiguration, QuinnetServer,
        QuinnetServerPlugin, ServerEndpointConfiguration, ServerEndpointConfigurationDefaultables,
        certificate::CertificateRetrievalMode, endpoint::Endpoint,
    },
    shared::{
        QuinnetSyncPreUpdate, channels::ChannelConfig, peer_connection::RecvChannelsConfiguration,
    },
};
use bevy_replicon::{
    prelude::*,
    server::ServerSystems,
    shared::backend::connected_client::{NetworkId, NetworkIdMap},
};

use bytes::Bytes;

use super::{Disconnected, LocalEnd, Packet, TIMEOUT, channel_configs, transport};
use crate::{
    mods::{ModAllowances, ModMessages},
    protocol::{MAX_CLIENT_MESSAGE, MAX_SERVER_MESSAGE},
    replication::{CONFIRMATIONS, MUTATIONS, MutationId},
};

/// Messages taken from each client per update. The rest wait, which slows the client down.
const MESSAGES_PER_UPDATE: usize = 256;
/// The most bytes that a client is sent on a channel in one update. Quinnet fails when 16 MiB wait
/// to be sent on a channel. The limit is the same through memory, so that mods notice it when playing
/// alone.
const MAX_SENT_PER_UPDATE: usize = 8 * 1024 * 1024;
/// Replicon splits unreliable messages at this size, but not what changed on one entity. Larger ones
/// are lost without an error where the network only carries packets of 1200 bytes, the least that
/// QUIC needs: up to 39 of those are for QUIC and quinnet.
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

    let mut send_channels_cfg = channel_configs(
        world.resource::<RepliconChannels>().server_channels(),
        MAX_SERVER_MESSAGE,
    );
    // For large changes of components, after all of replicon's channels.
    send_channels_cfg.add(ChannelConfig::OrderedReliable {
        max_frame_size: MAX_SERVER_MESSAGE,
    });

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
        commands.spawn((client, NetworkId::new(event.id), LargeChanges::default()));
    }

    for event in lost.read() {
        if let Some(&client) = ids.get(&NetworkId::new(event.id)) {
            commands.entity(client).try_despawn();
        }
    }
}

/// Changes of components that are too large for one packet, on their way to a client over QUIC.
///
/// Replicon sends changes again in every update until they're confirmed, and doesn't mind if some
/// get lost. Large ones go over a reliable channel, where they would pile up on a slow connection.
/// So the next ones are only sent once the last are confirmed.
#[derive(Component, Default)]
struct LargeChanges {
    /// The last one, and when it was sent, as the time since the app started.
    last: Option<(MutationId, Duration)>,
}

impl LargeChanges {
    /// Whether another one may be sent. Several can be in the same update.
    fn may_send(&self, now: Duration) -> bool {
        // Replicon forgets those that take too long, and may not confirm them.
        self.last
            .is_none_or(|(_, sent)| sent == now || now.saturating_sub(sent) > TIMEOUT)
    }

    fn confirm(&mut self, confirmations: &Bytes) {
        if self.last.is_some_and(|(id, _)| id.is_in(confirmations)) {
            self.last = None;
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
        let known = channel < self.channels.client_channels().len();
        if !known || message.len() > MAX_CLIENT_MESSAGE {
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
    mut clients: Query<(
        Entity,
        &NetworkId,
        &mut LargeChanges,
        Option<&mut ModAllowances>,
    )>,
) {
    let Some(mut server) = server else {
        return;
    };
    let Some(endpoint) = server.get_endpoint_mut() else {
        return;
    };

    for (client, id, mut large_changes, mut allowances) in &mut clients {
        let Some(connection) = endpoint.connection_mut(id.get()) else {
            continue;
        };

        for _ in 0..MESSAGES_PER_UPDATE {
            let Ok((channel, message)) = connection.dequeue_undispatched_bytes_from_peer() else {
                break;
            };
            let channel = usize::from(channel);
            if channel == CONFIRMATIONS {
                large_changes.confirm(&message);
            }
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
    time: Res<Time<Real>>,
    mut server: Option<ResMut<QuinnetServer>>,
    channels: Res<RepliconChannels>,
    mods: Res<ModMessages>,
    mut messages: ResMut<ServerMessages>,
    mut clients: Query<(
        Option<&LocalClient>,
        Option<(&NetworkId, &mut LargeChanges)>,
    )>,
) {
    let now = time.elapsed();
    let mut failed: Vec<Entity> = Vec::new();
    // How many bytes each client was sent on each channel.
    let mut sent: HashMap<(Entity, usize), usize> = HashMap::default();
    for (client, channel, message) in messages.drain_sent() {
        // After a gap, the rest would make no sense.
        if failed.contains(&client) {
            continue;
        }

        let sent = sent.entry((client, channel)).or_default();
        if channel == MUTATIONS && *sent > MAX_SENT_PER_UPDATE - MAX_SERVER_MESSAGE {
            // Replicon sends the rest again in the next update.
            continue;
        }
        if let Err(error) = check_size(&message, sent) {
            if let Some(name) = mods.server_message(channel) {
                error!("Not sending a `{name}` message: {error}");
            } else {
                error!("Disconnecting {client}, can't send what it needs: {error}");
                failed.push(client);
                commands.entity(client).try_despawn();
            }
            continue;
        }

        let result = match clients.get_mut(client) {
            Ok((Some(end), _)) => end.0.send(channel, message).map_err(|_| "it left".into()),
            Ok((_, Some((id, mut large_changes)))) => {
                match server.as_mut().and_then(|s| s.get_endpoint_mut()) {
                    Some(endpoint) => {
                        let packet = (channel, message);
                        send_over_quic(endpoint, id, &mut large_changes, &channels, now, packet)
                    }
                    None => Err("the server stopped listening".into()),
                }
            }
            _ => continue,
        };
        if let Err(error) = result {
            info!("Disconnecting {client}, couldn't send to it: {error}");
            failed.push(client);
            commands.entity(client).try_despawn();
        }
    }
}

/// Sends a message from replicon. Fails if that leaves a gap that replicon doesn't expect.
fn send_over_quic(
    endpoint: &mut Endpoint,
    client: &NetworkId,
    large_changes: &mut LargeChanges,
    channels: &RepliconChannels,
    now: Duration,
    (channel, message): Packet,
) -> Result<(), String> {
    let unreliable = channels.server_channels()[channel] == Channel::Unreliable;
    if unreliable && message.len() <= DATAGRAM_SIZE {
        // It may get lost anyway.
        let _ = endpoint.send_payload_on(client.get(), channel as u8, message);
        return Ok(());
    }

    let mut channel = channel;
    if unreliable {
        if !large_changes.may_send(now) {
            return Ok(());
        }
        large_changes.last = MutationId::of(&message).map(|id| (id, now));
        channel = channels.server_channels().len();
    }
    endpoint
        .send_payload_on(client.get(), channel as u8, message)
        .map_err(|e| e.to_string())
}

/// Checks the limits for a message, where `sent` is what its client was sent before on its channel in
/// this update, and adds it to that.
fn check_size(message: &Bytes, sent: &mut usize) -> Result<(), String> {
    let size = message.len();
    if size > MAX_SERVER_MESSAGE {
        return Err(format!(
            "it has {size} bytes, but {MAX_SERVER_MESSAGE} is the limit"
        ));
    }

    *sent += size;
    if *sent > MAX_SENT_PER_UPDATE {
        return Err(format!(
            "there are more than {MAX_SENT_PER_UPDATE} bytes of its type in one update"
        ));
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_changes_wait_for_the_last_ones() {
        let second = Duration::from_secs(1);
        let id = MutationId::of(&Bytes::from_static(&[4, 7, 1, 0])).unwrap();
        let mut changes = LargeChanges::default();
        assert!(changes.may_send(second));

        changes.last = Some((id, second));
        assert!(changes.may_send(second));
        assert!(!changes.may_send(2 * second));
        assert!(changes.may_send(2 * second + TIMEOUT));

        // 7 and 1 are there, but in different ones.
        changes.confirm(&Bytes::from_static(&[0, 7, 1, 0]));
        assert!(!changes.may_send(2 * second));
        changes.confirm(&Bytes::from_static(&[0, 0, 7, 1]));
        assert!(changes.may_send(2 * second));
    }
}
