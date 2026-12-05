//! Preset files: one readable JSON file per preset in
//! `hachimi/parentauditor/presets/`. The built-in presets are written
//! there on first run so people can copy and edit them by hand.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use crate::scoring::{builtin_presets, Preset};

pub struct Store {
    pub presets: Vec<Preset>,
    pub active: usize,
    loaded: bool,
}

static STORE: Mutex<Store> = Mutex::new(Store { presets: Vec::new(), active: 0, loaded: false });

fn dir() -> Option<PathBuf> {
    crate::api::base_dir().map(|d| d.join("parentauditor").join("presets"))
}

pub fn file_name(name: &str) -> String {
    crate::proto::preset_file_name(name)
}

fn load_all() -> Vec<Preset> {
    let Some(d) = dir() else { return builtin_presets() };
    let _ = std::fs::create_dir_all(&d);
    let mut out: Vec<Preset> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&d) {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| {
                serde_json::from_str::<Preset>(&s).map_err(|e| e.to_string())
            }) {
                Ok(pr) => out.push(pr),
                Err(e) => crate::warn!("presets: skipping {}: {e}", p.display()),
            }
        }
    }
    if out.is_empty() {
        out = builtin_presets();
        for p in &out {
            save_file(p);
        }
    } else {
        // Presets added in later versions reach existing installs once
        // (deleting one afterwards sticks). Nothing of the user's is removed.
        for (name, marker) in [("Default", ".default-added"), ("Loopa", ".loopa-added"), ("Casual", ".casual-added")] {
            let marker = d.join(marker);
            if marker.exists() {
                continue;
            }
            if !out.iter().any(|p| p.name == name) {
                if let Some(b) = builtin_presets().into_iter().find(|p| p.name == name) {
                    save_file(&b);
                    out.push(b);
                }
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.26 (J): Default grades by points: 30/60/100, Great 120.
        let marker = d.join(".default-points-30-60-100");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| p.name == "Default") {
                p.grade_by_percent = false;
                for (g, b) in p.grades.iter_mut().zip([30.0, 60.0, 100.0]) {
                    g.below = b;
                }
                if let Some(t) = p.top_grades.first_mut() {
                    t.at_least = 120.0;
                }
                save_file(p);
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.24 (J): that penalty is 60, not 100.
        let marker = d.join(".white-penalty-60");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| matches!(p.name.as_str(), "Default" | "Loopa" | "Casual")) {
                let mut changed = false;
                for c in p.skill_whites.caps.iter_mut().filter(|c| c.if_fewer_than == 1 && c.penalty == 100.0) {
                    c.penalty = 60.0;
                    changed = true;
                }
                if changed {
                    save_file(p);
                }
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.23 (J): "no white skill sparks" also costs 100 points.
        let marker = d.join(".white-penalty");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| matches!(p.name.as_str(), "Default" | "Loopa" | "Casual")) {
                let mut changed = false;
                for c in p.skill_whites.caps.iter_mut().filter(|c| c.if_fewer_than == 1 && c.penalty == 0.0) {
                    c.penalty = 60.0;
                    changed = true;
                }
                if changed {
                    save_file(p);
                }
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.21 (J): in Global a favourite icon IS the transfer lock, so
        // locked veterans are graded too.
        let marker = d.join(".locked-graded");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| matches!(p.name.as_str(), "Default" | "Loopa" | "Casual") && p.never_flag_locked) {
                p.never_flag_locked = false;
                save_file(p);
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.20 (J): with % grading, Great means the top 10% (was 55 points).
        let marker = d.join(".great-percent");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| matches!(p.name.as_str(), "Default" | "Loopa" | "Casual") && p.grade_by_percent) {
                let mut changed = false;
                for t in p.top_grades.iter_mut().filter(|t| t.at_least == 55.0) {
                    t.at_least = 10.0;
                    changed = true;
                }
                if changed {
                    save_file(p);
                }
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.19 (J): favourites are graded like everyone else.
        let marker = d.join(".fav-graded");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| matches!(p.name.as_str(), "Default" | "Loopa" | "Casual") && p.never_flag_favorited) {
                p.never_flag_favorited = false;
                save_file(p);
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.16: Default's Generic group feeds the style groups' combos.
        let marker = d.join(".generic-shared");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| matches!(p.name.as_str(), "Default" | "Loopa" | "Casual")) {
                let mut changed = false;
                for g in p.white_groups.iter_mut().filter(|g| g.name == "Generic" && !g.shared) {
                    g.shared = true;
                    changed = true;
                }
                if changed {
                    save_file(p);
                }
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.13: a "Great" top grade on Default (J's request).
        let marker = d.join(".great-added");
        if !marker.exists() {
            for p in out.iter_mut().filter(|p| p.name == "Default" && p.top_grades.is_empty()) {
                p.top_grades.push(crate::scoring::TopGrade {
                    name: "Great".into(),
                    at_least: 55.0,
                    color: [60, 200, 110, 240],
                    icon: "star".into(),
                });
                save_file(p);
            }
            let _ = std::fs::write(&marker, "");
        }
        // 0.5.8: the Default preset grades by % of the roster (its point
        // limits flagged almost nothing). Update an untouched 0.5.6 copy.
        let marker = d.join(".default-percent");
        if !marker.exists() {
            let old: Vec<f32> = crate::scoring::default_grades().iter().map(|g| g.below).collect();
            for p in out.iter_mut().filter(|p| p.name == "Default" && !p.grade_by_percent) {
                if p.grades.iter().map(|g| g.below).collect::<Vec<_>>() == old {
                    p.grade_by_percent = true;
                    p.grades = crate::scoring::percent_grades();
                    save_file(p);
                }
            }
            let _ = std::fs::write(&marker, "");
        }
    }
    out
}

pub fn save_file(p: &Preset) {
    let Some(d) = dir() else { return };
    let _ = std::fs::create_dir_all(&d);
    if let Ok(s) = serde_json::to_string_pretty(p) {
        if let Err(e) = std::fs::write(d.join(file_name(&p.name)), s) {
            crate::warn!("presets: could not save {}: {e}", p.name);
        }
    }
}

fn remove_file(name: &str) {
    if let Some(d) = dir() {
        let _ = std::fs::remove_file(d.join(file_name(name)));
    }
}

pub fn get() -> MutexGuard<'static, Store> {
    let mut s = STORE.lock().unwrap_or_else(|e| e.into_inner());
    if !s.loaded {
        s.presets = load_all();
        let want = crate::config::get().active_preset.clone();
        s.active = s.presets.iter().position(|p| p.name == want).unwrap_or(0);
        s.loaded = true;
    }
    s
}

/// Re-read the preset files and the active choice from settings (after the
/// pop-out panel or a hand edit changed them).
pub fn reload() {
    let mut s = STORE.lock().unwrap_or_else(|e| e.into_inner());
    s.loaded = false;
    drop(s);
    drop(get());
}

pub fn dir_path() -> Option<PathBuf> {
    dir()
}

/// Non-blocking copy of the active preset, for the game hook.
pub fn try_active() -> Option<Preset> {
    let s = STORE.try_lock().ok()?;
    if !s.loaded {
        return None;
    }
    s.presets.get(s.active).cloned()
}

impl Store {
    pub fn active(&self) -> Preset {
        self.presets.get(self.active).cloned().unwrap_or_default()
    }

    pub fn set_active(&mut self, i: usize) {
        if i < self.presets.len() {
            self.active = i;
            let mut c = crate::config::get();
            c.active_preset = self.presets[i].name.clone();
            crate::config::save(&c);
        }
    }

    /// Replace the active preset (after an edit) and save it.
    pub fn update_active(&mut self, p: Preset) {
        if let Some(slot) = self.presets.get_mut(self.active) {
            let old_name = slot.name.clone();
            *slot = p.clone();
            if old_name != p.name {
                remove_file(&old_name);
                let mut c = crate::config::get();
                c.active_preset = p.name.clone();
                crate::config::save(&c);
            }
            save_file(&p);
        }
    }

    /// Add (or replace a same-named) preset and make it active.
    pub fn add(&mut self, p: Preset) {
        save_file(&p);
        let i = match self.presets.iter().position(|x| x.name == p.name) {
            Some(i) => {
                self.presets[i] = p;
                i
            }
            None => {
                self.presets.push(p);
                self.presets.len() - 1
            }
        };
        self.set_active(i);
    }

    pub fn delete_active(&mut self) {
        if self.presets.len() <= 1 {
            return;
        }
        let p = self.presets.remove(self.active);
        remove_file(&p.name);
        self.set_active(0);
    }

    pub fn restore_builtins(&mut self) {
        for p in builtin_presets() {
            save_file(&p);
            match self.presets.iter().position(|x| x.name == p.name) {
                Some(i) => self.presets[i] = p,
                None => self.presets.push(p),
            }
        }
    }
}
