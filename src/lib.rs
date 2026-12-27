//! ParentAuditor: a Hachimi-Edge plugin that scores your veteran umas as
//! parents and marks the weak ones in the Veteran Roster.

pub mod api;
pub mod catalog_db;
pub mod portrait_png;
pub mod proto;
pub mod scoring;

pub mod clip;
#[cfg(not(test))]
mod config;
#[cfg(not(test))]
mod files;
#[cfg(not(test))]
mod hook;
#[cfg(not(test))]
mod il2cpp;
#[cfg(not(test))]
mod master;
#[cfg(not(test))]
mod perf;
#[cfg(not(test))]
mod portraits;
#[cfg(not(test))]
mod presets;
#[cfg(not(test))]
mod roster;
#[cfg(not(test))]
mod scan;
#[cfg(not(test))]
mod ui;
#[cfg(not(test))]
mod unity;

/// One-time setup on the main thread: load settings and install the badge
/// hook. Runs from the game-initialised callback, or from the first roster
/// scan if that callback never fired. Fails closed: on any problem, badges
/// stay off.
#[cfg(not(test))]
pub(crate) fn ensure_started() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let r = std::panic::catch_unwind(|| {
            drop(config::get());
            // Ask Hachimi for the game data folder here, on the main thread,
            // so later calls from background threads only read its cache.
            let _ = api::data_path();
            drop(presets::get());
            // Hook discovery runs in small steps during the scan ticks.
            hook::request_install();
            portraits::start();
        });
        if r.is_err() {
            error!("startup panicked; badges are off for this session");
        }
    });
}

#[cfg(not(test))]
unsafe extern "C" fn on_game_initialized(_ud: *mut std::ffi::c_void) {
    info!("init: game initialised");
}

/// Entry point Hachimi-Edge looks for (plugin API v3).
#[cfg(not(test))]
#[no_mangle]
pub extern "C" fn hachimi_init_v3(get_api: api::GetApiFn, version: i32) -> i32 {
    const OK: i32 = 1;
    const ERR: i32 = 0;
    if version < 3 {
        return ERR;
    }
    let r = std::panic::catch_unwind(|| {
        api::init(get_api);
        let a = api::api();
        info!("ParentAuditor {} loading", env!("CARGO_PKG_VERSION"));
        files::migrate_old_names();
        if let Some(reg) = a.gui_register_menu_section {
            unsafe { reg(Some(ui::menu_section), std::ptr::null_mut()) };
        }
        if let Some(reg) = a.hachimi_register_on_game_initialized {
            unsafe { reg(Some(on_game_initialized), std::ptr::null_mut()) };
        }
        // Background scanning is driven by Hachimi's per-frame callback. Without
        // it (older Hachimi), it runs while the ParentAuditor menu is open.
        if scan::register() {
            info!("init: background scan registered");
        } else {
            warn!("init: no per-frame callback; scanning only while the menu is open");
        }
    });
    if r.is_ok() { OK } else { ERR }
}
