//! What the core asks of the world an animal lives in. The editor answers it from its
//! `SimWorld` and a game from its own scene, so the core never depends on either.
use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::agent::{Agent, AgentState};
use crate::conflict::is_hostile;
use crate::factions::Factions;
use crate::learning::Learned;
use crate::model::{MarkKind, Meaning, Species, StepKind};
use crate::steps::current_step;

// ==== Config =================================================================

/// Game hours in one day; the clock wraps back to 0.0 when it reaches them.
pub const HOURS_PER_DAY: f32 = 24.0;
/// The lengths of a game day the editor offers, in real minutes (API-SIM-005).
pub const DAY_LENGTHS_MIN: [u32; 4] = [5, 10, 20, 40];
/// Seconds in a real minute.
const SECS_PER_MIN: f32 = 60.0;
/// Light at night, from 20 h to 5 h (API-SIM-006).
const NIGHT_LIGHT: f32 = 0.05;
/// Hours of dawn: the light rises from night to day between them.
const DAWN_HOURS: (f32, f32) = (5.0, 7.0);
/// Hours of dusk: the light falls from day to night between them.
const DUSK_HOURS: (f32, f32) = (18.0, 20.0);
/// Below this speed (m/s) a stimulus counts as standing still (ALG-03).
const STILL_BELOW_M_S: f32 = 0.5;
/// From this speed a stimulus counts as running.
const RUN_FROM_M_S: f32 = 3.0;
/// How far a stimulus can be heard, in metres (ALG-03): a walking or running player,
/// and a noise; a player keeping still makes no sound.
const WALK_LOUDNESS_M: f32 = 15.0;
const RUN_LOUDNESS_M: f32 = 40.0;
const NOISE_LOUDNESS_M: f32 = 40.0;
/// How far one turn of the wind goes (API-WLD-006).
const WIND_TURN_DEG: f32 = 45.0;

// ==== World View =============================================================

/// TYP-14 The read-only questions an animal asks its world; the rest of TYP-14 joins
/// as the code that asks it does. Only the clock is required, so a bare `Clock` is a
/// world with nothing in it.
pub trait WorldView {
    /// The hour of the game day, from 0.0 up to 24.0.
    fn hour(&self) -> f32;
    /// How many real seconds one game hour lasts, to turn a step's seconds into the
    /// game hours the needs rise by.
    fn secs_per_game_hour(&self) -> f32;
    /// The closest point of the nearest feature of `kind` within `radius` metres of
    /// `pos`: `pos` itself when it is already inside one, `None` when there is none.
    fn nearest(&self, kind: FeatureKind, pos: Vec2, radius: f32) -> Option<Vec2> {
        let _ = (kind, pos, radius);
        None
    }
    /// How light it is, 0.05 at night to 1.0 by day (API-SIM-006).
    fn light(&self) -> f32 {
        light_level(self.hour())
    }
    /// What an animal may notice: the player, noises and other animals it fears.
    fn stimuli(&self) -> &[Stimulus] {
        &[]
    }
    /// Where the wind blows, which carries scent (ALG-03); calm unless the world has
    /// one.
    fn wind(&self) -> Wind {
        Wind::default()
    }
    /// The animals within `radius` metres of `pos`, in id order, as they stood when
    /// the step began; none unless the world keeps them.
    fn neighbours(&self, pos: Vec2, radius: f32) -> Vec<&Neighbour> {
        let _ = (pos, radius);
        Vec::new()
    }
    /// The scent marks within `radius` metres of `pos`, oldest first; none unless the
    /// world keeps them.
    fn marks_near(&self, pos: Vec2, radius: f32) -> Vec<&ScentMark> {
        let _ = (pos, radius);
        Vec::new()
    }
    /// The factions of the world; none unless the world keeps them.
    fn factions(&self) -> Option<&Factions> {
        None
    }
}

// ==== Neighbours =============================================================

/// One animal as the others see it: its id in the agent order, its species and where
/// it stood when the step began.
#[derive(Debug, Clone, PartialEq)]
pub struct Neighbour {
    pub id: u32,
    pub species: String,
    pub pos: Vec2,
    /// The abilities it has, which the others of its species learn by watching it,
    /// and what it learned to prefer (FR-807).
    pub abilities: Vec<String>,
    pub shifts: BTreeMap<Learned, f32>,
    /// How it acts now, as a stranger reads it (FR-909).
    pub bearing: Bearing,
    /// The faction it belongs to (FR-905).
    pub faction: Option<u32>,
    /// Whether it is at a `Teach` step, teaching those who watch it (FR-807).
    pub teaching: bool,
}

/// TYP-28 How an animal acts, as another reads it from afar (FR-909): calm, upset
/// (reacting to a fright) or hostile (fighting or charging).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Bearing {
    #[default]
    Calm,
    Upset,
    Hostile,
}

impl Neighbour {
    /// How `agent` looks to the others now.
    pub fn of(agent: &Agent) -> Self {
        Neighbour {
            id: agent.id,
            species: agent.species.clone(),
            pos: agent.pos,
            abilities: agent.learning.unlocked.keys().cloned().collect(),
            shifts: agent.learning.shifts.clone(),
            faction: agent.social.faction,
            teaching: false,
            bearing: if matches!(agent.state, AgentState::Reacting { .. }) {
                Bearing::Upset
            } else {
                Bearing::Calm
            },
        }
    }

    /// How `agent` of `species` looks to the others now: as `of` says, hostile while it
    /// fights, goes for a rival or charges, and teaching at a `Teach` step.
    pub fn of_in(agent: &Agent, species: Option<&Species>) -> Self {
        let mut seen = Neighbour::of(agent);
        if let Some(species) = species {
            if is_hostile(agent, species) {
                seen.bearing = Bearing::Hostile;
            }
            seen.teaching =
                current_step(agent, species).is_some_and(|step| step.do_ == StepKind::Teach);
        }
        seen
    }
}

// ==== Scent Marks ============================================================

/// CMP-07 A scent mark an animal of `species` left at `pos` (FR-506): its kind, what
/// it tells the others, and how many game hours it has lasted out of `lasts_h`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScentMark {
    pub species: String,
    /// The faction that left it, whose territory it marks (FR-905).
    pub faction: Option<u32>,
    pub kind: MarkKind,
    pub meaning: Meaning,
    pub pos: Vec2,
    pub age_h: f32,
    pub lasts_h: f32,
}

// ==== Features ===============================================================

/// CMP-03 The kinds of place an animal looks for; the game marks them with components
/// of the same names, and unmarked ground is open (FR-604). The editor saves them in
/// its project file (FMT-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FeatureKind {
    Water,
    Food,
    Burrow,
    Bush,
    Tree,
    Mud,
    Cover,
    /// A human's home: a house, a hut, a camp.
    Home,
}

/// One marked place of the world: a zone of `kind` with its centre and radius in
/// metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Feature {
    pub kind: FeatureKind,
    pub pos: Vec2,
    pub radius: f32,
}

// ==== Stimuli ================================================================

/// What a stimulus is, so the animal knows what it fears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StimulusKind {
    Player,
    Noise,
}

/// How a stimulus moves: a moving one is easier to see and louder (ALG-03).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Motion {
    #[default]
    Still,
    Walk,
    Run,
}

/// FR-208 The wind: where it blows, as a direction of length 1, or zero while it is
/// calm. Scent travels with it, so an animal downwind smells from farther away.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Wind {
    pub dir: Vec2,
}

/// API-WLD-006 Turns the wind `WIND_TURN_DEG` clockwise on the map; a calm wind
/// starts to blow east.
pub fn rotate_wind(wind: &mut Wind) {
    wind.dir = if wind.dir == Vec2::ZERO {
        Vec2::X
    } else {
        Vec2::from_angle(-WIND_TURN_DEG.to_radians()).rotate(wind.dir)
    };
}

/// Something an animal may notice: what it is, where, how it moves and whether it is
/// in tall grass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stimulus {
    pub kind: StimulusKind,
    pub pos: Vec2,
    pub motion: Motion,
    pub in_cover: bool,
}

impl Stimulus {
    /// How far this stimulus can be heard, in metres (ALG-03): nothing while a player
    /// keeps still.
    pub fn loudness_m(&self) -> f32 {
        match (self.kind, self.motion) {
            (StimulusKind::Noise, _) => NOISE_LOUDNESS_M,
            (StimulusKind::Player, Motion::Still) => 0.0,
            (StimulusKind::Player, Motion::Walk) => WALK_LOUDNESS_M,
            (StimulusKind::Player, Motion::Run) => RUN_LOUDNESS_M,
        }
    }
}

// ==== Clock ==================================================================

/// The world's clock: the hour of the game day now and how long a game hour lasts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    pub hour: f32,
    pub secs_per_game_hour: f32,
}

impl WorldView for Clock {
    fn hour(&self) -> f32 {
        self.hour
    }

    fn secs_per_game_hour(&self) -> f32 {
        self.secs_per_game_hour
    }
}

/// The game hours that `dt` real seconds make in this world; none when a game hour has
/// no length.
pub fn game_hours(view: &dyn WorldView, dt: f32) -> f32 {
    // a game hour of no length means game time stands still, not a division by zero
    let secs = view.secs_per_game_hour();
    if secs > 0.0 { dt / secs } else { 0.0 }
}

/// API-SIM-004 Sets the clock to `hour`, wrapped into the day: 25 h is 1 h. The light
/// follows from the hour (API-SIM-006), so it needs no setting of its own.
pub fn set_hour(clock: &mut Clock, hour: f32) {
    clock.hour = hour.rem_euclid(HOURS_PER_DAY);
}

/// API-SIM-005 Makes a game day last `real_minutes`, if it is one of `DAY_LENGTHS_MIN`;
/// any other length is ignored.
pub fn set_day_length(clock: &mut Clock, real_minutes: u32) {
    if DAY_LENGTHS_MIN.contains(&real_minutes) {
        // a few dozen minutes at most, so the cast to f32 is exact
        clock.secs_per_game_hour = real_minutes as f32 * SECS_PER_MIN / HOURS_PER_DAY;
    }
}

/// How many real minutes a game day of `clock` lasts.
pub fn day_length_min(clock: &Clock) -> f32 {
    clock.secs_per_game_hour * HOURS_PER_DAY / SECS_PER_MIN
}

// ==== Env ====================================================================

/// The part of the editor's world an animal sees: its clock, its marked places, what
/// there is to notice, the wind, the other animals and their scent marks.
/// `tick` holds the animals mutably, so the view is this, the rest of the world, in a
/// field of its own (TYP-14), with a copy of where the animals stood.
#[derive(Debug, Clone, PartialEq)]
pub struct Env {
    pub clock: Clock,
    pub features: Vec<Feature>,
    pub stimuli: Vec<Stimulus>,
    pub wind: Wind,
    /// The animals in id order, refreshed at the start of every step.
    pub neighbours: Vec<Neighbour>,
    /// The scent marks the animals left, oldest first, until they fade (API-COR-015).
    pub marks: Vec<ScentMark>,
    /// The factions of the social species, updated after every step (FR-903).
    pub factions: Factions,
}

impl Env {
    /// A world at `clock` with nothing in it: no places, nothing to notice, calm air, no
    /// animals and no marks. A world with some of them names those and takes the rest
    /// from here, so a new field of the view means one change, not one per world.
    pub fn new(clock: Clock) -> Self {
        Env {
            clock,
            features: Vec::new(),
            stimuli: Vec::new(),
            wind: Wind::default(),
            neighbours: Vec::new(),
            marks: Vec::new(),
            factions: Factions::default(),
        }
    }
}

impl WorldView for Env {
    fn factions(&self) -> Option<&Factions> {
        Some(&self.factions)
    }

    fn hour(&self) -> f32 {
        self.clock.hour
    }

    fn secs_per_game_hour(&self) -> f32 {
        self.clock.secs_per_game_hour
    }

    fn nearest(&self, kind: FeatureKind, pos: Vec2, radius: f32) -> Option<Vec2> {
        nearest_in(&self.features, kind, pos, radius)
    }

    fn stimuli(&self) -> &[Stimulus] {
        &self.stimuli
    }

    fn wind(&self) -> Wind {
        self.wind
    }

    fn neighbours(&self, pos: Vec2, radius: f32) -> Vec<&Neighbour> {
        // ponytail: a scan of every animal; the spatial grid (PF-02, cell 8 m) joins
        // when herds of hundreds make it slow
        self.neighbours
            .iter()
            .filter(|n| n.pos.distance(pos) <= radius)
            .collect()
    }

    fn marks_near(&self, pos: Vec2, radius: f32) -> Vec<&ScentMark> {
        // ponytail: a scan of every mark; the spatial grid (PF-02) joins when marks
        // pile up into the thousands
        self.marks
            .iter()
            .filter(|mark| mark.pos.distance(pos) <= radius)
            .collect()
    }
}

// ==== Sim World ==============================================================

/// TYP-13 The world the editor simulates: what the animals see of it, its animals in
/// id order and the species they belong to, by name. Wind, terrain, marks, stimuli and
/// the spatial grid join `env` with perception.
#[derive(Debug, Clone, PartialEq)]
pub struct SimWorld {
    pub env: Env,
    pub agents: Vec<Agent>,
    pub species: BTreeMap<String, Species>,
}

// ==== Helpers ================================================================

/// API-SIM-006 How light it is at `hour`: 0.05 at night, 1.0 by day, a smooth step
/// between them at dawn and at dusk.
pub fn light_level(hour: f32) -> f32 {
    let hour = hour.rem_euclid(HOURS_PER_DAY);
    let day = if hour < DAWN_HOURS.1 {
        smoothstep(DAWN_HOURS.0, DAWN_HOURS.1, hour)
    } else {
        1.0 - smoothstep(DUSK_HOURS.0, DUSK_HOURS.1, hour)
    };
    NIGHT_LIGHT + (1.0 - NIGHT_LIGHT) * day
}

/// 0 up to `start`, 1 from `end`, an S-curve between.
fn smoothstep(start: f32, end: f32, x: f32) -> f32 {
    let t = ((x - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The closest point of the nearest feature of `kind` within `radius` of `pos`, or
/// `pos` itself inside one; a tie goes to the feature listed first.
pub fn nearest_in(features: &[Feature], kind: FeatureKind, pos: Vec2, radius: f32) -> Option<Vec2> {
    // ponytail: a linear scan over every feature, the spatial grid (cell 8 m, RES-02)
    // when a world holds thousands
    let mut best: Option<(f32, Vec2)> = None;
    for feature in features.iter().filter(|f| f.kind == kind) {
        let to_pos = pos - feature.pos;
        let from_rim = (to_pos.length() - feature.radius).max(0.0);
        if from_rim > radius || best.is_some_and(|(d, _)| d <= from_rim) {
            continue;
        }
        let point = if from_rim == 0.0 {
            pos
        } else {
            feature.pos + to_pos.normalize_or_zero() * feature.radius
        };
        best = Some((from_rim, point));
    }
    best.map(|(_, point)| point)
}

/// How a stimulus moving at `speed` m/s moves, as perception reads it: still, at a
/// walk, or running.
pub fn motion_at(speed: f32) -> Motion {
    if speed < STILL_BELOW_M_S {
        Motion::Still
    } else if speed < RUN_FROM_M_S {
        Motion::Walk
    } else {
        Motion::Run
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const TOLERANCE: f32 = 1e-4;

    fn pond(x: f32, radius: f32) -> Feature {
        Feature {
            kind: FeatureKind::Water,
            pos: Vec2::new(x, 0.0),
            radius,
        }
    }

    // ---- light_level --------------------------------------------------------

    /// UT-031 Night is 0.05, noon 1.0, and dawn and dusk halfway between.
    #[test]
    fn light_follows_the_day() {
        let halfway = NIGHT_LIGHT + (1.0 - NIGHT_LIGHT) / 2.0;
        assert!((light_level(0.0) - NIGHT_LIGHT).abs() <= TOLERANCE);
        assert!((light_level(6.0) - halfway).abs() <= TOLERANCE);
        assert!((light_level(12.0) - 1.0).abs() <= TOLERANCE);
        assert!((light_level(19.0) - halfway).abs() <= TOLERANCE);
    }

    // ---- set_hour and set_day_length ----------------------------------------

    /// A clock at noon whose day lasts 20 real minutes.
    fn clock() -> Clock {
        Clock {
            hour: 12.0,
            secs_per_game_hour: 20.0 * SECS_PER_MIN / HOURS_PER_DAY,
        }
    }

    /// UT-113 Setting the hour wraps it into the day, both ways.
    #[test]
    fn the_hour_wraps_into_the_day() {
        let mut clock = clock();
        set_hour(&mut clock, HOURS_PER_DAY + 1.0);
        assert!((clock.hour - 1.0).abs() <= TOLERANCE);
        set_hour(&mut clock, -1.0);
        assert!((clock.hour - (HOURS_PER_DAY - 1.0)).abs() <= TOLERANCE);
        set_hour(&mut clock, 7.0);
        assert!((clock.hour - 7.0).abs() <= TOLERANCE);
    }

    /// UT-114 Every day length on offer makes a game day last that many real minutes.
    #[test]
    fn a_day_lasts_the_minutes_it_is_set_to() {
        let mut clock = clock();
        for minutes in DAY_LENGTHS_MIN {
            set_day_length(&mut clock, minutes);
            assert!((day_length_min(&clock) - minutes as f32).abs() <= TOLERANCE);
        }
    }

    /// UT-115 A day length not on offer leaves the clock as it was.
    #[test]
    fn an_unknown_day_length_is_ignored() {
        let mut clock = clock();
        set_day_length(&mut clock, 7);
        set_day_length(&mut clock, 0);
        assert_eq!(clock, self::clock());
    }

    // ---- nearest_in ---------------------------------------------------------

    /// UT-077 The nearest feature of the kind wins, and the point is on its rim, toward
    /// the animal.
    #[test]
    fn the_nearest_feature_is_reached_at_its_rim() {
        let features = [pond(20.0, 2.0), pond(10.0, 3.0)];
        let point = nearest_in(&features, FeatureKind::Water, Vec2::ZERO, 50.0);
        assert!(point.is_some_and(|p| (p - Vec2::new(7.0, 0.0)).length() <= TOLERANCE));
    }

    /// UT-078 Inside a feature the animal is already there; past the radius, or with
    /// no feature of the kind, there is none.
    #[test]
    fn inside_is_here_and_too_far_is_nothing() {
        let features = [pond(1.0, 3.0)];
        assert_eq!(
            nearest_in(&features, FeatureKind::Water, Vec2::ZERO, 1.0),
            Some(Vec2::ZERO)
        );
        let far = [pond(100.0, 1.0)];
        assert_eq!(nearest_in(&far, FeatureKind::Water, Vec2::ZERO, 50.0), None);
        assert_eq!(
            nearest_in(&features, FeatureKind::Food, Vec2::ZERO, 50.0),
            None
        );
    }

    // ---- rotate_wind --------------------------------------------------------

    /// UT-149 A calm wind starts to blow east, each turn goes 45° clockwise, and
    /// eight turns come back round.
    #[test]
    fn the_wind_turns_round_in_eight() {
        let mut wind = Wind::default();
        rotate_wind(&mut wind);
        assert_eq!(wind.dir, Vec2::X);
        rotate_wind(&mut wind);
        let south_east = Vec2::new(1.0, -1.0).normalize();
        assert!((wind.dir - south_east).length() <= TOLERANCE);
        for _ in 0..7 {
            rotate_wind(&mut wind);
        }
        assert!((wind.dir - Vec2::X).length() <= TOLERANCE);
    }

    // ---- motion_at ----------------------------------------------------------

    /// UT-100 A stimulus stands, walks or runs by how fast it moves.
    #[test]
    fn a_stimulus_moves_by_speed() {
        assert_eq!(motion_at(STILL_BELOW_M_S / 2.0), Motion::Still);
        assert_eq!(
            motion_at((STILL_BELOW_M_S + RUN_FROM_M_S) / 2.0),
            Motion::Walk
        );
        assert_eq!(motion_at(RUN_FROM_M_S * 2.0), Motion::Run);
    }
}
