//! Enemy AI — deterministic wander + player chase over the ground source
//! the app plugs in ([`crate::ground::Ground`]).
//!
//! Creatures carry [`EnemyCreature`] (authored stats + current state); the
//! patrol bookkeeping lives in [`WanderState`], auto-inserted by [`enemy_ai`]
//! on the first tick. Heights come from the ground sampler
//! ([`crate::ground::GroundQuery::surface_below`]) every tick (no physics
//! bodies) and facing reuses the hero's +Z-forward convention via
//! [`crate::locomotion::facing_rotation`].
//!
//! Respawn é regra do JOGO: quem quiser trazer uma criatura de volta spawna-a
//! com `viber.spawn_prototype` ou pelo spawner. A engine não mantém fila de
//! respawn nem política de distância ao player.
//!
//! Wiring: [`AiPlugin`] (serviço + FSM simples), só [`AiServicePlugin`] (quem
//! traz o seu comportamento) ou [`SimpleAiPlugin`] sobre o serviço.

#[cfg(test)]
use bevy::app::PostUpdate;

use bevy::math::Vec3;
use bevy::prelude::*;

use bevy_ext_core::{GROUND_PROBE, InteriorSceneConfig, Player, Rng, SfxEvent};

use crate::corpse::Corpse;
use crate::ground::Ground;
use crate::locomotion::{LocomotionProfile, facing_rotation, facing_slerp_factor};
use crate::profiler::{Group, timed};
use crate::senses::sense_ai;
use crate::vitals::Health;

/// Wander speed as a fraction of the authored chase speed.
pub const WANDER_SPEED_FRACTION: f32 = 0.4;
/// Chase keeps aggro until this multiple of `aggro_radius` (hysteresis band).
pub const DEAGGRO_HYSTERESIS: f32 = 1.8;
/// Seconds a wanderer keeps the same patrol target before picking a new one.
pub const WANDER_RETARGET_SECS: f32 = 4.0;
/// Patrol targets are picked inside this radius around `home`.
pub const WANDER_RADIUS: f32 = 8.0;
/// "Arrived" distance for a patrol target (triggers an early retarget).
pub const WANDER_ARRIVE_DIST: f32 = 0.5;

/// Below this planar speed (m/s) a character counts as standing still, and an
/// explicit look-at (`viber.face_player`) is allowed to own the facing.
///
/// Above it the body always points where it is *going*. This one rule is what
/// kills the "anda de lado": the scripts call `face_player()` and
/// `move_towards(patrol_point)` in the same frame, and the look-at used to win
/// unconditionally — body aimed at the hero, translation going sideways.
pub const FACING_MOVE_SPEED: f32 = 0.25;

/// Velocity below which a decelerating character is simply stopped, so it does
/// not creep forever on a vanishing remainder.
pub const STOP_EPSILON: f32 = 0.02;

// Contratos movidos ao `bevy_ext_core` (com o consumidor `bevy_ext_nav`, cuja
// ponte lê e escreve O MESMO componente que o FSM e os scripts produzem); os
// TypePaths `viber::ai` ficam congelados no core.
pub use bevy_ext_core::{
    AiLocomotion, AiLocomotionSystems, EnemyCreature, EnemyState, enemy_next_state,
};

/// Patrol bookkeeping for one wanderer, auto-inserted by [`enemy_ai`].
#[derive(Debug, Clone, Component, Default, Reflect)]
#[reflect(Component, Default)]
// Preserva o TypePath do BRP/`viber.ecs` depois da extração.
#[type_path = "viber::ai"]
pub struct WanderState {
    /// Current patrol target (XZ).
    pub target: Vec2,
    /// `Time.elapsed_secs()` when a new target must be picked.
    pub next_pick_at: f32,
    /// Retarget count — feeds the deterministic per-pick seed.
    pub picks: u64,
}

/// Deterministic seed for one retarget of one entity: a hash of the entity
/// index and the pick counter (which advances with arrival/time triggers).
pub fn enemy_seed(entity_index: u32, picks: u64) -> u64 {
    (entity_index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ picks.wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

/// Patrol target: uniform point in the disc `home ± radius`, via the shared
/// SplitMix64 RNG ([`Rng`]) — same seed, same target.
pub fn wander_target(home: Vec2, radius: f32, rng_seed: u64) -> Vec2 {
    let mut rng = Rng::new(rng_seed);
    home + rng.unit_disc() * radius
}

/// Clamp an XZ position to the world disc of radius `limit` (Y passes
/// through — heights come from the ground sampler, not the border).
pub fn clamp_to_world(pos: Vec3, limit: f32) -> Vec3 {
    let dist_sq = pos.x * pos.x + pos.z * pos.z;
    if dist_sq > limit * limit {
        let scale = limit / dist_sq.sqrt();
        Vec3::new(pos.x * scale, pos.y, pos.z * scale)
    } else {
        pos
    }
}

/// Criaturas sem script: visão, audição e a FSM Alert/Chase/Search.
/// Sem estímulo ficam no sítio (não há perseguição por distância plana).
pub fn enemy_ai(world: &mut World) {
    sense_ai(world);
}

/// Que IA o host regista — o `AiMode` do bootstrap da engine (`app.rs`).
///
/// O [`Default`] é [`Self::Full`] (o de sempre); [`Self::Service`] é para
/// quem traz o seu próprio comportamento (scripts Luau, regras em Rust) e
/// só quer os sentidos, os vitais e o consumidor do [`AiLocomotion`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AiMode {
    /// Nada: nem sentidos nem a FSM simples.
    Off,
    /// Só o serviço ([`AiServicePlugin`]): sentidos, vitais das criaturas e
    /// o consumidor do [`AiLocomotion`]. O comportamento é de quem monta a
    /// App — a FSM simples da engine não corre.
    Service,
    /// Serviço + FSM simples ([`AiPlugin`]) — o de sempre.
    #[default]
    Full,
}

impl AiMode {
    /// Regista na App os plugins do modo (não duplica mensagens nem sistemas
    /// partilhados).
    pub fn apply(self, app: &mut App) {
        match self {
            Self::Full => {
                app.add_plugins(AiPlugin);
            }
            Self::Service => {
                app.add_plugins(AiServicePlugin);
            }
            Self::Off => {}
        }
    }
}

fn is_character_descendant(
    mut entity: Entity,
    mover: Entity,
    parents: &Query<&ChildOf>,
    character_roots: &Query<(), Or<(With<AiLocomotion>, With<Player>, With<Corpse>)>>,
) -> bool {
    for _ in 0..8 {
        if entity == mover {
            return true;
        }
        let Ok(parent) = parents.get(entity) else {
            return false;
        };
        let p = parent.parent();
        if p == mover || character_roots.contains(p) {
            return true;
        }
        entity = p;
    }
    false
}

/// Raio, altura da cintura e meia-banda do corpo humano padrão (m): o corpo de
/// quem anda sem [`AiBody`]. A altura de referência é a de 1,75 m.
const AI_BODY_RADIUS: f32 = 0.35;
const AI_WAIST_HEIGHT: f32 = 0.45;
const AI_BODY_BAND: f32 = 0.25;
const AI_BODY_HEIGHT: f32 = 1.75;
/// Folga entre o corpo e a superfície onde o varrimento pára (m).
const AI_SKIN: f32 = 0.02;
/// Correcção máxima, por frame, de um corpo que ainda sobrepõe um collider (m): nunca
/// um salto — o antigo ramo «dentro» teleportava para a superfície mais próxima.
const AI_DEPENETRATE_STEP: f32 = 0.12;
/// Até onde, à frente da sonda junto de uma chapa de trimesh, tem de haver outra
/// face para ela contar como dentro de uma parede (m): a espessura de uma parede.
const AI_INSIDE_MAX: f32 = 0.30;
/// Contactos que um passo resolve (parar e deslizar) e passes da depenetração.
const AI_SWEEP_CONTACTS: usize = 3;
const AI_DEPENETRATE_PASSES: usize = 4;
/// Colliders à mão da cintura que um passo considera.
const AI_TOUCHING_MAX: usize = 12;
/// Pontos do aro do corpo que o varrimento lança à frente, além do centro.
const AI_RIM_SAMPLES: usize = 12;

/// O corpo que [`apply_ai_locomotion`] varre à roda de quem anda: um cilindro
/// vertical de raio `radius`, sondado à cintura (`waist` acima dos pés), donde
/// uma superfície bloqueia dentro da banda `band` (acima e abaixo dela). Escala
/// com o transform da entidade. Sem o componente é o corpo humano padrão.
///
/// Quem conhece o corpo de um personagem — uma tabela de espécies, o colisor
/// gerado com o modelo — insere-o no mesmo passo que o [`AiLocomotion`].
#[derive(Debug, Clone, Copy, PartialEq, Component, Reflect)]
#[reflect(Component, Default)]
#[type_path = "viber::ai"]
pub struct AiBody {
    /// Raio do disco, no plano do chão (m).
    pub radius: f32,
    /// Altura da sonda acima dos pés (m).
    pub waist: f32,
    /// Até onde, acima e abaixo da sonda, uma superfície bloqueia (m).
    pub band: f32,
}

impl AiBody {
    /// O corpo humano padrão.
    pub const HUMAN: Self = Self {
        radius: AI_BODY_RADIUS,
        waist: AI_WAIST_HEIGHT,
        band: AI_BODY_BAND,
    };

    /// Um corpo de raio `radius` e `height` de alto: a sonda e a banda do corpo
    /// humano padrão na proporção da altura — uma lebre de 0,56 m é sondada junto
    /// ao chão, um urso de 1,15 m a meia perna.
    pub fn with_height(radius: f32, height: f32) -> Self {
        let up = (height / AI_BODY_HEIGHT).max(0.0);
        Self {
            radius,
            waist: (AI_WAIST_HEIGHT * up).max(0.06),
            band: (AI_BODY_BAND * up).max(0.04),
        }
    }

    /// O corpo sob a escala do transform: a cria de 0,62 m de uma espécie anda
    /// com o corpo dela, não com o da mãe.
    pub fn scaled(mut self, scale: Vec3) -> Self {
        // Um corpo sem medidas (zero, NaN) é o humano padrão.
        if !(self.radius.is_finite()
            && self.waist.is_finite()
            && self.band.is_finite()
            && self.radius > 1e-3
            && self.waist > 1e-3
            && self.band > 1e-3)
        {
            self = Self::HUMAN;
        }
        let flat = scale.x.abs().max(scale.z.abs());
        let up = scale.y.abs();
        if !flat.is_finite() || !up.is_finite() || flat <= 1e-4 || up <= 1e-4 {
            return self;
        }
        Self {
            radius: self.radius * flat,
            waist: self.waist * up,
            band: self.band * up,
        }
    }
}

impl Default for AiBody {
    fn default() -> Self {
        Self::HUMAN
    }
}

/// De que lado da superfície a sonda da cintura está.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// À frente da superfície: um corpo afasta-se dela.
    Outside,
    /// No interior de uma forma convexa (o casulo de um hull, uma caixa): livre,
    /// não empurra ninguém. Sai-se por onde se quiser.
    Within,
    /// Dentro de uma chapa de trimesh — a espessura de uma parede: sai-se pela
    /// face mais próxima.
    WithinSlab,
}

/// A superfície de um collider na sonda da cintura.
#[derive(Debug, Clone, Copy)]
struct Surface {
    /// Distância horizontal à superfície mais próxima (m).
    dist: f32,
    /// Direcção horizontal da superfície para o lado da sonda.
    side: Vec2,
    place: Place,
}

impl Surface {
    /// O empurrão para um corpo de raio `radius` deixar de sobrepor este
    /// collider: a direcção e a profundidade. `None` se não bloqueia.
    fn push(self, radius: f32) -> Option<(Vec2, f32)> {
        match self.place {
            Place::Outside => (radius - self.dist > 0.0).then_some((self.side, radius - self.dist)),
            Place::Within => None,
            Place::WithinSlab => Some((-self.side, radius + self.dist)),
        }
    }
}

/// Um collider estático à mão da cintura este passo.
#[derive(Clone, Copy)]
struct Touch<'w> {
    collider: &'w avian3d::prelude::Collider,
    transform: Transform,
    /// Bit por amostra do corpo (bit 0 = o centro) que nasce DENTRO deste
    /// collider: o varrimento não a vê, só o empurrão.
    within: u16,
}

/// A superfície de `collider` mais próxima da sonda da cintura, se está na
/// banda do corpo (a `band` acima e abaixo): só ela bloqueia — passa-se por
/// cima (o balcão de uma banca) e por baixo (o degrau).
fn probe_surface(
    collider: &avian3d::prelude::Collider,
    obs: Transform,
    probe: Vec3,
    band: f32,
) -> Option<Surface> {
    let (point, within) = collider.project_point(obs.translation, obs.rotation, probe, false);
    let off = probe - point;
    if !off.is_finite() || off.y.abs() > band {
        return None;
    }
    let flat = off.xz();
    let dist = flat.length();
    // Superfície mesmo por baixo (ou por cima) da sonda: não tem lado, afasta
    // da origem do collider.
    let side = if dist > 1e-4 {
        flat / dist
    } else {
        let away = probe.xz() - obs.translation.xz();
        if away.length_squared() > 1e-8 {
            away.normalize()
        } else {
            Vec2::X
        }
    };
    let place = if collider.shape_scaled().as_trimesh().is_none() {
        if within {
            Place::Within
        } else {
            Place::Outside
        }
    } else {
        // Numa chapa de trimesh o parry não diz de que lado a sonda está (as
        // normais dos raios viram-se sempre para a origem). Está dentro de uma
        // parede quem, a menos de `AI_INSIDE_MAX` da face mais próxima, tem
        // outra face à frente — a outra face da parede.
        let in_slab = dist <= AI_INSIDE_MAX
            && collider
                .cast_ray(
                    obs.translation,
                    obs.rotation,
                    probe,
                    Vec3::new(side.x, 0.0, side.y),
                    AI_INSIDE_MAX,
                    false,
                )
                .is_some();
        if in_slab {
            Place::WithinSlab
        } else {
            Place::Outside
        }
    };
    Some(Surface { dist, side, place })
}

/// Se um ponto do corpo nasce dentro de `collider`: no interior de uma forma
/// convexa, ou numa chapa de trimesh com outra face à frente.
fn sample_within(collider: &avian3d::prelude::Collider, obs: Transform, at: Vec3) -> bool {
    if collider.shape_scaled().as_trimesh().is_none() {
        return collider
            .project_point(obs.translation, obs.rotation, at, false)
            .1;
    }
    let (point, _) = collider.project_point(obs.translation, obs.rotation, at, false);
    let off = at - point;
    let (dist, side) = (off.xz().length(), off.try_normalize());
    let Some(side) = side else {
        return false;
    };
    dist <= AI_INSIDE_MAX
        && collider
            .cast_ray(
                obs.translation,
                obs.rotation,
                at,
                Vec3::new(side.x, 0.0, side.y),
                AI_INSIDE_MAX,
                false,
            )
            .is_some()
}

/// O centro do corpo e o seu aro: os pontos que o varrimento lança à frente.
fn body_samples(radius: f32) -> [Vec2; AI_RIM_SAMPLES + 1] {
    let mut out = [Vec2::ZERO; AI_RIM_SAMPLES + 1];
    for (k, slot) in out.iter_mut().enumerate().skip(1) {
        *slot = Vec2::from_angle((k - 1) as f32 * std::f32::consts::TAU / AI_RIM_SAMPLES as f32)
            * radius;
    }
    out
}

/// O primeiro contacto do disco do corpo (raio `radius`, à altura `y`) lançado
/// de `from` segundo `dir` por `len` metros: a distância até parar e a normal
/// da superfície. As amostras param a [`AI_SKIN`] dela.
///
/// Uma amostra que nasce dentro do collider não o vê: sai-se de onde se
/// está, não se é travado à saída. Só o empurrão trata dessa sobreposição.
fn sweep(
    touching: &[Option<Touch>; AI_TOUCHING_MAX],
    from: Vec2,
    y: f32,
    radius: f32,
    dir: Vec2,
    len: f32,
) -> Option<(f32, Vec2)> {
    let dir3 = Vec3::new(dir.x, 0.0, dir.y);
    let max_toi = len + AI_SKIN;
    let samples = body_samples(radius);
    let mut best: Option<(f32, Vec2)> = None;
    for touch in touching.iter().flatten() {
        let t = &touch.transform;
        for (k, sample) in samples.iter().enumerate() {
            if touch.within >> k & 1 == 1 {
                continue;
            }
            let origin = Vec3::new(from.x + sample.x, y, from.y + sample.y);
            let Some((toi, normal)) =
                touch
                    .collider
                    .cast_ray(t.translation, t.rotation, origin, dir3, max_toi, false)
            else {
                continue;
            };
            let travel = (toi - AI_SKIN).max(0.0);
            if travel >= best.map_or(f32::INFINITY, |hit| hit.0) {
                continue;
            }
            // Piso ou teto a cortar o passo: não bloqueia o avanço.
            let flat = normal.xz();
            if flat.length_squared() > 1e-8 {
                best = Some((travel, flat.normalize()));
            }
        }
    }
    best
}

/// Lado de uma célula do [`ObstacleGrid`] (m).
const OBSTACLE_CELL: f32 = 32.0;

/// Colliders estáticos por célula de [`OBSTACLE_CELL`], montada no máximo uma
/// vez por frame e só se alguém der um passo.
///
/// Cada personagem que andava percorria TODOS os colliders do mundo (milhares)
/// e subia a hierarquia de cada um antes do teste de distância: ~2,8 ms por
/// frame com a vila cheia (2026-12-05). A grelha dá os candidatos da caixa de
/// alcance em torno das duas sondas do passo.
#[derive(Default)]
pub struct ObstacleGrid {
    cells: bevy::platform::collections::HashMap<(i32, i32), Vec<Entity>>,
    /// Caixa XZ + faixa Y de cada obstáculo no mundo (a do colisor, não o
    /// centro): um muro de 40 m com o centro a 20 m do NPC tem a face a
    /// centímetros dele.
    bounds: bevy::platform::collections::HashMap<Entity, ObstacleBounds>,
    /// Colisores maiores do que [`HUGE_SPAN_CELLS`] células: entram em todas
    /// as perguntas em vez de encherem centenas de células.
    huge: Vec<Entity>,
    built: bool,
    scratch: Vec<Entity>,
}

/// Mundo: `min`/`max` em XZ, `y` = (fundo, topo).
#[derive(Clone, Copy, Debug)]
struct ObstacleBounds {
    min: Vec2,
    max: Vec2,
    y: (f32, f32),
}

impl ObstacleBounds {
    /// O obstáculo está a ≤ `half` de `at` em X e Z e a ≤ `half_y` em Y?
    fn near(&self, at: Vec2, y: f32, half: f32, half_y: f32) -> bool {
        let dx = (self.min.x - at.x).max(at.x - self.max.x).max(0.0);
        let dz = (self.min.y - at.y).max(at.y - self.max.y).max(0.0);
        let dy = (self.y.0 - y).max(y - self.y.1).max(0.0);
        dx <= half && dz <= half && dy <= half_y
    }
}

/// Acima disto (células por eixo) um colisor vai para a lista `huge`.
const HUGE_SPAN_CELLS: i32 = 8;

impl ObstacleGrid {
    fn key(x: f32, z: f32) -> (i32, i32) {
        (
            (x / OBSTACLE_CELL).floor() as i32,
            (z / OBSTACLE_CELL).floor() as i32,
        )
    }

    fn reset(&mut self) {
        if self.built {
            for cell in self.cells.values_mut() {
                cell.clear();
            }
            self.bounds.clear();
            self.huge.clear();
            self.built = false;
        }
    }

    #[allow(clippy::type_complexity)]
    fn build_once<F: bevy::ecs::query::QueryFilter>(
        &mut self,
        obstacles: &Query<
            (
                Entity,
                Ref<GlobalTransform>,
                Ref<avian3d::prelude::Collider>,
                Option<&avian3d::prelude::RigidBody>,
                Option<Ref<avian3d::prelude::ColliderAabb>>,
            ),
            F,
        >,
    ) {
        if self.built {
            return;
        }
        self.built = true;
        for (entity, global, collider, rb, cached) in obstacles {
            if matches!(
                rb,
                Some(avian3d::prelude::RigidBody::Dynamic | avian3d::prelude::RigidBody::Kinematic)
            ) {
                continue;
            }
            let at = global.translation();
            if !at.is_finite() {
                continue;
            }
            // Pela caixa do colisor: indexar só o centro perdia as paredes
            // compridas cujo centro ficava fora da vizinhança do NPC. A do
            // avian (já mantida pela física) quando válida; senão calcula-se
            // (a default é `INVALID`, ±inf, até o primeiro passo de física).
            let (lo, hi) = match cached {
                // Uma edição da pose ou da forma entre passos de física
                // deixa a caixa antiga temporariamente fora do sítio.
                Some(aabb)
                    if aabb.min.is_finite()
                        && aabb.max.is_finite()
                        && aabb.min.cmple(aabb.max).all()
                        && !global.is_changed_after(aabb.last_changed())
                        && !collider.is_changed_after(aabb.last_changed()) =>
                {
                    (aabb.min, aabb.max)
                }
                _ => {
                    let rotation = global.rotation();
                    let aabb =
                        avian3d::prelude::SimpleCollider::aabb(&*collider, at, rotation, 0.0);
                    (aabb.min, aabb.max)
                }
            };
            let bounds = if lo.is_finite() && hi.is_finite() && lo.cmple(hi).all() {
                ObstacleBounds {
                    min: lo.xz(),
                    max: hi.xz(),
                    y: (lo.y, hi.y),
                }
            } else {
                ObstacleBounds {
                    min: at.xz(),
                    max: at.xz(),
                    y: (at.y, at.y),
                }
            };
            self.bounds.insert(entity, bounds);
            let (x0, z0) = Self::key(bounds.min.x, bounds.min.y);
            let (x1, z1) = Self::key(bounds.max.x, bounds.max.y);
            if x1 - x0 > HUGE_SPAN_CELLS || z1 - z0 > HUGE_SPAN_CELLS {
                self.huge.push(entity);
                continue;
            }
            for x in x0..=x1 {
                for z in z0..=z1 {
                    self.cells.entry((x, z)).or_default().push(entity);
                }
            }
        }
    }

    /// Candidatos cuja caixa pode estar a `half` (m) de `at` em X e Z.
    fn near(&mut self, at: Vec2, half: f32) {
        self.scratch.clear();
        let (x0, z0) = Self::key(at.x - half, at.y - half);
        let (x1, z1) = Self::key(at.x + half, at.y + half);
        for x in x0..=x1 {
            for z in z0..=z1 {
                if let Some(cell) = self.cells.get(&(x, z)) {
                    self.scratch.extend_from_slice(cell);
                }
            }
        }
        self.scratch.extend_from_slice(&self.huge);
        // Um colisor que cobre várias células aparece uma vez por célula.
        self.scratch.sort_unstable();
        self.scratch.dedup();
    }
}

/// The single consumer of [`AiLocomotion`]: ramps velocity, steps the
/// transform, snaps Y to the carved surface and turns the yaw.
///
/// Runs in `PostUpdate` before `TransformSystems::Propagate`, so every producer
/// in `Update` (the FSM, the Luau command queue) has already had its say and
/// the movement lands in the same frame's `GlobalTransform`.
///
/// Four things it does that the old direct-write path did not:
///
/// * **Acceleration.** Velocity chases the desire at `profile.accel` instead of
///   jumping to it. The animation driver measures displacement through a
///   `SPEED_SMOOTH_TAU` low-pass; a step function into that filter is what made
///   the clip lag behind the body on every start and stop.
/// * **Turn rate.** Yaw slerps toward the target at `profile.turn_rate`
///   (reusing the hero's [`facing_slerp_factor`]) instead of
///   snapping. A wander retarget no longer spins the creature in one frame.
/// * **Facing follows motion.** Above [`FACING_MOVE_SPEED`] the body points
///   along its own velocity; an explicit look-at only wins when the character
///   is effectively stopped.
/// * **The body sweeps before it steps.** The disc of the character's [`AiBody`]
///   (radius at the waist) is cast along the step: it stops a skin's width
///   before the first surface in its band and slides along it, so it never
///   enters a wall. What still overlaps — a body that started inside, an
///   obstacle thinner than the rim samples — is nudged out a little per frame,
///   all colliders at once. The old path projected the centre out of one
///   collider after another and teleported to the nearest surface when inside:
///   between a wall and a post the two pushes fought every other frame (the
///   body vibrated), and a body that began inside a shell was flung metres away.
#[allow(clippy::type_complexity)]
pub fn apply_ai_locomotion(
    time: Res<Time>,
    ground: Option<Res<Ground>>,
    interior: Option<Res<InteriorSceneConfig>>,
    obstacles: Query<
        (
            Entity,
            Ref<GlobalTransform>,
            Ref<avian3d::prelude::Collider>,
            Option<&avian3d::prelude::RigidBody>,
            Option<Ref<avian3d::prelude::ColliderAabb>>,
        ),
        (
            Without<bevy_ext_core::VoxelCollider>,
            Without<AiLocomotion>,
            Without<Player>,
            Without<avian3d::prelude::Sensor>,
            Without<bevy_ext_core::RagdollBodyOf>,
            Without<bevy_ext_core::CharacterBodyCollider>,
        ),
    >,
    parents: Query<&ChildOf>,
    character_roots: Query<(), Or<(With<AiLocomotion>, With<Player>, With<Corpse>)>>,
    mut movers: Query<
        (
            Entity,
            &mut Transform,
            &GlobalTransform,
            &mut AiLocomotion,
            Option<&LocomotionProfile>,
            Option<&AiBody>,
        ),
        Without<Corpse>,
    >,
    mut grid: Local<ObstacleGrid>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    let source = ground.as_deref().and_then(Ground::get);
    let world_limit = source.and_then(|source| source.world_radius());
    grid.reset();
    for (mover_entity, mut transform, global, mut loco, profile, body) in &mut movers {
        let profile = profile.copied().unwrap_or_default();
        let body = AiBody::scaled(body.copied().unwrap_or_default(), global.scale());
        // O passo e o terreno são MUNDO; o `Transform` é LOCAL. `offset` é o
        // que o pai acrescenta — um NPC dentro do grupo `city` tem local y=0 e
        // world y≈38,7. Grupos de cena são translações puras; com um pai
        // rodado ou escalado isto seria uma aproximação (a mesma que o antigo
        // aplicador de `MoveBy` fazia).
        let offset = global.translation() - transform.translation;
        // Nobody drove this frame: coast to a stop rather than hold the last
        // velocity forever (a script whose `on_update` was skipped by the AI
        // LOD must not keep walking).
        if !loco.is_driven() {
            loco.halt();
        }
        let delta = loco.desired() - loco.velocity;
        let max_change = profile.accel * dt;
        loco.velocity += delta.clamp_length_max(max_change);
        if loco.desired() == Vec2::ZERO && loco.velocity.length() < STOP_EPSILON {
            loco.velocity = Vec2::ZERO;
        }

        let step = loco.velocity * dt;
        if step.length_squared() > 1e-12 {
            let world = transform.translation + offset;
            let from = world.xz();
            let end = from + step;
            let reach = body.radius + 2.0 * step.length() + AI_SKIN;
            let waist = world.y + body.waist;
            // O que toca a banda da cintura, do início ao fim do passo. Cada
            // collider entra UMA vez e todos são vistos juntos: resolvidos um
            // depois do outro, uma parede e um poste com as zonas de 0,35 m a
            // sobrepor-se passavam o corpo de um para o outro a todos os frames.
            let mut touching: [Option<Touch>; AI_TOUCHING_MAX] = [const { None }; AI_TOUCHING_MAX];
            let mut count = 0;
            grid.build_once(&obstacles);
            // Uma face aceite por probe_surface está a < reach de from ou
            // end e dentro da faixa da cintura. Abranger ambas as sondas,
            // com folga para o arredondamento de coordenadas de mundo.
            let center = from + step * 0.5;
            let half = reach + step.abs().max_element() * 0.5 + 0.002;
            grid.near(center, half);
            for &obs_entity in &grid.scratch {
                if !grid
                    .bounds
                    .get(&obs_entity)
                    .is_some_and(|bounds| bounds.near(center, waist, half, body.band + 0.002))
                {
                    continue;
                }
                let Ok((obs_entity, obs_global, collider, rb, _)) = obstacles.get(obs_entity)
                else {
                    continue;
                };
                let collider = collider.into_inner();
                // Corpos dinâmicos/cinemáticos (ex.: membros `PuppetBody` ou
                // props empurráveis) não são paredes estáticas — empurrar um
                // NPC 0,7 m/frame a partir deles gera colisões violentas.
                if matches!(
                    rb,
                    Some(
                        avian3d::prelude::RigidBody::Dynamic
                            | avian3d::prelude::RigidBody::Kinematic
                    )
                ) {
                    continue;
                }
                // Ignora colisores filhos do próprio mover ou de qualquer outro
                // personagem (`AiLocomotion`/`Player`/`Corpse`): caso contrário
                // o NPC encontra a própria cápsula de corpo no primeiro passo e
                // dispara a ~40 m/s pela vila.
                if is_character_descendant(obs_entity, mover_entity, &parents, &character_roots) {
                    continue;
                }
                let obs = obs_global.compute_transform();
                let at = |pos: Vec2| Vec3::new(pos.x, waist, pos.y);
                // Uma sonda chega ao fim do passo a tocar no que, no início, está
                // a menos de um passo do alcance: o resto fica por uma só sondagem.
                let start = probe_surface(collider, obs, at(from), body.band);
                let may_touch = start.is_none_or(|surface| surface.dist < reach + step.length());
                let touch = start.filter(|surface| surface.dist < reach).or_else(|| {
                    may_touch
                        .then(|| probe_surface(collider, obs, at(end), body.band))
                        .flatten()
                        .filter(|surface| surface.dist < reach)
                });
                if let Some(surface) = touch
                    && count < AI_TOUCHING_MAX
                {
                    // As amostras que nascem dentro não são varridas: quem está
                    // dentro de um collider sai dele, não é travado na saída.
                    let mut within = 0_u16;
                    if surface.place != Place::Outside
                        || collider.shape_scaled().as_trimesh().is_some()
                    {
                        for (k, sample) in body_samples(body.radius).iter().enumerate() {
                            let origin = Vec3::new(from.x + sample.x, waist, from.y + sample.y);
                            if sample_within(collider, obs, origin) {
                                within |= 1 << k;
                            }
                        }
                    }
                    touching[count] = Some(Touch {
                        collider,
                        transform: obs,
                        within,
                    });
                    count += 1;
                }
            }
            // O disco do corpo é varrido ao longo do passo: pára a `AI_SKIN` da
            // primeira superfície e desliza por ela. Quem anda por fora nunca entra.
            let mut at = end;
            if count > 0 {
                at = from;
                let mut remaining = step;
                for _ in 0..AI_SWEEP_CONTACTS {
                    let len = remaining.length();
                    if len < 1e-6 {
                        break;
                    }
                    let dir = remaining / len;
                    let Some((travel, normal)) = sweep(&touching, at, waist, body.radius, dir, len)
                    else {
                        at += remaining;
                        break;
                    };
                    at += dir * travel;
                    let mut leftover = dir * (len - travel);
                    leftover -= normal * leftover.dot(normal).min(0.0);
                    remaining = leftover;
                }
            }
            let (mut x, mut z) = (at.x, at.y);
            // O que ainda sobrepõe (um corpo largado ao lado de uma parede, um
            // poste mais fino do que as amostras do aro) sai pouco, todos os
            // colliders de uma vez: dois empurrões opostos ficam no meio, sem
            // passar de um lado para o outro a cada frame.
            if count > 0 {
                // Um orçamento por frame, repartido pelos passes: sai-se depressa
                // mas sem um salto.
                let mut budget = AI_DEPENETRATE_STEP;
                for _ in 0..AI_DEPENETRATE_PASSES {
                    let mut push = Vec2::ZERO;
                    for touch in touching.iter().flatten() {
                        let Some((direction, depth)) = probe_surface(
                            touch.collider,
                            touch.transform,
                            Vec3::new(x, waist, z),
                            body.band,
                        )
                        .and_then(|surface| surface.push(body.radius)) else {
                            continue;
                        };
                        push += direction * depth;
                    }
                    if push == Vec2::ZERO || budget <= 0.0 {
                        break;
                    }
                    let spend = push.length().min(budget);
                    push = push.normalize_or_zero() * spend * 0.5;
                    budget -= spend;
                    x += push.x;
                    z += push.y;
                }
            }
            // A bolsa de interior vive DECLARADAMENTE fora do disco do mundo
            // (ver `InteriorSceneConfig`): clampar ali teleportava os NPCs da
            // sala para a borda do vale — a mesma exceção (pela posição ATUAL)
            // que o knockback já faz. `limit > 0` cobre um world size
            // degenerado, que colapsava todo o movimento na origem.
            let in_interior = interior
                .as_deref()
                .is_some_and(|scene| scene.contains(world.x, world.z));
            if let Some(limit) = world_limit.filter(|limit| !in_interior && *limit > 0.0) {
                let clamped = clamp_to_world(Vec3::new(x, world.y, z), limit);
                x = clamped.x;
                z = clamped.z;
            }
            // PISO SOB A CRIATURA (Y conhecido → surface_below): sob um
            // cliff/arco fica SOB a rocha em vez de ser teletransportada para o
            // topo do mundo. Sem fonte de chão (testes headless sem bootstrap)
            // o Y fica como está. FORA do heightfield (interior, cena sem
            // terreno) os samplers saturam para a borda — não é o chão da
            // criatura.
            let y = match source {
                Some(source) if source.in_field(x, z) => {
                    // `None` = não há piso sólido na coluna: o destino está
                    // enterrado em rocha que desce até ao fundo (falésia,
                    // encosta). O fallback antigo (o TOPO do mundo)
                    // teleportava a criatura para cima do penhasco a cada
                    // passo contra a parede. Sem collider próprio, recusa-se
                    // o passo — a criatura encosta, como o herói com o
                    // character controller.
                    source.surface_below(x, z, world.y + GROUND_PROBE)
                }
                _ => Some(world.y),
            };
            if let Some(y) = y {
                transform.translation = Vec3::new(x, y, z) - offset;
            }
        }

        let target_dir = if loco.speed() > FACING_MOVE_SPEED {
            Some(loco.velocity.normalize())
        } else {
            loco.facing()
        };
        if let Some(dir) = target_dir {
            let target = facing_rotation(Vec3::new(dir.x, 0.0, dir.y));
            let t = facing_slerp_factor(transform.rotation, target, profile.turn_rate, dt);
            transform.rotation = transform.rotation.slerp(target, t);
        }

        // One-frame contract: the desire has been consumed.
        loco.consume();
    }
}

/// HP default para as criaturas da FSM Rust (spawner dinâmico SEM script
/// Luau): nasciam sem `Health` e ficavam imunes ao strike/bomba — e o
/// respawn nunca disparava. Scriptadas recebem vitais via
/// [`ensure_creature_vitals`] (hostis apenas).
#[allow(clippy::type_complexity)]
pub fn ensure_fsm_vitals(
    mut commands: Commands,
    creatures: Query<(Entity, &EnemyCreature), (Without<Health>, Without<Player>)>,
) {
    for (entity, _) in &creatures {
        commands.entity(entity).insert(Health::default());
    }
}

/// Serviço de IA genérico, sem a FSM simples da engine: sentidos
/// ([`crate::senses::SensesPlugin`]), vitais das criaturas e o consumidor
/// único do [`AiLocomotion`].
///
/// É o que quem traz o seu próprio comportamento (scripts Luau, regras em
/// Rust) precisa: os scripts movem as criaturas via `viber.move_towards` e
/// recebem os sentidos, mas o `enemy_ai` da engine não corre.
pub struct AiServicePlugin;

impl Plugin for AiServicePlugin {
    fn build(&self, app: &mut App) {
        // Sem este plugin o `hear_combat` nunca corria (inimigos surdos) e
        // os `NoisePing` dos impactos ficavam para sempre no mundo.
        app.add_plugins(crate::senses::SensesPlugin);
        app.add_message::<SfxEvent>()
            .add_systems(Update, ensure_fsm_vitals)
            // Em [`AiMode::Service`] não há `sense_ai`: sem este dreno o
            // `SenseBus` crescia sem limite. Em `Full` corre depois do
            // `sense_ai`, que já consumiu os eventos do frame.
            .add_systems(
                Update,
                crate::senses::drain_sense_bus
                    .after(crate::senses::hear_combat)
                    .after(sense_ai),
            )
            // O consumidor único do [`AiLocomotion`] corre DEPOIS de todos os
            // produtores do `Update` (a FSM no [`SimpleAiPlugin`], a fila de
            // comandos Luau no host de scripts) e ANTES da propagação de
            // transforms, para o passo do frame chegar ao `GlobalTransform`
            // do mesmo frame.
            .add_systems(
                bevy::app::PostUpdate,
                timed(Group::Ai, apply_ai_locomotion)
                    .in_set(AiLocomotionSystems)
                    .before(bevy::transform::TransformSystems::Propagate),
            );
    }
}

/// FSM simples da engine (wander/alert/chase/search). Precisa do
/// [`AiServicePlugin`] para os sentidos, os vitais e o movimento.
pub struct SimpleAiPlugin;

impl Plugin for SimpleAiPlugin {
    fn build(&self, app: &mut App) {
        // O dreno do serviço está ordenado `.after(sense_ai)`, mas o sistema
        // registado é o `enemy_ai` (outra função): sem esta aresta o dreno
        // podia correr antes e a FSM nativa ficava surda nesse frame.
        app.add_systems(
            Update,
            timed(Group::Ai, enemy_ai).before(crate::senses::drain_sense_bus),
        );
    }
}

/// Plugin completo de sempre: serviço + FSM simples.
///
/// [`AiPlugin`] = [`AiServicePlugin`] + [`SimpleAiPlugin`]; não duplica
/// mensagens nem sistemas partilhados.
pub struct AiPlugin;

impl Plugin for AiPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((AiServicePlugin, SimpleAiPlugin));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::GroundQuery;

    /// Minimal headless app with just the locomotion consumer and a hand-driven
    /// clock. No ground source: the integrator leaves Y alone, which is what we
    /// want when the subject is XZ velocity and yaw.
    fn locomotion_app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins.build().disable::<bevy::time::TimePlugin>())
            .add_plugins(bevy::transform::TransformPlugin);
        app.init_resource::<Time>();
        app.add_systems(
            PostUpdate,
            apply_ai_locomotion.before(bevy::transform::TransformSystems::Propagate),
        );
        app
    }

    fn tick(app: &mut App, millis: u64) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_millis(millis));
        app.update();
    }

    /// Yaw never moves faster than the profile allows. Before this, every
    /// wander retarget span the creature through 180° inside one frame.
    #[test]
    fn test_yaw_never_turns_faster_than_the_profile_allows() {
        let mut app = locomotion_app();
        let profile = LocomotionProfile::authored(1.5, 4.0);
        // Already at speed, heading -Z; the desire is a full 180° reversal.
        let mut loco = AiLocomotion::default();
        loco.velocity = Vec2::new(0.0, -4.0);
        let entity = app
            .world_mut()
            .spawn((Transform::from_xyz(0.0, 0.0, 0.0), loco, profile))
            .id();

        let dt = 0.05_f32;
        let mut previous = app
            .world()
            .entity(entity)
            .get::<Transform>()
            .unwrap()
            .rotation;
        for _ in 0..40 {
            app.world_mut()
                .entity_mut(entity)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .drive(Vec2::new(0.0, 4.0));
            tick(&mut app, (dt * 1000.0) as u64);
            let now = app
                .world()
                .entity(entity)
                .get::<Transform>()
                .unwrap()
                .rotation;
            let swept = previous.angle_between(now);
            assert!(
                swept <= profile.turn_rate * dt + 1e-3,
                "yaw swept {swept:.3} rad in one frame, cap is {:.3}",
                profile.turn_rate * dt
            );
            previous = now;
        }
        // And it does get there: a capped turn is still a turn.
        let facing = previous * Vec3::Z;
        assert!(
            facing.z > 0.9,
            "after 2 s the body faces +Z, got {facing:?}"
        );
    }

    /// Velocity ramps at the profile's acceleration instead of jumping to the
    /// desire on the first frame — the step function into the animation's
    /// own low-pass is what made clips lag the body on every start.
    #[test]
    fn test_velocity_ramps_instead_of_jumping_to_the_desire() {
        let mut app = locomotion_app();
        let profile = LocomotionProfile::authored(1.5, 4.0);
        let entity = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 0.0, 0.0),
                AiLocomotion::default(),
                profile,
            ))
            .id();

        let dt = 0.05_f32;
        app.world_mut()
            .entity_mut(entity)
            .get_mut::<AiLocomotion>()
            .unwrap()
            .drive(Vec2::new(4.0, 0.0));
        tick(&mut app, 50);
        let speed = app
            .world()
            .entity(entity)
            .get::<AiLocomotion>()
            .unwrap()
            .speed();
        assert!(
            (speed - profile.accel * dt).abs() < 1e-3,
            "first frame reaches accel·dt = {:.2} m/s, got {speed:.2}",
            profile.accel * dt
        );

        // Keep driving: it converges on the desire and stays there.
        for _ in 0..20 {
            app.world_mut()
                .entity_mut(entity)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .drive(Vec2::new(4.0, 0.0));
            tick(&mut app, 50);
        }
        let speed = app
            .world()
            .entity(entity)
            .get::<AiLocomotion>()
            .unwrap()
            .speed();
        assert!(
            (speed - 4.0).abs() < 1e-3,
            "settles at 4 m/s, got {speed:.2}"
        );

        // Stop driving: it coasts down instead of freezing mid-stride.
        for _ in 0..20 {
            tick(&mut app, 50);
        }
        let speed = app
            .world()
            .entity(entity)
            .get::<AiLocomotion>()
            .unwrap()
            .speed();
        assert_eq!(speed, 0.0, "an undriven character comes to a stop");
    }

    /// The rule that kills "anda de lado": a look-at issued while the body is
    /// moving does not steal the facing. Stopped, it does.
    #[test]
    fn test_a_look_at_only_wins_when_the_body_is_stopped() {
        let mut app = locomotion_app();
        let profile = LocomotionProfile::authored(1.5, 4.0);
        let entity = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 0.0, 0.0),
                AiLocomotion::default(),
                profile,
            ))
            .id();

        // Walking along +X while being told to look along +Z, every frame —
        // exactly what the scripts do with move_towards + face_player.
        for _ in 0..60 {
            let mut entity_mut = app.world_mut().entity_mut(entity);
            let mut loco = entity_mut.get_mut::<AiLocomotion>().unwrap();
            loco.drive(Vec2::new(3.0, 0.0));
            loco.look_at(Vec2::new(0.0, 1.0));
            tick(&mut app, 50);
        }
        let facing = app
            .world()
            .entity(entity)
            .get::<Transform>()
            .unwrap()
            .rotation
            * Vec3::Z;
        assert!(
            facing.x > 0.9,
            "a moving body faces where it goes (+X), got {facing:?}"
        );

        // Now stop and keep asking to look along +Z: the look-at takes over.
        for _ in 0..60 {
            app.world_mut()
                .entity_mut(entity)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .look_at(Vec2::new(0.0, 1.0));
            tick(&mut app, 50);
        }
        let facing = app
            .world()
            .entity(entity)
            .get::<Transform>()
            .unwrap()
            .rotation
            * Vec3::Z;
        assert!(
            facing.z > 0.9,
            "a stopped body honours the look-at (+Z), got {facing:?}"
        );
    }

    /// A producer that knows where it is going says so, and the stated goal is
    /// what the navigation bridge paths to. Without it the only thing a
    /// pathfinder could aim at is a point on the straight line — which is the
    /// line the wall is on.
    #[test]
    fn a_stated_destination_survives_into_the_goal() {
        let mut loco = AiLocomotion::default();
        assert_eq!(loco.goal(), None, "nada pedido, nada declarado");

        loco.drive_to(Vec2::ZERO, Vec2::new(30.0, 0.0), 4.0, 0.05);
        assert_eq!(loco.goal(), Some(Vec2::new(30.0, 0.0)));
        assert!(
            (loco.desired().length() - 4.0).abs() < 1e-4,
            "pede a velocidade pedida"
        );
        assert!(loco.desired().x > 0.0, "aponta ao destino");

        // Arrival: never overshoot, and the goal stays stated so the bridge
        // knows the character is still trying to get there.
        loco.drive_to(Vec2::new(29.95, 0.0), Vec2::new(30.0, 0.0), 4.0, 0.05);
        assert!(
            loco.desired().length() <= 4.0 + 1e-4,
            "a chegada nunca pede mais do que fecha o intervalo"
        );

        // A bare velocity clears it — `viber.move_by` has no destination to
        // state, and inventing one would path to a lie.
        loco.drive(Vec2::new(1.0, 0.0));
        assert_eq!(loco.goal(), None);
    }

    /// A child of a translated group moves in WORLD space and keeps its local
    /// transform consistent — the townsfolk live under `<Group name="city">`.
    #[test]
    fn test_a_parented_character_moves_in_world_space() {
        let mut app = locomotion_app();
        let parent = app
            .world_mut()
            .spawn(Transform::from_xyz(100.0, 5.0, -50.0))
            .id();
        let child = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 0.0, 0.0),
                AiLocomotion::default(),
                LocomotionProfile::authored(1.5, 4.0),
            ))
            .id();
        app.world_mut().entity_mut(parent).add_child(child);
        app.update(); // propagate once so the child has a GlobalTransform

        for _ in 0..40 {
            app.world_mut()
                .entity_mut(child)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .drive(Vec2::new(2.0, 0.0));
            tick(&mut app, 50);
        }
        let local = app
            .world()
            .entity(child)
            .get::<Transform>()
            .unwrap()
            .translation;
        let world = app
            .world()
            .entity(child)
            .get::<GlobalTransform>()
            .unwrap()
            .translation();
        assert!(
            local.x > 1.0,
            "the child advanced, local x = {:.2}",
            local.x
        );
        assert!(
            (world.x - (100.0 + local.x)).abs() < 1e-3,
            "world x tracks the parent offset: {world:?} vs local {local:?}"
        );
    }

    #[test]
    fn test_default_enemy_creature_values() {
        let enemy = EnemyCreature::default();
        assert_eq!(enemy.speed, 2.0);
        assert_eq!(enemy.aggro_radius, 18.0);
        assert_eq!(enemy.attack_radius, 2.2);
        assert_eq!(enemy.home, None, "home latches to the spawn on first tick");
        assert_eq!(enemy.state, EnemyState::Wander);
    }

    #[test]
    fn test_wander_target_is_deterministic_and_bounded() {
        let home = Vec2::new(40.0, -12.0);
        let a = wander_target(home, WANDER_RADIUS, 7);
        let b = wander_target(home, WANDER_RADIUS, 7);
        assert_eq!(a, b, "same seed → same patrol point");
        let c = wander_target(home, WANDER_RADIUS, 8);
        assert_ne!(a, c, "different seed → different patrol point");
        for target in [a, b, c] {
            assert!(
                (target - home).length() <= WANDER_RADIUS + 1e-3,
                "target {target:?} outside the patrol disc around {home:?}"
            );
        }
    }

    #[test]
    fn test_enemy_next_state_hysteresis() {
        let aggro = 18.0;
        let deaggro = aggro * DEAGGRO_HYSTERESIS; // 32.4
        // Inside aggro: either state engages the chase.
        assert_eq!(
            enemy_next_state(5.0, EnemyState::Wander, aggro, deaggro),
            EnemyState::Chase
        );
        assert_eq!(
            enemy_next_state(5.0, EnemyState::Chase, aggro, deaggro),
            EnemyState::Chase
        );
        // Hysteresis band (aggro..deaggro): state is sticky.
        let mid = (aggro + deaggro) * 0.5;
        assert_eq!(
            enemy_next_state(mid, EnemyState::Wander, aggro, deaggro),
            EnemyState::Wander
        );
        assert_eq!(
            enemy_next_state(mid, EnemyState::Chase, aggro, deaggro),
            EnemyState::Chase
        );
        // Past deaggro the chase drops; wander never engages far away.
        assert_eq!(
            enemy_next_state(60.0, EnemyState::Chase, aggro, deaggro),
            EnemyState::Wander
        );
        assert_eq!(
            enemy_next_state(60.0, EnemyState::Wander, aggro, deaggro),
            EnemyState::Wander
        );
        // No player → infinite distance never aggros.
        assert_eq!(
            enemy_next_state(f32::INFINITY, EnemyState::Wander, aggro, deaggro),
            EnemyState::Wander
        );
    }

    #[test]
    fn test_clamp_to_world_scales_xz_and_keeps_y() {
        let inside = clamp_to_world(Vec3::new(5.0, 3.0, -7.0), 100.0);
        assert_eq!(
            inside,
            Vec3::new(5.0, 3.0, -7.0),
            "inside the disc: untouched"
        );
        let outside = clamp_to_world(Vec3::new(30.0, 2.0, 40.0), 50.0);
        assert_eq!(outside.y, 2.0, "height passes through");
        let clamped_xz = Vec2::new(outside.x, outside.z);
        assert!(
            (clamped_xz.length() - 50.0).abs() < 1e-4,
            "XZ rescaled onto the limit: {clamped_xz:?}"
        );
        assert!(
            Vec2::new(30.0, 40.0).angle_to(clamped_xz).abs() < 1e-4,
            "direction preserved"
        );
        let zeroed = clamp_to_world(Vec3::new(9.0, 1.0, 9.0), 0.0);
        assert_eq!(
            Vec2::new(zeroed.x, zeroed.z),
            Vec2::ZERO,
            "limit 0 zeroes XZ"
        );
    }

    #[test]
    fn test_enemy_seed_varies_per_entity_and_pick() {
        assert_eq!(enemy_seed(3, 2), enemy_seed(3, 2), "deterministic");
        assert_ne!(enemy_seed(3, 2), enemy_seed(4, 2));
        assert_ne!(enemy_seed(3, 2), enemy_seed(3, 3));
    }

    /// Chão plano de teste: um disco de raio fixo a altura 0 — cobre o snap
    /// do Y, o clamp da borda e o "fora do heightfield" sem terreno real.
    struct FlatDisc {
        radius: f32,
    }

    impl GroundQuery for FlatDisc {
        fn world_radius(&self) -> Option<f32> {
            Some(self.radius)
        }

        fn in_field(&self, x: f32, z: f32) -> bool {
            (x * x + z * z).sqrt() <= self.radius
        }

        fn surface_below(&self, _x: f32, _z: f32, _from_y: f32) -> Option<f32> {
            Some(0.0)
        }
    }

    /// Headless end-to-end: [`AiPlugin`] over a flat disc ground, one
    /// wanderer and one player inside the aggro radius. Sem script não há
    /// perseguição: a criatura fica onde nasceu, agarrada ao chão.
    #[test]
    fn test_enemy_ai_chases_player_over_terrain_headless() {
        let mut app = App::new();
        // TimePlugin is disabled: it would overwrite the clock with real
        // (microscopic) deltas every frame; we advance `Time` by hand instead.
        app.add_plugins(MinimalPlugins.build().disable::<bevy::time::TimePlugin>())
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(AiPlugin);
        app.init_resource::<Time>();
        app.insert_resource(Ground::new(FlatDisc { radius: 64.0 }));

        app.world_mut()
            .spawn((Player::default(), Transform::from_xyz(5.0, 0.0, 0.0)));
        app.world_mut()
            .spawn((EnemyCreature::default(), Transform::from_xyz(0.0, 0.0, 0.0)));

        // 20 × 0.25 s = 5 simulated seconds — enough to close 2.8 m at 2 m/s.
        for _ in 0..20 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(250));
            app.update();
        }

        let world = app.world_mut();
        let mut q = world.query::<(Entity, &EnemyCreature, &Transform)>();
        let (entity, enemy, transform) = q
            .iter(world)
            .next()
            .expect("enemy alive with its components");
        assert_eq!(
            enemy.state,
            EnemyState::Wander,
            "sem script não há perseguição"
        );
        let pos = transform.translation;
        assert!(
            pos.xz().distance(Vec2::ZERO) < 0.05,
            "a criatura fica onde nasceu, agora {pos:?}"
        );
        assert!(world.get::<WanderState>(entity).is_none());
    }

    /// Mais inimigos com o herói no cone do que raios por frame: quem fica
    /// sem raio mantém a visão anterior. Antes passava a "não vi" e a
    /// perseguição piscava Chase → Search → Chase.
    #[test]
    fn test_chase_holds_when_the_ray_budget_runs_out() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins.build().disable::<bevy::time::TimePlugin>())
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(AiPlugin);
        app.init_resource::<Time>();
        app.insert_resource(Ground::new(FlatDisc { radius: 64.0 }));
        app.world_mut()
            .spawn((Player::default(), Transform::from_xyz(0.0, 0.0, 0.0)));
        let count = crate::senses::SENSE_RAYS_PER_FRAME * 2;
        for k in 0..count {
            let x = k as f32 * 0.6 - count as f32 * 0.3;
            app.world_mut().spawn((
                EnemyCreature::default(),
                Transform::from_xyz(x, 0.0, -12.0),
            ));
        }
        let step = |app: &mut App| {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(16));
            app.update();
        };
        // Todos acabam a perseguir (alerta de 0,4 s, cursor a rodar).
        for _ in 0..60 {
            step(&mut app);
        }
        for frame in 0..30 {
            step(&mut app);
            let world = app.world_mut();
            let mut q = world.query::<&EnemyCreature>();
            let states: Vec<EnemyState> = q.iter(world).map(|e| e.state).collect();
            assert!(
                states.iter().all(|s| *s == EnemyState::Chase),
                "frame {frame}: {states:?}"
            );
        }
    }

    /// Um ruído publicado antes do frame chega à FSM nativa: o dreno do
    /// `SenseBus` corre depois do `enemy_ai`, não numa ordem qualquer.
    #[test]
    fn test_native_fsm_hears_a_noise_before_the_bus_is_drained() {
        for _ in 0..8 {
            let mut app = App::new();
            app.add_plugins(MinimalPlugins.build().disable::<bevy::time::TimePlugin>())
                .add_plugins(bevy::transform::TransformPlugin)
                .add_plugins(AiPlugin);
            app.init_resource::<Time>();
            app.insert_resource(Ground::new(FlatDisc { radius: 64.0 }));
            let enemy = app
                .world_mut()
                .spawn((EnemyCreature::default(), Transform::from_xyz(0.0, 0.0, 0.0)))
                .id();
            // 1.º frame: nasce a SenseMemory.
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(16));
            app.update();
            app.world_mut()
                .write_message(crate::senses::HeardNoise {
                    pos: Vec3::new(4.0, 0.0, 0.0),
                    loudness: crate::senses::HEAR_SHOT,
                });
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(16));
            app.update();
            let state = app.world().get::<EnemyCreature>(enemy).unwrap().state;
            assert_eq!(state, EnemyState::Alert, "o ruído a 4 m não foi ouvido");
        }
    }

    /// Same world, no player: the creature stays a wanderer, moves at the
    /// wander pace and never strays past its patrol radius.
    #[test]
    fn test_enemy_ai_wanders_without_a_player_headless() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins.build().disable::<bevy::time::TimePlugin>())
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(AiPlugin);
        app.init_resource::<Time>();
        app.insert_resource(Ground::new(FlatDisc { radius: 64.0 }));
        let home = Vec2::new(40.0, -30.0);
        // Enemy B patrols around an in-world home…
        app.world_mut().spawn((
            EnemyCreature {
                home: Some(home),
                ..EnemyCreature::default()
            },
            Transform::from_xyz(home.x, 0.0, home.y),
        ));
        // …enemy A spawns outside the world disc to exercise clamp_to_world:
        // it ends up on the border, which is by design farther than the
        // patrol radius from its home.
        let outside = Vec2::new(200.0, 200.0);
        app.world_mut().spawn((
            EnemyCreature {
                home: Some(outside),
                ..EnemyCreature::default()
            },
            Transform::from_xyz(outside.x, 0.0, outside.y),
        ));

        // 30 × 0.25 s = 7.5 simulated seconds of patrol (two retargets).
        for _ in 0..30 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(250));
            app.update();
        }

        let world = app.world_mut();
        let mut q = world.query::<(&EnemyCreature, &Transform)>();
        let mut border = None;
        let mut patroller = None;
        for (enemy, transform) in q.iter(world) {
            if enemy.home == Some(outside) {
                border = Some((enemy, transform));
            } else {
                patroller = Some((enemy, transform));
            }
        }
        let (border_enemy, border_transform) = border.expect("border enemy alive");
        let (patrol_enemy, patrol_transform) = patroller.expect("patrolling enemy alive");
        assert_eq!(
            border_enemy.state,
            EnemyState::Wander,
            "no player → never chases"
        );
        assert_eq!(
            patrol_enemy.state,
            EnemyState::Wander,
            "no player → never chases"
        );

        assert_eq!(patrol_enemy.home, Some(home));
        let pos = Vec2::new(
            patrol_transform.translation.x,
            patrol_transform.translation.z,
        );
        assert!(
            pos.distance(home) < 0.05,
            "sem script não patrulha: {pos:?}"
        );
        let border_pos = Vec2::new(
            border_transform.translation.x,
            border_transform.translation.z,
        );
        assert!(
            border_pos.distance(outside) < 0.05,
            "sem script não é puxada para o disco: {border_pos:?}"
        );
    }

    #[test]
    fn test_locomotion_slides_around_static_rock_colliders_instead_of_entering() {
        let mut app = locomotion_app();
        let rock_radius = 0.80_f32;
        let rock = avian3d::prelude::Collider::cylinder(rock_radius, 0.80);
        app.world_mut().spawn((
            Transform::from_xyz(0.0, 0.40, 0.0),
            GlobalTransform::from(Transform::from_xyz(0.0, 0.40, 0.0)),
            rock,
        ));
        let enemy = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.15, 0.0, -2.0),
                GlobalTransform::from(Transform::from_xyz(0.15, 0.0, -2.0)),
                AiLocomotion::default(),
                LocomotionProfile::authored(1.0, 4.0),
            ))
            .id();

        for _ in 0..80 {
            app.world_mut()
                .entity_mut(enemy)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .drive(Vec2::new(0.0, 4.0));
            tick(&mut app, 25);
            let pos = app
                .world()
                .entity(enemy)
                .get::<Transform>()
                .unwrap()
                .translation;
            let dist_xz = Vec2::new(pos.x, pos.z).length();
            assert!(
                dist_xz >= rock_radius + 0.34,
                "enemy entered rock collider: pos={pos:?} (dist_xz={dist_xz:.3})"
            );
        }
        let end_pos = app
            .world()
            .entity(enemy)
            .get::<Transform>()
            .unwrap()
            .translation;
        assert!(
            end_pos.z > 0.5,
            "enemy slid past the rock instead of getting stuck: end_pos={end_pos:?}"
        );
    }

    #[test]
    fn test_locomotion_ignores_own_child_body_collider_and_dynamic_bodies() {
        let mut app = locomotion_app();
        let npc = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 0.0, 0.0),
                GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 0.0)),
                AiLocomotion::default(),
                LocomotionProfile::authored(1.1, 10.0),
            ))
            .id();
        // Exact `#NpcBody` geometry as a child entity (even without the marker).
        app.world_mut().spawn((
            ChildOf(npc),
            Transform::IDENTITY,
            GlobalTransform::IDENTITY,
            avian3d::prelude::RigidBody::Static,
            avian3d::prelude::Collider::compound(vec![(
                Vec3::Y * 0.85,
                Quat::IDENTITY,
                avian3d::prelude::Collider::capsule(0.32, 0.86),
            )]),
        ));
        // Nearby dynamic body (e.g. a `PuppetBody` limb).
        app.world_mut().spawn((
            Transform::from_xyz(0.0, 0.5, 0.15),
            GlobalTransform::from(Transform::from_xyz(0.0, 0.5, 0.15)),
            avian3d::prelude::RigidBody::Dynamic,
            avian3d::prelude::Collider::capsule(0.12, 0.4),
        ));

        let mut prev = Vec3::ZERO;
        for _ in 0..20 {
            app.world_mut()
                .entity_mut(npc)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .drive(Vec2::new(0.0, 1.1));
            tick(&mut app, 16);
            let pos = app
                .world()
                .entity(npc)
                .get::<Transform>()
                .unwrap()
                .translation;
            let step = (pos - prev).length();
            assert!(
                step < 0.03,
                "NPC must walk smoothly (~0.018 m/frame), not self-eject: step={step:.3}, pos={pos:?}"
            );
            prev = pos;
        }
        assert!(
            prev.z > 0.20 && prev.z < 0.45 && prev.x.abs() < 1e-4,
            "NPC walked straight at ~1.1 m/s for 0.32s: end={prev:?}"
        );
    }

    #[test]
    fn test_locomotion_ignores_character_body_collider_marker() {
        let mut app = locomotion_app();
        app.world_mut().spawn((
            Transform::from_xyz(0.0, 0.0, 0.2),
            GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 0.2)),
            bevy_ext_core::CharacterBodyCollider,
            avian3d::prelude::RigidBody::Static,
            avian3d::prelude::Collider::compound(vec![(
                Vec3::Y * 0.85,
                Quat::IDENTITY,
                avian3d::prelude::Collider::capsule(0.32, 0.86),
            )]),
        ));
        let npc = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 0.0, 0.0),
                GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 0.0)),
                AiLocomotion::default(),
                LocomotionProfile::authored(1.1, 10.0),
            ))
            .id();

        app.world_mut()
            .entity_mut(npc)
            .get_mut::<AiLocomotion>()
            .unwrap()
            .drive(Vec2::new(0.0, 1.1));
        tick(&mut app, 16);
        let pos = app
            .world()
            .entity(npc)
            .get::<Transform>()
            .unwrap()
            .translation;
        assert!(
            pos.length() < 0.03,
            "CharacterBodyCollider must not teleport AI movers: pos={pos:?}"
        );
    }

    /// Uma caixa fechada como trimesh (12 triângulos, normais para fora): a
    /// forma das paredes e dos cascos do mundo.
    fn box_trimesh(half: Vec3) -> avian3d::prelude::Collider {
        let (x, y, z) = (half.x, half.y, half.z);
        let vertices = vec![
            [-x, -y, -z],
            [x, -y, -z],
            [x, y, -z],
            [-x, y, -z],
            [-x, -y, z],
            [x, -y, z],
            [x, y, z],
            [-x, y, z],
        ]
        .into_iter()
        .map(Vec3::from)
        .collect();
        let indices = vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [2, 3, 7],
            [2, 7, 6],
            [0, 4, 7],
            [0, 7, 3],
            [1, 2, 6],
            [1, 6, 5],
        ];
        avian3d::prelude::Collider::trimesh(vertices, indices)
    }

    fn obstacle(app: &mut App, at: Vec3, collider: avian3d::prelude::Collider) {
        app.world_mut().spawn((
            Transform::from_translation(at),
            GlobalTransform::from(Transform::from_translation(at)),
            collider,
        ));
    }

    fn walker(app: &mut App, at: Vec3, body: Option<AiBody>) -> Entity {
        let mut entity = app.world_mut().spawn((
            Transform::from_translation(at),
            GlobalTransform::from(Transform::from_translation(at)),
            AiLocomotion::default(),
            LocomotionProfile::authored(1.0, 4.0),
        ));
        if let Some(body) = body {
            entity.insert(body);
        }
        entity.id()
    }

    /// Anda `frames` frames a pedir `desire`: a posição em cada um e quantos
    /// metros deu desde o anterior.
    fn walk(
        app: &mut App,
        walker: Entity,
        desire: Vec2,
        millis: u64,
        frames: usize,
    ) -> Vec<(Vec3, f32)> {
        let mut out = Vec::with_capacity(frames);
        let mut prev = app
            .world()
            .entity(walker)
            .get::<Transform>()
            .unwrap()
            .translation;
        for _ in 0..frames {
            app.world_mut()
                .entity_mut(walker)
                .get_mut::<AiLocomotion>()
                .unwrap()
                .drive(desire);
            tick(app, millis);
            let pos = app
                .world()
                .entity(walker)
                .get::<Transform>()
                .unwrap()
                .translation;
            out.push((pos, (pos - prev).length()));
            prev = pos;
        }
        out
    }

    /// Uma parede fina de trimesh à frente, a passos de 10 cm: o corpo pára à
    /// distância do raio e nunca entra — colado a ela, frame após frame.
    #[test]
    fn test_locomotion_stops_short_of_a_thin_wall_and_never_enters_it() {
        let mut app = locomotion_app();
        let face = -0.025_f32;
        obstacle(
            &mut app,
            Vec3::new(0.0, 1.0, 0.0),
            box_trimesh(Vec3::new(3.0, 1.0, 0.025)),
        );
        let npc = walker(&mut app, Vec3::new(0.2, 0.0, -2.0), None);
        let steps = walk(&mut app, npc, Vec2::new(0.0, 4.0), 25, 60);
        for (k, (pos, step)) in steps.iter().enumerate() {
            assert!(
                pos.z <= face - AI_BODY_RADIUS + 0.03,
                "frame {k}: entrou na zona da parede: {pos:?}"
            );
            assert!(*step <= 0.1 + 0.03, "frame {k}: passo de {step:.3} m");
        }
        let (last, step) = steps[steps.len() - 1];
        assert!(
            last.z < -0.3 && step < 1e-3,
            "fica bloqueado à frente da parede: {last:?}, passo {step:.4}"
        );
    }

    /// Uma muralha de 60 m com o centro a 25 m do NPC: a face está à frente
    /// dele. Pelo centro (o índice antigo) a muralha ficava fora da vizinhança
    /// de 16 m e o NPC atravessava-a.
    #[test]
    fn test_locomotion_is_blocked_by_a_long_wall_whose_centre_is_far() {
        let mut app = locomotion_app();
        let face = -0.025_f32;
        obstacle(
            &mut app,
            Vec3::new(25.0, 1.0, 0.0),
            box_trimesh(Vec3::new(30.0, 1.0, 0.025)),
        );
        let npc = walker(&mut app, Vec3::new(0.0, 0.0, -2.0), None);
        let steps = walk(&mut app, npc, Vec2::new(0.0, 4.0), 25, 60);
        for (k, (pos, _)) in steps.iter().enumerate() {
            assert!(
                pos.z <= face - AI_BODY_RADIUS + 0.03,
                "frame {k}: atravessou a muralha comprida: {pos:?}"
            );
        }
    }

    #[test]
    fn moved_wall_blocks_before_physics_refreshes_its_aabb() {
        let mut app = locomotion_app();
        let old = Vec3::new(8.0, 1.0, 0.0);
        let wall = app
            .world_mut()
            .spawn((
                Transform::from_translation(old),
                GlobalTransform::from_translation(old),
                box_trimesh(Vec3::new(2.0, 1.0, 0.025)),
                avian3d::prelude::ColliderAabb {
                    min: old - Vec3::splat(2.0),
                    max: old + Vec3::splat(2.0),
                },
            ))
            .id();
        tick(&mut app, 25);
        app.world_mut()
            .get_mut::<Transform>(wall)
            .unwrap()
            .translation
            .x = 0.0;
        tick(&mut app, 25);
        let npc = walker(&mut app, Vec3::new(0.0, 0.0, -2.0), None);
        for (pos, _) in walk(&mut app, npc, Vec2::new(0.0, 4.0), 25, 60) {
            assert!(pos.z <= -AI_BODY_RADIUS + 0.03, "atravessou: {pos:?}");
        }
    }

    /// Quem nasce dentro de uma parede de trimesh sai pela face mais próxima,
    /// aos poucos — nunca um salto — e depois anda livre.
    #[test]
    fn test_locomotion_leaves_a_wall_it_started_inside_little_by_little() {
        let mut app = locomotion_app();
        // A parede ocupa z ∈ [0.95, 1.05]; a sonda nasce 4 cm dentro da face de trás.
        obstacle(
            &mut app,
            Vec3::new(0.0, 1.0, 1.0),
            box_trimesh(Vec3::new(3.0, 1.0, 0.05)),
        );
        let npc = walker(&mut app, Vec3::new(0.0, 0.0, 0.99), None);
        let steps = walk(&mut app, npc, Vec2::new(1.0, 0.0), 16, 60);
        let (last, _) = steps[steps.len() - 1];
        for (k, (pos, step)) in steps.iter().enumerate() {
            assert!(
                *step <= 1.0 * 0.016 + AI_DEPENETRATE_STEP + 0.01,
                "frame {k}: salto de {step:.3} m ({pos:?})"
            );
        }
        assert!(
            last.z <= 0.95 - AI_BODY_RADIUS + 0.03,
            "saiu para o lado de onde estava, à distância do raio: {last:?}"
        );
        assert!(last.x > 0.5, "e seguiu a andar: {last:?}");
    }

    /// No interior de um casco fechado (uma sala) ninguém é expulso: anda-se lá
    /// dentro, e as paredes bloqueiam também desse lado. O antigo ramo «dentro»
    /// atirava o corpo para a superfície mais próxima — os saltos de vários
    /// metros num frame.
    #[test]
    fn test_locomotion_does_not_eject_a_body_from_the_interior_of_a_shell() {
        let mut app = locomotion_app();
        obstacle(
            &mut app,
            Vec3::new(0.0, 1.5, 0.0),
            box_trimesh(Vec3::new(3.0, 1.5, 3.0)),
        );
        let npc = walker(&mut app, Vec3::ZERO, None);
        let steps = walk(&mut app, npc, Vec2::new(1.0, 0.0), 16, 60);
        let (last, _) = steps[steps.len() - 1];
        for (k, (pos, step)) in steps.iter().enumerate() {
            assert!(
                *step < 0.03,
                "frame {k}: passo de {step:.3} m — foi expulso ({pos:?})"
            );
        }
        assert!(last.x > 0.5, "andou lá dentro: {last:?}");

        // Já perto da parede de leste (x = 3), a andar para ela: bloqueia, sem sair.
        let npc = walker(&mut app, Vec3::new(2.5, 0.0, 0.0), None);
        let steps = walk(&mut app, npc, Vec2::new(1.0, 0.0), 25, 60);
        for (k, (pos, step)) in steps.iter().enumerate() {
            assert!(
                pos.x <= 3.0 - AI_BODY_RADIUS + 0.03,
                "frame {k}: entrou na parede por dentro: {pos:?}"
            );
            assert!(
                *step <= 0.025 + 0.03,
                "frame {k}: passo de {step:.3} m ({pos:?})"
            );
        }
        let (last, step) = steps[steps.len() - 1];
        assert!(
            last.z.abs() < 1e-3 && step < 1e-3,
            "fica bloqueado por dentro: {last:?}, passo {step:.4}"
        );
    }

    /// No interior de uma forma convexa (o casulo de um hull, uma caixa) é
    /// livre: quem lá nasceu anda e sai, sem ser expulso.
    #[test]
    fn test_locomotion_leaves_the_interior_of_a_convex_shape_freely() {
        let mut app = locomotion_app();
        obstacle(
            &mut app,
            Vec3::new(0.0, 1.0, 0.0),
            avian3d::prelude::Collider::cuboid(4.0, 2.0, 4.0),
        );
        // A 20 cm da face de +z (z = 2), por dentro, a andar para fora.
        let npc = walker(&mut app, Vec3::new(0.0, 0.0, 1.8), None);
        let steps = walk(&mut app, npc, Vec2::new(0.0, 1.0), 25, 60);
        for (k, (pos, step)) in steps.iter().enumerate() {
            assert!(
                *step <= 0.025 + AI_DEPENETRATE_STEP + 0.01,
                "frame {k}: passo de {step:.3} m — foi expulso ou travado ({pos:?})"
            );
        }
        let (last, _) = steps[steps.len() - 1];
        assert!(last.z > 2.2, "saiu pela face por onde andava: {last:?}");
    }

    /// O corpo é o do [`AiBody`]: um urso de 0,60 m de raio pára mais longe da
    /// mesma rocha do que um humano, e o corpo escala com o transform.
    #[test]
    fn test_ai_body_decides_the_clearance_and_scales() {
        assert_eq!(AiBody::default(), AiBody::HUMAN);
        let bear = AiBody::HUMAN.scaled(Vec3::new(0.6 / AI_BODY_RADIUS, 1.0, 0.6 / AI_BODY_RADIUS));
        assert!((bear.radius - 0.6).abs() < 1e-5 && (bear.waist - AI_WAIST_HEIGHT).abs() < 1e-5);
        let cub = AiBody::HUMAN.scaled(Vec3::splat(0.62));
        assert!((cub.radius - AI_BODY_RADIUS * 0.62).abs() < 1e-5);
        // Sem medidas é o humano padrão.
        assert_eq!(
            AiBody {
                radius: 0.0,
                waist: 0.0,
                band: 0.0
            }
            .scaled(Vec3::ONE),
            AiBody::HUMAN
        );
        assert_eq!(AiBody::HUMAN.scaled(Vec3::splat(f32::NAN)), AiBody::HUMAN);

        let rock_radius = 0.80_f32;
        for (body, clearance) in [(AiBody::HUMAN, AI_BODY_RADIUS), (bear, 0.6)] {
            let mut app = locomotion_app();
            obstacle(
                &mut app,
                Vec3::new(0.0, 0.5, 0.0),
                avian3d::prelude::Collider::cylinder(rock_radius, 1.0),
            );
            let npc = walker(&mut app, Vec3::new(0.0, 0.0, -3.0), Some(body));
            let steps = walk(&mut app, npc, Vec2::new(0.0, 3.0), 25, 60);
            for (k, (pos, _)) in steps.iter().enumerate() {
                assert!(
                    pos.xz().length() >= rock_radius + clearance - 0.04,
                    "raio {clearance}: frame {k}: entrou na rocha: {pos:?}"
                );
            }
            // Bloqueado de frente: ao fim de 1,5 s ainda está do lado de onde veio.
            let (last, _) = steps[steps.len() - 1];
            assert!(last.z < rock_radius, "passou para trás da rocha: {last:?}");
        }
    }
}
