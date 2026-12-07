//! Anatomia estrutural de um edifício: envoltória, vãos (janelas/portas) e
//! peças registadas que podem abanar, desprender-se ou cair.

use bevy::prelude::*;
use bevy_ext_scene::BuildingSpec;

use crate::specs::{BuildingProfile, RoofKind};

/// Uma das quatro fachadas locais de um edifício (frente `+Z`, Y para cima).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum WallFace {
    Front,
    Back,
    Right,
    Left,
}

impl WallFace {
    pub const ALL: [Self; 4] = [Self::Front, Self::Back, Self::Right, Self::Left];

    /// Normal exterior no espaço local do edifício.
    #[must_use]
    pub fn normal(self) -> Vec3 {
        match self {
            Self::Front => Vec3::Z,
            Self::Back => Vec3::NEG_Z,
            Self::Right => Vec3::X,
            Self::Left => Vec3::NEG_X,
        }
    }

    /// Tangente horizontal (esquerda → direita olhando de fora para a parede).
    #[must_use]
    pub fn tangent(self) -> Vec3 {
        match self {
            Self::Front => Vec3::X,
            Self::Back => Vec3::NEG_X,
            Self::Right => Vec3::NEG_Z,
            Self::Left => Vec3::Z,
        }
    }

    /// Próxima fachada ao contornar o canto positivo (`+tangent`).
    #[must_use]
    pub fn next_cw(self) -> Self {
        match self {
            Self::Front => Self::Right,
            Self::Right => Self::Back,
            Self::Back => Self::Left,
            Self::Left => Self::Front,
        }
    }

    /// Fachada anterior ao contornar o canto negativo (`-tangent`).
    #[must_use]
    pub fn prev_ccw(self) -> Self {
        match self {
            Self::Front => Self::Left,
            Self::Left => Self::Back,
            Self::Back => Self::Right,
            Self::Right => Self::Front,
        }
    }

    /// Classifica um vetor normal local na fachada mais próxima.
    #[must_use]
    pub fn from_local_dir(dir: Vec3) -> Self {
        if dir.z.abs() >= dir.x.abs() {
            if dir.z >= 0.0 {
                Self::Front
            } else {
                Self::Back
            }
        } else if dir.x >= 0.0 {
            Self::Right
        } else {
            Self::Left
        }
    }
}

/// Vão numa fachada (porta ou janela), usado para as trepadeiras contornarem
/// as aberturas e para os destroços/fogo saberem onde estão os vãos.
#[derive(Clone, Debug, PartialEq, Reflect)]
#[reflect(Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub struct OpeningRect {
    pub face: WallFace,
    /// Centro ao longo da tangente da fachada (`-half_span..+half_span`).
    pub u_center: f32,
    pub y_bottom: f32,
    pub width: f32,
    pub height: f32,
    pub is_door: bool,
}

/// Forma geométrica da envoltória (guia o traçado das trepadeiras e entulho).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum EnvelopeShape {
    /// Quatro fachadas rectangulares (casas, celeiros, muralhas, arcadas).
    #[default]
    Box,
    /// Corpo cilíndrico / poligonal (moinho, farol, poço, colunas, menires, torres redondas).
    Cylinder,
}

/// Envoltória geométrica local de um edifício (metros, Y para cima, frente `+Z`).
///
/// Funciona com qualquer prefab GLB (as dimensões podem ser declaradas em
/// `BuildingSpec`, inferidas das peças/malhas ou vindas da predefinição).
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug)]
#[type_path = "bevy_ext_building"]
pub struct BuildingEnvelope {
    pub half_x: f32,
    pub half_z: f32,
    /// Cota local da base do modelo (`0.0` nos prefabs ancorados no chão; negativo em malhas centradas).
    pub base_y: f32,
    pub wall_height: f32,
    pub roof_height: f32,
    pub roof_kind: RoofKind,
    pub shape: EnvelopeShape,
    pub openings: Vec<OpeningRect>,
}

impl Default for BuildingEnvelope {
    fn default() -> Self {
        Self {
            half_x: 2.4,
            half_z: 2.8,
            base_y: 0.0,
            wall_height: 2.75,
            roof_height: 2.1,
            roof_kind: RoofKind::Gable,
            shape: EnvelopeShape::Box,
            openings: Vec::new(),
        }
    }
}

impl BuildingEnvelope {
    #[must_use]
    pub fn from_profile(profile: &BuildingProfile, spec: Option<&BuildingSpec>) -> Self {
        let fp = spec
            .and_then(|s| s.footprint)
            .unwrap_or(profile.default_footprint);
        let wall_height = spec
            .and_then(|s| s.wall_height)
            .unwrap_or(profile.default_wall_height)
            .max(0.6);
        let roof_height = spec
            .and_then(|s| s.roof_height)
            .unwrap_or(profile.default_roof_height)
            .max(0.0);
        Self {
            half_x: (fp.x * 0.5).max(0.35),
            half_z: (fp.y * 0.5).max(0.35),
            base_y: 0.0,
            wall_height,
            roof_height,
            roof_kind: profile.roof_kind,
            shape: profile.shape,
            openings: Vec::new(),
        }
    }

    /// Raio médio para envoltórias cilíndricas (torres, colunas, poços, moinhos).
    #[must_use]
    pub fn cylinder_radius(&self) -> f32 {
        ((self.half_x + self.half_z) * 0.5).max(0.35)
    }

    /// Ponto 3D e normal exterior sobre uma envoltória cilíndrica no ângulo `theta` e cota relativa `y`.
    #[must_use]
    pub fn cylinder_point(&self, theta: f32, y: f32, outset: f32) -> (Vec3, Vec3) {
        let (st, ct) = theta.sin_cos();
        let n = Vec3::new(ct, 0.0, st);
        let rx = self.half_x + outset;
        let rz = self.half_z + outset;
        (Vec3::new(ct * rx, self.base_y + y, st * rz), n)
    }

    /// Meia-largura horizontal de uma fachada.
    #[must_use]
    pub fn face_half_span(&self, face: WallFace) -> f32 {
        match face {
            WallFace::Front | WallFace::Back => self.half_x,
            WallFace::Right | WallFace::Left => self.half_z,
        }
    }

    /// Distância do centro ao plano da fachada.
    #[must_use]
    pub fn face_depth(&self, face: WallFace) -> f32 {
        match face {
            WallFace::Front | WallFace::Back => self.half_z,
            WallFace::Right | WallFace::Left => self.half_x,
        }
    }

    /// Altura máxima da empena ou parede numa coordenada horizontal `u` da fachada.
    #[must_use]
    pub fn wall_top_at(&self, face: WallFace, u: f32) -> f32 {
        match self.roof_kind {
            RoofKind::Gable if matches!(face, WallFace::Front | WallFace::Back) => {
                let frac = (1.0 - (u.abs() / self.half_x.max(0.1))).clamp(0.0, 1.0);
                self.wall_height + self.roof_height * frac
            }
            RoofKind::LeanTo => {
                if matches!(face, WallFace::Back) {
                    self.wall_height + self.roof_height
                } else {
                    self.wall_height
                }
            }
            _ => self.wall_height,
        }
    }

    /// Ponto 3D local sobre uma fachada com afastamento exterior `outset`.
    #[must_use]
    pub fn wall_point(&self, face: WallFace, u: f32, y: f32, outset: f32) -> Vec3 {
        let depth = self.face_depth(face) + outset;
        face.normal() * depth + face.tangent() * u + Vec3::Y * (self.base_y + y)
    }

    /// Ponto 3D local sobre uma água do telhado (`side = -1.0` esquerda, `+1.0` direita;
    /// `t = 0.0` no beiral .. `1.0` na cumeeira; `u` ao longo do comprimento `Z`).
    #[must_use]
    pub fn roof_point(&self, side: f32, u_along_ridge: f32, t_slope: f32, outset: f32) -> Vec3 {
        let t = t_slope.clamp(0.0, 1.0);
        let eave_overhang = 0.22;
        let x = side * ((self.half_x + eave_overhang) * (1.0 - t));
        let y = self.base_y + self.wall_height + self.roof_height * t;
        let z = u_along_ridge.clamp(-self.half_z - 0.12, self.half_z + 0.12);
        let normal = Vec3::new(side * self.roof_height, self.half_x + eave_overhang, 0.0)
            .normalize_or_zero();
        Vec3::new(x, y, z) + normal * outset
    }

    /// `true` se `(face, u, y)` cair dentro de uma janela ou porta (com margem).
    #[must_use]
    pub fn inside_opening(&self, face: WallFace, u: f32, y: f32, margin: f32) -> bool {
        self.openings.iter().any(|o| {
            o.face == face
                && (u - o.u_center).abs() < (o.width * 0.5 + margin)
                && y >= (o.y_bottom - margin)
                && y <= (o.y_bottom + o.height + margin)
        })
    }

    /// Regista uma abertura declarada em coordenadas locais da malha (converte
    /// `local_y_bottom` para cota relativa a `self.base_y`).
    pub fn add_local_opening(
        &mut self,
        face: WallFace,
        u_center: f32,
        local_y_bottom: f32,
        width: f32,
        height: f32,
        is_door: bool,
    ) {
        self.openings.push(OpeningRect {
            face,
            u_center,
            y_bottom: (local_y_bottom - self.base_y).max(0.0),
            width,
            height,
            is_door,
        });
    }

    /// Regista uma abertura a partir de uma peça local (porta/janela) sem
    /// empurrar as fachadas calibradas para fora do prumo da parede.
    pub fn register_piece_opening(
        &mut self,
        local_pos: Vec3,
        local_rot: Quat,
        width: f32,
        height: f32,
        is_door: bool,
    ) {
        let outward = local_rot * Vec3::Z;
        let face = WallFace::from_local_dir(outward);
        let u_center = local_pos.dot(face.tangent());
        self.openings.push(OpeningRect {
            face,
            u_center,
            y_bottom: (local_pos.y - self.base_y).max(0.0),
            width,
            height,
            is_door,
        });
    }
}

/// Papel estrutural de uma peça filha de um edifício.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum PartKind {
    Shell,
    Roof,
    WindowShutter,
    Door,
    AwningPost,
    Canopy,
    Fabric,
    Chimney,
    TimberBeam,
    MasonryBrick,
    RoofTile,
}

/// Estado de fixação de uma peça estrutural do edifício.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum PartAttachment {
    #[default]
    Attached,
    /// Solta nas dobradiças / encaixe (pende `sag_rad` radianos e bate ao vento).
    Loose { sag_rad: f32 },
    /// Já se desprendeu e caiu (corpo físico dinâmico ou desaparecida).
    Detached,
    /// Consumida pelo fogo.
    Burned,
}

/// Marca uma entidade filha como peça estrutural controlada pelo sistema de edifícios.
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component, Debug)]
#[type_path = "bevy_ext_building"]
pub struct BuildingPart {
    pub building: Entity,
    pub kind: PartKind,
    pub slot: String,
    pub attachment: PartAttachment,
    pub flammable: bool,
    /// Limiar de ruína (0..1) a partir do qual esta peça tende a desprender-se.
    pub detach_ruin_threshold: f32,
}

/// Família de destroço dinâmico que pode cair de um edifício.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Reflect)]
#[reflect(Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum DebrisKind {
    Brick,
    RoofTile,
    TimberBeam,
    WindowShutter,
    Door,
    RubbleChunk,
}

impl DebrisKind {
    #[must_use]
    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "brick" | "tijolo" | "stone" | "pedra" => Some(Self::Brick),
            "tile" | "roof_tile" | "telha" | "shingle" => Some(Self::RoofTile),
            "beam" | "timber_beam" | "viga" | "rafter" => Some(Self::TimberBeam),
            "shutter" | "window" | "janela" | "portada" => Some(Self::WindowShutter),
            "door" | "porta" => Some(Self::Door),
            "rubble" | "entulho" | "chunk" => Some(Self::RubbleChunk),
            _ => None,
        }
    }

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Brick => "brick",
            Self::RoofTile => "roof_tile",
            Self::TimberBeam => "timber_beam",
            Self::WindowShutter => "window_shutter",
            Self::Door => "door",
            Self::RubbleChunk => "rubble_chunk",
        }
    }

    /// Dimensões (largura, altura, profundidade) em metros para colisor e malha.
    #[must_use]
    pub fn dimensions(self) -> Vec3 {
        match self {
            Self::Brick => Vec3::new(0.28, 0.14, 0.16),
            Self::RoofTile => Vec3::new(0.36, 0.045, 0.44),
            Self::TimberBeam => Vec3::new(0.18, 0.20, 2.10),
            Self::WindowShutter => Vec3::new(0.58, 0.82, 0.07),
            Self::Door => Vec3::new(1.02, 1.98, 0.09),
            Self::RubbleChunk => Vec3::new(0.36, 0.24, 0.30),
        }
    }

    /// Massa física em kg.
    #[must_use]
    pub fn mass_kg(self) -> f32 {
        match self {
            Self::Brick => 4.5,
            Self::RoofTile => 2.6,
            Self::TimberBeam => 28.0,
            Self::WindowShutter => 7.5,
            Self::Door => 24.0,
            Self::RubbleChunk => 9.0,
        }
    }

    #[must_use]
    pub fn is_wood(self) -> bool {
        matches!(self, Self::TimberBeam | Self::WindowShutter | Self::Door)
    }
}
