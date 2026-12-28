//! Settings, stored as JSON next to Hachimi's own config.

use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Master switch. Off = no hooks are installed at the next game start, and
    /// any installed hook stops doing anything immediately.
    pub badges_enabled: bool,
    /// Hook targets as "Namespace.Class::Method/argc". Empty = pick the best
    /// match automatically at startup.
    pub hook_targets: Vec<String>,
    /// Badge placement inside the icon, as anchor fractions
    /// [min_x, min_y, max_x, max_y] (0,0 = bottom-left).
    pub badge_anchor: [f32; 4],
    /// Screens that get badges: an icon gets one only if it sits inside one
    /// of these UI classes. "*" = every screen.
    pub badge_screens: Vec<String>,
    /// Name of the preset in use (files live in `parentauditor/presets/`).
    pub active_preset: String,
    /// The panel's Results tab shows the Tachyon's Lab picks. Only the panel
    /// uses it; kept here so saving the settings doesn't drop it.
    pub lab_mode: bool,
    /// Tachyon's Lab picks get a flask in the game, over their audit badge.
    pub lab_badges: bool,
    /// Save each uma portrait the game shows, once, for the panel's grid.
    pub save_portraits: bool,
    /// Keep the panel window above the game.
    pub panel_on_top: bool,
}

/// Lower-left corner of the icon (0.5.12+: a bit bigger and lower).
pub const DEFAULT_ANCHOR: [f32; 4] = [0.0, 0.09, 0.40, 0.39];
/// Earlier defaults, moved to the new one if the user never changed them.
const OLD_ANCHORS: [[f32; 4]; 2] = [[0.70, 0.30, 0.98, 0.58], [0.02, 0.19, 0.34, 0.44]];

impl Default for Config {
    fn default() -> Self {
        Config {
            badges_enabled: true,
            hook_targets: Vec::new(),
            badge_anchor: DEFAULT_ANCHOR,
            badge_screens: default_screens(),
            active_preset: crate::scoring::Preset::default().name,
            lab_mode: false,
            lab_badges: true,
            save_portraits: true,
            panel_on_top: true,
        }
    }
}

pub fn path() -> Option<std::path::PathBuf> {
    crate::api::base_dir().map(|d| d.join("parentauditor.json"))
}

static CONFIG: OnceLock<Mutex<Config>> = OnceLock::new();

pub fn get() -> std::sync::MutexGuard<'static, Config> {
    CONFIG
        .get_or_init(|| Mutex::new(load()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Non-blocking variant for code running inside a game hook.
pub fn try_get() -> Option<std::sync::MutexGuard<'static, Config>> {
    match CONFIG.get_or_init(|| Mutex::new(load())).try_lock() {
        Ok(g) => Some(g),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

fn load() -> Config {
    let Some(p) = path() else { return Config::default() };
    match std::fs::read_to_string(&p) {
        Ok(s) => {
            let mut c: Config = serde_json::from_str(&s).unwrap_or_else(|e| {
                crate::warn!("config: {} is invalid ({e}); using defaults", p.display());
                Config::default()
            });
            if OLD_ANCHORS.contains(&c.badge_anchor) {
                // Untouched old default: move to the new corner.
                c.badge_anchor = DEFAULT_ANCHOR;
                save(&c);
            }
            c
        }
        Err(_) => {
            let c = Config::default();
            save(&c);
            c
        }
    }
}

pub fn save(c: &Config) {
    let Some(p) = path() else { return };
    match serde_json::to_string_pretty(c) {
        Ok(s) => {
            if let Err(e) = std::fs::write(&p, s) {
                crate::warn!("config: could not write {}: {e}", p.display());
            }
        }
        Err(e) => crate::warn!("config: serialise failed: {e}"),
    }
}

/// Re-read the settings file (after the pop-out panel changed it).
pub fn reload() {
    let c = load();
    *get() = c;
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

static GENERATION: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Changes every time settings are reloaded (for caches that depend on them).
pub fn generation() -> usize {
    GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

/// Veteran list and Transfer list.
pub fn default_screens() -> Vec<String> {
    vec!["Gallop.TrainedCharaListView".into(), "Gallop.TransferEventDetail".into()]
}
