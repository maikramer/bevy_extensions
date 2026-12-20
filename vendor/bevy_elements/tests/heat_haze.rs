//! Heat haze without a camera: the public surface a host touches — the emitter list, its cap, and
//! the statistics a host can read. The render plugins ARE added (the plugin's shader needs an
//! asset server and the crate's GPU core its assets), but no camera is spawned, so no view is
//! drawn and no device is exercised.
//!
//! The GPU path is `tests/gpu_heat_haze.rs`: it counts the records that reach the pass's storage
//! buffer on a real device and writes the haze-on and haze-off captures.

use std::time::Duration;

use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bevy_elements::*;

mod support;

fn app() -> App {
    let mut app = App::new();
    // The plugin's shader and the crate's shared GPU core need the asset plugins; nothing renders
    // (no camera is spawned), so no device is created.
    app.add_plugins(support::headless_plugins())
        .add_plugins(HeatHazePlugin)
        .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(
            1.0 / 60.0,
        )));
    support::finish(&mut app);
    app
}

#[test]
fn the_plugin_stands_alone_and_caps_the_list() {
    let mut app = app();
    app.update();
    assert_eq!(
        app.world().resource::<HeatHaze>().emitters().len(),
        0,
        "a fresh app has no fire"
    );
    {
        let mut haze = app.world_mut().resource_mut::<HeatHaze>();
        haze.set(
            (0..MAX_HEAT_EMITTERS + 3)
                .map(|i| HeatEmitter::new(Vec3::new(i as f32, 0.0, -4.0), 0.4, 1.0)),
        );
        assert_eq!(
            haze.emitters().len(),
            MAX_HEAT_EMITTERS,
            "the list is capped at MAX_HEAT_EMITTERS"
        );
        assert_eq!(haze.emitters()[0].position.x, 0.0, "the first is kept");
    }
    app.update();
    // Nothing is followed (there is no camera), so nothing is drawn and the frame is untouched.
    let stats = app.world().resource::<HeatHazeStats>().clone();
    assert_eq!(stats.dispatched, 0);
}

#[test]
fn a_default_heat_haze_is_empty_and_off() {
    let mut app = app();
    app.update();
    let haze = app.world().resource::<HeatHaze>().clone();
    assert_eq!(haze, HeatHaze::default());
    assert!(haze.emitters().is_empty());
    let stats = app.world().resource::<HeatHazeStats>().clone();
    assert_eq!(stats.emitters, 0);
    assert_eq!(stats.dispatched, 0);
}
