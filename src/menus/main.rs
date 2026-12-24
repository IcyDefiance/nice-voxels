//! The main menu (seen on the title screen).

use bevy::prelude::*;
use nice_voxels_multiplayer::protocol::DEFAULT_PORT;

use crate::{
    menus::Menu,
    session::{self, Notice, Play},
    theme::widget,
};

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
            @widget::button("Play", play_alone)
            --
            @widget::button("Host", host)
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

fn play_alone(_: On<PointerClick>, mut commands: Commands) {
    commands.queue(|world: &mut World| session::play(world, Play::Alone));
}

fn host(_: On<PointerClick>, mut commands: Commands) {
    commands.queue(|world: &mut World| session::play(world, Play::Host(DEFAULT_PORT)));
}

fn open_join_menu(_: On<PointerClick>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Join);
}

fn open_settings_menu(_: On<PointerClick>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Settings);
}

fn open_credits_menu(_: On<PointerClick>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Credits);
}

fn exit_app(_: On<PointerClick>, mut app_exit: MessageWriter<AppExit>) {
    app_exit.write(AppExit::Success);
}
