//! Weighted scoring presets. Pure logic, no game access, fully unit-tested.
//!
//! A preset adds up weights for everything a veteran (and, at a discount, its
//! parents) carries: blue and pink stars by stat/aptitude, the green spark,
//! white sparks (any white, plus named white groups), and affinity with the
//! umas you plan to train. The total picks a colour grade. "Essential" white
//! groups can cap the grade no matter how high the total is.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

// ------------------------------------------------------------------ sparks

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Spark {
    pub id: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SparkKind {
    /// 1 = Speed, 2 = Stamina, 3 = Power, 4 = Guts, 5 = Wit.
    Blue(u8),
    /// Aptitude code, see [`PINK_CODES`].
    Pink(u8),
    Green,
    White,
}

pub const BLUE_NAMES: [&str; 5] = ["Speed", "Stamina", "Power", "Guts", "Wit"];

pub const PINK_CODES: [(u8, &str); 10] = [
    (11, "Turf"),
    (12, "Dirt"),
    (21, "Front"),
    (22, "Pace"),
    (23, "Late"),
    (24, "End"),
    (31, "Sprint"),
    (32, "Mile"),
    (33, "Medium"),
    (34, "Long"),
];

impl Spark {
    /// The last digit of every factor id is its star count.
    pub fn stars(self) -> u8 {
        (self.id.rem_euclid(10) as u8).clamp(1, 3)
    }

    pub fn kind(self) -> SparkKind {
        let id = self.id;
        if (101..=503).contains(&id) {
            return SparkKind::Blue((id / 100) as u8);
        }
        if (1101..=3403).contains(&id) {
            let code = (id / 100) as u8;
            if PINK_CODES.iter().any(|(c, _)| *c == code) {
                return SparkKind::Pink(code);
            }
        }
        if (10_000_000..100_000_000).contains(&id) && (1..=3).contains(&(id % 100)) {
            return SparkKind::Green;
        }
        SparkKind::White
    }
}

pub fn pink_name(code: u8) -> &'static str {
    PINK_CODES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or("?")
}

/// Lower-case letters and digits only, so "Ignited Spirit WIT" == "ignited spirit wit".
pub fn normalize(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

// ------------------------------------------------------------------ veterans

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Parent {
    pub chara_id: i32,
    /// Which costume of that character (0 = unknown).
    #[serde(default)]
    pub card_id: i32,
    pub sparks: Vec<Spark>,
    /// Win saddle (title/G1 win) ids from that run.
    #[serde(default)]
    pub win_saddles: Vec<i32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Veteran {
    pub trained_id: i32,
    pub card_id: i32,
    pub rank_score: i32,
    pub locked: bool,
    pub favorite_icon: i32,
    pub own: Vec<Spark>,
    pub parents: Vec<Parent>,
    #[serde(default)]
    pub win_saddles: Vec<i32>,
    /// Speed, Stamina, Power, Guts, Wit.
    #[serde(default)]
    pub stats: [i32; 5],
    #[serde(default)]
    pub fans: i32,
}

impl Veteran {
    pub fn chara_id(&self) -> i32 {
        self.card_id / 100
    }
}

// ------------------------------------------------------------------ game data

/// Names and affinity tables read from the game's master data.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// White spark factor id -> skill/race name (same name for 1-3★).
    pub factor_names: HashMap<i32, String>,
    /// Character id -> name.
    pub chara_names: HashMap<i32, String>,
    /// Costume (card) id -> its title, e.g. "[CODE: ICING]".
    pub card_titles: HashMap<i32, String>,
    /// Affinity groups: (points, member character ids).
    pub relations: Vec<(i32, HashSet<i32>)>,
    /// `succession_factor.factor_type` by factor id (4 skill, 5 race, 6 scenario; others are event/scenario extras).
    pub factor_types: HashMap<i32, u8>,
    /// Costume (card) id -> id of its race outfit, which portraits are named after.
    pub card_dress: HashMap<i32, i32>,
}

/// What a white spark is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteKind {
    Skill,
    Race,
    Scenario,
}

impl Catalog {
    /// Skill, race (G1 win) or scenario spark. Unknown counts as a skill.
    pub fn white_kind(&self, s: Spark) -> WhiteKind {
        match self.factor_types.get(&s.id) {
            // 242 distinct type-4 names in Global = the white skills; the G1
            // races are type 5 (J's spark list, 2026-12-03).
            Some(4) => WhiteKind::Skill,
            Some(5) => WhiteKind::Race,
            Some(_) => WhiteKind::Scenario,
            None => WhiteKind::Skill,
        }
    }

    /// Lineage affinity of a veteran on its own (no target): relation points
    /// with each parent plus the wins it shares with that parent.
    pub fn lineage_affinity(&self, v: &Veteran) -> (i32, i32) {
        let me = v.chara_id();
        let mut rel = 0;
        let mut shared = 0;
        let mine: HashSet<i32> = v.win_saddles.iter().copied().collect();
        for p in &v.parents {
            if p.chara_id > 0 && p.chara_id != me {
                rel += self.affinity(&[me, p.chara_id]);
            }
            shared += p.win_saddles.iter().filter(|w| mine.contains(w)).count() as i32;
        }
        (rel, shared)
    }

    pub fn white_name(&self, s: Spark) -> String {
        self.factor_names.get(&s.id).cloned().unwrap_or_else(|| format!("White #{}", s.id))
    }

    pub fn chara_name(&self, id: i32) -> String {
        self.chara_names.get(&id).cloned().unwrap_or_else(|| format!("Uma #{id}"))
    }

    /// Characters whose name matches, for affinity targets typed by name.
    pub fn chara_ids_named(&self, name: &str) -> Vec<i32> {
        let n = normalize(name);
        if let Ok(id) = name.trim().parse::<i32>() {
            return vec![id];
        }
        self.chara_names.iter().filter(|(_, v)| normalize(v) == n).map(|(k, _)| *k).collect()
    }

    /// Sum of relation points of every group containing all of `ids`.
    pub fn affinity(&self, ids: &[i32]) -> i32 {
        if ids.iter().any(|i| *i <= 0) {
            return 0;
        }
        self.relations.iter().filter(|(_, m)| ids.iter().all(|i| m.contains(i))).map(|(p, _)| *p).sum()
    }

    /// The veteran's share of affinity as a parent of `target`:
    /// target+veteran, plus target+veteran+each of its parents.
    pub fn parent_affinity(&self, target: i32, v: &Veteran) -> i32 {
        let me = v.chara_id();
        if target == me {
            return 0;
        }
        let mut a = self.affinity(&[target, me]);
        for p in &v.parents {
            if p.chara_id != target {
                a += self.affinity(&[target, me, p.chara_id]);
            }
        }
        a
    }
}

// ------------------------------------------------------------------ presets

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PositionWeight {
    /// The veteran's own sparks.
    #[serde(rename = "self")]
    pub own: f32,
    /// Its two parents' sparks.
    pub parents: f32,
}
impl Default for PositionWeight {
    fn default() -> Self {
        Self { own: 1.0, parents: 0.5 }
    }
}

/// Points per star for each blue stat.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BlueWeights {
    pub speed: f32,
    pub stamina: f32,
    pub power: f32,
    pub guts: f32,
    pub wit: f32,
}
impl Default for BlueWeights {
    fn default() -> Self {
        Self { speed: 1.0, stamina: 1.0, power: 1.0, guts: 0.4, wit: 0.4 }
    }
}
impl BlueWeights {
    pub fn get(&self, stat: u8) -> f32 {
        [self.speed, self.stamina, self.power, self.guts, self.wit].get(stat as usize - 1).copied().unwrap_or(0.0)
    }
    pub fn get_mut(&mut self, stat: u8) -> Option<&mut f32> {
        match stat {
            1 => Some(&mut self.speed),
            2 => Some(&mut self.stamina),
            3 => Some(&mut self.power),
            4 => Some(&mut self.guts),
            5 => Some(&mut self.wit),
            _ => None,
        }
    }
}

/// Points per star for each pink aptitude.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PinkWeights {
    pub turf: f32,
    pub dirt: f32,
    pub sprint: f32,
    pub mile: f32,
    pub medium: f32,
    pub long: f32,
    pub front: f32,
    pub pace: f32,
    pub late: f32,
    pub end: f32,
}
impl Default for PinkWeights {
    fn default() -> Self {
        Self {
            turf: 1.0,
            dirt: 1.0,
            sprint: 0.6,
            mile: 0.6,
            medium: 0.6,
            long: 0.6,
            front: 0.3,
            pace: 0.0,
            late: 0.0,
            end: 0.3,
        }
    }
}
impl PinkWeights {
    pub fn get_mut(&mut self, code: u8) -> Option<&mut f32> {
        Some(match code {
            11 => &mut self.turf,
            12 => &mut self.dirt,
            21 => &mut self.front,
            22 => &mut self.pace,
            23 => &mut self.late,
            24 => &mut self.end,
            31 => &mut self.sprint,
            32 => &mut self.mile,
            33 => &mut self.medium,
            34 => &mut self.long,
            _ => return None,
        })
    }
    pub fn get(&self, code: u8) -> f32 {
        let mut c = self.clone();
        c.get_mut(code).map(|v| *v).unwrap_or(0.0)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// The veteran only.
    #[serde(rename = "self")]
    Own,
    /// The veteran or either parent.
    #[default]
    Lineage,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Cap {
    /// When the group has fewer than this many of its skills...
    pub if_fewer_than: u32,
    /// ...the veteran can be no better than this grade (by name)...
    pub max_grade: String,
    /// ...and loses this many points.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub penalty: f32,
}

fn is_zero(x: &f32) -> bool {
    *x == 0.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WhiteGroup {
    pub name: String,
    /// Skill name -> points per star, written as a JSON object in order.
    #[serde(with = "skill_map")]
    pub skills: Vec<(String, f32)>,
    /// How many different skills of the group to look for (for display, "3/4").
    pub need: u32,
    /// Where a skill counts as "present" for `need` and `caps`.
    pub scope: Scope,
    /// A skill only counts as present at this many stars or more.
    pub min_stars: u8,
    /// Grade limits when too few skills are present.
    pub caps: Vec<Cap>,
    /// Combo: when 2+ different skills of the group are present, add this
    /// times the summed points of the skills present (so tier 1 skills,
    /// which have more points, give a bigger combo).
    pub combo_bonus: f32,
    /// How fast the combo grows with the skill count: the combo is
    /// `combo_bonus x points present x ((count - 1) / 2) ^ combo_curve`.
    /// 1 = each extra skill adds more than the last; 0 = flat.
    pub combo_curve: f32,
    /// Family stacking: a skill on several of veteran/parent/parent adds
    /// `stack_bonus x its points x average star value x (1 for 2 members,
    /// 3 for all 3)`, on top
    /// of each member's own points. Ignored when only the veteran counts.
    pub stack_bonus: f32,
    /// A shared group (e.g. Generic) has no combo of its own: its skills
    /// join every other group's combo, one level lower (x SHARED_STEP).
    #[serde(default)]
    pub shared: bool,
}
impl Default for WhiteGroup {
    fn default() -> Self {
        Self {
            name: "New group".into(),
            skills: Vec::new(),
            need: 0,
            scope: Scope::Lineage,
            min_stars: 1,
            caps: Vec::new(),
            combo_bonus: 0.0,
            combo_curve: 1.0,
            stack_bonus: 1.0,
            shared: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Affinity {
    /// Umas you plan to train, by name (or character id).
    pub targets: Vec<String>,
    /// Points added per affinity point, using the best target.
    pub weight: f32,
    /// Points per lineage affinity point (relation with its parents + wins
    /// shared with them). Few races means few shared wins.
    pub lineage_weight: f32,
}
impl Default for Affinity {
    fn default() -> Self {
        Self { targets: Vec::new(), weight: 0.0, lineage_weight: 0.05 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SkillWhites {
    /// Count the veteran's own skill whites only, or its parents' too.
    pub scope: Scope,
    pub caps: Vec<Cap>,
}
impl Default for SkillWhites {
    fn default() -> Self {
        Self { scope: Scope::Own, caps: vec![Cap { if_fewer_than: 1, max_grade: "Red".into(), penalty: 60.0 }] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Grade {
    pub name: String,
    /// Scores below this land in this grade (checked in order).
    pub below: f32,
    pub color: [u8; 4],
    /// Badge icon (one of [`BADGE_ICONS`]); empty = by position
    /// (trash, down, question, then warn).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
}

/// A grade above Keep: "Great" for scores of at least `at_least` points,
/// or for the top `at_least`% of the roster when grading by percent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TopGrade {
    pub name: String,
    pub at_least: f32,
    pub color: [u8; 4],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
}

/// Icons a badge can show. "dot" is a plain coloured circle.
pub const BADGE_ICONS: [&str; 8] = ["trash", "warn", "question", "down", "cross", "star", "dot", "flask"];

impl Preset {
    /// Index into [`BADGE_ICONS`] for grade `i`.
    pub fn grade_icon(&self, i: usize) -> usize {
        if let Some(t) = i.checked_sub(self.grades.len() + 1).and_then(|k| self.top_grades.get(k)) {
            let n = if t.icon.is_empty() { "star" } else { t.icon.as_str() };
            return BADGE_ICONS.iter().position(|x| *x == n).unwrap_or(5);
        }
        let name = self.grades.get(i).map(|g| g.icon.as_str()).unwrap_or("");
        if let Some(k) = BADGE_ICONS.iter().position(|n| *n == name) {
            return k;
        }
        match i {
            0 => 0,
            1 => 3,
            2 => 2,
            _ => 1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Preset {
    pub name: String,
    pub description: String,
    pub position_weight: PositionWeight,
    /// Multiplier for a 1★ / 2★ / 3★ spark.
    pub star_values: [f32; 3],
    pub blue: BlueWeights,
    pub pink: PinkWeights,
    pub green: f32,
    /// Points per star for any white *skill* spark, on top of group weights.
    pub white_any: f32,
    /// Points per star for race sparks (G1 wins) and scenario sparks.
    pub white_race: f32,
    pub white_scenario: f32,
    /// Grade caps by how many white skill sparks there are.
    pub skill_whites: SkillWhites,
    /// Per-spark weights by name (whites, races, scenarios, uniques). Each
    /// replaces that spark's type weight above. Points per star.
    #[serde(with = "skill_map")]
    pub spark_weights: Vec<(String, f32)>,
    pub white_groups: Vec<WhiteGroup>,
    pub affinity: Affinity,
    /// Worst first. Scores at or above the last band get no badge ("Keep").
    pub grades: Vec<Grade>,
    pub never_flag_locked: bool,
    pub never_flag_favorited: bool,
    /// Grade limits are percentages of the roster (lowest-scoring first)
    /// instead of points: "below 10" = the bottom 10%. Missing in older
    /// files = points (not the Default preset's setting).
    #[serde(default)]
    pub grade_by_percent: bool,
    /// Grades above Keep, by points (badged too, e.g. a green star).
    #[serde(default)]
    pub top_grades: Vec<TopGrade>,
    /// A parent is used for one running style, so only the best style
    /// group's combo counts in full; the others count this much (0 = not at all).
    pub other_combos: f32,
    /// What the Tachyon's Lab view looks for. Left out of files and share
    /// codes while it's at the defaults.
    #[serde(skip_serializing_if = "Lab::is_default")]
    pub lab: Lab,
    /// Set only by [`Preset::lab_view`]: the rules an upgraded veteran is
    /// scored with. Never saved.
    #[serde(skip)]
    pub lab_base: Option<Box<Preset>>,
}

/// Tachyon's Lab ("Sparks for Science"): a report adds one star, up to 3★, to
/// a blue, pink or green spark a veteran has itself. Each weight says how much
/// taking that spark from 2★ to 3★ is worth, 1 being the best use of a report.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Lab {
    pub blue: BlueWeights,
    pub pink: PinkWeights,
    pub green: f32,
    /// How many veterans get each of [`LAB_GRADES`], best Lab scores first.
    /// Counts, not points: there are only a few reports per event, so what
    /// matters is who comes first on this roster.
    ///
    /// Saved as `counts`: up to 0.5.36 `picks` held three.
    #[serde(rename = "counts")]
    pub picks: [u32; 2],
    /// Good 3★ parents of one spark that are enough. The closer the roster is
    /// to that, the less another one is worth. 0 = never counts against it.
    pub enough: u32,
    pub dirt: DirtLoops,
}

/// Whether the player still wants dirt parents for looping.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum DirtLoops {
    /// Judged from the 3★ dirt parents on the roster, like any other spark.
    #[default]
    Auto,
    /// Dirt stays the top upgrade however many there are.
    Looping,
    /// Finished, or not interested: dirt goes last.
    Done,
}

const DIRT: u8 = 12;
/// Need for a spark the roster has enough of.
const LAB_COVERED: f32 = 0.4;
const LAB_DIRT_DONE: f32 = 0.2;
/// Least need when the upgrade makes the best parent of its spark: enough to
/// keep dirt ahead of a distance.
const LAB_NEW_BEST: f32 = 0.8;
/// Parent strength from which a 3★ counts as one the player already has.
/// and may be Recommended.
const LAB_GOOD_PARENT: f32 = 0.7;
/// Parent strength from which a 1★ spark is worth two reports.
const LAB_GREAT_PARENT: f32 = 0.85;
/// What each of those two reports is worth next to one on a 2★: a pink's
/// inherit chance goes 2% to 5% for two, against 3% to 5% for one.
const LAB_FROM_ONE_STAR: f32 = 0.75;
/// Reports a player gets per event.
const LAB_REPORTS: u8 = 3;

impl Default for Lab {
    fn default() -> Self {
        // G's own weights (2026-12-27), except green, which G didn't list.
        Lab {
            blue: BlueWeights { speed: 0.4, stamina: 0.45, power: 0.45, guts: 0.35, wit: 0.4 },
            pink: PinkWeights {
                turf: 0.8,
                dirt: 1.0,
                sprint: 0.5,
                mile: 0.7,
                medium: 0.6,
                long: 0.6,
                front: 0.35,
                pace: 0.3,
                late: 0.3,
                end: 0.35,
            },
            green: 0.2,
            picks: [10, 15],
            enough: 4,
            dirt: DirtLoops::Auto,
        }
    }
}
impl Lab {
    fn is_default(&self) -> bool {
        *self == Lab::default()
    }

    fn weight(&self, s: Spark) -> f32 {
        match s.kind() {
            SparkKind::Blue(stat) => self.blue.get(stat),
            SparkKind::Pink(code) => self.pink.get(code),
            SparkKind::Green => self.green,
            SparkKind::White => 0.0,
        }
    }
}

/// Lab picks, best first.
pub const LAB_GRADES: [(&str, [u8; 4]); 2] = [("Recommended", [176, 96, 255, 240]), ("Maybe", [70, 150, 250, 240])];

pub const NOT_A_PICK: &str = "Not a pick";

impl Preset {
    /// This preset looking for Tachyon's Lab candidates instead of weak
    /// parents. Skills, scenarios, combos and affinity count as they always
    /// do; the grades are the Lab picks, and everyone else gets no badge.
    pub fn lab_view(&self) -> Preset {
        let mut base = self.clone();
        base.lab_base = None;
        base.grade_by_percent = false;
        base.top_grades.clear();
        base.never_flag_locked = false;
        base.never_flag_favorited = false;
        // Out of reach by points, so only a cap (e.g. "no white skill
        // sparks") can still put a veteran in one of these.
        for g in &mut base.grades {
            g.below = f32::NEG_INFINITY;
        }
        Preset {
            grade_by_percent: false,
            grades: Vec::new(),
            top_grades: LAB_GRADES
                .iter()
                .map(|(name, color)| TopGrade {
                    name: (*name).into(),
                    at_least: f32::INFINITY, // handed out by rank in `score_all`
                    color: *color,
                    icon: "flask".into(),
                })
                .collect(),
            lab_base: Some(Box::new(base)),
            ..self.clone()
        }
    }
}

pub const KEEP: &str = "Keep";

/// A shared group's skill counts this much in other groups' combos
/// (Essential 0.6 -> 0.4, about one level lower).
pub const SHARED_STEP: f32 = 0.67;

/// Combo points for `count` skills of a group whose points add up to `pts`.
pub fn combo_points(g: &WhiteGroup, pts: f32, count: u32) -> f32 {
    if count < 2 {
        return 0.0;
    }
    g.combo_bonus * pts * ((count as f32 - 1.0) / 2.0).powf(g.combo_curve.max(0.0))
}

/// The panel's skill levels (points per star): Bonus, Nice to have, Essential.
pub const SKILL_LEVELS: [(&str, f32); 3] = [("Bonus", 0.25), ("Nice to have", 0.4), ("Essential", 0.6)];

/// The level a skill's points per star come closest to from below, as an index
/// into [`SKILL_LEVELS`]. None if it is worth nothing.
fn skill_level(points: f32) -> Option<usize> {
    let at = SKILL_LEVELS.iter().rposition(|(_, p)| points > p - 1e-3).unwrap_or(0);
    (points > 0.0).then_some(at)
}

impl Preset {
    /// Level of every skill in the white groups, by [`normalize`]d name. A
    /// skill in several groups gets its highest one.
    pub fn skill_levels(&self) -> HashMap<String, usize> {
        let mut out: HashMap<String, usize> = HashMap::new();
        for (name, points) in self.white_groups.iter().flat_map(|g| &g.skills) {
            if let Some(l) = skill_level(*points) {
                let e = out.entry(normalize(name)).or_insert(l);
                *e = l.max(*e);
            }
        }
        out
    }
}

/// Points per star by tier (tier 1 = Essential ... tier 3+ = Bonus).
const TIER_POINTS: [f32; 4] = [0.6, 0.4, 0.25, 0.25];

fn tiered(name: &str, tiers: &[&[&str]]) -> WhiteGroup {
    let mut skills: Vec<(String, f32)> = Vec::new();
    for (t, list) in tiers.iter().enumerate() {
        for s in *list {
            if !skills.iter().any(|(n, _)| normalize(n) == normalize(s)) {
                skills.push(((*s).to_string(), TIER_POINTS[t.min(3)]));
            }
        }
    }
    WhiteGroup { name: name.into(), skills, combo_bonus: 1.0, shared: name == "Generic", ..WhiteGroup::default() }
}

/// J's style groups (2026-12-03).
pub fn default_groups() -> Vec<WhiteGroup> {
    vec![
        tiered(
            "Front",
            &[
                &["Groundwork", "Ignited Spirit WIT", "Prudent Positioning", "Dodging Danger"],
                &["Mad Dash", "Front Runner Corners", "Front Runner Straightaways", "Firm Resolve"],
                &["Fast-Paced", "Early Lead", "Leader's Pride", "Restraint", "Front Runner Savvy", "Focus"],
                &["Speed Eater"],
            ],
        ),
        tiered(
            "Pace",
            &[
                &["Head-On", "Nimble Navigator", "Groundwork"],
                &["Pace Chaser Corners", "Pace Chaser Straightaways", "On the Attack", "Latch On", "My True Strength"],
            ],
        ),
        tiered(
            "Late",
            &[
                &["Slick Surge", "Nimble Navigator", "Pedal to the Metal", "Full Throttle"],
                &[
                    "Late Surger Corners",
                    "Late Surger Straightaways",
                    "1,500,000 CC",
                    "Latch On",
                    "Position Pilfer",
                    "Scramble",
                    "Leap Forward",
                ],
                &["Fearless", "Outer Swell"],
            ],
        ),
        tiered(
            "End",
            &[
                &["Straightaway Spurt", "Nimble Navigator"],
                &["End Closer Corners", "End Closer Straightaways", "Sharp Steps", "Breakin' Out", "Early Start", "Leap Forward"],
                &["Masterful Gambit"],
            ],
        ),
        tiered(
            "Generic",
            &[
                &["Slipstream", "Playtime's Over!", "Tail Held High", "Ramp Up", "Racing Spirit Stamina", "Risky Business", "Uma Stan"],
                &[
                    "Corner Adept",
                    "Straightaway Adept",
                    "Downhill Speedster",
                    "Homestretch Haste",
                    "Racing Spirit Power",
                    "High Speed",
                    "Earth's Blessing",
                ],
            ],
        ),
    ]
}

/// Default preset: bottom 10% Red, next 15% Orange, next 15% Yellow.
pub fn percent_grades() -> Vec<Grade> {
    let mut g = default_grades();
    for (x, b) in g.iter_mut().zip([10.0, 25.0, 40.0]) {
        x.below = b;
    }
    g
}

pub fn default_grades() -> Vec<Grade> {
    vec![
        Grade { name: "Red".into(), below: 8.0, color: [230, 40, 40, 240], icon: String::new() },
        Grade { name: "Orange".into(), below: 12.0, color: [245, 140, 20, 240], icon: String::new() },
        Grade { name: "Yellow".into(), below: 16.0, color: [250, 215, 30, 240], icon: String::new() },
    ]
}

impl Default for Preset {
    fn default() -> Self {
        Preset {
            name: "Default".into(),
            description: "Blues, pinks and whites, with parents at half weight, plus tiered white groups per running style.".into(),
            position_weight: PositionWeight::default(),
            star_values: [1.0, 2.0, 3.0],
            blue: BlueWeights::default(),
            pink: PinkWeights::default(),
            green: 0.3,
            white_any: 0.15,
            white_race: 0.03,
            white_scenario: 0.05,
            skill_whites: SkillWhites::default(),
            spark_weights: Vec::new(),
            white_groups: default_groups(),
            affinity: Affinity::default(),
            grades: percent_grades(),
            never_flag_locked: false,
            never_flag_favorited: false,
            grade_by_percent: true,
            top_grades: Vec::new(),
            other_combos: 0.0,
            lab: Lab::default(),
            lab_base: None,
        }
    }
}

/// The presets shipped with the plugin.
pub fn builtin_presets() -> Vec<Preset> {
    // J's tuned Default (2026-12-04), shipped as is.
    let default: Preset = serde_json::from_str(include_str!("builtin/default.json")).unwrap_or_default();

    // Loopa: whites and the skill groups decide; blues and pinks matter less.
    let mut loopa = Preset {
        name: "Loopa".into(),
        description: "For looping: white skill sparks and the style groups count most, blues and pinks less.".into(),
        white_any: 0.3,
        ..default.clone()
    };
    scale_stats(&mut loopa, 0.5);
    for (_, w) in &mut loopa.spark_weights {
        *w *= 1.5;
    }
    for g in &mut loopa.white_groups {
        for (_, w) in &mut g.skills {
            *w *= 1.5;
        }
        g.combo_bonus *= 1.3;
        g.stack_bonus = 1.5;
    }

    // Casual: a bit more weight on blues and pinks, whites still count.
    let mut casual = Preset {
        name: "Casual".into(),
        description: "Blues and pinks first, with whites and the style groups as a smaller bonus.".into(),
        white_any: 0.12,
        ..default.clone()
    };
    scale_stats(&mut casual, 1.3);
    for (_, w) in &mut casual.spark_weights {
        *w *= 0.6;
    }
    for g in &mut casual.white_groups {
        for (_, w) in &mut g.skills {
            *w *= 0.6;
        }
        g.combo_bonus *= 0.5;
        g.stack_bonus = 0.5;
    }

    vec![default, loopa, casual]
}

fn scale_stats(p: &mut Preset, k: f32) {
    let b = &mut p.blue;
    for w in [&mut b.speed, &mut b.stamina, &mut b.power, &mut b.guts, &mut b.wit] {
        *w *= k;
    }
    let q = &mut p.pink;
    for w in [&mut q.turf, &mut q.dirt, &mut q.sprint, &mut q.mile, &mut q.medium, &mut q.long, &mut q.front, &mut q.pace, &mut q.late, &mut q.end] {
        *w *= k;
    }
}

/// The old "Front loop (4/4 fronts)" preset (no longer shipped; used by tests).
#[cfg(test)]
fn front_loop() -> Preset {
    let mut fronts = Preset {
        name: "Front loop (4/4 fronts)".into(),
        description: "Whites first: the 4 front-runner whites across the veteran and its parents.".into(),
        white_any: 0.1,
        green: 0.1,
        ..Preset::default()
    };
    fronts.blue = BlueWeights { speed: 0.3, stamina: 0.3, power: 0.3, guts: 0.1, wit: 0.1 };
    fronts.pink = PinkWeights { front: 0.3, ..PinkWeights { turf: 0.2, dirt: 0.2, sprint: 0.1, mile: 0.1, medium: 0.1, long: 0.1, front: 0.0, pace: 0.0, late: 0.0, end: 0.0 } };
    fronts.grade_by_percent = false;
    fronts.grades = vec![
        Grade { name: "Red".into(), below: 6.0, color: [230, 40, 40, 240], icon: String::new() },
        Grade { name: "Orange".into(), below: 9.0, color: [245, 140, 20, 240], icon: String::new() },
        Grade { name: "Yellow".into(), below: 12.0, color: [250, 215, 30, 240], icon: String::new() },
    ];
    fronts.white_groups = vec![WhiteGroup {
        name: "4/4 fronts".into(),
        skills: vec![
            ("Groundwork".into(), 1.5),
            ("Dodging Danger".into(), 1.5),
            ("Prudent Positioning".into(), 1.5),
            ("Ignited Spirit WIT".into(), 1.5),
            ("Racing Spirit Stamina".into(), 1.0),
        ],
        need: 4,
        scope: Scope::Lineage,
        min_stars: 1,
        caps: vec![
            Cap { if_fewer_than: 3, max_grade: "Red".into(), penalty: 0.0 },
            Cap { if_fewer_than: 4, max_grade: "Orange".into(), penalty: 0.0 },
        ],
        combo_bonus: 0.0,
        combo_curve: 1.0,
        stack_bonus: 0.0,
        shared: false,
    }];

    fronts
}

/// `skills` is a JSON object (`{"Groundwork": 3}`) whose order is kept.
/// A list of `["name", weight]` pairs is accepted too.
mod skill_map {
    use serde::de::{MapAccess, SeqAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[(String, f32)], s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(v.len()))?;
        for (k, w) in v {
            m.serialize_entry(k, w)?;
        }
        m.end()
    }

    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Vec<(String, f32)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object of skill name to weight")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some((k, w)) = a.next_entry::<String, f32>()? {
                out.push((k, w));
            }
            Ok(out)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(pair) = a.next_element::<(String, f32)>()? {
                out.push(pair);
            }
            Ok(out)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, f32)>, D::Error> {
        d.deserialize_any(V)
    }
}

// ------------------------------------------------------------------ scoring

#[derive(Debug, Clone)]
pub struct Verdict {
    pub trained_id: i32,
    pub score: f32,
    /// Index into `preset.grades`; `grades.len()` means Keep (no badge);
    /// `grades.len() + 1 + i` is `top_grades[i]`.
    pub grade: usize,
    /// Every part of the score, for those who want the numbers.
    pub reasons: Vec<String>,
    /// The few things worth knowing, in plain words.
    pub notes: Vec<Note>,
    /// Lab view: the veteran's own spark a report should go to.
    pub upgrade: Option<Spark>,
}

/// One plain-words point for or against a veteran.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub good: bool,
    pub text: String,
}
impl Note {
    fn good(text: String) -> Note {
        Note { good: true, text }
    }
    fn bad(text: String) -> Note {
        Note { good: false, text }
    }
}

/// "1 skill", "2 skills".
fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

impl Verdict {
    /// Plain Keep (not flagged, not a top grade).
    pub fn is_keep(&self, p: &Preset) -> bool {
        self.grade == p.grades.len()
    }
}

/// Flag grades, Keep, then top grades.
pub fn grade_count(p: &Preset) -> usize {
    p.grades.len() + 1 + p.top_grades.len()
}

pub fn grade_name(p: &Preset, grade: usize) -> &str {
    if let Some(g) = p.grades.get(grade) {
        return &g.name;
    }
    grade
        .checked_sub(p.grades.len() + 1)
        .and_then(|k| p.top_grades.get(k))
        .map(|t| t.name.as_str())
        .unwrap_or(if p.lab_base.is_some() { NOT_A_PICK } else { KEEP })
}

/// Badge colour of a grade; None for Keep.
pub fn grade_rgba(p: &Preset, grade: usize) -> Option<[u8; 4]> {
    if let Some(g) = p.grades.get(grade) {
        return Some(g.color);
    }
    grade.checked_sub(p.grades.len() + 1).and_then(|k| p.top_grades.get(k)).map(|t| t.color)
}

fn grade_index(p: &Preset, name: &str) -> usize {
    let n = normalize(name);
    p.grades.iter().position(|g| normalize(&g.name) == n).unwrap_or(p.grades.len())
}

/// Skill names in a preset that the game doesn't know (typos, other language).
pub fn unknown_skills(p: &Preset, cat: &Catalog) -> Vec<String> {
    if cat.factor_names.is_empty() {
        return Vec::new();
    }
    let known: HashSet<String> = cat.factor_names.values().map(|n| normalize(n)).collect();
    p.white_groups
        .iter()
        .flat_map(|g| g.skills.iter())
        .filter(|(n, _)| !known.contains(&normalize(n)))
        .map(|(n, _)| n.clone())
        .collect()
}

fn key_spark_name(s: Spark) -> &'static str {
    match s.kind() {
        SparkKind::Blue(stat) => BLUE_NAMES[stat as usize - 1],
        SparkKind::Pink(code) => pink_name(code),
        SparkKind::Green => "Green",
        SparkKind::White => "White",
    }
}

/// The good 3★ parents of one spark a player has.
#[derive(Clone, Copy, Default)]
struct LabOwned {
    count: u32,
    /// The strongest of them: its score and place in the roster.
    best: Option<(f32, usize)>,
}
impl LabOwned {
    fn add(&mut self, score: f32, i: usize) {
        self.count += 1;
        if self.best.is_none_or(|(b, _)| score > b) {
            self.best = Some((score, i));
        }
    }
}

/// How much one more 3★ of a spark helps. A family needs several, so having
/// one changes nothing; from there it falls to [`LAB_COVERED`] once there are
/// `enough`. One that would beat the best they have stays worth it.
fn lab_need(lab: &Lab, kind: SparkKind, have: u32, beats_best: bool) -> f32 {
    if kind == SparkKind::Pink(DIRT) {
        match lab.dirt {
            DirtLoops::Auto => {}
            DirtLoops::Looping => return 1.0,
            DirtLoops::Done => return LAB_DIRT_DONE,
        }
    }
    // Every unique is a different skill, so greens don't stand in for each other.
    if lab.enough == 0 || kind == SparkKind::Green {
        return 1.0;
    }
    let covered = if lab.enough == 1 { have as f32 } else { have.saturating_sub(1) as f32 / (lab.enough - 1) as f32 };
    let need = 1.0 - (1.0 - LAB_COVERED) * covered.min(1.0);
    if beats_best {
        need.max(LAB_NEW_BEST)
    } else {
        need
    }
}

/// Lab scores (0-100) for the roster, with the best ones graded by rank.
///
/// Any 2★ spark is a candidate, and on a great parent a 1★ too.
/// Score = what taking the spark to 3★ is worth x how much the roster still
/// needs that spark x how strong the parent is. Strength is the normal score
/// against the roster's top 10%: past that line a parent is simply "good", so
/// the spark decides between good parents, not who has the most skills.
/// Picks are made one at a time, and the first ones, up to the reports there
/// are, count as 3★ the player now has, so they don't all go to one spark.
fn lab_all(p: &Preset, base: &Preset, cat: &Catalog, roster: &[Veteran]) -> Vec<Verdict> {
    let audits: Vec<Verdict> = roster.iter().map(|v| score(base, cat, v)).collect();
    // Held back by the preset, e.g. for having no white skills.
    let capped = |a: &Verdict| a.grade < base.grades.len();
    let mut scores: Vec<f32> = audits.iter().filter(|a| !capped(a)).map(|a| a.score).collect();
    scores.sort_by(|a, b| a.total_cmp(b));
    let strong = percent_cutoff(&scores, 90.0).max(1.0);
    let best = scores.last().copied().unwrap_or(1.0).max(1.0);
    let strength = |a: &Verdict| 0.9 * (a.score / strong).min(1.0) + 0.1 * (a.score / best);

    // Good 3★ parents per spark, which the picks below add to.
    let mut have: HashMap<SparkKind, LabOwned> = HashMap::new();
    for (i, (v, a)) in roster.iter().zip(&audits).enumerate().filter(|(_, (_, a))| !capped(a) && strength(a) >= LAB_GOOD_PARENT) {
        let kinds: HashSet<SparkKind> = v.own.iter().filter(|s| s.stars() == 3 && s.kind() != SparkKind::White).map(|s| s.kind()).collect();
        for k in kinds {
            have.entry(k).or_default().add(a.score, i);
        }
    }
    // A candidate's score with the spark at 3★, to compare with those.
    let upgraded = |i: usize, s: Spark| {
        let per_star = match s.kind() {
            SparkKind::Blue(stat) => base.blue.get(stat),
            SparkKind::Pink(code) => base.pink.get(code),
            _ => 0.0,
        };
        audits[i].score + per_star * (base.star_values[2] - base.star_values[s.stars() as usize - 1]) * base.position_weight.own
    };
    let need = |i: usize, s: Spark, have: &HashMap<SparkKind, LabOwned>| {
        let o = have.get(&s.kind()).copied().unwrap_or_default();
        let beats = o.best.is_some_and(|(b, _)| upgraded(i, s) > b);
        lab_need(&p.lab, s.kind(), o.count, beats)
    };

    let worth = |s: Spark| p.lab.weight(s) * if s.stars() == 1 { LAB_FROM_ONE_STAR } else { 1.0 };
    let candidate = |i: usize, s: Spark| match s.stars() {
        2 => worth(s) > 0.0,
        1 => worth(s) > 0.0 && strength(&audits[i]) >= LAB_GREAT_PARENT,
        _ => false,
    };
    // The best upgrade for one veteran right now: (score, spark).
    let pick = |i: usize, have: &HashMap<SparkKind, LabOwned>| -> Option<(f32, Spark)> {
        if capped(&audits[i]) {
            return None;
        }
        roster[i]
            .own
            .iter()
            .filter(|s| candidate(i, **s))
            .map(|s| (100.0 * worth(*s) * need(i, *s, have) * strength(&audits[i]), *s))
            .filter(|(x, _)| *x > 0.0)
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let keep = p.grades.len();
    let verdict = |i: usize, grade: usize, have: &HashMap<SparkKind, LabOwned>| -> Verdict {
        let (v, a) = (&roster[i], &audits[i]);
        let mut out = Verdict { trained_id: v.trained_id, score: 0.0, grade, reasons: Vec::new(), notes: Vec::new(), upgrade: None };
        let ways: Vec<Spark> = v.own.iter().filter(|s| candidate(i, **s)).copied().collect();
        if ways.is_empty() {
            if v.own.iter().any(|s| s.stars() == 1 && worth(*s) > 0.0) {
                out.reasons.push("only ★ sparks left, which take 2 reports: not strong enough a parent for that".into());
                out.notes.push(Note::bad("Only ★ sparks".into()));
            } else {
                out.reasons.push("no blue, pink or green spark worth a report".into());
                out.notes.push(Note::bad("Nothing to upgrade".into()));
            }
            return out;
        }
        let Some((total, spark)) = pick(i, have) else {
            let why = if capped(a) { a.reasons.first().map(String::as_str).unwrap_or("capped") } else { "scores 0 as a parent" };
            out.reasons.push(format!("{} {}, but held back: {why}", key_spark_name(ways[0]), "★".repeat(ways[0].stars() as usize)));
            out.notes = a.notes.iter().filter(|n| !n.good).cloned().collect();
            return out;
        };
        let name = key_spark_name(spark);
        let owned = have.get(&spark.kind()).copied().unwrap_or_default();
        out.score = total;
        out.upgrade = Some(spark);
        out.reasons.push(format!(
            "upgrade {name} {} to ★★★: worth {:.2} × need {:.2} × parent strength {:.2} ({:.1} pts in the audit)",
            "★".repeat(spark.stars() as usize),
            worth(spark),
            need(i, spark, have),
            strength(a),
            a.score
        ));
        let others: Vec<String> = ways
            .iter()
            .filter(|s| **s != spark)
            .map(|s| format!("{} {}", key_spark_name(*s), "★".repeat(s.stars() as usize)))
            .collect();
        if !others.is_empty() {
            out.reasons.push(format!("could also upgrade: {}", others.join(", ")));
            out.notes.push(Note::good(format!("Could also upgrade {}", others.join(", "))));
        }
        out.reasons.extend(a.reasons.iter().cloned());
        if spark.kind() != SparkKind::Green {
            // Against the best one they have, and how many there are.
            let after = upgraded(i, spark);
            out.notes.push(match owned.best {
                None => Note::good(format!("Your first good {name} ★★★")),
                Some((b, k)) => {
                    let who = cat.chara_name(roster[k].chara_id());
                    let good = after > b;
                    let how = if good { "Better than" } else { "Behind" };
                    Note { good, text: format!("{how} your best {name}, {who} ({after:.0} vs {b:.0} pts)") }
                }
            });
            if owned.count > 1 {
                out.notes.push(Note { good: owned.count < p.lab.enough, text: format!("{} good {name} ★★★ before this one", owned.count) });
            }
        }
        out.notes.extend(a.notes.iter().cloned());
        out
    };

    let mut out: Vec<Option<Verdict>> = vec![None; roster.len()];
    let mut reports = LAB_REPORTS;
    let slots = p.lab.picks.iter().enumerate().flat_map(|(k, n)| std::iter::repeat_n(k, *n as usize));
    for k in slots {
        let next = (0..roster.len())
            .filter(|i| out[*i].is_none())
            // A weak parent is a Maybe at best, however short the list is.
            .filter(|i| k > 0 || strength(&audits[*i]) >= LAB_GOOD_PARENT)
            .filter_map(|i| pick(i, &have).map(|(x, s)| (i, x, s)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((i, _, spark)) = next else { continue };
        out[i] = Some(verdict(i, keep + 1 + k, &have));
        // Past the reports there are, picks are alternatives, not more 3★.
        let cost = 3 - spark.stars();
        if cost <= reports {
            reports -= cost;
            have.entry(spark.kind()).or_default().add(upgraded(i, spark), i);
        } else {
            reports = 0;
        }
    }
    out.into_iter().enumerate().map(|(i, v)| v.unwrap_or_else(|| verdict(i, keep, &have))).collect()
}

pub fn score(p: &Preset, cat: &Catalog, v: &Veteran) -> Verdict {
    if let Some(base) = &p.lab_base {
        return lab_all(p, base, cat, std::slice::from_ref(v)).remove(0);
    }
    let sv = |s: Spark| p.star_values[(s.stars() - 1) as usize];
    let mut score = 0.0f32;
    let (mut blue_stars, mut pink_stars, mut whites, mut races) = (0u32, 0u32, 0u32, 0u32);
    let mut skill_whites = 0u32;

    // Per-spark weights by name override the type weight.
    let overrides: HashMap<String, f32> = p.spark_weights.iter().map(|(n, w)| (normalize(n), *w)).collect();
    let named = |s: Spark, base: f32| -> f32 {
        if overrides.is_empty() {
            return base;
        }
        overrides.get(&normalize(&cat.white_name(s))).copied().unwrap_or(base)
    };

    // Positions: (sparks, weight, is_own)
    let mut positions: Vec<(&[Spark], f32, bool)> = vec![(&v.own, p.position_weight.own, true)];
    for par in &v.parents {
        positions.push((&par.sparks, p.position_weight.parents, false));
    }

    // Group lookup: normalized skill name -> (group index, weight)
    let mut group_of: HashMap<String, Vec<(usize, f32)>> = HashMap::new();
    for (gi, g) in p.white_groups.iter().enumerate() {
        for (name, w) in &g.skills {
            group_of.entry(normalize(name)).or_default().push((gi, *w));
        }
    }
    let mut present: Vec<HashSet<String>> = vec![HashSet::new(); p.white_groups.len()];

    // Which family members (bit 0 = veteran, 1/2 = parents) carry each
    // group skill, for stacking.
    let mut members: Vec<HashMap<String, u8>> = vec![HashMap::new(); p.white_groups.len()];
    // Sum of star values of those copies.
    let mut copy_stars: Vec<HashMap<String, f32>> = vec![HashMap::new(); p.white_groups.len()];
    for (member, (sparks, pw, own)) in positions.iter().enumerate() {
        for &s in sparks.iter() {
            match s.kind() {
                SparkKind::Blue(stat) => {
                    score += p.blue.get(stat) * sv(s) * pw;
                    if *own {
                        blue_stars += s.stars() as u32;
                    }
                }
                SparkKind::Pink(code) => {
                    score += p.pink.get(code) * sv(s) * pw;
                    if *own {
                        pink_stars += s.stars() as u32;
                    }
                }
                SparkKind::Green => score += named(s, p.green) * sv(s) * pw,
                SparkKind::White => {
                    match cat.white_kind(s) {
                        WhiteKind::Race => {
                            score += named(s, p.white_race) * sv(s) * pw;
                            if *own {
                                races += 1;
                            }
                            continue;
                        }
                        WhiteKind::Scenario => {
                            score += named(s, p.white_scenario) * sv(s) * pw;
                            continue;
                        }
                        WhiteKind::Skill => {}
                    }
                    score += named(s, p.white_any) * sv(s) * pw;
                    if *own {
                        whites += 1;
                    }
                    if *own || p.skill_whites.scope == Scope::Lineage {
                        skill_whites += 1;
                    }
                    let key = normalize(&cat.white_name(s));
                    if let Some(gs) = group_of.get(&key) {
                        for &(gi, w) in gs {
                            score += w * sv(s) * pw;
                            let g = &p.white_groups[gi];
                            let in_scope = *own || g.scope == Scope::Lineage;
                            if in_scope && s.stars() >= g.min_stars {
                                present[gi].insert(key.clone());
                                *members[gi].entry(key.clone()).or_default() |= 1u8 << member.min(7);
                                *copy_stars[gi].entry(key.clone()).or_default() += sv(s);
                            }
                        }
                    }
                }
            }
        }
    }

    let mut reasons = Vec::new();
    let mut notes = Vec::new();

    // Affinity: best target.
    if p.affinity.weight != 0.0 && !p.affinity.targets.is_empty() {
        let best = p
            .affinity
            .targets
            .iter()
            .flat_map(|t| cat.chara_ids_named(t))
            .map(|t| (t, cat.parent_affinity(t, v)))
            .max_by_key(|(_, a)| *a);
        if let Some((t, a)) = best {
            score += a as f32 * p.affinity.weight;
            reasons.push(format!("affinity {a} with {}", cat.chara_name(t)));
        }
    }

    // Lineage affinity (target-independent).
    if p.affinity.lineage_weight != 0.0 && !v.parents.is_empty() {
        let (rel, shared) = cat.lineage_affinity(v);
        score += (rel + shared) as f32 * p.affinity.lineage_weight;
        reasons.push(format!("lineage affinity {} ({shared} shared wins)", rel + shared));
    }

    // Caps first; the grade from the score comes once combos and stacks
    // below have been added (before 0.5.22 they were left out of the grade).
    let mut grade = usize::MAX;

    // Too few white skill sparks (race sparks don't count).
    let mut white_penalty = 0.0;
    for c in &p.skill_whites.caps {
        if skill_whites < c.if_fewer_than {
            grade = grade.min(grade_index(p, &c.max_grade));
            white_penalty += c.penalty;
        }
    }
    score -= white_penalty;
    if skill_whites == 0 && !cat.factor_types.is_empty() {
        reasons.insert(0, if white_penalty > 0.0 { format!("no white skill sparks (-{white_penalty:.0})") } else { "no white skill sparks".into() });
    } else if white_penalty > 0.0 {
        reasons.insert(0, format!("only {skill_whites} white skill spark(s) (-{white_penalty:.0})"));
    }

    if !cat.factor_types.is_empty() {
        if skill_whites == 0 {
            notes.push(Note::bad("No white skills".into()));
        } else if white_penalty > 0.0 {
            notes.push(Note::bad(format!("Only {}", plural(skill_whites as usize, "white skill"))));
        }
    }

    // Group caps and descriptions.
    let mut combos: Vec<(f32, String, String)> = Vec::new();
    // Skills that two or three of veteran, parent and parent have.
    let mut repeated: HashSet<String> = HashSet::new();
    for (gi, g) in p.white_groups.iter().enumerate() {
        let have = present[gi].len() as u32;
        if g.need > 0 {
            let missing: Vec<&str> = g
                .skills
                .iter()
                .filter(|(n, _)| !present[gi].contains(&normalize(n)))
                .map(|(n, _)| n.as_str())
                .collect();
            let mut r = format!("{} {}/{}", g.name, have.min(g.need), g.need);
            if have < g.need && !missing.is_empty() {
                r.push_str(&format!(" (missing {})", missing.join(", ")));
            }
            reasons.insert(0, r);
        }
        // Skills of shared groups present here, not already in this group.
        let mut extra = 0u32;
        let mut extra_pts = 0.0f32;
        if !g.shared {
            for (gj, sg) in p.white_groups.iter().enumerate().filter(|(_, x)| x.shared) {
                for (n, w) in &sg.skills {
                    let k = normalize(n);
                    if present[gj].contains(&k) && !present[gi].contains(&k) {
                        extra += 1;
                        extra_pts += w * SHARED_STEP;
                    }
                }
            }
        }
        let count = have + extra;
        // Shared skills only boost a combo the group has started itself.
        if g.combo_bonus > 0.0 && !g.shared && have >= 1 && count >= 2 {
            let pts: f32 =
                g.skills.iter().filter(|(n, _)| present[gi].contains(&normalize(n))).map(|(_, w)| *w).sum::<f32>() + extra_pts;
            let bonus = combo_points(g, pts, count);
            let with = if extra > 0 { format!(" incl. {extra} shared") } else { String::new() };
            let note = plural(count as usize, &format!("{} skill", g.name));
            combos.push((bonus, format!("{} combo: {count} skills{with}", g.name), note));
        }
        if g.stack_bonus > 0.0 && g.scope == Scope::Lineage {
            let mut bonus = 0.0;
            let mut stacked = 0;
            for (name, w) in &g.skills {
                let m = members[gi].get(&normalize(name)).map(|b| b.count_ones()).unwrap_or(0);
                if m >= 2 {
                    stacked += 1;
                    repeated.insert(normalize(name));
                    let avg = copy_stars[gi].get(&normalize(name)).copied().unwrap_or(0.0) / m as f32;
                    bonus += g.stack_bonus * w * avg * (m * (m - 1) / 2) as f32;
                }
            }
            if bonus > 0.0 {
                score += bonus;
                reasons.insert(0, format!("{} family stack: {stacked} skill(s) (+{bonus:.1})", g.name));
            }
        }
        for c in &g.caps {
            if have < c.if_fewer_than {
                grade = grade.min(grade_index(p, &c.max_grade));
                if c.penalty != 0.0 {
                    score -= c.penalty;
                    reasons.insert(0, format!("{} below {} (-{:.0})", g.name, c.if_fewer_than, c.penalty));
                    notes.push(Note::bad(format!("Only {}", plural(have as usize, &format!("{} skill", g.name)))));
                }
            }
        }
    }

    // Best style combo in full, the others at `other_combos`.
    combos.sort_by(|a, b| b.0.total_cmp(&a.0));
    if let Some((_, _, note)) = combos.first() {
        notes.push(Note::good(note.clone()));
    }
    if !repeated.is_empty() {
        notes.push(Note::good(format!("{} repeated in the family", plural(repeated.len(), "skill"))));
    }
    if notes.is_empty() {
        notes.push(Note::bad("Few skills this preset looks for".into()));
    }
    for (i, (bonus, text, _)) in combos.into_iter().enumerate().rev() {
        if i == 0 {
            score += bonus;
            reasons.insert(0, format!("{text} (+{bonus:.1}, best style)"));
        } else if p.other_combos > 0.0 {
            let b = bonus * p.other_combos;
            score += b;
            reasons.insert(0, format!("{text} (+{b:.1})"));
        }
    }

    reasons.push(format!("own: {blue_stars}★ blue, {pink_stars}★ pink, {whites} white skill, {races} race"));

    // Scores don't go below zero (J).
    score = score.max(0.0);

    // Grade from the final score, within any caps.
    grade = grade.min(p.grades.iter().position(|g| score < g.below).unwrap_or(p.grades.len()));

    // Never-flag rules win last.
    if never_flagged(p, v) {
        grade = p.grades.len();
        reasons.insert(0, if v.locked { "locked".into() } else { "favourited".into() });
    }

    // Top grades: the highest one reached, if the veteran is Keep.
    if grade == p.grades.len() {
        if let Some((k, _)) = p
            .top_grades
            .iter()
            .enumerate()
            .filter(|(_, t)| score >= t.at_least)
            .max_by(|a, b| a.1.at_least.total_cmp(&b.1.at_least))
        {
            grade = p.grades.len() + 1 + k;
        }
    }

    Verdict { trained_id: v.trained_id, score, grade, reasons, notes, upgrade: None }
}

pub fn score_all(p: &Preset, cat: &Catalog, roster: &[Veteran]) -> Vec<Verdict> {
    if let Some(base) = &p.lab_base {
        return lab_all(p, base, cat, roster);
    }
    if !p.grade_by_percent {
        return roster.iter().map(|v| score(p, cat, v)).collect();
    }
    let mut q = p.clone();
    q.grade_by_percent = false;
    let (lows, tops) = percent_cutoffs(p, cat, roster);
    for (g, c) in q.grades.iter_mut().zip(lows) {
        g.below = c;
    }
    for (t, c) in q.top_grades.iter_mut().zip(tops) {
        t.at_least = c;
    }
    roster.iter().map(|v| score(&q, cat, v)).collect()
}

/// The badge (colour, index into [`BADGE_ICONS`]) of each veteran that gets one.
pub fn badges(p: &Preset, verdicts: &[Verdict]) -> HashMap<i32, ([u8; 4], usize)> {
    verdicts.iter().filter_map(|v| Some((v.trained_id, (grade_rgba(p, v.grade)?, p.grade_icon(v.grade))))).collect()
}

/// The point limits `p.grades` and `p.top_grades` stand for on this roster.
/// With % grading, grade "below 25" becomes the score 25% of the roster sits
/// below, and top grade "10" becomes the score the top 10% reach.
pub fn percent_cutoffs(p: &Preset, cat: &Catalog, roster: &[Veteran]) -> (Vec<f32>, Vec<f32>) {
    if let Some(base) = &p.lab_base {
        // The lowest score that made it into each pick grade.
        let all = lab_all(p, base, cat, roster);
        let lowest = |g: usize| all.iter().filter(|v| v.grade == g).map(|v| v.score).fold(f32::INFINITY, f32::min);
        return (Vec::new(), (0..p.top_grades.len()).map(|k| lowest(p.grades.len() + 1 + k)).collect());
    }
    if !p.grade_by_percent {
        return (p.grades.iter().map(|g| g.below).collect(), p.top_grades.iter().map(|t| t.at_least).collect());
    }
    let mut q = p.clone();
    q.grade_by_percent = false;
    q.top_grades.clear();
    // Locked (or never-flagged favourite) veterans are always Keep, so they
    // stay out of the count: "bottom 10%" means 10% of the ones that can be flagged.
    let mut scores: Vec<f32> = roster.iter().filter(|v| !never_flagged(p, v)).map(|v| score(&q, cat, v).score).collect();
    scores.sort_by(|a, b| a.total_cmp(b));
    let lows = p.grades.iter().map(|g| percent_cutoff(&scores, g.below)).collect();
    let tops = p
        .top_grades
        .iter()
        .map(|t| if t.at_least <= 0.0 || scores.is_empty() { f32::INFINITY } else { percent_cutoff(&scores, 100.0 - t.at_least) })
        .collect();
    (lows, tops)
}

fn never_flagged(p: &Preset, v: &Veteran) -> bool {
    (p.never_flag_locked && v.locked) || (p.never_flag_favorited && v.favorite_icon != 0)
}

/// Score below which `pct`% of `sorted` lies (nothing for 0, everything for 100).
fn percent_cutoff(sorted: &[f32], pct: f32) -> f32 {
    if sorted.is_empty() || pct <= 0.0 {
        return f32::NEG_INFINITY;
    }
    if pct >= 100.0 {
        return f32::INFINITY;
    }
    let i = ((pct / 100.0) * sorted.len() as f32).floor() as usize;
    sorted[i.min(sorted.len() - 1)]
}

// ------------------------------------------------------------------ share codes

const CODE_PREFIX: &str = "UPA1:";
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn to_share_code(p: &Preset) -> String {
    let json = serde_json::to_vec(p).unwrap_or_default();
    let mut out = String::from(CODE_PREFIX);
    for chunk in json.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

pub fn from_share_code(code: &str) -> Result<Preset, String> {
    let code = code.trim();
    // Plain JSON is accepted too.
    if code.starts_with('{') {
        return serde_json::from_str(code).map_err(|e| format!("not a valid preset: {e}"));
    }
    let body = code.strip_prefix(CODE_PREFIX).ok_or("share codes start with UPA1:")?;
    let mut bytes = Vec::new();
    let vals: Result<Vec<u32>, String> = body
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|c| B64.iter().position(|x| *x == c).map(|p| p as u32).ok_or_else(|| "bad character in code".to_string()))
        .collect();
    let vals = vals?;
    for chunk in vals.chunks(4) {
        if chunk.len() < 2 {
            return Err("code is cut short".into());
        }
        let mut n = 0u32;
        for (i, v) in chunk.iter().enumerate() {
            n |= v << (18 - 6 * i);
        }
        bytes.push((n >> 16) as u8);
        if chunk.len() > 2 {
            bytes.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            bytes.push(n as u8);
        }
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("not a valid preset: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_levels_use_the_highest_group_and_ignore_worthless_skills() {
        let group = |skills: &[(&str, f32)]| WhiteGroup {
            skills: skills.iter().map(|(n, w)| (n.to_string(), *w)).collect(),
            ..Default::default()
        };
        let p = Preset {
            white_groups: vec![
                group(&[("Groundwork", 0.6), ("Early Lead", 0.25), ("Zero", 0.0), ("Custom", 0.5)]),
                group(&[("Groundwork", 0.25), ("Early Lead", 0.4), ("Tiny", 0.1)]),
            ],
            ..Default::default()
        };
        let l = p.skill_levels();
        assert_eq!(l.get("groundwork"), Some(&2));
        assert_eq!(l.get("earlylead"), Some(&1));
        assert_eq!(l.get("custom"), Some(&1));
        assert_eq!(l.get("tiny"), Some(&0));
        assert_eq!(l.get("zero"), None);
    }

    fn cat() -> Catalog {
        let mut c = Catalog::default();
        for (base, n) in [
            (200120, "Groundwork"),
            (200130, "Dodging Danger"),
            (200140, "Prudent Positioning"),
            (200150, "Ignited Spirit WIT"),
            (200990, "Some Other Skill"),
        ] {
            for star in 1..=3 {
                c.factor_names.insert(base * 10 + star, n.into());
            }
        }
        c.chara_names.insert(1001, "Special Week".into());
        c.chara_names.insert(1002, "Silence Suzuka".into());
        c.chara_names.insert(1003, "Tokai Teio".into());
        c.relations = vec![(20, [1001, 1002].into()), (7, [1001, 1002, 1003].into()), (5, [1002, 1003].into())];
        c
    }

    fn vet(own: &[i32], parents: &[&[i32]]) -> Veteran {
        Veteran {
            trained_id: 1,
            card_id: 100201,
            rank_score: 15000,
            own: own.iter().map(|&id| Spark { id }).collect(),
            parents: parents
                .iter()
                .map(|p| Parent { chara_id: 1003, sparks: p.iter().map(|&id| Spark { id }).collect(), ..Default::default() })
                .collect(),
            ..Default::default()
        }
    }

    fn fronts() -> Preset {
        front_loop()
    }

    #[test]
    fn decodes_kinds_and_stars() {
        assert_eq!(Spark { id: 103 }.kind(), SparkKind::Blue(1));
        assert_eq!(Spark { id: 103 }.stars(), 3);
        assert_eq!(Spark { id: 2202 }.kind(), SparkKind::Pink(22));
        assert_eq!(Spark { id: 10010102 }.kind(), SparkKind::Green);
        assert_eq!(Spark { id: 2001201 }.kind(), SparkKind::White);
    }

    #[test]
    fn fronts_counted_across_lineage_and_capped() {
        let p = fronts();
        let c = cat();
        // 2 fronts on self, 1 on a parent -> 3/4 -> capped at Orange
        // even though plenty of whites put the score in Keep range.
        let many_whites: Vec<i32> = [2001202, 2001303, 103, 1103].into_iter().chain([2009903; 30]).collect();
        let v = vet(&many_whites, &[&[2001403]]);
        assert!(v.own.len() > 30);
        let r = score(&p, &c, &v);
        assert_eq!(grade_name(&p, r.grade), "Orange", "{r:?}");
        assert!(r.reasons[0].starts_with("4/4 fronts 3/4"), "{:?}", r.reasons);
        assert!(r.reasons[0].contains("Ignited Spirit WIT"));
        // Fewer than 3 -> Red even with great blues.
        let v = vet(&[2001202, 103, 203, 303, 1103], &[]);
        assert_eq!(grade_name(&p, score(&p, &c, &v).grade), "Red");
    }

    #[test]
    fn self_scope_ignores_parents_for_presence() {
        let mut p = fronts();
        p.white_groups[0].scope = Scope::Own;
        let v = vet(&[2001201, 2001301, 2001401], &[&[2001501]]);
        let r = score(&p, &cat(), &v);
        assert!(r.reasons[0].starts_with("4/4 fronts 3/4"), "{:?}", r.reasons);
    }

    #[test]
    fn four_of_four_with_lots_of_whites_is_keep() {
        let p = fronts();
        let v = vet(&[2001202, 2001302, 2001402, 2001502, 103, 1103], &[&[2001202, 2001302], &[2001402]]);
        let r = score(&p, &cat(), &v);
        assert!(r.is_keep(&p), "{r:?} score {}", r.score);
    }

    #[test]
    fn stat_weights_matter() {
        let mut p = Preset::default();
        p.skill_whites.caps.clear();
        let c = cat();
        let speed = score(&p, &c, &vet(&[103], &[])).score;
        let guts = score(&p, &c, &vet(&[403], &[])).score;
        assert!(speed > guts);
        let turf = score(&p, &c, &vet(&[1103], &[])).score;
        let pace = score(&p, &c, &vet(&[2203], &[])).score;
        assert!(turf > pace);
        assert_eq!(pace, 0.0);
    }

    #[test]
    fn parent_weight_zero_means_parent_only() {
        let mut p = Preset::default();
        p.position_weight.parents = 0.0;
        p.affinity.lineage_weight = 0.0;
        let c = cat();
        assert_eq!(score(&p, &c, &vet(&[103], &[&[203, 303]])).score, score(&p, &c, &vet(&[103], &[])).score);
    }

    #[test]
    fn affinity_uses_veteran_and_its_parents() {
        let c = cat();
        // Veteran Suzuka (1002), parents Teio (1003); target Special Week (1001).
        let v = vet(&[], &[&[], &[]]);
        // Pair groups containing both (20 + 7), then the trio group once per parent.
        assert_eq!(c.parent_affinity(1001, &v), 20 + 7 + 7 + 7);
        let mut p = Preset::default();
        p.affinity = Affinity { targets: vec!["special week".into()], weight: 0.1, lineage_weight: 0.0 };
        p.skill_whites.caps.clear();
        let r = score(&p, &c, &v);
        assert!((r.score - 4.1).abs() < 1e-4, "{}", r.score);
    }

    #[test]
    fn locked_is_never_flagged() {
        let mut p = Preset::default();
        p.never_flag_locked = true;
        let mut v = vet(&[401], &[]);
        v.locked = true;
        assert!(score(&p, &cat(), &v).is_keep(&p));
    }

    #[test]
    fn share_code_round_trip() {
        for p in builtin_presets() {
            let code = to_share_code(&p);
            assert!(code.starts_with("UPA1:"));
            assert_eq!(from_share_code(&code).unwrap(), p);
        }
        let json = serde_json::to_string(&fronts()).unwrap();
        assert_eq!(from_share_code(&json).unwrap(), fronts());
        assert!(from_share_code("UPA1:!!").is_err());
    }

    #[test]
    fn hand_written_json_with_missing_fields_loads() {
        let p: Preset = serde_json::from_str(
            r#"{"name":"Mine","white_groups":[{"name":"Fronts","skills":{"Groundwork":2,"Dodging Danger":3},"need":1}]}"#,
        )
        .unwrap();
        assert_eq!(p.grades.len(), 3);
        assert!(!p.never_flag_locked);
        assert_eq!(p.white_groups[0].min_stars, 1);
        assert_eq!(p.white_groups[0].skills[1], ("Dodging Danger".to_string(), 3.0));
        let back = serde_json::to_string(&p).unwrap();
        assert!(back.contains(r#""skills":{"Groundwork":2.0,"Dodging Danger":3.0}"#), "{back}");
    }

    #[test]
    fn group_combo_adds_bonus_for_two_or_more() {
        let p = Preset::default();
        let one = score(&p, &cat(), &vet(&[2001203], &[&[]]));
        let two = score(&p, &cat(), &vet(&[2001203], &[&[2001303]]));
        let two_no_combo = {
            let mut q = p.clone();
            for g in &mut q.white_groups {
                g.combo_bonus = 0.0;
            }
            score(&q, &cat(), &vet(&[2001203], &[&[2001303]]))
        };
        assert!(two.reasons.iter().any(|r| r.contains("Front combo: 2 skills")), "{:?}", two.reasons);
        assert!(!one.reasons.iter().any(|r| r.contains("combo")));
        // Two Essential skills: combo = 1.0 * (0.6 + 0.6) * (1/2).
        assert!((two.score - two_no_combo.score - 0.6).abs() < 1e-4, "{} {}", two.score, two_no_combo.score);
    }

    #[test]
    fn percent_grades_follow_the_roster() {
        let p = Preset::default();
        assert!(p.grade_by_percent);
        let roster: Vec<Veteran> = (0..20)
            .map(|i| {
                let mut v = vet(&[101 + (i % 3) as i32], &[]);
                v.trained_id = i + 1;
                v.stats = [i; 5];
                v.own = (0..=i).map(|_| Spark { id: 2001203 }).collect();
                v
            })
            .collect();
        let r = score_all(&p, &cat(), &roster);
        let reds = r.iter().filter(|v| v.grade == 0).count();
        let keep = r.iter().filter(|v| v.grade == p.grades.len()).count();
        assert_eq!(reds, 2, "{:?}", r.iter().map(|v| (v.score, v.grade)).collect::<Vec<_>>());
        assert_eq!(keep, 12);
    }

    #[test]
    fn no_white_skills_costs_points() {
        let p = Preset::default();
        let c = cat();
        let none = score(&p, &c, &vet(&[103], &[]));
        assert!(none.reasons[0].contains("-60"), "{:?}", none.reasons);
        assert_eq!(none.score, 0.0, "never below zero");
        assert_eq!(none.grade, 0);
    }

    #[test]
    fn grade_uses_score_with_combos() {
        let mut p = Preset::default();
        p.grade_by_percent = false;
        let v = vet(&[2001203], &[&[2001303]]);
        let s = score(&p, &cat(), &v);
        assert!(s.reasons.iter().any(|r| r.contains("combo")), "{:?}", s.reasons);
        // Put the score exactly between "without combo" and "with combo".
        for g in &mut p.grades {
            g.below = -1000.0;
        }
        p.grades.last_mut().unwrap().below = s.score - 0.1;
        assert!(score(&p, &cat(), &v).is_keep(&p));
        p.grades.last_mut().unwrap().below = s.score + 0.1;
        assert!(!score(&p, &cat(), &v).is_keep(&p));
    }

    #[test]
    fn percent_top_grade_is_top_slice() {
        let mut p = Preset::default();
        p.top_grades = vec![TopGrade { name: "Great".into(), at_least: 10.0, color: [0; 4], icon: String::new() }];
        let roster: Vec<Veteran> = (0..20)
            .map(|i| {
                let mut v = vet(&[101 + (i % 3) as i32], &[]);
                v.trained_id = i + 1;
                v.stats = [i; 5];
                v.own = (0..=i).map(|_| Spark { id: 2001203 }).collect();
                v
            })
            .collect();
        let r = score_all(&p, &cat(), &roster);
        let great = r.iter().filter(|v| v.grade == p.grades.len() + 1).count();
        assert_eq!(great, 2, "{:?}", r.iter().map(|v| (v.score, v.grade)).collect::<Vec<_>>());
    }

    #[test]
    fn old_files_keep_point_grades() {
        let p: Preset = serde_json::from_str(r#"{"name":"Old"}"#).unwrap();
        assert!(!p.grade_by_percent);
    }

    #[test]
    fn builtins_load_and_default_has_great() {
        let b = builtin_presets();
        assert_eq!(b.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Default", "Loopa", "Casual"]);
        assert_eq!(b[0].top_grades[0].name, "Great");
        assert_eq!(b[0].star_values, [1.0, 2.5, 3.5]);
        let mut p = b[0].clone();
        p.grade_by_percent = false;
        p.top_grades[0].at_least = 0.0;
        let r = score(&p, &cat(), &vet(&[103, 2001203], &[]));
        if r.grade >= p.grades.len() {
            assert_eq!(grade_name(&p, r.grade), "Great");
        }
    }

    #[test]
    fn combo_grows_faster_with_each_skill() {
        let g = WhiteGroup { combo_bonus: 1.0, ..WhiteGroup::default() };
        let c = |n: u32| combo_points(&g, 0.6 * n as f32, n);
        let (d3, d4, d5) = (c(3) - c(2), c(4) - c(3), c(5) - c(4));
        assert!(d4 > d3 && d5 > d4, "{d3} {d4} {d5}");
    }

    #[test]
    fn family_stacking_rewards_the_same_skill_on_more_members() {
        let p = Preset::default();
        let on_two = score(&p, &cat(), &vet(&[2001203], &[&[2001203], &[]]));
        let on_three = score(&p, &cat(), &vet(&[2001203], &[&[2001203], &[2001203]]));
        assert!(on_two.reasons.iter().any(|r| r.contains("family stack")), "{:?}", on_two.reasons);
        let s2 = on_two.reasons.iter().find(|r| r.starts_with("Front family")).unwrap().clone();
        let s3 = on_three.reasons.iter().find(|r| r.starts_with("Front family")).unwrap().clone();
        // 3★ copies: x3 star value.
        assert!(s2.contains("+1.8") && s3.contains("+5.4"), "{s2} / {s3}");
    }

    #[test]
    fn only_best_style_combo_counts() {
        let mut p = Preset::default();
        // Groundwork is in Front and Pace in the default groups.
        let v = vet(&[2001203, 2001303, 2001403], &[]);
        let r = score(&p, &cat(), &v);
        let combos: Vec<_> = r.reasons.iter().filter(|x| x.contains("combo")).collect();
        assert_eq!(combos.len(), 1, "{:?}", r.reasons);
        assert!(combos[0].contains("best style"));
        p.other_combos = 1.0;
        let all = score(&p, &cat(), &v);
        assert!(all.score >= r.score);
    }

    #[test]
    fn shared_group_joins_style_combos() {
        let mut p = Preset::default();
        p.white_groups = vec![
            WhiteGroup { name: "Front".into(), skills: vec![("Groundwork".into(), 0.6)], combo_bonus: 1.0, stack_bonus: 0.0, ..WhiteGroup::default() },
            WhiteGroup { name: "Generic".into(), skills: vec![("Dodging Danger".into(), 0.6)], combo_bonus: 1.0, stack_bonus: 0.0, shared: true, ..WhiteGroup::default() },
        ];
        let r = score(&p, &cat(), &vet(&[2001203, 2001303], &[]));
        assert!(r.reasons.iter().any(|x| x.starts_with("Front combo: 2 skills incl. 1 shared")), "{:?}", r.reasons);
        assert!(!r.reasons.iter().any(|x| x.starts_with("Generic combo")));
    }

    #[test]
    fn shared_skills_alone_make_no_combo() {
        let mut p = Preset::default();
        p.white_groups = vec![
            WhiteGroup { name: "End".into(), skills: vec![("Groundwork".into(), 0.6)], combo_bonus: 1.0, stack_bonus: 0.0, ..WhiteGroup::default() },
            WhiteGroup {
                name: "Generic".into(),
                skills: vec![("Dodging Danger".into(), 0.6), ("Prudent Positioning".into(), 0.6)],
                combo_bonus: 1.0,
                stack_bonus: 0.0,
                shared: true,
                ..WhiteGroup::default()
            },
        ];
        let r = score(&p, &cat(), &vet(&[2001303, 2001403], &[]));
        assert!(!r.reasons.iter().any(|x| x.contains("combo")), "{:?}", r.reasons);
    }

    #[test]
    fn unknown_skill_names_are_reported() {
        let mut p = fronts();
        p.white_groups[0].skills.push(("Grondwork".into(), 1.0));
        let u = unknown_skills(&p, &cat());
        assert!(u.contains(&"Grondwork".to_string()));
        assert!(u.contains(&"Racing Spirit Stamina".to_string()));
    }

    #[test]
    fn race_only_whites_are_capped() {
        let mut c = cat();
        // 1000101-3 = a G1 race spark; 2001201 stays a skill (unknown type).
        for st in 1..=3 {
            c.factor_types.insert(1000100 + st, 5);
            c.factor_names.insert(1000100 + st, "Satsuki Sho".into());
        }
        let p = Preset::default();
        // Strong blues/pinks, plenty of race sparks, no skill whites.
        let v = vet(&[103, 1103, 1000103, 1000103, 1000102], &[&[203, 1203], &[303, 3303]]);
        let r = score(&p, &c, &v);
        assert_eq!(grade_name(&p, r.grade), "Red", "{r:?}");
        assert!(r.reasons.iter().any(|x| x.contains("no white skill")));
        assert_eq!(r.notes, [Note::bad("No white skills".into())]);
        // One skill white lifts the cap.
        let v2 = vet(&[103, 1103, 2001201], &[&[203, 1203], &[303, 3303]]);
        assert!(score(&p, &c, &v2).grade >= r.grade);
    }

    #[test]
    fn shared_wins_add_lineage_affinity() {
        let c = cat();
        let mut v = vet(&[], &[&[], &[]]);
        v.win_saddles = vec![1, 2, 3, 4];
        v.parents[0].win_saddles = vec![1, 2, 9];
        v.parents[1].win_saddles = vec![4];
        let (_, shared) = c.lineage_affinity(&v);
        assert_eq!(shared, 3);
    }

    /// Grades by a fixed Groundwork family, so the 2★ spark decides.
    fn lab_verdict(own: &[i32]) -> Verdict {
        let p = builtin_presets()[0].lab_view();
        let mut all = own.to_vec();
        all.extend([2001203, 2001303, 2001403, 2001503]);
        let fam: &[i32] = &[2001203, 2001303, 2001403, 2001503];
        score(&p, &cat(), &vet(&all, &[fam, fam]))
    }

    #[test]
    fn lab_prefers_two_star_dirt() {
        // Dirt, Turf, Mile, Medium, Stamina, Speed, green.
        let order = [1202, 1102, 3202, 3302, 202, 102, 10010102].map(|id| lab_verdict(&[id]).score);
        assert!(order.windows(2).all(|w| w[0] > w[1]), "{order:?}");
        // The best of several 2★ sparks is the one to upgrade.
        let r = lab_verdict(&[102, 1202]);
        assert!(r.reasons[0].starts_with("upgrade Dirt"), "{:?}", r.reasons);
        assert_eq!(r.reasons[1], "could also upgrade: Speed ★★");
        assert_eq!(r.upgrade.map(|s| s.kind()), Some(SparkKind::Pink(12)));
    }

    const FAM: &[i32] = &[2001203, 2001303, 2001403, 2001503];

    /// Which spark each veteran is picked for, best first. Every veteran has
    /// the same skills, so only the sparks differ.
    fn lab_order(p: &Preset, own: &[i32]) -> Vec<String> {
        let roster: Vec<Veteran> = own.iter().map(|id| vet(&[*id, 2001203, 2001303, 2001403, 2001503], &[FAM, FAM])).collect();
        let mut r = score_all(&p.lab_view(), &cat(), &roster);
        r.retain(|v| v.upgrade.is_some());
        r.sort_by(|a, b| b.score.total_cmp(&a.score));
        r.iter().map(|v| key_spark_name(v.upgrade.unwrap()).to_string()).collect()
    }

    #[test]
    fn lab_moves_on_once_dirt_is_covered() {
        let mut p = builtin_presets()[0].clone();
        let two = [1202, 3302, 202, 302];
        assert_eq!(lab_order(&p, &two)[0], "Dirt");
        // Four good 3★ dirt parents already: distance, then Stamina/Power.
        let covered: Vec<i32> = [1203; 4].into_iter().chain(two).collect();
        let order = lab_order(&p, &covered);
        assert_eq!((order[0].as_str(), order[3].as_str()), ("Medium", "Dirt"), "{order:?}");
        // The player's word beats the roster, both ways.
        p.lab.dirt = DirtLoops::Looping;
        assert_eq!(lab_order(&p, &covered)[0], "Dirt");
        p.lab.dirt = DirtLoops::Done;
        assert_eq!(lab_order(&p, &two)[3], "Dirt");
    }

    #[test]
    fn lab_spreads_reports_over_sparks() {
        let mut p = builtin_presets()[0].clone();
        let two = [1202, 1202, 1202, 1202, 3202];
        // A loop needs several dirt parents; a fourth waits for the distance.
        assert_eq!(lab_order(&p, &two), ["Dirt", "Dirt", "Dirt", "Mile", "Dirt"]);
        // One good 3★ dirt already doesn't change who's first.
        assert_eq!(lab_order(&p, &[1203, 1202, 3302]), ["Dirt", "Medium"]);
        p.lab.dirt = DirtLoops::Looping;
        assert_eq!(lab_order(&p, &two), ["Dirt", "Dirt", "Dirt", "Dirt", "Mile"]);
    }

    #[test]
    fn lab_compares_with_the_best_parent_of_that_spark() {
        let p = builtin_presets()[0].lab_view();
        let strong = |id: i32| vet(&[id, 2001203, 2001303, 2001403, 2001503], &[FAM, FAM]);
        // The same family with 1★ copies on one side: good, but behind.
        let lesser = |id: i32| vet(&[id, 2001203, 2001303, 2001403, 2001503], &[FAM, &[2001201, 2001301, 2001401, 2001501]]);
        // Dirt is covered, but this one would be the best of them.
        let r = score_all(&p, &cat(), &[lesser(1203), lesser(1203), lesser(1203), lesser(1203), strong(1202), strong(3302)]);
        assert!(r[4].score > r[5].score, "{:?} {:?}", r[4].reasons, r[5].reasons);
        assert!(r[4].notes[0].good && r[4].notes[0].text.starts_with("Better than your best Dirt, "), "{:?}", r[4].notes);
        // Behind the best of them: the distance goes first.
        let r = score_all(&p, &cat(), &[strong(1203), strong(1203), strong(1203), strong(1203), lesser(1202), strong(3302)]);
        assert!(r[4].score < r[5].score);
        assert!(!r[4].notes[0].good && r[4].notes[0].text.starts_with("Behind your best Dirt, "), "{:?}", r[4].notes);
    }

    #[test]
    fn lab_one_star_only_on_great_parents() {
        let p = builtin_presets()[0].lab_view();
        let strong = |id: i32| vet(&[id, 2001203, 2001303, 2001403, 2001503], &[FAM, FAM]);
        let weak = |id: i32| vet(&[id, 2001203], &[]);
        let r = score_all(&p, &cat(), &[strong(1201), strong(1202), strong(3202), weak(1201), weak(1202)]);
        let names: Vec<&str> = r.iter().map(|v| grade_name(&p, v.grade)).collect();
        // Two reports for a 1★ dirt: behind a 2★ dirt, ahead of a 2★ Mile.
        assert_eq!(names, ["Recommended", "Recommended", "Recommended", NOT_A_PICK, "Maybe"]);
        assert!(r[1].score > r[0].score && r[0].score > r[2].score, "{:?}", r.iter().map(|v| v.score).collect::<Vec<_>>());
        assert_eq!(r[0].upgrade, Some(Spark { id: 1201 }));
        assert!(r[3].reasons[0].contains("2 reports"), "{:?}", r[3].reasons);
    }

    #[test]
    fn lab_settings_from_0_5_36_still_load() {
        let p: Preset = serde_json::from_str(r#"{"name":"Mine","lab":{"green":0.7,"picks":[3,7,15]}}"#).unwrap();
        assert_eq!((p.lab.green, p.lab.picks), (0.7, [10, 15]));
    }

    #[test]
    fn lab_weak_parents_neither_win_nor_count_as_covered() {
        let p = builtin_presets()[0].lab_view();
        let fam: &[i32] = &[2001203, 2001303, 2001403, 2001503];
        let strong = |id: i32| vet(&[id, 2001203, 2001303, 2001403, 2001503], &[fam, fam]);
        let weak = |id: i32| vet(&[id, 2009901], &[]);
        // A strong Medium beats a weak dirt.
        let r = score_all(&p, &cat(), &[strong(3302), weak(1202)]);
        assert!(r[0].score > r[1].score, "{} {}", r[0].score, r[1].score);
        // Weak 3★ dirt parents don't lower the need for a good one.
        let r = score_all(&p, &cat(), &[strong(1202), weak(1203), weak(1203), weak(1203), weak(1203)]);
        assert!(r[0].reasons[0].contains("need 1.00"), "{:?}", r[0].reasons);
    }

    #[test]
    fn lab_skips_three_star_sparks_and_weak_parents() {
        let p = builtin_presets()[0].lab_view();
        let roster = [
            vet(&[103, 2001203], &[]),
            // A 2★ on a parent can't be upgraded through this veteran.
            vet(&[1203, 2001203], &[&[1202], &[]]),
            // 2★ dirt, but no white skills.
            vet(&[1202, 103], &[]),
            vet(&[1202, 2001203], &[]),
        ];
        let r = score_all(&p, &cat(), &roster);
        let names: Vec<&str> = r.iter().map(|v| grade_name(&p, v.grade)).collect();
        assert_eq!(names, [NOT_A_PICK, NOT_A_PICK, NOT_A_PICK, "Maybe"]);
        assert!(r[2].reasons[0].contains("held back"), "{:?}", r[2].reasons);
    }

    #[test]
    fn lab_grades_go_by_rank() {
        let mut p = builtin_presets()[0].clone();
        p.lab.picks = [3, 1];
        let p = p.lab_view();
        // Same veteran with a different 2★ spark: green, speed, mile, turf, dirt.
        let roster = [10010102, 102, 3202, 1102, 1202].map(|id| vet(&[id, 2001203, 2001303], &[]));
        let r = score_all(&p, &cat(), &roster);
        let names: Vec<&str> = r.iter().map(|v| grade_name(&p, v.grade)).collect();
        assert_eq!(names, [NOT_A_PICK, "Maybe", "Recommended", "Recommended", "Recommended"]);
        let (_, tops) = percent_cutoffs(&p, &cat(), &roster);
        assert_eq!(tops, [r[2].score, r[1].score]);
    }

    #[test]
    fn lab_badges_use_the_flask_and_locked_veterans_count() {
        let mut p = builtin_presets()[0].clone();
        p.never_flag_locked = true;
        let p = p.lab_view();
        let mut v = vet(&[1202, 2001203], &[]);
        v.locked = true;
        let r = &score_all(&p, &cat(), &[v])[0];
        assert_eq!(grade_name(&p, r.grade), "Recommended");
        assert_eq!(BADGE_ICONS[p.grade_icon(r.grade)], "flask");
        assert_eq!(grade_rgba(&p, r.grade), Some(LAB_GRADES[0].1));
    }

    #[test]
    fn lab_flask_replaces_the_audit_badge_of_picks_only() {
        let p = builtin_presets()[0].clone();
        let mut roster = [vet(&[1202, 2001203], &[]), vet(&[1203, 2001203], &[])];
        roster[1].trained_id = 2;
        let audit = badges(&p, &score_all(&p, &cat(), &roster));
        assert_eq!((BADGE_ICONS[audit[&1].1], BADGE_ICONS[audit[&2].1]), ("trash", "trash"));
        let view = p.lab_view();
        let mut both = audit.clone();
        both.extend(badges(&view, &score_all(&view, &cat(), &roster)));
        assert_eq!(BADGE_ICONS[both[&1].1], "flask");
        assert_eq!(both[&2], audit[&2]);
    }

    #[test]
    fn lab_settings_are_saved_only_when_changed() {
        let mut p = Preset::default();
        assert!(!serde_json::to_string(&p).unwrap().contains("\"lab"));
        p.lab.pink.dirt = 0.5;
        assert_eq!(from_share_code(&to_share_code(&p)).unwrap(), p);
    }

    #[test]
    fn spark_weight_overrides_type_weight() {
        let c = cat();
        let mut p = Preset::default();
        p.position_weight.parents = 0.0;
        p.affinity.lineage_weight = 0.0;
        let name = c.white_name(Spark { id: 2001201 });
        let base = score(&p, &c, &vet(&[2001201], &[])).score;
        p.spark_weights = vec![(name, 2.0)];
        let boosted = score(&p, &c, &vet(&[2001201], &[])).score;
        assert!(boosted > base + 1.0, "{base} {boosted}");
    }
}
