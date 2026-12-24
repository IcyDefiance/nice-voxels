//! The game's menus and transitions between them.

mod credits;
mod join;
mod main;
mod pause;
mod settings;
mod worlds;

use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.init_state::<Menu>();

    app.add_plugins((
        credits::plugin,
        join::plugin,
        main::plugin,
        settings::plugin,
        pause::plugin,
        worlds::plugin,
    ));
}

#[derive(States, Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum Menu {
    #[default]
    None,
    Main,
    Worlds,
    NewWorld,
    DeleteWorld,
    Join,
    Credits,
    Settings,
    Pause,
}
