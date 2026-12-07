//! The Details panel of the Brain area (SCR-03): what the selected block is and what
//! can be set on it. Threat sets the fear threshold and the chance of each first
//! reaction, Choose its random variation, a reaction its type and the chance of each
//! next one; with nothing selected the panel says how the graph works.
use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use bevy::text::{EditableText, TextEdit};
use bevy::ui_widgets::Activate;
use noetic::noetic_core::model::{AlarmKind, Curve, FleeTarget, Need, Reaction, Species};

use super::BrainGraphs;
use super::activity::{ActivityChange, NameError, activity_edit, check_name};
use super::camera::GraphView;
use super::edit::{GraphOp, fear_threshold_edit, graph_edit};
use super::growth::{spawn_ability, spawn_species_growth};
use super::model::{BrainGraph, NodeId, NodeKind};
use super::steps::OpenSteps;
use super::view::block_words;
use crate::app::{Area, EditorSet};
use crate::i18n::tr;
use crate::project::{EditorCommand, Project};
use crate::shell::DetailsBody;
use crate::shell::ToastRequest;
use crate::theme::{Tooltip, UiItem, button, readout, text_dim, text_field, tool_button};

// ==== Config =================================================================

/// How much one click of − or + changes the fear threshold, the random variation
/// and a branch chance.
const FEAR_STEP: f32 = 5.0;
const NOISE_STEP: f32 = 0.05;
const CHANCE_STEP: i16 = 5;
const WEIGHT_STEP: f32 = 0.1;
/// The largest weight of an activity (SCR-03-15).
const WEIGHT_MAX: f32 = 2.0;
/// The longest activity name the field takes (UI-07).
const NAME_MAX_CHARS: usize = 40;
/// The needs an activity may be driven by, and the curves, in the order − and +
/// step through them (SCR-03-12, SCR-03-13).
const NEEDS: [Need; 15] = [
    Need::Hunger,
    Need::Thirst,
    Need::Fatigue,
    Need::Fear,
    Need::Safety,
    Need::Company,
    Need::Curiosity,
    Need::Boredom,
    Need::Mark,
    Need::Fight,
    Need::Sing,
    Need::Heat,
    Need::Calm,
    Need::Resources,
    Need::Distress,
];
const CURVES: [Curve; 4] = [
    Curve::Linear,
    Curve::Accelerating,
    Curve::FastStart,
    Curve::Step,
];
/// The space between the parts of the panel and between the buttons of a row.
const GAP_PX: f32 = 6.0;
const ROW_GAP_PX: f32 = 4.0;
/// The reaction types on offer (SCR-03-05), with what each does by default.
pub(super) const REACTIONS: [(&str, ReactionPreset); 10] = [
    ("SCR-03-05.freeze", ReactionPreset::Freeze),
    ("SCR-03-05.thump", ReactionPreset::Alarm(AlarmKind::Thump)),
    ("SCR-03-05.tail", ReactionPreset::Alarm(AlarmKind::TailFlag)),
    ("SCR-03-05.call", ReactionPreset::Alarm(AlarmKind::Chirp)),
    ("SCR-03-05.shout", ReactionPreset::Alarm(AlarmKind::Shout)),
    ("SCR-03-05.flee", ReactionPreset::Flee),
    ("SCR-03-05.hide", ReactionPreset::Hide),
    ("SCR-03-05.sniff", ReactionPreset::SniffAir),
    ("SCR-03-05.charge", ReactionPreset::Charge),
    ("SCR-03-05.takeoff", ReactionPreset::TakeOff),
];
/// How long a new Freeze lasts, in seconds, and where a new Flee runs.
const FREEZE_S: f32 = 2.0;
const FLEE_TO: FleeTarget = FleeTarget::Shelter;

// ==== Plugin =================================================================

/// Shows the details of the selected block while the Brain area is shown.
pub(super) fn plugin(app: &mut App) {
    // the first OnEnter runs before Startup, when there is no panel to fill yet
    app.add_systems(OnEnter(Area::Brain), spawn_details)
        .add_systems(PostStartup, spawn_details)
        .add_systems(
            Update,
            (rename_on_enter, fill_details, fill_name_field)
                .chain()
                .in_set(EditorSet::Views)
                .run_if(in_state(Area::Brain)),
        )
        .add_observer(edit_on_click);
}

// ==== Components =============================================================

/// The root of the Brain details, in the Details panel.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct BrainDetails;

/// A part of the details, written again when the selection or the brain changes.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct DetailPart;

/// SCR-03-09 The name field of an activity: the name it shows and renames.
#[derive(Component, Debug, Clone, PartialEq, Eq, Default)]
struct NameField(String);

/// What a button of the details does.
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
enum DetailAction {
    /// SCR-03-07 Removes the selected reaction.
    #[default]
    Delete,
    /// SCR-03-02 Moves the fear threshold by this much.
    FearBy(f32),
    /// SCR-03-08 Moves the random variation of Choose by this much.
    NoiseBy(f32),
    /// SCR-03-03, SCR-03-06 Moves the chance of the connection at `index` of `from`.
    ChanceBy { from: NodeId, index: usize, by: i16 },
    /// SCR-03-05 Makes the selected reaction do this.
    React(ReactionPreset),
    /// SCR-03-12 Steps the need driving the selected activity.
    NeedBy(i8),
    /// SCR-03-13 Steps the curve of the selected activity.
    CurveBy(i8),
    /// SCR-03-15 Moves the weight of the selected activity by this much.
    WeightBy(f32),
}

/// A reaction type of SCR-03-05, before its settings are filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ReactionPreset {
    Freeze,
    Alarm(AlarmKind),
    Flee,
    Hide,
    SniffAir,
    Charge,
    TakeOff,
}

impl ReactionPreset {
    /// The reaction of this type: `current` itself when it already is one, so its
    /// settings stay, or the type's defaults.
    pub(super) fn reaction(self, current: &Reaction) -> Reaction {
        if self.is(current) {
            return current.clone();
        }
        match self {
            ReactionPreset::Freeze => Reaction::Freeze { secs: FREEZE_S },
            ReactionPreset::Alarm(kind) => Reaction::Alarm(kind),
            ReactionPreset::Flee => Reaction::Flee { to: FLEE_TO },
            ReactionPreset::Hide => Reaction::Hide,
            ReactionPreset::SniffAir => Reaction::SniffAir,
            ReactionPreset::Charge => Reaction::Charge,
            ReactionPreset::TakeOff => Reaction::TakeOff,
        }
    }

    /// Whether `reaction` is of this type.
    fn is(self, reaction: &Reaction) -> bool {
        match (self, reaction) {
            (ReactionPreset::Alarm(kind), Reaction::Alarm(found)) => kind == *found,
            (ReactionPreset::Freeze, Reaction::Freeze { .. })
            | (ReactionPreset::Flee, Reaction::Flee { .. })
            | (ReactionPreset::Hide, Reaction::Hide)
            | (ReactionPreset::SniffAir, Reaction::SniffAir)
            | (ReactionPreset::Charge, Reaction::Charge)
            | (ReactionPreset::TakeOff, Reaction::TakeOff) => true,
            _ => false,
        }
    }
}

// ==== Systems ================================================================

/// Spawns the root of the Brain details in the Details panel, with the Brain view.
fn spawn_details(mut commands: Commands, details: Single<Entity, With<DetailsBody>>) {
    commands.spawn((
        BrainDetails,
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(GAP_PX),
            ..default()
        },
        DespawnOnExit(Area::Brain),
        ChildOf(*details),
    ));
}

/// API-BRN-021 Writes the details of the selected block, or how the graph works when
/// none is, whenever the selection, the graph or the species changes.
fn fill_details(
    mut commands: Commands,
    view: Res<GraphView>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    root: Single<(Entity, Ref<BrainDetails>)>,
    parts: Query<Entity, With<DetailPart>>,
    mut shown: Local<Option<(Option<String>, Option<NodeId>, Option<String>)>>,
) {
    let (root, details) = *root;
    let now = (
        view.species.clone(),
        view.selected,
        view.open_activity.clone(),
    );
    let same = shown.as_ref() == Some(&now);
    if same && !graphs.is_changed() && !project.is_changed() && !details.is_added() {
        return;
    }
    *shown = Some(now);
    for part in &parts {
        commands.entity(part).despawn();
    }
    // the steps of an open activity fill the panel instead (steps.rs)
    if view.open_activity.is_some() {
        return;
    }
    let name = view.species.clone().unwrap_or_default();
    let species = project.species.get(&name);
    let graph = graphs.by_species.get(&name);
    let selected = graph
        .zip(view.selected)
        .and_then(|(graph, id)| graph.nodes.get(&id).map(|node| (graph, id, &node.kind)));
    let Some((graph, id, kind)) = selected else {
        spawn_part(&mut commands, root, how_it_works());
        return;
    };
    let title = block_words(kind, &name, species);
    spawn_part(&mut commands, root, title_line(title));
    match kind {
        NodeKind::Threat => {
            let threshold = species.map_or(0.0, |species| species.needs.fear_threshold);
            let step = Stepper {
                item: "SCR-03-02",
                label: tr("SCR-03-02.label").to_string(),
                value: format!("{threshold:.0}"),
                less: DetailAction::FearBy(-FEAR_STEP),
                more: DetailAction::FearBy(FEAR_STEP),
            };
            spawn_stepper(&mut commands, root, step);
            spawn_part(&mut commands, root, text_dim("SCR-03-03.label"));
            spawn_chances(&mut commands, root, graph, id, &name, species, "SCR-03-03");
        }
        NodeKind::Choose { noise } => {
            let step = Stepper {
                item: "SCR-03-08",
                label: tr("SCR-03-08.label").to_string(),
                value: format!("{:.0} %", noise * 100.0),
                less: DetailAction::NoiseBy(-NOISE_STEP),
                more: DetailAction::NoiseBy(NOISE_STEP),
            };
            spawn_stepper(&mut commands, root, step);
        }
        NodeKind::Reaction { reaction, .. } => {
            spawn_part(&mut commands, root, text_dim("SCR-03-05.label"));
            for (key, preset) in REACTIONS {
                spawn_part(
                    &mut commands,
                    root,
                    reaction_button(key, preset.is(reaction)),
                )
                .insert(DetailAction::React(preset));
            }
            spawn_part(&mut commands, root, text_dim("SCR-03-06.label"));
            spawn_chances(&mut commands, root, graph, id, &name, species, "SCR-03-06");
            if let (Some(species), NodeKind::Reaction { id: node, .. }) = (species, kind) {
                spawn_ability(&mut commands, root, node, species);
            }
            spawn_part(&mut commands, root, delete_button());
        }
        NodeKind::Activity(activity) => {
            if let Some(found) = species.and_then(|species| species.activities.get(activity)) {
                spawn_part(&mut commands, root, name_field()).insert(NameField(activity.clone()));
                let steps = [
                    (
                        "SCR-03-12",
                        format!("{:?}", found.need),
                        DetailAction::NeedBy(-1),
                        DetailAction::NeedBy(1),
                    ),
                    (
                        "SCR-03-13",
                        format!("{:?}", found.curve),
                        DetailAction::CurveBy(-1),
                        DetailAction::CurveBy(1),
                    ),
                    (
                        "SCR-03-15",
                        format!("{:.1}", found.weight),
                        DetailAction::WeightBy(-WEIGHT_STEP),
                        DetailAction::WeightBy(WEIGHT_STEP),
                    ),
                ];
                for (item, value, less, more) in steps {
                    let label = tr(&format!("{item}.label")).to_string();
                    spawn_stepper(
                        &mut commands,
                        root,
                        Stepper {
                            item,
                            label,
                            value,
                            less,
                            more,
                        },
                    );
                }
            }
            if let Some(species) = species {
                spawn_ability(&mut commands, root, activity, species);
            }
            spawn_part(&mut commands, root, open_steps_button());
            spawn_part(&mut commands, root, remove_button());
        }
        NodeKind::Root => {
            if let Some(species) = species {
                spawn_species_growth(&mut commands, root, species);
            }
        }
    }
}

/// API-BRN-007, API-BRN-009 to API-BRN-012 A button of the details was clicked: the
/// selected block changes, through the history so Ctrl+Z takes it back.
fn edit_on_click(
    activate: On<Activate>,
    actions: Query<&DetailAction>,
    view: Res<GraphView>,
    graphs: Res<BrainGraphs>,
    project: Res<Project>,
    mut history: MessageWriter<EditorCommand>,
) {
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    let Some(name) = view.species.as_deref() else {
        return;
    };
    let graph = graphs.by_species.get(name);
    let selected = view
        .selected
        .zip(graph)
        .and_then(|(id, graph)| graph.nodes.get(&id).map(|node| (id, &node.kind)));
    let activity = match selected {
        Some((_, NodeKind::Activity(activity))) => project
            .species
            .get(name)
            .and_then(|species| species.activities.get(activity))
            .map(|found| (activity.clone(), found.clone())),
        _ => None,
    };
    let set = |change: &dyn Fn(&mut noetic::noetic_core::model::Activity)| {
        activity.clone().map(|(activity, mut found)| {
            change(&mut found);
            activity_edit(name, ActivityChange::Set(activity, found))
        })
    };
    let change = match *action {
        DetailAction::NeedBy(by) => set(&|found| found.need = step_through(&NEEDS, found.need, by)),
        DetailAction::CurveBy(by) => {
            set(&|found| found.curve = step_through(&CURVES, found.curve.clone(), by))
        }
        DetailAction::WeightBy(by) => set(&|found| {
            found.weight = ((found.weight + by) / WEIGHT_STEP).round() * WEIGHT_STEP;
            found.weight = found.weight.clamp(0.0, WEIGHT_MAX);
        }),
        _ => None,
    };
    if let Some(change) = change {
        history.write(change);
        return;
    }
    let op = match *action {
        DetailAction::NeedBy(_) | DetailAction::CurveBy(_) | DetailAction::WeightBy(_) => None,
        DetailAction::FearBy(by) => {
            if let Some(species) = project.species.get(name) {
                history.write(fear_threshold_edit(name, species.needs.fear_threshold + by));
            }
            None
        }
        DetailAction::NoiseBy(by) => graph
            .and_then(choose_noise)
            .map(|noise| GraphOp::SetNoise(noise + by)),
        DetailAction::ChanceBy { from, index, by } => graph
            .and_then(|graph| graph.out_edges(from).nth(index))
            .map(|edge| GraphOp::SetWeight {
                from,
                index,
                pct: u8::try_from((i16::from(edge.weight) + by).clamp(0, 100)).unwrap_or(0),
            }),
        DetailAction::React(preset) => match selected {
            Some((node, NodeKind::Reaction { reaction, .. })) => Some(GraphOp::SetReaction {
                node,
                reaction: preset.reaction(reaction),
            }),
            _ => None,
        },
        DetailAction::Delete => selected.map(|(node, _)| GraphOp::Delete(node)),
    };
    if let Some(op) = op {
        history.write(graph_edit(name, op));
    }
}

/// API-BRN-013 Enter in the name field of an activity renames it, if the name may
/// be one (UI-07); a refused name is said with MSG-029.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn rename_on_enter(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<InputFocus>,
    inputs: Query<(&EditableText, &ChildOf)>,
    fields: Query<&NameField>,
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
        .and_then(|(text, parent)| {
            fields
                .get(parent.parent())
                .ok()
                .map(|field| (text.value().to_string(), field.0.clone()))
        });
    let (Some((typed, old)), Some(name)) = (typed, view.species.as_deref()) else {
        return;
    };
    let Some(species) = project.species.get(name) else {
        return;
    };
    match check_name(&typed, species.activities.keys(), Some(&old)) {
        Ok(new) if new != old => {
            history.write(activity_edit(name, ActivityChange::Rename { old, new }));
        }
        Ok(_) => {}
        Err(error) => {
            toasts.write(ToastRequest {
                words: tr(name_error_key(error)).to_string(),
                undo: None,
            });
        }
    }
}

/// Shows the activity's name in a name field as it opens.
fn fill_name_field(
    mut inputs: Query<(&mut EditableText, &ChildOf), Added<EditableText>>,
    fields: Query<&NameField>,
) {
    for (mut text, parent) in &mut inputs {
        if let Ok(NameField(name)) = fields.get(parent.parent()) {
            text.editor.set_text(name);
            text.queue_edit(TextEdit::TextEnd(false));
        }
    }
}

// ==== Helpers ================================================================

/// MSG-029 The words for why a name was refused.
fn name_error_key(error: NameError) -> &'static str {
    match error {
        NameError::Empty => "MSG-029.empty",
        NameError::TooLong => "MSG-029.long",
        NameError::Duplicate => "MSG-029.taken",
    }
}

/// The entry `by` steps from `current` in `all`, going round at either end; from an
/// entry not in `all` (a game's custom curve) it steps from the first.
fn step_through<T: Clone + PartialEq>(all: &[T], current: T, by: i8) -> T {
    let len = all.len();
    let at = all.iter().position(|entry| *entry == current).unwrap_or(0);
    // a list of a few entries, so its length fits an isize
    let next = (at as isize + isize::from(by)).rem_euclid(len.max(1) as isize);
    all.get(next.unsigned_abs()).cloned().unwrap_or(current)
}

/// The random variation of Choose in `graph`.
fn choose_noise(graph: &BrainGraph) -> Option<f32> {
    graph.nodes.values().find_map(|node| match node.kind {
        NodeKind::Choose { noise } => Some(noise),
        _ => None,
    })
}

/// A value of the details with − and + buttons: the External Design item they
/// carry, its name, the value, and what the two buttons do.
struct Stepper {
    item: &'static str,
    label: String,
    value: String,
    less: DetailAction,
    more: DetailAction,
}

/// Spawns `scene` as a part of the details under `root`.
pub(super) fn spawn_part<'a>(
    commands: &'a mut Commands,
    root: Entity,
    scene: impl Scene,
) -> EntityCommands<'a> {
    let mut part = commands.spawn_scene(scene);
    part.insert((DetailPart, ChildOf(root)));
    part
}

/// Spawns a value with its − and + buttons under `root`.
fn spawn_stepper(commands: &mut Commands, root: Entity, step: Stepper) {
    let row = spawn_part(commands, root, value_row(step.label, step.value)).id();
    for (key, action) in [("SCR-03.less", step.less), ("SCR-03.more", step.more)] {
        commands
            .spawn_scene(step_button(key, step.item))
            .insert((action, ChildOf(row)));
    }
}

/// Spawns under `root` a row per connection of `from`: the block it leads to, its
/// chance, and − and + buttons carrying `item`.
fn spawn_chances(
    commands: &mut Commands,
    root: Entity,
    graph: &BrainGraph,
    from: NodeId,
    name: &str,
    species: Option<&Species>,
    item: &'static str,
) {
    for (index, edge) in graph.out_edges(from).enumerate() {
        let to = graph
            .nodes
            .get(&edge.to)
            .map(|node| block_words(&node.kind, name, species))
            .unwrap_or_default();
        let step = Stepper {
            item,
            label: to,
            value: format!("{} %", edge.weight),
            less: DetailAction::ChanceBy {
                from,
                index,
                by: -CHANCE_STEP,
            },
            more: DetailAction::ChanceBy {
                from,
                index,
                by: CHANCE_STEP,
            },
        };
        spawn_stepper(commands, root, step);
    }
}

// ---- scenes -----------------------------------------------------------------

/// SCR-03-01 The name of the selected block.
fn title_line(words: String) -> impl Scene {
    bsn! {
        @readout()
        #lblBlockTitle
        UiItem("SCR-03-01")
        Text(words)
    }
}

/// A value of the details: its name, then the value at the far end; its − and +
/// buttons join it.
pub(super) fn value_row(label: String, value: String) -> impl Scene {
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

/// A − or + button of a value, carrying `item`.
pub(super) fn step_button(key: &'static str, item: &'static str) -> impl Scene {
    bsn! {
        @tool_button(key)
        UiItem(item)
        Tooltip
    }
}

/// SCR-03-05 A reaction type, lit when it is the selected reaction's.
fn reaction_button(key: &'static str, lit: bool) -> impl Scene {
    bsn! {
        @button(key, lit)
        #selReactionType
        UiItem("SCR-03-05")
        Tooltip
    }
}

/// SCR-03-07 The button that removes the selected reaction.
fn delete_button() -> impl Scene {
    bsn! {
        @button("SCR-03-07.label", false)
        #btnDeleteReaction
        UiItem("SCR-03-07")
        Tooltip
        DetailAction::Delete
    }
}

/// SCR-03-09 The name field of an activity.
fn name_field() -> impl Scene {
    bsn! {
        @text_field(NAME_MAX_CHARS)
        #txtActivityName
        UiItem("SCR-03-09")
    }
}

/// SCR-03-10 The button that opens the steps of the selected activity.
fn open_steps_button() -> impl Scene {
    bsn! {
        @button("SCR-03-10.label", false)
        #btnOpenStepsDetail
        UiItem("SCR-03-10")
        Tooltip
        OpenSteps
    }
}

/// SCR-03-11 The button that takes the selected activity out of the species' brain;
/// the activity stays in the library.
fn remove_button() -> impl Scene {
    bsn! {
        @button("SCR-03-11.label", false)
        #btnRemoveFromSpecies
        UiItem("SCR-03-11")
        Tooltip
        DetailAction::Delete
    }
}

/// SCR-03-16 How the graph works, while no block is selected.
fn how_it_works() -> impl Scene {
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            row_gap: px(ROW_GAP_PX),
        }
        Children [
            @text_dim("SCR-03-16.label")
            #pnlHowItWorks
            UiItem("SCR-03-16")
            --
            @readout()
            Text({tr("SCR-03-16.body").to_string()})
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    // ---- scenes -------------------------------------------------------------

    /// UT-034 The buttons of the details carry their External Design item and a
    /// tooltip, with their words in the table.
    #[test]
    fn every_detail_control_has_an_item_and_a_tooltip() {
        for item in ["SCR-03-02", "SCR-03-03", "SCR-03-06", "SCR-03-08"] {
            assert_controls_explained(step_button("SCR-03.less", item));
        }
        assert_controls_explained(reaction_button("SCR-03-05.freeze", true));
        assert_controls_explained(delete_button());
        assert_controls_explained(remove_button());
        assert_controls_explained(open_steps_button());
        for item in ["SCR-03-12", "SCR-03-13", "SCR-03-15"] {
            assert_controls_explained(step_button("SCR-03.more", item));
        }
    }

    // ---- step_through -------------------------------------------------------

    /// UT-136 Stepping through the needs goes round at both ends.
    #[test]
    fn stepping_goes_round_at_both_ends() {
        assert_eq!(step_through(&NEEDS, Need::Distress, 1), Need::Hunger);
        assert_eq!(step_through(&NEEDS, Need::Hunger, -1), Need::Distress);
        assert_eq!(step_through(&CURVES, Curve::Linear, 1), Curve::Accelerating);
    }

    // ---- ReactionPreset -----------------------------------------------------

    /// UT-132 Picking the type a reaction already has keeps its settings, and another
    /// type comes with its defaults.
    #[test]
    fn a_reaction_type_keeps_its_settings_or_brings_defaults() {
        let freeze = Reaction::Freeze { secs: 5.0 };
        assert_eq!(ReactionPreset::Freeze.reaction(&freeze), freeze);
        assert_eq!(
            ReactionPreset::Flee.reaction(&freeze),
            Reaction::Flee { to: FLEE_TO }
        );
        assert!(ReactionPreset::Alarm(AlarmKind::Thump).is(&Reaction::Alarm(AlarmKind::Thump)));
        assert!(!ReactionPreset::Alarm(AlarmKind::Chirp).is(&Reaction::Alarm(AlarmKind::Thump)));
    }
}
