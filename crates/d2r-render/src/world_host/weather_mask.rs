//! Smooth indoor/outdoor exterior weather masking for Acts I–V.
//!
//! `levels.txt` (`Rain = 1`) suppresses weather across dungeons, caves, tombs, and dry acts
//! (Acts II and IV), while enclosed Act roofs inside `Rain = 1` towns and wilderness areas
//! (Act I cottages/tents, Act III Kurast huts, Act V Harrogath buildings) are represented by
//! `VisualDataBoxDefinitionComponent` volumes (`enableInsideLighting` / roof `targetId`).
//!
//! This module attenuates active sky weather (`rain.particles` / `snow.particles`) smoothly in
//! lockstep with `MapEnvironment::indoor_roof_fade()` (0.5 s box fade) and suppresses weather
//! draws once fully indoors, restoring the preserved outdoor intensity smoothly on exit.
//! Off switch: `D2R_WEATHER_INDOOR_MASK=0`.

use crate::map_environment::MapEnvironment;
use crate::map_particles::{
    ParticleDraw, ParticleStreamer,
    rain::{INTENSITY_ATTR, RAIN_PROGRAM, RAIN_SERIAL_BASE, SNOW_PROGRAM},
};
use std::sync::Mutex;

/// Suppression weight threshold at or above which exterior weather draws are fully masked indoors.
pub const INDOOR_SUPPRESS_THRESHOLD: f32 = 0.98;
/// Maximum step rate (per second) for smooth weather visibility transitions across boundaries.
pub const WEATHER_MASK_FADE_RATE: f32 = 2.5;
/// Off switch environment variable (`0` disables indoor roof weather suppression).
pub const ENV: &str = "D2R_WEATHER_INDOOR_MASK";

pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// Deterministic CPU state tracking smooth exterior weather masking across indoor/outdoor
/// and town/wilderness transitions while preserving the underlying weather machine intensity.
#[derive(Clone, Debug, Default)]
pub struct WeatherMaskState {
    tracked_serial: Option<u64>,
    unmasked_intensity: f32,
    last_written: f32,
    /// Smoothed exterior visibility factor in `[0.0, 1.0]` (`1.0` = full outdoor, `0.0` = fully indoors).
    visibility: f32,
    initialized: bool,
    last_time: Option<f64>,
}

impl WeatherMaskState {
    /// Resets tracked instance and smoothing state (e.g. on act change / scene teardown).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Computes the next smoothed exterior visibility in `[0.0, 1.0]` given the current
    /// `indoor_roof_fade` (`0.0` outdoors .. `1.0` fully under an enclosed roof) and clock `now`.
    pub fn step_visibility(&mut self, indoor_roof_fade: f32, now: f64) -> f32 {
        let clamped_indoor = if indoor_roof_fade.is_finite() {
            indoor_roof_fade.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let target = 1.0 - clamped_indoor;
        if !self.initialized {
            self.visibility = target;
            self.initialized = true;
            if now.is_finite() {
                self.last_time = Some(now);
            }
            return self.visibility;
        }
        let dt = match self.last_time {
            Some(prev) if now.is_finite() && prev.is_finite() && now > prev => (now - prev).min(1.0) as f32,
            _ => 0.0,
        };
        if now.is_finite() {
            self.last_time = Some(now);
        }
        if dt <= 0.0 {
            self.visibility = target;
        } else {
            let max_delta = dt * WEATHER_MASK_FADE_RATE;
            let diff = target - self.visibility;
            if diff.abs() <= max_delta {
                self.visibility = target;
            } else {
                self.visibility = (self.visibility + diff.signum() * max_delta).clamp(0.0, 1.0);
            }
        }
        self.visibility
    }

    /// Resolves the masked weather intensity for an active weather instance `serial` whose current
    /// host attribute reads `current_attr`. Preserves the underlying unmasked intensity when the
    /// weather phase holds constant (`Phase::Full`) so exiting a roof restores full rain/snow cleanly.
    pub fn resolve_intensity(
        &mut self,
        serial: u64,
        current_attr: f32,
        indoor_roof_fade: f32,
        now: f64,
    ) -> f32 {
        let current = if current_attr.is_finite() {
            current_attr.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.tracked_serial != Some(serial) || (current - self.last_written).abs() > 1e-5 {
            self.tracked_serial = Some(serial);
            self.unmasked_intensity = current;
        }
        let vis = self.step_visibility(indoor_roof_fade, now);
        let effective = (self.unmasked_intensity * vis).clamp(0.0, 1.0);
        self.last_written = effective;
        effective
    }

    /// True when exterior weather draws should be suppressed (fully indoors / under an enclosed roof).
    pub fn should_suppress_draws(&self) -> bool {
        self.initialized && (1.0 - self.visibility) >= INDOOR_SUPPRESS_THRESHOLD
    }

    /// Current smoothed exterior visibility factor (`1.0` outdoors, `0.0` indoors).
    pub fn visibility(&self) -> f32 {
        if self.initialized { self.visibility } else { 1.0 }
    }
}

static STATE: Mutex<WeatherMaskState> = Mutex::new(WeatherMaskState {
    tracked_serial: None,
    unmasked_intensity: 0.0,
    last_written: 0.0,
    visibility: 1.0,
    initialized: false,
    last_time: None,
});

/// Clears global indoor weather mask state on act / scene creation.
pub fn reset() {
    if let Ok(mut g) = STATE.lock() {
        g.reset();
    }
}

fn is_weather_instance(serial: u64, key: &str) -> bool {
    serial >= RAIN_SERIAL_BASE && (key == RAIN_PROGRAM || key == SNOW_PROGRAM)
}

/// Applies indoor-roof weather attenuation using a pre-sampled `MapEnvironment::indoor_roof_fade()`.
pub(crate) fn before_select_with(p_streamer: &mut ParticleStreamer, indoor_roof_fade: f32, now: f64) -> bool {
    if !on() {
        return false;
    }
    let Ok(mut st) = STATE.lock() else { return false };
    let active_serial = p_streamer
        .instances
        .iter()
        .find(|(serial, inst)| is_weather_instance(**serial, &inst.key))
        .map(|(&serial, _)| serial);
    let Some(serial) = active_serial else {
        st.tracked_serial = None;
        st.step_visibility(indoor_roof_fade, now);
        return st.should_suppress_draws();
    };
    if let Some(sim) = p_streamer.native.as_mut().and_then(|n| n.sims.get_mut(&serial)) {
        let current = sim.inst.host_float(INTENSITY_ATTR).unwrap_or(0.0);
        let effective = st.resolve_intensity(serial, current, indoor_roof_fade, now);
        if (effective - current).abs() > 1e-6 {
            let _ = sim.inst.set_host_float(INTENSITY_ATTR, effective);
        }
    } else {
        st.step_visibility(indoor_roof_fade, now);
    }
    st.should_suppress_draws()
}

/// Applies smooth indoor-roof intensity attenuation to any active weather instance in `p_streamer`
/// right after `mp::rain::frame_hook_at` and before `p_streamer.select`.
/// Returns `true` when weather draws should be suppressed for this frame.
pub fn before_select(p_streamer: &mut ParticleStreamer, env: &MapEnvironment, now: f64) -> bool {
    if !on() {
        return false;
    }
    before_select_with(p_streamer, env.indoor_roof_fade(), now)
}

/// Removes active sky-weather particle draws while the hero is fully inside an enclosed roof.
pub fn filter_draws(p_streamer: &ParticleStreamer, draws: &mut Vec<ParticleDraw>, suppress: bool) {
    if !suppress {
        return;
    }
    draws.retain(|d| {
        p_streamer
            .instances
            .get(&d.instance)
            .is_none_or(|inst| !is_weather_instance(d.instance, &inst.key))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outdoor_weather_preserves_full_intensity_and_draws() {
        let mut st = WeatherMaskState::default();
        let eff = st.resolve_intensity(RAIN_SERIAL_BASE, 0.75, 0.0, 10.0);
        assert!((eff - 0.75).abs() < 1e-6);
        assert!(!st.should_suppress_draws());
        // Constant weather phase on next frame keeps exact intensity.
        let eff2 = st.resolve_intensity(RAIN_SERIAL_BASE, eff, 0.0, 10.1);
        assert!((eff2 - 0.75).abs() < 1e-6);
        assert!(!st.should_suppress_draws());
    }

    #[test]
    fn enclosed_roof_smoothly_fades_weather_out_and_back_in_preserving_unmasked_peak() {
        let mut st = WeatherMaskState::default();
        // Start outdoors in full snow/rain at intensity 0.8.
        let out = st.resolve_intensity(RAIN_SERIAL_BASE, 0.8, 0.0, 1.0);
        assert!((out - 0.8).abs() < 1e-6);

        // Walk under an enclosed roof (box fade ramps 0 -> 1 over 0.5 s in 0.1 s steps).
        let mut cur = out;
        let mut prev = cur;
        for step in 1..=5 {
            let t = 1.0 + step as f64 * 0.1;
            let indoor = (step as f32 * 0.2).min(1.0);
            cur = st.resolve_intensity(RAIN_SERIAL_BASE, cur, indoor, t);
            assert!(cur <= prev + 1e-6, "step {step} must monotonically fade out: {cur} vs {prev}");
            prev = cur;
        }
        // Finish smoothing settle indoors.
        cur = st.resolve_intensity(RAIN_SERIAL_BASE, cur, 1.0, 2.0);
        assert!(cur < 1e-4, "fully indoors intensity must reach 0: {cur}");
        assert!(st.should_suppress_draws(), "fully indoors must suppress weather draws");

        // Exit roof back outdoors (box fade ramps 1 -> 0 over 0.5 s): original 0.8 intensity restores smoothly.
        let mut prev = cur;
        for step in 1..=6 {
            let t = 2.0 + step as f64 * 0.1;
            let indoor = (1.0 - step as f32 * 0.2).max(0.0);
            cur = st.resolve_intensity(RAIN_SERIAL_BASE, cur, indoor, t);
            assert!(cur >= prev - 1e-6, "exit step {step} must monotonically fade in: {cur} vs {prev}");
            prev = cur;
        }
        cur = st.resolve_intensity(RAIN_SERIAL_BASE, cur, 0.0, 3.0);
        assert!((cur - 0.8).abs() < 1e-5, "outdoor intensity 0.8 must restore cleanly, got {cur}");
        assert!(!st.should_suppress_draws());
    }

    #[test]
    fn weather_mask_guards_non_finite_inputs_and_resets_cleanly() {
        let mut st = WeatherMaskState::default();
        let eff = st.resolve_intensity(RAIN_SERIAL_BASE, f32::NAN, f32::NAN, f64::NAN);
        assert!(eff.is_finite() && eff == 0.0);
        let eff2 = st.resolve_intensity(RAIN_SERIAL_BASE + 1, 0.5, 1.0, 5.0);
        assert!(eff2.is_finite());
        st.reset();
        assert_eq!(st.visibility(), 1.0);
        assert!(!st.should_suppress_draws());
    }
}
