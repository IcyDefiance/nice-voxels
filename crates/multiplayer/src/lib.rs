//! Multiplayer for Nice Voxels: a server that owns the world, and the client's side of it.
//!
//! Nothing here draws anything. The [`server`] is a Bevy app without graphics. It runs on a thread
//! inside the game for single-player and hosting, or by itself in the `nice-voxels-server` crate. The game
//! adds the [`client`] plugin, which keeps a copy of the world and shows the player's own edits
//! before the server confirms them.
//!
//! Players are replicated with `bevy_replicon`. The world isn't made of entities, so it's sent as
//! [`protocol::WorldMessage`]s. Both travel over QUIC, or through memory to a server in the same
//! process; see [`link`]. Mods can add messages and components of their own; see [`mods`].
//! [`movement`] runs on both sides, and [`save`] keeps the server's world on disk.

mod allowance;
pub mod client;
pub mod link;
pub mod mods;
pub mod movement;
mod prediction;
pub mod protocol;
mod replication;
pub mod save;
pub mod server;
pub mod signals;
