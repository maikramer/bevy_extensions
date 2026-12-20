//! Layout de uma ponte: a linha autorada → tabuleiro → peças.
//!
//! Puro (sem ECS) e determinístico, como o das cercas: recebe o [`BridgeSpec`]
//! já resolvido com a predefinição, a moldura da entidade e o chão, e devolve
//! um [`BridgeLayout`] — os vãos (com a curva do tabuleiro) e as peças (um
//! [`FenceLayout`]: vigas e tubos) que [`bevy_ext_fence::mesh`] transforma em
//! malhas. A variação sai de um RNG semeado pela chave da ponte.
//!
//! Regras:
//!
//! * **Pontas**: cada ponto autorado é uma ponta do tabuleiro, ao nível do
//!   chão nesse ponto (`bridge-follow="points"`: à cota autorada), mais
//!   `end_lift`. Entre pontas consecutivas há um vão.
//! * **Tabuleiro**: a curva vai de ponta a ponta e levanta (arco) ou pende
//!   (cordas) `rise` × vão ao meio. É a superfície onde se pisa.
//! * **Tábuas**: de através, com o vão, a guinada e o comprimento sorteados —
//!   sem tocos: a última fecha o vão.
//! * **Moirões**: a intervalos iguais ao longo da curva, por fora do
//!   tabuleiro (cordas) ou em cima do travessão de bordo (vigas).
//! * **Cordas**: catenárias entre moirões com voltas de amarração em cada um;
//!   nas pontas, um moirão de amarração recuado na margem e uma escora para o
//!   chão.

use std::fmt;

use bevy::prelude::*;
use bevy_ext_fence::Timber;
use bevy_ext_fence::layout::{Beam, FenceFrame, FenceLayout, Ground, Rng, Role, Slot, Tube};
use bevy_ext_fence::points::parse_points;
use bevy_ext_scene::BridgeSpec;

use crate::specs::{BridgeKind, BridgeStyle};

/// Desvio a partir do qual uma junta da linha é canto (graus).
const CORNER_DEG: f32 = 5.0;
/// Passo das amostras da curva (m).
const CURVE_STEP: f32 = 0.2;
/// Comprimento máximo de um cordão que segue uma curva (m).
const CHORD_STEP: f32 = 0.6;
/// Longe do chão: nenhum desgaste de base.
const NO_GROUND: f32 = -1.0e6;
/// Altura da cabeceira de um pilar (m).
const CAP_DEPTH: f32 = 0.2;

/// Um ponto do tabuleiro num vão.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeckPoint {
    /// Onde se pisa: o topo das tábuas.
    pub at: Vec3,
    /// Direcção do vão, com a inclinação (unitário).
    pub tangent: Vec3,
    /// À direita de quem vai da primeira ponta à segunda (unitário, horizontal).
    pub side: Vec3,
    /// Perpendicular ao tabuleiro, para cima (unitário).
    pub normal: Vec3,
}

/// Um vão entre duas pontas consecutivas.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// As duas pontas (topo do tabuleiro), em ordem.
    pub a: Vec3,
    pub b: Vec3,
    /// Comprimento horizontal (m).
    pub length: f32,
    /// Comprimento ao longo da curva (m).
    pub arc: f32,
    /// Direcção horizontal, unitária.
    pub direction: Vec3,
    path: Vec<Vec3>,
    cum: Vec<f32>,
}

impl Span {
    /// O vão de `a` a `b`, com a flecha `rise` (fracção do vão) ao meio.
    /// `None` se as duas pontas estiverem no mesmo sítio.
    pub fn new(a: Vec3, b: Vec3, rise: f32) -> Option<Self> {
        let flat = Vec3::new(b.x - a.x, 0.0, b.z - a.z);
        let length = flat.length();
        if !(0.3..=20_000.0).contains(&length) {
            return None;
        }
        let direction = flat / length;
        let steps = ((length / CURVE_STEP).ceil() as usize).clamp(8, 400);
        let path: Vec<Vec3> = (0..=steps)
            .map(|index| {
                let t = index as f32 / steps as f32;
                Vec3::new(
                    a.x + (b.x - a.x) * t,
                    a.y + (b.y - a.y) * t + rise * length * 4.0 * t * (1.0 - t),
                    a.z + (b.z - a.z) * t,
                )
            })
            .collect();
        let mut cum = Vec::with_capacity(steps + 1);
        cum.push(0.0);
        for index in 0..steps {
            cum.push(cum[index] + (path[index + 1] - path[index]).length());
        }
        let arc = cum[steps];
        (arc.is_finite() && arc > 0.0).then_some(Self {
            a,
            b,
            length,
            arc,
            direction,
            path,
            cum,
        })
    }

    /// À direita de quem atravessa o vão (unitário, horizontal).
    pub fn side(&self) -> Vec3 {
        self.direction.cross(Vec3::Y).normalize_or(Vec3::Z)
    }

    /// O ponto do tabuleiro a `s` metros ao longo da curva (0 = `a`).
    pub fn at(&self, s: f32) -> DeckPoint {
        let s = s.clamp(0.0, self.arc);
        let index = self
            .cum
            .partition_point(|&reach| reach < s)
            .saturating_sub(1)
            .min(self.path.len() - 2);
        let (c0, c1) = (self.cum[index], self.cum[index + 1]);
        let u = if c1 > c0 { ((s - c0) / (c1 - c0)).clamp(0.0, 1.0) } else { 0.0 };
        let tangent = (self.path[index + 1] - self.path[index]).normalize_or(self.direction);
        let side = self.side();
        DeckPoint {
            at: self.path[index].lerp(self.path[index + 1], u),
            tangent,
            side,
            normal: side.cross(tangent).normalize_or(Vec3::Y),
        }
    }

    /// Distâncias ao longo da curva a intervalos iguais (de 0 ao fim do vão):
    /// ninguém fica com mais de `max` metros, e o último vão divide-se por
    /// igual — sem tocos.
    pub fn stations(&self, max: f32) -> Vec<f32> {
        let pieces = ((self.arc / max.max(0.05)).round() as usize).max(1);
        (0..=pieces).map(|piece| self.arc * piece as f32 / pieces as f32).collect()
    }
}

/// Um moirão: onde está e onde se atam as cordas (ou passam as travessas).
#[derive(Clone, Debug, PartialEq)]
pub struct PostMark {
    /// Pé do moirão, ao nível do tabuleiro (ou do topo do travessão).
    pub base: Vec3,
    /// Para fora do tabuleiro (unitário, horizontal).
    pub out: Vec3,
    /// Meia maior dimensão da secção.
    pub half: f32,
    /// Um ponto em cada altura da predefinição (cordas: na face de fora; vigas:
    /// no eixo, por onde a travessa passa).
    pub attach: Vec<Vec3>,
}

/// Tudo o que a ponte tem, antes de virar malha.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BridgeLayout {
    /// Os vãos, pela ordem da linha.
    pub spans: Vec<Span>,
    /// Por vão: se a primeira estação se funde com a última do vão anterior
    /// (a linha segue direita) ou se ambas existem (é canto).
    pub merged: Vec<bool>,
    /// Os moirões, por vão, por estação e por lado (esquerda, direita).
    pub posts: Vec<Vec<PostMark>>,
    /// As peças: vigas e tubos do `bevy_ext_fence`.
    pub pieces: FenceLayout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// `bridge-points` não é uma lista de pontos.
    Points,
    /// Menos de duas pontas (ou todas no mesmo sítio).
    TooShort,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Points => write!(f, "bridge-points não é uma lista de pontos"),
            Self::TooShort => write!(f, "a ponte precisa de pelo menos duas pontas"),
        }
    }
}

impl std::error::Error for LayoutError {}

fn piece(from: Vec3, to: Vec3, across: Vec3, timber: Timber, role: Role) -> Beam {
    Beam {
        from,
        to,
        across,
        timber,
        end_scale: Vec2::ONE,
        tip_len: 0.0,
        apex: 0.0,
        segments: 1,
        hew: 0.0,
        end_ao: [1.0, 1.0],
        caps: [true; 2],
        role,
        slot: Slot::Primary,
        uv_offset: Vec2::ZERO,
        tint: Vec3::ONE,
        ground_y: NO_GROUND,
        seed: 0,
    }
}

/// Divide cada intervalo de `cuts` em cordões de até `step` metros.
fn subdivide(cuts: &[f32], step: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(cuts.len());
    for pair in cuts.windows(2) {
        let (s0, s1) = (pair[0], pair[1]);
        out.push(s0);
        let pieces = (((s1 - s0) / step.max(0.05)).ceil() as usize).max(1);
        for piece in 1..pieces {
            out.push(s0 + (s1 - s0) * piece as f32 / pieces as f32);
        }
    }
    if let Some(last) = cuts.last() {
        out.push(*last);
    }
    out
}

/// O layout de uma ponte, ou porquê não há ponte.
///
/// `key` é a semente da variação (o nome ou a origem da ponte, depois de
/// hash); `ground` dá a cota do chão em coordenadas do mundo.
pub fn layout(
    spec: &BridgeSpec,
    style: &BridgeStyle,
    frame: &FenceFrame,
    ground: Ground,
    key: u64,
) -> Result<BridgeLayout, LayoutError> {
    let points = parse_points(&spec.points).ok_or(LayoutError::Points)?;
    if points.len() < 2 {
        return Err(LayoutError::TooShort);
    }
    let follow = spec.follow.as_deref() != Some("points");
    let rotation = Quat::from_rotation_y(frame.yaw);
    let scale = frame.scale.abs().max(1e-4);
    let to_world = |point: Vec3| frame.origin + rotation * (point * scale);
    let deck_y = |point: Vec3, world: Vec3| {
        let base = if follow {
            ground(world.x, world.z).map_or(point.y, |height| (height - frame.origin.y) / scale)
        } else {
            point.y
        };
        base + style.end_lift
    };

    // — vãos ——————————————————————————————————————————————————————————
    let mut spans = Vec::new();
    for pair in points.windows(2) {
        let (pa, pb) = (pair[0], pair[1]);
        let (ya, yb) = (deck_y(pa, to_world(pa)), deck_y(pb, to_world(pb)));
        let a = Vec3::new(pa.x, ya, pa.z);
        let b = Vec3::new(pb.x, yb, pb.z);
        if let Some(span) = Span::new(a, b, style.rise) {
            spans.push(span);
        }
    }
    if spans.is_empty() {
        return Err(LayoutError::TooShort);
    }
    let merged: Vec<bool> = std::iter::once(false)
        .chain(spans.windows(2).map(|pair| {
            pair[0].direction.dot(pair[1].direction) >= CORNER_DEG.to_radians().cos()
        }))
        .collect();

    let mut out = BridgeLayout {
        spans,
        merged,
        ..Default::default()
    };
    let BridgeLayout {
        spans,
        merged,
        pieces,
        posts,
    } = &mut out;
    let mut builder = Builder {
        pieces,
        posts,
        spans,
        merged,
        rng: Rng::new(key ^ (u64::from(style.seed) << 1)),
        style,
        frame,
        ground,
    };
    builder.deck();
    Ok(out)
}

/// Acrescenta as peças com a variação comum (tom, desvio da textura).
struct Builder<'a> {
    pieces: &'a mut FenceLayout,
    posts: &'a mut Vec<Vec<PostMark>>,
    spans: &'a [Span],
    merged: &'a [bool],
    rng: Rng,
    style: &'a BridgeStyle,
    frame: &'a FenceFrame,
    ground: Ground<'a>,
}

impl Builder<'_> {
    fn tint(&mut self) -> Vec3 {
        let brightness = 1.0 + self.rng.sym(self.style.tint_spread);
        let warm = self.rng.sym(0.022);
        Vec3::new(brightness * (1.0 + warm), brightness, brightness * (1.0 - warm))
    }

    /// O tom e o desvio de uma corrente inteira.
    fn run(&mut self) -> (Vec3, Vec2) {
        (self.tint(), Vec2::new(self.rng.unit(), self.rng.unit()))
    }

    /// Uma peça com o tom e o desvio de textura por peça: duas tábuas com o
    /// mesmo veio denunciam-se.
    fn push(&mut self, mut beam: Beam) {
        if beam.from.distance_squared(beam.to) < 1e-6 {
            return;
        }
        let (tint, uv) = self.run();
        beam.tint = tint;
        beam.uv_offset = uv;
        beam.seed = self.rng.next_u64();
        self.pieces.beams.push(beam);
    }

    /// Como [`Self::push`], com o tom e o desvio dados: os cordões de uma
    /// longarina que segue o arco parecem uma só peça.
    fn push_run(&mut self, mut beam: Beam, tint: Vec3, uv: Vec2) {
        if beam.from.distance_squared(beam.to) < 1e-6 {
            return;
        }
        beam.tint = tint;
        beam.uv_offset = uv;
        beam.seed = self.rng.next_u64();
        self.pieces.beams.push(beam);
    }

    fn tube(&mut self, path: Vec<Vec3>, radius: Vec<f32>, sides: u32, slot: Slot) {
        if path.len() < 2 || path.len() != radius.len() {
            return;
        }
        let (tint, uv_offset) = self.run();
        self.pieces.tubes.push(Tube {
            path,
            radius,
            sides: sides.clamp(3, 16),
            slot,
            uv_offset,
            tint,
            ground_y: NO_GROUND,
        });
    }

    /// A corda (ou o que a predefinição trouxer como segundo conjunto).
    fn rope_slot(&self) -> Slot {
        if self.style.secondary_material.trim().is_empty() {
            Slot::Primary
        } else {
            Slot::Secondary
        }
    }

    /// A cota do chão num ponto local, quando o host dá terreno. Vale para
    /// qualquer `follow`: a cota autorada diz respeito às pontas do tabuleiro;
    /// as estacas e os moirões de amarração assentam no chão que lá estiver
    /// (o cais sobre a água, com o tabuleiro à cota autorada, precisa de as
    /// estacas a chegar ao leito).
    fn ground_y(&self, point: Vec3) -> Option<f32> {
        let rotation = Quat::from_rotation_y(self.frame.yaw);
        let scale = self.frame.scale.abs().max(1e-4);
        let world = self.frame.origin + rotation * (point * scale);
        (self.ground)(world.x, world.z).map(|height| (height - self.frame.origin.y) / scale)
    }

    /// Onde correm as longarinas, a partir do eixo do tabuleiro.
    fn stringer_offsets(&self) -> Vec<f32> {
        let style = self.style;
        if style.kind == BridgeKind::Rope {
            let inset = (style.width * 0.5 - style.stringer_inset.max(0.0)).max(0.05);
            return vec![-inset, inset];
        }
        let outer = (style.width * 0.5 - style.kerb.width - style.stringer.width * 0.5 - 0.04).max(0.1);
        if style.stringers >= 3 && style.width >= 3.0 {
            vec![-outer, 0.0, outer]
        } else {
            vec![-outer, outer]
        }
    }

    /// Tudo o que a ponte tem, vão a vão.
    fn deck(&mut self) {
        let count = self.spans.len();
        // Sem moirões não há cordas nem guarda-corpo: é um cais.
        let moored = self.style.post_spacing > 0.0;
        for index in 0..count {
            let stations = if moored { self.spans[index].stations(self.style.post_spacing) } else { Vec::new() };
            self.planks(index);
            if moored {
                self.posts(index, &stations);
            } else {
                // Sem moirões: a lista fica vazia, mas existe (os cordões e
                // as travessas procuram por vão).
                self.posts.push(Vec::new());
            }
            if self.style.kind == BridgeKind::Rope {
                if moored {
                    self.stringer_poles(index);
                    self.ropes(index);
                }
            } else {
                let piers = self.pier_stations(index);
                self.bearers(index, &piers);
                if moored {
                    self.rails(index);
                }
                self.piers(index, &piers);
            }
        }
        if self.style.kind == BridgeKind::Rope {
            self.anchors();
        }
    }

    /// Uma tábua que ocupa `[s0, s0 + width]` ao longo da curva.
    fn plank(&mut self, index: usize, s0: f32, width: f32) {
        let style = self.style;
        let rope = style.kind == BridgeKind::Rope;
        let span = &self.spans[index];
        let dp = span.at(s0 + width * 0.5);
        let yaw = self.rng.sym(style.plank_yaw_deg.to_radians());
        let turn = Quat::from_axis_angle(dp.normal, yaw);
        let side = turn * dp.side;
        let thickness = style.plank.depth.max(0.01) * self.rng.range(0.9, 1.1);
        // As cordas têm os moirões por fora do tabuleiro: a tábua para antes
        // da face de dentro (menos o que a guinada e o desvio laterais gastam).
        let limit = if rope { style.width - 0.044 } else { style.width.max(0.2) };
        let (lo, hi) = (style.plank_length.x.min(style.plank_length.y), style.plank_length.x.max(style.plank_length.y));
        let (length, shift) = if rope {
            // `width` < 0,244 (editável no painel) punha `limit` abaixo de 0,2
            // e o `clamp` entrava em pânico.
            (self.rng.range(lo, hi).clamp(0.2, limit.max(0.2)), self.rng.sym(0.02))
        } else {
            (limit + self.rng.sym(0.008), 0.0)
        };
        let center = dp.at - dp.normal * (thickness * 0.5) + side * shift;
        let mut beam = piece(
            center - side * (length * 0.5),
            center + side * (length * 0.5),
            turn * dp.tangent,
            Timber { width: width.max(0.02), depth: thickness, ..style.plank },
            Role::Deck,
        );
        beam.segments = 2;
        beam.hew = 0.018;
        beam.end_ao = [0.9, 0.9];
        self.push(beam);
    }

    /// As tábuas de através de um vão: vão, guinada e comprimento sorteados.
    ///
    /// O número fecha o vão à partida — `n` passos de (tábua + vão) dão a
    /// curva por inteiro — e o acaso de cada tábua corrige-se aos poucos nas
    /// seguintes: a última não herda um toco, nem uma tábua a mais, nem duas
    /// finas (encontrado ao vivo no teste: sobras entre 1,5 e 1,9 tábuas
    /// partiam-se em duas de 15 cm).
    fn planks(&mut self, index: usize) {
        let style = self.style;
        let arc = self.spans[index].arc;
        let base = style.plank.width.max(0.03);
        let gap = style.plank_gap.clamp(0.0, base);
        let count = ((arc + gap) / (base + gap)).round().max(1.0) as usize;
        let step = (arc + gap) / count as f32;
        let wanted = (step - gap).max(base * 0.3);
        let mut cursor = 0.0;
        for plank in 0..count {
            let last = plank + 1 == count;
            // O que já vai adiantado ou atrasado recupera-se em parte já na próxima.
            let ahead = cursor - step * plank as f32;
            let width = if last {
                arc - cursor
            } else {
                (wanted + self.rng.sym(wanted * 0.14) - ahead * 0.35).clamp(wanted * 0.6, wanted * 1.4)
            };
            self.plank(index, cursor, width);
            cursor += width + if last { 0.0 } else { gap * self.rng.range(0.7, 1.3) };
        }
    }

    /// Os moirões de um vão, por fora do tabuleiro (cordas) ou em cima do
    /// travessão de bordo (vigas). Nas juntas em que a linha segue direita a
    /// primeira estação é a última do vão anterior: não há dois moirões no
    /// mesmo sítio.
    fn posts(&mut self, index: usize, stations: &[f32]) {
        let style = self.style;
        let rope = style.kind == BridgeKind::Rope;
        let tilt = style.post_tilt_deg.to_radians().tan();
        let heights: Vec<f32> = if rope { style.rope_heights.clone() } else { style.rail_heights.clone() };
        let rope_r = style.rope.width.max(0.005) * 0.5;
        let bury = if rope { style.post_bury.max(0.0) } else { 0.04 };
        let mut marks = Vec::new();
        for (j, &s) in stations.iter().enumerate() {
            if j == 0 && index > 0 && self.merged[index] {
                continue;
            }
            let dp = self.spans[index].at(s);
            // Pontas de vão: mais fortes.
            let factor = if j == 0 || j == stations.len() - 1 { style.corner_scale.max(1.0) } else { 1.0 };
            let mut sides = Vec::with_capacity(2);
            for sign in [-1.0, 1.0] {
                let out = dp.side * sign;
                let timber = Timber {
                    width: style.post.width.max(0.02) * factor * self.rng.range(0.94, 1.06),
                    depth: style.post.depth.max(0.02) * factor * self.rng.range(0.94, 1.06),
                    ..style.post
                };
                let half = timber.width.max(timber.depth) * 0.5;
                let (offset, lift) = if rope {
                    (style.width * 0.5 + half + 0.02, 0.0)
                } else {
                    ((style.width * 0.5 - style.kerb.width * 0.5).max(0.0), style.kerb_height.max(0.0))
                };
                let base = dp.at + out * offset + dp.normal * lift;
                let height = style.rail_height.max(0.2) * (1.0 + self.rng.sym(0.02));
                let lean = (out * self.rng.sym(1.0) + dp.tangent * self.rng.sym(1.0)).normalize_or_zero()
                    * (height * tilt * self.rng.unit());
                let from = base - Vec3::Y * bury;
                let to = base + Vec3::Y * height + lean;
                let axis = (to - from).normalize_or(Vec3::Y);
                let at_height = |h: f32| from + axis * ((bury + h) / axis.y.max(0.2));
                let attach: Vec<Vec3> = heights
                    .iter()
                    .map(|&h| at_height(h * height) + out * if rope { half + rope_r } else { 0.0 })
                    .collect();
                let mut beam = piece(from, to, dp.side, timber, Role::Post);
                beam.end_scale = Vec2::splat(0.72);
                beam.tip_len = 0.055;
                beam.apex = 0.024;
                beam.segments = 3;
                beam.hew = 0.032;
                beam.end_ao = [0.85, 1.0];
                beam.caps = [false, false];
                self.push(beam);
                if rope {
                    // Voltas de corda em cada corda e onde o moirão passa por baixo do tabuleiro.
                    let collar = half * 1.08 + rope_r * 1.6;
                    let ties = heights.iter().map(|&h| h * height).chain(std::iter::once(-(style.plank.depth + 0.04)));
                    for h in ties {
                        let middle = at_height(h);
                        let path: Vec<Vec3> = [-0.045, -0.022, 0.0, 0.022, 0.045]
                            .iter()
                            .map(|&along| middle + axis * along)
                            .collect();
                        self.tube(path, vec![collar; 5], 8, self.rope_slot());
                    }
                }
                sides.push(PostMark { base, out, half, attach });
            }
            marks.extend(sides);
        }
        self.posts.push(marks);
    }

    /// Os moirões de um vão em ordem de marcha, juntando à cabeça o último do
    /// vão anterior quando a linha segue direita.
    fn post_line(&self, index: usize) -> Vec<PostMark> {
        let mut line = Vec::new();
        if index > 0 && self.merged[index] && let Some(last) = self.posts[index - 1].last() {
            line.push(last.clone());
        }
        line.extend(self.posts[index].iter().cloned());
        line
    }

    /// As varas por baixo das tábuas, de ponta a ponta do vão.
    fn stringer_poles(&mut self, index: usize) {
        let style = self.style;
        let radius = style.stringer.width.max(0.01) * 0.5;
        let lift = -(style.plank.depth + radius * 0.85);
        let pieces = ((self.spans[index].arc / 0.35).ceil() as usize).max(4);
        for offset in self.stringer_offsets() {
            let path: Vec<Vec3> = (0..=pieces)
                .map(|piece| {
                    let dp = self.spans[index].at(self.spans[index].arc * piece as f32 / pieces as f32);
                    dp.at + dp.side * offset + dp.normal * lift
                })
                .collect();
            self.tube(path, vec![radius; pieces + 1], style.stringer.sides, Slot::Primary);
        }
    }

    /// As cordas de bordado: catenárias entre moirões, um nó em cada ponta.
    fn ropes(&mut self, index: usize) {
        let style = self.style;
        let radius = style.rope.width.max(0.005) * 0.5;
        let sides = style.rope.sides;
        let sag = style.rope_sag.clamp(0.0, 0.4);
        let slot = self.rope_slot();
        let line = self.post_line(index);
        for side in 0..2 {
            let run: Vec<PostMark> = line.iter().skip(side).step_by(2).cloned().collect();
            for pair in run.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                let droop = sag * (b.base - a.base).length();
                for k in 0..a.attach.len().min(b.attach.len()) {
                    let (from, to) = (a.attach[k], b.attach[k]);
                    let sample = |t: f32| from.lerp(to, t) - Vec3::Y * (droop * (std::f32::consts::PI * t).sin());
                    let samples = 24;
                    let path: Vec<Vec3> = (0..=samples).map(|step| sample(step as f32 / samples as f32)).collect();
                    let before = self.pieces.tubes.len();
                    self.tube(path, vec![radius; samples + 1], sides, slot);
                    if self.pieces.tubes.len() > before {
                        self.pieces.record_rope(from, to, droop, radius, sides.clamp(3, 16), slot);
                    }
                    for mirrored in [false, true] {
                        let points: Vec<Vec3> = [0.0, 0.02, 0.05, 0.08, 0.1]
                            .iter()
                            .map(|&t| sample(if mirrored { 1.0 - t } else { t }))
                            .collect();
                        let bulge = [1.0, 1.9, 2.0, 1.9, 1.0].map(|factor| radius * factor);
                        self.tube(points, bulge.to_vec(), sides, slot);
                    }
                }
            }
        }
    }

    /// Nas pontas da ponte (cordas): o moirão de amarração recuado na margem,
    /// de onde as cordas vêm para o moirão da ponta, e a escora deste para o chão.
    fn anchors(&mut self) {
        let style = self.style;
        if style.anchor_setback <= 0.0 {
            return;
        }
        let radius = style.rope.width.max(0.005) * 0.5;
        let sides = style.rope.sides;
        let slot = self.rope_slot();
        let last = self.spans.len() - 1;
        for (index, start) in [(0usize, true), (last, false)] {
            let span = &self.spans[index];
            let dp = span.at(if start { 0.0 } else { span.arc });
            let into = span.direction * if start { -1.0 } else { 1.0 };
            let line = &self.posts[index];
            let heads: Vec<PostMark> = if start {
                line.iter().take(2).cloned().collect()
            } else {
                line.iter().rev().take(2).rev().cloned().collect()
            };
            for head in &heads {
                let out = head.out;
                let factor = style.corner_scale.max(1.0);
                let timber = Timber {
                    width: style.post.width.max(0.02) * factor,
                    depth: style.post.depth.max(0.02) * factor,
                    ..style.post
                };
                let half = timber.width.max(timber.depth) * 0.5;
                let foot = dp.at + into * style.anchor_setback + out * (style.width * 0.5 + half + 0.02);
                let bank = self.ground_y(foot).unwrap_or(dp.at.y - style.end_lift);
                let base = Vec3::new(foot.x, bank.clamp(dp.at.y - 1.2, dp.at.y + 0.6), foot.z);
                let extra = style.anchor_extra.max(0.0);
                let height = style.rail_height + extra;
                let mut beam = piece(base - Vec3::Y * 0.5, base + Vec3::Y * height, dp.side, timber, Role::Post);
                beam.end_scale = Vec2::splat(0.72);
                beam.tip_len = 0.055;
                beam.apex = 0.024;
                beam.segments = 3;
                beam.hew = 0.032;
                beam.end_ao = [0.85, 1.0];
                beam.caps = [false, false];
                self.push(beam);
                let collar = half * 1.08 + radius * 1.6;
                for point in &head.attach {
                    let h = (point.y - head.base.y + extra * 0.6).min(height - 0.06);
                    let middle = base + Vec3::Y * h;
                    let path: Vec<Vec3> = [-0.045, -0.022, 0.0, 0.022, 0.045]
                        .iter()
                        .map(|&along| middle + Vec3::Y * along)
                        .collect();
                    self.tube(path, vec![collar; 5], 8, slot);
                    // A corda desce do moirão de amarração para o moirão da ponta.
                    let from = middle + out * (half + radius);
                    let droop = style.rope_sag.clamp(0.0, 0.4) * 0.5 * (point - from).length();
                    let samples = 16;
                    let path: Vec<Vec3> = (0..=samples)
                        .map(|step| {
                            let t = step as f32 / samples as f32;
                            from.lerp(*point, t) - Vec3::Y * (droop * (std::f32::consts::PI * t).sin())
                        })
                        .collect();
                    self.tube(path, vec![radius; samples + 1], sides, slot);
                }
                // A escora: do topo do moirão da ponta para o chão, para dentro da margem.
                let head_top = head.attach.last().copied().unwrap_or(head.base + Vec3::Y * style.rail_height);
                let mut peg = head.base + into * (style.anchor_setback * 0.55) + out * 0.22;
                peg.y = self.ground_y(peg).unwrap_or(head.base.y - 0.3).max(head_top.y - 4.0) + 0.03;
                if peg.y < head_top.y - 0.2 {
                    let samples = 8;
                    let path: Vec<Vec3> = (0..=samples)
                        .map(|step| head_top.lerp(peg, step as f32 / samples as f32))
                        .collect();
                    self.tube(path, vec![radius * 0.7; samples + 1], sides, slot);
                }
            }
        }
    }

    /// Peças rectas que seguem o tabuleiro de corte a corte, deslocadas de
    /// `offset` para o lado e de `lift` na perpendicular (negativo: por baixo).
    /// Numa curva cada cordão corre por metade do desvio: entra metade nas
    /// tábuas e deixa meia folga por baixo.
    fn along(&mut self, index: usize, cuts: &[f32], offset: f32, lift: f32, timber: Timber, role: Role) {
        let tile = self.style.tile_m.max(0.05);
        let run = self.run();
        for pair in cuts.windows(2) {
            let (s0, s1) = (pair[0], pair[1]);
            let (p0, p1) = (self.spans[index].at(s0), self.spans[index].at(s1));
            let (mut q0, mut q1) = (p0.at + p0.side * offset + p0.normal * lift, p1.at + p1.side * offset + p1.normal * lift);
            let mid = self.spans[index].at((s0 + s1) * 0.5);
            let miss = mid.at + mid.side * offset + mid.normal * lift - (q0 + q1) * 0.5;
            let shift = miss * 0.5;
            q0 += shift;
            q1 += shift;
            let long = s1 - s0 > 1.0;
            let mut beam = piece(q0, q1, p0.side, timber, role);
            if long {
                beam.segments = 3;
                beam.hew = 0.024;
            }
            // O veio corre de corte em corte: uma longarina, não muitos tocos.
            self.push_run(beam, run.0, Vec2::new(run.1.x, run.1.y + s0 / tile));
        }
    }

    /// Onde ficam os pilares de um vão: à distância da predefinição e, nas
    /// juntas da linha, no fim do vão (o seguinte não repete).
    fn pier_stations(&self, index: usize) -> Vec<f32> {
        let step = self.style.pier_spacing;
        let arc = self.spans[index].arc;
        let mut out = Vec::new();
        if step > 0.0 {
            let mut s = step;
            while s < arc - step * 0.45 {
                out.push(s);
                s += step;
            }
        }
        if index + 1 < self.spans.len() {
            out.push(arc);
        }
        out
    }

    /// Vigas e travessões de bordo (só as pontes de vigas).
    fn bearers(&mut self, index: usize, piers: &[f32]) {
        let style = self.style;
        let arc = self.spans[index].arc;
        let mut cuts: Vec<f32> = std::iter::once(0.0).chain(piers.iter().copied()).chain(std::iter::once(arc)).collect();
        if style.rise.abs() > 1e-4 {
            cuts = subdivide(&cuts, CHORD_STEP);
        }
        for offset in self.stringer_offsets() {
            self.along(index, &cuts, offset, -(style.plank.depth + style.stringer.depth.max(0.01) * 0.5), style.stringer, Role::Stringer);
        }
        let kerb_offset = style.width * 0.5 - style.kerb.width * 0.5;
        for offset in [-kerb_offset, kerb_offset] {
            self.along(
                index,
                &cuts,
                offset,
                style.kerb_height - style.kerb.depth.max(0.01) * 0.5,
                style.kerb,
                Role::Kerb,
            );
        }
    }

    /// O guarda-corpo (só as pontes de vigas): travessas que passam pelos
    /// postes com as pontas a sair da face, e cavilhas nos encontros.
    fn rails(&mut self, index: usize) {
        let style = self.style;
        let line = self.post_line(index);
        let peg_timber = Timber::round(0.032, 6);
        for side in 0..2 {
            let run: Vec<PostMark> = line.iter().skip(side).step_by(2).cloned().collect();
            for pair in run.windows(2) {
                let (a, b) = (&pair[0], &pair[1]);
                let flat = Vec3::new(b.base.x - a.base.x, 0.0, b.base.z - a.base.z);
                let length = flat.length();
                if length < 0.05 {
                    continue;
                }
                let direction = flat / length;
                for k in 0..a.attach.len().min(b.attach.len()) {
                    let (mut from, mut to) = (a.attach[k], b.attach[k]);
                    from -= direction * (a.half + style.tenon.max(0.0));
                    to += direction * (b.half + style.tenon.max(0.0));
                    let mut beam = piece(from, to, Vec3::Y, style.rail, Role::Rail);
                    beam.segments = 3;
                    beam.hew = 0.024;
                    beam.end_ao = [0.74, 0.74];
                    self.push(beam);
                    for post in [a, b] {
                        let reach = post.half.max(style.rail.depth * 0.5) + 0.022;
                        let mut peg = piece(post.attach[k] - post.out * reach, post.attach[k] + post.out * reach, Vec3::Y, peg_timber, Role::Trim);
                        peg.end_ao = [0.80, 0.80];
                        self.push(peg);
                    }
                }
            }
        }
    }

    /// Os pilares (só as pontes de vigas): estacas por baixo de cada viga,
    /// cabeceira atravessada por baixo delas e, nos altos, uma escora diagonal.
    fn piers(&mut self, index: usize, stations: &[f32]) {
        let style = self.style;
        let under = style.plank.depth + style.stringer.depth.max(0.01);
        let offsets = self.stringer_offsets();
        for &s in stations {
            let dp = self.spans[index].at(s);
            let mut legs: Vec<(Vec3, f32, Option<f32>)> = Vec::new();
            for &offset in &offsets {
                let top = dp.at + dp.side * offset - dp.normal * under;
                let ground = self.ground_y(top);
                let bottom = ground.map_or(top.y - style.pile_min_len.max(0.5), |height| height - 0.5);
                if top.y - bottom < 0.25 {
                    continue; // enterrada: o chão já lá está
                }
                let mut beam = piece(Vec3::new(top.x, bottom, top.z), top, dp.side, style.pile, Role::Pile);
                // Na água: o conjunto secundário, quando a predefinição o traz.
                beam.slot = self.rope_slot();
                beam.caps = [false, true];
                beam.end_ao = [0.85, 1.0];
                // O desgaste conta a partir do chão (ou de nada, sem chão).
                beam.ground_y = ground.unwrap_or(NO_GROUND);
                self.push(beam);
                legs.push((top, bottom, ground));
            }
            let (Some(first), Some(last_leg)) = (legs.first(), legs.last()) else {
                continue;
            };
            let overhang = 0.22;
            let (lo, hi) = (offsets[0] - overhang, offsets[offsets.len() - 1] + overhang);
            let cap = Timber::hewn(0.2, CAP_DEPTH, 0.2);
            let mut beam = piece(
                dp.at + dp.side * lo - dp.normal * (under + CAP_DEPTH * 0.5),
                dp.at + dp.side * hi - dp.normal * (under + CAP_DEPTH * 0.5),
                dp.tangent,
                cap,
                Role::Rail,
            );
            beam.segments = 1;
            beam.end_ao = [0.82, 0.82];
            self.push(beam);
            // Escora diagonal entre as estacas de fora quando o pilar é alto.
            let height = ((first.0.y - first.1) + (last_leg.0.y - last_leg.1)) * 0.5;
            if legs.len() >= 2 && height > 1.6 {
                let brace = Timber::hewn(0.1, 0.12, 0.2);
                let low = first.0.y - height * 0.75;
                let high = last_leg.0.y - height * 0.2;
                let from = Vec3::new(first.0.x, low, first.0.z) + dp.side * (style.pile.width * 0.5);
                let to = Vec3::new(last_leg.0.x, high, last_leg.0.z) - dp.side * (style.pile.width * 0.5);
                let mut beam = piece(from, to, dp.tangent, brace, Role::Brace);
                beam.segments = 3;
                beam.hew = 0.02;
                beam.end_ao = [0.76, 0.76];
                self.push(beam);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specs::{beam_plank, find, jetty_plank, presets, resolve, rope_plank};

    fn flat(_: f32, _: f32) -> Option<f32> {
        Some(0.0)
    }

    fn none(_: f32, _: f32) -> Option<f32> {
        None
    }

    fn spec(points: &str) -> BridgeSpec {
        BridgeSpec {
            points: points.into(),
            ..Default::default()
        }
    }

    fn build(points: &str, style: &BridgeStyle, seed: u64) -> BridgeLayout {
        let spec = spec(points);
        layout(&spec, &resolve(&spec, style), &FenceFrame::default(), &flat, seed).expect("layout")
    }

    fn by_role(bridge: &BridgeLayout, role: Role) -> Vec<&Beam> {
        bridge.pieces.beams.iter().filter(|beam| beam.role == role).collect()
    }

    /// A distância ao longo da curva do ponto do tabuleiro com determinado x
    /// (os testes correm ao longo do eixo X, onde a curva é monotónica).
    fn station_of_x(span: &Span, x: f32) -> f32 {
        let (mut low, mut high) = (0.0, span.arc);
        for _ in 0..40 {
            let middle = (low + high) * 0.5;
            if span.at(middle).at.x < x {
                low = middle;
            } else {
                high = middle;
            }
        }
        (low + high) * 0.5
    }

    fn near(got: f32, wanted: f32, tolerance: f32) {
        assert!((got - wanted).abs() <= tolerance, "{got} contra {wanted} (±{tolerance})");
    }

    #[test]
    fn o_tabuleiro_pende_nas_cordas_e_levanta_nas_vigas() {
        let style = rope_plank();
        let bridge = build("0 0 14 0", &style, 1);
        let span = &bridge.spans[0];
        near(span.length, 14.0, 1e-5);
        assert!(span.arc > 14.0 && span.arc < 14.2, "pende: a curva é mais longa que o vão ({})", span.arc);
        near(span.at(0.0).at.y, 0.0, 1e-5);
        near(span.at(span.arc).at.y, 0.0, 1e-5);
        near(span.at(span.arc * 0.5).at.y, style.rise * 14.0, 1e-3);
        // A superfície onde se pisa: a normal olha para cima e é perpendicular à tangente.
        let mid = span.at(3.0);
        assert!((mid.normal.dot(mid.tangent)).abs() < 1e-4 && mid.normal.y > 0.98);
        assert!((mid.side.cross(mid.tangent) - mid.normal).length() < 1e-4);

        // Ponta a ponta mais alta: a curva acompanha.
        let slanted = BridgeSpec {
            points: "0 2 0; 14 5 0".into(),
            follow: Some("points".into()),
            ..Default::default()
        };
        let bridge = layout(&slanted, &resolve(&slanted, &style), &FenceFrame::default(), &none, 1).unwrap();
        near(bridge.spans[0].at(0.0).at.y, 2.0, 1e-5);
        near(bridge.spans[0].at(bridge.spans[0].arc).at.y, 5.0, 1e-5);
        // A flecha soma-se à corda em cada ponto: a meio do vão (x = 7) a
        // curva está `rise` × vão abaixo da recta das duas pontas — e, como a
        // corda sobe mais do que isso, a curva só sobe.
        let span = &bridge.spans[0];
        near(span.at(station_of_x(span, 7.0)).at.y, 3.5 + style.rise * 14.0, 0.005);
        let rises = (0..100).all(|step| {
            let (a, b) = (span.at(span.arc * step as f32 / 100.0).at.y, span.at(span.arc * (step + 1) as f32 / 100.0).at.y);
            b > a
        });
        assert!(rises, "sem mínimo interior: pende mas continua a subir");

        // A ponte da vila é em arco.
        let style = beam_plank();
        let bridge = build("0 0 18 0", &style, 1);
        near(bridge.spans[0].at(bridge.spans[0].arc * 0.5).at.y, style.rise * 18.0, 1e-3);
    }

    #[test]
    fn as_tabuas_cobrem_o_vao_sem_tocos_nem_tocam_nos_moiroes() {
        let style = rope_plank();
        for length in [3.1, 7.9, 14.0, 23.4] {
            let bridge = build(&format!("0 0 {length} 0"), &style, 3);
            let span = &bridge.spans[0];
            let planks = by_role(&bridge, Role::Deck);
            // A face de dentro dos moirões está a meia-largura + 2 cm: a tábua
            // para pelo menos 1 cm antes (contando o desvio lateral e a guinada).
            let face = style.width * 0.5 + 0.02;
            let mut reaches: Vec<(f32, f32)> = Vec::new();
            for plank in &planks {
                // De através, pousada na curva: o centro da tábua está meia espessura por baixo dela.
                let center = (plank.from + plank.to) * 0.5;
                let station = station_of_x(span, center.x);
                let dp = span.at(station);
                near((center - dp.at).dot(dp.normal), -plank.timber.depth * 0.5, 0.02);
                near((center - dp.at).dot(dp.tangent), 0.0, 0.02);
                for point in [plank.from, plank.to] {
                    assert!(point.z.abs() <= face - 0.01, "{length} m: tábua até {point}");
                }
                // De através: o comprimento é a distância entre as pontas.
                assert!((plank.to - plank.from).length() >= style.plank_length.x - 0.05);
                // O vai ao longo do eixo é a largura da peça, à volta do centro.
                reaches.push((station - plank.timber.width * 0.5, station + plank.timber.width * 0.5));
            }
            reaches.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Da primeira ponta à última: a guinada e o arredondamento da
            // estação podem adiantar ou atrasar a ponta uns centímetros.
            assert!(reaches[0].0 >= -0.05 && reaches.last().unwrap().1 >= span.arc - 0.05, "{length} m: primeiro {:?}, último {:?}", reaches[0], reaches.last());
            for pair in reaches.windows(2) {
                let gap = pair[1].0 - pair[0].1;
                assert!((-0.015..=style.plank_gap * 1.31).contains(&gap), "{length} m: vão {gap}");
                let (short, tall) = (pair[0].1 - pair[0].0, pair[1].1 - pair[1].0);
                assert!(short > style.plank.width * 0.8, "{length} m: um toco de {short} m antes de uma de {tall} m");
            }
            // Nenhuma tábua fina nem larga além do passo — a última também.
            let widths: Vec<f32> = planks.iter().map(|plank| plank.timber.width).collect();
            let (thin, wide) = widths.iter().copied().fold((f32::MAX, 0.0f32), |(a, b), width| (a.min(width), b.max(width)));
            assert!(thin >= style.plank.width * 0.55 && wide <= style.plank.width * 1.45, "{length} m: de {thin} a {wide} m de vai");
            // E a contagem é a do passo (tábua + vão) ao longo da curva.
            let expected = span.arc / (style.plank.width + style.plank_gap);
            assert!((planks.len() as f32 - expected).abs() <= 0.5, "{length} m: {} tábuas para {expected}", planks.len());
        }
    }

    #[test]
    fn os_moiroes_ficam_a_intervalos_iguais_por_fora_do_tabuleiro() {
        let style = rope_plank();
        let bridge = build("0 0 14 0", &style, 1);
        let span = &bridge.spans[0];
        // 14 m (14,08 ao longo da curva) a intervalos de 3 m: cinco intervalos iguais,
        // seis estações, dois lados.
        assert_eq!(bridge.posts[0].len(), 12);
        let lefts: Vec<&PostMark> = bridge.posts[0].iter().step_by(2).collect();
        for pair in lefts.windows(2) {
            near((pair[1].base - pair[0].base).length(), span.arc / 5.0, 0.05);
        }
        near(lefts[0].base.x, 0.0, 0.01);
        near(lefts.last().unwrap().base.x, 14.0, 0.01);
        for post in &bridge.posts[0] {
            // Por fora do tabuleiro: a face de dentro está além da meia-largura.
            assert!(post.base.z.abs() - post.half >= style.width * 0.5 + 0.015, "{:?}", post.base);
            assert_eq!(post.attach.len(), style.rope_heights.len());
            // As cordas atam na face de fora, às alturas da predefinição.
            for (k, point) in post.attach.iter().enumerate() {
                near(point.y - post.base.y, style.rope_heights[k] * style.rail_height, 0.05);
                assert!(point.z.abs() > post.base.z.abs(), "por fora do moirão");
            }
        }
        // Cada moirão assenta no tabuleiro nesse ponto e desce abaixo dele,
        // onde lhe passa a vara (os moirões de amarração vêm depois, na peça).
        let beams: Vec<&Beam> = by_role(&bridge, Role::Post).into_iter().take(bridge.posts[0].len()).collect();
        assert_eq!(beams.len(), bridge.posts[0].len());
        for (mark, beam) in bridge.posts[0].iter().zip(&beams) {
            let deck = span.at(mark.base.x * span.arc / span.length).at.y;
            near(mark.base.y, deck, 0.01);
            near(beam.from.y, mark.base.y - style.post_bury, 0.01);
            assert!((beam.to.y - beam.from.y - style.post_bury - style.rail_height).abs() < 0.05);
        }
    }

    #[test]
    fn as_cordas_tem_flecha_e_nos_em_cada_moirão() {
        let style = rope_plank();
        let bridge = build("0 0 9 0", &style, 1);
        // Nove metros dão quatro estações: três intervalos × dois lados × duas alturas.
        let ropes: Vec<&Tube> = bridge
            .pieces
            .tubes
            .iter()
            .filter(|tube| tube.path.len() == 25 && tube.slot == Slot::Secondary)
            .collect();
        assert_eq!(ropes.len(), 12);
        for tube in &ropes {
            let (start, end) = (tube.path[0], *tube.path.last().unwrap());
            let middle = tube.path[tube.path.len() / 2];
            let sag = (start.y + end.y) * 0.5 - middle.y;
            near(sag, style.rope_sag * (end - start).length(), 0.02);
            assert!(sag > 0.15, "a corda pende: {sag}");
            // Pende e volta: o ponto mais baixo está perto do meio (os moirões
            // estão a alturas diferentes quando o tabuleiro pende).
            let lowest = tube.path.iter().map(|point| point.y).fold(f32::MAX, f32::min);
            assert!(lowest <= middle.y && middle.y - lowest < 0.05, "{lowest} contra {}", middle.y);
        }
        // Um nó em cada ponta de cada corda.
        assert_eq!(bridge.pieces.tubes.iter().filter(|tube| tube.path.len() == 5 && tube.sides == 6).count(), 24);
        // Voltas de amarração: em cada corda de cada moirão e onde passa por baixo do tabuleiro.
        let ties = bridge.pieces.tubes.iter().filter(|tube| tube.path.len() == 5 && tube.sides == 8).count();
        // Oito moirões × (duas cordas + o pé) e quatro de amarração × duas cordas.
        assert_eq!(ties, 8 * (style.rope_heights.len() + 1) + 4 * style.rope_heights.len());
        // As duas varas por baixo das tábuas são de madeira e seguem a curva de ponta a ponta.
        let poles: Vec<&Tube> = bridge.pieces.tubes.iter().filter(|tube| tube.slot == Slot::Primary).collect();
        assert_eq!(poles.len(), 2);
        for pole in &poles {
            let span = &bridge.spans[0];
            // De ponta a ponta do vão, pendurada pela normal do tabuleiro: nem
            // adianta nem fica atrás das pontas (nas pontas inclinadas a normal
            // tem componente ao longo do vão, e é por isso que a vara não passa
            // exactamente por cima delas).
            for (point, end) in [(pole.path[0], span.at(0.0)), (*pole.path.last().unwrap(), span.at(span.arc))] {
                near((point - end.at).dot(end.tangent), 0.0, 0.02);
                near((point - end.at).dot(end.normal), -(style.plank.depth + pole.radius[0] * 0.85), 0.01);
            }
            near(pole.path[0].z.abs(), style.width * 0.5 - style.stringer_inset, 1e-4);
            // Por baixo das tábuas, colada a elas.
            let dp = bridge.spans[0].at(bridge.spans[0].arc * 0.5);
            near(dp.at.y - pole.path[13].y, style.plank.depth + pole.radius[13] * 0.85, 0.01);
        }
    }

    #[test]
    fn as_pontas_tem_amarração_recuada_e_escora() {
        let style = rope_plank();
        let bridge = build("0 0 9 0", &style, 1);
        // Quatro moirões de amarração: dois em cada margem, recuados e mais altos.
        let anchors: Vec<&Beam> = by_role(&bridge, Role::Post)
            .into_iter()
            .filter(|post| post.from.x < -0.5 || post.from.x > 9.5)
            .collect();
        assert_eq!(anchors.len(), 4);
        for anchor in &anchors {
            near((anchor.to.y - anchor.from.y) - 0.5, style.rail_height + style.anchor_extra, 0.02);
            let recuo = if anchor.from.x < 0.0 { -anchor.from.x } else { anchor.from.x - 9.0 };
            near(recuo, style.anchor_setback, 0.01);
        }
        // De cada um descem duas cordas para o moirão da ponta.
        let leads = bridge.pieces.tubes.iter().filter(|tube| tube.path.len() == 17).count();
        assert_eq!(leads, 8);
        // E há uma escora por lado em cada margem: uma corda que acaba ao nível do chão.
        let guys: Vec<&Tube> = bridge.pieces.tubes.iter().filter(|tube| tube.path.len() == 9).collect();
        assert_eq!(guys.len(), 4);
        for guy in &guys {
            near(guy.path.last().unwrap().y, 0.03, 0.01);
            assert!(guy.path[0].y > 0.8, "parte do topo do moirão");
        }
    }

    #[test]
    fn as_pontas_ficam_no_chao_ou_na_cota_autorada() {
        let style = beam_plank();
        let slope = |x: f32, _: f32| Some(2.0 + x * 0.5);
        let bridge = layout(&spec("0 0 12 0"), &style, &FenceFrame::default(), &slope, 1).unwrap();
        near(bridge.spans[0].a.y, 2.0, 1e-5);
        near(bridge.spans[0].b.y, 8.0, 1e-5);
        // `end_lift` sobe as duas pontas.
        let lifted = BridgeSpec {
            end_lift: Some(0.4),
            ..spec("0 0 12 0")
        };
        let bridge = layout(&lifted, &resolve(&lifted, &style), &FenceFrame::default(), &slope, 1).unwrap();
        near(bridge.spans[0].a.y, 2.4, 1e-5);
        near(bridge.spans[0].b.y, 8.4, 1e-5);
        // Sem terreno (interiores) ou com bridge-follow="points" fica a cota autorada.
        let indoor = BridgeSpec {
            points: "0 3 0; 0 3.5 12".into(),
            follow: Some("points".into()),
            ..Default::default()
        };
        let bridge = layout(&indoor, &resolve(&indoor, &style), &FenceFrame::default(), &none, 1).unwrap();
        near(bridge.spans[0].a.y, 3.0, 1e-5);
        near(bridge.spans[0].b.y, 3.5, 1e-5);
        // Com `follow` no terreno mas sem chão debaixo da ponta: a cota autorada salva.
        let adrift = layout(&spec("0 3 0; 0 3.5 12"), &resolve(&spec("0 3 0; 0 3.5 12"), &style), &FenceFrame::default(), &none, 1).unwrap();
        near(adrift.spans[0].a.y, 3.0, 1e-5);
    }

    #[test]
    fn as_vigas_o_travessao_e_o_guarda_corpo_seguem_o_arco() {
        let style = beam_plank();
        let bridge = build("0 0 18 0", &style, 5);
        let span = &bridge.spans[0];
        let stringers = by_role(&bridge, Role::Stringer);
        assert!(stringers.len() >= 3, "pelo menos uma longarina de cada vez: {}", stringers.len());
        for beam in &stringers {
            let mid = (beam.from + beam.to) * 0.5;
            let deck = span.at(mid.x);
            // A face de cima está encostada por baixo das tábuas, em toda a curva.
            let top = mid.y + beam.timber.depth * 0.5;
            assert!(top <= deck.at.y - style.plank.depth + 0.012, "viga às tábuas em x = {}: {top} vs {}", mid.x, deck.at.y);
            assert!(top >= deck.at.y - style.plank.depth - 0.035, "folga sob as tábuas em x = {}: {top} vs {}", mid.x, deck.at.y);
        }
        for beam in by_role(&bridge, Role::Kerb) {
            let mid = (beam.from + beam.to) * 0.5;
            let deck = span.at(mid.x);
            near(mid.y + beam.timber.depth * 0.5, deck.at.y + style.kerb_height, 0.035);
            near(beam.from.z.abs(), style.width * 0.5 - style.kerb.width * 0.5, 1e-3);
        }
        // Uma longarina de cada vez: os cordões de uma corrente têm o mesmo tom.
        let tints: std::collections::HashMap<[u32; 3], usize> = stringers
            .iter()
            .map(|beam| [beam.tint.x.to_bits(), beam.tint.y.to_bits(), beam.tint.z.to_bits()])
            .fold(std::collections::HashMap::new(), |mut map, key| {
                *map.entry(key).or_default() += 1;
                map
            });
        assert_eq!(tints.len(), 3, "três correntes: {tints:?}");
        assert!(tints.values().all(|count| *count >= 30), "cada corrente tem muitos cordões: {tints:?}");
        // O guarda-corpo: duas travessas por intervalo e por lado, com cavilhas.
        let stations = bridge.posts[0].len() / 2;
        assert_eq!(stations, 8, "18 m a intervalos de 2,6 m");
        let rails = by_role(&bridge, Role::Rail);
        assert_eq!(rails.len(), 2 * (stations - 1) * style.rail_heights.len() + 2, "travessas e duas cabeceiras de pilar");
        assert_eq!(by_role(&bridge, Role::Trim).len(), 2 * (stations - 1) * style.rail_heights.len() * 2, "uma cavilha por encontro");
        for rail in rails.iter().filter(|rail| rail.timber.width < 0.15) {
            assert!((rail.from - rail.to).length() > 2.0, "travessa de poste a poste");
        }
    }

    #[test]
    fn com_a_cota_autorada_as_estacas_e_as_amarrações_vao_ao_chao() {
        // O cais sobre a água: o tabuleiro fica onde o autor mandou e as
        // estacas descem até ao leito (antes ficavam ao sabor do mínimo da
        // predefinição, a meio da água). Encontrado a desenhar o arquipélago.
        let riverbed = |_: f32, _: f32| Some(10.0);
        let jetty = BridgeSpec {
            points: "0 19 0; 0 19 14".into(),
            follow: Some("points".into()),
            style: Some("jetty_plank".into()),
            ..Default::default()
        };
        let bridge = layout(&jetty, &resolve(&jetty, &jetty_plank()), &FenceFrame::default(), &riverbed, 1).unwrap();
        let piles = by_role(&bridge, Role::Pile);
        assert!(!piles.is_empty());
        for pile in &piles {
            // O leito está a 10 m (mar a 18): a estaca enterra-se meio metro.
            near(pile.from.y, 9.5, 1e-4);
            near(pile.to.y, 18.75, 0.02);
        }
        // E a ponte de cordas entre duas margens à cota autorada: os moirões
        // de amarração assentam na margem (limitados à volta da ponta).
        let rope = BridgeSpec {
            points: "0 3 0; 14 3 0".into(),
            follow: Some("points".into()),
            ..Default::default()
        };
        let banks = |x: f32, _: f32| Some(if x < 0.5 || x > 13.5 { 1.0 } else { 5.0 });
        let bridge = layout(&rope, &resolve(&rope, &rope_plank()), &FenceFrame::default(), &banks, 1).unwrap();
        let anchors = by_role(&bridge, Role::Post);
        // Os moirões recuam 1,5 m para a margem: há chão a 1,0 m; o limite
        // não os deixa ficar mais de 1,2 m abaixo da ponta.
        let style = rope_plank();
        for anchor in anchors.iter().filter(|post| post.from.x < -0.5 || post.from.x > 14.5) {
            // A base fica no limite (1,8) e o poste sobe a altura do bordeado mais o recréscimo.
            near(anchor.from.y, 1.8 - 0.5, 0.03);
            near(anchor.to.y, 1.8 + style.rail_height + style.anchor_extra, 0.03);
        }
    }

    #[test]
    fn os_pilares_descem_ate_ao_chao() {
        let style = beam_plank();
        let riverbed = |x: f32, _: f32| Some(if (6.0..=12.0).contains(&x) { -2.5 } else { 0.0 });
        let bridge = layout(&spec("0 0 18 0"), &style, &FenceFrame::default(), &riverbed, 1).unwrap();
        let span = &bridge.spans[0];
        let under = style.plank.depth + style.stringer.depth;
        let piles = by_role(&bridge, Role::Pile);
        // Pilares a cada 7 m (7 e 14): três estacas cada.
        assert_eq!(piles.len(), 6, "{}", piles.len());
        for pile in &piles {
            let x = pile.to.x;
            // Do chão (enterrada meio metro) até logo por baixo das vigas.
            near(pile.from.y, if (6.0..=12.0).contains(&x) { -3.0 } else { -0.5 }, 1e-3);
            let deck = span.at(x * span.arc / span.length);
            near(pile.to.y, deck.at.y - under, 0.012);
            // O desgaste conta a partir do chão.
            near(pile.ground_y, if (6.0..=12.0).contains(&x) { -2.5 } else { 0.0 }, 1e-4);
        }
        // Duas cabeceiras e, nos pilares do rio (altos), uma escora.
        let caps = by_role(&bridge, Role::Rail).iter().filter(|rail| (rail.timber.depth - CAP_DEPTH).abs() < 1e-4).count();
        assert_eq!(caps, 2);
        // Só o pilar do leito é alto (3,4 m): o da margem tem menos de um metro.
        let braces = by_role(&bridge, Role::Brace);
        assert_eq!(braces.len(), 1);
        assert!((braces[0].from.x - 7.0).abs() < 0.05, "no pilar de dentro do rio");
        // Sem chão debixo, a estaca desce o mínimo da predefinição.
        let bridge = layout(&spec("0 0 18 0"), &style, &FenceFrame::default(), &none, 1).unwrap();
        let piles = by_role(&bridge, Role::Pile);
        assert_eq!(piles.len(), 6);
        for pile in piles {
            assert!(pile.to.y - pile.from.y >= style.pile_min_len - 1e-3, "{}", pile.to.y - pile.from.y);
            assert_eq!(pile.ground_y, NO_GROUND, "sem chão não há linha de água");
        }
    }

    #[test]
    fn tres_pontas_sao_dois_vaos_com_pilar_na_junta() {
        let style = beam_plank();
        let bridge = build("0 0 12 0 12 12", &style, 1);
        assert_eq!(bridge.spans.len(), 2);
        assert_eq!(bridge.merged, vec![false, false], "é canto: 90°");
        // Cada vão tem os seus moirões; na junta há um de cada vão, por lado.
        let per_span = bridge.posts[0].len();
        assert_eq!(per_span, 12);
        assert_eq!(bridge.posts[1].len(), per_span);
        // Em linha recta a junta é um moirão só por lado. O tabuleiro sobe um
        // metro sobre as margens: sem isso pousa no chão na junta e não há pilar.
        let raised = BridgeSpec {
            end_lift: Some(1.0),
            ..spec("0 0 12 0 24 0")
        };
        let straight = layout(&raised, &resolve(&raised, &style), &FenceFrame::default(), &flat, 1).unwrap();
        assert_eq!(straight.merged, vec![false, true]);
        assert_eq!(straight.posts[1].len(), per_span - 2, "a primeira estação funde-se");
        let joint: Vec<&PostMark> = straight
            .posts
            .iter()
            .flatten()
            .filter(|post| (post.base.x - 12.0).abs() < 0.1)
            .collect();
        assert_eq!(joint.len(), 2, "um moirão por lado na junta");
        // E o guarda-corpo atravessa a junta sem vão.
        let straight_rails = by_role(&straight, Role::Rail);
        assert!(straight_rails.iter().any(|rail| rail.timber.width < 0.15 && rail.from.x < 12.0 && rail.to.x > 12.0), "travessa de um vão ao outro");
        // O pilar da junta existe uma vez: pilares a 7 m de cada vão e na junta.
        let straight_rails = by_role(&straight, Role::Rail);
        let caps = straight_rails.iter().filter(|rail| (rail.timber.depth - CAP_DEPTH).abs() < 1e-4).count();
        assert_eq!(caps, 3);
        let xs: Vec<f32> = by_role(&straight, Role::Pile).iter().map(|pile| pile.to.x).collect();
        // O topo das estacas fica pela normal do tabuleiro, que nas pontas inclinadas do arco tem componente ao longo do vão.
        let at_joint = xs.iter().filter(|x| (**x - 12.0).abs() < 0.12).count();
        assert!(at_joint == 3, "uma cabeceira de três estacas na junta: {xs:?}");
        assert_eq!(xs.len(), 9, "três pilares de três estacas: {xs:?}");
        // Ao nível do chão não há pilar nenhum na junta: o tabuleiro pousa no terreno.
        let grounded = build("0 0 12 0 24 0", &style, 1);
        let xs: Vec<f32> = by_role(&grounded, Role::Pile).iter().map(|pile| pile.to.x).collect();
        assert_eq!(xs.len(), 6, "{xs:?}");
        assert!(xs.iter().all(|x| (*x - 12.0).abs() > 1.0));
    }

    #[test]
    fn um_canto_tem_os_dois_moiroes() {
        let style = rope_plank();
        let bridge = build("0 0 6 0 6 6", &style, 1);
        assert_eq!(bridge.spans.len(), 2);
        assert!(!bridge.merged[1]);
        let at_corner: Vec<&PostMark> = bridge
            .posts
            .iter()
            .flatten()
            .filter(|post| (post.base - Vec3::new(6.0, 0.0, 0.0)).length() < 0.8)
            .collect();
        assert_eq!(at_corner.len(), 4, "os dois lados da ponta de cada vão: {at_corner:?}");
    }

    #[test]
    fn o_cais_e_o_tabuleiro_sobre_estacas_sem_guarda() {
        let style = jetty_plank();
        let bridge = build("0 0 14 0", &style, 1);
        assert!(!by_role(&bridge, Role::Deck).is_empty());
        // Nem moirões, nem travessas de guarda, nem cavilhas, nem cordas.
        for role in [Role::Post, Role::Brace, Role::Trim] {
            assert!(by_role(&bridge, role).is_empty(), "{role:?}");
        }
        assert!(bridge.pieces.tubes.is_empty());
        assert!(bridge.posts[0].is_empty());
        // As guardas não existem: só as cabeceiras dos pilares contam como
        // travessas. 14 m a cada 3,5 m: pilares a 3,5, 7 e 10,5 (o próximo
        // cairia a meio metro da margem).
        let piers = 3;
        assert_eq!(by_role(&bridge, Role::Rail).len(), piers, "uma cabeceira por pilar");
        // Estacas de dois em dois metros e meio, até ao chão.
        let piles = by_role(&bridge, Role::Pile);
        assert_eq!(piles.len(), piers * 2);
        assert!(piles.iter().all(|pile| pile.slot == Slot::Secondary && pile.from.y <= -0.5));
        // O lamego fica baixo: dá para se sair do cais para um batel.
        let kerbs = by_role(&bridge, Role::Kerb);
        assert!(kerbs.iter().all(|kerb| (kerb.to.y + kerb.timber.depth * 0.5).abs() <= style.kerb_height + 1e-3));
    }

    #[test]
    fn o_layout_e_deterministico() {
        let style = rope_plank();
        let build_with = |seed: u64| build("0 0 9 0.4", &style, seed);
        assert_eq!(build_with(42), build_with(42));
        assert_ne!(build_with(42), build_with(43));
        assert_ne!(build_with(42).pieces.beams[3].uv_offset, build_with(43).pieces.beams[3].uv_offset);
    }

    #[test]
    fn a_moldura_da_entidade_leva_a_linha_ao_mundo() {
        let style = beam_plank();
        let frame = FenceFrame {
            origin: Vec3::new(100.0, 40.0, -50.0),
            yaw: std::f32::consts::FRAC_PI_2,
            scale: 2.0,
        };
        // Chão que sobe com o x do mundo: meio metro por metro.
        let slope = |x: f32, _: f32| Some(40.0 + (x - 100.0) * 0.5);
        let line = spec("0 0 3 0");
        let turned = layout(&line, &resolve(&line, &style), &frame, &slope, 1).unwrap();
        // A rotação de 90° leva o x local para o −z do mundo: o x do mundo não muda.
        near(turned.spans[0].b.y, 0.0, 1e-4);
        let frame = FenceFrame {
            yaw: 0.0,
            ..frame
        };
        let along = layout(&line, &resolve(&line, &style), &frame, &slope, 1).unwrap();
        // 3 m locais são 6 m de mundo: sobem 3 m de mundo, 1,5 m aos olhos da ponte.
        near(along.spans[0].b.y, 1.5, 1e-4);
    }

    #[test]
    fn todas_as_pecas_sao_finitas_e_fazem_sentido() {
        for style in presets() {
            for points in ["0 0 4 0", "0 0 12 0", "0 0 58 0", "0 0 9 0 9 9", "0 2 0; 0 2 9; 0 2 18"] {
                let spec = BridgeSpec {
                    points: points.into(),
                    follow: Some("points".into()),
                    ..Default::default()
                };
                let bridge = layout(&spec, &resolve(&spec, &style), &FenceFrame::default(), &none, 7)
                    .unwrap_or_else(|error| panic!("{} {points}: {error}", style.key));
                assert!(!bridge.pieces.beams.is_empty(), "{} {points}", style.key);
                if style.kind == BridgeKind::Rope {
                    assert!(!bridge.pieces.tubes.is_empty(), "{} {points}: as cordas", style.key);
                }
                if style.post_spacing > 0.0 {
                    assert!(!bridge.posts[0].is_empty(), "{} {points}: os moirões", style.key);
                }
                for beam in &bridge.pieces.beams {
                    assert!(beam.from.is_finite() && beam.to.is_finite() && beam.across.is_finite(), "{} {points}", style.key);
                    assert!(beam.timber.width > 0.0 && beam.timber.depth > 0.0, "{} {points}: {:?}", style.key, beam.role);
                    assert!(beam.uv_offset.x >= 0.0 && beam.uv_offset.x < 1.0, "{} {points}", style.key);
                    assert!(beam.from.distance_squared(beam.to) >= 1e-6, "{} {points}: peça degenerada {:?}", style.key, beam.role);
                    assert!((beam.across.length() - 1.0).abs() < 1e-3, "{} {points}: {:?}", style.key, beam.role);
                }
                for tube in &bridge.pieces.tubes {
                    assert!(tube.path.iter().all(|point| point.is_finite()), "{} {points}", style.key);
                    assert!(tube.radius.iter().all(|radius| radius.is_finite() && *radius > 0.0), "{} {points}", style.key);
                    assert_eq!(tube.path.len(), tube.radius.len(), "{} {points}", style.key);
                }
            }
        }
        // Sem `bridges.bsn` no mundo, as chaves do crate resolvem.
        assert!(find(&[], "rope_plank").is_some());
    }

    #[test]
    fn uma_linha_impossivel_diz_porque() {
        let style = rope_plank();
        let try_layout = |points: &str| layout(&spec(points), &style, &FenceFrame::default(), &flat, 1).unwrap_err();
        assert_eq!(try_layout("0 0 3"), LayoutError::Points, "um número a mais");
        assert_eq!(try_layout("0 0"), LayoutError::TooShort, "uma ponta só");
        assert_eq!(try_layout("0 0 0 0"), LayoutError::TooShort, "as duas no mesmo sítio");
        assert_eq!(try_layout("0 0 3").to_string(), "bridge-points não é uma lista de pontos");
        // A forma plana aos pares é uma linha válida.
        assert!(layout(&spec("0 0 3 0"), &style, &FenceFrame::default(), &flat, 1).is_ok());
    }
}
