//! Contrato autorado no `.bsn` e editável no Jackdaw.
//!
//! Estes componentes são a única parte da relva que o jogo autora:
//! [`GrassSettingsSpec`] (ligar/desligar, densidade, qualidade, sombras) e uma
//! lista de [`GrassStyleSpec`] (uma paleta por bioma, com plantas extra). O
//! plugin sincroniza-os para o [`GrassStyle`] do `bevy_grass` e para o
//! [`crate::GrassSettings`] de runtime; sem eles usa os defaults.
//!
//! Os `TypePath` são congelados em `bevy_ext_grass` para o editor, os saves e
//! o BRP continuarem a ver os mesmos tipos.

use bevy::color::Color;
use bevy::math::Vec2;
use bevy::prelude::*;
use bevy_grass::{GrassBlade, GrassQuality, GrassShadows, GrassSpecies, GrassStyle, GroundTint};

/// Qualidade do `bevy_grass` autorada (mapeia para `GrassQuality`).
#[derive(Component, Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[reflect(Component, Default, Debug, Clone, PartialEq)]
#[type_path = "bevy_ext_grass"]
pub enum GrassQualitySpec {
    Low,
    #[default]
    Medium,
    High,
    Ultra,
}

impl From<GrassQualitySpec> for GrassQuality {
    fn from(value: GrassQualitySpec) -> Self {
        match value {
            GrassQualitySpec::Low => Self::Low,
            GrassQualitySpec::Medium => Self::Medium,
            GrassQualitySpec::High => Self::High,
            GrassQualitySpec::Ultra => Self::Ultra,
        }
    }
}

/// Settings globais da relva (um por cena/mundo, em `world/settings/grass.bsn`).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone, PartialEq)]
#[type_path = "bevy_ext_grass"]
pub struct GrassSettingsSpec {
    pub enabled: bool,
    /// Multiplica a densidade do tier de qualidade.
    pub density_scale: f32,
    pub quality: GrassQualitySpec,
    /// Projeta sombra do sol (`Near`/`Off` do `bevy_grass`).
    pub shadows: bool,
    /// Multiplicador global do vento (as paletas têm o seu por bioma).
    pub wind_scale: f32,
}

impl Default for GrassSettingsSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            density_scale: 1.0,
            quality: GrassQualitySpec::Medium,
            shadows: true,
            wind_scale: 1.0,
        }
    }
}

impl GrassSettingsSpec {
    /// `GrassShadows` correspondente ao booleano autorado.
    #[must_use]
    pub fn shadows_mode(&self) -> GrassShadows {
        if self.shadows {
            GrassShadows::Near
        } else {
            GrassShadows::Off
        }
    }
}

/// Uma planta extra dentro de uma paleta (flor, trevo, espiga…).
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Debug, Clone, PartialEq)]
#[type_path = "bevy_ext_grass"]
pub struct GrassPlantSpec {
    pub height: Vec2,
    /// Como a altura é tirada entre a curta e a alta (−1…1; 0 espalha por
    /// igual). Só com a feature `fork` (o `vendor/bevy_grass` tem o campo).
    #[cfg(feature = "fork")]
    pub height_bias: f32,
    pub width: f32,
    pub lean: f32,
    pub droop: f32,
    /// Resistência ao vento, 0 (mole) a 1 (rígido).
    pub stiffness: f32,
    /// Quanto a raiz é mais escura (0..1).
    pub root_occlusion: f32,
    /// Torção ao longo do talo, em voltas na ponta.
    pub twist: f32,
    /// Dobragem ao meio (0 aberta, 1 em V).
    pub fold: f32,
    pub root_color: Color,
    pub tip_color: Color,
    pub translucency: f32,
    pub specular: f32,
    /// Fração dos talos do campo que pertencem a esta planta (0..1).
    pub share: f32,
    /// Cresce em manchas em vez de espalhada (0..1).
    pub clustering: f32,
    pub head_length: f32,
    pub head_width: f32,
    pub head_color: Color,
    /// 0: a cabeça é uma espiga, um triângulo; para 1 abre numa cabeça
    /// redonda virada para a câmara (margarida, papoula). Só com a feature
    /// `fork`.
    #[cfg(feature = "fork")]
    pub head_shape: f32,
    /// Cor do miolo da cabeça redonda. Só com a feature `fork`.
    #[cfg(feature = "fork")]
    pub heart_color: Color,
    /// Quanto do raio da cabeça redonda o miolo ocupa (0..1). Só com a
    /// feature `fork`.
    #[cfg(feature = "fork")]
    pub heart: f32,
    /// O quanto a espiga incha num fuso direito ao longo do caule (0 = o
    /// triângulo do upstream; para 1, larga ao meio e em bico nas pontas —
    /// uma espiga de trigo). Não faz nada numa cabeça redonda. Só com a
    /// feature `fork`.
    #[cfg(feature = "fork")]
    pub head_bulge: f32,
    /// Número de pétalas esculpidas numa flor (0 = disco liso, 4–12 = pétalas
    /// recortadas em silhueta e sombreadas com vincos e garganta). Só com a
    /// feature `fork`.
    #[cfg(feature = "fork")]
    pub petals: u32,
    /// Profundidade da taça 3D da flor (0 = aberta, 1 = cálice fundo voltado ao
    /// céu como botão-de-ouro ou papoula). Só com a feature `fork`.
    #[cfg(feature = "fork")]
    pub head_cup: f32,
    /// Andares de uma espiga floral em verticilos ao longo do caule (0 = off,
    /// 1–4 = alfazema, sálvia, dedaleira). Ativo com `head_shape == 0`. Só com
    /// a feature `fork`.
    #[cfg(feature = "fork")]
    pub head_tiers: u32,
    /// Silhueta botânica de folha/fronde: 0 = lâmina de capim (larga na raiz),
    /// 1 = folha com pecíolo fino na raiz, barriga larga ao meio e ponta fina
    /// (trevo, fetos, sub-bosque). Só com a feature `fork`.
    #[cfg(feature = "fork")]
    pub leaf_taper: f32,
}

impl Default for GrassPlantSpec {
    fn default() -> Self {
        Self {
            height: Vec2::new(0.32, 0.44),
            #[cfg(feature = "fork")]
            height_bias: 0.0,
            width: 0.03,
            lean: 0.15,
            droop: 0.0,
            stiffness: 0.35,
            root_occlusion: 0.40,
            twist: 0.0,
            fold: 0.0,
            root_color: Color::linear_rgb(0.30, 0.42, 0.16),
            tip_color: Color::linear_rgb(0.86, 0.84, 0.70),
            translucency: 0.55,
            specular: 0.20,
            share: 0.03,
            clustering: 0.0,
            head_length: 0.0,
            head_width: 0.03,
            head_color: Color::linear_rgb(0.88, 0.84, 0.62),
            #[cfg(feature = "fork")]
            head_shape: 0.0,
            #[cfg(feature = "fork")]
            heart_color: Color::srgb(0.95, 0.82, 0.30),
            #[cfg(feature = "fork")]
            heart: 0.0,
            #[cfg(feature = "fork")]
            head_bulge: 0.0,
            #[cfg(feature = "fork")]
            petals: 0,
            #[cfg(feature = "fork")]
            head_cup: 0.0,
            #[cfg(feature = "fork")]
            head_tiers: 0,
            #[cfg(feature = "fork")]
            leaf_taper: 0.0,
        }
    }
}

/// Paleta de um bioma: o que o `bevy_grass` desenha e onde.
///
/// Os campos a mais que o renderer não tinha em 2026-11-15 (rigidez, torção,
/// dobragem, manchas, tufos…) têm por omissão os valores que o
/// [`style_from_spec`] endurecia nessa altura: uma paleta antiga, escrita sem
/// eles, desenhou sempre igual. Cada espécie em `species` tem de caber no
/// limite do renderer (16 por campo, a própria incluída).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone, PartialEq)]
#[type_path = "bevy_ext_grass"]
pub struct GrassStyleSpec {
    /// Id do bioma (o `GrassFieldLayout`/`GrassTerrain` usa o mesmo).
    pub biome: u16,
    /// Talos por m² a densidade 100%.
    pub density: f32,
    /// Altura mais curta e mais alta (m).
    pub height: Vec2,
    /// Como a altura é tirada entre a curta e a alta (−1…1; 0 espalha por
    /// igual, para 1 a maioria fica curta). Só com a feature `fork`.
    #[cfg(feature = "fork")]
    pub height_bias: f32,
    /// Largura do talo à raiz (m).
    pub width: f32,
    /// Inclinação em repouso, fração da altura.
    pub lean: f32,
    /// Arco do talo, 0..1.
    pub droop: f32,
    /// Resistência ao vento, 0 (mole) a 1 (rígido).
    pub stiffness: f32,
    /// Torção ao longo do talo, em voltas na ponta.
    pub twist: f32,
    /// Dobragem ao meio (0 aberta, 1 em V).
    pub fold: f32,
    /// Silhueta de folha/fronde na lâmina base (0 = capim, 1 = folha). Só com
    /// a feature `fork`.
    #[cfg(feature = "fork")]
    pub leaf_taper: f32,
    pub root_color: Color,
    pub tip_color: Color,
    /// Cor seca (manchas, pontas secas).
    pub dry_color: Color,
    pub translucency: f32,
    pub specular: f32,
    /// Quanto a raiz é mais escura (0..1).
    pub root_occlusion: f32,
    /// Cor do chão que se vê na base dos talos.
    pub ground_color: Color,
    /// Quanto a base dos talos se funde com o chão (0..1).
    pub ground_amount: f32,
    /// Quanto o vento move este campo (1 = normal, >1 = crista exposta).
    pub wind_scale: f32,
    /// Quanto as manchas de `dry_color` tomam conta da cor (0..1).
    pub patch_amount: f32,
    /// Tamanho das manchas de cor (m).
    pub patch_size: f32,
    /// Quanto os topos secam para o palha (0..1).
    pub dry_tips: f32,
    /// Fração de talos mortos, cor de palha (0..1).
    pub dead_share: f32,
    /// Quanto os talos se juntam em tufos (0..1).
    pub tufts: f32,
    /// Distância entre tufos (m).
    pub tuft_spacing: f32,
    /// Fração do chão deixado à mostra, em manchas (0..1).
    pub bare_share: f32,
    /// Tamanho das manchas desnudadas (m).
    pub bare_patch_size: f32,
    /// Quanto os talos tomam as manchas de relva alta e baixa (0..1). Só com
    /// a feature `fork`.
    #[cfg(feature = "fork")]
    pub height_patches: f32,
    /// Tamanho das manchas de altura (m). Só com a feature `fork`.
    #[cfg(feature = "fork")]
    pub height_patch_size: f32,
    pub species: Vec<GrassPlantSpec>,
}

impl Default for GrassStyleSpec {
    fn default() -> Self {
        Self {
            biome: 0,
            density: 18.0,
            height: Vec2::new(0.33, 0.62),
            #[cfg(feature = "fork")]
            height_bias: 0.0,
            width: 0.056,
            lean: 0.15,
            droop: 0.22,
            stiffness: 0.35,
            twist: 0.0,
            fold: 0.0,
            #[cfg(feature = "fork")]
            leaf_taper: 0.0,
            root_color: Color::linear_rgb(0.045, 0.082, 0.032),
            tip_color: Color::linear_rgb(0.235, 0.310, 0.118),
            dry_color: Color::linear_rgb(0.370, 0.320, 0.140),
            translucency: 0.55,
            specular: 0.25,
            root_occlusion: 0.55,
            ground_color: Color::linear_rgb(0.12, 0.11, 0.05),
            ground_amount: 0.30,
            wind_scale: 1.0,
            patch_amount: 0.25,
            patch_size: 16.0,
            dry_tips: 0.26,
            dead_share: 0.04,
            tufts: 0.40,
            tuft_spacing: 0.55,
            bare_share: 0.06,
            bare_patch_size: 2.0,
            #[cfg(feature = "fork")]
            height_patches: 0.0,
            #[cfg(feature = "fork")]
            height_patch_size: 8.0,
            species: Vec::new(),
        }
    }
}

/// A lâmina que o `bevy_grass` desenha para uma planta, com a oclusão da raiz
/// dada (a paleta e as suas espécies usam valores diferentes).
///
/// O `..MEADOW.blade` só lá está para o pacote publicado: sem a feature
/// `fork`, dentro deste workspace, o `GrassBlade` é ainda o do fork (tem
/// `height_bias`) e o spec não o autora.
#[cfg_attr(feature = "fork", allow(clippy::needless_update))]
fn plant_blade(plant: &GrassPlantSpec, root_occlusion: f32) -> GrassBlade {
    GrassBlade {
        height: plant.height,
        width: plant.width,
        lean: plant.lean,
        stiffness: plant.stiffness,
        root_color: plant.root_color,
        tip_color: plant.tip_color,
        root_occlusion,
        translucency: plant.translucency,
        specular: plant.specular,
        twist: plant.twist,
        droop: plant.droop,
        fold: plant.fold,
        head_length: plant.head_length,
        head_width: plant.head_width,
        head_color: plant.head_color,
        #[cfg(feature = "fork")]
        height_bias: plant.height_bias,
        #[cfg(feature = "fork")]
        head_shape: plant.head_shape,
        #[cfg(feature = "fork")]
        heart_color: plant.heart_color,
        #[cfg(feature = "fork")]
        heart: plant.heart,
        #[cfg(feature = "fork")]
        head_bulge: plant.head_bulge,
        #[cfg(feature = "fork")]
        petals: plant.petals,
        #[cfg(feature = "fork")]
        head_cup: plant.head_cup,
        #[cfg(feature = "fork")]
        head_tiers: plant.head_tiers,
        #[cfg(feature = "fork")]
        leaf_taper: plant.leaf_taper,
        ..GrassStyle::MEADOW.blade
    }
}

/// Converte uma paleta autorada no `GrassStyle` que o renderer consume.
///
/// Tudo o que o spec autora chega ao estilo; o que ele não tem (bandas de
/// toon, cabeça da lâmina própria) fica o do `MEADOW`.
#[must_use]
pub fn style_from_spec(spec: &GrassStyleSpec) -> GrassStyle {
    let base = GrassStyle::MEADOW;
    let own = GrassPlantSpec {
        height: spec.height,
        width: spec.width,
        lean: spec.lean,
        droop: spec.droop,
        stiffness: spec.stiffness,
        twist: spec.twist,
        fold: spec.fold,
        root_color: spec.root_color,
        tip_color: spec.tip_color,
        translucency: spec.translucency,
        specular: spec.specular,
        #[cfg(feature = "fork")]
        height_bias: spec.height_bias,
        #[cfg(feature = "fork")]
        leaf_taper: spec.leaf_taper,
        ..Default::default()
    };
    let blade = plant_blade(&own, spec.root_occlusion);
    let species: Vec<GrassSpecies> = spec
        .species
        .iter()
        .map(|plant| GrassSpecies {
            share: plant.share,
            clustering: plant.clustering,
            blade: plant_blade(plant, plant.root_occlusion),
        })
        .collect();
    let mut variation = base.variation;
    variation.patch_color = spec.dry_color;
    variation.patch_amount = spec.patch_amount;
    variation.patch_size = spec.patch_size;
    variation.dry_tips = spec.dry_tips;
    variation.dead_share = spec.dead_share;
    variation.tufts = spec.tufts;
    variation.tuft_spacing = spec.tuft_spacing;
    variation.bare_share = spec.bare_share;
    variation.bare_patch_size = spec.bare_patch_size;
    #[cfg(feature = "fork")]
    {
        variation.height_patches = spec.height_patches;
        variation.height_patch_size = spec.height_patch_size;
    }
    GrassStyle {
        blade,
        density: spec.density.max(0.0),
        variation,
        ground_tint: GroundTint {
            color: spec.ground_color,
            amount: spec.ground_amount,
        },
        toon_bands: base.toon_bands,
        species: species.into(),
    }
}

/// Regista os tipos autoráveis. Adicionar no jogo e na extensão do Jackdaw.
pub struct GrassSettingsSpecPlugin;

impl Plugin for GrassSettingsSpecPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<GrassQualitySpec>()
            .register_type::<GrassSettingsSpec>()
            .register_type::<GrassPlantSpec>()
            .register_type::<GrassStyleSpec>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_maps_to_upstream() {
        assert_eq!(GrassQuality::from(GrassQualitySpec::Low), GrassQuality::Low);
        assert_eq!(
            GrassQuality::from(GrassQualitySpec::Medium),
            GrassQuality::Medium
        );
        assert_eq!(
            GrassQuality::from(GrassQualitySpec::High),
            GrassQuality::High
        );
        assert_eq!(
            GrassQuality::from(GrassQualitySpec::Ultra),
            GrassQuality::Ultra
        );
    }

    #[test]
    fn style_spec_carries_colors_and_species() {
        let mut spec = GrassStyleSpec {
            biome: 3,
            density: 12.0,
            height: Vec2::new(0.2, 0.4),
            root_color: Color::linear_rgb(0.1, 0.2, 0.1),
            tip_color: Color::linear_rgb(0.3, 0.5, 0.2),
            ..Default::default()
        };
        spec.species.push(GrassPlantSpec {
            share: 0.05,
            head_length: 0.02,
            ..Default::default()
        });
        let style = style_from_spec(&spec);
        assert_eq!(style.density, 12.0);
        assert_eq!(style.blade.height, Vec2::new(0.2, 0.4));
        assert_eq!(style.blade.root_color, Color::linear_rgb(0.1, 0.2, 0.1));
        assert_eq!(style.species.len(), 1);
        assert_eq!(style.species[0].share, 0.05);
        assert_eq!(style.species[0].blade.head_length, 0.02);
    }

    /// Sem os campos novos, a paleta desenha o que desenhava quando a
    /// variação e a rigidez estavam endurecidas no `style_from_spec`.
    #[test]
    fn a_palette_without_the_new_fields_keeps_its_look() {
        let style = style_from_spec(&GrassStyleSpec::default());
        assert_eq!(style.blade.stiffness, 0.35);
        assert_eq!(style.blade.root_occlusion, 0.55);
        assert_eq!((style.blade.twist, style.blade.fold), (0.0, 0.0));
        let variation = style.variation;
        assert_eq!(variation.patch_amount, 0.25);
        assert_eq!(variation.patch_size, 16.0);
        assert_eq!(variation.dry_tips, 0.26);
        assert_eq!(variation.dead_share, 0.04);
        assert_eq!(variation.tufts, 0.40);
        assert_eq!(variation.tuft_spacing, 0.55);
        assert_eq!(variation.bare_share, 0.06);
        assert_eq!(variation.bare_patch_size, 2.0);
        assert_eq!(variation.patch_color, GrassStyleSpec::default().dry_color);
        assert_eq!(style.toon_bands, GrassStyle::MEADOW.toon_bands);
        let mut spec = GrassStyleSpec::default();
        spec.species.push(GrassPlantSpec::default());
        let plant = style_from_spec(&spec).species[0].blade;
        assert_eq!(plant.stiffness, 0.35);
        assert_eq!(plant.root_occlusion, 0.40);
        assert_eq!((plant.translucency, plant.specular), (0.55, 0.20));
    }

    /// O que a paleta autora em rigidez, forma e variação chega ao estilo.
    #[test]
    fn variation_and_shape_reach_the_style() {
        let spec = GrassStyleSpec {
            stiffness: 0.8,
            twist: 0.3,
            fold: 0.5,
            root_occlusion: 0.2,
            patch_amount: 0.6,
            patch_size: 5.0,
            dry_tips: 0.5,
            dead_share: 0.1,
            tufts: 0.8,
            tuft_spacing: 0.3,
            bare_share: 0.2,
            bare_patch_size: 4.0,
            species: vec![GrassPlantSpec {
                stiffness: 0.9,
                twist: 0.1,
                fold: 0.2,
                ..Default::default()
            }],
            ..Default::default()
        };
        let style = style_from_spec(&spec);
        assert_eq!(
            (style.blade.stiffness, style.blade.twist, style.blade.fold),
            (0.8, 0.3, 0.5)
        );
        assert_eq!(style.blade.root_occlusion, 0.2);
        let variation = style.variation;
        assert_eq!((variation.patch_amount, variation.patch_size), (0.6, 5.0));
        assert_eq!((variation.dry_tips, variation.dead_share), (0.5, 0.1));
        assert_eq!((variation.tufts, variation.tuft_spacing), (0.8, 0.3));
        assert_eq!(
            (variation.bare_share, variation.bare_patch_size),
            (0.2, 4.0)
        );
        let plant = style.species[0].blade;
        assert_eq!((plant.stiffness, plant.twist, plant.fold), (0.9, 0.1, 0.2));
    }

    /// Com a feature `fork`, o enviesamento da altura, as manchas de altura e
    /// as cabeças redondas chegam ao estilo (o `vendor/bevy_grass` é que os
    /// desenha).
    #[cfg(feature = "fork")]
    #[test]
    fn fork_fields_reach_the_style() {
        let spec = GrassStyleSpec {
            height_bias: 0.4,
            height_patches: 0.7,
            height_patch_size: 3.0,
            leaf_taper: 0.25,
            species: vec![GrassPlantSpec {
                height_bias: -0.5,
                head_length: 0.12,
                head_shape: 1.0,
                heart_color: Color::srgb(0.95, 0.75, 0.15),
                heart: 0.4,
                head_bulge: 0.6,
                petals: 5,
                head_cup: 0.45,
                head_tiers: 3,
                leaf_taper: 0.85,
                ..Default::default()
            }],
            ..Default::default()
        };
        let style = style_from_spec(&spec);
        assert_eq!(style.blade.height_bias, 0.4);
        assert_eq!(style.blade.leaf_taper, 0.25);
        assert_eq!(style.variation.height_patches, 0.7);
        assert_eq!(style.variation.height_patch_size, 3.0);
        let plant = style.species[0].blade;
        assert_eq!(plant.height_bias, -0.5);
        assert_eq!(
            (
                plant.head_length,
                plant.head_shape,
                plant.heart,
                plant.head_bulge,
                plant.petals,
                plant.head_cup,
                plant.head_tiers,
                plant.leaf_taper,
            ),
            (0.12, 1.0, 0.4, 0.6, 5, 0.45, 3, 0.85)
        );
        assert_eq!(plant.heart_color, Color::srgb(0.95, 0.75, 0.15));
        // E uma paleta sem eles fica no neutro do fork.
        let plain = style_from_spec(&GrassStyleSpec::default());
        assert_eq!(plain.blade.height_bias, 0.0);
        assert_eq!(plain.blade.head_shape, 0.0);
        assert_eq!(plain.variation.height_patches, 0.0);
        assert!(plain.variation.height_patch_size > 0.0);
    }

    #[test]
    fn settings_spec_shadow_mode() {
        let mut spec = GrassSettingsSpec::default();
        assert_eq!(spec.shadows_mode(), GrassShadows::Near);
        spec.shadows = false;
        assert_eq!(spec.shadows_mode(), GrassShadows::Off);
    }
}
