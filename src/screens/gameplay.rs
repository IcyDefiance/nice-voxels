//! Pausing during gameplay. The game is paused for as long as a menu is open.

use bevy::{input::common_conditions::input_just_pressed, prelude::*};

use crate::{Pause, menus::Menu, screens::Screen};

pub(super) fn plugin(app: &mut App) {
    let p = || input_just_pressed(KeyCode::KeyP);
    let escape = input_just_pressed(KeyCode::Escape);
    app.add_systems(
        Update,
        (
            pause.run_if(in_state(Menu::None).and_then(p().or_else(escape))),
            // The menus handle Escape themselves, as it goes back to the one before.
            close_menu.run_if(not(in_state(Menu::None)).and_then(p())),
        )
            .run_if(in_state(Screen::Gameplay)),
    );
    app.add_systems(OnExit(Screen::Gameplay), (close_menu, unpause));
    app.add_systems(
        OnEnter(Menu::None),
        unpause.run_if(in_state(Screen::Gameplay)),
    );
}

/// Opens the pause menu, and darkens the world behind it.
fn pause(
    mut commands: Commands,
    mut next_pause: ResMut<NextState<Pause>>,
    mut next_menu: ResMut<NextState<Menu>>,
) {
    next_pause.set(Pause(true));
    next_menu.set(Menu::Pause);
    commands.spawn_scene(bsn! {
        #PauseOverlay
        Node {
            width: percent(100),
            height: percent(100),
        }
        GlobalZIndex(1)
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.8))
        DespawnOnExit<Pause>(Pause(true))
    });
}

fn unpause(mut next_pause: ResMut<NextState<Pause>>) {
    next_pause.set(Pause(false));
}

fn close_menu(mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::None);
}
