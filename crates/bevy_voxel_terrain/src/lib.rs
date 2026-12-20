//! Voxel/SDF terrain: the 3D shape layer over a heightfield.
//!
//! The heightfield is demoted to a **term** of the signed-distance field; the
//! voxel mods (caves, cliffs, bridges, arches, riverbanks) are CSG solids on
//! top. This crate is the runtime-agnostic core: [`VoxelField`], the CSG mods,
//! the column index and the Transvoxel mesher. The ECS spawner, colliders,
//! water/roads authoring and the concrete `BrushGrid` stay in the engine or in
//! a future `bevy_ext_terrain` crate.
//!
//! The field also takes **live sculpt strokes** ([`SculptMod`],
//! [`VoxelField::with_live`]) and answers [`VoxelField::raycast`] — the
//! `voxel_ops`/raycast concepts of `voxel-framework`, on a signed field.
//!
//! The [`HeightField`] trait is the boundary: the host app supplies the base
//! heightfield (AHGT, procedural, edited overlay), and the voxel field adds the
//! 3D solids without owning it.

pub mod arch;
pub mod bridge;
pub mod cave;
pub mod field;
pub mod heightfield;
pub mod index;
pub mod mesh;
pub mod mods;
pub mod paths;
pub mod sculpt;
pub mod transvoxel_mesh;

pub use arch::{ArchFootprint, ArchSpec};
pub use bridge::{BridgeSpec, BridgeStyle};
pub use cave::CaveSpec;
pub use field::{MAX_CANDIDATES_PER_CELL, MAX_LIVE_MODS, RayHit, Span, VoxelField};
pub use heightfield::HeightField;
pub use index::{ChunkClass, ModIndex};
pub use mesh::{ChunkMeshData, TintParams, tint_vertex_color};
pub use mods::{
    ArchMod, Bounds3, BoxMod, CapsuleMod, CragMod, EllipsoidMod, HalfEllipsoidMod, ModOp,
    OrientedBoxMod, RoundConeMod, VoxelMod,
};
pub use sculpt::{MAX_STROKE_LENGTH, MAX_STROKE_RADIUS, MAX_STROKE_ROUGHNESS, SculptMod};
pub use transvoxel_mesh::{
    VOXEL_CHUNK_CELLS, VoxelChunkParams, build_voxel_mesh, build_voxel_mesh_grid, transition_sides,
};
