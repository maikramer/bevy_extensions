//! As malhas: um tubo ao longo da corda e uma grelha para o pano.
//!
//! As posições saem em espaço LOCAL do dono (a malha é filha dele com
//! `Transform::IDENTITY`): o corpo é simulado em mundo e convertido aqui.
//! A topologia (índices, UV) é fixa; cada frame só reescreve posições,
//! normais e tangentes (um material com normal map ou parallax — as madeiras
//! e cordas das cercas — escurece sem elas).

use bevy::asset::RenderAssetUsages;
use bevy::math::Affine3A;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use crate::solver::{Body, grid_index};

/// Malha nova com a topologia dada e atributos vazios do tamanho certo.
fn blank(vertices: usize, uvs: Vec<[f32; 2]>, indices: Vec<u32>) -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; vertices])
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; vertices])
    .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0f32, 0.0, 0.0, 1.0]; vertices])
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(Indices::U32(indices))
}

/// Tubo: `rings` anéis de `sides + 1` vértices (o último repete o primeiro
/// para o UV fechar). V corre ao longo da corda em metros/`radius`.
pub fn rope_mesh(rings: usize, sides: usize) -> Mesh {
    rope_mesh_tiled(rings, sides, 1.0, 1.0)
}

/// Como [`rope_mesh`], com a textura a repetir `repeats` vezes ao longo e
/// `girth` vezes à volta (o perímetro em repetições, como os tubos das
/// cercas: `2πr / tile`).
pub fn rope_mesh_tiled(rings: usize, sides: usize, repeats: f32, girth: f32) -> Mesh {
    let sides = sides.max(3);
    let stride = sides + 1;
    let mut uvs = Vec::with_capacity(rings * stride);
    let mut indices = Vec::with_capacity((rings - 1) * sides * 6);
    for r in 0..rings {
        for s in 0..=sides {
            uvs.push([
                s as f32 / sides as f32 * girth,
                r as f32 / (rings - 1).max(1) as f32 * repeats,
            ]);
        }
    }
    for r in 0..rings.saturating_sub(1) {
        for s in 0..sides {
            let a = (r * stride + s) as u32;
            let b = a + 1;
            let c = a + stride as u32;
            let d = c + 1;
            // Frente para fora: (b − a) × (c − a) = (t × lado) × … = normal.
            indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    blank(rings * stride, uvs, indices)
}

/// Reescreve o tubo a partir das partículas (mundo → local por `to_local`).
/// Os anéis seguem um referencial transportado em paralelo: não torcem
/// quando a corda roda sobre si.
pub fn write_rope(mesh: &mut Mesh, body: &Body, to_local: &Affine3A, radius: f32, sides: usize) {
    let sides = sides.max(3);
    let points: Vec<Vec3> = body
        .particles
        .iter()
        .map(|p| to_local.transform_point3(p.pos))
        .collect();
    let n = points.len();
    if n < 2 {
        return;
    }
    let tangent = |i: usize| {
        let (a, b) = (points[i.saturating_sub(1)], points[(i + 1).min(n - 1)]);
        (b - a).normalize_or(Vec3::Y)
    };
    let mut positions = Vec::with_capacity(n * (sides + 1));
    let mut normals = Vec::with_capacity(n * (sides + 1));
    let mut tangents = Vec::with_capacity(n * (sides + 1));
    let first = tangent(0);
    let mut side = first.any_orthonormal_vector();
    let mut previous = first;
    for (i, &centre) in points.iter().enumerate() {
        let t = tangent(i);
        // Transporte paralelo: roda o lado com a mesma rotação da tangente.
        let turn = Quat::from_rotation_arc(previous, t);
        side = (turn * side).normalize_or(t.any_orthonormal_vector());
        // Reortogonalizar contra a deriva numérica.
        side = (side - t * side.dot(t)).normalize_or(t.any_orthonormal_vector());
        previous = t;
        let up = t.cross(side);
        for s in 0..=sides {
            let angle = s as f32 / sides as f32 * std::f32::consts::TAU;
            let normal = side * angle.cos() + up * angle.sin();
            positions.push((centre + normal * radius).to_array());
            normals.push(normal.to_array());
            // U corre à volta do anel; normal × tangente = +t, o sentido do V.
            let around = up * angle.cos() - side * angle.sin();
            tangents.push([around.x, around.y, around.z, 1.0]);
        }
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
}

/// Grelha do pano: um vértice por partícula, UV de (0,0) em cima à esquerda.
pub fn cloth_mesh(cols: usize, rows: usize, tris: &[[u32; 3]]) -> Mesh {
    let mut uvs = Vec::with_capacity((cols + 1) * (rows + 1));
    for j in 0..=rows {
        for i in 0..=cols {
            uvs.push([i as f32 / cols as f32, j as f32 / rows as f32]);
        }
    }
    let indices = tris.iter().flatten().copied().collect();
    blank((cols + 1) * (rows + 1), uvs, indices)
}

/// Reescreve o pano (posições locais e normais suaves por área).
pub fn write_cloth(mesh: &mut Mesh, body: &Body, tris: &[[u32; 3]], to_local: &Affine3A) {
    let positions: Vec<Vec3> = body
        .particles
        .iter()
        .map(|p| to_local.transform_point3(p.pos))
        .collect();
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for tri in tris {
        let [a, b, c] = tri.map(|i| i as usize);
        let n = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
        normals[a] += n;
        normals[b] += n;
        normals[c] += n;
    }
    let normals: Vec<Vec3> = normals.into_iter().map(|n| n.normalize_or(Vec3::Z)).collect();
    // U cresce ao longo da linha (+i) e V para baixo (+j): a tangente é a
    // diferença na linha, ortogonalizada contra a normal; normal × tangente
    // aponta para cima, contra o V, daí w = −1.
    let row = cols_of(tris, positions.len());
    let tangents: Vec<[f32; 4]> = (0..positions.len())
        .map(|k| {
            let i = k % row;
            let (a, b) = (if i == 0 { k } else { k - 1 }, if i + 1 == row { k } else { k + 1 });
            let along = positions[b] - positions[a];
            let n = normals[k];
            let t = (along - n * along.dot(n)).normalize_or(n.any_orthonormal_vector());
            [t.x, t.y, t.z, -1.0]
        })
        .collect();
    let positions: Vec<[f32; 3]> = positions.iter().map(Vec3::to_array).collect();
    let normals: Vec<[f32; 3]> = normals.iter().map(Vec3::to_array).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
}

/// Vértices por linha da grelha, a partir do primeiro triângulo
/// (`grid_triangles`: `[a, c, b]` com `c = a + cols + 1`).
fn cols_of(tris: &[[u32; 3]], vertices: usize) -> usize {
    tris.first()
        .map(|t| (t[1] as usize).saturating_sub(t[0] as usize))
        .filter(|&row| row > 1 && row <= vertices)
        .unwrap_or(vertices.max(1))
}

/// Índice da partícula da grelha (re-export de conveniência).
pub fn cloth_index(cols: usize, i: usize, j: usize) -> usize {
    grid_index(cols, i, j)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solver::{cloth, cloth_rest, grid_triangles, rope};
    use bevy::mesh::VertexAttributeValues;

    fn attr(mesh: &Mesh, id: bevy::mesh::MeshVertexAttribute) -> &VertexAttributeValues {
        mesh.attribute(id).expect("atributo")
    }

    #[test]
    fn as_tangentes_acompanham_o_uv() {
        // Pano em repouso: tangente +X (U), w = −1 porque o V desce.
        let (cols, rows) = (4, 3);
        let points = cloth_rest(cols, rows, Vec2::new(1.0, 1.0));
        let body = cloth(&points, cols, rows, false);
        let tris = grid_triangles(cols, rows);
        let mut mesh = cloth_mesh(cols, rows, &tris);
        write_cloth(&mut mesh, &body, &tris, &Affine3A::IDENTITY);
        let VertexAttributeValues::Float32x4(tangents) = attr(&mesh, Mesh::ATTRIBUTE_TANGENT) else {
            panic!("tangentes f32x4");
        };
        assert_eq!(tangents.len(), (cols + 1) * (rows + 1));
        for t in tangents {
            assert!((Vec3::new(t[0], t[1], t[2]) - Vec3::X).length() < 1e-4, "{t:?}");
            assert_eq!(t[3], -1.0);
        }

        // Corda: tangentes unitárias e perpendiculares ao eixo.
        let body = rope(Vec3::ZERO, Vec3::new(2.0, 0.0, 0.0), 6, 2.0);
        let mut mesh = rope_mesh(body.particles.len(), 6);
        write_rope(&mut mesh, &body, &Affine3A::IDENTITY, 0.02, 6);
        let VertexAttributeValues::Float32x4(tangents) = attr(&mesh, Mesh::ATTRIBUTE_TANGENT) else {
            panic!("tangentes f32x4");
        };
        for t in tangents {
            let v = Vec3::new(t[0], t[1], t[2]);
            assert!((v.length() - 1.0).abs() < 1e-4 && v.dot(Vec3::X).abs() < 1e-4, "{t:?}");
        }
    }

    /// A ordem dos triângulos do tubo dá a frente para fora (com back-face
    /// culling, a corda virada do avesso saía escura: via-se o interior).
    #[test]
    fn o_tubo_tem_a_frente_para_fora() {
        let body = rope(Vec3::ZERO, Vec3::new(2.0, 0.0, 0.0), 6, 2.0);
        let mut mesh = rope_mesh(body.particles.len(), 6);
        write_rope(&mut mesh, &body, &Affine3A::IDENTITY, 0.05, 6);
        let VertexAttributeValues::Float32x3(positions) = attr(&mesh, Mesh::ATTRIBUTE_POSITION) else {
            panic!("posições");
        };
        let Some(Indices::U32(indices)) = mesh.indices() else {
            panic!("índices");
        };
        for tri in indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from_array(positions[tri[k] as usize]));
            let face = (b - a).cross(c - a);
            let centre = (a + b + c) / 3.0;
            let out = centre - Vec3::new(centre.x, 0.0, 0.0);
            assert!(face.dot(out) > 0.0, "triângulo {tri:?} virado para dentro");
        }
    }
}
