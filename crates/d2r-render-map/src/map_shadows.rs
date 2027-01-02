//! Streamed-map directional shadows (owner 895).
//!
//! The original renders one directional shadow Texture2DArray (t39, two
//! slices: slice 0 = key light, slice 1 = character view) before the opaque
//! passes and samples it from the terrain/model/foliage pixel shaders through
//! the comparison sampler s6.
//!
//! This module owns:
//! - the original shadow settings (Shadow Quality option ->
//!   filter mode, directional resolution, two slices);
//! - the caster programs: original `vs_models_shadows_v` permutation 0 (precise)
//!   + `ps_models_shadows_p` permutation 0 (empty), prepared by the compiler
//!   (883 `prepare_controlled_graphics`) and created through 882 `create_pair`;
//! - the shared shadow array, its slice views and the s3/s6 samplers;
//! - per-window caster bindings over the content-shared uploaded Standard
//!   buffers, culled per model against the slice-0 light volume;
//! - the terrain receiver: the original Terrain PS re-projected with t39
//!   physical (`d2r_iridia_terrain::...::terrain_shadow`), bound as group 3 so the
//!   878 terrain window bind groups are reused unchanged;
//! - the CB10 receiver rows written into the per-frame terrain bank.
//!
//! Casters (STATIC): material types Standard, StandardBlend,
//! AlphaThreshold, Foliage, Hair, Default register the slice keys; Terrain, Grass, Clutter,
//! Water do not. The original draws the masked items without frustum culling; the per-model
//! light-clip cull here only skips draws that hardware clipping would discard (output-invariant).
//!
//! Caster state and gate (EMULATED D3D12 pipeline descriptor): depth
//! bias 0 / slope 0 / clamp 0, depth test GREATER with writes (reverse-Z, clear 0),
//! cull BACK with counter-clockwise front faces, cull NONE for `IsDoubleSided` materials
//! and Hair; an entity enters slice 0 iff its ModelDefinitionComponent shadowMask has
//! bit 0, slice 1 iff shadowMask & 0xc (see [`casts_into_slice`], [`CasterGate`]).
//! Mirrored placements (world det3 < 0, selector byte) bind the FRONT-cull
//! variant of the caster pipeline instead, also over a cull NONE base ([`caster_variant`]).
//!
//! Explicit boundaries (see [`unresolved`]): Standard668 and Foliage23 pixel
//! programs keep shadow mode 0 (their projections prove t39 unobserved/NULL
//! under mode 0), so models and foliage do not RECEIVE key-light shadows here.
use crate::map_bind_input::CasterBindInput;
use crate::map_streaming_gpu as gpu;
use crate::map_standard::StandardSourceFacts;
use crate::map_terrain::{BANK_BYTES, BankRing, TerrainPrograms};
use crate::{Error, Result, need};
use d2r_map::renderer_prep::{self as src, RendererPrepared};
use d2r_map::streaming::Window;
use sha2::{Digest, Sha256};
use std::path::Path;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map shadows: {}", s.to_string()))
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ------------------------------------------------------------ settings ----
/// "Shadow Quality" option default (range 1..4; STATIC).
pub const SHADOW_QUALITY_DEFAULT: u32 = 3;
/// The Very High tier stores Shadow Quality 4 (PCSS; cleanup
/// reading of graphicspresetdata.json + the settings callbacks, STATIC). The viewer still renders 3 by default:
/// mode 4 runs the original receiver PS's own PCSS branch (blocker search through s3 on t39), but on the GPU
/// (perf holds sq4c / sq3c, 2026-11-22) large shadowed areas disappear instead of softening, so mode 4 is
/// UNRESOLVED (renders wrong; no stand-in). `D2R_SHADOW_QUALITY=1..4` picks another mode at start,
/// [`set_shadow_quality`] changes it live (the next frame's receiver rows).
pub const SHADOW_QUALITY_VERY_HIGH: u32 = 4;
static SHADOW_QUALITY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The Shadow Quality the viewer renders (1..4).
pub fn shadow_quality() -> u32 {
    use std::sync::atomic::Ordering::Relaxed;
    match SHADOW_QUALITY.load(Relaxed) {
        0 => {
            let env = std::env::var("D2R_SHADOW_QUALITY").ok().and_then(|v| v.trim().parse::<u32>().ok());
            let q = env.filter(|q| (1..=4).contains(q)).unwrap_or(SHADOW_QUALITY_DEFAULT);
            if SHADOW_QUALITY.compare_exchange(0, q, Relaxed, Relaxed).is_ok() {
                println!("895 SHADOW_QUALITY {q} (filter mode; 3 = High; 4 = Very High PCSS, UNRESOLVED; D2R_SHADOW_QUALITY=1..4)");
            }
            SHADOW_QUALITY.load(Relaxed)
        }
        q => q,
    }
}
/// Live seam (ui Shadow Quality row): 1..4, used from the next frame.
pub fn set_shadow_quality(q: u32) -> Result<()> {
    filter_mode(q)?;
    SHADOW_QUALITY.store(q, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}
/// Directional shadow depth-texture copy cache switch (opt-in; default off).
/// On: `D2R_SHADOW_CACHE=1` / `true` / `on` / `yes`.
pub const SHADOW_CACHE_ENV: &str = "D2R_SHADOW_CACHE";

/// Whether directional shadow caching (static Slice 0 D16 copy cache and empty Slice 1 skip) is enabled.
///
/// Defaults to `false` (opt-in via `D2R_SHADOW_CACHE=1` / `true` / `on` / `yes`): copying the
/// 32 MiB 4096x4096 D16 shadow map regresses active walk and cast frames, while texel-snapped
/// unjittered shadow projection, per-chunk shadow bundles, and spot-shadow caching stay enabled.
pub fn shadow_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| shadow_cache_for(std::env::var(SHADOW_CACHE_ENV).ok().as_deref()))
}

fn shadow_cache_for(v: Option<&str>) -> bool {
    v.is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"))
}

/// Texel-grid snapping switch for directional Slice 0 frustum fitting. Off: `D2R_SHADOW_TEXEL_SNAP=0`.
pub const SHADOW_TEXEL_SNAP_ENV: &str = "D2R_SHADOW_TEXEL_SNAP";

/// Whether directional Slice 0 snaps its light-space frustum bounds to the shadow-map texel grid.
pub fn shadow_texel_snap_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| shadow_texel_snap_for(std::env::var(SHADOW_TEXEL_SNAP_ENV).ok().as_deref()))
}

fn shadow_texel_snap_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn canonical_f32_bits(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

/// Deterministic invalidation key for the cached static Slice 0 shadow depth layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticSlice0Key {
    pub clip_bits: [u32; 16],
    pub static_casters_gen: u64,
    pub hidden_hash: u64,
}

impl StaticSlice0Key {
    pub fn new(clip: &M4, static_casters_gen: u64, hidden_hash: u64) -> Self {
        Self { clip_bits: clip.map(canonical_f32_bits), static_casters_gen, hidden_hash }
    }
}

/// Action to execute for directional Slice 0 on the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slice0Action {
    /// Clear slice 0 and draw static and dynamic casters in a single pass.
    RenderAllDirect,
    /// Clear slice 0 and draw static casters directly into slice 0 (no dynamic casters).
    RenderStaticDirect,
    /// Render static casters into the static backing texture, copy to slice 0, then draw dynamic casters.
    PromoteStaticAndDynamic,
    /// Copy the already-clean slice 0 into the static backing texture, then draw dynamic casters into slice 0.
    BackupLiveAndDynamic,
    /// Copy the cached static backing texture into slice 0, then draw dynamic casters with Load.
    CopyStaticAndDynamic,
    /// Restore slice 0 from the cached static backing texture without opening a render pass.
    RestoreStaticOnly,
    /// Slice 0 already contains the exact clean static depth for this frame; skip all work.
    SkipAll,
}

/// State machine tracking static Slice 0 caching and dynamic overlay dirtiness.
#[derive(Clone, Debug, Default)]
pub struct Slice0CacheState {
    last_seen_key: Option<StaticSlice0Key>,
    live_key: Option<StaticSlice0Key>,
    live_dirty_dynamic: bool,
    backup_key: Option<StaticSlice0Key>,
}

impl Slice0CacheState {
    pub fn invalidate(&mut self) {
        self.last_seen_key = None;
        self.live_key = None;
        self.live_dirty_dynamic = true;
        self.backup_key = None;
    }

    pub fn plan(&mut self, enabled: bool, key: StaticSlice0Key, has_dynamic: bool) -> Slice0Action {
        if !enabled {
            self.invalidate();
            return Slice0Action::RenderAllDirect;
        }
        if !has_dynamic {
            if self.live_key.as_ref() == Some(&key) && !self.live_dirty_dynamic {
                return Slice0Action::SkipAll;
            }
            if self.backup_key.as_ref() == Some(&key) {
                self.live_key = Some(key.clone());
                self.last_seen_key = Some(key);
                self.live_dirty_dynamic = false;
                return Slice0Action::RestoreStaticOnly;
            }
            self.live_key = Some(key.clone());
            self.last_seen_key = Some(key);
            self.live_dirty_dynamic = false;
            return Slice0Action::RenderStaticDirect;
        }
        if self.backup_key.as_ref() == Some(&key) {
            self.live_key = Some(key.clone());
            self.last_seen_key = Some(key);
            self.live_dirty_dynamic = true;
            return Slice0Action::CopyStaticAndDynamic;
        }
        if self.live_key.as_ref() == Some(&key) && !self.live_dirty_dynamic {
            self.backup_key = Some(key.clone());
            self.last_seen_key = Some(key);
            self.live_dirty_dynamic = true;
            return Slice0Action::BackupLiveAndDynamic;
        }
        if self.last_seen_key.as_ref() == Some(&key) {
            self.backup_key = Some(key.clone());
            self.live_key = Some(key);
            self.live_dirty_dynamic = true;
            return Slice0Action::PromoteStaticAndDynamic;
        }
        self.last_seen_key = Some(key.clone());
        self.live_key = Some(key);
        self.live_dirty_dynamic = true;
        Slice0Action::RenderAllDirect
    }
}

/// Action to execute for directional Slice 1 on the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slice1Action {
    /// Clear slice 1 and draw character/unit casters.
    ClearAndDraw,
    /// Clear slice 1 to the far depth value without drawing casters.
    ClearOnly,
    /// Slice 1 is already cleared and no casters draw this frame; skip the pass.
    SkipClean,
}

/// State machine tracking whether directional Slice 1 already holds its clear value.
#[derive(Clone, Debug, Default)]
pub struct Slice1CacheState {
    clean: bool,
}

impl Slice1CacheState {
    pub fn invalidate(&mut self) {
        self.clean = false;
    }

    pub fn plan(&mut self, enabled: bool, has_casters: bool) -> Slice1Action {
        if !enabled {
            self.clean = false;
            return if has_casters { Slice1Action::ClearAndDraw } else { Slice1Action::ClearOnly };
        }
        if has_casters {
            self.clean = false;
            return Slice1Action::ClearAndDraw;
        }
        if self.clean {
            Slice1Action::SkipClean
        } else {
            self.clean = true;
            Slice1Action::ClearOnly
        }
    }

    pub fn record_draws(&mut self, draws: usize) {
        self.clean = draws == 0;
    }
}

/// Deterministic FNV-1a hash of a window's hidden mesh set for cache invalidation.
pub fn hash_hidden_meshes(hidden: &std::collections::BTreeSet<usize>) -> u64 {
    if hidden.is_empty() {
        return 0;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &mesh in hidden {
        h ^= mesh as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Determine which spatial chunks contain at least one hidden mesh draw.
pub fn chunk_hidden_flags(chunk_members: &[&[usize]], draw_meshes: &[usize], hidden: &std::collections::BTreeSet<usize>) -> Vec<bool> {
    if hidden.is_empty() {
        return vec![false; chunk_members.len()];
    }
    chunk_members.iter().map(|members| members.iter().any(|&i| hidden.contains(&draw_meshes[i]))).collect()
}

/// Directional shadow resolution: default 4096 (BYTES).
pub const DIRECTIONAL_RESOLUTION: u32 = 4096;
/// Slice 0 key light (render mask 0x2000), slice 1 character view (0x4000).
pub const SLICES: u32 = 2;
/// Cube/spot shadow resolutions (defaults) feed CB10[48].
pub const POINT_RESOLUTION: u32 = 256;
pub const SPOT_RESOLUTION: u32 = 512;
/// Terrain PS normal offset applied before the light transform (asm constant 0.05; BYTES).
pub const RECEIVER_NORMAL_OFFSET: f32 = 0.05;

/// Filter mode written to CB10[31].w / CB10[33].w: the apply lambda
/// stores the option value itself (1 single, 2 four taps,
/// 3 eight Poisson taps, 4 PCSS) (STATIC/EMULATED).
pub fn filter_mode(quality: u32) -> Result<u32> {
    need((1..=4).contains(&quality), "Shadow Quality option range 1..4")?;
    Ok(quality)
}

/// Named open items; never relabelled as native behaviour.
pub fn unresolved() -> Vec<&'static str> {
    vec![
        "StandardModelsDoNotReceive: Standard668 PS is qualified only under CB10[31/33].w == 0",
        "FoliageDoesNotReceive: Foliage23 seals t39 as a matched NULL read",
        "FoliageCastersNotDrawn: Foliage23 caster permutation/material selection not yet admitted",
        "CharacterSliceEmpty: no characters in the benchmark; slice 1 holds only its clear value",
        "ShadowMaskFieldOffsets: the instance shadowMask is copied from the ModelDefinitionComponent; the field offsets are HYPOTHESIS-strong (registration order) and the deserializer default for an absent shadowMask key is unresolved (the key is never absent in the data; a missing key fails here)",
        "MirroredInstancedBuilder: the mirror selector is applied to every caster draw here; the item byte0 writer of the instanced builder is not decoded (no instanced casters are drawn here)",
        "HairCasters: Hair takes cull NONE; the Standard window domain admits StandardMaterial meshes only, so no Hair caster is drawn here",
    ]
}

/// Light-coverage mask t44 (`ps_global_attenuation_p`, R16_FLOAT, half of main depth mip 0).
/// The terrain reads it only when CB0[0].y is set. The renderer sets
/// the byte from the player's DRLG room: room type 1 (outdoor grid room, flag 0x80000)
/// -> 0; type 2 (preset) -> !(room flags & 0x80000), with 0x80000 = lvlprest Outdoors; levels
/// 74/120/121/137 force 0, 124 forces 1 (STATIC + BYTES). Blood Moor
/// (DrlgType 3, every preset Outdoors = 1) -> 0: the mask is not read by the terrain here, so no
/// pass is needed for the streamed Blood Moor windows. With zero local lights and both volumes off
/// the pass output is exactly 0 (BYTES; tile counts 0 = HYPOTHESIS).
pub fn light_coverage_gate(room_type: u32, room_flags: u32, level_id: u32) -> bool {
    match level_id {
        74 | 120 | 121 | 137 => return false,
        124 => return true,
        _ => {}
    }
    match room_type {
        1 => false,
        2 => room_flags & 0x80000 == 0,
        _ => true,
    }
}

// ------------------------------------------------------------ math -------
pub type M4 = [f32; 16];
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0.; 16];
    for i in 0..4 {
        for j in 0..4 {
            for k in 0..4 {
                r[i * 4 + j] += a[i * 4 + k] * b[k * 4 + j];
            }
        }
    }
    r
}
pub fn inverse(m: &M4) -> Option<M4> {
    let m: [f64; 16] = std::array::from_fn(|i| m[i] as f64);
    let mut a = [[0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            a[r][c] = m[r * 4 + c];
        }
        a[r][4 + r] = 1.;
    }
    for c in 0..4 {
        let p = (c..4).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        let d = a[c][c];
        for v in a[c].iter_mut() {
            *v /= d;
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
    Some(std::array::from_fn(|i| a[i / 4][4 + i % 4] as f32))
}
/// Row-vector transform (HLSL `p.x*r0 + p.y*r1 + p.z*r2 + r3`).
pub fn transform(p: [f32; 3], m: &M4) -> [f32; 4] {
    std::array::from_fn(|c| p[0] * m[c] + p[1] * m[4 + c] + p[2] * m[8 + c] + m[12 + c])
}
fn reflect_z() -> M4 {
    let mut m = [0.; 16];
    m[0] = 1.;
    m[5] = 1.;
    m[10] = -1.;
    m[15] = 1.;
    m
}

// ------------------------------------------------------------ light ------
/// Per-frame light-space state of one slice (shadow manager fields).
#[derive(Clone, Debug, PartialEq)]
pub struct SliceView {
    /// World -> light clip (the caster view's CB3 rows 21..24).
    pub clip: M4,
    /// World -> shadow texture space (u, v, depth) (slice 0).
    pub texture: M4,
    /// Inverse ortho projection (CB10[22..25]).
    pub inverse_projection: M4,
    /// CB10[31].xyz (PCSS softness/extent/near).
    pub pcss: [f32; 3],
}

// Constants of the slice fit (BYTES; formula EMULATED, 6 fixtures, max rel err 1.1e-6).
/// Light eye = focus - 200 * light forward.
pub const LIGHT_EYE_DISTANCE: f32 = 200.;
/// Key slice planes: two bottom screen-corner rays on y = F.y + 70,
/// all four corner rays on y = F.y - 55 (double).
pub const KEY_PLANE_ABOVE: f32 = 70.;
pub const KEY_PLANE_BELOW: f64 = 55.;
/// Key slice light-space max z forced to -1: near plane 1 unit from the eye.
pub const KEY_MAX_Z: f32 = -1.;
/// Character slice planes: y = F.y + 40 and y = F.y.
pub const CHARACTER_PLANE_ABOVE: f32 = 40.;
/// The default shadow pitch is pi/4 (STATIC). The frame pitch follows the blended profile's
/// `keyLightShadowPitchDeg` (see [`key_shadow_pitch`]). This constant is the
/// fallback (no published profile, or `D2R_KEY_SHADOW_PITCH=0`).
pub const DEFAULT_SHADOW_PITCH: f32 = std::f32::consts::FRAC_PI_4;
/// The frame shadow pitch is the blended profile `keyLightShadowPitchDeg` * pi/180
/// (STATIC, never box-weighted). Profiles author 40 / 45 / 47.5 / 50 / 60 (act4_mesa 50, dawn 47.5 and dusk2/night 40 in
/// act1_outdoors, act1_court, act2_town, act3_docktown, expansion_siege; directshadowtest 60). The environment publishes
/// the outdoor-weighted value each frame ([`publish_key_shadow_pitch`]). `D2R_KEY_SHADOW_PITCH=0` keeps
/// [`DEFAULT_SHADOW_PITCH`] (old behaviour).
pub fn key_shadow_pitch_on() -> bool {
    std::env::var("D2R_KEY_SHADOW_PITCH").map_or(true, |v| v.trim() != "0")
}
static KEY_SHADOW_PITCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
/// Publish the blended `keyLightShadowPitchDeg` (degrees) of the current frame; `None` forgets it.
pub fn publish_key_shadow_pitch(deg: Option<f32>) {
    let bits = deg.filter(|d| d.is_finite() && *d > 0. && *d < 90.).map_or(u32::MAX, f32::to_bits);
    KEY_SHADOW_PITCH.store(bits, std::sync::atomic::Ordering::Relaxed);
}
/// Slice-0 shadow pitch in radians: the published profile pitch with the gate on, else [`DEFAULT_SHADOW_PITCH`].
pub fn key_shadow_pitch() -> f32 {
    let bits = KEY_SHADOW_PITCH.load(std::sync::atomic::Ordering::Relaxed);
    if bits == u32::MAX || !key_shadow_pitch_on() {
        return DEFAULT_SHADOW_PITCH;
    }
    f32::from_bits(bits).to_radians()
}
/// pf_b diagnostic (default off): D2R_KEY_SHADOW_YAW=mirx|mirz|flip mirrors the key light's
/// horizontal direction before both slices are fitted (x -> -x, z -> -z, or both). It only tests the
/// handedness of the key yaw against retail frames; it is not a source value. The world key forward is
/// logged once per change of more than 0.5 degrees.
pub fn key_yaw_diag(f: [f32; 3]) -> [f32; 3] {
    static LAST: std::sync::Mutex<Option<[f32; 3]>> = std::sync::Mutex::new(None);
    let mode = std::env::var("D2R_KEY_SHADOW_YAW").unwrap_or_default();
    let out = match mode.trim() {
        "mirx" => [-f[0], f[1], f[2]],
        "mirz" => [f[0], f[1], -f[2]],
        "flip" => [-f[0], f[1], -f[2]],
        _ => f,
    };
    if let Ok(mut last) = LAST.lock() {
        let changed = last.is_none_or(|l| {
            let d = (l[0] * f[0] + l[1] * f[1] + l[2] * f[2]) / ((l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt() * (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt()).max(1e-12);
            d.clamp(-1., 1.).acos().to_degrees() > 0.5
        });
        if changed {
            *last = Some(f);
            let (yaw, elev) = (f[0].atan2(f[2]).to_degrees(), (-f[1]).atan2((f[0] * f[0] + f[2] * f[2]).sqrt()).to_degrees());
            eprintln!("pf key forward (world) [{:.3}, {:.3}, {:.3}] yaw {yaw:.1} elev {elev:.1}; yaw diag {:?} -> [{:.3}, {:.3}, {:.3}]", f[0], f[1], f[2], mode.trim(), out[0], out[1], out[2]);
        }
    }
    out
}
/// act1_outdoors key light softShadowBlurFactor (every profile 1.5, BYTES).
pub const SOFT_SHADOW_BLUR: f32 = 1.5;
/// View constructor texture bias T (BYTES): 0.5 scale/offset, y flip.
pub const TEXTURE_BIAS: M4 = [0.5, 0., 0., 0., 0., -0.5, 0., 0., 0., 0., 1., 0., 0.5, 0.5, 0., 1.];

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    [a[0] / l, a[1] / l, a[2] / l]
}
/// DirectXMath XMMatrixLookToRH (row-vector), up = +Y.
pub fn look_to_rh(eye: [f32; 3], dir: [f32; 3]) -> M4 {
    let z = norm([-dir[0], -dir[1], -dir[2]]);
    let x = norm(cross([0., 1., 0.], z));
    let y = cross(z, x);
    [x[0], y[0], z[0], 0., x[1], y[1], z[1], 0., x[2], y[2], z[2], 0., -dot(x, eye), -dot(y, eye), -dot(z, eye), 1.]
}
/// DirectXMath XMMatrixOrthographicOffCenterRH (row-vector).
pub fn ortho_off_center_rh(l: f32, r: f32, b: f32, t: f32, n: f32, f: f32) -> M4 {
    [2. / (r - l), 0., 0., 0., 0., 2. / (t - b), 0., 0., 0., 0., 1. / (n - f), 0., -(l + r) / (r - l), -(b + t) / (t - b), n / (n - f), 1.]
}
/// Light forward of the slice-0 rotation: key yaw atan2(fwd.x, fwd.z)
/// kept, pitch replaced by the frame pitch, roll 0.
pub fn key_slice_forward(key_forward: [f32; 3], pitch: f32) -> [f32; 3] {
    let yaw = key_forward[0].atan2(key_forward[2]);
    [yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()]
}
/// The key light's world forward recovered from a current terrain bank: PS CB1
/// row 3 holds it in the setter's view*reflectZ basis.
/// CB10[49].x of a bank (PS root 24 row 49 .x; written by the 886 environment from the
/// blended `characterShadowDarkness`).
pub fn character_darkness_from_bank(bank: &[u8]) -> Result<f32> {
    need(bank.len() == BANK_BYTES, "whole28 bank")?;
    let at = 24 * 1536 + 49 * 16;
    let x = f32::from_le_bytes(bank[at..at + 4].try_into().unwrap());
    need(x.is_finite(), "finite CB10[49].x")?;
    Ok(x)
}
pub fn key_forward_from_bank(bank: &[u8], view: &M4) -> Result<[f32; 3]> {
    need(bank.len() == BANK_BYTES, "whole28 bank")?;
    let at = 15 * 1536 + 48;
    let v: [f32; 3] = std::array::from_fn(|i| f32::from_le_bytes(bank[at + i * 4..at + i * 4 + 4].try_into().unwrap()));
    let iv = inverse(&mul(view, &reflect_z())).ok_or_else(|| bad("singular RH view"))?;
    let w = [0, 1, 2].map(|c| v[0] * iv[c] + v[1] * iv[4 + c] + v[2] * iv[8 + c]);
    need(w.iter().all(|x| x.is_finite()) && dot(w, w) > 1e-6, "finite key direction")?;
    Ok(norm(w))
}
/// One camera corner ray (origin = camera position, through an NDC corner).
fn corner_ray(inv_vp: &M4, eye: [f32; 3], ndc: [f32; 2]) -> [f32; 3] {
    let p = [ndc[0], ndc[1], 0.5, 1.];
    let o: [f32; 4] = std::array::from_fn(|c| p[0] * inv_vp[c] + p[1] * inv_vp[4 + c] + p[2] * inv_vp[8 + c] + p[3] * inv_vp[12 + c]);
    norm(sub([o[0] / o[3], o[1] / o[3], o[2] / o[3]], eye))
}
fn hit_plane_y(o: [f32; 3], d: [f32; 3], h: f32) -> [f32; 3] {
    if d[1] >= 0. {
        return o;
    }
    let t = (h - o[1]) / d[1];
    [o[0] + d[0] * t, h, o[2] + d[2] * t]
}
/// Slice fit. `focus` = the camera focus (player position);
/// `view`/`projection` = the frame camera (row-vector). `key` selects the
/// key-light planes (true) or the character-slice planes (false).
/// An empty light volume is an error here; [`fit_slice_opt`] reports it as `None`.
pub fn fit_slice(light_forward: [f32; 3], focus: [f32; 3], view: &M4, projection: &M4, width: u32, key: bool) -> Result<SliceView> {
    fit_slice_opt(light_forward, focus, view, projection, width, key)?.ok_or_else(|| bad(EMPTY_LIGHT_VOLUME))
}

/// light1124 (B10): the fitted light-space box is empty (zero width or height, or no depth
/// range between the near distance and the far point).
///
/// The original fit has no guard here (STATIC + EMULATED):
/// - a corner ray with d.y >= 0 contributes the camera position;
/// - the six points go into an unpadded AABB;
/// - OrthoOffCenterRH is called with that box.
/// When every corner ray points at or above the horizon, all six points are the eye, so
/// r = l and t = b and the original divides by zero. The original gameplay camera always
/// looks down, so it never reaches this case. The AUTHORED free fly does: its focus is the
/// ground under the eye, and pitching up past half the vertical field of view sends all
/// four corner rays upward. Its original behaviour is UNRESOLVED.
pub const EMPTY_LIGHT_VOLUME: &str = "non-empty light volume";

/// [`fit_slice`] that returns `Ok(None)` for an empty light volume ([`EMPTY_LIGHT_VOLUME`])
/// instead of an error. Non-finite points stay errors.
pub fn fit_slice_opt(light_forward: [f32; 3], focus: [f32; 3], view: &M4, projection: &M4, width: u32, key: bool) -> Result<Option<SliceView>> {
    let eye_l = sub(focus, light_forward.map(|v| v * LIGHT_EYE_DISTANCE));
    let v0 = look_to_rh(eye_l, light_forward);
    let mut inv = inverse(&v0).ok_or_else(|| bad("singular light view"))?;
    let s = width as f32 * 0.5;
    for c in 0..3 {
        inv[12 + c] = (inv[12 + c] * s + 0.5).floor() / s;
    }
    let v = inverse(&inv).ok_or_else(|| bad("singular snapped light view"))?;
    let iv_cam = inverse(view).ok_or_else(|| bad("singular camera view"))?;
    let eye = [iv_cam[12], iv_cam[13], iv_cam[14]];
    let inv_vp = inverse(&mul(view, projection)).ok_or_else(|| bad("singular camera view-projection"))?;
    // The original camera ray function has an
    // orthographic branch (camera projection type 1): parallel rays along the view forward, origin on the eye
    // plane at ndc * half volume. The perspective branch is the corner ray from the eye.
    let ortho = crate::camera::is_orthographic(projection);
    let centre = {
        let o: [f32; 4] = std::array::from_fn(|c| 0.5 * inv_vp[8 + c] + inv_vp[12 + c]);
        [o[0] / o[3], o[1] / o[3], o[2] / o[3]]
    };
    let ray = |ndc: [f32; 2]| -> ([f32; 3], [f32; 3]) {
        if ortho {
            let (hx, hy) = (ndc[0] / projection[0], ndc[1] / projection[5]);
            let o = [0, 1, 2].map(|c| eye[c] + iv_cam[c] * hx + iv_cam[4 + c] * hy);
            (o, norm(sub(centre, eye)))
        } else {
            (eye, corner_ray(&inv_vp, eye, ndc))
        }
    };
    let (above, below) = if key { (focus[1] + KEY_PLANE_ABOVE, (focus[1] as f64 - KEY_PLANE_BELOW) as f32) } else { (focus[1] + CHARACTER_PLANE_ABOVE, focus[1]) };
    // Screen (0,H),(W,H) = NDC bottom corners; then all four corners.
    let mut pts = vec![];
    for x in [-1f32, 1.] {
        let (o, d) = ray([x, -1.]);
        pts.push(hit_plane_y(o, d, above));
    }
    let mut low = vec![];
    for i in 2..6 {
        let ndc = [if i & 1 == 1 { 1. } else { -1. }, if (i >> 1) & 1 == 1 { -1. } else { 1. }];
        let (o, d) = ray(ndc);
        let p = hit_plane_y(o, d, below);
        pts.push(p);
        low.push(p);
    }
    let lp: Vec<[f32; 4]> = pts.iter().map(|p| transform(*p, &v)).collect();
    let mn: [f32; 3] = std::array::from_fn(|c| lp.iter().map(|p| p[c]).fold(f32::INFINITY, f32::min));
    let mx: [f32; 3] = std::array::from_fn(|c| lp.iter().map(|p| p[c]).fold(f32::NEG_INFINITY, f32::max));
    let max_z = if key { KEY_MAX_Z } else { low.iter().map(|p| transform([p[0], above, p[2]], &v)[2]).fold(mx[2], f32::max) };
    let (n, f) = (-mn[2], -max_z);
    need(mn.iter().chain(&mx).chain([&max_z]).all(|v| v.is_finite()), "finite light-space points")?;
    if !(mx[0] > mn[0] && mx[1] > mn[1] && n > f) {
        return Ok(None);
    }
    let p = ortho_off_center_rh(mn[0], mx[0], mn[1], mx[1], n, f);
    let clip = mul(&v, &p);
    let texture = mul(&clip, &TEXTURE_BIAS);
    let inverse_projection = inverse(&p).ok_or_else(|| bad("singular light projection"))?;
    let pcss = [SOFT_SHADOW_BLUR / (mx[0] - mn[0]), SOFT_SHADOW_BLUR / (mx[1] - mn[1]), -max_z];
    need(clip.iter().chain(&texture).chain(&inverse_projection).all(|x| x.is_finite()), "finite slice matrices")?;
    Ok(Some(SliceView { clip, texture, inverse_projection, pcss }))
}

fn quantize_shadow_extent(raw: f64, width: u32) -> f64 {
    let texel = raw / f64::from(width.max(1));
    // Add 2 texels headroom so flooring the light-space min bound always keeps max covered,
    // and round up to a 1-unit step so camera translation keeps texel size strictly constant.
    (raw + 2.0 * texel).ceil().max(1.0)
}

/// Slice fit with world-space shadow texel-grid snapping so camera translation shifts the
/// ortho grid in exact integer texel steps (no edge swimming) and stationary frames stay
/// bit-identical for static shadow caching.
pub fn fit_slice_snapped_opt(light_forward: [f32; 3], focus: [f32; 3], view: &M4, projection: &M4, width: u32, key: bool) -> Result<Option<SliceView>> {
    let eye_l = sub(focus, light_forward.map(|v| v * LIGHT_EYE_DISTANCE));
    let iv_cam = inverse(view).ok_or_else(|| bad("singular camera view"))?;
    let eye = [iv_cam[12], iv_cam[13], iv_cam[14]];
    let inv_vp = inverse(&mul(view, projection)).ok_or_else(|| bad("singular camera view-projection"))?;
    let ortho = crate::camera::is_orthographic(projection);
    let centre = {
        let o: [f32; 4] = std::array::from_fn(|c| 0.5 * inv_vp[8 + c] + inv_vp[12 + c]);
        [o[0] / o[3], o[1] / o[3], o[2] / o[3]]
    };
    let ray = |ndc: [f32; 2]| -> ([f32; 3], [f32; 3]) {
        if ortho {
            let (hx, hy) = (ndc[0] / projection[0], ndc[1] / projection[5]);
            let o = [0, 1, 2].map(|c| eye[c] + iv_cam[c] * hx + iv_cam[4 + c] * hy);
            (o, norm(sub(centre, eye)))
        } else {
            (eye, corner_ray(&inv_vp, eye, ndc))
        }
    };
    let (above, below) = if key { (focus[1] + KEY_PLANE_ABOVE, (focus[1] as f64 - KEY_PLANE_BELOW) as f32) } else { (focus[1] + CHARACTER_PLANE_ABOVE, focus[1]) };
    let mut pts = Vec::with_capacity(6);
    for x in [-1f32, 1.] {
        let (o, d) = ray([x, -1.]);
        pts.push(hit_plane_y(o, d, above));
    }
    let mut low = Vec::with_capacity(4);
    for i in 2..6 {
        let ndc = [if i & 1 == 1 { 1. } else { -1. }, if (i >> 1) & 1 == 1 { -1. } else { 1. }];
        let (o, d) = ray(ndc);
        let p = hit_plane_y(o, d, below);
        pts.push(p);
        low.push(p);
    }
    // Pure orthonormal light basis in f64 (independent of camera/focus translation).
    let lf = light_forward.map(f64::from);
    let len_z = (lf[0] * lf[0] + lf[1] * lf[1] + lf[2] * lf[2]).sqrt();
    need(len_z.is_finite() && len_z > 1e-12, "finite light forward")?;
    let z_axis = [-lf[0] / len_z, -lf[1] / len_z, -lf[2] / len_z];
    let x_raw = [z_axis[2], 0.0, -z_axis[0]];
    let len_x = (x_raw[0] * x_raw[0] + x_raw[2] * x_raw[2]).sqrt();
    need(len_x.is_finite() && len_x > 1e-12, "non-vertical light forward")?;
    let x_axis = [x_raw[0] / len_x, 0.0, x_raw[2] / len_x];
    let y_axis = [
        z_axis[1] * x_axis[2] - z_axis[2] * x_axis[1],
        z_axis[2] * x_axis[0] - z_axis[0] * x_axis[2],
        z_axis[0] * x_axis[1] - z_axis[1] * x_axis[0],
    ];
    let dot64 = |a: [f64; 3], p: [f32; 3]| a[0] * f64::from(p[0]) + a[1] * f64::from(p[1]) + a[2] * f64::from(p[2]);
    let (mut mn_x, mut mx_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut mn_y, mut mx_y) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut mn_z, mut mx_z) = (f64::INFINITY, f64::NEG_INFINITY);
    for &p in &pts {
        let (x, y, z) = (dot64(x_axis, p), dot64(y_axis, p), dot64(z_axis, p));
        mn_x = mn_x.min(x);
        mx_x = mx_x.max(x);
        mn_y = mn_y.min(y);
        mx_y = mx_y.max(y);
        mn_z = mn_z.min(z);
        mx_z = mx_z.max(z);
    }
    let z_eye = dot64(z_axis, eye_l);
    let max_z_world = if key {
        z_eye + f64::from(KEY_MAX_Z)
    } else {
        low.iter().map(|p| dot64(z_axis, [p[0], above, p[2]])).fold(mx_z, f64::max)
    };
    need([mn_x, mx_x, mn_y, mx_y, mn_z, max_z_world].iter().all(|v| v.is_finite()), "finite light-space points")?;
    if !(mx_x > mn_x && mx_y > mn_y && max_z_world > mn_z) {
        return Ok(None);
    }
    let w_snap = quantize_shadow_extent(mx_x - mn_x, width);
    let h_snap = quantize_shadow_extent(mx_y - mn_y, width);
    let texel_x = w_snap / f64::from(width.max(1));
    let texel_y = h_snap / f64::from(width.max(1));
    let world_l = (mn_x / texel_x).floor() * texel_x;
    let world_r = world_l + w_snap;
    let world_b = (mn_y / texel_y).floor() * texel_y;
    let world_t = world_b + h_snap;
    let z_far = mn_z.floor();
    let z_near = max_z_world.ceil();
    let cx = 0.5 * (world_l + world_r);
    let cy = 0.5 * (world_b + world_t);
    let cz = z_near + 1.0;
    let n = (cz - z_far) as f32;
    let f = (cz - z_near) as f32;
    let v_snapped: M4 = [
        x_axis[0] as f32, y_axis[0] as f32, z_axis[0] as f32, 0.0,
        x_axis[1] as f32, y_axis[1] as f32, z_axis[1] as f32, 0.0,
        x_axis[2] as f32, y_axis[2] as f32, z_axis[2] as f32, 0.0,
        (-cx) as f32,     (-cy) as f32,     (-cz) as f32,     1.0,
    ];
    let p = ortho_off_center_rh((-0.5 * w_snap) as f32, (0.5 * w_snap) as f32, (-0.5 * h_snap) as f32, (0.5 * h_snap) as f32, n, f);
    // Compute clip in f64 so world-space translation cancels cleanly with full precision.
    let inv_w = 2.0 / w_snap;
    let inv_h = 2.0 / h_snap;
    let inv_d = 1.0 / (z_near - z_far);
    let clip: M4 = [
        (x_axis[0] * inv_w) as f32, (y_axis[0] * inv_h) as f32, (z_axis[0] * inv_d) as f32, 0.0,
        (x_axis[1] * inv_w) as f32, (y_axis[1] * inv_h) as f32, (z_axis[1] * inv_d) as f32, 0.0,
        (x_axis[2] * inv_w) as f32, (y_axis[2] * inv_h) as f32, (z_axis[2] * inv_d) as f32, 0.0,
        (-cx * inv_w) as f32,       (-cy * inv_h) as f32,       (-z_far * inv_d) as f32,    1.0,
    ];
    let _ = v_snapped;
    let texture = mul(&clip, &TEXTURE_BIAS);
    let inverse_projection = inverse(&p).ok_or_else(|| bad("singular light projection"))?;
    let pcss = [SOFT_SHADOW_BLUR / w_snap as f32, SOFT_SHADOW_BLUR / h_snap as f32, f];
    need(clip.iter().chain(&texture).chain(&inverse_projection).all(|x| x.is_finite()), "finite slice matrices")?;
    Ok(Some(SliceView { clip, texture, inverse_projection, pcss }))
}

/// Light state of one frame: slice 0 (key, pitch replaced) and slice 1
/// (character view; rotation HYPOTHESIS = key yaw + key pitch, mode 1 of
/// the original view). Slice 1 holds only its clear value 0 here; with the GREATER
/// comparison and the PS depth clamp z >= 1e-5 every slice-1 tap returns 1
/// (border colour 0 included), so its term is exactly 1 for every rotation.
#[derive(Clone, Debug)]
pub struct FrameLight {
    pub key_forward: [f32; 3],
    pub slice0: SliceView,
    pub slice1: SliceView,
    pub receiver: ReceiverRows,
}
impl FrameLight {
    pub fn new(key_forward: [f32; 3], focus: [f32; 3], view: &M4, projection: &M4, quality: u32) -> Result<Self> {
        Self::with_character_darkness(key_forward, focus, view, projection, quality, 0.)
    }
    /// `character_darkness` = CB10[49].x = the blended VisualData characterShadowDarkness
    /// (STATIC). The terrain pixel shader computes the character shadow factor as
    /// `s1 = 1 + CB10[49].x * (slice1 - 1)`. CB10[49].y stays 0
    /// (writer unresolved). With the empty character slice s1 is 1 for every value.
    pub fn with_character_darkness(key_forward: [f32; 3], focus: [f32; 3], view: &M4, projection: &M4, quality: u32, character_darkness: f32) -> Result<Self> {
        Self::try_with_character_darkness(key_forward, focus, view, projection, quality, character_darkness)?.ok_or_else(|| bad(EMPTY_LIGHT_VOLUME))
    }
    /// light1124 (B10): `Ok(None)` when either slice volume is empty ([`EMPTY_LIGHT_VOLUME`]).
    pub fn try_with_character_darkness(key_forward: [f32; 3], focus: [f32; 3], view: &M4, projection: &M4, quality: u32, character_darkness: f32) -> Result<Option<Self>> {
        let key_forward = key_yaw_diag(key_forward); // D2R_KEY_SHADOW_YAW diagnostic (default off)
    let f0 = key_slice_forward(key_forward, key_shadow_pitch() /* Profile pitch */);
        let Some(slice0) = fit_slice_opt(f0, focus, view, projection, DIRECTIONAL_RESOLUTION, true)? else { return Ok(None) };
        let Some(slice1) = fit_slice_opt(norm(key_forward), focus, view, projection, DIRECTIONAL_RESOLUTION, false)? else { return Ok(None) };
        let receiver = ReceiverRows::new(view, &slice0, &slice1, filter_mode(quality)?, character_darkness, 0.)?;
        Ok(Some(Self { key_forward, slice0, slice1, receiver }))
    }
    /// From an environment-fed bank: key direction (PS CB1) and CB10[49].x (886/910 environment).
    pub fn from_bank(bank: &[u8], focus: [f32; 3], view: &M4, projection: &M4, quality: u32) -> Result<Self> {
        Self::with_character_darkness(key_forward_from_bank(bank, view)?, focus, view, projection, quality, character_darkness_from_bank(bank)?)
    }
    /// light1124 (B10): [`Self::from_bank`] with `Ok(None)` for an empty light volume.
    pub fn try_from_bank(bank: &[u8], focus: [f32; 3], view: &M4, projection: &M4, quality: u32) -> Result<Option<Self>> {
        Self::try_with_character_darkness(key_forward_from_bank(bank, view)?, focus, view, projection, quality, character_darkness_from_bank(bank)?)
    }
    /// Fits Slice 0 using the texel-grid snapped ortho frustum when [`shadow_texel_snap_on`] is active,
    /// stabilizing shadow edges during camera motion and keeping stationary frames bit-identical for caching.
    pub fn try_from_bank_snapped(bank: &[u8], focus: [f32; 3], view: &M4, projection: &M4, quality: u32) -> Result<Option<Self>> {
        if !shadow_texel_snap_on() {
            return Self::try_from_bank(bank, focus, view, projection, quality);
        }
        let key_forward = key_yaw_diag(key_forward_from_bank(bank, view)?);
        let character_darkness = character_darkness_from_bank(bank)?;
        let f0 = key_slice_forward(key_forward, key_shadow_pitch());
        let Some(slice0) = fit_slice_snapped_opt(f0, focus, view, projection, DIRECTIONAL_RESOLUTION, true)? else { return Ok(None) };
        let Some(slice1) = fit_slice_opt(norm(key_forward), focus, view, projection, DIRECTIONAL_RESOLUTION, false)? else { return Ok(None) };
        let receiver = ReceiverRows::new(view, &slice0, &slice1, filter_mode(quality)?, character_darkness, 0.)?;
        Ok(Some(Self { key_forward, slice0, slice1, receiver }))
    }
    pub fn receipt(&self) -> serde_json::Value {
        let darkness = self.receiver.rows.iter().find(|(r, _)| *r == 49).map(|(_, v)| v[0]);
        serde_json::json!({"key_forward": self.key_forward, "slice0_clip": self.slice0.clip, "slice0_texture": self.slice0.texture,
            "slice0_pcss": self.slice0.pcss, "slice1_clip": self.slice1.clip, "character_darkness_cb10_49x": darkness})
    }
}

/// Shadow depth policy. D16_UNORM (engine format 0x83, BYTES); both slices cleared to 0.0 (STATIC); reverse-Z ortho
/// (EMULATED). Caster state (EMULATED D3D12 descriptor from the pass constructor through the DX12
/// backend): depth enable, write ALL, func
/// GREATER (engine depth word 0x00040101; shadow keys get no override); DepthBias 0,
/// SlopeScaledDepthBias 0, DepthBiasClamp 0 in every material builder.
pub fn depth_policy() -> DepthPolicy {
    DepthPolicy { compare: wgpu::CompareFunction::Greater, clear: 0., bias: wgpu::DepthBiasState::default() }
}
pub const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// Caster rasterizer cull of one draw (engine raster byte +1: 0 none, 2 back).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CasterCull {
    /// Standard / StandardBlend / AlphaThreshold / Foliage builders: cull BACK.
    Back,
    /// JSON `IsDoubleSided` materials and the Hair builder: cull NONE.
    None,
}
/// Caster rasterizer state (EMULATED D3D12 descriptor): SOLID fill,
/// FrontCounterClockwise TRUE, cull per [`CasterCull`], DepthClipEnable TRUE.
pub fn caster_primitive(cull: CasterCull) -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        front_face: wgpu::FrontFace::Ccw,
        cull_mode: match cull {
            CasterCull::Back => Some(wgpu::Face::Back),
            CasterCull::None => None,
        },
        polygon_mode: wgpu::PolygonMode::Fill,
        unclipped_depth: false,
        ..Default::default()
    }
}
/// Caster raster state of one draw: the material cull, or the mirrored FRONT-cull variant
/// for mirrored placements ([`crate::map_standard::mirrored_primitive`]).
pub fn caster_variant(cull: CasterCull, mirrored: bool) -> wgpu::PrimitiveState {
    if mirrored { crate::map_standard::mirrored_primitive(caster_primitive(cull)) } else { caster_primitive(cull) }
}
/// Index of the caster pipeline of a draw: 0 cull BACK, 1 cull NONE, 2 mirrored (FRONT).
pub fn caster_pipeline_index(cull: CasterCull, mirrored: bool) -> usize {
    match (mirrored, cull) {
        (true, _) => 2,
        (false, CasterCull::Back) => 0,
        (false, CasterCull::None) => 1,
    }
}
/// Directional shadow view masks (STATIC): slice 0 = key light lightMask 9 & ~8 = 1,
/// slice 1 = 0xc. An enabled entity is added to a slice iff
/// `shadowMask & view mask != 0`.
pub const SLICE_SHADOW_MASKS: [u32; 2] = [0x1, 0xc];
pub fn casts_into_slice(slice: u32, shadow_mask: u32) -> bool {
    SLICE_SHADOW_MASKS.get(slice as usize).is_some_and(|m| shadow_mask & m != 0)
}
/// The quality-0 sampler table sets s6 to comparison linear, border 0, GREATER.
pub const RECEIVER_COMPARE: wgpu::CompareFunction = wgpu::CompareFunction::Greater;

/// CB10 receiver rows of one frame (PS root 24). `view_rh` = view * reflectZ
/// (the bank's root3+80 matrix); the receiver position space is that RH view
/// space, so rows 14..17 = inverse(view_rh) * slice texture matrix.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceiverRows {
    pub rows: Vec<(usize, [f32; 4])>,
}
impl ReceiverRows {
    pub fn new(view: &M4, slice0: &SliceView, slice1: &SliceView, mode: u32, character_darkness: f32, slice1_aux: f32) -> Result<Self> {
        let vr = mul(view, &reflect_z());
        let iv = inverse(&vr).ok_or_else(|| bad("singular RH view"))?;
        let s0 = mul(&iv, &slice0.texture);
        let s1 = mul(&iv, &slice1.texture);
        let n = DIRECTIONAL_RESOLUTION as f32;
        let texel = [n, n, 1. / n, 1. / n];
        let mut rows = vec![];
        for r in 0..4 {
            rows.push((14 + r, [s0[r * 4], s0[r * 4 + 1], s0[r * 4 + 2], s0[r * 4 + 3]]));
            rows.push((18 + r, [s1[r * 4], s1[r * 4 + 1], s1[r * 4 + 2], s1[r * 4 + 3]]));
            let a = &slice0.inverse_projection;
            let b = &slice1.inverse_projection;
            rows.push((22 + r, [a[r * 4], a[r * 4 + 1], a[r * 4 + 2], a[r * 4 + 3]]));
            rows.push((26 + r, [b[r * 4], b[r * 4 + 1], b[r * 4 + 2], b[r * 4 + 3]]));
        }
        let mode_bits = f32::from_bits(filter_mode(mode)?);
        rows.push((30, texel));
        rows.push((31, [slice0.pcss[0], slice0.pcss[1], slice0.pcss[2], mode_bits]));
        rows.push((32, texel));
        rows.push((33, [slice1.pcss[0], slice1.pcss[1], slice1.pcss[2], mode_bits]));
        let (c, s) = (POINT_RESOLUTION as f32, SPOT_RESOLUTION as f32);
        rows.push((48, [1.5 / c, 0.5 / c, 1.5 / s, 0.5 / s]));
        rows.push((49, [character_darkness, slice1_aux, 0., 0.]));
        need(rows.iter().all(|(_, v)| v.iter().enumerate().all(|(i, x)| x.is_finite() || i == 3)), "finite receiver rows")?;
        Ok(Self { rows })
    }
    /// Writes the rows into PS b10 (root 24) of a current terrain bank. The
    /// key light must select "slice0 * slice1" (CB1[2].w == 0, PS root 15).
    pub fn patch_terrain_bank(&self, bank: &mut [u8]) -> Result<()> {
        need(bank.len() == BANK_BYTES, "whole28 bank")?;
        let w = 15 * 1536 + 2 * 16 + 12;
        need(bank[w..w + 4] == [0; 4], "key light CB1[2].w selects slice0*slice1 (0)")?;
        let base = 24 * 1536;
        for (row, v) in &self.rows {
            for (i, x) in v.iter().enumerate() {
                let at = base + row * 16 + i * 4;
                bank[at..at + 4].copy_from_slice(&x.to_le_bytes());
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------ programs ---
/// Local copies of original shader containers extracted from CASC
/// (`data/hd/shaders/*.bin`, ignored by Git).
pub const DXBC_DIR: &str = ".local/shadow895/dxbc";
pub const CASTER_VS: (&str, &str, u64) = ("vs_models_shadows_v-0.dxbc", "96445be965831da8ff4e6970bfb36d5568ac93d3060a9aa70055a9abdfdcef69", 1304);
pub const CASTER_SPOT_VS: (&str, &str, u64) = ("vs_models_shadows_v-2.dxbc", "d2434a022245d8fbe232382adcb76cad55cdcc4453770e19d1e813be3490f131", 1532);
pub const CASTER_PS: (&str, &str, u64) = ("ps_models_shadows_p-0.dxbc", "be1975491388c4ac9fe72b9c93e3c6f76e4703548c10b05bfcf4001da392c544", 172);
pub const CASTER_PROFILE: &str = "map-shadow895-models-shadows-perm0-v1";

/// The compiler-prepared caster pair (CPU, backend specific) and the per-draw caster
/// rules of the streamed windows ([`CasterGate`], loaded with the programs).
pub struct CasterPrograms {
    pub prepared: d2r_shader_iridia::PreparedGraphics,
    pub gate: std::sync::Arc<CasterGate>,
    pub receipt: serde_json::Value,
}

// ------------------------------------------------------------ gate (902) --
/// Region assembly of the streamed windows (same file as the 887 placements; identity
/// = owner `active.logical.assemblySHA256`).
pub const CASTER_ASSEMBLY: &str = "artifacts/blood-moor-endless151/pipeline17/region-5/assembly.json";
pub const CASTER_ASSEMBLY_SHA256: &str = "102bbf4e0b26354a60cbac08eb2800404e4d417b2d687fd8cc3648eb8a78f05e";
/// Packet preparation receipts: `draw-<window>/preparation.json` lists the packet's
/// Standard models in packet order (entity, resolved model, mesh part, world).
pub const CASTER_PREPARATION: &str = "artifacts/blood-moor-endless151/pipeline17/region-5/terrain";
/// Original `.model` file roots (CASC extractions, gitignored), searched in order; the same
/// list as the 893 plane census default `--model-roots`.
/// Generated caster rule statistics (draws, cull cache misses = model
/// reads, bytes read, read + parse time).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GeneratedCasterStats {
    pub draws: usize,
    pub misses: usize,
    pub read_bytes: u64,
    pub read_ms: f64,
}
pub const MODEL_ROOTS: [&str; 3] = ["artifacts/blood-moor-map-worker/source", "artifacts/blood-moor-endless151/source", ".local/extracted"];
/// Hair material technique (cull NONE).
pub const HAIR_TECHNIQUE: &str = "HairMaterial";

fn ghost_roof(draw: &serde_json::Value) -> bool {
    draw["fadeTarget"].as_str().is_some_and(|target| !target.is_empty())
        && draw.get("wallTransparency").is_none_or(|wall| wall.as_bool() == Some(false))
}

#[test]
fn ghost_roof_requires_a_target_without_wall_transparency() {
    use serde_json::json;
    assert!(ghost_roof(&json!({"fadeTarget": "roof"})));
    assert!(ghost_roof(&json!({"fadeTarget": "roof", "wallTransparency": false})));
    for other in [
        json!({}),
        json!({"fadeTarget": ""}),
        json!({"fadeTarget": 1}),
        json!({"wallTransparency": true}),
        json!({"fadeTarget": "roof", "wallTransparency": true}),
        json!({"fadeTarget": "roof", "wallTransparency": "false"}),
    ] {
        assert!(!ghost_roof(&other));
    }
}

/// Caster rule of one packet model (packet order).
#[derive(Clone, Debug, PartialEq)]
pub struct CasterRule {
    /// A generated roof can contribute cutouts to the same fade group as its solid parts.
    /// This tag does not change caster selection.
    pub ghost_roof: bool,
    pub entity: String,
    pub source: String,
    pub part: String,
    /// ModelDefinitionComponent shadowMask of the placement (assembly `model.shadowMask`).
    pub shadow_mask: u32,
    /// The placement's `model.lightMask` from the producer's `bankDraws` (`None`: a
    /// receipt without it, the pinned region-5 receipts and foliage draws).
    pub light_mask: Option<u32>,
    pub cull: CasterCull,
    /// Placement world (row-vector), checked against the packet's object rows at bind.
    pub world: M4,
    /// The shadow-proxy caster geometry of `source` (`None`: the file has no proxy Model, or
    /// `D2R_SHADOW_PROXY=0`). With a proxy the original shadow passes draw the proxy only, never this row.
    pub proxy: Option<std::sync::Arc<ProxyCaster>>,
}

/// shadow-proxy A/B switch: `D2R_SHADOW_PROXY=0` keeps the visible meshes as casters (the earlier rule).
pub fn shadow_proxy_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SHADOW_PROXY").map_or(true, |v| v.trim() != "0"))
}

/// One caster draw of a proxy (a topology group of a proxy mesh).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProxyDraw {
    /// First index and index count in [`ProxyCaster::indices`].
    pub first: u32,
    pub count: u32,
    pub cull: CasterCull,
}

/// The shadow-proxy caster geometry of one original `.model` (every proxy mesh's raw20 rows
/// concatenated, indices rebased). The original loader (STATIC)
/// buckets the meshes of `isShadowProxy` Models apart (0xFD) and sets the resource's has-proxy byte; the item
/// assembler uses the proxy geometry list in place of the LOD list when that byte is
/// set and the caller is a shadow pass (directional and spot caster issuers pass 1, camera paths 0). So a model
/// with a proxy casts with the proxy only, and the proxy never draws in colour. One instance per file, shared by
/// every placement and window; its GPU buffers are uploaded once.
#[derive(Debug)]
pub struct ProxyCaster {
    pub source: String,
    pub vertices: Vec<u8>,
    pub indices: Vec<u32>,
    pub draws: Vec<ProxyDraw>,
    /// Proxy mesh names (receipts).
    pub meshes: Vec<String>,
    gpu: std::sync::OnceLock<(wgpu::Buffer, wgpu::Buffer)>,
}
impl PartialEq for ProxyCaster {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.vertices == other.vertices && self.indices == other.indices && self.draws == other.draws
    }
}
impl ProxyCaster {
    /// The caster geometry of the proxies of `source` (`None` without a proxy Model). The rows must be the raw20
    /// rows the caster program reads (stride 20); anything else is refused (UNRESOLVED, fail closed).
    pub fn from_model(source: &str, model: &[u8]) -> Result<Option<Self>> {
        let p = d2r_map::generation::model_import::shadow_proxies(source, model).map_err(|e| bad(format!("shadow proxy: {e}")))?;
        if !p.has_proxy() {
            return Ok(None);
        }
        let mut out = Self { source: source.to_owned(), vertices: vec![], indices: vec![], draws: vec![], meshes: vec![], gpu: Default::default() };
        for m in &p.meshes {
            need(m.vertices.stride as usize == d2r_map::caster_bounds::RAW20_STRIDE, &format!("UNRESOLVED: {source}: shadow proxy {} rows are {} bytes, the caster reads raw20", m.name, m.vertices.stride))?;
            let base = (out.vertices.len() / d2r_map::caster_bounds::RAW20_STRIDE) as u32;
            let first = out.indices.len() as u32;
            out.vertices.extend_from_slice(&m.vertices.bytes);
            out.indices.extend(m.indices.iter().map(|i| i + base));
            for g in &m.groups {
                if g.indices.1 == 0 {
                    continue;
                }
                // The original casts a proxy group through its material's caster program; the alpha-tested ones
                // (Foliage / AlphaThreshold) are not ported for proxies: the source keeps its visible casters.
                let opaque = matches!(g.technique.as_deref(), None | Some("StandardMaterial") | Some("TerrainMaterial"));
                need(opaque, &format!("UNRESOLVED: {source}: shadow proxy {} group technique {:?} needs the alpha-tested caster", m.name, g.technique))?;
                out.draws.push(ProxyDraw { first: first + g.indices.0, count: g.indices.1, cull: if g.double_sided { CasterCull::None } else { CasterCull::Back } });
            }
            out.meshes.push(m.name.clone());
        }
        need(!out.draws.is_empty(), &format!("{source}: shadow proxy Model without triangles"))?;
        Ok(Some(out))
    }
    /// The shared vertex and index buffers (uploaded on first use).
    fn buffers(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> (wgpu::Buffer, wgpu::Buffer) {
        self.gpu
            .get_or_init(|| {
                let make = |label: &str, bytes: &[u8], usage: wgpu::BufferUsages| {
                    let size = (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT).max(4);
                    let b = device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                    let mut padded = bytes.to_vec();
                    padded.resize(size as usize, 0);
                    queue.write_buffer(&b, 0, &padded);
                    b
                };
                let idx: Vec<u8> = self.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
                (make("1211 shadow proxy rows", &self.vertices, wgpu::BufferUsages::VERTEX), make("1211 shadow proxy indices", &idx, wgpu::BufferUsages::INDEX))
            })
            .clone()
    }
}
/// Log a window's proxy summary once (per window key and caster slice mask).
fn proxy_log(key: &str) -> bool {
    static SEEN: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    SEEN.lock().is_ok_and(|mut s| s.len() < 4096 && s.insert(key.to_owned()))
}
/// Per-window caster rules: shadowMask from the original ModelDefinitionComponent of
/// each placement, cull from the original material data of each mesh part.
#[derive(Debug, Default)]
pub struct CasterGate {
    pub windows: std::collections::BTreeMap<String, Vec<CasterRule>>,
    pub receipt: serde_json::Value,
    /// Rules of generated windows (908), built from the producer's bank draw receipts.
    generated: std::sync::RwLock<std::collections::BTreeMap<String, Vec<CasterRule>>>,
    culls: std::sync::Mutex<std::collections::BTreeMap<(String, String), CasterCull>>,
    orbit_models: Option<std::sync::Mutex<OrbitCulls>>,
    /// The proxy caster geometry per source model (`None`: no proxy), read once per process.
    proxies: std::sync::Mutex<std::collections::BTreeMap<String, Option<std::sync::Arc<ProxyCaster>>>>,
}

#[derive(Debug, Default)]
struct OrbitCulls {
    models: std::collections::VecDeque<ModelCullSummary>,
    // As with the regular gate, retain successful requested parts for the scene lifetime.
    resolved: std::collections::BTreeMap<(std::path::PathBuf, String, String, Option<usize>), CasterCull>,
}
/// Only material flags survive a model read. The installed game is fixed for this process;
/// different legacy roots or source names must never alias in the same gate.
#[derive(Debug)]
struct ModelCullSummary {
    root: std::path::PathBuf,
    source: String,
    parts: std::collections::BTreeMap<String, Vec<bool>>,
}

impl ModelCullSummary {
    fn read(root: &Path, source: &str, model: &[u8]) -> Result<Self> {
        let e = |x: d2r_assets::Error| bad(format!("model material: {}", x.0));
        let mut r = d2r_assets::gr2::Reader::new(model).map_err(e)?;
        crate::map_grunge_mask::note_model(source, &mut r);
        let top = r.root();
        let meshes = r.find(top, "Meshes").map_err(e)?;
        let mut parts = std::collections::BTreeMap::new();
        for node in r.array(meshes).map_err(e)? {
            let field = r.find(node, "Name").map_err(e)?;
            let name = r.string(field).map_err(e)?;
            need(parts.insert(name, material_sides(&mut r, node)?).is_none(), "unique original mesh name")?;
        }
        Ok(Self { root: root.to_owned(), source: source.to_owned(), parts })
    }

    fn cull(&self, part: &str, binding: Option<usize>) -> Option<CasterCull> {
        binding_cull(self.parts.get(part)?, part, binding).ok()
    }
}

#[derive(serde::Deserialize)]
struct CasterAssembly {
    placements: Vec<CasterPlacement>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CasterPlacement {
    resolved_model: String,
    model: ModelDefinition,
    transform_chain: Vec<CasterLink>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelDefinition {
    shadow_mask: u32,
}
#[derive(serde::Deserialize)]
struct CasterLink {
    entity: String,
}
#[derive(serde::Deserialize)]
struct CasterPreparation {
    draws: Vec<PreparedDraw>,
}
#[derive(serde::Deserialize)]
struct PreparedDraw {
    entity: String,
    source: String,
    part: String,
    world: [[f64; 4]; 4],
}
/// Raster cull of one mesh of an original `.model`: NONE when every material binding is
/// `IsDoubleSided` != 0 or Hair, BACK when none is; mixed meshes are refused (one caster
/// draw per mesh here; per-group state would need per-group draws).
pub fn mesh_cull(model: &[u8], mesh: &str) -> Result<CasterCull> {
    mesh_binding_cull(model, mesh, None)
}
/// [`mesh_binding_cull`] of the mesh at position `index` of the original `Meshes`
/// array (its name must agree), so a model that repeats a mesh name resolves, as prison's
/// [`crate::map_actor_shadow::material_double_sided`]; `None` = the unique-name rule.
pub fn mesh_binding_cull_at(model: &[u8], mesh: &str, index: Option<usize>, binding: Option<usize>) -> Result<CasterCull> {
    mesh_binding_cull_for(model, mesh, index, binding, None)
}
/// [`mesh_cull`] of one section: with `binding = Some(i)` (the section's original
/// `Groups[k].MaterialIndex`) only that material decides, as the original builds raster state
/// per material row; `None` is the whole-mesh rule of [`mesh_cull`].
pub fn mesh_binding_cull(model: &[u8], mesh: &str, binding: Option<usize>) -> Result<CasterCull> {
    mesh_binding_cull_for(model, mesh, None, binding, None)
}

fn material_sides(r: &mut d2r_assets::gr2::Reader, node: d2r_assets::gr2::Node) -> Result<Vec<bool>> {
    let e = |x: d2r_assets::Error| bad(format!("model material: {}", x.0));
    let mut sides = vec![];
    if r.has(node, "MaterialBindings").map_err(e)? {
        let f = r.find(node, "MaterialBindings").map_err(e)?;
        for b in r.array(f).map_err(e)? {
            let f = r.find(b, "Material").map_err(e)?;
            let m = r.object(f).map_err(e)?;
            let mut double = false;
            if m.data.valid() && m.type_ref.valid() && r.has(m, "ExtendedData").map_err(e)? {
                let f = r.find(m, "ExtendedData").map_err(e)?;
                let x = r.object(f).map_err(e)?;
                if x.data.valid() && x.type_ref.valid() {
                    if r.has(x, "IsDoubleSided").map_err(e)? {
                        let f = r.find(x, "IsDoubleSided").map_err(e)?;
                        double |= r.number(f, 0).map_err(e)? != 0.;
                    }
                    if r.has(x, "technique").map_err(e)? {
                        let f = r.find(x, "technique").map_err(e)?;
                        double |= f.member.kind == 8 && r.string(f).map_err(e)? == HAIR_TECHNIQUE;
                    }
                }
            }
            sides.push(double);
        }
    }
    Ok(sides)
}

fn binding_cull(sides: &[bool], mesh: &str, binding: Option<usize>) -> Result<CasterCull> {
    need(!sides.is_empty(), "mesh has material bindings")?;
    let double = if let Some(i) = binding {
        *sides.get(i).ok_or_else(|| bad(format!("{mesh}: material binding {i} absent")))?
    } else {
        need(sides.iter().all(|d| *d == sides[0]), &format!("mixed IsDoubleSided/Hair bindings in {mesh} (per-group caster state unresolved)"))?;
        sides[0]
    };
    Ok(if double { CasterCull::None } else { CasterCull::Back })
}

fn mesh_binding_cull_for(model: &[u8], mesh: &str, index: Option<usize>, binding: Option<usize>, source: Option<&str>) -> Result<CasterCull> {
    use d2r_assets::gr2::Reader;
    let e = |x: d2r_assets::Error| bad(format!("model material: {}", x.0));
    let mut r = Reader::new(model).map_err(e)?;
    if let Some(source) = source {
        crate::map_grunge_mask::note_model(source, &mut r);
    }
    let root = r.root();
    let f = r.find(root, "Meshes").map_err(e)?;
    let mut found = None;
    for (at, node) in r.array(f).map_err(e)?.into_iter().enumerate() {
        if index.is_some_and(|i| i != at) {
            continue;
        }
        let f = r.find(node, "Name").map_err(e)?;
        if r.string(f).map_err(e)? != mesh {
            need(index.is_none(), "mesh name at the given Meshes position")?;
            continue;
        }
        need(found.is_none(), "unique original mesh name")?;
        let sides = material_sides(&mut r, node)?;
        found = Some(binding_cull(&sides, mesh, binding)?);
    }
    found.ok_or_else(|| bad(format!("mesh {mesh} absent from the original model")))
}
fn read_caster_model(root: &Path, source: &str) -> Result<Vec<u8>> {
    d2r_assets::gamefiles::read_from_roots(&d2r_assets::gamefiles::roots(root, &MODEL_ROOTS), source)
        .map_err(|_| bad(format!("{source} absent from every model root")))
}

impl CasterGate {
    /// Joins every streamed window's packet models (preparation receipts) to their
    /// assembly placement by (resolved model, entity) and reads each mesh part's cull
    /// from the original model file. Fails closed on any unmatched or ambiguous join.
    pub fn load(root: &Path) -> Result<Self> {
        // arrow GameFiles: windows come from the runtime producer, whose rules are added per
        // window (`add_generated`, from its bank draw receipts); the pinned region-5 receipts
        // (repository proofs, not game files) are not read.
        if d2r_assets::gamefiles::active().is_some() {
            return Ok(Self {
                windows: Default::default(),
                receipt: serde_json::json!({"pinnedWindows": "not loaded (GameFiles: generated windows only)"}),
                generated: Default::default(),
                culls: Default::default(),
                orbit_models: std::env::var_os("D2R_BESTIARY_ORBIT").map(|_| Default::default()),
                proxies: Default::default(),
            });
        }
        let t0 = std::time::Instant::now();
        let bytes = std::fs::read(root.join(CASTER_ASSEMBLY))?;
        need(hex(&Sha256::digest(&bytes)) == CASTER_ASSEMBLY_SHA256, "region assembly identity")?;
        let asm: CasterAssembly = serde_json::from_slice(&bytes).map_err(bad)?;
        drop(bytes);
        let mut masks: std::collections::BTreeMap<(String, String), std::collections::BTreeSet<u32>> = Default::default();
        for p in &asm.placements {
            let entity = p.transform_chain.last().ok_or_else(|| bad("empty transform chain"))?.entity.clone();
            masks.entry((p.resolved_model.clone(), entity)).or_default().insert(p.model.shadow_mask);
        }
        let mut culls: std::collections::BTreeMap<(String, String), CasterCull> = Default::default();
        let mut windows = std::collections::BTreeMap::new();
        let mut hist: std::collections::BTreeMap<String, usize> = Default::default();
        let (mut draws, mut none) = (0usize, 0usize);
        let mut dirs: Vec<_> = std::fs::read_dir(root.join(CASTER_PREPARATION))?.collect::<std::io::Result<Vec<_>>>()?;
        dirs.sort_by_key(|d| d.file_name());
        for d in dirs {
            let name = d.file_name().to_string_lossy().into_owned();
            let Some(key) = name.strip_prefix("draw-") else { continue };
            let prep: CasterPreparation = serde_json::from_slice(&std::fs::read(d.path().join("preparation.json"))?).map_err(bad)?;
            let mut rules = Vec::with_capacity(prep.draws.len());
            for p in prep.draws {
                let set = masks.get(&(p.source.clone(), p.entity.clone())).ok_or_else(|| bad(format!("{key}: no assembly placement for {} / {}", p.source, p.entity)))?;
                need(set.len() == 1, &format!("{key}: ambiguous shadowMask for {} / {}", p.source, p.entity))?;
                let shadow_mask = *set.iter().next().unwrap();
                let ck = (p.source.clone(), p.part.clone());
                let cull = match culls.get(&ck) {
                    Some(c) => *c,
                    None => {
                        let model = d2r_assets::gamefiles::read_from_roots(&d2r_assets::gamefiles::roots(root, &MODEL_ROOTS), &p.source).map_err(|_| bad(format!("{} absent from every model root", p.source)))?;
                        let c = mesh_binding_cull_for(&model, &p.part, None, None, Some(&p.source))?;
                        culls.insert(ck, c);
                        c
                    }
                };
                *hist.entry(format!("{shadow_mask}")).or_default() += 1;
                draws += 1;
                none += (cull == CasterCull::None) as usize;
                let world: M4 = std::array::from_fn(|k| p.world[k / 4][k % 4] as f32);
                rules.push(CasterRule { entity: p.entity, source: p.source, part: p.part, shadow_mask, light_mask: None, ghost_roof: false, cull, world, proxy: None });
            }
            windows.insert(key.to_owned(), rules);
        }
        need(!windows.is_empty(), "preparation receipts of the streamed windows")?;
        let receipt = serde_json::json!({"assembly": CASTER_ASSEMBLY, "assembly_sha256": CASTER_ASSEMBLY_SHA256, "windows": windows.len(), "draws": draws,
            "shadow_mask_histogram": hist, "slice0_casters": windows.values().flatten().filter(|r| casts_into_slice(0, r.shadow_mask)).count(),
            "cull_none_draws": none, "distinct_mesh_parts": culls.len(), "load_ms": t0.elapsed().as_secs_f64() * 1e3});
        Ok(Self { windows, receipt, generated: Default::default(), culls: std::sync::Mutex::new(culls), orbit_models: None, proxies: Default::default() })
    }
    pub fn rules(&self, window: &str) -> Result<std::borrow::Cow<'_, [CasterRule]>> {
        if let Some(v) = self.windows.get(window) {
            return Ok(std::borrow::Cow::Borrowed(v.as_slice()));
        }
        let g = self.generated.read().map_err(|_| bad("caster rules lock"))?;
        g.get(window).map(|v| std::borrow::Cow::Owned(v.clone())).ok_or_else(|| bad(format!("no caster rules for window {window}")))
    }
    pub fn has(&self, window: &str) -> bool {
        self.windows.contains_key(window) || self.generated.read().is_ok_and(|g| g.contains_key(window))
    }
    /// 908 generated window: rules from the producer's bank draw receipts (row provenance
    /// `bankDraws`, packet order; the fields of the from_window_sources preparation receipts, CPU-tested
    /// equal on region-5) with each draw's placement `shadowMask` and the mesh cull read from
    /// the original model, as [`Self::load`] does for the pinned windows.
    pub fn add_generated(&self, root: &Path, window: &str, draws: &serde_json::Value) -> Result<usize> {
        self.add_generated_timed(root, window, draws).map(|s| s.draws)
    }
    /// The mesh cull of one (source, part#material), from the
    /// cache or read from the original model (miss: file read + `mesh_binding_cull`, timed).
    fn cull_for(&self, root: &Path, source: &str, part: &str, binding: Option<usize>, stats: &mut GeneratedCasterStats) -> Result<CasterCull> {
        self.cull_for_at(root, source, part, None, binding, stats)
    }
    /// Cached material cull shared by visible foliage and casters. The producer's mesh index
    /// disambiguates repeated names, and the binding selects the section within that mesh.
    pub fn cull_for_at(&self, root: &Path, source: &str, part: &str, mesh: Option<usize>, binding: Option<usize>, stats: &mut GeneratedCasterStats) -> Result<CasterCull> {
        if let Some(models) = self.orbit_models.as_ref().filter(|_| mesh.is_none()) {
            let key = (root.to_owned(), source.to_owned(), part.to_owned(), binding);
            {
                let mut cache = models.lock().map_err(|_| bad("cull lock"))?;
                if let Some(&cull) = cache.resolved.get(&key) { return Ok(cull); }
                if let Some(cull) = cache.models.iter().rev().find(|m| m.root == root && m.source == source)
                    .and_then(|m| m.cull(part, binding))
                {
                    cache.resolved.insert(key, cull);
                    return Ok(cull);
                }
            }
            let started = std::time::Instant::now();
            let model = read_caster_model(root, source)?;
            stats.read_bytes += model.len() as u64;
            // A malformed sibling mesh must not invalidate a valid requested mesh. Ambiguous,
            // missing and invalid requests take the original per-part path and can be retried.
            let (cull, summary) = if let Ok(summary) = ModelCullSummary::read(root, source, &model)
                && let Some(cull) = summary.cull(part, binding)
            {
                (cull, Some(summary))
            } else {
                (mesh_binding_cull_for(&model, part, None, binding, Some(source))?, None)
            };
            stats.misses += 1;
            stats.read_ms += started.elapsed().as_secs_f64() * 1e3;
            let mut cache = models.lock().map_err(|_| bad("cull lock"))?;
            if let Some(summary) = summary {
                cache.models.retain(|m| m.root != root || m.source != source);
                if cache.models.len() >= 32 { cache.models.pop_front(); }
                cache.models.push_back(summary);
            }
            cache.resolved.insert(key, cull);
            return Ok(cull);
        }
        let ck = (source.to_owned(), match (binding, mesh) {
            (Some(b), None) => format!("{part}#{b}"),
            (None, None) => part.to_owned(),
            (b, Some(m)) => format!("{part}@{m}#{}", b.map_or("all".into(), |b| b.to_string())),
        });
        if let Some(c) = self.culls.lock().map_err(|_| bad("cull lock"))?.get(&ck).copied() {
            return Ok(c);
        }
        let t = std::time::Instant::now();
        let model = read_caster_model(root, source)?;
        stats.read_bytes += model.len() as u64;
        let c = mesh_binding_cull_for(&model, part, mesh, binding, Some(source))?;
        stats.misses += 1;
        stats.read_ms += t.elapsed().as_secs_f64() * 1e3;
        self.culls.lock().map_err(|_| bad("cull lock"))?.insert(ck, c);
        Ok(c)
    }
    /// The proxy caster geometry of `source` from the cache, or read from the original model
    /// (counted as a model read). `None` with `D2R_SHADOW_PROXY=0`.
    fn proxy_for(&self, root: &Path, source: &str, stats: &mut GeneratedCasterStats) -> Result<Option<std::sync::Arc<ProxyCaster>>> {
        if !shadow_proxy_on() {
            return Ok(None);
        }
        if let Some(p) = self.proxies.lock().map_err(|_| bad("proxy lock"))?.get(source) {
            return Ok(p.clone());
        }
        let t = std::time::Instant::now();
        let model = read_caster_model(root, source)?;
        stats.read_bytes += model.len() as u64;
        // A proxy the caster stream cannot take (for example the Act III raw24 proxies) keeps the visible caster rows of
        // that source, labelled (the window's rules still bind).
        let p = match ProxyCaster::from_model(source, &model) {
            Ok(p) => p.map(std::sync::Arc::new),
            Err(e) => {
                eprintln!("1211 shadow proxy {source} WITHHELD ({e}): its visible meshes keep casting (UNRESOLVED host limit)");
                None
            }
        };
        stats.misses += 1;
        stats.read_ms += t.elapsed().as_secs_f64() * 1e3;
        if let Some(p) = &p {
            eprintln!("1211 shadow proxy {source}: meshes {:?}, {} rows, {} triangles, {} draws", p.meshes, p.vertices.len() / d2r_map::caster_bounds::RAW20_STRIDE, p.indices.len() / 3, p.draws.len());
        }
        Ok(self.proxies.lock().map_err(|_| bad("proxy lock"))?.entry(source.to_owned()).or_insert(p).clone())
    }
    /// The proxy caster geometry already read for `source` (tests and receipts).
    pub fn proxy(&self, source: &str) -> Option<std::sync::Arc<ProxyCaster>> {
        self.proxies.lock().ok()?.get(source).cloned().flatten()
    }
    /// Resolve the mesh culls of a generated window's bank draws into the
    /// cache ahead of its bind (called off the frame thread). Errors are left to the bind-time
    /// `add_generated`, which reports them as before; rules and models are unchanged.
    pub fn warm_generated(&self, root: &Path, draws: &serde_json::Value) -> GeneratedCasterStats {
        let mut stats = GeneratedCasterStats::default();
        for d in draws.as_array().map(Vec::as_slice).unwrap_or(&[]) {
            if let (Some(source), Some(part)) = (d["source"].as_str(), d["part"].as_str()) {
                stats.draws += 1;
                let _ = self.cull_for_at(root, source, part, d["mesh"].as_u64().map(|m| m as usize), d["material"].as_u64().map(|b| b as usize), &mut stats);
                let _ = self.proxy_for(root, source, &mut stats);
            }
        }
        stats
    }
    /// As [`Self::add_generated`], with the draw count, cull cache misses, model bytes read and read time.
    pub fn add_generated_timed(&self, root: &Path, window: &str, draws: &serde_json::Value) -> Result<GeneratedCasterStats> {
        let mut stats = GeneratedCasterStats::default();
        let draws = draws.as_array().ok_or_else(|| bad(format!("{window}: bankDraws absent")))?;
        let mut rules = Vec::with_capacity(draws.len());
        for (i, d) in draws.iter().enumerate() {
            let s = |k: &str| d[k].as_str().map(str::to_owned).ok_or_else(|| bad(format!("{window}: draw {i} {k}")));
            let (source, entity, part) = (s("source")?, s("entity")?, s("part")?);
            let shadow_mask = d["shadowMask"].as_u64().and_then(|m| u32::try_from(m).ok()).ok_or_else(|| bad(format!("UNRESOLVED: {window} draw {i} {source} / {entity} has no placement shadowMask")))?;
            let light_mask = d["lightMask"].as_u64().and_then(|m| u32::try_from(m).ok());
            let binding = d["material"].as_u64().map(|b| b as usize);
            let cull = self.cull_for_at(root, &source, &part, d["mesh"].as_u64().map(|m| m as usize), binding, &mut stats)?;
            let mut world: M4 = [0.; 16];
            for (k, w) in world.iter_mut().enumerate() {
                *w = d["world"][k / 4][k % 4].as_f64().ok_or_else(|| bad(format!("{window}: draw {i} world")))? as f32;
            }
            let proxy = self.proxy_for(root, &source, &mut stats)?;
            rules.push(CasterRule { entity, source, part, shadow_mask, light_mask, ghost_roof: ghost_roof(d), cull, world, proxy });
        }
        stats.draws = rules.len();
        self.generated.write().map_err(|_| bad("caster rules lock"))?.insert(window.to_owned(), rules);
        Ok(stats)
    }
    pub fn remove_generated(&self, window: &str) {
        if let Ok(mut g) = self.generated.write() {
            g.remove(window);
        }
    }
}
fn source_stage(root: &Path, (file, sha, n): (&str, &str, u64), stage: d2r_shader_iridia::Stage) -> Result<d2r_shader_iridia::SourceShader> {
    // arrow GameFiles: `<family>-<key>.dxbc` = PRM[ permutation `key` of the installed
    // `data/hd/shaders/<family>.bin`; the captured hash is a cache identity (warning only).
    if d2r_assets::gamefiles::active().is_some() {
        let (family, key) = file.trim_end_matches(".dxbc").rsplit_once('-').ok_or_else(|| bad("shadow program name"))?;
        let res = format!("data/hd/shaders/{family}.bin");
        let key: u32 = key.parse().map_err(|_| bad("shadow permutation key"))?;
        let bytes = d2r_assets::gamefiles::shader_permutation(&res, key).map_err(|e| bad(e.0))?;
        let h = hex(&Sha256::digest(&bytes));
        if h != sha {
            eprintln!("map_shadows: {res} permutation {key}: installed DXBC differs from the 3.3.93847 identity (cache key only)");
        }
        let id = d2r_shader_iridia::SourceIdentity { path: res, resource_sha256: h.clone(), resource_bytes: bytes.len() as u64, offset: 0, byte_count: bytes.len() as u64, dxbc_sha256: h, stage };
        return d2r_shader_iridia::extract_original(&id, |_| Ok(bytes.clone())).map_err(bad);
    }
    let bytes = std::fs::read(root.join(DXBC_DIR).join(file))?;
    need(bytes.len() as u64 == n && hex(&Sha256::digest(&bytes)) == sha, "original shadow container identity")?;
    let id = d2r_shader_iridia::SourceIdentity {
        path: format!("data/hd/shaders/{file}"),
        resource_sha256: sha.into(),
        resource_bytes: n,
        offset: 0,
        byte_count: n,
        dxbc_sha256: sha.into(),
        stage,
    };
    d2r_shader_iridia::extract_original(&id, |_| Ok(bytes.clone())).map_err(bad)
}
pub fn target_contract(backend: &str) -> d2r_shader_iridia::TargetContract {
    d2r_shader_iridia::TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: backend.into(),
        max_bind_groups: 3,
        max_bindings_per_bind_group: 128,
        max_uniform_buffer_binding_size: 1536,
        max_storage_buffer_binding_size: 134_217_728,
        compute: None,
    }
}
pub fn draw_contract() -> d2r_shader_iridia::stage_link::DrawContract {
    d2r_shader_iridia::stage_link::DrawContract {
        revision: d2r_shader_iridia::stage_link::DRAW_REVISION.into(),
        topology: "triangle-list".into(),
        base_group: 0,
        base_binding: 127,
    }
}
impl CasterPrograms {
    /// Prepares the original caster pair. VS: CB0 (object rows) at (0,0) and
    /// CB3 (shadow view rows) at (0,3), 1536-byte roots. PS: no resources.
    pub fn prepare(root: &Path, backend: &str) -> Result<Self> {
        Self::prepare_rigid(root, backend, false)
    }

    /// Original rigid spot caster (models_shadows_v key 2).
    pub fn prepare_spot(root: &Path, backend: &str) -> Result<Self> {
        Self::prepare_rigid(root, backend, true)
    }

    fn prepare_rigid(root: &Path, backend: &str, spot: bool) -> Result<Self> {
        use d2r_shader_iridia::resource_contract::{CallerContract, RESOURCE_REVISION, RegisterClass, ResourceContract, ResourceContractKind as K};
        let t0 = std::time::Instant::now();
        let source = if spot { CASTER_SPOT_VS } else { CASTER_VS };
        let profile = if spot { "map-shadow895-models-shadows-perm2-v1" } else { CASTER_PROFILE };
        let vs = source_stage(root, source, d2r_shader_iridia::Stage::Vertex)?;
        let ps = source_stage(root, CASTER_PS, d2r_shader_iridia::Stage::Fragment)?;
        let inv = d2r_shader_iridia::inspect_source(&vs).map_err(bad)?;
        let mut regs = vec![];
        for r in inv.interface["resources"].as_array().ok_or_else(|| bad("VS inventory"))? {
            let d = &r["provenance"]["d3d"];
            need(d["class"] == "constant_buffer" && d["space"] == 0, "caster VS declares constant buffers only")?;
            regs.push(d["register"].as_u64().unwrap_or(99) as u32);
        }
        regs.sort();
        let expected: &[u32] = if spot { &[0, 2, 3] } else { &[0, 3] };
        need(regs == expected, "caster VS constant buffers match original permutation")?;
        let cb = |register: u32| ResourceContract {
            class: RegisterClass::ConstantBuffer,
            register,
            space: 0,
            count: 1,
            group: 0,
            binding: register,
            resource: K::ConstantBuffer { bound_bytes: if register == 2 { 96 } else { 1536 } },
        };
        let vc = CallerContract { revision: RESOURCE_REVISION.into(), resources: expected.iter().copied().map(cb).collect() };
        let pc = CallerContract { revision: RESOURCE_REVISION.into(), resources: vec![] };
        let prepared = d2r_shader_iridia::prepare_controlled_graphics(profile, &vs, &ps, &vc, &pc, &draw_contract(), &target_contract(backend), None).map_err(bad)?;
        prepared.validate_artifact().map_err(bad)?;
        let gate = std::sync::Arc::new(CasterGate::load(root)?);
        let receipt = serde_json::json!({
            "gate": gate.receipt,
            "profile": profile,
            "vertex": {"file": source.0, "dxbc_sha256": source.1, "payload": prepared.vertex.identity().payload_sha256},
            "fragment": {"file": CASTER_PS.0, "dxbc_sha256": CASTER_PS.1, "payload": prepared.fragment.identity().payload_sha256},
            "backend": backend,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { prepared, gate, receipt })
    }
}

/// Re-projected terrain receiver program (CPU).
pub struct TerrainShadowProgram {
    pub pixel_wgsl: String,
    pub receipt: serde_json::Value,
}
impl TerrainShadowProgram {
    pub fn prepare(root: &Path) -> Result<Self> {
        use d2r_iridia_terrain::terrain_iridia as terrain_backend;
        let source_root = d2r_assets::gamefiles::root_or(root.join("artifacts/synchronous-water/native08/source"));
        let sources = terrain_backend::Sources::load(|p| Ok(d2r_assets::gamefiles::read_under(&source_root, p)?))?;
        let p = if crate::map_terrain::witness_check() {
            let witness = terrain_backend::terrain_scene::load_manifest(&sources, &root.join(crate::map_terrain::TERRAIN_SCENE_WITNESS))?;
            terrain_backend::terrain_scene::terrain_shadow::prepare_shadow_pixel(&sources, &witness)?
        } else {
            terrain_backend::terrain_scene::terrain_shadow::prepare_shadow_pixel_from_sources(&sources)?
        };
        eprintln!("895 terrain shadow pixel program: {}", crate::map_terrain::pixel_route());
        need(p.source_math_control_preserved && !p.physical_null_substitutes && !p.current_world_or_gpu_authority, "shadow pixel authority")?;
        let receipt = serde_json::json!({"revision": p.revision, "preparation_key": p.preparation_key, "wgsl_sha256": p.wgsl_sha256,
            "physical_t39_samples": p.projection["physical_t39_samples"], "projected_sites": p.projection["sites"].as_array().map(|a| a.len()), "pixel_route": crate::map_terrain::pixel_route()});
        Ok(Self { pixel_wgsl: p.wgsl, receipt })
    }
}

// ------------------------------------------------------------ GPU --------
/// Shared shadow array + views + samplers (one per device).
#[derive(Clone)]
pub struct ShadowTargets {
    pub texture: wgpu::Texture,
    pub slice_views: [wgpu::TextureView; 2],
    pub array_view: wgpu::TextureView,
    pub s3: wgpu::Sampler,
    pub s6: wgpu::Sampler,
}
impl ShadowTargets {
    pub fn required_features() -> wgpu::Features {
        wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER
    }
    pub fn new(device: &wgpu::Device, compare: wgpu::CompareFunction) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("895 directional shadow array (t39)"),
            size: wgpu::Extent3d { width: DIRECTIONAL_RESOLUTION, height: DIRECTIONAL_RESOLUTION, depth_or_array_layers: SLICES },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let slice = |i: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("895 shadow slice"),
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: i,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        let slice_views = [slice(0), slice(1)];
        let array_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("895 shadow array view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            aspect: wgpu::TextureAspect::DepthOnly,
            ..Default::default()
        });
        let (s3, s6) = Self::samplers(device, compare);
        Self { texture, slice_views, array_view, s3, s6 }
    }

    /// Allocates a single-layer D16 backing texture for caching static directional Slice 0 geometry.
    pub fn create_static_slice0(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("directional shadow static slice0 cache"),
            size: wgpu::Extent3d { width: DIRECTIONAL_RESOLUTION, height: DIRECTIONAL_RESOLUTION, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("directional shadow static slice0 view"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            ..Default::default()
        });
        (texture, view)
    }

    /// Copies the cached static backing texture into directional Slice 0.
    pub fn copy_slice0_from(&self, encoder: &mut wgpu::CommandEncoder, src: &wgpu::Texture) {
        encoder.copy_texture_to_texture(
            src.as_image_copy(),
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d { width: DIRECTIONAL_RESOLUTION, height: DIRECTIONAL_RESOLUTION, depth_or_array_layers: 1 },
        );
    }

    /// Copies the current directional Slice 0 into the static backing texture.
    pub fn copy_slice0_to(&self, encoder: &mut wgpu::CommandEncoder, dst: &wgpu::Texture) {
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            dst.as_image_copy(),
            wgpu::Extent3d { width: DIRECTIONAL_RESOLUTION, height: DIRECTIONAL_RESOLUTION, depth_or_array_layers: 1 },
        );
    }

    pub fn samplers(device: &wgpu::Device, compare: wgpu::CompareFunction) -> (wgpu::Sampler, wgpu::Sampler) {
        // The original quality-0 sampler table uses s3 for point clamp and
        // s6 for linear comparison with border 0 and the original comparison function.
        let s3 = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("895 original s3 point clamp"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            lod_min_clamp: 0.,
            lod_max_clamp: 16.,
            ..Default::default()
        });
        let s6 = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("895 original s6 comparison linear border0"),
            address_mode_u: wgpu::AddressMode::ClampToBorder,
            address_mode_v: wgpu::AddressMode::ClampToBorder,
            address_mode_w: wgpu::AddressMode::ClampToBorder,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            lod_min_clamp: 0.,
            lod_max_clamp: 16.,
            compare: Some(compare),
            border_color: Some(wgpu::SamplerBorderColor::TransparentBlack),
            ..Default::default()
        });
        (s3, s6)
    }
}

/// Caster pipeline (original precise VS + empty PS through 882 create_pair).
/// `pipeline` culls BACK (the state the host binds); `pipeline_cull_none` serves
/// `IsDoubleSided`/Hair draws and `pipeline_mirrored` (cull FRONT) mirrored placements
/// (910), switched per draw by [`CasterWindow::record`] ([`caster_pipeline_index`]).
/// Use dynamic-offset group 0 (roots0 + view_cb) for static-map
/// `CasterWindow` (1 BindGroup per window instead of 3 × N_draws = ~1,500 BindGroups/window),
/// plus within-cell draw sorting by `(variant, vb, ib)` with VB/IB dedup.
/// Off: `D2R_CASTER_DYN_BG=0`.
pub const CASTER_DYN_BG_ENV: &str = "D2R_CASTER_DYN_BG";

pub fn caster_dyn_bg_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| caster_dyn_bg_for(std::env::var(CASTER_DYN_BG_ENV).ok().as_deref()))
}

fn caster_dyn_bg_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn caster_buf_key(b: &wgpu::Buffer) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

pub struct CasterPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub pipeline_cull_none: wgpu::RenderPipeline,
    pub pipeline_mirrored: wgpu::RenderPipeline,
    /// Parallel dynamic-offset caster pipelines (`(0, 0)` roots0 + `(0, 3)` view_cb)
    /// and their group-0 layout, leaving static `pipeline`/`layouts` untouched for actors/deformers/rollback.
    pub(crate) dyn_pipelines: Option<([wgpu::RenderPipeline; 3], wgpu::BindGroupLayout)>,
    pub gate: std::sync::Arc<CasterGate>,
    pub layouts: Vec<wgpu::BindGroupLayout>,
    pub view_cb: wgpu::Buffer,
    pub receipt: serde_json::Value,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthPolicy {
    pub compare: wgpu::CompareFunction,
    pub clear: f32,
    pub bias: wgpu::DepthBiasState,
}
impl CasterPipeline {
    /// Share immutable caster programs with an independently staged set of light views.
    pub fn with_views(&self, device: &wgpu::Device, gate: std::sync::Arc<CasterGate>) -> Self {
        let view_cb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("895 private shadow view CB3"),
            size: 3 * 1536,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline: self.pipeline.clone(), pipeline_cull_none: self.pipeline_cull_none.clone(),
            pipeline_mirrored: self.pipeline_mirrored.clone(), dyn_pipelines: self.dyn_pipelines.clone(),
            gate, layouts: self.layouts.clone(), view_cb, receipt: self.receipt.clone() }
    }

    pub fn new(owner: &crate::precise_stage::PreciseOwner, programs: &CasterPrograms, depth: DepthPolicy) -> Result<Self> {
        use crate::precise_stage as ps;
        let device = owner.device();
        let vs = ps::StagePayload::from_shader_payload(programs.prepared.vertex.payload())?;
        let fs = ps::StagePayload::from_shader_payload(programs.prepared.fragment.payload())?;
        let vs_words = match &vs {
            ps::StagePayload::Precise(p) => p.words().clone(),
            ps::StagePayload::Ordinary { words, .. } => words.clone(),
        };
        let inputs: Vec<u32> = ps::SpirvInterface::scan(&vs_words)?.inputs.iter().map(|v| v.location).collect();
        let mods = ps::create_pair(owner, &vs, &fs)?;
        let objects = mods.layout.create(device, "895 caster");
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Standard raw20 stream (map_standard::RAW20) at the original input registers.
        let formats = [wgpu::VertexFormat::Snorm16x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Float16x2];
        let offsets = [0u64, 8, 12, 16];
        let attrs: Vec<wgpu::VertexAttribute> = inputs
            .iter()
            .map(|l| wgpu::VertexAttribute { format: formats[*l as usize], offset: offsets[*l as usize], shader_location: *l })
            .collect();
        need(inputs.iter().all(|l| *l < 4), "caster VS inputs are raw20 registers")?;
        let create = |primitive: wgpu::PrimitiveState, label: &str| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&objects.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mods.vertex.module,
                entry_point: Some(&mods.vertex.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive,
            depth_stencil: Some(wgpu::DepthStencilState {
                format: SHADOW_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(depth.compare),
                stencil: Default::default(),
                bias: depth.bias,
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets: &[] }),
            multiview_mask: None,
            cache: None,
        });
        let pipeline = create(caster_variant(CasterCull::Back, false), "895 original shadow casters (vs_models_shadows_v perm0, cull back)");
        let pipeline_cull_none = create(caster_variant(CasterCull::None, false), "895 original shadow casters (vs_models_shadows_v perm0, cull none)");
        let pipeline_mirrored = create(caster_variant(CasterCull::Back, true), "895 original shadow casters (vs_models_shadows_v perm0, 910 mirrored, cull front)");
        let dyn_pipelines = if caster_dyn_bg_on() && device.limits().max_dynamic_uniform_buffers_per_pipeline_layout >= 2 {
            let dyn_set = std::collections::BTreeSet::from([(0u32, 0u32), (0u32, 3u32)]);
            match ps::create_pair_dynamic(owner, &vs, &fs, dyn_set) {
                Ok(dmods) if dmods.layout.group_count() >= 1 => {
                    let dobjects = dmods.layout.create(device, "895 caster dyn");
                    let create_dyn = |primitive: wgpu::PrimitiveState, label: &str| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&dobjects.pipeline_layout),
                        vertex: wgpu::VertexState {
                            module: &dmods.vertex.module,
                            entry_point: Some(&dmods.vertex.entry),
                            compilation_options: Default::default(),
                            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
                        },
                        primitive,
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: SHADOW_FORMAT,
                            depth_write_enabled: Some(true),
                            depth_compare: Some(depth.compare),
                            stencil: Default::default(),
                            bias: depth.bias,
                        }),
                        multisample: Default::default(),
                        fragment: Some(wgpu::FragmentState { module: &dmods.fragment.module, entry_point: Some(&dmods.fragment.entry), compilation_options: Default::default(), targets: &[] }),
                        multiview_mask: None,
                        cache: None,
                    });
                    let dp = [
                        create_dyn(caster_variant(CasterCull::Back, false), "895 original shadow casters dyn (cull back)"),
                        create_dyn(caster_variant(CasterCull::None, false), "895 original shadow casters dyn (cull none)"),
                        create_dyn(caster_variant(CasterCull::Back, true), "895 original shadow casters dyn (mirrored, cull front)"),
                    ];
                    Some((dp, dobjects.bind_group_layouts[0].clone()))
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("caster pipeline validation: {e}")));
        }
        let view_cb = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("895 shadow view CB3 (rows 21..24 = light clip)"),
            size: 3 * 1536,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let plan = |m: &ps::PreciseStageModule| m.summary();
        let receipt = serde_json::json!({"vertex":plan(&mods.vertex),"fragment":plan(&mods.fragment),"vertex_inputs":inputs,
            "vs_precise":matches!(vs, ps::StagePayload::Precise(_)),"fs_precise":matches!(fs, ps::StagePayload::Precise(_)),"depth":format!("{depth:?}"),
            "primitive":{"back":format!("{:?}", caster_primitive(CasterCull::Back)),"none":format!("{:?}", caster_primitive(CasterCull::None)),
                "mirrored":format!("{:?}", caster_variant(CasterCull::Back, true))}});
        Ok(Self { pipeline, pipeline_cull_none, pipeline_mirrored, dyn_pipelines, gate: programs.gate.clone(), layouts: objects.bind_group_layouts, view_cb, receipt })
    }
    /// Light clip rows of this frame (ring slot `slot` of 3).
    pub fn write_view(&self, queue: &wgpu::Queue, slot: u32, clip: &M4) {
        let mut bytes = [0u8; 64];
        for (i, v) in clip.iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        crate::frame_upload::write(queue, &self.view_cb, slot as u64 * 1536 + 21 * 16, &bytes);
    }
}

/// One caster draw over content-shared uploaded buffers.
struct CasterDraw {
    vertices: gpu::BufferRange,
    indices: gpu::BufferRange,
    count: u32,
    /// Static-offset bind groups (when `dyn_group` is absent), one per view slot.
    groups: Option<[wgpu::BindGroup; 3]>,
    /// Byte offset of this draw's root0 inside `roots0` (always a multiple of 1536 = 6 * 256).
    root0_offset: u32,
    /// World-space AABB of the model (decoded original raw20 positions x world rows).
    bounds: [[f32; 3]; 2],
    cull: CasterCull,
    /// 910: mirrored placement (selector byte 1) -> FRONT-cull variant.
    mirrored: bool,
    /// `ModelFacts::mesh` (1-based packet draw number).
    mesh: usize,
}
impl CasterDraw {
    fn variant(&self) -> usize {
        caster_pipeline_index(self.cull, self.mirrored)
    }
}
/// A spatially compact run of caster draws recorded once per view slot.
struct CasterChunk {
    /// Union of the members' world AABBs.
    bounds: [[f32; 3]; 2],
    draws: usize,
    /// Indices into `CasterWindow::draws` belonging to this chunk (used when only this chunk has hidden roof meshes).
    members: Vec<usize>,
    /// True when at least one draw in `members` is currently in `CasterWindow::hidden`.
    has_hidden: bool,
    bundles: [wgpu::RenderBundle; 3],
}
/// 900: draws per caster chunk.
pub const CASTER_CHUNK: usize = 32;
/// Admitted Standard models of one window as slice-0 casters.
pub struct CasterWindow {
    window: Window,
    /// parts B1.0: the bound vertex and index ranges and their lease.
    input: std::sync::Arc<CasterBindInput>,
    _roots0: wgpu::Buffer,
    /// One dynamic-offset group-0 BindGroup shared by all draws in this window.
    dyn_group: Option<wgpu::BindGroup>,
    draws: Vec<CasterDraw>,
    /// Static (cull back, cull none, mirrored cull front) caster pipelines ([`caster_pipeline_index`]).
    pipelines: [wgpu::RenderPipeline; 3],
    /// Dynamic-offset caster pipelines matching `dyn_group` (same order). Direct draws
    /// must bind these whenever using `dyn_group`; the static `pipelines` reject it.
    dyn_pipelines: Option<[wgpu::RenderPipeline; 3]>,
    /// Admitted models left out of slice 0 by the shadowMask gate.
    gated: usize,
    chunks: Vec<CasterChunk>,
    /// `ModelFacts::mesh` numbers left out while their entity fades without keep-shadow.
    hidden: std::collections::BTreeSet<usize>,
    /// Deterministic hash of `hidden` for shadow cache invalidation.
    hidden_hash: u64,
    /// Union world AABB of all caster draws in this window for O(1) whole-window clip cull.
    window_bounds: Option<[[f32; 3]; 2]>,
}

/// O(1) window-level AABB cull & stack chunk list for shadow caster windows
/// (`CasterWindow` and `AlphaThresholdWindow`). Off: `D2R_AT_CASTER_BOUNDS=0`.
pub fn caster_bounds_cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AT_CASTER_BOUNDS").map_or(true, |v| v.trim() != "0"))
}
fn read(v: &src::ByteView) -> Result<Vec<u8>> {
    let mut b = vec![0; v.len() as usize];
    v.read_exact_at(0, &mut b).map_err(|e| bad(e))?;
    Ok(b)
}
/// Original raw20 position decode of `vs_models_shadows_v` (and vs_models_v):
/// xyz * 2^(13 w) of the Snorm16x4 element (DXBC `exp` is base 2).
pub fn decode_position(v: &[u8]) -> [f32; 3] {
    d2r_map::caster_bounds::raw20_position(v)
}
/// Reuse decoded positions within a window and oriented AABBs across windows for identical
/// `(vertex_identity, linear_3x3)` placements. Off: `D2R_CASTER_BOUNDS_CACHE=0`.
pub fn caster_bounds_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CASTER_BOUNDS_CACHE").map_or(true, |v| v.trim() != "0"))
}

const ORIENTED_AABB_CACHE_CAP: usize = 32_768;

type OrientedAabbKey = ([u8; 32], [u32; 9]);

fn oriented_aabb_cache() -> &'static std::sync::RwLock<std::collections::HashMap<OrientedAabbKey, [[f32; 3]; 2]>> {
    static CACHE: std::sync::OnceLock<std::sync::RwLock<std::collections::HashMap<OrientedAabbKey, [[f32; 3]; 2]>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::RwLock::new(std::collections::HashMap::new()))
}

fn caster_bounds_uncached(packet: &src::Packet, facts: &StandardSourceFacts) -> Result<Vec<[[f32; 3]; 2]>> {
    let mut out = Vec::with_capacity(facts.models.len());
    for m in &facts.models {
        let mesh = &packet.models()[m.mesh - 1];
        let verts = read(mesh.vertices())?;
        let world = d2r_map::caster_bounds::root0_world(&m.root0).map_err(bad)?;
        out.push(d2r_map::caster_bounds::raw20_world_aabb(&verts, &world).map_err(bad)?);
    }
    Ok(out)
}

fn caster_bounds_cached(packet: &src::Packet, facts: &StandardSourceFacts) -> Result<Vec<[[f32; 3]; 2]>> {
    let mut out = Vec::with_capacity(facts.models.len());
    let mut local_oriented: std::collections::HashMap<OrientedAabbKey, [[f32; 3]; 2]> = std::collections::HashMap::new();
    let mut local_positions: std::collections::HashMap<[u8; 32], Vec<[f32; 3]>> = std::collections::HashMap::new();
    let mut new_oriented: Vec<(OrientedAabbKey, [[f32; 3]; 2])> = Vec::new();
    let global = oriented_aabb_cache();
    for m in &facts.models {
        let mesh = &packet.models()[m.mesh - 1];
        let world = d2r_map::caster_bounds::root0_world(&m.root0).map_err(bad)?;
        let (linear, linear_bits, translation) = d2r_map::caster_bounds::split_world_linear(&world);
        let vert_id = mesh.vertices().upload_identity().map_err(bad)?;
        let key = (vert_id, linear_bits);
        let oriented = if let Some(&bounds) = local_oriented.get(&key) {
            bounds
        } else if let Some(&bounds) = global.read().unwrap_or_else(|e| e.into_inner()).get(&key) {
            local_oriented.insert(key, bounds);
            bounds
        } else {
            let positions = match local_positions.entry(vert_id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let verts = read(mesh.vertices())?;
                    let decoded = d2r_map::caster_bounds::decode_raw20_positions(&verts).map_err(bad)?;
                    e.insert(decoded)
                }
            };
            let bounds = d2r_map::caster_bounds::linear3x3_aabb(positions, &linear).map_err(bad)?;
            local_oriented.insert(key, bounds);
            new_oriented.push((key, bounds));
            bounds
        };
        out.push(d2r_map::caster_bounds::translate_aabb(oriented, translation).map_err(bad)?);
    }
    if !new_oriented.is_empty() {
        let mut cache = global.write().unwrap_or_else(|e| e.into_inner());
        if cache.len() + new_oriented.len() > ORIENTED_AABB_CACHE_CAP {
            cache.clear();
        }
        for (key, bounds) in new_oriented {
            cache.insert(key, bounds);
        }
    }
    Ok(out)
}

/// World AABB of every admitted model's decoded raw20 positions (CPU only;
/// runs on the facts worker pool so the frame-thread bind does no decode).
pub fn caster_bounds(source: &RendererPrepared, facts: &StandardSourceFacts) -> Result<Vec<[[f32; 3]; 2]>> {
    source.check().map_err(bad)?;
    let packet = source.packet(0).map_err(bad)?;
    if caster_bounds_cache_on() {
        caster_bounds_cached(packet, facts)
    } else {
        caster_bounds_uncached(packet, facts)
    }
}
impl CasterWindow {
    pub fn bind(device: &wgpu::Device, queue: &wgpu::Queue, pipe: &CasterPipeline, uploaded: &gpu::UploadedWindow, window: &Window, source: &RendererPrepared, facts: &StandardSourceFacts) -> Result<Self> {
        let bounds = caster_bounds(source, facts)?;
        Self::bind_with_bounds(device, queue, pipe, uploaded, window, source, facts, &bounds)
    }
    /// As [`Self::bind`] with bounds from [`caster_bounds`] computed earlier.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_with_bounds(device: &wgpu::Device, queue: &wgpu::Queue, pipe: &CasterPipeline, uploaded: &gpu::UploadedWindow, window: &Window, source: &RendererPrepared, facts: &StandardSourceFacts, bounds: &[[[f32; 3]; 2]]) -> Result<Self> {
        source.check().map_err(bad)?;
        need(bounds.len() == facts.models.len(), "caster bounds belong to these facts")?;
        let rules = pipe.gate.rules(&window.key)?;
        need(rules.len() == source.packet(0).map_err(bad)?.models().len(), "caster rules cover the packet models")?;
        // The rows the loop below draws (the lookups before B1.0 ran for these only).
        let casts = |i: usize| {
            let m = &facts.models[i];
            crate::map_standard::standard_program_draw(m.mesh, facts.alpha_threshold_first) && rules.get(m.mesh - 1).is_some_and(|r| casts_into_slice(0, r.shadow_mask))
        };
        let input = std::sync::Arc::new(CasterBindInput::from_packet(uploaded, window, source, facts, casts)?);
        Self::bind_input(device, queue, pipe, input, facts, bounds)
    }
    /// parts B1.0: as [`Self::bind_with_bounds`] from a prepared [`CasterBindInput`] (packet
    /// route: [`CasterBindInput::from_packet`]; B1.2: [`CasterBindInput::from_standard`]). The
    /// packet-model coverage of the caster rules is checked by the route.
    pub fn bind_input(device: &wgpu::Device, queue: &wgpu::Queue, pipe: &CasterPipeline, input: std::sync::Arc<CasterBindInput>, facts: &StandardSourceFacts, bounds: &[[[f32; 3]; 2]]) -> Result<Self> {
        Self::bind_masked(device, queue, pipe, input, facts, bounds, SLICE_SHADOW_MASKS[0], None)
    }

    pub fn bind_masked(device: &wgpu::Device, queue: &wgpu::Queue, pipe: &CasterPipeline,
        input: std::sync::Arc<CasterBindInput>, facts: &StandardSourceFacts, bounds: &[[[f32; 3]; 2]], mask: u32,
        deformer_root: Option<&wgpu::Buffer>) -> Result<Self> {
        input.check()?;
        need(bounds.len() == facts.models.len(), "caster bounds belong to these facts")?;
        need(input.draws.len() == facts.models.len(), "caster bind input belongs to these facts")?;
        let window = &input.window;
        let rules = pipe.gate.rules(&window.key)?;
        let roots0 = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("895 caster root0 (object rows) per draw"),
            size: (facts.models.len().max(1) * 1536) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let use_dyn = caster_dyn_bg_on() && deformer_root.is_none() && pipe.dyn_pipelines.is_some();
        let mut staged = Vec::with_capacity(facts.models.len() * 1536);
        let mut draws = vec![];
        let mut gated = 0;
        let static_groups = |i: usize| -> Option<[wgpu::BindGroup; 3]> {
            if use_dyn {
                return None;
            }
            Some(std::array::from_fn(|slot| {
                let mut entries = vec![
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &roots0, offset: (i * 1536) as u64, size: wgpu::BufferSize::new(1536) }) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &pipe.view_cb, offset: slot as u64 * 1536, size: wgpu::BufferSize::new(1536) }) },
                ];
                if let Some(root) = deformer_root {
                    entries.push(wgpu::BindGroupEntry { binding: 2, resource: root.as_entire_binding() });
                }
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("895 caster draw"),
                    layout: &pipe.layouts[0],
                    entries: &entries,
                })
            }))
        };
        // Placements whose model has a shadow proxy, keyed by (source, entity, world bits): the
        // first row of the placement (its root0 slot, mirror selector and roof-fade mesh number) and the proxy.
        let mut proxied: Vec<(usize, std::sync::Arc<ProxyCaster>)> = vec![];
        let mut proxied_keys = std::collections::BTreeSet::new();
        let mut proxied_rows = 0usize;
        for (i, m) in facts.models.iter().enumerate() {
            staged.extend_from_slice(&m.root0);
            let rule = rules.get(m.mesh - 1).ok_or_else(|| bad("caster rule index"))?;
            let world: M4 = std::array::from_fn(|k| f32::from_le_bytes(m.root0[k * 4..k * 4 + 4].try_into().unwrap()));
            need(world.iter().zip(&rule.world).all(|(a, b)| (a - b).abs() <= 1e-2), &format!("packet model {} world = placement {} / {}", m.mesh, rule.source, rule.entity))?;
            need(m.mirrored == crate::map_standard::mirror_selector(&rule.world), &format!("mirror selector of packet model {} = placement {} / {}", m.mesh, rule.source, rule.entity))?;
            if let Some(proxy) = &rule.proxy {
                // The original shadow passes draw the proxy instead of every LOD mesh of the model (Standard and
                // AlphaThreshold rows alike); the proxy is subject to the placement's shadowMask.
                proxied_rows += 1;
                if mask & rule.shadow_mask == 0 {
                    gated += 1;
                } else if proxied_keys.insert((rule.source.clone(), rule.entity.clone(), rule.world.map(f32::to_bits))) {
                    proxied.push((i, proxy.clone()));
                }
                continue;
            }
            if !crate::map_standard::standard_program_draw(m.mesh, facts.alpha_threshold_first) {
                continue; // parts 2b: AlphaThreshold draw: alpha-tested caster of map_alpha_threshold
            }
            if mask & rule.shadow_mask == 0 {
                gated += 1;
                continue;
            }
            let d = input.draws[i].as_ref().ok_or_else(|| bad("caster bind input row"))?;
            let [lo, hi] = bounds[i];
            let groups = static_groups(i);
            draws.push(CasterDraw {
                vertices: d.vertices.clone(),
                indices: d.indices.clone(),
                count: m.index_count,
                groups,
                root0_offset: (i * 1536) as u32,
                bounds: [lo, hi],
                cull: rule.cull,
                mirrored: m.mirrored,
                mesh: m.mesh,
            });
        }
        let proxy_draws = proxied.iter().map(|(_, p)| p.draws.len()).sum::<usize>();
        for (i, proxy) in &proxied {
            let m = &facts.models[*i];
            let (vb, ib) = proxy.buffers(device, queue);
            let world = d2r_map::caster_bounds::root0_world(&m.root0).map_err(bad)?;
            let [lo, hi] = d2r_map::caster_bounds::raw20_world_aabb(&proxy.vertices, &world).map_err(bad)?;
            for p in &proxy.draws {
                draws.push(CasterDraw {
                    vertices: gpu::BufferRange::external(vb.clone(), 0, proxy.vertices.len() as u64),
                    indices: gpu::BufferRange::external(ib.clone(), p.first as u64 * 4, p.count as u64 * 4),
                    count: p.count,
                    groups: static_groups(*i),
                    root0_offset: (*i * 1536) as u32,
                    bounds: [lo, hi],
                    cull: p.cull,
                    mirrored: m.mirrored,
                    mesh: m.mesh,
                });
            }
        }
        if proxied_rows > 0 && proxy_log(&window.key) {
            eprintln!("1211 shadow proxy casters window {}: {} placements, {} proxy draws replace {} visible rows", window.key, proxied.len(), proxy_draws, proxied_rows);
        }
        queue.write_buffer(&roots0, 0, &staged);
        let dyn_group = if use_dyn && !draws.is_empty() {
            let (_, dyn_layout) = pipe.dyn_pipelines.as_ref().unwrap();
            Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("895 caster window dyn"),
                layout: dyn_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &roots0,
                            offset: 0,
                            size: wgpu::BufferSize::new(1536),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &pipe.view_cb,
                            offset: 0,
                            size: wgpu::BufferSize::new(1536),
                        }),
                    },
                ],
            }))
        } else {
            None
        };
        let chunks = build_chunks(device, pipe, &draws, dyn_group.as_ref());
        let dyn_pipelines = dyn_group.as_ref().and_then(|_| pipe.dyn_pipelines.as_ref().map(|(p, _)| p.clone()));
        let window_bounds = if draws.is_empty() {
            None
        } else {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for d in &draws {
                for k in 0..3 {
                    lo[k] = lo[k].min(d.bounds[0][k]);
                    hi[k] = hi[k].max(d.bounds[1][k]);
                }
            }
            Some([lo, hi])
        };
        Ok(Self { window: window.clone(), input: input.clone(), _roots0: roots0, dyn_group, draws, chunks, pipelines: [pipe.pipeline.clone(), pipe.pipeline_cull_none.clone(), pipe.pipeline_mirrored.clone()], dyn_pipelines, gated, hidden: Default::default(), hidden_hash: 0, window_bounds })
    }
    pub fn window(&self) -> &Window {
        &self.window
    }
    pub fn check(&self) -> Result<()> {
        self.input.check()
    }
    pub fn draw_count(&self) -> usize {
        self.draws.len()
    }
    /// Admitted models left out of slice 0 by the shadowMask gate.
    pub fn gated_count(&self) -> usize {
        self.gated
    }
    /// Draws with cull NONE (`IsDoubleSided`/Hair).
    pub fn cull_none_count(&self) -> usize {
        self.draws.iter().filter(|d| d.variant() == 1).count()
    }
    /// Mirrored draws (FRONT-cull variant, 910).
    pub fn mirrored_count(&self) -> usize {
        self.draws.iter().filter(|d| d.mirrored).count()
    }
    /// Records the draws whose world AABB intersects the light clip volume
    /// (x, y in [-1, 1]; depth in [0, 1]). Returns (recorded, culled). The direct
    /// path expects the cull-back caster pipeline bound; cull-none and mirrored draws switch
    /// and restore it.
    ///
    /// 900: the draws are pre-recorded in spatial chunks (one render bundle per
    /// chunk and view slot, built at bind); a chunk is executed when the union
    /// of its members' AABBs intersects the clip volume (the same conservative
    /// test). Members of an executed chunk whose own AABB lies outside the
    /// volume produce no fragment (depth clip on, viewport clip), and the
    /// depth-only slice result does not depend on draw order (depth test with
    /// writes keeps the nearest value), so the slice is unchanged. Bundles set
    /// the caster pipelines themselves (cull BACK / NONE per draw, as the direct
    /// path); the pass state after the bundles is reset, so the cull-back
    /// pipeline is bound again for any later direct draws. Returns (draws executed, draws culled).
    /// The `ModelFacts::mesh` numbers to leave out. Returns whether it changed.
    pub fn set_hidden(&mut self, hidden: &std::collections::BTreeSet<usize>) -> bool {
        if self.hidden == *hidden {
            return false;
        }
        self.hidden = hidden.clone();
        self.hidden_hash = hash_hidden_meshes(&self.hidden);
        if self.hidden.is_empty() {
            for c in &mut self.chunks {
                c.has_hidden = false;
            }
        } else {
            for c in &mut self.chunks {
                c.has_hidden = c.members.iter().any(|&i| self.hidden.contains(&self.draws[i].mesh));
            }
        }
        true
    }

    /// Deterministic hash of the window's currently hidden roof meshes (0 when none hidden).
    pub fn hidden_hash(&self) -> u64 {
        self.hidden_hash
    }

    /// Collect visible chunk render bundles into `out` so the caller can
    /// batch `pass.execute_bundles` across all bound caster windows once per shadow pass.
    /// Returns `None` when the window uses direct draws (caller falls back to `record`).
    pub fn collect_bundles<'a>(
        &'a self,
        slot: u32,
        clip: &M4,
        out: &mut Vec<&'a wgpu::RenderBundle>,
    ) -> Option<(usize, usize)> {
        let start = out.len();
        let (has_partial, drawn, culled) = self.collect_bundles_partial(slot, clip, out);
        if has_partial {
            out.truncate(start);
            None
        } else {
            Some((drawn, culled))
        }
    }

    /// Collects pre-recorded chunk bundles for all visible unaffected chunks even when some roof
    /// meshes in this window are hidden. Returns `(needs_partial_direct, bundled_draws, culled_draws)`.
    /// When `needs_partial_direct` is true, the caller runs [`Self::record_partial`] after executing bundles.
    pub fn collect_bundles_partial<'a>(
        &'a self,
        slot: u32,
        clip: &M4,
        out: &mut Vec<&'a wgpu::RenderBundle>,
    ) -> (bool, usize, usize) {
        if self.chunks.is_empty() {
            return (!self.draws.is_empty(), 0, 0);
        }
        if caster_bounds_cull_on() {
            if self.draws.is_empty() {
                return (false, 0, 0);
            }
            if let Some(wb) = &self.window_bounds {
                if !box_in_clip(wb, clip) {
                    return (false, 0, self.draws.len());
                }
            }
        }
        let mut bundled = 0usize;
        let mut culled = 0usize;
        let mut has_partial = false;
        let s = slot as usize % 3;
        for c in &self.chunks {
            if !box_in_clip(&c.bounds, clip) {
                culled += c.draws;
            } else if c.has_hidden {
                has_partial = true;
            } else {
                out.push(&c.bundles[s]);
                bundled += c.draws;
            }
        }
        (has_partial, bundled, culled)
    }

    /// Records only the visible non-hidden draws belonging to chunks that contain hidden roof meshes
    /// (or all draws if the window has no spatial chunks). Leaves the static cull-back pipeline bound on exit.
    pub fn record_partial(&self, pass: &mut wgpu::RenderPass<'_>, slot: u32, clip: &M4) -> (usize, usize) {
        if self.chunks.is_empty() {
            return self.record_direct(pass, slot, clip, 0..self.draws.len());
        }
        let mut n = (0, 0);
        let mut bound: (bool, usize) = (false, 0);
        for c in &self.chunks {
            if !c.has_hidden || !box_in_clip(&c.bounds, clip) {
                continue;
            }
            self.record_indices(pass, slot, clip, &c.members, &mut bound, &mut n);
        }
        if bound != (false, 0) {
            pass.set_pipeline(&self.pipelines[0]);
        }
        n
    }

    fn record_direct(&self, pass: &mut wgpu::RenderPass<'_>, slot: u32, clip: &M4, indices: std::ops::Range<usize>) -> (usize, usize) {
        let mut n = (0, 0);
        let mut bound: (bool, usize) = (false, 0);
        for idx in indices {
            self.record_one(pass, slot, clip, idx, &mut bound, &mut n);
        }
        if bound != (false, 0) {
            pass.set_pipeline(&self.pipelines[0]);
        }
        n
    }

    fn record_indices(&self, pass: &mut wgpu::RenderPass<'_>, slot: u32, clip: &M4, indices: &[usize], bound: &mut (bool, usize), n: &mut (usize, usize)) {
        for &idx in indices {
            self.record_one(pass, slot, clip, idx, bound, n);
        }
    }

    fn record_one(&self, pass: &mut wgpu::RenderPass<'_>, slot: u32, clip: &M4, idx: usize, bound: &mut (bool, usize), n: &mut (usize, usize)) {
        let d = &self.draws[idx];
        if self.hidden.contains(&d.mesh) {
            return;
        }
        if !box_in_clip(&d.bounds, clip) {
            n.1 += 1;
            return;
        }
        let want = match (&d.groups, &self.dyn_group, &self.dyn_pipelines) {
            (Some(_), _, _) => (false, d.variant()),
            (None, Some(_), Some(_)) => (true, d.variant()),
            _ => return,
        };
        if want != *bound {
            *bound = want;
            match (bound.0, &self.dyn_pipelines) {
                (true, Some(dp)) => pass.set_pipeline(&dp[bound.1]),
                _ => pass.set_pipeline(&self.pipelines[bound.1]),
            }
        }
        if let Some(ref gs) = d.groups {
            pass.set_bind_group(0, &gs[slot as usize], &[]);
        } else if let Some(ref dg) = self.dyn_group {
            pass.set_bind_group(0, dg, &[d.root0_offset, (slot % 3) * 1536]);
        }
        pass.set_vertex_buffer(0, d.vertices.slice(..));
        pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..d.count, 0, 0..1);
        n.0 += 1;
    }

    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, slot: u32, clip: &M4) -> (usize, usize) {
        if caster_bounds_cull_on() {
            if self.draws.is_empty() {
                return (0, 0);
            }
            if let Some(wb) = &self.window_bounds {
                if !box_in_clip(wb, clip) {
                    return (0, self.draws.len());
                }
            }
        }
        if !self.chunks.is_empty() {
            let mut n = (0, 0);
            let mut has_partial = false;
            if caster_bounds_cull_on() && self.chunks.len() <= 64 {
                let mut arr: [Option<&wgpu::RenderBundle>; 64] = [None; 64];
                let mut len = 0usize;
                for c in &self.chunks {
                    if !box_in_clip(&c.bounds, clip) {
                        n.1 += c.draws;
                    } else if c.has_hidden {
                        has_partial = true;
                    } else {
                        arr[len] = Some(&c.bundles[slot as usize % 3]);
                        len += 1;
                        n.0 += c.draws;
                    }
                }
                if len > 0 {
                    pass.execute_bundles(arr[..len].iter().map(|b| b.unwrap()));
                    pass.set_pipeline(&self.pipelines[0]);
                }
            } else {
                let mut list = Vec::with_capacity(self.chunks.len());
                for c in &self.chunks {
                    if !box_in_clip(&c.bounds, clip) {
                        n.1 += c.draws;
                    } else if c.has_hidden {
                        has_partial = true;
                    } else {
                        list.push(&c.bundles[slot as usize % 3]);
                        n.0 += c.draws;
                    }
                }
                if !list.is_empty() {
                    pass.execute_bundles(list);
                    pass.set_pipeline(&self.pipelines[0]);
                }
            }
            if has_partial {
                let (p0, p1) = self.record_partial(pass, slot, clip);
                n.0 += p0;
                n.1 += p1;
            }
            return n;
        }
        self.record_direct(pass, slot, clip, 0..self.draws.len())
    }
}
/// Break `CasterWindow` chunks at 48-unit spatial cell boundaries
/// (no chunk spans two 48u cells -> tighter light-frustum AABBs with zero extra encoders or
/// `LoadOp::Load` passes). Off: `D2R_CASTER_CELL_CHUNKS=0`.
pub const CASTER_CELL_CHUNKS_ENV: &str = "D2R_CASTER_CELL_CHUNKS";

pub fn caster_cell_chunks_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| caster_cell_chunks_for(std::env::var(CASTER_CELL_CHUNKS_ENV).ok().as_deref()))
}

fn caster_cell_chunks_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn partition_caster_cells(order: &[usize], cell_of: impl Fn(usize) -> (i64, i64), cell_bounded: bool) -> Vec<&[usize]> {
    if !cell_bounded {
        return order.chunks(CASTER_CHUNK).collect();
    }
    let mut groups: Vec<&[usize]> = Vec::new();
    let mut start = 0usize;
    while start < order.len() {
        let c0 = cell_of(order[start]);
        let mut end = start + 1;
        while end < order.len() && end - start < CASTER_CHUNK && cell_of(order[end]) == c0 {
            end += 1;
        }
        groups.push(&order[start..end]);
        start = end;
    }
    groups
}

/// 900: spatial chunks of [`CASTER_CHUNK`] draws (sorted by 48-unit world
/// cell, then source order) with one render bundle per view slot.
fn build_chunks(device: &wgpu::Device, pipe: &CasterPipeline, draws: &[CasterDraw], dyn_group: Option<&wgpu::BindGroup>) -> Vec<CasterChunk> {
    let cell = |d: &CasterDraw| {
        let c = |k: usize| ((d.bounds[0][k] + d.bounds[1][k]) * 0.5 / 48.).floor() as i64;
        (c(0), c(2))
    };
    let mut order: Vec<usize> = (0..draws.len()).collect();
    order.sort_by_key(|i| (cell(&draws[*i]), *i));
    let groups = partition_caster_cells(&order, |i| cell(&draws[i]), caster_cell_chunks_on());
    let dyn_pipes = dyn_group.and_then(|_| pipe.dyn_pipelines.as_ref().map(|(p, _)| p));
    groups
        .into_iter()
        .map(|members| {
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for i in members {
                for k in 0..3 {
                    lo[k] = lo[k].min(draws[*i].bounds[0][k]);
                    hi[k] = hi[k].max(draws[*i].bounds[1][k]);
                }
            }
            // Depth-only shadow casters are order-independent: when using the dynamic group,
            // sort within each cell chunk by (variant, vb, ib) so set_pipeline / VB / IB are deduplicated.
            let sorted_members: Vec<usize> = if dyn_pipes.is_some() {
                let mut m = members.to_vec();
                m.sort_by_key(|&i| {
                    let d = &draws[i];
                    (
                        d.variant(),
                        caster_buf_key(d.vertices.buffer()),
                        d.vertices.offset(),
                        d.vertices.size(),
                        caster_buf_key(d.indices.buffer()),
                        d.indices.offset(),
                        d.indices.size(),
                        i,
                    )
                });
                m
            } else {
                members.to_vec()
            };
            let bundles = std::array::from_fn(|slot| {
                let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
                    label: Some("900 shadow caster chunk (bundle)"),
                    color_formats: &[],
                    depth_stencil: Some(wgpu::RenderBundleDepthStencil { format: SHADOW_FORMAT, depth_read_only: false, stencil_read_only: true }),
                    sample_count: 1,
                    multiview: None,
                });
                let pipelines = match dyn_pipes {
                    Some(dp) => [&dp[0], &dp[1], &dp[2]],
                    None => [&pipe.pipeline, &pipe.pipeline_cull_none, &pipe.pipeline_mirrored],
                };
                let mut variant = 0;
                e.set_pipeline(pipelines[0]);
                let mut last_vb: Option<(&wgpu::Buffer, u64, u64)> = None;
                let mut last_ib: Option<(&wgpu::Buffer, u64, u64)> = None;
                let view_off = (slot as u32) * 1536;
                for &i in &sorted_members {
                    let d = &draws[i];
                    if d.variant() != variant {
                        variant = d.variant();
                        e.set_pipeline(pipelines[variant]);
                    }
                    if let (Some(dg), true) = (dyn_group, dyn_pipes.is_some()) {
                        e.set_bind_group(0, dg, &[d.root0_offset, view_off]);
                        let vb = (d.vertices.buffer(), d.vertices.offset(), d.vertices.size());
                        if last_vb != Some(vb) {
                            e.set_vertex_buffer(0, d.vertices.slice(..));
                            last_vb = Some(vb);
                        }
                        let ib = (d.indices.buffer(), d.indices.offset(), d.indices.size());
                        if last_ib != Some(ib) {
                            e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                            last_ib = Some(ib);
                        }
                    } else {
                        e.set_bind_group(0, &d.groups.as_ref().expect("static caster groups")[slot], &[]);
                        e.set_vertex_buffer(0, d.vertices.slice(..));
                        e.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                    }
                    e.draw_indexed(0..d.count, 0, 0..1);
                }
                e.finish(&wgpu::RenderBundleDescriptor { label: Some("900 shadow caster chunk (bundle)") })
            });
            CasterChunk { bounds: [lo, hi], draws: sorted_members.len(), members: sorted_members, has_hidden: false, bundles }
        })
        .collect()
}
pub use crate::map_viewer::box_in_clip;

/// Exact copy of the 878 terrain bind group layout entries (TerrainPipeline::new;
/// proposed 878 hook: expose them). Groups built from equal entries are compatible,
/// so the 878 window bind groups bind unchanged.
pub fn terrain_layout_entries() -> Vec<Vec<wgpu::BindGroupLayoutEntry>> {
    use crate::map_terrain::PIXEL_BINDINGS;
    let buf = |binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BufferBindingType, size: u64, dynamic: bool| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: dynamic, min_binding_size: wgpu::BufferSize::new(size) },
        count: None,
    };
    let (vs, fs) = (wgpu::ShaderStages::VERTEX, wgpu::ShaderStages::FRAGMENT);
    let uni = wgpu::BufferBindingType::Uniform;
    let sto = wgpu::BufferBindingType::Storage { read_only: true };
    let mut g1 = vec![];
    for b in PIXEL_BINDINGS {
        g1.push(match b {
            0..14 => buf(b, fs, uni, 1536, true),
            36 => buf(b, fs, sto, 4, false),
            37 => buf(b, fs, sto, 1024, false),
            40 => buf(b, fs, sto, 160, false),
            128 | 129 => wgpu::BindGroupLayoutEntry { binding: b, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            _ => wgpu::BindGroupLayoutEntry {
                binding: b,
                visibility: fs,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: if b == 66 { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 },
                    multisampled: false,
                },
                count: None,
            },
        });
    }
    vec![
        vec![buf(0, vs, uni, 1536, true), buf(3, vs, uni, 1536, true)],
        g1,
        vec![buf(0, vs, sto, 4, false), buf(1, vs, sto, 4, false), buf(2, vs, sto, 4, false), buf(3, vs, uni, 32, false)],
    ]
}

/// Terrain receiver pipeline: 878 layouts g0..g2 re-created with identical
/// entries + group 3 (t39 depth array, s3, s6 comparison).
pub struct TerrainShadowPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub shadow_group: wgpu::BindGroup,
}
impl TerrainShadowPipeline {
    pub fn new(device: &wgpu::Device, terrain: &TerrainPrograms, shadow: &TerrainShadowProgram, targets: &ShadowTargets) -> Result<Self> {
        Self::new_order(device, terrain, shadow, targets, false)
    }
    /// `last` = colour pass of the original main-opaque order
    /// (EQUAL, no write); the depth comes from the 878 depth-only prepass.
    pub fn new_order(device: &wgpu::Device, terrain: &TerrainPrograms, shadow: &TerrainShadowProgram, targets: &ShadowTargets, last: bool) -> Result<Self> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vertex = terrain.vertex_shader(device, last)?;
        let fragment = crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some("895 original Terrain PS, t39 physical"), source: wgpu::ShaderSource::Wgsl(shadow.pixel_wgsl.as_str().into()) });
        let mut entries = terrain_layout_entries();
        let fs = wgpu::ShaderStages::FRAGMENT;
        entries.push(vec![
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: fs,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false },
                count: None,
            },
            wgpu::BindGroupLayoutEntry { binding: 1, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering), count: None },
            wgpu::BindGroupLayoutEntry { binding: 2, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison), count: None },
        ]);
        let layouts: Vec<wgpu::BindGroupLayout> = entries.iter().map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("878 Terrain exact group"), entries: e })).collect();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("895 Terrain receiver layout"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2]), Some(&layouts[3])],
            immediate_size: 0,
        });
        let [o0, o1] = crate::formats::opaque_formats();
        let target = |format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("895 Original Terrain PS with directional shadows"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &vertex, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Cw, cull_mode: None, ..Default::default() },
            // EQUAL without a write when the terrain colour is drawn
            // after the model colour (depth from the 878 depth-only prepass); else atorder state
            depth_stencil: Some(crate::map_terrain::terrain_colour_depth_state_for_format(crate::scene_marks::scene_depth_format(device), last)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &fragment, entry_point: Some("main"), compilation_options: Default::default(), targets: &[target(o0), target(o1)] }),
            multiview_mask: None,
            cache: None,
        });
        let shadow_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("895 t39/s3/s6"),
            layout: &layouts[3],
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&targets.array_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&targets.s3) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&targets.s6) },
            ],
        });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("terrain receiver pipeline validation: {e}")));
        }
        Ok(Self { pipeline, shadow_group })
    }
}

/// Per-frame bank staging helper: current terrain bank (environment-fed) +
/// receiver rows, into the 878 ring.
pub fn stage_terrain(bank: Vec<u8>, rows: Option<&ReceiverRows>, ring: &mut BankRing) -> Result<u32> {
    let mut bank = bank;
    if let Some(r) = rows {
        r.patch_terrain_bank(&mut bank)?;
    }
    ring.stage(&bank)
}

#[cfg(test)]
#[path = "map_shadows_tests.rs"]
mod tests;

#[test]
#[ignore = "compares installed model material bindings; CPU only"]
fn orbit_summary_matches_source_materials() {
    let game = d2r_assets::gamefiles::require();
    let gate = CasterGate { orbit_models: Some(Default::default()), ..Default::default() };
    let root = Path::new(".");
    let mut stats = GeneratedCasterStats::default();
    let mut compared = 0;
    for source in [
        "data/hd/env/model/act4/diab/act4_diab_cathedral/pentagram01_lod0.model",
        "data/hd/env/model/act4/diab/act4_diab_stairs/stairs_main01_lod0.model",
        "data/hd/objects/env_manmade/diablo_seal_1/model/torso_lod0.model",
        "data/hd/objects/braziers/hell_brazier_1/model/torso_lod0.model",
        "data/hd/env/model/act1/outdoors/act1_outdoors_stonewalls_staged/r_wall02_ivy01_lod0.model",
    ] {
        let bytes = game.read(source).unwrap();
        let summary = ModelCullSummary::read(root, source, &bytes).unwrap();
        assert!(!summary.parts.is_empty());
        for (part, sides) in &summary.parts {
            for binding in std::iter::once(None).chain((0..=sides.len()).map(Some)) {
                let expected = mesh_binding_cull(&bytes, part, binding).map_err(|e| e.to_string());
                let actual = gate.cull_for(root, source, part, binding, &mut stats).map_err(|e| e.to_string());
                assert_eq!(actual, expected, "{source} {part} {binding:?}");
                compared += 1;
            }
        }
        let expected = mesh_binding_cull(&bytes, "missing", None).unwrap_err().to_string();
        assert_eq!(gate.cull_for(root, source, "missing", None, &mut stats).unwrap_err().to_string(), expected);
        let (part, _) = summary.parts.iter().find(|(_, sides)| !sides.is_empty()).unwrap();
        gate.orbit_models.as_ref().unwrap().lock().unwrap().models.clear();
        let bytes_read = stats.read_bytes;
        let expected = mesh_binding_cull(&bytes, part, Some(0)).unwrap();
        assert_eq!(gate.cull_for(root, source, part, Some(0), &mut stats).unwrap(), expected);
        assert_eq!(stats.read_bytes, bytes_read, "resolved part reread after summary eviction");
        assert_eq!(gate.cull_for(Path::new("other root"), source, part, Some(0), &mut stats).unwrap(), expected);
        assert!(stats.read_bytes > bytes_read, "different root reused a previous part");
    }
    println!("orbit caster parity: {compared} installed per-part/material outcomes");
}

/// The Act I cottage and Lut Gholein tavern models yield proxy caster
/// geometry (raw20 rows, in-range indices, finite bounds), their floors none, and generated caster rules of such a
/// model carry the proxy (one shared instance per source).
#[test]
fn installed_shadow_proxy_casters() {
    let game = d2r_assets::gamefiles::require();
    let mut tavern: Vec<String> = game.paths().filter(|p| p.contains("act2_town_building_tavern/") && (p.ends_with("/level01_lod0.model") || p.ends_with("/level02_lod0.model"))).map(str::to_string).collect();
    tavern.sort();
    println!("1211 tavern candidates {tavern:?}");
    let cottage = "data/hd/env/model/act1/outdoors/act1_outdoors_cottages/cottage01_lod0.model";
    let floor = "data/hd/env/model/act1/outdoors/act1_outdoors_cottages/cottage01_floor_lod0.model";
    for suffix in ["/level01_lod0.model", "/level02_lod0.model"] {
        assert!(tavern.iter().any(|path| path.ends_with(suffix)), "missing tavern {suffix}");
    }
    for source in std::iter::once(cottage.to_owned()).chain(tavern.iter().cloned()) {
        let bytes = game.read(&source).unwrap();
        let p = ProxyCaster::from_model(&source, &bytes).unwrap().unwrap_or_else(|| panic!("{source}: missing roof proxy"));
        let rows = p.vertices.len() / d2r_map::caster_bounds::RAW20_STRIDE;
        assert_eq!(p.vertices.len() % d2r_map::caster_bounds::RAW20_STRIDE, 0);
        assert!(p.indices.iter().all(|&i| (i as usize) < rows), "{source}: proxy index outside its rows");
        assert!(p.draws.iter().all(|d| d.count % 3 == 0 && (d.first + d.count) as usize <= p.indices.len()));
        let identity: [f32; 16] = std::array::from_fn(|k| if k % 5 == 0 { 1. } else { 0. });
        let b = d2r_map::caster_bounds::raw20_world_aabb(&p.vertices, &identity).unwrap();
        println!("1211 {source}: proxy meshes {:?} rows {rows} triangles {} draws {:?} local bounds {b:?}", p.meshes, p.indices.len() / 3, p.draws);
    }
    assert!(ProxyCaster::from_model(floor, &game.read(floor).unwrap()).unwrap().is_none(), "floors have no proxy");
    if shadow_proxy_on() {
        let gate = CasterGate::default();
        let draws = serde_json::json!([
            {"source": cottage, "entity": "e1", "part": "polySurfaceShape6397", "mesh": 0, "material": 0, "shadowMask": 1, "world": [[1.,0.,0.,0.],[0.,1.,0.,0.],[0.,0.,1.,0.],[0.,0.,0.,1.]]},
            {"source": cottage, "entity": "e2", "part": "polySurfaceShape6397", "mesh": 0, "material": 0, "shadowMask": 1, "world": [[1.,0.,0.,0.],[0.,1.,0.,0.],[0.,0.,1.,0.],[5.,0.,0.,1.]]},
            {"source": floor, "entity": "e1", "part": "polySurface6394Shape", "mesh": 0, "material": 0, "shadowMask": 1, "world": [[1.,0.,0.,0.],[0.,1.,0.,0.],[0.,0.,1.,0.],[0.,0.,0.,1.]]},
        ]);
        gate.add_generated(Path::new("."), "w1211", &draws).unwrap();
        let rules = gate.rules("w1211").unwrap();
        let (a, b) = (rules[0].proxy.clone().unwrap(), rules[1].proxy.clone().unwrap());
        assert!(std::sync::Arc::ptr_eq(&a, &b), "one proxy instance shared by every placement");
        assert!(rules[2].proxy.is_none());
    }
}

#[test]
fn caster_cell_chunks_gate_and_partition() {
    assert!(caster_cell_chunks_for(None));
    assert!(caster_cell_chunks_for(Some("1")));
    assert!(!caster_cell_chunks_for(Some("0")));
    assert!(!caster_cell_chunks_for(Some(" 0 ")));

    let order: Vec<usize> = (0..40).collect();
    let cell_of = |i: usize| if i < 5 { (0, 0) } else { (1, 0) };
    let legacy = partition_caster_cells(&order, cell_of, false);
    assert_eq!(legacy.len(), 2);
    assert_eq!(legacy[0].len(), 32); // merges cell (0,0) and (1,0)
    let bounded = partition_caster_cells(&order, cell_of, true);
    assert_eq!(bounded.len(), 3); // [0..5], [5..37], [37..40]
    assert_eq!(bounded[0], &order[0..5]);
    assert_eq!(bounded[1], &order[5..37]);
    assert_eq!(bounded[2], &order[37..40]);
    for g in &bounded {
        let c0 = cell_of(g[0]);
        assert!(g.iter().all(|&i| cell_of(i) == c0));
    }
}

#[test]
fn caster_dyn_bg_gate_and_offset_alignment() {
    assert!(caster_dyn_bg_for(None));
    assert!(caster_dyn_bg_for(Some("1")));
    assert!(!caster_dyn_bg_for(Some("0")));
    assert!(!caster_dyn_bg_for(Some(" 0 ")));
    // Dynamic uniform offsets must satisfy WebGPU/DX12 256-byte alignment for both roots0 (i * 1536) and view_cb (slot * 1536).
    for i in 0u32..8 {
        assert_eq!((i * 1536) % 256, 0);
    }
}

#[test]
fn oriented_aabb_cache_reuses_entries_and_matches_direct_decode() {
    let mut verts = Vec::with_capacity(d2r_map::caster_bounds::RAW20_STRIDE * 256);
    for i in 0i16..256 {
        let mut row = [0u8; d2r_map::caster_bounds::RAW20_STRIDE];
        row[0..2].copy_from_slice(&(i.wrapping_mul(97)).to_le_bytes());
        row[2..4].copy_from_slice(&(i.wrapping_mul(-53)).to_le_bytes());
        row[4..6].copy_from_slice(&(i.wrapping_mul(31)).to_le_bytes());
        row[6..8].copy_from_slice(&(4096i16).to_le_bytes());
        verts.extend_from_slice(&row);
    }
    let decoded = d2r_map::caster_bounds::decode_raw20_positions(&verts).unwrap();
    let base_world: [f32; 16] = [
        0., 0., 1., 0.,
        0., 1., 0., 0.,
        -1., 0., 0., 0.,
        0., 0., 0., 1.,
    ];
    let (linear, bits, _) = d2r_map::caster_bounds::split_world_linear(&base_world);
    let oriented = d2r_map::caster_bounds::linear3x3_aabb(&decoded, &linear).unwrap();
    let vert_id = [0xA5u8; 32];
    {
        let mut cache = oriented_aabb_cache().write().unwrap_or_else(|e| e.into_inner());
        cache.insert((vert_id, bits), oriented);
    }
    for n in 0..32 {
        let mut world = base_world;
        world[12] = n as f32 * 12.5 - 200.0;
        world[13] = (n % 5) as f32 * 1.25;
        world[14] = n as f32 * -7.75 + 50.0;
        let cached = {
            let cache = oriented_aabb_cache().read().unwrap_or_else(|e| e.into_inner());
            let b = *cache.get(&(vert_id, bits)).expect("cached oriented AABB");
            d2r_map::caster_bounds::translate_aabb(b, [world[12], world[13], world[14]]).unwrap()
        };
        let direct = d2r_map::caster_bounds::raw20_world_aabb(&verts, &world).unwrap();
        assert_eq!(cached, direct);
    }
}

#[test]
fn shadow_cache_and_texel_snap_env_gates() {
    assert!(!shadow_cache_for(None));
    assert!(!shadow_cache_for(Some("")));
    assert!(!shadow_cache_for(Some("0")));
    assert!(!shadow_cache_for(Some(" 0 ")));
    assert!(!shadow_cache_for(Some("false")));
    assert!(shadow_cache_for(Some("1")));
    assert!(shadow_cache_for(Some(" 1 ")));
    assert!(shadow_cache_for(Some("true")));
    assert!(shadow_cache_for(Some("TRUE")));
    assert!(shadow_cache_for(Some("on")));
    assert!(shadow_cache_for(Some("yes")));
    assert!(shadow_texel_snap_for(None));
    assert!(shadow_texel_snap_for(Some("1")));
    assert!(!shadow_texel_snap_for(Some("0")));
    assert!(!shadow_texel_snap_for(Some(" 0 ")));
}

#[test]
fn shadow_frustum_unjittered_and_texel_snapped_stability() {
    // Gameplay-like camera looking downward at focus with reverse-Z infinite perspective projection.
    let focus = [120.0f32, 0.0, -80.0];
    let cam_offset = [0.0f32, 42.0, 48.0];
    let make_view = |f: [f32; 3]| -> M4 {
        let eye = [f[0] + cam_offset[0], f[1] + cam_offset[1], f[2] + cam_offset[2]];
        let dir = norm(sub(f, eye));
        look_to_rh(eye, dir)
    };
    let aspect = 16.0f32 / 9.0;
    let fy = 1.0f32 / (20.0f32.to_radians() * 0.5).tan();
    let fx = fy / aspect;
    let near = 10.0f32;
    let unjittered_proj: M4 = [
        fx, 0., 0., 0.,
        0., fy, 0., 0.,
        0., 0., 0., -1.,
        0., 0., near, 0.,
    ];
    let mut jittered_proj = unjittered_proj;
    // Simulate SMAA T2x ±0.25 px subpixel jitter in clip space.
    jittered_proj[8] += 0.25 * 2.0 / 1920.0;
    jittered_proj[9] -= 0.25 * 2.0 / 1080.0;

    let light_fwd = key_slice_forward([-0.43426096, -0.7372773, 0.51753217], DEFAULT_SHADOW_PITCH);
    let view0 = make_view(focus);

    // Unjittered fit stays bit-identical across frames, while jittered projection perturbs the un-snapped clip.
    let raw_unjit = fit_slice_opt(light_fwd, focus, &view0, &unjittered_proj, DIRECTIONAL_RESOLUTION, true).unwrap().unwrap();
    let raw_jit = fit_slice_opt(light_fwd, focus, &view0, &jittered_proj, DIRECTIONAL_RESOLUTION, true).unwrap().unwrap();
    assert_ne!(raw_unjit.clip.map(canonical_f32_bits), raw_jit.clip.map(canonical_f32_bits));

    let snap0 = fit_slice_snapped_opt(light_fwd, focus, &view0, &unjittered_proj, DIRECTIONAL_RESOLUTION, true).unwrap().unwrap();
    let snap0_again = fit_slice_snapped_opt(light_fwd, focus, &view0, &unjittered_proj, DIRECTIONAL_RESOLUTION, true).unwrap().unwrap();
    assert_eq!(snap0.clip.map(canonical_f32_bits), snap0_again.clip.map(canonical_f32_bits));

    // Pan the camera smoothly and verify a fixed world anchor stays locked to the shadow texel grid (no swimming).
    let anchor = [focus[0] + 3.5, 0.0, focus[2] - 2.25];
    let texel_uv = |s: &SliceView| -> [f64; 2] {
        let t = transform(anchor, &s.texture);
        [f64::from(t[0]) * f64::from(DIRECTIONAL_RESOLUTION), f64::from(t[1]) * f64::from(DIRECTIONAL_RESOLUTION)]
    };
    let uv0 = texel_uv(&snap0);
    for step in 1..=8 {
        let f_pan = [focus[0] + step as f32 * 0.37, focus[1], focus[2] - step as f32 * 0.29];
        let v_pan = make_view(f_pan);
        let snap_pan = fit_slice_snapped_opt(light_fwd, f_pan, &v_pan, &unjittered_proj, DIRECTIONAL_RESOLUTION, true).unwrap().unwrap();
        let uvp = texel_uv(&snap_pan);
        let du = uvp[0] - uv0[0];
        let dv = uvp[1] - uv0[1];
        assert!((du - du.round()).abs() < 1e-2, "step {step}: shadow texel U swam by non-integer {du}");
        assert!((dv - dv.round()).abs() < 1e-2, "step {step}: shadow texel V swam by non-integer {dv}");
        // Focus point must remain strictly inside the snapped shadow frustum.
        let c = transform(f_pan, &snap_pan.clip);
        assert!(c[0] >= -1.0 && c[0] <= 1.0 && c[1] >= -1.0 && c[1] <= 1.0 && c[2] >= 0.0 && c[2] <= 1.0);
    }
}

#[test]
fn static_slice0_key_invalidation_and_cache_state_machine() {
    let mut clip_a = [0.0f32; 16];
    clip_a[0] = 1.0;
    clip_a[5] = -0.0;
    let mut clip_a_pos_zero = clip_a;
    clip_a_pos_zero[5] = 0.0;
    let mut clip_b = clip_a;
    clip_b[12] = 0.25;

    let k1 = StaticSlice0Key::new(&clip_a, 10, 0);
    let k1_same = StaticSlice0Key::new(&clip_a_pos_zero, 10, 0);
    assert_eq!(k1, k1_same, "-0.0 and +0.0 canonicalize identically");
    assert_ne!(k1, StaticSlice0Key::new(&clip_b, 10, 0), "clip change invalidates key");
    assert_ne!(k1, StaticSlice0Key::new(&clip_a, 11, 0), "caster generation change invalidates key");
    assert_ne!(k1, StaticSlice0Key::new(&clip_a, 10, 99), "hidden roof hash change invalidates key");

    let mut s0 = Slice0CacheState::default();
    // Static-only flow: first frame draws static directly, second frame skips completely.
    assert_eq!(s0.plan(true, k1.clone(), false), Slice0Action::RenderStaticDirect);
    assert_eq!(s0.plan(true, k1.clone(), false), Slice0Action::SkipAll);
    // Dynamic caster appears while slice0 already has clean static: back up live slice0 without re-rendering static.
    assert_eq!(s0.plan(true, k1.clone(), true), Slice0Action::BackupLiveAndDynamic);
    assert_eq!(s0.plan(true, k1.clone(), true), Slice0Action::CopyStaticAndDynamic);
    // Dynamic caster disappears: restore clean static once, then skip completely on subsequent frames.
    assert_eq!(s0.plan(true, k1.clone(), false), Slice0Action::RestoreStaticOnly);
    assert_eq!(s0.plan(true, k1.clone(), false), Slice0Action::SkipAll);

    // Cold dynamic motion promotes static backup on the second consecutive matching frame.
    let k2 = StaticSlice0Key::new(&clip_b, 10, 0);
    assert_eq!(s0.plan(true, k2.clone(), true), Slice0Action::RenderAllDirect);
    assert_eq!(s0.plan(true, k2.clone(), true), Slice0Action::PromoteStaticAndDynamic);
    assert_eq!(s0.plan(true, k2.clone(), true), Slice0Action::CopyStaticAndDynamic);

    // Kill switch off always renders direct and clears cached state.
    assert_eq!(s0.plan(false, k2.clone(), true), Slice0Action::RenderAllDirect);
    assert_eq!(s0.plan(true, k2, false), Slice0Action::RenderStaticDirect);

    // Slice 1 empty skip state machine.
    let mut s1 = Slice1CacheState::default();
    assert_eq!(s1.plan(true, false), Slice1Action::ClearOnly);
    assert_eq!(s1.plan(true, false), Slice1Action::SkipClean);
    assert_eq!(s1.plan(true, true), Slice1Action::ClearAndDraw);
    s1.record_draws(3);
    assert_eq!(s1.plan(true, false), Slice1Action::ClearOnly);
    assert_eq!(s1.plan(true, false), Slice1Action::SkipClean);
    assert_eq!(s1.plan(true, true), Slice1Action::ClearAndDraw);
    s1.record_draws(0);
    assert_eq!(s1.plan(true, false), Slice1Action::SkipClean);
    assert_eq!(s1.plan(false, false), Slice1Action::ClearOnly);
}

#[test]
fn per_chunk_hidden_roof_preserves_unaffected_chunks() {
    let draw_meshes = [10, 11, 12, 20, 21, 30];
    let c0: &[usize] = &[0, 1];
    let c1: &[usize] = &[2, 3];
    let c2: &[usize] = &[4, 5];
    let chunks = [c0, c1, c2];

    let empty = std::collections::BTreeSet::new();
    assert_eq!(chunk_hidden_flags(&chunks, &draw_meshes, &empty), vec![false, false, false]);
    assert_eq!(hash_hidden_meshes(&empty), 0);

    let roof_hidden = std::collections::BTreeSet::from([20]);
    assert_eq!(chunk_hidden_flags(&chunks, &draw_meshes, &roof_hidden), vec![false, true, false]);
    let h1 = hash_hidden_meshes(&roof_hidden);
    assert_ne!(h1, 0);

    let roof_hidden_more = std::collections::BTreeSet::from([20, 30]);
    assert_eq!(chunk_hidden_flags(&chunks, &draw_meshes, &roof_hidden_more), vec![false, true, true]);
    assert_ne!(h1, hash_hidden_meshes(&roof_hidden_more));
}
