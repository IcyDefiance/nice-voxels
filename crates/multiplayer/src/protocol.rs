//! What clients and servers send each other, and the limits on it.

use std::fmt;

use bevy::prelude::*;
use bevy_replicon::prelude::*;
use bevy_replicon::shared::protocol::ProtocolHash;
use nice_voxels_world::{ChunkDiff, ChunkPos, EditCommand, TERRAIN_FINGERPRINT, WORLD_LIMIT};
use serde::{Deserialize, Serialize};

/// Change this when messages or their meaning change, so that old clients are refused.
pub const PROTOCOL_VERSION: u32 = 2;
/// The port a server listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 24_250;
/// The width of a voxel in metres. Positions of players are in metres, and of voxels in voxels.
pub const VOXEL_SIZE: f32 = 0.25;

/// The largest message a server accepts, in bytes.
pub const MAX_CLIENT_MESSAGE: usize = 1024;
/// The largest message a client accepts, in bytes. A single chunk's differences take at most about
/// 715 kB: three bytes for each voxel.
pub const MAX_SERVER_MESSAGE: usize = 1024 * 1024;
/// The most edited chunks a client accepts when joining.
pub const MAX_JOIN_CHUNKS: u32 = 1 << 20;
/// The most relief a client accepts, in metres.
pub const MAX_RELIEF: f32 = 2000.0;

/// Registers everything that can be sent. Clients and servers must both call it.
///
/// `Hello` and `Goodbye` must stay first and keep their first fields, so that different versions
/// understand each other well enough to say what's wrong.
pub(crate) fn register(app: &mut App) {
    app.add_client_message::<Hello>(Channel::Ordered)
        .add_server_message::<Goodbye>(Channel::Ordered)
        .make_message_independent::<Goodbye>()
        .add_client_message::<EditMessage>(Channel::Ordered)
        .add_client_message::<JoinProgress>(Channel::Ordered)
        .add_client_message::<PoseMessage>(Channel::Unreliable)
        .add_server_message::<WorldMessage>(Channel::Ordered)
        // Otherwise replicon could hold a message back until entities it knows of have arrived.
        .make_message_independent::<WorldMessage>()
        .replicate::<Player>()
        .replicate::<PlayerPose>();
}

/// The first message a client sends.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`PROTOCOL_VERSION`].
    pub version: u32,
    /// [`TERRAIN_FINGERPRINT`].
    pub terrain: u64,
    /// Covers the types registered with replicon, and their order.
    pub replicon: ProtocolHash,
}

impl Hello {
    /// This program's own.
    pub fn new(replicon: ProtocolHash) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            terrain: TERRAIN_FINGERPRINT,
            replicon,
        }
    }

    /// Why a server that expects `self` must refuse `client`, if it must.
    pub fn mismatch(&self, client: &Hello) -> Option<Goodbye> {
        if client.version != self.version || client.replicon != self.replicon {
            Some(Goodbye::DifferentVersion)
        } else if client.terrain != self.terrain {
            Some(Goodbye::DifferentTerrain)
        } else {
            None
        }
    }
}

/// Why the server is about to disconnect a client.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Goodbye {
    DifferentVersion,
    DifferentTerrain,
    Full,
    Closing,
}

impl fmt::Display for Goodbye {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Goodbye::DifferentVersion => "The server runs a different version of the game.",
            Goodbye::DifferentTerrain => {
                "The server generates different terrain, so it must be another version of the game."
            }
            Goodbye::Full => "The server is full.",
            Goodbye::Closing => "The server was closed.",
        })
    }
}

/// Identifies a player for as long as the server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlayerId(pub u32);

/// A player in the world. The server has one for each client that joined, and replicates them.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player(pub PlayerId);

/// Where a player's eye is, in metres, and where they look.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerPose {
    pub eye: Vec3,
    pub yaw: f32,
    pub pitch: f32,
}

impl PlayerPose {
    /// Whether it's a real place in the world.
    pub fn is_valid(&self) -> bool {
        let limit = WORLD_LIMIT as f32 * VOXEL_SIZE;
        self.eye.is_finite()
            && self.eye.abs().max_element() <= limit
            && self.yaw.is_finite()
            && self.pitch.is_finite()
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }
}

/// Where the client's own player is. Only the latest matters, so it's sent unreliably.
#[derive(Message, Clone, Copy, Debug, Serialize, Deserialize)]
pub struct PoseMessage(pub PlayerPose);

/// A client asks for an edit. The answer is a [`WorldMessage::Edit`] or
/// [`WorldMessage::EditRefused`] with the same `id`.
#[derive(Message, Clone, Copy, Debug, Serialize, Deserialize)]
pub struct EditMessage {
    /// Counts up for each client.
    pub id: u32,
    /// Where the player's eye was, in metres, for the server to check their reach.
    pub eye: Vec3,
    pub command: EditCommand,
}

/// A joining client has received this many [`WorldMessage::Chunks`], so the server may send more.
#[derive(Message, Clone, Copy, Debug, Serialize, Deserialize)]
pub struct JoinProgress {
    pub batches: u32,
}

/// Everything about the world.
///
/// It's a single type because replicon gives each type a channel of its own, and only keeps the
/// order within a channel.
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
pub enum WorldMessage {
    /// Accepts a client. Its edits so far follow in `Chunks`.
    Start {
        /// The client's own player.
        player: PlayerId,
        seed: u64,
        relief: f32,
        /// Where the player was when they last played, if the server knows.
        start: Option<PlayerPose>,
        /// How many chunks follow.
        chunks: u32,
        /// The number of the first `Edit` that isn't already in the chunks.
        next_edit: u64,
    },
    /// Some of the edited full-detail chunks. `Edit`s may come between them.
    Chunks(Vec<(ChunkPos, ChunkDiff)>),
    /// An edit was applied.
    Edit {
        /// Counts every edit in the world, so that a client notices if it misses one.
        number: u64,
        by: PlayerId,
        /// From the [`EditMessage`].
        id: u32,
        command: EditCommand,
    },
    /// The client's edit was refused, or changed nothing.
    EditRefused { id: u32 },
}
