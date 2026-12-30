//! The settings menu. The settings last until the game closes.

use bevy::{audio::Volume, prelude::*, ui_widgets::Activate};

use super::go_back_on_click;
use crate::{menus::Menu, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Menu::Settings), spawn_settings_menu.spawn());
    app.add_systems(Update, update_volume_label.run_if(in_state(Menu::Settings)));
}

/// The loudest that sounds can be made, in percent.
const MAX_VOLUME: f32 = 300.0;

/// Marks the text that shows the volume.
#[derive(Component, Clone, Default)]
struct VolumeLabel;

fn spawn_settings_menu() -> impl Scene {
    bsn! {
        @widget::ui_root("Settings Menu")
        GlobalZIndex(2)
        DespawnOnExit<Menu>(Menu::Settings)
        Children [
            @widget::header("Settings")
            --
            @settings_grid()
            --
            @widget::button("Back", go_back_on_click)
        ]
    }
}

fn settings_grid() -> impl Scene {
    let columns: Vec<RepeatedGridTrack> = RepeatedGridTrack::px(2, 400.0);

    bsn! {
        #SettingsGrid
        Node {
            display: Display::Grid,
            row_gap: px(10),
            column_gap: px(30),
            grid_template_columns: columns,
        }
        Children [
            @widget::label("Master Volume")
            Node {
                justify_self: JustifySelf::End,
            }
            --
            @volume_setting()
        ]
    }
}

fn volume_setting() -> impl Scene {
    bsn! {
        #VolumeSetting
        Node {
            justify_self: JustifySelf::Start,
        }
        Children [
            @widget::button_small("-", change_volume(-10.0))
            --
            #CurrentVolume
            Node {
                padding: UiRect::horizontal(px(10)),
                justify_content: JustifyContent::Center,
            }
            Children [
                @widget::label("")
                VolumeLabel
            ]
            --
            @widget::button_small("+", change_volume(10.0))
        ]
    }
}

fn volume_percent(volume: &GlobalVolume) -> f32 {
    // Rounded, as adding tenths isn't exact.
    (volume.volume.to_linear() * 100.0).round()
}

/// Makes sounds louder by this many percent of their usual volume, or quieter if it's negative.
/// Sounds that are already playing stay as they are.
fn change_volume(percent: f32) -> impl Fn(On<Activate>, ResMut<GlobalVolume>) + Clone {
    move |_, mut volume| {
        let changed = (volume_percent(&volume) + percent).clamp(0.0, MAX_VOLUME);
        volume.volume = Volume::Linear(changed / 100.0);
    }
}

fn update_volume_label(volume: Res<GlobalVolume>, mut label: Single<&mut Text, With<VolumeLabel>>) {
    label.set_if_neq(Text(format!("{}%", volume_percent(&volume))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::tests::{app, click, run};

    #[derive(Resource, Default)]
    struct TimesWritten(usize);

    fn count(
        changed: Query<(), (With<VolumeLabel>, Changed<Text>)>,
        mut times: ResMut<TimesWritten>,
    ) {
        times.0 += changed.iter().count();
    }

    #[test]
    fn the_volume_changes_in_steps() {
        let mut app = app();
        app.init_resource::<TimesWritten>().add_systems(Last, count);
        run(&mut app);
        click(&mut app, "Settings");
        let label = |app: &mut App| {
            let mut labels = app.world_mut().query_filtered::<&Text, With<VolumeLabel>>();
            labels.single(app.world()).unwrap().0.clone()
        };
        assert_eq!(label(&mut app), "100%");

        for percent in [90, 80, 70, 60, 50, 40, 30, 20, 10, 0, 0] {
            click(&mut app, "-");
            assert_eq!(label(&mut app), format!("{percent}%"));
        }
        // Silent, not just very quiet.
        let volume = |app: &App| app.world().resource::<GlobalVolume>().volume;
        assert_eq!(volume(&app), Volume::SILENT);

        click(&mut app, "+");
        assert_eq!(label(&mut app), "10%");
        for _ in 0..40 {
            click(&mut app, "+");
        }
        assert_eq!(label(&mut app), "300%");
        assert_eq!(volume(&app), Volume::Linear(3.0));

        // Laying out text takes time, so it's only written when it changes.
        let before = app.world().resource::<TimesWritten>().0;
        run(&mut app);
        assert_eq!(app.world().resource::<TimesWritten>().0, before);
    }
}
