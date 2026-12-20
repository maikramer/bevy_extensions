//! Streaming do terreno Transvoxel. O bootstrap prepara o campo e os materiais;
//! o passe de colunas escolhe o LOD da janela visível, costura vizinhos 2:1
//! e distribui a construção por frames. Uma coluna só publica a geometria
//! staged e o collider quando todas as suas caixas estão prontas.
//!
//! O bootstrap isolado (ferramentas headless) ainda pode construir colunas
//! síncronas. O plugin adota-as quando encontra o terreno já materializado.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::runtime::{ChunkMaterialHandle, TerrainChunkMaterials, TerrainRuntime};
use super::settings::{
    TerrainStreamingSettings, TerrainViewerAnchor, sync_terrain_viewer_anchor,
};
use super::spec::{DEFAULT_LOD_HYSTERESIS, DEFAULT_LOD_RESELECT_DISTANCE, TerrainSpec};
use crate::profiling::{Group, timed};
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};
use std::time::{Duration, Instant};

/// Tag on every terrain chunk mesh entity managed by this plugin.
#[derive(Component, Debug, Clone, Copy, PartialEq, Reflect)]
#[type_path = "viber::terrain::plugin"]
#[reflect(Component)]
pub struct TerrainChunk {
    /// Chunk grid coordinates (x, z), 0-based from the world's -X/-Z corner.
    pub coords: UVec2,
    /// LOD the chunk *should* render at (selection output).
    pub lod: u8,
    /// LOD of the mesh currently attached (rebuild output).
    pub built_lod: u8,
    /// LOD dos 4 vizinhos (`[-X, +X, -Z, +Z]`) na altura em que as caixas
    /// desta coluna foram meshadas.
    ///
    /// As faces de transição do transvoxel são geometria: mudar o LOD de uma
    /// coluna muda o mesh das QUATRO vizinhas. Sem guardar com que vizinhança
    /// se construiu, a costura ficava selada contra um LOD que já não existe —
    /// um buraco que nada voltava a fechar.
    pub built_neighbours: [u8; 4],
    /// Revisão do overlay de edições vivas ([`super::delta::DeltaGrid`])
    /// com que a mesh desta coluna foi construída — uma coluna cujo rect
    /// cruza uma edição mais nova re-mesha (mesh + collider trimesh, pelo
    /// swap atómico de sempre).
    pub built_edit_rev: u64,
}

/// Revisão das edições vivas que uma coluna tem de igualar para estar em dia:
/// overlay de alturas ([`super::delta::DeltaGrid`]) + camada de escultura do
/// [`super::voxel::VoxelField`]. Ambas só sobem, portanto a soma também.
pub fn edit_revision(runtime: &TerrainRuntime) -> u64 {
    runtime
        .deltas
        .revision()
        .wrapping_add(runtime.voxel.live_revision())
}

/// Folga (m) à volta da coluna para um traço de escultura a re-meshar.
const SCULPT_SEAM_PAD: f32 = 4.0;

/// Per-terrain tracking state for the LOD plugin.
#[derive(Resource, Debug, Default, Reflect)]
#[type_path = "viber::terrain::plugin"]
#[reflect(Resource)]
pub struct ChunkLodState {
    /// Último passe acabou com trabalho por fazer (colunas a construir) —
    /// público para quem espera pelo streaming (o host, via `StreamingBoost`).
    pub busy: bool,
    /// `true` enquanto a fila tem trabalho mas não pode avançar por falta de
    /// material (contrato `openspec/specs/mesh/spec.md` de `voxel-framework`).
    stalled: bool,
    /// `true` after the one-shot adopt scan.
    adopted: bool,
    /// Terrain root entity (chunks attach here on respawn).
    root: Option<Entity>,
    /// Material captured from an adopted chunk, reused for respawns. Worlds
    /// that use the layer blend publish their (typed) handle via
    /// [`TerrainChunkMaterials`], which wins over this capture.
    material: Option<Handle<StandardMaterial>>,
    /// Camera XZ at the last full LOD evaluation (reselect gate).
    last_cam: Option<Vec2>,
    last_player: Option<Vec2>,
    last_render_distance: Option<f32>,
    last_refine: Option<bool>,
    /// O primeiro passe ou uma entidade pendente perdida exigem nova seleção.
    needs_selection: bool,
    /// Mais próxima no fim. Uma coluna parcial conserva o seu lugar.
    #[reflect(ignore)]
    queue: Vec<ColumnJob>,
    /// Colunas atualmente a construir em workers do `AsyncComputeTaskPool`.
    #[reflect(ignore)]
    in_flight: HashSet<UVec2>,
    /// Trabalhos na última seleção, antes de consumir o orçamento do frame.
    selected_jobs: usize,
    /// Número de seleções da janela nesta cena, para o profiler.
    pub selections: u64,
    /// Revisão do overlay de edições vista no último passe — mudar força o
    /// passe mesmo com a câmara parada (uma cratera não move a câmara).
    last_edit_rev: u64,
    /// Revisão da camada de escultura viva do `VoxelField` vista na última
    /// seleção: só os traços posteriores decidem que colunas re-meshar.
    last_voxel_rev: u64,
    /// Live chunk index by grid coords (despawn removes the entry).
    chunks: HashMap<UVec2, Entity>,
}

impl ChunkLodState {
    pub(crate) fn begin_streaming(&mut self, root: Entity) {
        *self = Self {
            root: Some(root),
            adopted: true,
            busy: true,
            needs_selection: true,
            ..Self::default()
        };
    }

    /// Colunas visíveis à espera de publicação, incluindo construções parciais
    /// e tarefas assíncronas em voo no `AsyncComputeTaskPool`.
    pub fn pending_columns(&self) -> usize {
        self.queue.len() + self.in_flight.len()
    }

    /// Colunas atualmente a construir em worker threads.
    pub fn in_flight_columns(&self) -> usize {
        self.in_flight.len()
    }

    /// `true` enquanto o meshing não pode avançar por ausência de material
    /// (contrato `PendingChunkMeshes::is_stalled` de `voxel-framework`).
    pub fn is_stalled(&self) -> bool {
        self.stalled
    }

    /// Fração de trabalhos publicados na janela atual. A primeira seleção
    /// ainda por fazer conta como zero; uma janela sem trabalho está pronta.
    pub fn selection_progress(&self) -> f32 {
        if self.needs_selection {
            return 0.0;
        }
        if self.selected_jobs == 0 {
            return 1.0;
        }
        (self.selected_jobs.saturating_sub(self.pending_columns()) as f32
            / self.selected_jobs as f32)
            .clamp(0.0, 1.0)
    }

    /// Number of chunks currently tracked.
    pub fn tracked_chunks(&self) -> usize {
        self.chunks.len()
    }

    /// Entity of the chunk at `coords`, if tracked.
    pub fn chunk_entity(&self, coords: UVec2) -> Option<Entity> {
        self.chunks.get(&coords).copied()
    }

    /// `true` quando a coluna que contém `world_xz` está carregada e publicada
    /// (nem na fila pendente nem em construção assíncrona). Usado pela guarda
    /// `wait_for_chunks` (contrato `#66` de `voxel-framework 0.13.2`).
    pub fn column_ready_at(&self, world_xz: Vec2, spec: &TerrainSpec) -> bool {
        let Some(coords) = column_coords_at(world_xz, spec) else {
            return true;
        };
        self.chunks.contains_key(&coords)
            && !self.in_flight.contains(&coords)
            && !self.queue.iter().any(|job| job.coords == coords)
    }
}

/// Coordenada da grelha de colunas que contém `world_xz`, ou `None` fora do campo.
pub fn column_coords_at(world_xz: Vec2, spec: &TerrainSpec) -> Option<UVec2> {
    let edge = chunk_edge(spec);
    if !(edge.is_finite() && edge > 0.0) || !(spec.world_size.is_finite() && spec.world_size > 0.0)
    {
        return None;
    }
    let half = spec.world_size * 0.5;
    if world_xz.x < -half || world_xz.x > half || world_xz.y < -half || world_xz.y > half {
        return None;
    }
    let rows = (spec.world_size / edge).ceil().max(1.0) as u32;
    let cx = (((world_xz.x + half) / edge).floor().max(0.0) as u32).min(rows - 1);
    let cz = (((world_xz.y + half) / edge).floor().max(0.0) as u32).min(rows - 1);
    Some(UVec2::new(cx, cz))
}

/// Terrain chunk LOD plugin — see module docs.
///
/// Does **not** register [`super::runtime::TerrainFeaturesPlugin`]; the CLI
/// wires both explicitly (double registration would panic).
#[derive(Default)]
pub struct TerrainPlugin;

/// Sets do terreno, para quem precisa de correr DEPOIS da grelha de colunas.
///
/// O `timed(...)` embrulha o sistema noutro tipo, por isso um
/// `.after(update_voxel_columns)` de fora não casa — a ordenação passa por
/// este set explícito.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SystemSet)]
pub enum TerrainSet {
    /// Spawn/refino/cull das colunas voxel (`update_voxel_columns`).
    Columns,
}

impl bevy::app::Plugin for TerrainPlugin {
    fn build(&self, app: &mut bevy::app::App) {
        app.init_resource::<ColumnMeshBudget>()
            .init_resource::<ChunkLodState>()
            .init_resource::<TerrainStreamingSettings>()
            .init_resource::<TerrainViewerAnchor>()
            .add_systems(
                bevy::app::Update,
                (
                    timed(Group::Terrain, adopt_chunks),
                    timed(Group::Terrain, sync_terrain_viewer_anchor),
                    timed(Group::Terrain, update_voxel_columns),
                    timed(Group::Terrain, bake_cliff_colors),
                )
                    .chain()
                    .in_set(TerrainSet::Columns),
            );
    }
}

/// Assa a máscara de cliff nas vertex colors das caixas voxel NOVAS
/// (R = wall space, A = fator de região) — o contrato que o `chunk.wgsl` lê
/// para o gate do triplanar, a meteorização brow→pé, o AO de contacto e a
/// distribuição de escorrimentos/musgo (antes do bake tudo nascia com
/// WALL_NEUTRAL constante e a pele das paredes ficava inerte). Uma caixa
/// nova (spawn ou troca de LOD) entra sem o marcador [`CliffBaked`] e é
/// apanhada na frame seguinte; a ordem contra `update_voxel_columns` não
/// importa por isso mesmo. Caixas do caminho StandardMaterial (tint) ficam
/// de fora — as cores delas SÃO o tint, não dados de parede.
fn bake_cliff_colors(
    mask: Option<Res<super::cliffs::CliffMask>>,
    mut meshes: ResMut<Assets<Mesh>>,
    boxes: Query<
        (
            Entity,
            &Mesh3d,
            &super::voxel::VoxelChunk,
            &MeshMaterial3d<super::layer_material::TerrainChunkMaterial>,
        ),
        Without<super::cliffs::CliffBaked>,
    >,
    mut commands: Commands,
) {
    let _probe = bevy_ext_core::perf_probe::Probe::new("terrain.bake_cliff_colors");
    let Some(mask) = mask else {
        return;
    };
    for (entity, mesh3d, chunk, _material) in &boxes {
        let Some(mut mesh) = meshes.get_mut(&mesh3d.0) else {
            continue;
        };
        // As posições do mesh são relativas à caixa; a máscara lê MUNDO.
        let origin = Vec2::new(chunk.origin.x, chunk.origin.z);
        #[allow(clippy::explicit_auto_deref)]
        // AssetMut<Mesh> → &mut Mesh precisa do deref explícito
        if super::cliffs::bake_cliff_colors(&mask, origin, &mut *mesh) > 0 {
            commands.entity(entity).insert(super::cliffs::CliffBaked);
        }
    }
}

/// Name prefix used by the bootstrap for chunk entities (`chunk {cz}-{cx}`).
const CHUNK_NAME_PREFIX: &str = "chunk ";

/// Entity name for a chunk, mirroring the bootstrap's naming scheme.
pub fn chunk_name(coords: UVec2) -> String {
    format!("chunk {}-{}", coords.y, coords.x)
}

/// Parses `chunk {cz}-{cx}` into `(cx, cz)` grid coords.
fn parse_chunk_name(name: &str) -> Option<UVec2> {
    let rest = name.strip_prefix(CHUNK_NAME_PREFIX)?;
    let (cz, cx) = rest.split_once('-')?;
    let (cx, cz) = (cx.trim().parse().ok()?, cz.trim().parse().ok()?);
    Some(UVec2::new(cx, cz))
}

/// One-shot: tag the bootstrap's chunk entities with [`TerrainChunk`], capture
/// the terrain root and the shared chunk material.
///
/// A coluna voxel é um grupo nomeado cujas caixas têm o mesh — a coluna já
/// nasce etiquetada pelo bootstrap, mas testes e respawn contam com a captura
/// do material a partir das caixas.
fn adopt_chunks(
    mut state: ResMut<ChunkLodState>,
    roots: Query<(Entity, &Name, &Children)>,
    tagged: Query<(), With<TerrainChunk>>,
    box_materials: Query<&MeshMaterial3d<StandardMaterial>, With<super::voxel::VoxelChunk>>,
    named: Query<&Name>,
    columns: Query<&Children>,
    mut commands: Commands,
) {
    if state.adopted {
        return;
    }
    state.adopted = true;
    for (root, name, children) in &roots {
        if name.as_str() != "terrain" {
            continue;
        }
        state.root = Some(root);
        for child in children.iter() {
            // Voxel column: a named group; the material comes from any box.
            let Ok(child_name) = named.get(child) else {
                continue;
            };
            let Some(coords) = parse_chunk_name(child_name.as_str()) else {
                continue;
            };
            if let Ok(kids) = columns.get(child) {
                for kid in kids.iter() {
                    if let Ok(mat) = box_materials.get(kid) {
                        state.material.get_or_insert(mat.0.clone());
                    }
                }
            }
            if tagged.get(child).is_ok() {
                continue;
            }
            commands.entity(child).insert(TerrainChunk {
                coords,
                lod: 0,
                built_lod: 0,
                built_neighbours: [super::voxel::spawn::NO_NEIGHBOUR; 4],
                built_edit_rev: 0,
            });
        }
    }
}

// ── Ladder de colunas voxel (o caminho default da migração volumétrica) ─────

/// Limite de caixas Transvoxel e tarefas assíncronas por Update, partilhado
/// entre carga inicial, respawn e remesh. Zero admite uma unidade para garantir
/// progresso. Porte do contrato de mesh scheduling de `voxel-framework 0.12.0–0.13.3`.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnMeshBudget {
    /// Máximo de caixas com geometria por Update no modo síncrono (`VAEL_TERRAIN_ASYNC=0`).
    pub boxes_per_frame: usize,
    /// Máximo de colunas construídas em paralelo no `AsyncComputeTaskPool`.
    pub max_in_flight_columns: usize,
    /// Máximo de colunas prontas publicadas no ECS por Update (suaviza uploads GPU).
    pub publish_per_frame: usize,
}

impl ColumnMeshBudget {
    pub const DEFAULT_BOXES_PER_FRAME: usize = 4;
    pub const DEFAULT_MAX_IN_FLIGHT_COLUMNS: usize = 4;
    pub const DEFAULT_PUBLISH_PER_FRAME: usize = 4;

    /// Sem teto de publicação ou caixas por frame.
    pub const UNLIMITED: Self = Self {
        boxes_per_frame: usize::MAX,
        max_in_flight_columns: 16,
        publish_per_frame: usize::MAX,
    };

    /// Cria um orçamento explícito de caixas por frame com os limites padrão de async.
    pub const fn new(boxes_per_frame: usize) -> Self {
        Self {
            boxes_per_frame,
            max_in_flight_columns: Self::DEFAULT_MAX_IN_FLIGHT_COLUMNS,
            publish_per_frame: Self::DEFAULT_PUBLISH_PER_FRAME,
        }
    }
}

impl Default for ColumnMeshBudget {
    fn default() -> Self {
        Self::new(Self::DEFAULT_BOXES_PER_FRAME)
    }
}

/// Tarefa assíncrona em curso para construir uma coluna no `AsyncComputeTaskPool`
/// (porte do pipeline de 2 estágios `ChunkTask` de `voxel-framework/src/generator/systems.rs`).
#[derive(Component)]
pub struct ColumnTask {
    target: u8,
    /// Chave codificada de vizinhança (`lod | 0x80*refined`).
    neighbours: [u8; 4],
    neighbours_raw: [u8; 4],
    refined: [bool; 4],
    edit_rev: u64,
    rebuild_after_publish: bool,
    task: Task<super::voxel::spawn::BuiltColumnPayload>,
}

/// Tarefa assíncrona leve só para o bake do colisor trimesh Avian quando uma
/// coluna já meshada entra na banda de colisão (ou durante reparo do host),
/// eliminando stalls síncronos de BVH na thread principal.
#[derive(Component)]
pub struct ColumnColliderTask {
    task: Task<Option<avian3d::prelude::Collider>>,
}

impl ColumnColliderTask {
    /// Despacha o bake do trimesh Avian em `pool`, consumindo os buffers de `bake`.
    pub fn spawn_on(
        pool: &AsyncComputeTaskPool,
        mut bake: crate::host::ColumnColliderBake,
    ) -> Self {
        let task = pool.spawn(async move {
            crate::terrain_profile_span!("terrain.worker_collider_bake");
            bake.bake_into()
        });
        Self { task }
    }
}

/// Multiplicador do orçamento durante um corte de cinemática (ecrã em negro).
const STREAMING_BOOST: usize = 10;
/// Multiplicador de concorrência/publicação no pipeline assíncrono durante carga/boost.
const ASYNC_BOOST: usize = 4;
/// Orçamento de TEMPO do passe voxel por frame. O orçamento de caixas
/// (4/frame) não chega: uma caixa refinada custa 2–5 ms e quatro delas
/// encostam o frame aos 20 ms; no teleporte, uma coluna de respawn pode
/// custar 40 ms sozinha. Este teto para de começar trabalho novo a meio do
/// frame e deixa o resto para o seguinte na fila de colunas.
const VOXEL_BUILD_BUDGET_MS: f32 = 3.5;
/// Durante um corte de cinemática o ecrã está em negro: pode-se gastar mais.
const VOXEL_BUILD_BUDGET_BOOST_MS: f32 = 18.0;

/// `VAEL_TERRAIN_BOOST=0` tira o boost de CARGA (o da cinemática fica) — é o
/// braço de A/B do arranque no mesmo binário.
fn load_boost_enabled() -> &'static bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ENABLED.get_or_init(|| {
        !std::env::var("VAEL_TERRAIN_BOOST")
            .is_ok_and(|value| matches!(value.as_str(), "0" | "false" | "off"))
    })
}

/// Estado de construção de uma coluna a meio de uma troca de LOD: as caixas
/// do `target` nascem escondidas (`staged`) sob o orçamento do frame; quando
/// `remaining` esvazia, as caixas velhas morrem e as staged ficam visíveis —
/// a troca é atómica (nunca dois LODs do mesmo chão desenhados ao mesmo
/// tempo, nem buraco durante o rebuild).
#[derive(Component, Reflect)]
#[type_path = "viber::terrain::plugin"]
#[reflect(Component)]
pub struct ColumnBuild {
    target: u8,
    /// Vizinhança com que as caixas `staged` estão a ser meshadas.
    neighbours: [u8; 4],
    /// Revisão de edições com que a fila foi computada.
    edit_rev: u64,
    staged: Vec<Entity>,
    remaining: Option<Vec<super::voxel::VoxelBoxSpec>>,
    bake_collision: bool,
    // Todas as caixas publicadas juntas amostram a mesma revisão das edições.
    #[reflect(ignore)]
    deltas: Arc<super::delta::DeltaGrid>,
    /// Triângulos das caixas já staged — no swap assa o trimesh da coluna,
    /// para mesh e collider trocarem no MESMO frame.
    #[reflect(ignore)]
    bake: crate::host::ColumnColliderBake,
}

impl ColumnBuild {
    fn new(
        target: u8,
        neighbours: [u8; 4],
        deltas: &Arc<super::delta::DeltaGrid>,
        edit_rev: u64,
    ) -> Self {
        Self {
            target,
            neighbours,
            edit_rev,
            deltas: Arc::clone(deltas),
            remaining: None,
            staged: Vec::new(),
            bake_collision: false,
            bake: crate::host::ColumnColliderBake::new(),
        }
    }

    fn publish(
        &mut self,
        entity: Entity,
        children: &Query<&Children>,
        boxes: &Query<(), With<super::voxel::VoxelChunk>>,
        commands: &mut Commands,
        in_collision_band: bool,
    ) {
        if let Ok(kids) = children.get(entity) {
            for kid in kids.iter() {
                if boxes.contains(kid) && !self.staged.contains(&kid) {
                    commands.entity(kid).despawn();
                }
            }
        }
        for &staged in &self.staged {
            commands.entity(staged).insert(Visibility::Inherited);
        }
        // Geometria e trimesh entram no mesmo flush. Se a coluna entrou na
        // banda durante a construção, o host recupera o collider da malha
        // completa publicada, sem aproveitar um bake parcial.
        let collider = (in_collision_band && self.bake_collision)
            .then(|| self.bake.bake_into())
            .flatten();
        if let Some(collider) = collider {
            commands.entity(entity).insert((
                collider,
                avian3d::prelude::RigidBody::Static,
                crate::host::VoxelCollider,
            ));
        } else {
            commands.entity(entity).remove::<(
                avian3d::prelude::Collider,
                avian3d::prelude::RigidBody,
                crate::host::VoxelCollider,
            )>();
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum ColumnRequest {
    Spawn,
    Rebuild(Entity),
    Resume(Entity),
}

#[derive(Debug, Clone, Copy)]
struct ColumnJob {
    coords: UVec2,
    lod: u8,
    neighbours: [u8; 4],
    refined: [bool; 4],
    request: ColumnRequest,
    rebuild_after_publish: bool,
}

impl ColumnJob {
    fn neighbour_key(&self) -> [u8; 4] {
        std::array::from_fn(|i| self.neighbours[i] | ((self.refined[i] as u8) << 7))
    }
}

/// Per-frame LOD pass over VOXEL columns: same select/hysteresis/budget/cull
/// machinery, dispatching Transvoxel meshing + cliff colors + Avian trimesh
/// baking onto [`AsyncComputeTaskPool`] by default (with deterministic staged
/// synchronous fallback when `settings.async_meshing == false` or no task pool).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_voxel_columns(
    mut state: ResMut<ChunkLodState>,
    cfg: (
        Res<ColumnMeshBudget>,
        Res<TerrainStreamingSettings>,
        Res<TerrainViewerAnchor>,
    ),
    runtime: Option<Res<TerrainRuntime>>,
    published: Option<Res<TerrainChunkMaterials>>,
    shared_cliff: Option<Res<super::cliffs::SharedCliffMask>>,
    editor: Query<&GlobalTransform, With<crate::host::EditorCamera>>,
    cameras: Query<
        (
            &GlobalTransform,
            Option<&bevy::camera::Camera>,
            Option<&bevy::camera::RenderTarget>,
        ),
        With<Camera3d>,
    >,
    players: Query<&GlobalTransform, With<bevy_ext_core::Player>>,
    mut columns: Query<(
        Entity,
        &mut TerrainChunk,
        Option<&mut ColumnBuild>,
        Option<&mut ColumnTask>,
        Option<&mut ColumnColliderTask>,
    )>,
    mut removed: RemovedComponents<TerrainChunk>,
    boxes: Query<(), With<super::voxel::VoxelChunk>>,
    children_q: Query<&Children>,
    mut meshes: ResMut<Assets<Mesh>>,
    boosts: (
        Option<Res<crate::host::StreamingBoost>>,
        Option<Res<bevy_ext_core::cinematic::LoadingStreaming>>,
    ),
    mut commands: Commands,
) {
    crate::terrain_profile_span!("terrain.update_voxel_columns");
    let (limits, settings, anchor) = cfg;
    let (boost, loading) = boosts;
    let Some(runtime) = runtime else {
        return;
    };
    if !state.adopted {
        return;
    }
    // Usa `TerrainViewerAnchor` (sincronizado antes deste sistema); cai para a
    // leitura direta de câmaras quando o sistema é invocado isoladamente.
    let Some(cam_xz) = anchor
        .eye_xz()
        .or_else(|| crate::host::active_camera_eye(&editor, &cameras).map(|p| Vec2::new(p.x, p.z)))
    else {
        return;
    };
    let cam_fwd_xz = anchor.camera_forward_xz;
    // O piso de LOD 0 e a banda de colisão olham câmara E herói.
    let player_xz: Option<Vec2> = anchor.player_xz.or_else(|| {
        players
            .iter()
            .next()
            .map(|t| Vec2::new(t.translation().x, t.translation().z))
    });
    let edit_rev = edit_revision(&runtime);
    let render_distance = settings.effective_render_distance(&runtime.spec);
    let refine_override = settings.refine_mods;

    // Poll não-bloqueante de bakes assíncronos de colisor em voo (`ColumnColliderTask`),
    // independente da fila de malhas — garante que reparos/upgrades de colisor
    // publiquem assim que terminam, mesmo com a fila de malhas vazia.
    {
        let spec = &runtime.spec;
        for (entity, chunk, _, _, mut col_task) in columns.iter_mut() {
            let Some(task) = col_task.as_mut() else {
                continue;
            };
            let Some(collider_opt) = block_on(poll_once(&mut task.task)) else {
                continue;
            };
            commands.entity(entity).remove::<ColumnColliderTask>();
            let in_band = spec.collision_resolution > 0
                && super::voxel::spawn::column_in_collision_band_any(
                    cam_xz,
                    player_xz,
                    chunk.coords,
                    spec,
                );
            if in_band && let Some(collider) = collider_opt {
                commands.entity(entity).insert((
                    collider,
                    avian3d::prelude::RigidBody::Static,
                    crate::host::VoxelCollider,
                ));
            }
        }
    }

    let Some(root) = state.root else { return };
    // Uma coluna criada pelo próprio scheduler já está no índice. Remoções
    // próprias (cull) também já saíram dele antes do flush de Commands.
    let lost =
        removed.read().count() > 0 && state.chunks.values().any(|id| columns.get(*id).is_err());
    // count() soma tamanhos de arquétipos; só reconciliamos entidades
    // individualmente quando há uma alteração externa.
    let population_changed = columns.count() != state.tracked_chunks();
    let moved = |last: Option<Vec2>, now: Option<Vec2>| match (last, now) {
        (Some(a), Some(b)) => a.distance(b) > DEFAULT_LOD_RESELECT_DISTANCE,
        _ => last != now,
    };
    let start = Instant::now();
    // Entidades cuja `ColumnTask` já teve `remove::<ColumnTask>()` enfileirado
    // neste frame (por cancelamento na seleção ou por conclusão no poll). Como
    // `Commands` só faz flush no fim do schedule, a query ainda vê o componente
    // até ao próximo frame — este conjunto evita ignorar um rebuild válido ou
    // fazer poll a uma tarefa acabada de cancelar.
    let mut removed_tasks: HashSet<Entity> = HashSet::new();
    if state.needs_selection
        || moved(state.last_cam, Some(cam_xz))
        || moved(state.last_player, player_xz)
        || runtime.is_changed()
        || settings.is_changed()
        || state.last_render_distance != Some(render_distance)
        || state.last_refine != refine_override
        || edit_rev != state.last_edit_rev
        || lost
        || population_changed
    {
        select_columns(
            &mut state,
            &runtime,
            cam_xz,
            cam_fwd_xz,
            player_xz,
            render_distance,
            refine_override,
            &mut columns,
            &mut removed_tasks,
            &mut commands,
        );
    }
    if state.queue.is_empty() && state.in_flight.is_empty() {
        state.stalled = false;
        state.busy = false;
        return;
    }

    let spec = &runtime.spec;
    let edge = chunk_edge(spec);
    let lod0_cell = lod0_step(spec) as f32;
    let voxel = &runtime.voxel;
    let material = published
        .as_ref()
        .and_then(|p| p.layer.as_ref())
        .map(|layer| ChunkMaterialHandle::Layer(layer.material.clone()))
        .or_else(|| {
            published
                .as_ref()
                .and_then(|p| p.standard.clone())
                .or_else(|| state.material.clone())
                .map(ChunkMaterialHandle::Standard)
        });
    let Some(material) = material else {
        // Contrato `openspec/specs/mesh/spec.md` (cenário *No material*):
        // reporta `is_stalled() == true`, mantém pedidos válidos e poda
        // entidades já descarregadas.
        let state = &mut *state;
        state.stalled = true;
        state.busy = false;
        let chunks_index = &state.chunks;
        state.queue.retain(|job| match job.request {
            ColumnRequest::Spawn => !chunks_index.contains_key(&job.coords),
            ColumnRequest::Rebuild(id) | ColumnRequest::Resume(id) => {
                chunks_index.get(&job.coords).copied() == Some(id) && columns.get(id).is_ok()
            }
        });
        return;
    };
    state.stalled = false;

    let load_boost = loading.as_deref().is_some_and(|loading| loading.0) && *load_boost_enabled();
    let boosted = boost.as_deref().is_some_and(|b| b.0) || load_boost;
    let uses_layer_material = matches!(material, ChunkMaterialHandle::Layer(_));
    let cliff_arc = shared_cliff.as_deref().map(|m| Arc::clone(&m.0));

    let async_pool = settings
        .async_meshing
        .then(AsyncComputeTaskPool::try_get)
        .flatten();

    if let Some(pool) = async_pool {
        let max_publish = limits
            .publish_per_frame
            .max(1)
            .saturating_mul(if boosted { ASYNC_BOOST } else { 1 });
        let max_in_flight = limits
            .max_in_flight_columns
            .max(1)
            .saturating_mul(if boosted { ASYNC_BOOST } else { 1 });

        // 1. Poll não-bloqueante + publicação atómica das colunas concluídas.
        {
            crate::terrain_profile_span!("terrain.poll_publish");
            let mut published_count = 0usize;
            for (entity, chunk, _, mut task_opt, _) in columns.iter_mut() {
                if published_count >= max_publish {
                    break;
                }
                if removed_tasks.contains(&entity) {
                    continue;
                }
                let Some(task) = task_opt.as_mut() else {
                    continue;
                };
                let Some(payload) = block_on(poll_once(&mut task.task)) else {
                    continue;
                };
                if let Ok(kids) = children_q.get(entity) {
                    for kid in kids.iter() {
                        if boxes.contains(kid) {
                            commands.entity(kid).despawn();
                        }
                    }
                }
                let in_collision_band = spec.collision_resolution > 0
                    && super::voxel::spawn::column_in_collision_band_any(
                        cam_xz,
                        player_xz,
                        chunk.coords,
                        spec,
                    );
                // Se a coluna entrou na banda de colisão a meio do voo (sem ter
                // assado o collider no worker), acumula os buffers antes de
                // mover `data` para `Assets<Mesh>` e despacha `ColumnColliderTask`
                // assíncrono — zero readback de Mesh e zero stall na main thread!
                let mut late_bake = (in_collision_band && !payload.baked_collision)
                    .then(crate::host::ColumnColliderBake::new);
                for (box_spec, data) in payload.boxes {
                    if let Some(bake) = late_bake.as_mut() {
                        bake.add_mesh_data(box_spec.origin, &data);
                    }
                    super::voxel::spawn_box_entity(
                        &mut commands,
                        &mut meshes,
                        entity,
                        &box_spec,
                        data,
                        &material,
                        true,
                        payload.cliff_baked,
                    );
                }
                if in_collision_band && payload.baked_collision {
                    commands.entity(entity).remove::<ColumnColliderTask>();
                    if let Some(collider) = payload.collider {
                        commands.entity(entity).insert((
                            collider,
                            avian3d::prelude::RigidBody::Static,
                            crate::host::VoxelCollider,
                        ));
                    } else {
                        commands.entity(entity).remove::<(
                            avian3d::prelude::Collider,
                            avian3d::prelude::RigidBody,
                            crate::host::VoxelCollider,
                        )>();
                    }
                } else if let Some(bake) = late_bake
                    && !bake.is_empty()
                {
                    commands.entity(entity).remove::<(
                        avian3d::prelude::Collider,
                        avian3d::prelude::RigidBody,
                        crate::host::VoxelCollider,
                    )>();
                    commands
                        .entity(entity)
                        .insert(ColumnColliderTask::spawn_on(pool, bake));
                } else {
                    commands.entity(entity).remove::<(
                        ColumnColliderTask,
                        avian3d::prelude::Collider,
                        avian3d::prelude::RigidBody,
                        crate::host::VoxelCollider,
                    )>();
                }
                commands.entity(entity).remove::<ColumnTask>();
                removed_tasks.insert(entity);
                commands.entity(entity).insert(TerrainChunk {
                    coords: chunk.coords,
                    lod: task.target,
                    built_lod: task.target,
                    built_neighbours: task.neighbours,
                    built_edit_rev: task.edit_rev,
                });
                state.in_flight.remove(&chunk.coords);
                if task.rebuild_after_publish {
                    state.queue.push(ColumnJob {
                        coords: chunk.coords,
                        lod: task.target,
                        neighbours: task.neighbours_raw,
                        refined: task.refined,
                        request: ColumnRequest::Rebuild(entity),
                        rebuild_after_publish: false,
                    });
                }
                published_count += 1;
            }
        }

        // 2. Despacho de novas tarefas para o `AsyncComputeTaskPool`.
        {
            crate::terrain_profile_span!("terrain.dispatch_async");
            while state.in_flight.len() < max_in_flight {
                let Some(job) = state.queue.pop() else {
                    break;
                };
                if state.in_flight.contains(&job.coords) {
                    continue;
                }
                let nkey = job.neighbour_key();
                let entity = match job.request {
                    ColumnRequest::Spawn => {
                        let id = super::voxel::spawn::spawn_column_root(
                            &mut commands,
                            root,
                            job.coords,
                            job.lod,
                            nkey,
                            edit_rev,
                        );
                        state.chunks.insert(job.coords, id);
                        id
                    }
                    ColumnRequest::Rebuild(id) | ColumnRequest::Resume(id) => {
                        let Ok((_, _, mut old_build, old_task, _)) = columns.get_mut(id) else {
                            state.needs_selection = true;
                            break;
                        };
                        if old_task.is_some() && !removed_tasks.contains(&id) {
                            state.in_flight.insert(job.coords);
                            continue;
                        }
                        // Transição limpa se houve troca de modo síncrono → assíncrono.
                        if let Some(mut b) = old_build.take() {
                            for e in b.staged.drain(..) {
                                commands.entity(e).despawn();
                            }
                            commands.entity(id).remove::<ColumnBuild>();
                        }
                        id
                    }
                };
                let bake_collision = spec.collision_resolution > 0
                    && super::voxel::spawn::column_in_collision_band_any(
                        cam_xz,
                        player_xz,
                        job.coords,
                        spec,
                    );
                let task_spec = spec.clone();
                let task_grid = Arc::clone(&runtime.grid);
                let task_deltas = Arc::clone(&runtime.deltas);
                let task_voxel = Arc::clone(&runtime.voxel);
                let task_cliff = cliff_arc.clone();
                let task_rev = edit_revision(&runtime);
                let task = pool.spawn(async move {
                    super::voxel::spawn::build_column_payload(
                        &task_spec,
                        &task_grid,
                        &task_deltas,
                        &task_voxel,
                        task_cliff.as_deref(),
                        edge,
                        lod0_cell,
                        job.lod,
                        job.coords,
                        job.neighbours,
                        job.refined,
                        uses_layer_material,
                        bake_collision,
                        refine_override,
                    )
                });
                commands.entity(entity).insert(ColumnTask {
                    target: job.lod,
                    neighbours: nkey,
                    neighbours_raw: job.neighbours,
                    refined: job.refined,
                    edit_rev: task_rev,
                    rebuild_after_publish: job.rebuild_after_publish,
                    task,
                });
                state.in_flight.insert(job.coords);
            }
        }

        state.busy =
            state.needs_selection || !state.queue.is_empty() || !state.in_flight.is_empty();
        return;
    }

    // Fallback síncrono (`VAEL_TERRAIN_ASYNC=0` ou app sem TaskPool): se havia
    // tarefas assíncronas em curso (troca viva de config), cancela-as e re-seleciona.
    if !state.in_flight.is_empty() {
        for (entity, chunk, _, task_opt, _) in columns.iter_mut() {
            if task_opt.is_some() {
                commands.entity(entity).remove::<ColumnTask>();
                state.in_flight.remove(&chunk.coords);
            }
        }
        state.in_flight.clear();
        state.needs_selection = true;
        state.busy = true;
        return;
    }

    let mut budget =
        limits
            .boxes_per_frame
            .max(1)
            .saturating_mul(if boosted { STREAMING_BOOST } else { 1 });
    let mut visits = budget.saturating_mul(16);
    let budget_ms = if boosted {
        VOXEL_BUILD_BUDGET_BOOST_MS
    } else {
        VOXEL_BUILD_BUDGET_MS
    };
    let deadline = start + Duration::from_secs_f32(budget_ms * 1.0e-3);
    let mut attempted = false;
    while let Some(job) = state.queue.last().copied() {
        if budget == 0 || visits == 0 || (attempted && Instant::now() >= deadline) {
            break;
        }
        let ColumnJob {
            coords,
            lod,
            neighbours,
            refined,
            request,
            ..
        } = job;
        let mut new_build = None;
        let mut current;
        let entity;
        let b = match request {
            ColumnRequest::Resume(id) => {
                entity = id;
                let Ok((_, _, Some(build), _, _)) = columns.get_mut(id) else {
                    state.needs_selection = true;
                    break;
                };
                current = build;
                &mut *current
            }
            ColumnRequest::Spawn | ColumnRequest::Rebuild(_) => {
                let nkey = job.neighbour_key();
                entity = if let ColumnRequest::Rebuild(id) = request {
                    id
                } else {
                    let id = super::voxel::spawn::spawn_column_root(
                        &mut commands,
                        root,
                        coords,
                        lod,
                        nkey,
                        edit_rev,
                    );
                    state.chunks.insert(coords, id);
                    id
                };
                new_build.insert(ColumnBuild::new(lod, nkey, &runtime.deltas, edit_revision(&runtime)))
            }
        };
        let in_collision_band = spec.collision_resolution > 0
            && super::voxel::spawn::column_in_collision_band_any(cam_xz, player_xz, coords, spec);
        let base = super::delta::EditedBase {
            grid: &runtime.grid,
            deltas: &b.deltas,
        };
        if b.remaining.is_none() {
            b.bake_collision = in_collision_band;
            b.remaining = Some(super::voxel::spawn::column_boxes_with_refine(
                spec,
                &base,
                voxel,
                edge,
                lod0_cell,
                b.target,
                coords,
                neighbours,
                refined,
                refine_override,
            ));
        }
        let remaining = b.remaining.as_mut().expect("planned column");
        // A primeira caixa pode avançar mesmo quando a seleção esgotou o tempo.
        visits -= 1;
        while budget > 0 && !(attempted && Instant::now() >= deadline) {
            let Some(box_spec) = remaining.pop() else {
                break;
            };
            attempted = true;
            if let Some(mut data) =
                super::voxel::build_box_mesh(spec, &base, voxel, &box_spec, uses_layer_material)
            {
                let mut cliff_baked = false;
                if uses_layer_material {
                    let origin_xz = Vec2::new(box_spec.origin.x, box_spec.origin.z);
                    if let Some(mask) = cliff_arc.as_deref() {
                        super::cliffs::bake_cliff_colors_on_data(mask, origin_xz, &mut data);
                        cliff_baked = true;
                    }
                    b.deltas
                        .bake_edit_exposure_on_data(&runtime.grid, origin_xz, &mut data);
                }
                if b.bake_collision {
                    b.bake.add_mesh_data(box_spec.origin, &data);
                }
                b.staged.push(super::voxel::spawn_box_entity(
                    &mut commands,
                    &mut meshes,
                    entity,
                    &box_spec,
                    data,
                    &material,
                    false,
                    cliff_baked,
                ));
                budget = if box_spec.refined { 0 } else { budget - 1 };
            }
            if visits == 0 {
                break;
            }
            visits -= 1;
        }
        // Se a última caixa consumiu o frame, publica a coluna e assa o
        // trimesh no próximo. Sem novas caixas esse swap avança de imediato.
        let defer_bake = in_collision_band && attempted && Instant::now() >= deadline;
        if remaining.is_empty() && !defer_bake {
            b.publish(
                entity,
                &children_q,
                &boxes,
                &mut commands,
                in_collision_band,
            );
            if matches!(request, ColumnRequest::Resume(_)) {
                commands.entity(entity).remove::<ColumnBuild>();
            }
            commands.entity(entity).insert(TerrainChunk {
                coords,
                lod: b.target,
                built_lod: b.target,
                built_neighbours: b.neighbours,
                built_edit_rev: b.edit_rev,
            });
            if job.rebuild_after_publish {
                // A edição chegou durante o build. Publica esta revisão inteira
                // e mantém a mesma entrada para reconstruir com a revisão nova.
                let next = state.queue.last_mut().unwrap();
                next.request = ColumnRequest::Rebuild(entity);
                next.rebuild_after_publish = false;
                break;
            }
            state.queue.pop();
        } else {
            if let Some(build) = new_build {
                commands.entity(entity).insert(build);
                state.queue.last_mut().unwrap().request = ColumnRequest::Resume(entity);
            }
            // A coluna parcial volta a ser a primeira no próximo Update,
            // depois de o componente e as caixas staged entrarem no ECS.
            break;
        }
    }
    state.busy = state.needs_selection || !state.queue.is_empty() || !state.in_flight.is_empty();
}

/// Prioridade de streaming (menor = constrói primeiro):
/// - Banda de colisão (`cam_xz` ou `player_xz`): distância pura (tier 0,
///   nunca atrasada pela direção da câmara).
/// - Fora da banda de colisão: ponderação direcional suave pelo cone de
///   visão (`1.0×` à frente, `1.35×` lateral, `1.70×` atrás).
pub(crate) fn column_priority_score(
    col_center: Vec2,
    cam_xz: Vec2,
    cam_fwd_xz: Option<Vec2>,
    player_xz: Option<Vec2>,
    edge: f32,
    collision_keep: f32,
) -> f32 {
    let cam_dist = col_center.distance(cam_xz);
    let nearest = match player_xz {
        Some(p) => cam_dist.min(col_center.distance(p)),
        None => cam_dist,
    };
    if chunk_aabb_distance(nearest, edge) <= collision_keep {
        return nearest;
    }
    let dir_weight = match cam_fwd_xz.filter(|f| f.length_squared() > 0.25) {
        Some(fwd) => {
            let to_col = (col_center - cam_xz).normalize_or_zero();
            let alignment = to_col.dot(fwd.normalize()).clamp(-1.0, 1.0);
            1.35 - 0.35 * alignment
        }
        None => 1.0,
    };
    collision_keep + edge + cam_dist * dir_weight
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn select_columns(
    state: &mut ChunkLodState,
    runtime: &TerrainRuntime,
    cam_xz: Vec2,
    cam_fwd_xz: Option<Vec2>,
    player_xz: Option<Vec2>,
    render_distance: f32,
    refine_override: Option<bool>,
    columns: &mut Query<(
        Entity,
        &mut TerrainChunk,
        Option<&mut ColumnBuild>,
        Option<&mut ColumnTask>,
        Option<&mut ColumnColliderTask>,
    )>,
    removed_tasks: &mut HashSet<Entity>,
    commands: &mut Commands,
) {
    crate::terrain_profile_span!("terrain.select_voxel_columns");
    state.selections += 1;
    state.last_cam = Some(cam_xz);
    state.last_player = player_xz;
    state.last_render_distance = Some(render_distance);
    state.last_refine = refine_override;
    state.needs_selection = false;
    let edit_rev = edit_revision(&runtime);
    state.last_edit_rev = edit_rev;
    // Caixa (XZ) dos traços de escultura desde a última seleção.
    let voxel_changed = runtime.voxel.live_changed_since(state.last_voxel_rev);
    state.last_voxel_rev = runtime.voxel.live_revision();
    state.chunks.clear();
    state.in_flight.clear();
    for (e, c, _, task, _) in columns.iter() {
        state.chunks.insert(c.coords, e);
        if task.is_some() {
            state.in_flight.insert(c.coords);
        }
    }
    let spec = &runtime.spec;
    let edge = chunk_edge(spec);
    let half = spec.world_size * 0.5;
    let max_lod = max_lod_for(spec, edge);
    let margin = hysteresis_margin(spec);
    let voxel = &runtime.voxel;
    let collision_keep = crate::host::collision_keep_within(spec);
    let center_of = |coords: UVec2| {
        Vec2::new(
            -half + coords.x as f32 * edge + edge * 0.5,
            -half + coords.y as f32 * edge + edge * 0.5,
        )
    };

    let rows = (spec.world_size / edge).ceil().max(1.0) as u32;
    let lo = |axis: f32| ((axis - render_distance + half - edge) / edge).ceil();
    let hi = |axis: f32| ((axis + render_distance + half) / edge).floor();
    let first = |v: f32| v.max(0.0).min(rows as f32 - 1.0) as u32;
    let last = |v: f32| v.min(rows as f32 - 1.0).max(0.0) as u32;
    let (min_cx_v, max_cx_v) = (lo(cam_xz.x), hi(cam_xz.x));
    let (min_cz_v, max_cz_v) = (lo(cam_xz.y), hi(cam_xz.y));
    let min_cx = first(min_cx_v);
    let max_cx = last(max_cx_v);
    let min_cz = first(min_cz_v);
    let max_cz = last(max_cz_v);
    let mut lod_field = LodField::new(rows);
    for cz in min_cz..=max_cz {
        for cx in min_cx..=max_cx {
            let coords = UVec2::new(cx, cz);
            let dist = center_of(coords).distance(cam_xz);
            if chunk_aabb_distance(dist, edge) > render_distance {
                continue;
            }
            let lod = match state.chunks.get(&coords).and_then(|e| columns.get(*e).ok()) {
                Some((_, chunk, _, _, _)) => {
                    select_lod(dist, spec.lod_distance(), chunk.built_lod, max_lod, margin)
                }
                None => raw_lod(dist, spec.lod_distance(), max_lod),
            };
            let nearest = match player_xz {
                Some(p) => dist.min(center_of(coords).distance(p)),
                None => dist,
            };
            let lod = if chunk_aabb_distance(nearest, edge) < collision_keep {
                0
            } else {
                lod
            };
            lod_field.set(coords, lod);
        }
    }
    lod_field.clamp_two_to_one_in(max_lod, min_cx, max_cx, min_cz, max_cz);

    let mut queue = std::mem::take(&mut state.queue);
    queue.clear();
    let edit_bounds = runtime.deltas.bounds();
    for (entity, mut chunk, mut build, mut task, _) in columns.iter_mut() {
        let dist = center_of(chunk.coords).distance(cam_xz);
        if chunk_aabb_distance(dist, edge) > render_distance {
            state.chunks.remove(&chunk.coords);
            state.in_flight.remove(&chunk.coords);
            // Despawn recursivo: as caixas e eventual `ColumnTask` morrem juntos.
            commands.entity(entity).despawn();
            continue;
        }
        chunk.lod = lod_field.get(chunk.coords).unwrap_or_else(|| {
            select_lod(dist, spec.lod_distance(), chunk.built_lod, max_lod, margin)
        });
        let neighbours = lod_field.neighbours(chunk.coords);
        let refined = super::voxel::spawn::refined_neighbours_with(
            &lod_field,
            voxel,
            spec,
            edge,
            chunk.coords,
            refine_override,
        );
        let mut job = ColumnJob {
            coords: chunk.coords,
            lod: chunk.lod,
            neighbours,
            refined,
            request: ColumnRequest::Resume(entity),
            rebuild_after_publish: false,
        };
        let nkey = job.neighbour_key();
        let overlaps_edit = || {
            let half = edge * 0.5;
            let cx = -runtime.spec.world_size * 0.5 + chunk.coords.x as f32 * edge + half;
            let cz = -runtime.spec.world_size * 0.5 + chunk.coords.y as f32 * edge + half;
            // O mesher amostra ~1,5 células para lá da coluna (normais e
            // costura): um traço encostado à borda também a re-mesha.
            let pad = half + SCULPT_SEAM_PAD;
            edit_bounds.is_some_and(|(min, max)| {
                cx + half >= min.x && cx - half <= max.x && cz + half >= min.y && cz - half <= max.y
            }) || voxel_changed.is_some_and(|b| {
                cx + pad >= b.min.x && cx - pad <= b.max.x && cz + pad >= b.min.z && cz - pad <= b.max.z
            })
        };
        let stale = chunk.lod != chunk.built_lod
            || nkey != chunk.built_neighbours
            || (chunk.built_edit_rev != edit_rev && overlaps_edit());
        if let Some(t) = task.as_mut() {
            if t.target != chunk.lod || t.neighbours != nkey {
                // O alvo mudou a meio do voo: cancela a tarefa obsoleta e reenfileira.
                commands.entity(entity).remove::<ColumnTask>();
                removed_tasks.insert(entity);
                state.in_flight.remove(&chunk.coords);
                job.request = ColumnRequest::Rebuild(entity);
                queue.push(job);
            } else {
                // Mesma topologia de LOD/costuras: mantém em voo; se uma edição
                // chegou depois do dispatch, agenda rebuild logo após publicação.
                if t.edit_rev != edit_rev && overlaps_edit() {
                    t.rebuild_after_publish = true;
                }
                state.in_flight.insert(chunk.coords);
            }
            continue;
        }
        match build.as_mut() {
            Some(b) if b.target != chunk.lod || b.neighbours != nkey => {
                for e in b.staged.drain(..) {
                    commands.entity(e).despawn();
                }
                **b = ColumnBuild::new(chunk.lod, nkey, &runtime.deltas, edit_rev);
            }
            Some(b) => job.rebuild_after_publish = b.edit_rev != edit_rev && overlaps_edit(),
            None if stale => job.request = ColumnRequest::Rebuild(entity),
            None => continue,
        }
        queue.push(job);
    }
    for cz in min_cz..=max_cz {
        for cx in min_cx..=max_cx {
            let coords = UVec2::new(cx, cz);
            if let Some(lod) = lod_field.get(coords)
                && !state.chunks.contains_key(&coords)
            {
                queue.push(ColumnJob {
                    coords,
                    lod,
                    neighbours: lod_field.neighbours(coords),
                    refined: super::voxel::spawn::refined_neighbours_with(
                        &lod_field,
                        voxel,
                        spec,
                        edge,
                        coords,
                        refine_override,
                    ),
                    request: ColumnRequest::Spawn,
                    rebuild_after_publish: false,
                });
            }
        }
    }
    // Ordem inversa para consumir com last/pop em O(1): banda de colisão
    // sempre primeiro, seguida pelas colunas dentro do cone de visão.
    queue.sort_unstable_by(|a, b| {
        let score = |j: &ColumnJob| {
            column_priority_score(
                center_of(j.coords),
                cam_xz,
                cam_fwd_xz,
                player_xz,
                edge,
                collision_keep,
            )
        };
        score(b)
            .total_cmp(&score(a))
            .then_with(|| (b.coords.y, b.coords.x).cmp(&(a.coords.y, a.coords.x)))
    });
    state.selected_jobs = queue.len() + state.in_flight.len();
    state.queue = queue;
}

/// Distância da câmara à AABB XZ do chunk: `max(0, dist_centro − meia-edge)`.
/// Chunks são quadrados axis-aligned — 0 com a câmara dentro do quadrado;
/// fora, a folga até à borda mais próxima. Cull e respawn partilham a
/// métrica para nenhum dos dois ignorar um chunk cujo corpo ainda cabe no
/// raio de render.
pub(crate) fn chunk_aabb_distance(dist_center: f32, edge: f32) -> f32 {
    (dist_center - edge * 0.5).max(0.0)
}

/// LOD de cada coluna da grelha, já com o clamp 2:1 aplicado.
///
/// O transvoxel só sabe construir uma ponte de **um** nível: uma face de
/// transição remalha a fiada exterior a meia escala, e nada mais. O `raw_lod`
/// sozinho quase chega — as bandas de LOD dobram de largura e duas colunas
/// vizinhas distam no máximo `edge·√2` — mas a histerese e o respawn deixam
/// uma coluna atrasada o suficiente para abrir um degrau de dois níveis. Esse
/// degrau seria um buraco no chão, não uma costura.
///
/// Por isso a regra do **quadtree restrito**: baixar (afinar) até nenhuma
/// coluna diferir mais de um nível dos seus quatro vizinhos. O relaxamento só
/// AFINA, portanto termina sempre.
#[derive(Debug, Clone)]
pub(crate) struct LodField {
    rows: u32,
    /// `None` = coluna fora do raio de render: não desenha nada e não
    /// restringe ninguém.
    lods: Vec<Option<u8>>,
}

impl LodField {
    pub(crate) fn new(rows: u32) -> Self {
        Self {
            rows,
            lods: vec![None; (rows as usize).saturating_mul(rows as usize)],
        }
    }

    fn index(&self, coords: UVec2) -> Option<usize> {
        if coords.x >= self.rows || coords.y >= self.rows {
            return None;
        }
        Some(coords.y as usize * self.rows as usize + coords.x as usize)
    }

    pub(crate) fn set(&mut self, coords: UVec2, lod: u8) {
        if let Some(i) = self.index(coords) {
            self.lods[i] = Some(lod);
        }
    }

    pub(crate) fn get(&self, coords: UVec2) -> Option<u8> {
        self.index(coords).and_then(|i| self.lods[i])
    }

    /// LODs dos quatro vizinhos em `[-X, +X, -Z, +Z]`, com
    /// [`super::voxel::spawn::NO_NEIGHBOUR`] onde não há coluna.
    pub(crate) fn neighbours(&self, coords: UVec2) -> [u8; 4] {
        let none = super::voxel::spawn::NO_NEIGHBOUR;
        let at = |x: i64, z: i64| -> u8 {
            if x < 0 || z < 0 {
                return none;
            }
            self.get(UVec2::new(x as u32, z as u32)).unwrap_or(none)
        };
        let (x, z) = (i64::from(coords.x), i64::from(coords.y));
        [at(x - 1, z), at(x + 1, z), at(x, z - 1), at(x, z + 1)]
    }

    /// Quadtree restrito: nenhuma coluna mais de um nível acima do vizinho
    /// mais fino. Só afina, logo converge; o teto de passes é o número de
    /// níveis (uma cadeia mais longa que isso não existe).
    pub(crate) fn clamp_two_to_one(&mut self, max_lod: u8) {
        if self.rows == 0 {
            return;
        }
        let last = self.rows - 1;
        self.clamp_two_to_one_in(max_lod, 0, last, 0, last);
    }

    /// Variante restrita à janela ativa `[min_cx..=max_cx] × [min_cz..=max_cz]`,
    /// evitando varrer a grelha inteira do mundo a cada seleção.
    pub(crate) fn clamp_two_to_one_in(
        &mut self,
        max_lod: u8,
        min_cx: u32,
        max_cx: u32,
        min_cz: u32,
        max_cz: u32,
    ) {
        if self.rows == 0 || min_cx > max_cx || min_cz > max_cz {
            return;
        }
        let max_cx = max_cx.min(self.rows - 1);
        let max_cz = max_cz.min(self.rows - 1);
        for _ in 0..=max_lod {
            let mut changed = false;
            for z in min_cz..=max_cz {
                for x in min_cx..=max_cx {
                    let coords = UVec2::new(x, z);
                    let Some(lod) = self.get(coords) else {
                        continue;
                    };
                    let finest = self
                        .neighbours(coords)
                        .into_iter()
                        .filter(|n| *n != super::voxel::spawn::NO_NEIGHBOUR)
                        .min();
                    let Some(finest) = finest else { continue };
                    if lod > finest.saturating_add(1) {
                        self.set(coords, finest + 1);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }
}

/// LOD cru para uma distância — o esquema plano `2^lod` de
/// `bevy_mesh_terrain`, antes da histerese. O passe de seleção alimenta com
/// isto a decisão de troca; o respawn usa-o diretamente (um chunk novo não
/// tem histórico para a histerese decidir).
pub(crate) fn raw_lod(dist: f32, lod_distance: f32, max_lod: u8) -> u8 {
    if lod_distance <= 0.0 || !dist.is_finite() {
        return 0;
    }
    (((dist / lod_distance).log2() + 1.0)
        .floor()
        .clamp(0.0, f32::from(max_lod))) as u8
}

/// LOD selection with hysteresis: boundaries sit at `lod_distance * 2^(l-1)`;
/// coarsening requires crossing `boundary * margin`, refining
/// `boundary / margin`.
pub(crate) fn select_lod(
    dist: f32,
    lod_distance: f32,
    current: u8,
    max_lod: u8,
    margin: f32,
) -> u8 {
    let raw = raw_lod(dist, lod_distance, max_lod);
    if raw == current {
        return current;
    }
    let margin = if margin.is_finite() && margin >= 1.0 {
        margin
    } else {
        1.0
    };
    if raw > current {
        let boundary = lod_distance * 2f32.powi(i32::from(current));
        if dist > boundary * margin {
            raw
        } else {
            current
        }
    } else {
        // A fronteira de refine é o TOPO da banda do LOD alvo (ld·2^raw):
        // com a base (raw−1) o chunk só refinava a metade da distância e
        // toda a aproximação da câmara renderizava um nível mais grossário.
        let boundary = lod_distance * 2f32.powi(i32::from(raw));
        if dist < boundary / margin {
            raw
        } else {
            current
        }
    }
}

/// `sqrt(hysteresis)` — a factor 1.2 shifts each boundary by ~±9.5%, giving
/// symmetric dead-zones around it.
pub(crate) fn hysteresis_margin(spec: &TerrainSpec) -> f32 {
    let h = if spec.lod_hysteresis >= 1.0 {
        spec.lod_hysteresis
    } else {
        DEFAULT_LOD_HYSTERESIS
    };
    h.sqrt()
}

/// Coarsest LOD whose integer grid step still divides the chunk edge evenly.
pub(crate) fn max_lod_for(spec: &TerrainSpec, edge: f32) -> u8 {
    let base_segments = (edge / lod0_step(spec) as f32).round() as u32;
    let mut lod = 0u8;
    while lod + 1 < spec.levels && base_segments.is_multiple_of(1 << (lod + 1)) {
        lod += 1;
    }
    lod
}

/// Full chunk edge in meters (the bootstrap's `edge`, which falls back to
/// whole meters when `resolution` does not divide `chunk_size` exactly).
pub fn chunk_edge(spec: &TerrainSpec) -> f32 {
    let step = lod0_step(spec);
    (spec.chunk_size / step as f32).round().max(1.0) * step as f32
}

/// LOD-0 grid step — mirrors `runtime::lod0_step` (kept local to avoid
/// touching the features module; a `pub(crate)` dedupe is a follow-up).
pub(crate) fn lod0_step(spec: &TerrainSpec) -> usize {
    let ideal = spec.chunk_size / spec.resolution.max(1) as f32;
    let step = ideal.round().max(1.0) as usize;
    if (spec.chunk_size / step as f32).abs().fract() > 1e-3 {
        1
    } else {
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::BrushGrid;
    use crate::heightmap::HeightMapU16;
    use crate::voxel::spawn::NO_NEIGHBOUR;

    // ── LodField: o clamp 2:1 que o transvoxel exige ───────────────────────

    #[test]
    fn test_the_lod_field_reports_missing_neighbours_as_absent() {
        let mut f = LodField::new(3);
        f.set(UVec2::new(1, 1), 2);
        // Coluna sozinha no meio: os 4 vizinhos não existem.
        assert_eq!(f.neighbours(UVec2::new(1, 1)), [NO_NEIGHBOUR; 4]);
        // Canto (0,0): −X e −Z estão fora da grelha, sem underflow. Os
        // vizinhos são os 4 ORTOGONAIS — (1,1) é diagonal e não conta.
        f.set(UVec2::new(0, 0), 1);
        f.set(UVec2::new(1, 0), 3);
        f.set(UVec2::new(0, 1), 2);
        assert_eq!(
            f.neighbours(UVec2::new(0, 0)),
            [NO_NEIGHBOUR, 3, NO_NEIGHBOUR, 2]
        );
        // Fora da grelha não é lido nem escrito.
        f.set(UVec2::new(9, 9), 0);
        assert_eq!(f.get(UVec2::new(9, 9)), None);
    }

    #[test]
    fn test_the_clamp_never_leaves_a_two_level_step() {
        // Fila 0,4: sem clamp era um degrau de 4 níveis — o transvoxel só
        // sabe fazer a ponte de UM.
        let mut f = LodField::new(5);
        for x in 0..5u32 {
            f.set(UVec2::new(x, 0), if x == 0 { 0 } else { 4 });
        }
        f.clamp_two_to_one(4);
        let row: Vec<u8> = (0..5).map(|x| f.get(UVec2::new(x, 0)).unwrap()).collect();
        assert_eq!(row, vec![0, 1, 2, 3, 4], "a cascata tem de subir de 1 em 1");
        for x in 0..4u32 {
            let a = f.get(UVec2::new(x, 0)).unwrap() as i32;
            let b = f.get(UVec2::new(x + 1, 0)).unwrap() as i32;
            assert!(
                (a - b).abs() <= 1,
                "degrau de {} níveis em x={x}",
                (a - b).abs()
            );
        }
    }

    #[test]
    fn test_the_clamp_only_refines_and_leaves_a_legal_field_alone() {
        let mut f = LodField::new(4);
        for z in 0..4u32 {
            for x in 0..4u32 {
                f.set(UVec2::new(x, z), (x.min(z)) as u8);
            }
        }
        let before: Vec<Option<u8>> = (0..16).map(|i| f.get(UVec2::new(i % 4, i / 4))).collect();
        f.clamp_two_to_one(3);
        let after: Vec<Option<u8>> = (0..16).map(|i| f.get(UVec2::new(i % 4, i / 4))).collect();
        assert_eq!(before, after, "um campo já legal não pode mexer-se");
    }

    #[test]
    fn test_the_clamp_converges_on_the_worst_cascade() {
        // Uma única coluna fina no canto de uma grelha toda grossa: o pior
        // caso de propagação. Com o teto de passes = max_lod tem de estabilizar.
        let rows = 8u32;
        let mut f = LodField::new(rows);
        for z in 0..rows {
            for x in 0..rows {
                f.set(UVec2::new(x, z), 4);
            }
        }
        f.set(UVec2::new(0, 0), 0);
        f.clamp_two_to_one(4);
        for z in 0..rows {
            for x in 0..rows {
                let lod = f.get(UVec2::new(x, z)).unwrap() as i32;
                for n in f.neighbours(UVec2::new(x, z)) {
                    if n == NO_NEIGHBOUR {
                        continue;
                    }
                    assert!(
                        (lod - n as i32).abs() <= 1,
                        "({x},{z}) lod {lod} contra vizinho {n}"
                    );
                }
            }
        }
    }

    fn spec() -> TerrainSpec {
        TerrainSpec {
            world_size: 32.0,
            chunk_size: 16.0,
            levels: 3,
            ..TerrainSpec::default()
        }
    }

    /// App mínimo com o runtime real e 4 COLUNAS voxel bootstrap-style
    /// (grelha 2×2, edge 16) — base dos testes de cull/respawn. Cada coluna
    /// tem uma caixa `VoxelChunk` dummy (o adopt captura daí o material e os
    /// censos de caixas têm o que contar). A câmara é criada por cada teste.
    fn lod_app(render_distance: f32) -> bevy::app::App {
        let mut app = bevy::app::App::new();
        app.add_plugins(bevy::MinimalPlugins)
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(TerrainPlugin);
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();

        let mut spec = spec();
        spec.render_distance = Some(render_distance);
        let map = HeightMapU16 {
            width: 33,
            depth: 33,
            data: (0..33 * 33).map(|i| (i % 1000) as u16).collect(),
        };
        let grid = BrushGrid::from_height_map(&map, spec.world_size, spec.max_height, 1.0)
            .expect("grid from heightmap");
        app.insert_resource(TerrainRuntime {
            spec: spec.clone(),
            grid: Arc::new(grid),
            water: Vec::new(),
            roads: Vec::new(),
            paving: std::sync::Arc::new(Default::default()),
            pads: Vec::new(),
            voxel: Arc::new(crate::voxel::VoxelField::default()),
            deltas: std::sync::Arc::new(crate::delta::DeltaGrid::default()),
            paint: std::sync::Arc::new(crate::paint::PaintGrid::default()),
            splat_tuning: Default::default(),
        });

        let root = app
            .world_mut()
            .spawn((
                Name::new("terrain"),
                Transform::default(),
                Visibility::Inherited,
            ))
            .id();
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let edge = chunk_edge(&spec);
        let half = spec.world_size * 0.5;
        let mesh0 = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(bevy::shape::Cuboid::new(1.0, 1.0, 1.0)));
        for cz in 0..2u32 {
            for cx in 0..2u32 {
                let origin = Vec3::new(-half + cx as f32 * edge, 0.0, -half + cz as f32 * edge);
                let column = app
                    .world_mut()
                    .spawn((
                        Name::new(chunk_name(UVec2::new(cx, cz))),
                        Transform::default(),
                        Visibility::Inherited,
                        ChildOf(root),
                        TerrainChunk {
                            coords: UVec2::new(cx, cz),
                            lod: 0,
                            built_lod: 0,
                            built_neighbours: [0; 4],
                            built_edit_rev: 0,
                        },
                    ))
                    .id();
                app.world_mut().spawn((
                    Name::new(format!("voxel dummy {cx}-{cz}")),
                    Transform::from_translation(origin),
                    Visibility::Inherited,
                    Mesh3d(mesh0.clone()),
                    MeshMaterial3d(material.clone()),
                    ChildOf(column),
                    crate::voxel::VoxelChunk {
                        coords: bevy::math::IVec3::new(cx as i32, 0, cz as i32),
                        origin,
                        extent: edge,
                        voxel_size: 1.0,
                    },
                ));
            }
        }
        app
    }

    fn drain_streaming(app: &mut bevy::app::App, max_steps: usize) {
        for _ in 0..max_steps {
            app.update();
            let state = app.world().resource::<ChunkLodState>();
            if state.adopted && !state.busy && state.in_flight_columns() == 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Move a câmara (única) e corre updates até o streaming drenar (inclui
    /// tarefas assíncronas em voo no `AsyncComputeTaskPool`).
    fn move_camera(app: &mut bevy::app::App, x: f32, z: f32) {
        let mut cam = app
            .world_mut()
            .query::<(&Camera3d, &mut Transform)>()
            .single_mut(app.world_mut())
            .expect("one camera");
        cam.1.translation = Vec3::new(x, 20.0, z);
        app.update();
        drain_streaming(app, 200);
    }

    fn streamed_app() -> (App, Entity, Transform) {
        use crate::runtime::{PendingTerrain, bootstrap};

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::transform::TransformPlugin,
            TerrainPlugin,
        ))
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .insert_resource(ColumnMeshBudget::new(0))
        .insert_resource(TerrainStreamingSettings {
            async_meshing: false,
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

    #[test]
    fn bootstrap_and_respawn_share_the_box_budget() {
        use crate::voxel::VoxelChunk;
        let (mut app, camera, pose) = streamed_app();
        let boxes = |app: &mut App| {
            let world = app.world_mut();
            world.query::<&VoxelChunk>().iter(world).count()
        };
        assert_eq!(boxes(&mut app), 0, "o bootstrap só prepara o campo");
        assert!(app.world().resource::<ChunkLodState>().busy);
        let material = app
            .world_mut()
            .remove_resource::<TerrainChunkMaterials>()
            .unwrap();
        app.update();
        assert_eq!(boxes(&mut app), 0);
        assert!(
            !app.world().resource::<ChunkLodState>().busy,
            "material em falta"
        );
        assert_eq!(
            app.world().resource::<ChunkLodState>().selection_progress(),
            0.0
        );
        let stalled_plan = app.world().resource::<ChunkLodState>().selections;
        assert_eq!(app.world().resource::<ChunkLodState>().pending_columns(), 4);
        app.update();
        assert_eq!(
            app.world().resource::<ChunkLodState>().selections,
            stalled_plan
        );
        app.insert_resource(material);

        // Um teleporte para fora do mapa cancela também a primeira coluna parcial.
        app.update();
        assert_eq!(boxes(&mut app), 1);
        assert_eq!(
            app.world().resource::<ChunkLodState>().selections,
            stalled_plan
        );
        let nearest = app
            .world()
            .resource::<ChunkLodState>()
            .chunk_entity(UVec2::ONE)
            .unwrap();
        assert!(app.world().get::<ColumnBuild>(nearest).is_some());
        assert!(
            app.world()
                .get::<crate::host::VoxelCollider>(nearest)
                .is_none()
        );
        app.world_mut()
            .get_mut::<Transform>(camera)
            .unwrap()
            .translation
            .x = 600.0;
        app.update();
        app.update();
        assert_eq!(boxes(&mut app), 0);
        assert_eq!(app.world().resource::<ChunkLodState>().pending_columns(), 0);
        assert!(!app.world().resource::<ChunkLodState>().busy);
        let before_return = app.world().resource::<ChunkLodState>().selections;

        app.world_mut()
            .get_mut::<Transform>(camera)
            .unwrap()
            .translation = pose.translation;
        let mut count = 0;
        let mut saw_partial_progress = false;
        for _ in 0..120 {
            app.update();
            let next = boxes(&mut app);
            assert!(next <= count + 1, "orçamento zero permite uma caixa");
            count = next;
            let world = app.world_mut();
            for (column, building, collider) in world
                .query::<(
                    &TerrainChunk,
                    Has<ColumnBuild>,
                    Has<crate::host::VoxelCollider>,
                )>()
                .iter(world)
            {
                if column.coords == UVec2::ONE {
                    assert_ne!(
                        building, collider,
                        "colisor só na publicação da coluna completa"
                    );
                }
            }
            let state = world.resource::<ChunkLodState>();
            let progress = state.selection_progress();
            assert_eq!(progress, (4 - state.pending_columns()) as f32 / 4.0);
            saw_partial_progress |= progress > 0.0 && progress < 1.0;
            if count > 0 && !state.busy {
                break;
            }
        }
        assert!(saw_partial_progress);
        assert!(count >= 16, "cada uma das quatro colunas tem várias caixas");
        assert_eq!(
            app.world().resource::<ChunkLodState>().selections,
            before_return + 1,
            "a fila inteira drena com uma única seleção e ordenação"
        );
        assert_eq!(app.world().resource::<ChunkLodState>().pending_columns(), 0);
        assert_eq!(
            app.world().resource::<ChunkLodState>().selection_progress(),
            1.0
        );
        assert_eq!(app.world().resource::<ChunkLodState>().tracked_chunks(), 4);
        assert!(!app.world().resource::<ChunkLodState>().busy);
    }

    #[test]
    fn edit_during_streaming_publishes_coherent_revisions() {
        use crate::delta::{TerrainEdit, TerrainEditQueue};
        use crate::runtime::apply_terrain_edits;
        use bevy::ecs::system::RunSystemOnce;

        let (mut app, _, pose) = streamed_app();
        app.update();
        let state = app.world().resource::<ChunkLodState>();
        let id = state.chunk_entity(UVec2::ONE).unwrap();
        assert_eq!(app.world().get::<ColumnBuild>(id).unwrap().edit_rev, 0);

        app.init_resource::<TerrainEditQueue>();
        let at = Vec2::new(pose.translation.x, pose.translation.z);
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .pending
            .push_back(TerrainEdit::Raise {
                at,
                radius: 8.0,
                height: 3.0,
            });
        app.world_mut()
            .run_system_once(apply_terrain_edits)
            .unwrap();
        app.update();
        let snapshot = &app.world().get::<ColumnBuild>(id).unwrap().deltas;
        assert_eq!(snapshot.revision(), 0);
        assert!(snapshot.sample(at.x, at.y).is_none());
        assert!(
            app.world()
                .resource::<TerrainRuntime>()
                .deltas
                .sample(at.x, at.y)
                .is_some()
        );

        let selections = app.world().resource::<ChunkLodState>().selections;
        let mut published = Vec::new();
        for _ in 0..120 {
            app.update();
            if app.world().get::<ColumnBuild>(id).is_none()
                && app.world().get::<crate::host::VoxelCollider>(id).is_some()
            {
                let rev = app.world().get::<TerrainChunk>(id).unwrap().built_edit_rev;
                if published.last() != Some(&rev) {
                    published.push(rev);
                }
            }
            if !app.world().resource::<ChunkLodState>().busy {
                break;
            }
        }
        assert_eq!(published, [0, 1], "malha e colisor publicados por revisão");
        let state = app.world().resource::<ChunkLodState>();
        assert_eq!(state.pending_columns(), 0);
        assert_eq!(
            state.selections, selections,
            "a segunda revisão reutiliza a fila"
        );
    }

    /// Uma edição viva (cratera) re-mesha SÓ as colunas cujo rect cobre — e
    /// o passe corre mesmo com a câmara PARADA (a revisão do overlay é o
    /// "movimento" que falta). As colunas fora da bounding ficam com a
    /// revisão velha e não pagam nada.
    #[test]
    fn test_an_edit_rebuilds_only_the_covered_columns() {
        use crate::delta::{TerrainEdit, TerrainEditQueue};
        use crate::runtime::apply_terrain_edits;
        use bevy::ecs::system::RunSystemOnce as _;
        let mut app = lod_app(80.0);
        app.init_resource::<TerrainEditQueue>();
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(8.0, 20.0, 8.0),
            GlobalTransform::default(),
        ));
        // As colunas dummy do harness nascem com `built_neighbours [0;4]` e o
        // passe inicial re-mesha-as (bordas NO_NEIGHBOUR) — deixa ESSE
        // rebuild drenar antes de medir a edição. Aquece primeiro: no 1.º
        // frame o passe ainda corre ANTES do adopt e sai cedo (o "sem
        // builds" dessa altura é falso-positivo).
        for _ in 0..4 {
            app.update();
        }
        for _ in 0..120 {
            app.update();
            let adopted = app.world().resource::<ChunkLodState>().adopted;
            let quiet = !app.world().resource::<ChunkLodState>().busy
                && app.world_mut().query::<&ColumnBuild>().iter(app.world()).count() == 0
                && app.world_mut().query::<&ColumnTask>().iter(app.world()).count() == 0;
            if adopted && quiet {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        {
            let mut q = app.world_mut().query::<&TerrainChunk>();
            assert!(
                q.iter(app.world()).all(|c| c.built_edit_rev == 0),
                "bootstrap constrói na revisão 0"
            );
        }

        // Raise no canto do chunk (0,0) — centro (−8,−8) da grelha 32 m.
        // (O heightmap do harness é raso: um lower clampava a zero e não
        // mudava nada; o raise prova a mesma cadeia sem o clamp.)
        app.world_mut()
            .resource_mut::<TerrainEditQueue>()
            .pending
            .push_back(TerrainEdit::Raise {
                at: Vec2::new(-8.0, -8.0),
                radius: 4.0,
                height: 3.0,
            });
        app.world_mut()
            .run_system_once(apply_terrain_edits)
            .expect("apply_terrain_edits runs");
        {
            let rt = app.world().resource::<TerrainRuntime>();
            assert_eq!(rt.deltas.revision(), 1, "a edição commitou");
            assert!(
                rt.deltas.sample(-8.0, -8.0).expect("editado") > rt.grid.sample(-8.0, -8.0) + 1.0,
                "a colina subiu a altura"
            );
            assert!(
                rt.sample(-8.0, -8.0) > rt.grid.sample(-8.0, -8.0) + 1.0,
                "a query de gameplay vê a edição"
            );
        }

        // Câmara PARADA: só a revisão nova faz o passe correr; a coluna
        // coberta re-mesha em poucos frames (orçamento 4 caixas/frame).
        for _ in 0..60 {
            app.update();
            let done = {
                let mut q = app.world_mut().query::<&TerrainChunk>();
                q.iter(app.world())
                    .any(|c| c.coords == UVec2::new(0, 0) && c.built_edit_rev == 1)
            };
            if done {
                break;
            }
        }
        let mut q = app.world_mut().query::<&TerrainChunk>();
        let mut rebuilt = Vec::new();
        let mut untouched = Vec::new();
        for chunk in q.iter(app.world()) {
            if chunk.built_edit_rev == 1 {
                rebuilt.push(chunk.coords);
            } else {
                untouched.push(chunk.coords);
            }
        }
        assert!(
            rebuilt.contains(&UVec2::new(0, 0)),
            "a coluna coberta re-meshou: {rebuilt:?} (intocadas: {untouched:?})"
        );
        assert!(
            !untouched.is_empty() && untouched.iter().all(|c| *c != UVec2::new(0, 0)),
            "as colunas fora da bounding não re-mesham: {untouched:?}"
        );
    }

    #[test]
    fn test_chunk_name_roundtrip() {
        let coords = UVec2::new(3, 5);
        assert_eq!(parse_chunk_name(&chunk_name(coords)), Some(coords));
        assert_eq!(parse_chunk_name("chunk 0-0"), Some(UVec2::new(0, 0)));
        assert_eq!(parse_chunk_name("lake 1"), None);
        assert_eq!(parse_chunk_name("chunk x-0"), None);
    }

    #[test]
    fn test_select_lod_flat_scheme() {
        // lod_distance = 32 (chunk 16 × ratio 2): boundaries at 32 and 64.
        let (ld, margin) = (32.0, 1.0);
        assert_eq!(select_lod(10.0, ld, 0, 2, margin), 0);
        assert_eq!(select_lod(40.0, ld, 0, 2, margin), 1);
        assert_eq!(select_lod(100.0, ld, 0, 2, margin), 2);
        assert_eq!(select_lod(100.0, ld, 1, 2, margin), 2);
        // Beyond max_lod clamps.
        assert_eq!(select_lod(10_000.0, ld, 0, 2, margin), 2);
        // Degenerate distance metric.
        assert_eq!(select_lod(10.0, 0.0, 0, 2, margin), 0);
    }

    #[test]
    fn test_select_lod_hysteresis_dead_zone() {
        // Boundary at 32; margin ~1.095 for hysteresis 1.2 → dead zone
        // (32/1.095, 32×1.095) ≈ (29.2, 35.0): no switch inside it.
        let margin = 1.2f32.sqrt();
        assert_eq!(select_lod(33.0, 32.0, 0, 2, margin), 0, "stays coarse");
        assert_eq!(select_lod(31.0, 32.0, 1, 2, margin), 1, "stays fine");
        assert_eq!(select_lod(36.0, 32.0, 0, 2, margin), 1, "coarsens");
        assert_eq!(select_lod(28.0, 32.0, 1, 2, margin), 0, "refines");
    }

    #[test]
    fn test_select_lod_refines_at_top_of_target_band() {
        // Banda do LOD 1 com ld=128: [128, 256). Um chunk a LOD 2 (d ≥ 256)
        // aproxima-se para d = 200 — ainda DENTRO da banda 1, logo refinou
        // para 1. Com a fronteira na base da banda (128) só refinava a
        // d < 117 e a aproximação inteira ficava um nível mais grossária.
        let margin = 1.2f32.sqrt();
        assert_eq!(select_lod(200.0, 128.0, 2, 3, margin), 1);
        assert_eq!(select_lod(130.0, 128.0, 2, 3, margin), 1);
        // No topo da banda ainda não trocou (histerese).
        assert_eq!(select_lod(250.0, 128.0, 2, 3, margin), 2);
    }

    #[test]
    fn test_max_lod_respects_grid_divisibility() {
        // step 1 → 16 segments: divisible by 4 → max LOD 2 with 3 levels.
        let edge = chunk_edge(&spec());
        assert_eq!(max_lod_for(&spec(), edge), 2);
        // Odd segment counts stop earlier.
        let mut odd = spec();
        odd.chunk_size = 15.0;
        let edge = chunk_edge(&odd);
        assert_eq!(edge, 15.0);
        assert_eq!(
            max_lod_for(&odd, edge),
            0,
            "15 segments: not even divisible"
        );
    }

    #[test]
    fn test_chunk_edge_falls_back_to_whole_meters() {
        let mut coarse = spec();
        coarse.resolution = 32;
        coarse.chunk_size = 16.0;
        assert!((chunk_edge(&coarse) - 16.0).abs() < 1e-4);
        let mut inexact = spec();
        inexact.chunk_size = 10.0; // 10/64 rounds to step 1 → edge 10
        inexact.resolution = 64;
        assert!((chunk_edge(&inexact) - 10.0).abs() < 1e-4);
    }

    /// Integration: adopt → LOD switch → render-distance cull/respawn, all
    /// headless over a real `BrushGrid`.
    #[test]
    fn test_plugin_adopts_switches_lod_and_culls() {
        let mut app = bevy::app::App::new();
        app.add_plugins(bevy::MinimalPlugins)
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(TerrainPlugin);
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();

        let spec = spec();
        let map = HeightMapU16 {
            width: 33,
            depth: 33,
            data: (0..33 * 33).map(|i| (i % 1000) as u16).collect(),
        };
        let grid = BrushGrid::from_height_map(&map, spec.world_size, spec.max_height, 1.0)
            .expect("grid from heightmap");
        app.insert_resource(TerrainRuntime {
            spec: spec.clone(),
            grid: Arc::new(grid),
            water: Vec::new(),
            roads: Vec::new(),
            paving: std::sync::Arc::new(Default::default()),
            pads: Vec::new(),
            voxel: Arc::new(crate::voxel::VoxelField::default()),
            deltas: std::sync::Arc::new(crate::delta::DeltaGrid::default()),
            paint: std::sync::Arc::new(crate::paint::PaintGrid::default()),
            splat_tuning: Default::default(),
        });

        let root = app
            .world_mut()
            .spawn((
                Name::new("terrain"),
                Transform::default(),
                Visibility::Inherited,
            ))
            .id();
        let material = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let edge = chunk_edge(&spec);
        let half = spec.world_size * 0.5;
        let mesh0 = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Mesh::from(bevy::shape::Cuboid::new(1.0, 1.0, 1.0)));
        for cz in 0..2u32 {
            for cx in 0..2u32 {
                let origin = Vec3::new(-half + cx as f32 * edge, 0.0, -half + cz as f32 * edge);
                let column = app
                    .world_mut()
                    .spawn((
                        Name::new(chunk_name(UVec2::new(cx, cz))),
                        Transform::default(),
                        Visibility::Inherited,
                        ChildOf(root),
                        TerrainChunk {
                            coords: UVec2::new(cx, cz),
                            lod: 0,
                            built_lod: 0,
                            built_neighbours: [0; 4],
                            built_edit_rev: 0,
                        },
                    ))
                    .id();
                app.world_mut().spawn((
                    Name::new(format!("voxel dummy {cx}-{cz}")),
                    Transform::from_translation(origin),
                    Visibility::Inherited,
                    Mesh3d(mesh0.clone()),
                    MeshMaterial3d(material.clone()),
                    ChildOf(column),
                    crate::voxel::VoxelChunk {
                        coords: bevy::math::IVec3::new(cx as i32, 0, cz as i32),
                        origin,
                        extent: edge,
                        voxel_size: 1.0,
                    },
                ));
            }
        }
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(half, 20.0, half),
            GlobalTransform::default(),
        ));

        app.update();
        app.update();
        {
            let state = app.world().resource::<ChunkLodState>();
            assert_eq!(state.tracked_chunks(), 4, "all chunks adopted");
            assert!(state.material.is_some(), "material captured");
        }
        let lod = |app: &mut bevy::app::App| {
            let mut q = app.world_mut().query::<&TerrainChunk>();
            let mut lods: Vec<u8> = q.iter(app.world()).map(|c| c.built_lod).collect();
            lods.sort_unstable();
            lods
        };
        assert_eq!(lod(&mut app), vec![0, 0, 0, 0], "camera at center: LOD 0");

        // Pin the render distance while the LOD ladder is under test: the
        // default is now derived from the resident-chunk budget
        // (`TerrainSpec::effective_render_distance`), and at `chunk_size: 16`
        // it culls at ~408 m — which is closer than the "fly far away" camera
        // below. Culling gets its own assertions right after.
        {
            let mut runtime = app.world_mut().resource_mut::<TerrainRuntime>();
            runtime.spec.render_distance = Some(10_000.0);
        }

        // Fly far away → coarser LOD everywhere. O caminho voxel constrói as
        // caixas staged sob orçamento: drena até todas as colunas terem feito
        // o swap (o número de caixas por coluna depende da altura, por isso
        // uma contagem fixa de frames era frágil).
        let mut cam = app
            .world_mut()
            .query::<(&Camera3d, &mut Transform)>()
            .single_mut(app.world_mut())
            .expect("one camera");
        cam.1.translation = Vec3::new(half + 500.0, 20.0, half);
        for _ in 0..200 {
            app.update();
            let done = {
                let mut q = app.world_mut().query::<&TerrainChunk>();
                q.iter(app.world()).all(|c| c.built_lod == 2)
            };
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(lod(&mut app), vec![2, 2, 2, 2], "far camera: coarsest LOD");

        // Render distance: cull everything, then respawn on approach.
        let mut runtime = app.world_mut().resource_mut::<TerrainRuntime>();
        runtime.spec.render_distance = Some(100.0);
        // O passe de LOD só corre com a câmara em movimento (> reselect) ou
        // com trabalho pendente; mudar o `render-distance` ao vivo não é
        // "movimento", por isso dá-se um empurrão à câmara — sem ele o cull
        // ficava para a próxima vez que o jogador andasse. O raio novo
        // continua a excluir tudo (AABB ~500 m).
        {
            let mut cam = app
                .world_mut()
                .query::<(&Camera3d, &mut Transform)>()
                .single_mut(app.world_mut())
                .expect("one camera");
            cam.1.translation.x += 12.0;
        }
        for _ in 0..12 {
            app.update();
            if app.world().resource::<ChunkLodState>().tracked_chunks() == 0 {
                break;
            }
        }
        {
            let state = app.world().resource::<ChunkLodState>();
            assert_eq!(state.tracked_chunks(), 0, "all chunks culled");
        }
        // Caixas voxel (uma coluna pode ter mais do que uma).
        let boxes = |app: &mut bevy::app::App| {
            let mut q = app.world_mut().query::<&crate::voxel::VoxelChunk>();
            q.iter(app.world()).count()
        };
        assert_eq!(boxes(&mut app), 0);
        let mut cam = app
            .world_mut()
            .query::<(&Camera3d, &mut Transform)>()
            .single_mut(app.world_mut())
            .expect("one camera");
        cam.1.translation = Vec3::new(half, 20.0, half);
        // O índice também inclui colunas staged/em voo; esperar pela publicação.
        for _ in 0..200 {
            app.update();
            if app.world().resource::<ChunkLodState>().tracked_chunks() == 4
                && !app.world().resource::<ChunkLodState>().busy
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(
            app.world().resource::<ChunkLodState>().tracked_chunks(),
            4,
            "chunks respawned near the camera"
        );
        assert!(boxes(&mut app) >= 4, "as caixas voltaram com as colunas");
        // O respawn constrói já no LOD cru da distância ao centro, MAS o piso
        // da banda de colisão (chunk 16 × 3 = 48, limitado a lod_distance 32
        // — e este mundo de teste de 32 m cabe inteiro nela) força LOD 0 em
        // todas: o chão que se pode tocar é sempre a geometria fina.
        assert_eq!(lod(&mut app), vec![0, 0, 0, 0]);
    }

    /// Cull pela AABB do chunk: com a câmara a `render_distance < dist_centro
    /// < render_distance + meia-edge`, o corpo do chunk ainda entra no raio
    /// e NÃO é despawnado (o métrico antigo, ao centro, despawnava-o —
    /// popping à frente do horizonte). O simétrico — AABB fora do raio —
    /// continua a ser culled.
    #[test]
    fn test_cull_uses_chunk_aabb_distance() {
        let mut app = lod_app(20.0);
        // edge 16 → meia-edge 8. Câmara a 24 m do centro do chunk (1,1)
        // (centro em (8, 8)): AABB = 24 − 8 = 16 ≤ 20 → fica. Os outros três
        // chunks ficam com a AABB fora do raio (≥ 20.8 m).
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(32.0, 20.0, 8.0),
            GlobalTransform::default(),
        ));
        app.update();
        app.update();
        {
            let state = app.world().resource::<ChunkLodState>();
            assert_eq!(
                state.tracked_chunks(),
                1,
                "só o (1,1) fica: AABB 16 m dentro do raio 20 (o centro, 24 m, já saía)"
            );
            assert!(
                state.chunk_entity(UVec2::new(1, 1)).is_some(),
                "chunk parcialmente visível não é culled pelo centro"
            );
        }

        // Simétrico: câmara a 31 m do centro → AABB = 31 − 8 = 23 > 20 →
        // culled (movimento > gate de 6 m para o passe correr).
        move_camera(&mut app, 39.0, 8.0);
        let state = app.world().resource::<ChunkLodState>();
        assert_eq!(state.tracked_chunks(), 0, "AABB fora do raio: culled");
        let mut q = app.world_mut().query::<&crate::voxel::VoxelChunk>();
        assert_eq!(
            q.iter(app.world()).count(),
            0,
            "as caixas morrem com a coluna"
        );
    }

    /// Respawn no LOD que a distância pede: chunks que re-entram no raio a
    /// 70-88 m do centro (AABB 62-79 m, raio 80) constroem-se já no LOD cru
    /// da distância — floor(log2(dist/32) + 1) = 2, o max_lod do spec — e
    /// não sempre em LOD 0. O orçamento de 4 builds/frame cobre os quatro.
    #[test]
    fn test_respawn_builds_at_distance_implied_lod() {
        let mut app = lod_app(80.0);
        // Câmara longe: tudo culled (AABB ≈ 484-500 m > 80).
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(500.0, 20.0, 8.0),
            GlobalTransform::default(),
        ));
        app.update();
        app.update();
        assert_eq!(
            app.world().resource::<ChunkLodState>().tracked_chunks(),
            0,
            "câmara longe: tudo culled"
        );

        // Re-entrada: o (1,1) fica a 70 m do centro (LOD cru 2); os restantes
        // a 72-88 m, mesmo escalão. Antes do fix, todos reconstruíam em LOD 0
        // e a re-seleção para o LOD 2 só chegava num passe seguinte.
        move_camera(&mut app, 78.0, 8.0);
        let mut q = app.world_mut().query::<&TerrainChunk>();
        let mut lods: Vec<u8> = q.iter(app.world()).map(|c| c.built_lod).collect();
        lods.sort_unstable();
        assert_eq!(
            lods,
            vec![2, 2, 2, 2],
            "respawn constrói já no LOD 2 da distância, não em LOD 0"
        );
    }

    #[test]
    fn voxel_time_budget_leaves_room_for_a_frame() {
        const {
            assert!(
                VOXEL_BUILD_BUDGET_MS < 16.0,
                "o passe voxel não pode gastar o frame inteiro"
            )
        }
        const {
            assert!(
                VOXEL_BUILD_BUDGET_BOOST_MS > VOXEL_BUILD_BUDGET_MS,
                "o corte de cinemática (ecrã negro) pode gastar mais"
            )
        }
    }

    #[test]
    fn test_plugin_is_idle_without_runtime() {
        let mut app = bevy::app::App::new();
        app.add_plugins(bevy::MinimalPlugins)
            .add_plugins(bevy::transform::TransformPlugin)
            .add_plugins(TerrainPlugin);
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<StandardMaterial>>();
        app.world_mut()
            .spawn((Name::new("terrain"), Transform::default()));
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::default(),
            GlobalTransform::default(),
        ));
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(
            app.world().resource::<ChunkLodState>().tracked_chunks(),
            0,
            "no terrain runtime: nothing tracked, no panics"
        );
    }
}
