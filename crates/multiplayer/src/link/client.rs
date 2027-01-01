//! The client's side of its connection.

use std::net::SocketAddr;

use bevy::prelude::*;
use bevy_quinnet::{
    client::{
        ClientConnectionConfiguration, ClientConnectionConfigurationDefaultables, QuinnetClient,
        QuinnetClientPlugin, QuinnetConnectionError,
        certificate::CertificateVerificationMode,
        connection::{ClientAddrConfiguration, ConnectionFailedEvent, ConnectionState},
    },
    shared::{QuinnetSyncPreUpdate, peer_connection::RecvChannelsConfiguration},
};
use bevy_replicon::{client::ClientSystems, prelude::*};
use bytes::Bytes;

use super::{LocalEnd, Packet, channel_configs, transport};
use crate::{
    mods::ModMessages,
    protocol::{MAX_CLIENT_MESSAGE, MAX_SERVER_MESSAGE},
    replication::{CONFIRMATIONS, MUTATIONS, ReplicatedComponents},
};

/// Why a connection ended that worked before.
const LOST: &str = "Lost the connection to the server.";

pub(crate) fn plugin(app: &mut App) {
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
    mut quinnet: Option<ResMut<QuinnetClient>>,
    mut failures: MessageReader<ConnectionFailedEvent>,
    channels: Res<RepliconChannels>,
    components: Res<ReplicatedComponents>,
    mut messages: ResMut<ClientMessages>,
    state: Res<State<ClientState>>,
    mut next_state: ResMut<NextState<ClientState>>,
) {
    if link.closed.is_some() {
        return;
    }

    let is_safe = |channel, message: &Bytes| {
        channel < channels.server_channels().len() && components.is_safe(channel, message.clone())
    };

    // Comes after all others.
    let large_changes = channels.server_channels().len();
    loop {
        let next = match &mut link.end {
            ClientEnd::Local(end) => end.receive().map_err(|_| "The server stopped.".into()),
            ClientEnd::Quic => next_from_quic(quinnet.as_deref_mut(), &mut failures, large_changes),
        };
        match next {
            Ok(Some((channel, message))) if is_safe(channel, &message) => {
                messages.insert_received(channel, message);
            }
            Ok(Some(_)) => {
                link.closed = Some("The server sent something that makes no sense.".into());
                return;
            }
            Ok(None) => break,
            // The state stays as it is, until the last messages are read.
            Err(reason) => {
                link.closed = Some(reason);
                return;
            }
        }
    }

    let connecting = matches!(link.end, ClientEnd::Quic)
        && quinnet
            .and_then(|q| q.get_connection().map(|c| c.state()))
            .is_none_or(|state| state == ConnectionState::Connecting);
    let reached = match connecting {
        true => ClientState::Connecting,
        false => ClientState::Connected,
    };
    if *state.get() != reached {
        next_state.set(reached);
    }
}

/// The next message that arrived over the network, if any, or why the connection ended. That comes
/// after the last message, as it may say why. Replicon doesn't know of the channel for
/// `large_changes`, so what comes from there gets its usual one.
fn next_from_quic(
    quinnet: Option<&mut QuinnetClient>,
    failures: &mut MessageReader<ConnectionFailedEvent>,
    large_changes: usize,
) -> Result<Option<Packet>, String> {
    let Some(connection) = quinnet.and_then(|q| q.get_connection_mut()) else {
        return Ok(None);
    };
    if let Ok((channel, message)) = connection.dequeue_undispatched_bytes_from_peer() {
        let channel = match usize::from(channel) {
            channel if channel == large_changes => MUTATIONS,
            channel => channel,
        };
        return Ok(Some((channel, message)));
    }
    if connection.state() != ConnectionState::Disconnected {
        return Ok(None);
    }

    use QuinnetConnectionError::QuicConnectionError;
    Err(match failures.read().last().map(|failure| &failure.err) {
        None => LOST.into(),
        Some(QuicConnectionError(quinn::ConnectionError::TimedOut)) => {
            "Couldn't connect: the server didn't answer.".into()
        }
        Some(error) => format!("Couldn't connect: {error}."),
    })
}

fn send_to_server(
    mut link: ResMut<ClientLink>,
    mut quinnet: Option<ResMut<QuinnetClient>>,
    channels: Res<RepliconChannels>,
    mods: Res<ModMessages>,
    mut messages: ResMut<ClientMessages>,
) {
    let mut send = |channel: usize, message: Bytes| match &link.end {
        ClientEnd::Local(end) => end.send(channel, message).is_ok(),
        ClientEnd::Quic => quinnet
            .as_mut()
            .and_then(|q| q.get_connection_mut())
            .is_some_and(|c| c.send_payload_on(channel as u8, message).is_ok()),
    };

    let mut failed = false;
    for (channel, mut message) in messages.drain_sent() {
        // After a freeze there can be many confirmations. Each takes two bytes, so none is split.
        while channel == CONFIRMATIONS && message.len() > MAX_CLIENT_MESSAGE {
            failed |= !send(channel, message.split_to(MAX_CLIENT_MESSAGE));
        }

        if message.len() > MAX_CLIENT_MESSAGE {
            let name = mods.client_message(channel).unwrap_or("message");
            let size = message.len();
            error!("Not sending a `{name}` of {size} bytes, as {MAX_CLIENT_MESSAGE} is the limit");
            continue;
        }
        let sent = send(channel, message);
        failed |= !sent && channels.client_channels()[channel] != Channel::Unreliable;
    }
    if failed && link.closed.is_none() {
        link.closed = Some(LOST.into());
    }
}
