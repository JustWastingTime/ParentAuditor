//! Thin binding over Hachimi-Edge's v3 plugin API (`hachimi_get_api`).
//!
//! Every function is looked up by name. Anything Edge does not export comes
//! back `None`, and the feature that needs it switches itself off instead of
//! calling a null pointer.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::OnceLock;

pub type GetApiFn = extern "C" fn(name: *const c_char) -> *mut c_void;
pub type UiCallback = extern "C" fn(ui: *mut c_void, userdata: *mut c_void);

macro_rules! api_table {
    ($( $name:ident : fn($($arg:ty),*) $(-> $ret:ty)? ; )*) => {
        #[allow(non_snake_case, dead_code)]
        pub struct Api {
            $( pub $name: Option<unsafe extern "C" fn($($arg),*) $(-> $ret)?>, )*
        }
        impl Api {
            fn load(get: GetApiFn) -> Self {
                Api {
                    $( $name: {
                        let p = get(concat!(stringify!($name), "\0").as_ptr() as *const c_char);
                        if p.is_null() { None } else { Some(unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p) }) }
                    }, )*
                }
            }
        }
    };
}

api_table! {
    hachimi_instance: fn() -> *const c_void;
    hachimi_get_interceptor: fn(*const c_void) -> *const c_void;
    interceptor_hook: fn(*const c_void, *mut c_void, *mut c_void) -> *mut c_void;
    interceptor_unhook: fn(*const c_void, *mut c_void) -> *mut c_void;
    il2cpp_resolve_symbol: fn(*const c_char) -> *mut c_void;
    il2cpp_get_assembly_image: fn(*const c_char) -> *const c_void;
    il2cpp_get_class: fn(*const c_void, *const c_char, *const c_char) -> *mut c_void;
    il2cpp_get_method: fn(*mut c_void, *const c_char, i32) -> *const c_void;
    il2cpp_get_method_overload: fn(*mut c_void, *const c_char, *const i32, usize) -> *const c_void;
    il2cpp_find_nested_class: fn(*mut c_void, *const c_char) -> *mut c_void;
    il2cpp_class_get_methods: fn(*mut c_void, *mut *mut c_void) -> *const c_void;
    il2cpp_get_field_from_name: fn(*mut c_void, *const c_char) -> *mut c_void;
    il2cpp_get_field_value: fn(*mut c_void, *mut c_void, *mut c_void);
    il2cpp_string_new: fn(*const c_char) -> *mut c_void;
    il2cpp_string_chars: fn(*mut c_void) -> *mut u16;
    il2cpp_string_length: fn(*mut c_void) -> i32;
    il2cpp_object_new: fn(*const c_void) -> *mut c_void;
    il2cpp_runtime_object_init: fn(*mut c_void);
    il2cpp_get_main_thread: fn() -> *mut c_void;
    il2cpp_schedule_on_thread: fn(*mut c_void, unsafe extern "C" fn());
    il2cpp_get_singleton_like_instance: fn(*mut c_void) -> *mut c_void;
    log: fn(i32, *const c_char, *const c_char);
    hachimi_register_on_game_initialized: fn(Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void) -> bool;
    hachimi_register_present_callback: fn(Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>, *mut c_void) -> bool;
    hachimi_get_base_dir: fn() -> *const c_char;
    hachimi_get_data_path: fn() -> *const c_char;
    gui_register_menu_section: fn(Option<UiCallback>, *mut c_void) -> bool;
    gui_show_notification: fn(*const c_char) -> bool;
    gui_ui_heading: fn(*mut c_void, *const c_char) -> bool;
    gui_ui_label: fn(*mut c_void, *const c_char) -> bool;
    gui_ui_small: fn(*mut c_void, *const c_char) -> bool;
    gui_ui_separator: fn(*mut c_void) -> bool;
    gui_ui_button: fn(*mut c_void, *const c_char) -> bool;
    gui_ui_small_button: fn(*mut c_void, *const c_char) -> bool;
    gui_ui_checkbox: fn(*mut c_void, *const c_char, *mut bool) -> bool;
    gui_ui_slider_f32: fn(*mut c_void, *const c_char, *mut f32, f32, f32) -> bool;
    gui_ui_slider_i32: fn(*mut c_void, *const c_char, *mut i32, i32, i32) -> bool;
    gui_ui_text_edit_singleline: fn(*mut c_void, *mut c_char, usize) -> bool;
    gui_ui_horizontal: fn(*mut c_void, Option<UiCallback>, *mut c_void) -> bool;
    gui_ui_horizontal_wrapped: fn(*mut c_void, Option<UiCallback>, *mut c_void) -> bool;
    gui_ui_colored_label: fn(*mut c_void, u8, u8, u8, u8, *const c_char) -> bool;
    gui_ui_collapsing_header: fn(*mut c_void, *const c_char, *const c_char, bool, Option<UiCallback>, *mut c_void) -> bool;
    gui_ui_scroll_area: fn(*mut c_void, *const c_char, bool, bool, f32, f32, Option<UiCallback>, *mut c_void) -> bool;
    gui_ui_tabs: fn(*mut c_void, *const c_char, *mut i32, *const *const c_char, usize, Option<UiCallback>, *mut c_void) -> bool;
    gui_new_window_id: fn() -> i32;
    gui_show_window: fn(i32, *const c_char, Option<UiCallback>, Option<UiCallback>, *mut c_void) -> bool;
    gui_close_window: fn(i32);
}

static API: OnceLock<Api> = OnceLock::new();

pub fn init(get: GetApiFn) {
    let _ = API.set(Api::load(get));
}

pub fn api() -> &'static Api {
    API.get().expect("api not initialised")
}

pub fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

pub fn log(level: i32, msg: &str) {
    if let Some(f) = API.get().and_then(|a| a.log) {
        let target = cstr("parentauditor");
        let m = cstr(msg);
        unsafe { f(level, target.as_ptr(), m.as_ptr()) };
    }
    own_log(msg);
}

/// Our own log file, `hachimi/parentauditor.log`, flushed line by line so
/// the last line written before a crash survives it. Trimmed when it grows.
fn own_log(msg: &str) {
    use std::io::Write;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_g) = LOCK.try_lock() else { return };
    if API.get().is_none() {
        return;
    }
    let Some(dir) = base_dir() else { return };
    let path = dir.join("parentauditor.log");
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, dir.join("parentauditor.old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let _ = writeln!(f, "[{}.{:03}] {msg}", t / 1000, t % 1000);
        let _ = f.flush();
    }
}

#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::api::log(3, &format!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::api::log(2, &format!($($t)*)) } }
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::api::log(1, &format!($($t)*)) } }

pub fn notify(msg: &str) {
    if let Some(f) = api().gui_show_notification {
        let m = cstr(msg);
        unsafe { f(m.as_ptr()) };
    }
}

pub fn base_dir() -> Option<std::path::PathBuf> {
    let f = api().hachimi_get_base_dir?;
    let p = unsafe { f() };
    if p.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned().into())
}

/// The game's persistent data folder (holds `master/master.mdb`).
pub fn data_path() -> Option<std::path::PathBuf> {
    let f = api().hachimi_get_data_path?;
    let p = unsafe { f() };
    if p.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned().into())
}

/// Resolve a raw il2cpp export (`il2cpp_runtime_invoke`, ...).
pub fn sym(name: &str) -> Option<*mut c_void> {
    let f = api().il2cpp_resolve_symbol?;
    let n = cstr(name);
    let p = unsafe { f(n.as_ptr()) };
    (!p.is_null()).then_some(p)
}

/// Run `f` on the Unity main thread. Game objects may only be read there.
pub fn run_on_main(f: unsafe extern "C" fn()) -> bool {
    let a = api();
    let (Some(main), Some(sched)) = (a.il2cpp_get_main_thread, a.il2cpp_schedule_on_thread) else {
        return false;
    };
    let t = unsafe { main() };
    if t.is_null() {
        return false;
    }
    unsafe { sched(t, f) };
    true
}
