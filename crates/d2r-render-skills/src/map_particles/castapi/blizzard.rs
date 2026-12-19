//! Blizzard (skills.txt 59) as a castapi skill.
//!
//! - [`children`] ports the client selector arithmetic from fixed-input emulation.
//!   The regression test compares all 25 recorded events. IDs 159/160 are sharp and 161/162 round.
//!   This comparison does not establish the live seed, timing or server placement.
//! - The reference playback uses 2.0 HD per cell and landing at 0.96 s. Each child has
//!   world position centre + (x * 2, 0, y * 2) HD with identity
//!   rotation, the projectile stream from release + tick / 25 s to its own finite end (UnitDefinitions
//!   hardKillOnDestroy false), the impact stream at child age = landing, also to its own end, the cast overlay
//!   on the caster from the cast start (the cast caster port, played by the framework).
//!
//! Installed skill and missile parameters ([`blizzard_plan`]): skills.txt row 59 (calc1 = par1 =
//! radius 7, calc2 = par3 = interval 4, cltmissilea blizzardcenter, castoverlay ice_cast_3), missiles.txt
//! blizzardcenter (pCltDoFunc 13, Range 100 ticks, CltSubMissile1 .. CltSubMissile2 = ids 159 .. 162), the child
//! rows (pCltDoFunc 1 with CltParam1 / CltParam2 = 120 / 5 = landing tick 24, pCltHitFunc 19 with
//! CltHitSubMissile1 / 2 = the impact rows), missiles.json -> HD entity -> program.
//!
//! castapi mapping: [`MissilePlan`] = the sharp child (top) plus the other programs as
//! [`unit_sub`] plans; every unit is [`Fixed`] at its cell with identity heading; streams keep
//! effect.isRunning (`running_for_life` false); a unit lives for its landing (children) or its row Range
//! (impacts), then ticks until it draws nothing, at most `AFTER_RANGE_CAP_S` (cast, AUTHORED); the pack host
//! is [`Still`] (the reference always-running long controls).
//!
//! Host policies and open differences:
//! - centre: the cast target point (HOST POLICY). The reference fixture placed it 8 HD ahead.
//! - selector inputs: the host reuses the emulation centre cell (128, 128) and missile seed (0x12345678, 666)
//!   for every cast. These fix the pattern independently of the cast target.
//!   The reseed high word 666 is the classic seed constant (SEED_InitLowSeed).
//! - offset range: 2 * (radius - 1) - 1 and offset radius - 1 - roll reproduce the replayed radius 7; other radii
//!   are a HYPOTHESIS (calc1 = par1 is level independent, so level 1 never reaches them).
//! - rotation: a UnitRoot
//!   rotationOverride is used only when its entity sets doNotInheritRotation; every installed Blizzard entity sets it
//!   false (their 45 degree override about Y is not selected, PORT), so the unit keeps its heading. Heading:
//!   identity, the reference player's (the children have no source velocity; their initial heading is UNRESOLVED).
//! - impact choice: CltHitSubMissile1 / 2 name rows whose entities share one program, so the pick is not needed.
//! - height: the cast target floor for every child (flat floor as the fixture; terrain per child UNRESOLVED).
//! - no damage, no collision, no chill; seeds: native rule, root word FNV-1a32(program#cast) (cast HOST
//!   POLICY); lights: the programs' own Light layers through cast `light_input` (light1124).
use super::super::cast::{caster_plan, tsv_rows, CasterPlan, Creation, MissilePlan, Read, MISSILES_TXT, SKILLS_TXT};
use super::{unit_sub, CastInput, CastSkill, EffectMotion, EffectUnit, Fixed, Scaled};
use d2r_particles::pvm::EffectInstance;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const BLIZZARD: u32 = 59;
/// Classic client missile clock (25 Hz ticks).
pub const TICK_HZ: f32 = 25.0;
/// Viewer world units per classic subtile (x -> world x, y -> world z; nativeUnitsPerCell 2.0 of the fixture).
pub const WORLD_PER_CELL: f32 = 2.0;
/// Classic seed high word (SEED_InitLowSeed); the selector reseeds with (centre x + tick, 666).
pub const SEED_HIGH: u32 = 666;
/// Fixed inputs for the reference selector emulation.
pub const FIXTURE_CENTRE: [i32; 2] = [128, 128];
pub const FIXTURE_SEED: [u32; 2] = [0x1234_5678, SEED_HIGH];
pub const OFF: &str = "turned off by D2R_BLIZZARD=0";
const MISSILES_JSON: &str = "data/hd/missiles/missiles.json";

/// Sources and scope of the Blizzard comparisons in the cast report.
pub const BLIZZARD_SOURCES: &[&str] = &[
    "Blizzard clip and renderer baseline",
    "installed skill, missile and HD entity bindings",
    "classic shard placement reference only (D2MOO 2eef3a65, MissMode.cpp, server frame and offset rules differ)",
    "recorded client selector output (25 children, 11 sharp / 14 round, landing 24 ticks)",
    "client selector emulation (centre (128, 128), seed (0x12345678, 666), RNG and offset rules)",
    "reference playback (child world position, stream start/end, impact at landing)",
    "mixed Blizzard sequence recording (1080p60)",
    "Skill casts (caster overlay ice_cast_3)",
];

fn int_of(r: &BTreeMap<String, String>, k: &str) -> Option<i32> {
    r.get(k).filter(|v| !v.is_empty()).and_then(|v| v.parse().ok())
}
fn json_of(read: Read, rel: &str) -> std::result::Result<Value, String> {
    serde_json::from_slice(&read(rel)?).map_err(|e| format!("{rel}: {e}"))
}

/// Client RNG step used in the selector emulation: state = low * 0x6ac690c5
/// + high (64-bit), new low / high = its halves; result lo + low % (hi - lo + 1), or lo when hi <= lo.
pub fn roll(state: &mut [u32; 2], lo: i32, hi: i32) -> i32 {
    if hi <= lo {
        return lo;
    }
    let full = state[0] as u64 * 0x6ac6_90c5 + state[1] as u64;
    *state = [full as u32, (full >> 32) as u32];
    lo + (state[0] % (hi - lo + 1) as u32) as i32
}

/// Selector inputs: table parameters plus the fixture inputs.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Field {
    /// skills.txt calc1 (= par1).
    pub radius: i32,
    /// skills.txt calc2 (= par3), emission cadence in ticks.
    pub interval: u32,
    /// blizzardcenter Range (ticks the selector runs).
    pub ticks: u32,
    /// missiles.txt ids of CltSubMissile1 .. CltSubMissile2.
    pub ids: (i32, i32),
    /// Child landing tick: CltParam1 / CltParam2 of the child rows.
    pub landing_ticks: u32,
    pub centre: [i32; 2],
    pub seed: [u32; 2],
}

/// One created child: selector tick, missiles.txt id, cell offset from the centre.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Child {
    pub tick: u32,
    pub id: i32,
    pub dx: i32,
    pub dy: i32,
}

/// Emulated client selector: every tick one id roll in the CltSubMissile range (before the cadence check),
/// every `interval` ticks a reseed (centre x + tick, 666), two offset rolls in 0 ..= 2 (radius - 1) - 1 and one
/// child at centre + (radius - 1) - roll.
pub fn children(f: &Field) -> Vec<Child> {
    let mut state = f.seed;
    let half = f.radius - 1;
    let span = 2 * half - 1;
    let mut out = Vec::new();
    for tick in 0..f.ticks {
        let id = roll(&mut state, f.ids.0, f.ids.1);
        if f.interval > 0 && tick % f.interval == 0 {
            state = [(f.centre[0] + tick as i32) as u32, SEED_HIGH];
            let rx = roll(&mut state, 0, span);
            let ry = roll(&mut state, 0, span);
            out.push(Child { tick, id, dx: half - rx, dy: half - ry });
        }
    }
    out
}

/// One HD missile entity and its program.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct BlizzardMissile {
    pub missile: String,
    pub id: i32,
    /// missiles.txt Range (25 Hz ticks).
    pub range: i32,
    pub entity: String,
    pub program: String,
    pub offset: [f32; 3],
    pub scale: f32,
    /// UnitRoot rotationOverride (stored; selected only with `do_not_inherit_rotation`).
    pub rotation_override: Option<[f32; 4]>,
    /// UnitRoot doNotInheritRotation: true selects the override branch, false the unit heading.
    pub do_not_inherit_rotation: bool,
    /// missiles.txt Size (collision footprint), GetHit, LastCollide.
    pub size: i32,
    pub get_hit: bool,
    pub last_collide: bool,
}

/// Blizzard from the installed tables.
#[derive(Clone, Debug, serde::Serialize)]
pub struct BlizzardPlan {
    pub field: Field,
    /// Child units by id (159 .. 162).
    pub children: Vec<BlizzardMissile>,
    /// Impact rows (CltHitSubMissile1 / 2), one program.
    pub impacts: Vec<BlizzardMissile>,
    pub caster: Option<CasterPlan>,
    pub caster_withheld: Option<String>,
}
impl BlizzardPlan {
    pub fn landing_s(&self) -> f32 {
        self.field.landing_ticks as f32 / TICK_HZ
    }
    pub fn child(&self, id: i32) -> Option<&BlizzardMissile> {
        self.children.iter().find(|u| u.id == id)
    }
    pub fn child_program(&self, id: i32) -> Option<&str> {
        self.child(id).map(|u| u.program.as_str())
    }
    pub fn impact(&self) -> &BlizzardMissile {
        &self.impacts[0]
    }
    /// Every program once (children, impact, caster), first wins.
    pub fn programs(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for p in self.children.iter().chain(&self.impacts).map(|u| u.program.clone()).chain(self.caster.iter().map(|c| c.program.clone())) {
            if !v.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                v.push(p);
            }
        }
        v
    }
}

/// `missiles.json` key of a missiles.txt name: the name, else `_` before its trailing digits (cast rule).
pub(crate) fn hd_key(map: &Value, name: &str) -> Option<String> {
    super::super::cast::hd_missile(map, name)
}

pub(crate) fn unit_of(read: Read, map: &Value, rows: &[BTreeMap<String, String>], name: &str) -> std::result::Result<BlizzardMissile, String> {
    let row = rows.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(name))).ok_or(format!("missiles.txt has no row {name}"))?;
    let id = int_of(row, "*ID").ok_or(format!("missiles.txt {name}: no *ID"))?;
    let range = int_of(row, "Range").filter(|r| *r > 0).ok_or(format!("missiles.txt {name}: no Range"))?;
    let entity = hd_key(map, name).ok_or(format!("{MISSILES_JSON} has no entry for {name}"))?;
    let path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &path)?;
    let mut rotation_override = None;
    let mut do_not_inherit_rotation = false;
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let of = |t: &str| comps.iter().find(|c| c["type"] == t).copied();
        if of("UnitRootComponent").is_some_and(|c| c["doNotInheritRotation"].as_bool() == Some(true)) {
            do_not_inherit_rotation = true;
        }
        if let Some(r) = of("UnitRootComponent").map(|c| &c["rotationOverride"]).filter(|r| r.is_object()) {
            let q = ["x", "y", "z", "w"].map(|k| r[k].as_f64().unwrap_or(0.) as f32);
            if q != [0., 0., 0., 1.] {
                rotation_override = Some(q);
            }
        }
    }
    let vfx = super::super::entity_vfx::resolve_one(&def, &path, None)?;
    Ok(BlizzardMissile {
        missile: name.to_string(),
        id,
        range,
        entity,
        program: vfx.program,
        offset: vfx.offset,
        scale: vfx.scale,
        rotation_override,
        do_not_inherit_rotation,
        size: int_of(row, "Size").unwrap_or(0),
        get_hit: int_of(row, "GetHit") == Some(1),
        last_collide: int_of(row, "LastCollide") == Some(1),
    })
}

/// skills.txt calc column of the literal form `parN` -> ParamN (other formulas not ported).
pub(crate) fn calc_par(s: &BTreeMap<String, String>, calc: &str) -> std::result::Result<i32, String> {
    let f = s.get(calc).map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    let n = f.strip_prefix("par").and_then(|d| d.parse::<u32>().ok()).ok_or(format!("skills.txt Blizzard {calc} {f:?}: only the parN form is ported"))?;
    int_of(s, &format!("Param{n}")).ok_or(format!("skills.txt Blizzard Param{n} empty"))
}

/// The Blizzard chain from the installed tables; `Err` names the first missing link.
pub fn blizzard_plan(read: Read) -> std::result::Result<BlizzardPlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int_of(r, "*Id") == Some(BLIZZARD as i32)).ok_or("skills.txt has no row 59")?;
    if int_of(s, "cltdofunc") != Some(28) {
        return Err(format!("skills.txt Blizzard cltdofunc {:?}: only 28 is ported", s.get("cltdofunc")));
    }
    let centre_name = s.get("cltmissilea").filter(|v| !v.is_empty()).cloned().ok_or("skills.txt Blizzard: no cltmissilea")?;
    let radius = calc_par(s, "calc1")?;
    let interval = calc_par(s, "calc2")?;
    if radius < 2 || interval < 1 {
        return Err(format!("radius {radius} / interval {interval} outside the ported selector"));
    }
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let centre = rows.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(&centre_name))).ok_or(format!("missiles.txt has no row {centre_name}"))?;
    if int_of(centre, "pCltDoFunc") != Some(13) {
        return Err(format!("{centre_name} pCltDoFunc {:?}: only 13 is ported", centre.get("pCltDoFunc")));
    }
    let ticks = int_of(centre, "Range").filter(|r| *r > 0).ok_or(format!("{centre_name}: no Range"))? as u32;
    let id_of = |col: &str| -> std::result::Result<i32, String> {
        let n = centre.get(col).filter(|v| !v.is_empty()).ok_or(format!("{centre_name}: no {col}"))?;
        rows.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(n))).and_then(|r| int_of(r, "*ID")).ok_or(format!("missiles.txt has no row {n}"))
    };
    let ids = (id_of("CltSubMissile1")?, id_of("CltSubMissile2")?);
    if ids.1 < ids.0 {
        return Err(format!("{centre_name}: CltSubMissile ids {ids:?} reversed"));
    }
    let map = json_of(read, MISSILES_JSON)?;
    let mut children = Vec::new();
    let mut landing = None;
    let mut impact_names: Vec<String> = Vec::new();
    for id in ids.0..=ids.1 {
        let row = rows.iter().find(|r| int_of(r, "*ID") == Some(id)).ok_or(format!("missiles.txt has no id {id}"))?;
        let name = row.get("Missile").cloned().unwrap_or_default();
        if int_of(row, "pCltDoFunc") != Some(1) || int_of(row, "pCltHitFunc") != Some(19) {
            return Err(format!("{name}: pCltDoFunc {:?} / pCltHitFunc {:?}, only 1 / 19 are ported", row.get("pCltDoFunc"), row.get("pCltHitFunc")));
        }
        let (h, r) = (int_of(row, "CltParam1").unwrap_or(0), int_of(row, "CltParam2").unwrap_or(0));
        if h <= 0 || r <= 0 || h % r != 0 {
            return Err(format!("{name}: CltParam1 / CltParam2 {h} / {r} not a whole landing tick"));
        }
        let l = (h / r) as u32;
        if landing.is_some_and(|x| x != l) {
            return Err(format!("{name}: landing tick {l} differs from the other children"));
        }
        landing = Some(l);
        for col in ["CltHitSubMissile1", "CltHitSubMissile2"] {
            if let Some(n) = row.get(col).filter(|v| !v.is_empty()) {
                if !impact_names.iter().any(|x| x.eq_ignore_ascii_case(n)) {
                    impact_names.push(n.clone());
                }
            }
        }
        children.push(unit_of(read, &map, &rows, &name)?);
    }
    let impacts: Vec<BlizzardMissile> = impact_names.iter().map(|n| unit_of(read, &map, &rows, n)).collect::<std::result::Result<_, _>>()?;
    if impacts.is_empty() {
        return Err("Blizzard children name no CltHitSubMissile".into());
    }
    if impacts.iter().any(|u| !u.program.eq_ignore_ascii_case(&impacts[0].program)) {
        return Err(format!("impact rows {impact_names:?} map to different programs: selection UNRESOLVED"));
    }
    let (caster, caster_withheld) = match caster_plan(read, s) {
        Ok(c) => (c, None),
        Err(e) => (None, Some(e)),
    };
    Ok(BlizzardPlan {
        field: Field { radius, interval: interval as u32, ticks, ids, landing_ticks: landing.unwrap_or(0), centre: FIXTURE_CENTRE, seed: FIXTURE_SEED },
        children,
        impacts,
        caster,
        caster_withheld,
    })
}

/// The cast plan of one Blizzard row (no velocity: the children fall in place, the impacts stand).
pub fn row_plan(u: &BlizzardMissile) -> MissilePlan {
    MissilePlan {
        skill: BLIZZARD,
        skill_name: "Blizzard".into(),
        creation: Creation::Single,
        missile: u.missile.clone(),
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: u.range as f32,
        accel: 0,
        light: None,
        explosion: None,
        always_explode: false,
        entity: u.entity.clone(),
        program: u.program.clone(),
        offset: u.offset,
        programs: vec![super::super::entity_vfx::EntityVfx {
            entity: u.entity.clone(),
            program: u.program.clone(),
            offset: u.offset,
            scale: u.scale,
            track: None,
            hard_kill: false,
        }],
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    }
}

/// The table plan of the last [`CastSkill::plan`] call (viewer start), read by `spawn`.
static PLAN: Mutex<Option<BlizzardPlan>> = Mutex::new(None);

/// Pack simulation of a Blizzard stream: identity owner at the origin, effect.isRunning always true (the reference
/// long controls: 600-frame always-running captures of all four resources). buff packs its state overlays
/// with it too.
#[derive(Clone, Debug)]
pub struct Still {
    pub sim: d2r_particles::pvm::InstanceConfig,
}
impl crate::prepared::packaging::EffectSimulation for Still {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> std::result::Result<EffectInstance, String> {
        super::super::cast::new_instance(program, self.sim.clone()).map_err(|e| format!("{e:?}"))
    }
    fn before_frame(&self, inst: &mut EffectInstance, _frame: usize) {
        inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
        inst.set_effect_running(true);
    }
    fn label(&self) -> String {
        format!("still identity owner, always running, sim {:?}", self.sim)
    }
    fn complete_label(&self) -> bool {
        true // `sim` is the sole field and is in `label()`
    }
    // Vary the root seed for both Blizzard and the state overlays during pack sampling.
    fn reseeded(&self, root_word: u32) -> Option<crate::prepared::packaging::SimulationHost> {
        let sim = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Self { sim })))
    }
}

pub struct Blizzard;
pub static BLIZZARD_SKILL: Blizzard = Blizzard;

impl CastSkill for Blizzard {
    fn id(&self) -> u32 {
        BLIZZARD
    }
    fn sources(&self) -> &'static [&'static str] {
        BLIZZARD_SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some(("D2R_BLIZZARD", OFF))
    }
    /// Top plan = the first child row (sharp layer); the other child programs and the impact as unit sub-plans.
    fn plan(&self, read: Read) -> std::result::Result<MissilePlan, String> {
        let b = blizzard_plan(read)?;
        let mut top = row_plan(&b.children[0]);
        for u in b.children.iter().skip(1).chain(&b.impacts) {
            if !top.all().iter().any(|p| p.program.eq_ignore_ascii_case(&u.program)) {
                top.subs.push(unit_sub(row_plan(u)));
            }
        }
        top.caster = b.caster.clone();
        top.caster_withheld = b.caster_withheld.clone();
        if let Ok(mut g) = PLAN.lock() {
            *g = Some(b);
        }
        Ok(top)
    }
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        let sim = d2r_particles::pvm::InstanceConfig {
            seed: d2r_particles::pvm::SeedPolicy::Reference,
            slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot,
            allow_reference_stubs: true,
            missile_frames: Some((plan.range_frames, TICK_HZ)),
            ..Default::default()
        };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Still { sim })))
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<std::result::Result<Vec<EffectUnit>, String>> {
        Some(PLAN.lock().ok().and_then(|g| g.clone()).ok_or_else(|| "Blizzard plan not read at viewer start".to_string()).and_then(|b| units(&b, cast)))
    }
    /// Optional shard simulation for monster units (`D2R_BLIZZARD_HIT=1`). The generic hitend
    /// path already handles the drawn children because Blizzard is absent from OWNED_ELSEWHERE.
    /// Enabling both paths can cause duplicate hits.
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn super::CastTicker>> {
        if !std::env::var(SHARD_HIT_ENV).is_ok_and(|v| v == "1") {
            return None;
        }
        let b = PLAN.lock().ok().and_then(|g| g.clone())?;
        Some(Box::new(ShardHits::new(&b, cast)))
    }
}

/// Enable simulated shard hits. By default hitend handles the drawn children.
pub const SHARD_HIT_ENV: &str = "D2R_BLIZZARD_HIT";

/// One simulated shard: the game frame of its collision (cast clock), its sub-tile and its row.
#[derive(Clone, Debug, PartialEq)]
pub struct Shard {
    pub frame: u32,
    pub cell: [i64; 2],
    pub size: u8,
    pub missile: String,
}

/// Simulate shards using the drawn child cells. This reuse is a host assumption.
/// - Classic reference (D2MOO 2eef3a65, MissMode.cpp:975-1006,1042-1065):
///   `MISSMODE_SrvDo10_BlizzardCenter` calls `MISSMODE_CreateMissileWithCollisionCheck(calc1, calc2, SubMissile1, 5)`.
///   When the remaining frame count is a multiple of calc2, it reseeds with centre x + remaining frames.
///   Each axis uses roll - (calc1 - 1) with a roll in 0 ..= 2 (calc1 - 1) - 1.
///   It always uses SubMissile1 (`blizzard1`) and has no client ID draw.
/// - [`children`] rolls a client ID each tick, reseeds on emission with centre x + elapsed ticks and
///   uses (calc1 - 1) - roll. Equivalence of the two placement rules is unverified.
/// - `blizzard1`: pSrvDoFunc 3 (`MISSMODE_SrvDo03_..._Blizzard_...` -> `MISSMODE_HandleMissileCollision`), Range 9,
///   LastCollide 1 (collides on its last frame), Size 2, GetHit 1, CollideType 3. Hit frame = the shard's creation
///   frame + Range: HYPOTHESIS on the exact frame (the last frame of the Range, not one before).
/// - The collision mask 5 refusal of a cell is not ported (no collision grid here): every cell gets its shard.
/// - The host assumes creation at ceil(release * 25) + tick. Whether the client and server start
///   counting on the same frame is unresolved.
pub fn shards(b: &BlizzardPlan, cast: &CastInput) -> Vec<Shard> {
    use d2r_game::missile_collision::{cell_of, world_to_q16};
    let Some(row) = b.child(b.field.ids.0) else { return Vec::new() };
    let release = (cast.release.time.max(0.0) * TICK_HZ).ceil() as u32;
    let hit = if row.last_collide { row.range.max(0) as u32 } else { 0 };
    let mut out: Vec<Shard> = children(&b.field)
        .iter()
        .map(|ch| {
            let at = [cast.target[0] + ch.dx as f32 * WORLD_PER_CELL, cast.target[2] + ch.dy as f32 * WORLD_PER_CELL];
            Shard { frame: release + ch.tick + hit, cell: cell_of(world_to_q16(at[0], at[1])), size: row.size.clamp(0, 255) as u8, missile: row.missile.clone() }
        })
        .collect();
    out.sort_by_key(|s| s.frame);
    out
}

/// The live units a shard touches (d2r-game `footprints_touch`, the collide SOURCE port), ascending id.
pub fn shard_targets(shard: &Shard, units: &[super::units::Target]) -> Vec<u64> {
    units.iter().filter(|u| d2r_game::missile_unit_hit::footprints_touch(shard.size, shard.cell, u.size, u.cell())).map(|u| u.id).collect()
}

/// Simulated Blizzard shards hit the live monster units at their collision frame. A hit is
/// `damage(SKILL_DAMAGE)` (1, AUTHORED): the unit plays its get-hit clip
/// (missiles.txt GetHit 1 -> MONMODE_GETHIT, D2MOO SUnitDmg.cpp) and sound plays its Hit route (hit class
/// impact, the monster's HitSound, the missile HitSound `sorceress_blizzard_impact_1`).
/// NOT DRAWN: the cold state (skills.txt EType cold, ELen 100 -> `SUNITDMG_ApplyColdState`: states.txt `cold`
/// colorshift 108, light 150/215/255, onsound `impact_bluemotize_1`): the monster renderer has no state tint; the
/// onsound was requested from sound.
pub struct ShardHits {
    shards: Vec<Shard>,
    next: usize,
    hits: usize,
}
impl ShardHits {
    pub fn new(b: &BlizzardPlan, cast: &CastInput) -> Self {
        let shards = shards(b, cast);
        if let Some(s) = shards.first() {
            println!(
                "906 Blizzard hits: {} simulated shards ({} Size {}, hit at creation + Range {} frames, LastCollide), first at game frame {}; damage {} per hit (AUTHORED), get-hit clip, sound Hit route; cold state NOT DRAWN",
                shards.len(),
                s.missile,
                s.size,
                b.child(b.field.ids.0).map_or(0, |r| r.range),
                s.frame,
                crate::map_units::SKILL_DAMAGE
            );
        }
        Self { shards, next: 0, hits: 0 }
    }
}
impl super::CastTicker for ShardHits {
    fn frame(&mut self, frame: u32, _ctx: &super::TickCtx) -> super::TickOut {
        let mut live = None;
        while let Some(s) = self.shards.get(self.next).filter(|s| s.frame <= frame) {
            let units = live.get_or_insert_with(super::units::live_targets);
            for id in shard_targets(s, units) {
                let r = crate::map_units::damage(id, crate::map_units::SKILL_DAMAGE, "Blizzard", Some(&s.missile));
                self.hits += 1;
                println!("906 Blizzard shard {} (game frame {}) hit unit {id}: {r:?}", self.next, s.frame);
            }
            self.next += 1;
        }
        let done = self.next >= self.shards.len();
        if done {
            println!("906 Blizzard hits done: {} unit hits from {} shards", self.hits, self.shards.len());
        }
        super::TickOut { units: Vec::new(), done }
    }
}

/// The rotation a Blizzard unit draws with: the stored override when the entity selects it
/// (doNotInheritRotation), else none (the unit heading).
impl BlizzardMissile {
    pub fn selected_rotation(&self) -> Option<[f32; 4]> {
        self.rotation_override.filter(|_| self.do_not_inherit_rotation)
    }
}

/// A fixed unit whose entity selects the rotationOverride branch.
struct Override {
    q: [f32; 4],
}
impl EffectMotion for Override {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0; 3], [0.0, 0.0, 1.0])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.q)
    }
}

/// One fixed Blizzard unit (always running, no missile clock: the reference player); identity heading unless the
/// entity selects its rotationOverride.
pub(crate) fn unit(u: &BlizzardMissile, anchor: [f32; 3], delay_s: f32, life_s: f32, label: &str) -> EffectUnit {
    let program = &u.program;
    let motion: Arc<dyn EffectMotion> = match u.selected_rotation() {
        Some(q) => Arc::new(Override { q }),
        None => Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
    };
    let motion: Arc<dyn EffectMotion> = if u.scale == 1.0 {
        motion
    } else {
        Arc::new(Scaled { inner: motion, scale: u.scale })
    };
    EffectUnit {
        missile: None,
        program: program.to_string(),
        anchor,
        delay_s,
        life_s,
        offset: u.offset,
        track: None,
        missile_frames: None,
        motion,
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label: label.to_string(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

/// The units of one cast: per selector child a falling stream at its cell from release + tick / 25 s and an
/// impact stream at landing; the policies ride on the first unit (printed with the first cast).
pub fn units(b: &BlizzardPlan, cast: &CastInput) -> std::result::Result<Vec<EffectUnit>, String> {
    let children = children(&b.field);
    let landing = b.landing_s();
    let impact = b.impact();
    let release = cast.release.time.max(0.0);
    let centre = cast.target;
    let mut out = Vec::with_capacity(children.len() * 2);
    for ch in &children {
        let u = b.child(ch.id).ok_or(format!("child id {} has no unit", ch.id))?;
        let at = [centre[0] + ch.dx as f32 * WORLD_PER_CELL, centre[1], centre[2] + ch.dy as f32 * WORLD_PER_CELL];
        let birth = release + ch.tick as f32 / TICK_HZ;
        out.push(unit(u, at, birth, landing, "Blizzard child"));
        out.push(unit(impact, at, birth + landing, impact.range as f32 / TICK_HZ, "Blizzard impact"));
    }
    let sharp = children.iter().filter(|ch| b.child_program(ch.id) == b.child_program(b.field.ids.0)).count();
    let rot = b.children.iter().chain(std::iter::once(impact)).find_map(|u| u.rotation_override);
    let selected = b.children.iter().chain(std::iter::once(impact)).filter(|u| u.selected_rotation().is_some()).count();
    let policies = vec![
        format!("PORT selector: emulated client rule (radius {} = calc1, interval {} ticks = calc2, {} ticks = blizzardcenter Range, ids {:?} = CltSubMissile1..2): {} children, {sharp} {} / {} other", b.field.radius, b.field.interval, b.field.ticks, b.field.ids, children.len(), b.child_program(b.field.ids.0).unwrap_or(""), children.len() - sharp),
        format!("HOST POLICY centre: the cast target {centre:?}; selector inputs centre cell {:?} and seed {:?} = the reference fixture; offsets x {WORLD_PER_CELL} HD per cell", b.field.centre, b.field.seed),
        format!("PORT timing: child at release {release} s ({}) + tick / 25 s; impact {} at landing {} ticks = CltParam1/CltParam2 ({landing} s)", cast.clip, impact.program, b.field.landing_ticks),
        format!("PORT streams: effect.isRunning stays on (reference always-running long controls); child life = landing, impact life = its Range {} ticks, then to its own end, at most {} s more (cast AFTER_RANGE_CAP_S, AUTHORED)", impact.range, super::super::cast::AFTER_RANGE_CAP_S),
        format!("PORT rotation: rotationOverride {rot:?} selected by doNotInheritRotation on {selected} of {} child / impact entities; the others keep the unit heading, identity as the reference player (initial heading UNRESOLVED)", b.children.len() + 1),
        "UNRESOLVED height: the target floor for every child (terrain per child)".into(),
        "AUTHORED no damage, no collision, no chill (no monsters)".into(),
    ];
    if let Some(first) = out.first_mut() {
        first.policies = policies;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }
    fn fixture_field() -> Field {
        Field { radius: 7, interval: 4, ticks: 100, ids: (159, 162), landing_ticks: 24, centre: FIXTURE_CENTRE, seed: FIXTURE_SEED }
    }
    /// Ordered events recorded from client selector emulation with the fixed fixture inputs.
    /// Each tuple gives the elapsed tick, missile ID and cell offsets dx and dy from the centre.
    const ACCEPTED: [(u32, i32, i32, i32); 25] = [
        (0, 161, -4, -1),
        (4, 162, 4, 5),
        (8, 159, -4, 4),
        (12, 160, 4, -2),
        (16, 160, 0, -4),
        (20, 161, 4, -5),
        (24, 162, 0, 1),
        (28, 159, -4, -1),
        (32, 160, 0, 6),
        (36, 161, -4, 4),
        (40, 162, 4, 2),
        (44, 162, -4, -3),
        (48, 159, 4, -5),
        (52, 160, 0, 1),
        (56, 161, 4, 0),
        (60, 162, 0, -2),
        (64, 159, -4, 4),
        (68, 160, 0, 3),
        (72, 161, -4, -3),
        (76, 161, 4, -5),
        (80, 162, -4, 6),
        (84, 159, 4, 0),
        (88, 160, 0, -2),
        (92, 161, 4, 5),
        (96, 162, 0, 3),
    ];
    #[test]
    fn selector_reproduces_the_accepted_table() {
        let got: Vec<(u32, i32, i32, i32)> = children(&fixture_field()).iter().map(|c| (c.tick, c.id, c.dx, c.dy)).collect();
        assert_eq!(got, ACCEPTED.to_vec());
    }
    #[test]
    fn accepted_split_is_11_sharp_14_round() {
        let c = children(&fixture_field());
        let n = |id: i32| c.iter().filter(|x| x.id == id).count();
        assert_eq!((n(159), n(160), n(161), n(162)), (5, 6, 7, 7));
        assert_eq!((n(159) + n(160), n(161) + n(162)), (11, 14));
    }
    #[test]
    fn rng_edges() {
        // hi <= lo returns lo without a step.
        let mut s = [1, 666];
        assert_eq!(roll(&mut s, 4, 4), 4);
        assert_eq!(roll(&mut s, 8, 3), 8);
        assert_eq!(s, [1, 666]);
        // One step: 1 * 0x6ac690c5 + 666.
        let r = roll(&mut s, 0, 11);
        assert_eq!(s, [0x6ac6_90c5 + 666, 0]);
        assert_eq!(r, ((0x6ac6_90c5u32 + 666) % 12) as i32);
        // Carry into the high word.
        let mut s = [0xffff_ffff, 0xffff_ffff];
        roll(&mut s, 0, 1);
        let full = 0xffff_ffffu64 * 0x6ac6_90c5 + 0xffff_ffff;
        assert_eq!(s, [full as u32, (full >> 32) as u32]);
    }
    #[test]
    fn schedule_times() {
        let f = fixture_field();
        let c = children(&f);
        // Children at release + tick / 25 s: ticks 0 .. 96, last at 3.84 s; impacts 24 ticks (0.96 s) later.
        assert_eq!(c.first().unwrap().tick, 0);
        assert_eq!(c.last().unwrap().tick, 96);
        assert!((c.last().unwrap().tick as f32 / TICK_HZ - 3.84).abs() < 1e-6);
        assert!((f.landing_ticks as f32 / TICK_HZ - 0.96).abs() < 1e-6);
        // Offsets inside the radius - 1 box.
        assert!(c.iter().all(|x| x.dx.abs() <= 6 && x.dy.abs() <= 6));
    }
    fn fixture_plan() -> BlizzardPlan {
        let u = |id: i32, missile: &str, range: i32, program: &str| BlizzardMissile { missile: missile.into(), id, range, entity: missile.into(), program: program.into(), offset: [0.0; 3], scale: 1.0, rotation_override: None, do_not_inherit_rotation: false, size: 2, get_hit: true, last_collide: true };
        BlizzardPlan {
            field: fixture_field(),
            children: vec![u(159, "blizzard1", 9, "sharp"), u(160, "blizzard2", 9, "sharp"), u(161, "blizzard3", 9, "round"), u(162, "blizzard4", 9, "round")],
            impacts: vec![u(163, "blizzardexplode1", 6, "impact")],
            caster: None,
            caster_withheld: None,
        }
    }
    /// The castapi units of one cast: 25 children + 25 impacts at the reference cells and times.
    #[test]
    fn units_follow_the_accepted_schedule() {
        let release = super::super::super::cast::Release { time: 0.5, bone: "x".into(), offset: [0.0; 3] };
        let cast = CastInput { origin: [0.0; 3], target: [10.0, 1.0, 20.0], facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: "hth_cast".into(), clip_s: 1.0, caster: None, grid: None };
        let units = units(&fixture_plan(), &cast).unwrap();
        assert_eq!(units.len(), 50);
        for (k, e) in ACCEPTED.iter().enumerate() {
            let (c, i) = (&units[2 * k], &units[2 * k + 1]);
            assert_eq!(c.program, if e.1 <= 160 { "sharp" } else { "round" });
            assert_eq!(c.anchor, [10.0 + e.2 as f32 * 2.0, 1.0, 20.0 + e.3 as f32 * 2.0]);
            assert!((c.delay_s - (0.5 + e.0 as f32 / 25.0)).abs() < 1e-6);
            assert!((c.life_s - 0.96).abs() < 1e-6);
            assert_eq!((i.program.as_str(), i.anchor), ("impact", c.anchor));
            assert!((i.delay_s - c.delay_s - 0.96).abs() < 1e-6);
            assert!((i.life_s - 0.24).abs() < 1e-6);
            assert!(!c.running_for_life && !c.hide_at_end && c.missile_frames.is_none());
            assert_eq!(c.motion.path(1.0), ([0.0; 3], [0.0, 0.0, 1.0]));
        }
        assert!(!units[0].policies.is_empty() && units[1..].iter().all(|u| u.policies.is_empty()));
    }
    /// The rotationOverride is drawn only when the entity selects it (doNotInheritRotation); otherwise identity.
    #[test]
    fn rotation_override_only_when_selected() {
        let q = [0.0, 0.3826834, 0.0, 0.9238795];
        let mut p = fixture_plan();
        for u in p.children.iter_mut().chain(p.impacts.iter_mut()) {
            u.rotation_override = Some(q);
        }
        let release = super::super::super::cast::Release { time: 0.0, bone: "x".into(), offset: [0.0; 3] };
        let cast = CastInput { origin: [0.0; 3], target: [0.0; 3], facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: "hth_cast".into(), clip_s: 1.0, caster: None, grid: None };
        assert!(units(&p, &cast).unwrap().iter().all(|u| u.motion.rotation_at(0.5).is_none()));
        for u in p.children.iter_mut().chain(p.impacts.iter_mut()) {
            u.do_not_inherit_rotation = true;
        }
        let units = units(&p, &cast).unwrap();
        assert!(units.iter().all(|u| u.motion.rotation_at(0.5) == Some(q) && u.motion.path(0.5) == ([0.0; 3], [0.0, 0.0, 1.0])));
        assert!(units[0].policies.iter().any(|l| l.starts_with("PORT rotation") && l.contains("on 5 of 5 ")));
    }
    /// Blizzard from the installed tables: the fixture parameters, the sharp / round / impact programs, the caster,
    /// and the castapi plan (top = sharp child, round child and impact as unit sub-plans).
    #[test]
    #[ignore = "reads the installed tables"]
    fn blizzard_plan_from_the_tables() {
        let p = blizzard_plan(&read).unwrap();
        assert_eq!(p.field, fixture_field());
        let sharp = "data/hd/vfx/particles/missiles/ice_IceStormFallVar01/fx_ice_icestormfallvar01.particles";
        let round = "data/hd/vfx/particles/missiles/ice_blizzard/fx_ice_blizzard_missile.particles";
        let impact = "data/hd/vfx/particles/missiles/ice_IceStormImpactVar01/fx_ice_icestormimpactvar01.particles";
        assert_eq!(p.children.iter().map(|u| (u.id, u.program.as_str(), u.range)).collect::<Vec<_>>(), vec![(159, sharp, 9), (160, sharp, 9), (161, round, 9), (162, round, 9)]);
        assert_eq!((p.impact().program.as_str(), p.impact().range), (impact, 6));
        assert!(p.children.iter().all(|u| u.rotation_override == Some([0.0, 0.3826834, 0.0, 0.9238795])));
        // Every installed Blizzard entity sets doNotInheritRotation false: the override is not selected.
        assert!(p.children.iter().chain(p.impacts.iter()).all(|u| !u.do_not_inherit_rotation && u.selected_rotation().is_none()));
        assert_eq!(p.caster.as_ref().unwrap().overlay, "ice_cast_3");
        assert_eq!(p.programs().len(), 4);
        let got: Vec<(u32, i32, i32, i32)> = children(&p.field).iter().map(|c| (c.tick, c.id, c.dx, c.dy)).collect();
        assert_eq!(got, ACCEPTED.to_vec());
        let top = BLIZZARD_SKILL.plan(&read).unwrap();
        assert_eq!(top.program, sharp);
        assert_eq!(top.all().iter().map(|q| q.program.as_str()).collect::<Vec<_>>(), vec![sharp, round, impact]);
        assert_eq!(top.caster.as_ref().unwrap().overlay, "ice_cast_3");
    }
    #[test]
    fn shard_touches_plus_footprint_units() {
        use super::super::units::Target;
        let shard = Shard { frame: 9, cell: [10, 10], size: 2, missile: "blizzard1".into() };
        let u = |id: u64, x: f32, z: f32, size: u8| Target { id, pos: [x, 0.0, z], size, hp: 10 };
        // cells (2 HD per sub-tile): [10, 11] point, [12, 10] point, [12, 10] box, [10, 10] plus
        let units = [u(1, 21.0, 23.0, 1), u(2, 25.0, 21.0, 1), u(3, 25.0, 21.0, 3), u(4, 21.0, 21.0, 2)];
        assert_eq!(units.iter().map(|t| t.cell()).collect::<Vec<_>>(), vec![[10, 11], [12, 10], [12, 10], [10, 10]]);
        assert_eq!(shard_targets(&shard, &units), vec![1, 3, 4], "plus vs point: dx + dy <= 1; plus vs box: the 5x3 cross");
    }
    #[test]
    fn unit_propagates_entity_scale_and_offset() {
        let mut p = fixture_plan();
        p.children[0].scale = 2.25;
        p.children[0].offset = [0.5, 1.0, -0.5];
        let release = super::super::super::cast::Release { time: 0.0, bone: "x".into(), offset: [0.0; 3] };
        let cast = CastInput { origin: [0.0; 3], target: [0.0; 3], facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: "hth_cast".into(), clip_s: 1.0, caster: None, grid: None };
        let out = units(&p, &cast).unwrap();
        let scaled = out.iter().find(|u| u.offset == [0.5, 1.0, -0.5]).unwrap();
        assert_eq!(scaled.motion.scale_at(0.5), 2.25);
        let unscaled = out.iter().find(|u| u.program == "impact").unwrap();
        assert_eq!(unscaled.motion.scale_at(0.5), 1.0);
    }
}
