//! The game's main screen states and transitions between them.

mod gameplay;
mod loading;
mod title;

use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.init_state::<Screen>();

    app.add_plugins((gameplay::plugin, loading::plugin, title::plugin));
}

/// The game's main screen states.
#[derive(States, Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum Screen {
    #[default]
    Title,
    /// Until the world has arrived and all assets are loaded.
    Loading,
    Gameplay,
}

#[cfg(test)]
pub mod tests {
    use bevy::{scene::ScenePlugin, ui_widgets::Activate};
    use nice_voxels_multiplayer::client::SimWorld;

    use super::*;
    use crate::{
        Pause, asset_tracking, menus,
        menus::Menu,
        session::{self, LocalServer, Play, WorldChoice, test_app_with, update_until},
    };

    /// The game's screens and menus, without a window.
    pub fn app() -> App {
        test_app_with(|app: &mut App| {
            app.add_plugins((
                asset_tracking::test_assets(),
                ScenePlugin,
                asset_tracking::plugin,
            ))
            .init_asset::<Font>()
            .init_asset::<Image>()
            .init_asset::<AudioSource>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<GlobalVolume>()
            .init_state::<Pause>()
            .add_plugins((super::plugin, menus::plugin));
        })
    }

    /// Runs a few frames, as one screen or menu may lead to the next.
    pub fn run(app: &mut App) {
        for _ in 0..3 {
            app.update();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.clear();
        }
    }

    pub fn tap(app: &mut App, key: KeyCode) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(key);
        run(app);
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(key);
        keys.clear();
    }

    pub fn click(app: &mut App, text: &str) {
        let mut texts = app.world_mut().query::<(&Text, &ChildOf)>();
        let found = texts.iter(app.world()).find(|(label, _)| label.0 == text);
        let entity = found.expect("the button should be there").1.parent();
        app.world_mut().trigger(Activate { entity });
        run(app);
    }

    pub fn state(app: &App) -> (Screen, Menu, bool) {
        let world = app.world();
        (
            **world.resource::<State<Screen>>(),
            **world.resource::<State<Menu>>(),
            world.resource::<State<Pause>>().0,
        )
    }

    /// How many times the world is darkened.
    fn overlays(app: &mut App) -> usize {
        let mut names = app.world_mut().query::<&Name>();
        let names = names.iter(app.world());
        names.filter(|name| name.as_str() == "PauseOverlay").count()
    }

    fn play(app: &mut App) {
        session::play(app.world_mut(), Play::Alone(WorldChoice::Unsaved));
        app.update();
    }

    #[test]
    fn a_menu_pauses_the_game() {
        let mut app = app();
        run(&mut app);
        assert_eq!(state(&app), (Screen::Title, Menu::Main, false));
        play(&mut app);
        update_until(&mut app, |app| state(app).0 == Screen::Gameplay);
        assert!(app.world().contains_resource::<SimWorld>());
        let playing = (Screen::Gameplay, Menu::None, false);
        let paused = (Screen::Gameplay, Menu::Pause, true);
        assert_eq!(state(&app), playing);

        for key in [KeyCode::KeyP, KeyCode::Escape] {
            tap(&mut app, key);
            assert_eq!(state(&app), paused, "{key:?}");
            assert_eq!(overlays(&mut app), 1);
            tap(&mut app, key);
            assert_eq!(state(&app), playing, "{key:?}");
            assert_eq!(overlays(&mut app), 0);
        }
        tap(&mut app, KeyCode::Escape);
        click(&mut app, "Continue");
        assert_eq!(state(&app), playing);

        tap(&mut app, KeyCode::Escape);
        click(&mut app, "Quit to title");
        assert_eq!(state(&app), (Screen::Title, Menu::Main, false));
        assert_eq!(overlays(&mut app), 0);
    }

    #[test]
    fn loading_can_be_cancelled() {
        let mut app = app();
        for by_key in [true, false] {
            play(&mut app);
            assert_eq!(state(&app).0, Screen::Loading);
            if by_key {
                tap(&mut app, KeyCode::Escape);
            } else {
                click(&mut app, "Cancel");
            }
            assert_eq!(state(&app), (Screen::Title, Menu::Main, false));
            assert!(!app.world().contains_resource::<LocalServer>());
        }
    }
}
