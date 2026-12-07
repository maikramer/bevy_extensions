//! Predefinições de ponte: o que um [`BridgeSpec`] referencia por chave.
//!
//! Cada predefinição é um [`BridgeStyle`] — uma entidade de
//! `world/settings/bridges.bsn` sem `WorldNode`, editável campo a campo no
//! inspector do Jackdaw. As duas pré-definidas aqui são os valores com que
//! esse ficheiro é gerado; o jogo só precisa das chaves.
//!
//! As medidas vêm das referências do Vael (`art/concepts/arquipelago_pontes_
//! corda.jpg` para a ponte de cordas; a Ponte da Ribeira de Discórdia para a
//! de vigas) e da arte de *Ofício Talhado* (`docs/ART.md`).

use std::sync::OnceLock;

use bevy::prelude::*;
use bevy_ext_fence::Timber;
use bevy_ext_scene::BridgeSpec;

/// Tipo de ponte — que peças a linha gera.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[reflect(Default, Debug, Clone, Hash, PartialEq)]
#[type_path = "bevy_ext_footbridge"]
pub enum BridgeKind {
    /// Tabuleiro de tábuas soltas que pende, varas por baixo e cordas de
    /// bordado entre moirões (a ponte do arquipélago).
    #[default]
    Rope,
    /// Tabuleiro de tábuas sobre vigas, travessões de bordo, guarda-corpos de
    /// travessas e pilares (a ponte da vila).
    Plank,
}

impl BridgeKind {
    /// Todos os tipos, pela ordem das predefinições.
    pub const ALL: [BridgeKind; 2] = [BridgeKind::Rope, BridgeKind::Plank];

    /// A chave do `bridge-kind`.
    pub fn key(self) -> &'static str {
        match self {
            BridgeKind::Rope => "rope",
            BridgeKind::Plank => "plank",
        }
    }

    /// Lê a chave do `bridge-kind` (sem distinção de maiúsculas).
    pub fn from_key(key: &str) -> Option<Self> {
        let key = key.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

/// Predefinição de ponte: todas as regras, em metros.
///
/// Numa [`Timber`] de tábua, `width` é o vai ao longo do eixo da ponte e
/// `depth` a espessura; nas longarinas e travessões, `width` é a dimensão
/// de através e `depth` a altura.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "bevy_ext_footbridge"]
pub struct BridgeStyle {
    /// Chave que o `bridge-style` referencia.
    pub key: String,
    /// Nome legível (inspector, painel do editor).
    pub label: String,
    pub kind: BridgeKind,
    /// Largura do tabuleiro (m): nas cordas, entre os eixos dos moirões; nas
    /// vigas, até à face de fora dos travessões de bordo.
    pub width: f32,
    /// Flecha do tabuleiro ao meio do vão, como fracção do vão: positivo
    /// levanta (arco), negativo pende (cordas).
    pub rise: f32,
    /// Altura do tabuleiro sobre o chão nas pontas (m).
    pub end_lift: f32,
    /// A tábua do tabuleiro, de través.
    pub plank: Timber,
    /// Comprimento da tábua, mínimo e máximo (m): cada tábua sorteia dentro.
    pub plank_length: Vec2,
    /// Vão entre tábuas (m).
    pub plank_gap: f32,
    /// Guinada ao acaso de cada tábua (graus).
    pub plank_yaw_deg: f32,
    /// A longarina sob as tábuas: vara nas cordas, viga nas pontes de vigas.
    pub stringer: Timber,
    /// Vigas por tabuleiro (2 ou 3); nas cordas são sempre duas varas.
    pub stringers: u32,
    /// Cordas: quanto cada vara está para dentro da borda do tabuleiro (m).
    pub stringer_inset: f32,
    /// Travessão de bordo (só as vigas); `depth` é a altura de fora a fora.
    pub kerb: Timber,
    /// Quanto o travessão de bordo sobe acima do tabuleiro (m).
    pub kerb_height: f32,
    /// Moirão (cordas) ou poste do guarda-corpos (vigas).
    pub post: Timber,
    /// Moirões das pontas e de amarração mais fortes (×).
    pub corner_scale: f32,
    /// Distância máxima entre moirões (m); o último vão divide-se por igual.
    /// Zero: sem moirões — nem cordas, nem guarda-corpo (o cais).
    pub post_spacing: f32,
    /// Do tabuleiro (ou do topo do travessão) ao topo do moirão (m).
    pub rail_height: f32,
    /// Cordas: quanto o moirão desce abaixo do tabuleiro (m).
    pub post_bury: f32,
    /// Inclinação ao acaso de cada moirão (graus).
    pub post_tilt_deg: f32,
    /// Altura de cada corda como fracção de [`Self::rail_height`]; o
    /// último é o bordeado, por cima do moirão.
    pub rope_heights: Vec<f32>,
    /// A corda (diâmetro).
    pub rope: Timber,
    /// Flecha das cordas como fracção do vão entre moirões.
    pub rope_sag: f32,
    /// Quanto o moirão de amarração recua para dentro da margem (m).
    pub anchor_setback: f32,
    /// Quanto o moirão de amarração é mais alto que os da ponte (m).
    pub anchor_extra: f32,
    /// Altura de cada travessa do guarda-corpo como fracção de
    /// [`Self::rail_height`] (só as vigas).
    pub rail_heights: Vec<f32>,
    /// A travessa do guarda-corpo (só as vigas).
    pub rail: Timber,
    /// Quanto a travessa sai da face do poste (espigão e morta).
    pub tenon: f32,
    /// Vigas: distância máxima entre pilares ao longo do vão (m); 0 = só nas
    /// juntas da linha.
    pub pier_spacing: f32,
    /// A estaca dos pilares (só as vigas).
    pub pile: Timber,
    /// O mínimo que uma estaca desce quando não há chão debaixo (m).
    pub pile_min_len: f32,
    /// Conjunto de texturas do pool (`assets/textures/<conjunto>/`).
    pub material: String,
    /// Conjunto das cordas; vazio = o mesmo.
    pub secondary_material: String,
    /// Metros por repetição da textura, ao longo do veio.
    pub tile_m: f32,
    /// Altura do desgaste de base nas estacas (terra e líquen).
    pub weather_height: f32,
    /// Tinta do desgaste de base (multiplica o albedo).
    pub weather_tint: Color,
    /// Variação de tom entre peças (±, linear).
    pub tint_spread: f32,
    /// Semente base da variação; soma à chave da ponte.
    pub seed: u32,
}

impl Default for BridgeStyle {
    fn default() -> Self {
        beam_plank()
    }
}

/// A ponte de cordas do arquipélago: tábuas soltas que pendem, varas por
/// baixo, moirões talhados com duas cordas por lado e amarrações na margem.
pub fn rope_plank() -> BridgeStyle {
    BridgeStyle {
        key: "rope_plank".into(),
        label: "Ponte de cordas".into(),
        kind: BridgeKind::Rope,
        width: 1.2,
        rise: -0.045,
        end_lift: 0.0,
        plank: Timber::hewn(0.24, 0.06, 0.3),
        plank_length: Vec2::new(1.12, 1.22),
        plank_gap: 0.075,
        plank_yaw_deg: 1.8,
        stringer: Timber::round(0.07, 7),
        stringers: 2,
        stringer_inset: 0.17,
        kerb: Timber::hewn(0.22, 0.28, 0.2),
        kerb_height: 0.0,
        post: Timber::hewn(0.09, 0.09, 0.3),
        corner_scale: 1.15,
        post_spacing: 3.0,
        rail_height: 1.0,
        post_bury: 0.3,
        post_tilt_deg: 2.5,
        rope_heights: vec![0.5, 1.0],
        rope: Timber::round(0.034, 6),
        rope_sag: 0.1,
        anchor_setback: 1.5,
        anchor_extra: 0.45,
        rail_heights: Vec::new(),
        rail: Timber::hewn(0.12, 0.08, 0.2),
        tenon: 0.0,
        pier_spacing: 0.0,
        pile: Timber::round(0.16, 8),
        pile_min_len: 2.0,
        material: "wood_sun_bleached".into(),
        secondary_material: "rope_hemp".into(),
        tile_m: 1.2,
        weather_height: 0.34,
        weather_tint: Color::srgb(0.56, 0.54, 0.42),
        tint_spread: 0.085,
        seed: 71207,
    }
}

/// A ponte da vila (Ponte da Ribeira): tábuas sobre vigas com travessões de
/// bordo, guarda-corpo de duas travessas e pilares de estacas.
pub fn beam_plank() -> BridgeStyle {
    BridgeStyle {
        key: "beam_plank".into(),
        label: "Ponte de tábuas".into(),
        kind: BridgeKind::Plank,
        width: 3.6,
        rise: 0.04,
        end_lift: 0.0,
        plank: Timber::hewn(0.26, 0.06, 0.16),
        plank_length: Vec2::new(3.54, 3.6),
        plank_gap: 0.012,
        plank_yaw_deg: 0.5,
        stringer: Timber::hewn(0.2, 0.26, 0.2),
        stringers: 3,
        stringer_inset: 0.45,
        kerb: Timber::hewn(0.22, 0.28, 0.2),
        kerb_height: 0.22,
        post: Timber::hewn(0.15, 0.15, 0.22),
        corner_scale: 1.2,
        post_spacing: 2.6,
        rail_height: 1.05,
        post_bury: 0.0,
        post_tilt_deg: 1.2,
        rope_heights: Vec::new(),
        rope: Timber::round(0.034, 6),
        rope_sag: 0.0,
        anchor_setback: 0.0,
        anchor_extra: 0.0,
        rail_heights: vec![0.42, 1.0],
        rail: Timber::hewn(0.12, 0.08, 0.2),
        tenon: 0.065,
        pier_spacing: 7.0,
        pile: Timber::round(0.2, 8),
        pile_min_len: 2.0,
        material: "wood_oak_hewn".into(),
        secondary_material: String::new(),
        tile_m: 1.2,
        weather_height: 0.34,
        weather_tint: Color::srgb(0.56, 0.54, 0.42),
        tint_spread: 0.095,
        seed: 42217,
    }
}

/// O cais do arquipélago: tábuas sobre vigas e estacas, sem guarda-corpo —
/// o passadiço onde amarram os batéis. As estacas são de madeira alcatroada
/// (o segundo conjunto); o tabuleiro, em madeira-sol.
pub fn jetty_plank() -> BridgeStyle {
    BridgeStyle {
        key: "jetty_plank".into(),
        label: "Cais de tábuas".into(),
        kind: BridgeKind::Plank,
        width: 2.2,
        rise: 0.0,
        end_lift: 0.0,
        plank: Timber::hewn(0.24, 0.05, 0.16),
        plank_length: Vec2::new(2.14, 2.2),
        plank_gap: 0.02,
        plank_yaw_deg: 0.8,
        stringer: Timber::hewn(0.16, 0.2, 0.2),
        stringers: 2,
        stringer_inset: 0.3,
        // Um lamego baixo ao longo da borda: nada onde se apanhe o pé.
        kerb: Timber::hewn(0.12, 0.1, 0.2),
        kerb_height: 0.07,
        post: Timber::hewn(0.14, 0.14, 0.2),
        corner_scale: 1.0,
        // Sem moirões: não há guarda-corpo.
        post_spacing: 0.0,
        rail_height: 1.0,
        post_bury: 0.0,
        post_tilt_deg: 0.0,
        rope_heights: Vec::new(),
        rope: Timber::round(0.034, 6),
        rope_sag: 0.0,
        anchor_setback: 0.0,
        anchor_extra: 0.0,
        rail_heights: Vec::new(),
        rail: Timber::hewn(0.12, 0.08, 0.2),
        tenon: 0.0,
        pier_spacing: 3.5,
        pile: Timber::round(0.18, 8),
        pile_min_len: 2.5,
        material: "wood_sun_bleached".into(),
        secondary_material: "wood_swamp_tar".into(),
        tile_m: 1.2,
        weather_height: 0.6,
        weather_tint: Color::srgb(0.42, 0.40, 0.34),
        tint_spread: 0.085,
        seed: 31913,
    }
}

/// As pré-definidas, pela ordem do painel.
pub fn presets() -> Vec<BridgeStyle> {
    vec![rope_plank(), beam_plank(), jetty_plank()]
}

/// As pré-definidas do crate, partilhadas (uma alocação).
fn builtin() -> &'static [BridgeStyle] {
    static PRESETS: OnceLock<Vec<BridgeStyle>> = OnceLock::new();
    PRESETS.get_or_init(presets)
}

/// A predefinição de uma chave (sem distinção de maiúsculas): primeiro as do
/// mundo, depois as do crate — um mundo sem `bridges.bsn` ainda resolve.
pub fn find<'a>(styles: &'a [BridgeStyle], key: &str) -> Option<&'a BridgeStyle> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    styles
        .iter()
        .find(|style| style.key.eq_ignore_ascii_case(key))
        .or_else(|| builtin().iter().find(|style| style.key.eq_ignore_ascii_case(key)))
}

impl BridgeStyle {
    /// A superfície comum às peças (o [`bevy_ext_fence`] faz a malha com ela).
    pub fn surface(&self) -> bevy_ext_fence::mesh::Surface {
        bevy_ext_fence::mesh::Surface {
            tile_m: self.tile_m,
            weather_height: self.weather_height,
            weather_tint: self.weather_tint,
        }
    }

    /// A distância máxima entre moirões da ponte — ou entre pilares, quando a
    /// predefinição os tem e eles são os mais raros.
    fn spacing(&mut self, spacing: f32) {
        if self.kind == BridgeKind::Plank && self.pier_spacing > 0.0 {
            self.pier_spacing = spacing.max(1.0);
        } else {
            self.post_spacing = spacing.max(0.5);
        }
    }
}

/// A predefinição com as sobreposições da ponte (`bridge-kind`, `bridge-width`,
/// `bridge-rise`, `bridge-end-lift`, `bridge-spacing`, `bridge-material`,
/// `bridge-seed`).
pub fn resolve(spec: &BridgeSpec, style: &BridgeStyle) -> BridgeStyle {
    let mut out = style.clone();
    if let Some(kind) = spec.kind.as_deref().and_then(BridgeKind::from_key) {
        out.kind = kind;
    }
    if let Some(width) = spec.width {
        out.width = width.clamp(0.4, 12.0);
    }
    // Mais do que um quinto do vão é outra coisa que não uma ponte.
    if let Some(rise) = spec.rise {
        out.rise = rise.clamp(-0.2, 0.2);
    }
    if let Some(lift) = spec.end_lift {
        out.end_lift = lift.clamp(-2.0, 6.0);
    }
    if let Some(spacing) = spec.spacing {
        out.spacing(spacing.max(0.5));
    }
    if let Some(material) = &spec.material {
        out.material = material.clone();
    }
    if let Some(seed) = spec.seed {
        out.seed = seed;
    }
    out
}

/// Definições globais das pontes (uma por mundo).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default, Debug, Clone)]
#[type_path = "bevy_ext_footbridge"]
pub struct BridgeSettings {
    /// Chave usada quando a ponte não traz `bridge-style`.
    pub default_style: String,
    /// Raiz dos conjuntos de texturas (URL do pool).
    pub materials_root: String,
    /// Quantas pontes gerar por frame no máximo.
    pub batch: u32,
}

impl Default for BridgeSettings {
    fn default() -> Self {
        Self {
            default_style: "beam_plank".into(),
            materials_root: "/assets/textures/".into(),
            batch: 4,
        }
    }
}

impl BridgeSettings {
    /// URL de um mapa de um conjunto (`albedo`, `normal`, `orm`, `depth`).
    pub fn texture(&self, set: &str, map: &str) -> String {
        format!(
            "{}{}/{map}.ktx2",
            self.materials_root,
            set.trim().trim_end_matches('/')
        )
    }
}

/// Regista os tipos para reflexão (jogo, loader e editor).
pub struct BridgeSettingsPlugin;

impl Plugin for BridgeSettingsPlugin {
    fn build(&self, app: &mut App) {
        // As peças de madeira são as das cercas: os tipos delas têm de estar
        // registados para o inspector ler uma predefinição. O `BridgeSpec` é
        // do `bevy_ext_scene` e regista-o quem usa o contrato (o `SceneSpecPlugin`
        // do anfitrião — acrescentá-lo aqui rebentava o arranque do Vael, que
        // já o tem: o Bevy recusa plugins duplicados).
        if !app.is_plugin_added::<bevy_ext_fence::FenceSettingsPlugin>() {
            app.add_plugins(bevy_ext_fence::FenceSettingsPlugin);
        }
        app.register_type::<BridgeStyle>().register_type::<BridgeSettings>().register_type::<BridgeKind>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_preset_tem_a_chave_e_o_tipo_do_nome() {
        let all = presets();
        assert_eq!(all.len(), 3);
        for style in &all {
            assert_eq!(BridgeKind::from_key(style.kind.key()), Some(style.kind));
            // Sem `bridges.bsn` no mundo, as chaves do crate resolvem na mesma.
            assert!(find(&[], &style.key).is_some());
        }
        assert_eq!(BridgeKind::from_key("PLANK "), Some(BridgeKind::Plank));
        assert_eq!(BridgeKind::from_key("arco"), None);
        assert!(BridgeKind::from_key("rope_plank").is_none(), "a chave da predefinição não é o tipo");
        assert!(find(&[], "").is_none());
        let custom = BridgeStyle {
            key: "vau".into(),
            ..rope_plank()
        };
        assert_eq!(find(std::slice::from_ref(&custom), "VAU").unwrap().key, "vau");
    }

    #[test]
    fn as_sobreposicoes_da_ponte_ganham() {
        let rope = rope_plank();
        let spec = BridgeSpec {
            points: "0 0 7 0".into(),
            width: Some(4.0),
            rise: Some(0.9),
            end_lift: Some(-9.0),
            spacing: Some(0.1),
            material: Some("wood_swamp_tar".into()),
            ..Default::default()
        };
        let resolved = resolve(&spec, &rope);
        assert_eq!(resolved.kind, BridgeKind::Rope, "o tipo é o da predefinição");
        assert_eq!(resolved.width, 4.0);
        assert_eq!(resolved.rise, 0.2, "a flecha para antes de ser outra coisa");
        assert_eq!(resolved.end_lift, -2.0);
        // Nas cordas a distância pedida é a dos moirões.
        assert_eq!(resolved.post_spacing, 0.5, "e nunca abaixo de meio metro");
        assert_eq!(resolved.material, "wood_swamp_tar");
        assert_eq!(resolved.key, rope.key);
        // Nas vigas com pilares é a dos pilares.
        let spec = BridgeSpec {
            points: "0 0 7 0".into(),
            kind: Some("PLANK".into()),
            spacing: Some(4.0),
            ..Default::default()
        };
        let resolved = resolve(&spec, &rope);
        assert_eq!(resolved.kind, BridgeKind::Plank);
        // A predefinição de cordas não tem pilares: fica a dos moirões.
        assert_eq!(resolved.pier_spacing, 0.0);
        assert_eq!(resolved.post_spacing, 4.0);
        let resolved = resolve(&spec, &beam_plank());
        assert_eq!(resolved.pier_spacing, 4.0);
        assert_eq!(resolved.post_spacing, beam_plank().post_spacing);
        // No cais a distância é sempre a das estacas.
        let resolved = resolve(&spec, &jetty_plank());
        assert_eq!(resolved.pier_spacing, 4.0);
        assert_eq!(resolved.post_spacing, 0.0);
    }

    #[test]
    fn a_flecha_negativa_pende_e_a_positiva_levanta() {
        assert!(rope_plank().rise < 0.0, "a ponte de cordas pende");
        assert!(beam_plank().rise > 0.0, "a ponte da vila é em arco");
    }

    #[test]
    fn sem_sobreposicao_e_a_predefinicao() {
        let style = beam_plank();
        assert_eq!(resolve(&BridgeSpec::default(), &style), style);
    }

    #[test]
    fn as_medidas_das_predefinicoes_sao_coerentes() {
        for style in presets() {
            let s = &style;
            assert!(s.width > 0.4 && s.width < 12.0, "{}", s.key);
            assert!(s.post_spacing == 0.0 || (0.4..8.0).contains(&s.post_spacing), "{}", s.key);
            assert!(s.rail_height > 0.5 && s.rail_height < 2.0, "{}", s.key);
            assert!(s.plank_gap > 0.0 && s.plank_gap < s.plank.width, "{}", s.key);
            assert!(s.plank_length.x <= s.plank_length.y, "{}: mínimo e máximo", s.key);
            // A última corda é o bordeado: por cima do moirão.
            for h in &s.rope_heights {
                assert!(*h > 0.05 && *h <= 1.0 + 1e-6, "{}: {h}", s.key);
            }
            for h in &s.rail_heights {
                assert!(*h > 0.05 && *h <= 1.0 + 1e-6, "{}: {h}", s.key);
            }
            assert!(s.surface().tile_m > 0.05, "{}", s.key);
        }
        // A ponte de cordas tem duas cordas por lado e amarração; a de vigas
        // tem travessas e pilares.
        let rope = rope_plank();
        assert_eq!(rope.rope_heights.len(), 2);
        assert!(rope.anchor_setback > 0.0 && rope.anchor_extra > 0.0);
        assert!(rope.rise < 0.0 && rope.post_bury > 0.0);
        let beam = beam_plank();
        assert_eq!(beam.rail_heights.len(), 2);
        assert!(beam.pier_spacing > 0.0 && beam.kerb_height > 0.0);
        assert!(beam.rope_heights.is_empty() && beam.anchor_setback == 0.0);
        // O cais não tem guarda-corpo nenhum: nem moirões nem travessas — e
        // tem estacas chegas para um passadiço.
        let jetty = jetty_plank();
        assert_eq!(jetty.post_spacing, 0.0);
        assert!(jetty.rail_heights.is_empty() && jetty.rope_heights.is_empty());
        assert!(jetty.pier_spacing > 0.0 && jetty.pier_spacing < 4.5);
        assert!(!jetty.secondary_material.is_empty(), "as estacas são de outro conjunto");
    }

    /// Como a App do Vael o monta: as definições das cercas, as das pontes e o
    /// `SceneSpecPlugin` do contrato, todos ao mesmo tempo. O Bevy recusa um
    /// plugin repetido — encontrado no arranque do jogo (2026-11-24), não nos testes.
    #[test]
    fn monta_com_as_cercas_e_com_o_contrato_sem_repetir_plugins() {
        let mut app = App::new();
        app.add_plugins((
            bevy_ext_fence::FenceSettingsPlugin,
            BridgeSettingsPlugin,
            bevy_ext_scene::SceneSpecPlugin,
        ));
        let registry = app.world().resource::<AppTypeRegistry>().read();
        for path in [
            "bevy_ext_footbridge::BridgeStyle",
            "bevy_ext_footbridge::BridgeSettings",
            "bevy_ext_footbridge::BridgeKind",
            "bevy_ext_fence::Timber",
            "bevy_ext_scene::BridgeSpec",
        ] {
            let typed = registry.get_with_type_path(path).unwrap_or_else(|| panic!("{path} registado"));
            assert_eq!(typed.type_info().type_path(), path);
        }
    }

    #[test]
    fn o_url_do_mapa_segue_a_convencao_do_pool() {
        let settings = BridgeSettings::default();
        assert_eq!(
            settings.texture("wood_sun_bleached", "albedo"),
            "/assets/textures/wood_sun_bleached/albedo.ktx2"
        );
    }
}
