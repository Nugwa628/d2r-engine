pub use d2r_render_scene::runcast::*;
#[cfg(test)]
use d2r_animation::Pose;
use std::sync::Mutex;

/// The run + cast rule. Ok(()) = run + cast; Err(reason) = the cast is made from standing (it ends the run
/// and the walk destination, path_c, and movement is held while the clip plays).
pub fn decide(p: &Press) -> std::result::Result<(), String> {
    if !enabled() {
        return Err("D2R_RUNCAST=0".into());
    }
    if !p.running {
        return Err("not running".into());
    }
    let retail = crate::skill_identity::retail(p.skill);
    if retail && p.skill == DIABFIRE {
        return Err("DiabFire is always cast from standing".into());
    }
    if p.source == CastSource::Unsupported {
        return Err("no run + cast form for this actor and action".into());
    }
    if retail && p.skill == TELEPORT {
        return Err("Teleport moves the caster at the release (AUTHORED exclusion)".into());
    }
    let Some(clip) = p.plain_clip else {
        return Err("a step sequence (no established run form)".into());
    };
    if p.source == CastSource::Sorceress && pair_kind_in(&class_pairs(), p.run_clip, clip).is_none() {
        return Err(format!("{} + {clip} is not a run + cast pair", p.run_clip));
    }
    Ok(())
}

/// Avatar hook (`Avatars::cast`, after the busy refusal): whether this press is a run + cast. A press
/// while running prints its decision once per skill, cast clip and run clip (so every weapon class's pair shows).
pub fn decide_actor(mode: &str, skill: u32, plain_clip: Option<&str>, actor: &crate::map_actor::PlayerActor) -> bool {
    // The actor's own run clip: weaponcast `set_locomotion_clips` keeps it per weapon class.
    if !actor.running() {
        return false;
    }
    let set = actor.set();
    let source = if set.entity == crate::map_actor::SORCERESS_ENTITY {
        CastSource::Sorceress
    } else if set.entity.starts_with("data/hd/character/player/") && mode == "SC" && plain_clip.is_some_and(|clip| actor.class_run_cast(clip)) {
        CastSource::HeroCast
    } else {
        CastSource::Unsupported
    };
    let press = Press { source, skill, plain_clip, run_clip: actor.clips().1, running: true };
    let r = decide(&press).and_then(|()| {
        let clip = plain_clip.ok_or("missing cast clip")?;
        if set.duration(clip).is_err() || set.duration(press.run_clip).is_err() {
            return Err("active actor has no loaded run and cast clip pair".into());
        }
        spine_root(set.skeleton()).ok_or("active rig has no installed first spine joint")?;
        Ok(())
    });
    static SAID: Mutex<Vec<(u32, bool, String)>> = Mutex::new(Vec::new());
    if let Ok(mut g) = SAID.lock() {
        let key = (skill, r.is_ok(), format!("{} {} {}", set.entity, plain_clip.unwrap_or("?"), press.run_clip));
        if !g.contains(&key) {
            g.push(key);
            if r.is_ok() && g.iter().filter(|(_, ok, _)| *ok).count() == 1 {
                println!("{}", policy_line());
            }
            match &r {
                Ok(()) => println!(
                    "906 runcast skill {skill}: run + cast ({} over {}, {:?})",
                    plain_clip.unwrap_or("?"),
                    press.run_clip,
                    if source == CastSource::Sorceress && approved_pair(press.run_clip, plain_clip.unwrap_or("")) { PairKind::Approved } else { PairKind::SameRule }
                ),
                Err(e) => println!("906 runcast skill {skill}: cast from standing while running ({e}); the run ends (path_c)"),
            }
        }
    }
    r.is_ok()
}

/// The pair of every weapon class through `clip` (state names "Run" / "Cast"). An approved class whose
/// clips are not resolvable (weaponcast off or not loaded yet) keeps its approved pair.
pub fn class_pairs_with(clip: impl Fn(crate::weaponcast::WeaponClass, &str) -> Option<String>) -> Vec<ClassPair> {
    crate::weaponcast::WeaponClass::ALL
        .iter()
        .map(|&c| {
            let t = c.token();
            let approved = || CAST_PAIRS.iter().find(|(r, _)| r.strip_suffix("_run") == Some(t)).map(|(r, k)| (r.to_string(), k.to_string()));
            let found = clip(c, "Run").zip(clip(c, "Cast")).or_else(approved);
            let pair = found.map(|(r, k)| {
                let kind = if approved_pair(&r, &k) { PairKind::Approved } else { PairKind::SameRule };
                (r, k, kind)
            });
            ClassPair { class: t, pair }
        })
        .collect()
}

/// The pairs of the installed state machine (weaponcast registry).
pub fn class_pairs() -> Vec<ClassPair> {
    class_pairs_with(crate::weaponcast::clip_for)
}

/// The start lines, one per weapon class (avatar load hook, after the weaponcast clip preload).
pub fn class_lines() -> Vec<String> {
    class_pairs()
        .iter()
        .map(|c| match &c.pair {
            _ if !enabled() => format!("906 runcast class {}: OFF (D2R_RUNCAST=0), casts from standing", c.class),
            Some((r, k, PairKind::Approved)) => format!("906 runcast class {}: run + cast {k} over {r} (APPROVED pair)", c.class),
            Some((r, k, PairKind::SameRule)) => format!(
                "906 runcast class {}: run + cast {k} over {r} (state machine pair, approved rule; class-specific approval pending: NEW WORK)",
                c.class
            ),
            None => format!("906 runcast class {}: no single Run + Cast clip pair, casts from standing", c.class),
        })
        .collect()
}
/// Avatar load hook: print [`class_lines`].
pub fn print_class_lines() {
    for l in class_lines() {
        println!("{l}");
    }
    println!("906 runcast {}", cast_run_fade_policy());
}

/// Avatar hook: the origin passed with a run + cast (HYPOTHESIS, [`release_origin`]), marked as a run + cast
/// press for cast ([`part_at_press`]).
pub fn origin_press(skill: u32, origin: [f32; 3], target: [f32; 3], plain_clip: Option<&str>, actor: &crate::map_actor::PlayerActor) -> [f32; 3] {
    let release = plain_clip.and_then(|clip| {
        if actor.set().entity == crate::map_actor::SORCERESS_ENTITY {
            return release_s(clip);
        }
        class_release(skill, clip, actor.set().duration(clip).ok()?)
    }).unwrap_or(0.);
    let o = release_origin(origin, actor.run_velocity(), release, walk_goal());
    mark_press(skill, o, target);
    o
}

/// Use the active skill's installed HD marker or the class resolver's source action timing.
fn class_release(skill: u32, clip: &str, duration: f32) -> Option<f32> {
    crate::classfx::timelines(skill)
        .and_then(|timeline| crate::map_particles::cast::clip_release(&timeline, clip).ok())
        .or_else(|| crate::classfx::ring_action(skill, clip, duration).map(|(release, _)| release))
        .map(|r| r.time)
}

/// cast hook (`attach`): `Press` when `c` is a run + cast press and the release-tick build is on, else
/// `All` (a standing cast is never marked, so it takes today's path).
pub fn part_at_press(c: &crate::map_avatar::PendingCast) -> Part {
    let k = key(c.skill, c.origin, c.target);
    let marked = PRESS.lock().ok().is_some_and(|mut g| match g.iter().position(|x| *x == k) {
        Some(i) => {
            g.remove(i);
            true
        }
        None => false,
    });
    if marked && release_origin_on() { Part::Press } else { Part::All }
}

/// One run + cast waiting for its release tick.
#[derive(Clone, Debug)]
pub struct Wait {
    pub cast: crate::map_avatar::PendingCast,
    /// Cast-clock time of the press.
    pub press_t: f64,
    pub release_s: f32,
    pub(crate) action_stamp: Option<u64>,
}
static WAIT: Mutex<Vec<Wait>> = Mutex::new(Vec::new());
/// cast hook: queue the plan of a deferred press.
pub fn wait(cast: crate::map_avatar::PendingCast, press_t: f64, release_s: f32) {
    wait_for_action(cast, press_t, release_s, None);
}

pub(crate) fn wait_for_action(cast: crate::map_avatar::PendingCast, press_t: f64, release_s: f32, action_stamp: Option<u64>) {
    if let Ok(mut g) = WAIT.lock() {
        g.push(Wait { cast, press_t, release_s, action_stamp });
    }
}
/// Drop the run + casts waiting for their release tick and the
/// press marks not yet attached, so nothing pressed before the key releases after it. Returns the waits dropped.
pub fn clear_waits() -> usize {
    if let Ok(mut g) = PRESS.lock() {
        g.clear();
    }
    WAIT.lock().map_or(0, |mut g| g.drain(..).count())
}
/// Run + casts still waiting for their release tick.
pub fn waits() -> usize {
    WAIT.lock().map_or(0, |g| g.len())
}
/// Tests that use the global wait queue take this lock (one queue, tests run in parallel).
#[cfg(test)]
pub(crate) static WAIT_TEST_LOCK: Mutex<()> = Mutex::new(());
/// Whether a press at `press_t` with release `release_s` is due at cast-clock `now`.
pub fn is_due(now: f64, press_t: f64, release_s: f32) -> bool {
    now - press_t >= release_s as f64
}
/// The casts whose release tick is due at cast-clock `now`, each with the cast as built now: origin = the
/// caster root of this tick (`root_of`), part `Release` with the time since the press.
pub fn due(now: f64, root_of: impl Fn(crate::map_avatar::AvatarId) -> [f32; 3]) -> Vec<(Wait, crate::map_avatar::PendingCast, Part)> {
    due_with_actions(now, |_| None, root_of, |_, _| {})
}

/// Stamped waits follow the accepted actor action. A missing or replaced action cancels its wait.
pub(crate) fn due_with_actions(
    now: f64,
    action_of: impl Fn(crate::map_avatar::AvatarId) -> Option<(u64, f32)>,
    root_of: impl Fn(crate::map_avatar::AvatarId) -> [f32; 3],
    mut on_abandoned: impl FnMut(&crate::map_avatar::PendingCast, Option<u64>),
) -> Vec<(Wait, crate::map_avatar::PendingCast, Part)> {
    let (ready, abandoned) = {
        let Ok(mut g) = WAIT.lock() else { return Vec::new() };
        let mut keep = Vec::new();
        let mut ready = Vec::new();
        let mut abandoned = Vec::new();
        for wait in g.drain(..) {
            let elapsed = if let Some(stamp) = wait.action_stamp {
                let Some((_, elapsed)) = action_of(wait.cast.avatar)
                    .filter(|&(active, elapsed)| active == stamp && elapsed.is_finite()) else {
                    abandoned.push((wait.cast, Some(stamp)));
                    continue;
                };
                if wait.cast.release_delay_s > 0.0 {
                    now - wait.press_t
                } else {
                    f64::from(elapsed)
                }
            } else {
                now - wait.press_t
            };
            if elapsed >= f64::from(wait.release_s) {
                ready.push((wait, elapsed as f32));
            } else {
                keep.push(wait);
            }
        }
        *g = keep;
        (ready, abandoned)
    };
    for (cast, stamp) in &abandoned {
        on_abandoned(cast, *stamp);
    }
    ready.into_iter().map(|(wait, shift_s)| {
        let c = release_cast(&wait.cast, root_of(wait.cast.avatar));
        (wait, c, Part::Release { shift_s })
    }).collect()
}

/// The cast as built at the release tick: the caster root of that tick replaces the press-time origin
/// (SOURCE rule: classic `PLRMODE_UpdateSkill` -> `SKILLS_ExecuteUsedSkill` on the action frame,
/// `SKILLS_CreateMissileAtOffset` adds the unit position of that moment; D2MOO 2eef3a65 PlrModes.cpp 1079-1104,
/// Skills.cpp 1491-1496). The target is kept: the direction is taken from the new origin to it.
pub fn release_cast(c: &crate::map_avatar::PendingCast, root: [f32; 3]) -> crate::map_avatar::PendingCast {
    crate::map_avatar::PendingCast { origin: root, ..c.clone() }
}
/// The console line of a release-tick build.
pub fn release_line(name: &str, w: &Wait, c: &crate::map_avatar::PendingCast, part: &Part) -> String {
    let e = ((c.origin[0] - w.cast.origin[0]).powi(2) + (c.origin[2] - w.cast.origin[2]).powi(2)).sqrt();
    format!(
        "906 runcast {name} release tick: plan built {:.3} s after the press (release {:.3} s) from the caster root {:?}; press-time prediction {:?} was {e:.2} HD off (SOURCE rule: unit position at the action frame; D2R server action frame UNRESOLVED; {RELEASE_ENV}=0 off)",
        part.shift_s(),
        w.release_s,
        c.origin,
        w.cast.origin
    )
}

/// The caster's root of this frame (state avatar root hook) while the caster is the active avatar; None
/// after an avatar switch, so the ring stays where the caster was last seen (the castapi ticker rule).
pub fn avatar_cast_root(avatar: crate::map_avatar::AvatarId) -> Option<[f32; 3]> {
    crate::map_particles::buff::avatar_root().filter(|r| r.avatar == avatar).map(|r| r.at)
}

/// cast hook: the follow state of a new table-chain missile (`D2R_NOVA_FOLLOW`, the noted root).
pub fn nova_follow(skill: u32, anchor: [f32; 3], avatar: crate::map_avatar::AvatarId) -> Option<NovaFollow> {
    NovaFollow::start(skill, anchor, avatar_cast_root(avatar), nova_follow_on())
}

#[cfg(test)]
mod tests {
    /// The caster overlay anchor is the unit root of every frame (on), none with the switch off.
    #[test]
    fn overlay_follows_the_unit_root() {
        let at = [12., 0.5, -3.];
        assert_eq!(super::follow_rule(true, at), Some(at));
        assert_eq!(super::follow_rule(false, at), None);
        // The heading is the root's horizontal facing, normalised; off keeps the cast-start facing.
        assert_eq!(super::turn_rule(true, Some([0.0, 0.2, 2.0])), Some([0.0, 0.0, 1.0]));
        let d = super::turn_rule(true, Some([3.0, 0.0, -4.0])).unwrap();
        assert!((d[0] - 0.6).abs() < 1e-6 && (d[2] + 0.8).abs() < 1e-6 && d[1] == 0.0);
        assert_eq!(super::turn_rule(false, Some([1.0, 0.0, 0.0])), None);
        assert_eq!(super::turn_rule(true, Some([0.0, 1.0, 0.0])), None, "no horizontal facing");
        assert_eq!(super::turn_rule(true, None), None);
        assert!(super::follow_policy().contains("caster movement"));
    }
    /// Per skill: the castapi units and ticker of a run + cast built at the release tick
    /// from the CastInput of that tick (origin = the root then, release time shortened by the time since the press)
    /// against the press build (origin = the press-time prediction). Same unit count and programs; every unit at
    /// most one 25 Hz game frame + one 60 Hz frame from its press-build time; units placed from the caster follow
    /// the root. Standing: the context of `All` keeps the release time bits, so the units are the same.
    #[test]
    #[ignore = "reads the installed tables"]
    fn installed_own_units_at_the_release_tick() {
        use crate::map_particles::cast::Release;
        use crate::map_particles::castapi::{self as k, CastInput, TickCtx};
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let release = 0.333_333_34f32; // hth_cast AnimationReleasePoint
        let shift = 21.0f32 / 60.0; // the first 60 Hz frame at or after the release
        let part = super::Part::Release { shift_s: shift };
        let press_o = [500.0f32, 0.0, 700.0];
        let root_o = [503.0f32, 0.0, 698.0]; // the run turned before the release
        let target = [530.0f32, 0.0, 760.0];
        let cast_at = |o: [f32; 3], t: f32, plan: &crate::map_particles::cast::MissilePlan| {
            let (dx, dz) = (target[0] - o[0], target[2] - o[2]);
            let l = (dx * dx + dz * dz).sqrt();
            CastInput { origin: o, target, facing: [dx / l, 0.0, dz / l], release: Release { time: t, bone: "L_weapon_attach".into(), offset: [0.0; 3] }, release_rel: None, clip: "hth_cast".into(), clip_s: 0.966_666_76, caster: plan.caster.clone(), grid: None }
        };
        // (program, anchor, seconds after the press) of every unit of one build.
        let units_of = |id: u32, plan: &crate::map_particles::cast::MissilePlan, cast: &CastInput, t0: f32| -> Vec<(String, [f32; 3], f32)> {
            let kk = k::lookup_skill(id).unwrap();
            let mut out: Vec<(String, [f32; 3], f32)> = kk.spawn(plan, cast).map(|r| r.unwrap()).unwrap_or_default().into_iter().map(|u| (u.program, u.anchor, t0 + u.delay_s.max(0.0))).collect();
            if let Some(mut t) = kk.ticker(plan, cast) {
                for f in 1..=400u32 {
                    let ctx = TickCtx { plan, cast, t_s: f as f32 / 25.0, caster_pos: cast.origin, caster_active: true, held: false, held_s: 0.0, input_present: false };
                    let o = t.frame(f, &ctx);
                    out.extend(o.units.into_iter().map(|u| (u.program, u.anchor, t0 + f as f32 / 25.0 + u.delay_s.max(0.0))));
                    if o.done {
                        break;
                    }
                }
            }
            out.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
            out
        };
        let moved = [root_o[0] - press_o[0], root_o[2] - press_o[2]];
        for (id, name) in super::UNITS_AT_RELEASE {
            let plan = match k::plan_of(&read, id) {
                Ok(p) => p,
                Err(e) => {
                    println!("runcast own units {name} ({id}): plan WITHHELD ({e}), not tested");
                    continue;
                }
            };
            // Standing: `All` keeps the release time bits.
            assert_eq!(super::delay(release, &super::Part::All).to_bits(), release.to_bits());
            let press = units_of(id, &plan, &cast_at(press_o, release, &plan), 0.0);
            // (a) Timing: the root at the release tick equals the prediction. Same units, programs and anchors; each
            // unit at most one 25 Hz game frame + one 60 Hz frame after its press-build time.
            let rel_cast = cast_at(press_o, super::delay(release, &part), &plan);
            assert!(rel_cast.release.time <= 0.0 && (rel_cast.release.time - (release - shift)).abs() < 1e-6);
            let same = units_of(id, &plan, &rel_cast, shift);
            assert_eq!(press.len(), same.len(), "{name}: unit count");
            let mut worst = (0f32, 0f32);
            // Paired by (program, anchor, time): the release build's game-frame phase may reorder equal times.
            let by_place = |v: &Vec<(String, [f32; 3], f32)>| {
                let mut v = v.clone();
                v.sort_by(|a, b| a.0.cmp(&b.0).then(a.1[0].total_cmp(&b.1[0])).then(a.1[2].total_cmp(&b.1[2])).then(a.2.total_cmp(&b.2)));
                v
            };
            for (a, b) in by_place(&press).iter().zip(&by_place(&same)) {
                assert_eq!((&a.0, a.1), (&b.0, b.1), "{name}: programs and anchors in order");
                let dt = b.2 - a.2;
                worst = (worst.0.min(dt), worst.1.max(dt));
                assert!(dt >= -1e-4 && dt <= 1.0 / 25.0 + 1.0 / 60.0 + 1e-4, "{name}: {} at {} s (press build {} s)", b.0, b.2, a.2);
            }
            // (b) The run turned before the release: the units of the release-tick root (count and layout may change
            // with the facing from that root, e.g. Fire Wall's cells).
            let moved_units = units_of(id, &plan, &cast_at(root_o, super::delay(release, &part), &plan), shift);
            let (mut with_root, mut kept, mut other) = (0, 0, 0);
            for (a, b) in press.iter().zip(&moved_units) {
                let d = [b.1[0] - a.1[0], b.1[2] - a.1[2]];
                if d[0].abs() < 1e-3 && d[1].abs() < 1e-3 {
                    kept += 1;
                } else if (d[0] - moved[0]).abs() <= 2.0 && (d[1] - moved[1]).abs() <= 2.0 {
                    with_root += 1; // within one subtile (cell-centred anchors)
                } else {
                    other += 1;
                }
            }
            if matches!(id, 38 | 46 | 53) && !press.is_empty() {
                assert_eq!(press.len(), moved_units.len(), "{name}: unit count");
                assert_eq!(with_root + other, press.len(), "{name}: units placed from the caster leave from the release-tick root");
            }
            println!("runcast own units {name} ({id}): {} units; same root: same units, time vs press build {:+.4} .. {:+.4} s; turned root: {} units, from the release-tick root {with_root}, kept {kept}, other {other}", press.len(), worst.0, worst.1, moved_units.len());
        }
    }

    /// The own-unit list names the owners' skill ids, and the ticker starts at the press
    /// for every build except a deferred own-unit press (then at its release tick).
    #[test]
    fn own_unit_ids_match_the_owners() {
        use crate::map_particles::castapi as k;
        let owners = [
            (k::chargedbolt::SKILL, "Charged Bolt"),
            (k::blaze::BLAZE, "Blaze"),
            (k::firewall::FIRE_WALL, "Fire Wall"),
            (k::chainlightning::SKILL_CHAIN, "Chain Lightning"),
            (k::meteor::METEOR, "Meteor"),
            (k::blizzard::BLIZZARD, "Blizzard"),
            (k::hydra::HYDRA_SKILL, "Hydra"),
        ];
        assert_eq!(super::UNITS_AT_RELEASE.to_vec(), owners.to_vec());
        for (id, _) in owners {
            assert!(k::lookup_skill(id).is_some(), "{id} registered");
            assert!(super::units_at_release(id));
        }
        for id in [36, 39, 41, 47, 57, 58] {
            assert!(!super::units_at_release(id), "{id} keeps its build");
        }
        use super::Part::*;
        let r = Release { shift_s: 0.34 };
        let d = Deferred { release_s: 0.333 };
        assert_eq!([All, Press, d, r].map(|p| super::ticker_now(&p, false)), [true, true, true, false], "table chain: today's rule");
        assert_eq!([All, Press, d, r].map(|p| super::ticker_now(&p, true)), [true, true, false, true], "own units: at the release tick");
    }

    /// A cast from standing is never marked, so cast takes today's path (`All`), and
    /// every delay of that path keeps its exact bits (`x - 0.0`).
    #[test]
    fn standing_cast_keeps_todays_plan() {
        use crate::map_avatar::{AvatarId, PendingCast};
        let c = PendingCast { avatar: AvatarId::Sorceress, skill: 36, origin: [500.25, 0.0, 700.5], target: [530.0, 0.0, 700.5], release_delay_s: 0.0 };
        assert_eq!(super::part_at_press(&c), super::Part::All, "unmarked (standing) press");
        let all = super::Part::All;
        assert!(all.overlay() && !all.release());
        for x in [0.0f32, 0.333_333_34, 0.416_666_66, 0.333_333_34 + 7.0 / 25.0, 1.25, 3.0e-8, 12_345.679] {
            assert_eq!(super::delay(x, &all).to_bits(), x.to_bits(), "{x}");
        }
        assert_eq!(super::release_cast(&c, c.origin), c, "a caster that has not moved builds the press cast");
        // A run + cast press is marked; with the build on it is a Press, taken once.
        let target = [531.0, 0.0, 701.5];
        super::mark_press(36, c.origin, target);
        let m = PendingCast { target, ..c.clone() };
        let want = if super::release_origin_on() { super::Part::Press } else { super::Part::All };
        assert_eq!(super::part_at_press(&m), want);
        assert_eq!(super::part_at_press(&m), super::Part::All, "a mark is taken once");
    }

    /// A turn and a stop before the release. The plan is built at the release tick from
    /// the root of that tick (not the press-time prediction), on the press-time tick grid.
    #[test]
    fn release_tick_turn_and_stop() {
        use crate::map_avatar::{AvatarId, PendingCast};
        let _queue = super::WAIT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // Shared wait queue
        let speed = 9.0f32; // Sorceress run velocity (HD/s, avatars receipt run_velocity)
        let release = 0.333_333_34f32; // hth_cast AnimationReleasePoint (s)
        let o = [500.0f32, 0.0, 700.0];
        let target = [500.0f32, 0.0, 760.0];
        let predicted = release_origin(o, [0.0, speed], release, None);
        let dt = 1.0f32 / 60.0;
        // Root path: +Z for 6 frames (0.1 s), then a turn to +X (case A) or a stop (case B).
        let root_at = |turn: bool, t: f32| -> [f32; 3] {
            let a = t.min(0.1);
            let b = (t - 0.1).max(0.0);
            if turn { [o[0] + speed * b, 0.0, o[2] + speed * a] } else { [o[0], 0.0, o[2] + speed * a] }
        };
        for (turn, label) in [(true, "turn"), (false, "stop")] {
            let press_t = if turn { 100.0f64 } else { 200.0 };
            let c = PendingCast { avatar: AvatarId::Sorceress, skill: 36, origin: predicted, target, release_delay_s: 0.0 };
            super::wait(c.clone(), press_t, release);
            let mut built = None;
            for f in 1..=40 {
                let t = f as f32 * dt;
                let now = press_t + t as f64;
                let due = super::due(now, |_| root_at(turn, t));
                let due: Vec<_> = due.into_iter().filter(|(w, _, _)| w.press_t == press_t).collect();
                if built.is_none() && !due.is_empty() {
                    assert!(super::is_due(now, press_t, release) && !super::is_due(now - dt as f64, press_t, release), "{label}: built on the first frame at or after the release");
                    built = Some((t, due[0].1.clone(), due[0].2));
                } else {
                    assert!(due.is_empty(), "{label}: built once");
                }
            }
            let (t, rc, part) = built.expect("built at the release tick");
            assert_eq!(rc.origin, root_at(turn, t), "{label}: origin = the root of the release tick");
            assert_eq!((rc.skill, rc.target, rc.avatar), (c.skill, c.target, c.avatar), "{label}: target kept");
            assert!(part.release() && !part.overlay(), "{label}: plan only, no second overlay");
            // Tick grid: the release-tick instance starts this frame with delay release - shift (<= 0), so its age
            // now equals the press-time instance's age (now - press - release).
            let d = super::delay(release, &part);
            assert!(d <= 0.0 && (part.shift_s() - t).abs() < 1e-5, "{label}: shift {} t {t}", part.shift_s());
            assert!((0.0 - d - (t - release)).abs() < 1e-5, "{label}: same age as on the press grid");
            let err = ((rc.origin[0] - predicted[0]).powi(2) + (rc.origin[2] - predicted[2]).powi(2)).sqrt();
            assert!(err > 1.5, "{label}: the press-time prediction was {err} HD off");
            let dir = |p: [f32; 3]| (target[0] - p[0]).atan2(target[2] - p[2]).to_degrees();
            println!("runcast {label} before the release: root {:?}, prediction {:?} ({err:.2} HD off), direction to the target {:.2} deg (prediction {:.2} deg)", rc.origin, predicted, dir(rc.origin), dir(predicted));
        }
    }

    use super::*;

    fn press(skill: u32, plain: Option<&'static str>, running: bool, sorceress: bool) -> Press<'static> {
        Press { source: if sorceress { CastSource::Sorceress } else { CastSource::Unsupported }, skill, plain_clip: plain, run_clip: "hth_run", running }
    }

    #[test]
    fn rule_supported_and_unsupported_presses() {
        if !enabled() {
            return;
        }
        assert_eq!(decide(&press(36, Some("hth_cast"), true, true)), Ok(()), "Fire Bolt while running");
        assert!(decide(&press(36, Some("hth_cast"), false, true)).is_err(), "standing");
        assert!(decide(&press(41, None, true, true)).unwrap_err().contains("sequence"), "Inferno");
        assert!(decide(&press(54, Some("hth_cast"), true, true)).unwrap_err().contains("Teleport"));
        assert!(decide(&press(195, Some("skill1"), true, false)).unwrap_err().contains("DiabFire"));
        assert!(decide(&press(194, Some("skill2"), true, false)).is_err(), "Diablo skills from standing");
        assert!(decide(&Press { run_clip: "hth_run", plain_clip: Some("hth_skill2"), ..press(36, None, true, true) }).is_err(), "no approved pair");
        assert!(approved_pair("stf_run", "stf_cast") && approved_pair("1hs_run", "1hs_cast"));
    }

    /// Weapon classes: a state machine pair takes the same rule; no registry keeps the approved pairs.
    #[test]
    fn class_pairs_from_the_state_machine() {
        use crate::weaponcast::{clip_in, WeaponClass};
        let none = class_pairs_with(|_, _| None);
        let approved: Vec<&str> = none.iter().filter(|c| c.pair.is_some()).map(|c| c.class).collect();
        assert_eq!(approved, ["hth", "1hs", "stf"], "no registry: the approved pairs only");
        let states = serde_json::json!({"states": [
            {"name": "State_Run", "_name": "Run", "skillIndex": -1, "animationBindings": {"hth": ["hth_run"], "1hs": ["1hs_run"], "2hs": ["2hs_run"], "stf": ["stf_run"]}},
            {"name": "State_Cast", "_name": "Cast", "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"], "1hs": ["1hs_cast"], "2hs": ["2hs_cast"], "stf": ["stf_cast", "stf_cast_b"]}}
        ]});
        let pairs = class_pairs_with(|c: WeaponClass, m: &str| clip_in(&states, c, m));
        let kind = |run: &str, cast: &str| pair_kind_in(&pairs, run, cast);
        assert_eq!(kind("hth_run", "hth_cast"), Some(PairKind::Approved));
        assert_eq!(kind("2hs_run", "2hs_cast"), Some(PairKind::SameRule), "a data pair takes the same rule");
        assert_eq!(kind("stf_run", "stf_cast"), Some(PairKind::Approved), "approved class without a single binding keeps its pair");
        assert_eq!(kind("hth_run", "2hs_cast"), None, "mixed classes: no pair");
        assert!(pairs.iter().find(|c| c.class == "2ht").unwrap().pair.is_none(), "no binding: stand casts");
    }

    /// The approved pairs here are exactly the cast pairs of d2r-motion.
    #[test]
    fn pairs_are_the_d2r_motion_cast_pairs() {
        let casts: Vec<(&str, &str)> = d2r_motion::PAIRS.iter().copied().filter(|(_, c)| c.ends_with("_cast")).collect();
        assert_eq!(casts, CAST_PAIRS.to_vec());
    }

    const RUN_D: f32 = 0.5666667;
    const CAST_D: f32 = 0.96666676;

    /// run -> run + cast -> run: the run clock never restarts, the upper weight follows the approved fade.
    #[test]
    fn state_run_cast_run_keeps_the_run_phase() {
        let dt = 1. / 60.;
        let mut s = RunCast::default();
        s.begin("hth_run", RUN_D, "hth_cast", CAST_D, 0.3).unwrap();
        assert_eq!(s.weights(), (0., 0.));
        let mut t_run = 0.3f32;
        let mut action = 0f32;
        let mut prev_w = 0.;
        for f in 0..200 {
            action += dt;
            let a = (action < CAST_D).then_some(action);
            let sync = s.step(true, dt, a);
            t_run = (t_run + dt).rem_euclid(RUN_D);
            if s.active() {
                assert!((s.run_t() - t_run).abs() < 1e-4, "frame {f}: run phase continuous");
                assert_eq!(sync.run_t, Some(s.run_t()));
                assert_eq!(s.run_layer(), Some(("hth_run".to_string(), s.run_t(), RUN_D)), "footstep seam: the run under the cast");
                let (w, l) = s.weights();
                assert_eq!(l, 0., "lower body stays the run");
                assert!((w - prev_w).abs() <= 1.5 * dt / FADE + 1e-4, "frame {f}: smooth weight {prev_w} -> {w} (smoothstep slope <= 1.5)");
                prev_w = w;
            } else {
                assert!(action >= CAST_D + FADE - 2. * dt, "ends after the cast plus the fade-out");
                assert_eq!(sync.run_t.map(|t| (t - t_run).abs() < 1e-4), Some(true), "hand-back at the run phase");
                return;
            }
            if action > FADE + 0.02 && action < CAST_D {
                assert_eq!(s.weights().0, 1.);
            }
        }
        panic!("the layer never ended");
    }

    /// run + cast -> stop mid cast -> stand + cast: the cast phase is the actor's (not restarted), the lower
    /// weight rises smoothly to 1 and the layer ends (the actor's own full-body cast).
    #[test]
    fn state_stop_mid_cast_blends_into_the_stand_cast() {
        let dt = 1. / 60.;
        let mut s = RunCast::default();
        s.begin("hth_run", RUN_D, "hth_cast", CAST_D, 0.).unwrap();
        let mut action = 0f32;
        for _ in 0..24 {
            action += dt;
            s.step(true, dt, Some(action));
        }
        assert_eq!(s.mode(), Mode::Run);
        let mut prev_l = 0.;
        let mut frames = 0;
        while s.active() {
            action += dt;
            s.step(false, dt, Some(action));
            frames += 1;
            if !s.active() {
                break; // both weights reached 1: the actor's own stand cast (installed test checks the hand-over)
            }
            assert!((s.cast_t() - action).abs() < 1e-6, "cast phase continuous");
            assert_eq!(s.run_layer(), None, "no run footsteps from the stop on");
            let (_, l) = s.weights();
            assert!(l >= prev_l && l - prev_l <= 1.5 * dt / FADE + 1e-4, "smooth lower blend {prev_l} -> {l}");
            prev_l = l;
            assert!(frames < 30);
        }
        assert!((9..=11).contains(&frames), "150 ms at 60 Hz: {frames} frames");
    }

    #[test]
    fn state_repress_during_fade_out_keeps_weight_and_phase() {
        let dt = 1. / 60.;
        let mut s = RunCast::default();
        s.begin("hth_run", RUN_D, "hth_cast", CAST_D, 0.).unwrap();
        let mut action = 0f32;
        while action < CAST_D + 0.05 {
            action += dt;
            s.step(true, dt, (action < CAST_D).then_some(action));
        }
        let (w, _) = s.weights();
        assert!(w > 0. && w < 1., "inside the fade-out: {w}");
        let phase = s.run_t();
        s.begin("hth_run", RUN_D, "hth_cast", CAST_D, 0.).unwrap();
        assert!((s.weights().0 - w).abs() < 1e-6, "no drop to 0");
        assert_eq!(s.run_t(), phase, "run clock kept");
    }

    #[test]
    fn origin_prediction() {
        let o = [10., 2., 20.];
        assert_eq!(release_origin(o, [0., 0.], 0.333, None), o, "standing");
        let p = release_origin(o, [0., 28.125], 0.333, None);
        assert!((p[2] - (20. + 28.125 * 0.333)).abs() < 1e-4 && p[0] == 10. && p[1] == 2.);
        let p = release_origin(o, [0., 28.125], 0.333, Some([10., 23.]));
        assert!((p[2] - 23.).abs() < 1e-4, "capped at the goal");
    }
}

/// Installed-data tests on the game files (`D2R_GAME_FILES`): `cargo test -- --ignored runcast`.
#[cfg(test)]
pub(crate) mod installed_tests {
    use super::*;
    use crate::map_avatar::{AvatarId, Avatars, CastOutcome};

    pub(crate) fn avatars() -> Option<Avatars> {
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).expect("the installed game files");
        Some(Avatars::load(&mut src).expect("avatars load"))
    }

    /// Replays the normal avatar cast and body skin entry points in one load of each installed hero.
    #[test]
    #[ignore = "requires installed hero rigs, meshes, skills and clips"]
    fn installed_all_hero_run_cast_bodies() {
        let _lock = crate::weaponcast::class_test_lock();
        let game = d2r_assets::gamefiles::require();
        let mut source = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let mut avatars = Avatars::load(&mut source).unwrap();
        let classes = crate::classes::hero_classes(&mut source).unwrap();
        let mut errors = Vec::new();
        for class in classes {
            let result = (|| -> std::result::Result<(), String> {
                let mut parts = crate::classes::load_hero(&mut source, &class)?;
                avatars.swap_hero(&mut parts);
                let outcome = exercise_body(&mut avatars, &class, &mut source);
                avatars.swap_hero(&mut parts);
                outcome
            })();
            if let Err(e) = result {
                errors.push(format!("{}: {e}", class.name));
            }
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    fn exercise_body(avatars: &mut Avatars, class: &crate::classes::HeroClass, source: &mut dyn d2r_assets::source::AssetSource) -> std::result::Result<(), String> {
        let dt = 1. / 60.;
        // Include both recorded native refusals and the ordinary-play moving cast controls.
        let id = match class.code.as_str() {
            "ama" => 8, "sor" => 36, "nec" => 66, "pal" => 101,
            "bar" => 146, "dru" => 225, "ass" => 267, "war" => 388,
            code => return Err(format!("missing installed cast control for {code}")),
        };
        let skill = avatars.skills(avatars.active()).iter().find(|s| s.id == id && !s.passive && s.mode == "SC" && s.sequence.is_none())
            .ok_or_else(|| format!("missing plain SC action {id}"))?.clone();
        let clip = &skill.clip.as_ref().ok_or("missing cast clip")?.1;
        let set = avatars.active_actor().set();
        let skeleton = set.skeleton();
        let mask = mask(skeleton).map_err(|e| e.to_string())?;
        let joints = skeleton.bones.iter().map(|b| d2r_motion::Joint { parent: b.parent, inverse_bind: b.inverse }).collect();
        match d2r_motion::MotionRig::sorceress(joints) {
            Ok(old) if class.code == "sor" && old.mask() == mask => {}
            Err(_) if class.code != "sor" => {}
            _ => return Err("unexpected accepted mask comparison".into()),
        }
        let release = installed_release(class, clip, source)?;
        let run = avatars.active_actor().clips().1.to_owned();
        let run_d = set.duration(&run).map_err(|e| e.to_string())?;
        let cast_d = set.duration(clip).map_err(|e| e.to_string())?;
        let speed = avatars.speed_hd_per_s(true);
        let mut z = 0.;
        for _ in 0..30 {
            z += dt * speed;
            avatars.set_player([0., 0., z], true, dt);
        }
        let phase = avatars.active_actor().clip_now().ok_or("missing run clock")?.1;
        avatars.cast(skill.id, [0., 0., z], [30., 0., z]);
        let mut release_seen = false;
        let frames = ((cast_d + FADE) / dt).ceil() as usize + 3;
        for frame in 0..=frames {
            let t = frame as f32 * dt;
            let actor = avatars.active_actor();
            let key = actor.pose_key_now().map_err(|e| e.to_string())?;
            let set = actor.set();
            let pose = set.pose_matrices_key(&key).map_err(|e| format!("frame {frame}: {e}"))?;
            if pose.skin.len() != mask.len() || !pose.skin.iter().flatten().all(|v| v.is_finite()) {
                return Err(format!("incomplete skin at frame {frame}"));
            }
            let phase_now = if let Some(layer) = &key.run_cast_layer {
                if key.clip != *clip || layer.run != run || avatars.holds_movement() {
                    return Err(format!("wrong moving cast at frame {frame}: {key:?}"));
                }
                let lower = set.pose_matrices(&run, layer.run_t).map_err(|e| e.to_string())?;
                if mask.iter().enumerate().any(|(i, &upper)| !upper && pose.world[i] != lower.world[i]) {
                    return Err(format!("lower body left the run at frame {frame}"));
                }
                layer.run_t
            } else {
                if t < cast_d || key.clip != run {
                    return Err(format!("early handover or wrong resume clip at frame {frame}: {key:?}"));
                }
                key.t
            };
            let expected = (phase + t).rem_euclid(run_d);
            let error = (phase_now - expected).abs();
            if error.min((run_d - error).abs()) > 0.0001 {
                return Err(format!("frame {frame}: run phase {phase_now} expected {expected}"));
            }
            let at_release = !release_seen && key.t >= release && key.run_cast_layer.is_some();
            if at_release {
                let original = set.pose_matrices(clip, key.t).map_err(|e| e.to_string())?;
                if key.run_cast_layer.as_ref().is_none_or(|layer| layer.w_upper != 1.)
                    || mask.iter().enumerate().any(|(i, &upper)| upper && pose.local[i] != original.local[i]) {
                    return Err(format!("upper body differs from the original action at release frame {frame}"));
                }
            }
            if frame == 0 || at_release || frame == frames {
                let body = set.pose_key(&key).map_err(|e| e.to_string())?;
                if !body.meshes.iter().any(|m| !m.raw20.is_empty() && !m.indices.is_empty() && !m.groups.is_empty()) {
                    return Err(format!("no skinned body draw at frame {frame}"));
                }
                release_seen |= at_release;
            }
            z += dt * speed;
            avatars.set_player([0., 0., z], true, dt);
        }
        if !release_seen || avatars.active_actor().runcast().active() {
            return Err("release or resume missing".into());
        }
        println!("{} {} over {} skill {}: {}/{} upper bones, release {:.4} s, {} frames", class.name, clip, run, skill.id, mask.iter().filter(|b| **b).count(), mask.len(), release, frames + 1);
        Ok(())
    }

    /// Independent release sample for the body regression. Several HTH casts only carry their
    /// action marker in AnimData. The classic-to-HD alignment remains the class timing hypothesis.
    fn installed_release(class: &crate::classes::HeroClass, clip: &str, source: &mut dyn d2r_assets::source::AssetSource) -> std::result::Result<f32, String> {
        use crate::map_particles::castapi::diabskills::{ANIMDATA, read_animdata, event_tick};
        let timeline = source.read(&class.timelines()).map_err(|e| e.to_string())?;
        let timeline = serde_json::from_slice(timeline.bytes()).map_err(|e| e.to_string())?;
        if let Ok(event) = crate::map_particles::cast::clip_release(&timeline, clip) {
            return Ok(event.time);
        }
        let types = crate::map_avatar::excel_rows(source, "data/global/excel/plrtype.txt").map_err(|e| e.to_string())?;
        let token = types.iter().find(|r| r["Name"] == class.name).ok_or("no player token")?;
        let family = clip.strip_suffix("_cast").ok_or("no cast family")?;
        let cof = format!("{}SC{}", token["Token"], family.to_ascii_uppercase());
        let bytes = source.read(ANIMDATA).map_err(|e| e.to_string())?;
        let record = read_animdata(bytes.bytes(), &cof)?;
        let mut markers = record.events.iter().filter(|&&(f, tag)| f < record.frames && matches!(tag, 1 | 2));
        let &(frame, _) = markers.next().ok_or("missing AnimData action")?;
        if markers.next().is_some() { return Err("ambiguous AnimData action".into()) }
        Ok(event_tick(frame, record.speed).ok_or("invalid AnimData rate")? as f32 / 25.)
    }

    /// Largest bone world-position step between two poses (HD).
    pub(crate) fn step(a: &Pose, b: &Pose) -> f32 {
        a.world.iter().zip(&b.world).map(|(x, y)| ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()).fold(0., f32::max)
    }

    /// The viewer's Sorceress skeleton passes the approved d2r-motion profile (181 bones, hierarchy SHA,
    /// 127-bone mask), and the layer at its end weights equals the original poses exactly.
    #[test]
    #[ignore]
    fn installed_mask_and_end_poses_are_exact() {
        let Some(a) = avatars() else { return };
        let set = a.actor(AvatarId::Sorceress).set();
        let mask = mask(set.skeleton()).expect("approved Sorceress profile");
        assert_eq!(mask.iter().filter(|m| **m).count(), 127);
        let clips = set.clips();
        let run = set.pose_matrices("hth_run", 0.2).unwrap();
        let cast = set.pose_matrices("hth_cast", 0.4).unwrap();
        let l = |u: f32, d: f32| RunCastLayer { run: "hth_run".into(), run_t: 0.2, w_upper: u, w_lower: d };
        let p0 = pose(set.skeleton(), clips, "hth_cast", 0.4, &l(0., 0.)).unwrap();
        let p1 = pose(set.skeleton(), clips, "hth_cast", 0.4, &l(1., 1.)).unwrap();
        assert_eq!(p0.skin, run.skin, "weight 0 = the run pose");
        assert_eq!(p1.skin, cast.skin, "weight 1 = the cast pose");
        // Run + cast at full upper weight: the 54 lower bones equal the pure run pose exactly (approved invariant).
        let p = pose(set.skeleton(), clips, "hth_cast", 0.4, &l(1., 0.)).unwrap();
        for (i, m) in mask.iter().enumerate() {
            if !m {
                assert_eq!(p.world[i], run.world[i], "lower bone {i}");
            }
        }
        // Parity with d2r-motion's MotionRig at a middle weight (its full-affine round trip, 0.002).
        let joints = set.skeleton().bones.iter().map(|b| d2r_motion::Joint { parent: b.parent, inverse_bind: b.inverse }).collect();
        let rig = d2r_motion::MotionRig::sorceress(joints).unwrap();
        let rl = d2r_animation::sample_locals(set.skeleton(), &clips.iter().find(|c| c.0 == "hth_run").unwrap().1, 0.2).unwrap();
        let cl = d2r_animation::sample_locals(set.skeleton(), &clips.iter().find(|c| c.0 == "hth_cast").unwrap().1, 0.4).unwrap();
        let m = rig.blend_local_matrices(&rl, &cl, 0.37).unwrap();
        let q = pose(set.skeleton(), clips, "hth_cast", 0.4, &l(0.37, 0.)).unwrap();
        let err = m.skin.iter().zip(&q.skin).flat_map(|(x, y)| x.iter().zip(y).map(|(a, b)| (a - b).abs())).fold(0., f32::max);
        println!("runcast parity with d2r-motion at weight 0.37: max skin component {err:e}");
        assert!(err < 0.01, "{err}");
    }

    /// Through the avatar API: a supported press while running gives a run + cast, the skill is Started
    /// exactly as from standing, the run phase continues, stopping mid cast blends into the stand cast
    /// without a jump, an unsupported skill (Inferno) and DiabFire stay standing casts.
    #[test]
    #[ignore]
    fn installed_avatar_run_cast_stop_and_unsupported() {
        let _class = crate::weaponcast::class_test_lock(); // weaponcast class test guard (the global weapon class)
        let Some(mut a) = avatars() else { return };
        if !enabled() {
            return;
        }
        let dt = 1. / 60.;
        let mut z = 0f32;
        let speed = a.speed_hd_per_s(true);
        for _ in 0..30 {
            z += speed * dt;
            a.set_player([0., 0., z], true, dt);
        }
        let set_d = |a: &Avatars, c: &str| a.active_actor().set().duration(c).unwrap();
        let run_d = set_d(&a, "hth_run");
        let phase0 = a.active_actor().clip_now().unwrap().1;
        // Fire Bolt 36: implemented or withheld, the action and the layer start either way.
        let r = a.cast(36, [0., 0., z], [30., 0., z]);
        assert!(matches!(r, CastOutcome::Started { .. } | CastOutcome::Withheld { .. }));
        assert!(a.runcast_running(), "run + cast while running");
        assert!(!a.holds_movement(), "movement is not held");
        assert!(a.busy(), "a second press is refused as from standing");
        let mut prev = a.active_actor().set().pose_matrices_key(&a.active_actor().pose_key_now().unwrap()).unwrap();
        let mut worst_run = 0f32;
        for f in 0..20 {
            z += speed * dt;
            a.set_player([0., 0., z], true, dt);
            let k = a.active_actor().pose_key_now().unwrap();
            assert!(k.run_cast_layer.is_some(), "frame {f}: layered");
            let p = a.active_actor().set().pose_matrices_key(&k).unwrap();
            worst_run = worst_run.max(step(&prev, &p));
            prev = p;
        }
        let want = (phase0 + 20. * dt).rem_euclid(run_d);
        let got = a.active_actor().runcast().run_t();
        assert!((got - want).abs() < 1e-3, "run phase continuous: {got} vs {want}");
        // Stop mid cast.
        let cast_t = a.active_actor().runcast().cast_t();
        let mut worst_stop = 0f32;
        let mut frames = 0;
        // The source state pair of this run + cast, and one trace line per stop frame.
        let src = super::SOURCE.lock().unwrap().clone();
        assert_eq!(src.as_ref().map(|s| s.2), Some(0.2), "sorceress_state_machine.json transition_from_PMODE_RUN_to_PMODE_CAST crossfadeSeconds: {src:?}");
        while a.active_actor().runcast().active() {
            a.set_player([0., 0., z], false, dt);
            assert!(a.holds_movement(), "stand + cast holds movement");
            println!("{}", super::trace_line(frames + 1, (frames + 1) as f64 * dt as f64, a.active_actor().pose_key_now().ok().as_ref(), a.active_actor().runcast(), None, false, src.as_ref()));
            let p = a.active_actor().set().pose_matrices_key(&a.active_actor().pose_key_now().unwrap()).unwrap();
            worst_stop = worst_stop.max(step(&prev, &p));
            prev = p;
            frames += 1;
            assert!(frames < 40);
        }
        let k = a.active_actor().pose_key_now().unwrap();
        assert!(k.run_cast_layer.is_none() && k.clip == "hth_cast", "the actor's own stand cast");
        assert!((k.t - (cast_t + frames as f32 * dt)).abs() < 2e-3, "cast phase continuous: {} vs {}", k.t, cast_t + frames as f32 * dt);
        let p = a.active_actor().set().pose_matrices_key(&k).unwrap();
        assert!(step(&prev, &p) < 1e-4, "hand-over to the actor pose is exact");
        // One step of the stand cast alone, for scale.
        let c0 = a.active_actor().set().pose_matrices("hth_cast", k.t).unwrap();
        let c1 = a.active_actor().set().pose_matrices("hth_cast", (k.t + dt).min(set_d(&a, "hth_cast"))).unwrap();
        println!("runcast largest bone step: run + cast {worst_run:.3} HD, stop blend {worst_stop:.3} HD, one stand-cast step {:.3} HD", step(&c0, &c1));
        assert!(worst_stop < 1.5, "no pop at the stop: {worst_stop}");
        // Finish the cast standing.
        for _ in 0..80 {
            a.set_player([0., 0., z], false, dt);
        }
        assert!(!a.busy());
        // Inferno 41 while running: from standing.
        for _ in 0..10 {
            z += speed * dt;
            a.set_player([0., 0., z], true, dt);
        }
        let _ = a.cast(41, [0., 0., z], [30., 0., z]);
        assert!(!a.runcast_running() && a.holds_movement(), "Inferno: standing cast");
        for _ in 0..400 {
            a.set_player([0., 0., z], false, dt);
        }
        // DiabFire on Diablo while running: from standing.
        a.toggle();
        for _ in 0..10 {
            z += 18.75 * dt;
            a.set_player([0., 0., z], true, dt);
        }
        let _ = a.cast(195, [0., 0., z], [0., 0., z + 30.]);
        assert!(!a.runcast_running() && a.holds_movement(), "DiabFire: standing cast");
    }

    /// Weapon classes: after a weaponcast class switch, Fire Bolt while running is a
    /// run + cast of that class's cast clip over its run clip; every class with a set has a pair.
    #[test]
    #[ignore]
    fn installed_weapon_class_run_cast() {
        let _class = crate::weaponcast::class_test_lock(); // weaponcast class test guard (the global weapon class)
        use crate::weaponcast::{apply_class, WeaponClass};
        let Some(mut a) = avatars() else { return };
        if !enabled() || !crate::weaponcast::enabled() {
            return;
        }
        for l in class_lines() {
            println!("{l}");
        }
        let dt = 1. / 60.;
        let mut z = 0f32;
        for class in [WeaponClass::OneHs, WeaponClass::OneHt, WeaponClass::Stf, WeaponClass::TwoHs, WeaponClass::TwoHt, WeaponClass::Bow, WeaponClass::Xbw, WeaponClass::Hth] {
            let t = class.token();
            apply_class(&mut a, class).unwrap();
            let speed = a.speed_hd_per_s(true);
            for _ in 0..30 {
                z += speed * dt;
                a.set_player([0., 0., z], true, dt);
            }
            assert_eq!(a.active_actor().clips().1, format!("{t}_run"));
            let _ = a.cast(36, [0., 0., z], [30., 0., z]);
            assert!(a.runcast_running(), "{t}: run + cast while running");
            z += speed * dt;
            a.set_player([0., 0., z], true, dt);
            let k = a.active_actor().pose_key_now().unwrap();
            assert_eq!(k.clip, format!("{t}_cast"), "{t}: the class's cast clip on the upper body");
            assert_eq!(k.run_cast_layer.as_ref().map(|l| l.run.clone()), Some(format!("{t}_run")), "{t}: the class's run clip below");
            a.active_actor().set().pose_matrices_key(&k).unwrap();
            for _ in 0..120 {
                a.set_player([0., 0., z], false, dt);
            }
            assert!(!a.busy(), "{t}: cast finished");
            println!("runcast class {t}: run + cast {}_cast over {}_run", t, t);
        }
    }
}

/// cast hook (caster overlay construction): the fire cast rule of this overlay program, None for the others.
pub fn fire_cast(program_key: &str, effect: &crate::map_particles::native_particles::NativeEffect, anchor0: [f32; 3]) -> Option<FireCast> {
    let layers: Vec<usize> = effect.configs.iter().map(|c| c.layer).collect();
    FireCast::start(&fire_cast_ground_layers(program_key, &effect.program), &layers, anchor0, fire_cast_follow_on())
}

/// CPU tests: the nova centre per tick and the hit set of a moving cast against a standing one.
#[cfg(test)]
mod nova_follow_tests {
    use super::*;
    use crate::map_particles::hitend::{Strike, UnitFlight, Units};
    use d2r_game::missile_collision::MissileRow;
    use d2r_game::missile_unit_hit::TargetUnit;
    use d2r_game::walkability::CollisionGrid;
    use std::sync::Arc;

    /// Frost Nova columns as hitend's tests: Vel 24, Range 14, CollideType 3, NextHit 1, NextDelay 4, Size 1.
    fn nova_row() -> MissileRow {
        MissileRow { name: "frostnova".into(), vel: 24, max_vel: 24, range: 14, collide_type: 3, last_collide: true, next_hit: true, next_delay: 4, size: 1, ..Default::default() }
    }
    fn open_grid(w: u32, h: u32) -> Arc<CollisionGrid> {
        let n = (w * h) as usize;
        let mut b = b"BMCOL151".to_vec();
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(vec![0u8; n]);
        b.extend(vec![1u8; n]);
        Arc::new(CollisionGrid::from_bmcol(&b).unwrap())
    }
    struct List(Vec<TargetUnit>);
    impl Units for List {
        fn targets(&self) -> Vec<TargetUnit> {
            self.0.iter().filter(|u| u.alive).cloned().collect()
        }
        fn damage(&mut self, id: u32, _: &str, _: &str) -> bool {
            self.0.iter().any(|u| u.id == id && u.alive) // immortal targets: every pass is seen
        }
    }
    fn floor(_: f32) -> [f32; 3] {
        [0.0; 3]
    }
    const ORIGIN: [f32; 3] = [81.0, 0.0, 81.0]; // sub-tile cell [40, 40] centre

    /// Four ring directions (+x, -x, +z, -z); monsters on the x row of the origin; the caster runs +x by `step` HD per
    /// 25 Hz tick (0 = standing). `follow` false = no follow state at all (the SOURCE flight).
    /// `base`: a unit id range of its own per run (hitend keeps a global just-hit table by unit id).
    fn ring(step: f32, follow: bool, base: u32) -> (Vec<Strike>, Vec<[f32; 3]>) {
        let ids: Vec<TargetUnit> = (1..80).filter(|x| *x != 40).map(|x| TargetUnit::monster(base + x as u32, [x, 40], 1)).collect();
        let mut units = List(ids);
        let dirs = [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]];
        let grid = open_grid(96, 96);
        let mut flights: Vec<(UnitFlight, Option<NovaFollow>)> = dirs
            .iter()
            .map(|d| (UnitFlight::straight(Arc::new(nova_row()), grid.clone(), ORIGIN, *d, "Frost Nova", 44), NovaFollow::start(44, ORIGIN, Some(ORIGIN), follow)))
            .collect();
        let (mut strikes, mut centres) = (Vec::new(), Vec::new());
        for k in 1..=20u32 {
            let root = [ORIGIN[0] + step * k as f32, 0.0, ORIGIN[2]];
            for (f, nf) in flights.iter_mut() {
                if let Some(nf) = nf.as_mut() {
                    let (anchor, shift) = nf.step(root);
                    f.shift_q16(shift);
                    if centres.len() < k as usize {
                        centres.push(anchor);
                    }
                }
                strikes.extend(f.advance(k as f32 / 25.0, 0, &mut units, &floor));
            }
        }
        (strikes, centres)
    }
    fn hit_cells(s: &[Strike]) -> Vec<i64> {
        let mut v: Vec<i64> = s.iter().map(|s| s.cell[0]).collect();
        v.sort();
        v.dedup();
        v
    }

    /// The centre per tick: the creation anchor bit for bit while the caster stands; anchor0 + displacement while she
    /// moves; the Q16 shifts sum to the root's Q16 displacement (no drift); back on root0 the shift undoes itself.
    #[test]
    fn nova_centre_per_tick() {
        assert!(NovaFollow::start(36, ORIGIN, Some(ORIGIN), true).is_none(), "Fire Bolt does not follow");
        assert!(NovaFollow::start(44, ORIGIN, Some(ORIGIN), false).is_none(), "switch off = SOURCE placement");
        assert!(NovaFollow::start(48, ORIGIN, None, true).is_none(), "no root, no follow");
        let anchor0 = [80.7, 0.25, 81.3];
        let mut nf = NovaFollow::start(48, anchor0, Some(ORIGIN), true).unwrap();
        for _ in 0..5 {
            let (a, s) = nf.step(ORIGIN);
            assert_eq!(a.map(f32::to_bits), anchor0.map(f32::to_bits), "standing: the creation anchor bit for bit");
            assert_eq!(s, [0, 0]);
        }
        assert!(!nf.moved);
        let mut sum = [0i64; 2];
        for k in 1..=14 {
            let root = [ORIGIN[0] + 0.36 * k as f32, 0.0, ORIGIN[2] - 0.2 * k as f32];
            let (a, s) = nf.step(root);
            sum = [sum[0] + s[0], sum[1] + s[1]];
            for j in 0..3 {
                assert!((a[j] - (anchor0[j] + root[j] - ORIGIN[j])).abs() < 1e-5, "tick {k}: centre on the moving caster {a:?}");
            }
            let (q0, q) = (d2r_game::missile_collision::world_to_q16(ORIGIN[0], ORIGIN[2]), d2r_game::missile_collision::world_to_q16(root[0], root[2]));
            assert_eq!(sum, [q[0] - q0[0], q[1] - q0[1]], "tick {k}: Q16 shifts add up to the displacement");
        }
        assert!(nf.moved);
        let (a, s) = nf.step(ORIGIN);
        assert_eq!(a, anchor0);
        assert_eq!([sum[0] + s[0], sum[1] + s[1]], [0, 0], "back on the creation root: shift undone");
    }

    /// The hit set: a standing cast with the follow state gives exactly the SOURCE strikes; a cast while running +x
    /// reaches monsters ahead that the standing ring never reaches and misses the far ones behind; every moving
    /// strike lies within the standing reach of the centre of its tick.
    #[test]
    fn nova_hit_set_moving_vs_standing() {
        let unit = |v: &[Strike]| v.iter().map(|s| { let mut s = s.clone(); s.unit %= 1000; s }).collect::<Vec<_>>();
        let (source, _) = ring(0.0, false, 1_190_000);
        let (standing, centres) = ring(0.0, true, 1_191_000);
        assert_eq!(unit(&standing), unit(&source), "standing cast: the same strikes as without the follow");
        assert!(centres.iter().all(|c| *c == ORIGIN));
        let s = hit_cells(&standing);
        assert!(!s.is_empty(), "the standing ring hits the row");
        let (reach_hi, reach_lo) = (s.iter().max().unwrap() - 40, 40 - s.iter().min().unwrap());
        let (moving, centres) = ring(1.0, true, 1_192_000);
        let m = hit_cells(&moving);
        println!("runcast nova hit cells standing {s:?} (reach +{reach_hi} / -{reach_lo}); running +x 1 HD per tick {m:?}");
        assert!(*m.iter().max().unwrap() > *s.iter().max().unwrap(), "the moving ring reaches monsters ahead the standing one does not");
        assert!(*m.iter().min().unwrap() > *s.iter().min().unwrap(), "behind her the moving ring falls short of the standing reach");
        for st in &moving {
            let c = centres[st.tick as usize - 1];
            let cell = (c[0] / 2.0).floor() as i64;
            assert!((st.cell[0] - cell).abs() <= reach_hi.max(reach_lo) + 1, "strike {st:?} around the centre of its tick {c:?}");
        }
    }
}

/// CPU tests: the fire cast overlay spiral origin tracks the unit, the ground anchor stays fixed.
#[cfg(test)]
mod fire_cast_tests {
    use super::*;
    /// Spiral origin = the unit root every tick; glowing ground = the cast start; standing = one instance
    /// (bit-identical to the former overlay); off = the whole overlay at the cast start.
    #[test]
    fn spiral_tracks_unit_ground_stays() {
        let ground_layers = [false, true, false, true];
        let records = [0usize, 1, 2, 3, 2];
        assert!(FireCast::start(&[false, false], &records, [0.0; 3], true).is_none(), "no ground layer: not the fire cast program");
        let a0 = [10.25f32, 0.0, -3.5];
        let mut on = FireCast::start(&ground_layers, &records, a0, true).unwrap();
        assert_eq!(on.ground, vec![false, true, false, true, false]);
        // standing: the root stays at the cast start
        let mut anchor = a0;
        for _ in 0..60 {
            anchor = on.anchor(Some(a0), anchor);
            assert_eq!(anchor.map(f32::to_bits), a0.map(f32::to_bits));
            assert!(!on.ground_apart(anchor), "standing: one instance");
        }
        // running: 0.15 HD per tick along +z
        for k in 1..=120 {
            let root = [a0[0], 0.0, a0[2] + 0.15 * k as f32];
            anchor = on.anchor(Some(root), anchor);
            assert_eq!(anchor, root, "tick {k}: spiral origin = unit root");
            assert!(on.ground_apart(anchor));
            assert_eq!(on.anchor0, a0, "tick {k}: ground anchor fixed");
        }
        // root lost for a frame: the spiral keeps its last anchor
        assert_eq!(on.anchor(None, anchor), anchor);
        let line = on.trace_due("Hydra caster", 40, anchor, 7, 3).unwrap();
        assert!(line.contains("18.00 HD apart"), "{line}");
        assert!(on.trace_due("Hydra caster", 50, anchor, 7, 3).is_none());
        // off: the original rule, everything at the cast start
        let off = FireCast::start(&ground_layers, &records, a0, false).unwrap();
        for k in 1..=60 {
            let root = [a0[0] + 0.1 * k as f32, 0.0, a0[2]];
            assert_eq!(off.anchor(Some(root), a0), a0);
            assert!(!off.ground_apart(off.anchor(Some(root), a0)));
        }
    }
    /// Does the glowing ground turn with the caster? Two runs of the installed fire_cast_2 program with the same seed:
    /// owner facing fixed, and owner facing turned 90 degrees at tick 30 (after the ground layers were born). Prints, per
    /// drawn layer, whether the live particle state at ticks 45 / 60 / 90 is the same in both runs.
    #[test]
    #[ignore = "reads the installed programs"]
    fn fire_cast_2_ground_vs_owner_turn() {
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let ex = root.join(crate::map_particles::cast::EXTRACTED);
        let rel = "data/hd/vfx/particles/overlays/sorceress/fire_cast_2/vfx_fire_cast_2.particles";
        let Ok(bytes) = std::fs::read(ex.join(rel)) else { eprintln!("no installed {rel}"); return };
        let p = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        let ground = fire_cast_ground_layers(rel, &p);
        let run = |turn: bool| -> Vec<Vec<String>> {
            let cfg = d2r_particles::pvm::InstanceConfig { native_axes: true, effect_id: 7, ..Default::default() };
            let mut inst = crate::map_particles::cast::new_instance(p.clone(), cfg).unwrap();
            let mut snaps = Vec::new();
            for k in 0..90 {
                let dir = if turn && k >= 30 { [1.0f32, 0.0, 0.0] } else { [0.0f32, 0.0, 1.0] };
                inst.set_owner_pose([0.0; 3], crate::map_particles::diablo::heading_quat(dir));
                inst.set_effect_running(k < 58);
                inst.tick_frame(1.0 / 60.0).unwrap();
                if [44, 59, 89].contains(&k) {
                    snaps.push(inst.pools.iter().map(|pool| {
                        let live: Vec<String> = pool.particles.iter().filter(|q| !q.is_dead()).map(|q| format!("{:?}", q.regs)).collect();
                        format!("{} {:?} {:?}", live.len(), live, pool.ext)
                    }).collect());
                }
            }
            snaps
        };
        let (a, b) = (run(false), run(true));
        let mut ground_same = true;
        for (layer, g) in ground.iter().enumerate() {
            if p.layers[layer].renderers.is_empty() {
                continue;
            }
            let same: Vec<bool> = (0..3).map(|s| a[s][layer] == b[s][layer]).collect();
            let alive: Vec<&str> = (0..3).map(|s| a[s][layer].split(' ').next().unwrap_or("?")).collect();
            println!("runcast owner turn: layer {layer} {} alive {alive:?} same at ticks 45/60/90 {same:?}", if *g { "GROUND" } else { "spiral" });
            if *g {
                ground_same &= same.iter().all(|x| *x);
            }
        }
        println!("runcast owner turn: ground layers unchanged by a later owner turn: {ground_same}");
    }
    /// The installed fire_cast_2 program: the ground layers are exactly MaindecalSmokeSahder (18), sparksFloor (20)
    /// and flatGroundFireMesh (25); other cast programs get no split.
    #[test]
    #[ignore = "reads the installed programs"]
    fn fire_cast_2_ground_layers() {
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let ex = root.join(crate::map_particles::cast::EXTRACTED);
        let rel = "data/hd/vfx/particles/overlays/sorceress/fire_cast_2/vfx_fire_cast_2.particles";
        let Ok(bytes) = std::fs::read(ex.join(rel)) else { eprintln!("no installed {rel}"); return };
        let p = d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap();
        let g = fire_cast_ground_layers(rel, &p);
        let idx: Vec<usize> = g.iter().enumerate().filter(|(_, x)| **x).map(|(i, _)| i).collect();
        println!("runcast fire_cast_2: {} layers, ground layers {idx:?}", g.len());
        assert_eq!(g.len(), 35);
        assert_eq!(idx, vec![18, 20, 25]);
        assert!(fire_cast_ground_layers("data/hd/vfx/particles/overlays/druid/fire_cast_2/druid_fire_cast_2.particles", &p).is_empty());
        let rel1 = "data/hd/vfx/particles/overlays/sorceress/fire_cast_1/vfx_fire_cast_1.particles";
        if let Ok(b1) = std::fs::read(ex.join(rel1)) {
            let p1 = d2r_particles::pvm::EffectProgram::bind(&b1).unwrap();
            assert!(fire_cast_ground_layers(rel1, &p1).is_empty(), "fire_cast_1 (Fire Bolt) keeps rule 7");
        }
    }
}
