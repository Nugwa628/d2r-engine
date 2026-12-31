//! Piece assembly: resolve an original-generator piece layout to HD preset,
//! cluster and prefab placements (port of
//! `artifacts/blood-moor-endless151/assemble_region.py`).
//!
//! Original: the HD preset/cluster/prefab JSON, the installed model catalogue,
//! the `lvlprest.txt` File columns and the original cluster path format
//! `"%s%s/%s_%d.json"` with prefix `data/hd/env/cluster/` (observed original
//! path routine, evidence `blood-moor-map-worker/tree17/path-controls.json`).
//! Authored (from_window_sources adapter rules, retained unchanged): flat room ground
//! (`outdoor_lod0.model` scaled 80x80, zero height), ModelVariation components
//! omitted, `inheritOnlyPosition` unresolved, translation-only piece joining.
//! ModelVariation: the original selection arithmetic is reused from
//! `window_packets::model_variation`; the draw source (native MT19937 seed, visit
//! order, context lifetime) is unresolved, so a component is only selected when the
//! caller sets a [`VariationDrawSource`]. Without one the component stays omitted.
//! TransformVariation: an entity without a `TransformDefinitionComponent`
//! is placed by its `TransformVariationDefinitionComponent`: position and (fixed) scale from
//! the file, rotation from the draw source ([`VariationDrawSource::rotation`]). Without a
//! rotation the entity's models stay omitted ([`TRANSFORM_VARIATION_UNRESOLVED`]).
//! This is a placement manifest, not terrain-cache parity.
use d2r_assets::source::AssetSource;
pub use super::assembled::{AssembledPiece, Chain, Entity, EntityRow, Issues, Link, ModelRow, Offset, Placement, PlacementKind, Provenance};
use super::assembled::value_bytes;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub struct AssemblyError(pub String);
impl std::fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for AssemblyError {}
pub type Result<T> = std::result::Result<T, AssemblyError>;
fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(AssemblyError(m.into()))
}

/// Installed game file names (lower case), e.g. from the CASC index
/// `.local/catalog.json` (`[{"path":..}, ..]`). Only membership is used.
#[derive(Clone, Debug, Default)]
pub struct InstalledCatalog {
    paths: HashSet<String>,
}
impl InstalledCatalog {
    pub fn from_catalog_json(bytes: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| AssemblyError(e.to_string()))?;
        let rows = v.as_array().ok_or_else(|| AssemblyError("catalog is not an array".into()))?;
        let paths = rows
            .iter()
            .filter_map(|r| r["path"].as_str())
            .map(|p| p.to_ascii_lowercase())
            .collect();
        Ok(Self { paths })
    }
    pub fn from_paths<I: IntoIterator<Item = String>>(paths: I) -> Self {
        Self { paths: paths.into_iter().map(|p| p.to_ascii_lowercase()).collect() }
    }
    fn model_file(&self, logical: &str) -> String {
        if let Some(path) = crate::model_detail::selected(logical).filter(|p| self.contains(p)) {
            return path;
        }
        if self.contains(logical) { return logical.to_owned(); }
        format!("{}_lod0.model", logical.strip_suffix(".model").unwrap_or(logical))
    }

    pub fn contains(&self, p: &str) -> bool {
        self.paths.contains(p)
    }
}

/// `lvlprest.txt` rows by Def: File1..File6 (original excel table).
#[derive(Clone, Debug, Default)]
pub struct PresetFiles {
    files: HashMap<i64, Vec<String>>,
}
impl PresetFiles {
    pub fn from_lvlprest_txt(text: &str) -> Result<Self> {
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().ok_or_else(|| AssemblyError("empty lvlprest".into()))?.split('\t').collect();
        let col = |n: &str| head.iter().position(|h| *h == n);
        let def = col("Def").ok_or_else(|| AssemblyError("lvlprest Def column".into()))?;
        let fcols: Vec<usize> = (1..=6)
            .map(|i| col(&format!("File{i}")).ok_or_else(|| AssemblyError(format!("lvlprest File{i}"))))
            .collect::<Result<_>>()?;
        let mut files = HashMap::new();
        for l in lines {
            let c: Vec<&str> = l.split('\t').collect();
            let Some(d) = c.get(def).and_then(|s| s.trim().parse::<i64>().ok()) else { continue };
            if !c[def].bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            files.insert(d, fcols.iter().map(|&i| c.get(i).unwrap_or(&"").to_string()).collect());
        }
        Ok(Self { files })
    }
    /// HD preset JSON for (def, fileIndex): `data/hd/env/preset/<File{n+1} without .ds1>.json`.
    pub fn hd_preset(&self, def: i64, file_index: i64) -> Option<String> {
        let f = self.files.get(&def)?.get(usize::try_from(file_index).ok()?)?;
        let f = f.replace('\\', "/").to_ascii_lowercase();
        let f = if f.is_empty() { "0".to_string() } else { f };
        Some(format!("data/hd/env/preset/{}.json", f.strip_suffix(".ds1").unwrap_or(&f)))
    }
}

/// The `presetFilename` of HD preset `def`'s `specialTiles` entry for DT1 tile `index` of
/// library `dt1` (any case and slash style), lower case. The entry is found by the DT1 tile index at
/// the end of its `name` (data-derived: in the Act I presets the ten Stones.dt1 entries end in exactly
/// the ten tile indices of key (0, 24, 0); the game's own key, `tileIdentifier`, is UNRESOLVED).
pub fn special_tile_preset(def: &Value, dt1: &str, index: i64) -> Option<String> {
    let norm = |s: &str| s.to_ascii_lowercase().replace('\\', "/");
    let want = norm(dt1);
    let suffix = format!("_{index}");
    def["specialTiles"]
        .as_object()?
        .iter()
        .filter(|(k, _)| norm(k) == want)
        .flat_map(|(_, v)| v.as_array().map(|a| a.as_slice()).unwrap_or(&[]))
        .find(|e| e["name"].as_str().is_some_and(|n| n.ends_with(&suffix)))
        .and_then(|e| e["presetFilename"].as_str())
        .map(norm)
}

/// Original cluster path routine, observed format `"%s%s/%s_%d.json"` with
/// prefix `data/hd/env/cluster/`, path = DS1 path below `data/global/tiles/`
/// without extension, name = DS1 file stem, index = substitution group index.
pub fn cluster_path(ds1_source: &str, group: i64) -> Option<String> {
    let s = ds1_source.replace('\\', "/").to_ascii_lowercase();
    let rel = s.strip_prefix("data/global/tiles/")?.strip_suffix(".ds1")?;
    let name = rel.rsplit('/').next()?;
    Some(format!("data/hd/env/cluster/{rel}/{name}_{group}.json"))
}

/// Ordered extracted roots (first hit wins), like the Python `read()` search
/// order (worker source tree, then region extraction).
pub struct Roots(pub Vec<d2r_assets::source::ExtractedFolder>);
impl AssetSource for Roots {
    fn game_files_session(&self) -> Option<&'static d2r_assets::gamefiles::GameFiles> {
        self.0.iter().find_map(AssetSource::game_files_session)
    }
    fn read(&mut self, name: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
        let mut last = d2r_assets::Error(format!("{name}: no roots"));
        for r in &mut self.0 {
            match r.read(name) {
                Ok(a) => return Ok(a),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

impl Roots {
    /// The extraction roots from_window_sources read from, in its search order
    /// (worker source tree, endless extraction, region-5 extraction).
    pub fn from_window_sources(repo: &std::path::Path) -> d2r_assets::Result<Self> {
        let e = repo.join("artifacts/blood-moor-endless151");
        Ok(Self(vec![
            d2r_assets::source::ExtractedFolder::new(repo.join("artifacts/blood-moor-map-worker/source"))?,
            d2r_assets::source::ExtractedFolder::new(e.join("source"))?,
            d2r_assets::source::ExtractedFolder::new(e.join("pipeline17/region-5/source"))?,
        ]))
    }
}

impl Roots {
    /// Roots for `LayoutTables::load`: the worker extraction (lvlprest, lvlsub, DS1)
    /// and the full excel extraction `.local/extracted` (objpreset.txt, objects.txt).
    pub fn layout(repo: &std::path::Path) -> d2r_assets::Result<Self> {
        Ok(Self(vec![
            d2r_assets::source::ExtractedFolder::new(repo.join("artifacts/blood-moor-map-worker/source"))?,
            d2r_assets::source::ExtractedFolder::new(repo.join(".local/extracted"))?,
        ]))
    }
}

/// Keep immutable component arrays shared across placements of the same
/// prefab. Metadata is the residual document used for biome and special tiles.
struct ParsedDefinition {
    metadata: Value,
    entities: Vec<(Value, Arc<[Value]>)>,
}

impl ParsedDefinition {
    fn new(mut metadata: Value) -> Self {
        let objects = metadata.get_mut("entities").and_then(Value::as_array_mut)
            .map(std::mem::take).unwrap_or_default();
        let terrain = metadata.get_mut("terrain").filter(|v| truthy(v)).map(Value::take);
        let entities = objects.into_iter().chain(terrain).map(|mut entity| {
            let components = entity.get_mut("components").and_then(Value::as_array_mut)
                .map(std::mem::take).unwrap_or_default();
            (entity, Arc::<[Value]>::from(components))
        }).collect();
        Self { metadata, entities }
    }
}

/// Reads HD JSON definitions; records `sources` like the Python `read()`.
pub struct DefinitionReader<'a> {
    pub source: &'a mut dyn AssetSource,
    cache: HashMap<String, (Arc<ParsedDefinition>, Arc<str>)>,
    /// Cross-call expansion cache (definitions are immutable original data);
    /// replays the issues/sources the first expansion produced, in order.
    expanded: ExpansionCache,
    /// Draw source for `ModelVariationDefinitionComponent` selection; `None` (default)
    /// keeps the component omitted with its "selection unresolved" issue.
    variation: Option<Box<dyn VariationDrawSource + 'a>>,
}

/// Issue reason of an omitted `ModelVariationDefinitionComponent` (no draw source set).
pub const VARIATION_UNRESOLVED: &str = "Original model variation selection unresolved; component omitted from rendered placements";

/// Issue reason of an entity placed by a `TransformVariationDefinitionComponent` (no
/// `TransformDefinitionComponent`) whose transform pick is unresolved; its models are omitted.
/// The issue lists `resolved` and `unresolved` parts (`position`, `scale`, `rotation`,
/// `model`).
pub const TRANSFORM_VARIATION_UNRESOLVED: &str =
    "Original transform variation pick unresolved; entity omitted from rendered placements";

/// Supplies the raw 32-bit MT19937 output the original selection consumes for one
/// `ModelVariationDefinitionComponent` visit (seam; coldplains).
///
/// Original (STATIC): threshold = f32(word & 0x7fffff) * 2^-23 *
/// total, total = f32 sum of the weights in source order; the first candidate whose f32
/// running sum is >= threshold, else the last one; the chosen entry's properties replace the
/// component's. UNRESOLVED: the native seed of the processing context's MT19937, the
/// source-component insertion order (which instance consumes which draw) and the context
/// lifetime. There is deliberately no production implementation: any implementation is a
/// draw-source policy that needs approval and must say so in [`label`](Self::label).
///
/// Visits come in assembly order (placements in layout order, then the definition's
/// variation components in expansion order); this is not the native visit order.
pub trait VariationDrawSource {
    /// Recorded with every selection (`model.variationSelection.drawSource`) and with every
    /// visit it declines.
    fn label(&self) -> &str;
    /// One raw MT19937 output for this visit, or `None` to leave the component omitted.
    fn draw(&mut self, visit: &VariationVisit<'_>) -> Option<u32>;
    /// Start of one definition instantiation (one placement of one top-level definition),
    /// before its [`draw`](Self::draw) and [`rotation`](Self::rotation) calls. Default: nothing.
    fn begin(&mut self, _definition: &str, _placement: &Value) {}
    /// Rotation of one `TransformVariationDefinitionComponent` (entity without a
    /// `TransformDefinitionComponent`), Euler degrees `[x, y, z]`, or `None` to leave the
    /// entity omitted (default). Called after every `draw` of the same instantiation, in
    /// expansion order, whether or not that entity's model pick succeeded.
    fn rotation(&mut self, _visit: &TransformVariationVisit<'_>) -> Option<[f32; 3]> {
        None
    }
    /// Scale `[x, y, z]` of the same component, called right after its
    /// [`rotation`](Self::rotation) for the same visit. `None` (default): a fixed scale
    /// (`minScale` == `maxScale`) is still placed, a scale range leaves the entity omitted
    /// ("transform variation scale range unresolved").
    fn scale(&mut self, _visit: &TransformVariationVisit<'_>) -> Option<[f32; 3]> {
        None
    }
    /// loadperf build 11: load what a later [`draw`](Self::draw) or [`rotation`](Self::rotation) of a site in
    /// definition file `source` with a chain of `chain_len` entries would load, without drawing. Default: nothing.
    fn warm(&mut self, _source: &str, _chain_len: usize) {}
}

/// One placed `TransformVariationDefinitionComponent` of an entity without a
/// `TransformDefinitionComponent`.
pub struct TransformVariationVisit<'v> {
    pub placement: &'v Value,
    /// Placement offset in world units.
    pub offset: [i64; 3],
    /// Top-level definition placed.
    pub definition: &'v str,
    /// Definition file holding the entity, its `name` and `id`.
    pub source: &'v str,
    pub entity: &'v Value,
    pub id: &'v Value,
    pub chain: &'v Chain,
    /// The component as authored (`position`, `minRotation`, `maxRotation`,
    /// `rotationIncrement`, `minScale`, `maxScale`, `scaleIncrement`).
    pub component: &'v Value,
    pub min_rotation: [f32; 3],
    pub max_rotation: [f32; 3],
    pub rotation_increment: [f32; 3],
}

/// One placed `ModelVariationDefinitionComponent`.
pub struct VariationVisit<'v> {
    /// Placement provenance (preset cell/def/fileIndex, or the cluster substitution).
    pub placement: &'v Value,
    /// Placement offset in world units.
    pub offset: [i64; 3],
    /// Top-level definition placed.
    pub definition: &'v str,
    /// Definition file holding the entity, its `name` and `id`.
    pub source: &'v str,
    pub entity: &'v Value,
    pub id: &'v Value,
    pub chain: &'v Chain,
    /// The component as authored.
    pub component: &'v Value,
    /// Candidate weights in source order, duplicates kept.
    pub weights: &'v [f32],
}

/// A `ModelVariationDefinitionComponent` of an expanded definition: its candidates in
/// source order (duplicate entries kept as separate candidates).
struct VariationSite {
    source: Arc<str>,
    entity: Value,
    id: Value,
    chain: Chain,
    components: Arc<[Value]>,
    component: Value,
    weights: Vec<f32>,
    /// Entry JSON and installed model path (`None`: absent from the catalogue).
    candidates: Vec<(Value, Option<Arc<str>>)>,
    /// Index into `Expanded::transform_sites` when the entity is placed by a
    /// TransformVariation.
    transform_site: Option<usize>,
}

/// An entity placed by a `TransformVariationDefinitionComponent` (no
/// `TransformDefinitionComponent`): its chain (last link transform `null`), the component and
/// the entity's fixed-model rows, placed once the rotation is known.
struct TransformSite {
    source: Arc<str>,
    entity: Value,
    id: Value,
    chain: Chain,
    component: Value,
    rows: Vec<Arc<ModelRow>>,
}

fn vec3(v: &Value) -> [f32; 3] {
    ["x", "y", "z"].map(|k| v[k].as_f64().unwrap_or(0.0) as f32)
}

/// Transform of a TransformVariation entity for a drawn rotation: the file's `position`, its
/// fixed scale (`minScale` == `maxScale`) and the rotation in degrees as the quaternion
/// q = qy * qx * qz (Hamilton product, stored x, y, z, w), each q_a = (sin(a/2) on its axis,
/// cos(a/2)): STATIC (variant). A y-only rotation (every stock case) gives
/// (0, sin(y/2), 0, cos(y/2)). A scale range (`minScale` != `maxScale`) takes the draw
/// source's scale (variant: step x increment + min); without one it is unresolved.
fn transform_variation_transform(c: &Value, rot: [f32; 3], drawn_scale: Option<[f32; 3]>) -> std::result::Result<Value, &'static str> {
    if !c["position"].is_object() {
        return Err("transform variation without a position");
    }
    let q = euler_yxz_quaternion(rot);
    let scale = match drawn_scale {
        Some(s) if c["minScale"] != c["maxScale"] => json!({"x": s[0], "y": s[1], "z": s[2]}),
        _ if c["minScale"] != c["maxScale"] => return Err("transform variation scale range unresolved"),
        _ if c["minScale"].is_object() => c["minScale"].clone(),
        _ => json!({"x": 1.0, "y": 1.0, "z": 1.0}),
    };
    Ok(json!({"position": c["position"], "orientation": {"x": q[0], "y": q[1], "z": q[2], "w": q[3]},
        "scale": scale, "inheritOnlyPosition": false}))
}

/// `qy * qx * qz` (Hamilton) of rotations in degrees about x, y, z; `[x, y, z, w]`.
/// STATIC (variant's reading of the transform-variation pick).
pub fn euler_yxz_quaternion(deg: [f32; 3]) -> [f64; 4] {
    let axis = |k: usize| {
        let h = (deg[k] as f64).to_radians() / 2.0;
        let mut q = [0.0, 0.0, 0.0, h.cos()];
        q[k] = h.sin();
        q
    };
    let mul = |a: [f64; 4], b: [f64; 4]| {
        [
            a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
            a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
            a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
            a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
        ]
    };
    mul(mul(axis(1), axis(0)), axis(2))
}

impl VariationSite {
    fn new(catalog: &InstalledCatalog, source: &str, e: &Value, chain: &Chain, components: &Arc<[Value]>, m: &Value) -> Self {
        let entries = m["variations"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
        // Weight as the original loader reads it: absent = 0, number -> f32; a
        // non-number makes the weight NaN so the selection refuses the list.
        let weights = entries
            .iter()
            .map(|v| match v.get("weight") {
                None => 0.0,
                Some(n) => n.as_f64().map(|w| w as f32).unwrap_or(f32::NAN),
            })
            .collect();
        let candidates = entries
            .iter()
            .map(|v| {
                let f = v["filename"].as_str().unwrap_or("").to_ascii_lowercase();
                let path = catalog.model_file(&f);
                let path = catalog.contains(&path).then_some(path);
                (v.clone(), path.map(Arc::from))
            })
            .collect();
        Self {
            source: source.into(),
            entity: e["name"].clone(),
            id: e["id"].clone(),
            chain: chain.clone(),
            components: components.clone(),
            component: m.clone(),
            weights,
            candidates,
            transform_site: None,
        }
    }
}
/// Expansion cache shareable between readers and threads (928): one expansion per
/// definition name for every piece of a producer (the same result a single reader
/// reused across pieces gives; definitions are immutable original data). 928b: the
/// expansion is typed; its rows, chains and components are shared by `Arc` with every
/// piece that places the definition.
#[derive(Clone, Default)]
pub struct ExpansionCache(Arc<Mutex<Expansions>>);

/// The expansions with the world that last used each one.
#[derive(Default)]
struct Expansions {
    world: u32,
    map: HashMap<String, (Arc<Expanded>, u32)>,
}

impl Expansions {
    /// Starts the next world; returns the expansions that neither the world before it nor a later one used.
    fn next_world(&mut self) -> Vec<Arc<Expanded>> {
        let last = self.world;
        self.world += 1;
        self.map.extract_if(|_, (_, used)| *used < last).map(|(_, (x, _))| x).collect()
    }
}

impl ExpansionCache {
    /// The one cache of the process for the original data under `root` (definitions are immutable
    /// original data and the installed catalogue of a root does not change while the process runs). A second world
    /// of the process, or the world after the character select scene, finds the definitions the first one expanded
    /// instead of reading, parsing and expanding the same files again. Each call starts a world: definitions the
    /// previous one did not use are dropped, so a session across the acts does not collect every definition.
    pub fn of_root(root: &std::path::Path) -> Self {
        static ROOTS: Mutex<Vec<(std::path::PathBuf, ExpansionCache)>> = Mutex::new(Vec::new());
        let mut roots = ROOTS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, cache)) = roots.iter().find(|(r, _)| r == root) {
            let old = cache.lock().next_world();
            if !old.is_empty() {
                let _ = std::thread::Builder::new().name("expansions-free".into()).spawn(move || drop(old));
            }
            return cache.clone();
        }
        let cache = Self::default();
        roots.push((root.to_path_buf(), cache.clone()));
        cache
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Expansions> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn get(&self, name: &str) -> Option<Arc<Expanded>> {
        let mut g = self.lock();
        let world = g.world;
        g.map.get_mut(name).map(|(x, used)| {
            *used = world;
            x.clone()
        })
    }
    fn insert(&self, name: String, x: Arc<Expanded>) -> Arc<Expanded> {
        let mut g = self.lock();
        let world = g.world;
        g.map.entry(name).or_insert((x, world)).0.clone()
    }
    /// Definitions expanded so far.
    pub fn len(&self) -> usize {
        self.lock().map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Approximate heap bytes of the cached expansions (rows, chains, components,
    /// biomes, issues; each shared allocation counted once).
    pub fn heap_bytes(&self) -> usize {
        let g = self.lock();
        let mut seen: HashSet<usize> = HashSet::new();
        let mut n = 0;
        for (x, _) in g.map.values() {
            n += value_bytes(&x.biome) + x.issues.iter().map(value_bytes).sum::<usize>();
            n += x.rows.iter().map(|r| r.heap_bytes()).sum::<usize>() + x.ents.iter().map(|e| e.heap_bytes()).sum::<usize>();
            n += (x.rows.len() + x.ents.len()) * std::mem::size_of::<usize>() + x.row_class.len() * 4;
            let rows = x.rows.iter().map(|r| (&r.chain, &r.components));
            for (chain, comps) in rows.chain(x.ents.iter().map(|e| (&e.chain, &e.components))) {
                if seen.insert(chain.as_ptr() as usize) {
                    n += chain.len() * std::mem::size_of::<Link>();
                    for l in chain.iter() {
                        if seen.insert(Arc::as_ptr(l) as usize) {
                            n += value_bytes(l);
                        }
                    }
                }
                if seen.insert(comps.as_ptr() as usize) {
                    n += comps.len() * std::mem::size_of::<Value>() + comps.iter().map(value_bytes).sum::<usize>();
                }
            }
        }
        n
    }
}

/// Typed expansion of one top-level definition (chain `[]`).
struct Expanded {
    rows: Vec<Arc<ModelRow>>,
    /// Alias class of each row: index of the first row with the same
    /// `(resolvedModel, transformChain)` (the JSON key the alias suppression compares).
    row_class: Vec<u32>,
    ents: Vec<Arc<EntityRow>>,
    biome: Arc<Value>,
    issues: Arc<[Value]>,
    sources: Vec<(Arc<str>, Arc<str>)>,
    variations: Vec<VariationSite>,
    transform_sites: Vec<TransformSite>,
}
impl<'a> DefinitionReader<'a> {
    pub fn new(source: &'a mut dyn AssetSource) -> Self {
        Self::with_cache(source, ExpansionCache::default())
    }
    /// A reader sharing `expanded` with other readers (928).
    pub fn with_cache(source: &'a mut dyn AssetSource, expanded: ExpansionCache) -> Self {
        Self { source, cache: HashMap::new(), expanded, variation: None }
    }
    /// Select `ModelVariationDefinitionComponent`s with `source` (see
    /// [`VariationDrawSource`]: no native draw source is known).
    pub fn set_variation_draw_source(&mut self, source: Box<dyn VariationDrawSource + 'a>) {
        self.variation = Some(source);
    }
    fn read(&mut self, name: &str) -> Result<(Arc<ParsedDefinition>, Arc<str>)> {
        if let Some(v) = self.cache.get(name) {
            return Ok(v.clone());
        }
        let a = self.source.read(name).map_err(|e| AssemblyError(format!("{name}: {e}")))?;
        let v: Value = serde_json::from_slice(a.bytes()).map_err(|e| AssemblyError(format!("{name}: {e}")))?;
        if name.starts_with("data/hd/env/preset/") {
            super::floors::note_preset_meta(name, &v);
        }
        // deps 1209 lh-srcid (user decision 2026-12-09: no hashing on load): the source identity, the
        // game-storage CKey (`ckey:<hex>`), instead of a SHA-256 of every definition per join; loose files keep
        // the SHA-256 hex. It feeds `AssembledPiece::sources` (and so the stage cache key through `to_json`).
        let r = (Arc::new(ParsedDefinition::new(v)), Arc::from(a.identity_hex()));
        self.cache.insert(name.to_string(), r.clone());
        Ok(r)
    }
}

pub struct AssemblyInputs<'a> {
    pub catalog: &'a InstalledCatalog,
    pub presets: &'a PresetFiles,
}

/// One expansion in progress.
struct Ctx<'r, 'a> {
    reader: &'r mut DefinitionReader<'a>,
    catalog: &'r InstalledCatalog,
    issues: Vec<Value>,
    /// (path, source identity) of every definition read, in read order.
    touched: Vec<(Arc<str>, Arc<str>)>,
    rows: Vec<Arc<ModelRow>>,
    ents: Vec<Arc<EntityRow>>,
    variations: Vec<VariationSite>,
    transform_sites: Vec<TransformSite>,
}

fn component<'v>(c: &'v [Value], ty: &str) -> Option<&'v Value> {
    c.iter().find(|a| a["type"] == ty)
}

impl Ctx<'_, '_> {
    fn read(&mut self, name: &str) -> Result<Arc<ParsedDefinition>> {
        let name = name.to_ascii_lowercase();
        let (v, sha) = self.reader.read(&name)?;
        self.touched.push((name.into(), sha));
        Ok(v)
    }
    /// Python `expand(name, chain, stack)`: appends the model rows and entity rows in
    /// the original order; returns the definition.
    fn expand(&mut self, name: &str, chain: &[Link], stack: &[String]) -> Result<Arc<ParsedDefinition>> {
        if stack.iter().any(|s| s == name) {
            return err("Prefab cycle");
        }
        let d = self.read(name)?;
        let source: Arc<str> = name.into();
        for (e, c) in &d.entities {
            let tr = component(c, "TransformDefinitionComponent").cloned().unwrap_or(Value::Null);
            let inherit = truthy(&tr) && truthy(&tr["inheritOnlyPosition"]);
            let link: Link = Arc::new(json!({"source": name, "entity": e["name"], "id": e["id"], "transform": tr}));
            let ch: Chain = chain.iter().cloned().chain([link]).collect();
            self.ents.push(Arc::new(EntityRow::new(e["name"].clone(), e["id"].clone(), source.clone(), ch.clone(), c.clone())));
            if inherit {
                let cj: Vec<Value> = ch.iter().map(|l| (**l).clone()).collect();
                self.issues.push(json!({"reason": "inheritOnlyPosition semantics unresolved", "chain": cj}));
            }
            // No TransformDefinitionComponent: a TransformVariation places the entity.
            let tv_site = match component(c, "TransformVariationDefinitionComponent") {
                Some(tv) if !truthy(&tr) => {
                    let has_mv = component(c, "ModelVariationDefinitionComponent").is_some();
                    let mut resolved = vec!["position"];
                    if tv["minScale"] == tv["maxScale"] {
                        resolved.push("scale");
                    }
                    let mut unresolved = vec!["rotation"];
                    if has_mv {
                        unresolved.push("model");
                    }
                    self.issues.push(json!({"reason": TRANSFORM_VARIATION_UNRESOLVED, "source": name, "entity": e["name"],
                        "id": e["id"], "component": tv, "resolved": resolved, "unresolved": unresolved}));
                    self.transform_sites.push(TransformSite {
                        source: source.clone(),
                        entity: e["name"].clone(),
                        id: e["id"].clone(),
                        chain: ch.clone(),
                        component: tv.clone(),
                        rows: Vec::new(),
                    });
                    Some(self.transform_sites.len() - 1)
                }
                _ => None,
            };
            for m in c.iter() {
                match m["type"].as_str() {
                    Some("ModelDefinitionComponent") => {
                        let f = m["filename"].as_str().unwrap_or("").to_ascii_lowercase();
                        if f.is_empty() {
                            // UNRESOLVED: how the game treats a model component without a file.
                            self.issues.push(json!({"reason": "component names no model (treatment unresolved)", "source": name, "entity": e["name"], "component": m["name"]}));
                            continue;
                        }
                        let n = self.catalog.model_file(&f);
                        if !self.catalog.contains(&n) {
                            self.issues.push(json!({"reason": "model absent from installed catalogue", "path": n, "source": name, "entity": e["name"], "component": m["name"]}));
                            continue;
                        }
                        let row = Arc::new(ModelRow::new(n.into(), m.clone(), ch.clone(), c.clone()));
                        match tv_site {
                            Some(t) => self.transform_sites[t].rows.push(row),
                            None => self.rows.push(row),
                        }
                    }
                    Some("PrefabPlacementDefinitionComponent") => {
                        let child = m["prefab"].as_str().unwrap_or("").to_ascii_lowercase();
                        let mut st = stack.to_vec();
                        st.push(name.to_string());
                        self.expand(&child, &ch, &st)?;
                    }
                    Some("ModelVariationDefinitionComponent") => {
                        let mut site = VariationSite::new(self.catalog, name, e, &ch, c, m);
                        site.transform_site = tv_site;
                        self.variations.push(site);
                        self.issues.push(json!({"reason": VARIATION_UNRESOLVED,
                            "source": name, "entity": e["name"], "id": e["id"], "component": m,
                            "evidence": "land13/model-variation-audit.json"}));
                    }
                    _ => {}
                }
            }
        }
        Ok(d)
    }
}

/// Expand top-level definition `name` (typed, shareable).
fn expand_definition(reader: &mut DefinitionReader, catalog: &InstalledCatalog, name: &str) -> Result<Expanded> {
    let mut cx = Ctx {
        reader,
        catalog,
        issues: Vec::new(),
        touched: Vec::new(),
        rows: Vec::new(),
        ents: Vec::new(),
        variations: Vec::new(),
        transform_sites: Vec::new(),
    };
    let definition = cx.expand(name, &[], &[])?;
    let d = &definition.metadata;
    let biome = json!({"source": name, "biomeFilename": d["biomeFilename"],
        "perTileBiomeOverrides": if d.get("perTileBiomeOverrides").is_some() { d["perTileBiomeOverrides"].clone() } else { json!([]) },
        "specialTiles": if d.get("specialTiles").is_some() { d["specialTiles"].clone() } else { json!({}) }});
    let mut classes: HashMap<String, u32> = HashMap::new();
    let row_class = cx
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let key = serde_json::to_string(&(&*r.resolved_model, super::assembled::ChainRef(&r.chain))).unwrap_or_default();
            *classes.entry(key).or_insert(i as u32)
        })
        .collect();
    Ok(Expanded { rows: cx.rows, row_class, ents: cx.ents, biome: Arc::new(biome), issues: cx.issues.into(), sources: cx.touched, variations: cx.variations, transform_sites: cx.transform_sites })
}

/// Python truthiness for JSON values used by the original script.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Port of `assemble(layout, origin)` as the legacy JSON manifest
/// ([`AssembledPiece::to_json`] of [`assemble_typed`]); equality tests and tools.
pub fn assemble(layout: &Value, origin: [i64; 2], inputs: &AssemblyInputs, reader: &mut DefinitionReader) -> Result<Value> {
    Ok(assemble_typed(layout, origin, inputs, reader)?.to_json())
}

/// Port of `assemble(layout, origin)`. `layout` is the generator JSON (one
/// piece or a joined fixture); `origin` is the origin tile (from_window_sources: [1024,1024]).
/// Rows are shared with the reader's expansion cache; nothing is deep-copied per
/// placement. Alias suppression compares (placement, resolvedModel, transformChain)
/// exactly as the JSON key did: rows of different top-level definitions never share
/// a chain (its first link names the definition), so the key is (interned placement,
/// definition, row alias class).
pub fn assemble_typed(layout: &Value, origin: [i64; 2], inputs: &AssemblyInputs, reader: &mut DefinitionReader) -> Result<AssembledPiece> {
    assemble_cells(layout, None, origin, inputs, reader, None)
}

/// [`assemble_typed`] for the content of one layout cell (coldplains, memory B4):
/// the presets whose origin tile lies in `cell` (a preset of several DRLG rooms comes whole,
/// with its anchor cell), the cluster substitutions whose room lies in `cell` and the
/// generated room's ground record of `cell`. `cell` is in layout cells (tile / 8, the
/// coordinates of `interiorRooms` x/y). Variation draws are keyed by placement and entity,
/// so the result does not depend on the other cells; the placements and entities of every
/// cell together equal the whole-layout result in its order (CPU test `resident_ring`). Shared
/// definition issues are reported once per call. `layout_sha256` is [`python_sha256`] of
/// `layout`, computed once by the caller (hashing a five-level layout costs about 3.5 ms, more
/// than the assembly of a typical room).
pub fn assemble_room(
    layout: &Value,
    layout_sha256: &str,
    origin: [i64; 2],
    inputs: &AssemblyInputs,
    reader: &mut DefinitionReader,
    cell: [i64; 2],
) -> Result<AssembledPiece> {
    assemble_cells(layout, Some(layout_sha256), origin, inputs, reader, Some(cell))
}

/// The layout cell of a preset entry (`tiles[]`): its origin tile / 8.
pub fn preset_cell(t: &Value) -> Option<[i64; 2]> {
    super::layout::layout_tile_origin(t).map(|o| [o[0].div_euclid(8), o[1].div_euclid(8)])
}

/// loadperf Report 74: also include cluster substitution definitions in parallel pre-expansion
/// (`D2R_PREEXPAND_CLUSTERS=0`: presets only, clusters expanded serially inside `assemble_typed`).
pub const PREEXPAND_CLUSTERS_ENV: &str = "D2R_PREEXPAND_CLUSTERS";
fn preexpand_clusters_on() -> bool {
    #[cfg(test)]
    {
        PREEXPAND_CLUSTERS_TEST.with(|c| c.get())
    }
    #[cfg(not(test))]
    {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var(PREEXPAND_CLUSTERS_ENV).map_or(true, |v| v.trim() != "0"))
    }
}
#[cfg(test)]
thread_local! {
    static PREEXPAND_CLUSTERS_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// loadperf build 11 + Report 74: the top-level preset (and cluster substitution) definitions
/// of `layout` that `cache` does not hold yet, in layout order, each once.
pub fn tile_definitions(layout: &Value, inputs: &AssemblyInputs, cache: &ExpansionCache) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for t in layout["tiles"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let (Some(def), Some(fi)) = (t["def"].as_i64(), t["fileIndex"].as_i64()) else { continue };
        let Some(name) = inputs.presets.hd_preset(def, fi).filter(|n| inputs.catalog.contains(n)) else { continue };
        let name = name.to_ascii_lowercase();
        if cache.get(&name).is_none() && seen.insert(name.clone()) {
            out.push(name);
        }
    }
    if preexpand_clusters_on() {
        for sub in layout["substitutions"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            let Some(src) = sub["source"].as_str() else { continue };
            let Some(group) = sub["group"].as_i64() else { continue };
            let Some(cluster) = cluster_path(src, group).filter(|c| inputs.catalog.contains(c)) else { continue };
            if cache.get(&cluster).is_none() && seen.insert(cluster.clone()) {
                out.push(cluster);
            }
        }
    }
    out
}

/// loadperf build 11: expands definition `name` (lower case) into `cache` unless it is there, and lets `draws`
/// load the variation tables of its sites. An expansion and a table are functions of immutable original data, so the
/// piece assembly finds the same results it would have built itself. A failed expansion is not kept; the assembly
/// fails on it as before.
pub fn expand_into(name: &str, catalog: &InstalledCatalog, source: &mut dyn AssetSource, cache: &ExpansionCache, draws: Option<&mut (dyn VariationDrawSource + '_)>) {
    let x = match cache.get(name) {
        Some(x) => x,
        None => {
            let mut reader = DefinitionReader::with_cache(source, cache.clone());
            match expand_definition(&mut reader, catalog, name) {
                Ok(x) => cache.insert(name.to_string(), Arc::new(x)),
                Err(_) => return,
            }
        }
    };
    let Some(draws) = draws else { return };
    let mut seen: HashSet<(&str, usize)> = HashSet::new();
    let sites = x.variations.iter().map(|v| (&*v.source, v.chain.len())).chain(x.transform_sites.iter().map(|t| (&*t.source, t.chain.len())));
    for (file, chain) in sites {
        if seen.insert((file, chain)) {
            draws.warm(file, chain);
        }
    }
}

/// The layout cell of a substitution: its absolute room tile minus `origin`, / 8.
pub fn substitution_cell(sub: &Value, origin: [i64; 2]) -> Option<[i64; 2]> {
    let r = |i: usize| sub["room"].get(i).and_then(Value::as_i64);
    Some([(r(0)? - origin[0]).div_euclid(8), (r(1)? - origin[1]).div_euclid(8)])
}

/// loadperf Report 79: `D2R_ASSEMBLE_FAST=0` restores the per-placement 3-tuple
/// `HashSet<(u32, u32, u32)>` instead of the equivalent `(pid, def)` + `row_class[i] == i` filter.
pub const ASSEMBLE_FAST_ENV: &str = "D2R_ASSEMBLE_FAST";
pub fn assemble_fast_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
fn assemble_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| assemble_fast_for(std::env::var(ASSEMBLE_FAST_ENV).ok().as_deref()))
}

fn assemble_cells(
    layout: &Value,
    layout_sha256: Option<&str>,
    origin: [i64; 2],
    inputs: &AssemblyInputs,
    reader: &mut DefinitionReader,
    only: Option<[i64; 2]>,
) -> Result<AssembledPiece> {
    let mut piece = AssembledPiece { origin_tile: origin, ..AssembledPiece::default() };
    let mut definitions: HashMap<String, (u32, Arc<Expanded>)> = HashMap::new();
    let mut provenances: HashMap<String, u32> = HashMap::new();
    let fast = assemble_fast_on();
    let mut seen: HashSet<(u32, u32, u32)> = HashSet::new();
    let mut seen_pair: HashSet<(u32, u32)> = HashSet::new();
    let mut add = |piece: &mut AssembledPiece, reader: &mut DefinitionReader, name: &str, offset: [i64; 3], prov: Value| -> Result<usize> {
        let name = name.to_ascii_lowercase();
        if !definitions.contains_key(&name) {
            let x = match reader.expanded.get(&name) {
                Some(x) => x,
                None => {
                    let x = Arc::new(expand_definition(reader, inputs.catalog, &name)?);
                    reader.expanded.insert(name.clone(), x)
                }
            };
            if reader.variation.is_some() && !(x.variations.is_empty() && x.transform_sites.is_empty()) {
                // Variation visits are reported per placement (selected or declined).
                let own: Vec<Value> = x
                    .issues
                    .iter()
                    .filter(|i| i["reason"] != VARIATION_UNRESOLVED && i["reason"] != TRANSFORM_VARIATION_UNRESOLVED)
                    .cloned()
                    .collect();
                if !own.is_empty() {
                    piece.issues.push(Issues::Shared(own.into()));
                }
            } else if !x.issues.is_empty() {
                piece.issues.push(Issues::Shared(x.issues.clone()));
            }
            for (k, v) in &x.sources {
                piece.sources.insert(k.clone(), v.clone());
            }
            // Definition indices also address the per-definition biome metadata.
            let id = piece.biomes.len() as u32;
            piece.biomes.push(x.biome.clone());
            definitions.insert(name.clone(), (id, x));
        }
        let (def, x) = &definitions[&name];
        let key = serde_json::to_string(&prov).unwrap_or_default();
        let n = provenances.len() as u32;
        let pid = *provenances.entry(key).or_insert(n);
        let prov = Arc::new(Provenance::new(prov));
        let off3 = offset;
        let offset = Offset::Int(offset);
        if fast {
            if seen_pair.insert((pid, *def)) {
                piece.placements.reserve(x.rows.len());
                for (idx, (r, &class)) in x.rows.iter().zip(&x.row_class).enumerate() {
                    if class as usize == idx {
                        piece.placements.push(Placement { row: r.clone(), offset: offset.clone(), placement: prov.clone() });
                    }
                }
            }
        } else {
            piece.placements.reserve(x.rows.len());
            for (r, class) in x.rows.iter().zip(&x.row_class) {
                if seen.insert((pid, *def, *class)) {
                    piece.placements.push(Placement { row: r.clone(), offset: offset.clone(), placement: prov.clone() });
                }
            }
        }
        piece.entities.reserve(x.ents.len());
        piece.entities.extend(x.ents.iter().map(|r| Entity { row: r.clone(), offset: offset.clone(), placement: prov.clone() }));
        if let Some(draws) = reader.variation.as_deref_mut() {
            let label: String = draws.label().into();
            draws.begin(&name, &prov.value);
            // Model rows of TransformVariation entities, placed after their rotation.
            let mut held: Vec<Vec<Arc<ModelRow>>> = x.transform_sites.iter().map(|t| t.rows.clone()).collect();
            for site in &x.variations {
                let visit = VariationVisit {
                    placement: &prov.value,
                    offset: off3,
                    definition: &name,
                    source: &site.source,
                    entity: &site.entity,
                    id: &site.id,
                    chain: &site.chain,
                    component: &site.component,
                    weights: &site.weights,
                };
                let at = || json!({"placement": prov.value, "source": &*site.source, "entity": site.entity, "id": site.id, "drawSource": label});
                let Some(word) = draws.draw(&visit) else {
                    let mut i = at();
                    i["reason"] = json!(VARIATION_UNRESOLVED);
                    i["component"] = site.component.clone();
                    piece.issues.push(Issues::Own(i));
                    continue;
                };
                let selected = match site.weights.iter().any(|w| w.is_nan()) {
                    true => None,
                    false => super::window_packets::model_variation::select_weighted(&site.weights, word),
                };
                let Some(k) = selected else {
                    let mut i = at();
                    i["reason"] = json!("model variation candidates refused (empty list or a non-numeric weight)");
                    i["weights"] = json!(site.weights);
                    piece.issues.push(Issues::Own(i));
                    continue;
                };
                let (entry, path) = &site.candidates[k];
                let Some(path) = path else {
                    let mut i = at();
                    i["reason"] = json!("model absent from installed catalogue");
                    i["path"] = entry["filename"].clone();
                    i["variationCandidate"] = json!(k);
                    piece.issues.push(Issues::Own(i));
                    continue;
                };
                let mut model = entry.clone();
                model["variationSelection"] =
                    json!({"drawSource": label, "word": word, "candidate": k, "candidates": site.weights.len()});
                let row = Arc::new(ModelRow::new(path.clone(), model, site.chain.clone(), site.components.clone()));
                match site.transform_site {
                    Some(t) => held[t].push(row),
                    None => piece.placements.push(Placement { row, offset: offset.clone(), placement: prov.clone() }),
                }
            }
            for (t, rows) in x.transform_sites.iter().zip(held) {
                let visit = TransformVariationVisit {
                    placement: &prov.value,
                    offset: off3,
                    definition: &name,
                    source: &t.source,
                    entity: &t.entity,
                    id: &t.id,
                    chain: &t.chain,
                    component: &t.component,
                    min_rotation: vec3(&t.component["minRotation"]),
                    max_rotation: vec3(&t.component["maxRotation"]),
                    rotation_increment: vec3(&t.component["rotationIncrement"]),
                };
                let rot = draws.rotation(&visit);
                let drawn_scale = draws.scale(&visit);
                if rows.is_empty() {
                    continue; // the model pick was declined or refused (reported above)
                }
                let at = |reason: &str| {
                    json!({"reason": reason, "placement": prov.value, "source": &*t.source, "entity": t.entity, "id": t.id,
                        "drawSource": label, "component": t.component})
                };
                let Some(rot) = rot else {
                    let mut i = at(TRANSFORM_VARIATION_UNRESOLVED);
                    i["resolved"] = json!(["position", "scale", "model"]);
                    i["unresolved"] = json!(["rotation"]);
                    piece.issues.push(Issues::Own(i));
                    continue;
                };
                let tr = match transform_variation_transform(&t.component, rot, drawn_scale) {
                    Ok(tr) => tr,
                    Err(why) => {
                        let mut i = at(why);
                        i["rotationDeg"] = json!(rot);
                        piece.issues.push(Issues::Own(i));
                        continue;
                    }
                };
                let mut link = (**t.chain.last().expect("entity link")).clone();
                link["transform"] = tr;
                link["transformVariation"] = json!({"drawSource": label, "rotationDeg": rot,
                    "orientation": "q = qy * qx * qz (Hamilton), degrees; STATIC"});
                if let Some(s) = drawn_scale.filter(|_| t.component["minScale"] != t.component["maxScale"]) {
                    link["transformVariation"]["scale"] = json!(s);
                }
                let chain: Chain = t.chain[..t.chain.len() - 1].iter().cloned().chain([Arc::new(link)]).collect();
                for r in rows {
                    let row = Arc::new(ModelRow::new(r.resolved_model.clone(), r.model.clone(), chain.clone(), r.components.clone()));
                    piece.placements.push(Placement { row, offset: offset.clone(), placement: prov.clone() });
                }
            }
        }
        Ok(*def as usize)
    };
    let int = |v: &Value| v.as_i64().ok_or_else(|| AssemblyError("layout integer".into()));
    for t in layout["tiles"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let (def, fi, x, y) = (int(&t["def"])?, int(&t["fileIndex"])?, int(&t["x"])?, int(&t["y"])?);
        let o = super::layout::layout_tile_origin(t).ok_or_else(|| AssemblyError("layout tile origin".into()))?;
        if only.is_some_and(|c| c != [o[0].div_euclid(8), o[1].div_euclid(8)]) {
            continue;
        }
        let name = match inputs.presets.hd_preset(def, fi) {
            Some(n) if inputs.catalog.contains(&n) => n,
            _ => {
                piece.missing_presets.push(t.clone());
                continue;
            }
        };
        let mut prov = json!({"kind": "preset", "cell": [x, y], "def": def, "fileIndex": fi});
        if t.get("originTiles").is_some() {
            prov["originTiles"] = json!(o);
        }
        // A preset of several DRLG rooms carries its size; the window scene
        // owns each model by the room that holds it, not by the instance origin.
        if let Some(s) = t.get("sizeTiles") {
            prov["sizeTiles"] = s.clone();
        }
        let parent = add(&mut piece, reader, &name, [10 * o[0], 0, 10 * o[1]], prov)?;
        // DT1 special tiles. A preset floor cell
        // whose picked DT1 tile is listed in the HD preset's `specialTiles` draws that entry's
        // `presetFilename` (SOURCE: the installed HD preset JSON). The pick is the generator's
        // (`specialTilePicks` of the preset entry, preset-local tile); without one nothing is placed
        // and the tile stays as before. HYPOTHESIS: the special preset's origin is the tile origin.
        for pk in t.get("specialTilePicks").and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]) {
            let lt = [int(&pk["tile"][0])?, int(&pk["tile"][1])?];
            let (dt1, index) = (pk["dt1"].as_str().unwrap_or(""), int(&pk["index"])?);
            match special_tile_preset(&piece.biomes[parent], dt1, index) {
                Some(sp) if inputs.catalog.contains(&sp) => {
                    let sprov = json!({"kind": "specialTile", "cell": [x, y], "def": def, "fileIndex": fi, "tile": lt, "dt1": dt1, "index": index});
                    add(&mut piece, reader, &sp, [10 * (o[0] + lt[0]), 0, 10 * (o[1] + lt[1])], sprov)?;
                }
                found => piece.issues.push(Issues::Own(json!({"reason": "special tile preset absent", "preset": name, "pick": pk, "path": found}))),
            }
        }
    }
    for sub in layout["substitutions"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        if let Some(c) = only {
            if substitution_cell(sub, origin).ok_or_else(|| AssemblyError("substitution room".into()))? != c {
                continue;
            }
        }
        let src = sub["source"].as_str().unwrap_or("");
        let Some(cluster) = cluster_path(src, int(&sub["group"])?) else {
            piece.issues.push(Issues::Own(json!({"reason": "unknown source cluster path mapping", "substitution": sub})));
            continue;
        };
        // A cluster group the install does not ship (Trees.ds1 declares
        // 14 groups, D2R ships trees_0..12) is an issue, not a fatal error.
        if !inputs.catalog.contains(&cluster) {
            piece.issues.push(Issues::Own(json!({"reason": "cluster file absent from the installed catalogue", "path": cluster, "substitution": sub})));
            continue;
        }
        let off = [
            10 * (int(&sub["room"][0])? + int(&sub["tile"][0])? - origin[0]),
            0,
            10 * (int(&sub["room"][1])? + int(&sub["tile"][1])? - origin[1]),
        ];
        let mut prov = Map::new();
        prov.insert("kind".into(), json!("cluster"));
        for (k, v) in sub.as_object().into_iter().flatten() {
            prov.insert(k.clone(), v.clone());
        }
        add(&mut piece, reader, &cluster, off, Value::Object(prov))?;
    }
    piece.room_ground = layout["interiorRooms"].as_array().map(|a| a.as_slice()).unwrap_or(&[]).iter().filter(|r| {
        only.is_none_or(|c| c == [r["x"].as_i64().unwrap_or(0), r["y"].as_i64().unwrap_or(0)])
    }).map(|r| {
        let (x, y) = (r["x"].as_i64().unwrap_or(0), r["y"].as_i64().unwrap_or(0));
        let o = super::layout::cell_tile_origin([x, y]);
        json!({"cell": [x, y], "model": "data/hd/env/model/global/terrain/outdoor_lod0.model",
            "offsetWorld": [10 * o[0], 0, 10 * o[1]], "scale": [80, 1, 80],
            "heightStatus": "zero-height host fixture; native room height producer unresolved",
            "floor": r["floor"], "wall": r["wall"], "tileType": r["tileType"]})
    }).collect();
    piece.definitions = definitions.len();
    piece.layout_seed = layout["seed"].clone();
    let extent = super::layout::cell_tile_origin([int(&layout["gridWidth"])?, int(&layout["gridHeight"])?]);
    piece.extent_world = [10 * extent[0], 10 * extent[1]];
    piece.source_layout_sha256 = match layout_sha256 {
        Some(h) => h.to_string(),
        None => python_sha256(layout),
    };
    piece.units = layout["units"].clone();
    Ok(piece)
}

/// Translate one piece layout to its joined position (port of
/// `LandWorld.joined_fixture` for a single piece at relative index `i`):
/// cells/tiles/rooms x += 8i, substitution/unit room x += 64i, path x += 64i.
pub fn join_piece(layout: &Value, i: i64) -> Value {
    let mut a = layout.clone();
    for name in ["tiles", "cells", "interiorRooms"] {
        for x in a[name].as_array_mut().into_iter().flatten() {
            x["x"] = json!(x["x"].as_i64().unwrap_or(0) + i * 8);
            // A tile origin (maze instances) moves by the same 8 cells.
            if let Some(o) = x.get_mut("originTiles") {
                o[0] = json!(o[0].as_i64().unwrap_or(0) + i * 64);
            }
        }
    }
    for name in ["substitutions", "units"] {
        for x in a[name].as_array_mut().into_iter().flatten() {
            x["room"][0] = json!(x["room"][0].as_i64().unwrap_or(0) + i * 64);
        }
    }
    for path in a["pathStarts"].as_array_mut().into_iter().flatten() {
        for p in path.as_array_mut().into_iter().flatten() {
            p[0] = json!(p[0].as_i64().unwrap_or(0) + i * 64);
        }
    }
    a
}

/// Python `json.dumps(sort_keys=True)` sha256 (shared with the layout port).
pub use super::layout::python_json_sha256 as python_sha256;

/// ModelVariation draw-source seam. Authored fixtures exercise the seam;
/// the original selection arithmetic is checked against 273 selector controls.
#[cfg(test)]
mod variation_tests {
    use super::super::window_packets::model_variation::select_weighted;
    use super::*;
    use d2r_assets::source::AssetBytes;

    struct Mem(HashMap<String, Vec<u8>>);
    impl AssetSource for Mem {
        fn read(&mut self, name: &str) -> d2r_assets::Result<AssetBytes> {
            self.0.get(name).map(|b| AssetBytes::new(name, b.clone())).ok_or_else(|| d2r_assets::Error(format!("{name}: not found")))
        }
    }

    const PRESET: &str = "data/hd/env/preset/test/var.json";

    fn entry(f: &str, w: f64) -> Value {
        json!({"type": "ModelVariationEntry", "name": f, "weight": w, "filename": f, "visibleLayers": 1, "lightMask": 19,
            "shadowMask": 3, "ghostShadows": false, "floorModel": false, "terrainBlendEnableYUpBlend": false, "terrainBlendMode": 1})
    }

    /// Authored definition: one model entity and one variation entity whose candidates repeat
    /// `a.model` (indices 0 and 2) and name one model absent from the catalogue (index 3).
    fn fixture() -> (Mem, InstalledCatalog, PresetFiles, Value) {
        let def = json!({"entities": [
            {"name": "post", "id": 1, "components": [
                {"type": "TransformDefinitionComponent"},
                {"type": "ModelDefinitionComponent", "filename": "data/test/post.model"}]},
            {"name": "wall", "id": 2, "components": [
                {"type": "TransformDefinitionComponent"},
                {"type": "ModelVariationDefinitionComponent", "name": "wall_var", "variations": [
                    entry("data/test/a.model", 1.0), entry("data/test/b.model", 0.5),
                    entry("data/test/a.model", 1.0), entry("data/test/missing.model", 0.5)]}]}]});
        let mem = Mem(HashMap::from([(PRESET.to_string(), serde_json::to_vec(&def).unwrap())]));
        let catalog = InstalledCatalog::from_paths(
            [PRESET, "data/test/post.model", "data/test/a.model", "data/test/b.model"].map(String::from),
        );
        let presets = PresetFiles::from_lvlprest_txt("Name\tDef\tFile1\tFile2\tFile3\tFile4\tFile5\tFile6\nT\t1\ttest\\var.ds1\t\t\t\t\t\n").unwrap();
        let layout = json!({"seed": 7, "gridWidth": 2, "gridHeight": 1, "tiles": [
            {"def": 1, "fileIndex": 0, "x": 0, "y": 0}, {"def": 1, "fileIndex": 0, "x": 1, "y": 0}]});
        (mem, catalog, presets, layout)
    }

    /// Authored test words, in visit order (not a draw-source policy).
    struct Words(Vec<Option<u32>>);
    impl VariationDrawSource for Words {
        fn label(&self) -> &str {
            "test words (AUTHORED fixture)"
        }
        fn draw(&mut self, v: &VariationVisit<'_>) -> Option<u32> {
            assert_eq!(v.weights, &[1.0, 0.5, 1.0, 0.5]);
            assert_eq!(v.definition, PRESET);
            assert_eq!(v.entity, "wall");
            self.0.remove(0)
        }
    }

    fn run(words: Option<Vec<Option<u32>>>) -> AssembledPiece {
        let (mut mem, catalog, presets, layout) = fixture();
        let mut reader = DefinitionReader::new(&mut mem);
        if let Some(w) = words {
            reader.set_variation_draw_source(Box::new(Words(w)));
        }
        assemble_typed(&layout, [1024, 1024], &AssemblyInputs { catalog: &catalog, presets: &presets }, &mut reader).unwrap()
    }

    #[test]
    fn nested_prefab_shares_components_but_keeps_path_order_and_terrain_last() {
        let (mut mem, catalog, _, _) = fixture();
        let child = "data/hd/env/test/child.json";
        let parent = "data/hd/env/test/parent.json";
        let make = |name: &str| json!({"name": name, "components": [
            {"type": "PrefabPlacementDefinitionComponent", "prefab": child}]});
        let components = json!([{"type": "ModelDefinitionComponent", "filename": "data/test/post.model"}]);
        let def = json!({"entities": [make("left"), make("right")],
            "terrain": {"name": "ground", "components": []},
            "specialTiles": {"custom": 9}, "biomeFilename": "marsh"});
        mem.0.insert(parent.into(), serde_json::to_vec(&def).unwrap());
        mem.0.insert(child.into(), serde_json::to_vec(&json!({"entities": [
            {"name": "model", "components": components}]})).unwrap());
        let mut reader = DefinitionReader::new(&mut mem);
        let x = expand_definition(&mut reader, &catalog, parent).unwrap();
        assert_eq!(x.ents.iter().map(|r| r.entity.as_str().unwrap()).collect::<Vec<_>>(),
            ["left", "model", "right", "model", "ground"]);
        assert_eq!(x.rows.len(), 2);
        assert!(Arc::ptr_eq(&x.rows[0].components, &x.rows[1].components));
        assert_eq!(x.rows[0].components.as_ref(), components.as_array().unwrap().as_slice());
        assert_eq!(x.rows[0].chain[0]["entity"], "left");
        assert_eq!(x.rows[1].chain[0]["entity"], "right");
        assert_eq!(x.row_class, [0, 1]);
        assert_eq!(x.biome["biomeFilename"], "marsh");
        assert_eq!(x.biome["specialTiles"], def["specialTiles"]);
        assert_eq!(x.sources.iter().map(|(name, _)| &**name).collect::<Vec<_>>(), [parent, child, child]);
    }

    #[test]
    fn warm_special_tiles_use_their_parent_metadata_even_after_another_definition() {
        let (mut mem, _, presets, mut layout) = fixture();
        let tile = "data/hd/env/test/special.json";
        let catalog = InstalledCatalog::from_paths([PRESET, tile, "data/test/post.model"].map(String::from));
        let inputs = AssemblyInputs { catalog: &catalog, presets: &presets };
        let parent = json!({"specialTiles": {"data/test/special.dt1": [
            {"name": "tile_7", "presetFilename": tile}]}});
        let child = json!({"entities": [{"name": "post", "components": [
            {"type": "ModelDefinitionComponent", "filename": "data/test/post.model"}]}]});
        mem.0.insert(PRESET.into(), serde_json::to_vec(&parent).unwrap());
        mem.0.insert(tile.into(), serde_json::to_vec(&child).unwrap());
        for t in layout["tiles"].as_array_mut().unwrap() {
            t["specialTilePicks"] = json!([
                {"tile": [0,1], "dt1": "data/test/special.dt1", "index": 7},
                {"tile": [2,3], "dt1": "DATA/TEST/SPECIAL.DT1", "index": 7},
                {"tile": [2,4], "dt1": "data/test/special.dt1", "index": 8}
            ]);
        }
        let cache = ExpansionCache::default();
        let cold = assemble_typed(&layout, [1024, 1024], &inputs, &mut DefinitionReader::with_cache(&mut mem, cache.clone())).unwrap();
        assert_eq!(cold.placements.len(), 4);
        assert_eq!(cold.issues().filter(|v| v["reason"] == "special tile preset absent").count(), 2);
        mem.0.clear();
        let warm = assemble_typed(&layout, [1024, 1024], &inputs, &mut DefinitionReader::with_cache(&mut mem, cache)).unwrap();
        assert_eq!(cold.to_json(), warm.to_json());
    }

    fn reasons(a: &AssembledPiece) -> Vec<String> {
        a.issues().map(|i| i["reason"].as_str().unwrap_or("").to_owned()).collect()
    }

    #[test]
    fn default_keeps_component_omitted_with_issue() {
        let a = run(None);
        assert_eq!(a.placements.len(), 2, "post on both tiles, no wall");
        assert_eq!(reasons(&a), [VARIATION_UNRESOLVED]);
        assert!(a.placements.iter().all(|p| &*p.row.resolved_model == "data/test/post.model"));
    }

    #[test]
    fn draw_source_selects_source_order_candidates_with_duplicates() {
        // 0x600000: threshold 0.75 * 3 = 2.25 -> running sums 1, 1.5, 2.5: index 2 (the
        // repeated a.model). 0x7fffff: threshold just under 3 -> index 3, absent model.
        let a = run(Some(vec![Some(0x60_0000), Some(0x7f_ffff)]));
        let walls: Vec<_> = a.placements.iter().filter(|p| p.row.model.get("variationSelection").is_some()).collect();
        assert_eq!(walls.len(), 1);
        let w = &walls[0];
        assert_eq!(&*w.row.resolved_model, "data/test/a.model");
        assert_eq!(w.row.model["variationSelection"]["candidate"], 2);
        assert_eq!(w.row.model["variationSelection"]["word"], 0x60_0000);
        assert_eq!(w.row.model["variationSelection"]["drawSource"], "test words (AUTHORED fixture)");
        assert_eq!(w.row.model["lightMask"], 19, "the chosen entry's properties are the row's");
        assert_eq!(w.placement.value["cell"], json!([0, 0]));
        assert_eq!(a.placements.len(), 3);
        assert_eq!(reasons(&a), ["model absent from installed catalogue"]);
        let i = a.issues().next().unwrap();
        assert_eq!(i["variationCandidate"], 3);
        assert_eq!(i["placement"]["cell"], json!([1, 0]));
    }

    #[test]
    fn declined_draw_keeps_that_visit_omitted() {
        let a = run(Some(vec![None, Some(0)]));
        assert_eq!(reasons(&a), [VARIATION_UNRESOLVED]);
        assert_eq!(a.issues().next().unwrap()["placement"]["cell"], json!([0, 0]));
        let walls: Vec<_> = a.placements.iter().filter(|p| p.row.model.get("variationSelection").is_some()).collect();
        assert_eq!(walls.len(), 1);
        assert_eq!(walls[0].row.model["variationSelection"]["candidate"], 0);
        assert_eq!(walls[0].placement.value["cell"], json!([1, 0]));
    }

    /// Authored TransformVariation fixture: entity `walk` has no TransformDefinitionComponent,
    /// a TransformVariation (position (45, 0, 168), rotation y 90..450 step 180) and a model
    /// variation; entity `wall` (with a transform) comes after it in the file. `max_y` sets
    /// `maxScale.y` (1.0: a fixed scale).
    fn tv_fixture_scale(max_y: f64) -> (Mem, InstalledCatalog, PresetFiles, Value) {
        let mut tv = json!({"type": "TransformVariationDefinitionComponent", "position": {"x": 45.0, "y": 0.0, "z": 168.0},
            "minRotation": {"x": 0.0, "y": 90.0, "z": 0.0}, "maxRotation": {"x": 0.0, "y": 450.0, "z": 0.0},
            "rotationIncrement": {"x": 0.0, "y": 180.0, "z": 0.0}, "minScale": {"x": 1.0, "y": 1.0, "z": 1.0},
            "maxScale": {"x": 1.0, "y": 1.0, "z": 1.0}, "scaleIncrement": {"x": 1.0, "y": 1.0, "z": 1.0}});
        tv["maxScale"]["y"] = json!(max_y);
        let def = json!({"entities": [
            {"name": "walk", "id": 3, "components": [tv,
                {"type": "ModelVariationDefinitionComponent", "name": "walk_var", "variations": [entry("data/test/a.model", 1.0)]}]},
            {"name": "wall", "id": 2, "components": [
                {"type": "TransformDefinitionComponent"},
                {"type": "ModelVariationDefinitionComponent", "name": "wall_var", "variations": [entry("data/test/b.model", 1.0)]}]}]});
        let (_, catalog, presets, _) = fixture();
        let mem = Mem(HashMap::from([(PRESET.to_string(), serde_json::to_vec(&def).unwrap())]));
        let layout = json!({"seed": 7, "gridWidth": 1, "gridHeight": 1, "tiles": [{"def": 1, "fileIndex": 0, "x": 0, "y": 0}]});
        (mem, catalog, presets, layout)
    }

    /// Authored rotations (not a draw-source policy); logs the call order.
    struct Rot(Option<[f32; 3]>, std::rc::Rc<std::cell::RefCell<Vec<String>>>, Option<[f32; 3]>);
    impl VariationDrawSource for Rot {
        fn label(&self) -> &str {
            "test rotations (AUTHORED fixture)"
        }
        fn begin(&mut self, d: &str, _: &Value) {
            self.1.borrow_mut().push(format!("begin {d}"));
        }
        fn draw(&mut self, v: &VariationVisit<'_>) -> Option<u32> {
            self.1.borrow_mut().push(format!("draw {}", v.entity.as_str().unwrap()));
            Some(0)
        }
        fn rotation(&mut self, v: &TransformVariationVisit<'_>) -> Option<[f32; 3]> {
            assert_eq!((v.min_rotation, v.max_rotation, v.rotation_increment), ([0.0, 90.0, 0.0], [0.0, 450.0, 0.0], [0.0, 180.0, 0.0]));
            self.1.borrow_mut().push(format!("rotation {}", v.entity.as_str().unwrap()));
            self.0
        }
        fn scale(&mut self, v: &TransformVariationVisit<'_>) -> Option<[f32; 3]> {
            if self.2.is_some() {
                self.1.borrow_mut().push(format!("scale {}", v.entity.as_str().unwrap()));
            }
            self.2
        }
    }

    fn run_tv(rot: Option<Option<[f32; 3]>>) -> (AssembledPiece, Vec<String>) {
        run_tv_scale(rot, None, 1.0)
    }

    fn run_tv_scale(rot: Option<Option<[f32; 3]>>, scale: Option<[f32; 3]>, max_y: f64) -> (AssembledPiece, Vec<String>) {
        let (mut mem, catalog, presets, layout) = tv_fixture_scale(max_y);
        let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut reader = DefinitionReader::new(&mut mem);
        if let Some(r) = rot {
            reader.set_variation_draw_source(Box::new(Rot(r, log.clone(), scale)));
        }
        let a = assemble_typed(&layout, [1024, 1024], &AssemblyInputs { catalog: &catalog, presets: &presets }, &mut reader).unwrap();
        drop(reader);
        let l = log.borrow().clone();
        (a, l)
    }

    #[test]
    fn transform_variation_default_and_declined_rotation_omit_the_entity() {
        let (a, log) = run_tv(None);
        assert!(log.is_empty());
        assert!(a.placements.is_empty());
        let tv: Vec<_> = a.issues().filter(|i| i["reason"] == TRANSFORM_VARIATION_UNRESOLVED).collect();
        assert_eq!(tv.len(), 1);
        assert_eq!((&tv[0]["resolved"], &tv[0]["unresolved"]), (&json!(["position", "scale"]), &json!(["rotation", "model"])));

        let (a, log) = run_tv(Some(None));
        assert_eq!(log, ["begin data/hd/env/preset/test/var.json", "draw walk", "draw wall", "rotation walk"]);
        assert_eq!(a.placements.len(), 1, "only the wall (own transform)");
        assert_eq!(&*a.placements[0].row.resolved_model, "data/test/b.model");
        let tv: Vec<_> = a.issues().filter(|i| i["reason"] == TRANSFORM_VARIATION_UNRESOLVED).collect();
        assert_eq!(tv.len(), 1);
        assert_eq!(tv[0]["unresolved"], json!(["rotation"]));
        assert_eq!(tv[0]["drawSource"], "test rotations (AUTHORED fixture)");
    }

    #[test]
    fn transform_variation_places_position_scale_and_y_rotation() {
        let (a, _) = run_tv(Some(Some([0.0, 270.0, 0.0])));
        assert_eq!(a.issues().count(), 0);
        let walk = a.placements.iter().find(|p| &*p.row.resolved_model == "data/test/a.model").expect("walk placed");
        let link = walk.row.chain.last().unwrap();
        assert_eq!(link["transform"]["position"], json!({"x": 45.0, "y": 0.0, "z": 168.0}));
        assert_eq!(link["transform"]["scale"], json!({"x": 1.0, "y": 1.0, "z": 1.0}));
        let q = &link["transform"]["orientation"];
        let h = 135f64.to_radians();
        assert!((q["y"].as_f64().unwrap() - h.sin()).abs() < 1e-12 && (q["w"].as_f64().unwrap() - h.cos()).abs() < 1e-12);
        assert_eq!(link["transformVariation"]["rotationDeg"], json!([0.0, 270.0, 0.0]));
        assert_eq!(link["id"], 3);
        // x/z: q = qy * qx * qz (Hamilton): qy(90) * qx(90) = (0.5, 0.5, -0.5, 0.5).
        let q = euler_yxz_quaternion([90.0, 90.0, 0.0]);
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let want = [s * s, s * s, -s * s, s * s];
        assert!(q.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-12), "{q:?}");
        let q = euler_yxz_quaternion([0.0, 0.0, 180.0]);
        assert!((q[2] - 1.0).abs() < 1e-12 && q[3].abs() < 1e-12);
        let (a, _) = run_tv(Some(Some([10.0, 90.0, 0.0])));
        assert_eq!(a.issues().count(), 0, "x/z rotations convert");
    }

    /// A scale range (y 1.0..1.3) is placed with the draw source's scale and refused without
    /// one; a fixed scale ignores a drawn scale.
    #[test]
    fn transform_variation_scale_range_takes_the_drawn_scale() {
        let (a, log) = run_tv_scale(Some(Some([0.0, 90.0, 0.0])), Some([1.0, 1.0, 1.0]), 1.3);
        assert_eq!(log.last().map(String::as_str), Some("scale walk"));
        assert_eq!(a.issues().count(), 0);
        let walk = a.placements.iter().find(|p| &*p.row.resolved_model == "data/test/a.model").expect("walk placed");
        let link = walk.row.chain.last().unwrap();
        assert_eq!(link["transform"]["scale"], json!({"x": 1.0, "y": 1.0, "z": 1.0}));
        assert_eq!(link["transformVariation"]["scale"], json!([1.0, 1.0, 1.0]));

        let (a, _) = run_tv_scale(Some(Some([0.0, 90.0, 0.0])), None, 1.3);
        assert!(a.placements.iter().all(|p| &*p.row.resolved_model != "data/test/a.model"));
        assert_eq!(a.issues().filter(|i| i["reason"] == "transform variation scale range unresolved").count(), 1);

        let (a, _) = run_tv_scale(Some(Some([0.0, 90.0, 0.0])), Some([2.0, 2.0, 2.0]), 1.0);
        let walk = a.placements.iter().find(|p| &*p.row.resolved_model == "data/test/a.model").expect("walk placed");
        let link = walk.row.chain.last().unwrap();
        assert_eq!(link["transform"]["scale"], json!({"x": 1.0, "y": 1.0, "z": 1.0}));
        assert!(link["transformVariation"].get("scale").is_none());
    }

    #[test]
    fn selection_arithmetic_inclusive_boundary() {
        assert_eq!(select_weighted(&[], 0), None, "an empty list does not draw");
        assert_eq!(select_weighted(&[1.0, 1.0], 0x40_0000), Some(0), "threshold 1.0 == running sum 1.0");
        assert_eq!(select_weighted(&[1.0, 1.0], 0x40_0001), Some(1));
        assert_eq!(select_weighted(&[1.0, 1.0], 0xff80_0000), Some(0), "only the low 23 bits count");
    }

    #[test]
    fn a_new_world_keeps_the_expansions_of_the_world_before_it() {
        let x = || {
            Arc::new(Expanded {
                rows: vec![], row_class: vec![], ents: vec![], biome: Arc::new(Value::Null), issues: Arc::from([]),
                sources: vec![], variations: vec![], transform_sites: vec![],
            })
        };
        let cache = ExpansionCache::default();
        cache.insert("town".into(), x());
        cache.insert("palace".into(), x());
        assert!(cache.lock().next_world().is_empty(), "both were used by the world before");
        assert!(cache.get("town").is_some());
        assert_eq!(cache.lock().next_world().len(), 1, "the palace was not used");
        assert!(cache.get("town").is_some() && cache.get("palace").is_none());
    }

    /// loadperf Report 74: `tile_definitions` collects unique catalogue cluster substitutions
    /// for parallel pre-expansion alongside presets, and omits them when `D2R_PREEXPAND_CLUSTERS=0`.
    #[test]
    fn tile_definitions_includes_clusters_unless_off() {
        let presets = PresetFiles::from_lvlprest_txt("Name\tDef\tFile1\tFile2\tFile3\tFile4\tFile5\tFile6\nRow\t1\tAct1/Town/a.ds1\t0\t0\t0\t0\t0\n").unwrap();
        let catalog = InstalledCatalog::from_paths([
            "data/hd/env/preset/act1/town/a.json".to_owned(),
            "data/hd/env/cluster/act1/outdoors/trees/trees_2.json".to_owned(),
        ]);
        let inputs = AssemblyInputs { catalog: &catalog, presets: &presets };
        let layout = json!({
            "tiles": [{"def": 1, "fileIndex": 0}],
            "substitutions": [
                {"source": "data/global/tiles/Act1/Outdoors/Trees.ds1", "group": 2},
                {"source": "data/global/tiles/Act1/Outdoors/Trees.ds1", "group": 2},
                {"source": "data/global/tiles/Act1/Outdoors/Trees.ds1", "group": 99}
            ]
        });
        let cache = ExpansionCache::default();
        PREEXPAND_CLUSTERS_TEST.with(|c| c.set(true));
        let on = tile_definitions(&layout, &inputs, &cache);
        assert_eq!(on, vec![
            "data/hd/env/preset/act1/town/a.json".to_owned(),
            "data/hd/env/cluster/act1/outdoors/trees/trees_2.json".to_owned(),
        ]);
        PREEXPAND_CLUSTERS_TEST.with(|c| c.set(false));
        let off = tile_definitions(&layout, &inputs, &cache);
        PREEXPAND_CLUSTERS_TEST.with(|c| c.set(true));
        assert_eq!(off, vec!["data/hd/env/preset/act1/town/a.json".to_owned()]);
    }

    #[test]
    fn assemble_fast_gate_and_dedup_exact() {
        assert!(assemble_fast_for(None));
        assert!(assemble_fast_for(Some("1")));
        assert!(!assemble_fast_for(Some("0")));
        // row_class[i] is the index of the first row with the same alias key.
        // Verify (pid, def) + (row_class[i] == i) emits the exact same indices as HashSet<(pid, def, class)>.
        let classes_by_def: [&[u32]; 2] = [&[0, 1, 0, 3, 1], &[0, 0, 2]];
        let visits = [(0u32, 0u32), (0, 1), (0, 0), (1, 0), (1, 0)];
        let mut seen3 = HashSet::new();
        let mut legacy = Vec::new();
        for &(pid, def) in &visits {
            for (idx, &cls) in classes_by_def[def as usize].iter().enumerate() {
                if seen3.insert((pid, def, cls)) {
                    legacy.push((pid, def, idx));
                }
            }
        }
        let mut seen2 = HashSet::new();
        let mut fast = Vec::new();
        for &(pid, def) in &visits {
            if seen2.insert((pid, def)) {
                for (idx, &cls) in classes_by_def[def as usize].iter().enumerate() {
                    if cls as usize == idx {
                        fast.push((pid, def, idx));
                    }
                }
            }
        }
        assert_eq!(legacy, fast);
    }

    /// The 273 controls of the original selection block.
    #[test]
    #[ignore = "requires D2R_VARIATION_SELECTOR_JSON with all 273 reference controls"]
    fn selector_reference_controls() {
        let p = std::env::var_os("D2R_VARIATION_SELECTOR_JSON")
            .filter(|p| !p.is_empty())
            .expect("set D2R_VARIATION_SELECTOR_JSON to the selector reference file");
        let v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(v["result"], "PASS");
        let cases = v["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 273);
        for c in cases {
            let w: Vec<f32> = c["weights"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect();
            let draw = c["draw"].as_u64().unwrap() as u32;
            let total = w.iter().fold(0.0f32, |t, &x| t + x);
            assert_eq!(total, c["total"].as_f64().unwrap() as f32, "{c}");
            let threshold = total * ((draw & 0x7f_ffff) as f32 * f32::from_bits(0x3400_0000));
            assert_eq!(threshold, c["threshold"].as_f64().unwrap() as f32, "{c}");
            assert_eq!(select_weighted(&w, draw), Some(c["index"].as_u64().unwrap() as usize), "{c}");
        }
    }
}

#[cfg(test)]
mod source_identity_tests {
    use super::*;
    use d2r_assets::source::{AssetBytes, IDENTITY_CKEY_PREFIX};

    /// Serves one held handle (clones share its memoised SHA-256, so the test sees any hash).
    struct One(AssetBytes);
    impl AssetSource for One {
        fn read(&mut self, _: &str) -> d2r_assets::Result<AssetBytes> {
            Ok(self.0.clone())
        }
    }

    /// deps 1209 lh-srcid (CPU test): a definition served by the game storage (with its CKey) is
    /// recorded under the key and not hashed; a loose file keeps the SHA-256 hex.
    #[test]
    fn definition_identity_is_the_ckey_without_hashing() {
        const NAME: &str = "data/hd/env/test/identity.json"; // outside preset/: no floor meta note
        let key = [0x0fu8; 16];
        let held = AssetBytes::new(NAME, br#"{"entities": []}"#.to_vec()).with_content_key(key);
        let mut src = One(held.clone());
        let (v, id) = DefinitionReader::new(&mut src).read(NAME).unwrap();
        assert_eq!(v.metadata, json!({"entities": []}));
        assert!(v.entities.is_empty());
        assert_eq!(&*id, format!("{IDENTITY_CKEY_PREFIX}{}", "0f".repeat(16)));
        assert_eq!(held.sha256_if_computed(), None, "assembly read did not hash the definition");

        let loose = AssetBytes::new(NAME, br#"{"entities": []}"#.to_vec());
        let mut src = One(loose.clone());
        let (_, id) = DefinitionReader::new(&mut src).read(NAME).unwrap();
        assert_eq!(&*id, loose.sha256_hex());
    }

    #[test]
    fn empty_roots_reports_no_game_files_session() {
        let roots = Roots(Vec::new());
        assert!(roots.game_files_session().is_none());
    }

    #[test]
    #[ignore = "requires installed D2R CASC (D2R_GAME_FILES); CPU only"]
    fn roots_forwards_active_game_files_session() {
        let gf = d2r_assets::gamefiles::require();
        let folder = d2r_assets::source::ExtractedFolder::new(gf.mirror()).unwrap();
        let roots = Roots(vec![folder]);
        let session = roots.game_files_session().expect("Roots must forward active GameFiles session");
        assert!(std::ptr::eq(session, gf));
    }
}
