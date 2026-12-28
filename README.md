# ParentAuditor (Hachimi-Edge plugin)

Scores your veteran umas as parents and marks the weak ones in the in-game
**Veteran Roster** with a coloured badge. A panel in its own window (move it,
resize it, keep it beside the game) lists everything it flagged and why, and
lets you tune the scoring.

It never deletes anything, never changes your account data, and never connects to
the internet. Deleting stays a manual step in the game.

## Install (Windows)

0. Download `parentauditor-vX.Y.Z.zip` from the
   [Releases](https://github.com/JustWastingTime/ParentAuditor/releases) page and unzip it.
1. Copy **both** `parentauditor.dll` and `parentauditor_panel.exe` into the
   `hachimi` folder inside your game folder (the folder that holds Hachimi's
   `config.json`). Keep them side by side.
2. Add it to `load_libraries` in `hachimi/config.json`:
   ```json
   "load_libraries": ["hachimi\\parentauditor.dll"]
   ```
   Keep any plugins that are already listed and add this one as another entry.
3. Start the game. Open the Hachimi menu, find the **ParentAuditor** section and
   press **Open ParentAuditor panel**. Then close the Hachimi menu: the panel is
   a normal window, so the game keeps your keyboard and mouse.

**Upgrading from "Uma Parent Audit" (0.5.0 or older):** replace
`hachimi\\uma_parent_audit.dll` with `hachimi\\parentauditor.dll` in
`load_libraries`, then delete `uma_parent_audit.dll` and
`uma_parent_audit_panel.exe`. On first start the plugin copies your old
settings (`uma_parent_audit.json`) and presets (`uma_parent_audit/presets/`)
to the new names. The old files are left alone, so you can delete them once
everything looks right.

To remove the plugin, delete its line from `load_libraries`. To keep the panel but drop the hook, untick *Show badges* (see below).

## Using it

Your veterans are read **automatically in the background** once you're logged
in, a few at a time (about 3 ms every tenth of a second), so the game doesn't
stutter. The panel's top bar shows progress. After that the plugin only looks
for changes, and re-reads everything every 90 seconds to pick up locks and
favourites. **Re-scan** does that at once.

The panel is a separate program: if it ever has a problem, the game is not
affected. It closes by itself when the game closes. It stays above
the game until you click the pin icon (use windowed or borderless mode). If the panel exe is missing,
the Hachimi menu falls back to a small in-menu version.

The plugin scores each veteran with a **preset**: a set of weights you can tune,
save and share. The total picks a **colour grade** (by default Red, Orange,
Yellow, or Keep with no badge).

* **Results**: your flagged umas as a grid of icons, one block per grade, with the same
  badge as in the game and their blue, pink and green sparks. Click a grade to filter,
  search by uma or spark, and sort like the game (date acquired, evaluation, stats, fans,
  name) in either direction. Click an uma for a few plain-words reasons and all of its and
  its parents' sparks: skills are coloured by their level in the active preset
  (Essential, Nice to have, Bonus; grey = not in it), listed in the game's order, and a dot marks
  each parent that has the skill too. The full scoring is under *Score breakdown*.
  Switch to **Tachyon's Lab** at the top to see which veterans deserve a spark
  upgrade from the *Sparks for Science* event instead (see below).
  Portraits are never downloaded. While the game shows your veterans, the plugin copies
  each costume's portrait once, a few a second, to `hachimi/parentauditor/icons/`.
  Scroll through your Veteran list once to fill the grid. The panel also uses the ones in
  `icons/chara/` in the game's data folder, where some other uma tools put them. If
  only another costume's picture is there, it is shown dimmed; with none at all, the uma
  shows its initials.
* **Preset**: edit the active preset; changes preview instantly and are saved
  and picked up by the game within a second.
* **Spark weights**: every white skill, race, scenario and unique spark in the
  game, each with its own weight (overrides the type weight), plus how many of
  your veterans have it.
* **Share**: copy a share code, or paste one to import.
* **Badges**: on/off switches for badges and for saving portraits, which screens get badges (Veteran list and
  Transfer list by default), badge position, hook status and diagnostics.

### What a preset weighs

| Part | What it does |
| --- | --- |
| Veteran vs. parents | How much the veteran's own sparks count, and how much its parents' do. Parents at 0 = only the veteran counts; at 1 = the whole lineage counts equally. |
| Star values | What a 1★, 2★ and 3★ spark are worth (default 1, 2, 3). |
| Blue sparks | Points per star for each stat, e.g. Speed/Stamina/Power above Guts/Wit. |
| Pink sparks | Points per star for each aptitude, e.g. Turf/Dirt highest, Pace/Late at 0. |
| Green, whites | Points per star for the unique spark, for each white **skill** spark, and (separately, low by default) for race sparks (G1 wins) and scenario sparks. |
| Too few skill whites | Grade caps by number of white skill sparks; by default a veteran with none is Red at best. Race sparks don't count. |
| White groups | Named lists of whites, each with its own points. A group can look for "N of these" (shown as 3/4) and can **cap the grade**: e.g. fewer than 3 = Red at best, fewer than 4 = Orange at best. You choose whether parents' whites count towards the group. A **combo bonus** adds points when 2+ different skills of a group are in the legacy, growing faster with each extra skill (combo x points present x (count-1)/2). A **family stack** bonus adds more when the same skill is on 2 or all 3 of veteran/parent/parent. The **Default** preset ships Front, Pace, Late, End and Generic groups with tiered points. |
| Affinity | *Lineage affinity*: the veteran's affinity with its own parents plus the G1 wins it shares with them (few races = few shared wins = low). Optional bonus per affinity point with umas you plan to train. |
| Colour grades | Score limits, colours and badge icon (trash, warn, question, down, cross, star, dot, flask). Above the last limit = Keep, no badge. |
| Never flag | Locked and favourited veterans are always Keep. |

Built-in presets: **Default** (balanced, with Front/Pace/Late/End/Generic skill groups), **Loopa** (whites and skill groups first, blues and pinks less) and **Casual** (blues and pinks first). Each skill in a group is set to Bonus, Nice to have or Essential.

### Tachyon's Lab picks

A report from Agnes Tachyon's *Sparks for Science* event adds one star, up to 3★, to a
blue, pink or green spark of a veteran. The Lab view grades with the preset you
already use, so skills, scenario sparks, combos and affinity count the same, but it
only looks at veterans with a 2★ blue, pink or green spark of their own. A really strong
parent (around your top 10%) can also be picked for a 1★ spark, which takes 2 reports:

`Lab score = worth of the upgrade × how much you still need it × strength of the parent`

* **Worth**: Dirt 1.0, Turf 0.8, Mile 0.7, Medium/Long 0.6, Sprint 0.5, Stamina/Power
  0.45, Speed/Wit 0.4, Guts/Front/End 0.35, Pace/Late 0.3, green 0.2.
  From 1★ it counts for 0.75 of that, because each of the 2 reports does less.
* **Need**: a family needs several parents with the same spark, so having one good 3★
  changes nothing. After that it drops from 1.0 to 0.4 at 4 good ones. An uma that would
  become your best parent for that spark keeps at least 0.8. The details show the comparison.
  The first picks (3 reports) count as ones you now have, so they get spread over sparks.
* **Strength**: the normal score compared with your top 10%. Above that line it adds
  very little, so between good parents the spark decides.

**Dirt loops** on the Results tab overrules the need for Dirt: *Still looping* keeps it
first, and *Done / don't care* puts it last (0.2).

Up to 10 are **Recommended**, as long as they're decent parents (about 70% of your top 10%
line), and the next 15 are **Maybe**. All of it can be changed under *Tachyon's Lab picks* on the Preset tab.

In the game, picks get a flask badge and everyone else keeps their audit badge. An uma
that qualifies for both shows the flask. This doesn't depend on which view is open in
the panel. Untick *Show Tachyon's Lab flasks* on the Badges tab when no event is running.
It uses the same single hook, and the extra scoring runs in the background.
After you use a report, press **Re-scan**.

### Sharing presets

* **Copy code** (Share tab) puts a one-line code starting `UPA1:` on your clipboard.
* **Import** adds a preset from a share code, or from plain preset JSON.
* Every preset is also a readable JSON file in `hachimi/parentauditor/presets/`,
  so you can edit one by hand or keep a collection in a repo. Skills are written
  by name, e.g. `"skills": {"Groundwork": 1.5, "Dodging Danger": 1.5}`. If a name
  doesn't match the game, the Results tab says so.

Skill names, uma names and affinity tables are read from the game's own master
data, so names match your game's language.

## How the hook is kept safe

The badges need one hook, on the game method that fills a roster icon.

* **Found, not hard-coded.** In the background, a little at a time, the plugin
  scans the game for UI methods that receive a veteran (directly, or inside an
  object that holds one). Methods from other screens (Team Trials, races,
  rentals, friends...) are never picked automatically. It only accepts an instance method on a
  Unity UI component that returns nothing, takes at most 5 parameters and has
  no float or struct parameters, so passing the arguments through is exact. If a
  game update renames things, nothing matches and **no hook is installed**.
  The panel keeps working and only the badges are off.
* **The game's code runs first, untouched**, with exactly the same arguments.
* **Then everything is checked** before anything is drawn: is this really that
  icon class, and is that really a veteran? Errors are caught. After 5
  errors the hook stops doing anything for the rest of the session.
* **The only change is visual**: one child object named `ParentAuditor_Badge` under the
  icon, which ignores clicks.
* **Kill switch**: untick *Show badges* and the hook goes idle at once. If it is
  still off at the next start, no hook is installed at all.
* **Portraits**: the hook only notes which icon shows a costume that isn't saved yet. The
  copy is made a moment later, a few per second at most, and only reads the picture. It stops for the
  session after 3 errors or 3 slow copies.
* Code running inside the hook never waits on a lock, so it can't stall the game's main thread.

If the automatic pick finds no confident match, the Badges tab says so. The
list of possible methods, plus every method of roster-looking UI classes, is
written to `hachimi/parentauditor_candidates.txt` and shown under
*Diagnostics*, where you can pick one and restart to apply it. **If badges don't
show, send that file**: it is what's needed to aim the hook at the right icon.

## If something goes wrong

* The plugin writes its own log to `hachimi/parentauditor.log`. Send that
  file along with `hachimi/parentauditor_candidates.txt`.
* For Hachimi's own log, set `"enable_file_logging": true` in
  `hachimi/config.json`. It writes `hachimi.log` in the game folder and starts a
  new one each launch, so copy it **before** starting the game again.
* To rule the plugin out, remove its line from `load_libraries` and restart.

## Building

```
rustup target add x86_64-pc-windows-gnu   # plus mingw-w64
cargo test
cargo build --release --target x86_64-pc-windows-gnu --workspace
```

The panel (`panel/`) is an egui app that reads `hachimi/parentauditor/panel/state.json`
(written by the plugin) and writes presets and settings back as plain files.

Needs Hachimi-Edge with plugin API v3 (`hachimi_init_v3`).
