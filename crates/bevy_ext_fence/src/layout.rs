//! Layout de uma cerca: a linha autorada → postes → peças.
//!
//! Puro (sem ECS) e determinístico: recebe o [`FenceSpec`] já resolvido com a
//! predefinição, a moldura da entidade (onde está no mundo) e o chão, e devolve
//! um [`FenceLayout`] que [`crate::mesh`] transforma em malhas. A variação
//! (inclinação, tom, comprimento das tábuas) sai de um RNG semeado pela chave
//! da cerca: a mesma cerca nasce igual em todas as sessões.
//!
//! Regras:
//!
//! * **Postes** nos vértices e intervalados para que nenhum vão passe de
//!   `spacing`; o último vão divide-se por igual (sem tocos). Num perímetro
//!   fechado não há poste repetido na junção. Os de canto, de ponta e de
//!   portão são mais fortes. Todos descem `bury` abaixo do chão.
//! * **Chão**: a base de cada poste é a cota do terreno nesse ponto (quando o
//!   host dá chão e a cerca não diz `fence-follow="points"`).
//! * **Travessas** entre postes, com as pontas a sair da face (espigão e
//!   morta); seguem a rampa até ~15°, em degraus acima disso.
//! * **Tábuas** pregadas à frente das travessas, com o comprimento sorteado
//!   dentro de `board_length` — é daí que vêm os topos desiguais.

use std::fmt;

use bevy::prelude::*;
use bevy_ext_scene::FenceSpec;

use crate::points::parse_points;
use crate::specs::{BoardTop, Brace, FenceKind, FenceStyle, SlopeFollow, Timber};

/// Rampa a partir da qual as travessas passam a degraus (graus).
pub const STEP_SLOPE_DEG: f32 = 15.0;
/// Desvio a partir do qual um vértice é canto (graus).
const CORNER_DEG: f32 = 5.0;

/// Onde a entidade da cerca está no mundo: só a rotação em Y e a escala
/// uniforme entram na conta (uma cerca inclinada não segue o chão).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FenceFrame {
    pub origin: Vec3,
    pub yaw: f32,
    pub scale: f32,
}

impl Default for FenceFrame {
    fn default() -> Self {
        Self {
            origin: Vec3::ZERO,
            yaw: 0.0,
            scale: 1.0,
        }
    }
}

/// Cota do chão num ponto do mundo; `None` quando não há chão ali.
pub type Ground<'a> = &'a dyn Fn(f32, f32) -> Option<f32>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// `fence-points` não é uma lista de pontos.
    Points,
    /// Menos de dois pontos (menos de três, se fechada).
    TooShort,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Points => write!(f, "fence-points não é uma lista de pontos"),
            Self::TooShort => write!(f, "a cerca precisa de pelo menos dois pontos"),
        }
    }
}

impl std::error::Error for LayoutError {}

/// O papel de uma peça — para quem quiser variar o material por peça.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Post,
    Rail,
    Brace,
    Board,
    Stake,
    Slat,
    Hardware,
    /// Colarinhos, remates de topo e cavilhas de encaixe (Ofício Talhado).
    Trim,
    // As pontes (`bevy_ext_footbridge`) compõem-se com as mesmas peças.
    /// Tábua transversal de um tabuleiro.
    Deck,
    /// Longarina que corre sob o tabuleiro.
    Stringer,
    /// Travessão de bordo de um tabuleiro.
    Kerb,
    /// Estaca enterrada que sustenta o tabuleiro.
    Pile,
}

/// De onde vem o material de uma peça.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    /// O conjunto da predefinição.
    Primary,
    /// As varas e as cordas (`secondary_material`, quando há).
    Secondary,
    /// Ferro batido (material liso, sem textura).
    Iron,
}

/// Um poste: a base ao nível do chão e o que se vê acima dele.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Post {
    /// Pé do poste, ao nível do chão (espaço local da cerca).
    pub base: Vec3,
    /// O que aparece acima do chão (m).
    pub height: f32,
    /// Largura ao longo da cerca e espessura de através, já com o reforço.
    pub width: f32,
    pub depth: f32,
    pub strong: bool,
    /// Direcção da cerca no poste (a bissectriz, num canto).
    pub along: Vec3,
}

impl Post {
    /// Meio da maior dimensão da secção: até onde a travessa entra no poste.
    pub fn half(&self) -> f32 {
        0.5 * self.width.max(self.depth)
    }
}

/// Um vão entre dois postes consecutivos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub a: usize,
    pub b: usize,
}

/// Uma peça recta: poste, travessa, tábua, ripa, ferragem.
#[derive(Clone, Debug, PartialEq)]
pub struct Beam {
    pub from: Vec3,
    pub to: Vec3,
    /// Eixo da largura do perfil, perpendicular ao eixo da peça.
    pub across: Vec3,
    pub timber: Timber,
    /// Escala do anel de chegada (largura, profundidade): `(0, 1)` é uma ponta.
    pub end_scale: Vec2,
    /// Comprimento da zona chanfrada/pontiaguda no topo antes de `to` (0 = afunila a peça toda).
    pub tip_len: f32,
    /// Comprimento do topo em pirâmide para além de `to`.
    pub apex: f32,
    /// Subdivisões ao longo do fuste (2–4 para desbaste a enxó; 1 para peça lisa).
    pub segments: u8,
    /// Irregularidade de enxó nos anéis intermédios (fracção da secção e arqueamento).
    pub hew: f32,
    /// Oclusão de contacto nas duas pontas (`[from, to]`, 1 = sem sombra).
    pub end_ao: [f32; 2],
    /// Se cada ponta leva tampa (as pontas encaixadas não precisam).
    pub caps: [bool; 2],
    pub role: Role,
    pub slot: Slot,
    /// Desvio da textura por peça: duas peças com o mesmo veio denunciam-se.
    pub uv_offset: Vec2,
    /// Tinta da peça (multiplicador linear).
    pub tint: Vec3,
    /// Cota local do chão por baixo: é dele que conta o desgaste da base.
    pub ground_y: f32,
    /// Semente da peça para o desbaste determinístico dos anéis intermédios.
    pub seed: u64,
}

/// Uma peça curva: corda em catenária, vara tecida.
#[derive(Clone, Debug, PartialEq)]
pub struct Tube {
    pub path: Vec<Vec3>,
    /// Raio em cada ponto.
    pub radius: Vec<f32>,
    pub sides: u32,
    pub slot: Slot,
    pub uv_offset: Vec2,
    pub tint: Vec3,
    pub ground_y: f32,
}

/// Um prego: disco pequeno virado para a cara de fora.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stud {
    pub at: Vec3,
    pub normal: Vec3,
    pub radius: f32,
}

/// Tudo o que a cerca tem, antes de virar malha.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FenceLayout {
    pub posts: Vec<Post>,
    pub spans: Vec<Span>,
    pub beams: Vec<Beam>,
    pub tubes: Vec<Tube>,
    pub studs: Vec<Stud>,
    /// As cordas penduradas entre duas pontas (cada uma é também um tubo
    /// estático em `tubes`): um solver de corda pode trocar uma pela outra.
    pub ropes: Vec<RopeLine>,
}

/// Uma corda pendurada entre duas pontas presas, em espaço local da peça.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RopeLine {
    pub from: Vec3,
    pub to: Vec3,
    /// Flecha a meio (m).
    pub sag: f32,
    pub radius: f32,
    pub sides: u32,
    pub slot: Slot,
    /// Índice do tubo estático que a desenha em `FenceLayout::tubes`.
    pub tube: usize,
}

impl RopeLine {
    /// Comprimento da curva `from → to` com a flecha em seno (a dos tubos).
    pub fn length(&self) -> f32 {
        let samples = 32;
        let at = |t: f32| self.from.lerp(self.to, t) - Vec3::Y * (self.sag * (std::f32::consts::PI * t).sin());
        (0..samples)
            .map(|i| at(i as f32 / samples as f32).distance(at((i + 1) as f32 / samples as f32)))
            .sum()
    }
}

impl FenceLayout {
    /// Regista o último tubo empurrado como corda (`from → to` com `sag`).
    pub fn record_rope(&mut self, from: Vec3, to: Vec3, sag: f32, radius: f32, sides: u32, slot: Slot) {
        if let Some(tube) = self.tubes.len().checked_sub(1) {
            self.ropes.push(RopeLine { from, to, sag, radius, sides, slot, tube });
        }
    }

    /// A mesma peça sem os tubos das cordas (que passam a ser simuladas).
    pub fn without_rope_tubes(&self) -> FenceLayout {
        let mut out = self.clone();
        let mut drop: Vec<usize> = self.ropes.iter().map(|rope| rope.tube).collect();
        drop.sort_unstable();
        drop.dedup();
        for index in drop.into_iter().rev() {
            if index < out.tubes.len() {
                out.tubes.remove(index);
            }
        }
        out.ropes.clear();
        out
    }

    /// Altura máxima acima do chão (o colisor e o enquadramento usam-na).
    pub fn max_height(&self) -> f32 {
        self.posts
            .iter()
            .map(|post| post.base.y + post.height)
            .chain(self.beams.iter().flat_map(|beam| [beam.from.y, beam.to.y + beam.apex]))
            .fold(f32::NEG_INFINITY, f32::max)
    }
}

/// splitmix64: determinístico e sem dependências.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniforme em `[0, 1)`.
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 * (1.0 / 16_777_216.0)
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    /// Uniforme em `[-amount, amount]`.
    pub fn sym(&mut self, amount: f32) -> f32 {
        (self.unit() * 2.0 - 1.0) * amount
    }
}

fn horizontal(direction: Vec3) -> Vec3 {
    let flat = Vec3::new(direction.x, 0.0, direction.z);
    flat.normalize_or_zero()
}

/// Cara de fora da cerca num vão: à direita de quem a percorre de `a` para `b`.
fn normal_of(direction: Vec3) -> Vec3 {
    direction.cross(Vec3::Y).normalize_or_zero()
}

fn base_height(point: Vec3, world: Vec3, frame: &FenceFrame, follow: bool, ground: Ground) -> f32 {
    if !follow {
        return point.y;
    }
    let scale = frame.scale.abs().max(1e-4);
    ground(world.x, world.z).map_or(point.y, |height| (height - frame.origin.y) / scale)
}

/// O layout de uma cerca, ou porquê não há cerca.
///
/// `key` é a semente da variação (o nome ou a origem da cerca, depois de
/// hash); `ground` dá a cota do chão em coordenadas do mundo.
#[allow(clippy::too_many_lines)]
pub fn layout(
    spec: &FenceSpec,
    style: &FenceStyle,
    frame: &FenceFrame,
    ground: Ground,
    key: u64,
) -> Result<FenceLayout, LayoutError> {
    let points = parse_points(&spec.points).ok_or(LayoutError::Points)?;
    let closed = spec.closed.unwrap_or(false);
    if points.len() < 2 || (closed && points.len() < 3) {
        return Err(LayoutError::TooShort);
    }
    let follow = spec.follow.as_deref() != Some("points");
    let rotation = Quat::from_rotation_y(frame.yaw);
    let scale = frame.scale.abs().max(1e-4);
    let to_world = |point: Vec3| frame.origin + rotation * (point * scale);
    let count = points.len();
    let gate = style.kind == FenceKind::Gate;

    // — postes ————————————————————————————————————————————————————————
    let mut rng = Rng::new(key ^ (u64::from(style.seed) << 1));
    let make_post = |position: Vec3, along: Vec3, strong: bool, rng: &mut Rng| -> Post {
        let factor = if strong { style.corner_scale.max(1.0) } else { 1.0 };
        Post {
            base: position,
            height: (style.height + rng.sym(0.015)).max(0.2),
            // A secção oscila um pouco: dois postes iguais a fio denunciam a
            // moldura. O yaw roda a peça (aplica-o a malha, pelo `along`).
            width: style.post.width * factor * rng.range(0.96, 1.04),
            depth: style.post.depth * factor * rng.range(0.96, 1.04),
            strong,
            along,
        }
    };

    let segments: Vec<(usize, usize)> = if closed {
        (0..count).map(|index| (index, (index + 1) % count)).collect()
    } else {
        (0..count - 1).map(|index| (index, index + 1)).collect()
    };
    let directions: Vec<Vec3> = segments
        .iter()
        .map(|&(a, b)| horizontal(points[b] - points[a]))
        .collect();

    let vertex_post = |index: usize, rng: &mut Rng| -> Post {
        let point = points[index];
        let base_y = base_height(point, to_world(point), frame, follow, ground);
        let (previous, next) = if closed {
            (
                directions[(index + count - 1) % count],
                directions[index % count],
            )
        } else {
            (
                directions[index.saturating_sub(1)],
                directions[index.min(count - 2)],
            )
        };
        // Canto: a linha muda de direcção no vértice. A secção do poste
        // alinha-se com a bissectriz, para as travessas entrarem de lado.
        let corner = previous.dot(next) < CORNER_DEG.to_radians().cos();
        let end = !closed && (index == 0 || index == count - 1);
        make_post(
            Vec3::new(point.x, base_y, point.z),
            horizontal(previous + next),
            corner || end || gate,
            rng,
        )
    };

    let mut posts: Vec<Post> = Vec::new();
    if gate {
        posts.push(vertex_post(0, &mut rng));
        posts.push(vertex_post(count - 1, &mut rng));
    } else {
        for (index, &(a, b)) in segments.iter().enumerate() {
            let vertex = vertex_post(a, &mut rng);
            posts.push(vertex);
            let (pa, pb) = (points[a], points[b]);
            let flat = Vec3::new(pb.x - pa.x, 0.0, pb.z - pa.z);
            let length = flat.length();
            let pieces = (length / style.spacing.max(0.05)).ceil().max(1.0) as usize;
            for step in 1..pieces {
                let t = step as f32 / pieces as f32;
                let point = pa.lerp(pb, t);
                let base_y = base_height(point, to_world(point), frame, follow, ground);
                posts.push(make_post(
                    Vec3::new(point.x, base_y, point.z),
                    horizontal(flat),
                    false,
                    &mut rng,
                ));
            }
            if !closed && index == segments.len() - 1 {
                posts.push(vertex_post(b, &mut rng));
            }
        }
    }

    let spans: Vec<Span> = if gate {
        vec![Span { a: 0, b: 1 }]
    } else {
        (0..posts.len() - 1)
            .map(|index| Span {
                a: index,
                b: index + 1,
            })
            .chain(closed.then(|| Span {
                a: posts.len() - 1,
                b: 0,
            }))
            .collect()
    };

    let mut layout = FenceLayout {
        posts,
        spans,
        ..Default::default()
    };
    let mut pieces = Pieces {
        layout: &mut layout,
        rng,
        style,
    };
    pieces.posts();
    let rails = style.rail_fractions();
    match style.kind {
        FenceKind::Rail | FenceKind::Crossbuck => pieces.rails(rails.clone(), 0.0),
        FenceKind::Plank => {
            pieces.rails(rails.clone(), 0.0);
            pieces.boards(style.board, style.board_top, style.boards, style.board_gap);
        }
        FenceKind::Picket => {
            pieces.rails(rails.clone(), 0.0);
            pieces.boards(style.board, BoardTop::Point, style.boards, style.board_gap);
        }
        FenceKind::Palisade => {
            pieces.rails(rails, -(style.board.depth + style.rail.depth) * 0.5);
            pieces.boards(style.board, style.board_top, 0, style.board_gap);
        }
        FenceKind::Wattle => {
            pieces.rails(Vec::new(), 0.0);
            pieces.stakes();
            pieces.rods();
        }
        FenceKind::Lattice => {
            pieces.rails(style.rail_fractions(), 0.0);
            pieces.lattice();
        }
        FenceKind::Rope => {
            pieces.rails(Vec::new(), 0.0);
            pieces.ropes();
        }
        FenceKind::Gate => pieces.gate(style.gate_open_deg),
    }
    Ok(layout)
}

/// Acrescenta peças ao layout com a variação comum (tom, desvio da textura).
struct Pieces<'a> {
    layout: &'a mut FenceLayout,
    rng: Rng,
    style: &'a FenceStyle,
}

impl Pieces<'_> {
    fn tint(&mut self) -> Vec3 {
        let brightness = 1.0 + self.rng.sym(self.style.tint_spread);
        let warm = self.rng.sym(0.022);
        Vec3::new(brightness * (1.0 + warm), brightness, brightness * (1.0 - warm))
    }

    fn uv(&mut self) -> Vec2 {
        Vec2::new(self.rng.unit(), self.rng.unit())
    }

    fn push_beam(&mut self, mut beam: Beam) {
        if beam.from.distance_squared(beam.to) < 1e-6 {
            return;
        }
        beam.tint = self.tint();
        beam.uv_offset = self.uv();
        beam.seed = self.rng.next_u64();
        self.layout.beams.push(beam);
    }

    #[allow(clippy::too_many_arguments)]
    fn beam(
        &mut self,
        from: Vec3,
        to: Vec3,
        across: Vec3,
        timber: Timber,
        role: Role,
        slot: Slot,
        ground_y: f32,
    ) {
        self.push_beam(Beam {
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
            slot,
            uv_offset: Vec2::ZERO,
            tint: Vec3::ONE,
            ground_y,
            seed: 0,
        });
    }

    fn tube(&mut self, path: Vec<Vec3>, radius: Vec<f32>, sides: u32, slot: Slot, ground_y: f32) {
        if path.len() < 2 {
            return;
        }
        let (uv_offset, tint) = (self.uv(), self.tint());
        self.layout.tubes.push(Tube {
            path,
            radius,
            sides,
            slot,
            uv_offset,
            tint,
            ground_y,
        });
    }

    fn secondary(&self) -> Slot {
        if self.style.secondary_material.trim().is_empty() {
            Slot::Primary
        } else {
            Slot::Secondary
        }
    }

    /// Os postes em si: do enterrado ao topo, já com o reforço e a secção de
    /// cada um. O topo leva um chapéu chanfrado (nas paliçadas, a ponta do
    /// tronco); postes fortes (cantos, pontas, portões) recebem colarinho
    /// talhado no estilo dos pórticos e quadros do Vale.
    fn posts(&mut self) {
        let posts = self.layout.posts.clone();
        let tilt = self.style.post_tilt_deg.to_radians().tan();
        let palisade = self.style.kind == FenceKind::Palisade;
        let wattle = self.style.kind == FenceKind::Wattle;
        let gate = self.style.kind == FenceKind::Gate;
        let rope = self.style.kind == FenceKind::Rope;
        for post in posts {
            // A inclinação empurra o topo para um lado ao acaso (até `post_tilt_deg`).
            let lean = Vec2::new(self.rng.sym(1.0), self.rng.sym(1.0)).normalize_or_zero();
            let lean = Vec3::new(lean.x, 0.0, lean.y) * (post.height * tilt * self.rng.unit());
            let from = post.base - Vec3::Y * self.style.bury;
            let to = post.base + Vec3::Y * post.height + lean;
            let tip_len = if palisade {
                (post.height * 0.16).clamp(0.24, 0.36)
            } else {
                0.055
            };
            self.push_beam(Beam {
                from,
                to,
                across: post.along,
                timber: Timber {
                    width: post.width,
                    depth: post.depth,
                    ..self.style.post
                },
                end_scale: if palisade {
                    Vec2::splat(0.04)
                } else {
                    Vec2::splat(0.72)
                },
                tip_len,
                apex: if palisade { 0.02 } else { 0.024 },
                segments: if wattle { 2 } else { 3 },
                hew: if wattle { 0.015 } else { 0.032 },
                end_ao: [0.85, 1.0],
                caps: [false, false],
                role: Role::Post,
                slot: Slot::Primary,
                uv_offset: Vec2::ZERO,
                tint: Vec3::ONE,
                ground_y: post.base.y,
                seed: 0,
            });

            // Colarinho superior talhado nos postes fortes (cantos, pontas, portões)
            // e soco de base nos portões e amarrações de corda — silhueta de Ofício Talhado.
            if post.strong && !palisade && !wattle {
                let axis = (to - from).normalize_or_zero();
                let total = (to - from).length();
                let at_h = |h: f32| from + axis * (self.style.bury + h).clamp(0.0, total);
                let collar_timber = Timber {
                    width: post.width * 1.18,
                    depth: post.depth * 1.18,
                    chamfer: self.style.post.chamfer.max(0.22),
                    ..self.style.post
                };
                self.push_beam(Beam {
                    from: at_h(post.height - 0.145),
                    to: at_h(post.height - 0.08),
                    across: post.along,
                    timber: collar_timber,
                    end_scale: Vec2::splat(0.92),
                    tip_len: 0.016,
                    apex: 0.0,
                    segments: 1,
                    hew: 0.0,
                    end_ao: [0.78, 0.88],
                    caps: [true, true],
                    role: Role::Trim,
                    slot: Slot::Primary,
                    uv_offset: Vec2::ZERO,
                    tint: Vec3::ONE,
                    ground_y: post.base.y,
                    seed: 0,
                });
                if gate || rope {
                    let plinth = Timber {
                        width: post.width * 1.24,
                        depth: post.depth * 1.24,
                        chamfer: self.style.post.chamfer.max(0.22),
                        ..self.style.post
                    };
                    self.push_beam(Beam {
                        from: at_h(-0.08),
                        to: at_h(0.14),
                        across: post.along,
                        timber: plinth,
                        end_scale: Vec2::splat(0.92),
                        tip_len: 0.03,
                        apex: 0.0,
                        segments: 1,
                        hew: 0.0,
                        end_ao: [0.76, 0.88],
                        caps: [false, true],
                        role: Role::Trim,
                        slot: Slot::Primary,
                        uv_offset: Vec2::ZERO,
                        tint: Vec3::ONE,
                        ground_y: post.base.y,
                        seed: 0,
                    });
                }
            }
        }
    }

    /// As alturas de uma fracção de travessa nos dois postes do vão.
    fn rail_ends(&self, a: &Post, b: &Post, fraction: f32, step: bool) -> (f32, f32) {
        let (ya, yb) = (a.base.y + fraction * a.height, b.base.y + fraction * b.height);
        if step {
            (ya.min(yb), ya.min(yb))
        } else {
            (ya, yb)
        }
    }

    fn slope_steps(&self, a: &Post, b: &Post) -> bool {
        let rise = b.base.y - a.base.y;
        let run = Vec2::new(b.base.x - a.base.x, b.base.z - a.base.z).length();
        self.style.slope_follow == SlopeFollow::Step
            || rise.abs() > run.max(1e-4) * STEP_SLOPE_DEG.to_radians().tan()
    }

    /// Postes dos vãos: as travessas (com as pontas a sair da face), as
    /// cavilhas de encaixe, as diagonais e o remate superior (`cap_rail`).
    fn rails(&mut self, fractions: Vec<f32>, offset: f32) {
        let spans = self.layout.spans.clone();
        let pegged = matches!(
            self.style.kind,
            FenceKind::Rail | FenceKind::Crossbuck | FenceKind::Plank | FenceKind::Palisade
        );
        let palisade = self.style.kind == FenceKind::Palisade;
        for span in spans {
            let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
            let flat = Vec3::new(b.base.x - a.base.x, 0.0, b.base.z - a.base.z);
            let direction = horizontal(flat);
            if direction == Vec3::ZERO {
                continue;
            }
            let normal = normal_of(direction);
            let step = self.slope_steps(&a, &b);
            let shift = normal * offset;
            let half = |post: &Post| 0.5 * post.along.dot(direction).abs() * post.width.max(post.depth);
            let peg_timber = Timber::round(0.032, 6);
            for fraction in fractions.iter().copied() {
                let (mut ya, mut yb) = self.rail_ends(&a, &b, fraction, step);
                ya += self.rng.sym(0.015);
                yb += self.rng.sym(0.015);
                let from = Vec3::new(a.base.x, ya, a.base.z) - direction * (half(&a) + self.style.tenon) + shift;
                let to = Vec3::new(b.base.x, yb, b.base.z) + direction * (half(&b) + self.style.tenon) + shift;
                let ground_y = a.base.y.min(b.base.y);
                self.push_beam(Beam {
                    from,
                    to,
                    across: Vec3::Y,
                    timber: self.style.rail,
                    end_scale: Vec2::ONE,
                    tip_len: 0.0,
                    apex: 0.0,
                    segments: 3,
                    hew: 0.024,
                    end_ao: [0.74, 0.74],
                    caps: [true; 2],
                    role: Role::Rail,
                    slot: Slot::Primary,
                    uv_offset: Vec2::ZERO,
                    tint: Vec3::ONE,
                    ground_y,
                    seed: 0,
                });
                // Cavilhas de madeira nos encontros poste-travessa (como nos pórticos do Vale).
                if pegged {
                    for (post, y) in [(&a, ya), (&b, yb)] {
                        let reach = (post.depth * 0.5).max(self.style.rail.depth * 0.5) + 0.022;
                        let center = Vec3::new(post.base.x, y, post.base.z) + shift;
                        self.push_beam(Beam {
                            from: center - normal * reach,
                            to: center + normal * reach,
                            across: Vec3::Y,
                            timber: peg_timber,
                            end_scale: Vec2::ONE,
                            tip_len: 0.0,
                            apex: 0.0,
                            segments: 1,
                            hew: 0.0,
                            end_ao: [0.80, 0.80],
                            caps: [true; 2],
                            role: Role::Trim,
                            slot: Slot::Primary,
                            uv_offset: Vec2::ZERO,
                            tint: Vec3::ONE,
                            ground_y: post.base.y,
                            seed: 0,
                        });
                    }
                }
            }
            // Travessa de soleira na base da paliçada (ancora os troncos, como no modelo palisade).
            if palisade {
                let (ya, yb) = self.rail_ends(&a, &b, 0.05, step);
                let from = Vec3::new(a.base.x, ya, a.base.z) - direction * (half(&a) + 0.04) + shift;
                let to = Vec3::new(b.base.x, yb, b.base.z) + direction * (half(&b) + 0.04) + shift;
                let sleeper = Timber::hewn(self.style.rail.width * 1.15, self.style.rail.depth * 1.2, 0.22);
                self.push_beam(Beam {
                    from,
                    to,
                    across: Vec3::Y,
                    timber: sleeper,
                    end_scale: Vec2::ONE,
                    tip_len: 0.0,
                    apex: 0.0,
                    segments: 3,
                    hew: 0.026,
                    end_ao: [0.72, 0.72],
                    caps: [true; 2],
                    role: Role::Trim,
                    slot: Slot::Primary,
                    uv_offset: Vec2::ZERO,
                    tint: Vec3::ONE,
                    ground_y: a.base.y.min(b.base.y),
                    seed: 0,
                });
            }
            // Remate superior do tapume (`cap_rail`).
            if self.style.cap_rail {
                let (ya, yb) = self.rail_ends(&a, &b, 0.94, step);
                let cap_shift = if matches!(self.style.kind, FenceKind::Plank | FenceKind::Picket) {
                    normal * (self.style.rail.depth + self.style.board.depth) * 0.25
                } else {
                    shift
                };
                let from = Vec3::new(a.base.x, ya, a.base.z) - direction * (half(&a) + 0.03) + cap_shift;
                let to = Vec3::new(b.base.x, yb, b.base.z) + direction * (half(&b) + 0.03) + cap_shift;
                let cap_timber = Timber::hewn(
                    self.style.rail.depth * 0.85,
                    (self.style.rail.depth + self.style.board.depth * 2.0).max(0.12),
                    0.22,
                );
                self.push_beam(Beam {
                    from,
                    to,
                    across: Vec3::Y,
                    timber: cap_timber,
                    end_scale: Vec2::ONE,
                    tip_len: 0.0,
                    apex: 0.0,
                    segments: 3,
                    hew: 0.018,
                    end_ao: [0.78, 0.78],
                    caps: [true; 2],
                    role: Role::Trim,
                    slot: Slot::Primary,
                    uv_offset: Vec2::ZERO,
                    tint: Vec3::ONE,
                    ground_y: a.base.y.min(b.base.y),
                    seed: 0,
                });
            }
            if matches!(self.style.kind, FenceKind::Crossbuck) {
                self.brace(&a, &b, normal, offset);
            }
        }
    }

    fn brace(&mut self, a: &Post, b: &Post, normal: Vec3, offset: f32) {
        let single = self.style.brace == Brace::Single;
        let (low, high) = (0.16, 0.88);
        let (la, lb) = (a.base.y + low * a.height, b.base.y + low * b.height);
        let (ha, hb) = (a.base.y + high * a.height, b.base.y + high * b.height);
        let start = Vec3::new(a.base.x, 0.0, a.base.z);
        let end = Vec3::new(b.base.x, 0.0, b.base.z);
        let shift = normal * offset;
        let timber = Timber {
            width: self.style.rail.width * 0.88,
            depth: self.style.rail.depth * 0.88,
            ..self.style.rail
        };
        let ground_y = a.base.y.min(b.base.y);
        let diagonal = |pieces: &mut Self, from: Vec3, to: Vec3| {
            let axis = (to - from).normalize_or_zero();
            let across = normal.cross(axis);
            pieces.push_beam(Beam {
                from,
                to,
                across,
                timber,
                end_scale: Vec2::ONE,
                tip_len: 0.0,
                apex: 0.0,
                segments: 3,
                hew: 0.02,
                end_ao: [0.74, 0.74],
                caps: [true; 2],
                role: Role::Brace,
                slot: Slot::Primary,
                uv_offset: Vec2::ZERO,
                tint: Vec3::ONE,
                ground_y,
                seed: 0,
            });
        };
        diagonal(self, start + Vec3::Y * la + shift, end + Vec3::Y * hb + shift);
        if !single {
            diagonal(self, start + Vec3::Y * ha + shift, end + Vec3::Y * lb + shift);
        }
    }

    /// Tábuas ou troncos verticais por vão. `count` é o número por vão (0 =
    /// caberem pela largura e pelo vão); `nailed` põe-nos à frente das travessas.
    fn boards(&mut self, timber: Timber, top: BoardTop, count: u32, gap: f32) {
        let nailed = matches!(self.style.kind, FenceKind::Plank | FenceKind::Picket);
        let palisade = self.style.kind == FenceKind::Palisade;
        let spans = self.layout.spans.clone();
        for span in spans {
            let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
            let flat = Vec3::new(b.base.x - a.base.x, 0.0, b.base.z - a.base.z);
            let direction = horizontal(flat);
            if direction == Vec3::ZERO {
                continue;
            }
            let normal = normal_of(direction);
            let start = Vec3::new(a.base.x, 0.0, a.base.z) + direction * a.half();
            let end = Vec3::new(b.base.x, 0.0, b.base.z) - direction * b.half();
            let usable = (end - start).length();
            if usable < timber.width {
                continue;
            }
            let fit = ((usable / (timber.width + gap)).floor() as u32).max(1);
            let count = if count > 0 { count } else { fit }.max(1);
            let pitch = usable / count as f32;
            let shift = if nailed {
                normal * (self.style.rail.depth + timber.depth) * 0.5
            } else {
                Vec3::ZERO
            };
            let len_min = self.style.board_length.x.min(self.style.board_length.y);
            let len_max = self.style.board_length.x.max(self.style.board_length.y);
            let step = self.slope_steps(&a, &b);
            for index in 0..count {
                let t = (index as f32 + 0.5) / count as f32;
                let foot_xz = start.lerp(end, t);
                let ground_y = a.base.y.lerp(b.base.y, t);
                let foot = Vec3::new(foot_xz.x, ground_y, foot_xz.z);
                let width = (timber.width * self.rng.range(0.92, 1.08)).min(pitch - gap).max(0.02);
                let length = self.rng.range(len_min, len_max);
                let bottom_offset = if palisade { -self.style.bury } else { 0.03 };
                let top_offset = if palisade { length } else { 0.03 + length };
                let lean = if palisade {
                    direction * self.rng.sym(0.028) + normal * self.rng.sym(0.018)
                } else {
                    direction * self.rng.sym(0.012)
                };
                let mut beam = Beam {
                    from: foot + Vec3::Y * bottom_offset + shift,
                    to: foot + Vec3::Y * top_offset + shift + lean,
                    across: direction,
                    timber: Timber { width, ..timber },
                    end_scale: Vec2::ONE,
                    tip_len: 0.0,
                    apex: 0.0,
                    segments: if palisade { 4 } else { 2 },
                    hew: if palisade { 0.038 } else { 0.018 },
                    end_ao: [0.84, 1.0],
                    caps: [!palisade, true],
                    role: Role::Board,
                    slot: Slot::Primary,
                    uv_offset: Vec2::ZERO,
                    tint: Vec3::ONE,
                    ground_y,
                    seed: 0,
                };
                match top {
                    BoardTop::Flat => {}
                    BoardTop::Chamfer => {
                        beam.tip_len = 0.035;
                        beam.end_scale = Vec2::new(0.84, 0.55);
                        beam.apex = 0.012;
                        beam.caps[1] = false;
                    }
                    BoardTop::Point => {
                        if palisade {
                            // Ponta de tronco talhada em pirâmide facetada nos últimos 26–38 cm.
                            beam.tip_len = self.rng.range(0.26, 0.38).min(length * 0.35);
                            beam.end_scale = Vec2::new(0.0, 0.04);
                            beam.apex = 0.015;
                            beam.caps[1] = false;
                        } else {
                            // Ponta de estaca nos últimos 13 cm, mantendo o fuste direito.
                            beam.tip_len = 0.13_f32.min(length * 0.3);
                            beam.end_scale = Vec2::new(0.0, 0.85);
                            beam.caps[1] = false;
                        }
                    }
                }
                // Até onde a tábua apanha uma travessa (para os pregos).
                let (foot_y, head_y) = (beam.from.y, beam.to.y);
                self.push_beam(beam);
                // Pregos: um par em cada travessa que a tábua apanha.
                if nailed {
                    let face_xz = Vec3::new(foot_xz.x, 0.0, foot_xz.z) + shift + normal * (timber.depth * 0.5 + 0.001);
                    for fraction in self.style.rail_fractions() {
                        let (ya, yb) = self.rail_ends(&a, &b, fraction, step);
                        let y = ya.lerp(yb, t);
                        if y > foot_y + 0.08 && y < head_y - 0.05 {
                            for side in [-0.3, 0.3] {
                                self.layout.studs.push(Stud {
                                    at: face_xz + Vec3::Y * y + direction * (width * side),
                                    normal,
                                    radius: 0.01,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// Estacas das varas entretecidas.
    fn stakes(&mut self) {
        let spans = self.layout.spans.clone();
        for span in spans {
            let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
            let direction = horizontal(b.base - a.base);
            let start = a.base + direction * a.half();
            let end = b.base - direction * b.half();
            let usable = (end - start).length();
            let count = ((usable / self.style.stake_pitch.max(0.05)).round() as usize).max(1) + 1;
            let timber = self.style.stake;
            for index in 0..count {
                let t = if count == 1 { 0.5 } else { index as f32 / (count - 1) as f32 };
                let foot = start.lerp(end, t);
                let height = self.style.height + 0.12 + self.rng.sym(0.025);
                let mut beam = Beam {
                    from: foot - Vec3::Y * self.style.bury,
                    to: foot + Vec3::Y * height + direction * self.rng.sym(0.014),
                    across: direction,
                    timber,
                    end_scale: Vec2::splat(0.5),
                    tip_len: 0.08,
                    apex: 0.03,
                    segments: 2,
                    hew: 0.024,
                    end_ao: [0.82, 1.0],
                    caps: [false, false],
                    role: Role::Stake,
                    slot: Slot::Primary,
                    uv_offset: Vec2::ZERO,
                    tint: Vec3::ONE,
                    ground_y: foot.y,
                    seed: 0,
                };
                beam.from.y = foot.y - self.style.bury;
                self.push_beam(beam);
            }
        }
        // Os postes da linha também são varas: ficam com a secção da estaca.
        for post in &mut self.layout.beams {
            post.timber = self.style.stake;
            post.end_scale = Vec2::splat(0.55);
            post.tip_len = 0.08;
            post.apex = 0.03;
        }
    }

    /// As varas, tecidas à frente e atrás das estacas ao longo de toda a altura da esteira.
    fn rods(&mut self) {
        let spans = self.layout.spans.clone();
        let slot = self.secondary();
        let rod = self.style.rod;
        let stake = self.style.stake;
        let amplitude = (stake.width + rod.width) * 0.5 * 0.92;
        let rows = self.style.rod_rows.max(1);
        for span in spans {
            let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
            let direction = horizontal(b.base - a.base);
            if direction == Vec3::ZERO {
                continue;
            }
            let normal = normal_of(direction);
            let start = a.base + direction * a.half();
            let end = b.base - direction * b.half();
            let usable = (end - start).length();
            let stakes = ((usable / self.style.stake_pitch.max(0.05)).round() as usize).max(1);
            let pitch = usable / stakes as f32;
            let samples = (usable / (pitch / 6.0)).ceil().max(8.0) as usize;
            let span_height = (a.height + b.height) * 0.5;
            let low = 0.07_f32;
            let high = (span_height * 0.88).max(low + rod.width * rows as f32 * 0.95);
            let step = if rows > 1 {
                ((high - low) / (rows - 1) as f32).clamp(rod.width * 0.95, rod.width * 1.65)
            } else {
                0.0
            };
            for row in 0..rows {
                let height = low + row as f32 * step;
                let wobble = self.rng.sym(0.006);
                let mut path = Vec::with_capacity(samples + 1);
                let mut radius = Vec::with_capacity(samples + 1);
                for sample in 0..=samples {
                    let t = sample as f32 / samples as f32;
                    let along = start.lerp(end, t);
                    let weave = amplitude * (std::f32::consts::PI * (t * stakes as f32 + row as f32)).cos();
                    let wave_y = wobble * (std::f32::consts::TAU * t).sin();
                    path.push(along + normal * weave + Vec3::Y * (height + wave_y));
                    radius.push(rod.width * 0.5 * (1.0 - 0.30 * t));
                }
                let ground_y = a.base.y.min(b.base.y);
                self.tube(path, radius, rod.sides.max(3), slot, ground_y);
            }
        }
    }

    /// Ripas diagonais nos dois sentidos, recortadas à moldura do vão e
    /// acompanhando a inclinação do terreno.
    fn lattice(&mut self) {
        let spans = self.layout.spans.clone();
        let slat = self.style.slat;
        let (low, high) = rail_bounds(&self.style.rail_fractions());
        let angle = self.style.slat_angle_deg.to_radians();
        for span in spans {
            let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
            let direction = horizontal(b.base - a.base);
            if direction == Vec3::ZERO {
                continue;
            }
            let normal = normal_of(direction);
            let start = a.base + direction * a.half();
            let end = b.base - direction * b.half();
            let length = Vec2::new(end.x - start.x, end.z - start.z).length();
            if length < 0.05 {
                continue;
            }
            let ground_y = a.base.y.min(b.base.y);
            let height = (a.height + b.height) * 0.5;
            let bounds_lo = Vec2::new(0.0, low * height);
            let bounds_hi = Vec2::new(length, high * height);
            for (sign, shift) in [(1.0, 1.0), (-1.0, -1.0)] {
                let axis = Vec2::new(angle.cos() * sign, angle.sin());
                let across = direction * (-axis.y * sign) + Vec3::Y * axis.x;
                let side = normal * shift * (slat.depth * 0.5 + 0.004);
                let lo = bounds_lo;
                let hi = bounds_hi;
                let corners = [lo, hi, Vec2::new(lo.x, hi.y), Vec2::new(hi.x, lo.y)];
                let (mut c_min, mut c_max) = (f32::INFINITY, f32::NEG_INFINITY);
                for corner in corners {
                    let c = corner.dot(Vec2::new(-axis.y, axis.x));
                    c_min = c_min.min(c);
                    c_max = c_max.max(c);
                }
                let pitch = self.style.slat_pitch.max(0.05);
                let mut c = c_min + pitch * 0.5;
                while c < c_max {
                    let origin = Vec2::new(-axis.y, axis.x) * c;
                    if let Some((t0, t1)) = clip_line(origin, axis, lo, hi)
                        && t1 - t0 > 0.15
                    {
                        let at = |t: f32| {
                            let p = origin + axis * t;
                            let u = (p.x / length).clamp(0.0, 1.0);
                            let base = start.lerp(end, u);
                            base + Vec3::Y * p.y + side
                        };
                        self.push_beam(Beam {
                            from: at(t0),
                            to: at(t1),
                            across,
                            timber: slat,
                            end_scale: Vec2::ONE,
                            tip_len: 0.0,
                            apex: 0.0,
                            segments: 1,
                            hew: 0.0,
                            end_ao: [0.80, 0.80],
                            caps: [true; 2],
                            role: Role::Slat,
                            slot: Slot::Primary,
                            uv_offset: Vec2::ZERO,
                            tint: Vec3::ONE,
                            ground_y,
                            seed: 0,
                        });
                    }
                    c += pitch;
                }
            }
        }
    }

    /// Cordas em catenária entre as caras de fora dos postes, com um nó em
    /// cada ponta.
    fn ropes(&mut self) {
        // Um poste inclinado tem o eixo fora da base à altura do nó.
        // A mesma ancoragem alimenta o tubo, o nó e o solver de cordas.
        let axes: Vec<_> = self.layout.beams.iter()
            .filter(|beam| beam.role == Role::Post)
            .map(|beam| (beam.from, beam.to))
            .collect();
        let anchor = |index: usize, y: f32| {
            let (foot, tip) = axes[index];
            foot.lerp(tip, ((y - foot.y) / (tip.y - foot.y)).clamp(0.0, 1.0))
        };
        let spans = self.layout.spans.clone();
        let slot = self.secondary();
        let rope = self.style.rope;
        let radius = rope.width * 0.5;
        for span in spans {
            let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
            let direction = horizontal(b.base - a.base);
            if direction == Vec3::ZERO {
                continue;
            }
            let length = (b.base - a.base).length() - a.half() - b.half();
            if length <= 0.0 {
                continue;
            }
            for fraction in self.style.rail_fractions() {
                let (mut ya, mut yb) = self.rail_ends(&a, &b, fraction, false);
                ya += self.rng.sym(0.01);
                yb += self.rng.sym(0.01);
                let from = anchor(span.a, ya) + direction * (a.width.min(a.depth) * 0.36);
                let to = anchor(span.b, yb) - direction * (b.width.min(b.depth) * 0.36);
                let sag = self.style.rope_sag.clamp(0.0, 0.4) * length;
                let sample = |t: f32| from.lerp(to, t) - Vec3::Y * (sag * (std::f32::consts::PI * t).sin());
                let samples = 24;
                let path: Vec<Vec3> = (0..=samples).map(|index| sample(index as f32 / samples as f32)).collect();
                let before = self.layout.tubes.len();
                self.tube(path, vec![radius; samples + 1], rope.sides.max(3), slot, a.base.y);
                if self.layout.tubes.len() > before {
                    self.layout.record_rope(from, to, sag, radius, rope.sides.max(3), slot);
                }
                for (ts, mirrored) in [([0.0, 0.02, 0.05, 0.08, 0.1], false), ([0.0, 0.02, 0.05, 0.08, 0.1], true)] {
                    let points: Vec<Vec3> = ts
                        .iter()
                        .map(|&t| sample(if mirrored { 1.0 - t } else { t }))
                        .collect();
                    let bulge = [1.0, 1.9, 2.0, 1.9, 1.0].map(|factor| radius * factor);
                    self.tube(points, bulge.to_vec(), rope.sides.max(3), slot, a.base.y);
                }
            }
        }
    }

    /// A folha do portão: dois montantes, travessas, diagonal, tábuas chanfradas
    /// e ferragens em ferro batido com rebites; `open_deg` roda a folha no gonzo.
    fn gate(&mut self, open_deg: f32) {
        let Some(span) = self.layout.spans.first().copied() else {
            return;
        };
        let (a, b) = (self.layout.posts[span.a], self.layout.posts[span.b]);
        let direction = horizontal(b.base - a.base);
        if direction == Vec3::ZERO {
            return;
        }
        let normal = normal_of(direction);
        let hinge = a.base + direction * (a.half() + 0.02);
        let latch = b.base - direction * (b.half() + 0.02);
        let floor = a.base.y.max(b.base.y);
        let (bottom, top) = (floor + 0.12, floor + self.style.height - 0.12);
        let ground_y = floor;
        let front = normal * (self.style.board.depth * 0.5 + self.style.rail.depth * 0.5);
        let at = |u: f32, y: f32| Vec3::new(hinge.x, y, hinge.z) + direction * u;

        // Tábuas da folha, de montante a montante, com chanfro talhado no topo.
        let stile = self.style.board.width * 1.25;
        let width = (latch - hinge).length();
        let inner = width - stile * 2.0 - 0.04;
        let board = self.style.board;
        let count = if self.style.boards > 0 {
            self.style.boards
        } else {
            ((inner / (board.width + self.style.board_gap)).floor() as u32).max(1)
        };
        let pitch = inner / count as f32;
        let leaf_start = self.layout.beams.len();
        let studs_start = self.layout.studs.len();
        for index in 0..count {
            let u = stile + 0.02 + pitch * (index as f32 + 0.5);
            let board_top = top + self.rng.sym(0.015);
            self.push_beam(Beam {
                from: at(u, bottom),
                to: at(u, board_top),
                across: direction,
                timber: Timber {
                    width: board.width.min(pitch - self.style.board_gap).max(0.03),
                    ..board
                },
                end_scale: Vec2::new(0.84, 0.55),
                tip_len: 0.03,
                apex: 0.01,
                segments: 2,
                hew: 0.014,
                end_ao: [0.85, 1.0],
                caps: [true, false],
                role: Role::Board,
                slot: Slot::Primary,
                uv_offset: Vec2::ZERO,
                tint: Vec3::ONE,
                ground_y,
                seed: 0,
            });
        }
        for u in [stile * 0.5, width - stile * 0.5] {
            self.push_beam(Beam {
                from: at(u, bottom),
                to: at(u, top + 0.02),
                across: direction,
                timber: Timber { width: stile, ..board },
                end_scale: Vec2::new(0.84, 0.6),
                tip_len: 0.035,
                apex: 0.012,
                segments: 2,
                hew: 0.014,
                end_ao: [0.85, 1.0],
                caps: [true, false],
                role: Role::Board,
                slot: Slot::Primary,
                uv_offset: Vec2::ZERO,
                tint: Vec3::ONE,
                ground_y,
                seed: 0,
            });
        }
        let rail = Timber {
            width: self.style.rail.width * 1.25,
            ..self.style.rail
        };
        for y in [bottom + 0.10, top - 0.12] {
            self.push_beam(Beam {
                from: at(0.0, y) + front,
                to: at(width, y) + front,
                across: Vec3::Y,
                timber: rail,
                end_scale: Vec2::ONE,
                tip_len: 0.0,
                apex: 0.0,
                segments: 3,
                hew: 0.018,
                end_ao: [0.80, 0.80],
                caps: [true; 2],
                role: Role::Rail,
                slot: Slot::Primary,
                uv_offset: Vec2::ZERO,
                tint: Vec3::ONE,
                ground_y,
                seed: 0,
            });
        }
        let brace_from = at(0.02, bottom + 0.14) + front;
        let brace_to = at(width - 0.02, top - 0.16) + front;
        let axis = (brace_to - brace_from).normalize_or_zero();
        self.push_beam(Beam {
            from: brace_from,
            to: brace_to,
            across: normal.cross(axis),
            timber: rail,
            end_scale: Vec2::ONE,
            tip_len: 0.0,
            apex: 0.0,
            segments: 3,
            hew: 0.016,
            end_ao: [0.76, 0.76],
            caps: [true; 2],
            role: Role::Brace,
            slot: Slot::Primary,
            uv_offset: Vec2::ZERO,
            tint: Vec3::ONE,
            ground_y,
            seed: 0,
        });
        // Ferragens de ferro batido: tiras das dobradiças com rebites e tranca (rodam com a folha).
        let iron = Timber::hewn(0.055, 0.012, 0.15);
        let strap_front = normal * (self.style.board.depth * 0.5 + 0.01);
        let strap_len = (width * 0.42).clamp(0.42, 0.78);
        for t in [0.18, 0.82] {
            let y = bottom + (top - bottom) * t;
            self.beam(
                at(0.0, y) + strap_front,
                at(strap_len, y) + strap_front,
                Vec3::Y,
                iron,
                Role::Hardware,
                Slot::Iron,
                ground_y,
            );
            // Rebites forjados ao longo da tira de ferro.
            let rivet_face = strap_front + normal * (iron.depth * 0.5 + 0.002);
            for frac in [0.22, 0.55, 0.86] {
                self.layout.studs.push(Stud {
                    at: at(strap_len * frac, y) + rivet_face,
                    normal,
                    radius: 0.014,
                });
            }
        }
        // Chapa e tranca do fecho no lado oposto ao gonzo.
        let latch_y = (bottom + top) * 0.5;
        let latch_plate = Timber::hewn(0.14, 0.014, 0.15);
        self.beam(
            at(width - 0.16, latch_y - 0.08) + front + normal * (rail.depth * 0.5),
            at(width - 0.16, latch_y + 0.08) + front + normal * (rail.depth * 0.5),
            direction,
            latch_plate,
            Role::Hardware,
            Slot::Iron,
            ground_y,
        );
        let latch_from = at(width - 0.18, latch_y) + front + normal * (rail.depth * 0.5 + 0.014);
        self.beam(
            latch_from,
            latch_from + direction * 0.28,
            Vec3::Y,
            Timber::hewn(0.036, 0.016, 0.15),
            Role::Hardware,
            Slot::Iron,
            ground_y,
        );
        let leaf_end = self.layout.beams.len();
        let studs_end = self.layout.studs.len();

        // Gonzos fixos no poste da dobradiça (não rodam com a folha).
        let pintle = Timber::round(0.032, 6);
        for t in [0.18, 0.82] {
            let y = bottom + (top - bottom) * t;
            self.beam(
                at(-0.04, y - 0.045) + strap_front,
                at(-0.04, y + 0.045) + strap_front,
                direction,
                pintle,
                Role::Hardware,
                Slot::Iron,
                ground_y,
            );
        }

        let open = -open_deg.to_radians();
        if open != 0.0 {
            let rotation = Quat::from_rotation_y(open);
            for beam in &mut self.layout.beams[leaf_start..leaf_end] {
                for point in [&mut beam.from, &mut beam.to] {
                    *point = hinge + rotation * (*point - hinge);
                }
                beam.across = rotation * beam.across;
            }
            for stud in &mut self.layout.studs[studs_start..studs_end] {
                stud.at = hinge + rotation * (stud.at - hinge);
                stud.normal = rotation * stud.normal;
            }
        }
    }
}

/// A menor e a maior fracção de travessa.
fn rail_bounds(fractions: &[f32]) -> (f32, f32) {
    let low = fractions.iter().copied().fold(0.1, f32::min);
    let high = fractions.iter().copied().fold(0.9, f32::max);
    (low.min(high), high)
}

/// Onde a recta `origin + t · direction` corta a caixa `[lo, hi]`.
fn clip_line(origin: Vec2, direction: Vec2, lo: Vec2, hi: Vec2) -> Option<(f32, f32)> {
    let (mut t0, mut t1) = (f32::NEG_INFINITY, f32::INFINITY);
    for axis in 0..2 {
        if direction[axis].abs() < 1e-6 {
            if origin[axis] < lo[axis] || origin[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let ta = (lo[axis] - origin[axis]) / direction[axis];
        let tb = (hi[axis] - origin[axis]) / direction[axis];
        t0 = t0.max(ta.min(tb));
        t1 = t1.min(ta.max(tb));
    }
    (t1 > t0).then_some((t0.max(0.0), t1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specs::{find, pasture_rail, picket, plank_board, presets, resolve, rope, wattle};

    fn flat(_: f32, _: f32) -> Option<f32> {
        Some(0.0)
    }

    fn spec(points: &str, closed: bool) -> FenceSpec {
        FenceSpec {
            points: points.into(),
            closed: closed.then_some(true),
            ..Default::default()
        }
    }

    fn build(points: &str, style: &FenceStyle, seed: u64) -> FenceLayout {
        let spec = spec(points, false);
        layout(&spec, &resolve(&spec, style), &FenceFrame::default(), &flat, seed).expect("layout")
    }

    /// Uma cerca com uma das pré-definidas do crate (pela chave).
    fn kind(key: &str, points: &str, seed: u64) -> FenceLayout {
        build(points, find(&[], key).expect("predefinição do crate"), seed)
    }

    #[test]
    fn os_voes_dividem_se_por_igual_sem_tocos() {
        let style = pasture_rail();
        for length in [2.9, 3.0, 4.4, 6.1, 9.7] {
            let fence = build(&format!("0 0 {length} 0"), &style, 1);
            let gaps: Vec<f32> = fence
                .spans
                .iter()
                .map(|span| (fence.posts[span.b].base - fence.posts[span.a].base).length())
                .collect();
            assert!(gaps.iter().all(|gap| *gap <= style.spacing + 1e-3), "{length} m: {gaps:?}");
            let smallest = gaps.iter().copied().fold(f32::MAX, f32::min);
            assert!(smallest > style.spacing * 0.49, "{length} m: {gaps:?}");
        }
    }

    #[test]
    fn o_perimetro_fechado_nao_repete_o_poste_da_juncao() {
        let style = pasture_rail();
        let square = spec("0 0 6 0 6 6 0 6", true);
        let fence = layout(&square, &style, &FenceFrame::default(), &flat, 1).unwrap();
        // Um quadrado de 6 m com postes a cada 3 m: 4 cantos e 1 poste por lado.
        let feet: Vec<Vec3> = fence.posts.iter().map(|post| post.base).collect();
        assert_eq!(feet.len(), 8, "{feet:?}");
        assert_eq!(fence.spans.len(), 8, "oito vãos: o último fecha o perímetro");
        let last = fence.spans.last().unwrap();
        assert_eq!((last.a, last.b), (7, 0), "o último vão fecha no primeiro poste");
        assert!(fence.posts.iter().filter(|post| post.strong).count() >= 4, "os cantos são fortes");
        for (index, post) in fence.posts.iter().enumerate() {
            for other in &fence.posts[index + 1..] {
                assert!(post.base.distance(other.base) > 0.1, "dois postes no mesmo sítio");
            }
        }
    }

    #[test]
    fn o_chao_dá_a_cota_de_cada_poste() {
        let style = pasture_rail();
        // Uma rampa de 6° e um degrau de 22° no fim.
        let slope = |_: f32, z: f32| Some(if z > 5.0 { 1.5 } else { z * 0.1 });
        let straight = spec("0 0 0 6", false);
        let fence = layout(&straight, &style, &FenceFrame::default(), &slope, 1).unwrap();
        let feet: Vec<f32> = fence.posts.iter().map(|post| post.base.y).collect();
        assert!((feet[0] - 0.0).abs() < 1e-4);
        assert!((feet[1] - 0.3).abs() < 1e-3, "{feet:?}");
        assert!((feet.last().unwrap() - 1.5).abs() < 1e-4, "{feet:?}");
        // O degrau (22°) põe as travessas em degraus: horizontais, à cota baixa.
        let rails: Vec<&Beam> = fence
            .beams
            .iter()
            .filter(|beam| beam.role == Role::Rail && beam.from.z > 2.5)
            .collect();
        assert_eq!(rails.len(), 2);
        for rail in rails {
            assert!((rail.from.y - rail.to.y).abs() < 0.05, "degraus: {:?}", rail);
        }
        // A rampa (6°) segue o terreno: a travessa sobe com ele.
        let gentle: Vec<&Beam> = fence
            .beams
            .iter()
            .filter(|beam| beam.role == Role::Rail && beam.from.z < 0.1)
            .collect();
        for rail in gentle {
            assert!((rail.to.y - rail.from.y - 0.3).abs() < 0.06, "rampa: {:?}", rail);
        }
        // Sem terreno (interiores) ou com fence-follow="points" fica a cota autorada.
        let none = |_: f32, _: f32| None;
        let indoor = layout(&spec("0 2 0; 0 2 6", false), &style, &FenceFrame::default(), &none, 1).unwrap();
        assert!((indoor.posts[0].base.y - 2.0).abs() < 1e-5);
        let authored = FenceSpec {
            follow: Some("points".into()),
            ..spec("0 2 0; 0 2 6", false)
        };
        let kept = layout(&authored, &style, &FenceFrame::default(), &slope, 1).unwrap();
        assert!(kept.posts.iter().all(|post| (post.base.y - 2.0).abs() < 1e-5));
    }

    #[test]
    fn a_moldura_da_entidade_leva_a_linha_ao_mundo() {
        let style = pasture_rail();
        let frame = FenceFrame {
            origin: Vec3::new(100.0, 40.0, -50.0),
            yaw: std::f32::consts::FRAC_PI_2,
            scale: 2.0,
        };
        // Chão que sobe com o x do mundo: meio metro por metro.
        let slope = |x: f32, _: f32| Some(40.0 + (x - 100.0) * 0.5);
        let line = spec("0 0 3 0", false);
        let turned = layout(&line, &style, &frame, &slope, 1).unwrap();
        // A rotação de 90° leva o x local para o z do mundo: o x do mundo não muda.
        assert!((turned.posts.last().unwrap().base.y - 0.0).abs() < 1e-4);
        let frame = FenceFrame {
            yaw: 0.0,
            ..frame
        };
        let along = layout(&line, &style, &frame, &slope, 1).unwrap();
        // 3 m locais são 6 m de mundo: sobem 3 m de mundo, 1,5 m aos olhos da cerca.
        assert!((along.posts.last().unwrap().base.y - 1.5).abs() < 1e-4);
    }

    #[test]
    fn o_layout_e_deterministico() {
        let style = picket();
        let build_with = |seed: u64| build("0 0 7 0.4", &style, seed);
        assert_eq!(build_with(42), build_with(42));
        assert_ne!(build_with(42), build_with(43));
        assert_ne!(build_with(42).beams[3].uv_offset, build_with(43).beams[3].uv_offset);
    }

    #[test]
    fn a_inclinacao_dos_postes_nunca_passa_o_estilo() {
        let style = pasture_rail();
        let limit = style.post_tilt_deg.to_radians().tan() + 1e-3;
        for seed in 0..40 {
            let fence = build("0 0 9 0", &style, seed);
            let posts: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Post).collect();
            assert_eq!(posts.len(), fence.posts.len(), "cada poste é uma peça");
            for post in posts {
                let height = post.to.y - post.from.y - style.bury;
                let lean = Vec2::new(post.to.x - post.from.x, post.to.z - post.from.z).length();
                assert!(lean <= height * limit, "seed {seed}: {lean} em {height} m");
                // A base fica onde o chão manda: enterrada `bury` abaixo.
                assert!((post.from.y - (post.ground_y - style.bury)).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn as_tabuas_variam_o_comprimento_dentro_do_estilo() {
        let style = plank_board();
        let fence = build("0 0 3 0", &style, 5);
        let boards: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Board).collect();
        assert_eq!(boards.len(), style.boards as usize, "tábuas por vão como a predefinição pede");
        let lengths: Vec<f32> = boards.iter().map(|board| board.to.y - board.from.y).collect();
        for length in &lengths {
            assert!(*length >= style.board_length.x && *length <= style.board_length.y, "{lengths:?}");
        }
        let min = lengths.iter().copied().fold(f32::MAX, f32::min);
        let max = lengths.iter().copied().fold(f32::MIN, f32::max);
        assert!(max - min > 0.05, "topos desiguais: {lengths:?}");
        // As tábuas pregam-se à frente das travessas (a cara +Z de quem vai de oeste para este).
        assert!(boards.iter().all(|board| board.from.z > 0.03));
        // O remate superior (`cap_rail`) aparece como trim perto do topo.
        assert!(
            fence.beams.iter().any(|beam| beam.role == Role::Trim && beam.from.y > style.height * 0.85),
            "remate superior do tapume"
        );
        // A sobreposição `fence-boards` manda na contagem.
        let spec = FenceSpec {
            boards: Some(9),
            ..spec("0 0 3 0", false)
        };
        let fence = layout(&spec, &resolve(&spec, &style), &FenceFrame::default(), &flat, 5).unwrap();
        assert_eq!(fence.beams.iter().filter(|beam| beam.role == Role::Board).count(), 9);
        assert!(!fence.studs.is_empty(), "pregos nos cruzamentos com as travessas");
    }

    #[test]
    fn tabuas_e_pregos_acompanham_a_rampa() {
        let style = plank_board();
        let slope = |x: f32, _: f32| Some(2.0 + x * 0.2);
        let fence = layout(&spec("0 0 3 0", false), &style, &FenceFrame::default(), &slope, 5).unwrap();
        let boards: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Board).collect();
        assert!(boards.iter().all(|b| b.from.y > 2.0), "tábuas seguem a cota do terreno: {:?}", boards[0]);
        let first_y = boards.first().unwrap().from.y;
        let last_y = boards.last().unwrap().from.y;
        assert!(last_y - first_y > 0.4, "tábuas sobem com a encosta: {first_y} -> {last_y}");
        assert!(fence.studs.iter().all(|s| s.at.y > 2.2), "pregos acompanham a travessa na encosta");
    }

    #[test]
    fn estacas_e_paliçada_acabam_em_ponta() {
        let fence = kind("picket", "0 0 3 0", 1);
        let boards: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Board).collect();
        assert!(boards.len() >= 18, "{}", boards.len());
        assert!(boards.iter().all(|board| board.end_scale.x == 0.0 && board.tip_len > 0.05), "ponta de estaca com ombro");
        assert!(boards.iter().all(|board| board.timber.width < 0.1), "estaca estreita");

        let fence = kind("palisade", "0 0 3 0", 1);
        let logs: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Board).collect();
        assert!(logs.len() >= 10, "{}", logs.len());
        assert!(logs.iter().all(|log| log.slot == Slot::Primary && log.timber.width > 0.1));
        assert!(logs.iter().all(|log| log.end_scale.x == 0.0 && log.tip_len > 0.2), "tronco com ponta talhada");
        assert!(logs.iter().all(|log| log.from.y < -0.1 && log.to.y > 1.55), "troncos enterrados e à altura da paliçada");
        // As travessas da paliçada ficam atrás dos troncos.
        let rails: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Rail).collect();
        assert_eq!(rails.len(), 4, "duas por vão, dois vãos");
        assert!(rails.iter().all(|rail| rail.from.z < 0.0));
    }

    #[test]
    fn as_varas_tecem_à_frente_e_atras_das_estacas() {
        let style = wattle();
        let fence = build("0 0 2 0", &style, 1);
        assert_eq!(fence.spans.len(), 1, "2 m é um vão só");
        assert!(fence.beams.iter().any(|beam| beam.role == Role::Stake));
        assert_eq!(fence.tubes.len(), style.rod_rows as usize, "uma vara por fila");
        let half = (style.stake.width + style.rod.width) * 0.5 * 0.92;
        for tube in &fence.tubes {
            assert!(tube.path.iter().all(|point| point.z.abs() <= half + 1e-4));
            assert!(tube.path.iter().any(|point| point.z > half * 0.5));
            assert!(tube.path.iter().any(|point| point.z < -half * 0.5), "passa para o outro lado");
            assert_eq!(tube.slot, Slot::Secondary);
            assert!(tube.radius.last() < tube.radius.first(), "afina até à ponta");
        }
        // As duas filas vizinhas estão em lados opostos à mesma estaca.
        let (first, second) = (&fence.tubes[0].path, &fence.tubes[1].path);
        assert!(first[0].z * second[0].z < 0.0);
        // As filas empilham-se de baixo para cima e cobrem quase toda a altura.
        assert!(second[0].y > first[0].y);
        let top_row = fence.tubes.last().unwrap().path[0].y;
        assert!(top_row > style.height * 0.75, "varas sobem até {top_row} m em {}", style.height);
    }

    #[test]
    fn cordas_terminam_dentro_dos_postes_inclinados() {
        let fence = build("0 0 2 0 2 2", &rope(), 42);
        for rope in &fence.ropes {
            for point in [rope.from, rope.to] {
                assert!(fence.beams.iter().filter(|b| b.role == Role::Post).any(|beam| {
                    let t = (point.y - beam.from.y) / (beam.to.y - beam.from.y);
                    point.distance(beam.from.lerp(beam.to, t)) < beam.timber.width.min(beam.timber.depth) * 0.5
                }));
            }
        }
    }

    #[test]
    fn a_corda_tem_flecha_e_nos() {
        let style = rope();
        let fence = build("0 0 2 0", &style, 1);
        let usable = 2.0 - style.post.width.max(style.post.depth);
        let ropes: Vec<&Tube> = fence.tubes.iter().filter(|tube| tube.path.len() > 8).collect();
        assert_eq!(ropes.len(), 2, "duas cordas por vão");
        for tube in &ropes {
            let (start, end) = (tube.path[0], *tube.path.last().unwrap());
            let middle = tube.path[tube.path.len() / 2];
            let sag = (start.y + end.y) * 0.5 - middle.y;
            let expected = style.rope_sag * usable;
            assert!((sag - expected).abs() < 0.01, "flecha {sag} vs {expected}");
            // A corda pende e volta: nenhum ponto desce mais do que o meio.
            let lowest = tube.path.iter().map(|point| point.y).fold(f32::MAX, f32::min);
            assert!((lowest - middle.y).abs() < 0.01);
        }
        assert!(fence.tubes.iter().filter(|tube| tube.path.len() == 5).count() == 4, "um nó em cada ponta");
        assert!(fence.tubes.iter().all(|tube| tube.slot == Slot::Secondary));
    }

    #[test]
    fn a_treliça_cruza_ripas_dos_dois_lados() {
        let fence = kind("lattice", "0 0 3 0", 1);
        let slats: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Slat).collect();
        assert!(slats.len() >= 10, "{}", slats.len());
        assert!(slats.iter().any(|slat| slat.from.z > 0.0) && slats.iter().any(|slat| slat.from.z < 0.0));
        for slat in &slats {
            let run = slat.to.x - slat.from.x;
            let rise = slat.to.y - slat.from.y;
            let angle = (rise / run).atan().abs().to_degrees();
            assert!((angle - 45.0).abs() < 0.5, "{angle}");
            assert!(slat.from.x >= -1e-3 && slat.to.x <= 3.0 + 1e-3, "recortada ao vão");
        }
        // As duas famílias não se cruzam no mesmo plano: uma está à frente da outra.
        let (front, back): (Vec<&Beam>, Vec<&Beam>) = slats.iter().copied().partition(|slat| slat.from.z > 0.0);
        assert!(!front.is_empty() && !back.is_empty());
    }

    #[test]
    fn as_cruzetas_cruzam_o_vao() {
        let fence = kind("crossbuck", "0 0 3 0", 1);
        let braces: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Brace).collect();
        assert_eq!(braces.len(), 2);
        assert!(braces[0].from.y < braces[0].to.y && braces[1].from.y > braces[1].to.y);
        assert!(fence.beams.iter().filter(|beam| beam.role == Role::Rail).count() == 2);
    }

    #[test]
    fn o_numero_de_travessas_pedidas_manda() {
        // Três numa predefinição de duas alturas: três por vão, a do meio à meia altura
        // (encontrado ao vivo: `fence-rails=3` dava duas).
        let spec = FenceSpec { points: "0 0 6 0".into(), rails: Some(3), ..Default::default() };
        let fence = layout(&spec, &resolve(&spec, &pasture_rail()), &FenceFrame::default(), &flat, 7).unwrap();
        let rails: Vec<&Beam> = fence.beams.iter().filter(|beam| beam.role == Role::Rail).collect();
        assert_eq!(fence.spans.len(), 2);
        assert_eq!(rails.len(), 6);
        let mut heights: Vec<f32> = rails.iter().map(|rail| (rail.from.y + rail.to.y) * 0.5).collect();
        heights.sort_by(f32::total_cmp);
        for level in [0.36, 0.57, 0.78] {
            assert!(
                heights.iter().copied().filter(|y| (y - level * 1.22).abs() < 0.08).count() >= 2,
                "nível {level}: {heights:?}"
            );
        }
    }

    #[test]
    fn o_portao_rosse_a_folha_no_gonzo() {
        let style = find(&[], "gate").unwrap();
        let closed = build("0 0 2.6 0", style, 1);
        assert_eq!(closed.posts.len(), 2);
        assert!(closed.posts.iter().all(|post| post.strong));
        assert!(closed.beams.iter().any(|beam| beam.slot == Slot::Iron), "ferragens");
        assert!(closed.beams.iter().any(|beam| beam.role == Role::Brace), "travessa diagonal");
        assert!(!closed.studs.is_empty(), "rebites nas dobradiças");
        // A folha fica dentro do vão, fechada.
        assert!(closed.beams.iter().filter(|beam| beam.role == Role::Board).all(|beam| beam.from.x > 0.0 && beam.from.x < 2.6));

        let mut open_style = style.clone();
        open_style.gate_open_deg = 60.0;
        let line = spec("0 0 2.6 0", false);
        let open = layout(&line, &open_style, &FenceFrame::default(), &flat, 1).unwrap();
        assert!(open.beams.iter().any(|beam| beam.to.z > 0.5), "a folha saiu da linha da cerca");
        // Os gonzos fixos no poste ficam parados, enquanto as tiras das dobradiças rodam com a folha.
        let pintles = |fence: &FenceLayout| {
            fence
                .beams
                .iter()
                .filter(|beam| beam.role == Role::Hardware && (beam.to.y - beam.from.y).abs() > 0.05 && beam.from.x < 0.2)
                .map(|beam| (beam.from, beam.to))
                .collect::<Vec<_>>()
        };
        assert_eq!(pintles(&closed).len(), 2, "dois gonzos fixos no poste");
        assert_eq!(pintles(&closed), pintles(&open));
        let open_straps: Vec<&Beam> = open
            .beams
            .iter()
            .filter(|beam| beam.role == Role::Hardware && (beam.to.z - beam.from.z).abs() > 0.2)
            .collect();
        assert!(open_straps.len() >= 2, "tiras das dobradiças rodam com a folha: {:?}", open_straps);
    }

    #[test]
    fn todas_as_predefinicoes_fazem_geometria() {
        for style in presets() {
            let fence = build("0 0 2.4 0 2.4 2.4", &style, 7);
            assert!(!fence.beams.is_empty() || !fence.tubes.is_empty(), "{}", style.key);
            assert!(fence.max_height().is_finite() && fence.max_height() > 0.5, "{}", style.key);
            for beam in &fence.beams {
                assert!(beam.from.is_finite() && beam.to.is_finite() && beam.across.is_finite(), "{}", style.key);
                assert!(beam.timber.width > 0.0 && beam.timber.depth > 0.0, "{}", style.key);
                assert!(beam.uv_offset.x >= 0.0 && beam.uv_offset.x < 1.0, "{}", style.key);
            }
        }
    }

    #[test]
    fn uma_linha_impossivel_diz_porque() {
        let style = pasture_rail();
        let try_layout = |points: &str, closed: bool| {
            layout(&spec(points, closed), &style, &FenceFrame::default(), &flat, 1).unwrap_err()
        };
        assert_eq!(try_layout("0 0 3", false), LayoutError::Points);
        assert_eq!(try_layout("0 0", false), LayoutError::TooShort, "um ponto só");
        assert_eq!(try_layout("0 0 3 0", true), LayoutError::TooShort, "fechada precisa de três");
        assert_eq!(
            try_layout("0 0 3", false).to_string(),
            "fence-points não é uma lista de pontos"
        );
    }
}
