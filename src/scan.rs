//! Automatic, gradual roster scan.
//!
//! Instead of one heavy scan that freezes the game, a few milliseconds of
//! work are done at a time on the game's main thread:
//!
//! * Hachimi's per-frame present callback (render thread) only checks a
//!   timer and, a few times a second, queues one `tick` on the main thread.
//! * Each tick stops after [`BUDGET`]. Veterans already read are kept, so a
//!   tick only reads ones it hasn't seen. The roster dictionary's
//!   count/version tells us when something was added or removed.
//! * Skill names load on a background thread (our own SQLite).
//! * Every [`REFRESH`] everything is re-read gradually, to pick up locks and
//!   favourites; "Re-scan now" does the same at once.
//!
//! Results are published as an immutable snapshot that the UI, the badge
//! hook and the pop-out panel read without ever waiting on the game.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::il2cpp as il;
use crate::scoring::{self, Preset, Verdict, Veteran};
use crate::{hook, master, presets, roster};

/// Main-thread time one tick may use.
const BUDGET: Duration = Duration::from_millis(3);
/// Tick spacing while there is work left, and when idle.
const TICK_BUSY_MS: u64 = 100;
const TICK_IDLE_MS: u64 = 1000;
/// How often everything is re-read (locks, favourites).
const REFRESH: Duration = Duration::from_secs(600);
/// While veterans are still being read, rescore at most this often.
const PARTIAL_SCORE_EVERY: Duration = Duration::from_millis(1500);

static BUSY: AtomicBool = AtomicBool::new(true);
static LAST_TICK_MS: AtomicU64 = AtomicU64::new(0);
static DIRTY: AtomicBool = AtomicBool::new(true);
static FORCE: AtomicBool = AtomicBool::new(false);
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

#[derive(Default)]
pub struct Snapshot {
    pub roster: Vec<Veteran>,
    pub verdicts: Vec<Verdict>,
    pub preset: Option<Preset>,
    /// Veterans in the account, and how many of those are read.
    pub total: usize,
    pub read: usize,
    pub logged_in: bool,
    pub scored_at: Option<Instant>,
    /// Bumped on every publish, so watchers can tell something changed.
    pub serial: u64,
}

/// What a badge shows: colour and icon (index into `scoring::BADGE_ICONS`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Badge {
    pub rgba: [f32; 4],
    pub icon: u8,
}

static SNAPSHOT: LazyLock<Mutex<Arc<Snapshot>>> = LazyLock::new(|| Mutex::new(Arc::new(Snapshot::default())));
static COLORS: LazyLock<Mutex<Arc<HashMap<i32, (i32, Badge)>>>> = LazyLock::new(|| Mutex::new(Arc::default()));

/// The latest results. Never waits long (the lock is only held to swap an Arc).
pub fn snapshot() -> Arc<Snapshot> {
    SNAPSHOT.lock().map(|g| g.clone()).unwrap_or_default()
}

/// Badge colour for a veteran, or None for Keep / unknown. Never blocks.
/// `card_id` must match too, so a friend's or rental veteran that happens to
/// share an id with one of yours never gets your badge.
pub fn color(trained_id: i32, card_id: i32) -> Option<Badge> {
    let c = COLORS.try_lock().ok()?.clone();
    c.get(&trained_id).filter(|(card, _)| *card == card_id).map(|(_, col)| *col)
}

/// Changes whenever new grades are published (for the badge hook's memo).
pub fn colors_version() -> usize {
    COLORS_GEN.load(Ordering::Acquire)
}

static COLORS_GEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

/// Rescore soon (preset or skill names changed).
pub fn mark_dirty() {
    DIRTY.store(true, Ordering::Relaxed);
}

/// Re-read every veteran now.
pub fn force_rescan() {
    FORCE.store(true, Ordering::Relaxed);
    BUSY.store(true, Ordering::Relaxed);
}

pub fn busy() -> bool {
    BUSY.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------ driving
//
// The scan runs as a self-renewing callback on the game's main thread: each
// run queues the next one for the following frame, and does real work only
// when its timer is due. Nothing is ever queued from another thread except to
// start the chain once (or restart it from the menu), so when the game quits
// and stops running main-thread callbacks, the chain simply ends. (v0.3.0
// queued work from the render thread every frame, which could hang the game
// while it was closing.)

static CHAIN_ALIVE_MS: AtomicU64 = AtomicU64::new(0);
/// Set to stop the chain for good (kept for a future quit signal).
static STOPPED: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    EPOCH.elapsed().as_millis() as u64
}

fn chain_alive() -> bool {
    let last = CHAIN_ALIVE_MS.load(Ordering::Relaxed);
    last != 0 && now_ms().saturating_sub(last) < 3000
}

/// Start the main-thread chain if it isn't running. Safe from any thread
/// while the game is running normally.
pub fn poke() {
    if STOPPED.load(Ordering::Relaxed) || chain_alive() {
        return;
    }
    // Mark alive now so repeated pokes don't queue more than one start. If an
    // earlier queued call was only delayed (loading screen), the extra one is
    // dropped on the next frame (see `frame`).
    CHAIN_ALIVE_MS.store(now_ms(), Ordering::Relaxed);
    queue();
}

/// From the game's main thread (e.g. inside the badge hook): restart if needed.
pub fn poke_main() {
    poke();
}

/// Set once the chain has run at least once.
static EVER_RAN: AtomicBool = AtomicBool::new(false);

pub unsafe extern "C" fn on_present(_swapchain: *mut c_void, _ud: *mut c_void) {
    // Used only to get the chain going at start-up: a start queued too early
    // (before the game can run main-thread work) is lost, so keep retrying
    // until it has run once. After that the chain renews itself, and this
    // callback never queues anything again (so nothing is queued from here
    // while the game is closing).
    if !EVER_RAN.load(Ordering::Relaxed) {
        let _ = std::panic::catch_unwind(poke);
    }
}

/// Register with Hachimi's per-frame callback. False if unavailable.
pub fn register() -> bool {
    match crate::api::api().hachimi_register_present_callback {
        Some(reg) => unsafe { reg(Some(on_present), std::ptr::null_mut()) },
        None => false,
    }
}

fn queue() {
    if !crate::api::run_on_main(frame) {
        crate::warn!("scan: could not queue main-thread work");
    }
}

/// The game window is closing: stop all background work for good, and make
/// the badge hook a pass-through, so nothing of ours runs during shutdown.
pub fn on_quit(definite: bool) {
    if definite && !DEFINITE_QUIT.swap(true, Ordering::Relaxed) {
        // Timing for "closing is slow" reports: the gap from the close
        // request to this line is the game's own shutdown, not ours.
        let at = QUIT_AT_MS.load(Ordering::Relaxed);
        crate::info!("scan: game window destroyed ({} ms after the close request)", if at == 0 { 0 } else { now_ms().saturating_sub(at) });
    }
    if !STOPPED.swap(true, Ordering::Relaxed) {
        WAS_ACTIVE.store(hook::ACTIVE.swap(false, Ordering::Relaxed), Ordering::Relaxed);
        QUIT_AT_MS.store(now_ms().max(1), Ordering::Relaxed);
        crate::files::stop();
        crate::info!("scan: game window closing; plugin work paused");
    }
}

/// A close the game cancelled (e.g. it asked "quit?" and you said no): the
/// window keeps getting ordinary messages a few seconds later, so resume.
/// Runs on the main thread (window procedure).
fn maybe_resume() {
    let at = QUIT_AT_MS.load(Ordering::Relaxed);
    if at == 0 || DEFINITE_QUIT.load(Ordering::Relaxed) || now_ms().saturating_sub(at) < 5000 {
        return;
    }
    QUIT_AT_MS.store(0, Ordering::Relaxed);
    STOPPED.store(false, Ordering::Relaxed);
    hook::ACTIVE.store(WAS_ACTIVE.load(Ordering::Relaxed), Ordering::Relaxed);
    crate::files::resume();
    crate::info!("scan: game still running; plugin work resumed");
    CHAIN_ALIVE_MS.store(0, Ordering::Relaxed);
    poke();
}

static QUIT_AT_MS: AtomicU64 = AtomicU64::new(0);
static DEFINITE_QUIT: AtomicBool = AtomicBool::new(false);
static WAS_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
mod quit_watch {
    use std::ffi::c_void;
    type Hwnd = *mut c_void;
    type SubProc = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;
    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(tid: u32, f: unsafe extern "system" fn(Hwnd, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(h: Hwnd) -> i32;
        fn GetClassNameW(h: Hwnd, buf: *mut u16, n: i32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    #[link(name = "comctl32")]
    extern "system" {
        fn SetWindowSubclass(h: Hwnd, f: SubProc, id: usize, data: usize) -> i32;
        fn DefSubclassProc(h: Hwnd, m: u32, w: usize, l: isize) -> isize;
    }
    const WM_CLOSE: u32 = 0x0010;
    const WM_DESTROY: u32 = 0x0002;
    const WM_QUERYENDSESSION: u32 = 0x0011;
    const WM_ENDSESSION: u32 = 0x0016;
    const WM_SYSCOMMAND: u32 = 0x0112;
    const SC_CLOSE: usize = 0xF060;
    const WM_PAINT: u32 = 0x000F;
    const WM_MOUSEMOVE: u32 = 0x0200;

    unsafe extern "system" fn sub(h: Hwnd, m: u32, w: usize, l: isize, _id: usize, _d: usize) -> isize {
        let definite = matches!(m, WM_DESTROY | WM_ENDSESSION);
        let closing = definite
            || matches!(m, WM_CLOSE | WM_QUERYENDSESSION)
            || (m == WM_SYSCOMMAND && (w & 0xFFF0) == SC_CLOSE);
        if closing {
            super::on_quit(definite);
        } else if m == WM_PAINT || m == WM_MOUSEMOVE {
            super::maybe_resume();
        }
        unsafe { DefSubclassProc(h, m, w, l) }
    }

    unsafe extern "system" fn each(h: Hwnd, found: isize) -> i32 {
        let mut buf = [0u16; 64];
        let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), 64) };
        let name = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if unsafe { IsWindowVisible(h) } != 0 && name == "UnityWndClass" {
            unsafe { *(found as *mut Hwnd) = h };
            return 0;
        }
        1
    }

    /// Watch the game window (owned by this, the main, thread). True once set up.
    pub fn install() -> bool {
        let mut found: Hwnd = std::ptr::null_mut();
        unsafe { EnumThreadWindows(GetCurrentThreadId(), each, &mut found as *mut Hwnd as isize) };
        if found.is_null() {
            return false;
        }
        let ok = unsafe { SetWindowSubclass(found, sub, 0x5550_4131, 0) } != 0;
        if ok {
            crate::info!("scan: watching the game window for close");
        }
        ok
    }
}

#[cfg(not(windows))]
mod quit_watch {
    pub fn install() -> bool {
        true
    }
}

/// Microseconds since start when `frame` last ran.
static LAST_FRAME_US: AtomicU64 = AtomicU64::new(0);

/// Runs once per frame on the main thread; queues itself for the next frame.
unsafe extern "C" fn frame() {
    if STOPPED.load(Ordering::Relaxed) {
        return;
    }
    // Callbacks queued for the same frame run back to back. If another one
    // ran less than 2 ms ago this is a duplicate: drop it so only one chain
    // continues.
    let us = EPOCH.elapsed().as_micros() as u64;
    let prev = LAST_FRAME_US.swap(us, Ordering::AcqRel);
    if prev != 0 && us.saturating_sub(prev) < 2000 {
        return;
    }
    if !EVER_RAN.swap(true, Ordering::Relaxed) {
        crate::info!("scan: background reading started");
    }
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if !WATCHING.load(Ordering::Relaxed) && quit_watch::install() {
        WATCHING.store(true, Ordering::Relaxed);
    }
    let now = now_ms();
    CHAIN_ALIVE_MS.store(now, Ordering::Relaxed);
    let gap = if BUSY.load(Ordering::Relaxed) { TICK_BUSY_MS } else { TICK_IDLE_MS };
    if now.saturating_sub(LAST_TICK_MS.load(Ordering::Relaxed)) >= gap {
        LAST_TICK_MS.store(now, Ordering::Relaxed);
        tick();
    }
    crate::portraits::step();
    if !STOPPED.load(Ordering::Relaxed) {
        queue();
    }
}

fn tick() {
    il::begin_tick();
    let t0 = Instant::now();
    let r = std::panic::catch_unwind(tick_inner);
    crate::perf::note_tick(t0.elapsed());
    il::end_tick();
    if r.is_err() {
        // Something unexpected: back off to idle pace and try again later.
        BUSY.store(false, Ordering::Relaxed);
        crate::error!("scan: tick failed");
    }
    LAST_TICK_MS.store(now_ms(), Ordering::Relaxed);
}

// ------------------------------------------------------------------ work

struct Work {
    vets: HashMap<i32, (Veteran, u32)>,
    gen: u32,
    gen_at: Instant,
    favs: HashMap<i32, i32>,
    favs_gen: u32,
    stamp: (i32, i32),
    complete: bool,
    changed: bool,
    last_score: Option<Instant>,
    logged_in: bool,
    total: usize,
    serial: u64,
    /// Veterans left to read, and the (dictionary, stamp, round) they're for.
    plan: Vec<usize>,
    plan_key: Option<(usize, (i32, i32), u32)>,
}

static WORK: LazyLock<Mutex<Work>> = LazyLock::new(|| {
    Mutex::new(Work {
        vets: HashMap::new(),
        gen: 1,
        gen_at: Instant::now(),
        favs: HashMap::new(),
        favs_gen: 0,
        stamp: (-1, -1),
        complete: false,
        changed: false,
        last_score: None,
        logged_in: false,
        total: 0,
        serial: 0,
        plan: Vec::new(),
        plan_key: None,
    })
});

fn tick_inner() {
    let start = Instant::now();
    let deadline = start + BUDGET;
    crate::ensure_started();
    crate::files::poll();
    master::start_loading();

    // Roster first (it's what the panel shows), with up to 2/3 of the budget;
    // the badge-hook search gets the rest, so neither starves the other.
    let roster_busy = roster_step(start + BUDGET * 2 / 3);
    // Hook the known roster icon directly (a handful of lookups).
    static FAST_TRIES: AtomicU64 = AtomicU64::new(0);
    let fast = hook::try_fast_install()
        || FAST_TRIES.fetch_add(1, Ordering::Relaxed) > 50; // give up: full search decides
    let mut discovering = false;
    if hook::discovery_pending() {
        hook::discover_step(deadline);
        // Once hooked directly, the full search only feeds the diagnostics
        // file, so it runs at the idle pace instead of keeping ticks fast.
        discovering = hook::discovery_pending() && !hook::fast_installed();
    }
    let _ = fast;
    BUSY.store(roster_busy || discovering, Ordering::Relaxed);
}

/// Read/score some of the roster. Returns whether work is left.
fn roster_step(deadline: Instant) -> bool {
    let Ok(mut w) = WORK.try_lock() else { return true };
    if FORCE.swap(false, Ordering::Relaxed) || w.gen_at.elapsed() > REFRESH {
        w.gen = w.gen.wrapping_add(1);
        w.gen_at = Instant::now();
        w.complete = false;
    }

    let work = roster::work_trained_chara_data();
    let dict = roster::data_dic(work);
    if dict.is_null() {
        // Not logged in yet (title screen): nothing to read.
        if w.logged_in || w.serial == 0 {
            if w.logged_in {
                crate::info!("scan: roster no longer available");
            }
            w.logged_in = false;
            publish(&mut w);
        }
        return false;
    }
    if !w.logged_in {
        crate::info!("scan: roster found, reading veterans");
        w.logged_in = true;
        publish(&mut w);
    }

    let stamp = il::dict_stamp(dict);
    if stamp != w.stamp {
        w.complete = false;
    }
    if !w.complete {
        read_some(&mut w, work, dict, stamp, deadline);
        if w.complete {
            crate::info!("scan: {} veterans read", w.vets.len());
        }
    }

    let dirty = DIRTY.swap(false, Ordering::Relaxed);
    let partial_due = w.last_score.map(|t| t.elapsed() > PARTIAL_SCORE_EVERY).unwrap_or(true);
    if dirty || (w.changed && (w.complete || partial_due)) {
        if !rescore(&mut w) {
            DIRTY.store(true, Ordering::Relaxed); // preset store busy: next tick
        }
    }
    !w.complete
}

/// Which veterans still need reading: walks the whole roster dictionary,
/// so it only runs when the dictionary or the refresh round changed, not on
/// every tick (with a big roster that walk alone took several ms).
fn plan(w: &mut Work, work: il::Obj, dict: il::Obj) -> Vec<il::Obj> {
    if w.favs_gen != w.gen {
        w.favs = roster::favorites(work);
        w.favs_gen = w.gen;
    }
    let tcd = roster::trained_chara_data_class();
    let values = il::dict_values(dict);
    let mut present = HashSet::with_capacity(values.len());
    let mut todo = Vec::new();
    let mut unsaved: Vec<(i32, i32)> = Vec::new();
    let mut owners: Vec<(i32, [Option<i64>; 2])> = Vec::new();
    let mut objs: Vec<(i32, il::Obj)> = Vec::new();
    for obj in values {
        if !tcd.is_null() && !il::is_a(obj, tcd) {
            continue;
        }
        let id = il::read_obscured_i32(obj, "id");
        if id == 0 {
            continue;
        }
        // Not registered to the Veteran Roster (the game's "Registered
        // N/M" doesn't count these and its list doesn't show them).
        if il::read_obscured_bool_opt(obj, "isSaved") == Some(false) {
            unsaved.push((id, il::read_i32(obj, "useType")));
            continue;
        }
        owners.push((id, OWNER_FIELDS.map(|f| il::read_long(obj, f))));
        objs.push((id, obj));
    }
    // Borrowed parents (a friend's veteran during a career) sit in the same
    // dictionary. Keep only entries whose owner fields match what nearly all
    // entries share (90%+); a field that can't be read that way is ignored.
    let mut mine: [Option<i64>; 2] = [None; 2];
    for (k, slot) in mine.iter_mut().enumerate() {
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for (_, o) in &owners {
            if let Some(v) = o[k] {
                *counts.entry(v).or_default() += 1;
            }
        }
        *slot = counts
            .iter()
            .max_by_key(|(_, n)| **n)
            .filter(|(_, n)| **n * 10 >= owners.len() * 9 && owners.len() >= 5)
            .map(|(v, _)| *v);
    }
    let mut borrowed: Vec<i32> = Vec::new();
    for ((id, obj), (_, owner)) in objs.into_iter().zip(owners.iter()) {
        if (0..2).any(|k| matches!((mine[k], owner[k]), (Some(m), Some(o)) if m != o)) {
            borrowed.push(id);
            continue;
        }
        present.insert(id);
        if w.vets.get(&id).map(|(_, g)| *g != w.gen).unwrap_or(true) {
            todo.push(obj);
        }
    }
    {
        static LOGGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
        if LOGGED.swap(unsaved.len(), Ordering::Relaxed) != unsaved.len() {
            crate::info!("scan: {} veteran(s) not registered to the roster, skipped: {:?}", unsaved.len(), unsaved);
        }
        static BORROWED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
        if BORROWED.swap(borrowed.len(), Ordering::Relaxed) != borrowed.len() {
            crate::info!(
                "scan: {} borrowed veteran(s) skipped {:?} (owner fields usable: {:?})",
                borrowed.len(),
                borrowed,
                mine.map(|m| m.is_some())
            );
        }
    }
    let before = w.vets.len();
    w.vets.retain(|id, _| present.contains(id));
    if w.vets.len() != before {
        w.changed = true;
    }
    w.total = present.len();
    todo
}

fn read_some(w: &mut Work, work: il::Obj, dict: il::Obj, stamp: (i32, i32), deadline: Instant) {
    let key = (dict as usize, stamp, w.gen);
    if w.plan_key != Some(key) {
        w.plan = plan(w, work, dict).into_iter().map(|o| o as usize).collect();
        w.plan_key = Some(key);
    }
    // The dictionary is unchanged since the plan was made (same object,
    // count and version), so the veterans in it are still the live ones.
    let mut done = 0;
    while done < w.plan.len() {
        // Always read at least one per tick, so a slow machine still finishes.
        if done > 0 && Instant::now() >= deadline {
            break;
        }
        let obj = w.plan[done] as il::Obj;
        done += 1;
        let v = roster::read_veteran(obj, &w.favs);
        if v.trained_id != 0 {
            let gen = w.gen;
            w.vets.insert(v.trained_id, (v, gen));
            w.changed = true;
        }
    }
    w.plan.drain(..done);
    let left = w.plan.len();
    if left == 0 && !DUMPED.swap(true, Ordering::Relaxed) {
        dump_veterans(&il::dict_values(dict));
    }
    if left == 0 {
        w.complete = true;
        w.stamp = stamp;
        // Anything that couldn't be read (e.g. mid-transfer) isn't counted.
        w.total = w.vets.len();
    }
}

const OWNER_FIELDS: [&str; 2] = ["viewerId", "ownerViewerId"];

static DUMPED: AtomicBool = AtomicBool::new(false);

/// Diagnostics: every plain number field of every veteran, to
/// `hachimi/parentauditor_veterans.txt` (once per session). Helps tell the
/// player's own veterans from borrowed ones.
fn dump_veterans(values: &[il::Obj]) {
    let Some(dir) = crate::api::base_dir() else { return };
    let tcd = roster::trained_chara_data_class();
    let fields: Vec<(String, String)> = crate::hook::class_fields(tcd)
        .into_iter()
        .filter_map(|l| l.split_once(": ").map(|(a, b)| (a.to_string(), b.to_string())))
        .filter(|(_, t)| {
            ["Int32", "Int64", "Boolean", "ObscuredInt", "ObscuredLong", "ObscuredBool"].iter().any(|k| t.ends_with(k))
        })
        .collect();
    let mut out = String::from("# ParentAuditor veteran fields (send if a veteran shows that isn't yours)\n");
    out.push_str(&fields.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join("\t"));
    out.push('\n');
    for &obj in values {
        if !tcd.is_null() && !il::is_a(obj, tcd) {
            continue;
        }
        let row: Vec<String> = fields
            .iter()
            .map(|(n, t)| {
                if t.ends_with("ObscuredInt") {
                    il::read_obscured_i32(obj, n).to_string()
                } else if t.ends_with("ObscuredBool") {
                    il::read_obscured_bool_opt(obj, n).map(|b| b.to_string()).unwrap_or_default()
                } else if t.ends_with("Int64") || t.ends_with("ObscuredLong") {
                    il::read_long(obj, n).map(|v| v.to_string()).unwrap_or_default()
                } else {
                    il::read_i32(obj, n).to_string()
                }
            })
            .collect();
        out.push_str(&row.join("\t"));
        out.push('\n');
    }
    let _ = std::fs::write(dir.join("parentauditor_veterans.txt"), out);
}

/// A background scoring run is in progress (only one at a time, so an older
/// result can never overwrite a newer one).
static SCORING: AtomicBool = AtomicBool::new(false);

/// Score everything read so far and publish. Scoring itself runs on a
/// background thread: with a big roster it can take tens of milliseconds,
/// which on the game's main thread showed up as stutter. False if it
/// couldn't start yet (preset store busy, or the last run still going).
fn rescore(w: &mut Work) -> bool {
    if SCORING.load(Ordering::Acquire) {
        return false;
    }
    let Some(preset) = presets::try_active() else { return false };
    let Some(lab) = crate::config::try_get().map(|c| c.lab_badges) else { return false };
    let mut roster: Vec<Veteran> = w.vets.values().map(|(v, _)| v.clone()).collect();
    roster.sort_by_key(|v| v.trained_id);
    w.changed = false;
    w.last_score = Some(Instant::now());
    w.serial += 1;
    let (total, logged_in, scored_at, serial, complete) = (w.total, w.logged_in, w.last_score, w.serial, w.complete);
    SCORING.store(true, Ordering::Release);
    let job = move || {
        let r = std::panic::catch_unwind(move || {
            let t0 = Instant::now();
            let catalog = master::cached();
            let verdicts = scoring::score_all(&preset, &catalog, &roster);
            let cards: HashMap<i32, i32> = roster.iter().map(|v| (v.trained_id, v.card_id)).collect();
            let mut badges = scoring::badges(&preset, &verdicts);
            if lab {
                // One badge per icon: a Lab pick's flask replaces its audit badge.
                let view = preset.lab_view();
                badges.extend(scoring::badges(&view, &scoring::score_all(&view, &catalog, &roster)));
            }
            let colors: HashMap<i32, (i32, Badge)> = badges
                .into_iter()
                .filter_map(|(id, (c, icon))| {
                    Some((id, (*cards.get(&id)?, Badge { rgba: c.map(|x| f32::from(x) / 255.0), icon: icon as u8 })))
                })
                .collect();
            if let Ok(mut c) = COLORS.lock() {
                *c = Arc::new(colors);
                COLORS_GEN.fetch_add(1, Ordering::AcqRel);
            }
            let n = roster.len();
            store(Snapshot { total, read: n, roster, verdicts, preset: Some(preset), logged_in, scored_at, serial });
            if complete {
                crate::files::roster_changed();
            }
            crate::perf::note_score(n, t0.elapsed());
        });
        if r.is_err() {
            crate::error!("scan: scoring failed");
        }
        SCORING.store(false, Ordering::Release);
    };
    if std::thread::Builder::new().name("pa-score".into()).spawn(job).is_err() {
        SCORING.store(false, Ordering::Release);
        w.changed = true;
        return false;
    }
    true
}

fn publish(w: &mut Work) {
    w.serial += 1;
    let old = snapshot();
    store(Snapshot {
        roster: old.roster.clone(),
        verdicts: old.verdicts.clone(),
        preset: old.preset.clone(),
        total: w.total,
        read: old.roster.len(),
        logged_in: w.logged_in,
        scored_at: old.scored_at,
        serial: w.serial,
    });
}

fn store(s: Snapshot) {
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = Arc::new(s);
    }
}
