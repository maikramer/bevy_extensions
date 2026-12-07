//! MOD-049 Tooltips (POP-02-01): resting the pointer on a control for a moment shows
//! what it is and what it does, near the pointer and inside the window.
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::app::EditorSet;
use crate::theme::{TOOLTIP_W_PX, Tooltip, UiItem, tooltip_card};

// ==== Config =================================================================

/// How long the pointer rests on a control before its tooltip shows, in real seconds.
const DELAY_S: f32 = 0.45;
/// How far from the pointer the tooltip sits, right and down.
const OFFSET_PX: Vec2 = Vec2::new(12.0, 16.0);
/// How tall a tooltip of three short lines is, to keep it inside the window before
/// it has been laid out.
const TOOLTIP_H_PX: f32 = 96.0;

// ==== Plugin =================================================================

/// Shows the tooltip of the hovered control with the other overlays.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<TooltipState>()
        .add_systems(Update, show_tooltip.in_set(EditorSet::Overlay));
}

// ==== Resources ==============================================================

/// The control under the pointer, how long it has been there, and its tooltip once
/// shown. A click hides the tooltip until the pointer moves to another control.
#[derive(Resource, Debug, Default)]
struct TooltipState {
    target: Option<Entity>,
    rested_s: f32,
    card: Option<Entity>,
    dismissed: bool,
}

// ==== Systems ================================================================

/// API-APP-005 Shows the tooltip of the control the pointer has rested on for
/// `DELAY_S`, and hides it when the pointer leaves or clicks. It counts `Time<Real>`,
/// so it works while the simulation is paused.
fn show_tooltip(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    controls: Query<(Entity, &Hovered, &UiItem), With<Tooltip>>,
    mut state: ResMut<TooltipState>,
) {
    let hovered = controls.iter().find(|(_, hovered, _)| hovered.0);
    let target = hovered.map(|(entity, ..)| entity);
    let clicked = mouse.get_just_pressed().next().is_some();
    if target != state.target || clicked {
        if let Some(card) = state.card.take() {
            commands.entity(card).despawn();
        }
        state.dismissed = clicked && target == state.target;
        state.target = target;
        state.rested_s = 0.0;
    }
    let (Some((_, _, UiItem(item))), Some(cursor)) = (hovered, window.cursor_position()) else {
        return;
    };
    state.rested_s += time.delta_secs();
    if state.card.is_none() && !state.dismissed && state.rested_s >= DELAY_S {
        let at = tooltip_at(cursor, window.size());
        state.card = Some(commands.spawn_scene(tooltip_card(item, at)).id());
    }
}

// ==== Helpers ================================================================

/// Where a tooltip goes for the pointer at `cursor` in a window of `window` pixels:
/// right of and below the pointer, flipped left or up where it would leave the window.
fn tooltip_at(cursor: Vec2, window: Vec2) -> Vec2 {
    let size = Vec2::new(TOOLTIP_W_PX, TOOLTIP_H_PX);
    let mut at = cursor + OFFSET_PX;
    if at.x + size.x > window.x {
        at.x = cursor.x - OFFSET_PX.x - size.x;
    }
    if at.y + size.y > window.y {
        at.y = cursor.y - OFFSET_PX.y - size.y;
    }
    at.max(Vec2::ZERO)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- tooltip_at ---------------------------------------------------------

    /// UT-137 A tooltip sits right of and below the pointer, flips left at the right
    /// edge and up at the bottom edge, and never leaves the top left corner.
    #[test]
    fn a_tooltip_stays_inside_the_window() {
        let window = Vec2::new(1280.0, 720.0);
        let middle = window / 2.0;
        assert_eq!(tooltip_at(middle, window), middle + OFFSET_PX);
        let right = Vec2::new(window.x - 1.0, middle.y);
        assert!(tooltip_at(right, window).x + TOOLTIP_W_PX <= right.x);
        let bottom = Vec2::new(middle.x, window.y - 1.0);
        assert!(tooltip_at(bottom, window).y + TOOLTIP_H_PX <= bottom.y);
        let tiny = Vec2::new(TOOLTIP_W_PX / 2.0, TOOLTIP_H_PX / 2.0);
        assert!(tooltip_at(tiny, tiny).cmpge(Vec2::ZERO).all());
    }
}
