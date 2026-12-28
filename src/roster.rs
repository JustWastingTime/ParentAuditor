//! Reading the account's veterans out of the live game. Read-only: only field
//! reads, no game methods are called, nothing is written.
//!
//! ```text
//! WorkDataManager (singleton) -> trainedCharaData (WorkTrainedCharaData)
//!   -> dataDic (Dictionary<int, TrainedCharaData>)   // the player's own veterans
//!   -> favoriteDataDict (Dictionary<int, FavoriteData>)
//! ```
//!
//! Must run on the Unity main thread.

use std::collections::HashMap;

use crate::api::api;
use crate::il2cpp::{self as il, Class, Obj};
use crate::scoring::{Parent, Spark, Veteran};

/// Position ids the game uses for a veteran's two parents.
const PARENT_POSITIONS: [i32; 2] = [10, 20];

/// `Gallop.WorkTrainedCharaData.TrainedCharaData`, or null if renamed.
pub fn trained_chara_data_class() -> Class {
    static C: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let c = C.load(std::sync::atomic::Ordering::Relaxed);
    if c != 0 {
        return c as Class;
    }
    let work = il::class("umamusume.dll", "Gallop", "WorkTrainedCharaData");
    let k = il::nested(work, "TrainedCharaData");
    C.store(k as usize, std::sync::atomic::Ordering::Relaxed);
    k
}

fn wdm_class() -> Class {
    static C: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let c = C.load(std::sync::atomic::Ordering::Relaxed);
    if c != 0 {
        return c as Class;
    }
    let k = il::class("umamusume.dll", "Gallop", "WorkDataManager");
    C.store(k as usize, std::sync::atomic::Ordering::Relaxed);
    k
}

pub fn work_trained_chara_data() -> Obj {
    let wdm_class = wdm_class();
    let Some(get) = api().il2cpp_get_singleton_like_instance else { return std::ptr::null_mut() };
    if wdm_class.is_null() {
        return std::ptr::null_mut();
    }
    let wdm = unsafe { get(wdm_class) };
    il::read_ref(wdm, "trainedCharaData")
}

fn sparks(factor_array: Obj) -> Vec<Spark> {
    il::obj_array(factor_array)
        .into_iter()
        .map(|f| Spark { id: il::read_obscured_i32(f, "factorId") })
        .filter(|s| s.id > 0)
        .collect()
}

pub fn favorites(work: Obj) -> HashMap<i32, i32> {
    il::dict_values(il::read_ref(work, "favoriteDataDict"))
        .into_iter()
        .filter_map(|e| {
            let id = il::read_i32(e, "trainedCharaId");
            (id != 0).then(|| (id, il::read_i32(e, "type")))
        })
        .collect()
}

/// Decode one `TrainedCharaData` object.
pub fn read_veteran(obj: Obj, favs: &HashMap<i32, i32>) -> Veteran {
    let trained_id = il::read_obscured_i32(obj, "id");
    let mut parents: Vec<Parent> = Vec::new();
    for chara in il::list_items(il::read_ref(obj, "successionCharaList")) {
        let pos = il::read_obscured_i32(chara, "positionId");
        if PARENT_POSITIONS.contains(&pos) {
            let card_id = il::read_obscured_i32(chara, "cardId");
            parents.push(Parent {
                chara_id: card_id / 100,
                card_id,
                sparks: sparks(il::read_ref(chara, "factorDataArray")),
                win_saddles: il::obscured_int_array(il::read_ref(chara, "winSaddleIdArray")),
            });
        }
    }
    let favorite_icon = favs.get(&trained_id).copied().unwrap_or_else(|| {
        il::read_i32(il::read_ref(obj, "favoriteData"), "type")
    });
    Veteran {
        trained_id,
        card_id: il::read_obscured_i32(obj, "cardId"),
        rank_score: il::read_obscured_i32(obj, "rankScore"),
        locked: il::read_obscured_bool(obj, "isLock"),
        favorite_icon,
        own: sparks(il::read_ref(obj, "factorDataArray")),
        parents,
        win_saddles: il::obscured_int_array(il::read_ref(obj, "winSaddleIdArray")),
        stats: ["speed", "stamina", "power", "guts", "wiz"].map(|f| il::read_obscured_i32(obj, f)),
        fans: il::read_obscured_i32(obj, "fans"),
    }
}

/// The live `dataDic` (trained id -> TrainedCharaData), or null.
pub fn data_dic(work: Obj) -> Obj {
    il::read_ref(work, "dataDic")
}
