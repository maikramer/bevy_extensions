//! Errors.

use std::fmt;

/// Anything that can go wrong setting up Steam Audio or one of its objects.
#[derive(Debug)]
#[non_exhaustive]
pub enum SteamAudioError {
    /// Steam Audio itself refused (out of memory, bad settings, missing library feature).
    SteamAudio(audionimbus::SteamAudioError),
    /// The acoustic scene refused a mesh.
    Scene(audionimbus::dynamic::SceneError),
    /// A mesh could not be built.
    Mesh(audionimbus::StaticMeshError),
    /// The simulator refused a source or a simulation thread.
    Simulation(audionimbus::dynamic::SimulationError),
    /// A simulation thread could not be started.
    Thread(String),
}

impl fmt::Display for SteamAudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SteamAudio(error) => write!(f, "Steam Audio: {error}"),
            Self::Scene(error) => write!(f, "acoustic scene: {error}"),
            Self::Mesh(error) => write!(f, "acoustic mesh: {error}"),
            Self::Simulation(error) => write!(f, "simulation: {error}"),
            Self::Thread(error) => write!(f, "simulation thread: {error}"),
        }
    }
}

impl std::error::Error for SteamAudioError {}

impl From<audionimbus::SteamAudioError> for SteamAudioError {
    fn from(error: audionimbus::SteamAudioError) -> Self {
        Self::SteamAudio(error)
    }
}

impl From<audionimbus::dynamic::SceneError> for SteamAudioError {
    fn from(error: audionimbus::dynamic::SceneError) -> Self {
        Self::Scene(error)
    }
}

impl From<audionimbus::dynamic::SimulationError> for SteamAudioError {
    fn from(error: audionimbus::dynamic::SimulationError) -> Self {
        Self::Simulation(error)
    }
}

impl From<audionimbus::StaticMeshError> for SteamAudioError {
    fn from(error: audionimbus::StaticMeshError) -> Self {
        Self::Mesh(error)
    }
}
