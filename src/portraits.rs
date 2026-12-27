//! Saves the portraits the game is already showing, for the panel's grid.
//!
//! When the badge hook sees a veteran whose costume has no saved portrait, it
//! only notes the icon ([`note`]). A moment later, on the main thread and at
//! most a few times a second, [`step`] asks the graphics card for a copy of the picture on that
//! icon. A background thread writes it to `parentauditor/icons/`, and that
//! costume is never asked for again. Nothing is downloaded, and the game's
//! own picture is only read.
//!
//! It gives up for the session after a few errors or a few slow copies, and
//! does nothing at all if this game build lacks a function it needs.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::api::api;
use crate::il2cpp::{self as il, ex, Class, Obj};
use crate::portrait_png::{self, SIDE};

/// Time for the game to load an icon's picture before we look at it.
const SETTLE: Duration = Duration::from_millis(400);
const EVERY: Duration = Duration::from_millis(200);
const MAX_WAITING: usize = 48;
/// Looks at one icon before giving up on it (picture still loading).
const MAX_TRIES: u32 = 6;
const MAX_FAILURES: u32 = 3;
/// A copy slower than this is a visible hitch; after a few, stop.
const SLOW: Duration = Duration::from_millis(30);
const MAX_SLOW: u32 = 3;

struct Waiting {
    /// The icon's address, only ever compared, and a GC handle to reach it.
    icon: usize,
    handle: u32,
    card: i32,
    since: Instant,
    tries: u32,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());
/// Costumes that have a file. None until the folder has been listed.
static SAVED: Mutex<Option<HashSet<i32>>> = Mutex::new(None);
static STOPPED: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);
static SLOW_COPIES: AtomicU32 = AtomicU32::new(0);

fn dir() -> Option<PathBuf> {
    crate::files::plugin_dir().map(|d| d.join("icons"))
}

/// List what is already saved, off the main thread.
pub fn start() {
    let Some(d) = dir() else { return };
    let _ = std::thread::Builder::new().name("pa-portraits".into()).spawn(move || {
        let _ = std::fs::create_dir_all(&d);
        let have: HashSet<i32> = std::fs::read_dir(&d)
            .map(|rd| rd.flatten().filter_map(|e| portrait_png::card_of(&e.file_name().to_string_lossy())).collect())
            .unwrap_or_default();
        crate::info!("portraits: {} saved so far", have.len());
        if let Ok(mut s) = SAVED.lock() {
            *s = Some(have);
        }
    });
}

fn release(w: Waiting) {
    if let Some(f) = ex().il2cpp_gchandle_free {
        unsafe { f(w.handle) };
    }
}

fn stop(why: &str) {
    if !STOPPED.swap(true, Ordering::Relaxed) {
        crate::warn!("portraits: {why}; not saving any more this session");
    }
    if let Ok(mut q) = WAITING.try_lock() {
        q.drain(..).for_each(release);
    }
}

/// The badge hook just saw `icon` filled with a veteran in costume `card` (0
/// if it now shows something else). Cheap, and never blocks.
pub fn note(icon: Obj, card: i32) {
    if STOPPED.load(Ordering::Relaxed) || ex().il2cpp_gchandle_free.is_none() {
        return;
    }
    let Ok(mut q) = WAITING.try_lock() else { return };
    // Icons are reused while scrolling: what we noted before is out of date.
    if let Some(i) = q.iter().position(|w| w.icon == icon as usize) {
        release(q.swap_remove(i));
    }
    if card <= 0 || q.len() >= MAX_WAITING || q.iter().any(|w| w.card == card) {
        return;
    }
    let unsaved = SAVED.try_lock().is_ok_and(|s| s.as_ref().is_some_and(|s| !s.contains(&card)));
    if !unsaved {
        return;
    }
    let handle = il::pin(icon);
    if handle != 0 {
        q.push(Waiting { icon: icon as usize, handle, card, since: Instant::now(), tries: 0 });
    }
}

/// Copy at most one portrait. Main thread, outside any game call. Runs every
/// frame, so it returns at once when nothing is waiting.
pub fn step() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if STOPPED.load(Ordering::Relaxed) {
        return;
    }
    let mut w = {
        let Ok(mut q) = WAITING.try_lock() else { return };
        if q.is_empty() {
            return;
        }
        if !crate::config::try_get().is_some_and(|c| c.save_portraits) {
            q.drain(..).for_each(release);
            return;
        }
        let Ok(mut last) = LAST.try_lock() else { return };
        if last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        let Some(i) = q.iter().position(|w| w.since.elapsed() >= SETTLE) else { return };
        *last = Some(Instant::now());
        q.remove(i)
    };
    let Some(u) = functions() else {
        release(w);
        stop("this game build lacks a function this needs");
        return;
    };
    il::begin_tick();
    let t0 = Instant::now();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| copy(u, il::pinned(w.handle), w.card)));
    let took = t0.elapsed();
    il::end_tick();
    match r.unwrap_or(Err(Problem::Failed("panic"))) {
        Ok(px) => {
            let card = w.card;
            release(w);
            crate::info!("portraits: copied {card} in {:.1} ms", took.as_secs_f64() * 1000.0);
            if let Ok(mut s) = SAVED.try_lock() {
                s.get_or_insert_with(HashSet::new).insert(card);
            }
            let _ = std::thread::Builder::new().name("pa-portrait".into()).spawn(move || save(card, &px));
            // The first copy also sets things up, so it doesn't count.
            static FIRST: AtomicBool = AtomicBool::new(true);
            if !FIRST.swap(false, Ordering::Relaxed)
                && took > SLOW
                && SLOW_COPIES.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_SLOW
            {
                stop("copying is slow on this PC");
            }
        }
        Err(Problem::NotReady(shown)) => {
            w.tries += 1;
            w.since = Instant::now();
            if w.tries < MAX_TRIES {
                if let Ok(mut q) = WAITING.try_lock() {
                    q.push(w);
                    return;
                }
            }
            static LOGGED: AtomicU32 = AtomicU32::new(0);
            if LOGGED.fetch_add(1, Ordering::Relaxed) < 10 {
                crate::info!("portraits: no portrait for {} on its icon (it shows '{shown}')", w.card);
            }
            release(w);
        }
        Err(Problem::Failed(what)) => {
            crate::warn!("portraits: {what} failed for {}", w.card);
            release(w);
            if FAILURES.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_FAILURES {
                stop("too many errors");
            }
        }
    }
}

fn save(card: i32, px: &[u8]) {
    let Some(d) = dir() else { return };
    let Some(png) = portrait_png::encode(px) else {
        crate::warn!("portraits: {card} came out blank; not saved");
        return;
    };
    // Written aside first, so the panel never reads half a file.
    let tmp = d.join(format!("card_{card}.tmp"));
    let r = std::fs::write(&tmp, png).and_then(|()| std::fs::rename(&tmp, d.join(portrait_png::file_name(card))));
    if let Err(e) = r {
        crate::warn!("portraits: could not save {card}: {e}");
    }
}

// ------------------------------------------------------------------ Unity

enum Problem {
    /// The icon is gone or shows something else (its texture's name).
    NotReady(String),
    Failed(&'static str),
}

struct Functions {
    raw_image: Class,
    texture2d: Class,
    get_texture: *const c_void,
    get_name: *const c_void,
    temp: (*const c_void, usize),
    release_temp: *const c_void,
    get_active: *const c_void,
    set_active: *const c_void,
    blit: *const c_void,
    ctor: *const c_void,
    read_pixels: (*const c_void, usize),
    get_pixels: (*const c_void, usize),
    hide: *const c_void,
}
unsafe impl Send for Functions {}
unsafe impl Sync for Functions {}

/// A method by its exact parameter types. Overloads such as
/// `Blit(Texture, RenderTexture)` and `Blit(Texture, Material)` look the same
/// by kind, and mixing those up would crash the game.
fn exact(klass: Class, name: &str, params: &[&str]) -> *const c_void {
    let e = ex();
    let (Some(methods), Some(count), Some(param), Some(mname), Some(cft)) = (
        api().il2cpp_class_get_methods,
        e.il2cpp_method_get_param_count,
        e.il2cpp_method_get_param,
        e.il2cpp_method_get_name,
        e.il2cpp_class_from_il2cpp_type,
    ) else {
        return std::ptr::null();
    };
    if klass.is_null() {
        return std::ptr::null();
    }
    let mut iter: *mut c_void = null_mut();
    loop {
        let m = unsafe { methods(klass, &mut iter) };
        if m.is_null() {
            return std::ptr::null();
        }
        if unsafe { count(m) } as usize != params.len() || il::c_to_string(unsafe { mname(m) }) != name {
            continue;
        }
        let same = params.iter().enumerate().all(|(i, want)| {
            let t = unsafe { param(m, i as u32) };
            let k = if t.is_null() { null_mut() } else { unsafe { cft(t) } };
            !k.is_null() && il::class_full_name(k) == *want
        });
        if same {
            return m;
        }
    }
}

/// The first of several overloads this build has, and its parameter count.
fn first(klass: Class, name: &str, choices: &[&[&str]]) -> (*const c_void, usize) {
    choices
        .iter()
        .map(|p| (exact(klass, name, p), p.len()))
        .find(|(m, _)| !m.is_null())
        .unwrap_or((std::ptr::null(), 0))
}

fn functions() -> Option<&'static Functions> {
    static F: OnceLock<Option<Functions>> = OnceLock::new();
    F.get_or_init(|| {
        const INT: &str = "System.Int32";
        const TEX: &str = "UnityEngine.Texture";
        const RT: &str = "UnityEngine.RenderTexture";
        const FORMAT: &str = "UnityEngine.RenderTextureFormat";
        const RW: &str = "UnityEngine.RenderTextureReadWrite";
        const RECT: &str = "UnityEngine.Rect";
        let core = "UnityEngine.CoreModule.dll";
        let unity = |n: &str| il::class(core, "UnityEngine", n);
        let raw_image = il::class("UnityEngine.UI.dll", "UnityEngine.UI", "RawImage");
        let (tex2d, rt, object) = (unity("Texture2D"), unity("RenderTexture"), unity("Object"));
        let f = Functions {
            raw_image,
            texture2d: tex2d,
            get_texture: il::method(raw_image, "get_texture", 0),
            get_name: il::method(object, "get_name", 0),
            temp: first(
                rt,
                "GetTemporary",
                &[&[INT, INT], &[INT, INT, INT], &[INT, INT, INT, FORMAT], &[INT, INT, INT, FORMAT, RW]],
            ),
            release_temp: exact(rt, "ReleaseTemporary", &[RT]),
            get_active: il::method(rt, "get_active", 0),
            set_active: exact(rt, "set_active", &[RT]),
            blit: exact(unity("Graphics"), "Blit", &[TEX, RT]),
            ctor: exact(tex2d, ".ctor", &[INT, INT]),
            read_pixels: first(tex2d, "ReadPixels", &[&[RECT, INT, INT], &[RECT, INT, INT, "System.Boolean"]]),
            get_pixels: first(tex2d, "GetPixels32", &[&[], &[INT]]),
            hide: il::method(object, "set_hideFlags", 1),
        };
        let missing: Vec<&str> = [
            ("RawImage.texture", f.get_texture),
            ("Object.name", f.get_name),
            ("RenderTexture.GetTemporary", f.temp.0),
            ("RenderTexture.ReleaseTemporary", f.release_temp),
            ("RenderTexture.active (get)", f.get_active),
            ("RenderTexture.active (set)", f.set_active),
            ("Graphics.Blit", f.blit),
            ("Texture2D()", f.ctor),
            ("Texture2D.ReadPixels", f.read_pixels.0),
            ("Texture2D.GetPixels32", f.get_pixels.0),
            // Without it the scratch texture could be unloaded under us.
            ("Object.hideFlags", f.hide),
        ]
        .into_iter()
        .filter(|(_, m)| m.is_null())
        .map(|(n, _)| n)
        .collect();
        if !missing.is_empty() {
            crate::warn!("portraits: not in this game build: {}", missing.join(", "));
            return None;
        }
        Some(f)
    })
    .as_ref()
}

fn arg<T>(v: &mut T) -> *mut c_void {
    v as *mut T as *mut c_void
}

/// A Unity object whose native side still exists (`m_CachedPtr`).
fn alive(o: Obj) -> bool {
    !o.is_null() && il::readable(o, 0x18) && unsafe { *(o.byte_add(0x10) as *const usize) } != 0
}

/// The texture pixels are read into: one, kept for the session.
fn scratch(u: &Functions) -> Result<Obj, ()> {
    static H: AtomicU32 = AtomicU32::new(0);
    let t = il::pinned(H.load(Ordering::Relaxed));
    if alive(t) {
        return Ok(t);
    }
    let alloc = api().il2cpp_object_new.ok_or(())?;
    let t = unsafe { alloc(u.texture2d) };
    if t.is_null() {
        return Err(());
    }
    let (mut w, mut h) = (SIDE as i32, SIDE as i32);
    il::invoke(u.ctor, t, &mut [arg(&mut w), arg(&mut h)])?;
    let mut keep = 32i32; // HideFlags.DontUnloadUnusedAsset
    il::invoke(u.hide, t, &mut [arg(&mut keep)])?;
    match il::pin(t) {
        0 => Err(()),
        h => {
            H.store(h, Ordering::Relaxed);
            Ok(t)
        }
    }
}

/// RGBA pixels (bottom row first) of the portrait on `icon`, if it shows the
/// uma of costume `card`.
fn copy(u: &Functions, icon: Obj, card: i32) -> Result<Vec<u8>, Problem> {
    let gone = || Problem::NotReady(String::new());
    let failed = |what: &'static str| move |_| Problem::Failed(what);
    if !alive(icon) {
        return Err(gone());
    }
    let get_image = il::method(il::class_of(icon), "get_MyImage", 0);
    let image = il::invoke(get_image, icon, &mut []).map_err(failed("CharacterButton.MyImage"))?;
    if !il::is_a(image, u.raw_image) || !alive(image) {
        return Err(gone());
    }
    let tex = il::invoke(u.get_texture, image, &mut []).map_err(failed("RawImage.texture"))?;
    if !alive(tex) {
        return Err(gone());
    }
    let name = il::string_to_rust(il::invoke(u.get_name, tex, &mut []).map_err(failed("texture name"))?);
    // E.g. trained_chr_icon_1002_100201_02: must be this very character.
    if !name.contains(&format!("chr_icon_{}_", card / 100)) {
        return Err(Problem::NotReady(name));
    }
    let scratch = scratch(u).map_err(failed("Texture2D"))?;

    // Draw it into a small off-screen picture, then read that one back: the
    // game's own texture is compressed and can't be read directly.
    let (mut w, mut h, mut depth, mut format, mut rw) = (SIDE as i32, SIDE as i32, 0i32, 0i32, 0i32);
    let mut args = vec![arg(&mut w), arg(&mut h), arg(&mut depth), arg(&mut format), arg(&mut rw)];
    args.truncate(u.temp.1);
    let before = il::invoke(u.get_active, null_mut(), &mut []).map_err(failed("RenderTexture.active"))?;
    let rt = il::invoke(u.temp.0, null_mut(), &mut args).map_err(failed("GetTemporary"))?;
    if rt.is_null() {
        return Err(Problem::Failed("GetTemporary"));
    }
    let read = (|| {
        il::invoke(u.blit, null_mut(), &mut [tex, rt]).map_err(failed("Blit"))?;
        il::invoke(u.set_active, null_mut(), &mut [rt]).map_err(failed("RenderTexture.active"))?;
        let mut rect = [0f32, 0.0, SIDE as f32, SIDE as f32];
        let (mut x, mut y, mut mips) = (0i32, 0i32, false);
        let mut args = vec![arg(&mut rect), arg(&mut x), arg(&mut y), arg(&mut mips)];
        args.truncate(u.read_pixels.1);
        il::invoke(u.read_pixels.0, scratch, &mut args).map_err(failed("ReadPixels"))
    })();
    // Always put things back, whatever happened above.
    let restored = il::invoke(u.set_active, null_mut(), &mut [before]);
    let released = il::invoke(u.release_temp, null_mut(), &mut [rt]);
    read?;
    restored.map_err(failed("RenderTexture.active"))?;
    released.map_err(failed("ReleaseTemporary"))?;

    let mut level = 0i32;
    let mut args = vec![arg(&mut level)];
    args.truncate(u.get_pixels.1);
    let arr = il::invoke(u.get_pixels.0, scratch, &mut args).map_err(failed("GetPixels32"))?;
    let bytes = SIDE * SIDE * 4;
    if arr.is_null() || !il::readable(arr, 0x20 + bytes) || unsafe { *(arr.byte_add(0x18) as *const usize) } != SIDE * SIDE {
        return Err(Problem::Failed("GetPixels32"));
    }
    Ok(unsafe { std::slice::from_raw_parts(arr.byte_add(0x20) as *const u8, bytes) }.to_vec())
}
