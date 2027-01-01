//! Carries replicon's messages between client and server: over QUIC with `bevy_quinnet`, or
//! through memory when both are in the same process.
//!
//! # Who does what
//!
//! Sending something takes several parts, and each hands its result to the next:
//!
//! 1. **The game and its mods** change a component, or write a message.
//! 2. **Replicon** notices, and builds finished messages for each client. It doesn't send anything
//!    itself, so that games can choose how to connect.
//! 3. **This module** passes them on, and checks sizes and what comes in from outside.
//! 4. **Quinnet** connects Bevy to QUIC.
//! 5. **QUIC** encrypts, puts messages into packets, and slows down when the connection is slow.
//!
//! The other side does the same in reverse.
//!
//! # Channels
//!
//! Data travels in packets of about 1200 bytes, and some get lost. Each type of message has a
//! channel, which deals with that in one of two ways:
//!
//! - **Reliable:** QUIC sends lost parts again, so everything arrives, and in order. But what comes
//!   after a lost part on the same channel has to wait for it. Nearly all channels are like this.
//! - **Unreliable:** what's lost stays lost, and nothing waits. A message has to fit in one packet.
//!   Only replicon's changes of components use it. It suits them, as a newer value soon follows.
//!
//! Each direction has its own channels, numbered from 0. These go from a client to the server, and
//! are all reliable:
//!
//! | Channel | Carries |
//! | --- | --- |
//! | 0 | Confirmations of new values of components |
//! | 1 | [`Hello`](crate::protocol::Hello) |
//! | 2 | [`ActionMessage`](crate::protocol::ActionMessage) |
//! | 3 | [`JoinProgress`](crate::protocol::JoinProgress) |
//! | 4 and up | One for each type of message that mods [register](crate::mods::NetworkExt::register_client_message) |
//!
//! And these from the server to a client:
//!
//! | Channel | Carries | Delivery |
//! | --- | --- | --- |
//! | 0 | Entities that appear or disappear, and components that are added or removed | reliable |
//! | 1 | New values of components | unreliable |
//! | 2 | [`Goodbye`](crate::protocol::Goodbye) | reliable |
//! | 3 | [`WorldMessage`](crate::protocol::WorldMessage) | reliable |
//! | 4 and up | One for each type of message that mods [register] | reliable |
//! | The last | New values of components that are too large for channel 1 | reliable |
//!
//! All components share channels 0 and 1, also those of mods. Replicon doesn't know about the last
//! channel, which only exists over QUIC: the client's side of this module hands what arrives there to
//! replicon as if it came from channel 1. The next section says why it's needed.
//!
//! [register]: crate::mods::NetworkExt::register_server_message
//!
//! # Changes of components
//!
//! Replicon sends each change again in every update, until the client confirms that it arrived. So
//! a lost one does no harm.
//!
//! But a change can be too large for a packet, and then an unreliable channel never delivers it.
//! Replicon always sends whole components: if one item moves in a big chest, that's the contents of
//! the whole chest. All components of an entity that the client hasn't confirmed yet go together, so
//! several medium ones can be too large as well.
//!
//! So large changes go over a reliable channel of their own. There every copy arrives, even when
//! it's outdated, and on a slow connection they'd pile up. That's why the server waits until the
//! client has confirmed the last large change before it sends the next:
//!
//! ```text
//! update 1: machine (large) -> sent         player at 10 -> sent
//! update 2: machine (large) -> held back    player at 11 -> sent
//! update 3: machine (large) -> held back    player at 12 -> sent
//!           the client confirms the machine from update 1
//! update 4: machine (large) -> sent         player at 13 -> sent
//! ```
//!
//! Small changes don't wait. For that, each entity has to be in a message of its own, as a message
//! can only be sent or held back as a whole.
//!
//! Through memory nothing gets lost or piles up, so all changes are sent right away. The limits on
//! sizes are the same, so that a mod which works alone also works with others.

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

/// The number of the channel for large changes of components, which comes after all of replicon's.
/// The same on both sides, as they have the same mods.
fn large_changes_channel(channels: &RepliconChannels) -> usize {
    channels.server_channels().len()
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
