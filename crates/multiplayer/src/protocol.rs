//! What clients and servers send each other, and the limits on it.

use crate::replication::replicate;
use bevy::{math::DVec3, prelude::*};
use bevy_replicon::prelude::*;
use bevy_replicon::shared::protocol::ProtocolHash;
use nice_voxels_modding::Game;
use nice_voxels_world::{
    ChunkDiff, ChunkPos, EditCommand,
    player::{Body, PlayerInput, PlayerState, eye_height},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Change this when messages or their meaning change, so that old clients are refused.
pub const PROTOCOL_VERSION: u32 = 7;
/// The port a server listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 24_250;

/// The largest message a server accepts, in bytes.
pub const MAX_CLIENT_MESSAGE: usize = 1024;
/// The most ticks in one [`ActionMessage::Move`].
pub const MAX_TICKS_PER_MOVE: usize = 30;
/// The largest message a client accepts, in bytes. A single chunk's differences take at most about
/// 953 kB: four bytes for each voxel.
pub const MAX_SERVER_MESSAGE: usize = 1024 * 1024;
/// The most full-detail chunks that can be edited in a world. Each takes about 60 kB of memory,
/// however little changed in it, so together they take up to 4 GB, plus the coarser ones.
///
/// That's 4 km by 4 km of ground where every chunk is edited. When a world is full, the server only
/// accepts edits in chunks that are edited already, or nobody could join it any more.
pub const MAX_EDITED_CHUNKS: usize = 1 << 16;
/// The most relief a world can have, in metres.
pub const MAX_RELIEF: f32 = 2000.0;

/// Registers everything that can be sent. Clients and servers must both call it.
///
/// `Hello` and `Goodbye` must stay first and never change their layout, so that different versions
/// understand each other well enough to say what's wrong.
pub(crate) fn register(app: &mut App) {
    app.add_client_message::<Hello>(Channel::Ordered)
        .add_server_message::<Goodbye>(Channel::Ordered)
        .make_message_independent::<Goodbye>()
        .add_client_message::<ActionMessage>(Channel::Ordered)
        .add_client_message::<JoinProgress>(Channel::Ordered)
        .add_server_message::<WorldMessage>(Channel::Ordered)
        // Otherwise replicon could hold a message back until entities it knows of have arrived.
        .make_message_independent::<WorldMessage>();

    replicate::<Player>(app);
    replicate::<PlayerPose>(app);
}

/// The first message a client sends.
#[derive(Message, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// [`PROTOCOL_VERSION`].
    pub protocol: u32,
    /// The name and version of the [`Game`].
    pub game: String,
    pub version: String,
    /// Covers the types registered with replicon, and their order.
    pub replicon: ProtocolHash,
}

impl Hello {
    /// This program's own.
    pub fn new(game: &Game, replicon: ProtocolHash) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            game: game.name.into(),
            version: game.version.into(),
            replicon,
        }
    }

    /// Why a server that expects `self` must refuse `client`, if it must.
    pub fn mismatch(&self, client: &Hello) -> Option<Goodbye> {
        if client.game != self.game {
            Some(Goodbye::DifferentGame)
        } else if client != self {
            Some(Goodbye::DifferentVersion)
        } else {
            None
        }
    }
}

/// Why the server is about to disconnect a client. New reasons go at the end.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
pub enum Goodbye {
    #[error("This client is not the same version as the server.")]
    DifferentVersion,
    #[error("This client wasn't made for this server.")]
    DifferentGame,
    #[error("The server is full.")]
    Full,
    #[error("The server was closed.")]
    Closing,
}

/// Identifies a player for as long as the server runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlayerId(pub u32);

/// A player in the world. The server has one for each client that joined, and replicates them.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player(pub PlayerId);

/// Where a player is and where they look. The server works it out from their [`ActionMessage`]s.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerPose {
    /// The middle of the body's underside, in metres.
    pub feet: DVec3,
    pub yaw: f32,
    pub pitch: f32,
    pub crouching: bool,
    pub flying: bool,
}

impl PlayerPose {
    pub fn new(state: &PlayerState, yaw: f32, pitch: f32) -> Self {
        Self {
            feet: state.feet,
            yaw,
            pitch,
            crouching: state.crouching,
            flying: state.flying,
        }
    }

    /// Whether it's a real place in the world.
    pub fn is_valid(&self) -> bool {
        PlayerState::at(self.feet).is_valid() && self.yaw.is_finite() && self.pitch.is_finite()
    }

    pub fn eye(&self) -> DVec3 {
        self.feet + DVec3::Y * eye_height(self.crouching)
    }

    /// The space nobody may place voxels in. Players who fly don't take up any.
    pub fn body(&self) -> Option<Body> {
        (!self.flying).then(|| Body::new(self.feet, self.crouching))
    }
}

/// The player's next ticks. The server repeats them to work out where the player is.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MoveMessage {
    /// From one to [`MAX_TICKS_PER_MOVE`].
    pub ticks: Vec<PlayerInput>,
    pub yaw: f32,
    pub pitch: f32,
    /// Where this took the player on the client. If the server gets somewhere else, it sends a
    /// [`WorldMessage::Correction`].
    pub feet: DVec3,
    /// How many corrections the client had received before. The server doesn't correct moves made
    /// before its last correction arrived.
    pub corrections: u32,
}

/// What a player does. It's a single type to keep the order: the server has to know where the
/// player was at each edit.
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
pub enum ActionMessage {
    Move(MoveMessage),
    /// Asks for an edit. The answer is a [`WorldMessage::Edit`] or
    /// [`WorldMessage::EditRefused`] with the same `id`, which counts up for each client.
    Edit {
        id: u32,
        command: EditCommand,
    },
}

/// A joining client has received this many [`WorldMessage::Chunks`], so the server may send more.
#[derive(Message, Clone, Copy, Debug, Serialize, Deserialize)]
pub struct JoinProgress {
    pub batches: u32,
}

/// What a client needs to know when it joins a world.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldStart {
    /// The client's own player.
    pub player: PlayerId,
    pub seed: u64,
    pub relief: f32,
    /// The id and [`fingerprint`](nice_voxels_world::Generator::fingerprint) of the world's
    /// generator, as clients generate the terrain themselves.
    pub generator: String,
    pub fingerprint: u64,
    /// The [`fingerprint`](nice_voxels_world::MaterialRegistry::fingerprint) of the server's
    /// materials. The client must have the same, as voxels only hold their numbers.
    pub materials: u64,
    /// Where the player starts.
    pub start: PlayerPose,
    /// Whether players may fly.
    pub flying: bool,
    /// How many chunks follow in [`WorldMessage::Chunks`].
    pub chunks: u32,
    /// The number of the first [`WorldMessage::Edit`] that isn't already in the chunks.
    pub next_edit: u64,
}

/// What the server says about the world, and about the client's own player.
///
/// It's a single type because replicon gives each type a channel of its own, and only keeps the
/// order within a channel.
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
pub enum WorldMessage {
    /// Accepts a client. Its edits so far follow in `Chunks`.
    Start(WorldStart),
    /// Some of the edited full-detail chunks. `Edit`s may come between them.
    Chunks(Vec<(ChunkPos, ChunkDiff)>),
    /// An edit was applied.
    Edit {
        /// Counts every edit in the world, so that a client notices if it misses one.
        number: u64,
        by: PlayerId,
        /// From the [`ActionMessage::Edit`].
        id: u32,
        command: EditCommand,
    },
    /// The client's edit was refused, or changed nothing.
    EditRefused { id: u32 },
    /// The player isn't where the client thought.
    Correction {
        /// How many of the client's ticks the server has handled.
        ticks: u64,
        /// How the player was after those.
        state: PlayerState,
    },
}

#[cfg(test)]
mod tests {
    use nice_voxels_world::player::WalkInput;

    use super::*;

    /// If this fails, older versions can't be told any more why they are refused.
    #[test]
    fn hello_and_goodbye_keep_their_layout() {
        let hello = Hello {
            protocol: 5,
            game: "Nice".into(),
            version: "1.2".into(),
            replicon: postcard::from_bytes(&[7]).unwrap(),
        };
        let bytes = postcard::to_stdvec(&hello).unwrap();
        assert_eq!(bytes, b"\x05\x04Nice\x031.2\x07");

        let goodbyes = [
            Goodbye::DifferentVersion,
            Goodbye::DifferentGame,
            Goodbye::Full,
            Goodbye::Closing,
        ];
        assert_eq!(postcard::to_stdvec(&goodbyes).unwrap(), [0, 1, 2, 3]);
    }

    #[test]
    fn the_longest_move_fits_in_a_message() {
        let longest = |input| {
            let action = ActionMessage::Move(MoveMessage {
                ticks: vec![input; MAX_TICKS_PER_MOVE],
                yaw: 1.0,
                pitch: 1.0,
                feet: DVec3::ONE,
                corrections: u32::MAX,
            });
            postcard::to_stdvec(&action).unwrap().len()
        };
        let walk = longest(PlayerInput::Walk(WalkInput::default()));
        let fly = longest(PlayerInput::Fly(Vec3::ONE));
        assert!(walk.max(fly) <= MAX_CLIENT_MESSAGE, "{walk}, {fly}");
    }
}
