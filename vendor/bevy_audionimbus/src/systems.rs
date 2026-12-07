//! Keeping the simulator in step with the ECS.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use audionimbus::dynamic::{
    SimulationInputs, SimulationParameters, SimulationSharedInputs, Source,
};
use audionimbus::{ConvolutionParameters, ReflectionsSharedInputs, SimulationFlags};
use bevy::prelude::*;

use crate::engine::{RegisteredSource, SteamAudio};
use crate::shared::{SourceState, coordinate_system};
use crate::sim::{Command, Frame, SourceFrame};
use crate::source::{SpatialListener, SpatialSource, SpatialSourceHandle};

/// Gives every new [`SpatialSource`] its [`SpatialSourceHandle`] straight away, so a backend can
/// pick it up in the same frame.
pub(crate) fn insert_source_handle(
    add: On<Add<SpatialSource>>,
    handles: Query<(), With<SpatialSourceHandle>>,
    mut commands: Commands,
) {
    if handles.contains(add.entity) {
        return;
    }
    commands
        .entity(add.entity)
        .insert(SpatialSourceHandle(Arc::new(SourceState::new(add.entity))));
}

/// Takes a removed [`SpatialSource`] out of the simulator; its processors fall silent.
pub(crate) fn remove_source(remove: On<Remove<SpatialSource>>, mut engine: ResMut<SteamAudio>) {
    engine.unregister_source(remove.entity);
}

/// Creates the simulator sources of new [`SpatialSource`]s, and recreates those whose
/// reflections flag changed (Steam Audio fixes a source's simulation kinds at creation).
pub(crate) fn register_sources(
    mut engine: ResMut<SteamAudio>,
    query: Query<(Entity, &SpatialSource, &SpatialSourceHandle)>,
) {
    let reflections_enabled = engine.reflections_enabled();
    for (entity, source, handle) in &query {
        let reflections = source.reflections && reflections_enabled;
        if engine
            .sources
            .get(&entity)
            .is_some_and(|registered| registered.reflections == reflections)
        {
            continue;
        }
        let mut flags = SimulationFlags::DIRECT;
        if reflections {
            flags |= SimulationFlags::REFLECTIONS;
        }
        match Source::try_new(&engine.simulator, flags) {
            Ok(created) => {
                // Replaces any previous source of the entity on the simulation thread.
                engine
                    .simulation
                    .command(Command::AddSource(entity, created));
                engine.sources.insert(
                    entity,
                    RegisteredSource {
                        state: handle.0.clone(),
                        reflections,
                    },
                );
                engine.registry_dirty = true;
            }
            Err(error) => error!("Steam Audio source for {entity}: {error}"),
        }
    }
    // Removals since the last frame land here too, so despawning many sources at once swaps the
    // registry once.
    if engine.registry_dirty {
        engine.publish_registry();
    }
}

/// Publishes the listener and all sources to the simulation threads, and the per-source values
/// (direction, gains) to the processors.
pub(crate) fn publish(
    engine: Res<SteamAudio>,
    listeners: Query<&GlobalTransform, With<SpatialListener>>,
    sources: Query<(Entity, &SpatialSource, &GlobalTransform)>,
) {
    let mut listeners = listeners.iter();
    let Some(listener) = listeners.next() else {
        return;
    };
    if listeners.next().is_some() {
        warn_once!("more than one SpatialListener; Steam Audio hears through the first one");
    }
    engine.factory.listener.store(listener);
    let to_listener = listener.affine().inverse();
    let listener_position = listener.translation();

    let settings = &engine.factory.settings;
    let mut shared = SimulationSharedInputs::new(coordinate_system(listener));
    if let Some(reflections) = &settings.reflections {
        shared = shared.with_reflections(ReflectionsSharedInputs {
            num_rays: reflections.num_rays,
            num_bounces: reflections.num_bounces,
            duration: reflections.duration,
            order: reflections.ambisonics_order,
            irradiance_min_distance: reflections.irradiance_min_distance,
        });
    }

    // Steam Audio simulates reflections for at most `max_sources` sources and ignores the rest
    // arbitrarily (printing a warning every pass); give them to the nearest ones instead.
    let reflection_budget = settings
        .reflections
        .as_ref()
        .map_or(0, |reflections| reflections.max_sources as usize);
    let mut reflecting: Vec<(f32, Entity)> = sources
        .iter()
        .filter(|(entity, _, _)| {
            engine
                .sources
                .get(entity)
                .is_some_and(|registered| registered.reflections)
        })
        .map(|(entity, _, transform)| {
            (
                transform.translation().distance_squared(listener_position),
                entity,
            )
        })
        .collect();
    if reflecting.len() > reflection_budget {
        reflecting.select_nth_unstable_by(reflection_budget, |a, b| a.0.total_cmp(&b.0));
        reflecting.truncate(reflection_budget);
    }

    let mut frame = Frame {
        shared,
        sources: Vec::with_capacity(engine.sources.len()),
    };
    for (entity, source, transform) in &sources {
        let Some(registered) = engine.sources.get(&entity) else {
            continue;
        };
        let reflections = registered.reflections && reflecting.iter().any(|(_, e)| *e == entity);
        let state = &registered.state;
        let relative = to_listener.transform_point3(transform.translation());
        state
            .direction
            .store(relative.try_normalize().unwrap_or(Vec3::NEG_Z));
        state.direct_gain.store(source.direct_gain.max(0.0));
        state
            .reflections_gain
            .store(source.reflections_gain.max(0.0));
        state.spatial_blend.store(source.spatial_blend);
        state
            .bilinear
            .store(source.bilinear_hrtf, Ordering::Relaxed);
        state.reflections.store(reflections, Ordering::Relaxed);
        state
            .direct_terms
            .store(source.direct_terms(), Ordering::Relaxed);
        state.active.store(true, Ordering::Relaxed);

        let mut source = source.clone();
        source.occlusion = source.occlusion.capped(settings.max_occlusion_samples);
        frame.sources.push(SourceFrame {
            entity,
            inputs: SimulationInputs {
                source: coordinate_system(transform),
                parameters: SimulationParameters {
                    direct: Some(source.direct_parameters()),
                    reflections: reflections.then(|| ConvolutionParameters::default().into()),
                    ..Default::default()
                },
            },
            reflections,
        });
    }
    engine.simulation.publish(frame);
}

impl SteamAudio {
    pub(crate) fn unregister_source(&mut self, entity: Entity) {
        if let Some(registered) = self.sources.remove(&entity) {
            registered.state.active.store(false, Ordering::Relaxed);
            self.simulation.command(Command::RemoveSource(entity));
            self.registry_dirty = true;
        }
    }
}
