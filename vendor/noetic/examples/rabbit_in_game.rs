//! E1 The rabbit in a game: a meadow seen from above, the built-in rabbit loaded from
//! `assets/rabbit.noetic.ron`, and a player walked with WASD or the arrow keys (Shift
//! runs). Run it with `cargo run -p noetic --example rabbit_in_game`; add `--features
//! debug` and the editor can watch the rabbit through Connect to game (FR-605), and
//! offers the example's `dash` action in its Brain library (IF-06).
use bevy::prelude::*;
use noetic::noetic_core::agent::{Agent, AgentState};
use noetic::noetic_core::world::FeatureKind;
use noetic::prelude::*;

// ==== Config =================================================================

/// Pixels per metre on screen.
const PX_PER_M: f32 = 16.0;
/// A game hour of 30 real seconds, so a whole day passes in 12 minutes.
const SECS_PER_GAME_HOUR: f32 = 30.0;
/// How fast the player walks, and runs with Shift, in m/s.
const WALK_M_S: f32 = 1.5;
const RUN_M_S: f32 = 5.0;
/// How big the rabbit and the player are drawn, in metres.
const BODY_RADIUS_M: f32 = 0.4;
/// How long the `dash` action lasts, and how far it looks for a bush, in s and m.
const DASH_S: f32 = 2.0;
const DASH_REACH_M: f32 = 30.0;

// ---- colours ----------------------------------------------------------------

const FOOD_COLOR: Color = Color::srgb(0.45, 0.75, 0.3);
const WATER_COLOR: Color = Color::srgb(0.25, 0.5, 0.9);
const BURROW_COLOR: Color = Color::srgb(0.55, 0.35, 0.2);
const BUSH_COLOR: Color = Color::srgb(0.15, 0.45, 0.2);
const COVER_COLOR: Color = Color::srgb(0.6, 0.6, 0.3);
const RABBIT_COLOR: Color = Color::srgb(0.85, 0.8, 0.7);
const FLEEING_COLOR: Color = Color::srgb(0.95, 0.3, 0.25);
const PLAYER_COLOR: Color = Color::srgb(0.9, 0.9, 0.2);

// ==== Plugin =================================================================

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(AssetPlugin {
            // the example runs from crates/noetic, the assets live at the workspace root
            file_path: "../../assets".to_string(),
            ..default()
        }))
        .insert_resource(NoeticConfig {
            secs_per_game_hour: SECS_PER_GAME_HOUR,
            ground: Ground::Xy,
            ..default()
        })
        .add_plugins(NoeticPlugin)
        .register_noetic_action("dash", Dash)
        .add_systems(Startup, spawn_meadow)
        .add_systems(Update, (walk_player, draw_meadow, show_rabbit))
        .add_systems(FixedUpdate, move_bodies.after(NoeticSet::Act))
        .run();
}

// ==== Extensions =============================================================

/// A reaction written in Rust: a run for the nearest bush. A species file runs it
/// with `do: Custom("dash")` in its reaction graph.
struct Dash;

impl NoeticAction for Dash {
    fn secs(&self, _agent: &Agent, _view: &dyn WorldView) -> f32 {
        DASH_S
    }

    fn goal(&self, agent: &Agent, view: &dyn WorldView) -> Option<Vec2> {
        view.nearest(FeatureKind::Bush, agent.pos, DASH_REACH_M)
    }
}

// ==== Components =============================================================

/// The text in the corner that shows what the rabbit is doing.
#[derive(Component)]
struct Hud;

// ==== Systems ================================================================

/// A meadow with grass, a pond, a burrow, a bush and tall grass, one rabbit and the
/// player, and a camera that shows it all.
fn spawn_meadow(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scale: 1.0 / PX_PER_M,
            ..OrthographicProjection::default_2d()
        }),
    ));
    let at = |x: f32, y: f32| Transform::from_xyz(x, y, 0.0);
    commands.spawn((Food { radius: 6.0 }, at(10.0, 0.0)));
    commands.spawn((WaterSource { radius: 4.0 }, at(-12.0, 6.0)));
    commands.spawn((Burrow { radius: 0.5 }, at(0.0, -8.0)));
    commands.spawn((Bush { radius: 1.5 }, at(8.0, -10.0)));
    commands.spawn((Cover { radius: 3.0 }, at(-8.0, -8.0)));
    commands.spawn((
        NoeticAgent {
            species: assets.load("rabbit.noetic.ron"),
            seed: None,
            name: Some("Clover".to_string()),
        },
        at(0.0, 0.0),
    ));
    commands.spawn((NoeticPlayer::default(), at(-18.0, -14.0)));
    commands.spawn((
        Hud,
        Text::new(""),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(8.0),
            left: Val::Px(8.0),
            ..default()
        },
    ));
}

/// What a game does with the movement intent: moves the body straight toward the
/// target at the wanted speed. It runs in `FixedUpdate`, so before the rest.
fn move_bodies(time: Res<Time>, mut bodies: Query<(&MoveIntent, &mut Transform)>) {
    for (intent, mut transform) in &mut bodies {
        let Some(target) = intent.0.target else {
            continue;
        };
        let here = transform.translation.truncate();
        let step = (target - here).clamp_length_max(intent.0.speed * time.delta_secs());
        transform.translation += step.extend(0.0);
    }
}

/// Walks the player with WASD or the arrow keys, faster with Shift.
fn walk_player(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut player: Single<&mut Transform, With<NoeticPlayer>>,
) {
    let pressed = |a: KeyCode, b: KeyCode| keys.any_pressed([a, b]);
    let dir = Vec2::new(
        f32::from(pressed(KeyCode::KeyD, KeyCode::ArrowRight))
            - f32::from(pressed(KeyCode::KeyA, KeyCode::ArrowLeft)),
        f32::from(pressed(KeyCode::KeyW, KeyCode::ArrowUp))
            - f32::from(pressed(KeyCode::KeyS, KeyCode::ArrowDown)),
    );
    let speed = if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        RUN_M_S
    } else {
        WALK_M_S
    };
    let step = dir.normalize_or_zero() * speed * time.delta_secs();
    player.translation += step.extend(0.0);
}

/// Draws the places, the player, the rabbit and where it is heading.
fn draw_meadow(
    mut gizmos: Gizmos,
    places: Query<(
        &Transform,
        AnyOf<(&Food, &WaterSource, &Burrow, &Bush, &Cover)>,
    )>,
    player: Single<&Transform, With<NoeticPlayer>>,
    rabbits: Query<(&Transform, &AgentBrainState, &MoveIntent)>,
) {
    for (transform, (food, water, burrow, bush, cover)) in &places {
        let found = [
            food.map(|m| (m.radius, FOOD_COLOR)),
            water.map(|m| (m.radius, WATER_COLOR)),
            burrow.map(|m| (m.radius, BURROW_COLOR)),
            bush.map(|m| (m.radius, BUSH_COLOR)),
            cover.map(|m| (m.radius, COVER_COLOR)),
        ];
        for (radius, color) in found.into_iter().flatten() {
            gizmos.circle_2d(transform.translation.truncate(), radius, color);
        }
    }
    gizmos.circle_2d(player.translation.truncate(), BODY_RADIUS_M, PLAYER_COLOR);
    for (transform, brain, intent) in &rabbits {
        let here = transform.translation.truncate();
        let fleeing = matches!(
            brain.agent.as_ref().map(|a| &a.state),
            Some(AgentState::Reacting { .. })
        );
        let color = if fleeing { FLEEING_COLOR } else { RABBIT_COLOR };
        gizmos.circle_2d(here, BODY_RADIUS_M, color);
        if let Some(target) = intent.0.target {
            gizmos.line_2d(here, target, color.with_alpha(0.4));
        }
    }
}

/// Writes the hour, and what the rabbit does, feels and needs, in the corner.
fn show_rabbit(
    clock: Res<NoeticClock>,
    rabbit: Single<(&NoeticAgent, &AgentBrainState, &MoveIntent)>,
    mut hud: Single<&mut Text, With<Hud>>,
) {
    let (noetic, brain, intent) = *rabbit;
    let name = noetic.name.as_deref().unwrap_or("rabbit");
    hud.0 = match &brain.agent {
        None => format!("hour {:.1}\n{name}: loading", clock.hour),
        Some(agent) => {
            let doing = match &agent.state {
                AgentState::Choosing => "choosing",
                AgentState::Dead => "dead",
                AgentState::InActivity { act, .. } => act,
                AgentState::Reacting { node, .. } => node,
            };
            format!(
                "hour {:.1}  light {:.2}\n{name}: {doing} ({:?})\nfear {:.2}\n{:.2?}\n\n\
                 WASD or arrows walk, Shift runs",
                clock.hour, clock.light, intent.0.gait, agent.fear, agent.needs
            )
        }
    };
}
