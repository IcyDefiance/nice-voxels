//! Building and digging: aiming at the world, the build mode and material, and turning clicks
//! into [`EditRequest`]s.
//!
//! This only reads the world. Every change is a command that the client shows at once and sends to
//! the server.

use bevy::prelude::*;
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::{
    client::{self, EditRequest, LocalPlayer, SimWorld},
    movement::PredictedPlayer,
    protocol::{Player, PlayerPose},
};
use nice_voxels_world::{
    AIR, ChunkSource, EditCommand, EditOp, EditShape, REACH, VOXEL_SIZE_F32, Voxel, raycast,
};

use crate::{AppSystems, PausableSystems, screens::Screen, theme::widget};

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<BuildMode>()
        .init_resource::<SelectedMaterial>()
        .init_resource::<Target>();
    app.add_systems(OnEnter(Screen::Gameplay), spawn_hud.spawn());
    app.add_systems(OnExit(Screen::Gameplay), clear_target);
    app.add_systems(
        Update,
        (
            (switch_mode, pick_material, find_target, request_edits)
                .chain()
                .in_set(AppSystems::RecordInput),
            (draw_target, update_label).in_set(AppSystems::Update),
        )
            .in_set(PausableSystems)
            .run_if(in_state(Screen::Gameplay).and_then(resource_exists::<SimWorld>)),
    );
}

/// Which grid the player builds on.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuildMode {
    /// 1 m blocks of 4×4×4 voxels, on the 1 m grid.
    #[default]
    Block,
    /// Single 0.25 m voxels.
    Voxel,
}

/// The material to place, as an index into those that players can place.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct SelectedMaterial(pub usize);

impl SelectedMaterial {
    /// Its number and name. `None` if there are no materials to place.
    pub fn get(self, registered: &Registered) -> Option<(Voxel, &str)> {
        let (voxel, material) = registered.0.materials().placeable().nth(self.0)?;
        Some((voxel, &material.name))
    }
}

/// What the player is aiming at, if anything is within reach.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct Target(pub Option<Aim>);

#[derive(Clone, Copy, Debug)]
pub struct Aim {
    /// What a removal would clear.
    pub remove: EditShape,
    /// The placement a click would make: across the face aimed at.
    pub place: Option<EditCommand>,
    /// Whether a player stands where the placement would go, so it can't be made.
    pub blocked: bool,
}

/// The keys for the first materials that players can place. There's no way to pick others yet.
const MATERIAL_KEYS: [KeyCode; 8] = [
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
];

fn switch_mode(keys: Res<ButtonInput<KeyCode>>, mut mode: ResMut<BuildMode>) {
    if keys.just_pressed(KeyCode::Tab) {
        *mode = match *mode {
            BuildMode::Block => BuildMode::Voxel,
            BuildMode::Voxel => BuildMode::Block,
        };
    }
}

fn pick_material(
    keys: Res<ButtonInput<KeyCode>>,
    registered: Res<Registered>,
    mut selected: ResMut<SelectedMaterial>,
) {
    let pressed = MATERIAL_KEYS.iter().position(|&k| keys.just_pressed(k));
    let picked = pressed.map(SelectedMaterial);
    if let Some(picked) = picked.filter(|p| p.get(&registered).is_some()) {
        *selected = picked;
    }
}

/// Casts a ray from the camera through the voxels, not the meshes. The camera may lag behind the
/// body, so what it hits must also be within reach of the body, which is what the server checks.
fn find_target(
    world: Res<SimWorld>,
    registered: Res<Registered>,
    mode: Res<BuildMode>,
    selected: Res<SelectedMaterial>,
    camera: Single<&Transform, With<Camera3d>>,
    own: Res<PredictedPlayer>,
    id: Res<LocalPlayer>,
    players: Query<(&Player, &PlayerPose)>,
    mut target: ResMut<Target>,
) {
    let origin = camera.translation / VOXEL_SIZE_F32;
    let solid = |p| world.0.voxel(0, p) != AIR;
    let hit = raycast(origin, *camera.forward(), REACH, solid);
    target.0 = hit.and_then(|hit| {
        let across = (hit.normal != IVec3::ZERO).then_some(hit.voxel + hit.normal);
        let (remove, place) = match *mode {
            BuildMode::Voxel => (EditShape::Voxel(hit.voxel), across.map(EditShape::Voxel)),
            BuildMode::Block => {
                let block = |p| EditShape::Block(EditShape::block_of(p));
                (block(hit.voxel), across.map(block))
            }
        };
        if !own.state().can_reach(remove) {
            return None;
        }
        let material = selected.get(&registered).map(|(voxel, _)| voxel);
        let place = place
            .filter(|&shape| own.state().can_reach(shape))
            .zip(material)
            .map(|(shape, voxel)| EditCommand {
                shape,
                op: EditOp::Place(voxel),
            });
        let blocked =
            place.is_some_and(|command| client::fills_a_player(&command, &own, *id, players));
        Some(Aim {
            remove,
            place,
            blocked,
        })
    });
}

fn request_edits(
    buttons: Res<ButtonInput<MouseButton>>,
    target: Res<Target>,
    mut requests: MessageWriter<EditRequest>,
) {
    let Some(aim) = target.0 else {
        return;
    };
    if buttons.just_pressed(MouseButton::Left) {
        requests.write(EditRequest(EditCommand {
            shape: aim.remove,
            op: EditOp::Remove,
        }));
    }
    if buttons.just_pressed(MouseButton::Right)
        && !aim.blocked
        && let Some(place) = aim.place
    {
        requests.write(EditRequest(place));
    }
}

fn clear_target(mut target: ResMut<Target>) {
    target.0 = None;
}

/// Outlines what a click would change: bright for removing, and faint for placing, or red if someone
/// is in the way.
fn draw_target(target: Res<Target>, mut gizmos: Gizmos) {
    let Some(aim) = target.0 else {
        return;
    };
    let outline = |gizmos: &mut Gizmos, shape: EditShape, color: Color, grow: f32| {
        let (min, max) = shape.bounds();
        let (min, max) = (
            min.as_vec3() * VOXEL_SIZE_F32,
            max.as_vec3() * VOXEL_SIZE_F32,
        );
        // A little larger than the voxels, so the lines aren't hidden in their faces.
        let transform = Transform::from_translation((min + max) / 2.0)
            .with_scale(max - min + grow * VOXEL_SIZE_F32);
        gizmos.cube(transform, color);
    };
    outline(&mut gizmos, aim.remove, Color::srgb(1.0, 1.0, 1.0), 0.04);
    if let Some(place) = aim.place {
        let color = if aim.blocked {
            Color::srgb(1.0, 0.1, 0.1)
        } else {
            Color::srgba(1.0, 0.9, 0.3, 0.5)
        };
        outline(&mut gizmos, place.shape, color, -0.04);
    }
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
    use nice_voxels_base::terrain::Hills;
    use nice_voxels_multiplayer::client::WorldSettings;

    use super::*;
    use crate::session::{self, Play, WorldChoice};

    /// A world played alone, and the editing systems that don't need a window.
    fn app() -> App {
        let mut app = session::test_app();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<BuildMode>()
            .init_resource::<SelectedMaterial>()
            .init_resource::<Target>()
            .add_systems(
                Update,
                (switch_mode, pick_material, find_target, request_edits)
                    .chain()
                    .in_set(AppSystems::RecordInput)
                    .run_if(resource_exists::<SimWorld>),
            );
        session::play(app.world_mut(), Play::Alone(WorldChoice::Unsaved));
        session::update_until(&mut app, |app| app.world().contains_resource::<SimWorld>());
        // Only there does the server hear where the player is.
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Gameplay);
        app
    }

    /// The height of the untouched ground.
    fn ground(app: &App, x: i32, z: i32) -> i32 {
        let settings = app.world().resource::<WorldSettings>();
        Hills::new(
            settings.seed,
            settings.relief,
            [2, 3, 4, 5].map(Voxel::from_number),
        )
        .height(x, z)
    }

    /// Presses a key or button for one update.
    fn tap<T: Copy + Eq + std::hash::Hash + Send + Sync + 'static>(app: &mut App, input: T) {
        app.world_mut()
            .resource_mut::<ButtonInput<T>>()
            .press(input);
        app.update();
        let mut buttons = app.world_mut().resource_mut::<ButtonInput<T>>();
        buttons.release(input);
        buttons.clear();
    }

    #[test]
    fn clicks_place_and_remove_where_the_camera_looks() {
        let mut app = app();
        let ground = ground(&app, 10, 10);
        let world = app.world().resource::<SimWorld>().0.clone();
        let registry = app.world().resource::<Registered>().0.clone();
        let id = |at| &*registry.materials().get(world.voxel(0, at)).unwrap().id;
        // 2 m above the ground, looking straight down.
        let eye = Vec3::new(10.5, ground as f32 + 8.5, 10.5) * VOXEL_SIZE_F32;
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_translation(eye).looking_to(Vec3::NEG_Y, Vec3::Z),
        ));
        app.update();
        let Some(aim) = app.world().resource::<Target>().0 else {
            panic!("the ground should be within reach");
        };
        let (min, max) = aim.place.unwrap().shape.bounds();
        assert!(
            min.y <= ground && ground < max.y,
            "the block goes on the ground"
        );

        // Pick wood, then place a 1 m block on the ground.
        tap(&mut app, KeyCode::Digit5);
        tap(&mut app, MouseButton::Right);
        // The block fills only the air in its cell, above the grass.
        let top = IVec3::new(10, max.y - 1, 10);
        assert_eq!(id(top), "base:wood");
        assert_eq!(id(IVec3::new(10, ground - 1, 10)), "base:grass");

        // Switch to 0.25 m voxels and remove the top voxel of the block.
        tap(&mut app, KeyCode::Tab);
        assert_eq!(*app.world().resource::<BuildMode>(), BuildMode::Voxel);
        app.update();
        let below = world.voxel(0, top - IVec3::Y);
        tap(&mut app, MouseButton::Left);
        assert_eq!(world.voxel(0, top), AIR);
        // Only that one voxel.
        assert_eq!(world.voxel(0, top - IVec3::Y), below);
    }

    #[test]
    fn nothing_goes_where_the_player_stands() {
        let mut app = app();
        let player = *app.world().resource::<PredictedPlayer>().state();
        let world = app.world().resource::<SimWorld>().0.clone();
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_translation(player.eye().as_vec3()).looking_to(Vec3::NEG_Y, Vec3::Z),
        ));
        app.update();
        let aim = app.world().resource::<Target>().0.unwrap();
        assert!(aim.blocked && aim.place.is_some());
        tap(&mut app, MouseButton::Right);
        assert_eq!(world.edited_count(), 0);
        // Digging there is fine.
        tap(&mut app, MouseButton::Left);
        assert!(world.edited_count() > 0);
    }

    #[test]
    fn nothing_out_of_reach() {
        let mut app = app();
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(0.0, 10_000.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        ));
        app.update();
        assert!(app.world().resource::<Target>().0.is_none());

        // Right in front of the camera, but not of the body.
        let ground = ground(&app, 100, 100);
        let eye = Vec3::new(100.5, ground as f32 + 4.5, 100.5) * VOXEL_SIZE_F32;
        let world = app.world_mut();
        let mut cameras = world.query_filtered::<&mut Transform, With<Camera3d>>();
        cameras.single_mut(world).unwrap().translation = eye;
        app.update();
        assert!(app.world().resource::<Target>().0.is_none());
    }
}
