//! What Nice Voxels is made of. To add a mod, depend on it in `Cargo.toml` and list it here.
//!
//! Raise the version in `Cargo.toml` with every release that changes any mod. Clients and servers only
//! play together if it's the same.

use bevy::prelude::*;
use nice_voxels_modding::{Game, ModdingPlugin};

/// Every mod. The game and the server both add it, so that they always have the same ones.
pub fn plugin(app: &mut App) {
    app.add_plugins((
        ModdingPlugin {
            game: Game {
                name: "Nice Voxels",
                version: env!("CARGO_PKG_VERSION"),
            },
            default_generator: nice_voxels_base::terrain::HILLS,
        },
        nice_voxels_base::blocks::plugin,
        nice_voxels_base::terrain::plugin,
    ));
}
