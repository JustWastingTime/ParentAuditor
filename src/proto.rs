//! Files shared between the plugin (inside the game) and the pop-out panel
//! (its own process). All live in `hachimi/parentauditor/`:
//!
//! * `presets/*.json`  - presets (both sides read and write)
//! * `../parentauditor.json` - settings (both sides read and write)
//! * `panel/state.json` - written by the plugin: roster + status
//! * `panel/rescan.request` - created by the panel, consumed by the plugin

use serde::{Deserialize, Serialize};

use crate::scoring::Veteran;

pub const STATE_FILE: &str = "state.json";
pub const RESCAN_FILE: &str = "rescan.request";
pub const PANEL_DIR: &str = "panel";
/// Written by the plugin before it starts the panel detached (through
/// Explorer, so game overlays don't follow it): the panel's arguments.
pub const LAUNCH_FILE: &str = "launch.json";
/// Touched by the panel every 2 s while it runs.
pub const ALIVE_FILE: &str = "panel.alive";

#[derive(serde::Serialize, serde::Deserialize, Default, Debug, Clone)]
pub struct Launch {
    pub dir: String,
    pub config: String,
    pub data: String,
    pub parent: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HookCandidate {
    pub key: String,
    pub rank: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HookState {
    pub installed: Vec<String>,
    pub message: String,
    pub badges_drawn: u32,
    pub active: bool,
    pub discovering: bool,
    pub candidates: Vec<HookCandidate>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelState {
    pub plugin_version: String,
    /// The game's data folder (holds master/master.mdb).
    pub data_path: String,
    pub logged_in: bool,
    pub total: usize,
    pub read: usize,
    pub scanning: bool,
    pub hook: HookState,
    pub roster: Vec<Veteran>,
    /// Seconds since the Unix epoch when this file was written.
    pub written_at: u64,
}

/// File name a preset is saved under in `presets/`.
pub fn preset_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == ' ' { c } else { '_' })
        .collect();
    format!("{}.json", s.trim())
}
