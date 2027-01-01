//! DLSS Super Resolution in the viewer (NGX feature 1 with the game's own
//! `nvngx_dlss.dll`, loaded from the installed game folder and never copied anywhere).
//!
//! OFF by default until correct operation is verified. `D2R_DLSS_SR` or
//! `--dlss-sr` = quality | balanced | performance | ultra-performance | off.
//!
//! What runs (labels as on wiki/Technical/DLSS Super Resolution.md):
//! - Render size = the official optimal-settings size of the mode for the output extent; the scene
//!   targets use it (`scene_ext`), the display chain, atmosphere, NR, HUD and dumps stay at the
//!   output extent (`super::extent::ext`). The size is fixed before the device opens (prewarmed programs
//!   bake it) from the DLSS 2 ratios and checked against the runtime's query (HOST POLICY;
//!   `D2R_DLSS_SR_RENDER=WxH` overrides).
//! - Create flags IsHDR | MVLowRes | MVJittered | DepthInverted, no AutoExposure (SOURCE).
//! - Jitter: the original 32-phase table, table[n & 31] at evaluation n, clip translation
//!   (2jx/W, 2jy/H) of the projection at render size, passed to NGX as (jx, -jy) (SOURCE; n vs
//!   n-1 UNRESOLVED). Replaces the SMAA T2x jitter: AA forced 0 with DLSS (SOURCE, 925 page).
//! - Colour: the HDR scene colour after the particles, before bloom / atmosphere / tonemap.
//! - Depth: R32F copy of the reverse-Z depth (HOST transport; NGX gets a typed resource).
//! - Motion vectors: STAGE A TEMPORARY HOST SUBSTITUTE, camera-only reprojection of the depth with
//!   the jittered current and previous view-projection in the original encoding ((cur - prev) uv,
//!   y down, empty pixels = the ps_velocity_clear_p value (J[n] - J[n-1]) * (1/W, -1/H)), MV scale
//!   -(W, H). The original velocity pass (pass 0x4 rows) is NOT ported yet (stage B): moving
//!   actors, missiles and animated parts get camera motion only.
//! - Exposure texture 1x1 = 1.0 (field meaning UNRESOLVED, 1.0 HYPOTHESIS), pre-exposure 0 -> 1.0.
//! - Sharpness = the "Sharpening" setting / 100, live (dlsskeys OP2 `sharpness`); `D2R_DLSS_SR_SHARPNESS` HOST override.
//! - Output-size depth for the atmosphere / NR: nearest upsample of the render depth (HOST POLICY;
//!   how the original atmosphere reads the render-size depth after DLSS is UNRESOLVED).
//! - CB10[13].y texture LOD bias = log2(render W / output W) + 2^-23 (formula STATIC, field
//!   identity HYPOTHESIS) through the bank setter hook. Not done yet: CB3[29..32] previous VP.
//! Human approval: none.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

type Any = Box<dyn std::error::Error>;
type M4 = [f32; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}
impl Mode {
    fn parse(s: &str) -> Result<Option<Self>, Any> {
        Ok(Some(match s.trim().to_ascii_lowercase().as_str() {
            "" | "off" | "0" | "none" => return Ok(None),
            "quality" | "q" | "2" => Mode::Quality,
            "balanced" | "b" | "3" => Mode::Balanced,
            "performance" | "perf" | "p" | "4" => Mode::Performance,
            "ultra-performance" | "ultraperformance" | "up" => Mode::UltraPerformance,
            o => return Err(format!("D2R_DLSS_SR / --dlss-sr: unknown mode {o:?} (quality|balanced|performance|ultra-performance|off)").into()),
        }))
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Quality => "quality",
            Mode::Balanced => "balanced",
            Mode::Performance => "performance",
            Mode::UltraPerformance => "ultra-performance",
        }
    }
    /// DLSS 2 per-axis ratios of the optimal-settings query (checked against the runtime's own
    /// query when the device is open; GPU result of M1 for DLSS 2.3.5).
    fn ratio(self) -> f64 {
        match self {
            Mode::Quality => 2.0 / 3.0,
            Mode::Balanced => 0.58,
            Mode::Performance => 0.5,
            Mode::UltraPerformance => 1.0 / 3.0,
        }
    }
    #[cfg(feature = "dlss-sr")]
    fn ngx(self) -> d2r_ngx_sr::SrMode {
        match self {
            Mode::Quality => d2r_ngx_sr::SrMode::Quality,
            Mode::Balanced => d2r_ngx_sr::SrMode::Balanced,
            Mode::Performance => d2r_ngx_sr::SrMode::Performance,
            Mode::UltraPerformance => d2r_ngx_sr::SrMode::UltraPerformance,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Config {
    flag_mode: Option<String>,
    flag_render: Option<String>,
    configured: bool,
    mode: Option<Mode>,
    render: Option<[u32; 2]>,
    out_dir: PathBuf,
}
static CONFIG: OnceLock<Mutex<Config>> = OnceLock::new();
fn config() -> std::sync::MutexGuard<'static, Config> {
    CONFIG.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// `--dlss-sr <mode>` / `--dlss-sr-render WxH` (main.rs argument hook).
pub fn flag(flag: &str, value: &str) -> Result<(), Any> {
    let mut c = config();
    match flag {
        "--dlss-sr" => {
            Mode::parse(value)?;
            c.flag_mode = Some(value.into());
        }
        _ => c.flag_render = Some(value.into()),
    }
    Ok(())
}

fn built_in() -> Option<&'static str> {
    #[cfg(not(feature = "dlss-sr"))]
    return Some("built without the dlss-sr feature");
    #[cfg(feature = "dlss-sr")]
    None
}

/// Render size of `mode` for `out`: the DLSS 2 optimal size snapped to the output aspect.
pub fn render_for(mode: Mode, out: [u32; 2]) -> [u32; 2] {
    let r = mode.ratio();
    snap_aspect([((out[0] as f64 * r) + 0.5).floor().max(1.0) as u32, ((out[1] as f64 * r) + 0.5).floor().max(1.0) as u32], out)
}
/// Snaps `raw` to the aspect of `out` while staying non-zero, `<= out`, and `<= 4096`.
pub fn snap_aspect(raw: [u32; 2], out: [u32; 2]) -> [u32; 2] {
    if out[0] == 0 || out[1] == 0 {
        return raw;
    }
    let max_w = out[0].min(4096);
    let max_h = out[1].min(4096);
    if raw[0] > 0
        && raw[1] > 0
        && raw[0] <= max_w
        && raw[1] <= max_h
        && u64::from(raw[0]) * u64::from(out[1]) == u64::from(raw[1]) * u64::from(out[0])
    {
        return raw;
    }
    let g = gcd(out[0], out[1]);
    let (kw, kh) = (out[0] / g, out[1] / g);
    if kw <= 64 && kh <= 64 {
        let k_max = g.min(max_w / kw).min(max_h / kh).max(1);
        let k = (((f64::from(raw[0]) / f64::from(kw)) + 0.5).floor().max(1.0) as u32).clamp(1, k_max);
        return [k * kw, k * kh];
    }
    if raw == out && out[0] <= 4096 && out[1] <= 4096 {
        return out;
    }
    let cap_w = if out[1] > 4096 {
        ((f64::from(out[0]) * 4096.0 / f64::from(out[1])).floor() as u32).clamp(1, max_w)
    } else {
        max_w
    };
    let w = raw[0].clamp(1, cap_w);
    let h = ((f64::from(w) * f64::from(out[1]) / f64::from(out[0])).round() as u32).clamp(1, max_h);
    [w, h]
}
fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Decides SR before any worker thread and before the device opens (the render size is baked
/// into prewarmed programs). With SR on it forces the original AA off (`D2R_ANTIALIASING=0`).
pub fn configure(out_dir: &Path) -> Result<(), Any> {
    let mut c = config();
    if c.configured {
        return Ok(());
    }
    c.configured = true;
    c.out_dir = out_dir.to_path_buf();
    let req = c.flag_mode.clone().or_else(|| std::env::var("D2R_DLSS_SR").ok()).unwrap_or_default();
    let Some(mode) = Mode::parse(&req)? else {
        // NR may initialise the shared device before SR is enabled. Include the
        // signed SR runtime in its initial search paths, even when SR starts off.
        #[cfg(feature = "dlss-sr")]
        if super::scene_hooks::ngx_owner_on() && built_in().is_none() {
            d2r_ngx_sr::system_runtime();
        }
        return Ok(());
    };
    if let Some(why) = built_in() {
        println!("1162 DLSS SR: requested {} but {why}; SR off", mode.name());
        return Ok(());
    }
    let out = super::extent::ext();
    let render = match c.flag_render.clone().or_else(|| std::env::var("D2R_DLSS_SR_RENDER").ok()) {
        Some(s) => {
            let (w, h) = s.split_once(['x', 'X']).ok_or("D2R_DLSS_SR_RENDER / --dlss-sr-render WxH")?;
            [w.trim().parse()?, h.trim().parse()?]
        }
        None => {
            // Probe NGX before the device opens; refused -> SR off, native size.
            #[cfg(feature = "dlss-sr")]
            {
                match preflight(mode, out, out_dir) {
                    Ok(r) => r,
                    Err(why) => {
                        println!("1162 DLSS SR: requested {} but refused before the device opened: {why}; SR off, native size {}x{}", mode.name(), out[0], out[1]);
                        return Ok(());
                    }
                }
            }
            #[cfg(not(feature = "dlss-sr"))]
            render_for(mode, out)
        }
    };
    if render[0] > out[0] || render[1] > out[1] {
        return Err(format!("1162 DLSS SR: render {}x{} larger than the output {}x{}", render[0], render[1], out[0], out[1]).into());
    }
    c.mode = Some(mode);
    c.render = Some(render);
    // CB10[13].y = log2(render / output width) + 2^-23 while DLSS runs (STATIC formula; the field
    // identity render / output width is a HYPOTHESIS).
    let mut bias = d2r_map::bank_template::dlss_lod_bias(render[0], out[0]);
    // Diagnostic override (never set in a package): D2R_DLSS_SR_LOD_BIAS=<f32>.
    if let Some(b) = std::env::var("D2R_DLSS_SR_LOD_BIAS").ok().and_then(|s| s.parse::<f32>().ok()) {
        println!("1162 DLSS SR DIAGNOSTIC: CB10[13].y LOD bias overridden to {b} (D2R_DLSS_SR_LOD_BIAS)");
        bias = b;
    }
    d2r_map::bank_template::set_viewer_lod_bias(bias);
    let _ = AA_BEFORE_SR.set(std::env::var("D2R_ANTIALIASING").ok()); // dlsskeys UI11: the AA a live SR-off switch restores
    // SAFETY: called from run() before the source workers or any other thread start.
    unsafe { std::env::set_var("D2R_ANTIALIASING", "0") };
    println!(
        "1162 DLSS SR: {} render {}x{} -> output {}x{}; texture LOD bias CB10[13].y {bias:.4}; original AA forced off (D2R_ANTIALIASING=0); motion vectors = STAGE A TEMPORARY HOST camera-only substitute + STAGE B original player velocity draws (D2R_DLSS_SR_VELOCITY=0 off; other moving models UNRESOLVED)",
        mode.name(),
        render[0],
        render[1],
        out[0],
        out[1]
    );
    Ok(())
}

/// NGX preflight on a temporary device (d2r-ngx-sr `preflight`): the runtime's optimal render
/// size for `mode` at `out`, snapped to the exact output aspect (HOST POLICY).
#[cfg(feature = "dlss-sr")]
fn preflight(mode: Mode, out: [u32; 2], out_dir: &Path) -> Result<[u32; 2], String> {
    use d2r_ngx_sr as sr;
    // 1162 runtime search (same order as the NR search): D2R_DLSS_SR_RUNTIME, exe folder, D2R_GAME_DIR, game install folder;
    // signed NVIDIA files only. One console line names the source; refused files are listed.
    let search = sr::system_runtime();
    println!("{}", search.line());
    for (p, source, why) in &search.rejected {
        println!("1162 DLSS SR runtime rejected: {} ({source}): {why}", p.display());
    }
    let runtime = search.folder().ok_or_else(|| search.line())?;
    let t = std::time::Instant::now();
    let pf = sr::preflight(std::slice::from_ref(&runtime), out_dir, mode.ngx(), (out[0], out[1])).map_err(|e| e.to_string())?;
    let ms = t.elapsed().as_secs_f64() * 1e3;
    if !pf.available {
        return Err(format!("NGX SuperSampling not available on {} ({}; {})", pf.adapter, pf.capability.join(", "), pf.log.join(", ")));
    }
    let o = pf.optimal.ok_or("no optimal settings")?;
    println!("1162 DLSS SR preflight ({ms:.0} ms, {}, runtime {}): {}; {}", pf.adapter, runtime.display(), o.line(), pf.capability.join(", "));
    if (o.result & 0xFFF0_0000) == 0xBAD0_0000 || o.render_w == 0 || o.render_h == 0 {
        return Err(format!("optimal settings refused for {}: {}", mode.name(), o.line()));
    }
    Ok(snap_aspect([o.render_w, o.render_h], out))
}

/// dlsskeys UI11: a mode word as `--dlss-sr` / D2R_DLSS_SR parse it (None = off).
pub fn parse_mode(word: &str) -> Result<Option<Mode>, Any> {
    Mode::parse(word)
}

/// dlsskeys UI11: D2R_ANTIALIASING as the start found it, before SR forced it off (None = SR started off).
static AA_BEFORE_SR: OnceLock<Option<String>> = OnceLock::new();
/// dlsskeys UI11: the AA a live switch to SR off restores when none was asked meanwhile: the start's D2R_ANTIALIASING
/// (before SR forced it off), default SMAA T2x as `AaMode::from_env`.
pub fn aa_before_sr() -> Result<crate::map_smaa::AaMode, Any> {
    let v = match AA_BEFORE_SR.get() {
        Some(v) => v.clone(),
        None => std::env::var("D2R_ANTIALIASING").ok(),
    };
    Ok(match v {
        Some(v) => crate::map_smaa::AaMode::from_setting(v.trim().parse()?)?,
        None => crate::map_smaa::AaMode::SmaaT2x,
    })
}

/// dlsskeys UI11: NGX opened by a live switch to SR on, handed to [`ViewerSr::new_live`] (one NGX per device).
#[cfg(feature = "dlss-sr")]
pub struct LiveNgx(d2r_ngx_sr::SrNgx);
// SAFETY: a live switch opens NGX on its worker and moves it to the frame thread exactly once, after the worker has
// ended (JoinHandle::join); nothing else touches it meanwhile, so NGX calls are never concurrent. HYPOTHESIS (our
// reading of the NGX rule "calls must not be concurrent"): serialized calls from a second thread are accepted; the
// GPU hold checks evaluations after such a hand-over.
#[cfg(feature = "dlss-sr")]
unsafe impl Send for LiveNgx {}
#[cfg(not(feature = "dlss-sr"))]
pub struct LiveNgx;

#[cfg(feature = "dlss-sr")]
fn open_ngx(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<d2r_ngx_sr::SrNgx, Any> {
    use d2r_ngx_sr as sr;
    let out_dir = config().out_dir.clone();
    let runtime = sr::system_runtime().folder().ok_or("1162 DLSS SR: no signed nvngx_dlss.dll (D2R_DLSS_SR_RUNTIME, exe folder, D2R_GAME_DIR, game install folder); unset D2R_DLSS_SR")?;
    let ngx = sr::SrNgx::new(device, queue, std::slice::from_ref(&runtime), &out_dir).map_err(|e| format!("1162 DLSS SR: {e}; unset D2R_DLSS_SR"))?;
    if !ngx.available() {
        return Err(format!("1162 DLSS SR not available on this GPU/driver: {}; unset D2R_DLSS_SR", ngx.capability().join(", ")).into());
    }
    Ok(ngx)
}

/// dlsskeys UI11: render size of a live switch to `mode`: the runtime's optimal size on this device, snapped to
/// the output aspect (the start's rule, `preflight`). `current` = the running SR (its NGX answers); otherwise NGX is
/// opened here and returned for the feature.
pub fn live_render(device: &wgpu::Device, queue: &wgpu::Queue, mode: Mode, current: Option<&ViewerSr>) -> Result<([u32; 2], Option<LiveNgx>), Any> {
    query_render_at(device, queue, mode, current, super::extent::ext())
}

/// Query the driver for an uncommitted output extent. The current feature stays usable.
pub fn live_render_at(device: &wgpu::Device, queue: &wgpu::Queue, mode: Mode, current: Option<&ViewerSr>, out: [u32; 2]) -> Result<([u32; 2], Option<LiveNgx>), Any> {
    check_output_extent(out)?;
    if !super::scene_hooks::ngx_owner_on() {
        return Err("live SR resize needs the shared NGX owner".into());
    }
    query_render_at(device, queue, mode, current, out)
}

fn query_render_at(device: &wgpu::Device, queue: &wgpu::Queue, mode: Mode, current: Option<&ViewerSr>, out: [u32; 2]) -> Result<([u32; 2], Option<LiveNgx>), Any> {
    if let Some(why) = built_in() {
        return Err(why.into());
    }
    #[cfg(feature = "dlss-sr")]
    {
        let (opt, ngx) = match current {
            Some(v) => (v.ngx.as_ref().ok_or("1162 DLSS SR: the running SR owner holds no NGX")?.optimal(mode.ngx(), out[0], out[1]), None),
            None => {
                let ngx = open_ngx(device, queue)?;
                (ngx.optimal(mode.ngx(), out[0], out[1]), Some(LiveNgx(ngx)))
            }
        };
        Ok((render_from_optimal(&opt, mode, out)?, ngx))
    }
    #[cfg(not(feature = "dlss-sr"))]
    {
        let _ = (device, queue, mode, current);
        Err("built without the dlss-sr feature".into())
    }
}

/// The start's render-size rule on the runtime's optimal settings (snapped to the output aspect, never above it).
#[cfg(feature = "dlss-sr")]
fn render_from_optimal(opt: &d2r_ngx_sr::Optimal, mode: Mode, out: [u32; 2]) -> Result<[u32; 2], Any> {
    if (opt.result & 0xFFF0_0000) == 0xBAD0_0000 || opt.render_w == 0 || opt.render_h == 0 {
        return Err(format!("optimal settings refused for {}: {}", mode.name(), opt.line()).into());
    }
    let render = snap_aspect([opt.render_w, opt.render_h], out);
    if render[0] > out[0] || render[1] > out[1] {
        return Err(format!("render {}x{} larger than the output {}x{}", render[0], render[1], out[0], out[1]).into());
    }
    println!("1162 DLSS SR live switch (dlsskeys): {}; render {}x{}", opt.line(), render[0], render[1]);
    Ok(render)
}

/// dlsskeys SR freeze: render size of a live switch to `mode` from the NGX parked at SR off (one optimal-settings
/// query on the frame thread, like a switch between two SR modes; no NGX open, no Init).
pub fn live_render_parked(mode: Mode, parked: &LiveNgx) -> Result<[u32; 2], Any> {
    if let Some(why) = built_in() {
        return Err(why.into());
    }
    #[cfg(feature = "dlss-sr")]
    {
        let out = super::extent::ext();
        render_from_optimal(&parked.0.optimal(mode.ngx(), out[0], out[1]), mode, out)
    }
    #[cfg(not(feature = "dlss-sr"))]
    {
        let _ = (mode, parked);
        Err("built without the dlss-sr feature".into())
    }
}

pub fn check_output_extent(out: [u32; 2]) -> Result<(), Any> {
    d2r_map::renderer_prep::check_runtime_extent(out)?;
    if u64::from(out[0]) * u64::from(out[1]) > super::extent::RENDER_MAX_PIXELS {
        return Err(format!(
            "output extent {}x{} exceeds {} pixel PPR dispatch budget",
            out[0],
            out[1],
            super::extent::RENDER_MAX_PIXELS
        )
        .into());
    }
    Ok(())
}

/// dlsskeys UI11: the live SR config (what `configure` decides at the start): mode, render size (`scene_ext`) and
/// the CB10[13].y LOD bias (0 with SR off). Returns the bias.
pub fn live_config(mode: Option<Mode>, render: [u32; 2]) -> f32 {
    live_config_at(mode, render, super::extent::ext())
}

/// Publish SR configuration only when the scene, swapchain and output extent are ready.
pub fn live_config_at(mode: Option<Mode>, render: [u32; 2], out: [u32; 2]) -> f32 {
    let mut c = config();
    c.configured = true;
    c.mode = mode;
    c.render = mode.map(|_| render);
    drop(c);
    let bias = match mode {
        Some(_) => lod_bias(render, out),
        None => scale_lod_bias(render, out),
    };
    d2r_map::bank_template::set_viewer_lod_bias(bias);
    bias
}

/// Publish a non-SR render-scale configuration (update live scene extent and texture LOD bias).
pub fn live_scale_config(render: [u32; 2], out: [u32; 2]) -> f32 {
    if CONFIG.get().is_some() {
        let mut c = config();
        c.mode = None;
        c.render = None;
    }
    super::extent::publish_scene_extent(if render == out { [0, 0] } else { render });
    let bias = scale_lod_bias(render, out);
    d2r_map::bank_template::set_viewer_lod_bias(bias);
    bias
}

/// Texture LOD bias for non-SR render scale: negative bias when downscaled (`render < out`) so
/// mip selection stays sharp, zero at native or supersampled scales (`render >= out`).
pub fn scale_lod_bias(render: [u32; 2], out: [u32; 2]) -> f32 {
    if render[0] == 0 || out[0] == 0 || render[0] >= out[0] {
        0.0
    } else {
        lod_bias(render, out)
    }
}

fn lod_bias(render: [u32; 2], out: [u32; 2]) -> f32 {
    std::env::var("D2R_DLSS_SR_LOD_BIAS").ok().and_then(|s| s.parse::<f32>().ok())
        .unwrap_or_else(|| d2r_map::bank_template::dlss_lod_bias(render[0], out[0]))
}

/// The requested SR mode (after `configure`).
pub fn mode() -> Option<Mode> {
    config().mode
}

/// The scene (render) extent: the SR render size while SR is on, else the published scaled scene
/// extent (or the output extent).
pub fn scene_ext() -> [u32; 2] {
    match CONFIG.get() {
        Some(_) => config().render.unwrap_or_else(super::extent::scene_ext),
        None => super::extent::scene_ext(),
    }
}

// ------------------------------------------------------------------ math ----
fn mul(a: &M4, b: &M4) -> M4 {
    let mut o = [0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = (0..4).map(|k| a[r * 4 + k] as f64 * b[k * 4 + c] as f64).sum::<f64>() as f32;
        }
    }
    o
}
fn inverse(m: &M4) -> Option<M4> {
    let mut a = [[0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            a[r][c] = m[r * 4 + c] as f64;
        }
        a[r][4 + r] = 1.0;
    }
    for c in 0..4 {
        let p = (c..4).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs()))?;
        if a[p][c].abs() < 1e-30 {
            return None;
        }
        a.swap(c, p);
        let d = a[c][c];
        for k in 0..8 {
            a[c][k] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                for k in 0..8 {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
    }
    let mut o = [0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = a[r][4 + c] as f32;
        }
    }
    Some(o)
}

/// HOST transport (stage A): R32F copy of the depth for NGX and the camera-only velocity in the
/// original velocity encoding. Not an original shader; the original ps_*_velocity_p pass is not
/// ported yet.
const TRANSPORT_WGSL: &str = r#"
// dlss STAGE A TEMPORARY HOST SUBSTITUTE (not an original shader).
// Velocity encoding of the original target: (SV_Position - previous pixel) / size, y down;
// empty pixels = the ps_velocity_clear_p value (J[n] - J[n-1]) * (1/W, -1/H).
struct P { inv_cur: mat4x4<f32>, prev: mat4x4<f32>, size: vec4<f32>, background: vec4<f32> }
@group(0) @binding(0) var hardware: texture_depth_2d;
@group(0) @binding(1) var<uniform> p: P;
struct O { @location(0) depth: f32, @location(1) velocity: vec2<f32> }
@vertex fn vertex(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    var x: f32 = -1.0; var y: f32 = -1.0;
    if id == 2u { x = 3.0; }
    if id == 1u { y = 3.0; }
    return vec4<f32>(x, y, 0.0, 1.0);
}
@fragment fn fragment(@builtin(position) q: vec4<f32>) -> O {
    let z = textureLoad(hardware, vec2<i32>(q.xy), 0);
    var o: O;
    o.depth = z;
    if z <= 0.0 { o.velocity = p.background.xy; return o; } // reverse-Z background
    let ndc = vec4<f32>(q.x * p.size.z * 2.0 - 1.0, 1.0 - q.y * p.size.w * 2.0, z, 1.0);
    let w = p.inv_cur * ndc;
    let c = p.prev * vec4<f32>(w.xyz / w.w, 1.0);
    let prev_px = vec2<f32>((c.x / c.w + 1.0) * 0.5 * p.size.x, (1.0 - c.y / c.w) * 0.5 * p.size.y);
    o.velocity = (q.xy - prev_px) * p.size.zw;
    return o;
}
"#;

/// DIAGNOSTIC only (D2R_DLSS_SR_DIAG=velocity, never in a package): the render-size velocity target,
/// nearest, as colour in the output: 0.5 + 0.25 x the motion in render pixels.
const DIAG_VELOCITY_WGSL: &str = r#"
@group(0) @binding(0) var velocity: texture_2d<f32>;
@group(0) @binding(1) var shown: texture_storage_2d<rgba16float, write>;
@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let out = textureDimensions(shown);
    if id.x >= out.x || id.y >= out.y { return; }
    let size = textureDimensions(velocity);
    let at = vec2<u32>(id.xy * size / out);
    let v = textureLoad(velocity, at, 0).xy * vec2<f32>(size);
    textureStore(shown, id.xy, vec4<f32>(0.5 + 0.25 * v.x, 0.5 + 0.25 * v.y, 0.5, 1.0));
}
"#;

/// HOST POLICY: nearest upsample of the render-size depth to the output extent for the
/// output-size passes (atmosphere linear depth, NR depth guide).
const UPSAMPLE_WGSL: &str = r#"
// dlss HOST: output-size depth from the render-size depth (nearest).
struct U { scale: vec4<f32> }
@group(0) @binding(0) var hardware: texture_depth_2d;
@group(0) @binding(1) var<uniform> u: U;
@vertex fn vertex(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    var x: f32 = -1.0; var y: f32 = -1.0;
    if id == 2u { x = 3.0; }
    if id == 1u { y = 3.0; }
    return vec4<f32>(x, y, 0.0, 1.0);
}
@fragment fn fragment(@builtin(position) q: vec4<f32>) -> @builtin(frag_depth) f32 {
    let s = min(vec2<i32>(floor(q.xy * u.scale.xy)), vec2<i32>(u.scale.zw) - vec2<i32>(1, 1));
    return textureLoad(hardware, s, 0);
}
"#;

/// Lightweight linear HDR colour resample from the internal render extent to the output extent
/// when Render Scale is active without DLSS Super Resolution.
const RENDER_SCALE_HDR_WGSL: &str = r#"
@group(0) @binding(0) var src_hdr: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vertex(@builtin(vertex_index) id: u32) -> VsOut {
    let uv = vec2<f32>(f32((id << 1u) & 2u), f32(id & 2u));
    var out: VsOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment fn fragment(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(src_hdr, src_sampler, in.uv);
}
"#;

/// Lightweight HDR colour + nearest-depth resampler for configurable Render Scale (`50..=150%`)
/// when DLSS Super Resolution is off. Feeds `MapDisplay`, `MapAtmosphere`, and `MapSmaa` at native
/// `output` resolution while all 3D scene passes run at `render` resolution.
pub struct RenderScaleUpscaler {
    pub render: [u32; 2],
    pub out: [u32; 2],
    hdr_out: wgpu::Texture,
    hdr_out_v: wgpu::TextureView,
    depth_out: wgpu::Texture,
    depth_out_v: wgpu::TextureView,
    hdr_pipeline: wgpu::RenderPipeline,
    hdr_group: wgpu::BindGroup,
    depth_pipeline: wgpu::RenderPipeline,
    depth_group: wgpu::BindGroup,
}

impl RenderScaleUpscaler {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        hdr: &wgpu::Texture,
        depth: &wgpu::TextureView,
        render: [u32; 2],
        out: [u32; 2],
    ) -> Result<Self, Any> {
        use wgpu::TextureUsages as U;
        check_output_extent(out)?;
        check_output_extent(render)?;
        let hdr_format = hdr.format();
        let hdr_out = tex(
            device,
            "render-scale HDR output",
            out,
            hdr_format,
            U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        );
        let hdr_out_v = hdr_out.create_view(&Default::default());
        let depth_out = tex(
            device,
            "render-scale depth output",
            out,
            wgpu::TextureFormat::Depth32Float,
            U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING,
        );
        let depth_out_v = depth_out.create_view(&Default::default());

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("render-scale linear clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let hlayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-scale HDR"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let hmodule = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-scale HDR shader"),
            source: wgpu::ShaderSource::Wgsl(RENDER_SCALE_HDR_WGSL.into()),
        });
        let hpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-scale HDR"),
            bind_group_layouts: &[Some(&hlayout)],
            immediate_size: 0,
        });
        let hdr_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-scale HDR resample"),
            layout: Some(&hpl),
            vertex: wgpu::VertexState {
                module: &hmodule,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &hmodule,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(hdr_format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let src_hdr_v = hdr.create_view(&Default::default());
        let hdr_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-scale HDR"),
            layout: &hlayout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src_hdr_v) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });

        let dlayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("render-scale depth"),
            entries: &[depth_entry(0), ubo_entry(1)],
        });
        let dmodule = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("render-scale depth shader"),
            source: wgpu::ShaderSource::Wgsl(UPSAMPLE_WGSL.into()),
        });
        let dpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("render-scale depth"),
            bind_group_layouts: &[Some(&dlayout)],
            immediate_size: 0,
        });
        let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render-scale depth resample"),
            layout: Some(&dpl),
            vertex: wgpu::VertexState {
                module: &dmodule,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &dmodule,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let up_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-scale depth params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut up = [0u8; 16];
        for (i, v) in [
            render[0] as f32 / out[0] as f32,
            render[1] as f32 / out[1] as f32,
            render[0] as f32,
            render[1] as f32,
        ]
        .iter()
        .enumerate()
        {
            up[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&up_params, 0, &up);
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("render-scale depth"),
            layout: &dlayout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)) },
                wgpu::BindGroupEntry { binding: 1, resource: up_params.as_entire_binding() },
            ],
        });

        Ok(Self {
            render,
            out,
            hdr_out,
            hdr_out_v,
            depth_out,
            depth_out_v,
            hdr_pipeline,
            hdr_group,
            depth_pipeline,
            depth_group,
        })
    }

    pub fn output(&self) -> &wgpu::Texture {
        &self.hdr_out
    }

    pub fn depth_out(&self) -> &wgpu::Texture {
        &self.depth_out
    }

    pub fn depth_out_view(&self) -> &wgpu::TextureView {
        &self.depth_out_v
    }

    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        {
            let colors = [Some(wgpu::RenderPassColorAttachment {
                view: &self.hdr_out_v,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-scale HDR resample"),
                color_attachments: &colors,
                ..Default::default()
            });
            pass.set_pipeline(&self.hdr_pipeline);
            pass.set_bind_group(0, &self.hdr_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render-scale depth resample"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_out_v,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.depth_pipeline);
            pass.set_bind_group(0, &self.depth_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

/// Failed DLSS SR evaluations in a row after which the run
/// leaves SR for the plain path at the output size (AUTHORED: a few frames, so a one-off failure does not switch).
const FAIL_RUN_LEAVE: u32 = 3;

/// dlsskeys OP2: the DLSS Sharpness of an evaluation. The original passes its "Sharpening" setting / 100 (the
/// same value as the final upsample's CB4[1].z; STATIC, cleanup),
/// so the live Options row reaches DLSS SR too. `D2R_DLSS_SR_SHARPNESS` set = that value instead (HOST, A/B).
/// Whether the running DLSS runtime still honours Sharpness is UNRESOLVED (newer SR presets may ignore it).
fn sharpness(fixed: f32) -> f32 {
    static OVERRIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OVERRIDE.get_or_init(|| std::env::var("D2R_DLSS_SR_SHARPNESS").is_ok_and(|v| v.trim().parse::<f32>().is_ok())) {
        return fixed;
    }
    crate::map_display::upsample_sharpen(crate::map_display::sharpening_setting())
}

/// dlsskeys TEST ONLY (GPU holds, never set by the viewer): `D2R_SR_TEST_EVAL_FAIL=<n>` makes every DLSS SR
/// evaluation from evaluation `n` on report the observed error (0xBAD00007, NGX not initialised) without
/// calling NGX, to prove the native fallback leaves a picture.
#[cfg(feature = "dlss-sr")]
fn test_eval_fail(n: u64) -> Option<d2r_ngx_sr::SrError> {
    static FROM: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let from = *FROM.get_or_init(|| {
        let v = std::env::var("D2R_SR_TEST_EVAL_FAIL").ok().and_then(|v| v.trim().parse::<u64>().ok());
        if let Some(n) = v {
            println!("1245 TEST ONLY (D2R_SR_TEST_EVAL_FAIL={n}): DLSS SR evaluations from {n} on report 0xBAD00007 without calling NGX");
        }
        v
    });
    from.filter(|&f| n >= f).map(|_| d2r_ngx_sr::SrError::Ngx { call: "Evaluate", code: 0xBAD0_0007 })
}

/// The viewer's SR owner (one per scene).
pub struct ViewerSr {
    pub mode: Mode,
    pub render: [u32; 2],
    pub out: [u32; 2],
    published: bool,
    /// Always Some while the owner runs; None only after [`Self::park_ngx`] handed it on (dlsskeys SR freeze).
    #[cfg(feature = "dlss-sr")]
    ngx: Option<d2r_ngx_sr::SrNgx>,
    #[cfg(feature = "dlss-sr")]
    feature: Option<d2r_ngx_sr::SrFeature>,
    /// dlsskeys SR freeze: the next feature of a live switch, made on this owner's NGX before the scene changed.
    #[cfg(feature = "dlss-sr")]
    staged: Option<Staged>,
    output: wgpu::Texture,
    depth_out: wgpu::Texture,
    depth_out_v: wgpu::TextureView,
    depth_r32: wgpu::Texture,
    depth_r32_v: wgpu::TextureView,
    mvec: wgpu::Texture,
    mvec_v: wgpu::TextureView,
    exposure: wgpu::Texture,
    probe: wgpu::Texture,
    probe_hdr: wgpu::Texture,
    transport: wgpu::RenderPipeline,
    transport_group: wgpu::BindGroup,
    transport_params: wgpu::Buffer,
    upsample: wgpu::RenderPipeline,
    upsample_group: wgpu::BindGroup,
    /// dlsskeys SR freeze: the bind group layouts of the two HOST passes ([`Self::retarget`] binds a new depth).
    transport_layout: wgpu::BindGroupLayout,
    upsample_layout: wgpu::BindGroupLayout,
    sharpness: f32,
    /// Diagnostic `D2R_DLSS_SR_DIAG=copy` (render = output only): the scene HDR is copied to the
    /// output and NGX is not evaluated, to split SR wiring effects from the DLSS result. Never set
    /// in a package.
    diag_copy: bool,
    /// DIAGNOSTIC D2R_DLSS_SR_DIAG=velocity: the velocity target shown in the SR output (no NGX).
    diag_velocity: Option<(wgpu::ComputePipeline, wgpu::BindGroup)>,
    n: u64,
    reset: bool,
    jitter: (f32, f32),
    prev_jitter: (f32, f32),
    cur_vp: Option<M4>,
    prev_vp: Option<M4>,
    /// Stage B: original velocity draws recorded (total) and frames with at least one draw.
    velocity_draws: u64,
    velocity_frames: u64,
    gpu_ms: Vec<f64>,
    window_ms: Vec<f64>,
    failures: u64,
    first_error: Option<String>,
    /// Failed evaluations in a row (dlsskeys: the run leaves SR after FAIL_RUN_LEAVE of them).
    fail_run: u32,
    receipt: serde_json::Value,
}

fn tex(device: &wgpu::Device, label: &str, size: [u32; 2], format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
}

fn depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}
fn ubo_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }
}

impl ViewerSr {
    /// Opens NGX and creates the feature when SR was configured; `depth` = the render-size scene
    /// depth view. Ok(None) when SR is off. An error when SR was requested and cannot run (the
    /// scene is already sized for SR; unset D2R_DLSS_SR).
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView) -> Result<Option<Self>, Any> {
        Self::new_live(device, queue, depth, None)
    }
    /// dlsskeys UI11: [`Self::new`] with the NGX a live switch opened (None = opened here, as at the start).
    pub fn new_live(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView, live: Option<LiveNgx>) -> Result<Option<Self>, Any> {
        let (mode, render) = {
            let c = config();
            match (c.mode, c.render) {
                (Some(m), Some(r)) => (m, r),
                _ => return Ok(None),
            }
        };
        let mut sr = Self::build_at(device, queue, depth, mode, render, super::extent::ext(), live)?;
        sr.published = true;
        Ok(Some(sr))
    }

    /// Build SR for the proposed output and its new render-size depth view. A failed or
    /// discarded preparation leaves the committed configuration and motion history alone.
    pub fn prepare_at(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView, mode: Mode, render: [u32; 2], out: [u32; 2], live: Option<LiveNgx>) -> Result<Self, Any> {
        check_output_extent(out)?;
        check_output_extent(render)?;
        if !super::scene_hooks::ngx_owner_on() {
            return Err("live SR resize needs the shared NGX owner".into());
        }
        Self::build_at(device, queue, depth, mode, render, out, live)
    }

    fn build_at(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView, mode: Mode, render: [u32; 2], out: [u32; 2], live: Option<LiveNgx>) -> Result<Self, Any> {
        Self::build_src(device, queue, depth, mode, render, out, Src::Open(live))
    }

    #[allow(clippy::too_many_arguments)]
    fn build_src(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView, mode: Mode, render: [u32; 2], out: [u32; 2], src: Src) -> Result<Self, Any> {
        use wgpu::TextureUsages as U;
        let output = tex(device, "1162 SR output Rgba16F", out, wgpu::TextureFormat::Rgba16Float, U::STORAGE_BINDING | U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST);
        // wgpu zero-initialises a texture it believes unwritten on its first read, which would
        // overwrite the NGX output: one full write marks it initialised (tracker state COPY_DST).
        let zero = vec![0u8; out[0] as usize * out[1] as usize * 8];
        queue.write_texture(output.as_image_copy(), &zero, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(out[0] * 8), rows_per_image: Some(out[1]) }, wgpu::Extent3d { width: out[0], height: out[1], depth_or_array_layers: 1 });
        drop(zero);
        let depth_out = tex(device, "1162 output-size depth (HOST nearest upsample)", out, wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING);
        let exposure = tex(device, "1162 SR exposure 1x1", [1, 1], wgpu::TextureFormat::R32Float, U::TEXTURE_BINDING | U::COPY_DST);
        queue.write_texture(exposure.as_image_copy(), &1.0f32.to_le_bytes(), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) }, wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 });
        let probe = tex(device, "1162 state probe 1x1", [1, 1], wgpu::TextureFormat::Rgba16Float, U::COPY_DST);
        let probe_hdr = tex(device, "1162 state probe 1x1 (HDR format, formats)", [1, 1], crate::formats::hdr_format(), U::COPY_DST);
        let depth_out_v = depth_out.create_view(&Default::default());

        let transport_params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("1162 transport params"), size: 160, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let tlayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1162 transport"), entries: &[depth_entry(0), ubo_entry(1)] });
        let tmodule = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("1162 HOST transport"), source: wgpu::ShaderSource::Wgsl(TRANSPORT_WGSL.into()) });
        let tpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("1162 transport"), bind_group_layouts: &[Some(&tlayout)], immediate_size: 0 });
        let transport = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("1162 HOST depth + camera-only velocity"),
            layout: Some(&tpl),
            vertex: wgpu::VertexState { module: &tmodule, entry_point: Some("vertex"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &tmodule,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::R32Float.into()), Some(wgpu::TextureFormat::Rg16Float.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let ulayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("1162 upsample"), entries: &[depth_entry(0), ubo_entry(1)] });
        let umodule = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("1162 HOST depth upsample"), source: wgpu::ShaderSource::Wgsl(UPSAMPLE_WGSL.into()) });
        let upl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("1162 upsample"), bind_group_layouts: &[Some(&ulayout)], immediate_size: 0 });
        let upsample = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("1162 HOST depth upsample"),
            layout: Some(&upl),
            vertex: wgpu::VertexState { module: &umodule, entry_point: Some("vertex"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Always), stencil: Default::default(), bias: Default::default() }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &umodule, entry_point: Some("fragment"), compilation_options: Default::default(), targets: &[] }),
            multiview_mask: None,
            cache: None,
        });
        let RenderBound { depth_r32, depth_r32_v, mvec, mvec_v, transport_group, upsample_group } = render_bound(device, queue, depth, render, out, &tlayout, &ulayout, &transport_params);
        let diag_copy = std::env::var("D2R_DLSS_SR_DIAG").is_ok_and(|v| v == "copy") && render == out;
        if diag_copy {
            println!("1162 DLSS SR DIAGNOSTIC: D2R_DLSS_SR_DIAG=copy, the scene HDR is copied to the SR output and NGX is not evaluated");
        }
        let diag_velocity = if std::env::var("D2R_DLSS_SR_DIAG").is_ok_and(|v| v == "velocity") {
            println!("1162 DLSS SR DIAGNOSTIC: D2R_DLSS_SR_DIAG=velocity, the SR output shows the velocity target (0.5 + 0.25 x pixels; red = x, green = y) and NGX is not evaluated");
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("1162 DIAGNOSTIC velocity view"), source: wgpu::ShaderSource::Wgsl(DIAG_VELOCITY_WGSL.into()) });
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("1162 DIAGNOSTIC velocity view"), layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("1162 DIAGNOSTIC velocity view"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&mvec_v) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&output.create_view(&Default::default())) }],
            });
            Some((pipeline, group))
        } else {
            None
        };
        let sharpness = sharpness_env();

        #[cfg(feature = "dlss-sr")]
        let (ngx, feature, receipt) = match src {
            Src::Open(live) => {
                let mut ngx = match live {
                    Some(LiveNgx(n)) => n,
                    None => open_ngx(device, queue)?,
                };
                let (feature, receipt) = create_feature(&mut ngx, mode, render, out, sharpness)?;
                (Some(ngx), Some(feature), receipt)
            }
            Src::Ready(mut ready) => match (ready.ngx.take(), ready.staged.take()) {
                (Some(ngx), Some(st)) if (st.mode, st.render, st.out) == (mode, render, out) => (Some(ngx), Some(st.feature), st.receipt),
                (ngx, st) => {
                    (ready.ngx, ready.staged) = (ngx, st); // released by the ready's drop
                    return Err("1162 DLSS SR: the prepared feature does not match this owner".into());
                }
            },
        };
        #[cfg(not(feature = "dlss-sr"))]
        let receipt = {
            let _ = (mode, src);
            return Err("1162 DLSS SR: built without the dlss-sr feature".into());
        };
        #[allow(unreachable_code)]
        Ok(ViewerSr {
            mode,
            render,
            out,
            published: false,
            #[cfg(feature = "dlss-sr")]
            ngx,
            #[cfg(feature = "dlss-sr")]
            feature,
            #[cfg(feature = "dlss-sr")]
            staged: None,
            output,
            depth_out,
            depth_out_v,
            depth_r32,
            depth_r32_v,
            mvec,
            mvec_v,
            exposure,
            probe,
            probe_hdr,
            transport,
            transport_group,
            transport_params,
            upsample,
            upsample_group,
            transport_layout: tlayout,
            upsample_layout: ulayout,
            sharpness,
            diag_copy,
            diag_velocity,
            n: 0,
            reset: true,
            jitter: (0.0, 0.0),
            prev_jitter: (0.0, 0.0),
            cur_vp: None,
            prev_vp: None,
            velocity_draws: 0,
            velocity_frames: 0,
            gpu_ms: Vec::new(),
            window_ms: Vec::new(),
            failures: 0,
            first_error: None,
            fail_run: 0,
            receipt,
        })
    }

    /// dlsskeys SR freeze, step 1 of a live switch from this owner to `mode` (NGX work first, before the scene
    /// changes): the running feature is released and the new one created on this owner's NGX and staged (one feature
    /// in VRAM at a time). When NGX refuses the new configuration the previous one (which it accepted before) is
    /// created again: `kept` = this owner runs on unchanged (a new history); otherwise it has no feature and the run
    /// must leave SR (the host's `sr_switch_failed` (viewer: live)). The scene is not touched here.
    pub fn begin_switch(&mut self, mode: Mode, render: [u32; 2], out: [u32; 2]) -> Result<(), SrSwitchFail> {
        let kept = |error: String| SrSwitchFail { error, kept: true };
        check_output_extent(render).map_err(|e| kept(e.to_string()))?;
        check_output_extent(out).map_err(|e| kept(e.to_string()))?;
        #[cfg(feature = "dlss-sr")]
        {
            let sharpness = self.sharpness;
            let ngx = self.ngx.as_mut().ok_or_else(|| kept("the running SR owner holds no NGX".into()))?;
            let ms = ngx.drain_gpu_ms();
            self.gpu_ms.extend(ms);
            if let Some(st) = self.staged.take() {
                ngx.release(st.feature);
            }
            let old = self.feature.take();
            // The running feature's CreateSpec, from this owner's own mode, render and output: every feature is made by
            // create_feature from exactly these (build, retarget and the kept path below keep them in step). Not
            // `SrFeature::spec`: the crate's stub SrFeature (built without the official NGX SDK) has no such field.
            let old_spec = old.as_ref().map(|_| spec(self.mode, self.render, self.out));
            if let Some(f) = old {
                ngx.release(f);
            }
            match create_feature(ngx, mode, render, out, sharpness) {
                Ok((feature, receipt)) => {
                    self.staged = Some(Staged { feature, receipt, mode, render, out });
                    Ok(())
                }
                Err(e) => {
                    let again = old_spec.map(|spec| ngx.create(spec));
                    match again {
                        Some(Ok(f)) => {
                            println!("1162 DLSS SR: live switch to {} refused ({e}); the previous feature ({} render {}x{}) made again", mode.name(), self.mode.name(), self.render[0], self.render[1]);
                            self.feature = Some(f);
                            self.reset = true;
                            Err(kept(e.to_string()))
                        }
                        Some(Err(e2)) => Err(SrSwitchFail { error: format!("{e}; the previous feature again: {e2}"), kept: false }),
                        None => Err(SrSwitchFail { error: format!("{e}; no previous feature"), kept: false }),
                    }
                }
            }
        }
        #[cfg(not(feature = "dlss-sr"))]
        {
            let _ = mode;
            Err(kept("1162 DLSS SR: built without the dlss-sr feature".into()))
        }
    }

    /// dlsskeys SR freeze, step 2 at the same output (after the scene targets were made at the staged render size):
    /// this owner is kept with its NGX (no Shutdown1 and no second Init: the traces had 3.2-5.0 s on the frame thread
    /// for that), the output-size textures (the display chain's input and the output depth stay the objects it bound)
    /// and the four pipelines. The previous run's receipt is written as at a drop; the render-size textures and bind
    /// groups follow the new scene depth `depth`; the staged feature starts a new history and jitter sequence, as a
    /// fresh owner does. No NGX call. Err only without a staged feature for this output (an invariant of the caller).
    pub fn retarget(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView) -> Result<(), Any> {
        #[cfg(feature = "dlss-sr")]
        {
            let st = match self.staged.take() {
                Some(st) if st.out == self.out => st,
                other => {
                    self.staged = other;
                    return Err("1162 DLSS SR: no staged feature for this output".into());
                }
            };
            let (out, render) = (self.out, st.render);
            self.close();
            let rb = render_bound(device, queue, depth, render, out, &self.transport_layout, &self.upsample_layout, &self.transport_params);
            (self.depth_r32, self.depth_r32_v, self.mvec, self.mvec_v, self.transport_group, self.upsample_group) = (rb.depth_r32, rb.depth_r32_v, rb.mvec, rb.mvec_v, rb.transport_group, rb.upsample_group);
            if let Some((pipeline, group)) = &mut self.diag_velocity {
                *group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("1162 DIAGNOSTIC velocity view"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&self.mvec_v) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.output.create_view(&Default::default())) }],
                });
            }
            self.diag_copy = std::env::var("D2R_DLSS_SR_DIAG").is_ok_and(|v| v == "copy") && render == out;
            self.feature = Some(st.feature);
            self.receipt = st.receipt;
            self.mode = st.mode;
            self.render = render;
            self.n = 0;
            self.reset = true;
            self.jitter = (0.0, 0.0);
            self.prev_jitter = (0.0, 0.0);
            self.cur_vp = None;
            self.prev_vp = None;
            self.velocity_draws = 0;
            self.velocity_frames = 0;
            self.gpu_ms.clear();
            self.window_ms.clear();
            self.failures = 0;
            self.first_error = None;
            self.fail_run = 0;
            self.published = true;
            Ok(())
        }
        #[cfg(not(feature = "dlss-sr"))]
        {
            let _ = (device, queue, depth);
            Err("1162 DLSS SR: built without the dlss-sr feature".into())
        }
    }

    /// dlsskeys SR freeze: ends this owner (receipt written, as at a drop) and hands its NGX on together with the
    /// feature [`Self::begin_switch`] staged on it, for a new owner at another output (or D2R_SR_RETARGET=0).
    /// None without a staged feature (the NGX then ends with this owner).
    #[allow(unused_mut)]
    pub fn into_ready(mut self) -> Option<ReadyFeature> {
        #[cfg(feature = "dlss-sr")]
        {
            let staged = self.staged.take();
            self.close();
            match (staged, self.ngx.take()) {
                (Some(st), Some(ngx)) => Some(ReadyFeature { ngx: Some(ngx), staged: Some(st) }),
                (st, ngx) => {
                    self.staged = st;
                    self.ngx = ngx;
                    None
                }
            }
        }
        #[cfg(not(feature = "dlss-sr"))]
        None
    }

    /// dlsskeys SR freeze: the new owner of a live switch on a feature made before the scene changed
    /// ([`prepare_feature`] or [`Self::into_ready`]); `depth` = the new render-size scene depth. No NGX call.
    pub fn new_ready(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView, ready: ReadyFeature) -> Result<Option<Self>, Any> {
        #[cfg(feature = "dlss-sr")]
        let (mode, render, out) = match ready.staged.as_ref() {
            Some(st) => (st.mode, st.render, st.out),
            None => return Err("1162 DLSS SR: the prepared feature is empty".into()),
        };
        #[cfg(not(feature = "dlss-sr"))]
        let (mode, render, out) = (Mode::Quality, [0, 0], [0, 0]);
        let mut sr = Self::build_src(device, queue, depth, mode, render, out, Src::Ready(ready))?;
        sr.published = true;
        Ok(Some(sr))
    }

    /// dlsskeys SR freeze: ends this owner (feature released, receipt written, as at a drop) and hands its NGX on
    /// without Shutdown1: to the next owner of a live switch, or parked while SR is off (a later SR on reuses it).
    pub fn park_ngx(mut self) -> Option<LiveNgx> {
        self.close();
        #[cfg(feature = "dlss-sr")]
        let n = self.ngx.take().map(LiveNgx);
        #[cfg(not(feature = "dlss-sr"))]
        let n = None;
        n
    }

    /// The end of one feature (drop, [`Self::retarget`], [`Self::park_ngx`]): SR lists drained, the feature
    /// released, and for a published owner the previous-VP override cleared and the receipt written once.
    fn close(&mut self) {
        #[cfg(feature = "dlss-sr")]
        if let Some(ngx) = self.ngx.as_mut() {
            let ms = ngx.drain_gpu_ms();
            self.gpu_ms.extend(ms);
            if let Some(f) = self.feature.take() {
                ngx.release(f);
            }
            if let Some(st) = self.staged.take() {
                ngx.release(st.feature);
            }
        }
        if !self.published {
            return;
        }
        self.published = false;
        d2r_map::bank_template::set_viewer_previous_vp(None);
        let r = self.receipt();
        println!("1162 DLSS SR: done, {} evaluations, evaluate GPU ms {} , failures {}", self.n, r["evaluate_gpu_ms"], self.failures);
        let dir = config().out_dir.clone();
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::write(dir.join("sr.json"), serde_json::to_string_pretty(&r).unwrap_or_default());
        }
    }

    /// Activate a staged SR owner at the scene's output-extent commit. Its first evaluation
    /// starts a new SR history and jitter sequence, regardless of the previous owner's mode.
    pub fn publish_extent(&mut self) {
        live_config_at(Some(self.mode), self.render, self.out);
        self.published = true;
    }

    /// The SR output (output extent, Rgba16F): the display chain input.
    pub fn output(&self) -> &wgpu::Texture {
        &self.output
    }
    /// Output-size depth (HOST nearest upsample) for the atmosphere and NR.
    pub fn depth_out(&self) -> &wgpu::Texture {
        &self.depth_out
    }
    pub fn depth_out_view(&self) -> &wgpu::TextureView {
        &self.depth_out_v
    }
    /// Next evaluation starts a new history (teleport, act change).
    pub fn request_reset(&mut self) {
        self.reset = true;
    }

    /// Before any scene pass: the original jitter of this evaluation on the projection (render
    /// size) and the jittered view-projection for the velocity transport.
    pub fn begin_frame(&mut self, view: &M4, projection: &mut M4) {
        #[cfg(feature = "dlss-sr")]
        let j = d2r_ngx_sr::halton_jitter(self.n);
        #[cfg(not(feature = "dlss-sr"))]
        let j = (0.0, 0.0);
        self.jitter = j;
        *projection = crate::map_smaa::jittered(projection, [j.0, j.1], (self.render[0], self.render[1]));
        let cur = mul(view, projection);
        self.cur_vp = Some(cur);
        // Stage B: CB3[29..32] of every bank = the previous jittered VP (the current one on a
        // reset or the first evaluation), as the original writes it in DLSS mode.
        let prev = if self.reset { cur } else { self.prev_vp.unwrap_or(cur) };
        d2r_map::bank_template::set_viewer_previous_vp(Some(prev));
    }

    /// Stage B: the original velocity draws (`draw`, the player actor) over the stage A vectors
    /// at render size, depth-tested against the scene depth (read only). Returns the draw count.
    pub fn record_velocity(&mut self, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView, draw: impl FnOnce(&mut wgpu::RenderPass<'_>) -> usize) -> usize {
        let n = {
            let ops = wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1162 stage B original velocity (player: vs_models_shadows_v-4 + ps_models_velocity_p-0 / ps_hair_velocity_p-0)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &self.mvec_v, depth_slice: None, resolve_target: None, ops })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }),
                ..Default::default()
            });
            draw(&mut pass)
        };
        self.velocity_draws += n as u64;
        self.velocity_frames += u64::from(n > 0);
        if let Some((pipeline, group)) = &self.diag_velocity {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("1162 DIAGNOSTIC velocity view"), timestamp_writes: None });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(self.out[0].div_ceil(8), self.out[1].div_ceil(8), 1);
        }
        n
    }

    /// Records the SR inputs after the last scene pass (particles): depth R32F + velocity at render
    /// size, the output-size depth, and 1x1 copies that leave the colour and output textures in a
    /// known tracker state (COPY_SRC) for the NGX list.
    pub fn encode_inputs(&mut self, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture) {
        let (w, h) = (self.render[0] as f32, self.render[1] as f32);
        let cur = self.cur_vp.unwrap_or([1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]);
        let inv = inverse(&cur).unwrap_or(cur);
        let prev = if self.reset { cur } else { self.prev_vp.unwrap_or(cur) };
        let (dj0, dj1) = if self.reset { (0.0, 0.0) } else { (self.jitter.0 - self.prev_jitter.0, self.jitter.1 - self.prev_jitter.1) };
        let mut b = vec![0u8; 160];
        for (i, v) in inv.iter().chain(prev.iter()).chain([w, h, 1. / w, 1. / h, dj0 / w, -dj1 / h, 0., 0.].iter()).enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.transport_params, 0, &b);
        {
            let ops = wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store };
            let colors = [
                Some(wgpu::RenderPassColorAttachment { view: &self.depth_r32_v, depth_slice: None, resolve_target: None, ops }),
                Some(wgpu::RenderPassColorAttachment { view: &self.mvec_v, depth_slice: None, resolve_target: None, ops }),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("1162 HOST SR depth + camera-only velocity (stage A)"), color_attachments: &colors, ..Default::default() });
            pass.set_pipeline(&self.transport);
            pass.set_bind_group(0, &self.transport_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1162 HOST output-size depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &self.depth_out_v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                ..Default::default()
            });
            pass.set_pipeline(&self.upsample);
            pass.set_bind_group(0, &self.upsample_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let one = wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 };
        encoder.copy_texture_to_texture(hdr.as_image_copy(), self.probe_hdr.as_image_copy(), one);
        encoder.copy_texture_to_texture(self.output.as_image_copy(), self.probe.as_image_copy(), one);
        if self.diag_copy && hdr.format() == self.output.format() { // The diagnostic copy needs equal formats
            encoder.copy_texture_to_texture(hdr.as_image_copy(), self.output.as_image_copy(), wgpu::Extent3d { width: self.out[0], height: self.out[1], depth_or_array_layers: 1 });
        }
    }

    /// Executes the NGX evaluation on the queue (after the submit of `encode_inputs`, before the
    /// submit that reads the output). Failures are counted and printed once; the frame then shows
    /// the previous output.
    pub fn evaluate(&mut self, hdr: &wgpu::Texture) {
        #[cfg(feature = "dlss-sr")]
        {
            use d2r_ngx_sr as sr;
            use sr::SrState as S;
            if let (Some(f), Some(ngx)) = (self.feature.as_ref().filter(|_| !self.diag_copy && self.diag_velocity.is_none()), self.ngx.as_mut()) {
                let t = sr::SrTextures { color: (hdr, S::CopySrc), depth: (&self.depth_r32, S::RenderTarget), mvec: (&self.mvec, S::RenderTarget), exposure: Some((&self.exposure, S::CopyDst)), output: (&self.output, S::CopySrc) };
                let e = sr::EvalInput {
                    jitter: (self.jitter.0, -self.jitter.1),
                    mv_scale: (-(self.render[0] as f32), -(self.render[1] as f32)),
                    reset: self.reset,
                    sharpness: sharpness(self.sharpness),
                    render_w: self.render[0],
                    render_h: self.render[1],
                    pre_exposure: 0.0,
                };
                if let Err(e) = test_eval_fail(self.n).map_or_else(|| ngx.evaluate(f, &t, &e), Err) {
                    self.failures += 1;
                    self.fail_run += 1;
                    if self.first_error.is_none() {
                        println!("1162 DLSS SR: evaluate failed at evaluation {}: {e}", self.n);
                        self.first_error = Some(e.to_string());
                    }
                    if self.fail_run == FAIL_RUN_LEAVE {
                        super::scene_hooks::sr_failed(&e.to_string(), self.fail_run);
                    }
                } else {
                    self.fail_run = 0;
                }
            }
            let ms = self.ngx.as_mut().map(|n| n.take_gpu_ms()).unwrap_or_default();
            self.window_ms.extend_from_slice(&ms);
            self.gpu_ms.extend(ms);
        }
        #[cfg(not(feature = "dlss-sr"))]
        let _ = hdr;
        self.prev_vp = self.cur_vp.take();
        self.prev_jitter = self.jitter;
        self.reset = false;
        self.n += 1;
        if self.n % 300 == 0 && !self.window_ms.is_empty() {
            let (p50, p90) = pct(&mut self.window_ms);
            println!("1162 DLSS SR: {} evaluations, evaluate GPU ms p50 {p50:.3} p90 {p90:.3} (last {}), failures {}", self.n, self.window_ms.len(), self.failures);
            self.window_ms.clear();
        }
    }

    /// Receipt (also written to sr.json in the run folder on drop).
    pub fn receipt(&self) -> serde_json::Value {
        let mut r = self.receipt.clone();
        let mut all = self.gpu_ms.clone();
        let (p50, p90) = pct(&mut all);
        r["evaluations"] = self.n.into();
        r["failures"] = self.failures.into();
        r["stage_b_velocity"] = serde_json::json!({"draws": self.velocity_draws, "frames": self.velocity_frames, "off_switch": "D2R_DLSS_SR_VELOCITY=0"});
        r["first_error"] = self.first_error.clone().into();
        r["evaluate_gpu_ms"] = serde_json::json!({"samples": all.len(), "p50": p50, "p90": p90});
        r
    }
}

fn pct(v: &mut [f64]) -> (f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.9))
}

impl Drop for ViewerSr {
    fn drop(&mut self) {
        self.close();
    }
}

/// The D2R_DLSS_SR_SHARPNESS fallback of the SR Sharpness (the live Sharpening row overrides it per evaluation).
fn sharpness_env() -> f32 {
    std::env::var("D2R_DLSS_SR_SHARPNESS").ok().and_then(|s| s.parse().ok()).unwrap_or(0.0f32)
}

/// dlsskeys SR freeze: a live switch's NGX step failed ([`ViewerSr::begin_switch`]). `kept` = the running
/// owner still has a feature (the previous configuration); false = it has none and the run leaves SR.
#[derive(Debug)]
pub struct SrSwitchFail {
    pub error: String,
    pub kept: bool,
}

/// A feature made on its NGX for a later owner (begin_switch / prepare_feature).
#[cfg(feature = "dlss-sr")]
struct Staged {
    feature: d2r_ngx_sr::SrFeature,
    receipt: serde_json::Value,
    mode: Mode,
    render: [u32; 2],
    out: [u32; 2],
}

/// dlsskeys SR freeze: an SR feature created before a live switch changes the scene, with the NGX that owns it.
/// Dropped unused, the feature is released through that NGX and the NGX ends (lease) with it.
pub struct ReadyFeature {
    #[cfg(feature = "dlss-sr")]
    ngx: Option<d2r_ngx_sr::SrNgx>,
    #[cfg(feature = "dlss-sr")]
    staged: Option<Staged>,
}
impl Drop for ReadyFeature {
    fn drop(&mut self) {
        #[cfg(feature = "dlss-sr")]
        if let (Some(ngx), Some(st)) = (self.ngx.as_mut(), self.staged.take()) {
            let _ = ngx.drain_gpu_ms();
            ngx.release(st.feature);
        }
    }
}

/// Where a new owner's feature comes from: made at the build (the start, WM1 resize) or made before (live switch).
enum Src {
    Open(Option<LiveNgx>),
    #[cfg_attr(not(feature = "dlss-sr"), allow(dead_code))]
    Ready(ReadyFeature),
}

/// dlsskeys SR freeze: the feature of a live switch to SR on, made before the scene changes, on `live` (the
/// worker's or the parked NGX; None = opened here, as the start does). Err hands the NGX back (re-parked by the
/// caller) so a refused configuration leaves the scene, the store and the NGX as they were.
pub fn prepare_feature(device: &wgpu::Device, queue: &wgpu::Queue, live: Option<LiveNgx>, mode: Mode, render: [u32; 2], out: [u32; 2]) -> Result<ReadyFeature, (Any, Option<LiveNgx>)> {
    if let Err(e) = check_output_extent(render).and_then(|_| check_output_extent(out)) {
        return Err((e, live));
    }
    #[cfg(feature = "dlss-sr")]
    {
        let mut ngx = match live {
            Some(LiveNgx(n)) => n,
            None => open_ngx(device, queue).map_err(|e| (e, None))?,
        };
        match create_feature(&mut ngx, mode, render, out, sharpness_env()) {
            Ok((feature, receipt)) => Ok(ReadyFeature { ngx: Some(ngx), staged: Some(Staged { feature, receipt, mode, render, out }) }),
            Err(e) => Err((e, Some(LiveNgx(ngx)))),
        }
    }
    #[cfg(not(feature = "dlss-sr"))]
    {
        let _ = (device, queue, mode);
        Err(("1162 DLSS SR: built without the dlss-sr feature".into(), live))
    }
}

/// The render-size inputs of the SR owner and the bind groups of the two HOST passes over the scene depth `depth`.
struct RenderBound {
    depth_r32: wgpu::Texture,
    depth_r32_v: wgpu::TextureView,
    mvec: wgpu::Texture,
    mvec_v: wgpu::TextureView,
    transport_group: wgpu::BindGroup,
    upsample_group: wgpu::BindGroup,
}

#[allow(clippy::too_many_arguments)]
fn render_bound(device: &wgpu::Device, queue: &wgpu::Queue, depth: &wgpu::TextureView, render: [u32; 2], out: [u32; 2], tlayout: &wgpu::BindGroupLayout, ulayout: &wgpu::BindGroupLayout, transport_params: &wgpu::Buffer) -> RenderBound {
    use wgpu::TextureUsages as U;
    let depth_r32 = tex(device, "1162 SR depth R32F (HOST transport)", render, wgpu::TextureFormat::R32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING);
    let mvec = tex(device, "1162 SR velocity RG16F (STAGE A HOST camera-only)", render, wgpu::TextureFormat::Rg16Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING);
    let (depth_r32_v, mvec_v) = (depth_r32.create_view(&Default::default()), mvec.create_view(&Default::default()));
    let transport_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("1162 transport"),
        layout: tlayout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)) }, wgpu::BindGroupEntry { binding: 1, resource: transport_params.as_entire_binding() }],
    });
    let up_params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("1162 upsample params"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let up: Vec<u8> = [render[0] as f32 / out[0] as f32, render[1] as f32 / out[1] as f32, render[0] as f32, render[1] as f32].iter().flat_map(|v| v.to_le_bytes()).collect();
    queue.write_buffer(&up_params, 0, &up);
    let upsample_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("1162 upsample"),
        layout: ulayout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)) }, wgpu::BindGroupEntry { binding: 1, resource: up_params.as_entire_binding() }],
    });
    RenderBound { depth_r32, depth_r32_v, mvec, mvec_v, transport_group, upsample_group }
}

/// The CreateSpec of a viewer SR feature (the original create flags; the one place it is built).
#[cfg(feature = "dlss-sr")]
fn spec(mode: Mode, render: [u32; 2], out: [u32; 2]) -> d2r_ngx_sr::CreateSpec {
    d2r_ngx_sr::CreateSpec { render_w: render[0], render_h: render[1], out_w: out[0], out_h: out[1], mode: mode.ngx(), flags: d2r_ngx_sr::ORIGINAL_CREATE_FLAGS }
}

/// One SR feature on `ngx` (the start's create and receipt; a live switch's new owner or retarget makes it the same way).
#[cfg(feature = "dlss-sr")]
fn create_feature(ngx: &mut d2r_ngx_sr::SrNgx, mode: Mode, render: [u32; 2], out: [u32; 2], sharpness: f32) -> Result<(d2r_ngx_sr::SrFeature, serde_json::Value), Any> {
    use d2r_ngx_sr as sr;
    let cap = ngx.capability();
    let opt = ngx.optimal(mode.ngx(), out[0], out[1]);
    println!("1162 DLSS SR: {} ({})", opt.line(), cap.join(", "));
    if opt.render_w != render[0] || opt.render_h != render[1] {
        let inside = (opt.min_w..=opt.max_w).contains(&render[0]) && (opt.min_h..=opt.max_h).contains(&render[1]);
        println!("1162 DLSS SR: NOTE render {}x{} differs from the runtime's optimal {}x{} ({})", render[0], render[1], opt.render_w, opt.render_h, if inside { "inside its dynamic range" } else { "OUTSIDE its dynamic range" });
    }
    let spec = spec(mode, render, out);
    let feature = ngx.create(spec).map_err(|e| format!("1162 DLSS SR: {e}; unset D2R_DLSS_SR"))?;
    let log = ngx.take_log();
    let dll = sr::loaded_runtime();
    println!("1162 DLSS SR: created ({}); runtime {:?}", log.join(", "), dll);
    let receipt = serde_json::json!({
        "schema": "viewer-sr1162-v1",
        "mode": mode.name(), "render": render, "output": out,
        "create_flags": sr::ORIGINAL_CREATE_FLAGS, "ngx_log": log, "capability": cap, "optimal": opt.line(),
        "runtime": dll.map(|(p, v)| serde_json::json!({"path": p, "version": v})),
        "sharpness": sharpness,
        "motion_vectors": "STAGE A TEMPORARY HOST camera-only substitute; STAGE B original pass-0x4 draws of the player over it (map_velocity; monsters and other moving models UNRESOLVED)",
        "exposure": "1x1 = 1.0 (HYPOTHESIS), pre-exposure 0 -> 1.0",
        "lod_bias_cb10_13y": lod_bias(render, out),
        "human_approval": "none",
    });
    Ok((feature, receipt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_extents_follow_runtime_bounds_across_aspects() {
        for extent in [
            [2560, 1600],
            [1920, 1200],
            [2560, 1369],
            [1366, 768],
            [1280, 960],
            [1920, 1080],
            [3840, 2160],
            [3861, 2172],
            [3663, 2289],
            [4095, 1940],
            [3040, 1440],
            [3440, 1440],
            [1600, 900],
            [1280, 720],
            [1600, 1000],
        ] {
            assert!(check_output_extent(extent).is_ok(), "expected valid runtime extent {extent:?}");
        }
        for extent in [
            [0, 0],
            [0, 1080],
            [1920, 0],
            [3840, 2400],
            [4096, 2304],
            [4096, 4096],
            [5120, 1440],
            [5120, 2880],
            [7680, 4320],
            [4097, 2160],
            [2160, 4097],
        ] {
            assert!(check_output_extent(extent).is_err(), "expected invalid runtime extent {extent:?}");
        }
    }

    #[test]
    fn snap_aspect_scales_monotonically_across_rational_and_coprime_outputs() {
        let outputs = [
            [2560, 1369],
            [1366, 768],
            [2560, 1600],
            [3440, 1440],
            [3040, 1440],
            [1920, 1080],
        ];
        let fractions = [0.50f64, 0.58, 0.67, 0.75, 0.85, 1.00];
        for out in outputs {
            let mut prev = [0u32, 0u32];
            for r in fractions {
                let raw = [
                    ((f64::from(out[0]) * r) + 0.5).floor().max(1.0) as u32,
                    ((f64::from(out[1]) * r) + 0.5).floor().max(1.0) as u32,
                ];
                let snapped = snap_aspect(raw, out);
                assert!(snapped[0] > 0 && snapped[1] > 0, "{out:?} @ {r}: {snapped:?}");
                assert!(snapped[0] <= out[0] && snapped[1] <= out[1], "{out:?} @ {r}: {snapped:?} > {out:?}");
                assert!(snapped[0] <= 4096 && snapped[1] <= 4096, "{out:?} @ {r}: {snapped:?}");
                assert!(snapped[0] > prev[0] && snapped[1] > prev[1], "{out:?} @ {r}: non-monotonic {snapped:?} <= {prev:?}");
                let expected_h = f64::from(snapped[0]) * f64::from(out[1]) / f64::from(out[0]);
                assert!((f64::from(snapped[1]) - expected_h).abs() < 1.0, "{out:?} @ {r}: aspect err on {snapped:?}");
                if (r - 1.0).abs() < 1e-9 {
                    assert_eq!(snapped, out);
                } else {
                    assert!(snapped[0] < out[0] && snapped[1] < out[1], "{out:?} @ {r}: collapsed to native {snapped:?}");
                }
                prev = snapped;
            }
        }
        let laptop_75 = snap_aspect([1025, 576], [1366, 768]);
        assert_eq!(laptop_75, [1025, 576]);
        let coprime_75 = snap_aspect([1920, 1027], [2560, 1369]);
        assert_eq!(coprime_75, [1920, 1027]);
        assert_eq!(snap_aspect([4000, 2250], [3840, 2160]), [3840, 2160]);
        for out in [[2560, 1369], [1366, 768]] {
            let up = render_for(Mode::UltraPerformance, out);
            let perf = render_for(Mode::Performance, out);
            let bal = render_for(Mode::Balanced, out);
            let qual = render_for(Mode::Quality, out);
            assert!(up[0] < perf[0] && perf[0] < bal[0] && bal[0] < qual[0] && qual[0] < out[0], "{out:?}: {up:?} {perf:?} {bal:?} {qual:?}");
        }
    }

    #[test]
    fn render_sizes_dlss2_ratios() {
        assert_eq!(render_for(Mode::Quality, [3840, 2160]), [2560, 1440]);
        assert_eq!(render_for(Mode::Balanced, [3840, 2160]), [2224, 1251]);
        assert_eq!(render_for(Mode::Balanced, [1920, 1080]), [1120, 630]);
        assert_eq!(render_for(Mode::Performance, [3840, 2160]), [1920, 1080]);
        assert_eq!(render_for(Mode::UltraPerformance, [3840, 2160]), [1280, 720]);
        assert_eq!(render_for(Mode::Quality, [1920, 1080]), [1280, 720]);
        assert_eq!(render_for(Mode::Performance, [1920, 1080]), [960, 540]);
    }
    #[test]
    fn scale_lod_bias_only_applies_when_downscaling() {
        assert!(scale_lod_bias([960, 540], [1920, 1080]) < -0.9);
        assert!(scale_lod_bias([1440, 810], [1920, 1080]) < -0.3);
        assert_eq!(scale_lod_bias([1920, 1080], [1920, 1080]), 0.0);
        assert_eq!(scale_lod_bias([2880, 1620], [1920, 1080]), 0.0);
    }

    #[test]
    fn inverse_round_trip() {
        let m: M4 = [2., 0., 0., 0., 0., 3., 0., 0., 0., 0., 0., 1., 1., 2., 0.5, 0.];
        let i = inverse(&m).unwrap();
        let p = mul(&m, &i);
        for r in 0..4 {
            for c in 0..4 {
                assert!((p[r * 4 + c] - if r == c { 1. } else { 0. }).abs() < 1e-5);
            }
        }
    }
}
