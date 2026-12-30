//! The menus for choosing, creating and deleting saved worlds.

use std::path::PathBuf;

use bevy::{
    input::common_conditions::input_just_pressed,
    input_focus::AutoFocus,
    prelude::*,
    text::EditableText,
    ui_widgets::{Activate, ScrollArea},
};
use nice_voxels_multiplayer::{
    protocol::DEFAULT_PORT,
    save::worlds::{DEFAULT_RELIEF, Listed, random_seed},
};

use crate::{
    menus::Menu,
    session::{self, Play, SavedWorlds, WorldChoice},
    theme::{palette::FIELD_BACKGROUND, widget},
};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<ToDelete>();
    app.add_systems(OnEnter(Menu::Worlds), spawn_worlds_menu);
    app.add_systems(OnEnter(Menu::NewWorld), spawn_new_world_menu);
    app.add_systems(OnEnter(Menu::DeleteWorld), spawn_delete_menu);
    let escape = || input_just_pressed(KeyCode::Escape);
    app.add_systems(
        Update,
        (
            open_main_menu.run_if(in_state(Menu::Worlds).and_then(escape())),
            open_worlds_menu.run_if(
                in_state(Menu::NewWorld)
                    .or_else(in_state(Menu::DeleteWorld))
                    .and_then(escape()),
            ),
            create.run_if(
                in_state(Menu::NewWorld).and_then(
                    input_just_pressed(KeyCode::Enter)
                        .or_else(input_just_pressed(KeyCode::NumpadEnter)),
                ),
            ),
        ),
    );
}

/// The world that the player is asked about, with its name.
#[derive(Resource, Clone, Default)]
struct ToDelete {
    folder: PathBuf,
    name: String,
}

/// Marks the text field with a new world's name.
#[derive(Component, Clone, Default)]
struct NameField;

/// Marks the text field with a new world's seed.
#[derive(Component, Clone, Default)]
struct SeedField;

/// Marks the line that says what went wrong.
#[derive(Component, Clone, Default)]
struct ErrorLabel;

/// What a button in a world's row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAction {
    Play,
    Host,
    Delete,
}

fn spawn_worlds_menu(mut commands: Commands, saved: Res<SavedWorlds>) {
    let listed = saved
        .get()
        .and_then(|w| w.list().map_err(|e| e.to_string()));
    let (message, worlds) = match listed {
        Ok(worlds) if worlds.is_empty() => ("There are no worlds yet.".into(), worlds),
        Ok(worlds) => (String::new(), worlds),
        Err(error) => (error, Vec::new()),
    };
    let rows: Vec<_> = worlds.into_iter().map(world_row).collect();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Worlds Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Worlds)
        Children [
            @widget::header("Worlds")
            --
            @widget::label(message)
            --
            #WorldList
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: px(10),
                max_height: percent(50),
                overflow: Overflow::scroll_y(),
            }
            ScrollArea
            Children [ {rows} ]
            --
            @widget::button("New world", open_new_world_menu)
            --
            @widget::button("Back", open_main_menu_on_click)
        ]
    });
}

/// A world's name, when it was played, and what can be done with it.
fn world_row(world: Listed) -> impl Scene {
    let (details, actions) = match &world.header {
        Ok(_) => (
            format!("Last played {}", world.last_played_text()),
            vec![RowAction::Play, RowAction::Host, RowAction::Delete],
        ),
        // Deleting is all that's left for it here, but its backups may still be good.
        Err(error) => (format!("Can't be played: {error}"), vec![RowAction::Delete]),
    };
    let target = ToDelete {
        folder: world.folder,
        name: world.name,
    };
    let name = target.name.clone();
    let buttons: Vec<_> = actions
        .into_iter()
        .map(|action| row_button(action, target.clone()))
        .collect();
    bsn! {
        #World
        Node {
            width: px(900),
            // The list scrolls instead of squeezing its rows.
            flex_shrink: 0.0,
            padding: {px(12).all()},
            column_gap: px(12),
            align_items: AlignItems::Center,
        }
        BackgroundColor(FIELD_BACKGROUND)
        Children [
            #WorldText
            Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: px(0),
            }
            Children [
                @widget::label(name)
                --
                @widget::small_label(details)
            ]
            --
            {buttons}
        ]
    }
}

fn row_button(action: RowAction, target: ToDelete) -> impl Scene {
    let on_click = move |_: On<Activate>, mut commands: Commands| {
        let target = target.clone();
        commands.queue(move |world: &mut World| act(world, action, target));
    };
    widget::button_medium(format!("{action:?}"), on_click)
}

fn act(world: &mut World, action: RowAction, target: ToDelete) {
    let choice = WorldChoice::Folder(target.folder.clone());
    match action {
        RowAction::Play => session::play(world, Play::Alone(choice)),
        RowAction::Host => session::play(world, Play::Host(choice, DEFAULT_PORT)),
        RowAction::Delete => {
            world.insert_resource(target);
            world
                .resource_mut::<NextState<Menu>>()
                .set(Menu::DeleteWorld);
        }
    }
}

fn spawn_new_world_menu(mut commands: Commands) {
    commands.spawn_scene(bsn! {
        @widget::ui_root("New World Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::NewWorld)
        Children [
            @widget::label("Name")
            --
            @widget::text_field("New world")
            NameField
            AutoFocus
            --
            @widget::label("Seed (a number, or empty for a random one)")
            --
            @widget::text_field("")
            SeedField
            --
            @widget::label("")
            ErrorLabel
            --
            @widget::button("Create", create_on_click)
            --
            @widget::button("Back", open_worlds_menu_on_click)
        ]
    });
}

fn create_on_click(_: On<Activate>, mut commands: Commands) {
    commands.run_system_cached(create);
}

/// Makes the world and returns to the list, where it's the first.
fn create(
    name: Single<&EditableText, (With<NameField>, Without<SeedField>)>,
    seed: Single<&EditableText, With<SeedField>>,
    mut error: Single<&mut Text, With<ErrorLabel>>,
    saved: Res<SavedWorlds>,
    mut next_menu: ResMut<NextState<Menu>>,
) {
    let created = seed_from(&seed.value().to_string()).and_then(|seed| {
        let name = name.value().to_string();
        let created = saved.get()?.create(&name, seed, DEFAULT_RELIEF);
        created.map_err(|e| format!("It wasn't created: {e}"))
    });
    match created {
        Ok(_) => next_menu.set(Menu::Worlds),
        Err(reason) => error.0 = reason,
    }
}

fn seed_from(text: &str) -> Result<u64, String> {
    match text.trim() {
        "" => Ok(random_seed()),
        text => text
            .parse()
            .map_err(|_| format!("The seed has to be a number from 0 to {}", u64::MAX)),
    }
}

fn spawn_delete_menu(mut commands: Commands, target: Res<ToDelete>) {
    let question = format!("Delete \"{}\" and its backups?", target.name);
    // Several worlds may have the same name.
    let folder = target.folder.display().to_string();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Delete World Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::DeleteWorld)
        Children [
            @widget::header(question)
            --
            @widget::small_label(folder)
            --
            @widget::label("This can't be undone.")
            --
            @widget::label("")
            ErrorLabel
            --
            @widget::button("Delete", delete)
            --
            @widget::button("Keep", open_worlds_menu_on_click)
        ]
    });
}

fn delete(
    _: On<Activate>,
    target: Res<ToDelete>,
    saved: Res<SavedWorlds>,
    mut error: Single<&mut Text, With<ErrorLabel>>,
    mut next_menu: ResMut<NextState<Menu>>,
) {
    let deleted = saved
        .get()
        .and_then(|worlds| worlds.delete(&target.folder).map_err(|e| e.to_string()));
    match deleted {
        Ok(()) => next_menu.set(Menu::Worlds),
        Err(reason) => error.0 = format!("It wasn't deleted: {reason}"),
    }
}

fn open_new_world_menu(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::NewWorld);
}

fn open_worlds_menu_on_click(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Worlds);
}

fn open_worlds_menu(mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Worlds);
}

fn open_main_menu_on_click(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Main);
}

fn open_main_menu(mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Main);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds() {
        assert_eq!(seed_from(" 42 "), Ok(42));
        assert!(seed_from("-1").is_err());
        assert!(seed_from("tree").is_err());
        assert_ne!(seed_from(""), seed_from(" "), "random");
    }
}
