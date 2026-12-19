//! Every placed ground item gleams now and then, each on its own
//! loop from the moment it appears.
//!
//! # Source chain
//!
//! - overlay.txt row 70 `itemgleam`: Character `item`, `*Frames` 8, AnimRate 16, LoopWaitTime 4000, 1ofN 1.
//! - HD definition `data/hd/overlays/item/itemgleam.json`: one `VfxDefinitionComponent` on `entity_root`,
//!   `FX_itemGleam.particles`, hardKillOnDestroy false. Prepared as the 0x11 overlay row
//!   [`crate::world_frame::unit_overlay::ITEM_GLEAM`] (one program instance on a static owner, running for the
//!   classic play length).
//! - Classic loop:
//!   an overlay of the looping kind plays its animation, pauses at the end, and plays again once LoopWaitTime has
//!   passed since that end. Period = play + wait.
//!   - Play length: the classic overlay clock ([`crate::map_particles::castapi::overlay_clock`]): 8 frames at
//!     AnimRate 16 = 20 updates at 60 Hz = 0.333 s. The user's retail clip shows 0.33 s flashes (10 frames at 30 fps).
//!   - Clock unit of LoopWaitTime: milliseconds of the game clock (40 ms per game frame), so the rule gives
//!     0.33 + 4.0 s. The retail capture measures 5.30-5.33 s peak to peak; the rule behind the longer period is
//!     UNRESOLVED. The measured period ([`RETAIL_PERIOD`]) is opt-in until a human approves it.
//!
//! # Host policies and UNRESOLVED
//!
//! - Who adds row 70 to a ground item in the original client is UNRESOLVED (no constructor call site loads row 70).
//!   HOST POLICY, following the user's report ("each on its own loop started at its drop"): the loop starts when the
//!   item is first placed in this world (a fresh drop is placed at its drop).
//! - The classic looping kind starts at a random point inside its animation. Here every loop starts at the program
//!   start (the HD program has no mid-play entry). UNRESOLVED.
//! - Anchor: the item's drawn ground point (the unit ray foot, `ground_actors`) plus the definition offset and the
//!   shared overlay.txt height term (`Yoffset` 0, `Height1` 0 for this row). Owner rotation: identity.
//!
//! Off: `D2R_ITEM_GLEAM=0` (the row is not prepared and nothing plays).
use crate::map_particles::ParticleStreamer;
use crate::map_particles::cast::CastFx;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// One ground item's loop: the next start (world seconds) and the live instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loop {
    pub next: f64,
    pub serial: Option<u64>,
}

/// The loop rule, apart from the streamer: which keys start now. `items`: the placed keys; `play_s` / `wait_s`:
/// the classic play length and wait. A new key starts at once; a key that started at `t` starts again at
/// `t + play + wait`; a key no longer placed is dropped (its instance returned for a hard kill).
pub fn schedule(loops: &mut BTreeMap<u64, Loop>, items: &[u64], now: f64, play_s: f64, wait_s: f64) -> (Vec<u64>, Vec<u64>) {
    let gone: Vec<u64> = loops.keys().copied().filter(|k| !items.contains(k)).collect();
    let mut kill = Vec::new();
    for k in gone {
        if let Some(serial) = loops.remove(&k).and_then(|l| l.serial) {
            kill.push(serial);
        }
    }
    let mut start = Vec::new();
    for &k in items {
        let l = loops.entry(k).or_insert(Loop { next: now, serial: None });
        if now >= l.next {
            start.push(k);
            // Behind by more than one period (a long frame): keep the phase, skip the missed plays.
            let period = (play_s + wait_s).max(1e-3);
            let behind = ((now - l.next) / period).floor();
            l.next += (behind + 1.) * period;
        }
    }
    (start, kill)
}

/// The retail gleam period, peak to peak, measured from a 60 fps capture (5.30 and 5.33 s). The loop rule of the
/// looping overlay (play, then LoopWaitTime in milliseconds of the game clock) gives play + 4.0 s = 4.33 s; the rule
/// behind the longer retail period is UNRESOLVED.
pub const RETAIL_PERIOD: f64 = 5.315;
/// Opt-in switch of [`RETAIL_PERIOD`] (`1`: the measured period; default: the wait is LoopWaitTime).
pub const PERIOD_ENV: &str = "D2R_ITEM_GLEAM_PERIOD";

/// The wait after a play: LoopWaitTime (`wait_ms`), or the measured period less the play when `measured`.
pub fn loop_wait_with(measured: bool, play_s: f64, wait_ms: f64) -> f64 {
    if measured { (RETAIL_PERIOD - play_s).max(0.) } else { wait_ms / 1000. }
}

/// [`loop_wait_with`] with the measured period only when [`PERIOD_ENV`]`=1`.
pub fn loop_wait_s(play_s: f64, wait_ms: f64) -> f64 {
    loop_wait_with(std::env::var(PERIOD_ENV).is_ok_and(|v| v.trim() == "1"), play_s, wait_ms)
}

struct State {
    loops: BTreeMap<u64, Loop>,
    said: std::collections::BTreeSet<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Resets active ground-item gleam schedules and particle serial references at a session boundary
/// so reused ground-item keys in the next game start fresh on the new world clock. Idempotent.
pub fn reset() {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    *g = None;
}

/// A static owner (no path, identity rotation).
pub(super) struct GleamOwner;

impl crate::map_particles::castapi::EffectMotion for GleamOwner {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.; 3], [0., 0., 1.])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some([0., 0., 0., 1.])
    }
    fn tick_cull_safe(&self) -> bool {
        true
    }
}

/// `items` = this frame's placed ground items (`GroundItemActors::placed_points`), `now` = world
/// seconds. Returns log lines (each said once).
pub fn frame(streamer: &mut ParticleStreamer, items: &[(u64, [f32; 3])], now: f64, vp: &[f32; 16]) -> Vec<String> {
    use crate::world_frame::unit_overlay::{ITEM_GLEAM, gleam_clock, item_gleam_on};
    let mut lines = Vec::new();
    if !item_gleam_on() {
        return lines;
    }
    let Ok(mut guard) = STATE.lock() else { return lines };
    let s = guard.get_or_insert_with(|| State { loops: BTreeMap::new(), said: Default::default() });
    let ready = CastFx::unit_overlay_ready(&streamer.catalogue, ITEM_GLEAM.id);
    let Some((play_s, wait_ms)) = gleam_clock().filter(|_| ready) else {
        if !items.is_empty() && s.said.insert("not ready".into()) {
            lines.push("itemgleam ground-item gleam WITHHELD (overlay row 70 not prepared)".into());
        }
        return lines;
    };
    let keys: Vec<u64> = items.iter().map(|i| i.0).collect();
    let (start, kill) = schedule(&mut s.loops, &keys, now, f64::from(play_s), loop_wait_s(f64::from(play_s), f64::from(wait_ms)));
    for serial in kill {
        if let Some(fx) = streamer.casts.iter_mut().find(|fx| fx.serial() == serial) {
            fx.hard_kill();
        }
    }
    // Probe (D2R_ITEM_GLEAM_PROBE=1, diagnostics only): each live gleam's position (and its clip-space projection
    // under the last view) and its drawn records, every frame while it plays.
    if std::env::var("D2R_ITEM_GLEAM_PROBE").is_ok_and(|v| v == "1") {
        let serials: Vec<u64> = s.loops.values().filter_map(|l| l.serial).collect();
        for fx in streamer.casts.iter().filter(|fx| serials.contains(&fx.serial())) {
            let (p, rows) = fx.probe();
            let c: [f32; 4] = std::array::from_fn(|r| vp[r] * p[0] + vp[4 + r] * p[1] + vp[8 + r] * p[2] + vp[12 + r]);
            let ndc = (c[3] > 0.).then(|| [c[0] / c[3], c[1] / c[3], c[2] / c[3]]);
            lines.push(format!("itemgleam probe t {now:.3} serial {} at {p:?} ndc {ndc:?} records {rows:?}", fx.serial()));
        }
    }
    let other = crate::classfx::barbarian_warcries::OverlayHeight::Other;
    for key in start {
        let Some(&(_, at)) = items.iter().find(|i| i.0 == key) else { continue };
        match CastFx::overlay_effects(&streamer.catalogue, ITEM_GLEAM.id, at, Arc::new(GleamOwner), other) {
            Ok(effect) => {
                if s.said.insert("on".into()) {
                    let wait = loop_wait_s(f64::from(play_s), f64::from(wait_ms));
                    lines.push(format!("itemgleam ground-item gleam on (overlay row 70, play {play_s:.3} s + wait {wait:.3} s: period {:.3} s ({PERIOD_ENV}=1: measured {RETAIL_PERIOD} s), loop from first placement HOST POLICY; D2R_ITEM_GLEAM=0 off)", f64::from(play_s) + wait));
                }
                if let Some(l) = s.loops.get_mut(&key) {
                    l.serial = Some(effect.serial());
                }
                streamer.casts.push(effect);
            }
            Err(e) => {
                if s.said.insert(format!("refused {e}")) {
                    lines.push(format!("itemgleam ground-item gleam WITHHELD ({e})"));
                }
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default wait is LoopWaitTime; the opt-in measured period is play + wait = 5.315 s.
    #[test]
    fn the_gleam_period_is_the_retail_period() {
        let play = 1. / 3.;
        assert!((loop_wait_with(false, play, 4000.) - 4.0).abs() < 1e-9);
        let wait = loop_wait_with(true, play, 4000.);
        assert!((play + wait - 5.315).abs() < 1e-9);
        let mut loops = BTreeMap::new();
        assert_eq!(schedule(&mut loops, &[1], 0., play, wait).0, vec![1]);
        assert!(schedule(&mut loops, &[1], 5.3, play, wait).0.is_empty());
        assert_eq!(schedule(&mut loops, &[1], 5.32, play, wait).0, vec![1]);
        assert_eq!(schedule(&mut loops, &[1], 10.63, play, wait).0, vec![1]);
    }

    /// Each item loops on its own phase: start at first placement, again after play + wait; a removed item stops.
    #[test]
    fn each_item_loops_from_its_first_placement() {
        let mut loops = BTreeMap::new();
        let (play, wait) = (1. / 3., 4.);
        assert_eq!(schedule(&mut loops, &[1], 0., play, wait).0, vec![1]);
        assert!(schedule(&mut loops, &[1], 2., play, wait).0.is_empty());
        // item 2 drops at 2 s: it starts now, item 1 keeps its own phase
        assert_eq!(schedule(&mut loops, &[1, 2], 2., play, wait).0, vec![2]);
        assert!(schedule(&mut loops, &[1, 2], 4.3, play, wait).0.is_empty());
        assert_eq!(schedule(&mut loops, &[1, 2], 4.34, play, wait).0, vec![1]);
        assert_eq!(schedule(&mut loops, &[1, 2], 6.34, play, wait).0, vec![2]);
        // a long stall skips the missed plays and keeps the phase
        assert_eq!(schedule(&mut loops, &[1, 2], 30., play, wait).0, vec![1, 2]);
        assert!((loops[&1].next - (4.0 + 1. / 3.) * 7.).abs() < 1e-9, "{:?}", loops[&1]);
        loops.get_mut(&2).unwrap().serial = Some(9);
        let (start, kill) = schedule(&mut loops, &[1], 30.1, play, wait);
        assert!(start.is_empty() && kill == vec![9] && !loops.contains_key(&2));
    }

    #[test]
    fn object_root_rule_uses_do_not_inherit_rotation() {
        let q45 = [0.0_f32, 0.3826834, 0.0, 0.9238795];
        let id = [0.0_f32, 0.0, 0.0, 1.0];
        for obj in [
            "data/hd/objects/env_stone/forest_altar.json",
            "data/hd/objects/shrines_other/deer_shrine.json",
            "data/hd/objects/shrines_healthmana/shrine_health.json",
            "data/hd/objects/chests/chest_5.json",
            "data/hd/objects/chests/bank.json",
        ] {
            assert_eq!(crate::object_pick::applied_root_rotation_rule(obj, Some(false), q45), id, "{obj}");
        }
        assert_eq!(
            crate::object_pick::applied_root_rotation_rule("data/hd/objects/braziers/hell_brazier_2.json", Some(true), q45),
            q45
        );
    }

    #[test]
    #[ignore = "reads installed D2R game files (D2R_GAME_FILES); CPU only"]
    fn chest_drop_and_gleam_settled() {
        use crate::ground_actors::{DROP_STEPS, GroundItemInput, GroundItemActors};
        use crate::ground_item::appearance::Appearance;
        use d2r_assets::source::ExtractedFolder;
        use std::collections::BTreeMap;
        use std::time::{Duration, Instant};

        if d2r_assets::gamefiles::init_from_env().unwrap().is_none() {
            panic!("D2R_GAME_FILES not set");
        }
        let mut src = ExtractedFolder::new(".").unwrap();
        let mut poses = BTreeMap::new();

        // 1. Chest armors: skin_scale(1.0) lifts the drop arc above Y=10 and lands centred on the drop point.
        for ent in [
            "data/hd/items/armor/armor/quilted_armor.json",
            "data/hd/items/armor/armor/leather_armor.json",
            "data/hd/items/armor/armor/breast_plate.json",
        ] {
            let app = Appearance::load_connected_ground(&mut src, ent, &mut poses).unwrap();
            assert!(app.connected_skin_duration.is_some(), "{ent}");
            let mut peak_y = f32::NEG_INFINITY;
            for step in 0..=DROP_STEPS {
                for m in app.models.drawable_meshes(step) {
                    let b = d2r_map::caster_bounds::raw20_world_aabb(&m.raw20, &app.local).unwrap();
                    peak_y = peak_y.max(b[1][1]);
                }
            }
            assert!(peak_y > 10.0, "{ent}: expected airborne flip peak Y > 10, got {peak_y}");
            let [cx, cz] = app.settled_center_xz;
            // breast_plate.json carries an authored TransformDefinitionComponent offset (~1.2 HD); before the
            // vertex_scale fix, armors landed 3.5+ HD off origin (quilted -3.53, breast_plate -3.52).
            assert!(cx.abs() < 1.5 && cz.abs() < 1.5, "{ent}: settled centre far off origin: [{cx}, {cz}]");
        }

        // 2. Gold large pile: settled_center_xz tracks the non-zero TransformDefinitionComponent offset.
        let gold = Appearance::load_connected_ground(&mut src, "data/hd/items/misc/gold/gold_large.json", &mut poses).unwrap();
        assert!(gold.settled_center_xz[0] < -0.5 && gold.settled_center_xz[1] > 0.2, "gold_large settled_center_xz={:?}", gold.settled_center_xz);

        // 3. Gleam anchor withheld while drop clip is in flight, emitted at settled centre once landed.
        let mut items = GroundItemActors::new(32);
        let t0 = Instant::now();
        items.sync(
            &[
                (1, GroundItemInput { code: "gld", table: None, ground_hd: [100., 200.], dropped: true, arrival: 1, gold: Some(500), origin_hd: None }),
                (2, GroundItemInput { code: "qui", table: None, ground_hd: [110., 210.], dropped: false, arrival: 1, gold: None, origin_hd: None }),
            ],
            t0,
        );
        for _ in 0..4 {
            items.realize(&mut src);
        }
        items.resolve_ground(&|_, _| Some(0.), t0 + Duration::from_millis(200));
        assert!(items.landed_item(1).is_none());
        let mid = items.placed_points();
        assert!(!mid.iter().any(|(k, _)| *k == 1), "freshly dropped gold must not gleam mid-air: {mid:?}");
        assert!(mid.iter().any(|(k, _)| *k == 2), "already-settled item gleams immediately: {mid:?}");
        items.resolve_ground(&|_, _| Some(0.), t0 + Duration::from_secs(2));
        let landed = items.placed_points();
        let (_, p1) = landed.iter().find(|(k, _)| *k == 1).expect("dropped gold gleams after landing");
        assert_eq!(items.landed_item(1), Some((1, *p1)));
        let [fx, _, fz] = crate::unit_ray::feet([100., 200.], 0.);
        assert!((p1[0] - (fx + gold.settled_center_xz[0])).abs() < 1e-3 && (p1[2] - (fz + gold.settled_center_xz[1])).abs() < 1e-3,
            "gold gleam anchor {:?} vs expected [{}, 0, {}]", p1, fx + gold.settled_center_xz[0], fz + gold.settled_center_xz[1]);
    }

    #[test]
    fn reset_clears_gleam_state_idempotently() {
        {
            let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
            let s = g.get_or_insert_with(|| State { loops: BTreeMap::new(), said: Default::default() });
            s.loops.insert(42, Loop { next: 999.0, serial: Some(7) });
            s.said.insert("on".into());
        }
        reset();
        reset();
        assert!(STATE.lock().unwrap_or_else(|e| e.into_inner()).is_none());
    }
}
