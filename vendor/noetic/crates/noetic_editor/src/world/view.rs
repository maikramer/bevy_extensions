//! MOD-061 What the world map draws (API-WLD-015): the ground, the places in their
//! map colours, every animal as a dot in the colour of its species, red while it
//! reacts to danger, a ring around the one selected, and the test player. Animals and
//! small places keep a size you can see at any zoom.
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use noetic::noetic_core::agent::AgentState;
use noetic::noetic_core::world::{Feature, FeatureKind, StimulusKind};

use super::camera::{WORLD_LAYER, WorldCamera};
use crate::app::Area;
use crate::project::{Selection, WORLD_SIZE_M};
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// The colours of the map, from the prototype.
const GROUND_COLOR: Color = Color::srgb_u8(0x43, 0x55, 0x3A);
const DANGER_COLOR: Color = Color::srgb_u8(0xD9, 0x53, 0x4F);
const PLAYER_COLOR: Color = Color::srgb_u8(0xEC, 0xE8, 0xDD);
const SELECTED_COLOR: Color = Color::WHITE;
/// How faint the player is drawn while it hides in tall grass.
const HIDDEN_ALPHA: f32 = 0.55;
/// How big an animal is drawn, and the smallest a place is drawn, in logical pixels.
const AGENT_DOT_PX: f32 = 5.0;
const PLAYER_PX: f32 = 7.0;
/// How much wider than its dot the ring of the selected animal is.
const RING_SCALE: f32 = 1.8;
const PLACE_MIN_PX: f32 = 3.0;
/// The depth of each layer of the map: the ground under the places under the animals.
const GROUND_Z: f32 = 0.0;
const PLACE_Z: f32 = 1.0;
const AGENT_Z: f32 = 2.0;
const RING_Z: f32 = 1.9;
const PLAYER_Z: f32 = 3.0;

// ==== Plugin =================================================================

/// Draws the map while the World area is shown.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Startup, make_paint)
        .add_systems(OnEnter(Area::World), spawn_map)
        .add_systems(
            Update,
            (
                sync_places,
                sync_agent_dots,
                sync_selection_ring,
                sync_player,
                size_marks,
            )
                .chain()
                .run_if(in_state(Area::World)),
        );
}

// ==== Components =============================================================

/// A place drawn on the map, `radius` metres wide.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct PlaceMark {
    radius: f32,
}

/// The ring around the selected animal.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SelectionRing;

/// The test player.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct PlayerMark;

/// The animal at `index` in the simulation, drawn as a dot in `normal`, its species'
/// colour.
#[derive(Component, Debug, Clone, PartialEq)]
struct AgentDot {
    index: usize,
    normal: Handle<ColorMaterial>,
}

// ==== Resources ==============================================================

/// The shapes and colours the map draws with, made once.
#[derive(Resource, Debug, Clone)]
struct Paint {
    circle: Handle<Mesh>,
    square: Handle<Mesh>,
    ground: Handle<ColorMaterial>,
    danger: Handle<ColorMaterial>,
    player: Handle<ColorMaterial>,
    hidden_player: Handle<ColorMaterial>,
    selected: Handle<ColorMaterial>,
    places: Vec<(FeatureKind, Handle<ColorMaterial>)>,
}

// ==== Systems ================================================================

/// Makes the shapes and colours of the map.
fn make_paint(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    let places = [
        FeatureKind::Water,
        FeatureKind::Food,
        FeatureKind::Burrow,
        FeatureKind::Bush,
        FeatureKind::Tree,
        FeatureKind::Mud,
        FeatureKind::Cover,
        FeatureKind::Home,
    ]
    .into_iter()
    .map(|kind| (kind, materials.add(place_color(kind))))
    .collect();
    commands.insert_resource(Paint {
        circle: meshes.add(Circle::new(1.0)),
        square: meshes.add(Rectangle::new(1.0, 1.0)),
        ground: materials.add(GROUND_COLOR),
        danger: materials.add(DANGER_COLOR),
        player: materials.add(PLAYER_COLOR),
        hidden_player: materials.add(PLAYER_COLOR.with_alpha(HIDDEN_ALPHA)),
        selected: materials.add(SELECTED_COLOR),
        places,
    });
}

/// Spawns the ground under the map, with the World view.
fn spawn_map(mut commands: Commands, paint: Res<Paint>) {
    commands.spawn((
        Mesh2d(paint.square.clone()),
        MeshMaterial2d(paint.ground.clone()),
        Transform::from_translation(Vec2::ZERO.extend(GROUND_Z))
            .with_scale(WORLD_SIZE_M.extend(1.0)),
        RenderLayers::layer(WORLD_LAYER),
        DespawnOnExit(Area::World),
    ));
}

/// Draws the places of the simulation again whenever they change (food dropped, a
/// place painted), and when the World view opens.
fn sync_places(
    mut commands: Commands,
    host: Res<SimHost>,
    paint: Res<Paint>,
    marks: Query<Entity, With<PlaceMark>>,
    mut drawn: Local<Option<Vec<Feature>>>,
) {
    let features = &host.world.env.features;
    // the marks die with the view, so a view with none must draw them again
    if marks.is_empty() {
        *drawn = None;
    }
    if drawn.as_ref() == Some(features) {
        return;
    }
    for mark in &marks {
        commands.entity(mark).despawn();
    }
    // big places first, so a burrow inside a field of clover still shows
    let mut places = features.clone();
    places.sort_by(|a, b| b.radius.total_cmp(&a.radius));
    for (i, place) in places.iter().enumerate() {
        let Some((_, material)) = paint.places.iter().find(|(kind, _)| *kind == place.kind) else {
            continue;
        };
        // each place a hair above the one before, so their order never flickers
        let z = PLACE_Z + i as f32 * 1e-3;
        commands.spawn((
            PlaceMark {
                radius: place.radius,
            },
            Mesh2d(paint.circle.clone()),
            MeshMaterial2d(material.clone()),
            Transform::from_translation(place.pos.extend(z)),
            RenderLayers::layer(WORLD_LAYER),
            DespawnOnExit(Area::World),
        ));
    }
    *drawn = Some(features.clone());
}

/// Keeps one dot per animal of the simulation, where the animal is, red while it
/// reacts to danger.
fn sync_agent_dots(
    mut commands: Commands,
    host: Res<SimHost>,
    paint: Res<Paint>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut dots: Query<(
        Entity,
        &AgentDot,
        &mut Transform,
        &mut MeshMaterial2d<ColorMaterial>,
    )>,
) {
    let agents = &host.world.agents;
    let mut drawn = vec![false; agents.len()];
    for (entity, dot, mut transform, mut material) in &mut dots {
        let Some(agent) = agents.get(dot.index) else {
            commands.entity(entity).despawn();
            continue;
        };
        drawn[dot.index] = true;
        transform.translation = agent.pos.extend(AGENT_Z);
        let want = if matches!(agent.state, AgentState::Reacting { .. }) {
            &paint.danger
        } else {
            &dot.normal
        };
        if material.0 != *want {
            material.0 = want.clone();
        }
    }
    for (index, agent) in agents.iter().enumerate() {
        if drawn[index] {
            continue;
        }
        let color = host
            .world
            .species
            .get(&agent.species)
            .map_or(Color::WHITE, |species| {
                let [r, g, b] = species.color.0;
                Color::srgb_u8(r, g, b)
            });
        let normal = materials.add(color);
        commands.spawn((
            AgentDot {
                index,
                normal: normal.clone(),
            },
            Mesh2d(paint.circle.clone()),
            MeshMaterial2d(normal),
            Transform::from_translation(agent.pos.extend(AGENT_Z)),
            RenderLayers::layer(WORLD_LAYER),
            DespawnOnExit(Area::World),
        ));
    }
}

/// Puts the ring around the selected animal, and hides it when none is.
fn sync_selection_ring(
    mut commands: Commands,
    host: Res<SimHost>,
    paint: Res<Paint>,
    selection: Res<Selection>,
    mut ring: Query<(&mut Transform, &mut Visibility), With<SelectionRing>>,
) {
    let selected = selection
        .agent
        .and_then(|index| host.world.agents.get(index));
    let Ok((mut transform, mut visibility)) = ring.single_mut() else {
        commands.spawn((
            SelectionRing,
            Mesh2d(paint.circle.clone()),
            MeshMaterial2d(paint.selected.clone()),
            Transform::from_translation(Vec2::ZERO.extend(RING_Z)),
            Visibility::Hidden,
            RenderLayers::layer(WORLD_LAYER),
            DespawnOnExit(Area::World),
        ));
        return;
    };
    match selected {
        Some(agent) => {
            transform.translation = agent.pos.extend(RING_Z);
            visibility.set_if_neq(Visibility::Inherited);
        }
        None => {
            visibility.set_if_neq(Visibility::Hidden);
        }
    }
}

/// Draws the test player where it stands, faint while it hides in tall grass.
fn sync_player(
    mut commands: Commands,
    host: Res<SimHost>,
    paint: Res<Paint>,
    mut marks: Query<
        (Entity, &mut Transform, &mut MeshMaterial2d<ColorMaterial>),
        With<PlayerMark>,
    >,
) {
    let player = host
        .world
        .env
        .stimuli
        .iter()
        .find(|stimulus| stimulus.kind == StimulusKind::Player);
    let Some(player) = player else {
        for (entity, ..) in &marks {
            commands.entity(entity).despawn();
        }
        return;
    };
    let material = if player.in_cover {
        &paint.hidden_player
    } else {
        &paint.player
    };
    let Ok((_, mut transform, mut mark)) = marks.single_mut() else {
        commands.spawn((
            PlayerMark,
            Mesh2d(paint.square.clone()),
            MeshMaterial2d(material.clone()),
            Transform::from_translation(player.pos.extend(PLAYER_Z))
                .with_rotation(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4)),
            RenderLayers::layer(WORLD_LAYER),
            DespawnOnExit(Area::World),
        ));
        return;
    };
    transform.translation = player.pos.extend(PLAYER_Z);
    if mark.0 != *material {
        mark.0 = material.clone();
    }
}

/// Sizes the marks for the zoom: animals a fixed number of pixels, places their size
/// in metres but never smaller than a few pixels.
fn size_marks(
    camera: Single<&Projection, With<WorldCamera>>,
    mut places: Query<(&PlaceMark, &mut Transform), Without<AgentDot>>,
    mut agents: Query<&mut Transform, (With<AgentDot>, Without<PlaceMark>)>,
    mut others: Query<
        (&mut Transform, Has<SelectionRing>),
        (
            Or<(With<SelectionRing>, With<PlayerMark>)>,
            Without<AgentDot>,
            Without<PlaceMark>,
        ),
    >,
) {
    let Projection::Orthographic(projection) = *camera else {
        return;
    };
    let metres_per_px = projection.scale;
    for (place, mut transform) in &mut places {
        let radius = place.radius.max(PLACE_MIN_PX * metres_per_px);
        transform.scale = Vec3::new(radius, radius, 1.0);
    }
    for mut transform in &mut agents {
        let radius = AGENT_DOT_PX * metres_per_px;
        transform.scale = Vec3::new(radius, radius, 1.0);
    }
    for (mut transform, is_ring) in &mut others {
        let size = if is_ring {
            AGENT_DOT_PX * RING_SCALE
        } else {
            PLAYER_PX
        } * metres_per_px;
        transform.scale = Vec3::new(size, size, 1.0);
    }
}

// ==== Helpers ================================================================

/// The map colour of a kind of place, from the prototype.
fn place_color(kind: FeatureKind) -> Color {
    match kind {
        FeatureKind::Water => Color::srgb_u8(0x35, 0x5D, 0x69),
        FeatureKind::Food => Color::srgb_u8(0x5C, 0x7A, 0x3A),
        FeatureKind::Burrow => Color::srgb_u8(0x6E, 0x5A, 0x40),
        FeatureKind::Bush => Color::srgb_u8(0x3A, 0x55, 0x30),
        FeatureKind::Tree => Color::srgb_u8(0x35, 0x50, 0x2A),
        FeatureKind::Mud => Color::srgb_u8(0x5E, 0x4A, 0x33),
        FeatureKind::Cover => Color::srgb_u8(0x4F, 0x6A, 0x3C),
        FeatureKind::Home => Color::srgb_u8(0x8A, 0x6E, 0x52),
    }
}
