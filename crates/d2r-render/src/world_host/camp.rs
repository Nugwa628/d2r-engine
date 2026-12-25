//! camp: Rogue Encampment light sources and objects for the viewer (generated pieces).
//!
//! Step 1 (this file): authored `PointLightDefinitionComponent`s of the resident pieces
//! (Rogue Encampment: the tent accent lights of pf_town_tent01/02/03) become map point
//! lights of the shared Grid26 light grid (`map_lights::MapLightSources::points`).
//!
//! The packed part of the original Point56 component occupies 48 bytes.
//! The CPU record uses the following byte offsets.
//! * +00 float3 position: the entity's composed world translation (same chain composition,
//!   offset and preset anchor as the map VFX placements, `map_vfx::decode_assembly`);
//! * +0C power * f32 bits 0x3DA2F983 (0.0795774683, ~1/4pi);
//! * +10 float3 colour * that scaled power (three separate multiplies);
//! * +1C radius (raw copy); +20 attenuation (raw copy);
//! * +24 u16 diffuseContribution, +26 u16 specularContribution: clamp to [0,1], * 65535,
//!   truncation (CVTTSS2SI);
//!   (the writer is light1124's `map_lights::point_light_record`; admission `admit_point` at T8_BYTES)
//! * +28 0xFFFFFFFF (index -1); +2C..+2F zero (Point56 default; no writer in the conversion).
//!
//! Not converted (console line `906 camp <thing> WITHHELD (<reason>)`):
//! * Positive-power spots when the spot path is disabled. Otherwise that path reports its own
//!   admission decisions during resident sync, once shadow availability is known.
//!   Zero-power spots (paired with each tent point light) are dropped silently: the original
//!   gather rejects zero RGB.
//! * lightMask (outside the packed 48 bytes; the grid shading has no mask test): reported only.
use d2r_map::generation::assembled::AssembledPiece;
use crate::map_particle_lights::{LightRenderer, admit, light_samples, light_renderers};
use crate::map_lights::{LightOwner, MapLightSources, POINT_RECORD, PointLightDefinition, T8_BYTES, WorldPointLight, point_light_record};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[path = "camp_fx.rs"]
pub mod fx;
#[path = "river_lights.rs"]
mod river_lights;

type Lookup = dyn Fn(i64) -> Result<Option<std::sync::Arc<AssembledPiece>>, String>;

/// One converted authored light (receipt + record).
#[derive(Clone, Debug)]
pub struct CampLight {
    pub label: String,
    pub position: [f32; 3],
    pub record: [u8; POINT_RECORD],
}

fn f(v: &Value) -> Option<f32> {
    v.as_f64().filter(|x| x.is_finite()).map(|x| x as f32)
}

/// Point56 packed record of one `PointLightDefinitionComponent` at a world position
/// (light1124 `map_lights::point_light_record`, the 952g definition writer).
pub fn point_record(c: &Value, position: [f32; 3]) -> Result<[u8; POINT_RECORD], String> {
    let field = |k: &str| f(&c[k]).ok_or_else(|| k.to_string());
    let col = |k: &str| f(&c["color"][k]).ok_or_else(|| format!("color.{k}"));
    let d = PointLightDefinition {
        color: [col("x")?, col("y")?, col("z")?],
        power: field("power")?,
        radius: field("radius")?,
        attenuation: field("attenuation")?,
        diffuse_contribution: field("diffuseContribution")?,
        specular_contribution: field("specularContribution")?,
    };
    point_light_record(position, &d).map_err(|e| e.to_string())
}

/// Extract authored `PointLightDefinitionComponent`s from an object definition JSON
/// (e.g. `malus.json` power 5000 radius 10, `e_flag.json` power 100 radius 15) composed with the object's root
/// world matrix (`row-vector`, translation in elements `12..15`). Off: `D2R_OBJ_LIGHTS=0`.
pub fn object_lights_from_def(def: &Value, root: &[f32; 16], label_prefix: &str) -> Vec<CampLight> {
    if std::env::var("D2R_OBJ_LIGHTS").is_ok_and(|v| v.trim() == "0") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let Some(comps) = e["components"].as_array() else { continue };
        let mut local_pos = [0.0f32; 3];
        for c in comps {
            if c["type"] == "TransformDefinitionComponent" {
                local_pos = [
                    f(&c["position"]["x"]).unwrap_or(0.0),
                    f(&c["position"]["y"]).unwrap_or(0.0),
                    f(&c["position"]["z"]).unwrap_or(0.0),
                ];
            }
        }
        for c in comps.iter().filter(|c| c["type"] == "PointLightDefinitionComponent") {
            if f(&c["power"]).unwrap_or(0.0) <= 0.0 || f(&c["radius"]).unwrap_or(0.0) <= 0.0 {
                continue;
            }
            let pos = [
                local_pos[0] * root[0] + local_pos[1] * root[4] + local_pos[2] * root[8] + root[12],
                local_pos[0] * root[1] + local_pos[1] * root[5] + local_pos[2] * root[9] + root[13],
                local_pos[0] * root[2] + local_pos[1] * root[6] + local_pos[2] * root[10] + root[14],
            ];
            let entity = e["name"].as_str().unwrap_or("");
            let label = format!("{label_prefix}:{entity} power {} radius {} mask {}", c["power"], c["radius"], c["lightMask"]);
            if let Ok(record) = point_record(c, pos) {
                out.push(CampLight { label, position: pos, record });
            }
        }
    }
    out
}

/// Authored lights of one piece assembly. `anchor`: the preset anchor the VFX path adds
/// (`map_particles::assembly_anchor`). Returns (lights, withheld lines).
pub fn piece_lights(piece: i64, a: &AssembledPiece, anchor: [f64; 3]) -> Result<(Vec<CampLight>, Vec<String>), String> {
    piece_lights_with_spot_path(piece, a, anchor, crate::spot_lights::enabled())
}

fn piece_lights_with_spot_path(piece: i64, a: &AssembledPiece, anchor: [f64; 3], spots_enabled: bool) -> Result<(Vec<CampLight>, Vec<String>), String> {
    let is_light = |c: &Value| c["type"] == "PointLightDefinitionComponent" || c["type"] == "SpotLightDefinitionComponent";
    let mut rows = Vec::new();
    let mut comps = Vec::new();
    for e in a.entities.iter().filter(|e| e.row.components.iter().any(is_light)) {
        for c in e.row.components.iter().filter(|c| is_light(c)) {
            // Same composition as map VFX: decode_assembly over a one-component stand-in row.
            let mut v = e.to_value();
            v["components"] = json!([{"type": "VfxDefinitionComponent", "filename": "camp-light.particles"}]);
            rows.push(v);
            comps.push((e.row.source.to_string(), e.row.entity.as_str().unwrap_or("").to_owned(), c.clone()));
        }
    }
    if rows.is_empty() {
        return Ok((vec![], vec![]));
    }
    let placed = d2r_map::map_vfx::decode_assembly(&json!({ "entities": rows }), anchor).map_err(|e| format!("piece {piece} light transforms: {e}"))?;
    if placed.len() != comps.len() {
        return Err(format!("piece {piece}: {} light transforms for {} components", placed.len(), comps.len()));
    }
    let (mut out, mut withheld) = (Vec::new(), Vec::new());
    for (p, (source, entity, c)) in placed.iter().zip(comps) {
        let pos = p.position().map(|x| x as f32);
        let name = source.rsplit('/').next().unwrap_or(&source).to_owned();
        if c["type"] == "SpotLightDefinitionComponent" {
            // Precomputation precedes shadow setup. Only spot_lights::sync can report the final caster decision.
            if !spots_enabled && f(&c["power"]).unwrap_or(0.0) > 0.0 {
                withheld.push(format!("906 camp spot light {name}:{entity} WITHHELD (spot path disabled)"));
            }
            continue;
        }
        let label = format!("{name}:{entity} power {} radius {} mask {}", c["power"], c["radius"], c["lightMask"]);
        match point_record(&c, pos) {
            Ok(record) => out.push(CampLight { label, position: pos, record }),
            Err(e) => withheld.push(format!("906 camp point light {name}:{entity} WITHHELD (field {e} missing or not finite)")),
        }
    }
    Ok((out, withheld))
}

/// Light-only map programs: every layer is a GeometryLight renderer, so packaging refuses them
/// ("no renderable samples") and the streamer never spawns them. lantern runs their original
/// program per placement here (native simulation, the map-effect seed and tick rules of native_particles)
/// and admits their particle Light layers like the camp fires. `D2R_CAMP_LIGHTONLY=0` off.
pub const LIGHT_ONLY: [&str; 4] = [
    "data/hd/vfx/particles/env/act2/town/fx_light_tavern_latern.particles",
    "data/hd/vfx/particles/env/common/generic/vfx_candle_light.particles",
    "data/hd/vfx/particles/env/common/generic/vfx_candle_light_lrg.particles",
    "data/hd/vfx/particles/env/act3/temple/fx_act3temple_candle_light.particles",
];
/// EffectID base of the light-only instances (HOST POLICY, as native_particles's per-instance EffectID).
const LIGHT_ONLY_EFFECT_ID: i32 = 0x4C00_0000;

/// One placed light-only program (simulation created on the first frame with a native set).
pub struct LightOnly {
    pub label: String,
    pub placement: d2r_map::map_vfx::VfxPlacement,
    /// (simulation, scene seconds at its start)
    sim: Option<(d2r_particles::pvm::EffectInstance, f64)>,
}

/// Bound light-only program: (program, capture plans, light renderers).
type LightProgram = (std::sync::Arc<d2r_particles::pvm::EffectProgram>, Vec<d2r_particles::pvm::capture::LayerPlan>, Vec<LightRenderer>);

fn light_only_on() -> bool {
    std::env::var("D2R_CAMP_LIGHTONLY").map_or(true, |v| v != "0")
}
fn norm_key(k: &str) -> String {
    k.replace('\\', "/").to_ascii_lowercase()
}
fn is_light_only_file(f: &str) -> bool {
    LIGHT_ONLY.iter().any(|l| *l == norm_key(f))
}

/// Light-only program placements of one piece (same composition as the map VFX placements).
pub fn piece_light_only(piece: i64, a: &AssembledPiece, anchor: [f64; 3]) -> Result<Vec<LightOnly>, String> {
    Ok(piece_light_only_placed(piece, a, anchor)?.into_iter().map(|(label, placement)| LightOnly { label, placement, sim: None }).collect())
}
/// The labelled light-only placements of a piece (plain data, so newly resident pieces convert beside each other).
fn piece_light_only_placed(piece: i64, a: &AssembledPiece, anchor: [f64; 3]) -> Result<Placed, String> {
    let is_light_only = |c: &Value| c["type"] == "VfxDefinitionComponent" && c["filename"].as_str().is_some_and(is_light_only_file);
    let rows: Vec<Value> = a.entities.iter().filter(|e| e.row.components.iter().any(is_light_only)).map(|e| e.to_value()).collect();
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let placed = d2r_map::map_vfx::decode_assembly(&json!({ "entities": rows }), anchor).map_err(|e| format!("piece {piece} light-only transforms: {e}"))?;
    Ok(placed
        .into_iter()
        .filter(|p| is_light_only_file(&p.filename))
        .map(|p| {
            let name = p.filename.rsplit(['/', '\\']).next().unwrap_or(&p.filename).to_owned();
            let at = p.position();
            (format!("{name} piece {piece} {}#{} at ({:.2}, {:.2}, {:.2})", p.entity, p.id, at[0], at[1], at[2]), p)
        })
        .collect())
}

/// `D2R_CAMP_SYNC_PAR=0` converts the lights of newly resident pieces one after the other on the
/// frame thread, as before.
fn sync_par() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_CAMP_SYNC_PAR").is_ok_and(|v| v.trim() == "0"))
}
/// Precompute start-piece camp lights and light-only placements off the frame thread
/// during `Scene::new` (`D2R_CAMP_LIGHTS_AHEAD=0`: computed synchronously on Frame 1 `env` phase).
pub fn camp_lights_ahead_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| camp_lights_ahead_for(std::env::var("D2R_CAMP_LIGHTS_AHEAD").ok().as_deref()))
}
fn camp_lights_ahead_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}
/// The labelled light-only placements of a piece.
pub(crate) type Placed = Vec<(String, d2r_map::map_vfx::VfxPlacement)>;
/// The converted lights and light-only placements of one newly resident piece (pure; `None`: light-only off).
pub(crate) type PieceWork = (Result<(Vec<CampLight>, Vec<String>), String>, Option<Result<Placed, String>>);
fn piece_work(p: i64, a: &AssembledPiece, anchor: [f64; 3], light_only: bool) -> PieceWork {
    (piece_lights(p, a, anchor), light_only.then(|| piece_light_only_placed(p, a, anchor)))
}
/// Pure off-frame precomputation of a start piece's lights & light-only placements.
pub(crate) fn precompute_piece(p: i64, a: &AssembledPiece, anchor: [f64; 3]) -> PieceWork {
    piece_work(p, a, anchor, light_only_on())
}

    /// Per-piece light sets following the resident pieces of the generated scene.
#[derive(Default)]
pub struct Camp {
    pieces: BTreeMap<i64, Vec<CampLight>>,
    /// Authored `PointLightDefinitionComponent`s from placed preset object JSONs
    /// (e.g. `malus.json`, `e_flag.json`), retained across `sync` and culled alongside piece lights.
    object_lights: Vec<CampLight>,
    printed: BTreeSet<String>,
    pub anchor: Option<[f64; 3]>,
    /// Particle light renderers per camp program (None: program has none / not readable).
    fire: BTreeMap<String, Option<Vec<LightRenderer>>>,
    /// Fire lights admitted on the last frame.
    pub fire_count: usize,
    /// VM cost of the camp fire simulations: (previous tick_ms sum, frames, ms sum, ms max, sims).
    vm: (f64, u64, f64, f64, usize),
    /// Light-only program placements per resident piece.
    light_only: BTreeMap<i64, Vec<LightOnly>>,
    /// Bound light-only programs by key (None: refused, reason printed once).
    light_programs: BTreeMap<String, Option<std::sync::Arc<LightProgram>>>,
    /// Lights admitted on the last frame.
    pub light_only_count: usize,
    /// Start-piece light conversions precomputed during `Scene::new` off the frame thread.
    precomputed: BTreeMap<i64, PieceWork>,
}
/// Camp fire programs whose particle Light layers become map point lights.
const FIRE_PROGRAMS: [&str; 50] = [
    "data/hd/vfx/particles/objects/braziers/tiki_torch_1/vfx_tikitorch1_opened.particles",
    "data/hd/vfx/particles/objects/env_wood/rogue_bonfire/rogue_bonfire.particles",
    "data/hd/vfx/particles/objects/waypoint_portals/waypoint_fire/vfx_waypoint_fire.particles",
    // Act II Lut Gholein braziers emit dynamic warm orange firelight via GeometryLight.
    "data/hd/vfx/particles/objects/braziers/brazier_2/vfx_brazier2_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/desert_brazier_short/vfx_desertbarziershort_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/desert_brazier_tall/vfx_desertbarziertall_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/floor_brazier/vfx_floorbrazier_opened.particles",
    // Act V Harrogath town torches, BBQ fire & chandeliers dynamic firelight.
    "data/hd/vfx/particles/objects/braziers/e_town_torch/vfx_etowntorch_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/tiki_torch_2/vfx_tikitorch2_neutral.particles",
    "data/hd/vfx/particles/objects/characters/b_b_q/vfx_bbq.particles",
    "data/hd/vfx/particles/objects/env_manmade/chan/vfx_chan.particles",
    // Acts I-V dungeon/world braziers & torches dynamic firelight.
    "data/hd/vfx/particles/objects/braziers/brazier/vfx_brazier_opened.particles",
    "data/hd/vfx/particles/objects/braziers/brazier_3/vfx_brazier3_operating.particles",
    "data/hd/vfx/particles/objects/braziers/rogue_torch_1/vfx_roguetorch1_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/rogue_torch_2/vfx_roguetorch2_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/town_torch/vfx_towntorch_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/wall_torch_1/vfx_walltorch1_opened.particles",
    "data/hd/vfx/particles/objects/braziers/torch_act_2/vfx_torchact2_neutral_1.particles",
    "data/hd/vfx/particles/objects/braziers/tomb_wall_torch_left/vfx_tombwalltorchleft_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/tomb_wall_torch_right/vfx_tombwalltorchright_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/jungle_brazier/vfx_junglebrazier_opened.particles",
    "data/hd/vfx/particles/objects/braziers/jungle_torch_2/vfx_jungletorch_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/kurast_torch/vfx_kurasttorch_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/sewer_torch/vfx_sewertorch_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/torch_1_temple/vfx_torch1temple_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/torch_2_temple/vfx_torch2temple_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/hell_brazier_4/vfx_hellbrazier4_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/baal_torch/vfx_baaltorch_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/baal_torch_1/vfx_baaltorch1_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/baal_torch_2/vfx_baaltorch2_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/torch_baal_1/vfx_torchbaal1_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/torch_baal_2/vfx_torchbaal2_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/e_torch_1/vfx_etorch1_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/e_torch_b/vfx_etorchb_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/ice_cave_torch_1/vfx_icecavetorch1_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/ice_cave_torch_2/vfx_icecavetorch2_neutral.particles",
    "data/hd/vfx/particles/objects/braziers/summit_torch/vfx_summittorch_neutral.particles",
    // Baal braziers, Flame1 & Act IV Hellfires 1..3 dynamic firelight.
    "data/hd/vfx/particles/objects/braziers/baal_brazier/vfx_baal_brazier_opened.particles",
    "data/hd/vfx/particles/objects/vfx_only/flame_1/vfx_flame_1.particles",
    "data/hd/vfx/particles/objects/vfx_only/hellfire_1/vfx_hellfire_1.particles",
    "data/hd/vfx/particles/objects/vfx_only/hellfire_2/vfx_hellfire_2.particles",
    "data/hd/vfx/particles/objects/vfx_only/hellfire_3/vfx_hellfire_3.particles",
    // Act V siege burning pits/bodies/logs/eh_gate, Countess pentagram & candle lights.
    "data/hd/vfx/particles/objects/env_organic/burning_pit/burning_pit.particles",
    "data/hd/vfx/particles/objects/characters/e_burning_pit/vfx_e_burning_pit.particles",
    "data/hd/vfx/particles/objects/characters/e_burning_bodies_1/vfx_e_burning_bodies1.particles",
    "data/hd/vfx/particles/objects/env_wood/burning_logs/burning_logs.particles",
    "data/hd/vfx/particles/objects/env_organic/eh_gate/vfx_eh_gate.particles",
    "data/hd/vfx/particles/env/common/generic/vfx_candle_light.particles",
    "data/hd/vfx/particles/env/common/generic/vfx_candle_light_lrg.particles",
    "data/hd/vfx/particles/env/act3/temple/fx_act3temple_candle_light.particles",
];
/// Whether `fire_lights` admits the Light layers of a live instance of this program (camp fires, river braziers,
/// realm front-end fires). drharro: `object_fx::object_lights` leaves these keys to it.
pub(crate) fn camp_fire_program(key: &str) -> bool {
    fires().contains(key)
        || (river_lights::is_brazier_program(key) && river_lights::enabled())
        || super::frontend::fx::is_fire_program(key)
}
/// Whether [`camp_fire_program`] can accept this program in any level or front end.
fn may_be_fire_program(key: &str) -> bool {
    fires().contains(key) || river_lights::is_brazier_program(key) || super::frontend::fx::LIGHT_PROGRAMS.contains(&key)
}
fn fires() -> &'static std::collections::HashSet<&'static str> {
    static FIRES: std::sync::LazyLock<std::collections::HashSet<&str>> = std::sync::LazyLock::new(|| FIRE_PROGRAMS.into());
    &FIRES
}
/// Frustum-cull off-screen fire, light-only lantern, and dynamic object light sims
/// against `view * projection` (conservative 64-unit radius) and parallelize from >= 2 visible sims.
/// Off: `D2R_LIGHT_CULL_FAST=0`.
pub const LIGHT_CULL_FAST_ENV: &str = "D2R_LIGHT_CULL_FAST";
pub(crate) const LIGHT_CULL_RADIUS: f32 = 64.0;

pub fn visible_cull_enabled() -> bool {
    river_lights::visible_cull_enabled()
}

pub fn light_cull_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(LIGHT_CULL_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

pub(crate) fn light_in_view(pos: [f32; 3], radius: f32, clip: &[f32; 16]) -> bool {
    crate::map_shadows::box_in_clip(
        &[
            [pos[0] - radius, pos[1] - radius, pos[2] - radius],
            [pos[0] + radius, pos[1] + radius, pos[2] + radius],
        ],
        clip,
    )
}

impl Camp {
    pub fn new(anchor: [f64; 3]) -> Self {
        Self { anchor: Some(anchor), ..Default::default() }
    }
    pub(crate) fn seed_precomputed(&mut self, map: BTreeMap<i64, PieceWork>) {
        self.precomputed.extend(map);
    }
    /// Register authored `PointLightDefinitionComponent`s extracted from placed object JSONs.
    pub fn set_object_lights(&mut self, lights: Vec<CampLight>) {
        if !lights.is_empty() {
            println!("906 camp object lights: {} PointLightDefinitionComponent(s) from placed objects (D2R_OBJ_LIGHTS=0 off)", lights.len());
        }
        self.object_lights = lights;
    }
    /// Rebuild `sources.points` (camp-owned Object lights) when the resident piece set changed.
    /// Returns true when the point list changed.
    pub fn sync(&mut self, resident: &[i64], assembly: &Lookup, sources: &mut MapLightSources) -> bool {
        self.sync_with_scheduling(resident, assembly, sources, false)
    }
    /// Same as [`Self::sync`]; when `defer_admit` is true, skip eager `admit_point` because a per-frame scheduler populates `sources.points`.
    pub fn sync_with_scheduling(&mut self, resident: &[i64], assembly: &Lookup, sources: &mut MapLightSources, defer_admit: bool) -> bool {
        let Some(anchor) = self.anchor else { return false };
        let want: BTreeSet<i64> = resident.iter().copied().collect();
        let have: BTreeSet<i64> = self.pieces.keys().copied().collect();
        if want == have {
            return false;
        }
        self.pieces.retain(|k, _| want.contains(k));
        self.light_only.retain(|k, _| want.contains(k));
        // With the seed windows joined before the first frame, every start piece becomes resident in
        // that frame. Their conversions are independent and pure, so they run beside each other; the results are
        // applied (and printed) in piece order as before.
        let new: Vec<i64> = want.difference(&have).copied().collect();
        let mut pre_hits: Vec<Option<PieceWork>> = new.iter().map(|p| self.precomputed.remove(p)).collect();
        let looked: Vec<Result<Option<std::sync::Arc<AssembledPiece>>, String>> = new.iter().zip(&pre_hits).map(|(&p, hit)| {
            if hit.is_some() { Ok(None) } else { assembly(p) }
        }).collect();
        let light_only = light_only_on();
        let miss_count = pre_hits.iter().filter(|h| h.is_none()).count();
        let mut worked: Vec<Option<PieceWork>> = if sync_par() && miss_count > 1 {
            std::thread::scope(|sc| {
                let jobs: Vec<_> = new.iter().zip(&looked).zip(&pre_hits).map(|((&p, a), hit)| match (hit, a) {
                    (None, Ok(Some(a))) => Some(sc.spawn(move || piece_work(p, a, anchor, light_only))),
                    _ => None,
                }).collect();
                jobs.into_iter().zip(new.iter().zip(&looked)).zip(pre_hits.iter_mut()).map(|((j, (&p, a)), hit)| {
                    if let Some(pre) = hit.take() {
                        Some(pre)
                    } else if let (Some(j), Ok(Some(a))) = (j, a) {
                        Some(j.join().unwrap_or_else(|_| piece_work(p, a, anchor, light_only)))
                    } else {
                        None
                    }
                }).collect()
            })
        } else {
            new.iter().zip(&looked).zip(pre_hits.iter_mut()).map(|((&p, a), hit)| {
                if let Some(pre) = hit.take() {
                    Some(pre)
                } else if let Ok(Some(a)) = a {
                    Some(piece_work(p, a, anchor, light_only))
                } else {
                    None
                }
            }).collect()
        };
        for ((&p, looked), worked) in new.iter().zip(looked).zip(worked.iter_mut()) {
            let (lit, only) = match worked.take() {
                Some((lit, only)) => (Some(lit), only),
                None => (None, None),
            };
            let has_piece = matches!(looked, Ok(Some(_))) || lit.is_some();
            let lights = match looked {
                Ok(Some(_)) => match lit.unwrap_or_else(|| Ok((vec![], vec![]))) {
                    Ok((l, w)) => {
                        for line in w {
                            if self.printed.insert(line.clone()) {
                                println!("{line}");
                            }
                        }
                        l
                    }
                    Err(e) => {
                        println!("906 camp lights of piece {p} WITHHELD ({e})");
                        vec![]
                    }
                },
                Ok(None) if has_piece => match lit.unwrap_or_else(|| Ok((vec![], vec![]))) {
                    Ok((l, w)) => {
                        for line in w {
                            if self.printed.insert(line.clone()) {
                                println!("{line}");
                            }
                        }
                        l
                    }
                    Err(e) => {
                        println!("906 camp lights of piece {p} WITHHELD ({e})");
                        vec![]
                    }
                },
                Ok(None) => vec![],
                Err(e) => {
                    println!("906 camp lights of piece {p} WITHHELD (assembly: {e})");
                    vec![]
                }
            };
            for l in &lights {
                let line = format!("906 camp point light piece {p} {} at ({:.2}, {:.2}, {:.2})", l.label, l.position[0], l.position[1], l.position[2]);
                if self.printed.insert(line.clone()) {
                    println!("{line}");
                }
            }
            self.pieces.insert(p, lights);
            if light_only {
                let placed: Vec<LightOnly> = match only {
                    Some(Ok(v)) => v.into_iter().map(|(label, placement)| LightOnly { label, placement, sim: None }).collect(),
                    Some(Err(e)) => {
                        println!("906 camp light-only programs of piece {p} WITHHELD ({e})");
                        vec![]
                    }
                    None => vec![],
                };
                for l in &placed {
                    self.say_once(format!("906 camp light-only program {} (lantern: original program simulated per placement, its Light layers admitted to the map light grid; D2R_CAMP_LIGHTONLY=0 off)", l.label));
                }
                if !placed.is_empty() {
                    self.light_only.insert(p, placed);
                }
            }
        }
        sources.points.retain(|l| !l.label.starts_with("camp "));
        if !defer_admit {
            for (p, list) in &self.pieces {
                for l in list {
                    // light1124: admitted while the bound light buffers hold it, else "906 light <name> WITHHELD (...)".
                    sources.admit_point(WorldPointLight { owner: LightOwner::Object, label: format!("camp piece {p} {}", l.label), record: l.record }, T8_BYTES);
                }
            }
            for l in &self.object_lights {
                sources.admit_point(WorldPointLight { owner: LightOwner::Object, label: format!("camp obj {}", l.label), record: l.record }, T8_BYTES);
            }
        }
        true
    }
    fn say_once(&mut self, line: String) {
        if self.printed.insert(line.clone()) {
            println!("{line}");
        }
    }
    /// Collects all visible authored static piece and object point-light candidates into `out` without
    /// pre-truncating at `MAX_POINTS`, so the frame light scheduler can prioritize them fairly against
    /// dynamic fires, shrines, warps, and skill casts.
    pub fn collect_visible_candidates(
        &self,
        view: &[f32; 16],
        projection: &[f32; 16],
        out: &mut Vec<WorldPointLight>,
    ) {
        let clip = d2r_animation::multiply(view, projection);
        let cull = river_lights::visible_cull_enabled();
        for (piece, lights) in &self.pieces {
            for light in lights {
                let radius = f32::from_le_bytes(light.record[28..32].try_into().unwrap());
                if cull && !river_lights::affects_view(light.position, radius, &clip) {
                    continue;
                }
                out.push(WorldPointLight {
                    owner: LightOwner::Object,
                    label: format!("camp piece {piece} {}", light.label),
                    record: light.record,
                });
            }
        }
        for light in &self.object_lights {
            let radius = f32::from_le_bytes(light.record[28..32].try_into().unwrap());
            if cull && !river_lights::affects_view(light.position, radius, &clip) {
                continue;
            }
            out.push(WorldPointLight {
                owner: LightOwner::Object,
                label: format!("camp obj {}", light.label),
                record: light.record,
            });
        }
    }
    /// RF6 + drharro: retain source point lights across ALL Acts I–V whose finite influence can
    /// reach this view, sorted by proximity to the camera look axis so dense rooms (Nihlathak's Temple, Worldstone
    /// Keep, Kurast Dungeons, River of Flame) never lose on-screen lights to off-screen rooms past `MAX_POINTS = 64`.
    /// The source records stay cached, so a camera turn can admit them again. Off: `D2R_VISIBLE_LIGHTS=0`.
    pub fn river_visible_lights(&self, sources: &mut MapLightSources, view: &[f32; 16], projection: &[f32; 16], frame: u64) {
        if !river_lights::visible_cull_enabled() {
            return;
        }
        let clip = d2r_animation::multiply(view, projection);
        sources.points.retain(|light| !light.label.starts_with("camp piece ") && !light.label.starts_with("camp obj "));
        let capacity = crate::map_lights::points_capacity(T8_BYTES);
        let mut total = 0usize;
        let mut candidates: Vec<(f32, String, [u8; POINT_RECORD])> = Vec::new();
        for (piece, lights) in &self.pieces {
            for light in lights {
                total += 1;
                let radius = f32::from_le_bytes(light.record[28..32].try_into().unwrap());
                if !river_lights::affects_view(light.position, radius, &clip) {
                    continue;
                }
                let d2 = river_lights::view_axis_dist_sq(light.position, view);
                candidates.push((d2, format!("camp piece {piece} {}", light.label), light.record));
            }
        }
        for light in &self.object_lights {
            total += 1;
            let radius = f32::from_le_bytes(light.record[28..32].try_into().unwrap());
            if !river_lights::affects_view(light.position, radius, &clip) {
                continue;
            }
            let d2 = river_lights::view_axis_dist_sq(light.position, view);
            candidates.push((d2, format!("camp obj {}", light.label), light.record));
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        let visible = candidates.len();
        let mut withheld = 0usize;
        for (_, label, record) in candidates {
            if sources.points.len() >= capacity {
                withheld += 1;
                continue;
            }
            sources.points.push(WorldPointLight {
                owner: LightOwner::Object,
                label,
                record,
            });
        }
        if (frame == 1 || frame % 120 == 0) && total > 0 {
            println!("906 visible point lights: source {total}, view influence {visible}, withheld at grid capacity {withheld}, grid points {}", sources.points.len());
        }
    }
    fn fire_renderers(&mut self, key: &str, n: &crate::map_particles::native_particles::NativeSet) -> Option<Vec<LightRenderer>> {
        if let Some(v) = self.fire.get(key) {
            return v.clone();
        }
        // light1124: the shared particle light reader (map_particle_lights).
        let found = n.effects.get(key).ok_or_else(|| "not simulated natively".to_string()).and_then(|e| light_renderers(&e.program, &e.plans));
        let name = key.rsplit('/').next().unwrap_or(key).to_string();
        let v = match found {
            Ok(v) => {
                self.say_once(format!("906 camp fire light {name}: {} GeometryLight renderers (HYPOTHESIS: admitted to the map light grid although Light.IncludeInLightGrid = 0; its native effect is UNRESOLVED)", v.len()));
                Some(v)
            }
            Err(e) => {
                self.say_once(format!("906 camp fire light {name} WITHHELD ({e})"));
                None
            }
        };
        self.fire.insert(key.to_string(), v.clone());
        v
    }
    pub fn fire_lights_enabled(&self) -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        self.anchor.is_some() && *ON.get_or_init(|| std::env::var("D2R_CAMP_FIRELIGHT").map_or(true, |v| v != "0"))
    }

    /// Per frame: the live particle lights of the resident camp fire instances (native
    /// simulations) become map point lights (`camp fire ...`, replaced every frame).
    pub fn fire_lights(&mut self, s: &mut crate::map_particles::ParticleStreamer, sources: &mut MapLightSources, now: f64) {
        self.fire_lights_culled(s, sources, now, None);
    }

    /// [`Self::fire_lights`] with optional view-frustum clip culling (`view * projection`)
    /// so off-screen torches/lanterns outside the view frustum skip PVM ticks and sampling
    /// (`D2R_LIGHT_CULL_FAST=0`: tick every resident fire/lantern in the act).
    pub fn fire_lights_culled(
        &mut self,
        s: &mut crate::map_particles::ParticleStreamer,
        sources: &mut MapLightSources,
        now: f64,
        clip: Option<&[f32; 16]>,
    ) {
        sources.points.retain(|l| !l.label.starts_with("camp fire "));
        self.fire_count = 0;
        let Some(n) = s.native.as_mut() else { return };
        let cap = crate::map_particle_lights::grid_point_cap();
        let cull_clip = clip.filter(|_| light_cull_fast_on());
        let mut fires: Vec<(u64, usize, &crate::map_particles::ParticleInstance)> = Vec::new();
        for inst in s.light_watches.fires.live(&s.instances, |i| may_be_fire_program(&i.key)) {
            if !camp_fire_program(&inst.key) {
                continue;
            }
            if let Some(c) = cull_clip
                && !light_in_view([inst.world[12], inst.world[13], inst.world[14]], LIGHT_CULL_RADIUS, c)
            {
                continue;
            }
            fires.push((inst.serial, crate::map_particles::placement_frame(now, inst.spawned), inst));
        }
        // Advance visible camp fire sims in parallel on workers::steal before sampling their
        // GeometryLight layers, instead of stepping torches/bonfires serially on the main thread during `env`
        // (`D2R_FIRE_LIGHTS_PARALLEL=0`: serial).
        static PAR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *PAR.get_or_init(|| std::env::var("D2R_FIRE_LIGHTS_PARALLEL").map_or(true, |v| v.trim() != "0")) {
            let par_min = if cull_clip.is_some() { 2 } else { crate::map_particles::native_particles::ADVANCE_PARALLEL_FROM };
            if fires.len() >= par_min {
                n.advance_all(&fires.iter().map(|&(serial, frame, _)| (serial, frame)).collect());
            }
        }
        let mut over = 0usize;
        let (mut vm_total, mut vm_sims) = (0f64, 0usize);
        for (serial, frame, inst) in fires {
            n.advance(serial, frame);
            let Some(sim) = n.sims.get(&serial) else { continue };
            vm_total += sim.tick_ms;
            vm_sims += 1;
            let Some(renderers) = self.fire_renderers(&inst.key, n) else { continue };
            let Some(e) = n.effects.get(&inst.key) else { continue };
            // light1124: the shared particle light reader and admission (AUTHORED host cap).
            let samples = light_samples(&sim.inst, &e.plans, &renderers, &inst.world);
            let (admitted, withheld, _) = admit(sources, &format!("camp fire #{serial}"), &samples);
            static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *TRACE.get_or_init(|| std::env::var("D2R_FIRE_CLOCK_TRACE").as_deref() == Ok("1"))
                && (inst.key == crate::world_host::campfire::BONFIRE_PROGRAM || river_lights::is_brazier_program(&inst.key)) {
                let light = samples.first().map(|l| (l.position, l.power, l.range));
                println!("906 fire clock {} now {now:.9} born {:.9} tick {} root {:?} light {light:?} admitted {admitted}",
                    inst.key, inst.spawned, sim.inst.frame, &inst.world[12..15]);
            }
            self.fire_count += admitted;
            over += withheld;
        }
        self.light_only_lights_culled(now, n, sources, cull_clip);
        // VM cost: growth of the camp fire sims' accumulated tick time since the last frame.
        if vm_sims > 0 {
            let d = (vm_total - self.vm.0).max(0.0);
            self.vm = (vm_total, self.vm.1 + 1, self.vm.2 + d, self.vm.3.max(d), vm_sims);
            if self.vm.1 % 300 == 0 {
                println!(
                    "906 camp fire VM: {} sims, {} frames, {:.3} ms/frame mean, {:.3} ms max frame, {} fire lights this frame",
                    self.vm.4, self.vm.1, self.vm.2 / self.vm.1 as f64, self.vm.3, self.fire_count
                );
            }
        }
        if over > 0 {
            self.say_once(format!("906 camp fire lights WITHHELD beyond the light buffer capacity ({cap} points; first frame with overflow: {over} lights)"));
        }
    }
    fn light_program(&mut self, key: &str, n: &crate::map_particles::native_particles::NativeSet) -> Option<std::sync::Arc<LightProgram>> {
        if let Some(v) = self.light_programs.get(key) {
            return v.clone();
        }
        let bound = (|| -> Result<LightProgram, String> {
            let bytes = d2r_assets::gamefiles::read_under(&n.cfg.extracted, key).map_err(|e| format!("{key}: {e}"))?;
            let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(|e| format!("bind: {e:?}"))?);
            let plans = d2r_particles::pvm::capture::plan(&program).map_err(|e| format!("capture plan: {e:?}"))?;
            let renderers = light_renderers(&program, &plans)?;
            if renderers.is_empty() {
                return Err("no GeometryLight renderer".into());
            }
            Ok((program, plans, renderers))
        })();
        let name = key.rsplit('/').next().unwrap_or(key).to_string();
        let v = match bound {
            Ok(b) => {
                self.say_once(format!("906 camp light-only program {name}: {} layers, {} GeometryLight renderers (HYPOTHESIS: admitted to the map light grid like the camp fires; seed = map-effect HOST POLICY word of the placement)", b.0.layers.len(), b.2.len()));
                Some(std::sync::Arc::new(b))
            }
            Err(e) => {
                self.say_once(format!("906 camp light-only program {name} WITHHELD ({e})"));
                None
            }
        };
        self.light_programs.insert(key.to_string(), v.clone());
        v
    }
    /// Simulate the light-only placements to the streamer's scene frame and admit their lights.
    pub fn light_only_lights(&mut self, now: f64, n: &crate::map_particles::native_particles::NativeSet, sources: &mut MapLightSources) {
        self.light_only_lights_culled(now, n, sources, None);
    }

    fn light_only_lights_culled(
        &mut self,
        now: f64,
        n: &crate::map_particles::native_particles::NativeSet,
        sources: &mut MapLightSources,
        clip: Option<&[f32; 16]>,
    ) {
        sources.points.retain(|l| !l.label.starts_with("camp lightonly "));
        self.light_only_count = 0;
        if self.light_only.is_empty() || !light_only_on() {
            return;
        }
        let keys: BTreeSet<String> = self
            .light_only
            .values()
            .flatten()
            .filter(|l| {
                clip.is_none_or(|c| {
                    light_in_view(
                        [l.placement.world[3][0] as f32, l.placement.world[3][1] as f32, l.placement.world[3][2] as f32],
                        LIGHT_CULL_RADIUS,
                        c,
                    )
                })
            })
            .map(|l| norm_key(&l.placement.filename))
            .collect();
        if keys.is_empty() {
            return;
        }
        let mut programs = BTreeMap::new();
        for k in keys {
            let v = self.light_program(&k, n);
            programs.insert(k, v);
        }
        let (slot_rule, camera, catch_up) = (n.cfg.slot_rule, n.cfg.camera, n.cfg.catch_up);
        let (mut errors, mut admitted_total) = (Vec::new(), 0);
        for (p, list) in &mut self.light_only {
            for (i, l) in list.iter_mut().enumerate() {
                if let Some(c) = clip
                    && !light_in_view(
                        [l.placement.world[3][0] as f32, l.placement.world[3][1] as f32, l.placement.world[3][2] as f32],
                        LIGHT_CULL_RADIUS,
                        c,
                    )
                {
                    continue;
                }
                let Some(Some(prog)) = programs.get(&norm_key(&l.placement.filename)) else { continue };
                let world: crate::map_particles::M4 = std::array::from_fn(|k| l.placement.world[k / 4][k % 4] as f32);
                if l.sim.is_none() {
                    let seed_inst = crate::map_particles::ParticleInstance { serial: 0, window: l.placement.window, key: l.placement.effect_key(), world, spawned: 0.0, entity_id: l.placement.id, source: l.placement.source.clone(), owner: None, world_bounds: [0.0; 6] };
                    let cfg = d2r_particles::pvm::InstanceConfig {
                        seed: d2r_particles::pvm::SeedPolicy::Native { root_word: crate::map_particles::live_particles::PlacementSeed::word(&seed_inst) },
                        slot_rule,
                        effect_id: LIGHT_ONLY_EFFECT_ID + (*p as i32 & 0xffff) * 16 + i as i32,
                        owner_q: None,
                        owner_velocity: [0.0; 3],
                        object_state: None,
                        camera_position: camera,
                        color_variant: None,
                        allow_reference_stubs: false,
                        missile_frames: None,
                        native_axes: false,
                        ..Default::default()
                    };
                    match d2r_particles::pvm::EffectInstance::new(prog.0.clone(), cfg) {
                        Ok(inst) => l.sim = Some((inst, now)),
                        Err(e) => {
                            errors.push(format!("906 camp light-only program {} WITHHELD (instance: {})", l.label, e.0));
                            continue;
                        }
                    }
                }
                let Some((inst, born)) = l.sim.as_mut() else { continue };
                let target = crate::map_particles::placement_frame(now, *born) as u64 + 1;
                let mut stepped = 0;
                while inst.frame < target && stepped < catch_up {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        errors.push(format!("906 camp light-only program {} WITHHELD (tick: {})", l.label, e.0));
                        break;
                    }
                    stepped += 1;
                }
                let samples = light_samples(inst, &prog.1, &prog.2, &world);
                let (admitted, _, _) = admit(sources, &format!("camp lightonly piece {p} #{i}"), &samples);
                admitted_total += admitted;
            }
        }
        for e in errors {
            self.say_once(e);
        }
        self.light_only_count = admitted_total;
        if admitted_total > 0 {
            self.say_once(format!("906 camp light-only lights admitted (first frame with lights: {admitted_total})"));
        }
    }
    pub fn receipt(&self) -> Value {
        json!({"lane":"camp","withheldCapsuleLayers":fx::withheld_capsule_layers(),"pieces":self.pieces.iter().map(|(p, l)| json!({"piece":p,"points":l.iter().map(|x| json!({"label":x.label,"position":x.position})).collect::<Vec<_>>()})).collect::<Vec<_>>()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The installed spelling (backslashes, mixed case) of the light-only program matches.
    #[test]
    fn light_only_file_match() {
        assert!(is_light_only_file("data\\hd\\vfx\\particles\\env\\act2\\town\\FX_Light_Tavern_Latern.particles"));
        assert!(is_light_only_file("data\\hd\\vfx\\particles\\env\\common\\generic\\vfx_candle_light.particles"));
        assert!(is_light_only_file("data/hd/vfx/particles/env/common/generic/vfx_candle_light_lrg.particles"));
        assert!(is_light_only_file("data/hd/vfx/particles/env/act3/temple/fx_act3temple_candle_light.particles"));
        assert!(!is_light_only_file("data/hd/vfx/particles/env/act1/outdoors/fx_fogground.particles"));
    }
    #[test]
    #[ignore = "requires installed game programs"]
    fn fire_elapsed_lantern_with_no_resident_draws() {
        use crate::map_particles::{Catalogue, native_particles::{NativeConfig, NativeSet}};
        d2r_assets::gamefiles::require();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let n = NativeSet::new(NativeConfig::new(&root), &Catalogue { effects: BTreeMap::new() }).unwrap();
        let mut camp = Camp::default();
        let placement = d2r_map::map_vfx::VfxPlacement {
            window: (0, 0), entity: "lantern".into(), id: 1, source: "test".into(),
            filename: LIGHT_ONLY[0].into(), hard_kill_on_destroy: false,
            world: std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1. } else { 0. })),
        };
        camp.light_only.insert(0, vec![LightOnly { label: "lantern".into(), placement, sim: None }]);
        let mut grid = MapLightSources::default();
        for (time, expected) in [(10., 1), (10.002, 1), (10.5, 31), (10.5, 31), (11., 61)] {
            camp.light_only_lights(time, &n, &mut grid);
            assert_eq!(camp.light_only[&0][0].sim.as_ref().unwrap().0.frame, expected);
        }
        assert!(!grid.points.is_empty());
    }

    /// lantern CPU test (needs D2R_GAME_FILES + D2R_CASCLIB): the tavern lantern program binds, has
    /// GeometryLight renderers only, and its native simulation yields light samples within 2 s.
    #[test]
    #[ignore]
    fn tavern_lantern_program_yields_lights() {
        use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, capture};
        let g = d2r_assets::gamefiles::require();
        let bytes = g.read(LIGHT_ONLY[0]).unwrap();
        let program = std::sync::Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = capture::plan(&program).unwrap();
        let renderers = light_renderers(&program, &plans).unwrap();
        let total: usize = program.layers.iter().map(|l| l.renderers.len()).sum();
        println!("tavern lantern: {} layers, {total} renderers, {} GeometryLight", program.layers.len(), renderers.len());
        assert!(!renderers.is_empty());
        assert_eq!(renderers.len(), total, "a renderer that is not a GeometryLight: the program is not light-only");
        let mut inst = EffectInstance::new(program.clone(), InstanceConfig { seed: SeedPolicy::Native { root_word: 0x1137 }, ..Default::default() }).unwrap();
        let id: crate::map_particles::M4 = std::array::from_fn(|k| if k % 5 == 0 { 1.0 } else { 0.0 });
        let mut first = None;
        for f in 0..120 {
            inst.tick_frame(1.0 / 60.0).unwrap();
            let s = light_samples(&inst, &plans, &renderers, &id);
            if !s.is_empty() && first.is_none() {
                first = Some(f);
                println!("frame {f}: {} light samples", s.len());
            }
        }
        assert!(first.is_some(), "no light sample in 120 frames");
    }
    #[test]
    fn precomputed_spots_leave_caster_decisions_to_resident_sync() {
        let row = |name: &str, power: u32, caster: bool| json!({
            "entity": name, "source": "stage.json", "offsetWorld": [0, 0, 0],
            "transformChain": [{"transform": null}],
            "components": [{"type": "SpotLightDefinitionComponent", "power": power, "shadowCaster": caster}]
        });
        let a = AssembledPiece::from_json(&json!({"entities": [
            row("caster", 1, true), row("fill", 1, false), row("off", 0, true),
            {"entity": "bad", "source": "stage.json", "offsetWorld": [0, 0, 0],
             "transformChain": [{"transform": null}], "components": [{"type": "PointLightDefinitionComponent"}]}
        ]})).unwrap();
        let (points, pending) = piece_lights_with_spot_path(1, &a, [0.; 3], true).unwrap();
        assert!(points.is_empty());
        assert_eq!(pending.len(), 1);
        assert!(pending[0].starts_with("906 camp point light stage.json:bad WITHHELD"));
        let (points, disabled) = piece_lights_with_spot_path(1, &a, [0.; 3], false).unwrap();
        assert!(points.is_empty());
        assert_eq!(disabled.len(), 3);
        assert_eq!(disabled[0], "906 camp spot light stage.json:caster WITHHELD (spot path disabled)");
        assert_eq!(disabled[1], "906 camp spot light stage.json:fill WITHHELD (spot path disabled)");
        assert_eq!(disabled[2], pending[0]);
    }

    #[test]
    fn point56_record_of_the_tent01_accent_light() {
        let c = json!({"type":"PointLightDefinitionComponent","color":{"x":1.0,"y":0.6941177,"z":0.4313726},"power":1000.0,"radius":20.0,"attenuation":4.0,"lightMask":1,"isLocalLight":false,"diffuseContribution":1.0,"specularContribution":1.0});
        let r = point_record(&c, [1.0, 2.0, 3.0]).unwrap();
        let w = |i: usize| u32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().unwrap());
        let fl = |i: usize| f32::from_bits(w(i));
        assert_eq!((fl(0), fl(1), fl(2)), (1.0, 2.0, 3.0));
        let s = 1000.0f32 * f32::from_bits(0x3DA2_F983);
        assert_eq!(w(3), s.to_bits());
        assert!((s - 79.577_47).abs() < 1e-3);
        assert_eq!((w(4), w(5), w(6)), ((1.0 * s).to_bits(), (0.6941177f32 * s).to_bits(), (0.4313726f32 * s).to_bits()));
        assert_eq!((fl(7), fl(8)), (20.0, 4.0));
        assert_eq!(w(9), 0xFFFF_FFFF);
        assert!(camp_lights_ahead_for(None));
        assert!(camp_lights_ahead_for(Some("1")));
        assert!(!camp_lights_ahead_for(Some("0")));
        assert!(!camp_lights_ahead_for(Some(" 0 ")));
        assert_eq!((w(10), w(11)), (u32::MAX, 0));
    }

    #[test]
    fn light_and_camp_frustum_cull() {
        let id = [1f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(light_in_view([0.0, 0.0, 0.5], 64.0, &id));
        assert!(!light_in_view([200.0, 0.0, 0.5], 64.0, &id));
        let mut w_in = id;
        w_in[12] = 10.0;
        w_in[14] = 0.5;
        let mut w_out = id;
        w_out[12] = 200.0;
        w_out[14] = 0.5;
        assert!(super::fx::camp_prop_in_clip(&w_in, &id));
        assert!(!super::fx::camp_prop_in_clip(&w_out, &id));
    }

    #[test]
    fn visible_lights_cull_and_sort_by_camera_axis_and_object_lights() {
        let def = json!({
            "entities": [{
                "name": "entity_light",
                "components": [
                    {"type": "TransformDefinitionComponent", "position": {"x": 0.0, "y": 4.0, "z": 1.0}},
                    {"type": "PointLightDefinitionComponent", "color": {"x": 1.0, "y": 0.7, "z": 0.3}, "power": 5000.0, "radius": 10.0, "attenuation": 2.0, "lightMask": 1, "diffuseContribution": 1.0, "specularContribution": 1.0}
                ]
            }]
        });
        let mut root = d2r_animation::identity();
        root[12] = 10.0;
        root[13] = 2.0;
        root[14] = 20.0;
        let obj_lights = object_lights_from_def(&def, &root, "Malus");
        assert_eq!(obj_lights.len(), 1);
        assert_eq!(obj_lights[0].position, [10.0, 6.0, 21.0]);

        // Populate 150 in-frustum lights at increasing XY distances + 10 off-screen lights; verify camera-axis sort keeps MAX_POINTS (128).
        let mut camp = Camp::new([0.0; 3]);
        let mut piece_lights = Vec::new();
        let make_light = |label: &str, pos: [f32; 3], radius: f32| {
            let c = json!({"type":"PointLightDefinitionComponent","color":{"x":1.0,"y":0.5,"z":0.2},"power":200.0,"radius":radius,"attenuation":2.0,"lightMask":1,"diffuseContribution":1.0,"specularContribution":1.0});
            CampLight { label: label.to_owned(), position: pos, record: point_record(&c, pos).unwrap() }
        };
        for i in 0..10 {
            piece_lights.push(make_light(&format!("offscreen_{i}"), [50.0 + i as f32, 0.0, 0.5], 0.1));
        }
        for i in (0..150).rev() {
            let x = (i as f32) * 0.005;
            piece_lights.push(make_light(&format!("vis_{i:03}"), [x, 0.0, 0.5], 0.2));
        }
        camp.pieces.insert(0, piece_lights);
        let mut sources = MapLightSources::default();
        let id = d2r_animation::identity();
        camp.river_visible_lights(&mut sources, &id, &id, 1);
        assert_eq!(sources.points.len(), crate::map_lights::MAX_POINTS);
        assert!(sources.points[0].label.contains("vis_000"), "closest visible light first: {}", sources.points[0].label);
        assert!(sources.points.iter().all(|l| !l.label.contains("offscreen_")), "off-screen lights rejected");
        assert!(sources.points.iter().all(|l| !l.label.contains("vis_149")), "farthest excess lights culled");
    }

    #[test]
    fn sync_deferred_for_priority_scheduler_avoids_withheld_for_large_preset() {
        use d2r_quality::vfx_lighting::Tier;

        let entities: Vec<Value> = (0..201)
            .map(|i| {
                let x = (i as f64) * 0.004;
                json!({
                    "entity": format!("light_{i:03}"),
                    "source": "large_preset.json",
                    "offsetWorld": [x, 0.0, 0.5],
                    "transformChain": [{"transform": null}],
                    "components": [{
                        "type": "PointLightDefinitionComponent",
                        "color": {"x": 1.0, "y": 0.6, "z": 0.2},
                        "power": 250.0,
                        "radius": 0.2,
                        "attenuation": 2.0,
                        "lightMask": 1,
                        "diffuseContribution": 1.0,
                        "specularContribution": 1.0
                    }]
                })
            })
            .collect();
        let piece = std::sync::Arc::new(AssembledPiece::from_json(&json!({"entities": entities})).unwrap());
        let lookup = move |p: i64| -> Result<Option<std::sync::Arc<AssembledPiece>>, String> {
            Ok((p == 1).then(|| piece.clone()))
        };

        let mut camp = Camp::new([0.0; 3]);
        let mut sources = MapLightSources::default();
        assert!(camp.sync_with_scheduling(&[1], &lookup, &mut sources, true));
        assert!(sources.withheld.is_empty(), "deferred sync must emit 0 WITHHELD records");
        assert!(sources.points.is_empty(), "deferred sync leaves admission to per-frame scheduler");

        let id = d2r_animation::identity();
        let mut candidates = Vec::new();
        camp.collect_visible_candidates(&id, &id, &mut candidates);
        assert_eq!(candidates.len(), 201);

        let evicted = sources.schedule_frame_lights(candidates, [0.0, 0.0, 0.5], T8_BYTES, Tier::ULTRA);
        assert_eq!(sources.points.len(), crate::map_lights::MAX_POINTS);
        assert_eq!(evicted, 201 - crate::map_lights::MAX_POINTS);
        assert!(sources.withheld.is_empty());
        assert!(sources.points.iter().any(|l| l.label.contains("light_000")));
        assert!(sources.points.iter().all(|l| !l.label.contains("light_200")));
    }
}
