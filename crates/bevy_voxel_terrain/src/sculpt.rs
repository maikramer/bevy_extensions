//! Runtime sculpt strokes — the live layer of [`crate::field::VoxelField`].
//!
//! `voxel-framework` edits a block grid (`world/voxel_ops.rs`: set/remove a
//! voxel, mining, placement). Here the world is a signed field, so the
//! equivalent operation is a **stroke**: a rounded capsule (a sphere when both
//! ends coincide) that either removes rock ([`ModOp::Subtract`], dig) or adds
//! it ([`ModOp::Union`], fill), appended to the field with
//! [`crate::field::VoxelField::with_live`].
//!
//! A stroke may be *rough*: its radius is perturbed by a smooth 3D value noise
//! so a dug hole reads as broken rock, not as a polished bowl. The noise is a
//! pure function of the world position and the stroke's `seed`, so the same
//! log of strokes always rebuilds the same geometry (the determinism contract
//! of `voxel-framework` #123 and of [`VoxelMod`]).

use bevy::math::Vec3;

use crate::mods::{Bounds3, ModOp, VoxelMod};

/// Largest stroke radius (meters). Bigger than this is a world feature, not a
/// stroke — author it as a `<Cave>`/`<Cliff>`.
pub const MAX_STROKE_RADIUS: f32 = 16.0;
/// Longest capsule segment (meters).
pub const MAX_STROKE_LENGTH: f32 = 32.0;
/// Most roughness accepted (fraction of the radius).
pub const MAX_STROKE_ROUGHNESS: f32 = 0.45;

/// One sculpt stroke: a rounded capsule `a → b` of `radius`.
#[derive(Debug, Clone)]
pub struct SculptMod {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    /// Radius perturbation amplitude, as a fraction of `radius` (0 = smooth).
    pub roughness: f32,
    pub seed: u32,
    pub op: ModOp,
    label: String,
}

impl SculptMod {
    /// A stroke, or `None` when the request is not usable (non-finite, radius
    /// out of `(0, MAX_STROKE_RADIUS]`, segment longer than
    /// [`MAX_STROKE_LENGTH`]). Roughness is clamped to `[0, MAX_STROKE_ROUGHNESS]`.
    pub fn new(a: Vec3, b: Vec3, radius: f32, roughness: f32, seed: u32, op: ModOp) -> Option<Self> {
        if !a.is_finite() || !b.is_finite() || !radius.is_finite() || !roughness.is_finite() {
            return None;
        }
        if radius <= 0.0 || radius > MAX_STROKE_RADIUS || a.distance(b) > MAX_STROKE_LENGTH {
            return None;
        }
        let verb = match op {
            ModOp::Subtract => "dig",
            ModOp::Union => "fill",
        };
        Some(Self {
            a,
            b,
            radius,
            roughness: roughness.clamp(0.0, MAX_STROKE_ROUGHNESS),
            seed,
            op,
            label: format!("sculpt:{verb}"),
        })
    }

    /// A sphere stroke.
    pub fn sphere(center: Vec3, radius: f32, roughness: f32, seed: u32, op: ModOp) -> Option<Self> {
        Self::new(center, center, radius, roughness, seed, op)
    }

    /// True when `other` adds nothing to `self`: same op, and `other`'s
    /// envelope lies inside `self`'s smallest radius. Used to drop repeated
    /// strokes on the same spot (a held "dig" key) instead of stacking mods.
    pub fn covers(&self, other: &SculptMod) -> bool {
        if self.op != other.op {
            return false;
        }
        let inner = self.radius * (1.0 - self.roughness);
        let outer = other.radius * (1.0 + other.roughness);
        // Both ends of `other` within the inner capsule, with its radius to spare.
        [other.a, other.b]
            .iter()
            .all(|&p| segment_distance(p, self.a, self.b) + outer <= inner)
    }

    fn effective_radius(&self, p: Vec3) -> f32 {
        if self.roughness <= 0.0 {
            return self.radius;
        }
        // ~1.5 bumps across the radius: coarse enough to read as chunks of
        // rock at a 1 m voxel, fine enough not to look like a lumpy ball.
        let freq = 1.5 / self.radius.max(0.5);
        let n = value_noise(p * freq, self.seed);
        self.radius * (1.0 + self.roughness * n)
    }
}

impl VoxelMod for SculptMod {
    fn distance(&self, p: Vec3) -> f32 {
        segment_distance(p, self.a, self.b) - self.effective_radius(p)
    }

    fn bounds(&self) -> Bounds3 {
        let r = self.radius * (1.0 + self.roughness) + 0.5;
        Bounds3::from_corners(self.a.min(self.b) - Vec3::splat(r), self.a.max(self.b) + Vec3::splat(r))
    }

    fn op(&self) -> ModOp {
        self.op
    }

    fn label(&self) -> &str {
        &self.label
    }
}

fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 1e-8 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

fn hash(ix: i32, iy: i32, iz: i32, seed: u32) -> f32 {
    let mut h = (ix as u32).wrapping_mul(0x8da6_b343)
        ^ (iy as u32).wrapping_mul(0xd816_3841)
        ^ (iz as u32).wrapping_mul(0xcb1a_b31f)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    // [-1, 1]
    (h as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Smooth (C¹) trilinear value noise in `[-1, 1]`.
fn value_noise(p: Vec3, seed: u32) -> f32 {
    let f = p.floor();
    let (ix, iy, iz) = (f.x as i32, f.y as i32, f.z as i32);
    let t = p - f;
    let s = t * t * (Vec3::splat(3.0) - 2.0 * t);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c = |dx: i32, dy: i32, dz: i32| hash(ix + dx, iy + dy, iz + dz, seed);
    let x00 = lerp(c(0, 0, 0), c(1, 0, 0), s.x);
    let x10 = lerp(c(0, 1, 0), c(1, 1, 0), s.x);
    let x01 = lerp(c(0, 0, 1), c(1, 0, 1), s.x);
    let x11 = lerp(c(0, 1, 1), c(1, 1, 1), s.x);
    lerp(lerp(x00, x10, s.y), lerp(x01, x11, s.y), s.z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeightField;
    use crate::field::{MAX_LIVE_MODS, VoxelField};

    struct Flat(f32);

    impl HeightField for Flat {
        fn sample(&self, _: f32, _: f32) -> f32 {
            self.0
        }
        fn sample_normal(&self, _: f32, _: f32, _: f32) -> Vec3 {
            Vec3::Y
        }
        fn max_height(&self) -> f32 {
            self.0
        }
    }

    fn dig(c: Vec3, r: f32) -> Box<dyn VoxelMod> {
        Box::new(SculptMod::sphere(c, r, 0.0, 0, ModOp::Subtract).unwrap())
    }

    fn fill(c: Vec3, r: f32) -> Box<dyn VoxelMod> {
        Box::new(SculptMod::sphere(c, r, 0.0, 0, ModOp::Union).unwrap())
    }

    #[test]
    fn test_invalid_strokes_are_refused() {
        assert!(SculptMod::sphere(Vec3::NAN, 1.0, 0.0, 0, ModOp::Subtract).is_none());
        assert!(SculptMod::sphere(Vec3::ZERO, 0.0, 0.0, 0, ModOp::Subtract).is_none());
        assert!(SculptMod::sphere(Vec3::ZERO, MAX_STROKE_RADIUS + 1.0, 0.0, 0, ModOp::Subtract).is_none());
        assert!(SculptMod::new(Vec3::ZERO, Vec3::X * 40.0, 1.0, 0.0, 0, ModOp::Subtract).is_none());
    }

    #[test]
    fn test_dig_opens_a_hole_below_the_ground() {
        let base = Flat(10.0);
        let field = VoxelField::flat(256.0, 64.0);
        let probe = Vec3::new(5.0, 9.0, 5.0);
        assert!(field.density(&base, probe) < 0.0, "rock before");
        let (dug, n) = field.with_live([dig(Vec3::new(5.0, 10.0, 5.0), 3.0)]);
        assert_eq!(n, 1);
        assert!(dug.density(&base, probe) > 0.0, "air after the dig");
        assert_eq!(dug.live_revision(), 1);
        // The old snapshot is untouched.
        assert!(field.density(&base, probe) < 0.0);
        assert_eq!(field.live_revision(), 0);
        // The topmost surface at the centre is now the floor of the hole.
        let top = dug.surface_top(&base, 5.0, 5.0);
        assert!((top - 7.0).abs() < 0.05, "floor at 10 − 3, got {top}");
    }

    #[test]
    fn test_fill_after_dig_plugs_the_hole() {
        let base = Flat(10.0);
        let c = Vec3::new(0.0, 10.0, 0.0);
        let (f, _) = VoxelField::flat(256.0, 64.0).with_live([dig(c, 3.0)]);
        let (f, _) = f.with_live([fill(c, 3.5)]);
        assert!(f.density(&base, Vec3::new(0.0, 9.0, 0.0)) < 0.0, "live mods apply in order");
        assert_eq!(f.live_revision(), 2);
        assert_eq!(f.live_mods().len(), 2);
    }

    #[test]
    fn test_live_changed_since_reports_only_new_strokes() {
        let (f, _) = VoxelField::flat(512.0, 64.0).with_live([dig(Vec3::new(-100.0, 0.0, -100.0), 2.0)]);
        let r1 = f.live_revision();
        let (f, _) = f.with_live([dig(Vec3::new(100.0, 0.0, 100.0), 2.0)]);
        let changed = f.live_changed_since(r1).expect("a stroke after r1");
        assert!(changed.min.x > 90.0, "only the new stroke: {changed:?}");
        assert!(f.live_changed_since(f.live_revision()).is_none());
        let all = f.live_changed_since(0).unwrap();
        assert!(all.min.x < -90.0 && all.max.x > 90.0);
    }

    #[test]
    fn test_without_live_restores_the_authored_world_and_reports_what_went() {
        let base = Flat(10.0);
        let authored: Vec<Box<dyn VoxelMod>> = vec![fill(Vec3::new(0.0, 12.0, 0.0), 2.0)];
        let field = VoxelField::new(authored, 256.0, 64.0);
        let (dug, _) = field.with_live([dig(Vec3::new(50.0, 10.0, 50.0), 3.0)]);
        let rev = dug.live_revision();
        let reset = dug.without_live();
        assert!(reset.live_mods().is_empty());
        assert_eq!(reset.mods().len(), 1, "authored mod kept");
        assert!(reset.density(&base, Vec3::new(50.0, 9.0, 50.0)) < 0.0, "hole gone");
        assert!(reset.density(&base, Vec3::new(0.0, 12.0, 0.0)) < 0.0, "authored rock kept");
        let gone = reset.live_changed_since(rev).expect("the reset is a change");
        assert!(gone.contains(Vec3::new(50.0, 10.0, 50.0)));
    }

    #[test]
    fn test_two_resets_between_reads_report_both_areas() {
        let f = VoxelField::flat(512.0, 64.0);
        let seen = f.live_revision();
        let (f, _) = f.with_live([dig(Vec3::new(-100.0, 0.0, -100.0), 2.0)]);
        let f = f.without_live();
        let (f, _) = f.with_live([dig(Vec3::new(100.0, 0.0, 100.0), 2.0)]);
        let f = f.without_live();
        let changed = f.live_changed_since(seen).expect("two resets");
        assert!(changed.contains(Vec3::new(-100.0, 0.0, -100.0)), "first reset kept: {changed:?}");
        assert!(changed.contains(Vec3::new(100.0, 0.0, 100.0)), "second reset: {changed:?}");
        let mid = f.live_revision() - 1;
        let only_last = f.live_changed_since(mid).expect("last reset");
        assert!(!only_last.contains(Vec3::new(-100.0, 0.0, -100.0)));
    }

    #[test]
    fn test_live_layer_is_capped() {
        // A 1 km world so strokes spread over many buckets: the per-mod cap
        // trips before the per-bucket one.
        let mut f = VoxelField::flat(1024.0, 8.0);
        let mut total = 0;
        let mut i = 0u32;
        while total < MAX_LIVE_MODS + 10 {
            let x = (i % 120) as f32 * 8.0 - 480.0;
            let z = (i / 120) as f32 * 8.0 - 480.0;
            let (next, n) = f.with_live([dig(Vec3::new(x, 0.0, z), 1.0)]);
            if n == 0 {
                break;
            }
            f = next;
            total += n;
            i += 1;
        }
        assert_eq!(total, MAX_LIVE_MODS);
        let (_, n) = f.with_live([dig(Vec3::ZERO, 1.0)]);
        assert_eq!(n, 0, "past the cap nothing is accepted");
    }

    #[test]
    fn test_bucket_cap_refuses_a_stacked_spot() {
        let mut f = VoxelField::flat(256.0, 64.0);
        let mut accepted = 0;
        for k in 0..1000 {
            let (next, n) = f.with_live([dig(Vec3::new(0.0, k as f32 * 0.01, 0.0), 1.0)]);
            if n == 0 {
                break;
            }
            f = next;
            accepted += n;
        }
        assert_eq!(accepted, crate::field::MAX_CANDIDATES_PER_CELL);
    }

    #[test]
    fn test_covers_drops_a_repeated_stroke() {
        let big = SculptMod::sphere(Vec3::ZERO, 3.0, 0.0, 0, ModOp::Subtract).unwrap();
        let small = SculptMod::sphere(Vec3::X * 0.5, 1.0, 0.0, 0, ModOp::Subtract).unwrap();
        let fill = SculptMod::sphere(Vec3::ZERO, 1.0, 0.0, 0, ModOp::Union).unwrap();
        assert!(big.covers(&small));
        assert!(!small.covers(&big));
        assert!(!big.covers(&fill), "a fill is never covered by a dig");
    }

    #[test]
    fn test_rough_stroke_is_deterministic_and_bounded() {
        let a = SculptMod::sphere(Vec3::new(3.0, 4.0, 5.0), 4.0, 0.3, 7, ModOp::Subtract).unwrap();
        let b = a.clone();
        let bounds = a.bounds();
        for k in 0..200 {
            let p = Vec3::new(k as f32 * 0.37 % 9.0, k as f32 * 0.11 % 9.0, k as f32 * 0.23 % 9.0);
            assert_eq!(a.distance(p).to_bits(), b.distance(p).to_bits());
            if !bounds.contains(p) {
                assert!(a.distance(p) > 0.0, "outside bounds is outside the stroke");
            }
        }
        // The seed changes the shape.
        let c = SculptMod::sphere(Vec3::new(3.0, 4.0, 5.0), 4.0, 0.3, 8, ModOp::Subtract).unwrap();
        let p = Vec3::new(6.5, 4.0, 5.0);
        assert_ne!(a.distance(p).to_bits(), c.distance(p).to_bits());
    }

    #[test]
    fn test_raycast_hits_the_ground_and_the_dug_floor() {
        let base = Flat(10.0);
        let field = VoxelField::flat(256.0, 64.0);
        let hit = field
            .raycast(&base, Vec3::new(0.0, 20.0, 0.0), -Vec3::Y, 50.0)
            .expect("ground below");
        assert!((hit.point.y - 10.0).abs() < 1e-3, "{hit:?}");
        assert!((hit.distance - 10.0).abs() < 1e-3);
        assert!(hit.normal.dot(Vec3::Y) > 0.99);

        let (dug, _) = field.with_live([dig(Vec3::new(0.0, 10.0, 0.0), 3.0)]);
        let hit = dug
            .raycast(&base, Vec3::new(0.0, 20.0, 0.0), -Vec3::Y, 50.0)
            .expect("floor of the hole");
        assert!((hit.point.y - 7.0).abs() < 0.01, "{hit:?}");

        // A slanted ray into the wall of the hole: hits rock, normal faces back.
        let origin = Vec3::new(0.0, 9.0, 0.0);
        let hit = dug.raycast(&base, origin, Vec3::X, 10.0).expect("wall");
        assert!((hit.distance - 2.83).abs() < 0.05, "sqrt(9-1)={}", hit.distance);
        assert!(hit.normal.x < -0.5);

        assert!(field.raycast(&base, Vec3::new(0.0, 20.0, 0.0), Vec3::Y, 50.0).is_none());
        assert!(field.raycast(&base, Vec3::ZERO, Vec3::ZERO, 5.0).is_none());
        let inside = field.raycast(&base, Vec3::new(0.0, 5.0, 0.0), Vec3::X, 5.0).unwrap();
        assert_eq!(inside.distance, 0.0);
    }
}
