//! Feral Rage 232 / Maul 233 charge overlays (druid): the orbit around the shape-shifted Druid that grows with
//! the charges ("circling red orb" / "circling green orb" in the user captures).
//!
//! Source (redivivus D2Client Unit/PlrSkills.cpp `PLRSKILLS_StateSetFn16_StackOverlay`, legacy code reconstruction):
//! states.txt setfunc 16 reads the state's charge count and the skill's calc2 (# of max charges) at the level; with
//! n = overlay2 - overlay1 + 1 overlay.txt rows and max = min(calc2, n), stack = min(count, n), it keeps overlay
//! overlay1 + (stack - 1) * n / max and removes the others; the same for overlay3 .. overlay4 (the back rows).
//! remfunc 11 removes all of them. The overlay.txt rows (feralrage1..5, maul1..5, ...back, Character druid) map to
//! data/hd/overlays/druid/feralrage_N(back).json / maul_N(back).json.
//!
//! The charge count and its lifetime come from the skill-test strike port ([`super::transformed_melee`]); in the
//! connected client they would come from the server's state (not wired here). `D2R_CHARGE_OVERLAY=0` turns the
//! overlays off.
use super::{on, sweep_on};
use crate::map_particles::buff::avatar_root;
use crate::map_particles::cast::{self, caster_plan, int, tsv_rows, MissilePlan, Read, SKILLS_TXT};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::state::{Follow, State, STATES_TXT};
use crate::map_particles::castapi::{unit_sub, CastInput, CastSkill, CastTicker, EffectMotion, TickCtx, TickOut, EffectUnit};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub(super) const FERAL_RAGE: u32 = 232;
pub(super) const MAUL: u32 = 233;
pub const OFF_ENV: &str = "D2R_CHARGE_OVERLAY";

pub(super) struct ChargeOverlay {
    id: u32,
    slot: usize,
}
pub(super) static FERAL_RAGE_SKILL: ChargeOverlay = ChargeOverlay { id: FERAL_RAGE, slot: 0 };
pub(super) static MAUL_SKILL: ChargeOverlay = ChargeOverlay { id: MAUL, slot: 1 };

/// The carrier skill of `skill`, None for other skills or with the switch at 0.
pub(super) fn skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if std::env::var(OFF_ENV).is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    match skill {
        FERAL_RAGE => Some(&FERAL_RAGE_SKILL),
        MAUL => Some(&MAUL_SKILL),
        _ => None,
    }
}

/// One overlay tier: (overlay.txt name, program, offset, hardKillOnDestroy).
type Tier = (String, String, [f32; 3], bool);

#[derive(Default)]
struct Tiers {
    front: Vec<Tier>,
    back: Vec<Tier>,
}

static TIERS: Mutex<BTreeMap<u32, Arc<Tiers>>> = Mutex::new(BTreeMap::new());
/// A carrier ticker runs for the skill (later casts of the same skill leave the drawing to it).
static CARRIER: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
/// Generation of the drawn tier: a unit ends when the generation it was made for is over.
static GEN: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// StateSetFn16: the tier index of `count` charges with calc2 `cap` over `n` overlay rows.
pub fn tier(count: i32, cap: i32, n: usize) -> Option<usize> {
    let n = n as i32;
    if count <= 0 || n <= 0 {
        return None;
    }
    let max = cap.min(n);
    if max <= 0 {
        return None;
    }
    let stack = count.min(n);
    Some((((stack - 1) * n / max).clamp(0, n - 1)) as usize)
}

/// overlay.txt names of the state's overlay1 .. overlay2 and overlay3 .. overlay4 rows.
pub fn tier_names(st: &BTreeMap<String, String>, overlays: &[BTreeMap<String, String>]) -> Result<(Vec<String>, Vec<String>), String> {
    let id_of = |k: &str| -> Result<Option<i32>, String> {
        let Some(n) = st.get(k).map(|v| v.trim()).filter(|v| !v.is_empty()) else { return Ok(None) };
        overlays.iter().find(|r| r.get("overlay").is_some_and(|o| o.eq_ignore_ascii_case(n))).and_then(|r| int(r, "*ID")).map(Some).ok_or(format!("overlay.txt has no row {n}"))
    };
    let name_of = |id: i32| overlays.iter().find(|r| int(r, "*ID") == Some(id)).and_then(|r| r.get("overlay").cloned());
    let range = |a: &str, b: &str| -> Result<Vec<String>, String> {
        match (id_of(a)?, id_of(b)?) {
            (Some(x), Some(y)) if y >= x => (x..=y).map(|i| name_of(i).ok_or(format!("overlay.txt has no row {i}"))).collect(),
            (Some(x), None) => Ok(name_of(x).into_iter().collect()),
            _ => Ok(Vec::new()),
        }
    };
    Ok((range("overlay1", "overlay2")?, range("overlay3", "overlay4")?))
}

fn load(read: Read, id: u32) -> Result<(MissilePlan, Tiers), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).ok_or(format!("skills.txt has no row {id}"))?;
    let name = s.get("skill").cloned().unwrap_or_default();
    let state = s.get("aurastate").filter(|v| !v.is_empty()).ok_or(format!("{name}: no aurastate"))?;
    let states = tsv_rows(&read(STATES_TXT)?);
    let st = states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(state))).ok_or(format!("states.txt has no row {state}"))?;
    if int(st, "setfunc") != Some(16) {
        return Err(format!("states.txt {state}: setfunc {:?}, the port covers 16", int(st, "setfunc")));
    }
    let overlays = tsv_rows(&read("data/global/excel/overlay.txt")?);
    let (front, back) = tier_names(st, &overlays)?;
    let class = s.get("charclass").cloned().unwrap_or_default();
    let resolve = |n: &String| -> Result<Tier, String> {
        let row: BTreeMap<String, String> = [("castoverlay".to_string(), n.clone()), ("charclass".to_string(), class.clone())].into_iter().collect();
        match caster_plan(read, &row) {
            // An HD definition without a particle entity (feralrage_Nback, maul_Nback) draws nothing for that row.
            Err(e) if e.ends_with(": no program") => Ok((n.clone(), String::new(), [0.; 3], true)),
            r => {
                let c = r?.ok_or(format!("{n}: no overlay"))?;
                Ok((n.clone(), c.program, c.offset, c.hard_kill_on_destroy))
            }
        }
    };
    let t = Tiers { front: front.iter().map(resolve).collect::<Result<_, _>>()?, back: back.iter().map(resolve).collect::<Result<_, _>>()? };
    let first = t.front.iter().chain(t.back.iter()).find(|x| !x.1.is_empty()).ok_or(format!("states.txt {state}: no drawn overlay row"))?;
    let mut plan = clip_plan(id, &name, &first.1, 1.0);
    plan.offset = first.2;
    for tier in t.front.iter().chain(t.back.iter()).filter(|x| !x.1.is_empty() && !std::ptr::eq(*x, first)) {
        let mut p = clip_plan(id, &name, &tier.1, 1.0);
        p.offset = tier.2;
        plan.subs.push(unit_sub(p));
    }
    Ok((plan, t))
}

/// Pack settings of a state overlay (the state still host).
static PACK: State = State { id: FERAL_RAGE, sources: &[] };

impl CastSkill for ChargeOverlay {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        &[
            "wiki/Skills/Druid/232-Feral Rage, 233-Maul",
            "states.txt feralrage / maul setfunc 16 remfunc 11, overlay1..4; overlay.txt feralrage1..5(back), maul1..5(back) (Character druid)",
            "redivivus D2Client PLRSKILLS_StateSetFn16_StackOverlay / StateRemFn11_StackOverlay (legacy code reconstruction)",
        ]
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_CHARGE_OVERLAY=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let (plan, tiers) = load(read, self.id)?;
        if let Ok(mut g) = TIERS.lock() {
            g.insert(self.id, Arc::new(tiers));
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
        Some(Box::new(Carrier { id: self.id, slot: self.slot, shown: None, seen: false }))
    }
}

/// A later cast while a carrier runs: nothing to draw.
struct Idle;
impl CastTicker for Idle {
    fn frame(&mut self, _frame: u32, _ctx: &TickCtx) -> TickOut {
        TickOut { units: Vec::new(), done: true }
    }
}

struct Carrier {
    id: u32,
    slot: usize,
    shown: Option<usize>,
    /// A charge was shown: its expiry ends the carrier.
    seen: bool,
}

/// The strike applies the charge at its action tick, after the ticker starts; without a charge the carrier waits this
/// long past the clip (AUTHORED, as the spirit aura carrier).
const STRIKE_GRACE_S: f32 = 1.0;

impl Drop for Carrier {
    fn drop(&mut self) {
        GEN[self.slot].fetch_add(1, Ordering::AcqRel);
        CARRIER[self.slot].store(false, Ordering::Release);
    }
}

impl CastTicker for Carrier {
    fn frame(&mut self, _frame: u32, ctx: &TickCtx) -> TickOut {
        let tiers = TIERS.lock().ok().and_then(|g| g.get(&self.id).cloned()).unwrap_or_default();
        let charge = super::transformed_melee::charge(self.id);
        let want = charge.and_then(|(count, cap)| tier(count, cap, tiers.front.len()));
        self.seen |= want.is_some();
        let mut units = Vec::new();
        if want != self.shown {
            let generation = GEN[self.slot].fetch_add(1, Ordering::AcqRel) + 1;
            self.shown = want;
            if sweep_on() {
                println!("906 druid charge overlay {} {}", self.id, serde_json::json!({"charge": charge, "tier": want}));
            }
            if let Some(t) = want {
                let yaw = ctx.cast.facing[0].atan2(ctx.cast.facing[2]);
                let backs = tiers.back.get(t);
                for (k, tier) in tiers.front.get(t).into_iter().chain(backs).filter(|x| !x.1.is_empty()).enumerate() {
                    units.push(EffectUnit {
                        missile: None,
                        program: tier.1.clone(),
                        anchor: ctx.caster_pos,
                        delay_s: 0.0,
                        life_s: 600.0,
                        offset: tier.2,
                        track: None,
                        missile_frames: None,
                        motion: Arc::new(ChargeFollow { follow: Follow::new(ctx.caster_pos, yaw, avatar_root()), slot: self.slot, generation, born: cast::clock(0.0) }),
                        running_for_life: true,
                        hide_at_end: tier.3,
                        light: false,
                        label: format!("{} charge {}", ctx.plan.skill_name, tier.0),
                        host_ints: Vec::new(),
                        seed: None,
                        policies: if k == 0 {
                            vec![format!(
                                "charge overlay: StateSetFn16 (SOURCE) keeps overlay1 + (stack - 1) * n / min(calc2, n) of the {} front and {} back rows; charge {:?} (count, calc2 at the strike level) from the skill-test strike port; follows the avatar root (state Follow, HYPOTHESIS); ends when the charge expires or the tier changes (remfunc 11, SOURCE)",
                                tiers.front.len(),
                                tiers.back.len(),
                                charge
                            )]
                        } else {
                            Vec::new()
                        },
                        model_missile: false,
                    });
                }
            }
        }
        TickOut { units, done: want.is_none() && (self.seen || ctx.t_s > ctx.cast.clip_s + STRIKE_GRACE_S) }
    }
}

struct ChargeFollow {
    follow: Follow,
    slot: usize,
    generation: u32,
    born: f64,
}

impl EffectMotion for ChargeFollow {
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
        if GEN[self.slot].load(Ordering::Acquire) == self.generation {
            let age = (cast::clock(self.born) - self.born).max(0.0) as f32;
            return Some(age + 1.0);
        }
        Some(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_overlay_tiers_follow_setfunc16() {
        // n = 5 rows: with calc2 >= 5 one row per charge; with calc2 3 the rows 0, 1, 3.
        assert_eq!((1..=6).map(|c| tier(c, 5, 5)).collect::<Vec<_>>(), vec![Some(0), Some(1), Some(2), Some(3), Some(4), Some(4)]);
        assert_eq!((1..=3).map(|c| tier(c, 3, 5)).collect::<Vec<_>>(), vec![Some(0), Some(1), Some(3)]);
        assert_eq!(tier(0, 3, 5), None);
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        for id in [FERAL_RAGE, MAUL] {
            let (plan, t) = load(&read, id).unwrap();
            println!("CHARGE {id} front {:?} back {:?}", t.front.iter().map(|x| &x.1).collect::<Vec<_>>(), t.back.iter().map(|x| &x.1).collect::<Vec<_>>());
            let drawn = t.front.iter().chain(t.back.iter()).filter(|x| !x.1.is_empty()).count();
            assert_eq!((t.front.len(), t.back.len(), plan.subs.len() + 1), (5, 5, drawn));
            assert!(t.front.iter().all(|x| !x.1.is_empty()), "every front tier draws");
        }
    }
}
