//! Drawing a badge onto a roster icon with plain Unity UI.
//!
//! The only thing this ever changes is one child object named `ParentAuditor_Badge`
//! under the icon: a coloured disc with a small icon on it (or a plain
//! square if this game build can't make sprites), ignoring clicks. Nothing about the
//! icon itself, the veteran, or the account is touched. Every Unity call goes
//! through `il2cpp_runtime_invoke`, so a Unity exception is caught and only
//! means "no badge this time".

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::OnceLock;

use crate::il2cpp::{self as il, Class, Obj};

const T_BOOLEAN: i32 = 0x02;
const T_STRING: i32 = 0x0e;
const T_CLASS: i32 = 0x12;

const BADGE_NAME: &str = "ParentAuditor_Badge";

#[derive(Clone, Copy)]
struct M(*const c_void);
unsafe impl Send for M {}
unsafe impl Sync for M {}
struct C(Class);
unsafe impl Send for C {}
unsafe impl Sync for C {}

struct Unity {
    component_class: C,
    game_object_class: C,
    image_class: C,
    rect_transform_class: C,
    comp_get_transform: M,
    comp_get_game_object: M,
    comp_get_component: M,
    /// Optional: stripped from some game builds (we walk up by hand then).
    comp_in_parent: M,
    tr_get_parent: M,
    obj_get_name: M,
    go_ctor: M,
    go_add_component: M,
    go_set_active: M,
    go_get_transform: M,
    tr_find: M,
    tr_set_parent: M,
    tr_set_as_last_sibling: M,
    rt_anchor_min: M,
    rt_anchor_max: M,
    rt_offset_min: M,
    rt_offset_max: M,
    g_set_color: M,
    g_set_raycast: M,
}

fn unity() -> Option<&'static Unity> {
    static U: OnceLock<Option<Unity>> = OnceLock::new();
    U.get_or_init(|| {
        crate::info!("unity: looking up UI functions");
        let core = "UnityEngine.CoreModule.dll";
        let component = il::class(core, "UnityEngine", "Component");
        let go = il::class(core, "UnityEngine", "GameObject");
        let tr = il::class(core, "UnityEngine", "Transform");
        let rt = il::class(core, "UnityEngine", "RectTransform");
        let image = il::class("UnityEngine.UI.dll", "UnityEngine.UI", "Image");
        let graphic = il::class("UnityEngine.UI.dll", "UnityEngine.UI", "Graphic");
        let u = Unity {
            component_class: C(component),
            game_object_class: C(go),
            image_class: C(image),
            rect_transform_class: C(rt),
            comp_get_transform: M(il::method(component, "get_transform", 0)),
            comp_get_game_object: M(il::method(component, "get_gameObject", 0)),
            comp_get_component: M(il::method_overload(component, "GetComponent", &[T_CLASS])),
            comp_in_parent: M(il::method_overload(component, "GetComponentInParent", &[T_CLASS])),
            tr_get_parent: M(il::method(tr, "get_parent", 0)),
            obj_get_name: M(il::method(il::class(core, "UnityEngine", "Object"), "get_name", 0)),
            go_ctor: M(il::method_overload(go, ".ctor", &[T_STRING])),
            go_add_component: M(il::method_overload(go, "AddComponent", &[T_CLASS])),
            go_set_active: M(il::method_overload(go, "SetActive", &[T_BOOLEAN])),
            go_get_transform: M(il::method(go, "get_transform", 0)),
            tr_find: M(il::method_overload(tr, "Find", &[T_STRING])),
            tr_set_parent: M(il::method_overload(tr, "SetParent", &[T_CLASS, T_BOOLEAN])),
            tr_set_as_last_sibling: M(il::method(tr, "SetAsLastSibling", 0)),
            rt_anchor_min: M(il::method(rt, "set_anchorMin", 1)),
            rt_anchor_max: M(il::method(rt, "set_anchorMax", 1)),
            rt_offset_min: M(il::method(rt, "set_offsetMin", 1)),
            rt_offset_max: M(il::method(rt, "set_offsetMax", 1)),
            g_set_color: M(il::method(graphic, "set_color", 1)),
            g_set_raycast: M(il::method(graphic, "set_raycastTarget", 1)),
        };
        let all = [
            u.component_class.0 as *const c_void,
            u.game_object_class.0,
            u.image_class.0,
            u.rect_transform_class.0,
            u.comp_get_transform.0,
            u.comp_get_game_object.0,
            u.comp_get_component.0,
            u.tr_get_parent.0,
            u.obj_get_name.0,
            u.go_ctor.0,
            u.go_add_component.0,
            u.go_set_active.0,
            u.go_get_transform.0,
            u.tr_find.0,
            u.tr_set_parent.0,
            u.tr_set_as_last_sibling.0,
            u.rt_anchor_min.0,
            u.rt_anchor_max.0,
            u.rt_offset_min.0,
            u.rt_offset_max.0,
            u.g_set_color.0,
            u.g_set_raycast.0,
        ];
        if u.comp_in_parent.0.is_null() {
            crate::info!("unity: GetComponentInParent(Type) not in this build; walking parents instead");
        }
        if let Some(i) = all.iter().position(|p| p.is_null()) {
            crate::error!("unity: required Unity API #{i} not found; badges disabled");
            return None;
        }
        Some(u)
    })
    .as_ref()
}

pub fn available() -> bool {
    unity().is_some()
}

pub fn component_class() -> Class {
    unity().map(|u| u.component_class.0).unwrap_or(null_mut())
}

fn call(m: &M, this: Obj, args: &mut [*mut c_void]) -> Result<Obj, ()> {
    il::invoke(m.0, this, args)
}

fn nonnull(o: Obj) -> Result<Obj, ()> {
    if o.is_null() {
        Err(())
    } else {
        Ok(o)
    }
}

const GLYPH_NAME: &str = "Icon";
static BADGE_STR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static GLYPH_STR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A managed string, made once and kept alive.
fn pinned_str(slot: &std::sync::atomic::AtomicU32, text: &str) -> Obj {
    let h = slot.load(std::sync::atomic::Ordering::Relaxed);
    if h != 0 {
        return il::pinned(h);
    }
    let s = il::new_string(text);
    let h = il::pin(s);
    if h == 0 {
        return s; // no pinning available: a fresh string each time
    }
    slot.store(h, std::sync::atomic::Ordering::Relaxed);
    il::pinned(h)
}

/// A `System.Type` for a class, kept alive.
pub fn pinned_type(klass: Class) -> u32 {
    il::pin(il::type_object(klass))
}

/// Per parent object: inside one of the asked types, and when checked.
type ScreenCache = std::collections::HashMap<usize, (bool, std::time::Instant)>;
static SCREEN_PARENTS: std::sync::Mutex<Option<ScreenCache>> = std::sync::Mutex::new(None);

/// Drop what [`inside_any`] remembers (it's about to be asked other types).
pub fn forget_screens() {
    if let Ok(mut g) = SCREEN_PARENTS.try_lock() {
        *g = None;
    }
}

/// Whether `icon` sits inside a component of one of these types (pinned
/// `System.Type` handles).
///
/// Without `GetComponentInParent` (stripped from some builds) the parents
/// are walked once, checking every type at each level, and the answer is
/// remembered for each parent for a few seconds. Icons in one list share
/// their parents, so after the first icon the rest cost two calls each
/// (this is what made opening Transfer stutter).
pub fn inside_any(icon: Obj, types: &[u32]) -> Result<bool, ()> {
    let u = unity().ok_or(())?;
    let ts: Vec<Obj> = types.iter().map(|h| il::pinned(*h)).filter(|t| !t.is_null()).collect();
    if !u.comp_in_parent.0.is_null() {
        for &t in &ts {
            if !call(&u.comp_in_parent, icon, &mut [t])?.is_null() {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    const TTL: std::time::Duration = std::time::Duration::from_secs(60);
    let mut seen: Vec<usize> = Vec::new();
    let mut tr = call(&u.comp_get_transform, icon, &mut [])?;
    let mut found = false;
    for depth in 0..64 {
        if tr.is_null() {
            break;
        }
        if depth > 0 {
            let hit = SCREEN_PARENTS
                .try_lock()
                .ok()
                .and_then(|g| g.as_ref().and_then(|m| m.get(&(tr as usize)).copied()))
                .filter(|(_, at)| at.elapsed() < TTL);
            if let Some((ok, _)) = hit {
                found = ok;
                break;
            }
            seen.push(tr as usize);
        }
        for &t in &ts {
            if !call(&u.comp_get_component, tr, &mut [t])?.is_null() {
                found = true;
                break;
            }
        }
        if found {
            break;
        }
        tr = call(&u.tr_get_parent, tr, &mut [])?;
    }
    if let Ok(mut g) = SCREEN_PARENTS.try_lock() {
        let m = g.get_or_insert_with(ScreenCache::new);
        if m.len() > 4096 {
            m.clear();
        }
        let now = std::time::Instant::now();
        for k in seen {
            m.insert(k, (found, now));
        }
    }
    Ok(found)
}

/// Name of the top-most object above `icon` (for the log).
pub fn root_name(icon: Obj) -> String {
    let Some(u) = unity() else { return String::new() };
    let tr_class = il::class("UnityEngine.CoreModule.dll", "UnityEngine", "Transform");
    let get_root = il::method(tr_class, "get_root", 0);
    let r = (|| -> Result<String, ()> {
        let tr = nonnull(call(&u.comp_get_transform, icon, &mut [])?)?;
        let root = nonnull(il::invoke(get_root, tr, &mut [])?)?;
        let name = nonnull(call(&u.obj_get_name, root, &mut [])?)?;
        Ok(il::string_to_rust(name))
    })();
    r.unwrap_or_default()
}

/// Colour last applied to each badge (by the badge's Transform), so an
/// unchanged badge is left alone: re-colouring or re-ordering makes Unity
/// rebuild the whole list's canvas, which is what made the roster stutter.
static APPLIED: std::sync::Mutex<Option<std::collections::HashMap<usize, Option<[u32; 5]>>>> =
    std::sync::Mutex::new(None);

fn applied(badge_tr: Obj) -> Option<Option<[u32; 5]>> {
    APPLIED.try_lock().ok()?.as_ref()?.get(&(badge_tr as usize)).copied()
}

fn remember(badge_tr: Obj, c: Option<[u32; 5]>) {
    if let Ok(mut g) = APPLIED.try_lock() {
        let m = g.get_or_insert_with(std::collections::HashMap::new);
        if m.len() > 20_000 {
            m.clear();
        }
        m.insert(badge_tr as usize, c);
    }
}

fn key(b: crate::scan::Badge) -> [u32; 5] {
    let c = b.rgba.map(f32::to_bits);
    [c[0], c[1], c[2], c[3], u32::from(b.icon)]
}

/// Show (Some) or hide (None) the badge on `icon`, a live Component.
pub fn set_badge(icon: Obj, badge: Option<crate::scan::Badge>, anchor: [f32; 4]) -> Result<(), ()> {
    let u = unity().ok_or(())?;
    if !il::is_a(icon, u.component_class.0) {
        return Err(());
    }
    let tr = nonnull(call(&u.comp_get_transform, icon, &mut [])?)?;
    let name = nonnull(pinned_str(&BADGE_STR, BADGE_NAME))?;
    let existing = call(&u.tr_find, tr, &mut [name])?;

    let Some(b) = badge else {
        if !existing.is_null() && applied(existing) != Some(None) {
            let go = nonnull(call(&u.comp_get_game_object, existing, &mut [])?)?;
            let mut f = false;
            call(&u.go_set_active, go, &mut [&mut f as *mut bool as *mut c_void])?;
            remember(existing, None);
        }
        return Ok(());
    };
    let mut rgba = b.rgba;
    if !existing.is_null() && applied(existing) == Some(Some(key(b))) {
        return Ok(()); // already showing this: nothing to do
    }
    let sprites = sprites::get();

    let image_type = nonnull(il::type_object(u.image_class.0))?;
    let (go, badge_tr, image, created) = if existing.is_null() {
        let (go, badge_tr, image) = new_image(u, name, tr, [anchor[0], anchor[1]], [anchor[2], anchor[3]])?;
        if let Some(sp) = sprites {
            sprites::set_sprite(&sp, image, sp.disc)?;
            let gname = nonnull(pinned_str(&GLYPH_STR, GLYPH_NAME))?;
            let (_, _, glyph) = new_image(u, gname, badge_tr, [0.0, 0.0], [1.0, 1.0])?;
            sprites::set_sprite(&sp, glyph, sp.glyphs[0])?;
        }
        (go, badge_tr, image, true)
    } else {
        let go = nonnull(call(&u.comp_get_game_object, existing, &mut [])?)?;
        let image = nonnull(call(&u.comp_get_component, existing, &mut [image_type])?)?;
        (go, existing, image, false)
    };

    call(&u.g_set_color, image, &mut [rgba.as_mut_ptr() as *mut c_void])?;
    if let Some(sp) = sprites {
        if !created {
            sprites::set_sprite(&sp, image, sp.disc)?; // may have been remade
        }
        let gname = nonnull(pinned_str(&GLYPH_STR, GLYPH_NAME))?;
        let gtr = call(&u.tr_find, badge_tr, &mut [gname])?;
        if !gtr.is_null() {
            let glyph = nonnull(call(&u.comp_get_component, gtr, &mut [image_type])?)?;
            let h = sp.glyphs[(b.icon as usize).min(sp.glyphs.len() - 1)];
            sprites::set_sprite(&sp, glyph, h)?;
        }
    }
    let mut t = true;
    call(&u.go_set_active, go, &mut [&mut t as *mut bool as *mut c_void])?;
    if created {
        call(&u.tr_set_as_last_sibling, badge_tr, &mut [])?;
    }
    remember(badge_tr, Some(key(b)));
    Ok(())
}

/// A new child object with an Image that ignores clicks, stretched over
/// `lo`..`hi` (anchors, 0-1) of `parent`.
fn new_image(u: &Unity, name: Obj, parent: Obj, lo: [f32; 2], hi: [f32; 2]) -> Result<(Obj, Obj, Obj), ()> {
    let image_type = nonnull(il::type_object(u.image_class.0))?;
    let alloc = crate::api::api().il2cpp_object_new.ok_or(())?;
    let go = nonnull(unsafe { alloc(u.game_object_class.0) })?;
    call(&u.go_ctor, go, &mut [name])?;
    let image = nonnull(call(&u.go_add_component, go, &mut [image_type])?)?;
    let tr = nonnull(call(&u.go_get_transform, go, &mut [])?)?;
    if !il::is_a(tr, u.rect_transform_class.0) {
        return Err(());
    }
    let mut keep_world = false;
    call(&u.tr_set_parent, tr, &mut [parent, &mut keep_world as *mut bool as *mut c_void])?;
    let (mut lo, mut hi) = (lo, hi);
    let mut zero = [0f32, 0f32];
    call(&u.rt_anchor_min, tr, &mut [lo.as_mut_ptr() as *mut c_void])?;
    call(&u.rt_anchor_max, tr, &mut [hi.as_mut_ptr() as *mut c_void])?;
    call(&u.rt_offset_min, tr, &mut [zero.as_mut_ptr() as *mut c_void])?;
    call(&u.rt_offset_max, tr, &mut [zero.as_mut_ptr() as *mut c_void])?;
    let mut no = false;
    call(&u.g_set_raycast, image, &mut [&mut no as *mut bool as *mut c_void])?;
    Ok((go, tr, image))
}

/// Badge pictures, made once from pixels built into the plugin.
mod sprites {
    use super::*;

    const N: i32 = 64;
    static DISC: &[u8] = include_bytes!("icons/disc.a");
    static GLYPHS: [&[u8]; 8] = [
        include_bytes!("icons/trash.rgba"),
        include_bytes!("icons/warn.rgba"),
        include_bytes!("icons/question.rgba"),
        include_bytes!("icons/down.rgba"),
        include_bytes!("icons/cross.rgba"),
        include_bytes!("icons/star.rgba"),
        include_bytes!("icons/dot.rgba"),
        include_bytes!("icons/flask.rgba"),
    ];

    #[derive(Clone, Copy)]
    pub struct Sprites {
        /// gchandles of the Sprite objects and the disc's texture.
        pub disc: u32,
        pub glyphs: [u32; 8],
        disc_tex: u32,
        set_sprite: M,
        set_preserve: M,
    }
    unsafe impl Send for Sprites {}

    /// (sprites, gave up). Rebuilt when Unity has unloaded them (leaving a
    /// screen unloads unused assets, which showed as white boxes).
    static S: std::sync::Mutex<(Option<Sprites>, bool)> = std::sync::Mutex::new((None, false));

    /// Whether a Unity object still has its native side (`m_CachedPtr`,
    /// the first field of every `UnityEngine.Object`).
    fn alive(h: u32) -> bool {
        let o = il::pinned(h);
        if o.is_null() || !il::readable(o, 0x18) {
            return false;
        }
        unsafe { *(o.byte_add(0x10) as *const usize) != 0 }
    }

    pub fn get() -> Option<Sprites> {
        let mut g = S.try_lock().ok()?;
        if let Some(s) = g.0 {
            if alive(s.disc) && alive(s.disc_tex) {
                return Some(s);
            }
            // Never rebuild in a loop: each build makes 9 textures that the
            // game is told to keep, so a wrong "unloaded" answer would pile
            // them up. A few rebuilds per session at most, then squares.
            static REBUILDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = REBUILDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            crate::info!("unity: badge icons were unloaded by the game; making them again ({n})");
            g.0 = None;
            if n > 5 {
                crate::warn!("unity: badge icons keep disappearing; using plain squares for this session");
                g.1 = true;
            }
            if let Ok(mut a) = super::APPLIED.try_lock() {
                *a = None; // every badge needs its pictures set again
            }
        }
        if g.1 {
            return None;
        }
        let r = build();
        match &r {
            Some(_) => crate::info!("unity: badge icons ready"),
            None => {
                crate::warn!("unity: couldn't make badge icons here; using plain squares");
                g.1 = true;
            }
        }
        g.0 = r;
        r
    }

    pub fn set_sprite(s: &Sprites, image: Obj, h: u32) -> Result<(), ()> {
        let sp = nonnull(il::pinned(h))?;
        call(&s.set_sprite, image, &mut [sp])?;
        let mut yes = true;
        call(&s.set_preserve, image, &mut [&mut yes as *mut bool as *mut c_void])?;
        Ok(())
    }

    fn build() -> Option<Sprites> {
        let core = "UnityEngine.CoreModule.dll";
        let tex_c = il::class(core, "UnityEngine", "Texture2D");
        let c32 = il::class(core, "UnityEngine", "Color32");
        let sprite_c = il::class(core, "UnityEngine", "Sprite");
        let img_c = il::class("UnityEngine.UI.dll", "UnityEngine.UI", "Image");
        let set_sprite = il::method(img_c, "set_sprite", 1);
        let set_preserve = il::method(img_c, "set_preserveAspect", 1);
        let ctor = il::method_overload(tex_c, ".ctor", &[0x08, 0x08]);
        let set_px = il::method(tex_c, "SetPixels32", 1);
        let apply0 = il::method(tex_c, "Apply", 0);
        let apply2 = il::method(tex_c, "Apply", 2);
        let wrap = il::method(il::class(core, "UnityEngine", "Texture"), "set_wrapMode", 1);
        let hide = il::method(il::class(core, "UnityEngine", "Object"), "set_hideFlags", 1);
        let need = [tex_c as *const c_void, c32, sprite_c, set_sprite, set_preserve, ctor, set_px];
        if let Some(i) = need.iter().position(|p| p.is_null()) {
            crate::warn!("unity: sprite API #{i} missing");
            return None;
        }
        if apply0.is_null() && apply2.is_null() {
            crate::warn!("unity: Texture2D.Apply missing");
            return None;
        }
        // Sprite.Create with the fewest arguments this build has.
        let mut create = (std::ptr::null(), 0);
        for argc in 3..=8 {
            let m = il::method(sprite_c, "Create", argc);
            if !m.is_null() {
                create = (m, argc);
                break;
            }
        }
        if create.0.is_null() {
            crate::warn!("unity: Sprite.Create missing");
            return None;
        }
        let array_new = il::ex().il2cpp_array_new?;
        let alloc = crate::api::api().il2cpp_object_new?;

        let make = |rgba: &[u8]| -> Option<(u32, u32)> {
            let px = (N * N) as usize;
            if rgba.len() != px * 4 {
                return None;
            }
            let tex = unsafe { alloc(tex_c) };
            if tex.is_null() {
                return None;
            }
            let (mut w, mut h) = (N, N);
            il::invoke(ctor, tex, &mut [&mut w as *mut i32 as *mut c_void, &mut h as *mut i32 as *mut c_void]).ok()?;
            let arr = unsafe { array_new(c32, px) };
            if arr.is_null() || !il::readable(arr, 0x20 + px * 4) {
                return None;
            }
            unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr(), arr.byte_add(0x20) as *mut u8, px * 4) };
            il::invoke(set_px, tex, &mut [arr]).ok()?;
            if !wrap.is_null() {
                let mut clamp = 1i32;
                let _ = il::invoke(wrap, tex, &mut [&mut clamp as *mut i32 as *mut c_void]);
            }
            if !apply0.is_null() {
                il::invoke(apply0, tex, &mut []).ok()?;
            } else {
                let (mut a, mut b) = (true, false);
                il::invoke(apply2, tex, &mut [&mut a as *mut bool as *mut c_void, &mut b as *mut bool as *mut c_void]).ok()?;
            }
            let mut rect = [0f32, 0.0, N as f32, N as f32];
            let mut pivot = [0.5f32, 0.5];
            let mut ppu = 100f32;
            let mut extrude = 0u32;
            let mut mesh = 0i32; // FullRect
            let mut border = [0f32; 4];
            let mut phys = false;
            let mut args: Vec<*mut c_void> = vec![
                tex,
                rect.as_mut_ptr() as *mut c_void,
                pivot.as_mut_ptr() as *mut c_void,
                &mut ppu as *mut f32 as *mut c_void,
                &mut extrude as *mut u32 as *mut c_void,
                &mut mesh as *mut i32 as *mut c_void,
                border.as_mut_ptr() as *mut c_void,
                &mut phys as *mut bool as *mut c_void,
            ];
            args.truncate(create.1 as usize);
            let sp = il::invoke(create.0, std::ptr::null_mut(), &mut args).ok()?;
            if sp.is_null() {
                return None;
            }
            // Keep them through the game's "unload unused assets".
            if !hide.is_null() {
                let mut flags = 32i32; // HideFlags.DontUnloadUnusedAsset
                let _ = il::invoke(hide, tex, &mut [&mut flags as *mut i32 as *mut c_void]);
                let _ = il::invoke(hide, sp, &mut [&mut flags as *mut i32 as *mut c_void]);
            }
            let th = il::pin(tex);
            let h = il::pin(sp);
            (h != 0 && th != 0).then_some((h, th))
        };

        let disc_rgba: Vec<u8> = DISC.iter().flat_map(|a| [255, 255, 255, *a]).collect();
        let (disc, disc_tex) = make(&disc_rgba)?;
        let mut glyphs = [0u32; 8];
        for (i, g) in GLYPHS.iter().enumerate() {
            glyphs[i] = make(g)?.0;
        }
        Some(Sprites { disc, glyphs, disc_tex, set_sprite: M(set_sprite), set_preserve: M(set_preserve) })
    }
}
