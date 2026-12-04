//! Talking to the pop-out panel through plain files (see `proto`).
//!
//! * `poll()` runs on the main thread inside a scan tick, at most once a
//!   second: a few file timestamps are compared, nothing heavy.
//! * A background writer thread publishes `panel/state.json` when the roster
//!   or the hook status changed. It never touches game objects.
//! * Launching the panel starts a separate program, so the panel can never
//!   freeze or crash the game.

use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use crate::proto::{HookCandidate, HookState, Launch, PanelState, ALIVE_FILE, LAUNCH_FILE, PANEL_DIR, RESCAN_FILE, STATE_FILE};
use crate::{config, hook, presets, scan};

pub fn plugin_dir() -> Option<PathBuf> {
    crate::api::base_dir().map(|d| d.join("parentauditor"))
}

/// One-time carry-over from the old "uma_parent_audit" names: copies the
/// settings file and the presets if the new ones don't exist yet. Old files
/// are left where they are.
pub fn migrate_old_names() {
    let Some(base) = crate::api::base_dir() else { return };
    let old_cfg = base.join("uma_parent_audit.json");
    let new_cfg = base.join("parentauditor.json");
    if old_cfg.exists() && !new_cfg.exists() {
        match std::fs::copy(&old_cfg, &new_cfg) {
            Ok(_) => crate::info!("migrate: copied settings from uma_parent_audit.json"),
            Err(e) => crate::warn!("migrate: could not copy settings: {e}"),
        }
    }
    let old_p = base.join("uma_parent_audit").join("presets");
    let new_p = base.join("parentauditor").join("presets");
    if old_p.is_dir() && !new_p.exists() {
        let _ = std::fs::create_dir_all(&new_p);
        let mut n = 0;
        if let Ok(rd) = std::fs::read_dir(&old_p) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_file() {
                    if let Some(name) = p.file_name() {
                        if std::fs::copy(&p, new_p.join(name)).is_ok() {
                            n += 1;
                        }
                    }
                }
            }
        }
        crate::info!("migrate: copied {n} preset file(s) from uma_parent_audit/presets");
    }
}

fn panel_dir() -> Option<PathBuf> {
    plugin_dir().map(|d| d.join(PANEL_DIR))
}

// ------------------------------------------------------------------ watching

struct Watch {
    last: Option<Instant>,
    presets_sig: Option<(u64, usize)>,
    config_sig: Option<u64>,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { last: None, presets_sig: None, config_sig: None });

fn mtime(p: &std::path::Path) -> u64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn presets_sig() -> (u64, usize) {
    let Some(d) = presets::dir_path() else { return (0, 0) };
    let mut newest = mtime(&d);
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(&d) {
        for e in rd.flatten() {
            n += 1;
            newest = newest.max(mtime(&e.path()));
        }
    }
    (newest, n)
}

/// Pick up changes made by the panel (or by hand). Main thread, cheap.
pub fn poll() {
    let Ok(mut w) = WATCH.try_lock() else { return };
    if w.last.map(|t| t.elapsed() < Duration::from_secs(1)).unwrap_or(false) {
        return;
    }
    w.last = Some(Instant::now());

    let csig = config::path().map(|p| mtime(&p)).unwrap_or(0);
    let psig = presets_sig();
    let first = w.config_sig.is_none();
    let config_changed = w.config_sig.is_some_and(|c| c != csig);
    let presets_changed = w.presets_sig.is_some_and(|p| p != psig);
    w.config_sig = Some(csig);
    w.presets_sig = Some(psig);
    drop(w);

    if !first && config_changed {
        crate::info!("files: settings changed on disk; reloading");
        config::reload();
        let c = config::get().clone();
        let has_hook = !hook::status().installed.is_empty();
        hook::ACTIVE.store(c.badges_enabled && has_hook, Ordering::Relaxed);
    }
    if !first && (presets_changed || config_changed) {
        crate::info!("files: presets changed on disk; reloading");
        presets::reload();
        scan::mark_dirty();
    }

    check_pending();

    if let Some(req) = panel_dir().map(|d| d.join(RESCAN_FILE)) {
        if req.exists() {
            let _ = std::fs::remove_file(&req);
            crate::info!("files: re-scan requested by the panel");
            scan::force_rescan();
        }
    }
}

// ------------------------------------------------------------------ state writer

static ROSTER_CHANGED: AtomicBool = AtomicBool::new(true);
static STOP: AtomicBool = AtomicBool::new(false);

/// Pause the state writer (game closing).
pub fn stop() {
    STOP.store(true, Ordering::Relaxed);
}

pub fn resume() {
    STOP.store(false, Ordering::Relaxed);
}

pub fn roster_changed() {
    ROSTER_CHANGED.store(true, Ordering::Relaxed);
}

fn hook_state() -> HookState {
    let st = hook::status();
    HookState {
        installed: st.installed.clone(),
        message: st.message.clone(),
        badges_drawn: hook::badges_drawn(),
        active: hook::ACTIVE.load(Ordering::Relaxed),
        discovering: hook::discovery_pending(),
        candidates: st.candidates.iter().take(60).map(|c| HookCandidate { key: c.key.clone(), rank: c.rank }).collect(),
    }
}

/// Start the background thread that keeps `panel/state.json` current.
pub fn start_writer() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("parentauditor-state".into()).spawn(|| {
        let mut last_serial = u64::MAX;
        let mut last_status = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            if STOP.load(Ordering::Relaxed) {
                continue;
            }
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let snap = scan::snapshot();
                let hook = hook_state();
                let status_key = format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}",
                    hook.discovering,
                    snap.total,
                    snap.read,
                    snap.logged_in,
                    scan::busy(),
                    hook.badges_drawn,
                    hook.message,
                    hook.installed.len()
                );
                let roster_dirty = ROSTER_CHANGED.swap(false, Ordering::Relaxed);
                if snap.serial == last_serial && status_key == last_status && !roster_dirty {
                    return;
                }
                last_serial = snap.serial;
                last_status = status_key;
                let state = PanelState {
                    plugin_version: env!("CARGO_PKG_VERSION").into(),
                    data_path: crate::api::data_path().map(|p| p.display().to_string()).unwrap_or_default(),
                    logged_in: snap.logged_in,
                    total: snap.total,
                    read: snap.read,
                    scanning: scan::busy(),
                    hook,
                    roster: snap.roster.clone(),
                    written_at: SystemTime::now()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                };
                write_state(&state);
            }));
            if r.is_err() {
                std::thread::sleep(Duration::from_secs(10));
            }
        }
    });
}

fn write_state(s: &PanelState) {
    let Some(d) = panel_dir() else { return };
    let _ = std::fs::create_dir_all(&d);
    let Ok(json) = serde_json::to_vec(s) else { return };
    let tmp = d.join("state.json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        // Replace in one step so the panel never reads half a file.
        let _ = std::fs::rename(&tmp, d.join(STATE_FILE));
    }
}

// ------------------------------------------------------------------ launching

static CHILD: Mutex<Option<Child>> = Mutex::new(None);

/// Where the panel program is: next to this DLL, else in our data folder.
fn panel_exe() -> Option<PathBuf> {
    let name = "parentauditor_panel.exe";
    let mut tries = Vec::new();
    if let Some(p) = own_dll_dir() {
        tries.push(p.join(name));
    }
    if let Some(d) = plugin_dir() {
        tries.push(d.join(name));
    }
    if let Some(d) = crate::api::base_dir() {
        tries.push(d.join(name));
    }
    tries.into_iter().find(|p| p.exists())
}

#[cfg(windows)]
fn own_dll_dir() -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleExW(flags: u32, addr: *const c_void, out: *mut *mut c_void) -> i32;
        fn GetModuleFileNameW(m: *mut c_void, buf: *mut u16, len: u32) -> u32;
    }
    const FROM_ADDRESS: u32 = 0x4;
    const UNCHANGED_REFCOUNT: u32 = 0x2;
    let mut h: *mut c_void = std::ptr::null_mut();
    let ok = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, own_dll_dir as *const c_void, &mut h) };
    if ok == 0 {
        return None;
    }
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let p = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    p.parent().map(|d| d.to_path_buf())
}

#[cfg(not(windows))]
fn own_dll_dir() -> Option<PathBuf> {
    None
}

pub fn panel_available() -> bool {
    panel_exe().is_some()
}

pub fn panel_running() -> bool {
    {
        let mut c = CHILD.lock().unwrap_or_else(|e| e.into_inner());
        match c.as_mut().map(|ch| ch.try_wait()) {
            Some(Ok(None)) => return true,
            Some(_) => *c = None,
            None => {}
        }
    }
    heartbeat_fresh()
}

/// The panel touches `panel.alive` every 2 s (it may not be our child).
fn heartbeat_fresh() -> bool {
    let Some(p) = panel_dir().map(|d| d.join(ALIVE_FILE)) else { return false };
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let m = mtime(&p);
    m != 0 && now.saturating_sub(m) < 6000
}

/// A detached start waiting for the panel's first heartbeat.
static PENDING: Mutex<Option<Instant>> = Mutex::new(None);

/// Called from `poll`: if the detached start didn't work, start it directly.
fn check_pending() {
    let Ok(mut p) = PENDING.try_lock() else { return };
    let Some(t) = *p else { return };
    if heartbeat_fresh() {
        *p = None;
        crate::info!("panel: running (started through Explorer)");
    } else if t.elapsed() > Duration::from_secs(6) {
        *p = None;
        crate::warn!("panel: no sign of the panel after starting it through Explorer; starting it directly");
        let _ = spawn_direct();
    }
}

/// Start the pop-out panel (once). Returns a message for the UI on failure.
///
/// It is started through Explorer so it isn't a child of the game: Steam's
/// and Discord's overlays follow the game's child processes. If that
/// doesn't bring it up within a few seconds, it is started directly.
pub fn open_panel() -> Result<(), String> {
    if panel_running() || PENDING.lock().map(|p| p.is_some()).unwrap_or(false) {
        return Ok(());
    }
    let exe = panel_exe().ok_or("parentauditor_panel.exe not found next to the plugin DLL.")?;
    let dir = plugin_dir().ok_or("Hachimi folder unknown.")?;
    let pdir = dir.join(PANEL_DIR);
    let _ = std::fs::create_dir_all(&pdir);
    start_writer();
    roster_changed();
    let launch = Launch {
        dir: dir.display().to_string(),
        config: config::path().map(|p| p.display().to_string()).unwrap_or_default(),
        data: crate::api::data_path().map(|p| p.display().to_string()).unwrap_or_default(),
        parent: std::process::id(),
    };
    let wrote = serde_json::to_vec(&launch).ok().map(|j| std::fs::write(pdir.join(LAUNCH_FILE), j).is_ok()).unwrap_or(false);
    if cfg!(windows) && wrote {
        let mut cmd = std::process::Command::new("explorer.exe");
        cmd.arg(&exe);
        clean_env(&mut cmd);
        match cmd.spawn() {
            Ok(_) => {
                crate::info!("panel: starting {} through Explorer", exe.display());
                *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                return Ok(());
            }
            Err(e) => crate::warn!("panel: Explorer start failed ({e}); starting directly"),
        }
    }
    spawn_direct()
}

fn clean_env(cmd: &mut std::process::Command) {
    // Keep game overlays out of the panel: Steam's overlay follows the game's
    // Steam variables into child processes. The panel is not a game.
    for k in [
        "SteamGameId",
        "SteamAppId",
        "SteamOverlayGameId",
        "SteamClientLaunch",
        "SteamEnv",
        "SteamPath",
        "SteamAppUser",
        "ENABLE_VK_LAYER_VALVE_steam_overlay_1",
        "ENABLE_VK_LAYER_VALVE_steam_fossilize_1",
    ] {
        cmd.env_remove(k);
    }
    cmd.env("SteamNoOverlayUIDrawing", "1");
}

fn spawn_direct() -> Result<(), String> {
    let exe = panel_exe().ok_or("parentauditor_panel.exe not found next to the plugin DLL.")?;
    let dir = plugin_dir().ok_or("Hachimi folder unknown.")?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("--dir").arg(&dir);
    if let Some(cfg) = config::path() {
        cmd.arg("--config").arg(cfg);
    }
    if let Some(dp) = crate::api::data_path() {
        cmd.arg("--data").arg(dp);
    }
    cmd.arg("--parent").arg(std::process::id().to_string());
    clean_env(&mut cmd);
    match cmd.spawn() {
        Ok(ch) => {
            crate::info!("panel: started {}", exe.display());
            *CHILD.lock().unwrap_or_else(|e| e.into_inner()) = Some(ch);
            Ok(())
        }
        Err(e) => {
            crate::warn!("panel: could not start {}: {e}", exe.display());
            Err(format!("Couldn't start the panel: {e}"))
        }
    }
}
