//! MOD-072 Growth and society of a species in the Brain details (SCR-03-17 to
//! SCR-03-21): its life stages, how it learns, whether it is social, how near it meets
//! strangers and its ways of life on the root block, and the condition that unlocks
//! an activity or a reaction on that block's own details (FR-801, FR-803, FR-804,
//! FR-901, FR-911). Every change is one undoable edit of the species.
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::model::{
    Ability, LifeStage, Outsiders, SocialSpec, Species, Unlock, Way, WayWhen,
};

use super::camera::GraphView;
use super::details::{spawn_part, step_button, value_row};
use crate::app::Area;
use crate::i18n::tr;
use crate::project::{Command, EditorCommand, Project};
use crate::sim_host::SimHost;
use crate::theme::{Tooltip, UiItem, button, text_dim};

// ==== Config =================================================================

/// How far one click moves each value.
const HOURS_STEP: f32 = 24.0;
const FACTOR_STEP: f32 = 0.1;
const SHARE_STEP: f32 = 0.01;
const METRES_STEP: f32 = 1.0;
const POINTS_STEP: f32 = 5.0;
const KILLS_STEP: f32 = 0.5;
/// The ranges each value is kept within (Detailed Design 6.2).
const FACTOR: (f32, f32) = (0.1, 3.0);
const SHARE: (f32, f32) = (0.0, 1.0);
const STRANGERS_M: (f32, f32) = (1.0, 100.0);
const FADE_PER_H: (f32, f32) = (0.0, 10.0);
const SETTLE_H: (f32, f32) = (1.0, 1000.0);
const SCARCITY: (f32, f32) = (0.0, 100.0);
const VIOLENCE: (f32, f32) = (0.0, 100.0);
const OPENNESS: (f32, f32) = (-100.0, 100.0);
const SHAKE: (f32, f32) = (0.0, 2.0);
/// The age a new stage ends at past the one before it, and the most stages a species
/// takes.
const NEW_STAGE_H: f32 = 720.0;
const STAGES_MAX: usize = 6;
/// The counts a new unlock condition starts at.
const START_FRIGHTS: u32 = 3;
const START_HOURS: f32 = 240.0;
const START_FIGHTS: u32 = 1;

// ==== Plugin =================================================================

/// Applies the growth buttons of the details while the Brain area is shown.
pub(super) fn plugin(app: &mut App) {
    app.add_observer(growth_on_click);
}

// ==== Components =============================================================

/// TYP-32 What a growth button of the details changes on the species shown.
#[derive(Component, Debug, Clone, PartialEq)]
pub(super) enum Growth {
    AddStage,
    RemoveStage,
    StageUntil(usize, f32),
    StageSpeed(usize, f32),
    StageSenses(usize, f32),
    StageNeeds(usize, f32),
    Rate(f32),
    MaxShift(f32),
    Forget(f32),
    /// Steps the kind of condition that unlocks the activity or reaction named.
    UnlockKind(String, i8),
    /// Moves the count or stage of that condition.
    UnlockCount(String, i8),
    Social(bool),
    Strangers(f32),
    Fade(f32),
    Settle(f32),
    AddWay,
    RemoveWay(usize),
    WayAttacks(usize),
    WayTalks(usize),
    WayEats(usize),
    WayShake(usize, f32),
    WayScarcity(usize, f32),
    WayViolence(usize, f32),
    WayOpenFrom(usize, f32),
    WayOpenTo(usize, f32),
}

// ==== Commands ===============================================================

/// API-BRN-030 One undoable change of the growth or society of a species.
struct SpeciesEdit {
    species: String,
    change: Growth,
    before: Option<Species>,
}

impl Command for SpeciesEdit {
    fn apply(&mut self, world: &mut World) {
        let Some(mut species) = world
            .resource::<Project>()
            .species
            .get(&self.species)
            .cloned()
        else {
            return;
        };
        self.before = Some(species.clone());
        apply_growth(&mut species, &self.change);
        put_species(world, &self.species, species);
    }

    fn undo(&mut self, world: &mut World) {
        if let Some(before) = self.before.clone() {
            put_species(world, &self.species, before);
        }
    }
}

// ==== Systems ================================================================

/// API-BRN-030 A growth button was clicked: its change of the species shown goes
/// through the history.
fn growth_on_click(
    activate: On<Activate>,
    actions: Query<&Growth>,
    view: Res<GraphView>,
    state: Res<State<Area>>,
    mut history: MessageWriter<EditorCommand>,
) {
    if *state.get() != Area::Brain {
        return;
    }
    let (Ok(change), Some(name)) = (actions.get(activate.entity), view.species.as_ref()) else {
        return;
    };
    history.write(EditorCommand::Do(Box::new(SpeciesEdit {
        species: name.clone(),
        change: change.clone(),
        before: None,
    })));
}

/// SCR-03-17…21 Spawns on the root block's details the life stages, the learning,
/// the society and the ways of life of `species`, each with its buttons.
pub(super) fn spawn_species_growth(commands: &mut Commands, root: Entity, species: &Species) {
    heading(commands, root, "SCR-03-17.label");
    let last = species.stages.len().saturating_sub(1);
    for (i, stage) in species.stages.iter().enumerate() {
        let words = match stage.until_h {
            Some(h) => tr("SCR-03-17.until")
                .replace("{name}", &stage.name)
                .replace("{h}", &format!("{h:.0}")),
            None => tr("SCR-03-17.for_life").replace("{name}", &stage.name),
        };
        if i < last {
            stepper(
                commands,
                root,
                "SCR-03-17",
                words,
                Growth::StageUntil(i, -HOURS_STEP),
                Growth::StageUntil(i, HOURS_STEP),
            );
        } else {
            commands
                .spawn_scene(text_dim_owned(words))
                .insert(ChildOf(root));
        }
        for (key, value, less, more) in [
            (
                "SCR-03-17.speed",
                stage.speed,
                Growth::StageSpeed(i, -FACTOR_STEP),
                Growth::StageSpeed(i, FACTOR_STEP),
            ),
            (
                "SCR-03-17.senses",
                stage.senses,
                Growth::StageSenses(i, -FACTOR_STEP),
                Growth::StageSenses(i, FACTOR_STEP),
            ),
            (
                "SCR-03-17.needs",
                stage.needs,
                Growth::StageNeeds(i, -FACTOR_STEP),
                Growth::StageNeeds(i, FACTOR_STEP),
            ),
        ] {
            let words = tr(key).replace("{v}", &format!("{value:.1}"));
            stepper(commands, root, "SCR-03-17", words, less, more);
        }
    }
    toggles(
        commands,
        root,
        "SCR-03-17",
        &[
            ("SCR-03-17.add", false, Growth::AddStage),
            ("SCR-03-17.remove", false, Growth::RemoveStage),
        ],
    );

    heading(commands, root, "SCR-03-18.label");
    let learning = &species.learning;
    for (key, value, less, more) in [
        (
            "SCR-03-18.rate",
            learning.rate,
            Growth::Rate(-SHARE_STEP),
            Growth::Rate(SHARE_STEP),
        ),
        (
            "SCR-03-18.max",
            learning.max_shift,
            Growth::MaxShift(-SHARE_STEP * 5.0),
            Growth::MaxShift(SHARE_STEP * 5.0),
        ),
        (
            "SCR-03-18.forget",
            learning.forget_per_h,
            Growth::Forget(-SHARE_STEP / 2.0),
            Growth::Forget(SHARE_STEP / 2.0),
        ),
    ] {
        let words = tr(key).replace("{v}", &format!("{value:.3}"));
        stepper(commands, root, "SCR-03-18", words, less, more);
    }

    heading(commands, root, "SCR-03-20.label");
    let social = species.social.as_ref();
    toggles(
        commands,
        root,
        "SCR-03-20",
        &[
            ("SCR-03-20.on", social.is_some(), Growth::Social(true)),
            ("SCR-03-20.off", social.is_none(), Growth::Social(false)),
        ],
    );
    let Some(social) = social else {
        return;
    };
    for (key, value, less, more) in [
        (
            "SCR-03-20.strangers",
            social.strangers_m,
            Growth::Strangers(-METRES_STEP),
            Growth::Strangers(METRES_STEP),
        ),
        (
            "SCR-03-20.fade",
            social.fade_per_h,
            Growth::Fade(-FACTOR_STEP),
            Growth::Fade(FACTOR_STEP),
        ),
        (
            "SCR-03-20.settle",
            social.settle_h,
            Growth::Settle(-HOURS_STEP),
            Growth::Settle(HOURS_STEP),
        ),
    ] {
        let words = tr(key).replace("{v}", &format!("{value:.1}"));
        stepper(commands, root, "SCR-03-20", words, less, more);
    }

    heading(commands, root, "SCR-03-21.label");
    for (i, way) in social.ways.iter().enumerate() {
        commands
            .spawn_scene(text_dim_owned(way.name.clone()))
            .insert(ChildOf(root));
        toggles(
            commands,
            root,
            "SCR-03-21",
            &[
                (
                    "SCR-03-21.attacks",
                    way.outsiders == Outsiders::Attack,
                    Growth::WayAttacks(i),
                ),
                ("SCR-03-21.talks", way.talks, Growth::WayTalks(i)),
                ("SCR-03-21.eats", way.eats_kills, Growth::WayEats(i)),
                ("SCR-03-21.remove", false, Growth::RemoveWay(i)),
            ],
        );
        let when = &way.when;
        for (key, value, less, more) in [
            (
                "SCR-03-21.shake",
                way.shake,
                Growth::WayShake(i, -FACTOR_STEP),
                Growth::WayShake(i, FACTOR_STEP),
            ),
            (
                "SCR-03-21.scarcity",
                when.min_scarcity,
                Growth::WayScarcity(i, -POINTS_STEP),
                Growth::WayScarcity(i, POINTS_STEP),
            ),
            (
                "SCR-03-21.violence",
                when.min_violence,
                Growth::WayViolence(i, -KILLS_STEP),
                Growth::WayViolence(i, KILLS_STEP),
            ),
            (
                "SCR-03-21.open_from",
                when.min_openness,
                Growth::WayOpenFrom(i, -POINTS_STEP),
                Growth::WayOpenFrom(i, POINTS_STEP),
            ),
            (
                "SCR-03-21.open_to",
                when.max_openness,
                Growth::WayOpenTo(i, -POINTS_STEP),
                Growth::WayOpenTo(i, POINTS_STEP),
            ),
        ] {
            let words = tr(key).replace("{v}", &format!("{value:.1}"));
            stepper(commands, root, "SCR-03-21", words, less, more);
        }
    }
    toggles(
        commands,
        root,
        "SCR-03-21",
        &[("SCR-03-21.add", false, Growth::AddWay)],
    );
}

/// SCR-03-19 Spawns on an activity's or a reaction's details the condition that
/// unlocks `name`, with buttons that step its kind and its count.
pub(super) fn spawn_ability(commands: &mut Commands, root: Entity, name: &str, species: &Species) {
    let words = match species.learning.abilities.get(name).map(|a| &a.unlock) {
        None => tr("SCR-03-19.none").to_string(),
        Some(Unlock::Frights(n)) => tr("SCR-03-19.frights").replace("{n}", &n.to_string()),
        Some(Unlock::LivedH(h)) => tr("SCR-03-19.lived").replace("{n}", &format!("{h:.0}")),
        Some(Unlock::FightsWon(n)) => tr("SCR-03-19.fights").replace("{n}", &n.to_string()),
        Some(Unlock::Stage(stage)) => tr("SCR-03-19.stage").replace("{name}", stage),
        Some(Unlock::Taught) => tr("SCR-03-19.taught").to_string(),
    };
    heading(commands, root, "SCR-03-19.label");
    stepper(
        commands,
        root,
        "SCR-03-19",
        words,
        Growth::UnlockKind(name.to_string(), -1),
        Growth::UnlockKind(name.to_string(), 1),
    );
    let counted = species
        .learning
        .abilities
        .get(name)
        .is_some_and(|a| !matches!(a.unlock, Unlock::Taught));
    if counted {
        stepper(
            commands,
            root,
            "SCR-03-19",
            tr("SCR-03-19.count").to_string(),
            Growth::UnlockCount(name.to_string(), -1),
            Growth::UnlockCount(name.to_string(), 1),
        );
    }
}

// ==== Helpers ================================================================

/// API-BRN-030 Makes `change` on `species`, each value kept within its range.
pub(super) fn apply_growth(species: &mut Species, change: &Growth) {
    let by = |value: &mut f32, step: f32, (min, max): (f32, f32)| {
        *value = (*value + step).clamp(min, max);
    };
    match change {
        Growth::AddStage => add_stage(&mut species.stages),
        Growth::RemoveStage => {
            species.stages.pop();
            if let Some(last) = species.stages.last_mut() {
                last.until_h = None;
            }
        }
        Growth::StageUntil(i, step) => {
            if let Some(until) = species.stages.get_mut(*i).and_then(|s| s.until_h.as_mut()) {
                by(until, *step, (1.0, f32::MAX));
            }
        }
        Growth::StageSpeed(i, step) => stage_factor(species, *i, |s| &mut s.speed, *step),
        Growth::StageSenses(i, step) => stage_factor(species, *i, |s| &mut s.senses, *step),
        Growth::StageNeeds(i, step) => stage_factor(species, *i, |s| &mut s.needs, *step),
        Growth::Rate(step) => by(&mut species.learning.rate, *step, SHARE),
        Growth::MaxShift(step) => by(&mut species.learning.max_shift, *step, SHARE),
        Growth::Forget(step) => by(&mut species.learning.forget_per_h, *step, SHARE),
        Growth::UnlockKind(name, dir) => step_unlock(species, name, *dir),
        Growth::UnlockCount(name, dir) => count_unlock(species, name, *dir),
        Growth::Social(on) => {
            species.social = match (on, species.social.take()) {
                (true, Some(social)) => Some(social),
                (true, None) => Some(SocialSpec::default()),
                (false, _) => None,
            };
        }
        Growth::Strangers(step) => social(species, |s| by(&mut s.strangers_m, *step, STRANGERS_M)),
        Growth::Fade(step) => social(species, |s| by(&mut s.fade_per_h, *step, FADE_PER_H)),
        Growth::Settle(step) => social(species, |s| by(&mut s.settle_h, *step, SETTLE_H)),
        Growth::AddWay => social(species, |s| {
            let name = format!("way {}", s.ways.len() + 1);
            s.ways.push(Way {
                name,
                when: WayWhen::default(),
                outsiders: Outsiders::AsTheyAre,
                talks: true,
                eats_kills: false,
                shake: 1.0,
            });
        }),
        Growth::RemoveWay(i) => social(species, |s| {
            if *i < s.ways.len() {
                s.ways.remove(*i);
            }
        }),
        Growth::WayAttacks(i) => way(species, *i, |w| {
            w.outsiders = match w.outsiders {
                Outsiders::Attack => Outsiders::AsTheyAre,
                Outsiders::AsTheyAre => Outsiders::Attack,
            };
        }),
        Growth::WayTalks(i) => way(species, *i, |w| w.talks = !w.talks),
        Growth::WayEats(i) => way(species, *i, |w| w.eats_kills = !w.eats_kills),
        Growth::WayShake(i, step) => way(species, *i, |w| by(&mut w.shake, *step, SHAKE)),
        Growth::WayScarcity(i, step) => {
            way(species, *i, |w| {
                by(&mut w.when.min_scarcity, *step, SCARCITY);
            });
        }
        Growth::WayViolence(i, step) => {
            way(species, *i, |w| {
                by(&mut w.when.min_violence, *step, VIOLENCE);
            });
        }
        Growth::WayOpenFrom(i, step) => {
            way(species, *i, |w| {
                by(&mut w.when.min_openness, *step, OPENNESS);
            });
        }
        Growth::WayOpenTo(i, step) => {
            way(species, *i, |w| {
                by(&mut w.when.max_openness, *step, OPENNESS);
            });
        }
    }
}

/// Adds a stage after the last, which now ends `NEW_STAGE_H` past the one before it;
/// none past `STAGES_MAX`.
fn add_stage(stages: &mut Vec<LifeStage>) {
    if stages.len() >= STAGES_MAX {
        return;
    }
    let before = stages.iter().rev().find_map(|s| s.until_h).unwrap_or(0.0);
    if let Some(last) = stages.last_mut() {
        last.until_h = Some(before + NEW_STAGE_H);
    }
    stages.push(LifeStage {
        name: format!("stage {}", stages.len() + 1),
        ..LifeStage::default()
    });
}

/// Moves a factor of stage `i` by `step`, within `FACTOR`.
fn stage_factor(
    species: &mut Species,
    i: usize,
    field: impl Fn(&mut LifeStage) -> &mut f32,
    step: f32,
) {
    if let Some(stage) = species.stages.get_mut(i) {
        let value = field(stage);
        *value = (*value + step).clamp(FACTOR.0, FACTOR.1);
    }
}

/// Changes the social layer of a social species; nothing for any other.
fn social(species: &mut Species, change: impl FnOnce(&mut SocialSpec)) {
    if let Some(social) = species.social.as_mut() {
        change(social);
    }
}

/// Changes way `i` of a social species.
fn way(species: &mut Species, i: usize, change: impl FnOnce(&mut Way)) {
    social(species, |s| {
        if let Some(way) = s.ways.get_mut(i) {
            change(way);
        }
    });
}

/// Steps the kind of condition that unlocks `name` through none, frights, hours,
/// fights won, the second stage and teaching, keeping what it trains into.
fn step_unlock(species: &mut Species, name: &str, dir: i8) {
    let second_stage = species.stages.get(1).map(|s| s.name.clone());
    let mut kinds: Vec<Option<Unlock>> = vec![
        None,
        Some(Unlock::Frights(START_FRIGHTS)),
        Some(Unlock::LivedH(START_HOURS)),
        Some(Unlock::FightsWon(START_FIGHTS)),
    ];
    if let Some(stage) = second_stage {
        kinds.push(Some(Unlock::Stage(stage)));
    }
    kinds.push(Some(Unlock::Taught));
    let abilities = &mut species.learning.abilities;
    let now = abilities
        .get(name)
        .map(|a| std::mem::discriminant(&a.unlock));
    let at = kinds
        .iter()
        .position(|k| k.as_ref().map(std::mem::discriminant) == now)
        .unwrap_or(0);
    // a few kinds, so the index fits an isize
    let next = (at as isize + isize::from(dir)).rem_euclid(kinds.len() as isize);
    match kinds.get(next.unsigned_abs()).cloned().flatten() {
        Some(unlock) => {
            let ability = abilities.entry(name.to_string()).or_insert(Ability {
                unlock: Unlock::Taught,
                trains_into: Vec::new(),
                train_reps: 10,
            });
            ability.unlock = unlock;
        }
        None => {
            abilities.remove(name);
        }
    }
}

/// Moves the count of the condition that unlocks `name` by `dir`: a fright or a
/// fight, a day of age, or the next stage.
fn count_unlock(species: &mut Species, name: &str, dir: i8) {
    let stages: Vec<String> = species.stages.iter().map(|s| s.name.clone()).collect();
    let Some(ability) = species.learning.abilities.get_mut(name) else {
        return;
    };
    let step = |n: u32| u32::try_from((i64::from(n) + i64::from(dir)).max(1)).unwrap_or(1);
    ability.unlock = match &ability.unlock {
        Unlock::Frights(n) => Unlock::Frights(step(*n)),
        Unlock::FightsWon(n) => Unlock::FightsWon(step(*n)),
        Unlock::LivedH(h) => Unlock::LivedH((h + f32::from(dir) * HOURS_STEP).max(HOURS_STEP)),
        Unlock::Stage(stage) => {
            let at = stages.iter().position(|s| s == stage).unwrap_or(0);
            let next = (at as isize + isize::from(dir)).clamp(0, stages.len() as isize - 1);
            Unlock::Stage(stages.get(next.unsigned_abs()).cloned().unwrap_or_default())
        }
        Unlock::Taught => Unlock::Taught,
    };
}

/// Puts `species` in the project and in the running world under `name`.
fn put_species(world: &mut World, name: &str, species: Species) {
    world
        .resource_mut::<SimHost>()
        .world
        .species
        .insert(name.to_string(), species.clone());
    world
        .resource_mut::<Project>()
        .species
        .insert(name.to_string(), species);
}

/// Spawns a heading of the details.
fn heading(commands: &mut Commands, root: Entity, key: &'static str) {
    spawn_part(commands, root, text_dim(key));
}

/// Spawns a value of the details with its − and + buttons carrying `item`.
fn stepper(
    commands: &mut Commands,
    root: Entity,
    item: &'static str,
    words: String,
    less: Growth,
    more: Growth,
) {
    let row = spawn_part(commands, root, value_row(words, String::new())).id();
    for (key, action) in [("SCR-03.less", less), ("SCR-03.more", more)] {
        commands
            .spawn_scene(step_button(key, item))
            .insert((action, ChildOf(row)));
    }
}

/// Spawns a row of buttons carrying `item`, each lit as it says.
fn toggles(
    commands: &mut Commands,
    root: Entity,
    item: &'static str,
    buttons: &[(&'static str, bool, Growth)],
) {
    let row = spawn_part(
        commands,
        root,
        bsn! {
            Node {
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(4.0),
                row_gap: px(4.0),
            }
        },
    )
    .id();
    for (key, lit, action) in buttons {
        commands
            .spawn_scene(growth_button(key, item, *lit))
            .insert((action.clone(), ChildOf(row)));
    }
}

/// A word of the details that is no key of the table, such as a stage's name.
fn text_dim_owned(words: String) -> impl Scene {
    bsn! {
        Text(words)
    }
}

// ---- scenes -----------------------------------------------------------------

/// A growth button with the words of `key`, carrying `item`, lit while `lit`.
fn growth_button(key: &'static str, item: &'static str, lit: bool) -> impl Scene {
    bsn! {
        @button(key, lit)
        UiItem(item)
        Tooltip
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    /// UT-034 The growth buttons carry their External Design item and a tooltip, with
    /// their words in the table.
    #[test]
    fn every_growth_control_has_an_item_and_a_tooltip() {
        for item in [
            "SCR-03-17",
            "SCR-03-18",
            "SCR-03-19",
            "SCR-03-20",
            "SCR-03-21",
        ] {
            assert_controls_explained(step_button("SCR-03.less", item));
        }
        assert_controls_explained(growth_button("SCR-03-17.add", "SCR-03-17", false));
        assert_controls_explained(growth_button("SCR-03-21.attacks", "SCR-03-21", true));
    }

    /// UT-245 Stages are added and removed with the last one lasting for life, a
    /// species becomes social and gains a way that attacks, and values stay in range.
    #[test]
    fn the_growth_buttons_edit_the_species() {
        let mut species = Species::default();
        apply_growth(&mut species, &Growth::AddStage);
        apply_growth(&mut species, &Growth::AddStage);
        assert_eq!(species.stages.len(), 2);
        assert_eq!(species.stages[0].until_h, Some(NEW_STAGE_H));
        assert_eq!(species.stages[1].until_h, None);
        apply_growth(&mut species, &Growth::RemoveStage);
        assert_eq!(species.stages[0].until_h, None);
        apply_growth(&mut species, &Growth::StageSpeed(0, -10.0));
        assert_eq!(species.stages[0].speed, FACTOR.0);
        apply_growth(&mut species, &Growth::Social(true));
        apply_growth(&mut species, &Growth::AddWay);
        apply_growth(&mut species, &Growth::WayAttacks(0));
        let ways = species
            .social
            .as_ref()
            .map(|s| s.ways.clone())
            .unwrap_or_default();
        assert_eq!(ways.len(), 1);
        assert_eq!(ways[0].outsiders, Outsiders::Attack);
        apply_growth(&mut species, &Growth::Social(false));
        assert!(species.social.is_none());
    }

    /// UT-246 The unlock of an activity steps through the kinds and back to none, and
    /// its count moves without going below one.
    #[test]
    fn an_unlock_steps_through_its_kinds() {
        let mut species = Species::default();
        let unlock = |s: &Species| s.learning.abilities.get("dig").map(|a| a.unlock.clone());
        apply_growth(&mut species, &Growth::UnlockKind("dig".into(), 1));
        assert_eq!(unlock(&species), Some(Unlock::Frights(START_FRIGHTS)));
        for _ in 0..10 {
            apply_growth(&mut species, &Growth::UnlockCount("dig".into(), -1));
        }
        assert_eq!(unlock(&species), Some(Unlock::Frights(1)));
        apply_growth(&mut species, &Growth::UnlockKind("dig".into(), -1));
        assert_eq!(unlock(&species), None);
    }
}
