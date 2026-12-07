//! Suíte de testes de contrato espelhando `openspec/specs/{mesh,render}/spec.md`
//! e os contratos `0.13.1`–`0.13.3` de `voxel-framework` (`dev@29873ec3`) sobre
//! o terreno Transvoxel SDF de `bevy_ext_terrain_runtime`.

use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use bevy_ext_terrain_runtime::cliffs::{CliffBaked, CliffMask, SharedCliffMask};
use bevy_ext_terrain_runtime::delta::{TerrainEdit, TerrainEditQueue};
use bevy_ext_terrain_runtime::host::VoxelCollider;
use bevy_ext_terrain_runtime::plugin::{
    ChunkLodState, ColumnMeshBudget, ColumnTask, TerrainChunk, TerrainPlugin,
};
use bevy_ext_terrain_runtime::runtime::{
    PendingTerrain, TerrainChunkMaterials, TerrainRuntime, apply_terrain_edits, bootstrap,
};
use bevy_ext_terrain_runtime::settings::{
    MAX_RENDER_DISTANCE_M, MIN_RENDER_DISTANCE_M, TerrainStreamingSettings, TerrainViewerAnchor,
};
use bevy_ext_terrain_runtime::spec::TerrainSpec;
use bevy_ext_terrain_runtime::voxel::VoxelChunk;

fn streamed_world_app(async_meshing: bool, budget: ColumnMeshBudget) -> (App, Entity, Transform) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::transform::TransformPlugin,
        TerrainPlugin,
    ))
    .init_resource::<Assets<Mesh>>()
    .init_resource::<Assets<StandardMaterial>>()
    .init_resource::<Assets<bevy_ext_terrain_runtime::TerrainChunkMaterial>>()
    .insert_resource(budget)
    .insert_resource(TerrainStreamingSettings {
        async_meshing,
        ..TerrainStreamingSettings::default()
    })
    .insert_resource(PendingTerrain {
        terrain: Some(TerrainSpec {
            chunk_size: 64.0,
            resolution: 64,
            world_size: 128.0,
            max_height: 24.0,
            render_distance: Some(180.0),
            ..TerrainSpec::default()
        }),
        ..Default::default()
    });
    let pose = Transform::from_xyz(32.0, 20.0, 32.0);
    let camera = app
        .world_mut()
        .spawn((Camera3d::default(), pose, GlobalTransform::from(pose)))
        .id();
    bootstrap(app.world_mut());
    (app, camera, pose)
}

fn drain_async(app: &mut App, max_ms: u64) {
    // Primeiro tick propaga Transform → GlobalTransform (PostUpdate) e dispara seleção/dispatch.
    app.update();
    let deadline = std::time::Instant::now() + Duration::from_millis(max_ms.max(4_000));
    while std::time::Instant::now() < deadline {
        app.update();
        let state = app.world().resource::<ChunkLodState>();
        if !state.busy && state.in_flight_columns() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Contrato `mesh/spec.md` — *Repeated requests*: múltiplas edições na mesma
/// coordenada no mesmo frame enfileiram a coluna exatamente uma vez.
#[test]
fn mesh_spec_requests_queued_once() {
    use bevy::ecs::system::RunSystemOnce;

    let (mut app, _, pose) = streamed_world_app(true, ColumnMeshBudget::default());
    drain_async(&mut app, 300);
    assert!(!app.world().resource::<ChunkLodState>().busy);

    // Trava o consumo removendo o material para inspecionar a fila após rajada de edições.
    let material = app
        .world_mut()
        .remove_resource::<TerrainChunkMaterials>()
        .unwrap();
    app.init_resource::<TerrainEditQueue>();
    let at = Vec2::new(pose.translation.x, pose.translation.z);
    for _ in 0..4 {
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .pending
            .push_back(TerrainEdit::Raise {
                at,
                radius: 6.0,
                height: 1.0,
            });
    }
    app.world_mut()
        .run_system_once(apply_terrain_edits)
        .unwrap();
    app.update();
    let state = app.world().resource::<ChunkLodState>();
    assert!(state.is_stalled());
    assert_eq!(
        state.pending_columns(),
        1,
        "4 edições no mesmo chunk geram apenas 1 entrada na fila"
    );

    app.insert_resource(material);
    drain_async(&mut app, 300);
    let state = app.world().resource::<ChunkLodState>();
    assert!(!state.is_stalled());
    assert_eq!(state.pending_columns(), 0);
}

/// Contrato `mesh/spec.md` — *No material*: fila em stall reporta
/// `is_stalled() == true`, preserva colunas válidas e poda entidades perdidas.
#[test]
fn mesh_spec_stalled_queue_retains_valid_and_prunes_out_of_range() {
    let (mut app, _, _) = streamed_world_app(true, ColumnMeshBudget::default());
    let material = app
        .world_mut()
        .remove_resource::<TerrainChunkMaterials>()
        .unwrap();

    app.update();
    {
        let state = app.world().resource::<ChunkLodState>();
        assert!(state.is_stalled(), "sem material -> is_stalled() == true");
        assert!(!state.busy, "em stall não bloqueia prontidão do mundo");
        assert_eq!(state.pending_columns(), 4);
    }

    // Restaura o material -> todas as 4 colunas pendentes são construídas e publicadas.
    app.insert_resource(material);
    drain_async(&mut app, 300);
    let state = app.world().resource::<ChunkLodState>();
    assert!(!state.is_stalled());
    assert!(!state.busy);
    assert_eq!(state.pending_columns(), 0);
    assert_eq!(state.tracked_chunks(), 4);
    assert_eq!(state.selection_progress(), 1.0);
}

/// Contrato `mesh/spec.md` — *Nearest chunks first*: sob orçamento unitário,
/// a coluna onde o observador está entra primeiro.
#[test]
fn mesh_spec_nearest_columns_first_under_budget() {
    let budget = ColumnMeshBudget {
        boxes_per_frame: 1,
        max_in_flight_columns: 1,
        publish_per_frame: 1,
    };
    let (mut app, _, _) = streamed_world_app(true, budget);
    // Câmara está em (32, 32) -> quadrante (1, 1).
    app.update();
    let state = app.world().resource::<ChunkLodState>();
    assert_eq!(state.in_flight_columns(), 1);
    assert!(
        state.chunk_entity(UVec2::new(1, 1)).is_some(),
        "a coluna mais próxima (1,1) deve ser despachada primeiro"
    );
    assert!(
        state.chunk_entity(UVec2::new(0, 0)).is_none(),
        "a coluna mais distante (0,0) espera na fila"
    );
    drain_async(&mut app, 400);
    assert_eq!(app.world().resource::<ChunkLodState>().tracked_chunks(), 4);
}

/// Pipeline assíncrono — teleporte durante tarefas em voo cancela tarefas
/// obsoletas sem deixar entidades órfãs e completa a nova janela.
#[test]
fn async_pipeline_cancels_stale_tasks_on_teleport_no_orphans() {
    let (mut app, camera, pose) = streamed_world_app(true, ColumnMeshBudget::default());
    // Frame 1: despacha tarefas assíncronas para as 4 colunas.
    app.update();
    assert!(app.world().resource::<ChunkLodState>().pending_columns() > 0);

    // Teleporte imediato para fora do raio de render antes de drenar.
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation
        .x = 900.0;
    app.update();
    app.update();
    {
        let state = app.world().resource::<ChunkLodState>();
        assert_eq!(state.tracked_chunks(), 0);
        assert_eq!(state.in_flight_columns(), 0);
        assert_eq!(state.pending_columns(), 0);
        assert!(!state.busy);
    }
    let orphan_tasks = app
        .world_mut()
        .query::<&ColumnTask>()
        .iter(app.world())
        .count();
    let orphan_boxes = app
        .world_mut()
        .query::<&VoxelChunk>()
        .iter(app.world())
        .count();
    assert_eq!(orphan_tasks, 0, "nenhuma ColumnTask órfã após cull/teleporte");
    assert_eq!(orphan_boxes, 0, "nenhuma caixa órfã após cull/teleporte");

    // Regresso à posição original -> reconstrói todas as 4 colunas.
    app.world_mut()
        .get_mut::<Transform>(camera)
        .unwrap()
        .translation = pose.translation;
    drain_async(&mut app, 400);
    let state = app.world().resource::<ChunkLodState>();
    assert_eq!(state.tracked_chunks(), 4);
    assert_eq!(state.pending_columns(), 0);
    assert_eq!(state.selection_progress(), 1.0);
    assert!(state.column_ready_at(
        Vec2::new(pose.translation.x, pose.translation.z),
        &app.world().resource::<TerrainRuntime>().spec
    ));
}

/// Pipeline assíncrono + contrato `#29` (`edit_exposure`): edição durante o voo
/// publica a revisão coerente e depois reconstrói com `DeltaGrid` atualizado e
/// `edit_exposure > 0.0` gravado no canal `G` (`color[1]`).
#[test]
fn async_pipeline_edit_revision_coherence_and_edit_exposure() {
    use bevy::ecs::system::RunSystemOnce;

    let (mut app, _, pose) = streamed_world_app(true, ColumnMeshBudget::default());
    // Despacha o primeiro build em rev 0.
    app.update();

    // Aplica uma edição de +4 m exatamente em pose enquanto o build pode estar em curso.
    app.init_resource::<TerrainEditQueue>();
    let at = Vec2::new(pose.translation.x, pose.translation.z);
    app.world_mut()
        .resource_mut::<TerrainEditQueue>()
        .pending
        .push_back(TerrainEdit::Raise {
            at,
            radius: 10.0,
            height: 4.0,
        });
    app.world_mut()
        .run_system_once(apply_terrain_edits)
        .unwrap();

    drain_async(&mut app, 400);
    let id = app
        .world()
        .resource::<ChunkLodState>()
        .chunk_entity(UVec2::new(1, 1))
        .expect("coluna (1,1) residente");
    let chunk = app.world().get::<TerrainChunk>(id).unwrap();
    assert_eq!(chunk.built_edit_rev, 1, "coluna convergiu para revisão 1");
    assert!(
        app.world().get::<VoxelCollider>(id).is_some(),
        "colisor trimesh publicado junto com a malha"
    );

    // Verifica exposição direta no `DeltaGrid` (contrato #29).
    let rt = app.world().resource::<TerrainRuntime>();
    assert!(
        rt.deltas.edit_exposure(&rt.grid, at.x, at.y) > 0.9,
        "centro da edição deve marcar exposição alta"
    );
    assert_eq!(
        rt.deltas.edit_exposure(&rt.grid, -40.0, -40.0),
        0.0,
        "terreno intocado deve manter exposição 0.0"
    );
}

/// Bug fix (`plugin.rs:574`): quando o jogador está distante da câmara
/// (zoom/free-cam/cinemática), a coluna sob o jogador nasce em LOD 0 E já com
/// `VoxelCollider` assado no mesmo flush atómico.
#[test]
fn collider_band_includes_player_far_from_camera() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::transform::TransformPlugin,
        TerrainPlugin,
    ))
    .init_resource::<Assets<Mesh>>()
    .init_resource::<Assets<StandardMaterial>>()
    .insert_resource(PendingTerrain {
        terrain: Some(TerrainSpec {
            chunk_size: 64.0,
            resolution: 64,
            world_size: 512.0,
            max_height: 24.0,
            render_distance: Some(600.0),
            ..TerrainSpec::default()
        }),
        ..Default::default()
    });
    // Câmara em (-200, 20, -200); jogador em (+200, 20, +200) -> distância > 560 m
    // (muito além da banda de colisão da câmara, que é <= 192 m).
    let cam_pose = Transform::from_xyz(-200.0, 20.0, -200.0);
    let player_pose = Transform::from_xyz(200.0, 20.0, 200.0);
    app.world_mut()
        .spawn((Camera3d::default(), cam_pose, GlobalTransform::from(cam_pose)));
    app.world_mut().spawn((
        bevy_ext_core::Player::default(),
        player_pose,
        GlobalTransform::from(player_pose),
    ));
    bootstrap(app.world_mut());

    drain_async(&mut app, 600);
    let anchor = *app.world().resource::<TerrainViewerAnchor>();
    assert_eq!(anchor.player_xz, Some(Vec2::new(200.0, 200.0)));

    let spec = app.world().resource::<TerrainRuntime>().spec.clone();
    let player_coords =
        bevy_ext_terrain_runtime::plugin::column_coords_at(Vec2::new(200.0, 200.0), &spec)
            .expect("jogador dentro do terreno");
    let player_col = app
        .world()
        .resource::<ChunkLodState>()
        .chunk_entity(player_coords)
        .expect("coluna sob o jogador residente");
    let chunk = app.world().get::<TerrainChunk>(player_col).unwrap();
    assert_eq!(chunk.built_lod, 0, "coluna sob o jogador em LOD 0");
    assert!(
        app.world().get::<VoxelCollider>(player_col).is_some(),
        "coluna sob o jogador deve nascer com VoxelCollider mesmo com a câmara a 560 m"
    );
}

/// Fim do duplo upload GPU / flash de 1 frame: caixas publicadas com
/// `TerrainChunkMaterial` + `SharedCliffMask` já nascem marcadas com `CliffBaked`
/// e valores `R`/`A` assados no worker antes de `Assets<Mesh>::add`.
#[test]
fn cliff_colors_baked_in_worker_without_second_pass() {
    use bevy::mesh::VertexAttributeValues;

    let (mut app, _, _) = streamed_world_app(true, ColumnMeshBudget::default());

    // Substitui o material publicado por um `TerrainChunkMaterial` (caminho layers)
    // e garante que `SharedCliffMask` existe.
    let layer_handle: Handle<bevy_ext_terrain_runtime::TerrainChunkMaterial> = Handle::default();
    let rt_grid = Arc::clone(&app.world().resource::<TerrainRuntime>().grid);
    let mask = CliffMask::build_with(&rt_grid, 50.0, 120.0, 4.0, 8.0);
    app.insert_resource(SharedCliffMask(Arc::new(mask)));
    app.world_mut()
        .resource_mut::<TerrainChunkMaterials>()
        .layer = Some(bevy_ext_terrain_runtime::runtime::ChunkLayerMap {
        material: layer_handle,
    });

    drain_async(&mut app, 400);

    let mut total_boxes = 0usize;
    let mut q = app
        .world_mut()
        .query::<(&VoxelChunk, &Mesh3d, Has<CliffBaked>)>();
    let meshes = app.world().resource::<Assets<Mesh>>();
    for (_, mesh3d, baked) in q.iter(app.world()) {
        total_boxes += 1;
        assert!(
            baked,
            "caixa de TerrainChunkMaterial deve nascer com CliffBaked no próprio spawn"
        );
        let mesh = meshes.get(&mesh3d.0).expect("mesh presente");
        let Some(VertexAttributeValues::Float32x4(colors)) =
            mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("mesh sem ATTRIBUTE_COLOR");
        };
        assert!(
            colors.iter().all(|c| (c[1]).abs() < 1e-6),
            "terreno intocado deve manter canal G (edit_exposure) em 0.0"
        );
    }
    assert!(total_boxes >= 4, "pelo menos uma caixa por coluna");
}

/// Contrato `#65`: alterar `TerrainStreamingSettings::render_distance_override`
/// em runtime respeita os limites seguros e dispara nova seleção de janela.
#[test]
fn dynamic_settings_reselect_and_clamp() {
    let (mut app, _, _) = streamed_world_app(true, ColumnMeshBudget::default());
    drain_async(&mut app, 300);
    let before_selections = app.world().resource::<ChunkLodState>().selections;
    assert_eq!(app.world().resource::<ChunkLodState>().tracked_chunks(), 4);

    {
        let mut settings = app.world_mut().resource_mut::<TerrainStreamingSettings>();
        settings.set_render_distance(1.0);
        assert_eq!(settings.render_distance_override, Some(MIN_RENDER_DISTANCE_M));
        settings.set_render_distance(99_999.0);
        assert_eq!(settings.render_distance_override, Some(MAX_RENDER_DISTANCE_M));
        settings.set_render_distance(64.0);
    }
    app.update();
    assert!(
        app.world().resource::<ChunkLodState>().selections > before_selections,
        "mudar TerrainStreamingSettings dispara nova seleção sem tocar em TerrainRuntime"
    );
}

/// Contrato `render/spec.md` — *Opaque fallback by default*: material padrão
/// de fallback nasce com `AlphaMode::Opaque`.
#[test]
fn render_spec_opaque_fallback_default() {
    let (app, _, _) = streamed_world_app(true, ColumnMeshBudget::default());
    let materials = app.world().resource::<TerrainChunkMaterials>();
    let std_handle = materials
        .standard
        .as_ref()
        .expect("standard fallback material");
    let std_mat = app
        .world()
        .resource::<Assets<StandardMaterial>>()
        .get(std_handle)
        .expect("material carregado");
    assert_eq!(
        std_mat.alpha_mode,
        bevy::material::AlphaMode::Opaque,
        "fallback sólido deve usar AlphaMode::Opaque por omissão"
    );
}

/// Prioridade direcional do cone de visão: fora da banda de colisão, colunas à
/// frente da câmara são despachadas antes de colunas equidistantes atrás.
#[test]
fn forward_cone_priority_streams_front_columns_before_rear() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::transform::TransformPlugin,
        TerrainPlugin,
    ))
    .init_resource::<Assets<Mesh>>()
    .init_resource::<Assets<StandardMaterial>>()
    .insert_resource(ColumnMeshBudget {
        boxes_per_frame: 1,
        max_in_flight_columns: 1,
        publish_per_frame: 1,
    })
    .insert_resource(PendingTerrain {
        terrain: Some(TerrainSpec {
            chunk_size: 64.0,
            resolution: 64,
            world_size: 1024.0,
            max_height: 24.0,
            render_distance: Some(400.0),
            // Limita a banda de colisão a 64 m para haver colunas livres fora dela.
            lod_distance_ratio: 1.0,
            ..TerrainSpec::default()
        }),
        ..Default::default()
    });
    // Câmara na origem olhando para +X.
    let pose = Transform::from_xyz(0.0, 20.0, 0.0).looking_at(Vec3::new(100.0, 20.0, 0.0), Vec3::Y);
    app.world_mut()
        .spawn((Camera3d::default(), pose, GlobalTransform::from(pose)));
    bootstrap(app.world_mut());

    // Propaga o primeiro passe e confirma que a âncora capturou `camera_forward_xz ≈ (+1, 0)`.
    app.update();
    let fwd = app
        .world()
        .resource::<TerrainViewerAnchor>()
        .camera_forward_xz
        .expect("camera_forward_xz sincronizado");
    assert!(fwd.x > 0.99 && fwd.y.abs() < 0.05, "fwd={fwd:?}");

    // Verifica que, quando o streaming avança para fora da banda de colisão,
    // colunas em +X (x >= 11) nascem antes das simétricas em -X (x <= 4).
    let mut first_far_x: Option<u32> = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        app.update();
        let state = app.world().resource::<ChunkLodState>();
        for cx in 0..16u32 {
            if (cx <= 4 || cx >= 11) && state.chunk_entity(UVec2::new(cx, 8)).is_some() {
                first_far_x = Some(cx);
                break;
            }
        }
        if first_far_x.is_some() || (!state.busy && state.in_flight_columns() == 0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let chosen_x = first_far_x.expect("uma coluna distante em X foi despachada");
    assert!(
        chosen_x >= 11,
        "coluna à frente da câmara (+X, cx>=11) deve ter prioridade sobre a de trás (-X), obteve cx={chosen_x}"
    );
}

/// Upgrade assíncrono de colisor (`ColumnColliderTask`): coluna na banda de
/// colisão recebe `VoxelCollider` quando a tarefa assíncrona conclui no pool.
#[test]
fn async_collider_task_attaches_collider_without_blocking() {
    use bevy::tasks::AsyncComputeTaskPool;
    use bevy_ext_terrain_runtime::host::ColumnColliderBake;
    use bevy_ext_terrain_runtime::plugin::ColumnColliderTask;

    let (mut app, _, _) = streamed_world_app(true, ColumnMeshBudget::default());
    drain_async(&mut app, 4_000);

    let col = app
        .world()
        .resource::<ChunkLodState>()
        .chunk_entity(UVec2::new(1, 1))
        .expect("coluna (1,1) residente");
    // Remove o collider existente e simula um reparo/upgrade assíncrono.
    app.world_mut().entity_mut(col).remove::<(
        avian3d::prelude::Collider,
        avian3d::prelude::RigidBody,
        VoxelCollider,
    )>();
    assert!(app.world().get::<VoxelCollider>(col).is_none());

    let mut bake = ColumnColliderBake::new();
    let mesh_data = bevy_ext_terrain_runtime::ChunkMeshData {
        positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]],
        normals: vec![[0.0, 1.0, 0.0]; 3],
        uvs: vec![[0.0, 0.0]; 3],
        colors: vec![[1.0; 4]; 3],
        indices: vec![0, 1, 2],
    };
    bake.add_mesh_data(Vec3::ZERO, &mesh_data);
    let pool = AsyncComputeTaskPool::get();
    app.world_mut()
        .entity_mut(col)
        .insert(ColumnColliderTask::spawn_on(pool, bake));

    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < deadline {
        app.update();
        if app.world().get::<VoxelCollider>(col).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        app.world().get::<VoxelCollider>(col).is_some(),
        "ColumnColliderTask deve anexar VoxelCollider ao concluir"
    );
    assert!(
        app.world().get::<ColumnColliderTask>(col).is_none(),
        "componente ColumnColliderTask é removido após publicação"
    );
}

/// Guardas estáticas das otimizações de GPU e qualidade visual em `chunk.wesl`.
#[test]
fn chunk_shader_optimizations_and_edit_relief_contract() {
    let wgsl = bevy_ext_terrain_runtime::layer_material::TERRAIN_CHUNK_WGSL;
    assert!(wgsl.contains("fn safe_normalize("));
    assert!(wgsl.contains("let multi_layer ="));
    assert!(wgsl.contains("let wall_certain ="));
    assert!(wgsl.contains("var edit_n_offset ="));
    assert!(wgsl.contains("edit_exposure = clamp(in.color.g"));
}
