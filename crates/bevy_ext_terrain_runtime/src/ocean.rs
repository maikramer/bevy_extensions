//! Espelho oceânico a cota fixa. O terreno define a praia e a batimetria.

use std::collections::{HashMap, HashSet, VecDeque};

use bevy::math::Vec2;
use bevy_ext_water::body::{WaterBody, WaterKind};

use crate::{brush::BrushGrid, water::WaterMeshData};

#[derive(Clone, Debug)]
pub struct OceanSpec {
    pub min: Vec2,
    pub max: Vec2,
    pub level: f32,
    pub color: [f32; 3],
    pub opacity: f32,
}

/// Espaçamento da malha do oceano sobre o terreno (m), no mar aberto.
const COARSE_M: f32 = 14.0;
/// Níveis a que a linha de água divide uma célula de [`COARSE_M`]: o lado mais
/// fino é `COARSE_M / 2^LEVELS`.
const LEVELS: u8 = 3;
/// Profundidade mínima da lâmina (m): a de um vértice em terra.
const DRY_M: f32 = 0.02;
/// Profundidade máxima que a lâmina distingue (m).
const DEEP_M: f32 = 40.0;

impl OceanSpec {
    pub fn body(&self) -> WaterBody {
        WaterBody {
            kind: WaterKind::Ocean { min: self.min, max: self.max },
            at: (self.min + self.max) * 0.5,
            radius: 0.0,
            carve_radius: 0.0,
            hull: 0.0,
            water_y: self.level,
            mirror_reach: 1.0,
            shape: Default::default(),
            stations: Vec::new(),
            surface_y: Vec::new(),
            water_width: 0.0,
            half_width: Vec::new(),
            depths: Vec::new(),
            cascades: Vec::new(),
            section: Default::default(),
        }
    }

    /// Até à borda do terreno, a malha segue a linha de água (ver [`Sheet`]).
    /// Fora dele, reduz a densidade dos vértices e prolonga a mesma lâmina mar
    /// adentro. Ao longo da borda as duas malhas partilham só os vértices
    /// grossos: fica uma junção em T onde a refinação chega à borda do mundo, a
    /// mais de meio quilómetro do limite do jogador.
    pub(crate) fn mesh(&self, grid: &BrushGrid) -> WaterMeshData {
        let half = grid.world_size() * 0.5;
        let mut data = self.over_land(grid);
        let xs = axis_samples(self.min.x, self.max.x, half);
        let zs = axis_samples(self.min.y, self.max.y, half);
        let inside = |v: f32| v.abs() <= half;
        let mut index: HashMap<(usize, usize), u32> = HashMap::new();
        for iz in 0..zs.len() - 1 {
            for ix in 0..xs.len() - 1 {
                let (x0, x1, z0, z1) = (xs[ix], xs[ix + 1], zs[iz], zs[iz + 1]);
                if inside(x0) && inside(x1) && inside(z0) && inside(z1) {
                    continue;
                }
                let mut corner = |ix: usize, iz: usize| {
                    *index.entry((ix, iz)).or_insert_with(|| {
                        let (x, z) = (xs[ix], zs[iz]);
                        // Sobre o terreno (as duas linhas da borda) o fundo é o verdadeiro.
                        let depth = if inside(x) && inside(z) {
                            (self.level - grid.sample(x, z)).clamp(DRY_M, DEEP_M)
                        } else {
                            35.0
                        };
                        push(&mut data, x, z, depth, self)
                    })
                };
                let [a, b] = [corner(ix, iz), corner(ix + 1, iz)];
                let [c, d] = [corner(ix, iz + 1), corner(ix + 1, iz + 1)];
                data.mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
        data
    }

    /// A lâmina sobre o terreno.
    fn over_land(&self, grid: &BrushGrid) -> WaterMeshData {
        Sheet::new(self, grid).mesh()
    }

    /// Parte a lâmina do oceano em telhas espaciais (`chunk_size` m) com buffers
    /// compactados e SEM triângulos inteiramente enterrados em terra seca.
    ///
    /// Cada telha devolve a superfície e (se houver água funda ≥ 5 m) o seu
    /// fundo opaco (`deep_water_underlay`) já compactado. Assim, no interior do
    /// continente o frustum culling corta 100 % dos ~1,15 M de triângulos do
    /// oceano sem mudar um único píxel na costa ou no mar aberto.
    pub(crate) fn mesh_chunks(
        &self,
        grid: &BrushGrid,
        chunk_size: f32,
    ) -> Vec<(WaterMeshData, Option<crate::mesh::ChunkMeshData>)> {
        let full = self.mesh(grid);
        let half = grid.world_size() * 0.5;
        let chunk_size = chunk_size.max(64.0);
        // Dentro de `[-half, half]` (a costa) parte em telhas de `chunk_size` m;
        // fora dele (o mar aberto até ±20 km) agrupa em 4 quadrantes externos.
        // Partir o mar aberto a 512 m criava >11 000 entidades de malha.
        let mut buckets: HashMap<(i32, i32), Vec<[u32; 3]>> = HashMap::new();
        for tri in full.mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = *tri;
            // Célula inteiramente seca: Sheet::straddles já verificou os 9
            // pontos, logo todos os 3 vértices a `DRY_M` significam terra seca
            // (debaixo do terreno, invisível).
            if full.mesh.uvs[a as usize][1] <= DRY_M + 1e-4
                && full.mesh.uvs[b as usize][1] <= DRY_M + 1e-4
                && full.mesh.uvs[c as usize][1] <= DRY_M + 1e-4
            {
                continue;
            }
            let pa = full.mesh.positions[a as usize];
            let pb = full.mesh.positions[b as usize];
            let pc = full.mesh.positions[c as usize];
            let cx = (pa[0] + pb[0] + pc[0]) / 3.0;
            let cz = (pa[2] + pb[2] + pc[2]) / 3.0;
            let key = if cx.abs() <= half && cz.abs() <= half {
                ((cx / chunk_size).floor() as i32, (cz / chunk_size).floor() as i32)
            } else {
                (if cx >= 0.0 { 10_000 } else { -10_000 }, if cz >= 0.0 { 10_000 } else { -10_000 })
            };
            buckets.entry(key).or_default().push([a, b, c]);
        }
        let mut keys: Vec<(i32, i32)> = buckets.keys().copied().collect();
        keys.sort_unstable();
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            let tris = &buckets[&key];
            let mut surf = WaterMeshData::default();
            let mut remap: HashMap<u32, u32> = HashMap::new();
            let mut remap_surf = |old: u32, surf: &mut WaterMeshData| -> u32 {
                *remap.entry(old).or_insert_with(|| {
                    let idx = surf.mesh.positions.len() as u32;
                    let i = old as usize;
                    surf.mesh.positions.push(full.mesh.positions[i]);
                    surf.mesh.normals.push(full.mesh.normals[i]);
                    surf.mesh.uvs.push(full.mesh.uvs[i]);
                    surf.mesh.colors.push(full.mesh.colors[i]);
                    surf.uv_b.push(full.uv_b[i]);
                    idx
                })
            };
            for &[a, b, c] in tris {
                let na = remap_surf(a, &mut surf);
                let nb = remap_surf(b, &mut surf);
                let nc = remap_surf(c, &mut surf);
                surf.mesh.indices.extend_from_slice(&[na, nb, nc]);
            }
            // Underlay compacto só com os triângulos de mar profundo desta telha.
            let mut deep = crate::mesh::ChunkMeshData::default();
            let mut dmap: HashMap<u32, u32> = HashMap::new();
            for &[a, b, c] in tris {
                if full.mesh.uvs[a as usize][1] >= 5.0
                    && full.mesh.uvs[b as usize][1] >= 5.0
                    && full.mesh.uvs[c as usize][1] >= 5.0
                {
                    let mut map_v = |old: u32| -> u32 {
                        *dmap.entry(old).or_insert_with(|| {
                            let idx = deep.positions.len() as u32;
                            let i = old as usize;
                            let mut pos = full.mesh.positions[i];
                            pos[1] -= 0.30;
                            deep.positions.push(pos);
                            deep.normals.push(full.mesh.normals[i]);
                            deep.uvs.push(full.mesh.uvs[i]);
                            deep.colors.push(full.mesh.colors[i]);
                            idx
                        })
                    };
                    let na = map_v(a);
                    let nb = map_v(b);
                    let nc = map_v(c);
                    deep.indices.extend_from_slice(&[na, nb, nc]);
                }
            }
            let underlay = (!deep.indices.is_empty()).then_some(deep);
            out.push((surf, underlay));
        }
        out
    }
}

fn push(data: &mut WaterMeshData, x: f32, z: f32, depth: f32, spec: &OceanSpec) -> u32 {
    let index = data.mesh.positions.len() as u32;
    data.mesh.positions.push([x, spec.level, z]);
    data.mesh.normals.push([0.0, 1.0, 0.0]);
    data.mesh.uvs.push([spec.opacity, depth]);
    data.mesh.colors.push([spec.color[0], spec.color[1], spec.color[2], 1.0]);
    data.uv_b.push([0.0, 0.0]);
    index
}

/// Uma superfície opaca sob o mar profundo dá profundidade ao céu e às nuvens
/// mesmo onde já não há terreno. Fica abaixo das ondas e fora das praias,
/// que continuam a usar a profundidade do fundo verdadeiro.
#[allow(dead_code)]
pub(crate) fn deep_water_underlay(data: &WaterMeshData) -> crate::mesh::ChunkMeshData {
    let mut mesh = data.mesh.clone();
    mesh.indices = data
        .mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|triangle| triangle.iter().all(|&i| mesh.uvs[i as usize][1] >= 5.0))
        .flatten()
        .copied()
        .collect();
    for position in &mut mesh.positions {
        position[1] -= 0.30;
    }
    mesh
}

fn axis_samples(min: f32, max: f32, half: f32) -> Vec<f32> {
    let mut axis = vec![min];
    for (lo, hi, spacing) in [
        (min, max.min(-half), 320.0),
        (min.max(-half), max.min(half), COARSE_M),
        (min.max(half), max, 320.0),
    ] {
        if hi <= lo {
            continue;
        }
        let n = ((hi - lo) / spacing).ceil().max(1.0) as u32;
        for i in 1..=n {
            axis.push(lo + (hi - lo) * (i as f32 / n as f32));
        }
    }
    axis
}

/// Uma célula da lâmina: o canto de menor x e z, em unidades da grelha mais
/// fina, e o nível (0 = [`COARSE_M`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Cell {
    x: u32,
    z: u32,
    level: u8,
}

impl Cell {
    /// Lado da célula, em unidades.
    fn side(self) -> u32 {
        1 << (LEVELS - self.level)
    }

    fn split(self) -> [Cell; 4] {
        let half = self.side() / 2;
        [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| Cell {
            x: self.x + dx * half,
            z: self.z + dz * half,
            level: self.level + 1,
        })
    }

    /// Um ponto logo a fora de cada aresta, em unidades, pela ordem de
    /// [`Sheet::emit`]: a→c, c→d, d→b, b→a.
    fn gates(self) -> [(f32, f32); 4] {
        let (lo, hi) = (self.x as f32, (self.x + self.side()) as f32);
        let (bottom, top) = (self.z as f32, (self.z + self.side()) as f32);
        let (mid_x, mid_z) = ((lo + hi) * 0.5, (bottom + top) * 0.5);
        [(lo - 0.01, mid_z), (mid_x, top + 0.01), (hi + 0.01, mid_z), (mid_x, bottom - 0.01)]
    }
}

/// A lâmina do oceano sobre o terreno, numa grelha adaptativa.
///
/// A profundidade vai nos vértices e interpola ao longo do triângulo. Numa
/// grelha regular de [`COARSE_M`], um ilhéu de 30 m cai entre vértices: os
/// triângulos que tocam a terra arrastam a cor de água rasa até ao vértice
/// seguinte e cada ilhéu ficava numa bandeja pálida de 14 m. Aqui só se
/// dividem as células com terra E água (um banco raso uniforme, onde a
/// interpolação é exacta, fica grosso), até [`LEVELS`]; as vizinhas equilibram
/// a 2:1 e as arestas cosrem-se, pelo que a malha continua estanque.
struct Sheet<'a> {
    spec: &'a OceanSpec,
    grid: &'a BrushGrid,
    half: f32,
    /// Células de raiz por eixo.
    roots: u32,
    /// Metros por unidade da grelha mais fina.
    unit: f32,
    leaves: HashSet<Cell>,
    /// Por vértice da grelha mais fina: a profundidade e o índice na malha
    /// (`u32::MAX` até ser emitido).
    vertices: HashMap<(u32, u32), (f32, u32)>,
    shore: HashMap<Cell, bool>,
}

impl<'a> Sheet<'a> {
    fn new(spec: &'a OceanSpec, grid: &'a BrushGrid) -> Self {
        let span = grid.world_size();
        let roots = (span / COARSE_M).ceil() as u32;
        Self {
            spec,
            grid,
            half: span * 0.5,
            roots,
            unit: span / (roots << LEVELS) as f32,
            leaves: HashSet::new(),
            vertices: HashMap::new(),
            shore: HashMap::new(),
        }
    }

    fn world(&self, key: (u32, u32)) -> (f32, f32) {
        (-self.half + key.0 as f32 * self.unit, -self.half + key.1 as f32 * self.unit)
    }

    fn depth(&mut self, key: (u32, u32)) -> f32 {
        if let Some(&(depth, _)) = self.vertices.get(&key) {
            return depth;
        }
        let (x, z) = self.world(key);
        let depth = (self.spec.level - self.grid.sample(x, z)).clamp(DRY_M, DEEP_M);
        self.vertices.insert(key, (depth, u32::MAX));
        depth
    }

    /// A célula tem terra e água: é onde a interpolação da grelha grossa erra.
    /// Amostra os cantos, os meios das arestas e o centro — o meio de uma
    /// aresta é vértice da vizinha mais fina, e uma célula grossa não o pode
    /// ter em terra com os cantos na água.
    fn straddles(&mut self, cell: Cell) -> bool {
        if let Some(hit) = self.shore.get(&cell) {
            return *hit;
        }
        let side = cell.side();
        let mut dry = false;
        let mut wet = false;
        for dz in [0, side / 2, side] {
            for dx in [0, side / 2, side] {
                if self.depth((cell.x + dx, cell.z + dz)) <= DRY_M {
                    dry = true;
                } else {
                    wet = true;
                }
            }
        }
        let hit = dry && wet;
        self.shore.insert(cell, hit);
        hit
    }

    /// A folha que contém o ponto (unidades), se estiver sobre o terreno.
    fn leaf_at(&self, u: f32, v: f32) -> Option<Cell> {
        let span = (self.roots << LEVELS) as f32;
        if u < 0.0 || v < 0.0 || u >= span || v >= span {
            return None;
        }
        let root = 1 << LEVELS;
        let mut cell = Cell { x: (u as u32 / root) * root, z: (v as u32 / root) * root, level: 0 };
        while !self.leaves.contains(&cell) {
            let half = cell.side() / 2;
            cell = Cell {
                x: cell.x + if u >= (cell.x + half) as f32 { half } else { 0 },
                z: cell.z + if v >= (cell.z + half) as f32 { half } else { 0 },
                level: cell.level + 1,
            };
        }
        Some(cell)
    }

    fn divide(&mut self, cell: Cell, queue: &mut VecDeque<Cell>) {
        self.leaves.remove(&cell);
        for child in cell.split() {
            self.leaves.insert(child);
            queue.push_back(child);
        }
    }

    fn refine(&mut self) {
        let root = 1 << LEVELS;
        let mut queue = VecDeque::new();
        for z in 0..self.roots {
            for x in 0..self.roots {
                let cell = Cell { x: x * root, z: z * root, level: 0 };
                self.leaves.insert(cell);
                if self.straddles(cell) {
                    queue.push_back(cell);
                }
            }
        }
        while let Some(cell) = queue.pop_front() {
            if !self.leaves.contains(&cell) {
                continue;
            }
            if cell.level < LEVELS && self.straddles(cell) {
                self.divide(cell, &mut queue);
                continue;
            }
            // Equilíbrio 2:1: uma vizinha com mais do dobro do lado divide-se.
            for (u, v) in cell.gates() {
                if let Some(other) = self.leaf_at(u, v)
                    && other.level + 1 < cell.level
                {
                    self.divide(other, &mut queue);
                }
            }
        }
    }

    /// O índice do vértice na malha, emitindo-o da primeira vez.
    fn vertex(&mut self, key: (u32, u32), data: &mut WaterMeshData) -> u32 {
        if let Some(&(_, index)) = self.vertices.get(&key)
            && index != u32::MAX
        {
            return index;
        }
        let depth = self.depth(key);
        let (x, z) = self.world(key);
        let index = push(data, x, z, depth, self.spec);
        self.vertices.insert(key, (depth, index));
        index
    }

    fn emit(&mut self, cell: Cell, data: &mut WaterMeshData) {
        let side = cell.side();
        // Cantos pela ordem do passe: a, c, d, b.
        let corners = [
            (cell.x, cell.z),
            (cell.x, cell.z + side),
            (cell.x + side, cell.z + side),
            (cell.x + side, cell.z),
        ];
        let mut polygon: Vec<(u32, u32)> = Vec::with_capacity(8);
        for edge in 0..4 {
            let (here, next) = (corners[edge], corners[(edge + 1) % 4]);
            polygon.push(here);
            // Vizinha mais fina: o meio da aresta é vértice dela e tem de o ser daqui também.
            let finer = cell.level < LEVELS
                && self
                    .leaf_at(cell.gates()[edge].0, cell.gates()[edge].1)
                    .is_some_and(|other| other.level > cell.level);
            if finer {
                polygon.push(((here.0 + next.0) / 2, (here.1 + next.1) / 2));
            }
        }
        let ids: Vec<u32> = polygon.iter().map(|key| self.vertex(*key, data)).collect();
        if ids.len() == 4 {
            data.mesh.indices.extend_from_slice(&[ids[0], ids[1], ids[3], ids[3], ids[1], ids[2]]);
            return;
        }
        // Com arestas partidas o centro comum deixa de estar em todos os
        // triângulos: leque à roda do centro da célula.
        let centre = (cell.x + side / 2, cell.z + side / 2);
        let middle = self.vertex(centre, data);
        for i in 0..ids.len() {
            data.mesh.indices.extend_from_slice(&[middle, ids[i], ids[(i + 1) % ids.len()]]);
        }
    }

    fn mesh(mut self) -> WaterMeshData {
        let mut data = WaterMeshData::default();
        self.refine();
        let mut leaves: Vec<Cell> = self.leaves.iter().copied().collect();
        // A ordem não muda a malha; só a torna igual de corrida para corrida.
        leaves.sort_unstable_by_key(|cell| (cell.z, cell.x));
        for cell in leaves {
            self.emit(cell, &mut data);
        }
        data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: f32 = 10.0;

    /// Um mundo de 40 células de raiz (560 m): o fundo a 2 m e, com `islet`, um
    /// ilhéu de 15 m de raio em (3, −7) que sobe 5 m acima do mar.
    fn grid(islet: bool) -> BrushGrid {
        let mut grid = BrushGrid::new(vec![0; 560 * 560], 560, 560, 560.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("mar");
        for z in 0..560 {
            for x in 0..560 {
                let p = grid.cell_center(x, z);
                let land = islet && ((p.x - 3.0).powi(2) + (p.y + 7.0).powi(2)).sqrt() < 15.0;
                grid.set_cell_height(x, z, if land { 15.0 } else { 2.0 });
            }
        }
        grid.commit_stroke();
        grid
    }

    fn spec() -> OceanSpec {
        OceanSpec {
            min: Vec2::new(-280.0, -280.0),
            max: Vec2::new(280.0, 280.0),
            level: LEVEL,
            color: [0.1, 0.3, 0.4],
            opacity: 0.8,
        }
    }

    /// Cada triângulo como `[(x, z, profundidade); 3]`.
    fn triangles(data: &WaterMeshData) -> Vec<[[f32; 3]; 3]> {
        data.mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.iter().map(|&i| {
                let p = data.mesh.positions[i as usize];
                [p[0], p[2], data.mesh.uvs[i as usize][1]]
            }).collect::<Vec<_>>().try_into().expect("trio"))
            .collect()
    }

    fn edge(a: [f32; 3], b: [f32; 3]) -> f32 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
    }

    #[test]
    fn open_sea_stays_coarse() {
        // Sem linha de água não há nada a refinar: a malha é a de sempre.
        let data = Sheet::new(&spec(), &grid(false)).mesh();
        assert_eq!(data.mesh.indices.len() / 3, 2 * 40 * 40);
        assert_eq!(data.mesh.positions.len(), 41 * 41);
        assert_eq!(axis_samples(-280.0, 280.0, 280.0).len(), 41);
    }

    /// Um ilhéu pequeno deixava um anel raso do tamanho da célula grossa à
    /// volta: os triângulos que ligam terra a água funda são agora curtos.
    #[test]
    fn a_small_island_has_no_coarse_shallow_ring() {
        let fine = COARSE_M / (1 << LEVELS) as f32;
        let data = Sheet::new(&spec(), &grid(true)).mesh();
        let mut bridging = 0;
        for [a, b, c] in triangles(&data) {
            let depths = [a[2], b[2], c[2]];
            let dry = depths.iter().any(|d| *d <= DRY_M);
            let deep = depths.iter().any(|d| *d > 4.0);
            if dry && deep {
                bridging += 1;
                for (p, q) in [(a, b), (b, c), (c, a)] {
                    assert!(edge(p, q) <= fine * 2.0_f32.sqrt() + 1e-3, "aresta de {}", edge(p, q));
                }
            }
        }
        assert!(bridging > 0, "a linha de água tem de ter triângulos");
        // E a malha cresceu à roda do ilhéu, não no mar aberto.
        assert!(data.mesh.indices.len() / 3 > 2 * 40 * 40);
        assert!(data.mesh.indices.len() / 3 < 2 * 40 * 40 + 4_000);
    }

    /// A malha adaptativa é uma partição do terreno: cada aresta interior é
    /// partilhada por dois triângulos em sentidos opostos (sem juntas em T nem
    /// sobreposições) e a área é a do domínio.
    #[test]
    fn the_adaptive_mesh_is_watertight() {
        let data = Sheet::new(&spec(), &grid(true)).mesh();
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        let (mut area, mut count) = (0.0_f32, 0_usize);
        for triangle in data.mesh.indices.as_chunks::<3>().0 {
            count += 1;
            let [a, b, c] = [triangle[0], triangle[1], triangle[2]];
            let p = |i: u32| Vec2::new(data.mesh.positions[i as usize][0], data.mesh.positions[i as usize][2]);
            let (pa, pb, pc) = (p(a), p(b), p(c));
            area += (pb - pa).perp_dot(pc - pa) * 0.5;
            for (u, v) in [(a, b), (b, c), (c, a)] {
                *edges.entry((u, v)).or_default() += 1;
            }
        }
        let half = 280.0_f32;
        assert!((area.abs() - (2.0 * half).powi(2)).abs() < 1e-2, "área {area}");
        // Só a moldura é fronteira: 40 arestas de raiz por lado. As restantes
        // têm as duas passagens, em sentidos opostos — sem juntas em T.
        let mut border = 0;
        for (&(u, v), uses) in &edges {
            if let Some(back) = edges.get(&(v, u)) {
                assert_eq!(uses, back, "aresta {u}→{v} sem par: junta em T");
            } else {
                assert_eq!(*uses, 1, "a moldura percorre-se uma vez: {u}→{v}");
                border += 1;
            }
        }
        assert_eq!(border, 4 * 40);
        assert!(count > 2 * 40 * 40);
    }

    /// Um banco raso e uniforme não tem linha de água: fica com a malha grossa.
    #[test]
    fn a_uniform_shoal_stays_coarse() {
        let mut grid = BrushGrid::new(vec![0; 560 * 560], 560, 560, 560.0, 50.0, 0.0).expect("grid");
        grid.begin_stroke("banco");
        for i in 0..560 * 560 {
            grid.set_cell_height(i % 560, i / 560, 9.7);
        }
        grid.commit_stroke();
        let data = Sheet::new(&spec(), &grid).mesh();
        assert_eq!(data.mesh.indices.len() / 3, 2 * 40 * 40);
        assert!((data.mesh.uvs[0][1] - 0.3).abs() < 1e-3);
    }

    /// O oceano segue mar adentro: as faixas fora do terreno (320 m por
    /// célula) cobrem o resto do espelho e as da borda partilham os vértices
    /// que caem sobre o terreno. A malha toda cobre o espelho sem furos.
    #[test]
    fn the_strips_beyond_the_terrain_close_the_mirror() {
        let spec = OceanSpec { min: Vec2::new(-600.0, -600.0), max: Vec2::new(600.0, 600.0), ..spec() };
        let data = spec.mesh(&grid(true));
        let triangles = data.mesh.indices.as_chunks::<3>().0;
        // A lâmina sobre o terreno (o ilhéu refina-a) e, à roda, (43² − 41²) células de 320 m.
        let outer = 2 * (43 * 43 - 41 * 41);
        assert!(triangles.len() > 2 * 40 * 40 + outer, "{} triângulos", triangles.len());
        assert!(triangles.len() < 2 * 40 * 40 + outer + 4_000, "{} triângulos", triangles.len());
        let mut area = 0.0_f32;
        for triangle in triangles {
            let p = |i: u32| Vec2::new(data.mesh.positions[i as usize][0], data.mesh.positions[i as usize][2]);
            let (a, b, c) = (p(triangle[0]), p(triangle[1]), p(triangle[2]));
            area += (b - a).perp_dot(c - a) * 0.5;
        }
        assert!((area.abs() - 1200.0_f32.powi(2)).abs() < 1.0, "área {area}");
        // Só os vértices fora do terreno são mar sem fundo; os da moldura
        // leem o fundo verdadeiro.
        let deep = data.mesh.uvs.iter().filter(|uv| (uv[1] - 35.0).abs() < 1e-3).count();
        assert_eq!(deep, 43 * 43 - 41 * 41);
    }

    /// `mesh_chunks` descarta triângulos secos enterrados sob o continente,
    /// parte o mar em telhas e compacta os buffers de vértices (superfície + fundo).
    #[test]
    fn mesh_chunks_culls_dry_land_and_splits_into_compact_tiles() {
        let mut g = BrushGrid::new(vec![0; 560 * 560], 560, 560, 560.0, 50.0, 0.0).expect("grid");
        g.begin_stroke("continente");
        for z in 0..560 {
            for x in 0..560 {
                let p = g.cell_center(x, z);
                // Metade oeste (x < 0) é terra alta (20 m); metade leste é mar (2 m).
                g.set_cell_height(x, z, if p.x < 0.0 { 20.0 } else { 2.0 });
            }
        }
        g.commit_stroke();
        let chunks = spec().mesh_chunks(&g, 140.0);
        assert!(chunks.len() >= 4, "esperava várias telhas, vieram {}", chunks.len());
        let total_tris: usize = chunks.iter().map(|(s, _)| s.mesh.indices.len() / 3).sum();
        let full_tris = spec().mesh(&g).mesh.indices.len() / 3;
        // Quase metade do domínio é terra seca e deve desaparecer.
        assert!(total_tris < full_tris * 7 / 10, "seco não cortado: {total_tris} vs {full_tris}");
        for (surf, underlay) in &chunks {
            assert!(!surf.mesh.positions.is_empty());
            assert!(surf.mesh.positions.len() <= surf.mesh.indices.len());
            if let Some(u) = underlay {
                assert!(!u.indices.is_empty());
                assert!(u.positions.len() <= u.indices.len());
            }
        }
        let wide = OceanSpec { min: Vec2::splat(-20_000.0), max: Vec2::splat(20_000.0), ..spec() };
        let wide_chunks = wide.mesh_chunks(&g, 140.0);
        assert!(
            wide_chunks.len() <= 24,
            "mar aberto deve agrupar em 4 quadrantes externos, vieram {}",
            wide_chunks.len()
        );
    }
}
