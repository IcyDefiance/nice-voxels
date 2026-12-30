//! The main menu (seen on the title screen).

use bevy::{prelude::*, ui_widgets::Activate};

use super::open;
use crate::{menus::Menu, session::Notice, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Main), spawn_main_menu);
}

fn spawn_main_menu(mut commands: Commands, notice: Res<Notice>) {
    let notice: Vec<_> = notice.0.iter().cloned().map(widget::label).collect();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Main Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Main)
        Children [
            {notice}
            --
            @widget::button("Play", open(Menu::Worlds))
            --
            @widget::button("Join", open(Menu::Join))
            --
            @widget::button("Settings", open(Menu::Settings))
            --
            @widget::button("Credits", open(Menu::Credits))
            --
            @widget::button("Exit", exit_app)
        ]
    });
}

fn exit_app(_: On<Activate>, mut app_exit: MessageWriter<AppExit>) {
    app_exit.write(AppExit::Success);
}
