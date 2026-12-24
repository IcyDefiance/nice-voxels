//! Building and digging: aiming at the world, the build mode and material, and turning clicks
//! into [`EditRequest`]s.
//!
//! This is the client side. It only reads the world; every change goes to the simulation as a
//! command, which is all that networking will need to send.

use bevy::prelude::*;
use nice_voxels_world::{
    AIR, ChunkSource, EditCommand, EditOp, EditShape, Voxel, material, raycast,
};

use crate::{
    AppSystems, PausableSystems,
    screens::Screen,
    simulation::{EditRequest, SimWorld},
    theme::widget,
    voxel_world::{VOXEL_SIZE, look_around},
};

/// How far the player can reach, in metres from the camera.
pub const REACH: f32 = 4.5;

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
                .after(look_around)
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

/// The material to place, as an index into [`material::PLACEABLE`].
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct SelectedMaterial(pub usize);

impl SelectedMaterial {
    pub fn voxel(self) -> Voxel {
        material::PLACEABLE[self.0]
    }
}

/// What the player is aiming at, if anything is within reach.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct Target(pub Option<Aim>);

#[derive(Clone, Copy, Debug)]
pub struct Aim {
    /// What a removal would clear.
    pub remove: EditShape,
    /// Where a placement would go: across the face aimed at.
    pub place: Option<EditShape>,
}

/// The key for each material in [`material::PLACEABLE`].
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

fn pick_material(keys: Res<ButtonInput<KeyCode>>, mut selected: ResMut<SelectedMaterial>) {
    if let Some(i) = MATERIAL_KEYS.iter().position(|&k| keys.just_pressed(k)) {
        selected.0 = i;
    }
}

/// Casts a ray from the camera through the voxels, not the meshes.
fn find_target(
    world: Res<SimWorld>,
    mode: Res<BuildMode>,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    mut target: ResMut<Target>,
) {
    let origin = camera.translation() / VOXEL_SIZE;
    let solid = |p| world.0.voxel(0, p) != AIR;
    let hit = raycast(origin, *camera.forward(), REACH / VOXEL_SIZE, solid);
    target.0 = hit.map(|hit| {
        let across = (hit.normal != IVec3::ZERO).then_some(hit.voxel + hit.normal);
        match *mode {
            BuildMode::Voxel => Aim {
                remove: EditShape::Voxel(hit.voxel),
                place: across.map(EditShape::Voxel),
            },
            BuildMode::Block => Aim {
                remove: EditShape::Block(EditShape::block_of(hit.voxel)),
                place: across.map(|p| EditShape::Block(EditShape::block_of(p))),
            },
        }
    });
}

fn request_edits(
    buttons: Res<ButtonInput<MouseButton>>,
    target: Res<Target>,
    selected: Res<SelectedMaterial>,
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
        && let Some(shape) = aim.place
    {
        requests.write(EditRequest(EditCommand {
            shape,
            op: EditOp::Place(selected.voxel()),
        }));
    }
}

fn clear_target(mut target: ResMut<Target>) {
    target.0 = None;
}

/// Outlines what a click would change: bright for removing, faint for placing.
fn draw_target(target: Res<Target>, mut gizmos: Gizmos) {
    let Some(aim) = target.0 else {
        return;
    };
    let outline = |gizmos: &mut Gizmos, shape: EditShape, color: Color, grow: f32| {
        let (min, max) = shape.bounds();
        let (min, max) = (min.as_vec3() * VOXEL_SIZE, max.as_vec3() * VOXEL_SIZE);
        // A little larger than the voxels, so the lines aren't hidden in their faces.
        let transform = Transform::from_translation((min + max) / 2.0)
            .with_scale(max - min + grow * VOXEL_SIZE);
        gizmos.cube(transform, color);
    };
    outline(&mut gizmos, aim.remove, Color::srgb(1.0, 1.0, 1.0), 0.04);
    if let Some(place) = aim.place {
        outline(&mut gizmos, place, Color::srgba(1.0, 0.9, 0.3, 0.5), -0.04);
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
    mut label: Single<&mut Text, With<BuildLabel>>,
) {
    let mode = match *mode {
        BuildMode::Block => "1 m blocks",
        BuildMode::Voxel => "0.25 m voxels",
    };
    let text = format!(
        "{mode} (Tab)  ·  {} ({})  ·  Left click removes, right click places",
        material::name(selected.voxel()),
        selected.0 + 1,
    );
    if label.0 != text {
        label.0 = text;
    }
}

#[cfg(test)]
mod tests {
    use bevy::state::app::StatesPlugin;
    use nice_voxels_world::Terrain;

    use super::*;
    use crate::simulation::{self, WorldSettings};

    /// The simulation, and the editing systems that don't need a window.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin))
            .init_state::<Screen>()
            .configure_sets(
                Update,
                (AppSystems::RecordInput, AppSystems::Simulate).chain(),
            )
            .add_plugins(simulation::plugin)
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<BuildMode>()
            .init_resource::<SelectedMaterial>()
            .init_resource::<Target>()
            .add_systems(
                Update,
                (switch_mode, pick_material, find_target, request_edits)
                    .chain()
                    .in_set(AppSystems::RecordInput),
            );
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Gameplay);
        app.update();
        app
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
        let settings = *app.world().resource::<WorldSettings>();
        let ground = Terrain::new(settings.seed, settings.relief).height(10, 10);
        let world = app.world().resource::<SimWorld>().0.clone();
        // 2 m above the ground, looking straight down.
        let eye = Vec3::new(10.5, ground as f32 + 8.5, 10.5) * VOXEL_SIZE;
        app.world_mut().spawn((
            Camera3d::default(),
            GlobalTransform::from(
                Transform::from_translation(eye).looking_to(Vec3::NEG_Y, Vec3::Z),
            ),
        ));
        app.update();
        let Some(aim) = app.world().resource::<Target>().0 else {
            panic!("the ground should be within reach");
        };
        let (min, max) = aim.place.unwrap().bounds();
        assert!(
            min.y <= ground && ground < max.y,
            "the block goes on the ground"
        );

        // Pick wood, then place a 1 m block on the ground.
        tap(&mut app, KeyCode::Digit5);
        tap(&mut app, MouseButton::Right);
        // The block fills only the air in its cell, above the grass.
        let top = IVec3::new(10, max.y - 1, 10);
        assert_eq!(world.voxel(0, top), material::WOOD);
        assert_eq!(
            world.voxel(0, IVec3::new(10, ground - 1, 10)),
            material::GRASS
        );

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
    fn nothing_out_of_reach() {
        let mut app = app();
        app.world_mut().spawn((
            Camera3d::default(),
            GlobalTransform::from(
                Transform::from_xyz(0.0, 10_000.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
            ),
        ));
        app.update();
        assert!(app.world().resource::<Target>().0.is_none());
    }
}
