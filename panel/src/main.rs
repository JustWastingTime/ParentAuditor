//! ParentAuditor panel: a normal, movable, resizable window that sits
//! beside the game. It runs as its own program, so it can't freeze or crash
//! the game, and it doesn't lock the game's keyboard the way Hachimi's menu
//! does.
//!
//! It talks to the plugin only through files in `hachimi/parentauditor/`
//! (see `parentauditor::proto`): it reads the roster the plugin publishes,
//! scores it itself (so edits preview instantly) and saves presets/settings,
//! which the plugin picks up within a second.

#![windows_subsystem = "windows"]

mod icons;
mod style;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Color32, RichText, Ui};
use parentauditor::proto::{self, PanelState};
use parentauditor::scoring::{
    self, builtin_presets, grade_name, pink_name, DirtLoops, Cap, Catalog, Grade, Preset, Scope, Spark, SparkKind, Verdict,
    Veteran, WhiteGroup, WhiteKind, BLUE_NAMES, PINK_CODES,
};

use icons::Icons;
use style::*;

// ------------------------------------------------------------------ paths

struct Paths {
    dir: PathBuf,
    config: PathBuf,
    data: Option<PathBuf>,
    parent: Option<u32>,
}

impl Paths {
    fn from_args() -> Paths {
        let args: Vec<String> = std::env::args().collect();
        let get = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
        // Without arguments, assume we sit next to the game exe.
        let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
        if get("--dir").is_none() {
            // Started through Explorer: the plugin left our arguments in a file.
            for d in [exe_dir.join("parentauditor"), exe_dir.join("hachimi").join("parentauditor")] {
                let f = d.join(proto::PANEL_DIR).join(proto::LAUNCH_FILE);
                if let Some(l) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<proto::Launch>(&b).ok()) {
                    let opt = |s: String| (!s.is_empty()).then(|| PathBuf::from(s));
                    let dir = opt(l.dir).unwrap_or(d);
                    let config = opt(l.config)
                        .unwrap_or_else(|| dir.parent().map(|p| p.join("parentauditor.json")).unwrap_or_default());
                    return Paths { data: opt(l.data), parent: (l.parent != 0).then_some(l.parent), dir, config };
                }
            }
        }
        let dir = get("--dir").map(PathBuf::from).unwrap_or_else(|| exe_dir.join("hachimi").join("parentauditor"));
        let config = get("--config")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.parent().map(|p| p.join("parentauditor.json")).unwrap_or_default());
        Paths {
            data: get("--data").map(PathBuf::from),
            parent: get("--parent").and_then(|p| p.parse().ok()),
            dir,
            config,
        }
    }
    fn presets(&self) -> PathBuf {
        self.dir.join("presets")
    }
    fn panel(&self) -> PathBuf {
        self.dir.join(proto::PANEL_DIR)
    }
}

fn mtime(p: &Path) -> u64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn dir_sig(d: &Path) -> (u64, usize) {
    let mut newest = mtime(d);
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(d) {
        for e in rd.flatten() {
            n += 1;
            newest = newest.max(mtime(&e.path()));
        }
    }
    (newest, n)
}

// ------------------------------------------------------------------ app

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Results,
    Preset,
    Sparks,
    Share,
    Badges,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SparkCat {
    Skill,
    Race,
    Scenario,
    Unique,
}

impl SparkCat {
    const ALL: [SparkCat; 4] = [SparkCat::Skill, SparkCat::Race, SparkCat::Scenario, SparkCat::Unique];
    fn label(self) -> &'static str {
        match self {
            SparkCat::Skill => "White skills",
            SparkCat::Race => "Races (G1)",
            SparkCat::Scenario => "Scenario & other",
            SparkCat::Unique => "Unique (green)",
        }
    }
    fn of(s: Spark, cat: &Catalog) -> Option<SparkCat> {
        match s.kind() {
            SparkKind::Green => Some(SparkCat::Unique),
            SparkKind::White => Some(match cat.white_kind(s) {
                WhiteKind::Skill => SparkCat::Skill,
                WhiteKind::Race => SparkCat::Race,
                WhiteKind::Scenario => SparkCat::Scenario,
            }),
            _ => None,
        }
    }
    fn base(self, p: &Preset) -> f32 {
        match self {
            SparkCat::Skill => p.white_any,
            SparkCat::Race => p.white_race,
            SparkCat::Scenario => p.white_scenario,
            SparkCat::Unique => p.green,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Audit,
    Date,
    RankScore,
    Stat(usize),
    Fans,
    Name,
    SharedWins,
}

impl Sort {
    const ALL: [Sort; 11] = [
        Sort::Audit,
        Sort::Date,
        Sort::RankScore,
        Sort::Stat(0),
        Sort::Stat(1),
        Sort::Stat(2),
        Sort::Stat(3),
        Sort::Stat(4),
        Sort::Fans,
        Sort::Name,
        Sort::SharedWins,
    ];
    fn label(self) -> &'static str {
        match self {
            Sort::Audit => "Grade",
            Sort::Date => "Date acquired",
            Sort::RankScore => "Evaluation (rank score)",
            Sort::Stat(i) => ["Speed", "Stamina", "Power", "Guts", "Wit"][i.min(4)],
            Sort::Fans => "Fans",
            Sort::Name => "Name",
            Sort::SharedWins => "Shared wins",
        }
    }
}

struct App {
    paths: Paths,
    state: PanelState,
    state_mtime: u64,
    last_poll: Instant,

    catalog: Arc<Catalog>,
    catalog_rx: Option<Receiver<Result<Catalog, String>>>,
    catalog_msg: String,
    white_names: Vec<String>,
    uma_names: Vec<(i32, String)>,

    presets: Vec<Preset>,
    active: usize,
    presets_sig: (u64, usize),
    on_disk_name: String,
    dirty_since: Option<Instant>,

    config: serde_json::Value,
    config_mtime: u64,

    tab: Tab,
    search: String,
    grade_filter: Option<usize>,
    show_keep: bool,
    sort: Sort,
    sort_desc: bool,
    spark_lists: HashMap<SparkCat, Vec<String>>,
    spark_cat: SparkCat,
    spark_search: String,
    spark_changed_only: bool,
    spark_owned: Option<(u64, HashMap<String, usize>)>,
    /// The veteran whose details are open below its row (trained id).
    selected: Option<i32>,
    icons: Icons,
    scored: Option<(String, usize, u64, Vec<Verdict>)>,
    /// Point limits of the grades on the current roster (same key as `scored`).
    cutoffs: (Vec<f32>, Vec<f32>),

    skill_query: HashMap<usize, String>,
    uma_query: String,
    import_text: String,
    toast: Option<(String, Instant)>,
    confirm_delete: bool,
    on_top: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, paths: Paths) -> App {
        apply_style(&cc.egui_ctx);
        start_heartbeat(paths.panel().join(proto::ALIVE_FILE));
        if let Some(pid) = paths.parent {
            let log = paths.config.parent().map(|d| d.join("parentauditor.log"));
            watch_parent(pid, cc.egui_ctx.clone(), log);
        }
        let mut app = App {
            paths,
            state: PanelState::default(),
            state_mtime: 0,
            last_poll: Instant::now() - Duration::from_secs(10),
            catalog: Arc::default(),
            catalog_rx: None,
            catalog_msg: "Loading skill names...".into(),
            white_names: Vec::new(),
            uma_names: Vec::new(),
            presets: Vec::new(),
            active: 0,
            presets_sig: (0, 0),
            on_disk_name: String::new(),
            dirty_since: None,
            config: serde_json::Value::Object(Default::default()),
            config_mtime: 0,
            tab: Tab::Results,
            search: String::new(),
            grade_filter: None,
            show_keep: false,
            sort: Sort::Audit,
            sort_desc: false,
            spark_lists: HashMap::new(),
            spark_cat: SparkCat::Skill,
            spark_search: String::new(),
            spark_changed_only: false,
            spark_owned: None,
            selected: None,
            icons: Icons::default(),
            scored: None,
            cutoffs: (Vec::new(), Vec::new()),
            skill_query: HashMap::new(),
            uma_query: String::new(),
            import_text: String::new(),
            toast: None,
            confirm_delete: false,
            on_top: true,
        };
        app.load_config();
        app.on_top = app.cfg_bool("panel_on_top", true);
        app.apply_on_top(&cc.egui_ctx);
        app.load_presets();
        app.poll(true);
        // Preview helpers (used when making screenshots).
        let args: Vec<String> = std::env::args().collect();
        if let Some(t) = args.iter().position(|a| a == "--tab").and_then(|i| args.get(i + 1)) {
            app.tab = match t.as_str() {
                "preset" => Tab::Preset,
                "share" => Tab::Share,
                "badges" => Tab::Badges,
                "sparks" => Tab::Sparks,
                _ => Tab::Results,
            };
        }
        app.selected = args.iter().position(|a| a == "--select").and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok());
        app
    }

    // ---------------------------------------------------------- files

    fn load_config(&mut self) {
        self.config_mtime = mtime(&self.paths.config);
        self.config = std::fs::read_to_string(&self.paths.config)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| serde_json::Value::Object(Default::default()));
    }

    fn cfg_bool(&self, k: &str, default: bool) -> bool {
        self.config.get(k).and_then(|v| v.as_bool()).unwrap_or(default)
    }

    fn cfg_set(&mut self, k: &str, v: serde_json::Value) {
        // Re-read first so we never overwrite a change the plugin just made.
        self.load_config();
        if let Some(o) = self.config.as_object_mut() {
            o.insert(k.to_string(), v);
        }
        if let Ok(s) = serde_json::to_string_pretty(&self.config) {
            let _ = std::fs::write(&self.paths.config, s);
        }
        self.config_mtime = mtime(&self.paths.config);
    }

    fn load_presets(&mut self) {
        let d = self.paths.presets();
        let _ = std::fs::create_dir_all(&d);
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&d) {
            let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            paths.sort();
            for p in paths {
                if p.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if let Some(pr) = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Preset>(&s).ok()) {
                    out.push(pr);
                }
            }
        }
        if out.is_empty() {
            out = builtin_presets();
            for p in &out {
                self.write_preset(p);
            }
        }
        let want = self.config.get("active_preset").and_then(|v| v.as_str()).unwrap_or("").to_string();
        self.active = out.iter().position(|p| p.name == want).unwrap_or(0);
        self.presets = out;
        self.on_disk_name = self.presets.get(self.active).map(|p| p.name.clone()).unwrap_or_default();
        self.presets_sig = dir_sig(&d);
    }

    fn write_preset(&self, p: &Preset) {
        let d = self.paths.presets();
        let _ = std::fs::create_dir_all(&d);
        if let Ok(s) = serde_json::to_string_pretty(p) {
            let _ = std::fs::write(d.join(proto::preset_file_name(&p.name)), s);
        }
    }

    fn remove_preset_file(&self, name: &str) {
        let _ = std::fs::remove_file(self.paths.presets().join(proto::preset_file_name(name)));
    }

    fn preset(&self) -> Preset {
        self.presets.get(self.active).cloned().unwrap_or_default()
    }

    fn lab_mode(&self) -> bool {
        self.cfg_bool("lab_mode", false)
    }

    /// The active preset as Results and the game's badges use it.
    fn view(&self) -> Preset {
        let p = self.preset();
        if self.lab_mode() {
            p.lab_view()
        } else {
            p
        }
    }

    fn changed(&mut self) {
        self.dirty_since = Some(Instant::now());
    }

    fn save_now(&mut self) {
        self.dirty_since = None;
        let p = self.preset();
        if p.name.trim().is_empty() {
            return;
        }
        if p.name != self.on_disk_name && !self.on_disk_name.is_empty() {
            self.remove_preset_file(&self.on_disk_name.clone());
        }
        self.write_preset(&p);
        if p.name != self.on_disk_name {
            self.cfg_set("active_preset", p.name.clone().into());
        }
        self.on_disk_name = p.name;
        self.presets_sig = dir_sig(&self.paths.presets());
    }

    fn set_active(&mut self, i: usize) {
        if self.dirty_since.is_some() {
            self.save_now();
        }
        if i < self.presets.len() {
            self.active = i;
            self.on_disk_name = self.presets[i].name.clone();
            self.cfg_set("active_preset", self.presets[i].name.clone().into());
            self.confirm_delete = false;
        }
    }

    fn add_preset(&mut self, mut p: Preset) {
        if self.dirty_since.is_some() {
            self.save_now();
        }
        let base = p.name.clone();
        let mut n = 2;
        while self.presets.iter().any(|x| x.name == p.name) {
            p.name = format!("{base} ({n})");
            n += 1;
        }
        self.write_preset(&p);
        self.presets.push(p);
        let i = self.presets.len() - 1;
        self.set_active(i);
        self.presets_sig = dir_sig(&self.paths.presets());
    }

    fn poll(&mut self, force: bool) {
        if !force && self.last_poll.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_poll = Instant::now();

        let sp = self.paths.panel().join(proto::STATE_FILE);
        let m = mtime(&sp);
        if m != self.state_mtime {
            if let Some(s) = std::fs::read(&sp).ok().and_then(|b| serde_json::from_slice::<PanelState>(&b).ok()) {
                self.state = s;
                self.state_mtime = m;
            }
        }
        if self.catalog.factor_names.is_empty() && self.catalog_rx.is_none() {
            let data = self.paths.data.clone().or_else(|| {
                (!self.state.data_path.is_empty()).then(|| PathBuf::from(&self.state.data_path))
            });
            if let Some(d) = data {
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    let r = parentauditor::catalog_db::load(&d.join("master").join("master.mdb")).map(|(c, _)| c);
                    let _ = tx.send(r);
                });
                self.catalog_rx = Some(rx);
            }
        }
        if let Some(rx) = &self.catalog_rx {
            if let Ok(r) = rx.try_recv() {
                self.catalog_rx = None;
                match r {
                    Ok(c) => {
                        let mut whites: Vec<String> = c
                            .factor_names
                            .iter()
                            .filter(|(id, _)| Spark { id: **id }.kind() == SparkKind::White)
                            .map(|(_, n)| n.clone())
                            .collect::<HashSet<_>>()
                            .into_iter()
                            .collect();
                        whites.sort();
                        let mut umas: Vec<(i32, String)> = c
                            .chara_names
                            .iter()
                            .filter(|(id, _)| (1000..10000).contains(*id))
                            .map(|(k, v)| (*k, v.clone()))
                            .collect();
                        umas.sort_by(|a, b| a.1.cmp(&b.1));
                        self.white_names = whites;
                        let mut lists: HashMap<SparkCat, HashSet<String>> = HashMap::new();
                        for (id, n) in &c.factor_names {
                            // Names of factors the game no longer uses have no type: skip them.
                            let white = matches!(Spark { id: *id }.kind(), SparkKind::White);
                            if white && !c.factor_types.is_empty() && !c.factor_types.contains_key(id) {
                                continue;
                            }
                            if let Some(k) = SparkCat::of(Spark { id: *id }, &c) {
                                lists.entry(k).or_default().insert(n.clone());
                            }
                        }
                        self.spark_lists = lists
                            .into_iter()
                            .map(|(k, v)| {
                                let mut v: Vec<String> = v.into_iter().collect();
                                v.sort();
                                (k, v)
                            })
                            .collect();
                        self.uma_names = umas;
                        // Diagnostics: every white spark with its game type.
                        {
                            let mut rows: Vec<String> = c
                                .factor_names
                                .iter()
                                .filter(|(id, _)| Spark { id: **id }.kind() == SparkKind::White)
                                .map(|(id, n)| {
                                    let t = c.factor_types.get(id).map(|t| t.to_string()).unwrap_or_else(|| "-".into());
                                    format!("{id}\t{t}\t{n}")
                                })
                                .collect();
                            rows.sort();
                            let _ = std::fs::write(self.paths.dir.join("sparks.txt"), format!("id\ttype\tname\n{}\n", rows.join("\n")));
                        }
                        self.catalog = Arc::new(c);
                        self.catalog_msg.clear();
                        self.scored = None;
                    }
                    Err(e) => self.catalog_msg = format!("Couldn't read skill names: {e}"),
                }
            }
        }
        if self.dirty_since.is_none() {
            let sig = dir_sig(&self.paths.presets());
            let cm = mtime(&self.paths.config);
            if sig != self.presets_sig || cm != self.config_mtime {
                self.load_config();
                self.load_presets();
            }
        }
    }

    fn toast(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now()));
    }

    fn verdicts(&mut self) -> Vec<Verdict> {
        let p = self.view();
        let key = format!("{}{}", self.lab_mode(), serde_json::to_string(&p).unwrap_or_default());
        let cat_n = self.catalog.factor_names.len();
        if let Some((k, n, m, v)) = &self.scored {
            if *k == key && *n == cat_n && *m == self.state_mtime {
                return v.clone();
            }
        }
        let v = scoring::score_all(&p, &self.catalog, &self.state.roster);
        self.cutoffs = scoring::percent_cutoffs(&p, &self.catalog, &self.state.roster);
        self.scored = Some((key, cat_n, self.state_mtime, v.clone()));
        v
    }
}

/// Close the panel when the game closes.
/// Tell the plugin we're running (we may not be its child process).
fn start_heartbeat(file: PathBuf) {
    let _ = std::thread::Builder::new().name("heartbeat".into()).spawn(move || loop {
        let _ = std::fs::write(&file, std::process::id().to_string());
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn watch_parent(pid: u32, ctx: egui::Context, log: Option<PathBuf>) {
    std::thread::spawn(move || loop {
        // Wakes the moment the game process is gone (polls every 2 s if it can't).
        wait_for_exit(pid, Duration::from_secs(2));
        if !process_alive(pid) {
            // For "closing is slow" reports: compare with the plugin's
            // "game window destroyed" line just above.
            if let Some(f) = &log {
                if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(f) {
                    use std::io::Write;
                    let t = SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    let _ = writeln!(f, "[{}.{:03}] panel: game process ended", t / 1000, t % 1000);
                }
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
            std::thread::sleep(Duration::from_secs(3));
            std::process::exit(0);
        }
    });
}

/// Block until `pid` exits, or for `max` at most.
#[cfg(windows)]
fn wait_for_exit(pid: u32, max: Duration) {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    unsafe {
        let h = OpenProcess(SYNCHRONIZE, 0, pid);
        if h.is_null() {
            std::thread::sleep(max);
            return;
        }
        WaitForSingleObject(h, max.as_millis() as u32);
        CloseHandle(h);
    }
}

#[cfg(not(windows))]
fn wait_for_exit(_pid: u32, max: Duration) {
    std::thread::sleep(max);
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_TIMEOUT: u32 = 0x102;
    unsafe {
        let h = OpenProcess(SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let r = WaitForSingleObject(h, 0);
        CloseHandle(h);
        r == WAIT_TIMEOUT
    }
}

#[cfg(not(windows))]
fn process_alive(_pid: u32) -> bool {
    true
}

// ------------------------------------------------------------------ frame

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.poll(false);
        if self.dirty_since.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) {
            self.save_now();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(BG_BAR).inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(150.0)
            .frame(egui::Frame::new().fill(BG_BAR).inner_margin(egui::Margin::symmetric(10, 14)))
            .show(ui, |ui| self.nav(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(16)))
            .show(ui, |ui| {
                // Each page keeps its own scroll position.
                let tab_id = match self.tab {
                    Tab::Results => "results",
                    Tab::Preset => "preset",
                    Tab::Share => "share",
                    Tab::Badges => "badges",
                    Tab::Sparks => "sparks",
                };
                let mut sa = egui::ScrollArea::vertical().id_salt(("page", tab_id)).auto_shrink([false, false]);
                if let Some(y) = std::env::var("PA_PREVIEW_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                    sa = sa.vertical_scroll_offset(y); // screenshots only
                }
                sa.show(ui, |ui| match self.tab {
                    Tab::Results => self.results(ui),
                    Tab::Preset => self.preset_editor(ui),
                    Tab::Share => self.share(ui),
                    Tab::Badges => self.badges(ui),
                    Tab::Sparks => self.sparks(ui),
                });
            });

        if let Some((msg, at)) = self.toast.clone() {
            if at.elapsed() < Duration::from_secs(3) {
                egui::Area::new(egui::Id::unique("upa_toast"))
                    .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -24.0))
                    .show(ui.ctx(), |ui| {
                        card_frame().fill(ACCENT_DARK).show(ui, |ui| ui.label(RichText::new(msg).color(Color32::WHITE)));
                    });
            } else {
                self.toast = None;
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.dirty_since.is_some() {
            self.save_now();
        }
        let _ = std::fs::remove_file(self.paths.panel().join(proto::ALIVE_FILE));
    }
}

impl App {
    fn apply_on_top(&self, ctx: &egui::Context) {
        let lvl = if self.on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(lvl));
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("ParentAuditor").size(20.0).strong().color(TEXT));
            ui.add_space(12.0);
            let s = &self.state;
            let (txt, col) = if s.written_at == 0 {
                ("Waiting for the game...".to_string(), MUTED)
            } else if !s.logged_in {
                ("Waiting for you to log in".to_string(), MUTED)
            } else if s.read < s.total {
                (format!("Reading veterans {} / {}", s.read, s.total), WARN)
            } else {
                (format!("{} veterans", s.total), GOOD)
            };
            pill(ui, &txt, col);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = if self.on_top { "Stays above the game. Click to unpin." } else { "Click to keep this window above the game." };
                if pin_button(ui, self.on_top).on_hover_text(tip).clicked() {
                    self.on_top = !self.on_top;
                    self.cfg_set("panel_on_top", self.on_top.into());
                    self.apply_on_top(ui.ctx());
                }
                if ui.button("Re-scan").on_hover_text("Re-read every veteran (locks, favourites)").clicked() {
                    let d = self.paths.panel();
                    let _ = std::fs::create_dir_all(&d);
                    let _ = std::fs::write(d.join(proto::RESCAN_FILE), b"1");
                    self.toast("Re-scan requested");
                }
            });
        });
    }

    fn nav(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (t, label) in [
            (Tab::Results, "Results"),
            (Tab::Preset, "Preset"),
            (Tab::Sparks, "Spark weights"),
            (Tab::Share, "Share"),
            (Tab::Badges, "Badges"),
        ]
        {
            let sel = self.tab == t;
            let text = RichText::new(label).size(15.0).color(if sel { Color32::WHITE } else { TEXT });
            let b = egui::Button::new(text)
                .fill(if sel { ACCENT } else { Color32::TRANSPARENT })
                .min_size(egui::vec2(ui.available_width(), 34.0));
            if ui.add(b).clicked() {
                self.tab = t;
            }
        }
        ui.add_space(16.0);
        ui.label(RichText::new("Active preset").small().color(MUTED));
        let names: Vec<String> = self.presets.iter().map(|p| p.name.clone()).collect();
        let mut pick = None;
        egui::ComboBox::from_id_salt("nav_preset")
            .width(ui.available_width())
            .selected_text(names.get(self.active).cloned().unwrap_or_default())
            .show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    if ui.selectable_label(i == self.active, n).clicked() {
                        pick = Some(i);
                    }
                }
            });
        if let Some(i) = pick {
            self.set_active(i);
        }
        if !self.catalog_msg.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new(&self.catalog_msg).small().color(MUTED));
        }
    }

    // ---------------------------------------------------------- results

    fn results(&mut self, ui: &mut Ui) {
        let mut lab = self.lab_mode();
        ui.horizontal(|ui| {
            for (on, label) in [(false, "Parent audit"), (true, "Tachyon's Lab")] {
                let sel = lab == on;
                let text = RichText::new(label).color(if sel { Color32::WHITE } else { TEXT });
                if ui.add(egui::Button::new(text).fill(if sel { ACCENT } else { CARD_2 })).clicked() && !sel {
                    lab = on;
                    self.cfg_set("lab_mode", on.into());
                    self.grade_filter = None;
                }
            }
        });
        ui.label(
            RichText::new(if lab {
                "The best umas to spend a Tachyon's Lab report on. Click one for details."
            } else {
                "How good your umas are as parents. Click one for details."
            })
            .color(MUTED),
        );
        if lab {
            let mut p = self.preset();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Dirt loops").color(MUTED));
                for (val, label, tip) in [
                    (DirtLoops::Auto, "Auto", "Dirt comes first until you have enough good Dirt ★★★ parents"),
                    (DirtLoops::Looping, "Still looping", "Dirt always comes first"),
                    (DirtLoops::Done, "Done / don't care", "Turf and distances come first, then Stamina and Power. Dirt goes last"),
                ] {
                    if ui.selectable_label(p.lab.dirt == val, label).on_hover_text(tip).clicked() && p.lab.dirt != val {
                        p.lab.dirt = val;
                        if let Some(slot) = self.presets.get_mut(self.active) {
                            *slot = p.clone();
                        }
                        self.changed();
                    }
                }
            });
        }
        ui.add_space(4.0);
        let p = self.view();
        let verdicts = self.verdicts();
        self.icons.set_dirs(&self.paths.dir, self.paths.data.as_deref(), &self.state.data_path);
        self.icons.set_catalog(&self.catalog);
        if self.state.roster.is_empty() {
            empty_state(
                ui,
                if self.state.written_at == 0 {
                    "Start the game with the plugin installed. Your veterans appear here once you're logged in."
                } else {
                    "Reading your veterans in the background..."
                },
            );
            return;
        }

        // How many of each grade (click to filter).
        let cutoffs = cutoff_line(&p, &self.cutoffs);
        ui.horizontal_wrapped(|ui| {
            // Lab picks first, then the rest.
            let first = if lab { 1 } else { 0 };
            let count = scoring::grade_count(&p);
            for g in (first..count).chain(0..first) {
                let n = verdicts.iter().filter(|v| v.grade == g).count();
                let sel = self.grade_filter == Some(g);
                let r = count_pill(ui, grade_name(&p, g), n, grade_color(&p, g), sel).on_hover_text(&cutoffs);
                if r.clicked() {
                    self.grade_filter = if sel { None } else { Some(g) };
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search uma or spark...").desired_width(200.0));
            ui.checkbox(&mut self.show_keep, if lab { "Show the rest" } else { "Show Keep" });
            egui::ComboBox::from_id_salt("sort").selected_text(self.sort.label()).show_ui(ui, |ui| {
                for s in Sort::ALL {
                    ui.selectable_value(&mut self.sort, s, s.label());
                }
            });
            let dir = if self.sort_desc { "↓" } else { "↑" };
            if ui.button(dir).on_hover_text("Flip the order").clicked() {
                self.sort_desc = !self.sort_desc;
            }
        });
        let unknown = scoring::unknown_skills(&p, &self.catalog);
        if !unknown.is_empty() {
            ui.label(RichText::new(format!("Not found in the game (check spelling): {}", unknown.join(", "))).color(WARN));
        }
        ui.add_space(8.0);

        let cat = self.catalog.clone();
        let roster = std::mem::take(&mut self.state.roster);
        let q = scoring::normalize(&self.search);
        let mut rows: Vec<(&Veteran, &Verdict)> = roster
            .iter()
            .zip(verdicts.iter())
            .filter(|(_, v)| match self.grade_filter {
                Some(g) => v.grade == g,
                None => self.show_keep || !v.is_keep(&p),
            })
            .filter(|(vet, _)| q.is_empty() || matches_search(vet, &cat, &q))
            .collect();
        match self.sort {
            // Best pick first in the Lab view, worst parent first in the audit.
            Sort::Audit if lab => rows.sort_by(|a, b| {
                let last = |v: &Verdict| (v.is_keep(&p), v.grade);
                last(a.1).cmp(&last(b.1)).then(b.1.score.total_cmp(&a.1.score))
            }),
            Sort::Audit => rows.sort_by(|a, b| a.1.grade.cmp(&b.1.grade).then(a.1.score.total_cmp(&b.1.score))),
            // Veteran ids are handed out in order, so they follow the date acquired.
            Sort::Date => rows.sort_by_key(|r| r.0.trained_id),
            Sort::RankScore => rows.sort_by_key(|r| r.0.rank_score),
            Sort::Stat(i) => rows.sort_by_key(|r| r.0.stats[i.min(4)]),
            Sort::Fans => rows.sort_by_key(|r| r.0.fans),
            Sort::Name => rows.sort_by_key(|r| cat.chara_name(r.0.chara_id())),
            Sort::SharedWins => rows.sort_by_key(|r| cat.lineage_affinity(r.0).1),
        }
        if self.sort_desc {
            rows.reverse();
        }
        if rows.is_empty() {
            empty_state(ui, "Nothing here with this preset and filter.");
        }
        // Sorted by grade: one titled block per grade. Otherwise one grid.
        if self.sort == Sort::Audit {
            for block in rows.chunk_by(|a, b| a.1.grade == b.1.grade) {
                let g = block[0].1.grade;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(grade_name(&p, g)).size(16.0).strong().color(grade_color(&p, g)));
                    if let Some(hint) = grade_hint(&p, g) {
                        ui.label(RichText::new(hint).color(MUTED));
                    }
                });
                self.grid(ui, &p, &cat, block);
                ui.add_space(8.0);
            }
        } else {
            self.grid(ui, &p, &cat, &rows);
        }
        self.state.roster = roster;
    }

    /// Umas as icon tiles. The clicked one's details open below its row.
    fn grid(&mut self, ui: &mut Ui, p: &Preset, cat: &Catalog, rows: &[(&Veteran, &Verdict)]) {
        const GAP: f32 = 8.0;
        const MIN_W: f32 = 112.0;
        let full = ui.available_width() - 6.0; // clear of the scroll bar
        let cols = (((full + GAP) / (MIN_W + GAP)) as usize).max(1);
        let w = (full - GAP * (cols - 1) as f32) / cols as f32;
        let h = if p.lab_base.is_some() { 136.0 } else { 154.0 };
        for line in rows.chunks(cols) {
            let (area, _) = ui.allocate_exact_size(egui::vec2(full, h), egui::Sense::hover());
            if ui.is_rect_visible(area) {
                for (i, (vet, v)) in line.iter().enumerate() {
                    let at = area.min + egui::vec2(i as f32 * (w + GAP), 0.0);
                    self.tile(ui, egui::Rect::from_min_size(at, egui::vec2(w, h)), p, cat, vet, v);
                }
            }
            if let Some((vet, v)) = line.iter().find(|(vet, _)| self.selected == Some(vet.trained_id)) {
                self.details(ui, p, cat, vet, v);
            }
        }
    }

    fn tile(&mut self, ui: &mut Ui, rect: egui::Rect, p: &Preset, cat: &Catalog, vet: &Veteran, v: &Verdict) {
        const ICON: f32 = 76.0;
        let open = self.selected == Some(vet.trained_id);
        let name = cat.chara_name(vet.chara_id());
        let resp = ui
            .interact(rect, ui.scope_id().with(("tile", vet.trained_id)), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{name} {}\n{} · {:.0} pts", card_title(cat, vet.card_id), grade_name(p, v.grade), v.score));
        if resp.clicked() {
            self.selected = (!open).then_some(vet.trained_id);
        }
        let col = grade_color(p, v.grade);
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        painter.rect(
            rect,
            egui::CornerRadius::same(10),
            if open || resp.hovered() { CARD_2 } else { CARD },
            egui::Stroke::new(if open { 2.0 } else { 1.0 }, if open { col } else { LINE }),
            egui::StrokeKind::Inside,
        );
        let icon = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 6.0 + ICON / 2.0), egui::Vec2::splat(ICON));
        self.icons.paint_uma(&painter, icon, vet.chara_id(), Some(vet.card_id), &name);
        // The same badge as in the game, in the same corner.
        if !v.is_keep(p) {
            let badge = egui::Rect::from_min_size(icon.left_bottom() + egui::vec2(-6.0, -28.0), egui::Vec2::splat(28.0));
            self.icons.paint_badge(&painter, badge, col, p.grade_icon(v.grade));
        }
        if vet.locked {
            // A small padlock (our fonts have none).
            let body = egui::Rect::from_min_size(rect.right_top() + egui::vec2(-17.0, 12.0), egui::vec2(10.0, 7.0));
            painter.circle_stroke(body.center_top(), 3.2, egui::Stroke::new(1.5, MUTED));
            painter.rect_filled(body, egui::CornerRadius::same(1), MUTED);
        }
        let mut y = icon.bottom() + 4.0;
        y += centered(&painter, rect, y, &name, 13.0, TEXT) + 1.0;
        if p.lab_base.is_some() {
            match v.upgrade {
                Some(s) => {
                    centered(&painter, rect, y + 4.0, &format!("{} {}→★★★", short_spark(s), stars(s)), 12.0, spark_color(s, cat));
                }
                None => {
                    let why = v.notes.first().map(|n| n.text.as_str()).unwrap_or("");
                    centered(&painter, rect, y + 4.0, why, 12.0, FAINT);
                }
            }
        } else {
            for s in key_sparks(&vet.own) {
                y += centered(&painter, rect, y, &format!("{} {}", short_spark(s), stars(s)), 12.0, spark_color(s, cat));
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, p: &Preset, cat: &Catalog, vet: &Veteran, v: &Verdict) {
        let col = grade_color(p, v.grade);
        let name = cat.chara_name(vet.chara_id());
        card_frame().stroke(egui::Stroke::new(1.0, col)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&name).size(17.0).strong().color(TEXT));
                grade_chip(ui, grade_name(p, v.grade), col);
                ui.label(RichText::new(format!("{:.0} pts", v.score)).strong().color(col));
                ui.label(RichText::new(format!("Rating {}", fmt_thousands(vet.rank_score))).color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Close").clicked() {
                        self.selected = None;
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                if let Some(s) = v.upgrade {
                    let cost = if s.stars() == 1 { "2 reports" } else { "1 report" };
                    chip(ui, &format!("Upgrade {} {} to ★★★ ({cost})", spark_name(s, cat), stars(s)), spark_color(s, cat));
                }
                for n in &v.notes {
                    chip(ui, &n.text, if n.good { GOOD } else { WARN });
                }
            });
            ui.add_space(4.0);
            let levels = self.preset().skill_levels();
            skill_legend(ui, &self.preset().name, !vet.parents.is_empty());
            spark_line(ui, &mut self.icons, vet.card_id, false, &vet.own, vet, &levels, cat);
            for par in &vet.parents {
                // A roster file from before 0.5.39 only says who the parent was.
                let card = if par.card_id > 0 { par.card_id } else { par.chara_id * 100 };
                spark_line(ui, &mut self.icons, card, true, &par.sparks, vet, &levels, cat);
            }
            egui::CollapsingHeader::new(RichText::new("Score breakdown").small().color(MUTED))
                .id_salt(("score", vet.trained_id))
                .show(ui, |ui| {
                    let (rel, shared) = cat.lineage_affinity(vet);
                    let [spd, sta, pow, gut, wit] = vet.stats;
                    let stats = format!(
                        "Spd {spd} · Sta {sta} · Pow {pow} · Gut {gut} · Wit {wit} · {} fans · {} wins · affinity with parents {rel} + {shared} shared wins",
                        fmt_thousands(vet.fans),
                        vet.win_saddles.len()
                    );
                    for r in v.reasons.iter().chain([&stats]) {
                        ui.label(RichText::new(r).small().color(MUTED));
                    }
                });
        });
        ui.add_space(4.0);
    }

    // ---------------------------------------------------------- preset editor

    fn preset_editor(&mut self, ui: &mut Ui) {
        // Preset list actions.
        ui.horizontal_wrapped(|ui| {
            if ui.button("New").clicked() {
                self.add_preset(Preset { name: "My preset".into(), ..Preset::default() });
            }
            if ui.button("Duplicate").clicked() {
                let mut p = self.preset();
                p.name = format!("{} copy", p.name);
                self.add_preset(p);
            }
            if self.presets.len() > 1 {
                if !self.confirm_delete {
                    if ui.button("Delete").clicked() {
                        self.confirm_delete = true;
                    }
                } else {
                    ui.label(RichText::new("Delete this preset?").color(BAD));
                    if ui.button("Yes, delete").clicked() {
                        let p = self.presets.remove(self.active);
                        self.remove_preset_file(&p.name);
                        self.dirty_since = None;
                        self.set_active(0);
                        self.presets_sig = dir_sig(&self.paths.presets());
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_delete = false;
                    }
                }
            }
            if ui.button("Restore built-ins").on_hover_text("Re-adds the shipped presets; yours are kept").clicked() {
                for b in builtin_presets() {
                    self.write_preset(&b);
                    match self.presets.iter().position(|x| x.name == b.name) {
                        Some(i) => self.presets[i] = b,
                        None => self.presets.push(b),
                    }
                }
                self.presets_sig = dir_sig(&self.paths.presets());
                self.toast("Built-in presets restored");
            }
        });
        ui.add_space(8.0);

        let mut p = self.preset();
        let before = p.clone();
        let cat = self.catalog.clone();

        section(ui, "About", true, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(280.0));
            });
            ui.label(RichText::new("Description").color(MUTED));
            ui.add(egui::TextEdit::multiline(&mut p.description).desired_rows(2).desired_width(f32::INFINITY));
        });

        section(ui, "Where sparks count", true, |ui| {
            weight(ui, "The veteran itself", &mut p.position_weight.own, 0.0, 2.0);
            weight(ui, "Each parent", &mut p.position_weight.parents, 0.0, 2.0);
            ui.add_space(4.0);
            ui.label(RichText::new("Points per spark by stars").color(MUTED));
            for (i, l) in ["1 star", "2 stars", "3 stars"].iter().enumerate() {
                weight(ui, l, &mut p.star_values[i], 0.0, 6.0);
            }
        });

        section(ui, "Blue sparks (stats)", false, |ui| {
            for stat in 1..=5u8 {
                if let Some(w) = p.blue.get_mut(stat) {
                    weight(ui, BLUE_NAMES[stat as usize - 1], w, 0.0, 3.0);
                }
            }
        });

        section(ui, "Pink sparks (aptitudes)", false, |ui| {
            for (code, _) in PINK_CODES.iter() {
                if let Some(w) = p.pink.get_mut(*code) {
                    weight(ui, pink_name(*code), w, 0.0, 3.0);
                }
            }
        });

        section(ui, "Green and white sparks", true, |ui| {
            weight(ui, "Green (unique skill)", &mut p.green, 0.0, 3.0);
            weight(ui, "White skill", &mut p.white_any, 0.0, 2.0);
            weight(ui, "Race (G1 win)", &mut p.white_race, 0.0, 2.0);
            weight(ui, "Scenario", &mut p.white_scenario, 0.0, 2.0);
            ui.add_space(4.0);
            ui.label(RichText::new("Too few white skill sparks (race sparks don't count):").color(MUTED));
            let grade_names: Vec<String> = p.grades.iter().map(|g| g.name.clone()).collect();
            ui.horizontal(|ui| {
                ui.label("Count");
                egui::ComboBox::from_id_salt("sw_scope")
                    .selected_text(if p.skill_whites.scope == Scope::Own { "veteran only" } else { "veteran + parents" })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut p.skill_whites.scope, Scope::Own, "veteran only");
                        ui.selectable_value(&mut p.skill_whites.scope, Scope::Lineage, "veteran + parents");
                    });
            });
            caps_editor(ui, "sw", &mut p.skill_whites.caps, &grade_names, 1);
        });

        let white_names = std::mem::take(&mut self.white_names);
        section(ui, "White skill groups", true, |ui| {
            ui.label(
                RichText::new("Skills that matter for a running style. Set each one to Bonus, Nice to have or Essential; more skills from one group in a legacy earn a combo.")
                    .color(MUTED),
            );
            weight(ui, "Other style combos ×", &mut p.other_combos, 0.0, 1.0);
            ui.label(
                RichText::new("A parent is used for one running style, so only its best style combo counts in full. 0 = the other styles' combos don't count, 1 = they all count.")
                    .small()
                    .color(MUTED),
            );
            let grade_names: Vec<String> = p.grades.iter().map(|g| g.name.clone()).collect();
            let mut remove = None;
            for (gi, g) in p.white_groups.iter_mut().enumerate() {
                let q = self.skill_query.entry(gi).or_default();
                ui.push_id(gi, |ui| {
                    white_group(ui, g, gi, &mut remove, q, &white_names, &cat, &grade_names);
                });
                ui.add_space(6.0);
            }
            if let Some(i) = remove {
                p.white_groups.remove(i);
                self.skill_query.clear();
            }
            if ui.button("+ Add white group").clicked() {
                p.white_groups.push(WhiteGroup::default());
            }
        });
        self.white_names = white_names;

        let uma_names = std::mem::take(&mut self.uma_names);
        section(ui, "Affinity", false, |ui| {
            ui.label(RichText::new("Bonus for good affinity with the umas you're breeding for.").color(MUTED));
            weight(ui, "Lineage affinity", &mut p.affinity.lineage_weight, 0.0, 0.5);
            ui.label(
                RichText::new(
                    "Per point of affinity with its own parents plus G1 wins it shares with them. \
                     An uma that ran few races shares few wins, so it scores low here.",
                )
                .small()
                .color(MUTED),
            );
            ui.add_space(6.0);
            weight(ui, "Per point with target umas", &mut p.affinity.weight, 0.0, 0.5);
            let mut rm = None;
            for (i, t) in p.affinity.targets.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(t.as_str());
                    if ui.small_button("x").clicked() {
                        rm = Some(i);
                    }
                });
            }
            if let Some(i) = rm {
                p.affinity.targets.remove(i);
            }
            ui.add(egui::TextEdit::singleline(&mut self.uma_query).hint_text("Add a target uma...").desired_width(220.0));
            if !self.uma_query.trim().is_empty() {
                let nq = scoring::normalize(&self.uma_query);
                let mut seen = HashSet::new();
                let hits: Vec<String> = uma_names
                    .iter()
                    .filter(|(_, n)| scoring::normalize(n).contains(&nq))
                    .filter(|(_, n)| seen.insert(n.clone()))
                    .take(8)
                    .map(|(_, n)| n.clone())
                    .collect();
                let mut added = None;
                ui.horizontal_wrapped(|ui| {
                    for h in hits {
                        if ui.button(h.as_str()).clicked() {
                            added = Some(h);
                        }
                    }
                });
                if let Some(a) = added {
                    if !p.affinity.targets.contains(&a) {
                        p.affinity.targets.push(a);
                    }
                    self.uma_query.clear();
                }
            }
        });
        self.uma_names = uma_names;

        section(ui, "Tachyon's Lab picks", false, |ui| {
            ui.label(
                RichText::new(
                    "Used by the Tachyon's Lab view on the Results tab. Lab score = how much the upgrade is worth (below) \
                     × how much you still need that spark × how strong the parent is with this preset. 0 = never pick it for that spark.",
                )
                .color(MUTED),
            );
            for (code, name) in PINK_CODES.iter() {
                if let Some(w) = p.lab.pink.get_mut(*code) {
                    weight(ui, name, w, 0.0, 1.0);
                }
            }
            for stat in 1..=5u8 {
                if let Some(w) = p.lab.blue.get_mut(stat) {
                    weight(ui, BLUE_NAMES[stat as usize - 1], w, 0.0, 1.0);
                }
            }
            weight(ui, "Green (unique skill)", &mut p.lab.green, 0.0, 1.0);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Enough good ★★★ parents of one spark");
                ui.add(egui::DragValue::new(&mut p.lab.enough).speed(0.1).range(0..=50));
            })
            .response
            .on_hover_text("The closer you are to this many, the less another one is worth. 0 = don't look at what I already have.");
            for (i, ((name, _), n)) in scoring::LAB_GRADES.iter().zip(p.lab.picks.iter_mut()).enumerate() {
                ui.horizontal(|ui| {
                    ui.label(*name);
                    ui.label(RichText::new(if i == 0 { "up to" } else { "the next" }).color(MUTED));
                    ui.add(egui::DragValue::new(n).speed(0.1).range(0..=100));
                });
            }
        });

        section(ui, "Colour grades", true, |ui| {
            ui.label(
                RichText::new(
                    "A veteran gets the first grade whose limit its score is below. Above all of them = Keep (no badge).",
                )
                .color(MUTED),
            );
            ui.checkbox(&mut p.grade_by_percent, "Limits are % of my roster (lowest scores first)")
                .on_hover_text("On: \"below 10\" means the bottom 10% of your veterans, so grades adjust to your roster. Off: limits are points.");
            let unit = if p.grade_by_percent { " %" } else { " pts" };
            let mut rm = None;
            for (i, g) in p.grades.iter_mut().enumerate() {
                ui.push_id(("grade", i), |ui| {
                    ui.horizontal(|ui| {
                        ui.color_edit_button_srgba_unmultiplied(&mut g.color);
                        ui.add(egui::TextEdit::singleline(&mut g.name).desired_width(110.0));
                        ui.label("below");
                        ui.add(egui::DragValue::new(&mut g.below).speed(0.1).range(0.0..=1000.0).suffix(unit));
                        let cur = p_icon(&g.icon, i);
                        egui::ComboBox::from_id_salt("icon").width(90.0).selected_text(format!("icon: {cur}")).show_ui(ui, |ui| {
                            for n in scoring::BADGE_ICONS {
                                if ui.selectable_label(cur == n, n).clicked() {
                                    g.icon = n.to_string();
                                }
                            }
                        });
                        if ui.small_button("x").clicked() {
                            rm = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = rm {
                p.grades.remove(i);
            }
            if ui.small_button("+ Add grade").clicked() {
                let below = p.grades.last().map(|g| g.below + 4.0).unwrap_or(8.0);
                p.grades.push(Grade { name: "New".into(), below, color: [120, 160, 255, 240], icon: String::new() });
            }
            ui.add_space(8.0);
            let pct = p.grade_by_percent;
            let top_text = if pct {
                "Top grades (above Keep, top % of my roster): shown in results and badged in game."
            } else {
                "Top grades (above Keep, by points): shown in results and badged in game."
            };
            ui.label(RichText::new(top_text).color(MUTED));
            let mut rm_top = None;
            for (i, t) in p.top_grades.iter_mut().enumerate() {
                ui.push_id(("top", i), |ui| {
                    ui.horizontal(|ui| {
                        ui.color_edit_button_srgba_unmultiplied(&mut t.color);
                        ui.add(egui::TextEdit::singleline(&mut t.name).desired_width(110.0));
                        if pct {
                            ui.label("top");
                            ui.add(egui::DragValue::new(&mut t.at_least).speed(0.1).range(0.0..=100.0).suffix(" %"));
                        } else {
                            ui.label("at least");
                            ui.add(egui::DragValue::new(&mut t.at_least).speed(0.5).range(0.0..=1000.0).suffix(" pts"));
                        }
                        let cur = if t.icon.is_empty() { "star" } else { t.icon.as_str() }.to_string();
                        egui::ComboBox::from_id_salt("ticon").width(90.0).selected_text(format!("icon: {cur}")).show_ui(ui, |ui| {
                            for n in scoring::BADGE_ICONS {
                                if ui.selectable_label(cur == n, n).clicked() {
                                    t.icon = n.to_string();
                                }
                            }
                        });
                        if ui.small_button("x").clicked() {
                            rm_top = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = rm_top {
                p.top_grades.remove(i);
            }
            if ui.small_button("+ Add top grade").clicked() {
                let at = if p.grade_by_percent {
                    p.top_grades.iter().map(|t| t.at_least).fold(15.0f32, f32::min) - 5.0
                } else {
                    p.top_grades.iter().map(|t| t.at_least).fold(50.0f32, f32::max) + 5.0
                }
                .max(1.0);
                p.top_grades.push(scoring::TopGrade { name: "Great".into(), at_least: at, color: [60, 200, 110, 240], icon: "star".into() });
            }
            ui.add_space(6.0);
            ui.checkbox(&mut p.never_flag_locked, "Never flag locked veterans (any favourite icon locks them)");
            ui.checkbox(&mut p.never_flag_favorited, "Never flag favourited veterans");
        });

        if p != before {
            if let Some(slot) = self.presets.get_mut(self.active) {
                *slot = p;
            }
            self.changed();
        }
    }

    // ---------------------------------------------------------- spark weights

    fn sparks(&mut self, ui: &mut Ui) {
        heading(ui, "Spark weights");
        ui.label(
            RichText::new(
                "Every spark in the game. Set a weight (points per star) to override its type's weight for \
                 this preset. Blue and pink weights are on the Preset tab.",
            )
            .color(MUTED),
        );
        if self.spark_lists.is_empty() {
            empty_state(ui, "Spark names are still loading from the game data...");
            return;
        }
        // How many of your veterans have each spark themselves.
        if self.spark_owned.as_ref().map(|(m, _)| *m != self.state_mtime).unwrap_or(true) {
            let mut owned: HashMap<String, usize> = HashMap::new();
            for v in &self.state.roster {
                let mut seen = HashSet::new();
                for s in &v.own {
                    let n = scoring::normalize(&self.catalog.white_name(*s));
                    if seen.insert(n.clone()) {
                        *owned.entry(n).or_default() += 1;
                    }
                }
            }
            self.spark_owned = Some((self.state_mtime, owned));
        }
        let owned = self.spark_owned.as_ref().map(|(_, o)| o.clone()).unwrap_or_default();

        ui.horizontal_wrapped(|ui| {
            for c in SparkCat::ALL {
                let n = self.spark_lists.get(&c).map(Vec::len).unwrap_or(0);
                if ui.selectable_label(self.spark_cat == c, format!("{} ({n})", c.label())).clicked() {
                    self.spark_cat = c;
                }
            }
        });
        let mut p = self.preset();
        let before = p.clone();
        let base = self.spark_cat.base(&p);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.spark_search).hint_text("Search sparks...").desired_width(220.0));
            ui.checkbox(&mut self.spark_changed_only, "Only changed");
            ui.label(RichText::new(format!("Type weight: {base:.2}")).color(MUTED));
        });
        let q = scoring::normalize(&self.spark_search);
        let idx: HashMap<String, usize> =
            p.spark_weights.iter().enumerate().map(|(i, (n, _))| (scoring::normalize(n), i)).collect();
        let names: Vec<&String> = self
            .spark_lists
            .get(&self.spark_cat)
            .map(|v| v.iter().collect())
            .unwrap_or_default();
        let rows: Vec<&String> = names
            .into_iter()
            .filter(|n| q.is_empty() || scoring::normalize(n).contains(&q))
            .filter(|n| !self.spark_changed_only || idx.contains_key(&scoring::normalize(n)))
            .collect();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} sparks", rows.len())).small().color(MUTED));
            if !p.spark_weights.is_empty() && ui.small_button("Reset all to type weights").clicked() {
                p.spark_weights.clear();
            }
        });
        ui.add_space(4.0);
        let row_h = 30.0;
        let mut set: Option<(String, Option<f32>)> = None;
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("spark_rows").max_height(460.0).show_rows(ui, row_h, rows.len(), |ui, range| {
                for n in &rows[range] {
                    let key = scoring::normalize(n);
                    let cur = idx.get(&key).map(|i| p.spark_weights[*i].1);
                    ui.horizontal(|ui| {
                        ui.set_min_height(row_h - 6.0);
                        let col = if cur.is_some() { TEXT } else { MUTED };
                        ui.allocate_ui_with_layout(
                            egui::vec2(260.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(260.0);
                                ui.add(egui::Label::new(RichText::new(n.as_str()).color(col)).truncate());
                            },
                        );
                        let have = owned.get(&key).copied().unwrap_or(0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(90.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(90.0);
                                ui.label(RichText::new(format!("{have} own")).small().color(FAINT))
                                    .on_hover_text("How many of your veterans have this spark themselves");
                            },
                        );
                        let mut w = cur.unwrap_or(base);
                        let r = ui.add(egui::Slider::new(&mut w, 0.0..=5.0).step_by(0.05).max_decimals(2).trailing_fill(true));
                        if r.changed() {
                            set = Some((n.to_string(), Some(w)));
                        }
                        if cur.is_some() && ui.small_button("reset").clicked() {
                            set = Some((n.to_string(), None));
                        }
                    });
                }
            });
        });
        if let Some((name, w)) = set {
            let key = scoring::normalize(&name);
            p.spark_weights.retain(|(n, _)| scoring::normalize(n) != key);
            if let Some(w) = w {
                p.spark_weights.push((name, w));
            }
        }
        if p != before {
            if let Some(slot) = self.presets.get_mut(self.active) {
                *slot = p;
            }
            self.changed();
        }
    }

    // ---------------------------------------------------------- share

    fn share(&mut self, ui: &mut Ui) {
        let p = self.preset();
        heading(ui, "Share this preset");
        ui.label(RichText::new("Send this code to a friend. They paste it below to get the same preset.").color(MUTED));
        let code = scoring::to_share_code(&p);
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut c = code.clone();
            ui.add(
                egui::TextEdit::multiline(&mut c)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
        });
        if ui.button("Copy code").clicked() {
            if parentauditor::clip::set(&code) {
                self.toast("Share code copied to the clipboard");
            } else {
                ui.ctx().copy_text(code);
                self.toast("Share code copied (if pasting fails, select the code above and press Ctrl+C)");
            }
        }
        ui.add_space(18.0);
        heading(ui, "Import a preset");
        ui.add(
            egui::TextEdit::multiline(&mut self.import_text)
                .hint_text("Paste a UPA1: code or preset JSON here")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if ui.button("Paste").clicked() {
                if let Some(t) = parentauditor::clip::get() {
                    self.import_text = t;
                }
            }
        });
        if ui.button("Import").clicked() {
            match scoring::from_share_code(self.import_text.trim()) {
                Ok(np) => {
                    let name = np.name.clone();
                    self.add_preset(np);
                    self.import_text.clear();
                    self.toast(format!("Imported \"{name}\""));
                }
                Err(e) => self.toast(format!("Couldn't import: {e}")),
            }
        }
        ui.add_space(18.0);
        ui.label(RichText::new(format!("Preset files live in {}", self.paths.presets().display())).small().color(MUTED));
    }

    // ---------------------------------------------------------- badges

    fn badges(&mut self, ui: &mut Ui) {
        heading(ui, "Badges in the Veteran Roster");
        let mut on = self.cfg_bool("badges_enabled", true);
        if ui.checkbox(&mut on, "Show badges").changed() {
            self.cfg_set("badges_enabled", on.into());
        }
        let mut lab = self.cfg_bool("lab_badges", true);
        if ui.add_enabled(on, egui::Checkbox::new(&mut lab, "Show Tachyon's Lab flasks")).changed() {
            self.cfg_set("lab_badges", lab.into());
        }
        ui.label(RichText::new("Lab picks get a flask instead of their audit badge. Everyone else keeps the audit badge.").color(MUTED));
        ui.label(RichText::new("Turning off Show badges stops them at once. Left off, no hook is installed at the next game start.").color(MUTED));

        let mut screens: Vec<String> = self
            .config
            .get("badge_screens")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_else(|| vec!["Gallop.TrainedCharaListView".into(), "Gallop.TransferEventDetail".into()]);
        let before_s = screens.clone();
        ui.add_space(4.0);
        ui.label(RichText::new("Show badges on").color(MUTED));
        for (cls, label) in [("Gallop.TrainedCharaListView", "Veteran list"), ("Gallop.TransferEventDetail", "Transfer list")] {
            let mut on = screens.iter().any(|x| x == cls);
            if ui.checkbox(&mut on, label).changed() {
                screens.retain(|x| x != cls);
                if on {
                    screens.push(cls.to_string());
                }
            }
        }
        if screens != before_s {
            self.cfg_set("badge_screens", serde_json::json!(screens));
        }

        ui.add_space(4.0);
        let mut on = self.cfg_bool("save_portraits", true);
        if ui.checkbox(&mut on, "Save uma portraits for this panel").changed() {
            self.cfg_set("save_portraits", on.into());
        }
        ui.label(
            RichText::new("Copies each portrait once, while the game shows your veterans (needs badges on). Nothing is downloaded.").color(MUTED),
        );

        let mut anchor: [f32; 4] = self
            .config
            .get("badge_anchor")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or([0.0, 0.09, 0.40, 0.39]);
        let before = anchor;
        section(ui, "Badge position (inside the icon, 0-1)", false, |ui| {
            weight(ui, "Left", &mut anchor[0], 0.0, 1.0);
            weight(ui, "Bottom", &mut anchor[1], 0.0, 1.0);
            weight(ui, "Right", &mut anchor[2], 0.0, 1.0);
            weight(ui, "Top", &mut anchor[3], 0.0, 1.0);
        });
        if anchor != before {
            self.cfg_set("badge_anchor", serde_json::json!(anchor));
        }

        ui.add_space(8.0);
        heading(ui, "Status");
        let h = self.state.hook.clone();
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if h.installed.is_empty() && h.discovering {
                ui.label(RichText::new("Looking for the roster icon in the game...").color(WARN));
            } else if h.installed.is_empty() {
                ui.label(RichText::new("No badge hook active.").color(BAD));
            } else {
                ui.label(RichText::new(format!("Hooked: {}", h.installed.join(", "))).color(GOOD));
                ui.label(RichText::new(format!("{} badges drawn this session", h.badges_drawn)).color(MUTED));
            }
            if !h.message.is_empty() {
                ui.label(h.message.as_str());
            }
        });

        let mut targets: Vec<String> = self
            .config
            .get("hook_targets")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let before_t = targets.clone();
        section(ui, "Diagnostics: choose the roster icon method", false, |ui| {
            ui.label(
                RichText::new(
                    "Found by scanning the game. Ticking one turns off the automatic choice. Restart the game to apply. \
                     The full list is in hachimi/parentauditor_candidates.txt.",
                )
                .color(MUTED),
            );
            if ui.small_button("Use automatic choice").clicked() {
                targets.clear();
            }
            for c in &h.candidates {
                let mut on = targets.contains(&c.key);
                if ui.checkbox(&mut on, format!("[{}] {}", c.rank, c.key)).changed() {
                    targets.retain(|k| *k != c.key);
                    if on {
                        targets.push(c.key.clone());
                    }
                }
            }
        });
        if targets != before_t {
            self.cfg_set("hook_targets", serde_json::json!(targets));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn white_group(
    ui: &mut Ui,
    g: &mut WhiteGroup,
    gi: usize,
    remove: &mut Option<usize>,
    q: &mut String,
    white_names: &[String],
    cat: &Catalog,
    grade_names: &[String],
) {
    sub_card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut g.name).desired_width(200.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Remove group").clicked() {
                    *remove = Some(gi);
                }
            });
        });
        ui.checkbox(&mut g.shared, "Shared: adds to every style group's combo (one level lower)")
            .on_hover_text("For groups like Generic. Its skills still score their own points, and also count toward the combo of each other group instead of having a combo of their own.");
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Count skills on").color(MUTED));
            egui::ComboBox::from_id_salt("scope")
                .selected_text(if g.scope == Scope::Own { "veteran only" } else { "veteran + parents" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut g.scope, Scope::Own, "veteran only");
                    ui.selectable_value(&mut g.scope, Scope::Lineage, "veteran + parents");
                });
            ui.add_space(10.0);
            ui.label(RichText::new("Combo").color(MUTED)).on_hover_text(
                "With 2 or more different skills of this group in the legacy, adds this times the points of the skills present. 0 = off.",
            );
            ui.add(egui::DragValue::new(&mut g.combo_bonus).speed(0.05).range(0.0..=5.0).max_decimals(2).suffix("×"));
            ui.add_space(10.0);
            ui.label(RichText::new("Family stack").color(MUTED)).on_hover_text(
                "A skill found on 2 of veteran/parent/parent adds this times its points; on all 3, three times that. 0 = off.",
            );
            ui.add(egui::DragValue::new(&mut g.stack_bonus).speed(0.05).range(0.0..=5.0).max_decimals(2).suffix("×"));
        });
        ui.add_space(4.0);
        let known: HashSet<String> = cat.factor_names.values().map(|n| scoring::normalize(n)).collect();
        let mut rm = None;
        let exact_id = ui.scope_id().with("exact");
        let mut exact = ui.data(|d| d.get_temp::<bool>(exact_id).unwrap_or(false));
        for (si, (name, w)) in g.skills.iter_mut().enumerate() {
            ui.push_id(("skill", si), |ui| {
                ui.horizontal(|ui| {
                    let ok = known.is_empty() || known.contains(&scoring::normalize(name));
                    let lbl = RichText::new(name.as_str()).color(if ok { TEXT } else { WARN });
                    let r = ui.add_sized([210.0, 22.0], egui::Label::new(lbl).truncate());
                    if !ok {
                        r.on_hover_text("Not found in the game's skill names: check the spelling.");
                    }
                    if exact {
                        ui.add(egui::DragValue::new(w).speed(0.05).range(0.0..=5.0).max_decimals(2).suffix(" pts/★"));
                    } else {
                        level_toggle(ui, w);
                    }
                    if ui.small_button("✕").on_hover_text("Remove").clicked() {
                        rm = Some(si);
                    }
                });
            });
        }
        if let Some(si) = rm {
            g.skills.remove(si);
        }
        ui.add(egui::TextEdit::singleline(q).hint_text("Add a skill...").desired_width(220.0));
        if !q.trim().is_empty() {
            let nq = scoring::normalize(q);
            let hits: Vec<&String> = white_names.iter().filter(|n| scoring::normalize(n).contains(&nq)).take(8).collect();
            let mut added = None;
            ui.horizontal_wrapped(|ui| {
                for h in hits {
                    if ui.button(h.as_str()).clicked() {
                        added = Some(h.clone());
                    }
                }
                if white_names.is_empty() && ui.button(format!("Add \"{}\"", q.trim())).clicked() {
                    added = Some(q.trim().to_string());
                }
            });
            if let Some(a) = added {
                g.skills.push((a, scoring::SKILL_LEVELS[1].1));
                q.clear();
            }
        }
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new("More options").small().color(MUTED)).id_salt("more").show(ui, |ui| {
            ui.checkbox(&mut exact, "Exact points instead of levels");
            ui.horizontal(|ui| {
                ui.label("Combo curve").on_hover_text("1 = each extra skill adds more than the last (default). 0 = every skill adds the same. 2 = steeper.");
                ui.add(egui::DragValue::new(&mut g.combo_curve).speed(0.05).range(0.0..=3.0).max_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Show progress as");
                ui.add(egui::DragValue::new(&mut g.need).range(0..=g.skills.len().max(1) as u32));
                ui.label(format!("of {} (0 = off)", g.skills.len()));
                ui.add_space(10.0);
                ui.label("Min stars");
                ui.add(egui::DragValue::new(&mut g.min_stars).range(1..=3));
            });
            ui.label(RichText::new("Grade caps: if fewer than N of these are found, grade at most...").small().color(MUTED));
            let need = g.need.max(1);
            caps_editor(ui, "g", &mut g.caps, grade_names, need);
        });
        ui.data_mut(|d| d.insert_temp(exact_id, exact));
    });
}

/// Bonus / Nice to have / Essential, as a segmented toggle over a skill's
/// points per star. A value that isn't one of the levels shows as custom.
fn level_toggle(ui: &mut Ui, w: &mut f32) {
    let cur = scoring::SKILL_LEVELS.iter().position(|(_, p)| (*p - *w).abs() < 1e-3);
    egui::Frame::new()
        .fill(Color32::from_rgb(24, 26, 34))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (i, (label, pts)) in scoring::SKILL_LEVELS.iter().enumerate() {
                    let on = cur == Some(i);
                    let col = LEVEL_COLORS[i];
                    let text = RichText::new(*label).small().color(if on { ON_LEVEL } else { MUTED });
                    let b = egui::Button::new(text)
                        .fill(if on { col } else { Color32::TRANSPARENT })
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(egui::CornerRadius::same(6))
                        .min_size(egui::vec2(84.0, 20.0));
                    if ui.add(b).on_hover_text(format!("{pts} points per star")).clicked() {
                        *w = *pts;
                    }
                }
            });
        });
    if cur.is_none() {
        ui.label(RichText::new(format!("custom {w:.2}")).small().color(FAINT));
    }
}

// ------------------------------------------------------------------ helpers

fn caps_editor(ui: &mut Ui, id: &str, caps: &mut Vec<Cap>, grade_names: &[String], default_n: u32) {
    let mut rmc = None;
    for (ci, c) in caps.iter_mut().enumerate() {
        ui.push_id((id, ci), |ui| {
            ui.horizontal(|ui| {
                ui.label("Fewer than");
                ui.add(egui::DragValue::new(&mut c.if_fewer_than).range(1..=10));
                ui.label("→ at most");
                egui::ComboBox::from_id_salt("capg").selected_text(c.max_grade.as_str()).show_ui(ui, |ui| {
                    for n in grade_names {
                        ui.selectable_value(&mut c.max_grade, n.clone(), n.as_str());
                    }
                });
                ui.label("and");
                ui.add(egui::DragValue::new(&mut c.penalty).speed(1.0).range(0.0..=1000.0).prefix("-").suffix(" pts"))
                    .on_hover_text("Points taken off the score, so the number matches the grade.");
                if ui.small_button("x").clicked() {
                    rmc = Some(ci);
                }
            });
        });
    }
    if let Some(ci) = rmc {
        caps.remove(ci);
    }
    if ui.push_id((id, "add"), |ui| ui.small_button("+ Add cap").clicked()).inner {
        caps.push(Cap { if_fewer_than: default_n, max_grade: grade_names.first().cloned().unwrap_or_default(), penalty: 0.0 });
    }
}

fn matches_search(v: &Veteran, cat: &Catalog, q: &str) -> bool {
    if scoring::normalize(&cat.chara_name(v.chara_id())).contains(q) {
        return true;
    }
    v.own
        .iter()
        .chain(v.parents.iter().flat_map(|p| p.sparks.iter()))
        .any(|s| scoring::normalize(&spark_name(*s, cat)).contains(q))
}

fn spark_name(s: Spark, cat: &Catalog) -> String {
    match s.kind() {
        SparkKind::Blue(st) => BLUE_NAMES.get(st as usize - 1).copied().unwrap_or("?").to_string(),
        SparkKind::Pink(c) => pink_name(c).to_string(),
        SparkKind::Green | SparkKind::White => cat.white_name(s),
    }
}

/// How many of `vet`'s parents share the white skill `s` with it, at any star
/// count (the last digit of a spark id is its stars). 0 if the veteran itself
/// doesn't have the skill, and for every other kind of spark.
fn parents_sharing(s: Spark, vet: &Veteran, cat: &Catalog) -> usize {
    if s.kind() != SparkKind::White || cat.white_kind(s) != WhiteKind::Skill {
        return 0;
    }
    let has = |sparks: &[Spark]| sparks.iter().any(|o| o.id / 10 == s.id / 10);
    if !has(&vet.own) {
        return 0;
    }
    vet.parents.iter().filter(|p| has(&p.sparks)).count()
}

/// What the colours and dots on skills mean.
fn skill_legend(ui: &mut Ui, preset: &str, parents: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
        for (i, (label, _)) in scoring::SKILL_LEVELS.iter().enumerate().rev() {
            skill_chip(ui, label, Some(i), 0);
        }
        ui.label(RichText::new(format!("in {preset}")).small().color(MUTED));
        if parents {
            ui.add_space(10.0);
            for (n, text) in [(1, "one parent has it too"), (2, "both parents do")] {
                let (r, _) = ui.allocate_exact_size(egui::vec2(dots_width(n), 14.0), egui::Sense::hover());
                dots(ui.painter(), r.left_center(), n, TEXT);
                ui.label(RichText::new(text).small().color(MUTED));
                ui.add_space(6.0);
            }
        }
    });
    ui.add_space(2.0);
}

const DOT: f32 = 6.0;
const DOT_GAP: f32 = 2.5;

fn dots_width(n: usize) -> f32 {
    n as f32 * (DOT + DOT_GAP) - if n > 0 { DOT_GAP } else { 0.0 }
}

/// `n` dots in a row, starting at `left`.
fn dots(painter: &egui::Painter, left: egui::Pos2, n: usize, col: Color32) {
    for i in 0..n {
        painter.circle_filled(left + egui::vec2(DOT / 2.0 + i as f32 * (DOT + DOT_GAP), 0.0), DOT / 2.0, col);
    }
}

/// A white skill: filled with its level's colour, or plain grey if the preset
/// doesn't look for it, with a dot per parent sharing it.
fn skill_chip(ui: &mut Ui, text: &str, level: Option<usize>, shared: usize) {
    let col = level.map_or(SPARK_WHITE, |_| ON_LEVEL);
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(12.0), col);
    let pad = egui::vec2(7.0, 3.0);
    let extra = if shared > 0 { dots_width(shared) + 5.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0 + egui::vec2(extra, 0.0), egui::Sense::hover());
    let (fill, line) = match level {
        Some(l) => (LEVEL_COLORS[l], Color32::TRANSPARENT),
        None => (SPARK_WHITE.gamma_multiply(0.10), SPARK_WHITE.gamma_multiply(0.35)),
    };
    let painter = ui.painter();
    painter.rect(rect, egui::CornerRadius::same(6), fill, egui::Stroke::new(1.0, line), egui::StrokeKind::Inside);
    dots(painter, egui::pos2(rect.right() - pad.x - dots_width(shared), rect.center().y), shared, col);
    painter.galley(rect.min + pad, galley, col);
}

/// One card of sparks, of `vet` or one of its parents. Skills are
/// coloured by their level in the preset, highest first, with a dot for each
/// parent that shares them with the veteran.
#[allow(clippy::too_many_arguments)]
fn spark_line(ui: &mut Ui, icons: &mut Icons, card: i32, parent: bool, sparks: &[Spark], vet: &Veteran, levels: &HashMap<String, usize>, cat: &Catalog) {
    let name = &cat.chara_name(card / 100);
    sub_card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(30.0), egui::Sense::hover());
            icons.paint_uma(ui.painter(), r, card / 100, (card % 100 > 0).then_some(card), name);
            ui.label(RichText::new(name).strong().color(TEXT));
            let title = card_title(cat, card);
            if !title.is_empty() {
                ui.label(RichText::new(title).small().color(MUTED));
            }
            if parent {
                ui.label(RichText::new("parent").small().color(MUTED));
            }
        });
        ui.add_space(2.0);
        let mut sorted = sparks.to_vec();
        let rank = |s: &Spark| match s.kind() {
            SparkKind::Blue(_) => 0,
            SparkKind::Pink(_) => 1,
            SparkKind::Green => 2,
            SparkKind::White if cat.white_kind(*s) == WhiteKind::Skill => 3,
            SparkKind::White if cat.white_kind(*s) == WhiteKind::Race => 5,
            SparkKind::White => 4,
        };
        // Only skills have a level: a race can share its name with one.
        let level = |s: &Spark| (rank(s) == 3).then(|| levels.get(&scoring::normalize(&spark_name(*s, cat))).copied()).flatten();
        sorted.sort_by_key(|s| (rank(s), std::cmp::Reverse(level(s)), std::cmp::Reverse(s.stars())));
        if sorted.is_empty() {
            ui.label(RichText::new("no sparks").small().color(FAINT));
            return;
        }
        // One wrapped row per kind, so blues/pinks/green, skills and races
        // each start on their own line.
        let mut i = 0;
        while i < sorted.len() {
            let r = rank(&sorted[i]);
            let row: Vec<Spark> = sorted[i..].iter().take_while(|s| rank(s) == r || (r <= 2 && rank(s) <= 2)).copied().collect();
            i += row.len();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
                for s in row {
                    let text = format!("{} {}", spark_name(s, cat), stars(s));
                    if rank(&s) == 3 {
                        skill_chip(ui, &text, level(&s), parents_sharing(s, vet, cat));
                    } else {
                        chip(ui, &text, spark_color(s, cat));
                    }
                }
            });
        }
    });
    ui.add_space(4.0);
}

/// The costume's title, e.g. "[CODE: ICING]", or nothing if unknown.
fn card_title(cat: &Catalog, card: i32) -> &str {
    cat.card_titles.get(&card).map_or("", String::as_str)
}

/// The blue, pink and green sparks, in that order.
fn key_sparks(sparks: &[Spark]) -> Vec<Spark> {
    let rank = |s: &Spark| match s.kind() {
        SparkKind::Blue(_) => 0,
        SparkKind::Pink(_) => 1,
        SparkKind::Green => 2,
        SparkKind::White => 3,
    };
    let mut key: Vec<Spark> = sparks.iter().filter(|s| rank(s) < 3).copied().collect();
    key.sort_by_key(rank);
    key
}

fn stars(s: Spark) -> String {
    "★".repeat(s.stars() as usize)
}

/// Spark name that fits on a tile: a green's own name is too long.
fn short_spark(s: Spark) -> &'static str {
    match s.kind() {
        SparkKind::Blue(st) => BLUE_NAMES.get(st as usize - 1).copied().unwrap_or("?"),
        SparkKind::Pink(c) => pink_name(c),
        SparkKind::Green => "Unique",
        SparkKind::White => "White",
    }
}

fn spark_color(s: Spark, cat: &Catalog) -> Color32 {
    match s.kind() {
        SparkKind::Blue(_) => SPARK_BLUE,
        SparkKind::Pink(_) => SPARK_PINK,
        SparkKind::Green => SPARK_GREEN,
        SparkKind::White if cat.white_kind(s) == WhiteKind::Skill => SPARK_WHITE,
        SparkKind::White => SPARK_RACE,
    }
}

/// One line of text centred in a tile, cut short with "…" if it's too wide.
/// Returns its height.
fn centered(painter: &egui::Painter, tile: egui::Rect, y: f32, text: &str, size: f32, col: Color32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), egui::FontId::proportional(size), col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(tile.width() - 10.0);
    let g = painter.layout_job(job);
    let h = g.size().y;
    painter.galley(egui::pos2(tile.center().x - g.size().x / 2.0, y), g, col);
    h
}

/// A few words next to the grades that say what to do.
fn grade_hint(p: &Preset, g: usize) -> Option<&'static str> {
    let first_top = p.grades.len() + 1;
    match g {
        _ if p.lab_base.is_some() => (g == first_top).then_some("any of these is a good use of your reports"),
        0 if !p.grades.is_empty() => Some("weakest parents"),
        _ if g >= first_top => Some("your best parents"),
        _ => None,
    }
}

/// A one-line chip that moves to the next row as a whole when it doesn't fit.
fn chip(ui: &mut Ui, text: &str, col: Color32) {
    let font = egui::FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, col);
    let pad = egui::vec2(7.0, 3.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        egui::CornerRadius::same(6),
        col.gamma_multiply(0.16),
        egui::Stroke::new(1.0, col.gamma_multiply(0.5)),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, galley, col);
}

fn grade_color(p: &Preset, g: usize) -> Color32 {
    scoring::grade_rgba(p, g).map(|c| Color32::from_rgb(c[0], c[1], c[2])).unwrap_or(if p.lab_base.is_some() { MUTED } else { GOOD })
}

fn fmt_thousands(n: i32) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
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

/// Badge icon name for grade `i` (same rule as `Preset::grade_icon`).
fn p_icon(icon: &str, i: usize) -> &'static str {
    let tmp = scoring::Preset {
        grades: (0..=i).map(|_| Grade { name: String::new(), below: 0.0, color: [0; 4], icon: icon.to_string() }).collect(),
        ..Default::default()
    };
    scoring::BADGE_ICONS[tmp.grade_icon(i)]
}

fn main() -> eframe::Result {
    let paths = Paths::from_args();
    // One panel at a time (a slow Explorer start can be followed by a direct one).
    let alive = paths.panel().join(proto::ALIVE_FILE);
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let m = mtime(&alive);
    if m != 0 && now.saturating_sub(m) < 5000 {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ParentAuditor")
            .with_inner_size([820.0, 680.0])
            .with_min_inner_size([560.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("ParentAuditor", options, Box::new(|cc| Ok(Box::new(App::new(cc, paths)))))
}

/// "Red below 70.1 pts · Orange below 172.4 · ... · Great from 55".
fn cutoff_line(p: &scoring::Preset, cuts: &(Vec<f32>, Vec<f32>)) -> String {
    let (cutoffs, tops) = (&cuts.0, &cuts.1);
    let mut parts: Vec<String> = Vec::new();
    for (i, (g, c)) in p.grades.iter().zip(cutoffs).enumerate() {
        let unit = if i == 0 { " pts" } else { "" };
        if c.is_finite() {
            parts.push(format!("{} below {:.1}{unit}", g.name, c));
        } else if *c > 0.0 {
            parts.push(format!("{}: everyone left", g.name));
        } else {
            parts.push(format!("{}: nobody", g.name));
        }
    }
    if let Some(last) = cutoffs.iter().rev().find(|c| c.is_finite()) {
        parts.push(format!("Keep from {last:.1}"));
    }
    for (t, c) in p.top_grades.iter().zip(tops) {
        if c.is_finite() {
            parts.push(format!("{} from {:.1}", t.name, c));
        } else {
            parts.push(format!("{}: nobody", t.name));
        }
    }
    parts.join("  ·  ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use parentauditor::scoring::Parent;

    #[test]
    fn shared_skills_count_parents_at_any_star_count() {
        let mut cat = Catalog::default();
        // Factor type 4 is a white skill, 5 is a race.
        cat.factor_types.extend([(2_000_011, 4), (2_000_012, 4), (2_000_013, 4), (2_000_021, 4), (1_000_011, 5)]);
        let par = |ids: &[i32]| Parent { chara_id: 1, sparks: ids.iter().map(|id| Spark { id: *id }).collect(), ..Default::default() };
        let both = [par(&[2_000_011, 1_000_011, 301]), par(&[2_000_013, 1_000_011, 301])];
        let one = [par(&[2_000_021]), par(&[2_000_013])];
        let own = par(&[2_000_012, 1_000_011, 301]).sparks;
        let n = |id, ps: &[Parent]| {
            parents_sharing(Spark { id }, &Veteran { own: own.clone(), parents: ps.to_vec(), ..Default::default() }, &cat)
        };
        assert_eq!(n(2_000_012, &both), 2);
        assert_eq!(n(2_000_012, &one), 1);
        // Same answer for the parent's own copy of the skill.
        assert_eq!(n(2_000_013, &one), 1);
        // On a parent but not on the veteran: not marked.
        assert_eq!(n(2_000_021, &one), 0);
        // Races and blue sparks are never marked.
        assert_eq!(n(1_000_011, &both), 0);
        assert_eq!(n(301, &both), 0);
    }
}
