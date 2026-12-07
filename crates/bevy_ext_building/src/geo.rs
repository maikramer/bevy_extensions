//! Construtor de malhas talhadas em facetas planas (*Ofício Talhado*).
//!
//! Puro e determinístico: usado pelas trepadeiras, sobreposições de ruína e
//! destroços que caem (tijolos, telhas, vigas, portadas, portas). Cada malha
//! sai com normais unitárias, UV em metros, cor de vértice linear e tangentes
//! prontas para normal map e *parallax relief*.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology};
use bevy::prelude::*;

/// Malha intermédia na CPU (testável sem GPU nem `Assets<Mesh>`).
#[derive(Clone, Debug, Default)]
pub struct SurfaceMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

impl SurfaceMesh {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Adiciona um triângulo plano com normal orientada segundo `(b - a) × (c - a)`.
    pub fn push_tri(
        &mut self,
        a: Vec3,
        b: Vec3,
        c: Vec3,
        uvs: [[f32; 2]; 3],
        colors: [[f32; 4]; 3],
    ) {
        let cross = (b - a).cross(c - a);
        let len_sq = cross.length_squared();
        if len_sq < 1e-12 || !len_sq.is_finite() {
            return;
        }
        let n = cross / len_sq.sqrt();
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(&[a, b, c]);
        self.normals.extend_from_slice(&[n, n, n]);
        self.uvs.extend_from_slice(&uvs);
        self.colors.extend_from_slice(&colors);
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    /// Adiciona um quadrilátero `(a, b, c, d)` em sentido anti-horário.
    pub fn push_quad(
        &mut self,
        a: Vec3,
        b: Vec3,
        c: Vec3,
        d: Vec3,
        uvs: [[f32; 2]; 4],
        color: [f32; 4],
    ) {
        let cross1 = (b - a).cross(c - a);
        let cross2 = (c - a).cross(d - a);
        let avg = cross1 + cross2;
        let len_sq = avg.length_squared();
        if len_sq < 1e-12 || !len_sq.is_finite() {
            return;
        }
        let n = avg / len_sq.sqrt();
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(&[a, b, c, d]);
        self.normals.extend_from_slice(&[n, n, n, n]);
        self.uvs.extend_from_slice(&uvs);
        self.colors.extend_from_slice(&[color, color, color, color]);
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Adiciona uma caixa orientada com chanfro subtil via cor de vértice e UV em metros.
    pub fn push_box(
        &mut self,
        center: Vec3,
        rotation: Quat,
        size: Vec3,
        color: [f32; 3],
        uv_scale: f32,
    ) {
        let hx = size.x * 0.5;
        let hy = size.y * 0.5;
        let hz = size.z * 0.5;
        if hx <= 1e-4 || hy <= 1e-4 || hz <= 1e-4 {
            return;
        }
        let xform = |p: Vec3| center + rotation * p;
        let faces: [([Vec3; 4], f32, f32, f32); 6] = [
            // +Z (frente)
            (
                [
                    Vec3::new(-hx, -hy, hz),
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(hx, hy, hz),
                    Vec3::new(-hx, hy, hz),
                ],
                size.x,
                size.y,
                1.0,
            ),
            // -Z (trás)
            (
                [
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(-hx, hy, -hz),
                    Vec3::new(hx, hy, -hz),
                ],
                size.x,
                size.y,
                0.94,
            ),
            // +X (direita)
            (
                [
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(hx, hy, -hz),
                    Vec3::new(hx, hy, hz),
                ],
                size.z,
                size.y,
                0.97,
            ),
            // -X (esquerda)
            (
                [
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(-hx, -hy, hz),
                    Vec3::new(-hx, hy, hz),
                    Vec3::new(-hx, hy, -hz),
                ],
                size.z,
                size.y,
                0.91,
            ),
            // +Y (topo: apanha luz do céu)
            (
                [
                    Vec3::new(-hx, hy, hz),
                    Vec3::new(hx, hy, hz),
                    Vec3::new(hx, hy, -hz),
                    Vec3::new(-hx, hy, -hz),
                ],
                size.x,
                size.z,
                1.07,
            ),
            // -Y (base: sombra do chão)
            (
                [
                    Vec3::new(-hx, -hy, -hz),
                    Vec3::new(hx, -hy, -hz),
                    Vec3::new(hx, -hy, hz),
                    Vec3::new(-hx, -hy, hz),
                ],
                size.x,
                size.z,
                0.76,
            ),
        ];

        for (pts, u_len, v_len, shade) in faces {
            let p0 = xform(pts[0]);
            let p1 = xform(pts[1]);
            let p2 = xform(pts[2]);
            let p3 = xform(pts[3]);
            let u = u_len * uv_scale;
            let v = v_len * uv_scale;
            let c = [
                (color[0] * shade).clamp(0.0, 1.15),
                (color[1] * shade).clamp(0.0, 1.15),
                (color[2] * shade).clamp(0.0, 1.15),
                1.0,
            ];
            self.push_quad(p0, p1, p2, p3, [[0.0, 0.0], [u, 0.0], [u, v], [0.0, v]], c);
        }
    }

    /// Adiciona uma viga talhada entre `from` e `to`, opcionalmente com ponta
    /// quebrada/lascada (para vigas de telhado arrancado).
    pub fn push_beam(
        &mut self,
        from: Vec3,
        to: Vec3,
        width: f32,
        depth: f32,
        color: [f32; 3],
        uv_scale: f32,
    ) {
        let delta = to - from;
        let len = delta.length();
        if len < 1e-3 {
            return;
        }
        let dir = delta / len;
        let up = if dir.y.abs() > 0.95 { Vec3::X } else { Vec3::Y };
        let right = dir.cross(up).normalize();
        let ortho_up = right.cross(dir).normalize();
        let rot = Quat::from_mat3(&Mat3::from_cols(right, ortho_up, dir));
        self.push_box(
            (from + to) * 0.5,
            rot,
            Vec3::new(width, depth, len),
            color,
            uv_scale,
        );
    }

    /// Adiciona um tubo prismático de `sides` faces ao longo de uma polilinha
    /// com raio variável (caules de trepadeira, ramos, escoras).
    pub fn push_tapered_tube(
        &mut self,
        points: &[Vec3],
        radii: &[f32],
        sides: usize,
        color: [f32; 3],
        uv_scale: f32,
    ) {
        if points.len() < 2 || points.len() != radii.len() || sides < 3 {
            return;
        }
        let mut rings: Vec<Vec<Vec3>> = Vec::with_capacity(points.len());
        let mut arc = Vec::with_capacity(points.len());
        let mut total = 0.0_f32;
        for i in 0..points.len() {
            if i > 0 {
                total += points[i].distance(points[i - 1]);
            }
            arc.push(total);
            let tangent = if i == 0 {
                (points[1] - points[0]).normalize_or_zero()
            } else if i + 1 == points.len() {
                (points[i] - points[i - 1]).normalize_or_zero()
            } else {
                (points[i + 1] - points[i - 1]).normalize_or_zero()
            };
            let tangent = if tangent.length_squared() < 1e-6 {
                Vec3::Y
            } else {
                tangent
            };
            let ref_up = if tangent.y.abs() > 0.92 {
                Vec3::X
            } else {
                Vec3::Y
            };
            let basis_x = tangent.cross(ref_up).normalize();
            let basis_y = basis_x.cross(tangent).normalize();
            let r = radii[i].max(0.004);
            let mut ring = Vec::with_capacity(sides);
            for s in 0..sides {
                let angle = (s as f32 / sides as f32) * std::f32::consts::TAU;
                let (sa, ca) = angle.sin_cos();
                ring.push(points[i] + (basis_x * ca + basis_y * sa) * r);
            }
            rings.push(ring);
        }

        for i in 0..(rings.len() - 1) {
            let v0 = arc[i] * uv_scale;
            let v1 = arc[i + 1] * uv_scale;
            for s in 0..sides {
                let next = (s + 1) % sides;
                let u0 = s as f32 / sides as f32;
                let u1 = (s + 1) as f32 / sides as f32;
                let shade = 0.86 + 0.14 * ((s as f32 / sides as f32) * std::f32::consts::TAU).cos();
                let c = [
                    (color[0] * shade).clamp(0.0, 1.1),
                    (color[1] * shade).clamp(0.0, 1.1),
                    (color[2] * shade).clamp(0.0, 1.1),
                    1.0,
                ];
                self.push_quad(
                    rings[i][s],
                    rings[i][next],
                    rings[i + 1][next],
                    rings[i + 1][s],
                    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                    c,
                );
            }
        }
    }

    /// Converte em `Mesh` do Bevy com tangentes geradas.
    #[must_use]
    pub fn to_mesh(&self) -> Mesh {
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors.clone());
        mesh.insert_indices(Indices::U32(self.indices.clone()));
        let _ = mesh.generate_tangents();
        mesh
    }
}

/// Mistura linear entre duas cores RGB.
#[must_use]
pub fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Aplica enegrecimento de fogo (`char_level` 0..1) a uma cor linear.
#[must_use]
pub fn apply_char(rgb: [f32; 3], char_level: f32) -> [f32; 3] {
    lerp_rgb(
        rgb,
        [0.055, 0.048, 0.045],
        (char_level * 0.88).clamp(0.0, 0.88),
    )
}

/// Gerador determinístico SplitMix64 (puro, portátil, sem dependências externas).
#[derive(Clone, Copy, Debug)]
pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Valor uniforme em `[0.0, 1.0)`.
    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1_u32 << 24) as f32)
    }

    /// Valor uniforme em `[-1.0, 1.0)`.
    pub fn signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }

    /// Valor uniforme em `[lo, hi)`.
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}
