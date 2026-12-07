//! MOD-046 Switching areas: a rail button sets the area, and the rail lights the area
//! shown; each area spawns its own view in the main view.
use bevy::prelude::*;
use bevy::ui_widgets::Activate;

use crate::app::Area;
use crate::theme::{ButtonVariant, highlight};

// ==== Plugin =================================================================

/// Switches areas on a rail click and keeps the rail in step.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Update, light_area.run_if(state_changed::<Area>))
        .add_observer(set_area_on_click);
}

// ==== Components =============================================================

/// A rail button: the area it opens.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct GoToArea(pub Area);

/// CMP-16 The root of the view an area spawns in the main view; leaving the area
/// despawns it.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AreaView(pub Area);

// ==== Systems ================================================================

/// API-APP-001 A rail button was clicked: the editor switches to its area.
fn set_area_on_click(
    activate: On<Activate>,
    buttons: Query<&GoToArea>,
    mut next: ResMut<NextState<Area>>,
) {
    if let Ok(GoToArea(area)) = buttons.get(activate.entity) {
        next.set(*area);
    }
}

/// API-APP-001 step 4 Lights the rail button of the area shown.
fn light_area(area: Res<State<Area>>, mut buttons: Query<(&GoToArea, &mut ButtonVariant)>) {
    for (GoToArea(target), mut variant) in &mut buttons {
        *variant = highlight(target == area.get());
    }
}
