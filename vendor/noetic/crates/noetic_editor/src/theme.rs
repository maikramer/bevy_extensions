//! The one place the editor builds Feathers widgets, with the default dark theme
//! unchanged (DP-05): the Feathers API moves between Bevy versions, and this file
//! absorbs it. Every helper takes an i18n key, never the words.
use bevy::feathers::controls::{
    FeathersButton, FeathersTextInput, FeathersTextInputContainer, FeathersToolButton,
};
use bevy::feathers::display::{caption, label, label_dim};
use bevy::feathers::theme::{ThemeBackgroundColor, ThemeBorderColor};
use bevy::feathers::tokens;
use bevy::prelude::*;

use crate::i18n::tr;

/// How a button is drawn; a system sets it to light up the selected one.
pub(crate) use bevy::feathers::controls::ButtonVariant;

// ==== Config =================================================================

/// How wide a tooltip grows before its text wraps.
pub(crate) const TOOLTIP_W_PX: f32 = 280.0;
/// The space inside a tooltip and between its lines.
const TOOLTIP_PAD_PX: f32 = 8.0;
const TOOLTIP_GAP_PX: f32 = 2.0;
/// The line around a tooltip.
const TOOLTIP_LINE_PX: f32 = 1.0;
/// How tall a bar is.
const METER_H_PX: f32 = 6.0;
/// Overlays draw above every panel, and dialogs below the overlays, so a tooltip or
/// a toast still shows over a dialog.
pub(crate) const OVERLAY_Z: i32 = 100;
pub(crate) const DIALOG_Z: i32 = OVERLAY_Z - 10;

// ==== Components =============================================================

/// CMP-12 The External Design item an entity of the UI is, such as `"SCR-01-16"`, so
/// a test or a review can go from the screen to the design and back.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct UiItem(pub &'static str);

/// CMP-11 A control that explains itself on hover: the title, what it is and what it
/// does, from the keys `<item>.title`, `<item>.what` and `<item>.effect` of its
/// `UiItem`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Tooltip;

// ==== Widgets ================================================================

/// A line of text in the main colour.
pub(crate) fn text(key: &'static str) -> impl Scene {
    label(tr(key))
}

/// A line of text in the dimmed colour, for headers and secondary facts.
pub(crate) fn text_dim(key: &'static str) -> impl Scene {
    label_dim(tr(key))
}

/// A text the code fills in and keeps up to date, such as the clock.
pub(crate) fn readout() -> impl Scene {
    label("")
}

/// A bar that fills from the left, such as a need of an animal; `set_meter` fills it.
pub(crate) fn meter() -> impl Scene {
    bsn! {
        Node {
            flex_grow: 1.0,
            height: px(METER_H_PX),
        }
        ThemeBackgroundColor(tokens::SLIDER_BG)
        Children [
            Node {
                width: percent(0),
                height: percent(100),
            }
            ThemeBackgroundColor(tokens::SLIDER_BAR)
        ]
    }
}

/// A `meter` already filled to `value`, from 0 to 1, for a bar that is built again
/// whenever its value changes instead of kept up to date.
pub(crate) fn meter_at(value: f32) -> impl Scene {
    let fill = value.clamp(0.0, 1.0) * 100.0;
    bsn! {
        Node {
            flex_grow: 1.0,
            height: px(METER_H_PX),
        }
        ThemeBackgroundColor(tokens::SLIDER_BG)
        Children [
            Node {
                width: {percent(fill)},
                height: percent(100),
            }
            ThemeBackgroundColor(tokens::SLIDER_BAR)
        ]
    }
}

/// Fills the bar of a `meter` to `value`, from 0 to 1.
pub(crate) fn set_meter(fill: &mut Node, value: f32) {
    let width = percent(value.clamp(0.0, 1.0) * 100.0);
    if fill.width != width {
        fill.width = width;
    }
}

/// A button with a caption, in the accent colour while `selected`: the area shown, a
/// panel that is open.
pub(crate) fn button(key: &'static str, selected: bool) -> impl Scene {
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(tr(key)) },
            @variant: {ButtonVariant::selected(selected)},
        }
    }
}

/// A button whose caption is `words`, already in the user's language: a name the
/// user gave, such as an activity's.
pub(crate) fn named_button(words: String) -> impl Scene {
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(words.clone()) },
            @variant: {ButtonVariant::selected(false)},
        }
    }
}

/// A one-line text field of at most `max_characters`; its text is set and read on
/// the `EditableText` of its child.
pub(crate) fn text_field(max_characters: usize) -> impl Scene {
    bsn! {
        @FeathersTextInputContainer
        Children [
            @FeathersTextInput {
                @max_characters: {max_characters},
            }
        ]
    }
}

/// A small button with no background until hovered, for a panel header.
pub(crate) fn tool_button(key: &'static str) -> impl Scene {
    bsn! {
        @FeathersToolButton {
            @caption: bsn! { @caption(tr(key)) },
            @variant: ButtonVariant::Plain,
        }
    }
}

/// POP-02-01 The tooltip of `item` at `at` (pixels from the top left of the window):
/// its title, then what it is and what it does, dimmed.
pub(crate) fn tooltip_card(item: &'static str, at: Vec2) -> impl Scene {
    let title = item_text(item, "title");
    let what = item_text(item, "what");
    let effect = item_text(item, "effect");
    bsn! {
        Node {
            position_type: PositionType::Absolute,
            left: px(at.x),
            top: px(at.y),
            max_width: px(TOOLTIP_W_PX),
            flex_direction: FlexDirection::Column,
            row_gap: px(TOOLTIP_GAP_PX),
            padding: UiRect::all(px(TOOLTIP_PAD_PX)),
            border: UiRect::all(px(TOOLTIP_LINE_PX)),
        }
        GlobalZIndex(OVERLAY_Z)
        ThemeBackgroundColor(tokens::MENU_BG)
        ThemeBorderColor(tokens::MENU_BORDER)
        Children [
            @label(title)
            --
            @label_dim(what)
            --
            @label_dim(effect)
        ]
    }
}

/// Lights up a button while `selected`.
pub(crate) fn highlight(selected: bool) -> ButtonVariant {
    ButtonVariant::selected(selected)
}

// ==== Helpers ================================================================

/// One part of what the External Design says about `item`.
fn item_text(item: &str, part: &str) -> String {
    tr(&format!("{item}.{part}")).to_string()
}

// ==== Tests ==================================================================

/// What the tests of every area check on the scenes they spawn.
#[cfg(test)]
pub(crate) mod testing {
    use bevy::prelude::*;
    use bevy::scene::ScenePlugin;
    use bevy::ui_widgets::Button;

    use super::{Tooltip, UiItem};
    use crate::i18n::tr;

    /// UT-034 Spawns `scene` without a window and checks that every button in it
    /// carries its External Design item and a tooltip, and that the table has the
    /// words of that tooltip.
    pub(crate) fn assert_controls_explained(scene: impl Scene) {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            ScenePlugin,
        ));
        // the labels name their font, so the asset type has to exist
        app.init_asset::<Font>();
        let world = app.world_mut();
        if let Err(error) = world.spawn_scene(scene) {
            panic!("the scene spawns: {error:?}");
        }
        let mut controls = world.query_filtered::<(Option<&UiItem>, Has<Tooltip>), With<Button>>();
        let found: Vec<_> = controls.iter(world).collect();
        assert!(!found.is_empty(), "the scene has buttons");
        for (item, has_tooltip) in found {
            let Some(UiItem(id)) = item else {
                panic!("a button without a UiItem");
            };
            assert!(has_tooltip, "{id} has no tooltip");
            for part in ["title", "what", "effect"] {
                let key = format!("{id}.{part}");
                assert_ne!(tr(&key), key, "the table lacks {key}");
            }
        }
    }
}
