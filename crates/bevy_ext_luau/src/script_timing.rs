//! Custo de CPU por script (`VAEL_PERF_DIAG=1`).
//!
//! O BMS corre o `pre_handling` ([`crate::seed_pre_handling`]) imediatamente
//! antes de cada callback de um contexto. O intervalo entre duas marcas é o
//! custo do callback anterior (mais o overhead do BMS por despacho); o
//! anfitrião fecha o último com [`flush`] depois do `event_handler`, e
//! [`flush`] antes do despacho descarta o intervalo que não é de script.
//! Desligado (sem a env), [`mark`] é um load atómico e nada mais.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::Instant;

#[derive(Default)]
struct State {
    open: Option<(String, Instant)>,
    acc: HashMap<String, (f64, u32)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Ligado com `VAEL_PERF_DIAG=1` (o mesmo gate do `perf_probe`).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VAEL_PERF_DIAG").ok().as_deref() == Some("1"))
}

fn close(state: &mut State, now: Instant) {
    if let Some((path, t0)) = state.open.take() {
        let e = state.acc.entry(path).or_insert((0.0, 0));
        e.0 += now.duration_since(t0).as_secs_f64() * 1000.0;
        e.1 += 1;
    }
}

/// Um callback de `path` vai correr agora: fecha o anterior e abre este.
pub fn mark(path: &str) {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    let state = guard.get_or_insert_with(State::default);
    close(state, now);
    state.open = Some((path.to_owned(), now));
}

/// Fecha o callback aberto (fim de um `event_handler`).
pub fn flush() {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(state) = guard.as_mut() {
        close(state, now);
    }
}

/// Descarta o callback aberto sem o contar (início de um despacho: o que
/// correu entre a última marca e aqui não é script).
pub fn discard() {
    if !enabled() {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(state) = guard.as_mut() {
        state.open = None;
    }
}

/// Esvazia o acumulado: `(path, ms totais, chamadas)` por custo descendente.
pub fn drain() -> Vec<(String, f64, u32)> {
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    let Some(state) = guard.as_mut() else {
        return Vec::new();
    };
    let mut rows: Vec<_> = state.acc.drain().map(|(p, (ms, n))| (p, ms, n)).collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    rows
}
