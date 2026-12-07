//! `VAEL_AUDIO_TRACE=1`: uma linha de log (`target: "audio_trace"`) por som
//! que arranca — one-shots, loops nativos e loops de script — com o relógio
//! de parede desde o arranque, para alinhar com uma gravação do áudio.

use std::sync::OnceLock;
use std::time::Instant;

use bevy::prelude::*;

fn start() -> Option<Instant> {
    static ON: OnceLock<Option<Instant>> = OnceLock::new();
    *ON.get_or_init(|| {
        matches!(std::env::var("VAEL_AUDIO_TRACE").as_deref(), Ok("1"))
            .then(Instant::now)
    })
}

/// Está ligado? (barato: um `OnceLock`).
pub fn enabled() -> bool {
    start().is_some()
}

/// Regista um arranque de som. `kind` = one-shot/loop/…; `what` = clip;
/// `pos` = posição do emissor; `extra` = ganho/bus/etc.
pub fn sound(kind: &str, what: &str, pos: Option<Vec3>, extra: &str) {
    let Some(t0) = start() else { return };
    let t = t0.elapsed().as_secs_f64();
    match pos {
        Some(p) => info!(
            target: "audio_trace",
            "t={t:.3} {kind} {what} pos=({:.1},{:.1},{:.1}) {extra}",
            p.x, p.y, p.z
        ),
        None => info!(target: "audio_trace", "t={t:.3} {kind} {what} {extra}"),
    }
}

fn list(var: &str) -> Vec<String> {
    std::env::var(var)
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// QA: `VAEL_AUDIO_SOLO=a,b` só deixa arrancar os sons cujo caminho contém
/// um dos pedaços; `VAEL_AUDIO_MUTE=a,b` cala os que contêm. Isola uma fonte
/// para a gravar sozinha.
pub fn allowed(what: &str) -> bool {
    static FILTER: OnceLock<(Vec<String>, Vec<String>)> = OnceLock::new();
    let (solo, mute) = FILTER.get_or_init(|| (list("VAEL_AUDIO_SOLO"), list("VAEL_AUDIO_MUTE")));
    (solo.is_empty() || solo.iter().any(|s| what.contains(s.as_str())))
        && !mute.iter().any(|s| what.contains(s.as_str()))
}
