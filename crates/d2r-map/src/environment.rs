//! Per-area original environment of the streamed map (886).
//!
//! CPU data model only: no GPU, bank layout or shader authority. It resolves,
//! for a world position, which original biome and which original visual
//! profile apply, using the installed data as authored:
//!
//! - area -> biome: every HD preset JSON carries `biomeFilename`; the streamed
//!   assembly records it per placed preset (`biomes[]`) and places presets on
//!   an 80-unit cell grid (`entities[].placement`). levels.txt/lvltypes.txt
//!   have no biome column.
//! - biome -> environment: `visualDataFilenames` (six time-of-day profiles for
//!   outdoor biomes), `iblSettings.cubemapFilename` and its `.sh3` companion.
//! - location overrides: `VisualDataBoxDefinitionComponent` volumes.
//!
//! Unresolved native behavior stays explicit (see [`Unresolved`]): profile
//! scheduling/blending, nested-cluster biome references, biome of generated
//! (non-preset) cells, and visual-box trigger/override semantics. Nothing here
//! interpolates, schedules or substitutes values.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
mod river_preset;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("environment io {0}: {1}")]
    Io(String, std::io::Error),
    #[error("environment json {0}: {1}")]
    Json(String, serde_json::Error),
    #[error("environment: {0}")]
    Invalid(String),
}
pub type Result<T> = std::result::Result<T, Error>;
fn bad(s: impl ToString) -> Error {
    Error::Invalid(s.to_string())
}
fn need(c: bool, s: &str) -> Result<()> {
    if c { Ok(()) } else { Err(bad(s)) }
}
pub fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Installed act1_outdoors files consumed by earlier source-profile work
/// (pond24/ibl40/ambient38 pins). Other biomes load unpinned and are hashed.
/// The pins are the identity of the game state the CPU tests were proven on,
/// not a runtime requirement: a changed file loads with one `VERSION WARN:`
/// line ([`pin_warning`]), so the runtime never refuses a game version.
pub const ACT1_OUTDOORS_PINS: [(&str, &str); 9] = [
    ("data/hd/env/biome/act1_outdoors.json", "9e0984603423b135e2ae9f890dd8780c3f1cb663232a98bec4cc5966e9d1f670"),
    ("data/hd/env/vis/act1_outdoors_dawn1.json", "46f8e4eea5c171e95c349ab740066cbea8001d38da47645d057791f9497cf405"),
    ("data/hd/env/vis/act1_outdoors_dawn2.json", "5b1c92fefe847090acd5a0997f78c2bd4426055683d6940779b57c05488f4752"),
    ("data/hd/env/vis/act1_outdoors_day.json", "b1c897386a3dfe031916d4ecaf369b5c192c2dea9761e73c46956a0fb13573ba"),
    ("data/hd/env/vis/act1_outdoors_dusk1.json", "d12d69419d0515fba6dc812e1818676e6cc4ad4a8b6e894c8b14bf68e6bf6937"),
    ("data/hd/env/vis/act1_outdoors_dusk2.json", "824f73a95b04aae2e136186d6ed50b91c4591a34425495f9dc063d2ef6231b43"),
    ("data/hd/env/vis/act1_outdoors_night.json", "368608e3c4c6d8e5dd49a3b5db731e1818601b77052409307a9ddc9410106b40"),
    ("data/hd/env/ibl/act1_outdoors_cubemap.sh3", "a2f29752e5df791f10e34a20b7e874af7a6ab95701e0f7b5e1f9ead211c81fd4"),
    ("data/hd/env/vis/act1_outdoors_interior01_vis.json", "031fbd218e18764e1faa78fd17c3e59c547203005e7f76a712b784fbde3d53c5"),
];
/// `VERSION WARN:` line when `path` is a pinned act1_outdoors file whose bytes
/// differ from the pinned state (None for an unpinned path or an equal file).
pub fn pin_warning(path: &str, bytes: &[u8]) -> Option<String> {
    let (pinned_path, pinned) = ACT1_OUTDOORS_PINS.iter().find(|(q, _)| q.eq_ignore_ascii_case(path))?;
    let found = sha256_hex(bytes);
    (found != *pinned).then(|| format!("VERSION WARN: {pinned_path}: pinned sha256 {pinned}, found {found}; loading the installed file (CPU tests were proven on the pinned state)"))
}
static VERSION_WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Checks a pinned file and, when it changed, prints its warning to stderr
/// once per (file, found hash) and records it ([`version_warnings`]).
fn warn_if_changed(path: &str, bytes: &[u8]) {
    if let Some(w) = pin_warning(path, bytes) {
        let mut seen = VERSION_WARNINGS.lock().unwrap_or_else(|e| e.into_inner());
        if !seen.contains(&w) {
            eprintln!("{w}");
            seen.push(w);
        }
    }
}
/// Every `VERSION WARN:` line emitted by this process, in emission order.
pub fn version_warnings() -> Vec<String> {
    VERSION_WARNINGS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
/// Streamed Blood Moor assembly (= owner.json active assemblySHA256).
pub const STREAMED_ASSEMBLY_SHA: &str = "102bbf4e0b26354a60cbac08eb2800404e4d417b2d687fd8cc3648eb8a78f05e";
/// World units per assembled preset cell (40x8 grid over 3200x640).
pub const CELL_SIZE: f32 = 80.0;

/// Native behavior that remains unresolved after the 886 milestone 2: each item names what is
/// still unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Unresolved {
    /// Live single-player clock start; the environment allocates at noon, tick 0.
    LiveClockStart,
    /// Which component tags the visual-box trigger entity (HYP: local player);
    /// with none, the camera ray / ground-plane hit is used.
    VisualBoxTriggerTag,
    /// enableInsideLighting / enableHopeLightShadows (research 910 item 5, which
    /// corrects 886: characterShadowDarkness goes to CB10[49].x, not the directional secondary). Inside lighting feeds
    /// the CB1 set 3 secondary values ([`runtime_directionals`]); hope shadows tag the unit
    /// light as a shadow caster ([`unit_light_shadow_tag`]). Still open: the
    /// point-light shadow rendering path and one unit-light field.
    InsideLightingAndHopeShadows,
    /// Which directional lights the terrain CB1 packer emits (count/order).
    TerrainDirectionalPacker,
    /// Nested cluster biome references (e.g. test.json): no consumer found.
    NestedClusterBiomeReference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TimeOfDay {
    Dawn1,
    Dawn2,
    Day,
    Dusk1,
    Dusk2,
    Night,
}
impl TimeOfDay {
    pub const ALL: [TimeOfDay; 6] = [Self::Dawn1, Self::Dawn2, Self::Day, Self::Dusk1, Self::Dusk2, Self::Night];
    /// Suffix of the authored profile filename (`<biome>_<suffix>.json`).
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Dawn1 => "dawn1",
            Self::Dawn2 => "dawn2",
            Self::Day => "day",
            Self::Dusk1 => "dusk1",
            Self::Dusk2 => "dusk2",
            Self::Night => "night",
        }
    }
    pub fn parse(s: &str) -> Result<Self> {
        Self::ALL.into_iter().find(|t| t.suffix() == s).ok_or_else(|| bad(format!("unknown time of day {s}")))
    }
}

#[derive(Deserialize)]
struct V3 {
    x: f64,
    y: f64,
    z: f64,
}
#[derive(Deserialize)]
struct Q4 {
    x: f64,
    y: f64,
    z: f64,
    w: f64,
}

/// One authored DirectionalLightDefinitionComponent with its entity transform.
#[derive(Clone, Debug, Serialize)]
pub struct DirectionalLight {
    pub entity: String,
    pub color: [f32; 3],
    pub power: f32,
    pub diffuse: f32,
    pub specular: f32,
    pub light_mask: u32,
    pub shadow_caster: bool,
    /// Authored orientation quaternion (x, y, z, w).
    pub orientation: [f64; 4],
}
impl DirectionalLight {
    /// World direction: the orientation applied to +Z, in double precision.
    /// CPU-verified: reproduces the retained day/night world directions
    /// (pond24 audit) and the 878 setter's hard-coded day vector.
    pub fn world_direction(&self) -> [f64; 3] {
        let [x, y, z, w] = self.orientation;
        // q * (0,0,1) * q^-1
        [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)]
    }
    /// lightMask bit 0: the global environment lights (key/fill/back).
    pub fn is_environment(&self) -> bool {
        self.light_mask & 1 != 0
    }
}

/// VisualDataComponent fields consumed or reported by the map environment.
#[derive(Clone, Debug, Serialize)]
pub struct VisualProfile {
    pub path: String,
    pub sha256: String,
    pub exposure_value: f32,
    pub ibl_intensity: f32,
    pub key_light_shadow_pitch_deg: f32,
    /// characterShadowDarkness (frame record +0x48 -> CB10[49].x, 910 item 5).
    pub character_shadow_darkness: f32,
    /// CharacterBrightnessFactor (VisualData +0x2c) and characterContrastPoints
    /// (+0x54, two (x, y) points of the character V curve). Present in all 369 installed profiles.
    pub character_brightness_factor: f32,
    pub character_contrast_points: [f32; 4],
    /// CharacterShadowOrientation (frame record +0x38 = slice-1 direction, 910 item 5, STATIC), (x, y, z, w).
    /// None when a profile omits it.
    pub character_shadow_orientation: Option<[f64; 4]>,
    pub grading_lut: String,
    pub bloom: [f32; 4],
    /// Authored windDirection (unnormalised XYZ) and windScale from VisualDataComponent.
    pub wind_direction: [f32; 3],
    pub wind_scale: f32,
    /// Fog/depth-fog/height-fog values: consumed by no terrain PS register
    /// (ps_terrain 6bf62d4e has no fog input); reported for the fog/post owner.
    pub fog: serde_json::Value,
    pub lights: Vec<DirectionalLight>,
}
impl VisualProfile {
    pub fn parse(path: &str, bytes: &[u8]) -> Result<Self> {
        let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| Error::Json(path.into(), e))?;
        need(v["type"] == "VisualDataDefinition", "visual profile type")?;
        let ents = v["entities"].as_array().ok_or_else(|| bad("visual profile entities"))?;
        let mut vis = None;
        let mut lights = vec![];
        for e in ents {
            let name = e["name"].as_str().unwrap_or_default().to_string();
            let comps = e["components"].as_array().ok_or_else(|| bad("entity components"))?;
            let find = |t: &str| comps.iter().find(|c| c["type"] == t);
            if let Some(c) = find("VisualDataComponent") {
                need(vis.is_none(), "one VisualDataComponent")?;
                vis = Some(c.clone());
            }
            if let Some(c) = find("DirectionalLightDefinitionComponent") {
                let t = find("TransformDefinitionComponent").ok_or_else(|| bad("directional light transform"))?;
                let q: Q4 = serde_json::from_value(t["orientation"].clone()).map_err(|e| Error::Json(path.into(), e))?;
                let col: V3 = serde_json::from_value(c["color"].clone()).map_err(|e| Error::Json(path.into(), e))?;
                let f = |k: &str| c[k].as_f64().map(|x| x as f32).ok_or_else(|| bad(format!("light {k}")));
                lights.push(DirectionalLight {
                    entity: name.clone(),
                    color: [col.x as f32, col.y as f32, col.z as f32],
                    power: f("power")?,
                    diffuse: f("diffuseContribution")?,
                    specular: f("specularContribution")?,
                    light_mask: c["lightMask"].as_u64().ok_or_else(|| bad("lightMask"))? as u32,
                    shadow_caster: c["shadowCaster"].as_bool().unwrap_or(false),
                    orientation: [q.x, q.y, q.z, q.w],
                });
            }
        }
        let c = vis.ok_or_else(|| bad("VisualDataComponent missing"))?;
        let f = |k: &str| c[k].as_f64().map(|x| x as f32).ok_or_else(|| bad(format!("visual {k}")));
        let fog: serde_json::Map<String, serde_json::Value> =
            c.as_object().unwrap().iter().filter(|(k, _)| k.to_ascii_lowercase().contains("fog")).map(|(k, v)| (k.clone(), v.clone())).collect();
        Ok(Self {
            path: path.into(),
            sha256: sha256_hex(bytes),
            exposure_value: f("exposureValue")?,
            ibl_intensity: f("iblIntensity")?,
            key_light_shadow_pitch_deg: f("keyLightShadowPitchDeg")?,
            character_shadow_darkness: f("characterShadowDarkness")?,
            character_brightness_factor: f("characterBrightnessFactor")?,
            character_contrast_points: {
                let p = &c["characterContrastPoints"];
                let g = |k: &str| p[k].as_f64().map(|x| x as f32).ok_or_else(|| bad(format!("visual characterContrastPoints.{k}")));
                [g("x")?, g("y")?, g("z")?, g("w")?]
            },
            character_shadow_orientation: serde_json::from_value::<Q4>(c["characterShadowOrientation"].clone()).ok().map(|q| [q.x, q.y, q.z, q.w]),
            grading_lut: c["gradingLutFile"].as_str().unwrap_or_default().into(),
            bloom: [f("bloomCutoff")?, f("bloomIntensity")?, f("bloomSoftness")?, f("bloomSoftnessMultiplier")?],
            wind_direction: serde_json::from_value::<V3>(c["windDirection"].clone())
                .map(|w| [w.x as f32, w.y as f32, w.z as f32])
                .unwrap_or([1.0, 0.0, 0.0]),
            wind_scale: c["windScale"].as_f64().map(|x| x as f32).unwrap_or(0.5),
            fog: serde_json::Value::Object(fog),
            lights,
        })
    }
    /// Environment (mask bit 0) lights in authored entity order.
    pub fn environment_lights(&self) -> impl Iterator<Item = &DirectionalLight> {
        self.lights.iter().filter(|l| l.is_environment())
    }
    pub fn key_light(&self) -> Result<&DirectionalLight> {
        self.lights.iter().find(|l| l.entity == "global_key_light").ok_or_else(|| bad("global_key_light missing"))
    }
}

/// Biome definition fields that select the environment.
#[derive(Clone, Debug, Serialize)]
pub struct Biome {
    pub path: String,
    pub sha256: String,
    pub name: String,
    pub visual_profiles: Vec<String>,
    pub cubemap: String,
    pub sh3: String,
    pub sh3_sha256: String,
    /// Nine authored SH XYZ triples, unscaled.
    pub sh: [[f32; 3]; 9],
}
/// `.sh3` companion of an `.ibls` cubemap:
/// same stem, lower-case extension swap. Installed paths are lower-case.
pub fn sh3_path(cubemap: &str) -> Result<String> {
    let lower = cubemap.to_ascii_lowercase();
    let stem = lower.strip_suffix(".ibls").ok_or_else(|| bad("cubemap is not .ibls"))?;
    Ok(format!("{stem}.sh3"))
}
impl Biome {
    pub fn parse(path: &str, bytes: &[u8], read: &mut dyn FnMut(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| Error::Json(path.into(), e))?;
        need(v["type"] == "Biome", "biome type")?;
        let visual_profiles = v["visualDataFilenames"]
            .as_array()
            .ok_or_else(|| bad("visualDataFilenames"))?
            .iter()
            .map(|f| f["visualDataFilename"].as_str().map(str::to_string).ok_or_else(|| bad("visualDataFilename")))
            .collect::<Result<Vec<_>>>()?;
        let cubemap = v["iblSettings"]["cubemapFilename"].as_str().ok_or_else(|| bad("cubemapFilename"))?.to_string();
        let sh3 = sh3_path(&cubemap)?;
        let sb = read(&sh3)?;
        let rows: Vec<V3> = serde_json::from_slice(&sb).map_err(|e| Error::Json(sh3.clone(), e))?;
        need(rows.len() == 9, "sh3 has nine RGB triples")?;
        let sh = std::array::from_fn(|i| [rows[i].x as f32, rows[i].y as f32, rows[i].z as f32]);
        Ok(Self {
            path: path.into(),
            sha256: sha256_hex(bytes),
            name: v["name"].as_str().unwrap_or_default().into(),
            visual_profiles,
            cubemap,
            sh3,
            sh3_sha256: sha256_hex(&sb),
            sh,
        })
    }
    /// The authored profile file of `time` (by its `_<suffix>.json` name).
    pub fn profile_path(&self, time: TimeOfDay) -> Result<&str> {
        // A biome that lists the same file in every slot (front-end stages or single-profile biomes,
        // even if that shared filename carries a `_day.json` suffix) has that profile at every time.
        if !self.visual_profiles.is_empty() && self.visual_profiles.iter().all(|p| *p == self.visual_profiles[0]) {
            return Ok(&self.visual_profiles[0]);
        }
        let want = format!("_{}.json", time.suffix());
        let hits: Vec<&String> = self.visual_profiles.iter().filter(|p| p.to_ascii_lowercase().ends_with(&want)).collect();
        need(hits.len() == 1, "biome lists exactly one profile for the time of day")?;
        Ok(hits[0])
    }
}

/// An authored VisualDataBoxDefinitionComponent placed in world space.
#[derive(Clone, Debug, Serialize)]
pub struct VisualBox {
    pub entity: String,
    pub source: String,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub filename: String,
    pub priority: i64,
    pub flags: BTreeMap<String, bool>,
    /// The box's `targetId` (FadeTarget entities with the same targetId fade out
    /// while this box is INSIDE; string equality, wiki Technical/Roof fade). Not in receipts.
    #[serde(skip)]
    pub target_id: Option<String>,
}
impl VisualBox {
    pub fn contains_xz(&self, x: f32, z: f32) -> bool {
        x >= self.min[0] && x <= self.max[0] && z >= self.min[2] && z <= self.max[2]
    }
}

#[derive(Deserialize)]
struct AsmBiome {
    source: String,
    #[serde(rename = "biomeFilename")]
    biome: String,
    #[serde(rename = "perTileBiomeOverrides")]
    overrides: Vec<AsmTileOverride>,
}
/// One `perTileBiomeOverrides` row (preset-local tile, biome path); incomplete rows are skipped.
#[derive(Deserialize)]
struct AsmTileOverride {
    #[serde(default, rename = "tileX")]
    x: Option<i32>,
    #[serde(default, rename = "tileY")]
    y: Option<i32>,
    #[serde(default, rename = "biomeFilename")]
    biome: Option<String>,
}
#[derive(Deserialize)]
struct AsmPlacement {
    kind: String,
    #[serde(default)]
    cell: Option<[i32; 2]>,
    /// Tile origin of a preset at a non-cell origin (maze instances); keys its floor cell.
    #[serde(default, rename = "originTiles")]
    origin_tiles: Option<[i32; 2]>,
    #[serde(default, rename = "sizeTiles")]
    size_tiles: Option<[i32; 2]>,
}
struct AsmTransform {
    position: [f32; 3],
    orientation: [f32; 4],
    scale: [f32; 3],
}
impl<'de> Deserialize<'de> for AsmTransformWire {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct P {
            x: f32,
            y: f32,
            z: f32,
        }
        #[derive(Deserialize)]
        struct O {
            x: f32,
            y: f32,
            z: f32,
            w: f32,
        }
        #[derive(Deserialize)]
        struct T {
            position: P,
            orientation: O,
            scale: P,
        }
        let t = T::deserialize(d)?;
        Ok(AsmTransformWire(AsmTransform {
            position: [t.position.x, t.position.y, t.position.z],
            orientation: [t.orientation.x, t.orientation.y, t.orientation.z, t.orientation.w],
            scale: [t.scale.x, t.scale.y, t.scale.z],
        }))
    }
}
struct AsmTransformWire(AsmTransform);
#[derive(Deserialize)]
struct AsmComponent {
    #[serde(rename = "type")]
    ty: String,
    #[serde(default)]
    min: Option<serde_json::Value>,
    #[serde(default)]
    max: Option<serde_json::Value>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    priority: Option<i64>,
    #[serde(default, rename = "enableInsideLighting")]
    inside: Option<bool>,
    #[serde(default, rename = "enableHopeLightShadows")]
    hope: Option<bool>,
    #[serde(default, rename = "enableGlobalLights")]
    global: Option<bool>,
    #[serde(default, rename = "enableIBL")]
    ibl: Option<bool>,
    #[serde(default, rename = "enableGradingLutFile")]
    lut: Option<bool>,
    #[serde(default, rename = "targetId")]
    target_id: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct AsmEntity {
    entity: String,
    #[serde(rename = "transformChain")]
    chain: Vec<AsmChainSourced>,
    components: Vec<AsmComponent>,
    #[serde(rename = "offsetWorld", default)]
    offset: Option<[f32; 3]>,
    #[serde(default)]
    placement: Option<AsmPlacement>,
}
#[derive(Deserialize)]
struct AsmChainSourced {
    source: String,
    // Preset cell indexing needs only the definition source. The assembler
    // emits null when an entity has no authored transform.
    transform: Option<AsmTransformWire>,
}
#[derive(Deserialize)]
struct Assembly {
    biomes: Vec<AsmBiome>,
    entities: Vec<AsmEntity>,
}

/// How a position's biome was decided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum BiomeSource {
    /// The top-level preset placed in this cell names it (authored).
    Preset { cell: [i32; 2], preset: String },
    /// Generated room: hard-coded per-act table indexed by the
    /// levels.txt Act value (EMULATED for Blood Moor).
    ActTable { cell: [i32; 2], act: u32 },
}

/// Area resolution result for one world position.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AreaEnvironment {
    pub biome: String,
    pub source: BiomeSource,
    /// Highest-priority visual box containing the position (XZ), if any.
    pub visual_box: Option<usize>,
}

/// Full tile rectangle of a multi-cell placed preset (`sizeTiles` present),
/// used by [`AreaIndex::resolve`] so presets larger than 8x8 tiles cover their entire footprint in
/// every level (Arcane Sanctuary, Catacombs, Durance, Chaos Sanctuary, WSK, Throne, towns), not only
/// River of Flame (`river_preset`). Off: `D2R_PRESET_RECT_BIOME=0`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PresetRect {
    pub origin_tiles: [i32; 2],
    pub size_tiles: [i32; 2],
    pub preset: String,
}
impl PresetRect {
    pub fn contains_tile(&self, tile: (i32, i32)) -> bool {
        tile.0 >= self.origin_tiles[0]
            && tile.0 < self.origin_tiles[0].saturating_add(self.size_tiles[0])
            && tile.1 >= self.origin_tiles[1]
            && tile.1 < self.origin_tiles[1].saturating_add(self.size_tiles[1])
    }
}

/// The visual profiles follow the room preset's biome, not
/// the per-tile terrain override biome. Off: `D2R_ROOM_LIGHT_BIOME=0`.
pub fn room_light_biome_on() -> bool {
    std::env::var("D2R_ROOM_LIGHT_BIOME").map_or(true, |v| v.trim() != "0")
}

fn preset_rect_biome_on() -> bool {
    std::env::var("D2R_PRESET_RECT_BIOME").map_or(true, |v| v.trim() != "0")
}

/// Cell -> preset -> biome index and visual boxes of one assembled map.
#[derive(Clone, Debug, Serialize)]
pub struct AreaIndex {
    pub assembly_sha256: String,
    pub cells: BTreeMap<(i32, i32), String>,
    pub preset_biome: BTreeMap<String, String>,
    /// Biomes named by nested cluster definitions (not applied).
    pub cluster_biomes: BTreeMap<String, usize>,
    /// Biome of generated (non-preset) rooms of this level's act.
    pub level_biome: String,
    pub act: u32,
    pub visual_boxes: Vec<VisualBox>,
    /// Presets with perTileBiomeOverrides -> their override rows.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub override_presets: BTreeMap<String, usize>,
    /// Act IV: world tile (10 HD units) -> the biome its preset's perTileBiomeOverrides row names
    /// (placed at the preset's tile origin + (tileX, tileY), inside a cell that preset owns). Off with
    /// `D2R_TILE_BIOME_OVERRIDES=0` (the preset biome then covers the tile, as before).
    #[serde(skip)]
    pub tile_biomes: BTreeMap<(i32, i32), String>,
    /// Full tile footprints of placed presets carrying `sizeTiles`, deduplicated.
    #[serde(skip)]
    pub preset_rects: Vec<PresetRect>,
}
impl AreaIndex {
    /// Typed parse of the streamed assembly; only the fields needed here.
    /// `act` = levels.txt Act of the level (0 = Act I) and `level` its Id.
    pub fn from_assembly(bytes: &[u8], act: u32, level: u32) -> Result<Self> {
        let sha = sha256_hex(bytes);
        let a: Assembly = serde_json::from_slice(bytes).map_err(|e| Error::Json("assembly".into(), e))?;
        let mut preset_biome = BTreeMap::new();
        let mut cluster_biomes: BTreeMap<String, usize> = BTreeMap::new();
        let mut override_presets: BTreeMap<String, usize> = BTreeMap::new();
        for b in &a.biomes {
            // The preset's biomeFilename covers the preset; its perTileBiomeOverrides rows then replace
            // the biome of their tiles (the floor writer's rule, `generation/floors.rs`). HYPOTHESIS: an
            // override tile also takes its own biome's visual profile (the terrain dispatch uploads the tile's
            // effective biome block; the profile selection per tile is not established).
            if !b.overrides.is_empty() {
                *override_presets.entry(b.source.clone()).or_default() += b.overrides.len();
            }
            if b.source.contains("/preset/") {
                if let Some(old) = preset_biome.insert(b.source.clone(), b.biome.clone()) {
                    need(old == b.biome, "preset names two biomes")?;
                }
            } else {
                *cluster_biomes.entry(b.biome.clone()).or_default() += 1;
            }
        }
        let mut cells = BTreeMap::new();
        let mut preset_origins: BTreeMap<&str, Vec<[i32; 2]>> = BTreeMap::new();
        let mut preset_rects_set: BTreeSet<PresetRect> = BTreeSet::new();
        let mut visual_boxes = vec![];
        for e in &a.entities {
            let top = e.chain.first().ok_or_else(|| bad("empty transform chain"))?;
            if let Some(p) = &e.placement {
                if p.kind == "preset" {
                    let c = match p.origin_tiles {
                        Some(o) => [o[0].div_euclid(8), o[1].div_euclid(8)],
                        None => p.cell.ok_or_else(|| bad("preset placement without cell"))?,
                    };
                    let origin_tiles = p.origin_tiles.unwrap_or([c[0] * 8, c[1] * 8]);
                    preset_origins.entry(top.source.as_str()).or_default().push(origin_tiles);
                    if let Some(size_tiles) = p.size_tiles.filter(|s| s[0] > 0 && s[1] > 0) {
                        preset_rects_set.insert(PresetRect { origin_tiles, size_tiles, preset: top.source.clone() });
                    }
                    for c in river_preset::cells(p, c, act, level)? {
                        if let Some(old) = cells.insert((c[0], c[1]), top.source.clone()) {
                            need(old == top.source, "cell holds two top-level presets")?;
                        }
                    }
                }
            }
            for c in e.components.iter().filter(|c| c.ty == "VisualDataBoxDefinitionComponent") {
                // World box = offset + chain(local box). Admit only the authored
                // single-link, unrotated case; anything else is refused.
                need(e.chain.len() == 1, "visual box with nested transform chain")?;
                let t = &top.transform.as_ref().ok_or_else(|| bad("visual box without transform"))?.0;
                need(t.orientation == [0., 0., 0., 1.], "rotated visual box")?;
                let o = e.offset.unwrap_or([0.; 3]);
                let v3 = |v: &Option<serde_json::Value>| -> Result<[f32; 3]> {
                    let v = v.as_ref().ok_or_else(|| bad("visual box extent"))?;
                    Ok(["x", "y", "z"].map(|k| v[k].as_f64().unwrap_or(f64::NAN) as f32))
                };
                let (lo, hi) = (v3(&c.min)?, v3(&c.max)?);
                let w = |l: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| o[i] + t.position[i] + t.scale[i] * l[i]) };
                let (a0, a1) = (w(lo), w(hi));
                let min = std::array::from_fn(|i| a0[i].min(a1[i]));
                let max = std::array::from_fn(|i| a0[i].max(a1[i]));
                need(min.iter().chain(max.iter()).all(|v: &f32| v.is_finite()), "finite visual box")?;
                let mut flags = BTreeMap::new();
                for (k, v) in [("enableInsideLighting", c.inside), ("enableHopeLightShadows", c.hope), ("enableGlobalLights", c.global), ("enableIBL", c.ibl), ("enableGradingLutFile", c.lut)] {
                    if let Some(v) = v {
                        flags.insert(k.to_string(), v);
                    }
                }
                visual_boxes.push(VisualBox {
                    entity: e.entity.clone(),
                    source: top.source.clone(),
                    min,
                    max,
                    filename: c.filename.clone().ok_or_else(|| bad("visual box filename"))?,
                    priority: c.priority.unwrap_or(0),
                    flags,
                    // Authored as a string; a number is kept as its decimal text
                    target_id: c.target_id.as_ref().and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string()))).filter(|t| !t.is_empty()),
                });
            }
        }
        unrecorded_presets(&mut cells, &mut preset_rects_set, &mut preset_biome, act, level, |src| {
            a.biomes.iter().find(|b| b.source == src).map(|b| b.biome.clone())
        })?;
        let level_biome = generated_room_biome(act, level)?.to_string();
        // Presets that name no loadable biome would keep the previous biome;
        // every placed preset left here names one (checked above).
        let preset_rects: Vec<PresetRect> = preset_rects_set.into_iter().collect();
        let mut tile_biomes = BTreeMap::new();
        if crate::generation::floors::tile_overrides_on() {
            for b in a.biomes.iter().filter(|b| !b.overrides.is_empty()) {
                for o in preset_origins.get(b.source.as_str()).into_iter().flatten() {
                    for r in &b.overrides {
                        // A row with a blank biomeFilename is
                        // incomplete and skipped, as the floor writer skips it (`floors::tile_overrides`).
                        let (Some(x), Some(y), Some(biome)) = (r.x, r.y, r.biome.as_ref().filter(|b| !b.trim().is_empty())) else { continue };
                        let t = (o[0] + x, o[1] + y);
                        let owned = cells.get(&(t.0.div_euclid(8), t.1.div_euclid(8))).is_some_and(|p| *p == b.source)
                            || preset_rects.iter().any(|pr| pr.preset == b.source && pr.contains_tile(t));
                        if owned {
                            tile_biomes.insert(t, biome.clone());
                        }
                    }
                }
            }
        }
        Ok(Self { assembly_sha256: sha, cells, preset_biome, cluster_biomes, level_biome, act, visual_boxes, override_presets, tile_biomes, preset_rects })
    }

    /// loadperf Report 78: construct [`AreaIndex`] (and per-box `is_preset` flags) directly from
    /// an [`crate::generation::assembled::AssembledPiece`]'s `biomes` and `entities` without cloning
    /// `serde_json::Value` trees or round-tripping through `serde_json::to_vec` + `serde_json::from_slice`.
    /// Every field (`cells`, `preset_biome`, `cluster_biomes`, `override_presets`, `level_biome`,
    /// `act`, `visual_boxes`, `box_is_preset`) matches [`Self::from_assembly`] over the piece subset
    /// identically; `assembly_sha256` is a deterministic SHA-256 over the structured result.
    pub fn from_piece_direct(
        biomes: &[std::sync::Arc<serde_json::Value>],
        entities: &[crate::generation::assembled::Entity],
        act: u32,
        level: u32,
    ) -> Result<(Self, Vec<bool>)> {
        use std::collections::HashMap;
        use std::sync::Arc;

        let mut preset_biome = BTreeMap::new();
        let mut cluster_biomes: BTreeMap<String, usize> = BTreeMap::new();
        let mut override_presets: BTreeMap<String, usize> = BTreeMap::new();
        for b in biomes {
            let src = b["source"].as_str().ok_or_else(|| bad("biome source"))?;
            let biome = b["biomeFilename"].as_str().ok_or_else(|| bad("biomeFilename"))?;
            let overrides = b["perTileBiomeOverrides"].as_array().ok_or_else(|| bad("perTileBiomeOverrides"))?;
            if !overrides.is_empty() {
                *override_presets.entry(src.to_string()).or_default() += overrides.len();
            }
            if src.contains("/preset/") {
                if let Some(old) = preset_biome.insert(src.to_string(), biome.to_string()) {
                    need(old == biome, "preset names two biomes")?;
                }
            } else {
                *cluster_biomes.entry(biome.to_string()).or_default() += 1;
            }
        }

        let parse_i32_pair = |v: &serde_json::Value| -> Result<Option<[i32; 2]>> {
            if v.is_null() {
                return Ok(None);
            }
            let a = v.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad("placement i32 pair"))?;
            let x = a[0].as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| bad("placement i32 pair x"))?;
            let z = a[1].as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| bad("placement i32 pair z"))?;
            Ok(Some([x, z]))
        };

        let mut cells: BTreeMap<(i32, i32), String> = BTreeMap::new();
        let mut preset_origins: BTreeMap<String, Vec<[i32; 2]>> = BTreeMap::new();
        let mut preset_rects_set: BTreeSet<PresetRect> = BTreeSet::new();
        let mut visual_boxes: Vec<VisualBox> = Vec::new();
        let mut box_is_preset: Vec<bool> = Vec::new();
        let use_flags = crate::generation::assembled::entity_flags_fast_on();
        let mut seen_ptrs: crate::generation::assembled::PtrHashSet<(usize, usize)> = Default::default();
        let mut last_cell_ptrs: (usize, usize) = (0, 0);
        let mut row_has_box: HashMap<usize, bool> = HashMap::new();

        for e in entities {
            let chain = &e.row.chain;
            need(!chain.is_empty(), "empty transform chain")?;
            let preset = e.placement.is_preset();
            let has_box = if use_flags {
                (e.row.flags & crate::generation::assembled::ROW_HAS_VISUAL_BOX) != 0
            } else {
                *row_has_box.entry(Arc::as_ptr(&e.row) as usize).or_insert_with(|| {
                    e.row.components.iter().any(|c| c["type"] == "VisualDataBoxDefinitionComponent")
                })
            };
            if !has_box && !preset {
                continue;
            }
            let top = &chain[0];
            if preset {
                let pkey = (Arc::as_ptr(&e.placement) as usize, Arc::as_ptr(top) as usize);
                if (!use_flags || pkey != last_cell_ptrs) && seen_ptrs.insert(pkey) {
                    last_cell_ptrs = pkey;
                    let top_source = top["source"].as_str().ok_or_else(|| bad("transform chain source"))?;
                    let pv = &e.placement.value;
                    let origin_tiles = parse_i32_pair(&pv["originTiles"])?;
                    let cell = parse_i32_pair(&pv["cell"])?;
                    let size_tiles = parse_i32_pair(&pv["sizeTiles"])?;
                    let c = match origin_tiles {
                        Some(o) => [o[0].div_euclid(8), o[1].div_euclid(8)],
                        None => cell.ok_or_else(|| bad("preset placement without cell"))?,
                    };
                    let origin_tiles_val = origin_tiles.unwrap_or([c[0] * 8, c[1] * 8]);
                    preset_origins.entry(top_source.to_string()).or_default().push(origin_tiles_val);
                    if let Some(st) = size_tiles.filter(|s| s[0] > 0 && s[1] > 0) {
                        preset_rects_set.insert(PresetRect {
                            origin_tiles: origin_tiles_val,
                            size_tiles: st,
                            preset: top_source.to_string(),
                        });
                    }
                    let asm_p = AsmPlacement { kind: "preset".to_string(), cell, origin_tiles, size_tiles };
                    for cell_xy in river_preset::cells(&asm_p, c, act, level)? {
                        if let Some(old) = cells.get(&(cell_xy[0], cell_xy[1])) {
                            need(old == top_source, "cell holds two top-level presets")?;
                        } else {
                            cells.insert((cell_xy[0], cell_xy[1]), top_source.to_string());
                        }
                    }
                } else if use_flags {
                    last_cell_ptrs = pkey;
                }
            }
            if has_box {
                let top_source = top["source"].as_str().ok_or_else(|| bad("transform chain source"))?;
                let entity_name = e.row.entity.as_str().ok_or_else(|| bad("entity name"))?;
                let offset = match &e.offset {
                    crate::generation::assembled::Offset::Int(o) => [o[0] as f32, o[1] as f32, o[2] as f32],
                    crate::generation::assembled::Offset::Json(serde_json::Value::Null) => [0.0; 3],
                    crate::generation::assembled::Offset::Json(v) => {
                        let a = v.as_array().filter(|a| a.len() == 3).ok_or_else(|| bad("offsetWorld"))?;
                        [
                            a[0].as_f64().ok_or_else(|| bad("offsetWorld"))? as f32,
                            a[1].as_f64().ok_or_else(|| bad("offsetWorld"))? as f32,
                            a[2].as_f64().ok_or_else(|| bad("offsetWorld"))? as f32,
                        ]
                    }
                };
                for c in e.row.components.iter().filter(|c| c["type"] == "VisualDataBoxDefinitionComponent") {
                    need(chain.len() == 1, "visual box with nested transform chain")?;
                    // The transform is read with the typed reader of `from_assembly` (`AsmChainSourced::transform`):
                    // null is "visual box without transform", any other value that is not a complete
                    // position/orientation/scale record is the same `Error::Json` refusal, and a complete one gives
                    // the same f32 values.
                    let tv = &top["transform"];
                    if tv.is_null() {
                        return Err(bad("visual box without transform"));
                    }
                    let t = AsmTransformWire::deserialize(tv).map_err(|e| Error::Json("assembly".into(), e))?.0;
                    let (pos, scl) = (t.position, t.scale);
                    need(t.orientation == [0., 0., 0., 1.], "rotated visual box")?;
                    let v3 = |v: &serde_json::Value| -> Result<[f32; 3]> {
                        if v.is_null() {
                            return Err(bad("visual box extent"));
                        }
                        Ok(["x", "y", "z"].map(|k| v[k].as_f64().unwrap_or(f64::NAN) as f32))
                    };
                    let (lo, hi) = (v3(&c["min"])?, v3(&c["max"])?);
                    let w = |l: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| offset[i] + pos[i] + scl[i] * l[i]) };
                    let (a0, a1) = (w(lo), w(hi));
                    let min = std::array::from_fn(|i| a0[i].min(a1[i]));
                    let max = std::array::from_fn(|i| a0[i].max(a1[i]));
                    need(min.iter().chain(max.iter()).all(|v: &f32| v.is_finite()), "finite visual box")?;
                    let mut flags = BTreeMap::new();
                    for k in ["enableInsideLighting", "enableHopeLightShadows", "enableGlobalLights", "enableIBL", "enableGradingLutFile"] {
                        if let Some(v) = c[k].as_bool() {
                            flags.insert(k.to_string(), v);
                        }
                    }
                    let filename = c["filename"].as_str().ok_or_else(|| bad("visual box filename"))?.to_string();
                    let priority = c["priority"].as_i64().unwrap_or(0);
                    let target_id = match &c["targetId"] {
                        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
                        serde_json::Value::Number(n) => n.as_u64().map(|u| u.to_string()),
                        _ => None,
                    };
                    visual_boxes.push(VisualBox {
                        entity: entity_name.to_string(),
                        source: top_source.to_string(),
                        min,
                        max,
                        filename,
                        priority,
                        flags,
                        target_id,
                    });
                    box_is_preset.push(preset);
                }
            }
        }

        unrecorded_presets(&mut cells, &mut preset_rects_set, &mut preset_biome, act, level, |src| {
            biomes.iter().find(|b| b["source"].as_str() == Some(src)).and_then(|b| b["biomeFilename"].as_str()).map(str::to_owned)
        })?;
        let level_biome = generated_room_biome(act, level)?.to_string();
        let preset_rects: Vec<PresetRect> = preset_rects_set.into_iter().collect();
        let mut tile_biomes: BTreeMap<(i32, i32), String> = BTreeMap::new();
        if crate::generation::floors::tile_overrides_on() {
            for b in biomes {
                let Some(src) = b["source"].as_str() else { continue };
                let Some(overrides) = b["perTileBiomeOverrides"].as_array().filter(|o| !o.is_empty()) else { continue };
                for o in preset_origins.get(src).into_iter().flatten() {
                    for r in overrides {
                        let Some(x) = r["tileX"].as_i64().and_then(|v| i32::try_from(v).ok()) else { continue };
                        let Some(y) = r["tileY"].as_i64().and_then(|v| i32::try_from(v).ok()) else { continue };
                        let Some(biome) = r["biomeFilename"].as_str().filter(|s| !s.trim().is_empty()) else { continue };
                        let t = (o[0] + x, o[1] + y);
                        let owned = cells.get(&(t.0.div_euclid(8), t.1.div_euclid(8))).is_some_and(|p| p == src)
                            || preset_rects.iter().any(|pr| pr.preset == src && pr.contains_tile(t));
                        if owned {
                            tile_biomes.insert(t, biome.to_string());
                        }
                    }
                }
            }
        }

        // Deterministic composite identity hash over the structured AreaIndex fields.
        let mut h = Sha256::new();
        h.update(b"piece-env-direct1204\0");
        h.update(act.to_le_bytes());
        h.update(level.to_le_bytes());
        for (k, v) in &preset_biome {
            h.update(k.as_bytes());
            h.update(b"\0");
            h.update(v.as_bytes());
            h.update(b"\n");
        }
        for (k, n) in &cluster_biomes {
            h.update(k.as_bytes());
            h.update((*n as u64).to_le_bytes());
        }
        for (k, n) in &override_presets {
            h.update(k.as_bytes());
            h.update((*n as u64).to_le_bytes());
        }
        for ((x, z), p) in &cells {
            h.update(x.to_le_bytes());
            h.update(z.to_le_bytes());
            h.update(p.as_bytes());
            h.update(b"\0");
        }
        for vb in &visual_boxes {
            h.update(vb.entity.as_bytes());
            h.update(b"\0");
            h.update(vb.source.as_bytes());
            h.update(b"\0");
            h.update(vb.filename.as_bytes());
            h.update(vb.priority.to_le_bytes());
            for f in vb.min.iter().chain(vb.max.iter()) {
                h.update(f.to_bits().to_le_bytes());
            }
            for (fk, fv) in &vb.flags {
                h.update(fk.as_bytes());
                h.update([u8::from(*fv)]);
            }
            if let Some(tid) = &vb.target_id {
                h.update(tid.as_bytes());
            }
            h.update(b"\n");
        }
        for ((tx, ty), b) in &tile_biomes {
            h.update(tx.to_le_bytes());
            h.update(ty.to_le_bytes());
            h.update(b.as_bytes());
            h.update(b"\0");
        }
        for pr in &preset_rects {
            h.update(pr.origin_tiles[0].to_le_bytes());
            h.update(pr.origin_tiles[1].to_le_bytes());
            h.update(pr.size_tiles[0].to_le_bytes());
            h.update(pr.size_tiles[1].to_le_bytes());
            h.update(pr.preset.as_bytes());
            h.update(b"\0");
        }
        let sha: String = h.finalize().iter().map(|x| format!("{x:02x}")).collect();
        Ok((
            Self { assembly_sha256: sha, cells, preset_biome, cluster_biomes, level_biome, act, visual_boxes, override_presets, tile_biomes, preset_rects },
            box_is_preset,
        ))
    }
    pub fn cell_of(x: f32, z: f32) -> [i32; 2] {
        [(x / CELL_SIZE).floor() as i32, (z / CELL_SIZE).floor() as i32]
    }
    /// Resolve the area environment at world XZ.
    pub fn resolve(&self, x: f32, z: f32) -> AreaEnvironment {
        let cell = Self::cell_of(x, z);
        let tile = ((x / (CELL_SIZE / 8.)).floor() as i32, (z / (CELL_SIZE / 8.)).floor() as i32);
        let rect_preset = preset_rect_biome_on()
            .then(|| self.preset_rects.iter().find(|r| r.contains_tile(tile)).map(|r| &r.preset))
            .flatten();
        let (biome, source) = match rect_preset.or_else(|| self.cells.get(&(cell[0], cell[1]))) {
            Some(p) => {
                // The light biome is the player room's preset biomeFilename or the act table (a hard
                // switch). The perTileBiomeOverrides rows feed the terrain dispatch only; the terrain
                // keeps them through `generation/floors.rs`. `D2R_ROOM_LIGHT_BIOME=0`: an override tile also
                // selects its own biome's visual profiles, as before ( HYPOTHESIS).
                let biome = if room_light_biome_on() {
                    self.preset_biome[p].clone()
                } else {
                    self.tile_biomes.get(&tile).unwrap_or(&self.preset_biome[p]).clone()
                };
                (biome, BiomeSource::Preset { cell, preset: p.clone() })
            }
            None => {
                // Arcane Sanctuary walkways float over cosmic void and maze
                // dungeons (Act I Caves, Catacombs, Durance, Worldstone Keep / Throne, etc.) have room-margin
                // seams outside placed preset rects, and often mix multiple dungeon biomes (e.g. WSK mixes
                // `expansion_baallair.json` + `expansion_baallair_throneroom.json`, and Act I Caves mixes 83
                // `act1_caves.json` presets with 6 outdoor entrance presets). Whenever a majority of placed
                // presets in this area use non-town dungeon biome(s) distinct from `self.level_biome`, keep the
                // nearest placed dungeon preset's biome on unmapped/margin tiles instead of snapping to the
                // outdoor act fallback biome (`act1_outdoors`, `expansion_ruins`, etc.).
                let dungeon_fallback = preset_rect_biome_on()
                    .then(|| self.nearest_dungeon_biome(tile))
                    .flatten();
                let fallback = dungeon_fallback.unwrap_or_else(|| self.level_biome.clone());
                (fallback, BiomeSource::ActTable { cell, act: self.act })
            }
        };
        let visual_box = self
            .visual_boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.contains_xz(x, z))
            .max_by_key(|(i, b)| (b.priority, std::cmp::Reverse(*i)))
            .map(|(i, _)| i);
        AreaEnvironment { biome, source, visual_box }
    }
    /// The terrain biome of the tile at world XZ: its perTileBiomeOverrides row when one covers it, else the
    /// light biome of [`Self::resolve`].
    pub fn tile_biome(&self, x: f32, z: f32) -> String {
        let tile = ((x / (CELL_SIZE / 8.)).floor() as i32, (z / (CELL_SIZE / 8.)).floor() as i32);
        self.tile_biomes.get(&tile).cloned().unwrap_or_else(|| self.resolve(x, z).biome)
    }
    /// Visual boxes whose XZ footprint intersects `rect` = [x0, z0, x1, z1].
    pub fn boxes_in(&self, rect: [f32; 4]) -> Vec<&VisualBox> {
        self.visual_boxes.iter().filter(|b| b.max[0] >= rect[0] && b.min[0] <= rect[2] && b.max[2] >= rect[1] && b.min[2] <= rect[3]).collect()
    }

    /// Systemic dungeon fallback for unmapped/margin tiles (`resolve` `None` arm).
    /// Returns the biome of the nearest placed non-town dungeon preset within `MAX_DUNGEON_MARGIN_TILES` (12 tiles
    /// = 120 HD = 1.5 DS1 cells) when this area is predominantly a dungeon (more than half of placed presets use
    /// non-town biome(s) distinct from `self.level_biome`), so multi-biome dungeons (Worldstone Keep L2:
    /// `expansion_baallair` + `expansion_baallair_throneroom`), cave levels with outdoor entrance tiles (Act I Caves),
    /// and Arcane Sanctuary void walkways never snap to bright outdoor act daylight on room margins or adjacent tiles,
    /// while far out-of-range coordinates (e.g. `(200, 200)` HD = 18.4 tiles outside a lone `(0,0)` Act IV lava cell)
    /// cleanly fall back to `self.level_biome` (`act4_mesa.json`). Outdoor areas and towns still return `None`.
    /// Off switch for the distance cap: `D2R_DUNGEON_MARGIN_CAP=0`.
    fn nearest_dungeon_biome(&self, tile: (i32, i32)) -> Option<String> {
        const MAX_DUNGEON_MARGIN_TILES: i64 = 12;
        const MAX_DUNGEON_MARGIN_D2: i64 = MAX_DUNGEON_MARGIN_TILES * MAX_DUNGEON_MARGIN_TILES;
        let is_dungeon_biome = |biome: &str| -> bool {
            let low = biome.to_ascii_lowercase();
            let is_town = low.contains("_town") || low.contains("act4_fort");
            !is_town && !biome.eq_ignore_ascii_case(&self.level_biome)
        };
        let mut total = 0usize;
        let mut dungeon = 0usize;
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for p in self.cells.values() {
            if let Some(b) = self.preset_biome.get(p) {
                total += 1;
                if is_dungeon_biome(b) {
                    dungeon += 1;
                    *counts.entry(b.as_str()).or_default() += 1;
                }
            }
        }
        for r in &self.preset_rects {
            if let Some(b) = self.preset_biome.get(&r.preset) {
                total += 1;
                if is_dungeon_biome(b) {
                    dungeon += 1;
                    *counts.entry(b.as_str()).or_default() += 1;
                }
            }
        }
        // Fallback for minimal/synthetic assemblies where only `preset_biome` was populated without cell entries.
        if total == 0 {
            for b in self.preset_biome.values() {
                total += 1;
                if is_dungeon_biome(b) {
                    dungeon += 1;
                    *counts.entry(b.as_str()).or_default() += 1;
                }
            }
        }
        if dungeon == 0 || dungeon * 2 <= total {
            return None;
        }
        // Nearest placed dungeon preset by squared tile distance (preset_rects first, then 8x8 cells).
        let mut best: Option<(i64, &str)> = None;
        let rect_dist2 = |t: (i32, i32), x0: i32, z0: i32, x1: i32, z1: i32| -> i64 {
            let dx = if t.0 < x0 { x0 - t.0 } else if t.0 > x1 { t.0 - x1 } else { 0 } as i64;
            let dz = if t.1 < z0 { z0 - t.1 } else if t.1 > z1 { t.1 - z1 } else { 0 } as i64;
            dx * dx + dz * dz
        };
        for r in &self.preset_rects {
            if let Some(b) = self.preset_biome.get(&r.preset).filter(|b| is_dungeon_biome(b)) {
                let d2 = rect_dist2(
                    tile,
                    r.origin_tiles[0],
                    r.origin_tiles[1],
                    r.origin_tiles[0] + r.size_tiles[0] - 1,
                    r.origin_tiles[1] + r.size_tiles[1] - 1,
                );
                if best.is_none_or(|(d, _)| d2 < d) {
                    best = Some((d2, b.as_str()));
                }
            }
        }
        for (&(cx, cz), p) in &self.cells {
            if let Some(b) = self.preset_biome.get(p).filter(|b| is_dungeon_biome(b)) {
                let d2 = rect_dist2(tile, cx * 8, cz * 8, cx * 8 + 7, cz * 8 + 7);
                if best.is_none_or(|(d, _)| d2 < d) {
                    best = Some((d2, b.as_str()));
                }
            }
        }
        let margin_cap = std::env::var("D2R_DUNGEON_MARGIN_CAP").map_or(true, |v| v.trim() != "0");
        if let Some((d2, b)) = best {
            // Arcane Sanctuary (`act2_arcane`) is a floating void dungeon with wide
            // starfield gaps between walkways; far-out void coordinates must always remain `act2_arcane`
            // rather than snapping to sunlit `act2_outdoors`. Off switch: `D2R_ARCANE_VOID_UNBOUNDED=0`.
            let unbounded_void = b.to_ascii_lowercase().contains("act2_arcane")
                && std::env::var_os("D2R_ARCANE_VOID_UNBOUNDED").is_none_or(|v| v != "0");
            return (!margin_cap || unbounded_void || d2 <= MAX_DUNGEON_MARGIN_D2).then(|| b.to_string());
        }
        counts.into_iter().max_by_key(|(_, n)| *n).map(|(b, _)| b.to_string())
    }
}

/// Loaded original environment definitions (biomes and their profiles).
#[derive(Clone, Debug, Serialize)]
pub struct EnvironmentData {
    pub biomes: BTreeMap<String, Biome>,
    pub profiles: BTreeMap<String, VisualProfile>,
}
impl EnvironmentData {
    /// Load `biomes` and every profile they list through `read` (installed
    /// data paths, e.g. CASC-extracted `data/hd/env/...`). act1_outdoors
    /// files are compared with [`ACT1_OUTDOORS_PINS`]; a changed file loads
    /// and warns (`VERSION WARN:`), it is never refused.
    pub fn load(biomes: &[&str], read: &mut dyn FnMut(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let pinned = |p: &str, read: &mut dyn FnMut(&str) -> Result<Vec<u8>>| -> Result<Vec<u8>> {
            let b = read(p)?;
            warn_if_changed(p, &b);
            Ok(b)
        };
        let mut out = Self { biomes: BTreeMap::new(), profiles: BTreeMap::new() };
        for &bp in biomes {
            let bytes = pinned(bp, read)?;
            let biome = Biome::parse(bp, &bytes, &mut |p| pinned(p, read))?;
            for p in biome.visual_profiles.clone() {
                let pb = pinned(&p, read)?;
                out.profiles.insert(p.clone(), VisualProfile::parse(&p, &pb)?);
            }
            out.biomes.insert(bp.to_string(), biome);
        }
        Ok(out)
    }
    pub fn load_profile(&mut self, path: &str, read: &mut dyn FnMut(&str) -> Result<Vec<u8>>) -> Result<()> {
        if !self.profiles.contains_key(path) {
            let b = read(path)?;
            warn_if_changed(path, &b);
            self.profiles.insert(path.into(), VisualProfile::parse(path, &b)?);
        }
        Ok(())
    }
    /// The environment selected for an area and an explicit time of day.
    pub fn select(&self, area: &AreaEnvironment, time: TimeOfDay) -> Result<Selected<'_>> {
        let biome = self.biomes.get(&area.biome).ok_or_else(|| bad(format!("biome {} not loaded", area.biome)))?;
        let path = biome.profile_path(time)?;
        let profile = self.profiles.get(path).ok_or_else(|| bad("profile not loaded"))?;
        Ok(Selected { biome, profile, time })
    }
}
/// One selected (biome, profile) pair.
#[derive(Clone, Copy, Debug)]
pub struct Selected<'a> {
    pub biome: &'a Biome,
    pub profile: &'a VisualProfile,
    pub time: TimeOfDay,
}

/// Filesystem reader rooted at an extracted data directory (`<root>/data/...`).
pub fn file_reader(root: std::path::PathBuf) -> impl FnMut(&str) -> Result<Vec<u8>> {
    move |p: &str| {
        let rel = p.replace('\\', "/");
        if !rel.starts_with("data/") || rel.split('/').any(|s| s == ".." || s.is_empty()) {
            return Err(bad(format!("unsafe data path {rel:?}")));
        }
        let path = root.join(&rel);
        // arrow GameFiles: the game storage when active.
        d2r_assets::gamefiles::read_under(&root, &rel).map_err(|e| Error::Io(path.display().to_string(), e))
    }
}

/// pfcrash (user crash log, ZIP 47d: "piece 10 environment: environment: placed preset without biome
/// record", act 0 level 2). GPU result 2026-12-08: the realm window's lobby stage places
/// `data/hd/env/biome/ui_lobby.json` as a preset (`kind: "preset"`); its own biome record is in the assembly, but
/// the path has no `/preset/`, so the record was filed as a cluster biome and the whole piece was refused at every
/// realm start. A placed preset now takes its own record from the same assembly (`biomeFilename` of that
/// definition, the rule that every other placed preset follows). A placed preset without any record leaves the
/// preset map: its cells and footprint resolve as generated rooms. Each such preset is named once on stderr.
/// `D2R_PRESET_BIOME_LENIENT=0` restores the refusal.
pub fn preset_biome_lenient_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| preset_biome_lenient_for(std::env::var("D2R_PRESET_BIOME_LENIENT").ok().as_deref()))
}

fn preset_biome_lenient_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}

fn unrecorded_presets(
    cells: &mut BTreeMap<(i32, i32), String>,
    rects: &mut BTreeSet<PresetRect>,
    preset_biome: &mut BTreeMap<String, String>,
    act: u32,
    level: u32,
    own_record: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let missing: BTreeSet<String> = cells.values().filter(|p| !preset_biome.contains_key(*p)).cloned().collect();
    if missing.is_empty() {
        return Ok(());
    }
    need(preset_biome_lenient_on(), "placed preset without biome record")?;
    static SEEN: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
    let mut lost = BTreeSet::new();
    for p in &missing {
        let n = cells.values().filter(|c| *c == p).count();
        let own = own_record(p);
        if SEEN.lock().map(|mut s| s.insert(format!("{act}/{level}/{p}"))).unwrap_or(true) {
            match &own {
                Some(b) => eprintln!(
                    "environment pfcrash: act {act} level {level}: placed preset {p} ({n} cells) takes its own biome record {b} (filed as a cluster record: no /preset/ in the path); D2R_PRESET_BIOME_LENIENT=0 refuses"
                ),
                None => eprintln!(
                    "environment pfcrash: act {act} level {level}: placed preset {p} has no biome record ({n} cells resolve as generated rooms); D2R_PRESET_BIOME_LENIENT=0 refuses"
                ),
            }
        }
        match own {
            Some(b) => {
                preset_biome.insert(p.clone(), b);
            }
            None => {
                lost.insert(p.clone());
            }
        }
    }
    let missing = lost;
    cells.retain(|_, p| !missing.contains(p));
    rects.retain(|r| !missing.contains(&r.preset));
    Ok(())
}

/// Generated-room biome table, indexed by levels.txt Act;
/// level 117 is special-cased.
pub fn generated_room_biome(act: u32, level: u32) -> Result<&'static str> {
    if level == 117 {
        return Ok("data/hd/env/biome/expansion_ruins_snow.json");
    }
    const T: [&str; 5] = [
        "data/hd/env/biome/act1_outdoors.json",
        "data/hd/env/biome/act2_outdoors.json",
        "data/hd/env/biome/act3_jungle.json",
        "data/hd/env/biome/act4_mesa.json",
        "data/hd/env/biome/expansion_ruins.json",
    ];
    T.get(act as usize).copied().ok_or_else(|| bad("act outside the generated-room biome table"))
}

// ------------------------------------------------------------ clock ------
/// Classic day cycles: start degree of each cycle in
/// slot order dawn1 (sunrise), dawn2 (morning), day (noon), dusk1
/// (afternoon), dusk2 (sunset), night.
pub const CYCLE_START_DEGREES: [f64; 6] = [320., 340., 0., 160., 180., 200.];
/// 128 ticks per degree; one tick per 25 Hz game frame; night advances twice as fast in Acts I, II
/// and V.
pub const TICKS_PER_DEGREE: f64 = 128.;
pub const GAME_FRAMES_PER_SECOND: f64 = 25.;

/// Game day/night clock of Acts I/II/V (Act III night x10 and the Act IV
/// table are not admitted here).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct GameClock {
    /// Ticks since degree 0 (start of noon), modulo a full turn.
    pub ticks: f64,
}
impl GameClock {
    /// The environment allocates at noon with ticks 0; the live
    /// single-player start is [`Unresolved::LiveClockStart`].
    pub fn allocated() -> Self {
        Self { ticks: 0. }
    }
    /// Clock positioned at `frac` inside the cycle of `slot` (declared input).
    pub fn at(slot: TimeOfDay, frac: f64) -> Self {
        let (a, b) = Self::span(slot as usize);
        Self { ticks: (a + (b - a) * frac).rem_euclid(360.) * TICKS_PER_DEGREE }
    }
    fn span(i: usize) -> (f64, f64) {
        let a = CYCLE_START_DEGREES[i];
        let mut b = CYCLE_START_DEGREES[(i + 1) % 6];
        if b <= a {
            b += 360.;
        }
        (a, b)
    }
    pub fn degrees(&self) -> f64 {
        (self.ticks / TICKS_PER_DEGREE).rem_euclid(360.)
    }
    /// Current cycle (slot index) and fraction inside it.
    pub fn cycle(&self) -> (usize, f64) {
        let d = self.degrees();
        for i in 0..6 {
            let (a, b) = Self::span(i);
            let x = if d < a { d + 360. } else { d };
            if x >= a && x < b {
                return (i, (x - a) / (b - a));
            }
        }
        unreachable!("cycles cover the full turn")
    }
    /// Advance by `seconds` of real time.
    pub fn advance(&mut self, seconds: f64) {
        let night = self.cycle().0 == TimeOfDay::Night as usize;
        let rate = if night { 2. } else { 1. };
        self.ticks = (self.ticks + seconds * GAME_FRAMES_PER_SECOND * rate).rem_euclid(360. * TICKS_PER_DEGREE);
    }
}

/// Time-of-day profile weights (EMULATED, 30 cases):
/// triangular crossfade, neighbours 50/50 at boundaries, full weight mid-cycle.
pub fn time_of_day_weights(cycle: usize, frac: f64) -> Vec<(TimeOfDay, f64)> {
    let cur = TimeOfDay::ALL[cycle];
    if frac < 0.5 {
        let prev = TimeOfDay::ALL[(cycle + 5) % 6];
        let w = 0.5 + frac;
        if w >= 1. { vec![(cur, 1.)] } else { vec![(cur, w), (prev, 1. - w)] }
    } else if frac == 0.5 {
        vec![(cur, 1.)]
    } else {
        let next = TimeOfDay::ALL[(cycle + 1) % 6];
        vec![(cur, 1.5 - frac), (next, frac - 0.5)]
    }
}

// ------------------------------------------------------------ blend ------
/// Linear fade of a visual box (0.5 s both ways).
pub const VISUAL_BOX_FADE_SECONDS: f64 = 0.5;

/// One weighted context of the visual blend: wA counts every
/// context; wB gives box contexts 0 and is never scaled by boxes.
#[derive(Clone, Debug, Serialize)]
pub struct Context {
    pub profile: String,
    pub is_box: bool,
    pub w_a: f64,
    pub w_b: f64,
}
/// Push one context: earlier wA scale by (1-w); wB only for non-box pushes.
/// Non-finite weights are ignored and finite weights are clamped to `[0.0, 1.0]`.
pub fn push_context(ctx: &mut Vec<Context>, profile: &str, w: f64, is_box: bool) {
    if !w.is_finite() {
        return;
    }
    let w = w.clamp(0.0, 1.0);
    for c in ctx.iter_mut() {
        c.w_a *= 1. - w;
        if !is_box {
            c.w_b *= 1. - w;
        }
    }
    ctx.push(Context { profile: profile.into(), is_box, w_a: w, w_b: if is_box { 0. } else { w } });
}

/// Time-of-day contexts with their final emulated weights (the original
/// appends them with lerp so that the stored weights equal these).
pub fn time_of_day_contexts(biome: &Biome, weights: &[(TimeOfDay, f64)]) -> Result<Vec<Context>> {
    weights.iter().map(|(t, w)| Ok(Context { profile: biome.profile_path(*t)?.to_string(), is_box: false, w_a: *w, w_b: *w })).collect()
}

/// Blended terrain-relevant environment (plain weighted sums; quaternions
/// summed then normalised).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Blended {
    pub ibl_intensity: f32,
    pub exposure_value: f32,
    pub key_color: [f32; 3],
    pub key_power: f32,
    pub key_diffuse: f32,
    pub key_specular: f32,
    pub key_orientation: [f64; 4],
    /// characterShadowDarkness, always box-weighted (wA) (910 item 5) -> CB10[49].x.
    pub character_shadow_darkness: f32,
    /// CharacterBrightnessFactor and characterContrastPoints, never box-weighted
    /// (outdoor weights wB, 910 item 5). The game blends the VisualData fields before the
    /// curve producer; for blended profiles with different points, blending the points (not the
    /// curves) is HYPOTHESIS. All Act I outdoor profiles carry the same values.
    pub character_brightness_factor: f32,
    pub character_contrast_points: [f32; 4],
    /// CharacterShadowOrientation, never box-weighted (outdoor weights wB, 910 item 5 / Roof fade:
    /// "never weighted by the box: shadow orientation"), summed then normalised like the key orientation
    /// (HYPOTHESIS: the same quaternion blend). None when any weighted profile omits it.
    pub character_shadow_orientation: Option<[f64; 4]>,
    /// KeyLightShadowPitchDeg, never box-weighted (outdoor weights wB; 910 item 5 "never box-weighted: key
    /// shadow pitch"), the frame value = this value * pi/180 (910 item 5, STATIC). Weighted sum of the scalar.
    pub key_light_shadow_pitch_deg: f32,
    /// Blended windDirection and windScale (always box-weighted, wA -> CB10[55]).
    pub wind_direction: [f32; 3],
    pub wind_scale: f32,
}
impl Blended {
    pub fn key_world_direction(&self) -> [f64; 3] {
        DirectionalLight { entity: String::new(), color: [0.; 3], power: 0., diffuse: 0., specular: 0., light_mask: 0, shadow_caster: false, orientation: self.key_orientation }
            .world_direction()
    }
    /// CB10[55] weather wind row (normalised windDirection.xyz, windScale), matching the frame writer.
    pub fn wind_row(&self) -> [f32; 4] {
        let [x, y, z] = self.wind_direction;
        let len2 = x * x + y * y + z * z;
        if len2 > f32::EPSILON && len2.is_finite() {
            let inv = 1.0f32 / len2.sqrt();
            [x * inv, y * inv, z * inv, self.wind_scale]
        } else {
            [1.0, 0.0, 0.0, 0.0]
        }
    }
}
/// Visual-box flags that select per field between wA (box included) and wB
/// (outdoor only): enableIBL -> ambient intensity, enableGlobalLights ->
/// global key light values and exposure weight. Directions always use the
/// outdoor contexts.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct BoxFlags {
    pub global_lights: bool,
    pub ibl: bool,
}
pub fn blend(profiles: &BTreeMap<String, VisualProfile>, ctx: &[Context], flags: BoxFlags) -> Result<Blended> {
    let get = |p: &str| profiles.get(p).ok_or_else(|| bad(format!("profile {p} not loaded")));
    let pick = |c: &Context, use_a: bool| if use_a { c.w_a } else { c.w_b };
    let mask1 = |p: &VisualProfile| -> f64 { p.lights.iter().filter(|l| l.light_mask == 1).map(|l| l.power as f64).sum() };
    // L: blended runtime power of lightMask == 1 lights.
    let mut l_sum = 0f64;
    for c in ctx {
        l_sum += pick(c, flags.global_lights) * mask1(get(&c.profile)?);
    }
    let (mut ibl, mut ev, mut col, mut pow, mut dif, mut spe, mut q) = (0f64, 0f64, [0f64; 3], 0f64, 0f64, 0f64, [0f64; 4]);
    let mut dark = 0f64;
    let (mut bright, mut points) = (0f64, [0f64; 4]);
    let mut cso = Some([0f64; 4]);
    let mut pitch = 0f64;
    let (mut wind_dir, mut wind_scale) = ([0f64; 3], 0f64);
    for c in ctx {
        let p = get(&c.profile)?;
        let k = p.key_light()?;
        let wi = pick(c, flags.ibl);
        let wg = pick(c, flags.global_lights);
        ibl += wi * p.ibl_intensity as f64;
        // Per-context EV' = EV + log2(L/S_c) when both positive, else bypass; then weighted accumulation.
        let s = mask1(p);
        let e = p.exposure_value as f64 + if s > 0. && l_sum > 0. { (l_sum / s).log2() } else { 0. };
        ev += wg * e;
        for i in 0..3 {
            col[i] += wg * k.color[i] as f64;
        }
        pow += wg * k.power as f64;
        dark += c.w_a * p.character_shadow_darkness as f64;
        bright += c.w_b * p.character_brightness_factor as f64;
        for i in 0..4 {
            points[i] += c.w_b * p.character_contrast_points[i] as f64;
        }
        dif += wg * k.diffuse as f64;
        spe += wg * k.specular as f64;
        for i in 0..4 {
            q[i] += c.w_b * k.orientation[i];
        }
        pitch += c.w_b * p.key_light_shadow_pitch_deg as f64;
        for i in 0..3 {
            wind_dir[i] += c.w_a * p.wind_direction[i] as f64;
        }
        wind_scale += c.w_a * p.wind_scale as f64;
        if c.w_b != 0. {
            cso = match (cso, p.character_shadow_orientation) {
                (Some(a), Some(o)) => Some(std::array::from_fn(|i| a[i] + c.w_b * o[i])),
                _ => None,
            };
        }
    }
    let cso = cso.and_then(|a| {
        let n = a.iter().map(|v| v * v).sum::<f64>().sqrt();
        (n > 0.).then(|| a.map(|v| v / n))
    });
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    need(n > 0., "blended key orientation")?;
    Ok(Blended {
        ibl_intensity: ibl as f32,
        exposure_value: ev as f32,
        key_color: col.map(|v| v as f32),
        key_power: pow as f32,
        key_diffuse: dif as f32,
        key_specular: spe as f32,
        key_orientation: q.map(|v| v / n),
        character_shadow_darkness: dark as f32,
        character_brightness_factor: bright as f32,
        character_contrast_points: points.map(|v| v as f32),
        character_shadow_orientation: cso,
        key_light_shadow_pitch_deg: pitch as f32,
        wind_direction: wind_dir.map(|v| v as f32),
        wind_scale: wind_scale as f32,
    })
}
/// Frame exposure scalar .18/((2^EV*10)/65), copied to frame-block float 0 = CB10[0].x. f32 order.
pub fn exposure_scalar(ev: f32) -> f32 {
    0.18f32 / ((2f32.powf(ev) * 10.0) / 65.0)
}

/// Fade state of one visual box.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct BoxFade {
    pub weight: f64,
    pub inside: bool,
}
impl BoxFade {
    pub fn step(&mut self, inside: bool, seconds: f64) {
        self.inside = inside;
        let current = if self.weight.is_finite() { self.weight.clamp(0.0, 1.0) } else { 0.0 };
        if !seconds.is_finite() || seconds <= 0.0 {
            self.weight = current;
            return;
        }
        let d = seconds / VISUAL_BOX_FADE_SECONDS;
        self.weight = if inside { (current + d).min(1.) } else { (current - d).max(0.) };
    }
}
impl VisualBox {
    /// Trigger test: min <= point <= max on x, y and z.
    pub fn contains(&self, p: [f32; 3]) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }
    pub fn flags_for_blend(&self) -> BoxFlags {
        BoxFlags { global_lights: *self.flags.get("enableGlobalLights").unwrap_or(&false), ibl: *self.flags.get("enableIBL").unwrap_or(&false) }
    }
    /// True when this visual box marks an enclosed roof or indoor shelter
    /// (`enableInsideLighting` enabled or a roof `targetId` fade target attached).
    pub fn is_indoor_roof(&self) -> bool {
        *self.flags.get("enableInsideLighting").unwrap_or(&false) || self.target_id.is_some()
    }
}

#[cfg(test)]
#[path = "environment_tests.rs"]
mod tests;

// ------------------------------------------------ visual-box effects (910) --
// Research 910 item 5: STATIC + EMULATED (selector, fade tick) + BYTES.

/// FLT_EPSILON: the CB1 set builder skips lights below it.
pub const LIGHT_EPSILON: f32 = f32::EPSILON;
/// Directional lights per CB1 set.
pub const LIGHTS_PER_SET: usize = 3;

/// Per-draw CB1 directional set (EMULATED vectors): on the
/// instance lightMask, `&4` -> set 1, else `&8` -> set 2, else `&0x20` -> set 3,
/// else set 0.
pub fn light_set_for_mask(mask: u32) -> usize {
    if mask & 4 != 0 {
        1
    } else if mask & 8 != 0 {
        2
    } else if mask & 0x20 != 0 {
        3
    } else {
        0
    }
}
/// In-box lightMask writer (STATIC): while a visual box is active,
/// render instances inside the active box's world AABB get `(m & !8) | 0x20`
/// (set 3), the others `(m & !0x20) | 8` (set 2); with no active box the data
/// lightMask is kept. `inside_active_box` = None when no box is active. Which
/// box is "active" when several fade: HYPOTHESIS the last one processed (the
/// same manager slot that publishes the box flags).
pub fn box_light_mask(mask: u32, inside_active_box: Option<bool>) -> u32 {
    match inside_active_box {
        None => mask,
        Some(true) => (mask & !8) | 0x20,
        Some(false) => (mask & !0x20) | 8,
    }
}
/// Instance position used by the in-box test: HYPOTHESIS the instance world
/// origin (render instance transform translation); the trigger test itself is
/// the inclusive AABB test ([`VisualBox::contains`]).
pub fn instance_in_box(b: &VisualBox, world_origin: [f32; 3]) -> bool {
    b.contains(world_origin)
}
/// enableHopeLightShadows (STATIC): only when the box
/// also enables inside lighting, the unit (player) light component gets one field set to 0
/// and the shadow-caster tag (joined by the shadow-light collection). The point-light shadow
/// rendering path is HYPOTHESIS; the meaning of that field is UNRESOLVED.
pub fn unit_light_shadow_tag(box_flags: &BTreeMap<String, bool>) -> bool {
    let f = |k: &str| *box_flags.get(k).unwrap_or(&false);
    f("enableInsideLighting") && f("enableHopeLightShadows")
}

/// One runtime directional record after the visual blend: primary values, lightMask,
/// shadow-select and the secondary colour/power read only by set 3.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RuntimeDirectional {
    pub entity: String,
    pub color: [f32; 3],
    pub power: f32,
    pub diffuse: f32,
    pub specular: f32,
    pub light_mask: u32,
    /// Initial shadow-select: 0 for the shadow-casting key light, -1 otherwise
    /// (HYPOTHESIS: from shadowCaster; the terrain CB1 guard requires the key's 0).
    pub shadow_select: f32,
    pub secondary_color: [f32; 3],
    pub secondary_power: f32,
    /// World direction (orientation applied to +Z), blended with the outdoor
    /// weights like the key light (directions never use box weights).
    pub world_direction: [f64; 3],
}
/// Blend of every directional light slot (slot = entity name in authored order,
/// identical across the blended profiles; HYPOTHESIS). Primary values take wA when
/// `flags.global_lights`, else wB (as the key light); `light_mask` comes from the
/// dominant outdoor (non-box) context (highest `w_b`, breaking ties in favour of the
/// later-pushed context such as an active `VisEvent` like `diabloappears_vis.json` or
/// `denofevil_vis.json` whose `global_key_light` mask differs from the base biome).
/// `inside_lighting` = the active box profile when it enables inside lighting:
/// secondary = raw snapshot of that profile's same-slot light when
/// its lightMask has 8 and not 1, else white / power 0. Without it the secondary
/// equals the primary blend.
pub fn runtime_directionals(profiles: &BTreeMap<String, VisualProfile>, ctx: &[Context], flags: BoxFlags, inside_lighting: Option<&str>) -> Result<Vec<RuntimeDirectional>> {
    let get = |p: &str| profiles.get(p).ok_or_else(|| bad(format!("profile {p} not loaded")));
    let first = ctx.first().ok_or_else(|| bad("no visual context"))?;
    let slots: Vec<&str> = get(&first.profile)?.lights.iter().map(|l| l.entity.as_str()).collect();
    for c in ctx {
        let names: Vec<&str> = get(&c.profile)?.lights.iter().map(|l| l.entity.as_str()).collect();
        need(names == slots, "directional light slots differ between blended profiles (slot join unresolved)")?;
    }
    let boxp = inside_lighting.map(get).transpose()?;
    let mut out = Vec::with_capacity(slots.len());
    for (i, name) in slots.iter().enumerate() {
        let (mut col, mut pow, mut dif, mut spe, mut q) = ([0f64; 3], 0f64, 0f64, 0f64, [0f64; 4]);
        let mut mask: Option<(f64, u32)> = None;
        let mut caster = false;
        for c in ctx {
            let l = &get(&c.profile)?.lights[i];
            let w = if flags.global_lights { c.w_a } else { c.w_b };
            for k in 0..3 {
                col[k] += w * l.color[k] as f64;
            }
            pow += w * l.power as f64;
            dif += w * l.diffuse as f64;
            spe += w * l.specular as f64;
            for k in 0..4 {
                q[k] += c.w_b * l.orientation[k];
            }
            if !c.is_box {
                if mask.is_none_or(|(best_w, _)| c.w_b >= best_w) {
                    mask = Some((c.w_b, l.light_mask));
                }
                if c.w_b > 0.0 {
                    caster |= l.shadow_caster;
                }
            }
        }
        let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        need(n > 0., "blended light orientation")?;
        let dir = DirectionalLight { entity: String::new(), color: [0.; 3], power: 0., diffuse: 0., specular: 0., light_mask: 0, shadow_caster: false, orientation: q.map(|v| v / n) }.world_direction();
        let color = col.map(|v| v as f32);
        let power = pow as f32;
        let (secondary_color, secondary_power) = match boxp {
            Some(p) => {
                let l = &p.lights[i];
                if l.light_mask & 8 != 0 && l.light_mask & 1 == 0 { (l.color, l.power) } else { ([1.; 3], 0.) }
            }
            None => (color, power),
        };
        out.push(RuntimeDirectional {
            entity: name.to_string(),
            color,
            power,
            diffuse: dif as f32,
            specular: spe as f32,
            light_mask: mask.map(|(_, m)| m).ok_or_else(|| bad("no outdoor context for the light mask"))?,
            shadow_select: if caster { 0. } else { -1. },
            secondary_color,
            secondary_power,
            world_direction: dir,
        });
    }
    Ok(out)
}
/// One light of a CB1 directional set.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SetLight {
    pub entity: String,
    pub color: [f32; 3],
    pub diffuse: f32,
    pub specular: f32,
    pub power: f32,
    pub shadow_select: f32,
    pub world_direction: [f64; 3],
}
/// The four CB1 directional sets of builder (STATIC): set 0 = mask
/// bit 1, set 1 = bit 4, set 2 = bit 8, set 3 = bit 8 with the secondary colour
/// and power for lights lacking bit 1. Sets 1/2 turn shadow-select -1 into 1
/// for lights with mask 0x40. Lights with max colour, power below FLT_EPSILON or
/// zero diffuse and specular are skipped (evaluated on the values the set
/// uses; colour = rgb). At most 3 per set, pool order reversed (HYPOTHESIS: pool
/// order = authored slot order).
pub fn light_sets(records: &[RuntimeDirectional]) -> [Vec<SetLight>; 4] {
    let mut sets: [Vec<SetLight>; 4] = Default::default();
    for (s, set) in sets.iter_mut().enumerate() {
        let bit = [1, 4, 8, 8][s];
        for r in records.iter().rev() {
            if r.light_mask & bit == 0 || set.len() == LIGHTS_PER_SET {
                continue;
            }
            let (color, power) = if s == 3 && r.light_mask & 1 == 0 { (r.secondary_color, r.secondary_power) } else { (r.color, r.power) };
            let shadow_select = if (s == 1 || s == 2) && r.light_mask & 0x40 != 0 && r.shadow_select == -1. { 1. } else { r.shadow_select };
            if color.iter().fold(f32::NEG_INFINITY, |a, b| a.max(*b)) < LIGHT_EPSILON || (r.diffuse == 0. && r.specular == 0.) || power < LIGHT_EPSILON {
                continue;
            }
            set.push(SetLight { entity: r.entity.clone(), color, diffuse: r.diffuse, specular: r.specular, power, shadow_select, world_direction: r.world_direction });
        }
    }
    sets
}

/// Roof fade duration (0.5 s) and settle duration (0.4 s, CB2[21].z).
pub const FADE_TARGET_SECONDS: f64 = 0.5;
pub const FADE_SETTLE_SECONDS: f64 = 0.4;
/// FadeTarget fade state of one entity (defaults current 1.0, mode 0; tick mode 0, EMULATED
/// vectors). The target is 0 while an INSIDE visual box carries the entity's targetId,
/// else 1; a new target restarts the linear 0.5 s ramp from the current value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FadeTarget {
    pub current: f64,
    pub start: f64,
    pub target: f64,
    pub elapsed: f64,
}
impl Default for FadeTarget {
    fn default() -> Self {
        Self { current: 1., start: 1., target: 1., elapsed: 0. }
    }
}
impl FadeTarget {
    /// Target of a FadeTarget entity: 0 if an inside box has its targetId.
    pub fn target_for(target_id: &str, inside_box_target_ids: &[&str]) -> f64 {
        if inside_box_target_ids.contains(&target_id) { 0. } else { 1. }
    }
    pub fn step(&mut self, target: f64, dt: f64) {
        if target != self.target {
            self.start = self.current;
            self.target = target;
            self.elapsed = 0.;
        }
        if self.current == self.target {
            return;
        }
        self.elapsed += dt;
        let t = (self.elapsed / FADE_TARGET_SECONDS).clamp(0., 1.);
        self.current = self.start * (1. - t) + self.target * t;
        if t >= 1. {
            self.current = self.target;
            self.elapsed = 0.;
        }
    }
    /// Instance CB2[19].z = min(channel 0, channel 1); channel 1's
    /// writer is UNRESOLVED (component default 1.0). Fading instances (< 1)
    /// switch to the 0x21800000 passes (WBOIT ps_models_p 120..129 and the
    /// dither shadow/ghost programs): consumer not implemented here.
    pub fn instance_fade(&self, channel1: f64) -> f64 {
        self.current.min(channel1)
    }
}
/// The single-file front-end biomes and the named-slot rule.
#[cfg(test)]
mod single_profile_tests {
    use super::*;
    fn biome(profiles: &[&str]) -> Biome {
        Biome { path: "b".into(), sha256: String::new(), name: String::new(), visual_profiles: profiles.iter().map(|p| p.to_string()).collect(),
            cubemap: String::new(), sh3: String::new(), sh3_sha256: String::new(), sh: [[0.; 3]; 9] }
    }
    #[test]
    fn one_file_in_every_slot_is_every_time_and_named_slots_are_unchanged() {
        let ui = biome(&["data/hd/env/vis/ui_frontend_charactercreate.json"; 6]);
        for t in TimeOfDay::ALL {
            assert_eq!(ui.profile_path(t).unwrap(), "data/hd/env/vis/ui_frontend_charactercreate.json");
        }
        let names: Vec<String> = ["day", "dawn1", "dawn2", "dusk1", "dusk2", "night"].iter().map(|s| format!("data/hd/env/vis/a_{s}.json")).collect();
        let named = biome(&names.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(named.profile_path(TimeOfDay::Dawn2).unwrap(), "data/hd/env/vis/a_dawn2.json");
        assert!(biome(&["data/hd/env/vis/a.json", "data/hd/env/vis/b.json"]).profile_path(TimeOfDay::Day).is_err());
        assert!(biome(&[]).profile_path(TimeOfDay::Day).is_err());
    }

    #[test]
    fn multi_biome_and_entrance_dungeons_never_snap_to_outdoor_daylight() {
        // Worldstone Keep L2 (act 4, level 129): 2 distinct dungeon biomes (baallair + throneroom),
        // level_biome = expansion_ruins.json (daylight). Unmapped margin tiles must pick nearest dungeon biome.
        let mut preset_biome = BTreeMap::new();
        preset_biome.insert("data/hd/env/preset/expansion/baallair/room_a.json".into(), "data/hd/env/biome/expansion_baallair.json".into());
        preset_biome.insert("data/hd/env/preset/expansion/baallair/throne.json".into(), "data/hd/env/biome/expansion_baallair_throneroom.json".into());
        let mut cells = BTreeMap::new();
        cells.insert((10, 10), "data/hd/env/preset/expansion/baallair/room_a.json".into());
        cells.insert((12, 10), "data/hd/env/preset/expansion/baallair/room_a.json".into());
        cells.insert((20, 10), "data/hd/env/preset/expansion/baallair/throne.json".into());
        let wsk = AreaIndex {
            assembly_sha256: String::new(),
            cells,
            preset_biome,
            cluster_biomes: BTreeMap::new(),
            level_biome: "data/hd/env/biome/expansion_ruins.json".into(),
            act: 4,
            visual_boxes: vec![],
            override_presets: BTreeMap::new(),
            tile_biomes: BTreeMap::new(),
            preset_rects: vec![],
        };
        // Unmapped tile adjacent to room_a -> expansion_baallair (NOT expansion_ruins!)
        assert_eq!(wsk.resolve(11.0 * CELL_SIZE + 10.0, 10.0 * CELL_SIZE + 10.0).biome, "data/hd/env/biome/expansion_baallair.json");
        // Unmapped tile adjacent to throne -> expansion_baallair_throneroom (nearest dungeon preset!)
        assert_eq!(wsk.resolve(19.0 * CELL_SIZE + 10.0, 10.0 * CELL_SIZE + 10.0).biome, "data/hd/env/biome/expansion_baallair_throneroom.json");
        // far out-of-range query (> 12 tiles / 120 HD outside all placed presets) cleanly falls back to `level_biome`.
        assert_eq!(wsk.resolve(0.0, 0.0).biome, "data/hd/env/biome/expansion_ruins.json");

        // Act I Cave L1: majority act1_caves + 1 outdoor entrance preset (act1_outdoors).
        // Unmapped margin tile must stay act1_caves, NOT snap to act1_outdoors!
        let mut cave_biomes = BTreeMap::new();
        cave_biomes.insert("data/hd/env/preset/act1/caves/cave_a.json".into(), "data/hd/env/biome/act1_caves.json".into());
        cave_biomes.insert("data/hd/env/preset/act1/caves/cave_ent.json".into(), "data/hd/env/biome/act1_outdoors.json".into());
        let mut cave_cells = BTreeMap::new();
        cave_cells.insert((0, 0), "data/hd/env/preset/act1/caves/cave_ent.json".into());
        cave_cells.insert((2, 0), "data/hd/env/preset/act1/caves/cave_a.json".into());
        cave_cells.insert((4, 0), "data/hd/env/preset/act1/caves/cave_a.json".into());
        let cave = AreaIndex {
            assembly_sha256: String::new(),
            cells: cave_cells,
            preset_biome: cave_biomes,
            cluster_biomes: BTreeMap::new(),
            level_biome: "data/hd/env/biome/act1_outdoors.json".into(),
            act: 0,
            visual_boxes: vec![],
            override_presets: BTreeMap::new(),
            tile_biomes: BTreeMap::new(),
            preset_rects: vec![],
        };
        assert_eq!(cave.resolve(3.0 * CELL_SIZE + 10.0, 10.0).biome, "data/hd/env/biome/act1_caves.json");

        // Outdoor area (Blood Moor): majority act1_outdoors + 1 cave entrance -> unmapped keeps act1_outdoors.
        let mut moor_cells = BTreeMap::new();
        moor_cells.insert((0, 0), "data/hd/env/preset/act1/caves/cave_ent.json".into());
        moor_cells.insert((2, 0), "data/hd/env/preset/act1/caves/cave_ent.json".into());
        moor_cells.insert((4, 0), "data/hd/env/preset/act1/caves/cave_a.json".into());
        let moor = AreaIndex { cells: moor_cells, ..cave };
        assert_eq!(moor.resolve(3.0 * CELL_SIZE + 10.0, 10.0).biome, "data/hd/env/biome/act1_outdoors.json");
    }
}
