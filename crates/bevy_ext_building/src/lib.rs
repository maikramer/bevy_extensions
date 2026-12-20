//! Sistema de edifícios vivos para Bevy (`bevy_ext_building`).
//!
//! Unifica ciclo de vida, trepadeiras que crescem com o tempo, degradação
//! gradual para ruínas (arrancando telhados, soltando portadas, portas,
//! tijolos e vigas com física), neve no telhado e preparação completa para
//! incêndios (ignição, propagação pelo vento, extinção pela chuva e fuligem).
//!
//! Funciona sobre qualquer prefab GLB ou entidade autorada com
//! [`bevy_ext_scene::BuildingSpec`], seguindo a mesma arquitectura dos crates
//! [`bevy_ext_fence`] e `bevy_ext_footbridge`:
//!
//! 1. [`specs`] — predefinições (`BuildingProfile`, `BuildingSettings`,
//!    `VineStyle`) editáveis em `world/settings/buildings.bsn`;
//! 2. [`anatomy`] — envoltória (`BuildingEnvelope`), aberturas e peças filhas
//!    (`BuildingPart`, `DebrisKind`);
//! 3. [`state`] — estado vivo (`BuildingState`, `FireState`, `RuinStage`,
//!    `SavedBuildingSnapshot`) e clima/tempo (`BuildingEnvironment`);
//! 4. [`lifecycle`] — simulação pura determinística + eventos e comandos;
//! 5. [`vines`] — malhas 3D procedurais de trepadeiras que sobem pelas paredes;
//! 6. [`ruin_mesh`] — sobreposições de ruína (telhado arrancado, vigas, entulho)
//!    e malhas de destroços dinâmicos em facetas talhadas;
//! 7. [`plugin`] — [`BuildingPlugin`] com reconstrução em lotes e física Avian.

pub mod anatomy;
pub mod geo;
pub mod lifecycle;
pub mod plugin;
pub mod ruin_mesh;
pub mod specs;
pub mod state;
pub mod vines;

pub use bevy_ext_scene::BuildingSpec;

pub use anatomy::{
    BuildingEnvelope, BuildingPart, DebrisKind, EnvelopeShape, OpeningRect, PartAttachment,
    PartKind, WallFace,
};
pub use geo::SurfaceMesh;
pub use lifecycle::{
    BuildingCommand, BuildingDetachEvent, BuildingFireEvent, BuildingRoofBreachedEvent,
    BuildingStageChangedEvent, DamageKind, FireEventKind, StepOutcome, apply_command,
    make_detach_event, step_building, step_building_with_biome, step_fire_spread,
};
pub use plugin::{
    BuildingDebris, BuildingFireAnchor, BuildingFocus, BuildingMaterials, BuildingPlugin,
    BuildingRuinMesh, BuildingSettingsValue, BuildingStyleSet, BuildingSystems, BuildingVineMesh,
    BuildingVisuals, seed_for,
};
pub use ruin_mesh::{RuinMeshParams, RuinMeshSet, build_debris_mesh, build_ruin_meshes};
pub use specs::{
    BuildingMaterialKind, BuildingProfile, BuildingSettings, BuildingSettingsPlugin, RoofKind,
    VineStyle, aging_ruin, alpine_cabin, ancient_ruin, barn_timber, coastal_lighthouse,
    desert_adobe, dry_stone_wall, find, fortress_wall, market_stall, overgrown_cottage, presets,
    resolve, roadside_shelter, stone_bridge, stone_chapel, stone_monument, stone_well, swamp_shack,
    timber_bridge, village_timber, watchtower, windmill_timber,
};
pub use state::{
    BuildingBiomeClimate, BuildingEnvironment, BuildingState, DetachedCounters, FireState,
    RuinStage, SavedBuildingSnapshot, SeasonTint, baseline_detached_for, roof_integrity_for_ruin,
};
pub use vines::{
    VineMeshSet, VineNode, VineParams, VineRegion, VineSkeleton, VineSurface, build_vine_meshes,
    build_vine_meshes_from,
};

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::*;

    fn assert_valid_mesh(mesh: &SurfaceMesh, label: &str) {
        let count = mesh.positions.len();
        assert_eq!(mesh.normals.len(), count, "{label}: normals");
        assert_eq!(mesh.uvs.len(), count, "{label}: uvs");
        assert_eq!(mesh.colors.len(), count, "{label}: colors");
        assert_eq!(mesh.indices.len() % 3, 0, "{label}: indices % 3");
        for p in &mesh.positions {
            assert!(p.is_finite(), "{label}: non-finite pos {p}");
        }
        for n in &mesh.normals {
            assert!(
                (n.length() - 1.0).abs() < 1e-3,
                "{label}: non-unit normal {n}"
            );
        }
        for idx in &mesh.indices {
            assert!((*idx as usize) < count, "{label}: index out of bounds");
        }
        for tri in mesh.indices.chunks_exact(3) {
            let a = mesh.positions[tri[0] as usize];
            let b = mesh.positions[tri[1] as usize];
            let c = mesh.positions[tri[2] as usize];
            assert!(
                (b - a).cross(c - a).length() > 1e-8,
                "{label}: degenerate tri"
            );
        }
        let bevy_mesh = mesh.to_mesh();
        assert!(
            bevy_mesh.attribute(Mesh::ATTRIBUTE_TANGENT).is_some(),
            "{label}: missing tangents"
        );
    }

    #[test]
    fn trepadeiras_crescem_monotonicamente_e_geram_malhas_validas() {
        let env = BuildingEnvelope::from_profile(&overgrown_cottage(), None);
        let mut prev_tris = 0_usize;
        for style in [
            VineStyle::Ivy,
            VineStyle::MossVine,
            VineStyle::Wisteria,
            VineStyle::Thorn,
            VineStyle::Withered,
        ] {
            let built = build_vine_meshes(
                &env,
                VineParams {
                    style,
                    growth: 0.75,
                    density: 1.0,
                    season: SeasonTint::Spring,
                    char_level: 0.0,
                    roof_integrity: 0.8,
                },
                42,
            );
            assert!(!built.stems.is_empty(), "{style:?} stems");
            assert!(!built.foliage.is_empty(), "{style:?} foliage");
            assert_valid_mesh(&built.stems, "vine stems");
            assert_valid_mesh(&built.foliage, "vine foliage");
        }

        for g in [0.15_f32, 0.45, 0.85] {
            let built = build_vine_meshes(
                &env,
                VineParams {
                    style: VineStyle::Ivy,
                    growth: g,
                    density: 1.0,
                    season: SeasonTint::Summer,
                    char_level: 0.0,
                    roof_integrity: 1.0,
                },
                77,
            );
            let tris = built.stems.triangle_count() + built.foliage.triangle_count();
            assert!(
                tris >= prev_tris,
                "trepadeiras devem crescer com growth={g}: {tris} < {prev_tris}"
            );
            prev_tris = tris;
        }
        assert!(prev_tris > 200);
    }

    #[test]
    fn ruina_e_destrocos_geram_malhas_validas_para_todas_as_pecas() {
        let env = BuildingEnvelope::from_profile(&aging_ruin(), None);
        let ruin = build_ruin_meshes(
            &env,
            RuinMeshParams {
                material: BuildingMaterialKind::TimberPlaster,
                ruin: 0.82,
                roof_integrity: 0.25,
                char_level: 0.35,
            },
            1337,
        );
        assert!(!ruin.wood.is_empty());
        assert!(!ruin.stone.is_empty());
        assert!(!ruin.roof.is_empty());
        assert_valid_mesh(&ruin.wood, "ruin wood");
        assert_valid_mesh(&ruin.stone, "ruin stone");
        assert_valid_mesh(&ruin.roof, "ruin roof");

        for kind in [
            DebrisKind::Brick,
            DebrisKind::RoofTile,
            DebrisKind::TimberBeam,
            DebrisKind::WindowShutter,
            DebrisKind::Door,
            DebrisKind::RubbleChunk,
        ] {
            let mesh = build_debris_mesh(kind, 99, 0.2);
            assert!(!mesh.is_empty(), "{kind:?}");
            assert_valid_mesh(&mesh, kind.key());
        }
    }

    #[test]
    fn edificio_envelhece_para_ruina_cresce_trepadeiras_e_solta_pecas() {
        let profile = aging_ruin();
        let envelope = BuildingEnvelope::from_profile(&profile, None);
        let mut state = BuildingState::from_profile(&profile, 7, 0.0);
        let env = BuildingEnvironment {
            delta_days: 1.0,
            day_of_year: 140.0, // primavera
            wind_dir: Vec2::X,
            wind_strength: 0.55,
            rain: 0.3,
            snow_depth: 0.0,
            temperature_c: 14.0,
            time_multiplier: 1.0,
        };
        let entity = Entity::from_bits(1);

        let initial_vines = state.vines;
        let initial_ruin = state.ruin;
        let mut total_detaches = 0_usize;
        let mut saw_roof_breach = false;
        let mut saw_stage_change = false;

        for _ in 0..25 {
            let out = step_building(entity, &mut state, &profile, &envelope, &env, 0.05, 1.0);
            total_detaches += out.detaches.len();
            saw_roof_breach |= out.roof_breached.is_some();
            saw_stage_change |= out.stage_changed.is_some();
        }

        assert!(
            state.vines > initial_vines + 0.5,
            "trepadeiras devem crescer"
        );
        assert!(state.ruin > initial_ruin + 0.5, "edifício deve virar ruína");
        assert!(
            state.roof_integrity < 0.45,
            "telhado deve rasgar com a ruína"
        );
        assert!(
            total_detaches >= 8,
            "peças devem desprender-se: {total_detaches}"
        );
        assert!(saw_roof_breach, "deve emitir evento de rasgão de telhado");
        assert!(saw_stage_change, "deve transitar de estágio de ruína");
    }

    /// Um telhado que cede aos poucos (milésimas por passo) avisa a cada
    /// décimo perdido. Antes, abaixo de 0,85, nunca mais havia rasgão e a
    /// tampa de neve/abrigo ficava a de um telhado inteiro.
    #[test]
    fn telhado_que_cede_aos_poucos_avisa_a_cada_decimo() {
        let profile = aging_ruin();
        let envelope = BuildingEnvelope::from_profile(&profile, None);
        let mut state = BuildingState::from_profile(&profile, 7, 0.0);
        state.ruin = 0.3;
        state.roof_integrity = 0.8;
        let env = BuildingEnvironment {
            delta_days: 0.0,
            day_of_year: 140.0,
            wind_dir: Vec2::X,
            wind_strength: 1.0,
            rain: 0.0,
            snow_depth: 0.0,
            temperature_c: 14.0,
            time_multiplier: 1.0,
        };
        let entity = Entity::from_bits(1);
        let mut breaches = 0;
        let start = state.roof_integrity;
        for _ in 0..200_000 {
            let out = step_building(entity, &mut state, &profile, &envelope, &env, 0.25, 0.0);
            breaches += usize::from(out.roof_breached.is_some());
            if state.roof_integrity < start - 0.25 {
                break;
            }
        }
        assert!(
            state.roof_integrity < start - 0.25,
            "as rajadas desgastam o telhado: {}",
            state.roof_integrity
        );
        assert!(breaches >= 2, "rasgões avisados: {breaches}");
    }

    #[test]
    fn comando_com_nan_nao_toca_no_estado() {
        let profile = village_timber();
        let envelope = BuildingEnvelope::from_profile(&profile, None);
        let mut state = BuildingState::from_profile(&profile, 1, 0.0);
        let e = Entity::from_bits(10);
        let (ruin, roof, vines) = (state.ruin, state.roof_integrity, state.vines);
        for cmd in [
            BuildingCommand::SetRuin {
                building: e,
                ruin: f32::NAN,
            },
            BuildingCommand::SetVines {
                building: e,
                vines: f32::NAN,
            },
            BuildingCommand::TearRoof {
                building: e,
                amount: f32::NAN,
                wind_dir: Vec2::X,
            },
            BuildingCommand::Repair {
                building: e,
                amount: f32::INFINITY,
                clear_vines: true,
            },
        ] {
            let out = apply_command(e, &mut state, &profile, &envelope, &cmd);
            assert!(out.detaches.is_empty(), "{cmd:?}");
        }
        assert_eq!(
            (state.ruin, state.roof_integrity, state.vines),
            (ruin, roof, vines)
        );
        assert!(state.ruin.is_finite() && state.roof_integrity.is_finite());
    }

    #[test]
    fn fogo_queima_trepadeiras_propaga_e_chuva_apaga() {
        let profile = village_timber();
        let envelope = BuildingEnvelope::from_profile(&profile, None);
        let mut a = BuildingState::from_profile(&profile, 1, 0.0);
        a.vines = 0.7;
        let mut b = BuildingState::from_profile(&profile, 2, 0.0);
        let e_a = Entity::from_bits(10);
        let e_b = Entity::from_bits(20);

        let ignite = apply_command(
            e_a,
            &mut a,
            &profile,
            &envelope,
            &BuildingCommand::Ignite {
                building: e_a,
                intensity: 0.85,
            },
        );
        assert!(a.fire.is_burning());
        assert_eq!(ignite.fire_events.len(), 1);

        // Seco + vento forte: queima trepadeiras, carboniza e propaga para B.
        let dry = BuildingEnvironment {
            wind_dir: Vec2::X,
            wind_strength: 0.9,
            rain: 0.0,
            ..Default::default()
        };
        for _ in 0..80 {
            step_building(e_a, &mut a, &profile, &envelope, &dry, 0.2, 0.0);
            let sources = [(
                e_a,
                Vec3::ZERO,
                a.fire.intensity,
                profile.fire_spread_radius,
            )];
            let mut targets = [(e_b, Vec3::new(3.5, 0.0, 0.0), true, 0.8, &mut b)];
            let _ = step_fire_spread(&sources, &mut targets, dry.wind_dir, dry.wind_strength, 0.2);
        }
        assert!(a.vines < 0.4, "fogo deve queimar trepadeiras");
        assert!(a.fire.char_level > 0.2, "fogo deve deixar fuligem");
        assert!(
            b.fire.is_burning(),
            "fogo deve propagar ao edifício vizinho a favor do vento"
        );

        // Chuva pesada apaga o fogo em A.
        let rain = BuildingEnvironment {
            rain: 1.0,
            wind_strength: 0.2,
            ..Default::default()
        };
        let mut extinguished = false;
        for _ in 0..80 {
            let out = step_building(e_a, &mut a, &profile, &envelope, &rain, 0.2, 0.0);
            if out
                .fire_events
                .iter()
                .any(|e| matches!(e.kind, FireEventKind::Extinguished))
            {
                extinguished = true;
            }
        }
        assert!(!a.fire.is_burning());
        assert!(extinguished, "chuva pesada deve apagar o incêndio");
    }

    #[test]
    fn snapshot_preserva_estado_no_roundtrip() {
        let mut state = BuildingState::from_profile(&aging_ruin(), 55, 0.0);
        state.ruin = 0.64;
        state.roof_integrity = 0.42;
        state.vines = 0.77;
        state.fire.char_level = 0.35;
        state.age_days = 19.5;
        let snap = state.snapshot();
        let json = serde_json::to_string(&snap).unwrap();
        let back: SavedBuildingSnapshot = serde_json::from_str(&json).unwrap();
        let mut restored = BuildingState::default();
        restored.apply_snapshot(&back);
        assert_eq!(restored.ruin, state.ruin);
        assert_eq!(restored.roof_integrity, state.roof_integrity);
        assert_eq!(restored.vines, state.vines);
        assert_eq!(restored.fire.char_level, state.fire.char_level);
        assert_eq!(restored.stage, RuinStage::Ruined);
    }

    #[test]
    fn plugin_monta_e_constroi_malhas_em_app_headless() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_plugins((BuildingSettingsPlugin, BuildingPlugin));

        let building = app
            .world_mut()
            .spawn((
                Name::new("casa-ruina"),
                Transform::IDENTITY,
                GlobalTransform::IDENTITY,
                BuildingSpec {
                    style: Some("ancient_ruin".into()),
                    ..Default::default()
                },
            ))
            .id();

        app.update();
        app.update();

        let state = app
            .world()
            .get::<BuildingState>(building)
            .expect("BuildingState");
        assert!(state.vines > 0.7);
        assert!(state.ruin > 0.7);
        let vine_meshes = app
            .world_mut()
            .query_filtered::<Entity, With<BuildingVineMesh>>()
            .iter(app.world())
            .count();
        let ruin_meshes = app
            .world_mut()
            .query_filtered::<Entity, With<BuildingRuinMesh>>()
            .iter(app.world())
            .count();
        assert!(vine_meshes >= 2, "caules + folhagem");
        assert!(ruin_meshes >= 2, "madeira + pedra/telhado em ruína");
    }

    #[test]
    fn todas_as_predefinicoes_e_telhados_planos_geram_malhas_validas() {
        let all = presets();
        assert_eq!(all.len(), 20);
        for profile in &all {
            let env = BuildingEnvelope::from_profile(profile, None);
            let vines = build_vine_meshes(
                &env,
                VineParams {
                    style: profile.vine_style,
                    growth: 0.72,
                    density: profile.vine_density,
                    season: SeasonTint::Summer,
                    char_level: 0.0,
                    roof_integrity: 0.65,
                },
                u64::from(profile.seed),
            );
            assert_valid_mesh(&vines.stems, &profile.key);
            assert_valid_mesh(&vines.foliage, &profile.key);
            let ruin = build_ruin_meshes(
                &env,
                RuinMeshParams {
                    material: profile.material,
                    ruin: 0.70,
                    roof_integrity: 0.35,
                    char_level: 0.1,
                },
                u64::from(profile.seed),
            );
            if !ruin.wood.is_empty() {
                assert_valid_mesh(&ruin.wood, &profile.key);
            }
            if !ruin.stone.is_empty() {
                assert_valid_mesh(&ruin.stone, &profile.key);
            }
            if !ruin.roof.is_empty() {
                assert_valid_mesh(&ruin.roof, &profile.key);
            }
        }

        // Muralha/torre plana (`RoofKind::Flat`) produz ameias quebradas em pedra sem telhado falso.
        let wall_profile = fortress_wall();
        let wall_env = BuildingEnvelope::from_profile(&wall_profile, None);
        let wall_ruin = build_ruin_meshes(
            &wall_env,
            RuinMeshParams {
                material: wall_profile.material,
                ruin: 0.72,
                roof_integrity: 0.30,
                char_level: 0.0,
            },
            404,
        );
        assert!(!wall_ruin.stone.is_empty());
        assert_valid_mesh(&wall_ruin.stone, "fortress_wall stone");
    }

    #[test]
    fn clima_de_bioma_modula_trepadeiras_neve_e_ruina() {
        let profile = roadside_shelter();
        let envelope = BuildingEnvelope::from_profile(&profile, None);
        let env = BuildingEnvironment {
            delta_days: 1.0,
            day_of_year: 172.0,
            wind_strength: 0.4,
            ..Default::default()
        };
        let e = Entity::from_bits(9);
        let mut swamp = BuildingState::from_profile(&profile, 1, 0.0);
        let mut desert = BuildingState::from_profile(&profile, 1, 0.0);
        let mut peaks = BuildingState::from_profile(&profile, 1, 0.0);

        for _ in 0..10 {
            step_building_with_biome(
                e,
                &mut swamp,
                &profile,
                &envelope,
                &env,
                BuildingBiomeClimate {
                    vine_growth_mult: 1.6,
                    decay_mult: 1.4,
                    fire_mult: 0.65,
                    perennial_snow_floor: 0.0,
                },
                0.1,
                1.0,
            );
            step_building_with_biome(
                e,
                &mut desert,
                &profile,
                &envelope,
                &env,
                BuildingBiomeClimate {
                    vine_growth_mult: 0.1,
                    decay_mult: 1.2,
                    fire_mult: 1.3,
                    perennial_snow_floor: 0.0,
                },
                0.1,
                1.0,
            );
            step_building_with_biome(
                e,
                &mut peaks,
                &profile,
                &envelope,
                &env,
                BuildingBiomeClimate {
                    vine_growth_mult: 0.15,
                    decay_mult: 1.0,
                    fire_mult: 0.9,
                    perennial_snow_floor: 0.85,
                },
                0.25,
                1.0,
            );
        }
        assert!(
            swamp.vines > desert.vines + 0.25,
            "pântano deve crescer mais trepadeiras"
        );
        assert!(
            peaks.snow > 0.35,
            "picos gelados mantêm neve no telhado mesmo no verão"
        );
    }

    #[test]
    fn reparacao_restaura_ruina_telhado_e_foco_desmonta_malhas_distantes() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_plugins((BuildingSettingsPlugin, BuildingPlugin));

        let near = app
            .world_mut()
            .spawn((
                Name::new("coluna-perto"),
                Transform::from_xyz(10.0, 0.0, 0.0),
                GlobalTransform::from_xyz(10.0, 0.0, 0.0),
                BuildingSpec {
                    style: Some("stone_monument".into()),
                    ruin: Some(0.8),
                    vines: Some(0.8),
                    ..Default::default()
                },
            ))
            .id();
        let _far = app
            .world_mut()
            .spawn((
                Name::new("coluna-longe"),
                Transform::from_xyz(600.0, 0.0, 0.0),
                GlobalTransform::from_xyz(600.0, 0.0, 0.0),
                BuildingSpec {
                    style: Some("stone_monument".into()),
                    ruin: Some(0.8),
                    vines: Some(0.8),
                    ..Default::default()
                },
            ))
            .id();
        app.world_mut().resource_mut::<BuildingFocus>().pos = Some(Vec3::ZERO);

        app.update();
        app.update();

        // Só o edifício próximo tem malhas montadas; o distante poupa geometria.
        let vine_meshes = app
            .world_mut()
            .query_filtered::<Entity, With<BuildingVineMesh>>()
            .iter(app.world())
            .count();
        assert_eq!(
            vine_meshes, 2,
            "apenas caules+folhagem do monumento próximo"
        );

        // Comando Repair reduz ruína, repara telhado e apara trepadeiras.
        app.world_mut().write_message(BuildingCommand::Repair {
            building: near,
            amount: 0.65,
            clear_vines: true,
        });
        app.update();
        let state = app.world().get::<BuildingState>(near).unwrap();
        assert!(state.ruin < 0.25, "ruína reparada: {}", state.ruin);
        assert!(
            state.roof_integrity > 0.9,
            "telhado restaurado: {}",
            state.roof_integrity
        );
        assert!(state.vines < 0.15, "trepadeiras aparadas: {}", state.vines);
    }
}
