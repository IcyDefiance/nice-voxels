//! The pause menu.

use bevy::{input::common_conditions::input_just_pressed, prelude::*, ui_widgets::Activate};

use crate::{menus::Menu, screens::Screen, session::LocalServer, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Pause), spawn_pause_menu);
    app.add_systems(
        Update,
        go_back.run_if(in_state(Menu::Pause).and_then(input_just_pressed(KeyCode::Escape))),
    );
}

fn spawn_pause_menu(mut commands: Commands, server: Option<Res<LocalServer>>) {
    // Whether saving works is worth knowing before quitting.
    let saving = server
        .as_ref()
        .and_then(|s| s.message())
        .unwrap_or_default();
    let hosting = match server.and_then(|s| s.port()) {
        Some(port) => format!("Others can join on port {port} (UDP)"),
        None => String::new(),
    };
    commands.spawn_scene(bsn! {
        @widget::ui_root("Pause Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Pause)
        Children [
            @widget::header("Game paused")
            --
            @widget::label(hosting)
            --
            @widget::label(saving)
            --
            @widget::button("Continue", close_menu)
            --
            @widget::button("Settings", open_settings_menu)
            --
            @widget::button("Quit to title", quit_to_title)
        ]
    });
}

fn open_settings_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Settings);
}

fn close_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::None);
}

fn quit_to_title(_: On<Activate>, mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Title);
}

fn go_back(mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::None);
}
