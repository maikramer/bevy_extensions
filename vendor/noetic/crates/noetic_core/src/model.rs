//! The species as a `.noetic.ron` file describes it (FMT-01, Detailed Design 6): its
//! body, senses, needs, personality, brain and activities. Types only.
use std::collections::BTreeMap;
use std::fmt;

use enum_map::Enum;
use serde::{Deserialize, Serialize};

// ==== Config =================================================================

/// The `schema_version` this build writes; older files are migrated on load (NFR-05).
pub const CURRENT_SCHEMA: u32 = 1;

// ==== Enums ==================================================================

/// TYP-10 What an animal can want; each activity lowers one of them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Enum, Serialize, Deserialize,
)]
pub enum Need {
    Hunger,
    Thirst,
    Fatigue,
    Fear,
    Safety,
    Company,
    Curiosity,
    Boredom,
    Mark,
    Fight,
    Sing,
    Heat,
    Calm,
    /// What a human lacks of food stores, tools and goods, abstract (Q13).
    Resources,
    /// How shaken a human is by what it did (FR-910).
    Distress,
}

/// TYP-10 How the value of a need turns into the urge to do an activity (ALG-10);
/// `Custom` curves are the game's `UtilityCurve`s (IF-06).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Curve {
    #[default]
    Linear,
    Accelerating,
    FastStart,
    Step,
    Custom(String),
}

/// TYP-10 The hours a species is active; outside them rest weighs more (API-COR-018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Routine {
    #[default]
    Diurnal,
    Crepuscular,
    Nocturnal,
    MorningAfternoon,
}

/// TYP-10 A personality trait, 0–100: how fearful, curious, social, hungry,
/// energetic, stubborn or aggressive one animal is born (ALG-09). The file names
/// them in lowercase, as the keys of the personality maps.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Enum, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Trait {
    Fear,
    Curiosity,
    Social,
    Appetite,
    Energy,
    Stubborn,
    Aggro,
    /// Emotional strength: how little acts such as killing shake it (FR-910).
    Resolve,
}

impl Trait {
    /// Every trait in the fixed order personality generation draws them (ALG-09);
    /// `Resolve` is drawn last, after the quirks, so the animals of v1 keep their draws.
    pub const ALL: [Trait; 8] = [
        Trait::Fear,
        Trait::Curiosity,
        Trait::Social,
        Trait::Appetite,
        Trait::Energy,
        Trait::Stubborn,
        Trait::Aggro,
        Trait::Resolve,
    ];
}

/// TYP-10 Whether a species walks the ground or flies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LocomotionKind {
    #[default]
    Ground,
    Bird,
}

/// TYP-10 How a species lives with others of its kind: alone, in a group that may
/// follow a leader (a herd), or in a flock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum GroupKind {
    #[default]
    Solitary,
    Group {
        leader: bool,
    },
    Flock,
}

/// TYP-10 Where a species goes to rest and to hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Shelter {
    #[default]
    Burrow,
    Bush,
    Tree,
    /// A human's home (M11).
    Home,
}

/// TYP-10 How an animal leaves its scent (FR-506).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MarkKind {
    Urine,
    Chin,
    Latrine,
    Scrape,
    Antler,
    Body,
    /// A sign a human leaves: a cairn, a carving, a fence post.
    Sign,
}

/// TYP-10 What a scent mark tells the animals that smell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Meaning {
    Safe,
    Territory,
    Alert,
}

/// TYP-10 How an animal warns the others: a rabbit thumps its foot, a deer raises its
/// white tail, a bird chirps (ALG-08).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AlarmKind {
    Thump,
    TailFlag,
    Chirp,
    /// A human's shout, which only its faction heeds (FR-905).
    Shout,
}

/// TYP-10 Where a fleeing animal runs: to the shelter of its species, to a burrow, bush
/// or tree, or straight away from the threat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FleeTarget {
    Shelter,
    Burrow,
    Bush,
    Tree,
    Away,
}

/// TYP-06 What an animal does at one node of its reaction graph; `Custom` reactions
/// come from the extension traits (M9) and only wait their time until then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Reaction {
    Freeze { secs: f32 },
    Alarm(AlarmKind),
    Flee { to: FleeTarget },
    Hide,
    SniffAir,
    Charge,
    TakeOff,
    Custom(String),
}

/// TYP-10 Where a `GoTo` step takes the animal; the world says which spot of that kind
/// is the one to go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GoToTarget {
    Food,
    Water,
    Shelter,
    MarkSpot,
    Mud,
    Rival,
    Perch,
    /// The human it knows and trusts most nearby (FR-902).
    Friend,
}

/// TYP-10 What one step of an activity does; `Custom` steps from the extension traits
/// join with them (M9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StepKind {
    Wander,
    GoTo(GoToTarget),
    Sniff,
    Watch,
    Eat,
    Drink,
    Rest,
    Groom,
    Dig,
    Mark,
    Wallow,
    Rub,
    Fight,
    Sing,
    Perch,
    /// Human steps (FR-901): gather and build lower resources, trade lowers them with
    /// a friend, guard watches, talk lowers belonging and distress with a friend.
    Gather,
    Build,
    Trade,
    Guard,
    Talk,
    /// Gives food to a friend nearby, its faction first (FR-905).
    Share,
    /// Shows the others of its species nearby what it knows: they learn faster from
    /// it while the step runs (FR-807).
    Teach,
}

// ==== Species ================================================================

/// TYP-01 A species as its `.noetic.ron` file describes it (FMT-01). Unknown fields are
/// rejected, and the defaults are those of the field table (Detailed Design 6.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename = "NoeticSpecies")]
pub struct Species {
    pub schema_version: u32,
    pub species: String,
    pub color: Srgb8,
    pub locomotion: Locomotion,
    pub group: GroupKind,
    pub shelter: Shelter,
    pub routine: Routine,
    pub senses: Senses,
    pub needs: NeedRates,
    pub health: HealthSpec,
    pub personality: PersonalityBase,
    #[serde(default)]
    pub quirks: Vec<String>,
    #[serde(default)]
    pub scent_marks: ScentMarks,
    /// The stages of its life, youngest first (FR-801); none keeps every animal as
    /// the species is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<LifeStage>,
    /// How its animals learn from what happens to them (FR-803, FR-808).
    #[serde(default, skip_serializing_if = "LearningSpec::is_default")]
    pub learning: LearningSpec,
    /// The social layer of a species such as the human (FR-901, FR-902, FR-909); none
    /// for an animal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub social: Option<SocialSpec>,
    /// The game's `NoeticSensor`s this species perceives with, besides its senses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensors: Vec<String>,
    pub brain: Brain,
    pub activities: BTreeMap<String, Activity>,
    #[serde(default)]
    pub animation_clips: BTreeMap<String, String>,
}

impl Default for Species {
    fn default() -> Self {
        Species {
            schema_version: CURRENT_SCHEMA,
            species: String::new(),
            color: Srgb8::default(),
            locomotion: Locomotion::default(),
            group: GroupKind::default(),
            shelter: Shelter::default(),
            routine: Routine::default(),
            senses: Senses::default(),
            needs: NeedRates::default(),
            health: HealthSpec::default(),
            personality: PersonalityBase::default(),
            quirks: Vec::new(),
            scent_marks: ScentMarks::default(),
            stages: Vec::new(),
            learning: LearningSpec::default(),
            social: None,
            sensors: Vec::new(),
            brain: Brain::default(),
            activities: BTreeMap::new(),
            animation_clips: BTreeMap::new(),
        }
    }
}

/// TYP-25 One stage of a species' life (FR-801): its name, the age in game hours it
/// ends at (`None` for the last, which never ends), what it multiplies the speeds, the
/// sense ranges and the need rates by, and the activities it may choose, all of them
/// when the list is empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifeStage {
    pub name: String,
    #[serde(default)]
    pub until_h: Option<f32>,
    #[serde(default = "one")]
    pub speed: f32,
    #[serde(default = "one")]
    pub senses: f32,
    #[serde(default = "one")]
    pub needs: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activities: Vec<String>,
}

impl Default for LifeStage {
    fn default() -> Self {
        LifeStage {
            name: String::new(),
            until_h: None,
            speed: 1.0,
            senses: 1.0,
            needs: 1.0,
            activities: Vec::new(),
        }
    }
}

/// TYP-26 How a species' animals learn (FR-803, FR-808): how far one outcome moves
/// a learned value (0–1), how far a value may move from the species' in all (± share,
/// 0–1) unless `bounds` names its own for that reaction or activity, and the share of
/// a learned value lost per game hour (0–1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningSpec {
    #[serde(default = "LearningSpec::default_rate")]
    pub rate: f32,
    #[serde(default = "LearningSpec::default_max_shift")]
    pub max_shift: f32,
    #[serde(default = "LearningSpec::default_forget_per_h")]
    pub forget_per_h: f32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bounds: BTreeMap<String, f32>,
    /// The reactions and activities kept locked until an animal meets their
    /// condition, by name (FR-804).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub abilities: BTreeMap<String, Ability>,
}

/// TYP-26 A reaction or activity a species keeps locked (FR-804): the condition that
/// unlocks it, and the reactions training it grows (FR-810), unlocked once the animal
/// has used it `train_reps` times; those reactions are locked until then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ability {
    pub unlock: Unlock,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trains_into: Vec<String>,
    #[serde(default = "Ability::default_train_reps")]
    pub train_reps: u32,
}

impl Ability {
    fn default_train_reps() -> u32 {
        10
    }
}

/// TYP-26 What unlocks an ability: reaching a life stage, living so many game hours,
/// living through so many frights, winning so many fights, or being taught (FR-807).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Unlock {
    Stage(String),
    LivedH(f32),
    Frights(u32),
    FightsWon(u32),
    Taught,
}

impl LearningSpec {
    fn default_rate() -> f32 {
        0.05
    }

    fn default_max_shift() -> f32 {
        0.5
    }

    fn default_forget_per_h() -> f32 {
        0.01
    }

    /// Whether this is the default, which the file leaves out.
    fn is_default(&self) -> bool {
        *self == LearningSpec::default()
    }
}

impl Default for LearningSpec {
    fn default() -> Self {
        LearningSpec {
            rate: LearningSpec::default_rate(),
            max_shift: LearningSpec::default_max_shift(),
            forget_per_h: LearningSpec::default_forget_per_h(),
            bounds: BTreeMap::new(),
            abilities: BTreeMap::new(),
        }
    }
}

/// TYP-29 The social layer of a species (FR-901, FR-902, FR-909): how near a stranger
/// is met, in metres, how fast opinions fade and how fast the needs for resources and
/// company rise, per game hour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SocialSpec {
    pub strangers_m: f32,
    pub fade_per_h: f32,
    pub resources_per_h: f32,
    pub company_per_h: f32,
    /// The game hours a faction must last before it takes up a way of life.
    pub settle_h: f32,
    /// The ways of life a faction may take up, tried in order (FR-911).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<Way>,
}

/// TYP-31 A way of life a faction takes up after surviving `settle_h` (FR-911): when
/// it fits, by what the members lived through, and what it changes: how they treat
/// outsiders, whether they talk to strangers, whether they eat the ones they kill, and
/// what killing weighs on them (1 as it is, 0 nothing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Way {
    pub name: String,
    #[serde(default)]
    pub when: WayWhen,
    #[serde(default)]
    pub outsiders: Outsiders,
    #[serde(default = "yes")]
    pub talks: bool,
    #[serde(default)]
    pub eats_kills: bool,
    #[serde(default = "one")]
    pub shake: f32,
}

/// TYP-31 When a way of life fits a faction: ranges on its scarcity (the members' mean
/// hunger and lack of resources, 0–100), its violence (kills per member) and its
/// openness (the members' mean trust less hostility toward outsiders they know,
/// −100–100). Every bound left out lets anything through.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WayWhen {
    pub min_scarcity: f32,
    pub max_scarcity: f32,
    pub min_violence: f32,
    pub max_violence: f32,
    pub min_openness: f32,
    pub max_openness: f32,
}

impl Default for WayWhen {
    fn default() -> Self {
        WayWhen {
            min_scarcity: 0.0,
            max_scarcity: 100.0,
            min_violence: 0.0,
            max_violence: f32::MAX,
            min_openness: -100.0,
            max_openness: 100.0,
        }
    }
}

/// TYP-31 How a way of life treats those outside the faction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Outsiders {
    /// As their opinions say.
    #[default]
    AsTheyAre,
    /// Every outsider is a foe, and every other faction hostile.
    Attack,
}

/// What a yes-or-no of a file defaults to.
fn yes() -> bool {
    true
}

impl Default for SocialSpec {
    fn default() -> Self {
        SocialSpec {
            strangers_m: 15.0,
            fade_per_h: 0.2,
            resources_per_h: 6.0,
            company_per_h: 5.0,
            settle_h: 48.0,
            ways: Vec::new(),
        }
    }
}

/// What a factor of a file defaults to: one that leaves the value as it is.
fn one() -> f32 {
    1.0
}

/// A colour as the file writes it, `"#RRGGBB"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Srgb8(pub [u8; 3]);

impl Default for Srgb8 {
    /// The rabbit's fur, the first colour of the species palette.
    fn default() -> Self {
        Srgb8([0xD8, 0xD2, 0xC4])
    }
}

impl TryFrom<String> for Srgb8 {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let bad = || format!("{text:?} is not a colour of the form \"#RRGGBB\"");
        let hex = text
            .strip_prefix('#')
            .filter(|h| h.len() == 6)
            .ok_or_else(bad)?;
        let mut rgb = [0; 3];
        for (i, channel) in rgb.iter_mut().enumerate() {
            let pair = hex.get(i * 2..i * 2 + 2).ok_or_else(bad)?;
            *channel = u8::from_str_radix(pair, 16).map_err(|_| bad())?;
        }
        Ok(Srgb8(rgb))
    }
}

impl From<Srgb8> for String {
    fn from(color: Srgb8) -> Self {
        color.to_string()
    }
}

impl fmt::Display for Srgb8 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02X}{g:02X}{b:02X}")
    }
}

/// How a species moves: on the ground or in the air, hopping or not, and its normal
/// and flee speeds in m/s (0.2–8 and 1–20).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locomotion {
    pub kind: LocomotionKind,
    #[serde(default)]
    pub hop: bool,
    pub speed: f32,
    pub flee_speed: f32,
}

impl Default for Locomotion {
    fn default() -> Self {
        Locomotion {
            kind: LocomotionKind::Ground,
            hop: false,
            speed: 2.4,
            flee_speed: 9.0,
        }
    }
}

/// How far a species sees (m, 0–100), how wide (°, 30–360), how far it hears and
/// smells (m, 0–100) and what it keeps of its sight at night (0–1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Senses {
    pub vision: f32,
    pub angle: f32,
    pub hearing: f32,
    pub smell: f32,
    pub night_vision: f32,
}

impl Default for Senses {
    fn default() -> Self {
        Senses {
            vision: 30.0,
            angle: 340.0,
            hearing: 45.0,
            smell: 20.0,
            night_vision: 0.55,
        }
    }
}

/// How fast hunger, thirst and fatigue rise per game hour (0–60 each), and the fear
/// (0–100) above which the animal reacts; the other needs follow their driver
/// (PRC-04).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedRates {
    pub hunger_per_h: f32,
    pub thirst_per_h: f32,
    pub fatigue_per_h: f32,
    pub fear_threshold: f32,
}

impl Default for NeedRates {
    fn default() -> Self {
        NeedRates {
            hunger_per_h: 25.0,
            thirst_per_h: 30.0,
            fatigue_per_h: 12.0,
            fear_threshold: 60.0,
        }
    }
}

/// How much a species can take: its health (5–200), how much pain it shrugs off
/// (0–1), how fast it heals per game hour (0–20) and the share of health below which
/// it limps (0–1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthSpec {
    pub max: f32,
    pub pain_resist: f32,
    pub heal_per_h: f32,
    pub limp_below: f32,
}

impl Default for HealthSpec {
    fn default() -> Self {
        HealthSpec {
            max: 30.0,
            pain_resist: 0.2,
            heal_per_h: 4.0,
            limp_below: 0.4,
        }
    }
}

/// ENT-06 The personality of a species: the mean (0–100) and the spread (± 0–50) of
/// each trait; a trait left out has mean 50 and no spread (ALG-09).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonalityBase {
    pub base: BTreeMap<Trait, u8>,
    pub variation: BTreeMap<Trait, u8>,
}

/// How a species marks its territory: whether it does, how, what the marks mean, how
/// often (minutes, 5–240) and how long a mark lasts (game hours, 1–168).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScentMarks {
    pub enabled: bool,
    #[serde(default)]
    pub kinds: Vec<MarkKind>,
    #[serde(default)]
    pub meaning: Vec<Meaning>,
    pub every_min: f32,
    pub lasts_h: f32,
}

impl Default for ScentMarks {
    fn default() -> Self {
        ScentMarks {
            enabled: false,
            kinds: Vec::new(),
            meaning: Vec::new(),
            every_min: 40.0,
            lasts_h: 48.0,
        }
    }
}

/// TYP-02 How a species decides: how it reacts to danger (`threat`) and what it does
/// when all is calm (`choose`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brain {
    pub threat: ThreatBranch,
    pub choose: ChooseSpec,
}

/// TYP-05 A link to a reaction by its id, with the chance (0–100) of taking it.
pub type WeightedRef = (String, u8);

/// TYP-03 The reaction graph: the first reactions to pick from, by weight, once fear
/// passes the threshold, and every reaction by id. It has no cycles (V-02).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreatBranch {
    pub first: Vec<WeightedRef>,
    pub reactions: BTreeMap<String, ReactionNode>,
}

/// TYP-04 One node of the reaction graph: what the animal does and the reactions that
/// may follow, by weight; none ends the reaction. The field is `do_` because `do` is a
/// reserved word; the file calls it `do`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReactionNode {
    #[serde(rename = "do")]
    pub do_: Reaction,
    #[serde(default)]
    pub next: Vec<WeightedRef>,
}

/// TYP-07 Which activities the Utility choice weighs, and how much noise (0–0.4) it
/// adds to their scores so that animals of one species do not move in step (ALG-10).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseSpec {
    pub noise: f32,
    pub options: Vec<String>,
    /// The game's `NoeticCondition` an option waits for, by the option's name: the
    /// option is weighed only while it holds (IF-06).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, String>,
}

impl Default for ChooseSpec {
    fn default() -> Self {
        ChooseSpec {
            noise: 0.15,
            options: Vec::new(),
            when: BTreeMap::new(),
        }
    }
}

/// TYP-08 Something a species knows how to do, scored by the need it lowers and done
/// as its steps in order; its name is its key in the species' activity map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Activity {
    pub need: Need,
    #[serde(default)]
    pub curve: Curve,
    pub weight: f32,
    pub steps: Vec<Step>,
}

/// TYP-09 One step of an activity: what it does, how long it lasts (drawn between
/// the two seconds of `secs`, 0.1–120) and its animation event, if any. The field is
/// `do_` because `do` is a reserved word; the file calls it `do`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    #[serde(rename = "do")]
    pub do_: StepKind,
    pub secs: (f32, f32),
    #[serde(default)]
    pub anim: Option<String>,
    /// The ability this step needs (FR-804): while the animal has not unlocked it, the
    /// activity skips the step. The species lists the ability under `learning`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ability: Option<String>,
}

// ==== Tests ==================================================================

#[cfg(test)]
impl Species {
    /// A diurnal `test` species for the tests of every file: hunger, thirst and fatigue
    /// all rise at `rate_per_h`, the fear threshold is half way, it offers nothing to
    /// choose and it never reacts.
    pub(crate) fn diurnal(rate_per_h: f32) -> Self {
        Species {
            species: "test".to_string(),
            needs: NeedRates {
                hunger_per_h: rate_per_h,
                thirst_per_h: rate_per_h,
                fatigue_per_h: rate_per_h,
                fear_threshold: crate::agent::needs::NEED_MAX / 2.0,
            },
            brain: Brain {
                threat: ThreatBranch::default(),
                choose: ChooseSpec {
                    noise: 0.0,
                    ..ChooseSpec::default()
                },
            },
            ..Species::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- Srgb8 --------------------------------------------------------------

    /// UT-088 A colour reads from "#RRGGBB" and writes back the same, and anything
    /// else is refused.
    #[test]
    fn a_colour_round_trips_and_bad_text_is_refused() {
        let color = Srgb8::try_from("#D8D2C4".to_string());
        assert_eq!(color, Ok(Srgb8([0xD8, 0xD2, 0xC4])));
        assert_eq!(color.map(String::from).as_deref(), Ok("#D8D2C4"));
        for bad in ["D8D2C4", "#D8D2C", "#GGGGGG", "#D8D2C4FF"] {
            assert!(Srgb8::try_from(bad.to_string()).is_err(), "{bad}");
        }
    }
}
