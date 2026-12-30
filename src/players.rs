//! Shows the other players as simple shapes: a coloured capsule for the body, and a small box in
//! front of the eye that shows where they look.

use bevy::prelude::*;
use nice_voxels_multiplayer::{
    client::LocalPlayer,
    protocol::{Player, PlayerPose},
};
use nice_voxels_world::player::{
    eye_height,
    feel::{CROUCHED_HEIGHT, HEIGHT, WIDTH},
};

use crate::{AppSystems, screens::Screen};

const RADIUS: f32 = WIDTH as f32 / 2.0;
/// How long a body takes to glide to its player's latest place, in seconds.
///
/// The server sends one every 50 ms, more or less. This is a little longer, so that a body is still
/// moving when the next one comes, and players who move evenly also look like it.
const GLIDE: f32 = 0.075;
/// Players who move further than this at once are shown there right away.
const JUMP: f32 = 20.0;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (add_bodies, move_bodies)
            .chain()
            .in_set(AppSystems::Update)
            .run_if(in_state(Screen::Gameplay).and_then(resource_exists::<LocalPlayer>)),
    );
}

/// The shapes that show a player.
#[derive(Component)]
struct Body {
    /// Turns up and down with the player's eye.
    head: Entity,
    /// Shrinks when crouching.
    torso: Entity,
    /// Seconds until it reaches the player's latest place.
    arrives_in: f32,
}

/// Gives a body to each player who has none yet, except the one playing here.
fn add_bodies(
    mut commands: Commands,
    local: Res<LocalPlayer>,
    players: Query<(Entity, &Player, &PlayerPose), Without<Body>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (entity, player, pose) in &players {
        if player.0 == local.0 || !pose.is_valid() {
            continue;
        }

        // Colours far apart for players who join one after another.
        let hue = (player.0.0 as f32 * 137.5) % 360.0;
        let color = materials.add(Color::hsl(hue, 0.7, 0.55));
        let dark = materials.add(Color::srgb(0.05, 0.05, 0.05));
        let capsule = meshes.add(Capsule3d::new(RADIUS, HEIGHT as f32 - 2.0 * RADIUS));
        let visor = meshes.add(Cuboid::new(0.4, 0.15, 0.3));

        let torso = commands
            .spawn((
                Mesh3d(capsule),
                MeshMaterial3d(color),
                torso_transform(pose),
            ))
            .id();
        let head = commands
            .spawn((head_transform(pose), Visibility::default()))
            .with_child((
                Mesh3d(visor),
                MeshMaterial3d(dark),
                Transform::from_xyz(0.0, 0.0, -RADIUS),
            ))
            .id();
        commands
            .entity(entity)
            .insert((
                Name::new("Player"),
                Body {
                    head,
                    torso,
                    arrives_in: 0.0,
                },
                body_transform(pose),
                Visibility::default(),
            ))
            .add_children(&[head, torso]);
    }
}

/// At the feet, turned sideways but never up or down.
fn body_transform(pose: &PlayerPose) -> Transform {
    Transform::from_translation(pose.feet.as_vec3()).with_rotation(Quat::from_rotation_y(pose.yaw))
}

fn head_transform(pose: &PlayerPose) -> Transform {
    Transform::from_xyz(0.0, eye_height(pose.crouching) as f32, 0.0)
        .with_rotation(Quat::from_rotation_x(pose.pitch))
}

fn torso_transform(pose: &PlayerPose) -> Transform {
    let height = if pose.crouching {
        CROUCHED_HEIGHT
    } else {
        HEIGHT
    };
    Transform::from_xyz(0.0, height as f32 / 2.0, 0.0).with_scale(vec3(
        1.0,
        (height / HEIGHT) as f32,
        1.0,
    ))
}

fn move_bodies(
    time: Res<Time>,
    mut bodies: Query<(Ref<PlayerPose>, &mut Body, &mut Transform)>,
    mut parts: Query<&mut Transform, Without<Body>>,
) {
    let elapsed = time.delta_secs();
    for (pose, mut body, mut transform) in &mut bodies {
        if !pose.is_valid() {
            continue;
        }

        if pose.is_changed() {
            body.arrives_in = GLIDE;
        }
        // The same part of the way each time, as less of it is left.
        let blend = if elapsed < body.arrives_in {
            elapsed / body.arrives_in
        } else {
            1.0
        };
        body.arrives_in = (body.arrives_in - elapsed).max(0.0);

        let target = body_transform(&pose);
        if transform.translation.distance(target.translation) > JUMP {
            *transform = target;
        } else {
            blend_towards(&mut transform, target, blend);
        }

        for (part, target) in [
            (body.head, head_transform(&pose)),
            (body.torso, torso_transform(&pose)),
        ] {
            if let Ok(mut part) = parts.get_mut(part) {
                blend_towards(&mut part, target, blend);
            }
        }
    }
}

fn blend_towards(transform: &mut Transform, target: Transform, blend: f32) {
    transform.translation = transform.translation.lerp(target.translation, blend);
    transform.rotation = transform.rotation.slerp(target.rotation, blend);
    transform.scale = transform.scale.lerp(target.scale, blend);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::{math::DVec3, state::app::StatesPlugin, time::TimeUpdateStrategy};
    use nice_voxels_multiplayer::protocol::PlayerId;

    use super::*;

    const FPS: u32 = 120;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin))
            .insert_state(Screen::Gameplay)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .insert_resource(LocalPlayer(PlayerId(0)))
            .insert_resource(TimeUpdateStrategy::ManualDuration(
                Duration::from_secs(1) / FPS,
            ))
            .add_plugins(plugin);
        app.update();
        app
    }

    fn at(x: f64) -> PlayerPose {
        PlayerPose {
            feet: DVec3::X * x,
            ..default()
        }
    }

    fn join(app: &mut App, id: u32, pose: PlayerPose) -> Entity {
        let player = app.world_mut().spawn((Player(PlayerId(id)), pose)).id();
        app.update();
        player
    }

    fn place(app: &App, entity: Entity) -> Transform {
        *app.world().get(entity).unwrap()
    }

    #[test]
    fn others_have_bodies_until_they_leave() {
        let mut app = app();
        let own = join(&mut app, 0, at(1.0));
        let broken = join(&mut app, 1, at(f64::NAN));
        let other = join(&mut app, 2, at(5.0));
        assert!(app.world().get::<Body>(own).is_none());
        assert!(app.world().get::<Body>(broken).is_none());
        assert_eq!(place(&app, other).translation, Vec3::X * 5.0);
        let mut shapes = app.world_mut().query::<&Mesh3d>();
        assert_eq!(shapes.iter(app.world()).count(), 2);

        app.world_mut().despawn(other);
        app.update();
        assert_eq!(shapes.iter(app.world()).count(), 0);
    }

    /// However unevenly their places come.
    #[test]
    fn others_move_evenly() {
        const SPEED: f32 = 7.0;
        let mut app = app();
        let player = join(&mut app, 1, at(0.0));
        let mut before = 0.0;
        for frame in 1..240 {
            // Every 50 ms, though some come a frame late.
            let late = u32::from(frame / 6 % 3 == 0);
            if (frame - late) % 6 == 0 {
                let now = f64::from(frame - late) / f64::from(FPS);
                let pose = at(now * f64::from(SPEED));
                *app.world_mut().get_mut(player).unwrap() = pose;
            }
            app.update();
            let x = place(&app, player).translation.x;
            let speed = (x - before) * FPS as f32;
            before = x;
            // Once they're on their way.
            if frame > 30 {
                assert!((speed - SPEED).abs() < 1.5, "{speed} m/s");
                let behind = frame as f32 / FPS as f32 * SPEED - x;
                assert!((0.0..0.8).contains(&behind), "{behind} m behind");
            }
        }

        // They stop where they really are.
        let end = app
            .world()
            .get::<PlayerPose>(player)
            .unwrap()
            .feet
            .as_vec3();
        for _ in 0..FPS / 10 {
            app.update();
        }
        assert_eq!(place(&app, player).translation, end);
    }

    #[test]
    fn bodies_crouch_look_and_jump_to_far_places() {
        let mut app = app();
        let player = join(&mut app, 1, at(0.0));
        let far = PlayerPose {
            yaw: 1.0,
            pitch: 0.5,
            crouching: true,
            ..at(100.0)
        };
        *app.world_mut().get_mut(player).unwrap() = far;
        app.update();
        assert_eq!(place(&app, player), body_transform(&far));

        for _ in 0..FPS / 10 {
            app.update();
        }
        let body = app.world().get::<Body>(player).unwrap();
        assert_eq!(place(&app, body.head), head_transform(&far));
        let torso = place(&app, body.torso);
        assert_eq!(torso, torso_transform(&far));
        // Its feet stay on the ground.
        let bottom = torso.translation.y - torso.scale.y * HEIGHT as f32 / 2.0;
        assert!(bottom.abs() < 1e-6);
    }
}
