//! The ParentAuditor window inside Hachimi's menu. Runs on the render thread,
//! so it never touches game objects directly: a roster scan is scheduled onto
//! the main thread and the result is copied back.

use std::ffi::{c_char, c_void};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::api::{api, cstr, UiCallback};
use crate::scoring::{
    self, grade_name, normalize, Cap, Catalog, Grade, Preset, Scope, Verdict, Veteran, WhiteGroup, BLUE_NAMES,
    PINK_CODES,
};
use crate::{clip, config, hook, master, presets};

// ------------------------------------------------------------------ closure plumbing

extern "C" fn tramp<F: FnMut(*mut c_void)>(ui: *mut c_void, ud: *mut c_void) {
    let f = unsafe { &mut *(ud as *mut F) };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ui)));
}

fn cb<F: FnMut(*mut c_void)>(f: &mut F) -> (Option<UiCallback>, *mut c_void) {
    (Some(tramp::<F> as UiCallback), f as *mut F as *mut c_void)
}

fn label(ui: *mut c_void, s: &str) {
    if let Some(f) = api().gui_ui_label {
        let c = cstr(s);
        unsafe { f(ui, c.as_ptr()) };
    }
}
fn small(ui: *mut c_void, s: &str) {
    if let Some(f) = api().gui_ui_small {
        let c = cstr(s);
        unsafe { f(ui, c.as_ptr()) };
    }
}
fn heading(ui: *mut c_void, s: &str) {
    if let Some(f) = api().gui_ui_heading {
        let c = cstr(s);
        unsafe { f(ui, c.as_ptr()) };
    }
}
fn colored(ui: *mut c_void, rgb: [u8; 3], s: &str) {
    if let Some(f) = api().gui_ui_colored_label {
        let c = cstr(s);
        unsafe { f(ui, rgb[0], rgb[1], rgb[2], 255, c.as_ptr()) };
    }
}
fn separator(ui: *mut c_void) {
    if let Some(f) = api().gui_ui_separator {
        unsafe { f(ui) };
    }
}
fn button(ui: *mut c_void, s: &str) -> bool {
    let Some(f) = api().gui_ui_button else { return false };
    let c = cstr(s);
    unsafe { f(ui, c.as_ptr()) }
}
fn small_button(ui: *mut c_void, s: &str) -> bool {
    let Some(f) = api().gui_ui_small_button else { return false };
    let c = cstr(s);
    unsafe { f(ui, c.as_ptr()) }
}
fn checkbox(ui: *mut c_void, s: &str, v: &mut bool) -> bool {
    let Some(f) = api().gui_ui_checkbox else { return false };
    let c = cstr(s);
    unsafe { f(ui, c.as_ptr(), v) }
}
fn slider(ui: *mut c_void, s: &str, v: &mut f32, lo: f32, hi: f32) -> bool {
    let Some(f) = api().gui_ui_slider_f32 else { return false };
    let c = cstr(s);
    unsafe { f(ui, c.as_ptr(), v, lo, hi) }
}
fn slider_u32(ui: *mut c_void, s: &str, v: &mut u32, lo: i32, hi: i32) -> bool {
    let Some(f) = api().gui_ui_slider_i32 else { return false };
    let c = cstr(s);
    let mut x = *v as i32;
    let changed = unsafe { f(ui, c.as_ptr(), &mut x, lo, hi) };
    *v = x.max(0) as u32;
    changed
}
fn text_edit(ui: *mut c_void, buf: &mut [u8]) -> bool {
    let Some(f) = api().gui_ui_text_edit_singleline else { return false };
    unsafe { f(ui, buf.as_mut_ptr() as *mut c_char, buf.len()) }
}
fn horizontal<F: FnMut(*mut c_void)>(ui: *mut c_void, mut f: F) {
    if let Some(h) = api().gui_ui_horizontal_wrapped.or(api().gui_ui_horizontal) {
        let (c, d) = cb(&mut f);
        unsafe { h(ui, c, d) };
    } else {
        f(ui);
    }
}
fn collapsing<F: FnMut(*mut c_void)>(ui: *mut c_void, id: &str, title: &str, open: bool, mut f: F) {
    if let Some(h) = api().gui_ui_collapsing_header {
        let (i, t) = (cstr(id), cstr(title));
        let (c, d) = cb(&mut f);
        unsafe { h(ui, i.as_ptr(), t.as_ptr(), open, c, d) };
    } else {
        f(ui);
    }
}
fn scroll<F: FnMut(*mut c_void)>(ui: *mut c_void, id: &str, max_h: f32, mut f: F) {
    if let Some(h) = api().gui_ui_scroll_area {
        let i = cstr(id);
        let (c, d) = cb(&mut f);
        // Edge rejects a non-finite width, so give a large finite one.
        if !unsafe { h(ui, i.as_ptr(), false, true, 10_000.0, max_h, c, d) } {
            f(ui);
        }
    } else {
        f(ui);
    }
}

// ------------------------------------------------------------------ text buffers

const BUF: usize = 128;

#[derive(Clone, Copy)]
struct TextBuf([u8; BUF]);

impl TextBuf {
    const fn new() -> Self {
        TextBuf([0; BUF])
    }
    fn set(&mut self, s: &str) {
        self.0 = [0; BUF];
        let b = s.as_bytes();
        let mut n = b.len().min(BUF - 1);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.0[..n].copy_from_slice(&b[..n]);
    }
    fn get(&self) -> String {
        let end = self.0.iter().position(|b| *b == 0).unwrap_or(BUF);
        String::from_utf8_lossy(&self.0[..end]).into_owned()
    }
}

// ------------------------------------------------------------------ state

struct State {
    window_id: Option<i32>,
    tab: i32,
    name_buf: TextBuf,
    name_for: String,
    skill_search: TextBuf,
    uma_search: TextBuf,
    group_name_bufs: Vec<TextBuf>,
    grade_name_bufs: Vec<TextBuf>,
    bufs_for: String,
    message: String,
    confirm_delete: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    window_id: None,
    tab: 0,
    name_buf: TextBuf::new(),
    name_for: String::new(),
    skill_search: TextBuf::new(),
    uma_search: TextBuf::new(),
    group_name_bufs: Vec::new(),
    grade_name_bufs: Vec::new(),
    bufs_for: String::new(),
    message: String::new(),
    confirm_delete: false,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn rescore(_s: &mut State, _p: &Preset) {
    crate::scan::mark_dirty();
}

// ------------------------------------------------------------------ menu + window

pub extern "C" fn menu_section(ui: *mut c_void, _ud: *mut c_void) {
    let _ = std::panic::catch_unwind(|| {
        crate::scan::poke();
        heading(ui, "ParentAuditor");
        let snap = crate::scan::snapshot();
        small(ui, &progress_text(&snap));
        if crate::files::panel_available() {
            if button(ui, "Open ParentAuditor panel") {
                let msg = crate::files::open_panel().err().unwrap_or_default();
                state().message = msg;
            }
            small(ui, "Opens in its own window you can move and resize. Close this menu to keep playing.");
            if small_button(ui, "Open the small in-menu version instead") {
                open_window();
            }
        } else if button(ui, "Open ParentAuditor") {
            open_window();
        }
        let m = state().message.clone();
        if !m.is_empty() {
            small(ui, &m);
        }
    });
}

fn open_window() {
    let a = api();
    let (Some(new_id), Some(show)) = (a.gui_new_window_id, a.gui_show_window) else { return };
    let mut s = state();
    if let (Some(id), Some(close)) = (s.window_id, a.gui_close_window) {
        unsafe { close(id) };
    }
    let id = unsafe { new_id() };
    s.window_id = Some(id);
    drop(s);
    crate::info!("window: opening");
    let title = cstr("ParentAuditor");
    unsafe { show(id, title.as_ptr(), Some(window_contents), None, std::ptr::null_mut()) };
}

extern "C" fn window_contents(ui: *mut c_void, _ud: *mut c_void) {
    let _ = std::panic::catch_unwind(|| {
        crate::scan::poke();
        let mut s = state();
        let tabs = [cstr("Results"), cstr("Preset"), cstr("Badges")];
        let ptrs: Vec<*const c_char> = tabs.iter().map(|t| t.as_ptr()).collect();
        let mut tab = s.tab;
        let mut body = |ui: *mut c_void| match tab {
            0 => results_tab(ui, &mut s),
            1 => preset_tab(ui, &mut s),
            _ => badges_tab(ui),
        };
        if let Some(t) = api().gui_ui_tabs {
            let id = cstr("upa_tabs");
            let (c, d) = cb(&mut body);
            unsafe { t(ui, id.as_ptr(), &mut tab, ptrs.as_ptr(), ptrs.len(), c, d) };
        } else {
            body(ui);
        }
        s.tab = tab;
    });
}

fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}
const KEEP_RGB: [u8; 3] = [90, 200, 110];

fn grade_rgb(p: &Preset, g: usize) -> [u8; 3] {
    p.grades.get(g).map(|x| rgb(x.color)).unwrap_or(KEEP_RGB)
}

fn fmt_thousands(n: i32) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

// ------------------------------------------------------------------ results

fn progress_text(snap: &crate::scan::Snapshot) -> String {
    if !snap.logged_in {
        "Waiting for you to log in...".into()
    } else if snap.total == 0 && crate::scan::busy() {
        "Reading your veterans in the background...".into()
    } else if snap.read < snap.total {
        format!("Reading veterans in the background: {} of {}", snap.read, snap.total)
    } else {
        format!("{} veterans read{}", snap.total, if crate::scan::busy() { " (refreshing)" } else { "" })
    }
}

fn results_tab(ui: *mut c_void, s: &mut State) {
    let p = presets::get().active();
    let cat = master::cached();
    let snap = crate::scan::snapshot();
    horizontal(ui, |ui| {
        if small_button(ui, "Re-scan now") {
            crate::scan::force_rescan();
        }
        label(ui, &format!("Preset: {}", p.name));
    });
    small(ui, &progress_text(&snap));
    if cat.factor_names.is_empty() {
        small(ui, "Skill names are still loading, so white groups and affinity count as 0 for now.");
    }
    let unknown = scoring::unknown_skills(&p, &cat);
    if !unknown.is_empty() {
        colored(ui, [245, 140, 20], &format!("Skills not found in the game (check spelling): {}", unknown.join(", ")));
    }
    if !s.message.is_empty() {
        small(ui, &s.message);
    }
    if snap.roster.is_empty() {
        return;
    }
    // Score here with the preset being edited, so changes show at once.
    let verdicts = scoring::score_all(&p, &cat, &snap.roster);
    horizontal(ui, |ui| {
        for g in 0..=p.grades.len() {
            let n = verdicts.iter().filter(|v| v.grade.min(p.grades.len()) == g).count();
            colored(ui, grade_rgb(&p, g), &format!("{}: {}   ", grade_name(&p, g), n));
        }
    });
    small(ui, "Each veteran is listed by the score printed under its icon in the roster.");
    separator(ui);
    let mut rows: Vec<(&Veteran, &Verdict)> =
        snap.roster.iter().zip(verdicts.iter()).filter(|(_, v)| !v.is_keep(&p)).collect();
    rows.sort_by(|a, b| a.1.grade.cmp(&b.1.grade).then(a.1.score.total_cmp(&b.1.score)));
    scroll(ui, "upa_results", 420.0, |ui| {
        for (vet, v) in rows.iter().take(300) {
            colored(
                ui,
                grade_rgb(&p, v.grade),
                &format!(
                    "{:<7} {:>6}  {}  ({:.1} pts)",
                    grade_name(&p, v.grade),
                    fmt_thousands(vet.rank_score),
                    cat.chara_name(vet.chara_id()),
                    v.score
                ),
            );
            small(ui, &format!("    {}", v.reasons.join(" · ")));
        }
        if rows.is_empty() {
            label(ui, "Nothing flagged with this preset.");
        }
    });
}

// ------------------------------------------------------------------ preset editor

fn matches<'a>(names: impl Iterator<Item = &'a String>, query: &str, max: usize) -> Vec<String> {
    let q = normalize(query);
    if q.len() < 2 {
        return Vec::new();
    }
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = names
        .filter(|n| normalize(n).contains(&q))
        .filter(|n| seen.insert(normalize(n)))
        .cloned()
        .collect();
    out.sort_by_key(|n| (n.len(), n.clone()));
    out.truncate(max);
    out
}

fn preset_tab(ui: *mut c_void, s: &mut State) {
    let mut store = presets::get();
    let before = store.active();
    let mut p = before.clone();
    let cat: Arc<Catalog> = master::cached();

    // Picker.
    small(ui, "Presets:");
    let mut pick = None;
    horizontal(ui, |ui| {
        for (i, pr) in store.presets.iter().enumerate() {
            let text = if i == store.active { format!("[{}]", pr.name) } else { pr.name.clone() };
            if small_button(ui, &text) {
                pick = Some(i);
            }
        }
    });
    if let Some(i) = pick {
        store.set_active(i);
        s.confirm_delete = false;
        let np = store.active();
        drop(store);
        rescore(s, &np);
        return;
    }

    // Name and file actions.
    if s.name_for != p.name {
        s.name_buf.set(&p.name);
        s.name_for = p.name.clone();
    }
    horizontal(ui, |ui| {
        label(ui, "Name:");
        if text_edit(ui, &mut s.name_buf.0) {
            let n = s.name_buf.get();
            if !n.trim().is_empty() {
                p.name = n.trim().to_string();
                s.name_for = p.name.clone();
            }
        }
    });
    if !p.description.is_empty() {
        small(ui, &p.description);
    }
    let mut action: Option<&str> = None;
    horizontal(ui, |ui| {
        if small_button(ui, "Copy share code") {
            action = Some("copy");
        }
        if small_button(ui, "Import from clipboard") {
            action = Some("import");
        }
        if small_button(ui, "Duplicate") {
            action = Some("dup");
        }
        if small_button(ui, if s.confirm_delete { "Really delete?" } else { "Delete" }) {
            action = Some("delete");
        }
        if small_button(ui, "Restore built-ins") {
            action = Some("restore");
        }
    });
    if !s.message.is_empty() {
        small(ui, &s.message);
    }
    match action {
        Some("copy") => {
            s.message = if clip::set(&scoring::to_share_code(&p)) {
                "Share code copied. Paste it anywhere.".into()
            } else {
                "Couldn't reach the clipboard. The preset's JSON file is in hachimi/parentauditor/presets/.".into()
            };
        }
        Some("import") => {
            s.message = match clip::get().map(|t| scoring::from_share_code(&t)) {
                Some(Ok(np)) => {
                    let name = np.name.clone();
                    store.add(np);
                    format!("Imported \"{name}\".")
                }
                Some(Err(e)) => format!("Clipboard doesn't hold a preset: {e}"),
                None => "Clipboard is empty.".into(),
            };
            let np = store.active();
            drop(store);
            rescore(s, &np);
            return;
        }
        Some("dup") => {
            let mut np = p.clone();
            np.name = format!("{} copy", p.name);
            store.add(np);
            s.message.clear();
            return;
        }
        Some("delete") => {
            if s.confirm_delete {
                store.delete_active();
                s.confirm_delete = false;
                s.message = "Preset deleted.".into();
                let np = store.active();
                drop(store);
                rescore(s, &np);
                return;
            }
            s.confirm_delete = true;
        }
        Some("restore") => {
            store.restore_builtins();
            s.message = "Built-in presets restored (your own presets were kept).".into();
            return;
        }
        _ => {}
    }
    separator(ui);

    if s.bufs_for != p.name || s.group_name_bufs.len() != p.white_groups.len() || s.grade_name_bufs.len() != p.grades.len() {
        s.group_name_bufs = p.white_groups.iter().map(|g| { let mut b = TextBuf::new(); b.set(&g.name); b }).collect();
        s.grade_name_bufs = p.grades.iter().map(|g| { let mut b = TextBuf::new(); b.set(&g.name); b }).collect();
        s.bufs_for = p.name.clone();
    }

    collapsing(ui, "upa_pos", "Veteran vs. parents", true, |ui| {
        slider(ui, "Veteran's own sparks", &mut p.position_weight.own, 0.0, 2.0);
        slider(ui, "Its parents' sparks", &mut p.position_weight.parents, 0.0, 2.0);
        small(ui, "Parents at 0 = only the veteran counts. At 1 = the whole lineage counts equally.");
    });
    collapsing(ui, "upa_stars", "Star values", false, |ui| {
        slider(ui, "1★ counts as", &mut p.star_values[0], 0.0, 5.0);
        slider(ui, "2★ counts as", &mut p.star_values[1], 0.0, 5.0);
        slider(ui, "3★ counts as", &mut p.star_values[2], 0.0, 8.0);
    });
    collapsing(ui, "upa_blue", "Blue sparks (points per star)", false, |ui| {
        for (i, n) in BLUE_NAMES.iter().enumerate() {
            if let Some(v) = p.blue.get_mut(i as u8 + 1) {
                slider(ui, n, v, 0.0, 3.0);
            }
        }
    });
    collapsing(ui, "upa_pink", "Pink sparks (points per star)", false, |ui| {
        for (code, n) in PINK_CODES {
            if let Some(v) = p.pink.get_mut(code) {
                slider(ui, n, v, 0.0, 3.0);
            }
        }
    });
    collapsing(ui, "upa_other", "Green and any white (points per star)", false, |ui| {
        slider(ui, "Green (unique)", &mut p.green, 0.0, 3.0);
        slider(ui, "White skill", &mut p.white_any, 0.0, 2.0);
        slider(ui, "Race (G1 win)", &mut p.white_race, 0.0, 2.0);
        slider(ui, "Scenario", &mut p.white_scenario, 0.0, 2.0);
    });
    collapsing(ui, "upa_groups", "White groups", true, |ui| {
        white_groups(ui, s, &mut p, &cat);
    });
    collapsing(ui, "upa_aff", "Affinity", false, |ui| {
        affinity(ui, s, &mut p, &cat);
    });
    collapsing(ui, "upa_grades", "Colour grades", false, |ui| {
        grades(ui, s, &mut p);
    });
    collapsing(ui, "upa_never", "Never flag", false, |ui| {
        checkbox(ui, "Locked veterans", &mut p.never_flag_locked);
        checkbox(ui, "Favourited veterans (heart, horseshoe...)", &mut p.never_flag_favorited);
    });

    if p != before {
        store.update_active(p.clone());
        drop(store);
        rescore(s, &p);
    }
}

fn white_groups(ui: *mut c_void, s: &mut State, p: &mut Preset, cat: &Catalog) {
    small(ui, "Each group is a named list of whites. Points per star are added for every match.");
    // Skill search, shared by all groups.
    horizontal(ui, |ui| {
        label(ui, "Find a white:");
        text_edit(ui, &mut s.skill_search.0);
    });
    let found = matches(cat.factor_names.values(), &s.skill_search.get(), 8);
    if cat.factor_names.is_empty() && !s.skill_search.get().is_empty() {
        small(ui, "Skill names are still loading...");
    }
    for name in &found {
        horizontal(ui, |ui| {
            label(ui, name);
            for (gi, g) in p.white_groups.iter_mut().enumerate() {
                let label = if g.name.is_empty() { format!("group {}", gi + 1) } else { g.name.clone() };
                if small_button(ui, &format!("+ {label}"))
                    && !g.skills.iter().any(|(n, _)| normalize(n) == normalize(name))
                {
                    g.skills.push((name.clone(), 1.0));
                }
            }
        });
    }
    separator(ui);

    let mut remove_group = None;
    let grade_names: Vec<String> = p.grades.iter().map(|g| g.name.clone()).collect();
    for (gi, g) in p.white_groups.iter_mut().enumerate() {
        let title = format!("{} ({} skills)", g.name, g.skills.len());
        let buf = &mut s.group_name_bufs[gi];
        collapsing(ui, &format!("upa_g{gi}"), &title, false, |ui| {
            horizontal(ui, |ui| {
                label(ui, "Group name:");
                if text_edit(ui, &mut buf.0) {
                    g.name = buf.get();
                }
                if small_button(ui, "Remove group") {
                    remove_group = Some(gi);
                }
            });
            let mut remove_skill = None;
            for (si, (n, w)) in g.skills.iter_mut().enumerate() {
                horizontal(ui, |ui| {
                    slider(ui, n, w, 0.0, 5.0);
                    if small_button(ui, "x") {
                        remove_skill = Some(si);
                    }
                });
            }
            if let Some(si) = remove_skill {
                g.skills.remove(si);
            }
            if g.skills.is_empty() {
                small(ui, "Add skills with \"Find a white\" above.");
            }
            let max = g.skills.len().max(1) as i32;
            slider_u32(ui, "Look for this many (shows \"3/4\")", &mut g.need, 0, max);
            let mut lineage = g.scope == Scope::Lineage;
            if checkbox(ui, "Parents' sparks count towards it", &mut lineage) {
                g.scope = if lineage { Scope::Lineage } else { Scope::Own };
            }
            let mut ms = g.min_stars as u32;
            if slider_u32(ui, "Minimum stars to count", &mut ms, 1, 3) {
                g.min_stars = ms.clamp(1, 3) as u8;
            }
            small(ui, "Grade caps: with fewer than N of these skills, the veteran can be no better than a grade.");
            let mut remove_cap = None;
            for (ci, c) in g.caps.iter_mut().enumerate() {
                horizontal(ui, |ui| {
                    slider_u32(ui, "Fewer than", &mut c.if_fewer_than, 1, max);
                    label(ui, "-> at best");
                    for gn in &grade_names {
                        let t = if normalize(gn) == normalize(&c.max_grade) { format!("[{gn}]") } else { gn.clone() };
                        if small_button(ui, &t) {
                            c.max_grade = gn.clone();
                        }
                    }
                    if small_button(ui, "x") {
                        remove_cap = Some(ci);
                    }
                });
            }
            if let Some(ci) = remove_cap {
                g.caps.remove(ci);
            }
            if small_button(ui, "Add grade cap") {
                g.caps.push(Cap {
                    if_fewer_than: g.need.max(1),
                    max_grade: grade_names.first().cloned().unwrap_or_default(),
                    penalty: 0.0,
                });
            }
        });
    }
    if let Some(gi) = remove_group {
        p.white_groups.remove(gi);
    }
    if small_button(ui, "Add white group") {
        p.white_groups.push(WhiteGroup { name: format!("Group {}", p.white_groups.len() + 1), ..Default::default() });
    }
}

fn affinity(ui: *mut c_void, s: &mut State, p: &mut Preset, cat: &Catalog) {
    small(ui, "Affinity with the umas you plan to train. Uses the best of your targets for each veteran.");
    slider(ui, "Points per affinity point", &mut p.affinity.weight, 0.0, 0.5);
    slider(ui, "Lineage affinity (parents + shared wins)", &mut p.affinity.lineage_weight, 0.0, 0.5);
    let mut remove = None;
    for (i, t) in p.affinity.targets.iter().enumerate() {
        horizontal(ui, |ui| {
            label(ui, t);
            if small_button(ui, "x") {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        p.affinity.targets.remove(i);
    }
    horizontal(ui, |ui| {
        label(ui, "Add target:");
        text_edit(ui, &mut s.uma_search.0);
    });
    for name in matches(cat.chara_names.values(), &s.uma_search.get(), 8) {
        if small_button(ui, &format!("+ {name}")) && !p.affinity.targets.contains(&name) {
            p.affinity.targets.push(name);
        }
    }
    if p.affinity.weight == 0.0 && !p.affinity.targets.is_empty() {
        small(ui, "Set the points slider above 0 for affinity to count.");
    }
}

fn grades(ui: *mut c_void, s: &mut State, p: &mut Preset) {
    small(ui, "Checked in order: a score below a grade's limit gets that grade. Above the last one = Keep, no badge.");
    let mut remove = None;
    for (i, g) in p.grades.iter_mut().enumerate() {
        let buf = &mut s.grade_name_bufs[i];
        horizontal(ui, |ui| {
            colored(ui, rgb(g.color), "■");
            if text_edit(ui, &mut buf.0) {
                g.name = buf.get();
            }
            slider(ui, "below", &mut g.below, 0.0, 60.0);
            if small_button(ui, "x") {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        p.grades.remove(i);
    }
    if p.grades.len() < 6 && small_button(ui, "Add grade") {
        let below = p.grades.last().map(|g| g.below + 4.0).unwrap_or(8.0);
        p.grades.push(Grade { name: format!("Grade {}", p.grades.len() + 1), below, color: [120, 160, 255, 240], icon: String::new() });
    }
    // Keep limits in order so the bands make sense.
    for i in 1..p.grades.len() {
        if p.grades[i].below < p.grades[i - 1].below {
            p.grades[i].below = p.grades[i - 1].below;
        }
    }
}

// ------------------------------------------------------------------ badges

fn badges_tab(ui: *mut c_void) {
    let mut c = config::get().clone();
    let before = serde_json::to_string(&c).unwrap_or_default();
    let st = hook::status();

    if checkbox(ui, "Show badges in the Veteran Roster", &mut c.badges_enabled) {
        hook::ACTIVE.store(c.badges_enabled && !st.installed.is_empty(), Ordering::Relaxed);
    }
    small(ui, "Turning this off stops badges at once. Left off, the plugin installs no hook at next start.");
    small(ui, "Badge colours come from the preset's colour grades. Keep gets no badge.");
    collapsing(ui, "upa_bpos", "Badge position (new badges)", false, |ui| {
        slider(ui, "Left", &mut c.badge_anchor[0], 0.0, 1.0);
        slider(ui, "Bottom", &mut c.badge_anchor[1], 0.0, 1.0);
        slider(ui, "Right", &mut c.badge_anchor[2], 0.0, 1.0);
        slider(ui, "Top", &mut c.badge_anchor[3], 0.0, 1.0);
    });
    separator(ui);
    heading(ui, "Status");
    if st.installed.is_empty() {
        colored(ui, [235, 70, 70], "No hook active.");
    } else {
        colored(ui, KEEP_RGB, &format!("Hooked: {}", st.installed.join(", ")));
        small(ui, &format!("{} badges drawn this session.", hook::badges_drawn()));
    }
    if !st.message.is_empty() {
        label(ui, &st.message);
    }
    collapsing(ui, "upa_diag", "Diagnostics: choose the roster icon method", false, |ui| {
        small(ui, "Found by scanning the game. Ticking one switches off automatic choice. Restart the game to apply.");
        small(ui, "The full list is also saved to hachimi/parentauditor_candidates.txt.");
        if small_button(ui, "Use automatic choice") {
            c.hook_targets.clear();
        }
        scroll(ui, "upa_cands", 220.0, |ui| {
            for cand in st.candidates.iter().take(40) {
                let mut on = c.hook_targets.contains(&cand.key);
                if checkbox(ui, &format!("[{}] {}", cand.rank, cand.key), &mut on) {
                    c.hook_targets.retain(|k| *k != cand.key);
                    if on {
                        c.hook_targets.push(cand.key.clone());
                    }
                }
            }
        });
    });
    drop(st);

    if serde_json::to_string(&c).unwrap_or_default() != before {
        let mut g = config::get();
        *g = c;
        config::save(&g);
    }
}
