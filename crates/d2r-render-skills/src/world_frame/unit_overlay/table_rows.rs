//! Overlay rows that only repurposed or mod-added skills use: the skills' own overlays and those of the states they name.
//! They join the listed rows ([`super::OVERLAY_ASSETS`], [`super::HOLDS`]) with IDs and paths from the active tables.
use super::{OverlayAsset, HOLDS, OVERLAY_ASSETS};
use crate::map_particles::cast::{tsv_rows, SKILLS_TXT};
use crate::map_particles::castapi::castoverlay::OVERLAY_TXT;
use crate::map_particles::generic::client_do_func;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

const STATES_TXT: &str = "data/global/excel/states.txt";
/// Asset IDs of these rows: `TABLE | HELD (loops) | row ID`, apart from the listed rows (row IDs) and the made-up ones (0xFExx).
const TABLE: u16 = 0x4000;
const HELD: u16 = 0x2000;
const SKILL_OVERLAYS: [&str; 8] = ["castoverlay", "srvoverlay", "tgtoverlay", "sumoverlay", "prgoverlay", "cltoverlaya", "cltoverlayb", "ItemCastOverlay"];
const SKILL_STATES: [&str; 6] = ["aurastate", "auratargetstate", "passivestate", "State1", "State2", "State3"];
const STATE_LOOPS: [&str; 4] = ["overlay1", "overlay2", "overlay3", "overlay4"];

/// The cltdofunc that draws the skill's cast overlay itself (75, screen shake).
const CLIENT_PLAYS_CAST_OVERLAY: u32 = 75;

type Row = BTreeMap<String, String>;

/// The rows added by the active tables.
#[derive(Debug, Default)]
pub struct TableRows {
    once: Vec<OverlayAsset>,
    held: Vec<OverlayAsset>,
    skills: BTreeMap<u32, SkillOverlays>,
}

/// The one-shot asset IDs one skill's client casts play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillOverlays {
    /// `castoverlay` of an ordinary cast.
    pub cast: Option<u16>,
    /// The caster overlay of an item-effect cast: `ItemCastOverlay`, else `castoverlay`.
    pub item: Option<u16>,
    /// `tgtoverlay`, on the cast's target.
    pub target: Option<u16>,
    /// `prgoverlay` of `cltstfunc` 15, `cltoverlaya` of `cltstfunc` 45.
    pub start: Option<u16>,
    /// `cltoverlayb` of `cltstfunc` 45, instead of `start` when the form is already taken.
    pub revert: Option<u16>,
    /// `cltstopfunc` 1: the skill ends a client spin.
    pub stops_spin: bool,
}

impl SkillOverlays {
    /// The caster's overlays at the start of a cast; `shaped`: the caster already has the toggled form.
    pub fn on_cast(&self, shaped: bool) -> impl Iterator<Item = u16> {
        let start = if shaped && self.revert.is_some() { self.revert } else { self.start };
        self.cast.into_iter().chain(start.filter(|&row| Some(row) != self.cast))
    }
}

fn cell<'a>(row: &'a Row, column: &str) -> Option<&'a str> {
    row.get(column).map(|v| v.trim()).filter(|v| !v.is_empty())
}

fn find(assets: &'static [OverlayAsset], id: u16, name: &str) -> Option<&'static OverlayAsset> {
    assets.iter().find(|a| table_id(a.id) == id && a.name.eq_ignore_ascii_case(name))
}

impl TableRows {
    pub(crate) fn build(skills: &[Row], states: &[Row], overlays: &[Row], retail: &dyn Fn(u32) -> bool) -> Self {
        let by_name: BTreeMap<String, usize> = overlays.iter().enumerate().rev()
            .filter_map(|(i, r)| Some((cell(r, "overlay")?.to_ascii_lowercase(), i))).collect();
        let by_state: BTreeMap<String, &Row> = states.iter().rev().filter_map(|r| Some((cell(r, "state")?.to_ascii_lowercase(), r))).collect();
        let variants = |name: &str| {
            let first = by_name.get(&name.to_ascii_lowercase()).copied();
            let n = first.and_then(|i| cell(&overlays[i], "1ofN")?.parse::<usize>().ok()).unwrap_or(1).max(1);
            first.into_iter().flat_map(move |i| i..i + n).filter(|&i| i < overlays.len())
        };
        let (mut once, mut held, mut skill_rows) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
        for skill in skills.iter() {
            let Some(id) = cell(skill, "*Id").and_then(|v| v.parse::<u32>().ok()) else { continue };
            let row_of = |column: &str| cell(skill, column).and_then(|name| variants(name).next());
            let cast_row = row_of("castoverlay");
            let own = cast_row.filter(|_| cell(skill, "cltdofunc").and_then(|v| v.parse().ok()) != Some(CLIENT_PLAYS_CAST_OVERLAY));
            // The item cast's effective client function may draw `castoverlay` itself.
            let drawn = cast_row.filter(|_| client_do_func(skill, true) == Ok(Some(CLIENT_PLAYS_CAST_OVERLAY)));
            let item = row_of("ItemCastOverlay").or(cast_row).filter(|&row| Some(row) != drawn);
            // Item casts of retail skills have no hand-coded presenter, so their item overlay comes from here too.
            if retail(id) {
                if cell(skill, "ItemCastOverlay").is_some() || cell(skill, "ItemCltEffect").is_some() {
                    once.extend(item);
                    skill_rows.push((id, [None, item, None, None, None], false));
                }
                continue;
            }
            once.extend(SKILL_OVERLAYS.iter().filter_map(|c| cell(skill, c)).flat_map(variants));
            let (start, revert) = match cell(skill, "cltstfunc") {
                Some("15") => (row_of("prgoverlay"), None),
                Some("45") => (row_of("cltoverlaya"), row_of("cltoverlayb")),
                _ => (None, None),
            };
            skill_rows.push((id, [own, item, row_of("tgtoverlay"), start, revert], cell(skill, "cltstopfunc") == Some("1")));
            for state in SKILL_STATES.iter().filter_map(|c| by_state.get(&cell(skill, c)?.to_ascii_lowercase())) {
                if cell(state, "nooverlays") == Some("1") {
                    continue;
                }
                once.extend(["castoverlay", "removerlay"].iter().filter_map(|c| cell(state, c)).flat_map(variants));
                held.extend(STATE_LOOPS.iter().filter_map(|c| cell(state, c)).flat_map(variants));
            }
        }
        let row_id = |i: usize| cell(&overlays[i], "*ID").map_or(u16::try_from(i).ok(), |v| v.parse().ok()).filter(|&id| id < HELD);
        let asset = |i: usize, kind: u16| {
            let row = &overlays[i];
            let (id, name) = (row_id(i)?, cell(row, "overlay")?);
            let definition = format!("data/hd/overlays/{}/{name}.json", cell(row, "Character")?);
            Some(OverlayAsset { id: TABLE | kind | id, name: name.to_owned().leak(), definition: definition.leak() })
        };
        let listed = |assets: &'static [OverlayAsset], i: usize| row_id(i).zip(cell(&overlays[i], "overlay")).and_then(|(id, name)| find(assets, id, name));
        let mut out = Self::default();
        for &i in held.iter().filter(|&&i| listed(&HOLDS, i).is_none()) {
            out.held.extend(asset(i, HELD));
        }
        let mut once_ids: BTreeMap<usize, u16> = BTreeMap::new();
        for &i in &once {
            let row = match listed(&OVERLAY_ASSETS, i) {
                Some(asset) => Some(asset.id),
                None => asset(i, 0).map(|asset| {
                    out.once.push(asset);
                    asset.id
                }),
            };
            once_ids.extend(row.map(|id| (i, id)));
        }
        out.skills = skill_rows.into_iter().map(|(skill, rows, stops_spin)| {
            let [cast, item, target, start, revert] = rows.map(|row| row.and_then(|row| once_ids.get(&row).copied()));
            (skill, SkillOverlays { cast, item, target, start, revert, stops_spin })
        }).filter(|(_, rows)| *rows != SkillOverlays::default()).collect();
        out
    }
}

#[cfg(test)]
impl TableRows {
    /// The name of the item overlay row of `skill`.
    pub(crate) fn item_name(&self, skill: u32) -> Option<&str> {
        let id = self.skills.get(&skill)?.item?;
        self.once.iter().find(|a| a.id == id).map(|a| a.name)
    }
}

/// The rows of the active tables; empty while no game files are active or no overlay is mounted.
fn rows() -> &'static TableRows {
    static NONE: TableRows = TableRows { once: Vec::new(), held: Vec::new(), skills: BTreeMap::new() };
    static ROWS: OnceLock<TableRows> = OnceLock::new();
    let Some(game) = d2r_assets::gamefiles::active().filter(|game| game.has_overlays()) else { return &NONE };
    ROWS.get_or_init(|| {
        let read = |path: &str| game.read(path).map(|bytes| tsv_rows(&bytes)).map_err(|e| e.to_string());
        match (read(SKILLS_TXT), read(STATES_TXT), read(OVERLAY_TXT)) {
            (Ok(skills), Ok(states), Ok(overlays)) => TableRows::build(&skills, &states, &overlays, &d2r_assets::skill_identity::retail),
            (skills, states, overlays) => {
                eprintln!("unit overlays of the active tables WITHHELD: {:?}", [skills.err(), states.err(), overlays.err()]);
                TableRows::default()
            }
        }
    })
}

/// The overlay.txt `*ID` of an asset ID.
pub fn table_id(id: u16) -> u16 {
    if from_tables(id) { id & !(TABLE | HELD) } else { id }
}

/// The one-shot asset of overlay.txt row `id` `name`.
pub fn once_asset(id: u16, name: &str) -> Option<&'static OverlayAsset> {
    find(&OVERLAY_ASSETS, id, name).or_else(|| find(&rows().once, id, name))
}

/// The held (looping) asset of overlay.txt row `id` `name`.
pub fn held_asset(id: u16, name: &str) -> Option<&'static OverlayAsset> {
    find(&HOLDS, id, name).or_else(|| find(&rows().held, id, name))
}

/// The cast overlays of `skill`: every column of a repurposed or mod-added skill, only the item overlay of a retail one.
pub fn skill_overlays(skill: u32) -> SkillOverlays {
    rows().skills.get(&skill).copied().unwrap_or_default()
}

/// Whether the asset ID is one of the active tables' own rows.
pub fn from_tables(id: u16) -> bool {
    id & 0xC000 == TABLE
}

/// Whether the asset ID loops until its state ends.
pub fn is_held(id: u16) -> bool {
    if from_tables(id) { id & HELD != 0 } else { HOLDS.iter().any(|a| a.id == id) }
}

/// Every asset of the active tables' own rows.
pub fn assets() -> impl Iterator<Item = &'static OverlayAsset> {
    rows().once.iter().chain(&rows().held)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Vec<Row> {
        let mut lines = text.lines().map(|l| l.trim().split('|').map(str::to_owned).collect::<Vec<_>>());
        let head = lines.next().unwrap();
        lines.map(|l| head.iter().cloned().zip(l).collect()).collect()
    }

    #[test]
    fn rows_of_repurposed_skills_join_the_listed_ones() {
        let skills = table("*Id|castoverlay|aurastate|auratargetstate|cltdofunc\n7|retailcast|kept||\n400|newcast|glow|hexed|\n401|curse_hit|||\n402|shared||muted|\n403|gone|||75");
        let states = table("state|castoverlay|removerlay|overlay1|overlay2|nooverlays\nkept|||keptloop||\nglow|newcast|gone|shared|stun|\nhexed|||curse_hit||\nmuted|||mutedloop||1");
        let overlays = table("overlay|*ID|Character|1ofN\nretailcast|400|common|1\nkeptloop|401|common|1\nnewcast|402|common|2\nnewcast2|403|common|1\ngone|404|common|1\n\
            shared|405|common|1\nstun|148|common|1\ncurse_hit|69|common|1\nmutedloop|406|common|1");
        let rows = TableRows::build(&skills, &states, &overlays, &|id| id < 100);
        let names = |assets: &[OverlayAsset]| assets.iter().map(|a| (a.name, a.id)).collect::<Vec<_>>();
        assert_eq!(names(&rows.once), [("newcast", 402 | TABLE), ("newcast2", 403 | TABLE), ("gone", 404 | TABLE), ("shared", 405 | TABLE)], "variants join; listed and retail-only rows do not");
        assert_eq!(names(&rows.held), [("shared", 405 | TABLE | HELD), ("curse_hit", 69 | TABLE | HELD)], "a listed one-shot row that a state loops gets its own asset");
        assert_eq!(casts(&rows), BTreeMap::from([(400, 402 | TABLE), (401, 69), (402, 405 | TABLE)]), "cltdofunc 75 plays its own");
        assert!(rows.held.iter().all(|a| is_held(a.id)) && !rows.once.iter().any(|a| is_held(a.id)));
        assert_eq!((table_id(405 | TABLE | HELD), table_id(super::super::REDEEMED_GHOST_ID)), (405, super::super::REDEEMED_GHOST_ID));
    }

    #[test]
    fn a_row_that_reuses_a_listed_id_stays_apart() {
        let skills = table("*Id|castoverlay|aurastate\n400|gleaming|\n401|holdnumber|\n402|nohit|");
        let hold = HOLDS[0].id;
        let overlays = table(&format!("overlay|*ID|Character|1ofN\ngleaming|70|common|1\nholdnumber|{hold}|common|1\nnohit|87|common|1"));
        let rows = TableRows::build(&skills, &[], &overlays, &|_| false);
        assert_eq!(rows.once.iter().map(|a| a.id).collect::<Vec<_>>(), [70 | TABLE, hold | TABLE, 87 | TABLE]);
        assert!(rows.once.iter().all(|a| from_tables(a.id) && !is_held(a.id)), "a one-shot row ends by itself");
        let classic = table("overlay|Character|1ofN\nfirst|common|1\nsecond|common|1");
        let skills = table("*Id|castoverlay\n400|second");
        assert_eq!(casts(&TableRows::build(&skills, &[], &classic, &|_| false)), BTreeMap::from([(400, 1 | TABLE)]), "no *ID column: the row's place");
    }

    fn casts(rows: &TableRows) -> BTreeMap<u32, u16> {
        rows.skills.iter().filter_map(|(&id, s)| Some((id, s.cast?))).collect()
    }

    #[test]
    fn item_target_start_and_stop_columns_resolve_per_skill() {
        let skills = table(
            "*Id|castoverlay|ItemCastOverlay|ItemCltEffect|tgtoverlay|srvoverlay|cltstfunc|cltoverlaya|cltoverlayb|prgoverlay|cltstopfunc\n\
             7|retail|retailitem|||||||| \n\
             8|retail||10|||||||\n\
             9|retail|||tgt||45|into|undo||1\n\
             400|cast|item||tgt|srv|||||\n\
             401|cast||||||into|undo||\n\
             402|cast||||||||prg|\n\
             403|||||| 45|into|undo||\n\
             404|||||| 15|||prg|\n\
             405||||||31||||1",
        );
        let overlays = table("overlay|*ID|Character\nretail|1|common\nretailitem|2|common\ncast|3|common\nitem|4|common\ntgt|5|common\nsrv|6|common\ninto|7|common\nundo|8|common\nprg|9|common");
        let rows = TableRows::build(&skills, &[], &overlays, &|id| id < 100);
        let of = |id| rows.skills.get(&id).copied().unwrap_or_default();
        let id = |n: u16| Some(TABLE | n);
        assert_eq!(of(7), SkillOverlays { item: id(2), ..Default::default() }, "retail: the item overlay only");
        assert_eq!(of(8), SkillOverlays { item: id(1), ..Default::default() }, "retail item effect: castoverlay fallback");
        assert_eq!(of(9), SkillOverlays::default(), "an ordinary retail skill keeps its hand-coded presenter");
        assert_eq!(of(400), SkillOverlays { cast: id(3), item: id(4), target: id(5), ..Default::default() });
        assert!(rows.once.iter().any(|a| a.name == "srv"), "the server's 0x11 srvoverlay has its asset");
        assert_eq!(of(400).on_cast(false).collect::<Vec<_>>(), [TABLE | 3], "srvoverlay is not replayed by the cast");
        assert_eq!(of(401), SkillOverlays { cast: id(3), item: id(3), ..Default::default() }, "cltoverlaya without cltstfunc 45 is not a cast overlay");
        assert_eq!(of(402), SkillOverlays { cast: id(3), item: id(3), ..Default::default() });
        assert_eq!(of(403).on_cast(false).collect::<Vec<_>>(), [TABLE | 7]);
        assert_eq!(of(403).on_cast(true).collect::<Vec<_>>(), [TABLE | 8]);
        assert_eq!(of(404).on_cast(false).collect::<Vec<_>>(), [TABLE | 9]);
        assert!(of(405).stops_spin && !of(404).stops_spin);
    }

    #[test]
    fn mod_tables_resolve_every_named_client_overlay() {
        let Ok(mod_dir) = std::env::var("D2R_TEST_MOD_DIR") else { return };
        let dir = std::path::PathBuf::from(mod_dir).join("data/global/excel");
        let read = |name: &str| std::fs::read(dir.join(name)).ok().map(|bytes| tsv_rows(&bytes));
        let (Some(skills), Some(states), Some(overlays)) = (read("skills.txt"), read("states.txt"), read("overlay.txt")) else { return };
        let rows = TableRows::build(&skills, &states, &overlays, &|_| false);
        let mounted: BTreeSet<String> = overlays.iter().filter(|r| cell(r, "Character").is_some())
            .filter_map(|r| Some(cell(r, "overlay")?.to_ascii_lowercase())).collect();
        let named = |skill: &Row, column: &str| cell(skill, column).is_some_and(|n| mounted.contains(&n.to_ascii_lowercase()));
        let mut seen = [0usize; 5];
        for skill in skills.iter() {
            let Some(id) = cell(skill, "*Id").and_then(|v| v.parse::<u32>().ok()) else { continue };
            let got = rows.skills.get(&id).copied().unwrap_or_default();
            let start = cell(skill, "cltstfunc");
            let handler_drawn = client_do_func(skill, true) == Ok(Some(CLIENT_PLAYS_CAST_OVERLAY))
                && cell(skill, "ItemCastOverlay").zip(cell(skill, "castoverlay")).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b));
            assert!(!handler_drawn || got.item.is_none(), "skill {id}: the handler's overlay twice");
            for (i, (want, have)) in [
                (named(skill, "ItemCastOverlay") && !handler_drawn, got.item),
                (named(skill, "tgtoverlay"), got.target),
                (start == Some("45") && named(skill, "cltoverlaya"), got.start),
                (start == Some("45") && named(skill, "cltoverlayb"), got.revert),
                (start == Some("15") && named(skill, "prgoverlay"), got.start),
            ].into_iter().enumerate() {
                if want {
                    assert!(have.is_some(), "skill {id} column {i}");
                    seen[i] += 1;
                }
            }
            assert_eq!(got.stops_spin, cell(skill, "cltstopfunc") == Some("1"), "skill {id}");
        }
        println!("mod overlays: item {} target {} into {} undo {} inferno {}", seen[0], seen[1], seen[2], seen[3], seen[4]);
        assert!(seen[0] >= 90 && seen[1] >= 3 && seen[2] >= 1 && seen[3] >= 1, "{seen:?}");
    }

    #[test]
    fn state_overlay3_and_overlay4_join_held_layers_unless_nooverlays() {
        let skills = table("*Id|aurastate|auratargetstate\n7|retail_four|\n400|four_layers|suppressed_four");
        let states = table(
            "state|overlay1|overlay2|overlay3|overlay4|nooverlays\n\
            retail_four|||retail_three|retail_four|\n\
            four_layers|layer_one|layer_two|layer_three|layer_four|\n\
            suppressed_four|||muted_three|muted_four|1",
        );
        let overlays = table(
            "overlay|*ID|Character|1ofN\n\
            retail_three|410|common|1\n\
            retail_four|411|common|1\n\
            layer_one|412|common|1\n\
            layer_two|413|common|1\n\
            layer_three|414|common|2\n\
            layer_three_b|415|common|1\n\
            layer_four|416|common|1\n\
            muted_three|417|common|1\n\
            muted_four|418|common|1",
        );
        let rows = TableRows::build(&skills, &states, &overlays, &|id| id < 100);
        let names: Vec<(&str, u16)> = rows.held.iter().map(|a| (a.name, a.id)).collect();
        assert_eq!(
            names,
            [
                ("layer_one", 412 | TABLE | HELD),
                ("layer_two", 413 | TABLE | HELD),
                ("layer_three", 414 | TABLE | HELD),
                ("layer_three_b", 415 | TABLE | HELD),
                ("layer_four", 416 | TABLE | HELD),
            ]
        );
        assert!(rows.held.iter().all(|a| is_held(a.id)));
        assert!(rows.once.is_empty());
    }
}
