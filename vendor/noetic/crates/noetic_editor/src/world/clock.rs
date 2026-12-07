//! The day of the World (SCR-05-15, SCR-05-16): buttons that jump the clock to a time
//! of day, and the length of a day in real minutes, in a row under the map.
use bevy::feathers::theme::ThemeBackgroundColor;
use bevy::feathers::tokens;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::world::{
    Clock, DAY_LENGTHS_MIN, day_length_min, set_day_length, set_hour,
};

use super::{TOOLBAR_GAP_PX, TOOLBAR_PAD_PX};
use crate::app::Area;
use crate::sim_host::SimHost;
use crate::theme::{ButtonVariant, Tooltip, UiItem, button, highlight, text_dim};

// ==== Config =================================================================

/// The hours the time shortcuts jump to (API-WLD-018).
const MORNING_H: f32 = 7.0;
const NOON_H: f32 = 12.0;
const AFTERNOON_H: f32 = 16.0;
const NIGHT_H: f32 = 22.0;
/// How close two day lengths are to count as the same, in minutes.
const SAME_LENGTH_MIN: f32 = 1e-3;

// ==== Plugin =================================================================

/// Runs the day row of the World and lights the day length in use.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Update, light_day_length.run_if(in_state(Area::World)))
        .add_observer(control_clock_on_click);
}

// ==== Components =============================================================

/// A button of the day row.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ClockControl {
    /// SCR-05-15 Jumps the clock to a time of day.
    #[default]
    Morning,
    Noon,
    Afternoon,
    Night,
    /// SCR-05-16 Makes a day last this many real minutes.
    DayLength(u32),
}

// ==== Systems ================================================================

/// API-SIM-005 Lights the day length the world runs at.
fn light_day_length(host: Res<SimHost>, mut buttons: Query<(&ClockControl, &mut ButtonVariant)>) {
    let current = day_length_min(&host.world.env.clock);
    for (control, mut variant) in &mut buttons {
        if let ClockControl::DayLength(minutes) = *control {
            // a few dozen minutes at most, so the cast to f32 is exact
            let lit = highlight((minutes as f32 - current).abs() <= SAME_LENGTH_MIN);
            if *variant != lit {
                *variant = lit;
            }
        }
    }
}

/// API-WLD-018, API-SIM-005 A button of the day row was clicked: the clock jumps to
/// its time of day, or the day takes its length.
fn control_clock_on_click(
    activate: On<Activate>,
    controls: Query<&ClockControl>,
    mut host: ResMut<SimHost>,
) {
    let Ok(control) = controls.get(activate.entity) else {
        return;
    };
    let clock = &mut host.world.env.clock;
    match *control {
        ClockControl::DayLength(minutes) => set_day_length(clock, minutes),
        preset => set_time_preset(clock, preset),
    }
}

// ==== Helpers ================================================================

/// API-WLD-018 Jumps `clock` to the hour of a time shortcut; a day length is no time
/// of day and leaves it as it was.
fn set_time_preset(clock: &mut Clock, preset: ClockControl) {
    let hour = match preset {
        ClockControl::Morning => MORNING_H,
        ClockControl::Noon => NOON_H,
        ClockControl::Afternoon => AFTERNOON_H,
        ClockControl::Night => NIGHT_H,
        ClockControl::DayLength(_) => return,
    };
    set_hour(clock, hour);
}

// ---- scenes -----------------------------------------------------------------

/// The day row: the time shortcuts, then the day lengths at its far end.
pub(super) fn day_row() -> impl Scene {
    bsn! {
        Node {
            padding: UiRect::all(px(TOOLBAR_PAD_PX)),
            column_gap: px(TOOLBAR_GAP_PX),
            row_gap: px(TOOLBAR_GAP_PX),
            align_items: AlignItems::Center,
            // a narrow window wraps the day lengths onto a line of their own instead
            // of squeezing every caption onto two
            flex_wrap: FlexWrap::Wrap,
        }
        ThemeBackgroundColor(tokens::PANE_HEADER_BG)
        Children [
            @text_dim("SCR-05-15.label")
            --
            #segTimePresets
            Node { column_gap: px(TOOLBAR_GAP_PX) }
            Children [
                @button("SCR-05-15.morning", false)
                UiItem("SCR-05-15")
                Tooltip
                ClockControl::Morning
                --
                @button("SCR-05-15.noon", false)
                UiItem("SCR-05-15")
                Tooltip
                ClockControl::Noon
                --
                @button("SCR-05-15.afternoon", false)
                UiItem("SCR-05-15")
                Tooltip
                ClockControl::Afternoon
                --
                @button("SCR-05-15.night", false)
                UiItem("SCR-05-15")
                Tooltip
                ClockControl::Night
            ]
            --
            Node { flex_grow: 1.0 }
            --
            @text_dim("SCR-05-16.label")
            --
            #selDayLength
            Node { column_gap: px(TOOLBAR_GAP_PX) }
            Children [
                @button("SCR-05-16.m5", false)
                UiItem("SCR-05-16")
                Tooltip
                ClockControl::DayLength({DAY_LENGTHS_MIN[0]})
                --
                @button("SCR-05-16.m10", false)
                UiItem("SCR-05-16")
                Tooltip
                ClockControl::DayLength({DAY_LENGTHS_MIN[1]})
                --
                @button("SCR-05-16.m20", false)
                UiItem("SCR-05-16")
                Tooltip
                ClockControl::DayLength({DAY_LENGTHS_MIN[2]})
                --
                @button("SCR-05-16.m40", false)
                UiItem("SCR-05-16")
                Tooltip
                ClockControl::DayLength({DAY_LENGTHS_MIN[3]})
            ]
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    // ---- day_row ------------------------------------------------------------

    /// UT-034 Every button of the day row carries its External Design item and a
    /// tooltip, with its words in the table.
    #[test]
    fn every_day_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(day_row());
    }
}
