//! Timing of everything this plugin does on the game's main thread, so a
//! "the game lags here" report can be answered from the log.
//!
//! The hook and the scan tick only add to counters (no locks, no file
//! writes). A small reporter thread looks at the counters every few seconds
//! and writes one summary line when anything was busy or slow.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const WINDOW: Duration = Duration::from_secs(5);

static HOOK_CALLS: AtomicU64 = AtomicU64::new(0);
static HOOK_SKIPS: AtomicU64 = AtomicU64::new(0);
static HOOK_US: AtomicU64 = AtomicU64::new(0);
static HOOK_MAX_US: AtomicU64 = AtomicU64::new(0);
static TICKS: AtomicU64 = AtomicU64::new(0);
static TICK_US: AtomicU64 = AtomicU64::new(0);
static TICK_MAX_US: AtomicU64 = AtomicU64::new(0);
static SCORES: AtomicU64 = AtomicU64::new(0);
static SCORE_MAX_US: AtomicU64 = AtomicU64::new(0);
static SCORE_N: AtomicU64 = AtomicU64::new(0);

fn us(d: Duration) -> u64 {
    d.as_micros().min(u128::from(u64::MAX)) as u64
}

fn start() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("pa-perf".into()).spawn(|| loop {
        std::thread::sleep(WINDOW);
        report();
    });
}

/// One badge-hook call (after the game's own method), and whether it was
/// answered from the per-icon memo without touching Unity.
pub fn note_hook(d: Duration, skipped: bool) {
    let t = us(d);
    HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
    if skipped {
        HOOK_SKIPS.fetch_add(1, Ordering::Relaxed);
    }
    HOOK_US.fetch_add(t, Ordering::Relaxed);
    HOOK_MAX_US.fetch_max(t, Ordering::Relaxed);
    start();
}

/// One scan tick on the main thread.
pub fn note_tick(d: Duration) {
    let t = us(d);
    TICKS.fetch_add(1, Ordering::Relaxed);
    TICK_US.fetch_add(t, Ordering::Relaxed);
    TICK_MAX_US.fetch_max(t, Ordering::Relaxed);
    start();
}

/// One scoring run (background thread).
pub fn note_score(n: usize, d: Duration) {
    SCORES.fetch_add(1, Ordering::Relaxed);
    SCORE_MAX_US.fetch_max(us(d), Ordering::Relaxed);
    SCORE_N.store(n as u64, Ordering::Relaxed);
    start();
}

fn report() {
    let calls = HOOK_CALLS.swap(0, Ordering::Relaxed);
    let skips = HOOK_SKIPS.swap(0, Ordering::Relaxed);
    let hook_us = HOOK_US.swap(0, Ordering::Relaxed);
    let hook_max = HOOK_MAX_US.swap(0, Ordering::Relaxed);
    let ticks = TICKS.swap(0, Ordering::Relaxed);
    let tick_us = TICK_US.swap(0, Ordering::Relaxed);
    let tick_max = TICK_MAX_US.swap(0, Ordering::Relaxed);
    let scores = SCORES.swap(0, Ordering::Relaxed);
    let score_max = SCORE_MAX_US.swap(0, Ordering::Relaxed);
    // Quiet unless something happened worth looking at: icons being filled
    // (a list screen is open) or a slow main-thread moment.
    if calls == 0 && tick_max < 8_000 && scores == 0 {
        return;
    }
    let ms = |x: u64| x as f64 / 1000.0;
    crate::info!(
        "perf {}s: badge hook {} call(s) ({} memo), {:.1} ms total, slowest {:.2} ms | scan {} tick(s), {:.1} ms total, slowest {:.2} ms | scoring {} run(s) off-thread, slowest {:.1} ms for {}",
        WINDOW.as_secs(),
        calls,
        skips,
        ms(hook_us),
        ms(hook_max),
        ticks,
        ms(tick_us),
        ms(tick_max),
        scores,
        ms(score_max),
        SCORE_N.load(Ordering::Relaxed),
    );
}
