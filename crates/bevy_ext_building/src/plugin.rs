//! Plugin ECS do sistema de edifícios (`BuildingPlugin`).
//!
//! Orquestra:
//! - adoção de [`BuildingSpec`] + predefinições (`BuildingStyleSet`, `BuildingSettingsValue`);
//! - tick de simulação (`step_building`, `step_fire_spread`, `BuildingCommand`);
//! - reconstrução em lotes das malhas 3D de trepadeiras (`BuildingVineMesh`) e
//!   sobreposições de ruína (`BuildingRuinMesh`);
//! - criação de destroços físicos dinâmicos (`BuildingDebris`, opcionalmente
//!   com `avian3d` sob `feature = "physics"`) e âncoras de fogo (`BuildingFireAnchor`).

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

#[cfg(feature = "physics")]
use avian3d::prelude::*;
use bevy::prelude::*;
use bevy_ext_fence::material::FenceMaterials;
use bevy_ext_gltf::textures::WorldTiledTextures;
use bevy_ext_scene::BuildingSpec;

use crate::anatomy::{BuildingEnvelope, BuildingPart, DebrisKind, PartAttachment, PartKind};
use crate::lifecycle::{
    BuildingCommand, BuildingDetachEvent, BuildingFireEvent, BuildingRoofBreachedEvent,
    BuildingStageChangedEvent, apply_command, step_building_with_biome, step_fire_spread,
};
use crate::ruin_mesh::{RuinMeshParams, build_debris_mesh, build_ruin_meshes_on};
use crate::specs::{BuildingProfile, BuildingSettings, find, presets, resolve};
use crate::state::{BuildingBiomeClimate, BuildingEnvironment, BuildingState, SeasonTint};
use crate::vines::{VineParams, VineSkeleton, build_vine_meshes_from};

/// Altura do terreno em coordenadas de mundo para o entulho procedural.
/// Sem este recurso, a base do edifício é o plano do solo.
#[derive(Resource)]
pub struct BuildingGround(pub Box<dyn Fn(Vec2) -> f32 + Send + Sync>);

impl BuildingGround {
    pub fn local_height(&self, transform: &GlobalTransform, at: Vec2, base_y: f32) -> Option<f32> {
        let origin = transform.transform_point(Vec3::new(at.x, base_y, at.y));
        let up = transform.affine().transform_vector3(Vec3::Y).y;
        let delta = (self.0)(origin.xz()) - origin.y;
        // Evitar projetar restos de pontes ou pisos elevados no fundo do vale.
        (up > 0.001 && delta.abs() <= 2.0).then(|| base_y + delta / up)
    }
}

/// Foco de proximidade para streaming das malhas 3D de trepadeiras/ruína e
/// destroços físicos. Com `pos: None` (testes / editor) tudo constrói sempre;
/// em mundo aberto o host escreve a posição do herói para escalar a 500+
/// estruturas sem desperdiçar vértices fora do alcance visual.
#[derive(Resource, Clone, Copy, Debug)]
pub struct BuildingFocus {
    pub pos: Option<Vec3>,
    /// Raio (m) dentro do qual malhas 3D de trepadeiras e ruína ficam montadas.
    pub visual_radius: f32,
    /// Raio (m) dentro do qual peças destacadas criam corpos físicos dinâmicos.
    pub debris_radius: f32,
}

impl Default for BuildingFocus {
    fn default() -> Self {
        Self {
            pos: None,
            visual_radius: 145.0,
            debris_radius: 85.0,
        }
    }
}

/// Definições globais correntes, publicadas pelo host (ou defaults do crate).
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct BuildingSettingsValue(pub Option<BuildingSettings>);

/// Catálogo corrente de predefinições (`BuildingProfile`), publicado pelo host.
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct BuildingStyleSet(pub Vec<BuildingProfile>);

impl Default for BuildingStyleSet {
    fn default() -> Self {
        Self(presets())
    }
}

/// Marca um edifício já adotado e guarda a predefinição resolvida + o último
/// estado desenhado (para só reconstruir malhas quando o delta passa o passo).
#[derive(Component, Clone, Debug)]
pub struct BuildingVisuals {
    pub profile: BuildingProfile,
    pub built_vines: f32,
    pub built_season: SeasonTint,
    pub built_ruin: f32,
    pub built_roof: f32,
    pub built_char: f32,
    pub dirty_vines: bool,
    pub dirty_ruin: bool,
    /// Esqueleto de trepadeira em maturidade total (crescer só o revela; recresce
    /// quando a envoltória, o estilo, a densidade ou a semente mudam).
    pub vine_skeleton: Option<Arc<VineSkeleton>>,
}

/// Marca a malha filha de trepadeiras de um edifício (o host pode marcá-la
/// com `IgnoreSnowMesh` para não disparar re-rasterização de neve).
#[derive(Component, Clone, Copy, Debug)]
pub struct BuildingVineMesh;

/// Marca uma malha filha de sobreposição de ruína (telhado rasgado, vigas, entulho).
#[derive(Component, Clone, Copy, Debug)]
pub struct BuildingRuinMesh;

/// Âncora filha de fogo num edifício em chamas (o host liga `bevy_lights` /
/// chamas / fumo a estas entidades).
#[derive(Component, Clone, Copy, Debug)]
pub struct BuildingFireAnchor {
    pub building: Entity,
    pub slot: u8,
    pub intensity: f32,
}

/// Destroço dinâmico caído de um edifício (tijolo, telha, viga, portada, porta).
#[derive(Component, Clone, Debug)]
pub struct BuildingDebris {
    pub building: Entity,
    pub kind: DebrisKind,
    pub lifetime: Option<Timer>,
}

/// Cache de materiais partilhados para trepadeiras, ruínas e destroços.
#[derive(Resource, Default)]
pub struct BuildingMaterials {
    pub vine_stem: Option<Handle<StandardMaterial>>,
    pub vine_foliage: Option<Handle<StandardMaterial>>,
    pub flat_wood: Option<Handle<StandardMaterial>>,
    pub flat_stone: Option<Handle<StandardMaterial>>,
    pub flat_roof: Option<Handle<StandardMaterial>>,
    pub debris_cache: HashMap<DebrisKind, Handle<StandardMaterial>>,
}

impl BuildingMaterials {
    pub fn stem(&mut self, materials: &mut Assets<StandardMaterial>) -> Handle<StandardMaterial> {
        self.vine_stem
            .get_or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    perceptual_roughness: 0.94,
                    metallic: 0.0,
                    ..default()
                })
            })
            .clone()
    }

    pub fn foliage(
        &mut self,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        self.vine_foliage
            .get_or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    perceptual_roughness: 0.86,
                    metallic: 0.0,
                    double_sided: true,
                    cull_mode: None,
                    ..default()
                })
            })
            .clone()
    }

    pub fn surface(
        &mut self,
        slot: &str,
        texture_set: &str,
        textures_root: &str,
        server: Option<&AssetServer>,
        fence_mats: Option<&mut FenceMaterials>,
        tiled: Option<Mut<WorldTiledTextures>>,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        if let (Some(server), Some(fence_mats)) = (server, fence_mats)
            && !texture_set.is_empty()
            && !textures_root.is_empty()
        {
            return fence_mats.wood(texture_set, textures_root, server, tiled, materials);
        }
        match slot {
            "wood" => self
                .flat_wood
                .get_or_insert_with(|| {
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        perceptual_roughness: 0.90,
                        metallic: 0.0,
                        ..default()
                    })
                })
                .clone(),
            "roof" => self
                .flat_roof
                .get_or_insert_with(|| {
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        perceptual_roughness: 0.91,
                        metallic: 0.0,
                        ..default()
                    })
                })
                .clone(),
            _ => self
                .flat_stone
                .get_or_insert_with(|| {
                    materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        perceptual_roughness: 0.93,
                        metallic: 0.0,
                        ..default()
                    })
                })
                .clone(),
        }
    }

    pub fn debris(
        &mut self,
        kind: DebrisKind,
        materials: &mut Assets<StandardMaterial>,
    ) -> Handle<StandardMaterial> {
        self.debris_cache
            .entry(kind)
            .or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    perceptual_roughness: if kind.is_wood() { 0.89 } else { 0.93 },
                    metallic: 0.0,
                    ..default()
                })
            })
            .clone()
    }
}

/// Conjuntos de sistemas públicos para ordenação pelo host.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuildingSystems {
    Adopt,
    Simulate,
    Visuals,
    Debris,
}

/// Plugin principal do sistema de edifícios vivos.
pub struct BuildingPlugin;

impl Plugin for BuildingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BuildingSettingsValue>()
            .init_resource::<BuildingStyleSet>()
            .init_resource::<BuildingEnvironment>()
            .init_resource::<BuildingFocus>()
            .init_resource::<BuildingMaterials>()
            .init_resource::<FenceMaterials>()
            .add_message::<BuildingCommand>()
            .add_message::<BuildingDetachEvent>()
            .add_message::<BuildingRoofBreachedEvent>()
            .add_message::<BuildingFireEvent>()
            .add_message::<BuildingStageChangedEvent>()
            .register_type::<BuildingEnvelope>()
            .register_type::<BuildingPart>()
            .register_type::<BuildingState>()
            .register_type::<BuildingBiomeClimate>()
            .register_type::<crate::state::RuinStage>()
            .register_type::<crate::state::FireState>()
            .register_type::<crate::state::DetachedCounters>()
            .register_type::<crate::state::SavedBuildingSnapshot>()
            .configure_sets(
                Update,
                (
                    BuildingSystems::Adopt,
                    BuildingSystems::Simulate,
                    BuildingSystems::Visuals,
                    BuildingSystems::Debris,
                )
                    .chain(),
            )
            .add_systems(Update, adopt_buildings.in_set(BuildingSystems::Adopt))
            .add_systems(Update, simulate_buildings.in_set(BuildingSystems::Simulate))
            .add_systems(
                Update,
                (rebuild_visuals, sync_fire_anchors)
                    .chain()
                    .in_set(BuildingSystems::Visuals),
            )
            .add_systems(
                Update,
                (spawn_detached_debris, expire_debris)
                    .chain()
                    .in_set(BuildingSystems::Debris),
            );
    }
}

/// Deriva uma semente determinística a partir do nome da entidade ou da posição.
#[must_use]
pub fn seed_for(name: Option<&Name>, pos: Vec3, fallback: u32) -> u64 {
    let mut h = DefaultHasher::new();
    if let Some(name) = name {
        name.as_str().hash(&mut h);
    } else {
        (pos.x.round() as i32, pos.z.round() as i32).hash(&mut h);
    }
    fallback.hash(&mut h);
    h.finish().max(1)
}

fn resolve_profile(
    spec: Option<&BuildingSpec>,
    settings: &BuildingSettings,
    styles: &[BuildingProfile],
) -> BuildingProfile {
    let key = spec
        .and_then(|s| s.style.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&settings.default_style);
    let base = find(styles, key)
        .or_else(|| styles.first())
        .cloned()
        .unwrap_or_default();
    match spec {
        Some(spec) => resolve(spec, &base),
        None => base,
    }
}

fn adopt_buildings(
    mut commands: Commands,
    settings: Res<BuildingSettingsValue>,
    styles: Res<BuildingStyleSet>,
    added: Query<
        (
            Entity,
            Option<&BuildingSpec>,
            Option<&Name>,
            Option<&GlobalTransform>,
            Option<&BuildingEnvelope>,
            Option<&BuildingState>,
        ),
        (
            Or<(Added<BuildingSpec>, Changed<BuildingSpec>)>,
            Without<BuildingVisuals>,
        ),
    >,
    mut changed_specs: Query<
        (
            Entity,
            &BuildingSpec,
            Option<&Name>,
            Option<&GlobalTransform>,
            &mut BuildingVisuals,
            &mut BuildingEnvelope,
        ),
        Changed<BuildingSpec>,
    >,
) {
    let cfg = settings.0.clone().unwrap_or_default();

    for (entity, spec, name, tf, existing_env, existing_state) in &added {
        let profile = resolve_profile(spec, &cfg, &styles.0);
        let seed = spec.and_then(|s| s.seed).map(u64::from).unwrap_or_else(|| {
            seed_for(
                name,
                tf.map_or(Vec3::ZERO, GlobalTransform::translation),
                profile.seed,
            )
        });
        let initial_fire = spec.and_then(|s| s.fire).unwrap_or(0.0);
        let mut ecmd = commands.entity(entity);
        let mut env = BuildingEnvelope::from_profile(&profile, spec);
        if let Some(prev) = existing_env {
            env.openings = prev.openings.clone();
            if prev.base_y.abs() > 1e-3 {
                env.base_y = prev.base_y;
            }
        }
        ecmd.insert(env);
        if existing_state.is_none() {
            ecmd.insert(BuildingState::from_profile(&profile, seed, initial_fire));
        }
        ecmd.insert(BuildingVisuals {
            profile,
            built_vines: -1.0,
            built_season: SeasonTint::Summer,
            built_ruin: -1.0,
            built_roof: 2.0,
            built_char: -1.0,
            dirty_vines: true,
            dirty_ruin: true,
            vine_skeleton: None,
        });
    }

    for (_entity, spec, _name, _tf, mut visuals, mut envelope) in &mut changed_specs {
        let profile = resolve_profile(Some(spec), &cfg, &styles.0);
        if visuals.profile != profile {
            let openings = std::mem::take(&mut envelope.openings);
            *envelope = BuildingEnvelope::from_profile(&profile, Some(spec));
            envelope.openings = openings;
            visuals.profile = profile;
            visuals.dirty_vines = true;
            visuals.dirty_ruin = true;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn simulate_buildings(
    time: Res<Time>,
    settings: Res<BuildingSettingsValue>,
    env: Res<BuildingEnvironment>,
    mut commands_in: MessageReader<BuildingCommand>,
    mut detach_out: MessageWriter<BuildingDetachEvent>,
    mut roof_out: MessageWriter<BuildingRoofBreachedEvent>,
    mut fire_out: MessageWriter<BuildingFireEvent>,
    mut stage_out: MessageWriter<BuildingStageChangedEvent>,
    mut buildings: Query<(
        Entity,
        Option<&GlobalTransform>,
        &mut BuildingState,
        &BuildingEnvelope,
        Option<&BuildingBiomeClimate>,
        &mut BuildingVisuals,
    )>,
    mut parts: Query<(Entity, &mut BuildingPart, Option<&Transform>)>,
) {
    let cfg = settings.0.clone().unwrap_or_default();
    let dt = time.delta_secs();
    let mut extra_days = 0.0_f32;
    let mut queued: Vec<BuildingCommand> = Vec::new();
    for cmd in commands_in.read() {
        if let BuildingCommand::AdvanceDays { days } = cmd {
            if days.is_finite() {
                extra_days += days.max(0.0);
            }
        } else {
            queued.push(cmd.clone());
        }
    }

    let delta_days =
        (env.delta_days * env.time_multiplier.max(0.0) * cfg.time_scale.max(0.0)) + extra_days;

    // 1. Comandos explícitos por edifício.
    let mut all_detaches: Vec<BuildingDetachEvent> = Vec::new();
    for cmd in &queued {
        let target = match *cmd {
            BuildingCommand::Ignite { building, .. }
            | BuildingCommand::Heat { building, .. }
            | BuildingCommand::Extinguish { building, .. }
            | BuildingCommand::Repair { building, .. }
            | BuildingCommand::Damage { building, .. }
            | BuildingCommand::SetRuin { building, .. }
            | BuildingCommand::SetVines { building, .. }
            | BuildingCommand::TearRoof { building, .. }
            | BuildingCommand::DetachPart { building, .. } => building,
            BuildingCommand::AdvanceDays { .. } => continue,
        };
        if let Ok((entity, _, mut state, envelope, _, visuals)) = buildings.get_mut(target) {
            let outcome = apply_command(entity, &mut state, &visuals.profile, envelope, cmd);
            all_detaches.extend(outcome.detaches);
            if let Some(ev) = outcome.roof_breached {
                roof_out.write(ev);
            }
            for ev in outcome.fire_events {
                fire_out.write(ev);
            }
            if let Some(ev) = outcome.stage_changed {
                stage_out.write(ev);
            }
        }
    }

    // 2. Passo temporal + clima em cada edifício.
    let mut burning_sources: Vec<(Entity, Vec3, f32, f32)> = Vec::new();
    for (entity, tf, mut state, envelope, biome, mut visuals) in &mut buildings {
        let outcome = step_building_with_biome(
            entity,
            &mut state,
            &visuals.profile,
            envelope,
            &env,
            biome.copied().unwrap_or_default(),
            dt,
            delta_days,
        );
        all_detaches.extend(outcome.detaches);
        if let Some(ev) = outcome.roof_breached {
            roof_out.write(ev);
        }
        for ev in outcome.fire_events {
            fire_out.write(ev);
        }
        if let Some(ev) = outcome.stage_changed {
            stage_out.write(ev);
        }
        if state.fire.is_burning()
            && let Some(tf) = tf
        {
            burning_sources.push((
                entity,
                tf.translation(),
                state.fire.intensity,
                visuals.profile.fire_spread_radius,
            ));
        }

        // Marca reconstrução quando o delta visual passou do passo configurado.
        let season = env.season();
        if (state.vines - visuals.built_vines).abs() >= cfg.vine_rebuild_step
            || season != visuals.built_season
            || (state.fire.char_level - visuals.built_char).abs() >= 0.12
        {
            visuals.dirty_vines = true;
        }
        if (state.ruin - visuals.built_ruin).abs() >= cfg.ruin_rebuild_step
            || (state.roof_integrity - visuals.built_roof).abs() >= cfg.ruin_rebuild_step
            || (state.fire.char_level - visuals.built_char).abs() >= 0.12
        {
            visuals.dirty_ruin = true;
        }
    }

    // 3. Propagação de fogo entre edifícios vizinhos.
    if cfg.fire_spread_enabled && !burning_sources.is_empty() {
        let mut all_targets: Vec<(Entity, Vec3, bool, f32, BuildingState)> = Vec::new();
        for (entity, tf, state, _, _, visuals) in &buildings {
            if let Some(tf) = tf {
                all_targets.push((
                    entity,
                    tf.translation(),
                    visuals.profile.flammable,
                    visuals.profile.ignition_resistance,
                    state.clone(),
                ));
            }
        }
        let mut refs: Vec<(Entity, Vec3, bool, f32, &mut BuildingState)> = all_targets
            .iter_mut()
            .map(|(e, p, f, r, s)| (*e, *p, *f, *r, s))
            .collect();
        let spread_events = step_fire_spread(
            &burning_sources,
            &mut refs,
            env.wind_dir,
            env.wind_strength,
            dt,
        );
        for (entity, _, _, _, updated) in all_targets {
            if let Ok((_, _, mut state, _, _, _)) = buildings.get_mut(entity) {
                state.fire = updated.fire;
            }
        }
        for ev in spread_events {
            fire_out.write(ev);
        }
    }

    // 4. Liga eventos de portada/porta destacada a peças reais filhas do edifício, se houver.
    for ev in &mut all_detaches {
        let wanted = match ev.kind {
            DebrisKind::WindowShutter => Some(PartKind::WindowShutter),
            DebrisKind::Door => Some(PartKind::Door),
            _ => None,
        };
        if let Some(kind) = wanted
            && let Some((part_entity, mut part, pose)) = parts.iter_mut().find(|(_, p, _)| {
                p.building == ev.building
                    && p.kind == kind
                    && !matches!(
                        p.attachment,
                        PartAttachment::Detached | PartAttachment::Burned
                    )
            })
        {
            part.attachment = PartAttachment::Detached;
            ev.part_entity = Some(part_entity);
            if let Some(pose) = pose {
                ev.local_pos = pose.translation;
                ev.local_rot = pose.rotation;
            }
        }
    }

    // Atualiza folga das peças ainda presas quando o edifício degrada.
    for (_, mut part, _) in &mut parts {
        if matches!(part.attachment, PartAttachment::Attached)
            && let Ok((_, _, state, _, _, _)) = buildings.get(part.building)
            && state.ruin >= part.detach_ruin_threshold * 0.55
        {
            part.attachment = PartAttachment::Loose {
                sag_rad: (state.ruin * 0.22).min(0.28),
            };
        }
    }

    for ev in all_detaches {
        detach_out.write(ev);
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_visuals(
    mut commands: Commands,
    settings: Res<BuildingSettingsValue>,
    env: Res<BuildingEnvironment>,
    focus: Res<BuildingFocus>,
    ground: Option<Res<BuildingGround>>,
    server: Option<Res<AssetServer>>,
    mut tiled: Option<ResMut<WorldTiledTextures>>,
    mut fence_mats: ResMut<FenceMaterials>,
    mut mats: ResMut<BuildingMaterials>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    mut buildings: Query<(
        Entity,
        Option<&GlobalTransform>,
        &BuildingState,
        &BuildingEnvelope,
        &mut BuildingVisuals,
        Option<&Children>,
    )>,
    vine_children: Query<Entity, With<BuildingVineMesh>>,
    ruin_children: Query<Entity, With<BuildingRuinMesh>>,
) {
    let cfg = settings.0.clone().unwrap_or_default();
    let budget = cfg.batch.max(1);
    let mut rebuilt = 0_usize;
    let season = env.season();
    let mount_r_sq = focus.visual_radius * focus.visual_radius;
    let dismount_r_sq = (focus.visual_radius + 35.0) * (focus.visual_radius + 35.0);

    for (entity, tf, state, envelope, mut visuals, children) in &mut buildings {
        if let (Some(focus_pos), Some(tf)) = (focus.pos, tf) {
            let d_sq = tf.translation().distance_squared(focus_pos);
            if d_sq > dismount_r_sq {
                if let Some(kids) = children {
                    let mut removed = false;
                    for kid in kids
                        .iter()
                        .filter(|k| vine_children.contains(*k) || ruin_children.contains(*k))
                    {
                        commands.entity(kid).despawn();
                        removed = true;
                    }
                    if removed {
                        visuals.dirty_vines = true;
                        visuals.dirty_ruin = true;
                    }
                }
                continue;
            }
            if d_sq > mount_r_sq {
                continue;
            }
        }
        if rebuilt >= budget {
            break;
        }
        if !visuals.dirty_vines && !visuals.dirty_ruin {
            continue;
        }
        rebuilt += 1;

        if visuals.dirty_vines {
            if let Some(kids) = children {
                for kid in kids.iter().filter(|k| vine_children.contains(*k)) {
                    commands.entity(kid).despawn();
                }
            }
            let params = VineParams {
                style: state.vine_style,
                growth: state.vines,
                density: visuals.profile.vine_density,
                season,
                char_level: state.fire.char_level,
                roof_integrity: state.roof_integrity,
            };
            let built = if state.vines < 0.02 {
                crate::vines::VineMeshSet::default()
            } else {
                let skeleton = match &visuals.vine_skeleton {
                    Some(sk) if sk.matches(envelope, params.style, params.density, state.seed) => {
                        sk.clone()
                    }
                    _ => {
                        let sk = Arc::new(VineSkeleton::grow(
                            envelope,
                            params.style,
                            params.density,
                            state.seed,
                        ));
                        visuals.vine_skeleton = Some(sk.clone());
                        sk
                    }
                };
                build_vine_meshes_from(&skeleton, params)
            };
            if !built.stems.is_empty() {
                let mesh_handle = meshes.add(built.stems.to_mesh());
                let mat_handle = mats.stem(&mut std_mats);
                commands.entity(entity).with_child((
                    Name::new("building.vines.stems"),
                    BuildingVineMesh,
                    Mesh3d(mesh_handle),
                    MeshMaterial3d(mat_handle),
                    Transform::IDENTITY,
                    Visibility::Inherited,
                ));
            }
            if !built.foliage.is_empty() {
                let mesh_handle = meshes.add(built.foliage.to_mesh());
                let mat_handle = mats.foliage(&mut std_mats);
                commands.entity(entity).with_child((
                    Name::new("building.vines.foliage"),
                    BuildingVineMesh,
                    Mesh3d(mesh_handle),
                    MeshMaterial3d(mat_handle),
                    Transform::IDENTITY,
                    Visibility::Inherited,
                ));
            }
            visuals.built_vines = state.vines;
            visuals.built_season = season;
            visuals.built_char = state.fire.char_level;
            visuals.dirty_vines = false;
        }

        if visuals.dirty_ruin {
            if let Some(kids) = children {
                for kid in kids.iter().filter(|k| ruin_children.contains(*k)) {
                    commands.entity(kid).despawn();
                }
            }
            let built = build_ruin_meshes_on(
                envelope,
                RuinMeshParams {
                    material: visuals.profile.material,
                    ruin: state.ruin,
                    roof_integrity: state.roof_integrity,
                    char_level: state.fire.char_level,
                },
                state.seed,
                |at| match (&ground, tf) {
                    (Some(ground), Some(tf)) => ground.local_height(tf, at, envelope.base_y),
                    _ => Some(envelope.base_y),
                },
            );
            let spawn_part = |commands: &mut Commands,
                              meshes: &mut Assets<Mesh>,
                              mat: Handle<StandardMaterial>,
                              label: &'static str,
                              surf: &crate::geo::SurfaceMesh| {
                if surf.is_empty() {
                    return;
                }
                let handle = meshes.add(surf.to_mesh());
                commands.entity(entity).with_child((
                    Name::new(label),
                    BuildingRuinMesh,
                    Mesh3d(handle),
                    MeshMaterial3d(mat),
                    Transform::IDENTITY,
                    Visibility::Inherited,
                ));
            };

            if !built.wood.is_empty() {
                let mat = mats.surface(
                    "wood",
                    &visuals.profile.wood_texture,
                    &cfg.textures_root,
                    server.as_deref(),
                    Some(&mut fence_mats),
                    tiled.as_mut().map(ResMut::reborrow),
                    &mut std_mats,
                );
                spawn_part(
                    &mut commands,
                    &mut meshes,
                    mat,
                    "building.ruin.wood",
                    &built.wood,
                );
            }
            if !built.stone.is_empty() {
                let mat = mats.surface(
                    "stone",
                    &visuals.profile.stone_texture,
                    &cfg.textures_root,
                    server.as_deref(),
                    Some(&mut fence_mats),
                    tiled.as_mut().map(ResMut::reborrow),
                    &mut std_mats,
                );
                spawn_part(
                    &mut commands,
                    &mut meshes,
                    mat,
                    "building.ruin.stone",
                    &built.stone,
                );
            }
            if !built.roof.is_empty() {
                let mat = mats.surface(
                    "roof",
                    &visuals.profile.roof_texture,
                    &cfg.textures_root,
                    server.as_deref(),
                    Some(&mut fence_mats),
                    tiled.as_mut().map(ResMut::reborrow),
                    &mut std_mats,
                );
                spawn_part(
                    &mut commands,
                    &mut meshes,
                    mat,
                    "building.ruin.roof",
                    &built.roof,
                );
            }

            visuals.built_ruin = state.ruin;
            visuals.built_roof = state.roof_integrity;
            visuals.built_char = state.fire.char_level;
            visuals.dirty_ruin = false;
        }
    }
}

fn sync_fire_anchors(
    mut commands: Commands,
    buildings: Query<(Entity, &BuildingState, &BuildingEnvelope, Option<&Children>)>,
    mut anchors: Query<(Entity, &mut BuildingFireAnchor)>,
) {
    for (entity, state, envelope, children) in &buildings {
        let mut existing: Vec<Entity> = Vec::new();
        if let Some(kids) = children {
            for kid in kids.iter() {
                if anchors.contains(kid) {
                    existing.push(kid);
                }
            }
        }
        if !state.fire.is_burning() {
            for kid in existing {
                commands.entity(kid).despawn();
            }
            continue;
        }
        let wanted_slots: u8 = if state.fire.intensity > 0.6 { 3 } else { 2 };
        if existing.len() == usize::from(wanted_slots) {
            for kid in existing {
                if let Ok((_, mut anchor)) = anchors.get_mut(kid) {
                    anchor.intensity = state.fire.intensity;
                }
            }
            continue;
        }
        for kid in existing {
            commands.entity(kid).despawn();
        }
        let positions = [
            Vec3::new(
                0.0,
                envelope.base_y + envelope.wall_height + envelope.roof_height * 0.92,
                envelope.half_z * 0.22,
            ),
            Vec3::new(
                envelope.half_x * 0.38,
                envelope.base_y + envelope.wall_height * 0.68,
                envelope.half_z + 0.24,
            ),
            Vec3::new(
                -(envelope.half_x + 0.24),
                envelope.base_y + envelope.wall_height * 0.74,
                -envelope.half_z * 0.22,
            ),
        ];
        for slot in 0..wanted_slots {
            let pos = positions[usize::from(slot)];
            commands.entity(entity).with_child((
                Name::new(format!("building.fire.{slot}")),
                BuildingFireAnchor {
                    building: entity,
                    slot,
                    intensity: state.fire.intensity,
                },
                Transform::from_translation(pos),
                Visibility::Inherited,
            ));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_detached_debris(
    mut commands: Commands,
    settings: Res<BuildingSettingsValue>,
    focus: Res<BuildingFocus>,
    mut events: MessageReader<BuildingDetachEvent>,
    buildings: Query<&GlobalTransform>,
    live_debris: Query<Entity, With<BuildingDebris>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    mut mats: ResMut<BuildingMaterials>,
) {
    let cfg = settings.0.clone().unwrap_or_default();
    let mut live_count = live_debris.iter().count();
    let debris_r_sq = focus.debris_radius * focus.debris_radius;

    for ev in events.read() {
        // Peças reais (ex.: porta/portada GLB do prefab) são destacadas pelo host
        // mantendo a malha original; aqui geramos destroços procedurais.
        if ev.part_entity.is_some() {
            continue;
        }
        if live_count >= cfg.max_live_debris {
            continue;
        }
        let Ok(root_tf) = buildings.get(ev.building) else {
            continue;
        };
        let world_pos = root_tf.transform_point(ev.local_pos);
        if let Some(focus_pos) = focus.pos
            && world_pos.distance_squared(focus_pos) > debris_r_sq
        {
            continue;
        }
        live_count += 1;
        let world_rot = root_tf.rotation() * ev.local_rot;
        let world_vel = root_tf.rotation() * ev.local_impulse;

        let surf = build_debris_mesh(ev.kind, ev.seed, ev.char_level);
        let mesh_handle = meshes.add(surf.to_mesh());
        let mat_handle = mats.debris(ev.kind, &mut std_mats);
        // `Timer::from_seconds` entra em pânico com um infinito: um valor
        // não finito do inspector vale "sem prazo", como o 0.
        let lifetime = (cfg.debris_lifetime_s.is_finite() && cfg.debris_lifetime_s > 0.0)
            .then(|| Timer::from_seconds(cfg.debris_lifetime_s, TimerMode::Once));

        let mut spawned = commands.spawn((
            Name::new(format!("building.debris.{}", ev.kind.key())),
            BuildingDebris {
                building: ev.building,
                kind: ev.kind,
                lifetime,
            },
            Mesh3d(mesh_handle),
            MeshMaterial3d(mat_handle),
            Transform::from_translation(world_pos).with_rotation(world_rot),
        ));

        #[cfg(feature = "physics")]
        {
            let dim = ev.kind.dimensions();
            let spin = Vec3::new(
                ((ev.seed % 17) as f32 - 8.0) * 0.28,
                (((ev.seed >> 5) % 13) as f32 - 6.0) * 0.35,
                (((ev.seed >> 11) % 19) as f32 - 9.0) * 0.25,
            );
            spawned.insert((
                RigidBody::Dynamic,
                Collider::cuboid(dim.x, dim.y, dim.z),
                Mass(ev.kind.mass_kg()),
                LinearVelocity(world_vel),
                AngularVelocity(spin),
                Friction::new(0.72),
                Restitution::new(0.18),
            ));
        }
        let _ = (world_vel, &mut spawned);
    }
}

fn expire_debris(
    mut commands: Commands,
    time: Res<Time>,
    mut debris: Query<(Entity, &mut BuildingDebris)>,
) {
    for (entity, mut item) in &mut debris {
        if let Some(timer) = item.lifetime.as_mut()
            && timer.tick(time.delta()).just_finished()
        {
            commands.entity(entity).despawn();
        }
    }
}
