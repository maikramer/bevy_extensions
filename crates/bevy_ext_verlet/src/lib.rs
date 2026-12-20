//! Cordas e panos de Verlet para Bevy.
//!
//! Port para Rust do solver de corda do **Verlet Rope 4** (Godot, MIT) e da
//! grelha de pano do **Godot-Silkload** (Godot, MIT); as licenças estão em
//! `THIRD_PARTY_NOTICES.md`.
//!
//! - [`VerletRope`]: corda entre duas pontas em espaço local da entidade (ou
//!   presas a outras entidades), com folga, ponta solta opcional e malha em
//!   tubo.
//! - [`VerletCloth`]: pano em grelha (bandeira, estandarte, toldo, roupa no
//!   varal) preso por uma aresta, pelos cantos ou de lado, com vento por
//!   triângulo.
//! - [`VerletCollider`]: esfera de colisão em qualquer entidade (o herói,
//!   um animal) — cordas e panos afastam-se dela.
//! - [`VerletWind`], [`VerletGround`] e [`VerletSettings`]: o vento do jogo,
//!   um chão plano de recurso e o orçamento (distância de sono, sub-passos).
//!   Com a feature `terrain` o chão é o `TerrainRuntime`.
//!
//! Os dois componentes são `Reflect` e autoram-se num nó do `.bsn` como
//! qualquer componente nativo. A simulação corre em `PostUpdate` depois da
//! propagação das transformações; a malha é filha do dono.

pub mod mesh;
pub mod plugin;
pub mod solver;

pub use plugin::{
    ClothPin, VerletCloth, VerletCollider, VerletGround, VerletMaterial, VerletPlugin, VerletRope,
    VerletSettings, VerletSystems, VerletVisual, VerletWind,
};
