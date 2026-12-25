//! What Nice Voxels is made of. To add a mod, depend on it in `Cargo.toml` and list it here.

use bevy::prelude::*;
use nice_voxels_modding::ModdingPlugin;

/// Every mod. The game and the server both add it, so that they always have the same ones.
pub fn plugin(app: &mut App) {
    app.add_plugins((
        ModdingPlugin {
            default_generator: "base:hills",
        },
        nice_voxels_base::blocks::plugin,
        nice_voxels_base::terrain::plugin,
    ));
}
