//! Carries replicon's messages between client and server: over QUIC with `bevy_quinnet`, or
//! through memory when both are in the same process.
//!
//! This replaces the `bevy_replicon_quinnet` crate, which has no way to connect through memory, and
//! which (in 0.23) hands channel numbers from the network to replicon unchecked. Replicon panics if
//! there's no such channel, so any client could stop the server.

use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::Duration,
};

use bevy::platform::cell::SyncCell;
use bevy_quinnet::shared::channels::{ChannelConfig, MAX_CHANNEL_COUNT, SendChannelsConfiguration};
use bevy_replicon::prelude::*;
use bytes::Bytes;

pub(crate) mod client;
pub(crate) mod server;

/// How long a peer may stay silent before the connection counts as lost.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// How often to send something when there's nothing to say, so that the connection isn't lost.
const KEEP_ALIVE: Duration = Duration::from_secs(2);
/// The most bytes a peer may have sent that nobody has read yet. By default there's no limit for a
/// whole connection, so a bad client could fill the server's memory.
const MAX_UNREAD: u32 = 4 * 1024 * 1024;

/// The most bytes in an unreliable message. Larger ones are lost without an error where the network
/// only carries packets of 1200 bytes, the least that QUIC needs: up to 39 of those are for QUIC and
/// quinnet. Replicon starts a new message before that, but can't split what changed on one entity.
const DATAGRAM_SIZE: usize = 1150;

/// A channel number and a message.
type Packet = (usize, Bytes);

/// The other end of a [`LocalEnd`] is gone.
#[derive(Debug)]
pub struct Disconnected;

/// One end of a connection through memory. Dropping it disconnects.
pub struct LocalEnd {
    send: Sender<Packet>,
    receive: SyncCell<Receiver<Packet>>,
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

/// How to send on each of replicon's channels.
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

/// Whether a message fits its channel. QUIC would disconnect, or lose the message if it's unreliable.
/// It's checked before sending through memory too, so that mods notice it when playing alone.
fn fits(channel: Channel, message: &Bytes, max_frame_size: usize) -> bool {
    let limit = match channel {
        Channel::Unreliable => DATAGRAM_SIZE,
        Channel::Unordered | Channel::Ordered => max_frame_size,
    };
    message.len() <= limit
}

/// The settings of a connection, for both sides.
fn transport() -> Arc<quinn::TransportConfig> {
    let timeout = quinn::IdleTimeout::try_from(TIMEOUT).expect("the timeout is short enough");

    let mut config = quinn::TransportConfig::default();
    config.keep_alive_interval(Some(KEEP_ALIVE));
    config.max_idle_timeout(Some(timeout));
    config.receive_window(MAX_UNREAD.into());
    // Each channel keeps a stream open. By default only 100 are allowed, and the rest never open.
    config.max_concurrent_uni_streams((MAX_CHANNEL_COUNT as u32).into());
    Arc::new(config)
}
