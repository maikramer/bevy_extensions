# bevy_audionimbus

[Steam Audio](https://valvesoftware.github.io/steam-audio/) for [Bevy](https://bevy.org), through
[audionimbus](https://crates.io/crates/audionimbus).

Sounds are heard from where they are: binaural rendering through an HRTF, distance attenuation,
air absorption, directivity, **occlusion and transmission by real geometry**, and optionally
**ray-traced reflections** — a convolution reverb whose impulse response comes from the room
you are standing in.

audionimbus ships its own Bevy module, but it is built for Bevy 0.19 and deliberately stops at
the simulation results. This crate is for Bevy 0.20 and goes the whole way to the speakers:

- **ECS side** — `SpatialListener`, `SpatialSource` and `AcousticMesh` components; the scene and
  the sources are kept in step with your transforms. The simulations run on threads of their
  own, never on Bevy's schedule: once per frame the game publishes listener and sources, the
  threads simulate them and go back to sleep — no core is kept busy between frames.
- **DSP side** — a `SpatialProcessor` per source that applies the latest results to samples:
  direct effect → binaural effect, plus reflection convolution → ambisonics decode. Lock-free and
  allocation-free in the audio callback; results superseded by newer ones are freed on the
  simulation threads, never in the callback.
- **Playback backends** — `bevy_audio` (`SpatialAudioPlayer`, on by default) and
  [kira](https://crates.io/crates/kira) (`SpatialEffectBuilder`, feature `kira`) and
  [Firewheel](https://crates.io/crates/firewheel) / [bevy_seedling](https://crates.io/crates/bevy_seedling)
  (`SteamAudioNode`, feature `firewheel`). Anything else can drive a `SpatialProcessor` directly.

| bevy_audionimbus | Bevy | audionimbus | Steam Audio |
|------------------|------|-------------|-------------|
| 0.1              | 0.20 | 0.17        | 4.8         |

Every release is published to [crates.io](https://crates.io/crates/bevy_audionimbus) and, with the
same version, to the Connected Rails cargo registry on
[Forgejo](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/packages), whose
[releases](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/releases) carry the
changelog and the `.crate` file. To take it from there instead:

```toml
# .cargo/config.toml
[registries.forgejo]
index = "sparse+https://git.connected-rails.org/api/packages/Connected-Rails/cargo/"
```

```toml
# Cargo.toml
[dependencies]
bevy_audionimbus = { version = "0.1", registry = "forgejo" }
```

## The Steam Audio library

audionimbus links Steam Audio's native library (`phonon`). Either let it download the library at
build time:

```toml
[dependencies]
bevy_audionimbus = { version = "0.1", features = ["auto-install"] }
```

or download `steamaudio_4.8.1.zip` from the
[Steam Audio releases](https://github.com/ValveSoftware/steam-audio/releases) and point the linker
at the directory for your platform (`STEAMAUDIO_LIB_DIR=…/lib/linux-x64`). Building needs clang
(bindgen).

`libphonon.so` / `phonon.dll` / `libphonon.dylib` is loaded at run time, so ship it next to your
executable. With `auto-install`, `cargo run` and `cargo test` find it on their own (the library
sits in `target/`); a library elsewhere (`STEAMAUDIO_LIB_DIR`), or a binary started by hand, needs
it on the library path (`LD_LIBRARY_PATH` on Linux).

## Quick start

```rust,no_run
use bevy::prelude::*;
use bevy_audionimbus::prelude::*;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        // After DefaultPlugins: the bevy_audio backend registers with Bevy's AudioPlugin.
        .add_plugins(SteamAudioPlugin::default())
        .add_systems(Startup, setup)
        .run();
}

fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    // The ear: usually put on the camera entity.
    commands.spawn((SpatialListener, Transform::from_xyz(0.0, 1.7, 0.0)));

    // A wall that blocks sound. Acoustic meshes should be coarse stand-ins.
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(6.0, 4.0, 0.3))),
        AcousticMesh::new(AcousticMaterial::BRICK),
        Transform::from_xyz(0.0, 2.0, -3.0),
    ));

    // A looping sound behind it.
    commands.spawn((
        SpatialAudioPlayer(assets.load("sounds/engine.ogg")),
        PlaybackSettings::LOOP,
        SpatialSource::default(),
        Transform::from_xyz(0.0, 1.0, -6.0),
    ));
}
```

`examples/orbit.rs` runs without a window: a tone circling your head and passing behind a concrete
wall (`cargo run --example orbit --features auto-install`, headphones on).

## Sources

`SpatialSource` says what is simulated for a source:

| field                  | default   | meaning                                                         |
|------------------------|-----------|-----------------------------------------------------------------|
| `distance_attenuation` | `Default` | inverse distance; `InverseDistance { min_distance }`, `Off`     |
| `air_absorption`       | `true`    | treble fades faster with distance                               |
| `occlusion`            | `Raycast` | `Off`, `Raycast` (one ray), `Volumetric { radius, samples }`   |
| `transmission`         | `true`    | an occluded sound comes through the occluder's material         |
| `directivity`          | `None`    | weighted dipole radiation pattern                               |
| `reflections`          | `false`   | ray-traced reflections (needs `SteamAudioSettings::reflections`); with more reflecting sources than `ReflectionsSettings::max_sources`, the nearest ones get them |
| `direct_gain`, `reflections_gain` | `1.0` | linear gains, ramped per frame                      |
| `spatial_blend`        | `1.0`     | 0 = plain stereo, 1 = fully binaural                            |
| `bilinear_hrtf`        | `true`    | bilinear HRTF interpolation (smoother for moving sources) instead of nearest |

Changing the component takes effect on the next frame; switching `reflections` recreates the
simulator source. A new source is silent until the simulator has taken it in and simulated it
once — nobody knows how loud it is before that; one that is removed fades out over one frame.

## Geometry and materials

`AcousticMesh` puts triangles into the acoustic scene: the entity's own `Mesh3d`
(`AcousticMesh::new`), a separate mesh asset (`from_mesh`, e.g. a simplified collision mesh), or
raw triangles (`from_triangles`). They become a Steam Audio *static* mesh in world space; when the
transform, the mesh or the component changes, the mesh is rebuilt — fine for a door, not for
something moving every frame. Mesh assets must stay readable on the CPU
(`RenderAssetUsages::MAIN_WORLD`).

`AcousticMaterial` gives absorption, scattering and transmission in three bands (below 800 Hz,
800 Hz – 8 kHz, above 8 kHz). Steam Audio's presets are constants: `GENERIC`, `BRICK`, `CONCRETE`,
`CERAMIC`, `GRAVEL`, `CARPET`, `GLASS`, `PLASTER`, `WOOD`, `METAL`, `ROCK`.

## Settings

```rust,no_run
use bevy_audionimbus::prelude::*;

let plugin = SteamAudioPlugin::new(SteamAudioSettings {
    sampling_rate: 48_000,
    frame_size: 512, // latency: one frame, 10.7 ms here
    reflections: Some(ReflectionsSettings {
        num_rays: 4096,
        num_bounces: 16,
        duration: 1.5,
        ..Default::default()
    }),
    ..Default::default()
});
```

The settings are read once, when the plugin builds. If Steam Audio cannot be set up, the plugin
logs an error and stays inert: the game runs without spatial audio.

## Backends

### bevy_audio

`SpatialAudioPlayer(Handle<AudioSource>)` next to a `SpatialSource`. Once the clip has loaded, it
is decoded once (shared by every player of the same clip), downmixed to mono — the average of its
channels — and resampled to the plugin's sampling rate; then an `AudioPlayer<SpatializedAudio>` is
inserted, which Bevy plays and controls like any other (`AudioSink`: volume, pause, seek,
despawn). Decoding happens on the main thread when a clip is first played, so a long clip costs
that frame its decode time and its length in memory (4 bytes a sample).

`PlaybackSettings::spatial` is forced off. Looping, `start_position` and `duration` are carried out
by the decoder itself (Bevy's loop replays a buffered first pass, which would freeze the
spatialisation); a loop repeats the selected section. A sound that ends plays on until its reverb
has rung out. Replacing the `SpatialAudioPlayer` of a playing entity restarts it with the new
clip. A player starts one frame after its clip has loaded.

### kira

With the `kira` feature, a source's sub-track gets a `SpatialEffectBuilder`:

```rust,ignore
let effect = SpatialEffectBuilder::new(steam_audio.processor(&handle)?);
let track = manager.add_sub_track(TrackBuilder::new().with_effect(effect))?;
```

Use a plain sub-track, not a kira spatial track, or the sound is panned twice. The mixer has to
run at the plugin's sampling rate; on a mismatch the effect logs an error and passes the audio
through.

### Firewheel and bevy_seedling

With the `firewheel` feature, `SteamAudioNode` is a Firewheel audio node (two inputs, two outputs)
that spatialises whatever runs through it from the position of a `SpatialSource` entity. With
bevy_seedling it is a sample effect:

```rust,ignore
app.register_node::<SteamAudioNode>()
    .steam_audio_sources_through::<EffectOf>(); // a seedling effect belongs to its player

commands.spawn((
    SamplePlayer::new(assets.load("engine.ogg")).looping(),
    SpatialSource::default(),
    Transform::from_xyz(4.0, 0.0, -2.0),
    sample_effects![SteamAudioNode::default()],
));
```

The node carries its source entity as its only parameter, so a sampler pool can reuse one node
for one sound after another; an unbound node binds itself to the `SpatialSource` on its own
entity, its parent, or the target of a relationship registered as above. Leave out seedling's
`SpatialBasicNode` / `HrtfNode` on such a player, or the sound is panned twice. The stream has
to run at the plugin's sampling rate; on a mismatch the node logs an error and passes the audio
through. The feature depends on `firewheel-core` 0.15 only. That is the Firewheel bevy_seedling's
Bevy 0.20 port builds on ([PR #137](https://github.com/corvusprudens/bevy_seedling/pull/137), not
released yet); bevy_seedling 0.8 and older are for earlier Bevy versions.

### Anything else

```rust,ignore
let mut processor = steam_audio.processor(&handle)?; // SpatialSourceHandle of the source
// in the audio callback:
processor.process(&mono_in, &mut stereo_interleaved_out);
```

`SteamAudio::processor_factory()` returns a `Send + Sync` factory for building processors off
the main thread. `ProcessorFactory::processor_for_entity` builds one that looks its source up by
entity and can be rebound with `SpatialProcessor::set_source`, for backends that reuse a
processor across sounds.

## Limitations

- One listener.
- Static geometry only (no instanced or dynamic meshes yet); moving geometry is rebuilt.
- Steam Audio cannot take in new sources or geometry while a simulation runs. With reflections on,
  a frame that adds or removes sources or meshes waits for the reflections pass in progress, so
  its direct sound comes a pass late.
- Per-source convolution reflections; no listener-centric reverb, no baked reflections or
  pathing yet.
- No multiplayer state: everything here is local presentation, driven by local transforms.

## Contributing

See [CONTRIBUTING.md](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/src/branch/main/CONTRIBUTING.md): building, tests (cargo-nextest against the real Steam
Audio library), Conventional Commits and the automatic releases.

## License

Licensed under the [MIT License](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/src/branch/main/LICENSE).
It was written for [Connected Rails](https://git.connected-rails.org/Connected-Rails/connected-rails).

audionimbus is MIT/Apache-2.0; Steam Audio is Apache-2.0. Both remain under their own licences.
