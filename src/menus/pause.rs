//! The pause menu.

use bevy::{prelude::*, ui_widgets::Activate};

use super::{go_back_on_click, open};
use crate::{menus::Menu, screens::Screen, session::LocalServer, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Pause), spawn_pause_menu);
}

fn spawn_pause_menu(mut commands: Commands, server: Option<Res<LocalServer>>) {
    let hosting = server.as_ref().and_then(|s| s.port());
    let hosting = hosting.map(|port| format!("Others can join on port {port} (UDP)"));
    // Whether saving works is worth knowing before quitting.
    let saving = server.and_then(|s| s.message());
    let lines: Vec<_> = hosting
        .into_iter()
        .chain(saving)
        .map(widget::label)
        .collect();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Pause Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Pause)
        Children [
            @widget::header("Game paused")
            --
            {lines}
            --
            @widget::button("Continue", go_back_on_click)
            --
            @widget::button("Settings", open(Menu::Settings))
            --
            @widget::button("Quit to title", quit_to_title)
        ]
    });
}

fn quit_to_title(_: On<Activate>, mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Title);
}
