//! Escultura volumétrica ao vivo — o `voxel_ops` do `voxel-framework` sobre o
//! campo SDF.
//!
//! O overlay de alturas ([`crate::delta::DeltaGrid`]) só levanta e baixa a
//! superfície: não abre um túnel nem tapa uma gruta. Aqui cada pedido é um
//! **traço** ([`VoxelEdit`]: esfera ou cápsula, cavar ou encher) que entra na
//! camada viva do [`crate::voxel::VoxelField`]
//! ([`bevy_voxel_terrain::VoxelField::with_live`]). O mesher, o collider
//! trimesh, `sample`/`surface_below` e o raycast vêem-no no frame seguinte,
//! porque leem todos o mesmo `Arc<VoxelField>`.
//!
//! Contratos portados do `voxel-framework` (`openspec/specs/…`):
//!
//! * **mesh — pedidos repetidos**: o mesmo traço pedido duas vezes no mesmo
//!   frame entra uma vez; um traço que um traço vivo recente já cobre
//!   (cavar parado no mesmo sítio) não empilha mods ([`SculptMod::covers`]).
//! * **mesh — trabalho limitado por frame**: no máximo
//!   [`STROKES_PER_FRAME`] traços por frame; o resto fica na fila.
//! * **persistence — alterações por gravar**: [`VoxelEditLog::dirty`] diz se
//!   houve traço desde a última gravação; um mundo restaurado começa limpo e
//!   restaurar não o suja ([`VoxelEditLog::take_unsaved`]).
//! * **persistence — restaurar fora da thread principal**: o restauro só
//!   troca o `Arc` do campo; o meshing das colunas tocadas segue pelo
//!   pipeline assíncrono de sempre.
//! * **determinismo (#123)**: o campo é função pura do registo; a rugosidade
//!   vem de uma semente gravada no traço, nunca de RNG do SO.

use std::collections::VecDeque;
use std::sync::Arc;

use bevy::prelude::*;
use bevy_voxel_terrain::{ModOp, RayHit, SculptMod, VoxelMod};
use serde::{Deserialize, Serialize};

use crate::runtime::{TerrainReader, TerrainRuntime};

/// Traços aplicados por frame, no máximo.
pub const STROKES_PER_FRAME: usize = 32;
/// Pedidos pendentes, no máximo (o excedente é rejeitado com contabilidade).
pub const STROKE_QUEUE_CAP: usize = 512;
/// Quantos traços vivos recentes se testam para descartar um traço coberto.
const COVER_LOOKBACK: usize = 64;

/// Cavar ou encher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
#[type_path = "viber::terrain::sculpt"]
#[serde(rename_all = "snake_case")]
pub enum SculptOp {
    /// Tira rocha (túnel, buraco, mina).
    Dig,
    /// Põe rocha (tapar, aterro, parede).
    Fill,
}

impl SculptOp {
    fn mod_op(self) -> ModOp {
        match self {
            SculptOp::Dig => ModOp::Subtract,
            SculptOp::Fill => ModOp::Union,
        }
    }
}

/// Um traço de escultura: cápsula `a → b` de raio `radius` (esfera com
/// `a == b`). É o registo gravado no save — o campo reconstrói-se dele.
#[derive(Debug, Clone, Copy, PartialEq, Reflect, Serialize, Deserialize)]
#[type_path = "viber::terrain::sculpt"]
pub struct VoxelEdit {
    pub op: SculptOp,
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    /// Rugosidade, fração do raio (0 = liso; limitada a
    /// [`bevy_voxel_terrain::MAX_STROKE_ROUGHNESS`]).
    #[serde(default)]
    pub roughness: f32,
    /// Semente da rugosidade (determinística).
    #[serde(default)]
    pub seed: u32,
}

impl VoxelEdit {
    /// Esfera.
    pub fn sphere(op: SculptOp, center: Vec3, radius: f32) -> Self {
        Self::capsule(op, center, center, radius)
    }

    /// Cápsula (túnel).
    pub fn capsule(op: SculptOp, a: Vec3, b: Vec3, radius: f32) -> Self {
        Self {
            op,
            a,
            b,
            radius,
            roughness: 0.0,
            seed: 0,
        }
    }

    /// Com rugosidade; a semente deriva da geometria quando `seed == 0`, para
    /// o mesmo pedido dar sempre a mesma rocha.
    pub fn rough(mut self, roughness: f32) -> Self {
        self.roughness = roughness;
        if self.seed == 0 {
            self.seed = self.geometry_seed();
        }
        self
    }

    fn geometry_seed(&self) -> u32 {
        let mut h: u32 = 0x811c_9dc5;
        for v in [
            self.a.x, self.a.y, self.a.z, self.b.x, self.b.y, self.b.z, self.radius,
        ] {
            h = (h ^ v.to_bits()).wrapping_mul(0x0100_0193);
        }
        h.max(1)
    }

    /// O mod SDF deste traço; `None` quando o pedido é inválido (NaN, raio
    /// fora de `(0, MAX_STROKE_RADIUS]`, cápsula longa demais).
    pub fn to_mod(&self) -> Option<SculptMod> {
        SculptMod::new(
            self.a,
            self.b,
            self.radius,
            self.roughness,
            self.seed,
            self.op.mod_op(),
        )
    }

    pub fn is_well_formed(&self) -> bool {
        self.to_mod().is_some()
    }
}

/// Fila de traços (Lua/bridge/gameplay → campo). Separada do runtime pela
/// mesma razão da [`crate::delta::TerrainEditQueue`]: o aplicador tem o seu
/// `ResMut`.
#[derive(Resource, Default, Debug, Reflect)]
#[type_path = "viber::terrain::sculpt"]
#[reflect(Resource)]
pub struct VoxelEditQueue {
    pub pending: VecDeque<VoxelEdit>,
    /// Traços que entraram no campo desde o arranque.
    pub applied: u64,
    /// Traços descartados por já estarem cobertos (ou repetidos na fila).
    pub coalesced: u64,
    /// Pedidos inválidos, com a fila cheia ou recusados pelo teto do campo.
    pub rejected: u64,
}

impl VoxelEditQueue {
    /// Enfileira `edit`. `false` quando é inválido ou a fila está cheia. Um
    /// pedido igual a um pendente (sem op contrária depois) conta como coalescido (contrato *mesh —
    /// requests are queued once*) e devolve `true`.
    pub fn push(&mut self, edit: VoxelEdit) -> bool {
        if !edit.is_well_formed() || self.pending.len() >= STROKE_QUEUE_CAP {
            self.rejected += 1;
            return false;
        }
        // Só se junta a um igual sem traço de op contrária depois dele: cavar →
        // encher → cavar no mesmo sítio deixava o terceiro de fora e o buraco
        // ficava tapado (o `apply_voxel_edits` já tem a mesma cautela).
        let repeat = self
            .pending
            .iter()
            .rev()
            .take_while(|queued| queued.op == edit.op)
            .any(|queued| *queued == edit);
        if repeat {
            self.coalesced += 1;
            return true;
        }
        self.pending.push_back(edit);
        true
    }
}

/// Registo dos traços vivos no campo actual — é o que vai para o save.
#[derive(Resource, Default, Debug, Reflect)]
#[type_path = "viber::terrain::sculpt"]
#[reflect(Resource)]
pub struct VoxelEditLog {
    /// Traços no campo, pela ordem em que entraram (a ordem conta: um `Fill`
    /// depois de um `Dig` tapa-o).
    pub edits: Vec<VoxelEdit>,
    /// Há traços que ainda não foram gravados.
    pub dirty: bool,
}

impl VoxelEditLog {
    /// Os traços, se houver alterações por gravar; marca-os gravados.
    /// Um autosave sem traços novos não reescreve nada.
    pub fn take_unsaved(&mut self) -> Option<Vec<VoxelEdit>> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        Some(self.edits.clone())
    }
}

/// Traços de um save à espera do `TerrainRuntime` certo (o mesmo cuidado do
/// `PendingSavePatches`: num load que troca de cena, aplicar logo punha-os no
/// terreno da cena velha). `Some(vec![])` limpa a camada viva.
#[derive(Resource, Default, Debug)]
pub struct PendingSculptRestore(pub Option<Vec<VoxelEdit>>);

/// Um traço entrou no campo (ou um restauro trocou a camada viva): quem
/// guarda estado sobre o chão — relva, props pousados, navmesh, partículas de
/// detritos — reage à caixa.
#[derive(Debug, Clone, Copy, bevy::ecs::message::Message)]
pub struct TerrainSculpted {
    pub min: Vec3,
    pub max: Vec3,
    /// `None` num restauro.
    pub op: Option<SculptOp>,
    /// Centro do traço (o `a` da cápsula); num restauro, o centro da caixa.
    pub at: Vec3,
    pub radius: f32,
}

/// Regista a fila, o registo, a mensagem e os aplicadores.
pub struct TerrainSculptPlugin;

impl Plugin for TerrainSculptPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VoxelEditQueue>()
            .init_resource::<VoxelEditLog>()
            .init_resource::<PendingSculptRestore>()
            .add_message::<TerrainSculpted>()
            .register_type::<VoxelEdit>()
            .register_type::<VoxelEditQueue>()
            .register_type::<VoxelEditLog>()
            .add_systems(
                PreUpdate,
                crate::profiling::timed(
                    crate::profiling::Group::Terrain,
                    apply_voxel_edits,
                ),
            );
    }
}

/// Aplica o restauro pendente (se houver) e até [`STROKES_PER_FRAME`] traços
/// da fila, trocando o `Arc<VoxelField>` do runtime de uma vez — as tarefas de
/// meshing em voo ficam com o campo antigo, coerente, e a revisão nova manda
/// re-meshar só as colunas que a caixa do traço toca.
pub fn apply_voxel_edits(
    runtime: Option<ResMut<TerrainRuntime>>,
    mut queue: ResMut<VoxelEditQueue>,
    mut log: ResMut<VoxelEditLog>,
    mut pending: ResMut<PendingSculptRestore>,
    restore_allowed: Option<Res<SculptRestoreGate>>,
    mut out: MessageWriter<TerrainSculpted>,
) {
    let Some(mut runtime) = runtime else {
        // Sala sem terreno: os traços não têm onde cair.
        if !queue.pending.is_empty() {
            queue.rejected += queue.pending.len() as u64;
            queue.pending.clear();
        }
        return;
    };
    // O runtime foi reconstruído (troca de cena / recarga): o registo
    // pertencia ao campo antigo.
    if runtime.voxel.live_mods().len() != log.edits.len() {
        log.edits.clear();
        log.dirty = false;
    }
    if pending.0.is_some() && restore_allowed.is_none_or(|g| g.0) {
        let edits = pending.0.take().unwrap_or_default();
        let before = runtime.voxel.live_bounds();
        let reset = runtime.voxel.without_live();
        let mods: Vec<Box<dyn VoxelMod>> = edits
            .iter()
            .filter_map(|e| e.to_mod().map(|m| Box::new(m) as Box<dyn VoxelMod>))
            .collect();
        let (field, accepted) = reset.with_live(mods);
        // Só os aceites ficam no registo — o registo espelha o campo.
        let kept: Vec<VoxelEdit> = edits
            .into_iter()
            .filter(VoxelEdit::is_well_formed)
            .take(accepted)
            .collect();
        let after = field.live_bounds();
        runtime.voxel = Arc::new(field);
        log.edits = kept;
        log.dirty = false;
        let all = before.union(after);
        if all.min.x <= all.max.x {
            out.write(TerrainSculpted {
                min: all.min,
                max: all.max,
                op: None,
                at: (all.min + all.max) * 0.5,
                radius: 0.0,
            });
        }
        debug!("terrain sculpt: restored {} strokes", log.edits.len());
    }
    if queue.pending.is_empty() {
        return;
    }
    let mut batch: Vec<(VoxelEdit, SculptMod)> = Vec::new();
    while batch.len() < STROKES_PER_FRAME {
        let Some(edit) = queue.pending.pop_front() else {
            break;
        };
        let Some(m) = edit.to_mod() else {
            queue.rejected += 1;
            continue;
        };
        let covered = batch.iter().any(|(_, b)| b.covers(&m))
            || log
                .edits
                .iter()
                .rev()
                .take(COVER_LOOKBACK)
                .filter_map(VoxelEdit::to_mod)
                .any(|prev| prev.covers(&m));
        // Conservador: com um traço de op contrária recente por perto, o
        // coberto pode voltar a ser preciso (cavar → encher → cavar).
        if covered && !later_opposite_overlaps(&log.edits, &batch, &m) {
            queue.coalesced += 1;
            continue;
        }
        batch.push((edit, m));
    }
    if batch.is_empty() {
        return;
    }
    let mods: Vec<Box<dyn VoxelMod>> = batch
        .iter()
        .map(|(_, m)| Box::new(m.clone()) as Box<dyn VoxelMod>)
        .collect();
    let (field, accepted) = runtime.voxel.with_live(mods);
    if accepted < batch.len() {
        let refused = batch.len() - accepted;
        queue.rejected += refused as u64;
        warn!(
            "terrain sculpt: {refused} stroke(s) refused — the live layer is full here \
             (MAX_LIVE_MODS/MAX_CANDIDATES_PER_CELL)"
        );
    }
    if accepted == 0 {
        return;
    }
    runtime.voxel = Arc::new(field);
    for (edit, m) in batch.into_iter().take(accepted) {
        let b = m.bounds();
        out.write(TerrainSculpted {
            min: b.min,
            max: b.max,
            op: Some(edit.op),
            at: edit.a,
            radius: edit.radius,
        });
        log.edits.push(edit);
    }
    log.dirty = true;
    queue.applied += accepted as u64;
}

/// Há um traço recente de op contrária a tocar `m`? Então um traço coberto
/// pela mesma op pode não ser redundante (cavar → encher → cavar no mesmo
/// sítio volta a abrir o buraco) e não se descarta.
fn later_opposite_overlaps(log: &[VoxelEdit], batch: &[(VoxelEdit, SculptMod)], m: &SculptMod) -> bool {
    let mb = m.bounds();
    let tail = log
        .iter()
        .rev()
        .take(COVER_LOOKBACK)
        .chain(batch.iter().map(|(e, _)| e));
    tail.filter_map(VoxelEdit::to_mod)
        .any(|o| o.op != m.op && o.bounds().intersects(&mb))
}

/// Porta do restauro: o host põe `false` enquanto troca de cena (o
/// `SceneLoader` está ocupado). Sem o recurso, o restauro aplica-se logo.
#[derive(Resource, Debug, Clone, Copy)]
pub struct SculptRestoreGate(pub bool);

impl TerrainRuntime {
    /// Primeira superfície ao longo de um raio, contra o terreno inteiro
    /// (alturas + edições de altura + features 3D + escultura viva).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<RayHit> {
        self.voxel.raycast(&self.base(), origin, dir, max_dist)
    }
}

impl TerrainReader {
    /// [`TerrainRuntime::raycast`] para leitores fora do ECS (Luau).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<RayHit> {
        self.voxel.raycast(&self.base(), origin, dir, max_dist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_refuses_invalid_and_coalesces_repeats() {
        let mut q = VoxelEditQueue::default();
        assert!(!q.push(VoxelEdit::sphere(SculptOp::Dig, Vec3::NAN, 1.0)));
        assert!(!q.push(VoxelEdit::sphere(SculptOp::Dig, Vec3::ZERO, 0.0)));
        let e = VoxelEdit::sphere(SculptOp::Dig, Vec3::ZERO, 2.0);
        assert!(q.push(e));
        assert!(q.push(e));
        assert_eq!(q.pending.len(), 1);
        assert_eq!(q.coalesced, 1);
        assert_eq!(q.rejected, 2);
    }

    #[test]
    fn queue_keeps_a_repeat_after_an_opposite_stroke() {
        let mut q = VoxelEditQueue::default();
        let dig = VoxelEdit::sphere(SculptOp::Dig, Vec3::ZERO, 2.0);
        let fill = VoxelEdit::sphere(SculptOp::Fill, Vec3::ZERO, 2.0);
        assert!(q.push(dig));
        assert!(q.push(fill));
        assert!(q.push(dig));
        assert_eq!(q.pending.len(), 3, "cavar → encher → cavar acaba cavado");
        assert_eq!(q.coalesced, 0);
    }

    #[test]
    fn rough_seed_is_a_function_of_the_geometry() {
        let a = VoxelEdit::sphere(SculptOp::Dig, Vec3::new(1.0, 2.0, 3.0), 2.0).rough(0.3);
        let b = VoxelEdit::sphere(SculptOp::Dig, Vec3::new(1.0, 2.0, 3.0), 2.0).rough(0.3);
        let c = VoxelEdit::sphere(SculptOp::Dig, Vec3::new(1.0, 2.0, 3.5), 2.0).rough(0.3);
        assert_eq!(a.seed, b.seed);
        assert_ne!(a.seed, c.seed);
        assert_ne!(a.seed, 0);
    }

    #[test]
    fn edit_roundtrips_through_json_and_old_records_default() {
        let e = VoxelEdit::capsule(SculptOp::Fill, Vec3::ZERO, Vec3::X, 1.5).rough(0.2);
        let s = serde_json::to_string(&e).unwrap();
        assert_eq!(serde_json::from_str::<VoxelEdit>(&s).unwrap(), e);
        let bare = r#"{"op":"dig","a":[0,0,0],"b":[0,0,0],"radius":1.0}"#;
        let e: VoxelEdit = serde_json::from_str(bare).unwrap();
        assert_eq!(e.roughness, 0.0);
        assert_eq!(e.seed, 0);
    }

    #[test]
    fn take_unsaved_only_when_dirty() {
        let mut log = VoxelEditLog::default();
        assert!(log.take_unsaved().is_none());
        log.edits.push(VoxelEdit::sphere(SculptOp::Dig, Vec3::ZERO, 1.0));
        log.dirty = true;
        assert_eq!(log.take_unsaved().unwrap().len(), 1);
        assert!(log.take_unsaved().is_none(), "saved: clean again");
    }
}
