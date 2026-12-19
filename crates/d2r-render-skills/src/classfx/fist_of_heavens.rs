//! Paladin 121 Fist of the Heavens: the installed SrvDo080 target strike and the SrvHit22 holy bolt burst.
//!
//! SOURCE (classic reference D2MOO 2eef3a65, D2Game Skills/SkillPal.cpp `SKILLS_SrvDo080_FistOfTheHeavens` and
//! Missiles/MissMode.cpp 3257-3355 `MISSMODE_SrvHit22_FistOfTheHeavensDelay` with its aura callback):
//! - the cast needs a target unit (`TargetableOnly`, `SearchEnemyNear`); the server creates `srvmissilea`
//!   (`fistoftheheavensdelay`) at the target's position and puts `srvoverlay` (`handofgod`) on the target;
//! - the delay missile has no CelFile and `AlwaysExplode`; at its end SrvHit22 iterates the aura targets within
//!   `HitPar1` (0 -> skill `aurarangecalc`) of the missile and creates one `HitSubMissile1`
//!   (`fistoftheheavensbolt`) from the missile toward each, until `HitPar2` (0 -> skill `calc4`) bolts exist.
//!
//! HOST POLICIES (labelled in the cast receipt):
//! - the selected unit is the live player target nearest to the cast point within its own radius
//!   (the classes `SelectedUnit` rule); no target -> no cast (TargetableOnly);
//! - the burst starts `Range` (10) classic frames after the release (HYPOTHESIS: the delay missile's last frame);
//! - aura target order: nearest first (UNRESOLVED: the room iteration order of `SKILLS_IterateAuraTargets`);
//! - bolt aims are the target positions at the cast; a target at the burst origin gets no drawn bolt
//!   (UNRESOLVED: the direction of a zero-length aim);
//! - bolt contacts use the Holy Bolt rule (undead and demons only, pierce) with the installed client hit
//!   (`CltHitFunc 9` -> `teethexplode`); a contact rolls the bolt row's own magic columns through the generic
//!   dmg table rule; the Holy Bolt synergy, ally healing and the strike's lightning damage are not applied
//!   (gameplay belongs to the ES overhaul);
//! - the delay missile's TravelSound is queued as one lifecycle event of the programless delay unit.
use super::{Read, cast, int, json_of, named_overlay, tsv_rows};
use crate::map_particles::cast::{Creation, MissilePlan, SubPlan, SubRole};
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use crate::map_particles::castapi::state::FollowUnit;
use crate::map_particles::castapi::{CastInput, CastSkill, LifeEvent, Straight, EffectUnit, push_life, unit_sub};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{HD_PER_SUBTILE, with_units};
use d2r_game::missile_collision::MissileRow;
use d2r_game::missile_unit_hit::eval_skill_calc;
use d2r_game::skills::Tsv;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(crate) const ID: u32 = 121;
const NAME: &str = "Fist of the Heavens";
pub(crate) const DELAY: &str = "fistoftheheavensdelay";
pub(crate) const BOLT: &str = "fistoftheheavensbolt";
const OVERLAY: &str = "handofgod";
const IMPACT: &str = "teethexplode";
pub(super) static SKILL: Fist = Fist;
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

struct Source {
    bolt: MissileRow,
    delay_frames: i32,
    radius_formula: String,
    count_formula: String,
    params: [i32; 8],
    overlay_program: String,
    overlay_offset: [f32; 3],
    overlay_s: f32,
}

impl Source {
    fn eval(&self, formula: &str, rank: i32) -> Result<i32, String> {
        eval_skill_calc(formula, &self.params, rank, &|_| None)
    }
    /// SrvHit22: `HitPar1` / `HitPar2` are 0 in the installed row, so the skill formulas apply (at least 1).
    fn radius_count(&self, rank: i32) -> Result<(i32, i32), String> {
        Ok((self.eval(&self.radius_formula, rank)?.max(1), self.eval(&self.count_formula, rank)?.max(1)))
    }
}

fn source() -> Option<Arc<Source>> {
    SOURCE.lock().ok()?.clone()
}

fn field<'a>(r: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    r.get(key).map_or("", |v| v.trim())
}

/// True for the installed bolt row of this skill (the Holy Bolt contact rule, row 234).
pub(crate) fn is_bolt(skill: u32, row: &MissileRow) -> bool {
    skill == ID && row.name == BOLT && row.id == 234 && (row.srv_hit_func, row.srv_dmg_func) == (7, 15)
}

pub(super) fn load(read: Read, skill: &BTreeMap<String, String>, install: bool) -> Result<MissilePlan, String> {
    let build = || {
        if [("skill", NAME), ("charclass", "pal"), ("anim", "SC"), ("srvmissilea", DELAY), ("cltmissilea", DELAY),
            ("srvoverlay", OVERLAY), ("calc4", "ln12"), ("TargetableOnly", "1"), ("SearchEnemyNear", "1")]
            .iter().any(|&(key, value)| field(skill, key) != value)
            || (int(skill, "*Id"), int(skill, "srvdofunc"), int(skill, "cltdofunc")) != (Some(ID as i32), Some(80), Some(36))
        {
            return Err("unsupported Fist of the Heavens skill route".to_owned());
        }
        let radius_formula = field(skill, "aurarangecalc").to_owned();
        if radius_formula.is_empty() {
            return Err("Fist of the Heavens aurarangecalc missing".into());
        }
        let bytes = read(cast::MISSILES_TXT)?;
        let table = Tsv::parse(&bytes);
        let rows = tsv_rows(&bytes);
        let raw = |name: &str| rows.iter().find(|r| field(r, "Missile") == name).ok_or(format!("{name} missile fields missing"));
        let (delay_raw, bolt_raw) = (raw(DELAY)?, raw(BOLT)?);
        let delay = MissileRow::find(&table, DELAY).ok_or("Fist of the Heavens delay missile missing")?;
        let bolt = MissileRow::find(&table, BOLT).ok_or("Fist of the Heavens bolt missile missing")?;
        if (delay.id, delay.srv_do_func, delay.srv_hit_func, delay.vel) != (233, 1, 22, 0)
            || !delay.always_explode || field(delay_raw, "CelFile") != "null"
            || field(delay_raw, "HitSubMissile1") != BOLT || field(delay_raw, "CltHitSubMissile1") != BOLT
            || ["sHitPar1", "sHitPar2"].iter().any(|&k| !matches!(field(delay_raw, k), "" | "0"))
        {
            return Err("unsupported Fist of the Heavens delay missile".into());
        }
        if !is_bolt(ID, &bolt) || bolt.clt_hit_func != 9 || !bolt.last_collide || !bolt.collide_friend
            || [("sHitPar1", "1"), ("sHitPar2", "3"), ("cHitPar1", "1"), ("cHitPar2", "3")].iter().any(|&(k, v)| field(bolt_raw, k) != v)
            || field(bolt_raw, "CltHitSubMissile1") != IMPACT
        {
            return Err("unsupported Fist of the Heavens bolt route".into());
        }
        let delay_frames = int(delay_raw, "Range").filter(|&n| n > 0).ok_or("Fist of the Heavens delay Range missing")?;
        let map = json_of(read, cast::MISSILES_JSON)?;
        let mut plan = cast::missile_unit_plan(read, &map, bolt_raw, ID, NAME, Creation::Single, 0)?;
        let impact = cast::explosion_plan(read, &map, &rows, IMPACT, ID, NAME)?;
        plan.subs.push(SubPlan { role: SubRole::WallHit, plan: impact });
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt")?);
        let overlay = named_overlay(read, OVERLAY, &overlays)?;
        let overlay_s = overlay_clock(read, OVERLAY)?.owner_seconds();
        let mut strike = plan.clone();
        strike.subs.clear();
        strike.missile = String::new();
        strike.entity = OVERLAY.into();
        strike.program = overlay.program.clone();
        strike.offset = overlay.offset;
        strike.vel = 0;
        strike.subtiles_per_frame = 0.;
        strike.speed_world_per_s = 0.;
        strike.accel = 0;
        strike.light = None;
        strike.explosion = None;
        strike.range_frames = overlay_s * CLASSIC_HZ;
        plan.subs.push(unit_sub(strike));
        let source = Source {
            bolt, delay_frames, radius_formula, count_formula: "ln12".into(),
            params: std::array::from_fn(|i| int(skill, &format!("Param{}", i + 1)).unwrap_or(0)),
            overlay_program: overlay.program, overlay_offset: overlay.offset, overlay_s,
        };
        source.radius_count(1)?;
        Ok((plan, Arc::new(source)))
    };
    let result = build();
    if install {
        *SOURCE.lock().map_err(|_| "Fist of the Heavens source lock poisoned")? =
            result.as_ref().ok().map(|(_, source)| source.clone());
    }
    result.map(|(plan, _)| plan)
}

pub(super) struct Fist;

impl CastSkill for Fist {
    fn id(&self) -> u32 {
        ID
    }

    fn sources(&self) -> &'static [&'static str] {
        &["SkillPal.cpp SrvDo080, MissMode.cpp SrvHit22 (D2MOO 2eef3a65)", "installed skill 121, missiles 233 / 234, overlay handofgod"]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(cast::SKILLS_TXT)?);
        let skill = skills.iter().find(|row| int(row, "*Id") == Some(ID as i32)).ok_or("Fist of the Heavens skill row missing")?;
        load(read, skill, false)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some((|| {
            let source = source().ok_or("Fist of the Heavens source unavailable")?;
            let rank = with_units(|reg| reg.damage_tables().map(|t| t.level)).filter(|&r| r > 0).unwrap_or(cast::SKILL_LEVEL);
            let (radius, count) = source.radius_count(rank)?;
            let radius_hd = radius as f32 * HD_PER_SUBTILE;
            let distance = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
            // SearchEnemyNear / TargetableOnly: the selected unit under the cast point.
            let (target, others) = with_units(|reg| {
                let mut near: Vec<_> = reg.units().iter().filter(|u| u.live() && reg.companion_enemy(u)).cloned().collect();
                near.sort_by(|a, b| distance(a.pos, cast.target).total_cmp(&distance(b.pos, cast.target)).then(a.id.cmp(&b.id)));
                let target = near.iter().find(|u| distance(u.pos, cast.target) <= u.radius_hd.max(HD_PER_SUBTILE * 2.)).cloned()?;
                let mut others: Vec<_> = near.into_iter().filter(|u| distance(u.pos, target.pos) <= radius_hd + u.radius_hd).collect();
                others.sort_by(|a, b| distance(a.pos, target.pos).total_cmp(&distance(b.pos, target.pos)).then(a.id.cmp(&b.id)));
                Some((target, others))
            }).ok_or("Fist of the Heavens needs a target unit under the cast point (TargetableOnly)")?;
            let origin = [target.pos[0], cast.origin[1], target.pos[2]];
            let mut units = Vec::new();
            let strike = plan.subs.iter().find(|s| s.role == SubRole::Unit && s.plan.program == source.overlay_program)
                .ok_or("Fist of the Heavens strike program not packed")?;
            units.push(EffectUnit {
                missile: None,
                program: strike.plan.program.clone(), anchor: target.pos, delay_s: cast.release.time.max(0.), life_s: source.overlay_s,
                offset: source.overlay_offset, track: None, missile_frames: None,
                motion: Arc::new(FollowUnit::new(target.id, target.pos, target.facing)), running_for_life: true,
                hide_at_end: false, light: true, label: format!("{NAME} strike"), host_ints: Vec::new(), seed: None,
                policies: vec![format!("SrvDo080 srvoverlay {OVERLAY} on target {} ({:.3} s overlay clock)", target.id, source.overlay_s)],
                model_missile: false,
            });
            let burst_s = source.delay_frames as f32 / CLASSIC_HZ;
            push_life(LifeEvent { skill: ID, missile: DELAY.into(), program: String::new(),
                after_cast_s: cast.release.time.max(0.), life_s: burst_s, world: origin, live_end: false });
            let aims: Vec<[f32; 3]> = others.iter().take(count as usize).filter_map(|u| {
                let (dx, dz) = (u.pos[0] - origin[0], u.pos[2] - origin[2]);
                let l = dx.hypot(dz);
                (l > 1e-3).then(|| [dx / l, 0., dz / l])
            }).collect();
            let contacts = cast.grid.as_ref().map(|g| cast::trace_dirs(g, &source.bolt, origin, &aims));
            let skipped = others.len().min(count as usize) - aims.len();
            for (i, dir) in aims.iter().copied().enumerate() {
                let mut unit = EffectUnit::missile(plan, cast, origin, dir, burst_s);
                unit.life_s = cast::wall_range_s(contacts.as_ref().and_then(|c| c.get(i)), unit.life_s);
                unit.motion = Arc::new(Straight { dir, speed: plan.speed_world_per_s, range_s: unit.life_s });
                unit.running_for_life = unit.life_s < plan.range_s();
                unit.label = format!("{NAME} bolt");
                if i == 0 {
                    unit.policies.push(format!(
                        "SrvHit22: rank {rank}, radius {radius} subtiles ({radius_hd:.0} HD), calc4 {count}; {} aura targets, {} bolts {:.3} s after the release (delay Range {}); {skipped} target(s) at the origin get no drawn bolt (UNRESOLVED); order nearest first (UNRESOLVED)",
                        others.len(), aims.len(), burst_s, source.delay_frames));
                }
                units.push(unit);
            }
            Ok(units)
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the installed Fist of the Heavens tables"]
    fn installed_fist_of_the_heavens_route() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let row = skills.iter().find(|row| int(row, "*Id") == Some(ID as i32)).unwrap();
        let plan = load(&read, row, true).expect("installed Fist of the Heavens plan");
        println!("FoH bolt {} -> {} range {} speed {}", plan.missile, plan.program, plan.range_frames, plan.speed_world_per_s);
        for sub in &plan.subs {
            println!("FoH sub {:?} {} -> {} range {}", sub.role, sub.plan.missile, sub.plan.program, sub.plan.range_frames);
        }
        assert_eq!((plan.missile.as_str(), plan.range_frames), (BOLT, 50.));
        assert!(plan.subs.iter().any(|s| s.plan.program.to_ascii_lowercase().ends_with("handofgod/handofgodmissile.particles")));
        assert!(plan.subs.iter().any(|s| s.plan.missile == IMPACT));
        let source = source().unwrap();
        for (rank, count) in [(1, 6), (20, 25)] {
            assert_eq!(source.radius_count(rank), Ok((20, count)));
        }
        println!("FoH overlay {:.3} s, delay {} frames", source.overlay_s, source.delay_frames);
    }

    /// paladin strike census (root 2026-11-29: beam gone at strike-lands, tangle twice the size and flat).
    /// Per layer of the installed HandofGodMissile program: renderer class and orientation/size properties,
    /// alive counts, and the drawn position centroid and extent per tick at 60 Hz, on the stock map view and
    /// on the optical view (depth column reflected). No assertion; evidence for the wiki.
    #[test]
    #[ignore = "reads the installed HandofGodMissile program"]
    fn fist_of_the_heavens_strike_census() {
        use crate::map_particles::cast::new_instance;
        use crate::map_viewer::FlyCamera;
        use d2r_particles::pvm::{EffectProgram, InstanceConfig, SeedPolicy, SlotRule, capture};
        let game = d2r_assets::gamefiles::require();
        let key = "data/hd/vfx/particles/overlays/common/handofgod/HandofGodMissile.particles";
        let program = Arc::new(EffectProgram::bind(&game.read(key).unwrap()).unwrap());
        let plans = capture::plan(&program).unwrap();
        println!("hog routes {:?} unresolved {:?} host {:?}", program.routes, program.unresolved_functions, program.probe_host_functions);
        for (li, lp) in program.layers.iter().enumerate() {
            let mut props = Vec::new();
            for r in 0..lp.renderers.len() {
                let p = crate::map_particles::native_particles::renderer_properties(&program, li, r as u64).unwrap();
                props.push(format!("r{r} class {} {:?}", lp.renderers[r].class, p.iter().collect::<Vec<_>>()));
            }
            let kicked: Vec<_> = lp.kicked_events.iter().map(|k| (k.channel.clone(), k.elements.len())).collect();
            println!("hog layer {li} id {} renderers {} kicked {:?} externals {:?} defaults {:?} | {}", lp.id, lp.renderers.len(), kicked, lp.event_externals,
                lp.attribute_defaults.iter().map(|(n, w)| (n.clone(), w.iter().map(|x| f32::from_bits(*x)).collect::<Vec<_>>())).collect::<Vec<_>>(), props.join(" ; "));
            for (si, scope) in lp.scopes().iter().enumerate() {
                if scope.has_code {
                    println!("hog fn layer {li} scope {si} ins {} fns {:?} ext {:?}", scope.instructions.len(),
                        scope.functions.iter().map(|f| f.symbol.clone()).collect::<Vec<_>>(),
                        scope.externals.iter().map(|e| (e.slot, e.name.clone())).collect::<Vec<_>>());
                }
            }
            for s in &lp.samplers {
                println!("hog sampler layer {li} {} {:?}", s.name, s.kind);
            }
            for r in &lp.renderers {
                println!("hog inputs layer {li} {:?}", r.inputs.iter().map(|i| (i.semantic, i.name.clone())).collect::<Vec<_>>());
            }
        }
        let camera = FlyCamera { eye: [18., 22., -19.], yaw_deg: -135., pitch_deg: -30. };
        let view = camera.view();
        let mut optical = view;
        for row in optical.chunks_exact_mut(4) {
            row[2] = -row[2];
        }
        println!("hog camera forward {:?}", camera.forward());
        for (label, v) in [("stock", view), ("optical", optical)] {
            let mut inst = new_instance(program.clone(), InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, slot_rule: SlotRule::Native, native_axes: true, ..Default::default() }).unwrap();
            for tick in 0..150u64 {
                inst.set_view(d2r_particles::pvm::runtime::ViewInput { view: v });
                inst.tick_frame(1. / 60.).unwrap();
                if label == "stock" && (tick < 16 || tick % 6 == 0) {
                    for lr in crate::map_particle_lights::light_renderers(&program, &plans).unwrap() {
                        let pool = &inst.pools[lr.layer];
                        for (pi, _) in pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).take(2) {
                            let v = |k: usize| plans[lr.layer].inputs[lr.inputs[k]].slot.map(|sl| pool.ext[pi * pool.ext_count + sl as usize].l.map(f32::from_bits));
                            let (pos, col, pow, rng) = (v(0), v(1), v(2), v(3));
                            let rec = match (pos, col, pow, rng) {
                                (Some(p), Some(c), Some(w), Some(r)) => crate::map_lights::particle_light_record([p[0], p[1], p[2]], [c[0], c[1], c[2]], w[0], r[0], lr.steepness)
                                    .map(|b| b.chunks_exact(4).take(9).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>()),
                                _ => None,
                            };
                            println!("hog light tick {tick} L{} p{pi} pos {pos:?} color {col:?} power {pow:?} range {rng:?} record {rec:?}", lr.layer);
                        }
                    }
                }
                if tick % 3 != 0 && tick > 16 {
                    continue;
                }
                let j: serde_json::Value = serde_json::from_str(&inst.frame_json(&plans, tick, 4096)).unwrap();
                // paladin round 5: per-input ranges of the beam (L8/L9) and tangle (L15/L17) render streams.
                if label == "stock" && (10..=16).contains(&tick) || tick == 24 {
                    for l in j["layers"].as_array().unwrap() {
                        let li = l["index"].as_u64().unwrap_or(99);
                        if ![8u64, 9, 15, 17].contains(&li) {
                            continue;
                        }
                        let mut acc: std::collections::BTreeMap<(u64, String), (Vec<f32>, Vec<f32>, usize)> = Default::default();
                        for p in l["particles"].as_array().into_iter().flatten() {
                            for i in p["inputs"].as_array().into_iter().flatten() {
                                let Some(w) = i["words"].as_array() else { continue };
                                let f: Vec<f32> = w.iter().map(|x| f32::from_bits(x.as_u64().unwrap() as u32)).collect();
                                let key = (i["semantic"].as_u64().unwrap_or(999), i["name"].as_str().unwrap_or("").to_string());
                                let e = acc.entry(key).or_insert_with(|| (vec![f32::MAX; f.len()], vec![f32::MIN; f.len()], 0));
                                for k in 0..f.len().min(e.0.len()) {
                                    e.0[k] = e.0[k].min(f[k]);
                                    e.1[k] = e.1[k].max(f[k]);
                                }
                                e.2 += 1;
                            }
                        }
                        for ((sem, name), (lo, hi, n)) in acc {
                            if name.starts_with("Blend") || name.starts_with("BlendMask") || name.starts_with("AlphaMask") {
                                continue;
                            }
                            println!("hog stream tick {tick} L{li} s{sem} '{name}' n {n} lo {:.3?} hi {:.3?}", &lo[..lo.len().min(4)], &hi[..hi.len().min(4)]);
                        }
                    }
                }
                let mut line = Vec::new();
                for l in j["layers"].as_array().unwrap() {
                    let mut lo = [f32::MAX; 3];
                    let mut hi = [f32::MIN; 3];
                    let mut sum = [0f32; 3];
                    let mut n = 0;
                    let mut sizes = Vec::new();
                    for p in l["particles"].as_array().into_iter().flatten() {
                        for i in p["inputs"].as_array().into_iter().flatten() {
                            let Some(w) = i["words"].as_array() else { continue };
                            let f: Vec<f32> = w.iter().map(|x| f32::from_bits(x.as_u64().unwrap() as u32)).collect();
                            let name = i["name"].as_str().unwrap_or("");
                            if i["semantic"].as_u64() == Some(0) && name.is_empty() && f.len() >= 3 {
                                n += 1;
                                for k in 0..3 {
                                    lo[k] = lo[k].min(f[k]);
                                    hi[k] = hi[k].max(f[k]);
                                    sum[k] += f[k];
                                }
                            } else if sizes.len() < 2 && i["semantic"].as_u64() != Some(0) {
                                sizes.push(format!("s{}{}={:.2?}", i["semantic"], name, &f[..f.len().min(4)]));
                            }
                        }
                    }
                    if n > 0 || l["alive"].as_u64().unwrap_or(0) > 0 {
                        let c: Vec<String> = sum.iter().map(|v| format!("{:.2}", v / n.max(1) as f32)).collect();
                        let e: Vec<String> = (0..3).map(|k| format!("{:.2}", if n > 0 { hi[k] - lo[k] } else { 0. })).collect();
                        line.push(format!("L{} alive {} n {n} c [{}] ext [{}] y {:.2}..{:.2} {}", l["index"], l["alive"], c.join(","), e.join(","), lo[1], hi[1], sizes.join(" ")));
                    }
                }
                println!("hog {label} tick {tick}: {}", line.join(" | "));
            }
        }
    }
}
