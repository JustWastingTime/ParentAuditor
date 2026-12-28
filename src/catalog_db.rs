//! Reading skill names, uma names and affinity tables from the game's
//! `master.mdb`, read-only, with our own bundled SQLite. Shared by the plugin
//! and the pop-out panel. Never writes anything.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::scoring::Catalog;

/// Text categories in `text_data`.
const CAT_CARD_TITLE: i32 = 5;
const CAT_CHARA_NAME: i32 = 6;
const CAT_FACTOR_NAME: i32 = 147;

fn text_category(db: &Connection, cat: i32, warn: &mut Vec<String>) -> HashMap<i32, String> {
    let mut m = HashMap::new();
    let r = db.prepare("SELECT \"index\", text FROM text_data WHERE category = ?1").and_then(|mut st| {
        let rows = st.query_map([cat], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for (i, t) in rows.flatten() {
            m.insert(i as i32, t);
        }
        Ok(())
    });
    if let Err(e) = r {
        warn.push(format!("text category {cat}: {e}"));
    }
    m
}

/// Load the catalog. Returns it with any non-fatal warnings.
pub fn load(path: &Path) -> Result<(Catalog, Vec<String>), String> {
    if !path.exists() {
        return Err(format!("{} not found", path.display()));
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| format!("could not open {}: {e}", path.display()))?;
    let _ = db.busy_timeout(Duration::from_millis(500));
    let _ = db.execute_batch("PRAGMA query_only = 1;");
    let mut warn = Vec::new();
    let mut cat = Catalog {
        factor_names: text_category(&db, CAT_FACTOR_NAME, &mut warn),
        chara_names: text_category(&db, CAT_CHARA_NAME, &mut warn),
        card_titles: text_category(&db, CAT_CARD_TITLE, &mut warn),
        relations: Vec::new(),
        factor_types: std::collections::HashMap::new(),
        card_dress: HashMap::new(),
    };
    let r = db.prepare("SELECT factor_id, factor_type FROM succession_factor").and_then(|mut st| {
        for (id, t) in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?.flatten() {
            cat.factor_types.insert(id as i32, t as u8);
        }
        Ok(())
    });
    if let Err(e) = r {
        warn.push(format!("succession_factor: {e} (race sparks will count as skills)"));
    }
    // Low rarities wear a shared outfit: only the character's own ones count.
    let r = db
        .prepare("SELECT DISTINCT card_id, race_dress_id FROM card_rarity_data WHERE race_dress_id / 100 = card_id / 100")
        .and_then(|mut st| {
            for (c, d) in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?.flatten() {
                cat.card_dress.insert(c as i32, d as i32);
            }
            Ok(())
        });
    if let Err(e) = r {
        warn.push(format!("card_rarity_data: {e} (some portraits may show another costume)"));
    }
    let mut points: HashMap<i32, i32> = HashMap::new();
    let mut members: HashMap<i32, HashSet<i32>> = HashMap::new();
    let r = db.prepare("SELECT relation_type, relation_point FROM succession_relation").and_then(|mut st| {
        for (t, p) in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?.flatten() {
            points.insert(t as i32, p as i32);
        }
        Ok(())
    });
    if let Err(e) = r {
        warn.push(format!("succession_relation: {e}"));
    }
    let r = db.prepare("SELECT relation_type, chara_id FROM succession_relation_member").and_then(|mut st| {
        for (t, c) in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?.flatten() {
            members.entry(t as i32).or_default().insert(c as i32);
        }
        Ok(())
    });
    if let Err(e) = r {
        warn.push(format!("succession_relation_member: {e}"));
    }
    cat.relations = members.into_iter().map(|(t, m)| (points.get(&t).copied().unwrap_or(0), m)).collect();
    Ok((cat, warn))
}
