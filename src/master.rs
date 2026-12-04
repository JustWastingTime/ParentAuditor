//! Skill names, character names and affinity tables from the game's master
//! database (`master/master.mdb`).
//!
//! The file is opened **read-only with our own bundled SQLite**, not through
//! the game: no game code runs, nothing is written, and it works from any
//! thread. On any failure the catalog is simply empty: white groups then
//! match nothing and affinity is 0, which the panel reports.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};


use crate::scoring::Catalog;

fn load() -> Option<Catalog> {
    let path = crate::api::data_path()?.join("master").join("master.mdb");
    crate::info!("master: opening {} read-only", path.display());
    match crate::catalog_db::load(&path) {
        Ok((cat, warnings)) => {
            for w in warnings {
                crate::warn!("master: {w}");
            }
            crate::info!(
                "master: {} spark names, {} uma names, {} affinity groups",
                cat.factor_names.len(),
                cat.chara_names.len(),
                cat.relations.len()
            );
            Some(cat)
        }
        Err(e) => {
            crate::warn!("master: {e}");
            None
        }
    }
}

struct State {
    catalog: Option<Arc<Catalog>>,
    loading: bool,
    last_try: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { catalog: None, loading: false, last_try: None });

/// The catalog if it's loaded. Never blocks and never loads.
pub fn cached() -> Arc<Catalog> {
    STATE.try_lock().ok().and_then(|s| s.catalog.clone()).unwrap_or_default()
}

/// Start loading on a background thread if needed (retries at most every
/// 30 s). Reading the file uses our own SQLite, so the game never waits.
pub fn start_loading() {
    let Ok(mut s) = STATE.try_lock() else { return };
    if s.catalog.is_some() || s.loading {
        return;
    }
    if s.last_try.map(|t| t.elapsed() < Duration::from_secs(30)).unwrap_or(false) {
        return;
    }
    s.last_try = Some(Instant::now());
    s.loading = true;
    drop(s);
    let spawned = std::thread::Builder::new().name("parentauditor-master".into()).spawn(|| {
        let loaded = std::panic::catch_unwind(load).ok().flatten();
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        s.loading = false;
        if let Some(c) = loaded.filter(|c| !c.factor_names.is_empty()) {
            s.catalog = Some(Arc::new(c));
            crate::scan::mark_dirty();
        }
    });
    if spawned.is_err() {
        STATE.lock().unwrap_or_else(|e| e.into_inner()).loading = false;
    }
}
