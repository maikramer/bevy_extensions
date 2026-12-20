//! Short-lived, per-chain motor recruitment. The XPBD torque is a proxy for
//! exertion, not a measurement of individual muscle forces or metabolic work.
use avian3d::prelude::SubstepCount;
use bevy::prelude::*;

use crate::behaviour::PuppetRequests;
use crate::drive::MuscleJointSolverData;
use crate::neuro::PuppetNeuroState;
use crate::part::Limb;
use crate::rig::{PuppetConfig, PuppetRig};
use crate::sense::PuppetSense;
use crate::state::{PuppetMode, PuppetState};

/// Three pools per chain. Resting reserve is implicit (1 - active - fatigued).
#[derive(Clone, Copy, Debug, Default)]
pub struct MotorPool {
    active: f32,
    fatigued: f32,
}

impl MotorPool {
    pub fn active(self) -> f32 {
        self.active
    }

    pub fn fatigued(self) -> f32 {
        self.fatigued
    }

    /// Leave normal effort alone. Prolonged work costs at most 18% of
    /// peak motor torque. Never change passive tissue damping or pose pins.
    pub fn torque_scale(self) -> f32 {
        1.0 - 0.18 * ((self.fatigued - 0.36) / 0.64).max(0.0)
    }

    fn step(&mut self, demand: f32, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        let demand = if demand.is_finite() {
            demand.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Rates deliberately compressed for encounters lasting seconds.
        // Split transfers keep all pools non-negative even at coarse ticks.
        let rest = 1.0 - (demand / 0.20).min(1.0);
        self.fatigued *= (-dt * (0.12 + 1.08 * rest)).exp();
        let target = demand.min(1.0 - self.fatigued);
        let tau = if target > self.active { 0.030 } else { 0.090 };
        self.active += (target - self.active) * (1.0 - (-dt / tau).exp());
        let spent = self.active * (1.0 - (-dt * 0.55).exp());
        self.active -= spent;
        self.fatigued += spent;
    }
}

/// Read just-completed constraints once per physics tick, never per solver
/// iteration or render frame. A saturated joint can limit an entire chain.
pub(crate) fn sample_effort(
    mut puppets: Query<(
        &PuppetRig,
        &PuppetConfig,
        &PuppetSense,
        &PuppetState,
        &PuppetRequests,
        &mut PuppetNeuroState,
    )>,
    solved: Query<&MuscleJointSolverData>,
    substeps: Res<SubstepCount>,
) {
    // Avian clears lambda in PreSubstep once per tick. The diagnostic
    // sums substep torques. Compare their mean with a sustained effort
    // ceiling tuned to one sixth of the brief peak servo capacity.
    const SUSTAINED_FRACTION: f32 = 1.0 / 6.0;
    let scale = substeps.0.max(1) as f32 * SUSTAINED_FRACTION;
    for (rig, config, sense, state, req, mut neuro) in &mut puppets {
        let unit = rig.torque_unit(sense.g) * config.strength * scale;
        for limb in Limb::ALL {
            let mut peak = 0.0_f32;
            if !matches!(state.mode, PuppetMode::Down | PuppetMode::Dead) && unit > 1e-5 {
                for &part in limb.parts() {
                    // In partial mode only count the joints released to physics.
                    if state.mode == PuppetMode::Animated && req.physics_weight[part.index()] <= 0.0
                    {
                        continue;
                    }
                    let Some(joint) = rig.part(part).muscle else {
                        continue;
                    };
                    let Ok(data) = solved.get(joint) else {
                        continue;
                    };
                    // Use nominal capacity to avoid a fatigue -> higher relative
                    // effort -> fatigue feedback loop.
                    let capacity = unit * part.max_torque_coeff();
                    if capacity > 1e-5 && data.torque.is_finite() {
                        peak = peak.max(data.torque.length() / capacity);
                    }
                }
            }
            neuro.motor[limb as usize].step(peak, sense.dt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recruitment_is_bounded_and_recovers_across_tick_rates() {
        let sample = |hz: usize| {
            let mut pool = MotorPool::default();
            let mut fatigue = Vec::new();
            for (seconds, load) in [(2, 1.0), (1, 0.35), (3, 0.0)] {
                for _ in 0..seconds * hz {
                    pool.step(load, 1.0 / hz as f32);
                    assert!(pool.active >= 0.0 && pool.fatigued >= 0.0);
                    assert!(pool.active + pool.fatigued <= 1.000001);
                    assert!((0.82..=1.0).contains(&pool.torque_scale()));
                }
                fatigue.push(pool.fatigued);
            }
            assert!(fatigue[0] > 0.50 && fatigue[2] < 0.03);
            assert_eq!(pool.torque_scale(), 1.0);
            fatigue
        };
        let reference = sample(120);
        for hz in [30, 60] {
            for (a, b) in sample(hz).iter().zip(&reference) {
                assert!((a - b).abs() < 0.015, "{hz} Hz: {a} vs {b}");
            }
        }
    }

    #[test]
    fn only_prolonged_effort_costs_torque_and_biases_support() {
        let mut n = PuppetNeuroState::default();
        for tick in 0..120 {
            n.motor[Limb::LeftLeg as usize].step(1.0, 1.0 / 60.0);
            if tick == 20 {
                assert_eq!(n.relief(Limb::LeftLeg), 0.0);
            }
        }
        assert!(n.relief(Limb::LeftLeg) > 0.1);
        assert_eq!(n.relief(Limb::RightLeg), 0.0);
        assert_eq!(n.fatigue, 0.0);
        assert!((0.1..0.2).contains(&n.breathing_effort()));
        n.guarding[Limb::LeftLeg as usize] = 1.0;
        assert_eq!(n.relief(Limb::LeftLeg), 1.0);
    }
}
