//! The steps of an activity (SCR-04): what the canvas shows once an activity is
//! opened, a chain from Start through each step in order. A click selects a step,
//! the Details panel sets its type, duration and animation event, and the Project
//! panel lists the step types to add. Each change is an undoable edit of the
//! activity, and the rules here keep each step valid.
use bevy::input_focus::InputFocus;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{EditableText, TextEdit};
use bevy::ui_widgets::Activate;
use bevy::window::PrimaryWindow;
use noetic::noetic_core::model::{Activity, GoToTarget, Step, StepKind};
use thiserror::Error;

use super::BrainGraphs;
use super::activity::{ActivityChange, activity_edit};
use super::camera::GraphView;
use super::details::BrainDetails;
use super::library::LibraryRoot;
use super::model::NodeKind;
use super::view::BrainCanvas;
use crate::app::{Area, EditorSet};
use crate::i18n::tr;
use crate::project::{EditorCommand, Project};
use crate::shell::ToastRequest;
use crate::theme::{
    Tooltip, UiItem, button, named_button, readout, text_dim, text_field, tool_button,
};

// ==== Config =================================================================

/// How far the pointer may move between press and release for a click, in pixels.
const CLICK_SLOP_PX: f32 = 4.0;
/// The shortest and longest a step may last, in seconds (API-BRN-017).
pub(super) const STEP_MIN_S: f32 = 0.1;
pub(super) const STEP_MAX_S: f32 = 120.0;
/// How long a new step lasts, at least and at most, in seconds.
const NEW_STEP_S: (f32, f32) = (2.0, 4.0);
/// How much one click of − or + changes a duration, in seconds.
const SECS_STEP: f32 = 0.5;
/// The longest animation event the field takes.
const ANIM_MAX_CHARS: usize = 40;
/// The space between the parts of a row.
const ROW_GAP_PX: f32 = 4.0;
/// The step types on offer, in the order of the library and of − and +.
pub(super) const STEP_KINDS: [StepKind; 28] = [
    StepKind::Wander,
    StepKind::GoTo(GoToTarget::Food),
    StepKind::GoTo(GoToTarget::Water),
    StepKind::GoTo(GoToTarget::Shelter),
    StepKind::GoTo(GoToTarget::MarkSpot),
    StepKind::GoTo(GoToTarget::Mud),
    StepKind::GoTo(GoToTarget::Rival),
    StepKind::Sniff,
    StepKind::Watch,
    StepKind::Eat,
    StepKind::Drink,
    StepKind::Rest,
    StepKind::Groom,
    StepKind::Dig,
    StepKind::Mark,
    StepKind::Wallow,
    StepKind::Rub,
    StepKind::Fight,
    StepKind::Sing,
    StepKind::Perch,
    StepKind::GoTo(GoToTarget::Friend),
    StepKind::Gather,
    StepKind::Build,
    StepKind::Trade,
    StepKind::Guard,
    StepKind::Talk,
    StepKind::Share,
    StepKind::Teach,
];

// ==== Plugin =================================================================

/// Selects, shows and edits the steps while an activity is open.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (
            select_step_on_click,
            commit_anim_on_enter,
            fill_step_details,
            fill_step_library,
            fill_anim_field,
        )
            .chain()
            .in_set(EditorSet::Views)
            .run_if(in_state(Area::Brain)),
    )
    .add_observer(edit_step_on_click);
}

// ==== Errors =================================================================

/// ERR Why a step setting is refused (API-BRN-017).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(super) enum StepError {
    /// The duration is outside 0.1–120 s, or its least is above its most.
    #[error("the duration is out of range")]
    Range,
    /// The animation event is not `snake_case`.
    #[error("the animation event is not snake_case")]
    AnimName,
}

// ==== Components =============================================================

/// SCR-04-04 A step drawn on the canvas: its place in the activity.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct StepBlock(pub usize);

/// SCR-03-10 The button that opens the steps of the selected activity.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct OpenSteps;

/// A part of the step details or of the step library, written again on a change.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct StepPart;

/// SCR-04-08 The animation event field of the selected step: the event it shows.
#[derive(Component, Debug, Clone, PartialEq, Eq, Default)]
struct AnimField(String);

/// What a button of the step details or library does.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
enum StepAction {
    /// SCR-04-09 Removes the selected step.
    #[default]
    Delete,
    /// SCR-04-06 Steps the type of the selected step.
    KindBy(i8),
    /// SCR-04-07 Moves the least duration by this much.
    LeastBy(f32),
    /// SCR-04-07 Moves the most duration by this much.
    MostBy(f32),
    /// SCR-04-05 Adds a step of this type at the end.
    Add(StepKind),
}

// ==== Systems ================================================================

/// A click on a step selects it, on the background clears the selection.
fn select_step_on_click(
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<&Hovered, With<BrainCanvas>>,
    steps: Query<(&StepBlock, &Hovered)>,
    mut view: ResMut<GraphView>,
    mut pressed: Local<Option<(Vec2, Option<usize>)>>,
) {
    if view.open_activity.is_none() {
        return;
    }
    let cursor = window.cursor_position();
    if mouse.just_pressed(MouseButton::Left) && canvas.0 {
        let on = steps
            .iter()
            .find(|(_, hovered)| hovered.0)
            .map(|(StepBlock(index), _)| *index);
        *pressed = cursor.map(|at| (at, on));
    }
    if !mouse.just_released(MouseButton::Left) {
        return;
    }
    if let (Some((at, on)), Some(now)) = (pressed.take(), cursor)
        && at.distance(now) <= CLICK_SLOP_PX
        && view.selected_step != on
    {
        view.selected_step = on;
    }
}

/// API-BRN-014 Writes the details of the selected step of the open activity, or
/// how to edit steps when none is selected.
fn fill_step_details(
    mut commands: Commands,
    view: Res<GraphView>,
    project: Res<Project>,
    root: Single<(Entity, Ref<BrainDetails>)>,
    parts: Query<(Entity, &ChildOf), With<StepPart>>,
    mut shown: Local<Option<(Option<String>, Option<usize>)>>,
) {
    let (root, details) = *root;
    let now = (view.open_activity.clone(), view.selected_step);
    if shown.as_ref() == Some(&now) && !project.is_changed() && !details.is_added() {
        return;
    }
    *shown = Some(now);
    for (part, parent) in &parts {
        if parent.parent() == root {
            commands.entity(part).despawn();
        }
    }
    let Some((name, activity)) = open_activity(&view, &project) else {
        return;
    };
    let part = |commands: &mut Commands, scene: Entity| {
        commands.entity(scene).insert((StepPart, ChildOf(root)));
    };
    let Some((index, step)) = view
        .selected_step
        .and_then(|index| activity.steps.get(index).map(|step| (index, step)))
    else {
        let title = tr("SCR-04.title").replace("{item}", &name);
        let line = commands.spawn_scene(words_line(title)).id();
        part(&mut commands, line);
        let help = commands
            .spawn_scene(words_line(tr("SCR-04.help").to_string()))
            .id();
        part(&mut commands, help);
        return;
    };
    let title = tr("SCR-04-04.title_of")
        .replace("{n}", &(index + 1).to_string())
        .replace("{item}", &format!("{:?}", step.do_));
    let line = commands.spawn_scene(words_line(title)).id();
    part(&mut commands, line);
    let rows = [
        (
            "SCR-04-06",
            "SCR-04-06.label",
            format!("{:?}", step.do_),
            StepAction::KindBy(-1),
            StepAction::KindBy(1),
        ),
        (
            "SCR-04-07",
            "SCR-04-07.least",
            format!("{:.1} s", step.secs.0),
            StepAction::LeastBy(-SECS_STEP),
            StepAction::LeastBy(SECS_STEP),
        ),
        (
            "SCR-04-07",
            "SCR-04-07.most",
            format!("{:.1} s", step.secs.1),
            StepAction::MostBy(-SECS_STEP),
            StepAction::MostBy(SECS_STEP),
        ),
    ];
    for (item, label, value, less, more) in rows {
        let row = commands
            .spawn_scene(value_row(tr(label).to_string(), value))
            .id();
        part(&mut commands, row);
        for (key, action) in [("SCR-04.less", less), ("SCR-04.more", more)] {
            commands
                .spawn_scene(step_button(key, item))
                .insert((action, ChildOf(row)));
        }
    }
    let heading = commands.spawn_scene(text_dim("SCR-04-08.label")).id();
    part(&mut commands, heading);
    let anim = step.anim.clone().unwrap_or_default();
    let field = commands
        .spawn_scene(anim_field())
        .insert(AnimField(anim))
        .id();
    part(&mut commands, field);
    let delete = commands.spawn_scene(delete_step_button()).id();
    part(&mut commands, delete);
}

/// SCR-04-05 Lists the step types in the Project panel while an activity is open.
fn fill_step_library(
    mut commands: Commands,
    view: Res<GraphView>,
    root: Single<(Entity, Ref<LibraryRoot>)>,
    parts: Query<(Entity, &ChildOf), With<StepPart>>,
    mut shown: Local<Option<Option<String>>>,
) {
    let (root, library) = *root;
    if shown.as_ref() == Some(&view.open_activity) && !library.is_added() {
        return;
    }
    *shown = Some(view.open_activity.clone());
    for (part, parent) in &parts {
        if parent.parent() == root {
            commands.entity(part).despawn();
        }
    }
    if view.open_activity.is_none() {
        return;
    }
    let header = commands.spawn_scene(step_library_header()).id();
    commands.entity(header).insert((StepPart, ChildOf(root)));
    for kind in STEP_KINDS {
        let row = commands.spawn_scene(step_row(format!("{kind:?}"))).id();
        commands
            .entity(row)
            .insert((StepAction::Add(kind), StepPart, ChildOf(root)));
    }
}

/// API-BRN-017 Enter in the animation event field sets the event of the selected
/// step, if it is `snake_case` or empty; anything else is refused with a toast.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn commit_anim_on_enter(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<InputFocus>,
    inputs: Query<(&EditableText, &ChildOf)>,
    fields: Query<(), With<AnimField>>,
    view: Res<GraphView>,
    project: Res<Project>,
    mut history: MessageWriter<EditorCommand>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    if !keys.just_pressed(KeyCode::Enter) {
        return;
    }
    let typed = focus
        .get()
        .and_then(|entity| inputs.get(entity).ok())
        .filter(|(_, parent)| fields.contains(parent.parent()))
        .map(|(text, _)| text.value().to_string());
    let Some(typed) = typed else {
        return;
    };
    match check_anim(&typed) {
        Ok(anim) => {
            if let Some(change) = change_selected(&view, &project, |step| step.anim = anim) {
                history.write(change);
            }
        }
        Err(_) => {
            toasts.write(ToastRequest {
                words: tr("SCR-04-08.invalid").to_string(),
                undo: None,
            });
        }
    }
}

/// Shows the selected step's animation event in its field as it opens.
fn fill_anim_field(
    mut inputs: Query<(&mut EditableText, &ChildOf), Added<EditableText>>,
    fields: Query<&AnimField>,
) {
    for (mut text, parent) in &mut inputs {
        if let Ok(AnimField(anim)) = fields.get(parent.parent()) {
            text.editor.set_text(anim);
            text.queue_edit(TextEdit::TextEnd(false));
        }
    }
}

/// API-BRN-014, API-BRN-008, API-BRN-009, API-BRN-017 A step button was clicked:
/// Open steps shows the selected activity's steps, the selected step changes type or
/// duration, or goes, or a step joins the end of the activity.
fn edit_step_on_click(
    activate: On<Activate>,
    actions: Query<&StepAction>,
    opens: Query<(), With<OpenSteps>>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    mut view: ResMut<GraphView>,
    mut history: MessageWriter<EditorCommand>,
) {
    if opens.contains(activate.entity) {
        let activity = view
            .species
            .as_deref()
            .and_then(|name| graphs.by_species.get(name))
            .zip(view.selected)
            .and_then(
                |(graph, id)| match graph.nodes.get(&id).map(|node| &node.kind) {
                    Some(NodeKind::Activity(activity)) => Some(activity.clone()),
                    _ => None,
                },
            );
        if activity.is_some() {
            view.open_activity = activity;
            view.selected_step = None;
            view.fitted = false;
        }
        return;
    }
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    let change = match *action {
        StepAction::Add(kind) => change_activity(&view, &project, |activity| {
            activity.steps.push(new_step(kind));
        }),
        StepAction::Delete => {
            let index = view.selected_step;
            let change = change_activity(&view, &project, |activity| {
                if let Some(index) = index.filter(|&index| index < activity.steps.len()) {
                    activity.steps.remove(index);
                }
            });
            view.selected_step = None;
            change
        }
        StepAction::KindBy(by) => change_selected(&view, &project, |step| {
            step.do_ = step_through(&STEP_KINDS, step.do_, by);
        }),
        StepAction::LeastBy(by) => change_selected(&view, &project, |step| {
            if let Ok(secs) = check_secs(step.secs.0 + by, step.secs.1) {
                step.secs = secs;
            }
        }),
        StepAction::MostBy(by) => change_selected(&view, &project, |step| {
            if let Ok(secs) = check_secs(step.secs.0, step.secs.1 + by) {
                step.secs = secs;
            }
        }),
    };
    if let Some(change) = change {
        history.write(change);
    }
}

// ==== Helpers ================================================================

/// The name and settings of the activity open in the canvas, if one is.
fn open_activity(view: &GraphView, project: &Project) -> Option<(String, Activity)> {
    let name = view.open_activity.clone()?;
    let species = project.species.get(view.species.as_deref()?)?;
    let activity = species.activities.get(&name)?.clone();
    Some((name, activity))
}

/// The edit that makes `change` on the open activity, if one is open.
fn change_activity(
    view: &GraphView,
    project: &Project,
    change: impl FnOnce(&mut Activity),
) -> Option<EditorCommand> {
    let species = view.species.as_deref()?;
    let (name, mut activity) = open_activity(view, project)?;
    change(&mut activity);
    Some(activity_edit(species, ActivityChange::Set(name, activity)))
}

/// The edit that makes `change` on the selected step of the open activity.
fn change_selected(
    view: &GraphView,
    project: &Project,
    change: impl FnOnce(&mut Step),
) -> Option<EditorCommand> {
    let index = view.selected_step?;
    change_activity(view, project, |activity| {
        if let Some(step) = activity.steps.get_mut(index) {
            change(step);
        }
    })
}

/// The step type `by` steps from `current` in `all`, going round at either end.
fn step_through(all: &[StepKind], current: StepKind, by: i8) -> StepKind {
    let len = all.len().max(1);
    let at = all.iter().position(|&entry| entry == current).unwrap_or(0);
    // a list of a few entries, so its length fits an isize
    let next = (at as isize + isize::from(by)).rem_euclid(len as isize);
    all.get(next.unsigned_abs()).copied().unwrap_or(current)
}

/// API-BRN-017 step 1 The duration `(least, most)` if a step may last it: both within
/// `STEP_MIN_S` and `STEP_MAX_S`, the least not above the most.
pub(super) fn check_secs(least: f32, most: f32) -> Result<(f32, f32), StepError> {
    let fits = |secs: f32| (STEP_MIN_S..=STEP_MAX_S).contains(&secs);
    if fits(least) && fits(most) && least <= most {
        Ok((least, most))
    } else {
        Err(StepError::Range)
    }
}

/// API-BRN-017 step 2 The animation event `typed`, trimmed: none when empty, or the
/// name when it is `snake_case` (lowercase letters, digits and underscores, starting
/// with a letter).
pub(super) fn check_anim(typed: &str) -> Result<Option<String>, StepError> {
    let name = typed.trim();
    if name.is_empty() {
        return Ok(None);
    }
    let starts_with_letter = name.chars().next().is_some_and(|c| c.is_ascii_lowercase());
    let snake = name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if starts_with_letter && snake {
        Ok(Some(name.to_string()))
    } else {
        Err(StepError::AnimName)
    }
}

/// A new step of `kind`, with the default duration and no animation event.
pub(super) fn new_step(kind: StepKind) -> Step {
    Step {
        do_: kind,
        secs: NEW_STEP_S,
        anim: None,
        ability: None,
    }
}

// ---- scenes -----------------------------------------------------------------

/// A line of words in the details.
fn words_line(words: String) -> impl Scene {
    bsn! {
        @readout()
        Text(words)
    }
}

/// A value of the step details: its name, then the value; its − and + join it.
fn value_row(label: String, value: String) -> impl Scene {
    bsn! {
        Node {
            align_items: AlignItems::Center,
            column_gap: px(ROW_GAP_PX),
        }
        Children [
            @readout()
            Text(label)
            Node { flex_grow: 1.0 }
            --
            @readout()
            Text(value)
        ]
    }
}

/// A − or + button of a step value, carrying `item`.
fn step_button(key: &'static str, item: &'static str) -> impl Scene {
    bsn! {
        @tool_button(key)
        UiItem(item)
        Tooltip
    }
}

/// SCR-04-08 The animation event field of the selected step.
fn anim_field() -> impl Scene {
    bsn! {
        @text_field(ANIM_MAX_CHARS)
        #txtAnimEvent
        UiItem("SCR-04-08")
    }
}

/// SCR-04-09 The button that removes the selected step.
fn delete_step_button() -> impl Scene {
    bsn! {
        @button("SCR-04-09.label", false)
        #btnDeleteStep
        UiItem("SCR-04-09")
        Tooltip
        StepAction::Delete
    }
}

/// SCR-04-05 The heading of the step library.
fn step_library_header() -> impl Scene {
    bsn! {
        @text_dim("SCR-04-05.label")
        #accStepLib
        UiItem("SCR-04-05")
    }
}

/// A row of the step library, naming the step type.
fn step_row(name: String) -> impl Scene {
    bsn! {
        @named_button(name)
        UiItem("SCR-04-05")
        Tooltip
        Node { justify_content: JustifyContent::Start }
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    /// UT-034 The buttons of the step details and library carry their External
    /// Design item and a tooltip, with their words in the table.
    #[test]
    fn every_step_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(step_button("SCR-04.less", "SCR-04-06"));
        assert_controls_explained(step_button("SCR-04.more", "SCR-04-07"));
        assert_controls_explained(delete_step_button());
        assert_controls_explained(step_row(String::new()));
    }

    // ---- check_secs ---------------------------------------------------------

    /// UT-014 A least duration above the most is refused.
    #[test]
    fn a_least_above_the_most_is_refused() {
        assert_eq!(check_secs(5.0, 2.0), Err(StepError::Range));
    }

    /// UT-015 The two ends of the range are fine.
    #[test]
    fn the_ends_of_the_range_are_fine() {
        assert_eq!(
            check_secs(STEP_MIN_S, STEP_MAX_S),
            Ok((STEP_MIN_S, STEP_MAX_S))
        );
    }

    // ---- check_anim ---------------------------------------------------------

    /// UT-139 An animation event is `snake_case` or empty; spaces around it go.
    #[test]
    fn an_animation_event_is_snake_case_or_empty() {
        assert_eq!(check_anim(" hop "), Ok(Some("hop".to_string())));
        assert_eq!(check_anim("look_up_2"), Ok(Some("look_up_2".to_string())));
        assert_eq!(check_anim(""), Ok(None));
        assert_eq!(check_anim("Hop"), Err(StepError::AnimName));
        assert_eq!(check_anim("2hop"), Err(StepError::AnimName));
    }
}
