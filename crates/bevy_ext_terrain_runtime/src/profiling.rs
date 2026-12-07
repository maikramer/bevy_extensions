//! Instrumentação de profiling do terreno — contrato `viber::profiler::{Group, timed}`
//! somado à macro [`terrain_profile_span!`] (porte de `voxel-framework/src/profile.rs`).

use bevy::ecs::system::{IntoSystem, SystemInput};

/// Grupos de instrumentação do monólito. Só o subconjunto que o terreno usa
/// sobrevive aqui; os restantes são relevantes para o host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    /// Sistemas do terreno (bootstrap, passe de LOD, edições vivas, tint).
    Terrain,
}

/// Abre uma sonda de profiling (`bevy_ext_core::perf_probe::Probe`) e, quando
/// a feature `tracing` está ativa, também um span `tracing::info_span!`.
///
/// Sem a feature `tracing`, o braço tracing compila para nada (zero overhead).
#[macro_export]
macro_rules! terrain_profile_span {
    ($name:expr) => {
        let _terrain_perf_probe = bevy_ext_core::perf_probe::Probe::new($name);
        #[cfg(feature = "tracing")]
        let _terrain_tracing_span = ::tracing::info_span!($name).entered();
    };
}

/// Embrulha um sistema com a instrumentação do grupo. Passe-travessia: o
/// sistema entra e sai igual; os hot paths internos emitem sondas via
/// [`terrain_profile_span!`].
pub fn timed<I, O, M, S>(group: Group, system: S) -> impl IntoSystem<I, O, M>
where
    I: SystemInput,
    S: IntoSystem<I, O, M>,
{
    let _ = group;
    system
}
