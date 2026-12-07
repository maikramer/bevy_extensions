//! Scent marks (MOD-018, FR-506): an animal whose urge to mark has grown leaves its
//! species' marks where it stands, one for each thing they tell the others, and every
//! mark fades over the game hours it lasts.
use crate::agent::Agent;
use crate::agent::needs::NEED_MIN;
use crate::model::{Need, Species};
use crate::sim::{EffectKind, Outbox};
use crate::world::ScentMark;

// ==== Systems ================================================================

/// API-COR-015 Leaves the animal's scent marks where it stands, at the end of a `Mark`
/// step: one kind drawn from its species' kinds, one mark for each meaning, and the
/// urge to mark spent. A species that does not mark leaves nothing.
pub fn leave_mark(agent: &mut Agent, species: &Species, out: &mut Outbox) {
    let marks = &species.scent_marks;
    if !marks.enabled || marks.kinds.is_empty() {
        return;
    }
    let count = u32::try_from(marks.kinds.len()).unwrap_or(u32::MAX);
    let drawn = usize::try_from(agent.rng.below(count)).unwrap_or(0);
    let Some(&kind) = marks.kinds.get(drawn) else {
        return;
    };
    for &meaning in &marks.meaning {
        let mark = EffectKind::Mark {
            species: agent.species.clone(),
            faction: agent.social.faction,
            kind,
            meaning,
            pos: agent.pos,
            lasts_h: marks.lasts_h,
        };
        out.push(agent.id, mark);
    }
    agent.needs[Need::Mark] = NEED_MIN;
}

/// API-COR-015 Ages every mark by `delta_hours` game hours and drops the ones that
/// have lasted their time.
pub fn decay_marks(marks: &mut Vec<ScentMark>, delta_hours: f32) {
    for mark in marks.iter_mut() {
        mark.age_h += delta_hours;
    }
    marks.retain(|mark| mark.age_h < mark.lasts_h);
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::model::{MarkKind, Meaning, ScentMarks};

    /// A species that marks with `kinds`, each mark telling `meaning`.
    fn marker(kinds: Vec<MarkKind>, meaning: Vec<Meaning>) -> Species {
        let mut species = Species::diurnal(0.0);
        species.scent_marks = ScentMarks {
            enabled: true,
            kinds,
            meaning,
            every_min: 40.0,
            lasts_h: 48.0,
        };
        species
    }

    // ---- leave_mark ---------------------------------------------------------

    /// UT-175 A mark is left where the animal stands, one for each meaning of its
    /// species, of a kind the species uses, and the urge to mark is spent; a species
    /// with marks off leaves nothing.
    #[test]
    fn a_mark_is_left_for_each_meaning_and_the_urge_is_spent() {
        let species = marker(
            vec![MarkKind::Urine, MarkKind::Chin],
            vec![Meaning::Safe, Meaning::Territory],
        );
        let mut agent = Agent::calm();
        agent.pos = Vec2::new(3.0, 4.0);
        agent.needs[Need::Mark] = 100.0;
        let mut out = Outbox::default();
        leave_mark(&mut agent, &species, &mut out);
        let left: Vec<_> = out
            .effects
            .iter()
            .filter_map(|e| match &e.kind {
                EffectKind::Mark {
                    kind, meaning, pos, ..
                } => Some((*kind, *meaning, *pos)),
                _ => None,
            })
            .collect();
        assert_eq!(left.len(), 2);
        let kind = left.first().map(|m| m.0);
        assert!(kind.is_some_and(|k| species.scent_marks.kinds.contains(&k)));
        assert!(left.iter().all(|m| Some(m.0) == kind && m.2 == agent.pos));
        let meanings: Vec<_> = left.iter().map(|m| m.1).collect();
        assert_eq!(meanings, [Meaning::Safe, Meaning::Territory]);
        assert_eq!(agent.needs[Need::Mark], NEED_MIN);
        let mut off = species.clone();
        off.scent_marks.enabled = false;
        let mut none = Outbox::default();
        leave_mark(&mut agent, &off, &mut none);
        assert!(none.effects.is_empty());
    }

    // ---- decay_marks --------------------------------------------------------

    /// UT-176 A mark ages by the game hours that pass and is gone once it has lasted
    /// its time.
    #[test]
    fn a_mark_fades_after_its_lifetime() {
        let mark = ScentMark {
            faction: None,
            species: "test".to_string(),
            kind: MarkKind::Urine,
            meaning: Meaning::Safe,
            pos: Vec2::ZERO,
            age_h: 0.0,
            lasts_h: 48.0,
        };
        let mut marks = vec![mark];
        decay_marks(&mut marks, 24.0);
        assert_eq!(marks.first().map(|m| m.age_h), Some(24.0));
        decay_marks(&mut marks, 24.0);
        assert!(marks.is_empty());
    }
}
