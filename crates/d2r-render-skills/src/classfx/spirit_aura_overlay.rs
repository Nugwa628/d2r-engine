//! Druid spirit aura overlays (druid, CL1.skill-226 / 236 / 246): Oak Sage, Heart of Wolverine and Spirit of
//! Barbs put their aura target state on the party in range ("gives an aura to all party", user capture).
//!
//! Sources (installed tables): the summon skill's `sumskill1` (Oak Sage Aura 298, Wolverine Aura 297, Barbs Aura
//! 296; srvdofunc 65) has `aurastate` *control (on the spirit itself, no overlay) and `auratargetstate` oaksage /
//! wolverine / barbs, whose states.txt `overlay2` is oak_sage / heart_of_wolverine / spirit_of_barbs (overlay.txt
//! Character common -> data/hd/overlays/common/<name>.json). D2MOO `SKILLS_SrvDo065_BasicAura` /
//! `SKILLS_IterateAuraTargets` (legacy code reconstruction): the target state goes on every unit in range other than
//! the source. The recipients are the companion runtime's ([`crate::map_cows`] spirit aura rules, published each
//! host tick): the hero and the living companions in range, not the spirit. The overlay is held while the unit is a
//! recipient (the SrvDo065 pulse period is not modelled, as in the companion runtime). In the connected client the
//! server's state updates would start them (not wired here). `D2R_SPIRIT_AURA_OVERLAY=0` turns them off.
//!
//! Spirit body effect (druid): the summoned monster (skills.txt `summon` -> monstats `BaseId` ->
//! `data/hd/character/enemy/<BaseId>.json`, the shared spiritofbarbs.json) has an effect entity with a
//! `VfxDefinitionComponent` (vfx_spiritofbarbs_glowcard.particles) attached to bone `cog` with local translation
//! (0, 0.3, 0). The glowcard plays as a unit following that bone of the drawn spirit (monfx bone worlds) while the
//! spirit lives, then stops running (hardKillOnDestroy false: its particles end by the program). Its second effect
//! entity, the `ObjectEffectDefinitionComponent` vfx_spiritofbarbs_objecfx.particles on VFXshell.model (present in the
//! game storage, not in the partial local extract), is an object effect on a posed hidden unit part: monster units do
//! not run object effects yet, so it is NOT DRAWN (open renderer gap). `D2R_SPIRIT_BODY_FX=0` turns the glowcard
//! off. Placement product and lifetime: HYPOTHESIS.
use super::{named_overlay, on, sweep_on, CasterPlan, MissilePlan, Read};
use crate::map_particles::buff::avatar_root;
use crate::map_particles::cast::{self, int, tsv_rows, SKILLS_TXT};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::state::{Follow, State, STATES_TXT};
use crate::map_particles::castapi::{CastInput, CastSkill, CastTicker, EffectMotion, TickCtx, TickOut, EffectUnit};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub const OFF_ENV: &str = "D2R_SPIRIT_AURA_OVERLAY";
const IDS: [u32; 3] = [226, 236, 246];

/// One aura recipient: `key` 0 is the hero, otherwise the companion's unit id + 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipient {
    pub key: u64,
    pub pos: [f32; 3],
    pub facing: f32,
}

/// The summon skill of the live aura spirit and its recipients (companion host tick).
static SNAPSHOT: Mutex<(Option<u32>, Vec<Recipient>)> = Mutex::new((None, Vec::new()));
static OVERLAYS: Mutex<BTreeMap<u32, CasterPlan>> = Mutex::new(BTreeMap::new());
static CARRIER: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
static GEN: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
static PACK: State = State { id: 226, sources: &[] };
pub const BODY_OFF_ENV: &str = "D2R_SPIRIT_BODY_FX";

/// The spirit body effect entity of a summon skill: program, target bone, local translation.
#[derive(Clone, Debug, PartialEq)]
pub struct BodyFx {
    pub program: String,
    pub bone: String,
    pub local: [f32; 3],
    pub hard_kill: bool,
    /// The entity's object effect program when the read storage lacks it (diagnostic).
    pub absent_objfx: Option<String>,
}
static BODIES: Mutex<BTreeMap<u32, BodyFx>> = Mutex::new(BTreeMap::new());
/// The live spirit's drawn unit id (friendly bit set), monstats kind, ground position and facing (companion host tick).
static SPIRIT: Mutex<Option<(u64, String, [f32; 3], f32)>> = Mutex::new(None);

fn body_off() -> bool {
    std::env::var(BODY_OFF_ENV).is_ok_and(|v| v.trim() == "0")
}

/// The live aura spirit's drawn unit (id with the friendly bit), kind, position and facing.
/// Registers its body bone with the monster stage so the drawn pose world of that bone is kept.
pub fn publish_body(spirit: Option<(u64, String, [f32; 3], f32)>) {
    if let Some((_, kind, _, _)) = &spirit {
        let bones: Vec<String> = BODIES.lock().map(|g| g.values().map(|b| b.bone.clone()).collect()).unwrap_or_default();
        for bone in bones {
            crate::map_monfx_bones::add_wanted_bone(kind, &bone);
        }
    }
    if let Ok(mut g) = SPIRIT.lock() {
        *g = spirit;
    }
}

/// A live, local Oak from the roster and an actual carrier are both required on the idle path.
pub(crate) fn queued_oak_actor() -> Option<u64> {
    if !CARRIER[OAK.slot].load(Ordering::Acquire) || SNAPSHOT.lock().ok()?.0 != Some(OAK.id) || body_off() {
        return None;
    }
    if !BODIES.lock().ok()?.contains_key(&OAK.id) {
        return None;
    }
    let body = SPIRIT.lock().ok()?;
    let (unit, kind, _, _) = body.as_ref()?;
    is_oak_actor(*unit, kind).then_some(*unit)
}

fn is_oak_actor(unit: u64, kind: &str) -> bool {
    unit & crate::map_cows::companions::FRIENDLY_BIT != 0 && kind == "oaksage"
}

fn spirit() -> Option<(u64, String, [f32; 3], f32)> {
    SPIRIT.lock().ok().and_then(|g| g.clone())
}

/// summon skill -> monstats BaseId -> HD unit definition -> the effect entity with a VfxDefinitionComponent.
pub(super) fn body_fx(read: Read, id: u32) -> Result<BodyFx, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).ok_or(format!("skills.txt has no row {id}"))?;
    let summon = s.get("summon").filter(|v| !v.is_empty()).ok_or(format!("{id}: no summon"))?;
    let monstats = tsv_rows(&read("data/global/excel/monstats.txt")?);
    let m = monstats.iter().find(|r| r.get("Id") == Some(summon)).ok_or(format!("monstats.txt has no row {summon}"))?;
    let base = m.get("BaseId").filter(|v| !v.is_empty()).ok_or(format!("monstats {summon}: no BaseId"))?;
    let path = format!("data/hd/character/enemy/{base}.json");
    let def: serde_json::Value = serde_json::from_slice(&read(&path)?).map_err(|e| format!("{path}: {e}"))?;
    let mut body = None;
    let mut objfx = None;
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&serde_json::Value> = e["components"].as_array().into_iter().flatten().collect();
        if let Some(o) = comps.iter().find(|c| c["type"] == "ObjectEffectDefinitionComponent").and_then(|c| c["filename"].as_str()) {
            objfx = Some(o.to_string());
        }
        let Some(v) = comps.iter().find(|c| c["type"] == "VfxDefinitionComponent") else { continue };
        let program = v["filename"].as_str().ok_or(format!("{path}: VfxDefinitionComponent filename"))?.to_string();
        let bone = comps.iter().find(|c| c["type"] == "EntityAttachmentDefinitionComponent").and_then(|c| c["targetbone"].as_str()).unwrap_or("").to_string();
        let local = comps
            .iter()
            .find(|c| c["type"] == "TransformDefinitionComponent")
            .map(|t| ["x", "y", "z"].map(|a| t["position"][a].as_f64().unwrap_or(0.0) as f32))
            .unwrap_or([0.0; 3]);
        body = Some(BodyFx { program, bone, local, hard_kill: v["hardKillOnDestroy"].as_bool().unwrap_or(false), absent_objfx: None });
    }
    let mut body = body.ok_or(format!("{path}: no VfxDefinitionComponent entity"))?;
    if body.bone.is_empty() {
        return Err(format!("{path}: {} has no target bone", body.program));
    }
    body.absent_objfx = objfx.filter(|o| read(o).is_err());
    Ok(body)
}

fn off() -> bool {
    std::env::var(OFF_ENV).is_ok_and(|v| v.trim() == "0")
}

/// The live spirit's summon skill (226 / 236 / 246) and the units that receive its aura.
pub fn publish(skill: Option<u32>, recipients: Vec<Recipient>) {
    if let Ok(mut g) = SNAPSHOT.lock() {
        *g = (skill.filter(|s| IDS.contains(s)), recipients);
    }
}

fn snapshot() -> (Option<u32>, Vec<Recipient>) {
    SNAPSHOT.lock().map(|g| g.clone()).unwrap_or_default()
}

pub(super) struct SpiritAura {
    id: u32,
    slot: usize,
}
static OAK: SpiritAura = SpiritAura { id: 226, slot: 0 };
static WOLVERINE: SpiritAura = SpiritAura { id: 236, slot: 1 };
static BARBS: SpiritAura = SpiritAura { id: 246, slot: 2 };

pub(super) fn skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if off() {
        return None;
    }
    match skill {
        226 => Some(&OAK),
        236 => Some(&WOLVERINE),
        246 => Some(&BARBS),
        _ => None,
    }
}

/// summon skill -> sumskill1 -> auratargetstate -> states overlay2 (installed tables).
pub(super) fn target_overlay(read: Read, id: u32) -> Result<CasterPlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).ok_or(format!("skills.txt has no row {id}"))?;
    let aura = s.get("sumskill1").filter(|v| !v.is_empty()).ok_or(format!("{id}: no sumskill1"))?;
    let a = skills.iter().find(|r| r.get("skill") == Some(aura)).ok_or(format!("skills.txt has no row {aura}"))?;
    if int(a, "srvdofunc") != Some(65) {
        return Err(format!("{aura}: srvdofunc {:?}, the port covers 65", int(a, "srvdofunc")));
    }
    let state = a.get("auratargetstate").filter(|v| !v.is_empty()).ok_or(format!("{aura}: no auratargetstate"))?;
    let states = tsv_rows(&read(STATES_TXT)?);
    let st = states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(state))).ok_or(format!("states.txt has no row {state}"))?;
    let name = st.get("overlay2").filter(|v| !v.is_empty()).ok_or(format!("states.txt {state}: no overlay2"))?;
    let overlays = tsv_rows(&read(super::OVERLAY_TXT)?);
    named_overlay(read, name, &overlays)
}

impl CastSkill for SpiritAura {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        &[
            "skills.txt sumskill1 (Oak Sage Aura / Wolverine Aura / Barbs Aura, srvdofunc 65) auratargetstate -> states.txt overlay2",
            "D2MOO SKILLS_SrvDo065_BasicAura / SKILLS_IterateAuraTargets (legacy code reconstruction): never the source",
            "companion runtime spirit aura recipients (squared sub-tile range, no town room)",
        ]
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_SPIRIT_AURA_OVERLAY=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let o = target_overlay(read, self.id)?;
        let mut plan = clip_plan(self.id, &o.overlay, &o.program, 1.0);
        plan.entity = o.definition.clone();
        plan.offset = o.offset;
        if let Ok(mut g) = OVERLAYS.lock() {
            g.insert(self.id, o);
        }
        if !body_off() {
            match body_fx(read, self.id) {
                Ok(b) => {
                    if sweep_on() {
                        let objfx = match b.absent_objfx.as_deref() {
                            Some(o) => format!("{o} absent from the read storage"),
                            None => "present (object effects of monster units are not drawn yet)".to_string(),
                        };
                        println!("906 druid spirit body {}: {} on bone {} local {:?}; object effect {objfx}", self.id, b.program, b.bone, b.local);
                    }
                    plan.subs.push(crate::map_particles::castapi::unit_sub(clip_plan(self.id, "spirit body glowcard", &b.program, 1.0)));
                    if let Ok(mut g) = BODIES.lock() {
                        g.insert(self.id, b);
                    }
                }
                Err(e) => println!("906 druid spirit body {} WITHHELD ({e})", self.id),
            }
        }
        Ok(plan)
    }
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        PACK.pack_host(plan)
    }
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some(Ok(Vec::new()))
    }
    fn units_later(&self) -> bool {
        true
    }
    fn ticker(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        if !on() || CARRIER[self.slot].swap(true, Ordering::AcqRel) {
            return Some(Box::new(Idle));
        }
        Some(Box::new(Carrier { id: self.id, slot: self.slot, mounted: BTreeSet::new(), seen: false, body: None }))
    }
}

struct Idle;
impl CastTicker for Idle {
    fn frame(&mut self, _frame: u32, _ctx: &TickCtx) -> TickOut {
        TickOut { units: Vec::new(), done: true }
    }
}

struct Carrier {
    id: u32,
    slot: usize,
    mounted: BTreeSet<u64>,
    seen: bool,
    /// The spirit unit whose body glowcard runs.
    body: Option<u64>,
}

impl Drop for Carrier {
    fn drop(&mut self) {
        GEN[self.slot].fetch_add(1, Ordering::AcqRel);
        CARRIER[self.slot].store(false, Ordering::Release);
    }
}

/// The spirit is summoned after the cast's action frame; the carrier waits this long past the clip for it (AUTHORED).
const SPAWN_GRACE_S: f32 = 2.0;

/// Both scheduler paths claim the draw ID on the same carrier before emitting the authored unit.
fn mount_body(
    slot: usize,
    mounted: &mut Option<u64>,
    b: BodyFx,
    (unit, kind, pos, facing): (u64, String, [f32; 3], f32),
    expected_oak: Option<u64>,
) -> Option<EffectUnit> {
    if *mounted == Some(unit)
        || (slot == OAK.slot && !is_oak_actor(unit, &kind))
        || expected_oak.is_some_and(|expected| slot != OAK.slot || expected != unit)
    {
        return None;
    }
    *mounted = Some(unit);
    if sweep_on() {
        println!("906 druid spirit body {} glowcard on unit {unit:#x} bone {} at {pos:?}", IDS[slot], b.bone);
    }
    let born = cast::clock(0.0);
    let generation = GEN[slot].load(Ordering::Acquire);
    Some(EffectUnit {
        missile: None,
        program: b.program.clone(),
        anchor: pos,
        delay_s: 0.0,
        life_s: 600.0,
        offset: [0.0; 3],
        track: None,
        missile_frames: None,
        motion: Arc::new(Body { unit, bone: b.bone.clone(), local: b.local, slot, generation, born, anchor: pos, last: Mutex::new((pos, facing)) }),
        running_for_life: true,
        hide_at_end: b.hard_kill,
        light: false,
        label: format!("spirit body {} on {unit:#x}", b.program.rsplit('/').next().unwrap_or("")),
        host_ints: Vec::new(),
        seed: None,
        policies: vec!["unit definition VfxDefinitionComponent on its target bone (SOURCE entity); bone world x entity local, running while the spirit lives (HYPOTHESIS)".into()],
        model_missile: false,
    })
}

impl Carrier {
    fn body_unit(&mut self, expected_oak: Option<u64>) -> Option<EffectUnit> {
        if body_off() {
            return None;
        }
        let b = BODIES.lock().ok()?.get(&self.id)?.clone();
        mount_body(self.slot, &mut self.body, b, spirit()?, expected_oak)
    }
}

impl CastTicker for Carrier {
    fn idle_oak_body(&mut self, expected: u64) -> Option<EffectUnit> {
        if self.id != OAK.id || SNAPSHOT.lock().ok()?.0 != Some(OAK.id) {
            return None;
        }
        let unit = self.body_unit(Some(expected))?;
        self.seen = true;
        Some(unit)
    }

    fn frame(&mut self, _frame: u32, ctx: &TickCtx) -> TickOut {
        let (skill, recipients) = snapshot();
        let live = skill == Some(self.id);
        self.seen |= live;
        let keys: BTreeSet<u64> = if live { recipients.iter().map(|r| r.key).collect() } else { BTreeSet::new() };
        self.mounted.retain(|k| keys.contains(k));
        let mut units = Vec::new();
        if !live {
            self.body = None;
        }
        if live {
            units.extend(self.body_unit(None));
        }
        let overlay = OVERLAYS.lock().ok().and_then(|g| g.get(&self.id).cloned());
        if let (true, Some(o)) = (live, overlay) {
            let generation = GEN[self.slot].load(Ordering::Acquire);
            for r in recipients.iter() {
                if !self.mounted.insert(r.key) {
                    continue;
                }
                if sweep_on() {
                    println!("906 druid spirit aura overlay {} on {} at {:?}", o.overlay, r.key, r.pos);
                }
                let born = cast::clock(0.0);
                let motion: Arc<dyn EffectMotion> = if r.key == 0 {
                    let yaw = ctx.cast.facing[0].atan2(ctx.cast.facing[2]);
                    Arc::new(Hero { follow: Follow::new(ctx.caster_pos, yaw, avatar_root()), slot: self.slot, generation, born })
                } else {
                    Arc::new(Pet { key: r.key, slot: self.slot, generation, born, anchor: r.pos, last: Mutex::new((r.pos, r.facing)) })
                };
                units.push(EffectUnit {
                    missile: None,
                    program: o.program.clone(),
                    anchor: if r.key == 0 { ctx.caster_pos } else { r.pos },
                    delay_s: 0.0,
                    life_s: 600.0,
                    offset: o.offset,
                    track: None,
                    missile_frames: None,
                    motion,
                    running_for_life: true,
                    hide_at_end: o.hard_kill_on_destroy,
                    light: false,
                    label: format!("{} on {}", o.overlay, if r.key == 0 { "the hero".to_string() } else { format!("companion {}", r.key - 1) }),
                    host_ints: Vec::new(),
                    seed: None,
                    policies: vec!["aura target state overlay2 on a recipient in range (SrvDo065, SOURCE); held while the unit receives the aura (pulse period not modelled, HOST POLICY)".into()],
                    model_missile: false,
                });
            }
        }
        let gone = !live && (self.seen || ctx.t_s > ctx.cast.clip_s + SPAWN_GRACE_S);
        TickOut { units, done: gone }
    }
}

fn receives(slot: usize, generation: u32, key: u64) -> bool {
    GEN[slot].load(Ordering::Acquire) == generation && {
        let (skill, r) = snapshot();
        skill == Some(IDS[slot]) && r.iter().any(|x| x.key == key)
    }
}

fn keep(slot: usize, generation: u32, key: u64, born: f64) -> Option<f32> {
    if receives(slot, generation, key) {
        let age = (cast::clock(born) - born).max(0.0) as f32;
        return Some(age + 1.0);
    }
    Some(0.0)
}

struct Hero {
    follow: Follow,
    slot: usize,
    generation: u32,
    born: f64,
}

impl EffectMotion for Hero {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        self.follow.path(t)
    }
    fn speed_at(&self, t: f32) -> f32 {
        self.follow.speed_at(t)
    }
    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.follow.rotation_at(t)
    }
    fn warps_with_player(&self) -> bool {
        self.follow.warps_with_player()
    }
    fn live_range_s(&self) -> Option<f32> {
        keep(self.slot, self.generation, 0, self.born)
    }
}

struct Pet {
    key: u64,
    slot: usize,
    generation: u32,
    born: f64,
    anchor: [f32; 3],
    last: Mutex<([f32; 3], f32)>,
}

impl Pet {
    fn now(&self) -> ([f32; 3], f32) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = snapshot().1.into_iter().find(|r| r.key == self.key) {
            *last = (r.pos, r.facing);
        }
        *last
    }
}

impl EffectMotion for Pet {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, f) = self.now();
        (std::array::from_fn(|j| at[j] - self.anchor[j]), [f.cos(), 0.0, f.sin()])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        let f = self.now().1;
        let yaw = f.cos().atan2(f.sin());
        let (s, c) = (yaw * 0.5).sin_cos();
        Some([0.0, s, 0.0, c])
    }
    fn live_range_s(&self) -> Option<f32> {
        keep(self.slot, self.generation, self.key, self.born)
    }
}

/// The spirit body glowcard owner: the drawn spirit's target bone world (monfx bone worlds) times the entity's
/// local translation; the spirit's ground position + local before its first drawn frame.
struct Body {
    unit: u64,
    bone: String,
    local: [f32; 3],
    slot: usize,
    generation: u32,
    born: f64,
    anchor: [f32; 3],
    last: Mutex<([f32; 3], f32)>,
}

impl Body {
    fn now(&self) -> ([f32; 3], f32) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let live = spirit().filter(|s| s.0 == self.unit);
        let facing = live.as_ref().map(|s| s.3).unwrap_or(last.1);
        if let Some(w) = crate::map_monfx_bones::bone_world(self.unit, &self.bone) {
            let l = self.local;
            *last = (std::array::from_fn(|c| l[0] * w[c] + l[1] * w[4 + c] + l[2] * w[8 + c] + w[12 + c]), facing);
        } else if let Some((_, _, pos, f)) = live {
            *last = (std::array::from_fn(|c| pos[c] + self.local[c]), f);
        }
        *last
    }
}

fn body_owner_is_live(unit: u64, generation: u32, published: Option<u64>, current_generation: u32) -> bool {
    published == Some(unit) && current_generation == generation
}

impl EffectMotion for Body {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, f) = self.now();
        (std::array::from_fn(|j| at[j] - self.anchor[j]), [f.cos(), 0.0, f.sin()])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn live_range_s(&self) -> Option<f32> {
        let alive = body_owner_is_live(self.unit, self.generation, spirit().map(|s| s.0), GEN[self.slot].load(Ordering::Acquire));
        let age = (cast::clock(self.born) - self.born).max(0.0) as f32;
        Some(if alive { age + 1.0 } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_oak_mount_tracks_the_published_owner_once() {
        let friendly = crate::map_cows::companions::FRIENDLY_BIT;
        let (old, new) = (friendly | 11, friendly | 12);
        let mut mounted = None;
        let plan = BodyFx {
            program: "vfx_spiritofbarbs_glowcard.particles".into(),
            bone: "cog".into(),
            local: [0.0, 0.3, 0.0],
            hard_kill: false,
            absent_objfx: None,
        };
        let mut mount = |slot, published: Option<(u64, &str)>, expected| {
            let (id, kind) = published?;
            mount_body(slot, &mut mounted, plan.clone(), (id, kind.into(), [1.0; 3], 0.0), expected)
        };
        let a = Some((old, "oaksage"));
        let b = Some((new, "oaksage"));
        assert!(mount(OAK.slot, None, Some(old)).is_none());
        assert!(mount(OAK.slot, Some((11, "oaksage")), Some(11)).is_none());
        assert!(mount(OAK.slot, Some((old, "wolverine")), Some(old)).is_none());
        assert!(mount(WOLVERINE.slot, a, Some(old)).is_none());
        let first = mount(OAK.slot, a, Some(old)).unwrap();
        assert_eq!(first.program, plan.program);
        assert!(first.running_for_life && !first.hide_at_end && first.host_ints.is_empty());
        assert!(mount(OAK.slot, a, None).is_none());
        assert!(mount(OAK.slot, b, Some(old)).is_none());
        assert!(mount(OAK.slot, b, Some(new)).is_some());
        assert!(mount(OAK.slot, a, Some(new)).is_none());
        assert!(mount(OAK.slot, b, Some(new)).is_none());
        assert!(mount(OAK.slot, b, None).is_none());
        assert_eq!(mounted, Some(new));
        assert!(body_owner_is_live(old, 3, Some(old), 3));
        assert!(!body_owner_is_live(old, 3, mounted, 3));
        assert!(body_owner_is_live(new, 3, mounted, 3));
        assert!(!body_owner_is_live(new, 3, None, 3));
        assert!(!body_owner_is_live(new, 3, mounted, 4));
        assert!(Idle.idle_oak_body(new).is_none());
    }

    #[test]
    fn spirit_body_effect_entity_from_the_installed_definition() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        for id in IDS {
            let b = body_fx(&read, id).unwrap();
            println!("SPIRITBODY {id} {b:?}");
            assert_eq!(b.program, "data/hd/vfx/particles/character/enemy/spiritofbarbs/vfx_spiritofbarbs_glowcard.particles");
            assert_eq!((b.bone.as_str(), b.local), ("cog", [0.0, 0.3, 0.0]));
        }
    }

    #[test]
    fn spirit_aura_target_overlays_from_the_installed_tables() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        for (id, want) in [(226, "oak_sage"), (236, "heart_of_wolverine"), (246, "spirit_of_barbs")] {
            let o = target_overlay(&read, id).unwrap();
            println!("SPIRITAURA {id} {} {} {:?}", o.definition, o.program, o.offset);
            assert_eq!(o.overlay, want);
            assert_eq!(o.definition, format!("data/hd/overlays/common/{want}.json"));
        }
        publish(Some(226), vec![Recipient { key: 0, pos: [0.; 3], facing: 0. }]);
        assert!(receives(0, GEN[0].load(Ordering::Acquire), 0));
        assert!(!receives(1, GEN[1].load(Ordering::Acquire), 0), "another spirit's slot");
        publish(None, Vec::new());
        assert!(!receives(0, GEN[0].load(Ordering::Acquire), 0));
    }
}

#[cfg(test)]
mod class_plan_tests {
    /// druid: `class_plans` keeps the Druid ports' plans (it is merged after the registry plans).
    #[test]
    fn class_plans_keep_the_druid_ports() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        if !super::on() {
            println!("SKIP class skills off");
            return;
        }
        let plans: std::collections::BTreeMap<u32, Result<_, String>> = super::super::class_plans(&read, false).into_iter().collect();
        let mut bad = Vec::new();
        for id in [223, 225, 226, 228, 230, 232, 233, 234, 235, 236, 239, 240, 245, 246, 249, 250] {
            match plans.get(&id) {
                Some(Ok(p)) => println!("CLASSPLAN {id} {} {} subs {}", p.missile, p.program, p.subs.len()),
                Some(Err(e)) => bad.push(format!("{id}: {e}")),
                None => bad.push(format!("{id}: no entry")),
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }
}
