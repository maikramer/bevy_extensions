//! The personality each animal is born with, drawn from its seed around the mean of
//! its species (ALG-09), and the presets that give an animal a ready-made one (MOD-011).
use crate::agent::TraitMap;
use crate::model::{PersonalityBase, Trait};
use crate::rng::Rng;

// ==== Config =================================================================

/// The mean of a trait the species leaves out (ALG-09).
const DEFAULT_TRAIT_MEAN: u8 = 50;
/// The highest value of a trait.
const TRAIT_MAX: f32 = 100.0;
/// The most quirks one animal is born with.
const MAX_QUIRKS: u32 = 2;
/// The most quirks one animal carries (API-IND-006).
pub const QUIRKS_MAX: usize = 5;
/// The built-in presets, from the prototype: a name and the value of each trait, in
/// the order of `Trait::ALL` (fear, curiosity, sociable, appetite, energy, stubborn,
/// aggressive).
const BUILT_IN_PRESETS: [(&str, [u8; 7]); 6] = [
    ("balanced", [50, 50, 50, 50, 50, 40, 30]),
    ("shy", [82, 30, 35, 45, 50, 25, 15]),
    ("curious", [40, 82, 55, 50, 70, 30, 20]),
    ("aggressive", [30, 45, 40, 60, 70, 70, 80]),
    ("lazy", [50, 25, 50, 70, 20, 45, 20]),
    ("tight_flock", [60, 40, 88, 55, 55, 25, 15]),
];

// ==== Presets ================================================================

/// A ready-made personality (FR-402): its name, which the editor shows through its
/// table, and the traits it gives an animal.
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub name: &'static str,
    pub traits: TraitMap,
}

/// The presets Noetic ships with, in the order the editor offers them.
pub fn built_in_presets() -> Vec<Preset> {
    BUILT_IN_PRESETS
        .iter()
        .map(|&(name, values)| {
            let mut traits = TraitMap::default();
            for (t, value) in Trait::ALL.into_iter().zip(values) {
                traits[t] = value;
            }
            Preset { name, traits }
        })
        .collect()
}

// ==== Systems ================================================================

/// API-IND-001 The traits of an animal born from `seed` (ALG-09): each trait in a
/// fixed order, its species mean plus up to its variation either way, rounded and
/// kept within 0–100; then one or two quirks from the species pool, none twice and
/// none from an empty pool. The same seed always gives the same animal.
pub fn generate_personality(
    personality: &PersonalityBase,
    quirk_pool: &[String],
    seed: u64,
) -> (TraitMap, Vec<String>) {
    let mut rng = Rng::seed(seed);
    let mut traits = TraitMap::default();
    let draw = |t: Trait, rng: &mut Rng, traits: &mut TraitMap| {
        let mean = personality
            .base
            .get(&t)
            .copied()
            .unwrap_or(DEFAULT_TRAIT_MEAN);
        let spread = personality.variation.get(&t).copied().unwrap_or(0);
        let value = f32::from(mean) + f32::from(spread) * (2.0 * rng.unit() - 1.0);
        // within 0–100 after the clamp, so the cast never truncates
        traits[t] = value.round().clamp(0.0, TRAIT_MAX) as u8;
    };
    for t in Trait::ALL.into_iter().filter(|&t| t != Trait::Resolve) {
        draw(t, &mut rng, &mut traits);
    }
    let mut pool: Vec<&String> = quirk_pool.iter().collect();
    let count = if pool.is_empty() {
        0
    } else {
        1 + rng.below(MAX_QUIRKS)
    };
    let mut quirks = Vec::new();
    for _ in 0..count {
        if pool.is_empty() {
            break;
        }
        let len = u32::try_from(pool.len()).unwrap_or(u32::MAX);
        let index = rng.below(len) as usize;
        quirks.push(pool.remove(index.min(pool.len() - 1)).clone());
    }
    // drawn last, so a species of v1 draws the same traits and quirks as before
    draw(Trait::Resolve, &mut rng, &mut traits);
    (traits, quirks)
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A personality of `mean` ± `spread` on every trait.
    fn even(mean: u8, spread: u8) -> PersonalityBase {
        PersonalityBase {
            base: Trait::ALL.iter().map(|&t| (t, mean)).collect(),
            variation: Trait::ALL.iter().map(|&t| (t, spread)).collect(),
        }
    }

    // ---- generate_personality -----------------------------------------------

    /// UT-019 The same seed gives the same animal twice.
    #[test]
    fn the_same_seed_gives_the_same_animal() {
        let quirks = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let first = generate_personality(&even(50, 30), &quirks, 7);
        assert_eq!(first, generate_personality(&even(50, 30), &quirks, 7));
        assert!((1..=2).contains(&first.1.len()));
    }

    /// UT-020 A mean near the top with a wide spread never passes 100.
    #[test]
    fn traits_never_pass_100() {
        for seed in 0..200 {
            let (traits, _) = generate_personality(&even(95, 20), &[], seed);
            assert!(traits.values().all(|&v| v <= 100), "seed {seed}");
        }
    }

    /// UT-096 A trait the species leaves out is born at 50, and an empty pool gives
    /// no quirk.
    #[test]
    fn a_missing_trait_is_average_and_no_pool_no_quirk() {
        let personality = PersonalityBase {
            base: BTreeMap::new(),
            variation: BTreeMap::new(),
        };
        let (traits, quirks) = generate_personality(&personality, &[], 1);
        assert!(traits.values().all(|&v| v == DEFAULT_TRAIT_MEAN));
        assert!(quirks.is_empty());
    }

    // ---- built_in_presets ---------------------------------------------------

    /// UT-179 The six built-in presets each set every trait, and the shy one is the
    /// most fearful.
    #[test]
    fn the_built_in_presets_set_every_trait() {
        let presets = built_in_presets();
        assert_eq!(presets.len(), 6);
        let names: Vec<_> = presets.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "balanced",
                "shy",
                "curious",
                "aggressive",
                "lazy",
                "tight_flock"
            ]
        );
        let most_fearful = presets.iter().max_by_key(|p| p.traits[Trait::Fear]);
        assert_eq!(most_fearful.map(|p| p.name), Some("shy"));
        let aggressive = presets.iter().find(|p| p.name == "aggressive");
        assert_eq!(aggressive.map(|p| p.traits[Trait::Aggro]), Some(80));
    }
}
