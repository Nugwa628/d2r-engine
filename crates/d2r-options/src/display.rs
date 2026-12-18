//! Display pipeline preferences and Legacy Video Options persistence.
//!
//! Keeps fullscreen style, resolution scaling (`50%..=200%`), background
//! framerate cap, and all Legacy Video Options (Resolution, Emulation,
//! Blended Shadows, Lighting Quality, Legacy Gamma/Contrast, and the `G`
//! legacy-mode toggle) strictly isolated from HD display settings (`video.gamma_hd`,
//! `video.sharpening`, `video.graphics_preset`, `video.window_mode`).

use crate::{video, Def, Kind, Store};
use serde_json::{json, Value};

/// Permanent document keys for display-mode extensions and Legacy Video Options.
pub mod ids {
    /// Fullscreen style when `video.window_mode` is `"fullscreen"`: `"borderless"` or `"exclusive"`.
    pub const FULLSCREEN_STYLE: &str = "display.fullscreen_style";
    /// Internal render resolution scale percentage (`50..=200`, default `100`).
    pub const RESOLUTION_SCALE: &str = "display.resolution_scale";
    /// Unfocused/background framerate cap (`0` = uncapped, `1..=300`, default `30`).
    pub const BACKGROUND_FRAMERATE_CAP: &str = "display.background_framerate_cap";
    /// Persisted `G` legacy graphics toggle preference (guarded; never clobbers HD calibration).
    pub const LEGACY_ACTIVE: &str = "display.legacy_active";
    /// Legacy Video Options: classic resolution (`"640x480"` or `"800x600"`).
    pub const LEGACY_RESOLUTION: &str = "display.legacy_resolution";
    /// Legacy Video Options: widescreen 16:9 toggle (`true` = 16:9, `false` = 4:3 pillarbox).
    pub const LEGACY_WIDESCREEN: &str = "display.legacy_widescreen";
    /// Legacy Video Options: emulation mode (`"none"`, `"glide"`, `"glide-resurrected"`, `"gdi"`).
    pub const LEGACY_EMULATION: &str = "display.legacy_emulation";
    /// Legacy Video Options: blended shadows toggle (`true` / `false`).
    pub const LEGACY_BLENDED_SHADOWS: &str = "display.legacy_blended_shadows";
    /// Legacy Video Options: classic 2D lighting quality (`"low"`, `"medium"`, `"high"`).
    pub const LEGACY_LIGHTING_QUALITY: &str = "display.legacy_lighting_quality";
    /// Legacy Video Options: classic 2D gamma (`55..=255`, default `155`).
    pub const LEGACY_GAMMA: &str = "display.legacy_gamma";
    /// Legacy Video Options: classic 2D contrast (`0..=100`, default `100`).
    pub const LEGACY_CONTRAST: &str = "display.legacy_contrast";
}

/// Supported fullscreen styles when `video.window_mode == "fullscreen"`.
pub const FULLSCREEN_STYLE: &[&str] = &["borderless", "exclusive"];

/// Supported resolution scaling bounds (`50%..=200%`).
pub const RESOLUTION_SCALE_MIN: i64 = 50;
pub const RESOLUTION_SCALE_MAX: i64 = 200;
pub const RESOLUTION_SCALE_DEFAULT: i64 = 100;

/// Supported background framerate cap bounds (`0` = uncapped, `1..=300`, default `30`).
pub const BACKGROUND_FRAMERATE_CAP_MIN: i64 = 0;
pub const BACKGROUND_FRAMERATE_CAP_MAX: i64 = 300;
pub const BACKGROUND_FRAMERATE_CAP_DEFAULT: i64 = 30;

/// Legacy Video Options allowed word sets and bounds (matching original descriptor ranges).
pub const LEGACY_RESOLUTION: &[&str] = &["640x480", "800x600"];
pub const LEGACY_EMULATION: &[&str] = &["none", "glide", "glide-resurrected", "gdi"];
pub const LEGACY_LIGHTING_QUALITY: &[&str] = &["low", "medium", "high"];
pub const LEGACY_GAMMA_MIN: i64 = 55;
pub const LEGACY_GAMMA_MAX: i64 = 255;
pub const LEGACY_GAMMA_DEFAULT: i64 = 155;
pub const LEGACY_CONTRAST_MIN: i64 = 0;
pub const LEGACY_CONTRAST_MAX: i64 = 100;
pub const LEGACY_CONTRAST_DEFAULT: i64 = 100;
/// Environment variable overriding legacy aspect mode for the current run.
pub const LEGACY_ASPECT_ENV: &str = "D2R_LEGACY_ASPECT";

/// Parses a case-insensitive `D2R_LEGACY_ASPECT` value into whether widescreen mode is enabled.
pub fn parse_legacy_aspect_env(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "4x3" | "4:3" | "pillarbox" | "pillarbox4x3" | "off" | "false" | "0" => Some(false),
        "widescreen" | "fit" | "16x9" | "16:9" | "stretch" | "on" | "true" | "1" => Some(true),
        _ => None,
    }
}

/// Window mode combining `video.window_mode` and `display.fullscreen_style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Windowed,
    BorderlessFullscreen,
    ExclusiveFullscreen,
}

impl WindowMode {
    /// Reads the combined window mode from the store.
    pub fn from_store(s: &Store) -> Self {
        if s.get(video::ids::WINDOW_MODE).as_str() != Some("fullscreen") {
            return Self::Windowed;
        }
        match s.get(ids::FULLSCREEN_STYLE).as_str() {
            Some("exclusive") => Self::ExclusiveFullscreen,
            _ => Self::BorderlessFullscreen,
        }
    }

    pub fn is_fullscreen(self) -> bool {
        !matches!(self, Self::Windowed)
    }

    /// The `video.window_mode` word for this mode.
    pub fn video_word(self) -> &'static str {
        if self.is_fullscreen() { "fullscreen" } else { "windowed" }
    }

    /// Toggles between Windowed and the preferred fullscreen style (for `Alt+Enter`).
    pub fn toggled(self, preferred_fullscreen_style: &str) -> Self {
        if self.is_fullscreen() {
            Self::Windowed
        } else if preferred_fullscreen_style == "exclusive" {
            Self::ExclusiveFullscreen
        } else {
            Self::BorderlessFullscreen
        }
    }
}

/// Persists `video.window_mode` cleanly without committing unrelated pending Options edits.
pub fn save_window_mode(s: &mut Store, mode: WindowMode) -> Result<(), String> {
    s.save_option(video::ids::WINDOW_MODE, Value::from(mode.video_word()))?;
    if matches!(mode, WindowMode::BorderlessFullscreen | WindowMode::ExclusiveFullscreen) {
        let style = if mode == WindowMode::ExclusiveFullscreen { "exclusive" } else { "borderless" };
        s.save_option(ids::FULLSCREEN_STYLE, Value::from(style))?;
    }
    Ok(())
}

/// Persists only the `G` legacy toggle flag without disturbing pending Options edits or HD settings.
/// Returns the resulting active state; when `allowed` is false, leaves the store unchanged.
pub fn toggle_legacy_mode(s: &mut Store, allowed: bool) -> Result<bool, String> {
    let current = s.get_bool(ids::LEGACY_ACTIVE);
    if !allowed {
        return Ok(current);
    }
    let next = !current;
    s.save_option(ids::LEGACY_ACTIVE, Value::Bool(next))?;
    Ok(next)
}

/// Retail legacy 2D gamma curve: `1.2 * (1 - g/255) + 3.2 * (g/255)` for clamped `55..=255`.
/// Does not affect HD `GammaHD`.
pub fn legacy_gamma_curve(raw: i32) -> f32 {
    let g = raw.clamp(LEGACY_GAMMA_MIN as i32, LEGACY_GAMMA_MAX as i32) as f32 / 255.0;
    1.2 * (1.0 - g) + 3.2 * g
}

/// Retail legacy 2D contrast curve: `0.75 * (1 - c/100) + 1.25 * (c/100)` for clamped `0..=100`.
/// Does not affect HD display constants.
pub fn legacy_contrast_curve(raw: i32) -> f32 {
    let c = raw.clamp(LEGACY_CONTRAST_MIN as i32, LEGACY_CONTRAST_MAX as i32) as f32 / 100.0;
    0.75 * (1.0 - c) + 1.25 * c
}

/// Retail legacy 2D palette channel transform:
/// `clamp(x^(1/gamma) * contrast + 0.5 * (1 - contrast), 0, 1)^gamma`, finite-guarded.
pub fn legacy_palette_channel(x: f32, gamma_raw: i32, contrast_raw: i32) -> f32 {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 };
    let gamma = legacy_gamma_curve(gamma_raw);
    let contrast = legacy_contrast_curve(contrast_raw);
    let linear = (x.powf(1.0 / gamma) * contrast + 0.5 * (1.0 - contrast)).clamp(0.0, 1.0);
    linear.powf(gamma).clamp(0.0, 1.0)
}

/// Complete snapshot of Legacy Video Options, clamped to valid ranges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyVideoOptions {
    pub active: bool,
    pub resolution: String,
    pub widescreen: bool,
    pub emulation: String,
    pub blended_shadows: bool,
    pub lighting_quality: String,
    pub gamma: i32,
    pub contrast: i32,
}

impl Default for LegacyVideoOptions {
    fn default() -> Self {
        Self {
            active: false,
            resolution: "800x600".into(),
            widescreen: true,
            emulation: "glide".into(),
            blended_shadows: true,
            lighting_quality: "high".into(),
            gamma: LEGACY_GAMMA_DEFAULT as i32,
            contrast: LEGACY_CONTRAST_DEFAULT as i32,
        }
    }
}

impl LegacyVideoOptions {
    /// Clamps every field to its valid retail bounds and known word sets.
    pub fn clamped(self) -> Self {
        let resolution = LEGACY_RESOLUTION
            .iter()
            .copied()
            .find(|w| *w == self.resolution)
            .unwrap_or("800x600")
            .to_owned();
        let emulation = LEGACY_EMULATION
            .iter()
            .copied()
            .find(|w| *w == self.emulation)
            .unwrap_or("glide")
            .to_owned();
        let lighting_quality = LEGACY_LIGHTING_QUALITY
            .iter()
            .copied()
            .find(|w| *w == self.lighting_quality)
            .unwrap_or("high")
            .to_owned();
        Self {
            active: self.active,
            resolution,
            widescreen: self.widescreen,
            emulation,
            blended_shadows: self.blended_shadows,
            lighting_quality,
            gamma: self.gamma.clamp(LEGACY_GAMMA_MIN as i32, LEGACY_GAMMA_MAX as i32),
            contrast: self.contrast.clamp(LEGACY_CONTRAST_MIN as i32, LEGACY_CONTRAST_MAX as i32),
        }
    }

    /// Reads all Legacy Video Options from `s`.
    pub fn from_store(s: &Store) -> Self {
        Self {
            active: s.get_bool(ids::LEGACY_ACTIVE),
            resolution: s.get(ids::LEGACY_RESOLUTION).as_str().unwrap_or("800x600").to_owned(),
            widescreen: s.get(ids::LEGACY_WIDESCREEN).as_bool().unwrap_or(true),
            emulation: s.get(ids::LEGACY_EMULATION).as_str().unwrap_or("glide").to_owned(),
            blended_shadows: s.get_bool(ids::LEGACY_BLENDED_SHADOWS),
            lighting_quality: s.get(ids::LEGACY_LIGHTING_QUALITY).as_str().unwrap_or("high").to_owned(),
            gamma: s.get_i64(ids::LEGACY_GAMMA) as i32,
            contrast: s.get_i64(ids::LEGACY_CONTRAST) as i32,
        }
        .clamped()
    }

    /// Writes all clamped Legacy Video Options into `s` without touching any HD `video.*` key.
    pub fn apply_to_store(&self, s: &mut Store) {
        let c = self.clone().clamped();
        s.set(ids::LEGACY_ACTIVE, Value::Bool(c.active));
        s.set(ids::LEGACY_RESOLUTION, Value::from(c.resolution));
        s.set(ids::LEGACY_WIDESCREEN, Value::Bool(c.widescreen));
        s.set(ids::LEGACY_EMULATION, Value::from(c.emulation));
        s.set(ids::LEGACY_BLENDED_SHADOWS, Value::Bool(c.blended_shadows));
        s.set(ids::LEGACY_LIGHTING_QUALITY, Value::from(c.lighting_quality));
        s.set(ids::LEGACY_GAMMA, Value::from(i64::from(c.gamma)));
        s.set(ids::LEGACY_CONTRAST, Value::from(i64::from(c.contrast)));
    }
}

/// Store definitions for display-pipeline extensions and Legacy Video Options.
pub fn defs() -> Vec<Def> {
    vec![
        Def { id: ids::FULLSCREEN_STYLE, kind: Kind::Word(FULLSCREEN_STYLE), default: json!("borderless"), env: None },
        Def {
            id: ids::RESOLUTION_SCALE,
            kind: Kind::Int { min: RESOLUTION_SCALE_MIN, max: RESOLUTION_SCALE_MAX },
            default: json!(RESOLUTION_SCALE_DEFAULT),
            env: Some("D2R_RESOLUTION_SCALE"),
        },
        Def {
            id: ids::BACKGROUND_FRAMERATE_CAP,
            kind: Kind::Int { min: BACKGROUND_FRAMERATE_CAP_MIN, max: BACKGROUND_FRAMERATE_CAP_MAX },
            default: json!(BACKGROUND_FRAMERATE_CAP_DEFAULT),
            env: Some("D2R_BACKGROUND_FRAMECAP"),
        },
        Def { id: ids::LEGACY_ACTIVE, kind: Kind::Bool, default: json!(false), env: Some("D2R_LEGACY_MODE") },
        Def { id: ids::LEGACY_RESOLUTION, kind: Kind::Word(LEGACY_RESOLUTION), default: json!("800x600"), env: None },
        Def { id: ids::LEGACY_WIDESCREEN, kind: Kind::Bool, default: json!(true), env: Some(LEGACY_ASPECT_ENV) },
        Def { id: ids::LEGACY_EMULATION, kind: Kind::Word(LEGACY_EMULATION), default: json!("glide"), env: None },
        Def { id: ids::LEGACY_BLENDED_SHADOWS, kind: Kind::Bool, default: json!(true), env: None },
        Def { id: ids::LEGACY_LIGHTING_QUALITY, kind: Kind::Word(LEGACY_LIGHTING_QUALITY), default: json!("high"), env: None },
        Def {
            id: ids::LEGACY_GAMMA,
            kind: Kind::Int { min: LEGACY_GAMMA_MIN, max: LEGACY_GAMMA_MAX },
            default: json!(LEGACY_GAMMA_DEFAULT),
            env: None,
        },
        Def {
            id: ids::LEGACY_CONTRAST,
            kind: Kind::Int { min: LEGACY_CONTRAST_MIN, max: LEGACY_CONTRAST_MAX },
            default: json!(LEGACY_CONTRAST_DEFAULT),
            env: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemBackend, DOC};

    fn store(doc: Option<&str>, env: &[(&str, &str)]) -> Store {
        let mut b = MemBackend::default();
        if let Some(d) = doc {
            b.docs.insert(DOC.into(), d.into());
        }
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Store::load(Box::new(b), move |k| env.iter().find(|(e, _)| e == k).map(|(_, v)| v.clone()))
    }

    #[test]
    fn window_mode_transitions_and_single_key_persistence() {
        let mut s = store(None, &[]);
        assert_eq!(WindowMode::from_store(&s), WindowMode::Windowed);

        // Pending unrelated edit in RAM must not be committed by save_window_mode.
        s.set(video::ids::GAMMA_HD, json!(3000));
        save_window_mode(&mut s, WindowMode::BorderlessFullscreen).unwrap();
        assert_eq!(WindowMode::from_store(&s), WindowMode::BorderlessFullscreen);
        assert_eq!(s.get_i64(video::ids::GAMMA_HD), 3000);

        let saved = s.read_doc(DOC).unwrap().unwrap();
        let reopened = store(Some(&saved), &[]);
        assert_eq!(WindowMode::from_store(&reopened), WindowMode::BorderlessFullscreen);
        assert_eq!(reopened.get_i64(video::ids::GAMMA_HD), video::GAMMA_HD_DEFAULT);

        // Exclusive fullscreen round-trips and toggles cleanly back to windowed.
        save_window_mode(&mut s, WindowMode::ExclusiveFullscreen).unwrap();
        let saved = s.read_doc(DOC).unwrap().unwrap();
        let reopened = store(Some(&saved), &[]);
        assert_eq!(WindowMode::from_store(&reopened), WindowMode::ExclusiveFullscreen);
        assert_eq!(WindowMode::ExclusiveFullscreen.toggled("exclusive"), WindowMode::Windowed);
        assert_eq!(WindowMode::Windowed.toggled("exclusive"), WindowMode::ExclusiveFullscreen);
        assert_eq!(WindowMode::Windowed.toggled("borderless"), WindowMode::BorderlessFullscreen);
    }

    #[test]
    fn resolution_scale_and_background_cap_bounds_and_env_overrides() {
        let s = store(None, &[]);
        assert_eq!(s.get_i64(ids::RESOLUTION_SCALE), 100);
        assert_eq!(s.get_i64(ids::BACKGROUND_FRAMERATE_CAP), 30);

        let overridden = store(None, &[("D2R_RESOLUTION_SCALE", "150"), ("D2R_BACKGROUND_FRAMECAP", "0")]);
        assert_eq!(overridden.get_i64(ids::RESOLUTION_SCALE), 150);
        assert_eq!(overridden.get_i64(ids::BACKGROUND_FRAMERATE_CAP), 0);

        // Out-of-range values in JSON or env fall back cleanly to defaults.
        let bad = store(
            Some(r#"{"format":"d2rvs-options","version":2,"options":{"display.resolution_scale":40,"display.background_framerate_cap":999}}"#),
            &[],
        );
        assert_eq!(bad.get_i64(ids::RESOLUTION_SCALE), 100);
        assert_eq!(bad.get_i64(ids::BACKGROUND_FRAMERATE_CAP), 30);
    }

    #[test]
    fn legacy_video_options_clamp_persist_and_never_clobber_hd_settings() {
        let mut s = store(None, &[]);
        // Configure HD settings and named preset first.
        assert!(video::apply_graphics_preset(&mut s, "high"));
        s.set(video::ids::GAMMA_HD, json!(2800));
        s.set(video::ids::SHARPENING, json!(25));
        s.set(video::ids::VSYNC, json!(true));
        s.set(video::ids::FRAMERATE_CAP, json!(144));
        s.save().unwrap();

        // Apply out-of-range / invalid Legacy Video Options via struct clamping.
        let legacy = LegacyVideoOptions {
            active: true,
            resolution: "640x480".into(),
            widescreen: false,
            emulation: "glide-resurrected".into(),
            blended_shadows: false,
            lighting_quality: "medium".into(),
            gamma: 999,
            contrast: -50,
        };
        legacy.apply_to_store(&mut s);
        s.save().unwrap();
        s.reload().unwrap();

        let loaded = LegacyVideoOptions::from_store(&s);
        assert_eq!(loaded.active, true);
        assert_eq!(loaded.resolution, "640x480");
        assert_eq!(loaded.widescreen, false);
        assert_eq!(loaded.emulation, "glide-resurrected");
        assert_eq!(loaded.blended_shadows, false);
        assert_eq!(loaded.lighting_quality, "medium");
        assert_eq!(loaded.gamma, 255);
        assert_eq!(loaded.contrast, 0);

        // Every HD display setting and Graphics Quality preset stays intact.
        assert_eq!(s.get(video::ids::GRAPHICS_PRESET), json!("high"));
        assert_eq!(s.get_i64(video::ids::GAMMA_HD), 2800);
        assert_eq!(s.get_i64(video::ids::SHARPENING), 25);
        assert!(s.get_bool(video::ids::VSYNC));
        assert_eq!(s.get_i64(video::ids::FRAMERATE_CAP), 144);

        // Guarded G toggle refuses when disallowed and persists cleanly when allowed.
        assert_eq!(toggle_legacy_mode(&mut s, false).unwrap(), true);
        assert_eq!(toggle_legacy_mode(&mut s, true).unwrap(), false);
        s.reload().unwrap();
        assert!(!s.get_bool(ids::LEGACY_ACTIVE));
        assert_eq!(s.get_i64(video::ids::GAMMA_HD), 2800);
    }

    #[test]
    fn legacy_gamma_and_contrast_curves_follow_retail_bounds() {
        assert!((legacy_gamma_curve(155) - 2.4157).abs() < 1e-3);
        assert!((legacy_contrast_curve(100) - 1.25).abs() < 1e-6);
        assert!((legacy_contrast_curve(0) - 0.75).abs() < 1e-6);
        // Out-of-range inputs clamp to retail 55..=255 and 0..=100 bounds.
        assert_eq!(legacy_gamma_curve(-100), legacy_gamma_curve(55));
        assert_eq!(legacy_gamma_curve(500), legacy_gamma_curve(255));
        assert_eq!(legacy_contrast_curve(-10), legacy_contrast_curve(0));
        assert_eq!(legacy_contrast_curve(200), legacy_contrast_curve(100));
        // Palette channel transform stays in [0, 1] even for non-finite inputs.
        assert_eq!(legacy_palette_channel(f32::NAN, 155, 100), 0.0);
        assert_eq!(legacy_palette_channel(0.0, 155, 100), 0.0);
        assert_eq!(legacy_palette_channel(1.0, 155, 100), 1.0);
        let mid = legacy_palette_channel(0.5, 155, 100);
        assert!(mid.is_finite() && (0.0..=1.0).contains(&mid));
    }

    #[test]
    fn legacy_widescreen_defaults_true_persists_roundtrip_and_reports_env_lock() {
        let mut s = store(None, &[]);
        assert!(s.get_bool(ids::LEGACY_WIDESCREEN));
        assert!(LegacyVideoOptions::default().widescreen);
        assert!(LegacyVideoOptions::from_store(&s).widescreen);

        assert!(s.set(ids::LEGACY_WIDESCREEN, Value::Bool(false)));
        assert!(!LegacyVideoOptions::from_store(&s).widescreen);
        s.save().unwrap();
        let raw = s.read_doc(DOC).unwrap().unwrap();
        assert!(raw.contains("\"display.legacy_widescreen\": false"), "{raw}");

        let reopened = store(Some(&raw), &[]);
        assert!(!reopened.get_bool(ids::LEGACY_WIDESCREEN));
        assert!(!LegacyVideoOptions::from_store(&reopened).widescreen);

        let restored = LegacyVideoOptions { widescreen: true, ..LegacyVideoOptions::from_store(&reopened) };
        restored.apply_to_store(&mut s);
        s.save().unwrap();
        s.reload().unwrap();
        assert!(s.get_bool(ids::LEGACY_WIDESCREEN));
        assert!(LegacyVideoOptions::from_store(&s).widescreen);
        let raw_default = s.read_doc(DOC).unwrap().unwrap();
        assert!(!raw_default.contains("display.legacy_widescreen"), "{raw_default}");

        let env_4x3 = store(None, &[(LEGACY_ASPECT_ENV, "pillarbox")]);
        assert!(!env_4x3.get_bool(ids::LEGACY_WIDESCREEN));
        assert!(!LegacyVideoOptions::from_store(&env_4x3).widescreen);
        assert_eq!(env_4x3.source(ids::LEGACY_WIDESCREEN), crate::Source::Env);

        let env_16x9 = store(Some(&raw), &[(LEGACY_ASPECT_ENV, "16:9")]);
        assert!(env_16x9.get_bool(ids::LEGACY_WIDESCREEN));
        assert!(LegacyVideoOptions::from_store(&env_16x9).widescreen);
        assert_eq!(env_16x9.source(ids::LEGACY_WIDESCREEN), crate::Source::Env);

        let env_invalid = store(Some(&raw), &[(LEGACY_ASPECT_ENV, "invalid")]);
        assert!(!env_invalid.get_bool(ids::LEGACY_WIDESCREEN));
        assert_eq!(env_invalid.source(ids::LEGACY_WIDESCREEN), crate::Source::Stored);

        let env_blank = store(None, &[(LEGACY_ASPECT_ENV, "   ")]);
        assert!(env_blank.get_bool(ids::LEGACY_WIDESCREEN));
        assert_eq!(env_blank.source(ids::LEGACY_WIDESCREEN), crate::Source::Default);
    }
}
