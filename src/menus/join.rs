//! The menu for joining a server by its address.

use bevy::{
    input::common_conditions::input_just_pressed, input_focus::AutoFocus, prelude::*,
    text::EditableText, ui_widgets::Activate,
};

use crate::{
    menus::Menu,
    session::{self, Play},
    theme::widget,
};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<LastAddress>();
    app.add_systems(OnEnter(Menu::Join), spawn_join_menu);
    app.add_systems(
        Update,
        (
            go_back.run_if(input_just_pressed(KeyCode::Escape)),
            join.run_if(
                input_just_pressed(KeyCode::Enter)
                    .or_else(input_just_pressed(KeyCode::NumpadEnter)),
            ),
        )
            .run_if(in_state(Menu::Join)),
    );
}

/// The address joined last, to fill in the next time.
#[derive(Resource, Default)]
struct LastAddress(String);

/// Marks the text field with the server's address.
#[derive(Component, Clone, Default)]
struct AddressField;

fn spawn_join_menu(mut commands: Commands, last: Res<LastAddress>) {
    let last = last.0.clone();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Join Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Join)
        Children [
            @widget::label("Server address")
            --
            @widget::text_field(last)
            AddressField
            AutoFocus
            --
            @widget::button("Connect", connect_on_click)
            --
            @widget::button("Back", go_back_on_click)
        ]
    });
}

fn connect_on_click(_: On<Activate>, mut commands: Commands) {
    commands.run_system_cached(join);
}

fn join(
    mut commands: Commands,
    field: Single<&EditableText, With<AddressField>>,
    mut last: ResMut<LastAddress>,
) {
    let address = field.value().to_string().trim().to_string();
    if address.is_empty() {
        return;
    }
    last.0.clone_from(&address);
    commands.queue(|world: &mut World| session::play(world, Play::Join(address)));
}

fn go_back_on_click(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Main);
}

fn go_back(mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Main);
}
