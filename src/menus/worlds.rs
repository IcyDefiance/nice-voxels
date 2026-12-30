//! The menus for choosing, creating and deleting saved worlds.

use std::path::PathBuf;

use bevy::{
    input_focus::AutoFocus,
    prelude::*,
    text::EditableText,
    ui_widgets::{Activate, ScrollArea},
};
use nice_voxels_multiplayer::{
    protocol::DEFAULT_PORT,
    save::worlds::{DEFAULT_RELIEF, Listed, random_seed},
};

use super::{enter_pressed, go_back_on_click, open};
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
    app.add_systems(
        Update,
        create.run_if(in_state(Menu::NewWorld).and_then(enter_pressed)),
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
            @widget::button("New world", open(Menu::NewWorld))
            --
            @widget::button("Back", go_back_on_click)
        ]
    });
}

/// A world's name, when it was played, and what can be done with it.
fn world_row(world: Listed) -> impl Scene {
    let choice = WorldChoice::Folder(world.folder.clone());
    let (details, ways_to_play) = match &world.header {
        Ok(_) => (
            format!("Last played {}", world.last_played_text()),
            vec![
                ("Play", Play::Alone(choice.clone())),
                ("Host", Play::Host(choice, DEFAULT_PORT)),
            ],
        ),
        // Deleting is all that's left for it here, but its backups may still be good.
        Err(error) => (format!("Can't be played: {error}"), Vec::new()),
    };
    let play_buttons: Vec<_> = ways_to_play
        .into_iter()
        .map(|(text, how)| widget::button_medium(text, play(how)))
        .collect();
    let name = world.name.clone();
    let target = ToDelete {
        folder: world.folder,
        name: world.name,
    };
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
            {play_buttons}
            --
            @widget::button_medium("Delete", ask_to_delete(target))
        ]
    }
}

fn play(how: Play) -> impl Fn(On<Activate>, Commands) + Clone {
    move |_, mut commands| {
        let how = how.clone();
        commands.queue(|world: &mut World| session::play(world, how));
    }
}

fn ask_to_delete(
    target: ToDelete,
) -> impl Fn(On<Activate>, ResMut<ToDelete>, ResMut<NextState<Menu>>) + Clone {
    move |_, mut to_delete, mut next_menu| {
        to_delete.clone_from(&target);
        next_menu.set(Menu::DeleteWorld);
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
            @widget::button("Back", go_back_on_click)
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

/// The seed typed, or a random one if there is none.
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
            @widget::button("Keep", go_back_on_click)
        ]
    });
}

/// Deletes the world for good, and returns to the list.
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

#[cfg(test)]
mod tests {
    use std::fs;

    use nice_voxels_modding::Registered;
    use nice_voxels_multiplayer::{client::WorldSettings, save::worlds::Worlds};
    use tempfile::TempDir;

    use super::*;
    use crate::{
        screens::{
            Screen,
            tests::{app, click, run, state, tap},
        },
        session::{LocalServer, update_until},
    };

    /// The game with an empty folder for worlds, showing their list.
    fn app_with_worlds() -> (App, TempDir) {
        let mut app = app();
        let temp = tempfile::tempdir().unwrap();
        let registry = app.world().resource::<Registered>().0.clone();
        app.insert_resource(SavedWorlds(Some(Worlds::new(temp.path(), registry))));
        run(&mut app);
        click(&mut app, "Play");
        (app, temp)
    }

    fn menu(app: &App) -> Menu {
        state(app).1
    }

    fn texts(app: &mut App) -> Vec<String> {
        let mut texts = app.world_mut().query::<&Text>();
        texts.iter(app.world()).map(|text| text.0.clone()).collect()
    }

    fn shows(app: &mut App, text: &str) -> bool {
        texts(app).iter().any(|found| found.contains(text))
    }

    fn write<Field: Component>(app: &mut App, text: &str) {
        let world = app.world_mut();
        let mut fields = world.query_filtered::<&mut EditableText, With<Field>>();
        *fields.single_mut(world).unwrap() = EditableText::new(text);
    }

    #[test]
    fn seeds() {
        assert_eq!(seed_from(" 42 "), Ok(42));
        assert!(seed_from("-1").is_err());
        assert!(seed_from("tree").is_err());
        assert_ne!(seed_from(""), seed_from(" "), "random");
    }

    #[test]
    fn a_world_is_made_played_and_deleted() {
        let (mut app, temp) = app_with_worlds();
        assert!(shows(&mut app, "There are no worlds yet."));
        click(&mut app, "New world");
        write::<NameField>(&mut app, "Island");
        write::<SeedField>(&mut app, "tree");
        tap(&mut app, KeyCode::Enter);
        assert_eq!(menu(&app), Menu::NewWorld);
        assert!(shows(&mut app, "The seed has to be a number"));
        write::<SeedField>(&mut app, "42");
        tap(&mut app, KeyCode::Enter);
        assert_eq!(menu(&app), Menu::Worlds);
        assert!(shows(&mut app, "Island"));

        // Only hosting lets others in. That uses the usual port, which may be taken here.
        click(&mut app, "Play");
        update_until(&mut app, |app| state(app).0 == Screen::Gameplay);
        assert_eq!(app.world().resource::<WorldSettings>().seed, 42);
        assert_eq!(app.world().resource::<LocalServer>().port(), None);
        tap(&mut app, KeyCode::Escape);
        click(&mut app, "Quit to title");

        click(&mut app, "Play");
        click(&mut app, "Delete");
        assert!(shows(&mut app, "Delete \"Island\" and its backups?"));
        click(&mut app, "Keep");
        assert_eq!(menu(&app), Menu::Worlds);
        click(&mut app, "Delete");
        click(&mut app, "Delete");
        assert_eq!(menu(&app), Menu::Worlds);
        assert!(shows(&mut app, "There are no worlds yet."));
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[test]
    fn broken_worlds_can_only_be_deleted() {
        let (mut app, temp) = app_with_worlds();
        let folder = temp.path().join("Broken");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("world.save"), "not a world").unwrap();
        tap(&mut app, KeyCode::Escape);
        click(&mut app, "Play");
        assert!(shows(&mut app, "Can't be played: "));
        let texts = texts(&mut app);
        let count = |button: &str| texts.iter().filter(|text| *text == button).count();
        assert_eq!([count("Play"), count("Host"), count("Delete")], [0, 0, 1]);

        // It says so if that fails.
        click(&mut app, "Delete");
        fs::remove_dir_all(&folder).unwrap();
        click(&mut app, "Delete");
        assert_eq!(menu(&app), Menu::DeleteWorld);
        assert!(shows(&mut app, "It wasn't deleted: "));
    }
}
