//! Servidor local de curta duração para testar o cliente BRP sem GPU.
//! cargo run -p bevy_ext_bridge_runtime --example headless -- 15716 30
use bevy::prelude::*;
use bevy_ext_bridge_runtime::BridgeToolsPlugin;
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let port = args.next().map_or(15716, |s| s.parse().expect("porta"));
    let seconds = args.next().map_or(30, |s| s.parse().expect("segundos"));
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .add_plugins(BridgeToolsPlugin { port });
    app.finish();
    app.cleanup();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        app.update();
        std::thread::sleep(Duration::from_millis(16));
    }
}
