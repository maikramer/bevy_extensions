//! Landmass agents: from "walk at this point" to "walk toward this point,
//! around what is in the way, without shouldering the neighbours aside".
//!
//! The contract with the rest of the engine is deliberately narrow. Producers
//! (the Rust FSM, the Luau scripts) keep asking for a velocity through
//! `bevy_ext_core::AiLocomotion`; this module intercepts that ask, turns it
//! into a landmass destination, and writes landmass's answer back into the
//! same field. Nothing upstream changes — that is why all seventeen scripts in
//! `examples/simple-rpg` navigate without a line of edit.
//!
//! When there is no navmesh yet (boot, a tile still generating, `VIBER_NAV=0`),
//! the ask passes through untouched and the character beelines exactly as it
//! did before.

use bevy::prelude::*;
use bevy_ext_core::{AiLocomotion, EnemyCreature, Hostile, Player};
use bevy_landmass::coords::ThreeD;
use bevy_landmass::prelude::*;
use bevy_landmass::{Agent3d, AgentTypeIndexCostOverrides, Character};

use crate::NavGroundHandle;

/// Type index of a road polygon in the archipelago, mirroring
/// [`crate::tile::AREA_ROAD`].
pub const ROAD_TYPE_INDEX: usize = crate::tile::AREA_ROAD.0 as usize;
/// Type index of ordinary walkable ground (`AreaType::DEFAULT_WALKABLE`).
pub const GROUND_TYPE_INDEX: usize = 255;

/// What a character is allowed to prefer.
///
/// This is the whole of "prefer roads": one cost multiplier per profile, priced
/// on the archipelago, rather than pathing rules sprinkled through the scripts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Component, Reflect)]
#[reflect(Component)]
// Preserva o TypePath do BRP/`viber.ecs` depois da extração.
#[type_path = "viber::nav"]
pub enum NavProfile {
    /// Townsfolk, guards, merchants: going overland costs
    /// [`crate::NavConfig::offroad_cost`] times what the road costs, so they
    /// walk the streets and only cut the corner when the detour is absurd.
    #[default]
    Civil,
    /// Wolves, bandits, anything hunting: ground is ground. A predator that
    /// politely followed the cobble would read as a pedestrian.
    Wild,
}

/// Marks the entity that carries the archipelago and its single island.
#[derive(Resource, Debug, Clone, Copy, Reflect)]
#[reflect(Resource)]
// Preserva o TypePath do BRP/`viber.ecs` depois da extração.
#[type_path = "viber::nav"]
pub struct NavArchipelago {
    pub archipelago: Entity,
    pub island: Entity,
}

/// The profile a character gets when the world did not state one.
///
/// Hostility é o marcador genérico `bevy_ext_core::Hostile` (`hostile="true"`
/// ou `<Creature role="enemy">`) — a engine não olha ao path do script. A wolf
/// hunts across the ground; a merchant walks the street.
pub fn default_profile(hostile: bool, fsm: bool) -> NavProfile {
    if fsm || hostile {
        NavProfile::Wild
    } else {
        NavProfile::Civil
    }
}

/// Distância XZ (m) do herói dentro da qual uma criatura ganha `Agent3d` no
/// arquipélago (reduz o custo por frame de `update_archipelagos` sem afectar
/// combate ou aldeões próximos).
const NAV_ATTACH_RADIUS: f32 = 85.0;
/// Banda de histerese para desanexar agentes que ficaram fora do raio activo.
const NAV_DETACH_RADIUS: f32 = 105.0;

/// Gives every nearby character an agent, detaches far ones outside the active
/// navmesh tile, and gives the hero a character body to avoid.
#[allow(clippy::type_complexity)]
pub fn attach_nav_agents(
    mut commands: Commands,
    config: Res<crate::NavConfig>,
    archipelago: Option<Res<NavArchipelago>>,
    hero_transforms: Query<&GlobalTransform, With<Player>>,
    fresh: Query<
        (
            Entity,
            Option<&GlobalTransform>,
            Option<&NavProfile>,
            Has<Hostile>,
            Has<EnemyCreature>,
        ),
        (With<AiLocomotion>, Without<Agent3d>),
    >,
    attached: Query<(Entity, &GlobalTransform), (With<AiLocomotion>, With<Agent3d>)>,
    hero: Query<Entity, (With<Player>, Without<Character<ThreeD>>)>,
) {
    let Some(archipelago) = archipelago else {
        return;
    };
    let heroes: Vec<Vec2> = hero_transforms
        .iter()
        .map(|tf| tf.translation().xz())
        .collect();
    let attach_sq = NAV_ATTACH_RADIUS * NAV_ATTACH_RADIUS;
    let detach_sq = NAV_DETACH_RADIUS * NAV_DETACH_RADIUS;
    for (entity, transform, profile, hostile, fsm) in &fresh {
        if !heroes.is_empty()
            && let Some(tf) = transform
        {
            let pos = tf.translation().xz();
            if heroes.iter().all(|h| h.distance_squared(pos) > attach_sq) {
                continue;
            }
        }
        let profile = profile
            .copied()
            .unwrap_or_else(|| default_profile(hostile, fsm));
        let mut overrides = AgentTypeIndexCostOverrides::default();
        if matches!(profile, NavProfile::Civil) {
            overrides.set_type_index_cost(GROUND_TYPE_INDEX, config.offroad_cost);
        }
        commands.entity(entity).insert((
            Agent3dBundle {
                agent: Agent3d::default(),
                settings: AgentSettings {
                    radius: config.agent_radius,
                    desired_speed: 0.0,
                    max_speed: 0.0,
                },
                archipelago_ref: ArchipelagoRef3d::new(archipelago.archipelago),
            },
            // Landmass reads the real velocity to size its avoidance; without
            // it every agent looks motionless to its neighbours.
            Velocity3d::default(),
            AgentTarget3d::None,
            AgentDesiredVelocity3d::default(),
            overrides,
            profile,
        ));
    }
    if !heroes.is_empty() {
        for (entity, tf) in &attached {
            let pos = tf.translation().xz();
            if heroes.iter().all(|h| h.distance_squared(pos) > detach_sq) {
                commands.entity(entity).remove::<(
                    Agent3dBundle,
                    Velocity3d,
                    AgentTarget3d,
                    AgentDesiredVelocity3d,
                    AgentState,
                    AgentTypeIndexCostOverrides,
                )>();
            }
        }
    }
    // The hero is an obstacle to be steered around, never a thing to be
    // pathed: it has its own controller.
    for entity in &hero {
        commands.entity(entity).insert((
            Character3dBundle {
                character: Character::<ThreeD>::default(),
                settings: CharacterSettings {
                    radius: config.agent_radius,
                },
                archipelago_ref: ArchipelagoRef3d::new(archipelago.archipelago),
            },
            Velocity3d::default(),
        ));
    }
}

/// O herói é um obstáculo MÓVEL para o landmass; o `Velocity3d` dele nascia
/// a zero e nunca era escrito, por isso os agentes o viam parado e cortavam
/// à frente dele.
pub fn sync_hero_velocity(mut hero: Query<(&Player, &mut Velocity3d)>) {
    for (player, mut velocity) in &mut hero {
        let next = Vec3::new(player.vel_x, 0.0, player.vel_z);
        if velocity.as_ref().velocity.distance_squared(next) > 1e-6 {
            velocity.velocity = next;
        }
    }
}

/// Turns this frame's locomotion ask into a landmass destination.
///
/// Runs after the producers and before landmass itself.
pub fn push_nav_targets(
    config: Res<crate::NavConfig>,
    ground: Option<Res<NavGroundHandle>>,
    mut agents: Query<(
        &GlobalTransform,
        &AiLocomotion,
        &mut AgentTarget3d,
        &mut AgentSettings,
        &mut Velocity3d,
    )>,
) {
    if !config.enabled {
        return;
    }
    let ground = ground.map(|handle| handle.0.clone());
    for (global, loco, mut target, mut settings, mut velocity) in &mut agents {
        let desired = loco.desired();
        let speed = desired.length();
        if speed <= 1e-3 {
            // Standing still: drop the target so landmass stops pathing, but
            // keep the agent registered so others still avoid it. Guard writes
            // so idle agents do not dirty components every frame.
            if !matches!(*target.as_ref(), AgentTarget3d::None) {
                *target = AgentTarget3d::None;
            }
            if settings.as_ref().desired_speed != 0.0 || settings.as_ref().max_speed != 0.0 {
                settings.desired_speed = 0.0;
                settings.max_speed = 0.0;
            }
            if velocity.as_ref().velocity != Vec3::ZERO {
                velocity.velocity = Vec3::ZERO;
            }
            continue;
        }
        let here = global.translation();
        // A stated destination is the real thing to path to — that is the whole
        // point of `drive_to`. Only a producer that gave a bare velocity
        // (`viber.move_by`) falls back to projecting it forward, and then the
        // projection has to reach past the agent's own polygon or the path
        // would never leave it.
        let goal = match loco.goal() {
            // The navmesh follows the GROUND at the destination, which is not
            // the ground the character is standing on. Using the agent's own Y
            // put the target a metre into the air 20 m down a slope, landmass
            // (correctly) reported `TargetNotOnNavMesh`, and the character
            // reverted to the beeline it was supposed to stop taking.
            Some(goal) => {
                // FORA do heightfield (uma meta na orla, ou um interior) o
                // sampler satura na borda e devolvia a cota da orla — o alvo
                // ficava a centenas de metros e o landmass respondia
                // `TargetNotOnNavMesh` (beeline). Mantém o Y do agente,
                // como o ramo do look-ahead.
                let y = ground
                    .as_ref()
                    .filter(|g| g.in_field(goal.x, goal.y))
                    .map(|g| g.sample_surface(goal.x, goal.y))
                    .unwrap_or(here.y);
                Vec3::new(goal.x, y, goal.y)
            }
            None => {
                let direction = desired / speed;
                let reach = (speed * config.lookahead_secs).max(config.min_lookahead);
                let x = here.x + direction.x * reach;
                let z = here.z + direction.y * reach;
                // Mesmo motivo do destino declarado: o ponto projetado tem de
                // seguir o CHÃO, não o Y atual — numa encosta ficava fora do
                // navmesh e o agente voltava à beeline.
                let y = ground
                    .as_ref()
                    .filter(|g| g.in_field(x, z))
                    .map(|g| g.sample_surface(x, z))
                    .unwrap_or(here.y);
                Vec3::new(x, y, z)
            }
        };
        *target = AgentTarget3d::Point(goal);
        settings.desired_speed = speed;
        // Headroom over the ask so the avoidance can sidestep without falling
        // behind; the acceleration ramp in `apply_ai_locomotion` is what keeps
        // that headroom from reading as a lurch.
        settings.max_speed = speed * config.max_speed_factor;
        velocity.velocity = Vec3::new(loco.velocity.x, 0.0, loco.velocity.y);
    }
}

/// Nome estável de um estado de agente — o census do debug bridge
/// (`viber.debug.nav`) e o log de debug partilham os MESMOS rótulos.
pub fn state_name(state: &AgentState) -> &'static str {
    match state {
        AgentState::Idle => "idle",
        AgentState::ReachedTarget => "chegou",
        AgentState::ReachedAnimationLink => "link-chegou",
        AgentState::UsingAnimationLink => "link",
        AgentState::Moving => "a-mover",
        AgentState::AgentNotOnNavMesh => "fora-da-mesh",
        AgentState::TargetNotOnNavMesh => "alvo-fora",
        AgentState::NoPath => "sem-caminho",
        AgentState::Paused => "pausado",
    }
}

/// Writes landmass's answer back into the locomotion ask.
///
/// Runs after landmass. An agent that landmass could not place on the navmesh
/// (off the tile, navmesh still generating) keeps the ask it already had —
/// that is the beeline fallback, and it is the reason navigation can never make
/// the world *worse* than it was.
pub fn pull_nav_velocities(
    config: Res<crate::NavConfig>,
    mut agents: Query<(
        &AgentState,
        &AgentDesiredVelocity3d,
        Option<&GlobalTransform>,
        &mut AiLocomotion,
    )>,
) {
    if !config.enabled {
        return;
    }
    let mut census = [0usize; 9];
    let (mut sample_ask, mut sample_nav) = (Vec2::ZERO, Vec2::ZERO);
    let mut sampled = false;
    for (state, desired, global, mut loco) in &mut agents {
        if config.debug && !sampled {
            sampled = true;
            sample_ask = loco.desired();
            let v = desired.velocity();
            sample_nav = Vec2::new(v.x, v.z);
        }
        let position = global.map(|g| g.translation().xz());
        census[match state {
            AgentState::Idle => 0,
            AgentState::ReachedTarget => 1,
            AgentState::ReachedAnimationLink => 2,
            AgentState::UsingAnimationLink => 3,
            AgentState::Moving => 4,
            AgentState::AgentNotOnNavMesh => 5,
            AgentState::TargetNotOnNavMesh => 6,
            AgentState::NoPath => 7,
            AgentState::Paused => 8,
        }] += 1;
        match state {
            // Landmass has a path and an avoidance answer: it wins.
            AgentState::Moving => {
                let velocity = desired.velocity();
                loco.drive(Vec2::new(velocity.x, velocity.z));
            }
            // Landmass says the target is reached. Trust it only when the
            // character really is near the destination it stated: a target that
            // sampled onto the edge of an incomplete navmesh reads as "reached"
            // from a long way off, and obeying that froze the character in the
            // middle of the field.
            AgentState::ReachedTarget => {
                let arrived = match (loco.goal(), position) {
                    (Some(goal), Some(here)) => here.distance(goal) <= config.arrive_distance,
                    // No stated goal: the target WAS the lookahead point, so
                    // reaching it means nothing — keep the producer's ask.
                    _ => false,
                };
                if arrived {
                    loco.halt();
                }
            }
            // No navmesh under the agent, no path to the target, or the target
            // is off the mesh: leave the producer's own ask alone.
            _ => {}
        }
    }
    if config.debug && census.iter().any(|n| *n > 0) {
        debug!(
            "nav: idle {} chegou {} a-andar {} fora-da-mesh {} alvo-fora {} sem-caminho {} pausado {} | 1.º agente pedido ({:.2}, {:.2}) → navegado ({:.2}, {:.2})",
            census[0],
            census[1],
            census[4],
            census[5],
            census[6],
            census[7],
            census[8],
            sample_ask.x,
            sample_ask.y,
            sample_nav.x,
            sample_nav.y
        );
    }
}
