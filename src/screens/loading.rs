//! Shown while connecting to a server and loading assets.

use bevy::{input::common_conditions::input_just_pressed, prelude::*, ui_widgets::Activate};
use nice_voxels_multiplayer::client::SimWorld;

use crate::{asset_tracking::LoadingResources, screens::Screen, session::Status, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Loading), spawn_loading_screen);

    app.add_systems(
        Update,
        (
            enter_gameplay_screen.run_if(resource_exists::<SimWorld>.and_then(all_assets_loaded)),
            cancel.run_if(input_just_pressed(KeyCode::Escape)),
        )
            .chain()
            .run_if(in_state(Screen::Loading)),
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
            @widget::button("Cancel", cancel_on_click)
        ]
    });
}

fn cancel_on_click(_: On<Activate>, next_screen: ResMut<NextState<Screen>>) {
    cancel(next_screen);
}

/// Returning to the title screen disconnects.
fn cancel(mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Title);
}

fn enter_gameplay_screen(mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Gameplay);
}

fn all_assets_loaded(loading: Res<LoadingResources>) -> bool {
    loading.is_done()
}
