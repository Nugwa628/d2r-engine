//! Retail-row identity of skills: whether a skill id still names the installed game's skill under the mounted overlays.
//! Presenters keyed by a literal skill id use [`retail`] so a repurposed id never triggers the retail presentation.
use crate::gamefiles::{self, GameFiles};
use crate::Result;
use std::collections::{HashMap, HashSet};

const SKILLS: &str = "data/global/excel/skills.txt";
const MISSILES: &str = "data/global/excel/missiles.txt";

/// skills.txt columns that decide a skill's presentation.
const SKILL_COLUMNS: [&str; 15] = [
    "skill", "srvdofunc", "cltdofunc", "srvstfunc", "cltstfunc", "srvmissile", "srvmissilea", "srvmissileb", "srvmissilec", "cltmissile", "cltmissilea",
    "cltmissileb", "cltmissilec", "cltmissiled", "anim",
];
/// skills.txt columns that name a missiles.txt row.
const MISSILE_NAME_COLUMNS: [&str; 9] =
    ["srvmissile", "srvmissilea", "srvmissileb", "srvmissilec", "cltmissile", "cltmissilea", "cltmissileb", "cltmissilec", "cltmissiled"];
/// missiles.txt columns that decide a missile's behaviour.
const MISSILE_COLUMNS: [&str; 4] = ["psrvdofunc", "pcltdofunc", "psrvhitfunc", "pclthitfunc"];

static VANILLA: SkillIdentity = SkillIdentity { retail: Retail::All, skills_changed: false };

#[derive(Debug)]
enum Retail {
    All,
    None,
    Ids(HashSet<u32>),
}

/// The skill ids whose skills.txt row (and the missile rows it names) equal the installed game's.
#[derive(Debug)]
pub struct SkillIdentity {
    retail: Retail,
    pub(crate) skills_changed: bool,
}

impl SkillIdentity {
    /// Every id is retail (no overlay mounted).
    pub fn vanilla() -> Self {
        Self { retail: Retail::All, skills_changed: false }
    }

    pub(crate) fn vanilla_ref() -> &'static Self {
        &VANILLA
    }

    /// No id is retail (the tables could not be compared).
    pub fn none_retail() -> Self {
        Self { retail: Retail::None, skills_changed: true }
    }

    /// Compares the active tables with the installed ones of `gf`; every id is retail while no overlay is mounted.
    pub fn from_game_files(gf: &GameFiles) -> Result<Self> {
        if !gf.has_overlays() {
            return Ok(Self::vanilla());
        }
        Ok(Self::from_tables(&gf.read(SKILLS)?, &gf.read_base(SKILLS)?, &gf.read(MISSILES)?, &gf.read_base(MISSILES)?))
    }

    /// Compares an active skills.txt / missiles.txt pair with the installed pair.
    pub fn from_tables(active_skills: &[u8], base_skills: &[u8], active_missiles: &[u8], base_missiles: &[u8]) -> Self {
        let (skills, base, missiles, base_missiles) =
            (Table::parse(active_skills), Table::parse(base_skills), Table::parse(active_missiles), Table::parse(base_missiles));
        let base_by_id = base.by_id();
        let active_missile_rows = missiles.by_name("missile");
        let base_missile_rows = base_missiles.by_name("missile");
        let mut seen = HashSet::new();
        let ids = (0..skills.rows.len()).filter_map(|i| Some((skills.id(i)?, i))).filter(|(id, _)| seen.insert(*id)).filter(|&(id, i)| {
            let Some(&b) = base_by_id.get(&id) else { return false };
            SKILL_COLUMNS.iter().all(|c| skills.cell(i, c) == base.cell(b, c))
                && MISSILE_NAME_COLUMNS.iter().map(|c| skills.cell(i, c)).filter(|n| !n.is_empty()).all(|name| {
                    let key = name.to_ascii_lowercase();
                    match (active_missile_rows.get(&key), base_missile_rows.get(&key)) {
                        (Some(&a), Some(&b)) => MISSILE_COLUMNS.iter().all(|c| missiles.cell(a, c) == base_missiles.cell(b, c)),
                        _ => false,
                    }
                })
        });
        Self { retail: Retail::Ids(ids.map(|(id, _)| id).collect()), skills_changed: active_skills != base_skills }
    }

    /// Whether skill `id` is the installed game's skill.
    pub fn is_retail(&self, id: u32) -> bool {
        match &self.retail {
            Retail::All => true,
            Retail::Ids(ids) => ids.contains(&id),
            Retail::None => false,
        }
    }
}

/// Whether skill `id` is the installed game's skill under the active game files (true without overlays or game files).
pub fn retail(id: u32) -> bool {
    gamefiles::active().is_none_or(|gf| gf.skill_identity().is_retail(id))
}

struct Table {
    columns: HashMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let mut lines = text.lines();
        let mut columns = HashMap::new();
        for (i, h) in lines.next().unwrap_or("").split('\t').enumerate() {
            columns.entry(h.trim().to_ascii_lowercase()).or_insert(i);
        }
        let rows = lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').map(|c| c.trim().to_owned()).collect()).collect();
        Self { columns, rows }
    }

    /// Trimmed cell of row `row` in column `column` (lower case); empty when the column or cell is absent.
    fn cell(&self, row: usize, column: &str) -> &str {
        self.columns.get(column).and_then(|&c| self.rows[row].get(c)).map_or("", String::as_str)
    }

    /// The `*Id` of a skills row (None for a row without one, such as the `Expansion` separator).
    fn id(&self, row: usize) -> Option<u32> {
        self.cell(row, "*id").parse().ok()
    }

    /// First row of each id, as the engine's `find` on `*Id`.
    fn by_id(&self) -> HashMap<u32, usize> {
        let mut map = HashMap::new();
        for i in 0..self.rows.len() {
            if let Some(id) = self.id(i) {
                map.entry(id).or_insert(i);
            }
        }
        map
    }

    /// First row of each non-empty lower-cased `column` value.
    fn by_name(&self, column: &str) -> HashMap<String, usize> {
        let mut map = HashMap::new();
        for i in 0..self.rows.len() {
            let name = self.cell(i, column);
            if !name.is_empty() {
                map.entry(name.to_ascii_lowercase()).or_insert(i);
            }
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKILL_HEAD: &str = "skill\t*Id\tsrvdofunc\tcltdofunc\tsrvstfunc\tcltstfunc\tsrvmissile\tsrvmissilea\tsrvmissileb\tsrvmissilec\tcltmissile\tcltmissilea\tcltmissileb\tcltmissilec\tcltmissiled\tanim\tcalc1";
    const MISSILE_HEAD: &str = "Missile\t*Id\tpSrvDoFunc\tpCltDoFunc\tpSrvHitFunc\tpCltHitFunc\tVel";

    fn skill(name: &str, id: u32, srv: &str, clt: &str, missile: &str, anim: &str) -> String {
        format!("{name}\t{id}\t{srv}\t{clt}\t\t\t{missile}\t\t\t\t{missile}\t\t\t\t\t{anim}\t")
    }

    fn skills(rows: &[String]) -> String {
        let mut text = format!("{SKILL_HEAD}\n");
        for r in rows {
            text += r;
            text.push('\n');
        }
        text
    }

    fn missile(name: &str, srv: &str, clt: &str, srv_hit: &str, clt_hit: &str) -> String {
        format!("{name}\t1\t{srv}\t{clt}\t{srv_hit}\t{clt_hit}\t10")
    }

    fn missiles(rows: &[String]) -> String {
        let mut text = format!("{MISSILE_HEAD}\n");
        for r in rows {
            text += r;
            text.push('\n');
        }
        text
    }

    fn base_skills() -> Vec<String> {
        vec![
            skill("Attack", 0, "1", "1", "", "A1"),
            skill("Fire Bolt", 36, "3", "4", "firebolt", "SC"),
            skill("Teleport", 54, "5", "6", "", "SC"),
            "Expansion\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t".to_owned(),
        ]
    }

    fn base_missiles() -> Vec<String> {
        vec![missile("firebolt", "1", "2", "3", "4"), missile("unused", "9", "9", "9", "9")]
    }

    fn compare(active_skills: &[String], active_missiles: &[String]) -> SkillIdentity {
        SkillIdentity::from_tables(
            skills(active_skills).as_bytes(),
            skills(&base_skills()).as_bytes(),
            missiles(active_missiles).as_bytes(),
            missiles(&base_missiles()).as_bytes(),
        )
    }

    #[test]
    fn vanilla_and_unchanged_tables_are_retail() {
        assert!(SkillIdentity::vanilla().is_retail(u32::MAX));
        let same = compare(&base_skills(), &base_missiles());
        assert!([0, 36, 54].iter().all(|&id| same.is_retail(id)));
        assert!(!same.is_retail(7), "an id with no row is not retail");
    }

    #[test]
    fn table_override_and_row_identity_are_distinct() {
        let mut active = base_skills();
        active[1].push('7'); // calc1, outside the identity columns
        let changed = compare(&active, &base_missiles());
        assert!(changed.skills_changed && changed.is_retail(36));
        let missile_only = compare(&base_skills(), &[missile("firebolt", "9", "2", "3", "4")]);
        assert!(!missile_only.skills_changed && !missile_only.is_retail(36));
    }

    #[test]
    fn none_retail_rejects_every_id() {
        assert!(!SkillIdentity::none_retail().is_retail(0));
    }

    #[test]
    fn a_changed_skill_row_is_not_retail_and_neighbours_stay() {
        let edits: [(&str, String); 5] = [
            ("name", skill("Other Bolt", 36, "3", "4", "firebolt", "SC")),
            ("srvdofunc", skill("Fire Bolt", 36, "8", "4", "firebolt", "SC")),
            ("cltdofunc", skill("Fire Bolt", 36, "3", "8", "firebolt", "SC")),
            ("srvmissile", skill("Fire Bolt", 36, "3", "4", "unused", "SC")),
            ("anim", skill("Fire Bolt", 36, "3", "4", "firebolt", "S1")),
        ];
        for (what, row) in edits {
            let mut active = base_skills();
            active[1] = row;
            let id = compare(&active, &base_missiles());
            assert!(!id.is_retail(36), "{what}");
            assert!(id.is_retail(0) && id.is_retail(54), "{what}: other rows keep their identity");
        }
    }

    #[test]
    fn every_named_column_is_compared() {
        let base = base_skills();
        for (col, name) in SKILL_COLUMNS.iter().enumerate() {
            let mut cells: Vec<String> = base[1].split('\t').map(str::to_owned).collect();
            let at = SKILL_HEAD.split('\t').position(|h| h.eq_ignore_ascii_case(name)).unwrap();
            cells[at].push('x');
            let mut active = base.clone();
            active[1] = cells.join("\t");
            assert!(!compare(&active, &base_missiles()).is_retail(36), "column {col} {name}");
        }
    }

    #[test]
    fn a_changed_missile_row_taints_the_skills_naming_it() {
        for (what, row) in [
            ("srv do", missile("firebolt", "7", "2", "3", "4")),
            ("clt do", missile("firebolt", "1", "7", "3", "4")),
            ("srv hit", missile("firebolt", "1", "2", "7", "4")),
            ("clt hit", missile("firebolt", "1", "2", "3", "7")),
        ] {
            let id = compare(&base_skills(), &[row, base_missiles()[1].clone()]);
            assert!(!id.is_retail(36), "{what}");
            assert!(id.is_retail(0) && id.is_retail(54), "{what}: skills without that missile stay retail");
        }
        let velocity = compare(&base_skills(), &[format!("{}0", base_missiles()[0]), base_missiles()[1].clone()]);
        assert!(velocity.is_retail(36), "a column outside the compared set does not change identity");
        let removed = compare(&base_skills(), &[base_missiles()[1].clone()]);
        assert!(!removed.is_retail(36), "a named missile missing from the active table");
    }

    #[test]
    fn missile_names_match_case_insensitively() {
        let mut active = base_skills();
        active[1] = skill("Fire Bolt", 36, "3", "4", "FireBolt", "SC");
        let mut base = base_skills();
        base[1] = skill("Fire Bolt", 36, "3", "4", "FireBolt", "SC");
        let id = SkillIdentity::from_tables(skills(&active).as_bytes(), skills(&base).as_bytes(), missiles(&base_missiles()).as_bytes(), missiles(&base_missiles()).as_bytes());
        assert!(id.is_retail(36));
    }

    #[test]
    fn an_id_absent_from_the_base_is_not_retail() {
        let mut active = base_skills();
        active.push(skill("Mod Skill", 400, "1", "1", "", "SC"));
        let id = compare(&active, &base_missiles());
        assert!(!id.is_retail(400));
        assert!(id.is_retail(36));
    }

    #[test]
    fn ids_follow_the_id_column_not_the_row_position() {
        let mut active = base_skills();
        active.swap(0, 2);
        let id = compare(&active, &base_missiles());
        assert!(id.is_retail(0) && id.is_retail(36) && id.is_retail(54));
    }

    #[test]
    fn headers_and_cells_compare_trimmed_and_case_insensitive_by_header() {
        let active = skills(&base_skills()).replace("srvdofunc", "SrvDoFunc").replace("\t3\t4\t", "\t 3 \t4 \t");
        let id = SkillIdentity::from_tables(active.as_bytes(), skills(&base_skills()).as_bytes(), missiles(&base_missiles()).as_bytes(), missiles(&base_missiles()).as_bytes());
        assert!(id.is_retail(36));
    }

    #[test]
    fn installed_tables_are_retail_against_themselves() {
        let Ok(Some(gf)) = gamefiles::init_from_env() else { return };
        let (skills, missiles) = (gf.read_base(SKILLS).unwrap(), gf.read_base(MISSILES).unwrap());
        let id = SkillIdentity::from_tables(&skills, &skills, &missiles, &missiles);
        let table = Table::parse(&skills);
        let ids: Vec<u32> = (0..table.rows.len()).filter_map(|i| table.id(i)).collect();
        assert!(ids.len() > 200, "installed skills.txt has {} ids", ids.len());
        assert!(ids.iter().all(|&i| id.is_retail(i)));
        assert!(!id.is_retail(u32::MAX));
        assert!(retail(36), "no overlay mounted: retail");
    }
}
