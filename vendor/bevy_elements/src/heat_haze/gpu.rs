//! Render-world side of the heat haze: one fullscreen pass over the main texture in
//! `Core3dSystems::PostProcess`, before tonemapping, that re-samples the frame through the
//! plume's uv offset.
//!
//! The pass flips the main texture's ping-pong pair (`ViewTarget::post_process_write`), so it runs
//! only while an emitter would draw: with none, the frame is the frame and the ping-pong is not
//! touched. Its bind group is built in the pass, as the precipitation draw's is, because the
//! depth prepass' view and the uniform buffers can be re-created between frames.

use std::sync::atomic::Ordering;

use bevy::anti_alias::contrast_adaptive_sharpening::cas;
use bevy::asset::load_embedded_asset;
use bevy::core_pipeline::prepass::ViewPrepassTextures;
use bevy::core_pipeline::schedule::Core3d;
use bevy::core_pipeline::tonemapping::tonemapping;
use bevy::core_pipeline::{Core3dSystems, FullscreenShader};
use bevy::post_process::bloom::bloom;
use bevy::post_process::motion_blur::motion_blur;
use bevy::prelude::*;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::extract_resource::{ExtractResource, ExtractResourcePlugin};
use bevy::render::render_resource::binding_types::{
    sampler, storage_buffer_read_only_sized, texture_2d, texture_depth_2d, uniform_buffer,
};
use bevy::render::render_resource::{
    BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, CachedRenderPipelineId,
    ColorTargetState, ColorWrites, FilterMode, FragmentState, LoadOp, Operations, PipelineCache,
    RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor, Sampler,
    SamplerBindingType, SamplerDescriptor, ShaderStages, StoreOp, TextureFormat, TextureSampleType,
    UniformBuffer,
};
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::view::Msaa;
use bevy::render::view::{ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms};
use bevy::render::{Render, RenderApp, RenderStartup, RenderSystems};
use bevy::shader::Shader;

use super::{HeatHazeGpu, HeatParams};

/// Marks a view the heat haze draws on; the plugin adds it to every `ElementsCamera`.
#[derive(Component, Clone, Copy, Debug, Default, ExtractComponent)]
#[extract_app(RenderApp)]
pub(crate) struct HeatHazeView;

impl ExtractResource<RenderApp> for HeatHazeGpu {
    type Source = HeatHazeGpu;

    fn extract_resource(source: &Self::Source) -> Self {
        source.clone()
    }
}

#[derive(Resource)]
struct HeatHazePipeline {
    pipeline: CachedRenderPipelineId,
    layout: BindGroupLayoutDescriptor,
    sampler: Sampler,
}

#[derive(Resource, Default)]
struct HeatHazeUniform(UniformBuffer<HeatParams>);

/// The set the heat haze pass runs in, in `Core3dSystems::PostProcess`.
///
/// VAEL: public so a host can order its own fullscreen passes against it. The pass flips the
/// view target's ping-pong pair, and so does every other pass that calls
/// `ViewTarget::post_process_write`; two of them with no order between them can swap source and
/// destination, and the frame that reaches the screen is not the one the chain wrote.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct HeatHazePass;

pub(super) fn plugin(app: &mut App) {
    app.add_plugins((
        ExtractResourcePlugin::<HeatHazeGpu>::default(),
        ExtractComponentPlugin::<HeatHazeView>::default(),
    ));
    // Every `ElementsCamera` is a view the pass draws on.
    app.add_observer(
        |add: On<Add<crate::ElementsCamera>>, mut commands: Commands| {
            commands.entity(add.entity).insert(HeatHazeView);
        },
    );
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render_app
        .init_resource::<HeatHazeUniform>()
        .add_systems(RenderStartup, init_pipeline)
        .add_systems(
            Render,
            prepare_uniform.in_set(RenderSystems::PrepareBindGroups),
        )
        .add_systems(
            Core3d,
            // VAEL: the order is explicit, not cosmetic. `before(tonemapping)` alone left the
            // pass with no order against the passes Bevy registers with no order of their own
            // (`cas`: only after fxaa and smaa) nor against the motion blur; two passes that
            // flip the ping-pong pair with no edge between them swap source and destination and
            // the frame that reaches the screen is not the one the chain wrote. The haze goes
            // after the motion blur and before the bloom, so the bloom reads the refracted
            // frame, and before every pass Bevy runs after tonemapping. Measured in Vael on
            // 2026-12-08: with a fire on screen a quarter of the night frames came out darker
            // and warmer, the main world the same from frame to frame; with no emitter, or
            // with no depth prepass for the pass to read, the image held still.
            draw.in_set(Core3dSystems::PostProcess)
                .in_set(HeatHazePass)
                .after(motion_blur)
                .before(bloom)
                .before(tonemapping)
                .before(cas),
        );
}

fn heat_haze_layout() -> BindGroupLayoutDescriptor {
    BindGroupLayoutDescriptor::new(
        "elements_heat_haze",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                uniform_buffer::<ViewUniform>(true),
                uniform_buffer::<HeatParams>(false),
                storage_buffer_read_only_sized(false, None),
                texture_depth_2d(),
                sampler(SamplerBindingType::Filtering),
                texture_2d(TextureSampleType::Float { filterable: true }),
            ),
        ),
    )
}

fn init_pipeline(
    mut commands: Commands,
    assets: Res<AssetServer>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    fullscreen: Res<FullscreenShader>,
) {
    let layout = heat_haze_layout();
    let shader: Handle<Shader> = load_embedded_asset!(assets.as_ref(), "haze.wesl");
    let pipeline = cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some("elements_heat_haze".into()),
        layout: vec![layout.clone()],
        vertex: fullscreen.to_vertex_state(),
        fragment: Some(FragmentState {
            shader,
            entry_point: Some("heat_haze".into()),
            targets: vec![Some(ColorTargetState {
                // `ElementsCamera` requires `Hdr`, so the main texture is linear `Rgba16Float`.
                format: TextureFormat::Rgba16Float,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    });
    let sampler = device.create_sampler(&SamplerDescriptor {
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });
    commands.insert_resource(HeatHazePipeline {
        pipeline,
        layout,
        sampler,
    });
}

fn prepare_uniform(
    gpu: Option<Res<HeatHazeGpu>>,
    mut uniform: ResMut<HeatHazeUniform>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    let Some(gpu) = gpu else {
        return;
    };
    uniform.0.set(gpu.params);
    uniform.0.write_buffer(&device, &queue);
}

#[allow(clippy::too_many_arguments)]
fn draw(
    view: ViewQuery<(
        &ViewTarget,
        &ViewUniformOffset,
        &ViewPrepassTextures,
        &Msaa,
        &HeatHazeView,
    )>,
    gpu: Option<Res<HeatHazeGpu>>,
    pipeline: Option<Res<HeatHazePipeline>>,
    uniform: Res<HeatHazeUniform>,
    view_uniforms: Res<ViewUniforms>,
    buffers: Res<bevy::render::render_asset::RenderAssets<bevy::render::storage::GpuShaderBuffer>>,
    cache: Res<PipelineCache>,
    mut ctx: RenderContext,
    mut warned: Local<bool>,
) {
    let (Some(gpu), Some(pipeline)) = (gpu, pipeline) else {
        return;
    };
    if !gpu.active {
        return;
    }
    let (target, offset, prepass, msaa, _) = view.into_inner();
    // The pass binds the depth prepass single-sampled and samples the main texture, so a view
    // with MSAA on (an `ElementsCamera::bare` camera keeps Bevy's default) would fail validation
    // and take the render world down. Skipped, with one line saying so, as the clouds' and the
    // precipitation's draws are.
    if *msaa != Msaa::Off || target.main_texture_format() != TextureFormat::Rgba16Float {
        if !*warned {
            warn!(
                "heat haze is not drawn on a view with {msaa:?} or a {:?} target; it needs Msaa::Off and an HDR camera",
                target.main_texture_format()
            );
            *warned = true;
        }
        return;
    }
    let Some(render) = cache.get_render_pipeline(pipeline.pipeline) else {
        return;
    };
    let (Some(view_binding), Some(params), Some(depth)) = (
        view_uniforms.uniforms.binding(),
        uniform.0.binding(),
        prepass.depth_only_view(),
    ) else {
        return;
    };
    let Some(emitters) = buffers.get(&gpu.emitters) else {
        return;
    };
    let post = target.post_process_write();
    let group = ctx.render_device().create_bind_group(
        "elements_heat_haze",
        &cache.get_bind_group_layout(&pipeline.layout),
        &BindGroupEntries::sequential((
            view_binding,
            params,
            emitters.buffer.as_entire_buffer_binding(),
            depth,
            &pipeline.sampler,
            post.source,
        )),
    );
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let mut pass = ctx
        .command_encoder()
        .begin_render_pass(&RenderPassDescriptor {
            label: Some("elements_heat_haze"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: post.destination,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    let span = diagnostics.pass_span(&mut pass, "elements_heat_haze");
    pass.set_pipeline(render);
    pass.set_bind_group(0, &group, &[offset.offset]);
    pass.draw(0..3, 0..1);
    span.end(&mut pass);
    gpu.dispatched.fetch_add(1, Ordering::Relaxed);
    gpu.uploaded.store(gpu.params.counts.x, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use bevy::render::render_resource::{BindingType, BufferBindingType};

    use super::*;

    /// The pass's layout matches `haze.wesl`'s bindings: the view, its parameters, the emitters'
    /// storage buffer, the depth prepass, a sampler and the source texture.
    #[test]
    fn the_layout_matches_the_shader() {
        let entries = heat_haze_layout().entries;
        assert_eq!(entries.len(), 6);
        for (index, entry) in entries.iter().enumerate() {
            assert_eq!(entry.binding, index as u32);
        }
        assert!(matches!(
            entries[0].ty,
            BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: true,
                ..
            }
        ));
        assert!(matches!(
            entries[2].ty,
            BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                ..
            }
        ));
        assert!(matches!(
            entries[3].ty,
            BindingType::Texture {
                sample_type: TextureSampleType::Depth,
                ..
            }
        ));
        assert!(matches!(
            entries[4].ty,
            BindingType::Sampler(SamplerBindingType::Filtering)
        ));
        assert!(matches!(
            entries[5].ty,
            BindingType::Texture {
                sample_type: TextureSampleType::Float { filterable: true },
                ..
            }
        ));
    }
}
