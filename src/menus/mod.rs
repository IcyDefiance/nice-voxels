//! The game's menus and transitions between them.
//!
//! Each menu appears when [`Menu`] changes to it, and disappears when it changes again. Escape goes
//! back from all of them; see [`Menu::back`].

mod backups;
mod credits;
mod join;
mod main;
mod pause;
mod settings;
mod worlds;

use bevy::{input::common_conditions::input_just_pressed, prelude::*, ui_widgets::Activate};

use crate::screens::Screen;

pub(super) fn plugin(app: &mut App) {
    app.init_state::<Menu>();

    app.add_plugins((
        backups::plugin,
        credits::plugin,
        join::plugin,
        main::plugin,
        settings::plugin,
        pause::plugin,
        worlds::plugin,
    ));
    app.add_systems(Update, go_back.run_if(input_just_pressed(KeyCode::Escape)));
}

/// The menu that's open.
#[derive(States, Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum Menu {
    #[default]
    None,
    Main,
    Worlds,
    NewWorld,
    DeleteWorld,
    Backups,
    RestoreBackup,
    DeleteBackup,
    Join,
    Credits,
    Settings,
    Pause,
}

impl Menu {
    /// Where to go back to from this menu. `None` if there's nothing to go back from.
    fn back(self, screen: Screen) -> Option<Self> {
        match self {
            Menu::None | Menu::Main => None,
            Menu::Worlds | Menu::Join | Menu::Credits => Some(Menu::Main),
            Menu::NewWorld | Menu::DeleteWorld | Menu::Backups => Some(Menu::Worlds),
            Menu::RestoreBackup | Menu::DeleteBackup => Some(Menu::Backups),
            Menu::Settings if screen == Screen::Title => Some(Menu::Main),
            Menu::Settings => Some(Menu::Pause),
            // Closes it.
            Menu::Pause => Some(Menu::None),
        }
    }
}

fn go_back(
    menu: Res<State<Menu>>,
    screen: Res<State<Screen>>,
    mut next_menu: ResMut<NextState<Menu>>,
) {
    if let Some(back) = menu.back(**screen) {
        next_menu.set(back);
    }
}

/// For buttons that go back.
fn go_back_on_click(
    _: On<Activate>,
    menu: Res<State<Menu>>,
    screen: Res<State<Screen>>,
    next_menu: ResMut<NextState<Menu>>,
) {
    go_back(menu, screen, next_menu);
}

/// For buttons that open a menu.
fn open(menu: Menu) -> impl Fn(On<Activate>, ResMut<NextState<Menu>>) + Clone {
    move |_, mut next_menu| next_menu.set(menu)
}

/// Whether the player finished typing.
fn enter_pressed(keys: Res<ButtonInput<KeyCode>>) -> bool {
    keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter])
}

#[cfg(test)]
mod tests {
    use bevy::text::EditableText;

    use super::*;
    use crate::{
        screens::tests::{app, click, run, state, tap},
        session::{self, Notice, Play, Status, WorldChoice, update_until},
    };

    fn menu(app: &App) -> Menu {
        state(app).1
    }

    fn shows(app: &mut App, text: &str) -> bool {
        let mut texts = app.world_mut().query::<&Text>();
        texts.iter(app.world()).any(|found| found.0.contains(text))
    }

    fn field(app: &mut App) -> Mut<'_, EditableText> {
        let mut fields = app.world_mut().query::<&mut EditableText>();
        fields.single_mut(app.world_mut()).unwrap()
    }

    #[test]
    fn menus_go_back() {
        let mut app = app();
        run(&mut app);
        for (path, back) in [
            (&["Play"][..], Menu::Main),
            (&["Play", "New world"], Menu::Worlds),
            (&["Join"], Menu::Main),
            (&["Settings"], Menu::Main),
            (&["Credits"], Menu::Main),
        ] {
            for by_key in [true, false] {
                for button in path {
                    click(&mut app, button);
                }
                assert_ne!(menu(&app), back, "{path:?}");
                if by_key {
                    tap(&mut app, KeyCode::Escape);
                } else {
                    click(&mut app, "Back");
                }
                assert_eq!(menu(&app), back, "{path:?}");
                while menu(&app) != Menu::Main {
                    tap(&mut app, KeyCode::Escape);
                }
            }
        }

        tap(&mut app, KeyCode::Escape);
        assert_eq!(menu(&app), Menu::Main);
        click(&mut app, "Exit");
        assert!(app.should_exit().is_some());
    }

    #[test]
    fn the_pause_menu_says_how_to_join() {
        for (how, hosted) in [
            (Play::Alone(WorldChoice::Unsaved), false),
            (Play::Host(WorldChoice::Unsaved, 0), true),
        ] {
            let mut app = app();
            session::play(app.world_mut(), how);
            update_until(&mut app, |app| state(app).0 == Screen::Gameplay);
            tap(&mut app, KeyCode::Escape);
            assert_eq!(shows(&mut app, "Others can join on port"), hosted);

            click(&mut app, "Settings");
            assert_eq!(menu(&app), Menu::Settings);
            tap(&mut app, KeyCode::Escape);
            assert_eq!(menu(&app), Menu::Pause);
        }
    }

    #[test]
    fn joining_remembers_the_address() {
        let mut app = app();
        run(&mut app);
        click(&mut app, "Join");
        *field(&mut app) = EditableText::new("  ");
        tap(&mut app, KeyCode::Enter);
        assert_eq!(state(&app), (Screen::Title, Menu::Join, false));

        // Nobody answers there.
        *field(&mut app) = EditableText::new(" 127.0.0.1:1 ");
        tap(&mut app, KeyCode::Enter);
        assert_eq!(state(&app), (Screen::Loading, Menu::None, false));
        let status = &app.world().resource::<Status>().0;
        assert_eq!(status, "Connecting to 127.0.0.1:1...");

        tap(&mut app, KeyCode::Escape);
        click(&mut app, "Join");
        assert_eq!(field(&mut app).value().to_string(), "127.0.0.1:1");
        click(&mut app, "Connect");
        assert_eq!(state(&app).0, Screen::Loading);
    }

    #[test]
    fn the_main_menu_says_what_went_wrong() {
        let mut app = app();
        run(&mut app);
        app.insert_resource(Notice(Some("It broke".into())));
        click(&mut app, "Credits");
        tap(&mut app, KeyCode::Escape);
        assert!(shows(&mut app, "It broke"));
    }
}
