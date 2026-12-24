//! Shows the other players as simple shapes: a coloured capsule for the body, and a small box in
//! front of the eye that shows where they look.

use bevy::prelude::*;
use nice_voxels_multiplayer::{
    client::LocalPlayer,
    protocol::{Player, PlayerPose},
};

use crate::{AppSystems, screens::Screen};

const RADIUS: f32 = 0.3;
const HEIGHT: f32 = 1.8;
/// From the bottom of the body to the eye.
const EYE_HEIGHT: f32 = 1.6;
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

/// The part that turns up and down with the player's eye.
#[derive(Component)]
struct Head(Entity);

fn add_bodies(
    mut commands: Commands,
    local: Res<LocalPlayer>,
    players: Query<(Entity, &Player, &PlayerPose), Without<Head>>,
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
        let capsule = meshes.add(Capsule3d::new(RADIUS, HEIGHT - 2.0 * RADIUS));
        let visor = meshes.add(Cuboid::new(0.4, 0.15, 0.3));
        let head = commands.spawn((Transform::default(), Visibility::default()));
        let head = head.id();
        commands.entity(head).with_child((
            Mesh3d(visor),
            MeshMaterial3d(marker),
            Transform::from_xyz(0.0, 0.0, -RADIUS),
        ));
        commands
            .entity(entity)
            .insert((
                Name::new("Player"),
                Head(head),
                body_transform(pose),
                Visibility::default(),
            ))
            .with_child((
                Mesh3d(capsule),
                MeshMaterial3d(body),
                Transform::from_xyz(0.0, HEIGHT / 2.0 - EYE_HEIGHT, 0.0),
            ))
            .add_child(head);
    }
}

/// At the eye, turned sideways but never up or down.
fn body_transform(pose: &PlayerPose) -> Transform {
    Transform::from_translation(pose.eye).with_rotation(Quat::from_rotation_y(pose.yaw))
}

fn move_bodies(
    time: Res<Time>,
    mut bodies: Query<(&PlayerPose, &Head, &mut Transform)>,
    mut heads: Query<&mut Transform, Without<Head>>,
) {
    let blend = 1.0 - (-time.delta_secs() / SMOOTHING).exp();
    for (pose, head, mut body) in &mut bodies {
        if !pose.is_valid() {
            continue;
        }
        let target = body_transform(pose);
        if body.translation.distance(target.translation) > JUMP {
            *body = target;
        } else {
            body.translation = body.translation.lerp(target.translation, blend);
            body.rotation = body.rotation.slerp(target.rotation, blend);
        }
        if let Ok(mut head) = heads.get_mut(head.0) {
            let pitch = Quat::from_rotation_x(pose.pitch);
            head.rotation = head.rotation.slerp(pitch, blend);
        }
    }
}
