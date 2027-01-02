//! The roofs (and other FadeTarget parts) of a house fade out while
//! the focus is inside its visual box, and come back when it leaves.
//!
//! # Fade targets and pass selection
//!
//! - HD presets: the roof entity carries `FadeTargetComponent.targetId`; the house's visual box
//!   (`VisualDataBoxDefinitionComponent`) carries the same targetId and the interior profile.
//! - The box writer (STATIC): target 0 while an INSIDE box has the entity's targetId, else 1; linear 0.5 s ramp
//!   from the current value; settle ramp after arriving at 1 ([`crate::map_roof_fade::FadeRecord`], CPU
//!   tests against the reference vectors).
//! - The item builder's pass rewrite (STATIC, [`crate::map_roof_fade::pass_mask`]): a Standard part whose
//!   instance fade is below 1 loses its opaque colour pass, its depth prepass and pass 2, and joins the layer depth,
//!   the weighted colour and the ghost depth dither passes. Without keep-shadow its shadow passes go too.
//!
//! # Port
//!
//! - The producer tags each bank draw of a fading entity with `fadeTarget` / `ghostShadows` (window provenance,
//!   `bankDraws`).
//! - One record per fading entity per window (`(window, entity, world)` in the provenance), stepped once per frame
//!   from the environment's INSIDE boxes (`MapEnvironment::inside_target_ids`).
//! - While an entity's instance fade is below 1 its draws leave the opaque colour and the depth prepass
//!   ([`crate::map_standard::StandardWindow::set_hidden`]), and the alpha-tested ones (thatch) their prepass
//!   and colour passes ([`crate::map_alpha_threshold::AlphaThresholdWindow::set_hidden`]). Their
//!   directional shadow casters follow the original caster selection ([`directional_caster`]): a
//!   FadeTarget part keeps a whole key-light caster through the fade; only a regular-query part without keep-shadow
//!   leaves the casters ([`crate::map_shadows::CasterWindow::set_hidden`]).
//!
//! - Directional shadow casters (STATIC) come from two entity queries.
//!   The regular query excludes every entity with a `FadeTargetComponent`. The special query
//!   requires it and issues only the key-light state (S0, slice 0) at opacity 1.0, from the shadow proxy. So roofs
//!   and other FadeTarget parts cast a whole slice-0 shadow while faded, whatever their `ghostShadows`; they never
//!   draw the dithered second state (S270).
//!
//! - roof-ghost: while the fade is below 1 the Standard parts draw the original fade rows
//!   ([`crate::map_standard::GhostRows`]): the layer depth, the weighted colour (`ps_models_p` with
//!   ALPHA_BLEND = 1, CB2[19].z = the fade) resolved by the original transparent resolve, and the ghost depth dither
//!   into the ASSAO linear depth. After the fade-in the parts are opaque with CB2[21].z = the settle ramp (AO
//!   weight). Windows without the rows (Vulkan passthrough, a refused translation) keep the constant-alpha stand-in
//!   (`D2R_ROOF_GHOST=0` forces it, the A/B switch).
//!
//! # UNRESOLVED
//!
//! - The consumer of the dithered linear depth (ASSAO extra list node 17) beyond the host ASSAO.
//! - One sort-word group per fading entity (HYPOTHESIS).
//! - The alpha-tested parts (thatch) have no fade rows: hidden while fading.
//! - keep-shadow = `ghostShadows` is a HYPOTHESIS. It matters only for regular-query parts (no FadeTarget) that
//!   fade below 1 without a wall-transparency fade; none is known in the installed presets.
//!
//! Off: `D2R_ROOF_FADE=0`.
use crate::map_alpha_threshold::AlphaThresholdWindow;
use crate::map_roof_fade::FadeSet;
use crate::map_shadows::CasterWindow;
use crate::map_standard::StandardWindow;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub fn on() -> bool {
    std::env::var("D2R_ROOF_FADE").map_or(true, |v| v.trim() != "0")
}

/// Fading roofs and walls take their shadow casters from the original selection ([`directional_caster`]).
/// `D2R_ROOF_KEEP_SHADOW=0` is a NON-ORIGINAL DIAGNOSTIC: the earlier rule (casters leave unless
/// `ghostShadows`), kept for A/B frames only.
pub fn keep_shadow_on() -> bool {
    std::env::var("D2R_ROOF_KEEP_SHADOW").map_or(true, |v| v.trim() != "0")
}

/// Render faded `WallTransparencyComponent` front hut
/// walls semi-transparent (alpha floor 0.35) and fading roofs at their ramp alpha using the original Standard
/// shaders with constant-alpha blending, rather than disappearing completely. Off: `D2R_WALL_TRANSPARENT_PASS=0`.
pub fn wall_transparent_pass_on() -> bool {
    std::env::var("D2R_WALL_TRANSPARENT_PASS").map_or(true, |v| v.trim() != "0")
}

/// Retail-matched minimum alpha for faded `WallTransparencyComponent` front hut walls while inside.
pub const WALL_TRANSPARENT_ALPHA: f32 = 0.35;
/// Retail-matched minimum alpha for standalone `WallTransparencyComponent` walls without a `VisualDataBox`
/// (e.g. Act I burning hut `cott7.json` `cottage07_front_01`, where the front stone
/// walls fade almost completely clear so the wooden beams and hero stay crisp).
pub const STANDALONE_WALL_ALPHA: f32 = 0.12;

/// Instant roof/wall fade snap on teleport discontinuities (Sorceress Teleport / Enigma / Blade Warp) so
/// teleporting directly inside a roofed room or dungeon chamber never leaves an opaque roof or wall blocking
/// the hero. Off: `D2R_TELEPORT_ROOF_SNAP=0`.
pub fn teleport_snap_on() -> bool {
    std::env::var("D2R_TELEPORT_ROOF_SNAP").map_or(true, |v| v.trim() != "0")
}

/// Minimum single-frame XZ displacement (HD units) to classify a focus jump as a teleport rather than normal
/// walking/running.
pub const TELEPORT_DIST_HD: f32 = 12.0;
/// Minimum implied horizontal speed (HD units / second) to classify a focus jump as a teleport (~3x max run speed).
pub const TELEPORT_SPEED_HD_S: f32 = 180.0;

/// Maximum Manhattan tile distance from the hero for auxiliary cutaway subjects (nearby party members or hovered
/// monsters) so distant units never keep unrelated adjacent rooms transparent.
const EXTRA_SUBJECT_MAX_TILES: i64 = 14;

/// Whether a single-frame focus transition from `prev` to `next` over `dt` seconds is a teleport discontinuity
/// (e.g. Sorceress Teleport, Enigma, Blade Warp) rather than continuous walking/running.
pub fn is_teleport_jump(prev: [f32; 3], next: [f32; 3], dt: f32) -> bool {
    let dist = (next[0] - prev[0]).hypot(next[2] - prev[2]);
    if !dist.is_finite() || dist < TELEPORT_DIST_HD {
        return false;
    }
    !dt.is_finite() || dt <= 0.0 || (dist / dt) >= TELEPORT_SPEED_HD_S
}

/// Camera matrices used by ray-based sightline occlusion checks for both Orthographic and Perspective + Zoom modes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SightlineCamera {
    pub view: crate::map_viewer::M4,
    pub projection: crate::map_viewer::M4,
}

/// Geometric corridor for camera-to-subject wall cutaway checks (in view-space HD units).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SightlineEnvelope {
    /// Maximum view-space depth in front of the subject (`z_target - z_wall`) that triggers cutaway.
    pub max_front_depth: f32,
    /// Tolerance behind the subject (`z_wall - z_target`) for framing doorway walls.
    pub behind_margin: f32,
    /// Maximum perpendicular horizontal offset from the camera sightline ray at the wall's depth.
    pub lateral_radius: f32,
    /// Vertical clearance around the wall segment's projected span relative to the sightline ray.
    pub vertical_margin: f32,
    /// Representative architectural wall height (HD units) above `wall_pos[1]`.
    pub wall_height: f32,
    /// Representative subject torso height (HD units) above `target[1]`.
    pub target_height: f32,
}

impl SightlineEnvelope {
    pub const DEFAULT: Self = Self {
        max_front_depth: 32.0,
        behind_margin: 8.0,
        lateral_radius: 22.0,
        vertical_margin: 4.0,
        wall_height: 22.0,
        target_height: 3.0,
    };
}

/// View-space offset `[ray_dx, ray_dy, depth_in_front]` of `point` relative to the camera sightline ray through
/// `target` under `view` and `projection`.
///
/// Works identically for Orthographic (parallel rays), reversed-infinite Perspective (converging rays through the
/// eye), zoomed projections (`1.0` and `2.25`), and arbitrary aspect ratios because projection scale factors
/// `P00` / `P11` cancel when converting clip-space NDC deltas back to view-space units at `point`'s depth.
/// Returns `None` if either point lies behind the camera or the projection matrix is degenerate.
pub fn sightline_ray_offset(
    point: [f32; 3],
    target: [f32; 3],
    view: &crate::map_viewer::M4,
    projection: &crate::map_viewer::M4,
) -> Option<[f32; 3]> {
    let p00 = projection[0];
    let p11 = projection[5];
    if !(p00.is_finite() && p11.is_finite() && p00.abs() > 1e-6 && p11.abs() > 1e-6) {
        return None;
    }
    let vp = crate::map_viewer::mul(view, projection);
    let v_target = crate::map_viewer::transform([target[0], target[1], target[2], 1.0], view);
    let v_point = crate::map_viewer::transform([point[0], point[1], point[2], 1.0], view);
    let c_target = crate::map_viewer::transform([target[0], target[1], target[2], 1.0], &vp);
    let c_point = crate::map_viewer::transform([point[0], point[1], point[2], 1.0], &vp);
    if !(v_target[2] > 0.0 && v_point[2] > 0.0 && c_target[3] > 1e-4 && c_point[3] > 1e-4) {
        return None;
    }
    let ndc_tx = c_target[0] / c_target[3];
    let ndc_ty = c_target[1] / c_target[3];
    let ndc_px = c_point[0] / c_point[3];
    let ndc_py = c_point[1] / c_point[3];
    let ray_dx = (ndc_px - ndc_tx) * c_point[3] / p00;
    let ray_dy = (ndc_py - ndc_ty) * c_point[3] / p11;
    let depth_in_front = v_target[2] - v_point[2];
    (ray_dx.is_finite() && ray_dy.is_finite() && depth_in_front.is_finite()).then_some([ray_dx, ray_dy, depth_in_front])
}

/// Whether a wall/pillar rooted at `wall_pos` occludes a subject at `target` along the active camera sightline
/// ray for either Orthographic or Perspective + Zoom projections.
pub fn sightline_wall_occludes(
    wall_pos: [f32; 3],
    target: [f32; 3],
    view: &crate::map_viewer::M4,
    projection: &crate::map_viewer::M4,
    env: SightlineEnvelope,
) -> bool {
    let target_torso = [target[0], target[1] + env.target_height, target[2]];
    let Some(base) = sightline_ray_offset(wall_pos, target_torso, view, projection) else {
        return false;
    };
    let wall_top = [wall_pos[0], wall_pos[1] + env.wall_height, wall_pos[2]];
    let Some(top) = sightline_ray_offset(wall_top, target_torso, view, projection) else {
        return false;
    };
    if base[2] < -env.behind_margin || base[2] > env.max_front_depth {
        return false;
    }
    if base[0].abs().min(top[0].abs()) > env.lateral_radius {
        return false;
    }
    let y_lo = base[1].min(top[1]) - env.vertical_margin;
    let y_hi = base[1].max(top[1]) + env.vertical_margin;
    y_lo <= 0.0 && y_hi >= 0.0
}

/// Hovered `LitVersion == 1` warp doorway highlight (`D2R_WARP_HIGHLIGHT=0` off).
pub fn warp_highlight_on() -> bool {
    std::env::var("D2R_WARP_HIGHLIGHT").map_or(true, |v| v.trim() != "0")
}

/// The warp highlight stays this long after the last timed hover report: only a missed frame of the
/// harness hover (retail clears it as soon as the pointer leaves; the 0.25 s hold lingered about 0.5 s with the pick
/// latency). `D2R_WARP_HOVER_HOLD_MS=<ms>` sets another hold (250: the earlier value).
fn warp_hover_hold() -> f64 {
    static HOLD: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *HOLD.get_or_init(|| std::env::var("D2R_WARP_HOVER_HOLD_MS").ok().and_then(|v| v.trim().parse::<f64>().ok()).map_or(0.05, |ms| ms.max(0.) / 1000.))
}
/// Safety expiry for live per-frame hover reports (cleared on mouse leave via [`clear_warp_hover`]).
const LIVE_WARP_HOLD_S: f64 = 5.0;

#[derive(Clone, Copy)]
struct WarpHover {
    rel_hd: [f32; 2],
    act_hd: Option<[f32; 2]>,
    at: f64,
    live: bool,
}

static WARP_HOVER: std::sync::Mutex<Option<WarpHover>> = std::sync::Mutex::new(None);

/// A `LitVersion == 1` warp at player-relative HD offset
/// `(dx, dz) = (warp_subtile - player_subtile) * 2.0` is hovered. Adding `focus` (`unit_at`) in
/// [`RoofFade::frame`] yields the exact plan-local world HD position matching `bankDraws` in every act/level.
pub fn hover_warp_rel(rel_hd: [f32; 2], now: f64) {
    if !warp_highlight_on() {
        return;
    }
    if let Ok(mut g) = WARP_HOVER.lock() {
        *g = Some(WarpHover { rel_hd, act_hd: None, at: now, live: false });
    }
}

/// Live per-frame warp doorway hover from the connected client: carries the warp's fixed act HD position
/// (resolving directly against the active plan origin so player motion never shifts it) and stays active
/// across slow streaming frames until [`clear_warp_hover`] is called on mouse leave.
pub fn hover_warp_live(rel_hd: [f32; 2], act_hd: Option<[f32; 2]>, now: f64) {
    if !warp_highlight_on() {
        return;
    }
    if let Ok(mut g) = WARP_HOVER.lock() {
        *g = Some(WarpHover { rel_hd, act_hd, at: now, live: true });
    }
}

/// Clears the active warp doorway hover immediately when the pointer leaves the warp.
pub fn clear_warp_hover() {
    if let Ok(mut g) = WARP_HOVER.lock() {
        *g = None;
    }
}

fn active_warp_hover(focus: [f32; 3], now: f64) -> Option<[f32; 2]> {
    if !warp_highlight_on() {
        return None;
    }
    let h = WARP_HOVER.lock().ok()?.as_ref().copied()?;
    let hold = if h.live { LIVE_WARP_HOLD_S } else { warp_hover_hold() };
    if now < h.at || now - h.at > hold {
        return None;
    }
    if let (Some(act), Some(origin)) = (h.act_hd, super::generated::with_plan(|p| p.origin_tiles)) {
        Some(crate::object_pick::actors::act_to_plan_hd(act, origin))
    } else {
        Some([focus[0] + h.rel_hd[0], focus[2] + h.rel_hd[1]])
    }
}

/// One placed draw candidate in a window's `bankDraws` for hovered `LitVersion == 1` warp doorway highlighting.
#[derive(Clone, Debug, PartialEq)]
pub struct WarpDraw {
    pub mesh: usize,
    pub pos: [f32; 3],
    pub is_doorway: bool,
    pub is_terrain: bool,
    pub is_floor: bool,
}

/// Whether a world draw's entity/source name represents a warp doorway, stairs, cave entrance, or trapdoor
/// (matching CASC presets: `entrance01_01`, `stairs03_01`, `stairs_down01_01`, `entrance_cliff_structure01_01`, etc.).
pub fn is_warp_doorway_entity(entity: &str, source: &str) -> bool {
    let e = entity.to_ascii_lowercase();
    let s = source.to_ascii_lowercase();
    if e == "terrain" || e.starts_with("terrain_") || s.ends_with("/terrain.model") || s.contains("terrain_lod") {
        return false;
    }
    let has = |kw: &str| e.contains(kw) || s.contains(kw);
    has("stair") || has("entrance") || has("warp") || has("hatch") || has("trapdoor") || has("portal") || has("exit") || has("archway") || has("doorway")
}

pub fn warp_draws(bank_draws: &[Value]) -> Vec<WarpDraw> {
    let mut out = Vec::with_capacity(bank_draws.len());
    for (i, d) in bank_draws.iter().enumerate() {
        let entity = d["entity"].as_str().unwrap_or_default();
        let source = d["source"].as_str().unwrap_or_default();
        let el = entity.to_ascii_lowercase();
        let sl = source.to_ascii_lowercase();
        let is_terrain = el == "terrain" || el.starts_with("terrain_") || sl.ends_with("/terrain.model") || sl.contains("terrain_lod");
        let is_doorway = is_warp_doorway_entity(entity, source);
        let is_floor = d["floorModel"].as_bool().unwrap_or(false);
        let pos = world_pos(&d["world"]);
        if pos[0].is_finite() && pos[2].is_finite() {
            out.push(WarpDraw { mesh: i + 1, pos, is_doorway, is_terrain, is_floor });
        }
    }
    out
}

/// Select the doorway/stairs draw indices around hovered warp world HD position `warp_hd`.
/// Prefers explicit doorway/stairs/entrance entities within 24 HD units; falls back to the nearest non-terrain,
/// non-floor architectural entity within 14 HD units if no keyword-matched entity is nearby.
pub fn select_warp_highlight_meshes(draws: &[WarpDraw], warp_hd: [f32; 2]) -> BTreeSet<usize> {
    const DOORWAY_RADIUS_SQ: f32 = 24.0 * 24.0;
    const FALLBACK_RADIUS_SQ: f32 = 14.0 * 14.0;
    let d2 = |p: [f32; 3]| (p[0] - warp_hd[0]).powi(2) + (p[2] - warp_hd[1]).powi(2);
    let mut out = BTreeSet::new();
    for d in draws {
        if d.is_doorway && d2(d.pos) <= DOORWAY_RADIUS_SQ {
            out.insert(d.mesh);
        }
    }
    if out.is_empty() {
        if let Some(best) = draws
            .iter()
            .filter(|d| !d.is_terrain && !d.is_floor && d2(d.pos) <= FALLBACK_RADIUS_SQ)
            .min_by(|a, b| d2(a.pos).total_cmp(&d2(b.pos)))
        {
            let bp = best.pos;
            for d in draws {
                if !d.is_terrain && !d.is_floor && (d.pos[0] - bp[0]).powi(2) + (d.pos[2] - bp[2]).powi(2) <= 1.0 {
                    out.insert(d.mesh);
                }
            }
        }
    }
    out
}

/// One fading entity of one window: its draws (`ModelFacts::mesh` numbers = `bankDraws` index + 1), keep-shadow,
/// whether it is a `WallTransparencyComponent` front wall, and its placement world position `[x, y, z]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub target: String,
    pub meshes: Vec<usize>,
    /// The preset's `ghostShadows` (descriptor word24 bit 0, keep-shadow). It decides only for regular-query parts
    /// (no FadeTarget): a FadeTarget part is drawn by the special caster query at opacity 1.0 whatever this bit says
    /// (tavern-shadow, [`directional_caster`]); a wall-transparency fade sets word24 0x11 at run time.
    pub keep_shadow: bool,
    pub wall_transparency: bool,
    pub pos: [f32; 3],
    /// fade: the linked wall tile (preset origin + `wallTileLocalCoord`); `None`: `floor(pos / 10)`.
    pub wall_tile: Option<[i64; 2]>,
}

impl Entity {
    /// fade: the tile the original reads the entity's wall cell from (linked tile, else `floor(world / 10)`).
    pub fn wall_cell(&self) -> [i64; 2] {
        self.wall_tile.unwrap_or([(self.pos[0] / 10.).floor() as i64, (self.pos[2] / 10.).floor() as i64])
    }
}

/// fade: the ramp time of every WallTransparency target change (SOURCE: the D2R wall-transparency update writes
/// start = current, target, elapsed 0, duration 0.5). The target alpha
/// of an occluding cell is the settings value `transparentWallAlpha` (installed 0.5; code default 0.7), see
/// `Wall2Regions::wall_alpha`.
pub const WALL2_RAMP_S: f32 = 0.5;

/// fade: one wall entity's fade: the current alpha, the ramp start, the target and the time since the target was
/// set (the original's start / target / elapsed / duration record).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WallFade {
    pub value: f32,
    pub start: f32,
    pub target: f32,
    pub elapsed: f32,
}

impl WallFade {
    const OPAQUE: Self = Self { value: 1., start: 1., target: 1., elapsed: WALL2_RAMP_S };
    /// A new target restarts the 0.5 s ramp from the current value; the same target keeps the running ramp.
    fn retarget(&mut self, target: f32) {
        if target != self.target {
            *self = Self { value: self.value, start: self.value, target, elapsed: 0. };
        }
    }
    fn step(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.) } else { 0. };
        self.elapsed = (self.elapsed + dt).min(WALL2_RAMP_S);
        self.value = self.start + (self.target - self.start) * (self.elapsed / WALL2_RAMP_S);
    }
    fn snap(&mut self, target: f32) {
        let v = if target.is_finite() { target.clamp(0., 1.) } else { 1. };
        *self = Self { value: v, start: v, target: v, elapsed: WALL2_RAMP_S };
    }
}

/// The colour passes of a fading entity at instance fade `fade`: `None` while opaque (`fade >= 1`); otherwise its
/// draws leave the opaque passes and `Some(alpha)` gives the constant alpha of the semi-transparent stand-in pass
/// (`None` inside: not drawn). Shadow casters are not affected (see `Entity::keep_shadow`).
pub fn fading_colour(e: &Entity, fade: f32, wall2: bool, transparent_pass: bool) -> Option<Option<f32>> {
    if fade >= 1. {
        return None;
    }
    if !transparent_pass {
        return Some(None);
    }
    let alpha = fading_alpha(e, fade, wall2);
    Some((alpha > 0.02).then_some(alpha))
}

/// The directional casters one entity issues, per shadow state. `key` is S0 (pass key 0x2000,
/// `ps_models_shadows_p`, slice 0); `character` is S270 (key 0x4000, `ps_models_shadows_dither_p`, slice 1, also
/// gated by the part's `shadowMask & 0xc`). The value is the bank opacity the caster draws with (`None`: no item).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectionalCaster {
    pub key: Option<f32>,
    pub character: Option<f32>,
}

/// The item assembler emits no caster below an opacity of 2^-23.
pub const CASTER_OPACITY_MIN: f32 = 1.0 / 8_388_608.0;

/// Directional caster selection (STATIC) depends on whether the entity has a fade target
/// and, for regular casters, on the opacity and shadow flags.
///
/// - `fade_target`: the entity has a `FadeTargetComponent`. The regular query excludes it; the special query
///   requires it, stores opacity 1.0 and issues S0 only (with the shadow proxy). Result: a whole key caster.
/// - Otherwise (regular query): opacity = 1.0 when `word24 & 0x10`, else `min(ch0, ch1)`; below 2^-23 no item; below
///   1.0 the pass rewrite of a Standard material keeps the shadow keys only with the keep-shadow
///   bit (word24 bit 0, or bit 1 when `word24 & 4`). The S270 state reads the fade in its dither program.
pub fn directional_caster(fade_target: bool, word24: u16, ch0: f32, ch1: f32) -> DirectionalCaster {
    const NONE: DirectionalCaster = DirectionalCaster { key: None, character: None };
    if fade_target {
        return DirectionalCaster { key: Some(1.0), character: None };
    }
    let opacity = if word24 & 0x10 != 0 { 1.0 } else { ch0.min(ch1) };
    if opacity < CASTER_OPACITY_MIN {
        return NONE;
    }
    let keep = if word24 & 4 == 0 { word24 & 1 != 0 } else { word24 & 2 != 0 };
    if opacity < 1.0 && !keep {
        return NONE;
    }
    DirectionalCaster { key: Some(opacity), character: Some(opacity) }
}

/// Whether a fading entity's map casters (slice 0 only on the host) leave while it fades.
/// `box_fade` is the FadeTarget channel, `wall_fade` the wall-transparency channel (1.0 when not fading). With
/// `D2R_ROOF_KEEP_SHADOW=0` (`original = false`) the earlier, non-original rule applies.
pub fn fading_shadowless(e: &Entity, box_fade: f32, wall_fade: f32, wall2: bool, original: bool) -> bool {
    if !original {
        return !e.keep_shadow && (!wall2 || box_fade < 1.);
    }
    // `ghostShadows` sets word24 bit 0. An active wall-transparency fade sets bits 0 and 4 (0x11)
    // until both channels return to 1.0.
    let mut word24 = u16::from(e.keep_shadow);
    if e.wall_transparency && wall_fade < 1. {
        word24 |= 0x11;
    }
    directional_caster(!e.target.is_empty(), word24, wall_fade, box_fade).key.is_none()
}

/// The value the fade rows write into CB2[19].z: the instance fade itself with Wall2 (the original
/// fade channel); without Wall2 the stand-in wall floor of [`fading_colour`] stays (host policy).
pub fn fading_alpha(e: &Entity, fade: f32, wall2: bool) -> f32 {
    if wall2 {
        fade.clamp(0., 1.)
    } else {
        let floor_alpha = if e.wall_transparency {
            if e.target.is_empty() { STANDALONE_WALL_ALPHA } else { WALL_TRANSPARENT_ALPHA }
        } else {
            0.0
        };
        floor_alpha + (1. - floor_alpha) * fade.clamp(0., 1.)
    }
}

/// The original fade rows (layer depth, weighted colour, ghost depth dither, AO weight settle) on
/// windows whose pipeline has them; `D2R_ROOF_GHOST=0` = the constant-alpha stand-in (A/B switch).
pub fn ghost_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ROOF_GHOST").map_or(true, |v| v.trim() != "0"))
}

/// One `ChangeVisibilityOnDataEventComponent` entity (`popGroup > 0` or named event such as `TalRashaDoorCreated`).
#[derive(Clone, Debug, PartialEq)]
pub struct DataEventEntity {
    pub pop_group: i64,
    pub event_name: Option<String>,
    pub visible_on_event: bool,
    pub meshes: Vec<usize>,
    pub pos: [f32; 3],
}

fn world_pos(world: &Value) -> [f32; 3] {
    let row3 = &world[3];
    [
        row3[0].as_f64().unwrap_or(0.0) as f32,
        row3[1].as_f64().unwrap_or(0.0) as f32,
        row3[2].as_f64().unwrap_or(0.0) as f32,
    ]
}

/// The fading entities of a window's `bankDraws`, keyed by (entity name, world as text): the draws of one placed
/// entity share both. Includes standalone `WallTransparencyComponent` entities (empty `target`, e.g. `cott7.json`).
pub fn entities(bank_draws: &[Value]) -> BTreeMap<(String, String), Entity> {
    let mut out: BTreeMap<(String, String), Entity> = BTreeMap::new();
    for (i, d) in bank_draws.iter().enumerate() {
        let target = d["fadeTarget"].as_str().unwrap_or_default();
        let wall_transparency = d["wallTransparency"].as_bool().unwrap_or(false);
        if target.is_empty() && !wall_transparency {
            continue;
        }
        let key = (d["entity"].as_str().unwrap_or_default().to_owned(), d["world"].to_string());
        let pos = world_pos(&d["world"]);
        let e = out.entry(key).or_insert_with(|| Entity {
            target: target.to_owned(),
            meshes: Vec::new(),
            keep_shadow: d["ghostShadows"].as_bool().unwrap_or(false),
            wall_transparency,
            pos,
            wall_tile: d["wallTile"].as_array().and_then(|t| Some([t.first()?.as_i64()?, t.get(1)?.as_i64()?])),
        });
        e.meshes.push(i + 1);
    }
    out
}

/// FadeTarget entities with foliage draws (`foliageDraws` provenance).
pub fn foliage_entities(foliage_draws: &[Value]) -> BTreeMap<(String, String), Entity> {
    let mut e = entities(foliage_draws);
    e.retain(|_, e| !e.target.is_empty());
    e
}

/// Extracts List-2 floor-model draw indices (`ModelFacts::mesh` = `i + 1`) from `bankDraws`
/// (`floorModel == true` OR root `ExtendedData.modelType == 2`).
pub fn floor_models(bank_draws: &[Value]) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for (i, d) in bank_draws.iter().enumerate() {
        let flagged = d["floorModel"].as_bool().unwrap_or(false);
        let type2 = d["source"].as_str().is_some_and(|s| crate::map_grunge_mask::floor_model(s) == Some(true));
        if flagged || type2 {
            out.insert(i + 1);
            // Each distinct floor-model source once (which placements turn the floor depth separation on).
            static SEEN: std::sync::Mutex<Option<BTreeSet<String>>> = std::sync::Mutex::new(None);
            let src = d["source"].as_str().unwrap_or_default().to_owned();
            if let Ok(mut seen) = SEEN.lock()
                && seen.get_or_insert_with(BTreeSet::new).insert(src.clone())
            {
                eprintln!("regress floor model: {src} (floorModel {flagged}, root modelType 2 {type2})");
            }
        }
    }
    out
}

/// Batch 16A window model bounds in the draw test (default on); `D2R_WINDOW_MODEL_BOUNDS=0` restores the bare
/// terrain window test for before/after captures (L18map).
pub fn model_bounds_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WINDOW_MODEL_BOUNDS").map_or(true, |v| v.trim() != "0"))
}

/// Computes the world XZ bounds `[min_x, min_z, max_x, max_z]` covering all `bankDraws` placements (with a
/// 48 HD overhang pad so large preset meshes like 120x110 HD Act II Sewer rooms never pop when their owner
/// corner window leaves the camera footprint).
pub fn model_bounds(bank_draws: &[Value]) -> Option<[f32; 4]> {
    const PAD: f32 = 48.0;
    let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let mut any = false;
    for d in bank_draws {
        let p = world_pos(&d["world"]);
        if p[0].is_finite() && p[2].is_finite() {
            b[0] = b[0].min(p[0] - PAD);
            b[1] = b[1].min(p[2] - PAD);
            b[2] = b[2].max(p[0] + PAD);
            b[3] = b[3].max(p[2] + PAD);
            any = true;
        }
    }
    any.then_some(b)
}

/// Extracts `ChangeVisibilityOnDataEventComponent` entities (`popGroup > 0` or named `dataEventName`) from `bankDraws`.
pub fn data_events(bank_draws: &[Value]) -> BTreeMap<(String, String), DataEventEntity> {
    let mut out: BTreeMap<(String, String), DataEventEntity> = BTreeMap::new();
    for (i, d) in bank_draws.iter().enumerate() {
        let pop_group = d["dataEventPopGroup"].as_i64().unwrap_or(-1);
        let event_name = d["dataEventName"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        if pop_group <= 0 && event_name.is_none() {
            continue;
        }
        let Some(visible_on_event) = d["visibleOnEvent"].as_bool() else { continue };
        let key = (d["entity"].as_str().unwrap_or_default().to_owned(), d["world"].to_string());
        let pos = world_pos(&d["world"]);
        let e = out.entry(key).or_insert_with(|| DataEventEntity {
            pop_group,
            event_name,
            visible_on_event,
            meshes: Vec::new(),
            pos,
        });
        e.meshes.push(i + 1);
    }
    out
}

/// Synthetic `FadeSet` target ID for a standalone `WallTransparencyComponent` entity without a `VisualDataBox`.
fn standalone_target(window: &str, entity: &str, world: &str) -> String {
    format!("__wall:{window}:{entity}:{world}")
}

/// Whether a standalone `WallTransparencyComponent` wall at `wall_pos` occludes/frames the hero at `focus`
/// from camera `eye` (wall lies on the camera side of `focus` within a front-occlusion corridor).
pub fn standalone_wall_occludes(wall_pos: [f32; 3], focus: [f32; 3], eye: [f32; 3]) -> bool {
    let vx = eye[0] - focus[0];
    let vz = eye[2] - focus[2];
    let len = (vx * vx + vz * vz).sqrt();
    if !(len > 1e-3) {
        return false;
    }
    let (ux, uz) = (vx / len, vz / len);
    let dx = wall_pos[0] - focus[0];
    let dz = wall_pos[2] - focus[2];
    // Signed distance from focus toward camera (`along`) and perpendicular to camera ray (`lateral`).
    // Front cottage walls (`cott7.json` `cottage07_front_01` at center of a ~28x28 HD cottage) sit either
    // right around `focus` (`-6..+32` HD toward camera) within `±20` HD laterally.
    let along = dx * ux + dz * uz;
    let lateral = (dx * -uz + dz * ux).abs();
    along >= -8.0 && along <= 32.0 && lateral <= 22.0
}

struct Placed {
    entity: Entity,
    slot: usize,
    wall: WallFade,
}

struct FoliagePlaced {
    entity: Entity,
    slot: usize,
    group: u32,
    wall_index: Option<usize>,
}

#[derive(Default)]
struct WindowState {
    placed: Vec<Placed>,
    quiet: bool,
}

type GhostRequests = BTreeMap<usize, (f32, f32, u32)>;

fn suppress_alpha_roof(values: &mut GhostRequests, meshes: &[usize]) {
    if !values.is_empty() {
        for mesh in meshes {
            values.remove(mesh);
        }
    }
}

fn alpha_roof_requests(entities: &[Placed], values: &GhostRequests) -> GhostRequests {
    values.iter().filter_map(|(&mesh, &value)| {
        let (fade, settle, group) = value;
        let e = &entities.get(group as usize)?.entity;
        (!e.target.is_empty() && !e.wall_transparency
            && (CASTER_OPACITY_MIN..=1.).contains(&fade)
            && (0.0..=1.).contains(&settle) && (fade < 1. || settle < 1.))
            .then_some((mesh, value))
    }).collect()
}

fn sync_alpha_roof(pending: &mut BTreeSet<String>, key: &str, ready: bool, values: &GhostRequests, apply: impl FnOnce(&GhostRequests)) {
    if !ready || values.is_empty() {
        if pending.is_empty() || !pending.remove(key) {
            return;
        }
        return apply(&GhostRequests::new());
    }
    if !pending.contains(key) {
        pending.insert(key.to_owned());
    }
    apply(values);
}

#[derive(Default)]
pub struct RoofFade {
    alpha_pending: BTreeSet<String>,
    set: FadeSet,
    windows: BTreeMap<String, WindowState>,
    foliage: BTreeMap<String, Vec<FoliagePlaced>>,
    /// Per window: its `ChangeVisibilityOnDataEventComponent` entities (`popGroup > 0`).
    events: BTreeMap<String, BTreeMap<(String, String), DataEventEntity>>,
    /// Per window: draw candidates for hovered `LitVersion == 1` warp doorway highlighting.
    warp_draws: BTreeMap<String, Vec<WarpDraw>>,
    /// Triggered `popGroup` IDs (latch ON once hero walks between/past the group, e.g. River of Flame statues).
    triggered_groups: BTreeSet<i64>,
    /// Triggered named data events (e.g. `TalRashaDoorCreated` when `duriel_portal.json` spawns).
    triggered_events: BTreeSet<String>,
    said: BTreeSet<String>,
    /// Last focus position seen by [`Self::frame`] for teleport discontinuity detection.
    last_focus: Option<[f32; 3]>,
    /// INSIDE visual-box targetIds active on the prior frame (used so windows streaming in while the hero is
    /// already inside a roofed room start faded rather than popping opaque over the hero).
    prev_inside: BTreeSet<String>,
    /// Optional auxiliary sightline subjects (nearby party members or hovered monsters) evaluated alongside the hero.
    extra_subjects: Vec<[f32; 3]>,
    /// Optional active camera matrices for Perspective / Orthographic + Zoom sightline ray checks.
    camera: Option<SightlineCamera>,
}

impl RoofFade {
    pub fn hidden_foliage(&self) -> impl Iterator<Item = (&str, BTreeSet<usize>)> {
        self.foliage.iter().map(|(k, entities)| {
            let fading = entities.iter().filter(|p| self.foliage_fade(k, p).is_some_and(|(fade, _)| fade < 1.));
            (k.as_str(), fading.flat_map(|p| p.entity.meshes.iter().map(|m| m - 1)).collect())
        })
    }

    fn foliage_fade(&self, window: &str, p: &FoliagePlaced) -> Option<(f32, f32)> {
        let r = self.set.get(p.slot)?;
        let wall_fade = p
            .wall_index
            .and_then(|idx| self.windows.get(window)?.placed.get(idx))
            .map_or(1., |w| w.wall.value);
        Some((r.instance_fade().min(wall_fade), r.ao_weight()))
    }

    pub fn foliage_ghost(&self, window: &str) -> BTreeMap<usize, (f32, f32, u32)> {
        let mut out = BTreeMap::new();
        for p in self.foliage.get(window).into_iter().flatten() {
            let Some((fade, settle)) = self.foliage_fade(window, p) else { continue };
            if (fade < 1. || settle < 1.) && fade >= CASTER_OPACITY_MIN {
                out.extend(p.entity.meshes.iter().map(|m| (m - 1, (fade, settle, p.group))));
            }
        }
        out
    }

    fn bind_window(
        &mut self,
        k: &str,
        entities: BTreeMap<(String, String), Entity>,
        foliage: BTreeMap<(String, String), Entity>,
        inside: &[&str],
        teleport: bool,
    ) {
        let keys: Vec<(String, String)> = entities.keys().cloned().collect();
        let mut placed = Vec::with_capacity(entities.len());
        for ((entity, world), e) in entities {
            let target = if e.target.is_empty() {
                standalone_target(k, &entity, &world)
            } else {
                e.target.clone()
            };
            let already_inside = !e.target.is_empty() && inside.contains(&e.target.as_str()) && (teleport || self.prev_inside.contains(&e.target));
            let slot = if already_inside { self.set.place_with_fade(&target, 0.) } else { self.set.place(&target) };
            placed.push(Placed { entity: e, slot, wall: WallFade::OPAQUE });
        }
        if !foliage.is_empty() {
            let count = placed.len();
            let mut fplaced = Vec::with_capacity(foliage.len());
            let mut next_group = count as u32;
            for ((entity, world), e) in foliage {
                if let Some(pos) = keys.iter().position(|ek| ek.0 == entity && ek.1 == world) {
                    fplaced.push(FoliagePlaced { entity: e, slot: placed[pos].slot, group: pos as u32, wall_index: Some(pos) });
                } else {
                    let already_inside = !e.target.is_empty() && inside.contains(&e.target.as_str()) && (teleport || self.prev_inside.contains(&e.target));
                    let slot = if already_inside { self.set.place_with_fade(&e.target, 0.) } else { self.set.place(&e.target) };
                    let group = next_group;
                    next_group += 1;
                    fplaced.push(FoliagePlaced { entity: e, slot, group, wall_index: None });
                }
            }
            self.foliage.insert(k.to_owned(), fplaced);
        }
        self.windows.insert(k.to_owned(), WindowState { placed, quiet: false });
    }

    pub(super) fn alpha_pending(&self, key: &str) -> bool {
        !self.alpha_pending.is_empty() && self.alpha_pending.contains(key)
    }

    /// Provide the active camera view and projection matrices so ray-based wall cutaway checks honor
    /// Orthographic, Perspective, and Zoom modes accurately.
    pub fn set_camera(&mut self, view: crate::map_viewer::M4, projection: crate::map_viewer::M4) {
        self.camera = Some(SightlineCamera { view, projection });
    }

    /// Clear the active camera override (reverts ray-based fallback to horizontal `eye - focus` corridor).
    pub fn clear_camera(&mut self) {
        self.camera = None;
    }

    /// Set auxiliary sightline subjects (e.g. nearby party members or hovered monsters) for foreground wall cutaway.
    pub fn set_extra_subjects(&mut self, subjects: &[[f32; 3]]) {
        self.extra_subjects.clear();
        self.extra_subjects.extend_from_slice(subjects);
    }

    /// Clear auxiliary sightline subjects so only the local hero drives foreground wall cutaway.
    pub fn clear_extra_subjects(&mut self) {
        self.extra_subjects.clear();
    }

    /// Trigger a named `ChangeVisibilityOnDataEventComponent` event (e.g. `TalRashaDoorCreated`).
    pub fn trigger_data_event(&mut self, name: &str) {
        if !name.is_empty() && self.triggered_events.insert(name.to_owned()) {
            println!("data_event named {name} triggered");
        }
    }

    /// Reset transient tracking state (e.g. on level/act transitions).
    pub fn reset_tracking(&mut self) {
        self.last_focus = None;
        self.prev_inside.clear();
        self.extra_subjects.clear();
        self.triggered_events.clear();
    }

    fn standalone_occludes_any(&self, wall_pos: [f32; 3], focus: [f32; 3], eye: [f32; 3]) -> bool {
        let check = |subject: [f32; 3]| match self.camera {
            Some(cam) => sightline_wall_occludes(wall_pos, subject, &cam.view, &cam.projection, SightlineEnvelope::DEFAULT),
            None => standalone_wall_occludes(wall_pos, subject, eye),
        };
        if check(focus) {
            return true;
        }
        let max_hd = EXTRA_SUBJECT_MAX_TILES as f32 * 10.0;
        self.extra_subjects
            .iter()
            .copied()
            .filter(|s| (s[0] - focus[0]).abs() <= max_hd && (s[2] - focus[2]).abs() <= max_hd)
            .any(check)
    }

    /// fade: step every `WallTransparencyComponent` entity from the Wall2 window cell of its tile around the
    /// player at `focus` (plan-local HD; tile = HD / 10): occluding cell -> `transparentWallAlpha`, cell with walls
    /// but none occluding -> 1, no wall tile or outside the 20x20 window -> unchanged. Each target change ramps
    /// linearly over [`WALL2_RAMP_S`]. Without regions every wall goes back to 1.
    pub fn step_walls(&mut self, regions: Option<&d2r_map::generation::wall2_regions::Wall2Regions>, focus: [f32; 3], dt: f32) -> Vec<String> {
        self.step_walls_with_snap(regions, focus, dt, false)
    }

    /// Step every `WallTransparencyComponent` entity; when `snap` is true (teleport discontinuity), immediately
    /// cuts away newly occluded walls and restores vacated/out-of-window walls without a lingering ramp.
    pub fn step_walls_with_snap(
        &mut self,
        regions: Option<&d2r_map::generation::wall2_regions::Wall2Regions>,
        focus: [f32; 3],
        dt: f32,
        snap: bool,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let player = [(focus[0] / 10.).floor() as i64, (focus[2] / 10.).floor() as i64];
        let region = regions.map_or(0, |r| r.player_region(player));
        let alpha = regions.map_or(1., |r| r.wall_alpha.unwrap_or(d2r_map::generation::wall2_regions::WALL_ALPHA_DEFAULT));
        let mut subject_tiles: Vec<[i64; 2]> = Vec::with_capacity(1 + self.extra_subjects.len());
        let mut subject_regions: Vec<([i64; 2], u32)> = Vec::with_capacity(1 + self.extra_subjects.len());
        subject_tiles.push(player);
        subject_regions.push((player, region));
        if let Some(r) = regions {
            for &s in &self.extra_subjects {
                let st = [(s[0] / 10.).floor() as i64, (s[2] / 10.).floor() as i64];
                if (st[0] - player[0]).abs() <= EXTRA_SUBJECT_MAX_TILES
                    && (st[1] - player[1]).abs() <= EXTRA_SUBJECT_MAX_TILES
                    && !subject_tiles.contains(&st)
                {
                    subject_tiles.push(st);
                    subject_regions.push((st, r.player_region(st)));
                }
            }
        }
        let mut fading = 0usize;
        for window in self.windows.values_mut() {
            for p in window.placed.iter_mut().filter(|p| p.entity.wall_transparency) {
                let tile = p.entity.wall_cell();
                let st = &mut p.wall;
                let cell = regions.and_then(|r| {
                    if subject_regions.len() == 1 {
                        r.cell(tile, player, region)
                    } else {
                        r.cell_for_subjects(tile, &subject_regions)
                    }
                });
                let outside_window = !d2r_map::generation::wall2_regions::Wall2Regions::in_any_window(tile, &subject_tiles);
                match (regions, cell) {
                    (None, _) | (_, Some(false)) => {
                        if snap {
                            st.snap(1.);
                        } else {
                            st.retarget(1.);
                        }
                    }
                    (_, Some(true)) => {
                        if snap {
                            st.snap(alpha);
                        } else {
                            st.retarget(alpha);
                        }
                    }
                    (Some(_), None) if outside_window => {
                        if snap {
                            st.snap(1.);
                        } else {
                            st.retarget(1.);
                        }
                    }
                    (_, None) => {}
                }
                if !snap {
                    st.step(dt);
                }
                if st.value < 1. {
                    fading += 1;
                }
            }
        }
        let line = format!("fade wall2 player tile {player:?} region {region}: {fading} wall entities below 1 (regions {}, transparentWallAlpha {alpha})", if regions.is_some() { "ready" } else { "pending" });
        if self.said.insert(line.clone()) {
            lines.push(line);
        }
        lines
    }

    /// One frame. `rows`: the source rows (window provenance); `inside`: the INSIDE boxes' targetIds;
    /// `focus` / `eye`: hero focus & camera eye world positions; `dt` seconds. Returns log lines (each said once).
    #[allow(clippy::too_many_arguments)]
    pub fn frame(
        &mut self, rows: &BTreeMap<String, Arc<Value>>, inside: &[&str], focus: [f32; 3], eye: [f32; 3], dt: f32,
        models: &mut BTreeMap<String, StandardWindow>, casters: &mut BTreeMap<String, CasterWindow>,
        alpha: &mut BTreeMap<String, AlphaThresholdWindow>,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        if !on() {
            for k in std::mem::take(&mut self.alpha_pending) {
                if let Some(a) = alpha.get_mut(&k) {
                    a.set_ghost(&BTreeMap::new());
                }
            }
            return lines;
        }
        // Windows bound since the last frame: their fading entities; unbound ones drop their records.
        let gone: Vec<String> = self.windows.keys().filter(|k| !models.contains_key(*k)).cloned().collect();
        for k in gone {
            for p in self.windows.remove(&k).map(|w| w.placed).into_iter().flatten() {
                self.set.remove(p.slot);
            }
            for p in self.foliage.remove(&k).into_iter().flatten().filter(|p| p.wall_index.is_none()) {
                self.set.remove(p.slot);
            }
            if self.alpha_pending.remove(&k) && let Some(a) = alpha.get_mut(&k) {
                a.set_ghost(&BTreeMap::new());
            }
            self.events.remove(&k);
            self.warp_draws.remove(&k);
        }
        let teleport = teleport_snap_on() && self.last_focus.is_some_and(|prev| is_teleport_jump(prev, focus, dt));
        self.last_focus = Some(focus);
        let new: Vec<String> = models.keys().filter(|k| !self.windows.contains_key(*k)).cloned().collect();
        for k in new {
            let bank_draws = rows.get(&k).and_then(|r| r["provenance"]["bankDraws"].as_array());
            let entities = bank_draws.map(|d| entities(d)).unwrap_or_default();
            let evs = bank_draws.map(|d| data_events(d)).unwrap_or_default();
            let wdraws = bank_draws.map(|d| warp_draws(d)).unwrap_or_default();
            if let Some(d) = bank_draws {
                if let Some(m) = models.get_mut(&k) {
                    let fm = floor_models(d);
                    if !fm.is_empty() {
                        m.set_floor_models(&fm);
                    }
                    if let Some(mb) = model_bounds(d) {
                        m.set_model_bounds(mb);
                    }
                }
            }
            let foliage = rows
                .get(&k)
                .and_then(|r| r["provenance"]["foliageDraws"].as_array())
                .map(|d| foliage_entities(d))
                .unwrap_or_default();
            if !entities.is_empty() && self.said.insert(format!("window {k}")) {
                let n: usize = entities.values().map(|e| e.meshes.len()).sum();
                lines.push(format!("roof window {k}: {} fading entities, {n} draws (targets {:?})", entities.len(),
                    entities.values().map(|e| e.target.as_str()).collect::<BTreeSet<_>>()));
            }
            self.bind_window(&k, entities, foliage, inside, teleport);
            self.events.insert(k.clone(), evs);
            self.warp_draws.insert(k, wdraws);
        }
        // fade: the classic Wall2 occlusion of each wall entity's tile (D2R_WALL2_FADE=0: the camera corridor).
        let wall2 = d2r_map::generation::wall2_regions::wall2_fade_on();
        if wall2 {
            let regions = super::generated::wall2_regions();
            for l in self.step_walls_with_snap(regions.as_deref(), focus, dt, teleport) {
                lines.push(l);
            }
        }
        // Standalone `WallTransparencyComponent` entities (without a `VisualDataBox`, e.g. burning hut `cott7.json`)
        // activate whenever the wall lies in front of the hero (or an auxiliary subject) along the camera sightline.
        let mut active_standalone: Vec<String> = Vec::new();
        for Placed { entity: e, slot, .. } in self.windows.values().filter(|_| !wall2).flat_map(|w| w.placed.iter()) {
            if e.target.is_empty() && e.wall_transparency && self.standalone_occludes_any(e.pos, focus, eye) {
                active_standalone.extend(self.set.target_id(*slot).map(str::to_owned));
            }
        }
        let mut all_inside: Vec<&str> = Vec::with_capacity(inside.len() + active_standalone.len());
        all_inside.extend_from_slice(inside);
        all_inside.extend(active_standalone.iter().map(String::as_str));
        if teleport {
            self.set.snap_targets(&all_inside);
        } else {
            self.set.frame(&all_inside, dt);
        }
        self.prev_inside.clear();
        self.prev_inside.extend(inside.iter().map(|s| (*s).to_owned()));

        // `ChangeVisibilityOnDataEventComponent` (`popGroup > 0`, e.g. River of Flame knight statue heads):
        // compute each group's XZ centroid across resident windows.
        // River of Flame statue heads not turning with character position:
        // previously latched one-way at `dz <= 22.0` (larger than the 20 HD pair spacing in `bridgelava.json`),
        // triggering multiple pairs too early and never resetting when walking back south. Evaluate live per frame
        // with hysteresis around the pair's Z axis (`focus[2] <= cz + 4.0` turns heads to track hero walking north
        // past the statues; `focus[2] > cz + 10.0` or leaving corridor resets to neutral). Off: `D2R_DATA_EVENT_LIVE=0`.
        let live_data_event = std::env::var_os("D2R_DATA_EVENT_LIVE").is_none_or(|v| v != "0");
        let mut group_sums: BTreeMap<i64, ([f32; 2], usize)> = BTreeMap::new();
        for evs in self.events.values() {
            for e in evs.values() {
                if e.pop_group <= 0 {
                    continue;
                }
                let entry = group_sums.entry(e.pop_group).or_insert(([0.0, 0.0], 0));
                entry.0[0] += e.pos[0];
                entry.0[1] += e.pos[2];
                entry.1 += 1;
            }
        }
        for (pg, (sum, count)) in group_sums {
            if count == 0 {
                continue;
            }
            let cx = sum[0] / count as f32;
            let cz = sum[1] / count as f32;
            let dx = (focus[0] - cx).abs();
            if live_data_event {
                let was = self.triggered_groups.contains(&pg);
                let active = if was {
                    dx <= 55.0 && focus[2] <= cz + 10.0
                } else {
                    dx <= 40.0 && focus[2] <= cz + 4.0
                };
                if active && !was {
                    self.triggered_groups.insert(pg);
                    let line = format!("data_event popGroup {pg} turned at hero ({:.1}, {:.1}) near ({cx:.1}, {cz:.1})", focus[0], focus[2]);
                    if self.said.insert(line.clone()) {
                        lines.push(line);
                    }
                } else if !active && was {
                    self.triggered_groups.remove(&pg);
                }
            } else if !self.triggered_groups.contains(&pg) {
                let dz = (focus[2] - cz).abs();
                if dx <= 28.0 && dz <= 22.0 {
                    self.triggered_groups.insert(pg);
                    let line = format!("data_event popGroup {pg} triggered at hero ({:.1}, {:.1}) near ({cx:.1}, {cz:.1})", focus[0], focus[2]);
                    if self.said.insert(line.clone()) {
                        lines.push(line);
                    }
                }
            }
        }

        let transparent_pass = wall_transparent_pass_on();
        let keep_shadow = keep_shadow_on();
        let hovered_warp = active_warp_hover(focus, crate::object_pick::actors::door_anim::now());
        let warp_scalar = crate::object_pick::actors::door_anim::highlight_scalar_loaded().unwrap_or(0.35);
        let mut windows = std::mem::take(&mut self.windows);
        for (k, window) in &mut windows {
            let mut hidden = BTreeSet::new();
            let mut transparent = BTreeMap::new();
            let mut shadowless = BTreeSet::new();
            // `mesh -> (CB2[19].z fade, CB2[21].z settle, sort group = the entity)`.
            let ghost = ghost_on() && transparent_pass && models.get(k).is_some_and(|m| m.ghost_ready());
            let mut ghost_values: BTreeMap<usize, (f32, f32, u32)> = BTreeMap::new();
            for (gid, Placed { entity: e, slot, wall }) in window.placed.iter().enumerate() {
                let record = self.set.get(*slot).filter(|_| !(wall2 && e.target.is_empty()));
                let settle = record.map_or(1., |r| r.ao_weight());
                let box_fade = record.map_or(1., |r| r.instance_fade());
                let wall_fade = if wall2 && e.wall_transparency { wall.value } else { 1. };
                let fade = box_fade.min(wall_fade);
                if let Some(alpha) = fading_colour(e, fade, wall2, transparent_pass) {
                    hidden.extend(e.meshes.iter().copied());
                    if ghost {
                        let g = fading_alpha(e, fade, wall2);
                        if g >= CASTER_OPACITY_MIN {
                            for &m in &e.meshes {
                                ghost_values.insert(m, (g, settle, gid as u32));
                            }
                        }
                    } else if let Some(a) = alpha {
                        for &m in &e.meshes {
                            transparent.insert(m, a);
                        }
                    }
                    if fading_shadowless(e, box_fade, wall_fade, wall2, keep_shadow) {
                        shadowless.extend(e.meshes.iter().copied());
                    }
                } else if ghost && settle < 1. {
                    for &m in &e.meshes {
                        ghost_values.insert(m, (1., settle, gid as u32));
                    }
                }
            }
            let mut alpha_values = if ghost_values.is_empty() || !alpha.contains_key(k) {
                GhostRequests::new()
            } else {
                alpha_roof_requests(&window.placed, &ghost_values)
            };
            if let Some(evs) = self.events.get(k) {
                for e in evs.values() {
                    let triggered = (e.pop_group > 0 && self.triggered_groups.contains(&e.pop_group))
                        || e.event_name.as_deref().is_some_and(|n| self.triggered_events.contains(n));
                    let visible = if triggered { e.visible_on_event } else { !e.visible_on_event };
                    if !visible {
                        // Fading draws are hidden too. Only an event vetoes the private rows.
                        suppress_alpha_roof(&mut alpha_values, &e.meshes);
                        hidden.extend(e.meshes.iter().copied());
                        shadowless.extend(e.meshes.iter().copied());
                    }
                }
            }
            let hl = hovered_warp
                .and_then(|pos| self.warp_draws.get(k).map(|d| select_warp_highlight_meshes(d, pos)))
                .unwrap_or_default();
            let quiet = hidden.is_empty() && transparent.is_empty() && shadowless.is_empty() && ghost_values.is_empty() && hl.is_empty() && !self.alpha_pending.contains(k);
            let clean = models.get(k).is_none_or(|m| m.hidden().is_empty())
                && casters.get(k).is_none_or(|c| c.hidden_hash() == 0)
                && alpha.get(k).is_none_or(|a| a.hidden_count() == 0);
            if std::mem::replace(&mut window.quiet, quiet) && quiet && clean {
                continue;
            }
            let mut alpha_ready = false;
            let mut changed = models.get_mut(k).is_some_and(|m| m.set_hidden(&hidden));
            if let Some(m) = models.get_mut(k) {
                changed |= m.set_transparent(&transparent);
                let ghost_changed = m.set_ghost(&ghost_values);
                // A failed Standard slot can withdraw the window during set_ghost.
                // A ready window with only cutout requests still has no Standard draws.
                alpha_ready = m.ghost_ready();
                if ghost_changed && !ghost_values.is_empty() {
                    let (fading, settling) = ghost_values.values().fold((0, 0), |(f, s), v| if v.0 < 1. { (f + 1, s) } else { (f, s + 1) });
                    let line = format!("roof_ghost window {k}: {fading} draws in the fade rows, {settling} settling (ready {}; D2R_ROOF_GHOST=0 = stand-in)", m.ghost_ready());
                    if self.said.insert(line.clone()) {
                        lines.push(line);
                    }
                }
                if m.set_highlight(&hl, warp_scalar) && !hl.is_empty() {
                    let line = format!(
                        "warp_highlight window {k}: {} doorway draws highlighted, {} by the composer fields (scalar {warp_scalar:.2}; D2R_WARP_HIGHLIGHT=0 off, D2R_WARP_COMPOSER=1 composer)",
                        hl.len(),
                        m.composer_draws()
                    );
                    if self.said.insert(line.clone()) {
                        lines.push(line);
                    }
                }
            }
            if let Some(a) = alpha.get_mut(k) {
                changed |= a.set_hidden(&hidden, &shadowless);
                sync_alpha_roof(&mut self.alpha_pending, k, alpha_ready, &alpha_values, |values| {
                    a.set_ghost(values);
                });
            } else if !self.alpha_pending.is_empty() {
                self.alpha_pending.remove(k);
            }
            if let Some(c) = casters.get_mut(k) {
                c.set_hidden(&shadowless);
            }
            if changed {
                let (standard, trans, at) = (
                    models.get(k).map_or(0, |m| m.hidden().len()),
                    models.get(k).map_or(0, |m| m.transparent_count()),
                    alpha.get(k).map_or(0, |a| a.hidden_count()),
                );
                let line = format!("roof window {k}: {} draws hidden ({standard} Standard, {trans} semi-transparent, {at} AlphaThreshold; inside {inside:?}; D2R_ROOF_FADE=0 / D2R_WALL_TRANSPARENT_PASS=0 off)", hidden.len());
                if self.said.insert(line.clone()) {
                    lines.push(line);
                }
            }
        }
        self.windows = windows;
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn placed(entities: BTreeMap<(String, String), Entity>) -> WindowState {
        WindowState {
            placed: entities.into_values().map(|entity| Placed { entity, slot: usize::MAX, wall: WallFade::OPAQUE }).collect(),
            quiet: false,
        }
    }
    #[test]
    fn alpha_roof_requests_exclude_walls_and_invalid_rows() {
        let rows = placed(entities(&[
            json!({"entity":"a", "fadeTarget":"roof"}),
            json!({"entity":"b", "fadeTarget":"roof", "wallTransparency":true}),
            json!({"entity":"c", "wallTransparency":true}),
        ]));
        let values = GhostRequests::from([
            (1, (CASTER_OPACITY_MIN, 1., 0)), (2, (0.5, 1., 1)), (3, (0.5, 1., 2)),
        ]);
        assert_eq!(alpha_roof_requests(&rows.placed, &values), GhostRequests::from([(1, values[&1])]));
        for invalid in [(0., 1., 0), (1., 1., 0), (f32::NAN, 1., 0), (0.5, f32::NAN, 0), (0.5, 1., 3)] {
            assert!(alpha_roof_requests(&rows.placed, &GhostRequests::from([(1, invalid)])).is_empty());
        }
    }

    #[test]
    fn alpha_roof_event_veto_removes_fade_and_settle_only_for_its_meshes() {
        let mut requests = GhostRequests::from([
            (1, (0.25, 1., 0)), (2, (1., 0.25, 1)), (3, (0.5, 1., 2)),
        ]);
        suppress_alpha_roof(&mut requests, &[1, 2, 4]);
        assert_eq!(requests, GhostRequests::from([(3, (0.5, 1., 2))]));
        suppress_alpha_roof(&mut requests, &[3]);
        assert!(requests.is_empty());
    }

    #[test]
    fn alpha_roof_withdrawal_clears_active_cutout_once() {
        let mut pending = BTreeSet::new();
        let fade = GhostRequests::from([(254, (0.5, 1., 0))]);
        let mut calls = Vec::new();
        // A ready alpha-only frame, then a Standard slot fails while the cutout still fades.
        for ready in [true, false, false] {
            sync_alpha_roof(&mut pending, "roof", ready, &fade, |v| calls.push(v.clone()));
        }
        assert_eq!(calls, [fade, GhostRequests::new()]);
        assert!(pending.is_empty());
    }

    #[test]
    fn alpha_roof_withdrawal_rejects_first_request() {
        let mut pending = BTreeSet::new();
        let fade = GhostRequests::from([(254, (0.5, 1., 0))]);
        sync_alpha_roof(&mut pending, "roof", false, &fade, |_| panic!("cutout admitted after withdrawal"));
        assert!(pending.is_empty());
    }

    #[test]
    fn alpha_roof_settling_remains_pending_until_clear() {
        let mut roof = RoofFade::default();
        let requests = GhostRequests::from([(254, (1., 0.5, 0))]);
        let mut calls = Vec::new();
        for values in [&requests, &requests, &GhostRequests::new(), &GhostRequests::new()] {
            sync_alpha_roof(&mut roof.alpha_pending, "roof", true, values, |v| calls.push(v.len()));
            assert_eq!(roof.alpha_pending("roof"), !values.is_empty());
            assert!(!roof.alpha_pending("other"));
        }
        assert_eq!(calls, [1, 1, 0]);
    }

    fn walls(rf: &RoofFade) -> Vec<WallFade> {
        rf.windows.values().flat_map(|w| w.placed.iter()).filter(|p| p.entity.wall_transparency).map(|p| p.wall).collect()
    }

    /// The draws of one placed fading entity group together; other draws are not records.
    #[test]
    fn fading_entities_from_bank_draws() {
        let w = json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [5., 0., 5., 1.]]);
        let draws = vec![
            json!({"entity": "walls", "world": w, "fadeTarget": "1870059252", "ghostShadows": false, "wallTransparency": true}),
            json!({"entity": "roof02", "world": w, "fadeTarget": "1870059252", "ghostShadows": false}),
            json!({"entity": "roof02", "world": w, "fadeTarget": "1870059252", "ghostShadows": false}),
            json!({"entity": "chimney", "world": w, "fadeTarget": "1870059252", "ghostShadows": true}),
        ];
        let e = entities(&draws);
        assert_eq!(e.len(), 3);
        let wall = &e[&("walls".to_owned(), w.to_string())];
        assert_eq!((wall.meshes.as_slice(), wall.wall_transparency), (&[1usize][..], true));
        let roof = &e[&("roof02".to_owned(), w.to_string())];
        assert_eq!((roof.meshes.as_slice(), roof.keep_shadow, roof.wall_transparency, roof.target.as_str()), (&[2usize, 3][..], false, false, "1870059252"));
        assert!(e[&("chimney".to_owned(), w.to_string())].keep_shadow);
    }

    /// A box-faded roof (Lut Gholein tavern `level02_01`, ghostShadows false) ramps its colour through the
    /// semi-transparent pass and leaves it at 0; a wall-transparency wall keeps its alpha floor without Wall2.
    #[test]
    fn fading_colour_ramps_and_hides_roofs() {
        let roof = Entity {
            target: "891859145".into(),
            meshes: vec![1, 2],
            keep_shadow: false,
            wall_transparency: false,
            pos: [313., 0., 102.],
            wall_tile: None,
        };
        assert_eq!(fading_colour(&roof, 1.0, false, true), None);
        assert_eq!(fading_colour(&roof, 0.5, false, true), Some(Some(0.5)));
        assert_eq!(fading_colour(&roof, 0.5, true, true), Some(Some(0.5)));
        // The fade rows take the fade itself (also 0, where the stand-in draws nothing).
        assert_eq!(fading_alpha(&roof, 0.0, false), 0.0);
        assert_eq!(fading_alpha(&roof, 0.25, true), 0.25);
        assert_eq!(fading_colour(&roof, 0.0, false, true), Some(None));
        assert_eq!(fading_colour(&roof, 0.5, false, false), Some(None));
        let wall = Entity { wall_transparency: true, ..roof.clone() };
        assert_eq!(fading_colour(&wall, 0.0, false, true), Some(Some(WALL_TRANSPARENT_ALPHA)));
        let standalone = Entity { target: String::new(), ..wall };
        assert_eq!(fading_colour(&standalone, 0.0, false, true), Some(Some(STANDALONE_WALL_ALPHA)));
    }

    /// Check both directional caster queries, including the opacity cutoff and keep-shadow flags.
    #[test]
    fn directional_caster_selection_follows_the_issuer() {
        let whole = |v: f32| DirectionalCaster { key: Some(v), character: Some(v) };
        let none = DirectionalCaster { key: None, character: None };
        // Special query: a FadeTarget part casts a whole key shadow at any fade, never the S270 state.
        for (w, c0, c1) in [(0u16, 1., 1.), (0, 1., 0.), (0, 0.5, 0.25), (1, 0., 0.), (0x10, 0., 0.)] {
            assert_eq!(directional_caster(true, w, c0, c1), DirectionalCaster { key: Some(1.0), character: None });
        }
        // Regular query: opacity min(ch0, ch1); the rewrite drops both shadow keys below 1 without keep-shadow.
        assert_eq!(directional_caster(false, 0, 1., 1.), whole(1.));
        assert_eq!(directional_caster(false, 0, 1., 0.5), none);
        assert_eq!(directional_caster(false, 1, 1., 0.5), whole(0.5));
        assert_eq!(directional_caster(false, 1, 0.25, 0.5), whole(0.25));
        // Keep-shadow is bit 1 instead of bit 0 when word24 bit 2 is set.
        assert_eq!(directional_caster(false, 0x4 | 1, 1., 0.5), none);
        assert_eq!(directional_caster(false, 0x4 | 2, 1., 0.5), whole(0.5));
        // Early-out below 2^-23 even with keep-shadow.
        assert_eq!(directional_caster(false, 1, 0., 1.), none);
        assert_eq!(directional_caster(false, 1, CASTER_OPACITY_MIN, 1.), whole(CASTER_OPACITY_MIN));
        // Caster-opacity bit 0x10 (wall transparency ORs 0x11): whole at any fade.
        assert_eq!(directional_caster(false, 0x11, 0.35, 1.), whole(1.));
        assert_eq!(directional_caster(false, 0x10, 0., 0.), whole(1.));
    }

    /// The Lut Gholein tavern roof (`level02_01`, FadeTarget 891859145, ghostShadows false) keeps
    /// its key caster through the whole box fade; the earlier rule (diagnostic) drops it.
    #[test]
    fn fading_roofs_and_walls_keep_their_key_casters() {
        let roof = Entity {
            target: "891859145".into(),
            meshes: vec![1, 2],
            keep_shadow: false,
            wall_transparency: false,
            pos: [313., 0., 102.],
            wall_tile: None,
        };
        for fade in [0.0, 0.5, 0.999] {
            for wall2 in [false, true] {
                assert!(!fading_shadowless(&roof, fade, 1., wall2, true), "fade {fade} wall2 {wall2}");
                assert!(fading_shadowless(&roof, fade, 1., wall2, false), "diagnostic fade {fade} wall2 {wall2}");
            }
        }
        // A standalone wall-transparency wall (no FadeTarget, regular query): word24 0x11 while it fades.
        let wall = Entity { target: String::new(), wall_transparency: true, ..roof.clone() };
        assert!(!fading_shadowless(&wall, 1., 0.35, true, true));
        assert!(!fading_shadowless(&wall, 1., 0.0, true, true));
        // A regular-query part fading without keep-shadow or the wall bit loses its casters.
        let plain = Entity { target: String::new(), wall_transparency: false, ..roof.clone() };
        assert!(fading_shadowless(&plain, 0.5, 1., true, true));
        assert!(!fading_shadowless(&Entity { keep_shadow: true, ..plain }, 0.5, 1., true, true));
    }

    #[test]
    fn wall2_fades_a_whole_wall_from_inside_only() {
        // Synthetic chamber (d2r-map fixture, not game data): logical 8x8 preset at tile (100, 200), a closed
        // chamber at tiles 102..106; its south wall row y = 206. Wall entities: three pieces of that wall, linked
        // and unlinked (floor(world / 10)), and one piece of a far wall outside the 20x20 window.
        let mut regions = d2r_map::generation::wall2_regions::fixture::chamber_regions([100, 200]);
        regions.wall_alpha = Some(0.5); // the installed transparentWallAlpha
        let w = |x: f32, z: f32| json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, 0., z, 1.]]);
        let draws = vec![
            json!({"entity": "wall_a", "world": w(1., 0.), "wallTransparency": true, "wallTile": [103, 206]}),
            json!({"entity": "wall_b", "world": w(1045., 2065.), "wallTransparency": true}),
            json!({"entity": "wall_c", "world": w(1., 0.), "wallTransparency": true, "wallTile": [105, 206]}),
            json!({"entity": "roof", "world": w(1045., 2045.), "fadeTarget": "7"}),
        ];
        let e = entities(&draws);
        assert_eq!(e[&("wall_a".to_owned(), w(1., 0.).to_string())].wall_cell(), [103, 206]);
        assert_eq!(e[&("wall_b".to_owned(), w(1045., 2065.).to_string())].wall_cell(), [104, 206]);
        let mut rf = RoofFade::default();
        rf.windows.insert("w0".to_owned(), placed(e));
        let below = |rf: &RoofFade| walls(rf).iter().filter(|v| v.value < 1.).count();
        // In front of the chamber (outside, south): nothing fades however close the hero stands.
        rf.step_walls(Some(&regions), [1045., 0., 2075.], 1.);
        assert_eq!(below(&rf), 0, "standing in front of a wall keeps every piece opaque");
        // Inside the chamber: all three pieces of the south wall fade together over 0.5 s to transparentWallAlpha.
        rf.step_walls(Some(&regions), [1045., 0., 2045.], 0.25);
        assert_eq!(below(&rf), 3, "the whole wall fades, not single elements");
        assert!(walls(&rf).iter().all(|v| (v.value - 0.75).abs() < 1e-4 && v.target == 0.5));
        rf.step_walls(Some(&regions), [1045., 0., 2045.], 1.);
        assert!(walls(&rf).iter().all(|v| (v.value - 0.5).abs() < 1e-6));
        // Leaving again: back to 1 over 0.5 s.
        rf.step_walls(Some(&regions), [1045., 0., 2075.], 0.25);
        assert!(walls(&rf).iter().all(|v| v.target == 1. && (v.value - 0.75).abs() < 1e-4));
        rf.step_walls(Some(&regions), [1045., 0., 2075.], 1.);
        assert_eq!(below(&rf), 0);
        // Leaving the 20x20 occlusion window while faded also restores opacity instead of staying stuck faded.
        rf.step_walls(Some(&regions), [1045., 0., 2045.], 1.);
        assert_eq!(below(&rf), 3);
        rf.step_walls(Some(&regions), [1045., 0., 1955.], 1.);
        assert_eq!(below(&rf), 0, "walls outside the 20x20 window return to opaque");
        // The roof (no WallTransparency) has no Wall2 state.
        assert_eq!(walls(&rf).len(), 3);
    }

    #[test]
    fn statue_head_pop_group_turns_and_resets_live() {
        let mk_world = |x: f32, z: f32| json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, 0., z, 1.]]);
        let draws = vec![
            json!({"entity": "statue01_frontleft_neutral", "world": mk_world(105.4, 135.3), "dataEventPopGroup": 1, "visibleOnEvent": false}),
            json!({"entity": "statue01_frontleft_turned", "world": mk_world(105.4, 135.3), "dataEventPopGroup": 1, "visibleOnEvent": true}),
            json!({"entity": "statue01_midleft_neutral", "world": mk_world(105.4, 115.2), "dataEventPopGroup": 2, "visibleOnEvent": false}),
            json!({"entity": "statue01_midleft_turned", "world": mk_world(105.4, 115.2), "dataEventPopGroup": 2, "visibleOnEvent": true}),
        ];
        let mut rf = RoofFade::default();
        rf.events.insert("w0".to_owned(), data_events(&draws));
        assert_eq!(rf.events["w0"].len(), 4);
        let rows = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut alpha = BTreeMap::new();
        let mut casters = BTreeMap::new();
        // Far south of front pair (z=160): neither pair triggered.
        rf.frame(&rows, &[], [120., 0., 160.], [150., 60., 190.], 0.016, &mut models, &mut alpha, &mut casters);
        assert!(!rf.triggered_groups.contains(&1) && !rf.triggered_groups.contains(&2));
        // Walk up to front pair (z=135): only popGroup 1 turns, popGroup 2 (20 HD north) stays neutral!
        rf.frame(&rows, &[], [120., 0., 135.], [150., 60., 165.], 0.016, &mut models, &mut alpha, &mut casters);
        assert!(rf.triggered_groups.contains(&1) && !rf.triggered_groups.contains(&2));
        // Walk up to mid pair (z=115): both 1 and 2 turned.
        rf.frame(&rows, &[], [120., 0., 115.], [150., 60., 145.], 0.016, &mut models, &mut alpha, &mut casters);
        assert!(rf.triggered_groups.contains(&1) && rf.triggered_groups.contains(&2));
        // Walk back south past front pair (z=150): both reset cleanly to neutral!
        rf.frame(&rows, &[], [120., 0., 150.], [150., 60., 180.], 0.016, &mut models, &mut alpha, &mut casters);
        assert!(!rf.triggered_groups.contains(&1) && !rf.triggered_groups.contains(&2));
    }

    #[test]
    fn named_data_event_hides_tal_rasha_wall_when_triggered() {
        let mk_world = |x: f32, z: f32| json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, 0., z, 1.]]);
        let draws = vec![
            json!({
                "entity": "painted_wall_wide01_01",
                "world": mk_world(79.66, 30.26),
                "dataEventPopGroup": -1,
                "dataEventName": "TalRashaDoorCreated",
                "visibleOnEvent": false
            }),
        ];
        let parsed = data_events(&draws);
        assert_eq!(parsed.len(), 1);
        let ev = parsed.values().next().unwrap();
        assert_eq!(ev.pop_group, -1);
        assert_eq!(ev.event_name.as_deref(), Some("TalRashaDoorCreated"));
        assert!(!ev.visible_on_event);
        assert_eq!(ev.meshes, vec![1]);

        let mut rf = RoofFade::default();
        rf.events.insert("w0".to_owned(), parsed);
        let is_visible = |rf: &RoofFade| {
            let e = rf.events["w0"].values().next().unwrap();
            let triggered = (e.pop_group > 0 && rf.triggered_groups.contains(&e.pop_group))
                || e.event_name.as_deref().is_some_and(|n| rf.triggered_events.contains(n));
            if triggered { e.visible_on_event } else { !e.visible_on_event }
        };
        assert!(is_visible(&rf), "sealed tomb wall must be visible before TalRashaDoorCreated");
        rf.trigger_data_event("TalRashaDoorCreated");
        assert!(!is_visible(&rf), "sealed tomb wall must hide once TalRashaDoorCreated fires");
        rf.reset_tracking();
        assert!(is_visible(&rf), "reset_tracking clears triggered named events on level change");
    }

    #[test]
    fn warp_doorway_highlight_selects_only_doorway_mesh() {
        let mk = |entity: &str, source: &str, x: f32, z: f32, floor: bool| {
            json!({
                "entity": entity,
                "source": source,
                "floorModel": floor,
                "world": [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, 0., z, 1.]]
            })
        };
        let draws = vec![
            mk("terrain", "data/hd/env/preset/act1/caves/cavedr1/terrain.model", 0.0, 0.0, false),
            mk("entrance01_01", "data/hd/env/model/act1/caves/entrance01.model", 19.5, 61.5, true),
            mk("rock_small01_08", "data/hd/env/model/act1/caves/rock_small01.model", 23.2, 57.6, true),
            mk("stairs03_01", "data/hd/env/model/act1/catacomb/stairs03.model", 146.0, 150.0, false),
            mk("skull01_05", "data/hd/env/model/act2/sewer/skull01.model", 148.0, 151.0, true),
            mk("entrance_cliff_structure01_01", "data/hd/env/model/expansion/icecave/entrance_cliff_structure01.model", 343.8, 309.2, true),
        ];
        let wd = warp_draws(&draws);
        // Cave entrance warp at (20, 62): highlights ONLY mesh 2 (`entrance01_01`), NOT rock/terrain!
        assert_eq!(select_warp_highlight_meshes(&wd, [20.0, 62.0]), BTreeSet::from([2usize]));
        // Catacombs stairs at (146, 150): highlights ONLY mesh 4 (`stairs03_01`), NOT nearby skull!
        assert_eq!(select_warp_highlight_meshes(&wd, [146.0, 150.0]), BTreeSet::from([4usize]));
        // Act V Ice Cave entrance at (344, 309): highlights ONLY mesh 6 (`entrance_cliff_structure01_01`)!
        assert_eq!(select_warp_highlight_meshes(&wd, [344.0, 309.0]), BTreeSet::from([6usize]));
        // Far away from any doorway: highlights nothing!
        assert!(select_warp_highlight_meshes(&wd, [900.0, 900.0]).is_empty());
    }

    #[test]
    fn warp_hover_expires_on_session_clock_wrap_and_clears_idempotently() {
        clear_warp_hover();
        hover_warp_live([10.0, 20.0], None, 120.0);
        assert_eq!(active_warp_hover([100.0, 0.0, 200.0], 121.0), Some([110.0, 220.0]));
        // World clock restarted at 0.0 in the next session: stale timestamp must not match.
        assert_eq!(active_warp_hover([100.0, 0.0, 200.0], 0.5), None);
        clear_warp_hover();
        clear_warp_hover();
        assert_eq!(active_warp_hover([100.0, 0.0, 200.0], 121.0), None);
    }

    #[test]
    fn roof_walk_enter_and_exit_fade_smoothly_and_settle() {
        let mut rf = RoofFade::default();
        let roof = rf.set.place("1870059252");
        let rows = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut alpha = BTreeMap::new();
        let mut casters = BTreeMap::new();
        // Start outside at [100, 0, 100].
        rf.frame(&rows, &[], [100., 0., 100.], [150., 60., 150.], 0.016, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof).unwrap().instance_fade(), 1.0);
        // Walk slowly under the roof (2 HD step in 0.1 s = 20 HD/s -> smooth 0.5 s ramp, NOT teleport).
        rf.frame(&rows, &["1870059252"], [102., 0., 100.], [152., 60., 150.], 0.1, &mut models, &mut alpha, &mut casters);
        assert!((rf.set.get(roof).unwrap().instance_fade() - 0.8).abs() < 1e-4);
        rf.frame(&rows, &["1870059252"], [104., 0., 100.], [154., 60., 150.], 0.15, &mut models, &mut alpha, &mut casters);
        assert!((rf.set.get(roof).unwrap().instance_fade() - 0.5).abs() < 1e-4);
        rf.frame(&rows, &["1870059252"], [106., 0., 100.], [156., 60., 150.], 0.25, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof).unwrap().instance_fade(), 0.0);
        // Walk back outside: smoothly restores over 0.5 s and runs the 0.4 s AO settle ramp.
        rf.frame(&rows, &[], [108., 0., 100.], [158., 60., 150.], 0.25, &mut models, &mut alpha, &mut casters);
        assert!((rf.set.get(roof).unwrap().instance_fade() - 0.5).abs() < 1e-4);
        rf.frame(&rows, &[], [110., 0., 100.], [160., 60., 150.], 0.25, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof).unwrap().instance_fade(), 1.0);
        assert!(rf.set.get(roof).unwrap().ao_weight() < 1.0, "AO settle starts upon returning to opaque");
        rf.frame(&rows, &[], [112., 0., 100.], [162., 60., 150.], 0.4, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof).unwrap().ao_weight(), 1.0);
    }

    #[test]
    fn teleport_into_roofed_room_fades_immediately_without_opaque_frame() {
        assert!(!is_teleport_jump([0., 0., 0.], [1.0, 0., 0.], 0.016));
        assert!(!is_teleport_jump([0., 0., 0.], [30.0, 0., 0.], 0.25), "120 HD/s stays smooth");
        assert!(is_teleport_jump([0., 0., 0.], [25.0, 0., 0.], 0.016), "Sorceress Teleport / Enigma / Blade Warp");
        assert!(is_teleport_jump([0., 0., 0.], [15.0, 0., 0.], 0.0), "zero-dt teleport jump");

        let mut rf = RoofFade::default();
        let (roof_a, roof_b) = (rf.set.place("891859145"), rf.set.place("124612289"));
        let rows = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut alpha = BTreeMap::new();
        let mut casters = BTreeMap::new();
        // Hero starts outside in town.
        rf.frame(&rows, &[], [100., 0., 100.], [150., 60., 150.], 0.016, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof_a).unwrap().instance_fade(), 1.0);
        // Teleport directly inside roof_a (even with dt = 0.0): roof immediately clears to 0.0.
        rf.frame(&rows, &["891859145"], [160., 0., 140.], [210., 60., 190.], 0.0, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof_a).unwrap().instance_fade(), 0.0, "teleported-into roof must not block hero");
        assert_eq!(rf.set.get(roof_b).unwrap().instance_fade(), 1.0, "unrelated roof stays opaque");
        // Teleport directly from roof_a into roof_b: roof_a restores cleanly while roof_b clears immediately.
        rf.frame(&rows, &["124612289"], [320., 12., 260.], [370., 72., 310.], 0.016, &mut models, &mut alpha, &mut casters);
        assert_eq!(rf.set.get(roof_a).unwrap().instance_fade(), 1.0, "vacated roof restores cleanly");
        assert_eq!(rf.set.get(roof_b).unwrap().instance_fade(), 0.0, "destination roof clears immediately");
        // Walk back outside from roof_b: smoothly restores over 0.5 s.
        rf.frame(&rows, &[], [321., 12., 261.], [371., 72., 311.], 0.25, &mut models, &mut alpha, &mut casters);
        assert!((rf.set.get(roof_b).unwrap().instance_fade() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn wall_cutaway_restores_on_shadow_exit_teleport_and_unhover() {
        let mut regions = d2r_map::generation::wall2_regions::fixture::chamber_regions([100, 200]);
        regions.wall_alpha = Some(0.5);
        let w = |x: f32, z: f32| json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, 0., z, 1.]]);
        let draws = vec![
            json!({"entity": "south_wall", "world": w(1045., 2065.), "wallTransparency": true}),
            json!({"entity": "east_wall", "world": w(1065., 2045.), "wallTransparency": true}),
        ];
        let mut rf = RoofFade::default();
        rf.windows.insert("w0".to_owned(), placed(entities(&draws)));
        let alpha_of = |rf: &RoofFade, name: &str| {
            let at = entities(&draws).keys().position(|k| k.0 == name).unwrap();
            rf.windows["w0"].placed[at].wall.value
        };
        // Hero outside south of chamber: both south and east walls stay opaque.
        rf.step_walls(Some(&regions), [1045., 0., 2085.], 1.0);
        assert_eq!(alpha_of(&rf, "south_wall"), 1.0);
        assert_eq!(alpha_of(&rf, "east_wall"), 1.0);
        // Hover a monster / track a party member inside the chamber behind south & east walls: cutaway activates.
        rf.set_extra_subjects(&[[1045., 0., 2045.]]);
        rf.step_walls(Some(&regions), [1045., 0., 2085.], 0.5);
        assert_eq!(alpha_of(&rf, "south_wall"), 0.5);
        assert_eq!(alpha_of(&rf, "east_wall"), 0.5);
        // Clear hover / party member leaves shadow: cutaway smoothly restores to opaque.
        rf.clear_extra_subjects();
        rf.step_walls(Some(&regions), [1045., 0., 2085.], 0.25);
        assert!((alpha_of(&rf, "south_wall") - 0.75).abs() < 1e-4);
        rf.step_walls(Some(&regions), [1045., 0., 2085.], 0.25);
        assert_eq!(alpha_of(&rf, "south_wall"), 1.0);
        assert_eq!(alpha_of(&rf, "east_wall"), 1.0);
        // Distant subject (> 14 tiles away) never cuts away walls in an unrelated room.
        rf.set_extra_subjects(&[[1045., 0., 2045.]]);
        rf.step_walls(Some(&regions), [1245., 0., 2085.], 1.0);
        assert_eq!(alpha_of(&rf, "south_wall"), 1.0);
        rf.clear_extra_subjects();
        // Teleport directly into chamber: instant cutaway; teleport out: instant restoration.
        rf.step_walls_with_snap(Some(&regions), [1045., 0., 2045.], 0.0, true);
        assert_eq!(alpha_of(&rf, "south_wall"), 0.5);
        assert_eq!(alpha_of(&rf, "east_wall"), 0.5);
        rf.step_walls_with_snap(Some(&regions), [1045., 0., 2085.], 0.0, true);
        assert_eq!(alpha_of(&rf, "south_wall"), 1.0);
        assert_eq!(alpha_of(&rf, "east_wall"), 1.0);
    }

    #[test]
    fn perspective_and_zoom_sightline_occlusion_rays() {
        use crate::camera::{foot_projection_mode, pose, zoom};
        use crate::map_viewer::ORIGINAL_MODE1_DISTANCE;

        let focus = [100.0, 0.0, 200.0];
        let cam = pose(focus, ORIGINAL_MODE1_DISTANCE);
        let view = cam.view();
        let p_ortho_1x = foot_projection_mode(1920., 1080., ORIGINAL_MODE1_DISTANCE, false, 1.0);
        let p_ortho_zoom = foot_projection_mode(1920., 1080., ORIGINAL_MODE1_DISTANCE, false, zoom::ZOOM_TO);
        let p_persp_1x = foot_projection_mode(1920., 1080., ORIGINAL_MODE1_DISTANCE, true, 1.0);
        let p_persp_zoom = foot_projection_mode(1920., 1080., ORIGINAL_MODE1_DISTANCE, true, zoom::ZOOM_TO);
        let p_persp_ultra = foot_projection_mode(2560., 1080., ORIGINAL_MODE1_DISTANCE, true, 1.0);

        // Front wall 14 HD toward camera along (+X, +Z) occludes hero in ALL 5 projection modes.
        let front_wall = [focus[0] + 10.0, 0.0, focus[2] + 10.0];
        // Rear wall behind hero along (-X, -Z) never occludes in ANY projection mode.
        let rear_wall = [focus[0] - 15.0, 0.0, focus[2] - 15.0];
        // Far-side wall laterally outside corridor never occludes in ANY projection mode.
        let side_wall = [focus[0] + 35.0, 0.0, focus[2] - 25.0];

        for (label, proj) in [
            ("ortho 1x", &p_ortho_1x),
            ("ortho zoom", &p_ortho_zoom),
            ("persp 1x", &p_persp_1x),
            ("persp zoom", &p_persp_zoom),
            ("persp 21:9", &p_persp_ultra),
        ] {
            assert!(
                sightline_wall_occludes(front_wall, focus, &view, proj, SightlineEnvelope::DEFAULT),
                "{label}: front wall must occlude hero"
            );
            assert!(
                !sightline_wall_occludes(rear_wall, focus, &view, proj, SightlineEnvelope::DEFAULT),
                "{label}: rear wall must stay opaque"
            );
            assert!(
                !sightline_wall_occludes(side_wall, focus, &view, proj, SightlineEnvelope::DEFAULT),
                "{label}: lateral wall outside sightline must stay opaque"
            );
        }

        // Zoom invariance: 1x and 2.25x produce identical world-space ray offsets for both Orthographic and Perspective.
        let off_o1 = sightline_ray_offset(front_wall, focus, &view, &p_ortho_1x).unwrap();
        let off_oz = sightline_ray_offset(front_wall, focus, &view, &p_ortho_zoom).unwrap();
        let off_p1 = sightline_ray_offset(front_wall, focus, &view, &p_persp_1x).unwrap();
        let off_pz = sightline_ray_offset(front_wall, focus, &view, &p_persp_zoom).unwrap();
        let off_pu = sightline_ray_offset(front_wall, focus, &view, &p_persp_ultra).unwrap();
        for i in 0..3 {
            assert!((off_o1[i] - off_oz[i]).abs() < 1e-4, "ortho zoom invariance axis {i}");
            assert!((off_p1[i] - off_pz[i]).abs() < 1e-4, "persp zoom invariance axis {i}");
            assert!((off_p1[i] - off_pu[i]).abs() < 1e-4, "persp aspect invariance axis {i}");
        }

        // Perspective ray convergence on an off-center target (side panel / party member / hovered monster):
        // Place target 40 HD to screen-left and a wall 20 HD closer to the camera along the parallel ortho axis.
        // Under Orthographic the wall sits squarely on the parallel ray (`ray_dx == 0`); under Perspective the
        // converging ray from `eye` to `off_target` shifts inward toward camera center so `ray_dx < 0`.
        let r = cam.right();
        let f = cam.forward();
        let off_target = [focus[0] - r[0] * 40.0, focus[1], focus[2] - r[2] * 40.0];
        let ortho_aligned_wall = [off_target[0] - f[0] * 25.0, off_target[1] - f[1] * 25.0, off_target[2] - f[2] * 25.0];
        let ray_ortho = sightline_ray_offset(ortho_aligned_wall, off_target, &view, &p_ortho_1x).unwrap();
        let ray_persp = sightline_ray_offset(ortho_aligned_wall, off_target, &view, &p_persp_1x).unwrap();
        assert!(ray_ortho[0].abs() < 1e-3, "ortho ray is parallel: {ray_ortho:?}");
        assert!(ray_persp[0] < -0.5, "perspective ray converges inward toward eye: {ray_persp:?}");
        // A point on the true eye -> off_target line hits `ray_dx == 0` in Perspective!
        let t = 25.0 / ORIGINAL_MODE1_DISTANCE;
        let persp_aligned_wall = [
            off_target[0] + (cam.eye[0] - off_target[0]) * t,
            off_target[1] + (cam.eye[1] - off_target[1]) * t,
            off_target[2] + (cam.eye[2] - off_target[2]) * t,
        ];
        let ray_persp_hit = sightline_ray_offset(persp_aligned_wall, off_target, &view, &p_persp_1x).unwrap();
        assert!(ray_persp_hit[0].abs() < 1e-3 && ray_persp_hit[1].abs() < 1e-3, "true perspective ray hits zero offset: {ray_persp_hit:?}");
    }

    #[test]
    fn fully_faded_roof_early_outs_ghost_pass_at_opacity_min() {
        let roof = Entity {
            target: "891859145".into(),
            meshes: vec![1, 2],
            keep_shadow: false,
            wall_transparency: false,
            pos: [313., 0., 102.],
            wall_tile: None,
        };
        // At fade = 0.0: fading_colour still hides it from opaque passes, fading_alpha is below CASTER_OPACITY_MIN
        // (early-out from ghost OIT / dither passes), and slice-0 key shadow caster stays enabled.
        assert_eq!(fading_colour(&roof, 0.0, true, true), Some(None));
        assert!(fading_alpha(&roof, 0.0, true) < CASTER_OPACITY_MIN);
        assert!(!fading_shadowless(&roof, 0.0, 1.0, true, true));
        // Mid-fade at 0.5: emitted to ghost OIT passes.
        assert!(fading_alpha(&roof, 0.5, true) >= CASTER_OPACITY_MIN);
    }

    #[test]
    fn foliage_of_a_roof_hides_with_it() {
        let w = json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [240., 0., 80., 1.]]);
        let draws = [
            json!({"entity": "tree", "world": w}),
            json!({"entity": "level02_01", "world": w, "fadeTarget": "891859145", "ghostShadows": false}),
            json!({"entity": "ivy", "world": w, "wallTransparency": true, "ghostShadows": false}),
            json!({"entity": "level02_01", "world": w, "fadeTarget": "891859145", "ghostShadows": false}),
        ];
        assert!(foliage_entities(&draws[..1]).is_empty());
        let mut rf = RoofFade::default();
        let foliage = foliage_entities(&draws);
        for e in foliage.values() {
            assert!(!fading_shadowless(e, 0., 1., true, true));
        }
        rf.bind_window("w0", BTreeMap::new(), foliage, &[], false);
        let hidden = |rf: &RoofFade| rf.hidden_foliage().map(|(k, h)| (k.to_owned(), h)).collect::<Vec<_>>();
        assert_eq!(hidden(&rf), [("w0".to_owned(), BTreeSet::new())]);
        assert!(rf.foliage_ghost("w0").is_empty());
        rf.set.frame(&["891859145"], 0.1);
        assert_eq!(hidden(&rf), [("w0".to_owned(), BTreeSet::from([1, 3]))]);
        let ghost = rf.foliage_ghost("w0");
        assert_eq!(ghost.keys().copied().collect::<Vec<_>>(), [1, 3]);
        assert!(ghost.values().all(|v| v.0 > 0. && v.0 < 1. && v.2 == 0));
        rf.set.frame(&[], 1.);
        assert_eq!(hidden(&rf), [("w0".to_owned(), BTreeSet::new())]);
    }
}
