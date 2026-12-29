//! Overlay rows that only repurposed or mod-added skills use: the skills' own overlays and those of the states they name.
//! They join the listed rows ([`super::OVERLAY_ASSETS`], [`super::HOLDS`]) with IDs and paths from the active tables.
use super::{OverlayAsset, HOLDS, OVERLAY_ASSETS};
use crate::map_particles::cast::{tsv_rows, SKILLS_TXT};
use crate::map_particles::castapi::castoverlay::OVERLAY_TXT;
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
const CLIENT_PLAYS_CAST_OVERLAY: &str = "75";

type Row = BTreeMap<String, String>;

/// The rows added by the active tables.
#[derive(Debug, Default)]
pub struct TableRows {
    once: Vec<OverlayAsset>,
    held: Vec<OverlayAsset>,
    /// Skill ID -> the one-shot asset ID of its `castoverlay`.
    casts: BTreeMap<u32, u16>,
}

fn cell<'a>(row: &'a Row, column: &str) -> Option<&'a str> {
    row.get(column).map(|v| v.trim()).filter(|v| !v.is_empty())
}

fn find(assets: &'static [OverlayAsset], id: u16, name: &str) -> Option<&'static OverlayAsset> {
    assets.iter().find(|a| table_id(a.id) == id && a.name.eq_ignore_ascii_case(name))
}

impl TableRows {
    fn build(skills: &[Row], states: &[Row], overlays: &[Row], retail: &dyn Fn(u32) -> bool) -> Self {
        let by_name: BTreeMap<String, usize> = overlays.iter().enumerate().rev()
            .filter_map(|(i, r)| Some((cell(r, "overlay")?.to_ascii_lowercase(), i))).collect();
        let by_state: BTreeMap<String, &Row> = states.iter().rev().filter_map(|r| Some((cell(r, "state")?.to_ascii_lowercase(), r))).collect();
        let variants = |name: &str| {
            let first = by_name.get(&name.to_ascii_lowercase()).copied();
            let n = first.and_then(|i| cell(&overlays[i], "1ofN")?.parse::<usize>().ok()).unwrap_or(1).max(1);
            first.into_iter().flat_map(move |i| i..i + n).filter(|&i| i < overlays.len())
        };
        let (mut once, mut held, mut cast_rows) = (BTreeSet::new(), BTreeSet::new(), Vec::new());
        for skill in skills.iter() {
            let Some(id) = cell(skill, "*Id").and_then(|v| v.parse().ok()).filter(|&id| !retail(id)) else { continue };
            once.extend(SKILL_OVERLAYS.iter().filter_map(|c| cell(skill, c)).flat_map(variants));
            let own = cell(skill, "castoverlay").filter(|_| cell(skill, "cltdofunc") != Some(CLIENT_PLAYS_CAST_OVERLAY));
            cast_rows.extend(own.and_then(|name| variants(name).next()).map(|row| (id, row)));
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
        out.casts = cast_rows.into_iter().filter_map(|(skill, row)| Some((skill, *once_ids.get(&row)?))).collect();
        out
    }
}

/// The rows of the active tables; empty while no game files are active or no overlay is mounted.
fn rows() -> &'static TableRows {
    static NONE: TableRows = TableRows { once: Vec::new(), held: Vec::new(), casts: BTreeMap::new() };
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

/// The one-shot asset ID of the `castoverlay` of a repurposed or mod-added skill.
pub fn skill_cast(skill: u32) -> Option<u16> {
    rows().casts.get(&skill).copied()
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
        assert_eq!(rows.casts, BTreeMap::from([(400, 402 | TABLE), (401, 69), (402, 405 | TABLE)]), "cltdofunc 75 plays its own");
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
        assert_eq!(TableRows::build(&skills, &[], &classic, &|_| false).casts, BTreeMap::from([(400, 1 | TABLE)]), "no *ID column: the row's place");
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
