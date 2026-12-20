//! Water features — lakes and rivers: lower-only terrain carve plus water
//! surface geometry and the [`WaterBody`] query registry.
//!
//! Ported from the original water plugin (`water/carve.ts`, `river-channel.ts`,
//! `lake-bowl.ts`). Contracts kept from the original:
//!
//! * **Lower-only carve** — water never raises terrain, so overlapping bodies
//!   and pre-existing valleys are always safe (brush [`BrushMode::Lower`];
//!   banks are the one intentional raise, applied first and capped).
//! * **Lakes** — an organic contour ([`LakeShape`]: stretch + sine harmonics
//!   k = 1, 3, 5, 7 with position-seeded amplitude and phase, up to ±45% of
//!   the radius) is sampled on a 64-ray ring to find the `rim`; the bowl
//!   floor is `rim − depth · (1 − t²)^1.5` (C1 at the rim), carved out to
//!   `carveR = radius · 1.25`. The water mirror sits at `rim − water_offset`.
//! * **Rivers** — the path is Chaikin-smoothed ×2 and resampled to 3 m
//!   stations; axis heights are sampled from the **post-pad, pre-water** grid
//!   and box-smoothed (±2 stations); the surface is a **descending prefix
//!   min** (`surf[i] = min(surf[i−1], axis[i] − water_offset)`) so water never
//!   flows uphill. Carving runs per station: banks raise first (capped
//!   profile), then the channel + bank cut lower — a bank from a neighbouring
//!   station never ends up inside the channel.
//! * **Registry** — every carve returns a [`WaterBody`]; gameplay (spawner
//!   `avoid-water` / `near-water`) queries it without touching the grid.

use bevy::math::Vec2;

use super::brush::{
    BrushGrid, BrushMode, BrushRequest, min_effective, smootherstep01, smoothstep01,
};
use super::mesh::ChunkMeshData;
use super::paths::{PathHit, chaikin_smooth, nearest_on_path, resample, station_lerp};
#[cfg(test)]
use super::paths::distance_to_path;
use super::roads::ADAPTIVE_FALLOFF_FACTOR;

// Os tipos de consulta e os espelhos CPU das ondas vivem na crate
// `bevy_ext_water` (só bevy + avian). Aqui ficam o carve/specs do terreno,
// que conhecem a grelha e as margens.
pub use bevy_ext_water::body::{
    CONTOUR_PEAK, CascadeInfo, LAKE_HARMONIC_MAX, LAKE_STRETCH_MAX, LakeAuthoring, LakeShape,
    WaterBody, WaterDomainSample, WaterKind,
};
pub use bevy_ext_water::mirror::{surface_height_at, wave_fbm, wave_height_at, wave_value_noise};

/// Lake contour: number of rim rays sampled (`rimY` ring). 64
/// porque o 7.º harmónico do contorno oscila 8× por volta — 32 raios
/// perdiam o mínimo do rim (e o nível de água subia um fiapo).
const RIM_RAYS: usize = 64;
/// Lake carve margin over the design radius (`carveMargin`).
pub const CARVE_MARGIN: f32 = 1.25;
/// River station spacing (meters, `STATION_SPACING`).
pub const RIVER_STATION_SPACING: f32 = 3.0;
/// River: **minimum** falloff band outside the banks (meters). The band grows
/// with the local cut depth (see [`ADAPTIVE_FALLOFF_FACTOR`]) — a fixed band
/// turns every deep cut into a vertical wall.
pub const FEATHER_WIDTH: f32 = 2.5;
/// River: maximum bank raise over the **pre-carve axis height** (meters) —
/// deeper cuts read as a cascade instead of a levee wall.
pub const MAX_BANK_RAISE: f32 = 2.0;
/// River: distance (meters) past the waterline of an earlier water body over
/// which the bank raise fades back in — inside that body's water it is zero.
pub const BANK_CONFLUENCE_FADE: f32 = 1.5;
/// River channel: minimum cut below the water surface (meters).
const MIN_CHANNEL_DEPTH: f32 = 0.2;
/// Water surface alpha fades to 0 over the outer fraction of the width.
const WATER_EDGE_FADE: f32 = 0.25;
/// Lake fan segments around the contour (72-segment mirror).
const LAKE_FAN_SEGMENTS: usize = 72;
/// Queda (m) entre estações vizinhas que marca uma cascata — abaixo disto
/// a ribbon lê-se como corredeira; acima, o [`river_water_mesh`] constrói
/// face vertical e o canal ganha caldeirão.
pub const CASCADE_DROP: f32 = 1.2;
/// Queda acumulada (m) a partir da qual uma queda é CACHOEIRA — o tier
/// acima da cascata: cortina mais larga que o canal, caldeirão à escala
/// da queda, spray e som próprios. É também a queda mínima que um cruz
/// rio×cliff (`height` auto) garante.
pub const WATERFALL_DROP: f32 = 3.0;
/// Alargamento da cortina de uma cachoeira (×meia-largura do canal) — a
/// água ao despencar abre e lava as paredes; a cascata fica à largura do
/// canal como sempre.
pub const WATERFALL_CURTAIN: f32 = 1.4;
/// Fase dos poços/rápidos: hash determinístico do primeiro ponto do path
/// (mesma família de [`LakeShape::new`]) — mesmos pontos, mesmos poços.
fn river_phase(path: &[Vec2]) -> f32 {
    let s = path
        .first()
        .map(|p| p.x * 12.989_8 + p.y * 78.233)
        .unwrap_or(0.0);
    (s.sin() * 43_758.55).fract() * std::f32::consts::TAU
}

/// Deterministic multi-octave signed FBM (`[-1, 1]`) for bank scallops,
/// slumps, and shoreline irregularity across a characteristic length scale.
pub fn bank_erosion_fbm(p: Vec2, base_meters: f32) -> f32 {
    let mut q = p / base_meters.max(0.25);
    let mut amp = 0.56f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;
    for _ in 0..3 {
        sum += (wave_value_noise(q) * 2.0 - 1.0) * amp;
        norm += amp;
        let x = 0.80 * q.x - 0.60 * q.y;
        let y = 0.60 * q.x + 0.80 * q.y;
        q = Vec2::new(x, y) * 2.13 + Vec2::new(17.3, 9.1);
        amp *= 0.52;
    }
    if norm > 0.0 {
        (sum / norm).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Narrow drainage rill factor (`[0, 1]`) oriented transversely down banks to
/// carve natural stormwater micro-gullies into steep slopes.
pub fn bank_erosion_rill(p: Vec2, along_dir: Vec2, spacing_meters: f32) -> f32 {
    let tangent = along_dir.normalize_or_zero();
    let perp = Vec2::new(-tangent.y, tangent.x);
    let u = p.dot(tangent) / spacing_meters.max(0.5);
    let v = p.dot(perp) / (spacing_meters.max(0.5) * 3.2);
    let n = wave_value_noise(Vec2::new(u, v) + Vec2::new(31.7, -14.2)) * 2.0 - 1.0;
    let detail = wave_value_noise(Vec2::new(u * 2.7, v * 2.3) - Vec2::new(7.1, 22.9)) * 2.0 - 1.0;
    let ridge = (1.0 - (n * 0.78 + detail * 0.22).abs()).clamp(0.0, 1.0);
    ridge.powf(3.0)
}

/// Computes signed smoothed meander curvature (`[-1, 1]`, positive when turning
/// left in XZ) at each river station so cutbanks and point bars form naturally.
pub fn station_curvatures(stations: &[Vec2]) -> Vec<f32> {
    let n = stations.len();
    if n < 3 {
        return vec![0.0; n];
    }
    let mut raw = vec![0.0f32; n];
    for i in 0..n {
        let a = stations[i.saturating_sub(2)];
        let b = stations[i];
        let c = stations[(i + 2).min(n - 1)];
        let d1 = (b - a).normalize_or_zero();
        let d2 = (c - b).normalize_or_zero();
        if d1.length_squared() > 0.5 && d2.length_squared() > 0.5 {
            let cross = d1.x * d2.y - d1.y * d2.x;
            let span = (b.distance(a) + c.distance(b)).max(1.0);
            raw[i] = (cross / span * 26.0).clamp(-1.0, 1.0);
        }
    }
    box_smooth(&mut raw, 3);
    raw
}

/// Signed meander bend bias (`[-1, 1]`) for point `p` relative to `hit`:
/// `+1.0` = outer cutbank, `-1.0` = inner point bar.
pub fn river_outer_bias(stations: &[Vec2], curvatures: &[f32], hit: &PathHit, p: Vec2) -> f32 {
    if stations.len() < 2 || curvatures.len() != stations.len() {
        return 0.0;
    }
    let seg = hit.segment.min(stations.len().saturating_sub(2));
    let dir = (stations[seg + 1] - stations[seg]).normalize_or_zero();
    let perp = Vec2::new(-dir.y, dir.x);
    let side = (p - hit.point).dot(perp);
    let d = hit.point.distance(p).max(0.25);
    let side_sign = (side / d).clamp(-1.0, 1.0);
    let k = station_lerp(curvatures, hit);
    (-k * side_sign).clamp(-1.0, 1.0)
}

/// Estilo de margem (`bank="soft|beach|cliff|terraced|gorge|overhang"` no
/// `<Lake>`/`<River>`) — o mesmo vocabulário de perfis do cliff system
/// aplicado à borda da água. `Gorge`/`Overhang` são os estilos VOXEL: a
/// parede acima da lâmina não é rampa no heightfield, é sólido cortado por
/// mods ([`super::voxel`]) — vertical de primeira ou com undercut real
/// (rocha por cima da água).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BankStyle {
    /// Feather adaptativo — a transição lê a encosta natural (comportamento
    /// histórico).
    #[default]
    Soft,
    /// Praia: banda larga com rampa de slope zero nas pontas — a margem
    /// desce suave vários metros antes da água.
    Beach,
    /// Falésia: banda estreita com parede (perfil vertical do cliff system) —
    /// lagos de recorte em encosta.
    Cliff,
    /// Terraços: banda média em degraus (perfis do cliff system) — margem
    /// escavada, look de arrozal/pedreira.
    Terraced,
    /// Garganta: paredes verticais dos DOIS lados (sólido voxel) — o rio
    /// corre num canhão; o heightfield mantém o terreno natural por cima.
    Gorge,
    /// Saliente: como gorge, com o topo da parede a avançar SOBRE a água
    /// (undercut — `profile_offset` negativo do cliff voxel).
    Overhang,
}

impl BankStyle {
    /// `None` para nomes fora do vocabulário (o parser avisa e mantém soft).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "soft" => Some(Self::Soft),
            "beach" | "praia" => Some(Self::Beach),
            "cliff" | "wall" | "falésia" | "falesia" => Some(Self::Cliff),
            "terraced" | "terrace" | "terraços" | "terracos" => Some(Self::Terraced),
            "gorge" | "garganta" | "canhão" | "canhao" => Some(Self::Gorge),
            "overhang" | "saliente" => Some(Self::Overhang),
            _ => None,
        }
    }

    /// Estilos cuja parede vive no CAMPO VOXEL: o carve do heightfield não
    /// esculpe a rampa da margem (o sólido natural fica de pé e é o mod que
    /// corta a parede até abaixo da lâmina).
    pub fn is_voxel(self) -> bool {
        matches!(self, Self::Gorge | Self::Overhang)
    }

    /// Largura da banda de margem para um corte local de `cut` m (lago) ou
    /// profundidade de canal `depth` (rio). `feather_base` é o mínimo útil.
    fn band(self, feather_base: f32, cut: f32) -> f32 {
        match self {
            // A regra histórica: o band cresce com o corte local — um feather
            // fixo sobre um corte fundo era uma parede vertical.
            Self::Soft => feather_base.max(ADAPTIVE_FALLOFF_FACTOR * cut),
            Self::Beach => (feather_base * 2.2).max(ADAPTIVE_FALLOFF_FACTOR * cut * 1.6),
            Self::Cliff => (feather_base * 0.8).max(cut * 0.9),
            Self::Terraced => (feather_base * 1.2).max(cut * 1.8),
            // Voxel: sem rampa — só o assento mínimo do canal (a parede nasce
            // do sólido natural e é cortada pelo mod).
            Self::Gorge | Self::Overhang => feather_base * 0.5,
        }
    }

    /// Progresso 0→1 do natural para a taça ao longo da banda (`t` 0..1).
    /// O peso do brush é `1 − progresso`: cliff mantém a taça cheia até
    /// quase a crista e cai a meio da banda (parede), terraced desce em
    /// degraus, beach/spread suave.
    fn progress(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Soft | Self::Beach => {
                if matches!(self, Self::Soft) {
                    smoothstep01(t)
                } else {
                    smootherstep01(t)
                }
            }
            Self::Cliff | Self::Gorge | Self::Overhang => {
                // Perfil vertical do cliff system: plano no terço superior e
                // inferior, queda no terço médio.
                smoothstep01(((t - 1.0 / 3.0) * 3.0).clamp(0.0, 1.0))
            }
            Self::Terraced => {
                // Escadaria: degraus com risers suaves (margem em bancos).
                let steps = 3.0;
                let x = (t * steps).min(steps - 1e-4);
                let i = x.floor();
                (i + smoothstep01(x - i)) / steps
            }
        }
    }
}

/// Fração do contorno onde a taça cruza a lâmina: resolvendo
/// `depth·(1−t²)^1.5 = offset` → `t = √(1 − (offset/depth)^⅔)`. O espelho de
/// água termina EXATAMENTE aí — acabar antes deixa um anel de leito
/// submerso sem água por cima; passar, pousa a lâmina sobre areia seca.
pub(crate) fn waterline_reach(depth: f32, offset: f32) -> f32 {
    let ratio = (offset / depth.max(1e-3)).clamp(0.0, 1.0);
    (1.0 - ratio.powf(2.0 / 3.0)).max(0.0).sqrt()
}

/// Reach do ESPELHO de um lago sobre o contorno nominal: a linha de água
/// real ([`waterline_reach`]) em unidades de contorno — ×[`CARVE_MARGIN`]
/// (a taça carva estende-se até lá) e clampado ao pico do contorno
/// harmónico. Partilhado pelo carve (registry), pelo mesh do espelho e
/// pela métrica de [`WaterBody::distance_to_waterline`] — os três têm de
/// concordar ao centímetro, senão a banda de areia/lama do splat
/// desancora da linha de água.
pub(crate) fn lake_mirror_reach(depth: f32, water_offset: f32) -> f32 {
    // Sem interseção com a linha de água o reach é 0 (o teste de
    // `waterline_reach` já o garante); o piso 0.5 criava um espelho em
    // lagos secos e alargava a linha em lagos rasos.
    (waterline_reach(depth, water_offset) * CARVE_MARGIN).clamp(0.0, CONTOUR_PEAK * CARVE_MARGIN)
}

/// Ilha declarada dentro de um lago (filho repetível
/// `<Island at="x z" radius height/>`). É um RAISE de domo na bacia — a
/// lâmina rodeia-a, o splat pinta a praia em anel e a relva nasce no topo
/// (acima da lâmina os gates de água já não apanham o texel).
#[derive(Debug, Clone, PartialEq)]
pub struct IslandSpec {
    /// Centro da ilha em XZ mundo.
    pub at: Vec2,
    /// Raio da base (m) — a praia espalha-se para lá dele.
    pub radius: f32,
    /// Altura do domo ACIMA da lâmina (m).
    pub height: f32,
    /// Authored shoreline, resolved once. None preserves radial islands.
    pub shape: Option<LakeShape>,
}

impl Default for IslandSpec {
    fn default() -> Self {
        Self {
            at: Vec2::ZERO,
            radius: 5.0,
            height: 1.2,
            shape: None,
        }
    }
}

impl IslandSpec {
    // Express distance in the island's radial profile so the bed and both
    // water meshes meet the same irregular shore.
    fn profile_distance(&self, p: Vec2) -> f32 {
        let delta = p - self.at;
        let d = delta.length();
        self.shape
            .map_or(d, |shape| d / shape.radius_frac(delta.y.atan2(delta.x)))
    }

    fn surface_mask(&self, p: Vec2) -> f32 {
        let t = (self.profile_distance(p) - self.radius * 0.75) / (self.radius * 0.25 + 0.8);
        smoothstep01(t.clamp(0.0, 1.0))
    }
}

/// Declarative lake (`<Lake at radius depth water-offset color opacity>`).
#[derive(Debug, Clone, PartialEq)]
pub struct LakeSpec {
    /// Lake center in world XZ.
    pub at: Vec2,
    /// Design radius of the water mirror (meters).
    pub radius: f32,
    /// Maximum bowl depth below the rim (meters).
    pub depth: f32,
    /// Water surface drop below the rim (meters).
    pub water_offset: f32,
    /// Superfície EXPLÍCITA (`water-level`) — `None` = a auto (aro mínimo −
    /// `water_offset`). O `viber bake` escreve o valor resolvido para o
    /// re-carve sobre a grelha já carvada ser idempotente (re-amostrar o
    /// aro pós-carve escavava o lago uma segunda vez).
    pub water_level: Option<f32>,
    /// Water body color (sRGB 0..1).
    pub color: [f32; 3],
    /// Water surface opacity (0..1).
    pub opacity: f32,
    /// Ripple strength (reserved for the animated water material).
    pub ripple: f32,
    /// Margem esculpida (`bank="soft|beach|cliff|terraced|gorge|overhang"`).
    pub bank: BankStyle,
    /// Pedras de margem automáticas (`rocks="1"`).
    pub rocks: bool,
    /// Parâmetros dessas pedras (`rocks-density` / `rocks-scale-max`).
    pub rocks_spec: super::shore_rocks::ShoreRocksSpec,
    /// Ilhas na bacia (filhos `<Island/>`).
    pub islands: Vec<IslandSpec>,
    /// Autoria da forma (`seed`/`stretch`/`axis`/`lobes`) — ver
    /// [`LakeAuthoring`].
    pub shape: LakeAuthoring,
}

impl Default for LakeSpec {
    fn default() -> Self {
        Self {
            at: Vec2::ZERO,
            radius: 6.0,
            depth: 1.5,
            water_offset: 0.5,
            water_level: None,
            color: [0.184, 0.478, 0.604], // #2f7a9a
            // `opacity` deixou de ser um alpha constante: o shader lê-o
            // como a ESCALA DE EXTINÇÃO da coluna de água (uv.x), pelo que
            // 0.75 dá um lago fundo praticamente opaco no centro e ainda
            // assim transparente nos 30 cm da margem.
            opacity: 0.75,
            ripple: 0.6,
            bank: BankStyle::Soft,
            rocks: false,
            rocks_spec: super::shore_rocks::ShoreRocksSpec::default(),
            islands: Vec::new(),
            shape: LakeAuthoring::default(),
        }
    }
}

/// Declarative river (`<River path width depth water-offset bank-width …>`).
#[derive(Debug, Clone, PartialEq)]
pub struct RiverSpec {
    /// Centerline polyline in world XZ (`"x z x z …"`).
    pub path: Vec<Vec2>,
    /// Full water width (meters).
    pub width: f32,
    /// Channel depth below the water surface (meters).
    pub depth: f32,
    /// Water surface drop below the smoothed axis (meters).
    pub water_offset: f32,
    /// Superfícies EXPLÍCITAS por estação (`water-levels="y y y …"`, uma por
    /// estação re-amostrada) — `None` = prefix-min do eixo amostrado. O
    /// `viber bake` escreve os valores resolvidos: re-amostrar o LEITO já
    /// carvado re-escavava o canal uma profundidade inteira por passada.
    pub water_levels: Option<Vec<f32>>,
    /// Bank band width outside the water (meters).
    pub bank_width: f32,
    /// Bank raise height (meters).
    pub bank_height: f32,
    /// Water body color (sRGB 0..1).
    pub color: [f32; 3],
    /// Water surface opacity (0..1).
    pub opacity: f32,
    /// Margem esculpida (`bank="soft|beach|cliff|terraced|gorge|overhang"`).
    pub bank: BankStyle,
    /// Pedras de margem automáticas (`rocks="1"`).
    pub rocks: bool,
    /// Parâmetros dessas pedras (`rocks-density` / `rocks-scale-max`).
    pub rocks_spec: super::shore_rocks::ShoreRocksSpec,
    /// Espaçamento (m) entre poços e rápidos (`pool-spacing`; 0 = leito
    /// uniforme como sempre). A SUPERFÍCIE mantém o prefix-min descendente —
    /// o LEITO ondula por baixo (poços fundos, rápidos rasos), e a
    /// profundidade variável aparece no shader pela absorção por depth
    /// prepass.
    pub pool_spacing: f32,
    /// Deteção automática de cascatas (`cascades="0"` desliga): queda maior
    /// que [`CASCADE_DROP`] entre estações marca uma cascata, com caldeirão
    /// esculpido a jusante e face de água vertical (o scan em
    /// [`close_fall`]).
    pub cascades: bool,
    /// Tier CACHOEIRA (`waterfalls="0"` rebaixa grandes quedas a cascata
    /// simples): queda acumulada ≥ [`Self::waterfall_min_drop`] alarga a
    /// cortina ([`WATERFALL_CURTAIN`]), escala o caldeirão pela queda e
    /// liga spray/som próprios.
    pub waterfalls: bool,
    /// Queda acumulada (m) que classifica uma cachoeira
    /// (`waterfall-min-drop`; clampado a ≥ [`CASCADE_DROP`]).
    pub waterfall_min_drop: f32,
    /// No cruzamento com um cliff, abrir a FENDA de spill no brow
    /// (`waterfall-notch="0"` mantém a crista inteira — a água despenca
    /// por cima, sem fenda).
    pub waterfall_notch: bool,
    /// Nascente esculpida na estação 0 (`spring="1"`): anfiteatro + arco de
    /// rocha voxel voltado a jusante, a água "sai" da rocha.
    pub spring: bool,
}

impl Default for RiverSpec {
    fn default() -> Self {
        Self {
            path: Vec::new(),
            width: 6.0,
            depth: 1.5,
            water_offset: 0.3,
            water_levels: None,
            bank_width: 2.0,
            bank_height: 0.9,
            color: [0.165, 0.4, 0.522], // #2a6685
            opacity: 0.8,               // escala de extinção da coluna (ver `LakeSpec`)
            bank: BankStyle::Soft,
            rocks: false,
            rocks_spec: super::shore_rocks::ShoreRocksSpec::default(),
            pool_spacing: 0.0,
            cascades: true,
            waterfalls: true,
            waterfall_min_drop: WATERFALL_DROP,
            waterfall_notch: true,
            spring: false,
        }
    }
}

/// Travessia rio × cliff resolvida no pre-pass de specs (2D, antes do
/// carve — as bandas de cliff só existem depois, sobre a grid carvada).
/// O carve usa-a para CONDUZIR o perfil: hold da superfície a montante da
/// crista (a água chega ao brow à mesma cota) + queda garantida a jusante
/// (lower-only — uma descida natural maior ganha sempre).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FallHint {
    /// Ponto do cruzamento (world XZ).
    pub at: Vec2,
    /// Queda mínima a impor no perfil (m) — o `height` autoral do cliff;
    /// height auto → [`WATERFALL_DROP`].
    pub min_drop: f32,
}

/// Lake mirror height: the 64-ray rim minimum minus `water_offset`. Um
/// `water-level` autoral ganha sempre — é o contrato idempotente do bake.
pub fn lake_water_height(grid: &BrushGrid, spec: &LakeSpec) -> f32 {
    if let Some(level) = spec.water_level {
        return level;
    }
    let shape = LakeShape::from_authoring(spec.at, &spec.shape);
    let mut rim = f32::INFINITY;
    for i in 0..RIM_RAYS {
        let theta = i as f32 / RIM_RAYS as f32 * std::f32::consts::TAU;
        let r = shape.contour(spec.radius, theta);
        let p = spec.at + Vec2::new(theta.cos(), theta.sin()) * r;
        rim = rim.min(grid.sample(p.x, p.y));
    }
    rim - spec.water_offset
}

/// Carves a lake bowl (lower-only) and returns its registry body.
/// Returns `None` when the radius/depth are degenerate.
pub fn carve_lake(grid: &mut BrushGrid, spec: &LakeSpec, index: usize) -> Option<WaterBody> {
    if spec.radius <= 0.0 || spec.depth <= 0.0 {
        return None;
    }
    let texel = grid.texel();
    let shape = LakeShape::from_authoring(spec.at, &spec.shape);
    let water_y = lake_water_height(grid, spec);
    // Reach do espelho sobre o contorno — o MESMO fator que o mesh aplica
    // (ver `lake_water_mesh`); o registry guarda-o para que
    // `distance_to_waterline` meça até à linha de água real.
    let mirror_reach = lake_mirror_reach(spec.depth, spec.water_offset);
    // Zona de avoid: o carve (contorno·CARVE_MARGIN) OU o pior lóbulo de
    // ÁGUA (contorno·mirror_reach, que em lagos fundos passa o carve) — o
    // círculo tem de cobrir os dois, senão o spawner ignora que um lóbulo
    // de água existe. Antes disto o `contains` já ficava curto nos lagos
    // fundos (1.28·1.16 > 1.25).
    let carve_r = spec.radius * CARVE_MARGIN.max(CONTOUR_PEAK * mirror_reach);

    // Bowl floor: C1 at the contour rim (`(1 − t²)^1.5` has zero derivative),
    // with natural shallow-bar / eroded-cove imperfections outside the center.
    let waterline_reach_f = mirror_reach;
    let erode_lake = !spec.bank.is_voxel();
    let bowl = |p: Vec2| -> f32 {
        let d = p.distance(spec.at);
        let theta = (p.y - spec.at.y).atan2(p.x - spec.at.x);
        let base_c = shape.contour(spec.radius, theta);
        let r = base_c * CARVE_MARGIN;
        let waterline_r = base_c * waterline_reach_f;
        let edge_n = if erode_lake {
            bank_erosion_fbm(p, (spec.radius * 0.28).clamp(3.0, 8.5))
        } else {
            0.0
        };
        if d >= r {
            if !erode_lake {
                return water_y + spec.water_offset;
            }
            // Eroded micro-gullies & slumped bench steps along lakeside bluffs.
            let radial = (p - spec.at).normalize_or_zero();
            let tangent = Vec2::new(-radial.y, radial.x);
            let rill = bank_erosion_rill(p, tangent, (spec.radius * 0.22).clamp(2.8, 6.0));
            return water_y + spec.water_offset + edge_n * 0.22 - rill * 0.28;
        }
        let t = d / r;
        let mut floor_y =
            (water_y + spec.water_offset) - spec.depth * (1.0 - t * t).max(0.0).powf(1.5);
        if erode_lake {
            // Subtle shoaling/scour near perimeter while keeping deep center intact
            // (`t < 0.35` stays 0) and submerged floor safely under `water_y`.
            let cove_fade = smoothstep01(((t - 0.35) / 0.55).clamp(0.0, 1.0));
            let bed_mod = edge_n * spec.depth * 0.14 * cove_fade;
            floor_y += bed_mod;
            if d < waterline_r * 0.96 {
                floor_y = floor_y.min(water_y - 0.08);
            }
        }
        floor_y
    };

    // Shore band, per rim ray. The contour used to be a hard 0/1 mask, so a
    // lake dropped into a slope cut a cylinder: everything inside the contour
    // went down to the water surface and the uphill side became a sheer wall
    // as tall as the hillside. Grading the rim over a band that widens with
    // the local cut (the rule `roads` and the river bank already use) turns
    // that wall into a shore. The `bank` style reshapes that band — praia
    // larga, falésia estreita, terraços em degraus ([`BankStyle`]).
    let surface = water_y + spec.water_offset;
    let feather_base = min_effective(FEATHER_WIDTH, texel);
    let style = spec.bank;
    // Estilos VOXEL (gorge/overhang): espelho do rio — o heightfield carva
    // SÓ a taça até à LINHA DE ÁGUA real do perfil (a mesma métrica de
    // `voxel::riverbank::lake_shore_band` e do espelho) e NÃO esculpe a
    // rampa da margem: o sólido natural fica de pé e é o mod voxel que
    // corta a parede até abaixo da lâmina. Carvar a peso 1 até
    // contorno·CARVE_MARGIN colapsava a parede (a sonda do topo do banco
    // lia dentro da taça → margem submersa) e pintava pedra da banda no
    // LEITO (`add_authored_bands`).
    let voxel_waterline = if style.is_voxel() {
        Some(mirror_reach)
    } else {
        None
    };
    let shore: Vec<f32> = if voxel_waterline.is_some() {
        Vec::new()
    } else {
        (0..RIM_RAYS)
            .map(|i| {
                let theta = i as f32 / RIM_RAYS as f32 * std::f32::consts::TAU;
                let r = shape.contour(spec.radius, theta) * CARVE_MARGIN;
                let p = spec.at + Vec2::new(theta.cos(), theta.sin()) * r;
                let cut = (grid.sample(p.x, p.y) - surface).max(0.0);
                style.band(feather_base, cut)
            })
            .collect()
    };
    let shore_max = shore.iter().copied().fold(feather_base, f32::max);
    // Shore width at an arbitrary angle: linear blend of the two rim rays.
    // (No caminho voxel a banda não existe — nunca é chamado.)
    let shore_at = move |theta: f32| -> f32 {
        if shore.is_empty() {
            return 0.0;
        }
        let tau = std::f32::consts::TAU;
        let f = (theta.rem_euclid(tau) / tau) * RIM_RAYS as f32;
        let i = (f.floor() as usize) % RIM_RAYS;
        let j = (i + 1) % RIM_RAYS;
        let frac = f - f.floor();
        shore[i] + (shore[j] - shore[i]) * frac
    };

    let owner = format!("lake:{index}");
    grid.begin_stroke(&owner);
    let mut weight = |p: Vec2| {
        let d = p.distance(spec.at);
        let theta = (p.y - spec.at.y).atan2(p.x - spec.at.x);
        let contour = shape.contour(spec.radius, theta);
        if let Some(reach) = voxel_waterline {
            // Parede voxel: peso 1 até à linha de água, 0 para lá — sem
            // rampa (o mod voxel trata da margem).
            return if d < contour * reach { 1.0 } else { 0.0 };
        }
        let r = contour * CARVE_MARGIN;
        let band = shore_at(theta);
        let d_eff = if erode_lake && d > contour * waterline_reach_f {
            let dry_fade = smoothstep01(((d - contour * waterline_reach_f) / 1.5).clamp(0.0, 1.0));
            let outer_fade = 1.0 - smoothstep01(((d - r) / band.max(1e-4)).clamp(0.0, 1.0));
            let scallop = bank_erosion_fbm(p, (spec.radius * 0.25).clamp(2.8, 7.0))
                * band.min(3.5)
                * 0.26
                * dry_fade
                * outer_fade;
            (d + scallop).max(contour * waterline_reach_f)
        } else {
            d
        };
        if d_eff < r {
            return 1.0;
        }
        if d_eff >= r + band {
            return 0.0;
        }
        let t = (d_eff - r) / band.max(1e-4);
        1.0 - style.progress(t)
    };
    let mut target = bowl;
    // No guard: outside the contour `bowl` is just the water surface, not a
    // design — clamping the unweighted ring onto it is what cut a slot around
    // the shore (see the river carve for the same trap). The extent covers the
    // tallest contour lobe (`CONTOUR_PEAK · CARVE_MARGIN`), not the mean
    // `carve_r` — o peso é 1 dentro de `d < r` e o contorno orgânico passa de
    // `carve_r` nos lóbulos.
    let extent = spec.radius * CONTOUR_PEAK * CARVE_MARGIN + shore_max + texel * 2.0;
    grid.apply(BrushRequest {
        mode: BrushMode::Lower,
        min_x: spec.at.x - extent,
        min_z: spec.at.y - extent,
        max_x: spec.at.x + extent,
        max_z: spec.at.y + extent,
        target: &mut target,
        weight: &mut weight,
    });
    grid.commit_stroke();

    // Ilhas: RAISE de domo dentro da taça — o único levantamento que um lago
    // faz (a bacia é lower-only). O domo é C1 no topo e aplana em praia junto
    // à lâmina; o splat pinta o anel de areia por si (texel acima da lâmina
    // = seco na métrica de profundidade). Ilha que não caiba no contorno
    // harmónico é ignorada — só aqui se sabe o contorno real.
    for (j, island) in spec.islands.iter().enumerate() {
        if island.height <= 0.0 || island.radius <= 0.0 {
            continue;
        }
        let theta = (island.at.y - spec.at.y).atan2(island.at.x - spec.at.x);
        let contour = shape.contour(spec.radius, theta) * CARVE_MARGIN;
        let max_scale = island
            .shape
            .map_or(1.0, |shape| shape.radius_frac_bounds().1.min(CONTOUR_PEAK));
        if island.at.distance(spec.at) + island.radius * max_scale > contour * 0.9 {
            continue;
        }
        let beach = (island.radius * 0.5).max(1.5);
        grid.begin_stroke(&format!("{owner}:island:{j}"));
        let mut island_weight = |p: Vec2| {
            let d = island.profile_distance(p);
            if d >= island.radius + beach {
                return 0.0;
            }
            if d <= island.radius {
                return 1.0;
            }
            1.0 - smoothstep01((d - island.radius) / beach)
        };
        let mut island_target = |p: Vec2| {
            let t = (island.profile_distance(p) / island.radius).clamp(0.0, 1.0);
            // Mesmo perfil da taça: C1 no topo, praia a aplanar na base.
            water_y + island.height * (1.0 - t * t).max(0.0).powf(1.5)
        };
        let iextent = (island.radius + beach) * max_scale + texel * 2.0;
        grid.apply(BrushRequest {
            mode: BrushMode::Raise,
            min_x: island.at.x - iextent,
            min_z: island.at.y - iextent,
            max_x: island.at.x + iextent,
            max_z: island.at.y + iextent,
            target: &mut island_target,
            weight: &mut island_weight,
        });
        grid.commit_stroke();
    }

    Some(WaterBody {
        kind: WaterKind::Lake,
        at: spec.at,
        radius: spec.radius,
        carve_radius: carve_r,
        hull: 0.0,
        water_y,
        mirror_reach,
        shape,
        stations: Vec::new(),
        surface_y: Vec::new(),
        water_width: 0.0,
        half_width: Vec::new(),
        depths: Vec::new(),
        cascades: Vec::new(),
        section: Default::default(),
    })
}

/// Fecha uma queda contígua no scan de cascatas: classifica cachoeira vs
/// cascata pela queda acumulada, escala o caldeirão ao tier (as quedas
/// grandes escavam mais fundo e mais largo a jusante) e empurra o
/// [`CascadeInfo`] do registry.
fn close_fall(
    spec: &RiverSpec,
    cascades: &mut Vec<CascadeInfo>,
    plunge: &mut [f32],
    surface: &[f32],
    lip: usize,
    last_drop: usize,
    acc: f32,
) {
    let base = (last_drop + 1).min(surface.len() - 1);
    let waterfall = spec.waterfalls && acc >= spec.waterfall_min_drop.max(CASCADE_DROP);
    // Cachoeira: o multiplicador de profundidade cresce com a queda —
    // uma queda de 6 m escava um caldeirão ~2.3× o canal; a cascata
    // mantém os ×1.6/×1.25 de sempre.
    let (f1, f2) = if waterfall {
        ((1.6 + 0.12 * acc).min(2.4), (1.25 + 0.05 * acc).min(1.7))
    } else {
        (1.6, 1.25)
    };
    let n = plunge.len();
    if let Some(p) = plunge.get_mut((last_drop + 1).min(n - 1)) {
        *p = (*p).max(f1);
    }
    if let Some(p) = plunge.get_mut((last_drop + 2).min(n - 1)) {
        *p = (*p).max(f2);
    }
    let top = surface.get(lip).copied().unwrap_or(0.0);
    let bot = surface.get(base).copied().unwrap_or(top);
    cascades.push(CascadeInfo {
        lip,
        base,
        drop: (top - bot).max(0.0),
        waterfall,
        wall: false,
        top_y: top,
        bot_y: bot,
    });
}

/// Carves a river (banks then channel) and returns its registry body.
/// `lakes` são os corpos JÁ registados — estações dentro do contorno de um
/// lago sobem à cota do espelho (confluência sem degrau). Usar o REGISTRY
/// (não as specs): `water_y` já foi resolvido no carve do lago — voltar a
/// amostrar a grid pós-carve lia o FUNDO da taça, não o espelho.
/// Rios já registados também podem vir em `lakes`: a confluência ignora-os,
/// mas a passagem de margens (raise) não levanta dentro da lâmina de NENHUM
/// corpo anterior — sem isto, um braço que entra num lago raso ou noutro rio
/// erguia um dique à superfície à volta da foz.
/// Returns `None` for degenerate paths.
pub fn carve_river(
    grid: &mut BrushGrid,
    spec: &RiverSpec,
    index: usize,
    lakes: &[WaterBody],
) -> Option<WaterBody> {
    carve_river_with_falls(grid, spec, index, lakes, &[])
}

/// O mesmo que [`carve_river`] com hints de travessia rio × cliff
/// ([`river_cliff_crossings`]): dentro da gama de cada travessia a
/// superfície deixa de descer e a queda da parede é garantida a jusante.
pub fn carve_river_with_falls(
    grid: &mut BrushGrid,
    spec: &RiverSpec,
    index: usize,
    lakes: &[WaterBody],
    falls: &[FallHint],
) -> Option<WaterBody> {
    if spec.path.len() < 2 || spec.width <= 0.0 {
        return None;
    }
    let texel = grid.texel();
    let width = min_effective(spec.width, texel);
    let half = width * 0.5;
    let bank = min_effective(spec.bank_width, texel);
    let bank_height = spec.bank_height;
    let feather_base = min_effective(FEATHER_WIDTH, texel);

    // Design profile: smooth the path, sample the pre-water axis heights and
    // build the descending surface (water never flows uphill).
    let smoothed = chaikin_smooth(&spec.path, 2, false);
    let stations = resample(&smoothed, RIVER_STATION_SPACING.max(texel * 0.5));
    if stations.len() < 2 {
        return None;
    }
    // Eixo amostrado (pré-água): alimenta o prefix-min da superfície e, a
    // jusante, o grading dos feathers e o teto dos banks.
    let mut axis: Vec<f32> = stations.iter().map(|p| grid.sample(p.x, p.y)).collect();
    box_smooth(&mut axis, 2);
    // Superfícies autorais (`water-levels`, o contrato idempotente do bake):
    // a grid já está carvada — re-amostrar o leito escavava o canal outra
    // profundidade inteira por passada. Os valores vêm um por estação
    // re-amostrada (contagem estável: path e spacing são os mesmos); o
    // pós-processo (confluência, falls, pools) aplica-se igual — sobre os
    // níveis do bake é no-op/idempotente.
    let mut surface: Vec<f32> = match &spec.water_levels {
        Some(levels) if levels.len() == stations.len() => levels.clone(),
        Some(levels) => {
            bevy::log::warn!(
                "river water-levels: {} valores para {} estações — a ignorar",
                levels.len(),
                stations.len()
            );
            let mut surface = Vec::with_capacity(axis.len());
            let mut running = f32::INFINITY;
            for &h in &axis {
                running = running.min(h - spec.water_offset);
                surface.push(running);
            }
            surface
        }
        None => {
            let mut surface = Vec::with_capacity(axis.len());
            let mut running = f32::INFINITY;
            for &h in &axis {
                running = running.min(h - spec.water_offset);
                surface.push(running);
            }
            surface
        }
    };

    // Confluência rio→lago: dentro do contorno de água de um lago, a
    // superfície SOBE à cota do espelho — o prefix-min descia para dentro
    // da taça e punha um degrau visível no encontro das duas lâminas.
    // (water_y vem do REGISTRY: re-amostrar a grid pós-carve lia o fundo.)
    for lake in lakes {
        if lake.kind != WaterKind::Lake || lake.radius <= 0.0 {
            continue;
        }
        for (i, st) in stations.iter().enumerate() {
            let theta = (st.y - lake.at.y).atan2(st.x - lake.at.x);
            // A linha de água REAL é o contorno × mirror_reach, como em
            // `surface_y_at`/`distance_to_waterline`; usar o contorno nominal
            // punha um degrau no encontro rio/lago.
            let contour = lake.shape.contour(lake.radius, theta) * lake.mirror_reach;
            if st.distance(lake.at) <= contour {
                surface[i] = surface[i].max(lake.water_y);
            }
        }
    }
    // O raise da confluência pode INVERTER o prefix-min: uma estação
    // elevada à cota do lago fica ACIMA da vizinha de MONTANTE (as estações
    // correm da fonte para a foz) — rampa ascendente, a água "subia" entre
    // estações. A confluência é um remanso: a cota propaga-se a montante
    // até repor a descida (água nunca sobe no sentido do fluxo). Sem
    // lagos o passe é um no-op — o prefix-min já é descendente.
    for i in (1..surface.len()).rev() {
        if surface[i] > surface[i - 1] {
            surface[i - 1] = surface[i];
        }
    }

    // Travessias de cliff (pre-pass de specs): a superfície DEIXA DE DESCER
    // a montante da crista — a água chega ao brow à mesma cota — e logo a
    // seguir DESPENCA (queda mínima da parede, lower-only: uma descida
    // natural maior ganha sempre). Sem o hold, o canal escavava a rampa da
    // encosta e a face de água ficava escondida ATRÁS da parede voxel.
    if !falls.is_empty() {
        let back = (((half + 2.0) / RIVER_STATION_SPACING).ceil() as usize).max(1);
        for fall in falls {
            let Some(hit) = nearest_on_path(&stations, fall.at) else {
                continue;
            };
            // A crista é a estação EM/ANTES do cruzamento; o hold cobre as
            // ~half+2 m de montante (aproximação ao nível) e a queda
            // acontece na estação seguinte à crista.
            let k = (hit.station(stations.len()).floor() as usize).min(surface.len() - 2);
            let start = k.saturating_sub(back);
            if k == 0 || start >= k {
                continue;
            }
            let hold = surface[start];
            for s in &mut surface[start..=k] {
                *s = hold;
            }
            // A queda baixa o SUFIXO inteiro a jusante (lower-only): a água
            // continua do nível do toe — não é um poço de que a fita volta
            // a subir. Uma descida natural maior a jusante ganha sempre.
            let toe = hold - fall.min_drop.max(CASCADE_DROP + 0.1);
            for s in &mut surface[k + 1..] {
                *s = (*s).min(toe);
            }
        }
        // Dois hints próximos (ou um hold acima de cota de confluência)
        // podem criar subida — repõe a monotonia no sentido do fluxo.
        for i in (1..surface.len()).rev() {
            if surface[i] > surface[i - 1] {
                surface[i - 1] = surface[i];
            }
        }
    }

    // Poços e rápidos: profundidade e meia-largura do canal modulam-se ao
    // longo do percurso (determinístico pela posição do path). A SUPERFÍCIE
    // mantém o prefix-min liso — o LEITO ondula por baixo, e a profundidade
    // variável aparece no shader (absorção/espuma por depth prepass).
    let phase = river_phase(&spec.path);
    let mut depths: Vec<f32> = Vec::with_capacity(stations.len());
    let mut halfs: Vec<f32> = Vec::with_capacity(stations.len());
    let mut arc = 0.0f32;
    for (i, st) in stations.iter().enumerate() {
        if i > 0 {
            arc += st.distance(stations[i - 1]);
        }
        if spec.pool_spacing > 0.0 {
            let wave = (std::f32::consts::TAU * arc / spec.pool_spacing + phase).sin();
            // Poços ×1.6, rápidos ×0.4 (clampado acima do mínimo útil);
            // largura ±20% — rápidos apertam, poços abrem.
            depths.push((spec.depth * (1.0 + 0.6 * wave)).max(spec.depth * 0.4));
            halfs.push(half * (1.0 + 0.2 * (wave + 0.9).sin()));
        } else {
            depths.push(spec.depth);
            halfs.push(half);
        }
    }

    // Cascatas: queda > CASCADE_DROP entre estações vizinhas marca a
    // cascata; quedas contíguas (o Chaikin espalha a escarpa por 2-3
    // estações) são UMA queda — termina na primeira estação sem grande
    // queda, e é aí que o caldeirão se escava. A queda ACUMULADA
    // classifica o tier: ≥ waterfall_min_drop é CACHOEIRA (caldeirão à
    // escala da queda, cortina alargada no mesh, spray/som próprios).
    let mut plunge = vec![1.0f32; stations.len()];
    let mut cascades: Vec<CascadeInfo> = Vec::new();
    if spec.cascades {
        let n = stations.len();
        let mut in_fall = false;
        let mut lip = 0usize;
        let mut last_drop = 0usize;
        let mut acc = 0.0f32;
        for i in 0..n.saturating_sub(1) {
            let drop = surface[i] - surface[i + 1];
            if drop > CASCADE_DROP {
                if !in_fall {
                    lip = i;
                    acc = 0.0;
                    in_fall = true;
                }
                acc += drop;
                last_drop = i;
            } else if in_fall {
                in_fall = false;
                close_fall(
                    spec,
                    &mut cascades,
                    &mut plunge,
                    &surface,
                    lip,
                    last_drop,
                    acc,
                );
            }
        }
        if in_fall {
            close_fall(
                spec,
                &mut cascades,
                &mut plunge,
                &surface,
                lip,
                last_drop,
                acc,
            );
        }
    }
    // Nascente: a água "sai" da rocha — a estação 0 ganha um poozinho
    // mais fundo (a boca da nascente) para a lâmina arrancar submersa.
    if spec.spring {
        plunge[0] = plunge[0].max(1.35);
        if let Some(p) = plunge.get_mut(1) {
            *p = (*p).max(1.2);
        }
    }
    for (depth, p) in depths.iter_mut().zip(&plunge) {
        *depth *= p;
    }

    // Adaptive outer feather, per station. At the outer bank rim the design
    // profile is the water surface, so the hillside there is cut by
    // `axis - surface` meters. A fixed feather would spread that whole cut
    // over 2.5 m — a ~33 m cliff where the path crosses a ridge, which is
    // exactly the vertical fin that used to line the banks. Grading the band
    // with the cut (the same rule `roads` already uses for its falloff) turns
    // the gorge walls into slopes; the `bank` style reshapes the band
    // (praia larga, parede estreita, terraços — [`BankStyle`]). Os estilos
    // VOXEL (gorge/overhang) ficam SEM rampa: o sólido natural fica de pé e
    // a parede é cortada por mods (`voxel/riverbank.rs`).
    let style = spec.bank;
    let erode = !style.is_voxel();
    let curvatures = station_curvatures(&stations);
    let feathers: Vec<f32> = if style.is_voxel() {
        vec![0.0; stations.len()]
    } else {
        axis.iter()
            .zip(surface.iter())
            .map(|(&a, &s)| style.band(feather_base, (a - s).max(0.0)))
            .collect()
    };
    let feather_max = feathers.iter().copied().fold(feather_base, f32::max);

    // The registry radius stays the *water* reach (the `avoid-water` zone):
    // the graded slopes beyond the bank are ordinary terrain, not river —
    // o feather (base ou adaptativo) NÃO entra no raio, senão os spawners
    // evitavam a encosta graduada que o próprio contrato declara terreno.
    let reach = half + bank;
    let extent = half + bank + feather_max + texel * 2.0;
    let owner = format!("river:{index}");

    // Computes organic scalloped lateral distance past `half_local`, staying
    // >= half_local so the underwater seam never splits open.
    let warped_bank_dist = |p: Vec2, d: f32, half_local: f32| -> f32 {
        if !erode || d <= half_local {
            return d;
        }
        let fade_in = smoothstep01(((d - half_local) / 1.4).clamp(0.0, 1.0));
        let fade_out =
            1.0 - smoothstep01(((d - half_local - bank * 0.85) / (bank + 1.5)).clamp(0.0, 1.0));
        let scallop = bank_erosion_fbm(p, (half_local * 1.15).clamp(4.0, 11.0))
            * bank.min(4.0)
            * 0.24
            * fade_in
            * fade_out;
        (d + scallop).max(half_local + 1e-3)
    };

    // Bank + channel profile at a point: the pass-2 design surface.
    let channel_profile = {
        let stations = &stations;
        let surface = &surface;
        let axis = &axis;
        let depths = &depths;
        let halfs = &halfs;
        let curvatures = &curvatures;
        move |p: Vec2| -> f32 {
            let hit = nearest_on_path(stations, p).expect("stations >= 2");
            let d = hit.point.distance(p);
            let surf = station_lerp(surface, &hit);
            let axis_h = station_lerp(axis, &hit);
            let depth = station_lerp(depths, &hit);
            let half_local = station_lerp(halfs, &hit).max(texel * 0.5);
            let outer = if erode {
                river_outer_bias(stations, curvatures, &hit, p)
            } else {
                0.0
            };
            if d <= half_local {
                let t = d / half_local;
                let bed_exp = if erode {
                    (1.5 - 0.35 * outer).clamp(1.12, 1.92)
                } else {
                    1.5
                };
                let edge_mod = if erode {
                    1.0 + 0.22 * outer * smoothstep01(t)
                        + 0.08 * bank_erosion_fbm(p, 5.5) * (1.0 - t * t)
                } else {
                    1.0
                };
                let eff_depth = (depth * edge_mod).max(MIN_CHANNEL_DEPTH);
                surf - eff_depth * (1.0 - t * t).max(0.0).powf(bed_exp)
            } else {
                let d_eff = warped_bank_dist(p, d, half_local);
                let band_span = if erode {
                    bank * (1.0 - 0.25 * outer.max(0.0) + 0.35 * (-outer).max(0.0))
                } else {
                    bank
                };
                let band = ((d_eff - half_local) / band_span.max(1e-4)).clamp(0.0, 1.0);
                let asym_height = if erode {
                    bank_height * (1.0 + 0.24 * outer.max(0.0) - 0.42 * (-outer).max(0.0))
                } else {
                    bank_height
                };
                let mut raised = surf + asym_height * smoothstep01(1.0 - band);
                if erode {
                    let seg = hit.segment.min(stations.len().saturating_sub(2));
                    let flow_dir = (stations[seg + 1] - stations[seg]).normalize_or_zero();
                    let micro_n = bank_erosion_fbm(p, (bank * 0.95).clamp(2.5, 6.5));
                    let rill = bank_erosion_rill(p, flow_dir, (bank * 0.65).clamp(2.0, 4.5));
                    let relief_fade =
                        smoothstep01((band / 0.22).clamp(0.0, 1.0)) * (1.0 - band * 0.35);
                    raised +=
                        relief_fade * (micro_n * 0.24 * bank_height - rill * 0.30 * bank_height);
                }
                raised.min(axis_h + MAX_BANK_RAISE)
            }
        }
    };

    // Pass 1 — banks (raise): fills the near bank band up to the profile.
    if !style.is_voxel() {
        grid.begin_stroke(&format!("{owner}:banks"));
        let mut bank_weight = |p: Vec2| {
            let hit = nearest_on_path(&stations, p).expect("stations >= 2");
            let d = hit.point.distance(p);
            let half_local = station_lerp(&halfs, &hit);
            let feather = station_lerp(&feathers, &hit);
            if d <= half_local || d > half_local + bank + feather {
                return 0.0;
            }
            let d_eff = warped_bank_dist(p, d, half_local);
            let band = ((d_eff - half_local) / bank.max(1e-4)).clamp(0.0, 1.0);
            let mut w = smoothstep01(1.0 - band);
            if d_eff > half_local + bank {
                w *= 1.0 - smoothstep01((d_eff - half_local - bank) / feather.max(1e-4));
            }
            // Confluência: a margem não sobe dentro da lâmina de um corpo
            // anterior (lago ou rio) e entra a rampa só a partir da linha de
            // água — o levantamento fechava a foz com um dique.
            if w > 0.0 {
                for body in lakes {
                    if body.contains(p) {
                        let to_line = body.distance_to_waterline(p);
                        w *= smoothstep01((to_line / BANK_CONFLUENCE_FADE).clamp(0.0, 1.0));
                        if w <= 0.0 {
                            break;
                        }
                    }
                }
            }
            w
        };
        let mut bank_target = |p: Vec2| channel_profile(p);
        river_apply(
            grid,
            &stations,
            extent,
            &mut bank_target,
            &mut bank_weight,
            BrushMode::Raise,
        );
        grid.commit_stroke();
    }

    // Pass 2 — channel + bank cut (lower-only): bowls the channel through the
    // water surface and cuts the hillside down to the bank profile.
    grid.begin_stroke(&owner);
    let mut channel_weight = |p: Vec2| {
        let hit = nearest_on_path(&stations, p).expect("stations >= 2");
        let d = hit.point.distance(p);
        let half_local = station_lerp(&halfs, &hit).max(texel * 0.5);
        let feather = station_lerp(&feathers, &hit);
        if d > half_local + bank + feather {
            return 0.0;
        }
        let d_eff = warped_bank_dist(p, d, half_local);
        if d_eff > half_local + bank + feather {
            return 0.0;
        }
        if d_eff > half_local + bank {
            let t = (d_eff - half_local - bank) / feather.max(1e-4);
            return 1.0 - style.progress(t);
        }
        1.0
    };
    let mut channel_target = |p: Vec2| channel_profile(p);
    // Deliberately **no guard**. The guard clamp is a flat-design device: it
    // exists so a pad/road bed has no bilinear-stencil lip just outside its
    // falloff, where the design surface is still meaningful. A river has no
    // design surface out there — past the bank band `channel_profile` decays
    // to the bare water surface, tens of meters under the hillside it is
    // crossing. Since the guard only ever visits texels the main pass left
    // unweighted (everything beyond `half + bank + feather`), wiring it up
    // here did nothing *except* stamp that water height into a two-texel
    // column at the footprint edge — the vertical fins along every bank.
    river_apply(
        grid,
        &stations,
        extent,
        &mut channel_target,
        &mut channel_weight,
        BrushMode::Lower,
    );
    grid.commit_stroke();

    let water_y = surface.iter().sum::<f32>() / surface.len() as f32;
    // O canal carvado tem perfil `surf - eff_depth * (1 - (d/half_local)^2)^bed_exp`,
    // que atinge a superfície `surf` exatamente em `d = half_local` (`t = 1.0`).
    // (Nos lagos, `waterline_reach` resolve `rim - depth*(1-t^2)^1.5 = rim - offset`;
    // nos rios, o canal já é medido a partir de `surf`, pelo que multiplicar por
    // `waterline_reach` encolhia a lâmina para ~73% do canal e deixava as bordas
    // flutuando acima do leito e a relva a nascer na margem submersa.)
    // Casco O(1) das queries (`WaterBody::hull`): distância máxima das
    // estações ao centroide + a maior meia-largura da linha de água.
    let body_at = centroid(&stations);
    let max_half = halfs.iter().copied().fold(0.0f32, f32::max);
    let hull = stations
        .iter()
        .map(|s| s.distance(body_at))
        .fold(0.0f32, f32::max)
        + max_half;
    Some(WaterBody {
        kind: WaterKind::River,
        at: body_at,
        radius: 0.0,
        carve_radius: reach,
        hull,
        water_y,
        mirror_reach: 1.0,
        shape: LakeShape::default(),
        stations,
        surface_y: surface,
        water_width: width,
        half_width: halfs,
        depths,
        cascades,
        section: Default::default(),
    })
}

/// Folga de procura lateral da secção molhada além de `nominal + bank +
/// feather` (m): margens recuadas por estradas/confluências ainda tocam.
pub const WET_REACH_EXTRA: f32 = 2.0;
/// Tolerância do toque lâmina/terreno (m).
const WET_TOUCH_EPS: f32 = 0.02;
/// Quanto a suavização pode recolher a linha de água para dentro do toque
/// real (m) — mais do que isto volta a faixa de leito seco.
const WET_SMOOTH_RETREAT: f32 = 0.25;
/// Amostras transversais da geometria molhada (área/perímetro).
const WET_SECTION_SAMPLES: usize = bevy_ext_water::hydro::FLOW_LANES;
/// Fração do raio de curvatura que o lado interior pode ocupar (secções
/// vizinhas não se cruzam por dentro da curva).
const WET_INNER_CURVE_FRAC: f32 = 0.85;

/// Secção MOLHADA de cada estação de um rio já carvado: a lâmina enche o
/// canal até tocar o terreno de cada lado (independente), em vez da largura
/// nominal da spec. O carve abre um canal mais largo e assimétrico do que a
/// nominal (bandas de margem, `river_outer_bias` nas curvas, rampas de
/// estrada, confluências) — sem isto ficava uma faixa de leito seco entre a
/// lâmina e a margem. Da geometria sai a hidráulica ([`bevy_ext_water::hydro`]).
///
/// Corre sobre a grelha FINAL (depois das estradas). Margens voxel
/// (`gorge`/`overhang`) ficam no contrato antigo: a parede não está na
/// grelha. Um lado que não toque dentro do teto (encosta a descer, foz) fica
/// **aberto** com a nominal.
pub fn fill_river_section(
    grid: &BrushGrid,
    spec: &RiverSpec,
    body: &mut WaterBody,
    others: &[WaterBody],
) {
    fill_river_section_with_bed(grid, spec, body, others, grid, None);
}

pub(crate) fn fill_river_section_with_bed(
    grid: &BrushGrid,
    spec: &RiverSpec,
    body: &mut WaterBody,
    others: &[WaterBody],
    final_bed: &BrushGrid,
    archive: Option<&mut crate::river_current::RiverCurrents>,
) {
    use bevy_ext_water::hydro::{RiverSection, SectionGeom, solve_hydro};

    let n = body.stations.len();
    if body.kind != WaterKind::River || n < 2 || spec.bank.is_voxel() {
        return;
    }
    let texel = grid.texel();
    let step = (texel * 0.5).max(0.1);
    let bank = min_effective(spec.bank_width, texel);
    let feather = min_effective(FEATHER_WIDTH, texel);
    let stations = body.stations.clone();
    let surf_at = |i: usize| body.surface_y.get(i).copied().unwrap_or(body.water_y);

    let dir_at = |i: usize| -> Vec2 {
        let a = stations[i.saturating_sub(1)];
        let b = stations[(i + 1).min(n - 1)];
        (b - a).normalize_or(Vec2::X)
    };
    // Curvatura geométrica (rad/m) e lado interior: ±2 estações.
    let curvature = |i: usize| -> (f32, bool) {
        let a = stations[i.saturating_sub(2)];
        let b = stations[i];
        let c = stations[(i + 2).min(n - 1)];
        let d1 = (b - a).normalize_or_zero();
        let d2 = (c - b).normalize_or_zero();
        if d1 == Vec2::ZERO || d2 == Vec2::ZERO {
            return (0.0, false);
        }
        let cross = d1.x * d2.y - d1.y * d2.x;
        let angle = d1.dot(d2).clamp(-1.0, 1.0).acos();
        let run = 0.5 * (a.distance(b) + b.distance(c));
        // cross > 0: vira para +perp → o interior é o lado direito (+perp).
        (angle / run.max(0.5), cross > 0.0)
    };
    // `others` = os outros corpos (o chamador exclui este).
    let in_other = |p: Vec2| others.iter().any(|o| o.surface_y_at(p).is_some());

    let mut raw_l = vec![0.0f32; n];
    let mut raw_r = vec![0.0f32; n];
    let mut open = vec![0u8; n];
    for i in 0..n {
        let st = stations[i];
        let surf = surf_at(i);
        let nominal = body.half_width_at(i);
        let dir = dir_at(i);
        let perp = Vec2::new(-dir.y, dir.x);
        let cap = nominal + bank + feather + WET_REACH_EXTRA;
        let confluence = in_other(st);
        let dry_axis = grid.sample(st.x, st.y) >= surf - WET_TOUCH_EPS;
        for (side, sgn) in [(0usize, -1.0f32), (1, 1.0)] {
            let at = |o: f32| st + perp * (o * sgn);
            let wet = |o: f32| {
                let q = at(o);
                grid.sample(q.x, q.y) < surf - WET_TOUCH_EPS
            };
            let mut touch: Option<f32> = None;
            if !confluence && !dry_axis {
                let mut prev = 0.0f32;
                let mut o = step;
                while o <= cap {
                    if !wet(o) {
                        // Bissecção sub-texel entre o último molhado e este.
                        let (mut lo, mut hi) = (prev, o);
                        for _ in 0..6 {
                            let mid = 0.5 * (lo + hi);
                            if wet(mid) {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        touch = Some(0.5 * (lo + hi));
                        break;
                    }
                    prev = o;
                    o += step;
                }
            }
            let w = match touch {
                Some(t) => t,
                None => {
                    // Eixo seco (degrau da grelha numa descida — a malha
                    // levanta a lâmina) fica fechado na nominal; confluência
                    // ou encosta sem toque ficam ABERTAS.
                    if !dry_axis {
                        open[i] |= 1 << side;
                    }
                    nominal
                }
            };
            if side == 0 {
                raw_l[i] = w;
            } else {
                raw_r[i] = w;
            }
        }
    }

    // Suavização ao longo do rio (mediana 5 + caixa ±1): mata picos de um
    // texel (pedra, degrau da grelha) sem recolher a linha para dentro do
    // toque real mais do que WET_SMOOTH_RETREAT.
    let smooth = |raw: &[f32]| -> Vec<f32> {
        let mut med: Vec<f32> = (0..n)
            .map(|i| {
                let a = i.saturating_sub(2);
                let b = (i + 2).min(n - 1);
                let mut w: Vec<f32> = raw[a..=b].to_vec();
                w.sort_by(|x, y| x.total_cmp(y));
                w[w.len() / 2]
            })
            .collect();
        box_smooth(&mut med, 1);
        med.iter()
            .zip(raw)
            .map(|(&m, &r)| m.max(r - WET_SMOOTH_RETREAT))
            .collect()
    };
    let mut wet_l = smooth(&raw_l);
    let mut wet_r = smooth(&raw_r);
    for i in 0..n {
        let (k, inner_right) = curvature(i);
        if k > 1e-4 {
            let limit = WET_INNER_CURVE_FRAC / k;
            let w = if inner_right { &mut wet_r[i] } else { &mut wet_l[i] };
            *w = w.min(limit);
        }
        let floor = (texel * 0.5).max(0.3);
        wet_l[i] = wet_l[i].max(floor);
        wet_r[i] = wet_r[i].max(floor);
    }

    // Geometria molhada: profundidade real sobre a secção.
    let mut lane_depths = Vec::with_capacity(n);
    let geoms: Vec<SectionGeom> = (0..n)
        .map(|i| {
            let st = stations[i];
            let surf = surf_at(i);
            let dir = dir_at(i);
            let perp = Vec2::new(-dir.y, dir.x);
            let (l, r) = (wet_l[i], wet_r[i]);
            let width = l + r;
            let k = WET_SECTION_SAMPLES;
            let dx = width / (k - 1) as f32;
            let mut depths = [0.; WET_SECTION_SAMPLES];
            let mut area = 0.0f32;
            let mut perimeter = 0.0f32;
            let mut max_depth = 0.0f32;
            let mut prev: Option<f32> = None;
            for j in 0..k {
                let o = -l + dx * j as f32;
                let q = st + perp * o;
                // As pontas são a linha de água (profundidade 0).
                let d = if j == 0 || j == k - 1 {
                    0.0
                } else {
                    (surf - grid.sample(q.x, q.y)).clamp(0.0, 40.0)
                };
                depths[j] = if j == 0 || j + 1 == k {
                    0.
                } else {
                    (surf - final_bed.sample(q.x, q.y)).clamp(0., 40.)
                };
                max_depth = max_depth.max(d);
                if let Some(pd) = prev {
                    area += 0.5 * (pd + d) * dx;
                    perimeter += (dx * dx + (d - pd) * (d - pd)).sqrt();
                }
                prev = Some(d);
            }
            lane_depths.push(depths);
            SectionGeom {
                area,
                width,
                perimeter,
                max_depth,
            }
        })
        .collect();

    let surface: Vec<f32> = (0..n).map(surf_at).collect();
    let hydro = solve_hydro(
        &stations,
        &surface,
        &geoms,
        &wet_l,
        &wet_r,
        &body.cascades,
    );
    if hydro.len() != n {
        return;
    }
    {
        // Uma linha por rio no load: QA da secção sem abrir o jogo.
        let nominal = (0..n).map(|i| 2.0 * body.half_width_at(i)).sum::<f32>() / n as f32;
        let wet = (0..n).map(|i| wet_l[i] + wet_r[i]).sum::<f32>() / n as f32;
        let open_sides: u32 = open.iter().map(|o| o.count_ones()).sum();
        let (vmin, vmax) = hydro
            .iter()
            .fold((f32::MAX, 0.0f32), |(a, b), h| (a.min(h.speed), b.max(h.speed)));
        let eddies = hydro
            .iter()
            .filter(|h| h.eddy_left.max(h.eddy_right) > 0.3)
            .count();
        bevy::log::info!(
            "river section: {n} estações, largura média {wet:.1} m (nominal {nominal:.1}), \
             {open_sides} lados abertos, corrente {vmin:.2}–{vmax:.2} m/s, {eddies} estações com remanso"
        );
    }
    body.section = RiverSection {
        current: Vec::new(),
        wet_left: wet_l,
        wet_right: wet_r,
        open,
        hydro,
    };
    match archive {
        Some(archive) => archive.resolve(&mut body.section, &stations, &lane_depths),
        None => body.section.bake_current(&stations, &lane_depths),
    }
    // Casco O(1) das queries com a secção molhada (pode passar da nominal).
    body.hull = stations
        .iter()
        .map(|s| s.distance(body.at))
        .fold(0.0f32, f32::max)
        + body.max_water_half();
}

/// One river carve pass: AABB over all stations; the closures spatially
/// filter (nearest-on-path distance).
fn river_apply(
    grid: &mut BrushGrid,
    stations: &[Vec2],
    extent: f32,
    target: &mut dyn FnMut(Vec2) -> f32,
    weight: &mut dyn FnMut(Vec2) -> f32,
    mode: BrushMode,
) {
    let (min_x, min_z, max_x, max_z) = stations.iter().fold(
        (
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ),
        |(x0, z0, x1, z1), p| (x0.min(p.x), z0.min(p.y), x1.max(p.x), z1.max(p.y)),
    );
    grid.apply(BrushRequest {
        mode,
        min_x: min_x - extent,
        min_z: min_z - extent,
        max_x: max_x + extent,
        max_z: max_z + extent,
        target,
        weight,
    });
}

fn centroid(points: &[Vec2]) -> Vec2 {
    points.iter().sum::<Vec2>() / points.len().max(1) as f32
}

/// Travessias rio × cliffs autorados, resolvidas sobre as SPECS (2D) — o
/// carve do rio corre ANTES das bandas de cliff existirem (que são
/// resolvidas contra a grid carvada), portanto o perfil do rio tem de ser
/// conduzido por hints. Cada cruzamento a menos de
/// `(width_cliff + width_rio)/2` vira um [`FallHint`]: hold do perfil a
/// montante da crista + queda garantida a jusante (`height` autoral do
/// cliff; height auto → [`WATERFALL_DROP`]). Determinístico: só geometria
/// das specs, sem RNG.
pub fn river_cliff_crossings(
    river: &RiverSpec,
    cliffs: &[super::cliffs::CliffSpec],
) -> Vec<FallHint> {
    let mut hints: Vec<FallHint> = Vec::new();
    if river.path.len() < 2 {
        return hints;
    }
    for cliff in cliffs {
        if cliff.path.len() < 2 {
            continue;
        }
        let min_drop = cliff
            .height
            .filter(|h| h.is_finite() && *h > 0.0)
            .unwrap_or(WATERFALL_DROP);
        let tol = (cliff.width + river.width) * 0.5;
        for w in river.path.windows(2) {
            for c in cliff.path.windows(2) {
                if let Some(p) = seg_seg_touch(w[0], w[1], c[0], c[1], tol) {
                    // Um hint por segmento de rio chega — cruzamentos
                    // duplicados (crista a acompanhar o rio) dedupam-se.
                    if !hints.iter().any(|h| h.at.distance(p) < 4.0) {
                        hints.push(FallHint { at: p, min_drop });
                    }
                    break;
                }
            }
        }
    }
    hints
}

/// Ponto mais próximo no segmento `a0→a1` do segmento `b0→b1`; `None` se a
/// distância mínima entre os dois exceder `tol` (não se tocam).
fn seg_seg_touch(a0: Vec2, a1: Vec2, b0: Vec2, b1: Vec2, tol: f32) -> Option<Vec2> {
    let (d1, d2) = (a1 - a0, b1 - b0);
    let r = a0 - b0;
    let (a, e) = (d1.length_squared(), d2.length_squared());
    let (c, f) = (d1.dot(r), d2.dot(r));
    let b = d1.dot(d2);
    let denom = a * e - b * b;
    let (mut s, mut t) = (0.0f32, 0.0f32);
    if denom > 1e-12 {
        s = ((b * f - c * e) / denom).clamp(0.0, 1.0);
    }
    if e > 1e-12 {
        t = (b * s + f) / e;
        if t < 0.0 {
            t = 0.0;
            s = if a > 1e-12 {
                (-c / a).clamp(0.0, 1.0)
            } else {
                0.0
            };
        } else if t > 1.0 {
            t = 1.0;
            s = if a > 1e-12 {
                ((b - c) / a).clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
    }
    let (pa, pb) = (a0 + d1 * s, b0 + d2 * t);
    (pa.distance_squared(pb) <= tol * tol).then_some(pa)
}

/// In-place moving average over a window of `±half` entries (edges clamp).
fn box_smooth(values: &mut [f32], half: usize) {
    if half == 0 || values.len() < 3 {
        return;
    }
    let n = values.len();
    let smoothed: Vec<f32> = (0..n)
        .map(|i| {
            let a = i.saturating_sub(half);
            let b = (i + half + 1).min(n);
            values[a..b].iter().sum::<f32>() / (b - a) as f32
        })
        .collect();
    values.copy_from_slice(&smoothed);
}

/// Builds the lake water surface mesh: a 72-segment two-ring disc following
/// the organic contour. Positions are **world space**. `water_y` is the mirror
/// height resolved by the carve ([`WaterBody::water_y`]) so the mesh always
/// matches the registry.
///
/// Vertex contract shared with `water.wgsl`: colour rgb = body colour,
/// colour **alpha = geometric shore mask only**, and
/// **uv.x = [`LakeSpec::opacity`]** — the shader reads it as the extinction
/// scale of the water column, so `opacity` now controls how *murky* the body
/// is instead of flattening a constant transparency over the whole mirror.
/// **uv.y = water depth** (water_y − leito da grid do carve, assado por
/// vértice): o shader usa-a como coluna analítica em vez do depth prepass —
/// LOD-independente, sem faixas nas fronteiras de chunk.
pub fn lake_water_mesh(spec: &LakeSpec, water_y: f32, grid: &BrushGrid) -> ChunkMeshData {
    let shape = LakeShape::from_authoring(spec.at, &spec.shape);
    let y = water_y;
    let murk = spec.opacity;
    // O espelho acaba na linha de água REAL da taça (onde o perfil cruza a
    // lâmina), não no contorno nominal: nas taludes fundos a taça continua
    // molhada para lá do contorno, nos lagos rasos o contorno já é praia
    // seca. Sem isto sobrava um anel de leito submerso sem água (ou lâmina
    // sobre areia seca, nos rasos). O MESMO fator vive no registry
    // (`WaterBody::mirror_reach`) — ver [`lake_mirror_reach`].
    let reach = lake_mirror_reach(spec.depth, spec.water_offset);
    // `water_offset >= depth` (uma taça mais rasa que a lâmina) não cruza a
    // linha de água: o reach é 0 e todos os anéis colapsavam no centro — um
    // espelho de área ZERO cujos índices não eram vazios, portanto o
    // `spawn_water` ainda o spawnava. Sem espelho, não há mesh.
    if reach <= 0.0 {
        return ChunkMeshData::default();
    }
    let push = |mesh: &mut ChunkMeshData, p: Vec2, _radial: f32, mask: f32| {
        // Coluna vertical: o leito É a grid (o carve escreveu a taça lá).
        let depth = (water_y - grid.sample(p.x, p.y)).clamp(0.05, 40.0);
        mesh.positions.push([p.x, y, p.y]);
        mesh.normals.push([0.0, 1.0, 0.0]);
        mesh.uvs.push([murk, depth]);
        mesh.colors
            .push([spec.color[0], spec.color[1], spec.color[2], mask]);
    };

    let mut mesh = ChunkMeshData::default();
    // Fade de ILHAS: a lâmina some sobre cada ilha (a praia da ilha é o
    // próprio domo do carve — o espelho não pode cortá-la).
    let island_mask = |p: Vec2| {
        spec.islands
            .iter()
            .map(|island| island.surface_mask(p))
            .product::<f32>()
    };
    // Center vertex.
    push(&mut mesh, spec.at, 0.0, 1.0 * island_mask(spec.at));
    // Anéis concêntricos: o inner fica sem máscara, o outer desvanece para a
    // margem. OITO anéis (era 2) — densidade que o deslocamento de VÉRTICE
    // do shader precisa para as ondas não lerem como losangos; 577 vértices
    // por lago é irrelevante.
    const RING_COUNT: usize = 8;
    for ring in 0..RING_COUNT {
        let radial = (ring + 1) as f32 / RING_COUNT as f32; // 1/8..1
        for i in 0..LAKE_FAN_SEGMENTS {
            let theta = i as f32 / LAKE_FAN_SEGMENTS as f32 * std::f32::consts::TAU;
            let r = shape.contour(spec.radius, theta) * reach * radial;
            let p = spec.at + Vec2::new(theta.cos(), theta.sin()) * r;
            let mask = (1.0 - smoothstep01((radial - (1.0 - WATER_EDGE_FADE)) / WATER_EDGE_FADE))
                * island_mask(p);
            push(&mut mesh, p, radial, mask);
        }
    }
    // Center fan (ring 0).
    let seg = LAKE_FAN_SEGMENTS as u32;
    let inner0 = 1u32;
    for i in 0..LAKE_FAN_SEGMENTS as u32 {
        let a = inner0 + i;
        let b = inner0 + (i + 1) % seg;
        mesh.indices.extend_from_slice(&[0, b, a]);
    }
    // Bandas entre anéis consecutivos.
    for ring in 0..(RING_COUNT as u32 - 1) {
        let a0 = inner0 + ring * seg;
        let b0 = inner0 + (ring + 1) * seg;
        for i in 0..seg {
            let a = a0 + i;
            let b = a0 + (i + 1) % seg;
            let c = b0 + i;
            let d = b0 + (i + 1) % seg;
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    mesh
}

/// Builds the river water ribbon: three vertices per station (left/center/
/// right of the centerline), `y` per station surface, the shore mask fading
/// over the outer quarter of the width. Positions are **world space**.
///
/// Same vertex contract as [`lake_water_mesh`]: colour alpha is the shore mask
/// and **uv.x carries [`RiverSpec::opacity`]** as the extinction scale;
/// **uv.y = water depth** (a EFETIVA do registry, por estação — o shader
/// usa-a como coluna analítica em vez do depth prepass).
pub fn river_water_mesh(spec: &RiverSpec, body: &WaterBody) -> ChunkMeshData {
    let mut mesh = ChunkMeshData::default();
    let n = body.stations.len();
    if n < 2 {
        return mesh;
    }
    // A meia-largura de cada estação vem do registry (`half_width_at`) — o
    // carve já a guarda EFETIVA (escalada pelo reach da linha de água, ver
    // [`waterline_reach`]); pools abrem, rápidos apertam.
    let murk = spec.opacity;
    // FIVE vertices per station (left → right): the shore mask fades on the
    // outer quarter of each half, so the center stays unmasked. Eram 3 —
    // mas o deslocamento de onda no VÉRTICE (water.wgsl) amostrado a 3
    // pontos numa largura de 16 m produzia dois planos gigantes; 5 pontos
    // (≈4 m entre vértices) dão às ondas geometria contínua.
    const CROSS_VERTS: usize = 5;
    let mask_at = |v: f32| -> f32 {
        let edge = (((v - 0.5).abs() * 2.0 - (1.0 - WATER_EDGE_FADE * 2.0)).max(0.0)
            / (WATER_EDGE_FADE * 2.0))
            .clamp(0.0, 1.0);
        1.0 - edge
    };
    for (i, st) in body.stations.iter().enumerate() {
        let next = body.stations[(i + 1).min(n - 1)];
        let prev = body.stations[i.saturating_sub(1)];
        let dir = (next - prev).normalize_or_zero();
        let perp = Vec2::new(-dir.y, dir.x);
        let y = body.surface_y[i];
        // Meia-largura EFETIVA da estação (pools abrem, rápidos apertam).
        let half_i = body.half_width_at(i);
        for v in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            let p = *st + perp * (half_i * (v * 2.0 - 1.0));
            mesh.positions.push([p.x, y, p.y]);
            mesh.normals.push([0.0, 1.0, 0.0]);
            mesh.uvs.push([murk, body.depth_at(i, spec.depth)]);
            mesh.colors
                .push([spec.color[0], spec.color[1], spec.color[2], mask_at(v)]);
        }
    }
    for i in 0..(n - 1) {
        // Cascata/cachoeira: em vez da rampa linear entre cotas, FACE
        // VERTICAL — a água despenca do lip (borda de montante) até à
        // lâmina da base. Mesmo contrato de vértices (uv.x murk, alpha=1:
        // uma queda não tem margem seca); normais horizontais (a face é
        // vertical; o shader usa a geométrica para o fresnel rasante).
        if let Some(&c) = body.cascades.iter().find(|c| i >= c.lip && i < c.base) {
            // Parede (rio × cliff): UM quadro do brow ao toe, desenhado no
            // primeiro segmento da queda; os segmentos seguintes NÃO
            // ganham ribbon — o meio da queda é rocha cortada, não rio.
            if c.wall && i != c.lip {
                continue;
            }
            let (st0, top_y, st1, bot_y) = if c.wall {
                (
                    body.stations[c.lip],
                    c.top_y,
                    body.stations[c.base],
                    c.bot_y,
                )
            } else {
                (
                    body.stations[i],
                    body.surface_y[i],
                    body.stations[i + 1],
                    body.surface_y[i + 1],
                )
            };
            let dir = (st1 - st0).normalize_or_zero();
            let perp = Vec2::new(-dir.y, dir.x);
            // A face pende ligeiramente para jusante: na cascata, borda de
            // topo a 75 % do segmento (os segmentos de continuação ficam a
            // pique sobre a própria estação — cortina contínua do lip à
            // base); na parede, 1.2 m de voo livre sobre o brow.
            let lean = if c.wall {
                1.2
            } else if i == c.lip {
                st0.distance(st1) * 0.75
            } else {
                0.0
            };
            let top_c = st0 + dir * lean;
            // Cortina da cachoeira alarga ([`WATERFALL_CURTAIN`] ×) — a
            // água ao despencar abre e lava as paredes do caldeirão.
            let wide = if c.waterfall { WATERFALL_CURTAIN } else { 1.0 };
            let (h0_i, h1_i) = if c.wall { (c.lip, c.base) } else { (i, i + 1) };
            let half0 = body.half_width_at(h0_i) * wide;
            let half1 = body.half_width_at(h1_i) * wide;
            // Coluna da FACE = a do poço a jusante (a queda despenca para
            // água funda; a face vertical lê a absorção do caldeirão).
            let face_depth = body.depth_at(if c.wall { c.base } else { i + 1 }, spec.depth);
            let base = mesh.positions.len() as u32;
            for (c, h, y) in [(top_c, half0, top_y), (st1, half1, bot_y)] {
                for v in [0.0_f32, 0.5, 1.0] {
                    let p = c + perp * (h * (v * 2.0 - 1.0));
                    mesh.positions.push([p.x, y, p.y]);
                    mesh.normals.push([dir.x, 0.0, dir.y]);
                    mesh.uvs.push([murk, face_depth]);
                    mesh.colors
                        .push([spec.color[0], spec.color[1], spec.color[2], 1.0]);
                }
            }
            // Verso com normal PRÓPRIA: os 4 triângulos de trás partilhavam
            // os vértices da face — normal horizontal a apontar SEMPRE a
            // jusante — e liam-se como painel escuro visto de montante.
            // Duplicam-se os 6 vértices com a normal achatada para +Y: o
            // verso ilumina como a própria lâmina; de jusante nada muda (a
            // face mantém a horizontal e o fresnel rasante).
            let back = mesh.positions.len() as u32;
            for k in 0..6usize {
                let j = base as usize + k;
                mesh.positions.push(mesh.positions[j]);
                mesh.normals.push([0.0, 1.0, 0.0]);
                mesh.uvs.push(mesh.uvs[j]);
                mesh.colors.push(mesh.colors[j]);
            }
            let (l0, c0, r0) = (base, base + 1, base + 2);
            let (l1, c1, r1) = (base + 3, base + 4, base + 5);
            let (b0, bc0, br0) = (back, back + 1, back + 2);
            let (b1, bc1, br1) = (back + 3, back + 4, back + 5);
            mesh.indices.extend_from_slice(&[
                l0, l1, c0, c0, l1, c1, // left half (visto de jusante)
                c0, c1, r0, r0, c1, r1, // right half
                b1, b0, bc1, bc1, b0, bc0, // verso (cull_mode None) com os
                bc1, bc0, br1, br1, bc0, br0, // vértices próprios (+Y)
            ]);
            continue;
        }
        // Vertices: CROSS_VERTS por estação; um par de triângulos por faixa
        // transversal (o mesmo padrão de winding do l0-l1-c0 antigo).
        let per = CROSS_VERTS as u32;
        for k in 0..(per - 1) {
            let a = (i as u32) * per + k;
            let b = a + 1;
            let c = a + per;
            let d = c + 1;
            // Winding +Y (a convenção do mesh do lago): `a,c,b` olhava para
            // baixo e o `is_front` do shader desligava a onda no rio.
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    mesh
}

/// High-density water mesh carrying downstream flow velocity `(vx, vz)` in `uv_b`.
#[derive(Debug, Clone, Default)]
pub struct WaterMeshData {
    pub mesh: ChunkMeshData,
    /// Downstream surface velocity `(vx, vz)` in m/s (`(0, 0)` on lakes).
    pub uv_b: Vec<[f32; 2]>,
    /// Rio com secção molhada: `(bank_dist_m, froude, eddy, open_side)` por
    /// vértice (vai no `ATTRIBUTE_TANGENT`; o shader lê-o cru). Vazio = sem
    /// secção (lagos, corpos antigos). Cortina: (transversal_m, -2, t, tempo_de_voo_s).
    pub hydro: Vec<[f32; 4]>,
}

/// Atributo hidráulico neutro (cortinas de cachoeira): longe da margem,
/// regime rápido, sem remanso.
pub const HYDRO_NEUTRAL: [f32; 4] = [99.0, 2.0, 0.0, 0.0];

/// Builds a high-density tessellated lake mesh (~0.45 m radial rings and ~0.55 m
/// perimeter spacing) so Gerstner swells, Kelvin wakes, and circular wave rings
/// deform geometrically without diamond faceting.
pub fn lake_water_mesh_dense(spec: &LakeSpec, water_y: f32, grid: &BrushGrid) -> WaterMeshData {
    let shape = LakeShape::from_authoring(spec.at, &spec.shape);
    let reach = lake_mirror_reach(spec.depth, spec.water_offset);
    if reach <= 0.0 {
        return WaterMeshData::default();
    }
    let nominal_r = (spec.radius * reach).max(0.5);
    // Slight outer skirt (~0.9 m) tucks under rising dry banks so DEPTH_PREPASS
    // defines a crisp, living shoreline with full contact foam right up to the sand.
    let skirt_scale = 1.0 + (0.9 / nominal_r).clamp(0.025, 0.09);
    let outer_r = nominal_r * skirt_scale;
    let ring_count = (outer_r / 0.45).round().clamp(16.0, 96.0) as usize;
    let seg_count = ((std::f32::consts::TAU * outer_r) / 0.55)
        .round()
        .clamp(72.0, 256.0) as usize;

    let mut data = WaterMeshData::default();
    let island_mask = |p: Vec2| {
        spec.islands
            .iter()
            .map(|island| island.surface_mask(p))
            .product::<f32>()
    };
    let push = |out: &mut WaterMeshData, p: Vec2, ground: f32, mask: f32| {
        let depth = (water_y - ground).clamp(0.02, 40.0);
        out.mesh.positions.push([p.x, water_y, p.y]);
        out.mesh.normals.push([0.0, 1.0, 0.0]);
        out.mesh.uvs.push([spec.opacity, depth]);
        out.mesh
            .colors
            .push([spec.color[0], spec.color[1], spec.color[2], mask]);
        out.uv_b.push([0.0, 0.0]);
    };

    push(
        &mut data,
        spec.at,
        grid.sample(spec.at.x, spec.at.y),
        island_mask(spec.at),
    );
    // Keep mask = 1.0 across the real waterline where dry terrain rises to contain
    // the water (so shore contact foam and swash aren't faded out 1.8 m early).
    // Where the perimeter opens into a confluence or low slope, fade softly over
    // the outermost ~0.75 m so no hard edge floats in mid-air.
    let open_edge_band = (0.75 / outer_r).clamp(0.04, 0.14);
    for ring in 0..ring_count {
        let radial = (ring + 1) as f32 / ring_count as f32;
        let safety_fade = 1.0 - smoothstep01(((radial - 0.94) / 0.06).clamp(0.0, 1.0));
        let open_fade =
            1.0 - smoothstep01(((radial - (1.0 - open_edge_band)) / open_edge_band).clamp(0.0, 1.0));
        for i in 0..seg_count {
            let theta = i as f32 / seg_count as f32 * std::f32::consts::TAU;
            let r = shape.contour(spec.radius, theta) * reach * skirt_scale * radial;
            let p = spec.at + Vec2::new(theta.cos(), theta.sin()) * r;
            let ground = grid.sample(p.x, p.y);
            let skirt = if ground >= water_y - 0.06 {
                safety_fade
            } else {
                open_fade
            };
            push(&mut data, p, ground, skirt * island_mask(p));
        }
    }

    let seg = seg_count as u32;
    let inner0 = 1u32;
    for i in 0..seg {
        let a = inner0 + i;
        let b = inner0 + (i + 1) % seg;
        data.mesh.indices.extend_from_slice(&[0, b, a]);
    }
    for ring in 0..(ring_count as u32 - 1) {
        let a0 = inner0 + ring * seg;
        let b0 = inner0 + (ring + 1) * seg;
        for i in 0..seg {
            let a = a0 + i;
            let b = a0 + (i + 1) % seg;
            let c = b0 + i;
            let d = b0 + (i + 1) % seg;
            data.mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    data
}

/// Decides whether a cascade should use a free-falling ballistic sheet instead
/// of a terrain-hugging rapid/cascade reach. Only true cliff walls (`c.wall`)
/// or genuine single-segment vertical drops where the ground actually falls
/// away beneath the arc use a ballistic curtain; long mountain descents hug
/// every station and bend of the carved channel.
fn is_ballistic_cascade(body: &WaterBody, c: &CascadeInfo, grid: Option<&BrushGrid>) -> bool {
    if c.wall {
        return true;
    }
    if c.base <= c.lip || c.base - c.lip > 1 {
        return false;
    }
    let drop = c.top_y - c.bot_y;
    if drop < 2.5 {
        return false;
    }
    let st0 = body.stations[c.lip];
    let st1 = body.stations[c.base];
    let span = st0.distance(st1);
    if span > 4.5 {
        return false;
    }
    if let Some(g) = grid {
        let mid = st0.lerp(st1, 0.5);
        let mid_arc_y = c.top_y - drop * (0.08 * 0.5 + 0.92 * 0.25);
        let ground = g.sample(mid.x, mid.y);
        if ground > mid_arc_y {
            return false;
        }
    }
    true
}

/// Builds a high-density tessellated river ribbon (~0.60 m longitudinal step, 19
/// cross-channel vertices with bank-sheared velocity in `uv_b`) plus curved
/// parabolic waterfall sheets across true vertical cascades.
pub fn river_water_mesh_dense(spec: &RiverSpec, body: &WaterBody) -> WaterMeshData {
    river_water_mesh_dense_on_grid(spec, body, None)
}

/// Like [`river_water_mesh_dense`], but samples the live terrain `grid` so the
/// river mesh tucks cleanly into rising banks (sub-pixel DEPTH_PREPASS shoreline
/// with zero floating gap), encodes real per-vertex bed depth, and keeps steep
/// mountain descents hugging the channel bed.
pub fn river_water_mesh_dense_on_grid(
    spec: &RiverSpec,
    body: &WaterBody,
    grid: Option<&BrushGrid>,
) -> WaterMeshData {
    let mut data = WaterMeshData::default();
    let n = body.stations.len();
    if n < 2 {
        return data;
    }
    const CROSS_VERTS: usize = 19;
    let murk = spec.opacity;
    let mask_at = |v: f32| -> f32 {
        let u = (v - 0.5).abs() * 2.0;
        1.0 - smoothstep01(((u - 0.86) / 0.14).clamp(0.0, 1.0))
    };

    let ballistic_cascades: Vec<&CascadeInfo> = body
        .cascades
        .iter()
        .filter(|c| {
            c.lip < n && c.base < n && c.base > c.lip && is_ballistic_cascade(body, c, grid)
        })
        .collect();

    let cascade_at = |seg: usize| -> Option<&CascadeInfo> {
        ballistic_cascades
            .iter()
            .copied()
            .find(|c| seg >= c.lip && seg < c.base)
    };

    // Emit contiguous non-ballistic river reaches (including steep mountain
    // rapids/cascades that hug the channel bed and curves).
    // Store the actual asymmetric bank rows so curtains meet both reaches on bends.
    let mut bank_rows = vec![None; n];
    let mut reach_start: Option<usize> = None;
    for i in 0..=n {
        let is_seg_cascade = i + 1 < n && cascade_at(i).is_some();
        let continue_reach = i < n && !is_seg_cascade;
        if continue_reach {
            if reach_start.is_none() {
                reach_start = Some(i);
            }
            continue;
        }
        // If `i` entered a ballistic cascade at `i`, the upstream reach ends AT station `i` (the lip).
        let end_station = if i < n && is_seg_cascade { i } else { n - 1 };
        if let Some(start) = reach_start.take() {
            if end_station > start {
                bank_rows[start] = Some(data.mesh.positions.len());
                emit_dense_river_reach(
                    &mut data,
                    spec,
                    body,
                    grid,
                    start..=end_station,
                    CROSS_VERTS,
                    murk,
                    mask_at,
                );
                bank_rows[end_station] = Some(data.mesh.positions.len() - CROSS_VERTS);
            }
        }
        // Wait until after the ballistic cascade ends to start the next reach at `c.base`.
        if i + 1 < n && is_seg_cascade {
            reach_start = None;
        }
    }

    if !ballistic_cascades.is_empty() && data.hydro.is_empty() {
        // Legacy reaches have no measured section. Keep their shader fallback.
        data.hydro
            .resize(data.mesh.positions.len(), [99.0, -1.0, 0.0, 0.0]);
    }
    for c in ballistic_cascades {
        emit_curved_waterfall_sheet(
            &mut data,
            spec,
            body,
            c,
            CROSS_VERTS,
            [bank_rows[c.lip], bank_rows[c.base]],
        );
    }

    data
}

fn catmull_rom_vec2(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, t: f32) -> Vec2 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

#[allow(clippy::too_many_arguments)]
fn emit_dense_river_reach(
    data: &mut WaterMeshData,
    spec: &RiverSpec,
    body: &WaterBody,
    grid: Option<&BrushGrid>,
    range: std::ops::RangeInclusive<usize>,
    cross_verts: usize,
    murk: f32,
    mask_at: impl Fn(f32) -> f32,
) {
    let s0 = *range.start();
    let s1 = *range.end();
    if s1 <= s0 {
        return;
    }
    struct Sample {
        segment: usize,
        t: f32,
        pos: Vec2,
        dir: Vec2,
        y: f32,
        half: f32,
        depth: f32,
        slope: f32,
        /// Secção molhada: meias-larguras por lado, lados abertos e
        /// hidráulica (`None` = contrato antigo).
        wet: Option<(f32, f32, u8, bevy_ext_water::hydro::StationHydro)>,
    }
    let section = body.has_section();
    let mut samples: Vec<Sample> = Vec::new();
    for i in s0..s1 {
        let a = body.stations[i];
        let b = body.stations[i + 1];
        let p0 = body.stations[i.saturating_sub(1).max(s0)];
        let p3 = body.stations[(i + 2).min(s1)];
        // Use the same station frames that measured the bank widths. Taking
        // the tangent of each tiny spline substep concentrates a whole turn at
        // one row and folds wide banks back over the surface.
        let forward = (b - a).normalize_or(Vec2::X);
        let dir_a = (b - p0).normalize_or(forward);
        let dir_b = (p3 - a).normalize_or(forward);
        let seg_len = a.distance(b).max(0.05);
        let ya = body.surface_y.get(i).copied().unwrap_or(body.water_y);
        let yb = body.surface_y.get(i + 1).copied().unwrap_or(body.water_y);
        let slope = ((ya - yb) / seg_len).max(0.0);
        // Curvas apertadas também densificam: a secção assimétrica muda
        // depressa e a margem exterior precisa de vértices.
        let turn = (b - a)
            .normalize_or_zero()
            .dot((p3 - b).normalize_or_zero())
            .clamp(-1.0, 1.0)
            .acos();
        let step_m = if slope > 0.22 {
            0.42
        } else if turn > 0.22 {
            0.45
        } else {
            0.60
        };
        let substeps = ((seg_len / step_m).ceil() as usize).clamp(1, 72);
        let ha = body.half_width_at(i);
        let hb = body.half_width_at(i + 1);
        let da = body.depth_at(i, spec.depth);
        let db = body.depth_at(i + 1, spec.depth);
        let k_end = if i + 1 == s1 { substeps + 1 } else { substeps };
        for k in 0..k_end {
            let t = k as f32 / substeps as f32;
            let lin = a.lerp(b, t);
            let spline = catmull_rom_vec2(p0, a, b, p3, t);
            // Gentle 35% spline blend rounds kinks while staying safely inside the carved bed.
            let pos = lin.lerp(spline, 0.35);
            let mut y = ya + (yb - ya) * t;
            // On steep mountain descents, ensure substeps clear slight convex bumps in the
            // carved heightmap so the stream never breaks into dry patches mid-channel.
            if let Some(g) = grid {
                if slope > 0.14 {
                    let gc = g.sample(pos.x, pos.y);
                    if y < gc + 0.08 {
                        y = (gc + 0.08).min(y + 0.40);
                    }
                }
            }
            let wet = section.then(|| {
                let sec = &body.section;
                let l = sec.wet_left[i] + (sec.wet_left[i + 1] - sec.wet_left[i]) * t;
                let r = sec.wet_right[i] + (sec.wet_right[i + 1] - sec.wet_right[i]) * t;
                let open = sec.open[i] | sec.open[i + 1];
                let h = bevy_ext_water::hydro::StationHydro::lerp(
                    &sec.hydro[i],
                    &sec.hydro[i + 1],
                    t,
                );
                (l, r, open, h)
            });
            samples.push(Sample {
                segment: i, t,
                pos,
                dir: dir_a.lerp(dir_b, t).normalize_or(forward),
                y,
                half: ha + (hb - ha) * t,
                depth: da + (db - da) * t,
                slope,
                wet,
            });
        }
    }

    let base_vertex = data.mesh.positions.len() as u32;
    let m = samples.len();
    for (idx, s) in samples.iter().enumerate() {
        let prev = &samples[idx.saturating_sub(1)];
        let next = &samples[(idx + 1).min(m - 1)];
        let dir = s.dir;
        let perp = Vec2::new(-dir.y, dir.x);
        // True geometric surface normal following longitudinal slope so Fresnel,
        // lighting, and whitewater rapids read accurately on mountain streams.
        let tang3 = bevy::math::Vec3::new(
            next.pos.x - prev.pos.x,
            next.y - prev.y,
            next.pos.y - prev.pos.y,
        )
        .normalize_or(bevy::math::Vec3::new(dir.x, 0.0, dir.y));
        let across3 = bevy::math::Vec3::new(perp.x, 0.0, perp.y);
        let mut geom_n = across3.cross(tang3).normalize_or(bevy::math::Vec3::Y);
        if geom_n.y < 0.0 {
            geom_n = -geom_n;
        }
        let speed = (1.15 + s.slope * 9.5).clamp(0.9, 4.6);

        // When terrain grid is available, tuck a lateral skirt under rising banks so
        // DEPTH_PREPASS cuts a seamless shoreline with zero floating gap. On any side
        // where terrain drops below the water (open hillside / confluence), do not
        // overhang into thin air.
        let (mut left_ext, mut right_ext) = if let Some((wl, wr, open, _)) = s.wet {
            // Secção molhada: cada lado vai até ONDE A LÂMINA TOCA o terreno
            // + uma saia curta enterrada (o DEPTH_PREPASS corta a linha de
            // costa sem fenda). Um lado aberto não tem chão para enterrar.
            const BURIED_SKIRT: f32 = 0.4;
            let ext = |w: f32, bit: u8| if open & bit != 0 { w } else { w + BURIED_SKIRT };
            (ext(wl, 1), ext(wr, 2))
        } else if let Some(g) = grid {
            let skirt_m = (s.half * 0.28).clamp(0.55, 1.35);
            let side_ext = |sgn: f32| -> f32 {
                let p_outer = s.pos + perp * ((s.half + skirt_m) * sgn);
                let g_outer = g.sample(p_outer.x, p_outer.y);
                if g_outer >= s.y - 0.08 {
                    s.half + skirt_m
                } else {
                    let p_mid = s.pos + perp * ((s.half + skirt_m * 0.45) * sgn);
                    let g_mid = g.sample(p_mid.x, p_mid.y);
                    if g_mid >= s.y - 0.08 {
                        s.half + skirt_m * 0.45
                    } else {
                        s.half
                    }
                }
            };
            (side_ext(-1.0), side_ext(1.0))
        } else {
            (s.half, s.half)
        };

        // Cross sections are rays on either side of the centreline. On the
        // inside of a tight bend, terminate each ray before it intersects
        // either adjacent row, including the part of the skirt below ground.
        for neighbor in [prev, next] {
            let other_perp = Vec2::new(-neighbor.dir.y, neighbor.dir.x);
            let det = perp.perp_dot(other_perp);
            if det.abs() > 1e-6 {
                let hit = (neighbor.pos - s.pos).perp_dot(other_perp) / det;
                if hit > 0.0 {
                    right_ext = right_ext.min(hit * 0.98);
                } else {
                    left_ext = left_ext.min(-hit * 0.98);
                }
            }
        }
        for c in 0..cross_verts {
            let v = c as f32 / (cross_verts - 1) as f32;
            let mut lateral = v * 2.0 - 1.0; // -1..+1
            if s.wet.is_some() {
                // Vértices mais densos junto às margens (arrasto, espuma).
                lateral = lateral.signum() * lateral.abs().powf(0.7);
            }
            let side_span = if lateral < 0.0 { left_ext } else { right_ext };
            let offset = lateral * side_span;
            let p = s.pos + perp * offset;
            let edge_profile =
                (1.0 - (offset.abs() / s.half.max(0.1)).min(1.0).powi(2)).clamp(0.0, 1.0);
            let bank_profile = 0.42 + 0.58 * edge_profile;
            let side_open = s.wet.is_some_and(|(_, _, open, _)| {
                open & if lateral < 0.0 { 1 } else { 2 } != 0
            });
            let (channel_depth, alpha) = if let Some(g) = grid {
                let ground = g.sample(p.x, p.y);
                let real_depth = (s.y - ground).clamp(0.02, 40.0);
                let u = lateral.abs();
                let a = if ground >= s.y - 0.08 && !side_open {
                    // Tucked inside dry bank: keep full alpha across the shoreline
                    // and only safety-fade at the buried outer lip.
                    1.0 - smoothstep01(((u - 0.90) / 0.10).clamp(0.0, 1.0))
                } else {
                    // Open bank or confluence: smooth geometric fade near the outer edge.
                    1.0 - smoothstep01(((u - 0.78) / 0.22).clamp(0.0, 1.0))
                };
                (real_depth, a)
            } else {
                let d_ana = (s.depth * edge_profile * edge_profile).max(0.02);
                (d_ana, mask_at(v))
            };
            data.mesh.positions.push([p.x, s.y, p.y]);
            data.mesh.normals.push([geom_n.x, geom_n.y, geom_n.z]);
            data.mesh.uvs.push([murk, channel_depth]);
            data.mesh
                .colors
                .push([spec.color[0], spec.color[1], spec.color[2], alpha]);
            match s.wet {
                Some((wl, wr, open, h)) => {
                    let half_side = if lateral < 0.0 { wl } else { wr };
                    let fs = bevy_ext_water::hydro::section_flow(
                        dir,
                        &h,
                        offset,
                        half_side,
                        channel_depth,
                    );
                    let flow = body
                        .section
                        .sample_current(s.segment, s.t, offset)
                        .map_or(fs.flow, |v| Vec2::new(v.y, v.z));
                    data.uv_b.push(flow.to_array());
                    let bit = if lateral < 0.0 { 1 } else { 2 };
                    data.hydro.push([
                        fs.bank_dist,
                        flow.length() / (9.81 * channel_depth.max(0.05)).sqrt(),
                        fs.eddy,
                        if open & bit != 0 { 1.0 } else { 0.0 },
                    ]);
                }
                None => data
                    .uv_b
                    .push([dir.x * speed * bank_profile, dir.y * speed * bank_profile]),
            }
        }
    }

    let per = cross_verts as u32;
    for idx in 0..(m as u32 - 1) {
        let row = base_vertex + idx * per;
        for c in 0..(per - 1) {
            let a = row + c;
            let b = a + 1;
            let c_idx = a + per;
            let d = c_idx + 1;
            data.mesh
                .indices
                .extend_from_slice(&[a, b, c_idx, b, d, c_idx]);
        }
    }
}

fn emit_curved_waterfall_sheet(
    data: &mut WaterMeshData,
    spec: &RiverSpec,
    body: &WaterBody,
    c: &CascadeInfo,
    cross_verts: usize,
    bank_rows: [Option<usize>; 2],
) {
    use bevy::math::Vec3;

    let lip = body.stations[c.lip];
    let toe = body.stations[c.base];
    let dir = (toe - lip).normalize_or(Vec2::X);
    let perp = Vec2::new(-dir.y, dir.x);
    let drop = (c.top_y - c.bot_y).max(0.25);
    let flight = (2.0 * drop / 9.81).sqrt();
    let drop_rows = ((drop / 0.4).ceil() as usize).clamp(10, 48);
    let base_vertex = data.mesh.positions.len() as u32;
    let depth = body.depth_at(c.base, spec.depth);
    for r in 0..=drop_rows {
        let t = r as f32 / drop_rows as f32;
        let free = 4.0 * t * (1.0 - t);
        let crest = 1.0 - smoothstep01((t * flight / 0.40).clamp(0.0, 1.0));
        for col in 0..cross_verts {
            let lateral = 2.0 * col as f32 / (cross_verts - 1) as f32 - 1.0;
            let edge = |row: Option<usize>, station, axis: Vec2| match row {
                Some(i) => {
                    let [x, _, z] = data.mesh.positions[i + col];
                    Vec2::new(x, z)
                }
                None => axis + perp * lateral * body.half_width_at(station),
            };
            let a = edge(bank_rows[0], c.lip, lip);
            let b = edge(bank_rows[1], c.base, toe);
            let cross_m = (a - lip).dot(perp);
            // Individual tongues leave the rock at slightly different speeds.
            // All displacements taper to zero at the shared rows.
            let flute = (cross_m * 2.8).sin() * 0.08 + (cross_m * 1.3).sin() * 0.12;
            let p = a.lerp(b, t) + free * (dir * (0.28 + flute) + perp * lateral * 0.18);
            let y = c.top_y - drop * (0.08 * t + 0.92 * t * t);
            let alpha = 1.0 - smoothstep01(((lateral.abs() - 0.86) / 0.14).clamp(0.0, 1.0));
            // Carry the incoming cross-section around the lip. Wave lift,
            // absorption and shoreline feathering must agree at the shared row.
            let upstream = bank_rows[0].map(|row| row + col);
            let bed = upstream.map_or(depth, |i| data.mesh.uvs[i][1]);
            let lip_alpha = upstream.map_or(alpha, |i| data.mesh.colors[i][3]);
            let lip_y = upstream.map_or(c.top_y, |i| data.mesh.positions[i][1]);
            data.mesh.positions.push([p.x, y + (lip_y - c.top_y) * crest, p.y]);
            data.mesh.uvs.push([spec.opacity, depth + (bed - depth) * crest]);
            let opacity = alpha + (lip_alpha - alpha) * crest;
            data.mesh
                .colors
                .push([spec.color[0], spec.color[1], spec.color[2], opacity]);
            let speed = 5.8 + 2.8 * t;
            let jet = dir * speed;
            let incoming = upstream.map_or(jet, |i| Vec2::from_array(data.uv_b[i]));
            data.uv_b.push(jet.lerp(incoming, crest).to_array());
            // Negative Froude distinguishes the sheet from wetted sections.
            data.hydro.push([cross_m, -2.0, t, flight * t]);
        }
    }

    // Geometric normals follow the ribbed face even on an oblique ledge.
    let point = |row: usize, col: usize| {
        Vec3::from_array(data.mesh.positions[base_vertex as usize + row * cross_verts + col])
    };
    for row in 0..=drop_rows {
        let blend = smoothstep01((row as f32 / drop_rows as f32 * flight / 0.40).clamp(0.0, 1.0));
        for col in 0..cross_verts {
            let across =
                point(row, (col + 1).min(cross_verts - 1)) - point(row, col.saturating_sub(1));
            let down = point((row + 1).min(drop_rows), col) - point(row.saturating_sub(1), col);
            let face = across.cross(down).normalize_or(Vec3::Y);
            let upstream = bank_rows[0].map_or(face, |i| Vec3::from_array(data.mesh.normals[i + col]));
            data.mesh.normals.push(upstream.lerp(face, blend).normalize_or(face).to_array());
        }
    }

    let per = cross_verts as u32;
    for r in 0..drop_rows as u32 {
        let row = base_vertex + r * per;
        for col in 0..(per - 1) {
            let a = row + col;
            let b = a + 1;
            let c_idx = a + per;
            let d = c_idx + 1;
            // Winding matching outward downstream normal `across × tang`
            data.mesh
                .indices
                .extend_from_slice(&[a, b, c_idx, b, d, c_idx]);
        }
    }
}

// ── Contrato `WaterSource` da crate `bevy_ext_water` ────────────────────────
//
// O solver/FX/flutuação genéricos da crate consomem o terreno por este
// trait. O impl vive AQUI (e não na ponte do host, como no monólito) por
// causa da regra de orphan: o trait e o tipo são de crates externas — só
// esta crate pode ligá-los. Os plugins especializados
// (`water_fx::WaterFxPlugin`, `water_waves::WaterWavePlugin`,
// `water_buoyancy::WaterBuoyancyPlugin`) exigem-no.
impl bevy_ext_water::WaterSource for crate::runtime::TerrainRuntime {
    fn bodies(&self) -> &[bevy_ext_water::WaterBody] {
        &self.water
    }

    fn bed_y(&self, x: f32, z: f32) -> Option<f32> {
        self.in_field(x, z).then(|| self.sample(x, z))
    }

    fn detail_radius(&self) -> f32 { self.spec.lod_distance() }

    fn signature(&self) -> u64 {
        bevy_ext_water::waves::bodies_signature(&self.water)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 96x96 grid, 96 m world, rolling hill profile.
    fn test_grid() -> BrushGrid {
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("base");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                let h = 12.0 + 4.0 * (p.x * 0.05).sin() + 3.0 * (p.y * 0.07).cos();
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        grid
    }

    /// Flat 96x96 grid at 8 m for predictable carves.
    fn flat_grid() -> BrushGrid {
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("flat");
        for i in 0..96 * 96 {
            grid.set_cell_height(i % 96, i / 96, 8.0);
        }
        grid.commit_stroke();
        grid
    }

    #[test]
    fn test_defaults_match_reference() {
        let lake = LakeSpec::default();
        assert_eq!(lake.radius, 6.0);
        assert_eq!(lake.depth, 1.5);
        assert_eq!(lake.water_offset, 0.5);
        assert!((lake.opacity - 0.75).abs() < 1e-6);
        let river = RiverSpec::default();
        assert_eq!(river.width, 6.0);
        assert_eq!(river.bank_width, 2.0);
        assert!((river.bank_height - 0.9).abs() < 1e-6);
    }

    #[test]
    fn test_lake_shape_radius_varies_and_is_deterministic() {
        let shape = LakeShape::new(Vec2::new(3.0, -7.0));
        assert_eq!(
            shape.contour(10.0, 0.3),
            shape.contour(10.0, 0.3),
            "same position -> same contour"
        );
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for i in 0..64 {
            let r = shape.contour(10.0, i as f32 / 64.0 * std::f32::consts::TAU);
            min = min.min(r);
            max = max.max(r);
        }
        // Todo o lago sai do círculo perfeito (alongamento + harmónicos têm
        // amplitudes mínimas > 0)…
        assert!(
            min < 10.0 * 0.9 && max > 10.0 * 1.1,
            "organic: {min}..{max}"
        );
        // …mas fica dentro do pico coberto pelo AABB do carve e pelo audit.
        let trough = 10.0 * (1.0 - LAKE_STRETCH_MAX - LAKE_HARMONIC_MAX.iter().sum::<f32>());
        assert!(
            min > trough - 1e-4 && max < 10.0 * CONTOUR_PEAK + 1e-4,
            "bounded variation: {min}..{max} (trough {trough})"
        );
        // E lagos DIFERENTES ficam diferentes: o mais lobulado de 24
        // posições contrasta lóbulos/baías bem mais do que o mais morno.
        let mut best_ratio = 1.0_f32;
        let mut worst_ratio = f32::INFINITY;
        for n in 0..24u32 {
            let s = LakeShape::new(Vec2::new(n as f32 * 41.3 - 500.0, (n % 7) as f32 * 17.9));
            let (mn, mx) = (0..64).fold((f32::INFINITY, f32::NEG_INFINITY), |(mn, mx), i| {
                let r = s.radius_frac(i as f32 / 64.0 * std::f32::consts::TAU);
                (mn.min(r), mx.max(r))
            });
            best_ratio = best_ratio.max(mx / mn);
            worst_ratio = worst_ratio.min(mx / mn);
        }
        assert!(worst_ratio > 1.08, "todo o lago varia: {worst_ratio}");
        assert!(best_ratio > 1.35, "algum lago é bem lobulado: {best_ratio}");
    }

    /// O alongamento é dirigido: em torno do eixo o contorno é
    /// sistematicamente maior do que na perpendicular — é isso que faz o
    /// lago ler-se oval em vez de "círculo ondulado".
    #[test]
    fn test_lake_shape_elongates_along_its_axis() {
        let mut best: Option<(LakeShape, f32)> = None;
        for n in 0..200u32 {
            let at = Vec2::new(n as f32 * 37.7 - 2000.0, (n % 13) as f32 * 21.3 - 100.0);
            let shape = LakeShape::new(at);
            if best.is_none_or(|(_, s)| shape.stretch > s) {
                best = Some((shape, shape.stretch));
            }
        }
        let (shape, stretch) = best.expect("positions scanned");
        assert!(stretch > 0.15, "no elongated lake in the sweep ({stretch})");
        let window_mean = |center: f32| -> f32 {
            let n = 64;
            (0..n)
                .map(|i| shape.radius_frac(center + (i as f32 / n as f32 - 0.5) * 0.9))
                .sum::<f32>()
                / n as f32
        };
        let along = window_mean(shape.axis);
        let across = window_mean(shape.axis + std::f32::consts::FRAC_PI_2);
        assert!(
            along > across * 1.05,
            "lake reads elongated: along {along} vs across {across}"
        );
    }

    /// Autoria com `seed`: mesma seed → mesma forma EM QUALQUER posição
    /// (o hash histórico era por posição), seeds diferentes → formas
    /// diferentes. Sem autoria, o caminho antigo fica intacto.
    #[test]
    fn test_lake_authoring_seed_is_portable_and_varies() {
        let a = LakeAuthoring {
            seed: Some(4242),
            ..Default::default()
        };
        let s1 = LakeShape::from_authoring(Vec2::new(-300.0, 900.0), &a);
        let s2 = LakeShape::from_authoring(Vec2::new(1200.0, -50.0), &a);
        for i in 0..16 {
            let theta = i as f32 / 16.0 * std::f32::consts::TAU;
            assert!(
                (s1.radius_frac(theta) - s2.radius_frac(theta)).abs() < 1e-5,
                "seed travels across the map (θ={theta})"
            );
        }
        let other = LakeAuthoring {
            seed: Some(4243),
            ..Default::default()
        };
        let s3 = LakeShape::from_authoring(Vec2::new(-300.0, 900.0), &other);
        assert_ne!(
            (s1.axis, s1.harmonics),
            (s3.axis, s3.harmonics),
            "different seeds differ"
        );
        // Sem autoria: o contorno é o do hash de posição (bit-exact).
        let natural = LakeShape::new(Vec2::new(3.0, -7.0));
        let same = LakeShape::from_authoring(Vec2::new(3.0, -7.0), &LakeAuthoring::default());
        assert_eq!(natural, same, "default authoring keeps the historic path");
    }

    /// `lobes` e `stretch` autorais: `lobes: 0` dá contorno de círculo
    /// perfeito (com stretch 0), `axis` aponta o alongamento onde o autor
    /// mandou — e qualquer combinação fica dentro do envelope
    /// [`CONTOUR_PEAK`] (o teto que carve/espelho/audit assumem).
    #[test]
    fn test_lake_authoring_knobs_and_envelope() {
        let round = LakeAuthoring {
            seed: Some(9),
            stretch: Some(0.0),
            lobes: Some(0.0),
            ..Default::default()
        };
        let s = LakeShape::from_authoring(Vec2::ZERO, &round);
        for i in 0..64 {
            let r = s.radius_frac(i as f32 / 64.0 * std::f32::consts::TAU);
            assert!((r - 1.0).abs() < 1e-4, "lobes 0 + stretch 0 = circle ({r})");
        }

        let aimed = LakeAuthoring {
            seed: Some(9),
            stretch: Some(0.45),
            axis_deg: Some(90.0),
            ..Default::default()
        };
        let s = LakeShape::from_authoring(Vec2::ZERO, &aimed);
        let along = s.radius_frac(s.axis);
        let across = s.radius_frac(s.axis + std::f32::consts::FRAC_PI_2);
        assert!(along > across + 0.2, "authored axis aims the stretch");

        // Pior caso: stretch máximo × lobes máximo, varrido a 512 ângulos.
        for seed in 1..8u64 {
            let s = LakeShape::from_authoring(
                Vec2::new(seed as f32 * 13.0, -(seed as f32) * 7.0),
                &LakeAuthoring {
                    seed: Some(seed),
                    stretch: Some(0.45),
                    lobes: Some(1.6),
                    ..Default::default()
                },
            );
            let (mn, mx) = (0..512).fold((f32::INFINITY, f32::NEG_INFINITY), |(mn, mx), i| {
                let r = s.radius_frac(i as f32 / 512.0 * std::f32::consts::TAU);
                (mn.min(r), mx.max(r))
            });
            assert!(
                mx <= CONTOUR_PEAK + 1e-3 && mn >= 1.0 - CONTOUR_PEAK - 1e-3,
                "envelope holds under wild authoring: {mn}..{mx}"
            );
        }
    }

    #[test]
    fn test_contour_peak_covers_the_harmonics() {
        // O AABB do carve usa CONTOUR_PEAK; tem de cobrir a soma real das
        // amplitudes dos harmónicos (e um pouco de folga pelo arredondamento).
        let peak = 1.0 + LAKE_STRETCH_MAX + LAKE_HARMONIC_MAX.iter().sum::<f32>();
        assert!(
            CONTOUR_PEAK + 1e-6 >= peak,
            "CONTOUR_PEAK {CONTOUR_PEAK} < pico real {peak}"
        );
    }

    #[test]
    fn test_carve_lake_lowers_inside_leaves_outside() {
        let mut grid = test_grid();
        let before = grid.sample(-40.0, -40.0);
        let spec = LakeSpec {
            at: Vec2::new(30.0, 30.0),
            radius: 12.0,
            depth: 3.0,
            water_offset: 0.5,
            ..LakeSpec::default()
        };
        let body = carve_lake(&mut grid, &spec, 0).expect("lake");
        let center = grid.sample(30.0, 30.0);
        assert!(
            center < body.water_y,
            "bowl floor sits below the mirror: {center} vs {}",
            body.water_y
        );
        assert!(
            (before - grid.sample(-40.0, -40.0)).abs() < 1e-3,
            "terrain outside the carve is untouched"
        );
        assert!(body.carve_radius > spec.radius, "carve margin applied");
        // After the carve the rim ring sits on discretized texels slightly
        // below the pre-carve rim (bowl C1 tail); tolerate the artifact.
        // Depth lands in the bowl between the mirror and rim + offset.
        let depth_reached = body.water_y + spec.water_offset - grid.sample(30.0, 30.0);
        assert!(
            (depth_reached - spec.depth).abs() < 0.15,
            "bowl depth at center: {depth_reached}"
        );
    }

    #[test]
    fn test_carve_lake_is_lower_only() {
        // Overlap the lake with an existing deep valley: the valley must not
        // be filled in.
        let mut grid = test_grid();
        grid.begin_stroke("valley");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                if p.distance(Vec2::new(20.0, 20.0)) < 8.0 {
                    grid.set_cell_height(x, z, 1.0);
                }
            }
        }
        grid.commit_stroke();
        let spec = LakeSpec {
            at: Vec2::new(20.0, 20.0),
            radius: 12.0,
            depth: 2.0,
            ..LakeSpec::default()
        };
        let _ = carve_lake(&mut grid, &spec, 0).expect("lake");
        let valley = grid.sample(20.0, 20.0);
        assert!(
            valley < 2.0,
            "pre-existing valley is never raised: {valley}"
        );
    }

    #[test]
    fn test_carve_lake_degenerate_is_none() {
        let mut grid = test_grid();
        let spec = LakeSpec {
            radius: 0.0,
            ..LakeSpec::default()
        };
        assert!(carve_lake(&mut grid, &spec, 0).is_none());
        let spec = LakeSpec {
            depth: 0.0,
            ..LakeSpec::default()
        };
        assert!(carve_lake(&mut grid, &spec, 0).is_none());
    }

    fn river_spec() -> RiverSpec {
        RiverSpec {
            path: vec![Vec2::new(5.0, 0.0), Vec2::new(90.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            water_offset: 0.4,
            water_levels: None,
            bank_width: 2.5,
            bank_height: 0.8,
            color: [0.2, 0.4, 0.5],
            opacity: 0.85,
            bank: BankStyle::Soft,
            rocks: false,
            rocks_spec: crate::shore_rocks::ShoreRocksSpec::default(),
            pool_spacing: 0.0,
            cascades: true,
            waterfalls: true,
            waterfall_min_drop: WATERFALL_DROP,
            waterfall_notch: true,
            spring: false,
        }
    }

    #[test]
    fn test_carve_river_creates_a_channel_below_banks() {
        // Flat ground keeps the axis heights predictable (a rolling grid plus
        // the descending prefix-min would carve to the global minimum).
        let mut grid = flat_grid();
        let spec = river_spec();
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        let channel = grid.sample(48.0, 0.0);
        let bank = grid.sample(48.0, body.water_width * 0.5 + 1.0);
        assert!(
            channel < body.water_y,
            "channel floor below the surface: {channel} vs {}",
            body.water_y
        );
        assert!(
            bank > channel,
            "bank sits above the channel floor: {bank} vs {channel}"
        );
        // Far from the river the base terrain survives.
        let far = grid.sample(48.0, -32.0);
        assert!((far - 8.0).abs() < 0.05, "far terrain untouched: {far}");
    }

    #[test]
    fn test_river_surface_never_rises_downstream() {
        let mut grid = test_grid();
        let spec = RiverSpec {
            path: vec![Vec2::new(5.0, 10.0), Vec2::new(90.0, -20.0)],
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        for w in body.surface_y.windows(2) {
            assert!(
                w[1] <= w[0] + 1e-4,
                "descending prefix min: {} -> {}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn test_carve_river_degenerate_is_none() {
        let mut grid = test_grid();
        let spec = RiverSpec {
            path: vec![Vec2::ZERO],
            ..river_spec()
        };
        assert!(carve_river(&mut grid, &spec, 0, &[]).is_none());
    }

    #[test]
    fn test_water_body_queries() {
        let mut grid = test_grid();
        let lake = carve_lake(
            &mut grid,
            &LakeSpec {
                at: Vec2::new(30.0, 30.0),
                radius: 10.0,
                ..LakeSpec::default()
            },
            0,
        )
        .expect("lake");
        assert!(lake.contains(Vec2::new(32.0, 30.0)), "inside the carve");
        assert!(!lake.contains(Vec2::new(46.0, 30.0)));
        assert!(
            lake.is_near(Vec2::new(46.0, 30.0), 20.0),
            "margin reaches past the carve edge"
        );
        assert!(!lake.is_near(Vec2::new(44.0, -44.0), 5.0));
        assert!(lake.surface_y_at(Vec2::new(31.0, 30.0)).is_some());
        assert!(lake.surface_y_at(Vec2::new(44.0, -44.0)).is_none());

        let spec = river_spec();
        let river = carve_river(&mut grid, &spec, 1, &[]).expect("river");
        assert!(river.contains(Vec2::new(48.0, 1.0)), "on the river");
        assert!(!river.contains(Vec2::new(48.0, 22.0)), "off the river");
        assert!(river.surface_y_at(Vec2::new(48.0, 0.5)).is_some());
        assert!(river.surface_y_at(Vec2::new(48.0, 22.0)).is_none());
    }

    /// A rejeição O(1) do casco (`WaterBody::hull`) não muda NENHUMA
    /// resposta: um ponto dentro do casco passa ao teste fino (mesmos
    /// resultados), um ponto fora devolve seco/margem-negada sem pagar o
    /// scan — e o hull cobre de facto as estações (o carve o computa).
    #[test]
    fn test_river_hull_reject_is_exact() {
        let mut grid = test_grid();
        let river = carve_river(&mut grid, &river_spec(), 1, &[]).expect("river");
        let hull = river.hull;
        assert!(hull > 0.0, "o carve de rio computa o casco: {hull}");
        // Toda a estação fica dentro do casco — o reject não pode esconder
        // o caminho.
        for s in &river.stations {
            assert!(
                s.distance(river.at) <= hull,
                "estação {s:?} fora do casco {hull}"
            );
        }
        // Longe (fora do casco): as queries de resposta booleana são secas —
        // e baratas, é o ponto do fix.
        let far = river.at + Vec2::new(hull + 50.0, 0.0);
        assert!(!river.contains(far));
        assert!(!river.is_near(far, 10.0));
        assert!(river.surface_y_at(far).is_none());
        assert!(river.blend_surface_y(far, 4.0).is_none());
        // Dentro do casco: o reject não interfere (passa ao teste fino) —
        // um ponto seco continua seco e húmido continua húmido.
        for s in river
            .stations
            .iter()
            .step_by((river.stations.len() / 8).max(1))
        {
            let side = Vec2::new(s.x, s.y + river.half_width_at(0) * 4.0);
            assert_eq!(
                river.contains(side),
                distance_to_path(&river.stations, side) <= river.carve_radius,
                "contains diverge do teste fino em {side:?}"
            );
            assert_eq!(
                river.surface_y_at(side).is_some(),
                river.distance_to_waterline(side) <= 0.0,
                "surface_y_at diverge do teste fino em {side:?}"
            );
        }
    }

    #[test]
    fn test_lake_water_mesh_rings_and_fade() {
        let mut grid = test_grid();
        let spec = LakeSpec {
            at: Vec2::new(40.0, 40.0),
            radius: 10.0,
            ..LakeSpec::default()
        };
        let body = carve_lake(&mut grid, &spec, 0).expect("lake");
        let mesh = lake_water_mesh(&spec, body.water_y, &grid);
        let expected = 1 + LAKE_FAN_SEGMENTS * 8;
        assert_eq!(mesh.positions.len(), expected, "center + eight rings");
        assert_eq!(mesh.indices.len(), LAKE_FAN_SEGMENTS * 45, "fan + 7 bands");
        let center = mesh.positions[0];
        assert!(
            (center[0] - 40.0).abs() < 1e-4 && (center[2] - 40.0).abs() < 1e-4,
            "fan is centered on the lake"
        );
        assert!(
            (center[1] - body.water_y).abs() < 1e-3,
            "mirror at the rim offset"
        );
        // Anel exterior (o 8.º) segue o raio do contorno e desvanece.
        let outer0 = 1 + LAKE_FAN_SEGMENTS * 7;
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for p in &mesh.positions[outer0..] {
            let d = ((p[0] - 40.0).powi(2) + (p[2] - 40.0).powi(2)).sqrt();
            min = min.min(d);
            max = max.max(d);
        }
        assert!(min < 10.0 && max > 10.0, "organic contour: {min}..{max}");
        let center_alpha = mesh.colors[0][3];
        let outer_alpha = mesh.colors[outer0][3];
        assert!(
            outer_alpha < center_alpha * 0.2,
            "shore fades to ~0: {outer_alpha} vs {center_alpha}"
        );
        // Novo contrato: alpha = SÓ máscara (1 no centro) e uv.x = opacity,
        // que o shader lê como escala de extinção da coluna.
        assert!((center_alpha - 1.0).abs() < 1e-6, "mask, not opacity");
        for uv in &mesh.uvs {
            assert!((uv[0] - spec.opacity).abs() < 1e-6, "uv.x carries opacity");
        }
    }

    #[test]
    fn test_river_water_mesh_ribbon() {
        let mut grid = test_grid();
        let spec = river_spec();
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        let mesh = river_water_mesh(&spec, &body);
        // 5 vértices transversais por estação; 4 faixas × 2 triângulos × 3
        // índices por segmento.
        assert_eq!(mesh.positions.len(), body.stations.len() * 5, "l→r");
        assert_eq!(mesh.indices.len(), (body.stations.len() - 1) * 24);
        for (i, p) in mesh.positions.iter().enumerate() {
            let st = body.stations[i / 5];
            // A ribbon acaba na linha de água real do canal (`d = half_local`, t = 1).
            let side = body.water_width * 0.5;
            let frac = (i % 5) as f32 / 4.0; // 0..1 transversal
            let side = side * (frac * 2.0 - 1.0);
            let d = ((p[0] - st.x).powi(2) + (p[2] - st.y).powi(2)).sqrt();
            assert!(
                (d - side.abs()).abs() < 1e-3,
                "vertex {i} at expected offset"
            );
        }
        let edge = mesh.colors[0][3];
        let mid = mesh.colors[2][3];
        assert!(edge < mid, "edge fades: {edge} vs {mid}");
        assert!((mid - 1.0).abs() < 1e-4, "center unmasked: {mid}");
        for uv in &mesh.uvs {
            assert!((uv[0] - spec.opacity).abs() < 1e-6, "uv.x carries opacity");
        }
    }

    /// A face da cascata: o mesh ganha 12 vértices verticais POR SEGMENTO
    /// da queda — cortina contínua do lip à base — 6 da FACE (topo no
    /// início do segmento, base no fim, normais horizontais a apontar a
    /// jusante) + 6 do VERSO (mesma geometria, normal achatada para +Y,
    /// para não ler como painel escuro visto de montante).
    #[test]
    fn test_cascade_face_is_vertical_in_the_mesh() {
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("plateau");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                let h = if p.x < 0.0 { 14.0 } else { 5.0 };
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 1.5,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        assert_eq!(body.cascades.len(), 1);
        let mesh = river_water_mesh(&spec, &body);
        let n = body.stations.len();
        // Cortina contínua: 12 vértices por segmento da queda (o
        // comportamento antigo desenhava SÓ o primeiro segmento e deixava
        // o resto da escarpa como ribbon íngreme).
        let fall = body.cascades[0];
        let segs = fall.base - fall.lip;
        assert!(segs >= 1);
        let ribbon = n * 5; // CROSS_VERTS por estação
        assert_eq!(
            mesh.positions.len(),
            ribbon + segs * 12,
            "ribbon verts + curtain face + back: {} vs {}",
            mesh.positions.len(),
            ribbon + segs * 12
        );
        // Os 6 vértices da PRIMEIRA FACE: topo = cota do lip, base = cota
        // da estação seguinte, normais horizontais (face vertical).
        let lip = fall.lip;
        let face = &mesh.positions[ribbon..ribbon + 6];
        for v in &face[0..3] {
            assert!((v[1] - body.surface_y[lip]).abs() < 1e-3, "top at the lip");
        }
        for v in &face[3..6] {
            assert!(
                (v[1] - body.surface_y[lip + 1]).abs() < 1e-3,
                "bottom at the plunge surface"
            );
        }
        for normal in &mesh.normals[ribbon..ribbon + 6] {
            assert!(normal[1].abs() < 1e-6, "horizontal face normal");
        }
        // Por segmento: os 6 do VERSO seguem a face, com normal +Y.
        for seg in 0..segs {
            let f0 = ribbon + seg * 12;
            let face = &mesh.positions[f0..f0 + 6];
            let back = &mesh.positions[f0 + 6..f0 + 12];
            assert_eq!(back, face, "back shares the face geometry");
            for normal in &mesh.normals[f0 + 6..f0 + 12] {
                assert!(
                    (normal[1] - 1.0).abs() < 1e-6,
                    "back normal flattened to +Y: {normal:?}"
                );
            }
        }
    }

    #[test]
    fn test_min_effective_grows_tiny_rivers() {
        let grid = test_grid();
        let width = min_effective(0.1, grid.texel());
        assert!(width >= 1.5 * grid.texel(), "width never below 1.5 texels");
    }

    #[test]
    fn test_waterline_reach_resolves_bowl_crossing() {
        // depth·(1−t²)^1.5 = offset → t = √(1−(offset/depth)^⅔). Default
        // lake (1.5/0.5): ratio ≈ 0.481 → t ≈ 0.721; ·CARVE_MARGIN ≈ 0.90.
        let t = waterline_reach(1.5, 0.5);
        assert!((t - 0.7206).abs() < 2e-3, "shallow lake reach: {t}");
        // Lago fundo: a lâmina passa o contorno nominal (reach > 1
        // após a margem do carve).
        let deep = waterline_reach(3.2, 0.5) * CARVE_MARGIN;
        assert!(deep > 1.0, "deep lake wets past the contour: {deep}");
        // offset ≥ depth: taça não chega a cruzar → espelho colapsa a 0.
        assert!(
            waterline_reach(1.0, 1.0) < 1e-6,
            "no crossing → no mirror reach"
        );
    }

    /// Os estilos de margem têm bandas e perfis distintos: beach espalha a
    /// transição (banda larga, rampa lenta), cliff concentra-a (banda
    /// estreita, queda no terço médio). Testado nos próprios primitivos —
    /// comparar secções esculpidas depende das fases do contorno harmónico.
    #[test]
    fn test_bank_styles_shape_the_shore() {
        // Bandas com o mesmo corte (1.1 m) e feather base (2.5): beach
        // espalha, cliff aperta.
        let band = |s: BankStyle| s.band(2.5, 1.1);
        assert!(band(BankStyle::Beach) > band(BankStyle::Soft));
        assert!(band(BankStyle::Soft) > band(BankStyle::Cliff));
        assert!(band(BankStyle::Terraced) > band(BankStyle::Cliff));

        // Perfis: cliff segura o patamar de cima mais tempo (queda só no
        // terço médio — a 3/8 da banda mal desceu, soft já foi a 28%);
        // beach ainda está mais alto no início (rampa de slope zero).
        assert!(
            BankStyle::Cliff.progress(0.375) < BankStyle::Soft.progress(0.375),
            "cliff holds the crest: {:.3} vs soft: {:.3}",
            BankStyle::Cliff.progress(0.375),
            BankStyle::Soft.progress(0.375)
        );
        assert!(
            BankStyle::Cliff.progress(0.625) > BankStyle::Soft.progress(0.625),
            "cliff drops fast mid-band: {:.3} vs soft: {:.3}",
            BankStyle::Cliff.progress(0.625),
            BankStyle::Soft.progress(0.625)
        );
        assert!(
            BankStyle::Beach.progress(0.2) < BankStyle::Soft.progress(0.2),
            "beach holds the top longer: {:.3} vs {:.3}",
            BankStyle::Beach.progress(0.2),
            BankStyle::Soft.progress(0.2)
        );
        // Terraced: escadaria — progresso passa pelos degraus (≥ 2 níveis
        // distintos dentro da banda).
        let mut levels = 1;
        let mut last = 0.0;
        for i in 1..=10 {
            let p = BankStyle::Terraced.progress(i as f32 / 10.0);
            if p > last + 0.05 {
                levels += 1;
                last = p;
            }
        }
        assert!(levels >= 3, "terraced descends in steps: {levels}");
        // Todos terminam em 0/1 exatos.
        for s in [
            BankStyle::Soft,
            BankStyle::Beach,
            BankStyle::Cliff,
            BankStyle::Terraced,
            BankStyle::Gorge,
            BankStyle::Overhang,
        ] {
            assert!(s.progress(0.0).abs() < 1e-5);
            assert!((s.progress(1.0) - 1.0).abs() < 1e-5);
        }
        // Os estilos voxel declaram-se (e têm banda mínima — sem rampa).
        assert!(BankStyle::Gorge.is_voxel() && BankStyle::Overhang.is_voxel());
        assert!(!BankStyle::Soft.is_voxel() && !BankStyle::Beach.is_voxel());
    }

    /// Poços e rápidos: o LEITO ondula (profundidade variável) e a
    /// meia-largura acompanha, mas a superfície mantém o prefix-min
    /// descendente — a lâmina nunca lê a ondulação.
    #[test]
    fn test_pool_spacing_modulates_the_bed_not_the_surface() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            pool_spacing: 14.0,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        assert_eq!(body.half_width.len(), body.stations.len());
        // A meia-largura varia ao longo do rio (não é tudo o mesmo valor).
        let min_hw = body.half_width.iter().cloned().fold(f32::MAX, f32::min);
        let max_hw = body.half_width.iter().cloned().fold(f32::MIN, f32::max);
        assert!(
            max_hw - min_hw > 0.2,
            "half width must breathe: {min_hw}..{max_hw}"
        );
        // Superfície monotónica descendente (o prefix-min não leu os pools).
        for w in body.surface_y.windows(2) {
            assert!(w[1] <= w[0] + 1e-4, "surface still descends");
        }
        // E o LEITO: a profundidade ao centro varia entre estações.
        let bed = |i: usize| body.surface_y[i] - grid.sample(body.stations[i].x, 0.0);
        let (min_d, max_d) = (0..body.stations.len())
            .map(bed)
            .fold((f32::MAX, f32::MIN), |(a, b), d| (a.min(d), b.max(d)));
        assert!(
            max_d - min_d > 0.5,
            "bed depth must breathe (pools/riffles): {min_d}..{max_d}"
        );
    }

    /// O reach da linha de água segue a profundidade EFETIVA por estação:
    /// nos rápidos (rasos) a ribbon aperta — com o reach da profundidade
    /// NOMINAL estendia-se para além da linha de água real e cortava a
    /// margem — e nos poços abre na mesma proporção.
    #[test]
    fn test_river_ribbon_reach_follows_effective_depth() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            pool_spacing: 14.0,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        let mesh = river_water_mesh(&spec, &body);
        let n = body.stations.len();
        assert_eq!(body.depths.len(), n, "registry carries effective depths");

        // Meia-largura da ribbon por estação (vértice esquerdo).
        let ribbon_half = |i: usize| {
            let st = body.stations[i];
            Vec2::new(
                mesh.positions[i * 5][0] - st.x,
                mesh.positions[i * 5][2] - st.y,
            )
            .length()
        };
        // Meia-largura de DESIGN por estação (a fórmula dos poços/rápidos
        // do carve — superfície lisa, rio plano: sem plunge).
        let half = spec.width * 0.5;
        let phase = river_phase(&spec.path);
        let mut designs = Vec::with_capacity(n);
        let mut shallow = (f32::MAX, 0usize);
        let mut deep = (f32::MIN, 0usize);
        let mut arc = 0.0f32;
        for i in 0..n {
            if i > 0 {
                arc += body.stations[i].distance(body.stations[i - 1]);
            }
            let wave = (std::f32::consts::TAU * arc / spec.pool_spacing + phase).sin();
            designs.push(half * (1.0 + 0.2 * (wave + 0.9).sin()));
            let depth = body.depths[i];
            // A ribbon acaba na linha de água real do canal (`half_local`).
            assert!(
                (ribbon_half(i) - designs[i]).abs() < 1e-3,
                "station {i}: ribbon at the channel waterline"
            );
            if depth < shallow.0 {
                shallow = (depth, i);
            }
            if depth > deep.0 {
                deep = (depth, i);
            }
        }
        // Riffle e pool de facto presentes (a profundidade e a largura respiram).
        assert!(
            shallow.0 < spec.depth && deep.0 > spec.depth,
            "pool breathing present: riffle {}..pool {}",
            shallow.0,
            deep.0
        );
        let min_w = (0..n).map(ribbon_half).fold(f32::INFINITY, f32::min);
        let max_w = (0..n).map(ribbon_half).fold(f32::NEG_INFINITY, f32::max);
        assert!(
            min_w < half && max_w > half,
            "ribbon width breathes with carved channel: {min_w:.3} < {half:.3} < {max_w:.3}"
        );
    }

    /// Cascata: queda > CASCADE_DROP marca um lip, o canal aprofunda a
    /// jusante (caldeirão) e o registry expõe a cascata.
    #[test]
    fn test_cascade_marks_lip_and_digs_plunge_pool() {
        // Planalto alto a oeste, baixo a leste: o prefix-min cai de uma vez
        // na escarpa → cascata garantida.
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("plateau");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                let h = if p.x < 0.0 { 14.0 } else { 5.0 };
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 1.5,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        assert_eq!(body.cascades.len(), 1, "one escarpment, one cascade");
        let fall = body.cascades[0];
        let lip = fall.lip;
        let drop = body.surface_y[lip] - body.surface_y[lip + 1];
        assert!(drop > CASCADE_DROP, "marked lip has the big drop: {drop}");
        // Caldeirão: alguma estação a jusante do lip é claramente mais
        // funda (À PRÓPRIA lâmina) que o canal normal de montante — o
        // caldeirão assenta no FIM da sequência de quedas (last_lip), não
        // no primeiro lip.
        let bed = |k: usize| body.surface_y[k] - grid.sample(body.stations[k].x, 0.0);
        let normal = bed(2); // montante: canal normal
        let last = body.stations.len() - 1;
        let pool = (lip..=(lip + 5).min(last))
            .map(bed)
            .fold(f32::MIN, f32::max);
        assert!(
            pool > normal * 1.3,
            "plunge pool digs deeper: {pool} vs {normal}"
        );
    }

    /// Cachoeira: queda acumulada ≥ waterfall_min_drop classifica o tier,
    /// o caldeirão escala com a queda e o mesh alarga a cortina.
    #[test]
    fn test_waterfall_tier_scales_plunge_and_curtain() {
        // Planalto alto a oeste (16 m), baixo a leste (2 m): queda ~14 m,
        // muito acima do limiar de 3 m.
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("plateau");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                let h = if p.x < 0.0 { 16.0 } else { 2.0 };
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 1.5,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        assert_eq!(body.cascades.len(), 1);
        let fall = body.cascades[0];
        assert!(fall.waterfall, "14 m of drop is a WATERFALL: {fall:?}");
        assert!(
            fall.drop >= spec.waterfall_min_drop,
            "drop recorded: {fall:?}"
        );
        assert!(!fall.wall, "profile fall starts unannotated");
        assert!((fall.top_y - body.surface_y[fall.lip]).abs() < 1e-4);
        assert!((fall.bot_y - body.surface_y[fall.base]).abs() < 1e-4);
        // Caldeirão escalado: a estação da base é mais funda que o ×1.6
        // da cascata (14 m de queda → f1 = min(1.6 + 0.12·14, 2.4) = 2.28).
        let base_depth = body.depths[fall.base];
        assert!(
            base_depth > spec.depth * 1.9,
            "waterfall plunge scales with the drop: {} vs nominal {}",
            base_depth,
            spec.depth
        );
        // Cortina: a face da cachoeira abre ×1.4 — mais larga que TUDO o
        // que o canal próprio produz (poços incluídos).
        let mesh = river_water_mesh(&spec, &body);
        let plain_half = body
            .half_width
            .iter()
            .copied()
            .fold(0.0f32, f32::max)
            .max(body.water_width * 0.5);
        let curtain = body.half_width_at(fall.lip) * WATERFALL_CURTAIN;
        let max_z = mesh
            .positions
            .iter()
            .map(|p| p[2].abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_z > curtain * 0.95,
            "curtain verts reach {curtain:.2} m: max |z| = {max_z:.2}"
        );
        assert!(
            max_z > plain_half * 1.15,
            "curtain opens past the widest channel point: {max_z:.2} vs {plain_half:.2}"
        );
    }

    /// `waterfalls="0"` rebaixa a grande queda a cascata simples: sem
    /// cortina alargada, caldeirão ×1.6 de sempre.
    #[test]
    fn test_waterfalls_false_demotes_to_cascade() {
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("plateau");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                let h = if p.x < 0.0 { 16.0 } else { 2.0 };
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 1.5,
            waterfalls: false,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        assert_eq!(body.cascades.len(), 1, "the fall is still detected");
        assert!(
            !body.cascades[0].waterfall,
            "demoted to plain cascade: {:?}",
            body.cascades[0]
        );
        let base = body.cascades[0].base;
        assert!(
            body.depths[base] <= spec.depth * 1.61,
            "classic ×1.6 plunge, not the scaled one: {}",
            body.depths[base]
        );
    }

    /// Travessia rio × cliff (hint do pre-pass): a superfície fica À
    /// MESMA COTA a montante da crista (hold) e DESPENCA a jusante (queda
    /// garantida, mesmo em terreno plano).
    #[test]
    fn test_fall_hint_holds_surface_and_forces_the_drop() {
        let mut grid = flat_grid(); // 8 m plano por todo o lado
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            ..river_spec()
        };
        let hint = FallHint {
            at: Vec2::new(0.0, 0.0),
            min_drop: 5.0,
        };
        let body = carve_river_with_falls(&mut grid, &spec, 0, &[], &[hint]).expect("river");
        assert_eq!(body.cascades.len(), 1, "forced drop = one fall");
        let fall = body.cascades[0];
        assert!(fall.waterfall, "5 m ≥ 3 m: waterfall");
        // Hold: as estações de montante até ao lip partilham a MESMA cota
        // (a água chega ao brow ao nível).
        let lip = fall.lip;
        assert!(lip >= 1, "the hold needs stations upstream");
        for i in lip.saturating_sub(2)..=lip {
            assert!(
                (body.surface_y[i] - body.surface_y[lip]).abs() < 1e-4,
                "held approach is level: surface[{i}] = {} vs {}",
                body.surface_y[i],
                body.surface_y[lip]
            );
        }
        // Queda garantida na estação seguinte à crista.
        let drop = body.surface_y[lip] - body.surface_y[lip + 1];
        assert!(drop >= 5.0, "forced drop ≥ min_drop: {drop}");
        // E o carve escreveu mesmo o degrau na grid (lower-only).
        let bed_lip = grid.sample(body.stations[lip].x, body.stations[lip].y);
        let bed_toe = grid.sample(body.stations[lip + 1].x, body.stations[lip + 1].y);
        assert!(bed_lip > bed_toe + 3.0, "the grid carries the step");
    }

    /// Deteção 2D de travessias sobre as SPECS: cruzamento → hint com a
    /// queda do cliff (`height` autoral; auto → WATERFALL_DROP).
    #[test]
    fn test_river_cliff_crossings_from_specs() {
        let river = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            ..river_spec()
        };
        let mut cliff = super::super::cliffs::CliffSpec {
            path: vec![Vec2::new(0.0, -30.0), Vec2::new(0.0, 30.0)],
            width: 8.0,
            height: Some(9.0),
            ..Default::default()
        };
        let hits = river_cliff_crossings(&river, &[cliff.clone()]);
        assert_eq!(hits.len(), 1, "one crossing at x≈0");
        assert!(
            (hits[0].at.x - 0.0).abs() < 2.0,
            "at the crest: {:?}",
            hits[0].at
        );
        assert_eq!(hits[0].min_drop, 9.0, "authored height wins");
        // height auto → WATERFALL_DROP.
        cliff.height = None;
        let hits = river_cliff_crossings(&river, &[cliff]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].min_drop, WATERFALL_DROP);
        // Cliff longe do rio: nada.
        let far = super::super::cliffs::CliffSpec {
            path: vec![Vec2::new(0.0, 200.0), Vec2::new(60.0, 200.0)],
            ..Default::default()
        };
        assert!(river_cliff_crossings(&river, &[far]).is_empty());
    }

    /// Parede: a anotação cola a face ao pé da banda e o mesh desenha UM
    /// quadro do brow ao toe (os segmentos intermédios não ganham ribbon).
    #[test]
    fn test_wall_fall_mesh_is_one_quad_brow_to_toe() {
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("plateau");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                let h = if p.x < 0.0 { 16.0 } else { 2.0 };
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 1.5,
            ..river_spec()
        };
        let mut body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        // Simula a anotação pós-bands: a queda passa a IR ATÉ AO PÉ da
        // banda (3 estações de face numa queda de 14 m).
        let n = body.stations.len();
        let bot_y = {
            let c = &mut body.cascades[0];
            c.wall = true;
            c.base = (c.lip + 3).min(n - 1);
            c.bot_y = body.surface_y[c.base] - 2.0;
            c.drop = c.top_y - c.bot_y;
            c.bot_y
        };
        let mesh = river_water_mesh(&spec, &body);
        // A ribbon empurra n·5 vértices UMA vez (por estação); a queda em
        // parede acrescenta UM quadro (6 face + 6 verso) — independentemente
        // do número de segmentos que a queda cubra (os índices da ribbon é
        // que não nascem nos segmentos da queda).
        let ribbon = n * 5;
        assert_eq!(
            mesh.positions.len(),
            ribbon + 12,
            "wall fall = one quad over the whole fall, no extra ribbon verts"
        );
        // O fundo do quadro está no PÉ da banda (2 m abaixo da lâmina).
        let min_y = mesh.positions[ribbon..]
            .iter()
            .map(|p| p[1])
            .fold(f32::MAX, f32::min);
        assert!(
            (min_y - bot_y).abs() < 1e-3,
            "face bottom at the band toe: {min_y} vs {bot_y}"
        );
    }

    /// Foz num lago RASO: a passagem de margens (raise) não pode erguer o
    /// fundo do lago à volta do canal — antes fechava a foz com um anel de
    /// terra à cota da lâmina (o barco encalhava à entrada do lago).
    #[test]
    fn test_river_mouth_raises_no_dike_inside_a_shallow_lake() {
        let mut grid = flat_grid();
        let lake_spec = LakeSpec {
            at: Vec2::new(14.0, 0.0),
            radius: 14.0,
            depth: 2.0,
            water_offset: 0.5,
            ..LakeSpec::default()
        };
        let lake = carve_lake(&mut grid, &lake_spec, 0).expect("lake");
        let river_spec = RiverSpec {
            path: vec![Vec2::new(-45.0, 0.0), Vec2::new(14.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            bank_height: 0.8,
            ..river_spec()
        };
        carve_river(&mut grid, &river_spec, 0, std::slice::from_ref(&lake)).expect("river");
        let mut checked = 0;
        for z in -40..=40 {
            for x in -10..=40 {
                let p = Vec2::new(x as f32 * 0.5 + 4.0, z as f32 * 0.5);
                if lake.distance_to_waterline(p) > -1.0 {
                    continue;
                }
                checked += 1;
                let h = grid.sample(p.x, p.y);
                assert!(
                    h < lake.water_y - 0.05,
                    "lake bed at {p} stays submerged: {h} vs mirror {}",
                    lake.water_y
                );
            }
        }
        assert!(checked > 200, "probe covers the lake: {checked}");
    }

    /// Confluência: as estações do rio dentro do contorno do lago sobem à
    /// cota do espelho — nenhuma desce abaixo (sem degrau no encontro).
    #[test]
    fn test_confluence_rises_to_lake_level() {
        let mut grid = flat_grid();
        let lake_spec = LakeSpec {
            at: Vec2::new(0.0, 0.0),
            radius: 12.0,
            depth: 3.0,
            ..LakeSpec::default()
        };
        let lake = carve_lake(&mut grid, &lake_spec, 0).expect("lake");
        let river_spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            ..river_spec()
        };
        let river =
            carve_river(&mut grid, &river_spec, 0, std::slice::from_ref(&lake)).expect("river");
        // A estação mais próxima do centro do lago está À COTA do lago.
        let (_, i, _) = river.stations.iter().enumerate().fold(
            (f32::MAX, 0usize, Vec2::ZERO),
            |(best, bi, _), (i, st)| {
                let d = st.distance(lake.at);
                if d < best {
                    (d, i, *st)
                } else {
                    (best, bi, *st)
                }
            },
        );
        assert!(
            river.surface_y[i] >= lake.water_y - 1e-3,
            "river meets the lake level: {} vs {}",
            river.surface_y[i],
            lake.water_y
        );
    }

    /// Confluência com lago "alto": o raise à cota do espelho não pode
    /// criar rampa ASCENDENTE a montante — a cota propaga-se a montante
    /// (remanso) e a superfície mantém o prefix-min descendente. As
    /// estações dentro do contorno continuam à cota do lago.
    #[test]
    fn test_confluence_backwater_keeps_the_surface_descending() {
        // Vale a montante do lago mais BAIXO que o espelho do lago (7.5):
        // o prefix-min descia a 6.8 e o raise invertia o perfil entre a
        // última estação fora e a primeira dentro do contorno.
        let mut grid = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("vale");
        for z in 0..96 {
            for x in 0..96 {
                let p = grid.cell_center(x, z);
                grid.set_cell_height(x, z, if p.x < 20.0 { 7.2 } else { 8.0 });
            }
        }
        grid.commit_stroke();
        let lake_spec = LakeSpec {
            at: Vec2::new(40.0, 0.0),
            radius: 10.0,
            depth: 3.0,
            ..LakeSpec::default()
        };
        let lake = carve_lake(&mut grid, &lake_spec, 0).expect("lake");
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            ..river_spec()
        };
        let river = carve_river(&mut grid, &spec, 0, std::slice::from_ref(&lake)).expect("river");
        // 1) A superfície nunca sobe de estação a estação.
        for w in river.surface_y.windows(2) {
            assert!(
                w[1] <= w[0] + 1e-4,
                "backwater keeps descent: {} -> {}",
                w[0],
                w[1]
            );
        }
        // 2) O raise sobrevive: dentro do contorno a superfície fica à cota
        // do espelho (o remanso não baixa as estações elevadas).
        let mut inside = 0;
        for (st, s) in river.stations.iter().zip(&river.surface_y) {
            let theta = (st.y - lake.at.y).atan2(st.x - lake.at.x);
            if st.distance(lake.at) <= lake.shape.contour(lake.radius, theta) {
                inside += 1;
                assert!(
                    *s >= lake.water_y - 1e-3,
                    "station inside the lake stays at the mirror: {s} vs {}",
                    lake.water_y
                );
            }
        }
        assert!(inside > 0, "the path must cross the lake contour");
    }

    /// Ilhas: o domo sobe acima da lâmina, o espelho some sobre ela (alpha
    /// 0 no centro) e ilha fora da bacia é ignorada.
    #[test]
    fn test_island_raises_and_mirror_fades() {
        let mut grid = flat_grid();
        let spec = LakeSpec {
            at: Vec2::new(0.0, 0.0),
            radius: 14.0,
            depth: 3.0,
            islands: vec![crate::water::IslandSpec {
                at: Vec2::new(0.0, 0.0),
                radius: 4.0,
                height: 1.5,
                ..Default::default()
            }],
            ..LakeSpec::default()
        };
        let body = carve_lake(&mut grid, &spec, 0).expect("lake");
        let top = grid.sample(0.0, 0.0);
        assert!(
            top > body.water_y + 0.5,
            "island dome above the mirror: {top} vs {}",
            body.water_y
        );
        // O espelho desaparece sobre a ilha (centro do leque com alpha 0).
        let mesh = lake_water_mesh(&spec, body.water_y, &grid);
        assert!(
            mesh.colors[0][3] < 0.05,
            "mirror alpha over the island: {}",
            mesh.colors[0][3]
        );
        // Sem ilha o centro fica sem máscara (regressão zero).
        let bare = LakeSpec {
            at: Vec2::new(0.0, 0.0),
            radius: 14.0,
            depth: 3.0,
            ..LakeSpec::default()
        };
        let mesh = lake_water_mesh(&bare, body.water_y, &grid);
        assert!((mesh.colors[0][3] - 1.0).abs() < 1e-5);
    }

    /// Ilha que não cabe no contorno harmónico é ignorada (o RAISE não
    /// sai para a encosta seca).
    #[test]
    fn island_headland_and_cove_match_the_water_meshes() {
        let mut grid = flat_grid();
        let island = IslandSpec {
            radius: 8.0,
            height: 3.0,
            shape: Some(LakeShape {
                stretch: 0.35,
                ..Default::default()
            }),
            ..Default::default()
        };
        let lake = LakeSpec {
            radius: 30.0,
            depth: 5.0,
            islands: vec![island.clone()],
            ..Default::default()
        };
        let water_y = carve_lake(&mut grid, &lake, 0).unwrap().water_y;
        // Same distance from the centre, dry on the long axis and wet on the short axis.
        assert!(grid.sample(8.0, 0.0) > water_y);
        assert!(grid.sample(0.0, 8.0) < water_y);
        let coarse = lake_water_mesh(&lake, water_y, &grid);
        let dense = lake_water_mesh_dense(&lake, water_y, &grid).mesh;
        for mesh in [coarse, dense] {
            let mut transitions = 0;
            for (pos, color) in mesh.positions.iter().zip(&mesh.colors) {
                let p = Vec2::new(pos[0], pos[2]);
                if p.length() < 12.0 {
                    let theta = p.y.atan2(p.x);
                    let radial = p.length() / (1.0 + 0.35 * (2.0 * theta).cos());
                    let expected = smoothstep01(((radial - 6.0) / 2.8).clamp(0.0, 1.0));
                    assert!((color[3] - expected).abs() < 1e-4);
                    if expected > 0.0 && expected < 1.0 {
                        transitions += 1;
                    }
                }
            }
            assert!(transitions > 0);
        }
    }

    #[test]
    fn test_island_outside_the_bowl_is_skipped() {
        let mut grid = flat_grid();
        let spec = LakeSpec {
            at: Vec2::new(0.0, 0.0),
            radius: 8.0,
            depth: 2.0,
            islands: vec![crate::water::IslandSpec {
                at: Vec2::new(32.0, 0.0), // 32 m do centro, fora do carve todo
                radius: 5.0,
                height: 2.0,
                ..Default::default()
            }],
            ..LakeSpec::default()
        };
        carve_lake(&mut grid, &spec, 0).expect("lake");
        assert!(
            (grid.sample(32.0, 0.0) - 8.0).abs() < 1e-3,
            "island outside the bowl never raises: {}",
            grid.sample(32.0, 0.0)
        );
    }

    /// Gorge: o heightfield NÃO esculpe a rampa da margem (o sólido natural
    /// fica de pé para o mod voxel cortar) e não há bancos raise.
    #[test]
    fn test_gorge_bank_leaves_the_bank_untouched() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 2.0,
            bank: BankStyle::Gorge,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("river");
        // Canal intacto...
        assert!(
            grid.sample(0.0, 0.0) < body.water_y,
            "channel still carves: {} vs {}",
            grid.sample(0.0, 0.0),
            body.water_y
        );
        // ...e a margem para lá do banco continua no terreno natural (8 m).
        let far = body.water_width * 0.5 + 4.0;
        assert!(
            (grid.sample(0.0, far) - 8.0).abs() < 1e-3,
            "gorge keeps the natural bank: {}",
            grid.sample(0.0, far)
        );
    }

    /// Gorge em LAGO: o heightfield carva a taça só até à LINHA DE ÁGUA —
    /// a margem para lá dela fica no terreno natural (o mod voxel é que
    /// corta a parede; ver `voxel::riverbank::lake_shore_band`), e o piso
    /// sob o espelho continua carvado. No caminho soft a rampa existe
    /// (comportamento histórico intacto — coberto por
    /// `test_carve_lake_lowers_inside_leaves_outside`).
    #[test]
    fn test_gorge_lake_carves_only_to_the_waterline() {
        let mut grid = flat_grid();
        let spec = LakeSpec {
            // (10, 10): o centro tem de ficar LONGE da régua do mundo (±48
            // num grid de 96) — em (48,48) o carve cai fora do grid e o
            // sample clampado à célula de borda lia o fiapo da taça.
            at: Vec2::new(10.0, 10.0),
            radius: 12.0,
            depth: 3.0,
            bank: BankStyle::Gorge,
            ..LakeSpec::default()
        };
        let body = carve_lake(&mut grid, &spec, 0).expect("lake");
        // Taça: o centro fica abaixo do espelho.
        assert!(
            grid.sample(10.0, 10.0) < body.water_y,
            "bowl still carves: {} vs {}",
            grid.sample(10.0, 10.0),
            body.water_y
        );
        let contour = LakeShape::new(spec.at).contour(spec.radius, 0.0);
        let reach = (waterline_reach(spec.depth, spec.water_offset) * CARVE_MARGIN).clamp(0.5, 1.6);
        // Sonda 1 m FORA da linha de água mas ainda bem dentro do carve
        // antigo (contorno·CARVE_MARGIN) — antes do fix aqui estava o piso
        // da taça; agora o sólido natural (8 m) fica de pé.
        let probe = 10.0 + contour * reach + 1.0;
        assert!(
            contour * reach + 1.0 < contour * CARVE_MARGIN - 0.75,
            "probe must sit between the waterline and the old carve: {} vs {}",
            contour * reach + 1.0,
            contour * CARVE_MARGIN
        );
        // A margem natural fica DE PÉ acima do espelho — o bug era o carve
        // antigo pôr o probe DENTRO da taça (lia o piso ~5 m). A sonda fica a
        // ~1 texel da fronteira do carve, por isso o stencil bilinear pode
        // misturar a última célula talhada; o que nunca pode é ler abaixo da
        // lâmina com folga.
        assert!(
            grid.sample(probe, 10.0) > body.water_y + 0.25,
            "gorge lake keeps the natural shore beyond the waterline: {} vs {}",
            grid.sample(probe, 10.0),
            body.water_y
        );
        // Dentro da linha de água o piso continua abaixo da lâmina — o
        // espelho assenta em água, não em seco.
        let inner = 10.0 + contour * reach * 0.8;
        assert!(
            grid.sample(inner, 10.0) <= body.water_y + 1e-3,
            "bowl floor below the mirror inside the waterline: {} vs {}",
            grid.sample(inner, 10.0),
            body.water_y
        );
    }

    /// O espelho do lago cobre a linha de água real: lago fundo estende-se
    /// para lá do contorno; lago raso acaba antes (o contorno já é praia).
    #[test]
    fn test_lake_mirror_tracks_the_waterline() {
        let mirror_extent = |depth: f32| {
            let spec = LakeSpec {
                at: Vec2::new(40.0, 40.0),
                radius: 10.0,
                depth,
                ..LakeSpec::default()
            };
            // A grid só alimenta a coluna (uv.y); a extensão do espelho não
            // depende dela — uma qualquer serve.
            let grid = test_grid();
            let mesh = lake_water_mesh(&spec, 8.0, &grid);
            let outer0 = 1 + LAKE_FAN_SEGMENTS;
            mesh.positions[outer0..]
                .iter()
                .map(|p| ((p[0] - 40.0).powi(2) + (p[2] - 40.0).powi(2)).sqrt())
                .fold(f32::NEG_INFINITY, f32::max)
        };
        let deep = mirror_extent(3.2);
        let shallow = mirror_extent(0.8);
        // Pico do contorno AMOSTRADO nos mesmos θ do mesh × reach: comparar
        // com o pico TEÓRICO (CONTOUR_PEAK) já não serve — com 5 termos
        // harmónicos os picos individuais raramente alinham no mesmo θ, e o
        // que importa é que o mesh e a fórmula concordam amostra a amostra.
        let shape = LakeShape::new(Vec2::new(40.0, 40.0));
        let peak = |depth: f32| {
            let reach = (waterline_reach(depth, 0.5) * CARVE_MARGIN)
                .clamp(0.5, CONTOUR_PEAK * CARVE_MARGIN);
            (0..LAKE_FAN_SEGMENTS)
                .map(|i| {
                    shape.contour(
                        10.0,
                        i as f32 / LAKE_FAN_SEGMENTS as f32 * std::f32::consts::TAU,
                    ) * reach
                })
                .fold(f32::NEG_INFINITY, f32::max)
        };
        assert!(
            (deep - peak(3.2)).abs() < peak(3.2) * 0.03,
            "deep mirror tracks the waterline: {deep} vs {}",
            peak(3.2)
        );
        assert!(
            (shallow - peak(0.8)).abs() < peak(0.8) * 0.03,
            "shallow mirror tracks the waterline: {shallow} vs {}",
            peak(0.8)
        );
        assert!(
            peak(0.8) < peak(3.2),
            "shallow waterline ends before the deep one"
        );
    }

    /// `distance_to_waterline` do lago mede até à linha de água REAL do
    /// espelho (contorno × reach guardado no carve): zero exactamente onde
    /// a coluna de água vale `water_offset`, negativo dentro, positivo
    /// fora — incluindo no CONTORNO NOMINAL, que em lagos rasos já é
    /// praia seca (a métrica antiga devolvia 0 aí e desancorava a banda
    /// de areia/lama do splat).
    #[test]
    fn test_lake_waterline_distance_tracks_the_mirror() {
        let mut grid = flat_grid();
        let spec = LakeSpec {
            at: Vec2::new(48.0, 48.0),
            radius: 12.0,
            depth: 1.2,
            water_offset: 0.5,
            ..LakeSpec::default()
        };
        let body = carve_lake(&mut grid, &spec, 0).expect("lake");
        // O registry carrega o MESMO fator do mesh do espelho — e o clamp
        // é inerte para este depth/offset (o reach cruza a taça a sério).
        let raw = waterline_reach(spec.depth, spec.water_offset) * CARVE_MARGIN;
        assert!(
            (body.mirror_reach - raw).abs() < 1e-6,
            "mirror reach stored in the body"
        );
        assert!(raw > 0.5 && raw < 1.0, "clamp inert, reach inside: {raw}");
        let theta: f32 = 0.83; // direção arbitrária
        let dir = Vec2::new(theta.cos(), theta.sin());
        let contour = LakeShape::new(spec.at).contour(spec.radius, theta);
        // Na linha de água (coluna == water_offset): zero exato.
        let edge = spec.at + dir * (contour * body.mirror_reach);
        assert!(
            body.distance_to_waterline(edge).abs() < 1e-3,
            "waterline at the mirror edge: {}",
            body.distance_to_waterline(edge)
        );
        // Dentro (coluna > offset): negativo.
        let inner = spec.at + dir * (contour * body.mirror_reach * 0.5);
        assert!(
            body.distance_to_waterline(inner) < 0.0,
            "inside the mirror is negative"
        );
        // No contorno nominal: terra seca — a métrica antiga devolvia 0
        // aqui (linha de água no lugar errado).
        let nominal = spec.at + dir * contour;
        assert!(
            body.distance_to_waterline(nominal) > 0.0,
            "nominal contour is dry land now: {}",
            body.distance_to_waterline(nominal)
        );
    }

    /// O espelho CPU das ondas (buoyancy) é determinístico, limitado, depende
    /// da posição/tempo/vento e anula-se sem amplitude — propriedades que
    /// seguram o `wave_height_at` contra deriva silenciosa do shader.
    #[test]
    fn test_wave_height_at_properties() {
        let wind = [0.7, 0.25];
        let strength = 1.5;
        let amp = 1.0;

        // Determinístico e limitado (|trens| ≤ 0.69 + fbm ≤ ~1.2).
        for t in [0.0f32, 1.7, 42.0] {
            for (x, z) in [(0.0f32, 0.0f32), (13.3, -7.1), (-50.0, 50.0)] {
                let h = wave_height_at(Vec2::new(x, z), t, wind, strength, amp);
                assert!(h.is_finite() && h.abs() < 1.3, "bounded: {h} at {t}");
                assert_eq!(
                    h,
                    wave_height_at(Vec2::new(x, z), t, wind, strength, amp),
                    "deterministic"
                );
            }
        }
        // Depende da posição, do tempo e do vento.
        let base = wave_height_at(Vec2::new(3.0, 4.0), 0.0, wind, strength, amp);
        assert!(
            (base - wave_height_at(Vec2::new(3.5, 4.0), 0.0, wind, strength, amp)).abs() > 1e-4,
            "varies with position"
        );
        assert!(
            (base - wave_height_at(Vec2::new(3.0, 4.0), 0.5, wind, strength, amp)).abs() > 1e-4,
            "varies with time"
        );
        assert!(
            (base - wave_height_at(Vec2::new(3.0, 4.0), 0.0, [0.7, -0.9], strength, amp)).abs()
                > 1e-4,
            "varies with wind"
        );
        // Amplitude zero → lâmina parada; escala linear da amplitude.
        assert_eq!(
            wave_height_at(Vec2::new(3.0, 4.0), 1.0, wind, strength, 0.0),
            0.0
        );
        assert!(
            (wave_height_at(Vec2::new(3.0, 4.0), 1.0, wind, strength, 2.0)
                - 2.0 * wave_height_at(Vec2::new(3.0, 4.0), 1.0, wind, strength, 1.0))
            .abs()
                < 1e-5,
            "amplitude scales linearly"
        );
        // Vento zero é autoral válido: não pode dar NaN (guard 1e-4 do shader).
        assert!(
            wave_height_at(Vec2::new(3.0, 4.0), 1.0, [0.0, 0.0], strength, amp).is_finite(),
            "zero wind stays finite"
        );
    }

    /// O peso do termo FBM tem de ser o do shader (0.32, `water.wesl`,
    /// `wave_height`). O espelho CPU esteve em 0.62 — quase o dobro da
    /// amplitude DENSENHADA — e a lâmina que um flutuador lia não era a que a
    /// GPU desenha. A soma dos quatro senos é reproduzida aqui à mão para
    /// isolar o resíduo.
    #[test]
    fn test_wave_height_fbm_matches_the_shader_weight() {
        let (wind, strength, amp) = ([0.7, 0.25], 1.5f32, 1.0f32);
        let (x, z, t) = (13.3f32, -7.1f32, 2.7f32);
        let p = Vec2::new(x, z);
        let wdir = (Vec2::new(wind[0], wind[1]) + Vec2::new(1e-4, 0.0)).normalize();
        let speed = 0.7 + 0.5 * strength.clamp(0.05, 3.0);
        let warp = Vec2::new(
            wave_value_noise(p * 0.11 + Vec2::new(t * 0.03, 0.0)),
            wave_value_noise(p * 0.13 - Vec2::new(0.0, t * 0.025)),
        ) * 2.2
            - Vec2::splat(1.1);
        let q = p + warp;
        let d0 = wdir;
        let d1 = Vec2::new(
            wdir.x * 0.829 - wdir.y * 0.559,
            wdir.x * 0.559 + wdir.y * 0.829,
        );
        let d2 = Vec2::new(
            wdir.x * 0.629 + wdir.y * 0.777,
            -wdir.x * 0.777 + wdir.y * 0.629,
        );
        let d3 = Vec2::new(
            wdir.x * 0.292 - wdir.y * 0.956,
            wdir.x * 0.956 + wdir.y * 0.292,
        );
        let (k0, k1, k2, k3) = (0.897f32, 1.366, 2.094, 3.396);
        let mut sines = 0.0;
        sines += (q.dot(d0) * k0 - t * k0.sqrt() * 1.35 * speed).sin() * 0.22;
        sines += (q.dot(d1) * k1 + t * k1.sqrt() * 1.10 * speed).sin() * 0.18;
        sines += (q.dot(d2) * k2 - t * k2.sqrt() * 0.95 * speed).sin() * 0.12;
        sines += (q.dot(d3) * k3 + t * k3.sqrt() * 0.80 * speed).sin() * 0.07;
        let drift = wdir * t * 0.35 * speed;
        let fbm_term =
            wave_fbm(q * 0.9 + drift, drift * 0.4) * 0.32 * (0.6 + 0.4 * strength.min(2.0));
        let h = wave_height_at(p, t, wind, strength, amp);
        assert!(
            (h - (sines + fbm_term)).abs() < 1e-5,
            "CPU mirror = shader: {h} vs {} (o peso do FBM divergiu)",
            sines + fbm_term
        );
    }

    /// O espelho do DESLOCAMENTO visível (`gerstner_swell().y`) é a cota que
    /// um flutuador sente: limitado a ±0,12·0,78, linear em `wave_amp` antes
    /// do clamp, morto na praia (`depth <= 0.38`) e diferente do espelho das
    /// normais (outra família de senos) — a confusão entre os dois punha o
    /// barco a navegar numa onda que a malha não desenha.
    #[test]
    fn test_surface_height_mirrors_vertex_swell_not_normal_detail() {
        let (wind, strength, amp) = ([0.7, 0.25], 1.5f32, 1.0f32);
        let p = Vec2::new(13.3, -7.1);
        let t = 2.7;

        let deep = surface_height_at(p, t, wind, strength, amp, 3.0);
        assert!(deep.abs() <= 0.12 * 0.78 + 1e-5, "swell limitado: {deep}");
        assert_eq!(
            surface_height_at(p, t, wind, strength, 0.0, 3.0),
            0.0,
            "sem amplitude o espelho é plano"
        );
        assert_eq!(
            surface_height_at(p, t, wind, strength, amp, 0.30),
            0.0,
            "seco/raso (abaixo de 0.38 m) não tem onda"
        );
        assert_eq!(
            surface_height_at(p, t, wind, strength, amp, 0.38),
            0.0,
            "a rampa começa exatamente em 0.38 m"
        );
        let shallow = surface_height_at(p, t, wind, strength, amp, 0.8);
        assert!(
            shallow.abs() < deep.abs(),
            "a rampa de praia atenua: {shallow} vs {deep}"
        );

        // Linear em amplitude enquanto o clamp não morde.
        let a = surface_height_at(p, t, wind, strength, 0.02, 3.0);
        let b = surface_height_at(p, t, wind, strength, 0.04, 3.0);
        assert!((b - a * 2.0).abs() < 1e-6, "linear em amp: {a} / {b}");

        // Determinístico e distinto do espelho das normais.
        assert_eq!(deep, surface_height_at(p, t, wind, strength, amp, 3.0));
        let normal_mirror = wave_height_at(p, t, wind, strength, amp);
        assert!(
            (deep - normal_mirror).abs() > 1e-4,
            "o deslocamento visível não é o detalhe das normais: {deep} vs {normal_mirror}"
        );
    }

    #[test]
    fn test_dense_lake_and_river_meshes_and_domain_sample() {
        let mut grid = test_grid();
        let lake_spec = LakeSpec {
            at: Vec2::new(48.0, 48.0),
            radius: 14.0,
            depth: 2.5,
            water_offset: 0.4,
            ..Default::default()
        };
        let lake_body = carve_lake(&mut grid, &lake_spec, 0).expect("lake carved");
        let dense_lake = lake_water_mesh_dense(&lake_spec, lake_body.water_y, &grid);
        assert_eq!(dense_lake.mesh.positions.len(), dense_lake.uv_b.len());
        assert!(
            dense_lake.mesh.positions.len() > 2000,
            "expected high-density lake tessellation, got {} verts",
            dense_lake.mesh.positions.len()
        );
        assert!(dense_lake.uv_b.iter().all(|&uv| uv == [0.0, 0.0]));

        let lake_sample = lake_body
            .sample_domain(
                Vec2::new(48.0, 48.0),
                Some(grid.sample(48.0, 48.0)),
                lake_spec.depth,
            )
            .expect("center inside lake");
        assert!(lake_sample.depth > 1.5);
        assert_eq!(lake_sample.flow, Vec2::ZERO);

        let river_spec = RiverSpec {
            path: vec![
                Vec2::new(16.0, 20.0),
                Vec2::new(48.0, 20.0),
                Vec2::new(80.0, 26.0),
            ],
            width: 8.0,
            depth: 1.4,
            ..Default::default()
        };
        let mut rgrid = test_grid();
        let river_body = carve_river(&mut rgrid, &river_spec, 1, &[]).expect("river carved");
        let dense_river = river_water_mesh_dense(&river_spec, &river_body);
        assert_eq!(dense_river.mesh.positions.len(), dense_river.uv_b.len());
        assert!(
            dense_river.mesh.positions.len()
                > river_water_mesh(&river_spec, &river_body).positions.len() * 4,
            "expected dense river mesh to far exceed coarse station ribbon"
        );
        assert!(
            dense_river.uv_b.iter().any(|uv| uv[0].hypot(uv[1]) > 0.5),
            "river mesh uv_b should encode downstream velocity"
        );
        let mid = river_body.stations[river_body.stations.len() / 2];
        let river_sample = river_body
            .sample_domain(mid, Some(rgrid.sample(mid.x, mid.y)), river_spec.depth)
            .expect("midstation inside river");
        assert!(river_sample.flow.length() > 0.5);
    }

    #[test]
    fn test_meander_carves_asymmetric_cutbank_and_point_bar() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![
                Vec2::new(8.0, 20.0),
                Vec2::new(48.0, 48.0),
                Vec2::new(88.0, 20.0),
            ],
            width: 8.0,
            depth: 2.0,
            water_offset: 0.4,
            bank_width: 4.0,
            bank_height: 1.0,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("bend river");
        let apex = body.stations[body.stations.len() / 2];
        let hit = nearest_on_path(&body.stations, apex).expect("hit");
        let curv = station_curvatures(&body.stations);
        // Apex turns right in XZ (`d1=(+,+)` -> `d2=(+,-)`, cross < 0), so
        // outer bend is +Z and inner bend is -Z relative to apex.
        let outer_bank_pt = apex + Vec2::new(0.0, 5.2);
        let inner_bar_pt = apex + Vec2::new(0.0, -5.2);
        assert!(river_outer_bias(&body.stations, &curv, &hit, outer_bank_pt) > 0.2);
        assert!(river_outer_bias(&body.stations, &curv, &hit, inner_bar_pt) < -0.2);
        let outer_bed_pt = apex + Vec2::new(0.0, 2.2);
        let inner_bed_pt = apex + Vec2::new(0.0, -2.2);
        assert!(
            grid.sample(outer_bed_pt.x, outer_bed_pt.y)
                < grid.sample(inner_bed_pt.x, inner_bed_pt.y),
            "outer thalweg must cut deeper than inner point bar: outer={} vs inner={}",
            grid.sample(outer_bed_pt.x, outer_bed_pt.y),
            grid.sample(inner_bed_pt.x, inner_bed_pt.y)
        );
    }

    #[test]
    fn dense_waterfall_joins_both_banks_above_an_open_pool() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![Vec2::new(-24.0, -5.0), Vec2::ZERO, Vec2::new(18.0, 14.0)],
            ..river_spec()
        };
        let hint = FallHint { at: Vec2::ZERO, min_drop: 5.0 };
        let body = carve_river_with_falls(&mut grid, &spec, 0, &[], &[hint]).unwrap();
        let pool = BrushGrid::new(vec![0; 96 * 96], 96, 96, 96.0, 50.0, 0.0).unwrap();
        let data = river_water_mesh_dense_on_grid(&spec, &body, Some(&pool));
        assert_eq!(data.hydro.len(), data.mesh.positions.len());
        let first_sheet = data.hydro.iter().position(|row| row[1] == -2.0).unwrap();
        let reaches = &data.mesh.positions[..first_sheet];
        // The vertex shader displaces the lip using the same inputs as the
        // flowing river. A mere position match leaves a seam once waves move.
        for (i, h) in data.hydro.iter().enumerate().filter(|(_, h)| h[1] == -2.0 && h[2] == 0.0) {
            let p = bevy::math::Vec3::from_array(data.mesh.positions[i]);
            let j = reaches.iter().position(|q| p.distance_squared((*q).into()) < 1e-8).unwrap();
            assert!((data.mesh.uvs[i][1] - data.mesh.uvs[j][1]).abs() < 1e-5);
            assert!((data.mesh.colors[i][3] - data.mesh.colors[j][3]).abs() < 1e-5);
            assert!(Vec2::from_array(data.uv_b[i]).distance(Vec2::from_array(data.uv_b[j])) < 1e-5);
            assert!(bevy::math::Vec3::from_array(data.mesh.normals[i])
                .dot(data.mesh.normals[j].into()) > 0.9999);
            assert_eq!(h[3], 0.0);
        }
        for end in [0.0, 1.0] {
            let edge: Vec<_> = data.hydro.iter().zip(&data.mesh.positions)
                .filter(|(h, _)| h[1] == -2.0 && h[2] == end)
                .map(|(_, p)| bevy::math::Vec3::from_array(*p))
                .collect();
            assert!(edge.len() > 2);
            for p in edge {
                assert!(reaches.iter().any(|q| p.distance_squared((*q).into()) < 1e-8));
            }
        }
    }

    #[test]
    fn test_dense_river_on_grid_follows_steep_slope_without_floating_sheet() {
        // Steep mountain hill sloping down along +X (drop ~20 m over 45 m).
        let mut grid = flat_grid();
        let w = grid.width();
        let d = grid.depth();
        grid.begin_stroke("slope");
        for z in 0..d {
            for x in 0..w {
                let p = grid.cell_center(x, z);
                let h = 28.0 - ((p.x + 28.0).clamp(0.0, 45.0) * 0.45);
                grid.set_cell_height(x, z, h);
            }
        }
        grid.commit_stroke();
        let spec = RiverSpec {
            path: vec![
                Vec2::new(-32.0, 0.0),
                Vec2::new(-8.0, 0.0),
                Vec2::new(24.0, 0.0),
            ],
            width: 6.0,
            depth: 1.5,
            water_offset: 0.45,
            bank_width: 2.5,
            bank_height: 0.5,
            ..river_spec()
        };
        let body = carve_river(&mut grid, &spec, 0, &[]).expect("mountain river carved");
        assert!(
            !body.cascades.is_empty(),
            "steep mountain slope should register a multi-segment cascade"
        );
        let dense = river_water_mesh_dense_on_grid(&spec, &body, Some(&grid));
        assert!(!dense.mesh.positions.is_empty());
        // No vertex may launch parabolically above the station surface profile
        // (old waterfall sheet launched 5..20 m above multi-segment hill channels).
        let mut max_surf_lift = 0.0_f32;
        let mut tilted_normals = 0usize;
        for (pos, norm) in dense.mesh.positions.iter().zip(&dense.mesh.normals) {
            if let Some(sy) = body.surface_y_at(Vec2::new(pos[0], pos[2])) {
                max_surf_lift = max_surf_lift.max(pos[1] - sy);
            }
            if norm[1] < 0.96 && norm[1] > 0.2 {
                tilted_normals += 1;
            }
        }
        assert!(
            max_surf_lift < 0.45,
            "mountain river mesh must hug station surface instead of launching ballistically (max_lift={max_surf_lift:.2} m)"
        );
        assert!(
            tilted_normals > 20,
            "sloped river surface must emit tilted longitudinal normals for slope-aware shading (got {tilted_normals})"
        );
    }

    #[test]
    fn test_lake_dense_mesh_preserves_full_mask_at_waterline_for_shore_foam() {
        let mut grid = flat_grid();
        let spec = LakeSpec {
            at: Vec2::new(0.0, 0.0),
            radius: 14.0,
            depth: 2.5,
            water_offset: 0.4,
            ..Default::default()
        };
        let body = carve_lake(&mut grid, &spec, 0).expect("lake carved");
        let dense = lake_water_mesh_dense(&spec, body.water_y, &grid);
        // Vertices near the carved waterline (ground ≈ water_y) must retain full
        // mask so DEPTH_PREPASS shore contact foam is visible right at the edge.
        let mut near_shore_full_mask = 0usize;
        for (pos, col) in dense.mesh.positions.iter().zip(&dense.mesh.colors) {
            let depth = body.water_y - grid.sample(pos[0], pos[2]);
            if (-0.15..=0.25).contains(&depth) && col[3] > 0.95 {
                near_shore_full_mask += 1;
            }
        }
        assert!(
            near_shore_full_mask > 20,
            "lake waterline vertices must keep mask=1.0 for prepass shore foam (got {near_shore_full_mask})"
        );
    }

    // ── Secção molhada ────────────────────────────────────────────────────

    fn straight_river_spec() -> RiverSpec {
        RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 6.0,
            depth: 1.2,
            water_offset: 0.4,
            bank_width: 2.0,
            bank_height: 0.0,
            ..river_spec()
        }
    }

    /// Rebaixa a grelha numa faixa (x0..x1, z0..z1) para `y` (só desce).
    fn lower_band(grid: &mut BrushGrid, x0: f32, x1: f32, z0: f32, z1: f32, y: f32) {
        grid.begin_stroke("band");
        for z in 0..grid.depth() {
            for x in 0..grid.width() {
                let c = grid.cell_center(x, z);
                if c.x >= x0 && c.x <= x1 && c.y >= z0 && c.y <= z1 {
                    let h = grid.sample(c.x, c.y).min(y);
                    grid.set_cell_height(x, z, h);
                }
            }
        }
        grid.commit_stroke();
    }

    #[test]
    fn test_wet_section_fills_each_side_until_it_touches_the_terrain() {
        let mut grid = flat_grid();
        let spec = straight_river_spec();
        let mut body = carve_river(&mut grid, &spec, 0, &[]).expect("carved");
        let mid = body.stations.len() / 2;
        let surf = body.surface_y[mid];
        // Margem direita (+Z = +perp de um rio para +X) recuada até z = 7 m
        // — o que uma rampa de estrada ou a margem exterior faz ao canal.
        lower_band(&mut grid, -20.0, 20.0, 0.0, 7.0, surf - 0.6);
        fill_river_section(&grid, &spec, &mut body, &[]);
        assert!(body.has_section(), "secção preenchida");
        let wl = body.section.wet_left[mid];
        let wr = body.section.wet_right[mid];
        assert!((wr - 7.0).abs() < 0.8, "direita toca o terreno em ~7 m (wr={wr:.2})");
        assert!(wl < 5.5 && wl > 2.0, "esquerda fica no canal carvado (wl={wl:.2})");
        assert_eq!(body.section.open[mid], 0, "os dois lados tocam");
        // Em toda a faixa molhada do lado recuado a água responde.
        for z in [1.0, 3.0, 5.0, 6.2] {
            assert!(
                body.surface_y_at(Vec2::new(0.0, z)).is_some(),
                "água sobre o leito rebaixado em z={z}"
            );
        }
        assert!(body.surface_y_at(Vec2::new(0.0, 9.0)).is_none(), "seco além do toque");
        // A malha cobre a faixa molhada até ao toque (sem leito seco à vista).
        let dense = river_water_mesh_dense_on_grid(&spec, &body, Some(&grid));
        let reach_r = dense
            .mesh
            .positions
            .iter()
            .filter(|p| p[0].abs() < 2.0)
            .map(|p| p[2])
            .fold(f32::MIN, f32::max);
        assert!(reach_r >= wr - 0.05, "malha chega ao toque (z={reach_r:.2}, wr={wr:.2})");
        assert_eq!(dense.hydro.len(), dense.mesh.positions.len());
    }

    #[test]
    fn test_wet_section_side_without_bank_stays_nominal_and_open() {
        let mut grid = flat_grid();
        let spec = straight_river_spec();
        let mut body = carve_river(&mut grid, &spec, 0, &[]).expect("carved");
        let mid = body.stations.len() / 2;
        let surf = body.surface_y[mid];
        // Lado direito: encosta funda a perder de vista (nunca toca no teto).
        lower_band(&mut grid, -48.0, 48.0, 0.0, 48.0, surf - 2.0);
        fill_river_section(&grid, &spec, &mut body, &[]);
        assert_eq!(body.section.open[mid] & 2, 2, "direita aberta");
        assert_eq!(body.section.open[mid] & 1, 0, "esquerda fechada");
        let wr = body.section.wet_right[mid];
        assert!((wr - body.half_width_at(mid)).abs() < 0.3, "aberto fica na nominal ({wr:.2})");
        let dense = river_water_mesh_dense_on_grid(&spec, &body, Some(&grid));
        let open_flagged = dense.hydro.iter().filter(|h| h[3] > 0.5).count();
        assert!(open_flagged > 10, "vértices do lado aberto marcados ({open_flagged})");
    }

    #[test]
    fn test_wet_section_inner_bend_sections_never_cross() {
        let mut grid = flat_grid();
        // Curva em U apertada (raio ~9 m).
        let path: Vec<Vec2> = (0..=16)
            .map(|k| {
                let a = std::f32::consts::PI * k as f32 / 16.0;
                Vec2::new(9.0 * a.cos(), 9.0 * a.sin() - 10.0)
            })
            .collect();
        let spec = RiverSpec {
            path,
            width: 5.0,
            bank_width: 3.0,
            ..straight_river_spec()
        };
        let mut body = carve_river(&mut grid, &spec, 0, &[]).expect("carved");
        // Bacia larga à volta: sem o limite de curvatura, o lado interior
        // ia até ao teto e cruzava as secções vizinhas.
        let surf = body.surface_y.iter().copied().fold(f32::MAX, f32::min);
        lower_band(&mut grid, -30.0, 30.0, -30.0, 10.0, surf - 0.5);
        fill_river_section(&grid, &spec, &mut body, &[]);
        let st = &body.stations;
        let n = st.len();
        let ends = |i: usize| {
            let a = st[i.saturating_sub(1)];
            let b = st[(i + 1).min(n - 1)];
            let d = (b - a).normalize();
            let perp = Vec2::new(-d.y, d.x);
            (
                st[i] - perp * body.section.wet_left[i],
                st[i] + perp * body.section.wet_right[i],
            )
        };
        for i in 2..n - 3 {
            let (a0, a1) = ends(i);
            let (b0, b1) = ends(i + 1);
            assert!(
                seg_seg_touch(a0, a1, b0, b1, 0.0).is_none(),
                "secções {i} e {} cruzam-se",
                i + 1
            );
        }
    }

    #[test]
    fn wide_river_skirts_stay_front_facing_through_opposing_bends() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![
                Vec2::new(-33.0, -15.0),
                Vec2::new(-12.0, -15.0),
                Vec2::new(-4.0, -4.0),
                Vec2::new(4.0, 13.0),
                Vec2::new(30.0, 13.0),
            ],
            width: 22.0,
            depth: 2.8,
            ..straight_river_spec()
        };
        let mut body = carve_river(&mut grid, &spec, 0, &[]).unwrap();
        fill_river_section(&grid, &spec, &mut body, &[]);
        let data = river_water_mesh_dense_on_grid(&spec, &body, Some(&grid));
        assert!(!data.mesh.indices.is_empty());
        for &[a, b, c] in data.mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = [a, b, c].map(|i| {
                let [x, _, z] = data.mesh.positions[i as usize];
                Vec2::new(x, z)
            });
            assert!((b - a).perp_dot(c - a) < 0.0, "folded river at {a:?}");
        }
    }

    #[test]
    fn test_wet_section_mesh_and_domain_share_the_current() {
        let mut grid = flat_grid();
        let spec = straight_river_spec();
        let mut body = carve_river(&mut grid, &spec, 0, &[]).expect("carved");
        fill_river_section(&grid, &spec, &mut body, &[]);
        let dense = river_water_mesh_dense_on_grid(&spec, &body, Some(&grid));
        let mut checked = 0;
        for (pos, flow) in dense.mesh.positions.iter().zip(&dense.uv_b) {
            let p = Vec2::new(pos[0], pos[2]);
            if pos[0].abs() > 20.0 || pos[2].abs() > 1.0 {
                continue;
            }
            let bed = grid.sample(p.x, p.y);
            let dom = body.sample_domain(p, Some(bed), spec.depth).expect("na água");
            let mesh_flow = Vec2::new(flow[0], flow[1]);
            assert!(
                (dom.flow - mesh_flow).length() < 0.15,
                "malha {mesh_flow:?} vs domínio {:?} em {p:?}",
                dom.flow
            );
            checked += 1;
        }
        assert!(checked > 10, "amostras no talvegue ({checked})");
    }

    #[test]
    fn test_wet_section_narrows_speed_up_the_current() {
        let mut grid = flat_grid();
        let spec = RiverSpec {
            path: vec![Vec2::new(-40.0, 0.0), Vec2::new(40.0, 0.0)],
            width: 4.0,
            depth: 1.0,
            bank_width: 1.0,
            bank_height: 0.0,
            ..straight_river_spec()
        };
        let mut body = carve_river(&mut grid, &spec, 0, &[]).expect("carved");
        let surf = body.surface_y[body.stations.len() / 2];
        // Alarga o canal todo para 2×6 m, excepto um estreito em x∈[-4, 4].
        lower_band(&mut grid, -40.0, -4.0, -6.0, 6.0, surf - 1.0);
        lower_band(&mut grid, 4.0, 40.0, -6.0, 6.0, surf - 1.0);
        fill_river_section(&grid, &spec, &mut body, &[]);
        let speed_at = |x: f32| {
            let hit = bevy_ext_water::body::nearest_on_path(&body.stations, Vec2::new(x, 0.0)).unwrap();
            body.hydro_lerp(&hit).unwrap().speed
        };
        let wide = speed_at(-20.0);
        let narrow = speed_at(0.0);
        assert!(narrow > wide * 1.2, "estreito acelera: {narrow:.2} vs {wide:.2}");
    }
}
