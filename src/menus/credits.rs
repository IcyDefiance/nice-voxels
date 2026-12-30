//! The credits menu.

use bevy::prelude::*;

use super::go_back_on_click;
use crate::{menus::Menu, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Credits), spawn_credits_menu.spawn());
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

/// Two columns, aligned towards each other.
fn grid(rows: Vec<[&'static str; 2]>) -> impl Scene {
    let columns: Vec<RepeatedGridTrack> = RepeatedGridTrack::px(2, 400.0);
    let cells: Vec<_> = rows
        .into_iter()
        .flat_map(|[left, right]| [(left, JustifySelf::End), (right, JustifySelf::Start)])
        .map(|(text, side)| {
            bsn! {
                @widget::label(text)
                Node { justify_self: side }
            }
        })
        .collect();

    bsn! {
        #Grid
        Node {
            display: Display::Grid,
            row_gap: px(10),
            column_gap: px(30),
            grid_template_columns: columns,
        }
        Children [ {cells} ]
    }
}
