//! Estado vivo de cada edifício (`BuildingState`), estações do ano e snapshot
//! serializável para persistência em save.

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::specs::{BuildingProfile, VineStyle};

/// Estágio discreto derivado do valor contínuo `ruin` (`0.0..=1.0`).
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Reflect,
    Serialize,
    Deserialize,
)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum RuinStage {
    /// Estrutura íntegra (`ruin < 0.15`).
    #[default]
    Intact,
    /// Desgaste visível: argamassa gasta, primeiras portadas soltas (`0.15..0.38`).
    Weathered,
    /// Degradado: tijolos e telhas caem, portadas despregam (`0.38..0.62`).
    Dilapidated,
    /// Em ruína: telhado rasgado, vigas à mostra, portas caem (`0.62..0.85`).
    Ruined,
    /// Colapsado: paredes esboroadas, telhado arrancado, entulho denso (`>= 0.85`).
    Collapsed,
}

impl RuinStage {
    #[must_use]
    pub fn from_ruin(ruin: f32) -> Self {
        if ruin < 0.15 {
            Self::Intact
        } else if ruin < 0.38 {
            Self::Weathered
        } else if ruin < 0.62 {
            Self::Dilapidated
        } else if ruin < 0.85 {
            Self::Ruined
        } else {
            Self::Collapsed
        }
    }

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Intact => "intact",
            Self::Weathered => "weathered",
            Self::Dilapidated => "dilapidated",
            Self::Ruined => "ruined",
            Self::Collapsed => "collapsed",
        }
    }
}

/// Estado de fogo de um edifício (pronto para ignição, propagação, extinção e fuligem).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub struct FireState {
    /// Intensidade actual das chamas (`0.0` apagado .. `1.0` incêndio pleno).
    pub intensity: f32,
    /// Aquecimento acumulado (`0.0..=1.0`; ao chegar a `1.0` entra em ignição).
    pub heat: f32,
    /// Combustível restante (`1.0` cheio .. `0.0` tudo carbonizado).
    pub fuel: f32,
    /// Carbonização permanente (`0.0` limpo .. `1.0` totalmente enegrecido).
    pub char_level: f32,
}

impl Default for FireState {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            heat: 0.0,
            fuel: 1.0,
            char_level: 0.0,
        }
    }
}

impl FireState {
    #[must_use]
    pub fn is_burning(&self) -> bool {
        self.intensity > 0.02
    }

    #[must_use]
    pub fn is_smoldering(&self) -> bool {
        !self.is_burning() && self.heat > 0.25
    }
}

/// Contadores monotónicos de peças já caídas (garante determinismo e persistência).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub struct DetachedCounters {
    pub bricks: u16,
    pub tiles: u16,
    pub beams: u16,
    pub shutters: u16,
    pub doors: u16,
}

/// Estado vivo de um edifício no ECS.
#[derive(Component, Clone, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug)]
#[type_path = "bevy_ext_building"]
pub struct BuildingState {
    pub profile_key: String,
    pub seed: u64,
    /// Degradação estrutural contínua (`0.0` intacto .. `1.0` colapsado).
    pub ruin: f32,
    pub stage: RuinStage,
    /// Integridade do telhado (`1.0` intacto .. `0.0` completamente arrancado).
    pub roof_integrity: f32,
    /// Cobertura contínua de trepadeiras (`0.0` sem .. `1.0` coberto).
    pub vines: f32,
    pub vine_style: VineStyle,
    /// Cobertura de neve no telhado/beirais (`0.0..=1.0`).
    pub snow: f32,
    /// Humidade de chuva (`0.0..=1.0`).
    pub wetness: f32,
    pub fire: FireState,
    pub detached: DetachedCounters,
    /// Idade simulada acumulada em dias de jogo.
    pub age_days: f32,
    /// Pausa crescimento/ruína/fogo (ex.: edifício oculto por estágio de Concórdia).
    pub paused: bool,
}

impl Default for BuildingState {
    fn default() -> Self {
        Self {
            profile_key: "village_timber".into(),
            seed: 1,
            ruin: 0.0,
            stage: RuinStage::Intact,
            roof_integrity: 1.0,
            vines: 0.0,
            vine_style: VineStyle::Ivy,
            snow: 0.0,
            wetness: 0.0,
            fire: FireState::default(),
            detached: DetachedCounters::default(),
            age_days: 0.0,
            paused: false,
        }
    }
}

impl BuildingState {
    /// Constrói o estado inicial a partir de uma predefinição resolvida.
    #[must_use]
    pub fn from_profile(profile: &BuildingProfile, seed: u64, initial_fire: f32) -> Self {
        let ruin = profile.initial_ruin.clamp(0.0, profile.max_ruin);
        let roof_integrity = roof_integrity_for_ruin(ruin);
        let fire_intensity = if profile.flammable {
            initial_fire.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut fire = FireState {
            intensity: fire_intensity,
            heat: if fire_intensity > 0.0 { 1.0 } else { 0.0 },
            fuel: if profile.flammable { 1.0 } else { 0.15 },
            char_level: 0.0,
        };
        if !profile.flammable {
            fire.intensity = 0.0;
        }
        Self {
            profile_key: profile.key.clone(),
            seed,
            ruin,
            stage: RuinStage::from_ruin(ruin),
            roof_integrity,
            vines: profile.initial_vines.clamp(0.0, profile.vine_max),
            vine_style: profile.vine_style,
            snow: 0.0,
            wetness: 0.0,
            fire,
            // Pré-popula contadores se já nasceu em ruína para não despejar
            // uma chuva de 20 tijolos no primeiro frame de arranque.
            detached: baseline_detached_for(ruin, roof_integrity),
            age_days: 0.0,
            paused: false,
        }
    }

    #[must_use]
    pub fn snapshot(&self) -> SavedBuildingSnapshot {
        SavedBuildingSnapshot {
            ruin: self.ruin,
            roof_integrity: self.roof_integrity,
            vines: self.vines,
            vine_style: self.vine_style,
            fire: self.fire,
            detached: self.detached,
            age_days: self.age_days,
        }
    }

    pub fn apply_snapshot(&mut self, snap: &SavedBuildingSnapshot) {
        self.ruin = snap.ruin.clamp(0.0, 1.0);
        self.stage = RuinStage::from_ruin(self.ruin);
        self.roof_integrity = snap.roof_integrity.clamp(0.0, 1.0);
        self.vines = snap.vines.clamp(0.0, 1.0);
        self.vine_style = snap.vine_style;
        self.fire = snap.fire;
        self.detached = snap.detached;
        self.age_days = snap.age_days.max(0.0);
    }
}

/// Curva canónica de integridade do telhado em função da ruína (`0.35..0.95`).
#[must_use]
pub fn roof_integrity_for_ruin(ruin: f32) -> f32 {
    if ruin <= 0.30 {
        1.0
    } else {
        (1.0 - ((ruin - 0.30) / 0.65)).clamp(0.0, 1.0)
    }
}

/// Contagem esperada de peças já caídas para um nível de ruína/telhado.
#[must_use]
pub fn baseline_detached_for(ruin: f32, roof_integrity: f32) -> DetachedCounters {
    let roof_loss = (1.0 - roof_integrity).clamp(0.0, 1.0);
    DetachedCounters {
        bricks: if ruin < 0.14 {
            0
        } else {
            ((ruin - 0.14) * 14.0).floor().max(0.0) as u16
        },
        tiles: if roof_loss < 0.06 {
            0
        } else {
            (roof_loss * 16.0).floor().max(0.0) as u16
        },
        beams: if roof_loss < 0.25 {
            0
        } else {
            ((roof_loss - 0.25) * 6.0).floor().max(0.0) as u16
        },
        shutters: if ruin < 0.32 {
            0
        } else {
            ((ruin - 0.32) * 5.0).floor().max(0.0) as u16
        },
        doors: if ruin < 0.68 {
            0
        } else {
            ((ruin - 0.68) * 3.5).floor().max(0.0) as u16
        },
    }
}

/// Registo compacto persistido no save do jogo (retrocompatível via `serde(default)`).
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default, rename_all = "snake_case")]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub struct SavedBuildingSnapshot {
    pub ruin: f32,
    pub roof_integrity: f32,
    pub vines: f32,
    pub vine_style: VineStyle,
    pub fire: FireState,
    pub detached: DetachedCounters,
    pub age_days: f32,
}

/// Estação do ano usada na cor e velocidade de crescimento das trepadeiras.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect)]
#[reflect(Default, Debug, PartialEq)]
#[type_path = "bevy_ext_building"]
pub enum SeasonTint {
    Spring,
    #[default]
    Summer,
    Autumn,
    Winter,
}

impl SeasonTint {
    /// Mapeia o dia civil do ano (`0..365`, hemisfério norte como o `bevy_elements` do Vael).
    #[must_use]
    pub fn from_day_of_year(day: f32) -> Self {
        let d = day.rem_euclid(365.0);
        if (79.0..172.0).contains(&d) {
            Self::Spring
        } else if (172.0..265.0).contains(&d) {
            Self::Summer
        } else if (265.0..355.0).contains(&d) {
            Self::Autumn
        } else {
            Self::Winter
        }
    }

    /// Factor de velocidade de crescimento das trepadeiras.
    #[must_use]
    pub fn growth_factor(self) -> f32 {
        match self {
            Self::Spring => 1.35,
            Self::Summer => 1.0,
            Self::Autumn => 0.45,
            Self::Winter => 0.08,
        }
    }

    /// Modulação de cor RGB sobre a folhagem de verão.
    #[must_use]
    pub fn leaf_tint(self) -> [f32; 3] {
        match self {
            Self::Spring => [1.12, 1.24, 0.85],
            Self::Summer => [1.0, 1.0, 1.0],
            Self::Autumn => [1.75, 0.88, 0.45],
            Self::Winter => [0.68, 0.76, 0.72],
        }
    }

    /// Densidade relativa das folhas (no inverno ficam mais ralas).
    #[must_use]
    pub fn foliage_scale(self) -> f32 {
        match self {
            Self::Spring => 0.92,
            Self::Summer => 1.0,
            Self::Autumn => 0.86,
            Self::Winter => 0.55,
        }
    }
}

/// Condições do mundo alimentadas pelo host (tempo, vento, chuva, neve, temperatura).
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct BuildingEnvironment {
    /// Fração de dia de jogo decorrida neste frame (ex.: `dt_real * time_scale / 86400.0`).
    pub delta_days: f32,
    /// Dia do ano (`0..365`; 172 = solstício de junho).
    pub day_of_year: f32,
    /// Direção unitária do vento em XZ.
    pub wind_dir: Vec2,
    /// Intensidade normalizada do vento (`0..1`).
    pub wind_strength: f32,
    /// Chuva líquida normalizada (`0..1`).
    pub rain: f32,
    /// Profundidade do manto de neve em metros.
    pub snow_depth: f32,
    /// Temperatura ambiente em °C.
    pub temperature_c: f32,
    /// Multiplicador extra (QA / fast-forward).
    pub time_multiplier: f32,
}

impl Default for BuildingEnvironment {
    fn default() -> Self {
        Self {
            delta_days: 0.0,
            day_of_year: 172.0,
            wind_dir: Vec2::X,
            wind_strength: 0.25,
            rain: 0.0,
            snow_depth: 0.0,
            temperature_c: 18.0,
            time_multiplier: 1.0,
        }
    }
}

impl BuildingEnvironment {
    #[must_use]
    pub fn season(&self) -> SeasonTint {
        SeasonTint::from_day_of_year(self.day_of_year)
    }
}

/// Modulador climático local por bioma (anexado pelo host conforme a região do mapa:
/// pântano acelera musgo/degradação, deserto seca e trava hera, picos gelados
/// acumulam neve perene).
#[derive(Component, Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(Component, Default, Debug)]
#[type_path = "bevy_ext_building"]
pub struct BuildingBiomeClimate {
    /// Multiplicador no ritmo de crescimento das trepadeiras (`0.1` deserto .. `1.6` pântano).
    pub vine_growth_mult: f32,
    /// Multiplicador no desgaste temporal (`1.0` normal, `1.4` pântano/costa/deserto ventoso).
    pub decay_mult: f32,
    /// Multiplicador na velocidade de queima/propagação (`1.3` seco, `0.65` pântano húmido).
    pub fire_mult: f32,
    /// Piso mínimo de neve no telhado em zonas de neve perene (`0.0` normal .. `0.85` picos).
    pub perennial_snow_floor: f32,
}

impl Default for BuildingBiomeClimate {
    fn default() -> Self {
        Self {
            vine_growth_mult: 1.0,
            decay_mult: 1.0,
            fire_mult: 1.0,
            perennial_snow_floor: 0.0,
        }
    }
}
