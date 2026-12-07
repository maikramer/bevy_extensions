//! MOD-041 The project the editor works on (RES-04, TYP-21): its species, starting
//! with the built-in rabbit, deer, bird and boar, and the layout of the test world
//! (ENT-09), read from the project file at start and saved after every change (F-103).
use std::collections::BTreeMap;

use bevy::prelude::*;
use noetic::noetic_core::io::read_species;
use noetic::noetic_core::model::Species;
use noetic::noetic_core::world::{Feature, FeatureKind};

mod history;
mod persist;

pub(crate) use history::{Command, EditorCommand, UndoToken};
pub(crate) use persist::{StartWorld, save_whole};

// ==== Config =================================================================

/// The built-in species a new project starts with: the rabbit, alone, the deer, a
/// herd, the bird, a flock, the boar, a band that fights, and the human, who knows
/// the others it met (M11).
const BUILT_IN_RON: [&str; 5] = [
    include_str!("../../../assets/rabbit.noetic.ron"),
    include_str!("../../../assets/deer.noetic.ron"),
    include_str!("../../../assets/bird.noetic.ron"),
    include_str!("../../../assets/boar.noetic.ron"),
    include_str!("../../../assets/human.noetic.ron"),
];
/// The size of the test world, in metres, centred on the origin.
pub(crate) const WORLD_SIZE_M: Vec2 = Vec2::new(240.0, 150.0);
/// The places of the default test world: what, where (metres) and how big.
const DEFAULT_PLACES: [(FeatureKind, [f32; 2], f32); 11] = [
    (FeatureKind::Food, [30.0, 10.0], 12.0),
    (FeatureKind::Food, [-50.0, -30.0], 10.0),
    (FeatureKind::Water, [-30.0, 30.0], 8.0),
    (FeatureKind::Water, [70.0, 45.0], 6.0),
    (FeatureKind::Burrow, [0.0, -10.0], 1.5),
    (FeatureKind::Burrow, [60.0, -40.0], 1.5),
    (FeatureKind::Bush, [15.0, -25.0], 4.0),
    (FeatureKind::Tree, [80.0, 20.0], 3.0),
    (FeatureKind::Mud, [95.0, -15.0], 6.0),
    (FeatureKind::Cover, [-80.0, -45.0], 15.0),
    (FeatureKind::Home, [-40.0, 0.0], 2.0),
];

// ==== Plugin =================================================================

/// Starts the editor on the project of the last session, or on a new one, with its
/// undo history and its autosave.
pub(super) fn plugin(app: &mut App) {
    let path = persist::ProjectPath::from_env();
    let (project, start, failure) = persist::load_or_new(&path.0);
    persist::remember_failure(app, failure);
    app.add_plugins((history::plugin, persist::plugin))
        .insert_resource(project)
        .insert_resource(start)
        .insert_resource(path)
        .init_resource::<Selection>();
}

// ==== Resources ==============================================================

/// RES-04 What the editor saves: the species by name and the test world.
#[derive(Resource, Debug, Clone, PartialEq)]
pub(crate) struct Project {
    pub species: BTreeMap<String, Species>,
    pub world_layout: Vec<Feature>,
}

impl Project {
    /// A new project: the built-in species in the default test world. A built-in file
    /// that does not read leaves the project without it, with the reason in the log
    /// (NFR-12).
    pub(crate) fn new() -> Self {
        Project {
            species: built_in_species(),
            world_layout: default_layout(),
        }
    }
}

/// The built-in species by name, read from their files; one that does not read is
/// logged and left out.
pub(crate) fn built_in_species() -> BTreeMap<String, Species> {
    let mut species = BTreeMap::new();
    for text in BUILT_IN_RON {
        match read_species(text) {
            Ok((built_in, _)) => {
                species.insert(built_in.species.clone(), built_in);
            }
            Err(error) => error!("a built-in species does not read: {error}"),
        }
    }
    species
}

/// RES-07 What the user has selected: an animal of the simulation, by its index.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Selection {
    pub agent: Option<usize>,
}

// ==== Helpers ================================================================

/// The places of the default test world.
pub(crate) fn default_layout() -> Vec<Feature> {
    DEFAULT_PLACES
        .iter()
        .map(|&(kind, [x, y], radius)| Feature {
            kind,
            pos: Vec2::new(x, y),
            radius,
        })
        .collect()
}

/// API-BRN-026 step 1, API-IO-005 step 2 `base`, or `base (2)`, `base (3)`…
/// whichever is not taken.
pub(crate) fn unique_name<'a>(
    base: &str,
    taken: impl IntoIterator<Item = &'a String> + Clone,
) -> String {
    let free = |name: &str| !taken.clone().into_iter().any(|other| other == name);
    if free(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} ({n})"))
        .find(|name| free(name))
        .unwrap_or_default()
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- unique_name --------------------------------------------------------

    /// UT-133 A new activity's name never clashes: the next free number is added.
    #[test]
    fn a_new_name_never_clashes() {
        let taken = ["New activity".to_string(), "New activity (2)".to_string()];
        assert_eq!(unique_name("New activity", &taken), "New activity (3)");
        assert_eq!(unique_name("Dig", &taken), "Dig");
    }
}
