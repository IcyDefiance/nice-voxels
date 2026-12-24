//! Shown while connecting to a server and loading assets.

use bevy::prelude::*;
use nice_voxels_multiplayer::client::SimWorld;

use crate::{asset_tracking::ResourceHandles, screens::Screen, session::Status, theme::prelude::*};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Loading), spawn_loading_screen);

    app.add_systems(
        Update,
        enter_gameplay_screen.run_if(
            in_state(Screen::Loading)
                .and_then(resource_exists::<SimWorld>)
                .and_then(all_assets_loaded),
        ),
    );
}

fn spawn_loading_screen(mut commands: Commands, status: Res<Status>) {
    let status = status.0.clone();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Loading Screen")
        DespawnOnExit<Screen>(Screen::Loading)
        Children [
            @widget::label(status)
            --
            @widget::button("Cancel", cancel)
        ]
    });
}

/// Returning to the title screen disconnects.
fn cancel(_: On<PointerClick>, mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Title);
}

fn enter_gameplay_screen(mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Gameplay);
}

fn all_assets_loaded(resource_handles: Res<ResourceHandles>) -> bool {
    resource_handles.is_all_done()
}
