//! Trepadeiras procedurais 3D que crescem sobre a envoltória de um edifício.
//!
//! # Como funciona
//!
//! 1. **Superfície desdobrada** ([`VineSurface`]): as quatro fachadas (ou o fuste
//!    de um cilindro) viram uma faixa contínua `(s, v)` — `s` corre o perímetro
//!    (periódico, sem costura nos cantos) e `v` sobe pela parede e continua,
//!    desdobrado, pelo sofito do beiral, pela testeira e pela água do telhado
//!    (ou pelo topo de um terraço / cone). Os vãos (portas e janelas) são
//!    retângulos-obstáculo nessa faixa.
//! 2. **Colonização de espaço** ([`VineSkeleton`]): pontos de atração espalhados
//!    pela faixa (manchas de ruído, mais densos a emoldurar vãos e cantos, nunca
//!    dentro do vidro) puxam os caules desde raízes escolhidas junto aos cantos e
//!    ombreiras. Cada passo soma atração + fototropismo + inércia + deriva e é
//!    projetado para fora dos vãos (o caule *desliza* pelo aro em vez de o
//!    atravessar). O esqueleto é calculado uma vez em maturidade total; cada nó
//!    guarda o seu instante de nascimento (comprimento de caminho desde a raiz),
//!    por isso `growth` só **revela** um prefixo da árvore: crescer nunca
//!    reembaralha folhas nem caules (sem *popping*).
//! 3. **Malhas**: espessura pelo modelo de tubos de da Vinci (o tronco engrossa
//!    à medida que a copa cresce), cadeias decompostas pelo ramo mais pesado,
//!    mapeadas para 3D com pontos de quebra nos cantos (arco que abraça a
//!    aresta) e nas dobras do beiral. Folhas, cachos, espinhos e cortinas
//!    pendentes são determinísticos por nó.
//!
//! Puro e determinístico: dado o mesmo `BuildingEnvelope`, `VineStyle`, `growth`
//! (`0..1`), estação e `seed`, produz sempre a mesma geometria — testável sem GPU.

use std::f32::consts::TAU;

use bevy::prelude::*;

use crate::anatomy::{BuildingEnvelope, EnvelopeShape, WallFace};
use crate::geo::{Rng, SurfaceMesh, apply_char, lerp_rgb};
use crate::specs::{RoofKind, VineStyle};
use crate::state::SeasonTint;

/// Parâmetros visuais das trepadeiras geradas.
#[derive(Clone, Copy, Debug)]
pub struct VineParams {
    pub style: VineStyle,
    /// Cobertura contínua (`0.0` sem trepadeiras .. `1.0` totalmente tomado).
    pub growth: f32,
    /// Densidade relativa da predefinição (`0.4..1.6`).
    pub density: f32,
    pub season: SeasonTint,
    /// Nível de carbonização (`0..1`).
    pub char_level: f32,
    /// Integridade do telhado (`1` intacto .. `0` arrancado): em ruínas as
    /// trepadeiras param no bordo rasgado e pendem dele.
    pub roof_integrity: f32,
}

/// Par de malhas (caules lenhosos + folhagem estilizada) de um edifício.
#[derive(Clone, Debug, Default)]
pub struct VineMeshSet {
    pub stems: SurfaceMesh,
    pub foliage: SurfaceMesh,
}

impl VineMeshSet {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stems.is_empty() && self.foliage.is_empty()
    }
}

/// Constrói as malhas 3D de trepadeiras em espaço local do edifício.
///
/// Atalho que cresce o esqueleto a cada chamada; o plugin guarda o
/// [`VineSkeleton`] e chama [`build_vine_meshes_from`] para só revelar.
#[must_use]
pub fn build_vine_meshes(
    envelope: &BuildingEnvelope,
    params: VineParams,
    seed: u64,
) -> VineMeshSet {
    if params.growth.clamp(0.0, 1.0) < 0.02 {
        return VineMeshSet::default();
    }
    let skeleton = VineSkeleton::grow(envelope, params.style, params.density, seed);
    build_vine_meshes_from(&skeleton, params)
}

// ---------------------------------------------------------------------------
// Genes por estilo
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeafShape {
    /// Folha de hera em três lóbulos.
    Lobed,
    /// Losango talhado.
    Diamond,
    /// Folíolo estreito (glicínia, silva).
    Lanceolate,
    /// Tufo de musgo (três lâminas curtas em leque).
    Tuft,
}

#[derive(Clone, Copy, Debug)]
struct Genes {
    /// Puxão para cima (fototropismo); baixo espalha para os lados.
    tropism: f32,
    /// Peso da direção anterior (caules longos e direitos vs. ziguezague).
    inertia: f32,
    /// Deriva angular aleatória por passo (rad).
    wander: f32,
    /// Raio de influência dos pontos de atração (m).
    influence: f32,
    /// Escala da densidade de pontos de atração.
    coverage: f32,
    /// Comprimento do tronco inicial sem atração (m).
    trunk: f32,
    tip_radius: f32,
    max_radius: f32,
    leaves_per_node: f32,
    leaf_len: f32,
    leaf_shape: LeafShape,
    drape_prob: f32,
    drape_len: f32,
    thorns: bool,
}

fn genes(style: VineStyle) -> Genes {
    match style {
        VineStyle::Ivy => Genes {
            tropism: 0.42,
            inertia: 0.40,
            wander: 0.32,
            influence: 0.72,
            coverage: 1.0,
            trunk: 0.55,
            tip_radius: 0.0045,
            max_radius: 0.048,
            leaves_per_node: 2.0,
            leaf_len: 0.21,
            leaf_shape: LeafShape::Lobed,
            drape_prob: 0.16,
            drape_len: 0.65,
            thorns: false,
        },
        VineStyle::MossVine => Genes {
            tropism: 0.10,
            inertia: 0.25,
            wander: 0.45,
            influence: 0.62,
            coverage: 0.85,
            trunk: 0.30,
            tip_radius: 0.0040,
            max_radius: 0.030,
            leaves_per_node: 1.6,
            leaf_len: 0.13,
            leaf_shape: LeafShape::Tuft,
            drape_prob: 0.55,
            drape_len: 0.95,
            thorns: false,
        },
        VineStyle::Wisteria => Genes {
            tropism: 0.55,
            inertia: 0.55,
            wander: 0.22,
            influence: 0.85,
            coverage: 0.85,
            trunk: 0.95,
            tip_radius: 0.0055,
            max_radius: 0.068,
            leaves_per_node: 1.3,
            leaf_len: 0.20,
            leaf_shape: LeafShape::Lanceolate,
            drape_prob: 0.12,
            drape_len: 0.55,
            thorns: false,
        },
        VineStyle::Thorn => Genes {
            tropism: 0.18,
            inertia: 0.48,
            wander: 0.40,
            influence: 0.80,
            coverage: 0.75,
            trunk: 0.40,
            tip_radius: 0.0050,
            max_radius: 0.036,
            leaves_per_node: 0.9,
            leaf_len: 0.13,
            leaf_shape: LeafShape::Lanceolate,
            drape_prob: 0.10,
            drape_len: 0.50,
            thorns: true,
        },
        VineStyle::Withered => Genes {
            tropism: 0.35,
            inertia: 0.30,
            wander: 0.50,
            influence: 0.70,
            coverage: 0.65,
            trunk: 0.50,
            tip_radius: 0.0045,
            max_radius: 0.040,
            leaves_per_node: 0.45,
            leaf_len: 0.12,
            leaf_shape: LeafShape::Diamond,
            drape_prob: 0.14,
            drape_len: 0.60,
            thorns: false,
        },
    }
}

// ---------------------------------------------------------------------------
// Superfície desdobrada
// ---------------------------------------------------------------------------

/// Largura do sofito (igual ao beiral de [`BuildingEnvelope::roof_point`]).
const SOFFIT: f32 = 0.22;
/// Altura da testeira do beiral.
const FASCIA: f32 = 0.12;
/// Profundidade máxima que a trepadeira avança sobre um terraço plano.
const LIP: f32 = 0.55;
/// Ordem das fachadas ao percorrer o perímetro no sentido `+tangent`.
const RING: [WallFace; 4] = [
    WallFace::Front,
    WallFace::Right,
    WallFace::Back,
    WallFace::Left,
];

/// Zona da superfície em que um ponto `(s, v)` cai.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VineRegion {
    Wall,
    /// Face inferior do beiral.
    Soffit,
    /// Testeira (bordo vertical do beiral).
    Fascia,
    /// Água do telhado ou cone.
    Slope,
    /// Topo de um terraço / parapeito plano.
    Lip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ext {
    None,
    Eave { hip: bool },
    Lip,
    Cone,
}

#[derive(Clone, Copy, Debug)]
struct StripRect {
    s_center: f32,
    half_w: f32,
    v0: f32,
    v1: f32,
    is_door: bool,
}

/// Faixa contínua `(s, v)` que desdobra fachadas, beirais e telhado.
#[derive(Clone, Debug)]
pub struct VineSurface {
    env: BuildingEnvelope,
    perimeter: f32,
    radius: f32,
    starts: [f32; 4],
    rects: Vec<StripRect>,
    v_max: f32,
}

#[inline]
fn wrap_delta(d: f32, period: f32) -> f32 {
    d - period * (d / period).round()
}

fn push_dedup(out_p: &mut Vec<Vec3>, out_r: &mut Vec<f32>, p: Vec3, r: f32) {
    if let Some(last) = out_p.last()
        && last.distance_squared(p) < 4e-6
    {
        return;
    }
    out_p.push(p);
    out_r.push(r);
}

impl VineSurface {
    #[must_use]
    pub fn new(env: &BuildingEnvelope) -> Self {
        let env = env.clone();
        let radius = env.cylinder_radius();
        let mut starts = [0.0; 4];
        let perimeter = if env.shape == EnvelopeShape::Cylinder {
            TAU * radius
        } else {
            let mut acc = 0.0;
            for (i, face) in RING.iter().enumerate() {
                starts[i] = acc;
                acc += 2.0 * env.face_half_span(*face);
            }
            acc
        };
        let mut surf = Self {
            env,
            perimeter: perimeter.max(0.5),
            radius,
            starts,
            rects: Vec::new(),
            v_max: 0.0,
        };
        let rects: Vec<StripRect> = surf
            .env
            .openings
            .iter()
            .filter(|o| o.width > 0.05 && o.height > 0.05)
            .map(|o| StripRect {
                s_center: surf.face_u_to_s(o.face, o.u_center),
                half_w: o.width * 0.5,
                v0: o.y_bottom,
                v1: o.y_bottom + o.height,
                is_door: o.is_door,
            })
            .collect();
        surf.rects = rects;
        let mut v_max = 0.0_f32;
        let samples = 64;
        for i in 0..samples {
            let s = surf.perimeter * (i as f32 + 0.5) / samples as f32;
            v_max = v_max.max(surf.top(s));
        }
        surf.v_max = v_max.max(0.3);
        surf
    }

    #[must_use]
    pub fn perimeter(&self) -> f32 {
        self.perimeter
    }

    #[must_use]
    pub fn envelope(&self) -> &BuildingEnvelope {
        &self.env
    }

    fn face_u_to_s(&self, face: WallFace, u: f32) -> f32 {
        if self.env.shape == EnvelopeShape::Cylinder {
            // Front: normal +Z (theta = pi/2) e tangente +X ⇒ u cresce com theta a descer.
            let n = face.normal();
            let theta = n.z.atan2(n.x) - u / self.radius.max(0.1);
            return (theta * self.radius).rem_euclid(self.perimeter);
        }
        let idx = RING.iter().position(|f| *f == face).unwrap_or(0);
        (self.starts[idx] + self.env.face_half_span(face) + u).rem_euclid(self.perimeter)
    }

    /// Índice no anel, fachada e coordenada `u` da fachada num `s` (só `Box`).
    fn face_at(&self, s: f32) -> (usize, WallFace, f32) {
        let s = s.rem_euclid(self.perimeter);
        for i in (0..4).rev() {
            if s >= self.starts[i] {
                let face = RING[i];
                let half = self.env.face_half_span(face);
                return (i, face, s - self.starts[i] - half);
            }
        }
        (0, RING[0], s - self.env.face_half_span(RING[0]))
    }

    fn ext_at(&self, s: f32) -> Ext {
        let env = &self.env;
        if env.shape == EnvelopeShape::Cylinder {
            return match env.roof_kind {
                RoofKind::Flat => Ext::Lip,
                _ if env.roof_height > 0.2 => Ext::Cone,
                _ => Ext::None,
            };
        }
        match env.roof_kind {
            RoofKind::Gable if env.roof_height > 0.2 => {
                let (_, face, _) = self.face_at(s);
                if matches!(face, WallFace::Left | WallFace::Right) {
                    Ext::Eave { hip: false }
                } else {
                    Ext::None
                }
            }
            RoofKind::Hip if env.roof_height > 0.2 => Ext::Eave { hip: true },
            RoofKind::Flat => Ext::Lip,
            _ => Ext::None,
        }
    }

    /// Topo da porção de parede em `s` (onde começa o beiral / terraço).
    #[must_use]
    pub fn wall_top(&self, s: f32) -> f32 {
        let env = &self.env;
        match self.ext_at(s) {
            Ext::Eave { .. } => (env.wall_height - FASCIA).max(0.2),
            Ext::Lip | Ext::Cone => env.wall_height,
            Ext::None => {
                if env.shape == EnvelopeShape::Cylinder {
                    env.wall_height - 0.05
                } else {
                    let (_, face, u) = self.face_at(s);
                    (env.wall_top_at(face, u) - 0.05).max(0.2)
                }
            }
        }
    }

    fn slope_len(&self, s: f32) -> f32 {
        let env = &self.env;
        let run = if env.shape == EnvelopeShape::Cylinder {
            self.radius
        } else {
            let (_, face, _) = self.face_at(s);
            env.face_depth(face) + SOFFIT
        };
        (run * run + env.roof_height * env.roof_height)
            .sqrt()
            .max(0.2)
    }

    fn lip_depth(&self, s: f32) -> f32 {
        if self.env.shape == EnvelopeShape::Cylinder {
            (self.radius * 0.6).min(LIP)
        } else {
            let (_, face, _) = self.face_at(s);
            (self.env.face_depth(face) * 0.8).min(LIP)
        }
    }

    /// Cota máxima de `v` (parede + extensão desdobrada) em `s`.
    #[must_use]
    pub fn top(&self, s: f32) -> f32 {
        let wt = self.wall_top(s);
        wt + match self.ext_at(s) {
            Ext::None => 0.0,
            Ext::Eave { hip } => {
                SOFFIT + FASCIA + self.slope_len(s) * if hip { 0.78 } else { 0.92 }
            }
            Ext::Lip => self.lip_depth(s),
            Ext::Cone => self.slope_len(s) * 0.85,
        }
    }

    /// Zona de `(s, v)` e, nas águas, a fração `t` da subida (`0` beiral .. `1` cumeeira).
    #[must_use]
    pub fn region(&self, s: f32, v: f32) -> (VineRegion, f32) {
        let wt = self.wall_top(s);
        if v <= wt {
            return (VineRegion::Wall, 0.0);
        }
        let r = v - wt;
        match self.ext_at(s) {
            Ext::None => (VineRegion::Wall, 0.0),
            Ext::Lip => (VineRegion::Lip, 0.0),
            Ext::Cone => (VineRegion::Slope, r / self.slope_len(s)),
            Ext::Eave { .. } => {
                if r < SOFFIT {
                    (VineRegion::Soffit, 0.0)
                } else if r < SOFFIT + FASCIA {
                    (VineRegion::Fascia, 0.0)
                } else {
                    (VineRegion::Slope, (r - SOFFIT - FASCIA) / self.slope_len(s))
                }
            }
        }
    }

    /// Ponto 3D local e normal exterior de `(s, v)` afastado `outset` da superfície.
    #[must_use]
    pub fn map(&self, s: f32, v: f32, outset: f32) -> (Vec3, Vec3) {
        let env = &self.env;
        let wt = self.wall_top(s);
        let ext = self.ext_at(s);
        let r = (v - wt).max(0.0);
        if env.shape == EnvelopeShape::Cylinder {
            let theta = s.rem_euclid(self.perimeter) / self.radius;
            let (st, ct) = theta.sin_cos();
            if v <= wt || ext == Ext::None {
                return env.cylinder_point(theta, v, outset);
            }
            if ext == Ext::Lip {
                let r = r.min(self.radius * 0.8);
                let k_x = (env.half_x - r).max(0.05);
                let k_z = (env.half_z - r).max(0.05);
                return (
                    Vec3::new(ct * k_x, env.base_y + env.wall_height + outset, st * k_z),
                    Vec3::Y,
                );
            }
            let t = (r / self.slope_len(s)).clamp(0.0, 0.98);
            let n = Vec3::new(ct * env.roof_height, self.radius, st * env.roof_height)
                .normalize_or_zero();
            let p = Vec3::new(
                ct * env.half_x * (1.0 - t),
                env.base_y + env.wall_height + env.roof_height * t,
                st * env.half_z * (1.0 - t),
            );
            return (p + n * outset, n);
        }

        let (_, face, u) = self.face_at(s);
        let n = face.normal();
        if v <= wt {
            return (env.wall_point(face, u, v, outset), n);
        }
        match ext {
            Ext::Lip => {
                let r = r.min(env.face_depth(face) - 0.05);
                (env.wall_point(face, u, wt, -r) + Vec3::Y * outset, Vec3::Y)
            }
            Ext::Eave { hip } => {
                if r < SOFFIT {
                    (
                        env.wall_point(face, u, wt, r) - Vec3::Y * outset,
                        Vec3::NEG_Y,
                    )
                } else if r < SOFFIT + FASCIA {
                    (
                        env.wall_point(face, u, wt + (r - SOFFIT), SOFFIT + outset),
                        n,
                    )
                } else {
                    let t = ((r - SOFFIT - FASCIA) / self.slope_len(s)).clamp(0.0, 0.98);
                    let run = env.face_depth(face) + SOFFIT;
                    let half = env.face_half_span(face).max(0.1);
                    let k = 1.0 - t;
                    let along = if hip {
                        u * k * (half + SOFFIT) / half
                    } else {
                        u
                    };
                    let p = n * (run * k)
                        + face.tangent() * along
                        + Vec3::Y * (env.base_y + env.wall_height + env.roof_height * t);
                    let rn = (n * env.roof_height + Vec3::Y * run).normalize_or_zero();
                    (p + rn * outset, rn)
                }
            }
            Ext::None | Ext::Cone => (env.wall_point(face, u, v, outset), n),
        }
    }

    /// Base ortonormal `(ao longo de s, ao longo de v, normal)` em `(s, v)`.
    fn frame(&self, s: f32, v: f32) -> (Vec3, Vec3, Vec3) {
        let (p, n) = self.map(s, v, 0.0);
        let e = 0.03;
        let ps = self.map(s + e, v, 0.0).0;
        let mut ts = (ps - p).normalize_or_zero();
        if ts.length_squared() < 0.5 {
            ts = n.cross(Vec3::Y).normalize_or_zero();
        }
        let ts = (ts - n * ts.dot(n)).normalize_or_zero();
        let tv = n.cross(ts).normalize_or_zero();
        let pv = self.map(s, v + e, 0.0).0;
        let tv = if tv.dot(pv - p) < 0.0 { -tv } else { tv };
        (ts, tv, n)
    }

    /// Distância (com sinal: negativa dentro) ao vão mais próximo e o índice dele.
    fn opening_sdf(&self, s: f32, v: f32) -> (f32, Option<usize>) {
        let mut best = f32::INFINITY;
        let mut idx = None;
        for (i, r) in self.rects.iter().enumerate() {
            let dx = wrap_delta(s - r.s_center, self.perimeter).abs() - r.half_w;
            let cy = (r.v0 + r.v1) * 0.5;
            let dy = (v - cy).abs() - (r.v1 - r.v0) * 0.5;
            let outside = Vec2::new(dx.max(0.0), dy.max(0.0)).length();
            let inside = dx.max(dy).min(0.0);
            let d = outside + inside;
            if d < best {
                best = d;
                idx = Some(i);
            }
        }
        (best, idx)
    }

    /// `true` se `(s, v)` cai num vão alargado por `margin`.
    #[must_use]
    pub fn in_opening(&self, s: f32, v: f32, margin: f32) -> bool {
        self.opening_sdf(s, v).0 < margin
    }

    /// Empurra `p` para fora de qualquer vão (margem `m`) pelo bordo mais próximo:
    /// o caule desliza pelo aro em vez de atravessar o vidro.
    fn push_out_of_openings(&self, mut p: Vec2, m: f32) -> Vec2 {
        for _ in 0..3 {
            let mut moved = false;
            for r in &self.rects {
                let ds = wrap_delta(p.x - r.s_center, self.perimeter);
                let hw = r.half_w + m;
                let v0 = r.v0 - m;
                let v1 = r.v1 + m;
                if ds.abs() >= hw || p.y <= v0 || p.y >= v1 {
                    continue;
                }
                let to_left = ds + hw;
                let to_right = hw - ds;
                let to_top = v1 - p.y;
                let to_bottom = if r.is_door || v0 < 0.08 {
                    f32::INFINITY
                } else {
                    p.y - v0
                };
                let min = to_left.min(to_right).min(to_top).min(to_bottom);
                if min == to_left {
                    p.x -= to_left + 1e-3;
                } else if min == to_right {
                    p.x += to_right + 1e-3;
                } else if min == to_top {
                    p.y = v1 + 1e-3;
                } else {
                    p.y = v0 - 1e-3;
                }
                moved = true;
            }
            if !moved {
                break;
            }
        }
        p.x = p.x.rem_euclid(self.perimeter);
        p
    }

    fn corner_s(&self) -> &[f32] {
        if self.env.shape == EnvelopeShape::Cylinder {
            &[]
        } else {
            &self.starts
        }
    }

    fn corner_distance(&self, s: f32) -> f32 {
        self.corner_s()
            .iter()
            .map(|c| wrap_delta(s - c, self.perimeter).abs())
            .fold(f32::INFINITY, f32::min)
    }

    /// Mapeia uma polilinha da faixa (já desenrolada em `s`) para 3D, metendo
    /// pontos de quebra nos cantos (arco que abraça a aresta), nas dobras do
    /// beiral/terraço e subdividindo o cilindro — a corda nunca corta a parede.
    fn polyline_3d(&self, pts: &[Vec2], radii: &[f32], gap: f32) -> (Vec<Vec3>, Vec<f32>) {
        let mut out_p: Vec<Vec3> = Vec::with_capacity(pts.len() * 2);
        let mut out_r: Vec<f32> = Vec::with_capacity(pts.len() * 2);
        if pts.is_empty() {
            return (out_p, out_r);
        }
        let first = self.map(pts[0].x, pts[0].y, radii[0] + gap).0;
        push_dedup(&mut out_p, &mut out_r, first, radii[0]);
        let corners = self.corner_s();
        let cyl = self.env.shape == EnvelopeShape::Cylinder;
        let mut cuts: Vec<(f32, u8)> = Vec::new();
        for i in 1..pts.len() {
            let a = pts[i - 1];
            let b = pts[i];
            let (ra, rb) = (radii[i - 1], radii[i]);
            cuts.clear();
            // Cantos (s = start + k·P).
            if !corners.is_empty() && (b.x - a.x).abs() > 1e-6 {
                let (lo, hi) = if a.x < b.x { (a.x, b.x) } else { (b.x, a.x) };
                for &c0 in corners {
                    let mut c = c0 + self.perimeter * ((lo - c0) / self.perimeter).floor();
                    while c <= hi {
                        if c > lo && c < hi {
                            cuts.push(((c - a.x) / (b.x - a.x), 1));
                        }
                        c += self.perimeter;
                    }
                }
            }
            // Dobras em v (parede → sofito → testeira → água; parede → terraço).
            let mid_s = (a.x + b.x) * 0.5;
            let wt = self.wall_top(mid_s);
            let mut folds = [wt, f32::NAN, f32::NAN];
            if let Ext::Eave { .. } = self.ext_at(mid_s) {
                folds[1] = wt + SOFFIT;
                folds[2] = wt + SOFFIT + FASCIA;
            }
            for f in folds {
                if f.is_finite() && (a.y - f) * (b.y - f) < 0.0 {
                    cuts.push(((f - a.y) / (b.y - a.y), 2));
                }
            }
            // Subdivide o cilindro (a corda cortaria o fuste) e trechos longos.
            let seg = (b - a).length();
            let max_step = if cyl {
                0.12 * self.radius.max(0.4)
            } else {
                0.6
            };
            let n_sub = (seg / max_step).ceil() as usize;
            for k in 1..n_sub {
                cuts.push((k as f32 / n_sub as f32, 0));
            }
            cuts.sort_by(|x, y| x.0.total_cmp(&y.0));
            for &(t, kind) in &cuts {
                let q = a.lerp(b, t);
                let r = ra + (rb - ra) * t;
                let o = r + gap;
                let eps = 2e-3;
                if kind == 0 {
                    push_dedup(&mut out_p, &mut out_r, self.map(q.x, q.y, o).0, r);
                    continue;
                }
                let (qa, qb) = if kind == 1 {
                    (Vec2::new(q.x - eps, q.y), Vec2::new(q.x + eps, q.y))
                } else {
                    (Vec2::new(q.x, q.y - eps), Vec2::new(q.x, q.y + eps))
                };
                // Respeita o sentido de percurso.
                let (qa, qb) = if (kind == 1 && b.x < a.x) || (kind == 2 && b.y < a.y) {
                    (qb, qa)
                } else {
                    (qa, qb)
                };
                let (pa, na) = self.map(qa.x, qa.y, o);
                let (pb, nb) = self.map(qb.x, qb.y, o);
                let cos = na.dot(nb);
                if cos >= 0.95 {
                    push_dedup(&mut out_p, &mut out_r, pa, r);
                    push_dedup(&mut out_p, &mut out_r, pb, r);
                    continue;
                }
                let (edge, _) = self.map(q.x, q.y, 0.0);
                // Côncava (parede → sofito): o lado B sobe ao longo da normal de A.
                // Aí o caule passa no cruzamento dos dois afastamentos; numa aresta
                // convexa abraça-a num arco.
                let far = qb + (qb - qa).normalize_or_zero() * 0.03;
                let concave = (self.map(far.x, far.y, 0.0).0 - edge).dot(na) > 1e-3;
                if concave {
                    let corner = edge + (na + nb) * (o / (1.0 + cos).max(0.2));
                    push_dedup(&mut out_p, &mut out_r, corner, r);
                } else {
                    let mid = (na + nb).normalize_or_zero();
                    push_dedup(&mut out_p, &mut out_r, pa, r);
                    push_dedup(&mut out_p, &mut out_r, edge + mid * o, r);
                    push_dedup(&mut out_p, &mut out_r, pb, r);
                }
            }
            push_dedup(&mut out_p, &mut out_r, self.map(b.x, b.y, rb + gap).0, rb);
        }
        (out_p, out_r)
    }
}

// ---------------------------------------------------------------------------
// Grelha espacial periódica em s
// ---------------------------------------------------------------------------

struct Grid {
    nx: usize,
    ny: usize,
    cell_x: f32,
    cell_y: f32,
    cells: Vec<Vec<u32>>,
}

impl Grid {
    fn new(period: f32, height: f32, cell: f32) -> Self {
        let nx = ((period / cell).floor() as usize).max(1);
        let ny = ((height / cell).ceil() as usize).max(1);
        Self {
            nx,
            ny,
            cell_x: period / nx as f32,
            cell_y: cell,
            cells: vec![Vec::new(); nx * ny],
        }
    }

    fn coords(&self, p: Vec2) -> (i32, i32) {
        let ix = ((p.x / self.cell_x).floor() as i32).rem_euclid(self.nx as i32);
        let iy = ((p.y / self.cell_y).floor() as i32).clamp(0, self.ny as i32 - 1);
        (ix, iy)
    }

    fn insert(&mut self, p: Vec2, id: u32) {
        let (ix, iy) = self.coords(p);
        self.cells[iy as usize * self.nx + ix as usize].push(id);
    }

    fn for_near(&self, p: Vec2, r: f32, mut f: impl FnMut(u32)) {
        let (ix, iy) = self.coords(p);
        let kx = (r / self.cell_x).ceil() as i32;
        let ky = (r / self.cell_y).ceil() as i32;
        let full = 2 * kx + 1 >= self.nx as i32;
        let (x0, x1) = if full {
            (0, self.nx as i32 - 1)
        } else {
            (ix - kx, ix + kx)
        };
        for y in (iy - ky).max(0)..=(iy + ky).min(self.ny as i32 - 1) {
            for x in x0..=x1 {
                let cx = x.rem_euclid(self.nx as i32);
                for &id in &self.cells[y as usize * self.nx + cx as usize] {
                    f(id);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Ruído de valor periódico (manchas naturais de cobertura)
// ---------------------------------------------------------------------------

fn hash01(x: i32, y: i32, seed: u64) -> f32 {
    let mut r = Rng::new(
        seed ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F),
    );
    r.next_f32()
}

fn value_noise(s: f32, v: f32, period_cells: i32, seed: u64) -> f32 {
    let x0 = s.floor();
    let y0 = v.floor();
    let fx = s - x0;
    let fy = v - y0;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let xi = x0 as i32;
    let yi = y0 as i32;
    let wrap = |x: i32| x.rem_euclid(period_cells.max(1));
    let a = hash01(wrap(xi), yi, seed);
    let b = hash01(wrap(xi + 1), yi, seed);
    let c = hash01(wrap(xi), yi + 1, seed);
    let d = hash01(wrap(xi + 1), yi + 1, seed);
    let top = a + (b - a) * sx;
    let bot = c + (d - c) * sx;
    top + (bot - top) * sy
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ---------------------------------------------------------------------------
// Esqueleto (colonização de espaço)
// ---------------------------------------------------------------------------

const NO_PARENT: u32 = u32::MAX;
const STEP: f32 = 0.15;
const KILL: f32 = 0.25;
const MAX_NODES: usize = 2600;
const MAX_ITERS: usize = 260;

/// Nó do esqueleto na faixa desdobrada.
#[derive(Clone, Copy, Debug)]
pub struct VineNode {
    /// `(s, v)` na faixa (`s` em `[0, perimeter)`).
    pub pos: Vec2,
    pub parent: u32,
    /// Instante de nascimento normalizado (`0` raiz mais precoce .. `1` último nó).
    pub birth: f32,
    pub root: u16,
}

/// Árvore de trepadeira crescida até à maturidade sobre um edifício.
#[derive(Clone, Debug)]
pub struct VineSkeleton {
    surface: VineSurface,
    style: VineStyle,
    density: f32,
    seed: u64,
    nodes: Vec<VineNode>,
}

struct Work {
    pos: Vec2,
    parent: u32,
    dir: Vec2,
    path: f32,
    root: u16,
    children: u8,
}

impl VineSkeleton {
    /// `true` se este esqueleto foi crescido com exatamente estes parâmetros
    /// (o plugin reaproveita-o enquanto `growth`/estação/fogo mudam).
    #[must_use]
    pub fn matches(
        &self,
        envelope: &BuildingEnvelope,
        style: VineStyle,
        density: f32,
        seed: u64,
    ) -> bool {
        self.style == style
            && self.seed == seed
            && (self.density - density).abs() < 1e-4
            && self.surface.env == *envelope
    }

    #[must_use]
    pub fn nodes(&self) -> &[VineNode] {
        &self.nodes
    }

    #[must_use]
    pub fn surface(&self) -> &VineSurface {
        &self.surface
    }

    /// Cresce o esqueleto completo por colonização de espaço.
    #[must_use]
    pub fn grow(envelope: &BuildingEnvelope, style: VineStyle, density: f32, seed: u64) -> Self {
        let surface = VineSurface::new(envelope);
        let g = genes(style);
        let density_c = density.clamp(0.35, 1.8);
        let mut rng = Rng::new(seed ^ 0x5649_4E45);
        let per = surface.perimeter;
        let v_max = surface.v_max;
        let noise_seed = rng.next_u64();
        let noise_cells = ((per * 0.75).round() as i32).max(1);
        let is_box = surface.env.shape == EnvelopeShape::Box;

        // Preferência por fachada (umas paredes mais tomadas do que outras).
        let face_pref: [f32; 4] = std::array::from_fn(|_| rng.range(0.55, 1.25));

        // --- Pontos de atração ------------------------------------------------
        let spacing = 0.24 / density_c.sqrt();
        let nx = ((per / spacing).ceil() as usize).max(1);
        let ny = ((v_max / spacing).ceil() as usize).max(1);
        let sx = per / nx as f32;
        let mut attractors: Vec<Vec2> = Vec::with_capacity(nx * ny / 2);
        for j in 0..ny {
            for i in 0..nx {
                let s = (i as f32 + rng.next_f32()) * sx;
                let v = (j as f32 + rng.next_f32()) * spacing;
                let roll = rng.next_f32();
                if v < 0.08 || v > surface.top(s) - 0.04 {
                    continue;
                }
                // Nenhum ponto no vidro; mais pontos à volta do aro (emoldurar).
                let (d, _) = surface.opening_sdf(s, v);
                if d < 0.05 {
                    continue;
                }
                let (region, _) = surface.region(s, v);
                let patch = smoothstep(
                    0.25,
                    0.70,
                    value_noise(s * 0.75, v * 0.75, noise_cells, noise_seed),
                );
                let mut w = 0.18 + 0.82 * patch;
                w *= 1.0 - 0.32 * (v / v_max).clamp(0.0, 1.0);
                if is_box {
                    w *= face_pref[surface.face_at(s).0];
                }
                w *= match region {
                    VineRegion::Wall => 1.0,
                    VineRegion::Soffit => 0.30,
                    VineRegion::Fascia => 0.70,
                    VineRegion::Slope => 0.55,
                    VineRegion::Lip => 0.70,
                };
                if d < 0.45 {
                    w *= 1.0 + 0.95 * (1.0 - d / 0.45);
                }
                // Cantos: a hera adora arestas abrigadas.
                let dc = surface.corner_distance(s);
                if dc < 0.5 {
                    w *= 1.0 + 0.5 * (1.0 - dc / 0.5);
                }
                if roll < (w * g.coverage).min(1.0) {
                    attractors.push(Vec2::new(s, v));
                }
            }
        }

        // --- Raízes: cantos e ombreiras, nunca à frente de uma porta ----------
        let total_roots = (((per / 2.6) * density_c).round() as usize).clamp(2, 16);
        let samples = ((per / 0.15).ceil() as usize).max(8);
        let mut cand: Vec<(f32, f32)> = Vec::with_capacity(samples);
        for i in 0..samples {
            let s = (i as f32 + 0.5) * per / samples as f32;
            let mut w = 0.35 + rng.next_f32() * 0.4;
            if surface.in_opening(s, 0.05, 0.06) {
                continue;
            }
            let (d, idx) = surface.opening_sdf(s, 0.5);
            if let Some(idx) = idx
                && d < 0.7
            {
                w *= if surface.rects[idx].is_door { 2.4 } else { 1.5 };
            }
            if surface.corner_distance(s) < 0.6 {
                w *= 2.2;
            }
            if is_box {
                w *= face_pref[surface.face_at(s).0];
            }
            cand.push((s, w));
        }
        let min_gap = (per / (total_roots as f32 * 1.7)).clamp(0.45, 2.2);
        let mut roots: Vec<f32> = Vec::with_capacity(total_roots);
        for _ in 0..total_roots {
            let free = |s: f32, roots: &[f32]| {
                roots
                    .iter()
                    .all(|r| wrap_delta(s - r, per).abs() >= min_gap)
            };
            let sum: f32 = cand
                .iter()
                .filter(|(s, _)| free(*s, &roots))
                .map(|(_, w)| *w)
                .sum();
            if sum <= 0.0 {
                break;
            }
            let mut pick = rng.next_f32() * sum;
            let mut chosen = None;
            for (s, w) in &cand {
                if !free(*s, &roots) {
                    continue;
                }
                pick -= w;
                if pick <= 0.0 {
                    chosen = Some(*s);
                    break;
                }
            }
            match chosen {
                Some(s) => roots.push(s),
                None => break,
            }
        }
        if roots.is_empty() {
            roots.push(rng.next_f32() * per);
        }

        // --- Crescimento ------------------------------------------------------
        let infl = g.influence;
        let grid_h = v_max + 0.5;
        let mut att_grid = Grid::new(per, grid_h, infl.max(0.3));
        for (i, a) in attractors.iter().enumerate() {
            att_grid.insert(*a, i as u32);
        }
        let att_grid = att_grid;
        let mut alive = vec![true; attractors.len()];
        let mut nearest = vec![NO_PARENT; attractors.len()];
        let mut nearest_d = vec![f32::INFINITY; attractors.len()];
        let mut node_grid = Grid::new(per, grid_h, (STEP * 2.0).max(0.2));
        let mut work: Vec<Work> = Vec::with_capacity(2048);

        let dist = |a: Vec2, b: Vec2| Vec2::new(wrap_delta(b.x - a.x, per), b.y - a.y);

        let add_node = |work: &mut Vec<Work>,
                        node_grid: &mut Grid,
                        alive: &mut [bool],
                        nearest: &mut [u32],
                        nearest_d: &mut [f32],
                        w: Work| {
            let id = work.len() as u32;
            let p = w.pos;
            node_grid.insert(p, id);
            att_grid.for_near(p, infl, |a| {
                let ai = a as usize;
                if !alive[ai] {
                    return;
                }
                let d = dist(p, attractors[ai]).length();
                if d < KILL {
                    alive[ai] = false;
                } else if d < infl && d < nearest_d[ai] {
                    nearest_d[ai] = d;
                    nearest[ai] = id;
                }
            });
            work.push(w);
        };

        let mut root_rate: Vec<f32> = Vec::with_capacity(roots.len());
        let mut root_delay: Vec<f32> = Vec::with_capacity(roots.len());
        let mut root_trunk: Vec<f32> = Vec::with_capacity(roots.len());
        for (ri, &s) in roots.iter().enumerate() {
            root_rate.push(rng.range(0.80, 1.25));
            root_delay.push(rng.next_f32());
            root_trunk.push(g.trunk * rng.range(0.7, 1.4));
            let lean = rng.signed() * 0.35;
            add_node(
                &mut work,
                &mut node_grid,
                &mut alive,
                &mut nearest,
                &mut nearest_d,
                Work {
                    pos: Vec2::new(s, 0.03),
                    parent: NO_PARENT,
                    dir: Vec2::new(lean, 1.0).normalize(),
                    path: 0.0,
                    root: ri as u16,
                    children: 0,
                },
            );
        }

        let mut acc: Vec<Vec2> = Vec::new();
        let mut cnt: Vec<u16> = Vec::new();
        'iters: for _ in 0..MAX_ITERS {
            acc.clear();
            acc.resize(work.len(), Vec2::ZERO);
            cnt.clear();
            cnt.resize(work.len(), 0);
            for (ai, a) in attractors.iter().enumerate() {
                if !alive[ai] || nearest[ai] == NO_PARENT {
                    continue;
                }
                let ni = nearest[ai] as usize;
                acc[ni] += dist(work[ni].pos, *a).normalize_or_zero();
                cnt[ni] += 1;
            }

            let n_now = work.len();
            let mut grew = false;
            for ni in 0..n_now {
                // Tronco inicial: sobe mesmo sem atração até `trunk` metros.
                let bootstrap = cnt[ni] == 0
                    && work[ni].children == 0
                    && work[ni].path < root_trunk[work[ni].root as usize];
                if (cnt[ni] == 0 && !bootstrap) || work[ni].children >= 3 {
                    continue;
                }
                let pull = if cnt[ni] > 0 {
                    (acc[ni] / f32::from(cnt[ni])).normalize_or_zero()
                } else {
                    Vec2::Y
                };
                let mut dir = pull + Vec2::Y * g.tropism + work[ni].dir * g.inertia;
                let (sa, ca) = (rng.signed() * g.wander).sin_cos();
                dir = Vec2::new(dir.x * ca - dir.y * sa, dir.x * sa + dir.y * ca);
                let dir = dir.normalize_or_zero();
                if dir == Vec2::ZERO {
                    continue;
                }
                let from = work[ni].pos;
                let mut p = from + dir * STEP;
                p.y = p.y.max(0.03);
                p = surface.push_out_of_openings(p, 0.05);
                let top = surface.top(p.x) - 0.03;
                if p.y > top {
                    if p.y - top > STEP * 0.8 {
                        continue;
                    }
                    p.y = top;
                }
                if surface.in_opening(p.x, p.y, 0.03) {
                    continue;
                }
                let delta = dist(from, p);
                let step_len = delta.length();
                if !(STEP * 0.3..=STEP * 3.5).contains(&step_len) {
                    continue;
                }
                let mut crowded = false;
                node_grid.for_near(p, STEP, |o| {
                    if o as usize != ni && dist(work[o as usize].pos, p).length() < STEP * 0.55 {
                        crowded = true;
                    }
                });
                if crowded {
                    continue;
                }
                let w = Work {
                    pos: p,
                    parent: ni as u32,
                    dir: delta / step_len,
                    path: work[ni].path + step_len,
                    root: work[ni].root,
                    children: 0,
                };
                work[ni].children += 1;
                add_node(
                    &mut work,
                    &mut node_grid,
                    &mut alive,
                    &mut nearest,
                    &mut nearest_d,
                    w,
                );
                grew = true;
                if work.len() >= MAX_NODES {
                    break 'iters;
                }
            }
            if !grew {
                break;
            }
        }

        // Nascimento: comprimento de caminho ao ritmo da raiz + atraso da raiz.
        let max_path = work.iter().map(|w| w.path).fold(0.1_f32, f32::max);
        let births: Vec<f32> = work
            .iter()
            .map(|w| {
                let r = w.root as usize;
                root_delay[r] * 0.22 + (w.path / max_path) * root_rate[r]
            })
            .collect();
        // Normaliza por posto: `growth = g` revela a fração `g` dos nós (a
        // cobertura cresce de forma uniforme). Como o nascimento bruto sobe
        // estritamente ao longo de cada ramo, o posto preserva pai < filho.
        let mut order: Vec<usize> = (0..births.len()).collect();
        order.sort_by(|a, b| births[*a].total_cmp(&births[*b]).then(a.cmp(b)));
        let mut rank = vec![0.0_f32; births.len()];
        let denom = (births.len().max(2) - 1) as f32;
        for (k, &i) in order.iter().enumerate() {
            rank[i] = k as f32 / denom;
        }
        let nodes = work
            .iter()
            .zip(rank)
            .map(|(w, b)| VineNode {
                pos: w.pos,
                parent: w.parent,
                birth: b,
                root: w.root,
            })
            .collect();

        Self {
            surface,
            style,
            density,
            seed,
            nodes,
        }
    }
}

// ---------------------------------------------------------------------------
// Malhas
// ---------------------------------------------------------------------------

/// Expoente do modelo de tubos (da Vinci ≈ 2, plantas lenhosas 2.3–2.6).
const PIPE_EXP: f32 = 2.45;
/// Folga entre a superfície do caule e a parede.
const STEM_GAP: f32 = 0.004;

struct Palette {
    stem: [f32; 3],
    bark: [f32; 3],
    leaf: [f32; 3],
    blossom: Option<[f32; 3]>,
    foliage_scale: f32,
}

/// Revela o esqueleto até `params.growth` e constrói caules + folhagem.
#[must_use]
pub fn build_vine_meshes_from(skeleton: &VineSkeleton, params: VineParams) -> VineMeshSet {
    let mut set = VineMeshSet::default();
    let growth = params.growth.clamp(0.0, 1.0);
    if growth < 0.02 || skeleton.nodes.is_empty() {
        return set;
    }
    let surf = &skeleton.surface;
    let g = genes(skeleton.style);
    let nodes = &skeleton.nodes;
    let n = nodes.len();
    let threshold = growth;

    // --- Visibilidade (prefixo da árvore + corte do telhado rasgado) ----------
    let roof_t_max = 0.92 * params.roof_integrity.clamp(0.0, 1.0);
    let cut_by_roof = |p: Vec2| {
        let (region, t) = surf.region(p.x, p.y);
        region == VineRegion::Slope && t > roof_t_max
    };
    let mut visible = vec![false; n];
    let mut roof_cut = vec![false; n];
    for (i, node) in nodes.iter().enumerate() {
        let parent_ok = node.parent == NO_PARENT || visible[node.parent as usize];
        if !parent_ok || node.birth > threshold {
            continue;
        }
        if cut_by_roof(node.pos) {
            if node.parent != NO_PARENT {
                roof_cut[node.parent as usize] = true;
            }
            continue;
        }
        visible[i] = true;
    }

    // Ponta parcial: o segmento a nascer cresce suavemente entre reconstruções.
    let mut partial: Vec<Option<f32>> = vec![None; n];
    for (i, node) in nodes.iter().enumerate() {
        if visible[i] || node.parent == NO_PARENT || !visible[node.parent as usize] {
            continue;
        }
        let pb = nodes[node.parent as usize].birth;
        let f = ((threshold - pb) / (node.birth - pb).max(1e-5)).clamp(0.0, 1.0);
        if f > 0.05 && !cut_by_roof(node.pos) {
            partial[i] = Some(f);
        }
    }

    // --- Espessura pelo modelo de tubos ---------------------------------------
    let tip_pow = g.tip_radius.powf(PIPE_EXP);
    let mut rpow = vec![0.0_f32; n];
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); n];
    for i in (0..n).rev() {
        let node = nodes[i];
        let w = if visible[i] {
            rpow[i] += tip_pow;
            rpow[i]
        } else if let Some(f) = partial[i] {
            tip_pow * f
        } else {
            continue;
        };
        if node.parent != NO_PARENT {
            let p = node.parent as usize;
            rpow[p] += w;
            children[p].push(i as u32);
        }
    }
    for c in &mut children {
        c.reverse(); // ordem de criação
    }
    let radius = |i: usize| -> f32 {
        let base = rpow[i].max(tip_pow).powf(1.0 / PIPE_EXP);
        let flare = if nodes[i].parent == NO_PARENT {
            1.25
        } else {
            1.0
        };
        (base * flare).min(g.max_radius)
    };

    // --- Cores ------------------------------------------------------------------
    let season = params.season;
    let tint = season.leaf_tint();
    let raw_leaf = skeleton.style.leaf_color();
    let pal = Palette {
        stem: apply_char(skeleton.style.stem_color(), params.char_level),
        bark: apply_char(
            lerp_rgb(skeleton.style.stem_color(), [0.20, 0.19, 0.17], 0.45),
            params.char_level,
        ),
        leaf: apply_char(
            [
                raw_leaf[0] * tint[0],
                raw_leaf[1] * tint[1],
                raw_leaf[2] * tint[2],
            ],
            params.char_level,
        ),
        blossom: skeleton
            .style
            .blossom_color()
            .filter(|_| matches!(season, SeasonTint::Spring | SeasonTint::Summer))
            .map(|rgb| apply_char(rgb, params.char_level)),
        foliage_scale: season.foliage_scale()
            * if skeleton.style == VineStyle::Withered {
                0.6
            } else {
                1.0
            }
            * (1.0 - params.char_level * 0.72).max(0.12),
    };

    // --- Cadeias (o ramo mais pesado continua; os outros partem do nó-pai) ----
    let mut chains: Vec<Vec<u32>> = Vec::new();
    let mut stack: Vec<(u32, Option<u32>)> = (0..n)
        .filter(|&i| nodes[i].parent == NO_PARENT && visible[i])
        .map(|i| (i as u32, None))
        .collect();
    while let Some((start, from)) = stack.pop() {
        let mut chain = Vec::new();
        if let Some(f) = from {
            chain.push(f);
        }
        let mut cur = start;
        loop {
            chain.push(cur);
            let kids = &children[cur as usize];
            if kids.is_empty() || !visible[cur as usize] {
                break;
            }
            let heavy = kids
                .iter()
                .copied()
                .max_by(|a, b| rpow[*a as usize].total_cmp(&rpow[*b as usize]))
                .unwrap_or(kids[0]);
            for &k in kids {
                if k != heavy {
                    stack.push((k, Some(cur)));
                }
            }
            cur = heavy;
        }
        if chain.len() >= 2 {
            chains.push(chain);
        }
    }

    let node_pos = |i: usize| -> Vec2 {
        if let Some(f) = partial[i] {
            let p = nodes[nodes[i].parent as usize].pos;
            let d = Vec2::new(
                wrap_delta(nodes[i].pos.x - p.x, surf.perimeter),
                nodes[i].pos.y - p.y,
            );
            p + d * f
        } else {
            nodes[i].pos
        }
    };

    for chain in &chains {
        // Desenrola s e decima trechos rectos (menos anéis, mesma silhueta).
        let mut pts: Vec<Vec2> = Vec::with_capacity(chain.len());
        let mut rad: Vec<f32> = Vec::with_capacity(chain.len());
        let mut last_region = None;
        for (k, &id) in chain.iter().enumerate() {
            let i = id as usize;
            let mut p = node_pos(i);
            if let Some(prev) = pts.last() {
                p.x = prev.x + wrap_delta(p.x - prev.x, surf.perimeter);
            }
            let r = if partial[i].is_some() {
                g.tip_radius * 0.8
            } else {
                radius(i)
            };
            let region = surf.region(p.x, p.y).0;
            let keep = k + 1 == chain.len() || pts.len() < 2 || Some(region) != last_region || {
                let a = pts[pts.len() - 2];
                let b = pts[pts.len() - 1];
                let d1 = (b - a).normalize_or_zero();
                let d2 = (p - b).normalize_or_zero();
                d1.dot(d2) < 0.94 || (p - b).length() > 0.5
            };
            if keep || k == 0 {
                pts.push(p);
                rad.push(r);
            } else if let (Some(lp), Some(lr)) = (pts.last_mut(), rad.last_mut()) {
                *lp = p;
                *lr = r;
            }
            last_region = Some(region);
        }
        if pts.len() < 2 {
            continue;
        }
        let (p3, r3) = surf.polyline_3d(&pts, &rad, STEM_GAP);
        if p3.len() < 2 {
            continue;
        }
        let rmax = r3.iter().copied().fold(0.0_f32, f32::max);
        let sides = if rmax > 0.022 {
            5
        } else if rmax > 0.009 {
            4
        } else {
            3
        };
        let woody = ((rmax - 0.012) / 0.03).clamp(0.0, 1.0);
        set.stems
            .push_tapered_tube(&p3, &r3, sides, lerp_rgb(pal.stem, pal.bark, woody), 1.5);
    }

    // --- Folhas, espinhos, flores e cortinas (determinísticos por nó) ----------
    let seed = skeleton.seed;
    let leaf_max = g.leaf_len * pal.foliage_scale;
    for i in 0..n {
        if !visible[i] && partial[i].is_none() {
            continue;
        }
        let node = nodes[i];
        let mut rng = Rng::new(seed ^ (i as u64 + 1).wrapping_mul(0xD6E8_FEB8_6659_FD93));
        let age = ((threshold - node.birth) / 0.15).clamp(0.0, 1.0);
        let pos = node_pos(i);
        let (region, _) = surf.region(pos.x, pos.y);
        let r_here = if visible[i] { radius(i) } else { g.tip_radius };
        let (ts, tv, nrm) = surf.frame(pos.x, pos.y);

        // Espinhos nos caules da silva.
        if g.thorns && visible[i] && rng.next_f32() < 0.55 {
            let (c, _) = surf.map(pos.x, pos.y, r_here + STEM_GAP);
            let ang = rng.range(0.0, TAU);
            let out = (ts * ang.cos() + nrm * ang.sin().abs()).normalize_or_zero();
            let b0 = c + out * r_here - tv * 0.006;
            let b1 = c + out * r_here + tv * 0.006;
            let tip = c + out * (r_here + 0.028) + tv * 0.012;
            let col = [pal.stem[0] * 0.8, pal.stem[1] * 0.8, pal.stem[2] * 0.8, 1.0];
            let uv = [[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]];
            set.stems.push_tri(b0, b1, tip, uv, [col; 3]);
            set.stems.push_tri(b1, b0, tip, uv, [col; 3]);
        }

        // Folhas: lenho velho e grosso perto do chão fica quase nu.
        let bare = r_here > g.max_radius * 0.7 || (pos.y < 0.25 && r_here > 0.012);
        let count_f = g.leaves_per_node * if bare { 0.25 } else { 1.0 };
        let mut count = count_f.floor() as usize;
        if rng.next_f32() < count_f.fract() {
            count += 1;
        }
        for li in 0..count {
            let size = leaf_max * (0.25 + 0.75 * age) * rng.range(0.75, 1.2);
            let jitter = Vec2::new(rng.signed() * 0.06, rng.signed() * 0.05);
            let lift = rng.range(0.25, 0.75);
            let ang_jit = rng.signed() * 0.6;
            let tone = rng.range(0.82, 1.16);
            let mix = rng.next_f32() * 0.3;
            let lp = pos + jitter;
            if size < 0.02 || lp.y < 0.04 || lp.y > surf.top(lp.x) {
                continue;
            }
            // Nunca sobre o vidro: a folha inteira fica fora do vão.
            if surf.in_opening(lp.x, lp.y, size * 0.45) {
                continue;
            }
            // Filotaxia: ângulo de ouro + preferência por folhas a descair.
            let ang = (i as f32 * 0.7 + li as f32) * 2.399_963 + ang_jit;
            let down_bias = if region == VineRegion::Soffit {
                0.0
            } else {
                0.55
            };
            let dir2 = Vec2::new(ang.cos(), ang.sin() - down_bias).normalize_or_zero();
            let (c, _) = surf.map(lp.x, lp.y, 0.006 + r_here * 0.5);
            let dir = (ts * dir2.x + tv * dir2.y).normalize_or_zero();
            let rgb = lerp_rgb(
                [pal.leaf[0] * tone, pal.leaf[1] * tone, pal.leaf[2] * tone],
                [pal.leaf[0] * 1.18, pal.leaf[1] * 1.28, pal.leaf[2] * 0.92],
                mix + (1.0 - age) * 0.4,
            );
            emit_leaf(&mut set.foliage, c, nrm, dir, size, lift, g.leaf_shape, rgb);
        }

        // Cachos pendentes de glicínia.
        if let Some(bloom) = pal.blossom
            && visible[i]
            && age > 0.5
            && pos.y > 0.7
            && region != VineRegion::Slope
            && rng.next_f32() < 0.11
        {
            let len = rng.range(0.16, 0.32) * pal.foliage_scale;
            let below = surf.opening_sdf(pos.x, pos.y - len).0;
            if below > 0.06 && pos.y - len > 0.3 {
                let (c, _) = surf.map(pos.x, pos.y, 0.03 + r_here);
                emit_raceme(&mut set.foliage, c, nrm, ts, len, bloom, &mut rng);
            }
        }

        // Cortinas pendentes: bordo do beiral, do terraço e do telhado rasgado.
        if !visible[i] {
            continue;
        }
        let edge = match region {
            VineRegion::Fascia => true,
            VineRegion::Lip => pos.y - surf.wall_top(pos.x) < 0.14,
            _ => false,
        } || (roof_cut[i] && region == VineRegion::Slope);
        let p_drape = if roof_cut[i] {
            g.drape_prob * 1.8
        } else {
            g.drape_prob
        };
        if edge && rng.next_f32() < p_drape.min(0.95) {
            let len = g.drape_len * rng.range(0.35, 1.0) * (0.3 + 0.7 * age);
            emit_drape(&mut set, surf, pos, len, &g, &pal, region, &mut rng);
        }
    }

    set
}

/// Folha talhada: lâmina dobrada pela nervura, levantada da parede pelo pecíolo.
#[allow(clippy::too_many_arguments)]
fn emit_leaf(
    mesh: &mut SurfaceMesh,
    base: Vec3,
    normal: Vec3,
    dir: Vec3,
    len: f32,
    lift: f32,
    shape: LeafShape,
    rgb: [f32; 3],
) {
    let perp = normal.cross(dir).normalize_or_zero();
    if perp == Vec3::ZERO || len < 0.01 {
        return;
    }
    let fwd = (dir + normal * (0.25 + lift * 0.5)).normalize_or_zero();
    let up = perp.cross(fwd).normalize_or_zero();
    let up = if up.dot(normal) < 0.0 { -up } else { up };
    let at = |x: f32, y: f32, z: f32| base + fwd * (x * len) + perp * (y * len) + up * (z * len);
    let c_root = [rgb[0] * 0.72, rgb[1] * 0.72, rgb[2] * 0.72, 1.0];
    let c_mid = [rgb[0], rgb[1], rgb[2], 1.0];
    let c_tip = [
        (rgb[0] * 1.12).min(1.15),
        (rgb[1] * 1.12).min(1.15),
        (rgb[2] * 1.12).min(1.15),
        1.0,
    ];
    let fold = 0.10;
    match shape {
        LeafShape::Lobed => {
            let b = at(0.0, 0.0, 0.0);
            let mid = at(0.45, 0.0, fold);
            let tip = at(1.0, 0.0, 0.02);
            let ll = at(0.42, -0.52, -0.02);
            let lr = at(0.42, 0.52, -0.02);
            let nl = at(0.66, -0.24, 0.02);
            let nr = at(0.66, 0.24, 0.02);
            push_tri_facing(mesh, b, ll, mid, up, [c_root, c_tip, c_mid]);
            push_tri_facing(mesh, ll, nl, mid, up, [c_tip, c_mid, c_mid]);
            push_tri_facing(mesh, nl, tip, mid, up, [c_mid, c_tip, c_mid]);
            push_tri_facing(mesh, b, mid, lr, up, [c_root, c_mid, c_tip]);
            push_tri_facing(mesh, lr, mid, nr, up, [c_tip, c_mid, c_mid]);
            push_tri_facing(mesh, nr, mid, tip, up, [c_mid, c_mid, c_tip]);
        }
        LeafShape::Diamond | LeafShape::Lanceolate => {
            let w = if shape == LeafShape::Diamond {
                0.48
            } else {
                0.24
            };
            let b = at(0.0, 0.0, 0.0);
            let l = at(0.45, -w, -0.02);
            let r = at(0.45, w, -0.02);
            let mid = at(0.5, 0.0, fold);
            let tip = at(1.0, 0.0, -0.04);
            push_tri_facing(mesh, b, l, mid, up, [c_root, c_mid, c_mid]);
            push_tri_facing(mesh, l, tip, mid, up, [c_mid, c_tip, c_mid]);
            push_tri_facing(mesh, b, mid, r, up, [c_root, c_mid, c_mid]);
            push_tri_facing(mesh, r, mid, tip, up, [c_mid, c_mid, c_tip]);
        }
        LeafShape::Tuft => {
            for k in [-0.45_f32, 0.0, 0.45] {
                let d = (k * 1.2).sin();
                let b = at(0.0, 0.0, 0.0);
                let l = at(0.35, d - 0.10, 0.02);
                let r = at(0.35, d + 0.10, 0.02);
                let tip = at(1.0 - k.abs() * 0.3, d * 1.4, -0.05);
                push_tri_facing(mesh, b, l, r, up, [c_root, c_mid, c_mid]);
                push_tri_facing(mesh, l, tip, r, up, [c_mid, c_tip, c_mid]);
            }
        }
    }
}

/// Triângulo cuja normal aponta para o lado de `facing`.
fn push_tri_facing(
    mesh: &mut SurfaceMesh,
    a: Vec3,
    b: Vec3,
    c: Vec3,
    facing: Vec3,
    colors: [[f32; 4]; 3],
) {
    let uv = [[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]];
    if (b - a).cross(c - a).dot(facing) >= 0.0 {
        mesh.push_tri(a, b, c, uv, colors);
    } else {
        mesh.push_tri(
            a,
            c,
            b,
            [uv[0], uv[2], uv[1]],
            [colors[0], colors[2], colors[1]],
        );
    }
}

/// Cacho de glicínia: florinhas em cruz a afunilar para baixo.
fn emit_raceme(
    mesh: &mut SurfaceMesh,
    top: Vec3,
    normal: Vec3,
    side: Vec3,
    len: f32,
    bloom: [f32; 3],
    rng: &mut Rng,
) {
    let segs = 6;
    let sway = rng.signed() * 0.04;
    for j in 0..segs {
        let f = j as f32 / segs as f32;
        let c = top - Vec3::Y * (len * f) + normal * (0.02 + f * 0.035) + side * (sway * f);
        let w = 0.05 * (1.0 - f * 0.7) * rng.range(0.85, 1.15);
        let h = len / segs as f32 * 1.3;
        let light = 0.82 + 0.38 * f;
        let rgb = [
            (bloom[0] * light).min(1.1),
            (bloom[1] * light).min(1.1),
            (bloom[2] * light).min(1.1),
        ];
        let col = [rgb[0], rgb[1], rgb[2], 1.0];
        let dark = [rgb[0] * 0.75, rgb[1] * 0.75, rgb[2] * 0.75, 1.0];
        for axis in [side, normal] {
            let a = c + Vec3::Y * (h * 0.5);
            let b = c + axis * w;
            let d = c - axis * w;
            let e = c - Vec3::Y * (h * 0.5);
            let face = axis.cross(Vec3::Y).normalize_or_zero();
            push_tri_facing(mesh, a, b, e, face, [dark, col, col]);
            push_tri_facing(mesh, a, e, d, face, [dark, col, col]);
        }
    }
}

/// Cortina pendente que cai de um bordo (beiral, terraço ou telhado rasgado).
#[allow(clippy::too_many_arguments)]
fn emit_drape(
    set: &mut VineMeshSet,
    surf: &VineSurface,
    start: Vec2,
    len: f32,
    g: &Genes,
    pal: &Palette,
    region: VineRegion,
    rng: &mut Rng,
) {
    if len < 0.12 {
        return;
    }
    let segs = 6;
    let r0 = g.tip_radius * 1.3;
    let phase = rng.range(0.0, TAU);
    let (ts, _, nrm) = surf.frame(start.x, start.y);

    if region == VineRegion::Lip {
        // Desce pela face da parede, colada a ela, e pára antes do primeiro vão.
        let wt = surf.wall_top(start.x);
        let mut strip = vec![start, Vec2::new(start.x, wt - 0.01)];
        for j in 1..=segs {
            let f = j as f32 / segs as f32;
            let p = Vec2::new(
                start.x + (f * 3.0 + phase).sin() * 0.05 * f,
                wt - 0.01 - len * f,
            );
            if p.y < 0.15 || surf.in_opening(p.x, p.y, 0.04) {
                break;
            }
            strip.push(p);
        }
        if strip.len() < 3 {
            return;
        }
        let k_len = strip.len() as f32;
        let radii: Vec<f32> = (0..strip.len())
            .map(|k| r0 * (1.0 - k as f32 / k_len * 0.6))
            .collect();
        let (p3, r3) = surf.polyline_3d(&strip, &radii, STEM_GAP);
        if p3.len() >= 2 {
            set.stems.push_tapered_tube(&p3, &r3, 3, pal.stem, 1.5);
        }
        for (k, sp) in strip.iter().enumerate().skip(2) {
            let (c, n) = surf.map(sp.x, sp.y, 0.01);
            let f = k as f32 / k_len;
            let dir = (Vec3::NEG_Y + ts * rng.signed() * 0.8).normalize_or_zero();
            let size = g.leaf_len * pal.foliage_scale * (0.9 - f * 0.4);
            emit_leaf(
                &mut set.foliage,
                c,
                n,
                dir,
                size,
                0.5,
                g.leaf_shape,
                pal.leaf,
            );
        }
        return;
    }

    // No ar: do bordo exterior da testeira / do telhado rasgado, a pique.
    let anchor = if region == VineRegion::Fascia {
        let wt = surf.wall_top(start.x);
        surf.map(start.x, wt + SOFFIT + 0.005, 0.01).0
    } else {
        surf.map(start.x, start.y, 0.012).0
    };
    // Não tapa vãos: pára acima do lintel que lhe ficar por baixo.
    let base_y = surf.envelope().base_y;
    let mut max_len = len.min(anchor.y - base_y - 0.2);
    for r in &surf.rects {
        if wrap_delta(start.x - r.s_center, surf.perimeter).abs() < r.half_w + 0.15 {
            max_len = max_len.min(anchor.y - (base_y + r.v1 + 0.08));
        }
    }
    if max_len < 0.12 {
        return;
    }
    let mut pts: Vec<Vec3> = Vec::with_capacity(segs + 1);
    let mut rad: Vec<f32> = Vec::with_capacity(segs + 1);
    for j in 0..=segs {
        let f = j as f32 / segs as f32;
        let sway = (f * 2.6 + phase).sin() * 0.04 * f;
        pts.push(anchor - Vec3::Y * (max_len * f) + ts * sway + nrm * (0.01 + 0.03 * f * f));
        rad.push(r0 * (1.0 - f * 0.6));
    }
    set.stems.push_tapered_tube(&pts, &rad, 3, pal.stem, 1.5);
    let out = Vec3::new(nrm.x, 0.0, nrm.z).normalize_or_zero();
    let out = if out == Vec3::ZERO { Vec3::Z } else { out };
    let side = out.cross(Vec3::Y).normalize_or_zero();
    for (k, p) in pts.iter().enumerate().skip(1) {
        let f = k as f32 / pts.len() as f32;
        let dir = (Vec3::NEG_Y * 0.7 + side * rng.range(-1.2, 1.2).sin()).normalize_or_zero();
        let size = g.leaf_len * pal.foliage_scale * (0.95 - f * 0.45);
        emit_leaf(
            &mut set.foliage,
            *p,
            out,
            dir,
            size,
            0.4,
            g.leaf_shape,
            pal.leaf,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anatomy::OpeningRect;

    fn cottage() -> BuildingEnvelope {
        let mut env = BuildingEnvelope::default();
        for (face, u, y, w, h, door) in [
            (WallFace::Front, 0.0, 0.0, 1.0, 2.0, true),
            (WallFace::Front, 1.4, 1.0, 0.7, 0.8, false),
            (WallFace::Left, -0.5, 1.1, 0.8, 0.8, false),
            (WallFace::Back, 0.6, 1.0, 0.9, 0.9, false),
        ] {
            env.openings.push(OpeningRect {
                face,
                u_center: u,
                y_bottom: y,
                width: w,
                height: h,
                is_door: door,
            });
        }
        env
    }

    fn params(style: VineStyle, growth: f32, roof: f32) -> VineParams {
        VineParams {
            style,
            growth,
            density: 1.0,
            season: SeasonTint::Summer,
            char_level: 0.0,
            roof_integrity: roof,
        }
    }

    #[test]
    fn faixa_e_continua_nos_cantos_e_no_beiral() {
        let surf = VineSurface::new(&cottage());
        for &c in &surf.starts {
            let a = surf.map(c - 1e-4, 1.0, 0.0).0;
            let b = surf.map(c + 1e-4, 1.0, 0.0).0;
            assert!(
                a.distance(b) < 1e-2,
                "canto descontínuo em s={c}: {a} vs {b}"
            );
        }
        let s = surf.face_u_to_s(WallFace::Left, 0.3);
        let wt = surf.wall_top(s);
        for v in [wt, wt + SOFFIT, wt + SOFFIT + FASCIA] {
            let a = surf.map(s, v - 1e-4, 0.0).0;
            let b = surf.map(s, v + 1e-4, 0.0).0;
            assert!(
                a.distance(b) < 1e-2,
                "dobra descontínua em v={v}: {a} vs {b}"
            );
        }
    }

    #[test]
    fn caules_contornam_vaos_e_cantos() {
        let sk = VineSkeleton::grow(&cottage(), VineStyle::Ivy, 1.2, 9);
        assert!(
            sk.nodes.len() > 300,
            "esqueleto pequeno: {}",
            sk.nodes.len()
        );
        for n in &sk.nodes {
            assert!(
                !sk.surface.in_opening(n.pos.x, n.pos.y, 0.02),
                "nó dentro de um vão: {:?}",
                n.pos
            );
            assert!(n.pos.y <= sk.surface.top(n.pos.x) + 1e-3);
        }
        let framing = sk
            .nodes
            .iter()
            .filter(|n| {
                let d = sk.surface.opening_sdf(n.pos.x, n.pos.y).0;
                d > 0.0 && d < 0.25
            })
            .count();
        assert!(
            framing > 20,
            "a trepadeira não emoldura os vãos ({framing})"
        );
        let faces: std::collections::HashSet<usize> = sk
            .nodes
            .iter()
            .map(|n| sk.surface.face_at(n.pos.x).0)
            .collect();
        assert!(faces.len() >= 3, "só tomou {} fachadas", faces.len());
        // Os caules 3D ficam fora da caixa da envoltória (nunca a atravessam).
        let m = build_vine_meshes_from(&sk, params(VineStyle::Ivy, 1.0, 1.0));
        let env = sk.surface.envelope();
        for p in &m.stems.positions {
            if p.y < env.wall_height - FASCIA - 0.05 {
                let inside = p.x.abs() < env.half_x - 0.001 && p.z.abs() < env.half_z - 0.001;
                assert!(!inside, "caule dentro da parede: {p}");
            }
        }
    }

    #[test]
    fn crescer_so_revela_e_e_deterministico() {
        let env = cottage();
        let sk = VineSkeleton::grow(&env, VineStyle::Wisteria, 1.0, 3);
        let sk2 = VineSkeleton::grow(&env, VineStyle::Wisteria, 1.0, 3);
        assert_eq!(sk.nodes.len(), sk2.nodes.len());
        for (a, b) in sk.nodes.iter().zip(&sk2.nodes) {
            assert_eq!(a.pos, b.pos);
        }
        for n in &sk.nodes {
            if n.parent != NO_PARENT {
                assert!(n.birth > sk.nodes[n.parent as usize].birth);
            }
        }
        let mut prev = 0;
        for g in [0.1, 0.3, 0.5, 0.7, 0.9, 1.0] {
            let mut p = params(VineStyle::Wisteria, g, 1.0);
            p.season = SeasonTint::Spring;
            let m = build_vine_meshes_from(&sk, p);
            let tris = m.stems.triangle_count() + m.foliage.triangle_count();
            assert!(tris >= prev, "growth {g}: {tris} < {prev}");
            prev = tris;
        }
        assert!(sk.matches(&env, VineStyle::Wisteria, 1.0, 3));
        assert!(!sk.matches(&env, VineStyle::Ivy, 1.0, 3));
    }

    #[test]
    fn telhado_rasgado_corta_a_subida() {
        let sk = VineSkeleton::grow(&cottage(), VineStyle::Ivy, 1.3, 21);
        let full = build_vine_meshes_from(&sk, params(VineStyle::Ivy, 1.0, 1.0));
        let torn = build_vine_meshes_from(&sk, params(VineStyle::Ivy, 1.0, 0.15));
        // Só as águas do telhado (as empenas sobem na mesma).
        let env = sk.surface.envelope().clone();
        let on_roof = |m: &SurfaceMesh| {
            m.positions
                .iter()
                .filter(|p| p.y > env.wall_height + 0.5 && p.z.abs() < env.half_z - 0.1)
                .count()
        };
        let (f, t) = (on_roof(&full.stems), on_roof(&torn.stems));
        assert!(f > 50, "a hera não subiu ao telhado ({f})");
        assert!(t * 4 < f, "telhado rasgado ainda coberto: {t} vs {f}");
    }

    #[test]
    fn cilindro_e_terraco_geram_malhas() {
        let mut tower = BuildingEnvelope {
            shape: EnvelopeShape::Cylinder,
            half_x: 1.6,
            half_z: 1.6,
            wall_height: 6.0,
            roof_height: 2.0,
            ..default()
        };
        let m = build_vine_meshes(&tower, params(VineStyle::Thorn, 0.8, 1.0), 5);
        assert!(!m.stems.is_empty() && !m.foliage.is_empty());
        tower.roof_kind = RoofKind::Flat;
        let m = build_vine_meshes(&tower, params(VineStyle::MossVine, 0.9, 1.0), 6);
        assert!(!m.stems.is_empty() && !m.foliage.is_empty());
    }
}
