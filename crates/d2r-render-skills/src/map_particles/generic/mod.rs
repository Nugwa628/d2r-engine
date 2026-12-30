//! Data-driven skill and missile presenter: skills.txt / missiles.txt function ids resolve to registered handlers.
//! Each family (create, lob, cltdo_a, cltdo_b, missdo, missdo_tail, misshit) lives in its own file and registers through `register()`.
use super::castapi::{CastInput, EffectUnit};
use super::cast::{explosion_plan, int, json_of, missile_unit_plan_at, overlay_unit_plan, tsv_rows, MissilePlan, Read, SubRole, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use super::shared_tsv::Rows;
use serde_json::Value;
use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) mod cltdo_a;
pub(crate) mod cltdo_b;
pub(crate) mod create;
pub mod flight;
pub mod share;
pub(crate) mod lob;
pub(crate) mod misshit;
pub(crate) use misshit::with_targets;
pub(crate) mod missdo;
pub(crate) mod missdo_tail;
#[cfg(test)]
mod coverage_tests;

pub(crate) use super::shared_tsv::Row;

/// Deepest chain of sub-missiles one plan follows before it is a cycle.
const MAX_PLAN_DEPTH: usize = 16;

thread_local! {
    static PLANNING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Marks one missile row as being planned; any missile planned again below it, or a chain past `MAX_PLAN_DEPTH`, is an `Err`.
pub(crate) struct PlanGuard;

impl PlanGuard {
    pub(crate) fn enter(missile: &str) -> Result<Self, String> {
        PLANNING.with(|stack| {
            let mut stack = stack.borrow_mut();
            if stack.iter().any(|m| m.eq_ignore_ascii_case(missile)) {
                return Err(format!("missile {missile}: sub-missile chain returns to {missile} (cycle: {})", stack.join(" -> ")));
            }
            if stack.len() >= MAX_PLAN_DEPTH {
                return Err(format!("missile {missile}: sub-missile chain deeper than {MAX_PLAN_DEPTH}"));
            }
            stack.push(missile.to_string());
            Ok(Self)
        })
    }
}

impl Drop for PlanGuard {
    fn drop(&mut self) {
        PLANNING.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// A static slice of one family's handlers, returned by each family file's `register()`.
pub(crate) type Registry<T> = &'static [&'static T];

/// The four function columns the presenter dispatches on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FuncKind {
    /// skills.txt `srvdofunc` (missile creation).
    SrvDo,
    /// skills.txt `cltdofunc` (client cast effects).
    CltDo,
    /// missiles.txt `pCltDoFunc` (missile motion and trail).
    MissDo,
    /// missiles.txt `pCltHitFunc` (hit spawns and overlays).
    MissHit,
}

impl FuncKind {
    pub(crate) const fn column(self) -> &'static str {
        match self {
            Self::SrvDo => "srvdofunc",
            Self::CltDo => "cltdofunc",
            Self::MissDo => "pCltDoFunc",
            Self::MissHit => "pCltHitFunc",
        }
    }
}

/// The installed rows of one read: skills.txt, missiles.txt and the missiles.json entity map.
pub(crate) struct Tables {
    pub(crate) skills: Rows,
    pub(crate) missiles: Rows,
    pub(crate) map: Value,
}

impl Tables {
    pub(crate) fn read(read: Read) -> Result<Self, String> {
        Ok(Self { skills: tsv_rows(&read(SKILLS_TXT)?), missiles: tsv_rows(&read(MISSILES_TXT)?), map: json_of(read, MISSILES_JSON)? })
    }
    pub(crate) fn skill(&self, id: u32) -> Result<&Row, String> {
        self.skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).ok_or(format!("skills.txt has no row {id}"))
    }
    pub(crate) fn missile(&self, name: &str) -> Result<&Row, String> {
        self.missiles.iter().find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(name))).ok_or(format!("missiles.txt has no row {name}"))
    }
}

/// A skills.txt or missiles.txt formula at skill level `lvl`. The cast input carries no character stats, so a `stat(...)` term
/// counts as 0: the skill without its bonuses.
pub(crate) fn skill_calc(formula: &str, params: &[i32; 8], lvl: i32) -> Result<i32, String> {
    use d2r_game::missile_unit_hit::{eval_skill_calc_env, SkillCalcEnv};
    eval_skill_calc_env(formula, params, lvl, &SkillCalcEnv { skill: &|_| Some(lvl), stat: &|_, _| Some(0), edmn: None, edmx: None })
}

/// What a handler's `plan` sees: the tables and the skill row being resolved.
pub(crate) struct Ctx<'a> {
    pub(crate) read: Read<'a>,
    pub(crate) tables: &'a Tables,
    pub(crate) skill: &'a Row,
    pub(crate) id: u32,
    pub(crate) name: &'a str,
    pub(crate) lvl: u32,
}

impl Ctx<'_> {
    /// The missiles.txt row a column of `row` names (`CltHitSubMissile1`, `HitSubMissile1`, ...); `None` when the column is empty.
    pub(crate) fn named(&self, row: &Row, column: &str) -> Result<Option<&Row>, String> {
        row.get(column).filter(|v| !v.is_empty()).map(|n| self.tables.missile(n)).transpose()
    }
    /// A moving missile of `row` (velocity from the row, program from its HD entity).
    pub(crate) fn flight_plan(&self, row: &Row, extra_vel: i32) -> Result<MissilePlan, String> {
        let row = missdo::resolved(self, row)?;
        missile_unit_plan_at(self.read, &self.tables.map, &row, self.id, self.name, super::cast::Creation::Single, extra_vel, self.lvl as i32)
    }
    /// A standing unit of the missile row `missile` (explosion, hit sub-missile): no motion, its Range is its clock.
    pub(crate) fn unit_plan(&self, missile: &str) -> Result<MissilePlan, String> {
        explosion_plan(self.read, &self.tables.map, &self.tables.missiles, missile, self.id, self.name)
    }
    /// A standing unit of the overlays.txt overlay `overlay` (target or hit overlay).
    pub(crate) fn overlay_plan(&self, overlay: &str) -> Result<MissilePlan, String> {
        overlay_unit_plan(self.read, overlay, self.id, self.name)
    }
}

/// One handler's planned numbers and programs for a skill or missile row.
#[derive(Debug, Default)]
pub(crate) struct Layer {
    pub(crate) func: u32,
    /// missiles.txt `Missile` the layer belongs to (empty for a skill-level layer).
    pub(crate) missile: String,
    /// Programs the layer plays, packed and bound at start with the plan.
    pub(crate) plans: Vec<MissilePlan>,
    pub(crate) nums: Vec<i64>,
    /// Handler-private payload read back in `spawn`.
    pub(crate) data: Option<Arc<dyn Any + Send + Sync>>,
    pub(crate) children: Vec<Bound>,
}

impl Layer {
    pub(crate) fn new(func: u32, missile: &str) -> Self {
        Self { func, missile: missile.to_string(), ..Self::default() }
    }
}

/// A planned layer with the handler that spawns it.
pub(crate) enum Bound {
    CltDo(&'static dyn CltDo, Layer),
    MissDo(&'static dyn MissDo, Layer),
    MissHit(&'static dyn MissHit, Layer),
}

impl std::fmt::Debug for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (kind, layer) = self.parts();
        write!(f, "{}:{} {}", kind.column(), layer.func, layer.missile)
    }
}

impl Bound {
    pub(crate) fn parts(&self) -> (FuncKind, &Layer) {
        match self {
            Self::CltDo(_, l) => (FuncKind::CltDo, l),
            Self::MissDo(_, l) => (FuncKind::MissDo, l),
            Self::MissHit(_, l) => (FuncKind::MissHit, l),
        }
    }
}

/// One created missile: where it starts and which way it flies, before the release delay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Launch {
    pub(crate) index: usize,
    pub(crate) anchor: [f32; 3],
    pub(crate) dir: [f32; 3],
    pub(crate) delay_s: f32,
}

/// One missile contact handed to the hit handlers; `delay_s` counts from the cast start.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit<'a> {
    pub(crate) cast: &'a CastInput,
    pub(crate) missile: &'a str,
    pub(crate) pos: [f32; 3],
    pub(crate) dir: [f32; 3],
    pub(crate) delay_s: f32,
}

/// srvdofunc: creates the skill's first missile plan and its launches.
pub(crate) trait Create: Sync {
    fn ids(&self) -> &'static [u32];
    /// `true` claims skills.txt rows with `srvdofunc` 0 and `lob` 1 instead of listing ids.
    fn lob(&self) -> bool {
        false
    }
    fn refused(&self) -> &'static [(u32, &'static str)] {
        &[]
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String>;
    /// Default: the table launches (one missile toward the target, or the 64-missile ring).
    fn launches(&self, plan: &MissilePlan, cast: &CastInput) -> Result<Vec<Launch>, String> {
        create::table_launches(plan, cast)
    }
    /// Default: straight table flight for one launch; lob overrides range frames from cast distance.
    fn units(&self, plan: &MissilePlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
        Ok(straight_units(plan, cast, launch))
    }
}

/// Stand-in creator of a skill whose `cltdofunc` owns the client presentation and whose `srvdofunc` is server-side only: launches nothing.
struct ClientOnly;
static CLIENT_ONLY: ClientOnly = ClientOnly;

impl Create for ClientOnly {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn plan(&self, _: &Ctx) -> Result<MissilePlan, String> {
        Err("client-only skill has no creation plan".to_string())
    }
    fn launches(&self, _: &MissilePlan, _: &CastInput) -> Result<Vec<Launch>, String> {
        Ok(Vec::new())
    }
    fn units(&self, _: &MissilePlan, _: &CastInput, _: &Launch) -> Result<Vec<EffectUnit>, String> {
        Ok(Vec::new())
    }
}

/// Single-missile creation from `srvmissile` when a skill's `srvdofunc` is server-only.
struct SingleSrvCreate;
static SINGLE_SRV_CREATE: SingleSrvCreate = SingleSrvCreate;

impl Create for SingleSrvCreate {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String> {
        create::single_plan(cx)
    }
}

/// Stationary `cltmissilea` fallback anchored at the cast target for corpse-targeted skills.
struct TargetClientDefault;
static TARGET_CLIENT_DEFAULT: TargetClientDefault = TargetClientDefault;

impl Create for TargetClientDefault {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String> {
        create::CLIENT_DEFAULT.plan(cx)
    }
    fn launches(&self, _: &MissilePlan, cast: &CastInput) -> Result<Vec<Launch>, String> {
        Ok(vec![Launch { index: 0, anchor: cast.target, dir: cast.facing, delay_s: 0.0 }])
    }
    fn units(&self, plan: &MissilePlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
        if plan.vel <= 0 {
            let mut unit = EffectUnit::ground(plan, cast, launch.anchor, launch.delay_s, plan.range_s());
            unit.motion = Arc::new(super::castapi::Fixed { dir: launch.dir });
            return Ok(plan.effect_units(unit, cast.release_rel));
        }
        Ok(straight_units(plan, cast, launch))
    }
}

/// cltdofunc: client effects of the cast itself (extra overlays, ground effects, child missiles).
pub(crate) trait CltDo: Sync {
    fn ids(&self) -> &'static [u32];
    fn refused(&self) -> &'static [(u32, &'static str)] {
        &[]
    }
    fn plan(&self, cx: &Ctx, func: u32) -> Result<Layer, String>;
    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String>;
}

/// pCltDoFunc: motion and trail of one missile row, called once per launch.
pub(crate) trait MissDo: Sync {
    fn ids(&self) -> &'static [u32];
    fn refused(&self) -> &'static [(u32, &'static str)] {
        &[]
    }
    fn plan(&self, cx: &Ctx, func: u32, missile: &Row) -> Result<Layer, String>;
    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String>;
    fn spawn_along(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput, launch: &Launch, _base: Vec<EffectUnit>) -> Result<Vec<EffectUnit>, String> {
        self.spawn(layer, plan, cast, launch)
    }
}

/// pCltHitFunc: hit spawns and overlays of one missile row, called per contact.
pub(crate) trait MissHit: Sync {
    fn ids(&self) -> &'static [u32];
    fn refused(&self) -> &'static [(u32, &'static str)] {
        &[]
    }
    fn plan(&self, cx: &Ctx, func: u32, missile: &Row) -> Result<Layer, String>;
    fn spawn(&self, layer: &Layer, plan: &GenericPlan, hit: &Hit) -> Result<Vec<EffectUnit>, String>;
}

fn creates() -> impl Iterator<Item = &'static dyn Create> {
    create::register().iter().chain(lob::register()).copied()
}
fn cltdos() -> impl Iterator<Item = &'static dyn CltDo> {
    cltdo_a::register().iter().chain(cltdo_b::register()).copied()
}
fn missdos() -> impl Iterator<Item = &'static dyn MissDo> {
    missdo::register().iter().chain(missdo_tail::register()).copied()
}
fn misshits() -> impl Iterator<Item = &'static dyn MissHit> {
    misshit::register().iter().copied()
}

/// The handler of `func`, or `Err` naming the column and id: explicitly refused ids carry their reason.
fn lookup<T: ?Sized>(
    kind: FuncKind,
    func: u32,
    all: impl Iterator<Item = &'static T>,
    ids: fn(&T) -> &'static [u32],
    refused: fn(&T) -> &'static [(u32, &'static str)],
) -> Result<&'static T, String> {
    let all: Vec<&'static T> = all.collect();
    if let Some((_, reason)) = all.iter().flat_map(|h| refused(h)).find(|(id, _)| *id == func) {
        return Err(format!("{} {func} refused: {reason}", kind.column()));
    }
    all.into_iter().find(|h| ids(h).contains(&func)).ok_or_else(|| format!("{} {func} not ported: no generic handler registered", kind.column()))
}

/// The function id of a row column; empty and 0 mean no function.
fn func_of(row: &Row, kind: FuncKind) -> Result<Option<u32>, String> {
    match int(row, kind.column()) {
        None | Some(0) => Ok(None),
        Some(n) if n > 0 => Ok(Some(n as u32)),
        Some(n) => Err(format!("{} {n}: negative function id", kind.column())),
    }
}

fn trimmed<'a>(row: &'a Row, column: &str) -> &'a str {
    row.get(column).map(|v| v.trim()).unwrap_or("")
}

fn spray19_base_creator(row: &Row, spray_empty: bool) -> Option<&'static dyn Create> {
    let srv = trimmed(row, "srvmissile");
    let clt = trimmed(row, "cltmissile");
    let a = trimmed(row, "cltmissilea");
    let (base, is_srv) = if !srv.is_empty() {
        (srv, true)
    } else if !clt.is_empty() {
        (clt, false)
    } else {
        return None;
    };
    let distinct = !a.is_empty() && !base.eq_ignore_ascii_case(a);
    if !distinct && !spray_empty {
        return None;
    }
    if int(row, "lob") == Some(1) {
        return creates().find(|h| h.lob());
    }
    if special_flight(row) {
        return None;
    }
    Some(if is_srv { &SINGLE_SRV_CREATE } else { &create::CLIENT_DEFAULT })
}

pub(crate) fn creator_of(skill: &Row) -> Result<&'static dyn Create, String> {
    let func = func_of(skill, FuncKind::SrvDo)?.unwrap_or(0);
    let clt = func_of(skill, FuncKind::CltDo)?;
    let has_srv = skill.get("srvmissile").is_some_and(|v| !v.trim().is_empty());
    if func != 22 && clt == Some(19) && let Some(create) = spray19_base_creator(skill, false) {
        return Ok(create);
    }
    let default_srv = func == 0 || (func != 22 && has_srv && matches!(clt, None | Some(83)));
    if default_srv && int(skill, "lob") == Some(1) {
        return creates().find(|h| h.lob()).ok_or_else(|| "lob missile creation (SKILLS_CreateMissileFromOrigin) not ported".to_string());
    }
    if default_srv {
        return lookup(FuncKind::SrvDo, 0, creates().filter(|h| !h.lob()), |h| h.ids(), |h| h.refused());
    }
    lookup(FuncKind::SrvDo, func, creates().filter(|h| !h.lob()), |h| h.ids(), |h| h.refused())
}

/// Registered and explicitly refused ids of one function column, ascending.
pub(crate) fn coverage(kind: FuncKind) -> (Vec<u32>, Vec<(u32, &'static str)>) {
    let (mut ids, mut refused): (Vec<u32>, Vec<(u32, &'static str)>) = match kind {
        FuncKind::SrvDo => (creates().flat_map(|h| h.ids()).copied().collect(), creates().flat_map(|h| h.refused()).copied().collect()),
        FuncKind::CltDo => (cltdos().flat_map(|h| h.ids()).copied().collect(), cltdos().flat_map(|h| h.refused()).copied().collect()),
        FuncKind::MissDo => (missdos().flat_map(|h| h.ids()).copied().collect(), missdos().flat_map(|h| h.refused()).copied().collect()),
        FuncKind::MissHit => (misshits().flat_map(|h| h.ids()).copied().collect(), misshits().flat_map(|h| h.refused()).copied().collect()),
    };
    ids.sort_unstable();
    refused.sort_unstable();
    (ids, refused)
}

/// Every id registered twice, or both registered and refused, as one message per problem.
pub(crate) fn audit() -> Vec<String> {
    let mut out = Vec::new();
    for kind in [FuncKind::SrvDo, FuncKind::CltDo, FuncKind::MissDo, FuncKind::MissHit] {
        let (ids, refused) = coverage(kind);
        out.extend(ids.windows(2).filter(|w| w[0] == w[1]).map(|w| format!("{} {} registered twice", kind.column(), w[0])));
        out.extend(refused.iter().filter(|(id, _)| ids.contains(id)).map(|(id, _)| format!("{} {id} both registered and refused", kind.column())));
    }
    out
}

/// How a colliding missile responds to a monster contact.
#[derive(Clone, Debug)]
pub(crate) struct StrikeSpec {
    pub(crate) removes_on_hit: bool,
    pub(crate) explosion: Option<MissilePlan>,
}

/// A skill resolved through the registries: its creation plan and every handler layer.
pub(crate) struct GenericPlan {
    pub(crate) skill: u32,
    pub(crate) name: String,
    pub(crate) lvl: u32,
    pub(crate) base: MissilePlan,
    pub(crate) create: &'static dyn Create,
    pub(crate) layers: Vec<Bound>,
    /// Colliding missiles (lower case) that stop at monsters or emit contact effects while piercing.
    pub(crate) strikes: BTreeMap<String, StrikeSpec>,
}

impl std::fmt::Debug for GenericPlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenericPlan").field("skill", &self.skill).field("name", &self.name).field("layers", &self.layers).finish()
    }
}

impl GenericPlan {
    /// Every program plan to pack and bind: the creation chain plus the plans of every layer.
    pub(crate) fn plans(&self) -> Vec<&MissilePlan> {
        fn walk<'a>(layers: &'a [Bound], out: &mut Vec<&'a MissilePlan>) {
            for b in layers {
                let layer = b.parts().1;
                out.extend(layer.plans.iter());
                walk(&layer.children, out);
            }
        }
        let mut out = self.base.all();
        walk(&self.layers, &mut out);
        out.extend(self.strikes.values().filter_map(|s| s.explosion.as_ref()));
        out
    }

    pub(crate) fn has_visible_presentation(&self) -> bool {
        fn walk(layers: &[Bound]) -> bool {
            layers.iter().any(|b| {
                let l = b.parts().1;
                l.plans.iter().any(MissilePlan::is_visible) || walk(&l.children)
            })
        }
        self.base.is_visible() || walk(&self.layers)
    }

    pub(crate) fn has_visible_program(&self) -> bool {
        self.has_visible_presentation()
    }

    pub(crate) fn always_explodes(&self, missile: &str) -> bool {
        fn walk(layers: &[Bound], missile: &str) -> bool {
            layers.iter().any(|b| {
                let l = b.parts().1;
                (matches!(b, Bound::MissHit(..))
                    && l.missile.eq_ignore_ascii_case(missile)
                    && l.data.as_deref().is_some_and(|d| d.is::<AlwaysExplodeTag>()))
                    || walk(&l.children, missile)
            })
        }
        walk(&self.layers, missile)
    }

    fn emit_visible(&self, cast: &CastInput, units: Vec<EffectUnit>, out: &mut Vec<EffectUnit>, depth: usize) -> Result<bool, String> {
        let mut hit_base = false;
        for u in units {
            if u.is_visible() {
                hit_base |= u.missile.as_deref().is_some_and(|m| m.eq_ignore_ascii_case(&self.base.missile));
                out.push(u);
                continue;
            }
            if u.missile_frames.is_some()
                && let Some(missile) = u.missile.as_deref()
            {
                hit_base |= missile.eq_ignore_ascii_case(&self.base.missile);
                let (shift, dir) = u.motion.path(u.life_s);
                let pos = [0, 1, 2].map(|i| u.anchor[i] + shift[i]);
                let hit = Hit { cast, missile, pos, dir, delay_s: u.delay_s + u.life_s };
                let first = out.len();
                self.emit_hit(&hit, out, depth)?;
                flight::at_range_end(&mut out[first..], &u);
                if self.strikes.contains_key(&missile.to_ascii_lowercase()) {
                    out.push(u);
                }
            }
        }
        Ok(hit_base)
    }

    fn emit_hit(&self, hit: &Hit<'_>, out: &mut Vec<EffectUnit>, depth: usize) -> Result<(), String> {
        if depth < MAX_PLAN_DEPTH {
            let raw = self.spawn_hit_raw(hit)?;
            let _ = self.emit_visible(hit.cast, raw, out, depth + 1)?;
            return Ok(());
        }
        for b in &self.layers {
            if let Bound::MissHit(h, l) = b
                && l.missile.eq_ignore_ascii_case(hit.missile)
                && l.data.as_deref().is_some_and(|d| d.is::<AlwaysExplodeTag>())
            {
                out.extend(h.spawn(l, self, hit)?);
            }
        }
        Ok(())
    }

    /// Units of one cast: the skill-level `cltdofunc` units, then each launch through its missile's `pCltDoFunc`.
    pub(crate) fn spawn(&self, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
        let mut out = Vec::new();
        for b in &self.layers {
            if let Bound::CltDo(h, l) = b {
                let skip_lob_dup = self.create.lob()
                    && l.func == 72
                    && !l.plans.is_empty()
                    && l.plans.iter().all(|p| p.missile.eq_ignore_ascii_case(&self.base.missile));
                if skip_lob_dup {
                    continue;
                }
                let _ = self.emit_visible(cast, h.spawn(l, self, cast)?, &mut out, 0)?;
            }
        }
        for launch in self.create.launches(&self.base, cast)? {
            let emitted = match self.motion_of(&self.base.missile) {
                Some((h, l)) if !(self.create.lob() && l.func == 1) => h.spawn(l, self, cast, &launch)?,
                _ => self.create.units(&self.base, cast, &launch)?,
            };
            let hit_base = self.emit_visible(cast, emitted, &mut out, 0)?;
            if !self.base.is_visible() && !hit_base {
                let life_s = self.base.range_s();
                let delay_s = cast.release.time.max(0.0) + launch.delay_s;
                let (pos, dir) = if self.base.vel > 0 && self.base.accel != 0 {
                    let units = self.base.table_units(launch.anchor, launch.dir, Vec::new(), delay_s, life_s, None);
                    let (shift, dir) = units.first().map_or(([0.0; 3], launch.dir), |u| u.motion.path(life_s));
                    ([0, 1, 2].map(|i| launch.anchor[i] + shift[i]), dir)
                } else {
                    ([0, 1, 2].map(|i| launch.anchor[i] + launch.dir[i] * self.base.speed_world_per_s * life_s), launch.dir)
                };
                let hit = Hit { cast, missile: &self.base.missile, pos, dir, delay_s: delay_s + life_s };
                self.emit_hit(&hit, &mut out, 0)?;
            }
        }
        Ok(out)
    }

    fn spawn_hit_raw(&self, hit: &Hit<'_>) -> Result<Vec<EffectUnit>, String> {
        fn walk(
            layers: &[Bound],
            plan: &GenericPlan,
            hit: &Hit,
            visited: &mut BTreeSet<(FuncKind, bool, u32, String)>,
            out: &mut Vec<EffectUnit>,
        ) -> Result<(), String> {
            for b in layers {
                let (kind, l) = b.parts();
                let is_always_explode = matches!(b, Bound::MissHit(..))
                    && l.data.as_deref().is_some_and(|d| d.is::<AlwaysExplodeTag>());
                if !l.missile.is_empty()
                    && !visited.insert((kind, is_always_explode, l.func, l.missile.to_ascii_lowercase()))
                {
                    continue;
                }
                if let Bound::MissHit(h, l) = b && l.missile.eq_ignore_ascii_case(hit.missile) {
                    out.extend(h.spawn(l, plan, hit)?);
                }
                walk(&l.children, plan, hit, visited, out)?;
            }
            Ok(())
        }
        let mut out = Vec::new();
        let mut visited = BTreeSet::new();
        walk(&self.layers, self, hit, &mut visited, &mut out)?;
        Ok(out)
    }

    /// Units of one contact of `hit.missile`: every `pCltHitFunc` layer of that missile (including child layers).
    pub(crate) fn spawn_hit(&self, hit: &Hit<'_>) -> Result<Vec<EffectUnit>, String> {
        self.spawn_hit_raw(hit)
    }

    pub(crate) fn spawn_hit_visible(&self, hit: &Hit<'_>) -> Result<Vec<EffectUnit>, String> {
        let mut out = Vec::new();
        self.emit_hit(hit, &mut out, 0)?;
        Ok(out)
    }

    /// The explosion of `missile` at a monster contact.
    pub(crate) fn strike_explosion(&self, cast: &CastInput, missile: &str, pos: [f32; 3]) -> Vec<EffectUnit> {
        self.strikes
            .get(&missile.to_ascii_lowercase())
            .and_then(|spec| spec.explosion.as_ref())
            .map_or_else(Vec::new, |plan| explosion_units(plan, cast, pos, 0.0))
    }

    pub(crate) fn motion_of(&self, missile: &str) -> Option<(&'static dyn MissDo, &Layer)> {
        fn walk<'a>(layers: &'a [Bound], missile: &str) -> Option<(&'static dyn MissDo, &'a Layer)> {
            for b in layers {
                if let Bound::MissDo(h, l) = b && l.missile.eq_ignore_ascii_case(missile) {
                    return Some((*h, l));
                }
                if let Some(found) = walk(&b.parts().1.children, missile) {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.layers, missile)
    }
}

struct AlwaysExplodeTag;
struct AlwaysExplodeHit;
static ALWAYS_EXPLODE_HIT: AlwaysExplodeHit = AlwaysExplodeHit;

impl MissHit for AlwaysExplodeHit {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn plan(&self, _: &Ctx, _: u32, _: &Row) -> Result<Layer, String> {
        Err("internal AlwaysExplode hit handler".to_string())
    }
    fn spawn(&self, layer: &Layer, _: &GenericPlan, hit: &Hit) -> Result<Vec<EffectUnit>, String> {
        let mut out = Vec::new();
        for exp in &layer.plans {
            out.extend(explosion_units(exp, hit.cast, hit.pos, hit.delay_s));
        }
        Ok(out)
    }
}

fn explosion_units(plan: &MissilePlan, cast: &CastInput, pos: [f32; 3], delay_s: f32) -> Vec<EffectUnit> {
    let mut unit = EffectUnit::ground(plan, cast, pos, 0.0, plan.range_s());
    unit.delay_s = delay_s;
    plan.effect_units(unit, None)
}

/// The drawn `ExplosionMissile` of `row`.
fn explosion_of(cx: &Ctx, row: &Row) -> Option<MissilePlan> {
    let exp_name = row.get("ExplosionMissile").map(|s| s.trim()).filter(|s| !s.is_empty())?;
    let exp_row = cx.tables.missile(exp_name).ok()?;
    let resolved = missdo::resolved(cx, exp_row).ok()?;
    let canonical = resolved.get("Missile").map_or(exp_name, String::as_str);
    explosion_plan(cx.read, &cx.tables.map, std::slice::from_ref(&resolved), canonical, cx.id, cx.name)
        .ok()
        .filter(MissilePlan::is_visible)
}

/// Every missile the plan names, each once.
fn missile_names(base: &MissilePlan, client_only: bool, layers: &[Bound]) -> Vec<String> {
    fn walk(layers: &[Bound], names: &mut Vec<String>) {
        for b in layers {
            let l = b.parts().1;
            if !l.missile.is_empty() {
                names.push(l.missile.clone());
            }
            for p in &l.plans {
                if !p.missile.is_empty() {
                    names.push(p.missile.clone());
                }
            }
            walk(&l.children, names);
        }
    }
    let mut names = Vec::new();
    if !client_only && !base.missile.is_empty() {
        names.push(base.missile.clone());
    }
    walk(layers, &mut names);
    let mut seen = BTreeSet::new();
    names.retain(|name| seen.insert(name.to_ascii_lowercase()));
    names
}

/// Colliding missiles of `names` that stop at monsters or emit contact effects while piercing.
fn strikes(cx: &Ctx, names: &[String]) -> BTreeMap<String, StrikeSpec> {
    let collides = |row: &Row| matches!(int(row, "CollideType"), Some(1 | 2 | 3 | 5 | 8));
    let removes = |row: &Row| {
        int(row, "CollideKill") == Some(1) || matches!(int(row, "pSrvHitFunc"), Some(1 | 13))
    };
    let tracks_to_hit = |row: &Row| int(row, "ToHit") == Some(1);
    let has_contact_fx = |row: &Row| {
        names_missile(row, "ExplosionMissile")
            || int(row, "pCltHitFunc").is_some_and(|f| f > 0)
            || names_missile(row, "ProgOverlay")
            || names_missile(row, "HitSound")
    };
    names
        .iter()
        .filter_map(|name| {
            let row = cx.tables.missile(name).ok().filter(|row| collides(row))?;
            let removes_on_hit = removes(row);
            if !removes_on_hit && !tracks_to_hit(row) && !has_contact_fx(row) {
                return None;
            }
            // AlwaysExplode rows already emit their ExplosionMissile via ALWAYS_EXPLODE_HIT on contact and range end.
            let explosion = if int(row, "AlwaysExplode") == Some(1) { None } else { explosion_of(cx, row) };
            Some((name.to_ascii_lowercase(), StrikeSpec { removes_on_hit, explosion }))
        })
        .collect()
}

fn always_explode_layers(cx: &Ctx, names: &[String]) -> Vec<Bound> {
    let mut out = Vec::new();
    for name in names {
        let Ok(row) = cx.tables.missile(name) else { continue };
        if int(row, "AlwaysExplode") != Some(1) {
            continue;
        }
        let mut layer = Layer::new(0, name);
        if let Some(exp) = explosion_of(cx, row) {
            layer.plans.push(exp);
        }
        layer.data = Some(Arc::new(AlwaysExplodeTag));
        out.push(Bound::MissHit(&ALWAYS_EXPLODE_HIT, layer));
    }
    out
}

/// The default straight table flight of `plan` from one launch (also the layers of a multi-program entity).
pub(crate) fn straight_units(plan: &MissilePlan, cast: &CastInput, launch: &Launch) -> Vec<EffectUnit> {
    plan.effect_units(EffectUnit::missile(plan, cast, launch.anchor, launch.dir, launch.delay_s), cast.release_rel)
}

/// Resolve the `pCltDoFunc` and `pCltHitFunc` layers of the missile row `name`; `Err` names the first unknown id.
pub(crate) fn missile_layers(cx: &Ctx, name: &str) -> Result<Vec<Bound>, String> {
    let row = cx.tables.missile(name)?;
    let mut out = Vec::new();
    if let Some(f) = func_of(row, FuncKind::MissDo)? {
        let h = lookup(FuncKind::MissDo, f, missdos(), |h| h.ids(), |h| h.refused()).map_err(|e| format!("missile {name}: {e}"))?;
        out.push(Bound::MissDo(h, h.plan(cx, f, row)?));
    }
    if let Some(f) = func_of(row, FuncKind::MissHit)? {
        let h = lookup(FuncKind::MissHit, f, misshits(), |h| h.ids(), |h| h.refused()).map_err(|e| format!("missile {name}: {e}"))?;
        out.push(Bound::MissHit(h, h.plan(cx, f, row)?));
    }
    Ok(out)
}

/// The plan and its sub-plans that are missiles.txt rows (the caster overlay layers are not).
fn row_plans(plan: &MissilePlan) -> Vec<&MissilePlan> {
    let mut out = vec![plan];
    for s in plan.subs.iter().filter(|s| s.role != SubRole::Caster) {
        out.extend(row_plans(&s.plan));
    }
    out
}

fn names_missile(row: &Row, column: &str) -> bool {
    row.get(column).is_some_and(|v| !v.trim().is_empty())
}

/// Whether the client has no missile art to draw for `skill`: its row names no client missile, or only rows whose whole client chain is
/// `CelFile` null. Its cast overlay and its states are then all it shows.
pub(crate) fn draws_no_missile(read: Read, skill: u32) -> Result<bool, String> {
    const CHAIN: [&str; 8] = ["CltSubMissile1", "CltSubMissile2", "CltSubMissile3", "CltHitSubMissile1", "CltHitSubMissile2", "CltHitSubMissile3", "CltHitSubMissile4", "ExplosionMissile"];
    const CLT_SUB: [&str; 3] = ["CltSubMissile1", "CltSubMissile2", "CltSubMissile3"];
    const SRV_SUB: [&str; 3] = ["SubMissile1", "SubMissile2", "SubMissile3"];
    let tables = Tables::read(read)?;
    let row = tables.skill(skill)?;
    let named = |row: &Row, columns: &[&str]| -> Vec<String> { columns.iter().filter(|c| names_missile(row, c)).map(|c| row[*c].trim().to_ascii_lowercase()).collect() };
    let (mut open, mut seen) = (named(row, &create::CLIENT_COLUMNS), BTreeSet::new());
    while let Some(name) = open.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let missile = tables.missile(&name)?;
        if !missile.get("CelFile").is_some_and(|c| c.trim().eq_ignore_ascii_case("null")) {
            return Ok(false);
        }
        open.extend(named(missile, &CHAIN));
        if int(missile, "pCltDoFunc") == Some(69) && CLT_SUB.iter().all(|c| !names_missile(missile, c)) {
            open.extend(named(missile, &SRV_SUB));
        }
    }
    Ok(true)
}

/// Whether the row asks for a flight that a straight `cltmissile` would misdraw: a lob, or a missile per charge.
fn special_flight(row: &Row) -> bool {
    ["lob", "progressive"].iter().any(|c| int(row, c) == Some(1))
}

fn stationary_client_a(cx: &Ctx) -> bool {
    let name = trimmed(cx.skill, "cltmissilea");
    if name.is_empty() || names_missile(cx.skill, "srvmissile") || names_missile(cx.skill, "cltmissile") || special_flight(cx.skill) {
        return false;
    }
    let Ok(m) = cx.tables.missile(name) else { return false };
    let Ok(resolved) = missdo::resolved(cx, m) else { return false };
    let vel = int(&resolved, "Vel").unwrap_or(0) + cx.lvl as i32 * int(&resolved, "VelLev").unwrap_or(0) / 8;
    vel <= 0
}

/// The client do function of a cast: an item-effect cast takes `ItemCltEffect` (> 1) when a handler is registered for it.
pub(crate) fn client_do_func(row: &Row, item: bool) -> Result<Option<u32>, String> {
    let own = int(row, "ItemCltEffect").filter(|&f| item && f > 1).map(|f| f as u32);
    match own.filter(|&f| lookup(FuncKind::CltDo, f, cltdos(), |h| h.ids(), |h| h.refused()).is_ok()) {
        Some(f) => Ok(Some(f)),
        None => func_of(row, FuncKind::CltDo),
    }
}

/// Resolve skill `skill` at level `lvl`: cast (`cltdofunc`), creation (`srvdofunc`, optional when a `cltdofunc` layer plans a program) and every missile's client functions.
pub(crate) fn plan(read: Read, skill: u32, lvl: u32) -> Result<GenericPlan, String> {
    plan_as(read, skill, lvl, false)
}

/// [`plan`] of an item-effect cast (0x99 / 0x9A with an item effect).
pub(crate) fn item_plan(read: Read, skill: u32, lvl: u32) -> Result<GenericPlan, String> {
    plan_as(read, skill, lvl, true)
}

fn plan_as(read: Read, skill: u32, lvl: u32, item: bool) -> Result<GenericPlan, String> {
    let tables = Tables::read(read)?;
    let row = tables.skill(skill)?;
    let name = row.get("skill").map(String::as_str).unwrap_or("");
    let cx = Ctx { read, tables: &tables, skill: row, id: skill, name, lvl };
    let mut layers = Vec::new();
    let clt_func = client_do_func(row, item)?;
    if let Some(f) = clt_func {
        let h = lookup(FuncKind::CltDo, f, cltdos(), |h| h.ids(), |h| h.refused())?;
        layers.push(Bound::CltDo(h, h.plan(&cx, f)?));
    }
    let first_layer_plan = |layers: &[Bound]| layers.iter().flat_map(|b| b.parts().1.plans.first()).next().cloned();
    let srv_func = func_of(row, FuncKind::SrvDo)?.unwrap_or(0);
    let spray19 = clt_func == Some(19) && srv_func != 22;
    let (create, base, client_only) = if spray19 {
        let spray_empty = first_layer_plan(&layers).is_none();
        match spray19_base_creator(row, spray_empty) {
            Some(create) => (create, create.plan(&cx)?, false),
            None => match first_layer_plan(&layers) {
                Some(base) => (&CLIENT_ONLY as &'static dyn Create, base, true),
                None => {
                    let create = creator_of(row)?;
                    (create, create.plan(&cx)?, false)
                }
            },
        }
    } else {
        match creator_of(row).and_then(|create| create.plan(&cx).map(|base| (create, base))) {
            Ok((create, base)) => (create, base, false),
            Err(_) if layers.is_empty() && names_missile(row, "cltmissile") && !special_flight(row) => {
                (&create::CLIENT_DEFAULT as &'static dyn Create, create::CLIENT_DEFAULT.plan(&cx)?, false)
            }
            Err(_) if layers.is_empty() && stationary_client_a(&cx) => {
                let create: &'static dyn Create = if int(row, "TargetCorpse") == Some(1) { &TARGET_CLIENT_DEFAULT } else { &create::CLIENT_DEFAULT };
                (create, create.plan(&cx)?, false)
            }
            Err(e) if layers.is_empty() => return Err(e),
            Err(e) => {
                let base = first_layer_plan(&layers).ok_or(e)?;
                (&CLIENT_ONLY as &'static dyn Create, base, true)
            }
        }
    };
    finish(&cx, create, base, client_only, layers)
}

/// Whether the client repeats the cast of `plan` while its button is held.
pub(crate) fn held_beam(plan: &GenericPlan) -> bool {
    plan.layers.iter().any(|b| matches!(b, Bound::CltDo(_, l) if l.func == cltdo_a::BEAM && l.nums.first() == Some(&1)))
}

/// cltprgfunc of a periodic skill whose events drop its `cltmissileb` (the retail Armageddon).
const EVENT_DROP_FUNC: u32 = 92;

/// What a server skill event of `skill` draws: `Ok(None)` when its row names no program function for the event `param`.
pub(crate) fn event_plan(read: Read, skill: u32, lvl: u32, param: u32) -> Result<Option<GenericPlan>, String> {
    let tables = Tables::read(read)?;
    let row = tables.skill(skill)?;
    // A charge skill's event carries its charges: that column, and with `prgstack` the ones before it. Any other skill has one function.
    let last = if int(row, "progressive") == Some(1) { param } else { 1 };
    let first = if int(row, "prgstack") == Some(1) { 1 } else { last };
    let funcs: Vec<u32> = (first..=last.min(3)).filter_map(|n| int(row, &format!("cltprgfunc{n}"))).filter_map(|f| u32::try_from(f).ok()).filter(|f| *f != 0).collect();
    if funcs.is_empty() {
        return Ok(None);
    }
    let name = row.get("skill").map(String::as_str).unwrap_or("");
    let cx = Ctx { read, tables: &tables, skill: row, id: skill, name, lvl };
    if funcs != [EVENT_DROP_FUNC] || names_missile(row, "cltmissilea") || !names_missile(row, "cltmissileb") {
        // The program functions share the table of the cast functions.
        let mut layers = Vec::new();
        for f in funcs {
            let h = lookup(FuncKind::CltDo, f, cltdos(), |h| h.ids(), |h| h.refused()).map_err(|e| format!("cltprgfunc: {e}"))?;
            layers.push(Bound::CltDo(h, h.plan(&cx, f)?));
        }
        let Some(base) = layers.iter().flat_map(|b| b.parts().1.plans.first()).next().cloned() else { return Ok(None) };
        return finish(&cx, &CLIENT_ONLY, base, true, layers).map(Some);
    }
    let base = create::EVENT_DROP.plan(&cx)?;
    finish(&cx, &create::EVENT_DROP, base, false, Vec::new()).map(Some)
}

/// Adds the client functions of every missile of `base` to `layers`; `Err` when nothing of the plan is visible.
fn finish(cx: &Ctx, create: &'static dyn Create, base: MissilePlan, client_only: bool, mut layers: Vec<Bound>) -> Result<GenericPlan, String> {
    if !client_only {
        let mut seen = std::collections::BTreeSet::new();
        for p in row_plans(&base).into_iter().filter(|p| seen.insert(p.missile.to_ascii_lowercase())) {
            layers.extend(missile_layers(cx, &p.missile)?);
        }
    }
    let names = missile_names(&base, client_only, &layers);
    layers.extend(always_explode_layers(cx, &names));
    let gp = GenericPlan { skill: cx.id, name: cx.name.to_string(), lvl: cx.lvl, base, create, layers, strikes: strikes(cx, &names) };
    if !gp.has_visible_presentation() {
        let entity = if gp.base.entity.is_empty() { "null" } else { gp.base.entity.as_str() };
        return Err(format!("data/hd/missiles/{entity}.json: no program"));
    }
    Ok(gp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SKILLS: &str = "skill\t*Id\tsrvdofunc\tlob\tsrvmissile\tcltdofunc\tcltmissilea\tcltmissileb\tcastoverlay\tcalc1\tcltprgfunc1\tcltprgfunc3\tcltmissile\tprogressive\tprgstack\n\
        carrier_do\t951\t\t\tnulldo\t\t\t\t\t\n\
        carrier_hit\t952\t\t\tnullhit\t\t\t\t\t\n\
        carrier_cel\t953\t\t\tcelnull\t\t\t\t\t\n\
        orphan_null\t954\t\t\tnullbare\t\t\t\t\t\n\
        empty_kids\t955\t\t\tnullnokids\t\t\t\t\t\n\
        model_hit\t956\t\t\tarrowhit\t\t\t\t\t\n\
        lob_other\t957\t42\t1\tsparkbolt\t\t\t\t\t\n\
        client_hit\t958\t8\t\t\t29\thitbolt\t\t\t\n\
        ovl_collide\t959\t20\t\t\t75\t\t\tstomp_dust\t\n\
        carrier_exp\t960\t\t\tnullexp\t\t\t\t\t\n\
        carrier_orb\t961\t\t\tnullorb\t\t\t\t\t\n\
        carrier_sub\t962\t\t\tnullnokids\t\t\tspark\t\t\n\
        model_bare\t963\t\t\tarrowbare\t\t\t\t\t\n\
        accel_hit\t964\t\t\tnullaccel\t\t\t\t\t\n\
        model_fan\t965\t8\t\t\t17\tarrowbare\t\t\t3\n\
        always_exp\t966\t\t\tnullalwaysexp\t\t\t\t\t\n\
        static_exp\t967\t\t\tstaticalwaysexp\t\t\t\t\t\n\
        gen_orb15\t968\t\t\torb15\t\t\t\t\t\n\
        event_drop\t969\t124\t\t\t\t\tnullalwaysexp\t\t\t92\n\
        event_other\t970\t124\t\t\t\tspark\t\t\t\t28\n\
        event_third\t972\t124\t\t\t\t\tnullalwaysexp\t\t\t\t92\t\t1\n\
        event_stack\t976\t35\t\t\t\tsparkbolt\t\t\t\t25\t\t\t1\t1\n\
        client_flat\t973\t124\t\t\t\t\t\t\t\t\t\tsparkbolt\n\
        charged\t974\t124\t\t\t\t\t\t\t\t\t\tsparkbolt\t1\n\
        lob_refused\t975\t124\t1\t\t\t\t\t\t\t\t\tsparkbolt\n";

    const MISSILES: &str = "Missile\t*ID\tCelFile\tVel\tRange\tAccel\tpSrvDoFunc\tSubMissile1\tpSrvHitFunc\tHitSubMissile1\tExplosionMissile\tAlwaysExplode\tpCltDoFunc\tCltParam1\tCltParam2\tCltSubMissile1\tpCltHitFunc\tcHitPar1\tcHitPar2\tCltHitSubMissile1\n\
        spark\t1\t\t0\t12\t\t1\t\t\t\t\t\t\t\t\t\t\t\t\t\n\
        sparkbolt\t2\t\t16\t20\t\t1\t\t\t\t\t\t1\t\t\t\t\t\t\t\n\
        nulldo\t3\tnull\t10\t10\t\t1\t\t\t\t\t\t19\t2\t4\tspark\t\t\t\t\n\
        nullhit\t4\tnull\t12\t15\t\t1\t\t\t\t\t\t1\t\t\t\t1\t1\t1\tspark\n\
        celnull\t5\tnull\t10\t10\t\t1\t\t\t\t\t\t19\t2\t4\tspark\t\t\t\t\n\
        nullbare\t6\tnull\t10\t10\t\t1\t\t\t\t\t\t1\t\t\t\t\t\t\t\n\
        nullnokids\t7\tnull\t10\t10\t\t1\t\t\t\t\t\t19\t2\t4\t\t\t\t\t\n\
        arrowhit\t8\t\t20\t15\t\t1\t\t\t\t\t\t1\t\t\t\t1\t1\t1\tspark\n\
        hitbolt\t9\t\t12\t15\t\t1\t\t\t\t\t\t1\t\t\t\t1\t1\t1\tspark\n\
        stomp_dust\t10\t\t10\t10\t\t1\t\t\t\t\t\t777\t\t\t\t\t\t\t\n\
        nullexp\t11\tnull\t10\t10\t\t1\t\t\t\tspark\t0\t1\t\t\t\t\t\t\t\n\
        nullorb\t12\tnull\t10\t10\t\t15\tspark\t\t\t\t\t1\t\t\t\t\t\t\t\n\
        arrowbare\t13\t\t20\t15\t\t1\t\t\t\t\t\t1\t\t\t\t\t\t\t\n\
        burst\t14\t\t0\t10\t\t1\t\t\t\t\t\t\t\t\t\t\t\t\t\n\
        nullaccel\t15\tnull\t24\t15\t-1000\t1\t\t\t\t\t\t46\t\t\tspark\t1\t0\t1\tburst\n\
        nullalwaysexp\t16\tnull\t10\t10\t\t1\t\t\t\tburst\t1\t1\t\t\t\t\t\t\t\n\
        staticalwaysexp\t17\t\t0\t10\t\t1\t\t\t\tburst\t1\t\t\t\t\t1\t0\t1\tspark\n\
        srvsub2\t18\t\t0\t10\t\t2\t\t\t\t\t\t\t\t\t\t\t\t\t\n\
        orb15\t19\tnull\t10\t10\t\t15\tsrvsub2\t36\tburst\t\t\t19\t2\t4\tspark\t\t\t\t\n";

    fn files() -> BTreeMap<String, Vec<u8>> {
        let vfx = |fx: &str| json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        let arrow = json!({"entities": [{"name": "entity_vfx", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let overlays = "overlay\tFilename\tAnimRate\tCharacter\nstomp_dust\tstompdust\t256\tcommon\n";
        BTreeMap::from([
            (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), MISSILES.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "spark": "ent_spark",
                    "sparkbolt": "ent_spark",
                    "hitbolt": "ent_spark",
                    "burst": "ent_burst",
                    "nulldo": "null",
                    "nullhit": "null",
                    "nullbare": "null",
                    "nullnokids": "null",
                    "nullexp": "null",
                    "nullorb": "null",
                    "nullaccel": "null",
                    "nullalwaysexp": "null",
                    "staticalwaysexp": "ent_spark",
                    "orb15": "null",
                    "arrowhit": "arrow",
                    "arrowbare": "arrow"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx("fx/spark.particles")),
            ("data/hd/missiles/ent_burst.json".to_string(), vfx("fx/burst.particles")),
            ("data/hd/missiles/null.json".to_string(), empty),
            ("data/hd/missiles/arrow.json".to_string(), arrow),
            ("data/hd/missiles/arrow/arrow.model".to_string(), b"mdl".to_vec()),
            ("data/global/excel/overlay.txt".to_string(), overlays.as_bytes().to_vec()),
            ("data/hd/overlays/common/stomp_dust.json".to_string(), vfx("fx/stomp_dust.particles")),
            ("data/global/overlays/stompdust.dcc".to_string(), vec![0x74, 6, 1, 14, 0, 0, 0]),
        ])
    }

    fn resolve(skill: u32) -> Result<GenericPlan, String> {
        let files = files();
        plan(&|rel| files.get(rel).cloned().ok_or(format!("{rel}: missing")), skill, 1)
    }

    #[test]
    fn an_item_cast_shows_a_handler_drawn_cast_overlay_once() {
        use crate::world_frame::unit_overlay::table_rows::TableRows;
        let mut files = files();
        let sheet = String::from_utf8(files[SKILLS_TXT].clone()).unwrap();
        let overlays = "overlay\tFilename\tAnimRate\tCharacter\nstomp_dust\tstompdust\t256\tcommon\nother_dust\totherdust\t256\tcommon\n";
        files.insert("data/global/excel/overlay.txt".into(), overlays.as_bytes().to_vec());
        let read = |path: &str| files.get(path).cloned().ok_or(format!("no file {path}"));
        let base = tsv_rows(sheet.as_bytes()).iter().find(|r| r["skill"] == "ovl_collide").unwrap().clone();
        // (cltdofunc, ItemCltEffect, ItemCastOverlay) -> the table's item overlay.
        for (own, effect, item, table) in [
            ("75", "", "", None),
            ("75", "", "stomp_dust", None),
            ("75", "", "other_dust", Some("other_dust")),
            ("75", "10", "stomp_dust", None),
            ("17", "75", "", None),
            ("75", "17", "", Some("stomp_dust")),
            ("", "", "", Some("stomp_dust")),
        ] {
            let mut row = base.clone();
            row.extend([("cltdofunc", own), ("ItemCltEffect", effect), ("ItemCastOverlay", item)].map(|(k, v)| (k.to_string(), v.to_string())));
            let rows = TableRows::build(&[row], &[], &tsv_rows(overlays.as_bytes()), &|_| false);
            assert_eq!(rows.item_name(959), table, "cltdofunc {own:?} ItemCltEffect {effect:?} ItemCastOverlay {item:?}");
        }
        let units = item_plan(&read, 959, 1).unwrap().spawn(&create::fixture::cast([0.0; 3], [0.0, 0.0, 8.0])).unwrap();
        assert_eq!(units.iter().filter(|u| u.program == "fx/stomp_dust.particles").count(), 1, "the handler draws it once");
    }

    #[test]
    fn item_casts_take_a_registered_item_client_effect() {
        let row = |item: &str| Row::from([("cltdofunc".to_string(), "25".to_string()), ("ItemCltEffect".to_string(), item.to_string())]);
        assert_eq!(client_do_func(&row("17"), true), Ok(Some(17)));
        assert_eq!(client_do_func(&row("17"), false), Ok(Some(25)), "ordinary casts ignore ItemCltEffect");
        for none in ["10", "1", ""] {
            assert_eq!(client_do_func(&row(none), true), Ok(Some(25)), "{none:?}: the row's own function");
        }
    }

    #[test]
    fn a_server_event_drops_the_program_missile_at_its_point() {
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let point = [30.0, 0.0, 20.0];
        let units = event_plan(&read, 969, 1, 0).unwrap().expect("function 92").spawn(&create::fixture::cast(point, point)).unwrap();
        assert_eq!(units.iter().map(|u| (u.program.as_str(), u.anchor[0])).collect::<Vec<_>>(), [("fx/burst.particles", 30.0)]);
        assert!(event_plan(&read, 969, 1, 7).unwrap().is_some(), "only a charge skill picks its function by the event");
        assert!(event_plan(&read, 957, 1, 0).unwrap().is_none());
        let far = event_plan(&read, 970, 1, 0).unwrap().unwrap().spawn(&create::fixture::cast([0.0; 3], point)).unwrap();
        assert_eq!(far.iter().map(|u| u.anchor).collect::<Vec<_>>(), [[31.0, 0.0, 21.0]]);
        for (param, ring) in [(0, 0), (1, 64), (2, 64), (3, 64)] {
            let plan = event_plan(&read, 976, 1, param).unwrap();
            let units = plan.map_or_else(Vec::new, |p| p.spawn(&create::fixture::cast([4.0, 0.0, 4.0], point)).unwrap());
            assert_eq!(units.len(), ring, "charges {param}");
            assert!(units.iter().all(|u| u.anchor == [4.0, 0.0, 4.0]), "the ring starts at the caster");
        }
        let packed = super::super::castapi::resolve_pack_plan(&read, 972).expect("the third event's program is packed too");
        assert!(packed.all().iter().any(|p| p.program == "fx/burst.particles"));
    }

    #[test]
    fn a_refused_lob_or_charged_missile_does_not_fly_flat() {
        assert_eq!(resolve(973).unwrap().base.missile, "sparkbolt");
        for skill in [974, 975] {
            assert!(resolve(skill).is_err(), "skill {skill}");
        }
    }

    #[test]
    fn only_missiles_that_a_unit_removes_stop_at_monsters() {
        const TABLE: &str = "Missile\t*ID\tCollideType\tCollideKill\tToHit\tpSrvHitFunc\n\
            killer\t1\t3\t1\t\t\nserver_hit\t2\t3\t\t\t13\nto_hit_only\t5\t3\t\t1\t\nstays\t3\t3\t\t\t29\nwalls_only\t4\t6\t1\t\t\n";
        let files = files();
        let read = |rel: &str| if rel == MISSILES_TXT { Ok(TABLE.as_bytes().to_vec()) } else { files.get(rel).cloned().ok_or(format!("{rel}: missing")) };
        let tables = Tables::read(&read).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(951).unwrap(), id: 951, name: "gen", lvl: 1 };
        let names = ["killer", "server_hit", "to_hit_only", "stays", "walls_only"].map(String::from);
        let found = strikes(&cx, &names);
        assert_eq!(found.keys().map(String::as_str).collect::<Vec<_>>(), ["killer", "server_hit", "to_hit_only"]);
        assert!(found["killer"].removes_on_hit);
        assert!(found["server_hit"].removes_on_hit);
        assert!(!found["to_hit_only"].removes_on_hit, "CollideKill=0 ToHit=1 pierces rather than stopping");
    }

    #[test]
    fn zero_program_carriers_succeed_with_visible_children_and_fail_when_orphan() {
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        for id in [951, 953] {
            let gp = resolve(id).unwrap();
            assert!(gp.base.program.is_empty());
            assert!(gp.has_visible_presentation());
            let units = gp.spawn(&c).unwrap();
            assert_eq!(units.len(), 5, "skill {id}");
            assert!(units.iter().all(|u| u.program == "fx/spark.particles"));
        }
        let hit_gp = resolve(952).unwrap();
        let hit_units = hit_gp.spawn(&c).unwrap();
        assert_eq!(hit_units.len(), 5);
        assert!(hit_units.iter().all(|u| u.program == "fx/spark.particles"));
        for orphan in [954, 955, 960, 961, 962] {
            assert_eq!(resolve(orphan).unwrap_err(), "data/hd/missiles/null.json: no program", "skill {orphan}");
        }
    }

    #[test]
    fn model_missile_resolves_pure_and_fan_without_double_hit_and_arbitrary_lob_resolves() {
        let _mm_lock = super::super::castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));

        let arrow_hit = super::super::castapi::GenericCast::resolve(&read, 956).unwrap();
        let spawned = arrow_hit.spawn(&c).unwrap();
        assert_eq!(spawned.len(), 1, "visible model missile does not double-hit during spawn");
        assert!(spawned[0].model_missile && spawned[0].is_visible());
        let end_hits = arrow_hit.ground_hits(&c, &spawned).unwrap();
        assert_eq!(end_hits.len(), 5);
        assert!(end_hits.iter().all(|u| u.program == "fx/spark.particles"));

        let bare = resolve(963).unwrap();
        assert!(bare.base.model_missile && bare.has_visible_presentation());
        let bare_units = bare.spawn(&c).unwrap();
        assert_eq!(bare_units.len(), 1);
        assert!(bare_units[0].model_missile && bare_units[0].is_visible());

        let fan = resolve(965).unwrap();
        assert!(fan.has_visible_presentation());
        let fan_units = fan.spawn(&c).unwrap();
        assert_eq!(fan_units.len(), 3);
        assert!(fan_units.iter().all(|u| u.model_missile && u.is_visible()));

        let lob = resolve(957).unwrap();
        assert!(lob.create.lob());
        let units = lob.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/spark.particles");
    }

    #[test]
    fn always_explode_carrier_emits_explosion_at_range_end_and_stationary_triggers_ground_hits() {
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let gp = resolve(966).unwrap();
        assert!(gp.has_visible_presentation());
        assert!(gp.plans().iter().any(|p| p.program == "fx/burst.particles"));
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/burst.particles");
        let expected_dist = gp.base.speed_world_per_s * gp.base.range_s();
        assert!((units[0].anchor[2] - expected_dist).abs() < 1e-4, "{:?} vs {expected_dist}", units[0].anchor);
        assert!((units[0].delay_s - (c.release.time + gp.base.range_s())).abs() < 1e-5);
        assert_eq!(resolve(960).unwrap_err(), "data/hd/missiles/null.json: no program");

        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let stationary = super::super::castapi::GenericCast::resolve(&read, 967).unwrap();
        let spawned = stationary.spawn(&c).unwrap();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].motion.speed_at(0.0), 0.0);
        let hits = stationary.ground_hits(&c, &spawned).unwrap();
        assert!(hits.iter().any(|u| u.program == "fx/burst.particles"));
        assert!(hits.iter().any(|u| u.program == "fx/spark.particles"));
    }

    #[test]
    fn generic_srvdofunc_15_with_cltdofunc_19_plans_and_spawns_client_spiral() {
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let gp = resolve(968).unwrap();
        assert!(gp.has_visible_presentation());
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 5);
        assert!(units.iter().all(|u| u.program == "fx/spark.particles"));
    }

    #[test]
    fn client_only_does_not_duplicate_hit_layers_or_collide_overlay_with_missiles() {
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let gp = resolve(958).unwrap();
        assert_eq!(gp.layers.len(), 1);
        let hits = gp.spawn_hit(&Hit { cast: &c, missile: "hitbolt", pos: [0.0, 0.0, 20.0], dir: [0.0, 0.0, 1.0], delay_s: 0.5 }).unwrap();
        assert_eq!(hits.len(), 5);

        let ovl = resolve(959).unwrap();
        assert_eq!(ovl.layers.len(), 1);
        let units = ovl.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/stomp_dust.particles");
    }

    #[test]
    fn accelerating_zero_program_carrier_uses_table_motion_for_terminal_hit() {
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 60.0]);
        let gp = resolve(964).unwrap();
        let units = gp.spawn(&c).unwrap();
        let burst: Vec<&EffectUnit> = units.iter().filter(|u| u.program == "fx/burst.particles").collect();
        assert_eq!(burst.len(), 1);
        let const_dist = gp.base.speed_world_per_s * gp.base.range_s();
        assert!(burst[0].anchor[2] > 10.0 && burst[0].anchor[2] < const_dist - 2.0, "{:?} vs const {const_dist}", burst[0].anchor);
    }

    #[test]
    fn eight_hop_null_misshit_chain_plans_and_emits_terminal_visible_unit() {
        let skills = "skill\t*Id\tsrvmissile\nchain8\t971\tc1\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\tpCltHitFunc\tCltHitSubMissile1\n\
            spark\t1\t\t0\t12\t1\t\t\t\n\
            c1\t11\tnull\t10\t4\t1\t1\t3\tc2\n\
            c2\t12\tnull\t10\t4\t1\t1\t3\tc3\n\
            c3\t13\tnull\t10\t4\t1\t1\t3\tc4\n\
            c4\t14\tnull\t10\t4\t1\t1\t3\tc5\n\
            c5\t15\tnull\t10\t4\t1\t1\t3\tc6\n\
            c6\t16\tnull\t10\t4\t1\t1\t3\tc7\n\
            c7\t17\tnull\t10\t4\t1\t1\t3\tc8\n\
            c8\t18\tnull\t10\t4\t1\t1\t3\tspark\n";
        let vfx = json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/spark.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "spark": "ent_spark",
                    "c1": "null", "c2": "null", "c3": "null", "c4": "null",
                    "c5": "null", "c6": "null", "c7": "null", "c8": "null"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let gp = plan(&read, 971, 1).unwrap();
        assert!(gp.has_visible_presentation());
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/spark.particles");
        let hit_units = gp.spawn_hit_visible(&Hit { cast: &c, missile: "c1", pos: [0.0; 3], dir: [0.0, 0.0, 1.0], delay_s: 0.2 }).unwrap();
        assert_eq!(hit_units.len(), 1);
        assert_eq!(hit_units[0].program, "fx/spark.particles");
    }

    #[test]
    fn diamond_misshit_dag_emits_shared_leaf_once() {
        let skills = "skill\t*Id\tsrvmissile\ndiamond\t972\td_root\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\tpCltHitFunc\tCltHitSubMissile1\tCltHitSubMissile2\n\
            spark\t1\t\t0\t12\t1\t\t\t\t\n\
            d_root\t30\tnull\t10\t4\t1\t1\t19\td_l1\td_r1\n\
            d_l1\t31\tnull\t0\t4\t1\t1\t3\td_mid\t\n\
            d_r1\t32\tnull\t0\t4\t1\t1\t3\td_mid\t\n\
            d_mid\t33\tnull\t0\t4\t1\t1\t19\td_l2\td_r2\n\
            d_l2\t34\tnull\t0\t4\t1\t1\t3\td_leaf\t\n\
            d_r2\t35\tnull\t0\t4\t1\t1\t3\td_leaf\t\n\
            d_leaf\t36\tnull\t0\t4\t1\t1\t3\tspark\t\n";
        let vfx = json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/spark.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({
                    "spark": "ent_spark",
                    "d_root": "null", "d_l1": "null", "d_r1": "null",
                    "d_mid": "null", "d_l2": "null", "d_r2": "null", "d_leaf": "null"
                })
                .to_string()
                .into_bytes(),
            ),
            ("data/hd/missiles/ent_spark.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let gp = plan(&read, 972, 1).unwrap();
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/spark.particles");
        let leaf_hits = gp.spawn_hit_visible(&Hit { cast: &c, missile: "d_leaf", pos: [0.0; 3], dir: [0.0, 0.0, 1.0], delay_s: 0.2 }).unwrap();
        assert_eq!(leaf_hits.len(), 1);
        assert_eq!(leaf_hits[0].program, "fx/spark.particles");
    }

    #[test]
    fn piercing_colliding_missiles_with_contact_fx_are_tracked_without_stopping() {
        const TABLE: &str = "Missile\t*ID\tCollideType\tCollideKill\tpSrvHitFunc\tExplosionMissile\tAlwaysExplode\tpCltHitFunc\tProgOverlay\tHitSound\n\
            killer\t1\t3\t1\t\t\t\t\t\t\n\
            pierce_exp\t2\t3\t0\t\tburst\t0\t\t\t\n\
            pierce_ae\t3\t3\t0\t\tburst\t1\t\t\t\n\
            pierce_hit\t4\t3\t0\t\t\t0\t3\t\t\n\
            pierce_ovl\t5\t3\t0\t\t\t0\t\tstomp_dust\t\n\
            pierce_snd\t6\t3\t0\t\t\t0\t\t\thit_snd\n\
            pierce_bare\t7\t3\t0\t29\t\t0\t\t\t\n\
            walls_exp\t8\t6\t0\t\tburst\t0\t\t\t\n\
            burst\t14\t0\t0\t\t\t0\t\t\t\n";
        let files = files();
        let read = |rel: &str| if rel == MISSILES_TXT { Ok(TABLE.as_bytes().to_vec()) } else { files.get(rel).cloned().ok_or(format!("{rel}: missing")) };
        let tables = Tables::read(&read).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill: tables.skill(951).unwrap(), id: 951, name: "gen", lvl: 1 };
        let names = ["killer", "pierce_exp", "pierce_ae", "pierce_hit", "pierce_ovl", "pierce_snd", "pierce_bare", "walls_exp"].map(String::from);
        let found = strikes(&cx, &names);
        assert!(found["killer"].removes_on_hit);
        for name in ["pierce_exp", "pierce_ae", "pierce_hit", "pierce_ovl", "pierce_snd"] {
            assert!(!found[name].removes_on_hit, "{name} should pierce");
        }
        assert!(found["pierce_exp"].explosion.is_some());
        assert!(found["pierce_ae"].explosion.is_none());
        assert!(!found.contains_key("pierce_bare"));
        assert!(!found.contains_key("walls_exp"));
    }

    #[test]
    fn cltdofunc_72_with_lob_emits_one_lobbed_projectile_and_non_lob_still_runs() {
        let mut files = files();
        let skills = "skill\t*Id\tsrvdofunc\tlob\tsrvmissile\tcltdofunc\tcltmissilea\n\
            lob_72\t977\t0\t1\tsparkbolt\t72\tsparkbolt\n\
            flat_72\t978\t11\t0\t\t72\tsparkbolt\n";
        files.insert(SKILLS_TXT.to_string(), skills.as_bytes().to_vec());
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 28.0]);
        let lob_gp = plan(&read, 977, 1).unwrap();
        assert!(lob_gp.create.lob());
        let lob_units = lob_gp.spawn(&c).unwrap();
        assert_eq!(lob_units.len(), 1, "lob=1 + cltdofunc=72 skips duplicate straight flight");
        assert_eq!(lob_units[0].missile_frames, Some((18.0, 25.0)));

        let flat_gp = plan(&read, 978, 1).unwrap();
        assert!(!flat_gp.create.lob());
        let flat_units = flat_gp.spawn(&c).unwrap();
        assert_eq!(flat_units.len(), 1, "lob=0 keeps cltdofunc=72 active");
        assert_eq!(flat_units[0].missile_frames, Some((20.0, 25.0)));
    }

    #[test]
    fn cltdofunc_19_preserves_distinct_base_when_calc1_zero_and_avoids_double_fire() {
        let mut files = files();
        let skills = "skill\t*Id\tsrvdofunc\tsrvmissile\tcltmissile\tcltdofunc\tcltmissilea\tcalc1\n\
            spray_zero\t979\t11\tsparkbolt\tsparkbolt\t19\tburst\t0\n\
            spray_both\t980\t11\tsparkbolt\tsparkbolt\t19\tburst\t3\n\
            spray_empty_base\t981\t11\t\t\t19\tburst\t3\n\
            spray_same_clt\t982\t11\t\tburst\t19\tburst\t3\n";
        files.insert(SKILLS_TXT.to_string(), skills.as_bytes().to_vec());
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);

        let zero_units = plan(&read, 979, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(zero_units.len(), 1);
        assert_eq!(zero_units[0].program, "fx/spark.particles");

        let both_units = plan(&read, 980, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(both_units.iter().filter(|u| u.program == "fx/spark.particles").count(), 1);
        assert_eq!(both_units.iter().filter(|u| u.program == "fx/burst.particles").count(), 3);

        for id in [981, 982] {
            let units = plan(&read, id, 1).unwrap().spawn(&c).unwrap();
            assert_eq!(units.len(), 3, "skill {id} must not double-fire when calc1 > 0");
            assert!(units.iter().all(|u| u.program == "fx/burst.particles"));
        }
    }

    #[test]
    fn cltdofunc_0_falls_back_to_stationary_cltmissilea_and_keeps_moving_refused() {
        let mut files = files();
        let skills = "skill\t*Id\tsrvdofunc\tTargetCorpse\tsrvmissile\tcltmissile\tcltdofunc\tcltmissilea\n\
            corpse_burst\t983\t58\t1\t\t\t\tburst\n\
            moving_refused\t984\t17\t\t\t\t\tsparkbolt\n";
        files.insert(SKILLS_TXT.to_string(), skills.as_bytes().to_vec());
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let target = [18.0, 0.0, 24.0];
        let c = create::fixture::cast([0.0; 3], target);

        let gp = plan(&read, 983, 1).unwrap();
        let units = gp.spawn(&c).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/burst.particles");
        assert_eq!(units[0].anchor, target);

        let err = plan(&read, 984, 1).unwrap_err();
        assert!(err.contains("srvdofunc 17"), "{err}");
    }

    #[test]
    fn draws_no_missile_traverses_submissiles_for_p_clt_do_func_69() {
        let mut files = files();
        let skills = "skill\t*Id\tcltmissilea\n\
            ce_visible\t985\tce_vis\n\
            ce_hidden\t986\tce_hid\n";
        let missiles = "Missile\t*ID\tCelFile\tpCltDoFunc\tSubMissile1\tCltSubMissile1\n\
            spark\t1\t\t\t\t\n\
            nullbare\t2\tnull\t\t\t\n\
            ce_vis\t3\tnull\t69\tspark\t\n\
            ce_hid\t4\tnull\t69\tnullbare\t\n";
        files.insert(SKILLS_TXT.to_string(), skills.as_bytes().to_vec());
        files.insert(MISSILES_TXT.to_string(), missiles.as_bytes().to_vec());
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        assert_eq!(draws_no_missile(&read, 985), Ok(false));
        assert_eq!(draws_no_missile(&read, 986), Ok(true));
    }

    #[test]
    fn missdo_spawn_along_defaults_to_spawn() {
        let gp = resolve(951).unwrap();
        let (h, l) = gp.motion_of("nulldo").expect("nulldo has pCltDoFunc 19");
        let c = create::fixture::cast([0.0; 3], [0.0, 0.0, 40.0]);
        let launch = Launch { index: 0, anchor: c.origin, dir: c.facing, delay_s: 0.0 };
        let plain = h.spawn(l, &gp, &c, &launch).unwrap();
        let along = h.spawn_along(l, &gp, &c, &launch, Vec::new()).unwrap();
        assert_eq!(along.len(), plain.len());
        assert_eq!(along.iter().map(|u| &u.program).collect::<Vec<_>>(), plain.iter().map(|u| &u.program).collect::<Vec<_>>());
    }
}
