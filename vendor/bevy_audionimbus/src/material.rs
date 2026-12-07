//! Acoustic surface materials.

use bevy::prelude::*;

/// How a surface treats sound, per frequency band.
///
/// The three bands are Steam Audio's: low (below 800 Hz), mid (800 Hz – 8 kHz) and high (above
/// 8 kHz). The presets are the ones Steam Audio ships with its engine integrations.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
pub struct AcousticMaterial {
    /// Fraction of the energy a reflection off the surface loses, per band, 0 – 1.
    pub absorption: [f32; 3],
    /// Fraction of the reflected energy scattered diffusely rather than mirrored, 0 – 1.
    pub scattering: f32,
    /// Fraction of the energy that passes through the surface, per band, 0 – 1. Only heard on
    /// sources with transmission enabled.
    pub transmission: [f32; 3],
}

impl Default for AcousticMaterial {
    fn default() -> Self {
        Self::GENERIC
    }
}

impl AcousticMaterial {
    /// A neutral default.
    pub const GENERIC: Self = Self::new([0.10, 0.20, 0.30], 0.05, [0.100, 0.050, 0.030]);
    /// Brick wall.
    pub const BRICK: Self = Self::new([0.03, 0.04, 0.07], 0.05, [0.015, 0.015, 0.015]);
    /// Concrete.
    pub const CONCRETE: Self = Self::new([0.05, 0.07, 0.08], 0.05, [0.015, 0.002, 0.001]);
    /// Ceramic tiles.
    pub const CERAMIC: Self = Self::new([0.01, 0.02, 0.02], 0.05, [0.060, 0.044, 0.011]);
    /// Gravel — railway ballast is the same matter.
    pub const GRAVEL: Self = Self::new([0.60, 0.70, 0.80], 0.05, [0.031, 0.012, 0.008]);
    /// Carpet.
    pub const CARPET: Self = Self::new([0.24, 0.69, 0.73], 0.05, [0.020, 0.005, 0.003]);
    /// Glass pane.
    pub const GLASS: Self = Self::new([0.06, 0.03, 0.02], 0.05, [0.060, 0.044, 0.011]);
    /// Plaster.
    pub const PLASTER: Self = Self::new([0.12, 0.06, 0.04], 0.05, [0.056, 0.056, 0.004]);
    /// Wood.
    pub const WOOD: Self = Self::new([0.11, 0.07, 0.06], 0.05, [0.070, 0.014, 0.005]);
    /// Sheet metal.
    pub const METAL: Self = Self::new([0.20, 0.07, 0.06], 0.05, [0.200, 0.025, 0.010]);
    /// Natural rock.
    pub const ROCK: Self = Self::new([0.13, 0.20, 0.24], 0.05, [0.015, 0.002, 0.001]);

    /// A material from its coefficients.
    pub const fn new(absorption: [f32; 3], scattering: f32, transmission: [f32; 3]) -> Self {
        Self {
            absorption,
            scattering,
            transmission,
        }
    }

    /// The material clamped into the 0 – 1 range Steam Audio accepts.
    pub fn clamped(self) -> Self {
        let unit = |v: f32| v.clamp(0.0, 1.0);
        Self {
            absorption: self.absorption.map(unit),
            scattering: unit(self.scattering),
            transmission: self.transmission.map(unit),
        }
    }
}

impl From<AcousticMaterial> for audionimbus::Material {
    fn from(material: AcousticMaterial) -> Self {
        let material = material.clamped();
        Self {
            absorption: material.absorption,
            scattering: material.scattering,
            transmission: material.transmission,
        }
    }
}
