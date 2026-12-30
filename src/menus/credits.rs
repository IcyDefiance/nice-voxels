//! The credits menu.

use bevy::{input::common_conditions::input_just_pressed, prelude::*, ui_widgets::Activate};

use crate::{menus::Menu, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Credits), spawn_credits_menu.spawn());
    app.add_systems(
        Update,
        go_back.run_if(in_state(Menu::Credits).and_then(input_just_pressed(KeyCode::Escape))),
    );
}

fn spawn_credits_menu() -> impl Scene {
    bsn! {
        @widget::ui_root("Credits Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Credits)
        Children [
            @widget::header("Created by")
            --
            @created_by()
            --
            @widget::header("Assets")
            --
            @assets()
            --
            @widget::button("Back", go_back_on_click)
        ]
    }
}

fn created_by() -> impl Scene {
    grid(vec![["Icy Defiance", "Everything so far"]])
}

fn assets() -> impl Scene {
    grid(vec![["Button SFX", "CC0 by Jaszunio15"]])
}

fn grid(content: Vec<[&'static str; 2]>) -> impl Scene {
    let cols: Vec<RepeatedGridTrack> = RepeatedGridTrack::px(2, 400.0);

    let ch = content
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, text)| {
            let j = if i.is_multiple_of(2) {
                JustifySelf::End
            } else {
                JustifySelf::Start
            };

            Box::new(bsn! {
                @widget::label(text)
                Node {
                    justify_self: j,
                }
            })
        })
        .collect::<Vec<_>>();

    bsn! {
        #Grid
        Node {
            display: Display::Grid,
            row_gap: px(10),
            column_gap: px(30),
            grid_template_columns: cols,
        }

        Children [ { ch } ]
    }
}

fn go_back_on_click(_: On<Activate>, mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Main);
}

fn go_back(mut next_menu: ResMut<NextState<Menu>>) {
    next_menu.set(Menu::Main);
}
