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
/// How quickly a body follows its player, in seconds. Hides the steps between updates.
const SMOOTHING: f32 = 0.06;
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

/// The parts of a body that move by themselves.
#[derive(Component)]
struct Parts {
    /// Turns up and down with the player's eye.
    head: Entity,
    /// Shrinks when crouching.
    torso: Entity,
}

fn add_bodies(
    mut commands: Commands,
    local: Res<LocalPlayer>,
    players: Query<(Entity, &Player, &PlayerPose), Without<Parts>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (entity, player, pose) in &players {
        if player.0 == local.0 || !pose.is_valid() {
            continue;
        }
        // Colours far apart for players who join one after another.
        let hue = (player.0.0 as f32 * 137.5) % 360.0;
        let body = materials.add(Color::hsl(hue, 0.7, 0.55));
        let marker = materials.add(Color::srgb(0.05, 0.05, 0.05));
        let capsule = meshes.add(Capsule3d::new(RADIUS, HEIGHT as f32 - 2.0 * RADIUS));
        let visor = meshes.add(Cuboid::new(0.4, 0.15, 0.3));
        let torso = commands
            .spawn((Mesh3d(capsule), MeshMaterial3d(body), torso_transform(pose)))
            .id();
        let head = commands
            .spawn((head_transform(pose), Visibility::default()))
            .with_child((
                Mesh3d(visor),
                MeshMaterial3d(marker),
                Transform::from_xyz(0.0, 0.0, -RADIUS),
            ))
            .id();
        commands
            .entity(entity)
            .insert((
                Name::new("Player"),
                Parts { head, torso },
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
    Transform::from_xyz(0.0, height as f32 / 2.0, 0.0).with_scale(Vec3::new(
        1.0,
        (height / HEIGHT) as f32,
        1.0,
    ))
}

fn move_bodies(
    time: Res<Time>,
    mut bodies: Query<(&PlayerPose, &Parts, &mut Transform)>,
    mut parts: Query<&mut Transform, Without<Parts>>,
) {
    let blend = 1.0 - (-time.delta_secs() / SMOOTHING).exp();
    for (pose, of, mut body) in &mut bodies {
        if !pose.is_valid() {
            continue;
        }
        let target = body_transform(pose);
        if body.translation.distance(target.translation) > JUMP {
            *body = target;
        } else {
            blend_towards(&mut body, target, blend);
        }
        for (part, target) in [
            (of.head, head_transform(pose)),
            (of.torso, torso_transform(pose)),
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
