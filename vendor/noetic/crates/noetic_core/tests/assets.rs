//! The built-in species files of `assets/` read and validate cleanly, so a game that
//! loads them never sees a warning.
use noetic_core::io::{export_species, read_species};
use noetic_core::model::{Curve, GroupKind, LocomotionKind, Trait};

// ==== Tests ==================================================================

/// UT-095 The built-in rabbit reads with no error and no warning.
#[test]
fn the_built_in_rabbit_reads_cleanly() {
    let text = include_str!("../../../assets/rabbit.noetic.ron");
    let read = read_species(text);
    assert!(
        matches!(&read, Ok((species, warnings)) if species.species == "rabbit" && warnings.is_empty()),
        "{read:?}"
    );
}

/// UT-158 The built-in deer reads with no error and no warning, as a herd that follows
/// its leader.
#[test]
fn the_built_in_deer_reads_cleanly_as_a_herd() {
    let text = include_str!("../../../assets/deer.noetic.ron");
    let read = read_species(text);
    assert!(
        matches!(&read, Ok((species, warnings)) if species.species == "deer"
            && species.group == GroupKind::Group { leader: true }
            && warnings.is_empty()),
        "{read:?}"
    );
}

/// UT-164 The built-in bird reads with no error and no warning, as a flock that flies.
#[test]
fn the_built_in_bird_reads_cleanly_as_a_flock() {
    let text = include_str!("../../../assets/bird.noetic.ron");
    let read = read_species(text);
    assert!(
        matches!(&read, Ok((species, warnings)) if species.species == "bird"
            && species.group == GroupKind::Flock
            && species.locomotion.kind == LocomotionKind::Bird
            && warnings.is_empty()),
        "{read:?}"
    );
}

/// UT-173 The built-in boar reads with no error and no warning, as a band that follows
/// its leader and can fight.
#[test]
fn the_built_in_boar_reads_cleanly_as_a_fighting_band() {
    let text = include_str!("../../../assets/boar.noetic.ron");
    let read = read_species(text);
    assert!(
        matches!(&read, Ok((species, warnings)) if species.species == "boar"
            && species.group == GroupKind::Group { leader: true }
            && species.activities.contains_key("fight")
            && warnings.is_empty()),
        "{read:?}"
    );
}

/// UT-206 A species file names the game's extensions (a sensor, a condition on an
/// option and a custom curve), reads them without a warning and exports them back.
#[test]
fn a_species_file_names_the_game_extensions() {
    let text = include_str!("../../../assets/rabbit.noetic.ron")
        .replacen(
            "    brain: Brain(",
            "    sensors: [\"tremor\"],
    brain: Brain(",
            1,
        )
        .replacen(
            "\"wander\"],",
            "\"wander\"],
            when: {\"dig\": \"bored\"},",
            1,
        )
        .replacen(
            "need: Boredom, curve: Linear",
            "need: Boredom, curve: Custom(\"burrow\")",
            1,
        );
    let Ok((species, warnings)) = read_species(&text) else {
        panic!("the file with extensions reads");
    };
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(species.sensors, ["tremor"]);
    assert_eq!(
        species.brain.choose.when.get("dig").map(String::as_str),
        Some("bored")
    );
    assert_eq!(
        species.activities.get("dig").map(|dig| &dig.curve),
        Some(&Curve::Custom("burrow".into()))
    );
    let exported = export_species(&species).expect("the species exports");
    assert_eq!(read_species(&exported).map(|(again, _)| again), Ok(species));
}

/// UT-229 The built-in human reads with no error and no warning, as a social species
/// whose resolve varies.
#[test]
fn the_built_in_human_reads_cleanly_as_a_social_species() {
    let text = include_str!("../../../assets/human.noetic.ron");
    let read = read_species(text);
    assert!(
        matches!(&read, Ok((species, warnings)) if species.species == "human"
            && species.social.is_some()
            && species.personality.variation.contains_key(&Trait::Resolve)
            && warnings.is_empty()),
        "{read:?}"
    );
}
