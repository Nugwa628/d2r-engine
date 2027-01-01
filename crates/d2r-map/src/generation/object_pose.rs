//! CPU poses of skinned object models, and the static raw20 re-encoder they share
//! with the map's skinned-env bake (`window_packets::scene::rest_bake`).
//!
//! Objects whose torso model holds skinned meshes (Chest5: chest and lid; Bed1Act1: blanket)
//! are drawn by the static object path (vs_models_v key 0 on raw20 rows), so their skinned
//! meshes are posed once on the CPU:
//!
//! * SOURCE: the entity's `UnitRootComponent.state_machine_filename` binds each object mode
//!   (`states[].modeId`) to a clip (`animationBindings.hth[0]`, `animations[].filename`); the
//!   entity's `SkeletonDefinitionComponent.filename` names the skeleton.
//! * AUTHORED path rule: the `.animation` files the state machine names are absent from the
//!   installed storage; the clip is read by name from `combined.animations` in the same directory.
//! * HYPOTHESIS (default state): a placed object is in mode 0 (Neutral). The spawn mode is
//!   UNRESOLVED. Label [`NEUTRAL_LABEL`].
//! * The pose: `d2r_animation::pose_original` at the clip's start (skin = inverse bind x clip
//!   world), the original linear blend of up to 4 weights ([`skin_rows`]).
use crate::generation::model_import::{RawBlock, RawField};
use d2r_assets::{gr2::Reader, model::read_model, skeleton::read_skeleton};
use serde_json::Value;

pub const NEUTRAL_LABEL: &str = "skinned meshes posed on CPU by the Neutral clip (modeId 0) at its start; VS key 0 instead of skinned key 4 (HYPOTHESIS: a placed object is in Neutral; spawn mode UNRESOLVED)";

/// SOURCE: (clip name, clip filename) a state machine binds to `mode_id`.
pub fn mode_clip(state_machine: &Value, mode_id: u64) -> Result<(String, String), String> {
    let states = state_machine["states"].as_array().ok_or("state machine: no states")?;
    let hits: Vec<&Value> = states.iter().filter(|s| s["modeId"].as_u64() == Some(mode_id)).collect();
    let [state] = hits[..] else { return Err(format!("state machine: {} states with modeId {mode_id}", hits.len())) };
    let clip = state["animationBindings"]["hth"][0].as_str().ok_or_else(|| format!("modeId {mode_id}: no hth clip"))?;
    let anims = state_machine["animations"].as_array().ok_or("state machine: no animations")?;
    let file = anims.iter().find(|a| a["name"] == clip).and_then(|a| a["filename"].as_str()).ok_or_else(|| format!("clip {clip}: no filename"))?;
    Ok((clip.to_string(), file.to_string()))
}

/// AUTHORED path rule: `combined.animations` in the clip file's directory.
pub fn bundle_path(clip_file: &str) -> String {
    match clip_file.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/combined.animations"),
        None => "combined.animations".into(),
    }
}

/// The checked declared rows of a source mesh as a [`RawBlock`].
pub fn raw_block(raw: &d2r_assets::vertex::RawVertexStream) -> Result<RawBlock, String> {
    let fields = raw.fields().iter().map(|f| RawField { name: f.name.clone(), kind: f.original_kind, array: f.array_len, offset: f.offset, size: f.byte_size }).collect();
    let mut bytes = Vec::with_capacity((raw.count() * raw.stride()) as usize);
    for i in 0..raw.count() {
        bytes.extend_from_slice(raw.row(i).map_err(|e| e.to_string())?);
    }
    Ok(RawBlock { count: raw.count(), stride: raw.stride(), fields, bytes })
}

#[derive(Clone, Debug)]
pub struct PosedMesh {
    /// Index into the source model's meshes.
    pub index: usize,
    pub name: String,
    pub rows: RawBlock,
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// GR2 `BinormalInt16x4` raw `Position` rows already carry
/// `exp2(13 * snorm16(w)) == mesh.vertex_scale` (matching `map_actor.rs:1004-1008` and `vs_models_v`), so
/// passing `mesh.vertex_scale` into [`skin_rows`] double-multiplied positions by `vertex_scale` and shrank bone
/// translations by `1 / vertex_scale` (proven on `chest_5` 2.05x, `bed_1_act_1` 5.92x, `flail` 3.56x). Returns
/// `1.0` by default; `D2R_OBJECT_SKIN_SCALE_FIX=0` restores the previous `vertex_scale`.
pub fn gr2_skin_scale(vertex_scale: f32) -> f32 {
    if std::env::var("D2R_OBJECT_SKIN_SCALE_FIX").map_or(true, |v| v.trim() != "0") {
        1.0
    } else {
        vertex_scale
    }
}

/// Every skinned mesh of the model posed by `clip` of the bundle at `time` with the skeleton
/// file; static meshes are not returned. Also returns the largest |skin - I| element.
pub fn pose_skinned(model_bytes: &[u8], skeleton_bytes: &[u8], bundle_bytes: &[u8], clip: &str, time: f32) -> Result<(Vec<PosedMesh>, f32), String> {
    let model = read_model(&mut Reader::new(model_bytes).map_err(text)?).map_err(text)?;
    let sk = read_skeleton(&mut Reader::new(skeleton_bytes).map_err(text)?).map_err(text)?;
    let a = d2r_animation::decode::read_animation(&mut Reader::new(bundle_bytes).map_err(text)?, clip).map_err(text)?;
    let pose = d2r_animation::pose_original(&sk, &a, time).map_err(text)?;
    let mut out = vec![];
    let mut dev = 0f32;
    let id = d2r_animation::identity();
    for (index, m) in model.meshes.iter().enumerate().filter(|(_, m)| m.skinned) {
        let palette = d2r_assets::actor::bone_palette(m, &sk).map_err(text)?;
        let skins: Vec<[f32; 16]> = palette.iter().map(|&j| pose.skin[j as usize]).collect();
        for s in &skins {
            dev = s.iter().zip(&id).fold(dev, |acc, (x, y)| acc.max((x - y).abs()));
        }
        let weights: Vec<([u32; 4], [f32; 4])> = m.vertices.iter().map(|v| (v.joints, v.weights)).collect();
        let rows = skin_rows(&raw_block(&m.raw_vertices)?, &weights, &skins, gr2_skin_scale(m.vertex_scale)).map_err(|x| format!("{}: {x}", m.name))?;
        out.push(PosedMesh { index, name: m.name.clone(), rows });
    }
    Ok((out, dev))
}

#[derive(Clone, Debug)]
pub struct ObjectPose {
    /// Model path as read (the entity's filename, or its `_lod0` file when that is absent).
    pub model: String,
    pub clip: String,
    pub mode_id: u64,
    pub meshes: Vec<PosedMesh>,
    /// Largest |skin - I| element of the posed palettes (0 = the pose is the bind pose).
    pub max_skin_deviation: f32,
    /// Largest skin element difference between the clip's start and its end (0 = constant clip).
    pub clip_variation: f32,
}

fn json(bytes: &[u8], path: &str) -> Result<Value, String> {
    let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    serde_json::from_slice(b).map_err(|x| format!("{path}: {x}"))
}

/// The mode-0 (Neutral) pose of every model of an object entity file (`def`) that holds skinned
/// meshes. `read` reads installed files. Empty when no model is skinned.
pub fn neutral_pose(def: &Value, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Result<Vec<ObjectPose>, String> {
    let comps: Vec<&Value> = def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten()).collect();
    let find = |t: &str, k: &str| comps.iter().find(|c| c["type"] == t).and_then(|c| c[k].as_str()).map(str::to_string);
    let mut out = vec![];
    for c in comps.iter().filter(|c| c["type"] == "ModelDefinitionComponent") {
        let Some(file) = c["filename"].as_str() else { continue };
        let lod0 = format!("{}_lod0.model", file.trim_end_matches(".model"));
        let (path, bytes) = match read(file) {
            Ok(b) => (file.to_string(), b),
            Err(_) => (lod0.clone(), read(&lod0)?),
        };
        let model = read_model(&mut Reader::new(&bytes).map_err(text)?).map_err(text)?;
        if !model.meshes.iter().any(|m| m.skinned) {
            continue;
        }
        let sm_file = find("UnitRootComponent", "state_machine_filename").ok_or("no UnitRootComponent.state_machine_filename")?;
        let sk_file = find("SkeletonDefinitionComponent", "filename").ok_or("no SkeletonDefinitionComponent.filename")?;
        let sm = json(&read(&sm_file)?, &sm_file)?;
        let (clip, clip_file) = mode_clip(&sm, 0)?;
        let bundle = read(&bundle_path(&clip_file))?;
        let skeleton = read(&sk_file)?;
        let (meshes, max_skin_deviation) = pose_skinned(&bytes, &skeleton, &bundle, &clip, 0.)?;
        let a = d2r_animation::decode::read_animation(&mut Reader::new(&bundle).map_err(text)?, &clip).map_err(text)?;
        let sk = read_skeleton(&mut Reader::new(&skeleton).map_err(text)?).map_err(text)?;
        let p0 = d2r_animation::pose_original(&sk, &a, 0.).map_err(text)?;
        let p1 = d2r_animation::pose_original(&sk, &a, a.duration).map_err(text)?;
        let clip_variation = p0.skin.iter().flatten().zip(p1.skin.iter().flatten()).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
        out.push(ObjectPose { model: path, clip, mode_id: 0, meshes, max_skin_deviation, clip_variation });
    }
    Ok(out)
}

pub(crate) fn offset(b: &RawBlock, name: &str, kind: u32, array: u32) -> Result<usize, String> {
    let f = b.fields.iter().find(|f| f.name == name).ok_or_else(|| format!("raw field {name}"))?;
    if f.kind != kind || f.array != array {
        return Err(format!("raw field {name} kind {} x{} (expected {kind} x{array})", f.kind, f.array));
    }
    Ok(f.offset as usize)
}
pub(crate) fn snorm16(b: &[u8], i: usize) -> f32 {
    (i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as f32 / 32767.).max(-1.)
}
pub(crate) fn snorm8(b: u8) -> f32 {
    (b as i8 as f32 / 127.).max(-1.)
}
// Half-away-from-zero rounding before integer truncation, avoiding libm round() calls.
#[inline(always)]
pub fn round_for_cast(x: f32) -> f32 {
    x + 0.499_999_97_f32.copysign(x)
}
pub(crate) fn enc8(x: f32) -> u8 {
    (round_for_cast(x.clamp(-1., 1.) * 127.) as i8) as u8
}
pub(crate) fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0. { [v[0] / l, v[1] / l, v[2] / l] } else { v }
}
pub(crate) fn point(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| v[0] * m[c] + v[1] * m[4 + c] + v[2] * m[8 + c] + m[12 + c])
}
pub(crate) fn dir(m: &[f32; 16], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| v[0] * m[c] + v[1] * m[4 + c] + v[2] * m[8 + c])
}
/// Scale of a SNORM16 position exponent w: exp2(13 w / 32767) (original VS key 0 decode).
pub(crate) fn exponent_scale(w: i16) -> f32 {
    (13. * (w as f32 / 32767.)).exp2()
}
/// One mesh-wide exponent: smallest SNORM16 w with exp2(13 w) >= max |xyz| (map_actor rule).
pub(crate) fn position_exponent(max_abs: f32) -> i16 {
    let mut w = ((max_abs.max(1e-6).log2() / 13.) * 32767.).ceil().clamp(-32767., 32767.) as i16;
    while exponent_scale(w) < max_abs && w < 32767 {
        w += 1;
    }
    w
}

/// The static raw20 declaration: Position BinormalInt16x4 @0, Normal / Tangent BinormalInt8x4
/// @8 / @12, TextureCoordinates0 Real16x2 @16.
pub fn raw20_fields() -> Vec<RawField> {
    [("Position", 17, 4, 0, 8), ("Normal", 13, 4, 8, 4), ("Tangent", 13, 4, 12, 4), ("TextureCoordinates0", 21, 2, 16, 4)]
        .iter()
        .map(|&(n, kind, array, offset, size)| RawField { name: n.into(), kind, array, offset, size })
        .collect()
}

/// Linear-blend skins the raw rows (positions in model units = decoded x `vertex_scale`) with
/// `skins` (mesh palette order) and re-encodes them as raw20. Normal / tangent w bytes and the
/// UV bytes are copied.
pub fn skin_rows(raw: &RawBlock, weights: &[([u32; 4], [f32; 4])], skins: &[[f32; 16]], vertex_scale: f32) -> Result<RawBlock, String> {
    let (po, no, to, uo) = (
        offset(raw, "Position", 17, 4)?,
        offset(raw, "Normal", 13, 4)?,
        offset(raw, "Tangent", 13, 4)?,
        offset(raw, "TextureCoordinates0", 21, 2)?,
    );
    let n = raw.count as usize;
    let stride = raw.stride as usize;
    if weights.len() != n || raw.bytes.len() != n * stride || !(vertex_scale.is_finite() && vertex_scale > 0.) {
        return Err("raw block / weights / scale".into());
    }
    let mut posed = Vec::with_capacity(n);
    let mut max_abs = 0f32;
    for (i, (joints, w)) in weights.iter().enumerate() {
        let row = &raw.bytes[i * stride..(i + 1) * stride];
        let p = &row[po..po + 8];
        let k = (13. * snorm16(p, 3)).exp2();
        let pos = [snorm16(p, 0) * k * vertex_scale, snorm16(p, 1) * k * vertex_scale, snorm16(p, 2) * k * vertex_scale];
        let mut blend = [0f32; 16];
        for c in 0..4 {
            if w[c] == 0. {
                continue;
            }
            let s = skins.get(joints[c] as usize).ok_or("joint outside the mesh palette")?;
            for (b, x) in blend.iter_mut().zip(s) {
                *b += x * w[c];
            }
        }
        let pp = point(&blend, pos).map(|x| x / vertex_scale);
        let nn = norm3(dir(&blend, [snorm8(row[no]), snorm8(row[no + 1]), snorm8(row[no + 2])]));
        let tt = norm3(dir(&blend, [snorm8(row[to]), snorm8(row[to + 1]), snorm8(row[to + 2])]));
        if !pp.iter().chain(&nn).chain(&tt).all(|x| x.is_finite()) {
            return Err("non-finite baked vertex".into());
        }
        max_abs = pp.iter().fold(max_abs, |a, x| a.max(x.abs()));
        posed.push((pp, nn, tt, row[no + 3], row[to + 3], [row[uo], row[uo + 1], row[uo + 2], row[uo + 3]]));
    }
    let w = position_exponent(max_abs);
    let k = exponent_scale(w);
    if k < max_abs {
        return Err("position exponent does not cover the baked mesh".into());
    }
    let mut bytes = Vec::with_capacity(n * 20);
    for (pp, nn, tt, nw, tw, uv) in posed {
        for c in pp {
            bytes.extend_from_slice(&(((c / k) * 32767.).round().clamp(-32767., 32767.) as i16).to_le_bytes());
        }
        bytes.extend_from_slice(&w.to_le_bytes());
        bytes.extend_from_slice(&[enc8(nn[0]), enc8(nn[1]), enc8(nn[2]), nw]);
        bytes.extend_from_slice(&[enc8(tt[0]), enc8(tt[1]), enc8(tt[2]), tw]);
        bytes.extend_from_slice(&uv);
    }
    Ok(RawBlock { count: raw.count, stride: 20, fields: raw20_fields(), bytes })
}

/// loadperf Report 70: bind-pose skinned vertex decoded once at rig load time so per-frame
/// articulated-item skinning (`skin_prepared_into`) avoids `exp2()`, `snorm16`/`snorm8`,
/// field offset lookups, and per-frame `Vec` allocations while producing bit-identical raw20 bytes.
#[derive(Clone, Copy, Debug)]
pub struct PreparedSkinVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 3],
    pub nw: u8,
    pub tw: u8,
    pub uv: [u8; 4],
}

/// Pre-decode bind-pose raw vertex attributes once per skinned mesh.
pub fn prepare_skin_vertices(raw: &RawBlock, vertex_scale: f32) -> Result<Vec<PreparedSkinVertex>, String> {
    let (po, no, to, uo) = (
        offset(raw, "Position", 17, 4)?,
        offset(raw, "Normal", 13, 4)?,
        offset(raw, "Tangent", 13, 4)?,
        offset(raw, "TextureCoordinates0", 21, 2)?,
    );
    let n = raw.count as usize;
    let stride = raw.stride as usize;
    if raw.bytes.len() != n * stride || !(vertex_scale.is_finite() && vertex_scale > 0.) {
        return Err("raw block / scale".into());
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let row = &raw.bytes[i * stride..(i + 1) * stride];
        let p = &row[po..po + 8];
        let k = (13. * snorm16(p, 3)).exp2();
        let pos = [
            snorm16(p, 0) * k * vertex_scale,
            snorm16(p, 1) * k * vertex_scale,
            snorm16(p, 2) * k * vertex_scale,
        ];
        let normal = [snorm8(row[no]), snorm8(row[no + 1]), snorm8(row[no + 2])];
        let tangent = [snorm8(row[to]), snorm8(row[to + 1]), snorm8(row[to + 2])];
        out.push(PreparedSkinVertex {
            pos,
            normal,
            tangent,
            nw: row[no + 3],
            tw: row[to + 3],
            uv: [row[uo], row[uo + 1], row[uo + 2], row[uo + 3]],
        });
    }
    Ok(out)
}

/// loadperf Report 70: zero-allocation linear-blend skinning over pre-decoded bind-pose
/// vertices (`prepare_skin_vertices`), reusing `posed_scratch` and `out_bytes`.
/// Exact bit-for-bit match to [`skin_rows`].
pub fn skin_prepared_into(
    verts: &[PreparedSkinVertex],
    weights: &[([u32; 4], [f32; 4])],
    skins: &[[f32; 16]],
    vertex_scale: f32,
    posed_scratch: &mut Vec<([f32; 3], [f32; 3], [f32; 3])>,
    out_bytes: &mut Vec<u8>,
) -> Result<(), String> {
    let n = verts.len();
    if weights.len() != n || !(vertex_scale.is_finite() && vertex_scale > 0.) {
        return Err("raw block / weights / scale".into());
    }
    posed_scratch.clear();
    if posed_scratch.capacity() < n {
        posed_scratch.reserve(n - posed_scratch.capacity());
    }
    let mut max_abs = 0f32;
    for (v, (joints, w)) in verts.iter().zip(weights.iter()) {
        // Exact bit-for-bit affine 3x4 skinning (skips unused column 3 and avoids
        // zero-blend loop on single-bone rigid vertices).
        let (pp, nn, tt) = if w[0] != 0. && w[1] == 0. && w[2] == 0. && w[3] == 0. {
            let s = skins.get(joints[0] as usize).ok_or("joint outside the mesh palette")?;
            let w0 = w[0];
            if w0 == 1.0 {
                (
                    point(s, v.pos).map(|x| x / vertex_scale),
                    norm3(dir(s, v.normal)),
                    norm3(dir(s, v.tangent)),
                )
            } else {
                let mut blend = [0f32; 16];
                for &idx in &[0usize, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14] {
                    blend[idx] = s[idx] * w0;
                }
                (
                    point(&blend, v.pos).map(|x| x / vertex_scale),
                    norm3(dir(&blend, v.normal)),
                    norm3(dir(&blend, v.tangent)),
                )
            }
        } else {
            let mut blend = [0f32; 16];
            for c in 0..4 {
                let wc = w[c];
                if wc == 0. {
                    continue;
                }
                let s = skins.get(joints[c] as usize).ok_or("joint outside the mesh palette")?;
                blend[0] += s[0] * wc;
                blend[1] += s[1] * wc;
                blend[2] += s[2] * wc;
                blend[4] += s[4] * wc;
                blend[5] += s[5] * wc;
                blend[6] += s[6] * wc;
                blend[8] += s[8] * wc;
                blend[9] += s[9] * wc;
                blend[10] += s[10] * wc;
                blend[12] += s[12] * wc;
                blend[13] += s[13] * wc;
                blend[14] += s[14] * wc;
            }
            (
                point(&blend, v.pos).map(|x| x / vertex_scale),
                norm3(dir(&blend, v.normal)),
                norm3(dir(&blend, v.tangent)),
            )
        };
        if !pp.iter().chain(&nn).chain(&tt).all(|x| x.is_finite()) {
            return Err("non-finite baked vertex".into());
        }
        max_abs = pp.iter().fold(max_abs, |a, x| a.max(x.abs()));
        posed_scratch.push((pp, nn, tt));
    }
    let w = position_exponent(max_abs);
    let k = exponent_scale(w);
    if k < max_abs {
        return Err("position exponent does not cover the baked mesh".into());
    }
    out_bytes.clear();
    let need_bytes = n * 20;
    if out_bytes.capacity() < need_bytes {
        out_bytes.reserve(need_bytes - out_bytes.capacity());
    }
    let w_bytes = w.to_le_bytes();
    for ((pp, nn, tt), v) in posed_scratch.iter().zip(verts.iter()) {
        for c in *pp {
            out_bytes.extend_from_slice(&(((c / k) * 32767.).round().clamp(-32767., 32767.) as i16).to_le_bytes());
        }
        out_bytes.extend_from_slice(&w_bytes);
        out_bytes.extend_from_slice(&[enc8(nn[0]), enc8(nn[1]), enc8(nn[2]), v.nw]);
        out_bytes.extend_from_slice(&[enc8(tt[0]), enc8(tt[1]), enc8(tt[2]), v.tw]);
        out_bytes.extend_from_slice(&v.uv);
    }
    Ok(())
}

type PosedVertex = ([f32; 3], [f32; 3], [f32; 3]);

#[inline]
fn pose_vertex(v: &PreparedSkinVertex, joints: &[u32; 4], w: &[f32; 4], skins: &[[f32; 16]], vertex_scale: f32) -> Result<PosedVertex, String> {
    let (pp, nn, tt) = if w[0] != 0. && w[1] == 0. && w[2] == 0. && w[3] == 0. {
        let s = skins.get(joints[0] as usize).ok_or("joint outside the mesh palette")?;
        let w0 = w[0];
        if w0 == 1.0 {
            (
                point(s, v.pos).map(|x| x / vertex_scale),
                norm3(dir(s, v.normal)),
                norm3(dir(s, v.tangent)),
            )
        } else {
            let mut blend = [0f32; 16];
            for &idx in &[0usize, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14] {
                blend[idx] = s[idx] * w0;
            }
            (
                point(&blend, v.pos).map(|x| x / vertex_scale),
                norm3(dir(&blend, v.normal)),
                norm3(dir(&blend, v.tangent)),
            )
        }
    } else {
        let mut blend = [0f32; 16];
        for c in 0..4 {
            let wc = w[c];
            if wc == 0. {
                continue;
            }
            let s = skins.get(joints[c] as usize).ok_or("joint outside the mesh palette")?;
            blend[0] += s[0] * wc;
            blend[1] += s[1] * wc;
            blend[2] += s[2] * wc;
            blend[4] += s[4] * wc;
            blend[5] += s[5] * wc;
            blend[6] += s[6] * wc;
            blend[8] += s[8] * wc;
            blend[9] += s[9] * wc;
            blend[10] += s[10] * wc;
            blend[12] += s[12] * wc;
            blend[13] += s[13] * wc;
            blend[14] += s[14] * wc;
        }
        (
            point(&blend, v.pos).map(|x| x / vertex_scale),
            norm3(dir(&blend, v.normal)),
            norm3(dir(&blend, v.tangent)),
        )
    };
    if !pp.iter().chain(&nn).chain(&tt).all(|x| x.is_finite()) {
        return Err("non-finite baked vertex".into());
    }
    Ok((pp, nn, tt))
}

#[inline]
fn encode_vertex((pp, nn, tt): &PosedVertex, v: &PreparedSkinVertex, k: f32, w: i16) -> [u8; 20] {
    let mut row = [0u8; 20];
    for (c, x) in pp.iter().enumerate() {
        row[c * 2..c * 2 + 2].copy_from_slice(&(round_for_cast((x / k) * 32767.).clamp(-32767., 32767.) as i16).to_le_bytes());
    }
    row[6..8].copy_from_slice(&w.to_le_bytes());
    row[8..12].copy_from_slice(&[enc8(nn[0]), enc8(nn[1]), enc8(nn[2]), v.nw]);
    row[12..16].copy_from_slice(&[enc8(tt[0]), enc8(tt[1]), enc8(tt[2]), v.tw]);
    row[16..20].copy_from_slice(&v.uv);
    row
}

pub const SKIN_CHUNK: usize = 1024;

pub struct SkinMesh<'a> {
    pub name: &'a str,
    pub verts: &'a [PreparedSkinVertex],
    pub weights: &'a [([u32; 4], [f32; 4])],
    pub skins: Vec<[f32; 16]>,
    pub source: Option<&'a std::sync::Arc<super::skin_source::SkinSource>>,
}

#[derive(Default)]
pub struct SkinScratch {
    posed: Vec<Vec<PosedVertex>>,
    rows: Vec<Vec<u8>>,
}

impl SkinScratch {
    pub fn recycle(&mut self, mut rows: Vec<Vec<u8>>) {
        rows.reverse();
        self.rows = rows;
    }
}

pub fn skin_meshes(meshes: &[SkinMesh<'_>], vertex_scale: f32, scratch: &mut SkinScratch, run: &dyn Fn(usize, &(dyn Fn() + Sync))) -> Result<Vec<Vec<u8>>, String> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    if let Some(m) = meshes.iter().find(|m| m.weights.len() != m.verts.len() || !(vertex_scale.is_finite() && vertex_scale > 0.)) {
        return Err(format!("{}: raw block / weights / scale", m.name));
    }
    let chunks: Vec<(usize, std::ops::Range<usize>)> = meshes
        .iter()
        .enumerate()
        .flat_map(|(i, m)| (0..m.verts.len()).step_by(SKIN_CHUNK).map(move |a| (i, a..(a + SKIN_CHUNK).min(m.verts.len()))))
        .collect();
    if scratch.posed.len() < chunks.len() {
        scratch.posed.resize_with(chunks.len(), Vec::new);
    }
    let each = |work: &(dyn Fn(usize) + Sync)| {
        let next = AtomicUsize::new(0);
        run(chunks.len(), &|| {
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= chunks.len() {
                    break;
                }
                work(i);
            }
        });
    };
    let posed: Vec<Mutex<(&mut Vec<PosedVertex>, Result<f32, String>)>> = scratch.posed.iter_mut().take(chunks.len()).map(|p| Mutex::new((p, Ok(0.)))).collect();
    each(&|i| {
        let (m, range) = (&meshes[chunks[i].0], chunks[i].1.clone());
        let mut slot = posed[i].lock().unwrap_or_else(|p| p.into_inner());
        let mut out = std::mem::take(&mut *slot.0);
        out.clear();
        out.reserve(range.len());
        let max = m.verts[range.clone()].iter().zip(&m.weights[range]).try_fold(0f32, |max, (v, (joints, w))| {
            let p = pose_vertex(v, joints, w, &m.skins, vertex_scale)?;
            out.push(p);
            Ok(p.0.iter().fold(max, |a, x| a.max(x.abs())))
        });
        *slot.0 = out;
        slot.1 = max;
    });
    let mut max_abs = vec![0f32; meshes.len()];
    for ((i, _), p) in chunks.iter().zip(&posed) {
        match &p.lock().unwrap_or_else(|p| p.into_inner()).1 {
            Ok(max) => max_abs[*i] = max_abs[*i].max(*max),
            Err(e) => return Err(format!("{}: {e}", meshes[*i].name)),
        }
    }
    let mut exponents = Vec::with_capacity(meshes.len());
    for (m, max) in meshes.iter().zip(&max_abs) {
        let w = position_exponent(*max);
        let k = exponent_scale(w);
        if k < *max {
            return Err(format!("{}: position exponent does not cover the baked mesh", m.name));
        }
        exponents.push((w, k));
    }
    let mut rows: Vec<Vec<u8>> = meshes
        .iter()
        .map(|m| {
            let mut b = scratch.rows.pop().unwrap_or_default();
            b.resize(m.verts.len() * 20, 0);
            b
        })
        .collect();
    {
        let outs: Vec<Mutex<&mut [u8]>> = rows.iter_mut().flat_map(|b| b.chunks_mut(SKIN_CHUNK * 20)).map(Mutex::new).collect();
        each(&|i| {
            let (mesh, range) = (chunks[i].0, chunks[i].1.clone());
            let (w, k) = exponents[mesh];
            let slot = posed[i].lock().unwrap_or_else(|p| p.into_inner());
            let mut out = outs[i].lock().unwrap_or_else(|p| p.into_inner());
            for ((row, p), v) in out.chunks_exact_mut(20).zip(slot.0.iter()).zip(&meshes[mesh].verts[range]) {
                row.copy_from_slice(&encode_vertex(p, v, k, w));
            }
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decoded position bounds (min xyz, max xyz) in model units of a block (Position @0).
    fn bounds(b: &RawBlock, scale: f32) -> [f32; 6] {
        let mut o = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
        for i in 0..b.count as usize {
            let r = &b.bytes[i * b.stride as usize..i * b.stride as usize + 8];
            let k = (13. * snorm16(r, 3)).exp2();
            for c in 0..3 {
                let x = snorm16(r, c) * k * scale;
                o[c] = o[c].min(x);
                o[c + 3] = o[c + 3].max(x);
            }
        }
        o
    }

    #[test]
    fn mode_clip_reads_the_state_binding() {
        let sm: Value = serde_json::json!({
            "animations": [{"name": "a_neutral", "filename": "data/x/animation/a_neutral.animation"}, {"name": "a_opened", "filename": "data/x/animation/a_opened.animation"}],
            "states": [{"modeId": 2, "animationBindings": {"hth": ["a_opened"]}}, {"modeId": 0, "animationBindings": {"hth": ["a_neutral"]}}]
        });
        assert_eq!(mode_clip(&sm, 0).unwrap(), ("a_neutral".into(), "data/x/animation/a_neutral.animation".into()));
        assert!(mode_clip(&sm, 1).is_err());
        assert_eq!(bundle_path("data/x/animation/a_neutral.animation"), "data/x/animation/combined.animations");
    }

    #[test]
    fn skin_prepared_into_matches_skin_rows() {
        let mut raw_bytes = Vec::new();
        for i in 0..16i16 {
            let px = (i * 1700 - 12000).to_le_bytes();
            let py = (i * 1100 - 5000).to_le_bytes();
            let pz = (i * 900 - 7000).to_le_bytes();
            let pw = (i * 400 - 2000).to_le_bytes();
            raw_bytes.extend_from_slice(&px);
            raw_bytes.extend_from_slice(&py);
            raw_bytes.extend_from_slice(&pz);
            raw_bytes.extend_from_slice(&pw);
            raw_bytes.extend_from_slice(&[(i * 7) as u8, (i * 13) as u8, 90, 127]);
            raw_bytes.extend_from_slice(&[40, (i * 5) as u8, 100, 129]);
            raw_bytes.extend_from_slice(&[i as u8, (i + 1) as u8, (i + 2) as u8, (i + 3) as u8]);
        }
        let raw = RawBlock { count: 16, stride: 20, fields: raw20_fields(), bytes: raw_bytes };
        let weights: Vec<([u32; 4], [f32; 4])> = (0..16)
            .map(|i| ([i % 3, (i + 1) % 3, 0, 0], [0.65, 0.35, 0.0, 0.0]))
            .collect();
        let skins: [[f32; 16]; 3] = [
            [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0.25, -0.5, 0.75, 1.],
            [0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1., 0., -0.4, 0.8, 0.1, 1.],
            [0.8, 0., 0.6, 0., 0., 1., 0., 0., -0.6, 0., 0.8, 0., 1.1, 0.2, -0.3, 1.],
        ];
        let vertex_scale = 2.5f32;
        let want = skin_rows(&raw, &weights, &skins, vertex_scale).unwrap();
        let prepared = prepare_skin_vertices(&raw, vertex_scale).unwrap();
        let mut posed_scratch = Vec::new();
        let mut out_bytes = Vec::new();
        skin_prepared_into(&prepared, &weights, &skins, vertex_scale, &mut posed_scratch, &mut out_bytes).unwrap();
        assert_eq!(out_bytes, want.bytes);
        // Second call reuses scratch buffers and still matches bit-for-bit.
        skin_prepared_into(&prepared, &weights, &skins, vertex_scale, &mut posed_scratch, &mut out_bytes).unwrap();
        assert_eq!(out_bytes, want.bytes);
    }

    /// Installed data (D2R_GAME_FILES): Chest5 and Bed1Act1 pose their skinned meshes with the
    /// Neutral clip their state machine binds to modeId 0. The clips are constant. Prints the
    /// authored (bind), Neutral and Opened bounds of each skinned mesh and the static meshes.
    #[test]
    #[ignore = "needs the installed game (D2R_GAME_FILES; CascSource::locate: D2R_CASCLIB, D2R_GAME)"]
    fn chest5_bed1act1_neutral_pose() {
        let g = d2r_assets::gamefiles::require();
        let mut read = |p: &str| g.read(p).map_err(|e| format!("{p}: {}", e.0));
        for (def_path, want_clip) in [("data/hd/objects/chests/chest_5.json", "chest_5_neutral"), ("data/hd/objects/env_manmade/bed_1_act_1.json", "bed_1_act_1_neutral")] {
            let def = json(&read(def_path).unwrap(), def_path).unwrap();
            let poses = neutral_pose(&def, &mut read).unwrap();
            let [p] = &poses[..] else { panic!("{def_path}: {} skinned models", poses.len()) };
            assert_eq!(p.clip, want_clip, "{def_path}: SOURCE modeId 0 clip");
            assert!(p.clip_variation < 1e-5, "{def_path}: Neutral clip is constant ({})", p.clip_variation);
            assert!(p.max_skin_deviation < 1e-4, "{def_path}: Neutral palette is the bind pose ({})", p.max_skin_deviation);
            let bytes = read(&p.model).unwrap();
            let model = read_model(&mut Reader::new(&bytes).unwrap()).unwrap();
            println!("{def_path}: model {} clip {} max |skin-I| {:.4} clip variation {:.2e}", p.model, p.clip, p.max_skin_deviation, p.clip_variation);
            // The Opened clip for comparison (same rule, modeId 2).
            let sm_file = def["entities"][0]["components"].as_array().unwrap().iter().find(|c| c["type"] == "UnitRootComponent").unwrap()["state_machine_filename"].as_str().unwrap().to_string();
            let sk_file = def["entities"][0]["components"].as_array().unwrap().iter().find(|c| c["type"] == "SkeletonDefinitionComponent").unwrap()["filename"].as_str().unwrap().to_string();
            let sm = json(&read(&sm_file).unwrap(), &sm_file).unwrap();
            let (opened, file) = mode_clip(&sm, 2).unwrap();
            let bundle = read(&bundle_path(&file)).unwrap();
            let (op, _) = pose_skinned(&bytes, &read(&sk_file).unwrap(), &bundle, &opened, 0.).unwrap();
            for (m, src) in model.meshes.iter().enumerate().map(|(i, m)| (i, m)) {
                let authored = bounds(&raw_block(&src.raw_vertices).unwrap(), src.vertex_scale);
                match p.meshes.iter().find(|x| x.index == m) {
                    None => println!("  static {}: {authored:.2?}", src.name),
                    Some(n) => {
                        let o = op.iter().find(|x| x.index == m).unwrap();
                        assert_eq!(n.rows.count as usize, src.vertices.len());
                        assert_eq!(n.rows.stride, 20);
                        // CPU: the Neutral clip poses every skinned mesh at its authored rows.
                        let nb = bounds(&n.rows, src.vertex_scale);
                        for c in 0..6 {
                            assert!((nb[c] - authored[c]).abs() < 0.01, "{}: Neutral {nb:?} vs authored {authored:?}", src.name);
                        }
                        println!("  skinned {} ({} bones {:?}): authored {authored:.2?} neutral {:.2?} opened {:.2?}", src.name, src.bone_names.len(), src.bone_names, bounds(&n.rows, src.vertex_scale), bounds(&o.rows, src.vertex_scale));
                    }
                }
            }
            // SOURCE skeleton file vs the model's embedded skeleton.
            let file_sk = read_skeleton(&mut Reader::new(&read(&sk_file).unwrap()).unwrap()).unwrap();
            let emb = read_skeleton(&mut Reader::new(&bytes).unwrap());
            match emb {
                Ok(e) => {
                    let same = e.bones.len() == file_sk.bones.len() && e.bones.iter().zip(&file_sk.bones).all(|(a, b)| a.name == b.name && a.parent == b.parent && a.inverse.iter().zip(&b.inverse).all(|(x, y)| (x - y).abs() < 1e-4));
                    println!("  skeleton file {} bones {:?}; embedded {} bones, equal {same}", file_sk.bones.len(), file_sk.bones.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), e.bones.len());
                }
                Err(x) => println!("  skeleton file {} bones; embedded: {x}", file_sk.bones.len()),
            }
        }
    }

    #[test]
    #[ignore = "needs the installed game (D2R_GAME_FILES)"]
    fn audit_vertex_scale_vs_exponent() {
        let g = d2r_assets::gamefiles::require();
        let models = [
            "data/hd/objects/chests/chest_5/model/torso_lod0.model",
            "data/hd/objects/env_manmade/bed_1_act_1/model/torso_lod0.model",
            "data/hd/items/dropped_items/cap_hat_lod0.model",
            "data/hd/items/misc/gold/gold_small/gold_small_lod0.model",
            "data/hd/items/weapon/mace/flail/flail_lod0.model",
        ];
        for path in models {
            let Ok(bytes) = g.read(path) else { println!("{path}: missing"); continue };
            let model = read_model(&mut Reader::new(&bytes).unwrap()).unwrap();
            for m in &model.meshes {
                let raw = raw_block(&m.raw_vertices).unwrap();
                let po = offset(&raw, "Position", 17, 4).unwrap();
                let p0 = &raw.bytes[po..po + 8];
                let k = (13. * snorm16(p0, 3)).exp2();
                let decoded = [snorm16(p0, 0) * k, snorm16(p0, 1) * k, snorm16(p0, 2) * k];
                let v0 = m.vertices[0].position;
                let err_k = (0..3).map(|c| (decoded[c] - v0[c]).abs()).fold(0f32, f32::max);
                let err_kv = (0..3).map(|c| (decoded[c] * m.vertex_scale - v0[c]).abs()).fold(0f32, f32::max);
                println!("{path} mesh={} skinned={} vertex_scale={:.4} k={:.4} err(k)={:.5} err(k*vs)={:.5}",
                    m.name, m.skinned, m.vertex_scale, k, err_k, err_kv);
                assert!(err_k < 0.002, "{path} {}: exp2(13*w) must decode directly to model units (err={err_k})", m.name);
            }
        }
    }
}

