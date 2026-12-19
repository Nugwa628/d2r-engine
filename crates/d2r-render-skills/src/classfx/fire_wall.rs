//! Sorceress Fire Wall 51 in ordinary Play (CL1.skill-51). What already ran before this file and stays as it is: the
//! sorcfire castapi port (`map_particles/castapi/firewall.rs`): the SrvDo024 placement (two
//! `firewallmaker` missiles from the target cell perpendicular to the caster line, one centre `firewall` flame), the
//! native maker path (one child flame per cell change, range override 90 = 3.6 s), the approved
//! `vfx_ground_fire_firewall` program, and the hitend unit test of each flame every 25 Hz frame (no NextHit;
//! per-frame fire damage from the skill table at HOST POLICY `D2R_SKILL_LEVEL`, HitShift 4, monster
//! `PER_FRAME_FIRE`: 15 .. 20 << 4 at rank 1, 274 .. 279 << 4 at rank 20). Missing before this file (the port
//! built the wall at the press at skill level 1, AUTHORED, with no cost), added here:
//!
//! - release and mana (LEGACY D2MOO 2eef3a65 Skills.cpp 2495-2616 `SKILLS_ExecuteSkill`: srvdofunc 24 runs at the do
//!   frame; no `srvstfunc`, no `usemanaondo`, so the cost is consumed there and only when the do function returned
//!   1): the cast waits for the Sorceress `SC` release point even from idle (`action_projectile_class`), checks
//!   the installed cost (mana 22, lvlmana 1, minmana 1, manashift 8: (22 + rank - 1) << 8, 5632/256 = 22 mana at
//!   rank 1, 10496/256 = 41 at rank 20) before the wall and pays it once after it is built.
//! - town target (LEGACY SkillSor.cpp 714-783 `SKILLS_SrvDo024_FireWall`: `DUNGEON_IsRoomInTown` of the target room
//!   returns 0): no wall and, by ExecuteSkill, no charge (viewer: the town rectangles of the unit registry, as Blaze).
//! - maker length (LEGACY SrvDo024 `missileParams.nSkillLevel = nSkillLevel`; missiles.txt `firewallmaker` Range
//!   `7 + (lvl * 2)`, the evaluator PORT range-emulation-proof): the maker runs Range updates at the rank, 9 at rank 1,
//!   47 at rank 20, so the wall grows with the rank (the flame life stays the child range override 90).
//! - skill delay (LEGACY Skills.cpp 2620-2628 `SKILLS_ExecuteSkill` -> 1780 `D2GAME_SKILLS_SetDelay`, D2Skills.cpp 1666
//!   / 1940 `SKILLS_CheckSkillDelay`: after the paid do frame a player gets the skill delay; a press while it runs is
//!   `SKILLUSTATE_BLOCKED`): installed `localdelay` 35 frames = 1.4 s from the paid release; a Fire Wall press while it
//!   runs is refused (no clip, no wall, no charge). D2R reading of `localdelay` as this skill's own delay
//!   (`globaldelay` = the shared one): HYPOTHESIS from the D2R column split, no native reading; `D2R_FIRE_WALL_DELAY51=0`
//!   off.
//!
//! - collision (collide, LEGACY on the plan collision grid; D2R parity HYPOTHESIS; `D2R_FIRE_WALL_COLLISION51=0`
//!   off): `SKILLS_IsMissileTargetPositionClear` at the release (Skills.cpp 4066: mask 5 = WALL | MISSILE_BARRIER
//!   with the maker `Size`; not clear = no wall, no charge), the `LineOfSight` start ray at the press (Skills.cpp
//!   2413-2457: installed 4 = DOOR | MISSILE_BARRIER, `COLLISION_RayTrace` target -> caster, ported as
//!   `collision_ray_trace`; a collision refuses the press), and the maker walk that stops at WALL /
//!   MISSILE_BARRIER (MissMode.cpp `SrvDo06` + `HandleMissileCollision`, CollideType 8, d2r-game `maker_walk`).
//!
//! Gaps: the row's `SearchOpenXY` 1 (a client-side open-spot search around the click; public documentation gives
//! radius 7, the order, mask and metric are UNRESOLVED) is not applied; a door blocks the ray only where the grid
//! carries its DOOR bit (objcol); calc1
//! `par1` max Fire Walls is Param1 0 (no limit by
//! the column description; a non-zero value is refused as unsupported); the `SrvDmg03` soft-hit roll (dParam1 19/128)
//! gives no get-hit mode on the viewer monsters (unchanged); damage synergy `EDmgSymPerCalc` (Warmth blvl x Param8 4
//! % + Inferno blvl x Param7 1 %) 0 under HOST POLICY; `interrupt` 1 UNSUPPORTED; a press queued while the caster is
//! busy is tested against the delay at the press, not at its later start (HOST POLICY). D2R native reading of
//! SrvDo024 mana / delay: none yet, the rules are LEGACY on the installed D2R rows.
//!
//! `D2R_FIRE_WALL_ACTION51=0` restores the port as it was (press build, level 1, no charge, no delay).
use super::transformed_melee::ManaCost;
use super::{int, Read};
use crate::map_particles::castapi::firewall::range_expr;
use crate::map_particles::castapi::firewall::{aims, dir_q12, firewall_velocity, WORLD_PER_SUBTILE};
use d2r_game::missile_collision::{self, MissileRow, UnknownPolicy};
use d2r_game::skills::Tsv;
use std::collections::BTreeMap;
use std::sync::{Mutex, RwLock};

pub(crate) const ID: u32 = 51;
const NAME: &str = "Fire Wall";
pub(crate) const MAKER: &str = "firewallmaker";
pub(crate) const FLAME: &str = "firewall";
pub(crate) const OFF_ENV: &str = "D2R_FIRE_WALL_ACTION51";
pub(crate) const DELAY_ENV: &str = "D2R_FIRE_WALL_DELAY51";
const HZ: f64 = 25.0;

struct Source {
    mana: ManaCost,
    /// missiles.txt Range expression of the maker.
    maker_range: String,
    /// skills.txt `localdelay` in 25 Hz frames (0 = none).
    local_delay: i32,
    /// missiles.txt `Size` of the maker (target clearance and maker step footprint).
    maker_size: u8,
    /// The maker's CollideType move-test mask.
    maker_mask: u16,
    /// skills.txt `LineOfSight` start-ray mask (None = no test).
    line_of_sight: Option<u16>,
}

/// collide collision rules of the ordinary cast: target clearance, LineOfSight and the maker wall stop.
pub(crate) const COLLISION_ENV: &str = "D2R_FIRE_WALL_COLLISION51";

static SOURCE: RwLock<Option<Source>> = RwLock::new(None);

/// The end of the running skill delay on the cast clock (s).
static DELAY_UNTIL: Mutex<Option<f64>> = Mutex::new(None);

type Row = BTreeMap<String, String>;

fn field<'a>(skill: &'a Row, key: &str) -> &'a str {
    skill.get(key).map(|value| value.trim().trim_matches('"')).unwrap_or("")
}

fn is_retail_fire_wall(skill: &Row, retail: bool) -> bool {
    retail && (int(skill, "*Id") != Some(ID as i32) || (field(skill, "skill") == NAME && field(skill, "charclass") == "sor"))
}

/// Validate the installed Fire Wall rows; `publish` makes the result the live source.
pub(super) fn install(read: Read, skill: &Row, publish: bool) -> Result<(), String> {
    install_with_retail(read, skill, publish, d2r_assets::skill_identity::retail(ID))
}

fn install_with_retail(read: Read, skill: &Row, publish: bool, retail: bool) -> Result<(), String> {
    if !is_retail_fire_wall(skill, retail) {
        if publish {
            let mut live = SOURCE.write().map_err(|_| "Fire Wall source lock poisoned")?;
            *live = None;
            if let Ok(mut delay) = DELAY_UNTIL.lock() {
                *delay = None;
            }
        }
        return Ok(());
    }
    let source = read_missiles(read).and_then(|(maker, flame, range)| read_source(skill, &maker, &flame, &range));
    if publish {
        let mut live = SOURCE.write().map_err(|_| "Fire Wall source lock poisoned")?;
        *live = None;
        if let Ok(mut delay) = DELAY_UNTIL.lock() {
            *delay = None;
        }
        return source.map(|source| *live = Some(source));
    }
    source.map(|_| ())
}

fn read_missiles(read: Read) -> Result<(MissileRow, MissileRow, String), String> {
    let missiles = Tsv::parse(&read(super::cast::MISSILES_TXT)?);
    let maker = MissileRow::find(&missiles, MAKER).ok_or("Fire Wall maker missile missing")?;
    let flame = MissileRow::find(&missiles, FLAME).ok_or("Fire Wall flame missile missing")?;
    let range = missiles.rows.iter().find(|r| missiles.get(r, "Missile") == MAKER).map(|r| missiles.get(r, "Range").to_owned()).unwrap_or_default();
    Ok((maker, flame, range))
}

fn read_source(skill: &Row, maker: &MissileRow, flame: &MissileRow, range: &str) -> Result<Source, String> {
    let text = |key: &str| field(skill, key);
    if int(skill, "*Id") != Some(ID as i32) {
        return Err("unsupported Fire Wall *Id".into());
    }
    for (key, value) in [("skill", NAME), ("charclass", "sor"), ("anim", "SC"), ("srvdofunc", "24"), ("srvmissilea", MAKER), ("srvmissileb", FLAME), ("EType", "fire")] {
        if text(key) != value {
            return Err(format!("unsupported Fire Wall {key}"));
        }
    }
    // The do-frame charge (no start function, no usemanaondo); no default missile beside the do function; no shared
    // delay and no wall limit this file does not model.
    for key in ["srvstfunc", "usemanaondo", "srvmissile", "globaldelay", "Param1"] {
        if !matches!(text(key), "" | "0") {
            return Err(format!("Fire Wall {key} is not supported"));
        }
    }
    if !matches_rows(maker, flame) {
        return Err("Fire Wall missile callbacks or contact rule differ from the supported source".into());
    }
    range_expr(range, 1).map_err(|e| format!("Fire Wall maker {e}"))?;
    let local_delay = match text("localdelay") {
        "" => 0,
        value => value.parse::<i32>().ok().filter(|frames| *frames >= 0).ok_or("Fire Wall localdelay is not a frame count")?,
    };
    let los = match text("LineOfSight") {
        "" => 0,
        value => value.parse::<i32>().map_err(|_| "Fire Wall LineOfSight is not a number")?,
    };
    // LEGACY SKILLS_StartSkill: a LineOfSight outside 0..=5 returns 0, so the skill never starts.
    let line_of_sight = missile_collision::skill_los_mask(los).map_err(|v| format!("Fire Wall LineOfSight {v} is not supported"))?;
    Ok(Source {
        mana: ManaCost::parse(skill)?,
        maker_range: range.to_owned(),
        local_delay,
        maker_size: maker.size,
        maker_mask: maker.move_test_mask(),
        line_of_sight,
    })
}

/// The supported installed rows: the maker (`SrvDo06`, no hit or damage callback) and the stationary ground flame
/// (`SrvDo05` with the soft-hit roll `SrvDmg03`, generic unit contacts every frame: no NextHit, no CollideKill) of the
/// Fire Wall skill row.
pub(crate) fn matches_rows(maker: &MissileRow, flame: &MissileRow) -> bool {
    maker.id == 68
        && maker.name == MAKER
        && (maker.srv_do_func, maker.srv_hit_func, maker.srv_dmg_func) == (6, 0, 0)
        && flame.id == 69
        && flame.name == FLAME
        && flame.skill == NAME
        && (flame.srv_do_func, flame.srv_hit_func, flame.srv_dmg_func) == (5, 0, 3)
        && flame.collide_type == 3
        && !flame.collide_kill
        && !flame.next_hit
        && flame.vel == 0
}

pub(crate) fn installed() -> bool {
    SOURCE.read().is_ok_and(|source| source.is_some())
}

/// The release charge, town refusal, rank maker length and skill delay are on (installed rows, no off switch).
pub(crate) fn on() -> bool {
    d2r_assets::skill_identity::retail(ID) && installed() && std::env::var(OFF_ENV).map_or(true, |value| value.trim() != "0")
}

fn delay_on() -> bool {
    on() && std::env::var(DELAY_ENV).map_or(true, |value| value.trim() != "0")
}

fn rank() -> i32 {
    crate::map_monsters::skill_level().0.max(1)
}

/// The installed cast charge in 1/256 mana at the active skill rank.
pub(crate) fn release_cost256() -> Result<i32, &'static str> {
    let source = SOURCE.read().map_err(|_| "Fire Wall source lock poisoned")?;
    Ok(source.as_ref().ok_or("Fire Wall source unavailable")?.mana.cost256(rank()))
}

fn maker_updates(s: &Source, rank: i32) -> i32 {
    range_expr(&s.maker_range, rank).unwrap_or(0).max(0)
}

/// For Fire Wall in ordinary Play, a town target refuses
/// the wall (no units, so no charge), else the maker Range at the rank. None = the port as it was (another skill or
/// off). Takes the unit registry lock (call outside `with_units`).
pub(crate) fn wall(skill: u32, target: [f32; 3]) -> Option<Result<i32, String>> {
    if skill != ID || !on() {
        return None;
    }
    let source = SOURCE.read().ok()?;
    let s = source.as_ref()?;
    // LEGACY SrvDo024 first tests SKILLS_IsMissileTargetPositionClear, then the town room.
    if let Some(grid) = collision_grid() {
        let cell = cell_q(target);
        if let Err(b) = missile_collision::target_position_clear(&grid, cell, u32::from(s.maker_size), UnknownPolicy::Block) {
            return Some(Err(format!(
                "Fire Wall target {cell:?} not clear (LEGACY SKILLS_IsMissileTargetPositionClear, maker Size {}, mask 0x{:04x}, {:?}: no wall, no charge)",
                s.maker_size, b.mask, b.cause
            )));
        }
    }
    if super::blaze::caster_in_town(target) {
        return Some(Err("Fire Wall target in town (LEGACY SrvDo024 DUNGEON_IsRoomInTown: no wall, no charge)".into()));
    }
    Some(Ok(maker_updates(s, rank())))
}

fn collision_on() -> bool {
    on() && std::env::var(COLLISION_ENV).map_or(true, |value| value.trim() != "0")
}

/// The plan collision grid while the collision rules are on (None = no grid: the rules are not applied).
fn collision_grid() -> Option<std::sync::Arc<d2r_game::walkability::CollisionGrid>> {
    collision_on().then(crate::map_particles::castapi::collision).flatten()
}

/// The sub-tile of a world point (the firewall / collision grid mapping).
fn cell_q(world: [f32; 3]) -> [i64; 2] {
    crate::map_particles::castapi::firewall::cell_of(world).map(i64::from)
}

/// Fire Wall's `LineOfSight` start ray (LEGACY SKILLS_StartSkill ->
/// `COLLISION_RayTrace(target, caster, mask)`; installed 4 = DOOR | MISSILE_BARRIER). A collision refuses the start:
/// no clip, no wall, no charge. None = the press may start.
pub fn press_los(skill: u32, origin: [f32; 3], target: [f32; 3]) -> Option<String> {
    if skill != ID {
        return None;
    }
    let grid = collision_grid()?;
    let m = SOURCE.read().ok()?.as_ref()?.line_of_sight?;
    let (t, c) = (cell_q(target).map(|v| v as i32), cell_q(origin).map(|v| v as i32));
    crate::map_monsters::collision_ray_trace(&*grid, t, c, m).then(|| {
        format!("Fire Wall line of sight {t:?} -> {c:?} blocked (LEGACY SKILLS_StartSkill LineOfSight mask 0x{m:04x}: no cast, no charge)")
    })
}

/// The flames of one cast with the maker walk stopping at walls and missile
/// barriers (LEGACY MISSMODE_SrvDo06 + HandleMissileCollision, CollideType move-test mask, maker Size), as
/// `flames` otherwise; plus one console note per stopped maker. None = the port as it was.
pub(crate) fn flames(skill: u32, caster: [i32; 2], target: [i32; 2], maker_range: i32, maker_vel: i32) -> Option<(Vec<([f32; 2], f32)>, Vec<String>)> {
    if skill != ID {
        return None;
    }
    let grid = collision_grid()?;
    let (size, test_mask) = SOURCE.read().ok()?.as_ref().map(|s| (s.maker_size, s.maker_mask))?;
    let w = WORLD_PER_SUBTILE;
    let mut flames = vec![([(target[0] as f32 + 0.5) * w, (target[1] as f32 + 0.5) * w], 0.0)];
    let mut notes = Vec::new();
    let velocity = i64::from(firewall_velocity(maker_vel));
    let start = target.map(|c| i64::from(c) * 65536 + 32768);
    for aim in aims(caster, target) {
        let step = dir_q12(target, aim).map(|d| i64::from(d) * velocity / 256);
        let walk = missile_collision::maker_walk(&grid, start, step, maker_range, size, test_mask, UnknownPolicy::Block);
        for (k, p) in &walk.births {
            flames.push((p.map(|q| q as f32 / 65536.0 * w), (k + 1) as f32 / crate::map_particles::diablo::CLASSIC_HZ));
        }
        if let Some((k, b)) = walk.stop {
            notes.push(format!(
                "maker toward {aim:?} stopped at update {k} entering {:?} (mask 0x{:04x}, {:?}; LEGACY SrvDo06 nFlags & 5), {} children",
                b.cell, b.mask, b.cause, walk.births.len()
            ));
        }
    }
    Some((flames, notes))
}

/// The first flame's policy line (None = the port as it was).
pub(crate) fn policy(skill: u32) -> Option<String> {
    (skill == ID && on()).then(|| format!("classes CL1.skill-51: {}", receipt()))
}

/// A paid Fire Wall release starts the skill delay (`now_s` = the cast clock).
pub(crate) fn paid(now_s: f64) {
    if !delay_on() || !now_s.is_finite() {
        return;
    }
    let frames = SOURCE.read().ok().and_then(|s| s.as_ref().map(|s| s.local_delay)).unwrap_or(0);
    if frames > 0 {
        if let Ok(mut delay) = DELAY_UNTIL.lock() {
            *delay = Some(now_s + f64::from(frames) / HZ);
        }
    }
}

/// The remaining skill delay of a Fire Wall press at `now_s` (None = the press may start).
pub fn press_delay(skill: u32, now_s: f64) -> Option<f64> {
    if skill != ID || !delay_on() {
        return None;
    }
    let until = DELAY_UNTIL.lock().ok().and_then(|delay| *delay)?;
    (now_s < until).then_some(until - now_s)
}

/// The console receipt of the install line.
pub(crate) fn receipt() -> String {
    let Ok(source) = SOURCE.read() else { return "values WITHHELD (source lock poisoned)".into() };
    let Some(s) = source.as_ref() else { return "values WITHHELD (source unavailable)".into() };
    let rank = rank();
    format!(
        "rank {rank} (HOST POLICY D2R_SKILL_LEVEL): wall at the SC release (LEGACY SrvDo024 at the do frame); mana {}/256 checked at the release and paid once after the wall is built (LEGACY ExecuteSkill: no srvstfunc); no wall and no charge at a town target; maker Range {} updates at the rank; skill delay {} frames from the paid release, a press while it runs is refused ({}=0 off; localdelay as the skill's own delay HYPOTHESIS); {}; SearchOpenXY client target search not applied (UNRESOLVED); damage synergy 0 (HOST POLICY); interrupt UNSUPPORTED",
        s.mana.cost256(rank), maker_updates(s, rank), s.local_delay, DELAY_ENV, collision_receipt(s)
    )
}

fn collision_receipt(s: &Source) -> String {
    if !collision_on() {
        return format!("target clearance, LineOfSight and maker wall stop off ({COLLISION_ENV}=0)");
    }
    let los = s.line_of_sight.map_or("no LineOfSight test".to_owned(), |m| format!("LineOfSight ray target -> caster with mask 0x{m:04x} refuses the press"));
    format!(
        "collide (plan collision grid; none loaded = not applied): target clearance mask 0x0005 with maker Size {} (no wall, no charge); {los} (LEGACY SKILLS_StartSkill; doors as the grid's DOOR bits); maker stops at WALL / MISSILE_BARRIER with mask 0x{:04x} (LEGACY SrvDo06, D2R HYPOTHESIS); unknown cells closed (AUTHORED); {COLLISION_ENV}=0 off",
        s.maker_size, s.maker_mask
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, &str)]) -> Row {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// The installed Fire Wall columns (skills.txt row 51) the file evaluates.
    fn fixture() -> Row {
        row(&[
            ("skill", "Fire Wall"), ("*Id", "51"), ("charclass", "sor"), ("srvdofunc", "24"), ("srvmissilea", "firewallmaker"),
            ("srvmissileb", "firewall"), ("anim", "SC"), ("localdelay", "35"), ("minmana", "1"), ("manashift", "8"), ("mana", "22"),
            ("lvlmana", "1"), ("interrupt", "1"), ("calc1", "par1"), ("Param1", "0"), ("Param7", "1"), ("Param8", "4"), ("HitShift", "4"),
            ("EType", "fire"), ("EMin", "15"), ("EMax", "20"), ("LineOfSight", "4"), ("SearchOpenXY", "1"),
        ])
    }

    /// The installed `firewallmaker` / `firewall` columns the contact rule needs.
    fn missiles() -> (MissileRow, MissileRow) {
        let maker = MissileRow { name: MAKER.into(), id: 68, vel: 12, max_vel: 12, collide_type: 8, last_collide: true, size: 1, srv_do_func: 6, clt_do_func: 6, ..Default::default() };
        let flame = MissileRow { name: FLAME.into(), id: 69, range: 90, collide_type: 3, collision: true, size: 1, srv_do_func: 5, clt_do_func: 5, srv_dmg_func: 3, d_param1: 19, skill: NAME.into(), ..Default::default() };
        (maker, flame)
    }

    const RANGE: &str = "7 +  (lvl *  2)";

    #[test]
    fn rank_cost_maker_length_and_delay() {
        let (maker, flame) = missiles();
        let s = read_source(&fixture(), &maker, &flame, RANGE).unwrap();
        for (rank, mana) in [(1, 22), (2, 23), (20, 41)] {
            assert_eq!(s.mana.cost256(rank), mana * 256, "rank {rank}");
        }
        for (rank, updates) in [(1, 9), (2, 11), (20, 47)] {
            assert_eq!(maker_updates(&s, rank), updates, "rank {rank}");
        }
        assert_eq!(s.local_delay, 35);
        // LineOfSight 4 = DOOR | MISSILE_BARRIER; maker Size 1, CollideType 8 mask.
        assert_eq!((s.line_of_sight, s.maker_size, s.maker_mask), (Some(0x0804), 1, 0x0185));
    }

    #[test]
    fn row_refusals() {
        let skill = fixture();
        let (maker, flame) = missiles();
        for (key, value) in [
            ("srvdofunc", "23"), ("srvstfunc", "1"), ("usemanaondo", "1"), ("srvmissile", "firebolt"), ("globaldelay", "25"), ("Param1", "3"),
            ("EType", "cold"), ("anim", "SQ"), ("srvmissileb", "blaze"), ("*Id", "46"), ("localdelay", "x"), ("LineOfSight", "6"),
        ] {
            let mut bad = skill.clone();
            bad.insert(key.into(), value.into());
            assert!(read_source(&bad, &maker, &flame, RANGE).is_err(), "{key} {value}");
        }
        let mut killing = flame.clone();
        killing.collide_kill = true;
        assert!(read_source(&skill, &maker, &killing, RANGE).is_err(), "CollideKill would end the flame at the first unit");
        let mut hit = maker.clone();
        hit.srv_hit_func = 1;
        assert!(read_source(&skill, &hit, &flame, RANGE).is_err(), "a maker hit callback is another source");
        assert!(read_source(&skill, &maker, &flame, "min(3, lvl)").is_err(), "an unported Range expression");
        let mut blank = skill.clone();
        blank.remove("localdelay");
        assert_eq!(read_source(&blank, &maker, &flame, RANGE).unwrap().local_delay, 0);
    }

    /// The installed rows: cost 10496/256, 47 maker updates at rank 20, delay 35 frames.
    #[test]
    fn installed_fire_wall_rows() {
        let game = d2r_assets::gamefiles::require();
        let excel = |name: &str| game.read(&format!("data/global/excel/{name}")).unwrap_or_else(|e| panic!("{name}: {}", e.0));
        let (skills, missiles) = (excel("skills.txt"), excel("missiles.txt"));
        let skills = crate::map_particles::cast::tsv_rows(&skills);
        let skill = skills.iter().find(|r| int(r, "*Id") == Some(ID as i32)).expect("skills.txt row 51");
        let table = Tsv::parse(&missiles);
        let (maker, flame) = (MissileRow::find(&table, MAKER).expect("firewallmaker row"), MissileRow::find(&table, FLAME).expect("firewall row"));
        let range = table.rows.iter().find(|r| table.get(r, "Missile") == MAKER).map(|r| table.get(r, "Range").to_owned()).unwrap();
        let s = read_source(skill, &maker, &flame, &range).unwrap();
        assert_eq!((s.mana.cost256(20), maker_updates(&s, 20), s.local_delay), (10496, 47, 35));
    }

    fn missiles_tsv() -> Vec<u8> {
        let header = "Missile\t*ID\tVel\tMaxVel\tRange\tCollideType\tLastCollide\tCollision\tSize\tpSrvDoFunc\tpCltDoFunc\tpSrvHitFunc\tpSrvDmgFunc\tdParam1\tSkill";
        let maker = format!("{MAKER}\t68\t12\t12\t{RANGE}\t8\t1\t0\t1\t6\t6\t0\t0\t0\t");
        let flame = format!("{FLAME}\t69\t0\t0\t90\t3\t0\t1\t1\t5\t5\t0\t3\t19\t{NAME}");
        format!("{header}\n{maker}\n{flame}\n").into_bytes()
    }

    #[test]
    fn non_retail_install_skips_without_error_and_retail_stays_strict() {
        let missiles = missiles_tsv();
        let read_ok = |_path: &str| Ok(missiles.clone());
        let read_unused = |path: &str| -> Result<Vec<u8>, String> { panic!("unexpected read of {path}") };

        assert_eq!(install_with_retail(&read_ok, &fixture(), true, true), Ok(()));
        assert!(installed());

        assert_eq!(install_with_retail(&read_unused, &fixture(), true, false), Ok(()));
        assert!(!installed(), "non-retail skill identity clears live source");

        for (key, value) in [("charclass", ""), ("charclass", "nec"), ("skill", "Custom Wall")] {
            assert_eq!(install_with_retail(&read_ok, &fixture(), true, true), Ok(()));
            assert!(installed());
            let mut repurposed = fixture();
            repurposed.insert(key.into(), value.into());
            assert_eq!(install_with_retail(&read_unused, &repurposed, true, true), Ok(()), "{key}={value:?}");
            assert!(!installed(), "{key}={value:?} must not publish live source");
        }

        let mut broken_retail = fixture();
        broken_retail.insert("srvdofunc".into(), "23".into());
        assert!(install_with_retail(&read_ok, &broken_retail, false, true).is_err());

        let mut wrong_id = fixture();
        wrong_id.insert("*Id".into(), "46".into());
        assert!(install_with_retail(&read_ok, &wrong_id, false, true).is_err());
    }
}
