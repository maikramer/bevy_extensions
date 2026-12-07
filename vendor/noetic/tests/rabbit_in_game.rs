//! TST-04 The M2 milestone, headless: a Bevy app loads `rabbit.noetic.ron` through
//! `NoeticPlugin`, moves the body where the movement intent says like a game would,
//! and the rabbit grazes, drinks, rests and flees from a player.
use std::collections::BTreeSet;
use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use noetic::noetic_core::agent::AgentState;
use noetic::prelude::*;

// ==== Config =================================================================

/// Bevy's default fixed rate, one fixed step per update in this test.
const FIXED_HZ: f64 = 64.0;
/// A game hour of ten real seconds, so the needs rise fast enough to see them all.
const SECS_PER_GAME_HOUR: f32 = 10.0;
/// Real seconds simulated: about three game days.
const RUN_SECS: f64 = 720.0;
/// Where the player walks back and forth, and how far either way, in metres.
const PLAYER_PATH: (Vec2, f32) = (Vec2::new(0.0, 15.0), 25.0);
/// How fast the player walks, in m/s.
const PLAYER_SPEED: f32 = 1.5;
/// When the player first comes out, in real seconds, so the rabbit lives calmly first.
const PLAYER_FROM_S: f32 = 300.0;

// ==== Tests ==================================================================

/// UT-102 The rabbit loaded from its file grazes, drinks, rests and flees.
#[test]
fn the_rabbit_grazes_drinks_rests_and_flees() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: "../../assets".to_string(),
            ..default()
        },
        TransformPlugin,
        NoeticPlugin,
    ))
    .insert_resource(NoeticConfig {
        secs_per_game_hour: SECS_PER_GAME_HOUR,
        ..default()
    })
    .insert_resource(Time::<Fixed>::from_hz(FIXED_HZ))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
        1.0 / FIXED_HZ,
    )))
    .add_systems(Startup, spawn_meadow)
    .add_systems(
        FixedUpdate,
        (move_bodies, walk_player).after(NoeticSet::Act),
    );

    let mut seen = BTreeSet::new();
    let steps = (RUN_SECS * FIXED_HZ) as usize;
    for _ in 0..steps {
        app.update();
        let mut brains = app.world_mut().query::<&AgentBrainState>();
        for brain in brains.iter(app.world()) {
            match brain.agent.as_ref().map(|a| &a.state) {
                Some(AgentState::InActivity { act, .. }) => seen.insert(act.clone()),
                Some(AgentState::Reacting { node, .. }) => seen.insert(node.clone()),
                _ => false,
            };
        }
    }
    for done in ["graze", "drink", "rest", "flee"] {
        assert!(seen.contains(done), "the rabbit never did {done}: {seen:?}");
    }
}

// ==== Helpers ================================================================

/// A meadow with grass, a pond and a burrow, one rabbit, and a player out of sight.
fn spawn_meadow(mut commands: Commands, assets: Res<AssetServer>) {
    let at = |x: f32, z: f32| Transform::from_xyz(x, 0.0, z);
    commands.spawn((Food { radius: 6.0 }, at(10.0, 0.0)));
    commands.spawn((WaterSource { radius: 4.0 }, at(-12.0, 6.0)));
    commands.spawn((Burrow { radius: 0.5 }, at(0.0, -8.0)));
    commands.spawn((
        NoeticAgent {
            species: assets.load("rabbit.noetic.ron"),
            seed: Some(7),
            name: Some("Clover".to_string()),
        },
        at(0.0, 0.0),
    ));
    commands.spawn((NoeticPlayer::default(), at(500.0, 500.0)));
}

/// What a game does with the movement intent: moves the body straight toward the
/// target at the wanted speed.
fn move_bodies(time: Res<Time>, mut bodies: Query<(&MoveIntent, &mut Transform)>) {
    for (intent, mut transform) in &mut bodies {
        let Some(target) = intent.0.target else {
            continue;
        };
        let here = Ground::Xz.to_ground(transform.translation);
        let step = (target - here).clamp_length_max(intent.0.speed * time.delta_secs());
        transform.translation = Ground::Xz.to_world(here + step, 0.0);
    }
}

/// Once the rabbit has lived a while, the player walks back and forth near it.
fn walk_player(time: Res<Time>, mut players: Query<&mut Transform, With<NoeticPlayer>>) {
    let secs = time.elapsed_secs();
    if secs < PLAYER_FROM_S {
        return;
    }
    let (centre, reach) = PLAYER_PATH;
    let swing = ((secs - PLAYER_FROM_S) * PLAYER_SPEED / reach).sin() * reach;
    for mut transform in &mut players {
        transform.translation = Ground::Xz.to_world(centre + Vec2::X * swing, 0.0);
    }
}
