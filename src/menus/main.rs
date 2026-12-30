//! The main menu (seen on the title screen).

use bevy::{prelude::*, ui_widgets::Activate};

use crate::{menus::Menu, session::Notice, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Main), spawn_main_menu);
}

fn spawn_main_menu(mut commands: Commands, notice: Res<Notice>) {
    let notice = notice.0.clone().unwrap_or_default();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Main Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Main)
        Children [
            @widget::label(notice)
            --
            @widget::button("Play", open_worlds_menu)
            --
            @widget::button("Join", open_join_menu)
            --
            @widget::button("Settings", open_settings_menu)
            --
            @widget::button("Credits", open_credits_menu)
            --
            @widget::button("Exit", exit_app)
        ]
    });
}

fn open_worlds_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Worlds);
}

fn open_join_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Join);
}

fn open_settings_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Settings);
}

fn open_credits_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Credits);
}

fn exit_app(_: On<Activate>, mut app_exit: MessageWriter<AppExit>) {
    app_exit.write(AppExit::Success);
}
