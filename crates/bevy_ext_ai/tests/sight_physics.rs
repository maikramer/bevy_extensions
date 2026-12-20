//! Visão com física real: o raio nasce DENTRO do corpo da criatura.

use std::time::Duration;

use avian3d::prelude::*;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy_ext_ai::{AiPlugin, EnemyCreature, EnemyState};
use bevy_ext_core::Player;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::mesh::MeshPlugin,
        TransformPlugin,
        PhysicsPlugins::default(),
        AiPlugin,
    ));
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(16)));
    // O avian cria os recursos de diagnóstico no `finish` dos plugins.
    app.finish();
    app.cleanup();
    app
}

/// Uma criatura com cápsula própria (filha, como as do jogo) e o herói à
/// frente, sem nada no meio: tem de o ver. Antes o raio batia no próprio
/// colisor (distância 0) e ela ficava cega.
#[test]
fn a_creature_with_its_own_body_collider_still_sees_the_hero() {
    let mut app = app();
    app.world_mut().spawn((
        Player::default(),
        Transform::from_xyz(0.0, 0.0, 8.0),
        RigidBody::Kinematic,
        Collider::capsule(0.35, 1.1),
    ));
    let enemy = app
        .world_mut()
        .spawn((EnemyCreature::default(), Transform::from_xyz(0.0, 0.0, 0.0)))
        .with_children(|body| {
            body.spawn((
                Transform::from_xyz(0.0, 0.9, 0.0),
                RigidBody::Kinematic,
                Collider::capsule(0.4, 1.2),
            ));
        })
        .id();
    let mut seen = false;
    for _ in 0..90 {
        app.update();
        let state = app.world().get::<EnemyCreature>(enemy).unwrap().state;
        if matches!(state, EnemyState::Alert | EnemyState::Chase) {
            seen = true;
            break;
        }
    }
    assert!(seen, "a criatura nunca viu o herói a 8 m, à frente dela");
}
