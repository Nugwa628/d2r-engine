//! prep roof fade consumer, CPU part (root 10:35 / 12:17: "roof fade: STATIC first, wiki first, then the
//! consumer in my own module").
//!
//! Source: wiki `Technical/Roof fade` (public); STATIC: the FadeTarget
//! tick, the visual-box writer and the item builder's pass rewrite.
//! This module holds:
//! - the FadeTarget record of one entity, with the original f32 arithmetic of the tick: channel 0 with
//!   ease modes, the arrival test and the settle ramp `+0x1c` (CB2[21].z), plus channel 1 (default 1.0);
//! - the visual-box writer: target 0 while an INSIDE box carries the entity's targetId, else 1, restarting
//!   only when the target or the 0.5 s duration differ;
//! - targetId readers for the preset components (`FadeTargetComponent`, `VisualDataBoxDefinitionComponent`);
//! - the pass-mask rewrite of a fading Standard part.
//!
//! Draw-path use (the Standard passes) lives in the owners' files (hook notes). Here, nothing is drawn.
//! Evidence class of the arithmetic: STATIC, with CPU tests against the item-5 reference vectors.
use serde_json::Value;

/// Box-driven fade duration (the box writer stores 0.5).
pub const FADE_SECONDS: f32 = 0.5;
/// Settle duration after arriving at 1 (the tick stores 0.4f = 0x3ecccccd).
pub const SETTLE_SECONDS: f32 = f32::from_bits(0x3ecc_cccd);
/// The tolerance of the tick's arrival test when start == target: its constant was not read (UNRESOLVED).
/// The box writer never starts a ramp with start == target, so the box fade does not reach this branch.
/// FLT_EPSILON stands in for it, marked UNRESOLVED.
const ARRIVE_EPS: f32 = f32::EPSILON;

/// The FadeTarget record of one entity (component of 0x2c bytes). Field names follow the wiki page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeRecord {
    /// +0: channel 0 (box fade) current value.
    pub ch0: f32,
    /// +4: channel 1 (timed opacity action / empty slot); default 1.0; no box code writes it.
    pub ch1: f32,
    /// +0xc: ramp start.
    pub start: f32,
    /// +0x10: ramp target.
    pub target: f32,
    /// +0x14: ramp elapsed.
    pub elapsed: f32,
    /// +0x18: ramp duration (0 = idle).
    pub duration: f32,
    /// +0x1c: settle value = CB2[21].z (prop AO weight).
    pub settle: f32,
    /// +0x20: settle elapsed.
    pub settle_elapsed: f32,
    /// +0x24: settle duration (0 = idle).
    pub settle_duration: f32,
    /// +0x28: ease mode (0 linear, 1 cubic in, 2 cubic out, 3 cubic in-out; other = jump to target).
    pub mode: u8,
}
impl Default for FadeRecord {
    /// The emplace defaults: +0 = +4 = 1.0, start = target = 1.0, settle = 1.0, idle ramps, mode 0.
    fn default() -> Self {
        Self { ch0: 1., ch1: 1., start: 1., target: 1., elapsed: 0., duration: 0., settle: 1., settle_elapsed: 0., settle_duration: 0., mode: 0 }
    }
}

/// The ease of the tick (and of the timed opacity action): t in [0, 1].
pub fn ease(mode: u8, t: f32) -> Option<f32> {
    Some(match mode {
        0 => t,
        1 => t * t * t,
        2 => {
            let u = t - 1.;
            u * u * u + 1.
        }
        3 => {
            if t < 0.5 {
                t * 4. * t * t
            } else {
                let u = (t + t) - 2.;
                u * 0.5 * u * u + 1.
            }
        }
        _ => return None,
    })
}

impl FadeRecord {
    /// Instance opacity CB2[19].z = min(channel 0, channel 1).
    pub fn instance_fade(&self) -> f32 {
        self.ch0.min(self.ch1)
    }
    /// CB2[21].z.
    pub fn ao_weight(&self) -> f32 {
        self.settle
    }
    /// The part leaves its opaque passes while `instance_fade() < 1`.
    pub fn fading(&self) -> bool {
        self.instance_fade() < 1.
    }

    /// The visual-box writer for this entity: `inside` = an INSIDE box carries the entity's targetId
    /// (plain string equality). Restarts the ramp only when the value, target or duration differ.
    pub fn set_box_target(&mut self, inside: bool) {
        let to = if inside { 0. } else { 1. };
        if self.ch0 == to || (self.target == to && self.duration == FADE_SECONDS) {
            return;
        }
        self.start = self.ch0;
        self.target = to;
        self.elapsed = 0.;
        self.duration = FADE_SECONDS;
    }

    /// Immediately snap channel 0 to `value` (0.0 = fully faded, 1.0 = opaque) with idle ramp and settle state.
    /// Used when teleporting directly into or out of a roofed room or binding a window while already inside.
    pub fn snap_to(&mut self, value: f32) {
        let v = if value.is_finite() { value.clamp(0., 1.) } else { 1. };
        self.ch0 = v;
        self.start = v;
        self.target = v;
        self.elapsed = 0.;
        self.duration = 0.;
        self.mode = 0;
        self.settle = 1.;
        self.settle_elapsed = 0.;
        self.settle_duration = 0.;
    }

    /// One tick of `dt` seconds (the original order: channel-0 ramp, arrival, then settle).
    pub fn tick(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.) } else { 0. };
        if self.duration > 0. {
            self.elapsed += dt;
            let q = self.elapsed / self.duration;
            let t = if 0. > q { 0. } else if q > 1. { 1. } else { q };
            let (from, to) = (self.start, self.target);
            let v = match ease(self.mode, t) {
                Some(e) => (1. - e) * from + to * e,
                None => to,
            };
            self.ch0 = v;
            let arrived = if to > from {
                v >= to
            } else if from > to {
                to >= v
            } else {
                ARRIVE_EPS > (to - v).abs()
            };
            if arrived {
                self.elapsed = 0.;
                self.duration = 0.;
                self.mode = 0;
                if to >= 1. {
                    self.settle_elapsed = 0.;
                    self.settle_duration = SETTLE_SECONDS;
                }
            }
        }
        if self.settle_duration > 0. {
            self.settle_elapsed += dt;
            let q = self.settle_elapsed / self.settle_duration;
            let s = if 0. > q { 0. } else if q > 1. { 1. } else { q };
            // (1 - s) * 0 + s, as the tick computes it
            let v = (1. - s) * 0. + s;
            self.settle = v;
            if v == 1. {
                self.settle_elapsed = 0.;
                self.settle_duration = 0.;
            }
        }
    }
}

/// The `targetId` of an entity's `FadeTargetComponent`, if any.
pub fn fade_target_id(components: &[Value]) -> Option<&str> {
    components.iter().find(|c| c["type"] == "FadeTargetComponent").and_then(|c| c["targetId"].as_str())
}
/// The `targetId` of an entity's `VisualDataBoxDefinitionComponent`, if any.
pub fn box_target_id(components: &[Value]) -> Option<&str> {
    components.iter().find(|c| c["type"] == "VisualDataBoxDefinitionComponent").and_then(|c| c["targetId"].as_str())
}
/// `ghostShadows` of the entity's `ModelDefinitionComponent` (keep-shadow source: HYPOTHESIS).
pub fn ghost_shadows(components: &[Value]) -> Option<bool> {
    components.iter().find(|c| c["type"] == "ModelDefinitionComponent").and_then(|c| c["ghostShadows"].as_bool())
}

/// Standard pass keys of the fading rewrite.
pub const LAYER_DEPTH: u64 = 0x80_0000;
pub const WEIGHTED_COLOR: u64 = 0x100_0000;
pub const GHOST_DITHER: u64 = 0x2000_0000;
/// The material flag bit tested by the item builder (bit 3; Standard materials carry 0x8).
pub const FADE_MATERIAL_BIT: u32 = 0x8;

/// The item builder's pass mask of a part: unchanged unless the material flag bit is set and the
/// instance fade is below 1. keep-shadow keeps the shadow keys (0x2000 / 0x4000 / 0x8000 / 0x10000),
/// otherwise they are removed with the opaque keys.
pub fn pass_mask(mask: u64, material_flags: u32, fade: f32, keep_shadow: bool) -> u64 {
    if material_flags & FADE_MATERIAL_BIT == 0 || !(fade < 1.) {
        return mask;
    }
    let kept = if keep_shadow { mask & !7 } else { mask & 0xffff_ffff_fffe_1ff8 };
    kept | LAYER_DEPTH | WEIGHTED_COLOR | GHOST_DITHER
}

/// The fade records of the placed FadeTarget entities, each with its targetId. The host keeps the slot
/// [`Self::place`] returns and reads the record by it.
#[derive(Default)]
pub struct FadeSet {
    slots: Vec<Option<(String, FadeRecord)>>,
    free: Vec<usize>,
}
impl FadeSet {
    /// Emplace (default record) for a placed entity with a FadeTargetComponent.
    pub fn place(&mut self, target_id: &str) -> usize {
        self.insert(target_id, FadeRecord::default())
    }
    /// Emplace with an explicit starting channel-0 opacity (e.g. `0.0` when a window streams in while the hero is
    /// already inside its `VisualDataBox`).
    pub fn place_with_fade(&mut self, target_id: &str, initial_ch0: f32) -> usize {
        let mut r = FadeRecord::default();
        r.snap_to(initial_ch0);
        self.insert(target_id, r)
    }
    fn insert(&mut self, target_id: &str, record: FadeRecord) -> usize {
        let slot = self.free.pop().unwrap_or_else(|| {
            self.slots.push(None);
            self.slots.len() - 1
        });
        self.slots[slot] = Some((target_id.to_owned(), record));
        slot
    }
    /// Frees the slot; a later [`Self::place`] may return it again.
    pub fn remove(&mut self, slot: usize) {
        if self.slots.get_mut(slot).is_some_and(|s| s.take().is_some()) {
            self.free.push(slot);
        }
    }
    /// One frame: the box writer from the INSIDE boxes' targetIds, then the tick.
    pub fn frame(&mut self, inside_target_ids: &[&str], dt: f32) {
        for (id, r) in self.slots.iter_mut().flatten() {
            r.set_box_target(inside_target_ids.contains(&id.as_str()));
            r.tick(dt);
        }
    }
    /// Instant teleport transition: snap matching INSIDE targets to `0.0` (immediately faded so no opaque roof
    /// blocks the hero) and non-matching targets to `1.0` (restored cleanly without leaving vacated rooms open).
    pub fn snap_targets(&mut self, inside_target_ids: &[&str]) {
        for (id, r) in self.slots.iter_mut().flatten() {
            let target = if inside_target_ids.contains(&id.as_str()) { 0. } else { 1. };
            r.snap_to(target);
        }
    }
    pub fn get(&self, slot: usize) -> Option<&FadeRecord> {
        self.slots.get(slot)?.as_ref().map(|(_, r)| r)
    }
    pub fn target_id(&self, slot: usize) -> Option<&str> {
        self.slots.get(slot)?.as_ref().map(|(id, _)| id.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    /// Item-5 reference vectors: fade out from 1: dt 0.1 -> 0.8; +0.15 -> 0.5; arrive -> 0.0.
    #[test]
    fn fade_out_vectors() {
        let mut r = FadeRecord::default();
        r.set_box_target(true);
        r.tick(0.1);
        assert!(close(r.ch0, 0.8), "{}", r.ch0);
        r.set_box_target(true); // same target and duration: no restart
        r.tick(0.15);
        assert!(close(r.ch0, 0.5), "{}", r.ch0);
        r.tick(0.3);
        assert_eq!(r.ch0, 0.);
        assert_eq!((r.duration, r.elapsed, r.mode), (0., 0., 0));
        assert_eq!(r.settle, 1., "settle is not touched by a fade out");
        assert_eq!(r.settle_duration, 0.);
        assert!(r.fading());
    }

    /// Fade in from 0: dt 0.1 -> 0.2; arrive -> 1.0, settle 0.25 (0.1 / 0.4 in the arrival tick).
    #[test]
    fn fade_in_vectors_and_settle() {
        let mut r = FadeRecord { ch0: 0., start: 0., target: 0., ..Default::default() };
        r.set_box_target(false);
        r.tick(0.1);
        assert!(close(r.ch0, 0.2), "{}", r.ch0);
        assert_eq!(r.settle, 1.);
        r.tick(0.3);
        assert!(close(r.ch0, 0.8), "{}", r.ch0);
        r.tick(0.1);
        assert_eq!(r.ch0, 1.);
        assert!(close(r.settle, 0.25), "settle {}", r.settle);
        assert!(!r.fading());
        r.tick(0.1);
        r.tick(0.1);
        r.tick(0.1);
        assert_eq!(r.settle, 1.);
        assert_eq!((r.settle_duration, r.settle_elapsed), (0., 0.));
    }

    /// Leaving mid fade restarts the ramp from the current value; staying inside does not restart it.
    #[test]
    fn reversal_restarts_from_current() {
        let mut r = FadeRecord::default();
        r.set_box_target(true);
        r.tick(0.25);
        assert!(close(r.ch0, 0.5));
        r.set_box_target(false);
        assert_eq!((r.start, r.target, r.duration, r.elapsed), (r.ch0, 1., 0.5, 0.));
        r.tick(0.25);
        assert!(close(r.ch0, 0.75), "{}", r.ch0);
        // an idle record at its value is left alone
        let mut idle = FadeRecord::default();
        idle.set_box_target(false);
        assert_eq!(idle, FadeRecord::default());
    }

    #[test]
    fn ease_modes() {
        assert_eq!(ease(0, 0.3), Some(0.3));
        assert!(close(ease(1, 0.5).unwrap(), 0.125));
        assert!(close(ease(2, 0.5).unwrap(), 0.875));
        assert!(close(ease(3, 0.25).unwrap(), 0.0625));
        assert!(close(ease(3, 0.75).unwrap(), 0.9375));
        assert_eq!(ease(4, 0.5), None);
        // unknown mode jumps to the target in one tick
        let mut r = FadeRecord { mode: 7, ..Default::default() };
        r.set_box_target(true);
        r.mode = 7;
        r.tick(0.01);
        assert_eq!(r.ch0, 0.);
    }

    /// Channel 1 bounds the instance fade; channel 0 alone drives the box fade.
    #[test]
    fn instance_fade_is_min_of_channels() {
        let r = FadeRecord { ch0: 0.7, ch1: 0.4, ..Default::default() };
        assert_eq!(r.instance_fade(), 0.4);
        assert!(r.fading());
        assert!(!FadeRecord::default().fading());
    }

    #[test]
    fn pass_mask_rewrite() {
        let m = 0x1 | 0x2 | 0x4 | 0x2000 | 0x4000 | 0x40;
        assert_eq!(pass_mask(m, 0x8, 1.0, false), m, "not fading");
        assert_eq!(pass_mask(m, 0x0, 0.5, false), m, "material bit clear");
        assert_eq!(pass_mask(m, 0x8, 0.5, true), 0x2000 | 0x4000 | 0x40 | 0x2180_0000);
        assert_eq!(pass_mask(m, 0x8, 0.5, false), 0x40 | 0x2180_0000);
    }

    /// The cott2 preset rows: the box and the roof share targetId "1870059252".
    #[test]
    fn target_ids_from_components() {
        let roof = [json!({"type":"TransformDefinitionComponent"}), json!({"type":"FadeTargetComponent","targetId":"1870059252"}),
            json!({"type":"ModelDefinitionComponent","filename":"data/hd/env/model/act1/outdoors/act1_outdoors_cottages/roof02.model","shadowMask":1,"ghostShadows":false})];
        let vis = [json!({"type":"VisualDataBoxDefinitionComponent","priority":1,"targetId":"1870059252"})];
        assert_eq!(fade_target_id(&roof), Some("1870059252"));
        assert_eq!(box_target_id(&vis), fade_target_id(&roof));
        assert_eq!(ghost_shadows(&roof), Some(false));
        assert_eq!(fade_target_id(&vis), None);
        let mut set = FadeSet::default();
        let (roof, other) = (set.place("1870059252"), set.place("other"));
        set.frame(&["1870059252"], 0.25);
        assert!(close(set.get(roof).unwrap().ch0, 0.5));
        assert_eq!(set.get(other).unwrap().ch0, 1.);
        assert!(!set.get(other).unwrap().fading());
    }

    #[test]
    fn a_reused_slot_starts_with_a_fresh_record() {
        let mut set = FadeSet::default();
        let (a, b) = (set.place_with_fade("a", 0.), set.place("b"));
        set.remove(a);
        set.remove(a);
        assert!(set.get(a).is_none() && set.target_id(b) == Some("b"));
        assert_eq!(set.place("c"), a);
        assert_eq!((set.target_id(a), set.get(a).unwrap().ch0), (Some("c"), 1.));
        assert_ne!(set.place("d"), a, "a slot removed twice is handed out once");
    }

    #[test]
    fn teleport_snap_clears_roof_immediately_and_walking_out_restores_smoothly() {
        let mut set = FadeSet::default();
        let (a, b) = (set.place("cottage_a"), set.place("cottage_b"));
        // Instant teleport into cottage_a: immediately faded even with zero dt.
        set.snap_targets(&["cottage_a"]);
        assert_eq!(set.get(a).unwrap().instance_fade(), 0.);
        assert!(set.get(a).unwrap().fading());
        assert_eq!(set.get(b).unwrap().instance_fade(), 1.);
        // Window streaming in while hero is already inside cottage_a starts already faded.
        let late = set.place_with_fade("cottage_a", 0.);
        assert_eq!(set.get(late).unwrap().instance_fade(), 0.);
        // Walking back outside smoothly ramps back to 1.0 over 0.5 s and triggers the 0.4 s settle ramp.
        set.frame(&[], 0.25);
        assert!(close(set.get(a).unwrap().ch0, 0.5));
        assert!(close(set.get(late).unwrap().ch0, 0.5));
        set.frame(&[], 0.25);
        assert_eq!(set.get(a).unwrap().ch0, 1.);
        assert!(close(set.get(a).unwrap().ao_weight(), 0.25 / SETTLE_SECONDS));
        // Non-finite or negative dt never produces NaN or rewinds the ramp.
        let mut r = FadeRecord::default();
        r.set_box_target(true);
        r.tick(-0.2);
        r.tick(f32::NAN);
        assert_eq!(r.ch0, 1.);
    }
}
