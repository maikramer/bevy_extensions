//! MOD-068 SCR-13-12…14 What an animal learned against its species (FR-805): its
//! life stage and age, the frights and fights it lived through, each reaction and
//! activity it leans toward or away from, the abilities it has and how it came by
//! them, and its instincts, with the buttons that reset and lock its learning.
use bevy::prelude::*;
use noetic::noetic_core::agent::Agent;
use noetic::noetic_core::growth::stage_at;
use noetic::noetic_core::learning::abilities::UnlockedBy;
use noetic::noetic_core::learning::{Learned, Learning};
use noetic::noetic_core::model::Species;

use super::{PageAction, page_button, spawn_heading, spawn_row, spawn_text};
use crate::i18n::tr;

// ==== Config =================================================================

/// Game hours in a day, to show an age in days.
const HOURS_PER_DAY: f32 = 24.0;
/// A learned shift as a percentage.
const PERCENT: f32 = 100.0;

// ==== Key ====================================================================

/// What the card shows, to know when to build it again: the stage, the age in whole
/// days, the counts, each shift in whole percent, the abilities with how they came,
/// the instincts and the lock.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct LearningKey {
    stage: Option<String>,
    days: u32,
    counts: (u32, u32, u32),
    shifts: Vec<(Learned, i32)>,
    unlocked: Vec<(String, UnlockedBy)>,
    instincts: Vec<String>,
    locked: bool,
}

impl LearningKey {
    /// The key of `agent` of `species` now.
    pub(super) fn of(agent: &Agent, species: Option<&Species>) -> Self {
        let learning = &agent.learning;
        LearningKey {
            stage: species
                .and_then(|species| stage_at(species, agent.age_h))
                .map(|stage| stage.name.clone()),
            // an age of a few thousand days at most, so the cast is exact
            days: (agent.age_h / HOURS_PER_DAY).floor() as u32,
            counts: (
                learning.frights_survived,
                learning.fights_won,
                learning.fights_lost,
            ),
            shifts: learning
                .shifts
                .iter()
                .map(|(what, &shift)| (what.clone(), percent(shift)))
                .filter(|(_, pct)| *pct != 0)
                .collect(),
            unlocked: learning
                .unlocked
                .iter()
                .map(|(name, &how)| (name.clone(), how))
                .collect(),
            instincts: learning.instincts.iter().cloned().collect(),
            locked: learning.locked,
        }
    }
}

// ==== Systems ================================================================

/// SCR-13-12…14 Spawns the learning card of `agent` under `root`.
pub(super) fn spawn_learning(
    commands: &mut Commands,
    root: Entity,
    agent: &Agent,
    species: Option<&Species>,
) {
    spawn_heading(commands, root, "SCR-13-12.label");
    let key = LearningKey::of(agent, species);
    for line in learning_lines(&key) {
        spawn_text(commands, root, line);
    }
    let row = spawn_row(commands, root);
    commands
        .spawn_scene(page_button("SCR-13-13.label", "SCR-13-13", false))
        .insert((PageAction::ResetLearning, ChildOf(row)));
    commands
        .spawn_scene(page_button("SCR-13-14.label", "SCR-13-14", key.locked))
        .insert((PageAction::LockLearning, ChildOf(row)));
}

// ==== Helpers ================================================================

/// The lines the card shows of `key`: the age, with the stage when the species has
/// stages, the counts, then each shift, ability and instinct, or that nothing was
/// learned yet.
fn learning_lines(key: &LearningKey) -> Vec<String> {
    let days = key.days.to_string();
    let age = match &key.stage {
        Some(stage) => tr("SCR-13-12.stage")
            .replace("{stage}", stage)
            .replace("{days}", &days),
        None => tr("SCR-13-12.age").replace("{days}", &days),
    };
    let (frights, won, lost) = key.counts;
    let counts = tr("SCR-13-12.counts")
        .replace("{frights}", &frights.to_string())
        .replace("{won}", &won.to_string())
        .replace("{lost}", &lost.to_string());
    let mut lines = vec![age, counts];
    for (what, pct) in &key.shifts {
        let (words, name) = match what {
            Learned::Reaction(name) => ("SCR-13-12.reaction", name),
            Learned::Activity(name) => ("SCR-13-12.activity", name),
        };
        let line = tr(words)
            .replace("{name}", name)
            .replace("{pct}", &format!("{pct:+}"));
        lines.push(line);
    }
    for (name, how) in &key.unlocked {
        let words = match how {
            UnlockedBy::Experience => "SCR-13-12.experience",
            UnlockedBy::Taught => "SCR-13-12.taught",
            UnlockedBy::Trained => "SCR-13-12.trained",
        };
        lines.push(tr(words).replace("{name}", name));
    }
    for name in &key.instincts {
        lines.push(tr("SCR-13-12.instinct").replace("{name}", name));
    }
    if key.shifts.is_empty() && key.unlocked.is_empty() && key.instincts.is_empty() {
        lines.push(tr("SCR-13-12.none").to_string());
    }
    lines
}

/// A learned shift in whole percent.
fn percent(shift: f32) -> i32 {
    // a shift within ±1, so the percentage fits an i32
    (shift * PERCENT).round() as i32
}

/// What the learning of an animal is after a reset: nothing learned, its instincts
/// kept, since it was born with them, and its lock as it was (API-IND-012).
pub(super) fn reset(learning: &Learning) -> Learning {
    Learning {
        instincts: learning.instincts.clone(),
        locked: learning.locked,
        ..Learning::default()
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    /// UT-034 The buttons of the card carry their External Design item and a tooltip,
    /// with their words in the table.
    #[test]
    fn every_learning_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(page_button("SCR-13-13.label", "SCR-13-13", false));
        assert_controls_explained(page_button("SCR-13-14.label", "SCR-13-14", true));
    }

    /// UT-223 The card shows the age, the counts and every shift, ability and
    /// instinct, and a reset forgets what was learned but keeps the instincts and the
    /// lock.
    #[test]
    fn the_card_shows_what_was_learned_and_a_reset_keeps_the_instincts() {
        let mut agent = Agent::new("rabbit", 1, Vec2::ZERO);
        agent.age_h = 50.0;
        let learning = &mut agent.learning;
        learning
            .shifts
            .insert(Learned::Reaction("flee".into()), 0.2);
        learning.unlocked.insert("dodge".into(), UnlockedBy::Taught);
        learning.instincts.insert("dig".into());
        learning.locked = true;
        let lines = learning_lines(&LearningKey::of(&agent, None));
        assert_eq!(lines.len(), 5, "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|line| line.contains("flee") && line.contains("+20"))
        );
        let after = reset(&agent.learning);
        assert!(after.shifts.is_empty() && after.unlocked.is_empty());
        assert!(after.instincts.contains("dig") && after.locked);
    }
}
