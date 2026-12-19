//! Blaze (skills.txt 46) as a castapi skill: a port from native formula and movement studies.
//!
//! Ported work (wiki/Skills/Sorceress/046-Blaze):
//! - State duration `dm12` (PORT, native formula evaluation): for level L > 0,
//!   trunc(110 L / (L + 6)) * (Param2 - Param1) / 100 + Param1, capped at Param2 (Param1 50, Param2 500):
//!   117, 171, 212, 297, 428, 500 at levels 1, 2, 3, 6, 20, 60. The state-duration sink adds it to the game
//!   counter; one counter step per game update (40-unit quantum).
//! - Trail births (PORT, native movement order and walk-trail controls): while the state lasts, every walking update first calls
//!   the trail helper, which creates one `srvmissilea` (blaze, 67) flame at the actor's current integer cell when
//!   the movement-cell flag is set; the path advance then clears the flag and sets it again when the cell changes.
//!   So a flame is born at the first update after the actor entered a new cell, at that cell.
//! - Flame placement (PORT, native creator and path allocation): the creator keeps the integer cell; the
//!   stationary path allocation centres it (cell + 0.5).
//! - Flame life (PORT, native lifetime controls): Range `90 + (lvl * 25)` = 115 frames at level 1 (4.6 s at
//!   25 Hz) with effect.isRunning, then the source soft stop (hardKillOnDestroy false).
//! - Program (PORT of the source-filter predicate, firewall): `ground_fire_big` entity `entity_vfx_blaze`
//!   selects `vfx_ground_fire_firewall.particles`; the default-filter `vfx_ground_fire_big` does not pass.
//!
//! Runs through the tick per-cast ticker ([`BlazeTicker`]): at every 25 Hz game frame k >= 0 from the
//! release while k < dm12, [`Trail`] takes the caster root's cell (`TickCtx::caster_pos`, the avatar
//! root hook) and a flame starts at once at the cell it returns. The cast itself plays the caster overlay only.
//!
//! Host policies and open differences (first-flame console line):
//! - update clock 25 Hz from the release (HYPOTHESIS: native quantum 40 input units, physical units UNRESOLVED);
//! - the walking-update test is the root cell change between game frames (the viewer has no path-advance event);
//! - the caster root is the last root seen while another avatar is active (no births then);
//! - the last trail update is k < duration (state expiry vs walking update order in one counter step UNRESOLVED);
//! - any avatar cell change counts as a walking update's cell change (teleports included: HYPOTHESIS);
//! - Blaze passive velocitypercent +2 L not applied to the viewer's walk speed (UNRESOLVED);
//! - skill level 1 (AUTHORED); no damage, no sound (sound).
use super::super::cast::{caster_plan, int, json_of, tsv_rows, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT, SKILL_LEVEL};
use super::firewall::{cell_of, range_expr, source_program, WORLD_PER_SUBTILE};
use super::{CastInput, CastSkill, CastTicker, Fixed, TickCtx, TickOut, EffectUnit};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const BLAZE: u32 = 46;
pub const OFF_ENV_BLAZE: &str = "D2R_BLAZE";

pub const BLAZE_SOURCES: &[&str] = &[
    "Blaze",
    "fireball (Source-skill filter selection and predicate)",
    "SKILLS_SrvDo023_Blaze_EnergyShield_SpiderLay, SKILLS_CreateBlazeMissile, MISSMODE_SrvDo05_FireWall_ImmolationFire_MeteorFire_MoltenBoulderFirePath",
    "native dm12 formula controls",
    "native state lifetime controls",
    "native movement update order",
    "walking trail fixture with cell transitions",
    "native creator position and path, flame lifetime and event clock",
    "single flame component recording (1080p60)",
];

/// `dm12` with (Param1, Param2) at level `lvl` (native integer order).
pub fn dm12(lvl: i32, min: i32, max: i32) -> i32 {
    if lvl <= 0 {
        return 0;
    }
    (110 * lvl / (lvl + 6) * (max - min) / 100 + min).min(max)
}

/// Per-update trail rule: feed the actor's integer cell at each walking update (before the path advance of that
/// update); returns the cell of the flame born at this update.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    last: Option<[i32; 2]>,
}
impl Trail {
    pub fn update(&mut self, cell: [i32; 2]) -> Option<[i32; 2]> {
        let born = matches!(self.last, Some(l) if l != cell).then_some(cell);
        self.last = Some(cell);
        born
    }
}

/// The Blaze chain from the installed tables: (flame plan, state duration in updates).
pub fn blaze_plan(read: Read, skill: u32, name: &str) -> std::result::Result<(MissilePlan, i32, BTreeMap<String, String>), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(skill as i32)).ok_or(format!("skills.txt has no row {skill}"))?.clone();
    if int(&s, "srvdofunc") != Some(23) {
        return Err(format!("{name} srvdofunc {:?} (only 23 ported)", int(&s, "srvdofunc")));
    }
    if s.get("auralencalc").map(String::as_str) != Some("dm12") {
        return Err(format!("{name} auralencalc {:?} (dm12 ported)", s.get("auralencalc")));
    }
    let duration = dm12(SKILL_LEVEL, int(&s, "Param1").unwrap_or(0), int(&s, "Param2").unwrap_or(0));
    let flame = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or(format!("{name} srvmissilea"))?.clone();
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let f = missiles.iter().find(|r| r.get("Missile") == Some(&flame)).ok_or(format!("missiles.txt has no row {flame}"))?;
    if int(f, "pSrvDoFunc") != Some(5) {
        return Err(format!("{flame} pSrvDoFunc {:?} (5 ported)", int(f, "pSrvDoFunc")));
    }
    let range = range_expr(f.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)?;
    let map = json_of(read, MISSILES_JSON)?;
    let (entity, program, offset) = source_program(read, &map, &flame, name)?;
    let plan = MissilePlan {
        skill,
        skill_name: name.into(),
        creation: Creation::Single,
        missile: flame,
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: range as f32,
        accel: 0,
        light: int(f, "Light"),
        explosion: None,
        always_explode: false,
        entity,
        program,
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    };
    Ok((plan, duration, s))
}

/// One flame unit at a cell, born `delay_s` after the release (for the follow hook).
pub fn flame_unit(plan: &MissilePlan, cast: &CastInput, cell: [i32; 2], floor_y: f32, delay_s: f32) -> EffectUnit {
    let w = WORLD_PER_SUBTILE;
    let mut u = EffectUnit::ground(plan, cast, [(cell[0] as f32 + 0.5) * w, floor_y, (cell[1] as f32 + 0.5) * w], delay_s, plan.range_s());
    u.motion = Arc::new(Fixed { dir: [0.0, 0.0, 1.0] });
    u.label = "Blaze flame".into();
    u
}

/// Cell of the avatar root for [`Trail::update`].
pub fn avatar_cell(root: [f32; 3]) -> [i32; 2] {
    cell_of(root)
}

/// The state duration (dm12 updates) of the plan read (one table read per run; level 1 = 117 if none was read).
static DURATION: std::sync::Mutex<Option<i32>> = std::sync::Mutex::new(None);

/// The trail of one cast: game frame `frame` with the caster cell -> (born cell, done). Update k = frame -
/// `release_frame` (frames before the release do nothing); the state lasts while k < `duration`.
#[derive(Clone, Debug)]
pub struct BlazeTrail {
    pub release_frame: u32,
    pub duration: i32,
    pub trail: Trail,
}
impl BlazeTrail {
    pub fn frame(&mut self, frame: u32, cell: [i32; 2]) -> (Option<[i32; 2]>, bool) {
        if frame < self.release_frame {
            return (None, false);
        }
        let k = (frame - self.release_frame) as i32;
        if k >= self.duration {
            return (None, true);
        }
        (self.trail.update(cell), k + 1 >= self.duration)
    }
}

/// tick ticker of one Blaze cast.
pub struct BlazeTicker {
    pub trail: BlazeTrail,
    pub flames: usize,
    /// The paid release's state (rank length, flame life, one state per caster).
    state: Option<crate::classfx::blaze::Begun>,
}
impl CastTicker for BlazeTicker {
    fn frame(&mut self, frame: u32, ctx: &TickCtx) -> TickOut {
        // A later paid recast took the caster's one Blaze state (ApplyStateEffect).
        if self.state.is_some_and(|b| !crate::classfx::blaze::current(b.generation)) {
            return TickOut { units: Vec::new(), done: true };
        }
        let (born, done) = self.trail.frame(frame, avatar_cell(ctx.caster_pos));
        let mut out = TickOut { units: Vec::new(), done };
        if let Some(b) = self.state.filter(|_| done) {
            crate::classfx::blaze::end_state(b.generation);
        }
        // No flame while the caster stands in town (SKILLS_CreateBlazeMissile).
        let born = born.filter(|_| self.state.is_none() || !crate::classfx::blaze::caster_in_town(ctx.caster_pos));
        if let Some(cell) = born {
            let mut u = flame_unit(ctx.plan, ctx.cast, cell, ctx.caster_pos[1], 0.0);
            // Born at this frame: no wait for the release (EffectUnit::ground adds it).
            u.delay_s = 0.0;
            if let Some(b) = self.state {
                // The flame life is Range at the state's rank.
                u.life_s = b.flame_frames as f32 / super::super::diablo::CLASSIC_HZ;
                u.missile_frames = Some((b.flame_frames as f32, super::super::diablo::CLASSIC_HZ));
            }
            if self.flames == 0 {
                u.policies = policies(ctx.plan, &self.trail);
                if self.state.is_some() {
                    u.policies.push(format!("classes CL1.skill-46: {}", crate::classfx::blaze::receipt()));
                }
            }
            self.flames += 1;
            out.units.push(u);
        }
        out
    }
}

fn policies(plan: &MissilePlan, t: &BlazeTrail) -> Vec<String> {
    vec![
        format!("state: dm12 = {} updates at level {SKILL_LEVEL} (PORT native duration formula); updates k = game frame - {} (release) at 25 Hz (HYPOTHESIS: native quantum 40 input units)", t.duration, t.release_frame),
        "trail: a flame at the update after the caster root's integer cell changed, at that cell, centred (PORT movement order, walking trail and creator position controls); the cell change between game frames stands for the path-advance flag (HOST POLICY); teleports count (HYPOTHESIS)".into(),
        format!("flame: {} -> {} for Range {} frames = {} s, effect.isRunning, then the source soft stop (PORT native flame lifetime controls, source-filter predicate)", plan.missile, plan.program, plan.range_frames, plan.range_s()),
        format!("not applied: the passive velocitypercent +2 L (UNRESOLVED), state expiry vs update order (UNRESOLVED); flames on the caster floor height; level {SKILL_LEVEL} (AUTHORED); no damage, no sound; {OFF_ENV_BLAZE}=0 turns the skill off"),
    ]
}

pub struct Blaze;
pub static BLAZE_SKILL: Blaze = Blaze;

impl CastSkill for Blaze {
    fn id(&self) -> u32 {
        BLAZE
    }
    fn sources(&self) -> &'static [&'static str] {
        BLAZE_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV_BLAZE, "turned off by D2R_BLAZE=0"))
    }
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let (mut plan, duration, s) = blaze_plan(read, BLAZE, "Blaze")?;
        if let Ok(mut g) = DURATION.lock() {
            *g = Some(duration);
        }
        match caster_plan(read, &s) {
            Ok(c) => plan.caster = c,
            Err(e) => plan.caster_withheld = Some(e),
        }
        Ok(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        // The cast plays the caster overlay; the flames come from the ticker.
        Some(Ok(Vec::new()))
    }
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        // The paid release takes the caster's one Blaze state at the skill rank.
        let state = crate::classfx::blaze::begin_state(super::super::cast::clock(f64::NAN));
        let duration = state.map(|b| b.state_frames).unwrap_or_else(|| DURATION.lock().ok().and_then(|g| *g).unwrap_or(117));
        let release_frame = (cast.release.time.max(0.0) * super::super::diablo::CLASSIC_HZ).ceil() as u32;
        Some(Box::new(BlazeTicker { trail: BlazeTrail { release_frame, duration, trail: Trail::default() }, flames: 0, state }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn dm12_matches_the_native_formula() {
        // Native duration controls: levels 1, 2, 3, 6, 20, 60, 99 -> 117, 171, 212, 297, 428, 500, 500; 0 and negative -> 0.
        let got: Vec<i32> = [1, 2, 3, 6, 20, 60, 99, 0, -1].iter().map(|&l| dm12(l, 50, 500)).collect();
        assert_eq!(got, vec![117, 171, 212, 297, 428, 500, 500, 0, 0]);
    }

    #[test]
    fn trail_births_on_the_update_after_a_cell_change() {
        let mut t = Trail::default();
        let cells = [[10, 10], [10, 10], [11, 10], [11, 10], [11, 11], [12, 12]];
        let born: Vec<Option<[i32; 2]>> = cells.iter().map(|&c| t.update(c)).collect();
        assert_eq!(born, vec![None, None, Some([11, 10]), None, Some([11, 11]), Some([12, 12])]);
    }

    #[test]
    fn trail_runs_from_the_release_for_the_state_duration() {
        let mut t = BlazeTrail { release_frame: 3, duration: 4, trail: Trail::default() };
        // frames 1..=8, the caster walks one cell per frame from frame 2.
        let got: Vec<(Option<[i32; 2]>, bool)> = (1..=8).map(|f| t.frame(f, [f as i32, 0])).collect();
        assert_eq!(got, vec![(None, false), (None, false), (None, false), (Some([4, 0]), false), (Some([5, 0]), false), (Some([6, 0]), true), (None, true), (None, true)]);
    }

    /// In the walking trace, the actor cell before each update's path advance gives the 8 original birth requests.
    #[test]
    #[ignore = "requires D2R_BLAZE_TRAIL_CASES pointing to the recorded comparison JSON"]
    fn trail_matches_the_walk_bridge_proof() {
        let path = std::env::var_os("D2R_BLAZE_TRAIL_CASES").expect("set D2R_BLAZE_TRAIL_CASES");
        let p: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let q = |v: &Value| [v[0].as_i64().unwrap(), v[1].as_i64().unwrap()];
        let mut t = Trail::default();
        let mut got = Vec::new();
        for s in p["steps"].as_array().unwrap() {
            let before = q(&s["positionBeforeQ16"]).map(|v| v.div_euclid(65536) as i32);
            if let Some(c) = t.update(before) {
                got.push((s["inputOrdinal"].as_i64().unwrap(), c));
            }
        }
        let want: Vec<(i64, [i32; 2])> = p["birthRequests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| (b["inputOrdinal"].as_i64().unwrap(), [b["x"].as_i64().unwrap() as i32, b["y"].as_i64().unwrap() as i32]))
            .collect();
        assert_eq!(want.len(), 8);
        assert_eq!(got, want);
        for b in p["birthRequests"].as_array().unwrap() {
            assert_eq!(b["missile"], 67);
        }
    }

    #[test]
    #[ignore = "reads the installed tables (D2R_GAME_FILES)"]
    fn blaze_plan_from_the_tables() {
        let (plan, duration, _) = blaze_plan(&read, BLAZE, "Blaze").unwrap();
        assert_eq!(plan.missile, "blaze");
        assert_eq!(duration, 117);
        assert_eq!(plan.range_frames, 115.0);
        assert_eq!(plan.program, "data/hd/vfx/particles/missiles/ground_fire_big/vfx_ground_fire_firewall.particles");
        assert!(BLAZE_SKILL.plan(&read).is_ok());
    }
}
