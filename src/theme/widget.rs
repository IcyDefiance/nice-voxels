//! Helper functions for creating common widgets.

use std::borrow::Cow;

use bevy::{
    ecs::system::IntoObserverSystem,
    prelude::*,
    text::{EditableText, TextCursorStyle},
    ui_widgets::{Activate, ScrollArea, TextInput},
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

/// A list of [`list_row`]s that scrolls when it's long.
pub fn list() -> impl Scene {
    bsn! {
        #List
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(10),
            max_height: percent(50),
            overflow: Overflow::scroll_y(),
        }
        ScrollArea
    }
}

/// A row of a [`list`], for [`list_text`] and buttons.
pub fn list_row() -> impl Scene {
    bsn! {
        #ListRow
        Node {
            width: px(1100),
            // The list scrolls instead of squeezing its rows.
            flex_shrink: 0.0,
            padding: {px(12).all()},
            column_gap: px(12),
            align_items: AlignItems::Center,
        }
        BackgroundColor(FIELD_BACKGROUND)
    }
}

/// The lines of text in a [`list_row`]. Takes the space that the buttons leave.
pub fn list_text() -> impl Scene {
    bsn! {
        #ListText
        Node {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_basis: px(0),
        }
    }
}

/// A large rounded button with text, and what it does.
pub fn button<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
) -> impl Scene {
    sized_button(text, action, vec2(380.0, 80.0), 40.0, BorderRadius::MAX)
}

/// A button that fits next to others in a row.
pub fn button_medium<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
) -> impl Scene {
    sized_button(text, action, vec2(180.0, 56.0), 32.0, BorderRadius::MAX)
}

/// A small square button for a single character.
pub fn button_small<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
) -> impl Scene {
    sized_button(text, action, vec2(30.0, 30.0), 40.0, BorderRadius::ZERO)
}

fn sized_button<M: 'static>(
    text: impl Into<String>,
    action: impl IntoObserverSystem<Activate, M, ()> + Clone + Sync,
    size: Vec2,
    font_size: f32,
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
                TextFont { font_size: px(font_size) }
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
