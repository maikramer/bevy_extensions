//! Malhas procedurais de ruína (telhados arrancados, vigas quebradas, entulho
//! na base, fendas de tijolo) e malhas dos destroços que caem com física
//! (tijolos, telhas, vigas, portadas de janela, portas).
//!
//! Tudo em facetas planas talhadas (*Ofício Talhado*), puro e testável sem GPU.

use bevy::prelude::*;

use crate::anatomy::{BuildingEnvelope, DebrisKind, EnvelopeShape, WallFace};
use crate::geo::{Rng, SurfaceMesh, apply_char, lerp_rgb};
use crate::specs::{BuildingMaterialKind, RoofKind};

/// Parâmetros para gerar a sobreposição visual de ruína de um edifício.
#[derive(Clone, Copy, Debug)]
pub struct RuinMeshParams {
    pub material: BuildingMaterialKind,
    pub ruin: f32,
    pub roof_integrity: f32,
    pub char_level: f32,
}

/// Malhas de sobreposição de ruína separadas por família de material.
#[derive(Clone, Debug, Default)]
pub struct RuinMeshSet {
    pub wood: SurfaceMesh,
    pub stone: SurfaceMesh,
    pub roof: SurfaceMesh,
}

impl RuinMeshSet {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.wood.is_empty() && self.stone.is_empty() && self.roof.is_empty()
    }
}

/// Constrói a geometria de ruína acumulada (rasgão de telhado, vigas lascadas,
/// telhas deslocadas, alvenaria esboroada e montes de entulho na base).
#[must_use]
pub fn build_ruin_meshes(
    envelope: &BuildingEnvelope,
    params: RuinMeshParams,
    seed: u64,
) -> RuinMeshSet {
    build_ruin_meshes_on(envelope, params, seed, |_| Some(envelope.base_y))
}

/// Cota local sob cada peça solta. `None` omite a peça sem alterar o sorteio
/// das seguintes (por exemplo, junto a um precipício).
#[must_use]
pub fn build_ruin_meshes_on(
    envelope: &BuildingEnvelope,
    params: RuinMeshParams,
    seed: u64,
    ground: impl Fn(Vec2) -> Option<f32>,
) -> RuinMeshSet {
    let mut set = RuinMeshSet::default();
    let ruin = params.ruin.clamp(0.0, 1.0);
    let roof_loss = (1.0 - params.roof_integrity).clamp(0.0, 1.0);
    if ruin < 0.14 && roof_loss < 0.08 && params.char_level < 0.15 {
        return set;
    }

    let mut rng = Rng::new(seed ^ 0x5255_494E);

    let wood_rgb = apply_char(
        match params.material {
            BuildingMaterialKind::TimberPlaster => [0.34, 0.25, 0.18],
            BuildingMaterialKind::TimberBoard => [0.38, 0.28, 0.19],
            BuildingMaterialKind::CanvasFrame => [0.42, 0.33, 0.22],
            _ => [0.27, 0.22, 0.17],
        },
        params.char_level,
    );
    let stone_rgb = apply_char(
        match params.material {
            BuildingMaterialKind::DressedStone => [0.44, 0.42, 0.37],
            BuildingMaterialKind::FieldStone => [0.38, 0.35, 0.30],
            _ => [0.48, 0.36, 0.27], // tijolo / barro exposto sob reboco
        },
        params.char_level,
    );
    let roof_rgb = apply_char([0.22, 0.26, 0.30], params.char_level);
    let breach_shadow_rgb = apply_char([0.07, 0.055, 0.05], params.char_level);

    // 1. Cobertura / coroamento arrancado conforme o tipo de telhado (`RoofKind`):
    // - Gable / Hip / LeanTo: brecha escura + caibros/vigas partidas + telhas soltas;
    // - Flat (muralhas largas, terraços): ameias quebradas e lajes deslocadas.
    //   Nunca gerar blocos suspensos em cilindros (obeliscos, pilares, menires,
    //   mojões) nem em estruturas estreitas ou afuniladas onde a AABB excede o topo.
    let supports_flat_parapet =
        envelope.shape == EnvelopeShape::Box && envelope.half_x >= 1.5 && envelope.half_z >= 1.5;
    if roof_loss >= 0.08 && envelope.roof_kind == RoofKind::Flat && supports_flat_parapet {
        let parapet_breaks = ((roof_loss * 10.0).ceil() as usize).clamp(2, 12);
        for _ in 0..parapet_breaks {
            let face = WallFace::ALL[(rng.next_u64() as usize) % 4];
            let span = envelope.face_half_span(face);
            let u = rng.signed() * span * 0.84;
            let pos = envelope.wall_point(face, u, (envelope.wall_height - 0.16).max(0.2), -0.08);
            let rot = Quat::from_euler(
                EulerRot::XYZ,
                rng.signed() * 0.25,
                rng.range(0.0, std::f32::consts::TAU),
                rng.signed() * 0.25,
            );
            let sz = Vec3::new(
                rng.range(0.32, 0.58),
                rng.range(0.18, 0.32),
                rng.range(0.24, 0.40),
            );
            set.stone.push_box(
                pos,
                rot,
                sz,
                lerp_rgb(stone_rgb, [0.22, 0.21, 0.18], rng.next_f32() * 0.4),
                1.2,
            );
        }
    } else if roof_loss >= 0.08 && envelope.roof_height > 0.25 {
        let breaches = ((roof_loss * 4.5).ceil() as usize).clamp(1, 5);
        for b in 0..breaches {
            let side = if (b + (rng.next_u64() as usize)) % 2 == 0 {
                1.0
            } else {
                -1.0
            };
            let z_center = rng.signed() * envelope.half_z * 0.68;
            let breach_len = rng.range(0.95, 2.2) * (0.5 + 0.5 * roof_loss);
            let t_mid = rng.range(0.28, 0.72);
            let center = envelope.roof_point(side, z_center, t_mid, 0.07);

            // Placa escura da abertura rasgada sobre a água do telhado.
            let slope_angle = envelope
                .roof_height
                .atan2((envelope.half_x + 0.22).max(0.2));
            let rot = Quat::from_rotation_z(-side * slope_angle);
            set.roof.push_box(
                center,
                rot,
                Vec3::new(breach_len * 0.75, 0.05, breach_len),
                breach_shadow_rgb,
                0.8,
            );

            // Caibros/vigas partidos expostos através do rasgão!
            let rafters = (2 + (roof_loss * 3.0) as usize).clamp(2, 5);
            for r in 0..rafters {
                let frac = if rafters > 1 {
                    (r as f32 / (rafters - 1) as f32) - 0.5
                } else {
                    0.0
                };
                let z = z_center + frac * breach_len * 0.85;
                let t0 = (t_mid - 0.28).max(0.02);
                let t1 = (t_mid + rng.range(0.10, 0.34)).min(0.98);
                let a = envelope.roof_point(side, z, t0, 0.11);
                let mut b_pt = envelope.roof_point(side, z, t1, 0.16);
                // Ponta partida inclinada para fora.
                b_pt += Vec3::new(
                    side * rng.range(-0.08, 0.18),
                    rng.range(-0.12, 0.22),
                    rng.signed() * 0.08,
                );
                let beam_tone = lerp_rgb(wood_rgb, [0.18, 0.14, 0.10], rng.next_f32() * 0.35);
                set.wood.push_beam(a, b_pt, 0.11, 0.13, beam_tone, 0.9);
            }

            // Telhas/ardósias deslocadas e pendentes à volta do rasgão.
            let loose_tiles = (3 + (roof_loss * 5.0) as usize).clamp(2, 8);
            for _ in 0..loose_tiles {
                let tz = z_center + rng.signed() * breach_len * 0.65;
                let tt = (t_mid + rng.signed() * 0.32).clamp(0.02, 0.92);
                let pos = envelope.roof_point(side, tz, tt, 0.12);
                let tile_rot = rot
                    * Quat::from_euler(
                        EulerRot::XYZ,
                        rng.signed() * 0.35,
                        rng.signed() * 0.55,
                        rng.signed() * 0.40,
                    );
                set.roof.push_box(
                    pos,
                    tile_rot,
                    Vec3::new(0.36, 0.045, 0.42),
                    lerp_rgb(roof_rgb, [0.35, 0.37, 0.34], rng.next_f32() * 0.3),
                    1.2,
                );
            }
        }
    }

    // 2. Cantos e beirais esboroados (tijolos e pedras salientes/lascados).
    // Apenas em volumes fechados tipo caixa (casas, celeiros, torres quadradas com
    // telhado ou muralhas largas); cilindros e monumentos esbeltos (obeliscos,
    // pilares, menires, arcos) usam apenas o entulho assente na base (secção 3)
    // para nunca deixar tijolos a flutuar fora da silhueta.
    let supports_wall_chips = envelope.shape == EnvelopeShape::Box
        && (envelope.roof_height > 0.25 || (envelope.half_x >= 1.8 && envelope.half_z >= 1.8));
    if ruin >= 0.20 && supports_wall_chips {
        let chunks = ((ruin * 14.0).round() as usize).clamp(2, 16);
        for _ in 0..chunks {
            let face = WallFace::ALL[(rng.next_u64() as usize) % 4];
            let span = envelope.face_half_span(face);
            // Concentra perto dos cantos e do topo da parede.
            let corner_bias = if rng.next_f32() < 0.65 {
                let sign = if rng.signed() >= 0.0 { 1.0 } else { -1.0 };
                sign * span * rng.range(0.70, 0.92)
            } else {
                rng.signed() * span * 0.70
            };
            let y = envelope.wall_height * rng.range(0.45, 0.92);
            if envelope.inside_opening(face, corner_bias, y, 0.28) {
                continue;
            }
            let pos = envelope.wall_point(face, corner_bias, y, -0.02);
            let rot = Quat::from_euler(
                EulerRot::XYZ,
                rng.signed() * 0.22,
                rng.range(0.0, std::f32::consts::TAU),
                rng.signed() * 0.22,
            );
            let sz = Vec3::new(
                rng.range(0.20, 0.34),
                rng.range(0.11, 0.19),
                rng.range(0.14, 0.24),
            );
            let tone = lerp_rgb(stone_rgb, [0.22, 0.20, 0.17], rng.next_f32() * 0.35);
            set.stone.push_box(pos, rot, sz, tone, 1.4);
        }
    }

    // 3. Montes de entulho no chão junto às paredes (tijolos, telhas e vigas caídas).
    if ruin >= 0.18 {
        let rubble_count = ((ruin * 24.0).round() as usize).clamp(3, 28);
        for _ in 0..rubble_count {
            let dist = rng.range(0.18, 0.55 + ruin * 1.15);
            let sz = Vec3::new(
                rng.range(0.22, 0.42),
                rng.range(0.10, 0.22),
                rng.range(0.16, 0.32),
            );
            let pos = if envelope.shape == EnvelopeShape::Cylinder {
                let theta = rng.range(0.0, std::f32::consts::TAU);
                envelope.cylinder_point(theta, 0.0, dist).0
            } else {
                let face = WallFace::ALL[(rng.next_u64() as usize) % 4];
                let span = envelope.face_half_span(face);
                let u = rng.signed() * span * 0.95;
                // Mantém a soleira das portas relativamente livre enquanto a ruína < 0.75.
                if ruin < 0.75 && envelope.inside_opening(face, u, 0.5, 0.45) {
                    continue;
                }
                envelope.wall_point(face, u, 0.0, dist)
            };
            let rot = Quat::from_euler(
                EulerRot::XYZ,
                rng.signed() * 0.38,
                rng.range(0.0, std::f32::consts::TAU),
                rng.signed() * 0.38,
            );
            let tile = rng.next_f32() < 0.35;
            let tint = rng.next_f32();
            let Some(y) = ground(pos.xz()) else { continue };
            let (surface, size, color, uv) = if tile {
                (
                    &mut set.roof,
                    Vec3::new(0.36, 0.05, 0.42),
                    lerp_rgb(roof_rgb, [0.30, 0.30, 0.28], tint * 0.3),
                    1.2,
                )
            } else {
                (
                    &mut set.stone,
                    sz,
                    lerp_rgb(stone_rgb, [0.24, 0.21, 0.18], tint * 0.4),
                    1.4,
                )
            };
            // A telha é mais fina do que o tijolo. Enterrar parte da sua
            // própria espessura mesmo numa base plana.
            let center = Vec3::new(pos.x, y + size.y * 0.30, pos.z);
            surface.push_box(center, rot, size, color, uv);
        }

        // Vigas caídas encostadas à base quando o telhado já sofreu bastante.
        if ruin >= 0.52 {
            let fallen_beams = (((ruin - 0.45) * 7.0).round() as usize).clamp(1, 5);
            for _ in 0..fallen_beams {
                let face = WallFace::ALL[(rng.next_u64() as usize) % 4];
                let span = envelope.face_half_span(face);
                let u = rng.signed() * span * 0.75;
                let a = envelope.wall_point(face, u - 0.7, 0.10, rng.range(0.45, 1.35));
                let b = envelope.wall_point(
                    face,
                    u + 0.9,
                    rng.range(0.10, 0.65),
                    rng.range(0.25, 1.15),
                );
                if let (Some(ya), Some(yb)) = (ground(a.xz()), ground(b.xz())) {
                    let a = Vec3::new(a.x, ya + 0.04, a.z);
                    let b = Vec3::new(b.x, yb + 0.04, b.z);
                    set.wood.push_beam(a, b, 0.16, 0.18, wood_rgb, 0.8);
                }
            }
        }
    }

    set
}

/// Constrói a malha talhada de um destroço dinâmico pronto a cair com física.
#[must_use]
pub fn build_debris_mesh(kind: DebrisKind, seed: u64, char_level: f32) -> SurfaceMesh {
    let mut mesh = SurfaceMesh::default();
    let mut rng = Rng::new(seed ^ 0x4445_4252);
    let dim = kind.dimensions();

    match kind {
        DebrisKind::Brick => {
            let base = apply_char(
                lerp_rgb([0.54, 0.32, 0.22], [0.42, 0.38, 0.33], rng.next_f32() * 0.5),
                char_level,
            );
            mesh.push_box(Vec3::ZERO, Quat::IDENTITY, dim, base, 2.0);
        }
        DebrisKind::RubbleChunk => {
            let base = apply_char([0.42, 0.40, 0.35], char_level);
            mesh.push_box(Vec3::ZERO, Quat::IDENTITY, dim, base, 1.6);
            mesh.push_box(
                Vec3::new(0.06, 0.04, -0.04),
                Quat::from_euler(EulerRot::XYZ, 0.3, 0.5, 0.2),
                dim * 0.72,
                lerp_rgb(base, [0.30, 0.28, 0.24], 0.3),
                1.6,
            );
        }
        DebrisKind::RoofTile => {
            let base = apply_char(
                lerp_rgb(
                    [0.24, 0.28, 0.33],
                    [0.56, 0.27, 0.19],
                    rng.next_f32() * 0.35,
                ),
                char_level,
            );
            mesh.push_box(Vec3::ZERO, Quat::IDENTITY, dim, base, 1.5);
            // Ressalto da cumeeira/encaixe da telha.
            mesh.push_box(
                Vec3::new(0.0, dim.y * 0.45, -dim.z * 0.36),
                Quat::IDENTITY,
                Vec3::new(dim.x * 0.94, dim.y * 0.7, dim.z * 0.16),
                lerp_rgb(base, [0.15, 0.16, 0.18], 0.25),
                1.5,
            );
        }
        DebrisKind::TimberBeam => {
            let base = apply_char([0.36, 0.25, 0.16], char_level);
            mesh.push_box(Vec3::ZERO, Quat::IDENTITY, dim, base, 0.8);
            // Lasca na ponta partida.
            mesh.push_box(
                Vec3::new(0.02, 0.01, dim.z * 0.5 + 0.08),
                Quat::from_rotation_x(0.18),
                Vec3::new(dim.x * 0.65, dim.y * 0.55, 0.22),
                lerp_rgb(base, [0.52, 0.39, 0.25], 0.35),
                0.9,
            );
        }
        DebrisKind::WindowShutter => {
            let base = apply_char([0.40, 0.28, 0.18], char_level);
            let iron = apply_char([0.14, 0.15, 0.16], char_level);
            mesh.push_box(Vec3::ZERO, Quat::IDENTITY, dim, base, 1.1);
            // Travessas e ferragens da portada.
            for y in [-dim.y * 0.30, dim.y * 0.30] {
                mesh.push_box(
                    Vec3::new(0.0, y, dim.z * 0.55),
                    Quat::IDENTITY,
                    Vec3::new(dim.x * 0.92, 0.09, 0.035),
                    lerp_rgb(base, [0.24, 0.17, 0.11], 0.35),
                    1.1,
                );
                mesh.push_box(
                    Vec3::new(-dim.x * 0.28, y, dim.z * 0.75),
                    Quat::IDENTITY,
                    Vec3::new(dim.x * 0.42, 0.04, 0.02),
                    iron,
                    1.0,
                );
            }
        }
        DebrisKind::Door => {
            let base = apply_char([0.35, 0.24, 0.15], char_level);
            let iron = apply_char([0.14, 0.15, 0.16], char_level);
            mesh.push_box(Vec3::ZERO, Quat::IDENTITY, dim, base, 0.9);
            for y in [-dim.y * 0.32, 0.0, dim.y * 0.32] {
                mesh.push_box(
                    Vec3::new(0.0, y, dim.z * 0.52),
                    Quat::IDENTITY,
                    Vec3::new(dim.x * 0.94, 0.12, 0.045),
                    lerp_rgb(base, [0.22, 0.15, 0.10], 0.3),
                    0.9,
                );
            }
            mesh.push_box(
                Vec3::new(dim.x * 0.34, 0.0, dim.z * 0.75),
                Quat::IDENTITY,
                Vec3::new(0.10, 0.14, 0.05),
                iron,
                1.0,
            );
        }
    }

    mesh
}
