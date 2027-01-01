//! clientportal round 1319: the per-mode HD pose of an animated object (first users: doors), on the clip clock.
//!
//! # Source chain (round 1318 census, `examples/door_clips.rs`)
//!
//! - The entity's `UnitRootComponent.state_machine_filename` binds each object mode (`states[].modeId`) to a clip
//!   ([`super::object_pose::mode_clip`]); the clip is read by name from `combined.animations` in the clip file's
//!   directory (AUTHORED path rule, [`super::object_pose::bundle_path`]). Several definitions share another's
//!   bundle (every wooden door plays `door_wooden_left_*`).
//! - `SkeletonDefinitionComponent.filename` names the skeleton the clip poses.
//! - **Rigid meshes follow one bone.** A door mesh is usually not skinned, but its gr2 mesh has one `BoneBindings`
//!   bone (`d2r_assets::model::Mesh::rigid_bone`; wooden door `main_geoShape` -> `main_bind_jnt`). Every vertex of
//!   the mesh moves with that bone's skin matrix (inverse bind x posed world), as a skinned vertex with one weight.
//! - Skinned meshes: the original linear blend ([`super::object_pose::skin_rows`]), unchanged.
//!
//! # Clip clock (HYPOTHESIS)
//!
//! The clip plays from the time its mode started, on its own clock (seconds), not on the classic `FrameCnt` frames.
//! `loopCount` 0 loops (the one-frame Neutral and Opened clips), `loopCount` n >= 1 plays n times and holds the last
//! pose. The classic frame count still decides when the client's mode changes (d2r-client `door_state`).
//!
//! # Draw forms ([`Draw`])
//!
//! - Every drawn mesh of a model rigid on one bone: the whole model moves by one matrix, so the host multiplies the
//!   instance's part world ([`Draw::Matrix`]); the shared vertex rows stay. Most doors.
//! - Otherwise (two door leaves on two bones, or skinned leaves): posed raw20 rows of every bound mesh
//!   ([`Draw::Rows`]). They belong to the shared model, so the host can only use them when one instance draws the
//!   model.
//!
//! `UnitRootComponent.hideAllMeshWhenInOpenedMode` is applied by the render hosts (no mesh in the open modes).
use super::object_pose::{bundle_path, gr2_skin_scale, mode_clip, prepare_skin_vertices, raw_block, skin_prepared_into, skin_rows, SkinMesh};
use super::skin_source::SkinSource;
use crate::generation::model_import::RawBlock;
use d2r_animation::{Animation, Matrix, Pose};
use d2r_assets::{gr2::Reader, model::read_model, skeleton::read_skeleton, skeleton::Skeleton};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const LABEL: &str = "HD object mode clip on the clip clock from the mode start (HYPOTHESIS: loopCount 0 loops, n plays n times and holds), rigid meshes follow their one BoneBindings bone (SOURCE)";

/// `D2R_DOOR_ANIM=0`: no animated object poses (the static Neutral draw of round 1318).
pub fn enabled() -> bool {
    std::env::var("D2R_DOOR_ANIM").map_or(true, |v| v != "0")
}

/// well 1208 still rule (round label).
///
/// SOURCE: the classic object animation advances `FrameDelta<mode>` / 256 frames per 25 Hz tick (objects.txt,
/// D2MOO `ObjMode` / d2r-client `door_state`); `FrameDelta` 0 never leaves frame 0. HD `casket_5` (Catacombs
/// casket, `Casket5` FrameDelta0 0) binds Neutral to `casket_5_neutral`, a 0.233 s clip that lifts the lid (bone delta
/// 1.64) with `loopCount` 0, so the clip clock loops the lid opening while the casket is closed (user video, z47).
///
/// HYPOTHESIS: D2R does not play an HD mode clip that the classic animation does not advance when the clip is not
/// a seamless loop (end pose != start pose on a bound bone): the mode holds the clip's first pose. Installed census
/// : `casket_5` Neutral, `hole_in_ground` Neutral, `diablo_seal_1..5` Neutral (shared clip). Seamless
/// FrameDelta-0 idle loops keep playing (`guard_on_a_stick` 4 s sway, `yet_another_dead_body` 3.3 s; UNRESOLVED
/// whether D2R plays them).
/// Seamless-loop tolerance of [`STILL_RULE`] (largest skin matrix element difference, raw units).
pub const SEAM: f32 = 1e-2;

pub const STILL_RULE: &str = "classic FrameDelta<mode> 0 and a non-seamless HD clip: hold the first pose (HYPOTHESIS, well 1208)";

/// `D2R_OBJECT_STILL_MODE=0`: every mode clip runs on the clip clock as before.
pub fn still_on() -> bool {
    std::env::var("D2R_OBJECT_STILL_MODE").map_or(true, |v| v.trim() != "0")
}

#[doc = "See [`STILL_RULE`]."]
pub fn still_rule() -> &'static str {
    STILL_RULE
}

/// objects.json key (row order) -> per mode "classic FrameDelta is 0" for every objects.txt row with that key
/// (rows without `*ID`, the `Expansion` separator, are skipped; the key order is the row order).
pub fn classic_still_table(objects_json: &str, objects_txt: &str) -> Result<BTreeMap<String, [bool; 8]>, String> {
    let keys: Vec<&str> = objects_json
        .lines()
        .filter(|l| l.contains("\"asset_path\""))
        .filter_map(|l| l.split('"').nth(1))
        .collect();
    let mut lines = objects_txt.lines();
    let head: Vec<&str> = lines.next().ok_or("objects.txt: empty")?.split('\t').collect();
    let col = |n: &str| head.iter().position(|h| *h == n).ok_or(format!("objects.txt: no {n}"));
    let id = col("*ID")?;
    let delta: Vec<usize> = (0..8).map(|m| col(&format!("FrameDelta{m}"))).collect::<Result<_, _>>()?;
    let rows: Vec<Vec<&str>> = lines.map(|l| l.split('\t').collect::<Vec<_>>()).filter(|r| r.get(id).is_some_and(|v| !v.trim().is_empty())).collect();
    if rows.len() != keys.len() {
        return Err(format!("objects.txt {} rows vs objects.json {} keys", rows.len(), keys.len()));
    }
    let mut out: BTreeMap<String, [bool; 8]> = BTreeMap::new();
    for (k, r) in keys.iter().zip(&rows) {
        let still: [bool; 8] = std::array::from_fn(|m| r.get(delta[m]).is_some_and(|v| v.trim() == "0"));
        out.entry(k.to_string()).and_modify(|a| (0..8).for_each(|m| a[m] &= still[m])).or_insert(still);
    }
    Ok(out)
}

static STILL_TABLE: std::sync::OnceLock<Result<BTreeMap<String, [bool; 8]>, String>> = std::sync::OnceLock::new();

/// The [`classic_still_table`] row of `definition` (`data/hd/objects/<dir>/<key>.json`); read once per process.
fn classic_still(definition: &str, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Option<[bool; 8]> {
    let table = STILL_TABLE.get_or_init(|| {
        let j = read("data/hd/objects/objects.json")?;
        let t = read("data/global/excel/objects.txt")?;
        let r = classic_still_table(&String::from_utf8_lossy(&j), &String::from_utf8_lossy(&t));
        if let Err(e) = &r {
            println!("still: classic FrameDelta table WITHHELD ({e}); every mode clip runs");
        }
        r
    });
    let key = definition.rsplit('/').next()?.trim_end_matches(".json");
    table.as_ref().ok()?.get(key).copied()
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Bind {
    /// No bone binding: the mesh never moves.
    Static,
    /// Rigid mesh on this skeleton bone.
    Rigid(usize),
    /// Skinned mesh with this palette (skeleton bone of each mesh bone).
    Skinned(Vec<u32>),
}

#[derive(Clone, Debug)]
pub struct MeshAnim {
    /// Index into the source model's meshes.
    pub index: usize,
    pub name: String,
    pub bind: Bind,
    raw: RawBlock,
    weights: Vec<([u32; 4], [f32; 4])>,
    vertex_scale: f32,
    prepared: Option<(f32, Arc<SkinSource>)>,
}

impl MeshAnim {
    fn weights(&self) -> &[([u32; 4], [f32; 4])] {
        self.prepared.as_ref().map_or(&self.weights, |(_, source)| &source.weights)
    }
}

#[derive(Clone, Debug)]
pub struct ModeClip {
    pub clip: String,
    pub anim: Animation,
    pub loop_count: u64,
    /// The mode holds the clip's first pose ([`still_rule`]).
    pub hold: bool,
}

/// One animated definition: skeleton, mode clips and the bound meshes of each model part.
#[derive(Clone, Debug)]
pub struct ObjectAnim {
    pub definition: String,
    skeleton: Skeleton,
    /// The named skeleton file is missing; the part model's embedded skeleton is used (HYPOTHESIS).
    pub skeleton_embedded: bool,
    pub clips: BTreeMap<u64, ModeClip>,
    /// Loaded model path (the entity's filename, or its `_lod0` file) -> meshes.
    pub models: BTreeMap<String, Vec<MeshAnim>>,
}

/// What the host draws for one model part of an instance.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    /// The part's meshes do not move.
    Static,
    /// Multiply the part world by this matrix (`multiply(m, part_world)`, raw vertex units).
    Matrix(Matrix),
    /// Posed raw20 rows by mesh name.
    Rows(Vec<(String, Vec<u8>)>),
}

fn json(bytes: &[u8], path: &str) -> Result<Value, String> {
    let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    serde_json::from_slice(b).map_err(|x| format!("{path}: {x}"))
}

/// The embedded skeleton of the first readable part model with bones.
fn embedded_skeleton(comps: &[&Value], read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Option<Skeleton> {
    comps.iter().filter(|c| c["type"] == "ModelDefinitionComponent").filter_map(|c| c["filename"].as_str()).find_map(|f| {
        let (_, bytes) = model_path(f, read).ok()?;
        read_skeleton(&mut Reader::new(&bytes).ok()?).ok().filter(|s| !s.bones.is_empty())
    })
}

/// Loaded path of a model part: the authored file, or its `_lod0` file when that is absent.
pub fn model_path(file: &str, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Result<(String, Vec<u8>), String> {
    match read(file) {
        Ok(b) => Ok((file.to_string(), b)),
        Err(_) => {
            let lod0 = format!("{}_lod0.model", file.trim_end_matches(".model"));
            read(&lod0).map(|b| (lod0, b))
        }
    }
}

impl ObjectAnim {
    /// Reads the definition's skeleton, mode clips and part models. `Ok(None)`: no state machine, no skeleton or
    /// no bound mesh moves in any mode clip (the static draw stays). Model parts that are not installed are left
    /// out (the hosts withhold them anyway); a clip that cannot be read leaves its mode out.
    pub fn load(definition: &str, def: &Value, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Result<Option<Self>, String> {
        match Self::load_all(definition, def, read)? {
            Some(a) if a.moves()? => Ok(Some(a)),
            _ => Ok(None),
        }
    }

    /// [`Self::load`] without the "moves" filter (`None`: no state machine, skeleton or readable clip).
    pub fn load_all(definition: &str, def: &Value, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Result<Option<Self>, String> {
        let comps: Vec<&Value> = def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten()).collect();
        let find = |t: &str, k: &str| comps.iter().find(|c| c["type"] == t).and_then(|c| c[k].as_str()).filter(|s| !s.is_empty()).map(str::to_string);
        let (Some(sm_file), Some(sk_file)) = (find("UnitRootComponent", "state_machine_filename"), find("SkeletonDefinitionComponent", "filename")) else { return Ok(None) };
        let sm = json(&read(&sm_file)?, &sm_file)?;
        let named = read(&sk_file).and_then(|b| read_skeleton(&mut Reader::new(&b).map_err(text)?).map_err(|e| format!("{sk_file}: {e}")));
        let (skeleton, skeleton_embedded) = match named {
            Ok(s) => (s, false),
            // HYPOTHESIS: the named skeleton file is not shipped (waypoints, wells, shrines, portals); the bones are
            // the ones embedded in the part model (object_pose prints file vs embedded skeleton bones; not yet
            // proven equal for every definition).
            Err(e) => (embedded_skeleton(&comps, read).ok_or(e)?, true),
        };
        let mut clips = BTreeMap::new();
        let mut bundles: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for st in sm["states"].as_array().into_iter().flatten() {
            let Some(mode) = st["modeId"].as_u64() else { continue };
            let Ok((clip, file)) = mode_clip(&sm, mode) else { continue };
            let bundle = bundle_path(&file);
            if !bundles.contains_key(&bundle) {
                let Ok(b) = read(&bundle) else { continue };
                bundles.insert(bundle.clone(), b);
            }
            let Ok(anim) = d2r_animation::decode::read_animation(&mut Reader::new(&bundles[&bundle]).map_err(text)?, &clip) else { continue };
            clips.insert(mode, ModeClip { clip, anim, loop_count: st["loopCount"].as_u64().unwrap_or(0), hold: false });
        }
        if clips.is_empty() {
            return Ok(None);
        }
        let names: BTreeMap<&str, usize> = skeleton.bones.iter().enumerate().map(|(i, b)| (b.name.as_str(), i)).collect();
        let mut models = BTreeMap::new();
        for c in comps.iter().filter(|c| c["type"] == "ModelDefinitionComponent") {
            let Some(file) = c["filename"].as_str() else { continue };
            let Ok((path, bytes)) = model_path(file, read) else { continue };
            if models.contains_key(&path) {
                continue;
            }
            let model = read_model(&mut Reader::new(&bytes).map_err(text)?).map_err(|e| format!("{path}: {e}"))?;
            let mut meshes = vec![];
            for (index, m) in model.meshes.iter().enumerate() {
                let bind = if m.skinned {
                    match d2r_assets::actor::bone_palette(m, &skeleton) {
                        Ok(p) => Bind::Skinned(p),
                        Err(_) => Bind::Static,
                    }
                } else {
                    m.rigid_bone.as_deref().and_then(|b| names.get(b)).map_or(Bind::Static, |&i| Bind::Rigid(i))
                };
                let weights: Vec<([u32; 4], [f32; 4])> = match &bind {
                    Bind::Rigid(_) => vec![([0u32; 4], [1., 0., 0., 0.]); m.vertices.len()],
                    _ => m.vertices.iter().map(|v| (v.joints, v.weights)).collect(),
                };
                let raw = raw_block(&m.raw_vertices)?;
                let joints = match &bind {
                    Bind::Static => None,
                    Bind::Rigid(_) => Some(1),
                    Bind::Skinned(palette) => Some(palette.len()),
                };
                let scale = gr2_skin_scale(m.vertex_scale);
                let prepared_mesh = joints.and_then(|joints| Some((joints, prepare_skin_vertices(&raw, scale).ok()?)));
                let (weights, prepared) = match prepared_mesh {
                    Some((joints, verts)) => (Vec::new(), Some((scale, Arc::new(SkinSource::new(verts, weights, joints))))),
                    None => (weights, None),
                };
                meshes.push(MeshAnim { index, name: m.name.clone(), bind, raw, weights, vertex_scale: m.vertex_scale, prepared });
            }
            models.insert(path, meshes);
        }
        let mut a = Self { definition: definition.to_string(), skeleton, skeleton_embedded, clips, models };
        if still_on() {
            a.apply_still(read);
        }
        Ok(Some(a))
    }

    /// Marks the modes that hold their first pose ([`still_rule`]).
    fn apply_still(&mut self, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) {
        let Some(still) = classic_still(&self.definition, read) else { return };
        let bones = self.bound_bones();
        let modes: Vec<u64> = self.clips.keys().copied().filter(|&m| (m as usize) < 8 && still[m as usize]).collect();
        for m in modes {
            let d = self.clips[&m].anim.duration;
            let (Ok(Some(a)), Ok(Some(b))) = (self.pose_at(m, 0.), self.pose_at(m, d)) else { continue };
            // SEAM: installed end-start skin difference of a seamless loop is key-compression noise
            // (`guard_on_a_stick` 2.3e-3); the non-seamless clips differ by 0.49 (`diablo_seal_1`) to 3.3.
            let seamless = bones.iter().all(|&j| max_diff(&a.skin[j], &b.skin[j]) <= SEAM);
            if !seamless {
                self.clips.get_mut(&m).expect("mode").hold = true;
            }
        }
    }

    /// ancients-fx 1211: the skeleton index of bone `name` (the clip effects of an object's mode timelines follow
    /// its bones, `monfx` object kinds).
    pub fn bone_index(&self, name: &str) -> Option<usize> {
        self.skeleton.bones.iter().position(|b| b.name == name)
    }

    /// Modes that hold their first pose.
    pub fn held_modes(&self) -> Vec<u64> {
        self.clips.iter().filter(|(_, c)| c.hold).map(|(&m, _)| m).collect()
    }

    /// Whether any bound mesh's bone changes between the Neutral start and the start or end of any mode clip.
    pub fn moves(&self) -> Result<bool, String> {
        let bones: Vec<usize> = self.bound_bones();
        if bones.is_empty() {
            return Ok(false);
        }
        let Some(base) = self.pose_at(0, 0.)? else { return Ok(false) };
        for (&mode, c) in &self.clips {
            for t in [0., c.anim.duration] {
                if let Some(p) = self.pose_at(mode, t)? {
                    if bones.iter().any(|&b| max_diff(&p.skin[b], &base.skin[b]) > 1e-4) {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn bound_bones(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .models
            .values()
            .flatten()
            .flat_map(|m| match &m.bind {
                Bind::Static => vec![],
                Bind::Rigid(b) => vec![*b],
                Bind::Skinned(p) => p.iter().map(|&j| j as usize).collect(),
            })
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Clip time of `mode` `since` seconds after the mode started (module notes, clip clock). `None`: no clip for
    /// the mode.
    pub fn clip_time(&self, mode: u64, since: f32) -> Option<(&ModeClip, f32)> {
        let c = self.clips.get(&mode)?;
        let d = c.anim.duration.max(0.);
        let s = since.max(0.);
        let t = if d <= 0. || c.hold {
            0.
        } else if c.loop_count == 0 {
            s % d
        } else {
            let end = d * c.loop_count as f32;
            if s >= end { d } else { s % d }
        };
        Some((c, t))
    }

    /// Whether the pose of `mode` still changes after `since` (false once a played-once clip holds, or for a
    /// one-frame loop).
    pub fn running(&self, mode: u64, since: f32) -> bool {
        self.clips.get(&mode).is_some_and(|c| !c.hold && c.anim.duration > 1. / 30. + 1e-4 && (c.loop_count == 0 || since < c.anim.duration * c.loop_count as f32))
    }

    /// The pose at clip time `t` of `mode` (`None`: no clip for the mode).
    pub fn pose_at(&self, mode: u64, t: f32) -> Result<Option<Pose>, String> {
        let Some(c) = self.clips.get(&mode) else { return Ok(None) };
        d2r_animation::pose_original(&self.skeleton, &c.anim, t.clamp(0., c.anim.duration.max(0.))).map(Some).map_err(text)
    }

    /// The pose of `mode` `since` seconds after it started.
    pub fn pose(&self, mode: u64, since: f32) -> Result<Option<Pose>, String> {
        match self.clip_time(mode, since) {
            Some((_, t)) => self.pose_at(mode, t),
            None => Ok(None),
        }
    }

    /// The single matrix of a model whose every mesh is rigid on one bone (raw vertex units: the bone's skin
    /// conjugated by the mesh vertex scale, as [`skin_rows`] applies it). `None` otherwise.
    pub fn rigid_matrix(&self, model: &str, pose: &Pose) -> Option<Matrix> {
        let meshes = self.models.get(model)?;
        let first = meshes.first()?;
        let Bind::Rigid(bone) = first.bind else { return None };
        let scale = gr2_skin_scale(first.vertex_scale);
        if !meshes.iter().all(|m| m.bind == Bind::Rigid(bone) && gr2_skin_scale(m.vertex_scale) == scale) {
            return None;
        }
        let s = pose.skin.get(bone)?;
        if (scale - 1.).abs() < 1e-6 {
            return Some(*s);
        }
        let d = |k: f32| [k, 0., 0., 0., 0., k, 0., 0., 0., 0., k, 0., 0., 0., 0., 1.];
        Some(d2r_animation::multiply(&d2r_animation::multiply(&d(scale), s), &d(1. / scale)))
    }

    /// Posed raw20 rows of every bound mesh of `model` (rigid: one weight on its bone; skinned: the original blend).
    pub fn rows(&self, model: &str, pose: &Pose) -> Result<Vec<(String, Vec<u8>)>, String> {
        let Some(meshes) = self.models.get(model) else { return Ok(vec![]) };
        let mut out = vec![];
        for m in meshes {
            let scale = gr2_skin_scale(m.vertex_scale);
            let posed = match &m.bind {
                Bind::Static => continue,
                Bind::Rigid(b) => {
                    let skin = *pose.skin.get(*b).ok_or("rigid bone outside the pose")?;
                    let one = vec![([0u32; 4], [1., 0., 0., 0.]); m.weights().len()];
                    skin_rows(&m.raw, &one, &[skin], scale)
                }
                Bind::Skinned(palette) => {
                    let skins: Vec<Matrix> = palette.iter().map(|&j| pose.skin[j as usize]).collect();
                    skin_rows(&m.raw, m.weights(), &skins, scale)
                }
            }
            .map_err(|e| format!("{model} {}: {e}", m.name))?;
            out.push((m.name.clone(), posed.bytes));
        }
        Ok(out)
    }

    /// Byte-identical fast path of [`Self::rows`] using pre-decoded bind-pose vertices
    /// (`PreparedSkinVertex`) and pre-built rigid weights (zero per-frame `one` allocation, zero raw20 re-decode).
    pub fn rows_fast(&self, model: &str, pose: &Pose) -> Result<Vec<(String, Vec<u8>)>, String> {
        let Some(meshes) = self.models.get(model) else { return Ok(vec![]) };
        let mut out = Vec::with_capacity(meshes.len());
        let mut posed_scratch = Vec::new();
        for m in meshes {
            let scale = gr2_skin_scale(m.vertex_scale);
            let Some((prep_scale, prepared)) = m.prepared.as_ref() else {
                if matches!(m.bind, Bind::Static) {
                    continue;
                }
                return self.rows(model, pose);
            };
            if (*prep_scale - scale).abs() > 1e-6 {
                return self.rows(model, pose);
            }
            let mut bytes = Vec::with_capacity(prepared.verts.len() * 20);
            match &m.bind {
                Bind::Static => continue,
                Bind::Rigid(b) => {
                    let skin = *pose.skin.get(*b).ok_or("rigid bone outside the pose")?;
                    skin_prepared_into(&prepared.verts, &prepared.weights, &[skin], scale, &mut posed_scratch, &mut bytes)
                }
                Bind::Skinned(palette) => {
                    let skins: Vec<Matrix> = palette.iter().map(|&j| pose.skin[j as usize]).collect();
                    skin_prepared_into(&prepared.verts, &prepared.weights, &skins, scale, &mut posed_scratch, &mut bytes)
                }
            }
            .map_err(|e| format!("{model} {}: {e}", m.name))?;
            out.push((m.name.clone(), bytes));
        }
        Ok(out)
    }

    pub fn skin_meshes(&self, model: &str, pose: &Pose) -> Result<Option<Vec<SkinMesh<'_>>>, String> {
        let Some(meshes) = self.models.get(model) else { return Ok(Some(vec![])) };
        let mut out = Vec::with_capacity(meshes.len());
        for m in meshes {
            let skins = match &m.bind {
                Bind::Static => continue,
                Bind::Rigid(b) => vec![*pose.skin.get(*b).ok_or("rigid bone outside the pose")?],
                Bind::Skinned(palette) => palette.iter().map(|&j| pose.skin[j as usize]).collect(),
            };
            let scale = gr2_skin_scale(m.vertex_scale);
            let Some((_, source)) = m.prepared.as_ref().filter(|(s, _)| (s - scale).abs() <= 1e-6) else { return Ok(None) };
            out.push(SkinMesh { name: &m.name, verts: &source.verts, weights: &source.weights, skins, source: Some(source) });
        }
        Ok(Some(out))
    }

    /// The draw of `model` for `pose` ([`Draw`]).
    pub fn draw(&self, model: &str, pose: &Pose) -> Result<Draw, String> {
        let Some(meshes) = self.models.get(model) else { return Ok(Draw::Static) };
        if meshes.iter().all(|m| m.bind == Bind::Static) {
            return Ok(Draw::Static);
        }
        if let Some(m) = self.rigid_matrix(model, pose) {
            return Ok(Draw::Matrix(m));
        }
        self.rows(model, pose).map(Draw::Rows)
    }

    /// Whether `model` needs per-model rows ([`Draw::Rows`]) rather than an instance matrix.
    pub fn needs_rows(&self, model: &str) -> bool {
        let Some(meshes) = self.models.get(model) else { return false };
        let first = meshes.first().map(|m| (m.bind.clone(), m.vertex_scale));
        let one_bone = matches!(&first, Some((Bind::Rigid(_), _))) && meshes.iter().all(|m| Some((m.bind.clone(), m.vertex_scale)) == first);
        !one_bone && meshes.iter().any(|m| m.bind != Bind::Static)
    }
}

pub fn max_diff(a: &Matrix, b: &Matrix) -> f32 {
    a.iter().zip(b).fold(0f32, |m, (x, y)| m.max((x - y).abs()))
}

/// Per-instance clip clock of a host: the mode it shows and when that mode started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModeClock {
    pub mode: u64,
    pub since: f64,
}

impl ModeClock {
    /// The clock after the host saw `mode` at `now` (seconds): restarted on a mode change.
    pub fn observe(prev: Option<Self>, mode: u64, now: f64) -> Self {
        match prev {
            Some(p) if p.mode == mode => p,
            _ => Self { mode, since: now },
        }
    }
    pub fn elapsed(&self, now: f64) -> f32 {
        (now - self.since).max(0.) as f32
    }
}

#[cfg(test)]
#[path = "object_anim_tests.rs"]
mod tests;
