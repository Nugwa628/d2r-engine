//! Druid summon body effects (druid, CL1.skill-221 / 227 / 237 / 247): the effect entity of the summoned
//! monster's HD unit definition, played on the summon's target bone while it lives.
//!
//! Source (installed definitions): skills.txt `summon` -> monstats `BaseId` -> `data/hd/character/enemy/<BaseId>.json`.
//! Its `entity_vfx` has a `VfxDefinitionComponent` and an `EntityAttachmentDefinitionComponent` target bone:
//! * druidhawk (Raven 221): `vfx_druidraven_spawn.particles` on `spine1_bind_jnt` (the white puffs in the retail
//!   Raven capture);
//! * spiritwolf (Spirit Wolf 227, Fenris 237): `vfx_spiritwolf_spawn.particles` on `Root` (retail Dire Wolf: a light
//!   flash, then a golden wolf that fades into the solid wolf);
//! * druidbear (Grizzly 247): `vfx_druidbear_spawn.particles` on `Root`.
//!
//! As the spirit glowcard (`spirit_aura_overlay`): one unit per live summon, following the drawn summon's bone
//! world (monfx bone worlds), running while the summon lives (hardKillOnDestroy false: its particles end by the
//! program). Mount at the first host tick the summon is alive. Placement product and lifetime: HYPOTHESIS. Whether the
//! golden silhouette needs the summon's mesh (object effect on the unit model) is not checked: the programs are drawn
//! as authored. Off switch: `D2R_SUMMON_BODY_FX=0`.
use super::ring_presentation::{self, Presentation};
use super::spirit_aura_overlay::{body_fx, BodyFx};
use super::{clip_plan, MissilePlan, Read};
use crate::map_particles::cast;
use crate::map_particles::castapi::{EffectMotion, EffectUnit};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const OFF_ENV: &str = "D2R_SUMMON_BODY_FX";
// Include Druid spirit glowcards (226 Oak Sage, 236 Heart of Wolverine, 246 Spirit of Barbs) alongside
// Raven 221, Spirit Wolf 227, Dire Wolf 237, Grizzly 247 so connected server spirits draw their body VFX too.
pub const SKILLS: [u32; 7] = [221, 226, 227, 236, 237, 246, 247];

/// Pack key of a summon skill's body effect plan (not a skills.txt row).
pub const fn key(skill: u32) -> u32 {
    0x1300_0200 + skill
}

static BODIES: Mutex<BTreeMap<u32, BodyFx>> = Mutex::new(BTreeMap::new());
/// Live summon unit id (friendly bit) -> (skill, ground position, facing), from the companion host tick.
static LIVE: Mutex<BTreeMap<u64, (u32, [f32; 3], f32)>> = Mutex::new(BTreeMap::new());

fn off() -> bool {
    std::env::var(OFF_ENV).is_ok_and(|v| v.trim() == "0")
}

/// The body effect plans of the summon skills (none when off).
pub(super) fn plans(read: Read, print: bool) -> Vec<(u32, Result<MissilePlan, String>)> {
    if off() {
        return Vec::new();
    }
    SKILLS.iter().map(|&skill| {
        let loaded = body_fx(read, skill).map(|b| {
            let plan = clip_plan(key(skill), "summon body", &b.program, 1.0);
            if print {
                println!("906 druid summon body {skill}: {} on bone {} local {:?}", b.program, b.bone, b.local);
            }
            if let Ok(mut g) = BODIES.lock() {
                g.insert(skill, b);
            }
            plan
        });
        if let (true, Err(e)) = (print, &loaded) {
            println!("906 druid summon body {skill} WITHHELD ({e})");
        }
        (key(skill), loaded)
    }).collect()
}

/// One live summon of the companion runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct Summon {
    pub skill: u32,
    /// Drawn unit id (friendly bit set).
    pub unit: u64,
    pub monstats: String,
    pub pos: [f32; 3],
    pub facing: f32,
}

/// The live summons. A summon of a ported skill seen for the first time
/// mounts its body effect.
pub fn publish(summons: Vec<Summon>) {
    // Feed summon timeline object effects for every caller (standalone companions and connected units)
    // before checking the body-effect off switch so both toggles stay independent.
    super::s1_objfx::publish(&summons);
    if off() {
        return;
    }
    let bodies = BODIES.lock().map(|g| g.clone()).unwrap_or_default();
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let fresh: Vec<&Summon> = summons.iter().filter(|s| bodies.contains_key(&s.skill) && !live.contains_key(&s.unit)).collect();
    let mut next: BTreeMap<u64, (u32, [f32; 3], f32)> = BTreeMap::new();
    for s in summons.iter().filter(|s| bodies.contains_key(&s.skill)) {
        next.insert(s.unit, (s.skill, s.pos, s.facing));
    }
    *live = next;
    drop(live);
    for s in fresh {
        let b = &bodies[&s.skill];
        crate::map_monfx_bones::add_wanted_bone(&s.monstats, &b.bone);
        let born = cast::clock(0.0);
        if super::sweep_on() {
            println!("906 druid summon body {} on unit {:#x} ({}) bone {} at {:?}", s.skill, s.unit, s.monstats, b.bone, s.pos);
        }
        let unit = EffectUnit {
            missile: None,
            program: b.program.clone(),
            anchor: s.pos,
            delay_s: 0.0,
            life_s: 600.0,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion: Arc::new(Body { unit: s.unit, bone: b.bone.clone(), local: b.local, born, anchor: s.pos, last: Mutex::new((s.pos, s.facing)) }),
            running_for_life: true,
            hide_at_end: b.hard_kill,
            light: false,
            label: format!("summon body {} on {:#x}", b.program.rsplit('/').next().unwrap_or(""), s.unit),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["summon unit definition VfxDefinitionComponent on its target bone (SOURCE entity); bone world x entity local, running while the summon lives (HYPOTHESIS)".into()],
            model_missile: false,
        };
        ring_presentation::enqueue(Presentation { skill: key(s.skill), name: "summon body", missile: None, event: "summon body", clock: (born * 25.0) as u64, target: None, units: vec![unit] });
    }
}

fn live(unit: u64) -> Option<(u32, [f32; 3], f32)> {
    LIVE.lock().ok().and_then(|g| g.get(&unit).copied())
}

struct Body {
    unit: u64,
    bone: String,
    local: [f32; 3],
    born: f64,
    anchor: [f32; 3],
    last: Mutex<([f32; 3], f32)>,
}

impl Body {
    fn now(&self) -> ([f32; 3], f32) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let alive = live(self.unit);
        let facing = alive.map(|s| s.2).unwrap_or(last.1);
        if let Some(w) = crate::map_monfx_bones::bone_world(self.unit, &self.bone) {
            let l = self.local;
            *last = (std::array::from_fn(|c| l[0] * w[c] + l[1] * w[4 + c] + l[2] * w[8 + c] + w[12 + c]), facing);
        } else if let Some((_, pos, f)) = alive {
            *last = (std::array::from_fn(|c| pos[c] + self.local[c]), f);
        }
        *last
    }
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
        let age = (cast::clock(self.born) - self.born).max(0.0) as f32;
        Some(if live(self.unit).is_some() { age + 1.0 } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summon_body_effects_from_the_installed_definitions() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let want = [
            (221, "druidhawk/vfx_druidraven_spawn.particles", "spine1_bind_jnt"),
            (227, "spiritwolf/vfx_spiritwolf_spawn.particles", "Root"),
            (237, "spiritwolf/vfx_spiritwolf_spawn.particles", "Root"),
            (247, "druidbear/vfx_druidbear_spawn.particles", "Root"),
        ];
        let plans: BTreeMap<u32, _> = plans(&read, true).into_iter().collect();
        for (skill, program, bone) in want {
            let b = BODIES.lock().unwrap()[&skill].clone();
            assert!(b.program.ends_with(program), "{skill}: {}", b.program);
            assert_eq!(b.bone, bone);
            let plan = plans[&key(skill)].as_ref().unwrap();
            assert!(read(&plan.program).is_ok(), "{}", plan.program);
        }
    }
}
