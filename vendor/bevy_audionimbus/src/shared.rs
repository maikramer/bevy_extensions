//! State the game thread publishes for the audio thread, without locks.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use arc_swap::ArcSwap;
use bevy::prelude::*;

/// An `f32` behind an [`AtomicU32`].
#[derive(Debug, Default)]
pub(crate) struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub(crate) fn new(value: f32) -> Self {
        Self(AtomicU32::new(value.to_bits()))
    }

    pub(crate) fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    pub(crate) fn store(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }
}

/// A [`Vec3`] behind three atomics.
///
/// The components are written one after the other, so a reader can see a vector half of one
/// frame and half of the next. Frames are milliseconds apart and every user of it interpolates,
/// so that is inaudible — and it keeps the audio thread free of locks.
#[derive(Debug, Default)]
pub(crate) struct AtomicVec3([AtomicF32; 3]);

impl AtomicVec3 {
    pub(crate) fn new(value: Vec3) -> Self {
        Self(value.to_array().map(AtomicF32::new))
    }

    pub(crate) fn load(&self) -> Vec3 {
        Vec3::new(self.0[0].load(), self.0[1].load(), self.0[2].load())
    }

    pub(crate) fn store(&self, value: Vec3) {
        for (slot, v) in self.0.iter().zip(value.to_array()) {
            slot.store(v);
        }
    }
}

/// Per-source values the audio thread reads every frame.
#[derive(Debug)]
pub(crate) struct SourceState {
    pub(crate) entity: Entity,
    /// Unit vector from the listener to the source, in the listener's frame
    /// (x right, y up, −z ahead — Bevy's and Steam Audio's convention alike).
    pub(crate) direction: AtomicVec3,
    pub(crate) direct_gain: AtomicF32,
    pub(crate) reflections_gain: AtomicF32,
    pub(crate) spatial_blend: AtomicF32,
    pub(crate) bilinear: AtomicBool,
    pub(crate) reflections: AtomicBool,
    /// Which direct-effect terms the source asked for ([`DirectTerms`] bits). The simulation
    /// reports some terms whether asked or not — transmission at 1, which would let an occluded
    /// sound through at full level — so the processor drops what is not wanted.
    pub(crate) direct_terms: AtomicU8,
    /// Whether the source is part of the published simulation set. A source that is not stays
    /// silent: until it has been simulated once nobody knows how loud it is.
    pub(crate) active: AtomicBool,
}

impl SourceState {
    pub(crate) fn new(entity: Entity) -> Self {
        Self {
            entity,
            direction: AtomicVec3::new(Vec3::NEG_Z),
            direct_gain: AtomicF32::new(1.0),
            reflections_gain: AtomicF32::new(1.0),
            spatial_blend: AtomicF32::new(1.0),
            bilinear: AtomicBool::new(true),
            reflections: AtomicBool::new(false),
            direct_terms: AtomicU8::new(DirectTerms::ALL),
            active: AtomicBool::new(false),
        }
    }
}

/// The listener's orientation, which the ambisonic impulse responses are decoded against.
#[derive(Debug)]
pub(crate) struct ListenerState {
    pub(crate) right: AtomicVec3,
    pub(crate) up: AtomicVec3,
    pub(crate) ahead: AtomicVec3,
    pub(crate) origin: AtomicVec3,
}

impl Default for ListenerState {
    fn default() -> Self {
        Self {
            right: AtomicVec3::new(Vec3::X),
            up: AtomicVec3::new(Vec3::Y),
            ahead: AtomicVec3::new(Vec3::NEG_Z),
            origin: AtomicVec3::new(Vec3::ZERO),
        }
    }
}

impl ListenerState {
    pub(crate) fn store(&self, transform: &GlobalTransform) {
        self.right.store(transform.right().into());
        self.up.store(transform.up().into());
        self.ahead.store(transform.forward().into());
        self.origin.store(transform.translation());
    }

    pub(crate) fn coordinate_system(&self) -> audionimbus::CoordinateSystem {
        audionimbus::CoordinateSystem {
            right: point(self.right.load()),
            up: point(self.up.load()),
            ahead: point(self.ahead.load()),
            origin: point(self.origin.load()),
        }
    }
}

/// A Bevy vector as a Steam Audio one. Both are right-handed with y up and −z ahead, so this is
/// a plain copy.
pub(crate) fn point(v: Vec3) -> audionimbus::Point {
    audionimbus::Point::new(v.x, v.y, v.z)
}

/// The Steam Audio frame of a Bevy transform.
pub(crate) fn coordinate_system(transform: &GlobalTransform) -> audionimbus::CoordinateSystem {
    audionimbus::CoordinateSystem {
        right: point(transform.right().into()),
        up: point(transform.up().into()),
        ahead: point(transform.forward().into()),
        origin: point(transform.translation()),
    }
}

pub(crate) type SharedSource = Arc<SourceState>;
pub(crate) type SharedListener = Arc<ListenerState>;

/// Every source the simulator knows, by entity, for processors that look their source up by
/// entity instead of holding it (a Firewheel node on a pooled sampler, rebound per sound).
///
/// The game thread publishes a new map whenever a source is registered or removed and keeps the
/// superseded maps alive for a while, like the simulation threads do with their results, so the
/// audio thread never frees one.
pub(crate) type SourceRegistry = Arc<ArcSwap<HashMap<Entity, SharedSource>>>;

/// One frame's copy of a [`SourceState`], read once at the start of the frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SourceView {
    pub(crate) entity: Entity,
    pub(crate) direction: Vec3,
    pub(crate) direct_gain: f32,
    pub(crate) reflections_gain: f32,
    pub(crate) spatial_blend: f32,
    pub(crate) bilinear: bool,
    pub(crate) reflections: bool,
    pub(crate) direct_terms: u8,
    pub(crate) active: bool,
}

impl SourceView {
    pub(crate) fn load(state: &SourceState) -> Self {
        Self {
            entity: state.entity,
            direction: state.direction.load(),
            direct_gain: state.direct_gain.load(),
            reflections_gain: state.reflections_gain.load(),
            spatial_blend: state.spatial_blend.load(),
            bilinear: state.bilinear.load(Ordering::Relaxed),
            reflections: state.reflections.load(Ordering::Relaxed),
            direct_terms: state.direct_terms.load(Ordering::Relaxed),
            active: state.active.load(Ordering::Relaxed),
        }
    }

    /// A source nobody has published yet: silent.
    pub(crate) fn inactive(entity: Entity) -> Self {
        Self::load(&SourceState::new(entity))
    }
}

/// Bits of [`SourceState::direct_terms`].
pub(crate) struct DirectTerms;

impl DirectTerms {
    pub(crate) const DISTANCE: u8 = 1;
    pub(crate) const AIR: u8 = 2;
    pub(crate) const DIRECTIVITY: u8 = 4;
    pub(crate) const OCCLUSION: u8 = 8;
    pub(crate) const TRANSMISSION: u8 = 16;
    pub(crate) const ALL: u8 = 31;

    /// `params` with every term not in `terms` removed.
    pub(crate) fn filter(
        terms: u8,
        mut params: audionimbus::DirectEffectParams,
    ) -> audionimbus::DirectEffectParams {
        if terms & Self::DISTANCE == 0 {
            params.distance_attenuation = None;
        }
        if terms & Self::AIR == 0 {
            params.air_absorption = None;
        }
        if terms & Self::DIRECTIVITY == 0 {
            params.directivity = None;
        }
        if terms & Self::OCCLUSION == 0 {
            params.occlusion = None;
            params.transmission = None;
        }
        if terms & Self::TRANSMISSION == 0 {
            params.transmission = None;
        }
        params
    }
}
