//! What an animal notices around it, and how strongly (ALG-03): by sight, by hearing,
//! and by smell, which the wind carries, and by the game's own sensors, less what it
//! has grown used to (ALG-04).
use crate::agent::Agent;
use crate::ext::ExtRegistry;
use crate::growth::senses_factor;
use crate::model::Species;
use crate::world::{Motion, Stimulus, StimulusKind, Wind, WorldView};

// ==== Config =================================================================

/// How much easier a target is to see by how it moves (ALG-03).
const STILL_VISIBILITY: f32 = 0.6;
const WALK_VISIBILITY: f32 = 1.0;
const RUN_VISIBILITY: f32 = 1.3;
/// What tall grass leaves visible of a target that keeps still.
const COVER_VISIBILITY: f32 = 0.35;
/// The share of its smell range an animal keeps with no wind, or upwind of a scent.
const SMELL_UPWIND: f32 = 0.3;

// ==== Percepts ===============================================================

/// The sense an animal noticed something by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sense {
    Sight,
    Hearing,
    Smell,
    /// A `NoeticSensor` of the game (IF-06).
    Extension,
}

/// One stimulus the animal noticed: where it is, how strongly it was noticed, 0–1, and
/// by the sense that noticed it most.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Percept {
    pub stimulus: Stimulus,
    pub strength: f32,
    pub sense: Sense,
}

/// TYP-15 What the animal noticed in one think: the strongest percept and every one
/// above zero, in the order the world listed them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Percepts {
    pub best: f32,
    pub items: Vec<Percept>,
}

impl Percepts {
    /// The strongest percept, the first one on a tie; `None` when nothing was noticed.
    pub fn strongest(&self) -> Option<&Percept> {
        self.items
            .iter()
            .fold(None, |best: Option<&Percept>, p| match best {
                Some(b) if b.strength >= p.strength => Some(b),
                _ => Some(p),
            })
    }
}

// ==== Systems ================================================================

/// API-COR-003 What the animal notices now (ALG-03), each stimulus by its strongest
/// sense: sight inside its vision cone and range, the range shrinking with the light
/// down to its night vision, a moving target easier to see and a still one in tall
/// grass harder; hearing up to how loud the stimulus is; smell, farther downwind; and
/// each of the species' `sensors` the game registered in `ext`, as it says. What the
/// animal has grown used to counts that much less.
pub fn perceive(
    agent: &Agent,
    species: &Species,
    view: &dyn WorldView,
    ext: &ExtRegistry,
) -> Percepts {
    let senses = &species.senses;
    let stage_k = senses_factor(agent, species);
    let light_k = senses.night_vision + (1.0 - senses.night_vision) * view.light();
    let range = senses.vision * light_k * stage_k;
    let mut percepts = Percepts::default();
    let wind = view.wind();
    for stimulus in view.stimuli() {
        let by_sense = [
            (Sense::Sight, sight(agent, senses.angle, range, stimulus)),
            (
                Sense::Hearing,
                hearing(agent, senses.hearing * stage_k, stimulus),
            ),
            (
                Sense::Smell,
                smell(agent, senses.smell * stage_k, wind, stimulus),
            ),
        ];
        // the first of equal senses wins, so sight before hearing before smell
        let (sense, strength) = by_sense
            .into_iter()
            .fold((Sense::Sight, 0.0), |best, next| {
                if next.1 > best.1 { next } else { best }
            });
        let strength = strength.min(1.0) * (1.0 - agent.memory.habituation(stimulus.kind));
        if strength > 0.0 {
            percepts.best = percepts.best.max(strength);
            percepts.items.push(Percept {
                stimulus: *stimulus,
                strength,
                sense,
            });
        }
    }
    // a sensor's danger counts as a noise there, still, so the animal grows used to
    // it as it does to any sound that never comes closer
    let sensors = species.sensors.iter().filter_map(|name| ext.sensor(name));
    for (pos, strength) in sensors.filter_map(|sensor| sensor.sense(agent, view)) {
        let stimulus = Stimulus {
            kind: StimulusKind::Noise,
            pos,
            motion: Motion::Still,
            in_cover: false,
        };
        let strength = strength.clamp(0.0, 1.0) * (1.0 - agent.memory.habituation(stimulus.kind));
        if strength > 0.0 {
            percepts.best = percepts.best.max(strength);
            percepts.items.push(Percept {
                stimulus,
                strength,
                sense: Sense::Extension,
            });
        }
    }
    percepts
}

// ==== Helpers ================================================================

/// How strongly the animal sees one stimulus, 0–1: nothing outside its cone of
/// `angle_deg` or past `range` metres, more the nearer it is (ALG-03).
fn sight(agent: &Agent, angle_deg: f32, range: f32, stimulus: &Stimulus) -> f32 {
    if range <= 0.0 {
        return 0.0;
    }
    let to_target = stimulus.pos - agent.pos;
    let distance = to_target.length();
    // a target on top of the animal is seen whatever way it faces
    let off_heading = if distance > f32::EPSILON {
        agent.heading.angle_to(to_target).abs().to_degrees()
    } else {
        0.0
    };
    if off_heading > angle_deg / 2.0 {
        return 0.0;
    }
    let motion = match stimulus.motion {
        Motion::Still => STILL_VISIBILITY,
        Motion::Walk => WALK_VISIBILITY,
        Motion::Run => RUN_VISIBILITY,
    };
    let cover = if stimulus.in_cover && stimulus.motion == Motion::Still {
        COVER_VISIBILITY
    } else {
        1.0
    };
    ((1.0 - distance / range).clamp(0.0, 1.0) * motion * cover).min(1.0)
}

/// How strongly the animal hears one stimulus, 0–1: fading out at its hearing range
/// or at how far the stimulus carries, whichever is shorter.
fn hearing(agent: &Agent, hearing_m: f32, stimulus: &Stimulus) -> f32 {
    let reach = hearing_m.min(stimulus.loudness_m());
    if reach <= 0.0 {
        return 0.0;
    }
    (1.0 - agent.pos.distance(stimulus.pos) / reach).clamp(0.0, 1.0)
}

/// How strongly the animal smells one stimulus, 0–1: its smell range is whole when
/// the wind blows the scent straight to it, and `SMELL_UPWIND` of it upwind or with
/// no wind. Only the player leaves a scent; a noise has none.
fn smell(agent: &Agent, smell_m: f32, wind: Wind, stimulus: &Stimulus) -> f32 {
    if stimulus.kind != StimulusKind::Player {
        return 0.0;
    }
    let towards_agent = (agent.pos - stimulus.pos).normalize_or_zero();
    let downwind = wind.dir.dot(towards_agent).max(0.0);
    let reach = smell_m * (SMELL_UPWIND + (1.0 - SMELL_UPWIND) * downwind);
    if reach <= 0.0 {
        return 0.0;
    }
    (1.0 - agent.pos.distance(stimulus.pos) / reach).clamp(0.0, 1.0)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::ext::NoeticSensor;
    use crate::world::{Clock, Env, StimulusKind};

    const TOLERANCE: f32 = 1e-4;

    /// A world at noon, in full light, with `stimuli` in it.
    fn noon_with(stimuli: Vec<Stimulus>) -> Env {
        Env {
            stimuli,
            ..Env::new(Clock {
                hour: 12.0,
                secs_per_game_hour: 60.0,
            })
        }
    }

    /// The player at `pos`, moving as `motion`, in tall grass or not.
    fn player(pos: Vec2, motion: Motion, in_cover: bool) -> Stimulus {
        Stimulus {
            kind: StimulusKind::Player,
            pos,
            motion,
            in_cover,
        }
    }

    /// A rabbit's eyes: 30 m and 340°, with night vision 0.55, and no hearing or smell,
    /// so a test of sight sees sight alone.
    fn rabbit() -> Species {
        let mut species = Species::diurnal(0.0);
        species.senses.vision = 30.0;
        species.senses.angle = 340.0;
        species.senses.night_vision = 0.55;
        species.senses.hearing = 0.0;
        species.senses.smell = 0.0;
        species
    }

    /// A rabbit that only hears, 45 m, or only smells, 20 m.
    fn ears() -> Species {
        let mut species = rabbit();
        species.senses.vision = 0.0;
        species.senses.hearing = 45.0;
        species
    }

    fn nose() -> Species {
        let mut species = rabbit();
        species.senses.vision = 0.0;
        species.senses.smell = 20.0;
        species
    }

    // ---- perceive -----------------------------------------------------------

    /// A sensor that always notices a danger at `.0`, as strongly as `.1`.
    struct Tremor(Vec2, f32);

    impl NoeticSensor for Tremor {
        fn sense(&self, _: &Agent, _: &dyn WorldView) -> Option<(Vec2, f32)> {
            Some((self.0, self.1))
        }
    }

    /// UT-205 A species perceives with the game's sensors it names, as strongly as
    /// they say, and with nothing when the game registered none.
    #[test]
    fn a_species_perceives_with_the_sensors_it_names() {
        let mut species = rabbit();
        species.sensors = vec!["tremor".into()];
        let mut ext = ExtRegistry::default();
        assert_eq!(ext.register_sensor("tremor", Tremor(Vec2::X, 0.4)), Ok(()));
        let felt = perceive(&Agent::calm(), &species, &noon_with(Vec::new()), &ext);
        assert!((felt.best - 0.4).abs() <= TOLERANCE);
        assert_eq!(felt.strongest().map(|p| p.sense), Some(Sense::Extension));
        let unregistered = &ExtRegistry::default();
        let nothing = perceive(
            &Agent::calm(),
            &species,
            &noon_with(Vec::new()),
            unregistered,
        );
        assert_eq!(nothing.best, 0.0);
    }

    /// UT-023 A rabbit sees a target 160° off its heading: its blind spot is only the
    /// 20° straight behind.
    #[test]
    fn a_rabbit_sees_almost_all_around() {
        let pos = Vec2::from_angle(160_f32.to_radians()) * 10.0;
        let world = noon_with(vec![player(pos, Motion::Walk, false)]);
        assert!(perceive(&Agent::calm(), &rabbit(), &world, &ExtRegistry::default()).best > 0.0);
        let behind = noon_with(vec![player(-Vec2::X * 10.0, Motion::Walk, false)]);
        assert_eq!(
            perceive(&Agent::calm(), &rabbit(), &behind, &ExtRegistry::default()).best,
            0.0
        );
    }

    /// UT-024 A still player in tall grass is seen at 0.35 of a still player in the
    /// open.
    #[test]
    fn tall_grass_hides_a_still_player() {
        let at = Vec2::X * 20.0;
        let open = perceive(
            &Agent::calm(),
            &rabbit(),
            &noon_with(vec![player(at, Motion::Still, false)]),
            &ExtRegistry::default(),
        );
        let grass = perceive(
            &Agent::calm(),
            &rabbit(),
            &noon_with(vec![player(at, Motion::Still, true)]),
            &ExtRegistry::default(),
        );
        assert!(open.best > 0.0);
        assert!((grass.best - open.best * COVER_VISIBILITY).abs() <= TOLERANCE);
    }

    /// UT-081 At night the range shrinks to the night vision of the species.
    #[test]
    fn the_dark_shortens_the_sight() {
        let species = rabbit();
        // just past the night range, well inside the day range
        let at = Vec2::X * species.senses.vision * (species.senses.night_vision + 0.05);
        let mut world = noon_with(vec![player(at, Motion::Walk, false)]);
        assert!(perceive(&Agent::calm(), &species, &world, &ExtRegistry::default()).best > 0.0);
        world.clock.hour = 0.0;
        assert_eq!(
            perceive(&Agent::calm(), &species, &world, &ExtRegistry::default()).best,
            0.0
        );
    }

    /// UT-147 A walking player behind the animal is heard up to 15 m, one keeping
    /// still is not, and a noise carries up to 40 m within the hearing range.
    #[test]
    fn walking_and_noise_are_heard_and_stillness_is_not() {
        let behind = -Vec2::X * 10.0;
        let walking = noon_with(vec![player(behind, Motion::Walk, false)]);
        let heard = perceive(&Agent::calm(), &ears(), &walking, &ExtRegistry::default());
        assert!((heard.best - (1.0 - 10.0 / 15.0)).abs() <= TOLERANCE);
        assert_eq!(heard.items.first().map(|p| p.sense), Some(Sense::Hearing));
        let still = noon_with(vec![player(behind, Motion::Still, false)]);
        assert_eq!(
            perceive(&Agent::calm(), &ears(), &still, &ExtRegistry::default()).best,
            0.0
        );
        let noise = noon_with(vec![Stimulus {
            kind: StimulusKind::Noise,
            pos: Vec2::X * 30.0,
            motion: Motion::Still,
            in_cover: false,
        }]);
        let loud = perceive(&Agent::calm(), &ears(), &noise, &ExtRegistry::default());
        assert!((loud.best - (1.0 - 30.0 / 40.0)).abs() <= TOLERANCE);
    }

    /// UT-148 The wind carries the player's scent: downwind the whole smell range,
    /// upwind and with no wind `SMELL_UPWIND` of it.
    #[test]
    fn the_wind_carries_the_scent() {
        let at = Vec2::X * 5.0;
        let mut world = noon_with(vec![player(at, Motion::Still, true)]);
        // the wind blows from the player at +x towards the animal at the origin
        world.wind = Wind { dir: -Vec2::X };
        let downwind = perceive(&Agent::calm(), &nose(), &world, &ExtRegistry::default());
        assert!((downwind.best - (1.0 - 5.0 / 20.0)).abs() <= TOLERANCE);
        assert_eq!(downwind.items.first().map(|p| p.sense), Some(Sense::Smell));
        let upwind_reach = 20.0 * SMELL_UPWIND;
        world.wind = Wind { dir: Vec2::X };
        let upwind = perceive(&Agent::calm(), &nose(), &world, &ExtRegistry::default());
        assert!((upwind.best - (1.0 - 5.0 / upwind_reach)).abs() <= TOLERANCE);
        world.wind = Wind::default();
        let calm = perceive(&Agent::calm(), &nose(), &world, &ExtRegistry::default());
        assert!((calm.best - upwind.best).abs() <= TOLERANCE);
    }
}
