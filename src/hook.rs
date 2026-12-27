//! The one place this plugin hooks the game: the method that fills a roster
//! icon with a veteran. Safety measures, in order:
//!
//! 1. **Nothing is guessed blind.** The target is found by scanning the game's
//!    metadata for UI methods that take a `TrainedCharaData`. A method is only
//!    eligible if it is an instance method on a Unity `Component`, returns
//!    `void`, takes at most 5 parameters, and none of them is a float or a
//!    struct (so forwarding every argument as a machine word is exact).
//!    If the game renames things, nothing matches and no hook is installed.
//! 2. **The game's code always runs first, unchanged.** Our hook calls the
//!    original with the exact same arguments, then looks at the result.
//! 3. **Everything after that is guarded.** We check the icon really is the
//!    hooked class and the argument really is a `TrainedCharaData` before
//!    touching either. Any panic is caught. After 5 failures the hook turns
//!    itself into a pure pass-through for the rest of the session.
//! 4. **Read-only for game data.** The only change made is a badge child
//!    object on the icon. No game data is written and nothing is sent anywhere.
//! 5. **Kill switch.** "Show badges" off makes the hook a pass-through at once;
//!    left off, no hook is installed at the next start.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use crate::api::api;
use crate::il2cpp::{self as il, c_to_string, ex, Class, Obj};
use crate::{config, roster, unity};

const T_VOID: i32 = 0x01;
const MAX_FAILURES: u32 = 5;
const SLOT_COUNT: usize = 6;

pub static ACTIVE: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);
static BADGES_DRAWN: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone)]
pub struct Candidate {
    pub key: String,
    pub argc: u32,
    pub data_index: u32,
    /// Offset of the TrainedCharaData field inside the argument, when the
    /// method receives a wrapper object that holds the veteran.
    pub data_field: Option<usize>,
    pub rank: i32,
    pub method: usize,
    pub class: usize,
}

#[derive(Default)]
pub struct Status {
    pub candidates: Vec<Candidate>,
    pub installed: Vec<String>,
    pub message: String,
}

pub static STATUS: Mutex<Status> = Mutex::new(Status { candidates: Vec::new(), installed: Vec::new(), message: String::new() });

pub fn status() -> std::sync::MutexGuard<'static, Status> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------------ slots

struct Slot {
    trampoline: AtomicUsize,
    class: AtomicUsize,
    data_index: AtomicUsize,
    data_field: AtomicUsize,
}

const NO_FIELD: usize = usize::MAX;

static SLOTS: [Slot; SLOT_COUNT] = [const {
    Slot {
        trampoline: AtomicUsize::new(0),
        class: AtomicUsize::new(0),
        data_index: AtomicUsize::new(0),
        data_field: AtomicUsize::new(NO_FIELD),
    }
}; SLOT_COUNT];

thread_local! {
    static IN_HOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// After the original ran: decide and draw. Never panics outward.
fn after(slot: usize, args: &[usize]) {
    if !ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    // Never re-enter (drawing a badge must not trigger another badge).
    if IN_HOOK.with(|f| f.replace(true)) {
        crate::perf::note_nested();
        return;
    }
    after_inner(slot, args);
    IN_HOOK.with(|f| f.set(false));
}

fn after_inner(slot: usize, args: &[usize]) {
    let s = &SLOTS[slot];
    let this = args[0] as Obj;
    let data_i = 1 + s.data_index.load(Ordering::Relaxed);
    let Some(&arg) = args.get(data_i) else { return };
    let class = s.class.load(Ordering::Relaxed) as Class;
    let off = s.data_field.load(Ordering::Relaxed);
    let data = if off == NO_FIELD {
        arg
    } else {
        // Wrapper object: read its TrainedCharaData field, if the memory is there.
        let p = (arg as *const u8).wrapping_add(off) as *const c_void;
        if arg == 0 || !il::readable(arg as *const c_void, off + 8) {
            return;
        }
        unsafe { *(p as *const usize) }
    };

    let t0 = Instant::now();
    // Remember readable memory for the length of this call (fewer Windows
    // memory queries), as the scan does per tick.
    il::begin_tick();
    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| badge(this, class, data as Obj))).unwrap_or(Err(()));
    il::end_tick();
    crate::perf::note_hook(t0.elapsed(), ok == Ok(true));
    if ok.is_err() {
        let n = FAILURES.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= MAX_FAILURES && ACTIVE.swap(false, Ordering::Relaxed) {
            crate::error!("badge drawing failed {n} times; badges switched off for this session");
            crate::api::notify("ParentAuditor: badges switched off after repeated errors (game is unaffected)");
            status().message = "Switched off after repeated errors this session.".into();
        }
    }
}

macro_rules! define_hooks {
    ($($name:ident ( $($a:ident),* );)*) => {$(
        extern "C" fn $name<const S: usize>($($a: usize),*) {
            let t = SLOTS[S].trampoline.load(Ordering::Acquire);
            let orig: extern "C" fn($(define_hooks!(@ty $a)),*) = unsafe { std::mem::transmute(t) };
            orig($($a),*);
            after(S, &[$($a),*]);
        }
    )*};
    (@ty $a:ident) => { usize };
}

// Total machine-word arguments: `this` + params + hidden MethodInfo*.
define_hooks! {
    hook2(a0, a1);
    hook3(a0, a1, a2);
    hook4(a0, a1, a2, a3);
    hook5(a0, a1, a2, a3, a4);
    hook6(a0, a1, a2, a3, a4, a5);
    hook7(a0, a1, a2, a3, a4, a5, a6);
}

macro_rules! slot_fns {
    ($f:ident) => {
        [
            $f::<0> as *const c_void,
            $f::<1> as *const c_void,
            $f::<2> as *const c_void,
            $f::<3> as *const c_void,
            $f::<4> as *const c_void,
            $f::<5> as *const c_void,
        ]
    };
}

fn hook_fn(slot: usize, argc: u32) -> Option<*const c_void> {
    let table = match argc + 2 {
        2 => slot_fns!(hook2),
        3 => slot_fns!(hook3),
        4 => slot_fns!(hook4),
        5 => slot_fns!(hook5),
        6 => slot_fns!(hook6),
        7 => slot_fns!(hook7),
        _ => return None,
    };
    table.get(slot).copied()
}

// ------------------------------------------------------------------ colours

/// Badge colour for this veteran, from the background scan. None means Keep,
/// not scanned yet, or not the player's own uma (a friend's, a rental).
fn color_for(id: i32, card: i32) -> Option<crate::scan::Badge> {
    crate::scan::color(id, card)
}

/// Per icon: what it was last set up with and when. Screens like Transfer
/// fill every icon again on each tap (to show what's selected); when an icon
/// gets the same veteran again and the grades haven't changed, its badge is
/// already right, so nothing is done. Entries expire quickly so a settings
/// change or anything unexpected is picked up within a moment.
#[derive(Clone, Copy, PartialEq)]
struct Seen {
    id: i32,
    card: i32,
    colors: usize,
    settings: usize,
}

const MEMO_TTL: std::time::Duration = std::time::Duration::from_secs(30);
static MEMO: Mutex<Option<HashMap<usize, (Seen, Instant)>>> = Mutex::new(None);

fn memo_hit(icon: Obj, seen: Seen) -> bool {
    let Ok(g) = MEMO.try_lock() else { return false };
    g.as_ref()
        .and_then(|m| m.get(&(icon as usize)))
        .is_some_and(|(s, at)| *s == seen && at.elapsed() < MEMO_TTL)
}

fn memo_store(icon: Obj, seen: Seen) {
    if let Ok(mut g) = MEMO.try_lock() {
        let m = g.get_or_insert_with(HashMap::new);
        if m.len() > 4096 {
            m.clear();
        }
        m.insert(icon as usize, (seen, Instant::now()));
    }
}

/// Ok(true) when the icon was already up to date and nothing was touched.
fn badge(this: Obj, class: Class, data: Obj) -> Result<bool, ()> {
    let t_read = Instant::now();
    // Wrong object types mean the hook landed somewhere unexpected: skip.
    if !il::is_a(this, class) {
        return Ok(false);
    }
    let tcd = roster::trained_chara_data_class();
    let is_vet = !data.is_null() && il::is_a(data, tcd);
    let (id, card) = if is_vet { (il::read_obscured_i32(data, "id"), il::read_obscured_i32(data, "cardId")) } else { (0, 0) };
    let seen = Seen { id, card, colors: crate::scan::colors_version(), settings: config::generation() };
    let hit = memo_hit(this, seen);
    crate::perf::note_phase(0, t_read.elapsed());
    if hit {
        return Ok(true);
    }
    crate::scan::poke_main();
    crate::portraits::note(this, card);
    let (anchor, screens) = {
        let Some(c) = config::try_get() else { return Ok(false) };
        let mut screens = c.badge_screens.clone();
        if c.lab_badges {
            if let Ok(l) = LAB_SCREENS.try_lock() {
                screens.extend(l.iter().cloned());
            }
        }
        (c.badge_anchor, screens)
    };
    // A recycled list button now showing something else (not a veteran):
    // hide any badge left from before.
    let mut color = if is_vet { color_for(id, card) } else { None };
    let t_screen = Instant::now();
    if color.is_some() && !on_allowed_screen(this, &screens) {
        color = None;
    }
    crate::perf::note_phase(1, t_screen.elapsed());
    // Only touch icons we have badged before when there's nothing to show, so
    // the many buttons that never had a badge cost nothing.
    {
        let Ok(mut drawn) = DRAWN_ON.try_lock() else { return Ok(false) };
        let set = drawn.get_or_insert_with(std::collections::HashSet::new);
        if color.is_none() {
            if !set.remove(&(this as usize)) {
                memo_store(this, seen);
                return Ok(false);
            }
        } else {
            if set.len() > 20_000 {
                set.clear();
            }
            set.insert(this as usize);
        }
    }
    let t_draw = Instant::now();
    let r = unity::set_badge(this, color, anchor);
    crate::perf::note_phase(2, t_draw.elapsed());
    r?;
    memo_store(this, seen);
    if color.is_some() {
        BADGES_DRAWN.fetch_add(1, Ordering::Relaxed);
    }
    Ok(false)
}

static DRAWN_ON: Mutex<Option<std::collections::HashSet<usize>>> = Mutex::new(None);

/// The Tachyon's Lab event's own screens ("factor research" in the game's
/// code), noted while discovery walks the UI classes. They get badges too in
/// while the flasks are on.
static LAB_SCREENS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn is_lab_screen(class_name: &str) -> bool {
    let short = class_name.rsplit('.').next().unwrap_or(class_name);
    short.contains("FactorResearch") && (short.ends_with("View") || short.starts_with("Dialog"))
}

/// Resolved `badge_screens`: the names they came from, and pinned Type handles.
static SCREEN_TYPES: Mutex<Option<(Vec<String>, Vec<u32>)>> = Mutex::new(None);
/// Per icon: (allowed, when checked). Icons in a scrolling list are reused,
/// so the answer is remembered for a few seconds instead of asked per call.
static SCREEN_CACHE: Mutex<Option<HashMap<usize, (bool, Instant)>>> = Mutex::new(None);

fn on_allowed_screen(icon: Obj, screens: &[String]) -> bool {
    if screens.is_empty() {
        return false;
    }
    if screens.iter().any(|x| x == "*") {
        return true;
    }
    let types = {
        let Ok(mut g) = SCREEN_TYPES.try_lock() else { return false };
        if g.as_ref().map(|(names, _)| names.as_slice() != screens).unwrap_or(true) {
            let handles: Vec<u32> = screens
                .iter()
                .filter_map(|full| {
                    let (ns, name) = full.rsplit_once('.').unwrap_or(("", full.as_str()));
                    let k = il::class("umamusume.dll", ns, name);
                    if k.is_null() {
                        crate::warn!("badge: screen class {full} not found");
                        return None;
                    }
                    let h = unity::pinned_type(k);
                    (h != 0).then_some(h)
                })
                .collect();
            *g = Some((screens.to_vec(), handles));
            // Remembered answers were for the old list.
            if let Ok(mut c) = SCREEN_CACHE.try_lock() {
                *c = None;
            }
            unity::forget_screens();
        }
        g.as_ref().map(|(_, h)| h.clone()).unwrap_or_default()
    };
    if let Ok(mut g) = SCREEN_CACHE.try_lock() {
        let m = g.get_or_insert_with(HashMap::new);
        if let Some((ok, at)) = m.get(&(icon as usize)) {
            if at.elapsed().as_secs() < 60 {
                return *ok;
            }
        }
    }
    let ok = unity::inside_any(icon, &types).unwrap_or(false);
    if !ok {
        note_skipped_screen(icon);
    }
    if let Ok(mut g) = SCREEN_CACHE.try_lock() {
        let m = g.get_or_insert_with(HashMap::new);
        if m.len() > 20_000 {
            m.clear();
        }
        m.insert(icon as usize, (ok, Instant::now()));
    }
    ok
}

/// Log (once per screen) where a veteran icon was skipped, so a missing
/// screen can be added to `badge_screens`.
fn note_skipped_screen(icon: Obj) {
    // Finding the screen's name takes several Unity calls, and on a screen
    // full of veteran icons (e.g. picking parents) this ran for every icon:
    // look it up at most once every few seconds.
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let Ok(mut last) = LAST.try_lock() else { return };
        if last.is_some_and(|t| t.elapsed().as_secs() < 5) {
            return;
        }
        *last = Some(Instant::now());
    }
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let Ok(mut seen) = SEEN.try_lock() else { return };
    if seen.len() >= 30 {
        return;
    }
    let root = unity::root_name(icon);
    if !seen.contains(&root) {
        crate::info!("badge: not drawing on screen '{root}' (not in badge_screens)");
        seen.push(root);
    }
}

pub fn badges_drawn() -> u32 {
    BADGES_DRAWN.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------ discovery

fn type_ok(t: *const c_void) -> bool {
    let e = ex();
    let (Some(tt), Some(cft)) = (e.il2cpp_type_get_type, e.il2cpp_class_from_il2cpp_type) else { return false };
    if t.is_null() {
        return false;
    }
    if e.il2cpp_type_is_byref.map(|f| unsafe { f(t) }).unwrap_or(false) {
        return true; // passed as a pointer
    }
    match unsafe { tt(t) } {
        0x02..=0x0b => true,                       // bool, char, ints
        0x0c | 0x0d => false,                      // float, double
        0x0e | 0x12 | 0x14 | 0x1c | 0x1d => true,  // string, class, arrays, object
        0x0f | 0x18 | 0x19 => true,                // pointers, IntPtr
        0x11 => {
            // Value types: only enums (passed as plain integers).
            let k = unsafe { cft(t) };
            !k.is_null() && e.il2cpp_class_is_enum.map(|f| unsafe { f(k) }).unwrap_or(false)
        }
        0x15 => {
            // Generic instance: fine if it's a reference type.
            let k = unsafe { cft(t) };
            !k.is_null() && !e.il2cpp_class_is_valuetype.map(|f| unsafe { f(k) }).unwrap_or(true)
        }
        _ => false,
    }
}

/// Words in class names of screens that show veterans but aren't the roster.
/// Those methods may still be offered under Diagnostics, never auto-picked.
const OTHER_SCREENS: &[&str] = &[
    "teamstadium", "race", "room", "circle", "champions", "rental", "friend", "support", "ranking",
    "profile", "legend", "event", "story", "gacha", "practice", "heroes", "ultimate", "challenge",
    "fan", "rank", "match", "battle", "single", "daily", "factorresearch", "aoharu", "teambuilding",
];

fn rank(class_name: &str, method_name: &str, wrapper: bool) -> i32 {
    let c = class_name.to_ascii_lowercase();
    let short = c.rsplit('.').next().unwrap_or(&c).to_string();
    let m = method_name.to_ascii_lowercase();
    let mut r = 0;
    if c.contains("trainedchara") {
        r += 4;
    }
    if m.contains("trainedchara") {
        r += 2;
    }
    if c.contains("icon") || c.contains("button") {
        r += 3;
    }
    if c.contains("listitem") || c.contains("parts") {
        r += 1;
    }
    if c.contains("list") {
        r += 1;
    }
    if m.starts_with("setup") || m.starts_with("set") || m.starts_with("init") || m.starts_with("updateitem") {
        r += 2;
    }
    if c.contains("dialog") || c.contains("detail") {
        r -= 2;
    }
    if OTHER_SCREENS.iter().any(|w| short.contains(w)) {
        r -= 8;
    }
    if wrapper {
        r -= 1;
    }
    // Confirmed from a player's class dump (2026-12-03): the Veteran Roster
    // (TrainedCharaListView -> PartsCardListVertical) is made of CharacterButtons,
    // filled through Setup(CharacterButtonInfo, bool) / set_Info. The info
    // object carries the TrainedCharaData. Buttons for anything else (support
    // cards, umas) carry none, so they never get a badge.
    if PREFERRED.contains(&format!("{class_name}::{method_name}").as_str()) {
        r += 12;
    }
    r
}

const PREFERRED: &[&str] = &["Gallop.CharacterButton::Setup", "Gallop.CharacterButton::set_Info"];

/// Class names worth listing in full in the diagnostics file.
const RELATED: &[&str] =
    &["trainedchara", "charaicon", "characterbutton", "veteran", "successionchara", "charalist", "charaselect", "factorresearch"];

struct Discovery {
    started: bool,
    done: bool,
    next: usize,
    out: Vec<Candidate>,
    related: Vec<String>,
    wrappers: Option<HashMap<usize, Option<usize>>>,
    began: Option<Instant>,
}

static DISCOVERY: Mutex<Discovery> = Mutex::new(Discovery {
    started: false,
    done: false,
    next: 0,
    out: Vec::new(),
    related: Vec::new(),
    wrappers: None,
    began: None,
});

/// Ask for discovery + install to run during the next scan ticks.
pub fn request_install() {
    if let Ok(mut d) = DISCOVERY.lock() {
        if !d.started {
            d.started = true;
            d.began = Some(Instant::now());
        }
    }
}

/// Set when the known roster-icon methods were hooked directly, so the slow
/// full search only feeds the diagnostics file.
static FAST_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Hook the known Veteran Roster icon methods straight away (no full
/// search). Main thread. Returns true if at least one hook went in.
pub fn try_fast_install() -> bool {
    if FAST_INSTALLED.load(Ordering::Relaxed) {
        return true;
    }
    let cfg = config::get().clone();
    if !cfg.hook_targets.is_empty() || !cfg.badges_enabled {
        return false;
    }
    if !unity::available() {
        // Nothing to wait for: say so instead of "looking" forever.
        if let Ok(mut d) = DISCOVERY.try_lock() {
            if !d.done {
                d.done = true;
                drop(d);
                status().message = "Some Unity UI functions are missing in this game build, so badges are off. Please send hachimi/parentauditor.log.".into();
            }
        }
        return false;
    }
    let e = ex();
    let (Some(rt), Some(tt), Some(gp), Some(cft)) = (
        e.il2cpp_method_get_return_type,
        e.il2cpp_type_get_type,
        e.il2cpp_method_get_param,
        e.il2cpp_class_from_il2cpp_type,
    ) else {
        return false;
    };
    let tcd = roster::trained_chara_data_class();
    let klass = il::class("umamusume.dll", "Gallop", "CharacterButton");
    if tcd.is_null() || klass.is_null() || !il::class_is_subclass(klass, unity::component_class()) {
        return false;
    }
    let mut chosen = Vec::new();
    for (name, argc) in [("Setup", 2u32), ("set_Info", 1u32)] {
        let m = il::method(klass, name, argc as i32);
        if m.is_null() || unsafe { tt(rt(m)) } != T_VOID {
            crate::warn!("hook: Gallop.CharacterButton::{name}/{argc} not found or changed");
            continue;
        }
        let params: Vec<_> = (0..argc).map(|j| unsafe { gp(m, j) }).collect();
        if !params.iter().all(|t| type_ok(*t)) {
            continue;
        }
        // First parameter is the CharacterButtonInfo holding the veteran.
        let p0 = params[0];
        if p0.is_null() || unsafe { tt(p0) } != 0x12 {
            continue;
        }
        let pk = unsafe { cft(p0) };
        let Some(off) = (!pk.is_null()).then(|| wrapper_offset(pk, tcd)).flatten() else {
            crate::warn!("hook: CharacterButton::{name} no longer carries a veteran");
            continue;
        };
        chosen.push(Candidate {
            key: format!("Gallop.CharacterButton::{name}/{argc}~"),
            argc,
            data_index: 0,
            data_field: Some(off),
            rank: 99,
            method: m as usize,
            class: klass as usize,
        });
    }
    if chosen.is_empty() {
        return false;
    }
    install(chosen);
    let ok = !status().installed.is_empty();
    FAST_INSTALLED.store(ok, Ordering::Relaxed);
    if ok {
        crate::info!("hook: roster icon hooked directly");
    }
    ok
}

pub fn fast_installed() -> bool {
    FAST_INSTALLED.load(Ordering::Relaxed)
}

pub fn discovery_pending() -> bool {
    DISCOVERY.try_lock().map(|d| d.started && !d.done).unwrap_or(false)
}

/// Offset of a non-static field of type `tcd` in `klass` or its bases.
fn wrapper_offset(klass: Class, tcd: Class) -> Option<usize> {
    let e = ex();
    let (Some(fields), Some(ftype), Some(foff), Some(cft)) = (
        e.il2cpp_class_get_fields,
        e.il2cpp_field_get_type,
        e.il2cpp_field_get_offset,
        e.il2cpp_class_from_il2cpp_type,
    ) else {
        return None;
    };
    let mut k = klass;
    for _ in 0..6 {
        if k.is_null() {
            break;
        }
        let mut iter: *mut c_void = std::ptr::null_mut();
        loop {
            let f = unsafe { fields(k, &mut iter) };
            if f.is_null() {
                break;
            }
            let is_static = e.il2cpp_field_get_flags.map(|g| unsafe { g(f) } & 0x10 != 0).unwrap_or(true);
            if is_static {
                continue;
            }
            let t = unsafe { ftype(f) };
            if !t.is_null() && unsafe { cft(t) } == tcd {
                let off = unsafe { foff(f) };
                return (off >= 0x10 && off < 0x1000).then_some(off);
            }
        }
        k = e.il2cpp_class_get_parent.map(|g| unsafe { g(k) }).unwrap_or(std::ptr::null_mut());
    }
    None
}

/// "name: Type" for each instance field of a class and its bases.
pub(crate) fn class_fields(klass: Class) -> Vec<String> {
    let e = ex();
    let (Some(fields), Some(ftype), Some(fname)) = (e.il2cpp_class_get_fields, e.il2cpp_field_get_type, e.il2cpp_field_get_name)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut k = klass;
    for _ in 0..4 {
        if k.is_null() {
            break;
        }
        let mut iter: *mut c_void = std::ptr::null_mut();
        loop {
            let f = unsafe { fields(k, &mut iter) };
            if f.is_null() {
                break;
            }
            out.push(format!("{}: {}", c_to_string(unsafe { fname(f) }), type_name(unsafe { ftype(f) })));
        }
        k = e.il2cpp_class_get_parent.map(|g| unsafe { g(k) }).unwrap_or(std::ptr::null_mut());
    }
    out
}

fn type_name(t: *const c_void) -> String {
    let e = ex();
    let Some(cft) = e.il2cpp_class_from_il2cpp_type else { return "?".into() };
    if t.is_null() {
        return "?".into();
    }
    let k = unsafe { cft(t) };
    if k.is_null() {
        return "?".into();
    }
    let n = il::class_full_name(k);
    n.strip_prefix("System.").map(str::to_string).unwrap_or(n)
}

/// Work through `umamusume.dll`'s classes until `deadline`, then stop and
/// carry on next tick. When the last class is done, pick and install hooks.
/// Main thread only.
pub fn discover_step(deadline: Instant) {
    let Ok(mut d) = DISCOVERY.try_lock() else { return };
    if !d.started || d.done {
        return;
    }
    let e = ex();
    let (Some(count), Some(get), Some(gm), Some(pc), Some(gp), Some(rt), Some(tt), Some(mname), Some(flags), Some(cft)) = (
        e.il2cpp_image_get_class_count,
        e.il2cpp_image_get_class,
        api().il2cpp_class_get_methods,
        e.il2cpp_method_get_param_count,
        e.il2cpp_method_get_param,
        e.il2cpp_method_get_return_type,
        e.il2cpp_type_get_type,
        e.il2cpp_method_get_name,
        e.il2cpp_method_get_flags,
        e.il2cpp_class_from_il2cpp_type,
    ) else {
        d.done = true;
        status().message = "This Hachimi/game build lacks the metadata functions needed; badges off.".into();
        return;
    };
    let image = il::image("umamusume.dll");
    let tcd = roster::trained_chara_data_class();
    let component = unity::component_class();
    if image.is_null() || tcd.is_null() || component.is_null() {
        // The game may still be starting: try again on a later tick, but not forever.
        if d.began.map(|t| t.elapsed().as_secs() > 180).unwrap_or(true) {
            d.done = true;
            status().message = "Couldn't find the game's veteran or UI classes (game update?); badges off.".into();
        }
        return;
    }
    let n = unsafe { count(image) };
    while d.next < n {
        if d.next % 16 == 0 && Instant::now() >= deadline {
            return;
        }
        let klass = unsafe { get(image, d.next) };
        d.next += 1;
        if klass.is_null() || !il::class_is_subclass(klass, component) {
            continue;
        }
        if e.il2cpp_class_is_generic.map(|f| unsafe { f(klass) }).unwrap_or(true) {
            continue;
        }
        let class_name = il::class_full_name(klass);
        if is_lab_screen(&class_name) {
            if let Ok(mut l) = LAB_SCREENS.lock() {
                if l.len() < 8 {
                    crate::info!("hook: Tachyon's Lab screen found: {class_name}");
                    l.push(class_name.clone());
                }
            }
        }
        let lc = class_name.to_ascii_lowercase();
        let related = RELATED.iter().any(|w| lc.contains(w));
        let mut iter: *mut c_void = std::ptr::null_mut();
        loop {
            let m = unsafe { gm(klass, &mut iter) };
            if m.is_null() {
                break;
            }
            let argc = unsafe { pc(m) };
            let params: Vec<_> = (0..argc).map(|j| unsafe { gp(m, j) }).collect();
            let method_name = c_to_string(unsafe { mname(m) });
            if related && d.related.len() < 4000 {
                let sig: Vec<String> = params.iter().map(|t| type_name(*t)).collect();
                let line = format!("{class_name}::{method_name}({}) -> {}", sig.join(", "), type_name(unsafe { rt(m) }));
                d.related.push(line);
            }
            let mut iflags = 0u32;
            if unsafe { flags(m, &mut iflags) } & 0x0010 != 0 {
                continue; // static
            }
            if e.il2cpp_method_is_generic.map(|f| unsafe { f(m) }).unwrap_or(true) {
                continue;
            }
            if argc > 5 || unsafe { tt(rt(m)) } != T_VOID {
                continue;
            }
            if !params.iter().all(|t| type_ok(*t)) {
                continue;
            }
            let not_byref = |t: *const c_void| !t.is_null() && !e.il2cpp_type_is_byref.map(|f| unsafe { f(t) }).unwrap_or(true);
            // Direct: a TrainedCharaData parameter.
            let mut found: Option<(usize, Option<usize>)> = params
                .iter()
                .position(|t| not_byref(*t) && unsafe { cft(*t) } == tcd)
                .map(|i| (i, None));
            // Wrapper: a class parameter that holds a TrainedCharaData field.
            if found.is_none() {
                for (i, t) in params.iter().enumerate() {
                    if !not_byref(*t) || unsafe { tt(*t) } != 0x12 {
                        continue;
                    }
                    let pk = unsafe { cft(*t) };
                    if pk.is_null() || pk == tcd {
                        continue;
                    }
                    let off = *d.wrappers.get_or_insert_with(HashMap::new).entry(pk as usize).or_insert_with(|| wrapper_offset(pk, tcd));
                    if let Some(off) = off {
                        found = Some((i, Some(off)));
                        break;
                    }
                }
            }
            let Some((data_index, data_field)) = found else { continue };
            let wrapper = data_field.is_some();
            d.out.push(Candidate {
                key: format!("{class_name}::{method_name}/{argc}{}", if wrapper { "~" } else { "" }),
                rank: rank(&class_name, &method_name, wrapper),
                argc,
                data_index: data_index as u32,
                data_field,
                method: m as usize,
                class: klass as usize,
            });
        }
    }
    d.done = true;
    let mut out = std::mem::take(&mut d.out);
    out.sort_by(|a, b| b.rank.cmp(&a.rank).then(a.key.cmp(&b.key)));
    let related = std::mem::take(&mut d.related);
    let secs = d.began.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
    drop(d);
    crate::info!("hook: discovery finished in {secs:.1}s, {} candidate method(s)", out.len());
    write_candidates(&out, &related);
    if FAST_INSTALLED.load(Ordering::Relaxed) {
        status().candidates = out;
    } else {
        install(out);
    }
}

fn write_candidates(c: &[Candidate], related: &[String]) {
    let Some(dir) = crate::api::base_dir() else { return };
    let path = dir.join("parentauditor_candidates.txt");
    if let Ok(mut f) = std::fs::File::create(&path) {
        let _ = writeln!(f, "# ParentAuditor {} - send this file if badges don't show.", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(f, "# UI methods that receive a veteran (rank, key; ~ = through a wrapper object).");
        for x in c {
            let _ = writeln!(f, "{:>3}  {}", x.rank, x.key);
        }
        let tcd = roster::trained_chara_data_class();
        let _ = writeln!(f, "\n# Fields of TrainedCharaData:");
        for l in class_fields(tcd) {
            let _ = writeln!(f, "{l}");
        }
        let _ = writeln!(f, "\n# Every method of roster-looking UI classes:");
        for l in related {
            let _ = writeln!(f, "{l}");
        }
    }
}

/// Pick targets from the discovered candidates and install hooks. Main thread.
fn install(candidates: Vec<Candidate>) {
    let cfg = config::get().clone();
    if !cfg.badges_enabled {
        status().message = "Badges are off, so no hook was installed.".into();
        crate::info!("hook: {}", status().message);
        return;
    }
    if !unity::available() {
        status().message = "Unity UI functions not found; badges off.".into();
        crate::info!("hook: {}", status().message);
        return;
    }
    let chosen: Vec<Candidate> = if cfg.hook_targets.is_empty() {
        // Auto: strong matches only (other screens are ranked far below 6).
        // Badges only ever show for the player's own veterans, so a second
        // roster-like screen (e.g. parent select) getting badges is harmless.
        candidates.iter().filter(|c| c.rank >= 6).take(4).cloned().collect()
    } else {
        candidates.iter().filter(|c| cfg.hook_targets.contains(&c.key)).cloned().collect()
    };

    let (Some(inst), Some(gi), Some(hook)) =
        (api().hachimi_instance, api().hachimi_get_interceptor, api().interceptor_hook)
    else {
        status().message = "Hachimi's hook API is unavailable; badges off.".into();
        return;
    };
    let interceptor = unsafe { gi(inst()) };
    let mut installed = Vec::new();
    let mut used_ptrs = Vec::new();
    for (slot, c) in chosen.iter().enumerate().take(SLOT_COUNT) {
        let code = unsafe { *(c.method as *const usize) }; // MethodInfo.methodPointer
        if code == 0 || used_ptrs.contains(&code) {
            continue; // shared code would badge unrelated objects
        }
        let Some(f) = hook_fn(slot, c.argc) else { continue };
        SLOTS[slot].class.store(c.class, Ordering::Relaxed);
        SLOTS[slot].data_index.store(c.data_index as usize, Ordering::Relaxed);
        SLOTS[slot].data_field.store(c.data_field.unwrap_or(NO_FIELD), Ordering::Relaxed);
        crate::info!("hook: installing on {}", c.key);
        let tramp = unsafe { hook(interceptor, code as *mut c_void, f as *mut c_void) };
        if tramp.is_null() {
            crate::warn!("hook: failed to hook {}", c.key);
            continue;
        }
        SLOTS[slot].trampoline.store(tramp as usize, Ordering::Release);
        used_ptrs.push(code);
        installed.push(c.key.clone());
        crate::info!("hook: installed on {}", c.key);
    }

    let mut st = status();
    st.message = if installed.is_empty() {
        if candidates.is_empty() {
            "No roster icon method found in this game version; badges off.".into()
        } else {
            "No confident match for the roster icon yet. Please send hachimi/parentauditor_candidates.txt, or pick one under Diagnostics and restart.".into()
        }
    } else {
        String::new()
    };
    ACTIVE.store(!installed.is_empty(), Ordering::Relaxed);
    st.installed = installed;
    st.candidates = candidates;
}
