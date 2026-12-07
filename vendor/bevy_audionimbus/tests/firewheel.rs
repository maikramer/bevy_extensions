//! The Firewheel node, run in a real Firewheel graph without an audio device.
//!
//! Needs `libphonon` like the other end-to-end tests:
//! `cargo test --features auto-install,firewheel`.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use audioadapter_buffers::direct::InterleavedSlice;
use bevy::prelude::*;
use bevy_audionimbus::firewheel::SteamAudioNodeConfig;
use bevy_audionimbus::prelude::*;
use firewheel::backend::BackendProcessInfo;
use firewheel::channel_config::ChannelCount;
use firewheel::diff::{Diff, PathBuilder};
use firewheel::node::{NodeID, StreamStatus};
use firewheel::processor::FirewheelProcessor;
use firewheel::{ActivateInfo, FirewheelConfig, FirewheelContext};

const RATE: u32 = 48_000;
const FRAME: u32 = 256;
/// Deliberately not a multiple of the Steam Audio frame.
const BLOCK: usize = 200;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, TransformPlugin, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .add_plugins(SteamAudioPlugin::new(SteamAudioSettings {
            sampling_rate: RATE,
            frame_size: FRAME,
            ..default()
        }));
    app
}

/// Runs the app until both sources have direct-sound results.
fn settle(app: &mut App, sources: &[Entity]) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        app.update();
        let engine = app.world().resource::<SteamAudio>();
        if sources.iter().all(|s| engine.direct_params(*s).is_some()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the simulation did not settle in time");
}

struct Graph {
    // Before the context: a context dropped while its processor lives waits for it to go.
    processor: FirewheelProcessor,
    context: FirewheelContext,
    node: NodeID,
    params: SteamAudioNode,
    phase: f32,
}

impl Graph {
    /// graph input (a mono sine on both channels) → node → graph output.
    fn new(node: SteamAudioNode, config: SteamAudioNodeConfig, rate: u32) -> Self {
        let mut context = FirewheelContext::new(FirewheelConfig {
            num_graph_inputs: ChannelCount::STEREO,
            clamp_graph_inputs_below: None,
            ..default()
        });
        let processor = context
            .activate(ActivateInfo {
                sample_rate: NonZeroU32::new(rate).unwrap(),
                max_block_frames: NonZeroU32::new(BLOCK as u32).unwrap(),
                num_stream_in_channels: 2,
                num_stream_out_channels: 2,
                input_to_output_latency_seconds: 0.0,
            })
            .expect("activate");
        let id = context.add_node(node, Some(config)).expect("add node");
        let (input, output) = (context.graph_in_node_id(), context.graph_out_node_id());
        context
            .connect(input, id, &[(0, 0), (1, 1)], true)
            .expect("connect in");
        context
            .connect(id, output, &[(0, 0), (1, 1)], true)
            .expect("connect out");
        context.update().expect("update");
        Self {
            context,
            processor,
            node: id,
            params: node,
            phase: 0.0,
        }
    }

    fn set(&mut self, node: SteamAudioNode) {
        let mut queue = self.context.event_queue(self.node);
        node.diff(&self.params, PathBuilder::default(), &mut queue);
        self.params = node;
        self.context.update().expect("update");
    }

    /// Mean square of left and right over `blocks` blocks of the sine.
    fn energy(&mut self, blocks: usize) -> (f32, f32) {
        self.run(blocks, 0.5)
    }

    /// Mean square of left and right over `blocks` blocks of a sine of `amplitude`.
    fn run(&mut self, blocks: usize, amplitude: f32) -> (f32, f32) {
        let mut input = vec![0.0; BLOCK * 2];
        let mut output = vec![0.0; BLOCK * 2];
        let (mut left, mut right) = (0.0, 0.0);
        for _ in 0..blocks {
            for pair in input.as_chunks_mut::<2>().0 {
                self.phase += std::f32::consts::TAU * 500.0 / RATE as f32;
                let sample = amplitude * self.phase.sin();
                *pair = [sample, sample];
            }
            self.processor.process(
                &InterleavedSlice::new(&input, 2, BLOCK).unwrap(),
                &mut InterleavedSlice::new_mut(&mut output, 2, BLOCK).unwrap(),
                BackendProcessInfo {
                    frames: BLOCK,
                    process_timestamp: None,
                    duration_since_stream_start: Duration::ZERO,
                    input_stream_status: StreamStatus::empty(),
                    output_stream_status: StreamStatus::empty(),
                    dropped_frames: 0,
                    process_to_playback_delay: None,
                },
            );
            for pair in output.as_chunks::<2>().0 {
                left += pair[0] * pair[0];
                right += pair[1] * pair[1];
            }
        }
        let n = (blocks * BLOCK) as f32;
        (left / n, right / n)
    }
}

#[test]
fn node_spatialises_and_follows_its_source() {
    let mut app = app();
    app.world_mut()
        .spawn((SpatialListener, Transform::default()));
    let right = app
        .world_mut()
        .spawn((SpatialSource::default(), Transform::from_xyz(3.0, 0.0, 0.0)))
        .id();
    let left = app
        .world_mut()
        .spawn((
            SpatialSource::default(),
            Transform::from_xyz(-3.0, 0.0, 0.0),
        ))
        .id();
    // A node as a child of its source, bound through `ChildOf`.
    let node_entity = app
        .world_mut()
        .spawn((SteamAudioNode::default(), ChildOf(right)))
        .id();
    settle(&mut app, &[right, left]);

    let node = *app.world().get::<SteamAudioNode>(node_entity).unwrap();
    assert_eq!(node.source, Some(right), "bound to its parent");
    let config = app
        .world()
        .get::<SteamAudioNodeConfig>(node_entity)
        .unwrap()
        .clone();
    assert!(config.factory.is_some(), "the plugin filled in the factory");

    let mut graph = Graph::new(node, config.clone(), RATE);
    graph.energy(20);
    let (l, r) = graph.energy(40);
    assert!(r > 1e-6, "the source is heard: {r}");
    assert!(
        r > 2.0 * l,
        "a source on the right is louder right: {l} / {r}"
    );

    // Rebinding, as a sampler pool does for its next sound.
    graph.set(SteamAudioNode::new(left));
    graph.energy(20);
    let (l, r) = graph.energy(40);
    assert!(l > 2.0 * r, "rebound to the left source: {l} / {r}");

    // Unbound, the node is silent.
    graph.set(SteamAudioNode::default());
    graph.energy(20);
    let (l, r) = graph.energy(20);
    assert!(l < 1e-9 && r < 1e-9, "unbound is silent: {l} / {r}");

    // A removed source fades out instead of playing on.
    graph.set(SteamAudioNode::new(left));
    graph.energy(40);
    app.world_mut().entity_mut(left).remove::<SpatialSource>();
    app.update();
    graph.energy(20);
    let (l, r) = graph.energy(20);
    assert!(
        l < 1e-9 && r < 1e-9,
        "a removed source is silent: {l} / {r}"
    );
}

#[test]
fn wrong_rate_passes_through() {
    let mut app = app();
    let source = app
        .world_mut()
        .spawn((SpatialSource::default(), SteamAudioNode::default()))
        .id();
    app.update();
    assert_eq!(
        app.world().get::<SteamAudioNode>(source).unwrap().source,
        Some(source),
        "bound to its own entity"
    );
    let config = app
        .world()
        .get::<SteamAudioNodeConfig>(source)
        .unwrap()
        .clone();
    assert!(
        config.factory.is_some(),
        "so this tests the rate, not a missing factory"
    );
    let mut graph = Graph::new(SteamAudioNode::new(source), config, 44_100);
    let (l, r) = graph.energy(20);
    // Unspatialised: both channels carry the input (a 0.5 sine, mean square 0.125).
    assert!(
        (l - 0.125).abs() < 0.01 && (r - 0.125).abs() < 0.01,
        "{l} / {r}"
    );
}

#[test]
fn node_without_factory_passes_through() {
    let mut graph = Graph::new(
        SteamAudioNode::default(),
        SteamAudioNodeConfig::default(),
        RATE,
    );
    let (l, r) = graph.energy(20);
    assert!(
        (l - 0.125).abs() < 0.01 && (r - 0.125).abs() < 0.01,
        "{l} / {r}"
    );
}

#[test]
fn rebinding_starts_from_silence_not_full_gain() {
    let mut app = app();
    app.world_mut()
        .spawn((SpatialListener, Transform::default()));
    let quiet = app
        .world_mut()
        .spawn((
            SpatialSource {
                direct_gain: 0.05,
                ..default()
            },
            Transform::from_xyz(0.0, 0.0, -2.0),
        ))
        .id();
    let node_entity = app.world_mut().spawn(SteamAudioNode::default()).id();
    settle(&mut app, &[quiet]);
    let config = app
        .world()
        .get::<SteamAudioNodeConfig>(node_entity)
        .unwrap()
        .clone();
    assert!(config.factory.is_some());

    // Unbound first, then bound to a quiet source: a sampler slot getting its next sound.
    let mut graph = Graph::new(SteamAudioNode::default(), config, RATE);
    graph.energy(10);
    graph.set(SteamAudioNode::new(quiet));
    let first: Vec<f32> = (0..10)
        .map(|_| {
            let (l, r) = graph.energy(1);
            l + r
        })
        .collect();
    let (l, r) = graph.energy(40);
    let steady = l + r;
    assert!(steady > 0.0, "the quiet source is heard");
    let loudest = first.iter().copied().fold(0.0, f32::max);
    assert!(
        loudest <= 1.5 * steady,
        "no burst louder than the source's own level: {loudest} vs {steady}"
    );
}

#[test]
fn the_tail_plays_out_after_the_input_stops() {
    let mut app = app();
    app.world_mut()
        .spawn((SpatialListener, Transform::default()));
    let source = app
        .world_mut()
        .spawn((
            SpatialSource::default(),
            SteamAudioNode::default(),
            Transform::from_xyz(2.0, 0.0, 0.0),
        ))
        .id();
    settle(&mut app, &[source]);
    let config = app
        .world()
        .get::<SteamAudioNodeConfig>(source)
        .unwrap()
        .clone();
    let mut graph = Graph::new(SteamAudioNode::new(source), config, RATE);
    graph.energy(40);
    // The frame in flight comes out after the input has gone silent.
    let (l, r) = graph.run(1, 0.0);
    assert!(l + r > 1e-6, "the queued frame is not cut: {l} / {r}");
    // Long after, the node is silent (and has stopped processing).
    graph.run(100, 0.0);
    let (l, r) = graph.run(5, 0.0);
    assert!(l + r == 0.0, "silent once rung out: {l} / {r}");
    // And it starts again when the input does.
    graph.energy(10);
    let (l, r) = graph.energy(10);
    assert!(r > 2.0 * l && r > 1e-6, "plays again: {l} / {r}");
}
