//! Shows what the player aims at and builds with: a crosshair, outlines in the world and a line of
//! text.

use bevy::prelude::*;
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::{client::SimWorld, movement::PredictedPlayer};
use nice_voxels_world::{EditShape, VOXEL_SIZE_F32};

use super::{BuildMode, SelectedMaterial, Target};
use crate::{AppSystems, PausableSystems, screens::Screen, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Gameplay), spawn_hud.spawn());
    app.add_systems(
        Update,
        (draw_target, update_label)
            .in_set(AppSystems::Update)
            .in_set(PausableSystems)
            .run_if(in_state(Screen::Gameplay).and_then(resource_exists::<SimWorld>)),
    );
}

/// Outlines what a click would change: bright for removing, and faint for placing, or red if someone
/// is in the way.
fn draw_target(target: Res<Target>, mut gizmos: Gizmos) {
    let Some(aim) = target.0 else {
        return;
    };

    outline(&mut gizmos, aim.remove, Color::WHITE, 0.04);
    if let Some(place) = aim.place {
        let color = if aim.blocked {
            Color::srgb(1.0, 0.1, 0.1)
        } else {
            Color::srgba(1.0, 0.9, 0.3, 0.5)
        };
        outline(&mut gizmos, place.shape, color, -0.04);
    }
}

/// Draws a box around the voxels, larger by `grow` voxels so that its lines aren't hidden in their
/// faces.
fn outline(gizmos: &mut Gizmos, shape: EditShape, color: Color, grow: f32) {
    let (min, max) = shape.bounds();
    let (min, max) = (min.as_vec3(), max.as_vec3());
    let transform = Transform::from_translation((min + max) / 2.0 * VOXEL_SIZE_F32)
        .with_scale((max - min + grow) * VOXEL_SIZE_F32);
    gizmos.cube(transform, color);
}

/// Marks the text that shows the build mode and material.
#[derive(Component, Clone, Default)]
struct BuildLabel;

fn spawn_hud() -> impl Scene {
    bsn! {
        @widget::ui_root("Build HUD")
        DespawnOnExit<Screen>(Screen::Gameplay)
        Children [
            #Crosshair
            Node { width: px(4), height: px(4) }
            BackgroundColor(Color::WHITE)
            --
            #BuildLabel
            BuildLabel
            Node {
                position_type: PositionType::Absolute,
                left: px(16),
                bottom: px(12),
            }
            Text("")
            TextFont { font_size: px(18.0) }
            TextColor(Color::WHITE)
        ]
    }
}

/// Says how the player builds, and with what.
fn update_label(
    mode: Res<BuildMode>,
    selected: Res<SelectedMaterial>,
    registered: Res<Registered>,
    player: Res<PredictedPlayer>,
    mut label: Single<&mut Text, With<BuildLabel>>,
) {
    let mode = match *mode {
        BuildMode::Block => "1 m blocks",
        BuildMode::Voxel => "0.25 m voxels",
    };
    let fly = match (player.flying_allowed(), player.state().flying) {
        (false, _) => "",
        (true, false) => "  ·  F flies",
        (true, true) => "  ·  F walks",
    };
    let text = format!(
        "{mode} (Tab)  ·  {} ({})  ·  Left click removes, right click places{fly}",
        selected
            .get(&registered)
            .map_or("Nothing", |(_, name)| name),
        selected.0 + 1,
    );
    if label.0 != text {
        label.0 = text;
    }
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use nice_voxels_modding::registered_by;

    use super::*;

    #[test]
    fn the_label_says_what_a_click_places() {
        let mut world = World::new();
        world.insert_resource(Registered(registered_by(nice_voxels_mods::plugin)));
        world.insert_resource(PredictedPlayer::new(default(), true));
        world.spawn((BuildLabel, Text::default()));
        let mut label = |mode: BuildMode, material| {
            world.insert_resource(mode);
            world.insert_resource(SelectedMaterial(material));
            world.run_system_once(update_label).unwrap();
            let mut labels = world.query::<&Text>();
            labels.single(&world).unwrap().0.clone()
        };
        let text = label(BuildMode::Block, 4);
        assert!(text.starts_with("1 m blocks (Tab)  ·  Wood (5)"), "{text}");
        assert!(text.ends_with("F flies"), "{text}");
        let text = label(BuildMode::Voxel, 999);
        assert!(
            text.starts_with("0.25 m voxels (Tab)  ·  Nothing"),
            "{text}"
        );
    }
}
