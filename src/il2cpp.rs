//! Defensive helpers for reading live il2cpp objects.
//!
//! Rules every helper follows:
//! * a null object, a missing field or a missing export gives a neutral value
//!   (null / 0 / empty), never a crash;
//! * value-type fields are copied into an oversized buffer after asking the
//!   runtime how big they are, so a field that grows in a game update is
//!   skipped instead of overrunning the stack;
//! * managed code is only ever called through `il2cpp_runtime_invoke` with an
//!   exception out-pointer, so a managed exception is caught, not propagated
//!   across the FFI boundary.

use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;
use std::sync::OnceLock;

use crate::api::{api, cstr, sym};

pub type Obj = *mut c_void;
pub type Class = *mut c_void;

macro_rules! exports {
    ($( $name:ident : fn($($arg:ty),*) $(-> $ret:ty)? ; )*) => {
        #[allow(non_snake_case, dead_code)]
        pub struct Exports { $( pub $name: Option<unsafe extern "C" fn($($arg),*) $(-> $ret)?>, )* }
        impl Exports {
            fn load() -> Self {
                Exports { $( $name: sym(stringify!($name)).map(|p| unsafe {
                    std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p)
                }), )* }
            }
        }
    };
}

exports! {
    il2cpp_runtime_invoke: fn(*const c_void, Obj, *mut *mut c_void, *mut Obj) -> Obj;
    il2cpp_object_get_class: fn(Obj) -> Class;
    il2cpp_class_is_subclass_of: fn(Class, Class, bool) -> bool;
    il2cpp_class_get_type: fn(Class) -> *const c_void;
    il2cpp_type_get_object: fn(*const c_void) -> Obj;
    il2cpp_field_get_type: fn(*mut c_void) -> *const c_void;
    il2cpp_field_get_offset: fn(*mut c_void) -> usize;
    il2cpp_class_from_il2cpp_type: fn(*const c_void) -> Class;
    il2cpp_class_value_size: fn(Class, *mut u32) -> i32;
    il2cpp_class_get_element_class: fn(Class) -> Class;
    il2cpp_class_get_rank: fn(Class) -> i32;
    il2cpp_class_array_element_size: fn(Class) -> i32;
    il2cpp_domain_get: fn() -> *mut c_void;
    il2cpp_domain_get_assemblies: fn(*const c_void, *mut usize) -> *mut *const c_void;
    il2cpp_assembly_get_image: fn(*const c_void) -> *const c_void;
    il2cpp_image_get_name: fn(*const c_void) -> *const c_char;
    il2cpp_image_get_class_count: fn(*const c_void) -> usize;
    il2cpp_image_get_class: fn(*const c_void, usize) -> Class;
    il2cpp_class_get_name: fn(Class) -> *const c_char;
    il2cpp_class_get_namespace: fn(Class) -> *const c_char;
    il2cpp_class_get_declaring_type: fn(Class) -> Class;
    il2cpp_class_is_valuetype: fn(Class) -> bool;
    il2cpp_class_is_enum: fn(Class) -> bool;
    il2cpp_class_is_generic: fn(Class) -> bool;
    il2cpp_class_is_inflated: fn(Class) -> bool;
    il2cpp_method_get_name: fn(*const c_void) -> *const c_char;
    il2cpp_method_get_param_count: fn(*const c_void) -> u32;
    il2cpp_method_get_param: fn(*const c_void, u32) -> *const c_void;
    il2cpp_method_get_param_name: fn(*const c_void, u32) -> *const c_char;
    il2cpp_method_get_return_type: fn(*const c_void) -> *const c_void;
    il2cpp_method_get_flags: fn(*const c_void, *mut u32) -> u32;
    il2cpp_method_is_generic: fn(*const c_void) -> bool;
    il2cpp_type_get_type: fn(*const c_void) -> i32;
    il2cpp_type_is_byref: fn(*const c_void) -> bool;
    il2cpp_class_get_fields: fn(Class, *mut *mut c_void) -> *mut c_void;
    il2cpp_field_get_name: fn(*mut c_void) -> *const c_char;
    il2cpp_field_get_flags: fn(*mut c_void) -> i32;
    il2cpp_class_get_parent: fn(Class) -> Class;
    il2cpp_gchandle_new: fn(Obj, bool) -> u32;
    il2cpp_gchandle_get_target: fn(u32) -> Obj;
    il2cpp_gchandle_free: fn(u32);
    il2cpp_array_new: fn(Class, usize) -> Obj;
}

pub fn ex() -> &'static Exports {
    static E: OnceLock<Exports> = OnceLock::new();
    E.get_or_init(Exports::load)
}

pub fn c_to_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

// ---------------------------------------------------------------- memory safety

// Within one scan tick (a few ms on the main thread) memory that was readable
// a moment ago is still readable, so committed regions are remembered for the
// tick only. Outside a tick every check asks Windows again.
thread_local! {
    static REGIONS: std::cell::RefCell<Option<Vec<(usize, usize)>>> = const { std::cell::RefCell::new(None) };
}

/// Start remembering readable regions on this thread (until `end_tick`).
pub fn begin_tick() {
    REGIONS.with(|r| *r.borrow_mut() = Some(Vec::with_capacity(64)));
}

pub fn end_tick() {
    REGIONS.with(|r| *r.borrow_mut() = None);
}

#[cfg_attr(not(windows), allow(dead_code))]
fn region_cached(start: usize, end: usize) -> bool {
    REGIONS.with(|r| r.borrow().as_ref().is_some_and(|v| v.iter().any(|(a, b)| *a <= start && end <= *b)))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn remember_region(start: usize, end: usize) {
    REGIONS.with(|r| {
        if let Some(v) = r.borrow_mut().as_mut() {
            if v.len() >= 256 {
                v.clear();
            }
            v.push((start, end));
        }
    });
}

/// Whether `len` bytes at `p` are committed, readable memory. Every raw
/// pointer this plugin follows is checked with this first, so a stale or
/// unexpected pointer means "no data" instead of a crash.
#[cfg(windows)]
pub fn readable(p: *const c_void, len: usize) -> bool {
    #[repr(C)]
    struct Mbi {
        base: *mut c_void,
        alloc_base: *mut c_void,
        alloc_protect: u32,
        partition: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        kind: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn VirtualQuery(addr: *const c_void, buf: *mut Mbi, len: usize) -> usize;
    }
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_GUARD: u32 = 0x100;
    if (p as usize) < 0x10000 || len == 0 {
        return false;
    }
    let mut start = p as usize;
    let end = match start.checked_add(len) {
        Some(e) => e,
        None => return false,
    };
    if region_cached(start, end) {
        return true;
    }
    while start < end {
        let mut m: Mbi = unsafe { std::mem::zeroed() };
        if unsafe { VirtualQuery(start as *const c_void, &mut m, std::mem::size_of::<Mbi>()) } == 0 {
            return false;
        }
        if m.state != MEM_COMMIT || m.protect & (PAGE_NOACCESS | PAGE_GUARD) != 0 || m.protect == 0 {
            return false;
        }
        let region_end = (m.base as usize).saturating_add(m.region_size);
        if region_end <= start {
            return false;
        }
        remember_region(m.base as usize, region_end);
        start = region_end;
    }
    true
}

#[cfg(not(windows))]
pub fn readable(p: *const c_void, len: usize) -> bool {
    !p.is_null() && len > 0
}

// ---------------------------------------------------------------- classes

pub fn image(name: &str) -> *const c_void {
    let Some(f) = api().il2cpp_get_assembly_image else { return std::ptr::null() };
    let n = cstr(name);
    unsafe { f(n.as_ptr()) }
}

pub fn class(image_name: &str, ns: &str, name: &str) -> Class {
    let img = image(image_name);
    let Some(f) = api().il2cpp_get_class else { return null_mut() };
    if img.is_null() {
        return null_mut();
    }
    let (n1, n2) = (cstr(ns), cstr(name));
    unsafe { f(img, n1.as_ptr(), n2.as_ptr()) }
}

pub fn nested(parent: Class, name: &str) -> Class {
    let Some(f) = api().il2cpp_find_nested_class else { return null_mut() };
    if parent.is_null() {
        return null_mut();
    }
    let n = cstr(name);
    unsafe { f(parent, n.as_ptr()) }
}

pub fn method(klass: Class, name: &str, argc: i32) -> *const c_void {
    let Some(f) = api().il2cpp_get_method else { return std::ptr::null() };
    if klass.is_null() {
        return std::ptr::null();
    }
    let n = cstr(name);
    unsafe { f(klass, n.as_ptr(), argc) }
}

/// Pick an overload by the il2cpp type enum of each parameter.
pub fn method_overload(klass: Class, name: &str, params: &[i32]) -> *const c_void {
    let Some(f) = api().il2cpp_get_method_overload else { return std::ptr::null() };
    if klass.is_null() {
        return std::ptr::null();
    }
    let n = cstr(name);
    unsafe { f(klass, n.as_ptr(), params.as_ptr(), params.len()) }
}

pub fn class_of(obj: Obj) -> Class {
    if obj.is_null() || !readable(obj, 16) {
        return null_mut();
    }
    let klass = unsafe { *(obj as *const Class) };
    if klass.is_null() || !readable(klass, 64) {
        return null_mut();
    }
    match ex().il2cpp_object_get_class {
        Some(f) => unsafe { f(obj) },
        None => unsafe { *(obj as *const Class) },
    }
}

pub fn is_a(obj: Obj, klass: Class) -> bool {
    if obj.is_null() || klass.is_null() {
        return false;
    }
    let c = class_of(obj);
    if c == klass {
        return true;
    }
    match ex().il2cpp_class_is_subclass_of {
        Some(f) => unsafe { f(c, klass, false) },
        None => false,
    }
}

pub fn class_is_subclass(c: Class, base: Class) -> bool {
    if c.is_null() || base.is_null() {
        return false;
    }
    c == base || ex().il2cpp_class_is_subclass_of.map(|f| unsafe { f(c, base, false) }).unwrap_or(false)
}

pub fn class_full_name(c: Class) -> String {
    let e = ex();
    let (Some(name), Some(ns)) = (e.il2cpp_class_get_name, e.il2cpp_class_get_namespace) else {
        return "?".into();
    };
    let mut parts = vec![c_to_string(unsafe { name(c) })];
    let mut cur = c;
    while let Some(decl) = e.il2cpp_class_get_declaring_type {
        let d = unsafe { decl(cur) };
        if d.is_null() {
            break;
        }
        parts.push(c_to_string(unsafe { name(d) }));
        cur = d;
    }
    parts.reverse();
    let n = c_to_string(unsafe { ns(cur) });
    if n.is_empty() {
        parts.join(".")
    } else {
        format!("{}.{}", n, parts.join("."))
    }
}

/// A `System.Type` object for a class, for `AddComponent(Type)`.
pub fn type_object(klass: Class) -> Obj {
    let e = ex();
    let (Some(gt), Some(go)) = (e.il2cpp_class_get_type, e.il2cpp_type_get_object) else {
        return null_mut();
    };
    if klass.is_null() {
        return null_mut();
    }
    unsafe { go(gt(klass)) }
}

// ---------------------------------------------------------------- fields

const VALUE_BUF: usize = 64;

/// Resolve a field on the object's own class, trying C#'s usual spellings.
fn field(obj: Obj, name: &str) -> *mut c_void {
    let klass = class_of(obj);
    if klass.is_null() {
        return null_mut();
    }
    // Field metadata never moves, so lookups are cached per (class, name).
    type Key = (usize, usize, usize);
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<Key, (String, usize)>> = Default::default();
    }
    let key = (klass as usize, name.as_ptr() as usize, name.len());
    if let Some(fi) = CACHE.with(|c| c.borrow().get(&key).filter(|(n, _)| n == name).map(|(_, f)| *f)) {
        return fi as *mut c_void;
    }
    let fi = field_lookup(klass, name);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4096 {
            c.clear();
        }
        c.insert(key, (name.to_string(), fi as usize));
    });
    fi
}

fn field_lookup(klass: Class, name: &str) -> *mut c_void {
    let Some(f) = api().il2cpp_get_field_from_name else { return null_mut() };
    let base = name.trim_start_matches('_');
    let mut cap = base.to_string();
    if let Some(first) = cap.get(0..1) {
        cap.replace_range(0..1, &first.to_uppercase());
    }
    for n in [name.to_string(), format!("_{base}"), format!("<{cap}>k__BackingField"), cap.clone()] {
        let c = cstr(&n);
        let fi = unsafe { f(klass, c.as_ptr()) };
        if !fi.is_null() {
            return fi;
        }
    }
    null_mut()
}

/// Whether a field's value fits our buffer. `true` if the runtime cannot say.
fn fits(fi: *mut c_void) -> bool {
    let e = ex();
    let (Some(ft), Some(cft), Some(vs)) =
        (e.il2cpp_field_get_type, e.il2cpp_class_from_il2cpp_type, e.il2cpp_class_value_size)
    else {
        return true;
    };
    unsafe {
        let t = ft(fi);
        if t.is_null() {
            return false;
        }
        let k = cft(t);
        if k.is_null() {
            return false;
        }
        // Reference-type fields hold a single pointer.
        if let Some(isvt) = e.il2cpp_class_is_valuetype {
            if !isvt(k) {
                return true;
            }
        }
        let mut align = 0u32;
        let size = vs(k, &mut align);
        size >= 0 && (size as usize) <= VALUE_BUF
    }
}

fn read_raw(obj: Obj, name: &str) -> Option<[u8; VALUE_BUF]> {
    if obj.is_null() {
        return None;
    }
    let get = api().il2cpp_get_field_value?;
    if class_of(obj).is_null() {
        return None;
    }
    let fi = field(obj, name);
    if fi.is_null() || !fits(fi) {
        return None;
    }
    let mut buf = [0u8; VALUE_BUF];
    unsafe { get(obj, fi, buf.as_mut_ptr() as *mut c_void) };
    Some(buf)
}

/// A `long` field, plain or CodeStage `ObscuredLong` (key, then hidden
/// value, XORed). None if the field is missing or of another type.
pub fn read_long(obj: Obj, name: &str) -> Option<i64> {
    let b = read_raw(obj, name)?;
    let e = ex();
    let (ft, tt) = (e.il2cpp_field_get_type?, e.il2cpp_type_get_type?);
    let t = unsafe { tt(ft(field(obj, name))) };
    let at = |i: usize| i64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    match t {
        0x0a | 0x0b => Some(at(0)),
        0x11 => Some(at(8) ^ at(0)),
        _ => None,
    }
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub fn read_ref(obj: Obj, name: &str) -> Obj {
    read_raw(obj, name)
        .map(|b| usize::from_le_bytes(b[0..8].try_into().unwrap()) as Obj)
        .unwrap_or(null_mut())
}

pub fn read_i32(obj: Obj, name: &str) -> i32 {
    read_raw(obj, name).map(|b| i32_at(&b, 0)).unwrap_or(0)
}

/// CodeStage `ObscuredInt`: `currentCryptoKey` then `hiddenValue`, XORed.
pub fn read_obscured_i32(obj: Obj, name: &str) -> i32 {
    read_raw(obj, name).map(|b| i32_at(&b, 4) ^ i32_at(&b, 0)).unwrap_or(0)
}

/// CodeStage `ObscuredBool`: one key byte, then an int that is `0xB5` for false.
pub fn read_obscured_bool(obj: Obj, name: &str) -> bool {
    read_raw(obj, name).map(|b| (i32_at(&b, 4) ^ i32::from(b[0])) != 0xB5).unwrap_or(false)
}

/// Like [`read_obscured_bool`], but `None` when the field isn't there.
pub fn read_obscured_bool_opt(obj: Obj, name: &str) -> Option<bool> {
    read_raw(obj, name).map(|b| (i32_at(&b, 4) ^ i32::from(b[0])) != 0xB5)
}

// ---------------------------------------------------------------- arrays

const MAX_ELEMS: usize = 10_000;

/// Length and element base of an array object, after checking it really is
/// an array and its memory is readable.
fn array_parts(arr: Obj, elem_size: usize) -> Option<(usize, *const u8)> {
    let c = class_of(arr);
    if c.is_null() {
        return None;
    }
    if let Some(rank) = ex().il2cpp_class_get_rank {
        if unsafe { rank(c) } < 1 {
            return None;
        }
    }
    if !readable(arr, 0x20) {
        return None;
    }
    let len = unsafe { *(arr.byte_add(0x18) as *const usize) };
    if len > MAX_ELEMS {
        return None;
    }
    let base = unsafe { arr.byte_add(0x20) as *const u8 };
    if len > 0 && !readable(base as *const c_void, len * elem_size) {
        return None;
    }
    Some((len, base))
}

/// Elements of a reference-type `T[]`.
pub fn obj_array(arr: Obj) -> Vec<Obj> {
    let Some((len, base)) = array_parts(arr, 8) else { return Vec::new() };
    let base = base as *const Obj;
    (0..len).map(|i| unsafe { *base.add(i) }).filter(|p| !p.is_null()).collect()
}

/// Items of a `List<T>` read from its backing fields (no managed calls).
pub fn list_items(list: Obj) -> Vec<Obj> {
    if list.is_null() {
        return Vec::new();
    }
    let items = read_ref(list, "_items");
    let size = read_i32(list, "_size").max(0) as usize;
    let mut v = obj_array(items);
    v.truncate(size);
    v
}

/// `(count, version)` of a `Dictionary`: changes whenever it is modified.
pub fn dict_stamp(dict: Obj) -> (i32, i32) {
    if dict.is_null() {
        return (0, 0);
    }
    let mut count = read_i32(dict, "_count");
    if count == 0 {
        count = read_i32(dict, "count");
    }
    let mut version = read_i32(dict, "_version");
    if version == 0 {
        version = read_i32(dict, "version");
    }
    (count, version)
}

/// Values of a `Dictionary<K, V>` whose values are references.
pub fn dict_values(dict: Obj) -> Vec<Obj> {
    if dict.is_null() {
        return Vec::new();
    }
    let e = ex();
    let (Some(elem), Some(esize), Some(foff)) =
        (e.il2cpp_class_get_element_class, e.il2cpp_class_array_element_size, e.il2cpp_field_get_offset)
    else {
        return Vec::new();
    };
    let Some(gf) = api().il2cpp_get_field_from_name else { return Vec::new() };
    let mut entries = read_ref(dict, "_entries");
    if entries.is_null() {
        entries = read_ref(dict, "entries");
    }
    if entries.is_null() {
        return Vec::new();
    }
    let mut count = read_i32(dict, "_count");
    if count == 0 {
        count = read_i32(dict, "count");
    }
    unsafe {
        let arr_class = class_of(entries);
        if arr_class.is_null() {
            return Vec::new();
        }
        let entry_class = elem(arr_class);
        if entry_class.is_null() {
            return Vec::new();
        }
        // Size of one Entry struct inside the array (asked of the element class).
        let stride = esize(entry_class);
        let (hc, vf) = (cstr("hashCode"), cstr("value"));
        let (hf, valf) = (gf(entry_class, hc.as_ptr()), gf(entry_class, vf.as_ptr()));
        if stride <= 0 || hf.is_null() || valf.is_null() {
            return Vec::new();
        }
        // Offsets of a value type's fields include the 0x10 object header.
        let (hoff, voff) = (foff(hf).wrapping_sub(0x10), foff(valf).wrapping_sub(0x10));
        let stride = stride as usize;
        if hoff + 4 > stride || voff + 8 > stride {
            return Vec::new();
        }
        let Some((cap, base)) = array_parts(entries, stride) else { return Vec::new() };
        let used = (count.max(0) as usize).min(cap).min(MAX_ELEMS);
        let mut out = Vec::with_capacity(used);
        for i in 0..used {
            let slot = base.add(i * stride);
            let hash = *(slot.add(hoff) as *const i32);
            let val = *(slot.add(voff) as *const Obj);
            if hash >= 0 && !val.is_null() {
                out.push(val);
            }
        }
        out
    }
}

// ---------------------------------------------------------------- calls

/// Call a managed method safely. Returns `Err` if the method is missing or
/// threw. `args` holds pointers to each argument value (or the object itself
/// for reference types), exactly as `il2cpp_runtime_invoke` expects.
pub fn invoke(method: *const c_void, this: Obj, args: &mut [*mut c_void]) -> Result<Obj, ()> {
    let Some(inv) = ex().il2cpp_runtime_invoke else { return Err(()) };
    if method.is_null() {
        return Err(());
    }
    let mut exc: Obj = null_mut();
    let ret = unsafe {
        inv(method, this, if args.is_empty() { null_mut() } else { args.as_mut_ptr() }, &mut exc)
    };
    if exc.is_null() {
        Ok(ret)
    } else {
        Err(())
    }
}

pub fn new_string(s: &str) -> Obj {
    let Some(f) = api().il2cpp_string_new else { return null_mut() };
    let c = cstr(s);
    unsafe { f(c.as_ptr()) }
}

/// Keep a managed object alive for the rest of the session and return a
/// handle to it (0 if unavailable).
pub fn pin(obj: Obj) -> u32 {
    match ex().il2cpp_gchandle_new {
        Some(f) if !obj.is_null() => unsafe { f(obj, false) },
        _ => 0,
    }
}

pub fn pinned(h: u32) -> Obj {
    match ex().il2cpp_gchandle_get_target {
        Some(f) if h != 0 => unsafe { f(h) },
        _ => null_mut(),
    }
}

/// `ObscuredInt[]` (or plain `int[]`) values. Element size from the runtime.
pub fn obscured_int_array(arr: Obj) -> Vec<i32> {
    let c = class_of(arr);
    if c.is_null() {
        return Vec::new();
    }
    let e = ex();
    let (Some(elem), Some(esize)) = (e.il2cpp_class_get_element_class, e.il2cpp_class_array_element_size) else {
        return Vec::new();
    };
    let ec = unsafe { elem(c) };
    if ec.is_null() {
        return Vec::new();
    }
    let stride = unsafe { esize(ec) };
    if stride <= 0 {
        return Vec::new();
    }
    let stride = stride as usize;
    let Some((len, base)) = array_parts(arr, stride) else { return Vec::new() };
    (0..len)
        .map(|i| unsafe {
            let p = base.add(i * stride);
            if stride == 4 {
                *(p as *const i32)
            } else {
                *(p.add(4) as *const i32) ^ *(p as *const i32)
            }
        })
        .collect()
}

/// A managed `System.String` as Rust text (empty on any problem).
pub fn string_to_rust(s: Obj) -> String {
    let a = api();
    let (Some(chars), Some(len)) = (a.il2cpp_string_chars, a.il2cpp_string_length) else { return String::new() };
    if s.is_null() || !readable(s, 0x14) {
        return String::new();
    }
    let n = unsafe { len(s) };
    if !(0..=4096).contains(&n) {
        return String::new();
    }
    let p = unsafe { chars(s) };
    if p.is_null() || !readable(p as *const c_void, n as usize * 2) {
        return String::new();
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n as usize) })
}
