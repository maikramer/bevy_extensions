//! MOD-006 Extension traits (FR-606, IF-06): what a game writes in Rust for the nodes
//! a species file names but Noetic does not build in. A `Custom(name)` reaction runs
//! the `NoeticAction` registered under `name`, a `choose.when` entry asks a
//! `NoeticCondition`, a `Custom(name)` curve a `UtilityCurve` and each name of
//! `sensors` a `NoeticSensor`. A name nobody registered does what the editor does,
//! which has no game code to run: the reaction only waits its time, the condition
//! holds, the curve is linear and the sensor notices nothing.
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use glam::Vec2;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::agent::Agent;
use crate::world::WorldView;

// ==== Extensions =============================================================

/// IF-06 What a `Custom(name)` node of a reaction graph does, written by the game: how
/// long it lasts and where the body goes meanwhile. Noetic still decides when it
/// starts and what follows it, by the weights of the graph.
pub trait NoeticAction: Send + Sync + 'static {
    /// How many seconds the reaction lasts from its start.
    fn secs(&self, agent: &Agent, view: &dyn WorldView) -> f32;

    /// Where the body goes while the reaction lasts, asked once as it starts; `None`,
    /// the default, keeps it where it is.
    fn goal(&self, agent: &Agent, view: &dyn WorldView) -> Option<Vec2> {
        let _ = (agent, view);
        None
    }
}

/// IF-06 Whether an activity is offered to the Utility choice right now, written by
/// the game: the species file names it in `choose.when` next to the activity.
pub trait NoeticCondition: Send + Sync + 'static {
    /// Whether the activity may be chosen now.
    fn check(&self, agent: &Agent, view: &dyn WorldView) -> bool;
}

/// IF-06 A sense the game adds to a species, for what Noetic cannot perceive by
/// sight, hearing or smell (a tremor, a predator only the game knows about).
pub trait NoeticSensor: Send + Sync + 'static {
    /// Where the danger it noticed is and how strongly it noticed it, 0–1; `None`
    /// when it noticed nothing.
    fn sense(&self, agent: &Agent, view: &dyn WorldView) -> Option<(Vec2, f32)>;
}

/// IF-06 How the value of a need turns into the urge to do an activity, written by
/// the game for a `Custom(name)` curve (ALG-10).
pub trait UtilityCurve: Send + Sync + 'static {
    /// The urge, 0–1, for a need of `x`, 0–1 (fatigue can pass 1).
    fn eval(&self, x: f32) -> f32;
}

/// API-RT-009 The extensions a game registered, by the name the species files use.
/// The editor keeps an empty one: custom nodes only wait their time there.
#[derive(Clone, Default)]
pub struct ExtRegistry {
    actions: BTreeMap<String, Arc<dyn NoeticAction>>,
    conditions: BTreeMap<String, Arc<dyn NoeticCondition>>,
    sensors: BTreeMap<String, Arc<dyn NoeticSensor>>,
    curves: BTreeMap<String, Arc<dyn UtilityCurve>>,
}

impl ExtRegistry {
    /// API-RT-009 Registers `action` under `name`; a name taken already is refused
    /// and the first registration stays (ERR-14).
    pub fn register_action(
        &mut self,
        name: &str,
        action: impl NoeticAction,
    ) -> Result<(), ExtError> {
        insert(&mut self.actions, name, Arc::new(action))
    }

    /// API-RT-009 Registers `condition` under `name`, refused as `register_action`.
    pub fn register_condition(
        &mut self,
        name: &str,
        condition: impl NoeticCondition,
    ) -> Result<(), ExtError> {
        insert(&mut self.conditions, name, Arc::new(condition))
    }

    /// API-RT-009 Registers `sensor` under `name`, refused as `register_action`.
    pub fn register_sensor(
        &mut self,
        name: &str,
        sensor: impl NoeticSensor,
    ) -> Result<(), ExtError> {
        insert(&mut self.sensors, name, Arc::new(sensor))
    }

    /// API-RT-009 Registers `curve` under `name`, refused as `register_action`.
    pub fn register_curve(&mut self, name: &str, curve: impl UtilityCurve) -> Result<(), ExtError> {
        insert(&mut self.curves, name, Arc::new(curve))
    }

    /// The action registered under `name`.
    pub fn action(&self, name: &str) -> Option<&dyn NoeticAction> {
        self.actions.get(name).map(Arc::as_ref)
    }

    /// The condition registered under `name`.
    pub fn condition(&self, name: &str) -> Option<&dyn NoeticCondition> {
        self.conditions.get(name).map(Arc::as_ref)
    }

    /// The sensor registered under `name`.
    pub fn sensor(&self, name: &str) -> Option<&dyn NoeticSensor> {
        self.sensors.get(name).map(Arc::as_ref)
    }

    /// The curve registered under `name`.
    pub fn curve(&self, name: &str) -> Option<&dyn UtilityCurve> {
        self.curves.get(name).map(Arc::as_ref)
    }

    /// The names of the registered actions, in alphabetical order: what the editor
    /// may show as nodes (IF-06).
    pub fn action_names(&self) -> impl Iterator<Item = &str> {
        self.actions.keys().map(String::as_str)
    }

    /// Every registered name by its kind, each in alphabetical order: what the game
    /// tells the editor through remote debug (IF-06).
    pub fn names(&self) -> ExtNames {
        ExtNames {
            actions: keys(&self.actions),
            conditions: keys(&self.conditions),
            sensors: keys(&self.sensors),
            curves: keys(&self.curves),
        }
    }
}

/// The names a game registered, by kind, as the editor shows them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ExtNames {
    pub actions: Vec<String>,
    pub conditions: Vec<String>,
    pub sensors: Vec<String>,
    pub curves: Vec<String>,
}

impl fmt::Debug for ExtRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = self.names();
        f.debug_struct("ExtRegistry")
            .field("actions", &names.actions)
            .field("conditions", &names.conditions)
            .field("sensors", &names.sensors)
            .field("curves", &names.curves)
            .finish()
    }
}

// ==== Helpers ================================================================

/// The names of a map of extensions, in alphabetical order.
fn keys<T: ?Sized>(map: &BTreeMap<String, Arc<T>>) -> Vec<String> {
    map.keys().cloned().collect()
}

/// Puts `value` under `name` unless the name is taken, which keeps the first.
fn insert<T: ?Sized>(
    map: &mut BTreeMap<String, Arc<T>>,
    name: &str,
    value: Arc<T>,
) -> Result<(), ExtError> {
    if map.contains_key(name) {
        return Err(ExtError::Duplicate(name.to_string()));
    }
    map.insert(name.to_string(), value);
    Ok(())
}

// ==== Errors =================================================================

/// ERR-14 Why an extension was not registered.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExtError {
    #[error("an extension named {0} is registered already")]
    Duplicate(String),
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Clock;

    /// A reaction that lasts as many seconds as it says.
    struct Lasts(f32);

    impl NoeticAction for Lasts {
        fn secs(&self, _: &Agent, _: &dyn WorldView) -> f32 {
            self.0
        }
    }

    // ---- register_action ----------------------------------------------------

    /// UT-196 A name registers once: the second registration is refused and the first
    /// action stays.
    #[test]
    fn a_name_registers_once_and_the_first_stays() {
        let mut ext = ExtRegistry::default();
        assert_eq!(ext.register_action("dig", Lasts(2.0)), Ok(()));
        assert_eq!(
            ext.register_action("dig", Lasts(5.0)),
            Err(ExtError::Duplicate("dig".into()))
        );
        let view = Clock {
            hour: 12.0,
            secs_per_game_hour: 1.0,
        };
        let secs = ext.action("dig").map(|a| a.secs(&Agent::calm(), &view));
        assert_eq!(secs, Some(2.0));
        assert_eq!(ext.action_names().collect::<Vec<_>>(), ["dig"]);
    }
}
