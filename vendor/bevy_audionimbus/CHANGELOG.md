# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/compare/v0.2.0...v0.2.1) - 2026-11-19

### Added

- *(firewheel)* add Firewheel/bevy_seedling playback backend ([#7](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/pulls/7))

### Changed

- relicense from EUPL-1.2 to MIT; 0.2.0 and earlier stay under EUPL-1.2 ([#7](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/pulls/7))

## [0.2.0](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/compare/v0.1.0...v0.2.0) - 2026-11-18

### Fixed

- [**breaking**] pace the simulation, keep the audio thread clean, fix playback ([#2](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/pulls/2))

### Other

- push release branches and publish to forgejo packages ([#4](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/pulls/4))
- speed up ci, release with release-plz and check commit titles ([#1](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/pulls/1))

## [0.1.0](https://git.connected-rails.org/Connected-Rails/bevy_audionimbus/releases/tag/v0.1.0) - 2026-11-18

### Added

- Steam Audio for Bevy 0.20 through audionimbus 0.17: `SpatialListener`, `SpatialSource` and
  `AcousticMesh` components, simulation threads, a lock-free `SpatialProcessor` per source
  (direct, binaural, convolution reflections, ambisonics decode) and playback through
  `bevy_audio` (`SpatialAudioPlayer`) or kira (`SpatialEffectBuilder`).
