//! What an animal feels like doing: the scores of the Utility choice and the daily
//! rhythm that weighs them (ALG-10).
use crate::agent::Agent;
use crate::agent::needs::NEED_MAX;
use crate::ext::ExtRegistry;
use crate::growth::may_choose;
use crate::learning::Learned;
use crate::learning::abilities::is_locked;
use crate::model::{Activity, Curve, GoToTarget, Need, Routine, Species, StepKind, Trait};
use crate::relations::friend_near;
use crate::world::WorldView;

// ==== Config =================================================================

/// Need, 0–1, at which a Step curve jumps from no urge to full urge (ALG-10).
const STEP_CURVE_THRESHOLD: f32 = 0.6;
/// The urge to fight below which it pulls nothing (ALG-11).
const FIGHT_URGE_MIN: f32 = 70.0;
/// How much more resting weighs outside the active hours (API-COR-018).
const OFF_HOURS_REST_FACTOR: f32 = 1.6;
/// How much every other activity weighs outside them.
const OFF_HOURS_OTHER_FACTOR: f32 = 0.35;
/// Pull added to fatigue outside the active hours, so an animal sleeps by day or by
/// night as its routine says (ALG-10).
const OFF_HOURS_FATIGUE_DRIVE: f32 = 55.0;
/// Pull added to fatigue while the animal limps.
const LIMPING_FATIGUE_DRIVE: f32 = 35.0;
/// Pull of fear with no fear at all; the fear felt now adds to it.
const FEAR_DRIVE_BASE: f32 = 25.0;
/// Pull added per point of fear felt now.
const FEAR_DRIVE_PER_FEAR: f32 = 0.8;
/// Pull of calm per point of calm, calm being what fear leaves of 100.
const CALM_DRIVE_PER_CALM: f32 = 0.55;
/// Pull of curiosity in an animal born with none.
const CURIOSITY_DRIVE_BASE: f32 = 20.0;
/// Pull added per point of the curiosity trait.
const CURIOSITY_DRIVE_PER_CURIOSITY: f32 = 0.6;
/// Pull of boredom in an animal born with no energy.
const BOREDOM_DRIVE_BASE: f32 = 30.0;
/// Pull added per point of the energy trait.
const BOREDOM_DRIVE_PER_ENERGY: f32 = 0.2;
/// The trait value that leaves an activity's score as it is (ALG-10).
const TRAIT_NEUTRAL: f32 = 50.0;
/// How far a trait at 0 or 100 sways the score of the activity it governs: ±30%.
const TRAIT_SWAY: f32 = 0.3;
/// What a quirk that names an activity adds to its score: +20% (ALG-10).
const QUIRK_BONUS: f32 = 0.2;
/// How far a human looks for a friend before choosing to go to one, in metres: as
/// far as a go-to step looks for a place.
const FRIEND_SEARCH_M: f32 = 60.0;

// ==== Systems ================================================================

/// API-COR-019 The hours a routine is active, as (start, end) pairs; a window whose
/// start is after its end runs past midnight (Nocturnal 20–6).
pub fn active_windows(routine: Routine) -> &'static [(f32, f32)] {
    // the table of API-COR-018 itself, kept whole instead of split into constants
    match routine {
        Routine::Diurnal => &[(6.0, 19.0)],
        Routine::Crepuscular => &[(5.0, 9.0), (17.0, 21.0)],
        Routine::Nocturnal => &[(20.0, 6.0)],
        Routine::MorningAfternoon => &[(6.0, 10.0), (15.0, 19.0)],
    }
}

/// Whether `hour` falls inside one of the routine's active windows, a window that runs
/// past midnight included.
pub(crate) fn is_active_hour(routine: Routine, hour: f32) -> bool {
    for &(start, end) in active_windows(routine) {
        if start <= end {
            if hour >= start && hour < end {
                return true;
            }
        } else {
            if hour >= start || hour < end {
                return true;
            }
        }
    }
    false
}

/// API-COR-010 The urge a need gives through a curve: `Linear` x, `Accelerating` x²,
/// `FastStart` √x, `Step` 0 below the threshold and 1 from it (ALG-10), and a `Custom`
/// curve as the game's `UtilityCurve` in `ext` says, linear when none is registered.
/// It runs 0–1 for a need of 0–1; fatigue can pull past 1 and its urge follows, and a
/// need below 0 counts as 0.
pub fn curve_eval(curve: &Curve, x: f32, ext: &ExtRegistry) -> f32 {
    // the square root of a negative need is NaN, and a NaN score would win every choice
    let x = x.max(0.0);
    match curve {
        Curve::Linear => x,
        Curve::Custom(name) => ext.curve(name).map_or(x, |custom| custom.eval(x)),
        Curve::Accelerating => x * x,
        Curve::FastStart => x.sqrt(),
        Curve::Step => {
            if x < STEP_CURVE_THRESHOLD {
                0.0
            } else {
                1.0
            }
        }
    }
}

/// API-COR-018 What the daily rhythm multiplies an activity's score by: 1.0 inside
/// the active hours; outside them, resting weighs more and everything else less.
pub fn routine_factor(routine: Routine, hour: f32, is_rest: bool) -> f32 {
    if is_active_hour(routine, hour) {
        1.0
    } else if is_rest {
        OFF_HOURS_REST_FACTOR
    } else {
        OFF_HOURS_OTHER_FACTOR
    }
}

/// How hard a need pulls the animal now, before its curve (fatigue can pull past 100):
/// most needs pull by their value; fatigue more outside the active hours or when
/// limping, safety by what is missing, fear and calm by the fear felt now, curiosity
/// and boredom by the animal's traits (ALG-10), and the urge to fight only from
/// `FIGHT_URGE_MIN` and never while the animal waits to try again (ALG-11).
pub(crate) fn drive(agent: &Agent, species: &Species, need: Need, hour: f32) -> f32 {
    match need {
        Need::Hunger
        | Need::Thirst
        | Need::Heat
        | Need::Sing
        | Need::Company
        | Need::Mark
        | Need::Resources
        | Need::Distress => agent.needs[need],
        Need::Safety => NEED_MAX - agent.needs[Need::Safety],
        Need::Fight if agent.fight_cooldown_s > 0.0 => 0.0,
        Need::Fight if agent.needs[Need::Fight] < FIGHT_URGE_MIN => 0.0,
        Need::Fight => agent.needs[Need::Fight],
        Need::Fatigue => {
            let off_hours = if is_active_hour(species.routine, hour) {
                0.0
            } else {
                OFF_HOURS_FATIGUE_DRIVE
            };
            let limping = if agent.limping {
                LIMPING_FATIGUE_DRIVE
            } else {
                0.0
            };
            agent.needs[Need::Fatigue] + off_hours + limping
        }
        Need::Fear => FEAR_DRIVE_BASE + agent.fear * FEAR_DRIVE_PER_FEAR,
        Need::Calm => (NEED_MAX - agent.fear) * CALM_DRIVE_PER_CALM,
        Need::Curiosity => {
            CURIOSITY_DRIVE_BASE
                + f32::from(agent.traits[Trait::Curiosity]) * CURIOSITY_DRIVE_PER_CURIOSITY
        }
        Need::Boredom => {
            BOREDOM_DRIVE_BASE + f32::from(agent.traits[Trait::Energy]) * BOREDOM_DRIVE_PER_ENERGY
        }
    }
}

/// What the animal's personality multiplies an activity's score by (ALG-10): appetite
/// sways eating, energy resting (the more energy, the less rest) and social keeping
/// company, each from 0.7 at 0 to 1.3 at 100 and 1.0 at 50. Curiosity is left out
/// here because it already drives the need to explore in `drive`.
pub(crate) fn trait_factor(need: Need, agent: &Agent) -> f32 {
    let (governing, sign) = match need {
        Need::Hunger => (Trait::Appetite, 1.0),
        Need::Fatigue => (Trait::Energy, -1.0),
        Need::Company => (Trait::Social, 1.0),
        _ => return 1.0,
    };
    let lean = (f32::from(agent.traits[governing]) - TRAIT_NEUTRAL) / TRAIT_NEUTRAL;
    1.0 + sign * TRAIT_SWAY * lean
}

/// What the animal's quirks add to an activity's score (ALG-10): `QUIRK_BONUS` when
/// a word of a quirk starts with the activity's name ("keeps watch more than others"
/// favors `watch`, "digs when bored" favors `dig`), 0 otherwise. A quirk is free text
/// written in the species file, so its words are the only link it has to an activity.
pub(crate) fn quirk_bonus(activity: &str, quirks: &[String]) -> f32 {
    let named = quirks.iter().any(|quirk| {
        quirk
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.to_lowercase().starts_with(activity))
    });
    if named { QUIRK_BONUS } else { 0.0 }
}

/// Whether `activity` starts by going to a friend: it is weighed only while the
/// human knows one nearby, so a human with no friend does not choose it again and
/// again (FR-902).
fn seeks_friend(activity: &Activity) -> bool {
    activity
        .steps
        .first()
        .is_some_and(|step| step.do_ == StepKind::GoTo(GoToTarget::Friend))
}

/// API-COR-009 Picks what the animal does next: scores every activity the species
/// offers, by how hard its need pulls, its curve, its weight, the daily rhythm, the
/// animal's traits and quirks and a little noise from the animal's own `Rng`, and
/// returns the highest with every score; an option whose condition in `ext` does not
/// hold now is left out. A tie goes to the name first in alphabetical order, and
/// `None` means there is nothing to choose (ALG-10).
pub fn choose_activity(
    agent: &mut Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
) -> Option<(String, Vec<(String, f32)>)> {
    let hour = view.hour();
    let mut scores = Vec::new();
    for name in &species.brain.choose.options {
        let Some(activity) = species.activities.get(name) else {
            continue;
        };
        if !may_choose(agent, species, name)
            || is_locked(species, agent, name)
            || (seeks_friend(activity) && friend_near(agent, view, FRIEND_SEARCH_M).is_none())
        {
            continue;
        }
        let held = species
            .brain
            .choose
            .when
            .get(name)
            .and_then(|c| ext.condition(c));
        if held.is_some_and(|condition| !condition.check(agent, view)) {
            continue;
        }
        let x = drive(agent, species, activity.need, hour) / NEED_MAX;
        let mut score = curve_eval(&activity.curve, x, ext)
            * activity.weight
            * routine_factor(species.routine, hour, activity.need == Need::Fatigue);
        score *= trait_factor(activity.need, agent);
        score *= agent.learning.factor(&Learned::Activity(name.clone()));
        score *= 1.0 + quirk_bonus(name, &agent.quirks);
        score *= 1.0 + species.brain.choose.noise * (2.0 * agent.rng.unit() - 1.0);
        scores.push((name.clone(), score));
    }
    // highest score wins; a tie goes to the lower name, so the pick is deterministic
    let mut best: Option<&(String, f32)> = None;
    for entry in &scores {
        let is_better = match best {
            None => true,
            Some(b) => entry.1 > b.1 || (entry.1 == b.1 && entry.0 < b.0),
        };
        if is_better {
            best = Some(entry);
        }
    }
    let chosen = best?.0.clone();
    Some((chosen, scores))
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{NoeticCondition, UtilityCurve};
    use crate::model::{Activity, ChooseSpec};
    use crate::world::Clock;

    const TOLERANCE: f32 = 1e-4;
    const NOON_H: f32 = 12.0;
    /// Outside the active hours of a diurnal species.
    const NIGHT_H: f32 = 2.0;

    /// A world at noon, with nothing in it.
    fn noon() -> Clock {
        Clock {
            hour: NOON_H,
            secs_per_game_hour: 60.0,
        }
    }

    /// A condition that always says the same.
    struct Always(bool);

    impl NoeticCondition for Always {
        fn check(&self, _: &Agent, _: &dyn WorldView) -> bool {
            self.0
        }
    }

    /// A curve that gives full urge whatever the need.
    struct Full;

    impl UtilityCurve for Full {
        fn eval(&self, _: f32) -> f32 {
            1.0
        }
    }

    /// Whether `actual` is `expected` within the tolerance.
    fn close(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= TOLERANCE
    }

    // ---- is_active_hour -----------------------------------------------------

    /// UT-046 A window that runs past midnight holds the hours on both sides of it.
    #[test]
    fn a_nocturnal_window_runs_past_midnight() {
        assert!(is_active_hour(Routine::Nocturnal, 23.0));
        assert!(is_active_hour(Routine::Nocturnal, 3.0));
        assert!(!is_active_hour(Routine::Nocturnal, 12.0));
    }

    // ---- curve_eval ---------------------------------------------------------

    /// UT-021 Every curve gives no urge at an empty need and full urge at a full one.
    #[test]
    fn every_curve_runs_from_zero_to_one() {
        for curve in [
            Curve::Linear,
            Curve::Accelerating,
            Curve::FastStart,
            Curve::Step,
        ] {
            // 0 and 1 are exact in every formula, so no tolerance is needed
            assert_eq!(
                curve_eval(&curve, 0.0, &ExtRegistry::default()),
                0.0,
                "{curve:?} at 0"
            );
            assert_eq!(
                curve_eval(&curve, 1.0, &ExtRegistry::default()),
                1.0,
                "{curve:?} at 1"
            );
        }
    }

    /// UT-073 A need below 0 gives no urge through any curve, never a NaN.
    #[test]
    fn a_need_below_zero_gives_no_urge() {
        for curve in [
            Curve::Linear,
            Curve::Accelerating,
            Curve::FastStart,
            Curve::Step,
        ] {
            // a need below 0 counts as exactly 0, so no tolerance is needed
            assert_eq!(
                curve_eval(&curve, -0.2, &ExtRegistry::default()),
                0.0,
                "{curve:?} below 0"
            );
        }
    }

    // ---- routine_factor -----------------------------------------------------

    /// UT-049 Outside the active hours resting weighs more and the rest less; inside
    /// them nothing changes.
    #[test]
    fn the_daily_rhythm_favors_rest_outside_the_active_hours() {
        // the factors are the constants themselves, so they compare exactly
        assert_eq!(routine_factor(Routine::Diurnal, NOON_H, true), 1.0);
        assert_eq!(routine_factor(Routine::Diurnal, NOON_H, false), 1.0);
        assert_eq!(
            routine_factor(Routine::Diurnal, NIGHT_H, true),
            OFF_HOURS_REST_FACTOR
        );
        assert_eq!(
            routine_factor(Routine::Diurnal, NIGHT_H, false),
            OFF_HOURS_OTHER_FACTOR
        );
    }

    // ---- drive --------------------------------------------------------------

    /// UT-050 Most needs pull by their value, and safety by what is missing of it.
    #[test]
    fn a_need_pulls_by_its_value_and_safety_by_its_lack() {
        const HUNGER: f32 = 70.0;
        const SAFETY: f32 = 30.0;
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = HUNGER;
        agent.needs[Need::Safety] = SAFETY;
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Hunger, NOON_H),
            HUNGER
        ));
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Safety, NOON_H),
            NEED_MAX - SAFETY
        ));
    }

    /// UT-051 Fatigue pulls harder outside the active hours, and harder still when the
    /// animal limps.
    #[test]
    fn fatigue_pulls_harder_off_hours_and_when_limping() {
        let mut agent = Agent::calm();
        let fatigue = 40.0;
        agent.needs[Need::Fatigue] = fatigue;
        let pull = |agent: &Agent, hour| drive(agent, &Species::diurnal(0.0), Need::Fatigue, hour);
        assert!(close(pull(&agent, NOON_H), fatigue));
        assert!(close(
            pull(&agent, NIGHT_H),
            fatigue + OFF_HOURS_FATIGUE_DRIVE
        ));
        agent.limping = true;
        let both = fatigue + OFF_HOURS_FATIGUE_DRIVE + LIMPING_FATIGUE_DRIVE;
        assert!(close(pull(&agent, NIGHT_H), both));
    }

    /// UT-052 Fear and calm follow the fear the animal feels now.
    #[test]
    fn fear_and_calm_follow_the_fear_felt_now() {
        let mut agent = Agent::calm();
        let felt = 50.0;
        agent.fear = felt;
        let fear = FEAR_DRIVE_BASE + felt * FEAR_DRIVE_PER_FEAR;
        let calm = (NEED_MAX - felt) * CALM_DRIVE_PER_CALM;
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Fear, NOON_H),
            fear
        ));
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Calm, NOON_H),
            calm
        ));
    }

    /// UT-053 Curiosity and boredom follow the traits the animal was born with.
    #[test]
    fn curiosity_and_boredom_follow_the_traits() {
        const TRAIT: u8 = 50;
        let mut agent = Agent::calm();
        agent.traits[Trait::Curiosity] = TRAIT;
        agent.traits[Trait::Energy] = TRAIT;
        let curiosity = CURIOSITY_DRIVE_BASE + f32::from(TRAIT) * CURIOSITY_DRIVE_PER_CURIOSITY;
        let boredom = BOREDOM_DRIVE_BASE + f32::from(TRAIT) * BOREDOM_DRIVE_PER_ENERGY;
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Curiosity, NOON_H),
            curiosity
        ));
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Boredom, NOON_H),
            boredom
        ));
    }

    /// UT-054 The urge to mark pulls by its value, which stays 0 in a species that
    /// does not mark.
    #[test]
    fn marking_pulls_by_its_urge() {
        let mut agent = Agent::calm();
        agent.needs[Need::Mark] = NEED_MAX;
        assert!(close(
            drive(&agent, &Species::diurnal(0.0), Need::Mark, NOON_H),
            NEED_MAX
        ));
    }

    /// UT-168 The urge to fight pulls by its value from `FIGHT_URGE_MIN`, nothing below
    /// it, and nothing while the animal waits to try again.
    #[test]
    fn the_urge_to_fight_pulls_from_its_threshold_and_not_on_cooldown() {
        let species = Species::diurnal(0.0);
        let mut agent = Agent::calm();
        agent.needs[Need::Fight] = FIGHT_URGE_MIN - 1.0;
        assert!(close(drive(&agent, &species, Need::Fight, NOON_H), 0.0));
        agent.needs[Need::Fight] = FIGHT_URGE_MIN + 1.0;
        let urge = FIGHT_URGE_MIN + 1.0;
        assert!(close(drive(&agent, &species, Need::Fight, NOON_H), urge));
        agent.fight_cooldown_s = 1.0;
        assert!(close(drive(&agent, &species, Need::Fight, NOON_H), 0.0));
    }

    // ---- trait_factor and quirk_bonus ---------------------------------------

    /// UT-199 Appetite sways eating, energy resting the other way and social keeping
    /// company, and a trait at the middle leaves the score as it is.
    #[test]
    fn traits_sway_the_activities_they_govern() {
        let mut agent = Agent::calm();
        agent.traits[Trait::Appetite] = 100;
        agent.traits[Trait::Energy] = 100;
        agent.traits[Trait::Social] = 50;
        assert!(close(trait_factor(Need::Hunger, &agent), 1.0 + TRAIT_SWAY));
        assert!(close(trait_factor(Need::Fatigue, &agent), 1.0 - TRAIT_SWAY));
        assert!(close(trait_factor(Need::Company, &agent), 1.0));
        assert!(close(trait_factor(Need::Thirst, &agent), 1.0));
    }

    /// UT-200 A quirk favors the activity one of its words names, and no other.
    #[test]
    fn a_quirk_favors_the_activity_it_names() {
        let quirks = vec!["Digs when bored".to_string()];
        assert!(close(quirk_bonus("dig", &quirks), QUIRK_BONUS));
        assert!(close(quirk_bonus("graze", &quirks), 0.0));
        assert!(close(quirk_bonus("dig", &[]), 0.0));
    }

    /// UT-201 A hungry animal born with a big appetite eats where a modest one, as
    /// hungry as it is thirsty, drinks.
    #[test]
    fn appetite_tips_an_even_choice_toward_food() {
        let eat_or_drink = [("eat", Need::Hunger), ("drink", Need::Thirst)];
        let species = offering(&["eat", "drink"], &eat_or_drink, 0.0);
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = 50.0;
        agent.needs[Need::Thirst] = 50.0;
        agent.traits[Trait::Appetite] = 100;
        let greedy = choose_activity(
            &mut agent.clone(),
            &species,
            &noon(),
            &ExtRegistry::default(),
        );
        agent.traits[Trait::Appetite] = 0;
        let modest = choose_activity(&mut agent, &species, &noon(), &ExtRegistry::default());
        assert_eq!(greedy.map(|(name, _)| name).as_deref(), Some("eat"));
        assert_eq!(modest.map(|(name, _)| name).as_deref(), Some("drink"));
    }

    // ---- extensions ---------------------------------------------------------

    /// UT-203 An option waits for its condition: left out while it does not hold,
    /// weighed while it does, and weighed when the game registered no such condition.
    #[test]
    fn an_option_waits_for_its_condition() {
        let eat_or_drink = [("eat", Need::Hunger), ("drink", Need::Thirst)];
        let mut species = offering(&["eat", "drink"], &eat_or_drink, 0.0);
        species
            .brain
            .choose
            .when
            .insert("eat".into(), "hungry_enough".into());
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = 90.0;
        agent.needs[Need::Thirst] = 10.0;
        let pick = |ext: &ExtRegistry| {
            choose_activity(&mut agent.clone(), &species, &noon(), ext).map(|(name, _)| name)
        };
        let mut never = ExtRegistry::default();
        assert_eq!(
            never.register_condition("hungry_enough", Always(false)),
            Ok(())
        );
        let mut always = ExtRegistry::default();
        assert_eq!(
            always.register_condition("hungry_enough", Always(true)),
            Ok(())
        );
        assert_eq!(pick(&never).as_deref(), Some("drink"));
        assert_eq!(pick(&always).as_deref(), Some("eat"));
        assert_eq!(pick(&ExtRegistry::default()).as_deref(), Some("eat"));
    }

    /// UT-204 A custom curve gives the urge the game's curve says, and a linear one
    /// when the game registered none.
    #[test]
    fn a_custom_curve_follows_the_game() {
        let curve = Curve::Custom("full".into());
        let mut ext = ExtRegistry::default();
        assert_eq!(ext.register_curve("full", Full), Ok(()));
        assert!(close(curve_eval(&curve, 0.2, &ext), 1.0));
        assert!(close(curve_eval(&curve, 0.2, &ExtRegistry::default()), 0.2));
    }

    /// UT-218 An activity the species keeps locked is not chosen until the animal
    /// unlocks it (FR-804).
    #[test]
    fn a_locked_activity_waits_for_its_ability() {
        use crate::learning::abilities::UnlockedBy;
        use crate::model::{Ability, Unlock};

        let eat_or_drink = [("eat", Need::Hunger), ("drink", Need::Thirst)];
        let mut species = offering(&["eat", "drink"], &eat_or_drink, 0.0);
        let ability = Ability {
            unlock: Unlock::Frights(1),
            trains_into: Vec::new(),
            train_reps: 1,
        };
        species.learning.abilities.insert("eat".into(), ability);
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = 90.0;
        agent.needs[Need::Thirst] = 10.0;
        let ext = ExtRegistry::default();
        let pick = |agent: &Agent| {
            choose_activity(&mut agent.clone(), &species, &noon(), &ext).map(|(name, _)| name)
        };
        assert_eq!(pick(&agent).as_deref(), Some("drink"));
        agent
            .learning
            .unlocked
            .insert("eat".into(), UnlockedBy::Experience);
        assert_eq!(pick(&agent).as_deref(), Some("eat"));
    }

    // ---- choose_activity ----------------------------------------------------

    /// A diurnal species offering `options`, with one linear activity per `(name, need)`.
    fn offering(options: &[&str], activities: &[(&str, Need)], noise: f32) -> Species {
        let mut species = Species::diurnal(0.0);
        species.brain.choose = ChooseSpec {
            noise,
            options: options.iter().map(ToString::to_string).collect(),
            ..ChooseSpec::default()
        };
        for &(name, need) in activities {
            let activity = Activity {
                need,
                curve: Curve::Linear,
                weight: 1.0,
                steps: Vec::new(),
            };
            species.activities.insert(name.to_string(), activity);
        }
        species
    }

    /// UT-055 The activity whose need pulls hardest wins, and every score comes back.
    #[test]
    fn the_hungriest_need_wins() {
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = 80.0;
        agent.needs[Need::Thirst] = 20.0;
        let eat_or_drink = [("eat", Need::Hunger), ("drink", Need::Thirst)];
        let species = offering(&["eat", "drink"], &eat_or_drink, 0.0);
        let Some((chosen, scores)) =
            choose_activity(&mut agent, &species, &noon(), &ExtRegistry::default())
        else {
            panic!("there was something to choose");
        };
        assert_eq!(chosen, "eat");
        assert_eq!(scores.len(), 2);
    }

    /// UT-056 Two equal scores go to the name first in alphabetical order, whatever
    /// the order of the options.
    #[test]
    fn a_tie_goes_to_the_first_name() {
        let mut agent = Agent::calm();
        agent.needs[Need::Hunger] = 50.0;
        let both_graze = [("graze_b", Need::Hunger), ("graze_a", Need::Hunger)];
        let species = offering(&["graze_b", "graze_a"], &both_graze, 0.0);
        let chosen = choose_activity(&mut agent, &species, &noon(), &ExtRegistry::default())
            .map(|(name, _)| name);
        assert_eq!(chosen.as_deref(), Some("graze_a"));
    }

    /// UT-057 With no options, or only options the species does not have, nothing is
    /// chosen instead of a panic.
    #[test]
    fn nothing_to_choose_gives_none() {
        let mut agent = Agent::calm();
        assert_eq!(
            choose_activity(
                &mut agent,
                &offering(&[], &[], 0.0),
                &noon(),
                &ExtRegistry::default()
            ),
            None
        );
        let unknown = offering(&["fly"], &[], 0.0);
        assert_eq!(
            choose_activity(&mut agent, &unknown, &noon(), &ExtRegistry::default()),
            None
        );
    }

    /// UT-058 The same seed gives the same scores, noise included, and the noise does
    /// move them.
    #[test]
    fn the_same_seed_scores_the_same() {
        let eat_or_drink = [("eat", Need::Hunger), ("drink", Need::Thirst)];
        let species = offering(&["eat", "drink"], &eat_or_drink, 0.3);
        let mut first = Agent::calm();
        first.needs[Need::Hunger] = 50.0;
        let mut second = first.clone();
        let mut quiet = first.clone();
        let noisy = choose_activity(&mut first, &species, &noon(), &ExtRegistry::default());
        assert_eq!(
            noisy,
            choose_activity(&mut second, &species, &noon(), &ExtRegistry::default())
        );
        let without_noise = offering(&["eat", "drink"], &eat_or_drink, 0.0);
        assert_ne!(
            noisy.map(|(_, scores)| scores),
            choose_activity(&mut quiet, &without_noise, &noon(), &ExtRegistry::default())
                .map(|(_, scores)| scores)
        );
    }
}
