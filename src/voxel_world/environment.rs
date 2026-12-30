//! Light, sky, fog and the camera's settings.

use bevy::{
    camera::{ClearColorConfig, Hdr},
    light::{CascadeShadowConfigBuilder, light_consts::lux},
    prelude::*,
};

use super::VoxelViewSettings;
use crate::screens::Screen;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(OnEnter(Screen::Gameplay), (spawn_sun, set_up_camera));
    app.add_systems(OnExit(Screen::Gameplay), reset_camera);
}

fn sky() -> Color {
    Color::srgb_u8(150, 190, 230)
}

fn spawn_sun(mut commands: Commands, settings: Res<VoxelViewSettings>) {
    let shadows = settings.shadow_distance > 0.0;
    let mut sun = commands.spawn((
        Name::new("Sun"),
        DespawnOnExit(Screen::Gameplay),
        DirectionalLight {
            illuminance: lux::AMBIENT_DAYLIGHT,
            shadow_maps_enabled: shadows,
            ..default()
        },
        Transform::default().looking_to(vec3(-0.6, -0.8, -0.35), Vec3::Y),
    ));
    if shadows {
        sun.insert(
            CascadeShadowConfigBuilder {
                first_cascade_far_bound: 20.0,
                maximum_distance: settings.shadow_distance,
                ..default()
            }
            .build(),
        );
    }
}

/// Sets how the camera sees the world. Where it is depends on the player.
fn set_up_camera(
    mut commands: Commands,
    mut camera: Single<(Entity, &mut Camera), With<Camera3d>>,
    view: Res<VoxelViewSettings>,
) {
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Custom(sky());
    commands.entity(*entity).insert((
        Projection::Perspective(PerspectiveProjection {
            fov: 60_f32.to_radians(),
            // Only used to cull chunks; the depth buffer has no far limit.
            far: view.view_radius * 2.0,
            ..default()
        }),
        AmbientLight {
            color: sky(),
            brightness: 1500.0,
            ..default()
        },
        // Tone-maps the sky the same way as the fog, so distant ground fades into it.
        Hdr,
        // Hides the edge of the loaded world.
        DistanceFog {
            color: sky(),
            falloff: FogFalloff::Linear {
                start: view.view_radius * 0.5,
                end: view.view_radius * 0.98,
            },
            ..default()
        },
    ));
}

/// Leaves the camera as the menus expect it.
fn reset_camera(mut commands: Commands, mut camera: Single<(Entity, &mut Camera), With<Camera3d>>) {
    let (entity, camera) = &mut *camera;
    camera.clear_color = ClearColorConfig::Default;
    commands
        .entity(*entity)
        .remove::<(DistanceFog, AmbientLight, Hdr)>();
}

#[cfg(test)]
mod tests {
    use bevy::state::app::StatesPlugin;

    use super::*;

    fn go_to(app: &mut App, screen: Screen) {
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(screen);
        app.update();
    }

    #[test]
    fn menus_get_the_camera_back_as_it_was() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin))
            .init_state::<Screen>()
            .init_resource::<VoxelViewSettings>()
            .add_plugins(plugin);
        let camera = app.world_mut().spawn(Camera3d::default()).id();
        app.update();
        let before = app.world().entity(camera).archetype().id();

        // Twice, as players may play again.
        for _ in 0..2 {
            go_to(&mut app, Screen::Gameplay);
            let entity = app.world().entity(camera);
            let fog = entity.get::<DistanceFog>().unwrap().color;
            let background = &entity.get::<Camera>().unwrap().clear_color;
            assert!(matches!(background, ClearColorConfig::Custom(sky) if *sky == fog));
            let mut suns = app.world_mut().query::<&DirectionalLight>();
            assert_eq!(suns.iter(app.world()).count(), 1);

            go_to(&mut app, Screen::Title);
            let entity = app.world().entity(camera);
            assert_eq!(entity.archetype().id(), before);
            let background = &entity.get::<Camera>().unwrap().clear_color;
            assert!(matches!(background, ClearColorConfig::Default));
            assert_eq!(suns.iter(app.world()).count(), 0);
        }
    }
}
