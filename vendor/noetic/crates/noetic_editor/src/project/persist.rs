//! The project file (FMT-02, F-103): the species, the test world and its animals,
//! saved whole a moment after every change and when the editor closes, and read back
//! when it starts. A file that does not read leaves a new project and says why.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use noetic::noetic_core::agent::{Agent, id_at};
use noetic::noetic_core::factions::Factions;
use noetic::noetic_core::learning::Learning;
use noetic::noetic_core::model::{Species, Trait};
use noetic::noetic_core::personality::QUIRKS_MAX;
use noetic::noetic_core::relations::Social;
use noetic::noetic_core::world::{
    Clock, Env, Feature, FeatureKind, SimWorld, day_length_min, set_day_length,
};
use ron::ser::PrettyConfig;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{Project, built_in_species};
use crate::i18n::tr;
use crate::shell::ToastRequest;
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// The project file the editor keeps when `NOETIC_PROJECT` names none: in the folder
/// it runs in, which is the game's own when it runs from its `tools/` folder.
const DEFAULT_FILE: &str = "noetic.noetic-project.ron";
/// The variable that names another project file.
const PROJECT_ENV: &str = "NOETIC_PROJECT";
/// The version of the project file this editor writes and reads. Version 2 added what
/// the user set on each animal; a version 1 file reads as before, every field it lacks
/// taking its default.
const PROJECT_SCHEMA: u32 = 3;
/// The built-in species each project schema brought, so an older project gets them
/// once as it loads: the human came with schema 3 (M11).
const ADDED_BY_SCHEMA: [(u32, &str); 1] = [(3, "human")];
/// How long after a change the project is saved, in real seconds (PRC-27).
const AUTOSAVE_DELAY_S: f32 = 2.0;
/// The highest value of a trait.
const TRAIT_MAX: u8 = 100;

// ==== Plugin =================================================================

/// Saves the project a moment after it changes and when the editor closes, and says
/// so if the project of the last session could not be read.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Startup, tell_load_failure)
        .add_systems(Last, autosave);
}

// ==== Errors =================================================================

/// ERR Why a project file could not be read; the editor opens a new project instead
/// (MSG-027).
#[derive(Debug, Error)]
pub(crate) enum LoadError {
    #[error("{0}")]
    Read(#[from] std::io::Error),
    #[error("{0}")]
    Parse(String),
    #[error("schema_version {0} is newer than this editor reads ({PROJECT_SCHEMA})")]
    Newer(u32),
}

// ==== Resources ==============================================================

/// Where the project file is.
#[derive(Resource, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectPath(pub PathBuf);

impl ProjectPath {
    /// The file `NOETIC_PROJECT` names, or `DEFAULT_FILE` in the folder the editor
    /// runs in.
    pub(crate) fn from_env() -> Self {
        let path = std::env::var_os(PROJECT_ENV)
            .map_or_else(|| PathBuf::from(DEFAULT_FILE), PathBuf::from);
        ProjectPath(path)
    }
}

/// The test world read from the project file, for the simulation to start from; none
/// for a new project.
#[derive(Resource, Debug, Default)]
pub(crate) struct StartWorld(pub Option<SimWorld>);

/// Why the project of the last session could not be read, to say it once the editor
/// is up.
#[derive(Resource, Debug, Default)]
struct LoadFailure(Option<String>);

// ==== File ===================================================================

/// FMT-02 The project file: its species, the test world and the animals in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename = "NoeticProject")]
struct ProjectFile {
    schema_version: u32,
    species: BTreeMap<String, Species>,
    world: SavedWorld,
    individuals: Vec<SavedAgent>,
}

/// ENT-09 The test world: its places and its clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedWorld {
    places: Vec<SavedPlace>,
    hour: f32,
    day_length_min: u32,
    /// The factions of the humans (FR-903); none in a file before them.
    #[serde(default)]
    factions: Factions,
}

/// One place of the test world.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPlace {
    kind: FeatureKind,
    pos: [f32; 2],
    radius: f32,
}

/// ENT-08 One animal of the test world: born again from its seed where it stood, then
/// given what the user set on its page (SCR-13): its name, lock, traits and quirks.
/// A file of schema 1 has none of these, and its animals are born as they were.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedAgent {
    species: String,
    seed: u64,
    pos: [f32; 2],
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    traits: Option<BTreeMap<Trait, u8>>,
    #[serde(default)]
    quirks: Option<Vec<String>>,
    /// Its age and what it learned (FR-806); a schema 1 animal has neither and is
    /// born as it was.
    #[serde(default)]
    age_h: Option<f32>,
    #[serde(default)]
    learning: Option<Learning>,
    /// Whom it knows and what it thinks of them (FR-902); none for an animal of a
    /// file before humans.
    #[serde(default)]
    social: Option<Social>,
}

// ==== Systems ================================================================

/// MSG-027 Says that the project of the last session could not be read.
fn tell_load_failure(failure: Res<LoadFailure>, mut toasts: MessageWriter<ToastRequest>) {
    if let Some(reason) = &failure.0 {
        toasts.write(ToastRequest {
            words: tr("MSG-027").replace("{reason}", reason),
            undo: None,
        });
    }
}

/// API-PRJ-012 Saves the project `AUTOSAVE_DELAY_S` after it or its animals last
/// changed, and at once when the editor closes; the project as it opened is not a
/// change. When the file of the last session did not read, the first save moves it
/// aside to `<file>.bak` before writing, so it is never lost. A failed save says why
/// (MSG-026) and is tried again on the next change.
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn autosave(
    time: Res<Time<Real>>,
    project: Res<Project>,
    host: Option<Res<SimHost>>,
    path: Res<ProjectPath>,
    mut failure: ResMut<LoadFailure>,
    mut exits: MessageReader<AppExit>,
    mut toasts: MessageWriter<ToastRequest>,
    mut due: Local<Option<f32>>,
    mut animals: Local<Option<usize>>,
) {
    let Some(host) = host else {
        return;
    };
    let count = host.world.agents.len();
    // the first run only notes where the project starts: opening it changes nothing
    let Some(known) = animals.replace(count) else {
        return;
    };
    if project.is_changed() || count != known {
        *due = Some(AUTOSAVE_DELAY_S);
    }
    let closing = exits.read().next().is_some();
    let ready = match due.as_mut() {
        Some(left) => {
            *left -= time.delta_secs();
            *left <= 0.0
        }
        None => false,
    };
    if !(ready || closing) {
        return;
    }
    *due = None;
    if failure.0.is_some() {
        let backup = backup_path(&path.0);
        if let Err(error) = std::fs::rename(&path.0, &backup)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            toasts.write(ToastRequest {
                words: tr("MSG-026")
                    .replace("{file}", &path.0.display().to_string())
                    .replace("{reason}", &error.to_string()),
                undo: None,
            });
            return;
        }
        failure.0 = None;
    }
    if let Err(error) = save_project(&project, &host.world, &path.0) {
        toasts.write(ToastRequest {
            words: tr("MSG-026")
                .replace("{file}", &path.0.display().to_string())
                .replace("{reason}", &error.to_string()),
            undo: None,
        });
    }
}

// ==== Helpers ================================================================

/// API-PRJ-009 The project in `path` and the test world to start from, or a new
/// project when there is no file yet. A file that does not read gives a new project
/// too, with the reason to say.
pub(crate) fn load_or_new(path: &Path) -> (Project, StartWorld, Option<String>) {
    if !path.exists() {
        return (Project::new(), StartWorld(None), None);
    }
    match load_project(path) {
        Ok((project, world)) => (project, StartWorld(Some(world)), None),
        Err(error) => {
            warn!("the project {} does not read: {error}", path.display());
            (Project::new(), StartWorld(None), Some(error.to_string()))
        }
    }
}

/// Keeps the reason a project did not read, for the toast at start.
pub(crate) fn remember_failure(app: &mut App, reason: Option<String>) {
    app.insert_resource(LoadFailure(reason));
}

/// Gives a newborn `agent` what the user set on it, as `saved` keeps it: its name,
/// lock, traits within 0–100 and at most `QUIRKS_MAX` quirks, so a file edited by hand
/// cannot bring in an animal the editor could not make.
fn restore(agent: &mut Agent, saved: &SavedAgent) {
    agent.name.clone_from(&saved.name);
    agent.locked = saved.locked;
    for (&t, &value) in saved.traits.iter().flatten() {
        agent.traits[t] = value.min(TRAIT_MAX);
    }
    if let Some(quirks) = &saved.quirks {
        agent.quirks = quirks.iter().take(QUIRKS_MAX).cloned().collect();
    }
    if let Some(age_h) = saved.age_h.filter(|age_h| age_h.is_finite()) {
        agent.age_h = age_h.max(0.0);
    }
    if let Some(learning) = &saved.learning {
        agent.learning.clone_from(learning);
    }
    if let Some(social) = &saved.social {
        agent.social.clone_from(social);
    }
}

/// Adds to the species of a project saved with schema `from` the built-in species
/// later schemas brought, unless it has one of that name already.
fn add_newer_built_ins(species: &mut BTreeMap<String, Species>, from: u32) {
    let built_in = built_in_species();
    for (schema, name) in ADDED_BY_SCHEMA {
        if from < schema
            && !species.contains_key(name)
            && let Some(model) = built_in.get(name)
        {
            species.insert(name.to_string(), model.clone());
        }
    }
}

/// Where a project file that did not read is kept: beside it, with `.bak` added.
fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    PathBuf::from(name)
}

/// API-PRJ-008 Writes `project` and the animals of `world` to `path`, whole or not at
/// all.
pub(crate) fn save_project(
    project: &Project,
    world: &SimWorld,
    path: &Path,
) -> std::io::Result<()> {
    let file = ProjectFile {
        schema_version: PROJECT_SCHEMA,
        species: project.species.clone(),
        world: SavedWorld {
            places: project
                .world_layout
                .iter()
                .map(|place| SavedPlace {
                    kind: place.kind,
                    pos: place.pos.to_array(),
                    radius: place.radius,
                })
                .collect(),
            hour: world.env.clock.hour,
            // a day of a few dozen minutes, so the round to u32 is exact
            day_length_min: day_length_min(&world.env.clock).round() as u32,
            factions: world.env.factions.clone(),
        },
        individuals: world
            .agents
            .iter()
            .map(|agent| SavedAgent {
                species: agent.species.clone(),
                seed: agent.seed,
                pos: agent.pos.to_array(),
                name: agent.name.clone(),
                locked: agent.locked,
                traits: Some(Trait::ALL.iter().map(|&t| (t, agent.traits[t])).collect()),
                quirks: Some(agent.quirks.clone()),
                age_h: Some(agent.age_h),
                learning: Some(agent.learning.clone()),
                social: Some(agent.social.clone()),
            })
            .collect(),
    };
    let text = ron::ser::to_string_pretty(&file, PrettyConfig::default())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    save_whole(path, &text)
}

/// API-PRJ-009 The project in `path` and its test world, its animals born again from
/// their seeds where they stood; an animal of a species the project lacks is left
/// out.
fn load_project(path: &Path) -> Result<(Project, SimWorld), LoadError> {
    let text = std::fs::read_to_string(path)?;
    let file: ProjectFile =
        ron::from_str(&text).map_err(|error| LoadError::Parse(error.to_string()))?;
    if file.schema_version > PROJECT_SCHEMA {
        return Err(LoadError::Newer(file.schema_version));
    }
    let mut file = file;
    add_newer_built_ins(&mut file.species, file.schema_version);
    let layout: Vec<Feature> = file
        .world
        .places
        .iter()
        .map(|place| Feature {
            kind: place.kind,
            pos: Vec2::from_array(place.pos),
            radius: place.radius,
        })
        .collect();
    let mut agents: Vec<Agent> = file
        .individuals
        .iter()
        .filter_map(|saved| Some((saved, file.species.get(&saved.species)?)))
        .enumerate()
        .map(|(index, (saved, species))| {
            let mut agent = Agent::spawn(
                id_at(index),
                &saved.species,
                species,
                saved.seed,
                Vec2::from_array(saved.pos),
            );
            restore(&mut agent, saved);
            agent
        })
        .collect();
    // relations and factions name the animals by id, their place in the file; with
    // one left out the ids move, so the circles start again rather than point astray
    let mut factions = file.world.factions.clone();
    if agents.len() != file.individuals.len() {
        factions = Factions::default();
        for agent in &mut agents {
            agent.social = Social::default();
        }
    }
    let mut clock = Clock {
        hour: file.world.hour,
        secs_per_game_hour: 0.0,
    };
    set_day_length(&mut clock, file.world.day_length_min);
    let world = SimWorld {
        env: Env {
            features: layout.clone(),
            factions,
            ..Env::new(clock)
        },
        agents,
        species: file.species.clone(),
    };
    let project = Project {
        species: file.species,
        world_layout: layout,
    };
    Ok((project, world))
}

/// API-IO-007 step 1, PRC-27 Writes `text` to `path` whole or not at all: to a file
/// beside it first, then renamed over it, so a failed write never leaves half a file.
pub(crate) fn save_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(".part");
    std::fs::write(&beside, text)?;
    std::fs::rename(&beside, path)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use noetic::noetic_core::learning::Learned;

    use crate::sim_host::world_from;

    /// A folder of its own for the test `name`, emptied first.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(error) = std::fs::create_dir_all(&dir) {
            panic!("the test folder is made: {error}");
        }
        dir
    }

    // ---- save_whole ---------------------------------------------------------

    /// UT-142 A saved file holds the whole text and nothing is left beside it.
    #[test]
    fn a_saved_file_is_whole_and_leaves_nothing_beside() {
        let dir = folder("noetic_ut_142");
        let path = dir.join("rabbit.noetic.ron");
        let saved = save_whole(&path, "first").and_then(|()| save_whole(&path, "second"));
        assert!(saved.is_ok(), "{saved:?}");
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            Some("second")
        );
        let files = std::fs::read_dir(&dir).map(Iterator::count).ok();
        assert_eq!(files, Some(1));
    }

    // ---- add_newer_built_ins ------------------------------------------------

    /// UT-238 A project of schema 2 gets the human as it loads, one of schema 3 does
    /// not, and a species of that name the user made is kept.
    #[test]
    fn an_older_project_gets_the_newer_built_ins() {
        let mut old = BTreeMap::new();
        add_newer_built_ins(&mut old, 2);
        assert!(old.contains_key("human"));
        let mut current = BTreeMap::new();
        add_newer_built_ins(&mut current, 3);
        assert!(current.is_empty());
        let mut own = BTreeMap::from([("human".to_string(), Species::default())]);
        add_newer_built_ins(&mut own, 2);
        assert_eq!(own.get("human"), Some(&Species::default()));
    }

    // ---- save_project and load_project --------------------------------------

    /// UT-145 A saved project reads back with its species, its places, its clock and
    /// its animals, each born again the same from its seed where it stood.
    #[test]
    fn a_saved_project_reads_back_the_same() {
        let dir = folder("noetic_ut_145");
        let path = dir.join("test.noetic-project.ron");
        let project = Project::new();
        let mut world = world_from(&project);
        world.env.clock.hour = 15.5;
        set_day_length(&mut world.env.clock, 5);
        if let Some(first) = world.agents.first_mut() {
            first.pos = Vec2::new(12.0, -3.0);
        }
        assert!(save_project(&project, &world, &path).is_ok());
        let Ok((read, read_world)) = load_project(&path) else {
            panic!("the saved project reads");
        };
        assert_eq!(read, project);
        assert_eq!(read_world.env.clock, world.env.clock);
        let born = |w: &SimWorld| {
            w.agents
                .iter()
                .map(|a| (a.species.clone(), a.seed, a.pos, a.traits))
                .collect::<Vec<_>>()
        };
        assert_eq!(born(&read_world), born(&world));
    }

    /// UT-146 A file that is not a project, and one from a newer editor, do not read,
    /// and the editor opens a new project with the reason.
    #[test]
    fn an_unreadable_project_gives_a_new_one() {
        let dir = folder("noetic_ut_146");
        let path = dir.join("bad.noetic-project.ron");
        assert!(std::fs::write(&path, "hello").is_ok());
        let (project, start, reason) = load_or_new(&path);
        assert_eq!(project, Project::new());
        assert!(start.0.is_none());
        assert!(reason.is_some());
        let newer = format!(
            "NoeticProject(schema_version: {}, species: {{}}, world: (places: [], hour: 8.0, day_length_min: 20), individuals: [])",
            PROJECT_SCHEMA + 1
        );
        assert!(std::fs::write(&path, newer).is_ok());
        assert!(matches!(load_project(&path), Err(LoadError::Newer(_))));
    }

    /// UT-182 An animal keeps what the user set on it through a save and a load: its
    /// name, lock, traits and quirks, its age and what it learned (FR-806), and whom
    /// it knows (FR-902).
    #[test]
    fn a_saved_animal_keeps_what_the_user_set() {
        let dir = folder("noetic_ut_182");
        let path = dir.join("test.noetic-project.ron");
        let project = Project::new();
        let mut world = world_from(&project);
        let Some(first) = world.agents.first_mut() else {
            panic!("the new project has animals");
        };
        first.name = Some("Pipoca".to_string());
        first.locked = true;
        first.traits[Trait::Fear] = 3;
        first.quirks = vec!["chews slowly".to_string()];
        first.age_h = 30.0;
        first.social.player.hostility = 12.0;
        first
            .learning
            .shifts
            .insert(Learned::Reaction("flee".into()), 0.25);
        let edited = first.clone();
        assert!(save_project(&project, &world, &path).is_ok());
        let Ok((_, read)) = load_project(&path) else {
            panic!("the saved project reads");
        };
        let Some(back) = read.agents.first() else {
            panic!("the animal is read back");
        };
        let kept = (&back.name, back.locked, back.traits, &back.quirks);
        assert_eq!(kept, (&edited.name, true, edited.traits, &edited.quirks));
        assert_eq!((back.age_h, &back.learning), (30.0, &edited.learning));
        assert_eq!(back.social, edited.social);
    }

    /// UT-190 An animal of a schema 1 file, with none of what the user sets, is born as
    /// it was; one edited by hand past the limits comes in within them.
    #[test]
    fn a_saved_animal_comes_back_within_the_limits() {
        let old: Result<SavedAgent, _> =
            ron::from_str("(species: \"rabbit\", seed: 3, pos: (1.0, 2.0))");
        let Ok(old) = old else {
            panic!("a schema 1 animal reads: {old:?}");
        };
        let mut agent = Agent::new("rabbit", 3, Vec2::ZERO);
        let born = agent.clone();
        restore(&mut agent, &old);
        assert_eq!(agent, born);
        let wild = SavedAgent {
            traits: Some(BTreeMap::from([(Trait::Fear, 250)])),
            quirks: Some((0..QUIRKS_MAX + 3).map(|n| n.to_string()).collect()),
            ..old
        };
        restore(&mut agent, &wild);
        assert_eq!(agent.traits[Trait::Fear], TRAIT_MAX);
        assert_eq!(agent.quirks.len(), QUIRKS_MAX);
    }
}
