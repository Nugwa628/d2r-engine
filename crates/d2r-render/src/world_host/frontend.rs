//! The 3D stages of the realm screens (character create, character select) in the world host.
//!
//! One [`Scene`] and one generated [`Source`] carry every stage: character create (`charactercreate.json`, the
//! `charactercreatepanelhd` Camera3D and its seven HDCharacterSelector heroes) and the five character-select acts
//! (`frontendact2.json`, the `mainmenupanelhd` act Camera3D / PlayerMover pairs, grouped as the ES viewer's Bestiary
//! Cinematic stage groups them). A stage is one window of its own generated piece; the frame draws that window only,
//! from the stage's fixed Camera3D. The heroes are [`PlayerActor`]s staged like the connected hero, with the
//! held items of [`crate::frontend_hero`] on their sockets ([`FrontendHeroes`]).
//!
//! Source data and rules:
//! - model placements, prefab recursion (eight levels), LOD selection and the act grouping are the Bestiary
//!   Cinematic stage's (`bestiary_cinematic_source`), including the captured Act II LOD1 paving and entrance;
//! - window terrain is the cinematic's empty-stamp terrain-cache compute over the preset's biome base, with the
//!   Camera3D `visDataPath` as the base packet profile;
//! - camera: `Mat4::look_to_rh(eye, forward(yaw, pitch))`, infinite reverse-Z with the 10 HD near plane and the
//!   Camera3D vertical FOV, as the cinematic's Camera3DWidget values, reflected in z to the host's
//!   left-handed form (`host_camera`); Act II uses the cinematic's 8 HD depth clip;
//! - VFX and lights: the preset entities' components, owned by the stage window (`offsetWorld`), through the
//!   piece VFX and camp light paths of the world host.
//!
//! HOST POLICY (layout only, no rendering value): stage `s` is piece `1 + 3s` (its neighbours are empty), its window
//! is the piece's 16-tile column `kx` (chosen so the stage content lies inside the neighbour strip) and row 16, and
//! the whole stage (camera, heroes, models, lights, effects) is translated by one whole-tile offset `T`. The
//! window sits where the cinematic puts it relative to the content: preset key (0, 0) for Acts I to IV, (-16, -128)
//! for Act V.
//!
//! HYPOTHESIS:
//! - character create: the window is centred on the heroes (the cinematic has no create stage); the empty-stamp
//!   ring under it is the biome base terrain (`UI_CharacterSelectScreen` has terrain layers), read by the
//!   window's images only. The preset's one TerrainStamp component (`town_cobblestone05_snowpuddle01`) is not
//!   applied: the window has no terrain mesh to stamp, and how the original uses it there is UNRESOLVED;
//! - hero yaw: the screens' `yawDegrees` as the facing direction (sin, cos) of the cinematic PlayerMover.
//!
//! - hero light category: the heroes are lit as plain units, with the model's own mask and directional set 0. The
//!   player set 1 carries the create profile's `player_fill_light` at power 50 and lit them 2 to 3 times brighter
//!   than the retail capture 02 (runs 22 and 23). Without it, run 24 came within about 1.3 times. Which unit
//!   category the original front-end heroes have is not traced (`D2R_FE_PLAYER_LIGHT=1` restores the player
//!   set).
//!
//! UNRESOLVED / WITHHELD:
//! - spot lights (the camp light path carries points only, as everywhere in the host);
//! - hero shadow casters (only the host's player actor casts);
//! - articulated held items (bows, crossbows) draw unposed; the create heroes hold rigid items only;
//! - unit light: the cinematic stage has none. This host needs the record (its Foliage pair is sealed with the
//!   player unit light record), so it stands 10 000 HD below the stage, out of reach (HOST POLICY). Whether the
//!   front-end player unit carries a unit light in the original is UNRESOLVED.
//! - the character create ground: `charactercreate.json` has no TerrainMaterial model and no room ground, so the
//!   window's terrain mesh is empty (the packet readers' `empty_terrain`, realm HOOKs; admitted only when
//!   no placement made a TerrainMaterial surface). Its ground is the preset's Standard `ui_groundplane` models; the
//!   window keeps its bank and images, draws no terrain and is draw-tested by its tile square
//!   ([`empty_terrain_bounds`]). Whether the original draws any terrain there is UNRESOLVED.

pub mod fx;
pub mod hero_fx;
pub mod spot_shadow;
pub mod specs;
mod confirmed_worn;
mod necromancer_trophy;
pub mod vis;
pub mod isolate; // Sky and tower isolation cases (frontend-stage --isolate)
pub mod capture; // The lobby captures (hero alone, with alpha)
mod capture_schedule;
mod members; // The lobby figurines' member looks, loaded after the open
pub mod xr; // Harness-only VR hand layer, camera and fixed step

/// `D2R_FE_PLAYER_LIGHT=1`: the front-end heroes take the player light set (mask 5) as in GPU runs 21 to 23.
pub fn fe_player_light() -> bool {
    std::env::var("D2R_FE_PLAYER_LIGHT").is_ok_and(|v| v == "1")
}

/// Pose articulated/skinned held items (flails, bows, crossbows) on Character Select / Lobby via
/// `equip::skinned_item` instead of withholding them (`D2R_FE_SKINNED_ITEMS=0` restores withhold).
pub fn fe_skinned_items_on() -> bool {
    std::env::var("D2R_FE_SKINNED_ITEMS").map_or(true, |v| v.trim() != "0")
}

/// Apply the 11 statstring item color transform bytes (`colors: [u8; 11]`) to Character Select / Lobby
/// helms, held items and body armor via `equip::tint` (`D2R_FE_ITEM_TINT=0` disables tinting).
pub fn fe_item_tint_on() -> bool {
    std::env::var("D2R_FE_ITEM_TINT").map_or(true, |v| v.trim() != "0")
}

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{Mat4, Vec3};
use d2r_assets::source::{AssetSource, ExtractedFolder};
use d2r_map::bank_template;
use d2r_map::generation::assembled::AssembledPiece;
use d2r_map::generation::model_import::ModelRoots;
use d2r_map::generation::stream_source::{GeneratedWindow, StreamPacket, WindowKey};
use d2r_map::generation::terrain_cache::{self as tc, FloorLookup, SourceMasks, WindowStamps};
use d2r_map::generation::window_packets::{self as packets, BasePacket, SourceCatalog, WindowInputs, WindowScene};
use d2r_map::generation::window_producer::{TerrainCompute, endless_roots};
use serde_json::{Value, json};

use super::gameplay_nr;
use super::generated::Producer;
use super::scene::{Device, Scene, SceneArgs};
use super::source::Source;
use crate::frontend_hero::{CreateClips, FrontendHero, HeldItem};
use crate::map_actor::{ActorSet, MODEL_FORWARD, ModelInstances, PlayerActor, TerrainWindows, actor_world, facing_yaw};
use crate::map_environment::MapEnvironment;
use crate::map_pieces::PieceSource;
use crate::map_standard::{StandardPipeline, StandardWindow};
use crate::map_terrain::BankRing;
use crate::map_viewer::Class;
use crate::standard_rock_component::AuthoredFrame;

/// A window whose terrain mesh is empty
/// (`renderer_prep::empty_terrain`, the character-create stage) has no mesh extent; it is draw-tested by its
/// tile square (the catalogue row's bounds), so its bank stages the frame light and its Standard draws record.
/// A window with terrain keeps its mesh extent (unchanged).
pub fn empty_terrain_bounds(tw: &mut crate::map_terrain::TerrainWindow, src: &Source, key: &str) {
    if tw.generated_vertices() == 0 {
        if let Some(t) = src.tiles.iter().find(|t| t.key == key) {
            tw.bounds = t.bounds;
        }
    }
}

/// The cinematic's Act II LOD1 models (its captured Standard draws).
const ACT2_PAVING: &str = "data/hd/env/model/ui/ui_act2_vignette/ui_act2_vignette_terrain";
const ACT2_ENTRANCE: &str = "data/hd/env/model/ui/ui_act2_vignette/architecture/ui_entrance01";
/// The installed Camera3DWidget near plane in HD (cinematic `SOURCE_NEAR_HD`).
const NEAR_HD: f32 = 10.;
/// HOST POLICY: piece of stage `s` is `1 + PIECE_STRIDE * s`.
const PIECE_STRIDE: i64 = 3;
/// HOST POLICY: window row (tiles) of every stage. Window keys lie on the 16-tile owner grid of
/// `WindowScene` (a placement's owner is its `offsetWorld` div 160 times 16).
const WINDOW_Z_TILES: i64 = 16;
/// HOST POLICY: depth (HD) of the out-of-reach unit light record below a stage.
const UNIT_LIGHT_DEPTH: f32 = 10_000.;
/// Window edge in tiles.
const WINDOW_TILES: i64 = 16;
// The client host's start values (client), the catalogue sized to the stages.
const WORKERS: usize = 4;
const PRODUCERS: usize = 2;
const CACHE_MIB: u64 = 4096;
const PIN_MIB: u64 = 8192;
const GPU_WINDOWS: usize = 16;
const EVICT_AFTER: u64 = 30;
const UPLOAD_MIB: u64 = 48;
const UPLOAD_DEST_MIB: u64 = 16384;
const VRAM_HEADROOM_MIB: u64 = 512;
const UPLOAD_MS: f64 = 8.;
/// Bank slots per frame of the heroes' own ring (bodies and held items; AUTHORED host limit).
const HERO_RING_BANKS: u32 = 128;

/// A screen's Camera3D (degrees as installed).
#[derive(Clone, Debug)]
pub struct Camera {
    pub eye: [f32; 3],
    pub yaw_degrees: f32,
    pub pitch_degrees: f32,
    pub fov_degrees: f32,
    /// `visDataPath` (the base packet profile and the stage environment, `vis`).
    pub vis: String,
    /// `iblDataPath` (compared with the biome cubemap, `vis`).
    pub ibl: String,
}

impl Camera {
    /// From the realm screens' parsed Camera3D.
    pub fn from_stage(c: &d2r_ui::frontend::stage3d::Camera3d) -> Self {
        Self { eye: c.position, yaw_degrees: c.yaw_degrees, pitch_degrees: c.pitch_degrees, fov_degrees: c.fov_degrees, vis: c.vis.clone(), ibl: c.ibl.clone() }
    }
    fn forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw_degrees.to_radians().sin_cos();
        let (sp, cp) = self.pitch_degrees.to_radians().sin_cos();
        Vec3::new(sy * cp, -sp, cy * cp)
    }
    /// The authored frame at `eye + t`, near plane `near`. The host takes the original left-handed matrices
    /// (w = z_view): the right-handed look-to and projection are reflected in z, as the cinematic's `host_camera`.
    fn frame(&self, t: [f32; 3], near: f32, seconds: f32) -> AuthoredFrame {
        let [w, h] = super::extent::scene_ext();
        let eye = Vec3::from_array(self.eye) + Vec3::from_array(t);
        let view = Mat4::look_to_rh(eye, self.forward(), Vec3::Y);
        let projection = Mat4::perspective_infinite_reverse_rh(self.fov_degrees.to_radians(), w as f32 / h as f32, near);
        let reflect = Mat4::from_scale(Vec3::new(1., 1., -1.));
        AuthoredFrame { width: w, height: h, seconds, view: (reflect * view).to_cols_array(), projection: (projection * reflect).to_cols_array() }
    }
}

/// A hero on a stage (preset coordinates).
#[derive(Clone, Debug)]
pub struct StageHero {
    pub hero: FrontendHero,
    pub at: [f32; 3],
    pub yaw_degrees: f32,
}

/// One camera stage to open.
#[derive(Clone, Debug)]
pub struct StageSpec {
    pub name: String,
    /// The env preset (`charactercreate.json` or `frontendact2.json`).
    pub preset: String,
    /// The select act (1..=5) of `frontendact2.json`; None takes every preset entity (character create).
    pub act: Option<u8>,
    /// The five act camera eyes (the cinematic's nearest-camera grouping); empty for character create.
    pub act_eyes: Vec<[f32; 3]>,
    pub camera: Camera,
    pub heroes: Vec<StageHero>,
    /// A stage of this biome alone (the lobby's `ui_lobby.json`): no env preset is read (`preset` is the source
    /// label), and its window holds no placement, so it draws no terrain and no Standard model.
    pub biome: Option<String>,
    /// A capture stage (`isCaptureCamera`): view n is seen from the camera eye + n x this offset
    /// ([`FrontendScene::capture`]).
    pub capture_offset: Option<[f32; 3]>,
    /// A capture stage's views (0..8): where a Lobby look stands ([`FrontendScene::lobby_member`]).
    pub loaders: Vec<CaptureLoader>,
}

/// A capture view's hero loader (`stage3d::Capture`, preset coordinates).
#[derive(Clone, Debug)]
pub struct CaptureLoader {
    pub view: u32,
    pub at: [f32; 3],
    pub yaw_degrees: f32,
    /// The loader's default class (`stage3d::CLASSES` index).
    pub class: Option<u8>,
}

type DetailPlaces = Arc<std::sync::OnceLock<Vec<packets::water_materials::ForwardPlace>>>;

/// Source rows come from the same translated WindowScene that generated this key's bank.
pub(super) struct StageDetail {
    pub key: String,
    pub places: DetailPlaces,
    pub bound: Option<crate::map_detail_normal::DetailNormalPass>,
    /// The pass's source part, prepared on a thread from the open on (`detail_ahead`).
    pub prepared: Option<DetailAhead>,
}

/// The result of [`detail_ahead`] and the milliseconds its load took.
pub(super) type DetailAhead = std::thread::JoinHandle<(Result<Option<crate::map_detail_normal::PreparedDetailNormal>, String>, f64)>;

/// The Act I DetailNormal pass's program, pipeline, models and textures on a thread, begun at the
/// open. They were loaded on the frame thread when the stage's Standard models were bound: 90 to 107 ms of the
/// frame that binds the shown Act I stage (GPU result). Only the binding to that window's donor stays in that
/// frame. `D2R_FE_DETAIL_AHEAD=0`: loaded at the bind, as before.
/// Re-warm Act I `DetailNormalPass` off the frame thread when evicted
/// on stage switch (Act I -> Act II -> Act I) so Act I reentry binds all 32 cliff sections without a frame-thread
/// decode hitch. Off switch: `D2R_FE_DETAIL_REUSE=0`.
pub(super) fn detail_reuse_on() -> bool {
    std::env::var("D2R_FE_DETAIL_REUSE").map_or(true, |v| v.trim() != "0")
}

pub(super) fn detail_ahead(root: PathBuf, device: wgpu::Device, queue: wgpu::Queue, places: DetailPlaces) -> Option<DetailAhead> {
    if std::env::var("D2R_FE_DETAIL_AHEAD").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    std::thread::Builder::new()
        .name("fe detail normal 1204".into())
        .spawn(move || {
            // The placement list arrives with the window's generation, on another thread.
            let until = Instant::now() + Duration::from_secs(WARM_CAP_S);
            let list = loop {
                if let Some(list) = places.get() {
                    break list.clone();
                }
                if Arc::strong_count(&places) == 1 || Instant::now() >= until {
                    return (Err("the placement list did not arrive".to_string()), 0.);
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            let began = Instant::now();
            let prepared = crate::map_detail_normal::PreparedDetailNormal::load(&root, &device, &queue, list).map_err(|e| e.to_string());
            (prepared, began.elapsed().as_secs_f64() * 1e3)
        })
        .ok()
}

/// An opened stage.
struct StageState {
    name: String,
    act: Option<u8>,
    piece: i64,
    key: WindowKey,
    /// Whole-tile stage translation (HD).
    t: [f32; 3],
    /// Near plane (HD).
    near: f32,
    camera: Camera,
    /// Stage focus (first hero, translated).
    focus: [f32; 3],
    assembly: Arc<AssembledPiece>,
    detail_places: Option<DetailPlaces>,
    base: Arc<BasePacket>,
    compute_input: Vec<u8>,
    counts: [usize; 3],
    /// A biome-only stage ([`StageSpec::biome`]): resident without bound models.
    empty: bool,
    capture_offset: Option<[f32; 3]>,
    loaders: Vec<CaptureLoader>,
}

fn read(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), path).map_err(|e| format!("{path}: {e}"))
}

fn definition(root: &Path, path: &str) -> Result<Value, String> {
    let bytes = read(root, path)?;
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).map_err(|e| format!("{path}: {e}"))
}

fn component<'a>(entity: &'a Value, name: &str) -> Option<&'a Value> {
    entity["components"].as_array()?.iter().find(|c| c["type"] == name)
}

fn number(v: &Value) -> Result<f32, String> {
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite()).ok_or_else(|| "invalid preset number".into())
}

/// Shared parsed JSON cache for front-end preset/prefab definitions across parallel stage builds.
type PrefabCache = std::sync::Mutex<std::collections::HashMap<String, Arc<Value>>>;

fn fe_compute_ahead_on() -> bool {
    fe_switch_on(std::env::var("D2R_FE_COMPUTE_AHEAD").ok().as_deref())
}

fn fe_stage_collect_fast_on() -> bool {
    fe_switch_on(std::env::var("D2R_FE_STAGE_COLLECT_FAST").ok().as_deref())
}

fn fe_share_inputs_on() -> bool {
    fe_switch_on(std::env::var("D2R_FE_SHARE_INPUTS").ok().as_deref())
}

/// One result per open. The first seed window loads the shared inputs while the host
/// builds the scene from the window keys. Stopping before production does no input I/O.
/// A failed load is terminal for every window, never a retry on another worker.
fn stage_inputs<T>(
    shared: bool, defer: bool, load: impl FnOnce() -> Result<T, String>,
) -> Result<impl Fn() -> Result<Option<Arc<T>>, String>, String> {
    let inputs = shared.then(|| std::sync::LazyLock::new(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(load))
            .unwrap_or_else(|_| Err("realm inputs thread panicked".into()))
            .map(Arc::new)
    }));
    let get = move || inputs.as_ref().map(|value| (**value).clone()).transpose();
    if !defer { let _ = get()?; }
    Ok(get)
}

fn fe_prepared_overlap_on() -> bool {
    fe_switch_on(std::env::var("D2R_FE_PREPARED_AHEAD").ok().as_deref())
}

fn fe_poll_source_early_on() -> bool {
    fe_switch_on(std::env::var("D2R_FE_POLL_SOURCE_EARLY").ok().as_deref())
}

/// Stage particle prewarm reads `resolve-wgsl` only in `MapParticlesGpu::prepare_core`, which
/// waits on `Scene::new_on` handing over `(device, queue)` strictly after the prepared barrier.
/// Its CPU catalogue phase is independent of `prepared::start_host` unless Blood Moor bundles are
/// forced on with direct PVM disabled.
fn stage_prewarm_before_prepared_ok(map_particles_env: Option<&str>, core_direct_pvm: bool) -> bool {
    core_direct_pvm || map_particles_env.map(str::trim) != Some("1")
}

/// Runs `prepared` on a scoped worker alongside `independent`, then deterministically joins
/// `prepared` before returning so prepared consumers never observe a partial install and the
/// scoped worker cannot leak on an early error. Returns `(prepared_result, wait_ms, independent)`.
fn overlap_with_prepared<T, P, F, G>(overlap: bool, prepared: F, independent: G) -> Result<(P, f64, T), String>
where
    P: Send,
    F: FnOnce() -> Result<P, String> + Send,
    G: FnOnce() -> Result<T, String>,
{
    if !overlap {
        let p = prepared()?;
        let t = independent()?;
        return Ok((p, 0.0, t));
    }
    std::thread::scope(|s| {
        let job = std::thread::Builder::new()
            .name("realm prepared host".into())
            .stack_size(64 << 20)
            .spawn_scoped(s, prepared)
            .map_err(|e| format!("realm prepared host thread: {e}"))?;
        let t = independent()?;
        let t_wait = Instant::now();
        let p = job.join().unwrap_or_else(|_| Err("realm prepared host thread panicked".into()))?;
        Ok((p, t_wait.elapsed().as_secs_f64() * 1e3, t))
    })
}

/// Whether a front-end stage uses the Skin152 spot-shadow receiver (`t40`/`s6` depth comparisons
/// for shadow-casting stage spotlights). Character Create (`charactercreate.json`: three
/// `shadowCaster` cool-blue fill/rim spots hitting the standing heroes) and Act I Character Select
/// (`frontendact2.json` Act I) both render into `t40` via `SpotShadows`.
pub(super) fn stage_uses_skin_spots(act: Option<u8>, empty: bool) -> bool {
    act == Some(1) || (act.is_none() && !empty)
}

/// `D2R_FE_DISPLAY_PROFILE=0`: skip syncing the display grading LUT and bloom constants when
/// switching front-end stages (diagnostic toggle, default on).
fn fe_display_profile_on() -> bool {
    fe_switch_on(std::env::var("D2R_FE_DISPLAY_PROFILE").ok().as_deref())
}

fn fe_switch_on(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn definition_cached(root: &Path, path: &str, cache: Option<&PrefabCache>) -> Result<Arc<Value>, String> {
    if let Some(c) = cache
        && let Ok(guard) = c.lock()
        && let Some(hit) = guard.get(path)
    {
        return Ok(hit.clone());
    }
    let parsed = Arc::new(definition(root, path)?);
    if let Some(c) = cache
        && let Ok(mut guard) = c.lock()
    {
        return Ok(guard.entry(path.to_owned()).or_insert_with(|| parsed.clone()).clone());
    }
    Ok(parsed)
}

/// Shift a single-pass `collect(..., [0.; 3], [0; 3])` output in-place to translation `t` and window `offset`.
/// Exact equivalent of re-running `collect(root, spec, preset, t, offset)` without re-walking or re-reading prefabs.
fn shift_collected(c: &mut Collect<'_>, preset: &str, t: [f32; 3], offset: [i64; 3]) {
    let owner = json!({"entity": "realm stage origin", "source": preset, "transform": {
        "position": {"x": t[0] - offset[0] as f32, "y": t[1], "z": t[2] - offset[2] as f32},
        "orientation": {"x": 0, "y": 0, "z": 0, "w": 1}, "scale": {"x": 1, "y": 1, "z": 1}}});
    let off_val = json!(offset);
    for row in c.placements.iter_mut().chain(c.entities.iter_mut()) {
        row["offsetWorld"] = off_val.clone();
        if let Some(chain) = row["transformChain"].as_array_mut()
            && !chain.is_empty()
        {
            chain[0] = owner.clone();
        }
    }
    c.offset = offset;
}

/// Preset placements of one stage (the cinematic's `Collection`, plus the light and VFX entity rows).
struct Collect<'a> {
    root: &'a Path,
    preset: &'a str,
    act: Option<u8>,
    offset: [i64; 3],
    placements: Vec<Value>,
    entities: Vec<Value>,
    /// World x range of the placed content (preset coordinates).
    x: [f32; 2],
    prefabs: Option<&'a PrefabCache>,
}

impl Collect<'_> {
    fn visit(&mut self, entity: &Value, parent: Mat4, chain: &mut Vec<Value>, depth: usize) -> Result<(), String> {
        if depth > 8 {
            return Err("front-end prefab chain exceeds eight levels".into());
        }
        let name = entity["name"].as_str().filter(|s| !s.is_empty()).ok_or("front-end entity without name")?;
        let t = component(entity, "TransformDefinitionComponent").ok_or_else(|| format!("{name}: no source transform"))?;
        let rows = d2r_map::generation::stamps::transform_matrix(t).map_err(|e| e.to_string())?;
        let world = parent * Mat4::from_cols_array_2d(&rows);
        let p = world.w_axis;
        self.x = [self.x[0].min(p.x), self.x[1].max(p.x)];
        chain.push(json!({"entity": name, "transform": t}));
        if let Some(model) = component(entity, "ModelDefinitionComponent") {
            let logical = model["filename"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| format!("{name}: model filename"))?.to_ascii_lowercase();
            let stem = logical.strip_suffix(".model").ok_or_else(|| format!("invalid front-end model: {logical}"))?;
            let lod = u8::from(self.act == Some(2) && matches!(stem, ACT2_PAVING | ACT2_ENTRANCE));
            let selected = if lod == 0 && !logical.ends_with("/ui_skybox/act4_sky.model") { d2r_map::model_detail::selected(&logical) } else { None };
            let resolved = selected.unwrap_or_else(|| format!("{stem}_lod{lod}.model"));
            // HOST POLICY: a window-owned row (offsetWorld, no preset anchor) carries the assembler's window-owned kind
            // `cluster`. The piece's reflective-plane collector refuses rows of no kind; the select act preset holds plane
            // models, and the refused piece dropped every effect of the stage window (GPU runs 30 and 32: 0 particle
            // instances). The kind changes no transform (only `preset` adds an anchor).
            self.placements.push(json!({"resolvedModel": resolved, "model": model, "offsetWorld": self.offset,
                "transformChain": chain, "components": entity["components"], "placement": PLACEMENT.clone()}));
        }
        let placed = ["PointLightDefinitionComponent", "SpotLightDefinitionComponent", "VfxDefinitionComponent"];
        if placed.iter().any(|k| component(entity, k).is_some()) {
            // Window-owned (offsetWorld), not a "preset" placement: no preset anchor is added.
            self.entities.push(json!({"entity": name, "id": entity["id"], "source": self.preset, "transformChain": chain,
                "components": entity["components"], "offsetWorld": self.offset}));
        }
        if let Some(prefab) = component(entity, "PrefabPlacementDefinitionComponent") {
            let filename = prefab["prefab"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| format!("{name}: prefab"))?;
            let source = definition_cached(self.root, filename, self.prefabs)?;
            match source["entities"].as_array() {
                Some(children) => {
                    for child in children {
                        self.visit(child, world, chain, depth + 1)?;
                    }
                }
                None => self.visit(&source, world, chain, depth + 1)?,
            }
        }
        chain.pop();
        Ok(())
    }
}

/// The `.particles` programs of the stage's VFX entity rows (lowercase).
fn vfx_programs(entities: &[Value]) -> Vec<String> {
    entities
        .iter()
        .filter_map(|e| component(e, "VfxDefinitionComponent")?["filename"].as_str().map(str::to_ascii_lowercase))
        .collect()
}

/// The `placement` provenance of a stage model row (window-owned, see `Collect::visit`).
static PLACEMENT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| json!({"kind": "cluster", "source": "realm front-end stage preset"}));

/// The cinematic's act of a `frontendact2.json` top-level entity.
fn act_group(entity: &Value, eyes: &[[f32; 3]]) -> Result<u8, String> {
    if component(entity, "TerrainDefinitionComponent").is_some() {
        return Ok(0); // every act
    }
    match entity["name"].as_str() {
        Some("terrain_act1_path01_01") => return Ok(1),
        Some("act5_frontend_terrain_02") => return Ok(5),
        _ => {}
    }
    let z = number(&component(entity, "TransformDefinitionComponent").ok_or("no transform")?["position"]["z"])?;
    let nearest = eyes.iter().enumerate().min_by(|(_, a), (_, b)| (a[2] - z).abs().total_cmp(&(b[2] - z).abs())).ok_or("no act cameras")?.0;
    Ok(1 + nearest as u8)
}

/// The stage's model placements and entity rows at translation `t` in window `offset` (HD).
fn collect<'a>(root: &'a Path, spec: &'a StageSpec, preset: &'a Value, t: [f32; 3], offset: [i64; 3], prefabs: Option<&'a PrefabCache>) -> Result<Collect<'a>, String> {
    let owner = json!({"entity": "realm stage origin", "source": spec.preset, "transform": {
        "position": {"x": t[0] - offset[0] as f32, "y": t[1], "z": t[2] - offset[2] as f32},
        "orientation": {"x": 0, "y": 0, "z": 0, "w": 1}, "scale": {"x": 1, "y": 1, "z": 1}}});
    let mut c = Collect { root, preset: &spec.preset, act: spec.act, offset, placements: vec![], entities: vec![], x: [f32::MAX, f32::MIN], prefabs };
    for entity in preset["entities"].as_array().ok_or("front-end preset has no entities")? {
        if component(entity, "TransformDefinitionComponent").is_none() {
            continue; // frontendact2 has one entity without a transform (no placement)
        }
        if let Some(act) = spec.act {
            let group = act_group(entity, &spec.act_eyes)?;
            if group != 0 && group != act {
                continue;
            }
        }
        c.visit(entity, Mat4::IDENTITY, &mut vec![owner.clone()], 0)?;
    }
    Ok(c)
}

impl StageState {
    fn build(root: &Path, index: usize, spec: &StageSpec, terrain_bases: &d2r_map::terrain_packet::BiomeBases) -> Result<Self, String> {
        Self::build_with_cache(root, index, spec, terrain_bases, None)
    }

    fn build_with_cache(root: &Path, index: usize, spec: &StageSpec, terrain_bases: &d2r_map::terrain_packet::BiomeBases, prefabs: Option<&PrefabCache>) -> Result<Self, String> {
        let piece = 1 + PIECE_STRIDE * index as i64;
        let fast_collect = fe_stage_collect_fast_on();
        let active_cache = fast_collect.then_some(prefabs).flatten();
        let (preset, biome) = match &spec.biome {
            Some(b) => (Arc::new(json!({"entities": []})), b.clone()),
            None => {
                let p = definition_cached(root, &spec.preset, active_cache)?;
                let b = p["biomeFilename"].as_str().filter(|s| !s.is_empty()).ok_or("front-end preset has no biome")?.to_owned();
                (p, b)
            }
        };
        // The window relative to the content: the cinematic's keys for the acts, the heroes for character create.
        let content_key: [i64; 2] = match spec.act {
            Some(5) => [-16, -128],
            Some(_) => [0, 0],
            None => {
                let n = spec.heroes.len().max(1) as f32;
                let c = spec.heroes.iter().fold([0f32; 2], |c, h| [c[0] + h.at[0] / n, c[1] + h.at[2] / n]);
                [(c[0] / 10.).floor() as i64 - WINDOW_TILES / 2, (c[1] / 10.).floor() as i64 - WINDOW_TILES / 2]
            }
        };
        // First pass in preset coordinates gives the content x range (kx below); with
        // D2R_FE_STAGE_COLLECT_FAST=1 (default) the collected rows are shifted in-place to the
        // final translation instead of re-reading and re-parsing every prefab JSON a second time.
        let mut probe = collect(root, spec, &preset, [0.; 3], [0; 3], active_cache)?;
        // a biome-only stage has no content: the heroes' and the camera's x range stands in
        let [lo, hi] = if probe.x[0] <= probe.x[1] {
            probe.x
        } else {
            spec.heroes.iter().fold([spec.camera.eye[0]; 2], |r, h| [r[0].min(h.at[0]), r[1].max(h.at[0])])
        };
        let kx = ((32. - (lo + hi) / 20. + content_key[0] as f32) / WINDOW_TILES as f32).round().clamp(0., (64 / WINDOW_TILES - 1) as f32) as i64
            * WINDOW_TILES;
        let key = WindowKey { x: 64 * piece + kx, z: WINDOW_Z_TILES };
        let t = [((key.x - content_key[0]) * 10) as f32, 0., ((key.z - content_key[1]) * 10) as f32];
        let (a, b) = (((piece - 1) * 640) as f32, ((piece + 2) * 640) as f32);
        if !(lo + t[0] > a && hi + t[0] < b) {
            return Err(format!("{}: content x [{lo}, {hi}] + {} leaves the neighbour strip of piece {piece}", spec.name, t[0]));
        }
        let offset = [key.x * 10, 0, key.z * 10];
        let c = if fast_collect {
            shift_collected(&mut probe, &spec.preset, t, offset);
            probe
        } else {
            collect(root, spec, &preset, t, offset, None)?
        };
        let focus = spec.heroes.first().map_or(spec.camera.eye, |h| h.at);
        let focus = [focus[0] + t[0], focus[1] + t[1], focus[2] + t[2]];
        let eye = [spec.camera.eye[0] + t[0], spec.camera.eye[2] + t[2]];
        // Area cells of the stage biome (HOST POLICY): the window, the focus and the camera, inside the piece.
        let cell = |x: f32, z: f32| [(x / 80.).floor() as i32, (z / 80.).floor() as i32];
        let mut cells = BTreeSet::new();
        for cx in (offset[0] / 80)..=((offset[0] + WINDOW_TILES * 10 - 1) / 80) {
            for cz in (offset[2] / 80)..=((offset[2] + WINDOW_TILES * 10 - 1) / 80) {
                cells.insert([cx as i32, cz as i32]);
            }
        }
        cells.insert(cell(focus[0], focus[2]));
        cells.insert(cell(eye[0], eye[1]));
        let span = (piece as i32 * 8)..(piece as i32 * 8 + 8);
        let owner = json!({"entity": "realm stage origin", "source": spec.preset, "transform": {
            "position": {"x": t[0] - offset[0] as f32, "y": 0, "z": t[2] - offset[2] as f32},
            "orientation": {"x": 0, "y": 0, "z": 0, "w": 1}, "scale": {"x": 1, "y": 1, "z": 1}}});
        let mut entities = c.entities;
        crate::stage_policy::add_programs(vfx_programs(&entities));
        for [cx, cz] in cells.into_iter().filter(|c| span.contains(&c[0])) {
            entities.push(json!({"entity": "realm stage cell", "source": spec.preset, "transformChain": [owner.clone()],
                "components": [], "offsetWorld": offset, "placement": {"kind": "preset", "cell": [cx, cz]}}));
        }
        let counts = [c.placements.len(), entities.len(), 0];
        let assembly = AssembledPiece::from_json(&json!({"placements": c.placements, "entities": entities, "units": [],
            "biomes": [{"source": spec.preset, "biomeFilename": biome, "perTileBiomeOverrides": []}]}))?;
        // Terrain: the cinematic's empty-stamp compute input over the biome base.
        let stem = biome.rsplit('/').next().and_then(|s| s.strip_suffix(".json")).ok_or("front-end biome path")?;
        let packet = bank_template::base_packet(&mut |path| read(root, path).map_err(bank_template::Error), &biome, &spec.camera.vis).map_err(|e| e.to_string())?;
        let base = Arc::new(BasePacket::from_parts(packet.cb, packet.globals, packet.count).map_err(|e| e.to_string())?);
        let terrain_base = terrain_bases.get_on_demand(stem).map_err(|e| e.to_string())?;
        let stamps = WindowStamps { offset: [key.x, key.z], grid: Arc::from(vec![0u8; tc::TILE_COUNT * tc::STAMP_RECORD_BYTES]), used: vec![] };
        let ring = tc::build_ring_packet(&terrain_base, [0, 0], &stamps, &FloorLookup::new(), &SourceMasks::new(endless_roots(root).map_err(|e| e.to_string())?))
            .map_err(|e| e.to_string())?;
        let mut compute_input = Vec::new();
        ring.write_to(&mut compute_input).map_err(|e| e.to_string())?;
        println!("realm stage {} piece {piece} window {key}: {} models, {} effect/light/cell rows, translation {:?}", spec.name, counts[0], counts[1], t);
        // The cinematic's Act II depth clip: near 8 HD for the paving that starts at 9.27 HD (`presentation_camera`).
        let near = if spec.act == Some(2) { 8. } else { NEAR_HD };
        Ok(Self { name: spec.name.clone(), act: spec.act, piece, key, t, near, camera: spec.camera.clone(), focus, assembly: Arc::new(assembly), base, compute_input, counts,
            detail_places: (spec.act == Some(1)).then(DetailPlaces::default),
            empty: spec.biome.is_some(), capture_offset: spec.capture_offset, loaders: spec.loaders.clone() })
    }

    fn produce(&self, root: &Path, compute: &dyn TerrainCompute, shared: Option<(&WindowInputs, &Arc<SourceCatalog>)>) -> Result<GeneratedWindow<StreamPacket>, String> {
        let mut inputs = match shared {
            Some((base_inputs, _)) => base_inputs.clone(),
            None => WindowInputs::endless(root).map_err(|e| e.to_string())?,
        };
        inputs.base = self.base.clone();
        let catalog = match shared {
            Some((_, cat)) => cat.clone(),
            None => Arc::new(SourceCatalog::import_only(root, [0.; 3], ModelRoots::endless(root))),
        };
        let scene = WindowScene::from_pieces(catalog, &[&*self.assembly])
            .map_err(|e| e.to_string())?;
        let ring = compute.compute(&self.compute_input).map_err(|e| e.to_string())?;
        let data = packets::prepare_generated_stream_window(&inputs, &scene, [self.key.x as i32, self.key.z as i32], &ring).map_err(|e| e.to_string())?;
        // Character create has no TerrainMaterial model: its ground is UNRESOLVED (module docs), so only the
        // Standard draws are required. The empty terrain mesh is admitted only when no candidate placement of the
        // window made a TerrainMaterial surface (the packet readers' `empty_terrain`).
        let surfaces = scene.terrain_counts().1;
        // a biome-only stage (the lobby captures) has no Standard draw by design
        if (data.bank_stats.draws == 0 && !self.empty) || (data.terrain_triangles == 0 && surfaces != 0) {
            return Err(format!("front-end stage {} at {}: {} terrain triangles, {} Standard draws", self.name, self.key,
                data.terrain_triangles, data.bank_stats.draws));
        }
        println!("realm stage {} window {}: {} terrain triangles, {} Standard draws", self.name, self.key, data.terrain_triangles, data.bank_stats.draws);
        // The producer's runtime provenance (`window_producer`): the bank and foliage draw facts the host's shadow
        // casters read, and the packet ranges of the appended AlphaThreshold, grunge and stride-20 foliage draws.
        let draws = |r: &[d2r_map::generation::window_packets::packet::DrawReceipt]| r.iter().map(|d| json!({"source": d.source, "entity": d.entity,
            "part": d.part, "material": d.material, "shadowMask": d.shadow_mask, "lightMask": d.light_mask, "world": d.world, "technique": d.technique,
            "alphaThreshold": d.alpha_threshold})).collect::<Vec<_>>();
        let mut provenance = json!({"producer": "realm front-end stage", "stage": self.name, "piece": self.piece,
            "bankDraws": draws(&data.bank_stats.receipts), "foliageDraws": draws(&data.foliage_stats.receipts)});
        for (k, v) in [("alphaThresholdFirst", data.bank_stats.alpha_threshold_first), ("grungeFirst", data.bank_stats.grunge_first),
            ("foliage20First", data.foliage_stats.foliage20_first)] {
            if let Some(n) = v {
                provenance[k] = json!(n);
            }
        }
        if let Some(places) = &self.detail_places {
            places.get_or_init(|| packets::water_materials::forward_places(
                &scene, [[self.key.x as i32, self.key.z as i32]], crate::map_detail_normal::TECHNIQUE,
            ));
        }
        Ok(GeneratedWindow {
            key: self.key,
            bank: data.bank,
            foliage: data.foliage,
            grass_input: data.grass_input,
            grass_runtime: data.runtime_grass,
            source_wind: data.source_wind.into(),
            grass_input_label: None,
            provenance,
        })
    }
}

/// One hero slot of a stage.
struct Slot {
    look: usize,
    at: [f32; 3],
    yaw_degrees: f32,
    clip: String,
    selected: Option<CreateClips>,
    items: Vec<HeldItem>,
    /// Weapon family, playerclass row, state machine and pose state id for skinned held item posing.
    family: String,
    class_id: u32,
    states: Arc<Value>,
    state_id: Option<i64>,
    /// The 11 statstring item color transform bytes (`0xFF` = none).
    colors: [u8; 11],
    /// A capture stage's slot: its own actor over the look's shared set (`PlayerActor::new_shared`; meshes,
    /// clips and textures loaded once), so the views of one look keep their own place and clip time.
    own: Option<PlayerActor>,
    capture_clock: capture_schedule::CaptureClock,
    revision: u64,
}

/// The heroes of every stage: one actor per distinct look (entity and part variants) and one model set per held
/// item unit, shared by every stage that shows them (meshes, textures and clips loaded once).
pub struct FrontendHeroes {
    looks: Vec<(String, PlayerActor)>,
    act1_skin_looks: BTreeSet<usize>,
    items: BTreeMap<String, (ModelInstances, usize)>,
    /// CPU rigs for articulated/skinned held items (`equip::skinned_item`).
    item_rigs: BTreeMap<String, Vec<crate::weaponcast::ItemRig>>,
    /// Per-slot skinned and/or tinted item copies sharing immutable geometry/textures with `items`.
    copies: BTreeMap<String, (ModelInstances, usize, u64)>,
    /// Statstring item color pipelines (keys 112 / 104) and transform tables.
    tint: crate::equip::tint::Tint,
    /// Per-(stage, slot) armor-part body tint draws (key 104).
    body_tints: BTreeMap<(usize, usize), crate::equip::tint::BodyTints>,
    stages: Vec<Vec<Slot>>,
    /// The shown stage and hero (None: every hero of the stage).
    active: Option<(usize, Option<usize>)>,
    ring: Option<BankRing>,
    ring_frame: u64,
    /// (look, own actor's slot of the shown stage, slot index of the shown stage)
    staged_looks: Vec<(usize, Option<usize>, usize)>,
    staged_items: Vec<String>,
    /// Staged held-weapon keys eligible for the Warlock four-pass HDR weapon outline.
    staged_outline_items: Vec<String>,
    /// Authored Warlock model effects definition and current runtime state for staged outline weapons.
    warlock_outline_state: Option<(d2r_assets::warlock_effects::ModelEffects, d2r_assets::warlock_effects::RuntimeState)>,
    /// Bodies and item units staged in the last frame.
    pub drawn: [usize; 2],
    /// The chosen create hero (slot index of the shown stage): it plays its selected pose.
    pub chosen: Option<usize>,
    placed_chosen: Option<usize>,
    /// Looks whose device state exists (staged at least once).
    staged_once: Vec<bool>,
    /// (stage, slot) of heroes of stages the open did not warm; one is prepared per
    /// resident frame of the shown stage ([`Self::stage`]), not drawn.
    prestage: Vec<(usize, usize)>,
    prestage_now: bool,
    /// This frame is a not-presented warm frame of the open; several heroes may be prepared in it.
    prestage_warm: bool,
    /// Heroes prepared ahead by the last `stage` call.
    prestaged_last: usize,
    /// Per stage, whether its heroes take the Act I Character Select skin fragment.
    stage_act1: Vec<bool>,
}

/// One look's set: the hero's entity with the clips `clips`.
fn load_set(source: &mut ExtractedFolder, hero: &FrontendHero, clips: &[&str]) -> Result<ActorSet, String> {
    let entity = source.read(&hero.entity).map_err(|e| format!("{}: {e}", hero.entity))?.bytes().to_vec();
    ActorSet::load_selected(source, &hero.entity, &entity, "frontend", &hero.definition, clips, 0).map_err(|e| e.to_string())
}

/// Cache key for a skinned held item on the front-end stage (shared by heroes with the same class, weapon
/// family and composit slot).
pub(super) fn fe_skin_key(unit: &str, class_id: u32, family: &str, slot: u32) -> String {
    crate::equip::skin_key(unit, &format!("fe-{class_id}-{family}-{slot}"))
}

/// Returns true when an attached item unit is a weapon (never a grimoire, shield, or helm)
/// eligible for Warlock floating-weapon arm Fresnel and weapon outline effects.
pub(super) fn is_warlock_weapon_unit(unit: &str) -> bool {
    unit.starts_with("data/hd/items/weapon/")
}

/// Extracts authored `(lod0_model_path, visible_layers)` pairs from an item unit JSON so
/// multi-layer items (such as grimoires `visibleLayers: 8` vs `fe_grimoire` `16`, or helms
/// `cap_hat` `129`) draw only their authored render layers.
fn item_unit_layers(unit_bytes: &[u8]) -> Vec<(String, u32)> {
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(unit_bytes) else {
        return Vec::new();
    };
    root["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .filter(|c| c["type"] == "ModelDefinitionComponent")
        .filter_map(|c| {
            let filename = c["filename"].as_str().filter(|s| !s.is_empty())?;
            let mask = c["visibleLayers"].as_f64()?;
            if !(0.0..=u32::MAX as f64).contains(&mask) || mask != mask.floor() {
                return None;
            }
            let lod0 = d2r_assets::actor::diagnostic_lod_path(filename, 0).ok()?;
            Some((lod0, mask as u32))
        })
        .collect()
}

/// Returns true when an item unit JSON declares a `PlayerAttachedItemAnimationComponent`
/// (animated bows, crossbows, flails, voodoo heads) rather than a static or ground-drop rig.
fn has_player_item_animation(unit_bytes: &[u8]) -> bool {
    let Ok(root) = serde_json::from_slice::<serde_json::Value>(unit_bytes) else {
        return false;
    };
    root["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .any(|c| c["type"] == "PlayerAttachedItemAnimationComponent")
}

/// One held item unit's key, models, model count, and optional CPU rigs (for articulated/skinned held items); None
/// when WITHHELD.
#[allow(clippy::type_complexity)]
fn load_item(
    source: &mut ExtractedFolder,
    hero: &FrontendHero,
    item: &HeldItem,
) -> Result<Option<(String, ModelInstances, usize, Option<Vec<crate::weaponcast::ItemRig>>)>, String> {
    let unit_bytes = source.read(&item.unit).ok().map(|b| b.bytes().to_vec());
    let has_item_anim = unit_bytes.as_deref().is_none_or(has_player_item_animation);
    if item.slot != 0 && has_item_anim && fe_skinned_items_on() {
        match crate::equip::skinned_item(source, &item.unit, &item.models, &hero.family, item.slot, hero.class_id) {
            Ok(Some((models, rigs))) => {
                let skin = fe_skin_key(&item.unit, hero.class_id, &hero.family, item.slot);
                return Ok(Some((skin, models, item.models.len(), Some(rigs))));
            }
            Ok(None) => {}
            Err(e) => {
                println!("realm held item {} WITHHELD (articulated: {e})", item.unit);
                return Ok(None);
            }
        }
    }
    let paths: Vec<&str> = item.models.iter().map(String::as_str).collect();
    let layer_owned: Vec<(String, u32)> = unit_bytes.as_deref().map(item_unit_layers).unwrap_or_default();
    let layers: Vec<(&str, u32)> = layer_owned.iter().map(|(p, m)| (p.as_str(), *m)).collect();
    // Helms (slot 0) and items without a player-attached animation component (such as grimoires
    // bound to a ground-drop skeleton) draw at their bind pose. Load worn mask textures
    // (`worn_masks = fe_item_tint_on()`) so statstring color transforms (key 112) can bind t13.
    let bind: &[&str] = if item.slot == 0 || !has_item_anim { &paths } else { &[] };
    match ModelInstances::load_layers_with_worn_masks(source, &paths, bind, &crate::map_actor::Posed::new(), &layers, fe_item_tint_on()) {
        Ok(models) => Ok(Some((item.unit.clone(), models, paths.len(), None))),
        Err(e) if e.to_string().contains("static mesh") => {
            println!("realm held item {} WITHHELD (articulated: {e})", item.unit);
            Ok(None)
        }
        Err(e) => Err(format!("{}: {e}", item.unit)),
    }
}

fn look_key(h: &FrontendHero) -> String {
    // a helm (slot 0, equip::dress) changes the heads' visible layers, so it is part of the look
    format!("{} {:?} {:?}", h.entity, h.variants, h.items.iter().find(|i| i.slot == 0).map(|i| &i.unit))
}

impl FrontendHeroes {
    /// Loads every look and item of `stages` (translated hero positions).
    pub fn load(root: &Path, stages: &[Vec<StageHero>]) -> Result<Self, String> {
        let tint = crate::equip::tint::Tint::new(root.to_path_buf());
        let mut source = ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
        let mut keys: Vec<String> = vec![];
        let mut clips: Vec<BTreeSet<String>> = vec![];
        let mut first: Vec<&FrontendHero> = vec![];
        let mut slots = vec![];
        for stage in stages {
            let mut s = vec![];
            for h in stage {
                let k = look_key(&h.hero);
                let look = match keys.iter().position(|x| *x == k) {
                    Some(i) => i,
                    None => {
                        keys.push(k);
                        clips.push(BTreeSet::new());
                        first.push(&h.hero);
                        keys.len() - 1
                    }
                };
                clips[look].insert(h.hero.clip.clone());
                if let Some(c) = &h.hero.selected {
                    clips[look].extend([c.intro.clone(), c.selected.clone(), c.outro.clone()]);
                }
                s.push(Slot {
                    look,
                    at: h.at,
                    yaw_degrees: h.yaw_degrees,
                    clip: h.hero.clip.clone(),
                    selected: h.hero.selected.clone(),
                    items: h.hero.items.clone(),
                    family: h.hero.family.clone(),
                    class_id: h.hero.class_id,
                    states: h.hero.states.clone(),
                    state_id: h.hero.state_id,
                    colors: h.hero.colors,
                    own: None,
                    capture_clock: Default::default(),
                    revision: 0,
                });
            }
            slots.push(s);
        }
        // The looks load side by side, each thread with its own reader (2.1 s one after
        // the other for nine looks in the profiled open); the same looks in the same order.
        // D2R_FE_HERO_THREADS=1: one after the other on this thread, as before.
        let load_look = |source: &mut ExtractedFolder, i: usize| -> Result<PlayerActor, String> {
            let (key, hero) = (&keys[i], first[i]);
            let list: Vec<&str> = clips[i].iter().map(String::as_str).collect();
            let set = load_set(source, hero, &list).map_err(|e| format!("{key}: {e}"))?;
            PlayerActor::new(set, &hero.clip, &hero.clip).map_err(|e| format!("{key}: {e}"))
        };
        let threads = std::env::var("D2R_FE_HERO_THREADS").ok().and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()).min(6)).clamp(1, 16).min(keys.len().max(1));
        let mut loaded: Vec<Option<Result<PlayerActor, String>>> = keys.iter().map(|_| None).collect();
        if threads == 1 {
            for (i, slot) in loaded.iter_mut().enumerate() {
                *slot = Some(load_look(&mut source, i));
            }
        } else {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let parts: Vec<(usize, Result<PlayerActor, String>)> = std::thread::scope(|s| {
                let workers: Vec<_> = (0..threads).map(|_| s.spawn(|| {
                    let mut out = Vec::new();
                    let mut source = match ExtractedFolder::new(root.join(".local/extracted")) {
                        Ok(s) => s,
                        Err(e) => return vec![(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed), Err(e.to_string()))],
                    };
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= keys.len() { break; }
                        out.push((i, load_look(&mut source, i)));
                    }
                    out
                })).collect();
                workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|_| {
                    crate::host_jobs::record_panic("front-end hero look load");
                    Vec::new()
                })).collect()
            });
            for (i, r) in parts {
                if let Some(slot) = loaded.get_mut(i) {
                    *slot = Some(r);
                }
            }
        }
        let mut made = Vec::with_capacity(keys.len());
        for (i, r) in loaded.into_iter().enumerate() {
            let actor = r.unwrap_or_else(|| Err(format!("{}: the look was not loaded (a load thread failed)", keys[i])))?;
            println!("realm hero look {}: clips {:?}", keys[i], clips[i].iter().map(String::as_str).collect::<Vec<_>>());
            made.push(actor);
        }
        let looks: Vec<(String, PlayerActor)> = keys.into_iter().zip(made).collect();
        let mut items = BTreeMap::new();
        let mut item_rigs = BTreeMap::new();
        for stage in stages {
            for h in stage {
                for item in &h.hero.items {
                    let skin = fe_skin_key(&item.unit, h.hero.class_id, &h.hero.family, item.slot);
                    if items.contains_key(&item.unit) || items.contains_key(&skin) {
                        continue;
                    }
                    if let Some((unit_key, m, n, rigs)) = load_item(&mut source, &h.hero, item)? {
                        items.insert(unit_key.clone(), (m, n));
                        if let Some(r) = rigs {
                            item_rigs.insert(unit_key, r);
                        }
                    }
                }
            }
        }
        let staged_once = vec![false; looks.len()];
        Ok(Self { looks, act1_skin_looks: BTreeSet::new(), items, item_rigs, copies: BTreeMap::new(), tint, body_tints: BTreeMap::new(), stages: slots, active: None, ring: None, ring_frame: 0, staged_looks: vec![], staged_items: vec![], staged_outline_items: vec![], warlock_outline_state: None, drawn: [0; 2], chosen: None, placed_chosen: None,
            staged_once, prestage: vec![], prestage_now: false, prestage_warm: false, prestaged_last: 0, stage_act1: vec![] })
    }

    /// Gives every slot of `stage` its own actor over its look's shared set (a capture stage: each view shows one
    /// slot, and two views of one look must not share a place or a clip clock).
    pub fn own_actors(&mut self, stage: usize) -> Result<(), String> {
        let Self { looks, stages, .. } = self;
        for s in stages.get_mut(stage).ok_or("front-end stage index")? {
            let (key, look) = &looks[s.look];
            s.own = Some(PlayerActor::new_shared(look.shared_set(), &s.clip, &s.clip).map_err(|e| format!("{key}: {e}"))?);
        }
        Ok(())
    }

    /// The loaded looks' shared sets and item units (the member loader's seed: a look or unit loads once).
    fn seed(&self) -> (Vec<(String, Arc<ActorSet>)>, BTreeSet<String>) {
        (self.looks.iter().map(|(k, a)| (k.clone(), a.shared_set())).collect(), self.items.keys().cloned().collect())
    }

    /// Put a late look into slot `index` (None: a new slot) with its own actor over the shared look.
    #[allow(clippy::too_many_arguments)]
    fn put_slot(&mut self, stage: usize, index: Option<usize>, key: String, set: Arc<ActorSet>, hero: &FrontendHero, at: [f32; 3], yaw_degrees: f32) -> Result<usize, String>
    {
        let look = match self.looks.iter().position(|l| l.0 == key) {
            Some(i) => i,
            None => {
                let actor = PlayerActor::new_shared(set, &hero.clip, &hero.clip).map_err(|e| format!("{key}: {e}"))?;
                self.looks.push((key, actor));
                self.staged_once.push(false); // One flag per look
                self.looks.len() - 1
            }
        };
        let own = PlayerActor::new_shared(self.looks[look].1.shared_set(), &hero.clip, &hero.clip).map_err(|e| format!("{}: {e}", self.looks[look].0))?;
        let mut slot = Slot {
            look,
            at,
            yaw_degrees,
            clip: hero.clip.clone(),
            selected: None,
            items: hero.items.clone(),
            family: hero.family.clone(),
            class_id: hero.class_id,
            states: hero.states.clone(),
            state_id: hero.state_id,
            colors: hero.colors,
            own: Some(own),
            capture_clock: Default::default(),
            revision: 0,
        };
        let slots = self.stages.get_mut(stage).ok_or("front-end stage index")?;
        let i = match index {
            Some(i) if i < slots.len() => {
                slot.revision = slots[i].revision.wrapping_add(1);
                slots[i] = slot;
                i
            }
            _ => {
                slots.push(slot);
                slots.len() - 1
            }
        };
        // the new slot takes its place and clip at its next show
        self.active = None;
        Ok(i)
    }

    /// The heroes of the stages the open does not show first get their hair and skin
    /// programs prepared on threads (the actor's own prewarm, joined at its first staging) and their texture sets
    /// uploaded off the frame thread (the scene's ahead-upload worker), in the order the frames prepare them. In the
    /// profiled open these two were 0.36 s of the 0.58 s the frame thread spent on nine heroes after the first
    /// presented frame. `D2R_FE_HERO_AHEAD=0`: both at the hero's first staging, as before.
    pub fn ahead(&mut self, device: &wgpu::Device, first: usize) {
        if std::env::var("D2R_FE_HERO_AHEAD").is_ok_and(|v| v.trim() == "0") {
            return;
        }
        let Self { looks, stages, prestage, .. } = self;
        let shown: BTreeSet<usize> = stages.get(first).map(|s| s.iter().map(|slot| slot.look).collect()).unwrap_or_default();
        let limits = device.limits();
        let _ = &limits;
        let mut seen = BTreeSet::new();
        let mut jobs = vec![];
        // S6: the shown stage's own heroes first. Their first staging was 225 to 232 ms on the frame thread in the
        // second warm frame, and 125 to 164 ms with their programs and texture sets begun here (GPU result).
        // `D2R_FE_SHOWN_AHEAD=0`: only the heroes of the other stages, as before.
        let mut order: Vec<usize> = if shown_ahead() {
            stages.get(first).map(|s| s.iter().filter(|slot| slot.own.is_none()).map(|slot| slot.look).collect()).unwrap_or_default()
        } else {
            vec![]
        };
        let shown_first = order.len();
        order.extend(prestage.iter().rev().filter_map(|&(stage, i)| stages.get(stage).and_then(|s| s.get(i))).filter(|slot| !shown.contains(&slot.look)).map(|slot| slot.look));
        for look in order {
            if !seen.insert(look) {
                continue;
            }
            let (key, actor) = &mut looks[look];
            #[cfg(feature = "map-shadow")]
            actor.prewarm_programs(&limits);
            let label: String = key.chars().take(48).collect();
            jobs.push((format!("front-end hero {label}"), Arc::clone(&actor.set().textures)));
        }
        let n = jobs.len();
        let queued = crate::views_ahead::for_device(device).map(|ahead| ahead.queue_once("front-end hero", move || jobs)).is_some();
        println!("FRONTEND heroes ahead: programs of {n} looks prepared on threads ({shown_first} slots of the shown stage first; D2R_FE_SHOWN_AHEAD=0: the other stages only), their texture sets {} (D2R_FE_HERO_AHEAD=0: both at the first staging)",
            if queued { "queued for the upload worker" } else { "uploaded at the first staging (no ahead-upload owner for this device)" });
    }

    /// Shows hero `only` (None: every hero) of stage `stage`; the heroes take their places and clips on a change,
    /// then their clips step by `dt`.
    pub fn show(&mut self, stage: usize, only: Option<usize>, dt: f32) -> Result<(), String> {
        let Self { stages, looks, active, chosen, placed_chosen, .. } = self;
        let slots = stages.get_mut(stage).ok_or("front-end stage index")?;
        if only.is_some_and(|i| i >= slots.len()) {
            return Err(format!("front-end stage {stage} has {} heroes", slots.len()));
        }
        for (i, slot) in slots.iter_mut().enumerate().filter(|(i, _)| only.is_none_or(|o| o == *i)) {
            let retained = active.is_some_and(|(previous, filter)| {
                previous == stage && filter.is_none_or(|o| o == i)
            });
            // Late-loaded slots (`put_slot`) own their own
            // `PlayerActor` in `slot.own`; place, orient and step it instead of leaving it at [0, 0, 0].
            let actor = match slot.own.as_mut() {
                Some(own) => own,
                None => &mut looks[slot.look].1,
            };
            if !retained {
                let (sin, cos) = slot.yaw_degrees.to_radians().sin_cos();
                let yaw = facing_yaw(actor.set().root_rotation, MODEL_FORWARD, [sin, 0., cos]).map_err(|e| e.to_string())?;
                actor.place(slot.at, yaw);
                actor.set_frontend_graph(slot.selected.as_ref().map(|clips| clips.graph.as_ref()));
                actor.set_frontend_loop(&slot.clip).map_err(|e| e.to_string())?;
            }
            let mut started = false;
            if let Some(clips) = &slot.selected {
                let was_selected = retained && *placed_chosen == Some(i);
                let is_selected = *chosen == Some(i);
                if is_selected != was_selected {
                    let (action, next_loop) = if is_selected {
                        (&clips.intro, &clips.selected)
                    } else {
                        (&clips.outro, &slot.clip)
                    };
                    // Start from the current pose before replacing its eventual idle.
                    actor.play_action(action).map_err(|e| e.to_string())?;
                    actor.set_frontend_loop(next_loop).map_err(|e| e.to_string())?;
                    started = true;
                }
            }
            // Elapsed time before the edge belongs to the previous clip or hidden screen.
            let step = if started || (!retained && slot.selected.is_some()) { 0.0 } else { dt };
            actor.set_player(slot.at, false, step);
        }
        *active = Some((stage, only));
        *placed_chosen = *chosen;
        Ok(())
    }

    /// Move the capture camera between actors without resetting their idle clips or stepping hidden actors.
    fn show_capture(&mut self, stage: usize, only: Option<usize>, now: Instant) -> Result<(), String> {
        let slots = self.stages.get_mut(stage).ok_or("front-end stage index")?;
        let shown = match only {
            Some(slot) => std::slice::from_mut(slots.get_mut(slot).ok_or("front-end capture slot")?),
            None => slots.as_mut_slice(),
        };
        for s in shown {
            let actor = s.own.as_mut().ok_or("front-end capture slot has no actor")?;
            let dt = match s.capture_clock.step(now) {
                Some(dt) => dt,
                None => {
                    let (sin, cos) = s.yaw_degrees.to_radians().sin_cos();
                    let yaw = facing_yaw(actor.set().root_rotation, MODEL_FORWARD, [sin, 0., cos]).map_err(|e| e.to_string())?;
                    actor.place(s.at, yaw);
                    0.
                }
            };
            actor.set_player(s.at, false, dt);
        }
        self.active = Some((stage, only));
        Ok(())
    }

    fn leave_create(&mut self) -> bool {
        let Some((stage, _)) = self.active else { return false };
        if !self.stages[stage].iter().any(|slot| slot.selected.is_some()) { return false; }
        self.active = None;
        self.chosen = None;
        self.placed_chosen = None;
        true
    }

    /// Stages the shown heroes and their held items (own bank ring). Called by the scene after its player actors.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline, env: &MapEnvironment, f: &AuthoredFrame,
        windows: &BTreeMap<String, StandardWindow>, terrain: &TerrainWindows, hair: (&crate::precise_stage::PreciseOwner, &Path)) -> Result<(), String>
    {
        let _span = d2r_assets::hitch::span("realm hero stage"); // timing only
        self.staged_looks.clear();
        self.staged_items.clear();
        self.staged_outline_items.clear();
        self.warlock_outline_state = None;
        self.drawn = [0; 2];
        let Some((stage, only)) = self.active else { return Ok(()) };
        // The spot shadow receivers (spot_shadow): the installed receiver pipeline and the spot texel offsets.
        let receiver = crate::spot_shadow::pipeline();
        let pipeline: &StandardPipeline = receiver.as_deref().unwrap_or(pipeline);
        let spot = receiver.is_some();
        if fe_item_tint_on() {
            self.tint.ready(device, pipeline);
        }
        let mut ring = match self.ring.take() {
            Some(r) => r,
            None => BankRing::new(device, 3, HERO_RING_BANKS).map_err(|e| e.to_string())?,
        };
        self.ring_frame += 1;
        ring.begin_frame(self.ring_frame);
        let frame = self.ring_frame;
        let spot_offsets = |mut b: Vec<u8>| {
            if spot {
                spot_shadow::write_spot_offsets(&mut b);
            }
            b
        };
        // HYPOTHESIS (GPU run 24 against the retail capture 02): the front-end heroes are lit as plain units (the
        // model's own light mask, directional set 0), not as the player (mask 5, set 1 = the profile's
        // `player_fill_light`, power 50). `D2R_FE_PLAYER_LIGHT=1` stages them as the player again.
        let as_player = fe_player_light();
        let body_bank = |b: &[u8]| if as_player {
            crate::map_player::player_bank(env, b, f).map(spot_offsets)
        } else {
            env.bank_unit(b, f, crate::map_standard::STANDARD_UNIT_LIGHT).map(spot_offsets)
        };
        let unit_bank = |b: &[u8]| env.bank_unit(b, f, crate::map_standard::STANDARD_UNIT_LIGHT).map(spot_offsets);
        let mut errors = vec![];
        let mut worlds: BTreeMap<String, Vec<(usize, [f32; 16])>> = BTreeMap::new();
        let mut skin_rows: BTreeMap<String, Vec<(String, Vec<(String, Vec<u8>)>)>> = BTreeMap::new();
        let mut outline_candidates: BTreeSet<String> = BTreeSet::new();
        let act1_skin = crate::spot_shadow::act1_skin_active(pipeline);
        let Self { looks, act1_skin_looks, items, item_rigs, copies, tint, body_tints, stages, staged_looks, staged_items, staged_outline_items, warlock_outline_state, staged_once, prestage, prestage_now, prestage_warm, prestaged_last, stage_act1, .. } = self;
        if staged_once.len() < looks.len() {
            staged_once.resize(looks.len(), false); // late looks (put_slot)
        }
        // One hero of a stage the open did not warm gets its device state here (placed
        // and posed as `show` does, staged, not drawn), so the first visit of that stage does not create eight heroes
        // in one frame (0.62 s in the profiled open). One per resident frame of the shown stage.
        // S5: in the open's warm frames (not presented; the frame thread mostly waits for the window uploads there) as
        // many heroes as fit into PRESTAGE_WARM_MS per frame, so few or none are left for presented frames.
        let warm_frame = std::mem::take(prestage_warm);
        *prestaged_last = 0;
        if std::mem::take(prestage_now) || warm_frame {
            let t_frame = Instant::now();
            let mut waiting = vec![];
            while let Some((other, i)) = prestage.pop() {
                let Some(slot) = stages.get(other).and_then(|s| s.get(i)) else { continue };
                // a slot with its own actor (capture stage, late look) draws that actor, not the look's
                if other == stage || slot.own.is_some() || staged_once[slot.look] {
                    continue;
                }
                // The hero's own window gives its donor bank and environment images at the visit; until that window is
                // bound the actor would not be staged at all, or with another stage's donor. It waits for a later frame.
                let own = d2r_map::map_vfx::window_name(d2r_map::map_vfx::owner_window([slot.at[0] as f64, 0., slot.at[2] as f64]));
                if !windows.get(&own).is_some_and(|w| !w.facts().models.is_empty()) {
                    waiting.push((other, i));
                    continue;
                }
                let (key, actor) = &mut looks[slot.look];
                let t = Instant::now();
                // The skin fragment of the hero's own stage (Act I Character Select has its own), as at the visit.
                crate::spot_shadow::select_act1_skin(stage_act1.get(other).copied().unwrap_or(false));
                if !actor.set().skin.is_empty() {
                    if crate::spot_shadow::act1_skin_active(pipeline) {
                        act1_skin_looks.insert(slot.look);
                    } else {
                        act1_skin_looks.remove(&slot.look);
                    }
                }
                let mut clip_ms = 0.;
                if slot.selected.is_none() {
                    if let Some(def) = actor.set().warlock_effects.clone() {
                        let has_weapon = slot.items.iter().any(|item| {
                            matches!(item.slot, 5 | 6)
                                && is_warlock_weapon_unit(&item.unit)
                                && (items.contains_key(&item.unit)
                                    || items.contains_key(&fe_skin_key(&item.unit, slot.class_id, &slot.family, item.slot)))
                        });
                        if let Some(state) = actor.warlock_state_mut() {
                            *state = if has_weapon {
                                d2r_assets::warlock_effects::RuntimeState::from_definition(&def)
                            } else {
                                d2r_assets::warlock_effects::RuntimeState::disabled()
                            };
                        }
                    }
                }
                let made = (|| -> Result<(), String> {
                    let (sin, cos) = slot.yaw_degrees.to_radians().sin_cos();
                    let yaw = facing_yaw(actor.set().root_rotation, MODEL_FORWARD, [sin, 0., cos]).map_err(|e| e.to_string())?;
                    actor.place(slot.at, yaw);
                    actor.set_frontend_graph(slot.selected.as_ref().map(|clips| clips.graph.as_ref()));
                    actor.set_frontend_loop(&slot.clip).map_err(|e| e.to_string())?;
                    actor.set_player(slot.at, false, 0.0);
                    clip_ms = t.elapsed().as_secs_f64() * 1e3;
                    actor.stage_owned_terrain(device, queue, pipeline, &mut ring, &body_bank, windows, terrain, Some(hair)).map_err(|e| e.to_string())
                })();
                crate::spot_shadow::select_act1_skin(act1_skin);
                staged_once[slot.look] = true;
                *prestaged_last += 1;
                let [views, body, caster_programs, caster, hair_bind, skin_bind] = actor.first_ms; // timing only
                let rest = t.elapsed().as_secs_f64() * 1e3 - clip_ms - actor.first_ms.iter().sum::<f64>();
                println!("FRONTEND hero first staging parts ms: place and clip {clip_ms:.1}, texture views {views:.1}, body bind {body:.1}, caster programs {caster_programs:.1}, caster bind {caster:.1}, hair bind {hair_bind:.1}, skin bind {skin_bind:.1}, rest (poses, staging writes, log lines) {rest:.1}");
                println!("FRONTEND hero of stage {other} prepared ahead of its first visit in {:.0} ms ({key}: {}; {} left)", t.elapsed().as_secs_f64() * 1e3,
                    made.as_ref().map_or_else(|e| format!("refused, staged at the visit: {e}"), |()| if warm_frame { "staged in a warm frame, not drawn".into() } else { "staged, not drawn".into() }), prestage.len());
                if !warm_frame || t_frame.elapsed() >= Duration::from_millis(PRESTAGE_WARM_MS) {
                    break;
                }
            }
            prestage.extend(waiting.into_iter().rev());
        }
        for (i, slot) in stages[stage].iter_mut().enumerate().filter(|(i, _)| only.is_none_or(|o| o == *i)) {
            let key = looks[slot.look].0.clone();
            let own = slot.own.is_some().then_some(i);
            let actor = match slot.own.as_mut() {
                Some(a) => a,
                None => &mut looks[slot.look].1,
            };
            // On Character Select and Lobby, Warlock arm Fresnel and weapon outline apply only
            // when a weapon is equipped in hand slot 5 or 6; unarmed hands and off-hand grimoires stay unlit.
            if slot.selected.is_none() {
                if let Some(def) = actor.set().warlock_effects.clone() {
                    let has_weapon = slot.items.iter().any(|item| {
                        matches!(item.slot, 5 | 6)
                            && is_warlock_weapon_unit(&item.unit)
                            && (items.contains_key(&item.unit)
                                || items.contains_key(&fe_skin_key(&item.unit, slot.class_id, &slot.family, item.slot)))
                    });
                    if let Some(state) = actor.warlock_state_mut() {
                        *state = if has_weapon {
                            d2r_assets::warlock_effects::RuntimeState::from_definition(&def)
                        } else {
                            d2r_assets::warlock_effects::RuntimeState::disabled()
                        };
                    }
                }
            }
            // Capture actors own their skin bindings and only draw on the Lobby stage.
            if own.is_none() && !actor.set().skin.is_empty() && act1_skin != act1_skin_looks.contains(&slot.look) {
                if act1_skin {
                    act1_skin_looks.insert(slot.look);
                } else {
                    act1_skin_looks.remove(&slot.look);
                }
                actor.rebind_frontend_skin();
            }
            match actor.stage_owned_terrain(device, queue, pipeline, &mut ring, &body_bank, windows, terrain, Some(hair)) {
                Ok(()) => {
                    staged_looks.push((slot.look, own, i));
                    if own.is_none() {
                        staged_once[slot.look] = true;
                    }
                }
                Err(e) => {
                    errors.push(format!("{key}: {e}"));
                    continue;
                }
            }
            let sel = if fe_item_tint_on() && tint.is_ready() {
                crate::frontend_hero::gfx::decode_statstring_colors(&slot.colors)
            } else {
                BTreeMap::new()
            };
            if !sel.is_empty() || body_tints.contains_key(&(stage, i)) {
                if let Err(e) = body_tints.entry((stage, i)).or_default().stage(0, actor, true, device, queue, tint, &ring, &body_bank, &sel) {
                    errors.push(format!("{key} body colour: {e}"));
                }
            }
            if slot.items.is_empty() {
                continue;
            }
            let held = (|| -> Result<(), String> {
                let pose_key = actor.pose_key_now().map_err(|e| e.to_string())?;
                let pose = actor.set().pose_matrices_key(&pose_key).map_err(|e| e.to_string())?;
                let world = actor_world(actor.set().root_rotation, actor.yaw(), actor.at()).map_err(|e| e.to_string())?;
                for item in &slot.items {
                    let skin = fe_skin_key(&item.unit, slot.class_id, &slot.family, item.slot);
                    let unit_key = if items.contains_key(&skin) { skin } else { item.unit.clone() };
                    let Some(n) = items.get(&unit_key).map(|entry| entry.1) else { continue };
                    let skinned = item_rigs.contains_key(&unit_key);
                    let colour = sel
                        .get(&item.slot)
                        .map(|s| (s.0, s.1))
                        .filter(|c| items.get(&unit_key).is_some_and(|(m, _)| m.worn_masks_ready) && tint.cb2(*c).is_some());
                    let slot_id = (stage as u32).saturating_mul(1024).saturating_add(i as u32);
                    let draw = crate::equip::tint::draw_key(&unit_key, skinned.then_some(slot_id), colour);
                    if draw != unit_key {
                        if !copies.contains_key(&draw) {
                            let Some(t) = items.get_mut(&unit_key) else { continue };
                            copies.insert(draw.clone(), (t.0.copy(device, skinned), t.1, frame));
                        }
                        if let Some(c) = copies.get_mut(&draw) {
                            c.2 = frame;
                        }
                    }
                    if let Some(rigs) = item_rigs.get(&unit_key) {
                        let rows = crate::equip::skinned_rows(
                            rigs,
                            &slot.states,
                            &slot.family,
                            actor.state_now().or(slot.state_id),
                            &pose_key.clip,
                            pose_key.t,
                        )?;
                        skin_rows.insert(draw.clone(), rows);
                    }
                    let bone = actor.set().bone_index(item.socket).ok_or_else(|| format!("no socket {}", item.socket))?;
                    let socket = pose.world.get(bone).ok_or("socket bone outside the pose")?;
                    let w = d2r_animation::multiply(&d2r_animation::multiply(&item.local, socket), &world);
                    if matches!(item.slot, 5 | 6) && is_warlock_weapon_unit(&item.unit) {
                        if let Some(def) = actor.set().warlock_effects.as_ref() {
                            let state = actor
                                .warlock_state()
                                .copied()
                                .unwrap_or_else(|| d2r_assets::warlock_effects::RuntimeState::from_definition(def));
                            if state.weapon_outline_enabled && state.weapon_outline_intensity > 0.0 {
                                outline_candidates.insert(draw.clone());
                                *warlock_outline_state = Some((def.clone(), state));
                            }
                        }
                    }
                    worlds.entry(draw).or_default().extend((0..n).map(|m| (m, w)));
                }
                Ok(())
            })();
            if let Err(e) = held {
                errors.push(format!("{key} held items: {e}"));
            }
        }
        for (unit, w) in &worlds {
            let colour = crate::equip::tint::key_colour(unit);
            let cb2 = colour.and_then(|c| tint.cb2(c).cloned());
            let pipe = match (colour, tint.item_pipeline()) {
                (None, _) => pipeline,
                (Some(_), Some(p)) if cb2.is_some() => p,
                (Some(_), _) => continue,
            };
            let tinted = |b: &[u8]| -> crate::Result<Vec<u8>> {
                let mut x = unit_bank(b)?;
                if let Some(c) = &cb2 {
                    crate::equip::tint::apply_tint_root16(&mut x, c).map_err(crate::Error::Invalid)?;
                }
                Ok(x)
            };
            let models = match items.get_mut(unit) {
                Some((m, _)) => m,
                None => match copies.get_mut(unit) {
                    Some((m, ..)) => m,
                    None => continue,
                },
            };
            let staged = models.stage_terrain(device, queue, pipe, &mut ring, &tinted, windows, terrain, w);
            let staged = staged.map_err(|e| e.to_string()).and_then(|()| crate::equip::write_skin(models, queue, skin_rows.get(unit)));
            match staged {
                Ok(()) if models.drawn_last_frame == w.len() => {
                    if outline_candidates.contains(unit) {
                        staged_outline_items.push(unit.clone());
                    }
                    staged_items.push(unit.clone());
                }
                Ok(()) => errors.push(format!("{unit}: {} of {} instances staged", models.drawn_last_frame, w.len())),
                Err(e) => errors.push(format!("{unit}: {e}")),
            }
        }
        copies.retain(|_, c| frame.saturating_sub(c.2) < 600);
        ring.flush(queue);
        self.ring = Some(ring);
        self.drawn = [self.staged_looks.len(), self.staged_items.len()];
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    /// Whether the front-end tint pipelines are ready (or unneeded/withheld).
    pub(crate) fn tint_ready(&self) -> bool {
        if !fe_item_tint_on() {
            return true;
        }
        let any_colored = self.stages.iter().flatten().any(|s| {
            s.colors.iter().any(|&b| crate::frontend_hero::gfx::decode_statstring_color(b).is_some())
        });
        !any_colored || self.tint.is_ready() || !self.tint.note.is_empty()
    }

    /// Draws what [`Self::stage`] staged (Standard units pass, after the host's player actors).
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        let stage = self.active.map(|(s, _)| s);
        for &(look, own, slot_idx) in &self.staged_looks {
            let actor = match (own, stage) {
                (Some(i), Some(st)) => self.stages[st].get(i).and_then(|s| s.own.as_ref()),
                _ => Some(&self.looks[look].1),
            };
            let Some(actor) = actor else { continue };
            match stage.and_then(|st| self.body_tints.get(&(st, slot_idx))) {
                Some(body) => body.record(actor, pass),
                None => actor.record(pass),
            }
        }
        for unit in &self.staged_items {
            if let Some(models) = self.items.get(unit).map(|m| &m.0).or_else(|| self.copies.get(unit).map(|c| &c.0)) {
                models.record(pass);
            }
        }
    }

    /// Returns the active Warlock model effects definition and runtime state when at least one
    /// Warlock weapon was staged this frame for the four-pass HDR weapon outline.
    pub fn warlock_outline_info(
        &self,
    ) -> Option<(&d2r_assets::warlock_effects::ModelEffects, &d2r_assets::warlock_effects::RuntimeState)> {
        if self.staged_outline_items.is_empty() {
            return None;
        }
        self.warlock_outline_state.as_ref().map(|(def, state)| (def, state))
    }

    /// Records the staged Warlock weapons into an outline render pass (`ps_models_outline_p`).
    pub fn record_warlock_outline(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        ps_group: &wgpu::BindGroup,
    ) -> usize {
        let mut drawn = 0;
        for unit in &self.staged_outline_items {
            if let Some(models) = self.items.get(unit).map(|m| &m.0).or_else(|| self.copies.get(unit).map(|c| &c.0)) {
                drawn += models.record_outline(pass, pipeline, ps_group);
            }
        }
        drawn
    }
}

/// One presented frame of the front-end stages.
#[derive(Clone, Debug)]
pub struct Frame {
    /// View matrix sent to the scene. The headless Lobby check recovers the submitted eye from this matrix.
    pub view_matrix: [f32; 16],
    pub frame: u64,
    pub presented: bool,
    /// The stage window drew its terrain and has its models bound, with no on-screen hole.
    pub resident: bool,
    /// Residency facts of the stage window (diagnostics).
    pub state: String,
    /// Bodies and held item units staged.
    pub drawn: [usize; 2],
}

struct StageScope {
    preload: fx::StagePreload,
    _host: crate::stage_policy::HostScope,
}

impl Drop for StageScope {
    fn drop(&mut self) {
        if let Err(e) = self.preload.finish() { eprintln!("stage FX retirement: {e}"); }
        fx::leave();
        vis::discard_pending();
        crate::spot_shadow::install(None);
        crate::spot_lights::leave();
    }
}

/// One lobby portrait placement in acquired swap-image pixels.
#[derive(Clone, Copy)]
pub struct LobbyCapture {
    pub view: u32,
    pub slot: usize,
    pub rect: [f32; 4],
}

/// The work done on one lobby redraw, including any images retained from earlier redraws.
#[derive(Default)]
pub struct LobbyFrame {
    pub refreshed: Option<u32>,
    pub drawn: usize,
    pub capture_error: Option<String>,
}

#[derive(Default)]
struct Resize {
    want: Option<([u32; 2], bool)>,
    generation: u64,
    state: super::resize::ResizeState,
    candidate: Option<Box<super::resize::ResizeReady>>,
    rejected: Option<u64>,
    kit_atmo_fog2: bool,
    saved_gameplay_atmo: Option<std::sync::Arc<crate::map_atmosphere::AtmospherePrograms>>,
    cached_frontend_atmo: Option<std::sync::Arc<crate::map_atmosphere::AtmospherePrograms>>,
}

/// The world host of the front-end stages: one scene, one source, every stage.
pub struct FrontendScene {
    scene: Scene,
    src: Option<Source>,
    stages: Vec<StageState>,
    active: usize,
    hero: Option<usize>,
    frame: u64,
    started: Instant,
    last: Instant,
    /// Scene events already reported.
    seen: usize,
    /// The spot shadow pass of the shadowCaster spots (None: off or withheld).
    spot_shadow: Option<spot_shadow::SpotShadows>,
    /// The chosen create hero's clip effects.
    hero_fx: hero_fx::HeroFx,
    /// The first frame with the shown stage window resident (priming ends there).
    resident_frame: Option<u64>,
    /// Diagnostics: particle instances moved out of the streamer ([`Self::stash_program`]).
    stashed: Vec<(u64, crate::map_particles::ParticleInstance)>,
    /// Diagnostics: the isolation cases' other atmosphere ([`Self::isolate`]).
    isolate: isolate::Isolate,
    /// The capture view of the next frame (eye + view x captureOffset of a capture stage; 0 otherwise).
    view: u32,
    /// The lobby captures (created at the first capture).
    captures: Option<capture::Captures>,
    lobby_schedule: capture_schedule::Schedule,
    /// The lobby figurines' member looks (started at the first request).
    members: Option<members::Members>,
    /// The stages whose first presented frame may be shown (warmed: resident once).
    warmed: Vec<bool>,
    /// The last frame of the shown stage was resident (one hero of another stage is prepared in the next frame).
    idle: bool,
    /// A warm draws (its frames are not presented and prepare no other stage's hero).
    warming: bool,
    /// The open's own warm frames run now; heroes of other stages are prepared in them.
    open_warm: bool,
    /// Hide all heroes on the active stage (empty backdrop while no char selected or late look loads).
    hide_heroes: bool,
    resize: Resize,
    // Last field: keep ownership through destruction of all preceding scene resources.
    scope: Option<StageScope>,
    app: Option<super::app_device::Borrowed>,
}

/// The stage the screen shows first, told by the client before the open (None: unknown).
static FIRST_SHOWN: std::sync::Mutex<Option<usize>> = std::sync::Mutex::new(None);

/// Names the stage (index into the open's specs) the first presented frame shows. The
/// open then warms that stage only; every other stage is warmed at its first visit (the same rule: its first
/// presented frame shows the whole stage), with its heroes prepared ahead over the frames in between.
/// `D2R_FE_WARM_SHOWN=0` or no call: the open warms every stage, as before.
pub fn first_shown(stage: Option<usize>) {
    *FIRST_SHOWN.lock().unwrap_or_else(|p| p.into_inner()) = stage;
}

/// AUTHORED cap of one stage's warm in the open (seconds); a stage not resident by then is presented as it is.
const WARM_CAP_S: u64 = 40;
/// See `FrontendHeroes::ahead`.
fn shown_ahead() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_FE_SHOWN_AHEAD").is_ok_and(|v| v.trim() == "0"))
}
/// Frame-thread time per not-presented warm frame of the open for heroes of other stages.
const PRESTAGE_WARM_MS: u64 = 40;
/// Longest extension of the open's warm for heroes of other stages once the shown stage is resident.
const PRESTAGE_EXTRA_MS: u64 = 300;

/// `D2R_FE_WARM=0` turns the non-presented warm of the open off.
fn warm_on() -> bool {
    std::env::var("D2R_FE_WARM").map_or(true, |v| v != "0")
}

/// `D2R_FE_PRIME=0` turns the stage window priming off.
fn prime_on() -> bool {
    std::env::var("D2R_FE_PRIME").map_or(true, |v| v != "0")
}

impl FrontendScene {
    /// Opens the device, the stage source and the scene (the client host's start steps, without a level plan).
    pub fn open(root: PathBuf, backend: &str, extent: [u32; 2], specs: &[StageSpec]) -> Result<Self, String> {
        Self::open_on(root,backend,extent,specs,None)
    }

    pub fn open_leased(root: PathBuf, backend: &str, extent: [u32; 2], specs: &[StageSpec], ticket: super::app_device::SceneTicket) -> Result<Self, String> {
        let (mut scene, app)=ticket.open(super::app_device::Host::Stage, backend, |a| Self::open_on(root,backend,extent,specs,Some(a)))?;
        let health=app.health(&scene.scene.dev);
        scene.app=Some(app);
        if let Err(e)=health{return Err(super::scene_workers::failed(e,scene.close()));}
        Ok(scene)
    }

    fn open_on(root: PathBuf, backend: &str, extent: [u32; 2], specs: &[StageSpec], app:Option<&super::app_device::Borrowed>) -> Result<Self, String> {
        let host = crate::stage_policy::HostScope::acquire(crate::stage_policy::Host::Stage)?;
        if super::generated::plan_open() {
            return Err("realm: a world is open".into());
        }
        let mut scope = StageScope { _host: host, preload: Default::default() };
        super::extent::claim_extent(extent)?;
        scope._host.own_jobs();
        if let Some(a)=app{a.bind_images()?;}else{super::client::retire_kept_world_device();}
        let mut acquired = app.map(|a|a.retirement_device());
        let opened = std::thread::scope(|workers| Self::open_scoped(root, backend, specs, workers, &mut acquired, &mut scope.preload, app));
        match opened {
            Ok(mut scene) => { scene.scope = Some(scope); Ok(scene) }
            Err(error) => {
                scope._host.seal_jobs();
                let fx = scope.preload.finish();
                let jobs = scope._host.finish_jobs();
                let hair = super::client::release_device_caches();
                let idle = acquired.as_ref().map_or(Ok(()), super::client::finish_render_device);
                Err(super::scene_workers::failed(error, super::scene_workers::outcomes([fx, jobs, hair, idle, scope._host.uploads_after_poll(|| acquired.as_ref().map_or(Ok(()), super::client::poll_render_device))])))
            }
        }
    }

    fn open_scoped<'scope>(root: PathBuf, backend: &str, specs: &[StageSpec],
        workers: &'scope std::thread::Scope<'scope, '_>, acquired: &mut Option<wgpu::Device>, preload: &mut fx::StagePreload, app:Option<&super::app_device::Borrowed>) -> Result<Self, String> {
        let t0 = *crate::world_limits::PROCESS_T0.get_or_init(Instant::now);
        let t_open = Instant::now();
        crate::map_lights::tiles();
        crate::spot_lights::enable();
        fx::enable();
        if let Some(g) = d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)? {
            eprintln!("realm GAMEFILES mirror {}", g.mirror().display());
        }
        let prepared_overlap = fe_prepared_overlap_on();
        // Overlap `prepared::start_host` with prepared-independent stage setup (hero_fx plan,
        // hero CPU load + early device open for caster/fur prewarm, StageState build, FX preload,
        // and particle catalogue/pair translation) behind a deterministic barrier ahead of all
        // prepared consumers (WindowInputs, terrain compute lift, Scene::new_on).
        let prepared_root = root.clone();
        let (
            host_ms,
            host_wait_ms,
            (
                hero_fx_plan,
                hero_load,
                before_ms,
                stages,
                stages_ms,
                stages_parallel,
                mut prewarm,
                want_prewarm,
                dev,
                device_ms,
            ),
        ) = overlap_with_prepared(
            prepared_overlap,
            move || -> Result<f64, String> {
                let t_host = Instant::now();
                crate::prepared::start_host(&prepared_root)?;
                Ok(t_host.elapsed().as_secs_f64() * 1e3)
            },
            || {
                // The chosen heroes' clip effect programs join the front-end pack (the catalogue is built by the scene).
                let hero_fx_plan = hero_fx::plan(&root, specs);
                fx::set_hero_programs(hero_fx_plan.programs.clone());
                // The hero meshes, textures, clips and held item models load on the CPU beside the prepared
                // installation, stage build, device and scene (stage positions are added after the join).
                // The heroes' shared hair and caster state starts on worker threads as soon as the device exists.
                let (owner_tx, owner_rx) = std::sync::mpsc::channel::<Arc<crate::precise_stage::PreciseOwner>>();
                let hero_load = {
                    let (root, heroes) = (root.clone(), specs.iter().map(|s| s.heroes.clone()).collect::<Vec<_>>());
                    std::thread::Builder::new().name("realm heroes".into()).spawn_scoped(workers, move || {
                        let t = Instant::now();
                        let h = FrontendHeroes::load(&root, &heroes)?;
                        let took = t.elapsed();
                        let inputs: Vec<_> = h.looks.iter().filter_map(|(_, a)| crate::fur_shared::Inputs::of(a.set())).collect();
                        let casters: Vec<_> = h.looks.iter().filter_map(|(_, a)| a.set().shaders.clone()).collect();
                        if let Ok(owner) = owner_rx.recv() {
                            crate::caster_shared::start(&owner, &root, casters, "front-end hero looks");
                            crate::fur_shared::start(&owner, &root, inputs, "front-end hero looks");
                        }
                        Ok::<_, String>((h, took))
                    }).map_err(|e| format!("realm heroes thread: {e}"))?
                };
                crate::pretrans::start_warm_program();
                super::load::start_early(&root, false);
                let before_ms = t_open.elapsed().as_secs_f64() * 1e3;
                let t_stages = Instant::now();
                let bases = d2r_map::terrain_packet::BiomeBases::default();
                // The stages are built side by side, one thread each; the particle preload and stage particle
                // prewarm read the programs the stages place and start after them.
                // D2R_FE_STAGES_PARALLEL=0: one after the other, as before.
                let stages_parallel = specs.len() > 1 && !std::env::var("D2R_FE_STAGES_PARALLEL").is_ok_and(|v| v.trim() == "0");
                let prefab_cache: PrefabCache = Default::default();
                let stages: Vec<StageState> = if stages_parallel {
                    std::thread::scope(|builders| {
                        let jobs: Vec<_> = specs.iter().enumerate().map(|(i, s)| {
                            let (root, bases, cache) = (&root, &bases, &prefab_cache);
                            std::thread::Builder::new().name(format!("realm stage build {i}")).spawn_scoped(builders, move || StageState::build_with_cache(root, i, s, bases, Some(cache)))
                        }).collect();
                        jobs.into_iter().map(|job| match job {
                            Ok(job) => job.join().unwrap_or_else(|_| Err("realm: a stage build thread panicked".into())),
                            Err(e) => Err(format!("realm stage build thread: {e}")),
                        }).collect::<Result<_, String>>()
                    })?
                } else {
                    specs.iter().enumerate().map(|(i, s)| StageState::build_with_cache(&root, i, s, &bases, Some(&prefab_cache))).collect::<Result<_, _>>()?
                };
                let stages_ms = t_stages.elapsed().as_secs_f64() * 1e3;
                // The placed front-end and the hero programs load beside the prepared installation, device and scene.
                fx::start_preload(preload, &root, true);
                let want_prewarm = !std::env::var("D2R_FE_PARTICLE_PREWARM").is_ok_and(|v| v.trim() == "0")
                    && super::particles::particle_prewarm();
                let prewarm_before_prepared = want_prewarm
                    && stage_prewarm_before_prepared_ok(
                        std::env::var(crate::stage_policy::PARTICLES_ENV).ok().as_deref(),
                        crate::prepared::packaging::direct::core_direct_pvm_on(),
                    );
                let prewarm = prewarm_before_prepared.then(|| super::scene::stage_prewarm(&root, preload.hand_over()));
                // Open/borrow the GPU device before waiting on the prepared barrier so `hero_load`
                // can launch `caster_shared` and `fur_shared` while prepared installation finishes.
                let t_device = Instant::now();
                let dev = if let Some(a) = app {
                    a.scene_device()
                } else {
                    let d = match crate::world_device::open_world_device(backend, false, "realm front-end Vulkan owner", &crate::world_device::plain_vulkan_owner) {
                        Ok(d) if crate::world_device::world_gpu_accepted(d.info.device_type) => d,
                        Ok(d) => return Err(format!("realm: discrete GPU required, got {:?}", d.info.name)),
                        Err(e) => return Err(e),
                    };
                    Device { instance: d.instance, device: d.device, queue: d.queue, info: d.info, owner: d.owner }
                };
                *acquired = Some(dev.device.clone());
                let _ = owner_tx.send(dev.owner.clone());
                let device_ms = t_device.elapsed().as_secs_f64() * 1e3;
                Ok((
                    hero_fx_plan,
                    hero_load,
                    before_ms,
                    stages,
                    stages_ms,
                    stages_parallel,
                    prewarm,
                    want_prewarm,
                    dev,
                    device_ms,
                ))
            },
        )?;
        if want_prewarm && prewarm.is_none() {
            prewarm = Some(super::scene::stage_prewarm(&root, preload.hand_over()));
        }
        // Start prepared-dependent producers strictly after `prepared::start_host` is ready so
        // `WindowInputs::endless` sees `prep-runtime-grass` / `bank-base` and terrain compute
        // hits `prep-lift-terrain-cs` without duplicating the lift. The stage source owns the
        // inputs and joins its seed workers on success or error.
        let t_compute = Instant::now();
        let compute_ahead = fe_compute_ahead_on().then(|| super::generated::shared_lazy_compute(&root));
        let compute: Arc<dyn TerrainCompute> = match compute_ahead {
            Some(c) => c,
            None => Arc::new(crate::terrain_cache_compute::GpuTerrainCompute::new(&root).map_err(|e| e.to_string())?),
        };
        let compute_ms = t_compute.elapsed().as_secs_f64() * 1e3;
        let defer_inputs = fe_switch_on(std::env::var("D2R_FE_DEFER_INPUTS").ok().as_deref());
        let shared_inputs = stage_inputs(fe_share_inputs_on(), defer_inputs, {
            let root = root.clone();
            move || {
                let started = Instant::now();
                let inputs = WindowInputs::endless(&root).map_err(|e| e.to_string())?;
                let catalog = Arc::new(SourceCatalog::import_only(&root, [0.; 3], ModelRoots::endless(&root)));
                println!("realm stage shared inputs in {:.0} ms (deferred: {defer_inputs})", started.elapsed().as_secs_f64() * 1e3);
                Ok((inputs, catalog))
            }
        })?;
        let shared: Arc<Vec<(WindowKey, i64, Arc<AssembledPiece>)>> = Arc::new(stages.iter().map(|s| (s.key, s.piece, s.assembly.clone())).collect());
        let producer: Producer = {
            let (root, compute, shared_inputs) = (root.clone(), compute.clone(), shared_inputs);
            let stages: Arc<Vec<StageState>> = Arc::new(stages.iter().map(StageState::copy).collect());
            Arc::new(move |key: WindowKey| match stages.iter().find(|s| s.key == key) {
                Some(s) => s.produce(&root, &*compute, shared_inputs()?.as_deref().map(|(i, c)| (i, c))).map(Some),
                None => Ok(None),
            })
        };
        let pieces = PieceSource {
            area: None,
            assembly: {
                let shared = shared.clone();
                Arc::new(move |p| Ok(shared.iter().find(|s| s.1 == p).map(|s| s.2.clone())))
            },
            unit_count: Arc::new(|_| Ok(Some(0))),
            hybrid: None,
        };
        let seed: Vec<WindowKey> = stages.iter().map(|s| s.key).collect();
        let descriptor = json!({"viewer": "realm front-end stages", "producer": "frontend",
            "stages": stages.iter().map(|s| json!({"name": s.name, "window": s.key.to_string(), "models": s.counts[0], "rows": s.counts[1]})).collect::<Vec<_>>()});
        // The stage windows are produced, joined, admitted and demanded on a scoped thread while
        // the scene is built (`Scene::new_on` reads only their keys). `D2R_FE_SEED_OVERLAP=0`: as before.
        // Priming: until the stage window is resident, the frame takes the staged uploads without
        // the paced per-frame budget (`D2R_FE_PRIME=0`: paced from the first frame).
        let mut start_keys: Vec<String> = seed.iter().map(|k| k.to_string()).collect();
        start_keys.sort(); // the source's tiles are in key order
        let catalogue_cap = seed.len().max(8);
        let overlap = !std::env::var("D2R_FE_SEED_OVERLAP").is_ok_and(|v| v.trim() == "0");
        let source: Result<Source, std::thread::ScopedJoinHandle<'scope, Result<Source, String>>> = if overlap {
            // Start the producers only after their joining worker exists. A refused spawn
            // must not drop a pending source with live seed and producer threads.
            let spawned = std::thread::Builder::new().name("realm stage windows".into()).spawn_scoped(workers, move || -> Result<Source, String> {
                let pending = Source::begin_generated(&descriptor, "frontend", producer, &seed, WORKERS, PRODUCERS, catalogue_cap, CACHE_MIB << 20, PIN_MIB << 20)
                    .map_err(|e| e.to_string())?;
                let mut s = pending.finish().map_err(|e| e.to_string())?;
                s.first_frame = prime_on();
                println!("realm stage source online {:.1} s (beside the scene build): {} windows, {:.0} ms since open", t0.elapsed().as_secs_f32(), s.tiles.len(), t_open.elapsed().as_secs_f64() * 1e3);
                if let Err(e) = s.demand_start() {
                    return Err(super::scene_workers::failed(e, s.shutdown().map_err(|e| e.to_string())));
                }
                Ok(s)
            });
            Err(spawned.map_err(|e| format!("realm stage windows thread: {e}"))?)
        } else {
            let mut src = Source::start_generated(&descriptor, "frontend", producer, &seed, WORKERS, PRODUCERS, catalogue_cap, CACHE_MIB << 20, PIN_MIB << 20)
                .map_err(|e| e.to_string())?;
            src.first_frame = prime_on();
            println!("realm stage source online {:.1} s: {} windows, {:.0} ms since open", t0.elapsed().as_secs_f32(), src.tiles.len(), t_open.elapsed().as_secs_f64() * 1e3);
            start_keys = src.tiles.iter().map(|t| t.key.clone()).collect();
            Ok(src)
        };
        // A failed step from here on joins the stage windows before it returns.
        let join = |s: Result<Source, std::thread::ScopedJoinHandle<'scope, Result<Source, String>>>| match s {
            Ok(s) => Ok(s),
            Err(job) => job.join().unwrap_or_else(|_| Err("realm stage windows thread panicked".into())),
        };
        let abandon = |s: Result<Source, std::thread::ScopedJoinHandle<'scope, Result<Source, String>>>| join(s).and_then(|s| s.shutdown().map_err(|e| e.to_string()));
        let source_ms = t_compute.elapsed().as_secs_f64() * 1e3 - compute_ms;
        // The scene's fact frames are a camera-translation pair (the foliage setter's root 0 must not change between
        // them): the first stage's camera at its own and at the last stage's whole-tile offset.
        let f0 = stages[0].camera.frame(stages[0].t, stages[0].near, 0.);
        let last = stages.len() - 1;
        let f1 = stages[0].camera.frame(stages[last].t, stages[0].near, 0.);
        let args = SceneArgs {
            root: root.clone(),
            stage_export: Default::default(),
            grass_wgsl: Default::default(),
            backend: backend.into(),
            gpu_windows: GPU_WINDOWS,
            evict_after: EVICT_AFTER,
            upload_mib: UPLOAD_MIB,
            upload_dest_mib: UPLOAD_DEST_MIB,
            vram_headroom_mib: VRAM_HEADROOM_MIB,
            upload_ms: UPLOAD_MS,
            foliage: true,
            foliage_windows: 0,
            shadows: true,
            ppr: true,
            particle_lit: true,
            // The host's Foliage pair is sealed with the player unit light record (`map_foliage_stream`
            // FOLIAGE_UNIT_LIGHT), so the stage keeps the record; `frame` puts it out of reach (UNIT_LIGHT_DEPTH).
            unit_light: true,
            model_source_instances: false,
            clock_start: None,
            generated_pieces: Some(pieces),
            live_orbs: false,
            player_actor: false,
            upload_stall_fatal: false,
            prewarm: prewarm,
        };
        // The stage environment follows each stage's widget profile (SOURCE, `vis`); the scene applies it.
        vis::set(stages.iter().map(|s| (s.camera.vis.clone(), s.camera.ibl.clone())).collect());
        let t_scene = Instant::now();
        let mut scene = match Scene::new_on(dev, args, (f0, f1), &start_keys, Some(preload), app) {
            Ok(s) => s,
            Err(e) => {
                if let Err(shut) = abandon(source) { return Err(format!("{e}; source shutdown: {shut}")); }
                return Err(e.to_string());
            }
        };
        let t_windows = Instant::now();
        let mut src = match join(source) {
            Ok(s) => s,
            Err(e) => {
                scene.stop_worker_ingress();
                return Err(super::scene_workers::failed(format!("realm stage windows: {e}"), scene.finish_workers()));
            }
        };
        let windows_wait_ms = t_windows.elapsed().as_secs_f64() * 1e3;
        scene.frontend_detail = stages.iter().find_map(|s| s.detail_places.as_ref().map(|places| StageDetail {
            key: s.key.to_string(), places: places.clone(), bound: None,
            prepared: detail_ahead(scene.args.root.clone(), scene.dev.device.clone(), scene.dev.queue.clone(), places.clone()),
        }));
        // Dispatch already-prepared stage windows into `scene`'s facts/foliage workers before
        // `SpotShadows::open` and `isolate.open`, so foliage pair translations overlap them
        // instead of starting on warm frame 1 (`D2R_FE_POLL_SOURCE_EARLY=0` off).
        if fe_poll_source_early_on() {
            let mut sender = scene.on_prepared_sender();
            let poll = src.poll(0, catalogue_cap, &mut sender);
            drop(sender); // Release the cloned senders before joining workers on failure.
            if let Err(e) = poll {
                scene.stop_worker_ingress();
                let source = src.shutdown().map_err(|e| e.to_string());
                let workers = scene.finish_workers();
                return Err(super::scene_workers::failed(
                    format!("realm stage windows poll: {e}"),
                    super::scene_workers::outcomes([source, workers]),
                ));
            }
        }
        let scene_ms = t_scene.elapsed().as_secs_f64() * 1e3;
        let t_join = Instant::now();
        let joined = hero_load.join().unwrap_or_else(|_| Err("the hero load thread panicked".into()));
        let joined = joined.and_then(|(mut heroes, took)| {
            for (i, stage) in stages.iter().enumerate() {
                if stage.capture_offset.is_some() {
                    heroes.own_actors(i)?;
                }
            }
            Ok((heroes, took))
        });
        match joined {
            Ok((mut h, took)) => {
                for (slots, st) in h.stages.iter_mut().zip(&stages) {
                    for s in slots {
                        s.at = [s.at[0] + st.t[0], s.at[1] + st.t[1], s.at[2] + st.t[2]];
                    }
                }
                println!("realm open split ms: stages {stages_ms:.0}, device {device_ms:.0}, scene {scene_ms:.0}, stage windows waited {windows_wait_ms:.0} after the scene, heroes {:.0} on a thread \
                    (waited {:.0} after the scene)", took.as_secs_f64() * 1e3, t_join.elapsed().as_secs_f64() * 1e3);
                // The steps the line above leaves out, in the order they run on the open thread.
                println!("realm open split, the other steps ms (loadperf): before the stages {before_ms:.0} (hero effect plan, prepared host {host_ms:.0}, waited {host_wait_ms:.0}, early prefetch start), \
                    terrain compute device {compute_ms:.0}, stage source begin {source_ms:.0}; the open began {:.0} ms after the process clock; stages built {} \
                    (D2R_FE_STAGES_PARALLEL=0: one after the other)", t_open.duration_since(t0).as_secs_f64() * 1e3, if stages_parallel { "side by side" } else { "one after the other" });
                scene.frontend = Some(h);
            }
            Err(e) => {
                scene.stop_worker_ingress();
                let source = src.shutdown().map_err(|e| e.to_string());
                let workers = scene.finish_workers();
                return Err(super::scene_workers::failed(format!("realm heroes: {e}"), super::scene_workers::outcomes([source, workers])));
            }
        }
        // The spot shadow pass, before the scene's first frame (its frames sync the stage pieces' spots).
        let has_skin_spots = stages.iter().any(|stage| stage_uses_skin_spots(stage.act, stage.empty));
        let spot_shadow = match spot_shadow::SpotShadows::open(&scene, &root, has_skin_spots) {
            Ok(s) => {
                if s.is_some() {
                    crate::spot_lights::enable_shadows();
                }
                s
            }
            Err(e) => {
                println!("realm spot shadow pass WITHHELD ({e}): the shadowCaster spots stay WITHHELD");
                None
            }
        };
        println!("realm front-end scene ready {:.1} s: {}", t0.elapsed().as_secs_f32(), scene.receipt);
        // Front-end stages always open and live-resize at native 100% scale (independent of in-game render scale).
        scene.resolution_scale = super::extent::RESOLUTION_SCALE_DEFAULT;
        let now = Instant::now();
        let mut s = Self { scene, src: Some(src), stages, active: 0, hero: None, frame: 0, started: now, last: now, seen: 0, spot_shadow, hero_fx: hero_fx::HeroFx::new(hero_fx_plan), resident_frame: None, stashed: vec![], isolate: Default::default(), view: 0, captures: None, lobby_schedule: Default::default(), members: None, warmed: vec![], idle: false, warming: false, open_warm: false, hide_heroes: false, resize: Resize::default(), scope: None, app: None };
        s.warmed = vec![false; s.stages.len()];
        // The original oFrontEnd height-fog mode 2 (isolate; D2R_FE_FOG2=0 off), before the first frame.
        let warm = s.isolate.open(&mut s.scene).and_then(|()| {
            if warm_on() { s.warm() } else { Ok(()) }
        });
        if let Err(error) = warm {
            return Err(super::scene_workers::failed(error, s.shutdown_inner()));
        }
        println!("realm stage open complete in {:.0} ms (including warm)", t_open.elapsed().as_secs_f64() * 1e3);
        Ok(s)
    }

    /// HOST POLICY (start screen): the open draws each stage without presenting until its window
    /// is resident (terrain drawn, models bound, no on-screen hole), so the first presented frame shows the whole
    /// stage. GPU run 33: the stage window took 163 frames and 11.6 s after the open to become resident (the foliage
    /// pipelines and the first stage frame block the frame thread), all of it presented before. The preset's particle
    /// instances age by these frames; the cinematic camera clock starts at the first presented frame.
    /// `D2R_FE_WARM=0`: the former behaviour (frames presented from the open on).
    fn warm(&mut self) -> Result<(), String> {
        let (active, hero) = (self.active, self.hero);
        let t0 = Instant::now();
        // With the first shown stage known, only that stage is warmed here.
        let first = FIRST_SHOWN.lock().unwrap_or_else(|p| p.into_inner()).take()
            .filter(|&s| s < self.stages.len() && !std::env::var("D2R_FE_WARM_SHOWN").is_ok_and(|v| v.trim() == "0"));
        let order: Vec<usize> = match first {
            Some(s) => vec![s],
            None => (0..self.stages.len()).collect(),
        };
        let warm_prestage = !std::env::var("D2R_FE_PRESTAGE_WARM").is_ok_and(|v| v.trim() == "0");
        let device = self.scene.dev.device.clone();
        let skin_spot_stages: Vec<bool> = self.stages.iter().map(|s| stage_uses_skin_spots(s.act, s.empty) && self.spot_shadow.is_some()).collect();
        if let (Some(first), Some(h)) = (first, self.scene.frontend.as_mut()) {
            // last in, first out: the stages in order, each stage's heroes in order
            h.prestage = (0..h.stages.len()).rev().filter(|&s| s != first).flat_map(|s| (0..h.stages[s].len()).rev().map(move |i| (s, i))).collect();
            h.stage_act1 = skin_spot_stages;
            h.ahead(&device, first);
            self.open_warm = warm_prestage;
        }
        // S7: the shown stage's window uploads alone; the windows of the other stages begin when it is uploaded. Two
        // or three large windows uploading at once share the upload path: with five acts the warm took 1.12 to 1.30 s,
        // with the shown window first 0.66 to 0.77 s (GPU result). The heroes of the other stages are then prepared in
        // presented frames, one per frame. That was 7 to 9 frames of 25 to 76 ms in the first second of the screen
        // while a hero's first staging took 26 to 69 ms; with the casters' shared part and the skin pipeline made
        // ahead (`caster_shared`) it takes 8 to 21 ms, and three frames of 26 to 33 ms were left at a 60 Hz pace.
        // `D2R_FE_UPLOAD_SHOWN_FIRST=0`: every stage window begins at once, as before.
        if let Some(first) = first.filter(|_| !std::env::var("D2R_FE_UPLOAD_SHOWN_FIRST").is_ok_and(|v| v.trim() == "0")) {
            self.scene.upload_first = Some(self.stages[first].key.to_string());
        }
        for &stage in &order {
            let warmed = self.warm_stage(stage);
            if warmed.is_err() {
                self.open_warm = false;
                self.scene.upload_first = None;
            }
            warmed?;
        }
        self.scene.upload_first = None;
        self.open_warm = false;
        (self.active, self.hero) = (active, hero);
        let now = Instant::now();
        (self.started, self.last) = (now, now);
        if let (Some(first), Some(h)) = (first, self.scene.frontend.as_mut()) {
            println!("FRONTEND warm done in {:.2} s (stage {first} of {}, the first shown; the others at their first visit, {} heroes left to prepare ahead over the next frames{}; \
                D2R_FE_WARM_SHOWN=0 warms every stage in the open, D2R_FE_WARM=0 presents from the open on)", t0.elapsed().as_secs_f64(), self.stages.len(), h.prestage.len(),
                if warm_prestage { ", the others in the warm frames (D2R_FE_PRESTAGE_WARM=0: all after the first frame)" } else { "" });
        } else {
            println!("FRONTEND warm done in {:.2} s ({} stages; D2R_FE_WARM=0 presents from the open on)", t0.elapsed().as_secs_f64(), self.stages.len());
        }
        Ok(())
    }

    /// Draws `stage` without presenting until it is resident (the warm rule of [`Self::warm`]); leaves it active.
    fn warm_stage(&mut self, stage: usize) -> Result<(), String> {
        self.active = stage;
        if let Some(w) = self.warmed.get_mut(stage) {
            *w = true; // before the frames: `frame` warms an unwarmed stage
        }
        let (t, f0) = (Instant::now(), self.frame);
        let mut resident = false;
        self.warming = true;
        // S5: with the shown stage resident, the open's warm draws further not-presented frames while each prepares a
        // hero of another stage (at most PRESTAGE_EXTRA_MS), so presented frames do not carry that work.
        let mut extra: Option<(Instant, u32)> = None;
        while t.elapsed() < Duration::from_secs(WARM_CAP_S) {
            if resident {
                let left = self.scene.frontend.as_ref().map_or((0, 0), |h| (h.prestage.len(), h.prestaged_last));
                let (since, frames) = extra.get_or_insert_with(|| (Instant::now(), 0));
                if !self.open_warm || left.0 == 0 || (*frames > 0 && left.1 == 0) || since.elapsed() >= Duration::from_millis(PRESTAGE_EXTRA_MS) {
                    break;
                }
                *frames += 1;
            }
            match self.frame(&mut |_, _, _, _| {}) {
                Ok(f) => resident = resident || f.resident,
                Err(e) => {
                    self.warming = false;
                    return Err(e);
                }
            }
        }
        self.warming = false;
        println!("FRONTEND warm stage {} ({}): {} in {} frames, {:.2} s, not presented{}", stage, self.stages[stage].key,
            if resident { "resident" } else { "NOT resident at the cap" }, self.frame - f0, t.elapsed().as_secs_f64(),
            extra.filter(|e| e.1 > 0).map_or(String::new(), |(since, frames)| format!(" ({frames} of the frames, {:.2} s, after it was resident, for heroes of other stages)", since.elapsed().as_secs_f64())));
        Ok(())
    }

    /// The CPU part of [`Self::open`] without a device: builds every stage and loads every hero and held item, so the
    /// game file mirror and the file cache are warm before a GPU hold. Returns the window and look counts.
    pub fn prepare(root: &Path, specs: &[StageSpec]) -> Result<[usize; 3], String> {
        let _scope = StageScope { _host: crate::stage_policy::HostScope::acquire(crate::stage_policy::Host::Prepare)?, preload: Default::default() };
        if let Some(g) = d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)? {
            eprintln!("realm GAMEFILES mirror {}", g.mirror().display());
        }
        let bases = d2r_map::terrain_packet::BiomeBases::default();
        let stages: Vec<StageState> = specs.iter().enumerate().map(|(i, s)| StageState::build(root, i, s, &bases)).collect::<Result<_, _>>()?;
        let heroes = FrontendHeroes::load(root, &specs.iter().map(|s| s.heroes.clone()).collect::<Vec<_>>())?;
        let hero_fx_plan = hero_fx::plan(root, specs);
        println!("realm hero clip effects: {} programs over {} heroes ({} notes)", hero_fx_plan.programs.len(), hero_fx_plan.entities.len(), hero_fx_plan.notes.len());
        fx::set_hero_programs(hero_fx_plan.programs);
        // The front-end particle entry packs here, outside the GPU hold (the stage opens lit).
        match fx::warm(root, true) {
            Ok(n) => println!("realm front-end particles prepared: {n} programs load (stage {} + hero clip programs)", fx::PROGRAMS.len()),
            Err(e) => println!("realm front-end particles WITHHELD ({e})"),
        }
        Ok([stages.len(), heroes.looks.len(), heroes.items.len()])
    }

    /// The stage and its shown hero (None: every hero) drawn from the next frame on.
    pub fn select(&mut self, stage: usize, hero: Option<usize>) -> Result<(), String> {
        if stage >= self.stages.len() {
            return Err(format!("realm: stage {stage} of {}", self.stages.len()));
        }
        self.active = stage;
        self.hero = hero;
        self.hide_heroes = false;
        Ok(())
    }

    /// Select `stage` with zero heroes drawn (e.g. while a newly created or updated
    /// Character Select hero loads asynchronously on `Members`, or when no online character is selected).
    pub fn select_empty(&mut self, stage: usize) -> Result<(), String> {
        if stage >= self.stages.len() {
            return Err(format!("realm: stage {stage} of {}", self.stages.len()));
        }
        self.active = stage;
        self.hero = None;
        self.hide_heroes = true;
        Ok(())
    }

    /// The chosen create hero (slot index of the shown stage; None: none): it plays `CharSel_ToSelected`, then
    /// loops `CharSel_Selected`.
    pub fn choose(&mut self, hero: Option<usize>) {
        if let Some(h) = self.scene.frontend.as_mut() {
            h.chosen = hero;
        }
    }

    /// A hidden create menu must not resume a retained action on its next visit.
    pub fn leave_class_menu(&mut self) {
        if let Some(h) = self.scene.frontend.as_mut() {
            if h.leave_create() {
                self.hero_fx.frame(h, self.active, &mut self.scene.p_streamer, &self.scene.args.root);
            }
        }
    }

    pub fn stage_names(&self) -> Vec<String> {
        self.stages.iter().map(|s| s.name.clone()).collect()
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.scene.dev.device
    }

    /// Diagnostics (`frontend-stage --fx-off`): the live particle programs with their instance counts.
    pub fn programs(&self) -> Vec<(String, usize)> {
        let mut out: BTreeMap<String, usize> = BTreeMap::new();
        for i in self.scene.p_streamer.instances.values() {
            *out.entry(i.key.clone()).or_default() += 1;
        }
        out.into_iter().collect()
    }

    /// Diagnostics: moves the live instances of `program` out of the particle streamer (not drawn until
    /// [`Self::restore_programs`]). Returns the moved count.
    pub fn stash_program(&mut self, program: &str) -> usize {
        let serials: Vec<u64> = self.scene.p_streamer.instances.iter().filter(|(_, i)| i.key == program).map(|(s, _)| *s).collect();
        for s in &serials {
            if let Some(i) = self.scene.p_streamer.instances.remove(s) {
                self.stashed.push((*s, i));
            }
        }
        serials.len()
    }

    /// Diagnostics: puts every stashed particle instance back.
    /// Diagnostics: an isolation case for the sky and tower brightness (`isolate`); the default case restores the stage.
    pub fn isolate(&mut self, case: isolate::Case) -> Result<(), String> {
        self.restore_programs();
        for (key, _) in self.programs() {
            if case.nofx || (case.noclouds && key.ends_with("_clouds")) {
                self.stash_program(&key);
            }
        }
        self.isolate.apply(&mut self.scene, case)
    }

    pub fn restore_programs(&mut self) {
        for (s, i) in self.stashed.drain(..) {
            self.scene.p_streamer.instances.insert(s, i);
        }
        self.scene.p_streamer.light_watches = Default::default();
    }

    /// The scene's instance, device and queue (a window presenting the stage makes its surface and UI renderer on
    /// them, as the client's world window does with its host).
    pub fn gpu(&self) -> (&wgpu::Instance, &wgpu::Device, &wgpu::Queue) {
        (&self.scene.dev.instance, &self.scene.dev.device, &self.scene.dev.queue)
    }

    /// The output's presentation (SDR or the display HDR encoding) for `display_hdr::host_present`.
    pub fn presentation(&self) -> crate::display_hdr::Presentation {
        self.scene.display.display_presentation()
    }

    /// Drives live output resize for the front-end stage scene between frames (always at 100% render scale).
    pub fn resize_output(
        &mut self,
        want: Option<[u32; 2]>,
        configure: &mut dyn FnMut(&wgpu::Device, [u32; 2]) -> Result<(), String>,
    ) -> crate::world_frame::ResizeOutput {
        use super::resize::ResizePoll;
        use crate::world_frame::ResizeOutput as Out;
        const FRONTEND_SCALE: u32 = super::extent::RESOLUTION_SCALE_DEFAULT;
        let current = super::extent::ext();
        let target_output = want.filter(|w| !w.contains(&0)).unwrap_or(current);
        let want_fog2 = self.isolate.fog2();
        let want_key = (target_output != current).then_some((target_output, want_fog2));
        let r = &mut self.resize;
        if want_key != r.want {
            r.want = want_key;
            r.generation += 1;
            r.candidate = None;
        }
        let Some((output, fog2)) = want_key else {
            r.state.request(None);
            let _ = self.scene.poll_resize(&mut r.state);
            return Out::Idle;
        };
        if r.rejected == Some(r.generation) {
            return Out::Idle;
        }
        if fog2 != r.kit_atmo_fog2 {
            if let Some((_, _, atmo)) = self.scene.kit_inputs.as_mut() {
                if fog2 {
                    if r.cached_frontend_atmo.is_none() {
                        match crate::map_atmosphere::AtmospherePrograms::prepare_frontend(
                            &self.scene.args.root,
                            &self.scene.dev.device.limits(),
                        ) {
                            Ok(programs) => r.cached_frontend_atmo = Some(programs),
                            Err(error) => {
                                let reason = format!("front-end atmosphere programs unavailable: {error}");
                                eprintln!("realm live resize: generation {} to {output:?} refused: {reason}", r.generation);
                                r.rejected = Some(r.generation);
                                r.state.request(None);
                                return Out::Rejected(reason);
                            }
                        }
                    }
                    if r.saved_gameplay_atmo.is_none() {
                        r.saved_gameplay_atmo = Some(std::sync::Arc::clone(atmo));
                    }
                    *atmo = std::sync::Arc::clone(r.cached_frontend_atmo.as_ref().expect("prepared above"));
                    r.kit_atmo_fog2 = true;
                } else if let Some(gameplay) = r.saved_gameplay_atmo.as_ref() {
                    *atmo = std::sync::Arc::clone(gameplay);
                    r.kit_atmo_fog2 = false;
                }
            }
        }
        let request = self.scene.resize_request(r.generation, output, FRONTEND_SCALE);
        if r.candidate.as_ref().is_some_and(|c| c.generation != r.generation || !self.scene.ready_resize(&r.state, c)) {
            r.candidate = None;
        }
        r.state.request(Some(request));
        if r.candidate.is_none() {
            match self.scene.poll_resize(&mut r.state) {
                ResizePoll::Idle | ResizePoll::Pending { .. } => return Out::Pending,
                ResizePoll::Rejected { generation, reason } => {
                    eprintln!("realm live resize: generation {generation} to {output:?} (scale {FRONTEND_SCALE}%) refused: {reason}");
                    r.rejected = Some(r.generation);
                    r.state.request(None);
                    return Out::Rejected(reason);
                }
                ResizePoll::Ready(ready) => r.candidate = Some(ready),
            }
        }
        let mut candidate = r.candidate.take().expect("prepared live resize candidate");
        let output_changed = output != current;
        let accepted = self.scene.with_resize_candidate(&r.state, &mut candidate, |device| {
            if output_changed {
                configure(device, output).map_err(Into::into)
            } else {
                Ok(())
            }
        });
        match accepted {
            Ok(None) => {
                r.candidate = Some(candidate);
                Out::Pending
            }
            Err(error) => {
                let reason = error.to_string();
                eprintln!("realm live resize: generation {} to {output:?} (scale {FRONTEND_SCALE}%) not applied: {reason}", r.generation);
                r.rejected = Some(r.generation);
                r.state.request(None);
                Out::Rejected(reason)
            }
            Ok(Some(())) => {
                let render = candidate.render;
                let committed = self.scene.commit_resize(&mut r.state, candidate);
                let active_fog2 = r.kit_atmo_fog2;
                r.want = None;
                self.captures = None;
                self.lobby_schedule = Default::default();
                self.isolate.reset_after_resize(active_fog2);
                eprintln!("realm live resize: generation {} committed at frame {}: output {committed:?}, scene render {render:?} ({FRONTEND_SCALE}%)", r.generation, self.frame);
                Out::Committed(committed)
            }
        }
    }

    /// One frame of the selected stage from its Camera3D.
    pub fn frame(&mut self, present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture)) -> Result<Frame, String> {
        self.view = 0;
        self.warm_visit()?;
        self.frame_depth(true, &mut |d, q, e, t, _| present(d, q, e, t))
    }

    /// The first visit of a stage the open did not warm draws it without presenting
    /// until it is resident (the open's warm rule, paid at the visit; its heroes were prepared ahead).
    fn warm_visit(&mut self) -> Result<(), String> {
        if !warm_on() || self.warmed.get(self.active).copied().unwrap_or(true) {
            return Ok(());
        }
        let (stage, hero) = (self.active, self.hero);
        let r = self.warm_stage(stage);
        self.hero = hero;
        r
    }

    /// One frame of capture view `view` of the selected capture stage (its camera moved by view x `captureOffset`),
    /// kept as that view's capture at `size` pixels (the image's size; [`capture`]). `present` gets the full
    /// frame as [`Self::frame`] does. The capture is drawn by [`Self::draw_capture`].
    pub fn capture(&mut self, view: u32, size: [u32; 2], present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture)) -> Result<Frame, String> {
        self.lobby_schedule.invalidate(view as usize);
        self.capture_frame(view, size, true, present)
    }

    fn capture_frame(&mut self, view: u32, size: [u32; 2], diagnostics: bool, present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture)) -> Result<Frame, String> {
        if self.stages[self.active].capture_offset.is_none() {
            return Err(format!("realm: stage {} is not a capture stage", self.stages[self.active].name));
        }
        self.warm_visit()?;
        let format = self.scene.display.display_presentation().format();
        let mut caps = match self.captures.take() {
            Some(c) => c,
            None => capture::Captures::new(&self.scene.dev.device, format),
        };
        self.view = view;
        let mut built: Result<(), String> = Err("no frame was presented".into());
        let r = self.frame_depth(diagnostics, &mut |d, q, e, t, depth| {
            built = caps.build(d, q, e, t, depth, view, size);
            present(d, q, e, t);
        });
        self.view = 0;
        self.captures = Some(caps);
        let r = r?;
        built?;
        Ok(r)
    }

    /// Refresh at most one portrait and composite every current capture over the lobby underlay.
    pub fn lobby_capture(&mut self, placements: &[LobbyCapture], swap: &wgpu::Texture) -> Result<LobbyFrame, String> {
        use capture_schedule::{Request, VIEW_COUNT};

        let Some(stage) = self.capture_stage() else { return Ok(LobbyFrame::default()) };
        let extent = [swap.width(), swap.height()];
        let heroes = self.scene.frontend.as_ref().ok_or("realm: the stage has no heroes")?;
        let mut requests = [None; VIEW_COUNT];
        for &LobbyCapture { view, slot, rect } in placements {
            let entry = requests.get_mut(view as usize).ok_or_else(|| format!("realm: no capture view {view}"))?;
            if entry.is_some() {
                return Err(format!("realm: duplicate capture view {view}"));
            }
            if capture::clip(rect, extent).is_none() {
                continue;
            }
            let actor = heroes.stages[stage].get(slot).ok_or("realm: capture actor slot")?;
            let size = [rect[2].round().max(1.) as u32, rect[3].round().max(1.) as u32];
            *entry = Some(Request { slot, revision: actor.revision, size });
        }

        let mut frame = LobbyFrame::default();
        if let Some(view) = self.lobby_schedule.next(Instant::now(), &requests) {
            let request = requests[view].expect("the scheduler selected a requested view");
            self.select(stage, Some(request.slot))?;
            self.choose(None);
            match self.capture_frame(view as u32, request.size, false, &mut |_, _, _, _| {}) {
                Ok(f) if f.presented && f.drawn[0] == 1 => {
                    self.lobby_schedule.complete(view, request, Instant::now());
                    frame.refreshed = Some(view as u32);
                }
                Ok(_) => {}
                Err(e) => frame.capture_error = Some(e),
            }
        }

        let Some(captures) = self.captures.as_mut() else { return Ok(frame) };
        let ready: Vec<_> = placements.iter().filter_map(|p| {
            self.lobby_schedule.visible(p.view as usize).then_some((p.view, p.rect))
        }).collect();
        if !ready.is_empty() {
            let device = &self.scene.dev.device;
            let queue = &self.scene.dev.queue;
            let target = swap.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("realm lobby captures") });
            frame.drawn = captures.draw_many(device, queue, &mut encoder, &target, swap.format(), extent, &ready)?;
            queue.submit([encoder.finish()]);
        }
        Ok(frame)
    }

    /// Whether the front-end tint pipelines (keys 112 / 104) are ready (or unneeded/withheld).
    pub fn tint_ready(&self) -> bool {
        self.scene.frontend.as_ref().map_or(true, |h| h.tint_ready())
    }

    /// The late look of capture view `view` (0..8) of the capture stage: `look` is (class name, the statstring's
    /// 11 appearance components), None for an empty view. The look loads on the member loader thread (no frame
    /// stall); returns the stage's slot that shows it once it is loaded (select it, then [`Self::capture`]).
    pub fn lobby_member(&mut self, view: u32, look: Option<(&str, [u8; 11])>) -> Result<Option<usize>, String> {
        self.lobby_member_colored(view, look.map(|(c, g)| (c, g, [0xFF; 11])))
    }

    /// [`Self::lobby_member`] with the 11 statstring item color bytes.
    pub fn lobby_member_colored(&mut self, view: u32, look: Option<(&str, [u8; 11], [u8; 11])>) -> Result<Option<usize>, String> {
        self.lobby_member_confirmed(view, look, &[])
    }

    /// The local roster's validated equipped (code, body location) pairs for this exact look.
    /// Empty for a missing or unconfirmed look. Chat members always use the compact appearance.
    pub fn lobby_member_confirmed(&mut self, view: u32, look: Option<(&str, [u8; 11], [u8; 11])>, worn: &[(String, String)]) -> Result<Option<usize>, String> {
        let lobby = self.stages.iter().position(|s| s.capture_offset.is_some()).ok_or("realm: no capture stage")?;
        let lo = self.stages[lobby].loaders.iter().find(|l| l.view == view).ok_or_else(|| format!("realm: the capture stage has no view {view}"))?;
        let place = (lobby, std::array::from_fn(|i| lo.at[i] + self.stages[lobby].t[i]), lo.yaw_degrees);
        self.late(&format!("lobby{view}"), look, if view == 0 { worn } else { &[] }, place)
    }

    /// Dynamically load a select-stage hero when its
    /// roster look changed after the stage opened (e.g. Save & Exit after changing gear, or Create/Convert).
    pub fn select_hero(&mut self, stage: usize, name: &str, look: Option<(&str, [u8; 11])>) -> Result<Option<usize>, String> {
        self.select_hero_colored(stage, name, look.map(|(c, g)| (c, g, [0xFF; 11])))
    }

    /// [`Self::select_hero`] with the 11 statstring item color bytes.
    pub fn select_hero_colored(&mut self, stage: usize, name: &str, look: Option<(&str, [u8; 11], [u8; 11])>) -> Result<Option<usize>, String> {
        self.select_hero_confirmed(stage, name, look, &[])
    }

    /// The local roster's validated equipped (code, body location) pairs for this exact look.
    /// Empty for a missing or unconfirmed look. Chat members always use the compact appearance.
    pub fn select_hero_confirmed(&mut self, stage: usize, name: &str, look: Option<(&str, [u8; 11], [u8; 11])>, worn: &[(String, String)]) -> Result<Option<usize>, String> {
        let st = self.stages.get(stage).ok_or_else(|| format!("realm: stage {stage} of {}", self.stages.len()))?;
        let lo = st.loaders.first().ok_or_else(|| format!("realm: select stage {stage} has no hero loader"))?;
        let place = (stage, std::array::from_fn(|i| lo.at[i] + st.t[i]), lo.yaw_degrees);
        self.late(&format!("select-{}-{}", stage, name.to_ascii_lowercase()), look, worn, place)
    }

    /// A late look for `key` at `place` (`members`): requests it, places the finished loads, returns its slot once
    /// it shows the wanted look.
    fn late(&mut self, key: &str, look: Option<(&str, [u8; 11], [u8; 11])>, worn: &[(String, String)], place: members::Place) -> Result<Option<usize>, String> {
        let heroes = self.scene.frontend.as_mut().ok_or("realm: the stage has no heroes")?;
        let members = self.members.get_or_insert_with(|| members::Members::start(self.scene.args.root.clone(), heroes.seed()));
        members.want(key, look.map(|(c, g, col)| (c.to_string(), g, col, worn.to_vec())), place);
        for l in members.poll() {
            let current = members.is_current(&l);
            match l.look {
                Ok(m) => {
                    if m.new_set
                        && let Some(inputs) = crate::fur_shared::Inputs::of(&m.set)
                    {
                        crate::fur_shared::start(&self.scene.dev.owner, &self.scene.args.root, vec![inputs], "late hero looks");
                    }
                    // The loader shared these resources even if another request superseded this actor.
                    for (unit, models, n) in m.items {
                        heroes.items.entry(unit).or_insert((models, n));
                    }
                    for (unit, rigs) in m.rigs {
                        heroes.item_rigs.entry(unit).or_insert(rigs);
                    }
                    let Some((stage, at, yaw)) = members.place(&l.key).filter(|_| current) else { continue };
                    let slot = heroes.put_slot(stage, members.slot(&l.key), m.key.clone(), m.set, &m.hero, at, yaw)?;
                    println!("realm late {} look {} ({}): stage {stage} slot {slot}", l.key, m.key, if m.new_set { "loaded" } else { "shared" });
                    members.shown(&l.key, slot);
                }
                Err(e) if current => {
                    println!("realm late {} look refused: {e}", l.key);
                    members.refused(&l.key);
                }
                Err(_) => {}
            }
        }
        Ok(members.ready(key))
    }

    /// The capture stage's index, if any.
    pub fn capture_stage(&self) -> Option<usize> {
        self.stages.iter().position(|s| s.capture_offset.is_some())
    }

    /// The capture stage's member views (preset coordinates).
    pub fn capture_loaders(&self) -> Vec<CaptureLoader> {
        self.capture_stage().map_or(vec![], |i| self.stages[i].loaders.iter().filter(|l| l.view != 0).cloned().collect())
    }

    /// The last capture of `view` (presentation format, premultiplied alpha), if any.
    pub fn capture_texture(&self, view: u32) -> Option<&wgpu::Texture> {
        self.captures.as_ref()?.texture(view)
    }

    /// Draws the last capture of `view` premultiplied over `target` (format `format`, extent `extent`) at `rect`
    /// ([x, y, w, h] pixels, clipped); false when there is none. Record it after the UI (the lobby images).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_capture(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, format: wgpu::TextureFormat, extent: [u32; 2], view: u32, rect: [f32; 4]) -> Result<bool, String> {
        let Some(c) = self.captures.as_mut() else { return Ok(false) };
        c.draw(&self.scene.dev.device, &self.scene.dev.queue, encoder, target, format, extent, view, rect)
    }

    /// [`Self::frame`] with the scene depth for the present step.
    fn frame_depth(&mut self, diagnostics: bool, present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture, &wgpu::TextureView)) -> Result<Frame, String> {
        let src = self.src.as_mut().ok_or("realm: closed")?;
        self.frame += 1;
        if self.frame == 1 {
            d2r_assets::hitch::mark_frame_thread(); // the timing spans of this thread count as frame-thread spans
        }
        let now = Instant::now();
        let raw_dt = now.duration_since(self.last).as_secs_f32();
        let dt = crate::map_particles::castspawn::clamp_frame_dt(raw_dt, self.warming);
        let dt = xr::fixed_dt().unwrap_or(dt);
        self.last = now;
        // The stage's world clock: the preset's particle instances age by it (they spawn at the window bind and stay
        // at frame 0, with nothing alive, while it holds) and the camp fire lights sample it. The environment clock
        // (time of day) is not advanced.
        self.scene.step_world_time(f64::from(dt));
        let stage = &self.stages[self.active];
        vis::select_variant(&mut self.scene.env, &stage.camera.vis);
        if fe_display_profile_on() {
            if let Ok(lut) = self.scene.env.grading_lut() {
                match self.scene.display.sync_grading_lut(&self.scene.dev.queue, &self.scene.args.root, &lut) {
                    Ok(true) => println!("realm display grading LUT -> {lut}"),
                    Ok(false) => {}
                    Err(e) => eprintln!("realm display grading LUT {lut} WITHHELD ({e})"),
                }
            }
            if let Ok(bloom) = self.scene.env.bloom_fields() {
                match self.scene.display.sync_bloom(&self.scene.dev.queue, bloom) {
                    Ok(true) => println!("realm display bloom -> {bloom:?}"),
                    Ok(false) => {}
                    Err(e) => eprintln!("realm display bloom {bloom:?} WITHHELD ({e})"),
                }
            }
        }
        self.scene.light_sources.active_spot_piece = Some(stage.piece);
        let key = stage.key.to_string();
        let bounds = src.tiles.iter().find(|t| t.key == key).map(|t| t.bounds).ok_or_else(|| format!("realm: window {key} left the source"))?;
        src.anchor = Some([stage.focus[0], stage.focus[2]]);
        src.anchor_focus = None;
        // Draw test: overlap with the stage window ([xmin, zmin, xmax, zmax]; a terrain window's bounds are its
        // mesh extent, the tile's its 16-tile square). Other stages lie pieces away.
        let classes: Vec<(usize, Class, u64)> = (0..src.tiles.len()).map(|i| (i, Class::Visible, 0)).collect();
        // a capture view: the camera moved by view x captureOffset (`stage3d::LobbyStage::eye`)
        let view_t = stage.capture_offset.map_or(stage.t, |o| std::array::from_fn(|i| stage.t[i] + self.view as f32 * o[i]));
        let f = stage.camera.frame(view_t, stage.near, self.started.elapsed().as_secs_f32());
        let f = xr::eye_frame(f);
        let empty = stage.empty;
        if let Some(h) = self.scene.frontend.as_mut() {
            if self.hide_heroes {
                h.active = None;
            } else if stage.capture_offset.is_some() {
                h.show_capture(self.active, self.hero, now)?;
            } else {
                h.show(self.active, self.hero, dt)?;
            }
            h.prestage_now = std::mem::take(&mut self.idle);
            h.prestage_warm = self.open_warm && self.warming;
        }
        if let Some(h) = self.scene.frontend.as_mut() {
            self.hero_fx.frame(h, self.active, &mut self.scene.p_streamer, &self.scene.args.root);
        }
        self.hero_fx.prepare_attachments(&mut self.scene, &f.projection);
        // The stage window's Standard draws read the private grid too (report 22: the spots reach the mud path).
        if let Some(ss) = self.spot_shadow.as_mut() {
            ss.receive(&mut self.scene, &key);
        }
        // The spot shadow maps, receiver matrices and private grid of this frame (submitted before the scene frame).
        if let Some(ss) = self.spot_shadow.as_mut()
            && let Err(e) = ss.frame(&self.scene, &f, &key)
        {
            println!("realm spot shadow pass STOPPED ({e}): the receivers keep their last maps");
            self.spot_shadow = None;
        }
        crate::spot_shadow::select_act1_skin(stage_uses_skin_spots(stage.act, stage.empty) && self.spot_shadow.is_some());
        // HOST POLICY: the required unit light record stands far below the stage, so only the stage's own lights
        // light it (the cinematic has no unit light).
        self.scene.set_player([stage.focus[0], stage.focus[1] - UNIT_LIGHT_DEPTH, stage.focus[2]], false, dt);
        let mut presented = false;
        let mut hand = |d: &wgpu::Device, q: &wgpu::Queue, e: &mut wgpu::CommandEncoder, t: &wgpu::Texture, i: gameplay_nr::SceneInputs<'_>| {
            presented = true;
            present(d, q, e, t, i.depth);
        };
        let st = self
            .scene
            .frame(src, &classes, &f, stage.focus, &|b| b[0] < bounds[2] && b[2] > bounds[0] && b[1] < bounds[3] && b[3] > bounds[1], self.frame, false, gameplay_nr::Mode::Legacy, &mut hand)
            .map_err(|e| e.to_string())?;
        // Withheld or refused items of the stage windows (diagnostics; counts and kinds only).
        for e in &self.scene.events[self.seen.min(self.scene.events.len())..] {
            // Until the stage window is resident: its scene events with their time (the start delay; kinds and counts).
            if self.resident_frame.is_none() && e.get("event").and_then(|v| v.as_str()) != Some("upload_progress") {
                let full = e.to_string();
                println!("FRONTEND pre-resident {:.2} s frame {}: {}", self.started.elapsed().as_secs_f64(), self.frame, full.chars().take(600).collect::<String>());
            }
            if e.get("withheld").is_some_and(|w| !w.is_null()) || e.get("refused").is_some() {
                println!("realm scene event {e}");
            }
        }
        self.seen = self.scene.events.len();
        // The foliage pairs (their pipelines are created on the pair threads, `foliage_pipes`) have arrived or been
        // refused: without it the warm ended before the foliage drew (GPU run 37: 0 foliage draws in the shot).
        // Both mesh kinds (GPU run 38: foliage20 founded at 2.6 s, the raw24 pair with its opaque and caster passes came later).
        let foliage = !self.scene.args.foliage
            || [false, true].iter().all(|&k| self.scene.foliage_kind_refused[usize::from(k)].is_some() || self.scene.foliage_shared.as_ref().is_some_and(|fs| fs.has_kind(k)));
        // a biome-only stage has no placement: no bound models and no foliage pair is founded for it
        let resident = st.terrain_drawn_keys.contains(&key) && (empty || (self.scene.bound_models.contains_key(&key) && foliage)) && st.onscreen_missing == 0;
        let frame_ms = now.elapsed().as_secs_f64() * 1e3;
        if self.resident_frame.is_none() && frame_ms > 100.0 {
            let phases: Vec<String> = super::scene::PHASES.iter().zip(st.phases.iter()).filter(|p| *p.1 > 5.0).map(|(n, v)| format!("{n} {v:.0}")).collect();
            let (spans, dropped) = d2r_assets::hitch::take();
            println!("FRONTEND pre-resident slow frame {}: {frame_ms:.0} ms (scene phases ms over 5: {phases:?}; timing spans: {}{})", self.frame,
                d2r_assets::hitch::summary(&spans, 8), if dropped > 0 { format!(", {dropped} dropped") } else { String::new() });
        } else {
            let _ = d2r_assets::hitch::take();
        }
        if !resident && self.resident_frame.is_none() && (self.frame <= 3 || self.frame % 20 == 0) {
            println!("FRONTEND pre-resident {:.2} s frame {}: terrain drawn {:?}, models bound {}, window bound {} (waits {:?}), onscreen missing {}, uploads pending {}, model draws {}",
                self.started.elapsed().as_secs_f64(), self.frame, st.terrain_drawn_keys, self.scene.bound_models.contains_key(&key), self.scene.bound.contains_key(&key),
                self.scene.missing_open.get(&key).map(|m| &m.1), st.onscreen_missing, st.uploads_pending, st.model_draws);
        }
        if resident && self.resident_frame.is_none() {
            self.resident_frame = Some(self.frame);
            let primed = std::mem::take(&mut src.first_frame);
            println!("FRONTEND first resident frame {}: {:.2} s after the open ({})", self.frame, self.started.elapsed().as_secs_f64(),
                if primed { "primed uploads before it" } else { "paced uploads" });
        }
        self.idle = resident && presented && !self.warming;
        let drawn = self.scene.frontend.as_ref().map_or([0; 2], |h| h.drawn);
        if !diagnostics {
            return Ok(Frame { view_matrix: f.view, frame: self.frame, presented, resident, drawn, state: String::new() });
        }
        // Front-end particle instances: [in the frustum, with a native simulation] per program, and the native errors.
        let ps = &self.scene.p_streamer;
        let fx_vis: Vec<[usize; 2]> = fx::PROGRAMS
            .iter()
            .map(|(p, _)| {
                let mine = || ps.instances.values().filter(|i| i.key == *p);
                [
                    mine().filter(|i| crate::map_particles::visible(&i.world_bounds, &f.view, &f.projection)).count(),
                    mine().filter(|i| ps.native.as_ref().is_some_and(|n| n.sims.contains_key(&i.serial))).count(),
                ]
            })
            .collect();
        let fx_errors: Vec<String> = ps.native.as_ref().map_or(vec!["no native set".into()], |n| n.report().errors.iter().take(3).map(|e| e.chars().take(160).collect()).collect());
        let fx_bounds: Vec<[f32; 6]> = ps.instances.values().filter(|i| i.key == fx::FIRE).map(|i| i.world_bounds).collect();
        let state = format!("terrain drawn {:?} skipped {:?}, models bound {}, window bound {} (waits {:?}), onscreen missing {:?} parts {:?}, visible {}, uploads pending {}, model draws {}, foliage draws {}, particle draws {}, particle instances {} (front-end programs {:?}, [frustum, native] {fx_vis:?}, native errors {fx_errors:?}, fire bounds {fx_bounds:?}), {}",
            st.terrain_drawn_keys, st.terrain_skipped_keys, self.scene.bound_models.contains_key(&key), self.scene.bound.contains_key(&key),
            self.scene.missing_open.get(&key).map(|m| &m.1),
            st.onscreen_missing_keys, st.onscreen_parts_missing, st.visible, st.uploads_pending, st.model_draws, st.foliage_draws, st.particle_draws,
            self.scene.p_streamer.instances.len(),
            fx::PROGRAMS.iter().map(|(p, _)| self.scene.p_streamer.instances.values().filter(|i| i.key == *p).count()).collect::<Vec<_>>(),
            self.spot_shadow.as_ref().map_or("spot shadow pass off".into(), |s| s.state()));
        let state = format!("{state}, {}", self.hero_fx.state());
        Ok(Frame { view_matrix: f.view, frame: self.frame, presented, resident, drawn, state })
    }

    /// Drains the scene and joins the source.
    pub fn close(self) -> Result<(), String> { self.close_with_status(Ok(())) }

    pub fn close_leased(self, previous: Result<(), String>, expected_serial: u64,
        gpu: &std::sync::Arc<super::app_device::AppGpu>,
        retained: &std::sync::Arc<super::app_device::ImmutableRetention>)
        -> Result<super::app_device::ClosedStageGpu, String> {
        let identity = self.app.as_ref().map(|app| app.stage_identity());
        let matched = identity.as_ref().is_some_and(|id| id.scene_serial() == expected_serial &&
            std::sync::Arc::ptr_eq(id.device(), gpu) && std::sync::Arc::ptr_eq(id.immutable(), retained));
        self.close_with_status(super::scene_workers::outcomes([
            previous, matched.then_some(()).ok_or_else(|| "Stage reservation serial or owner changed".into())
        ]))?;
        identity.ok_or_else(|| "live Stage had no app device ticket".into())
    }

    fn close_with_status(mut self, previous: Result<(), String>) -> Result<(), String> {
        let app=self.app.take();
        let identity = app.as_ref().map_or(Ok(()), |a| a.health(&self.scene.dev).map(|_| ()));
        let queue = self.scene.dev.queue.clone();
        let mut scope = self.scope.take();
        let registry = scope.as_ref().ok_or_else(|| "missing Stage host scope".to_owned())
            .and_then(|s| s._host.checked_stage_registry());
        let source = self.src.is_some().then_some(()).ok_or_else(|| "missing live Stage source".to_owned());
        let stage_route = (self.scene.generated.is_some() && self.scene.census_job.is_none() &&
            !self.scene.args.player_actor && self.scene.cows.is_none() &&
            self.scene.ground_items.is_none() && self.scene.objects.is_none())
            .then_some(()).ok_or_else(|| "unverified producer on non-Stage scene route".to_owned());
        if let Some(s) = &scope { s._host.seal_jobs(); }
        let fx = scope.as_mut().map_or(Ok(()), |s| s.preload.finish());
        let device = self.scene.dev.device.clone();
        let shut = self.shutdown_inner();
        drop(self);
        let jobs = scope.as_ref().map_or(Ok(()), |s| s._host.finish_jobs());
        super::scene::reset_session_render_state(app.is_some());
        let hair = super::client::release_device_caches();
        let (sent, received) = std::sync::mpsc::channel();
        queue.submit(std::iter::empty::<wgpu::CommandBuffer>()); // Flush any pending queue writes.
        queue.on_submitted_work_done(move || { let _ = sent.send(()); });
        let idle = super::client::finish_render_device(&device);
        // Another thread's poll can take this closure and run it after the wait above returns.
        use crate::host_jobs::upload_epoch::{RETIRE_LIMIT, poll_until};
        let batch = poll_until("the Stage queue completion", RETIRE_LIMIT, |step| match received.recv_timeout(step) {
            Ok(()) => Ok(true),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => super::client::poll_render_device(&device).map(|()| false),
            Err(e) => Err(format!("Stage queue completion dropped without a run: {e}")),
        });
        let result=super::scene_workers::outcomes([previous, identity, registry, source, stage_route, shut, fx, jobs, hair, idle, batch, scope.as_ref().map_or(Ok(()), |s| s._host.uploads_after_poll(|| super::client::poll_render_device(&device)))]);
        drop(scope);
        match app {Some(a)=>a.finish(result),None=>result}
    }

    fn shutdown_inner(&mut self) -> Result<(), String> {
        self.resize.want = None;
        self.resize.candidate = None;
        self.resize.state.finish();
        self.scene.stop_worker_ingress();
        if self.scene.sr.is_none() {
            let out = super::extent::ext();
            super::sr::live_scale_config(out, out);
        }
        let source = self.src.take().map_or(Ok(()), |s| s.shutdown().map_err(|e| e.to_string()));
        let portraits = self.members.as_mut().map_or(Ok(()), |members| members.finish());
        let workers = self.scene.finish_workers();
        super::scene_workers::outcomes([source, workers, portraits])
    }
}

impl StageState {
    /// The producer's copy (shared assembly and inputs).
    fn copy(&self) -> Self {
        Self {
            name: self.name.clone(),
            act: self.act,
            piece: self.piece,
            key: self.key,
            t: self.t,
            near: self.near,
            camera: self.camera.clone(),
            focus: self.focus,
            assembly: self.assembly.clone(),
            detail_places: self.detail_places.clone(),
            base: self.base.clone(),
            compute_input: self.compute_input.clone(),
            counts: self.counts,
            empty: self.empty,
            capture_offset: self.capture_offset,
            loaders: self.loaders.clone(),
        }
    }
}

#[cfg(test)]
mod stage_policy_installed {
    use super::*;

    /// Neither preset needs a Blood Moor bundle. Create uses only front-end programs.
    /// Select also needs the camp catalogue for the low ambient haze and the tiki torch.
    #[test]
    #[ignore = "requires installed D2R presets and their prefabs"]
    fn installed_presets_need_no_map_particles() {
        let root = std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        d2r_assets::gamefiles::require();
        let placed: BTreeSet<String> = crate::map_particles::BUNDLES.iter().map(|(k, _)| k.to_ascii_lowercase()).collect();
        let camp: BTreeSet<String> = super::super::camp::fx::PROGRAMS.iter().map(|p| p.0.to_ascii_lowercase()).collect();
        let programs = |preset: &str| -> BTreeSet<String> {
            let source = definition(&root, preset).expect("preset");
            let mut c = Collect { root: &root, preset, act: None, offset: [0; 3], placements: vec![], entities: vec![], x: [f32::MAX, f32::MIN], prefabs: None };
            for e in source["entities"].as_array().expect("entities") {
                if component(e, "TransformDefinitionComponent").is_some() {
                    c.visit(e, Mat4::IDENTITY, &mut vec![], 0).expect("visit");
                }
            }
            vfx_programs(&c.entities).into_iter().collect()
        };
        let create = programs("data/hd/env/preset/ui/charactercreate.json");
        assert_eq!(create.len(), 5, "{create:?}");
        assert_eq!(create, fx::PROGRAMS.iter().map(|p| p.0.to_owned()).collect::<BTreeSet<_>>());
        assert!(create.iter().all(|p| p.starts_with("data/hd/vfx/particles/env/ui/")), "{create:?}");
        assert!(create.is_disjoint(&placed) && create.is_disjoint(&camp), "{create:?}");
        let acts = programs("data/hd/env/preset/ui/frontendact2.json");
        assert!(acts.is_disjoint(&placed), "{acts:?}");
        // The camp catalogue grew to include two programs already listed by the front end.
        // Distinguish shared entries from those that require the camp set.
        let packed: BTreeSet<&str> = fx::PROGRAMS.iter().chain(&fx::ACT_PROGRAMS).map(|p| p.0).collect();
        let camp_only: Vec<_> = acts.iter().filter(|p| !packed.contains(p.as_str())).map(String::as_str).collect();
        assert_eq!(camp_only, [
            "data/hd/vfx/particles/env/common/generic/fx_ambienthaze_low_10x10.particles",
            "data/hd/vfx/particles/objects/braziers/tiki_torch_1/vfx_tikitorch1_opened.particles",
        ]);
        assert!(camp_only.iter().all(|p| camp.contains(*p)), "{camp_only:?} missing from camp catalogue");
        let shared: Vec<_> = acts.intersection(&camp).filter(|p| packed.contains(p.as_str())).map(String::as_str).collect();
        assert_eq!(shared, [
            "data/hd/vfx/particles/env/common/generic/vfx_candle_light_lrg.particles",
            "data/hd/vfx/particles/objects/braziers/sewer_torch/vfx_sewertorch_neutral.particles",
        ]);
    }

    #[test]
    fn shift_collected_matches_two_pass_collect() {
        let preset = json!({
            "entities": [
                {
                    "name": "rock01",
                    "id": 7,
                    "components": [
                        {
                            "type": "TransformDefinitionComponent",
                            "position": {"x": 12.5, "y": 1.0, "z": -4.0},
                            "orientation": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0},
                            "scale": {"x": 1.0, "y": 1.0, "z": 1.0}
                        },
                        {"type": "ModelDefinitionComponent", "filename": "data/hd/env/model/test/rock01.model"},
                        {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/env/ui/fx_test.particles"}
                    ]
                }
            ]
        });
        let spec = StageSpec {
            name: "test".into(),
            preset: "data/hd/env/preset/ui/test.json".into(),
            act: None,
            biome: None,
            act_eyes: vec![],
            camera: Camera { eye: [0.; 3], yaw_degrees: 0., pitch_degrees: 0., fov_degrees: 45., vis: String::new(), ibl: String::new() },
            heroes: vec![],
            capture_offset: None,
            loaders: vec![],
        };
        let t = [320.0, 0.0, 160.0];
        let offset = [640, 0, 160];
        let mut one_pass = collect(Path::new("."), &spec, &preset, [0.; 3], [0; 3], None).expect("pass 1");
        shift_collected(&mut one_pass, &spec.preset, t, offset);
        let two_pass = collect(Path::new("."), &spec, &preset, t, offset, None).expect("pass 2");
        assert_eq!(one_pass.placements, two_pass.placements);
        assert_eq!(one_pass.entities, two_pass.entities);
        assert_eq!(one_pass.offset, two_pass.offset);
        assert!(fe_switch_on(None));
        assert!(fe_switch_on(Some("1")));
        assert!(!fe_switch_on(Some("0")));
        assert!(!fe_switch_on(Some(" 0 ")));
    }

    #[test]
    fn skin_spots_enable_on_create_and_act1_select_only() {
        assert!(stage_uses_skin_spots(None, false), "Character Create has three shadowCaster spotlights");
        assert!(stage_uses_skin_spots(Some(1), false), "Act I Character Select has shadowCaster spotlights");
        assert!(!stage_uses_skin_spots(None, true), "Lobby biome-only stage has no preset spotlights");
        for act in 2..=5 {
            assert!(!stage_uses_skin_spots(Some(act), false), "Act {act} select unchanged");
        }
    }

    #[test]
    fn warlock_weapon_unit_filter_and_item_unit_layers_preserve_grimoire_boundaries() {
        assert!(is_warlock_weapon_unit("data/hd/items/weapon/sword/falchion.json"));
        assert!(is_warlock_weapon_unit("data/hd/items/weapon/staff/short_staff.json"));
        assert!(!is_warlock_weapon_unit("data/hd/items/armor/grimoires/grimoire.json"));
        assert!(!is_warlock_weapon_unit("data/hd/items/armor/grimoires/fe_grimoire.json"));
        assert!(!is_warlock_weapon_unit("data/hd/items/armor/shield/buckler.json"));
        assert!(!is_warlock_weapon_unit("data/hd/items/armor/helmet/cap_hat.json"));

        let grimoire_json = serde_json::json!({
            "entities": [
                {"components": [{"type": "SkeletonDefinitionComponent", "filename": "data/hd/items/dropped_items/skeleton/dropped_items_grimoire.skeleton"}]},
                {"components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/items/armor/grimoires/grimoire/grimoire.model", "visibleLayers": 8}]}
            ]
        });
        let grimoire_bytes = serde_json::to_vec(&grimoire_json).unwrap();
        assert!(!has_player_item_animation(&grimoire_bytes));
        assert_eq!(
            item_unit_layers(&grimoire_bytes),
            vec![("data/hd/items/armor/grimoires/grimoire/grimoire_lod0.model".into(), 8)]
        );

        let fe_grimoire_json = serde_json::json!({
            "entities": [
                {"components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/items/armor/grimoires/grimoire/grimoire.model", "visibleLayers": 16}]}
            ]
        });
        assert_eq!(
            item_unit_layers(&serde_json::to_vec(&fe_grimoire_json).unwrap()),
            vec![("data/hd/items/armor/grimoires/grimoire/grimoire_lod0.model".into(), 16)]
        );

        let bow_json = serde_json::json!({
            "entities": [
                {"components": [{"type": "PlayerAttachedItemAnimationComponent", "stateMachineTable": []}]}
            ]
        });
        assert!(has_player_item_animation(&serde_json::to_vec(&bow_json).unwrap()));
    }

    #[test]
    fn stage_inputs_load_once_on_seed_workers_and_retire_with_each_open() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let loads = AtomicUsize::new(0);
        let host = std::thread::current().id();
        let open = || stage_inputs(true, true, || {
            assert_ne!(std::thread::current().id(), host);
            Ok(loads.fetch_add(1, Ordering::SeqCst))
        }).unwrap();
        drop(open()); // Cancelled before the first seed.
        for generation in 0..2 {
            let inputs = open();
            assert_eq!(loads.load(Ordering::SeqCst), generation);
            let barrier = std::sync::Barrier::new(3);
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| {
                        barrier.wait();
                        assert_eq!(*inputs().unwrap().unwrap(), generation);
                    });
                }
            });
            let held = Arc::downgrade(&inputs().unwrap().unwrap());
            assert_eq!(loads.load(Ordering::SeqCst), generation + 1);
            drop(inputs);
            assert!(held.upgrade().is_none());
        }
    }

    #[test]
    fn stage_inputs_propagate_failure_and_preserve_unshared_and_eager_paths() {
        let loads = std::cell::Cell::new(0);
        let fail = || -> Result<(), String> {
            loads.set(loads.get() + 1);
            Err("missing material".into())
        };
        let unshared = stage_inputs(false, false, fail).unwrap();
        assert_eq!(unshared(), Ok(None));
        assert_eq!(loads.get(), 0);
        let shared = stage_inputs(true, true, fail).unwrap();
        assert_eq!(shared().unwrap_err(), "missing material");
        assert_eq!(shared().unwrap_err(), "missing material");
        assert_eq!(loads.get(), 1);
        assert_eq!(stage_inputs(true, false, fail).err().as_deref(), Some("missing material"));
        assert_eq!(loads.get(), 2);
    }

    #[test]
    fn prepared_overlap_gates_preserve_deterministic_ordering() {
        assert!(stage_prewarm_before_prepared_ok(None, true));
        assert!(stage_prewarm_before_prepared_ok(Some("1"), true));
        assert!(stage_prewarm_before_prepared_ok(None, false));
        assert!(stage_prewarm_before_prepared_ok(Some("0"), false));
        assert!(!stage_prewarm_before_prepared_ok(Some("1"), false));
        assert!(!stage_prewarm_before_prepared_ok(Some(" 1 "), false));
    }

    #[test]
    fn overlap_with_prepared_runs_concurrently_enforces_barrier_and_joins_on_error() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;

        // Overlap enabled: independent work runs while prepared is in flight, and prepared
        // completes before `overlap_with_prepared` returns to prepared-dependent consumers.
        let (prep_started_tx, prep_started_rx) = mpsc::channel();
        let (allow_prep_tx, allow_prep_rx) = mpsc::channel();
        let prep_done = AtomicBool::new(false);
        let prep_done_ref = &prep_done;
        let (p, _wait_ms, t) = overlap_with_prepared(
            true,
            move || {
                let _ = prep_started_tx.send(());
                allow_prep_rx.recv().map_err(|e| e.to_string())?;
                prep_done_ref.store(true, Ordering::Release);
                Ok("prepared")
            },
            || {
                prep_started_rx.recv().map_err(|e| e.to_string())?;
                assert!(!prep_done.load(Ordering::Acquire), "independent work must overlap prepared");
                allow_prep_tx.send(()).map_err(|e| e.to_string())?;
                Ok("independent")
            },
        )
        .expect("overlapped barrier succeeds");
        assert_eq!((p, t), ("prepared", "independent"));
        assert!(prep_done.load(Ordering::Acquire), "prepared must finish before barrier returns");

        // Early independent error still joins the scoped prepared worker before returning.
        let (err_started_tx, err_started_rx) = mpsc::channel();
        let (err_release_tx, err_release_rx) = mpsc::channel();
        let err_prep_done = AtomicBool::new(false);
        let err_prep_done_ref = &err_prep_done;
        let err = overlap_with_prepared(
            true,
            move || {
                let _ = err_started_tx.send(());
                let _ = err_release_rx.recv();
                err_prep_done_ref.store(true, Ordering::Release);
                Ok(())
            },
            || -> Result<(), String> {
                err_started_rx.recv().map_err(|e| e.to_string())?;
                let _ = err_release_tx.send(());
                Err("stage build failed".into())
            },
        )
        .unwrap_err();
        assert_eq!(err, "stage build failed");
        assert!(err_prep_done.load(Ordering::Acquire), "scoped prepared worker must join on early error");

        // Overlap disabled (`D2R_FE_PREPARED_AHEAD=0`): prepared finishes strictly before independent starts.
        let serial_done = AtomicBool::new(false);
        let serial_done_ref = &serial_done;
        let (p, wait_ms, t) = overlap_with_prepared(
            false,
            move || {
                serial_done_ref.store(true, Ordering::Release);
                Ok(1u8)
            },
            || {
                assert!(serial_done.load(Ordering::Acquire));
                Ok(2u8)
            },
        )
        .expect("serial barrier succeeds");
        assert_eq!((p, wait_ms, t), (1, 0.0, 2));
    }
}
