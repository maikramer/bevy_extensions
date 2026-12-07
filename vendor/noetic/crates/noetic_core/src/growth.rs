//! MOD-066 Life stages (FR-801): an animal ages in game time through the stages its
//! species lists, and the stage it is in scales its speed, its senses and how fast its
//! needs rise, and may narrow the activities it chooses from.
use crate::agent::Agent;
use crate::model::{LifeStage, Species};

// ==== Systems ================================================================

/// API-COR-024 The stage of `species` an animal of `age_h` game hours is in: the first
/// whose end it has not reached; `None` when the species lists no stages.
pub fn stage_at(species: &Species, age_h: f32) -> Option<&LifeStage> {
    species
        .stages
        .iter()
        .find(|stage| stage.until_h.is_none_or(|until_h| age_h < until_h))
        .or(species.stages.last())
}

/// API-COR-024 The age an animal spawned without parents starts at: the end of the
/// species' first stage, so it is born an adult (Q14), or 0 with fewer than two stages.
pub fn adult_age_h(species: &Species) -> f32 {
    match species.stages.as_slice() {
        [first, _, ..] => first.until_h.unwrap_or(0.0),
        _ => 0.0,
    }
}

/// The stage `agent` is in now.
pub(crate) fn stage_of<'a>(agent: &Agent, species: &'a Species) -> Option<&'a LifeStage> {
    stage_at(species, agent.age_h)
}

/// What the stage of `agent` multiplies its speeds by; 1 without stages.
pub(crate) fn speed_factor(agent: &Agent, species: &Species) -> f32 {
    stage_of(agent, species).map_or(1.0, |stage| stage.speed)
}

/// What the stage of `agent` multiplies its sense ranges by; 1 without stages.
pub(crate) fn senses_factor(agent: &Agent, species: &Species) -> f32 {
    stage_of(agent, species).map_or(1.0, |stage| stage.senses)
}

/// What the stage of `agent` multiplies its need rates by; 1 without stages.
pub(crate) fn needs_factor(agent: &Agent, species: &Species) -> f32 {
    stage_of(agent, species).map_or(1.0, |stage| stage.needs)
}

/// Whether the stage of `agent` lets it choose `activity`: a stage with no list of
/// activities lets it choose any.
pub(crate) fn may_choose(agent: &Agent, species: &Species, activity: &str) -> bool {
    stage_of(agent, species).is_none_or(|stage| {
        stage.activities.is_empty() || stage.activities.iter().any(|name| name == activity)
    })
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// A species that is young for 100 h, adult until 1000 h, then old; the young
    /// only graze.
    fn three_stages() -> Species {
        let stage = |name: &str, until_h, speed| LifeStage {
            name: name.to_string(),
            until_h,
            speed,
            activities: if name == "young" {
                vec!["graze".to_string()]
            } else {
                Vec::new()
            },
            ..LifeStage::default()
        };
        Species {
            stages: vec![
                stage("young", Some(100.0), 0.5),
                stage("adult", Some(1000.0), 1.0),
                stage("old", None, 0.7),
            ],
            ..Species::default()
        }
    }

    // ---- stage_at -----------------------------------------------------------

    /// UT-210 An animal is in the first stage whose end it has not reached, the last
    /// stage never ends, a species with no stages has none, and an animal without
    /// parents starts at the end of the first stage.
    #[test]
    fn an_animal_is_in_the_stage_its_age_reaches() {
        let species = three_stages();
        let name = |age_h| stage_at(&species, age_h).map(|stage| stage.name.as_str());
        assert_eq!(name(0.0), Some("young"));
        assert_eq!(name(100.0), Some("adult"));
        assert_eq!(name(5000.0), Some("old"));
        assert_eq!(stage_at(&Species::default(), 10.0), None);
        assert_eq!(adult_age_h(&species), 100.0);
        assert_eq!(adult_age_h(&Species::default()), 0.0);
    }

    // ---- factors ------------------------------------------------------------

    /// UT-211 The stage scales the speed and narrows the activities, and an animal of
    /// a species with no stages is left as it is.
    #[test]
    fn the_stage_scales_and_narrows() {
        let species = three_stages();
        let mut young = Agent::calm();
        young.age_h = 10.0;
        assert_eq!(speed_factor(&young, &species), 0.5);
        assert!(may_choose(&young, &species, "graze"));
        assert!(!may_choose(&young, &species, "fight"));
        young.age_h = 200.0;
        assert!(may_choose(&young, &species, "fight"));
        assert_eq!(speed_factor(&young, &Species::default()), 1.0);
    }
}
