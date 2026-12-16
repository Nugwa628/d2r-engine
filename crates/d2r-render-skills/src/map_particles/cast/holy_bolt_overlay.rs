use super::{CasterPlan, Read, Result, clock};
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Spirals created and retained since start (test and receipt observation only).
static COUNTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

pub(super) fn counts() -> [u64; 2] {
    [COUNTS[0].load(Ordering::Relaxed), COUNTS[1].load(Ordering::Relaxed)]
}

const HOLY_BOLT_OVERLAY: &str = "cast_undead";
const HOLY_BOLT_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/cast_undead/fx_cast_undead.particles";
const CLASSIC_HZ: u32 = 25;

#[derive(Clone, Copy, Debug)]
struct OverlayTiming {
    /// Classic 25 Hz ticks until the overlay unlinks (`clock.updates(25) + 1`).
    updates_until_unlink: u64,
    /// Authentic overlay playback duration in seconds (`clock.owner_seconds()`).
    owner_seconds: f32,
}

#[derive(Default)]
struct Admission {
    /// Lowercased `overlay.txt` name -> authentic unlink span and playback duration.
    timings: BTreeMap<String, OverlayTiming>,
    /// `(owner_id, lowercased overlay name)` -> classic 25 Hz tick at which the active overlay unlinks.
    /// `owner_id = None` for the local Sorceress avatar, `Some(id)` for non-Sorceress local / other players.
    linked_until: BTreeMap<(Option<u32>, String), u64>,
}

static ADMISSION: Mutex<Admission> = Mutex::new(Admission {
    timings: BTreeMap::new(),
    linked_until: BTreeMap::new(),
});

/// Load authentic `overlay.txt` / `celheaders.dcx` durations for every planned caster overlay
/// (`ice_cast_3`, `fire_cast_2`, `light_cast_1`, `cast_undead`, `cast_poison`, `druid_cast`, etc.).
/// Retail D2R skips spawning a duplicate overlapping cast overlay on the same actor while its previous
/// cast overlay is still active, while the model's FCR cast animation governs next-cast cadence.
pub(super) fn load_all<'a>(read: Read<'_>, casters: impl IntoIterator<Item = &'a CasterPlan>) {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut loaded: BTreeMap<String, OverlayTiming> = BTreeMap::new();
    for caster in casters {
        let key = caster.overlay.to_ascii_lowercase();
        if key.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        match overlay_clock(read, &caster.overlay) {
            Ok(clock) => {
                // The completed record stays linked for one more classic update.
                loaded.insert(key, OverlayTiming {
                    updates_until_unlink: clock.updates(CLASSIC_HZ) + 1,
                    owner_seconds: clock.owner_seconds(),
                });
            }
            Err(error) => {
                if matches(caster) {
                    println!("906 cast Holy Bolt caster overlay re-entry WITHHELD ({error})");
                }
            }
        }
    }
    if let Ok(mut admission) = ADMISSION.lock() {
        admission.timings = loaded;
        admission.linked_until.clear();
    }
}

pub(super) fn matches(caster: &CasterPlan) -> bool {
    caster.overlay == HOLY_BOLT_OVERLAY && caster.program.eq_ignore_ascii_case(HOLY_BOLT_PROGRAM)
}

pub(super) fn clear() {
    if let Ok(mut admission) = ADMISSION.lock() {
        admission.linked_until.clear();
    }
}

impl Admission {
    fn start_for<T>(
        &mut self,
        tick: u64,
        owner: Option<u32>,
        overlay: &str,
        holy_bolt_tracked: bool,
        life_s: f32,
        create: impl FnOnce(f32) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let key = overlay.to_ascii_lowercase();
        let Some(&timing) = self.timings.get(&key) else {
            return create(life_s);
        };
        let slot = (owner, key);
        if let Some(&until) = self.linked_until.get(&slot) {
            let started_at = until.saturating_sub(timing.updates_until_unlink);
            if tick >= started_at && tick < until {
                if holy_bolt_tracked {
                    println!("906 cast Holy Bolt caster overlay retained at tick {tick} (unlinks at {until})");
                    COUNTS[1].fetch_add(1, Ordering::Relaxed);
                } else {
                    println!("906 cast caster overlay {overlay} retained at tick {tick} (unlinks at {until})");
                }
                return Ok(None);
            }
            // Expired or stale entry from an earlier clock epoch: remove before creating a fresh overlay.
            self.linked_until.remove(&slot);
        }
        // Drive the cast overlay by its authentic `overlay.txt` / `celheaders.dcx` duration (`owner_seconds`)
        // independently of the model's FCR cast-clip length (never cut short by FCR, never stretched by an unscaled HD clip).
        let effective_life_s = if timing.owner_seconds.is_finite() && timing.owner_seconds > 0.0 {
            timing.owner_seconds
        } else {
            life_s
        };
        let effect = create(effective_life_s)?;
        if effect.is_some() {
            if holy_bolt_tracked {
                COUNTS[0].fetch_add(1, Ordering::Relaxed);
                println!("906 cast Holy Bolt caster overlay created at tick {tick}");
            }
            self.linked_until.retain(|_, &mut u| u > tick);
            self.linked_until.insert(slot, tick.saturating_add(timing.updates_until_unlink));
        }
        Ok(effect)
    }
}

pub(super) fn start_for<T>(
    owner: Option<u32>,
    plan_skill: u32,
    caster: &CasterPlan,
    life_s: f32,
    create: impl FnOnce(f32) -> Result<Option<T>>,
) -> Result<Option<T>> {
    let holy_bolt_tracked = crate::skill_identity::retail(plan_skill)
        && plan_skill == crate::classfx::holy_bolt::ID
        && matches(caster);
    let now = clock(f64::NAN);
    if now.is_finite() && let Ok(mut admission) = ADMISSION.lock() {
        let tick = (now.max(0.0) * f64::from(CLASSIC_HZ) + 1e-6).floor() as u64;
        return admission.start_for(tick, owner, &caster.overlay, holy_bolt_tracked, life_s, create);
    }
    create(life_s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admission_with(entries: &[(&str, u64, f32)]) -> Admission {
        let mut a = Admission::default();
        for &(name, span, sec) in entries {
            a.timings.insert(name.to_ascii_lowercase(), OverlayTiming { updates_until_unlink: span, owner_seconds: sec });
        }
        a
    }

    #[test]
    fn overlapping_cast_overlays_skip_per_actor_and_overlay() {
        // Ice Blast (`ice_cast_3`: 16 frames + 1 unlink = 17 ticks = 680 ms):
        // At 10% FCR (12 ticks = 480 ms/cast, matching user's 60 FPS retail video):
        // casts at [0, 12, 24, 36, 48] -> overlays [true, false, true, false, true].
        let mut a = admission_with(&[("ice_cast_3", 17, 0.65), ("fire_cast_2", 17, 0.65)]);
        let outcomes_10fcr = [0, 12, 24, 36, 48].map(|tick| {
            a.start_for(tick, None, "ice_cast_3", false, 0.48, |life| {
                assert!(life >= 0.65, "overlay life must not be cut short by FCR ({life})");
                Ok(Some(()))
            }).unwrap().is_some()
        });
        assert_eq!(outcomes_10fcr, [true, false, true, false, true]);

        // At 105% FCR (8 ticks = 320 ms/cast): casts at [0, 8, 16, 24] -> [true, false, false, true].
        a.linked_until.clear();
        let outcomes_105fcr = [0, 8, 16, 24].map(|tick| {
            a.start_for(tick, None, "ice_cast_3", false, 0.32, |_| Ok(Some(()))).unwrap().is_some()
        });
        assert_eq!(outcomes_105fcr, [true, false, false, true]);

        // Different overlay (`fire_cast_2`) on same actor or same overlay on another actor (`Some(7)`) still plays.
        a.linked_until.clear();
        assert!(a.start_for(0, None, "ice_cast_3", false, 0.48, |_| Ok(Some(()))).unwrap().is_some());
        assert!(a.start_for(8, None, "ice_cast_3", false, 0.48, |_| Ok(Some(()))).unwrap().is_none());
        assert!(a.start_for(8, None, "fire_cast_2", false, 0.48, |_| Ok(Some(()))).unwrap().is_some());
        assert!(a.start_for(8, Some(7), "ice_cast_3", false, 0.48, |_| Ok(Some(()))).unwrap().is_some());
        assert!(a.start_for(12, Some(7), "ice_cast_3", false, 0.48, |_| Ok(Some(()))).unwrap().is_none());
    }

    #[test]
    fn holy_bolt_spiral_recovers_after_clock_reset_and_isolates_owners() {
        let mut a = admission_with(&[(HOLY_BOLT_OVERLAY, 17, 0.65)]);
        // Connected local Paladin (Some(1)) casting at 0% FCR (15 ticks): create / retain / create / retain.
        let zero_fcr = [0, 15, 30, 45].map(|tick| {
            a.start_for(tick, Some(1), HOLY_BOLT_OVERLAY, true, 0.60, |_| Ok(Some(()))).unwrap().is_some()
        });
        assert_eq!(zero_fcr, [true, false, true, false]);
        // A second Paladin (Some(2)) casting at tick 48 is independent of Paladin 1's active overlay.
        assert!(a.start_for(48, Some(2), HOLY_BOLT_OVERLAY, true, 0.36, |_| Ok(Some(()))).unwrap().is_some());
        // If the world clock restarts back to tick 0 without an explicit clear, stale future deadlines must not block spirals.
        assert!(a.start_for(0, Some(1), HOLY_BOLT_OVERLAY, true, 0.60, |_| Ok(Some(()))).unwrap().is_some());
        assert!(a.start_for(9, Some(1), HOLY_BOLT_OVERLAY, true, 0.36, |_| Ok(Some(()))).unwrap().is_none());
        assert!(a.start_for(18, Some(1), HOLY_BOLT_OVERLAY, true, 0.36, |_| Ok(Some(()))).unwrap().is_some());
    }

    #[test]
    #[ignore = "requires the installed Holy Bolt overlay metadata"]
    fn installed_holy_bolt_spiral_reentry() {
        let game = d2r_assets::gamefiles::require();
        let read = |p: &str| game.read(p).map_err(|error| error.to_string());
        let clock = overlay_clock(&read, HOLY_BOLT_OVERLAY).unwrap();
        assert_eq!(clock.updates(CLASSIC_HZ), 16);
        let mut overlay = admission_with(&[(HOLY_BOLT_OVERLAY, clock.updates(CLASSIC_HZ) + 1, clock.owner_seconds())]);
        let outcomes = [0, 10, 21, 59, 71, 82].map(|tick| {
            overlay.start_for(tick, None, HOLY_BOLT_OVERLAY, true, 0.5, |_| Ok(Some(()))).unwrap().is_some()
        });
        assert_eq!(outcomes, [true, false, true, true, false, true]);
        assert!(overlay.start_for::<()>(98, None, HOLY_BOLT_OVERLAY, true, 0.5, |_| panic!("completed but still linked")).unwrap().is_none());
        assert_eq!(overlay.start_for(99, None, HOLY_BOLT_OVERLAY, true, 0.5, |_| Ok(Some(1))).unwrap(), Some(1));

        overlay.linked_until.clear();
        assert!(overlay.start_for(100, None, HOLY_BOLT_OVERLAY, true, 0.5, |_| Ok(None::<()>)).unwrap().is_none());
        assert_eq!(overlay.start_for(100, None, HOLY_BOLT_OVERLAY, true, 0.5, |_| Ok(Some(2))).unwrap(), Some(2));
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_caster_overlays_match_retail_ice_blast_60fps() {
        let game = d2r_assets::gamefiles::require();
        let read = |p: &str| game.read(p).map_err(|error| error.to_string());
        let ice1 = overlay_clock(&read, "ice_cast_1").unwrap();
        let ice2 = overlay_clock(&read, "ice_cast_2").unwrap();
        let ice3 = overlay_clock(&read, "ice_cast_3").unwrap();
        let fire = overlay_clock(&read, "fire_cast_2").unwrap();
        let light = overlay_clock(&read, "light_cast_1").unwrap();
        let undead = overlay_clock(&read, "cast_undead").unwrap();
        assert_eq!(ice1.updates(CLASSIC_HZ), 15, "ice_cast_1 (Ice Blast) = 15 classic updates (+1 unlink = 16 ticks = 640 ms)");
        assert!(ice2.updates(CLASSIC_HZ) >= 14, "ice_cast_2 (Glacial Spike) updates={}", ice2.updates(CLASSIC_HZ));
        assert_eq!(ice3.updates(CLASSIC_HZ), 16, "ice_cast_3 (Blizzard) = 16 classic updates (+1 unlink = 17 ticks = 680 ms)");
        assert!(fire.updates(CLASSIC_HZ) >= 12, "fire_cast_2 updates={}", fire.updates(CLASSIC_HZ));
        assert_eq!(light.updates(CLASSIC_HZ), 10, "light_cast_1 = 10 classic updates (+1 unlink = 11 ticks = 440 ms)");
        assert_eq!(undead.updates(CLASSIC_HZ), 16, "cast_undead = 16 classic updates (+1 unlink = 17 ticks = 680 ms)");
    }

    /// Real-CASC cross-class OverlayClock + skip-if-playing verification across Fire (`fire_cast_2`),
    /// Lightning (`light_cast_1`), Cold (`ice_cast_1..3`), Paladin/Necro (`cast_undead`), Amazon (`cast_innersight`),
    /// Druid (`druid_fire_cast_1`, `druid_fire_cast_2`), Assassin (`psychic_hammer_curse`), and Barbarian (`warcry`).
    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_cross_class_overlay_clock_and_skip() {
        let game = d2r_assets::gamefiles::require();
        let read = |p: &str| game.read(p).map_err(|error| error.to_string());
        let cases: &[(&str, u64)] = &[
            ("fire_cast_1", 8),          // Sorceress Fire Bolt (105% FCR = 8t)
            ("fire_cast_2", 8),          // Sorceress Fire Ball (105% FCR = 8t)
            ("ice_cast_1", 8),           // Sorceress Ice Blast (105% FCR = 8t)
            ("light_cast_1", 8),         // Sorceress Lightning / Static (105% FCR = 8t)
            ("teleport", 8),             // Sorceress Teleport (105% FCR = 8t)
            ("cast_undead", 9),          // Paladin Holy Bolt (125% FCR = 9t)
            ("cast_innersight", 11),     // Amazon Inner Sight (152% FCR = 11t)
            ("druid_fire_cast_1", 10),   // Druid Firestorm/Molten Boulder (163% FCR = 10t)
            ("druid_fire_cast_2", 10),   // Druid Fissure/Volcano (163% FCR = 10t)
            ("psychic_hammer_curse", 9), // Assassin Psychic Hammer (174% FCR = 9t)
            ("warcry", 8),               // Barbarian War Cry (105% FCR = 8t)
        ];
        for &(name, fast_cycle_ticks) in cases {
            let clock = overlay_clock(&read, name).unwrap_or_else(|e| panic!("overlay_clock({name}): {e}"));
            let span = clock.updates(CLASSIC_HZ) + 1;
            let owner_s = clock.owner_seconds();
            assert!(span >= 2 && owner_s > 0.0, "{name}: span={span}, owner_s={owner_s}");
            let mut a = admission_with(&[(name, span, owner_s)]);
            // Cast 1 at tick 0 always spawns with authentic `owner_seconds` life.
            let c1 = a.start_for(0, Some(1), name, false, 0.25, |life| {
                assert!((life - owner_s).abs() < 1e-5, "{name}: expected owner_s={owner_s}, got {life}");
                Ok(Some(()))
            }).unwrap().is_some();
            assert!(c1, "{name}: cast 1 spawns");
            // Overlapping cast before unlink (`span - 1` or `fast_cycle_ticks` when `< span`) is skipped.
            let overlap_tick = fast_cycle_ticks.min(span - 1);
            let c_overlap = a.start_for(overlap_tick, Some(1), name, false, 0.25, |_| Ok(Some(()))).unwrap().is_some();
            assert!(!c_overlap, "{name}: overlapping cast at tick {overlap_tick} (< {span}) must skip");
            // Cast at or after `span` spawns cleanly again.
            let c_after = a.start_for(span, Some(1), name, false, 0.25, |_| Ok(Some(()))).unwrap().is_some();
            assert!(c_after, "{name}: cast at unlink tick {span} must spawn");
        }
    }
}
