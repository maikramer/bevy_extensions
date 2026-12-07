//! MOD-036 The Individuals area (SCR-13, SCR-14): the page of one animal, the one
//! selected or else the first, with its name and seed, its personality against its
//! species' average, presets, quirks and what it has learned, every edit undoable;
//! and the reaction test, the same stimulus run on an isolated copy of each animal of
//! its species (API-IND-008).
use std::time::Duration;

use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use bevy::text::{EditableText, TextEdit};
use bevy::time::common_conditions::on_real_timer;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::agent::{Agent, TraitMap};
use noetic::noetic_core::learning::Learning;
use noetic::noetic_core::model::{Species, Trait};
use noetic::noetic_core::personality::{QUIRKS_MAX, built_in_presets, generate_personality};
use noetic::noetic_core::sandbox::{
    Doing, SandboxResult, TestSituation, TestWind, run_sandbox, run_sandbox_together,
};
use noetic::noetic_core::world::{Motion, StimulusKind};

use learning::{LearningKey, spawn_learning};
use relations::{RelationsKey, spawn_relations};

use crate::app::{Area, EditorSet};
use crate::i18n::tr;
use crate::inspector::{LocateAgent, agent_name};
use crate::project::{Command, EditorCommand, Project, Selection};
use crate::shell::{AreaView, MainView, ToastRequest};
use crate::sim_host::SimHost;
use crate::theme::{
    Tooltip, UiItem, button, meter_at, named_button, readout, text_dim, text_field, tool_button,
};

mod learning;
mod relations;

// ==== Config =================================================================

/// The longest name an animal may have (UI-07).
const NAME_MAX_CHARS: usize = 40;
/// How much one click of − or + moves a trait.
const TRAIT_STEP: i16 = 5;
/// The highest value of a trait.
const TRAIT_MAX: i16 = 100;
/// How far the test stimulus may stand from the animal, and how much a click moves it,
/// in metres (SCR-14-02).
const DISTANCE_M: (f32, f32) = (2.0, 70.0);
const DISTANCE_STEP_M: f32 = 5.0;
/// Where the test stimulus starts, in metres.
const START_DISTANCE_M: f32 = 15.0;
/// How long the reaction test runs, in seconds (ALG-12).
const TEST_S: f32 = 10.0;
/// How often the page looks for something new to show.
const REFRESH: Duration = Duration::from_millis(250);
/// The layout of the page, in pixels.
const COLUMN_W_PX: f32 = 270.0;
const GAP_PX: f32 = 10.0;
const ROW_GAP_PX: f32 = 6.0;
const TRAIT_LABEL_W_PX: f32 = 96.0;

// ==== Plugin =================================================================

/// The Individuals area: its page while it is shown, kept up to date with the animal
/// it shows, and the edits its buttons and its name field make.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<ReactionTest>()
        .add_systems(OnEnter(Area::Individuals), spawn_page)
        .add_systems(
            Update,
            (
                rename_on_enter,
                fill_name_field,
                fill_header,
                fill_body.run_if(on_real_timer(REFRESH)),
            )
                .chain()
                .in_set(EditorSet::Views)
                .run_if(in_state(Area::Individuals)),
        )
        .add_observer(act_on_click);
}

// ==== Components =============================================================

/// The part of the page with the animal's name, seed, re-roll, lock and "see in world",
/// built again when the animal or its name changes.
#[derive(Component, Debug, Default)]
struct PageHeader;

/// The rest of the profile: personality, presets, quirks, what it learned.
#[derive(Component, Debug, Default)]
struct ProfileBody;

/// The reaction test: its situation and the results.
#[derive(Component, Debug, Default)]
struct TestBody;

/// SCR-13-01 The name field, with the name it shows as it opens.
#[derive(Component, Debug, Clone, PartialEq, Default)]
struct NameField(String);

/// What a button of the page does.
#[derive(Component, Debug, Clone, PartialEq)]
enum PageAction {
    /// SCR-13-03 Draws a new seed and personality.
    Reroll,
    /// SCR-13-04 Locks or unlocks the personality.
    Lock,
    /// SCR-13-05 Goes to the World and centres on the animal.
    SeeInWorld,
    /// SCR-13-07 Applies the built-in preset at this index.
    Preset(usize),
    /// SCR-13-09 Moves a trait by this much.
    TraitBy(Trait, i16),
    /// SCR-13-10 Removes this quirk from the animal.
    RemoveQuirk(String),
    /// SCR-13-10 Adds this quirk of its species to the animal.
    AddQuirk(String),
    /// SCR-13-13 Forgets what the animal learned.
    ResetLearning,
    /// SCR-13-14 Locks or unlocks what the animal learned.
    LockLearning,
    /// SCR-14-01 Tests with this stimulus.
    Stimulus(StimulusKind),
    /// SCR-14-02 Moves the stimulus this many metres.
    DistanceBy(f32),
    /// SCR-14-03 Tests a player moving like this.
    Motion(Motion),
    /// SCR-14-04 Puts the stimulus behind the animal, or in front.
    Behind(bool),
    /// SCR-14-05 Tests with this wind.
    Wind(TestWind),
    /// SCR-14-07 Tests each animal alone, or a human with its faction.
    Together(bool),
}

// ==== Resources ==============================================================

/// The situation the reaction test puts every animal in (SCR-14-01…05), and whether
/// a human in a faction is tested with its faction (SCR-14-07, FR-908).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
struct ReactionTest(TestSituation, bool);

impl Default for ReactionTest {
    fn default() -> Self {
        ReactionTest(
            TestSituation {
                kind: StimulusKind::Player,
                motion: Motion::Walk,
                dist_m: START_DISTANCE_M,
                behind: false,
                wind: TestWind::Calm,
            },
            false,
        )
    }
}

// ==== Commands ===============================================================

/// What an edit of the page changes on one animal.
#[derive(Debug, Clone, PartialEq)]
enum ProfileChange {
    Rename(String),
    Reroll(u64),
    Lock(bool),
    Trait(Trait, u8),
    Preset(&'static str, TraitMap),
    AddQuirk(String),
    RemoveQuirk(String),
    ResetLearning,
    LockLearning(bool),
}

/// The part of an animal the page edits, kept to undo an edit.
#[derive(Debug, Clone, PartialEq)]
struct Profile {
    name: Option<String>,
    seed: u64,
    locked: bool,
    traits: TraitMap,
    quirks: Vec<String>,
    learning: Learning,
}

impl Profile {
    /// The profile of `agent` now.
    fn of(agent: &Agent) -> Self {
        Profile {
            name: agent.name.clone(),
            seed: agent.seed,
            locked: agent.locked,
            traits: agent.traits,
            quirks: agent.quirks.clone(),
            learning: agent.learning.clone(),
        }
    }

    /// Puts this profile back on `agent`.
    fn put(self, agent: &mut Agent) {
        agent.name = self.name;
        agent.seed = self.seed;
        agent.locked = self.locked;
        agent.traits = self.traits;
        agent.quirks = self.quirks;
        agent.learning = self.learning;
    }
}

/// API-IND-002…006, 009 One undoable edit of the animal at `index`; the project is
/// marked changed so the autosave keeps it.
struct ProfileEdit {
    index: usize,
    change: ProfileChange,
    before: Option<Profile>,
    animal: String,
}

impl Command for ProfileEdit {
    fn apply(&mut self, world: &mut World) {
        let mut host = world.resource_mut::<SimHost>();
        let sim = &mut host.world;
        let Some(agent) = sim.agents.get_mut(self.index) else {
            return;
        };
        let Some(species) = sim.species.get(&agent.species) else {
            return;
        };
        self.before = Some(Profile::of(agent));
        self.animal = agent_name(agent, self.index);
        change_profile(agent, species, &self.change);
        world.resource_mut::<Project>().set_changed();
    }

    fn undo(&mut self, world: &mut World) {
        let mut host = world.resource_mut::<SimHost>();
        if let (Some(before), Some(agent)) = (&self.before, host.world.agents.get_mut(self.index)) {
            before.clone().put(agent);
        }
        world.resource_mut::<Project>().set_changed();
    }

    fn toast(&self) -> Option<String> {
        let ProfileChange::Preset(preset, _) = &self.change else {
            return None;
        };
        let words = tr("MSG-021")
            .replace("{animal}", &self.animal)
            .replace("{preset}", tr(preset_key(preset)));
        Some(words)
    }
}

/// The command that makes `change` on the animal at `index`.
fn profile_edit(index: usize, change: ProfileChange) -> EditorCommand {
    EditorCommand::Do(Box::new(ProfileEdit {
        index,
        change,
        before: None,
        animal: String::new(),
    }))
}

// ==== Systems ================================================================

/// Spawns the page in the main view: the profile column with its header and body, and
/// the reaction test column.
fn spawn_page(mut commands: Commands, main: Single<Entity, With<MainView>>) {
    let page = commands
        .spawn((
            Name::new("pnlIndividuals"),
            Node {
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::FlexStart,
                column_gap: px(GAP_PX),
                row_gap: px(GAP_PX),
                padding: UiRect::all(px(GAP_PX)),
                ..default()
            },
            AreaView(Area::Individuals),
            DespawnOnExit(Area::Individuals),
            ChildOf(*main),
        ))
        .id();
    let profile = commands.spawn((column(), ChildOf(page))).id();
    commands.spawn((PageHeader, column(), ChildOf(profile)));
    commands.spawn((ProfileBody, column(), ChildOf(profile)));
    commands.spawn((TestBody, column(), ChildOf(page)));
}

/// API-IND-009 Renames the page's animal when Enter is pressed in its name field: the
/// name is trimmed and must be 1–40 characters (UI-07); a refused one is said with
/// MSG-029.
fn rename_on_enter(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<InputFocus>,
    inputs: Query<(&EditableText, &ChildOf)>,
    fields: Query<&NameField>,
    selection: Res<Selection>,
    host: Res<SimHost>,
    mut history: MessageWriter<EditorCommand>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    if !keys.just_pressed(KeyCode::Enter) {
        return;
    }
    let typed = focus
        .get()
        .and_then(|entity| inputs.get(entity).ok())
        .filter(|(_, parent)| fields.get(parent.parent()).is_ok())
        .map(|(text, _)| text.value().to_string());
    let (Some(typed), Some(index)) = (typed, page_index(&selection, &host)) else {
        return;
    };
    let shown = host.world.agents.get(index).map(|a| agent_name(a, index));
    match check_name(&typed) {
        // the name it already goes by, given or not, is no change to keep
        Ok(name) if Some(&name) == shown.as_ref() => {}
        Ok(name) => {
            history.write(profile_edit(index, ProfileChange::Rename(name)));
        }
        Err(key) => {
            toasts.write(ToastRequest {
                words: tr(key).to_string(),
                undo: None,
            });
        }
    }
}

/// Shows the animal's name in the name field as it opens.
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

/// SCR-13-01…05 Builds the header again when the page shows another animal, or its
/// name, seed or lock changed; with no animal in the world it says so. A name typed
/// and not yet entered stays in the field when only the seed or the lock changed.
fn fill_header(
    mut commands: Commands,
    selection: Res<Selection>,
    host: Res<SimHost>,
    header: Single<Entity, With<PageHeader>>,
    inputs: Query<(&EditableText, &ChildOf)>,
    fields: Query<(), With<NameField>>,
    mut shown: Local<Option<HeaderKey>>,
) {
    let index = page_index(&selection, &host);
    let agent = index.and_then(|i| host.world.agents.get(i));
    let now = (*header, index, agent.map(Profile::of).map(header_part));
    if shown.as_ref() == Some(&now) {
        return;
    }
    let draft = shown
        .as_ref()
        .filter(|was| draft_survives(was, &now))
        .and_then(|_| {
            inputs
                .iter()
                .find(|(_, parent)| fields.contains(parent.parent()))
                .map(|(text, _)| text.value().to_string())
        });
    *shown = Some(now);
    commands.entity(*header).despawn_related::<Children>();
    let (Some(index), Some(agent)) = (index, agent) else {
        let empty = tr("SCR-13.empty").to_string();
        spawn_text(&mut commands, *header, empty);
        return;
    };
    commands.spawn_scene(name_field()).insert((
        NameField(draft.unwrap_or_else(|| agent_name(agent, index))),
        ChildOf(*header),
    ));
    let row = spawn_row(&mut commands, *header);
    let seed = tr("SCR-13-02.label").replace("{seed}", &agent.seed.to_string());
    commands
        .spawn_scene(seed_chip())
        .insert((Text::new(seed), ChildOf(row)));
    commands
        .spawn_scene(reroll_button())
        .insert((PageAction::Reroll, ChildOf(row)));
    commands
        .spawn_scene(lock_button(agent.locked))
        .insert((PageAction::Lock, ChildOf(row)));
    commands
        .spawn_scene(see_button())
        .insert((PageAction::SeeInWorld, ChildOf(row)));
}

/// SCR-13-06…11, SCR-14 Builds the rest of the page again when what it shows changed:
/// the animal, its profile, what it learned, the test situation, the species' brain,
/// or the personality or learning of another animal of the species, running the test
/// again on every animal of its species. Needs and places, which change every step
/// the world runs, do not run it again: ten seconds of every animal four times a
/// second would stall the editor.
fn fill_body(
    mut commands: Commands,
    selection: Res<Selection>,
    host: Res<SimHost>,
    test: Res<ReactionTest>,
    profile: Single<Entity, With<ProfileBody>>,
    results: Single<Entity, With<TestBody>>,
    mut shown: Local<Option<BodyKey>>,
) {
    let index = page_index(&selection, &host);
    let agent = index.and_then(|i| host.world.agents.get(i));
    let species = agent.and_then(|agent| host.world.species.get(&agent.species));
    let peers = agent.map_or_else(Vec::new, |agent| {
        host.world
            .agents
            .iter()
            .filter(|peer| peer.species == agent.species)
            .map(|peer| {
                let species = host.world.species.get(&peer.species);
                let learning = LearningKey::of(peer, species);
                (body_part(Profile::of(peer)), learned_key(peer), learning)
            })
            .collect()
    });
    let now = BodyKey {
        root: *profile,
        index,
        profile: agent.map(Profile::of).map(body_part),
        learning: agent.map(|agent| LearningKey::of(agent, species)),
        relations: agent.and_then(|agent| RelationsKey::of(agent, species, &host.world)),
        learned: agent.map(learned_key),
        test: test.0,
        together: test.1,
        species: species.cloned(),
        peers,
    };
    if shown.as_ref() == Some(&now) {
        return;
    }
    *shown = Some(now);
    commands.entity(*profile).despawn_related::<Children>();
    commands.entity(*results).despawn_related::<Children>();
    let Some(agent) = agent else {
        return;
    };
    spawn_personality(&mut commands, *profile, agent, species);
    spawn_presets(&mut commands, *profile);
    spawn_quirks(&mut commands, *profile, agent, species);
    spawn_learned(&mut commands, *profile, agent);
    spawn_learning(&mut commands, *profile, agent, species);
    spawn_relations(&mut commands, *profile, agent, species, &host.world);
    spawn_test(&mut commands, *results, &test.0, test.1);
    let faction = agent
        .social
        .faction
        .and_then(|id| host.world.env.factions.list.iter().find(|f| f.id == id));
    let outcomes = match faction {
        Some(faction) if test.1 => {
            run_sandbox_together(&host.world, &faction.members, &test.0, TEST_S)
        }
        _ => {
            let peers: Vec<u32> = host
                .world
                .agents
                .iter()
                .filter(|a| a.species == agent.species)
                .map(|a| a.id)
                .collect();
            run_sandbox(&host.world, &peers, &test.0, TEST_S)
        }
    };
    for result in outcomes {
        let position = host.world.agents.iter().position(|a| a.id == result.id);
        let name = position
            .and_then(|i| host.world.agents.get(i).map(|a| agent_name(a, i)))
            .unwrap_or_default();
        spawn_text(&mut commands, *results, result_line(&name, &result));
    }
}

/// What a button of the page does when clicked: a change of the test situation runs
/// the test again, "see in world" selects the animal and centres the World on it, and
/// an edit of the animal goes through the history unless it would change nothing,
/// which would leave Ctrl+Z an empty step.
#[expect(
    clippy::too_many_arguments,
    reason = "an observer names every resource it reads as a parameter"
)]
fn act_on_click(
    activate: On<Activate>,
    actions: Query<&PageAction>,
    mut host: ResMut<SimHost>,
    mut test: ResMut<ReactionTest>,
    mut selection: ResMut<Selection>,
    mut next: ResMut<NextState<Area>>,
    mut locate: MessageWriter<LocateAgent>,
    mut history: MessageWriter<EditorCommand>,
) {
    let Ok(action) = actions.get(activate.entity).cloned() else {
        return;
    };
    if let Some(situation) = test_change(test.0, &action) {
        test.0 = situation;
        return;
    }
    if let PageAction::Together(on) = action {
        test.1 = on;
        return;
    }
    let Some(index) = page_index(&selection, &host) else {
        return;
    };
    if action == PageAction::SeeInWorld {
        selection.agent = Some(index);
        locate.write(LocateAgent(index));
        next.set(Area::World);
        return;
    }
    let locked = host.world.agents.get(index).is_some_and(|a| a.locked);
    // a locked animal is not re-rolled, so it spends no draw of the editor's seeds
    let seed =
        (action == PageAction::Reroll && !locked).then(|| u64::from(host.rng.below(u32::MAX)));
    let Some(agent) = host.world.agents.get(index) else {
        return;
    };
    let Some(species) = host.world.species.get(&agent.species) else {
        return;
    };
    let Some(change) = profile_change(&action, agent, seed) else {
        return;
    };
    let mut probe = agent.clone();
    change_profile(&mut probe, species, &change);
    if probe != *agent {
        history.write(profile_edit(index, change));
    }
}

// ==== Helpers ================================================================

/// What the body shows, to know when to build it again.
#[derive(Debug, Clone, PartialEq)]
struct BodyKey {
    root: Entity,
    index: Option<usize>,
    profile: Option<Profile>,
    learned: Option<(u32, usize)>,
    learning: Option<LearningKey>,
    relations: Option<RelationsKey>,
    test: TestSituation,
    together: bool,
    species: Option<Species>,
    peers: Vec<(Profile, (u32, usize), LearningKey)>,
}

/// The animal the page shows: the selected one, or else the first of the world.
fn page_index(selection: &Selection, host: &SimHost) -> Option<usize> {
    let count = host.world.agents.len();
    selection
        .agent
        .filter(|&i| i < count)
        .or((count > 0).then_some(0))
}

/// What the header shows: the header itself, the animal's index and the part of its
/// profile the header shows.
type HeaderKey = (Entity, Option<usize>, Option<Profile>);

/// Whether a name typed in the header survives building it again from `was` to `now`:
/// yes for the same animal under the same name, whose seed or lock changed.
fn draft_survives(was: &HeaderKey, now: &HeaderKey) -> bool {
    let name = |key: &HeaderKey| key.2.as_ref().map(|profile| profile.name.clone());
    was.1 == now.1 && name(was) == name(now)
}

/// The part of a profile the header shows; the rest it leaves to the body.
fn header_part(profile: Profile) -> Profile {
    Profile {
        traits: TraitMap::default(),
        quirks: Vec::new(),
        ..body_part(profile)
    }
}

/// The part of a profile the body keys on: all of it but the learning, which fades a
/// little every step and is keyed by what its card shows instead.
fn body_part(profile: Profile) -> Profile {
    Profile {
        learning: Learning::default(),
        ..profile
    }
}

/// What the learned card shows, in steps of 5 % of habituation and the number of
/// fright spots, so it is built again only when that shows a change.
fn learned_key(agent: &Agent) -> (u32, usize) {
    // a share of 0–1 times 20, so the cast to a step count is exact
    let steps = (agent.memory.habituation * 20.0).round() as u32;
    (steps, agent.memory.scare_spots.len())
}

/// API-IND-002…006, 009 Changes the profile of `agent` of `species` as `change` says: a
/// re-roll draws new traits and quirks from its new seed unless the animal is locked;
/// a trait stays within 0–100; a quirk is added once, up to `QUIRKS_MAX`, and removed
/// by its words, so a button built before another removal still removes its own.
fn change_profile(agent: &mut Agent, species: &Species, change: &ProfileChange) {
    match change {
        ProfileChange::Rename(name) => agent.name = Some(name.clone()),
        ProfileChange::Reroll(_) if agent.locked => {}
        ProfileChange::Reroll(seed) => {
            let (traits, quirks) =
                generate_personality(&species.personality, &species.quirks, *seed);
            agent.seed = *seed;
            agent.traits = traits;
            agent.quirks = quirks;
        }
        ProfileChange::Lock(on) => agent.locked = *on,
        ProfileChange::Trait(t, value) => agent.traits[*t] = (*value).min(100),
        ProfileChange::Preset(_, traits) => agent.traits = *traits,
        ProfileChange::AddQuirk(quirk) => {
            if !agent.quirks.contains(quirk) && agent.quirks.len() < QUIRKS_MAX {
                agent.quirks.push(quirk.clone());
            }
        }
        ProfileChange::RemoveQuirk(quirk) => agent.quirks.retain(|q| q != quirk),
        ProfileChange::ResetLearning => agent.learning = learning::reset(&agent.learning),
        ProfileChange::LockLearning(on) => agent.learning.locked = *on,
    }
}

/// The test situation after `action`, when it is a button of the test.
fn test_change(mut situation: TestSituation, action: &PageAction) -> Option<TestSituation> {
    match *action {
        PageAction::Stimulus(kind) => situation.kind = kind,
        PageAction::DistanceBy(by) => {
            situation.dist_m = (situation.dist_m + by).clamp(DISTANCE_M.0, DISTANCE_M.1);
        }
        PageAction::Motion(motion) => situation.motion = motion,
        PageAction::Behind(behind) => situation.behind = behind,
        PageAction::Wind(wind) => situation.wind = wind,
        _ => return None,
    }
    Some(situation)
}

/// The edit `action` makes on `agent`, `seed` being the new seed of a re-roll; `None`
/// for a button that edits no animal, or a re-roll with no seed drawn.
fn profile_change(action: &PageAction, agent: &Agent, seed: Option<u64>) -> Option<ProfileChange> {
    match action {
        PageAction::Reroll => seed.map(ProfileChange::Reroll),
        PageAction::Lock => Some(ProfileChange::Lock(!agent.locked)),
        PageAction::ResetLearning => Some(ProfileChange::ResetLearning),
        PageAction::LockLearning => Some(ProfileChange::LockLearning(!agent.learning.locked)),
        PageAction::Preset(i) => built_in_presets()
            .into_iter()
            .nth(*i)
            .map(|preset| ProfileChange::Preset(preset.name, preset.traits)),
        PageAction::TraitBy(t, by) => {
            let value = (i16::from(agent.traits[*t]) + by).clamp(0, TRAIT_MAX);
            u8::try_from(value)
                .ok()
                .map(|v| ProfileChange::Trait(*t, v))
        }
        PageAction::RemoveQuirk(quirk) => Some(ProfileChange::RemoveQuirk(quirk.clone())),
        PageAction::AddQuirk(quirk) => Some(ProfileChange::AddQuirk(quirk.clone())),
        _ => None,
    }
}

/// UI-07 The name `typed` trimmed, or the key of the MSG-029 that refuses it.
fn check_name(typed: &str) -> Result<String, &'static str> {
    let name = typed.trim();
    if name.is_empty() {
        return Err("MSG-029.empty");
    }
    if name.chars().count() > NAME_MAX_CHARS {
        return Err("MSG-029.long");
    }
    Ok(name.to_string())
}

/// SCR-14-06 One line of the test: the animal, then what it did and for how long.
fn result_line(name: &str, result: &SandboxResult) -> String {
    let steps: Vec<String> = result
        .segments
        .iter()
        .map(|segment| {
            let what = match &segment.doing {
                Doing::Choosing => tr("SCR-14-06.choosing").to_string(),
                Doing::Activity(act) => act.clone(),
                Doing::Reaction(node) => node.clone(),
                Doing::Dead => tr("SCR-14-06.dead").to_string(),
            };
            tr("SCR-14-06.segment")
                .replace("{what}", &what)
                .replace("{secs}", &format!("{:.1}", segment.secs))
        })
        .collect();
    let calm = if result.reacted {
        ""
    } else {
        tr("SCR-14-06.calm")
    };
    format!("{name}: {}{calm}", steps.join(" · "))
}

/// The key of the words of a built-in preset.
fn preset_key(name: &str) -> &'static str {
    match name {
        "balanced" => "SCR-13-07.balanced",
        "shy" => "SCR-13-07.shy",
        "curious" => "SCR-13-07.curious",
        "aggressive" => "SCR-13-07.aggressive",
        "lazy" => "SCR-13-07.lazy",
        _ => "SCR-13-07.tight_flock",
    }
}

/// The key of the words of a trait.
fn trait_key(t: Trait) -> &'static str {
    match t {
        Trait::Fear => "SCR-13-09.fear",
        Trait::Curiosity => "SCR-13-09.curiosity",
        Trait::Social => "SCR-13-09.social",
        Trait::Appetite => "SCR-13-09.appetite",
        Trait::Energy => "SCR-13-09.energy",
        Trait::Stubborn => "SCR-13-09.stubborn",
        Trait::Aggro => "SCR-13-09.aggro",
        Trait::Resolve => "SCR-13-09.resolve",
    }
}

// ---- spawning ---------------------------------------------------------------

/// SCR-13-06, SCR-13-09 One row per trait: its name, a bar of the animal's value, the
/// value against the species average, and − and + to move it.
fn spawn_personality(
    commands: &mut Commands,
    root: Entity,
    agent: &Agent,
    species: Option<&Species>,
) {
    spawn_heading(commands, root, "SCR-13-06.label");
    for t in Trait::ALL {
        let value = agent.traits[t];
        let mean = species
            .and_then(|s| s.personality.base.get(&t).copied())
            .unwrap_or(value);
        let row = spawn_row(commands, root);
        commands.spawn_scene(readout()).insert((
            Text::new(tr(trait_key(t))),
            Node {
                width: px(TRAIT_LABEL_W_PX),
                ..default()
            },
            ChildOf(row),
        ));
        commands
            .spawn_scene(trait_bar(f32::from(value) / 100.0))
            .insert(ChildOf(row));
        let words = tr("SCR-13-09.value")
            .replace("{value}", &value.to_string())
            .replace("{mean}", &mean.to_string());
        spawn_text(commands, row, words);
        for (key, by) in [("SCR-03.less", -TRAIT_STEP), ("SCR-03.more", TRAIT_STEP)] {
            commands
                .spawn_scene(step_button(key, "SCR-13-09"))
                .insert((PageAction::TraitBy(t, by), ChildOf(row)));
        }
    }
}

/// SCR-13-07 The built-in presets, each applied to this animal only.
fn spawn_presets(commands: &mut Commands, root: Entity) {
    spawn_heading(commands, root, "SCR-13-07.label");
    let row = spawn_row(commands, root);
    for (index, preset) in built_in_presets().iter().enumerate() {
        commands
            .spawn_scene(page_button(preset_key(preset.name), "SCR-13-07", false))
            .insert((PageAction::Preset(index), ChildOf(row)));
    }
}

/// SCR-13-10 The animal's quirks, each with × to remove it, then the species' others
/// with + to add them while there is room.
fn spawn_quirks(commands: &mut Commands, root: Entity, agent: &Agent, species: Option<&Species>) {
    spawn_heading(commands, root, "SCR-13-10.label");
    let row = spawn_row(commands, root);
    for quirk in &agent.quirks {
        let words = tr("SCR-13-10.remove").replace("{quirk}", quirk);
        commands
            .spawn_scene(quirk_button(words))
            .insert((PageAction::RemoveQuirk(quirk.clone()), ChildOf(row)));
    }
    if agent.quirks.len() >= QUIRKS_MAX {
        return;
    }
    let pool = species.map(|s| s.quirks.as_slice()).unwrap_or_default();
    for quirk in pool.iter().filter(|q| !agent.quirks.contains(q)) {
        let words = tr("SCR-13-10.add").replace("{quirk}", quirk);
        commands
            .spawn_scene(quirk_button(words))
            .insert((PageAction::AddQuirk(quirk.clone()), ChildOf(row)));
    }
}

/// SCR-13-11 What the animal learned by living: how used it is to the player, and the
/// spots where it took fright, freshest first, each with its strength.
fn spawn_learned(commands: &mut Commands, root: Entity, agent: &Agent) {
    spawn_heading(commands, root, "SCR-13-11.label");
    let memory = &agent.memory;
    let row = spawn_row(commands, root);
    spawn_text(commands, row, tr("SCR-13-11.used").to_string());
    commands
        .spawn_scene(trait_bar(memory.habituation))
        .insert(ChildOf(row));
    for spot in memory.scare_spots.iter().rev() {
        let row = spawn_row(commands, root);
        let words = tr("SCR-13-11.spot")
            .replace("{x}", &format!("{:.0}", spot.pos.x))
            .replace("{y}", &format!("{:.0}", spot.pos.y));
        spawn_text(commands, row, words);
        commands
            .spawn_scene(trait_bar(spot.strength))
            .insert(ChildOf(row));
    }
}

/// SCR-14-01…05 The situation of the reaction test, each choice lit when it is the
/// current one; the player's motion only for the player.
fn spawn_test(commands: &mut Commands, root: Entity, situation: &TestSituation, together: bool) {
    spawn_heading(commands, root, "SCR-14.label");
    let choices: [Vec<(&'static str, &'static str, bool, PageAction)>; 4] = [
        vec![
            (
                "SCR-14-01.player",
                "SCR-14-01",
                situation.kind == StimulusKind::Player,
                PageAction::Stimulus(StimulusKind::Player),
            ),
            (
                "SCR-14-01.noise",
                "SCR-14-01",
                situation.kind == StimulusKind::Noise,
                PageAction::Stimulus(StimulusKind::Noise),
            ),
        ],
        if situation.kind == StimulusKind::Player {
            [
                ("SCR-14-03.still", Motion::Still),
                ("SCR-14-03.walk", Motion::Walk),
                ("SCR-14-03.run", Motion::Run),
            ]
            .into_iter()
            .map(|(key, motion)| {
                let lit = situation.motion == motion;
                (key, "SCR-14-03", lit, PageAction::Motion(motion))
            })
            .collect()
        } else {
            Vec::new()
        },
        vec![
            (
                "SCR-14-04.front",
                "SCR-14-04",
                !situation.behind,
                PageAction::Behind(false),
            ),
            (
                "SCR-14-04.behind",
                "SCR-14-04",
                situation.behind,
                PageAction::Behind(true),
            ),
        ],
        [
            ("SCR-14-05.calm", TestWind::Calm),
            ("SCR-14-05.carries", TestWind::Carries),
            ("SCR-14-05.against", TestWind::Against),
        ]
        .into_iter()
        .map(|(key, wind)| {
            let lit = situation.wind == wind;
            (key, "SCR-14-05", lit, PageAction::Wind(wind))
        })
        .collect(),
    ];
    for group in choices {
        if group.is_empty() {
            continue;
        }
        let row = spawn_row(commands, root);
        for (key, item, lit, action) in group {
            commands
                .spawn_scene(page_button(key, item, lit))
                .insert((action, ChildOf(row)));
        }
    }
    let row = spawn_row(commands, root);
    // a distance of 2–70 m, so the round to a whole number of metres is exact
    let metres = situation.dist_m.round() as u32;
    let words = tr("SCR-14-02.value").replace("{m}", &metres.to_string());
    spawn_text(commands, row, words);
    for (key, by) in [
        ("SCR-03.less", -DISTANCE_STEP_M),
        ("SCR-03.more", DISTANCE_STEP_M),
    ] {
        commands
            .spawn_scene(step_button(key, "SCR-14-02"))
            .insert((PageAction::DistanceBy(by), ChildOf(row)));
    }
    let row = spawn_row(commands, root);
    for (key, on) in [("SCR-14-07.alone", false), ("SCR-14-07.together", true)] {
        commands
            .spawn_scene(page_button(key, "SCR-14-07", together == on))
            .insert((PageAction::Together(on), ChildOf(row)));
    }
    spawn_heading(commands, root, "SCR-14-06.label");
}

/// A column of the page.
fn column() -> Node {
    Node {
        width: px(COLUMN_W_PX),
        flex_direction: FlexDirection::Column,
        row_gap: px(ROW_GAP_PX),
        ..default()
    }
}

/// Spawns a row under `root` and returns it.
fn spawn_row(commands: &mut Commands, root: Entity) -> Entity {
    commands
        .spawn((
            Node {
                align_items: AlignItems::Center,
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(ROW_GAP_PX),
                row_gap: px(ROW_GAP_PX),
                ..default()
            },
            ChildOf(root),
        ))
        .id()
}

/// Spawns the dimmed heading `key` under `root`.
fn spawn_heading(commands: &mut Commands, root: Entity, key: &'static str) {
    commands.spawn_scene(text_dim(key)).insert(ChildOf(root));
}

/// Spawns `words` under `root`.
fn spawn_text(commands: &mut Commands, root: Entity, words: String) {
    commands
        .spawn_scene(readout())
        .insert((Text::new(words), ChildOf(root)));
}

// ---- scenes -----------------------------------------------------------------

/// SCR-13-01 The name field.
fn name_field() -> impl Scene {
    bsn! {
        @text_field(NAME_MAX_CHARS)
        #txtAnimalName
        UiItem("SCR-13-01")
    }
}

/// SCR-13-02 The seed the personality came from.
fn seed_chip() -> impl Scene {
    bsn! {
        @readout()
        #chpSeed
        UiItem("SCR-13-02")
    }
}

/// SCR-13-03 Re-roll.
fn reroll_button() -> impl Scene {
    bsn! {
        @button("SCR-13-03.label", false)
        #btnReroll
        UiItem("SCR-13-03")
        Tooltip
    }
}

/// SCR-13-04 Lock, lit while the personality is locked.
fn lock_button(locked: bool) -> impl Scene {
    bsn! {
        @button("SCR-13-04.label", locked)
        #tglLock
        UiItem("SCR-13-04")
        Tooltip
    }
}

/// SCR-13-05 See in world.
fn see_button() -> impl Scene {
    bsn! {
        @button("SCR-13-05.label", true)
        #btnSeeInWorld
        UiItem("SCR-13-05")
        Tooltip
    }
}

/// SCR-13-06 A bar of a trait or a memory, filled to `value` from 0 to 1.
fn trait_bar(value: f32) -> impl Scene {
    bsn! {
        @meter_at(value)
        UiItem("SCR-13-06")
    }
}

/// A button of the page with the words of `key`, carrying `item`, lit while `lit`.
fn page_button(key: &'static str, item: &'static str, lit: bool) -> impl Scene {
    bsn! {
        @button(key, lit)
        UiItem(item)
        Tooltip
    }
}

/// A − or + button carrying `item`.
fn step_button(key: &'static str, item: &'static str) -> impl Scene {
    bsn! {
        @tool_button(key)
        UiItem(item)
        Tooltip
    }
}

/// SCR-13-10 A quirk chip, its words already in the user's language.
fn quirk_button(words: String) -> impl Scene {
    bsn! {
        @named_button(words.clone())
        UiItem("SCR-13-10")
        Tooltip
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use noetic::noetic_core::rng::Rng;
    use noetic::noetic_core::sandbox::Segment;

    use super::*;
    use crate::sim_host::world_from;
    use crate::theme::testing::assert_controls_explained;

    /// A world holding the new project and its simulation, as the editor starts.
    fn editor_world() -> World {
        let project = Project::new();
        let mut world = World::new();
        world.insert_resource(SimHost {
            world: world_from(&project),
            running: false,
            speed: 1.0,
            accumulator: 0.0,
            rng: Rng::seed(1),
        });
        world.insert_resource(project);
        world
    }

    /// The first animal of `world`.
    fn first(world: &World) -> Agent {
        let Some(agent) = world.resource::<SimHost>().world.agents.first() else {
            panic!("the new project has animals");
        };
        agent.clone()
    }

    // ---- change_profile -----------------------------------------------------

    /// UT-183 A re-roll draws the personality of the new seed unless the animal is
    /// locked, a trait stays within 0–100, a preset sets every trait, and a quirk is
    /// added once, up to `QUIRKS_MAX`, and removed by its words, twice doing no more.
    #[test]
    fn each_profile_change_does_what_it_says() {
        let world = editor_world();
        let mut agent = first(&world);
        let host = world.resource::<SimHost>();
        let Some(species) = host.world.species.get(&agent.species) else {
            panic!("the animal's species is there");
        };
        change_profile(&mut agent, species, &ProfileChange::Reroll(99));
        let drawn = generate_personality(&species.personality, &species.quirks, 99);
        assert_eq!(
            (agent.seed, agent.traits, agent.quirks.clone()),
            (99, drawn.0, drawn.1)
        );
        change_profile(&mut agent, species, &ProfileChange::Lock(true));
        change_profile(&mut agent, species, &ProfileChange::Reroll(7));
        assert_eq!(agent.seed, 99);
        change_profile(&mut agent, species, &ProfileChange::Trait(Trait::Fear, 250));
        assert_eq!(agent.traits[Trait::Fear], 100);
        let Some(shy) = built_in_presets().into_iter().nth(1) else {
            panic!("there are presets");
        };
        change_profile(
            &mut agent,
            species,
            &ProfileChange::Preset(shy.name, shy.traits),
        );
        assert_eq!(agent.traits, shy.traits);
        agent.quirks.clear();
        for n in 0..=QUIRKS_MAX {
            let quirk = ProfileChange::AddQuirk(format!("quirk {n}"));
            change_profile(&mut agent, species, &quirk);
            change_profile(&mut agent, species, &quirk);
        }
        assert_eq!(agent.quirks.len(), QUIRKS_MAX);
        let first = ProfileChange::RemoveQuirk("quirk 0".to_string());
        change_profile(&mut agent, species, &first);
        change_profile(&mut agent, species, &first);
        assert_eq!(agent.quirks.first().map(String::as_str), Some("quirk 1"));
        assert_eq!(agent.quirks.len(), QUIRKS_MAX - 1);
    }

    /// UT-189 A test button changes only the situation, within its distances; a click
    /// on an animal that would change nothing makes no edit; and a re-roll with no
    /// seed drawn, as for a locked animal, makes none.
    #[test]
    fn a_click_that_changes_nothing_makes_no_edit() {
        let world = editor_world();
        let mut agent = first(&world);
        let host = world.resource::<SimHost>();
        let Some(species) = host.world.species.get(&agent.species) else {
            panic!("the animal's species is there");
        };
        let start = ReactionTest::default().0;
        let far = test_change(start, &PageAction::DistanceBy(DISTANCE_M.1 * 2.0));
        assert_eq!(far.map(|s| s.dist_m), Some(DISTANCE_M.1));
        assert_eq!(test_change(start, &PageAction::Lock), None);
        agent.traits[Trait::Fear] = 100;
        let changes = |action: PageAction, seed| {
            let change = profile_change(&action, &agent, seed)?;
            let mut probe = agent.clone();
            change_profile(&mut probe, species, &change);
            (probe != agent).then_some(change)
        };
        assert_eq!(
            changes(PageAction::TraitBy(Trait::Fear, TRAIT_STEP), None),
            None
        );
        assert!(changes(PageAction::TraitBy(Trait::Fear, -TRAIT_STEP), None).is_some());
        assert_eq!(
            changes(PageAction::RemoveQuirk("none".to_string()), None),
            None
        );
        assert_eq!(changes(PageAction::Reroll, None), None);
        assert!(changes(PageAction::Reroll, Some(7)).is_some());
    }

    // ---- draft_survives -----------------------------------------------------

    /// UT-209 A name typed and not yet entered survives a re-roll or a lock of the
    /// same animal, and not a change of animal or of its name.
    #[test]
    fn a_typed_name_survives_a_reroll_or_a_lock() {
        let header = Entity::PLACEHOLDER;
        let profile = |name: Option<&str>, seed, locked| Profile {
            name: name.map(ToString::to_string),
            seed,
            locked,
            traits: TraitMap::default(),
            quirks: Vec::new(),
            learning: Learning::default(),
        };
        let was = (header, Some(0), Some(profile(None, 1, false)));
        let locked = (header, Some(0), Some(profile(None, 1, true)));
        let rerolled = (header, Some(0), Some(profile(None, 2, false)));
        let renamed = (header, Some(0), Some(profile(Some("Clover"), 1, false)));
        let other = (header, Some(1), Some(profile(None, 1, false)));
        assert!(draft_survives(&was, &locked));
        assert!(draft_survives(&was, &rerolled));
        assert!(!draft_survives(&was, &renamed));
        assert!(!draft_survives(&was, &other));
    }

    // ---- ProfileEdit --------------------------------------------------------

    /// UT-184 An edit of an animal is undone whole, its toast names a preset applied,
    /// and a name is refused empty or past `NAME_MAX_CHARS`.
    #[test]
    fn an_edit_of_an_animal_is_undone_whole() {
        let mut world = editor_world();
        let before = first(&world);
        let Some(curious) = built_in_presets().into_iter().nth(2) else {
            panic!("there are presets");
        };
        let mut edit = ProfileEdit {
            index: 0,
            change: ProfileChange::Preset(curious.name, curious.traits),
            before: None,
            animal: String::new(),
        };
        edit.apply(&mut world);
        assert_eq!(first(&world).traits, curious.traits);
        assert!(
            edit.toast()
                .is_some_and(|words| words.contains(tr("SCR-13-07.curious")))
        );
        edit.undo(&mut world);
        assert_eq!(first(&world), before);
        assert_eq!(check_name("  Pipoca "), Ok("Pipoca".to_string()));
        assert_eq!(check_name("   "), Err("MSG-029.empty"));
        assert_eq!(
            check_name(&"x".repeat(NAME_MAX_CHARS + 1)),
            Err("MSG-029.long")
        );
    }

    // ---- result_line --------------------------------------------------------

    /// UT-185 A test result reads as the animal, then each thing it did with its
    /// seconds, and says when it stayed calm.
    #[test]
    fn a_result_reads_as_what_the_animal_did() {
        let result = SandboxResult {
            id: 0,
            segments: vec![
                Segment {
                    doing: Doing::Choosing,
                    secs: 0.25,
                },
                Segment {
                    doing: Doing::Reaction("flee".to_string()),
                    secs: 9.75,
                },
            ],
            reacted: true,
        };
        let line = result_line("Rabbit 1", &result);
        assert!(line.starts_with("Rabbit 1: "));
        assert!(line.contains("flee 9.8"), "{line}");
        let calm = SandboxResult {
            reacted: false,
            ..result
        };
        assert!(result_line("Rabbit 1", &calm).ends_with(tr("SCR-14-06.calm")));
    }

    // ---- scenes -------------------------------------------------------------

    /// UT-186 Every button of the Individuals page carries its External Design item
    /// and a tooltip, with its words in the table.
    #[test]
    fn every_individuals_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(reroll_button());
        assert_controls_explained(lock_button(false));
        assert_controls_explained(see_button());
        assert_controls_explained(step_button("SCR-03.less", "SCR-13-09"));
        assert_controls_explained(step_button("SCR-03.more", "SCR-14-02"));
        assert_controls_explained(quirk_button("× quirk".to_string()));
        for preset in built_in_presets() {
            assert_controls_explained(page_button(preset_key(preset.name), "SCR-13-07", false));
        }
        for (key, item) in [
            ("SCR-14-01.player", "SCR-14-01"),
            ("SCR-14-01.noise", "SCR-14-01"),
            ("SCR-14-03.still", "SCR-14-03"),
            ("SCR-14-03.walk", "SCR-14-03"),
            ("SCR-14-03.run", "SCR-14-03"),
            ("SCR-14-04.front", "SCR-14-04"),
            ("SCR-14-04.behind", "SCR-14-04"),
            ("SCR-14-05.calm", "SCR-14-05"),
            ("SCR-14-05.carries", "SCR-14-05"),
            ("SCR-14-05.against", "SCR-14-05"),
        ] {
            assert_controls_explained(page_button(key, item, false));
        }
    }
}
