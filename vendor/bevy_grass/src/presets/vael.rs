//! VAEL fork. The presets that use what the fork adds: lengths that vary in
//! patches, round heads with hearts, an ear of wheat, and grasses of their
//! own. The upstream's presets are untouched; these stand beside them in the
//! `VAEL` group.

use super::{Color, Cow, GrassBlade, GrassSpecies, GrassStyle, GrassVariation, GroundTint, Vec2};

// The plants: grasses first, then flowers, then the ear.
impl GrassBlade {
    /// VAEL fork. Perennial ryegrass: wide, glossy, upright blades, the main
    /// grass of a pasture.
    pub const RYEGRASS: Self = Self {
        height: Vec2::new(0.25, 0.55),
        width: 0.03,
        lean: 0.12,
        stiffness: 0.45,
        root_color: Color::srgb(0.05, 0.14, 0.03),
        tip_color: Color::srgb(0.34, 0.58, 0.15),
        translucency: 0.5,
        specular: 0.45,
        ..GrassStyle::MEADOW.blade
    };

    /// VAEL fork. Fine fescue: narrow, stiff, blue-green, standing straight.
    pub const FESCUE: Self = Self {
        height: Vec2::new(0.2, 0.45),
        width: 0.008,
        lean: 0.06,
        stiffness: 0.6,
        root_color: Color::srgb(0.05, 0.11, 0.06),
        tip_color: Color::srgb(0.36, 0.52, 0.30),
        translucency: 0.45,
        specular: 0.25,
        ..GrassStyle::MEADOW.blade
    };

    /// VAEL fork. Bent grass: fine, soft, leaning over, the grass of ground
    /// that is walked on.
    pub const BENT_GRASS: Self = Self {
        height: Vec2::new(0.08, 0.22),
        width: 0.006,
        lean: 0.35,
        stiffness: 0.25,
        tip_color: Color::srgb(0.42, 0.60, 0.18),
        droop: 0.5,
        ..GrassStyle::MEADOW.blade
    };

    /// VAEL fork. Meadow foxtail: a tall stem under a pale, soft spike.
    pub const MEADOW_FOXTAIL: Self = Self {
        height: Vec2::new(0.55, 0.95),
        head_length: 0.1,
        head_width: 0.034,
        head_color: Color::srgb(0.80, 0.76, 0.56),
        ..GrassBlade::SEED_HEADS
    };

    /// VAEL fork. An oxeye daisy as it is seen: a sculpted star of creamy
    /// white petals around a warm golden pollen heart.
    pub const ROUND_DAISY: Self = Self {
        head_width: 0.056,
        head_shape: 1.0,
        heart_color: Color::srgb(0.92, 0.72, 0.14),
        heart: 0.34,
        petals: 8,
        head_cup: 0.25,
        specular: 0.05,
        ..GrassBlade::WHITE_FLOWERS
    };

    /// VAEL fork. A buttercup: a small, cupped warm-gold wildflower.
    pub const ROUND_BUTTERCUP: Self = Self {
        height: Vec2::new(0.22, 0.42),
        head_length: 0.09,
        head_width: 0.042,
        head_color: Color::srgb(0.95, 0.78, 0.14),
        heart_color: Color::srgb(0.78, 0.48, 0.06),
        heart: 0.30,
        head_shape: 1.0,
        petals: 5,
        head_cup: 0.55,
        specular: 0.12,
        ..GrassBlade::ROUND_DAISY
    };

    /// VAEL fork. A field poppy: wide cupped crimson-terracotta petals over
    /// a dark velvety heart.
    pub const ROUND_POPPY: Self = Self {
        height: Vec2::new(0.55, 0.92),
        head_length: 0.10,
        head_width: 0.072,
        head_color: Color::srgb(0.80, 0.18, 0.12),
        heart_color: Color::srgb(0.11, 0.07, 0.06),
        heart: 0.24,
        head_shape: 1.0,
        petals: 4,
        head_cup: 0.65,
        specular: 0.04,
        ..GrassBlade::ROUND_DAISY
    };

    /// VAEL fork. A cornflower: scalloped slate-blue petals over an indigo
    /// heart.
    pub const ROUND_CORNFLOWER: Self = Self {
        height: Vec2::new(0.50, 0.85),
        head_width: 0.054,
        head_color: Color::srgb(0.30, 0.46, 0.86),
        heart_color: Color::srgb(0.20, 0.22, 0.52),
        heart: 0.28,
        head_shape: 1.0,
        petals: 7,
        head_cup: 0.35,
        specular: 0.05,
        ..GrassBlade::ROUND_DAISY
    };

    /// VAEL fork. Meadow sage / wild lavender: a multi-tiered violet floral
    /// spire rising above slender stems.
    pub const MEADOW_SAGE: Self = Self {
        height: Vec2::new(0.38, 0.68),
        width: 0.011,
        lean: 0.10,
        stiffness: 0.50,
        root_color: Color::srgb(0.06, 0.12, 0.05),
        tip_color: Color::srgb(0.24, 0.38, 0.16),
        head_length: 0.28,
        head_width: 0.036,
        head_color: Color::srgb(0.52, 0.38, 0.72),
        heart_color: Color::srgb(0.24, 0.28, 0.16),
        head_tiers: 3,
        specular: 0.06,
        ..GrassStyle::MEADOW.blade
    };

    /// VAEL fork. Broadleaf meadow clover: low arching leaf profile filling
    /// the ground layer beneath taller grass.
    pub const MEADOW_CLOVER: Self = Self {
        height: Vec2::new(0.09, 0.21),
        width: 0.040,
        lean: 0.32,
        droop: 0.68,
        fold: 0.30,
        leaf_taper: 0.90,
        root_color: Color::srgb(0.04, 0.10, 0.04),
        tip_color: Color::srgb(0.18, 0.36, 0.12),
        specular: 0.08,
        ..GrassStyle::MEADOW.blade
    };

    /// VAEL fork. An ear of wheat: a golden spindle as wide as a little
    /// finger, standing on the stem over the eighth of its length nearest the
    /// top.
    pub const WHEAT_EAR: Self = Self {
        height: Vec2::new(0.9, 1.1),
        width: 0.012,
        lean: 0.06,
        stiffness: 0.65,
        root_color: Color::srgb(0.30, 0.27, 0.11),
        tip_color: Color::srgb(0.80, 0.66, 0.30),
        root_occlusion: 0.5,
        translucency: 0.5,
        specular: 0.35,
        head_length: 0.14,
        head_width: 0.026,
        head_color: Color::srgb(0.90, 0.76, 0.38),
        head_bulge: 0.9,
        ..GrassStyle::SUMMER_TALL.blade
    };
}

preset_group! {
/// VAEL fork. The styles that use what the fork adds: see [`GrassBlade`]'s
/// fork plants above for what is mixed in.
VAEL {
    /// VAEL fork. A meadow in flower, seen from a path: ryegrass and fescue
    /// in waves of tall and short grass, bent grass where it is trodden, and
    /// daisies, buttercups and poppies with round heads, each in its own
    /// patches.
    FLOWERING_MEADOW => Self {
        blade: GrassBlade {
            height_bias: 0.3,
            ..GrassBlade::RYEGRASS
        },
        density: 70.0,
        variation: GrassVariation {
            patch_color: Color::srgb(0.60, 0.58, 0.24),
            patch_amount: 0.3,
            height_patches: 0.6,
            height_patch_size: 5.0,
            dry_tips: 0.1,
            tufts: 0.25,
            tuft_spacing: 0.4,
            bare_share: 0.03,
            ..GrassStyle::MEADOW.variation
        },
        species: Cow::Borrowed(&[
            GrassSpecies {
                share: 0.16,
                clustering: 0.3,
                blade: GrassBlade::FESCUE,
            },
            GrassSpecies {
                share: 0.08,
                clustering: 0.0,
                blade: GrassBlade::BENT_GRASS,
            },
            GrassSpecies {
                share: 0.06,
                clustering: 0.45,
                blade: GrassBlade::MEADOW_CLOVER,
            },
            GrassSpecies {
                share: 0.045,
                clustering: 0.55,
                blade: GrassBlade::ROUND_DAISY,
            },
            GrassSpecies {
                share: 0.032,
                clustering: 0.60,
                blade: GrassBlade::ROUND_BUTTERCUP,
            },
            GrassSpecies {
                share: 0.014,
                clustering: 0.82,
                blade: GrassBlade::ROUND_POPPY,
            },
            GrassSpecies {
                share: 0.022,
                clustering: 0.72,
                blade: GrassBlade::MEADOW_SAGE,
            },
        ]),
        ..GrassStyle::MEADOW
    };
    /// VAEL fork. A field of wheat at harvest: stiff golden stems standing
    /// level, each under an ear, with the taller ears in richer ground.
    WHEAT_FIELD => Self {
        blade: GrassBlade {
            height: Vec2::new(0.95, 1.08),
            ..GrassBlade::WHEAT_EAR
        },
        density: 110.0,
        variation: GrassVariation {
            height_patches: 0.25,
            height_patch_size: 9.0,
            ..GrassStyle::MEADOW.variation
        },
        ground_tint: GroundTint {
            color: Color::srgb(0.42, 0.34, 0.14),
            amount: 0.2,
        },
        ..GrassStyle::MEADOW
    };
    /// VAEL fork. A grazed pasture: short ryegrass, fescue and bent grass in
    /// tufts, most of it close-cropped with tussocks standing up, and
    /// foxtails where the stock cannot reach.
    PASTURE => Self {
        blade: GrassBlade {
            height: Vec2::new(0.12, 0.3),
            height_bias: 0.4,
            ..GrassBlade::RYEGRASS
        },
        density: 90.0,
        variation: GrassVariation {
            height_patches: 0.7,
            height_patch_size: 3.0,
            tufts: 0.35,
            tuft_spacing: 0.3,
            ..GrassStyle::MEADOW.variation
        },
        species: Cow::Borrowed(&[
            GrassSpecies {
                share: 0.25,
                clustering: 0.5,
                blade: GrassBlade::FESCUE,
            },
            GrassSpecies {
                share: 0.15,
                clustering: 0.3,
                blade: GrassBlade::BENT_GRASS,
            },
            GrassSpecies {
                share: 0.015,
                clustering: 0.9,
                blade: GrassBlade::MEADOW_FOXTAIL,
            },
        ]),
        ..GrassStyle::MEADOW
    };
}
}
