//! Simulação pura e determinística do ciclo de vida dos edifícios.
//!
//! Sem dependências de GPU nem de física: recebe `BuildingState`,
//! `BuildingProfile`, `BuildingEnvelope` e `BuildingEnvironment`, avança o
//! tempo e devolve os eventos estruturais (peças soltas/caídas, rasgão de
//! telhado, incêndio, mudança de estágio de ruína).

use bevy::prelude::*;

use crate::anatomy::{BuildingEnvelope, DebrisKind, WallFace};
use crate::geo::Rng;
use crate::specs::BuildingProfile;
use crate::state::{
    BuildingBiomeClimate, BuildingEnvironment, BuildingState, RuinStage, baseline_detached_for,
    roof_integrity_for_ruin,
};

/// Tipo de dano aplicado a um edifício.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum DamageKind {
    Physical,
    Storm,
    Fire,
    Age,
    RoofTear,
}

/// Comandos externos para conduzir o estado de um edifício (gameplay, Lua, clima, QA).
#[derive(Message, Clone, Debug)]
pub enum BuildingCommand {
    /// Ateia fogo (ou aquece até à ignição) num edifício.
    Ignite { building: Entity, intensity: f32 },
    /// Aquece o edifício (tocha, feitiço, relâmpago); entra em ignição ao atingir `heat >= 1.0`.
    Heat { building: Entity, amount: f32 },
    /// Arrefece / apaga fogo (chuva, água, magia).
    Extinguish { building: Entity, amount: f32 },
    /// Repara a estrutura/telhado e opcionalmente apara trepadeiras e fuligem.
    Repair {
        building: Entity,
        amount: f32,
        clear_vines: bool,
    },
    /// Aplica dano estrutural com direção opcional de impacto.
    Damage {
        building: Entity,
        amount: f32,
        kind: DamageKind,
        impulse: Vec3,
    },
    /// Define directamente o nível de ruína (`0..1`), emitindo eventos se piorar.
    SetRuin { building: Entity, ruin: f32 },
    /// Define directamente a cobertura de trepadeiras (`0..1`).
    SetVines { building: Entity, vines: f32 },
    /// Arranca parte do telhado (`amount` em `0..1`), soltando telhas e vigas.
    TearRoof {
        building: Entity,
        amount: f32,
        wind_dir: Vec2,
    },
    /// Solta explicitamente uma peça (tijolo, telha, viga, portada, porta).
    DetachPart {
        building: Entity,
        kind: DebrisKind,
        impulse: Vec3,
    },
    /// Avança N dias de jogo em todos os edifícios activos (fast-forward / descanso / QA).
    AdvanceDays { days: f32 },
}

impl BuildingCommand {
    /// `false` quando um número do comando é NaN/infinito (um `0/0` num
    /// script). O `clamp` deixa o NaN passar e `(x + NaN).min(max)` dá `max`:
    /// um `TearRoof` assim arruinava o edifício inteiro, e o estado NaN/inf ia
    /// para o save como `null`, que já não volta a ler.
    pub fn is_finite(&self) -> bool {
        match self {
            Self::Ignite { intensity: v, .. }
            | Self::Heat { amount: v, .. }
            | Self::Extinguish { amount: v, .. }
            | Self::Repair { amount: v, .. }
            | Self::SetRuin { ruin: v, .. }
            | Self::SetVines { vines: v, .. }
            | Self::AdvanceDays { days: v } => v.is_finite(),
            Self::Damage {
                amount, impulse, ..
            } => amount.is_finite() && impulse.is_finite(),
            Self::TearRoof {
                amount, wind_dir, ..
            } => amount.is_finite() && wind_dir.is_finite(),
            Self::DetachPart { impulse, .. } => impulse.is_finite(),
        }
    }
}

/// Evento emitido sempre que uma peça do edifício se desprende e cai.
#[derive(Message, Clone, Debug)]
pub struct BuildingDetachEvent {
    pub building: Entity,
    /// Se `Some`, o sistema escolheu uma peça real filha (ex.: portada ou porta do prefab).
    pub part_entity: Option<Entity>,
    pub kind: DebrisKind,
    /// Posição inicial em espaço LOCAL do edifício.
    pub local_pos: Vec3,
    /// Rotação inicial em espaço LOCAL do edifício.
    pub local_rot: Quat,
    /// Impulso linear inicial em espaço LOCAL do edifício (m/s).
    pub local_impulse: Vec3,
    /// Semente para variação da malha/rotação.
    pub seed: u64,
    /// Carbonização da peça caída (`0..1`).
    pub char_level: f32,
}

/// Evento emitido quando o telhado sofre um rasgão relevante (ex.: invalidar
/// tampa de neve e abrir o `SnowShelter` para nevar lá dentro).
#[derive(Message, Clone, Debug)]
pub struct BuildingRoofBreachedEvent {
    pub building: Entity,
    pub old_integrity: f32,
    pub new_integrity: f32,
}

/// Natureza de um evento de incêndio num edifício.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FireEventKind {
    Ignited,
    Spread { target: Entity },
    Extinguished,
    BurnedOut,
    StructuralCollapse,
}

/// Evento emitido em transições de incêndio (ligado a `bevy_lights`, partículas e áudio).
#[derive(Message, Clone, Debug)]
pub struct BuildingFireEvent {
    pub building: Entity,
    pub kind: FireEventKind,
    pub intensity: f32,
}

/// Evento emitido quando um edifício muda de estágio discreto de ruína.
#[derive(Message, Clone, Debug)]
pub struct BuildingStageChangedEvent {
    pub building: Entity,
    pub from: RuinStage,
    pub to: RuinStage,
}

/// Resultado de um passo puro de simulação de um edifício.
#[derive(Default, Debug)]
pub struct StepOutcome {
    pub detaches: Vec<BuildingDetachEvent>,
    pub roof_breached: Option<BuildingRoofBreachedEvent>,
    pub fire_events: Vec<BuildingFireEvent>,
    pub stage_changed: Option<BuildingStageChangedEvent>,
}

/// Avança um edifício por `dt_secs` (segundos reais) e `delta_days` (dias de jogo).
pub fn step_building(
    entity: Entity,
    state: &mut BuildingState,
    profile: &BuildingProfile,
    envelope: &BuildingEnvelope,
    env: &BuildingEnvironment,
    dt_secs: f32,
    delta_days: f32,
) -> StepOutcome {
    step_building_with_biome(
        entity,
        state,
        profile,
        envelope,
        env,
        BuildingBiomeClimate::default(),
        dt_secs,
        delta_days,
    )
}

/// Como [`step_building`], modulando crescimento, degradação, fogo e neve pelo bioma local.
#[allow(clippy::too_many_arguments)]
pub fn step_building_with_biome(
    entity: Entity,
    state: &mut BuildingState,
    profile: &BuildingProfile,
    envelope: &BuildingEnvelope,
    env: &BuildingEnvironment,
    biome: BuildingBiomeClimate,
    dt_secs: f32,
    delta_days: f32,
) -> StepOutcome {
    let mut out = StepOutcome::default();
    if state.paused {
        return out;
    }

    let dt = dt_secs.clamp(0.0, 0.25);
    let days = delta_days.max(0.0);
    let old_stage = state.stage;
    let old_roof = state.roof_integrity;
    let was_burning = state.fire.is_burning();

    state.age_days += days;

    // 1. Humidade (chuva) e neve no telhado.
    let target_wet = env.rain.clamp(0.0, 1.0);
    let wet_speed = if target_wet > state.wetness {
        0.35
    } else {
        0.08
    };
    state.wetness += (target_wet - state.wetness) * (1.0 - (-wet_speed * dt).exp());

    let snow_from_depth = if env.snow_depth > 0.01 {
        ((env.snow_depth / 0.22).clamp(0.0, 1.0) * profile.snow_retention * state.roof_integrity)
            .clamp(0.0, 1.0)
    } else {
        0.0
    };
    let snow_cover = if state.fire.is_burning() {
        0.0
    } else {
        snow_from_depth.max(
            (biome.perennial_snow_floor * profile.snow_retention * state.roof_integrity)
                .clamp(0.0, 1.0),
        )
    };
    let snow_rate = if state.fire.is_burning() {
        1.2
    } else if env.temperature_c > 2.0 && biome.perennial_snow_floor <= 0.01 {
        0.15
    } else {
        0.4
    };
    state.snow += (snow_cover - state.snow) * (1.0 - (-snow_rate * dt).exp());
    if state.snow < 0.001 {
        state.snow = 0.0;
    }

    // 2. Ciclo de fogo (preparado para ignição, extinção por chuva e colapso).
    if state.fire.is_burning() || state.fire.heat > 0.0 {
        let rain_cool = env.rain * 0.45 + state.wetness * 0.12;
        let wind_fan = 1.0 + env.wind_strength * 0.65;

        if state.fire.is_burning() {
            let burn_dt = profile.burn_rate * biome.fire_mult.max(0.2) * wind_fan * dt;
            state.fire.fuel = (state.fire.fuel - burn_dt * 0.55 * state.fire.intensity).max(0.0);
            state.fire.char_level =
                (state.fire.char_level + burn_dt * 0.9 * state.fire.intensity).min(1.0);
            // Fogo queima trepadeiras e derrete neve.
            state.vines = (state.vines - burn_dt * 1.4 * state.fire.intensity).max(0.0);
            // Fogo danifica a estrutura e enfraquece o telhado.
            let fire_ruin = burn_dt * 0.42 * state.fire.intensity;
            state.ruin = (state.ruin + fire_ruin).min(profile.max_ruin);
            state.roof_integrity = (state.roof_integrity - fire_ruin * 1.45).max(0.0);

            if rain_cool > 0.16 {
                state.fire.intensity = (state.fire.intensity - rain_cool * dt * 0.55).max(0.0);
            } else if state.fire.fuel > 0.05 {
                let target = (0.35 + state.fire.fuel * 0.65).min(1.0);
                state.fire.intensity += (target - state.fire.intensity) * (dt * 0.25).min(1.0);
            } else {
                state.fire.intensity = (state.fire.intensity - dt * 0.18).max(0.0);
            }

            if !state.fire.is_burning() {
                state.fire.intensity = 0.0;
                state.fire.heat = 0.18;
                out.fire_events.push(BuildingFireEvent {
                    building: entity,
                    kind: if state.fire.fuel <= 0.05 {
                        FireEventKind::BurnedOut
                    } else {
                        FireEventKind::Extinguished
                    },
                    intensity: 0.0,
                });
            }
        } else {
            // Arrefecimento passivo quando não está em chamas.
            let cool = (0.08 + rain_cool * 0.6) * dt;
            state.fire.heat = (state.fire.heat - cool).max(0.0);
            if profile.flammable && state.fire.fuel > 0.08 && state.fire.heat >= 1.0 {
                state.fire.intensity = 0.45;
                out.fire_events.push(BuildingFireEvent {
                    building: entity,
                    kind: FireEventKind::Ignited,
                    intensity: state.fire.intensity,
                });
            }
        }
    }

    // 3. Crescimento de trepadeiras com o tempo (estação, chuva, afinidade com ruína, bioma).
    if days > 0.0 && profile.vine_growth_per_day > 0.0 && !state.fire.is_burning() {
        let season = env.season().growth_factor();
        let moisture = 1.0 + state.wetness * 0.55;
        let ruin_affinity = 1.0 + state.ruin * 0.65;
        let char_penalty = (1.0 - state.fire.char_level * 0.6).max(0.15);
        let growth = days
            * profile.vine_growth_per_day
            * biome.vine_growth_mult.max(0.0)
            * season
            * moisture
            * ruin_affinity
            * char_penalty;
        if state.vines < profile.vine_max {
            state.vines = (state.vines + growth).min(profile.vine_max);
        }
    }

    // 4. Degradação temporal para ruína (envelhecimento + desgaste de tempestade/geada/bioma).
    if days > 0.0 && profile.decay_per_day > 0.0 {
        let wind_wear = 1.0 + env.wind_strength * 0.55 * profile.wind_vulnerability;
        let wet_wear = 1.0 + state.wetness * 0.35;
        let freeze_wear = if env.temperature_c < 0.0 && state.wetness > 0.2 {
            1.35
        } else {
            1.0
        };
        let decay = days
            * profile.decay_per_day
            * biome.decay_mult.max(0.0)
            * wind_wear
            * wet_wear
            * freeze_wear;
        if state.ruin < profile.max_ruin {
            state.ruin = (state.ruin + decay).min(profile.max_ruin);
        }
    }

    // 5. Integridade do telhado segue a ruína e sofre com rajadas fortes quando já degradado.
    let ruin_roof_cap = roof_integrity_for_ruin(state.ruin);
    if state.roof_integrity > ruin_roof_cap {
        state.roof_integrity = ruin_roof_cap;
    }
    if state.ruin > 0.28 && env.wind_strength > 0.68 && dt > 0.0 {
        let gust_damage =
            (env.wind_strength - 0.68) * profile.wind_vulnerability * 0.015 * dt * state.ruin;
        state.roof_integrity = (state.roof_integrity - gust_damage).max(0.0);
    }

    // 6. Emite eventos de peças destacadas quando os contadores alvo ultrapassam os já caídos.
    let wind_impulse =
        Vec3::new(env.wind_dir.x, 0.15, env.wind_dir.y) * (0.7 + env.wind_strength * 2.4);
    collect_threshold_detaches(entity, state, envelope, wind_impulse, &mut out.detaches);

    // 7. Rasgão de telhado relevante (para atualizar tampas de neve e abrigo do chão).
    // Também a cada décimo perdido: a perda gradual (fogo, rajadas, idade) é
    // de milésimas por passo — nunca chegava aos 0,06 de uma vez e, abaixo de
    // 0,85, a tampa de neve e o abrigo nunca mais eram refeitos enquanto o
    // telhado ardia até zero.
    if (old_roof - state.roof_integrity) >= 0.06
        || (old_roof >= 0.85 && state.roof_integrity < 0.85)
        || roof_band(state.roof_integrity) < roof_band(old_roof)
    {
        out.roof_breached = Some(BuildingRoofBreachedEvent {
            building: entity,
            old_integrity: old_roof,
            new_integrity: state.roof_integrity,
        });
        if was_burning && state.roof_integrity < 0.35 && old_roof >= 0.35 {
            out.fire_events.push(BuildingFireEvent {
                building: entity,
                kind: FireEventKind::StructuralCollapse,
                intensity: state.fire.intensity,
            });
        }
    }

    // 8. Transição de estágio discreto.
    let next_stage = RuinStage::from_ruin(state.ruin);
    if next_stage != old_stage {
        state.stage = next_stage;
        out.stage_changed = Some(BuildingStageChangedEvent {
            building: entity,
            from: old_stage,
            to: next_stage,
        });
    }

    out
}

/// Décimo de integridade do telhado (0..=10) — para emitir o rasgão a cada
/// décimo perdido, mesmo quando a perda chega em passos ínfimos.
fn roof_band(integrity: f32) -> i32 {
    (integrity.clamp(0.0, 1.0) * 10.0).ceil() as i32
}

/// Aplica um comando explícito sobre um edifício e devolve os eventos gerados.
pub fn apply_command(
    entity: Entity,
    state: &mut BuildingState,
    profile: &BuildingProfile,
    envelope: &BuildingEnvelope,
    cmd: &BuildingCommand,
) -> StepOutcome {
    let mut out = StepOutcome::default();
    if !cmd.is_finite() {
        return out;
    }
    let old_stage = state.stage;
    let old_roof = state.roof_integrity;

    match cmd {
        BuildingCommand::Ignite { intensity, .. } => {
            if profile.flammable && state.fire.fuel > 0.04 {
                let was_burning = state.fire.is_burning();
                let next = intensity.clamp(0.15, 1.0);
                state.fire.intensity = state.fire.intensity.max(next);
                state.fire.heat = 1.0;
                if !was_burning {
                    out.fire_events.push(BuildingFireEvent {
                        building: entity,
                        kind: FireEventKind::Ignited,
                        intensity: state.fire.intensity,
                    });
                }
            }
        }
        BuildingCommand::Heat { amount, .. } => {
            if profile.flammable && state.fire.fuel > 0.04 {
                let was_burning = state.fire.is_burning();
                let gain = amount.max(0.0) / profile.ignition_resistance.max(0.25);
                state.fire.heat = (state.fire.heat + gain).min(1.0);
                if state.fire.heat >= 1.0 && !was_burning {
                    state.fire.intensity = 0.45;
                    out.fire_events.push(BuildingFireEvent {
                        building: entity,
                        kind: FireEventKind::Ignited,
                        intensity: state.fire.intensity,
                    });
                }
            }
        }
        BuildingCommand::Extinguish { amount, .. } => {
            let was_burning = state.fire.is_burning();
            state.fire.intensity = (state.fire.intensity - amount.max(0.0)).max(0.0);
            state.fire.heat = (state.fire.heat - amount.max(0.0) * 0.8).max(0.0);
            if was_burning && !state.fire.is_burning() {
                state.fire.intensity = 0.0;
                out.fire_events.push(BuildingFireEvent {
                    building: entity,
                    kind: FireEventKind::Extinguished,
                    intensity: 0.0,
                });
            }
        }
        BuildingCommand::Repair {
            amount,
            clear_vines,
            ..
        } => {
            let amt = amount.clamp(0.0, 1.0);
            state.ruin = (state.ruin - amt).max(0.0);
            state.roof_integrity = (state.roof_integrity + amt * 1.25).min(1.0);
            state.fire.char_level = (state.fire.char_level - amt * 0.85).max(0.0);
            state.fire.fuel = (state.fire.fuel + amt * 0.65).min(1.0);
            if *clear_vines {
                state.vines = (state.vines - amt * 1.2).max(0.0);
            }
            state.detached = baseline_detached_for(state.ruin, state.roof_integrity);
        }
        BuildingCommand::Damage {
            amount,
            kind,
            impulse,
            ..
        } => {
            let dmg = amount.clamp(0.0, 1.0);
            state.ruin = (state.ruin + dmg).min(profile.max_ruin);
            let roof_drop = match kind {
                DamageKind::RoofTear | DamageKind::Storm => dmg * 1.4,
                DamageKind::Fire => dmg * 1.25,
                _ => dmg * 0.85,
            };
            state.roof_integrity = (state.roof_integrity - roof_drop)
                .min(roof_integrity_for_ruin(state.ruin))
                .max(0.0);
            collect_threshold_detaches(entity, state, envelope, *impulse, &mut out.detaches);
        }
        BuildingCommand::SetRuin { ruin, .. } => {
            let target = ruin.clamp(0.0, 1.0);
            let growing = target > state.ruin;
            state.ruin = target;
            state.roof_integrity = roof_integrity_for_ruin(target);
            if growing {
                collect_threshold_detaches(entity, state, envelope, Vec3::ZERO, &mut out.detaches);
            } else {
                state.detached = baseline_detached_for(state.ruin, state.roof_integrity);
            }
        }
        BuildingCommand::SetVines { vines, .. } => {
            state.vines = vines.clamp(0.0, 1.0);
        }
        BuildingCommand::TearRoof {
            amount, wind_dir, ..
        } => {
            let drop = amount.clamp(0.05, 1.0);
            state.roof_integrity = (state.roof_integrity - drop).max(0.0);
            // Rasgar telhado também eleva ligeiramente a ruína.
            state.ruin = (state.ruin + drop * 0.35).min(profile.max_ruin);
            let wind = Vec3::new(wind_dir.x, 0.45, wind_dir.y).normalize_or_zero() * 2.6;
            collect_threshold_detaches(entity, state, envelope, wind, &mut out.detaches);
            // Garante pelo menos 2 telhas e 1 viga voando no rasgão imediato.
            let extra_idx = u64::from(state.detached.tiles) + 77;
            out.detaches.push(make_detach_event(
                entity,
                DebrisKind::RoofTile,
                envelope,
                state.seed ^ extra_idx,
                wind + Vec3::Y * 1.4,
                state.fire.char_level,
            ));
            if drop >= 0.2 {
                out.detaches.push(make_detach_event(
                    entity,
                    DebrisKind::TimberBeam,
                    envelope,
                    state.seed ^ (extra_idx + 13),
                    wind * 0.7,
                    state.fire.char_level,
                ));
            }
        }
        BuildingCommand::DetachPart { kind, impulse, .. } => {
            let idx = bump_counter(&mut state.detached, *kind);
            out.detaches.push(make_detach_event(
                entity,
                *kind,
                envelope,
                state.seed ^ (u64::from(idx) * 2654435761),
                *impulse,
                state.fire.char_level,
            ));
        }
        BuildingCommand::AdvanceDays { .. } => {}
    }

    if (old_roof - state.roof_integrity).abs() >= 0.05 {
        out.roof_breached = Some(BuildingRoofBreachedEvent {
            building: entity,
            old_integrity: old_roof,
            new_integrity: state.roof_integrity,
        });
    }
    let next_stage = RuinStage::from_ruin(state.ruin);
    if next_stage != old_stage {
        state.stage = next_stage;
        out.stage_changed = Some(BuildingStageChangedEvent {
            building: entity,
            from: old_stage,
            to: next_stage,
        });
    }
    out
}

/// Propagação de calor/fogo entre edifícios próximos (viesada pelo vento).
pub fn step_fire_spread(
    sources: &[(Entity, Vec3, f32, f32)],
    targets: &mut [(Entity, Vec3, bool, f32, &mut BuildingState)],
    wind_dir: Vec2,
    wind_strength: f32,
    dt_secs: f32,
) -> Vec<BuildingFireEvent> {
    let mut events = Vec::new();
    let dt = dt_secs.clamp(0.0, 0.25);
    let wind = wind_dir.normalize_or_zero();

    for &(src_entity, src_pos, src_intensity, radius) in sources {
        if src_intensity <= 0.1 || radius <= 0.5 {
            continue;
        }
        for (dst_entity, dst_pos, flammable, resist, dst_state) in targets.iter_mut() {
            if *dst_entity == src_entity || dst_state.paused || !*flammable {
                continue;
            }
            if dst_state.fire.is_burning() || dst_state.fire.fuel <= 0.08 {
                continue;
            }
            let delta = *dst_pos - src_pos;
            let dist = delta.xz().length();
            if dist > radius || dist < 0.01 {
                continue;
            }
            let falloff = 1.0 - (dist / radius);
            let downwind = delta.xz().normalize_or_zero().dot(wind).max(0.0);
            let wind_boost = 1.0 + downwind * wind_strength * 1.6;
            let heat_gain = (src_intensity * falloff * wind_boost * dt * 0.22) / resist.max(0.25);
            dst_state.fire.heat = (dst_state.fire.heat + heat_gain).min(1.0);
            if dst_state.fire.heat >= 1.0 {
                dst_state.fire.intensity = 0.38;
                events.push(BuildingFireEvent {
                    building: src_entity,
                    kind: FireEventKind::Spread {
                        target: *dst_entity,
                    },
                    intensity: src_intensity,
                });
                events.push(BuildingFireEvent {
                    building: *dst_entity,
                    kind: FireEventKind::Ignited,
                    intensity: dst_state.fire.intensity,
                });
            }
        }
    }
    events
}

fn bump_counter(c: &mut crate::state::DetachedCounters, kind: DebrisKind) -> u16 {
    match kind {
        DebrisKind::Brick | DebrisKind::RubbleChunk => {
            c.bricks = c.bricks.saturating_add(1);
            c.bricks
        }
        DebrisKind::RoofTile => {
            c.tiles = c.tiles.saturating_add(1);
            c.tiles
        }
        DebrisKind::TimberBeam => {
            c.beams = c.beams.saturating_add(1);
            c.beams
        }
        DebrisKind::WindowShutter => {
            c.shutters = c.shutters.saturating_add(1);
            c.shutters
        }
        DebrisKind::Door => {
            c.doors = c.doors.saturating_add(1);
            c.doors
        }
    }
}

fn collect_threshold_detaches(
    entity: Entity,
    state: &mut BuildingState,
    envelope: &BuildingEnvelope,
    base_impulse: Vec3,
    out: &mut Vec<BuildingDetachEvent>,
) {
    let target = baseline_detached_for(state.ruin, state.roof_integrity);
    // Limita o número de peças por tick para nunca disparar tempestades num salto grande.
    const MAX_PER_KIND: u16 = 4;

    let mut emit_range = |current: &mut u16, goal: u16, kind: DebrisKind, salt: u64| {
        if goal <= *current {
            return;
        }
        let diff = (goal - *current).min(MAX_PER_KIND);
        for i in 0..diff {
            let idx = *current + i + 1;
            let seed = state.seed ^ salt ^ (u64::from(idx) * 0x9E37_79B9);
            out.push(make_detach_event(
                entity,
                kind,
                envelope,
                seed,
                base_impulse,
                state.fire.char_level,
            ));
        }
        *current = goal;
    };

    emit_range(
        &mut state.detached.bricks,
        target.bricks,
        DebrisKind::Brick,
        0x1111,
    );
    emit_range(
        &mut state.detached.tiles,
        target.tiles,
        DebrisKind::RoofTile,
        0x2222,
    );
    emit_range(
        &mut state.detached.beams,
        target.beams,
        DebrisKind::TimberBeam,
        0x3333,
    );
    emit_range(
        &mut state.detached.shutters,
        target.shutters,
        DebrisKind::WindowShutter,
        0x4444,
    );
    emit_range(
        &mut state.detached.doors,
        target.doors,
        DebrisKind::Door,
        0x5555,
    );
}

/// Gera posição, rotação e impulso local plausíveis para uma peça que se solta.
#[must_use]
pub fn make_detach_event(
    building: Entity,
    kind: DebrisKind,
    envelope: &BuildingEnvelope,
    seed: u64,
    extra_impulse: Vec3,
    char_level: f32,
) -> BuildingDetachEvent {
    let mut rng = Rng::new(seed);
    let face = WallFace::ALL[(rng.next_u64() as usize) % 4];
    let span = envelope.face_half_span(face);
    let u = rng.signed() * (span * 0.85);

    let (local_pos, local_rot, outward) = match kind {
        DebrisKind::Brick | DebrisKind::RubbleChunk => {
            let y = envelope.wall_height * rng.range(0.55, 0.98);
            let pos = envelope.wall_point(face, u, y, 0.14);
            let rot = Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU));
            (
                pos,
                rot,
                face.normal() * rng.range(0.8, 1.8) + Vec3::Y * 0.35,
            )
        }
        DebrisKind::RoofTile => {
            let side = if rng.signed() >= 0.0 { 1.0 } else { -1.0 };
            let z = rng.signed() * envelope.half_z * 0.9;
            let t = rng.range(0.05, 0.82);
            let pos = envelope.roof_point(side, z, t, 0.14);
            let rot = Quat::from_euler(
                EulerRot::XYZ,
                rng.signed() * 0.4,
                rng.range(0.0, std::f32::consts::TAU),
                side * -0.55,
            );
            (
                pos,
                rot,
                Vec3::new(
                    side * rng.range(1.2, 2.5),
                    rng.range(0.4, 1.2),
                    rng.signed() * 0.5,
                ),
            )
        }
        DebrisKind::TimberBeam => {
            let side = if rng.signed() >= 0.0 { 1.0 } else { -1.0 };
            let z = rng.signed() * envelope.half_z * 0.7;
            let pos = envelope.roof_point(side, z, rng.range(0.2, 0.65), 0.18);
            let rot = Quat::from_euler(EulerRot::XYZ, 0.25, rng.signed() * 0.6, side * -0.45);
            (
                pos,
                rot,
                Vec3::new(side * rng.range(0.7, 1.5), 0.25, rng.signed() * 0.3),
            )
        }
        DebrisKind::WindowShutter => {
            let opening = envelope.openings.iter().find(|o| !o.is_door);
            let (f, ou, oy) = match opening {
                Some(o) => (o.face, o.u_center, o.y_bottom + o.height * 0.5),
                None => (face, u * 0.6, envelope.wall_height * 0.52),
            };
            let pos = envelope.wall_point(f, ou, oy, 0.16);
            let rot = Quat::from_rotation_arc(Vec3::Z, f.normal());
            (pos, rot, f.normal() * rng.range(1.0, 2.0) + Vec3::Y * 0.2)
        }
        DebrisKind::Door => {
            let opening = envelope.openings.iter().find(|o| o.is_door);
            let (f, ou, oy) = match opening {
                Some(o) => (o.face, o.u_center, o.y_bottom + o.height * 0.5),
                None => (WallFace::Front, 0.0, 1.0),
            };
            let pos = envelope.wall_point(f, ou, oy, 0.18);
            let rot = Quat::from_rotation_arc(Vec3::Z, f.normal());
            (pos, rot, f.normal() * rng.range(1.1, 1.9) + Vec3::Y * 0.15)
        }
    };

    BuildingDetachEvent {
        building,
        part_entity: None,
        kind,
        local_pos,
        local_rot,
        local_impulse: outward + extra_impulse,
        seed,
        char_level,
    }
}
