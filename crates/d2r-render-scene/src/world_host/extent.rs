//! world step 5b (monster): the world frame's output extent and scene (render) extent. The output extent
//! statics and functions moved unchanged from the d2r-es viewer's main.rs (923 `--extent`, ui live output pair);
//! the scene extent is the host's (the viewer installs `sr::scene_ext`, DLSS SR render size), else the output.

/// 923: output extent (`--extent WxH`, default native 1920x1080; set once before the scene).
pub static OUTPUT_EXTENT: std::sync::OnceLock<[u32; 2]> = std::sync::OnceLock::new();
/// Shared packet extent of the realm and connected renderers, including concurrent first callers.
pub fn claim_extent(request: [u32; 2]) -> Result<(), String> {
    if request.contains(&0) { return Err("cannot open a renderer with a zero extent".into()); }
    let first = *OUTPUT_EXTENT.get_or_init(|| request);
    // A world reopened at a new window extent rebases the live pair first
    // ([`rebase_extent`]); the claim then checks against the live pair, not only the first open's.
    let established = if rebase_on() { ext() } else { first };
    if request != established { return Err(format!("renderer output already fixed at {established:?}, asked {request:?}")); }
    Ok(())
}

/// Attached DX12 host uses the same fixed size in both controllers. Standalone callers may use a separate render size.
pub fn claim_attached_extent(request: [u32; 2]) -> Result<(), String> {
    claim_extent(request)?;
    if ext() != request || scene_ext() != request {
        return Err(format!("renderer extent conflict: request {request:?}, output {:?}, scene {:?}", ext(), scene_ext()));
    }
    Ok(())
}
// A nonzero pair is only published after the frame-boundary transaction.
static LIVE_OUTPUT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn ext() -> [u32; 2] {
    let live = LIVE_OUTPUT.load(std::sync::atomic::Ordering::Acquire);
    if live == 0 {
        *OUTPUT_EXTENT.get().unwrap_or(&crate::map_terrain::NATIVE_EXTENT)
    } else {
        [(live >> 32) as u32, live as u32]
    }
}

/// Minimum supported internal render scale percentage.
pub const RESOLUTION_SCALE_MIN: u32 = 50;
/// Maximum supported internal render scale percentage.
pub const RESOLUTION_SCALE_MAX: u32 = 150;
/// Default native 1:1 internal render scale percentage.
pub const RESOLUTION_SCALE_DEFAULT: u32 = 100;
/// Minimum internal render width for scaled 3D rendering.
pub const RENDER_MIN_WIDTH: u32 = 320;
/// Minimum internal render height for scaled 3D rendering.
pub const RENDER_MIN_HEIGHT: u32 = 180;
/// Maximum packet extent per axis supported by the world renderer.
pub const RENDER_MAX_DIM: u32 = 4096;
/// Maximum pixel count supported by PPR's 1D compute dispatch (`65535 * 128 = 8,388,480`).
pub const RENDER_MAX_PIXELS: u64 = 65535 * 128;

/// Clamps a render scale percentage into `50..=150`.
pub fn clamp_resolution_scale(pct: u32) -> u32 {
    pct.clamp(RESOLUTION_SCALE_MIN, RESOLUTION_SCALE_MAX)
}

/// Parses an environment render scale percentage string (clamped to `50..=150`).
pub fn parse_resolution_scale(raw: Option<&str>) -> Option<u32> {
    raw.and_then(|v| v.trim().parse::<u32>().ok()).map(clamp_resolution_scale)
}

/// Reads the process environment render scale override (`D2R_RENDER_SCALE`, falling back to
/// `D2R_RESOLUTION_SCALE`).
pub fn env_resolution_scale() -> Option<u32> {
    parse_resolution_scale(std::env::var("D2R_RENDER_SCALE").ok().as_deref())
        .or_else(|| parse_resolution_scale(std::env::var("D2R_RESOLUTION_SCALE").ok().as_deref()))
}

static LIVE_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Active internal render scale percentage (`50..=150`, default `100`).
pub fn resolution_scale_pct() -> u32 {
    let live = LIVE_SCALE.load(std::sync::atomic::Ordering::Acquire);
    if live != 0 {
        clamp_resolution_scale(live)
    } else {
        env_resolution_scale().unwrap_or(RESOLUTION_SCALE_DEFAULT)
    }
}

/// Sets the live internal render scale percentage (clamped to `50..=150`) and returns the clamped value.
pub fn set_resolution_scale_pct(pct: u32) -> u32 {
    let clamped = clamp_resolution_scale(pct);
    LIVE_SCALE.store(clamped, std::sync::atomic::Ordering::Release);
    clamped
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Computes the internal 3D render extent for `output` at `scale_pct` (`50..=150%`), clamped to
/// `[320, 180]..=min(max_dim, 4096)` and `<= RENDER_MAX_PIXELS` (`65535 * 128`) while preserving
/// exact aspect ratios (including 16:9 packet extents and common non-16:9 aspect ratios).
pub fn scaled_extent(output: [u32; 2], scale_pct: u32, max_dim: u32) -> [u32; 2] {
    if output[0] == 0 || output[1] == 0 {
        return output;
    }
    let scale = clamp_resolution_scale(scale_pct);
    let ceiling = max_dim.min(RENDER_MAX_DIM).max(RENDER_MIN_WIDTH);
    let pixels_ok = u64::from(output[0]) * u64::from(output[1]) <= RENDER_MAX_PIXELS;
    if scale == RESOLUTION_SCALE_DEFAULT && output[0] <= ceiling && output[1] <= ceiling && pixels_ok {
        return output;
    }
    let raw_w = ((u64::from(output[0]) * u64::from(scale) + 50) / 100) as u32;
    let raw_h = ((u64::from(output[1]) * u64::from(scale) + 50) / 100) as u32;
    let g = gcd(output[0], output[1]);
    let (kw, kh) = (output[0] / g, output[1] / g);
    if kw <= 64 && kh <= 64 {
        let k_min = RENDER_MIN_WIDTH.div_ceil(kw).max(RENDER_MIN_HEIGHT.div_ceil(kh)).max(1);
        let mut k_pixel_max = (RENDER_MAX_PIXELS as f64 / (f64::from(kw) * f64::from(kh))).sqrt().floor().max(1.0) as u32;
        while u64::from(k_pixel_max) * u64::from(kw) * u64::from(k_pixel_max) * u64::from(kh) > RENDER_MAX_PIXELS && k_pixel_max > 1 {
            k_pixel_max -= 1;
        }
        let k_max = (ceiling / kw).min(ceiling / kh).min(k_pixel_max).max(1);
        if k_min <= k_max {
            let k_raw = ((f64::from(raw_w) / f64::from(kw)) + 0.5).floor().max(1.0) as u32;
            let k = k_raw.clamp(k_min, k_max);
            return [k * kw, k * kh];
        }
    }
    let mut w = raw_w.max(RENDER_MIN_WIDTH);
    let mut h = raw_h.max(RENDER_MIN_HEIGHT);
    let max_axis = w.max(h);
    if max_axis > ceiling {
        let ratio = f64::from(ceiling) / f64::from(max_axis);
        w = ((f64::from(w) * ratio).floor() as u32).clamp(RENDER_MIN_WIDTH.min(ceiling), ceiling);
        h = ((f64::from(h) * ratio).floor() as u32).clamp(RENDER_MIN_HEIGHT.min(ceiling), ceiling);
    }
    if u64::from(w) * u64::from(h) > RENDER_MAX_PIXELS {
        let ratio = (RENDER_MAX_PIXELS as f64 / (f64::from(w) * f64::from(h))).sqrt();
        w = ((f64::from(w) * ratio).floor() as u32).clamp(1, ceiling);
        h = ((f64::from(h) * ratio).floor() as u32).clamp(1, ceiling);
        while u64::from(w) * u64::from(h) > RENDER_MAX_PIXELS {
            if w >= h && w > 1 {
                w -= 1;
            } else if h > 1 {
                h -= 1;
            } else {
                break;
            }
        }
    }
    [w, h]
}

/// The output extent of the next open, when the window changed size (Alt+Enter to a 4K
/// fullscreen). Called by the host only while no world or stage renderer is open (between a close and the next
/// open); every renderer reads [`ext`] when it is built. `D2R_EXTENT_REBASE=0` keeps the first open's extent
/// for the process, as before.
pub fn rebase_extent(extent: [u32; 2]) -> bool {
    if !rebase_on() || extent.contains(&0) || OUTPUT_EXTENT.get().is_none() {
        return false;
    }
    publish_extent(extent);
    publish_scene_extent([0, 0]);
    true
}

fn rebase_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_EXTENT_REBASE").map_or(true, |v| v != "0"))
}

pub fn publish_extent([w, h]: [u32; 2]) {
    let pair = (u64::from(w) << 32) | u64::from(h);
    LIVE_OUTPUT.store(pair, std::sync::atomic::Ordering::Release);
}

// Nonzero when the world host publishes a scaled internal scene render extent without DLSS SR.
static LIVE_SCENE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Publishes the live internal scene render extent (`[0, 0]` resets to follow [`ext`]).
pub fn publish_scene_extent([w, h]: [u32; 2]) {
    let pair = if w == 0 || h == 0 {
        0
    } else {
        (u64::from(w) << 32) | u64::from(h)
    };
    LIVE_SCENE.store(pair, std::sync::atomic::Ordering::Release);
}

/// world: the host's scene extent (viewer: `sr::scene_ext`, the DLSS SR render size or the output extent).
static SCENE_EXT: std::sync::OnceLock<fn() -> [u32; 2]> = std::sync::OnceLock::new();

/// world: installs the host's scene extent once, before the scene; false if one was installed.
pub fn set_scene_ext(f: fn() -> [u32; 2]) -> bool {
    SCENE_EXT.set(f).is_ok()
}

/// Scene (render) extent: the host's callback when installed, else the published scaled scene extent,
/// else the output extent [`ext`].
pub fn scene_ext() -> [u32; 2] {
    if let Some(f) = SCENE_EXT.get() {
        return f();
    }
    let live = LIVE_SCENE.load(std::sync::atomic::Ordering::Acquire);
    if live == 0 {
        ext()
    } else {
        [(live >> 32) as u32, live as u32]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extents_default_to_native_and_follow_the_live_pair() {
        // one test owns the process statics: native default, live pair, scene extent without a host
        assert_eq!(ext(), *OUTPUT_EXTENT.get().unwrap_or(&crate::map_terrain::NATIVE_EXTENT));
        assert_eq!(scene_ext(), ext());
        publish_extent([2560, 1440]);
        assert_eq!(ext(), [2560, 1440]);
        assert_eq!(scene_ext(), [2560, 1440]);
        publish_scene_extent([1920, 1080]);
        assert_eq!(scene_ext(), [1920, 1080]);
        publish_scene_extent([0, 0]);
        assert_eq!(scene_ext(), [2560, 1440]);
    }

    #[test]
    fn scaled_extent_preserves_aspect_and_clamps_bounds() {
        // 16:9 standard resolutions at 50%, 75%, 100%, 150%.
        assert_eq!(scaled_extent([1920, 1080], 50, 4096), [960, 540]);
        assert_eq!(scaled_extent([1920, 1080], 75, 4096), [1440, 810]);
        assert_eq!(scaled_extent([1920, 1080], 100, 4096), [1920, 1080]);
        assert_eq!(scaled_extent([1920, 1080], 150, 4096), [2880, 1620]);

        // Clamping out-of-range percentages (below 50% and above 150%).
        assert_eq!(scaled_extent([1920, 1080], 10, 4096), [960, 540]);
        assert_eq!(scaled_extent([1920, 1080], 250, 4096), [2880, 1620]);

        // 4K at 150% caps cleanly to the PPR pixel budget while maintaining exact 16:9 aspect.
        let uhd_super = scaled_extent([3840, 2160], 150, 4096);
        assert_eq!(uhd_super, [3856, 2169]);
        assert_eq!(u64::from(uhd_super[0]) * 9, u64::from(uhd_super[1]) * 16);
        assert!(u64::from(uhd_super[0]) * u64::from(uhd_super[1]) <= RENDER_MAX_PIXELS);

        // Minimum floor [320, 180].
        assert_eq!(scaled_extent([480, 270], 50, 4096), [320, 180]);

        // Non-16:9 aspect ratios (16:10, 21:9, arbitrary) preserve aspect and respect pixel budget.
        assert_eq!(scaled_extent([2560, 1600], 50, 4096), [1280, 800]);
        assert_eq!(scaled_extent([2560, 1600], 75, 4096), [1920, 1200]);
        assert_eq!(scaled_extent([2560, 1600], 100, 4096), [2560, 1600]);
        let wqxga_super = scaled_extent([2560, 1600], 150, 4096);
        assert_eq!(wqxga_super, [3656, 2285]);
        assert_eq!(u64::from(wqxga_super[0]) * 10, u64::from(wqxga_super[1]) * 16);
        assert!(u64::from(wqxga_super[0]) * u64::from(wqxga_super[1]) <= RENDER_MAX_PIXELS);

        // Coprime near-budget outputs clamp within RENDER_MAX_PIXELS under supersampling.
        for output in [[3861, 2172], [3663, 2289]] {
            let super_ext = scaled_extent(output, 150, 4096);
            assert!(super_ext[0] <= RENDER_MAX_DIM && super_ext[1] <= RENDER_MAX_DIM);
            assert!(u64::from(super_ext[0]) * u64::from(super_ext[1]) <= RENDER_MAX_PIXELS);
        }

        assert_eq!(scaled_extent([3440, 1440], 50, 4096), [1720, 720]);
        assert_eq!(scaled_extent([3440, 1440], 75, 4096), [2580, 1080]);
        let ultrawide_super = scaled_extent([3440, 1440], 150, 4096);
        assert!(ultrawide_super[0] <= 4096 && ultrawide_super[1] <= 4096);
        assert_eq!(u64::from(ultrawide_super[0]) * 1440, u64::from(ultrawide_super[1]) * 3440);

        // Coprime dimensions scale smoothly and respect minimum floor.
        let odd = scaled_extent([1366, 768], 75, 4096);
        assert_eq!(odd, [1025, 576]);
        assert_eq!(parse_resolution_scale(Some("75")), Some(75));
        assert_eq!(parse_resolution_scale(Some("20")), Some(50));
        assert_eq!(parse_resolution_scale(Some("300")), Some(150));
        assert_eq!(parse_resolution_scale(Some("bad")), None);
    }
}
