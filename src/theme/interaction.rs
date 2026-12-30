//! How buttons react to the mouse: their colours, their sounds, and reporting clicks.

use bevy::{prelude::*, ui_widgets::Activate};

use crate::{asset_tracking::LoadResource, audio::sound_effect};

pub(super) fn plugin(app: &mut App) {
    app.load_resource::<InteractionAssets>()
        .add_observer(on_over)
        .add_observer(on_out)
        .add_observer(on_press)
        .add_observer(on_release)
        .add_observer(on_click);
}

/// Makes an entity a button: its [`BackgroundColor`] follows the mouse, it makes sounds, and it
/// triggers [`Activate`] when it's clicked with the left mouse button.
#[derive(Component, Clone, Default)]
pub struct InteractionPalette {
    pub none: Color,
    pub hovered: Color,
    pub pressed: Color,
}

#[derive(Resource, Asset, Clone, TypePath)]
struct InteractionAssets {
    #[dependency]
    hover: Handle<AudioSource>,
    #[dependency]
    click: Handle<AudioSource>,
}

impl FromWorld for InteractionAssets {
    fn from_world(world: &mut World) -> Self {
        let assets = world.resource::<AssetServer>();
        Self {
            hover: assets.load("audio/sound_effects/button_hover.ogg"),
            click: assets.load("audio/sound_effects/button_click.ogg"),
        }
    }
}

type Buttons<'w, 's> = Query<'w, 's, (&'static InteractionPalette, &'static mut BackgroundColor)>;

fn on_over(
    over: On<PointerOver>,
    mut buttons: Buttons,
    sounds: Option<Res<InteractionAssets>>,
    mut commands: Commands,
) {
    let Ok((palette, mut color)) = buttons.get_mut(over.event_target()) else {
        return;
    };
    color.0 = palette.hovered;
    if let Some(sounds) = sounds {
        commands.spawn_scene(sound_effect(sounds.hover.clone()));
    }
}

fn on_out(out: On<PointerOut>, mut buttons: Buttons) {
    if let Ok((palette, mut color)) = buttons.get_mut(out.event_target()) {
        color.0 = palette.none;
    }
}

fn on_press(press: On<PointerPress>, mut buttons: Buttons) {
    if press.button == PointerButton::Primary
        && let Ok((palette, mut color)) = buttons.get_mut(press.event_target())
    {
        color.0 = palette.pressed;
    }
}

fn on_release(release: On<PointerRelease>, mut buttons: Buttons) {
    if release.button == PointerButton::Primary
        && let Ok((palette, mut color)) = buttons.get_mut(release.event_target())
    {
        color.0 = palette.hovered;
    }
}

fn on_click(
    click: On<PointerClick>,
    buttons: Query<(), With<InteractionPalette>>,
    sounds: Option<Res<InteractionAssets>>,
    mut commands: Commands,
) {
    let entity = click.event_target();
    if click.button != PointerButton::Primary || !buttons.contains(entity) {
        return;
    }
    if let Some(sounds) = sounds {
        commands.spawn_scene(sound_effect(sounds.click.clone()));
    }
    commands.trigger(Activate { entity });
}

#[cfg(test)]
mod tests {
    use bevy::{
        camera::NormalizedRenderTarget,
        input::InputPlugin,
        picking::{
            InteractionPlugin, PickingPlugin,
            backend::{HitData, PointerHits},
            pointer::{Location, PointerAction, PointerId, PointerInput},
        },
    };

    use super::*;

    #[derive(Resource, Default)]
    struct Activated(usize);

    /// Runs a frame with the mouse over the button or not, after it does something.
    fn frame(app: &mut App, button: Option<Entity>, action: Option<PointerAction>) {
        let target = NormalizedRenderTarget::None {
            width: 1,
            height: 1,
        };
        if let Some(action) = action {
            let location = Location {
                target,
                position: Vec2::ZERO,
            };
            let input = PointerInput::new(PointerId::Mouse, location, action);
            app.world_mut().write_message(input);
        }
        let hit = HitData::new(Entity::PLACEHOLDER, 0.0, None, None);
        let picks = button.map(|button| (button, hit)).into_iter().collect();
        let hits = PointerHits::new(PointerId::Mouse, picks, 0.0);
        app.world_mut().write_message(hits);
        app.update();
    }

    #[test]
    fn buttons_react_to_the_left_mouse_button() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            crate::asset_tracking::test_assets(),
            InputPlugin,
            PickingPlugin,
            InteractionPlugin,
            crate::asset_tracking::plugin,
        ))
        .init_asset::<AudioSource>()
        .add_plugins(plugin)
        .init_resource::<Activated>();
        app.world_mut().spawn(PointerId::Mouse);
        let palette = InteractionPalette {
            none: Color::srgb(1.0, 0.0, 0.0),
            hovered: Color::srgb(0.0, 1.0, 0.0),
            pressed: Color::srgb(0.0, 0.0, 1.0),
        };
        let button = app
            .world_mut()
            .spawn((palette.clone(), BackgroundColor(palette.none)))
            .observe(|_: On<Activate>, mut activated: ResMut<Activated>| activated.0 += 1)
            .id();
        let over = Some(button);
        let press = |button| Some(PointerAction::Press(button));
        let release = |button| Some(PointerAction::Release(button));

        let moved = Some(PointerAction::Move { delta: Vec2::ONE });
        for (over, action, color, activated) in [
            (None, moved, palette.none, 0),
            (over, moved, palette.hovered, 0),
            (over, press(PointerButton::Primary), palette.pressed, 0),
            (over, release(PointerButton::Primary), palette.hovered, 1),
            (over, press(PointerButton::Secondary), palette.hovered, 1),
            (over, release(PointerButton::Secondary), palette.hovered, 1),
            // Let go somewhere else.
            (over, press(PointerButton::Primary), palette.pressed, 1),
            (None, moved, palette.none, 1),
            (None, release(PointerButton::Primary), palette.none, 1),
        ] {
            frame(&mut app, over, action);
            let now = app.world().get::<BackgroundColor>(button).unwrap().0;
            assert_eq!(now, color, "{action:?}");
            assert_eq!(
                app.world().resource::<Activated>().0,
                activated,
                "{action:?}"
            );
        }
    }
}
