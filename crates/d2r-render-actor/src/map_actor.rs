//! One installed Diablo actor in the map host's original Standard668 pass.
//!
//! Inputs are the installed originals only: `data/hd/character/enemy/diablo.json`
//! (entity, variant `lit`), its skeleton, the state-machine clip of the cast and
//! the torso model/textures. The clip is sampled with `pose_original`; vertices
//! are skinned on the CPU with the original mesh palettes (linear blend of the
//! original skin matrices, the same products the skin bridge checks) and
//! re-encoded to the original raw20 declaration that `vs_models_v` 86f4e86f
//! decodes (SNORM16 xyz * exp2(13 w); SNORM8 normal/tangent; half UV).
//!
//! Lighting: one current SourceBank bank per frame from the map environment's
//! canonical setter (`MapEnvironment::bank_unit`, unit-light flag on) over a
//! donor source bank of the window that contains the actor; root 0 carries the
//! actor's own world rows and tangent sign. Environment images 34/35/37 are the
//! donor window's; images 10/11/12 are Diablo's own original textures.
//! The player actor's bank comes from `map_player::player_bank` instead
//! (original player mask 5: CB1 directional set 1, character adjustment CB2[18]/[19], no
//! unit light on the player itself); model instances keep the unit-light setter.
//!
//! Substitutions (labelled in every receipt, never presented as native):
//! - PS: Standard `ps_models_p` 7a396f77 instead of Diablo's own material
//!   permutation (VariantMaterial, models_p key 8/56 per request-proof);
//! - VS: static `vs_models_v` key 0 on CPU-skinned vertices instead of the
//!   skinned key-4 permutation;
//! - no tint (ktint) maps; the slice-0 caster is drawn when bound (map_actor_shadow).
use crate::map_standard::{BindingKind, StandardPipeline};
use crate::map_terrain::{BANK_BYTES, BankRing};
use crate::{Error, Result, need};
use crate::actor_mips::{ActorTexturePayload, LoadedTexture};
use d2r_assets::{
    actor::{ActorDefinition, bone_palette, diagnostic_lod_path, read_actor_definition},
    gr2::Reader,
    model::{TextureMaps, read_model},
    source::AssetSource,
    texture::{Format, Texture},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Always face the cast target (even on run-casts) and
/// do not let stale `(at - prev)` run movement overwrite cast/attack facing on the same or action frames.
/// `D2R_CAST_FACE_FIX=0` restores previous behavior.
pub fn cast_face_fix_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAST_FACE_FIX").map_or(true, |v| v.trim() != "0"))
}

#[path = "map_zombie_neck.rs"]
mod zombie_neck;
#[path = "map_actor_emissive.rs"]
pub mod emissive;
#[path = "map_actor_threshold.rs"]
pub mod threshold;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map actor: {}", s.to_string()))
}

pub const DIABLO_ENTITY: &str = "data/hd/character/enemy/diablo.json";
/// `ActorSet::variant` label of a selectable set.
pub const SELECTABLE_LABEL: &str = "appearance:selectable";
/// `D2R_S1_OBJFX=0` turns the skill1 timeline effects of the Druid summons and
/// wereforms off.
pub const S1_OBJFX_OFF_ENV: &str = "D2R_S1_OBJFX";
pub fn s1_objfx_on() -> bool {
    !std::env::var(S1_OBJFX_OFF_ENV).is_ok_and(|v| v.trim() == "0")
}
/// Summon units whose skill1 `SpawnObjectEffect` targets their drawn torso (installed combined.timelines): its skinned
/// meshes are also kept as object-effect context meshes.
pub const S1_DRAWN_CONTEXT: [&str; 3] =
    ["data/hd/character/enemy/druidbear.json", "data/hd/character/enemy/spiritwolf.json", "data/hd/character/enemy/druidhawk.json"];
/// Keep object-effect context meshes for connected actors, including meshes also drawn by the actor.
pub fn objfx_context_on() -> bool {
    !std::env::var("D2R_OBJFX_CONTEXT").is_ok_and(|v| v.trim() == "0")
}
/// Standard material maps of the qualified pair (packet.rs Family::Bank order).
pub const ACTOR_MAPS: [(u32, &str); 3] = [(10, "AlbedoTexture"), (11, "NormalTexture"), (12, "ORMTexture")];
pub const SUBSTITUTIONS: [&str; 4] = [
    "PS Standard ps_models_p 7a396f77 instead of the actor's own VariantMaterial permutation (Diablo: models_p key 8/56; others not determined)",
    "VS static vs_models_v key 0 (86f4e86f) on CPU-skinned vertices instead of skinned key 4 (62ab1cfb)",
    "no shadow caster for the actor",
    "tint (ktint) maps not bound",
];

/// Keep the frontend body loader and the held-item and armor passes on the same setting.
pub fn frontend_item_tint_enabled() -> bool {
    std::env::var("D2R_FE_ITEM_TINT").map_or(true, |v| v.trim() != "0")
}

// Frontend looks share geometry across color changes. Only the six UnitParts
// consumed by body_groups can use the armor tint pass.
fn loads_worn_mask(variant: &str, part: &str, frontend_tint: bool) -> bool {
    matches!(variant, "others" | "equip")
        || (frontend_tint && variant == "frontend" && matches!(part, "torso" | "legs" | "rarm" | "larm" | "special1" | "special2"))
}

/// Add the material's declared colour mask to the same immutable texture payload as its other maps.
fn load_worn_mask(source: &mut dyn AssetSource, maps: &TextureMaps, textures: &mut Vec<LoadedTexture>, unavailable: &mut std::collections::BTreeSet<String>) -> bool {
    let Some(path) = maps.get("MaskTexture") else { return false };
    if textures.iter().any(|entry| entry.path() == path) {
        return true;
    }
    if unavailable.contains(path) {
        return false;
    }
    let mask = source.read(path).map_err(Error::from).and_then(|bytes| LoadedTexture::decode(path.clone(), &bytes));
    match mask {
        Ok(mask) => { textures.push(mask); true }
        Err(e) => {
            unavailable.insert(path.clone());
            eprintln!("equip worn mask {path} unavailable ({e})");
            false
        }
    }
}

/// One drawable material group of a posed mesh.
#[derive(Clone)]
pub struct ActorGroup {
    pub first_index: u32,
    pub index_count: u32,
    pub material_name: String,
    pub maps: TextureMaps,
    /// camp ember: the group material's 16-byte scalar block as the original loader leaves it
    /// (`d2r_map` `model_import::scalar_block`: word 3 = `EmissiveIntensity`), bound as PS b4 (root 18)
    /// when nonzero. Zero = the donor bank's root 18 (zeroed by the window producer), as before.
    /// Filled from the installed material by the preview or model instance loader.
    pub block: [u32; 4],
    /// Secondary alpha-threshold pass metadata (`SecondaryAlphaThresholdEnabled != 0`), if any.
    pub threshold: Option<threshold::ThresholdSpec>,
}
/// One posed, re-encoded mesh (whole original vertex/index arrays).
pub struct ActorMesh {
    pub name: String,
    pub raw20: Vec<u8>,
    pub indices: std::sync::Arc<Vec<u32>>,
    pub groups: std::sync::Arc<Vec<ActorGroup>>,
}
pub struct ActorPose {
    pub meshes: Vec<ActorMesh>,
    pub textures: std::sync::Arc<ActorTexturePayload>,
    /// Entity root rotation override (x, y, z, w), applied in the world matrix.
    pub root_rotation: [f32; 4],
    pub receipt: std::sync::Arc<Value>,
}

fn snorm16(b: &[u8], i: usize) -> f32 {
    (i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as f32 / 32767.).max(-1.)
}
fn snorm8(b: u8) -> f32 {
    (b as i8 as f32 / 127.).max(-1.)
}
/// Threads that skin the player meshes per frame (`skin_into`). Default 1. CPU test
/// (iter profile, low process priority): under concurrent builds 4 scoped threads per frame took
/// 28 ms against 4.7 ms on one; on a quieter host 1.7 ms against 2.6 ms. The gain depends on
/// host load, so the default stays 1 until a GPU-run A/B; `D2R_SKIN_THREADS=n` (diagnostic,
/// 1..=8) sets it.
pub const SKIN_THREADS: usize = 1;
fn skin_threads() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("D2R_SKIN_THREADS").ok().and_then(|v| v.parse().ok()).filter(|n| (1..=8).contains(n)).unwrap_or(SKIN_THREADS))
}

/// loadperf Report 72: bit-identical fast path for `skin_mesh` (1-bone rigid bypass, 12-float
/// active-row blend skipping unused column 3, single 20-byte vertex write).
/// `D2R_SKIN_MESH_FAST=0` restores the original 16-float loop.
fn skin_mesh_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SKIN_MESH_FAST").map_or(true, |v| v.trim() != "0"))
}

#[inline(always)]
fn skin_blend_12(m: &[f32; 12], v: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let dir = [
        v[0] * m[0] + v[1] * m[3] + v[2] * m[6],
        v[0] * m[1] + v[1] * m[4] + v[2] * m[7],
        v[0] * m[2] + v[1] * m[5] + v[2] * m[8],
    ];
    ([dir[0] + m[9], dir[1] + m[10], dir[2] + m[11]], dir)
}

#[inline(always)]
fn skin_dir_12(m: &[f32; 12], v: [f32; 3]) -> [f32; 3] {
    [
        v[0] * m[0] + v[1] * m[3] + v[2] * m[6],
        v[0] * m[1] + v[1] * m[4] + v[2] * m[7],
        v[0] * m[2] + v[1] * m[5] + v[2] * m[8],
    ]
}

fn skin_mesh_scalar(m: &SourceMesh, skin: &[d2r_animation::Matrix], posed: &mut Vec<([f32; 3], [f32; 3], [f32; 3])>, raw20: &mut Vec<u8>) -> Result<([f32; 6], i16)> {
    let n = m.vertices.len();
    posed.clear();
    posed.reserve(n);
    let mut max_abs = 0f32;
    for v in &m.vertices {
        let mut blend = [0f32; 16];
        for k in 0..4 {
            if v.weights[k] == 0. {
                continue;
            }
            let s = &skin[v.skin[k] as usize];
            for (b, x) in blend.iter_mut().zip(s) {
                *b += x * v.weights[k];
            }
        }
        let pp = point(&blend, v.position);
        let nn = norm3(dir(&blend, v.normal));
        let tt = norm3(dir(&blend, v.tangent));
        need(pp.iter().chain(&nn).chain(&tt).all(|x| x.is_finite()), "finite skinned vertex")?;
        max_abs = pp.iter().fold(max_abs, |a, x| a.max(x.abs()));
        posed.push((pp, nn, tt));
    }
    let w = position_exponent(max_abs);
    let k = exponent_scale(w);
    need(k >= max_abs, "position exponent covers the posed mesh")?;
    raw20.clear();
    raw20.reserve(n * 20);
    let mut bounds = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
    for ((pp, nn, tt), v) in posed.iter().zip(&m.vertices) {
        for c in 0..3 {
            raw20.extend_from_slice(&(((pp[c] / k) * 32767.).round().clamp(-32767., 32767.) as i16).to_le_bytes());
            bounds[c] = bounds[c].min(pp[c]);
            bounds[c + 3] = bounds[c + 3].max(pp[c]);
        }
        raw20.extend_from_slice(&w.to_le_bytes());
        raw20.extend_from_slice(&[enc8(nn[0]), enc8(nn[1]), enc8(nn[2]), v.normal_w]);
        raw20.extend_from_slice(&[enc8(tt[0]), enc8(tt[1]), enc8(tt[2]), v.tangent_w]);
        raw20.extend_from_slice(&v.uv);
    }
    Ok((bounds, w))
}

fn skin_mesh_fast(m: &SourceMesh, skin: &[d2r_animation::Matrix], posed: &mut Vec<([f32; 3], [f32; 3], [f32; 3])>, raw20: &mut Vec<u8>) -> Result<([f32; 6], i16)> {
    let n = m.vertices.len();
    posed.clear();
    posed.reserve(n);
    let mut max_abs = 0f32;
    for v in &m.vertices {
        let w0 = v.weights[0];
        let w1 = v.weights[1];
        let w2 = v.weights[2];
        let w3 = v.weights[3];
        let (pp, nn, tt) = if w1 == 0. && w2 == 0. && w3 == 0. && w0 == 1. {
            let s = &skin[v.skin[0] as usize];
            (point(s, v.position), norm3(dir(s, v.normal)), norm3(dir(s, v.tangent)))
        } else {
            let mut b = [0f32; 12];
            if w0 != 0. {
                let s = &skin[v.skin[0] as usize];
                b[0] = s[0] * w0; b[1] = s[1] * w0; b[2] = s[2] * w0;
                b[3] = s[4] * w0; b[4] = s[5] * w0; b[5] = s[6] * w0;
                b[6] = s[8] * w0; b[7] = s[9] * w0; b[8] = s[10] * w0;
                b[9] = s[12] * w0; b[10] = s[13] * w0; b[11] = s[14] * w0;
            }
            if w1 != 0. {
                let s = &skin[v.skin[1] as usize];
                b[0] += s[0] * w1; b[1] += s[1] * w1; b[2] += s[2] * w1;
                b[3] += s[4] * w1; b[4] += s[5] * w1; b[5] += s[6] * w1;
                b[6] += s[8] * w1; b[7] += s[9] * w1; b[8] += s[10] * w1;
                b[9] += s[12] * w1; b[10] += s[13] * w1; b[11] += s[14] * w1;
            }
            if w2 != 0. {
                let s = &skin[v.skin[2] as usize];
                b[0] += s[0] * w2; b[1] += s[1] * w2; b[2] += s[2] * w2;
                b[3] += s[4] * w2; b[4] += s[5] * w2; b[5] += s[6] * w2;
                b[6] += s[8] * w2; b[7] += s[9] * w2; b[8] += s[10] * w2;
                b[9] += s[12] * w2; b[10] += s[13] * w2; b[11] += s[14] * w2;
            }
            if w3 != 0. {
                let s = &skin[v.skin[3] as usize];
                b[0] += s[0] * w3; b[1] += s[1] * w3; b[2] += s[2] * w3;
                b[3] += s[4] * w3; b[4] += s[5] * w3; b[5] += s[6] * w3;
                b[6] += s[8] * w3; b[7] += s[9] * w3; b[8] += s[10] * w3;
                b[9] += s[12] * w3; b[10] += s[13] * w3; b[11] += s[14] * w3;
            }
            let (pp, _) = skin_blend_12(&b, v.position);
            (pp, norm3(skin_dir_12(&b, v.normal)), norm3(skin_dir_12(&b, v.tangent)))
        };
        need(
            pp[0].is_finite() && pp[1].is_finite() && pp[2].is_finite()
                && nn[0].is_finite() && nn[1].is_finite() && nn[2].is_finite()
                && tt[0].is_finite() && tt[1].is_finite() && tt[2].is_finite(),
            "finite skinned vertex",
        )?;
        max_abs = max_abs.max(pp[0].abs()).max(pp[1].abs()).max(pp[2].abs());
        posed.push((pp, nn, tt));
    }
    let w = position_exponent(max_abs);
    let k = exponent_scale(w);
    need(k >= max_abs, "position exponent covers the posed mesh")?;
    raw20.clear();
    raw20.reserve(n * 20);
    let w_le = w.to_le_bytes();
    let mut bounds = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
    for ((pp, nn, tt), v) in posed.iter().zip(&m.vertices) {
        let p0 = (((pp[0] / k) * 32767.).round().clamp(-32767., 32767.) as i16).to_le_bytes();
        let p1 = (((pp[1] / k) * 32767.).round().clamp(-32767., 32767.) as i16).to_le_bytes();
        let p2 = (((pp[2] / k) * 32767.).round().clamp(-32767., 32767.) as i16).to_le_bytes();
        bounds[0] = bounds[0].min(pp[0]);
        bounds[1] = bounds[1].min(pp[1]);
        bounds[2] = bounds[2].min(pp[2]);
        bounds[3] = bounds[3].max(pp[0]);
        bounds[4] = bounds[4].max(pp[1]);
        bounds[5] = bounds[5].max(pp[2]);
        let rec: [u8; 20] = [
            p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], w_le[0], w_le[1],
            enc8(nn[0]), enc8(nn[1]), enc8(nn[2]), v.normal_w,
            enc8(tt[0]), enc8(tt[1]), enc8(tt[2]), v.tangent_w,
            v.uv[0], v.uv[1], v.uv[2], v.uv[3],
        ];
        raw20.extend_from_slice(&rec);
    }
    Ok((bounds, w))
}

/// One mesh linearly blended by the original skin matrices (`skin` = inverse bind x world) and
/// re-encoded to raw20 into `raw20` (cleared first); `posed` is scratch. Returns the posed bounds
/// and the position exponent.
fn skin_mesh(m: &SourceMesh, skin: &[d2r_animation::Matrix], posed: &mut Vec<([f32; 3], [f32; 3], [f32; 3])>, raw20: &mut Vec<u8>) -> Result<([f32; 6], i16)> {
    if skin_mesh_fast_on() {
        skin_mesh_fast(m, skin, posed, raw20)
    } else {
        skin_mesh_scalar(m, skin, posed, raw20)
    }
}
/// Original clip `name` of a loaded clip list.
fn find_clip<'a>(clips: &'a [(String, d2r_animation::Animation)], name: &str) -> Result<&'a d2r_animation::Animation> {
    clips.iter().find(|(n, _)| n == name).map(|(_, a)| a).ok_or_else(|| bad(format!("clip {name} not loaded")))
}
/// What one frame poses: `clip` at `t`, optionally blended from an outgoing clip
/// time `from = (clip, t, w_out)` with outgoing weight `w_out` in (0, 1].
/// AUTHORED (user approval 2026-11-20 02:30, source weighting UNRESOLVED): per bone, translation
/// and scale lerp, rotation slerp, incoming weight 1 - w_out ([`blend_transform`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PoseKey {
    pub clip: String,
    pub t: f32,
    pub from: Option<(String, f32, f32)>,
    /// Run + cast layer (`clip` at `t` is the cast; the layer's run clip under it).
    pub run_cast_layer: Option<crate::runcast::RunCastLayer>,
    /// The equipment animation layer (layer clip, layer time, weight > 0.001), applied on
    /// the base pose's local matrices after the base (plain, crossfade or run + cast) and before the world build
    /// ([`crate::equipment_layer::layer_pose`]); None = no layer.
    pub equipment_layer: Option<(String, f32, f32)>,
    /// The VR hand, finger and arm layer, applied last on the local matrices
    /// ([`crate::xr::apply_pose`]); None = no layer.
    pub xr: Option<crate::xr::XrKey>,
}
impl PoseKey {
    pub fn plain(clip: &str, t: f32) -> Self {
        Self { clip: clip.to_string(), t, from: None, run_cast_layer: None, equipment_layer: None, xr: None }
    }
    /// Whether `other` poses the same clip, time, crossfade and layers, times and weights compared bitwise.
    pub fn same_pose(&self, other: &PoseKey) -> bool {
        let bits = |a: &Option<(String, f32, f32)>, b: &Option<(String, f32, f32)>| match (a, b) {
            (None, None) => true,
            (Some((ca, ta, wa)), Some((cb, tb, wb))) => ca == cb && ta.to_bits() == tb.to_bits() && wa.to_bits() == wb.to_bits(),
            _ => false,
        };
        self.clip == other.clip
            && self.t.to_bits() == other.t.to_bits()
            && bits(&self.from, &other.from)
            && bits(&self.equipment_layer, &other.equipment_layer)
            && self.run_cast_layer.as_ref().map(|l| l.bits()) == other.run_cast_layer.as_ref().map(|l| l.bits())
            && self.xr.as_ref().map(|x| x.bits()) == other.xr.as_ref().map(|x| x.bits())
    }
    /// The exact (bitwise) skin key of this pose.
    pub fn skin_key(&self) -> SkinKey {
        let bits = |x: &Option<(String, f32, f32)>| x.as_ref().map(|(c, t, w)| (c.clone(), t.to_bits(), w.to_bits()));
        (self.clip.clone(), self.t.to_bits(), bits(&self.from), self.run_cast_layer.as_ref().map(|l| l.bits()), bits(&self.equipment_layer), self.xr.as_ref().map(|x| x.bits()))
    }
    fn from_skin_key(k: &SkinKey) -> Self {
        Self {
            clip: k.0.clone(),
            t: f32::from_bits(k.1),
            from: k.2.as_ref().map(|(c, t, w)| (c.clone(), f32::from_bits(*t), f32::from_bits(*w))),
            run_cast_layer: k.3.as_ref().map(crate::runcast::RunCastLayer::from_bits),
            equipment_layer: k.4.as_ref().map(|(c, t, w)| (c.clone(), f32::from_bits(*t), f32::from_bits(*w))),
            xr: k.5.as_ref().map(|b| crate::xr::XrKey::from_bits(b)),
        }
    }
}
/// Outgoing weight at fade progress `u` (clamped to 0..1): `1 - 3u^2 + 2u^3`.
/// The curve is the original controller's outgoing ease factor for exitBlendType 0 (wiki
/// "Original animation speed and breakpoints180", Native ease factor). Using it as the outgoing
/// pose weight, with its complement for the incoming pose, is AUTHORED (user approval 2026-11-20
/// 02:30; the original final pose weighting is UNRESOLVED).
pub fn fade_weight(u: f32) -> f32 {
    let u = u.clamp(0., 1.);
    1. - 3. * u * u + 2. * u * u * u
}
/// One bone's local transform blended toward `b` by incoming weight `w_in`:
/// translation and the 3x3 scale lerp, rotation slerp on the shorter arc (normalised).
/// AUTHORED (user approval 2026-11-20 02:30, source weighting UNRESOLVED).
pub fn blend_transform(a: &d2r_animation::Transform, b: &d2r_animation::Transform, w_in: f32) -> d2r_animation::Transform {
    let w = w_in.clamp(0., 1.);
    let lerp = |x: f32, y: f32| x + (y - x) * w;
    let mut q = b.rotation;
    let na = a.rotation.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-20);
    let nb = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-20);
    let pa = a.rotation.map(|v| v / na);
    for v in &mut q {
        *v /= nb;
    }
    let mut d: f32 = (0..4).map(|i| pa[i] * q[i]).sum();
    if d < 0. {
        for v in &mut q {
            *v = -*v;
        }
        d = -d;
    }
    let (ka, kb) = if d > 0.9995 {
        (1. - w, w)
    } else {
        let th = d.min(1.).acos();
        let st = th.sin();
        (((1. - w) * th).sin() / st, (w * th).sin() / st)
    };
    let mut r = [0f32; 4];
    for i in 0..4 {
        r[i] = ka * pa[i] + kb * q[i];
    }
    let n = r.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-20);
    for v in &mut r {
        *v /= n;
    }
    let mut out = a.clone();
    out.flags = a.flags | b.flags;
    for i in 0..3 {
        out.translation[i] = lerp(a.translation[i], b.translation[i]);
    }
    for i in 0..9 {
        out.scale[i] = lerp(a.scale[i], b.scale[i]);
    }
    out.rotation = r;
    out
}
/// A `BoundClip` per clip (list order) of one skeleton and clip list, built once and shared by every pose of the set.
pub(crate) struct ClipBindings {
    skeleton: std::sync::Arc<d2r_assets::skeleton::Skeleton>,
    clips: std::sync::Arc<Vec<(String, d2r_animation::Animation)>>,
    bound: Vec<d2r_animation::BoundClip>,
}
impl ClipBindings {
    pub(crate) fn new(skeleton: std::sync::Arc<d2r_assets::skeleton::Skeleton>, clips: std::sync::Arc<Vec<(String, d2r_animation::Animation)>>) -> Self {
        let bound = clips.iter().map(|(_, a)| d2r_animation::BoundClip::bind(&skeleton, a)).collect();
        Self { skeleton, clips, bound }
    }
    fn is_for(&self, skeleton: &std::sync::Arc<d2r_assets::skeleton::Skeleton>, clips: &std::sync::Arc<Vec<(String, d2r_animation::Animation)>>) -> bool {
        std::sync::Arc::ptr_eq(&self.skeleton, skeleton) && std::sync::Arc::ptr_eq(&self.clips, clips)
    }
    /// Original clip `name` of the list and its table.
    fn clip(&self, name: &str) -> Result<(&d2r_animation::Animation, &d2r_animation::BoundClip)> {
        let i = self.clips.iter().position(|(n, _)| n == name).ok_or_else(|| bad(format!("clip {name} not loaded")))?;
        Ok((&self.clips[i].1, &self.bound[i]))
    }
}
/// The set's bindings, rebuilt when its skeleton or clip list is another allocation than the cached one's; a clone shares them.
#[derive(Default)]
pub(crate) struct BindingCache(std::sync::RwLock<Option<std::sync::Arc<ClipBindings>>>);
impl Clone for BindingCache {
    fn clone(&self) -> Self {
        Self(std::sync::RwLock::new(self.0.read().unwrap_or_else(|p| p.into_inner()).clone()))
    }
}
impl BindingCache {
    pub(crate) fn get(&self, skeleton: &std::sync::Arc<d2r_assets::skeleton::Skeleton>, clips: &std::sync::Arc<Vec<(String, d2r_animation::Animation)>>) -> std::sync::Arc<ClipBindings> {
        let current = |c: &Option<std::sync::Arc<ClipBindings>>| c.as_ref().filter(|b| b.is_for(skeleton, clips)).cloned();
        if let Some(b) = current(&self.0.read().unwrap_or_else(|p| p.into_inner())) {
            return b;
        }
        let mut cached = self.0.write().unwrap_or_else(|p| p.into_inner());
        if let Some(b) = current(&cached) {
            return b;
        }
        let b = std::sync::Arc::new(ClipBindings::new(skeleton.clone(), clips.clone()));
        *cached = Some(b.clone());
        b
    }
}
/// The calling thread's crossfade buffers.
fn with_pose_scratch<R>(f: impl FnOnce(&mut d2r_animation::PoseScratch) -> R) -> R {
    thread_local! { static SCRATCH: std::cell::RefCell<d2r_animation::PoseScratch> = std::cell::RefCell::default(); }
    SCRATCH.with(|s| match s.try_borrow_mut() {
        Ok(mut scratch) => f(&mut scratch),
        Err(_) => f(&mut d2r_animation::PoseScratch::default()),
    })
}
/// The pose of a [`PoseKey`]: the base pose, then the equipment layer on its local matrices.
/// Order SOURCE (the anim update samples the base state machine pose, then each
/// `EquipmentAnimationLayersComponent` layer in list order on that local pose, before the world build).
fn pose_key_parts(bindings: &ClipBindings, key: &PoseKey) -> Result<d2r_animation::Pose> {
    let base = pose_key_base(bindings, key)?;
    let pose = match &key.equipment_layer {
        Some(l) => crate::equipment_layer::layer_pose(&bindings.skeleton, &bindings.clips, base, l).map_err(bad)?,
        None => base,
    };
    match &key.xr {
        Some(x) => crate::xr::apply_pose(&bindings.skeleton, pose, x),
        None => Ok(pose),
    }
}
/// The base pose of a [`PoseKey`]: the original pose, or the AUTHORED per-bone blend.
fn pose_key_base(bindings: &ClipBindings, key: &PoseKey) -> Result<d2r_animation::Pose> {
    if let Some(l) = &key.run_cast_layer {
        return crate::runcast::pose(&bindings.skeleton, &bindings.clips, &key.clip, key.t, l);
    }
    let Some((fc, ft, w_out)) = &key.from else { return pose_parts(bindings, &key.clip, key.t) };
    let skeleton = &*bindings.skeleton;
    let ((from, from_bound), (to, to_bound)) = (bindings.clip(fc)?, bindings.clip(&key.clip)?);
    with_pose_scratch(|scratch| {
        from_bound.sample_transforms_into(skeleton, from, *ft, &mut scratch.from)?;
        to_bound.sample_transforms_into(skeleton, to, key.t, &mut scratch.to)?;
        let mut pose = d2r_animation::Pose::default();
        pose.local.reserve(scratch.from.len());
        for (x, y) in scratch.from.iter().zip(&scratch.to) {
            pose.local.push(d2r_animation::compose(&blend_transform(x, y, 1. - w_out))?);
        }
        pose.build_from_locals(skeleton)?;
        Ok(pose)
    })
}
/// Original pose matrices of `clip` at `seconds` (inside the clip); [`ActorSet::pose_matrices`].
fn pose_parts(bindings: &ClipBindings, clip: &str, seconds: f32) -> Result<d2r_animation::Pose> {
    let (animation, bound) = bindings.clip(clip)?;
    need(seconds.is_finite() && seconds >= 0. && seconds <= animation.duration, "pose time inside the original clip")?;
    let mut pose = d2r_animation::Pose::default();
    bound.pose_into(&bindings.skeleton, animation, seconds, &mut pose)?;
    Ok(pose)
}
/// [`ActorSet::skin_into`] over the set's immutable parts, so the skin worker
/// ([`SkinWorker`]) runs the same code on its Arc'd copies.
fn skin_parts_into(
    bindings: &ClipBindings,
    meshes: &[SourceMesh],
    key: &PoseKey,
    out: &mut Vec<Vec<u8>>,
    threads: usize,
) -> Result<d2r_animation::Pose> {
    let pose = pose_key_parts(bindings, key)?;
    out.resize_with(meshes.len(), Vec::new);
    let threads = threads.min(meshes.len()).max(1);
    let mut order: Vec<usize> = (0..meshes.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(meshes[i].vertices.len()));
    let mut load = vec![0usize; threads];
    let mut assign = vec![0usize; meshes.len()];
    for i in order {
        let b = (0..threads).min_by_key(|&b| load[b]).unwrap_or(0);
        load[b] += meshes[i].vertices.len();
        assign[i] = b;
    }
    let mut buckets: Vec<Vec<(&SourceMesh, &mut Vec<u8>)>> = (0..threads).map(|_| Vec::new()).collect();
    for (i, o) in out.iter_mut().enumerate() {
        buckets[assign[i]].push((&meshes[i], o));
    }
    let skin = &pose.skin;
    let run = |bucket: Vec<(&SourceMesh, &mut Vec<u8>)>| -> Result<()> {
        let mut posed = Vec::new();
        for (m, o) in bucket {
            skin_mesh(m, skin, &mut posed, o)?;
        }
        Ok(())
    };
    let mut rest = buckets.into_iter();
    let first = rest.next().unwrap_or_default();
    std::thread::scope(|s| {
        let handles: Vec<_> = rest.map(|b| s.spawn(move || run(b))).collect();
        let mut r = run(first);
        for h in handles {
            let x = h.join().unwrap_or_else(|_| { crate::host_jobs::record_panic("skin thread"); Err(bad("skin thread panicked")) });
            if r.is_ok() {
                r = x;
            }
        }
        r
    })?;
    Ok(pose)
}

/// Reuse the `d2r_animation::Pose` already computed by `SkinWorker` / `skin_parts_into`
/// instead of recomputing `pose_matrices_key(&pk)` on the main thread for caster/hair/skin
/// (`D2R_SKIN_WORKER_POSE=0`: recompute on main thread).
pub fn skin_worker_pose_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SKIN_WORKER_POSE").map_or(true, |v| v.trim() != "0"))
}

/// Share the staged player pose & bank with held weapons (`weaponcast`),
/// peer held items (`others`), and armor part tints (`equip_actor`) instead of
/// recomputing `pose_matrices_key` / `player_bank` on the main thread (`D2R_PLAYER_POSE_SHARE=0`: off).
pub fn player_pose_share_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PLAYER_POSE_SHARE").map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 87: bind the connected player avatar through key-4 GPU skinning
/// (`gpuskin` + `MultiPack`) on non-receiver worlds instead of per-frame CPU vertex
/// skinning + `skin_worker` wait. Off: `D2R_PLAYER_GPUSKIN=0`.
pub const PLAYER_GPUSKIN_ENV: &str = "D2R_PLAYER_GPUSKIN";

/// [`PlayerActor::swap_clips_same_body`] carries the key-4 kind meshes to the clip-updated set
/// (`D2R_SKIN4_CARRY=0` off).
pub fn skin4_carry_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SKIN4_CARRY").map_or(true, |v| v.trim() != "0"))
}

/// Fill `new` with `old`'s value when `old` holds one and `new` is still empty.
pub(crate) fn carry_once<T: Clone>(old: &std::sync::OnceLock<T>, new: &std::sync::OnceLock<T>) {
    if let Some(v) = old.get() {
        let _ = new.set(v.clone());
    }
}

pub fn player_gpuskin_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(PLAYER_GPUSKIN_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Key of one per-frame CPU skin: clip name and the f32 bits of its time;
/// Plus the outgoing (clip, time bits, weight bits) of a crossfade ([`PoseKey`]).
pub type SkinKey = (String, u32, Option<(String, u32, u32)>, Option<(String, u32, u32, u32)>, Option<(String, u32, u32)>, Option<Vec<u32>>);
type SkinDone = (SkinKey, Result<(Vec<Vec<u8>>, d2r_animation::Pose)>);
/// The player CPU skin on its own persistent thread ("player skin"). It holds Arc
/// copies of the set's skeleton, meshes and clips and runs [`skin_parts_into`] (the code of
/// [`ActorSet::skin_into`], so the same bytes; CPU test `skin_worker_equals_skin`). One job at
/// a time (one-slot request and result channels). [`PlayerActor`] kicks the next frame's skin
/// one frame ahead (predicted time) and again at `set_player` with the exact time when the
/// prediction missed; the frame uses the result only on an exact (clip, time bits) key match,
/// else it skins synchronously. AUTHORED host scheduling; D2R_SKIN_WORKER=0 = diagnostic off.
pub struct SkinWorker {
    jobs: Option<std::sync::mpsc::SyncSender<(SkinKey, Vec<Vec<u8>>, bool)>>,
    done: std::sync::mpsc::Receiver<SkinDone>,
    handle: Option<crate::host_jobs::Job<()>>,
    inflight: Option<(SkinKey, bool)>,
}
impl SkinWorker {
    pub fn spawn(set: &ActorSet) -> Result<Self> {
        let (bindings, meshes) = (set.bindings(), set.meshes.clone());
        let (jobs, rx) = std::sync::mpsc::sync_channel::<(SkinKey, Vec<Vec<u8>>, bool)>(1);
        let (tx, done) = std::sync::mpsc::sync_channel::<SkinDone>(1);
        let handle = crate::host_jobs::Builder::new()
            .name("player skin".into())
            .spawn(move || {
                for (key, mut out, pose_only) in rx {
                    let r = if pose_only {
                        pose_key_parts(&bindings, &PoseKey::from_skin_key(&key)).map(|pose| (out, pose))
                    } else {
                        skin_parts_into(&bindings, &meshes, &PoseKey::from_skin_key(&key), &mut out, skin_threads()).map(|pose| (out, pose))
                    };
                    if tx.send((key, r)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| bad(format!("player skin worker thread: {e}")))?;
        Ok(Self { jobs: Some(jobs), done, handle: Some(handle), inflight: None })
    }
    /// Key of the job in flight (kicked, result not taken).
    pub fn inflight(&self) -> Option<&SkinKey> {
        self.inflight.as_ref().map(|(k, _)| k)
    }
    /// loadperf Report 87: whether the in-flight job is pose-only (key-4 GPU skinning).
    pub fn inflight_pose_only(&self) -> Option<bool> {
        self.inflight.as_ref().map(|(_, p)| *p)
    }
    /// Start skinning `key` into `out`. Only with no job in flight (else `out` comes back).
    pub fn kick(&mut self, key: SkinKey, out: Vec<Vec<u8>>) -> std::result::Result<(), Vec<Vec<u8>>> {
        self.kick_mode(key, out, false)
    }
    /// loadperf Report 87: start either full CPU skinning (`pose_only = false`) or pose-only
    /// evaluation for key-4 GPU skinning (`pose_only = true`).
    pub fn kick_mode(&mut self, key: SkinKey, out: Vec<Vec<u8>>, pose_only: bool) -> std::result::Result<(), Vec<Vec<u8>>> {
        if self.inflight.is_some() {
            return Err(out);
        }
        let Some(jobs) = self.jobs.as_ref() else { return Err(out) };
        match jobs.send((key.clone(), out, pose_only)) {
            Ok(()) => {
                self.inflight = Some((key, pose_only));
                Ok(())
            }
            Err(e) => Err(e.0.1),
        }
    }
    /// The in-flight result: waits for it when `wait`, else only if it is ready. None = no job in
    /// flight, not ready, or the worker is gone.
    pub fn take(&mut self, wait: bool) -> Option<SkinDone> {
        self.inflight.as_ref()?;
        let r = if wait { self.done.recv().ok() } else { self.done.try_recv().ok() };
        if r.is_some() || wait {
            self.inflight = None;
        }
        r
    }
}
impl Drop for SkinWorker {
    fn drop(&mut self) {
        // Closing the job channel ends the worker loop after its current job.
        self.jobs = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
/// The player caster and face-skin palettes write their used entries only. Off unless
/// `D2R_PALETTE_ROWS=1`: through `queue.write_buffer` it doubled the calls and was slower (hold 14); the in-run
/// A/B block `rows` turns it off, see [`set_ab`].
pub fn palette_rows() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PALETTE_ROWS").is_ok_and(|v| v.trim() == "1")) && !AB_ROWS.load(std::sync::atomic::Ordering::Relaxed)
}
/// The player hair stage reuses the caster stage's pose matrices of the same pose key (on unless
/// `D2R_SHARE_POSE=0`; the in-run A/B block `pose` turns it off).
pub fn share_pose() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SHARE_POSE").map_or(true, |v| v.trim() != "0")) && !AB_POSE.load(std::sync::atomic::Ordering::Relaxed)
}
/// The player stage's per-frame buffer writes (body vertices, root16, caster, hair and face skin)
/// go through one staging belt, copied by one command buffer submitted at the end of the stage (draws cut 11's
/// transport; same bytes, same destinations). On unless `D2R_PLAYER_BELT=0`; the in-run A/B block `belt`
/// turns it off.
pub fn player_belt() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PLAYER_BELT").map_or(true, |v| v.trim() != "0")) && !AB_BELT.load(std::sync::atomic::Ordering::Relaxed)
}
static AB_BELT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AB_ROWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static AB_POSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The host's in-run A/B state of this frame (`rows_off`, `pose_off`: the cut is off this frame).
pub fn set_ab(rows_off: bool, pose_off: bool, belt_off: bool) {
    AB_BELT.store(belt_off, std::sync::atomic::Ordering::Relaxed);
    AB_ROWS.store(rows_off, std::sync::atomic::Ordering::Relaxed);
    AB_POSE.store(pose_off, std::sync::atomic::Ordering::Relaxed);
}
/// The skin worker is on unless D2R_SKIN_WORKER=0 (diagnostic A/B).
fn skin_worker_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SKIN_WORKER").map_or(true, |v| v != "0"))
}
fn enc8(x: f32) -> u8 {
    ((x.clamp(-1., 1.) * 127.).round() as i8) as u8
}
fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0. { [v[0] / l, v[1] / l, v[2] / l] } else { v }
}
/// Row-vector point/direction transforms (translation at 12..14).
fn point(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| v[0] * m[c] + v[1] * m[4 + c] + v[2] * m[8 + c] + m[12 + c])
}
fn dir(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| v[0] * m[c] + v[1] * m[4 + c] + v[2] * m[8 + c])
}

/// Original clip of a Diablo skill from the installed state machine: the state
/// with `skillIndex == skill` and `stepIndex == step`, else the generic state of
/// `mode_name` (e.g. "Cast"). Returns (state name, clip name, clip asset).
pub fn diablo_skill_clip(states: &Value, skill: Option<u64>, step: u64, mode_name: &str) -> Result<(String, String, String)> {
    let list = states["states"].as_array().ok_or_else(|| bad("state machine has no states"))?;
    let pick = |s: &&Value| match skill {
        Some(id) => s["skillIndex"].as_u64() == Some(id) && s["stepIndex"].as_u64() == Some(step),
        None => s["_name"] == mode_name,
    };
    let found: Vec<&Value> = list.iter().filter(pick).collect();
    need(found.len() == 1, &format!("exactly one Diablo state for skill {skill:?} step {step} / {mode_name}"))?;
    let state = found[0];
    let clips = state["animationBindings"]["hth"].as_array().ok_or_else(|| bad("state has no HTH clip"))?;
    need(clips.len() == 1, "one HTH clip")?;
    let clip = clips[0].as_str().ok_or_else(|| bad("clip name"))?.to_string();
    let items: Vec<&Value> = states["animations"]
        .as_array()
        .ok_or_else(|| bad("animations"))?
        .iter()
        .filter(|i| i["type"] == "AnimationItem" && i["name"] == clip.as_str())
        .collect();
    need(items.len() == 1, "one animation item for the clip")?;
    let file = items[0]["filename"].as_str().ok_or_else(|| bad("animation filename"))?.to_string();
    Ok((state["_name"].as_str().unwrap_or_default().to_string(), clip, file))
}

/// One original vertex of a drawn mesh, decoded once (model space) with its skin
/// matrix indices already mapped through the original mesh palette.
#[derive(Clone)]
struct SourceVertex {
    position: [f32; 3],
    normal: [f32; 3],
    normal_w: u8,
    tangent: [f32; 3],
    tangent_w: u8,
    uv: [u8; 4],
    skin: [u32; 4],
    weights: [f32; 4],
}
struct SourceMesh {
    name: String,
    render_layer: u32,
    vertices: Vec<SourceVertex>,
    indices: std::sync::Arc<Vec<u32>>,
    groups: Vec<ActorGroup>,
    /// The mesh's unchanged raw28 rows (None: not the raw28
    /// declaration) and its original mesh palette, for the original key-4 GPU skin.
    raw28: Option<Vec<u8>>,
    palette: Vec<u32>,
    /// The authored `visibleLayers` of the mesh's model.
    base_layers: u32,
}
/// diablo (SpawnObjectEffect): one skinned mesh of a unit-part model the actor does not draw
/// (`render_layer & visibleLayers == 0`, e.g. Diablo's rhandVFX / lhandVFX, visibleLayers bit 30). An object
/// effect spawned on that unit part draws it.
/// Vertices in the original order of the model mesh (the order `prepared::mesh::parts` packs).
#[derive(Debug)]
pub struct PartMesh {
    /// Declaring entity within the actor definition, including effect-only context entities.
    pub entity: String,
    /// `UnitPartComponent.part` (e.g. `rhand`).
    pub part: String,
    /// The component's model (logical file name).
    pub model: String,
    pub mesh: String,
    /// (bind position, bind normal, skin matrix indices through the mesh palette, weights).
    vertices: Vec<([f32; 3], [f32; 3], [u32; 4], [f32; 4])>,
}
impl PartMesh {
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }
    /// Bind-pose vertex positions (for `bind_radius` on effects-only actors whose `meshes` is empty).
    pub(crate) fn bind_positions(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        self.vertices.iter().map(|(p, ..)| *p)
    }
    /// Precomputes the 12 affine entries of `skin[i] * world` once per bone for [`Self::posed_with_skin_world`].
    pub fn skin_world(skin: &[d2r_animation::Matrix], world: &[f32; 16]) -> Vec<[f32; 12]> {
        skin.iter()
            .map(|s| {
                let m = d2r_animation::multiply(s, world);
                [m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10], m[12], m[13], m[14]]
            })
            .collect()
    }
    /// Posed vertices using precomputed per-bone `skin * world` affine matrices from [`Self::skin_world`].
    pub fn posed_with_skin_world(&self, skin_world: &[[f32; 12]], out: &mut Vec<([f32; 3], [f32; 3])>) {
        out.clear();
        out.reserve(self.vertices.len());
        let transform = |m: &[f32; 12], p: [f32; 3], n: [f32; 3]| -> ([f32; 3], [f32; 3]) {
            let pos = [
                p[0] * m[0] + p[1] * m[3] + p[2] * m[6] + m[9],
                p[0] * m[1] + p[1] * m[4] + p[2] * m[7] + m[10],
                p[0] * m[2] + p[1] * m[5] + p[2] * m[8] + m[11],
            ];
            let dn = [
                n[0] * m[0] + n[1] * m[3] + n[2] * m[6],
                n[0] * m[1] + n[1] * m[4] + n[2] * m[7],
                n[0] * m[2] + n[1] * m[5] + n[2] * m[8],
            ];
            (pos, norm3(dn))
        };
        for &(p, n, s, w) in &self.vertices {
            if w[1] == 0. && w[2] == 0. && w[3] == 0. {
                if w[0] == 1. {
                    if let Some(m) = skin_world.get(s[0] as usize) {
                        out.push(transform(m, p, n));
                        continue;
                    }
                } else if w[0] == 0. {
                    out.push(([0., 0., 0.], [0., 0., 0.]));
                    continue;
                }
            }
            let mut blend = [0f32; 12];
            for k in 0..4 {
                let wk = w[k];
                if wk == 0. {
                    continue;
                }
                let Some(m) = skin_world.get(s[k] as usize) else { continue };
                for i in 0..12 {
                    blend[i] += m[i] * wk;
                }
            }
            out.push(transform(&blend, p, n));
        }
    }
    /// Posed vertices: linear blend of the original skin matrices (`skin` = inverse bind x world, as the drawn
    /// meshes), then `world` (row vectors, the actor world). Out: position, unit normal per vertex.
    pub fn posed(&self, skin: &[d2r_animation::Matrix], world: &[f32; 16], out: &mut Vec<([f32; 3], [f32; 3])>) {
        let sw = Self::skin_world(skin, world);
        self.posed_with_skin_world(&sw, out);
    }
}
/// Bestiary part residency: the definition component (`UnitPartComponent` part and variant; an
/// empty part for an unkeyed entity) of every drawn mesh, caster mesh and hair mesh, parallel to
/// `meshes`, `casters` and `hair`. Empty when the load could not keep them parallel.
#[derive(Clone, Debug, Default)]
pub struct PreviewSources {
    pub meshes: Vec<(String, String)>,
    pub casters: Vec<(String, String)>,
    pub hair: Vec<(String, String)>,
}

impl PreviewSources {
    /// Whether the tags describe every mesh list of the set.
    pub fn complete(&self, meshes: usize, casters: usize, hair: usize) -> bool {
        self.meshes.len() == meshes && self.casters.len() == casters && self.hair.len() == hair
    }
}

/// Immutable installed actor: entity + armor variant, skeleton, the visible meshes
/// of the variant (LOD `lod`), their original textures and a set of original clips
/// from the entity's `animation/combined.animations`. Loaded once; `skin` re-poses.
#[derive(Clone)] // With_clips (Arc parts shared, mesh vectors copied once)
pub struct ActorSet {
    pub entity: String,
    pub variant: String,
    pub lod: u32,
    /// Rotation applied under the unit heading: the stored override only when
    /// `doNotInheritRotation` is set, else identity (heading branch).
    pub root_rotation: [f32; 4],
    pub rotation_override: [f32; 4],
    pub do_not_inherit_rotation: bool,
    pub state_machine: String,
    /// Skeleton, meshes and clips are immutable after `load` and shared (Arc) with the
    /// player skin worker ([`SkinWorker`]).
    skeleton: std::sync::Arc<d2r_assets::skeleton::Skeleton>,
    meshes: std::sync::Arc<Vec<SourceMesh>>,
    emissive: emissive::Animation,
    /// The skinned unit-part meshes used as ObjectFX contexts ([`PartMesh`]).
    parts: std::sync::Arc<Vec<PartMesh>>,
    pub textures: std::sync::Arc<ActorTexturePayload>,
    clips: std::sync::Arc<Vec<(String, d2r_animation::Animation)>>,
    bundle_path: String,
    mesh_receipts: Vec<Value>,
    /// Drawn-layer material groups left out (no admitted shader for their material).
    pub withheld: Vec<Value>,
    /// Visible `StandardHair` groups (drawn by `map_hair`), unchanged raw28.
    pub hair: Vec<crate::map_hair::HairMesh>,
    /// Slice-0 caster meshes of the drawn Standard (VariantMaterial) groups: unchanged raw28.
    pub casters: Vec<crate::map_actor_shadow::CasterMesh>,
    /// Body caster ordinal to the corresponding mesh in the colour draw list.
    caster_draw_meshes: std::sync::Arc<[usize]>,
    /// Drawn meshes without a caster (labelled).
    pub caster_withheld: Vec<Value>,
    /// SkinShading groups for the original skin program (default; empty with D2R_SKIN=0).
    pub skin: Vec<crate::map_skin::SkinMesh>,
    pub(crate) zombie_cutouts: Vec<(f32, Vec<crate::map_skin::SkinMesh>)>,
    ghost_materials: std::collections::BTreeMap<(usize, u32), crate::map_ghostly::Material>,
    /// Diagnostic hair mesh filter in force (D2R_HAIR_MESHES), if any.
    pub hair_filter: Option<String>,
    /// Original reflectance DDS per distinct path (path, bytes, where it was read).
    pub reflectance: Vec<(String, std::sync::Arc<[u8]>, &'static str)>,
    /// Installed original shader containers of the hair and caster programs (None when
    /// there is nothing to draw with them or a container is unreadable: WITHHELD line).
    pub shaders: Option<crate::map_hair::HairShaders>,
    decode_err: f32,
    /// The kind's shared key-4 vertex/index buffers (one copy per kind), made at the
    /// first GPU-skinned unit bind (map_gpuskin).
    skin4: std::sync::OnceLock<std::result::Result<std::sync::Arc<gpuskin::SetSkin>, String>>,
    /// Bestiary part residency tags (preview loads only; see [`PreviewSources`]).
    pub preview_sources: PreviewSources,
    /// The full clip list once the look's action clips loaded after its locomotion
    /// (`equip_actor::add_clips`); unset = `clips`.
    full_clips: std::sync::OnceLock<std::sync::Arc<Vec<(String, d2r_animation::Animation)>>>,
    /// The track-to-bone tables of the skeleton and `clips_now` ([`Self::bindings`]).
    bindings: BindingCache,
    /// Lazily precomputed per-mesh active-bone local AABBs for fast cursor picking
    /// (`D2R_FAST_CURSOR_HITS=0` restores legacy full-vertex pick).
    pick_bounds: std::sync::OnceLock<std::sync::Arc<Vec<corpse_pick::PickMeshBounds>>>,
    /// Decoded `WarlockEffectsDefinitionComponent` from the entity JSON when present.
    pub warlock_effects: Option<d2r_assets::warlock_effects::ModelEffects>,
    /// Mask channel (`0=lit/R`, `1=med/G`, `2=hvy/B`) for the loaded `rarm` armor variant.
    pub warlock_rarm_mask_channel: u32,
}
/// Source animation input selected by the Bestiary for a resolved actor.
pub enum PreviewAnimation<'a> {
    Archive(&'a str, &'a [&'a str]),
    Compound(Vec<(String, d2r_animation::Animation)>),
    Rest,
}

/// Meshes in the animated unit file can have an independent authored bind rig.
fn embedded_preview_bone(
    reader: &mut Reader,
    mesh_index: usize,
    mesh: &d2r_assets::model::Mesh,
    clips: &[(String, d2r_animation::Animation)],
) -> Result<d2r_animation::Bone> {
    use d2r_animation::{compose, identity, multiply};
    need(mesh.bone_names.len() == 1 && mesh.vertices.iter().all(|vertex| {
        vertex.weights.iter().zip(vertex.joints).all(|(&weight, index)| weight == 0. || index == 0)
            && (vertex.weights.iter().sum::<f32>() - 1.).abs() <= 1e-5
    }), "embedded model is not a single rigid mesh")?;
    let (mut bone, placement) = d2r_assets::model::embedded_rigid_binding(reader, mesh_index)?;
    need(bone.parent == -1 && bone.name == mesh.bone_names[0], "embedded bone does not match the mesh binding")?;
    need(!clips.iter().any(|(_, clip)| clip.tracks.iter().any(|track| track.name == bone.name)),
        "embedded rigid bone has an animated track")?;

    // The model-space vertices already include the authored placement at bind.
    // Preserve that placement and the original inverse bind in the combined actor rig.
    let combined = multiply(&compose(&bone.local)?, &compose(&placement)?);
    let near = |a: &[f32; 16], b: &[f32; 16]| a.iter().zip(b).all(|(&x, &y)| (x - y).abs() < 1e-4);
    need(near(&multiply(&bone.inverse, &combined), &identity()), "embedded rig pose differs from the authored bind")?;
    bone.local.translation.copy_from_slice(&combined[12..15]);
    bone.local.rotation = placement.rotation;
    bone.local.flags |= placement.flags;
    need(near(&compose(&bone.local)?, &combined), "unsupported embedded rig transform combination")?;
    Ok(bone)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActorMaterials { Ordinary, Preview, ConnectedEnemy }

impl ActorSet {
    pub fn load(source: &mut dyn AssetSource, entity_path: &str, variant: &str, clips: &[&str], lod: u32) -> Result<Self> {
        Self::load_with_skill_clips(source, entity_path, variant, clips, &[], lod).map(|(set, _)| set)
    }

    /// Resolve an actor's `combined.animations` bundle:
    /// 1. Check `{state_machine_dir}/animation/combined.animations` first when it contains `"neutral"` (fixes
    ///    `baboon6` -> `baboon1`, `turret1` -> `firetower`).
    /// 2. Check `{entity_stem}/animation/combined.animations` when it differs from `skel_bundle` AND contains
    ///    `"neutral"` (fixes `skmage_fire1`/`skmage_ltng1`/`skmage_pois1`/`necromage`/`necroskeleton`, while
    ///    rejecting tiny partial override archives like `wargoatman`'s single `wargoatman_cleave` clip).
    /// 3. Fall back to `{skeleton_parent}/animation/combined.animations` (`trappedsoul2` -> `trappedsoul1`,
    ///    `warputriddefiler` -> `putriddefiler1`, `wargoatman` -> `goatman1`, `deathsentry` -> `chargeboltsentry`).
    fn animation_bundle_path(source: &mut dyn AssetSource, entity_path: &str, definition: &ActorDefinition) -> Result<String> {
        let parent = d2r_assets::actor::skeleton_parent_dir(&definition.skeleton).ok_or_else(|| bad("skeleton directory"))?;
        let skel_bundle = format!("{parent}/animation/combined.animations");
        let has_neutral = |source: &mut dyn AssetSource, path: &str| -> bool {
            let Ok(b) = source.read(path) else { return false };
            let Ok(mut r) = Reader::new(b.bytes()) else { return false };
            d2r_animation::decode::animation_names(&mut r)
                .is_ok_and(|names| names.iter().any(|n| n == "neutral"))
        };
        if let Some((sm_dir, _)) = definition.state_machine.rsplit_once('/') {
            let sm_bundle = format!("{sm_dir}/animation/combined.animations");
            if sm_bundle != skel_bundle && has_neutral(source, &sm_bundle) {
                return Ok(sm_bundle);
            }
        }
        if let Some(stem) = entity_path.strip_suffix(".json") {
            let own = format!("{stem}/animation/combined.animations");
            if own != skel_bundle && has_neutral(source, &own) {
                return Ok(own);
            }
        }
        Ok(skel_bundle)
    }

    /// [`Self::load`] with a caller-selected definition (the selectable set of
    /// `map_cows::appearance`: every declared body variant, drawn per unit through a mask). `variant` is the
    /// label kept in [`Self::variant`]. Same loader and materials as `load` (not the preview path); the mesh tags
    /// (`preview_sources`) are filled as for every load.
    pub fn load_selected(source: &mut dyn AssetSource, entity_path: &str, entity: &[u8], variant: &str, definition: &ActorDefinition, clips: &[&str], lod: u32) -> Result<Self> {
        let bundle = Self::animation_bundle_path(source, entity_path, definition)?;
        let materials = if entity_path.starts_with("data/hd/character/enemy/") {
            ActorMaterials::ConnectedEnemy
        } else {
            ActorMaterials::Ordinary
        };
        Self::load_with_animation(source, entity_path, entity, variant, definition, lod, PreviewAnimation::Archive(&bundle, clips), materials, &[]).map(|(set, _)| set)
    }

    /// [`Self::load_selected`] with optional clips (the action clips of a look): a clip the
    /// install lacks is returned with its error instead of failing the load.
    pub(crate) fn load_selected_optional(source: &mut dyn AssetSource, entity_path: &str, entity: &[u8], variant: &str, definition: &ActorDefinition, clips: &[&str], optional: &[&str], lod: u32) -> Result<(Self, BTreeMap<String, String>)> {
        let bundle = Self::animation_bundle_path(source, entity_path, definition)?;
        Self::load_with_animation(source, entity_path, entity, variant, definition, lod, PreviewAnimation::Archive(&bundle, clips), ActorMaterials::Ordinary, optional)
    }

    /// The number of clips the set holds.
    pub fn clip_count(&self) -> usize {
        self.clips_now().len() // Clips_now (int merge)
    }

    /// Whether the set's clip list holds `name` (a pose of a clip it lacks fails with "clip
    /// {name} not loaded").
    pub fn has_clip(&self, name: &str) -> bool {
        find_clip(self.clips_now(), name).is_ok()
    }

    /// This set plus the clips `extra` from its own bundle (one bundle parse; clips it already
    /// holds are skipped). Skeleton, meshes, unit parts, the texture payload (so its uploaded views) and the kind's
    /// GPU skin buffers stay shared (Arc); a clip the install lacks is returned with its error.
    pub fn with_clips(&self, source: &mut dyn AssetSource, extra: &[&str]) -> Result<(Self, BTreeMap<String, String>)> {
        need(!self.bundle_path.is_empty(), "with_clips: a set loaded from an animation bundle")?;
        let mut missing = BTreeMap::new();
        let mut clips: Vec<(String, d2r_animation::Animation)> = self.clips_now().as_ref().clone(); // Clips_now (int merge)
        let mut todo: Vec<&str> = extra.iter().copied().filter(|c| find_clip(&clips, c).is_err()).collect();
        todo.sort();
        todo.dedup();
        if !todo.is_empty() {
            let bundle = source.read(&self.bundle_path)?;
            let mut reader = Reader::new(bundle.bytes())?;
            for clip in todo {
                let decoded = d2r_animation::decode::read_animation(&mut reader, clip).map_err(Error::from).and_then(|animation| {
                    need(animation.duration.is_finite() && animation.duration > 0., "original clip duration")?;
                    Ok(animation)
                });
                match decoded {
                    Ok(animation) => clips.push((clip.to_owned(), animation)),
                    Err(error) => {
                        missing.insert(clip.to_owned(), error.to_string());
                    }
                }
            }
        }
        let mut set = self.clone();
        set.clips = std::sync::Arc::new(clips);
        set.full_clips = std::sync::OnceLock::new(); // The new list is `clips`
        set.bindings = BindingCache::default();
        Ok((set, missing))
    }

    /// This set's entity drawn with another definition (the part variants and head layers of the worn
    /// armor and helm), sharing this set's skeleton, clips and state machine (one copy): only the part models load.
    /// Err when the dressed models change the skeleton (bone names differ).
    pub fn dressed(&self, source: &mut dyn AssetSource, entity: &[u8], variant: &str, definition: &ActorDefinition) -> Result<Self> {
        let (mut set, _) = Self::load_with_animation(source, &self.entity, entity, variant, definition, self.lod, PreviewAnimation::Rest, ActorMaterials::Ordinary, &[])?;
        let names = |s: &d2r_assets::skeleton::Skeleton| s.bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
        need(names(&set.skeleton) == names(&self.skeleton), "the dressed models keep the actor's skeleton")?;
        set.skeleton = self.skeleton.clone();
        set.clips = self.clips_now().clone(); // Clips_now
        set.bindings = self.bindings.clone();
        set.bundle_path = self.bundle_path.clone();
        set.state_machine = self.state_machine.clone();
        Ok(set)
    }

    /// Load required locomotion and keep an individual verdict for each optional skill clip.
    pub fn load_with_skill_clips(
        source: &mut dyn AssetSource,
        entity_path: &str,
        variant: &str,
        clips: &[&str],
        skill_clips: &[&str],
        lod: u32,
    ) -> Result<(Self, BTreeMap<String, String>)> {
        let entity = source.read(entity_path)?;
        let definition = read_actor_definition(entity.bytes(), variant)?;
        let bundle = Self::animation_bundle_path(source, entity_path, &definition)?;
        Self::load_with_animation(source, entity_path, entity.bytes(), variant, &definition, lod, PreviewAnimation::Archive(&bundle, clips), ActorMaterials::Ordinary, skill_clips)
    }

    /// Install decoded source clips under the world mode names with ordinary world skinning.
    pub fn load_bound_modes(source: &mut dyn AssetSource, entity_path: &str, entity: &[u8], variant: &str, definition: &ActorDefinition, clips: Vec<(String, d2r_animation::Animation)>) -> Result<Self> {
        Self::load_with_animation(source, entity_path, entity, variant, definition, 0, PreviewAnimation::Compound(clips), ActorMaterials::Ordinary, &[]).map(|(set, _)| set)
    }

    pub fn load_preview(source: &mut dyn AssetSource, entity_path: &str, entity: &[u8], variant: &str, definition: &ActorDefinition, lod: u32, animation: PreviewAnimation<'_>) -> Result<Self> {
        Self::load_with_animation(source, entity_path, entity, variant, definition, lod, animation, ActorMaterials::Preview, &[]).map(|(set, _)| set)
    }

    fn load_with_animation(
        source: &mut dyn AssetSource,
        entity_path: &str,
        entity: &[u8],
        variant: &str,
        definition: &ActorDefinition,
        lod: u32,
        animation: PreviewAnimation<'_>,
        materials: ActorMaterials,
        skill_clips: &[&str],
    ) -> Result<(Self, BTreeMap<String, String>)> {
        let preview = materials == ActorMaterials::Preview;
        let connected_ghost_materials = materials == ActorMaterials::ConnectedEnemy;
        let root: Value = serde_json::from_slice(entity).map_err(bad)?;
        let warlock_effects = d2r_assets::warlock_effects::decode(&root).map_err(bad)?;
        let mut warlock_rarm_mask_channel = 0u32;
        let mut root_rotation = None;
        let mut do_not_inherit = None;
        for e in root["entities"].as_array().into_iter().flatten() {
            for c in e["components"].as_array().into_iter().flatten() {
                if c["type"] == "UnitRootComponent" {
                    let q = &c["rotationOverride"];
                    let f = |k: &str| q[k].as_f64().map(|v| v as f32).ok_or_else(|| bad("rotationOverride"));
                    need(root_rotation.is_none(), "one UnitRootComponent")?;
                    root_rotation = Some([f("x")?, f("y")?, f("z")?, f("w")?]);
                    do_not_inherit = Some(c["doNotInheritRotation"].as_bool().ok_or_else(|| bad("doNotInheritRotation"))?);
                }
            }
        }
        let rotation_override = root_rotation.ok_or_else(|| bad("entity root rotation override"))?;
        // Source-selected branch (wiki Technical/Unit root rotation and missile heading):
        // doNotInheritRotation=false derives orientation from the unit heading only; the
        // stored override quaternion is used only when the flag is set.
        let do_not_inherit_rotation = do_not_inherit.unwrap_or(false);
        let root_rotation = if do_not_inherit_rotation { rotation_override } else { [0., 0., 0., 1.] };
        let skeleton_bytes = source.read(&definition.skeleton)?;
        let mut skeleton = d2r_assets::skeleton::read_skeleton(&mut Reader::new(skeleton_bytes.bytes())?)?;
        let mut missing_clips = BTreeMap::new();
        let (bundle_path, loaded) = match animation {
            PreviewAnimation::Compound(clips) => (definition.state_machine.clone(), clips),
            PreviewAnimation::Rest => {
                // The skeleton sampler uses the authored local rest matrices without tracks.
                let name = "rest_pose".to_owned();
                (String::new(), vec![(name.clone(), d2r_animation::Animation { name, duration: 1., time_step: 1., tracks: vec![] })])
            }
            PreviewAnimation::Archive(path, clips) => {
                let bundle = source.read(path)?;
                let mut loaded = Vec::with_capacity(clips.len() + skill_clips.len());
                let required = clips.iter().map(|clip| (clip, true));
                let optional = skill_clips.iter().map(|clip| (clip, false));
                // The bundle is expanded and parsed once per set, not once per clip (Reader::new
                // decodes every section and its pointer fixups: the cost grew with each clip of a look).
                let mut reader = Reader::new(bundle.bytes())?;
                for (&clip, required) in required.chain(optional) {
                    let decoded = d2r_animation::decode::read_animation(&mut reader, clip)
                        .map_err(Error::from)
                        .and_then(|animation| {
                            need(animation.duration.is_finite() && animation.duration > 0., "original clip duration")?;
                            Ok(animation)
                        });
                    match decoded {
                        Ok(animation) => loaded.push((clip.to_owned(), animation)),
                        Err(error) if required => return Err(error),
                        Err(error) => {
                            missing_clips.insert(clip.to_owned(), error.to_string());
                        }
                    }
                }
                (path.to_owned(), loaded)
            }
        };
        let mut meshes = vec![];
        let mut textures: Vec<LoadedTexture> = vec![];
        let mut unavailable_masks = std::collections::BTreeSet::new();
        let mut mesh_receipts = vec![];
        let mut decode_err = 0f32;
        let mut withheld = vec![];
        let mut hair = vec![];
        let preview_hair_sets = preview && crate::map_hair::preview_sets::supported(entity_path);
        let mut casters = vec![];
        let mut caster_draw_meshes = Vec::new();
        let mut caster_withheld = vec![];
        // SkinShading groups for the original skin program.
        let mut skin = vec![];
        let mut zombie_cutouts: Vec<(f32, Vec<crate::map_skin::SkinMesh>)> = Vec::new();
        let mut ghost_materials = std::collections::BTreeMap::new();
        let zombie = preview && entity_path == "data/hd/character/enemy/zombie1.json";
        let mut parts = vec![]; // diablo: hidden unit-part meshes (object effects)
        // Bestiary part residency: the component of each drawn, caster and hair mesh, in push order.
        let mut sources = PreviewSources::default();
        // drharro (`monster-kinds-withheld-a4`) + ord30: effects-only actor variants (`willowisp1..8`, `izualghost`)
        // carry all models on hidden layer `0x4000_0000` (driven by `ObjectEffectDefinitionComponent` / `VfxDefinitionComponent`)
        // with zero visible standard meshes. Allow them in connected `d2r-client` too (678/720 -> 687/720; `D2R_EFFECTS_ONLY_ACTORS=0` off).
        let effects_only = !definition.models.is_empty()
            && definition.models.iter().all(|model| model.visible_layers == 0x4000_0000)
            && std::env::var("D2R_EFFECTS_ONLY_ACTORS").map_or(true, |v| v.trim() != "0");
        let effects_preview = preview && definition.models.iter().all(|model| model.visible_layers == 0x4000_0000);
        let objfx_entities: std::collections::BTreeSet<&str> = if preview || effects_only || objfx_context_on() {
            root["entities"].as_array().into_iter().flatten()
                .filter(|entity| entity["components"].as_array().into_iter().flatten().any(|component| {
                    component["type"] == "ObjectEffectDefinitionComponent"
                        && component["filename"].as_str().is_some_and(|file| !file.is_empty())
                }))
                .filter_map(|entity| entity["name"].as_str()).collect()
        } else {
            Default::default()
        };
        // The unit parts a skill1 SpawnObjectEffect of the summon targets.
        let s1_parts: std::collections::BTreeSet<String> = if s1_objfx_on() && S1_DRAWN_CONTEXT.iter().any(|e| e.eq_ignore_ascii_case(entity_path)) {
            d2r_assets::actor::skeleton_parent_dir(&definition.skeleton)
                .and_then(|dir| source.read(&format!("{dir}/animation/combined.timelines")).ok())
                .and_then(|a| serde_json::from_slice::<Value>(a.bytes()).ok())
                .map(|tl| tl["timelines"]["skill1"]["animationEvents"].as_array().into_iter().flatten()
                    .filter(|e| e["type"] == "SpawnObjectEffect")
                    .filter_map(|e| e["eventParams"].as_array()?.iter().find(|p| p["parameterName"] == "unitPart")?["value"].as_str().map(str::to_string))
                    .collect())
                .unwrap_or_default()
        } else {
            Default::default()
        };
        let mut material_groups = Vec::new();
        let mut embedded_bones: Vec<d2r_animation::Bone> = Vec::new();
        let frontend_tint = variant == "frontend" && frontend_item_tint_enabled();
        for component in &definition.models {
            let original = diagnostic_lod_path(&component.logical_filename, lod)?;
            let preferred = (lod == 0).then(|| d2r_map::model_detail::selected(&component.logical_filename)).flatten();
            let mut path = preferred.unwrap_or_else(|| original.clone());
            let mut bytes = source.read(&path);
            if path != original && bytes.as_ref().is_err_and(|e| e.to_string().contains("not in the game storage")) {
                path = original;
                bytes = source.read(&path);
            }
            // A declared component whose model file is absent from the installed
            // storage is withheld and listed, not a failed actor. SOURCE: the Dark Hunter / Dark Spearwoman definitions
            // declare `special3_lit.model`, absent from the catalog (wiki Act I monster animation and sound: "recorded
            // as a missing dependency"; the approved renders draw without it). HYPOTHESIS: the original draws nothing
            // for it; its handling of a missing model is UNRESOLVED.
            let asset = match bytes {
                Ok(a) => a,
                Err(e) if {
                    let msg = e.to_string();
                    msg.contains("not in the game storage") || msg.contains("NotFound")
                } => {
                    withheld.push(json!({"component": component.name, "model": path, "status": format!("withheld: declared model absent from the installed storage ({e}); not drawn")}));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let mut reader = Reader::new(asset.bytes())?;
            let model = read_model(&mut reader)?;
            if component.part == "rarm" {
                let variant_or_path = if component.variant.is_empty() {
                    path.as_str()
                } else {
                    component.variant.as_str()
                };
                warlock_rarm_mask_channel = d2r_assets::warlock_effects::rarm_mask_channel(variant_or_path);
            }
            let material_blocks = if preview || connected_ghost_materials {
                match emissive::material_blocks(&path, asset.bytes()) {
                    Ok(blocks) => blocks,
                    Err(error) => {
                        println!("906 Bestiary source material {path}: {error}");
                        BTreeMap::new()
                    }
                }
            } else { BTreeMap::new() };
            if std::env::var_os("D2R_MODEL_DETAIL_TRACE").is_some() {
                println!("906 ModelDetail actor={entity_path} material_model={path} triangles={} vertices={}",
                    model.meshes.iter().map(|m| m.indices.len()/3).sum::<usize>(),
                    model.meshes.iter().map(|m| m.vertices.len()).sum::<usize>());
            }
            for (mesh_index, m) in model.meshes.iter().enumerate() {
                let visible = m.render_layer & component.visible_layers != 0;
                let admitted = m.render_layer & component.admitted_layers != 0;
                let fields: Vec<Value> = m
                    .raw_vertices
                    .fields()
                    .iter()
                    .map(|f| json!({"name":f.name,"kind":f.original_kind,"array":f.array_len,"offset":f.offset,"bytes":f.byte_size}))
                    .collect();
                let maps: Vec<Value> = m.groups.iter().map(|g| json!(g.texture_maps)).collect();
                mesh_receipts.push(json!({"component":component.name,"model":path,"mesh":m.name,"render_layer":m.render_layer,
                    "visible_layers":component.visible_layers,"drawn":visible,"skinned":m.skinned,"vertices":m.vertices.len(),
                    "indices":m.indices.len(),"vertex_scale":m.vertex_scale,"stride":m.raw_vertices.stride(),"fields":fields,"group_maps":maps}));
                let objfx_context = objfx_entities.contains(component.entity.as_str());
                let rigid = if objfx_context && !m.skinned {
                    m.rigid_bone.as_deref().and_then(|b| skeleton.bones.iter().position(|s| s.name == b))
                } else {
                    None
                };
                if let Some(bone) = rigid {
                    let vertices = m.vertices.iter().map(|v| (v.position, v.normal, [bone as u32, 0, 0, 0], [1., 0., 0., 0.])).collect();
                    parts.push(PartMesh { entity: component.entity.clone(), part: component.part.clone(), model: component.logical_filename.clone(), mesh: m.name.clone(), vertices });
                }
                if ((!visible && (!component.part.is_empty() || effects_preview || effects_only))
                    || objfx_context
                    || (!component.part.is_empty() && s1_parts.contains(&component.part))) && m.skinned {
                    if let Ok(palette) = bone_palette(m, &skeleton) {
                        let mut vertices = Vec::with_capacity(m.vertices.len());
                        for v in &m.vertices {
                            let mut skin = [0u32; 4];
                            for k in 0..4 {
                                if v.weights[k] != 0. {
                                    skin[k] = palette.get(v.joints[k] as usize).copied().unwrap_or(0);
                                }
                            }
                            vertices.push((v.position, v.normal, skin, v.weights));
                        }
                        parts.push(PartMesh { entity: component.entity.clone(), part: component.part.clone(), model: component.logical_filename.clone(), mesh: m.name.clone(), vertices });
                    }
                }
                if !visible && !admitted {
                    continue;
                }
                // A mesh admitted only for its timeline layer is left out when it cannot bind (the set still loads).
                let only_admitted = !visible;
                if only_admitted && !m.skinned {
                    mesh_receipts.last_mut().unwrap()["admitted_layer_withheld"] = json!("not skinned");
                    continue;
                }
                need(m.skinned, "drawn actor mesh is skinned")?;
                let embedded_bones_on = std::env::var_os("D2R_ACTOR_EMBEDDED_BONE").map_or(true, |v| v != "0");
                let palette = match bone_palette(m, &skeleton) {
                    Ok(palette) => palette,
                    Err(e) if preview || embedded_bones_on || connected_ghost_materials => {
                        let bone = match embedded_preview_bone(&mut reader, mesh_index, m, &loaded) {
                            Ok(bone) => bone,
                            Err(why) if only_admitted => {
                                mesh_receipts.last_mut().unwrap()["admitted_layer_withheld"] = json!(format!("{e}; {why}"));
                                continue;
                            }
                            Err(why) => return Err(bad(format!("{path} {}: {e}; {why}", m.name))),
                        };
                        mesh_receipts.last_mut().unwrap()["embedded_rigid_bone"] = json!(&bone.name);
                        let slot = embedded_bones.iter().position(|bound| bound.name == bone.name).unwrap_or_else(|| {
                            let slot = embedded_bones.len();
                            embedded_bones.push(bone);
                            slot
                        });
                        vec![(skeleton.bones.len() + slot) as u32]
                    }
                    Err(e) if only_admitted => {
                        mesh_receipts.last_mut().unwrap()["admitted_layer_withheld"] = json!(e.to_string());
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                let raw = &m.raw_vertices;
                let field = |name: &str, kind: u32, array: u32| -> Result<u32> {
                    let f = raw.field(name)?;
                    need(f.original_kind == kind && f.array_len == array, &format!("actor raw field {name} kind {kind} x{array}"))?;
                    Ok(f.offset)
                };
                let (po, no, to, uo) = (field("Position", 17, 4)?, field("Normal", 13, 4)?, field("Tangent", 13, 4)?, field("TextureCoordinates0", 21, 2)?);
                let mut vertices = Vec::with_capacity(m.vertices.len());
                for (i, v) in m.vertices.iter().enumerate() {
                    let row = raw.row(i as u32)?;
                    let p = &row[po as usize..po as usize + 8];
                    let k = (13. * snorm16(p, 3)).exp2();
                    let decoded = [snorm16(p, 0) * k, snorm16(p, 1) * k, snorm16(p, 2) * k];
                    for c in 0..3 {
                        decode_err = decode_err.max((decoded[c] - v.position[c]).abs());
                    }
                    let nr = &row[no as usize..no as usize + 4];
                    let tr = &row[to as usize..to as usize + 4];
                    let mut skin = [0u32; 4];
                    for k in 0..4 {
                        if v.weights[k] != 0. {
                            skin[k] = *palette.get(v.joints[k] as usize).ok_or_else(|| bad("joint outside the mesh palette"))?;
                        }
                    }
                    vertices.push(SourceVertex {
                        position: decoded,
                        normal: [snorm8(nr[0]), snorm8(nr[1]), snorm8(nr[2])],
                        normal_w: nr[3],
                        tangent: [snorm8(tr[0]), snorm8(tr[1]), snorm8(tr[2])],
                        tangent_w: tr[3],
                        uv: [row[uo as usize], row[uo as usize + 1], row[uo as usize + 2], row[uo as usize + 3]],
                        skin,
                        weights: v.weights,
                    });
                }
                let mut groups = vec![];
                let mut hair_groups = vec![];
                let mut caster_groups = vec![];
                let mut caster_cutouts = vec![];
                let mut skin_groups = vec![];
                let mut cutouts = Vec::new();
                for (source_group, g) in m.groups.iter().enumerate() {
                    // 1121 step 3: original StandardHair groups go to the hair programs.
                    let standard = ACTOR_MAPS.iter().all(|(_, n)| g.texture_maps.contains_key(*n));
                    let material = if standard { None } else { crate::map_hair::hair_material(asset.bytes(), &m.name, g.material)? };
                    if let Some(material) = material {
                        if !visible {
                            // An admitted layer's fur is not drawn: fur is not masked by layer.
                            continue;
                        }
                        // The
                        // original material texture helper takes the first `Maps` entry of the requested
                        // Usage. Only a name with NO entry binds the original default
                        // `data/hd/global/textures/black4x4_alb.texture` and the group is drawn (the installed
                        // Hell Bovine head_fur / tail_fur have no MaskTexture). An existing entry is never
                        // replaced; an existing entry with an empty file name refuses (group withheld, as the
                        // original registers no pass). Fallback: if the black texture itself cannot be read,
                        // or D2R_MISSING_MAP=skip (previous rule), the group is withheld and listed.
                        let missing_rule = std::env::var("D2R_MISSING_MAP").map_or(true, |v| v != "skip");
                        let mut maps = g.texture_maps.clone();
                        let lacking: Vec<&str> = crate::map_hair::HAIR_MAPS.iter().map(|(_, n)| *n).filter(|n| !g.texture_maps.contains_key(*n)).collect();
                        let empty: Vec<&str> = crate::map_hair::HAIR_MAPS.iter().map(|(_, n)| *n).filter(|n| g.texture_maps.get(*n).is_some_and(|p| p.is_empty())).collect();
                        let mut refusal = None;
                        if !empty.is_empty() {
                            refusal = Some(format!("StandardHair entries {empty:?} have no file name (the original helper refuses; no pass)"));
                        } else if !lacking.is_empty() && !missing_rule {
                            refusal = Some(format!("StandardHair group lacks {lacking:?} (D2R_MISSING_MAP=skip, previous rule)"));
                        } else {
                            for name in &lacking {
                                maps.insert(name.to_string(), d2r_map::generation::model_import::MISSING_MAP_TEXTURE.to_string());
                            }
                        }
                        if refusal.is_none() {
                            for (_, name) in crate::map_hair::HAIR_MAPS {
                                let path = maps.get(name).ok_or_else(|| bad(format!("{}: StandardHair map {name}", m.name)))?;
                                if textures.iter().any(|entry| entry.path() == path) {
                                    continue;
                                }
                                if path == d2r_map::generation::model_import::MISSING_MAP_TEXTURE {
                                    let read = (|| -> Result<_> {
                                        let bytes = source.read(path)?;
                                        LoadedTexture::decode(path.clone(), &bytes)
                                    })();
                                    match read {
                                        Ok(t) => textures.push(t),
                                        Err(e) => {
                                            refusal = Some(format!("original default {path} for {lacking:?} not readable ({e})"));
                                            break;
                                        }
                                    }
                                } else {
                                    let bytes = source.read(path)?;
                                    textures.push(LoadedTexture::decode(path.clone(), &bytes)?);
                                }
                            }
                        }
                        if let Some(why) = refusal {
                            withheld.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "maps": g.texture_maps,
                                "status": format!("withheld: {why}; not drawn")}));
                            continue;
                        }
                        hair_groups.push(crate::map_hair::HairGroup { source_group, first_index: g.first_index, index_count: g.index_count, maps, material });
                        continue;
                    }
                    // A VariantMaterial group with SkinShading != 0 also goes to the original
                    // skin program; its Standard draw below stays as the fallback (skipped while bound).
                    // An error here withholds this group from the skin (one line), never the actor load.
                    if crate::map_skin::skin_selected() && crate::map_skin::skin_maps_missing(&g.texture_maps).is_empty() {
                        let group = (|| -> Result<Option<crate::map_skin::SkinGroup>> {
                            let Some(material) = crate::map_skin::skin_material(asset.bytes(), &m.name, g.material)? else { return Ok(None) };
                            for (_, name) in crate::map_skin::SKIN_MAPS {
                                let path = &g.texture_maps[name];
                                if !textures.iter().any(|entry| entry.path() == path) {
                                    let bytes = source.read(path)?;
                                    textures.push(LoadedTexture::decode(path.clone(), &bytes)?);
                                }
                            }
                            Ok(Some(crate::map_skin::SkinGroup { first_index: g.first_index, index_count: g.index_count, material_name: g.material_name.clone(), maps: g.texture_maps.clone(), material }))
                        })();
                        match group {
                            Ok(Some(sg)) => skin_groups.push(sg),
                            Ok(None) => {}
                            Err(e) => println!("906 player skin WITHHELD for {} group at {} ({e}); the Standard substitution keeps drawing it", m.name, g.first_index),
                        }
                    }
                    // Groups whose original material is not the Standard set (e.g. the
                    // hair material: Albedo/Flow/HRT/Mask, or Grunge/Terrain/Water/Glass decal passes)
                    // have no opaque Standard pass here.
                    let withhold_non_std = std::env::var("D2R_ACTOR_WITHHOLD_GRUNGE").map_or(true, |v| v != "0");
                    if withhold_non_std
                        && let Some(tech) = g.technique.as_deref()
                        && matches!(tech, "GrungeMaterial" | "TerrainMaterial" | "WaterMaterial" | "GlassMaterial")
                    {
                        withheld.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "technique": tech, "maps": g.texture_maps,
                            "status": format!("unresolved: original {tech} pass (not drawn on opaque actor path)")}));
                        continue;
                    }
                    let missing: Vec<&str> = ACTOR_MAPS.iter().map(|(_, n)| *n).filter(|n| !g.texture_maps.contains_key(*n)).collect();
                    if !missing.is_empty() {
                        withheld.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "maps": g.texture_maps, "missing_standard_maps": missing,
                            "status": "unresolved: original non-Standard material (not drawn; no substitute maps)"}));
                        continue;
                    }
                    for (_, name) in ACTOR_MAPS {
                        let path = &g.texture_maps[name];
                        if !textures.iter().any(|entry| entry.path() == path) {
                            let bytes = source.read(path)?;
                            textures.push(LoadedTexture::decode(path.clone(), &bytes)?);
                        }
                    }
                    if loads_worn_mask(variant, &component.part, frontend_tint) {
                        load_worn_mask(source, &g.texture_maps, &mut textures, &mut unavailable_masks);
                    }
                    if zombie && let Some((cutoff,material)) = crate::map_zombie_surface::cutout(&mut reader, mesh_index, g.material)? {
                        let mask = g.texture_maps.get("MaskTexture").ok_or_else(||bad("Zombie cutout mask"))?;
                        if !textures.iter().any(|t|t.path()==mask) {
                            textures.push(LoadedTexture::decode(mask.clone(), &source.read(mask)?)?);
                        }
                        cutouts.push((cutoff,crate::map_skin::SkinGroup {first_index:g.first_index,index_count:g.index_count,material_name:g.material_name.clone(),maps:g.texture_maps.clone(),material}));
                    }
                    // `AlphaThresholdMaterial` meshes (such as Storm Caster `ashCarpet_lowShape` /
                    // `bits_lowShape`) require primary alpha-cutout discard (`CB4[0].x = AlphaThreshold`)
                    // and must not cast unmasked solid shadows onto the ground.
                    let primary_at = threshold::read_primary_alpha_threshold(
                        &mut reader,
                        mesh_index,
                        g.material,
                        source_group as u32,
                    )?;
                    if primary_at.is_none() {
                        caster_groups.push((g.first_index, g.index_count, crate::map_actor_shadow::material_double_sided(asset.bytes(), &m.name, Some(mesh_index), g.material)?));
                    }
                    let block = material_blocks.get(&(mesh_index, g.material, g.first_index, g.index_count))
                        .copied().unwrap_or_default();
                    if connected_ghost_materials && crate::map_actor_shadow::cuts_shadow(block[0]) && let Some(albedo) = g.texture_maps.get("AlbedoTexture") {
                        caster_cutouts.push((g.first_index, albedo.clone()));
                    }
                    if preview && let Some(material) = crate::map_ghostly::material(&mut reader, mesh_index, g.material, block)? {
                        ghost_materials.insert((meshes.len(), g.first_index), material);
                    }
                    if connected_ghost_materials
                        && let Some(&source_block) = material_blocks.get(&(mesh_index, g.material, g.first_index, g.index_count))
                    {
                        match crate::map_ghostly::material(&mut reader, mesh_index, g.material, source_block) {
                            Ok(Some(material)) => { ghost_materials.insert((meshes.len(), g.first_index), material); }
                            Ok(None) => {}
                            Err(error) => eprintln!("Ghostly {} group {}: {error}", m.name, g.first_index),
                        }
                    }
                    let mut block = if preview { block } else { [block[0], 0, 0, 0] };
                    let threshold_spec = if let Some((cutoff, spec)) = primary_at {
                        block[0] = cutoff.to_bits();
                        Some(spec)
                    } else {
                        None
                    };
                    groups.push(ActorGroup { first_index: g.first_index, index_count: g.index_count, material_name: g.material_name.clone(), maps: g.texture_maps.clone(), block, threshold: threshold_spec });
                    if preview {
                        material_groups.push((m.name.clone(), source_group));
                    }
                }
                if !hair_groups.is_empty() {
                    let raw_facts = crate::map_hair::check_raw28(raw, m)?;
                    let sets = if preview_hair_sets {
                        crate::map_hair::preview_sets::MaterialSets::read(&mut reader, mesh_index, m.groups.len())?
                    } else { None };
                    hair.push(crate::map_hair::HairMesh { sets, name: m.name.clone(), raw28: raw.bytes().to_vec(), indices: m.indices.clone(), palette: palette.clone(), groups: hair_groups, raw_facts });
                    sources.hair.push((component.part.clone(), component.variant.clone()));
                }
                for (cutoff, group) in cutouts {
                    let mesh = crate::map_skin::SkinMesh::new(raw, m, &palette, vec![group], meshes.len())?;
                    if let Some((_, meshes)) = zombie_cutouts.iter_mut().find(|(value, _)| *value == cutoff) {
                        meshes.push(mesh);
                    } else {
                        zombie_cutouts.push((cutoff, vec![mesh]));
                    }
                }
                if !skin_groups.is_empty() {
                    // The skin groups are also Standard groups, so this mesh is pushed to `meshes` at meshes.len().
                    match crate::map_skin::SkinMesh::new(raw, m, &palette, skin_groups, meshes.len()) {
                        Ok(mut s) => {
                            s.is_rarm = component.part == "rarm";
                            skin.push(s);
                        }
                        Err(e) => println!("906 player skin WITHHELD for {} ({e}); the Standard substitution keeps drawing it", m.name),
                    }
                }
                if !caster_groups.is_empty() {
                    match crate::map_hair::check_raw28(raw, m) {
                        Ok(_) => {
                            // The colour mesh is appended below. A cutout-only mesh or one
                            // without usable raw28 vertices has no entry in this caster list.
                            debug_assert!(!groups.is_empty());
                            caster_draw_meshes.push(meshes.len());
                            casters.push(crate::map_actor_shadow::CasterMesh { name: m.name.clone(), render_layer: m.render_layer, raw28: raw.bytes().to_vec(), indices: m.indices.clone(), palette: palette.clone(), groups: caster_groups, cutouts: caster_cutouts });
                            sources.casters.push((component.part.clone(), component.variant.clone()));
                        }
                        Err(e) => caster_withheld.push(json!({"mesh": m.name, "status": format!("unresolved: no raw28/palette caster input ({e})")})),
                    }
                }
                if !groups.is_empty() {
                    let raw28 = crate::map_hair::check_raw28(raw, m).ok().map(|_| raw.bytes().to_vec());
                    if connected_ghost_materials && raw28.is_none() {
                        for group in &groups { ghost_materials.remove(&(meshes.len(), group.first_index)); }
                    }
                    meshes.push(SourceMesh { name: m.name.clone(), render_layer: m.render_layer, vertices, indices: m.indices.clone().into(), groups, raw28, palette: palette.clone(), base_layers: component.visible_layers });
                    sources.meshes.push((component.part.clone(), component.variant.clone()));
                }
            }
        }
        if hair.iter().any(|m| m.sets.is_some()) {
            let dir = d2r_assets::actor::skeleton_parent_dir(&definition.skeleton).ok_or_else(|| bad("hair timeline directory"))?;
            let asset = source.read(&format!("{dir}/animation/combined.timelines"))?;
            let timelines: Value = serde_json::from_slice(asset.bytes()).map_err(bad)?;
            for mesh in &mut hair {
                if let Some(sets) = &mut mesh.sets { sets.read_switches(&mesh.name, &timelines)?; }
            }
        }
        // ord33 (BE12.zombie-neutral): run original Zombie neck stitching in BOTH Bestiary preview AND connected
        // selectable monster loads (`appearance::SELECTABLE_LABEL`) so live `zombie1..5` have zero neck gap.
        if (preview || variant == SELECTABLE_LABEL)
            && entity_path.eq_ignore_ascii_case(zombie_neck::ENTITY)
        {
            let count = zombie_neck::stitch(&mut meshes, &mut casters, &mut skin, &skeleton)?;
            if count > 0 {
                println!("906 Zombie: joined original neck surfaces ({count} primary head vertices, variant={variant})");
            }
        }
        let emissive = if preview && let Some(dir) = d2r_assets::actor::skeleton_parent_dir(&definition.skeleton)
            && let Ok(asset) = source.read(&format!("{dir}/animation/combined.timelines"))
            && let Ok(timelines) = serde_json::from_slice(asset.bytes()) {
            emissive::Animation::read(&timelines, &material_groups)
        } else { emissive::Animation::default() };
        skeleton.bones.extend(embedded_bones);
        need(!meshes.is_empty() || (effects_preview || effects_only) && !parts.is_empty(), "actor variant selects visible meshes or posed effect contexts")?;
        // Reflectance volumes of the hair materials (installed storage when the source lacks them).
        let mut reflectance: Vec<(String, std::sync::Arc<[u8]>, &'static str)> = vec![];
        for g in hair.iter().flat_map(|m| m.groups.iter()) {
            let path = &g.material.reflectance;
            if reflectance.iter().any(|(p, ..)| p == path) {
                continue;
            }
            match crate::map_hair::read_installed(source, path) {
                Ok((bytes, from)) => reflectance.push((path.clone(), bytes, from)),
                Err(e) => {
                    // Hair needs t13: without the original volume it is withheld (labelled).
                    println!("906 player hair WITHHELD (unresolved input: {path} ({e}))");
                    for m in hair.drain(..) {
                        for g in m.groups {
                            withheld.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "maps": g.maps,
                                "status": format!("unresolved: StandardHair reflectance {} not readable ({})", g.material.reflectance, e)}));
                        }
                    }
                    reflectance.clear();
                    break;
                }
            }
        }
        // Original hair/caster program containers from the installed game (never repository files).
        let shaders = if hair.is_empty() && casters.is_empty() && skin.is_empty() {
            None
        } else {
            match crate::map_hair::HairShaders::read(source) {
                Ok(s) if !skin.is_empty() => match crate::map_skin::read_shaders(source, &s) {
                    Ok(with_skin) => Some(with_skin),
                    Err(e) => {
                        println!("906 player skin WITHHELD ({e}); the Standard substitution keeps drawing these groups");
                        skin.clear();
                        Some(s)
                    }
                },
                Ok(s) => Some(s),
                Err(e) => {
                    println!("906 player hair WITHHELD ({e})");
                    for m in hair.drain(..) {
                        for g in m.groups {
                            withheld.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "maps": g.maps, "status": format!("unresolved: hair program container ({e})")}));
                        }
                    }
                    None
                }
            }
        };
        // Hair withheld above or a joined Zombie neck leaves the lists unparallel: no residency.
        if !sources.complete(meshes.len(), casters.len(), hair.len()) {
            sources = PreviewSources::default();
        }
        Ok((Self {
            entity: entity_path.to_string(),
            variant: variant.to_string(),
            lod,
            root_rotation,
            rotation_override,
            do_not_inherit_rotation,
            state_machine: definition.state_machine.clone(),
            skeleton: std::sync::Arc::new(skeleton),
            meshes: std::sync::Arc::new(meshes),
            emissive,
            parts: std::sync::Arc::new(parts),
            textures: std::sync::Arc::new(ActorTexturePayload::from_source(textures, source)),
            clips: std::sync::Arc::new(loaded),
            bundle_path,
            mesh_receipts,
            withheld,
            hair,
            casters,
            caster_draw_meshes: caster_draw_meshes.into(),
            caster_withheld,
            skin,
            zombie_cutouts,
            ghost_materials,
            hair_filter: None,
            shaders,
            reflectance,
            decode_err,
            skin4: std::sync::OnceLock::new(),
            full_clips: std::sync::OnceLock::new(),
            bindings: BindingCache::default(),
            pick_bounds: std::sync::OnceLock::new(),
            warlock_effects,
            warlock_rarm_mask_channel,
            preview_sources: sources,
        }, missing_clips))
    }
    fn clip(&self, name: &str) -> Result<&d2r_animation::Animation> {
        find_clip(self.clips_now(), name) // Clips_now
    }
    /// The track-to-bone tables of this set's skeleton and current clip list, built on first use.
    pub(crate) fn bindings(&self) -> std::sync::Arc<ClipBindings> {
        self.bindings.get(&self.skeleton, self.clips_now())
    }
    pub fn duration(&self, clip: &str) -> Result<f32> {
        Ok(self.clip(clip)?.duration)
    }
    /// diablo: the hidden skinned unit-part meshes (object-effect context models).
    pub fn parts(&self) -> std::sync::Arc<Vec<PartMesh>> {
        self.parts.clone()
    }
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }
    pub fn bound_bone_count(&self) -> usize {
        let mut used = std::collections::BTreeSet::new();
        for mesh in self.meshes.iter() {
            used.extend(mesh.palette.iter().copied());
        }
        used.len()
    }
    pub fn stage_inspection(&self) -> Value {
        let clips: std::collections::BTreeMap<String, f32> = self.clips_now().iter().map(|(n, a)| (n.clone(), a.duration)).collect();
        let meshes: Vec<Value> = self.meshes.iter().map(|m| json!({
            "name": m.name,
            "vertices": m.vertices.len(),
            "triangles": m.indices.len() / 3,
            "palette_bones": m.palette.len(),
            "groups": m.groups.len(),
            "materials": m.groups.iter().map(|g| json!({
                "material": g.material_name,
                "first_index": g.first_index,
                "index_count": g.index_count,
                "maps": g.maps,
            })).collect::<Vec<_>>(),
        })).collect();
        let textures: Vec<Value> = self.textures.metadata().iter().map(|t| json!({
            "path": t.path,
            "width": t.width,
            "height": t.height,
            "mip_count": t.mip_count,
            "format": format!("{:?}", t.format),
        })).collect();
        json!({
            "entity": self.entity,
            "variant": self.variant,
            "lod": self.lod,
            "state_machine": self.state_machine,
            "skeleton_bones": self.skeleton.bones.len(),
            "bound_bones": self.bound_bone_count(),
            "mesh_count": self.meshes.len(),
            "meshes": meshes,
            "texture_count": textures.len(),
            "textures": textures,
            "clips": clips,
            "hair_meshes": self.hair.len(),
            "skin_groups": self.skin.len(),
            "caster_meshes": self.casters.len(),
            "withheld_groups": self.withheld,
            "caster_withheld": self.caster_withheld,
        })
    }
    /// The source triangle list of body mesh `index`, in the vertex order of [`Self::skin`].
    pub fn mesh_indices(&self, index: usize) -> Option<&[u32]> {
        self.meshes.get(index).map(|mesh| mesh.indices.as_slice())
    }

    pub fn ghost_meshes(&self) -> Result<std::collections::BTreeMap<crate::map_ghostly::Material, Vec<crate::map_skin::SkinMesh>>> {
        use crate::map_skin::{SkinGroup, SkinMaterial, SkinMesh};
        let mut batches: std::collections::BTreeMap<_, Vec<_>> = std::collections::BTreeMap::new();
        for (i, mesh) in self.meshes.iter().enumerate() {
            let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
            for group in mesh.groups.iter() {
                let Some(&material) = self.ghost_materials.get(&(i, group.first_index)) else { continue };
                // Optional maps bound by this Ghostly shader key (MaskTexture, ThicknessTexture,
                // threshold maps) default to black4x4 when absent or empty; existing entries stay.
                let mut maps = group.maps.clone();
                for name in material.fallback_maps() {
                    if maps.get(name).is_none_or(String::is_empty) {
                        maps.insert(name.to_owned(), d2r_map::generation::model_import::MISSING_MAP_TEXTURE.to_owned());
                    }
                }
                groups.entry(material).or_default().push(SkinGroup {
                    first_index: group.first_index, index_count: group.index_count, material_name: group.material_name.clone(), maps,
                    material: SkinMaterial { skin_shading: f32::from(u8::from(material.skin)), kind: 0 },
                });
            }
            for (material, groups) in groups {
                let raw = mesh.raw28.as_ref().ok_or_else(|| bad(format!("Ghostly {} lacks an original skinned vertex stream", mesh.name)))?;
                batches.entry(material).or_default().push(SkinMesh {
                    name: mesh.name.clone(), body_mesh: i, raw28: raw.clone(), palette: mesh.palette.clone(),
                    indices: mesh.indices.to_vec(), raw_facts: Value::Null, groups, is_rarm: false,
                });
            }
        }
        Ok(batches)
    }

    /// Draw identities for meshes hidden by a source timeline layer mask.
    pub fn preview_hidden_layers(&self, mask: u32) -> Vec<(usize, u32)> {
        self.meshes.iter().enumerate().filter(|(index, _)| !self.preview_mesh_visible(*index, mask))
            .flat_map(|(index, mesh)| mesh.groups.iter().map(move |group| (index, group.first_index)))
            .collect()
    }

    pub fn preview_mesh_visible(&self, index: usize, mask: u32) -> bool {
        self.meshes.get(index).is_some_and(|mesh| mesh.render_layer & mask != 0)
    }

    /// Colour mesh indices in body caster order. Hair has its own mask and index space.
    pub fn caster_draw_meshes(&self) -> &[usize] {
        &self.caster_draw_meshes
    }

    /// Draw identities (mesh, first index) of the drawn meshes flagged in `hidden`.
    pub fn preview_hidden_meshes(&self, hidden: &[bool]) -> Vec<(usize, u32)> {
        self.meshes.iter().enumerate().filter(|(index, _)| hidden.get(*index).copied().unwrap_or(false))
            .flat_map(|(index, mesh)| mesh.groups.iter().map(move |group| (index, group.first_index)))
            .collect()
    }

    /// Each drawn mesh's (render layer, authored model mask); a mesh loaded for a timeline layer has no overlap.
    pub fn mesh_layers(&self) -> Vec<(u32, u32)> {
        self.meshes.iter().map(|mesh| (mesh.render_layer, mesh.base_layers)).collect()
    }

    /// The timelines file beside the set's animation bundle (None when the set has no bundle file).
    pub fn timelines_path(&self) -> Option<String> {
        self.bundle_path.strip_suffix("combined.animations").map(|dir| format!("{dir}combined.timelines"))
    }

    /// The timelines file a set of `definition` reads its clips beside ([`Self::timelines_path`] before the load).
    pub fn timelines_path_for(source: &mut dyn AssetSource, entity_path: &str, definition: &ActorDefinition) -> Result<Option<String>> {
        let bundle = Self::animation_bundle_path(source, entity_path, definition)?;
        Ok(bundle.strip_suffix("combined.animations").map(|dir| format!("{dir}combined.timelines")))
    }

    #[doc(hidden)]
    pub fn mesh_has_bone_weight(&self, mesh_name: &str, bone_idx: u32, min_weight: f32) -> bool {
        self.meshes.iter().find(|m| m.name == mesh_name).is_some_and(|m| {
            m.vertices
                .iter()
                .any(|v| v.skin.iter().zip(v.weights).any(|(&j, w)| j == bone_idx && w > min_weight))
        })
    }

    pub fn has_preview_emissive(&self) -> bool {
        !self.emissive.draws.is_empty()
            || self.meshes.iter().any(|mesh| mesh.groups.iter().any(|group| group.block[3] != 0))
    }
    /// Applies per-group PS `b4` scalar blocks `(mesh_name, first_index, index_count) -> block`
    /// onto matching mesh groups. Returns the count of groups updated to a nonzero block.
    pub fn apply_group_blocks(
        &mut self,
        blocks: &std::collections::BTreeMap<(String, u32, u32), [u32; 4]>,
    ) -> usize {
        let Some(meshes) = std::sync::Arc::get_mut(&mut self.meshes) else {
            return 0;
        };
        let mut applied = 0usize;
        for mesh in meshes {
            for g in &mut mesh.groups {
                if let Some(&block) = blocks.get(&(mesh.name.clone(), g.first_index, g.index_count)) {
                    g.block = block;
                    if block != [0; 4] {
                        applied += 1;
                    }
                }
            }
        }
        applied
    }
    /// Original pose matrices of `clip` at `seconds` (inside the clip).
    pub fn pose_matrices(&self, clip: &str, seconds: f32) -> Result<d2r_animation::Pose> {
        pose_parts(&self.bindings(), clip, seconds)
    }
    /// The shared skeleton and clips (read only).
    pub fn skeleton(&self) -> &d2r_assets::skeleton::Skeleton {
        &self.skeleton
    }
    pub fn clips(&self) -> &[(String, d2r_animation::Animation)] {
        self.clips_now() // Clips_now
    }
    /// Pose matrices of a [`PoseKey`] (original, or the AUTHORED crossfade).
    pub fn pose_matrices_key(&self, key: &PoseKey) -> Result<d2r_animation::Pose> {
        pose_key_parts(&self.bindings(), key)
    }
    /// [`Self::skin_into`] of a [`PoseKey`].
    pub fn skin_into_key(&self, key: &PoseKey, out: &mut Vec<Vec<u8>>) -> Result<()> {
        skin_parts_into(&self.bindings(), &self.meshes, key, out, skin_threads())?;
        Ok(())
    }
    /// [`Self::skin_into_key`] returning the already-computed [`d2r_animation::Pose`].
    pub fn skin_into_key_with_pose(&self, key: &PoseKey, out: &mut Vec<Vec<u8>>) -> Result<d2r_animation::Pose> {
        skin_parts_into(&self.bindings(), &self.meshes, key, out, skin_threads())
    }
    pub fn bone_names(&self) -> Vec<&str> {
        self.skeleton.bones.iter().map(|b| b.name.as_str()).collect()
    }
    pub fn embedded_rigid_bones(&self) -> impl Iterator<Item = &str> {
        self.mesh_receipts.iter().filter_map(|r| r["embedded_rigid_bone"].as_str())
    }
    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.skeleton.bones.iter().position(|b| b.name == name)
    }
    /// CPU-skin every drawn mesh at `seconds` of `clip` and re-encode it to raw20
    /// (model space). Returns the raw20 arrays (mesh order) and per-mesh facts.
    pub fn skin(&self, clip: &str, seconds: f32) -> Result<(Vec<Vec<u8>>, Vec<Value>)> {
        self.skin_posed(&self.pose_matrices(clip, seconds)?)
    }
    fn skin_posed(&self, pose: &d2r_animation::Pose) -> Result<(Vec<Vec<u8>>, Vec<Value>)> {
        let mut out = Vec::with_capacity(self.meshes.len());
        let mut facts = Vec::with_capacity(self.meshes.len());
        let mut posed = Vec::new();
        for m in self.meshes.iter() {
            let mut raw20 = Vec::new();
            let (bounds, w) = skin_mesh(m, &pose.skin, &mut posed, &mut raw20)?;
            facts.push(json!({"mesh": m.name, "posed_bounds": bounds, "position_w": w}));
            out.push(raw20);
        }
        Ok((out, facts))
    }
    /// The per-frame form of [`Self::skin`]. Same raw20 bytes, no
    /// facts, `out` reused (one array per mesh, cleared and refilled); with more than one thread
    /// (`D2R_SKIN_THREADS`) the meshes are split over scoped threads (the calling thread takes
    /// the first share), balanced by vertex count. Each mesh is encoded by the same [`skin_mesh`], so the split does not
    /// change any byte (CPU test `skin_into_equals_skin`). AUTHORED host scheduling.
    pub fn skin_into(&self, clip: &str, seconds: f32, out: &mut Vec<Vec<u8>>) -> Result<()> {
        self.skin_into_with(clip, seconds, out, skin_threads())
    }
    /// CPU-skin every drawn mesh from an explicit skin matrix palette into `out` (one raw20 buffer per mesh).
    pub fn skin_from_matrices(&self, skin: &[d2r_animation::Matrix], out: &mut Vec<Vec<u8>>) -> Result<()> {
        out.resize_with(self.meshes.len(), Vec::new);
        let mut posed = Vec::new();
        for (m, raw20) in self.meshes.iter().zip(out.iter_mut()) {
            let _ = skin_mesh(m, skin, &mut posed, raw20)?;
        }
        Ok(())
    }
    fn skin_into_with(&self, clip: &str, seconds: f32, out: &mut Vec<Vec<u8>>, threads: usize) -> Result<()> {
        skin_parts_into(&self.bindings(), &self.meshes, &PoseKey::plain(clip, seconds), out, threads)?;
        Ok(())
    }
    /// XZ footprint radius of the posed model about the actor origin, world HD units: max over
    /// `samples` evenly spaced times of `clip` and every drawn mesh's CPU-skinned vertex of
    /// hypot(x, z) after the entity root rotation. Yaw-invariant (a disc), unit model->world
    /// scale as `actor_world`. Read back from the raw20 encoding (error <= one i16 step).
    pub fn footprint_radius_hd(&self, clip: &str, samples: usize) -> Result<f32> {
        need(samples > 0, "footprint samples")?;
        let duration = self.duration(clip)?;
        let r = actor_world(self.root_rotation, 0., [0.; 3])?;
        let mut radius = 0f32;
        for i in 0..samples {
            let t = (duration * i as f32 / samples as f32).min((duration - 1e-4).max(0.));
            let (raw, facts) = self.skin(clip, t)?;
            for (raw20, f) in raw.iter().zip(&facts) {
                let w = f["position_w"].as_i64().ok_or_else(|| bad("posed position exponent"))? as i16;
                let k = exponent_scale(w) / 32767.;
                for v in raw20.chunks_exact(20) {
                    let p: Vec<f32> = (0..3).map(|c| i16::from_le_bytes([v[2 * c], v[2 * c + 1]]) as f32 * k).collect();
                    let x = p[0] * r[0] + p[1] * r[4] + p[2] * r[8];
                    let z = p[0] * r[2] + p[1] * r[6] + p[2] * r[10];
                    radius = radius.max(x.hypot(z));
                }
            }
        }
        need(radius.is_finite() && radius > 0., "finite footprint radius")?;
        Ok(radius)
    }
    /// A full drawable pose (meshes, indices, groups, shared textures) for `bind`.
    pub fn pose(&self, clip: &str, seconds: f32) -> Result<ActorPose> {
        self.pose_key(&PoseKey::plain(clip, seconds))
    }
    /// [`Self::pose`] of a [`PoseKey`] (the receipt names the incoming clip).
    pub fn pose_key(&self, key: &PoseKey) -> Result<ActorPose> {
        let (clip, seconds) = (key.clip.as_str(), key.t);
        let (raw, facts) = self.skin_posed(&self.pose_matrices_key(key)?)?;
        let duration = self.clip(clip)?.duration;
        let mut receipts = self.mesh_receipts.clone();
        let mut drawn = receipts.iter_mut().filter(|r| r["drawn"] == true);
        for f in &facts {
            if let Some(r) = drawn.next() {
                r["posed_bounds"] = f["posed_bounds"].clone();
                r["position_w"] = f["position_w"].clone();
            }
        }
        let meshes = self
            .meshes
            .iter()
            .zip(raw)
            .map(|(m, raw20)| ActorMesh {
                name: m.name.clone(),
                raw20,
                indices: m.indices.clone(),
                groups: m.groups.iter().map(|g| ActorGroup { first_index: g.first_index, index_count: g.index_count, material_name: g.material_name.clone(), maps: g.maps.clone(), block: g.block, threshold: g.threshold.clone() }).collect::<Vec<_>>().into(),
            })
            .collect();
        Ok(ActorPose { meshes, textures: self.textures.clone(), root_rotation: self.root_rotation, receipt: self.receipt(clip, duration, seconds, receipts).into() })
    }
    fn receipt(&self, clip: &str, duration: f32, seconds: f32, meshes: Vec<Value>) -> Value {
        let tex: Vec<Value> = self
            .textures.metadata()
            .iter()
            .map(|t| json!({"path":t.path,"tag":t.source_format,"format":format!("{:?}",t.format),"size":[t.width,t.height],"mips":t.mip_count}))
            .collect();
        json!({
            "entity": self.entity, "variant": self.variant, "bones": self.skeleton.bones.len(),
            "animations": self.bundle_path, "clip": clip, "clip_duration": duration, "pose_seconds": seconds, "lod": self.lod,
            "root_rotation_applied": self.root_rotation, "rotation_override_stored": self.rotation_override, "do_not_inherit_rotation": self.do_not_inherit_rotation, "raw_decode_vs_model_max_abs": self.decode_err,
            "meshes": meshes, "drawn_meshes": self.meshes.len(), "withheld_groups": self.withheld, "textures": tex,
            "skinning": "CPU linear blend of pose_original skin matrices over the original mesh palettes; normal/tangent by the blended linear part, renormalized",
            "substitutions": SUBSTITUTIONS,
        })
    }
}

/// Pose the installed Diablo at `seconds` of `clip` and re-encode every visible
/// torso mesh (LOD `lod`) to raw20 in model space.
pub fn pose_diablo(source: &mut dyn AssetSource, clip: &str, seconds: f32, lod: u32) -> Result<ActorPose> {
    ActorSet::load(source, DIABLO_ENTITY, "lit", &[clip], lod)?.pose(clip, seconds)
}

/// Row-vector world of the actor: entity root rotation, then `yaw` about +Y, then
/// translation to `at`. Units: model units = map world units (unverified).
pub fn actor_world(root_rotation: [f32; 4], yaw: f32, at: [f32; 3]) -> Result<[f32; 16]> {
    let r = d2r_animation::compose(&d2r_animation::Transform { flags: 2, translation: [0.; 3], rotation: root_rotation, scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.] })?;
    let (s, c) = (yaw * 0.5).sin_cos();
    let y = d2r_animation::compose(&d2r_animation::Transform { flags: 3, translation: at, rotation: [0., s, 0., c], scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.] })?;
    Ok(d2r_animation::multiply(&r, &y))
}

/// Bound terrain windows by key (the host's `bound` map), for [`donor`].
pub type TerrainWindows = std::collections::BTreeMap<String, crate::map_terrain::TerrainWindow>;

/// Prefix of a donor key taken from a terrain window ([`donor`]).
pub const TERRAIN_DONOR: &str = "terrain:";

/// HOST POLICY (root 2026-11-19, option b): the donor of an actor at `at`.
/// 1. A bound Standard window with an admitted draw: the owner window, else the current donor,
///    else the first bound one (the existing rule).
/// 2. Only when no bound Standard window has a draw: the owner terrain window, else the nearest
///    bound terrain window (window-key distance). Key `terrain:<window>`.
pub fn donor(
    at: [f32; 3],
    current: Option<&str>,
    windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
    terrain: &TerrainWindows,
) -> Option<String> {
    let own = d2r_map::map_vfx::owner_window([at[0] as f64, 0., at[2] as f64]);
    let owner = d2r_map::map_vfx::window_name(own);
    let usable = |k: &str| windows.get(k).is_some_and(|w| !w.facts().models.is_empty());
    if usable(&owner) {
        return Some(owner);
    }
    if let Some(c) = current.filter(|c| usable(c)) {
        return Some(c.to_string());
    }
    if let Some(k) = windows.keys().find(|k| usable(k)) {
        return Some(k.clone());
    }
    if terrain.contains_key(&owner) {
        return Some(format!("{TERRAIN_DONOR}{owner}"));
    }
    terrain
        .keys()
        .filter_map(|k| d2r_map::map_vfx::parse_window(k).ok().map(|w| (((w.0 - own.0) as i64).pow(2) + ((w.1 - own.1) as i64).pow(2), k)))
        .min()
        .map(|(_, k)| format!("{TERRAIN_DONOR}{k}"))
}

/// Donor inputs (source bank, environment images 34/35/37) of a [`donor`] key.
/// Standard window: draw 0's source bank and images. Terrain window (HOST POLICY): the window's
/// original root constants, which the window producer uses as every Standard draw's template
/// (`d2r_map` window_packets `build_with`: terrain bank = `root_constants`; each Standard draw =
/// the same bytes with the VS/PS CB4 roots 4 and 18 zeroed, then world/normal/sign rows), with
/// roots 4 and 18 zeroed as the producer does, and the window's t34/t35/t37. No value is authored.
pub fn donor_inputs(
    key: &str,
    windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
    terrain: &TerrainWindows,
) -> Result<(Vec<u8>, Vec<(u32, wgpu::TextureView)>)> {
    match key.strip_prefix(TERRAIN_DONOR) {
        None => windows.get(key).ok_or_else(|| bad(format!("donor window {key} not bound")))?.actor_donor(),
        Some(k) => {
            let t = terrain.get(k).ok_or_else(|| bad(format!("terrain donor window {k} not bound")))?;
            let mut bank = t.original_bank().to_vec();
            need(bank.len() == BANK_BYTES, "whole28 terrain bank")?;
            for root in [4usize, 18] {
                bank[root * 1536..(root + 1) * 1536].fill(0);
            }
            Ok((bank, t.donor_images()?))
        }
    }
}

/// D2R_DONOR_PARITY=1 diagnostic: in the first window bound as both Standard (with a draw)
/// and terrain, compare the terrain donor bank with the Standard draw-0 donor bank, root 0 excluded
/// (per-draw world/normal/sign rows that the actor overwrites or the setter recomputes). Returns
/// the console line, or None when no such window is bound.
pub fn donor_parity(
    windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
    terrain: &TerrainWindows,
) -> Option<String> {
    let k = windows.iter().find(|(k, w)| !w.facts().models.is_empty() && terrain.contains_key(*k)).map(|(k, _)| k.clone())?;
    let line = (|| -> Result<String> {
        let (std_bank, _) = donor_inputs(&k, windows, terrain)?;
        let (ter_bank, images) = donor_inputs(&format!("{TERRAIN_DONOR}{k}"), windows, terrain)?;
        let mut differing = vec![];
        let mut words = 0usize;
        for root in 1..28 {
            let (a, b) = (&std_bank[root * 1536..(root + 1) * 1536], &ter_bank[root * 1536..(root + 1) * 1536]);
            let n = a.chunks(4).zip(b.chunks(4)).filter(|(x, y)| x != y).count();
            if n > 0 {
                differing.push(format!("root {root}: {n} words"));
                words += n;
            }
        }
        let root0: usize = std_bank[..1536].chunks(4).zip(ter_bank[..1536].chunks(4)).filter(|(x, y)| x != y).count();
        Ok(format!(
            "906 donor parity (diablo) window {k}: roots 1..27 {} ({words} differing words{}{}); root 0 differs in {root0} words (per-draw rows, not compared); terrain images {:?}",
            if words == 0 { "EQUAL" } else { "DIFFER" },
            if differing.is_empty() { "" } else { ": " },
            differing.join(", "),
            images.iter().map(|i| i.0).collect::<Vec<_>>()
        ))
    })();
    Some(line.unwrap_or_else(|e| format!("906 donor parity (diablo) window {k}: ERROR {e}")))
}

/// Donor source bank with the actor's world rows (0..3) and tangent sign (row 16).
/// Root 0 normal rows are recomputed by the canonical setter every frame.
pub fn actor_source_bank(donor: &[u8], world: &[f32; 16]) -> Result<Vec<u8>> {
    need(donor.len() == BANK_BYTES, "whole28 donor bank")?;
    let mut b = donor.to_vec();
    actor_source_bank_in_place(&mut b, world)?;
    Ok(b)
}

/// Fast actor/held-item staging (zero-alloc root16 body tint, reused scratch source_bank
/// in `InstancedModels::stage_terrain`, and solo fast path in `Others::stage_with_fitted_body`;
/// `D2R_ACTOR_FAST_STAGE=0`: legacy per-instance clones and full solo peer pass).
pub fn actor_fast_stage_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ACTOR_FAST_STAGE").map_or(true, |v| v.trim() != "0"))
}

/// Mutate `bank` root 0 world matrix (0..64) and tangent sign (256..260) in place,
/// avoiding a 43 KiB `Vec<u8>` allocation and memcpy every frame (`D2R_ACTOR_BANK_INPLACE=0` off).
pub fn actor_source_bank_in_place(bank: &mut [u8], world: &[f32; 16]) -> Result<()> {
    need(bank.len() == BANK_BYTES, "whole28 donor bank")?;
    for (k, v) in world.iter().enumerate() {
        bank[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let mirrored = crate::map_standard::mirror_selector(world);
    let at = crate::map_standard::TANGENT_SIGN_AT;
    bank[at..at + 4].copy_from_slice(&crate::map_standard::tangent_sign(mirrored).to_le_bytes());
    Ok(())
}

fn wgpu_format(t: &Texture) -> Result<wgpu::TextureFormat> {
    use d2r_assets::texture::SourceViewFormat as S;
    Ok(match t.source_view_format()? {
        S::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        S::Bc1RgbaUnorm => wgpu::TextureFormat::Bc1RgbaUnorm,
        S::Bc1RgbaUnormSrgb => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        S::Bc3RgbaUnorm => wgpu::TextureFormat::Bc3RgbaUnorm,
        S::Bc3RgbaUnormSrgb => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        S::Bc4RUnorm => wgpu::TextureFormat::Bc4RUnorm,
        S::Bc5RgUnorm => wgpu::TextureFormat::Bc5RgUnorm,
    })
}
/// Upload an actor's original textures once (shared by every rebind).
pub fn upload_textures(device: &wgpu::Device, queue: &wgpu::Queue, textures: &[(String, Texture)]) -> Result<Vec<(String, wgpu::TextureView)>> {
    upload_textures_at(device, queue, textures, d2r_assets::texture::TextureQuality::startup())
}

/// [`upload_textures`] at an explicit Texture Quality tier. `TextureQuality::VeryHigh` keeps every
/// stored mip, for inputs the original loads outside its single-texture loader: its terrain material array
/// creator never applies Texture Quality.
pub fn upload_textures_at(
    device: &wgpu::Device, queue: &wgpu::Queue, textures: &[(String, Texture)], quality: d2r_assets::texture::TextureQuality,
) -> Result<Vec<(String, wgpu::TextureView)>> {
    textures.iter().map(|(p, t)| Ok((p.clone(), upload(device, queue, p, t, quality)?))).collect()
}
pub fn payload_views(
    device: &wgpu::Device, queue: &wgpu::Queue, label: &str, payload: &std::sync::Arc<ActorTexturePayload>,
) -> Result<Vec<(String, wgpu::TextureView)>> {
    payload_views_observed(device, queue, label, payload, |_| {})
}

pub fn payload_views_observed(
    device: &wgpu::Device, queue: &wgpu::Queue, label: &str,
    payload: &std::sync::Arc<ActorTexturePayload>, observe: impl FnOnce(&'static str),
) -> Result<Vec<(String, wgpu::TextureView)>> {
    match crate::views_ahead::for_device(device) {
        Some(owner) => owner.get_or_upload_observed(label, payload, observe),
        None => {
            observe("direct_inline");
            upload_textures(device, queue, payload.snapshot()?.as_slice())
        }
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, path: &str, t: &Texture, quality: d2r_assets::texture::TextureQuality) -> Result<wgpu::TextureView> {
    let selected = quality.image(path, t);
    let t = selected.as_ref();
    let descriptor = actor_texture_descriptor(t)?;
    let view = create_actor_view(device, queue, path, t, &descriptor);
    crate::views_ahead::trace_direct_upload(path, t, &view);
    Ok(view)
}

/// Actor views always cover the complete LayerMajor upload using the default view.
pub(super) fn actor_texture_descriptor(t: &Texture) -> Result<wgpu::TextureDescriptor<'static>> {
    let format = wgpu_format(t)?;
    if t.format != Format::Rgba8 {
        need(t.width % 4 == 0 && t.height % 4 == 0, "block-aligned original texture")?;
    }
    // perfb order 11: an actor payload decode leaves the upper levels its tier discards hollow; only the
    // tier's selection may reach an upload.
    need(t.mips.iter().all(|mip| !mip.bytes.is_empty()), "texture levels kept by the decode tier")?;
    Ok(wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 },
        mip_level_count: t.mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
}

pub(super) fn create_actor_view(device: &wgpu::Device, queue: &wgpu::Queue, path: &str, t: &Texture, descriptor: &wgpu::TextureDescriptor<'_>) -> wgpu::TextureView {
    use wgpu::util::DeviceExt;
    let mut data = Vec::with_capacity(t.mips.iter().map(|mip| mip.bytes.len()).sum());
    for mip in &t.mips {
        data.extend_from_slice(&mip.bytes);
    }
    let tex = device.create_texture_with_data(
        queue, &wgpu::TextureDescriptor { label: Some(path), ..descriptor.clone() },
        wgpu::util::TextureDataOrder::LayerMajor, &data,
    );
    tex.create_view(&Default::default())
}

/// CPU-posed raw20 rows of skinned meshes, keyed by (model path, source mesh index).
pub type Posed = std::collections::BTreeMap<(String, usize), Vec<u8>>;

struct ActorDraw {
    group1: wgpu::BindGroup,
    pipeline: Option<wgpu::RenderPipeline>,
    group0: Option<wgpu::BindGroup>,
    first: u32,
    count: u32,
    mesh: usize,
    emissive: Option<EmissiveDraw>,
    cutout: bool,
}

struct EmissiveDraw {
    buffer: wgpu::Buffer,
    initial: u32,
    current: u32,
}
/// GPU side of one posed actor bound to a donor window's lighting.
pub struct ActorGpu {
    source_bank: Vec<u8>,
    _source_buffer: wgpu::Buffer,
    root16: wgpu::Buffer,
    group0: wgpu::BindGroup,
    vbs: Vec<(wgpu::Buffer, wgpu::Buffer)>,
    draws: Vec<ActorDraw>,
    pipeline: wgpu::RenderPipeline,
    cutout: Option<wgpu::RenderPipeline>,
    /// Additive depth-EQUAL highlight pipeline (`StandardPipeline::highlight[0]`),
    /// matching Batch 25's warp doorway highlight (`base * (1 + highlightBrightnessAdjustment)`).
    highlight_pipeline: Option<wgpu::RenderPipeline>,
    pub receipt: Value,
    /// The unit's per-mesh bone palette (CB2 of the key-4 VS), the mesh's group 0, and its
    /// byte offset inside the palette buffer; empty on the raw20 path.
    palettes: Vec<(wgpu::Buffer, wgpu::BindGroup, u64)>,
    /// The distinct buffers of `palettes` and the rows each holds (None for a CPU-skinned actor).
    palette_buffers: Option<(std::sync::Arc<Vec<crate::palette_pack::BufferPlan>>, Vec<wgpu::Buffer>)>,
    /// The bytes last written to `root16` (empty = unknown).
    root16_written: std::sync::Mutex<Vec<u8>>,
    /// Per-instance dynamic `CB4` ring and `t14` threshold pipelines for secondary-threshold groups.
    threshold: Option<threshold::ThresholdGpu>,
}
/// The original key-4 GPU skin of the monster bodies (child module: it builds
/// [`ActorGpu`] with the same per-draw groups as [`ActorGpu::bind_views`]).
#[path = "map_gpuskin.rs"]
pub mod gpuskin;
/// The GlassMaterial groups kept for the forward glass pass.
#[path = "map_glass.rs"]
pub mod glass;
/// One resolved mesh of a held item's indexed vertex writes: its Standard mesh and its glass mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshSlot {
    pub standard: Option<usize>,
    pub glass: Option<usize>,
}
/// Per-unit copies of held item sets, the armor parts' colour draw and the action clips loaded after
/// locomotion (child module: private fields).
#[path = "equip_actor.rs"]
pub mod equip_actor;
pub mod bench_draw;
pub mod corpse_pick;
pub mod owner_pose;
pub mod gpu_pose;
pub mod leap_arc; // The Leap lift (legacy 3D vertical arc)
#[cfg(test)]
mod clip_bindings_tests;
/// What [`ActorGpu::bind_views`] binds besides the vertex buffers and group 0
/// (moved unchanged into [`bind_draws`], shared with the key-4 path).
struct BoundDraws {
    source_buffer: wgpu::Buffer,
    root16: wgpu::Buffer,
    draws: Vec<ActorDraw>,
    bound: Vec<Value>,
}
pub(crate) struct FrameQueue<'a>(pub(crate) &'a wgpu::Queue);

impl FrameQueue<'_> {
    pub(crate) fn write_buffer(&self, buf: &wgpu::Buffer, offset: u64, data: &[u8]) {
        crate::frame_upload::write(self.0, buf, offset, data);
    }
}

impl std::ops::Deref for FrameQueue<'_> {
    type Target = wgpu::Queue;
    fn deref(&self) -> &wgpu::Queue {
        self.0
    }
}

struct FrameWrite<'a>(&'a wgpu::Queue);

impl crate::upload::Write for FrameWrite<'_> {
    fn write(&mut self, buf: &wgpu::Buffer, offset: u64, data: &[u8]) {
        crate::frame_upload::write(self.0, buf, offset, data);
    }
}

impl ActorGpu {
    /// Writes steady-state root16 directly from a 1,536-byte root16 slice without
    /// requiring a full 43 KiB whole28 bank allocation.
    pub fn write_root16_slice(&self, queue: &wgpu::Queue, root16: &[u8]) -> Result<()> {
        self.write_root16_slice_via(&mut FrameWrite(queue), root16)
    }
    pub fn write_root16_slice_via(&self, w: &mut dyn crate::upload::Write, root16: &[u8]) -> Result<()> {
        need(root16.len() == 1536, "root16 slice")?;
        let r16 = crate::map_standard::steady_state_root16(root16);
        let mut last = self.root16_written.lock().unwrap_or_else(|e| e.into_inner());
        if crate::shared_bank::needs_write(&mut last, &r16, crate::shared_bank::donor_roots_on()) {
            w.write(&self.root16, 0, &r16);
        }
        Ok(())
    }
    /// PS CB2 = the steady root16 of this frame's bank (the player rows 18..20 follow
    /// the blended profile; the bind-time copy came from the first bank only).
    pub fn write_root16(&self, queue: &wgpu::Queue, bank: &[u8]) -> Result<()> {
        self.write_root16_via(&mut FrameWrite(queue), bank)
    }
    /// `write_root16` into any write sink (the monster stage's belt).
    pub fn write_root16_via(&self, w: &mut dyn crate::upload::Write, bank: &[u8]) -> Result<()> {
        need(bank.len() == BANK_BYTES, "whole28 bank")?;
        // Written only when the bytes change (the buffer holds the last written bytes);
        // D2R_DONOR_ROOTS=0 writes every frame.
        let r16 = crate::map_standard::steady_state_root16(&bank[16 * 1536..17 * 1536]);
        let mut last = self.root16_written.lock().unwrap_or_else(|e| e.into_inner());
        if crate::shared_bank::needs_write(&mut last, &r16, crate::shared_bank::donor_roots_on()) {
            w.write(&self.root16, 0, &r16);
        }
        Ok(())
    }
    /// `donor_images`: the donor window's original environment images (34 cube, 35, 37).
    /// `bank`: the frame's canonical setter (the same one the window's draws use).
    #[allow(clippy::too_many_arguments)]
    pub fn bind(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &BankRing,
        pose: &ActorPose,
        source_bank: Vec<u8>,
        first_bank: &[u8],
        donor_images: &[(u32, wgpu::TextureView)],
    ) -> Result<Self> {
        let views = upload_textures(device, queue, pose.textures.snapshot()?.as_slice())?;
        Self::bind_views(device, pipeline, ring, pose, source_bank, first_bank, donor_images, &views)
    }
    /// `bind` with the actor's original textures already uploaded (`upload_textures`).
    #[allow(clippy::too_many_arguments)]
    pub fn bind_views(
        device: &wgpu::Device,
        pipeline: &StandardPipeline,
        ring: &BankRing,
        pose: &ActorPose,
        source_bank: Vec<u8>,
        first_bank: &[u8],
        donor_images: &[(u32, wgpu::TextureView)],
        views: &[(String, wgpu::TextureView)],
    ) -> Result<Self> {
        Self::bind_views_with_lights(device, pipeline, ring, pose, source_bank, first_bank, donor_images, views, &pipeline.lights)
    }

    /// Bind the original actor shader to a private t4/t5/t8 light grid.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_views_with_lights(
        device: &wgpu::Device,
        pipeline: &StandardPipeline,
        ring: &BankRing,
        pose: &ActorPose,
        source_bank: Vec<u8>,
        first_bank: &[u8],
        donor_images: &[(u32, wgpu::TextureView)],
        views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3],
    ) -> Result<Self> {
        Self::bind_views_with_t13(device, pipeline, ring, pose, source_bank, first_bank, donor_images, views, lights, None, &[], None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_preview_views(
        device: &wgpu::Device, pipeline: &StandardPipeline, ring: &BankRing,
        pose: &ActorPose, source_bank: Vec<u8>, first_bank: &[u8],
        donor_images: &[(u32, wgpu::TextureView)], views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3], set: &ActorSet, shadows: Option<crate::map_standard::StandardShadows<'_>>,
    ) -> Result<Self> {
        Self::bind_views_with_t13(device, pipeline, ring, pose, source_bank, first_bank, donor_images,
            views, lights, None, &set.emissive.draws, None, shadows)
    }

    /// Bind a second preview material route over the same posed geometry and uploaded images.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_preview_shared_geometry(
        &self, device: &wgpu::Device, pipeline: &StandardPipeline, ring: &BankRing,
        pose: &ActorPose, first_bank: &[u8], donor_images: &[(u32, wgpu::TextureView)],
        views: &[(String, wgpu::TextureView)], lights: &[wgpu::Buffer; 3], set: &ActorSet, shadows: Option<crate::map_standard::StandardShadows<'_>>,
    ) -> Result<Self> {
        Self::bind_views_with_t13(device, pipeline, ring, pose, self.source_bank.clone(), first_bank, donor_images,
            views, lights, None, &set.emissive.draws, Some(&self.vbs), shadows)
    }

    pub(crate) fn animated_material(&self, mesh: usize, first: u32) -> Option<&wgpu::Buffer> {
        self.draws.iter().find(|d| d.mesh == mesh && d.first == first)?.emissive.as_ref().map(|m| &m.buffer)
    }

    pub fn write_preview_emissive(&mut self, queue: &wgpu::Queue, set: &ActorSet, clip: &str, pose_seconds: f32, elapsed: f64) {
        let seconds = emissive::sample_seconds(clip, pose_seconds, elapsed);
        for &index in &set.emissive.draws {
            let Some(material) = self.draws.get_mut(index).and_then(|draw| draw.emissive.as_mut()) else { continue };
            let next = set.emissive.value(clip, index, seconds).map_or(material.initial, f32::to_bits);
            if next != material.current {
                queue.write_buffer(&material.buffer, 12, &next.to_le_bytes());
                material.current = next;
            }
        }
    }

    #[cfg(feature = "map-viewer")]
    #[allow(clippy::too_many_arguments)]
    pub fn bind_detail_views(
        device: &wgpu::Device, pipeline: &StandardPipeline, ring: &BankRing, pose: &ActorPose,
        source_bank: Vec<u8>, first_bank: &[u8], donor_images: &[(u32, wgpu::TextureView)], views: &[(String, wgpu::TextureView)],
    ) -> Result<Self> {
        Self::bind_views_with_t13(device, pipeline, ring, pose, source_bank, first_bank, donor_images, views, &pipeline.lights, Some("DetailNormalTexture"), &[], None, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_views_with_t13( // Pub(crate) for spot_shadow::bind_views
        device: &wgpu::Device, pipeline: &StandardPipeline, ring: &BankRing, pose: &ActorPose,
        source_bank: Vec<u8>, first_bank: &[u8], donor_images: &[(u32, wgpu::TextureView)], views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3], t13: Option<&str>, emissive: &[usize], shared_geometry: Option<&[(wgpu::Buffer, wgpu::Buffer)]>, shadows: Option<crate::map_standard::StandardShadows<'_>>,
    ) -> Result<Self> {
        Self::bind_views_with_warlock(
            device, pipeline, ring, pose, source_bank, first_bank, donor_images, views, lights, t13, emissive, shared_geometry, shadows, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind_views_with_warlock(
        device: &wgpu::Device, pipeline: &StandardPipeline, ring: &BankRing, pose: &ActorPose,
        source_bank: Vec<u8>, first_bank: &[u8], donor_images: &[(u32, wgpu::TextureView)], views: &[(String, wgpu::TextureView)],
        lights: &[wgpu::Buffer; 3], t13: Option<&str>, emissive: &[usize], shared_geometry: Option<&[(wgpu::Buffer, wgpu::Buffer)]>, shadows: Option<crate::map_standard::StandardShadows<'_>>,
        warlock: Option<(&crate::warlock_gpu::WarlockEffectTextures, u32)>,
    ) -> Result<Self> {
        use wgpu::util::DeviceExt;
        need(first_bank.len() == BANK_BYTES && source_bank.len() == BANK_BYTES, "whole28 banks")?;
        let vbs = if let Some(shared) = shared_geometry {
            need(shared.len() == pose.meshes.len() && shared.iter().zip(&pose.meshes).all(|((vb, ib), mesh)| {
                vb.size() == mesh.raw20.len() as u64 && ib.size() == mesh.indices.len() as u64 * 4
            }), "preview material routes share the same geometry")?;
            shared.to_vec()
        } else {
            pose.meshes.iter().map(|m| {
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1121 actor raw20"), contents: &m.raw20, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1121 actor u32 indices"), contents: bytemuck_u32(&m.indices), usage: wgpu::BufferUsages::INDEX });
                (vb, ib)
            }).collect()
        };
        let meshes: Vec<(&str, &[ActorGroup])> = pose.meshes.iter().map(|m| (m.name.as_str(), m.groups.as_slice())).collect();
        let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &ring.buffer, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
        #[cfg(feature = "iridia-adapter")]
        let primary_at = if pose
            .meshes
            .iter()
            .any(|m| m.groups.iter().any(|g| g.threshold.as_ref().is_some_and(|t| t.alpha_threshold == 1)))
        {
            match crate::map_standard::primary_threshold_pipeline(device, pipeline) {
                Ok(at_std) => {
                    let (at_layouts, at_vs_bindings, _) = at_std.actor_layouts();
                    let mut at_e0 = Vec::new();
                    let mut ok = true;
                    for r in at_vs_bindings {
                        let resource = match r.binding {
                            0 => ring_root(0),
                            3 => ring_root(3),
                            127 => at_std.draw_word().as_entire_binding(),
                            _ => {
                                ok = false;
                                break;
                            }
                        };
                        at_e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                    }
                    if ok {
                        let at_g0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("actor raw20 primary alpha-threshold group 0"),
                            layout: &at_layouts[0],
                            entries: &at_e0,
                        });
                        Some((at_std, at_g0))
                    } else {
                        None
                    }
                }
                Err(e) => {
                    eprintln!("actor raw20 primary alpha-threshold fallback: {e}");
                    None
                }
            }
        } else {
            None
        };
        #[cfg(not(feature = "iridia-adapter"))]
        let primary_at: Option<(std::sync::Arc<StandardPipeline>, wgpu::BindGroup)> = None;
        let primary_at_ref = primary_at.as_ref().map(|(s, g0)| (s.as_ref(), &s.pipeline, Some(g0)));
        let BoundDraws { source_buffer, root16, draws, bound } = bind_material_draws(
            device, pipeline, ring, &meshes, &source_bank, first_bank, donor_images, views, lights, t13, emissive, shadows, warlock, primary_at_ref)?;
        let (layouts, vertex_bindings, _) = pipeline.actor_layouts();
        let mut e0 = vec![];
        for r in vertex_bindings {
            let resource = match r.binding {
                0 => ring_root(0),
                3 => ring_root(3),
                127 => pipeline.draw_word().as_entire_binding(),
                _ => return Err(bad("unbound qualified VS binding")),
            };
            e0.push(wgpu::BindGroupEntry { binding: r.binding, resource });
        }
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1121 actor"), layout: &layouts[0], entries: &e0 });
        let mirrored = crate::map_standard::mirror_selector(&crate::map_standard::root0_world(&source_bank[..1536]));
        need(!mirrored, "actor world is not mirrored")?;
        let threshold = threshold::ThresholdGpu::bind(
            device,
            pipeline,
            ring,
            &pose.meshes,
            &source_buffer,
            &root16,
            donor_images,
            views,
            lights,
            shadows,
        );
        Ok(Self {
            source_bank,
            _source_buffer: source_buffer,
            root16,
            group0,
            vbs,
            draws,
            pipeline: pipeline.pipeline.clone(),
            cutout: None,
            highlight_pipeline: Some(pipeline.highlight[0].clone()),
            palettes: vec![],
            palette_buffers: None,
            root16_written: Default::default(),
            threshold,
            receipt: json!({"draws": bound, "root0_from": "canonical setter over the donor bank with actor world rows", "lighting": "MapEnvironment::bank_unit (SH/day/exposure rows, view direction, character darkness), unit-light flag on"}),
        })
    }
    pub fn source_bank(&self) -> &[u8] {
        &self.source_bank
    }
    /// Replace the posed vertices (same meshes, same sizes) with a new `ActorSet::skin`.
    pub fn write_vertices(&self, queue: &wgpu::Queue, raw20: &[Vec<u8>]) -> Result<()> {
        self.write_vertices_via(&mut crate::upload::Queued(queue), raw20)
    }
    /// `write_vertices` into any write sink (the monster stage's belt).
    pub fn write_vertices_via(&self, w: &mut dyn crate::upload::Write, raw20: &[Vec<u8>]) -> Result<()> {
        need(raw20.len() == self.vbs.len(), "one raw20 array per bound mesh")?;
        for ((vb, _), r) in self.vbs.iter().zip(raw20) {
            need(r.len() as u64 == vb.size(), "posed raw20 size of the bound mesh")?;
            w.write(vb, 0, r);
        }
        Ok(())
    }
    /// `offset`: ring offset of this frame's current actor bank.
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, offset: u32) {
        self.record_except(pass, offset, &[]);
    }
    /// As [`Self::record`] without the draws (mesh index, first index) in `skip`.
    pub fn record_except(&self, pass: &mut wgpu::RenderPass<'_>, offset: u32, skip: &[(usize, u32)]) {
        self.record_split_except(pass, offset, offset, skip);
    }
    /// As [`Self::record`] with root 0 (group 0 binding 0) read at
    /// `root0` and every other ring root at `offset` (the donor's shared frame bank).
    pub fn record_split(&self, pass: &mut wgpu::RenderPass<'_>, root0: u32, offset: u32) {
        self.record_split_except(pass, root0, offset, &[]);
    }
    /// Crate-visible for the per-unit appearance masks (map_cows::appearance).
    pub fn record_split_except(&self, pass: &mut wgpu::RenderPass<'_>, root0: u32, offset: u32, skip: &[(usize, u32)]) {
        self.record_body(pass, root0, offset, skip, "body", &mut ());
    }

    fn record_body(&self, pass: &mut wgpu::RenderPass<'_>, root0: u32, offset: u32, skip: &[(usize, u32)], part: &'static str, trace: &mut impl bench_draw::Draws) {
        let mut active: *const wgpu::RenderPipeline = &self.pipeline;
        pass.set_pipeline(&self.pipeline);
        for d in &self.draws {
            if skip.contains(&(d.mesh, d.first)) {
                continue;
            }
            let want = d.pipeline.as_ref().or_else(|| d.cutout.then_some(self.cutout.as_ref()).flatten()).unwrap_or(&self.pipeline);
            if !std::ptr::eq(active, want) {
                pass.set_pipeline(want);
                active = want;
            }
            let (vb, ib) = &self.vbs[d.mesh];
            let g0 = d.group0.as_ref().unwrap_or_else(|| self.palettes.get(d.mesh).map_or(&self.group0, |p| &p.1));
            pass.set_bind_group(0, g0, &[root0, offset]);
            pass.set_bind_group(1, &d.group1, &[offset; 4]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
            trace.indexed(part, d.mesh, d.first, d.count);
        }
    }
    pub fn record_colour(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, root0: u32, offset: u32) {
        self.record_with(pass, pipeline, root0, offset, true);
    }
    pub fn record_depth(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, root0: u32, offset: u32) {
        self.record_with(pass, pipeline, root0, offset, false);
    }
    fn record_with(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, root0: u32, offset: u32, colour: bool) {
        pass.set_pipeline(pipeline);
        for d in &self.draws {
            let (vb, ib) = &self.vbs[d.mesh];
            let g0 = d.group0.as_ref().unwrap_or_else(|| self.palettes.get(d.mesh).map_or(&self.group0, |p| &p.1));
            pass.set_bind_group(0, g0, &[root0, offset]);
            if colour {
                pass.set_bind_group(1, &d.group1, &[offset; 4]);
            }
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
        }
    }
    /// As [`Self::record_split_except`] filtered to meshes whose `render_layer`
    /// overlaps `layer_mask` (per-mode `SetSingleMeshLayerVisibility` timelines and `hideAllMeshWhenInOpenedMode`).
    pub(crate) fn record_split_masked(&self, pass: &mut wgpu::RenderPass<'_>, root0: u32, offset: u32, mesh_layers: &[u32], layer_mask: u32) {
        if layer_mask == 0 {
            return;
        }
        let mut custom_pipe = false;
        pass.set_pipeline(&self.pipeline);
        for d in &self.draws {
            if mesh_layers.get(d.mesh).copied().unwrap_or(u32::MAX) & layer_mask == 0 {
                continue;
            }
            match &d.pipeline {
                Some(p) => {
                    pass.set_pipeline(p);
                    custom_pipe = true;
                }
                None if custom_pipe => {
                    pass.set_pipeline(&self.pipeline);
                    custom_pipe = false;
                }
                None => {}
            }
            let (vb, ib) = &self.vbs[d.mesh];
            let g0 = d.group0.as_ref().unwrap_or_else(|| self.palettes.get(d.mesh).map_or(&self.group0, |p| &p.1));
            pass.set_bind_group(0, g0, &[root0, offset]);
            pass.set_bind_group(1, &d.group1, &[offset; 4]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
        }
    }
    pub(crate) fn has_threshold(&self) -> bool {
        self.threshold.is_some()
    }
    pub(crate) fn begin_threshold_frame(&mut self) {
        if let Some(t) = self.threshold.as_mut() {
            t.begin_frame();
        }
    }
    pub(crate) fn stage_threshold_instance(
        &mut self,
        queue: &wgpu::Queue,
        overrides: &[crate::object_pick::highlight::MaterialOverride],
    ) -> Vec<u32> {
        match self.threshold.as_mut() {
            Some(t) => t.stage_instance(queue, overrides),
            None => Vec::new(),
        }
    }
    pub(crate) fn record_split_masked_threshold(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        root0: u32,
        offset: u32,
        mesh_layers: &[u32],
        layer_mask: u32,
        cb4_offsets: &[u32],
    ) {
        if layer_mask == 0 {
            return;
        }
        let mut std_active = false;
        for (di, d) in self.draws.iter().enumerate() {
            if layer_mask != u32::MAX && mesh_layers.get(d.mesh).copied().unwrap_or(u32::MAX) & layer_mask == 0 {
                continue;
            }
            let (vb, ib) = &self.vbs[d.mesh];
            if let Some(tg) = &self.threshold
                && tg.record_draw(pass, di, root0, offset, cb4_offsets, vb, ib, d.first, d.count)
            {
                std_active = false;
                continue;
            }
            if let Some(p) = &d.pipeline {
                pass.set_pipeline(p);
                std_active = false;
            } else if !std_active {
                pass.set_pipeline(&self.pipeline);
                std_active = true;
            }
            let g0 = d.group0.as_ref().unwrap_or_else(|| self.palettes.get(d.mesh).map_or(&self.group0, |p| &p.1));
            pass.set_bind_group(0, g0, &[root0, offset]);
            pass.set_bind_group(1, &d.group1, &[offset; 4]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
        }
        if !std_active {
            pass.set_pipeline(&self.pipeline);
        }
    }
    /// Additive depth-EQUAL brighten pass (`Constant * src + dst`, `Constant = scalar`,
    /// no depth write) for a hovered selectable world object (`D2R_OBJ_HIGHLIGHT=0` off).
    pub(crate) fn record_highlight_masked(&self, pass: &mut wgpu::RenderPass<'_>, root0: u32, offset: u32, mesh_layers: &[u32], layer_mask: u32, scalar: f32) {
        if layer_mask == 0 || scalar <= 0.001 {
            return;
        }
        let Some(hl_pipe) = &self.highlight_pipeline else {
            return;
        };
        let s = f64::from(scalar.clamp(0.0, 1.5));
        pass.set_pipeline(hl_pipe);
        pass.set_blend_constant(wgpu::Color { r: s, g: s, b: s, a: 0.0 });
        for d in &self.draws {
            if d.pipeline.is_some() {
                continue;
            }
            if layer_mask != u32::MAX && mesh_layers.get(d.mesh).copied().unwrap_or(u32::MAX) & layer_mask == 0 {
                continue;
            }
            let (vb, ib) = &self.vbs[d.mesh];
            pass.set_bind_group(0, self.palettes.get(d.mesh).map_or(&self.group0, |p| &p.1), &[root0, offset]);
            pass.set_bind_group(1, &d.group1, &[offset; 4]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
        }
    }
}
/// The source bank buffer, root16 and per-draw groups of [`ActorGpu::bind_views`]
/// (moved unchanged; `meshes` = (name, groups) in mesh order), shared with the key-4 path.
#[allow(clippy::too_many_arguments)]
fn bind_draws(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
    ring: &BankRing,
    meshes: &[(&str, &[ActorGroup])],
    source_bank: &[u8],
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    views: &[(String, wgpu::TextureView)],
    lights: &[wgpu::Buffer; 3],
    t13: Option<&str>,
) -> Result<BoundDraws> {
    bind_material_draws(device, pipeline, ring, meshes, source_bank, first_bank,
        donor_images, views, lights, t13, &[], None, None, None)
}

#[allow(clippy::too_many_arguments)]
fn bind_material_draws(
    device: &wgpu::Device,
    pipeline: &StandardPipeline,
    ring: &BankRing,
    meshes: &[(&str, &[ActorGroup])],
    source_bank: &[u8],
    first_bank: &[u8],
    donor_images: &[(u32, wgpu::TextureView)],
    views: &[(String, wgpu::TextureView)],
    lights: &[wgpu::Buffer; 3],
    t13: Option<&str>,
    emissive: &[usize],
    shadows: Option<crate::map_standard::StandardShadows<'_>>,
    warlock: Option<(&crate::warlock_gpu::WarlockEffectTextures, u32)>,
    primary_at: Option<(&StandardPipeline, &wgpu::RenderPipeline, Option<&wgpu::BindGroup>)>,
) -> Result<BoundDraws> {
    use wgpu::util::DeviceExt;
        let source_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("1121 actor source bank (donor roots 16/18/20)"),
            contents: &source_bank,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        // 900 rule: root 16 = the setter's (unit-light flag) with the steady-state AO weight.
        let r16 = crate::map_standard::steady_state_root16(&first_bank[16 * 1536..17 * 1536]);
        let root16 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1121 actor root16"), contents: &r16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let view = |path: &str| -> Result<&wgpu::TextureView> { views.iter().find(|(p, _)| p == path).map(|(_, v)| v).ok_or_else(|| bad(format!("uploaded {path}"))) };
        let ring_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &ring.buffer, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
        let bank_root = |r: u64| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &source_buffer, offset: r * 1536, size: wgpu::BufferSize::new(1536) });
        let (std_layouts, _, std_fragment_bindings) = pipeline.actor_layouts();
        let mut draws = vec![];
        let mut bound = vec![];
        for (mi, &(mesh_name, groups)) in meshes.iter().enumerate() {
            for g in groups {
                let use_primary_at = g.threshold.as_ref().is_some_and(|t| t.alpha_threshold == 1)
                    .then_some(primary_at)
                    .flatten();
                let (draw_layout1, fragment_bindings, draw_pipeline, draw_group0) = match use_primary_at {
                    Some((at_std, at_pipe, at_g0)) => {
                        let (at_layouts, _, at_fb) = at_std.actor_layouts();
                        (&at_layouts[1], at_fb, Some(at_pipe.clone()), at_g0.cloned())
                    }
                    None => (&std_layouts[1], std_fragment_bindings, None, None),
                };
                // camp ember: a nonzero group material block replaces bytes 0..16 of root 18 (PS b4).
                // The bind group keeps the buffer alive.
                let animated = emissive.binary_search(&draws.len()).is_ok();
                let block = (g.block != [0; 4] || animated).then(|| {
                    let mut root = source_bank[18 * 1536..19 * 1536].to_vec();
                    for (k, w) in g.block.iter().enumerate() {
                        root[k * 4..k * 4 + 4].copy_from_slice(&w.to_le_bytes());
                    }
                    let mut usage = wgpu::BufferUsages::UNIFORM;
                    if animated {
                        usage |= wgpu::BufferUsages::COPY_DST;
                    }
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("group material block (PS b4)"), contents: &root, usage })
                });
                let mut e1 = vec![];
                for r in fragment_bindings {
                    let resource = match (r.binding, &r.kind) {
                        (0 | 1 | 3 | 10, BindingKind::Uniform { .. }) => ring_root(14 + r.binding as u64),
                        (2, BindingKind::Uniform { .. }) => root16.as_entire_binding(),
                        (4, BindingKind::Uniform { .. }) if block.is_some() => block.as_ref().unwrap().as_entire_binding(),
                        (6, BindingKind::Uniform { .. }) if shadows.is_some() => shadows.unwrap().spot_matrices.as_entire_binding(),
                        (71 | 72, BindingKind::DepthArray) => {
                            let shadow = shadows.ok_or_else(|| bad("actor shadow array"))?;
                            wgpu::BindingResource::TextureView(if r.binding == 71 { shadow.directional } else { shadow.spots })
                        }
                        (62..=64, BindingKind::TextureArray) => {
                            let arrays = pipeline.decal_arrays.as_ref().ok_or_else(|| bad("actor decal array"))?;
                            wgpu::BindingResource::TextureView(&arrays[(r.binding - 62) as usize])
                        }
                        (99, BindingKind::Sampler) => wgpu::BindingResource::Sampler(shadows.ok_or_else(|| bad("actor shadow sampler"))?.point_clamp),
                        (102, BindingKind::ComparisonSampler) => wgpu::BindingResource::Sampler(shadows.ok_or_else(|| bad("actor shadow comparison"))?.comparison),
                        (4 | 6, BindingKind::Uniform { .. }) => bank_root(14 + r.binding as u64),
                        (36, _) => lights[0].as_entire_binding(),
                        (37, _) => lights[1].as_entire_binding(),
                        (40, _) => lights[2].as_entire_binding(),
                        (96, _) => wgpu::BindingResource::Sampler(pipeline.sampler(0)),
                        (97, _) => wgpu::BindingResource::Sampler(pipeline.sampler(1)),
                        (b, BindingKind::Texture { .. }) => {
                            let slot = b - 32;
                            if slot == 13 {
                                // DetailNormal has its own t13. The key-8 actor still uses its mask
                                // or albedo when its unit mask floor is 1.
                                let p = match t13 {
                                    Some(name) => g.maps.get(name).ok_or_else(|| bad(format!("t13: no {name}")))?,
                                    None => g.maps.get("MaskTexture").filter(|p| views.iter().any(|(q, _)| q == *p))
                                        .or_else(|| g.maps.get("AlbedoTexture")).ok_or_else(|| bad("t13: no MaskTexture/AlbedoTexture"))?,
                                };
                                e1.push(wgpu::BindGroupEntry { binding: r.binding, resource: wgpu::BindingResource::TextureView(view(p)?) });
                                continue;
                            }
                            if let Some((_, name)) = ACTOR_MAPS.iter().find(|(s, _)| *s == slot) {
                                wgpu::BindingResource::TextureView(view(&g.maps[*name])?)
                            } else if (20..=24).contains(&slot) && !donor_images.iter().any(|(s, _)| *s == slot) {
                                if let Some((wt, model_type)) = warlock {
                                    let v = wt
                                        .view_for_slot(slot, model_type, &g.material_name)
                                        .ok_or_else(|| bad(format!("warlock effect image t{slot}")))?;
                                    wgpu::BindingResource::TextureView(v)
                                } else {
                                    // ps_models_p keys 104 / 112 declare t20..t24 and read them
                                    // only inside `if_nz cb2[27].x`; the item colour draw writes CB2[27].x = 0
                                    // (`equip_tint::apply_tint_root16`), so the group's albedo fills the slots unread.
                                    wgpu::BindingResource::TextureView(view(&g.maps["AlbedoTexture"])?)
                                }
                            } else {
                                let v = donor_images.iter().find(|(s, _)| *s == slot).ok_or_else(|| bad(format!("donor image t{slot}")))?;
                                wgpu::BindingResource::TextureView(&v.1)
                            }
                        }
                        _ => return Err(bad(format!("unbound qualified PS binding {r:?}"))),
                    };
                    e1.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                }
                let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("actor draw"), layout: draw_layout1, entries: &e1 });
                bound.push(json!({"mesh":mesh_name,"first":g.first_index,"count":g.index_count,"maps":g.maps,"block":g.block}));
                let emissive = block.filter(|_| animated)
                    .map(|buffer| EmissiveDraw { buffer, initial: g.block[3], current: g.block[3] });
                draws.push(ActorDraw { group1, pipeline: draw_pipeline, group0: draw_group0, first: g.first_index, count: g.index_count, mesh: mi, emissive, cutout: g.block[0] != 0 });
            }
        }
    Ok(BoundDraws { source_buffer, root16, draws, bound })
}
/// orbfly skull cores: original static Standard models (`*_lod0.model`, unskinned meshes
/// whose 20-byte raw rows are the actor raw20 layout: Position snorm16x4, Normal, Tangent,
/// TextureCoordinates0; maps Albedo/Normal/ORM) drawn once per world of a per-frame list.
///
/// Resources shared between instances: per model one [`ActorGpu`] (vertex/index buffers,
/// uploaded original textures, bind groups); per instance only its frame bank (world rows in
/// root 0 through the frame's canonical setter) is staged in the host's bank ring, and the
/// model's draws are recorded once per staged bank.
///
/// Labelled host policies: the donor window (environment images 34/35/37 and donor roots
/// 16/18/20) is the owner window of the model's first instance of the frame, as the player
/// path; the PS is the qualified Standard ps_models_p of the actor path, not the model's own
/// VariantMaterial permutation (unresolved, as [`SUBSTITUTIONS`]); instances that do not fit
/// the bank ring this frame are skipped and counted (`skipped_ring_full`), never fatal.
static NEXT_MODEL_INSTANCE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn next_model_instance_id() -> u64 {
    NEXT_MODEL_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// O(1) donor tail-id token (`Tails`) + stack `[u8; 1536]` `unit_root0_into`
/// inside `ModelInstances::stage_terrain_with_shared` (eliminates per-instance 41.5 KiB tail
/// `memcmp` across multi-model sets like `CampModels` and per-instance heap `Vec<u8>`).
/// Off: `D2R_CAMP_STAGE_FAST=0`.
pub const CAMP_STAGE_FAST_ENV: &str = "D2R_CAMP_STAGE_FAST";

pub fn camp_stage_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(CAMP_STAGE_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

pub struct ModelInstances {
    pub worn_masks_ready: bool,
    device: Option<wgpu::Device>,
    models: Vec<InstancedModel>,
    gpu_sources: gpu_pose::Sources,
    tails: crate::shared_bank::Tails,
    pub instance_id: u64,
    pub(crate) bind_epoch: u64,
    pub skipped_ring_full: u64,
    /// Instances not staged because no Standard window is bound (no donor bank / environment images).
    pub skipped_no_donor: u64,
    /// Model bindings made with a terrain-window donor (HOST POLICY).
    pub terrain_donor_binds: u64,
    pub drawn_last_frame: usize,
    /// Per world entry of the last stage call, [`ENTRY_STAGED`],
    /// [`ENTRY_HIDDEN`] (render-layer mask 0) or 0 (not staged: ring full, no donor).
    pub entry_states: Vec<u8>,
}
/// [`ModelInstances::entry_states`]: the entry was staged.
pub const ENTRY_STAGED: u8 = 1;
/// [`ModelInstances::entry_states`]: the entry was intentionally hidden (layer mask 0).
pub const ENTRY_HIDDEN: u8 = 2;
/// The GPU side of the models of a [`ModelInstances`]; dropping it frees them.
#[allow(clippy::type_complexity)]
pub struct TakenModels(#[allow(dead_code)] Vec<(Option<ActorGpu>, Option<Vec<(String, wgpu::TextureView)>>, Option<Vec<(wgpu::Buffer, wgpu::Buffer)>>, glass::ModelGlass)>);
pub struct InstancedModel {
    path: String,
    pose: ActorPose,
    /// Source `render_layer` bit per mesh in `pose.meshes` (for per-instance layer masking).
    mesh_layers: Vec<u32>,
    views: Option<Vec<(String, wgpu::TextureView)>>,
    gpu: Option<ActorGpu>,
    donor: Option<String>,
    tail_id: Option<u64>,
    staged: Vec<(u32, Option<u32>, u32, f32)>, // hitch HOOK + Batch 24 layer mask + Batch 26 highlight scalar
    /// Per-staged-instance dynamic `CB4` offsets (empty when the model has no threshold draws).
    staged_cb4: Vec<Vec<u32>>,
    /// (vertex, index) buffers per mesh shared with the other copies of this set (`copy`); None:
    /// the bind makes its own.
    shared: Option<Vec<(wgpu::Buffer, wgpu::Buffer)>>,
    /// loadperf Report 89: generation bumped whenever `pose.meshes[*].raw20` is mutated in place.
    raw20_gen: u64,
    gpu_pose: Option<gpu_pose::GpuPose>,
    gpu_rows: bool,
    gpu_refused: bool,
    /// The model's GlassMaterial meshes (refused from the Standard draws) and their glass binding.
    pub glass: glass::ModelGlass,
}
fn validate_instance_world(world: &[f32; 16]) -> Result<()> {
    need(world.iter().all(|x| x.is_finite()), "finite instance world")
}

impl ModelInstances {
    /// Stage the resident missile set once for this frame.
    pub fn stage_missiles(models: &mut Option<Self>, stage: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        if let Some(m) = models.as_mut() {
            if let Err(e) = stage(m) {
                // Record still visits this set. Discard the prefix and keep the loaded indices valid.
                m.retain_complete_instances(0);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Material groups and final vertex rows used by a particular instance model.
    pub fn drawable_meshes(&self, index: usize) -> &[ActorMesh] {
        &self.models[index].pose.meshes
    }
    /// Source asset path of a loaded model by index (used for presentation prop classification).
    pub fn model_path(&self, index: usize) -> Option<&str> {
        self.models.get(index).map(|m| m.path.as_str())
    }
    /// CPU bounds of a particular mode must exclude meshes loaded only for other modes.
    pub fn drawable_meshes_on_layers(&self, index: usize, layers: u32) -> impl Iterator<Item = &ActorMesh> {
        let model = &self.models[index];
        model.pose.meshes.iter().zip(&model.mesh_layers)
            .filter_map(move |(mesh, mask)| (layers & *mask != 0 && !mesh.groups.is_empty()).then_some(mesh))
    }
    /// loadperf Report 89: immutable geometry identity `(instance_id, model_index, raw20_gen)`
    /// for caching world-space AABBs in `object_pick::drawn_objects_where`.
    pub(crate) fn aabb_cache_key(&self, index: usize) -> (u64, usize, u64) {
        (self.instance_id, index, self.models[index].raw20_gen)
    }

    /// Keep the common prefix when staging a set of multi-model instances ran out of banks.
    pub fn retain_complete_instances(&mut self, count: usize) {
        for model in &mut self.models {
            model.staged.truncate(count);
        }
    }

    /// Retained glass geometry for one model or pose, separate from the Standard draw list.
    pub fn glass_vertex_streams(&self, index: usize) -> impl Iterator<Item = &[u8]> {
        self.models[index].glass.meshes.iter().filter(|mesh| !mesh.groups.is_empty()).map(|mesh| mesh.raw20.as_slice())
    }

    /// Original raw20 vertex streams for the meshes this instance set draws.
    /// A mixed-material mesh can occur in both passes without changing the bounds union.
    pub fn raw20_vertex_streams(&self) -> impl Iterator<Item = &[u8]> {
        self.models.iter().enumerate().flat_map(move |(index, model)| {
            model.pose.meshes.iter().filter(|mesh| !mesh.groups.is_empty()).map(|mesh| mesh.raw20.as_slice())
                .chain(self.glass_vertex_streams(index))
        })
    }

    /// Append another immutable pose of the first model's single mesh. Pose variants share the
    /// original texture payload and are selected by the staging list's model index.
    pub fn append_single_mesh_pose(&mut self, raw20: Vec<u8>) -> Result<()> {
        need(self.device.is_none(), "pose variants must be appended before staging")?;
        let original = self.models.first().ok_or_else(|| bad("no model for pose variant"))?;
        let [mesh] = original.pose.meshes.as_slice() else { return Err(bad("expected one mesh for pose variant")); };
        need(mesh.raw20.len() == raw20.len(), "pose variant row count")?;
        let posed = ActorMesh { name: mesh.name.clone(), raw20, indices: mesh.indices.clone(), groups: mesh.groups.clone() };
        self.models.push(InstancedModel {
            path: original.path.clone(),
            pose: ActorPose {
                meshes: vec![posed],
                textures: original.pose.textures.clone(),
                root_rotation: original.pose.root_rotation,
                receipt: original.pose.receipt.clone(),
            },
            mesh_layers: original.mesh_layers.clone(),
            views: None,
            gpu: None,
            donor: None,
            tail_id: None,
            staged: Vec::new(),
            staged_cb4: Vec::new(),
            shared: None,
            raw20_gen: 0,
            gpu_pose: None,
            gpu_rows: false,
            gpu_refused: false,
            glass: original.glass.clone(),
        });
        Ok(())
    }

    /// The first model's meshes with the raw20 rows of `rows` put in by
    /// mesh name (source order; meshes without rows keep theirs).
    fn named_pose(&self, rows: &[(String, Vec<u8>)]) -> Result<Vec<ActorMesh>> {
        let original = self.models.first().ok_or_else(|| bad("no model for pose variant"))?;
        let mut used = vec![false; rows.len()];
        let mut meshes = Vec::with_capacity(original.pose.meshes.len());
        for mesh in &original.pose.meshes {
            let mut raw20 = mesh.raw20.clone();
            if let Some(i) = (0..rows.len()).find(|&i| !used[i] && rows[i].0 == mesh.name) {
                need(rows[i].1.len() == mesh.raw20.len(), &format!("{} pose variant row count", mesh.name))?;
                raw20 = rows[i].1.clone();
                used[i] = true;
            }
            meshes.push(ActorMesh { name: mesh.name.clone(), raw20, indices: mesh.indices.clone(), groups: mesh.groups.clone() });
        }
        Ok(meshes)
    }

    /// The first model's rows by mesh name (rigid meshes included), before staging.
    pub fn set_named_pose(&mut self, rows: &[(String, Vec<u8>)]) -> Result<()> {
        need(self.device.is_none(), "pose rows must be set before staging")?;
        let meshes = self.named_pose(rows)?;
        self.models[0].glass = self.models[0].glass.posed(rows)?;
        self.models[0].pose.meshes = meshes;
        self.models[0].raw20_gen = self.models[0].raw20_gen.wrapping_add(1);
        Ok(())
    }

    /// [`Self::append_single_mesh_pose`] for a model of several meshes (rows by mesh name).
    pub fn append_named_pose(&mut self, rows: &[(String, Vec<u8>)]) -> Result<()> {
        need(self.device.is_none(), "pose variants must be appended before staging")?;
        let meshes = self.named_pose(rows)?;
        let original = &self.models[0];
        let glass = original.glass.posed(rows)?;
        let model = InstancedModel {
            path: original.path.clone(),
            pose: ActorPose {
                meshes,
                textures: original.pose.textures.clone(),
                root_rotation: original.pose.root_rotation,
                receipt: original.pose.receipt.clone(),
            },
            mesh_layers: original.mesh_layers.clone(),
            views: None,
            gpu: None,
            donor: None,
            tail_id: None,
            staged: Vec::new(),
            staged_cb4: Vec::new(),
            shared: None,
            raw20_gen: 0,
            gpu_pose: None,
            gpu_rows: false,
            gpu_refused: false,
            glass,
        };
        self.models.push(model);
        Ok(())
    }

    /// Read each model (installed files through `source`) and its original maps once.
    pub fn load(source: &mut dyn AssetSource, paths: &[&str]) -> Result<Self> {
        Self::load_cloth(source, paths, &[])
    }
    /// [`Self::load`]; `cloth` = the paths whose owning entity has a
    /// `PhysicsClothDefinitionComponent` (Standard1/2 torso). parts, host policy,
    /// human visual approval: none yet: their skinned meshes are drawn at the bind pose,
    /// i.e. the authored rows (the raw28 Position / Normal / Tangent / TextureCoordinates0 bytes
    /// copied into the raw20 layout; the bone streams are not read): "bind pose (authored rows);
    /// cloth simulation / wind WITHHELD (UNRESOLVED)". Their `*_driverShape` meshes are not drawn
    /// (HYPOTHESIS: simulation proxy). Other skinned meshes stay refused unless `posed` holds them.
    pub fn load_cloth(source: &mut dyn AssetSource, paths: &[&str], cloth: &[&str]) -> Result<Self> {
        Self::load_posed(source, paths, cloth, &Posed::new())
    }
    /// [`Self::load_cloth`]; `posed` = raw20 rows posed on the CPU for skinned meshes, keyed by
    /// (model path, source mesh index) (parts `d2r_map::generation::object_pose`: an
    /// object's Neutral mode clip, HYPOTHESIS default state). Their row count is checked.
    pub fn load_posed(source: &mut dyn AssetSource, paths: &[&str], cloth: &[&str], posed: &Posed) -> Result<Self> {
        Self::load_layers(source, paths, cloth, posed, &[])
    }
    /// [`Self::load_posed`]; `layers` = (model path, render-layer mask): a mesh of that model is drawn
    /// only when `meshRenderLayer & mask != 0` (camp: the RogueBonfire torso holds one mesh per
    /// object mode, layer 1 Neutral / layer 8 Operating+Opened, switched by combined.timelines).
    /// Paths without an entry draw every mesh, as before.
    pub fn load_layers(source: &mut dyn AssetSource, paths: &[&str], cloth: &[&str], posed: &Posed, layers: &[(&str, u32)]) -> Result<Self> {
        Self::load_layers_with_worn_masks(source, paths, cloth, posed, layers, false)
    }

    pub fn load_layers_with_worn_masks(source: &mut dyn AssetSource, paths: &[&str], cloth: &[&str], posed: &Posed, layers: &[(&str, u32)], worn_masks: bool) -> Result<Self> {
        let mut all_declared_masks_ready = worn_masks;
        let mut any_mask_loaded = false;
        let mut unavailable_masks = std::collections::BTreeSet::new();
        let mut models = vec![];
        for path in paths {
            let asset = source.read(path)?;
            let mut reader = Reader::new(asset.bytes())?;
            let model = read_model(&mut reader)?;
            let mut meshes = vec![];
            let mut mesh_layers = vec![];
            let mut textures: Vec<LoadedTexture> = vec![];
            let mut glass_reader = glass::GlassReader::new(path, asset.bytes());
            let mut glass = glass::ModelGlass::default();
            let bind = cloth.contains(path);
            let mask = layers.iter().find(|(p, _)| p == path).map(|(_, m)| *m);
            let mut refused: Vec<serde_json::Value> = vec![];
            // Act V tiki_torch_2 jagged dark olive-green foliage polygons:
            // `ModelInstances` draws static objects through opaque `StandardMaterial` without alpha cutout.
            // Object models that also embed `FoliageMaterial` grass/bramble cards (e.g. `tiki_torch_2/model/torso_lod0.model`
            // `pasted__expansion_grass_moorland*` / `pasted__expansion_shrub02Shape`) or `TerrainMaskMaterial` planes
            // (e.g. `trapdoor`, `mephisto_door`, `ground_tomb`, `floor_trap`) would otherwise draw opaque jagged quads.
            // Withhold `FoliageMaterial` / `TerrainMaskMaterial` groups whenever the model has at least one drawable
            // non-foliage group (so foliage-only objects like `cocoon_1` are never dropped entirely).
            // Off switch: `D2R_ACTOR_WITHHOLD_FOLIAGE=0`.
            let skip = |m: &d2r_assets::model::Mesh| (m.skinned && bind && m.name.ends_with("_driverShape")) || mask.is_some_and(|k| m.render_layer & k == 0);
            for (index, m) in model.meshes.iter().enumerate() {
                if m.skinned && bind && m.name.ends_with("_driverShape") {
                    continue;
                }
                if mask.is_some_and(|k| m.render_layer & k == 0) {
                    continue;
                }
                // a group whose material does not list the Standard maps or binds a non-Standard pass technique
                // (`GrungeMaterial`, `TerrainMaterial`, `WaterMaterial`, `GlassMaterial`, plus `FoliageMaterial` /
                // `TerrainMaskMaterial` when the model also carries solid Standard/AlphaThreshold/Variant parts) is
                // refused on its own from this opaque Standard pass so transparent/blended decals and alpha-cutout
                // foliage cards never render as flat opaque polygons.
                // D2R_LAYER_GROUP_REFUSE=0 / D2R_ACTOR_WITHHOLD_GRUNGE=0 / D2R_ACTOR_WITHHOLD_FOLIAGE=0 restores former behaviour.
                let kept = object_kept_groups(path, &model, m, &skip, &mut refused);
                let refused_all = kept.is_empty() && !m.groups.is_empty();
                if refused_all && !glass::has_glass(m) { continue; } // Every group refused (glass HOOK: unless glass)
                let pre = if m.skinned && !bind { posed.get(&(path.to_string(), index)) } else { None };
                let Some(raw20) = glass::mesh_rows(path, m, bind, pre, refused_all)? else { continue }; // The rows as before
                if let Some(g) = glass_reader.mesh(index, m, || Ok(raw20.clone()), source, &mut textures)? {
                    glass.meshes.push(g);
                }
                if refused_all { continue; }
                let mut groups = vec![];
                for g in kept { // Was `&m.groups`
                    for (_, name) in ACTOR_MAPS {
                        let t = g.texture_maps.get(name).ok_or_else(|| bad(format!("{path} {}: Standard map {name}", m.name)))?;
                        if !textures.iter().any(|entry| entry.path() == t) {
                            textures.push(LoadedTexture::decode(t.clone(), &source.read(t)?)?);
                        }
                    }
                    if worn_masks && g.texture_maps.contains_key("MaskTexture") {
                        let ok = load_worn_mask(source, &g.texture_maps, &mut textures, &mut unavailable_masks);
                        any_mask_loaded |= ok;
                        all_declared_masks_ready &= ok;
                    }
                    let source_group = m.groups.iter().position(|orig| std::ptr::eq(orig, g)).unwrap_or(0) as u32;
                    let (block, threshold_spec) = if crate::object_pick::object_material_fade_on() {
                        match threshold::read_group_threshold(&mut reader, index, g.material, source_group, &g.texture_maps) {
                            Ok((block, Some(spec))) => {
                                if !textures.iter().any(|entry| entry.path() == spec.threshold_map.as_str()) {
                                    match source
                                        .read(&spec.threshold_map)
                                        .map_err(|e| format!("{e}"))
                                        .and_then(|b| LoadedTexture::decode(spec.threshold_map.clone(), &b).map_err(|e| format!("{e:?}")))
                                    {
                                        Ok(tex) => {
                                            textures.push(tex);
                                            (block, Some(spec))
                                        }
                                        Err(e) => {
                                            println!("object threshold map {} WITHHELD ({e})", spec.threshold_map);
                                            ([0; 4], None)
                                        }
                                    }
                                } else {
                                    (block, Some(spec))
                                }
                            }
                            Ok((block, None)) => (block, None),
                            Err(e) => {
                                println!("object threshold metadata {path} {} group {source_group} WITHHELD ({e})", m.name);
                                ([0; 4], None)
                            }
                        }
                    } else {
                        ([0; 4], None)
                    };
                    groups.push(ActorGroup { first_index: g.first_index, index_count: g.index_count, material_name: g.material_name.clone(), maps: g.texture_maps.clone(), block, threshold: threshold_spec });
                }
                meshes.push(ActorMesh { name: m.name.clone(), raw20, indices: m.indices.clone().into(), groups: groups.into() });
                mesh_layers.push(m.render_layer);
            }
            need(!meshes.is_empty() || !glass.meshes.is_empty(), &format!("{path}: drawable meshes"))?; // Or glass
            let receipt = json!({"model": path, "meshes": meshes.iter().map(|m| json!({"mesh": m.name, "vertices": m.raw20.len() / 20, "indices": m.indices.len(), "groups": m.groups.len()})).collect::<Vec<_>>(),
                "withheld_groups": refused, "glass": glass.receipt()}); // clientportal HOOK; glass HOOK
            let pose = ActorPose { meshes, textures: std::sync::Arc::new(ActorTexturePayload::from_source(textures, source)), root_rotation: [0., 0., 0., 1.], receipt: receipt.into() };
            models.push(InstancedModel { path: path.to_string(), pose, mesh_layers, views: None, gpu: None, donor: None, tail_id: None, staged: vec![], staged_cb4: vec![], shared: None, raw20_gen: 0, gpu_pose: None, gpu_rows: false, gpu_refused: false, glass }); // Shared; glass HOOK
        }
        Ok(Self { device: None, models, gpu_sources: Default::default(), tails: Default::default(), instance_id: next_model_instance_id(), bind_epoch: 0, worn_masks_ready: any_mask_loaded && all_declared_masks_ready, skipped_ring_full: 0, skipped_no_donor: 0, terrain_donor_binds: 0, drawn_last_frame: 0, entry_states: Vec::new() })
    }
    /// Load a single object model and optionally apply its original PS b4 material
    /// blocks from the same already-read `.model` bytes (zero 2nd/3rd CASC reads; thread-safe for
    /// parallel per-model loading in `camp_fx::load_models`).
    pub fn load_one_with_blocks(
        source: &mut dyn AssetSource,
        path: &str,
        bind_cloth: bool,
        posed: &Posed,
        layer_mask: Option<u32>,
        apply_emissive: bool,
    ) -> Result<(InstancedModel, Vec<String>)> {
        let asset = source.read(path)?;
        let model = read_model(&mut Reader::new(asset.bytes())?)?;
        let mut meshes = vec![];
        let mut mesh_layers = vec![]; // drharro Batch 24 (int-z23 port to the loadperf loader)
        let mut textures: Vec<LoadedTexture> = vec![];
        let mut glass_reader = glass::GlassReader::new(path, asset.bytes());
        let mut glass = glass::ModelGlass::default();
        let mut refused: Vec<serde_json::Value> = vec![];
        // The same group filter and raw20 rows as `load_layers_with_worn_masks`
        // (Batch 16A non-Standard decal withhold, Batch 21 foliage/terrain-mask withhold, extra vertex fields);
        // this loadperf loader had kept only the Standard-map check, so `tiki_torch_2`'s FoliageMaterial cards
        // drew as opaque jagged polygons again.
        let skip = |m: &d2r_assets::model::Mesh| (m.skinned && bind_cloth && m.name.ends_with("_driverShape")) || layer_mask.is_some_and(|k| m.render_layer & k == 0);
        for (index, m) in model.meshes.iter().enumerate() {
            if m.skinned && bind_cloth && m.name.ends_with("_driverShape") {
                continue;
            }
            if layer_mask.is_some_and(|k| m.render_layer & k == 0) {
                continue;
            }
            let kept = object_kept_groups(path, &model, m, &skip, &mut refused);
            let refused_all = kept.is_empty() && !m.groups.is_empty();
            if refused_all && !glass::has_glass(m) { continue; } // Unless glass
            let pre = if m.skinned && !bind_cloth { posed.get(&(path.to_string(), index)) } else { None };
            let Some(raw20) = glass::mesh_rows(path, m, bind_cloth, pre, refused_all)? else { continue }; // The rows as before
            if let Some(g) = glass_reader.mesh(index, m, || Ok(raw20.clone()), source, &mut textures)? {
                glass.meshes.push(g);
            }
            if refused_all { continue; }
            let mut groups = vec![];
            for g in kept {
                for (_, name) in ACTOR_MAPS {
                    let t = g.texture_maps.get(name).ok_or_else(|| bad(format!("{path} {}: Standard map {name}", m.name)))?;
                    if !textures.iter().any(|entry| entry.path() == t) {
                        textures.push(LoadedTexture::decode(t.clone(), &source.read(t)?)?);
                    }
                }
                groups.push(ActorGroup { first_index: g.first_index, index_count: g.index_count, material_name: g.material_name.clone(), maps: g.texture_maps.clone(), block: [0; 4], threshold: None });
            }
            meshes.push(ActorMesh { name: m.name.clone(), raw20, indices: m.indices.clone().into(), groups: groups.into() });
            mesh_layers.push(m.render_layer);
        }
        need(!meshes.is_empty() || !glass.meshes.is_empty(), &format!("{path}: drawable meshes"))?; // Or glass
        let receipt = json!({"model": path, "meshes": meshes.iter().map(|m| json!({"mesh": m.name, "vertices": m.raw20.len() / 20, "indices": m.indices.len(), "groups": m.groups.len()})).collect::<Vec<_>>(),
            "withheld_groups": refused, "glass": glass.receipt()});
        let pose = ActorPose { meshes, textures: std::sync::Arc::new(ActorTexturePayload::from_source(textures, source)), root_rotation: [0., 0., 0., 1.], receipt: receipt.into() };
        let mut inst = InstancedModel { path: path.to_string(), pose, mesh_layers, views: None, gpu: None, donor: None, tail_id: None, staged: vec![], staged_cb4: vec![], shared: None, raw20_gen: 0, gpu_pose: None, gpu_rows: false, gpu_refused: false, glass };
        let mut lines = vec![];
        if apply_emissive {
            match d2r_map::generation::model_import::import_model(path, asset.bytes()) {
                Ok(imported) => {
                    let mut found: Vec<Vec<[u32; 4]>> = vec![];
                    for mesh in &inst.pose.meshes {
                        let mut per_group = vec![];
                        for g in mesh.groups.iter() {
                            let rows: Vec<[u32; 4]> = imported
                                .parts
                                .iter()
                                .filter(|p| imported.raw.get(p.raw_mesh).is_some_and(|r| r.name == mesh.name) && p.group.1 * 3 == g.first_index as i64 && p.group.2 * 3 == g.index_count as i64)
                                .map(|p| p.material_row.map(|r| imported.materials[r].scalar_block).unwrap_or([0; 4]))
                                .collect();
                            per_group.push((!rows.is_empty() && rows.iter().all(|b| *b == rows[0])).then(|| rows[0]));
                        }
                        found.push(per_group.into_iter().collect::<Option<Vec<_>>>().unwrap_or_default());
                    }
                    if found.iter().zip(&inst.pose.meshes).any(|(f, mesh)| f.len() != mesh.groups.len()) {
                        lines.push(format!("{path}: material blocks WITHHELD (a group has no single matching material row)"));
                    } else {
                        for (mesh, blocks) in inst.pose.meshes.iter_mut().zip(found) {
                            for (gi, (g, b)) in std::sync::Arc::make_mut(&mut mesh.groups).iter_mut().zip(blocks).enumerate() {
                                g.block = b;
                                if b != [0; 4] {
                                    lines.push(format!("{path} {} group {gi}: PS b4 {:08x?} (EmissiveIntensity {})", mesh.name, b, f32::from_bits(b[3])));
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    lines.push(format!("{path}: material blocks WITHHELD (import: {e})"));
                }
            }
        }
        Ok((inst, lines))
    }

    pub fn from_loaded_models(models: Vec<InstancedModel>) -> Self {
        Self { device: None, models, gpu_sources: Default::default(), tails: Default::default(), instance_id: next_model_instance_id(), bind_epoch: 0, worn_masks_ready: false, skipped_ring_full: 0, skipped_no_donor: 0, terrain_donor_binds: 0, drawn_last_frame: 0, entry_states: Vec::new() }
    }

    /// camp ember: give every loaded group its material's original scalar block (PS b4).
    /// Source: `d2r_map` `model_import::import_model` of the same installed file; a group is matched
    /// to its part by mesh name and index range (`TriFirst`, `TriCount` x 3), and the part's
    /// `material_row` gives the block. ps_models_p key 0 reads only `cb4[0].w` = `EmissiveIntensity`
    /// (emissive = albedo x (1 - ORM alpha) x it). The window producer still zero-fills PS b4 for map
    /// models (UNRESOLVED there, see wiki Model part admission 2a); this applies the block to these
    /// object models only. Already bound models are re-bound at the next stage. Returns one line per
    /// group with a nonzero block.
    pub fn apply_material_blocks(&mut self, source: &mut dyn AssetSource) -> Result<Vec<String>> {
        let mut lines = vec![];
        for m in &mut self.models {
            let asset = source.read(&m.path)?;
            let imported = match d2r_map::generation::model_import::import_model(&m.path, asset.bytes()) {
                Ok(i) => i,
                Err(e) => {
                    lines.push(format!("{}: material blocks WITHHELD (import: {e})", m.path));
                    continue;
                }
            };
            let mut found: Vec<Vec<[u32; 4]>> = vec![];
            for mesh in &m.pose.meshes {
                let mut per_group = vec![];
                for g in mesh.groups.iter() {
                    let rows: Vec<[u32; 4]> = imported
                        .parts
                        .iter()
                        .filter(|p| imported.raw.get(p.raw_mesh).is_some_and(|r| r.name == mesh.name) && p.group.1 * 3 == g.first_index as i64 && p.group.2 * 3 == g.index_count as i64)
                        .map(|p| p.material_row.map(|r| imported.materials[r].scalar_block).unwrap_or([0; 4]))
                        .collect();
                    // One block per group, or none (no matching part / differing blocks).
                    per_group.push((!rows.is_empty() && rows.iter().all(|b| *b == rows[0])).then(|| rows[0]));
                }
                found.push(per_group.into_iter().collect::<Option<Vec<_>>>().unwrap_or_default());
            }
            if found.iter().zip(&m.pose.meshes).any(|(f, mesh)| f.len() != mesh.groups.len()) {
                lines.push(format!("{}: material blocks WITHHELD (a group has no single matching material row)", m.path));
                continue;
            }
            for (mesh, blocks) in m.pose.meshes.iter_mut().zip(found) {
                for (gi, (g, b)) in std::sync::Arc::make_mut(&mut mesh.groups).iter_mut().zip(blocks).enumerate() {
                    g.block = b;
                    if b != [0; 4] {
                        lines.push(format!("{} {} group {gi}: PS b4 {:08x?} (EmissiveIntensity {})", m.path, mesh.name, b, f32::from_bits(b[3])));
                    }
                }
            }
            m.gpu = None;
        }
        Ok(lines)
    }
    /// Index of a loaded model path (for the per-frame world list).
    pub fn index(&self, path: &str) -> Option<usize> {
        self.models.iter().position(|m| m.path == path)
    }
    /// Stage this frame's instances: `worlds` = (model index, row-vector world: rows 0..2
    /// basis, translation in elements 12..14, the [`actor_world`] convention). Call in the
    /// Standard stage step (before the host's `ring.flush`), then [`Self::record`].
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        worlds: &[(usize, [f32; 16])],
    ) -> Result<()> {
        self.stage_terrain(device, queue, pipeline, ring, bank, windows, &TerrainWindows::new(), worlds)
    }
    /// [`Self::stage`] with the bound terrain windows (donor rule [`donor`], HOST POLICY).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &TerrainWindows,
        worlds: &[(usize, [f32; 16])],
    ) -> Result<()> {
        self.stage_terrain_with_directional_count(device, queue, pipeline, ring, bank, windows, terrain, worlds, 1)
    }

    /// Stage original draws with the exact set-light count for the active source scene.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_terrain_with_directional_count(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &TerrainWindows,
        worlds: &[(usize, [f32; 16])],
        directional_count: u32,
    ) -> Result<()> {
        let mut frame_bank = crate::shared_bank::Frame::default();
        let mut sb_scratch: Vec<u8> = Vec::new();
        self.stage_terrain_with_shared(
            device,
            queue,
            pipeline,
            ring,
            bank,
            windows,
            terrain,
            worlds,
            directional_count,
            &mut frame_bank,
            &mut sb_scratch,
            true,
            None,
        )
    }

    /// loadperf Report 70: [`Self::stage_terrain_with_directional_count`] sharing a caller-owned
    /// `Frame` and scratch buffer across multiple `ModelInstances` calls (e.g. held equipment
    /// items with the same tint/mode), optionally capturing per-placement `root0` bytes in place.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_terrain_with_shared(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &TerrainWindows,
        worlds: &[(usize, [f32; 16])],
        directional_count: u32,
        frame_bank: &mut crate::shared_bank::Frame,
        sb_scratch: &mut Vec<u8>,
        use_tail_token: bool,
        mut out_roots: Option<(&mut Vec<Vec<u8>>, usize)>,
    ) -> Result<()> {
        self.drawn_last_frame = 0;
        self.entry_states.clear();
        self.entry_states.resize(worlds.len(), 0);
        let mut roots_written = 0usize;
        if self.device.as_ref() != Some(device) {
            self.device = Some(device.clone());
            self.bind_epoch = self.bind_epoch.wrapping_add(1);
            for model in &mut self.models {
                model.gpu = None;
                model.views = None;
                model.donor = None;
                model.tail_id = None;
                model.release_gpu_pose();
                model.shared = None; // Another device's buffers
            }
            self.tails = Default::default();
            self.gpu_sources = Default::default();
        }
        for m in &mut self.models {
            m.staged.clear();
            m.staged_cb4.clear();
            if let Some(g) = m.gpu.as_mut() {
                g.begin_threshold_frame();
            }
        }
        let mut ring_full = false;
        let fast_stage = actor_fast_stage_on();
        let camp_fast = camp_stage_fast_on();
        let mut r0_stack = [0u8; crate::shared_bank::ROOT];
        for (entry_index, (mi, world)) in worlds.iter().enumerate() { // Entry index
            let mask = crate::object_pick::highlight::layer_mask(entry_index).unwrap_or(u32::MAX);
            if mask == 0 {
                self.entry_states[entry_index] = ENTRY_HIDDEN;
                continue;
            }
            // A pose variant (`append_named_pose`) shares the uploaded texture views of a model
            // of the same set with the same texture payload (one upload per set, not per variant).
            let shared_views = match self.models.get(*mi) {
                Some(m) if m.views.is_none() => self.models.iter()
                    .find(|o| o.views.is_some() && std::sync::Arc::ptr_eq(&o.pose.textures, &m.pose.textures))
                    .and_then(|o| o.views.clone()),
                _ => None,
            };
            let m = self.models.get_mut(*mi).ok_or_else(|| bad("model index of the world list"))?;
            if m.views.is_none() && shared_views.is_some() {
                m.views = shared_views;
            }
            validate_instance_world(world)?;
            if ring_full {
                self.skipped_ring_full += 1;
                continue;
            }
            if m.staged.is_empty() {
                // First instance of the model this frame: its owner window is the donor.
                let Some(key) = donor([world[12], 0., world[14]], m.donor.as_deref(), windows, terrain) else {
                    // No bound Standard or terrain window: no donor; nothing of this frame is staged (counted).
                    self.skipped_no_donor += worlds.len() as u64;
                    if let Some((roots, _)) = out_roots.as_mut() {
                        roots.truncate(roots_written);
                    }
                    return Ok(());
                };
                gpu_pose::settle(m, &mut self.gpu_sources, device, queue);
                if m.gpu.is_none() || m.donor.as_deref() != Some(key.as_str()) {
                    let (donor, images) = donor_inputs(&key, windows, terrain)?;
                    if key.starts_with(TERRAIN_DONOR) {
                        println!("906 model instances donor HOST POLICY: {key} for {} (no bound Standard window with a draw)", m.path);
                        self.terrain_donor_binds += 1;
                    }
                    if m.views.is_none() {
                        // The set uploaded off the frame thread when queued (same bytes), else inline.
                        m.views = Some(payload_views(device, queue, &m.path, &m.pose.textures)?);
                    }
                    let sb = actor_source_bank(&donor, world)?;
                    let first = bank(&sb)?;
                    let views = m.views.as_ref().ok_or_else(|| bad("uploaded model textures"))?;
                    let tail_id = self.tails.id(&sb);
                    m.gpu = Some(match &m.shared {
                        // A copy (or its template) binds over the shared geometry.
                        Some(shared) => {
                            let receiver = crate::spot_shadow::receiver_for(pipeline);
                            ActorGpu::bind_views_with_t13(device, pipeline, ring, &m.pose, sb, &first, &images, views, &pipeline.lights, None, &[], Some(shared), receiver.as_ref().map(|r| r.shadows()))?
                        }
                        None => crate::spot_shadow::bind_views(device, pipeline, ring, &m.pose, sb, &first, &images, views)?, // Front-end spot shadow receivers
                    });
                    if let (Some(g), Some(views)) = (m.gpu.as_ref(), m.views.as_ref()) {
                        m.glass.bind(device, ring, &pipeline.lights, g, &images, views, &m.path);
                    }
                    m.donor = Some(key);
                    m.tail_id = Some(tail_id);
                    self.bind_epoch = self.bind_epoch.wrapping_add(1);
                }
            }
            let g = m.gpu.as_ref().ok_or_else(|| bad("bound model"))?;
            // The donor's frame bank built and staged once per call, each instance its own
            // root 0 (shared_bank; same bytes per root). D2R_SHARED_BANK=0: the whole bank per instance.
            // When `D2R_CAMP_STAGE_FAST` is on (default), pass `m.tail_id` (from `Tails`) so
            // all models sharing the same donor tail match in O(1) without a 41.5 KiB `memcmp` per instance.
            let token = if use_tail_token && crate::shared_bank::tail_id_on() {
                if camp_fast { m.tail_id } else { Some(*mi as u64) }
            } else {
                None
            };
            // Hovered object brighten.
            // With `obj_highlight_on()` (default ON, `D2R_OBJ_HIGHLIGHT=0` off), the additive depth-EQUAL
            // `highlight_pipeline` pass brightens the hovered object by `1 + highlightBrightnessAdjustment` (0.30)
            // using the shared donor bank; when off, falls back to `highlight_bank` CB2[19].x bank patching.
            let hl = crate::object_pick::highlight::highlighted(entry_index);
            let obj_hl_pass = crate::object_pick::highlight::obj_highlight_on();
            let bank_hl = if obj_hl_pass { None } else { hl };
            let pass_hl_scalar = if obj_hl_pass { hl.unwrap_or(0.0) } else { 0.0 };
            let shared_b = match (crate::shared_bank::on() && bank_hl.is_none(), m.donor.as_deref()) {
                (true, Some(dk)) => frame_bank.get_known(dk, token, &g.source_bank, || { // Get_known
                    let b = if fast_stage {
                        sb_scratch.clear();
                        sb_scratch.extend_from_slice(&g.source_bank);
                        actor_source_bank_in_place(&mut *sb_scratch, world)?;
                        bank(sb_scratch)?
                    } else {
                        bank(&actor_source_bank(&g.source_bank, world)?)?
                    };
                    crate::map_standard::standard_directional_set_guards(&b, directional_count)?;
                    let off = ring.stage(&b)?;
                    Ok((b, off))
                }).ok().flatten(),
                _ => None,
            };
            let capture_root = out_roots.as_ref().is_some_and(|(_, stride)| *stride > 0 && entry_index % *stride == 0);
            let staging_result = match shared_b {
                Some((sb, off)) => {
                    if camp_fast {
                        crate::shared_bank::unit_root0_into(&g.source_bank, world, &sb, &mut r0_stack)?;
                        if capture_root && let Some((roots, _)) = out_roots.as_mut() {
                            if roots_written < roots.len() {
                                roots[roots_written].clear();
                                roots[roots_written].extend_from_slice(&r0_stack);
                            } else {
                                roots.push(r0_stack.to_vec());
                            }
                            roots_written += 1;
                        }
                        ring.stage_root(&r0_stack).map(|r| (off, Some(r)))
                    } else {
                        let r0 = crate::shared_bank::unit_root0(&g.source_bank, world, &sb)?;
                        if capture_root && let Some((roots, _)) = out_roots.as_mut() {
                            if roots_written < roots.len() {
                                roots[roots_written].clear();
                                roots[roots_written].extend_from_slice(&r0);
                            } else {
                                roots.push(r0.clone());
                            }
                            roots_written += 1;
                        }
                        ring.stage_root(&r0).map(|r| (off, Some(r)))
                    }
                }
                None => {
                    let mut b = if fast_stage {
                        sb_scratch.clear();
                        sb_scratch.extend_from_slice(&g.source_bank);
                        actor_source_bank_in_place(&mut *sb_scratch, world)?;
                        bank(sb_scratch)?
                    } else {
                        bank(&actor_source_bank(&g.source_bank, world)?)?
                    };
                    crate::map_standard::standard_directional_set_guards(&b, directional_count)?;
                    if let Some(k) = bank_hl {
                        crate::object_pick::highlight::highlight_bank(&mut b, k);
                    }
                    if capture_root && let Some((roots, _)) = out_roots.as_mut() {
                        let slice = &b[..crate::shared_bank::ROOT];
                        if roots_written < roots.len() {
                            roots[roots_written].clear();
                            roots[roots_written].extend_from_slice(slice);
                        } else {
                            roots.push(slice.to_vec());
                        }
                        roots_written += 1;
                    }
                    ring.stage(&b).map(|off| (off, None))
                }
            };
            match staging_result {
                Ok((off, root0)) => {
                    m.staged.push((off, root0, mask, pass_hl_scalar));
                    if let Some(g) = m.gpu.as_mut()
                        && g.has_threshold()
                    {
                        let slots = crate::object_pick::highlight::with_entry_material_overrides(entry_index, |ovs| {
                            g.stage_threshold_instance(queue, ovs)
                        });
                        m.staged_cb4.push(slots);
                    }
                    self.drawn_last_frame += 1;
                    self.entry_states[entry_index] = ENTRY_STAGED;
                }
                Err(_) => {
                    ring_full = true;
                    self.skipped_ring_full += 1;
                }
            }
        }
        if let Some((roots, _)) = out_roots.as_mut() {
            roots.truncate(roots_written);
        }
        Ok(())
    }
    /// Each model's texture set not uploaded yet (path, shared texture bytes), for an upload ahead.
    pub fn texture_sets(&self) -> Vec<(String, std::sync::Arc<ActorTexturePayload>)> {
        self.models.iter().filter(|m| m.views.is_none()).map(|m| (m.path.clone(), m.pose.textures.clone())).collect()
    }
    /// The payload id of each model's texture set.
    pub fn texture_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.models.iter().map(|m| m.pose.textures.id())
    }
    /// The bytes of the models' vertex and index buffers.
    pub fn mesh_bytes(&self) -> u64 {
        self.models.iter().filter_map(|m| m.shared.as_ref().or(m.gpu.as_ref().map(|g| &g.vbs))).flatten()
            .map(|(vb, ib)| vb.size() + ib.size()).sum()
    }
    /// Whether a model holds texture views.
    pub fn has_textures(&self) -> bool {
        self.models.iter().any(|m| m.views.is_some())
    }
    /// Takes the models' buffers and bindings out, with `textures` their texture views too; the next stage binds them
    /// again (views are decoded again from the source files, some ms per model).
    pub fn take_gpu(&mut self, textures: bool) -> TakenModels {
        self.drawn_last_frame = 0;
        self.bind_epoch = self.bind_epoch.wrapping_add(1);
        TakenModels(self.models.iter_mut().map(|m| {
            m.staged.clear();
            m.staged_cb4.clear();
            m.donor = None;
            m.tail_id = None;
            (m.gpu.take(), if textures { m.views.take() } else { None }, m.shared.take(), m.glass.unbind())
        }).collect())
    }
    /// Draw every staged instance in the Standard props pass (after `stage` of the same frame).
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        for m in &self.models {
            if let Some(g) = &m.gpu {
                if g.has_threshold() {
                    for (si, &(off, root0, mask, _)) in m.staged.iter().enumerate() {
                        m.glass.queue(root0.unwrap_or(off), off, mask);
                        let cb4 = m.staged_cb4.get(si).map_or(&[][..], Vec::as_slice);
                        g.record_split_masked_threshold(pass, root0.unwrap_or(off), off, &m.mesh_layers, mask, cb4);
                    }
                } else {
                    for &(off, root0, mask, _) in &m.staged {
                        m.glass.queue(root0.unwrap_or(off), off, mask); // Drawn later by the glass pass
                        if mask == u32::MAX {
                            match root0 {
                                Some(r0) => g.record_split(pass, r0, off),
                                None => g.record(pass, off),
                            }
                        } else {
                            g.record_split_masked(pass, root0.unwrap_or(off), off, &m.mesh_layers, mask);
                        }
                    }
                }
            }
        }
    }
    /// Whether any staged instance in this model set carries a hover highlight pass scalar.
    pub fn has_highlight(&self) -> bool {
        self.models.iter().any(|m| m.gpu.is_some() && m.staged.iter().any(|&(_, _, mask, hl)| mask != 0 && hl > 0.001))
    }
    /// Additive depth-EQUAL brighten pass for hovered world objects (`D2R_OBJ_HIGHLIGHT=0` off).
    pub fn record_highlight(&self, pass: &mut wgpu::RenderPass<'_>) {
        for m in &self.models {
            if let Some(g) = &m.gpu {
                for &(off, root0, mask, hl) in &m.staged {
                    if hl > 0.001 && mask != 0 {
                        g.record_highlight_masked(pass, root0.unwrap_or(off), off, &m.mesh_layers, mask, hl);
                    }
                }
            }
        }
    }
    /// The bound models' shared raw20 / u32 index buffers and their draws
    /// (model path, mesh name, vertex buffer, index buffer, first index, index count), for a rigid
    /// shadow caster over the same buffers (read only).
    pub fn caster_draws(&self) -> Vec<(&str, &str, &wgpu::Buffer, &wgpu::Buffer, u32, u32)> {
        let mut out = vec![];
        for m in &self.models {
            if let Some(g) = &m.gpu {
                for d in &g.draws {
                    let (vb, ib) = &g.vbs[d.mesh];
                    out.push((m.path.as_str(), m.pose.meshes[d.mesh].name.as_str(), vb, ib, d.first, d.count));
                }
            }
        }
        out
    }
    /// Replace the raw20 rows of
    /// drawn meshes of the loaded model `path` in its bound vertex buffers (same sizes), e.g. a held skinned
    /// item re-posed on the CPU each frame. Returns the meshes written; 0 while the model is not bound.
    pub fn write_model_vertices(&self, queue: &wgpu::Queue, path: &str, rows: &[(&str, &[u8])]) -> Result<usize> {
        let m = self.models.iter().find(|m| m.path == path).ok_or_else(|| bad(format!("{path}: model not loaded")))?;
        let Some(g) = &m.gpu else { return Ok(0) };
        for (name, bytes) in rows {
            // A glass mesh takes the pose too; a mesh with Standard and glass groups writes both
            // (glass2: the Standard part of such a mesh was skipped before).
            let glass = m.glass.write_vertices(queue, name, bytes).transpose()?.is_some();
            let Some(i) = m.pose.meshes.iter().position(|x| x.name == *name) else {
                if glass {
                    continue;
                }
                return Err(bad(format!("{path} {name}: mesh not drawn")));
            };
            let (vb, _) = g.vbs.get(i).ok_or_else(|| bad(format!("{path} {name}: mesh not bound")))?;
            crate::need(bytes.len() as u64 == vb.size(), "posed raw20 size of the bound mesh")?;
            crate::frame_upload::write(queue, vb, 0, bytes);
        }
        Ok(rows.len())
    }
    /// loadperf Report 70: resolve `(model_idx, mesh_indices)` once per bound instance so
    /// articulated held-item skin writes avoid per-frame linear string scans.
    /// Each name resolves to its Standard mesh and its glass mesh (either may be absent, not both), so a
    /// held skinned item re-posed through [`Self::write_vertices_indexed`] refreshes its glass parts too.
    pub fn resolve_vertex_indices(&self, path: &str, names: &[&str]) -> Result<(usize, Vec<MeshSlot>)> {
        let model_idx = self.models.iter().position(|m| m.path == path).ok_or_else(|| bad(format!("{path}: model not loaded")))?;
        let m = &self.models[model_idx];
        let mut indices = Vec::with_capacity(names.len());
        for name in names {
            let slot = MeshSlot { standard: m.pose.meshes.iter().position(|x| x.name == *name), glass: m.glass.mesh_index(name) };
            need(slot.standard.is_some() || slot.glass.is_some(), &format!("{path} {name}: mesh not drawn"))?;
            indices.push(slot);
        }
        Ok((model_idx, indices))
    }
    /// loadperf Report 70: current `(instance_id, bind_epoch)` when `model_idx` has bound GPU buffers.
    pub fn bind_state(&self, model_idx: usize) -> Option<(u64, u64)> {
        self.models.get(model_idx).filter(|m| m.gpu.is_some()).map(|_| (self.instance_id, self.bind_epoch))
    }
    /// loadperf Report 70: indexed equivalent of [`Self::write_model_vertices`].
    /// The glass mesh of a slot takes the same rows (held glass items: the glass parts follow the pose).
    pub fn write_vertices_indexed(&self, queue: &wgpu::Queue, model_idx: usize, indices: &[MeshSlot], rows: &[Vec<u8>]) -> Result<usize> {
        let queue = &FrameQueue(queue);
        include!("model_write_indexed.in")
    }
    // Pose variants of a loaded model for per-instance posed rows.
    /// A pose variant of the loaded model `base`. It has the same path, meshes, indices and texture payload (the views
    /// are shared: the same payload id, and the base's views when bound), and its own vertex rows. Variants are
    /// appended after the loaded models, so [`Self::index`] still finds the base. Returns the variant's index.
    pub fn add_variant(&mut self, base: usize) -> Result<usize> {
        let b = self.models.get(base).ok_or_else(|| bad("pose variant base index"))?;
        let meshes = b
            .pose
            .meshes
            .iter()
            .map(|m| ActorMesh { name: m.name.clone(), raw20: m.raw20.clone(), indices: m.indices.clone(), groups: m.groups.clone() })
            .collect();
        let variant = InstancedModel {
            path: b.path.clone(),
            pose: ActorPose { meshes, textures: b.pose.textures.clone(), root_rotation: b.pose.root_rotation, receipt: b.pose.receipt.clone() },
            mesh_layers: b.mesh_layers.clone(),
            views: b.views.clone(),
            gpu: None,
            donor: None,
            tail_id: None,
            staged: Vec::new(),
            staged_cb4: Vec::new(),
            shared: None,
            raw20_gen: 0,
            gpu_pose: None,
            gpu_rows: false,
            gpu_refused: false,
            glass: b.glass.clone(),
        };
        self.models.push(variant);
        Ok(self.models.len() - 1)
    }
    /// Replaces the raw20 rows of meshes of model `index`: the CPU copy, which a rebind uploads, and the bound vertex
    /// buffers (same sizes).
    pub fn write_variant(&mut self, queue: &wgpu::Queue, index: usize, rows: &[(&str, &[u8])]) -> Result<()> {
        self.write_variant_drawn(queue, index, rows, false).map(|_| ())
    }
    /// [`Self::write_variant`] that, with `skip_absent`, passes over
    /// rows of meshes the loaded model does not draw (every group withheld at load, e.g. `wirt_hair_meshShape`,
    /// Cain's `BeardShape` / `EyelashesShape` in the Gibbet: the hair material is not admitted on the object host)
    /// instead of failing the whole pose. Those meshes draw nothing either way; the drawn meshes take the pose.
    /// Returns the names passed over.
    pub fn write_variant_drawn(&mut self, queue: &wgpu::Queue, index: usize, rows: &[(&str, &[u8])], skip_absent: bool) -> Result<Vec<String>> {
        let m = self.models.get_mut(index).ok_or_else(|| bad("pose variant index"))?;
        m.leave_gpu_pose();
        let mut skipped = Vec::new();
        for (name, bytes) in rows {
            // A glass mesh takes the pose too; a mesh with Standard and glass groups writes both.
            if m.glass.write_rows(queue, name, bytes).transpose()?.is_some() && !m.pose.meshes.iter().any(|x| x.name == *name) {
                continue;
            }
            let Some(i) = m.pose.meshes.iter().position(|x| x.name == *name) else {
                if skip_absent {
                    skipped.push((*name).to_owned());
                    continue;
                }
                return Err(bad(format!("{} {name}: mesh not drawn", m.path)));
            };
            need(bytes.len() == m.pose.meshes[i].raw20.len(), "posed raw20 size of the variant mesh")?;
            m.pose.meshes[i].raw20.copy_from_slice(bytes);
            m.raw20_gen = m.raw20_gen.wrapping_add(1);
            if let Some((vb, _)) = m.gpu.as_ref().and_then(|g| g.vbs.get(i)) {
                need(bytes.len() as u64 == vb.size(), "posed raw20 size of the bound mesh")?;
                crate::frame_upload::write(queue, vb, 0, bytes);
            }
        }
        Ok(skipped)
    }
    pub fn receipt(&self) -> Value {
        json!({"models": self.models.iter().map(|m| json!({"path": m.path, "bound": m.gpu.is_some(), "donor": m.donor, "instances_last_frame": m.staged.len(), "load": *m.pose.receipt})).collect::<Vec<_>>(),
            "drawn_last_frame": self.drawn_last_frame, "skipped_ring_full": self.skipped_ring_full, "skipped_no_donor": self.skipped_no_donor, "terrain_donor_binds": self.terrain_donor_binds,
            "policies": ["donor = owner window of the model's first instance of the frame (as the player path)", SUBSTITUTIONS[0], "instances beyond the bank ring are skipped (counted)"]})
    }
}

fn bytemuck_u32(v: &[u32]) -> &[u8] {
    // SAFETY: u32 has no padding; the slice covers exactly len*4 initialized bytes.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 4) }
}

/// The installed player Sorceress (entity, `lit` armor variant).
pub const SORCERESS_ENTITY: &str = "data/hd/character/player/sorceress.json";

/// HTH clip of the state `name` of an installed state machine, e.g.
/// `State_Neutral` -> `hth_neutral`. Returns (clip name, clip asset).
/// Off switch of the monster avatar walk (`D2R_DIABWALK=0`: the on-foot move plays
/// `State_Run` again, at the host run conversion).
pub const DIABWALK_OFF_ENV: &str = "D2R_DIABWALK";
pub fn diab_walk_on() -> bool {
    std::env::var(DIABWALK_OFF_ENV).map_or(true, |v| v != "0")
}

pub fn state_clip(states: &Value, state: &str) -> Result<(String, String)> {
    let list = states["states"].as_array().ok_or_else(|| bad("state machine has no states"))?;
    let found: Vec<&Value> = list.iter().filter(|s| s["name"] == state).collect();
    need(found.len() == 1, &format!("exactly one state {state}"))?;
    let clips = found[0]["animationBindings"]["hth"].as_array().ok_or_else(|| bad("state has no HTH clip"))?;
    need(clips.len() == 1, "one HTH clip")?;
    let clip = clips[0].as_str().ok_or_else(|| bad("clip name"))?.to_string();
    let items: Vec<&Value> = states["animations"]
        .as_array()
        .ok_or_else(|| bad("animations"))?
        .iter()
        .filter(|i| i["type"] == "AnimationItem" && i["name"] == clip.as_str())
        .collect();
    need(items.len() == 1, "one animation item for the clip")?;
    Ok((clip, items[0]["filename"].as_str().unwrap_or_default().to_string()))
}

/// The player actor of a live map host (viewer `--play`): the installed model
/// re-skinned on the CPU every frame from the original idle/run clips, facing the
/// move direction, lit through the host's canonical bank setter over the source bank
/// of the map window that owns the player.
///
/// Original: entity, armor variant, meshes, palettes, textures, clips (outdoor
/// `State_Neutral` / `State_Run` of the installed state machine), the entity root
/// rotation override, the bank setter (`MapEnvironment::bank_unit`, unit light).
/// Original run rate: 1.0 (path velocity 2304 / 256 / Run 9) at the host's
/// base run speed 28.125 HD/s; the clip has no root motion.
/// An avatar from [`PlayerActor::from_entity`] (Diablo) moves with its `State_Walk`
/// clip (modeId 2 `walk`, monster walk mode) instead of `State_Run` ([`PlayerActor::walks`]);
/// `D2R_DIABWALK=0` off.
/// AUTHORED / UNRESOLVED (labelled in `receipt`): idle<->run switches at once
/// (no start/stop clips, no blending); facing turns instantly to the move direction
/// (no turn rates; heading not quantized to 64 directions); plus the Standard VS/PS substitutions of `SUBSTITUTIONS`.
#[cfg(feature = "map-shadow")]
pub(crate) struct WarlockRarmGpu {
    pub(crate) gpu: ActorGpu,
    pub(crate) rebinds: u64,
    pub(crate) skin4: bool,
    pub(crate) rarm_draws: Vec<(usize, u32)>,
    pub(crate) other_draws: Vec<(usize, u32)>,
    pub(crate) raw20: Vec<Vec<u8>>,
}

pub struct PlayerActor {
    river_secondary: bool,
    device: Option<wgpu::Device>,
    /// Shared by every actor of one look (one copy per model; `new_shared`).
    pub set: std::sync::Arc<ActorSet>,
    /// Per-actor withholds of a shared set (its hair / skin lists stay untouched).
    hair_off: bool,
    /// Face the 64-step path heading (`heading64`); set by the owner of the unit.
    heading64: bool,
    skin_off: bool,
    pub idle: String,
    pub run: String,
    pub forward: [f32; 3],
    /// Diagnostic only: mean foot->ball direction of the run clip (agrees with +Z within ~3 deg).
    pub forward_check: [f32; 3],
    views: Option<Vec<(String, wgpu::TextureView)>>,
    gpu: Option<ActorGpu>,
    donor: Option<String>,
    at: [f32; 3],
    prev: Option<[f32; 3]>,
    pub running: bool,
    /// `run` holds the `State_Walk` clip (the moving clip is a walk).
    walks: bool,
    /// The connected hero's locomotion clips and loop clock rate (`locomotion`).
    loco: crate::locomotion::Table,
    ground_loop: Option<AcceptedLoopPhase>,
    yaw: f32,
    pub clip_t: f32,
    /// One-shot action clip (cast / skill) and its time: while set it replaces idle/run, is not
    /// looped, and ends after its original duration (AUTHORED: no blend in or out).
    pub action: Option<(String, f32)>,
    action_stamp: u64,
    action_serial: u64,
    owner_spin: Option<owner_pose::ActiveSpin>,
    /// Named action sequences ([`Self::define_sequence`]): (step clip, start s, length s).
    /// An action whose name is a sequence plays its steps back to back.
    sequences: std::collections::BTreeMap<String, Vec<(String, f32, f32)>>,
    /// The state of each sequence step (crossfades).
    sequence_states: std::collections::BTreeMap<String, Vec<Option<i64>>>,
    /// The held step ([`StepLength::Held`]) of each sequence that has one.
    held_steps: std::collections::BTreeMap<String, usize>,
    /// The stretched steps ([`StepLength::Stretched`]) of each sequence that has any.
    stretched_steps: std::collections::BTreeMap<String, Vec<usize>>,
    /// The cast button of the playing action is held ([`Self::set_held`]).
    held: bool,
    /// The state of a plain (one-clip) action.
    action_state: Option<i64>,
    /// The running crossfade, if any.
    pub fade: Option<Fade>,
    /// The run + cast layer state and the ground velocity of the last move.
    runcast: crate::runcast::RunCast,
    /// HD playback rate of the current action (1 = the clip's own rate).
    action_rate: f32,
    classic_spell_pose: Option<crate::spell_pose::ClassicSpellPose>,
    class_run_cast_pairs: Vec<(String, String)>,
    /// The equipment animation layer of the held set (None = no layer).
    pub equipment_layer: Option<crate::equipment_layer::EquipmentLayer>,
    /// The VR hand, finger and arm layer of every pose this actor draws (None = off).
    pub xr: Option<crate::xr::XrKey>,
    run_velocity: [f32; 2],
    /// States and crossfades of the installed state machine.
    pub graph: StateGraph,
    /// D2R_ACTOR_BLEND (default on).
    pub blend_on: bool,
    staged: Option<u32>,
    /// 1121 step 3: the opaque hair (original StandardHair programs).
    #[cfg(feature = "map-shadow")]
    hair: Option<crate::map_hair::HairGpu>,
    /// diablo player shadow: slice-0 caster (original shadow programs).
    #[cfg(feature = "map-shadow")]
    caster: Option<crate::map_actor_shadow::PlayerCaster>,
    /// The caster failed to prepare/bind once (WITHHELD line printed); not retried.
    caster_withheld: bool,
    /// The original pass-0x4 velocity draws of the player (only while DLSS SR runs).
    #[cfg(feature = "map-shadow")]
    pub velocity_slot: crate::map_velocity::Slot,
    /// The original skin program over the SkinShading groups (default; D2R_SKIN=0 off).
    #[cfg(feature = "map-shadow")]
    skin: Option<crate::map_skin::SkinGpu>,
    /// The hair/skin program preparation started early on its own thread
    /// ([`Self::prewarm_programs`]), joined before the first player draw.
    #[cfg(feature = "map-shadow")]
    prewarm: Option<Prewarm>,
    #[cfg(feature = "map-shadow")]
    prewarmed_hair: Option<Result<crate::map_hair::ActorHairPrograms>>,
    #[cfg(feature = "map-shadow")]
    prewarmed_skin: Option<Result<crate::map_skin::SkinPrograms>>,
    /// A front-end actor's prepared skin programs, kept for its next skin bind. The front end
    /// binds the skin again whenever the hero moves between the Act I stage and another one
    /// (`rebind_frontend_skin`); the preparation (36 ms on the frame thread, the same programs each time) ran at
    /// every such visit. `D2R_FE_KEEP_SKIN_PROGRAMS=0`: prepared at every bind, as before.
    #[cfg(feature = "map-shadow")]
    kept_skin: Option<crate::map_skin::SkinPrograms>,
    keep_skin: bool,
    /// Body draws (mesh index, first index) replaced by the bound skin.
    skin_skip: Vec<(usize, u32)>,
    /// Live Warlock Fresnel and outline state (initialized from `ActorSet::warlock_effects`).
    warlock_state: Option<d2r_assets::warlock_effects::RuntimeState>,
    /// Shared per-device `t20..t24` textures for Warlock arm Fresnel (`rarm`).
    #[cfg(feature = "map-shadow")]
    pub(crate) warlock_textures: Option<std::sync::Arc<crate::warlock_gpu::WarlockEffectTextures>>,
    /// Untinted `ps_models_p#96` draw pass covering Warlock `rarm` non-skin meshes.
    #[cfg(feature = "map-shadow")]
    pub(crate) warlock_rarm: Option<WarlockRarmGpu>,
    #[cfg(feature = "map-shadow")]
    warlock_rarm_withheld: bool,
    /// The raw20 arrays of the per-frame CPU skin, reused frame to frame.
    skin_buf: Vec<Vec<u8>>,
    /// Persistent skin worker (spawned at the first per-frame skin; D2R_SKIN_WORKER=0 off).
    skin_worker: Option<SkinWorker>,
    /// loadperf Report 87: true when the player bound on CPU skin while the shared key-4
    /// pipeline worker was still pending (`D2R_PLAYER_GPUSKIN=0` off).
    awaits_skin4: bool,
    /// The staging belt of the player stage's per-frame writes.
    belt: Option<crate::upload::Belt>,
    /// Set by a host that submits the stage's copy encoder
    /// itself, first in its frame ([`Self::take_upload`], confirmed by [`Self::recall_upload`] after the
    /// frame's submit). False (other hosts): the stage submits its copies itself.
    pub upload_push: bool,
    upload_pending: Option<wgpu::CommandEncoder>,
    /// INVARIANT: a taken encoder MUST be submitted before the next stage. The stage skips writes whose bytes did not
    /// change (root16, hair constants), so a lost copy encoder would leave them stale: true = taken and not confirmed,
    /// and the next stage then binds the actor again (full writes).
    upload_taken: bool,
    force_rebind: bool,
    /// This frame's staged pose & bank reused by held weapons / armor tints (`D2R_PLAYER_POSE_SHARE=0` off).
    last_pose: Option<(SkinKey, d2r_animation::Pose)>,
    last_bank: Option<Vec<u8>>,
    /// `dt` of the last `set_player` (predicts the next frame's skin time).
    last_dt: f32,
    /// Set by `face()` so the same-frame `set_player`
    /// call does not overwrite cast/swing facing with stale `(at - prev)` run velocity.
    cast_faced: bool,
    /// Per-frame skins taken from the worker (exact key) / skinned on the frame thread.
    pub skin_worker_hits: u64,
    pub skin_sync_frames: u64,
    /// The current donor window's environment images (skin t34/t37).
    donor_images: Vec<(u32, wgpu::TextureView)>,
    pub caster_ms: f64,
    pub frames: u64,
    pub rebinds: u64,
    /// Frames not staged because no Standard window is bound (no donor bank / environment images 34/35/37).
    pub no_donor_frames: u64,
    /// Frames staged with a terrain-window donor (HOST POLICY, no bound Standard window).
    pub terrain_donor_frames: u64,
    parity_done: bool,
    /// The player light line was printed.
    light_reported: bool,
    pub skin_ms: f64,
    pub hair_ms: f64,
    /// Milliseconds of the last first-time binds on the staging thread: texture
    /// views, body bind, caster programs, caster bind, hair bind, skin bind (0 for a part not bound in that call).
    pub first_ms: [f64; 6],
}
/// Length of one step of an action sequence.
#[derive(Clone, Debug, PartialEq)]
pub enum StepLength {
    /// Whole plays of the step clip (the state's `loopCount`).
    Plays(u32),
    /// Seconds from the step start (an event time or a game-driven length).
    Seconds(f32),
    /// The step clip loops while the cast button is held ([`PlayerActor::set_held`]);
    /// at most one per sequence. SOURCE: a looping state (`loopCount` 0) of a skill with skills.txt
    /// `repeat` 1. Not held when the step is reached (a tap): the step is skipped. Released while
    /// it plays: the step ends at once and the next step (or the crossfade into neutral) follows
    /// (HYPOTHESIS: the HD exit on release is UNRESOLVED; no end state in the state machine).
    Held,
    /// The step clip plays ONCE, its rate scaled so the play lasts this many seconds (a game-driven length,
    /// e.g. the Leap flight). SOURCE: an HD state with `bodyLoopCount` 1 (SKILL_LEAP_AIR) does not loop. The exact
    /// original rate rule is UNRESOLVED (HYPOTHESIS: one play spread over the flight, the user's report of the retail
    /// jump as one long animation for the jump duration).
    Stretched(f32),
}

/// One step of an action sequence: its clip and length. A step longer than one play
/// of its clip loops the clip (looping state, `loopCount` 0 or > 1).
#[derive(Clone, Debug, PartialEq)]
pub struct ActionStep {
    pub clip: String,
    pub length: StepLength,
    /// The step's state (`name` or `_name`) for its crossfades; None = the state
    /// resolved from the clip ([`StateGraph::resolve`]).
    pub state: Option<String>,
}

/// The avatar's installed state machine as far as the crossfades need it:
/// states (stateId, `name`, `_name`, single HTH clip, skillIndex) and every transition item's
/// `crossfadeSeconds` keyed by (from stateId, to stateId).
#[derive(Clone, Debug, Default)]
pub struct StateGraph {
    states: Vec<(i64, String, String, Option<String>, i64)>,
    crossfades: std::collections::BTreeMap<(i64, i64), f32>,
    pub idle: Option<i64>,
    run: Option<i64>,
}
impl StateGraph {
    pub fn parse(states: &Value) -> Self {
        let mut g = Self::default();
        for s in states["states"].as_array().into_iter().flatten() {
            let Some(id) = s["stateId"].as_i64() else { continue };
            let clip = s["animationBindings"]["hth"].as_array().filter(|c| c.len() == 1).and_then(|c| c[0].as_str()).map(String::from);
            let name = s["name"].as_str().unwrap_or_default().to_string();
            if name == "State_Neutral" {
                g.idle = Some(id);
            }
            if name == "State_Run" {
                g.run = Some(id);
            }
            g.states.push((id, name, s["_name"].as_str().unwrap_or_default().to_string(), clip, s["skillIndex"].as_i64().unwrap_or(-1)));
        }
        for group in states["transitions"].as_array().into_iter().flatten() {
            let Some(from) = group["from"].as_i64() else { continue };
            for t in group["settings"].as_array().into_iter().flatten() {
                if let (Some(to), Some(x)) = (t["to"].as_i64(), t["crossfadeSeconds"].as_f64()) {
                    g.crossfades.insert((from, to), x as f32);
                }
            }
        }
        g
    }
    /// The stateId of a state named `label` (`name` or `_name`).
    pub fn find(&self, label: &str) -> Option<i64> {
        self.states.iter().find(|s| s.1 == label || s.2 == label).map(|s| s.0)
    }
    /// The state of an action clip: the named state, else the one generic (skillIndex < 0) state
    /// binding `clip`, else the one state binding it.
    pub fn resolve(&self, label: Option<&str>, clip: &str) -> Option<i64> {
        if let Some(id) = label.and_then(|l| self.find(l)) {
            return Some(id);
        }
        let generic: Vec<i64> = self.states.iter().filter(|s| s.3.as_deref() == Some(clip) && s.4 < 0).map(|s| s.0).collect();
        if let [id] = generic.as_slice() {
            return Some(*id);
        }
        let any: Vec<i64> = self.states.iter().filter(|s| s.3.as_deref() == Some(clip)).map(|s| s.0).collect();
        if let [id] = any.as_slice() { Some(*id) } else { None }
    }
    /// Source `crossfadeSeconds` of the transition item from -> to.
    pub fn crossfade(&self, from: i64, to: i64) -> Option<f32> {
        self.crossfades.get(&(from, to)).copied()
    }
    /// The fade of a state change from -> to as the original reads it: the transition item's
    /// `crossfadeSeconds`, else (pair missing from the table) the read-only default [`MISSING_PAIR_FADE`] =
    /// 0.2 s (SOURCE static, not live-verified). Both states
    /// must be states of this machine (an unknown state keeps the cut). `D2R_ACTOR_FADE_DEFAULT=0`: a missing
    /// pair cuts as before (A/B switch).
    pub fn crossfade_or_default(&self, from: i64, to: i64) -> Option<f32> {
        if let Some(x) = self.crossfade(from, to) {
            return Some(x);
        }
        let known = |id: i64| self.states.iter().any(|s| s.0 == id);
        (fade_default_on() && from != to && known(from) && known(to)).then_some(MISSING_PAIR_FADE)
    }
    /// The (from, to) pairs among `states` with no transition item (the pairs that fade by the
    /// 0.2 s default instead of cutting).
    pub fn missing_pairs(&self, states: &[i64]) -> Vec<(i64, i64)> {
        states.iter().flat_map(|a| states.iter().map(move |b| (*a, *b))).filter(|(a, b)| a != b && self.crossfade(*a, *b).is_none()).collect()
    }
    pub fn name(&self, id: i64) -> &str {
        self.states.iter().find(|s| s.0 == id).map_or("?", |s| if s.2.is_empty() { &s.1 } else { &s.2 })
    }
}

/// The original getter's read-only default fade of a (from, to) pair missing from the state
/// machine's transition table (SOURCE static).
pub const MISSING_PAIR_FADE: f32 = 0.2;
/// Off switch of the missing-pair default (`D2R_ACTOR_FADE_DEFAULT=0`: a missing pair cuts).
pub fn fade_default_on() -> bool {
    std::env::var("D2R_ACTOR_FADE_DEFAULT").map_or(true, |v| v.trim() != "0")
}

/// Off switch of the clip-to-clip crossfade (D2R_ACTOR_BLEND=0).
pub fn actor_blend_enabled() -> bool {
    std::env::var("D2R_ACTOR_BLEND").map_or(true, |v| v != "0")
}

/// A running crossfade: the outgoing clip keeps its own clock (a looping clip
/// loops, a one-shot holds its last pose) while the incoming clip plays.
#[derive(Clone, Debug, PartialEq)]
pub struct Fade {
    clip: String,
    t: f32,
    loops: bool,
    elapsed: f32,
    seconds: f32,
}
/// Play's identity for a successfully written point leg of a physical ground press.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GroundLegId {
    pub player: u32,
    pub placement_epoch: u64,
    pub assignment: u64,
    pub press: u64,
    pub serial: u64,
}

#[derive(Clone, Copy)]
pub struct AcceptedGroundLeg {
    pub id: GroundLegId,
    /// Validated predecessor serial in the current id's player, placement, assignment and press.
    pub predecessor: Option<u64>,
    pub partial: bool,
}

struct AcceptedLoopPhase {
    leg: GroundLegId,
    pending_successor: Option<GroundLegId>,
    gait: crate::locomotion::Locomotion,
    clip: String,
    seconds: f32,
}

/// The clip clocks of one frame (what `set_player` advances).
#[derive(Clone, Debug)]
pub struct Clock {
    action: Option<(String, f32)>,
    clip_t: f32,
    running: bool,
    fade: Option<Fade>,
}
/// The state and clip time drawn by a clock (no blend).
#[derive(Clone, Debug)]
pub struct Segment {
    pub state: Option<i64>,
    pub clip: String,
    pub t: f32,
    loops: bool,
}

/// The player program preparation running on its own thread.
#[cfg(feature = "map-shadow")]
type Prepared = (Option<Result<crate::map_hair::ActorHairPrograms>>, Option<Result<crate::map_skin::SkinPrograms>>);
#[cfg(feature = "map-shadow")]
struct Prewarm {
    limits: wgpu::Limits,
    started: std::time::Instant,
    handle: crate::host_jobs::Job<Prepared>,
}

impl PlayerActor {
    /// Start the CPU preparation of this actor's hair and skin programs (the
    /// same `ActorHairPrograms::prepare` / `SkinPrograms::prepare` calls the first bind makes,
    /// with the device limits) on a thread now, so it overlaps map and scene preparation. The
    /// first bind joins it; a bind with other limits prepares again. No visual change.
    #[cfg(feature = "map-shadow")]
    pub fn prewarm_programs(&mut self, limits: &wgpu::Limits) {
        if self.prewarm.is_some() || self.hair.is_some() || self.skin.is_some() || !crate::actor_prepare_cache::enabled_by_env() {
            return;
        }
        let Some(shaders) = self.set.shaders.clone() else { return };
        let (hair, skin) = (self.hair_on(), self.skin_on());
        if !hair && !skin {
            return;
        }
        let l = limits.clone();
        let spawned = crate::host_jobs::Builder::new().name("player programs".into()).spawn(move || -> Prepared {
            std::thread::scope(|s| {
                let h = hair.then(|| s.spawn(|| crate::map_hair::ActorHairPrograms::prepare(&shaders, &l)));
                let k = skin.then(|| s.spawn(|| crate::map_skin::SkinPrograms::prepare(&shaders, &l)));
                (
                    h.map(|j| j.join().unwrap_or_else(|_| { crate::host_jobs::record_panic("hair program preparation"); Err(bad("hair program preparation panicked")) })),
                    k.map(|j| j.join().unwrap_or_else(|_| { crate::host_jobs::record_panic("skin program preparation"); Err(bad("skin program preparation panicked")) })),
                )
            })
        });
        match spawned {
            Ok(handle) => self.prewarm = Some(Prewarm { limits: limits.clone(), started: std::time::Instant::now(), handle }),
            Err(e) => println!("906 player programs prewarm (startup): not started ({e}); the first bind prepares them"),
        }
    }
    /// Join the prewarm (once) before the first hair/skin bind.
    #[cfg(feature = "map-shadow")]
    fn join_prewarm(&mut self, limits: &wgpu::Limits) {
        let Some(p) = self.prewarm.take() else { return };
        let (since, w0) = (p.started.elapsed(), std::time::Instant::now());
        let joined = p.handle.join();
        let waited = w0.elapsed().as_secs_f64() * 1e3;
        let cache = crate::actor_prepare_cache::summary().unwrap_or_else(|| "player program cache off".into());
        match joined {
            Ok((h, k)) if p.limits == *limits => {
                println!("906 player programs prewarm (startup): joined {:.0} ms after the start, waited {waited:.0} ms; {cache}", since.as_secs_f64() * 1e3);
                self.prewarmed_hair = h;
                self.prewarmed_skin = k;
            }
            Ok(_) => println!("906 player programs prewarm (startup): other device limits, prepared again at bind; {cache}"),
            Err(_) => println!("906 player programs prewarm (startup): thread panicked, prepared again at bind; {cache}"),
        }
    }
    /// The installed Sorceress, `lit` variant, LOD 0, outdoor idle/run states.
    pub fn sorceress(source: &mut dyn AssetSource) -> Result<Self> {
        let entity = source.read(SORCERESS_ENTITY)?;
        let definition = read_actor_definition(entity.bytes(), "lit")?;
        let states: Value = serde_json::from_slice(source.read(&definition.state_machine)?.bytes()).map_err(bad)?;
        let (idle, _) = state_clip(&states, "State_Neutral")?;
        let (run, _) = state_clip(&states, "State_Run")?;
        let mut a = Self::new(ActorSet::load(source, SORCERESS_ENTITY, "lit", &[&idle, &run], 0)?, &idle, &run)?;
        a.graph = StateGraph::parse(&states);
        Ok(a)
    }
    /// An installed entity as a player avatar (`lit` variant, LOD 0): idle/run from its outdoor
    /// `State_Neutral` / `State_Run`, plus the one-shot `actions` clips (loaded once, shared by
    /// every use of the set). Used for the Diablo avatar (`DIABLO_ENTITY`).
    pub fn from_entity(source: &mut dyn AssetSource, entity_path: &str, actions: &[&str]) -> Result<Self> {
        let entity = source.read(entity_path)?;
        let definition = read_actor_definition(entity.bytes(), "lit")?;
        let states: Value = serde_json::from_slice(source.read(&definition.state_machine)?.bytes()).map_err(bad)?;
        let (idle, _) = state_clip(&states, "State_Neutral")?;
        let (run, _) = state_clip(&states, "State_Run")?;
        // The on-foot move of the monster avatar (Diablo; a player class runs) is its State_Walk clip (monster walk mode,
        // monstats Velocity) when the state machine has one (SOURCE: diablo_state_machine.json State_Walk
        // modeId 2 `walk`); the run clip stays loaded for the DiabRun sequence. D2R_DIABWALK=0: State_Run.
        let walk = if entity_path == DIABLO_ENTITY && diab_walk_on() { state_clip(&states, "State_Walk").ok().map(|w| w.0) } else { None };
        let mut clips: Vec<&str> = vec![&idle, &run];
        if let Some(w) = &walk {
            clips.push(w);
        }
        for a in actions {
            if !clips.contains(a) {
                clips.push(a);
            }
        }
        let mut a = Self::new(ActorSet::load(source, entity_path, "lit", &clips, 0)?, &idle, walk.as_deref().unwrap_or(&run))?;
        a.graph = StateGraph::parse(&states);
        if walk.is_some() {
            a.walks = true;
            a.graph.run = a.graph.find("State_Walk");
        }
        Ok(a)
    }
    /// The skill test resolves locomotion by the installed player modes before building the actor.
    pub fn set_class_graph(&mut self, states: &Value, idle_state: &str, run_state: &str) {
        self.graph = StateGraph::parse(states);
        self.graph.idle = self.graph.find(idle_state);
        self.graph.run = self.graph.find(run_state);
        self.class_run_cast_pairs = crate::runcast::hero_pairs(states, run_state);
    }

    pub fn class_run_cast(&self, clip: &str) -> bool {
        self.class_run_cast_pairs.iter().any(|(run, cast)| run == &self.run && cast == clip)
    }
    pub fn new(mut set: ActorSet, idle: &str, run: &str) -> Result<Self> {
        // Diagnostic isolation: D2R_HAIR_MESHES = comma list of hair mesh names to keep
        // ("none" keeps none). Unset = every visible hair mesh.
        if let Ok(keep) = std::env::var("D2R_HAIR_MESHES") {
            set.hair.retain(|m| keep.split(',').any(|n| n == m.name));
            set.hair_filter = Some(keep);
        }
        Self::new_shared(std::sync::Arc::new(set), idle, run)
    }
    /// An actor over a set other actors share (meshes, clips, textures loaded once).
    pub fn new_shared(set: std::sync::Arc<ActorSet>, idle: &str, run: &str) -> Result<Self> {
        let forward = MODEL_FORWARD;
        // Diagnostic only: zero when the skeleton has no foot child bones (not an error).
        let forward_check = model_forward(&set, run).unwrap_or([0.; 3]);
        let yaw = facing_yaw(set.root_rotation, forward, heading_direction(0.))?;
        let warlock_state = set.warlock_effects.as_ref().map(|def| {
            if warlock_clip_is_unarmed(idle) {
                d2r_assets::warlock_effects::RuntimeState::disabled()
            } else {
                d2r_assets::warlock_effects::RuntimeState::from_definition(def)
            }
        });
        Ok(Self {
            set,
            hair_off: false,
            heading64: false,
            skin_off: false,
            river_secondary: false,
            idle: idle.into(),
            run: run.into(),
            forward,
            forward_check,
            device: None,
            views: None,
            gpu: None,
            donor: None,
            at: [0.; 3],
            prev: None,
            running: false,
            walks: false,
            loco: Default::default(),
            ground_loop: None,
            yaw,
            clip_t: 0.,
            action: None,
            action_stamp: 0,
            action_serial: 0,
            owner_spin: None,
            staged: None,
            #[cfg(feature = "map-shadow")]
            hair: None,
            #[cfg(feature = "map-shadow")]
            caster: None,
            caster_withheld: false,
            #[cfg(feature = "map-shadow")]
            velocity_slot: Default::default(),
            #[cfg(feature = "map-shadow")]
            skin: None,
            #[cfg(feature = "map-shadow")]
            prewarm: None,
            #[cfg(feature = "map-shadow")]
            prewarmed_hair: None,
            #[cfg(feature = "map-shadow")]
            prewarmed_skin: None,
            #[cfg(feature = "map-shadow")]
            kept_skin: None,
            keep_skin: false,
            skin_skip: vec![],
            warlock_state,
            #[cfg(feature = "map-shadow")]
            warlock_textures: None,
            #[cfg(feature = "map-shadow")]
            warlock_rarm: None,
            #[cfg(feature = "map-shadow")]
            warlock_rarm_withheld: false,
            skin_buf: vec![],
            skin_worker: None,
            awaits_skin4: false,
            belt: None,
            upload_push: false,
            upload_pending: None,
            upload_taken: false,
            force_rebind: false,
            last_pose: None,
            last_bank: None,
            last_dt: 0.,
            cast_faced: false,
            sequences: std::collections::BTreeMap::new(),
            sequence_states: std::collections::BTreeMap::new(),
            held_steps: std::collections::BTreeMap::new(),
            stretched_steps: std::collections::BTreeMap::new(),
            held: false,
            action_state: None,
            fade: None,
            runcast: Default::default(),
            action_rate: 1.0,
            classic_spell_pose: None,
            class_run_cast_pairs: Vec::new(),
            equipment_layer: None,
            xr: None,
            run_velocity: [0., 0.],
            graph: StateGraph::default(),
            blend_on: actor_blend_enabled(),
            skin_worker_hits: 0,
            skin_sync_frames: 0,
            donor_images: vec![],
            caster_ms: 0.,
            frames: 0,
            rebinds: 0,
            no_donor_frames: 0,
            terrain_donor_frames: 0,
            parity_done: false,
            light_reported: false,
            skin_ms: 0.,
            hair_ms: 0.,
            first_ms: [0.; 6],
        })
    }
    pub fn set(&self) -> &ActorSet {
        &self.set
    }
    /// Current live Warlock Fresnel and outline state, if this actor declares `WarlockEffectsDefinitionComponent`.
    pub fn warlock_state(&self) -> Option<&d2r_assets::warlock_effects::RuntimeState> {
        self.warlock_state.as_ref()
    }
    /// Mutable live Warlock Fresnel and outline state (for `AnimateWarlockEffect` updates).
    pub fn warlock_state_mut(&mut self) -> Option<&mut d2r_assets::warlock_effects::RuntimeState> {
        self.warlock_state.as_mut()
    }
    /// Whether the Warlock right-arm Fresnel shader override should draw this frame.
    #[cfg(feature = "map-shadow")]
    pub(crate) fn warlock_arm_fresnel_active(&self) -> bool {
        crate::warlock_gpu::fresnel_enabled()
            && self
                .warlock_state
                .as_ref()
                .is_none_or(|s| s.arm_fresnel_enabled && s.hand_fresnel_alpha > 0.0)
    }
    /// The shared set (for another actor of the same look).
    pub fn shared_set(&self) -> std::sync::Arc<ActorSet> {
        self.set.clone()
    }
    /// Draws `set` (a dressed set of the same skeleton and clips, `ActorSet::dressed`) from the
    /// next stage on. The state machine, clocks, action and held item sockets refer to clips and bones by name or
    /// index and stay valid; the GPU views, hair, skin, casters and the skin worker (which holds the old meshes) bind
    /// again.
    pub fn swap_set(&mut self, set: std::sync::Arc<ActorSet>) {
        if let Some(channel) = self.owner_spin.as_ref().map(|spin| spin.channel) {
            self.retire_owner_spin(channel);
        }
        self.set = set;
        self.force_rebind = true;
        self.skin_worker = None;
        self.skin_buf.clear();
        self.hair_off = false;
        self.skin_off = false;
        #[cfg(feature = "map-shadow")]
        {
            self.warlock_rarm = None;
            self.warlock_rarm_withheld = false;
        }
        if let Some(def) = self.set.warlock_effects.as_ref() {
            if self.warlock_state.is_none() {
                self.warlock_state = Some(if warlock_clip_is_unarmed(&self.idle) {
                    d2r_assets::warlock_effects::RuntimeState::disabled()
                } else {
                    d2r_assets::warlock_effects::RuntimeState::from_definition(def)
                });
            }
        } else {
            self.warlock_state = None;
        }
    }

    /// Swap to a clip-updated `ActorSet` built over the exact same body
    /// meshes, textures, hair and skin (`ActorSet::with_clips`), keeping GPU views, hair, shadow casters,
    /// skinning and light state intact so equipping or unequipping weapons does not stall >1 s rebuilding hair/casters.
    pub fn swap_clips_same_body(
        &mut self,
        set: std::sync::Arc<ActorSet>,
        neutral_clip: &str,
        states: &Value,
        neutral_state: &str,
        run_state: &str,
        loco: &[(crate::locomotion::Locomotion, String, String)],
        stops: Option<&crate::locomotion::Stops>,
    ) -> Vec<String> {
        if let Some(channel) = self.owner_spin.as_ref().map(|spin| spin.channel) {
            self.retire_owner_spin(channel);
        }
        // The kept key-4 GPU skin binding needs the kind meshes on the NEW set.
        // `with_clips` clones the set; a clone taken before the first key-4 bind filled `skin4` (the
        // pipeline made ahead on the worker, the hero's weapon arriving at the join) had none, so every palette write
        // failed ("gpuskin: kind meshes absent"), others was refused each frame and the hero was never drawn.
        // Same body meshes, so the same kind meshes carry over; without any, the unit binds again.
        // `D2R_SKIN4_CARRY=0`: former behaviour.
        if skin4_carry_on() {
            carry_once(&self.set.skin4, &set.skin4);
            if self.gpu.as_ref().is_some_and(|g| g.is_skin4()) && set.skin4.get().is_none_or(|s| s.is_err()) {
                self.force_rebind = true;
            }
        }
        self.set = set;
        self.idle = neutral_clip.to_string();
        self.run = neutral_clip.to_string();
        self.clip_t = 0.0;
        self.action = None;
        self.action_state = None;
        self.fade = None;
        self.classic_spell_pose = None;
        self.runcast = Default::default();
        self.clear_ground_loop();
        self.set_class_graph(states, neutral_state, run_state);
        let mut notes = self.enable_locomotion(loco);
        if let Some(s) = stops {
            notes.extend(self.enable_stops(s));
        }
        notes
    }
    /// Rebind the skin fragment for the current stage without changing its bank donor.
    #[cfg(feature = "map-shadow")]
    pub fn rebind_frontend_skin(&mut self) {
        self.skin = None;
        self.skin_skip.clear();
        self.skin_off = false;
    }

    fn hair_on(&self) -> bool {
        !self.hair_off && !self.set.hair.is_empty()
    }
    fn skin_on(&self) -> bool {
        !self.skin_off && !self.set.skin.is_empty()
    }
    #[cfg(feature = "map-shadow")]
    pub fn configure_river_shadow(&mut self, river: bool) {
        let enabled = crate::map_actor_shadow::secondary_shadow::river_policy(river, self.set.entity == SORCERESS_ENTITY);
        if self.river_secondary != enabled {
            self.caster = None;
            self.caster_withheld = false;
            self.river_secondary = enabled;
        }
    }
    /// Drop the skin for the rest of the session (one line); the Standard
    /// substitution draws its groups again.
    fn withhold_skin(&mut self, why: &str) {
        println!("906 player skin WITHHELD ({why}); the Standard substitution keeps drawing these groups");
        #[cfg(feature = "map-shadow")]
        {
            self.skin = None;
        }
        self.skin_skip.clear();
        self.skin_off = true;
        if let Some(set) = std::sync::Arc::get_mut(&mut self.set) { set.skin.clear(); } // an unshared set as before
    }
    /// Change the basis of both samples without making a movement or animation step.
    pub fn translate_root_xz(&mut self, [dx, dz]: [f32; 2]) {
        self.at[0] += dx;
        self.at[2] += dz;
        if let Some(prev) = &mut self.prev {
            prev[0] += dx;
            prev[2] += dz;
        }
    }

    /// Player state of this frame: ground position (y = terrain floor), run flag, dt.
    pub fn set_player(&mut self, at: [f32; 3], running: bool, dt: f32) {
        self.set_player_and_check_marker(at, running, dt, None);
    }

    /// Sample a marker on the clip clock, including the step that ends the action.
    pub(crate) fn set_player_and_check_marker(&mut self, at: [f32; 3], running: bool, dt: f32, marker: Option<(u64, f32)>) -> bool {
        self.set_player_with_ground_leg(at, running, dt, marker, None)
    }

    /// Supply the selected grounded mode and its accepted Play receipt on each local frame,
    /// including standing frames at a partial endpoint. Other pose owners pass None.
    pub fn set_player_with_ground_leg(
        &mut self, at: [f32; 3], running: bool, dt: f32, marker: Option<(u64, f32)>,
        ground: Option<(crate::locomotion::Locomotion, AcceptedGroundLeg)>,
    ) -> bool {
        // Locomotion cuts the tail of a forwarded-rate cast clip once its classic mode has ended.
        if running && !self.runcast.active() && self.classic_cycle_done() {
            self.cut_cast_tail();
        }
        let ground = ground.filter(|_| self.action.is_none() && self.fade.is_none() && !self.runcast.active());
        self.stop_step(running, at, dt); // The run stop, start and turns (locomotion::StopTable)
        let action_dt = if self.action.is_some() { dt * self.action_rate } else { dt };
        let reached = marker.is_some_and(|(serial, mark)| {
            self.action_serial == serial && action_dt > 0.
                && self.action_time().is_some_and(|before| before <= mark && mark <= before + action_dt)
        });
        let (mut next, rc) = self.advance_run_cast(action_dt, running);
        let ground = ground.filter(|_| self.action.is_none() && self.fade.is_none()
            && next.action.is_none() && next.fade.is_none() && !rc.active());
        self.step_ground_loop(ground, &mut next);
        self.runcast = rc;
        self.action = next.action;
        if self.action.is_none() {
            self.owner_spin = None;
            self.action_rate = 1.0;
            self.classic_spell_pose = None;
        } else if let Some(pose) = &mut self.classic_spell_pose {
            pose.advance(dt);
        }
        self.clip_t = next.clip_t;
        self.running = next.running;
        self.fade = next.fade;
        let law = self.turn_law_on(); // The classic turn law (heading64::Turn)
        let cast_faced = std::mem::take(&mut self.cast_faced);
        // Traversal one-shots share the action clock but still need travel targets and turn holds.
        let lock_action_facing = cast_face_fix_on()
            && (cast_faced || (self.action().is_some() && self.owner_spin.is_none()));
        let mut target = None;
        if let Some(p) = self.prev {
            let (dx, dz) = (at[0] - p[0], at[2] - p[2]);
            if dx * dx + dz * dz > 1e-8 {
                self.run_velocity = [dx / dt.max(1e-6), dz / dt.max(1e-6)];
                if !lock_action_facing {
                    if law {
                        target = Some(crate::heading64::heading64(dx, dz));
                    } else if let Ok(y) = facing_yaw(self.set.root_rotation, self.forward, self.travel(dx, dz)) {
                        self.yaw = y;
                    }
                }
            }
        }
        if law && !lock_action_facing {
            self.turn_law(target, dt);
        }
        self.prev = Some(at);
        self.at = at;
        self.last_dt = dt;
        crate::runcast::note_root(at, actor_world(self.set.root_rotation, self.yaw, [0.; 3]).ok().map(|w| dir(&w, self.forward))); // Root + model forward for the caster overlay
        // The equipment layer's weight, clock and events on this frame's body clip.
        if let (true, Ok(s)) = (self.equipment_layer.is_some(), self.segment(&self.clock())) {
            if let Some(l) = self.equipment_layer.as_mut() {
                l.step(&s.clip, s.t, dt);
            }
        }
        if crate::runcast::trace_on() {
            crate::runcast::trace(self.pose_key_now().ok().as_ref(), &self.runcast, self.action.as_ref(), running, dt); // D2R_RUNCAST_TRACE=1
        }
        self.kick_skin_exact();
        reached
    }
    /// Adopt the currently playing equipped action after its exact local write is admitted.
    pub fn adopt_owner_spin(&mut self, pose: &owner_pose::OwnerPose, local: owner_pose::Resident) -> bool {
        let Some((clip, t)) = &self.action else { return false };
        let current = owner_pose::Channel { resident: local, action_serial: self.action_serial };
        let Some(spin) = pose.select(current, clip) else { return false };
        if self.classic_spell_pose.is_some() || self.runcast.active()
            || self.set.duration(clip).ok() != Some(spin.duration) || spin.sample(*t).is_none()
        {
            return false;
        }
        if let Some(active) = &self.owner_spin {
            return active.channel == current;
        }
        self.owner_spin = Some(spin.clone());
        self.clear_ground_loop();
        true
    }

    fn owner_spin_for(&self, clip: &str) -> Option<&owner_pose::ActiveSpin> {
        self.owner_spin.as_ref().filter(|spin| spin.matches(self.action_serial, clip))
    }

    /// Cut only the live body channel returned by the qualified receipt or lease retirement.
    pub fn retire_owner_spin(&mut self, channel: owner_pose::Channel) -> bool {
        let Some(spin) = self.action().and_then(|clip| self.owner_spin_for(clip)) else { return false };
        if spin.channel != channel {
            return false;
        }
        let before = self.segment(&self.clock()).ok();
        self.owner_spin = None;
        self.action = None;
        self.action_rate = 1.;
        self.clip_t = 0.;
        let state = if self.running { self.graph.run } else { self.graph.idle };
        self.fade = before.and_then(|out| self.fade_between(&out, state, 0.));
        true
    }

    /// Forget the prior leg immediately on retirement or invalidation between rendered frames.
    pub fn clear_ground_loop(&mut self) {
        self.ground_loop = None;
    }

    fn step_ground_loop(
        &mut self, ground: Option<(crate::locomotion::Locomotion, AcceptedGroundLeg)>,
        next: &mut Clock,
    ) {
        let Some((gait, leg)) = ground else {
            self.clear_ground_loop();
            return;
        };
        let drawn = if next.running { &self.run } else { &self.idle };
        if gait.moving() != next.running || !self.loco.row(gait).is_some_and(|(_, clip, _)| clip == drawn) {
            self.clear_ground_loop();
            return;
        }
        if let Some(saved) = &mut self.ground_loop {
            let follows = leg.predecessor.is_some_and(|serial| {
                serial != leg.id.serial && saved.leg == GroundLegId { serial, ..leg.id }
            }) && saved.pending_successor.is_none_or(|id| id == leg.id);
            if !next.running {
                if follows {
                    saved.pending_successor = Some(leg.id);
                } else if saved.leg != leg.id || !leg.partial || saved.pending_successor.is_some() {
                    self.clear_ground_loop();
                }
                return;
            }
            if saved.gait == gait && saved.clip == self.run {
                if follows && !self.running {
                    next.clip_t = saved.seconds;
                }
                if leg.partial {
                    saved.leg = leg.id;
                    saved.pending_successor = None;
                    saved.seconds = next.clip_t;
                    return;
                }
            }
        }
        self.ground_loop = (next.running && leg.partial).then(|| AcceptedLoopPhase {
            leg: leg.id, pending_successor: None, gait, clip: self.run.clone(), seconds: next.clip_t,
        });
    }

    /// Adopt the locomotion clips `rows` (`locomotion::full_clips`) the set has loaded;
    /// their state ids come from the installed graph. Returns one note per row not adopted.
    pub fn enable_locomotion(&mut self, rows: &[(crate::locomotion::Locomotion, String, String)]) -> Vec<String> {
        let mut notes = Vec::new();
        self.loco.rows.clear();
        for (mode, label, clip) in rows {
            if self.set.duration(clip).is_err() {
                notes.push(format!("locomotion {mode:?} withheld (clip {clip} not loaded)"));
                continue;
            }
            self.loco.rows.push((*mode, clip.clone(), self.graph.find(label)));
        }
        if let Some(saved) = &self.ground_loop {
            if !self.loco.row(saved.gait).is_some_and(|(_, clip, _)| clip == &saved.clip) {
                self.clear_ground_loop();
            }
        }
        self.sync_warlock_armed_from_loco();
        notes
    }
    /// Keeps Warlock arm Fresnel disabled when all adopted locomotion clips are unarmed (`hth`)
    /// and restores the authored defaults when armed locomotion clips are adopted.
    fn sync_warlock_armed_from_loco(&mut self) {
        let Some(def) = self.set.warlock_effects.as_ref() else {
            return;
        };
        if self.loco.rows.is_empty() {
            return;
        }
        let unarmed = self.loco.rows.iter().all(|(_, clip, _)| warlock_clip_is_unarmed(clip));
        let next = if unarmed {
            d2r_assets::warlock_effects::RuntimeState::disabled()
        } else {
            let mut st = d2r_assets::warlock_effects::RuntimeState::from_definition(def);
            if let Some(prev) = self.warlock_state.as_ref().filter(|s| s.weapon_state != 0) {
                st.weapon_state = prev.weapon_state;
            }
            st
        };
        self.warlock_state = Some(next);
    }
    /// The locomotion mode and the loop clock rate. The mode's
    /// clip takes the moving slot (`run`) or the standing slot (`idle`); a changed clip of the drawn loop restarts
    /// at phase 0 (as the idle <-> run switch). A cast action keeps its own clock. Pass `running = mode.moving()`
    /// to `set_player`. False when the mode has no adopted clip (nothing changed).
    pub fn apply_hero_motion(&mut self, m: crate::locomotion::HeroMotion) -> bool {
        let Some((_, clip, id)) = self.loco.row(m.mode).cloned() else { return false };
        self.loco.rate = m.clock_rate();
        let moving = m.mode.moving();
        let slot = if moving { &mut self.run } else { &mut self.idle };
        if *slot != clip {
            *slot = clip;
            if moving {
                self.ground_loop = None;
                self.graph.run = id;
            } else {
                self.graph.idle = id;
            }
            if self.action.is_none() && self.running == moving {
                self.clip_t = 0.;
            }
        }
        true
    }
    /// Adopt the run-stop states `stops` (`locomotion::stops`): the families whose
    /// stop clip the set has loaded. Off with `D2R_LOCO_STOP=0`. Returns one note per family left without a stop.
    pub fn enable_stops(&mut self, stops: &crate::locomotion::Stops) -> Vec<String> {
        let mut notes = Vec::new();
        let g = &self.graph;
        let tr = stops.traversal.clone().unwrap_or_default();
        let mut t = crate::locomotion::StopTable {
            on: crate::locomotion::stop_on(),
            run: g.find(&stops.run.label),
            town_neutral: stops.town_neutral.as_deref().and_then(|l| g.find(l)),
            min_run_s: tr.run_stop_required_time_running,
            start_on: crate::locomotion::start_on(),
            skip_window_s: tr.stop_to_start_run_skip_window,
            turn_on: crate::locomotion::turn_on(),
            turn_deg: tr.turn180_threshold_mouse,
            turn_cooldown_s: tr.turn180_cooldown,
            ..Default::default()
        };
        let pick = |s: &Option<crate::locomotion::StopState>, family: &str| s.as_ref().and_then(|s| s.clips.get(family).filter(|c| self.set.duration(c).is_ok()).map(|c| (s.label.clone(), c.clone())));
        for (family, run) in &stops.run.clips {
            if self.set.duration(run).is_err() {
                continue;
            }
            let (field, town) = (pick(&stops.field, family), pick(&stops.town, family));
            if field.is_none() {
                notes.push(format!("run stop of family {family} withheld (no loaded stop clip): the run fades into standing"));
            }
            if field.is_some() || town.is_some() {
                t.rows.push((run.clone(), field, town));
            }
            // Run_Start and the 180-degree turns (off by default; loaded only while their switches are on).
            let (start, start_town) = (pick(&stops.start, family), pick(&stops.start_town, family));
            if t.start_on && (start.is_some() || start_town.is_some()) {
                t.starts.push((run.clone(), start, start_town));
            }
            let turns = [0, 1, 2, 3].map(|i| pick(&stops.turns[i], family));
            if t.turn_on && turns.iter().any(Option::is_some) {
                t.turns.push((run.clone(), turns));
            }
        }
        if t.run.is_none() {
            notes.push(format!("run stop withheld (Run state {} not in the graph)", stops.run.label));
        }
        // The body turn of each loaded turn clip: a clip that turns the body holds the turn law (no double turn).
        self.loco.turn_rot = t.turns.iter().flat_map(|r| r.1.iter().flatten()).map(|(_, c)| (c.clone(), crate::locomotion::clip_turn_deg(&self.set, c).unwrap_or(0.))).collect();
        self.loco.stops = t;
        notes
    }
    /// The run stop before the clocks advance.
    /// - Run -> standing: the family's one-shot stop plays as an action (its crossfades from the state machine:
    ///   Run -> stop on entry, stop -> standing when it ends).
    /// - Walk -> standing (no stop clip in the data): the walk loop fades into the standing loop by the table item.
    /// - A move during the stop ends it and fades into the moving loop by the stop -> moving item.
    fn stop_step(&mut self, running: bool, at: [f32; 3], dt: f32) {
        use crate::locomotion::StopStep;
        let l = &mut self.loco;
        // The run time up to this frame (the decision's input), then the clock of the run going on.
        let ran = if self.running { l.ran_s + dt.max(0.) } else { 0. };
        l.ran_s = if running { ran } else { 0. };
        l.since_turn_s += dt.max(0.);
        // The heading change of this frame (degrees, wrapped to -180..180; positive = from +x toward +z).
        let mut turn_deg = 0.;
        if let Some(p) = self.prev {
            let (dx, dz) = (at[0] - p[0], at[2] - p[2]);
            if dx * dx + dz * dz > 1e-8 {
                let h = dz.atan2(dx);
                if let (Some(before), true) = (l.heading, running && self.running) {
                    turn_deg = ((h - before).to_degrees() + 540.).rem_euclid(360.) - 180.;
                    // Under the turn law the turn is the one from the drawn (stepped) facing.
                    if self.heading64 && crate::heading64::turn_on() {
                        turn_deg = crate::locomotion::turn_input(&l.turn, crate::heading64::heading64(dx, dz));
                    }
                }
                l.heading = Some(h);
            }
        }
        if !running {
            l.heading = None;
        }
        let action = self.action.as_ref().map(|a| (a.0.as_str(), a.1));
        let input = crate::locomotion::StepIn { was_running: self.running, running, action, run_clip: &self.run, run_state: self.graph.run, idle_state: self.graph.idle, ran_s: ran, turn_deg, since_turn_s: self.loco.since_turn_s };
        let step = self.loco.stops.step_in(&input);
        if let StopStep::Play(_, clip) = &step {
            if self.loco.stops.turns.iter().any(|r| r.1.iter().flatten().any(|s| &s.1 == clip)) {
                self.loco.since_turn_s = 0.;
            }
        }
        match step {
            StopStep::Keep => {}
            StopStep::Play(label, clip) => {
                let _ = self.play_action_as(&clip, Some(&label));
            }
            StopStep::Fade => {
                let before = self.segment(&self.clock()).ok();
                // A run that ends during its start or a turn: that one-shot ends too.
                if self.action.as_ref().is_some_and(|a| self.loco.stops.is_stop(&a.0)) {
                    self.action = None;
                }
                self.fade = before.and_then(|b| self.fade_between(&b, self.graph.idle, 0.));
            }
            StopStep::Interrupt => {
                let before = self.segment(&self.clock()).ok();
                self.action = None;
                self.fade = before.and_then(|b| self.fade_between(&b, self.graph.run, 0.));
            }
        }
    }
    /// The run stop playing now (clip, time), if any.
    pub fn stop(&self) -> Option<(&str, f32)> {
        self.action.as_ref().filter(|a| self.loco.stops.is_stop(&a.0)).map(|(c, t)| (c.as_str(), *t))
    }
    /// World positions of the ground-contact joints of the moving clip
    /// (`locomotion::contact_joints`) in the pose drawn now, as (bone, position).
    pub fn feet_world(&self) -> Result<Vec<(String, [f32; 3])>> {
        let joints = crate::locomotion::contact_joints(&self.set, &self.run)?;
        let pose = self.set.pose_matrices_key(&self.pose_key_now()?)?;
        let world = actor_world(self.set.root_rotation, self.yaw, self.at)?;
        Ok(joints.into_iter().map(|i| {
            let m = d2r_animation::multiply(&pose.world[i], &world);
            (self.set.skeleton.bones[i].name.clone(), [m[12], m[13], m[14]])
        }).collect())
    }
    /// The (moving, standing) loop clips and the loop clock rate (read only).
    pub fn locomotion(&self) -> (&str, &str, f32) {
        (&self.run, &self.idle, self.loco.rate)
    }
    /// A position jump (Teleport) that keeps the facing: the next `set_player` sees no delta.
    pub fn jump_to(&mut self, at: [f32; 3]) {
        self.clear_ground_loop();
        self.prev = Some(at);
    }
    pub fn clock(&self) -> Clock {
        Clock { action: self.action.clone(), clip_t: self.clip_t, running: self.running, fade: self.fade.clone() }
    }
    /// The state, clip and clip time a clock draws (the incoming clip of a fade).
    pub fn segment(&self, c: &Clock) -> Result<Segment> {
        match &c.action {
            Some((name, at)) => {
                let (clip, t) = self.action_clip_at(name, *at)?;
                let d = self.set.duration(&clip)?;
                let (state, loops) = match self.step_at(name, *at) {
                    Some((i, (_, _, length), _)) => (self.sequence_states.get(name).and_then(|v| v.get(i).copied().flatten()), self.step_loops(name, i, *length, d)),
                    None => (self.action_state, self.owner_spin_for(name).is_some()),
                };
                Ok(Segment { state, clip, t, loops })
            }
            None => {
                let (clip, state) = if c.running { (&self.run, self.graph.run) } else { (&self.idle, self.graph.idle) };
                let d = self.set.duration(clip)?;
                Ok(Segment { state, clip: clip.clone(), t: c.clip_t.rem_euclid(d), loops: true })
            }
        }
    }
    /// `t` of `clip` one step `dt` later on the outgoing clock of a fade.
    fn fade_time(&self, clip: &str, t: f32, loops: bool, dt: f32) -> f32 {
        let d = self.set.duration(clip).unwrap_or(0.);
        if d <= 0. {
            0.
        } else if loops {
            (t + dt).rem_euclid(d)
        } else {
            (t + dt).min((d - 1e-4).max(0.))
        }
    }
    /// The crossfade that starts when the drawn state changes from `from` to
    /// `to`: the source `crossfadeSeconds` of that transition item; none when the blend is off,
    /// a state is unknown or its time is 0 (a source cut); a missing item fades by the original default
    /// (fadedefault, [`StateGraph::crossfade_or_default`]).
    /// A crossfade still running is replaced: its outgoing pose is dropped (AUTHORED).
    fn fade_between(&self, from: &Segment, to: Option<i64>, dt: f32) -> Option<Fade> {
        if !self.blend_on {
            return None;
        }
        let seconds = self.graph.crossfade_or_default(from.state?, to?)?;
        (seconds > 0.).then(|| Fade { clip: from.clip.clone(), t: self.fade_time(&from.clip, from.t, from.loops, dt), loops: from.loops, elapsed: 0., seconds })
    }
    /// One play step of the clocks: the neutral clip rule ([`Self::step_clips`])
    /// plus the crossfades. A fade starts where an action begins, changes step or ends (the
    /// idle <-> run switch is unchanged: no fade). On its first frame the outgoing weight is 1.
    fn advance(&self, c: Clock, dt: f32, running: bool) -> Clock {
        let dt = dt.max(0.);
        let before = self.segment(&c).ok();
        let had_action = c.action.is_some();
        let (action, clip_t) = self.step_clips(c.action.clone(), c.clip_t, dt, running != c.running);
        let mut fade = c.fade.and_then(|f| {
            let elapsed = f.elapsed + dt;
            (elapsed < f.seconds).then(|| Fade { t: self.fade_time(&f.clip, f.t, f.loops, dt), elapsed, ..f })
        });
        let mut next = Clock { action, clip_t, running, fade: None };
        if let (Some(b), true) = (before, had_action || next.action.is_some()) {
            if let Ok(a) = self.segment(&next) {
                if a.state != b.state || a.clip != b.clip {
                    let fade_dt = if self.classic_spell_pose.is_some() && had_action {
                        (self.set.duration(&b.clip).unwrap_or(b.t) - b.t).max(0.0)
                    } else {
                        dt
                    };
                    fade = self.fade_between(&b, a.state, fade_dt);
                }
            }
        }
        next.fade = fade;
        next
    }
    /// The pose a clock draws: its segment, blended from the fade's outgoing pose.
    /// A run + cast layer `rc` draws the cast over the run instead.
    fn pose_key_of(&self, c: &Clock, rc: &crate::runcast::RunCast) -> Result<PoseKey> {
        if let Some(l) = rc.layer() {
            return Ok(PoseKey { clip: rc.cast_clip().to_string(), t: rc.cast_t(), from: None, run_cast_layer: Some(l), equipment_layer: self.equipment_layer.as_ref().and_then(|l| l.key()), xr: self.xr });
        }
        let s = self.segment(c)?;
        let from = c.fade.as_ref().map(|f| (f.clip.clone(), f.t, fade_weight(f.elapsed / f.seconds))).filter(|(_, _, w)| *w > 0.);
        Ok(PoseKey { clip: s.clip, t: s.t, from, run_cast_layer: None, equipment_layer: self.equipment_layer.as_ref().and_then(|l| l.key()), xr: self.xr })
    }
    /// The pose drawn now.
    pub fn pose_key_now(&self) -> Result<PoseKey> {
        self.pose_key_of(&self.clock(), &self.runcast)
    }
    /// [`Self::advance`] plus the run + cast layer step (its run clock handed to the clock).
    fn advance_run_cast(&self, dt: f32, running: bool) -> (Clock, crate::runcast::RunCast) {
        let mut next = self.advance(self.clock(), dt, running);
        if let Some(f) = next.fade.as_mut() {
            // A run out of a standing cast; default = today's path.
            let g = &self.graph;
            let from = g.resolve(None, &f.clip);
            let item = |to: Option<i64>| from.zip(to).and_then(|(a, b)| g.crossfade_or_default(a, b));
            if let Some((e, s)) = crate::runcast::cast_run_fade(crate::runcast::cast_run_fade_on(), self.running, running, next.action.is_some(), Some((f.elapsed, f.seconds)), item(g.idle), item(g.run)) {
                f.elapsed = e;
                f.seconds = s;
            }
        }
        let mut rc = self.runcast.clone();
        let sync = crate::runcast::step_actor(&mut rc, running, dt, next.action.as_ref());
        if let Some(t) = sync.run_t {
            next.clip_t = t;
            next.fade = None;
        }
        (next, rc)
    }
    /// Start the run + cast layer over the action just started (`play_action_as`),
    /// the run clip on the run clock as it is now.
    pub fn begin_runcast(&mut self, cast: &str) -> Result<()> {
        let (run_d, cast_d) = (self.set.duration(&self.run)?, self.set.duration(cast)?);
        let run = self.run.clone();
        self.runcast.begin(&run, run_d, cast, cast_d, self.clip_t)?;
        self.owner_spin = None;
        self.fade = None;
        let g = &self.graph; // The source run -> cast state pair for the trace
        crate::runcast::note_source(g.run.zip(g.resolve(None, cast)).and_then(|(r, c)| g.crossfade(r, c).map(|x| (g.name(r).to_string(), g.name(c).to_string(), x))));
        Ok(())
    }
    /// The layer state (read only).
    pub fn runcast(&self) -> &crate::runcast::RunCast {
        &self.runcast
    }
    /// The run flag of the last `set_player`, and the ground velocity (HD/s) of the
    /// last move while running (0 standing).
    pub fn running(&self) -> bool {
        self.running
    }
    pub fn run_velocity(&self) -> [f32; 2] {
        if self.running { self.run_velocity } else { [0., 0.] }
    }
    /// The body state id drawn now (the incoming state of a fade; None when the
    /// state is unknown), for the held item's own state crossfade.
    pub fn state_now(&self) -> Option<i64> {
        self.segment(&self.clock()).ok()?.state
    }
    /// The running crossfade as (outgoing clip, elapsed s, crossfade s).
    pub fn fade_now(&self) -> Option<(&str, f32, f32)> {
        self.fade.as_ref().map(|f| (f.clip.as_str(), f.elapsed, f.seconds))
    }
    /// One play step of the clip clocks: (action, idle/run clock) after `dt`.
    /// - While a one-shot action plays, only its clock advances.
    /// - When it reaches its original duration, it ends and the idle/run state starts at phase 0
    ///   at that instant, carrying the overshoot. The C++ baseline does the same:
    ///   `SkillSequence::Pose` = `idle.At(fmod(local - cast.duration, idle.duration))`.
    ///   The original control constructor also writes local phase 0 (wiki "Original animation
    ///   speed and breakpoints180", Constructor defaults).
    /// - A changed `running` restarts the idle/run clock at 0 (unchanged host rule).
    ///
    /// The original 0.2 s / 0.1 s / 0.05 s cast->neutral crossfade (`crossfadeSeconds` of the
    /// state machines) is not applied: its pose blend evaluation is UNRESOLVED.
    fn step_clips(&self, action: Option<(String, f32)>, clip_t: f32, dt: f32, restart: bool) -> (Option<(String, f32)>, f32) {
        let dt = dt.max(0.);
        match action {
            Some((c, t)) => {
                if let Some(pose) = self.classic_spell_pose {
                    return match pose.sample_after(dt) {
                        Ok(sample) => (Some((c, sample)), clip_t),
                        Err(after) => (None, if restart { 0.0 } else { after }),
                    };
                }
                if let Some(sample) = self.owner_spin_for(&c).and_then(|spin| spin.sample(t + dt)) {
                    return (Some((c, sample)), clip_t);
                }
                let n = self.held_time(&c, t, t + dt);
                let d = self.action_duration(&c).unwrap_or(0.);
                if n < d {
                    (Some((c, n)), clip_t)
                } else if restart {
                    (None, 0.)
                } else {
                    (None, n - d)
                }
            }
            None if restart => (None, 0.),
            None => (None, clip_t + dt * self.loco.rate), // The locomotion rate (1.0 outside the client)
        }
    }
    /// Action time `n` (= `t` + dt) after the held-step rule of sequence `name`:
    /// - held: a step time reaching the held step's end wraps to its start (the clip loops);
    /// - not held: a time inside the held step jumps to its end (released, or a tap reaching the
    ///   step), carrying the overshoot, so the next step or the end of the action follows.
    fn held_time(&self, name: &str, t: f32, n: f32) -> f32 {
        let Some(&i) = self.held_steps.get(name) else { return n };
        let Some((_, start, length)) = self.sequences.get(name).and_then(|s| s.get(i)) else { return n };
        let end = start + length;
        if t >= end || n < *start {
            n
        } else if self.held {
            if n < end { n } else { start + (n - start).rem_euclid(*length) }
        } else {
            end + (n - t.max(*start)).max(0.)
        }
    }
    /// The held step of sequence `name` loops its clip (true for a held step).
    fn step_loops(&self, name: &str, i: usize, length: f32, d: f32) -> bool {
        (length > d + 1e-6 && !self.stretched(name, i)) || self.held_steps.get(name) == Some(&i)
    }
    /// Step `i` of sequence `name` is a stretched one-play step.
    fn stretched(&self, name: &str, i: usize) -> bool {
        self.stretched_steps.get(name).is_some_and(|v| v.contains(&i))
    }
    /// Whether the cast button of the playing
    /// action is held. A held step ([`StepLength::Held`]) loops while this is true.
    pub fn set_held(&mut self, held: bool) {
        self.held = held;
    }
    /// The held flag last set.
    pub fn held(&self) -> bool {
        self.held
    }
    /// Index of the held step of sequence `name`, if any.
    pub fn held_step(&self, name: &str) -> Option<usize> {
        self.held_steps.get(name).copied()
    }
    /// This frame's skin key (clip, time) for an action/clip time, as `stage` uses it.
    pub fn skin_key_at(&self, action: Option<&(String, f32)>, clip_t: f32) -> Result<(String, f32)> {
        if let Some((name, at)) = action {
            return self.action_clip_at(name, *at);
        }
        let clip = if self.running { &self.run } else { &self.idle };
        let duration = self.set.duration(clip)?;
        Ok((clip.to_string(), clip_t.rem_euclid(duration)))
    }
    /// (clip, clip time) of action `name` at action time `t`.
    /// - A plain clip is one step of one play.
    /// - Within a step, a clip shorter than the step loops; the last step is held on its
    ///   last pose until `set_player` ends the action.
    fn action_clip_at(&self, name: &str, t: f32) -> Result<(String, f32)> {
        let Some((step_i, step, is_last)) = self.step_at(name, t) else {
            if let Some(t) = self.owner_spin_for(name).and_then(|spin| spin.sample(t)) {
                return Ok((name.to_owned(), t));
            }
            let d = self.set.duration(name)?;
            return Ok((name.to_string(), t.max(0.).min((d - 1e-4).max(0.))));
        };
        let (i, (clip, start, length), is_last) = (step_i, step, is_last);
        let d = self.set.duration(clip)?;
        let mut local = (t - start).max(0.);
        if self.stretched(name, i) {
            // One play spread over the step length (no loop).
            return Ok((clip.clone(), (local / length * d).min((d - 1e-4).max(0.))));
        }
        if is_last {
            local = local.min((length - 1e-4).max(0.));
        }
        Ok((clip.clone(), if local < d { local } else { local.rem_euclid(d) }))
    }
    /// The step of sequence `name` playing at action time `t` (clip, start, length) and
    /// whether it is the last step; None when `name` is not a sequence.
    fn step_at(&self, name: &str, t: f32) -> Option<(usize, &(String, f32, f32), bool)> {
        let (last, rest) = self.sequences.get(name)?.split_last()?;
        Some(rest.iter().position(|(_, start, length)| t < start + length).map_or((rest.len(), last, true), |i| (i, &rest[i], false)))
    }
    /// Length (s) of action `name`: its sequence's step lengths summed, else the clip's.
    fn action_duration(&self, name: &str) -> Result<f32> {
        match self.sequences.get(name) {
            Some(steps) => Ok(steps.last().map(|(_, s, l)| s + l).unwrap_or(0.)),
            None => self.set.duration(name),
        }
    }
    /// Define action sequence `name` from steps whose clips are loaded with the set.
    /// [`Self::play_action`] with `name` then plays the steps back to back (hard step cuts:
    /// the original step crossfades are UNRESOLVED like the cast->neutral ones). Returns the
    /// total length (s).
    pub fn define_sequence(&mut self, name: &str, steps: &[ActionStep]) -> Result<f32> {
        need(!steps.is_empty(), "a sequence needs a step")?;
        need(self.set.duration(name).is_err(), "a sequence name must not be a clip name")?;
        let mut out = Vec::with_capacity(steps.len());
        let mut start = 0f32;
        let mut held = None;
        let mut stretched = Vec::new();
        for (i, s) in steps.iter().enumerate() {
            let d = self.set.duration(&s.clip)?;
            let length = match s.length {
                StepLength::Plays(n) => d * n as f32,
                StepLength::Seconds(x) => x,
                StepLength::Stretched(x) => {
                    stretched.push(i);
                    x
                }
                // One play is the loop unit; the step repeats it while held.
                StepLength::Held => {
                    need(held.replace(i).is_none(), "a sequence has at most one held step")?;
                    d
                }
            };
            need(length.is_finite() && length > 0., "a sequence step needs a positive length")?;
            out.push((s.clip.clone(), start, length));
            start += length;
        }
        let states = steps.iter().map(|s| self.graph.resolve(s.state.as_deref(), &s.clip)).collect();
        self.sequence_states.insert(name.to_string(), states);
        match held {
            Some(i) => self.held_steps.insert(name.to_string(), i),
            None => self.held_steps.remove(name),
        };
        if stretched.is_empty() {
            self.stretched_steps.remove(name);
        } else {
            self.stretched_steps.insert(name.to_string(), stretched);
        }
        self.sequences.insert(name.to_string(), out);
        Ok(start)
    }
    /// The steps of sequence `name`: (clip, start s, length s).
    pub fn sequence(&self, name: &str) -> Option<&[(String, f32, f32)]> {
        self.sequences.get(name).map(Vec::as_slice)
    }
    /// The next frame's skin key if the next `set_player` repeats the last `dt` and
    /// keeps `running` (the same arithmetic as `set_player`, so a fixed step predicts bit-exactly).
    fn predicted_skin_key(&self) -> Result<PoseKey> {
        let dt = if self.owner_spin.is_some() { self.last_dt * self.action_rate } else { self.last_dt };
        let (c, rc) = self.advance_run_cast(dt, self.running);
        let mut k = self.pose_key_of(&c, &rc)?;
        // The equipment layer one step ahead, as set_player will step it.
        if let (Some(l), Ok(s)) = (&self.equipment_layer, self.segment(&c)) {
            let mut l = l.clone();
            l.step(&s.clip, s.t, self.last_dt);
            k.equipment_layer = l.key();
        }
        Ok(k)
    }
    /// The worker for a bound actor (spawned once; None when off or the spawn failed).
    fn skin_worker(&mut self) -> Option<&mut SkinWorker> {
        if self.skin_worker.is_none() && skin_worker_enabled() && self.gpu.is_some() {
            match SkinWorker::spawn(&self.set) {
                Ok(w) => self.skin_worker = Some(w),
                Err(e) => println!("906 player skin worker WITHHELD ({e}); the frame thread skins"),
            }
        }
        self.skin_worker.as_mut()
    }
    /// Kick `key` unless it is already in flight. A finished other job is taken back
    /// (its buffer reused); with `wait` an unfinished one is waited for, else nothing is kicked.
    fn kick_skin(&mut self, key: SkinKey, wait: bool) {
        let pose_only = self.gpu.as_ref().is_some_and(|g| g.is_skin4());
        let mut buf = if pose_only { Vec::new() } else { std::mem::take(&mut self.skin_buf) };
        let Some(w) = self.skin_worker() else {
            if !pose_only {
                self.skin_buf = buf;
            }
            return;
        };
        if w.inflight() == Some(&key) && w.inflight_pose_only() == Some(pose_only) {
            if !pose_only {
                self.skin_buf = buf;
            }
            return;
        }
        if w.inflight().is_some() {
            match w.take(wait) {
                Some((_, Ok((b, _)))) if !pose_only && buf.is_empty() => buf = b,
                Some(_) => {}
                None if w.inflight().is_some() => {
                    if !pose_only {
                        self.skin_buf = buf;
                    }
                    return;
                }
                None => {}
            }
        }
        if let Err(b) = w.kick_mode(key, buf, pose_only) {
            if !pose_only {
                self.skin_buf = b;
            }
        }
    }
    /// At the play update, kick this frame's exact skin (or pose-only for key-4 GPU skin)
    /// if the one-frame-ahead prediction missed (a finished stale job is taken back; an unfinished
    /// one is not waited for).
    fn kick_skin_exact(&mut self) {
        if self.gpu.is_none() || self.skin_worker.is_none() {
            return;
        }
        if let Ok(k) = self.pose_key_now() {
            self.kick_skin(k.skin_key(), false);
        }
    }
    /// The clip drawn now (seq: the playing step's clip of a sequence action).
    fn clip(&self) -> &str {
        if let Some((c, t)) = &self.action {
            return self.step_at(c, *t).map_or(c.as_str(), |(_, (s, _, _), _)| s.as_str());
        }
        if self.running { &self.run } else { &self.idle }
    }
    /// The clip drawn now, its time (as posed), its duration and whether it loops
    /// (idle/run loop; an action clip is one-shot; seq: a sequence step longer than one play
    /// of its clip loops).
    pub fn clip_now(&self) -> Option<(&str, f32, f32, bool)> {
        let clip = self.clip();
        // A confirmed body loop supplies no generic animation sound timeline.
        if self.action().is_some_and(|name| self.owner_spin_for(name).is_some()) {
            return None;
        }
        let d = self.set.duration(clip).ok()?;
        Some(match &self.action {
            Some((name, at)) => {
                let (_, t) = self.action_clip_at(name, *at).ok()?;
                let looped = self.step_at(name, *at).is_some_and(|(i, (_, _, l), _)| self.step_loops(name, i, *l, d));
                (clip, t, d, looped)
            }
            None => (clip, self.clip_t.rem_euclid(d), d, true),
        })
    }

    /// entity JSON path (`data/hd/character/player/<class>/<class>.json`) for per-class timeline resolution.
    pub fn entity_path(&self) -> &str {
        &self.set.entity
    }

    /// armor weight variant (`"lit"`, `"med"`, `"hvy"`) for footstep weight selection.
    pub fn variant(&self) -> &str {
        &self.set.variant
    }
    /// Start a one-shot action: a clip loaded with the set, or a sequence defined with
    /// [`Self::define_sequence`]. Returns its length (s): the clip's original duration or the
    /// sum of the sequence steps.
    pub fn play_action(&mut self, clip: &str) -> Result<f32> {
        self.play_action_as(clip, None)
    }
    /// [`Self::play_action`] with the state (`name` or `_name`) of a plain clip
    /// action for its crossfades (None = resolved from the clip; a sequence uses its step states).
    /// The crossfade from the pose drawn now starts at once (outgoing weight 1 this frame).
    pub fn play_action_as(&mut self, clip: &str, state: Option<&str>) -> Result<f32> {
        let d = self.action_duration(clip)?;
        self.clear_ground_loop();
        let before = self.segment(&self.clock()).ok();
        self.owner_spin = None;
        self.action_state = if self.sequences.contains_key(clip) { None } else { self.graph.resolve(state, clip) };
        self.action = Some((clip.to_string(), 0.));
        static NEXT_ACTION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.action_stamp = NEXT_ACTION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.action_serial = self.action_serial.wrapping_add(1);
        self.classic_spell_pose = None;
        self.action_rate = 1.0;
        let after = self.segment(&self.clock()).ok();
        self.fade = match (before, after) {
            (Some(b), Some(a)) => self.fade_between(&b, a.state, 0.),
            _ => None,
        };
        Ok(d)
    }
    /// Clip time (s) at which bone `bone` is lowest (model world Y) over `clip`, sampled
    /// every `step` s; None when the clip or bone is missing.
    pub fn bone_lowest_time(&self, clip: &str, bone: &str, step: f32) -> Option<f32> {
        let i = self.set.bone_index(bone)?;
        let d = self.set.duration(clip).ok()?;
        let (mut best, mut at, mut t) = (f32::MAX, None, 0f32);
        while t < d && step > 0. {
            let y = self.set.pose_matrices(clip, t).ok()?.world.get(i)?[13];
            if y < best {
                (best, at) = (y, Some(t));
            }
            t += step;
        }
        at
    }
    /// Play the current action's HD clip at `rate` (wall seconds x rate = clip
    /// seconds) until it ends; a new action starts at rate 1.
    pub fn set_action_rate(&mut self, rate: f32) {
        if self.action.is_some() && rate.is_finite() && rate > 0.0 {
            self.action_rate = rate;
        }
    }
    pub fn set_classic_spell_pose(&mut self, pose: crate::spell_pose::ClassicSpellPose) {
        self.owner_spin = None;
        self.classic_spell_pose = Some(pose);
    }

    pub fn has_classic_spell_pose(&self) -> bool {
        self.classic_spell_pose.is_some()
    }

    /// The playing action is a forwarded-rate cast clip whose classic cast mode has ended (its tail
    /// plays; the hero may cast again or move).
    pub fn classic_cycle_done(&self) -> bool {
        self.action.is_some() && self.classic_spell_pose.is_some_and(|p| p.cycle_done())
    }

    /// The forwarded HD rate of the playing cast clip (None: none, or the release-mapped pose).
    pub fn forwarded_rate(&self) -> Option<f32> {
        self.action.as_ref().and(self.classic_spell_pose).and_then(|p| p.rate())
    }

    /// End the tail of a forwarded-rate cast clip now (the classic mode has ended): the idle or run
    /// state takes over at phase 0 with the state machine crossfade from the clip's current pose. False when the
    /// action is not such a tail.
    pub fn cut_cast_tail(&mut self) -> bool {
        if !self.classic_cycle_done() {
            return false;
        }
        let before = self.segment(&self.clock()).ok();
        self.owner_spin = None;
        self.action = None;
        self.classic_spell_pose = None;
        self.action_rate = 1.;
        self.clip_t = 0.;
        let state = if self.running { self.graph.run } else { self.graph.idle };
        self.fade = before.and_then(|out| self.fade_between(&out, state, 0.));
        true
    }

    pub fn action_rate(&self) -> f32 {
        self.action_rate
    }
    /// Facing yaw of this frame (`actor_world` convention).
    pub fn yaw(&self) -> f32 {
        self.yaw
    }
    /// Take over at a ground position and facing (avatar switch): no action, idle clip restarts.
    pub fn place(&mut self, at: [f32; 3], yaw: f32) {
        self.clear_ground_loop();
        self.owner_spin = None;
        self.at = at;
        self.prev = Some(at);
        self.yaw = yaw;
        self.loco.turn = Default::default(); // The turn law restarts from this facing
        self.action = None;
        self.classic_spell_pose = None;
        self.clip_t = 0.;
        self.fade = None;
        self.runcast.clear();
    }
    /// XZ footprint radius (world HD units) of this avatar's idle clip, 16 samples
    /// ([`ActorSet::footprint_radius_hd`]). For an AUTHORED spawn clearance: players have no
    /// original collision size for the model (UNRESOLVED). None if the pose fails.
    pub fn footprint_radius_hd(&self) -> Option<f32> {
        self.set.footprint_radius_hd(&self.idle, 16).ok()
    }
    /// Original idle and run clip names of this avatar.
    /// Idle / run clips of the held weapon class (loaded clips only); the clock keeps
    /// its phase (both loop on `clip_t`), a running crossfade keeps its outgoing clip.
    pub fn set_locomotion_clips(&mut self, idle: &str, run: &str) -> Result<()> {
        self.set.duration(idle)?;
        self.set.duration(run)?;
        if self.run != run {
            self.clear_ground_loop();
        }
        self.idle = idle.into();
        self.run = run.into();
        Ok(())
    }
    /// A look can be reused by Create and the character roster. Select its graph on placement.
    pub fn set_frontend_graph(&mut self, create: Option<&StateGraph>) {
        // Only the front end calls this; its actors keep their skin programs.
        static KEEP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        self.keep_skin = *KEEP.get_or_init(|| !std::env::var("D2R_FE_KEEP_SKIN_PROGRAMS").is_ok_and(|v| v.trim() == "0"));
        match create {
            Some(graph) => self.graph.clone_from(graph),
            None => self.graph = StateGraph::default(),
        }
    }

    /// The standing slot must identify the installed state of the loop after an action ends.
    pub fn set_frontend_loop(&mut self, clip: &str) -> Result<()> {
        self.set_locomotion_clips(clip, clip)?;
        self.graph.idle = self.graph.resolve(None, clip);
        self.graph.run = self.graph.idle;
        Ok(())
    }

    pub fn clips(&self) -> (&str, &str) {
        (&self.idle, &self.run)
    }
    /// The moving clip (`clips().1`) is the `State_Walk` clip, so the avatar walks (walk
    /// step sounds, monster walk speed), never runs.
    pub fn walks(&self) -> bool {
        self.walks
    }
    /// The action clip playing now, if any.
    pub fn action(&self) -> Option<&str> {
        self.action.as_ref().filter(|a| !self.loco.stops.is_stop(&a.0)).map(|(c, _)| c.as_str()) // A run stop is locomotion, not an action
    }
    pub fn action_stamp(&self) -> Option<u64> {
        self.action.as_ref().map(|_| self.action_stamp)
    }

    pub fn action_serial(&self) -> Option<u64> {
        self.action().map(|_| self.action_serial)
    }
    /// diabskills: time (s) of the playing action (sequence time for a sequence action).
    pub fn action_time(&self) -> Option<f32> {
        self.action.as_ref().filter(|a| !self.loco.stops.is_stop(&a.0)).map(|(_, t)| *t)
    }
    /// Face the 64-step path heading from now on (`heading64`, the owner's switch).
    pub fn set_heading64(&mut self, on: bool) {
        self.heading64 = on;
    }
    /// The facing input of a travel or aim delta: its 64-step heading when switched on.
    fn travel(&self, dx: f32, dz: f32) -> [f32; 3] {
        if self.heading64 { crate::heading64::quantize(dx, dz) } else { [dx, 0., dz] }
    }
    /// The classic turn law draws the facing (64 steps on and `D2R_TURN` not 0).
    fn turn_law_on(&self) -> bool {
        self.heading64 && crate::heading64::turn_on()
    }
    /// One frame of the turn law (`heading64::Turn`): a new travel heading becomes the
    /// target, and the drawn facing steps toward it on the 25 Hz clock. The first facing is the one drawn now.
    /// While a turn clip that turns the body plays (`Table::clip_turns`), the facing holds and the law's turn
    /// ends with the clip (no double turn).
    fn turn_law(&mut self, target: Option<u8>, dt: f32) {
        if self.loco.turn.dir.is_none() {
            let Ok(w) = actor_world(self.set.root_rotation, self.yaw, [0.; 3]) else { return };
            let f = dir(&w, self.forward);
            self.loco.turn = crate::heading64::Turn::at(crate::heading64::heading64(f[0], f[2]));
        }
        if let Some(h) = target {
            self.loco.turn.target(h);
        }
        if self.action.as_ref().is_some_and(|a| self.loco.clip_turns(&a.0)) {
            self.loco.turn_hold = true;
            return;
        }
        if std::mem::take(&mut self.loco.turn_hold) {
            self.loco.turn.snap();
        }
        let Some(d) = self.loco.turn.advance(dt) else { return };
        // The facing turns at the render rate between the law's 25 Hz frames (D2R_TURN_SMOOTH=0 off).
        let d = if crate::heading64::turn_smooth_on() { self.loco.turn.drawn().unwrap_or(d as f32) } else { d as f32 };
        if let Ok(y) = facing_yaw(self.set.root_rotation, self.forward, heading_direction(d)) {
            self.yaw = y;
        }
    }
    /// The turn law's state (read only).
    pub fn turn(&self) -> crate::heading64::Turn {
        self.loco.turn
    }
    /// The body turn of each loaded turn clip (clip, degrees; read only).
    pub fn turn_rot(&self) -> &[(String, f32)] {
        &self.loco.turn_rot
    }
    /// Ground position of this frame (y = terrain floor).
    pub fn at(&self) -> [f32; 3] {
        self.at
    }
    /// Turn to face a world point (cast target), the same heading rule as movement.
    pub fn face(&mut self, to: [f32; 3]) {
        let (dx, dz) = (to[0] - self.at[0], to[2] - self.at[2]);
        if dx * dx + dz * dz > 1e-8 {
            if let Ok(y) = facing_yaw(self.set.root_rotation, self.forward, self.travel(dx, dz)) {
                self.yaw = y;
                self.cast_faced = true;
                // A cast faces at once (UNRESOLVED for the law); the law goes on from there.
                if self.turn_law_on() {
                    self.loco.turn = crate::heading64::Turn::at(crate::heading64::heading64(dx, dz));
                    self.loco.turn_hold = false;
                }
            }
        }
    }
    /// Re-skin, (re)bind to the owner window's donor bank when it changed, and stage
    /// this frame's bank in `ring`. `bank` is the host's canonical setter of the frame.
    /// No precise owner: the hair and player-shadow blocks stay unbound.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
    ) -> Result<()> {
        self.stage_owned(device, queue, pipeline, ring, bank, windows, None)
    }
    /// `stage` with the host's precise owner and repository root (`hair`). When given,
    /// the actor's StandardHair groups and (unless D2R_PLAYER_SHADOW=0) its slice-0 caster
    /// are prepared once and staged with the same frame bank.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_owned(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>,
    ) -> Result<()> {
        self.stage_owned_terrain(device, queue, pipeline, ring, bank, windows, &TerrainWindows::new(), hair)
    }
    /// [`Self::stage_owned`] with the bound terrain windows: without a bound Standard draw the
    /// donor comes from a terrain window ([`donor`], HOST POLICY, printed once per donor change).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_owned_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &TerrainWindows,
        hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>,
    ) -> Result<()> {
        // One writer for the stage, finished (its copies submitted) on every return,
        // so a buffer whose last written bytes are tracked always receives them.
        let mut belt = self.belt.take();
        if let Some(e) = self.upload_pending.take() {
            // Not taken by the host since the last stage: submitted here, before this stage's copies.
            queue.submit([e.finish()]);
            if let Some(b) = belt.as_mut() {
                b.recall();
            }
        }
        if std::mem::take(&mut self.upload_taken) {
            println!("906 player belt INVARIANT BROKEN: the taken upload encoder was not confirmed submitted before this stage; the actor binds again (full writes)");
            self.force_rebind = true;
        }
        let mut up = if player_belt() {
            crate::upload::Writer::Belt {
                belt: belt.get_or_insert_with(|| crate::upload::Belt::new(device)),
                encoder: device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("player belt") }),
                writes: 0,
                bytes: 0,
            }
        } else {
            crate::upload::Writer::Queue(queue)
        };
        let r = self.stage_owned_terrain_via(device, queue, pipeline, ring, bank, windows, terrain, hair, &mut up);
        let t = std::time::Instant::now();
        if self.upload_push {
            self.upload_pending = up.finish_deferred();
        } else {
            up.finish(queue);
        }
        crate::frame_trace::add_since(crate::frame_trace::Slot::ActorBeltNs, t);
        self.belt = belt;
        r
    }
    /// The last stage's copy encoder (only with `upload_push`), for the host to submit
    /// before any command that reads the actor's buffers (its frame's first segment).
    /// INVARIANT: a taken encoder MUST be submitted before the next stage, then confirmed with [`Self::recall_upload`].
    pub fn take_upload(&mut self) -> Option<wgpu::CommandEncoder> {
        let e = self.upload_pending.take();
        self.upload_taken |= e.is_some();
        e
    }
    /// The host submitted the taken encoder; the belt's closed chunks come back.
    pub fn recall_upload(&mut self) {
        self.upload_taken = false;
        if let Some(b) = self.belt.as_mut() {
            b.recall();
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn stage_owned_terrain_via(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        ring: &mut BankRing,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &TerrainWindows,
        hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>,
        up: &mut crate::upload::Writer<'_>,
    ) -> Result<()> {
        self.staged = None;
        self.last_pose = None;
        self.last_bank = None;
        if self.device.as_ref() != Some(device) || std::mem::take(&mut self.force_rebind) {
            if self.device.is_some() {
                self.views = None;
                self.gpu = None;
                self.donor = None;
                self.donor_images.clear();
                self.skin_skip.clear();
                self.caster_withheld = false;
                #[cfg(feature = "map-shadow")]
                {
                    self.hair = None;
                    self.skin = None;
                    self.caster = None;
                    self.velocity_slot = Default::default();
                    self.prewarm = None;
                    self.prewarmed_hair = None;
                    self.prewarmed_skin = None;
                    self.kept_skin = None;
                    self.warlock_textures = None;
                    self.warlock_rarm = None;
                    self.warlock_rarm_withheld = false;
                }
            }
            self.device = Some(device.clone());
        }
        if !self.parity_done && std::env::var("D2R_DONOR_PARITY").is_ok_and(|v| v == "1") {
            if let Some(line) = donor_parity(windows, terrain) {
                println!("{line}");
                self.parity_done = true;
            }
        }
        let key = donor(self.at, self.donor.as_deref(), windows, terrain);
        let Some(key) = key else {
            // No bound Standard window: the donor (draw 0 source bank + environment images 34/35/37)
            // has no source, so the actor is not drawn this frame (counted; the first one is printed).
            if self.no_donor_frames == 0 {
                println!("906 player actor NOT STAGED (no bound Standard window for the donor bank and environment images 34/35/37)");
            }
            self.no_donor_frames += 1;
            return Ok(());
        };
        let pk = self.pose_key_now()?;
        let world = actor_world(self.set.root_rotation, self.yaw, self.at)?;
        let s0 = std::time::Instant::now();
        let mut worker_pose: Option<d2r_animation::Pose> = None;
        #[cfg(feature = "map-shadow")]
        if self.awaits_skin4 && player_gpuskin_on() && gpuskin::rebind_ready(&self.set) {
            self.awaits_skin4 = false;
            self.gpu = None;
        }
        if self.gpu.is_none() || self.donor.as_deref() != Some(key.as_str()) {
            let (donor, images) = donor_inputs(&key, windows, terrain)?;
            if key.starts_with(TERRAIN_DONOR) {
                println!("906 player actor donor HOST POLICY: {key} (no bound Standard window with a draw): window root constants with CB4 roots 4/18 zeroed (window producer per-draw rule) + that window's t34/t35/t37");
            }
            self.first_ms = [0.; 6];
            let stage_start = std::time::Instant::now();
            if self.views.is_none() {
                self.views = Some(payload_views(device, queue, &self.set.entity, &self.set.textures)?);
            }
            self.first_ms[0] = stage_start.elapsed().as_secs_f64() * 1e3;
            let sb = actor_source_bank(&donor, &world)?;
            let first = bank(&sb)?;
            let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
            #[cfg(feature = "map-shadow")]
            let skin4 = if player_gpuskin_on()
                && gpuskin::on()
                && crate::spot_shadow::receiver_for(pipeline).is_none()
            {
                let pending = gpuskin::pending();
                self.awaits_skin4 = pending;
                if !pending {
                    let pm = self.set.pose_matrices_key(&pk)?;
                    match gpuskin::bind_unit(device, pipeline, ring, &self.set, &pm.skin, sb.clone(), &first, &images, views) {
                        Ok(g) => Some((g, pm)),
                        Err(_) => None,
                    }
                } else {
                    None
                }
            } else {
                self.awaits_skin4 = false;
                None
            };
            #[cfg(not(feature = "map-shadow"))]
            let skin4: Option<(ActorGpu, d2r_animation::Pose)> = None;
            match skin4 {
                Some((g, pm)) => {
                    self.gpu = Some(g);
                    if skin_worker_pose_on() {
                        worker_pose = Some(pm);
                    }
                }
                None => {
                    let pose = self.set.pose_key(&pk)?;
                    self.gpu = Some(crate::spot_shadow::bind_views(device, pipeline, ring, &pose, sb, &first, &images, views)?); // Front-end spot shadow receivers
                }
            }
            self.first_ms[1] = stage_start.elapsed().as_secs_f64() * 1e3 - self.first_ms[0];
            #[cfg(feature = "map-shadow")]
            if let Some(Err(e)) = self.skin.as_mut().map(|s| s.set_donor(device, queue, &first, &images)) {
                self.withhold_skin(&format!("donor rebind: {e}"));
            }
            self.donor_images = images;
            self.donor = Some(key);
            self.rebinds += 1;
        } else if self.gpu.as_ref().is_some_and(|g| g.is_skin4()) {
            // loadperf Report 87: key-4 GPU skinning on the player avatar — takes the
            // one-frame-ahead pose-only result from `skin_worker` (zero CPU vertex skinning,
            // zero main-thread skeleton evaluation on hit) and writes only packed bone palettes
            // via `MultiPack` (`D2R_PLAYER_GPUSKIN=0` off).
            let key = pk.skin_key();
            let w0 = std::time::Instant::now();
            let ready = match self.skin_worker.as_mut() {
                Some(w) if w.inflight() == Some(&key) => match w.take(true) {
                    Some((k, Ok((_, p)))) if k == key => Some(p),
                    _ => None,
                },
                _ => None,
            };
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorTakeNs, w0);
            let pm = match ready {
                Some(p) => {
                    self.skin_worker_hits += 1;
                    p
                }
                None => {
                    self.skin_sync_frames += 1;
                    crate::frame_trace::add(crate::frame_trace::Slot::ActorSkinSync, 1);
                    self.set.pose_matrices_key(&pk)?
                }
            };
            self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?.write_palettes(up, &pm.skin)?;
            if skin_worker_pose_on() {
                worker_pose = Some(pm);
            }
            let a0 = std::time::Instant::now();
            if let Ok(next) = self.predicted_skin_key() {
                self.kick_skin(next.skin_key(), true);
            }
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorAheadNs, a0);
        } else {
            // The worker's result on an exact (clip, time bits) key, else the frame thread
            // skins (same bytes either way, reused buffers, meshes over SKIN_THREADS threads).
            let key = pk.skin_key();
            let w0 = std::time::Instant::now();
            let ready = match self.skin_worker.as_mut() {
                Some(w) if w.inflight() == Some(&key) && w.inflight_pose_only() == Some(false) => match w.take(true) {
                    Some((k, Ok(bp))) if k == key => Some(bp),
                    _ => None,
                },
                _ => None,
            };
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorTakeNs, w0);
            let (raw, pose) = match ready {
                Some((b, p)) => {
                    self.skin_worker_hits += 1;
                    (b, p)
                }
                None => {
                    let mut raw = std::mem::take(&mut self.skin_buf);
                    let p = self.set.skin_into_key_with_pose(&pk, &mut raw)?;
                    self.skin_sync_frames += 1;
                    crate::frame_trace::add(crate::frame_trace::Slot::ActorSkinSync, 1);
                    (raw, p)
                }
            };
            if skin_worker_pose_on() {
                worker_pose = Some(pose);
            }
            self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?.write_vertices_via(up, &raw)?;
            self.skin_buf = raw;
            // One frame ahead: the next frame's skin at the predicted time.
            let a0 = std::time::Instant::now();
            if let Ok(next) = self.predicted_skin_key() {
                self.kick_skin(next.skin_key(), true);
            }
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorAheadNs, a0);
        }
        self.skin_ms = s0.elapsed().as_secs_f64() * 1e3;
        crate::frame_trace::add_since(crate::frame_trace::Slot::ActorBodyNs, s0);
        static ACTOR_BANK_INPLACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let actor_bank_inplace = *ACTOR_BANK_INPLACE.get_or_init(|| {
            std::env::var("D2R_ACTOR_BANK_INPLACE").map_or(true, |v| v.trim() != "0")
        });
        let g = self.gpu.as_mut().ok_or_else(|| bad("bound actor"))?;
        if actor_bank_inplace {
            actor_source_bank_in_place(&mut g.source_bank, &world)?;
        } else {
            g.source_bank = actor_source_bank(&g.source_bank, &world)?;
        }
        let b = bank(&g.source_bank)?;
        // The player bank (map_player::player_bank) carries mask 5 and CB1 set 1.
        if crate::map_player::is_player_bank(&b) {
            crate::map_player::player_guards(&b)?;
        } else {
            crate::map_standard::standard_guards(&b)?;
        }
        g.write_root16_via(up, &b)?;
        self.staged = Some(ring.stage(&b)?);
        crate::map_player::report_once(&mut self.light_reported, &b);
        if self.donor.as_deref().is_some_and(|d| d.starts_with(TERRAIN_DONOR)) {
            self.terrain_donor_frames += 1;
        }
        // The caster's pose matrices, reused by the hair stage (same key `pk`).
        #[cfg(feature = "map-shadow")]
        let mut caster_pose: Option<d2r_animation::Pose> = None;
        #[cfg(feature = "map-shadow")]
        static PLAYER_SHADOW_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        #[cfg(feature = "map-shadow")]
        let player_shadow_on = if actor_bank_inplace {
            *PLAYER_SHADOW_ON.get_or_init(|| std::env::var("D2R_PLAYER_SHADOW").as_deref() != Ok("0"))
        } else {
            std::env::var("D2R_PLAYER_SHADOW").as_deref() != Ok("0")
        };
        #[cfg(feature = "map-shadow")]
        if let Some((owner, root)) = hair.filter(|_| !self.caster_withheld && player_shadow_on) {
            // diablo player shadow, ON by default since shadowon (D2R_PLAYER_SHADOW=0 off): slice-0 caster of the body and hair parts. Human visual approval: none yet.
            let c0 = std::time::Instant::now();
            need(owner.device() == device, "caster owner device is the host device")?;
            if self.caster.is_none() {
                // A missing input or failed translation withholds the caster (one line), never the frame.
                // `secondary` is a parameter so a class whose RF6 slice-1 bind fails keeps its slice-0 caster.
                let mut bind = |secondary: bool| -> Result<crate::map_actor_shadow::PlayerCaster> {
                    if crate::map_actor_shadow::secondary_shadow::enabled() {
                        need(self.set.entity == SORCERESS_ENTITY, "RF6 fresh diagnostic supports the qualified Sorceress only")?;
                    }
                    let shaders = self.set.shaders.as_ref().ok_or_else(|| bad("unresolved input: installed hair/caster shader containers"))?;
                    // The programs, modules, pipelines and sampler made once per device (`caster_shared`).
                    if let Some(e) = crate::caster_shared::get(owner, root, shaders, crate::map_shadows::depth_policy()) {
                        self.first_ms[2] = c0.elapsed().as_secs_f64() * 1e3;
                        let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
                        return crate::map_actor_shadow::PlayerCaster::bind_shared(owner, root, &e.programs, &e.shared, &self.set.casters, &self.set.hair, views, secondary);
                    }
                    let programs = crate::map_actor_shadow::CasterPrograms::prepare(shaders, &device.limits())?;
                    self.first_ms[2] = c0.elapsed().as_secs_f64() * 1e3;
                    let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
                    crate::map_actor_shadow::PlayerCaster::bind_with_secondary(owner, root, &programs, &self.set.casters, &self.set.hair, views, crate::map_shadows::depth_policy(), secondary)
                };
                let secondary = self.river_secondary || crate::map_actor_shadow::secondary_shadow::enabled();
                let mut bound = bind(secondary);
                if secondary && crate::map_actor_shadow::secondary_shadow::unit_slice1_on() && !crate::map_actor_shadow::secondary_shadow::enabled() {
                    if let Err(e) = &bound {
                        // UNRESOLVED class for the slice-1 caster; the old slice-0 player caster stays.
                        println!("906 player caster pf: slice-1 (RF6) bind failed for {} ({e}); UNRESOLVED class, slice-0 caster kept", self.set.entity);
                        bound = bind(false);
                    }
                }
                match bound {
                    Ok(c) => {
                        self.first_ms[3] = c0.elapsed().as_secs_f64() * 1e3 - self.first_ms[2];
                        println!("906 player caster (diablo): {}", c.receipt);
                        self.caster = Some(c);
                    }
                    Err(e) => {
                        println!("906 player caster WITHHELD ({e})");
                        self.caster_withheld = true;
                    }
                }
            }
            if let Some(c) = self.caster.as_mut() {
                let pose = match worker_pose.take() {
                    Some(p) => p,
                    None => self.set.pose_matrices_key(&pk)?,
                };
                c.stage_via(up, &b, &pose.skin)?;
                if share_pose() {
                    caster_pose = Some(pose);
                }
            }
            self.caster_ms = c0.elapsed().as_secs_f64() * 1e3;
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorCasterNs, c0);
        }
        // The player's original velocity inputs, only while DLSS SR runs.
        #[cfg(feature = "map-shadow")]
        if let Some((owner, root)) = hair.filter(|_| crate::map_velocity::enabled()) {
            let pose = match caster_pose.as_ref().or(worker_pose.as_ref()) {
                Some(p) => std::borrow::Cow::Borrowed(p),
                None => std::borrow::Cow::Owned(self.set.pose_matrices_key(&pk)?),
            };
            self.velocity_slot.stage(owner, root, queue, &self.set, self.views.as_deref(), &b, &pose.skin);
        }
        // One pose_matrices per frame, shared by the hair and the skin.
        #[cfg(feature = "map-shadow")]
        let mut shared_pose: Option<d2r_animation::Pose> = caster_pose.or(worker_pose);
        #[cfg(feature = "map-shadow")]
        if let Some((owner, root)) = hair.filter(|_| self.hair_on()) {
            let h0 = std::time::Instant::now();
            need(owner.device() == device, "hair owner device is the host device")?;
            if self.hair.is_none() {
                self.join_prewarm(&device.limits());
                // A missing input or failed translation withholds the hair (one line); the body still draws.
                let bound = (|| -> Result<crate::map_hair::HairGpu> {
                    if let Some((p, shared)) = crate::fur_shared::take(owner, &self.set) { // Shared hair created off the frame thread
                        return crate::map_hair::HairGpu::bind_shared(owner, &p, &shared, &self.set.hair, self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?, &crate::spot_shadow::lights(pipeline), &b);
                    }
                    let shaders = self.set.shaders.as_ref().ok_or_else(|| bad("unresolved input: installed hair shader containers"))?;
                    let programs = match self.prewarmed_hair.take() {
                        Some(p) => p?,
                        None => crate::map_hair::ActorHairPrograms::prepare(shaders, &device.limits())?,
                    };
                    let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
                    if crate::fur_shared::on() && crate::fur_shared::hair_cache_on() {
                        let t_shared = std::time::Instant::now();
                        let programs = std::sync::Arc::new(programs);
                        let shared = std::sync::Arc::new(crate::map_hair::HairShared::build(owner, root, &programs, crate::map_hair::HairMeshInputs::MaterialsOnly(&self.set.hair), &self.set.reflectance)?);
                        crate::fur_shared::insert_ready(owner, &self.set, (programs.clone(), shared.clone()), t_shared.elapsed().as_secs_f64() * 1e3);
                        return crate::map_hair::HairGpu::bind_shared(owner, &programs, &shared, &self.set.hair, views, &crate::spot_shadow::lights(pipeline), &b);
                    }
                    crate::map_hair::HairGpu::bind(owner, root, &programs, &self.set.hair, views, &self.set.reflectance, &crate::spot_shadow::lights(pipeline), &b) // Shared grid
                })();
                match bound {
                    Ok(h) => {
                        self.first_ms[4] = h0.elapsed().as_secs_f64() * 1e3;
                        println!("906 player hair (diablo): {}", h.receipt);
                        self.hair = Some(h);
                    }
                    Err(e) => {
                        println!("906 player hair WITHHELD ({e})");
                        self.hair_off = true;
                        if let Some(set) = std::sync::Arc::get_mut(&mut self.set) { set.hair.clear(); } // an unshared set as before
                    }
                }
            }
            if let Some(h) = self.hair.as_mut() {
                let pose = match shared_pose.take() {
                    Some(p) => p,
                    None => self.set.pose_matrices_key(&pk)?,
                };
                if actor_bank_inplace {
                    let source_bank = &self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?.source_bank;
                    h.stage_via(up, &b, source_bank, &pose.skin)?;
                } else {
                    let source_bank = self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?.source_bank.clone();
                    h.stage_via(up, &b, &source_bank, &pose.skin)?;
                }
                shared_pose = Some(pose);
            }
            self.hair_ms = h0.elapsed().as_secs_f64() * 1e3;
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorHairNs, h0);
        }
        #[cfg(feature = "map-shadow")]
        if let (Some(def), Some((owner, root))) = (self.set.warlock_effects.as_ref(), hair) {
            if self.warlock_textures.is_none() && crate::warlock_gpu::fresnel_enabled() {
                match crate::warlock_gpu::shared_textures(owner, root, def) {
                    Ok(tex) => self.warlock_textures = Some(tex),
                    Err(e) => {
                        if !self.warlock_rarm_withheld {
                            println!("warlock fresnel textures WITHHELD ({e})");
                            self.warlock_rarm_withheld = true;
                        }
                    }
                }
            }
        }
        #[cfg(feature = "map-shadow")]
        if let Some((owner, root)) = hair.filter(|_| self.skin_on()) {
            // skin_ms = the body skinning above plus this skin stage (bind frame included).
            let k0 = std::time::Instant::now();
            need(owner.device() == device, "skin owner device is the host device")?;
            if self.skin.is_none() {
                self.join_prewarm(&device.limits());
                // A missing input or failed translation withholds the skin (one line); the
                // Standard substitution keeps drawing these groups.
                let bound = (|| -> Result<crate::map_skin::SkinGpu> {
                    let shaders = self.set.shaders.as_ref().ok_or_else(|| bad("unresolved input: installed skin shader containers"))?;
                    let programs = match (self.kept_skin.take(), self.prewarmed_skin.take()) {
                        (Some(p), _) => p,
                        (None, Some(p)) => p?,
                        (None, None) => crate::map_skin::SkinPrograms::prepare(shaders, &device.limits())?,
                    };
                    let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
                    let warlock_prog = if let (Some(_), Some(_)) = (&self.set.warlock_effects, &self.warlock_textures) {
                        match crate::warlock_gpu::shared_fresnel_skin_program(owner, shaders) {
                            Ok(p) => Some(p),
                            Err(e) => {
                                println!("warlock fresnel skin program WITHHELD ({e}); using standard skin program");
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let bound = if let (Some(def), Some(wt), Some(wp)) = (&self.set.warlock_effects, &self.warlock_textures, &warlock_prog) {
                        crate::spot_shadow::bind_skin_with_warlock(
                            owner,
                            root,
                            &programs,
                            &self.set.skin,
                            views,
                            pipeline,
                            &b,
                            &self.donor_images,
                            Some((def, self.set.warlock_rarm_mask_channel, wt.as_ref(), wp.as_ref())),
                        )
                    } else {
                        crate::spot_shadow::bind_skin(owner, root, &programs, &self.set.skin, views, pipeline, &b, &self.donor_images)
                    };
                    if self.keep_skin || crate::fur_shared::hair_cache_on() {
                        self.kept_skin = Some(programs);
                    }
                    bound
                })();
                match bound {
                    Ok(s) => {
                        self.first_ms[5] = k0.elapsed().as_secs_f64() * 1e3;
                        let donor = self.donor.as_deref().unwrap_or("none");
                        let policy = if donor.starts_with(TERRAIN_DONOR) { " (HOST POLICY: terrain window donor)" } else { "" };
                        let covers: Vec<Value> = s.covers.iter().map(|(i, f)| json!({"body_mesh": i, "mesh": self.set.meshes.get(*i).map(|m| m.name.as_str()), "first": f})).collect();
                        println!("906 player skin (face): avatar {} donor {donor}{policy} covers {} {}", self.set.entity, json!(covers), s.receipt);
                        self.skin_skip = s.covers.clone();
                        self.skin = Some(s);
                    }
                    Err(e) => self.withhold_skin(&e.to_string()),
                }
            }
            if self.skin.is_some() {
                // A stage error withholds the skin (the body draws these groups again), never the frame.
                let staged = (|| -> Result<()> {
                    let pose = match shared_pose.take() {
                        Some(p) => p,
                        None => self.set.pose_matrices_key(&pk)?,
                    };
                    let warlock_state = self.warlock_state.as_ref();
                    let res = if actor_bank_inplace {
                        let source_bank = &self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?.source_bank;
                        self.skin.as_mut().ok_or_else(|| bad("bound skin"))?.stage_warlock_via(&mut *up, &b, source_bank, &pose.skin, warlock_state)
                    } else {
                        let source_bank = self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?.source_bank.clone();
                        self.skin.as_mut().ok_or_else(|| bad("bound skin"))?.stage_warlock_via(&mut *up, &b, &source_bank, &pose.skin, warlock_state)
                    };
                    shared_pose = Some(pose);
                    res
                })();
                if let Err(e) = staged {
                    self.withhold_skin(&format!("stage: {e}"));
                }
            }
            self.skin_ms += k0.elapsed().as_secs_f64() * 1e3;
            crate::frame_trace::add_since(crate::frame_trace::Slot::ActorFaceNs, k0);
        }
        #[cfg(feature = "map-shadow")]
        if let (Some(def), Some(wt), Some((owner, root))) = (
            self.set.warlock_effects.as_ref(),
            self.warlock_textures.as_ref(),
            hair.filter(|_| !self.warlock_rarm_withheld && self.warlock_arm_fresnel_active()),
        ) {
            let needs_bind = self.warlock_rarm.as_ref().is_none_or(|r| r.rebinds != self.rebinds);
            if needs_bind {
                self.warlock_rarm = None;
                let bound = (|| -> Result<WarlockRarmGpu> {
                    let g = self.gpu.as_ref().ok_or_else(|| bad("bound actor"))?;
                    let names = self.set.mesh_parts().ok_or_else(|| bad("no UnitPart residency of meshes"))?;
                    let views = self.views.as_ref().ok_or_else(|| bad("uploaded actor textures"))?;
                    let arm_pipe = crate::warlock_gpu::shared_fresnel_arm_pipeline(owner, root, pipeline)?;
                    let pose = self.set.pose_key(&pk)?;
                    let skin4 = g.is_skin4();
                    let gpu = if skin4 {
                        use wgpu::util::DeviceExt;
                        let geometry: Vec<_> = g.vbs.iter().zip(&pose.meshes).map(|((_, ib), mesh)| {
                            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("warlock rarm posed raw20"),
                                contents: &mesh.raw20,
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                            });
                            (vb, ib.clone())
                        }).collect();
                        ActorGpu::bind_views_with_warlock(
                            device, &arm_pipe, ring, &pose, g.source_bank.clone(), &b,
                            &self.donor_images, views, &arm_pipe.lights, None, &[], Some(&geometry), None,
                            Some((wt.as_ref(), 0x200)),
                        )?
                    } else {
                        ActorGpu::bind_views_with_warlock(
                            device, &arm_pipe, ring, &pose, g.source_bank.clone(), &b,
                            &self.donor_images, views, &arm_pipe.lights, None, &[], Some(&g.vbs), None,
                            Some((wt.as_ref(), 0x200)),
                        )?
                    };
                    let (rarm_draws, other_draws): (Vec<(usize, u32)>, Vec<(usize, u32)>) = gpu
                        .draws
                        .iter()
                        .map(|d| (d.mesh, d.first))
                        .partition(|(m, _)| names.get(*m).is_some_and(|n| *n == "rarm"));
                    Ok(WarlockRarmGpu { gpu, rebinds: self.rebinds, skin4, rarm_draws, other_draws, raw20: Vec::new() })
                })();
                match bound {
                    Ok(r) => self.warlock_rarm = Some(r),
                    Err(e) => {
                        println!("warlock rarm fresnel WITHHELD ({e})");
                        self.warlock_rarm_withheld = true;
                    }
                }
            }
            if let Some(r) = self.warlock_rarm.as_mut() {
                if r.skin4 {
                    self.set.skin_into_key(&pk, &mut r.raw20)?;
                    r.gpu.write_vertices_via(up, &r.raw20)?;
                }
                let mut r16 = [0u8; 1536];
                r16.copy_from_slice(&b[16 * 1536..17 * 1536]);
                let role = d2r_assets::warlock_effects::ModelRole::Arm {
                    mask_channel: self.set.warlock_rarm_mask_channel,
                };
                d2r_assets::warlock_effects::write_cb2_slice(&mut r16, Some(def), role, self.warlock_state.as_ref())
                    .map_err(bad)?;
                r.gpu.write_root16_slice_via(up, &r16)?;
            }
        } else {
            #[cfg(feature = "map-shadow")]
            if !crate::warlock_gpu::fresnel_enabled() {
                self.warlock_rarm = None;
            }
        }
        #[cfg(feature = "map-shadow")]
        if player_pose_share_on() {
            self.last_pose = shared_pose.map(|p| (pk.skin_key(), p));
            self.last_bank = Some(b);
        }
        #[cfg(not(feature = "map-shadow"))]
        {
            need(hair.is_none() || !self.hair_on(), "hair programs need map-shadow")?;
            if player_pose_share_on() {
                self.last_pose = worker_pose.map(|p| (pk.skin_key(), p));
                self.last_bank = Some(b);
            }
        }
        self.frames += 1;
        Ok(())
    }
    /// This frame's already-computed pose when `key` matches (`D2R_PLAYER_POSE_SHARE=0` -> `None`).
    pub fn cached_pose(&self, key: &PoseKey) -> Option<&d2r_animation::Pose> {
        if !player_pose_share_on() {
            return None;
        }
        let (k, pose) = self.last_pose.as_ref()?;
        (k == &key.skin_key()).then_some(pose)
    }
    /// This frame's already-staged player bank (`D2R_PLAYER_POSE_SHARE=0` -> `None`).
    pub fn cached_bank(&self) -> Option<&[u8]> {
        if !player_pose_share_on() {
            return None;
        }
        self.last_bank.as_deref()
    }
    pub fn staged_on_frame(&self) -> bool {
        self.staged.is_some()
    }

    /// Draw in the Standard props pass (after `stage` of the same frame): the body,
    /// then the hair prepass and opaque hair.
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        if bench_draw::enabled() {
            bench_draw::colour(self, |trace| self.record_plain(pass, trace));
        } else {
            self.record_plain(pass, &mut ());
        }
    }

    fn record_plain(&self, pass: &mut wgpu::RenderPass<'_>, trace: &mut impl bench_draw::Draws) {
        if let (Some(g), Some(off)) = (&self.gpu, self.staged) {
            #[cfg(feature = "map-shadow")]
            if let Some(rarm) = self
                .warlock_rarm
                .as_ref()
                .filter(|r| !r.rarm_draws.is_empty() && self.warlock_arm_fresnel_active())
            {
                let mut skip = self.skin_skip.clone();
                skip.extend(&rarm.rarm_draws);
                g.record_body(pass, off, off, &skip, "body", trace);
                if let Some(s) = &self.skin {
                    s.record_skin(pass, &[], trace);
                }
                if let Some(h) = &self.hair {
                    h.record_hair(pass, trace);
                }
                let mut rarm_skip = self.skin_skip.clone();
                rarm_skip.extend(&rarm.other_draws);
                rarm.gpu.record_body(pass, off, off, &rarm_skip, "warlock_rarm", trace);
                return;
            }
            g.record_body(pass, off, off, &self.skin_skip, "body", trace);
            #[cfg(feature = "map-shadow")]
            if let Some(s) = &self.skin {
                s.record_skin(pass, &[], trace);
            }
            #[cfg(feature = "map-shadow")]
            if let Some(h) = &self.hair {
                h.record_hair(pass, trace);
            }
        }
    }
    /// Slice-0 shadow draws of the player (inside the host's open slice-0 caster pass,
    /// after `stage` of the same frame). `restore` is re-bound afterwards. Returns draws.
    #[cfg(feature = "map-shadow")]
    pub fn record_shadow(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, clip: &crate::map_shadows::M4, restore: &wgpu::RenderPipeline) -> usize {
        match (&mut self.caster, self.staged) {
            (Some(c), Some(_)) => c.record(queue, pass, clip, restore),
            _ => 0,
        }
    }
    #[cfg(feature = "map-shadow")]
    pub fn fresh_secondary_frame(&mut self, device:&wgpu::Device, targets:&crate::map_shadows::ShadowTargets,
        frame:u64, focus:[f32;3], view:&crate::map_shadows::M4, projection:&crate::map_shadows::M4, enabled:bool,
    )->Result<Option<crate::map_actor_shadow::secondary_shadow::Frame>> {
        self.caster.as_mut().map(|c|c.fresh_secondary_frame(device,targets,frame,focus,view,projection,enabled)).transpose().map(Option::flatten)
    }
    #[cfg(feature = "map-shadow")]
    pub fn fresh_secondary_generation(&self) -> Option<u64> {
        self.caster.as_ref().and_then(|c| c.fresh_secondary_generation())
    }
    #[cfg(feature = "map-shadow")]
    pub fn fresh_secondary_resync_after_stage(&mut self, device:&wgpu::Device, targets:&crate::map_shadows::ShadowTargets,
        frame:u64, focus:[f32;3], view:&crate::map_shadows::M4, projection:&crate::map_shadows::M4, enabled:bool,
    )->Result<Option<crate::map_actor_shadow::secondary_shadow::Frame>> {
        self.caster.as_mut().map(|c|c.fresh_secondary_resync_after_stage(device,targets,frame,focus,view,projection,enabled)).transpose().map(Option::flatten)
    }
    #[cfg(feature = "map-shadow")]
    pub fn record_fresh_secondary(&mut self, queue:&wgpu::Queue, pass:&mut wgpu::RenderPass<'_>,
        frame:&crate::map_actor_shadow::secondary_shadow::Frame, restore:&wgpu::RenderPipeline,
    )->Result<usize> {
        need(self.staged.is_some(),"RF6 current actor staged")?;
        let recorded = self.caster.as_mut().ok_or_else(||bad("RF6 caster missing"))?.record_fresh_secondary(queue,pass,frame,restore);
        if bench_draw::enabled() {
            bench_draw::secondary(self, &frame.fit.view, &frame.fit.slice.clip, recorded.as_ref().ok().copied());
        }
        recorded
    }
    /// The bound player hair (staged this frame), for its weighted pass 0x2.
    #[cfg(feature = "map-shadow")]
    pub fn hair_mut(&mut self) -> Option<&mut crate::map_hair::HairGpu> {
        if self.staged.is_none() {
            return None;
        }
        self.hair.as_mut()
    }
    /// Hair facts: meshes/groups loaded, and once bound the per-frame null-global reads.
    pub fn hair_receipt(&self) -> Value {
        let meshes: Vec<Value> = self.set.hair.iter().map(|m| json!({"mesh": m.name, "groups": m.groups.len(), "palette": m.palette.len(), "raw28": m.raw_facts})).collect();
        #[cfg(feature = "map-shadow")]
        let bound = self.hair.as_ref().map(|h| json!({"null_reads_last_frame": h.last_reads}));
        #[cfg(not(feature = "map-shadow"))]
        let bound: Option<Value> = None;
        json!({"meshes": meshes, "filter": self.set.hair_filter, "reflectance": self.set.reflectance.iter().map(|(p, b, f)| json!({"path": p, "bytes": b.len(), "from": f})).collect::<Vec<_>>(), "bound": bound})
    }
    fn shadow_bound(&self) -> bool {
        #[cfg(feature = "map-shadow")]
        return self.caster.is_some();
        #[cfg(not(feature = "map-shadow"))]
        false
    }
    pub fn shadow_receipt(&self) -> Value {
        #[cfg(feature = "map-shadow")]
        let fresh_secondary = self.caster.as_ref().and_then(|c|c.fresh_secondary_inputs());
        #[cfg(not(feature = "map-shadow"))]
        let fresh_secondary: Option<Value> = None;
        #[cfg(feature = "map-shadow")]
        let last = self.caster.as_ref().map(|c| c.last.clone());
        #[cfg(not(feature = "map-shadow"))]
        let last: Option<Value> = None;
        json!({"meshes": self.set.casters.iter().map(|m| json!({"mesh": m.name, "groups": m.groups.len()})).collect::<Vec<_>>(), "hair_meshes": self.set.hair.len(), "withheld": self.set.caster_withheld, "last_frame": last,"fresh_secondary_current":fresh_secondary})
    }
    pub fn receipt(&self) -> Value {
        json!({"entity": self.set.entity, "variant": self.set.variant, "lod": self.set.lod, "drawn_meshes": self.set.mesh_count(),
            "clips": {"idle": self.idle, "run": self.run, "states": ["State_Neutral", if self.walks { "State_Walk" } else { "State_Run" }], "walk": self.walks}, "clip": self.clip(), "clip_t": self.clip_t, "action": self.action,
            "blend": {"on": self.blend_on, "fade": self.fade.as_ref().map(|f| json!({"from": f.clip, "elapsed": f.elapsed, "seconds": f.seconds})), "policy": "AUTHORED (user approval 2026-11-20 02:30, source weighting UNRESOLVED): clip-to-clip crossfade over the source crossfadeSeconds of the transition (action start, step change, action end; not idle<->run); per bone translation/scale lerp, rotation slerp; outgoing weight 1-3u^2+2u^3 (original controller ease factor, exitBlendType 0), incoming its complement; D2R_ACTOR_BLEND=0 off"},
            "at": self.at, "running": self.running, "yaw_rad": self.yaw, "model_forward": self.forward, "model_forward_foot_ball_check": self.forward_check,
            "spawn_facing": "path heading 0 (zeroed allocator default; player heading field not individually observed) -> angle pi/4 (original behaviour) -> world (0.7071, 0, 0.7071)",
            "rotation": "unit heading branch (doNotInheritRotation=false: stored override not applied)", "donor_window": self.donor, "withheld_groups": self.set.withheld,
            "frames": self.frames, "rebinds": self.rebinds, "no_donor_frames": self.no_donor_frames, "terrain_donor_frames": self.terrain_donor_frames, "skin_ms": self.skin_ms, "skin_worker": {"on": skin_worker_enabled(), "hits": self.skin_worker_hits, "frame_thread": self.skin_sync_frames}, "hair_ms": self.hair_ms, "hair": self.hair_receipt(), "caster_ms": self.caster_ms, "shadow": self.shadow_receipt(),
            "lighting": if self.light_reported { "Staged a player bank (mask 5, CB1 set 1, character adjustment CB2[18]/[19], donor CB2[20].y preserved, t44 unavailable)" } else { "No player bank staged for this actor yet" },
            "authored": ["clip looped at rate 1.0 = original rate function (path velocity/256/charstats Run) at base Run9 path velocity 2304 = the host run speed 28.125 HD/s (speed-rate-proof); the clip has no root motion; speed modifiers not modelled", "idle<->run switch without the installed Run_Start/Run_Stop/Run_Turn_180 states or blending (unresolved; actorblend blends only action transitions)", "instant facing to the move direction (turn rates unresolved); heading continuous, not quantized to the 64-direction table (host movement is continuous)"],
            "substitutions": SUBSTITUTIONS.iter().filter(|x| !(x.starts_with("no shadow caster") && self.shadow_bound())).collect::<Vec<_>>()})
    }
}

/// Horizontal model-space forward of an actor: mean of foot -> child bone vectors
/// (e.g. `L_Foot` -> `L_Ball`, nub/end helpers excluded) over 16 evenly spaced
/// poses of `clip` (the run clip: feet point along the travel direction).
pub fn model_forward(set: &ActorSet, clip: &str) -> Result<[f32; 3]> {
    let d = set.duration(clip)?;
    let mut f = [0f32; 3];
    let mut pairs = 0;
    for k in 0..16 {
        let pose = set.pose_matrices(clip, d * k as f32 / 16.)?;
        for (i, b) in set.skeleton.bones.iter().enumerate() {
            let l = b.name.to_ascii_lowercase();
            if b.parent < 0 || l.contains("nub") || l.contains("end") || !set.skeleton.bones[b.parent as usize].name.to_ascii_lowercase().contains("foot") {
                continue;
            }
            let (t, p) = (&pose.world[i], &pose.world[b.parent as usize]);
            let v = norm3([t[12] - p[12], 0., t[14] - p[14]]);
            f[0] += v[0];
            f[2] += v[2];
            pairs += 1;
        }
    }
    need(pairs > 0, "foot child bones for the model forward axis")?;
    let forward = norm3(f);
    need(forward[0].is_finite() && forward[0].abs() + forward[2].abs() > 0.5, "horizontal model forward")?;
    Ok(forward)
}

/// World direction of an original unit's local +Z for a path heading (
/// angle = pi/4 - heading * pi/32 about +Y, local +Z = (sin, 0, cos); matches the 16
/// retained heading15 controls). Heading 0 = the zeroed allocator default.
pub fn heading_direction(heading: f32) -> [f32; 3] {
    let a = std::f32::consts::FRAC_PI_4 - heading * (std::f32::consts::PI / 32.);
    [a.sin(), 0., a.cos()]
}
/// Original model forward under the heading branch: local +Z aligns with travel.
pub const MODEL_FORWARD: [f32; 3] = [0., 0., 1.];

/// Yaw for `actor_world` that turns the model forward (after the root rotation)
/// onto the horizontal direction `to`. Solved from two probes of `actor_world`, so
/// the rotation sense of the yaw quaternion is measured, not assumed.
pub fn facing_yaw(root_rotation: [f32; 4], forward: [f32; 3], to: [f32; 3]) -> Result<f32> {
    let heading = |yaw: f32| -> Result<f32> {
        let w = actor_world(root_rotation, yaw, [0.; 3])?;
        let d = dir(&w, forward);
        Ok(d[2].atan2(d[0]))
    };
    let (h0, h1) = (heading(0.)?, heading(std::f32::consts::FRAC_PI_2)?);
    let sense = (h1 - h0).sin();
    need(sense.abs() > 0.9, "yaw rotates the horizontal forward")?;
    Ok(sense.signum() * (to[2].atan2(to[0]) - h0))
}

/// Scale of a SNORM16 position exponent w: exp2(13 w / 32767).
fn exponent_scale(w: i16) -> f32 {
    (13. * (w as f32 / 32767.)).exp2()
}
/// One mesh-wide exponent: smallest SNORM16 w with exp2(13 w) >= max |xyz|.
fn position_exponent(max_abs: f32) -> i16 {
    let mut w = ((max_abs.max(1e-6).log2() / 13.) * 32767.).ceil().clamp(-32767., 32767.) as i16;
    // f32 rounding of log2/exp2 can leave exp2(13 w) one ulp below max |xyz|: step w up.
    while exponent_scale(w) < max_abs && w < 32767 {
        w += 1;
    }
    w
}


/// clientportal + drharro (Batch 16A / Batch 21) object group filter, shared by
/// [`ModelInstances::load_layers_with_worn_masks`] and the loadperf `load_one_with_blocks` (regress: one
/// filter, so a later fast path cannot bypass it). A group is refused from the opaque Standard object pass when it
/// binds a non-Standard pass technique (`GrungeMaterial`, `TerrainMaterial`, `WaterMaterial`, `GlassMaterial`),
/// binds `FoliageMaterial` / `TerrainMaskMaterial` while the model also has a drawable non-foliage group, or does
/// not list the Standard maps. `skip`: meshes the loader does not draw (cloth drivers, other render layers).
/// D2R_LAYER_GROUP_REFUSE=0 / D2R_ACTOR_WITHHOLD_GRUNGE=0 / D2R_ACTOR_WITHHOLD_FOLIAGE=0 restore former behaviour.
fn object_kept_groups<'a>(
    path: &str,
    model: &d2r_assets::model::Model,
    m: &'a d2r_assets::model::Mesh,
    skip: &dyn Fn(&d2r_assets::model::Mesh) -> bool,
    refused: &mut Vec<Value>,
) -> Vec<&'a d2r_assets::model::TopologyGroup> {
    let refuse_groups = std::env::var("D2R_LAYER_GROUP_REFUSE").map_or(true, |v| v != "0");
    let withhold_non_std = std::env::var("D2R_ACTOR_WITHHOLD_GRUNGE").map_or(true, |v| v != "0");
    let withhold_foliage = std::env::var("D2R_ACTOR_WITHHOLD_FOLIAGE").map_or(true, |v| v != "0");
    let has_non_foliage_group = model.meshes.iter().any(|m| {
        !skip(m)
            && m.groups.iter().any(|g| {
                !matches!(
                    g.technique.as_deref(),
                    Some("GrungeMaterial" | "TerrainMaterial" | "WaterMaterial" | "GlassMaterial" | "FoliageMaterial" | "TerrainMaskMaterial")
                ) && ACTOR_MAPS.iter().all(|(_, n)| g.texture_maps.contains_key(*n))
            })
    });
    m.groups.iter().filter(|g| {
        if let Some(tech) = g.technique.as_deref() {
            if withhold_non_std && matches!(tech, "GrungeMaterial" | "TerrainMaterial" | "WaterMaterial" | "GlassMaterial") {
                if tech == "GlassMaterial" && glass::glass_on() {
                    // Not a Standard draw; the glass pass reads the group (`glass::GlassReader`).
                    println!("map actor {path} {}: group at {} ({} indices) not a Standard draw: technique {tech} goes to the glass pass", m.name, g.first_index, g.index_count);
                } else {
                println!("map actor {path} {}: group at {} ({} indices) WITHHELD: technique {tech} is not StandardMaterial (no {tech} pass on object host; prevents flat opaque decal quads)", m.name, g.first_index, g.index_count);
                }
                refused.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "technique": tech, "maps": g.texture_maps}));
                return false;
            }
            if withhold_foliage && has_non_foliage_group && matches!(tech, "FoliageMaterial" | "TerrainMaskMaterial") {
                println!("map actor {path} {}: group at {} ({} indices) WITHHELD: technique {tech} requires cutout/mask pass (D2R_ACTOR_WITHHOLD_FOLIAGE=0 off)", m.name, g.first_index, g.index_count);
                refused.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "technique": tech, "maps": g.texture_maps}));
                return false;
            }
        }
        let missing: Vec<&str> = ACTOR_MAPS.iter().map(|(_, n)| *n).filter(|n| !g.texture_maps.contains_key(*n)).collect();
        if missing.is_empty() || !refuse_groups {
            return true;
        }
        println!("map actor {path} {}: group at {} ({} indices) WITHHELD: material lists {:?}, not the Standard maps (lacks {missing:?}); no pass here, the rest of the model draws", m.name, g.first_index, g.index_count, g.texture_maps);
        refused.push(json!({"mesh": m.name, "first": g.first_index, "count": g.index_count, "maps": g.texture_maps, "missing_standard_maps": missing}));
        false
    }).collect()
}

/// The raw20 rows (`Position` / `Normal` / `Tangent` / `TextureCoordinates0`) of an unposed object mesh, shared by
/// both object loaders. drharro (2026-12-06, missing-spring-well): static objects with terrain-blend or
/// vertex colour attributes (e.g. `fountain_5/model/torso_lod0.model`, Act I HP spring `objects.txt` 130) carry 24+
/// byte raw rows; the exact raw20 fields are taken by name/offset. Off: `D2R_ACTOR_EXTRA_VERTEX_FIELDS=0`.
fn object_raw20(path: &str, m: &d2r_assets::model::Mesh) -> Result<Vec<u8>> {
    let raw = &m.raw_vertices;
    let stride = if m.skinned { 28 } else { 20 };
    let extra_fields = std::env::var("D2R_ACTOR_EXTRA_VERTEX_FIELDS").map_or(true, |v| v != "0");
    need(if extra_fields { raw.stride() >= stride } else { raw.stride() == stride }, &format!("{path} {}: {stride}-byte raw rows (got {})", m.name, raw.stride()))?;
    let mut fields = vec![];
    for (name, kind, array, offset, size) in [("Position", 17, 4, 0, 8), ("Normal", 13, 4, 8, 4), ("Tangent", 13, 4, 12, 4), ("TextureCoordinates0", 21, 2, 16, 4)] {
        let f = raw.field(name)?;
        let offset_ok = m.skinned || extra_fields || f.offset == offset;
        need(f.original_kind == kind && f.array_len == array && f.byte_size == size && offset_ok && f.offset + size <= raw.stride(), &format!("{path} {}: raw20 field {name}", m.name))?;
        fields.push((f.offset as usize, size as usize));
    }
    let mut raw20 = Vec::with_capacity(m.vertices.len() * 20);
    for i in 0..m.vertices.len() {
        let row = raw.row(i as u32)?;
        for &(o, n) in &fields {
            raw20.extend_from_slice(&row[o..o + n]);
        }
    }
    Ok(raw20)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Heavy Paladin, as in the installed frontend hero fixtures. Hold geometry and clip
    // fixed so a mask already required by another material cannot satisfy this regression.
    fn frontend_armor_fixture() -> (ActorSet, std::collections::BTreeSet<String>) {
        use std::collections::BTreeSet;
        let game = d2r_assets::gamefiles::require();
        let mut source = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let path = "data/hd/character/player/paladin.json";
        let entity = source.read(path).unwrap();
        let parts = ["torso", "legs", "rarm", "larm", "special1", "special2"];
        let variants = parts.map(|part| (part.to_owned(), "hvy".to_owned())).into();
        let def = d2r_assets::actor::read_actor_definition_parts(entity.bytes(), &variants).unwrap();
        let mut load = |variant: &str| {
            ActorSet::load_selected(&mut source, path, entity.bytes(), variant, &def, &["hth_townneutral"], 0).unwrap()
        };
        let control = load("hvy");
        let mut expected: BTreeSet<String> = control.textures.metadata().iter().map(|t| t.path.clone()).collect();
        let original = expected.len();
        let mut masked = BTreeSet::new();
        let mut example = None;
        for (mesh, part) in control.meshes.iter().zip(control.mesh_parts().unwrap()) {
            for group in mesh.groups.iter() {
                match group.maps.get("MaskTexture") {
                    Some(mask) if parts.contains(&part) => {
                        println!("{part} {} @{} {mask}", mesh.name, group.first_index);
                        masked.insert(part);
                        expected.insert(mask.clone());
                        example = Some(group.maps.clone());
                    }
                    None => {},
                    _ => {}
                }
            }
        }
        for part in ["torso", "rarm", "larm"] {
            assert!(masked.contains(part), "missing installed masked {part} group");
        }
        // The heavy outfit can share one mask across every group. Check a
        // plain material and a broken optional reference on separate copies.
        let frontend = load("frontend");
        let mut maps = example.unwrap();
        let path = maps.remove("MaskTexture").unwrap();
        let mut unavailable = BTreeSet::new();
        let mut textures = Vec::new();
        assert!(!load_worn_mask(&mut source, &maps, &mut textures, &mut unavailable));
        assert!(textures.is_empty() && unavailable.is_empty());
        let absent = format!("{path}.missing");
        maps.insert("MaskTexture".into(), absent.clone());
        assert!(!load_worn_mask(&mut source, &maps, &mut textures, &mut unavailable));
        assert!(textures.is_empty() && unavailable.contains(&absent));
        maps.insert("MaskTexture".into(), path.clone());
        for _ in 0..2 {
            assert!(load_worn_mask(&mut source, &maps, &mut textures, &mut unavailable));
        }
        assert_eq!(textures.len(), 1);
        assert_eq!(textures[0].path(), path.as_str());
        assert!(expected.len() > original, "no independent armor mask in fixture");
        if !frontend_item_tint_enabled() {
            expected = control.textures.metadata().iter().map(|t| t.path.clone()).collect();
        }
        (frontend, expected)
    }

    #[test]
    #[ignore = "requires installed D2R assets (D2R_GAME_FILES)"]
    fn frontend_armor_masks_in_payload() {
        let (set, expected) = frontend_armor_fixture();
        let textures = set.textures.snapshot().unwrap();
        let mut actual = std::collections::BTreeSet::new();
        for (path, texture) in textures.iter() {
            assert!(actual.insert(path.clone()), "duplicate texture {path}");
            assert!(texture.mips.iter().any(|m| !m.bytes.is_empty()), "empty texture {path}");
        }
        assert_eq!(actual, expected);
    }

    #[test]
    #[ignore = "requires installed D2R assets and an arbitrated DX12 GPU"]
    fn frontend_armor_masks_in_uploaded_views() {
        use crate::map_terrain::pollster_block;
        let (set, expected) = frontend_armor_fixture();
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster_block(instance.request_adapter(&Default::default())).unwrap();
        println!("frontend armor adapter {}", adapter.get_info().name);
        let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::TEXTURE_COMPRESSION_BC,
            ..Default::default()
        })).unwrap();
        let views = payload_views(&device, &queue, "frontend armor", &set.textures).unwrap();
        queue.submit([]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        assert_eq!(views.iter().map(|(p, _)| p.clone()).collect::<std::collections::BTreeSet<_>>(), expected);
        assert_eq!(views.len(), expected.len());
    }

    #[test]
    fn frontend_armor_masks_exclude_unrelated_parts() {
        for part in ["torso", "legs", "rarm", "larm", "special1", "special2"] {
            assert!(loads_worn_mask("frontend", part, true));
            assert!(!loads_worn_mask("frontend", part, false));
            assert!(!loads_worn_mask("hvy", part, true));
        }
        for part in ["", "head", "rhand", "lhand"] {
            assert!(!loads_worn_mask("frontend", part, true));
            assert!(loads_worn_mask("others", part, false));
            assert!(loads_worn_mask("equip", part, false));
        }
    }

    /// `actor_source_bank_in_place` mutates root 0 identically to `actor_source_bank`.
    #[test]
    fn actor_source_bank_in_place_matches_allocating() {
        let mut s = 0x1204_cafeu64;
        let mut lcg = || -> f32 {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 40) as f32 / (1u64 << 24) as f32) * 2. - 1.
        };
        let donor: Vec<u8> = (0..BANK_BYTES / 4).flat_map(|_| lcg().to_le_bytes()).collect();
        let mut buf = donor.clone();
        for i in 0..32 {
            let a = lcg() * 3.14159;
            let k = 0.5 + lcg().abs() * 2.0;
            let m = if i % 3 == 0 { -k } else { k };
            let w: [f32; 16] = [
                a.cos() * m, 0., a.sin() * k, 0.,
                0., k, 0., 0.,
                -a.sin() * k, 0., a.cos() * k, 0.,
                100. * i as f32, lcg(), -50. * i as f32, 1.,
            ];
            let want = actor_source_bank(&donor, &w).unwrap();
            actor_source_bank_in_place(&mut buf, &w).unwrap();
            assert_eq!(buf, want, "in-place actor bank differed at iteration {i}");
        }
    }
    #[test]
    #[ignore = "needs D2R_EXTRACTED, the original Sorceress asset tree"]
    fn live_handoff_moving_avatar_keeps_heading_speed_and_animation() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut source = d2r_assets::source::ExtractedFolder::new(root).unwrap();
        let mut actor = PlayerActor::sorceress(&mut source).unwrap();
        actor.set_player([3040., 0., 282.], true, 1. / 60.);
        actor.set_player([3040.5, 0., 282.], true, 1. / 60.);
        let (heading, velocity, time) = (actor.yaw(), actor.run_velocity(), actor.clip_t);
        actor.translate_root_xz([-5760., 5760.]);
        assert_eq!(actor.at(), [-2719.5, 0., 6042.]);
        assert_eq!((actor.yaw(), actor.run_velocity(), actor.clip_t), (heading, velocity, time));
        actor.set_player([-2719., 0., 6042.], true, 1. / 60.);
        assert_eq!((actor.yaw(), actor.run_velocity()), (heading, velocity));
    }

    /// move CPU: a stretched step plays its clip ONCE over the step length (monotonic clip time, never wrapping,
    /// the last pose at the step end) and reports no loop; the same length as `Seconds` loops (the former Leap air).
    #[test]
    #[ignore = "needs D2R_EXTRACTED, the original Sorceress asset tree"]
    fn stretched_step_plays_once_over_its_length() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut source = d2r_assets::source::ExtractedFolder::new(root).unwrap();
        let mut p = PlayerActor::sorceress(&mut source).unwrap();
        let (a, b) = (p.idle.clone(), p.run.clone());
        let d = p.set.duration(&b).unwrap();
        let len = 3.25 * d;
        let st = |clip: &str, length| ActionStep { clip: clip.to_string(), length, state: None };
        let da = p.set.duration(&a).unwrap();
        let total = p.define_sequence("s1204", &[st(&a, StepLength::Plays(1)), st(&b, StepLength::Stretched(len)), st(&a, StepLength::Plays(1))]).unwrap();
        assert!((total - (2. * da + len)).abs() < 1e-5);
        let mut prev = -1f32;
        for i in 0..=100 {
            let t = da + len * i as f32 / 100. - if i == 100 { 1e-4 } else { 0. };
            let (clip, ct) = p.action_clip_at("s1204", t).unwrap();
            assert_eq!(clip, b);
            assert!(ct >= prev - 1e-6 && ct < d, "step time {t}: clip time {ct} after {prev}");
            prev = ct;
        }
        assert!(prev > d * 0.98, "the step ends on the clip's last pose ({prev} of {d})");
        let (_, mid) = p.action_clip_at("s1204", da + len / 2.).unwrap();
        assert!((mid - d / 2.).abs() < 1e-4);
        assert!(!p.step_loops("s1204", 1, len, d));
        p.define_sequence("l1204", &[st(&a, StepLength::Plays(1)), st(&b, StepLength::Seconds(len)), st(&a, StepLength::Plays(1))]).unwrap();
        assert!(p.step_loops("l1204", 1, len, d));
        let (_, wrapped) = p.action_clip_at("l1204", da + 1.5 * d).unwrap();
        assert!((wrapped - d / 2.).abs() < 1e-4);
    }

    /// A posed |xyz| one ulp above an exponent's scale: the log2/ceil estimate alone can land
    /// one step short (the 906 "position exponent covers the posed mesh" crash); the stepped
    /// exponent always covers it and stays minimal.
    /// CPU: the per-frame `skin_into` (threads, reused buffers) gives the same raw20
    /// bytes as `skin` for the installed Sorceress at several times of idle and run.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn skin_into_equals_skin() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let p = PlayerActor::sorceress(&mut src).unwrap();
        let mut out = vec![];
        let (mut a_ms, mut b_ms, mut c_ms, mut d_ms, mut n) = (0f64, 0f64, 0f64, 0f64, 0);
        for clip in [p.idle.clone(), p.run.clone()] {
            let d = p.set.duration(&clip).unwrap();
            for i in 0..16 {
                let t = (d * i as f32 / 16.).min((d - 1e-4).max(0.));
                let t0 = std::time::Instant::now();
                let (raw, _) = p.set.skin(&clip, t).unwrap();
                a_ms += t0.elapsed().as_secs_f64() * 1e3;
                let t0 = std::time::Instant::now();
                p.set.skin_into_with(&clip, t, &mut out, 4).unwrap();
                b_ms += t0.elapsed().as_secs_f64() * 1e3;
                let t0 = std::time::Instant::now();
                let mut one = vec![];
                p.set.skin_into_with(&clip, t, &mut one, 1).unwrap();
                c_ms += t0.elapsed().as_secs_f64() * 1e3;
                let t0 = std::time::Instant::now();
                p.set.pose_matrices(&clip, t).unwrap();
                d_ms += t0.elapsed().as_secs_f64() * 1e3;
                assert!(raw == one);
                n += 1;
                assert!(raw == out, "{clip} t {t}: skin_into differs from skin");
            }
        }
        println!("skin {:.2} ms, skin_into {:.2} ms, one thread {:.2} ms, pose_matrices {:.2} ms per frame ({n} poses, {} meshes; skin_into here with 4 threads)", a_ms / n as f64, b_ms / n as f64, c_ms / n as f64, d_ms / n as f64, out.len());
    }
    /// The skin worker returns the same bytes as `skin` (idle and run, 16 times each),
    /// and a fixed-step `set_player` makes the one-frame-ahead key exact.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn skin_worker_equals_skin() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let mut p = PlayerActor::from_entity(&mut src, SORCERESS_ENTITY, &["hth_cast"]).unwrap();
        let mut w = SkinWorker::spawn(&p.set).unwrap();
        let mut buf = vec![];
        let (mut n, mut wait_ms) = (0, 0f64);
        for clip in [p.idle.clone(), p.run.clone()] {
            let d = p.set.duration(&clip).unwrap();
            for i in 0..16 {
                let t = (d * i as f32 / 16.).min((d - 1e-4).max(0.));
                let key = (clip.clone(), t.to_bits(), None, None, None, None);
                assert!(w.kick(key.clone(), std::mem::take(&mut buf)).is_ok());
                assert!(w.kick(key.clone(), vec![]).is_err(), "one job in flight");
                let (raw, _) = p.set.skin(&clip, t).unwrap();
                let t0 = std::time::Instant::now();
                let (k, r) = w.take(true).unwrap();
                wait_ms += t0.elapsed().as_secs_f64() * 1e3;
                let (b, pose) = r.unwrap();
                buf = b;
                assert_eq!(k, key);
                assert!(raw == buf, "{clip} t {t}: worker differs from skin");
                let ref_pose = p.set.pose_matrices_key(&PoseKey::from_skin_key(&key)).unwrap();
                assert_eq!(pose.skin, ref_pose.skin, "{clip} t {t}: worker pose differs");
                n += 1;
            }
        }
        // A blended key gives the same bytes as the frame-thread blended skin.
        for wo in [1f32, 0.5, 0.125] {
            let pk = PoseKey { clip: p.run.clone(), t: 0.3, from: Some((p.idle.clone(), 1.1, wo)), run_cast_layer: None, equipment_layer: None, xr: None };
            assert!(w.kick(pk.skin_key(), std::mem::take(&mut buf)).is_ok());
            let mut raw = vec![];
            let ref_pose = p.set.skin_into_key_with_pose(&pk, &mut raw).unwrap();
            let (k, r) = w.take(true).unwrap();
            let (b, pose) = r.unwrap();
            buf = b;
            assert_eq!(pose.skin, ref_pose.skin, "blended key w_out {wo}: worker pose differs");
            assert_eq!(k, pk.skin_key());
            assert!(raw == buf, "blended key w_out {wo}: worker differs");
        }
        assert!(w.take(true).is_none(), "nothing in flight");
        drop(w);
        // Fixed step: the predicted key of frame N equals the key set_player gives frame N+1.
        let (mut hits, mut steps) = (0, 0);
        // Also through a cast and its crossfades (start and end).
        let mut fades = 0;
        for (running, frames, cast) in [(false, 40, false), (true, 90, false), (false, 30, true), (false, 90, false)] {
            if cast {
                p.play_action("hth_cast").unwrap();
            }
            for _ in 0..frames {
                p.set_player([0.; 3], running, 1. / 60.);
                let predicted = p.predicted_skin_key().unwrap();
                p.set_player([0.; 3], running, 1. / 60.);
                let actual = p.pose_key_now().unwrap();
                fades += actual.from.is_some() as usize;
                steps += 1;
                if predicted.skin_key() == actual.skin_key() {
                    hits += 1;
                }
            }
        }
        println!("frames drawn with a crossfade: {fades}");
        assert!(!actor_blend_enabled() || fades > 0, "the cast crossfades");
        println!("worker equals skin on {n} poses (worker result {:.2} ms after skin); fixed-step prediction exact on {hits}/{steps} steps", wait_ms / n as f64);
        assert_eq!(hits, steps);
    }
    /// The cast -> idle hand-over for every cast clip of both avatars, stepped at 60 Hz
    /// through `set_player`. At the switch frame the idle clip runs at phase = overshoot (< one
    /// step), the C++ baseline rule. Per clip it prints the largest bone world-position jump from
    /// the held last cast pose to the first idle frame. It also prints that jump for the host
    /// before the fix (idle phase = neutral clock kept running through the cast) and the largest
    /// jump between two idle frames.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn cast_to_idle_hand_over() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let dt = 1. / 60.;
        let jump = |a: &d2r_animation::Pose, b: &d2r_animation::Pose| -> f32 {
            a.world.iter().zip(&b.world).map(|(x, y)| ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()).fold(0., f32::max)
        };
        // The cast clips of the avatar skill lists (Avatars and casts, Cast clip rule).
        for (name, entity, clips) in [("Sorceress", SORCERESS_ENTITY, vec!["hth_cast"]), ("Diablo", DIABLO_ENTITY, vec!["skill1", "skill2", "skill3", "cast_start", "runstart"])] {
            let mut actor = PlayerActor::from_entity(&mut src, entity, &clips).unwrap();
            let p = &mut actor;
            let idle = p.idle.clone();
            let di = p.set.duration(&idle).unwrap();
            let mut idle_step = 0f32;
            let mut t = 0.;
            while t + dt < di {
                idle_step = idle_step.max(jump(&p.set.pose_matrices(&idle, t).unwrap(), &p.set.pose_matrices(&idle, t + dt).unwrap()));
                t += dt;
            }
            for clip in clips.iter().map(|c| c.to_string()) {
                // Idle for 37 frames, then the cast, stepped until the frame after it ends.
                p.place([0.; 3], p.yaw());
                for _ in 0..37 {
                    p.set_player([0.; 3], false, dt);
                }
                let phase_at_cast = p.clip_t;
                let dc = p.play_action(&clip).unwrap();
                let mut frames = 0;
                let mut last = None;
                while p.action.is_some() {
                    last = Some(p.skin_key_at(p.action.as_ref(), p.clip_t).unwrap());
                    p.set_player([0.; 3], false, dt);
                    frames += 1;
                }
                let (lc, lt) = last.unwrap();
                let (nc, nt) = p.skin_key_at(None, p.clip_t).unwrap();
                assert_eq!(nc, idle);
                assert!(nt >= 0. && nt < dt + 1e-6, "{clip}: idle starts at phase {nt}, not within one step of 0");
                let held = p.set.pose_matrices(&lc, lt).unwrap();
                let end = p.set.pose_matrices(&lc, (dc - 1e-4).max(0.)).unwrap();
                let fixed = jump(&end, &p.set.pose_matrices(&idle, nt).unwrap());
                let fixed_frame = jump(&held, &p.set.pose_matrices(&idle, nt).unwrap());
                let before = (phase_at_cast + frames as f32 * dt).rem_euclid(di);
                let old = jump(&held, &p.set.pose_matrices(&idle, before).unwrap());
                println!("{} {clip}: duration {dc:.4} s ({frames} frames); end pose -> idle phase 0 jump {fixed:.3}; last cast frame -> first idle frame {fixed_frame:.3} (idle phase {nt:.4}); before the fix (idle phase {before:.3}) {old:.3}; largest idle step {idle_step:.3} HD", name);
            }
        }
    }
    /// The AUTHORED weight curve and per-bone blend at their ends and midpoint.
    #[test]
    fn blend_weight_and_transform() {
        assert_eq!(fade_weight(0.), 1.);
        assert_eq!(fade_weight(1.), 0.);
        assert!((fade_weight(0.5) - 0.5).abs() < 1e-6);
        assert_eq!(fade_weight(-1.), 1.);
        assert_eq!(fade_weight(2.), 0.);
        let id = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let a = d2r_animation::Transform { flags: 3, translation: [0., 0., 0.], rotation: [0., 0., 0., 1.], scale: id };
        let b = d2r_animation::Transform { flags: 7, translation: [2., 4., -6.], rotation: [0., h, 0., h], scale: [3., 0., 0., 0., 1., 0., 0., 0., 1.] };
        let m = blend_transform(&a, &b, 0.5);
        assert_eq!(m.translation, [1., 2., -3.]);
        assert_eq!(m.scale[0], 2.);
        assert_eq!(m.flags, 7);
        let e = (std::f32::consts::PI / 8.).sin_cos();
        assert!((m.rotation[1] - e.0).abs() < 1e-6 && (m.rotation[3] - e.1).abs() < 1e-6, "45 deg about Y: {:?}", m.rotation);
        let z = blend_transform(&a, &b, 0.);
        assert_eq!((z.translation, z.rotation), (a.translation, a.rotation));
        let o = blend_transform(&a, &b, 1.);
        assert!(o.translation == b.translation && (0..4).all(|i| (o.rotation[i] - b.rotation[i]).abs() < 1e-6));
        // The shorter arc: -q is the same rotation.
        let nb = d2r_animation::Transform { rotation: [0., -h, 0., -h], ..b.clone() };
        let n = blend_transform(&a, &nb, 0.5);
        assert!((n.rotation[1] - e.0).abs() < 1e-6 && (n.rotation[3] - e.1).abs() < 1e-6, "{:?}", n.rotation);
    }
    /// State graph lookups on a fixture shaped like the installed Diablo graph.
    #[test]
    fn state_graph_crossfades_and_resolve() {
        let g = StateGraph::parse(&json!({"states": [
            {"name": "State_Neutral", "_name": "Neutral", "stateId": 1, "skillIndex": -1, "animationBindings": {"hth": ["neutral"]}},
            {"name": "State_Cast", "_name": "Cast", "stateId": 7, "skillIndex": -1, "animationBindings": {"hth": ["cast_start"]}},
            {"name": "State_Skill1", "_name": "Skill1", "stateId": 8, "skillIndex": -1, "animationBindings": {"hth": ["skill1"]}},
            {"name": "State_Run", "_name": "Run", "stateId": 14, "skillIndex": -1, "animationBindings": {"hth": ["run"]}},
            {"name": "AnimationState001", "_name": "DiabloFire_Skill1", "stateId": 16, "skillIndex": 195, "animationBindings": {"hth": ["skill1"]}},
            {"name": "AnimationState007", "_name": "DiabloRun_Seq_Run", "stateId": 22, "skillIndex": 198, "animationBindings": {"hth": ["run"]}}
        ], "transitions": [
            {"from": 1, "settings": [{"to": 7, "crossfadeSeconds": 0.1}, {"to": 8, "crossfadeSeconds": 0.05}, {"to": 16, "crossfadeSeconds": 0.2}]},
            {"from": 16, "settings": [{"to": 1, "crossfadeSeconds": 0.2}]}
        ]}));
        assert_eq!((g.idle, g.run), (Some(1), Some(14)));
        assert_eq!(g.resolve(Some("DiabloFire_Skill1"), "skill1"), Some(16));
        assert_eq!(g.resolve(Some("State_Cast"), "cast_start"), Some(7));
        assert_eq!(g.resolve(None, "skill1"), Some(8), "the generic state of a shared clip");
        assert_eq!(g.resolve(None, "cast_start"), Some(7));
        assert_eq!(g.resolve(Some("DiabloRun_Seq_Run"), "run"), Some(22));
        assert_eq!(g.resolve(None, "nothing"), None);
        assert_eq!(g.crossfade(1, 7), Some(0.1));
        assert_eq!(g.crossfade(16, 1), Some(0.2));
        assert_eq!(g.crossfade(7, 1), None);
        // A missing pair of two known states fades 0.2 s (original default); an unknown state cuts.
        assert_eq!(g.crossfade_or_default(7, 1), Some(MISSING_PAIR_FADE));
        assert_eq!(g.crossfade_or_default(1, 8), Some(0.05), "a table item wins");
        assert_eq!(g.crossfade_or_default(7, 99), None);
        assert_eq!(g.crossfade_or_default(7, 7), None);
        assert_eq!(g.missing_pairs(&[1, 7, 16]), vec![(7, 1), (7, 16), (16, 7)]);
    }

    /// Which pairs of the installed Sorceress (and Diablo) body state machine are missing (they
    /// fade 0.2 s now instead of cutting), among the states her avatar plays: Neutral, Run and every state with a clip.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn sorceress_missing_fade_pairs() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        for (avatar, entity) in [("Sorceress", SORCERESS_ENTITY), ("Diablo", DIABLO_ENTITY)] {
            let p = PlayerActor::from_entity(&mut src, entity, &[]).unwrap();
            let g = &p.graph;
            let ids: Vec<i64> = g.states.iter().filter(|s| s.3.is_some()).map(|s| s.0).collect();
            let (idle, run) = (g.idle.unwrap(), g.run.unwrap());
            let missing = g.missing_pairs(&ids);
            let with_idle: Vec<String> = missing.iter().filter(|(a, b)| [idle, run].contains(a) || [idle, run].contains(b)).map(|(a, b)| format!("{} -> {}", g.name(*a), g.name(*b))).collect();
            println!("{avatar}: {} states, {} with a clip, {} table items, {} missing pairs; missing with Neutral/Run ({}): {}", g.states.len(), ids.len(), g.crossfades.len(), missing.len(), with_idle.len(), with_idle.join(", "));
            for (a, b) in &missing {
                println!("{avatar} missing {} ({a}) -> {} ({b})", g.name(*a), g.name(*b));
            }
            assert!(missing.iter().all(|(a, b)| g.crossfade_or_default(*a, *b) == Some(MISSING_PAIR_FADE)));
        }
    }
    /// The installed Diablo `cast` clip is in the state machine's animation list
    /// but bound by no state. Probe only: its duration, its first/last pose against neutral phase 0,
    /// and its frame closest to the last cast_loop pose (the DiabLight end).
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn diablo_unbound_cast_clip_probe() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let p = PlayerActor::from_entity(&mut src, DIABLO_ENTITY, &["cast", "cast_loop", "cast_start"]).unwrap();
        let jump = |a: &d2r_animation::Pose, b: &d2r_animation::Pose| -> f32 {
            a.world.iter().zip(&b.world).map(|(x, y)| ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()).fold(0., f32::max)
        };
        let dc = p.set.duration("cast").unwrap();
        let n0 = p.set.pose_matrices(&p.idle, 0.).unwrap();
        let loop_end = p.set.pose_matrices("cast_loop", p.set.duration("cast_loop").unwrap() - 1e-4).unwrap();
        let start_end = p.set.pose_matrices("cast_start", p.set.duration("cast_start").unwrap() - 1e-4).unwrap();
        let mut rows = Vec::new();
        let mut t = 0f32;
        while t < dc {
            let q = p.set.pose_matrices("cast", t).unwrap();
            rows.push((t, jump(&q, &n0), jump(&q, &loop_end), jump(&q, &start_end)));
            t += 1. / 30.;
        }
        let best = rows.iter().cloned().fold((0., f32::MAX, f32::MAX, 0.), |m, r| if r.2 < m.2 { r } else { m });
        println!("diablo cast clip: {dc:.4} s; first pose -> neutral 0 {:.3}, last pose -> neutral 0 {:.3}; closest to the cast_loop end at t {:.3} ({:.3} HD)", rows[0].1, jump(&p.set.pose_matrices("cast", dc - 1e-4).unwrap(), &n0), best.0, best.2);
        for (t, n, l, s) in &rows {
            println!("  cast t {t:.3}: to neutral 0 {n:.3}, to cast_loop end {l:.3}, to cast_start end {s:.3}");
        }
    }
    /// Every GR2 member of the animations in an entity's
    /// combined.animations (text tracks, vector tracks, extended data, periodic loop), to list
    /// every timed marker on a clip. `D2R_GR2_BUNDLES` = `;`-separated bundle paths (default
    /// Diablo), `D2R_GR2_CLIPS` = `,`-separated clip names (default all).
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn castev_gr2_marker_dump() {
        use d2r_assets::gr2::{Node, Reader};
        fn dump(r: &mut Reader, n: Node, depth: usize, out: &mut Vec<String>) {
            let Ok(ms) = r.members(n.clone()) else { return };
            for m in ms {
                let pad = "  ".repeat(depth);
                let Ok(f) = r.find(n.clone(), &m.name) else { continue };
                match m.kind {
                    8 => out.push(format!("{pad}{} = {:?}", m.name, r.string(f).unwrap_or_default())),
                    10..=21 => {
                        let k = m.array.max(1).min(8);
                        let v: Vec<String> = (0..k).filter_map(|i| r.number(f.clone(), i).ok()).map(|x| format!("{x}")).collect();
                        out.push(format!("{pad}{} (kind {} x{}) = [{}]", m.name, m.kind, m.array.max(1), v.join(", ")));
                    }
                    1 | 2 | 5 => {
                        out.push(format!("{pad}{} {{kind {}}}", m.name, m.kind));
                        if depth < 6 {
                            if let Ok(o) = r.object(f) {
                                if o.data.valid() {
                                    dump(r, o, depth + 1, out);
                                }
                            }
                        }
                    }
                    3 | 4 | 7 => {
                        let a = r.array(f).unwrap_or_default();
                        out.push(format!("{pad}{} [{} items, kind {}]", m.name, a.len(), m.kind));
                        let deep = !matches!(m.name.as_str(), "TransformTracks" | "TransformLODErrors" | "Knots" | "Controls" | "KnotsControls");
                        if deep && depth < 6 {
                            for (i, e) in a.into_iter().enumerate().take(64) {
                                out.push(format!("{pad}  [{i}]"));
                                dump(r, e, depth + 2, out);
                            }
                        }
                    }
                    _ => out.push(format!("{pad}{} (kind {})", m.name, m.kind)),
                }
            }
        }
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let bundles = std::env::var("D2R_GR2_BUNDLES").unwrap_or_else(|_| "data/hd/character/enemy/diablo/animation/combined.animations".into());
        let clips: Vec<String> = std::env::var("D2R_GR2_CLIPS").map(|v| v.split(',').map(str::to_string).collect()).unwrap_or_default();
        for path in bundles.split(';') {
            let bytes = d2r_assets::source::AssetSource::read(&mut src, path).unwrap();
            let mut r = Reader::new(bytes.bytes()).unwrap();
            let root = r.root();
            let f = r.find(root.clone(), "Animations").unwrap();
            for a in r.array(f).unwrap() {
                let nf = r.find(a.clone(), "Name").unwrap();
                let name = r.string(nf).unwrap();
                if !clips.is_empty() && !clips.contains(&name) {
                    continue;
                }
                let mut out = Vec::new();
                dump(&mut r, a, 1, &mut out);
                println!("== {path} :: {name}");
                for l in out {
                    println!("{l}");
                }
            }
        }
    }
    /// Per-25 Hz-frame world positions of chosen bones on any
    /// entity's clip, to find a wind-up extreme (CPU test). `D2R_POSE_ENTITY` (unit json),
    /// `D2R_POSE_CLIP`, `D2R_POSE_BONES` (`,`-separated lowercase substrings). Prints each bone's
    /// x/y/z and its distance from the clip-start position.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn castev_pose_probe_any() {
        let entity = std::env::var("D2R_POSE_ENTITY").unwrap_or_else(|_| "data/hd/character/enemy/hydra1.json".into());
        let clip = std::env::var("D2R_POSE_CLIP").unwrap_or_else(|_| "attack1".into());
        let want: Vec<String> = std::env::var("D2R_POSE_BONES").unwrap_or_else(|_| "head,jaw,neck".into()).split(',').map(str::to_string).collect();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let set = ActorSet::load(&mut src, &entity, "lit", &[clip.as_str()], 0).unwrap();
        let names = set.bone_names();
        println!("{entity} bones {}: {}", names.len(), names.join(" "));
        let bones: Vec<(String, usize)> = names.iter().enumerate().filter(|(_, n)| { let l = n.to_lowercase(); want.iter().any(|w| l.contains(w.as_str())) }).map(|(i, n)| (n.to_string(), i)).collect();
        let d = set.duration(&clip).unwrap();
        println!("{clip} duration {d:.4} s = {:.2} frames at 25 Hz", d * 25.);
        let start = set.pose_matrices(&clip, 0.).unwrap();
        let mut f = 0u32;
        loop {
            let t = f as f32 / 25.;
            if t > d + 1e-4 {
                break;
            }
            let q = set.pose_matrices(&clip, t.min(d - 1e-4)).unwrap();
            let cols: Vec<String> = bones
                .iter()
                .map(|(n, i)| {
                    let (a, b) = (&q.world[*i], &start.world[*i]);
                    let dist = ((a[12] - b[12]).powi(2) + (a[13] - b[13]).powi(2) + (a[14] - b[14]).powi(2)).sqrt();
                    format!("{n}=({:.2},{:.2},{:.2}|{dist:.2})", a[12], a[13], a[14])
                })
                .collect();
            println!("f25 {f:2} t {t:.3} {}", cols.join(" "));
            f += 1;
        }
    }
    /// The DiabLight end (cast_loop -> neutral) paths, 60 Hz, largest bone
    /// world-position step per drawn frame (HD), plus each Diablo clip's own largest step.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn diablo_light_end_paths_probe() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let names = ["cast", "cast_loop", "cast_start", "skill1", "skill2", "skill3", "runstart", "runattack1"];
        let p = PlayerActor::from_entity(&mut src, DIABLO_ENTITY, &names).unwrap();
        let dt = 1f32 / 60.;
        let jump = |a: &d2r_animation::Pose, b: &d2r_animation::Pose| -> f32 {
            a.world.iter().zip(&b.world).map(|(x, y)| ((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt()).fold(0., f32::max)
        };
        let own = |clip: &str| -> f32 {
            let d = p.set.duration(clip).unwrap();
            let mut prev = p.set.pose_matrices(clip, 0.).unwrap();
            let (mut m, mut t) = (0f32, dt);
            while t < d {
                let now = p.set.pose_matrices(clip, t).unwrap();
                m = m.max(jump(&prev, &now));
                prev = now;
                t += dt;
            }
            m
        };
        for c in names.iter().chain([&p.idle.as_str(), &p.run.as_str()]) {
            println!("own largest 60 Hz step {c}: {:.3} HD ({:.3} s)", own(c), p.set.duration(c).unwrap());
        }
        let dl = p.set.duration("cast_loop").unwrap();
        let dc = p.set.duration("cast").unwrap();
        let di = p.set.duration(&p.idle).unwrap();
        let loop_end = p.set.pose_matrices("cast_loop", dl - 1e-4).unwrap();
        // closest `cast` frame to the cast_loop end at 1/240 s
        let (mut best, mut bt) = (f32::MAX, 0f32);
        let mut t = 0f32;
        while t < dc {
            let j = jump(&p.set.pose_matrices("cast", t).unwrap(), &loop_end);
            if j < best {
                (best, bt) = (j, t);
            }
            t += 1. / 240.;
        }
        println!("closest cast frame to the cast_loop end: t {bt:.4} ({best:.3} HD); tail {:.4} s", dc - bt);
        let curves: [(&str, fn(f32) -> f32); 2] = [("smoothstep", fade_weight), ("linear", |u: f32| 1. - u.clamp(0., 1.))];
        for (cname, w) in curves {
            for (path, oc, ot0, loops) in [("A cast_loop continues", "cast_loop", 0f32, true), ("B cast tail", "cast", bt, false)] {
                for secs in [0.2f32, 0.4] {
                    let od = p.set.duration(oc).unwrap();
                    let mut prev = loop_end.clone();
                    let mut m = 0f32;
                    let mut k = 0;
                    loop {
                        let el = k as f32 * dt;
                        if el > secs + 3. * dt {
                            break;
                        }
                        let ot = if loops { (ot0 + el).rem_euclid(od) } else { (ot0 + el).min(od - 1e-4) };
                        let it = el.rem_euclid(di);
                        let wo = w(el / secs);
                        let key = PoseKey { clip: p.idle.clone(), t: it, from: (wo > 0.).then(|| ("".to_string(), 0., 0.)).map(|_| (oc.to_string(), ot, wo)), run_cast_layer: None, equipment_layer: None, xr: None };
                        let now = p.set.pose_matrices_key(&key).unwrap();
                        m = m.max(jump(&prev, &now));
                        prev = now;
                        k += 1;
                    }
                    println!("end path {path}, {cname}, {secs} s: largest frame step {m:.3} HD");
                }
            }
            // C: cast tail played in full (cut in at its closest frame), then fade into idle 0.2 s
            let mut prev = loop_end.clone();
            let mut m = 0f32;
            let mut tt = bt;
            while tt < dc - 1e-4 {
                let now = p.set.pose_matrices("cast", tt).unwrap();
                m = m.max(jump(&prev, &now));
                prev = now;
                tt += dt;
            }
            let mut k = 0;
            while (k as f32) * dt < 0.2 + 3. * dt {
                let el = k as f32 * dt;
                let wo = w(el / 0.2);
                let key = PoseKey { clip: p.idle.clone(), t: el.rem_euclid(di), from: (wo > 0.).then(|| ("cast".to_string(), dc - 1e-4, wo)), run_cast_layer: None, equipment_layer: None, xr: None };
                let now = p.set.pose_matrices_key(&key).unwrap();
                m = m.max(jump(&prev, &now));
                prev = now;
                k += 1;
            }
            println!("end path C cast tail in full then 0.2 s fade, {cname}: largest frame step {m:.3} HD");
        }
    }
    /// The idle/run -> cast start cut per cast clip, the first-frame counterpart of
    /// `cast_to_idle_hand_over`. The host (scene.rs) steps the clocks with `set_player`, then
    /// casts, then draws: the frame before shows idle (or run) at phase p, the cast frame shows
    /// the cast clip at time 0. The cut depends on p, so p sweeps one whole idle (run) loop at
    /// 60 Hz. Per clip it prints min / median / max of the largest bone world-position jump (HD)
    /// and the phase of the max, against the largest idle step.
    #[test]
    #[ignore = "needs the installed game: D2R_EXTRACTED=<extracted tree> --include-ignored"]
    fn cast_start_cut() {
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").unwrap())).unwrap();
        let dt = 1. / 60.;
        let jump = |a: &d2r_animation::Pose, b: &d2r_animation::Pose| -> (f32, usize) {
            a.world.iter().zip(&b.world).enumerate().map(|(i, (x, y))| (((x[12] - y[12]).powi(2) + (x[13] - y[13]).powi(2) + (x[14] - y[14]).powi(2)).sqrt(), i)).fold((0., 0), |m, v| if v.0 > m.0 { v } else { m })
        };
        for (name, entity, clips) in [("Sorceress", SORCERESS_ENTITY, vec!["hth_cast"]), ("Diablo", DIABLO_ENTITY, vec!["skill1", "skill2", "skill3", "cast_start", "runstart"])] {
            let p = PlayerActor::from_entity(&mut src, entity, &clips).unwrap();
            for (from, label) in [(p.idle.clone(), "idle"), (p.run.clone(), "run")] {
                let d = p.set.duration(&from).unwrap();
                let poses: Vec<(f32, d2r_animation::Pose)> = (0..).map(|k| k as f32 * dt).take_while(|t| *t < d).map(|t| (t, p.set.pose_matrices(&from, t).unwrap())).collect();
                let step = poses.windows(2).map(|w| jump(&w[0].1, &w[1].1).0).fold(0., f32::max);
                for clip in &clips {
                    let c0 = p.set.pose_matrices(clip, 0.).unwrap();
                    let c1 = p.set.pose_matrices(clip, dt).unwrap();
                    let mut cuts: Vec<(f32, f32, usize)> = poses.iter().map(|(t, q)| { let (j, b) = jump(q, &c0); (j, *t, b) }).collect();
                    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let (lo, med, hi) = (cuts[0], cuts[cuts.len() / 2], cuts[cuts.len() - 1]);
                    println!("{name} {label} -> {clip}: start cut min {:.3} (phase {:.3}) median {:.3} max {:.3} (phase {:.3}, bone {}) over {} phases; {label} phase 0 -> {clip} t0 {:.3}; {clip} first step {:.3}; largest {label} step {step:.3} HD",
                        lo.0, lo.1, med.0, hi.0, hi.1, p.set.bone_names()[hi.2], cuts.len(), jump(&poses[0].1, &c0).0, jump(&c0, &c1).0);
                }
            }
        }
    }
    #[test]
    fn position_exponent_covers_one_ulp_above_a_scale() {
        let naive = |m: f32| ((m.max(1e-6).log2() / 13.) * 32767.).ceil().clamp(-32767., 32767.) as i16;
        let mut short = None;
        for w in -2000i16..=4000 {
            let m = f32::from_bits(exponent_scale(w).to_bits() + 1);
            if short.is_none() && exponent_scale(naive(m)) < m {
                short = Some((w, m));
            }
            let e = position_exponent(m);
            assert!(exponent_scale(e) >= m, "w {w}: exponent {e} short of {m}");
            assert!(exponent_scale(e - 1) < m, "w {w}: exponent {e} not minimal for {m}");
        }
        let (w, m) = short.expect("a pose value one ulp above a scale where the estimate falls short");
        println!("estimate short at w {w}, max |xyz| {m:e}");
        assert!(exponent_scale(position_exponent(m)) >= m);
    }
    /// Installed-data probe: `D2R_EXTRACTED=<.local/extracted> cargo test -- --ignored sorceress`.
    #[test]
    #[ignore]
    fn sorceress_player_actor_loads_original_states() {
        let root = std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED");
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(root)).unwrap();
        let probe = ActorSet::load(&mut src, SORCERESS_ENTITY, "lit", &["hth_neutral"], 0).unwrap();
        println!("bone names {:?}", probe.bone_names());
        println!("withheld {}", serde_json::to_string(&probe.withheld).unwrap());
        let p = PlayerActor::sorceress(&mut src).unwrap();
        let s = p.set();
        println!("bones {} meshes {} forward {:?} root {:?}", s.bone_names().len(), s.mesh_count(), p.forward, s.root_rotation);
        let toes: Vec<&str> = s.bone_names().into_iter().filter(|n| n.to_ascii_lowercase().contains("toe") || n.to_ascii_lowercase().contains("foot")).collect();
        println!("foot/toe bones {toes:?}");
        for c in [&p.idle, &p.run] {
            println!("clip {c} duration {}", s.duration(c).unwrap());
        }
        for (dx, dz) in [(1f32, 0f32), (0., 1.), (-1., 0.), (0., -1.)] {
            let y = facing_yaw(s.root_rotation, p.forward, [dx, 0., dz]).unwrap();
            let w = actor_world(s.root_rotation, y, [0.; 3]).unwrap();
            let d = dir(&w, p.forward);
            assert!((d[0] - dx).abs() < 1e-3 && (d[2] - dz).abs() < 1e-3, "facing {dx},{dz} -> {d:?}");
        }
        for c in [&p.idle, &p.run] {
            let d = s.duration(c).unwrap();
            for b in ["root", "translate", "anim", "cog", "pelvis"] {
                let i = s.bone_index(b).unwrap();
                let at: Vec<[f32; 3]> = [0., 0.25, 0.5, 0.75, 1.].iter().map(|k| { let w = s.pose_matrices(c, d * k).unwrap().world[i]; [w[12], w[13], w[14]] }).collect();
                println!("root motion {c} {b} {at:?}");
            }
        }
        // heading15 controls: heading -> world direction of local +Z.
        let r = std::f32::consts::FRAC_1_SQRT_2;
        for (h, e) in [(0f32, [r, 0., r]), (8., [0., 0., 1.]), (24., [-1., 0., 0.]), (40., [0., 0., -1.]), (56., [1., 0., 0.])] {
            let d = heading_direction(h);
            assert!((d[0] - e[0]).abs() < 1e-5 && (d[2] - e[2]).abs() < 1e-5, "heading {h} -> {d:?}");
        }
        assert!(!s.do_not_inherit_rotation && s.root_rotation == [0., 0., 0., 1.], "sorceress uses the heading branch");
        let w0 = actor_world(s.root_rotation, p.yaw, [0.; 3]).unwrap();
        let d0 = dir(&w0, p.forward);
        assert!((d0[0] - r).abs() < 1e-3 && (d0[2] - r).abs() < 1e-3, "spawn facing {d0:?}");
        println!("forward check (foot->ball) {:?} spawn facing {d0:?}", p.forward_check);
        let (raw, _) = s.skin(&p.run, s.duration(&p.run).unwrap() * 0.5).unwrap();
        assert_eq!(raw.len(), s.mesh_count());
        println!("{}", p.receipt());
    }
    /// The Standard1/2 cloth torsos load at the bind pose (authored rows: each raw20 row
    /// is the raw28 row without its bone streams), without the driver section; without the cloth
    /// flag they stay refused.
    #[test]
    #[ignore = "needs the installed game (CASC)"]
    fn cloth_torso_loads_at_the_bind_pose() {
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap();
        for n in [1, 2] {
            let file = format!("data/hd/objects/standards/standard_{n}/model/torso.model");
            let path = if d2r_assets::source::AssetSource::read(&mut casc, &file).is_ok() { file } else { format!("data/hd/objects/standards/standard_{n}/model/torso_lod0.model") };
            assert!(ModelInstances::load(&mut casc, &[path.as_str()]).is_err(), "{path}: skinned without the cloth flag");
            let set = ModelInstances::load_cloth(&mut casc, &[path.as_str()], &[path.as_str()]).unwrap();
            let pose = &set.models[0].pose;
            let names: Vec<&str> = pose.meshes.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(names, ["standard_clothShape"], "{path}: driver section not drawn");
            let asset = d2r_assets::source::AssetSource::read(&mut casc, &path).unwrap();
            let model = read_model(&mut Reader::new(asset.bytes()).unwrap()).unwrap();
            let src = model.meshes.iter().find(|m| m.name == "standard_clothShape").unwrap();
            let raw = &src.raw_vertices;
            assert_eq!(raw.stride(), 28);
            for i in [0u32, src.vertices.len() as u32 / 2, src.vertices.len() as u32 - 1] {
                let row = raw.row(i).unwrap();
                let mut want = vec![];
                for f in ["Position", "Normal", "Tangent", "TextureCoordinates0"] {
                    let f = raw.field(f).unwrap();
                    want.extend_from_slice(&row[f.offset as usize..(f.offset + f.byte_size) as usize]);
                }
                assert_eq!(&pose.meshes[0].raw20[i as usize * 20..i as usize * 20 + 20], &want[..], "{path} row {i}");
            }
            println!("{path}: bind pose, {} vertices", pose.meshes[0].raw20.len() / 20);
        }
    }
    /// Chest5 and Bed1Act1 load with their skinned meshes posed by the Neutral clip
    /// (`object_pose::neutral_pose`, HYPOTHESIS default state); without `posed` they stay refused.
    #[test]
    #[ignore = "needs the installed game (CASC)"]
    fn chest5_bed1act1_load_at_the_neutral_pose() {
        use d2r_map::generation::object_pose::neutral_pose;
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap();
        for def_path in ["data/hd/objects/chests/chest_5.json", "data/hd/objects/env_manmade/bed_1_act_1.json"] {
            let mut read = |p: &str| d2r_assets::source::AssetSource::read(&mut casc, p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
            let def: serde_json::Value = serde_json::from_slice(&read(def_path).unwrap()).unwrap();
            let poses = neutral_pose(&def, &mut read).unwrap();
            let [p] = &poses[..] else { panic!("{def_path}: one skinned model") };
            let mut posed = Posed::new();
            for m in &p.meshes {
                posed.insert((p.model.clone(), m.index), m.rows.bytes.clone());
            }
            assert!(ModelInstances::load(&mut casc, &[p.model.as_str()]).is_err(), "{}: skinned without posed rows", p.model);
            let set = ModelInstances::load_posed(&mut casc, &[p.model.as_str()], &[], &posed).unwrap();
            let pose = &set.models[0].pose;
            let names: Vec<&str> = pose.meshes.iter().map(|m| m.name.as_str()).collect();
            for m in &p.meshes {
                let drawn = pose.meshes.iter().find(|x| x.name == m.name).unwrap();
                assert_eq!(drawn.raw20, m.rows.bytes, "{}: posed rows", m.name);
            }
            println!("{def_path}: {} clip {} meshes {names:?}", p.model, p.clip);
        }
    }

    /// camp probe (installed CASC): do the Rogue Encampment object models fit ModelInstances
    /// (static raw20 Standard meshes)? `D2R_MODEL_PROBE` = comma-separated model paths.
    #[test]
    #[ignore = "needs the installed game (CASC) and D2R_MODEL_PROBE"]
    fn object_models_probe() {
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap();
        let list = std::env::var("D2R_MODEL_PROBE").unwrap();
        let mut paths = vec![];
        for entry in list.split(',') {
            if !entry.ends_with(".json") {
                paths.push(entry.to_string());
                continue;
            }
            let j: Value = serde_json::from_slice(d2r_assets::source::AssetSource::read(&mut casc, entry).unwrap().bytes()).unwrap();
            println!("PROBE {entry} models {:?} animations {:?}", j["dependencies"]["models"], j["dependencies"]["animations"]);
            for m in j["dependencies"]["models"].as_array().unwrap() {
                let p = m["path"].as_str().unwrap().to_string();
                let lod0 = format!("{}_lod0.model", p.trim_end_matches(".model"));
                paths.push(if d2r_assets::source::AssetSource::read(&mut casc, &p).is_ok() { p } else { lod0 });
            }
        }
        for path in paths.iter().map(String::as_str) {
            match d2r_assets::source::AssetSource::read(&mut casc, path) {
                Err(e) => println!("PROBE {path} read error {e:?}"),
                Ok(asset) => {
                    let model = read_model(&mut Reader::new(asset.bytes()).unwrap()).unwrap();
                    for m in &model.meshes {
                        let fields: Vec<String> = m.raw_vertices.fields().iter().map(|f| format!("{}:{}x{}@{}", f.name, f.original_kind, f.array_len, f.offset)).collect();
                        println!("PROBE {path} mesh {} skinned {} bones {} verts {} stride {} fields {fields:?} maps {:?}", m.name, m.skinned, m.bone_names.len(), m.vertices.len(), m.raw_vertices.stride(), m.groups.iter().map(|g| g.texture_maps.keys().cloned().collect::<Vec<_>>()).collect::<Vec<_>>());
                    }
                }
            }
            match ModelInstances::load(&mut casc, &[path]) {
                Ok(_) => println!("PROBE {path} ModelInstances OK"),
                Err(e) => println!("PROBE {path} ModelInstances REJECT {e}"),
            }
        }
    }
    /// The three skull core models load as static raw20 Standard models (installed CASC).
    #[test]
    #[ignore = "needs the installed game (CASC): D2R_CASCLIB=<CascLib.dll> --include-ignored"]
    fn skull_core_models_load_as_instanced_standard_models() {
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap();
        let paths: Vec<String> = ["01", "02", "04"].iter().map(|n| format!("data/hd/vfx/meshes/missiles/undeadmissile_{n}/undeadmissile_{n}_lod0.model")).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let m = ModelInstances::load(&mut casc, &refs).unwrap();
        assert_eq!(m.index(&paths[2]), Some(2));
        println!("{}", m.receipt());
        for x in &m.models {
            assert_eq!(x.pose.textures.metadata().len(), 3, "{}: Albedo/Normal/ORM", x.path);
        }
    }

    /// loadperf Report 72: fast-path `skin_mesh_fast` produces bit-identical raw20 vertices,
    /// bounds, and exponent to `skin_mesh_scalar` across 1-bone, 2-bone, 3-bone, and 4-bone weights.
    #[test]
    fn skin_mesh_fast_bit_identical_to_scalar() {
        let skin: Vec<d2r_animation::Matrix> = (0..8)
            .map(|i| {
                let a = (i as f32 + 1.0) * 0.23;
                let (s, c) = (a.sin(), a.cos());
                [
                    c, s, 0.05 * i as f32, 0.0,
                    -s, c, -0.03 * i as f32, 0.0,
                    0.02 * i as f32, 0.04 * i as f32, 1.0, 0.0,
                    1.5 * i as f32 - 3.0, -0.7 * i as f32, 2.1 * i as f32, 1.0,
                ]
            })
            .collect();
        let weight_patterns: [[f32; 4]; 5] = [
            [1.0, 0.0, 0.0, 0.0],
            [0.65, 0.35, 0.0, 0.0],
            [0.5, 0.3, 0.2, 0.0],
            [0.4, 0.3, 0.2, 0.1],
            [0.0, 0.75, 0.0, 0.25],
        ];
        let vertices: Vec<SourceVertex> = (0..4000)
            .map(|i| {
                let f = i as f32 * 0.013;
                SourceVertex {
                    position: [f.sin() * 2.5, f.cos() * 1.8, (f * 0.7).sin() * 3.1],
                    normal: [0.3, 0.8, 0.5],
                    normal_w: (i & 0xFF) as u8,
                    tangent: [0.9, -0.2, 0.1],
                    tangent_w: ((i * 3) & 0xFF) as u8,
                    uv: [(i & 0xFF) as u8, ((i >> 2) & 0xFF) as u8, 0x3C, 0x00],
                    skin: [(i % 8) as u32, ((i + 1) % 8) as u32, ((i + 2) % 8) as u32, ((i + 3) % 8) as u32],
                    weights: weight_patterns[i % weight_patterns.len()],
                }
            })
            .collect();
        let mesh = SourceMesh {
            name: "test".into(),
            render_layer: 1,
            vertices,
            indices: vec![].into(),
            groups: vec![],
            raw28: None,
            palette: vec![],
            base_layers: 1,
        };
        let (mut p_ref, mut r_ref) = (Vec::new(), Vec::new());
        let (mut p_fast, mut r_fast) = (Vec::new(), Vec::new());
        let out_ref = skin_mesh_scalar(&mesh, &skin, &mut p_ref, &mut r_ref).unwrap();
        let out_fast = skin_mesh_fast(&mesh, &skin, &mut p_fast, &mut r_fast).unwrap();
        assert_eq!(out_fast.1, out_ref.1, "exponent bit-equal");
        assert_eq!(out_fast.0.map(f32::to_bits), out_ref.0.map(f32::to_bits), "bounds bit-equal");
        assert_eq!(r_fast, r_ref, "raw20 vertex bytes bit-equal");
    }

    /// Act V tiki_torch_2 jagged dark foliage polygons:
    /// `tiki_torch_2/model/torso_lod0.model` mixes `StandardMaterial` (`tiki_torch_2Shape`) with four
    /// `FoliageMaterial` grass/bramble card meshes (`pasted__expansion_*`); `ModelInstances` must withhold
    /// the `FoliageMaterial` cards so they do not draw as opaque polygons while keeping `tiki_torch_2Shape`.
    #[test]
    fn tiki_torch_2_withholds_foliage_keeps_standard() {
        let files = d2r_assets::gamefiles::require();
        let path = "data/hd/objects/braziers/tiki_torch_2/model/torso_lod0.model";
        files.read(path).expect("the installed tiki torch model");
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let set = ModelInstances::load(&mut src, &[path]).unwrap();
        let names: Vec<&str> = set.models[0].pose.meshes.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["tiki_torch_2Shape"], "FoliageMaterial grass/bramble cards must be withheld");
    }

    /// The health shrine has a terrain patch alongside the well. Check both retained sections
    /// and rejected terrain even when the remaining parts would suffice for a successful load.
    #[test]
    fn health_shrine_opaque_sections_match_installed_model() {
        let files = d2r_assets::gamefiles::require();
        let path = "data/hd/objects/shrines_healthmana/shrine_health/model/torso_lod0.model";
        let bytes = files.read(path).expect("installed health shrine torso");
        let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(&bytes).unwrap()).unwrap();
        let mut expected = Vec::new();
        let mut terrain = Vec::new();
        for mesh in &model.meshes {
            for group in mesh.groups.iter() {
                let key = (mesh.name.as_str(), group.first_index, group.index_count);
                match group.technique.as_deref() {
                    Some("StandardMaterial") => expected.push(key),
                    Some("TerrainMaterial") => terrain.push(key),
                    _ => {}
                }
            }
        }
        assert!(expected.iter().any(|&(name, _, count)| name == "shrine_healthShape" && count > 0));
        assert!(terrain.iter().any(|&(_, _, count)| count > 0), "need a terrain section to exercise the filter");

        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let set = ModelInstances::load(&mut src, &[path]).unwrap();
        let mut drawn = Vec::new();
        for mesh in set.drawable_meshes(0) {
            for group in mesh.groups.iter() {
                drawn.push((mesh.name.as_str(), group.first_index, group.index_count));
            }
        }
        assert!(terrain.iter().all(|section| !drawn.contains(section)), "terrain in the opaque object pass");
        assert_eq!(drawn, expected, "keep all Standard sections in source order");
    }

    /// Cave Health/Mana/Magic shrines square ground patch:
    /// Verify that cave shrine 4-vertex `GrungeMaterial` ground quads (`pasted__pasted__grunge_pressed_dirt01_Shape*`)
    /// are withheld systemically while the shrine body draws cleanly.
    #[test]
    fn cave_shrines_withhold_square_ground_quads() {
        let files = d2r_assets::gamefiles::require();
        let cases = [
            ("data/hd/objects/shrines_healthmana/health_shrine_caves_act_1/model/torso_lod0.model", vec!["health_shrine_caves_act_1Shape"]),
            ("data/hd/objects/shrines_healthmana/mana_shrine_caves_act_1/model/torso_lod0.model", vec!["health_shrine_caves_act_1Shape"]),
            ("data/hd/objects/shrines_other/magic_shrines_caves_act_1/model/torso_lod0.model", vec!["Shrine_skullsShape", "Shrine_baseShape"]),
        ];
        for (path, expected) in cases {
            files.read(path).unwrap_or_else(|e| panic!("{path}: {e:?}"));
            let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
            let set = ModelInstances::load(&mut src, &[path]).unwrap();
            let kept: Vec<&str> = set.models[0].pose.meshes.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(kept, expected, "{path}: GrungeMaterial ground quads must be withheld");
            assert!(!kept.iter().any(|n| n.to_ascii_lowercase().contains("grunge")), "{path}: leaked grunge quad {kept:?}");
        }
    }

    /// The clip-updated set of the fast weapon swap receives the key-4 kind
    /// meshes the old set built (same body meshes); an already filled set and an empty source stay as they are.
    #[test]
    fn skin4_kind_meshes_carry_to_the_clip_updated_set() {
        type Kind = std::result::Result<std::sync::Arc<u32>, String>;
        let (old, new) = (std::sync::OnceLock::<Kind>::new(), std::sync::OnceLock::<Kind>::new());
        carry_once(&old, &new);
        assert!(new.get().is_none(), "nothing built yet: nothing carried, the unit binds again");
        let _ = old.set(Ok(std::sync::Arc::new(7)));
        carry_once(&old, &new);
        assert_eq!(new.get().and_then(|k| k.as_ref().ok()).map(|a| **a), Some(7), "carried: palette writes find the kind meshes");
        let filled = std::sync::OnceLock::<Kind>::new();
        let _ = filled.set(Ok(std::sync::Arc::new(9)));
        carry_once(&old, &filled);
        assert_eq!(filled.get().and_then(|k| k.as_ref().ok()).map(|a| **a), Some(9), "own kind meshes kept");
    }

    /// The loadperf object loader (`load_one_with_blocks`,
    /// `camp_fx::load_models`) keeps exactly the meshes `ModelInstances::load` keeps, for the Batch 21
    /// foliage case (`tiki_torch_2`) and the Batch 23 grunge cases (cave shrines).
    #[test]
    fn fast_object_loader_matches_group_filter() {
        let files = d2r_assets::gamefiles::require();
        let cases = [
            ("data/hd/objects/braziers/tiki_torch_2/model/torso_lod0.model", vec!["tiki_torch_2Shape"]),
            ("data/hd/objects/shrines_healthmana/health_shrine_caves_act_1/model/torso_lod0.model", vec!["health_shrine_caves_act_1Shape"]),
            ("data/hd/objects/shrines_other/magic_shrines_caves_act_1/model/torso_lod0.model", vec!["Shrine_skullsShape", "Shrine_baseShape"]),
        ];
        let mut checked = 0;
        for (path, expected) in cases {
            if files.read(path).is_err() {
                continue;
            }
            let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
            let (fast, _) = ModelInstances::load_one_with_blocks(&mut src, path, false, &Posed::new(), None, true).unwrap();
            let kept: Vec<&str> = fast.pose.meshes.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(kept, expected, "{path}: fast loader must withhold FoliageMaterial / GrungeMaterial groups");
            let reference = ModelInstances::load(&mut src, &[path]).unwrap();
            let ref_kept: Vec<&str> = reference.models[0].pose.meshes.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(kept, ref_kept, "{path}: fast loader and load_layers keep the same meshes");
            checked += 1;
        }
        eprintln!("fast_object_loader_matches_group_filter: {checked} models checked");
    }

    #[test]
    fn missile_stage_error_discards_all_placements_and_reuses_resident_set() {
        let files = d2r_assets::gamefiles::require();
        let path = "data/hd/missiles/arrow/arrow_lod0.model";
        files.read(path).expect("installed arrow model");
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        // Two independent lists make a first-model-only discard observable.
        let set = ModelInstances::load(&mut src, &[path, path]).unwrap();
        let id = set.instance_id;
        let mut models = Some(set);
        let valid = glam::Mat4::IDENTITY.to_cols_array();
        let mut invalid = valid;
        invalid[12] = f32::NAN;
        let error = ModelInstances::stage_missiles(&mut models, |m| {
            validate_instance_world(&valid)?;
            // Inject the record inputs directly, without a GPU or a donor window.
            m.models[0].staged.push((256, None, u32::MAX, 0.0));
            m.models[1].staged.push((512, Some(128), u32::MAX, 0.0));
            assert!(m.models.iter().all(|model| model.staged.len() == 1));
            validate_instance_world(&invalid)
        }).unwrap_err();
        assert!(error.to_string().contains("finite instance world"));

        // Record runs before the next stage can reset any lists.
        let resident = models.as_ref().expect("stage failure dropped resident missiles");
        assert_eq!(resident.instance_id, id);
        assert_eq!(resident.models.len(), 2);
        assert!(resident.models.iter().all(|model| model.staged.is_empty()));

        let fresh = (768, Some(384), u32::MAX, 0.0);
        ModelInstances::stage_missiles(&mut models, |m| {
            assert_eq!(m.instance_id, id);
            validate_instance_world(&valid)?;
            m.models[1].staged.push(fresh);
            Ok(())
        }).unwrap();
        let resident = models.as_ref().unwrap();
        assert_eq!(resident.instance_id, id);
        assert!(resident.models[0].staged.is_empty());
        assert_eq!(resident.models[1].staged.as_slice(), &[fresh]);
    }

    #[test]
    fn crystal_sword_ground_bounds_include_the_glass_blade() {
        let files = d2r_assets::gamefiles::require();
        let path = "data/hd/items/weapon/sword/crystal_sword/crystal_sword_lod0.model";
        files.read(path).expect("installed Crystal Sword model");
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let set = ModelInstances::load(&mut src, &[path]).unwrap();
        let blade = set.models[0].glass.meshes.iter()
            .find(|mesh| mesh.name == "crystal_sword_bladeShape")
            .expect("installed glass blade");
        assert!(!blade.raw20.is_empty());
        // GroundItemAppearance derives admission and extent from these streams.
        assert!(
            set.raw20_vertex_streams().any(|rows| rows == blade.raw20.as_slice()),
            "ground bounds must include the glass blade as well as the hilt",
        );
    }

    /// The GlassMaterial groups of the Crystal Sword blade, the Preserved Head and the
    /// frozen Anya object leave the Standard draws and are kept for the glass pass by both loaders, with the original keys, maps and b4.
    #[test]
    fn glass_groups_are_kept_for_the_glass_pass() {
        let files = d2r_assets::gamefiles::require();
        // (path, skinned meshes in bind pose: the `cloth` entry the hosts use when no posed rows are given)
        let cases = [
            ("data/hd/items/weapon/sword/crystal_sword/crystal_sword_lod0.model", false),
            ("data/hd/items/armor/voodoo_head/preserved_head/preserved_head_lod0.model", true),
            ("data/hd/objects/characters/anya_yet_again/model/torso_lod0.model", true),
        ];
        for (path, bind) in cases {
            files.read(path).expect("installed glass model");
            let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
            let cloth: &[&str] = if bind { &[path] } else { &[] };
            let set = ModelInstances::load_cloth(&mut src, &[path], cloth).unwrap();
            for mesh in &set.models[0].glass.meshes {
                let rows = mesh.raw20.as_slice();
                assert!(set.glass_vertex_streams(0).any(|s| std::ptr::eq(s, rows)), "{path}: missing pose rows for {}", mesh.name);
                assert!(set.raw20_vertex_streams().any(|s| std::ptr::eq(s, rows)), "{path}: missing bounds rows for {}", mesh.name);
            }
            let (fast, _) = ModelInstances::load_one_with_blocks(&mut src, path, bind, &Posed::new(), None, true).unwrap();
            for (loader, m) in [("load", &set.models[0]), ("load_one_with_blocks", &fast)] {
                let standard: Vec<&str> = m.pose.meshes.iter().map(|m| m.name.as_str()).collect();
                let glass: Vec<&str> = m.glass.meshes.iter().map(|m| m.name.as_str()).collect();
                eprintln!("glass {loader} {path}: standard {standard:?} glass {glass:?}");
                assert!(!glass.is_empty(), "{loader} {path}: no glass mesh kept");
                for g in &m.glass.meshes {
                    assert_eq!(g.raw20.len() % 20, 0);
                    assert!(!g.groups.is_empty() && !g.indices.is_empty(), "{loader} {path} {}", g.name);
                    for gr in &g.groups {
                        eprintln!("glass   {} indices {}+{} vs {} ps {} maps {:?} b4 {:?}", g.name, gr.first_index, gr.index_count, gr.vs_key, gr.ps_key, gr.maps, gr.cb4);
                        assert!(gr.index_count > 0 && (gr.first_index + gr.index_count) as usize <= g.indices.len());
                        assert!([0, 1, 4, 5].contains(&gr.ps_key) && gr.vs_key <= 1);
                        assert!(gr.maps.iter().any(|(s, _)| *s == 10) && gr.maps.iter().any(|(s, _)| *s == 12));
                    }
                }
            }
            let (a, b): (Vec<&str>, Vec<&str>) = (set.models[0].glass.meshes.iter().map(|m| m.name.as_str()).collect(), fast.glass.meshes.iter().map(|m| m.name.as_str()).collect());
            assert_eq!(a, b, "{path}: both loaders keep the same glass meshes");
        }
        let set = ModelInstances::load(&mut d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap(), &[cases[0].0]).unwrap();
        assert!(set.models[0].glass.meshes.iter().any(|m| m.name == "crystal_sword_bladeShape"), "the Crystal Sword blade is kept for the glass pass");
        assert!(!set.models[0].pose.meshes.iter().any(|m| m.name == "crystal_sword_bladeShape"), "the blade is not a Standard draw");
        // Indexed held-item writes resolve every mesh of the item, glass-only meshes included (before:
        // "mesh not drawn" for the blade), and a Standard mesh keeps its Standard index.
        let names: Vec<&str> = set.models[0].pose.meshes.iter().map(|m| m.name.as_str()).chain(set.models[0].glass.meshes.iter().map(|m| m.name.as_str())).collect();
        let (idx, slots) = set.resolve_vertex_indices(cases[0].0, &names).unwrap();
        assert_eq!(idx, 0);
        let blade = names.iter().position(|n| *n == "crystal_sword_bladeShape").unwrap();
        assert_eq!(slots[blade], MeshSlot { standard: None, glass: set.models[0].glass.mesh_index("crystal_sword_bladeShape") });
        assert!(slots[blade].glass.is_some());
        for (n, s) in names.iter().zip(&slots) {
            assert!(s.standard.is_some() || s.glass.is_some(), "{n}");
            if let Some(i) = s.standard {
                assert_eq!(set.models[0].pose.meshes[i].name, *n);
            }
        }
        assert!(set.resolve_vertex_indices(cases[0].0, &["no_such_meshShape"]).is_err());
    }

    #[test]
    fn player_gpuskin_gate() {
        assert_eq!(PLAYER_GPUSKIN_ENV, "D2R_PLAYER_GPUSKIN");
        assert!(player_gpuskin_on());
    }

    #[test]
    fn warlock_unarmed_clip_detection_separates_hth_from_weapon_families() {
        for unarmed in [
            "hth",
            "hth_neutral",
            "hth_townneutral",
            "hth_walk",
            "hth_run",
            "hth_fe_neutral_unselected",
            "HTH_TownWalk",
        ] {
            assert!(warlock_clip_is_unarmed(unarmed), "{unarmed} must be detected as unarmed");
        }
        for armed in [
            "1hs_neutral",
            "1ht_townneutral",
            "2hs_neutral",
            "2ht_walk",
            "stf_run",
            "bow_neutral",
            "xbw_townneutral",
            "1ss_run",
            "ht2_neutral",
        ] {
            assert!(!warlock_clip_is_unarmed(armed), "{armed} must be detected as armed");
        }
    }

    /// Storm Caster (`fingermage1`) corpse ash carpet (`ashCarpet_lowShape`) and skull debris
    /// (`bits_lowShape`) author `AlphaThresholdMaterial` (`AlphaThreshold = 0.33`). Actor loading
    /// must preserve their primary alpha-threshold cutoff in `CB4[0].x` and omit them from opaque
    /// shadow casters so corpses do not render as solid hard-edged circular discs on the floor.
    #[test]
    fn fingermage_ash_carpet_uses_alpha_threshold_and_skips_opaque_caster() {
        let files = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let entity_path = "data/hd/character/enemy/fingermage1.json";
        let entity = src.read(entity_path).unwrap();
        let mut definition = read_actor_definition(entity.bytes(), "lit").unwrap();
        for model in &mut definition.models {
            model.admitted_layers |= 16;
        }
        let set = ActorSet::load_selected(
            &mut src,
            entity_path,
            entity.bytes(),
            "lit",
            &definition,
            &["neutral", "death", "dead"],
            0,
        )
        .unwrap();
        let ash = set
            .meshes
            .iter()
            .find(|m| m.name == "ashCarpet_lowShape")
            .expect("fingermage1 ashCarpet_lowShape loaded on layer 16");
        assert_eq!(ash.groups.len(), 1);
        let spec = ash.groups[0]
            .threshold
            .as_ref()
            .expect("ashCarpet_lowShape must carry primary alpha threshold");
        assert_eq!(spec.alpha_threshold, 1);
        assert!(
            (f32::from_bits(ash.groups[0].block[0]) - 0.33).abs() < 1e-3,
            "expected AlphaThreshold 0.33, got {}",
            f32::from_bits(ash.groups[0].block[0])
        );
        assert!(
            !set.casters.iter().any(|c| c.name == "ashCarpet_lowShape"),
            "alpha-thresholded ashCarpet_lowShape must not cast an unmasked opaque disc shadow"
        );
        let body = set
            .meshes
            .iter()
            .find(|m| m.name == "materialset_body_mesh_dead_burnedShape")
            .expect("fingermage1 body mesh loaded");
        assert!(body.groups.iter().all(|g| g.threshold.is_none()));
        assert!(
            set.casters.iter().any(|c| c.name == "materialset_body_mesh_dead_burnedShape"),
            "opaque body mesh keeps its shadow caster"
        );
        // Nine layer-16 cutout debris meshes precede the layer-8 claws and body.
        // A caster ordinal used directly as a colour index would hide both in neutral.
        assert_eq!(set.caster_draw_meshes(), &[9, 10]);
        assert_eq!(body.base_layers, 9);
        let neutral = set.preview_hidden_layers(body.base_layers);
        let debris = set.preview_hidden_layers((body.base_layers | 16) & !8);
        for (caster, &draw) in set.caster_draw_meshes().iter().enumerate() {
            assert_eq!(set.casters[caster].name, set.meshes[draw].name);
            assert!(neutral.iter().any(|&(mesh, _)| mesh == caster));
            assert!(!neutral.iter().any(|&(mesh, _)| mesh == draw));
            assert!(debris.iter().any(|&(mesh, _)| mesh == draw));
        }
    }

    #[test]
    fn part_mesh_posed_matches_reference_across_weights_and_transforms() {
        let naive = |mesh: &PartMesh, skin: &[d2r_animation::Matrix], world: &[f32; 16]| -> Vec<([f32; 3], [f32; 3])> {
            mesh.vertices
                .iter()
                .map(|(p, n, s, w)| {
                    let mut blend = [0f32; 16];
                    for k in 0..4 {
                        if w[k] == 0. {
                            continue;
                        }
                        let Some(m) = skin.get(s[k] as usize) else { continue };
                        for (b, x) in blend.iter_mut().zip(m) {
                            *b += x * w[k];
                        }
                    }
                    let m = d2r_animation::multiply(&blend, world);
                    (point(&m, *p), norm3(dir(&m, *n)))
                })
                .collect()
        };
        let mesh = PartMesh {
            entity: "wings".into(),
            part: "torso".into(),
            model: "wings.model".into(),
            mesh: "wingsShape".into(),
            vertices: vec![
                ([1.0, 2.0, -3.0], [0.0, 1.0, 0.0], [0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
                ([-2.5, 0.5, 4.0], [0.6, 0.8, 0.0], [0, 1, 0, 0], [0.35, 0.65, 0.0, 0.0]),
                ([0.2, -1.5, 2.2], [0.0, 0.0, 1.0], [0, 1, 2, 1], [0.25, 0.25, 0.25, 0.25]),
                ([3.0, 1.0, -1.0], [1.0, 0.0, 0.0], [0, 0, 0, 0], [0.0, 0.0, 0.0, 0.0]),
                ([1.0, 1.0, 1.0], [0.0, 1.0, 0.0], [99, 1, 0, 0], [0.4, 0.6, 0.0, 0.0]),
            ],
        };
        let skin_a: Vec<d2r_animation::Matrix> = vec![
            [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 2.0, -1.0, 3.0, 1.0],
            [0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -4.0, 5.0, 1.0, 1.0],
            [0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.5, 0.0, 1.0, 2.0, -2.0, 1.0],
        ];
        let world_a: [f32; 16] = [0.8, 0.0, 0.6, 0.0, 0.0, 1.2, 0.0, 0.0, -0.6, 0.0, 0.8, 0.0, 100.0, 4.0, -50.0, 1.0];
        let world_b: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 250.0, 0.0, 10.0, 1.0];
        let mut got = Vec::new();
        for (skin, world) in [(&skin_a, &world_a), (&skin_a, &world_b)] {
            let want = naive(&mesh, skin, world);
            mesh.posed(skin, world, &mut got);
            assert_eq!(got.len(), want.len());
            for (i, ((gp, gn), (wp, wn))) in got.iter().zip(&want).enumerate() {
                for a in 0..3 {
                    assert!((gp[a] - wp[a]).abs() < 1e-4, "v{i} pos[{a}]: {} vs {}", gp[a], wp[a]);
                    assert!((gn[a] - wn[a]).abs() < 1e-5, "v{i} norm[{a}]: {} vs {}", gn[a], wn[a]);
                }
            }
        }
    }
}

/// Returns true when a player animation clip belongs to the unarmed (`hth`) weapon family.
pub(crate) fn warlock_clip_is_unarmed(clip: &str) -> bool {
    let lower = clip.trim().to_ascii_lowercase();
    lower == "hth" || lower.starts_with("hth_")
}
