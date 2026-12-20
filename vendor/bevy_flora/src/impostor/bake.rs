//! Baking the pictures of an impostor.
//!
//! For every [`TreePool`] variant without an [`ImpostorAtlas`], a scene is
//! drawn on a private render layer. One orthographic camera captures the entire
//! 8 × 2 atlas: the eight rotated copies in the top row use the colour material,
//! and their twins below use the surface material (normal, crown visibility,
//! translucency). The orthographic projection makes translating a copy by one
//! tile equivalent to rendering it into a separate viewport.
//!
//! The image is read back with a [`Screenshot`]. The first frames of a new
//! scene can come out empty (shaders and meshes are still being prepared), so a
//! capture with nothing in it is thrown away and tried again a few frames later.

use std::collections::HashSet;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};

use bevy::asset::{AssetId, Assets, Handle};
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{
    Camera, Camera3d, CameraOutputMode, ClearColorConfig, OrthographicProjection, Projection,
    RenderTarget, ScalingMode,
};
use bevy::color::{Color, LinearRgba};
use bevy::core_pipeline::tonemapping::DebandDither;
use bevy::ecs::prelude::*;
use bevy::image::Image;
use bevy::log::warn;
use bevy::math::{Quat, Vec3};
use bevy::mesh::{Mesh, Mesh3d};
use bevy::pbr::MeshMaterial3d;
use bevy::render::render_resource::{BlendState, TextureFormat};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::view::{Msaa, Tonemapping};
use bevy::transform::components::Transform;

use super::material::ImpostorBakeMaterial;
use super::{
    IMPOSTOR_VIEWS, ImpostorAtlas, ImpostorFrame, ImpostorMaterial, ImpostorResolution,
    ImpostorTint, atlas_image, linearize_surface, surface_image,
};
use crate::pool::{PoolRecolors, PoolVariant, TreePool};
use crate::shading::{FloraUniform, FloraWindBuffer};

/// Private layer for unlit atlas geometry.
const BAKE_LAYER: usize = 31;
/// Frames a new scene renders before it is captured.
const SETTLE_FRAMES: u32 = 6;
/// Captures of one variant before giving up on it.
const MAX_ATTEMPTS: u32 = 60;
/// Each concurrent job owns one camera and one atlas.
const MAX_CONCURRENT_BAKES: usize = 4;
/// Upper bound on a projected tile in world units. This keeps every atlas
/// inside its own strip even when pool variants differ greatly in size.
const TILE_WORLD_SIZE: f32 = 16.0;
/// Where the baking scene starts: far from anything in a game's world, near
/// enough that `f32` keeps millimetres.
const BAKE_ORIGIN: Vec3 = Vec3::new(0.0, 0.0, 30_000.0);
/// How far the cameras stand from what they look at, in metres.
const CAMERA_DISTANCE: f32 = 100.0;
/// A capture with fewer opaque pixels than this share of the atlas is empty.
const MIN_COVERAGE: f32 = 0.01;
/// The linear grey the pictures are baked in: half, so that a tint of twice a colour gives it back
/// (and a colour up to twice as bright as 1.0 still fits).
const NEUTRAL_GREY: f32 = 0.5;

/// Baking state: the scenes in flight and the variants that are settled.
#[derive(Resource, Default)]
pub(crate) struct ImpostorBakes {
    jobs: Vec<Job>,
    /// Variants that were baked, or that gave up.
    settled: HashSet<(AssetId<TreePool>, usize)>,
}

impl ImpostorBakes {
    /// Whether baking `variant` of `pool` is over, one way or the other.
    pub(crate) fn is_settled(&self, pool: AssetId<TreePool>, variant: usize) -> bool {
        self.settled.contains(&(pool, variant))
    }
}

/// Counts finished bakes, so systems that depend on them can tell when to look.
#[derive(Resource, Default)]
pub(crate) struct ImpostorsBaked(pub(crate) u32);

struct Job {
    slot: usize,
    pool: AssetId<TreePool>,
    variant: usize,
    frame: ImpostorFrame,
    /// What the cameras draw into.
    target: Handle<Image>,
    target_ready: AtomicBool,
    tile_pixels: u32,
    /// The scene's entities.
    scene: Vec<Entity>,
    /// Frames since the scene was spawned or the last capture came back empty.
    frames: u32,
    /// The capture in flight, if any.
    capture: Option<Entity>,
    /// Captures that came back empty.
    attempts: u32,
}

/// Identifies what a [`Screenshot`] captures.
#[derive(Component)]
struct BakeShot {
    pool: AssetId<TreePool>,
    variant: usize,
}

/// The four materials a scene draws a tree with: wood and leaves, for each picture.
struct BakeMaterials {
    wood_colour: Handle<ImpostorBakeMaterial>,
    leaf_colour: Handle<ImpostorBakeMaterial>,
    wood_surface: Handle<ImpostorBakeMaterial>,
    leaf_surface: Handle<ImpostorBakeMaterial>,
}

/// Start a scene for every variant that has no impostor yet and is not being
/// baked.
pub(crate) fn start_impostor_bakes(
    mut commands: Commands,
    pools: Res<Assets<TreePool>>,
    mut bakes: ResMut<ImpostorBakes>,
    mut images: ResMut<Assets<Image>>,
    mut bake_materials: ResMut<Assets<ImpostorBakeMaterial>>,
    resolution: Res<ImpostorResolution>,
) {
    for (pool_id, pool) in pools.iter() {
        if !pool.lod.distances.impostor.is_finite() {
            continue;
        }
        for (index, variant) in pool.variants.iter().enumerate() {
            let busy = bakes
                .jobs
                .iter()
                .any(|j| j.pool == pool_id && j.variant == index);
            if variant.impostor.is_some() || busy || bakes.is_settled(pool_id, index) {
                continue;
            }
            if bakes.jobs.len() >= MAX_CONCURRENT_BAKES {
                return;
            }
            let tile_pixels = resolution.tile_pixels();
            let target = images.add(Image::new_target_texture(
                IMPOSTOR_VIEWS * tile_pixels,
                2 * tile_pixels,
                TextureFormat::Rgba8Unorm,
                Some(TextureFormat::Rgba8UnormSrgb),
            ));
            let frame =
                ImpostorFrame::new(variant.height, variant.radius, pool.lod.impostor_elevation);
            let slot = (0..MAX_CONCURRENT_BAKES)
                .find(|slot| bakes.jobs.iter().all(|job| job.slot != *slot))
                .expect("the concurrent bake limit leaves a free slot");
            // Neutral grey: the colours of a look are a tint on the finished picture
            // (`ImpostorMaterial::tint`), so one picture serves every look and a recolouring
            // needs no new bake.
            let grey = LinearRgba::rgb(NEUTRAL_GREY, NEUTRAL_GREY, NEUTRAL_GREY);
            let materials = BakeMaterials {
                wood_colour: bake_materials.add(ImpostorBakeMaterial::colour(grey)),
                leaf_colour: bake_materials.add(ImpostorBakeMaterial::colour(grey)),
                wood_surface: bake_materials.add(ImpostorBakeMaterial::surface(grey, 0.0)),
                leaf_surface: bake_materials.add(ImpostorBakeMaterial::surface(grey, 1.0)),
            };
            let scene = spawn_scene(&mut commands, variant, &frame, &target, &materials, slot);
            bakes.jobs.push(Job {
                slot,
                pool: pool_id,
                variant: index,
                frame,
                target,
                target_ready: AtomicBool::new(false),
                tile_pixels,
                scene,
                frames: 0,
                capture: None,
                attempts: 0,
            });
        }
    }
}

/// Spawn the copies and the cameras of one variant. Returns every entity.
fn spawn_scene(
    commands: &mut Commands,
    variant: &PoolVariant,
    frame: &ImpostorFrame,
    target: &Handle<Image>,
    materials: &BakeMaterials,
    slot: usize,
) -> Vec<Entity> {
    let mut scene = Vec::new();
    let views = IMPOSTOR_VIEWS as f32;
    let origin = BAKE_ORIGIN + Vec3::X * (slot as f32 * (views + 1.0) * TILE_WORLD_SIZE);
    let scale = TILE_WORLD_SIZE / frame.view.max_element().max(0.001);
    let tile = frame.view * scale;
    let toward = frame.toward_camera();
    let up = toward.cross(Vec3::X);
    let layers = RenderLayers::layer(BAKE_LAYER);

    for view in 0..IMPOSTOR_VIEWS {
        let yaw = view as f32 / views * TAU;
        let x = (view as f32 + 0.5 - views * 0.5) * tile.x;
        for (row_y, wood, leaf) in [
            (0.5, &materials.wood_colour, &materials.leaf_colour),
            (-0.5, &materials.wood_surface, &materials.leaf_surface),
        ] {
            let spot = origin + Vec3::X * x + up * (row_y * tile.y);
            let turned = Transform::from_translation(spot)
                .with_rotation(Quat::from_rotation_y(-yaw))
                .with_scale(Vec3::splat(scale));
            scene.push(
                commands
                    .spawn((
                        Mesh3d(variant.lods[1].clone()),
                        MeshMaterial3d(wood.clone()),
                        turned,
                        layers.clone(),
                    ))
                    .id(),
            );
            if let Some(leaves) = &variant.leaves[1] {
                scene.push(
                    commands
                        .spawn((
                            Mesh3d(leaves.clone()),
                            MeshMaterial3d(leaf.clone()),
                            turned,
                            layers.clone(),
                        ))
                        .id(),
                );
            }
        }
    }
    let look_at = origin + Vec3::Y * (frame.center_y * scale);
    scene.push(
        commands
            .spawn((
                Camera3d::default(),
                Camera {
                    order: -10_000 + slot as isize,
                    clear_color: ClearColorConfig::Custom(Color::NONE),
                    output_mode: CameraOutputMode::Write {
                        blend_state: Some(BlendState::REPLACE),
                        clear_color: ClearColorConfig::Custom(Color::NONE),
                    },
                    ..Default::default()
                },
                RenderTarget::Image(target.clone().into()),
                Projection::Orthographic(OrthographicProjection {
                    scaling_mode: ScalingMode::Fixed {
                        width: views * tile.x,
                        height: 2.0 * tile.y,
                    },
                    ..OrthographicProjection::default_3d()
                }),
                Transform::from_translation(look_at + toward * CAMERA_DISTANCE)
                    .looking_at(look_at, Vec3::Y),
                Msaa::Off,
                Tonemapping::None,
                DebandDither::Disabled,
                layers,
            ))
            .id(),
    );
    scene
}

/// Upload budgets can defer the atlas beyond SETTLE_FRAMES. Bevy skips a
/// screenshot of an absent GPU image without ever sending ScreenshotCaptured.
/// Check the previous render frame during extraction before requesting it.
pub(super) fn check_bake_targets(
    bakes: bevy::render::Extract<Res<ImpostorBakes>>,
    images: Res<bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>>,
) {
    for job in &bakes.jobs {
        job.target_ready
            .store(images.get(job.target.id()).is_some(), Ordering::Relaxed);
    }
}

/// Capture the scenes that have rendered for a few frames.
pub(crate) fn drive_impostor_bakes(
    mut commands: Commands,
    pools: Res<Assets<TreePool>>,
    mut bakes: ResMut<ImpostorBakes>,
) {
    let bakes = &mut *bakes;
    // A pool that is gone takes its jobs with it.
    let mut gone = Vec::new();
    for (index, job) in bakes.jobs.iter_mut().enumerate() {
        if pools.get(job.pool).is_none() {
            gone.push(index);
            continue;
        }
        if job.capture.is_none() && job.target_ready.load(Ordering::Relaxed) {
            job.frames += 1;
            if job.frames >= SETTLE_FRAMES {
                let shot = BakeShot {
                    pool: job.pool,
                    variant: job.variant,
                };
                let entity = commands
                    .spawn((Screenshot::image(job.target.clone()), shot))
                    .observe(finish_bake)
                    .id();
                job.capture = Some(entity);
            }
        }
    }
    for index in gone.into_iter().rev() {
        let job = bakes.jobs.remove(index);
        for entity in job.scene {
            commands.entity(entity).despawn();
        }
    }
}

/// A capture came back: keep it if it has a tree in it, otherwise ask again.
#[allow(clippy::too_many_arguments)]
fn finish_bake(
    captured: On<ScreenshotCaptured>,
    shots: Query<&BakeShot>,
    mut bake_meshes: Query<&mut MeshMaterial3d<ImpostorBakeMaterial>>,
    mut commands: Commands,
    mut bakes: ResMut<ImpostorBakes>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ImpostorMaterial>>,
    mut pools: ResMut<Assets<TreePool>>,
    mut baked: ResMut<ImpostorsBaked>,
    wind: Res<FloraWindBuffer>,
    recolors: Res<PoolRecolors>,
) {
    let Ok(shot) = shots.get(captured.entity) else {
        return;
    };
    let bakes = &mut *bakes;
    let Some(index) = bakes
        .jobs
        .iter()
        .position(|j| j.pool == shot.pool && j.variant == shot.variant)
    else {
        return;
    };

    let image = &captured.image;
    let tile_pixels = bakes.jobs[index].tile_pixels;
    let (width, height) = (IMPOSTOR_VIEWS * tile_pixels, 2 * tile_pixels);
    // Bytes in the colour row; the surface row follows it.
    let row = (width * tile_pixels * 4) as usize;
    let pixels = image
        .data
        .as_deref()
        .filter(|data| data.len() == (width * height * 4) as usize);
    // A tree is there if the colour row has one: the surface row's alpha is translucency.
    let covered = pixels.map_or(0, |data| {
        data[..row]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] >= 128)
            .count()
    });
    let enough = covered as f32 >= MIN_COVERAGE * (width * tile_pixels) as f32;

    let job = &mut bakes.jobs[index];
    if !enough {
        job.attempts += 1;
        if job.attempts < MAX_ATTEMPTS {
            // A mesh can become visible before its GPU upload finishes. Bevy
            // 0.20 can skip its material specialization in that frame. Requeue
            // the bake geometry before photographing the same scene again.
            for &entity in &job.scene {
                if let Ok(mut material) = bake_meshes.get_mut(entity) {
                    material.set_changed();
                }
            }
            job.capture = None;
            job.frames = SETTLE_FRAMES.saturating_sub(2);
            return;
        }
        warn!(
            "bevy_flora: no impostor for variant {} of a tree pool: {MAX_ATTEMPTS} captures of its baking scene came back empty",
            job.variant
        );
    }

    let job = bakes.jobs.remove(index);
    for entity in &job.scene {
        commands.entity(*entity).despawn();
    }
    bakes.settled.insert((job.pool, job.variant));
    if let (true, Some(pixels)) = (enough, pixels)
        && let Some(mut pool) = pools.get_mut(job.pool)
    {
        let albedo = images.add(atlas_image(&pixels[..row], width, tile_pixels));
        let surface = images.add(surface_image(
            &linearize_surface(&pixels[row..]),
            &pixels[..row],
            width,
            tile_pixels,
        ));
        // The pictures are neutral grey: one material per look tints them to its colours.
        let looks = (0..pool.looks.len() as u32)
            .map(|look| {
                let colors = recolors.colors(job.pool, look, &pool);
                let mut material = ImpostorMaterial::new(
                    albedo.clone(),
                    surface.clone(),
                    IMPOSTOR_VIEWS,
                    pool.params.style,
                    FloraUniform::new(&colors.apply(&pool.params)),
                    &wind,
                    ImpostorTint::new(colors.wood, colors.leaves),
                    colors.unlit,
                );
                // The quad is drawn at the front of the crown: see `ImpostorMaterial::params`.
                material.params.z = pool.variants[job.variant].radius;
                materials.add(material)
            })
            .collect();
        pool.variants[job.variant].impostor = Some(ImpostorAtlas {
            views: IMPOSTOR_VIEWS,
            size: job.frame.size,
            center_y: job.frame.center_y,
            materials: looks,
            quad: meshes.add(job.frame.quad()),
            albedo,
            surface,
        });
    }
    baked.0 += 1;
}
