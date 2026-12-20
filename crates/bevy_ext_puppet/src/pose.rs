//! Animation ⇄ physics pose exchange.
//!
//! * [`capture_targets`] runs after the animation and before transform
//!   propagation: it reads the animated bone locals and composes the target
//!   world pose of every part (what the muscles and pins chase).
//! * [`write_back_pose`] then blends the animated pose with the simulated
//!   bodies by [`PuppetBlend`] and writes the result into the bone locals.
//!
//! Bones that no animation drives keep the value we wrote last frame; the
//! capture recognises each channel it wrote and keeps the last
//! animated local instead, so an unanimated rig still has its rest pose as
//! target instead of chasing its own physics.

use avian3d::prelude::*;
use bevy::math::Affine3A;
use bevy::prelude::*;

use crate::part::{PART_COUNT, PuppetPart};
use crate::rig::{PuppetConfig, PuppetRig};
use crate::state::{PuppetMode, PuppetState};

/// Target (animated) pose of every part, in world space.
#[derive(Component, Clone, Debug)]
pub struct PuppetTargets {
    pub world_pos: [Vec3; PART_COUNT],
    pub world_rot: [Quat; PART_COUNT],
    /// Target rotation of each part relative to its parent part.
    pub local: [Quat; PART_COUNT],
    /// Velocity of the segment centre of mass, as expected by Avian.
    pub lin_vel: [Vec3; PART_COUNT],
    pub ang_vel: [Vec3; PART_COUNT],
    pub(crate) prev_pos: [Vec3; PART_COUNT],
    pub(crate) prev_rot: [Quat; PART_COUNT],
    pub(crate) anim_local: [Transform; PART_COUNT],
    pub(crate) written: [Option<Transform>; PART_COUNT],
    pub(crate) global_scale: [Vec3; PART_COUNT],
    pub(crate) initialized: bool,
    shown: Option<Box<DisplayedPose>>,
    recovery: Option<Box<RecoveryPose>>,
}

impl Default for PuppetTargets {
    fn default() -> Self {
        Self {
            world_pos: [Vec3::ZERO; PART_COUNT],
            world_rot: [Quat::IDENTITY; PART_COUNT],
            local: [Quat::IDENTITY; PART_COUNT],
            lin_vel: [Vec3::ZERO; PART_COUNT],
            ang_vel: [Vec3::ZERO; PART_COUNT],
            prev_pos: [Vec3::ZERO; PART_COUNT],
            prev_rot: [Quat::IDENTITY; PART_COUNT],
            anim_local: [Transform::IDENTITY; PART_COUNT],
            written: [None; PART_COUNT],
            global_scale: [Vec3::ONE; PART_COUNT],
            initialized: false,
            shown: None,
            recovery: None,
        }
    }
}

impl PuppetTargets {
    /// Recover channels still owned by the previous physics write. A clip
    /// can key rotation without touching translation (or vice versa).
    pub(crate) fn animated_local(&self, part: PuppetPart, mut current: Transform) -> Transform {
        let i = part.index();
        if let Some(written) = self.written[i] {
            if current.rotation == written.rotation {
                current.rotation = self.anim_local[i].rotation;
            }
            if current.translation == written.translation {
                current.translation = self.anim_local[i].translation;
            }
        }
        current
    }

    #[inline]
    pub fn pos(&self, part: PuppetPart) -> Vec3 {
        self.world_pos[part.index()]
    }
    #[inline]
    pub fn rot(&self, part: PuppetPart) -> Quat {
        self.world_rot[part.index()]
    }
}

/// How much of each part the player sees from physics (1) versus animation (0).
#[derive(Component, Clone, Debug, Reflect)]
#[reflect(Component, Default)]
pub struct PuppetBlend {
    pub physics_weight: [f32; PART_COUNT],
}

impl Default for PuppetBlend {
    fn default() -> Self {
        Self {
            physics_weight: [0.0; PART_COUNT],
        }
    }
}

impl PuppetBlend {
    pub fn any(&self) -> bool {
        self.physics_weight.iter().any(|w| *w > 1e-3)
    }
}

/// World affine of the puppet root (its parent's global × its local).
fn root_affine(
    root: Entity,
    local: Option<&Transform>,
    parents: &Query<&ChildOf>,
    gts: &Query<&GlobalTransform>,
) -> Affine3A {
    let local = local.map(|t| t.compute_affine()).unwrap_or_default();
    match parents.get(root).ok().and_then(|p| gts.get(p.parent()).ok()) {
        Some(parent) => parent.affine() * local,
        None => local,
    }
}

/// Captures the animated target pose of every built puppet.
pub fn capture_targets(
    time: Res<Time>,
    mut puppets: Query<(Entity, Ref<PuppetRig>, &mut PuppetTargets)>,
    mut velocities: Query<(&mut LinearVelocity, &mut AngularVelocity)>,
    transforms: Query<&Transform>,
    parents: Query<&ChildOf>,
    gts: Query<&GlobalTransform>,
) {
    let dt = time.delta_secs();
    for (root, rig, mut targets) in &mut puppets {
        let targets = &mut *targets;
        // Pass 1: the animated local of every part bone.
        for part in PuppetPart::ALL {
            let i = part.index();
            let Ok(t) = transforms.get(rig.parts[i].bone) else { continue };
            targets.anim_local[i] = targets.animated_local(part, *t);
        }
        // Pass 2: compose world targets along each bone path.
        let root_aff = root_affine(root, transforms.get(root).ok(), &parents, &gts);
        for part in PuppetPart::ALL {
            let i = part.index();
            let mut aff = root_aff;
            for (e, tag) in &rig.parts[i].path {
                let local = match tag {
                    Some(p) => targets.anim_local[p.index()],
                    None => transforms.get(*e).copied().unwrap_or_default(),
                };
                aff *= local.compute_affine();
            }
            let (s, r, t) = aff.to_scale_rotation_translation();
            targets.global_scale[i] = s;
            targets.world_pos[i] = t;
            targets.world_rot[i] = r.normalize();
        }
        // On demand, the last propagated bone globals are the previous
        // animation sample. A newly spawned skeleton has no such history.
        // Reject teleports as a unit before computing any per-limb velocities.
        let first = rig.is_added();
        let inherit = first && dt > 1e-5 && dt <= 0.1
            && gts.get(rig.part(PuppetPart::Pelvis).bone).is_ok_and(|prev| {
                let travel = prev.translation().distance(targets.pos(PuppetPart::Pelvis));
                travel <= (dt * 16.0).min(0.6)
                    && gts.get(rig.part(PuppetPart::Head).bone).is_ok_and(|head| {
                        head.translation().distance(prev.translation()) > 0.12 * rig.height
                    })
            });
        for part in PuppetPart::ALL {
            let i = part.index();
            if inherit && let Ok(prev) = gts.get(rig.parts[i].bone) {
                targets.prev_pos[i] = prev.translation();
                targets.prev_rot[i] = prev.rotation();
            }
            if let Some(p) = part.parent() {
                targets.local[i] =
                    (targets.world_rot[p.index()].inverse() * targets.world_rot[i]).normalize();
            }
            if dt > 0.0 && targets.initialized {
                // A rotating limb has a moving mass centre even when the
                // proximal joint is stationary. Difference the offsets before
                // adding world translation to retain precision far from zero.
                let offset = rig.parts[i].com_local;
                let swing = targets.world_rot[i] * offset - targets.prev_rot[i] * offset;
                let raw_lin = (targets.world_pos[i] - targets.prev_pos[i] + swing) / dt;
                targets.lin_vel[i] = if raw_lin.is_finite() {
                    raw_lin.clamp_length_max(20.0)
                } else {
                    Vec3::ZERO
                };
                let dq = (targets.world_rot[i] * targets.prev_rot[i].inverse()).normalize();
                let raw_ang = shortest(dq).to_scaled_axis() / dt;
                targets.ang_vel[i] = if raw_ang.is_finite() {
                    raw_ang.clamp_length_max(30.0)
                } else {
                    Vec3::ZERO
                };
            }
            if first && let Ok((mut v, mut w)) = velocities.get_mut(rig.parts[i].body) {
                // A discontinuous clip change must not launch a limb.
                let base = targets.lin_vel[PuppetPart::Pelvis.index()];
                let relative = (targets.lin_vel[i] - base).clamp_length_max(7.0);
                targets.lin_vel[i] = base + relative;
                targets.ang_vel[i] = targets.ang_vel[i].clamp_length_max(14.0);
                v.0 = targets.lin_vel[i];
                w.0 = targets.ang_vel[i];
            }
            targets.prev_pos[i] = targets.world_pos[i];
            targets.prev_rot[i] = targets.world_rot[i];
        }
        targets.initialized = true;
    }
}

/// The same rotation with a non-negative `w` (the short way round).
#[inline]
pub fn shortest(q: Quat) -> Quat {
    if q.w < 0.0 { -q } else { q }
}

/// The physics schedule can advance several times before the next draw.
/// Keep the rotations and pelvis actually written to the mesh, separately
/// from the newer simulated pose and the unmodified animation targets.
#[derive(Clone, Debug)]
struct DisplayedPose {
    rotations: [Quat; PART_COUNT],
    pelvis: Vec3,
}

/// One stable arc per joint, in the actual skeleton hierarchy. Recomputing
/// a world-space shortest arc against a moving ragdoll each frame can flip
/// its sign at 180 degrees, even when both poses are continuous.
#[derive(Clone, Debug)]
struct RecoveryPose {
    offset: [Vec3; PART_COUNT],
    sockets: [Vec3; PART_COUNT],
    pelvis: Vec3,
    ground: Vec3,
    normal: Vec3,
}

impl RecoveryPose {
    fn capture(targets: &PuppetTargets, pelvis: (Vec3, Quat), sense: &crate::sense::PuppetSense) -> Self {
        let shown = targets.shown.as_deref();
        let offset = PuppetPart::ALL.map(|part| {
            let i = part.index();
            let delta = match (part.parent(), shown) {
                (None, _) => {
                    let start = shown.map_or(pelvis.1, |pose| pose.rotations[i]);
                    targets.world_rot[i].inverse() * start
                }
                (Some(parent), Some(pose)) => {
                    // Account for untagged intermediate bones (e.g. clavicles).
                    let relative = pose.rotations[parent.index()].inverse() * pose.rotations[i];
                    targets.local[i].inverse() * relative
                }
                _ => Quat::IDENTITY,
            };
            shortest(delta.normalize()).to_scaled_axis()
        });
        let sockets = std::array::from_fn(|i| {
            let anim = targets.anim_local[i];
            targets.written[i].unwrap_or(anim).translation - anim.translation
        });
        let pelvis = shown.map_or(pelvis.0, |pose| pose.pelvis);
        let ground = sense.lift(sense.flat(pelvis), sense.ground);
        Self { offset, sockets, pelvis, ground, normal: sense.ground_normal }
    }

    // Forward kinematics over the same hierarchy as the skinned mesh,
    // including intermediate bones and model scale. Move the pelvis as
    // one piece so a tucked knee or a heel cannot go through the floor.
    fn fit_ground(
        &self,
        rig: &PuppetRig,
        locals: &mut [Transform; PART_COUNT],
        transforms: &Query<&mut Transform>,
        root: Affine3A,
        parent: Affine3A,
        u: f32,
    ) {
        let mut lowest = f32::INFINITY;
        for bone in &rig.parts {
            let mut aff = root;
            for (e, tag) in &bone.path {
                if let Some(part) = tag {
                    aff *= locals[part.index()].compute_affine();
                } else if let Ok(t) = transforms.get(*e) {
                    aff *= t.compute_affine();
                }
            }
            let origin = Vec3::from(aff.translation) - self.ground;
            if matches!(bone.part, PuppetPart::FootL | PuppetPart::FootR) {
                let (_, rot, _) = aff.to_scale_rotation_translation();
                for c in bone.sole_local {
                    lowest = lowest.min((origin + rot * c).dot(self.normal));
                }
            } else {
                lowest = lowest.min(origin.dot(self.normal) - bone.radius);
            }
        }
        let fade = crate::ik::smooth(u / 0.15) * (1.0 - crate::ik::smooth((u - 0.84) / 0.16));
        let correction = self.normal * (-lowest).clamp(-0.08 * rig.height, 0.25 * rig.height) * fade;
        locals[PuppetPart::Pelvis.index()].translation += parent.inverse().transform_vector3(correction);
    }

    fn local(&self, part: PuppetPart, targets: &PuppetTargets, rig: &PuppetRig, u: f32) -> Transform {
        use PuppetPart::*;
        let i = part.index();
        let mut result = targets.anim_local[i];
        let phase = match part {
            Head | SpineLower | SpineUpper => u / 0.82,
            Pelvis => (u - 0.08) / 0.82,
            _ => u,
        };
        let remain = 1.0 - crate::ik::smooth(phase);
        result.translation += self.sockets[i] * (1.0 - crate::ik::smooth(u / 0.5));
        let from = Quat::from_scaled_axis(self.offset[i] * remain);
        // Pass through a crouch as the trunk comes up, then extend the
        // hips and knees together. Rotate around each bone's own axes.
        let gather = crate::ik::smooth(u / 0.48) * (1.0 - crate::ik::smooth((u - 0.48) / 0.52));
        let bend = match part {
            ThighL | ThighR => 0.85,
            CalfL | CalfR => -1.55,
            FootL | FootR => 0.70,
            SpineLower | SpineUpper => -0.18,
            _ => 0.0,
        };
        let bone = rig.part(part);
        let right = bone.forward_local.cross(bone.up_local).normalize_or(Vec3::X);
        result.rotation = (result.rotation * from * Quat::from_axis_angle(right, gather * bend)).normalize();
        result
    }
}

/// Writes the blended physics pose into the bones.
#[allow(clippy::type_complexity)]
pub fn write_back_pose(
    time: Res<Time>,
    mut puppets: Query<(
        Entity,
        &PuppetRig,
        &mut PuppetTargets,
        &PuppetBlend,
        &PuppetState,
        &PuppetConfig,
        &crate::sense::PuppetSense,
        &crate::behaviour::PuppetRequests,
    )>,
    bodies: Query<(&Position, &Rotation)>,
    shapes: Query<&Collider>,
    mut transforms: Query<&mut Transform>,
    parents: Query<&ChildOf>,
    gts: Query<&GlobalTransform>,
) {
    for (root, rig, mut targets, blend, state, config, sense, requests) in &mut puppets {
        let rising = state.mode == PuppetMode::GettingUp;
        if !rising && targets.recovery.is_some() {
            targets.recovery = None;
        }
        if !blend.any() {
            targets.shown = None;
            // Hand the bones back to the animation (an unanimated rig would
            // otherwise keep the last physical pose).
            for part in PuppetPart::ALL {
                let i = part.index();
                if targets.written[i].is_some() {
                    if let Ok(mut tf) = transforms.get_mut(rig.parts[i].bone) {
                        let animated = targets.animated_local(part, *tf);
                        tf.set_if_neq(animated);
                    }
                    targets.written[i] = None;
                }
            }
            continue;
        }
        if state.mode == PuppetMode::Animated && requests.contact_part.is_some() {
            // Blend the solved joint delta in bone space. A free arm follows
            // its shoulder instead of counter-rotating to stay fixed in world
            // space. Keep the animated sockets, stride and root trajectory.
            targets.shown = None;
            for part in PuppetPart::ALL {
                let i = part.index();
                let mut local = targets.anim_local[i];
                let w = blend.physics_weight[i].clamp(0.0, 1.0);
                if w > 0.0
                    && let Some(parent) = part.parent()
                    && let Ok((_, a)) = bodies.get(rig.part(parent).body)
                    && let Ok((_, b)) = bodies.get(rig.part(part).body)
                {
                    let relative = a.0.inverse() * b.0;
                    let delta = shortest((targets.local[i].inverse() * relative).normalize());
                    let limit = match part {
                        PuppetPart::Head => 0.20,
                        PuppetPart::SpineLower | PuppetPart::SpineUpper => 0.30,
                        _ => 0.48,
                    };
                    if delta.is_finite() {
                        let turn = delta.to_scaled_axis().clamp_length_max(limit) * w;
                        local.rotation = (local.rotation * Quat::from_scaled_axis(turn)).normalize();
                    }
                }
                if let Ok(mut tf) = transforms.get_mut(rig.parts[i].bone) {
                    tf.set_if_neq(local);
                    targets.written[i] = Some(local);
                }
            }
            continue;
        }
        if rising
            && let Ok((p, r)) = bodies.get(rig.part(PuppetPart::Pelvis).body)
        {
            if targets.recovery.is_none() {
                targets.recovery = Some(Box::new(RecoveryPose::capture(&targets, (p.0, r.0), sense)));
                targets.shown = None;
            }
            let u = (state.time_in_mode / config.getup_duration.max(0.05)).clamp(0.0, 1.0);
            let recovery = targets.recovery.as_ref().unwrap();
            let mut locals = PuppetPart::ALL.map(|part| recovery.local(part, &targets, rig, u));
            // The root may have moved on entering GettingUp. Rebase the
            // pelvis once in world space, keeping every child bone local.
            let root_aff = root_affine(root, transforms.get(root).ok(), &parents, &gts);
            let path = &rig.part(PuppetPart::Pelvis).path;
            let mut parent = root_aff;
            for (bone, _) in path.iter().take(path.len().saturating_sub(1)) {
                if let Ok(t) = transforms.get(*bone) {
                    parent *= t.compute_affine();
                }
            }
            let t = crate::ik::smooth((u - 0.10) / 0.86);
            let start = parent.inverse().transform_point3(recovery.pelvis);
            locals[0].translation = start.lerp(locals[0].translation, t);
            recovery.fit_ground(rig, &mut locals, &transforms, root_aff, parent, u);
            for (i, local) in locals.into_iter().enumerate() {
                if let Ok(mut tf) = transforms.get_mut(rig.parts[i].bone) {
                    *tf = local;
                    targets.written[i] = Some(local);
                }
            }
            continue;
        }
        let fall_contacts = state.mode.uses_fall_contacts();
        let mut shown = targets.shown.take().unwrap_or_else(|| Box::new(DisplayedPose {
            rotations: targets.world_rot,
            pelvis: targets.pos(PuppetPart::Pelvis),
        }));
        let dt = time.delta_secs();
        let resting = state.mode == PuppetMode::Down;
        const SOCKET_LIMIT: f32 = 0.22;
        // Falling limbs need to track the solved contact closely enough
        // to keep the skinned hands and feet clear of the landing surface.
        let rate = match state.mode {
            PuppetMode::Down => 5.0,
            PuppetMode::Falling => 40.0,
            _ => 14.0,
        };
        let root_local = transforms.get(root).ok().copied();
        let root_aff = root_affine(root, root_local.as_ref(), &parents, &gts);
        for part in PuppetPart::ALL {
            let i = part.index();
            let w = blend.physics_weight[i].clamp(0.0, 1.0);
            let Ok((pos, rot)) = bodies.get(rig.parts[i].body) else { continue };
            let body_pos = if pos.0.is_finite() {
                pos.0
            } else {
                targets.world_pos[i]
            };
            let body_rot = if rot.0.is_finite() {
                rot.0.normalize()
            } else {
                targets.world_rot[i]
            };
            let mut want_rot = targets.world_rot[i].slerp(body_rot, w).normalize();
            // A fast contact can spin a free limb through a half-turn
            // between draws. Bound the visual step in radians per second,
            // leaving impulses, joint constraints and partial hits intact.
            if w > 0.0 && matches!(state.mode, PuppetMode::Active | PuppetMode::Falling | PuppetMode::Down)
            {
                let prev = shown.rotations[i];
                let angle = prev.angle_between(want_rot);
                let follow = if resting { 1.0 - (-16.0 * dt).exp() } else { 1.0 };
                let fraction = follow.min((rate * dt).min(1.15) / angle.max(1e-6));
                want_rot = prev.slerp(want_rot, fraction).normalize();
            }
            shown.rotations[i] = want_rot;
            let want_pos = targets.world_pos[i].lerp(body_pos, w);
            if part == PuppetPart::Pelvis {
                shown.pelvis = want_pos;
            }
            // Parent affine from the (possibly just rewritten) locals.
            let path = &rig.parts[i].path;
            let mut parent_aff = root_aff;
            for (e, _) in &path[..path.len().saturating_sub(1)] {
                if let Ok(t) = transforms.get(*e) {
                    parent_aff *= t.compute_affine();
                }
            }
            let want = Affine3A::from_scale_rotation_translation(
                targets.global_scale[i],
                want_rot,
                want_pos,
            );
            let (_, r, t) = (parent_aff.inverse() * want).to_scale_rotation_translation();
            let Ok(mut tf) = transforms.get_mut(rig.parts[i].bone) else { continue };
            if r.is_finite() {
                tf.rotation = r.normalize();
            }
            // Follow the solved anchors as well as their rotations, while
            // respecting bone lengths so heavy hits never stretch the skinned
            // mesh like elastic rubber.
            // - While standing/active (`!fall_contacts`), lock closely to the
            //   anatomical bone length (≤ 2.5 cm).
            // - During falls/ragdoll (`fall_contacts`), allow up to 22 cm of
            //   socket compliance so `FallCollider` / `resolve_floor_overlap`
            //   keeps bulky skinned limbs (gloves, boots) above ramps/floors,
            //   while still strictly forbidding infinite elastic stretching.
            if part == PuppetPart::Pelvis {
                if t.is_finite() {
                    tf.translation = t;
                }
            } else {
                let anim_t = targets.anim_local[i].translation;
                let rest_len = anim_t.length();
                let physical = parent_aff.inverse().transform_point3(body_pos);
                let bounded = if physical.is_finite() {
                    if fall_contacts {
                        anim_t + (physical - anim_t).clamp_length_max(SOCKET_LIMIT)
                    } else {
                        let max_dev = (rest_len * 0.06).clamp(0.005, 0.025);
                        let max_len = rest_len * 1.05 + 0.01;
                        (anim_t + (physical - anim_t).clamp_length_max(max_dev))
                            .clamp_length_max(max_len)
                    }
                } else {
                    anim_t
                };
                tf.translation = anim_t.lerp(bounded, w);
            }
            targets.written[i] = Some(*tf);

            // A fast wrist can already be resting on its glove while the
            // displayed rotation is still catching up. Preserve the support
            // plane without snapping the rotation or moving the physical rig.
            if fall_contacts && matches!(part, PuppetPart::HandL | PuppetPart::HandR)
                && body_rot.dot(want_rot).abs() < 0.99999
                && let Ok(shape) = shapes.get(rig.part(part).body)
                && let Some(hull) = shape.shape_scaled().as_support_map()
            {
                let normal = if sense.supported[i] {
                    sense.contact_normals[i].normalize_or(sense.up)
                } else {
                    sense.ground_normal
                };
                let low = |rot: Quat| {
                    let down = rot.inverse() * -normal;
                    -hull.local_support_point(down).dot(down)
                };
                let solved = low(body_rot);
                let floor = sense.lift(sense.flat(sense.body(PuppetPart::Pelvis).pos), sense.ground);
                let gap = (body_pos - floor).dot(normal) + solved;
                let drawn = parent_aff.transform_point3(tf.translation);
                let lift = solved - low(want_rot) + (body_pos - drawn).dot(normal);
                // Allow for a contact that arrived between sensing and drawing.
                let correction = if sense.supported[i] { lift } else { lift - (gap - 0.025 * rig.height).max(0.0) };
                if correction <= 0.0 {
                    continue;
                }
                let offset = parent_aff.inverse().transform_vector3(normal * correction);
                let rest = targets.anim_local[i].translation;
                tf.translation = rest + (tf.translation + offset - rest).clamp_length_max(SOCKET_LIMIT);
                targets.written[i] = Some(*tf);

                // If the wrist reached its socket limit, share the remainder
                // with the forearm. Its other children follow the same offset.
                let moved = parent_aff.transform_point3(tf.translation) - drawn;
                let remaining = (correction - moved.dot(normal)).min(0.025 * rig.height);
                if remaining > 1e-4 {
                    let arm = part.parent().unwrap().index();
                    let path = &rig.parts[arm].path;
                    let mut parent = root_aff;
                    for (e, _) in path.iter().take(path.len().saturating_sub(1)) {
                        if let Ok(t) = transforms.get(*e) {
                            parent *= t.compute_affine();
                        }
                    }
                    if let Ok(mut elbow) = transforms.get_mut(rig.parts[arm].bone) {
                        let rest = targets.anim_local[arm].translation;
                        let shift = parent.inverse().transform_vector3(normal * remaining);
                        elbow.translation = rest + (elbow.translation + shift - rest).clamp_length_max(SOCKET_LIMIT);
                        targets.written[arm] = Some(*elbow);
                    }
                }
            }
        }
        targets.shown = Some(shown);
    }
}
