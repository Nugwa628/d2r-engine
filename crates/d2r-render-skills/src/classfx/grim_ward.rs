//! Grim Ward totem (client do 41): the local Barbarian's Grim Ward (150)
//! totem at the cast target, the corpse.
//!
//! SOURCE (redivivus, legacy code reconstruction of the 1.14d client; D2R parity HYPOTHESIS):
//! - `D2Client/Skills/SkillsBar.cpp` `Skills_CltDoFunc_Bar_GrimWard` (skills.txt `cltdofunc` 41): on the confirmed
//!   target corpse it starts the missile picked by the corpse's monstats2 size (large: `cltmissilec`, small:
//!   `cltmissileb`, otherwise `cltmissilea`) at a free coordinate next to the corpse, and `corpseexplosion` at the
//!   same coordinate;
//! - `D2Client/Unit/Missile.cpp` `MISSILE_CltHitFn29_GrimWard` (missiles.txt `pCltHitFunc` 29, `AlwaysExplode` 1):
//!   at the end of the start missile (its `Range`) it starts `CltHitSubMissile1`, the ward, for skills.txt `calc1`
//!   frames (`cHitPar1` 0; at least 5); at the ward's end the same function starts the ward's `CltHitSubMissile1`,
//!   the stop missile (`pCltDoFunc` 11 `MISSILE_CltDoFn11_DieAtAnimEnd`).
//! - The 1.14d server does not echo the caster's own cast, so the local client runs client do 41 itself; the server's
//!   ward (`srvdofunc` 75, `SrvDoFn14` every 6 frames) owns the terror on monsters.
//!
//! Open (listed): the corpse size choice (the medium chain is drawn: the cast hands over no corpse class; the small
//! and large chains are bound), the free-coordinate search next to the corpse (`GetFreeCoordinates_WithNeighboorRooms`,
//! not run: the corpse's own point), the stop missile's life (its anim end; its `Range` is used, HYPOTHESIS), the
//! corpse's `corpse_nodraw` (the corpse stays drawn). Off switch: `D2R_GRIM_WARD=0`.
use super::{Read, int, json_of, tsv_rows};
use crate::map_particles::cast::{self, MissilePlan, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::castapi::{unit_sub, CastInput, CastSkill, Fixed, EffectUnit};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) const FIND_POTION: u32 = 131;
pub(super) const FIND_ITEM: u32 = 142;
pub(super) const ID: u32 = 150;
const OFF_ENV: &str = "D2R_GRIM_WARD";
const BLOOD_SMALL_JSON: &str = "data/hd/missiles/blood_small_01.json";
const BLOOD_LIFE_FRAMES: f32 = 18.0;
const HZ: f32 = 25.0;
pub(super) static SKILL: GrimWard = GrimWard;
pub(super) static FIND_POTION_SKILL: CorpseBlood = CorpseBlood { id: FIND_POTION, name: "Find Potion" };
pub(super) static FIND_ITEM_SKILL: CorpseBlood = CorpseBlood { id: FIND_ITEM, name: "Find Item" };

pub(super) fn skill(skill: u32) -> Option<&'static dyn CastSkill> {
    match skill {
        ID => Some(&SKILL),
        FIND_POTION => Some(&FIND_POTION_SKILL),
        FIND_ITEM => Some(&FIND_ITEM_SKILL),
        _ => None,
    }
}

const SOURCES: &[&str] = &[
    "wiki/Skills/Barbarian/150-Grim Ward.md",
    "redivivus D2Client/Skills/SkillsBar.cpp Skills_CltDoFunc_Bar_GrimWard",
    "redivivus D2Client/Unit/Missile.cpp MISSILE_CltHitFn29_GrimWard",
];

pub struct GrimWard;

fn text<'a>(row: &'a BTreeMap<String, String>, column: &str) -> &'a str {
    row.get(column).map(|s| s.trim()).unwrap_or("")
}

/// The chain of one corpse size: (start, ward, stop) missile names from the start missile's `CltHitSubMissile1`.
pub(crate) fn chain(missiles: &[BTreeMap<String, String>], start: &str) -> Result<[String; 3], String> {
    let row = |name: &str| missiles.iter().find(|r| text(r, "Missile") == name).ok_or(format!("missiles.txt has no row {name}"));
    let next = |name: &str| -> Result<String, String> {
        let r = row(name)?;
        if int(r, "pCltHitFunc") != Some(29) || int(r, "AlwaysExplode") != Some(1) {
            return Err(format!("{name}: pCltHitFunc {:?} / AlwaysExplode {:?}, the chain needs 29 + 1", int(r, "pCltHitFunc"), int(r, "AlwaysExplode")));
        }
        Some(text(r, "CltHitSubMissile1").to_string()).filter(|s| !s.is_empty()).ok_or(format!("{name} has no CltHitSubMissile1"))
    };
    let ward = next(start)?;
    let stop = next(&ward)?;
    row(&stop)?;
    Ok([start.to_string(), ward, stop])
}

/// The ward's frames: skills.txt `calc1` when the ward has no `cHitPar1`, at least 5 (CltHitFn29).
pub(crate) fn ward_frames(chit_par1: i32, calc1: Option<i32>) -> i32 {
    if chit_par1 != 0 { chit_par1 } else { calc1.unwrap_or(0).max(5) }
}

fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

impl CastSkill for GrimWard {
    fn id(&self) -> u32 {
        ID
    }
    fn sources(&self) -> &'static [&'static str] {
        SOURCES
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_GRIM_WARD=0"))
    }
    /// Plan: the medium start missile; subs (Unit) in order: medium ward, medium stop, corpseexplosion, then the
    /// small and the large chains (start, ward, stop) when their programs resolve.
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let s = skills.iter().find(|r| int(r, "*Id") == Some(ID as i32)).ok_or("skills.txt has no row 150")?;
        if int(s, "cltdofunc") != Some(41) {
            return Err(format!("Grim Ward cltdofunc {:?}, the port is client do 41", int(s, "cltdofunc")));
        }
        let name = text(s, "skill").to_string();
        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let row = |m: &str| missiles.iter().find(|r| text(r, "Missile") == m).ok_or(format!("missiles.txt has no row {m}"));
        // the chain's missiles stand still (Vel 0): the stationary plan, as Corpse Explosion and Volcano's children
        let unit = |m: &str| row(m).and_then(|_| cast::explosion_plan(read, &map, &missiles, m, ID, &name));
        let medium = chain(&missiles, text(s, "cltmissilea"))?;
        let mut plan = unit(&medium[0])?;
        let calc1 = text(s, "calc1").parse::<i32>().ok();
        let ward_row = row(&medium[1])?;
        let mut subs = vec![unit_sub(unit(&medium[1])?), unit_sub(unit(&medium[2])?), unit_sub(unit("corpseexplosion")?)];
        for column in ["cltmissileb", "cltmissilec"] {
            if let Ok(chain) = chain(&missiles, text(s, column)) {
                if let (Ok(a), Ok(b), Ok(c)) = (unit(&chain[0]), unit(&chain[1]), unit(&chain[2])) {
                    subs.extend([unit_sub(a), unit_sub(b), unit_sub(c)]);
                }
            }
        }
        plan.subs = subs;
        let frames = ward_frames(int(ward_row, "cHitPar1").unwrap_or(0), calc1);
        WARD_FRAMES.store(frames, std::sync::atomic::Ordering::Relaxed);
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !on() {
            return Some(Err("turned off by D2R_GRIM_WARD=0".into()));
        }
        if plan.subs.len() < 3 {
            return Some(Err("Grim Ward plan: ward, stop and corpseexplosion expected".into()));
        }
        let ward_frames = WARD_FRAMES.load(std::sync::atomic::Ordering::Relaxed).max(5) as f32;
        let (start, ward, stop, boom) = (plan, &plan.subs[0].plan, &plan.subs[1].plan, &plan.subs[2].plan);
        let at = cast.target;
        let fixed = || Arc::new(Fixed { dir: cast.facing });
        let start_s = start.range_s();
        let ward_s = ward_frames / HZ;
        let mut a = EffectUnit::ground(start, cast, at, 0.0, start_s);
        a.motion = fixed();
        a.running_for_life = false;
        a.label = "Grim Ward start".into();
        a.policies = vec![format!(
            "client do 41 (SOURCE, redivivus Skills_CltDoFunc_Bar_GrimWard): {} at the corpse point (free-coordinate search not run, HOST POLICY) at the do frame, + corpseexplosion; corpse size choice not handed over: the medium chain (cltmissilea), small / large bound (UNRESOLVED); CltHitFn29 chain: start Range {} frames -> {} for skills.txt calc1 {ward_frames} frames -> {} (DieAtAnimEnd; its Range {} frames, HYPOTHESIS); corpse stays drawn (corpse_nodraw not applied); {OFF_ENV}=0 off",
            start.missile, start.range_frames, ward.missile, stop.missile, stop.range_frames
        )];
        let mut b = EffectUnit::ground(ward, cast, at, start_s, ward_s);
        b.motion = fixed();
        b.missile_frames = Some((ward_frames, HZ));
        b.label = "Grim Ward".into();
        let mut c = EffectUnit::ground(stop, cast, at, start_s + ward_s, stop.range_s());
        c.motion = fixed();
        c.running_for_life = false;
        c.label = "Grim Ward stop".into();
        let mut d = EffectUnit::ground(boom, cast, at, 0.0, boom.range_s());
        d.motion = fixed();
        d.running_for_life = false;
        d.label = "Grim Ward corpseexplosion".into();
        Some(Ok(vec![a, b, c, d]))
    }
}

static WARD_FRAMES: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1000);

/// Barbarian Find Potion (131, `cltdofunc 38` `Skills_CltDoFunc_Bar_BloodParticlesOnTarget`) and Find Item
/// (142, `cltdofunc 40` `Skills_CltDoFunc_Bar_SoftMonster_BloodParticles`): spawns the original CASC `blood1`
/// (`data/hd/missiles/blood_small_01.json` -> `vfx_BloodSmall.particles`) splatter at the target corpse on the
/// Barbarian SC action frame (`BASC<STANCE>`).
pub(super) struct CorpseBlood {
    id: u32,
    name: &'static str,
}

impl CastSkill for CorpseBlood {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 131 Find Potion (cltdofunc 38) & 142 Find Item (cltdofunc 40)",
            "data/hd/missiles/blood_small_01.json -> vfx_BloodSmall.particles",
        ]
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_GRIM_WARD=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let def = json_of(read, BLOOD_SMALL_JSON)?;
        let (program, offset, _) = crate::map_particles::castapi::castoverlay::overlay_program(&def, BLOOD_SMALL_JSON)?;
        let life_s = BLOOD_LIFE_FRAMES / HZ;
        let mut plan = super::clip_plan(self.id, self.name, &program, life_s);
        plan.missile = "blood1".into();
        plan.entity = "blood_small_01".into();
        plan.offset = offset;
        plan.range_frames = BLOOD_LIFE_FRAMES;
        Ok(plan)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !on() {
            return Some(Err("turned off by D2R_GRIM_WARD=0".into()));
        }
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err(format!("invalid {} target", self.name)));
        }
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: cast.release.time.max(0.0),
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, HZ)),
            motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: format!("{} blood1", self.name),
            host_ints: Vec::new(),
            seed: None,
            policies: vec![format!("skills.txt {} {} corpse blood1 (presentation only; server owns drops)", self.id, self.name)],
            model_missile: false,
        };
        Some(Ok(vec![unit]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(&str, &str)]) -> BTreeMap<String, String> {
        cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn the_grim_ward_chain_follows_clt_hit_29_and_calc1() {
        let m = vec![
            row(&[("Missile", "grimwardmediumstart"), ("pCltHitFunc", "29"), ("AlwaysExplode", "1"), ("CltHitSubMissile1", "grimwardmedium")]),
            row(&[("Missile", "grimwardmedium"), ("pCltHitFunc", "29"), ("AlwaysExplode", "1"), ("CltHitSubMissile1", "grimwardmediumstop")]),
            row(&[("Missile", "grimwardmediumstop"), ("pCltHitFunc", ""), ("AlwaysExplode", "1")]),
        ];
        assert_eq!(chain(&m, "grimwardmediumstart").unwrap(), ["grimwardmediumstart", "grimwardmedium", "grimwardmediumstop"].map(String::from));
        assert!(chain(&m, "grimwardmedium").is_err(), "the stop has no hit 29");
        assert_eq!(ward_frames(0, Some(1000)), 1000);
        assert_eq!(ward_frames(0, Some(2)), 5);
        assert_eq!(ward_frames(7, Some(1000)), 7);
    }
}
