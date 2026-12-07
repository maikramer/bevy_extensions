//! Acoustic geometry: the triangles sound is occluded by and reflected off.

use std::sync::Arc;

use audionimbus::dynamic::StaticMesh;
use audionimbus::{Point, StaticMeshSettings, Triangle};
use bevy::asset::AssetEvent;
use bevy::mesh::{Indices, Mesh3d, PrimitiveTopology, VertexAttributeValues};
use bevy::platform::collections::HashSet;
use bevy::prelude::*;

use crate::engine::SteamAudio;
use crate::material::AcousticMaterial;
use crate::sim::Command;

/// Makes an entity's triangles part of the acoustic scene.
///
/// The triangles are baked into a Steam Audio *static* mesh in world space. When the entity's
/// [`GlobalTransform`], its mesh asset or this component changes, the mesh is rebuilt, which
/// costs time proportional to its triangle count — fine for a door that opens now and then, not
/// for something that moves every frame. Keep acoustic meshes coarse: a box per building beats
/// the render mesh, both for speed and because sound does not see the window frames.
///
/// A `Mesh` asset only stays readable on the CPU if it was loaded or created with
/// `RenderAssetUsages::MAIN_WORLD`; an asset without positions is skipped with a warning.
#[derive(Component, Clone, Debug)]
#[require(Transform)]
pub struct AcousticMesh {
    /// What the surfaces are made of.
    pub material: AcousticMaterial,
    /// Where the triangles come from.
    pub shape: AcousticShape,
}

/// The triangles of an [`AcousticMesh`].
#[derive(Clone, Debug)]
pub enum AcousticShape {
    /// The entity's own [`Mesh3d`].
    Mesh3d,
    /// A mesh asset of its own, typically a simplified stand-in for the render mesh.
    Mesh(Handle<Mesh>),
    /// Triangles in the entity's local space, three indices per triangle.
    Triangles {
        /// Vertex positions.
        positions: Arc<[Vec3]>,
        /// Vertex indices, three per triangle, counter-clockwise seen from outside.
        indices: Arc<[u32]>,
    },
}

impl AcousticMesh {
    /// The entity's own [`Mesh3d`] in `material`.
    pub fn new(material: AcousticMaterial) -> Self {
        Self {
            material,
            shape: AcousticShape::Mesh3d,
        }
    }

    /// A separate mesh asset in `material`.
    pub fn from_mesh(mesh: Handle<Mesh>, material: AcousticMaterial) -> Self {
        Self {
            material,
            shape: AcousticShape::Mesh(mesh),
        }
    }

    /// Raw triangles in local space in `material`.
    pub fn from_triangles(
        positions: impl Into<Arc<[Vec3]>>,
        indices: impl Into<Arc<[u32]>>,
        material: AcousticMaterial,
    ) -> Self {
        Self {
            material,
            shape: AcousticShape::Triangles {
                positions: positions.into(),
                indices: indices.into(),
            },
        }
    }
}

impl Default for AcousticMesh {
    fn default() -> Self {
        Self::new(AcousticMaterial::default())
    }
}

type GeometryQuery = (
    Entity,
    Ref<'static, AcousticMesh>,
    Ref<'static, GlobalTransform>,
    Option<Ref<'static, Mesh3d>>,
);

/// Adds new acoustic meshes to the scene and rebuilds changed ones.
pub(crate) fn sync_geometry(
    mut engine: ResMut<SteamAudio>,
    meshes: Option<Res<Assets<Mesh>>>,
    mut mesh_events: MessageReader<AssetEvent<Mesh>>,
    query: Query<GeometryQuery>,
) {
    let changed_assets: HashSet<AssetId<Mesh>> = mesh_events
        .read()
        .filter_map(|event| match event {
            AssetEvent::Modified { id } | AssetEvent::LoadedWithDependencies { id } => Some(*id),
            _ => None,
        })
        .collect();

    for (entity, acoustic, transform, mesh3d) in &query {
        let mesh_handle = match &acoustic.shape {
            AcousticShape::Mesh3d => mesh3d.as_ref().map(|m| m.0.id()),
            AcousticShape::Mesh(handle) => Some(handle.id()),
            AcousticShape::Triangles { .. } => None,
        };
        let registered = engine.meshes.contains(&entity);
        let changed = acoustic.is_changed()
            || transform.is_changed()
            || mesh3d.as_ref().is_some_and(|m| m.is_changed())
            || mesh_handle.is_some_and(|id| changed_assets.contains(&id));
        if registered && !changed {
            continue;
        }

        let triangles = match &acoustic.shape {
            AcousticShape::Triangles { positions, indices } => {
                Some(world_triangles(positions, Some(indices), &transform))
            }
            AcousticShape::Mesh3d | AcousticShape::Mesh(_) => {
                let Some(id) = mesh_handle else {
                    // No Mesh3d (any more): nothing to hear.
                    if registered {
                        engine.remove_mesh(entity);
                    } else {
                        warn_once!(
                            "AcousticMesh on {entity} uses AcousticShape::Mesh3d without a Mesh3d"
                        );
                    }
                    continue;
                };
                let Some(mesh) = meshes.as_ref().and_then(|meshes| meshes.get(id)) else {
                    // Not loaded yet; tried again next frame (or on its load event).
                    continue;
                };
                mesh_triangles(entity, mesh, &transform)
            }
        };
        // A mesh that cannot be used counts as built with no triangles, so it is looked at again
        // when it changes rather than every frame.
        let (vertices, triangles) = triangles.unwrap_or_default();
        if let Err(error) = engine.set_mesh(entity, &vertices, &triangles, acoustic.material) {
            error!("acoustic mesh of {entity}: {error}");
        }
    }
}

/// Takes the mesh of a removed [`AcousticMesh`] out of the scene.
pub(crate) fn remove_geometry(remove: On<Remove<AcousticMesh>>, mut engine: ResMut<SteamAudio>) {
    engine.remove_mesh(remove.entity);
}

type Triangles = (Vec<Point>, Vec<Triangle>);

fn mesh_triangles(entity: Entity, mesh: &Mesh, transform: &GlobalTransform) -> Option<Triangles> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        warn_once!(
            "AcousticMesh on {entity}: only triangle lists are supported, not {:?}",
            mesh.primitive_topology()
        );
        return None;
    }
    // The `try_` accessors: a mesh whose data went to the render world only would make the
    // plain ones panic.
    let Ok(Some(VertexAttributeValues::Float32x3(positions))) =
        mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION)
    else {
        warn_once!(
            "AcousticMesh on {entity}: the mesh has no Float32x3 positions on the CPU \
             (keep RenderAssetUsages::MAIN_WORLD on acoustic meshes)"
        );
        return None;
    };
    let positions: Vec<Vec3> = positions.iter().map(|p| Vec3::from_array(*p)).collect();
    let Ok(indices) = mesh.try_indices_option() else {
        warn_once!("AcousticMesh on {entity}: the mesh's indices are not on the CPU");
        return None;
    };
    let indices: Option<Vec<u32>> = indices.map(|indices| match indices {
        Indices::U16(indices) => indices.iter().map(|&i| u32::from(i)).collect(),
        Indices::U32(indices) => indices.clone(),
    });
    Some(world_triangles(&positions, indices.as_deref(), transform))
}

/// Positions moved into world space and grouped into triangles. Without indices, every three
/// consecutive vertices form one triangle. Out-of-range indices and degenerate triangles are
/// dropped.
pub(crate) fn world_triangles(
    positions: &[Vec3],
    indices: Option<&[u32]>,
    transform: &GlobalTransform,
) -> Triangles {
    let vertices: Vec<Point> = positions
        .iter()
        .map(|p| {
            let p = transform.transform_point(*p);
            Point::new(p.x, p.y, p.z)
        })
        .collect();
    let count = vertices.len() as u32;
    let triangle = |a: u32, b: u32, c: u32| {
        (a < count && b < count && c < count && a != b && b != c && a != c)
            .then(|| Triangle::new(a as i32, b as i32, c as i32))
    };
    let triangles = match indices {
        Some(indices) => indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|t| triangle(t[0], t[1], t[2]))
            .collect(),
        None => (0..count / 3)
            .filter_map(|t| triangle(t * 3, t * 3 + 1, t * 3 + 2))
            .collect(),
    };
    (vertices, triangles)
}

impl SteamAudio {
    /// Builds (or rebuilds) the static mesh of `entity`. The simulation thread swaps it into the
    /// scene on its next commit.
    pub(crate) fn set_mesh(
        &mut self,
        entity: Entity,
        vertices: &[Point],
        triangles: &[Triangle],
        material: AcousticMaterial,
    ) -> Result<(), crate::SteamAudioError> {
        if triangles.is_empty() {
            self.remove_mesh(entity);
            self.meshes.insert(entity);
            return Ok(());
        }
        let material_indices = vec![0; triangles.len()];
        let mesh = StaticMesh::try_new(
            &self.scene,
            &StaticMeshSettings {
                vertices,
                triangles,
                material_indices: &material_indices,
                materials: &[material.into()],
            },
        )?;
        self.simulation
            .command(Command::SetMesh(entity, Some(mesh)));
        self.meshes.insert(entity);
        Ok(())
    }

    pub(crate) fn remove_mesh(&mut self, entity: Entity) {
        if self.meshes.remove(&entity) {
            self.simulation.command(Command::SetMesh(entity, None));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangles_move_into_world_space() {
        let transform = GlobalTransform::from_translation(Vec3::new(10.0, 0.0, 0.0));
        let (vertices, triangles) = world_triangles(
            &[Vec3::ZERO, Vec3::X, Vec3::Y],
            Some(&[0, 1, 2]),
            &transform,
        );
        assert_eq!(vertices[1].x, 11.0);
        assert_eq!(triangles.len(), 1);
    }

    #[test]
    fn bad_triangles_are_dropped() {
        let (_, triangles) = world_triangles(
            &[Vec3::ZERO, Vec3::X, Vec3::Y],
            Some(&[0, 1, 2, 0, 0, 1, 0, 1, 7]),
            &GlobalTransform::IDENTITY,
        );
        assert_eq!(triangles.len(), 1);
    }

    #[test]
    fn unindexed_meshes_group_by_three() {
        let positions = [
            Vec3::ZERO,
            Vec3::X,
            Vec3::Y,
            Vec3::Z,
            Vec3::ONE,
            Vec3::NEG_X,
            Vec3::ONE,
        ];
        let (_, triangles) = world_triangles(&positions, None, &GlobalTransform::IDENTITY);
        assert_eq!(triangles.len(), 2);
    }
}
