//! Checking a species that was read from a file (API-IO-003): its links must lead
//! somewhere, its reaction graph must have no cycles, its branch weights must sum to
//! 100 and its numbers must lie in their ranges. What can be fixed is fixed with a
//! warning; what cannot is an error.
use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::model::{ReactionNode, Species, WeightedRef};

// ==== Config =================================================================

/// What every list of branch weights sums to.
const WEIGHT_TOTAL: u32 = 100;
/// The longest species name.
const MAX_NAME_CHARS: usize = 40;

// ---- field ranges (Detailed Design 6.2) -------------------------------------

const SPEED_M_S: (f32, f32) = (0.2, 8.0);
const FLEE_SPEED_M_S: (f32, f32) = (1.0, 20.0);
const SENSE_RANGE_M: (f32, f32) = (0.0, 100.0);
const VISION_ANGLE_DEG: (f32, f32) = (30.0, 360.0);
const SHARE: (f32, f32) = (0.0, 1.0);
const RATE_PER_H: (f32, f32) = (0.0, 60.0);
const FEAR_THRESHOLD: (f32, f32) = (0.0, 100.0);
const HEALTH_MAX: (f32, f32) = (5.0, 200.0);
const HEAL_PER_H: (f32, f32) = (0.0, 20.0);
const NOISE: (f32, f32) = (0.0, 0.4);
const ACTIVITY_WEIGHT: (f32, f32) = (0.0, 2.0);
const STEP_SECS: (f32, f32) = (0.1, 120.0);
const MARK_EVERY_MIN: (f32, f32) = (5.0, 240.0);
const MARK_LASTS_H: (f32, f32) = (1.0, 168.0);
/// What a life stage may multiply speeds, senses and need rates by.
const STAGE_FACTOR: (f32, f32) = (0.1, 3.0);
/// The ages a life stage may end at, in game hours: up to about 50 game years.
const STAGE_UNTIL_H: (f32, f32) = (0.0, 438_000.0);
/// What a species' learning rate, bound and forgetting may be (FR-803, FR-808).
const LEARNING_SHARE: (f32, f32) = (0.0, 1.0);
const TRAIT_BASE: u8 = 100;
const TRAIT_VARIATION: u8 = 50;

// ==== Errors =================================================================

/// ERR-01 What makes a species unusable; the editor shows MSG-013.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidateError {
    #[error("the species has no name, or one longer than 40 characters")]
    BadName,
    #[error("{from} leads to the reaction \"{to}\", which does not exist")]
    UnknownRef { from: String, to: String },
    #[error("the activity \"{0}\" is a choice but does not exist")]
    UnknownActivity(String),
    #[error("the reaction \"{0}\" leads back to itself")]
    Cycle(String),
}

/// ERR-01 Something that was wrong in the file and has been fixed; the editor lists
/// them in MSG-031.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Warning {
    /// The weights after this node did not sum to 100 and were scaled to.
    WeightsNormalised(String),
    /// This field was outside its range and was brought into it.
    Clamped(String),
}

// ==== Systems ================================================================

/// API-IO-003 Checks a species and fixes what it can: links to reactions and
/// activities that do not exist, or a cycle in the reaction graph, are errors; branch
/// weights that do not sum to 100 are scaled to it and numbers out of range are
/// brought into it, each with a warning.
pub fn validate_species(species: &mut Species) -> Result<Vec<Warning>, ValidateError> {
    let name_chars = species.species.trim().chars().count();
    if name_chars == 0 || name_chars > MAX_NAME_CHARS {
        return Err(ValidateError::BadName);
    }
    let threat = &species.brain.threat;
    check_refs("the first reaction", &threat.first, &threat.reactions)?;
    for (id, node) in &threat.reactions {
        check_refs(
            &format!("the reaction \"{id}\""),
            &node.next,
            &threat.reactions,
        )?;
    }
    if let Some(node) = find_cycle(&threat.reactions) {
        return Err(ValidateError::Cycle(node));
    }
    if let Some(missing) = species
        .brain
        .choose
        .options
        .iter()
        .find(|name| !species.activities.contains_key(*name))
    {
        return Err(ValidateError::UnknownActivity(missing.clone()));
    }
    let mut warnings = Vec::new();
    let threat = &mut species.brain.threat;
    if normalise(&mut threat.first) {
        warnings.push(Warning::WeightsNormalised("threat".to_string()));
    }
    for (id, node) in &mut threat.reactions {
        if normalise(&mut node.next) {
            warnings.push(Warning::WeightsNormalised(id.clone()));
        }
    }
    clamp_ranges(species, &mut warnings);
    Ok(warnings)
}

// ==== Helpers ================================================================

/// An error when one of `links` leads to a reaction that does not exist.
fn check_refs(
    from: &str,
    links: &[WeightedRef],
    reactions: &BTreeMap<String, ReactionNode>,
) -> Result<(), ValidateError> {
    match links.iter().find(|(to, _)| !reactions.contains_key(to)) {
        Some((to, _)) => Err(ValidateError::UnknownRef {
            from: from.to_string(),
            to: to.clone(),
        }),
        None => Ok(()),
    }
}

/// A reaction on a cycle of the graph, the first one found in id order; `None` when
/// the graph has none. Every link is known to lead to a node.
fn find_cycle(reactions: &BTreeMap<String, ReactionNode>) -> Option<String> {
    // depth first, with the nodes on the current path and those already cleared
    fn visit<'a>(
        id: &'a str,
        reactions: &'a BTreeMap<String, ReactionNode>,
        path: &mut BTreeSet<&'a str>,
        cleared: &mut BTreeSet<&'a str>,
    ) -> Option<String> {
        if cleared.contains(id) {
            return None;
        }
        if !path.insert(id) {
            return Some(id.to_string());
        }
        for (next, _) in reactions
            .get(id)
            .map(|n| n.next.as_slice())
            .unwrap_or_default()
        {
            if let Some(found) = visit(next, reactions, path, cleared) {
                return Some(found);
            }
        }
        path.remove(id);
        cleared.insert(id);
        None
    }
    let mut cleared = BTreeSet::new();
    reactions
        .keys()
        .find_map(|id| visit(id, reactions, &mut BTreeSet::new(), &mut cleared))
}

/// Scales the weights of `links` to sum to exactly 100, the largest remainders
/// rounded up first (as ALG-07), and an even split when they are all 0; says whether
/// they had to change. An empty list stays empty.
pub(crate) fn normalise(links: &mut [WeightedRef]) -> bool {
    let total: u32 = links.iter().map(|(_, w)| u32::from(*w)).sum();
    if links.is_empty() || total == WEIGHT_TOTAL {
        return false;
    }
    let count = links.len() as u32;
    let exact: Vec<f64> = links
        .iter()
        .map(|(_, w)| {
            if total == 0 {
                f64::from(WEIGHT_TOTAL) / f64::from(count)
            } else {
                f64::from(WEIGHT_TOTAL) * f64::from(*w) / f64::from(total)
            }
        })
        .collect();
    let mut floors: Vec<u32> = exact.iter().map(|x| x.floor() as u32).collect();
    let short = WEIGHT_TOTAL - floors.iter().sum::<u32>();
    let mut by_remainder: Vec<usize> = (0..links.len()).collect();
    by_remainder.sort_by(|&a, &b| {
        let fract = |i: usize| exact.get(i).map_or(0.0, |x| x.fract());
        fract(b).total_cmp(&fract(a)).then(a.cmp(&b))
    });
    for &i in by_remainder.iter().take(short as usize) {
        if let Some(floor) = floors.get_mut(i) {
            *floor += 1;
        }
    }
    for ((_, w), floor) in links.iter_mut().zip(floors) {
        // a share of 100 always fits a u8
        *w = u8::try_from(floor).unwrap_or(u8::MAX);
    }
    true
}

/// Brings every ranged number of the species into its range (Detailed Design 6.2),
/// with a warning naming each field that moved.
fn clamp_ranges(species: &mut Species, warnings: &mut Vec<Warning>) {
    let s = &mut *species;
    clamp(
        warnings,
        "locomotion.speed".into(),
        &mut s.locomotion.speed,
        SPEED_M_S,
    );
    clamp(
        warnings,
        "locomotion.flee_speed".into(),
        &mut s.locomotion.flee_speed,
        FLEE_SPEED_M_S,
    );
    clamp(
        warnings,
        "senses.vision".into(),
        &mut s.senses.vision,
        SENSE_RANGE_M,
    );
    clamp(
        warnings,
        "senses.angle".into(),
        &mut s.senses.angle,
        VISION_ANGLE_DEG,
    );
    clamp(
        warnings,
        "senses.hearing".into(),
        &mut s.senses.hearing,
        SENSE_RANGE_M,
    );
    clamp(
        warnings,
        "senses.smell".into(),
        &mut s.senses.smell,
        SENSE_RANGE_M,
    );
    clamp(
        warnings,
        "senses.night_vision".into(),
        &mut s.senses.night_vision,
        SHARE,
    );
    clamp(
        warnings,
        "needs.hunger_per_h".into(),
        &mut s.needs.hunger_per_h,
        RATE_PER_H,
    );
    clamp(
        warnings,
        "needs.thirst_per_h".into(),
        &mut s.needs.thirst_per_h,
        RATE_PER_H,
    );
    clamp(
        warnings,
        "needs.fatigue_per_h".into(),
        &mut s.needs.fatigue_per_h,
        RATE_PER_H,
    );
    clamp(
        warnings,
        "needs.fear_threshold".into(),
        &mut s.needs.fear_threshold,
        FEAR_THRESHOLD,
    );
    clamp(warnings, "health.max".into(), &mut s.health.max, HEALTH_MAX);
    clamp(
        warnings,
        "health.pain_resist".into(),
        &mut s.health.pain_resist,
        SHARE,
    );
    clamp(
        warnings,
        "health.heal_per_h".into(),
        &mut s.health.heal_per_h,
        HEAL_PER_H,
    );
    clamp(
        warnings,
        "health.limp_below".into(),
        &mut s.health.limp_below,
        SHARE,
    );
    clamp(
        warnings,
        "brain.choose.noise".into(),
        &mut s.brain.choose.noise,
        NOISE,
    );
    clamp(
        warnings,
        "scent_marks.every_min".into(),
        &mut s.scent_marks.every_min,
        MARK_EVERY_MIN,
    );
    clamp(
        warnings,
        "scent_marks.lasts_h".into(),
        &mut s.scent_marks.lasts_h,
        MARK_LASTS_H,
    );
    for (name, activity) in &mut s.activities {
        clamp(
            warnings,
            format!("activities.{name}.weight"),
            &mut activity.weight,
            ACTIVITY_WEIGHT,
        );
        for (i, step) in activity.steps.iter_mut().enumerate() {
            let field = format!("activities.{name}.steps[{i}].secs");
            clamp(warnings, field.clone(), &mut step.secs.0, STEP_SECS);
            clamp(warnings, field, &mut step.secs.1, STEP_SECS);
            if step.secs.1 < step.secs.0 {
                step.secs.1 = step.secs.0;
                warnings.push(Warning::Clamped(format!(
                    "activities.{name}.steps[{i}].secs"
                )));
            }
        }
    }
    for (i, stage) in s.stages.iter_mut().enumerate() {
        let field = |what: &str| format!("stages[{i}].{what}");
        clamp(warnings, field("speed"), &mut stage.speed, STAGE_FACTOR);
        clamp(warnings, field("senses"), &mut stage.senses, STAGE_FACTOR);
        clamp(warnings, field("needs"), &mut stage.needs, STAGE_FACTOR);
        if let Some(until_h) = &mut stage.until_h {
            clamp(warnings, field("until_h"), until_h, STAGE_UNTIL_H);
        }
    }
    let learning = &mut s.learning;
    clamp(
        warnings,
        "learning.rate".into(),
        &mut learning.rate,
        LEARNING_SHARE,
    );
    clamp(
        warnings,
        "learning.max_shift".into(),
        &mut learning.max_shift,
        LEARNING_SHARE,
    );
    clamp(
        warnings,
        "learning.forget_per_h".into(),
        &mut learning.forget_per_h,
        LEARNING_SHARE,
    );
    for (name, bound) in &mut learning.bounds {
        clamp(
            warnings,
            format!("learning.bounds.{name}"),
            bound,
            LEARNING_SHARE,
        );
    }
    for (map, limit, what) in [
        (&mut s.personality.base, TRAIT_BASE, "base"),
        (&mut s.personality.variation, TRAIT_VARIATION, "variation"),
    ] {
        for (t, v) in map.iter_mut() {
            if *v > limit {
                *v = limit;
                warnings.push(Warning::Clamped(format!("personality.{what}.{t:?}")));
            }
        }
    }
}

/// Brings `value` into `(min, max)`, a NaN to `min`, with a warning naming `field`
/// when it moved.
fn clamp(warnings: &mut Vec<Warning>, field: String, value: &mut f32, (min, max): (f32, f32)) {
    // a NaN fails every comparison, so it is brought to the lower end too
    let fixed = if value.is_nan() {
        min
    } else {
        value.clamp(min, max)
    };
    if fixed != *value {
        *value = fixed;
        warnings.push(Warning::Clamped(field));
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FleeTarget, Reaction};

    /// A species whose graph freezes first and then flees, with `next` after the
    /// freeze.
    fn freezer(next: Vec<WeightedRef>) -> Species {
        let mut species = Species::diurnal(10.0);
        species.brain.threat.first = vec![("freeze".to_string(), 100)];
        species.brain.threat.reactions = BTreeMap::from([
            (
                "freeze".to_string(),
                ReactionNode {
                    do_: Reaction::Freeze { secs: 2.0 },
                    next,
                },
            ),
            (
                "flee".to_string(),
                ReactionNode {
                    do_: Reaction::Flee {
                        to: FleeTarget::Away,
                    },
                    next: Vec::new(),
                },
            ),
        ]);
        species
    }

    // ---- validate_species ---------------------------------------------------

    /// UT-029 A branch to a reaction that does not exist is refused.
    #[test]
    fn a_branch_to_nowhere_is_refused() {
        let mut species = freezer(vec![("run".to_string(), 100)]);
        assert_eq!(
            validate_species(&mut species),
            Err(ValidateError::UnknownRef {
                from: "the reaction \"freeze\"".to_string(),
                to: "run".to_string(),
            })
        );
    }

    /// UT-091 A graph that leads back to where it started is refused.
    #[test]
    fn a_cycle_is_refused() {
        let mut species = freezer(vec![("flee".to_string(), 100)]);
        if let Some(flee) = species.brain.threat.reactions.get_mut("flee") {
            flee.next = vec![("freeze".to_string(), 100)];
        }
        assert!(matches!(
            validate_species(&mut species),
            Err(ValidateError::Cycle(_))
        ));
    }

    /// UT-092 Weights that do not sum to 100 are scaled to it, with a warning.
    #[test]
    fn weights_are_scaled_to_100() {
        let mut species = freezer(vec![("flee".to_string(), 30)]);
        let warnings = validate_species(&mut species);
        assert_eq!(
            warnings,
            Ok(vec![Warning::WeightsNormalised("freeze".to_string())])
        );
        let next = species
            .brain
            .threat
            .reactions
            .get("freeze")
            .map(|n| n.next.clone());
        assert_eq!(next, Some(vec![("flee".to_string(), 100)]));
    }

    /// UT-093 Three equal weights split 100 with the leftover on the first, and all
    /// zeros split it evenly.
    #[test]
    fn rounding_keeps_the_sum_at_100() {
        let mut links: Vec<WeightedRef> = ["a", "b", "c"]
            .iter()
            .map(|id| (id.to_string(), 1))
            .collect();
        assert!(normalise(&mut links));
        let weights: Vec<u8> = links.iter().map(|(_, w)| *w).collect();
        assert_eq!(weights, vec![34, 33, 33]);
        let mut zeros = vec![("a".to_string(), 0), ("b".to_string(), 0)];
        normalise(&mut zeros);
        assert_eq!(zeros, vec![("a".to_string(), 50), ("b".to_string(), 50)]);
    }

    /// UT-094 A number out of its range is brought into it, with a warning naming the
    /// field; a choice that does not exist is refused.
    #[test]
    fn ranges_are_clamped_and_missing_choices_refused() {
        let mut species = freezer(vec![("flee".to_string(), 100)]);
        species.senses.vision = 500.0;
        let warnings = validate_species(&mut species);
        assert_eq!(
            warnings,
            Ok(vec![Warning::Clamped("senses.vision".to_string())])
        );
        assert_eq!(species.senses.vision, SENSE_RANGE_M.1);
        species.brain.choose.options = vec!["fly".to_string()];
        assert_eq!(
            validate_species(&mut species),
            Err(ValidateError::UnknownActivity("fly".to_string()))
        );
    }
}
