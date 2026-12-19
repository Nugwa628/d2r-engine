//! Installed Necromancer curses and their release on the hostile monster registry.
use super::battle_cry::text;
use super::necro_curse::CurseFx;
use super::ring_presentation::{self, CurseMotion, Presentation, Row};
use super::transformed_melee::ManaCost;
use super::{cast, int, sweep_on, tsv_rows, CasterPlan, Read};
use crate::corpse::LivingHandle;
use crate::map_monsters::{collision_ray_trace, MASK_PLAYER_FLYING};
use crate::map_particles::castapi::{collision, curse::CURSE_HIT_RUNNING_S, EffectUnit};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_player_hit::spend_player_mana;
use crate::map_units::{with_units, CurseStats, HeroCurseEvents, MonsterCurse, MonsterCurseKind, Unit, UnitClass, UnitId, UnitRegistry};
use d2r_game::missile_unit_hit::eval_skill_calc;
use d2r_game::path::{cell_of, PathGrid};
use d2r_game::skills::Tsv;
use std::{collections::{BTreeMap, BTreeSet}, sync::{Arc, Mutex}};

pub(super) const ID: u32 = 72;
const STATE_SOUND: &str = "necromancer_weaken";
pub(super) const ATTRACT: u32 = 86;
pub(super) const LIFE_TAP: u32 = 82;

#[derive(Clone, Copy)]
struct Curse {
    id: u32,
    name: &'static str,
    state: &'static str,
    label: &'static str,
    kind: MonsterCurseKind,
    stats: &'static [(&'static str, &'static str)],
}

impl Curse {
    fn dispatch(self) -> (&'static str, &'static str, &'static str) {
        match self.id {
            71 | 77 => ("30", "2", ""),
            81 => ("61", "16514", ""),
            ATTRACT => ("59", "2", "18"),
            _ => ("30", "3", ""),
        }
    }

    fn switches_ai(self) -> bool {
        matches!(self.id, 71 | 77 | 81 | ATTRACT)
    }

    fn uses_stat_receiver(self) -> bool {
        matches!(self.id, 66 | ID | 87 | 91)
    }

    fn state_sound(self) -> Option<&'static str> {
        Some(match self.id {
            66 => "necromancer_amplifydamage",
            71 => "necromancer_dimvision",
            ID => STATE_SOUND,
            76 => "necromancer_ironmaiden",
            77 => "necromancer_taint",
            81 => "necromancer_confuse",
            LIFE_TAP => "necromancer_reversevampire",
            ATTRACT => "necromancer_attract",
            87 => "necromancer_decrepify",
            _ => return None,
        })
    }
}

fn curse(id: u32) -> Option<Curse> {
    use MonsterCurseKind::*;
    let (name, state, label, kind, stats): (_, _, _, _, &[_]) = match id {
        66 => ("Amplify Damage", "amplifydamage", "amplify damage", AmplifyDamage, &[("damageresist", "-par5")]),
        71 => ("Dim Vision", "dimvision", "dim vision", DimVision, &[]),
        72 => ("Weaken", "weaken", "weaken", Weaken, &[("damagepercent", "ln56")]),
        76 => ("Iron Maiden", "ironmaiden", "iron maiden", IronMaiden, &[]),
        77 => ("Terror", "terror", "terror", Terror, &[]),
        81 => ("Confuse", "confuse", "confuse", Confuse, &[]),
        LIFE_TAP => ("Life Tap", "lifetap", "life tap", LifeTap, &[]),
        ATTRACT => ("Attract", "attract", "attract", Attract, &[]),
        87 => ("Decrepify", "decrepify", "decrepify", Decrepify, &[
            ("velocitypercent", "par5"), ("damagepercent", "par5"), ("damageresist", "par5"), ("attackrate", "par5"),
        ]),
        91 => ("Lower Resist", "lowerresist", "lower resist", LowerResist, &[
            ("fireresist", "-dm56"), ("lightresist", "-dm56"), ("coldresist", "-dm56"), ("poisonresist", "-dm56"),
        ]),
        _ => return None,
    };
    Some(Curse { id, name, state, label, kind, stats })
}

pub(super) fn contains(id: u32) -> bool {
    curse(id).is_some()
}

struct Source {
    curse: Curse,
    params: [i32; 8],
    mana: ManaCost,
    eligible: BTreeSet<String>,
    ai_divisor: i32,
    target: CasterPlan,
    application: Option<CasterPlan>,
    state_sound: Option<&'static str>,
    client: Option<Arc<CurseFx>>,
}

#[derive(Clone, Copy)]
struct Effects {
    radius: i32,
    ticks: i32,
    damage_pct: i32,
    stats: CurseStats,
    events: HeroCurseEvents,
}

static SOURCE: Mutex<BTreeMap<u32, Arc<Source>>> = Mutex::new(BTreeMap::new());
static SESSION: Mutex<Session> = Mutex::new(Session { pending: None, watch: BTreeMap::new() });

struct Session {
    pending: Option<Pending>,
    watch: BTreeMap<UnitId, (Curse, u64)>,
}

struct Pending {
    skill: u32,
    due: u64,
    at: [i32; 2],
    world: [f32; 3],
    victim: Option<LivingHandle>,
    clip: String,
}

fn state_sound(read: Read, name: &str) -> bool {
    let Ok(bytes) = read("data/global/excel/sounds.txt") else { return false };
    let table = Tsv::parse(&bytes);
    let find = |name| table.rows.iter().find(|row| table.get(row, "Sound") == name);
    let Some(row) = find(name) else { return false };
    let redirect = table.get(row, "Redirect");
    let Some(hd) = find(redirect) else { return false };
    redirect.strip_suffix("_hd") == Some(name)
        && [("Loop", "0"), ("Tracking", "1"), ("Delay", "0"), ("Compound", "4")]
            .into_iter().all(|(col, expected)| table.get(hd, col) == expected)
}

fn normal_ai_divisor(read: Read) -> Result<i32, String> {
    let rows = tsv_rows(&read("data/global/excel/difficultylevels.txt")?);
    rows.iter().find(|row| text(row, "Name") == "Normal")
        .and_then(|row| int(row, "AiCurseDivisor")).filter(|divisor| *divisor > 0)
        .ok_or("installed Normal AiCurseDivisor unavailable".into())
}

impl Source {
    fn read(read: Read, skill: &Row, state: &Row, target: CasterPlan,
        application: Option<CasterPlan>) -> Result<Self, String>
    {
        let id = int(skill, "*Id").and_then(|id| u32::try_from(id).ok()).ok_or("curse ID missing")?;
        let curse = curse(id).ok_or("unsupported hero curse")?;
        let (server, filter, start) = curse.dispatch();
        let fields = [
            ("skill", curse.name), ("charclass", "nec"), ("anim", "SC"), ("srvdofunc", server),
            ("aurafilter", filter), ("auratargetstate", curse.state), ("aurarangecalc", "ln12"),
            ("auralencalc", "ln34"),
            ("LineOfSight", "4"), ("stsound", "necromancer_curse_cast"),
        ];
        let event_fields: &[(&str, &str)] = match id {
            76 => &[("auraevent1", "domeleedamage"), ("auraeventfunc1", "4"), ("auraevent2", ""),
                ("calc1", "ln56"), ("calc2", "ln56/4"), ("calc3", "ln56/4")],
            LIFE_TAP => &[("auraevent1", "damagedinmelee"), ("auraeventfunc1", "5"),
                ("auraevent2", "damagedbymissile"), ("auraeventfunc2", "5"), ("calc1", "ln56"), ("prgoverlay", "steallife")],
            _ => &[("auraevent1", ""), ("auraevent2", "")],
        };
        let stats_match = (0..6).all(|i| {
            let (stat, formula) = curse.stats.get(i).copied().unwrap_or(("", ""));
            text(skill, &format!("aurastat{}", i + 1)) == stat
                && text(skill, &format!("aurastatcalc{}", i + 1)) == formula
        });
        if fields.into_iter().any(|(col, expected)| text(skill, col) != expected)
            || event_fields.iter().any(|&(col, expected)| text(skill, col) != expected)
            || !stats_match
            || !matches!((start, text(skill, "srvstfunc")), ("", "" | "0") | ("18", "18"))
            || ["stsounddelay", "stsuccessonly"].into_iter()
                .any(|field| !matches!(text(skill, field), "" | "0"))
            || ["srvmissile", "srvmissilea", "srvmissileb", "srvmissilec",
                "stsoundclass"]
                .into_iter().any(|field| !text(skill, field).is_empty())
            || text(state, "state") != curse.state || int(state, "*ID").is_none()
            || text(state, "curse") != "1"
            || text(state, "overlay1") != target.overlay
            || application.as_ref().is_some_and(|layer| text(state, "castoverlay") != layer.overlay)
        {
            return Err(format!("{} differs from the installed hero curse", curse.name));
        }
        let params = std::array::from_fn(|i| int(skill, &format!("Param{}", i + 1)).unwrap_or(0));
        let sizes = tsv_rows(&read("data/global/excel/monstats2.txt")?);
        // CanApplyCurseToTarget requires Walk. ApplyStateEffect then requires isAtt and excludes NPCs.
        let attackable: BTreeSet<_> = sizes.iter()
            .filter(|row| text(row, "mWL") == "1" && text(row, "isAtt") == "1")
            .map(|row| text(row, "Id")).collect();
        let monsters = tsv_rows(&read("data/global/excel/monstats.txt")?);
        let eligible = monsters.iter().filter(|row| {
            matches!(text(row, "Align"), "" | "0") && !text(row, "Id").is_empty()
                && matches!(text(row, "npc"), "" | "0") && attackable.contains(text(row, "MonStatsEx"))
        }).map(|row| text(row, "Id").to_owned()).collect();
        let mut mana = skill.clone();
        if text(skill, "lvlmana").is_empty() {
            mana.insert("lvlmana".into(), "0".into());
        }
        let source = Self {
            curse, params, eligible, mana: ManaCost::parse(&mana)?, target, application,
            ai_divisor: if curse.switches_ai() { normal_ai_divisor(read)? } else { 1 },
            state_sound: curse.state_sound().filter(|&sound| text(state, "onsound") == sound && state_sound(read, sound)),
            client: None,
        };
        source.effects(1).ok_or("invalid hero curse source formulas")?;
        Ok(source)
    }

    fn effects(&self, rank: i32) -> Option<Effects> {
        let eval = |formula| eval_skill_calc(formula, &self.params, rank, &|_| None).ok();
        let (radius, ticks) = (eval("ln12")?, eval("ln34")? / self.ai_divisor);
        let mut effects = Effects { radius, ticks, damage_pct: 0, stats: CurseStats::default(), events: HeroCurseEvents::default() };
        match self.curse.id {
            76 => effects.events.reflect_pct = [eval("ln56")?, eval("ln56/4")?, eval("ln56/4")?],
            LIFE_TAP => effects.events.life_tap_pct = eval("ln56")?,
            _ => {}
        }
        for &(name, formula) in self.curse.stats {
            let value = if formula == "-dm56" {
                -super::transformed_melee::diminishing_stat(rank, [self.params[4], self.params[5]])
            } else {
                eval(formula)?
            };
            match name {
                "damagepercent" => effects.damage_pct = value,
                "velocitypercent" => effects.stats.velocity_pct = value,
                "attackrate" => effects.stats.attack_rate_pct = value,
                "damageresist" => effects.stats.resist_delta[0] = value,
                "fireresist" => effects.stats.resist_delta[2] = value,
                "lightresist" => effects.stats.resist_delta[3] = value,
                "coldresist" => effects.stats.resist_delta[4] = value,
                "poisonresist" => effects.stats.resist_delta[5] = value,
                _ => return None,
            }
        }
        (rank > 0 && radius > 0 && ticks > 0).then_some(effects)
    }

    fn can_affect(&self, unit: &Unit) -> bool {
        unit.targetable() && unit.class == UnitClass::Normal && self.eligible.contains(&unit.monstats)
    }
}

pub(super) fn load(read: Read, skill: &Row, states: &[Row], plan: &super::target_state::TargetStatePlan,
    client: Option<Arc<CurseFx>>, install: bool) -> Result<(), String>
{
    let id = int(skill, "*Id").and_then(|id| u32::try_from(id).ok()).ok_or("curse ID missing")?;
    let curse = curse(id).ok_or("unsupported stat curse")?;
    let state = states.iter().find(|row| text(row, "state") == curse.state).ok_or("curse state missing")?;
    let (target, application) = plan.layers();
    let result = Source::read(read, skill, state, target.clone(), application.cloned()).map(|mut source| {
        source.client = client;
        source
    });
    if install {
        let mut current = SOURCE.lock().map_err(|_| "stat curse source lock poisoned")?;
        current.remove(&id);
        current.insert(id, Arc::new(result?));
    } else {
        result?;
    }
    Ok(())
}

fn source(id: u32) -> Option<Arc<Source>> {
    SOURCE.lock().ok()?.get(&id).cloned()
}

pub(super) fn ready(id: u32) -> bool {
    source(id).is_some()
}

fn cell(world: [f32; 3]) -> Option<[i32; 2]> {
    world.into_iter().all(f32::is_finite).then(|| cell_of([world[0], world[2]]))
}

fn cast_point_clear(grid: &(impl PathGrid + ?Sized), from: [i32; 2], at: [i32; 2]) -> bool {
    // D2Common_11026 starts the ray at the aim cell and ends it at the caster.
    !collision_ray_trace(grid, at, from, MASK_PLAYER_FLYING)
}

pub(super) fn can_start(id: u32, origin: [f32; 3], target: [f32; 3]) -> Result<(), &'static str> {
    source(id).ok_or("installed curse source unavailable")?;
    let from = cell(origin).ok_or("invalid caster position")?;
    let at = cell(target).ok_or("invalid curse aim")?;
    let grid = collision().ok_or("curse sight requires the collision grid")?;
    if !cast_point_clear(grid.as_ref(), from, at) {
        return Err("curse cast-point line blocked");
    }
    Ok(())
}

fn attract_position(
    registry: &UnitRegistry,
    victim: LivingHandle,
) -> Option<[f32; 3]> {
    let unit = crate::corpse::resolve_living(registry, victim)?;
    registry.can_apply_hero_curse(unit.id, MonsterCurseKind::Attract).then_some(unit.pos)
}

pub(super) fn aim_attract(origin: [f32; 3], victim: LivingHandle) -> Result<[f32; 3], &'static str> {
    let at = with_units(|registry| attract_position(registry, victim))
        .ok_or("Attract requires a living eligible hostile under the cursor")?;
    can_start(ATTRACT, origin, at)?;
    Ok(at)
}

fn frame() -> u64 {
    (cast::clock(0.) * f64::from(CLASSIC_HZ) + 1e-6).floor().max(0.) as u64
}

pub(super) fn begin(id: u32, clip: &str, seconds: f32, origin: [f32; 3], target: [f32; 3], victim: Option<LivingHandle>) {
    let Some(source) = source(id) else { return };
    let curse = source.curse;
    let Some(at) = cell(target) else { return };
    let release = super::timelines(id).and_then(|table| cast::clip_release(&table, clip).ok());
    let Some(release) = release.filter(|release| (0.0..=seconds).contains(&release.time)) else {
        println!("906 classes {} gameplay WITHHELD (no installed action marker for {clip})", curse.name);
        return;
    };
    let now = frame();
    let due = now + (release.time * CLASSIC_HZ - 1e-5).ceil() as u64;
    if let Ok(mut session) = SESSION.lock() {
        session.pending = Some(Pending { skill: id, due, at, world: target, victim, clip: clip.into() });
    }
    if let Some(client) = &source.client {
        ring_presentation::enqueue(Presentation {
            skill: id, name: curse.name, missile: None, event: "curse cast missile", clock: now,
            target: None, units: vec![client.start(origin, target)],
        });
    }
    if sweep_on() {
        println!("906 classes {} action {}", curse.label, serde_json::json!({
            "due": due, "clip": clip, "seconds": release.time, "center": at,
        }));
    }
}

fn within_radius(center: [i32; 2], at: [i32; 2], radius: i32) -> bool {
    let [x, z] = std::array::from_fn(|i| i64::from(at[i]) - i64::from(center[i]));
    let radius = i64::from(radius);
    x.abs() <= radius && z.abs() <= radius && x * x + z * z <= radius * radius
}

fn launch(mut pending: Pending, origin: [f32; 3], now: u64, session: &mut Session) -> Result<(), &'static str> {
    let source = source(pending.skill).ok_or("installed stat curse source unavailable")?;
    let curse = source.curse;
    if curse.id == ATTRACT {
        let victim = pending.victim.ok_or("Attract has no selected life")?;
        pending.world = aim_attract(origin, victim)?;
        pending.at = cell(pending.world).ok_or("invalid Attract target position")?;
    }
    let rank = with_units(|registry| registry.damage_tables().map(|table| table.level))
        .ok_or("skill rank unavailable")?;
    let effects = source.effects(rank).ok_or("skill rank invalid")?;
    let cost = source.mana.cost256(rank);
    let (before, after, spent) = spend_player_mana(cost).ok_or("active player mana unavailable")?;
    if !spent {
        if sweep_on() {
            println!("906 classes {} mana refused {}", curse.label, serde_json::json!({
                "now": now, "before256": before.current256, "after256": after.current256, "cost256": cost,
            }));
        }
        return Err("insufficient mana");
    }
    let admitted = with_units(|registry| {
        let tick = registry.frame;
        let state = MonsterCurse { kind: curse.kind, rank, began: tick, expire: tick + effects.ticks as u64,
            armor_pct: 0, damage_pct: effects.damage_pct };
        if let Some(victim) = pending.victim {
            let Some(target) = crate::corpse::resolve_living(registry, victim) else { return 0 };
            let (position, facing) = (target.pos, target.facing);
            let neighbors: Vec<_> = registry.units().iter().filter(|unit| {
                unit.id != victim.id && unit.targetable()
                    && cell(unit.pos).is_some_and(|at| within_radius(pending.at, at, effects.radius))
            }).map(|unit| unit.id).collect();
            let Some(fresh) = registry.apply_attract(victim.id, state, &neighbors) else { return 0 };
            if fresh {
                present(&source, victim.id, position, facing, state, now);
            }
            if sweep_on() {
                session.watch.insert(victim.id, (curse, state.expire));
                println!("906 classes attract release {}", serde_json::json!({
                    "cast_tick": now, "unit": victim.id, "life": victim.life_generation,
                    "radius_subtiles": effects.radius, "registry_tick": tick,
                    "expiry": state.expire, "neighbor_candidates": neighbors.len(), "fresh": fresh,
                }));
            }
            return 1;
        }
        let targets: Vec<_> = registry.units().iter().filter(|unit| {
            (if curse.uses_stat_receiver() {
                source.can_affect(unit) && !registry.kind(unit.kind).boss
            } else {
                registry.can_apply_hero_curse(unit.id, curse.kind)
            })
                && cell(unit.pos).is_some_and(|at| within_radius(pending.at, at, effects.radius))
        }).map(|unit| (unit.id, unit.pos, unit.facing, unit.hp256)).collect();
        let mut admitted = 0;
        for (id, position, facing, hp) in targets {
            let applied = if curse.uses_stat_receiver() {
                registry.apply_monster_curse_stats(id, state, effects.stats)
            } else {
                registry.apply_hero_curse(id, state, effects.events)
            };
            let Some(fresh) = applied else { continue };
            admitted += 1;
            if fresh {
                present(&source, id, position, facing, state, now);
            }
            if sweep_on() {
                session.watch.insert(id, (curse, state.expire));
                println!("906 classes {} hit {}", curse.label, serde_json::json!({
                    "cast_tick": now, "unit": id, "rank": rank, "fresh": fresh, "registry_tick": tick, "expire": state.expire,
                    "damage_pct": registry.monster_curse_damage_pct(id), "before256": hp,
                    "after256": registry.unit(id).map(|unit| unit.hp256),
                    "effective_resist": registry.unit(id).map(|unit| registry.effective_resist(unit)),
                }));
            }
        }
        if sweep_on() {
            println!("906 classes {} release {}", curse.label, serde_json::json!({
                "cast_tick": now, "center": pending.at, "radius_subtiles": effects.radius, "duration": effects.ticks,
                "rank": rank, "mana_before256": before.current256, "mana_after256": after.current256, "mana_cost256": cost,
                "targets": admitted,
            }));
        }
        admitted
    });
    if (curse.id != ATTRACT || admitted > 0) && let Some(client) = &source.client {
        match client.drops(rank, pending.world, 0.) {
            Ok(units) => ring_presentation::enqueue(Presentation {
                skill: curse.id, name: curse.name, missile: None, event: "curse area", clock: now,
                target: pending.victim.map(|victim| victim.id), units,
            }),
            Err(reason) => println!("906 classes {} area WITHHELD ({reason})", curse.name),
        }
    }
    Ok(())
}

fn present(source: &Source, id: UnitId, at: [f32; 3], facing: f32, state: MonsterCurse, now: u64) {
    let curse = source.curse;
    if let Some(sound) = source.state_sound {
        ring_presentation::queue_state_sound((curse.id, id, at, sound));
    }
    let motion = Arc::new(CurseMotion::new(id, at, facing, state));
    let build = |layer: &CasterPlan, life_s, running: bool, label: &str| EffectUnit {
        missile: None,
        program: layer.program.clone(), anchor: at, delay_s: 0., life_s, offset: layer.offset,
        track: None, missile_frames: None,
        motion: if running { motion.clone() } else { Arc::new(crate::map_particles::castapi::state::FollowUnit::new(id, at, facing)) },
        running_for_life: true, hide_at_end: layer.hard_kill_on_destroy, light: false,
        label: format!("{} {label} on {id}", curse.name), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
    };
    let mut units = vec![build(&source.target, (state.expire - state.began) as f32 / CLASSIC_HZ, true, "state")];
    if let Some(application) = &source.application {
        units.push(build(application, CURSE_HIT_RUNNING_S, false, "application"));
    }
    ring_presentation::enqueue(Presentation {
        skill: curse.id, name: curse.name, missile: None, event: curse.label, clock: now, target: Some(id), units,
    });
}

pub(super) fn cancel() {
    if let Ok(mut session) = SESSION.lock() {
        session.pending = None;
    }
}

pub(super) fn tick(caster: Option<[f32; 3]>, action: Option<&str>) {
    let Ok(mut session) = SESSION.lock() else { return };
    let Some(origin) = caster else {
        session.pending = None;
        return;
    };
    if session.pending.as_ref().is_some_and(|pending| {
        curse(pending.skill).is_some_and(|curse| !curse.uses_stat_receiver())
            && action != Some(pending.clip.as_str())
    }) {
        session.pending = None;
    }
    let now = frame();
    if let Some(pending) = session.pending.take_if(|pending| pending.due <= now) {
        let skill = pending.skill;
        if let Err(reason) = launch(pending, origin, now, &mut session) {
            println!("906 classes skill {skill} curse gameplay WITHHELD ({reason})");
        }
    }
    if !session.watch.is_empty() {
        with_units(|registry| session.watch.retain(|&unit, (curse, due)| {
            if registry.monster_curse(unit).is_some_and(|state| state.kind == curse.kind) {
                return true;
            }
            println!("906 classes {} state end {}", curse.label, serde_json::json!({
                "unit": unit, "registry_tick": registry.frame, "due": due,
                "alive": registry.unit(unit).is_some_and(Unit::live),
                "damage_pct": registry.monster_curse_damage_pct(unit),
            }));
            false
        }));
    }
}

pub(super) fn clear() {
    if let Ok(mut session) = SESSION.lock() {
        session.pending = None;
        session.watch.clear();
    }
    with_units(|registry| {
        for id in super::necro_curse::IDS {
            if let Some(curse) = curse(id) {
                registry.clear_monster_curse(curse.kind);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_game::path::mask;

    #[test]
    fn installed_weaken_has_source_stats_timing_and_layers() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let states = tsv_rows(&read("data/global/excel/states.txt").unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        let skill = skills.iter().find(|row| int(row, "*Id") == Some(ID as i32)).unwrap();
        let row = states.iter().find(|row| text(row, "state") == "weaken").unwrap();
        let target = super::super::named_overlay(&read, text(row, "overlay1"), &overlays).unwrap();
        let application = super::super::named_overlay(&read, text(row, "castoverlay"), &overlays).unwrap();
        let source = Source::read(&read, skill, row, target, Some(application)).unwrap();
        let terms = |rank| source.effects(rank).map(|effects| (effects.radius, effects.ticks, effects.damage_pct));
        assert_eq!(terms(1), Some((9, 350, -33)));
        assert_eq!(terms(20), Some((28, 1490, -52)));
        assert_eq!(terms(0), None);
        assert_eq!(source.mana.cost256(20), 4 << 8);
        assert!(source.eligible.contains("hellbovine"));
        assert!(!source.eligible.contains("akara"));
        assert!(source.target.program.ends_with("/fx_curse_weaken.particles"));
        assert!(source.application.as_ref().unwrap().program.ends_with("/vfx_curse_hit.particles"));
        assert_eq!(source.state_sound, Some(STATE_SOUND));
        let timelines = super::super::json_of(&read,
            "data/hd/character/player/necromancer/animation/combined.timelines").unwrap();
        assert!((cast::clip_release(&timelines, "hth_cast").unwrap().time - 0.3).abs() < 1e-6);
    }

    #[test]
    fn installed_stat_curses_use_their_rank_and_resistance_channels() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let states = tsv_rows(&read("data/global/excel/states.txt").unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        for (id, radius, ticks, damage_pct, speed, resist) in [
            (66, 6, 425, 0, 0, [-100, 0, 0, 0, 0, 0]),
            (87, 6, 145, -50, -50, [-50, 0, 0, 0, 0, 0]),
            (91, 10, 650, 0, 0, [0, 0, -44, -44, -44, -44]),
        ] {
            let spec = curse(id).unwrap();
            let skill = skills.iter().find(|row| int(row, "*Id") == Some(id as i32)).unwrap();
            let state = states.iter().find(|row| text(row, "state") == spec.state).unwrap();
            let target = super::super::named_overlay(&read, text(state, "overlay1"), &overlays).unwrap();
            let source = Source::read(&read, skill, state, target, None).unwrap();
            let effects = source.effects(4).unwrap();
            assert_eq!((effects.radius, effects.ticks, effects.damage_pct), (radius, ticks, damage_pct));
            assert_eq!((effects.stats.velocity_pct, effects.stats.attack_rate_pct), (speed, speed));
            assert_eq!(effects.stats.resist_delta, resist);
        }
    }

    #[test]
    fn installed_ai_and_event_curses_use_acting_rank_and_original_events() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let states = tsv_rows(&read("data/global/excel/states.txt").unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        assert_eq!(normal_ai_divisor(&read), Ok(1));
        for (id, base, rank_four, mana, reflect, heal) in [
            (71, (4, 175), (7, 325), 9, [0; 3], 0),
            (76, (7, 300), (7, 480), 5, [275, 68, 68], 0),
            (77, (4, 200), (4, 275), 7, [0; 3], 0),
            (81, (6, 250), (9, 400), 13, [0; 3], 0),
            (82, (4, 400), (7, 580), 9, [0; 3], 50),
            (86, (9, 300), (9, 570), 17, [0; 3], 0),
        ] {
            let rule = curse(id).unwrap();
            let skill = skills.iter().find(|row| int(row, "*Id") == Some(id as i32)).unwrap();
            let state = states.iter().find(|row| text(row, "state") == rule.state).unwrap();
            let target = super::super::named_overlay(&read, text(state, "overlay1"), &overlays).unwrap();
            let application = super::super::named_overlay(&read, text(state, "castoverlay"), &overlays).unwrap();
            let source = Source::read(&read, skill, state, target, Some(application))
                .unwrap_or_else(|error| panic!("{}: {error}", rule.name));
            let first = source.effects(1).unwrap();
            let fourth = source.effects(4).unwrap();
            assert_eq!((first.radius, first.ticks), base);
            assert_eq!((fourth.radius, fourth.ticks), rank_four);
            assert_eq!((fourth.events.reflect_pct, fourth.events.life_tap_pct), (reflect, heal));
            assert_eq!(source.mana.cost256(4), mana << 8);
            assert_eq!(source.state_sound, rule.state_sound());
            if id == LIFE_TAP {
                let layer = super::super::life_tap::load(&read, skill, &overlays, false).unwrap();
                assert_eq!(layer.plan.entity, "data/hd/overlays/common/steallife.json");
                assert_eq!(layer.plan.range_frames, 13.);
                assert!(layer.plan.program.ends_with("/vfx_steallife.particles"));
            }
        }
    }

    #[test]
    fn ground_center_uses_circular_subtile_distance_and_cast_point_sight() {
        struct Grid(u16);
        impl PathGrid for Grid {
            fn mask(&self, cell: [i32; 2]) -> u16 {
                if cell == [4, 2] { self.0 } else { 0 }
            }
        }
        assert!(within_radius([24, 18], [24, 46], 28));
        assert!(!within_radius([24, 18], [25, 46], 28));
        assert!(within_radius([24, 18], [33, 18], 9));
        assert!(!within_radius([24, 18], [33, 19], 9));
        assert!(!cast_point_clear(&Grid(mask::DOOR), [1, 2], [7, 2]));
        assert!(!cast_point_clear(&Grid(mask::MISSILE_BARRIER), [1, 2], [7, 2]));
        assert!(cast_point_clear(&Grid(mask::MONSTER), [1, 2], [7, 2]));
        assert!(cast_point_clear(&Grid(mask::WALL), [1, 2], [7, 2]));
    }

    #[test]
    fn attract_keeps_the_selected_life_and_uses_its_release_position() {
        use crate::map_units::UnitKind;

        let mut registry = UnitRegistry::new();
        let mut kind = UnitKind::hell_bovine();
        kind.corpse.hostile = true;
        kind.corpse.switch_ai = true;
        let kind_index = registry.add_kind(kind.clone());
        let id = registry.spawn(kind_index, [4., 0., 3.], 0.);
        let other = registry.spawn(kind_index, [5., 0., 3.], 0.);
        let victim = LivingHandle { id, life_generation: registry.unit(id).unwrap().life_generation };
        assert_eq!(attract_position(&registry, victim), Some([4., 0., 3.]));
        registry.unit_mut(id).unwrap().pos = [8., 0., 9.];
        assert_eq!(attract_position(&registry, victim), Some([8., 0., 9.]));
        assert!(registry.remove(id));
        assert!(registry.unit(other).unwrap().live());
        assert_eq!(attract_position(&registry, victim), None);

        let mut new_scene = UnitRegistry::new();
        let kind_index = new_scene.add_kind(kind);
        assert_eq!(new_scene.spawn(kind_index, [4., 0., 3.], 0.), id);
        assert_eq!(attract_position(&new_scene, victim), None);
    }
}
