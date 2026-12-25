//! reset: the cast side of the viewer's reset key.
//!
//! AUTHORED TEST FEATURE: the game has no such key. Reset clears skill states including
//! Thunder Storm, Energy Shield and the ice armors. Nothing here changes how a skill looks
//! or plays; it ends what is running through the removal paths that already exist:
//! - every running cast instance (missiles, ground units, caster overlays, state overlays of every castapi state
//!   skill, hit effects) is ended with the hardKillOnDestroy path (`CastFx::hard_kill`): hidden now, its
//!   lifecycle End event goes out at the next `select` (sound stops the unit's TravelSound there) and the
//!   instance, its records and its light input are dropped there;
//! - every running ticker (Thunder Storm strikes, Blizzard shards, state hit watches, Hydra AI, ...) is dropped as a
//!   recast drops it (cast hook `clear_tickers`);
//! - the carried Thunder Storm state clock goes back to "no state up" (sorclight hook `reset_run`) and the
//!   states.txt group holders are forgotten ([`super::state::reset_groups`]), so the next cast is a fresh cast;
//! - the castapi queues of this frame are emptied (unit hits, cast life / hit / summon notes, scheduled
//!   lightning hits and knockbacks, new Hydra heads and DiabPrison units), so nothing from before the key starts
//!   after it. The missile event queue is kept: the End events of the ended units must reach sound.
//!
//! The viewer side (`map-viewer/scene/reset.rs`) adds the Hydra heads, DiabPrison units, monsters, EXP orbs
//! and cast voices.
use crate::map_particles::ParticleStreamer;
use std::collections::BTreeMap;

/// What the cast side ended (console line, audit).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CastReset {
    /// Running instances ended, per skill label (`CastReport::skill`).
    pub instances: BTreeMap<String, usize>,
    /// The castapi state skills (a recast replaces the running state) with their running instances ended.
    pub states: Vec<String>,
    /// Running tickers dropped (skill names).
    pub tickers: Vec<String>,
    /// The Thunder Storm state clock was up.
    pub storm_state: bool,
    /// states.txt group holders forgotten.
    pub groups: usize,
    /// Queued notes dropped: (queue, count), only non-empty queues.
    pub queues: Vec<(&'static str, usize)>,
    /// Run + casts pressed before the key whose release tick was still due (runcast), dropped.
    pub waits: usize,
}

impl CastReset {
    pub fn ended(&self) -> usize {
        self.instances.values().sum()
    }
    /// One console line.
    pub fn line(&self) -> String {
        let inst: Vec<String> = self.instances.iter().map(|(k, n)| format!("{k} x{n}")).collect();
        let q: Vec<String> = self.queues.iter().map(|(k, n)| format!("{k} {n}")).collect();
        format!(
            "{} running cast instance(s) ended by hardKillOnDestroy [{}]; states off: [{}]; {} ticker(s) dropped [{}]; Thunder Storm state clock {}; {} states.txt group holder(s) forgotten; queued notes dropped: [{}]; {} run + cast release(s) still due dropped",
            self.ended(),
            inst.join(", "),
            self.states.join(", "),
            self.tickers.len(),
            self.tickers.join(", "),
            if self.storm_state { "was up, now down" } else { "down" },
            self.groups,
            q.join(", "),
            self.waits
        )
    }
}

/// The castapi state skills: registry entries whose recast replaces the running state ([`super::CastSkill::replaces_running`]):
/// Energy Shield, the three armors, Enchant, Thunder Storm, and any state skill registered later. The reset itself
/// ends every running instance; this walk only names the states in the console line and the test.
pub fn state_skills() -> Vec<u32> {
    let mut v: Vec<u32> = super::REGISTRY.iter().filter(|k| k.replaces_running().is_some()).map(|k| k.id()).collect();
    v.sort_unstable();
    v
}

/// Drop this frame's castapi queues (not the missile events: their End events stop sounds).
pub fn drain_queues() -> Vec<(&'static str, usize)> {
    let counts = [
        ("unit hits", crate::map_particles::hitend::take_unit_hits().len()),
        ("mod missile hits", super::take_strikes().len()),
        ("unseen missiles", crate::map_particles::generic::flight::clear_unseen()),
        ("cast life notes", super::take_life_events().len()),
        ("cast hit notes", super::take_hit_events().len()),
        ("summon notes", super::take_summon_events().len()),
        ("scheduled lightning hits", super::units::take_due(None).len()),
        ("knockback requests", super::units::take_knockbacks().len()),
        ("new Hydra heads", super::hydra::take_heads().len()),
        ("new DiabPrison units", super::diabprison::take_prisons().len()),
        ("queued model missiles", super::modelmissile::drain_queued()),
    ];
    counts.into_iter().filter(|(_, n)| *n > 0).collect()
}

/// The cast side of the reset key on the streamer `s` (frame thread).
pub fn reset_casts(s: &mut ParticleStreamer) -> CastReset {
    let states: Vec<String> = {
        let named = crate::map_particles::cast::skill_names(&state_skills());
        let names: Vec<String> = s.casts.iter().filter(|f| !f.report.finished).map(|f| f.report.skill.trim_end_matches(" caster").to_string()).filter(|n| named.contains(n)).collect();
        let mut n = names;
        n.sort();
        n.dedup();
        n
    };
    let mut instances = BTreeMap::new();
    for f in s.casts.iter_mut().filter(|f| !f.report.finished) {
        *instances.entry(f.report.skill.clone()).or_insert(0) += 1;
        f.hard_kill();
    }
    crate::map_units::enchant::note_reset(); // CL1.skill-52: the Enchant stats end with the state
    crate::map_particles::cast::clear_cast_overlays(); // ord26 addendum: clear overlapping cast-overlay guards
    CastReset {
        instances,
        states,
        tickers: crate::map_particles::cast::clear_tickers(),
        storm_state: super::casteronly::reset_run(),
        groups: super::state::reset_groups(),
        queues: drain_queues(),
        waits: crate::runcast::clear_waits(),
    }
}

/// Running cast work left (audit after the key): (cast instances, instances offering a light, tickers, run + cast
/// releases still due).
pub fn cast_left(s: &ParticleStreamer) -> (usize, usize, usize, usize) {
    let live = s.casts.iter().filter(|f| !f.report.finished);
    let lights = s.casts.iter().filter(|f| !f.report.finished && f.light_input().is_some()).count();
    (live.count(), lights, crate::map_particles::cast::tickers(), crate::runcast::waits())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state walk includes Thunder Storm, Energy Shield, the ice armors
    /// and Enchant; missiles are not states.
    #[test]
    fn state_walk_names_the_user_states() {
        let v = state_skills();
        for id in [40, 50, 52, 57, 58, 60] {
            assert!(v.contains(&id), "state skill {id} missing from {v:?}");
        }
        for id in [36, 39, 45, 59, 64] {
            assert!(!v.contains(&id), "{id} is not a state skill");
        }
    }

    /// RK1: queued notes from before the key are gone after it (a hit, a summon and a scheduled hit pushed now).
    #[test]
    fn queues_are_empty_after_the_key() {
        use crate::map_particles::castapi as api;
        let _mm_lock = super::super::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        api::push_summon(api::SummonEvent { skill: 62, monstats: "hydra1".into(), hd_dir: "hydra".into(), world: [0.0; 3], clips: Vec::new() });
        let _ = drain_queues();
        assert!(api::take_summon_events().is_empty());
        assert!(api::units::take_due(None).is_empty());
        assert!(api::hydra::take_heads().is_empty());
        assert!(drain_queues().is_empty(), "nothing left to drop");
    }

    /// RK1: the group holders are forgotten: after the key no cast holds a states.txt group, so the hit watch of a
    /// new cast is its group's holder again.
    #[test]
    fn group_holders_are_forgotten() {
        let old = super::super::state::take_group(9_999);
        assert!(super::super::state::holds_group(9_999, old));
        assert!(super::super::state::reset_groups() >= 1);
        let new = super::super::state::take_group(9_999);
        assert!(super::super::state::holds_group(9_999, new));
        assert!(!super::super::state::holds_group(9_999, old));
    }

    /// RK1 open difference closed: a run + cast pressed before the key whose release tick is still due does not
    /// release after the key.
    #[test]
    fn due_release_is_dropped_by_the_key() {
        use crate::map_avatar::{AvatarId, PendingCast};
        let _queue = crate::runcast::WAIT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let c = PendingCast { avatar: AvatarId::Sorceress, skill: 39, origin: [0.0; 3], target: [0.0, 0.0, 30.0], release_delay_s: 0.3 };
        crate::runcast::wait(c, 10.0, 0.3);
        assert!(crate::runcast::waits() >= 1);
        assert!(crate::runcast::clear_waits() >= 1);
        assert_eq!(crate::runcast::waits(), 0);
        assert!(crate::runcast::due(11.0, |_| [0.0; 3]).is_empty(), "nothing releases after the key");
    }
}
