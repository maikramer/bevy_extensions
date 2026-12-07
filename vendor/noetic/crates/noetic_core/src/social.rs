//! How an animal lives with others of its kind (MOD-016): the members of a herd keep
//! near their leader, and an alarm frightens the animals that catch it. The leader is
//! worked out from the view by every member, never stored, so none writes another
//! (API-COR-012).
use glam::Vec2;

use crate::agent::needs::NEED_MAX;
use crate::agent::{Agent, AgentState};
use crate::model::{AlarmKind, GroupKind, Species, StepKind, Trait};
use crate::steps::current_step;
use crate::world::{Neighbour, WorldView};

// ==== Config =================================================================

/// How far an animal counts the others of its species as its herd, in metres.
const HERD_RADIUS_M: f32 = 40.0;
/// How far from its leader a member keeps: its slot is on a ring this wide.
const SLOT_M: f32 = 4.0;
/// How far a member may stray from its slot before it heads back, in metres.
const STRAY_M: f32 = 8.0;
/// The golden angle, π(3 − √5): the slots of one id after another never line up,
/// however many members the herd has.
const SLOT_TURN_RAD: f32 = 2.399_963;

// ---- alarms (ALG-08) --------------------------------------------------------

/// How far each alarm carries, in metres.
const THUMP_RADIUS_M: f32 = 15.0;
const TAIL_FLAG_RADIUS_M: f32 = 40.0;
const CHIRP_RADIUS_M: f32 = 35.0;
/// How far a human's shout carries, in metres; only its faction heeds it (FR-905).
const SHOUT_RADIUS_M: f32 = 40.0;
/// How much of a thump another species takes in; a raised tail it ignores.
const THUMP_OTHER_SPECIES: f32 = 0.5;
/// The fear an alarm gives right beside its source, before the fear trait.
const ALARM_FEAR: f32 = 60.0;
/// What the fear trait adds to the share of an alarm taken in: half for a bold animal,
/// up to one and a half for a fearful one.
const ALARM_FEAR_BASE: f32 = 0.5;

// ==== Herd ===================================================================

/// Where the leader of `agent` stands, when its species is a herd or a flock, which
/// follow one, and the leader is another animal (API-COR-012): the herd flees the way
/// it does.
pub(crate) fn herd_leader(agent: &Agent, species: &Species, view: &dyn WorldView) -> Option<Vec2> {
    match species.group {
        GroupKind::Group { leader: true } | GroupKind::Flock => {
            leader_of(agent, view).map(|leader| leader.pos)
        }
        GroupKind::Group { leader: false } | GroupKind::Solitary => None,
    }
}

// ==== Systems ================================================================

/// API-COR-012 Keeps a member of a herd with a leader, or of a flock, near the leader
/// (FR-505): once the member strays farther than `STRAY_M` from its slot by the
/// leader, its goal becomes that slot. The leader is the animal of its species with
/// the lowest id within `HERD_RADIUS_M`, so when one leaves the next takes over. A
/// leader, a fleeing animal, a member on its way somewhere (a `GoTo` or `Wander`
/// step) and a species that does not follow a leader go their own way.
pub fn follow_group(agent: &mut Agent, species: &Species, view: &dyn WorldView) {
    let on_its_way = current_step(agent, species)
        .is_some_and(|step| matches!(step.do_, StepKind::GoTo(_) | StepKind::Wander));
    if on_its_way || matches!(agent.state, AgentState::Reacting { .. }) {
        return;
    }
    let Some(leader) = herd_leader(agent, species, view) else {
        return;
    };
    let slot = leader + slot_offset(agent.id);
    if agent.pos.distance(slot) > STRAY_M {
        agent.goal = Some(slot);
    }
}

/// API-COR-008 Frightens one animal that catches an alarm of `kind` raised `dist`
/// metres away (ALG-08): the closer and the more fearful, the more fear, up to the
/// most there is; a raised tail only reaches its own species and a thump reaches
/// others by half. The animal takes the danger the alarm warns of, at `threat`, as its
/// own, so a whole herd runs from the same place until each sees the danger itself.
pub fn propagate_alarm(
    receiver: &mut Agent,
    kind: AlarmKind,
    threat: Vec2,
    dist: f32,
    same_species: bool,
) {
    let (radius, reach) = alarm_reach(kind, same_species);
    let trait_fear = f32::from(receiver.traits[Trait::Fear]) / 100.0;
    let share = (1.0 - dist / radius).max(0.0) * reach * (ALARM_FEAR_BASE + trait_fear);
    if share > 0.0 {
        receiver.fear = (receiver.fear + ALARM_FEAR * share).min(NEED_MAX);
        receiver.threat = Some(threat);
    }
}

// ==== Helpers ================================================================

/// The leader `agent` follows: the animal of its species with the lowest id within
/// `HERD_RADIUS_M`, itself included; `None` when that is the animal itself.
fn leader_of<'a>(agent: &Agent, view: &'a dyn WorldView) -> Option<&'a Neighbour> {
    view.neighbours(agent.pos, HERD_RADIUS_M)
        .into_iter()
        .filter(|n| n.species == agent.species)
        .min_by_key(|n| n.id)
        .filter(|n| n.id != agent.id)
}

/// Where the member with `id` keeps from its leader: `SLOT_M` away, each id turned
/// `SLOT_TURN_RAD` past the one before.
fn slot_offset(id: u32) -> Vec2 {
    // exact up to 2^24 ids, and past that only the angle rounds, never the distance
    Vec2::from_angle(id as f32 * SLOT_TURN_RAD) * SLOT_M
}

/// How far an alarm of `kind` carries, in metres, and how much of it an animal takes
/// in, 0 when it ignores it.
fn alarm_reach(kind: AlarmKind, same_species: bool) -> (f32, f32) {
    match (kind, same_species) {
        (AlarmKind::Thump, true) => (THUMP_RADIUS_M, 1.0),
        (AlarmKind::Thump, false) => (THUMP_RADIUS_M, THUMP_OTHER_SPECIES),
        (AlarmKind::TailFlag, true) => (TAIL_FLAG_RADIUS_M, 1.0),
        (AlarmKind::TailFlag, false) => (TAIL_FLAG_RADIUS_M, 0.0),
        (AlarmKind::Chirp, _) => (CHIRP_RADIUS_M, 1.0),
        (AlarmKind::Shout, true) => (SHOUT_RADIUS_M, 1.0),
        (AlarmKind::Shout, false) => (SHOUT_RADIUS_M, 0.0),
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{Clock, Env};

    const TOLERANCE: f32 = 1e-4;

    /// A herd species: a group that follows its leader.
    fn herd_species() -> Species {
        let mut species = Species::diurnal(0.0);
        species.group = GroupKind::Group { leader: true };
        species
    }

    /// A world at noon whose animals stand as `neighbours`.
    fn world_of(neighbours: Vec<Neighbour>) -> Env {
        Env {
            neighbours,
            ..Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            })
        }
    }

    /// Animal `id` of the `test` species at `pos`, calm and choosing.
    fn member(id: u32, pos: Vec2) -> Agent {
        let mut agent = Agent::calm();
        agent.id = id;
        agent.pos = pos;
        agent
    }

    // ---- follow_group -------------------------------------------------------

    /// UT-153 A member that strays past `STRAY_M` from its slot heads for it, and one
    /// within it keeps its own goal.
    #[test]
    fn a_straying_member_heads_back_to_its_slot() {
        let leader = member(0, Vec2::ZERO);
        let far = member(1, Vec2::X * (HERD_RADIUS_M / 2.0));
        let world = world_of(vec![Neighbour::of(&leader), Neighbour::of(&far)]);
        let mut agent = far.clone();
        follow_group(&mut agent, &herd_species(), &world);
        let slot = leader.pos + slot_offset(1);
        assert!(
            agent
                .goal
                .is_some_and(|goal| (goal - slot).length() <= TOLERANCE)
        );
        let mut near = member(1, slot + Vec2::Y * (STRAY_M / 2.0));
        follow_group(&mut near, &herd_species(), &world);
        assert_eq!(near.goal, None);
    }

    /// UT-154 The lowest id of the species within `HERD_RADIUS_M` leads, another
    /// species and an animal beyond the radius do not, and the lowest id goes its own
    /// way.
    #[test]
    fn the_lowest_id_of_the_herd_leads() {
        let far_away = Vec2::X * (HERD_RADIUS_M * 2.0);
        let mut stranger = member(0, Vec2::Y);
        stranger.species = "other".to_string();
        let world = world_of(vec![
            Neighbour::of(&stranger),
            Neighbour::of(&member(1, far_away)),
            Neighbour::of(&member(2, Vec2::X)),
            Neighbour::of(&member(3, Vec2::ZERO)),
        ]);
        let mut follower = member(4, Vec2::Y * (HERD_RADIUS_M / 2.0));
        follow_group(&mut follower, &herd_species(), &world);
        let slot = Vec2::X + slot_offset(4);
        assert!(
            follower
                .goal
                .is_some_and(|goal| (goal - slot).length() <= TOLERANCE)
        );
        let mut lead = member(2, Vec2::X * (HERD_RADIUS_M / 2.0));
        follow_group(&mut lead, &herd_species(), &world);
        assert_eq!(lead.goal, None);
    }

    /// UT-155 A solitary species, a herd with no leader and a fleeing member never
    /// follow.
    #[test]
    fn only_a_calm_herd_with_a_leader_follows() {
        let world = world_of(vec![Neighbour::of(&member(0, Vec2::ZERO))]);
        let stray = Vec2::X * (HERD_RADIUS_M / 2.0);
        let mut no_leader = herd_species();
        no_leader.group = GroupKind::Group { leader: false };
        for species in [Species::diurnal(0.0), no_leader] {
            let mut agent = member(1, stray);
            follow_group(&mut agent, &species, &world);
            assert_eq!(agent.goal, None, "{:?}", species.group);
        }
        let mut fleeing = member(1, stray);
        fleeing.state = AgentState::Reacting {
            node: "flee".to_string(),
            t_left: 1.0,
        };
        follow_group(&mut fleeing, &herd_species(), &world);
        assert_eq!(fleeing.goal, None);
    }

    /// UT-163 A flock follows its leader as a herd does: a straying bird heads for its
    /// slot by the lowest id.
    #[test]
    fn a_flock_follows_its_leader_as_a_herd_does() {
        let world = world_of(vec![Neighbour::of(&member(0, Vec2::ZERO))]);
        let mut flock = herd_species();
        flock.group = GroupKind::Flock;
        let mut bird = member(1, Vec2::X * (HERD_RADIUS_M / 2.0));
        follow_group(&mut bird, &flock, &world);
        let slot = slot_offset(1);
        assert!(
            bird.goal
                .is_some_and(|goal| (goal - slot).length() <= TOLERANCE)
        );
    }

    /// UT-187 A member on its way somewhere keeps its own goal however far it strays,
    /// and takes up its slot again once at an act step.
    #[test]
    fn a_member_on_its_way_keeps_its_own_goal() {
        let world = world_of(vec![Neighbour::of(&member(0, Vec2::ZERO))]);
        let mut species = herd_species();
        let step = |do_| crate::model::Step {
            do_,
            secs: (5.0, 5.0),
            anim: None,
            ability: None,
        };
        let drink = crate::model::Activity {
            need: crate::model::Need::Thirst,
            curve: crate::model::Curve::Linear,
            weight: 1.0,
            steps: vec![
                step(StepKind::GoTo(crate::model::GoToTarget::Water)),
                step(StepKind::Drink),
            ],
        };
        species
            .activities
            .insert("drink".to_string(), drink.clone());
        let water = Vec2::X * HERD_RADIUS_M;
        let mut agent = member(1, Vec2::X * (HERD_RADIUS_M / 2.0));
        crate::steps::enter_step(&mut agent, "drink", &drink, 0);
        agent.goal = Some(water);
        follow_group(&mut agent, &species, &world);
        assert_eq!(agent.goal, Some(water));
        crate::steps::enter_step(&mut agent, "drink", &drink, 1);
        follow_group(&mut agent, &species, &world);
        assert!(
            agent
                .goal
                .is_some_and(|goal| (goal - slot_offset(1)).length() <= TOLERANCE)
        );
    }

    // ---- propagate_alarm ----------------------------------------------------

    /// UT-159 A raised tail frightens its own species by how close it was raised and
    /// more a fearful animal, and passes on the danger it warns of; another
    /// species and an animal beyond its radius feel nothing; a thump reaches another
    /// species by half.
    #[test]
    fn an_alarm_frightens_by_distance_kind_and_species() {
        let danger = Vec2::Y;
        let half_way = TAIL_FLAG_RADIUS_M / 2.0;
        let mut bold = Agent::calm();
        propagate_alarm(&mut bold, AlarmKind::TailFlag, danger, half_way, true);
        assert!((bold.fear - ALARM_FEAR * 0.5 * ALARM_FEAR_BASE).abs() <= TOLERANCE);
        assert_eq!(bold.threat, Some(danger));
        let mut fearful = Agent::calm();
        fearful.traits[Trait::Fear] = 100;
        propagate_alarm(&mut fearful, AlarmKind::TailFlag, danger, half_way, true);
        let expected = ALARM_FEAR * 0.5 * (ALARM_FEAR_BASE + 1.0);
        assert!((fearful.fear - expected).abs() <= TOLERANCE);
        for (kind, dist, same) in [
            (AlarmKind::TailFlag, half_way, false),
            (AlarmKind::TailFlag, TAIL_FLAG_RADIUS_M * 2.0, true),
        ] {
            let mut deaf = Agent::calm();
            propagate_alarm(&mut deaf, kind, danger, dist, same);
            assert_eq!(
                (deaf.fear, deaf.threat),
                (0.0, None),
                "{kind:?} at {dist} m"
            );
        }
        let mut other = Agent::calm();
        propagate_alarm(&mut other, AlarmKind::Thump, danger, 0.0, false);
        let expected = ALARM_FEAR * THUMP_OTHER_SPECIES * ALARM_FEAR_BASE;
        assert!((other.fear - expected).abs() <= TOLERANCE);
    }

    // ---- slot_offset --------------------------------------------------------

    /// UT-156 Every slot is `SLOT_M` from the leader, and no two of the first members
    /// share one.
    #[test]
    fn every_member_has_a_slot_of_its_own() {
        let slots: Vec<Vec2> = (0..12).map(slot_offset).collect();
        for (i, slot) in slots.iter().enumerate() {
            assert!((slot.length() - SLOT_M).abs() <= TOLERANCE);
            for other in slots.iter().skip(i + 1) {
                assert!(slot.distance(*other) > SLOT_M / 4.0);
            }
        }
    }
}
