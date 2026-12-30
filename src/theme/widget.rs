//! Helper functions for creating common widgets.

use std::borrow::Cow;

use bevy::{
    ecs::system::IntoObserverSystem,
    prelude::*,
    text::{EditableText, TextCursorStyle},
    ui_widgets::{Activate, TextInput},
};

use crate::theme::{interaction::InteractionPalette, palette::*};

/// A root UI node that fills the window and centers its content.
pub fn ui_root(name: impl Into<Cow<'static, str>>) -> impl Scene {
    let name = name.into();
    bsn! {
        Name::new(name)
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            flex_direction: FlexDirection::Column,
            row_gap: px(20),
        }
        // Don't block picking events for other UI roots.
        Pickable::IGNORE
    }
}

/// A simple header label. Bigger than [`label`].
pub fn header(text: impl Into<String>) -> impl Scene {
    bsn! {
        #Header
        Text(text)
        TextFont { font_size: px(40.0) }
        TextColor(HEADER_TEXT)
    }
}

/// A simple text label.
pub fn label(text: impl Into<String>) -> impl Scene {
    bsn! {
        #Label
        Text(text)
        TextFont { font_size: px(24.0) }
        TextColor(LABEL_TEXT)
    }
}

/// A label for details.
pub fn small_label(text: impl Into<String>) -> impl Scene {
    bsn! {
        #SmallLabel
        Text(text)
        TextFont { font_size: px(18.0) }
        TextColor(BUTTON_TEXT)
    }
}

/// A large rounded button with text, and what it does.
pub fn button<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
) -> impl Scene {
    sized_button(text, action, vec2(380.0, 80.0), BorderRadius::MAX)
}

/// A button that fits next to others in a row.
pub fn button_medium<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
) -> impl Scene {
    sized_button(text, action, vec2(180.0, 56.0), BorderRadius::MAX)
}

/// A small square button for a single character.
pub fn button_small<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
) -> impl Scene {
    sized_button(text, action, vec2(30.0, 30.0), BorderRadius::ZERO)
}

fn sized_button<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
    size: Vec2,
    border_radius: BorderRadius,
) -> impl Scene {
    let text = text.into();
    bsn! {
        #Button
        Node
        Children [
            #ButtonInner
            Node {
                width: px(size.x),
                height: px(size.y),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: border_radius,
            }
            BackgroundColor(BUTTON_BACKGROUND)
            InteractionPalette {
                none: BUTTON_BACKGROUND,
                hovered: BUTTON_HOVERED_BACKGROUND,
                pressed: BUTTON_PRESSED_BACKGROUND,
            }
            Children [
                #ButtonText
                Text(text)
                TextFont { font_size: px(40.0) }
                TextColor(BUTTON_TEXT)
                // So that the mouse is over the button, not its text.
                Pickable::IGNORE
            ]
            @on(action)
        ]
    }
}

/// A field to type a line of text in. Add [`AutoFocus`](bevy::input_focus::AutoFocus) to one of a
/// menu's fields to give it the keyboard's focus.
pub fn text_field(text: impl Into<String>) -> impl Scene {
    let text = EditableText {
        max_characters: Some(100),
        ..EditableText::new(text.into())
    };
    bsn! {
        #TextField
        Node {
            width: px(480),
            padding: {px(12).all()},
            border: {px(2).all()},
        }
        BackgroundColor(FIELD_BACKGROUND)
        BorderColor::all(BUTTON_BACKGROUND)
        TextInput
        ~{text}
        TextLayout { linebreak: LineBreak::NoWrap }
        TextFont { font_size: px(28.0) }
        TextColor(BUTTON_TEXT)
        TextCursorStyle
    }
}
