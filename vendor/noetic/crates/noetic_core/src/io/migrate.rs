//! Bringing a species file of an older schema to the current one (NFR-05, Detailed
//! Design 6.3). Each old schema is read into a type of its own and converted, so a
//! migrated file still reports its errors with a line and a column.
use std::collections::BTreeMap;

use serde::Deserialize;

use super::{ImportError, MigrateError, options, parse_error};
use crate::model::{
    Activity, AlarmKind, Brain, CURRENT_SCHEMA, ChooseSpec, GroupKind, HealthSpec, LearningSpec,
    Locomotion, NeedRates, PersonalityBase, Reaction, ReactionNode, Routine, ScentMarks, Senses,
    Shelter, Species, Srgb8, ThreatBranch,
};

// ==== Systems ================================================================

/// API-IO-004 Reads a file written at schema `from` and brings it to the current
/// schema, one version at a time; a version this build does not know is an error.
/// It reads the text rather than a `ron::Value` (as the Detailed Design had it):
/// a `Value` drops the names of enum variants, so it cannot hold a reaction.
pub fn migrate(text: &str, from: u32) -> Result<Species, ImportError> {
    match from {
        0 => {
            let v0: SpeciesV0 = options().from_str(text).map_err(parse_error)?;
            Ok(migrate_0_1(v0))
        }
        other => Err(MigrateError::Unsupported(other).into()),
    }
}

// ==== Schema 0 ===============================================================

/// A species of schema 0, the prototype export: no `schema_version`, and a plain list
/// of reactions in `brain.reaction` instead of the reaction graph.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename = "NoeticSpecies")]
struct SpeciesV0 {
    species: String,
    color: Srgb8,
    locomotion: Locomotion,
    group: GroupKind,
    shelter: Shelter,
    routine: Routine,
    senses: Senses,
    needs: NeedRates,
    health: HealthSpec,
    personality: PersonalityBase,
    #[serde(default)]
    quirks: Vec<String>,
    #[serde(default)]
    scent_marks: ScentMarks,
    brain: BrainV0,
    activities: BTreeMap<String, Activity>,
    #[serde(default)]
    animation_clips: BTreeMap<String, String>,
}

/// The brain of schema 0: reactions done one after the other, and the choice. Its
/// file name is still `Brain`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename = "Brain")]
struct BrainV0 {
    #[serde(default)]
    reaction: Vec<Reaction>,
    choose: ChooseSpec,
}

/// Schema 0 → 1: adds `schema_version` and turns the reaction list into a graph that
/// walks it in order, every link at 100 % (the prototype's own reading of the list).
fn migrate_0_1(v0: SpeciesV0) -> Species {
    let ids = node_ids(&v0.brain.reaction);
    let mut reactions = BTreeMap::new();
    for (i, (id, reaction)) in ids.iter().zip(v0.brain.reaction).enumerate() {
        let next = ids
            .get(i + 1)
            .map(|n| vec![(n.clone(), 100)])
            .unwrap_or_default();
        reactions.insert(
            id.clone(),
            ReactionNode {
                do_: reaction,
                next,
            },
        );
    }
    let first = ids
        .first()
        .map(|id| vec![(id.clone(), 100)])
        .unwrap_or_default();
    Species {
        schema_version: CURRENT_SCHEMA,
        species: v0.species,
        color: v0.color,
        locomotion: v0.locomotion,
        group: v0.group,
        shelter: v0.shelter,
        routine: v0.routine,
        senses: v0.senses,
        needs: v0.needs,
        health: v0.health,
        personality: v0.personality,
        quirks: v0.quirks,
        scent_marks: v0.scent_marks,
        stages: Vec::new(),
        learning: LearningSpec::default(),
        social: None,
        sensors: Vec::new(),
        brain: Brain {
            threat: ThreatBranch { first, reactions },
            choose: v0.brain.choose,
        },
        activities: v0.activities,
        animation_clips: v0.animation_clips,
    }
}

// ==== Helpers ================================================================

/// An id for each reaction of a list, named after what it does in snake case; a
/// name used twice gets `_2`, `_3`… after it.
fn node_ids(reactions: &[Reaction]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for reaction in reactions {
        let base = match reaction {
            Reaction::Freeze { .. } => "freeze".to_string(),
            Reaction::Alarm(AlarmKind::Thump) => "thump".to_string(),
            Reaction::Alarm(AlarmKind::TailFlag) => "tail_flag".to_string(),
            Reaction::Alarm(AlarmKind::Chirp) => "chirp".to_string(),
            Reaction::Alarm(AlarmKind::Shout) => "shout".to_string(),
            Reaction::Flee { .. } => "flee".to_string(),
            Reaction::Hide => "hide".to_string(),
            Reaction::SniffAir => "sniff_air".to_string(),
            Reaction::Charge => "charge".to_string(),
            Reaction::TakeOff => "take_off".to_string(),
            Reaction::Custom(name) => name.clone(),
        };
        let mut id = base.clone();
        let mut n = 2;
        while ids.contains(&id) {
            id = format!("{base}_{n}");
            n += 1;
        }
        ids.push(id);
    }
    ids
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{export_species, parse_species};

    // ---- migrate ------------------------------------------------------------

    /// UT-030 A prototype file with no `schema_version` and a reaction list is read as
    /// schema 1, the list walked in order.
    #[test]
    fn a_prototype_file_migrates_to_schema_1() {
        let Ok(current) = export_species(&Species::diurnal(10.0)) else {
            panic!("the species exports");
        };
        let v0 = current.replacen("schema_version: 1,", "", 1).replacen(
            "threat: ThreatBranch(\n            first: [],\n            reactions: {},\n        ),",
            "reaction: [Freeze(secs: 2.0), Flee(to: Burrow), Flee(to: Away)],",
            1,
        );
        assert!(v0.contains("reaction: ["), "the v0 text was built:\n{v0}");
        let species = parse_species(&v0);
        let Ok(species) = species else {
            panic!("the prototype file reads: {species:?}");
        };
        assert_eq!(species.schema_version, CURRENT_SCHEMA);
        let threat = &species.brain.threat;
        assert_eq!(threat.first, vec![("freeze".to_string(), 100)]);
        let next = |id: &str| threat.reactions.get(id).map(|n| n.next.clone());
        assert_eq!(next("freeze"), Some(vec![("flee".to_string(), 100)]));
        assert_eq!(next("flee"), Some(vec![("flee_2".to_string(), 100)]));
        assert_eq!(next("flee_2"), Some(Vec::new()));
    }
}
