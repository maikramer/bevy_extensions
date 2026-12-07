//! MOD-047 What the frame reads out from the simulation: the world clock, the status
//! bar, the caption of the play button and the speed that is lit.
use bevy::prelude::*;

use crate::app::EditorSet;
use crate::i18n::{tr, tr_n};
use crate::sim_host::{SimHost, TimeControl};
use crate::theme::{ButtonVariant, highlight};

// ==== Config =================================================================

/// Minutes in one hour and in one day, for the clock.
const MINUTES_PER_HOUR: f32 = 60.0;
const MINUTES_PER_DAY: u32 = 24 * 60;

// ==== Plugin =================================================================

/// Keeps the readouts in step with the simulation, with the other views.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (show_clock, show_status, show_play_state, light_speed)
            .run_if(resource_changed::<SimHost>)
            .in_set(EditorSet::Views),
    );
}

// ==== Components =============================================================

/// SCR-01-06 The world clock of the top bar.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ClockText;

/// SCR-01-21 The text of the status bar.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct StatusText;

// ==== Systems ================================================================

/// API-APP-007 Shows the hour of the simulated day.
fn show_clock(host: Res<SimHost>, mut text: Single<&mut Text, With<ClockText>>) {
    set_text(&mut text, clock_text(host.world.env.clock.hour));
}

/// API-APP-007 Says whether the simulation runs, and how many animals and species it
/// has.
fn show_status(host: Res<SimHost>, mut text: Single<&mut Text, With<StatusText>>) {
    let run = if host.running {
        "SCR-01-21.running"
    } else {
        "SCR-01-21.paused"
    };
    let status = [
        tr(run).to_string(),
        tr_n("SCR-01-21.animals", host.world.agents.len()),
        tr_n("SCR-01-21.species", host.world.species.len()),
    ]
    .join(" · ");
    set_text(&mut text, status);
}

/// API-SIM-001 step 2 The play button offers what a click does: Pause while the
/// simulation runs, Run while it is paused.
fn show_play_state(
    host: Res<SimHost>,
    buttons: Query<(&TimeControl, &Children)>,
    mut texts: Query<&mut Text>,
) {
    let caption = if host.running {
        "SCR-01-03.pause"
    } else {
        "SCR-01-03.run"
    };
    for (control, children) in &buttons {
        if *control != TimeControl::PlayPause {
            continue;
        }
        for &child in children {
            if let Ok(mut text) = texts.get_mut(child) {
                set_text(&mut text, tr(caption).to_string());
            }
        }
    }
}

/// API-SIM-003 Lights the speed the simulation runs at.
fn light_speed(host: Res<SimHost>, mut buttons: Query<(&TimeControl, &mut ButtonVariant)>) {
    for (control, mut variant) in &mut buttons {
        if let TimeControl::Speed(speed) = *control {
            let lit = highlight((speed - host.speed).abs() <= f32::EPSILON);
            // written only on a change, so the button restyles only then
            if *variant != lit {
                *variant = lit;
            }
        }
    }
}

// ==== Helpers ================================================================

/// Writes `new` into `text` only when it differs, so an unchanged text is not laid
/// out again.
fn set_text(text: &mut Text, new: String) {
    if text.0 != new {
        text.0 = new;
    }
}

/// The hour of the day as `hh:mm`.
fn clock_text(hour: f32) -> String {
    // the clock keeps 0 ≤ hour < 24, so the minutes fit a u32
    let minutes = (hour.max(0.0) * MINUTES_PER_HOUR) as u32 % MINUTES_PER_DAY;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- clock_text ---------------------------------------------------------

    /// UT-138 The clock shows hours and minutes with two digits each, and the last
    /// minute of the day is 23:59.
    #[test]
    fn the_clock_reads_hh_mm() {
        assert_eq!(clock_text(8.5), "08:30");
        assert_eq!(clock_text(0.0), "00:00");
        assert_eq!(clock_text(23.999), "23:59");
    }
}
