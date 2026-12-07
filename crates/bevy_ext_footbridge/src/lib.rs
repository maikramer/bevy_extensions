//! Pontes procedurais para Bevy, sobre as peças do `bevy_ext_fence`.
//!
//! Uma ponte é um `<Entity>` com [`bevy_ext_scene::BridgeSpec`]: a linha
//! (`bridge-points`) e, por chave, uma predefinição ([`BridgeStyle`]) com as
//! regras. Há duas famílias:
//!
//! * **`rope`** — a ponte de cordas do arquipélago: tábuas soltas de através
//!   que pendem sobre duas varas, moirões por fora do tabuleiro com duas cordas
//!   de bordado em catenária e voltas de amarração, e nas pontas um moirão de
//!   amarração recuado na margem e uma escora para o chão;
//! * **`plank`** — a ponte da vila: tábuas sobre vigas com travessões de bordo,
//!   guarda-corpo de travessas e pilares de estacas — ou, sem moirões, o cais
//!   de tábuas sobre estacas onde amarram os batéis.
//!
//! O [`BridgePlugin`] lê as pontes do mundo e gera a geometria com a maquinaria
//! das cercas, sem a duplicar:
//!
//! 1. [`layout`] — a linha vira a curva do tabuleiro e as peças (puro,
//!    determinístico: RNG semeado pela chave da ponte);
//! 2. [`bevy_ext_fence::mesh`] — as peças viram malhas em facetas planas, com
//!    UV em metros e cor de vértice;
//! 3. [`bevy_ext_fence::material`] — um `StandardMaterial` por conjunto de
//!    texturas do pool (o mesmo cache das cercas);
//! 4. [`plugin`] — nasce em `Added<BridgeSpec>`, refaz em `Changed`, e com a
//!    feature `physics` põe na entidade o colisor: caixas que seguem a curva
//!    (onde se pisa) e os guardas.
//!
//! O chão é o mesmo das cercas ([`bevy_ext_fence::FenceGround`]): as pontas
//! ficam ao nível do terreno, salvo `bridge-follow="points"`. As definições
//! (`BridgeStyle`/`BridgeSettings`) são componentes `Reflect` editáveis no
//! Jackdaw; o jogo recebe-os como recursos da cena e copia-os para
//! [`BridgeStyleSet`] e [`BridgeSettingsValue`].
//!
//! Chama-se *footbridge* para não se confundir com a bridge de debug
//! (`bevy_ext_bridge_protocol`/`_runtime`, o `--bridge` do jogo).
//!
//! ```
//! use bevy_ext_fence::{FenceFrame, Rng};
//! use bevy_ext_footbridge::{layout, specs};
//! use bevy_ext_scene::BridgeSpec;
//!
//! let spec = BridgeSpec { points: "0 0 14 0".into(), ..Default::default() };
//! let style = specs::resolve(&spec, &specs::rope_plank());
//! let bridge = layout::layout(&spec, &style, &FenceFrame::default(), &|_, _| Some(0.0), 7).unwrap();
//! // O tabuleiro pende ao meio do vão de 14 m.
//! assert!(bridge.spans[0].at(7.0).at.y < -0.5);
//! assert!(!bridge.pieces.beams.is_empty() && !bridge.pieces.tubes.is_empty());
//! let _: Rng = Rng::new(7);
//! ```

pub mod layout;
pub mod plugin;
pub mod specs;

/// O contrato de uma ponte autorada, re-exportado para o host só precisar deste crate.
pub use bevy_ext_scene::BridgeSpec;
/// A moldura da entidade e o contrato de chão são os das cercas.
pub use bevy_ext_fence::{FenceFrame, FenceGround, FenceGroundProvider};

pub use layout::{BridgeLayout, DeckPoint, LayoutError, PostMark, Span};
pub use plugin::{
    BridgeBuilt, BridgePart, BridgePlugin, BridgeSettingsValue, BridgeStyleSet, ColliderMode, DECK_THICKNESS,
    RAIL_THICKNESS, collider_pieces, frame_of, seed_key,
};
#[cfg(feature = "physics")]
pub use plugin::{BridgeBody, BridgeCollider};
pub use specs::{
    BridgeKind, BridgeSettings, BridgeSettingsPlugin, BridgeStyle, beam_plank, find, jetty_plank, presets, resolve,
    rope_plank,
};

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::*;

    fn bridge(style: &BridgeStyle, points: &str) -> BridgeLayout {
        let spec = BridgeSpec {
            points: points.into(),
            follow: Some("points".into()),
            ..Default::default()
        };
        layout::layout(&spec, &resolve(&spec, style), &FenceFrame::default(), &|_, _| None, 7).expect("layout")
    }

    fn check(mesh: &bevy_ext_fence::mesh::SurfaceMesh) {
        let count = mesh.positions.len();
        assert_eq!(mesh.normals.len(), count);
        assert_eq!(mesh.uvs.len(), count);
        assert_eq!(mesh.colors.len(), count);
        assert_eq!(mesh.indices.len() % 3, 0);
        assert!(mesh.positions.iter().all(|value| value.is_finite()));
        assert!(mesh.normals.iter().all(|value| value.is_finite()));
        assert!(mesh.uvs.iter().all(|value| value.is_finite()));
        for index in &mesh.indices {
            assert!((*index as usize) < count, "índice fora da malha");
        }
        for normal in &mesh.normals {
            assert!((normal.length() - 1.0).abs() < 1e-3, "{normal}");
        }
        for color in &mesh.colors {
            assert_eq!(color[3], 1.0);
            assert!(color[0] >= 0.0 && color[0] <= 1.2, "{color:?}");
        }
        for [a, b, c] in mesh.indices.as_chunks::<3>().0 {
            let (a, b, c) = (mesh.positions[*a as usize], mesh.positions[*b as usize], mesh.positions[*c as usize]);
            assert!((b - a).cross(c - a).length() > 1e-9, "triângulo degenerado");
        }
    }

    #[test]
    fn as_predefinicoes_dao_malhas_validas() {
        for style in presets() {
            for points in ["0 0 2 0", "0 0 14 0", "0 0 58 0", "0 0 9 0 9 9"] {
                let surface = style.surface();
                let built = bridge(&style, points);
                let meshes = bevy_ext_fence::mesh::build_with(&built.pieces, &surface);
                assert!(!meshes.is_empty(), "{} {points}", style.key);
                let faces: usize = meshes.iter().map(|(_, mesh)| mesh.indices.len() / 3).sum();
                assert!(faces >= 300, "{} {points}: {faces} triângulos", style.key);
                assert!(faces < 120_000, "{} {points}: {faces} triângulos", style.key);
                for (_, mesh) in &meshes {
                    check(mesh);
                }
                // Uma malha por material que a ponte usa: as cordas da ponte de
                // cordas e as estacas alcatroadas do cais vão ao segundo
                // conjunto; a ponte da vila é só madeira. Um cais curto demais
                // para um pilar não tem estacas — e por isso só a madeira.
                let slots: Vec<_> = meshes.iter().map(|(slot, _)| *slot).collect();
                let secondary = built.pieces.beams.iter().any(|beam| beam.slot == bevy_ext_fence::layout::Slot::Secondary)
                    || built.pieces.tubes.iter().any(|tube| tube.slot == bevy_ext_fence::layout::Slot::Secondary);
                let expected = if secondary {
                    vec![bevy_ext_fence::layout::Slot::Primary, bevy_ext_fence::layout::Slot::Secondary]
                } else {
                    vec![bevy_ext_fence::layout::Slot::Primary]
                };
                assert_eq!(slots, expected, "{} {points}", style.key);
                if points == "0 0 14 0" {
                    assert_eq!(secondary, style.key != "beam_plank", "{}", style.key);
                }
                // A malha do Bevy leva tangentes (o normal map precisa delas).
                for (_, mesh) in &meshes {
                    assert!(mesh.to_mesh().attribute(Mesh::ATTRIBUTE_TANGENT).is_some());
                }
            }
        }
    }

    #[test]
    fn o_tabuleiro_e_onde_se_pisa() {
        // O topo de cada tábua está na curva: a superfície de colisão e a
        // geometria coincidem (o herói não anda acima nem abaixo das tábuas).
        let style = rope_plank();
        let built = bridge(&style, "0 0 14 0");
        let span = &built.spans[0];
        let colliders = collider_pieces(&built, &style, ColliderMode::Deck);
        for plank in built.pieces.beams.iter().filter(|beam| beam.role == bevy_ext_fence::layout::Role::Deck) {
            let center = (plank.from + plank.to) * 0.5;
            // A estação da tábua: o vão corre ao longo do eixo X e a curva é monotónica.
            let deck = span.at(center.x * span.arc / span.length);
            let top = center + deck.normal * plank.timber.depth * 0.5;
            // A caixa por baixo desta tábua (o ponto está dentro da pegada dela)…
            let under = colliders.iter().find(|(center, rotation, size)| {
                let local = rotation.inverse() * (top - center);
                local.x.abs() <= size.x * 0.5 && local.z.abs() <= size.z * 0.5
            });
            // …tem a face de cima ao nível do topo da tábua.
            let Some((center, rotation, size)) = under else {
                panic!("nenhuma caixa do colisor por baixo da tábua em {top:?}");
            };
            let above = (rotation.inverse() * (top - center)).y - size.y * 0.5;
            assert!(above.abs() < 0.02, "tábua em {top:?}: {above} acima da caixa");
        }
    }
}
