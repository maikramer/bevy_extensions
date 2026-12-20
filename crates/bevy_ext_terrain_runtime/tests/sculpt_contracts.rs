//! Contratos da escultura volumétrica viva (`sculpt.rs`) sobre o streaming de
//! colunas: o porte dos conceitos `voxel_ops`/`persistence` do
//! `voxel-framework` para o campo SDF.

use std::time::Duration;

use bevy::prelude::*;
use bevy_ext_terrain_runtime::host::VoxelCollider;
use bevy_ext_terrain_runtime::plugin::{ChunkLodState, ColumnMeshBudget, TerrainChunk, TerrainPlugin};
use bevy_ext_terrain_runtime::runtime::{PendingTerrain, TerrainRuntime, bootstrap};
use bevy_ext_terrain_runtime::sculpt::{
    PendingSculptRestore, SculptOp, SculptRestoreGate, TerrainSculptPlugin, TerrainSculpted,
    VoxelEdit, VoxelEditLog, VoxelEditQueue,
};
use bevy_ext_terrain_runtime::settings::TerrainStreamingSettings;
use bevy_ext_terrain_runtime::spec::TerrainSpec;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::transform::TransformPlugin,
        TerrainPlugin,
        TerrainSculptPlugin,
    ))
    .init_resource::<Assets<Mesh>>()
    .init_resource::<Assets<StandardMaterial>>()
    .init_resource::<Assets<bevy_ext_terrain_runtime::TerrainChunkMaterial>>()
    .insert_resource(ColumnMeshBudget::default())
    .insert_resource(TerrainStreamingSettings::default())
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
    app.world_mut()
        .spawn((Camera3d::default(), pose, GlobalTransform::from(pose)));
    bootstrap(app.world_mut());
    app
}

fn drain(app: &mut App) {
    app.update();
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    while std::time::Instant::now() < deadline {
        app.update();
        let s = app.world().resource::<ChunkLodState>();
        if !s.busy && s.in_flight_columns() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn column(app: &App, x: u32, z: u32) -> Entity {
    app.world()
        .resource::<ChunkLodState>()
        .chunk_entity(UVec2::new(x, z))
        .expect("coluna residente")
}

fn sculpted(app: &mut App) -> Vec<TerrainSculpted> {
    app.world_mut()
        .resource_mut::<Messages<TerrainSculpted>>()
        .drain()
        .collect()
}

/// Cavar abre o chão no `sample`, re-mesha (malha + collider) só a coluna que
/// o traço toca, e a revisão da coluna converge para a combinada.
#[test]
fn dig_remeshes_only_the_touched_column() {
    let mut app = app();
    drain(&mut app);
    let ground = app.world().resource::<TerrainRuntime>().sample(32.0, 32.0);
    let far_rev = app
        .world()
        .get::<TerrainChunk>(column(&app, 0, 0))
        .unwrap()
        .built_edit_rev;
    sculpted(&mut app);

    assert!(app.world_mut().resource_mut::<VoxelEditQueue>().push(VoxelEdit::sphere(
        SculptOp::Dig,
        Vec3::new(32.0, ground, 32.0),
        4.0,
    )));
    // As mensagens vivem dois frames: lê-as logo a seguir ao traço.
    app.update();
    let msgs = sculpted(&mut app);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].op, Some(SculptOp::Dig));
    drain(&mut app);

    let rt = app.world().resource::<TerrainRuntime>();
    assert_eq!(rt.voxel.live_revision(), 1);
    let floor = rt.sample(32.0, 32.0);
    assert!((floor - (ground - 4.0)).abs() < 0.1, "fundo do buraco: {floor} vs {ground}");
    let hit = rt
        .raycast(Vec3::new(32.0, ground + 10.0, 32.0), -Vec3::Y, 30.0)
        .expect("o raio desce ao fundo");
    assert!((hit.point.y - floor).abs() < 0.05);

    let near = column(&app, 1, 1);
    let chunk = app.world().get::<TerrainChunk>(near).unwrap();
    assert_eq!(chunk.built_edit_rev, 1, "a coluna tocada convergiu");
    assert!(app.world().get::<VoxelCollider>(near).is_some(), "collider re-assado");
    let far = app.world().get::<TerrainChunk>(column(&app, 0, 0)).unwrap();
    assert_eq!(far.built_edit_rev, far_rev, "a coluna longe do traço não re-mesha");

    let log = app.world().resource::<VoxelEditLog>();
    assert_eq!(log.edits.len(), 1);
    assert!(log.dirty, "traço por gravar");
}

/// Cavar parado no mesmo sítio não empilha mods; depois de encher, cavar de
/// novo volta a entrar.
#[test]
fn repeated_strokes_coalesce() {
    let mut app = app();
    drain(&mut app);
    let ground = app.world().resource::<TerrainRuntime>().sample(32.0, 32.0);
    let c = Vec3::new(32.0, ground, 32.0);
    let push = |app: &mut App, e: VoxelEdit| {
        app.world_mut().resource_mut::<VoxelEditQueue>().push(e);
        app.update();
    };
    push(&mut app, VoxelEdit::sphere(SculptOp::Dig, c, 4.0));
    push(&mut app, VoxelEdit::sphere(SculptOp::Dig, c + Vec3::X * 0.5, 2.0));
    push(&mut app, VoxelEdit::sphere(SculptOp::Dig, c, 4.0));
    let q = app.world().resource::<VoxelEditQueue>();
    assert_eq!(q.applied, 1);
    assert_eq!(q.coalesced, 2);

    push(&mut app, VoxelEdit::sphere(SculptOp::Fill, c, 4.5));
    push(&mut app, VoxelEdit::sphere(SculptOp::Dig, c, 2.0));
    assert_eq!(app.world().resource::<VoxelEditQueue>().applied, 3);
    let rt = app.world().resource::<TerrainRuntime>();
    // O fill deixa uma cúpula por cima; o dig seguinte abre uma bolha de ar
    // lá dentro — o último traço ganha no centro.
    assert!(rt.voxel.density(&rt.base(), c) > 0.0, "o último traço ganha");
    assert!(rt.voxel.density(&rt.base(), c + Vec3::Y * 3.0) < 0.0, "a cúpula fica");
}

/// Persistência: restaurar repõe o registo sem o sujar, à espera da porta
/// enquanto a cena troca; um registo vazio devolve o mundo autorado.
#[test]
fn restore_waits_for_the_gate_and_starts_clean() {
    let mut app = app();
    drain(&mut app);
    let ground = app.world().resource::<TerrainRuntime>().sample(32.0, 32.0);
    let saved = vec![
        VoxelEdit::sphere(SculptOp::Dig, Vec3::new(32.0, ground, 32.0), 3.0).rough(0.2),
        VoxelEdit::capsule(
            SculptOp::Dig,
            Vec3::new(20.0, ground - 1.0, 32.0),
            Vec3::new(44.0, ground - 1.0, 32.0),
            1.5,
        ),
    ];
    app.insert_resource(SculptRestoreGate(false));
    app.insert_resource(PendingSculptRestore(Some(saved.clone())));
    app.update();
    assert_eq!(
        app.world().resource::<TerrainRuntime>().voxel.live_revision(),
        0,
        "porta fechada: nada entra"
    );
    app.insert_resource(SculptRestoreGate(true));
    drain(&mut app);

    let rt = app.world().resource::<TerrainRuntime>();
    assert_eq!(rt.voxel.live_mods().len(), 2);
    assert!(rt.sample(32.0, 32.0) < ground - 2.0);
    let log = app.world().resource::<VoxelEditLog>();
    assert_eq!(log.edits, saved);
    assert!(!log.dirty, "um mundo restaurado começa limpo");
    let rev = app.world().get::<TerrainChunk>(column(&app, 1, 1)).unwrap().built_edit_rev;
    assert_eq!(rev, rt.voxel.live_revision());

    app.insert_resource(PendingSculptRestore(Some(Vec::new())));
    drain(&mut app);
    let rt = app.world().resource::<TerrainRuntime>();
    assert!(rt.voxel.live_mods().is_empty());
    assert!((rt.sample(32.0, 32.0) - ground).abs() < 1e-3, "mundo autorado de volta");
    let rev_after = app.world().get::<TerrainChunk>(column(&app, 1, 1)).unwrap().built_edit_rev;
    assert!(rev_after > rev, "o reset re-mesha o que tirou");
}

/// O registo pertence ao campo: um runtime novo (troca de cena) esquece-o.
#[test]
fn a_rebuilt_runtime_drops_the_old_log() {
    let mut app = app();
    drain(&mut app);
    app.world_mut()
        .resource_mut::<VoxelEditQueue>()
        .push(VoxelEdit::sphere(SculptOp::Dig, Vec3::new(32.0, 5.0, 32.0), 2.0));
    app.update();
    assert_eq!(app.world().resource::<VoxelEditLog>().edits.len(), 1);
    // Recarga da cena: o bootstrap troca o campo por um sem camada viva.
    let fresh = app.world().resource::<TerrainRuntime>().voxel.without_live();
    app.world_mut().resource_mut::<TerrainRuntime>().voxel = std::sync::Arc::new(fresh);
    app.update();
    let log = app.world().resource::<VoxelEditLog>();
    assert!(log.edits.is_empty());
    assert!(!log.dirty);
}
