//! Predefinições (`BuildingProfile`) e definições globais (`BuildingSettings`)
//! editáveis no Jackdaw (`world/settings/buildings.bsn`).

use bevy::prelude::*;
use bevy_ext_scene::BuildingSpec;
use serde::{Deserialize, Serialize};

use crate::anatomy::EnvelopeShape;

/// Estilo botânico das trepadeiras que sobem pelo edifício.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum VineStyle {
    /// Hera clássica densa de folha verde-escura (alvenaria e enxaimel).
    #[default]
    Ivy,
    /// Musgo pendente e ramagens húmidas (pântanos, margens, pedra sombria).
    MossVine,
    /// Glicínia florida em cachos lilases/violeta (casas antigas do Vale).
    Wisteria,
    /// Silvas espinhosas escuras (ruínas abandonadas e torres).
    Thorn,
    /// Trepadeira seca/queimada (poucas folhas, caules retorcidos).
    Withered,
}

impl VineStyle {
    #[must_use]
    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ivy" | "hera" => Some(Self::Ivy),
            "moss_vine" | "moss" | "musgo" => Some(Self::MossVine),
            "wisteria" | "glicinia" => Some(Self::Wisteria),
            "thorn" | "silva" | "bramble" => Some(Self::Thorn),
            "withered" | "seca" | "dry" => Some(Self::Withered),
            _ => None,
        }
    }

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Ivy => "ivy",
            Self::MossVine => "moss_vine",
            Self::Wisteria => "wisteria",
            Self::Thorn => "thorn",
            Self::Withered => "withered",
        }
    }

    /// Cor base linear dos caules lenhosos.
    #[must_use]
    pub fn stem_color(self) -> [f32; 3] {
        match self {
            Self::Ivy => [0.16, 0.13, 0.08],
            Self::MossVine => [0.14, 0.17, 0.09],
            Self::Wisteria => [0.22, 0.17, 0.12],
            Self::Thorn => [0.11, 0.09, 0.08],
            Self::Withered => [0.19, 0.16, 0.13],
        }
    }

    /// Cor base linear da folhagem no verão (modulada pela estação).
    #[must_use]
    pub fn leaf_color(self) -> [f32; 3] {
        match self {
            Self::Ivy => [0.11, 0.25, 0.09],
            Self::MossVine => [0.16, 0.27, 0.10],
            Self::Wisteria => [0.14, 0.28, 0.11],
            Self::Thorn => [0.09, 0.16, 0.08],
            Self::Withered => [0.26, 0.20, 0.11],
        }
    }

    /// Cor opcional de cachos de flores (só glicínia).
    #[must_use]
    pub fn blossom_color(self) -> Option<[f32; 3]> {
        match self {
            Self::Wisteria => Some([0.46, 0.34, 0.68]),
            _ => None,
        }
    }
}

/// Geometria do telhado (guia onde trepadeiras trepam e onde o telhado rasga).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum RoofKind {
    /// Duas águas (casas, celeiro, forja, capela).
    #[default]
    Gable,
    /// Quatro águas / piramidal (atalaia).
    Hip,
    /// Terraço / plano (ruína de muralha ou torre).
    Flat,
    /// Meia-água / toldo inclinado (bancas, alpendres).
    LeanTo,
}

/// Família construtiva principal (escolhe destroços, cores e inflamabilidade).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum BuildingMaterialKind {
    /// Enxaimel + reboco a cal + base de pedra (casas da vila).
    #[default]
    TimberPlaster,
    /// Cantaria aparelhada + ardósia (capelas, pontes, torres).
    DressedStone,
    /// Pedra rústica + argamassa (ruínas antigas).
    FieldStone,
    /// Tábuas e vigas pesadas de madeira (celeiros, abrigos).
    TimberBoard,
    /// Estrutura leve de madeira e lona (bancas de mercado).
    CanvasFrame,
}

/// Definições globais do sistema de edifícios (`world/settings/buildings.bsn`).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "bevy_ext_building"]
pub struct BuildingSettings {
    /// Predefinição usada quando um `BuildingSpec` não declara `style`.
    pub default_style: String,
    /// Raiz dos conjuntos de texturas do pool.
    pub textures_root: String,
    /// Quantos edifícios reconstroem malhas (trepadeiras/ruína) por frame.
    pub batch: usize,
    /// Delta mínimo de crescimento de trepadeiras que dispara reconstrução da malha.
    pub vine_rebuild_step: f32,
    /// Delta mínimo de ruína/telhado que dispara reconstrução da sobreposição.
    pub ruin_rebuild_step: f32,
    /// Tempo de vida dos destroços dinâmicos em segundos (`0` = permanentes).
    pub debris_lifetime_s: f32,
    /// Limite global de corpos físicos dinâmicos de destroços em simultâneo.
    pub max_live_debris: usize,
    /// Permite que incêndios se propaguem a edifícios vizinhos inflamáveis.
    pub fire_spread_enabled: bool,
    /// Multiplicador global sobre o tempo de crescimento de trepadeiras e ruína.
    pub time_scale: f32,
}

impl Default for BuildingSettings {
    fn default() -> Self {
        Self {
            default_style: "village_timber".into(),
            textures_root: "assets/textures".into(),
            batch: 4,
            vine_rebuild_step: 0.04,
            ruin_rebuild_step: 0.06,
            debris_lifetime_s: 18.0,
            max_live_debris: 48,
            fire_spread_enabled: true,
            time_scale: 1.0,
        }
    }
}

/// Predefinição de comportamento e aparência de um tipo de edifício.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "bevy_ext_building"]
pub struct BuildingProfile {
    pub key: String,
    pub material: BuildingMaterialKind,
    pub roof_kind: RoofKind,
    pub shape: EnvelopeShape,
    pub wall_texture: String,
    pub wood_texture: String,
    pub roof_texture: String,
    pub stone_texture: String,
    pub default_footprint: Vec2,
    pub default_wall_height: f32,
    pub default_roof_height: f32,
    pub initial_vines: f32,
    /// Fração de cobertura ganha por dia de jogo em clima temperado.
    pub vine_growth_per_day: f32,
    pub vine_style: VineStyle,
    pub vine_max: f32,
    pub vine_density: f32,
    pub initial_ruin: f32,
    /// Fração de ruína ganha por dia de jogo (0 = edifício mantido).
    pub decay_per_day: f32,
    pub max_ruin: f32,
    /// Sensibilidade do telhado e portadas a rajadas fortes (0..2).
    pub wind_vulnerability: f32,
    pub flammable: bool,
    /// Resistência à ignição (0.2 = pega depressa .. 3.0 = pedra fria).
    pub ignition_resistance: f32,
    /// Velocidade de consumo de combustível e dano estrutural sob fogo.
    pub burn_rate: f32,
    /// Raio de propagação de calor/incêndio para edifícios vizinhos (m).
    pub fire_spread_radius: f32,
    /// Retenção de neve no telhado (0..1).
    pub snow_retention: f32,
    pub seed: u32,
}

impl Default for BuildingProfile {
    fn default() -> Self {
        village_timber()
    }
}

/// Casa de vila em enxaimel e cal (mantida, hera discreta, inflamável).
#[must_use]
pub fn village_timber() -> BuildingProfile {
    BuildingProfile {
        key: "village_timber".into(),
        material: BuildingMaterialKind::TimberPlaster,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "wall_plaster".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(4.8, 5.6),
        default_wall_height: 2.75,
        default_roof_height: 2.1,
        initial_vines: 0.0,
        vine_growth_per_day: 0.008,
        vine_style: VineStyle::Ivy,
        vine_max: 0.55,
        vine_density: 0.85,
        initial_ruin: 0.0,
        decay_per_day: 0.0,
        max_ruin: 1.0,
        wind_vulnerability: 0.75,
        flammable: true,
        ignition_resistance: 1.0,
        burn_rate: 0.035,
        fire_spread_radius: 7.5,
        snow_retention: 0.85,
        seed: 101,
    }
}

/// Capela ou edifício de cantaria (baixa inflamabilidade, hera agarrada à pedra).
#[must_use]
pub fn stone_chapel() -> BuildingProfile {
    BuildingProfile {
        key: "stone_chapel".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_pine_dark".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(6.2, 10.0),
        default_wall_height: 4.2,
        default_roof_height: 2.9,
        initial_vines: 0.12,
        vine_growth_per_day: 0.012,
        vine_style: VineStyle::Ivy,
        vine_max: 0.75,
        vine_density: 1.0,
        initial_ruin: 0.0,
        decay_per_day: 0.0,
        max_ruin: 0.92,
        wind_vulnerability: 0.45,
        flammable: false,
        ignition_resistance: 2.6,
        burn_rate: 0.014,
        fire_spread_radius: 5.0,
        snow_retention: 0.72,
        seed: 202,
    }
}

/// Celeiro ou salão amplo de madeira (muito combustível, telhado largo).
#[must_use]
pub fn barn_timber() -> BuildingProfile {
    BuildingProfile {
        key: "barn_timber".into(),
        material: BuildingMaterialKind::TimberBoard,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "wood_planks".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(7.4, 9.6),
        default_wall_height: 3.4,
        default_roof_height: 2.8,
        initial_vines: 0.05,
        vine_growth_per_day: 0.010,
        vine_style: VineStyle::Ivy,
        vine_max: 0.65,
        vine_density: 0.9,
        initial_ruin: 0.0,
        decay_per_day: 0.0,
        max_ruin: 1.0,
        wind_vulnerability: 0.95,
        flammable: true,
        ignition_resistance: 0.65,
        burn_rate: 0.052,
        fire_spread_radius: 9.5,
        snow_retention: 0.9,
        seed: 303,
    }
}

/// Torre / atalaia exposta ao vento.
#[must_use]
pub fn watchtower() -> BuildingProfile {
    BuildingProfile {
        key: "watchtower".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Hip,
        shape: EnvelopeShape::Box,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_pine_dark".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(4.2, 4.2),
        default_wall_height: 6.8,
        default_roof_height: 2.4,
        initial_vines: 0.15,
        vine_growth_per_day: 0.015,
        vine_style: VineStyle::Ivy,
        vine_max: 0.85,
        vine_density: 1.05,
        initial_ruin: 0.0,
        decay_per_day: 0.0,
        max_ruin: 0.95,
        wind_vulnerability: 1.25,
        flammable: true,
        ignition_resistance: 1.8,
        burn_rate: 0.024,
        fire_spread_radius: 6.5,
        snow_retention: 0.6,
        seed: 404,
    }
}

/// Banca de mercado ou abrigo de lona (estrutura leve, muito inflamável).
#[must_use]
pub fn market_stall() -> BuildingProfile {
    BuildingProfile {
        key: "market_stall".into(),
        material: BuildingMaterialKind::CanvasFrame,
        roof_kind: RoofKind::LeanTo,
        shape: EnvelopeShape::Box,
        wall_texture: "wood_planks".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "wood_planks".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(2.8, 2.0),
        default_wall_height: 2.2,
        default_roof_height: 0.55,
        initial_vines: 0.0,
        vine_growth_per_day: 0.0,
        vine_style: VineStyle::Ivy,
        vine_max: 0.25,
        vine_density: 0.5,
        initial_ruin: 0.0,
        decay_per_day: 0.0,
        max_ruin: 0.85,
        wind_vulnerability: 1.4,
        flammable: true,
        ignition_resistance: 0.45,
        burn_rate: 0.075,
        fire_spread_radius: 6.0,
        snow_retention: 0.5,
        seed: 505,
    }
}

/// Cabana tomada por trepadeiras vivas que crescem rápido com o tempo.
#[must_use]
pub fn overgrown_cottage() -> BuildingProfile {
    BuildingProfile {
        key: "overgrown_cottage".into(),
        initial_vines: 0.25,
        vine_growth_per_day: 0.045,
        vine_style: VineStyle::Wisteria,
        vine_max: 1.0,
        vine_density: 1.25,
        decay_per_day: 0.005,
        seed: 606,
        ..village_timber()
    }
}

/// Edifício abandonado que vai virando ruína com o tempo: solta portadas,
/// tijolos, telhas, vigas e rasga o telhado enquanto trepadeiras sobem.
#[must_use]
pub fn aging_ruin() -> BuildingProfile {
    BuildingProfile {
        key: "aging_ruin".into(),
        material: BuildingMaterialKind::FieldStone,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "wall_plaster".into(),
        wood_texture: "wood_weathered_grey".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(5.2, 6.2),
        default_wall_height: 2.8,
        default_roof_height: 2.1,
        initial_vines: 0.18,
        vine_growth_per_day: 0.04,
        vine_style: VineStyle::Ivy,
        vine_max: 1.0,
        vine_density: 1.2,
        initial_ruin: 0.12,
        decay_per_day: 0.032,
        max_ruin: 1.0,
        wind_vulnerability: 1.35,
        flammable: true,
        ignition_resistance: 0.85,
        burn_rate: 0.045,
        fire_spread_radius: 7.0,
        snow_retention: 0.75,
        seed: 707,
    }
}

/// Ruína antiga já colapsada, telhado rasgado, vigas quebradas e hera densa.
#[must_use]
pub fn ancient_ruin() -> BuildingProfile {
    BuildingProfile {
        key: "ancient_ruin".into(),
        initial_vines: 0.82,
        vine_growth_per_day: 0.015,
        vine_style: VineStyle::Thorn,
        vine_max: 1.0,
        vine_density: 1.35,
        initial_ruin: 0.78,
        decay_per_day: 0.004,
        max_ruin: 1.0,
        wind_vulnerability: 1.1,
        flammable: false,
        ignition_resistance: 2.2,
        seed: 808,
        ..aging_ruin()
    }
}

/// Abrigo de madeira e palha à beira da estrada (Vale): envelhece devagar,
/// ganha hera ao longo das semanas e pega fogo facilmente.
#[must_use]
pub fn roadside_shelter() -> BuildingProfile {
    BuildingProfile {
        key: "roadside_shelter".into(),
        material: BuildingMaterialKind::TimberBoard,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "wood_planks".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(6.3, 6.0),
        default_wall_height: 2.7,
        default_roof_height: 2.3,
        initial_vines: 0.14,
        vine_growth_per_day: 0.022,
        vine_style: VineStyle::Ivy,
        vine_max: 0.85,
        vine_density: 1.0,
        initial_ruin: 0.08,
        decay_per_day: 0.010,
        max_ruin: 1.0,
        wind_vulnerability: 1.15,
        flammable: true,
        ignition_resistance: 0.65,
        burn_rate: 0.055,
        fire_spread_radius: 7.5,
        snow_retention: 0.90,
        seed: 909,
    }
}

/// Cabana alpina de toros (Picos Gelados): segura neve pesada no telhado,
/// trepadeiras quase dormentes pelo frio, madeira inflamável.
#[must_use]
pub fn alpine_cabin() -> BuildingProfile {
    BuildingProfile {
        key: "alpine_cabin".into(),
        material: BuildingMaterialKind::TimberBoard,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "wood_shelter_pine".into(),
        wood_texture: "wood_shelter_pine".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(7.2, 6.8),
        default_wall_height: 3.1,
        default_roof_height: 2.8,
        initial_vines: 0.0,
        vine_growth_per_day: 0.002,
        vine_style: VineStyle::Withered,
        vine_max: 0.25,
        vine_density: 0.55,
        initial_ruin: 0.06,
        decay_per_day: 0.006,
        max_ruin: 0.95,
        wind_vulnerability: 0.85,
        flammable: true,
        ignition_resistance: 0.90,
        burn_rate: 0.040,
        fire_spread_radius: 7.0,
        snow_retention: 1.0,
        seed: 1010,
    }
}

/// Palafita húmida do Pântano da Bruma: musgo pendente denso, apodrece e
/// degrada com o tempo, humidade dificulta ignição.
#[must_use]
pub fn swamp_shack() -> BuildingProfile {
    BuildingProfile {
        key: "swamp_shack".into(),
        material: BuildingMaterialKind::TimberBoard,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Box,
        wall_texture: "wood_swamp_tar".into(),
        wood_texture: "wood_swamp_tar".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(4.9, 4.7),
        default_wall_height: 2.2,
        default_roof_height: 1.5,
        initial_vines: 0.48,
        vine_growth_per_day: 0.036,
        vine_style: VineStyle::MossVine,
        vine_max: 1.0,
        vine_density: 1.30,
        initial_ruin: 0.30,
        decay_per_day: 0.020,
        max_ruin: 1.0,
        wind_vulnerability: 1.25,
        flammable: true,
        ignition_resistance: 1.45,
        burn_rate: 0.032,
        fire_spread_radius: 6.5,
        snow_retention: 0.65,
        seed: 1111,
    }
}

/// Atalaia ou estrutura de barro/adobe (Ermo Rubro): sem trepadeiras verdes,
/// erosão pelo vento seco do deserto, não pega fogo nem segura neve.
#[must_use]
pub fn desert_adobe() -> BuildingProfile {
    BuildingProfile {
        key: "desert_adobe".into(),
        material: BuildingMaterialKind::FieldStone,
        roof_kind: RoofKind::Flat,
        shape: EnvelopeShape::Box,
        wall_texture: "wall_plaster".into(),
        wood_texture: "wood_sun_bleached".into(),
        roof_texture: "wall_plaster".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(5.6, 5.8),
        default_wall_height: 12.5,
        default_roof_height: 0.0,
        initial_vines: 0.05,
        vine_growth_per_day: 0.002,
        vine_style: VineStyle::Withered,
        vine_max: 0.25,
        vine_density: 0.45,
        initial_ruin: 0.22,
        decay_per_day: 0.012,
        max_ruin: 0.92,
        wind_vulnerability: 1.20,
        flammable: false,
        ignition_resistance: 2.8,
        burn_rate: 0.01,
        fire_spread_radius: 4.0,
        snow_retention: 0.15,
        seed: 1212,
    }
}

/// Muralha, portão de pedra, arcada monumental ou farol de cantaria: topo
/// plano (`RoofKind::Flat`), hera a trepar e cair em cortina dos parapeitos,
/// ameias e blocos de pedra podem esboroar.
#[must_use]
pub fn fortress_wall() -> BuildingProfile {
    BuildingProfile {
        key: "fortress_wall".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Flat,
        shape: EnvelopeShape::Box,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_pine_dark".into(),
        roof_texture: "mountain_stone".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(6.6, 1.3),
        default_wall_height: 4.8,
        default_roof_height: 0.0,
        initial_vines: 0.22,
        vine_growth_per_day: 0.016,
        vine_style: VineStyle::Ivy,
        vine_max: 0.85,
        vine_density: 1.05,
        initial_ruin: 0.08,
        decay_per_day: 0.003,
        max_ruin: 0.90,
        wind_vulnerability: 0.55,
        flammable: false,
        ignition_resistance: 3.0,
        burn_rate: 0.008,
        fire_spread_radius: 4.0,
        snow_retention: 0.75,
        seed: 1313,
    }
}

/// Moinho de vento alto (base de cantaria + corpo de madeira + cobertura em 4 águas):
/// exposto ao vento; em ruína grave as velas param e vigas/telhas soltam-se.
#[must_use]
pub fn windmill_timber() -> BuildingProfile {
    BuildingProfile {
        key: "windmill_timber".into(),
        material: BuildingMaterialKind::TimberPlaster,
        roof_kind: RoofKind::Hip,
        shape: EnvelopeShape::Cylinder,
        wall_texture: "wall_plaster".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(5.8, 6.2),
        default_wall_height: 7.4,
        default_roof_height: 2.8,
        initial_vines: 0.12,
        vine_growth_per_day: 0.014,
        vine_style: VineStyle::Ivy,
        vine_max: 0.72,
        vine_density: 0.95,
        initial_ruin: 0.0,
        decay_per_day: 0.0,
        max_ruin: 1.0,
        wind_vulnerability: 1.35,
        flammable: true,
        ignition_resistance: 0.95,
        burn_rate: 0.042,
        fire_spread_radius: 8.5,
        snow_retention: 0.65,
        seed: 1414,
    }
}

/// Coluna, pilar de ruína, menir ou obelisco (`EnvelopeShape::Cylinder`,
/// `RoofKind::Flat`): trepadeiras sobem em hélice à volta da cantaria e blocos
/// podem desprender-se do topo.
#[must_use]
pub fn stone_monument() -> BuildingProfile {
    BuildingProfile {
        key: "stone_monument".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Flat,
        shape: EnvelopeShape::Cylinder,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_weathered_grey".into(),
        roof_texture: "mountain_stone".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(1.4, 1.4),
        default_wall_height: 5.0,
        default_roof_height: 0.0,
        initial_vines: 0.34,
        vine_growth_per_day: 0.018,
        vine_style: VineStyle::Ivy,
        vine_max: 0.90,
        vine_density: 1.0,
        initial_ruin: 0.25,
        decay_per_day: 0.004,
        max_ruin: 0.90,
        wind_vulnerability: 0.50,
        flammable: false,
        ignition_resistance: 3.0,
        burn_rate: 0.006,
        fire_spread_radius: 3.0,
        snow_retention: 0.60,
        seed: 1515,
    }
}

/// Poço de pedra com cobertura de madeira (`EnvelopeShape::Cylinder`, `Gable`):
/// musgo/hera em hélice no tambor de pedra e telhado pequeno inflamável.
#[must_use]
pub fn stone_well() -> BuildingProfile {
    BuildingProfile {
        key: "stone_well".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Gable,
        shape: EnvelopeShape::Cylinder,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(2.0, 2.0),
        default_wall_height: 1.4,
        default_roof_height: 0.9,
        initial_vines: 0.24,
        vine_growth_per_day: 0.020,
        vine_style: VineStyle::MossVine,
        vine_max: 0.85,
        vine_density: 0.95,
        initial_ruin: 0.05,
        decay_per_day: 0.002,
        max_ruin: 0.85,
        wind_vulnerability: 0.60,
        flammable: false,
        ignition_resistance: 2.2,
        burn_rate: 0.015,
        fire_spread_radius: 4.0,
        snow_retention: 0.70,
        seed: 1616,
    }
}

/// Muro baixo de pedra seca rural e altares de pedra (`Box`, `Flat`,
/// `FieldStone`): hera rasteira, pedras soltas na base, não inflamável.
#[must_use]
pub fn dry_stone_wall() -> BuildingProfile {
    BuildingProfile {
        key: "dry_stone_wall".into(),
        material: BuildingMaterialKind::FieldStone,
        roof_kind: RoofKind::Flat,
        shape: EnvelopeShape::Box,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_weathered_grey".into(),
        roof_texture: "mountain_stone".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(4.0, 0.75),
        default_wall_height: 1.0,
        default_roof_height: 0.0,
        initial_vines: 0.18,
        vine_growth_per_day: 0.015,
        vine_style: VineStyle::MossVine,
        vine_max: 0.82,
        vine_density: 0.85,
        initial_ruin: 0.12,
        decay_per_day: 0.004,
        max_ruin: 0.85,
        wind_vulnerability: 0.35,
        flammable: false,
        ignition_resistance: 3.0,
        burn_rate: 0.005,
        fire_spread_radius: 2.0,
        snow_retention: 0.80,
        seed: 1717,
    }
}

/// Farol costeiro / torre redonda de vigia em pedra (`Cylinder`, `Hip`):
/// musgo ou hera em hélice ao longo do fuste cilíndrico e alvenaria resistente ao fogo.
#[must_use]
pub fn coastal_lighthouse() -> BuildingProfile {
    BuildingProfile {
        key: "coastal_lighthouse".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Hip,
        shape: EnvelopeShape::Cylinder,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_weathered_grey".into(),
        roof_texture: "roof_tiles".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(6.0, 6.0),
        default_wall_height: 15.0,
        default_roof_height: 2.6,
        initial_vines: 0.18,
        vine_growth_per_day: 0.012,
        vine_style: VineStyle::MossVine,
        vine_max: 0.72,
        vine_density: 0.90,
        initial_ruin: 0.12,
        decay_per_day: 0.004,
        max_ruin: 0.85,
        wind_vulnerability: 0.75,
        flammable: false,
        ignition_resistance: 2.8,
        burn_rate: 0.008,
        fire_spread_radius: 4.5,
        snow_retention: 0.55,
        seed: 1818,
    }
}

/// Ponte monumental de pedra em cantaria (`Box`, `Flat`): cortinas de musgo
/// nos parapeitos e pilares, pedras que esboroam na base, imune ao fogo.
#[must_use]
pub fn stone_bridge() -> BuildingProfile {
    BuildingProfile {
        key: "stone_bridge".into(),
        material: BuildingMaterialKind::DressedStone,
        roof_kind: RoofKind::Flat,
        shape: EnvelopeShape::Box,
        wall_texture: "mountain_stone".into(),
        wood_texture: "wood_weathered_grey".into(),
        roof_texture: "mountain_stone".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(6.8, 36.0),
        default_wall_height: 7.5,
        default_roof_height: 0.0,
        initial_vines: 0.24,
        vine_growth_per_day: 0.014,
        vine_style: VineStyle::MossVine,
        vine_max: 0.78,
        vine_density: 0.85,
        initial_ruin: 0.14,
        decay_per_day: 0.003,
        max_ruin: 0.75,
        wind_vulnerability: 0.45,
        flammable: false,
        ignition_resistance: 3.0,
        burn_rate: 0.005,
        fire_spread_radius: 3.0,
        snow_retention: 0.30,
        seed: 1919,
    }
}

/// Ponte, passadeira ou cais de madeira (`Box`, `Flat`): musgo húmido nas
/// estacas e guarda-corpos, desgaste mais rápido e estrutura inflamável.
#[must_use]
pub fn timber_bridge() -> BuildingProfile {
    BuildingProfile {
        key: "timber_bridge".into(),
        material: BuildingMaterialKind::TimberBoard,
        roof_kind: RoofKind::Flat,
        shape: EnvelopeShape::Box,
        wall_texture: "wood_weathered_grey".into(),
        wood_texture: "wood_oak_hewn".into(),
        roof_texture: "wood_planks".into(),
        stone_texture: "mountain_stone".into(),
        default_footprint: Vec2::new(4.0, 24.0),
        default_wall_height: 4.5,
        default_roof_height: 0.0,
        initial_vines: 0.22,
        vine_growth_per_day: 0.020,
        vine_style: VineStyle::MossVine,
        vine_max: 0.82,
        vine_density: 0.90,
        initial_ruin: 0.16,
        decay_per_day: 0.008,
        max_ruin: 0.85,
        wind_vulnerability: 0.95,
        flammable: true,
        ignition_resistance: 0.75,
        burn_rate: 0.048,
        fire_spread_radius: 7.0,
        snow_retention: 0.20,
        seed: 2020,
    }
}

/// Catálogo das predefinições de fábrica (`world/settings/buildings.bsn`).
#[must_use]
pub fn presets() -> Vec<BuildingProfile> {
    vec![
        village_timber(),
        stone_chapel(),
        barn_timber(),
        watchtower(),
        market_stall(),
        overgrown_cottage(),
        aging_ruin(),
        ancient_ruin(),
        roadside_shelter(),
        alpine_cabin(),
        swamp_shack(),
        desert_adobe(),
        fortress_wall(),
        windmill_timber(),
        stone_monument(),
        stone_well(),
        dry_stone_wall(),
        coastal_lighthouse(),
        stone_bridge(),
        timber_bridge(),
    ]
}

/// Encontra uma predefinição por chave no catálogo.
#[must_use]
pub fn find<'a>(profiles: &'a [BuildingProfile], key: &str) -> Option<&'a BuildingProfile> {
    profiles
        .iter()
        .find(|p| p.key.eq_ignore_ascii_case(key.trim()))
}

/// Resolve uma predefinição aplicando as sobreposições de um [`BuildingSpec`].
#[must_use]
pub fn resolve(spec: &BuildingSpec, base: &BuildingProfile) -> BuildingProfile {
    let mut out = base.clone();
    if let Some(fp) = spec.footprint {
        out.default_footprint = Vec2::new(fp.x.max(0.55), fp.y.max(0.55));
    }
    if let Some(h) = spec.wall_height {
        out.default_wall_height = h.max(0.6);
    }
    if let Some(r) = spec.roof_height {
        out.default_roof_height = r.max(0.0);
    }
    if let Some(v) = spec.vines {
        out.initial_vines = v.clamp(0.0, 1.0);
    }
    if let Some(rate) = spec.vine_rate {
        out.vine_growth_per_day = rate.max(0.0);
    }
    if let Some(raw_style) = spec.vine_style.as_deref()
        && let Some(style) = VineStyle::from_key(raw_style)
    {
        out.vine_style = style;
    }
    if let Some(r) = spec.ruin {
        out.initial_ruin = r.clamp(0.0, 1.0);
    }
    if let Some(rate) = spec.decay_rate {
        out.decay_per_day = rate.max(0.0);
    }
    if let Some(flammable) = spec.flammable {
        out.flammable = flammable;
    }
    if let Some(snow) = spec.snow_shed {
        out.snow_retention = snow.clamp(0.0, 1.0);
    }
    if let Some(seed) = spec.seed {
        out.seed = seed;
    }
    out
}

/// Regista os tipos reflectidos das definições de edifícios (para o Jackdaw e `.bsn`).
pub struct BuildingSettingsPlugin;

impl Plugin for BuildingSettingsPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<VineStyle>()
            .register_type::<RoofKind>()
            .register_type::<EnvelopeShape>()
            .register_type::<BuildingMaterialKind>()
            .register_type::<BuildingSettings>()
            .register_type::<BuildingProfile>();
    }
}
