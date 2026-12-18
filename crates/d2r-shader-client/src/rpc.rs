//! Cross-process calls into the GPL translator program `dxbc-shader-translator`.
//!
//! A call is a [`Request`] (function name and arguments; byte inputs by SHA-256 of a blob). Its key is
//! the SHA-256 of the canonical request JSON. Layout under the cache root ([`cache_root`]):
//!
//! - `blobs/<sha256>`: input bytes (original DXBC slices, terrain sources, host grids, artifacts);
//! - `t-<translator cache id, 16 hex>/<key[0..2]>/<key>.req.json` and `<key>.res.json` (the
//!   id comes from the translation inputs, `dxbc-shader-translator cache-id`, not the program bytes);
//! - `requests.log`: one `t-dir/kk/key` line per request this PC made (the warm-up list).
//! - `programs/<program>.log`: the same lines, once per key, for every cacheable request one
//!   program (the executable's file stem) made, hits included, in first-request order ([`start_warm_program`]).
//!
//! A request runs on a translator worker process that stays for many requests (`serve` below);
//! `D2R_TRANSLATOR_SERVE=0` starts one translator process per request, as before.
//!
//! The result file holds the function's own result (`Ok` value or its error), so a refusal replays
//! exactly as in process. A missing translator, a failed run or a result that does not re-serialize
//! to the same JSON is a transport error (`PRETRANS ERROR ...`) and is never cached. There is
//! no in-process, vkd3d or direct-D3D12 substitute.
use crate::caller_projection::{CallerEvidence, NullBufferFixture, NullImageFixture};
use crate::resource_contract::CallerContract;
use crate::stage_link::DrawContract;
use crate::{Error, SourceIdentity, SourceShader, TargetContract, sha256};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Wire schema; part of every key. The translator refuses an envelope of another schema, so a viewer and a
/// translator of different wire enums fail at the first request (`Request::Identity`) instead of on one recipe.
/// Change it with every change of [`Request`] or [`CapRecipe`] (the `wire_variants_name_the_schema` test lists them).
/// v2: `CapRecipe::Act1SelectSkin`. A v1 translator passed the identity check and then refused only that seal, so the
/// Act I Character Select skin receiver was withheld and the hero's skin lost the spot key light.
/// v3: `CapRecipe::MapGlass` (the GlassMaterial pair authority, glass-material-followup-1211) and
/// `CapRecipe::MapRoofWeighted` (added under v2 on main; the merge of both moves them to v3 together).
pub const SCHEMA: &str = "pretrans-rpc-v3";
pub const TRANSLATOR_ENV: &str = "D2R_TRANSLATOR";
pub const CACHE_ENV: &str = "D2R_TRANSLATED";
pub const SHADER_CACHE_ALT_ENV: &str = "D2R_SHADER_CACHE_DIR";
pub const LOG_ENV: &str = "D2R_PRETRANS_LOG";
/// Compression toggle for cached translator results (`<key>.res.json.zst` at Zstd level 5,
/// removing redundant `<key>.req.json` once written). Default on; `=0` writes uncompressed
/// `.res.json` and retains `.req.json`. Reads always support both `.res.json.zst` and legacy `.res.json`.
pub const COMPRESS_ENV: &str = "D2R_TRANSLATED_COMPRESS";
pub const COMPRESS_LEVEL: i32 = 5;

pub fn compress_on() -> bool {
    std::env::var_os(COMPRESS_ENV).is_none_or(|v| v != "0")
}
pub fn translator_file_name() -> String {
    format!("dxbc-shader-translator{}", std::env::consts::EXE_SUFFIX)
}

/// An authenticated original slice on the wire: its identity and the blob of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireSource {
    pub identity: SourceIdentity,
    pub bytes: String,
}

/// How the translator rebuilds a capability: the seal arguments (bytes by blob).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cap", rename_all = "snake_case", deny_unknown_fields)]
pub enum CapRecipe {
    Caller { profile: String, fixtures: Vec<NullImageFixture>, unit_t4: Option<String> },
    Act1SelectSkin { fixtures: Vec<NullImageFixture> },
    Waves { images: Vec<NullImageFixture>, buffers: Vec<NullBufferFixture> },
    Foliage { vs: WireSource, ps: WireSource, fixtures: Vec<NullImageFixture>, t4: String, units: Option<(String, String)> },
    MapAlpha { vs: WireSource, ps: WireSource, null_images: Vec<u32> },
    MapStandard { vs: WireSource, ps: WireSource, null_images: Vec<u32> },
    MapVariant { vs: WireSource, ps: WireSource, null_images: Vec<u32> },
    /// The LavaMaterial pair authority (`map_lava`).
    MapLava { vs: WireSource, ps: WireSource, null_images: Vec<u32> },
    /// The weighted Standard fade row authority (`map_roof_weighted`).
    MapRoofWeighted { vs: WireSource, ps: WireSource, null_images: Vec<u32> },
    /// The GlassMaterial pair authority (`map_glass`, schema v3).
    MapGlass { vs: WireSource, ps: WireSource, null_images: Vec<u32> },
    /// The `projection()` caller capability of the capability `of`.
    Projection { of: Box<CapRecipe> },
}

/// The public values a seal produced (each capability fills the ones its type exposes).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealInfo {
    pub evidence: Option<CallerEvidence>,
    pub consumed_t4: Option<[u8; 4]>,
    pub unit_lights: Option<crate::caller_projection::foliage_policy::UnitLights>,
    pub receipt: Option<Value>,
    pub receiver: Option<bool>,
    pub null_images: Option<Vec<u32>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "fn", content = "args", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Identity,
    InspectSource { source: WireSource },
    PreparePreciseSpirv { source: WireSource },
    DiagnosticWgsl { source: WireSource },
    PrepareCompute { controlled: bool, profile: String, source: WireSource, caller: CallerContract, target: TargetContract },
    PrepareGraphics {
        controlled: bool,
        profile: String,
        vs: WireSource,
        ps: WireSource,
        vertex: CallerContract,
        fragment: CallerContract,
        draw: DrawContract,
        target: TargetContract,
        projection: Option<CapRecipe>,
    },
    PrepareStandardMap { vs: WireSource, ps: WireSource, vertex: CallerContract, physical_fragment: CallerContract, draw: DrawContract, target: TargetContract, cap: CapRecipe },
    PrepareFoliage { vs: WireSource, ps: WireSource, vertex: CallerContract, physical_fragment: CallerContract, draw: DrawContract, target: TargetContract, cap: CapRecipe },
    ProjectedCallerContract { source: WireSource, caller: CallerContract, cap: CapRecipe },
    /// `artifact` = blob of the artifact's JSON.
    ValidateShader { artifact: String },
    ValidateGraphics { artifact: String },
    Seal { cap: CapRecipe },
    /// Terrain53: `files` = source path -> blob.
    TerrainLoad { files: BTreeMap<String, String> },
    TerrainPrefix { files: BTreeMap<String, String> },
    /// `prefix` = blob of the prefix wire JSON ([`crate::terrain_iridia::PrefixWire`]).
    TerrainValidatePrefix { files: BTreeMap<String, String>, prefix: String },
    /// `witness` = path of the scene40 witness manifest (read by the translator; never cached).
    TerrainWitness { files: BTreeMap<String, String>, witness: String },
    TerrainPixel {
        files: BTreeMap<String, String>,
        witness: Option<String>,
        shadow: bool,
        /// The decal receiver variant (shadow + t30..t32 physical). Omitted when false, so the
        /// existing request bytes and cache keys do not change.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        decals: bool,
    },
}
impl Request {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::InspectSource { .. } => "inspect_source",
            Self::PreparePreciseSpirv { .. } => "prepare_precise_spirv",
            Self::DiagnosticWgsl { .. } => "diagnostic_wgsl",
            Self::PrepareCompute { .. } => "prepare_compute",
            Self::PrepareGraphics { .. } => "prepare_graphics",
            Self::PrepareStandardMap { .. } => "prepare_standard_map",
            Self::PrepareFoliage { .. } => "prepare_foliage",
            Self::ProjectedCallerContract { .. } => "projected_caller_contract",
            Self::ValidateShader { .. } => "validate_shader",
            Self::ValidateGraphics { .. } => "validate_graphics",
            Self::Seal { .. } => "seal",
            Self::TerrainLoad { .. } => "terrain_load",
            Self::TerrainPrefix { .. } => "terrain_prefix",
            Self::TerrainValidatePrefix { .. } => "terrain_validate_prefix",
            Self::TerrainWitness { .. } => "terrain_witness",
            Self::TerrainPixel { .. } => "terrain_pixel",
        }
    }
    /// True for requests whose `Ok` result is `()` (`{"ok":null}`); never stored on disk.
    pub fn returns_void_ok(&self) -> bool {
        matches!(
            self,
            Self::ValidateShader { .. }
                | Self::ValidateGraphics { .. }
                | Self::TerrainLoad { .. }
                | Self::TerrainValidatePrefix { .. }
                | Self::TerrainWitness { .. }
        )
    }
    /// Requests that read files outside the blob store or return void `Ok(())` (`{"ok":null}`)
    /// are never cached on disk.
    pub fn cacheable(&self) -> bool {
        !self.returns_void_ok() && !matches!(self, Self::TerrainPixel { witness: Some(_), .. })
    }
}

/// The request file: schema + request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub schema: String,
    pub request: Request,
}

/// A function's error on the wire (the crate `Error` variants, a plain message for functions that
/// return `Result<_, String>`, the terrain `ShaderError` variants).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", deny_unknown_fields)]
pub enum WireError {
    Invalid(String),
    Identity(String),
    Unsupported(String),
    Validation(String),
    Io(String),
    Message(String),
    ShaderInvalid(String),
    ShaderUnsupported(String),
    ShaderValidation(String),
    ShaderIo(String),
}
impl From<Error> for WireError {
    fn from(e: Error) -> Self {
        match e {
            Error::Invalid(s) => Self::Invalid(s),
            Error::Identity(s) => Self::Identity(s),
            Error::Unsupported(s) => Self::Unsupported(s),
            Error::Validation(s) => Self::Validation(s),
            Error::Io(s) => Self::Io(s),
        }
    }
}
impl From<d2r_shader::ShaderError> for WireError {
    fn from(e: d2r_shader::ShaderError) -> Self {
        use d2r_shader::ShaderError as S;
        match e {
            S::Invalid(s) => Self::ShaderInvalid(s),
            S::Unsupported(s) => Self::ShaderUnsupported(s),
            S::Validation(s) => Self::ShaderValidation(s),
            S::Io(e) => Self::ShaderIo(e.to_string()),
        }
    }
}
impl WireError {
    pub fn into_error(self) -> Error {
        match self {
            Self::Invalid(s) => Error::Invalid(s),
            Self::Identity(s) => Error::Identity(s),
            Self::Unsupported(s) => Error::Unsupported(s),
            Self::Validation(s) => Error::Validation(s),
            Self::Io(s) => Error::Io(s),
            other => Error::Io(format!("PRETRANS ERROR: unexpected error form {other:?}")),
        }
    }
    pub fn into_message(self) -> String {
        match self {
            Self::Message(s) => s,
            other => format!("PRETRANS ERROR: unexpected error form {other:?}"),
        }
    }
    pub fn into_shader(self) -> d2r_shader::ShaderError {
        use d2r_shader::ShaderError as S;
        match self {
            Self::ShaderInvalid(s) => S::Invalid(s),
            Self::ShaderUnsupported(s) => S::Unsupported(s),
            Self::ShaderValidation(s) => S::Validation(s),
            Self::ShaderIo(s) => S::Io(std::io::Error::other(s)),
            other => S::Io(std::io::Error::other(format!("PRETRANS ERROR: unexpected error form {other:?}"))),
        }
    }
}

/// The result file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Ok(Value),
    Err(WireError),
}

impl Response {
    /// True for `Response::Ok(Value::Null)` (`{"ok":null}`), which is never written to disk cache.
    pub fn is_void_ok(&self) -> bool {
        matches!(self, Self::Ok(Value::Null))
    }
}

/// Stdout sentinel emitted by `dxbc-shader-translator run` for void `Ok(())` responses so no
/// `{"ok":null}` file or bundle entry is ever written to disk.
pub const VOID_OK_SENTINEL: &str = "PRETRANS_VOID_OK";
/// Answer word emitted by `dxbc-shader-translator serve` after [`SERVE_ANSWER`] for void `Ok(())`.
pub const SERVE_OK_NULL: &str = "ok_null";

/// The translator's identity answer (`Request::Identity`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranslatorIdentity {
    pub adapter_revision: String,
    pub compute_revision: String,
    pub consumed_build_identity: Option<String>,
    pub consumed_build_identity_sha256: Option<String>,
    pub require_consumed_build_identity: Result<String, WireError>,
    #[serde(rename = "terrain_consumed_identity58")]
    pub terrain_consumed_identity: Result<(String, String), String>,
    pub qualification_plan: String,
}

// ------------------------------------------------------------------ canonical JSON and blobs --

fn sorted(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, sorted(v))).collect::<BTreeMap<_, _>>().into_iter().collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
        v => v,
    }
}
/// Canonical (sorted-key, compact) JSON bytes.
pub fn canonical_json(value: &impl Serialize) -> std::result::Result<Vec<u8>, String> {
    serde_json::to_vec(&sorted(serde_json::to_value(value).map_err(|e| e.to_string())?)).map_err(|e| e.to_string())
}
pub fn request_key(envelope: &Envelope) -> std::result::Result<(Vec<u8>, String), String> {
    let bytes = canonical_json(envelope)?;
    let key = sha256(&bytes);
    Ok((bytes, key))
}

/// Target OS family for deterministic cross-platform shader cache path resolution and unit tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachePlatform {
    Windows,
    MacOs,
    Linux,
}

impl CachePlatform {
    #[inline]
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// Pure resolver for [`cache_root`] across Windows, macOS, and Linux.
///
/// Precedence: `D2R_TRANSLATED` -> `D2R_SHADER_CACHE_DIR` -> OS-standard `D2RES`/`d2res` cache:
/// - Windows: `%LOCALAPPDATA%\D2RES\cache\translated` (fallback `<temp>\D2RES\cache\translated`)
/// - macOS:   `$HOME/Library/Caches/D2RES/translated`
/// - Linux:   `$XDG_CACHE_HOME/d2res/translated` (fallback `$HOME/.cache/d2res/translated`)
pub fn resolve_cache_root(
    platform: CachePlatform,
    get_env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    temp_dir: PathBuf,
) -> PathBuf {
    let var = |k: &str| get_env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(p) = var(CACHE_ENV) {
        return p;
    }
    if let Some(p) = var(SHADER_CACHE_ALT_ENV) {
        return p;
    }
    match platform {
        CachePlatform::Windows => var("LOCALAPPDATA")
            .unwrap_or(temp_dir)
            .join("D2RES")
            .join("cache")
            .join("translated"),
        CachePlatform::MacOs => match var("HOME") {
            Some(home) => home.join("Library").join("Caches").join("D2RES").join("translated"),
            None => temp_dir.join("D2RES").join("cache").join("translated"),
        },
        CachePlatform::Linux => {
            if let Some(xdg) = var("XDG_CACHE_HOME") {
                xdg.join("d2res").join("translated")
            } else if let Some(home) = var("HOME") {
                home.join(".cache").join("d2res").join("translated")
            } else {
                temp_dir.join("d2res").join("cache").join("translated")
            }
        }
    }
}

/// Cross-platform translated shader cache directory (`D2R_TRANSLATED` / `D2R_SHADER_CACHE_DIR`
/// override; otherwise OS-standard `D2RES`/`d2res` cache root + `translated`). Game-derived:
/// written on this PC only, never shipped.
pub fn cache_root() -> PathBuf {
    resolve_cache_root(CachePlatform::current(), &|k| std::env::var_os(k), std::env::temp_dir())
}

/// Atomic write: a unique temporary file in the same folder, then rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no parent folder"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("f"),
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        // Another process wrote the same content-addressed file first.
        Err(_) if path.exists() => {
            let _ = std::fs::remove_file(&tmp);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub fn blob_path(root: &Path, sha: &str) -> PathBuf {
    root.join("blobs").join(sha)
}
/// Stores `bytes` in the blob store and returns their SHA-256.
pub fn blob(bytes: &[u8]) -> std::result::Result<String, String> {
    blob_named(sha256(bytes), bytes)
}
/// Stores `bytes` under `sha`, which the caller already holds as their SHA-256 (no
/// hash here). The translator reads a blob only on a cache miss and checks it against its name there.
fn blob_named(sha: String, bytes: &[u8]) -> std::result::Result<String, String> {
    static WRITTEN: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    let written = WRITTEN.get_or_init(Default::default);
    if written.lock().map(|w| w.contains(&sha)).unwrap_or(false) {
        return Ok(sha);
    }
    let path = blob_path(&cache_root(), &sha);
    if !path.exists() {
        write_atomic(&path, bytes).map_err(|e| format!("PRETRANS ERROR: blob {}: {e}", path.display()))?;
    }
    if let Ok(mut w) = written.lock() {
        w.insert(sha.clone());
    }
    Ok(sha)
}
/// The blob is named by the identity's `dxbc_sha256` instead of hashing the slice on
/// every request: a `SourceShader` is only built (`extract_original`, `from_authenticated_slice`) with
/// `sha256(bytes) == identity.dxbc_sha256`, so the name is the same as before.
pub fn wire_source(s: &SourceShader) -> std::result::Result<WireSource, String> {
    Ok(WireSource { identity: s.identity().clone(), bytes: blob_named(s.identity().dxbc_sha256.clone(), s.bytes())? })
}

// ------------------------------------------------------------------------ translator lookup --

struct Translator {
    exe: PathBuf,
    /// The cache id the translator names itself (`cache-id`), 64 hex digits.
    id: String,
}
/// The one line `dxbc-shader-translator cache-id` prints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheIdLine {
    pub cache_id: String,
    pub folder: String,
}
/// Parses and checks the `cache-id` output (64 lowercase hex digits, folder `t-<first 16>`).
pub fn parse_cache_id(stdout: &str) -> std::result::Result<String, String> {
    let line: CacheIdLine = serde_json::from_str(stdout.trim()).map_err(|e| format!("cache-id output {:?}: {e}", stdout.trim()))?;
    let hex = line.cache_id.len() == 64 && line.cache_id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !hex || line.folder != format!("t-{}", &line.cache_id[..16]) {
        return Err(format!("cache-id output {:?} is not a 64-digit id with its folder", stdout.trim()));
    }
    Ok(line.cache_id)
}
/// Runs `<exe> cache-id` (the translator computes its id from its build inputs and this
/// environment; see the translator's `transid.rs`). No fallback: a failure is an error.
pub fn ask_cache_id(exe: &Path) -> std::result::Result<String, String> {
    let call = "cache-id (the translator's cache folder)";
    output_not_inherited();
    let out = std::process::Command::new(exe)
        .arg("cache-id")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| failure_block(Some(exe), call, Failure::Start(&e), ""))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(failure_block(Some(exe), call, Failure::Exit(out.status), &stderr));
    }
    parse_cache_id(&String::from_utf8_lossy(&out.stdout)).map_err(|m| failure_block(Some(exe), call, Failure::Result(&m), &stderr))
}
/// `D2R_TRANSLATOR`, else `dxbc-shader-translator(.exe)` next to this program (for test binaries
/// in `target/<profile>/deps`, also the profile folder above it).
pub fn translator_path() -> std::result::Result<PathBuf, String> {
    if let Some(p) = std::env::var_os(TRANSLATOR_ENV).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() { Ok(p) } else { Err(failure_block(None, "find the translator", Failure::NotFound(&[p]), "")) };
    }
    let me = std::env::current_exe().map_err(|e| format!("PRETRANS ERROR: own program path: {e}"))?;
    let dir = me.parent().ok_or("PRETRANS ERROR: own program folder")?;
    let mut tried = vec![dir.join(translator_file_name())];
    if dir.file_name().is_some_and(|n| n == "deps") {
        if let Some(up) = dir.parent() {
            tried.push(up.join(translator_file_name()));
        }
    }
    tried.iter().find(|p| p.is_file()).cloned().ok_or_else(|| failure_block(None, "find the translator", Failure::NotFound(&tried), ""))
}
/// Warms `translator()` (`dxbc-shader-translator cache-id`, ~259 ms subprocess)
/// asynchronously at process startup so it is already cached in `OnceLock` before world open.
/// Off: `D2R_TRANSLATOR_ID_PREWARM=0`.
pub const TRANSLATOR_ID_PREWARM_ENV: &str = "D2R_TRANSLATOR_ID_PREWARM";

pub fn prewarm_translator() {
    if std::env::var(TRANSLATOR_ID_PREWARM_ENV).is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("translator-id-prewarm".into())
        .spawn(|| {
            let _ = translator();
        });
}

fn translator() -> std::result::Result<&'static Translator, String> {
    static T: OnceLock<std::result::Result<Translator, String>> = OnceLock::new();
    T.get_or_init(|| {
        let exe = translator_path()?;
        let asked = std::time::Instant::now();
        let id = ask_cache_id(&exe)?;
        // One start-log line, the folder this process reads and writes.
        eprintln!(
            "PRETRANS cache id lookup: {} cache-id {:.0} ms, folder {}",
            exe.display(),
            asked.elapsed().as_secs_f64() * 1e3,
            translator_dir(&cache_root(), &id).display()
        );
        remove_old_cache_folder();
        Ok(Translator { id, exe })
    })
    .as_ref()
    .map_err(|e| {
        report(e);
        e.clone()
    })
}
/// Removes the default cache folder of the earlier name (`translated1177`) next to the default
/// `translated` folder, in the background. It holds only cache ids of builds before the rename,
/// which this build never reads. A cache folder named by `D2R_TRANSLATED` or
/// `D2R_SHADER_CACHE_DIR` stays as it is.
fn remove_old_cache_folder() {
    if [CACHE_ENV, SHADER_CACHE_ALT_ENV].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())) {
        return;
    }
    let root = cache_root();
    let old = root.with_file_name("translated1177");
    if root.file_name() != Some(std::ffi::OsStr::new("translated")) || !old.is_dir() {
        return;
    }
    let _ = std::thread::Builder::new().name("translator-old-cache".into()).spawn(move || {
        if std::fs::remove_dir_all(&old).is_ok() {
            eprintln!("PRETRANS removed the cache folder of the earlier name {}", old.display());
        }
    });
}
/// The cache folder of one translator cache id (from the translation inputs, not the
/// program bytes).
pub fn translator_dir(root: &Path, cache_id: &str) -> PathBuf {
    root.join(format!("t-{}", &cache_id[..16]))
}
pub fn request_paths(dir: &Path, key: &str) -> (PathBuf, PathBuf) {
    let d = dir.join(&key[..2]);
    (d.join(format!("{key}.req.json")), d.join(format!("{key}.res.json")))
}

/// Temporary staging paths used in binary-bundle mode so zero `00/..ff/` hex subdirectories
/// or lingering `.req.json` files are created inside `t-<cache_id>/`.
///
/// Includes a unique `pid + AtomicU64` sequence suffix so two concurrent
/// threads (or processes) translating the same shader key on a 100% cold `translated` cache
/// never race on the same `.tmp/<key>.req.json` / `.tmp/<key>.tmpres` file.
pub fn tmp_request_paths(dir: &Path, key: &str) -> (PathBuf, PathBuf) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let pid = std::process::id();
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = dir.join(".tmp");
    (
        d.join(format!("{key}.{pid}.{seq}.req.json")),
        d.join(format!("{key}.{pid}.{seq}.tmpres")),
    )
}

/// Validates that `req_canon` is a canonical temporary request path inside `dir/.tmp` for `key`
/// (either `{key}.{pid}.{seq}.req.json` or legacy `{key}.req.json`) and returns its matching
/// `.tmpres` path.
pub fn tmp_result_path_for(dir: &Path, key: &str, req_canon: &Path) -> Option<PathBuf> {
    let tmp_dir = std::fs::canonicalize(dir.join(".tmp")).ok()?;
    if req_canon.parent()? != tmp_dir.as_path() {
        return None;
    }
    let name = req_canon.file_name()?.to_str()?;
    let stem = name.strip_suffix(".req.json")?;
    if stem == key {
        return Some(dir.join(".tmp").join(format!("{key}.tmpres")));
    }
    let rest = stem.strip_prefix(key)?.strip_prefix('.')?;
    let (pid_s, seq_s) = rest.split_once('.')?;
    if pid_s.is_empty()
        || seq_s.is_empty()
        || !pid_s.bytes().all(|b| b.is_ascii_digit())
        || !seq_s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(dir.join(".tmp").join(format!("{stem}.tmpres")))
}

/// True when `key` is cached either in `dir/bundle.bin` (`bundle`) or in legacy per-file cache.
pub fn cached_result_exists(dir: &Path, key: &str, res: &Path) -> bool {
    crate::bundle::contains(dir, key) || result_exists(res)
}

/// True when `request` already has a cached response in the active translator's cache (bundle or legacy).
pub fn cached_request_exists(request: &Request) -> bool {
    let Ok(t) = translator() else { return false };
    let envelope = Envelope { schema: SCHEMA.into(), request: request.clone() };
    let Ok((_, key)) = request_key(&envelope) else { return false };
    let dir = translator_dir(&cache_root(), &t.id);
    let (_, res) = request_paths(&dir, &key);
    cached_result_exists(&dir, &key, &res)
}

/// Reads a cached result as a shared buffer: checks RAM cache / `dir/bundle.bin` first, else legacy per-file.
pub(crate) fn read_cached_result_bytes_shared(dir: &Path, key: &str, res: &Path) -> std::io::Result<Arc<[u8]>> {
    if let Some(b) = crate::bundle::get_shared(dir, key)? {
        return Ok(b);
    }
    read_result_bytes(res).map(Arc::from)
}

/// Reads a cached result: checks `dir/bundle.bin` first, then falls back to legacy `.res.json.zst`
/// and `.res.json`.
pub fn read_cached_result_bytes(dir: &Path, key: &str, res: &Path) -> std::io::Result<Vec<u8>> {
    if let Some(b) = crate::bundle::get_shared(dir, key)? {
        return Ok(b.to_vec());
    }
    read_result_bytes(res)
}

/// Compressed result path `<key>.res.json.zst` alongside `<key>.res.json`.
pub fn compressed_result_path(res: &Path) -> PathBuf {
    let mut os = res.as_os_str().to_os_string();
    os.push(".zst");
    PathBuf::from(os)
}

/// True when either `<key>.res.json.zst` or legacy uncompressed `<key>.res.json` is present.
pub fn result_exists(res: &Path) -> bool {
    compressed_result_path(res).is_file() || res.is_file()
}

/// Removes both `<key>.res.json.zst` and legacy `<key>.res.json` (used for non-cacheable requests).
pub fn remove_result_files(res: &Path) {
    let _ = std::fs::remove_file(compressed_result_path(res));
    let _ = std::fs::remove_file(res);
}

pub static ZST_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static ZST_COMPRESSED_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static ZST_DECOMPRESSED_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static ZST_DECOMPRESS_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static LEGACY_RES_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Reads a cached result: prefers `<key>.res.json.zst` (Zstd), falling back to legacy uncompressed
/// `<key>.res.json` for full backward compatibility.
pub fn read_result_bytes(res: &Path) -> std::io::Result<Vec<u8>> {
    let zst = compressed_result_path(res);
    match std::fs::read(&zst) {
        Ok(raw) => {
            let t0 = std::time::Instant::now();
            let mut decoded = Vec::new();
            // A decoder panic on a damaged file is an InvalidData error (a miss), not a crash.
            // No XXH64 content checksum pass on load (loads hash no data); structure errors (truncated or malformed
            // frames) still fail the read.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut frames = structured_zstd::decoding::StreamingDecoder::new(raw.as_slice());
                frames.decoder_mut().set_content_checksum(structured_zstd::decoding::ContentChecksum::None);
                std::io::Read::read_to_end(&mut frames, &mut decoded).map(drop)
            }))
            .map_err(|_| {
                eprintln!("shader-client: zstd decoder panicked on {}; treated as a miss", zst.display());
                std::io::Error::new(std::io::ErrorKind::InvalidData, "zstd decoder panicked")
            })??;
            let ns = t0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            ZST_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ZST_COMPRESSED_BYTES.fetch_add(raw.len() as u64, std::sync::atomic::Ordering::Relaxed);
            ZST_DECOMPRESSED_BYTES.fetch_add(decoded.len() as u64, std::sync::atomic::Ordering::Relaxed);
            ZST_DECOMPRESS_NS.fetch_add(ns, std::sync::atomic::Ordering::Relaxed);
            Ok(decoded)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let raw = std::fs::read(res)?;
            LEGACY_RES_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(raw)
        }
        Err(e) => {
            if let Ok(raw) = std::fs::read(res) {
                LEGACY_RES_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return Ok(raw);
            }
            Err(e)
        }
    }
}

/// Writes a result atomically: Zstd level 5 to `<key>.res.json.zst` when `compress` is true,
/// or uncompressed JSON to `<key>.res.json` when false.
pub fn write_result_bytes_with(res: &Path, json_bytes: &[u8], compress: bool) -> std::io::Result<PathBuf> {
    if compress {
        let level = structured_zstd::encoding::CompressionLevel::from_level(COMPRESS_LEVEL);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| structured_zstd::encoding::compress_slice_to_vec(json_bytes, level))) {
            Ok(compressed) => {
                let zst = compressed_result_path(res);
                write_atomic(&zst, &compressed)?;
                Ok(zst)
            }
            // An encoder panic writes the uncompressed JSON instead (the reader falls back to it), not a crash.
            Err(_) => {
                eprintln!("shader-client: zstd encoder panicked; {} stored uncompressed", res.display());
                // The reader prefers the .zst: drop a stale one so this result is the one read.
                let _ = std::fs::remove_file(compressed_result_path(res));
                write_atomic(res, json_bytes)?;
                Ok(res.to_path_buf())
            }
        }
    } else {
        write_atomic(res, json_bytes)?;
        Ok(res.to_path_buf())
    }
}

/// Writes a result using [`compress_on`] (`D2R_TRANSLATED_COMPRESS=0` disables compression).
pub fn write_result_bytes(res: &Path, json_bytes: &[u8]) -> std::io::Result<PathBuf> {
    write_result_bytes_with(res, json_bytes, compress_on())
}

/// Every transport error is printed once per distinct message.
fn report(msg: &str) {
    static SEEN: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    if SEEN.get_or_init(Default::default).lock().map(|mut s| s.insert(msg.to_owned())).unwrap_or(true) {
        eprintln!("{msg}");
    }
}

/// Counters for the start-up display (the second start-up stage shows them during the logo).
pub static HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static MISSES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Runs one request: cache hit, else one translator run. Outer `Err` = transport error.
pub fn call_raw(request: Request) -> std::result::Result<Response, String> {
    let t = translator()?;
    let root = cache_root();
    let envelope = Envelope { schema: SCHEMA.into(), request };
    let (bytes, key) = request_key(&envelope)?;
    let dir = translator_dir(&root, &t.id);
    let (legacy_req, res) = request_paths(&dir, &key);
    let use_bundle = crate::bundle::on();
    let (req, tmp_res) = if use_bundle {
        tmp_request_paths(&dir, &key)
    } else {
        (legacy_req, res.clone())
    };
    let cacheable = envelope.request.cacheable();
    if cacheable {
        note_program_key(&root, &dir, &key);
        if let Ok(b) = read_cached_result_bytes_shared(&dir, &key, &res) {
            if let Ok(r) = serde_json::from_slice::<Response>(&b) {
                if !r.is_void_ok() {
                    HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Ok(r);
                }
            }
            report(&format!("PRETRANS WARN: unreadable cached result {} is translated again", res.display()));
        }
    }
    // One translation per request at a time across threads and processes (the warm-up included):
    // a waiter reads the result its holder wrote.
    let _lock = if cacheable {
        let lock_file = if use_bundle {
            dir.join(".tmp").join(format!("{key}.lock"))
        } else {
            lock_path(&res)
        };
        match Lock::take_cached(&dir, &key, &res, &lock_file) {
            Taken::Owned(l) => Some(l),
            Taken::Written(b) => {
                if let Ok(r) = serde_json::from_slice::<Response>(&b) {
                    if !r.is_void_ok() {
                        HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        return Ok(r);
                    }
                }
                None
            }
        }
    } else {
        None
    };
    MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let fail = |m: String| {
        report(&m);
        m
    };
    struct TmpCleanupGuard {
        req: Option<PathBuf>,
        tmp_res: Option<PathBuf>,
    }
    impl Drop for TmpCleanupGuard {
        fn drop(&mut self) {
            if let Some(p) = self.req.take() {
                let _ = std::fs::remove_file(p);
            }
            if let Some(p) = self.tmp_res.take() {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let _tmp_guard = TmpCleanupGuard {
        req: (use_bundle || !cacheable).then(|| req.clone()),
        tmp_res: (use_bundle && !cacheable).then(|| tmp_res.clone()),
    };
    write_atomic(&req, &bytes).map_err(|e| fail(format!("PRETRANS ERROR: request {}: {e}", req.display())))?;
    if cacheable {
        let line = format!("{}/{}/{key}\n", dir.file_name().and_then(|n| n.to_str()).unwrap_or_default(), &key[..2]);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(root.join("requests.log")) {
            let _ = f.write_all(line.as_bytes());
        }
    }
    let started = std::time::Instant::now();
    let what = format!("{} (request {})", envelope.request.name(), req.display());
    let read_fresh = || -> std::result::Result<Response, String> {
        let b: Arc<[u8]> = if !cacheable && use_bundle {
            std::fs::read(&tmp_res).map(Arc::from).map_err(|e| format!("temp result {}: {e}", tmp_res.display()))?
        } else {
            read_cached_result_bytes_shared(&dir, &key, &res).map_err(|e| format!("result {}: {e}", res.display()))?
        };
        serde_json::from_slice::<Response>(&b).map_err(|e| format!("result {}: {e}", res.display()))
    };
    let cleanup = |is_void: bool| {
        if is_void || !cacheable {
            remove_result_files(&res);
            let _ = std::fs::remove_file(&tmp_res);
            let _ = std::fs::remove_file(&req);
        } else if use_bundle || compress_on() {
            let _ = std::fs::remove_file(&req);
        }
    };
    // A worker process first; its failure leaves no result and the process run below reports it.
    if serve::on() {
        match serve::run(&t.exe, &root, &req) {
            serve::Outcome::OkNull => {
                cleanup(true);
                if std::env::var_os(LOG_ENV).is_some_and(|v| v == "1") {
                    eprintln!("PRETRANS {} {} {:.0} ms (worker, void)", envelope.request.name(), &key[..12], started.elapsed().as_secs_f64() * 1e3);
                }
                return Ok(Response::Ok(Value::Null));
            }
            serve::Outcome::Ok => {
                if let Ok(r) = read_fresh() {
                    cleanup(r.is_void_ok());
                    if std::env::var_os(LOG_ENV).is_some_and(|v| v == "1") {
                        eprintln!("PRETRANS {} {} {:.0} ms (worker)", envelope.request.name(), &key[..12], started.elapsed().as_secs_f64() * 1e3);
                    }
                    return Ok(r);
                }
            }
            serve::Outcome::Failed => {}
        }
    }
    if !req.exists() {
        write_atomic(&req, &bytes).map_err(|e| fail(format!("PRETRANS ERROR: request {}: {e}", req.display())))?;
    }
    let out = request_command(&t.exe)
        .arg("run")
        .arg(&root)
        .arg(&req)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| fail(failure_block(Some(&t.exe), &what, Failure::Start(&e), "")))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let _ = std::fs::remove_file(&req);
        return Err(fail(failure_block(Some(&t.exe), &what, Failure::Exit(out.status), &stderr)));
    }
    // The translator's own warnings (for example MapStandard1129) still reach this console.
    eprint!("{stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.lines().any(|l| l.trim() == VOID_OK_SENTINEL) {
        cleanup(true);
        if std::env::var_os(LOG_ENV).is_some_and(|v| v == "1") {
            eprintln!("PRETRANS {} {} {:.0} ms (void)", envelope.request.name(), &key[..12], started.elapsed().as_secs_f64() * 1e3);
        }
        return Ok(Response::Ok(Value::Null));
    }
    let r = read_fresh().map_err(|m| fail(failure_block(Some(&t.exe), &what, Failure::Result(&m), &stderr)))?;
    cleanup(r.is_void_ok());
    if std::env::var_os(LOG_ENV).is_some_and(|v| v == "1") {
        eprintln!("PRETRANS {} {} {:.0} ms", envelope.request.name(), &key[..12], started.elapsed().as_secs_f64() * 1e3);
    }
    Ok(r)
}

/// Decodes an `Ok` value into `T` and refuses a value that does not re-serialize to the same JSON
/// (a schema difference between this crate and the translator is an error, never silent).
pub fn decode<T: DeserializeOwned + Serialize>(name: &str, v: Value) -> std::result::Result<T, String> {
    let t: T = serde_json::from_value(v.clone()).map_err(|e| format!("PRETRANS ERROR: {name} result form: {e}"))?;
    let back = serde_json::to_value(&t).map_err(|e| format!("PRETRANS ERROR: {name} result form: {e}"))?;
    if back != v {
        return Err(format!("PRETRANS ERROR: {name} result does not re-serialize to the translator's JSON (schema drift)"));
    }
    Ok(t)
}

/// One call with the function's error mapped by `err` and a transport error by `transport`.
pub fn call<T: DeserializeOwned + Serialize, E>(request: Request, err: impl FnOnce(WireError) -> E, transport: impl FnOnce(String) -> E) -> std::result::Result<T, E> {
    let name = request.name();
    match call_raw(request) {
        Ok(Response::Ok(v)) => decode(name, v).map_err(|m| {
            report(&m);
            transport(m)
        }),
        Ok(Response::Err(e)) => Err(err(e)),
        Err(m) => Err(transport(m)),
    }
}
/// A call of a function that returns the crate `Error`.
pub fn call_e<T: DeserializeOwned + Serialize>(request: Request) -> crate::Result<T> {
    call(request, WireError::into_error, Error::Io)
}
pub fn call_s<T: DeserializeOwned + Serialize>(request: Request) -> std::result::Result<T, String> {
    call(request, WireError::into_message, |m| m)
}
pub fn call_shader<T: DeserializeOwned + Serialize>(request: Request) -> std::result::Result<T, d2r_shader::ShaderError> {
    call(request, WireError::into_shader, |m| d2r_shader::ShaderError::Io(std::io::Error::other(m)))
}
pub(crate) fn src(s: &SourceShader) -> crate::Result<WireSource> {
    wire_source(s).map_err(Error::Io)
}

/// The translator identity (one call per process; cached like every request).
pub fn identity() -> crate::Result<Arc<TranslatorIdentity>> {
    static ID: OnceLock<std::result::Result<Arc<TranslatorIdentity>, Error>> = OnceLock::new();
    ID.get_or_init(|| {
        let id: TranslatorIdentity = call_e(Request::Identity)?;
        if id.adapter_revision != crate::ADAPTER_REVISION || id.compute_revision != crate::COMPUTE_REVISION {
            let m = format!("PRETRANS ERROR: translator adapter {} / compute {} differ from this viewer's {} / {}", id.adapter_revision, id.compute_revision, crate::ADAPTER_REVISION, crate::COMPUTE_REVISION);
            report(&m);
            return Err(Error::Io(m));
        }
        Ok(Arc::new(id))
    })
    .clone()
}

/// No hashing of data at load time or at runtime: a prepared artifact carries its own process-local
/// validation mark (`cache.rs`: [`crate::cache`] marks), set when a translator preparation returns it
/// (the translator validated it before answering) or when `validate_artifact` passed. It replaces the
/// set keyed by the SHA-256 of `kind:` + the artifact JSON and its `bundle.idx` persistence. A
/// deserialized artifact is unmarked: a cache that loads one relies on the mark it wrote when it stored
/// the artifact (store-time validation) or validates it again through the translator (a miss path; the
/// temporary blob is named by its SHA-256 there).
pub(crate) fn mark_validated_shader(p: &crate::PreparedShader) {
    p.mark_validated();
}

pub(crate) fn mark_validated_graphics(p: &crate::PreparedGraphics) {
    p.mark_validated();
}

/// Writes an ephemeral validation blob only when not already in `blobs/`, and removes it on drop
/// so `ValidateShader`/`ValidateGraphics`/`TerrainValidatePrefix` never leave permanent multi-MB
/// validation artifacts in `blobs/`.
///
/// Reference-counted per SHA across concurrent threads so Thread A never
/// removes `blobs/<sha>` while Thread B's translator worker is still reading it (`os error 2`).
pub(crate) fn with_temp_blob<T>(
    bytes: &[u8],
    f: impl FnOnce(String) -> T,
) -> std::result::Result<T, String> {
    with_temp_blob_in(&cache_root(), bytes, f)
}

fn with_temp_blob_in<T>(
    root: &Path,
    bytes: &[u8],
    f: impl FnOnce(String) -> T,
) -> std::result::Result<T, String> {
    static REFS: OnceLock<Mutex<std::collections::HashMap<PathBuf, (usize, bool)>>> = OnceLock::new();
    let refs = REFS.get_or_init(Default::default);
    let sha = sha256(bytes);
    let path = blob_path(root, &sha);
    {
        let mut guard = refs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((count, _)) = guard.get_mut(&path) {
            *count += 1;
            if !path.exists() {
                write_atomic(&path, bytes).map_err(|e| format!("PRETRANS ERROR: blob {}: {e}", path.display()))?;
            }
        } else {
            let existed = path.exists();
            if !existed {
                write_atomic(&path, bytes).map_err(|e| format!("PRETRANS ERROR: blob {}: {e}", path.display()))?;
            }
            guard.insert(path.clone(), (1, !existed));
        }
    }
    struct TempBlobGuard<'a> {
        refs: &'a Mutex<std::collections::HashMap<PathBuf, (usize, bool)>>,
        path: PathBuf,
    }
    impl Drop for TempBlobGuard<'_> {
        fn drop(&mut self) {
            let mut guard = self.refs.lock().unwrap_or_else(|e| e.into_inner());
            let remove = if let Some((count, should_remove)) = guard.get_mut(&self.path) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    let sr = *should_remove;
                    guard.remove(&self.path);
                    sr
                } else {
                    false
                }
            } else {
                false
            };
            if remove {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
    let _guard = TempBlobGuard { refs, path };
    Ok(f(sha))
}

// A marked artifact is answered without a hash or a translator call; an unmarked one
// is validated by the translator (its JSON is built and named by its SHA-256 only for that call).
pub(crate) fn validate_shader(p: &crate::PreparedShader) -> crate::Result<()> {
    if p.validated() {
        return Ok(());
    }
    let bytes = serde_json::to_vec(p)?;
    let r = with_temp_blob(&bytes, |artifact| call_e(Request::ValidateShader { artifact }))
        .map_err(Error::Io)?;
    if r.is_ok() {
        p.mark_validated();
    }
    r
}
pub(crate) fn validate_graphics(p: &crate::PreparedGraphics) -> crate::Result<()> {
    if p.validated() {
        return Ok(());
    }
    let bytes = serde_json::to_vec(p)?;
    let r = with_temp_blob(&bytes, |artifact| call_e(Request::ValidateGraphics { artifact }))
        .map_err(Error::Io)?;
    if r.is_ok() {
        p.mark_validated();
    }
    r
}

/// Validation marks live in the value: no hash, not serialized, a changed graphics
/// clone loses its seal, a deserialized artifact starts unmarked.
#[cfg(test)]
mod validation_mark_tests {
    use super::*;

    fn shader_json(tag: u32) -> Value {
        let h = |c: char| c.to_string().repeat(64);
        serde_json::json!({
            "identity": {
                "schema": "s", "source": {"path": "a/b.dat", "resource_sha256": h('a'), "resource_bytes": 4096, "offset": 0,
                    "byte_count": 64, "dxbc_sha256": h('b'), "stage": if tag % 2 == 0 { "vertex" } else { "fragment" }},
                "adapter_revision": "r", "dependency_lock_sha256": h('c'), "build_identity_qualification": "q",
                "consumed_build_identity_sha256": h('d'), "iridia_version": "1", "decoder_version": "1",
                "iridia_naga_version": "1", "stock_naga_version": "1", "program_version": 1, "lifter_version": 1,
                "precision_receipt_revision": 1, "precision_policy_revision": 1, "passes": {"p": 1},
                "caller_contract_sha256": h('e'), "linked_interface_sha256": h('f'), "target_capabilities_sha256": h('1'),
                "manifest_sha256": h('2'), "payload_kind": "wgsl", "payload_sha256": h('3'), "payload_bytes_sha256": h('4')
            },
            "caller_contract": {"tag": tag}, "linked_interface": {}, "target_capabilities": {}, "manifest": {"entry_point": "main"},
            "payload": {"kind": "Wgsl", "text": format!("fn main() {{}} // {tag}\n").repeat(50)}
        })
    }

    fn graphics_json(v: u32, f: u32) -> Value {
        serde_json::json!({
            "schema": crate::cache::GRAPHICS_SCHEMA, "profile": "p", "requires_host_profile_admission": false,
            "vertex": shader_json(v), "fragment": shader_json(f),
            "linkage": {"revision": "r", "topology": "triangle-list", "consumed": [], "padding_allowed": false, "emitted_notes": []}
        })
    }

    #[test]
    fn shader_mark_is_process_local_and_not_serialized() {
        let p: crate::PreparedShader = serde_json::from_value(shader_json(0)).expect("shader form");
        let before = serde_json::to_vec(&p).unwrap();
        let debug = format!("{p:?}");
        assert!(!p.validated(), "a deserialized artifact starts unmarked");
        mark_validated_shader(&p);
        assert!(p.validated());
        // A marked artifact validates without a translator (no hash, no call).
        assert!(p.validate_artifact().is_ok());
        assert_eq!(serde_json::to_vec(&p).unwrap(), before, "the mark is not serialized");
        assert_eq!(format!("{p:?}"), debug, "the mark is not printed");
        assert!(!debug.contains("mark"));
        let c = p.clone();
        assert!(c.validated(), "a clone (same content) keeps the mark");
        let back: crate::PreparedShader = serde_json::from_slice(&before).unwrap();
        assert!(!back.validated(), "a round trip through bytes drops the mark");
        assert_eq!(back, p, "equality ignores the mark");
        assert_eq!(p.mark_validated(), c.mark_validated(), "marking again keeps the id");
    }

    #[test]
    fn a_changed_graphics_clone_loses_its_seal() {
        let g: crate::PreparedGraphics = serde_json::from_value(graphics_json(0, 1)).expect("graphics form");
        let before = serde_json::to_vec(&g).unwrap();
        assert!(!g.validated());
        assert!(!g.vertex.validated());
        mark_validated_graphics(&g);
        assert!(g.validated());
        assert!(g.validate_artifact().is_ok(), "sealed: no translator call");
        assert!(g.vertex.validated() && g.fragment.validated(), "its shaders are marked with it");
        assert_eq!(serde_json::to_vec(&g).unwrap(), before, "the seal is not serialized");
        assert!(!format!("{g:?}").contains("mark"));
        assert!(g.clone().validated(), "an unchanged clone keeps the seal");
        let mut changed = g.clone();
        changed.profile = "foreign".into();
        assert!(!changed.validated(), "another profile is validated again");
        let mut changed = g.clone();
        changed.requires_host_profile_admission = true;
        assert!(!changed.validated());
        let mut changed = g.clone();
        changed.schema.push('x');
        assert!(!changed.validated());
        // Another shader, even a validated one with the same serde form, breaks the seal.
        let other: crate::PreparedGraphics = serde_json::from_value(graphics_json(0, 1)).unwrap();
        mark_validated_graphics(&other);
        let mut changed = g.clone();
        changed.vertex = other.vertex.clone();
        assert!(!changed.validated(), "a swapped vertex shader");
        let mut changed = g.clone();
        changed.fragment = serde_json::from_value(shader_json(1)).unwrap();
        assert!(!changed.validated(), "an unmarked fragment shader");
        // Re-sealing after a change covers the changed value only.
        let mut changed = g.clone();
        changed.profile = "q".into();
        mark_validated_graphics(&changed);
        assert!(changed.validated() && g.validated());
        let back: crate::PreparedGraphics = serde_json::from_slice(&before).unwrap();
        assert!(!back.validated(), "a deserialized artifact starts unsealed");
        assert_eq!(back, g, "equality ignores the seal");
    }
}

// ------------------------------------------------------------------------------ request locks --

/// A lock older than this is taken over: only a backstop for lock files that outlive their holder
/// (older translator builds, systems without delete-on-close).
pub const STALE_LOCK_SECONDS: u64 = 300;
pub fn lock_path(res: &Path) -> PathBuf {
    res.with_extension("lock")
}
/// Creates the lock file of one request (create-new). On Windows the handle is opened with
/// `FILE_FLAG_DELETE_ON_CLOSE`: the file disappears with its holder, also when the holder process
/// crashes or is stopped, so a stopped warm-up leaves no lock behind.
fn create_lock(path: &Path) -> std::io::Result<std::fs::File> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const DELETE: u32 = 0x0001_0000;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_DELETE: u32 = 0x4;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        o.access_mode(GENERIC_WRITE | DELETE).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
    }
    let mut f = o.open(path)?;
    let _ = write!(f, "{}", std::process::id());
    Ok(f)
}
/// The lock of one request (`<key>.res.lock`), removed on drop (Windows: when its handle closes).
pub struct Lock(PathBuf, Option<std::fs::File>);
pub enum Taken {
    Owned(Lock),
    /// Another holder wrote the result meanwhile (its shared bytes).
    Written(Arc<[u8]>),
}
impl Lock {
    /// Waits until this caller holds the request's lock or its result exists (bundle or legacy).
    pub fn take_cached(dir: &Path, key: &str, res: &Path, lock_file: &Path) -> Taken {
        let path = lock_file.to_path_buf();
        loop {
            if let Ok(b) = read_cached_result_bytes_shared(dir, key, res) {
                return Taken::Written(b);
            }
            match create_lock(&path) {
                Ok(f) => {
                    let lock = Lock(path.clone(), Some(f));
                    if let Ok(b) = read_cached_result_bytes_shared(dir, key, res) {
                        return Taken::Written(b);
                    }
                    return Taken::Owned(lock);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || e.raw_os_error() == Some(5) => {
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age.as_secs() > STALE_LOCK_SECONDS);
                    if stale {
                        report(&format!("PRETRANS WARN: stale request lock {} taken over", path.display()));
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(_) => return Taken::Owned(Lock(PathBuf::new(), None)),
            }
        }
    }

    /// Waits until this caller holds the request's lock or its result exists.
    pub fn take(res: &Path) -> Taken {
        let path = lock_path(res);
        loop {
            if let Ok(b) = read_result_bytes(res) {
                return Taken::Written(Arc::from(b));
            }
            match create_lock(&path) {
                Ok(f) => {
                    let lock = Lock(path.clone(), Some(f));
                    // The holder may have finished between the result check and the lock.
                    if let Ok(b) = read_result_bytes(res) {
                        return Taken::Written(Arc::from(b));
                    }
                    return Taken::Owned(lock);
                }
                // Access denied (5): the file is delete-pending, its holder is releasing it.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || e.raw_os_error() == Some(5) => {
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age.as_secs() > STALE_LOCK_SECONDS);
                    if stale {
                        report(&format!("PRETRANS WARN: stale request lock {} taken over", path.display()));
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                // No lock possible (read-only folder): translate without one.
                Err(_) => return Taken::Owned(Lock(PathBuf::new(), None)),
            }
        }
    }
    /// Non-blocking: `None` when another holder has the lock or the result exists.
    pub fn try_take(res: &Path) -> Option<Lock> {
        if result_exists(res) {
            return None;
        }
        let path = lock_path(res);
        let lock = Lock(path.clone(), Some(create_lock(&path).ok()?));
        if result_exists(res) {
            return None;
        }
        Some(lock)
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let delete_on_close = cfg!(windows) && self.1.is_some();
        drop(self.1.take());
        if !delete_on_close && !self.0.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

// ---------------------------------------------------------------------------- failure text --

/// What went wrong with the translator program (see [`failure_block`]).
pub enum Failure<'a> {
    NotFound(&'a [PathBuf]),
    Read(&'a std::io::Error),
    Start(&'a std::io::Error),
    Exit(std::process::ExitStatus),
    Result(&'a str),
}
/// Lines of translator stderr shown in a failure block.
pub const STDERR_LINES: usize = 12;

/// The exit of a failed run in words, and whether it was a crash or panic.
pub fn exit_text(status: std::process::ExitStatus) -> (String, bool) {
    let Some(code) = status.code() else { return (format!("ended by a signal ({status})"), true) };
    let u = code as u32;
    if u >= 0xC000_0000 {
        let name = match u {
            0xC000_0005 => " (access violation)",
            0xC000_00FD => " (stack overflow)",
            0xC000_0409 => " (fail-fast / abort)",
            0xC000_0374 => " (heap corruption)",
            0xC000_0017 => " (out of memory)",
            0xC000_013A => " (stopped with Ctrl+C)",
            0xC000_0142 => " (DLL initialisation failed)",
            _ => "",
        };
        return (format!("crashed with status 0x{u:08X}{name}"), true);
    }
    match code {
        2 => (format!("exit code {code} (the translator refused the request; its message is below)"), false),
        101 => (format!("exit code {code} (a panic in the translator)"), true),
        _ => (format!("exit code {code}"), false),
    }
}
fn os_hint(e: &std::io::Error) -> Option<&'static str> {
    match e.raw_os_error() {
        // Access denied, virus infected / deleted, blocked by group policy, application control.
        Some(5 | 225 | 226 | 1260 | 4551 | 4556) => Some(
            "Windows refused the file. Antivirus software or an application-control policy (Defender, Smart App Control) may block it: allow dxbc-shader-translator.exe or restore it from quarantine.",
        ),
        Some(193 | 216 | 1392) => Some("The file is not a valid Windows program (damaged or incomplete): extract the zip again."),
        Some(2 | 3) => Some("The file is gone (an antivirus quarantine removes files): restore it or extract the zip again."),
        _ => None,
    }
}
/// One readable console block for the user: the program path(s), the call, what happened, the
/// first stderr lines and a hint. The first line starts with `PRETRANS ERROR`, the others
/// with two spaces.
pub fn failure_block(exe: Option<&Path>, call: &str, failure: Failure<'_>, stderr: &str) -> String {
    let mut s = String::from("PRETRANS ERROR: shader translation failed\n");
    match (&failure, exe) {
        (Failure::NotFound(tried), _) => {
            s += "  translator: not found; tried\n";
            for p in tried.iter() {
                s += &format!("    {}\n", p.display());
            }
        }
        (_, Some(e)) => s += &format!("  translator: {}\n", e.display()),
        (_, None) => {}
    }
    s += &format!("  call:       {call}\n");
    let (problem, hint) = match &failure {
        Failure::NotFound(_) => (
            format!("{} is missing", translator_file_name()),
            Some(format!("Put {} from the same zip next to the viewer, or set {TRANSLATOR_ENV}=<path>. There is no built-in fallback.", translator_file_name())),
        ),
        Failure::Read(e) => (format!("the program file cannot be read: {e}"), os_hint(e).map(str::to_owned)),
        Failure::Start(e) => (format!("the program did not start: {e}"), os_hint(e).map(str::to_owned)),
        Failure::Exit(st) => {
            let (t, crash) = exit_text(*st);
            (t, crash.then(|| "The translator crashed: please send this whole block.".to_owned()))
        }
        Failure::Result(m) => (format!("no usable result: {m}"), None),
    };
    s += &format!("  problem:    {problem}\n");
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
    if !lines.is_empty() {
        s += &format!("  stderr ({} of {} lines):\n", lines.len().min(STDERR_LINES), lines.len());
        for l in lines.iter().take(STDERR_LINES) {
            s += &format!("    {l}\n");
        }
    } else if matches!(failure, Failure::Exit(_)) {
        s += "  stderr:     (empty)\n";
    }
    if let Some(h) = hint {
        s += &format!("  hint:       {h}\n");
    }
    s.pop();
    s
}

// ------------------------------------------------------------------------ request priority --

thread_local! {
    static BACKGROUND_REQUESTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the calling thread's requests as background work: each translator process that a
/// request of this thread starts runs at below-normal priority (Windows priority class; no effect
/// elsewhere). For threads whose results are not waited on yet, such as a background pair conversion,
/// its late pairs and their prefetch. Thread-local: threads the caller starts
/// do not inherit it; each calls this itself. Cache hits and lock waits start no process and are
/// unaffected. No output byte depends on it.
pub fn set_background_requests(on: bool) {
    BACKGROUND_REQUESTS.with(|b| b.set(on));
}

/// Whether requests of the calling thread start their translator process at below-normal priority.
pub fn background_requests() -> bool {
    BACKGROUND_REQUESTS.with(|b| b.get())
}

/// The command of one translator request process, at below-normal priority when the calling
/// thread made its requests background work ([`set_background_requests`]).
fn request_command(exe: &Path) -> std::process::Command {
    output_not_inherited();
    let mut cmd = std::process::Command::new(exe);
    if background_requests() {
        below_normal(&mut cmd);
    } else {
        own_class(&mut cmd);
    }
    cmd
}

/// The class an ordinary translator process starts in, from the caller's own class: the caller's when that is above
/// normal or high, else none (the system's default). Windows hands only the idle and the below-normal
/// class down to a child; the child of a raised window started normal and took its turn behind every other normal
/// process of the host, while the window's threads waited for its answers (first answers 2.7 s each beside other
/// compiles, 0.2 s on a quiet host: GPU result).
fn raised_class(own: u32) -> Option<u32> {
    const HIGH_PRIORITY_CLASS: u32 = 0x0000_0080;
    const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
    (own == HIGH_PRIORITY_CLASS || own == ABOVE_NORMAL_PRIORITY_CLASS).then_some(own)
}

/// Starts the process in the caller's own priority class when that is above normal or high (Windows only).
fn own_class(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn GetPriorityClass(process: *mut core::ffi::c_void) -> u32;
        }
        // SAFETY: the pseudo handle of the current process is always valid; the call only reads its class.
        if let Some(class) = raised_class(unsafe { GetPriorityClass(GetCurrentProcess()) }) {
            cmd.creation_flags(class);
        }
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Starts the process in the below-normal priority class (Windows only).
fn below_normal(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Makes this process's standard handles non-inheritable (Windows), once, before it starts a translator process.
/// A launcher that reads this process's output through pipes hands them over as inheritable handles, and every
/// process this one starts (std starts them with handle inheritance) receives each inheritable handle of this
/// process, whatever stdio it was given. A translator worker that outlived this process then held the launcher's
/// pipes open, and the launcher waited for it. A child that should write to this process's output still does:
/// `Stdio::inherit` hands it a duplicate made for that child.
fn output_not_inherited() {
    #[cfg(windows)]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
                fn SetHandleInformation(handle: *mut core::ffi::c_void, mask: u32, flags: u32) -> i32;
            }
            const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
            const STD_INPUT_HANDLE: u32 = -10i32 as u32;
            const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
            const STD_ERROR_HANDLE: u32 = -12i32 as u32;
            for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                // SAFETY: GetStdHandle only reads the process parameters; a null or invalid result is skipped, and
                // SetHandleInformation on a valid handle changes only its inheritance flag.
                let handle = unsafe { GetStdHandle(which) };
                if !handle.is_null() && handle as isize != -1 {
                    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
                }
            }
        });
    }
}

/// Starts a long-lived translator process (a serve worker, the warm-up) that holds no handle of this process's
/// output: its standard error comes through a pipe of its own and is copied to this process's standard error
/// ([`forward_stderr`]); `stdout` is piped for a serve worker (its answers) and null for the warm-up. So no
/// launcher waits on a worker that outlives this process.
fn spawn_worker(cmd: &mut std::process::Command, stdout: std::process::Stdio) -> std::io::Result<(std::process::Child, Option<std::thread::JoinHandle<()>>)> {
    output_not_inherited();
    let mut child = cmd.stdout(stdout).stderr(std::process::Stdio::piped()).spawn()?;
    let forward = forward_stderr(&mut child);
    Ok((child, forward))
}

/// Copies the child's standard error, line by line, to this process's standard error on a thread of its own, until
/// the child closes it. Write errors are ignored (this process's own output may be gone).
fn forward_stderr(child: &mut std::process::Child) -> Option<std::thread::JoinHandle<()>> {
    let stderr = child.stderr.take()?;
    std::thread::Builder::new()
        .name("translator-stderr".into())
        .stack_size(64 * 1024)
        .spawn(move || {
            use std::io::{BufRead, Write};
            let mut reader = std::io::BufReader::new(stderr);
            let mut line = Vec::new();
            while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                let _ = std::io::stderr().lock().write_all(&line);
                line.clear();
            }
        })
        .ok()
}

/// Background shader warm-up runs at `IDLE_PRIORITY_CLASS` (`0x0040`) so it never starves
/// loading screens or live gameplay frames when translating stale requests (`D2R_PRETRANS_WARM_IDLE=0`: below normal).
fn warm_priority(cmd: &mut std::process::Command) {
    if std::env::var_os("D2R_PRETRANS_WARM_IDLE").is_some_and(|v| v == "0") {
        below_normal(cmd);
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x0000_0040;
        cmd.creation_flags(IDLE_PRIORITY_CLASS);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

// ------------------------------------------------------------------------------- serve --

/// `D2R_TRANSLATOR_SERVE=0`: one translator process per request, as before.
pub const SERVE_ENV: &str = "D2R_TRANSLATOR_SERVE";
/// Optional cap on persistent translator workers (`1..=32`; default `min(cpus, 8)`).
pub const SERVE_WORKERS_ENV: &str = "D2R_TRANSLATOR_WORKERS";
/// Optional idle timeout in seconds (`0` = persistent for process lifetime).
pub const SERVE_IDLE_SECS_ENV: &str = "D2R_TRANSLATOR_IDLE_SECS";
/// The translator's worker mode: `serve <cache root>`.
pub const SERVE_ARG: &str = "serve";
/// The first word of a worker's answer line, before `ok` or `err`.
pub const SERVE_ANSWER: &str = "serve-answer";

/// Drains and reaps persistent `dxbc-shader-translator serve` workers cleanly.
pub fn shutdown_workers() {
    serve::shutdown_workers();
}

mod serve {
    use std::ffi::OsStr;
    use std::io::{BufRead, BufReader, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::sync::{Condvar, Mutex, Once, OnceLock};
    use std::time::{Duration, Instant};

    const CLOSE_GRACE_MS: u64 = 300;
    const ATEXIT_GRACE_MS: u64 = 150;
    const BUSY_WAIT_MS: u64 = 500;

    pub(super) fn parse_worker_cap(raw: Option<&OsStr>, cpus: usize) -> usize {
        if let Some(n) = raw.and_then(|v| v.to_str()).and_then(|s| s.trim().parse::<usize>().ok()) {
            return n.clamp(1, 32);
        }
        cpus.clamp(1, 8)
    }

    pub(super) fn parse_idle_secs(raw: Option<&OsStr>) -> u64 {
        raw.and_then(|v| v.to_str())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
    }

    #[inline]
    fn effective_background(background: bool) -> bool {
        cfg!(windows) && background
    }

    struct Worker {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
        exe: PathBuf,
        root: PathBuf,
        generation: u64,
        idle_since: Instant,
        served: u32,
        start_ms: f64,
    }

    #[derive(Default)]
    struct State {
        fg_idle: Vec<Worker>,
        bg_idle: Vec<Worker>,
        fg_live: usize,
        bg_live: usize,
        started: u32,
        served: u64,
        start_ms: [f64; 2],
        first_ms: [f64; 2],
        reaper_started: bool,
        shutdown_waiters: usize,
        generation: u64,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum SpawnAction {
        Wait,
        GrowOwn,
        EvictFg,
        EvictBg,
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan_spawn(
        bg: bool,
        cap: usize,
        bg_cap: usize,
        fg_live: usize,
        bg_live: usize,
        fg_idle: usize,
        bg_idle: usize,
        require_fresh: bool,
    ) -> SpawnAction {
        let total_live = fg_live + bg_live;
        if !bg {
            if total_live < cap {
                SpawnAction::GrowOwn
            } else if bg_idle > 0 {
                SpawnAction::EvictBg
            } else if require_fresh && fg_idle > 0 {
                SpawnAction::EvictFg
            } else {
                SpawnAction::Wait
            }
        } else if bg_live < bg_cap && total_live < cap {
            SpawnAction::GrowOwn
        } else if require_fresh && bg_idle > 0 {
            SpawnAction::EvictBg
        } else if bg_live < bg_cap && fg_idle > 0 {
            SpawnAction::EvictFg
        } else {
            SpawnAction::Wait
        }
    }

    pub(super) struct Pool {
        state: Mutex<State>,
        freed: Condvar,
        cap: usize,
        idle_secs: u64,
    }

    impl Pool {
        pub(super) fn new(cap: usize, idle_secs: u64) -> Self {
            Self {
                state: Mutex::new(State::default()),
                freed: Condvar::new(),
                cap: cap.clamp(1, 32),
                idle_secs,
            }
        }

        pub(super) fn bg_cap(&self) -> usize {
            (self.cap / 2).clamp(1, 4).min(self.cap)
        }

        pub(super) fn counts(&self) -> (u32, u64, [f64; 2], [f64; 2]) {
            self.state
                .lock()
                .ok()
                .map_or((0, 0, [0.0; 2], [0.0; 2]), |s| (s.started, s.served, s.start_ms, s.first_ms))
        }

        #[cfg(test)]
        pub(super) fn live_count(&self) -> usize {
            self.state.lock().map_or(0, |s| s.fg_live + s.bg_live)
        }

        #[cfg(test)]
        pub(super) fn idle_count(&self) -> usize {
            self.state.lock().map_or(0, |s| s.fg_idle.len() + s.bg_idle.len())
        }
    }

    static POOL: OnceLock<Pool> = OnceLock::new();

    fn global_pool() -> &'static Pool {
        POOL.get_or_init(|| {
            let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
            let cap = parse_worker_cap(std::env::var_os(super::SERVE_WORKERS_ENV).as_deref(), cpus);
            let idle_secs = parse_idle_secs(std::env::var_os(super::SERVE_IDLE_SECS_ENV).as_deref());
            Pool::new(cap, idle_secs)
        })
    }

    pub(super) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| !std::env::var_os(super::SERVE_ENV).is_some_and(|v| v == "0"))
    }

    #[cfg(windows)]
    mod win_job {
        use core::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        use std::sync::Mutex;

        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

        #[repr(C)]
        #[derive(Default)]
        struct JobLimits {
            per_process_user_time: i64,
            per_job_user_time: i64,
            limit_flags: u32,
            minimum_working_set: usize,
            maximum_working_set: usize,
            active_process_limit: u32,
            affinity: usize,
            priority_class: u32,
            scheduling_class: u32,
            io: [u64; 6],
            process_memory_limit: usize,
            job_memory_limit: usize,
            peak_process_memory: usize,
            peak_job_memory: usize,
        }

        #[cfg(target_pointer_width = "64")]
        const _: () = assert!(std::mem::size_of::<JobLimits>() == 144);

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateJobObjectW(attributes: *mut c_void, name: *const u16) -> *mut c_void;
            fn SetInformationJobObject(job: *mut c_void, class: i32, info: *const c_void, size: u32) -> i32;
            fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }

        struct JobState {
            handle: *mut c_void,
            initialized: bool,
        }

        // SAFETY: Windows job object handles are process-wide and serialized by JOB.
        unsafe impl Send for JobState {}

        static JOB: Mutex<JobState> = Mutex::new(JobState {
            handle: std::ptr::null_mut(),
            initialized: false,
        });

        fn ensure_job_locked(state: &mut JobState) -> *mut c_void {
            if !state.initialized {
                state.initialized = true;
                // SAFETY: unnamed job object with verified JOBOBJECT_EXTENDED_LIMIT_INFORMATION layout.
                unsafe {
                    let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                    if !job.is_null() {
                        let limits = JobLimits {
                            limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                            ..Default::default()
                        };
                        if SetInformationJobObject(
                            job,
                            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                            (&raw const limits).cast(),
                            std::mem::size_of::<JobLimits>() as u32,
                        ) == 0
                        {
                            CloseHandle(job);
                        } else {
                            state.handle = job;
                        }
                    }
                }
            }
            state.handle
        }

        pub(super) fn assign(child: &std::process::Child) {
            let mut guard = JOB.lock().unwrap_or_else(|p| p.into_inner());
            let job = ensure_job_locked(&mut guard);
            if !job.is_null() {
                // Ignore failure on restricted nested-job hosts; hold JOB so close_for_atexit cannot race.
                unsafe {
                    let _ = AssignProcessToJobObject(job, child.as_raw_handle().cast());
                }
            }
        }

        pub(super) fn close_for_atexit() {
            // Skip CloseHandle if contended; ExitProcess closes the handle after stopping threads.
            if let Ok(mut guard) = JOB.try_lock() {
                guard.initialized = true;
                let job = std::mem::replace(&mut guard.handle, std::ptr::null_mut());
                if !job.is_null() {
                    // SAFETY: exclusive access under JOB mutex; closing terminates bound workers.
                    unsafe {
                        let _ = CloseHandle(job);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn spawn_serve_child(cmd: Command) -> std::io::Result<Child> {
        use std::os::unix::process::CommandExt;
        use std::sync::mpsc;

        const PR_SET_PDEATHSIG: core::ffi::c_int = 1;
        const SIGTERM: core::ffi::c_ulong = 15;

        unsafe extern "C" {
            fn prctl(option: core::ffi::c_int, ...) -> core::ffi::c_int;
            fn getpid() -> core::ffi::c_int;
            fn getppid() -> core::ffi::c_int;
            fn _exit(status: core::ffi::c_int) -> !;
        }

        type SpawnReq = (Command, mpsc::SyncSender<std::io::Result<Child>>);
        static SPAWNER: OnceLock<mpsc::Sender<SpawnReq>> = OnceLock::new();
        let tx = SPAWNER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<SpawnReq>();
            // Dedicated process-lifetime thread so PR_SET_PDEATHSIG ignores transient caller thread exits.
            let _ = std::thread::Builder::new()
                .name("translator-spawner".into())
                .spawn(move || {
                    // SAFETY: getpid returns this process's TGID.
                    let parent_pid = unsafe { getpid() };
                    while let Ok((mut cmd, reply)) = rx.recv() {
                        // SAFETY: pre_exec only invokes async-signal-safe syscalls.
                        unsafe {
                            cmd.pre_exec(move || {
                                if prctl(PR_SET_PDEATHSIG, SIGTERM, 0 as core::ffi::c_ulong, 0 as core::ffi::c_ulong, 0 as core::ffi::c_ulong) == 0
                                    && getppid() != parent_pid
                                {
                                    _exit(1);
                                }
                                Ok(())
                            });
                        }
                        let _ = reply.send(cmd.spawn());
                    }
                });
            tx
        });
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send((cmd, reply_tx))
            .map_err(|_| std::io::Error::other("translator spawner thread stopped"))?;
        reply_rx
            .recv()
            .map_err(|_| std::io::Error::other("translator spawner thread dropped reply"))?
    }

    #[cfg(not(target_os = "linux"))]
    fn spawn_serve_child(mut cmd: Command) -> std::io::Result<Child> {
        static SPAWN_LOCK: Mutex<()> = Mutex::new(());
        let _guard = SPAWN_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let child = cmd.spawn()?;
        #[cfg(windows)]
        win_job::assign(&child);
        Ok(child)
    }

    unsafe extern "C" fn atexit_shutdown() {
        let _ = std::panic::catch_unwind(|| {
            if let Some(pool) = POOL.get() {
                // Use try_lock in atexit: on Windows UCRT exit() runs atexit before ExitProcess stops other threads.
                if let Ok(mut state) = pool.state.try_lock() {
                    state.shutdown_waiters = state.shutdown_waiters.saturating_add(1);
                    state.generation = state.generation.wrapping_add(1);
                    let fg_n = state.fg_idle.len();
                    let bg_n = state.bg_idle.len();
                    let mut workers = std::mem::take(&mut state.fg_idle);
                    workers.append(&mut state.bg_idle);
                    state.fg_live = state.fg_live.saturating_sub(fg_n);
                    state.bg_live = state.bg_live.saturating_sub(bg_n);
                    drop(state);
                    close_workers_bounded(workers, Duration::from_millis(ATEXIT_GRACE_MS));
                }
            }
            #[cfg(windows)]
            win_job::close_for_atexit();
        });
    }

    fn register_atexit_once() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            unsafe extern "C" {
                fn atexit(cb: unsafe extern "C" fn()) -> core::ffi::c_int;
            }
            // SAFETY: atexit_shutdown is catch_unwind-guarded and never blocks on contended locks.
            unsafe { atexit(atexit_shutdown) };
        });
    }

    fn close_workers_bounded(workers: Vec<Worker>, timeout: Duration) {
        if workers.is_empty() {
            return;
        }
        let mut children: Vec<Child> = workers
            .into_iter()
            .map(|Worker { child, stdin, stdout, .. }| {
                drop(stdin);
                drop(stdout);
                child
            })
            .collect();
        let deadline = Instant::now() + timeout;
        let mut step_ms = 1u64;
        loop {
            children.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
            if children.is_empty() {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let wait = Duration::from_millis(step_ms).min(deadline.saturating_duration_since(now));
            std::thread::sleep(wait);
            step_ms = (step_ms * 2).min(10);
        }
        for c in &mut children {
            let _ = c.kill();
        }
        for mut c in children {
            let _ = c.wait();
        }
    }

    fn close_one_bounded(worker: Worker, timeout: Duration) {
        close_workers_bounded(vec![worker], timeout);
    }

    fn start(exe: &Path, root: &Path, background: bool, generation: u64) -> Option<Worker> {
        register_atexit_once();
        super::output_not_inherited();
        let mut cmd = Command::new(exe);
        if background {
            super::below_normal(&mut cmd);
        } else {
            super::own_class(&mut cmd);
        }
        cmd.arg(super::SERVE_ARG)
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let t = Instant::now();
        let mut child = spawn_serve_child(cmd).ok()?;
        let _forward = super::forward_stderr(&mut child);
        let start_ms = t.elapsed().as_secs_f64() * 1e3;
        match (child.stdin.take(), child.stdout.take()) {
            (Some(stdin), Some(stdout)) => Some(Worker {
                child,
                stdin,
                stdout: BufReader::new(stdout),
                exe: exe.to_path_buf(),
                root: root.to_path_buf(),
                generation,
                idle_since: Instant::now(),
                served: 0,
                start_ms,
            }),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                None
            }
        }
    }

    fn ensure_global_reaper(pool: &'static Pool) {
        if pool.idle_secs == 0 {
            return;
        }
        let should_spawn = match pool.state.lock() {
            Ok(mut state) => {
                if state.reaper_started {
                    false
                } else {
                    state.reaper_started = true;
                    true
                }
            }
            Err(_) => false,
        };
        if should_spawn {
            let idle_secs = pool.idle_secs;
            let _ = std::thread::Builder::new()
                .name("translator-idle".into())
                .spawn(move || close_idle(pool, idle_secs));
        }
    }

    fn take(pool: &Pool, exe: &Path, root: &Path, background: bool, require_fresh: bool) -> Option<Worker> {
        let bg = effective_background(background);
        let mut state = pool.state.lock().ok()?;
        loop {
            while state.shutdown_waiters > 0 {
                state = pool.freed.wait(state).ok()?;
            }
            let mut to_close = Vec::new();
            let cur_gen = state.generation;
            if !require_fresh {
                let st = &mut *state;
                let (idle, live) = if bg {
                    (&mut st.bg_idle, &mut st.bg_live)
                } else {
                    (&mut st.fg_idle, &mut st.fg_live)
                };
                while let Some(w) = idle.pop() {
                    if w.exe == exe && w.root == root && w.generation == cur_gen {
                        let notify = !to_close.is_empty();
                        drop(state);
                        if notify {
                            pool.freed.notify_all();
                        }
                        close_workers_bounded(to_close, Duration::from_millis(CLOSE_GRACE_MS));
                        return Some(w);
                    }
                    *live = live.saturating_sub(1);
                    to_close.push(w);
                }
            }
            let action = plan_spawn(
                bg,
                pool.cap,
                pool.bg_cap(),
                state.fg_live,
                state.bg_live,
                state.fg_idle.len(),
                state.bg_idle.len(),
                require_fresh,
            );
            let can_spawn = match action {
                SpawnAction::GrowOwn => {
                    if bg {
                        state.bg_live += 1;
                    } else {
                        state.fg_live += 1;
                    }
                    true
                }
                SpawnAction::EvictFg => {
                    if let Some(evicted) = state.fg_idle.pop() {
                        if bg {
                            state.fg_live = state.fg_live.saturating_sub(1);
                            state.bg_live += 1;
                        }
                        to_close.push(evicted);
                        true
                    } else {
                        false
                    }
                }
                SpawnAction::EvictBg => {
                    if let Some(evicted) = state.bg_idle.pop() {
                        if !bg {
                            state.bg_live = state.bg_live.saturating_sub(1);
                            state.fg_live += 1;
                        }
                        to_close.push(evicted);
                        true
                    } else {
                        false
                    }
                }
                SpawnAction::Wait => false,
            };
            if can_spawn {
                let spawn_gen = state.generation;
                let notify = !to_close.is_empty();
                drop(state);
                if notify {
                    pool.freed.notify_all();
                }
                close_workers_bounded(to_close, Duration::from_millis(CLOSE_GRACE_MS));
                let worker = start(exe, root, bg, spawn_gen);
                match worker {
                    Some(w) => {
                        let retire = match pool.state.lock() {
                            Ok(mut st) => {
                                if st.shutdown_waiters > 0 || w.generation != st.generation {
                                    true
                                } else {
                                    st.started += 1;
                                    false
                                }
                            }
                            Err(_) => true,
                        };
                        if retire {
                            // Reap before decrementing live so shutdown_pool never observes live == 0 early.
                            close_one_bounded(w, Duration::from_millis(CLOSE_GRACE_MS));
                            gone(pool, bg);
                            return None;
                        }
                        return Some(w);
                    }
                    None => {
                        gone(pool, bg);
                        return None;
                    }
                }
            }
            if !to_close.is_empty() {
                drop(state);
                pool.freed.notify_all();
                close_workers_bounded(to_close, Duration::from_millis(CLOSE_GRACE_MS));
                state = pool.state.lock().ok()?;
                continue;
            }
            state = pool.freed.wait(state).ok()?;
        }
    }

    fn gone(pool: &Pool, bg: bool) {
        if let Ok(mut state) = pool.state.lock() {
            if bg {
                state.bg_live = state.bg_live.saturating_sub(1);
            } else {
                state.fg_live = state.fg_live.saturating_sub(1);
            }
        }
        pool.freed.notify_all();
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Outcome {
        Ok,
        OkNull,
        Failed,
    }

    enum WorkerReply {
        Ok,
        OkNull,
        ErrAnswer,
        PipeBroken,
    }

    pub(super) fn run_on(pool: &Pool, exe: &Path, root: &Path, req: &Path, background: bool) -> Outcome {
        let Some(path) = req.to_str().filter(|p| !p.contains(['\n', '\r'])) else { return Outcome::Failed };
        let bg = effective_background(background);
        let mut retried = false;
        loop {
            let Some(mut worker) = take(pool, exe, root, background, retried) else { return Outcome::Failed };
            let asked_at = Instant::now();
            let asked = writeln!(worker.stdin, "{path}").and_then(|()| worker.stdin.flush()).is_ok();
            let mut reply = WorkerReply::PipeBroken;
            let mut line = String::new();
            while asked && {
                line.clear();
                worker.stdout.read_line(&mut line).is_ok_and(|n| n > 0)
            } {
                if let Some(answer) = line.trim().strip_prefix(super::SERVE_ANSWER) {
                    reply = match answer.trim() {
                        "ok" => WorkerReply::Ok,
                        a if a == super::SERVE_OK_NULL => WorkerReply::OkNull,
                        _ => WorkerReply::ErrAnswer,
                    };
                    break;
                }
            }
            match reply {
                WorkerReply::Ok | WorkerReply::OkNull => {
                    let outcome = if matches!(reply, WorkerReply::Ok) { Outcome::Ok } else { Outcome::OkNull };
                    let first = (worker.served == 0).then(|| asked_at.elapsed().as_secs_f64() * 1e3);
                    if let Some(first) = first.filter(|_| std::env::var_os(super::LOG_ENV).is_some_and(|v| v == "1")) {
                        eprintln!("PRETRANS serve new worker: process start {:.0} ms, first answer {first:.0} ms", worker.start_ms);
                    }
                    worker.idle_since = Instant::now();
                    worker.served += 1;
                    let mut to_close = None;
                    if let Ok(mut state) = pool.state.lock() {
                        state.served += 1;
                        if let Some(first) = first {
                            state.start_ms = [state.start_ms[0] + worker.start_ms, state.start_ms[1].max(worker.start_ms)];
                            state.first_ms = [state.first_ms[0] + first, state.first_ms[1].max(first)];
                        }
                        if state.shutdown_waiters > 0 || worker.generation != state.generation {
                            to_close = Some(worker);
                        } else if bg {
                            state.bg_idle.push(worker);
                        } else {
                            state.fg_idle.push(worker);
                        }
                    } else {
                        to_close = Some(worker);
                    }
                    if let Some(w) = to_close {
                        // Reap before decrementing live so shutdown_pool never observes live == 0 early.
                        close_one_bounded(w, Duration::from_millis(CLOSE_GRACE_MS));
                        gone(pool, bg);
                    } else {
                        pool.freed.notify_all();
                    }
                    return outcome;
                }
                WorkerReply::ErrAnswer | WorkerReply::PipeBroken => {
                    let was_reused = worker.served > 0;
                    let _ = worker.child.kill();
                    close_one_bounded(worker, Duration::from_millis(CLOSE_GRACE_MS));
                    gone(pool, bg);
                    if matches!(reply, WorkerReply::PipeBroken) && was_reused && !retried {
                        retried = true;
                        continue;
                    }
                    return Outcome::Failed;
                }
            }
        }
    }

    /// Runs the request file `req` on a persistent worker; `Failed` falls back to one-shot `run`.
    pub(super) fn run(exe: &Path, root: &Path, req: &Path) -> Outcome {
        let pool = global_pool();
        ensure_global_reaper(pool);
        run_on(pool, exe, root, req, super::background_requests())
    }

    struct ShutdownGuard<'a>(&'a Pool);

    impl Drop for ShutdownGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut state) = self.0.state.lock() {
                state.shutdown_waiters = state.shutdown_waiters.saturating_sub(1);
            }
            self.0.freed.notify_all();
        }
    }

    pub(super) fn shutdown_pool(pool: &Pool) {
        let (drained, fg_n, bg_n) = {
            let Ok(mut state) = pool.state.lock() else { return };
            state.shutdown_waiters = state.shutdown_waiters.saturating_add(1);
            state.generation = state.generation.wrapping_add(1);
            let fg_n = state.fg_idle.len();
            let bg_n = state.bg_idle.len();
            let mut workers = std::mem::take(&mut state.fg_idle);
            workers.append(&mut state.bg_idle);
            (workers, fg_n, bg_n)
        };
        let _guard = ShutdownGuard(pool);
        pool.freed.notify_all();
        if !drained.is_empty() {
            close_workers_bounded(drained, Duration::from_millis(CLOSE_GRACE_MS));
            if let Ok(mut state) = pool.state.lock() {
                state.fg_live = state.fg_live.saturating_sub(fg_n);
                state.bg_live = state.bg_live.saturating_sub(bg_n);
            }
            pool.freed.notify_all();
        }
        let deadline = Instant::now() + Duration::from_millis(BUSY_WAIT_MS);
        let Ok(mut state) = pool.state.lock() else { return };
        while state.fg_live > 0 || state.bg_live > 0 {
            let fg_n = state.fg_idle.len();
            let bg_n = state.bg_idle.len();
            if fg_n > 0 || bg_n > 0 {
                let mut late = std::mem::take(&mut state.fg_idle);
                late.append(&mut state.bg_idle);
                drop(state);
                close_workers_bounded(late, Duration::from_millis(CLOSE_GRACE_MS));
                state = match pool.state.lock() {
                    Ok(mut s) => {
                        s.fg_live = s.fg_live.saturating_sub(fg_n);
                        s.bg_live = s.bg_live.saturating_sub(bg_n);
                        s
                    }
                    Err(_) => return,
                };
                pool.freed.notify_all();
                continue;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let rem = deadline.saturating_duration_since(now);
            state = match pool.freed.wait_timeout(state, rem) {
                Ok((s, _)) => s,
                Err(_) => return,
            };
        }
    }

    pub(super) fn shutdown_workers() {
        if let Some(pool) = POOL.get() {
            shutdown_pool(pool);
        }
    }

    fn close_idle(pool: &'static Pool, idle_secs: u64) {
        let sleep_dur = Duration::from_secs(idle_secs.clamp(1, 2));
        loop {
            std::thread::sleep(sleep_dur);
            let (old, fg_n, bg_n) = {
                let Ok(mut state) = pool.state.lock() else { break };
                if state.shutdown_waiters > 0 {
                    continue;
                }
                let (fg_old, fg_keep): (Vec<_>, Vec<_>) = std::mem::take(&mut state.fg_idle)
                    .into_iter()
                    .partition(|w| w.idle_since.elapsed().as_secs() >= idle_secs);
                let fg_n = fg_old.len();
                state.fg_idle = fg_keep;
                let (bg_old, bg_keep): (Vec<_>, Vec<_>) = std::mem::take(&mut state.bg_idle)
                    .into_iter()
                    .partition(|w| w.idle_since.elapsed().as_secs() >= idle_secs);
                let bg_n = bg_old.len();
                state.bg_idle = bg_keep;
                let mut expired = fg_old;
                expired.extend(bg_old);
                (expired, fg_n, bg_n)
            };
            if !old.is_empty() {
                close_workers_bounded(old, Duration::from_millis(CLOSE_GRACE_MS));
                if let Ok(mut state) = pool.state.lock() {
                    state.fg_live = state.fg_live.saturating_sub(fg_n);
                    state.bg_live = state.bg_live.saturating_sub(bg_n);
                }
                pool.freed.notify_all();
            }
        }
    }

    pub(super) fn counts() -> (u32, u64, [f64; 2], [f64; 2]) {
        POOL.get().map_or((0, 0, [0.0; 2], [0.0; 2]), Pool::counts)
    }
}

// -------------------------------------------------------------------------------- prefetch --

/// `D2R_PRETRANS_PREFETCH=0`: [`in_order`] and [`call_many`] run their jobs one after another on
/// the calling thread, and [`prefetch`] starts nothing (the order of requests before this helper).
pub const PREFETCH_ENV: &str = "D2R_PRETRANS_PREFETCH";

/// Whether the prefetch helpers use worker threads ([`PREFETCH_ENV`]; default on).
pub fn prefetch_on() -> bool {
    std::env::var_os(PREFETCH_ENV).is_none_or(|v| v != "0")
}

/// How many jobs of one [`in_order`] call run at once: half the logical processors, 1 to 8.
pub fn prefetch_width() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 8)
}

/// One job of [`in_order`] / [`prefetch`]: the caller's preparation of one program (or pair), with
/// its translation requests in their own order.
pub type Job<'a, T> = Box<dyn FnOnce() -> T + Send + 'a>;

/// Runs `jobs` at the same time on up to [`prefetch_width`] threads and returns their results in the
/// order of `jobs`. Each job runs exactly once. The workers carry the calling thread's
/// [`background_requests`] setting. Requests are unchanged: the same keys, the same cache files
/// and the same per-request lock as [`call_raw`] from one thread, so a request two jobs share is
/// translated once. A panic in a job reaches the caller when all jobs have ended.
pub fn in_order<'a, T: Send>(jobs: Vec<Job<'a, T>>) -> Vec<T> {
    in_order_with(prefetch_on(), prefetch_width(), jobs)
}

fn in_order_with<'a, T: Send>(on: bool, width: usize, jobs: Vec<Job<'a, T>>) -> Vec<T> {
    let n = jobs.len();
    if !on || n <= 1 || width <= 1 {
        return jobs.into_iter().map(|job| job()).collect();
    }
    let background = background_requests();
    let queue = Mutex::new(jobs.into_iter().enumerate());
    let results: Mutex<Vec<Option<T>>> = Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..width.min(n) {
            s.spawn(|| {
                set_background_requests(background);
                loop {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                    let Some((i, job)) = next else { break };
                    let r = job();
                    results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
                }
            });
        }
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().map(|r| r.expect("every job ran")).collect()
}

/// [`call_raw`] for each request at the same time ([`in_order`]); the results in request order.
pub fn call_many(requests: Vec<Request>) -> Vec<std::result::Result<Response, String>> {
    in_order(requests.into_iter().map(|r| Box::new(move || call_raw(r)) as Job<'static, _>).collect())
}

/// Translations started ahead of their use ([`prefetch`]).
pub struct Prefetch {
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Prefetch {
    /// Waits until every job has ended. Dropping the handle does not wait.
    pub fn wait(mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Starts `jobs` on a background thread named `label` ([`in_order`] there) and returns at once.
/// For programs whose results a later serial step will ask for: the later call reads the cached
/// result, or waits on the request the prefetch is translating, instead of starting it then. The
/// results of the jobs are discarded; their errors come back again to the later call. Off
/// ([`PREFETCH_ENV`]=0): starts nothing.
pub fn prefetch(label: &str, jobs: Vec<Job<'static, ()>>) -> Prefetch {
    if !prefetch_on() || jobs.is_empty() {
        return Prefetch { thread: None };
    }
    let background = background_requests();
    let thread = std::thread::Builder::new()
        .name(label.to_owned())
        .spawn(move || {
            set_background_requests(background);
            in_order(jobs);
        })
        .map_err(|e| report(&format!("PRETRANS WARN: prefetch thread {label}: {e}")))
        .ok();
    Prefetch { thread }
}

// --------------------------------------------------------------------------------- warm-up --

pub const WARM_ENV: &str = "D2R_PRETRANS_WARM";
/// `warm <root> --until-stdin-closes`: the warm-up ends when its standard input reaches its end
/// (the viewer holds the other end).
pub const WARM_PARENT_FLAG: &str = "--until-stdin-closes";
/// Second start-up stage: starts `dxbc-shader-translator warm <cache root>` in the background (below-normal
/// priority) so the requests of earlier sessions are translated while the logo plays. The viewer's
/// own requests wait on a request another process is translating instead of repeating it.
/// `D2R_PRETRANS_WARM=0` turns it off. A missing translator is reported here once.
pub fn start_warm() {
    if std::env::var_os(WARM_ENV).is_some_and(|v| v == "0") {
        eprintln!("PRETRANS warm-up off ({WARM_ENV}=0)");
        return;
    }
    let Ok(t) = translator() else { return };
    let root = cache_root();
    let logged = std::fs::read_to_string(root.join("requests.log")).map(|l| l.lines().count()).unwrap_or(0);
    let mut cmd = std::process::Command::new(&t.exe);
    // The pipe's write end stays open in this process until it ends; its closing (normal exit,
    // crash or a stop from the task manager alike) ends the warm-up.
    cmd.arg("warm").arg(&root).arg(WARM_PARENT_FLAG).stdin(std::process::Stdio::piped());
    warm_priority(&mut cmd);
    match spawn_worker(&mut cmd, std::process::Stdio::null()) {
        Ok((mut child, _)) => {
            eprintln!("PRETRANS warm-up started: {} (pid {}), {logged} logged requests, translator t-{}", t.exe.display(), child.id(), &t.id[..16]);
            // Kept until this process ends (never written to).
            static PIPE: Mutex<Vec<std::process::ChildStdin>> = Mutex::new(Vec::new());
            if let (Some(pipe), Ok(mut held)) = (child.stdin.take(), PIPE.lock()) {
                held.push(pipe);
            }
        }
        Err(e) => report(&failure_block(Some(&t.exe), "start the warm-up", Failure::Start(&e), "")),
    }
}
/// The scoped warm-up list of the translator (`warm`): when set, the warm-up translates only the
/// requests of this file (`programs/<program>.log` lines) instead of every line of `requests.log`.
pub const WARM_LIST_ENV: &str = "D2R_PRETRANS_WARM_LIST";
/// `D2R_PRETRANS_WARM_SCOPE=all` makes [`start_warm_program`] replay the whole `requests.log`
/// (every program and build on this PC), as [`start_warm`].
pub const WARM_SCOPE_ENV: &str = "D2R_PRETRANS_WARM_SCOPE";

/// This program's list (`programs/<file stem of this executable>.log`).
pub fn program_list(root: &Path) -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let stem = me.file_stem()?.to_str()?.to_owned();
    Some(root.join("programs").join(format!("{stem}.log")))
}

/// Appends `t-dir/kk/key` to this program's list the first time this program asks for `key` (read once per
/// process; a failed write only loses the line).
fn note_program_key(root: &Path, dir: &Path, key: &str) {
    static LIST: OnceLock<Mutex<Option<(BTreeSet<String>, PathBuf)>>> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        Mutex::new(program_list(root).map(|path| {
            let seen = std::fs::read_to_string(&path)
                .map(|l| l.lines().filter_map(|line| line.rsplit('/').next()).map(str::to_owned).collect())
                .unwrap_or_default();
            (seen, path)
        }))
    });
    let Ok(mut guard) = list.lock() else { return };
    let Some((seen, path)) = guard.as_mut() else { return };
    if !seen.insert(key.to_owned()) {
        return;
    }
    let line = format!("{}/{}/{key}\n", dir.file_name().and_then(|n| n.to_str()).unwrap_or_default(), &key[..2]);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&*path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// [`start_warm`] scoped to the requests this program made in earlier sessions (its
/// `programs/<program>.log`), not every request of every program and translator build on this PC. Without a list
/// (the program's first start on this PC) nothing is warmed: the start translates what it asks for.
/// `D2R_PRETRANS_WARM_SCOPE=all`: the whole `requests.log`, as [`start_warm`].
pub fn start_warm_program() {
    // The start asks the translator for its identity (a child process) and reads this program's
    // request list; on a busy disk that held the opening thread for seconds. Nothing waits for the warm-up, so it
    // starts from its own thread. `D2R_PRETRANS_WARM_THREAD=0`: on the calling thread, as before.
    if std::env::var_os("D2R_PRETRANS_WARM_THREAD").is_some_and(|v| v == "0") {
        return warm_program_now();
    }
    if std::thread::Builder::new().name("pretrans-warm".into()).spawn(warm_program_now).is_err() {
        warm_program_now();
    }
}
fn warm_program_now() {
    if std::env::var_os(WARM_SCOPE_ENV).is_some_and(|v| v == "all") {
        return start_warm();
    }
    if std::env::var_os(WARM_ENV).is_some_and(|v| v == "0") {
        eprintln!("PRETRANS warm-up off ({WARM_ENV}=0)");
        return;
    }
    let Ok(t) = translator() else { return };
    let root = cache_root();
    let Some(list) = program_list(&root) else { return };
    let logged = std::fs::read_to_string(&list).map(|l| l.lines().count()).unwrap_or(0);
    if logged == 0 {
        eprintln!("PRETRANS warm-up: no request list of this program yet ({}); the start translates what it asks for", list.display());
        return;
    }
    let mut cmd = std::process::Command::new(&t.exe);
    cmd.arg("warm").arg(&root).arg(WARM_PARENT_FLAG).env(WARM_LIST_ENV, &list).stdin(std::process::Stdio::piped());
    warm_priority(&mut cmd);
    match spawn_worker(&mut cmd, std::process::Stdio::null()) {
        Ok((mut child, _)) => {
            eprintln!("PRETRANS warm-up started: {} (pid {}), {logged} requests of this program ({}), translator t-{}", t.exe.display(), child.id(), list.display(), &t.id[..16]);
            static PIPE: Mutex<Vec<std::process::ChildStdin>> = Mutex::new(Vec::new());
            if let (Some(pipe), Ok(mut held)) = (child.stdin.take(), PIPE.lock()) {
                held.push(pipe);
            }
        }
        Err(e) => report(&failure_block(Some(&t.exe), "start the warm-up", Failure::Start(&e), "")),
    }
}

/// One line for the start log: requests answered from the cache and translated in this process.
pub fn summary() -> String {
    let workers = if serve::on() {
        let (started, served, start_ms, first_ms) = serve::counts();
        let n = f64::from(started.max(1));
        format!(
            "; serve: {served} on {started} worker processes (process start {:.0} ms each, longest {:.0}; first answer {:.0} ms each, longest {:.0}) ({SERVE_ENV}=0: a process per request)",
            start_ms[0] / n,
            start_ms[1],
            first_ms[0] / n,
            first_ms[1]
        )
    } else {
        format!("; serve off ({SERVE_ENV}=0): a process per request")
    };
    let bun_hits = crate::bundle::BUNDLE_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let bun_writes = crate::bundle::BUNDLE_WRITES.load(std::sync::atomic::Ordering::Relaxed);
    let mem_hits = crate::bundle::MEM_CACHE_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let mem_mib = crate::bundle::MEM_CACHE_BYTES.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1_048_576.0;
    let zst_hits = ZST_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let legacy_hits = LEGACY_RES_HITS.load(std::sync::atomic::Ordering::Relaxed);
    let cache_fmt = if bun_hits > 0 || bun_writes > 0 || mem_hits > 0 {
        let comp = crate::bundle::BUNDLE_COMPRESSED_BYTES.load(std::sync::atomic::Ordering::Relaxed) as f64;
        let raw = crate::bundle::BUNDLE_DECOMPRESSED_BYTES.load(std::sync::atomic::Ordering::Relaxed) as f64;
        let ms = crate::bundle::BUNDLE_DECOMPRESS_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
        let ratio = if comp > 0.0 { raw / comp } else { 1.0 };
        let mem_part = if mem_hits > 0 || bun_hits > 0 {
            format!(", mem {mem_hits} hits ({mem_mib:.1} MiB)")
        } else {
            String::new()
        };
        format!(
            "; bundle: {bun_hits} hits ({:.2} MiB -> {:.2} MiB, {ratio:.1}x, {ms:.1} ms){mem_part}, {bun_writes} writes, legacy_zst {zst_hits}, legacy_raw {legacy_hits} ({}=0: per-file)",
            comp / 1_048_576.0,
            raw / 1_048_576.0,
            crate::bundle::BUNDLE_ENV
        )
    } else if zst_hits > 0 {
        let comp = ZST_COMPRESSED_BYTES.load(std::sync::atomic::Ordering::Relaxed) as f64;
        let raw = ZST_DECOMPRESSED_BYTES.load(std::sync::atomic::Ordering::Relaxed) as f64;
        let ms = ZST_DECOMPRESS_NS.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
        let ratio = if comp > 0.0 { raw / comp } else { 1.0 };
        let mib_s = if ms > 0.0 { (raw / 1_048_576.0) / (ms / 1e3) } else { 0.0 };
        format!(
            "; zstd5: {zst_hits} hits ({:.2} MiB -> {:.2} MiB, {ratio:.1}x), decompress {ms:.1} ms ({mib_s:.0} MiB/s), legacy {legacy_hits} ({COMPRESS_ENV}=0: uncompressed)",
            comp / 1_048_576.0,
            raw / 1_048_576.0
        )
    } else if legacy_hits > 0 {
        format!("; legacy uncompressed hits: {legacy_hits} ({COMPRESS_ENV}=0: write uncompressed)")
    } else {
        String::new()
    };
    format!(
        "PRETRANS shader translations: {} cached, {} translated{workers}{cache_fmt}",
        HITS.load(std::sync::atomic::Ordering::Relaxed),
        MISSES.load(std::sync::atomic::Ordering::Relaxed)
    )
}

#[cfg(test)]
mod transid {
    use super::parse_cache_id;
    #[test]
    fn cache_id_line_is_checked() {
        let id = "0123456789abcdef".repeat(4);
        assert_eq!(parse_cache_id(&format!("{{\"cache_id\":\"{id}\",\"folder\":\"t-0123456789abcdef\"}}
")).unwrap(), id);
        for bad in [
            format!("{{\"cache_id\":\"{id}\",\"folder\":\"t-0000000000000000\"}}"),
            format!("{{\"cache_id\":\"{}\",\"folder\":\"t-0123456789ABCDEF\"}}", id.to_uppercase()),
            "{\"cache_id\":\"abc\",\"folder\":\"t-abc\"}".to_owned(),
            format!("{{\"cache_id\":\"{id}\",\"folder\":\"t-0123456789abcdef\",\"extra\":1}}"),
            String::new(),
        ] {
            assert!(parse_cache_id(&bad).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod request_priority {
    use super::{background_requests, request_command, set_background_requests};

    #[test]
    fn background_flag_is_thread_local() {
        assert!(!background_requests());
        std::thread::spawn(|| {
            set_background_requests(true);
            assert!(background_requests());
            std::thread::spawn(|| assert!(!background_requests(), "not inherited")).join().unwrap();
        })
        .join()
        .unwrap();
        assert!(!background_requests());
    }

    #[test]
    fn ordinary_requests_take_a_raised_class_only() {
        assert_eq!(super::raised_class(0x0000_0080), Some(0x0000_0080), "high");
        assert_eq!(super::raised_class(0x0000_8000), Some(0x0000_8000), "above normal");
        for own in [0x0000_0020, 0x0000_0040, 0x0000_4000, 0x0000_0100, 0] {
            assert_eq!(super::raised_class(own), None, "normal, idle, below normal, realtime, unknown: {own:#x}");
        }
    }

    /// The priority class of a process started by `request_command` (a `cmd.exe` that waits on its stdin).
    #[cfg(windows)]
    fn started_class(background: bool) -> u32 {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetPriorityClass(process: *mut core::ffi::c_void) -> u32;
        }
        std::thread::spawn(move || {
            set_background_requests(background);
            let comspec = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
            let mut child = request_command(std::path::Path::new(&comspec))
                .args(["/d", "/q", "/k"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("start cmd.exe");
            let class = unsafe { GetPriorityClass(child.as_raw_handle()) };
            drop(child.stdin.take()); // end of input ends cmd.exe
            child.wait().expect("cmd.exe exit");
            class
        })
        .join()
        .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn background_requests_start_below_normal() {
        const IDLE_PRIORITY_CLASS: u32 = 0x0000_0040;
        const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn GetPriorityClass(process: *mut core::ffi::c_void) -> u32;
            fn SetPriorityClass(process: *mut core::ffi::c_void, class: u32) -> i32;
        }
        /// Attempts before the test fails (see below: a runner can raise a child before its class is read).
        const ATTEMPTS: usize = 5;
        let own_class = || unsafe { GetPriorityClass(GetCurrentProcess()) };
        // Build and test shells may run below normal, and Windows children inherit the idle and below-normal
        // classes (every other class starts normal children). The check runs from a process at
        // normal priority or above, so a background child without the below-normal flag would start
        // normal: below normal is the flag's effect only. A raised class is restored afterwards.
        let own = own_class();
        let raised = own == IDLE_PRIORITY_CLASS || own == BELOW_NORMAL_PRIORITY_CLASS;
        if raised {
            assert_ne!(unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) }, 0, "raise to normal");
        }
        // The expected classes follow this process's class at each start, not a fixed normal one:
        // a runner can raise it while the test runs (a GPU test runner may put its command in a job object and
        // raises every member to high; it never lowers a class), and an ordinary request takes a
        // raised caller's class (`raised_class`). An attempt in which this process's class
        // changed is not judged. The runner can also raise a child between its start and the class
        // read, so up to ATTEMPTS attempts run; every attempt's classes are in the failure message.
        let mut seen = Vec::new();
        let mut passed = false;
        for _ in 0..ATTEMPTS {
            let before = own_class();
            let background = started_class(true);
            let foreground = started_class(false);
            let after = own_class();
            let expected = super::raised_class(before).unwrap_or(NORMAL_PRIORITY_CLASS);
            seen.push(format!("own {before:#x}->{after:#x}: background {background:#x}, foreground {foreground:#x} (expected {expected:#x})"));
            if before == after && background == BELOW_NORMAL_PRIORITY_CLASS && foreground == expected {
                passed = true;
                break;
            }
        }
        if raised {
            unsafe { SetPriorityClass(GetCurrentProcess(), own) };
        }
        assert!(passed, "background requests start below normal, ordinary ones in the caller's raised class or normal: {seen:#?}");
    }
}

#[cfg(test)]
mod wire_schema {
    use super::{CapRecipe, Request, SCHEMA};

    /// The wire variants of `SCHEMA`. The matches are exhaustive: a new variant does not compile here until it is
    /// listed, and listing it means a new `SCHEMA` (a translator built before it must be refused at identity).
    #[test]
    fn wire_variants_name_the_schema() {
        fn request(r: &Request) -> &'static str {
            match r {
                Request::Identity => "Identity",
                Request::InspectSource { .. } => "InspectSource",
                Request::PreparePreciseSpirv { .. } => "PreparePreciseSpirv",
                Request::DiagnosticWgsl { .. } => "DiagnosticWgsl",
                Request::PrepareCompute { .. } => "PrepareCompute",
                Request::PrepareGraphics { .. } => "PrepareGraphics",
                Request::PrepareStandardMap { .. } => "PrepareStandardMap",
                Request::PrepareFoliage { .. } => "PrepareFoliage",
                Request::ProjectedCallerContract { .. } => "ProjectedCallerContract",
                Request::ValidateShader { .. } => "ValidateShader",
                Request::ValidateGraphics { .. } => "ValidateGraphics",
                Request::Seal { .. } => "Seal",
                Request::TerrainLoad { .. } => "TerrainLoad",
                Request::TerrainPrefix { .. } => "TerrainPrefix",
                Request::TerrainValidatePrefix { .. } => "TerrainValidatePrefix",
                Request::TerrainWitness { .. } => "TerrainWitness",
                Request::TerrainPixel { .. } => "TerrainPixel",
            }
        }
        fn cap(c: &CapRecipe) -> &'static str {
            match c {
                CapRecipe::Caller { .. } => "Caller",
                CapRecipe::Act1SelectSkin { .. } => "Act1SelectSkin",
                CapRecipe::Waves { .. } => "Waves",
                CapRecipe::Foliage { .. } => "Foliage",
                CapRecipe::MapAlpha { .. } => "MapAlpha",
                CapRecipe::MapStandard { .. } => "MapStandard",
                CapRecipe::MapVariant { .. } => "MapVariant",
                CapRecipe::MapLava { .. } => "MapLava",
                CapRecipe::MapRoofWeighted { .. } => "MapRoofWeighted",
                CapRecipe::MapGlass { .. } => "MapGlass",
                CapRecipe::Projection { .. } => "Projection",
            }
        }
        let _ = (request as fn(&Request) -> &'static str, cap as fn(&CapRecipe) -> &'static str);
        assert_eq!(SCHEMA, "pretrans-rpc-v3", "17 requests, 11 capability recipes (v2 added Act1SelectSkin, v3 MapRoofWeighted and MapGlass)");
        let wire = serde_json::to_value(CapRecipe::Act1SelectSkin { fixtures: vec![] }).unwrap();
        assert_eq!(wire["cap"], "act1_select_skin");
    }
}

#[cfg(test)]
mod prefetch_helpers {
    use super::{Envelope, Job, Response, background_requests, call_many, in_order_with, request_key, set_background_requests};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Jobs that sleep in reverse order and record how many ran at once.
    fn jobs<'a>(active: &'a AtomicUsize, peak: &'a AtomicUsize, n: usize) -> Vec<Job<'a, usize>> {
        (0..n)
            .map(|i| {
                Box::new(move || {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20 * (n - i) as u64));
                    active.fetch_sub(1, Ordering::SeqCst);
                    i * 10
                }) as Job<'a, usize>
            })
            .collect()
    }

    #[test]
    fn results_keep_the_job_order_and_jobs_run_at_once() {
        let (active, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        assert_eq!(in_order_with(true, 4, jobs(&active, &peak, 6)), vec![0, 10, 20, 30, 40, 50]);
        assert!(peak.load(Ordering::SeqCst) >= 2, "parallel");
        assert!(peak.load(Ordering::SeqCst) <= 4, "width");
    }

    #[test]
    fn off_runs_the_jobs_one_after_another_on_the_calling_thread() {
        let (active, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        assert_eq!(in_order_with(false, 4, jobs(&active, &peak, 4)), vec![0, 10, 20, 30]);
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        let me = std::thread::current().id();
        assert!(in_order_with(false, 4, vec![Box::new(move || std::thread::current().id() == me) as Job<'_, bool>]).into_iter().all(|b| b));
    }

    #[test]
    fn workers_carry_the_background_setting() {
        std::thread::spawn(|| {
            for on in [true, false] {
                set_background_requests(on);
                let seen = in_order_with(true, 3, (0..3).map(|_| Box::new(background_requests) as Job<'_, bool>).collect());
                assert_eq!(seen, vec![on; 3]);
            }
        })
        .join()
        .unwrap();
    }

    /// CPU proof against an existing cache folder (run alone, `--ignored`): every `.req.json` of
    /// `D2R_PREFETCH_PROOF_FOLDER` keeps its key through `Request` and back, and `call_many` over all
    /// of them gives byte-equal result files. The runner sets the translator and an empty cache root
    /// holding a copy of the blobs (`D2R_TRANSLATOR`, `D2R_TRANSLATED`).
    #[test]
    #[ignore]
    fn call_many_replays_a_cache_folder_byte_equal() {
        let old = std::path::PathBuf::from(std::env::var_os("D2R_PREFETCH_PROOF_FOLDER").expect("D2R_PREFETCH_PROOF_FOLDER"));
        let mut keys = vec![];
        let mut requests = vec![];
        for sub in std::fs::read_dir(&old).unwrap() {
            for f in std::fs::read_dir(sub.unwrap().path()).unwrap() {
                let p = f.unwrap().path();
                let Some(key) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".req.json")).map(str::to_owned) else { continue };
                let envelope: Envelope = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
                assert_eq!(envelope.schema, super::SCHEMA);
                let (bytes, again) = request_key(&envelope).unwrap();
                assert_eq!(again, key, "request key unchanged");
                assert_eq!(bytes, std::fs::read(&p).unwrap(), "request bytes unchanged");
                keys.push(key);
                requests.push(envelope.request);
            }
        }
        let t0 = std::time::Instant::now();
        let results = call_many(requests);
        let wall = t0.elapsed().as_secs_f64();
        let dir = super::translator_dir(&super::cache_root(), &super::translator().unwrap().id);
        let mut differ = vec![];
        for (key, r) in keys.iter().zip(&results) {
            assert!(matches!(r, Ok(Response::Ok(_) | Response::Err(_))), "{key}: {r:?}");
            let new = super::read_result_bytes(&super::request_paths(&dir, key).1).unwrap();
            let was = super::read_result_bytes(&old.join(&key[..2]).join(format!("{key}.res.json"))).unwrap();
            if new != was {
                differ.push(key[..16].to_owned());
            }
        }
        eprintln!("PREFETCH PROOF requests {} differ {} wall {wall:.1} s width {} folder {}", keys.len(), differ.len(), super::prefetch_width(), dir.display());
        assert!(differ.is_empty(), "{differ:?}");
    }
}

#[cfg(test)]
mod zstd_cache_tests {
    use super::*;

    #[test]
    fn zstd5_roundtrip_backward_compat_and_lock() {
        let dir = std::env::temp_dir().join(format!("translated-zst-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let key_zst = "a".repeat(64);
        let key_legacy = "b".repeat(64);
        let (_, res_zst) = request_paths(&dir, &key_zst);
        let (_, res_legacy) = request_paths(&dir, &key_legacy);
        assert!(compressed_result_path(&res_zst).to_string_lossy().ends_with(".res.json.zst"));
        assert!(!result_exists(&res_zst));
        assert!(!result_exists(&res_legacy));

        // Repetitive JSON payload representative of translated shader artifacts.
        let payload = serde_json::to_vec(&Response::Ok(serde_json::json!({
            "spirv": vec![0x0723_0203u32; 4096],
            "evidence": "translated shader lift evidence ".repeat(256),
        })))
        .unwrap();

        // 1. Compressed Zstd level 5 write & read roundtrip.
        let written_zst = write_result_bytes_with(&res_zst, &payload, true).unwrap();
        assert_eq!(written_zst, compressed_result_path(&res_zst));
        assert!(written_zst.is_file());
        assert!(!res_zst.exists(), "compressed mode writes only .res.json.zst");
        assert!(result_exists(&res_zst));
        let on_disk_zst = std::fs::metadata(&written_zst).unwrap().len() as usize;
        assert!(on_disk_zst < payload.len() / 5, "expected >5x zstd-5 compression ({on_disk_zst} vs {})", payload.len());
        let decoded = read_result_bytes(&res_zst).unwrap();
        assert_eq!(decoded, payload);

        // Lock::take and Lock::try_take both see .res.json.zst.
        assert!(Lock::try_take(&res_zst).is_none());
        match Lock::take(&res_zst) {
            Taken::Written(b) => assert_eq!(&*b, payload.as_slice()),
            Taken::Owned(_) => panic!("Lock::take must observe existing .res.json.zst"),
        }

        // 2. Uncompressed legacy write & backward-compatible read.
        let written_legacy = write_result_bytes_with(&res_legacy, &payload, false).unwrap();
        assert_eq!(written_legacy, res_legacy);
        assert!(res_legacy.is_file());
        assert!(!compressed_result_path(&res_legacy).exists());
        assert!(result_exists(&res_legacy));
        assert_eq!(read_result_bytes(&res_legacy).unwrap(), payload);
        assert!(Lock::try_take(&res_legacy).is_none());

        // 3. Removal cleans both forms.
        remove_result_files(&res_zst);
        remove_result_files(&res_legacy);
        assert!(!result_exists(&res_zst));
        assert!(!result_exists(&res_legacy));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_platform_shader_cache_root_and_void_ok_policy() {
        let env_of = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(ek, _)| *ek == k).map(|(_, v)| std::ffi::OsString::from(v))
        };
        let tmp = PathBuf::from("/tmp");

        assert_eq!(
            resolve_cache_root(CachePlatform::Windows, &env_of(&[("LOCALAPPDATA", r"C:\Users\user\AppData\Local")]), tmp.clone()),
            PathBuf::from(r"C:\Users\user\AppData\Local").join("D2RES").join("cache").join("translated")
        );
        assert_eq!(
            resolve_cache_root(CachePlatform::MacOs, &env_of(&[("HOME", "/Users/user")]), tmp.clone()),
            PathBuf::from("/Users/user").join("Library").join("Caches").join("D2RES").join("translated")
        );
        assert_eq!(
            resolve_cache_root(CachePlatform::Linux, &env_of(&[("XDG_CACHE_HOME", "/var/cache"), ("HOME", "/home/user")]), tmp.clone()),
            PathBuf::from("/var/cache").join("d2res").join("translated")
        );
        assert_eq!(
            resolve_cache_root(CachePlatform::Linux, &env_of(&[("HOME", "/home/user")]), tmp.clone()),
            PathBuf::from("/home/user").join(".cache").join("d2res").join("translated")
        );
        assert_eq!(
            resolve_cache_root(CachePlatform::Windows, &env_of(&[("D2R_SHADER_CACHE_DIR", "/override/alt"), ("LOCALAPPDATA", r"C:\Users\user\AppData\Local")]), tmp.clone()),
            PathBuf::from("/override/alt")
        );
        assert_eq!(
            resolve_cache_root(CachePlatform::Windows, &env_of(&[("D2R_TRANSLATED", "/override/primary"), ("D2R_SHADER_CACHE_DIR", "/override/alt")]), tmp),
            PathBuf::from("/override/primary")
        );

        // Void Ok(()) responses must never be cached on disk.
        assert!(Response::Ok(Value::Null).is_void_ok());
        assert!(!Response::Ok(serde_json::json!({"ok": 1})).is_void_ok());
        assert!(!Response::Err(WireError::Invalid("x".into())).is_void_ok());
        assert!(!Request::ValidateShader { artifact: "a".repeat(64) }.cacheable());
        assert!(!Request::ValidateGraphics { artifact: "a".repeat(64) }.cacheable());
        assert!(!Request::TerrainLoad { files: BTreeMap::new() }.cacheable());
        assert!(!Request::TerrainValidatePrefix { files: BTreeMap::new(), prefix: "a".repeat(64) }.cacheable());
        assert!(Request::Identity.cacheable());
    }

    /// Concurrent threads translating the same shader key on a
    /// 100% cold `translated` cache get distinct `.tmp/<key>.<pid>.<seq>.req.json` / `.tmpres`
    /// paths, never race with `os error 2`, validate cleanly via `tmp_result_path_for`, and leave
    /// zero lingering `.tmp` files after cleanup.
    #[test]
    fn tmp_request_paths_concurrent_same_key_no_race() {
        let dir = std::env::temp_dir().join(format!("d2r-tmp-req-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".tmp")).unwrap();
        let key = "a".repeat(64);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
        let mut handles = Vec::new();
        for tid in 0..8usize {
            let dir = dir.clone();
            let key = key.clone();
            let barrier = barrier.clone();
            let seen = seen.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for iter in 0..32usize {
                    let (req, tmp_res) = tmp_request_paths(&dir, &key);
                    assert!(seen.lock().unwrap().insert(req.clone()), "duplicate tmp req path: {}", req.display());
                    let payload = format!("{{\"tid\":{tid},\"iter\":{iter}}}");
                    write_atomic(&req, payload.as_bytes()).expect("atomic write must never race");
                    let got = std::fs::read_to_string(&req).expect("read own req without os error 2");
                    assert_eq!(got, payload);
                    let req_canon = std::fs::canonicalize(&req).unwrap();
                    let matched = tmp_result_path_for(&dir, &key, &req_canon).expect("valid tmp req path");
                    assert_eq!(matched, tmp_res);
                    write_atomic(&matched, b"{\"ok\":1}").expect("write own tmpres");
                    assert_eq!(std::fs::read(&tmp_res).unwrap(), b"{\"ok\":1}");
                    std::fs::remove_file(&req).unwrap();
                    std::fs::remove_file(&tmp_res).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(seen.lock().unwrap().len(), 8 * 32);
        // Reject invalid/foreign tmp request names and accept legacy `{key}.req.json`.
        let legacy_req = dir.join(".tmp").join(format!("{key}.req.json"));
        write_atomic(&legacy_req, b"{}").unwrap();
        let legacy_canon = std::fs::canonicalize(&legacy_req).unwrap();
        assert_eq!(
            tmp_result_path_for(&dir, &key, &legacy_canon),
            Some(dir.join(".tmp").join(format!("{key}.tmpres")))
        );
        let bad_req = dir.join(".tmp").join(format!("{key}.bad.seq.req.json"));
        write_atomic(&bad_req, b"{}").unwrap();
        let bad_canon = std::fs::canonicalize(&bad_req).unwrap();
        assert_eq!(tmp_result_path_for(&dir, &key, &bad_canon), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Concurrent threads validating the same ephemeral artifact
    /// blob via `with_temp_blob_in` never delete `blobs/<sha>` while a sibling thread reads it.
    #[test]
    fn with_temp_blob_concurrent_same_sha_no_race() {
        let root = std::env::temp_dir().join(format!("d2r-temp-blob-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let payload = b"shared-cold-validation-artifact-payload".to_vec();
        let expected_sha = sha256(&payload);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for _ in 0..8usize {
            let root = root.clone();
            let payload = payload.clone();
            let expected_sha = expected_sha.clone();
            let barrier = barrier.clone();
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..16usize {
                    with_temp_blob_in(&root, &payload, |sha| {
                        assert_eq!(sha, expected_sha);
                        let got = std::fs::read(blob_path(&root, &sha)).expect("blob must stay readable while any holder is active");
                        assert_eq!(got, payload);
                        std::thread::yield_now();
                        let got2 = std::fs::read(blob_path(&root, &sha)).expect("blob must still exist after yield");
                        assert_eq!(got2, payload);
                    })
                    .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert!(!blob_path(&root, &expected_sha).exists(), "ephemeral blob must be cleaned up when refcount hits 0");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A damaged cached result is an error (a miss), never a panic, and the
/// uncompressed result written after an encoder panic reads back.
#[cfg(test)]
mod panic_guard_tests {
    use super::*;

    fn damaged_frames() -> (Vec<u8>, Vec<Vec<u8>>) {
        let plain: Vec<u8> = (0..20_000u32).flat_map(|i| (i.wrapping_mul(2_654_435_761) >> 7).to_le_bytes()).collect();
        let good = structured_zstd::encoding::compress_slice_to_vec(&plain, structured_zstd::encoding::CompressionLevel::from_level(1));
        let truncated = good[..good.len() / 2].to_vec();
        let mut garbage = vec![0x28, 0xB5, 0x2F, 0xFD];
        garbage.extend_from_slice(&[0xFF; 64]);
        let mut flipped = good.clone();
        let mid = flipped.len() / 2;
        flipped[mid] ^= 0x55;
        (plain, vec![truncated, garbage, flipped])
    }

    #[test]
    fn damaged_result_zst_is_invalid_data_and_plain_reads_back() {
        let dir = std::env::temp_dir().join(format!("translated-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (_, damaged) = damaged_frames();
        let res = dir.join("k.res.json");
        for (i, bad) in damaged.iter().take(2).enumerate() {
            std::fs::write(compressed_result_path(&res), bad).unwrap();
            assert!(read_result_bytes(&res).is_err(), "damaged case {i} must not decode");
        }
        std::fs::write(compressed_result_path(&res), &damaged[2]).unwrap();
        let _ = read_result_bytes(&res);
        let _ = std::fs::remove_file(compressed_result_path(&res));
        let json = br#"{"ok":true}"#;
        assert_eq!(write_result_bytes_with(&res, json, false).unwrap(), res);
        assert_eq!(read_result_bytes(&res).unwrap(), json);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A load computes no XXH64 content checksum: a frame whose stored checksum
    /// differs from its content still reads (structure errors stay errors, above).
    #[test]
    fn result_read_consults_no_checksum() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("translated-nosum-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let res = dir.join("k.res.json");
        let json = br#"{"ok":{"wgsl":"fn main() {}"}}"#.repeat(40);
        let mut enc = structured_zstd::encoding::StreamingEncoder::new(Vec::new(), structured_zstd::encoding::CompressionLevel::from_level(5));
        enc.set_pledged_content_size(json.len() as u64).unwrap();
        enc.set_content_checksum(true).unwrap();
        enc.write_all(&json).unwrap();
        let mut z = enc.finish().unwrap();
        assert_eq!(z[4] & 0x04, 0x04, "frame carries a checksum");
        let n = z.len();
        z[n - 1] ^= 0xFF;
        std::fs::write(compressed_result_path(&res), &z).unwrap();
        assert_eq!(read_result_bytes(&res).unwrap(), json, "checksum not consulted on load");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, windows))]
mod worker_output {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const MODE: &str = "D2R_WORKER_OUTPUT_MIDDLE";
    /// About seven seconds: the worker that outlives the middle process.
    const WORKER: [&str; 3] = ["-n", "8", "127.0.0.1"];

    /// The middle process (only with `MODE` set): starts a long-lived worker as the pool and the warm-up do
    /// (`fixed`) or with plain inherited output (`inherit`, the control), then ends at once. In `fixed` mode a short
    /// worker first writes a line to its standard error, which must reach this process's standard error.
    #[test]
    fn middle() {
        let Some(mode) = std::env::var_os(MODE) else { return };
        let mut ping = Command::new("ping");
        ping.args(WORKER).stdin(Stdio::piped());
        if mode == "fixed" {
            let mut echo = Command::new(std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into()));
            echo.args(["/d", "/c", "echo forwarded 1>&2"]).stdin(Stdio::null());
            let (mut child, forward) = super::spawn_worker(&mut echo, Stdio::null()).expect("start the echo worker");
            child.wait().expect("echo worker exit");
            forward.expect("forwarding thread").join().expect("forwarding thread end");
            let (child, _) = super::spawn_worker(&mut ping, Stdio::null()).expect("start the worker");
            std::mem::forget(child);
        } else {
            std::mem::forget(ping.spawn().expect("start the worker"));
        }
        std::process::exit(0);
    }

    /// Runs the middle process with piped output, as a launcher does, and returns how long the pipes stayed open
    /// and the middle's standard error.
    fn run_middle(mode: &str) -> (Duration, String) {
        let t = Instant::now();
        let out = Command::new(std::env::current_exe().expect("test exe"))
            .args(["--exact", "rpc::worker_output::middle", "--nocapture", "--test-threads=1"])
            .env(MODE, mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run the middle process");
        assert!(out.status.success(), "middle {mode}: {:?}", out.status);
        (t.elapsed(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    #[test]
    fn launcher_pipes_close_when_the_client_ends() {
        let (fixed, stderr) = run_middle("fixed");
        let (inherit, _) = run_middle("inherit");
        assert!(stderr.contains("forwarded"), "worker stderr not forwarded: {stderr}");
        assert!(fixed < Duration::from_secs(4), "a worker held the pipes: {fixed:?}");
        assert!(inherit >= Duration::from_secs(5), "the control did not hold the pipes ({inherit:?}): the test proves nothing");
    }
}

#[cfg(test)]
mod serve_pool_tests {
    use super::serve::{Pool, SpawnAction, parse_idle_secs, parse_worker_cap, plan_spawn, shutdown_pool};
    use std::ffi::OsStr;

    #[test]
    fn serve_env_parsers_and_pool_bounds() {
        assert_eq!(parse_worker_cap(None, 16), 8);
        assert_eq!(parse_worker_cap(None, 4), 4);
        assert_eq!(parse_worker_cap(None, 0), 1);
        assert_eq!(parse_worker_cap(Some(OsStr::new("0")), 16), 1);
        assert_eq!(parse_worker_cap(Some(OsStr::new("1")), 16), 1);
        assert_eq!(parse_worker_cap(Some(OsStr::new("12")), 16), 12);
        assert_eq!(parse_worker_cap(Some(OsStr::new(" 64 ")), 16), 32);
        assert_eq!(parse_worker_cap(Some(OsStr::new("invalid")), 4), 4);

        assert_eq!(parse_idle_secs(None), 0);
        assert_eq!(parse_idle_secs(Some(OsStr::new(""))), 0);
        assert_eq!(parse_idle_secs(Some(OsStr::new("0"))), 0);
        assert_eq!(parse_idle_secs(Some(OsStr::new("15"))), 15);
        assert_eq!(parse_idle_secs(Some(OsStr::new(" 30 "))), 30);
        assert_eq!(parse_idle_secs(Some(OsStr::new("bad"))), 0);

        let pool = Pool::new(4, 0);
        assert_eq!(pool.bg_cap(), 2);
        assert_eq!(pool.live_count(), 0);
        assert_eq!(pool.idle_count(), 0);
        assert_eq!(pool.counts().0, 0);
        shutdown_pool(&pool);
        assert_eq!(pool.live_count(), 0);
    }

    #[test]
    fn bg_require_fresh_eviction_policy() {
        // cap=4, bg_cap=2, total_live=4 (fg_live=3 busy, bg_live=1 idle): bg require_fresh evicts bg_idle.
        assert_eq!(plan_spawn(true, 4, 2, 3, 1, 0, 1, true), SpawnAction::EvictBg);
        // Prefer evicting bg_idle over fg_idle on bg require_fresh even when bg_live < bg_cap.
        assert_eq!(plan_spawn(true, 4, 2, 3, 1, 1, 1, true), SpawnAction::EvictBg);
        // Fall back to evicting fg_idle when bg_idle is empty and bg_live < bg_cap.
        assert_eq!(plan_spawn(true, 4, 2, 3, 1, 1, 0, true), SpawnAction::EvictFg);
        // When bg_live == bg_cap, require_fresh still evicts bg_idle, never fg_idle.
        assert_eq!(plan_spawn(true, 4, 2, 2, 2, 1, 1, true), SpawnAction::EvictBg);
        assert_eq!(plan_spawn(true, 4, 2, 2, 2, 1, 0, true), SpawnAction::Wait);
        // Normal (non-fresh) bg request with capacity grows directly.
        assert_eq!(plan_spawn(true, 4, 2, 1, 1, 0, 0, false), SpawnAction::GrowOwn);
        // Normal bg request at total cap with bg_live < bg_cap evicts fg_idle.
        assert_eq!(plan_spawn(true, 4, 2, 3, 1, 1, 0, false), SpawnAction::EvictFg);
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use crate::rpc::serve::{self, Outcome, run_on};
        use crate::rpc::shutdown_workers;
        use std::collections::BTreeSet;
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::{Arc, Barrier};
        use std::time::{Duration, Instant};

        const ORPHAN_MODE_ENV: &str = "D2R_SERVE_ORPHAN_HELPER_MODE";
        const ORPHAN_EXE_ENV: &str = "D2R_SERVE_ORPHAN_HELPER_EXE";
        const ORPHAN_ROOT_ENV: &str = "D2R_SERVE_ORPHAN_HELPER_ROOT";

        unsafe extern "C" {
            fn kill(pid: core::ffi::c_int, sig: core::ffi::c_int) -> core::ffi::c_int;
        }

        fn scratch_dir(name: &str) -> PathBuf {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "d2r-serve-pool-{name}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn write_mock_translator(dir: &Path) -> PathBuf {
            let tmp = dir.join("mock-translator.tmp");
            let dst = dir.join("mock-translator.sh");
            let script = concat!(
                "#!/bin/sh\n",
                "root=\"$2\"\n",
                "printf '%s\\n' \"$$\" >> \"$root/pids.log\"\n",
                "while IFS= read -r req; do\n",
                "  case \"$req\" in\n",
                "    *FAIL_ERR*)\n",
                "      printf 'serve-answer err\\n'\n",
                "      exit 0\n",
                "      ;;\n",
                "    *WORK*)\n",
                "      i=0\n",
                "      while [ \"$i\" -lt 250 ]; do i=$((i + 1)); done\n",
                "      printf '%s\\n' \"$$\" > \"$req.pid\"\n",
                "      printf 'serve-answer ok\\n'\n",
                "      ;;\n",
                "    *GATE*)\n",
                "      printf '%s\\n' \"$$\" > \"$req.started.tmp\"\n",
                "      mv \"$req.started.tmp\" \"$req.started\"\n",
                "      while [ ! -f \"$req.go\" ]; do sleep 0.01; done\n",
                "      printf '%s\\n' \"$$\" > \"$req.pid\"\n",
                "      printf 'serve-answer ok\\n'\n",
                "      ;;\n",
                "    *)\n",
                "      printf '%s\\n' \"$$\" > \"$req.pid\"\n",
                "      printf 'serve-answer ok\\n'\n",
                "      ;;\n",
                "  esac\n",
                "done\n",
            );
            {
                let mut f = std::fs::File::create(&tmp).unwrap();
                std::io::Write::write_all(&mut f, script.as_bytes()).unwrap();
                f.sync_all().unwrap();
            }
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(&tmp, &dst).unwrap();
            dst
        }

        fn read_pid(path: &Path) -> i32 {
            std::fs::read_to_string(path).unwrap().trim().parse::<i32>().unwrap()
        }

        fn read_pids(root: &Path) -> Vec<i32> {
            std::fs::read_to_string(root.join("pids.log"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse::<i32>().ok())
                .collect()
        }

        fn pid_is_running(pid: i32) -> bool {
            // SAFETY: signal 0 only checks process existence.
            if unsafe { kill(pid, 0) } != 0 {
                return false;
            }
            #[cfg(target_os = "linux")]
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                if let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r.trim_start()) {
                    if rest.starts_with('Z') || rest.starts_with('X') {
                        return false;
                    }
                }
            }
            #[cfg(all(unix, not(target_os = "linux")))]
            if let Ok(out) = std::process::Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
            {
                let stat = String::from_utf8_lossy(&out.stdout);
                let trimmed = stat.trim();
                if trimmed.is_empty() || trimmed.starts_with('Z') {
                    return false;
                }
            }
            true
        }

        fn wait_pid_dead(pid: i32, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if !pid_is_running(pid) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            !pid_is_running(pid)
        }

        #[test]
        fn persistent_pool_cap_and_reuse() {
            let dir = scratch_dir("cap-reuse");
            let root = dir.join("root1");
            let root2 = dir.join("root2");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(&root2).unwrap();
            let exe = write_mock_translator(&dir);

            let pool = Arc::new(Pool::new(2, 0));
            let barrier = Arc::new(Barrier::new(8));
            let next = Arc::new(AtomicU64::new(0));
            let mut handles = Vec::new();
            for _ in 0..8 {
                let pool = Arc::clone(&pool);
                let exe = exe.clone();
                let root = root.clone();
                let barrier = Arc::clone(&barrier);
                let next = Arc::clone(&next);
                handles.push(std::thread::spawn(move || {
                    barrier.wait();
                    loop {
                        let id = next.fetch_add(1, Ordering::Relaxed);
                        if id >= 20 {
                            break;
                        }
                        let req = root.join(format!("req_{id}_WORK.req.json"));
                        assert_eq!(run_on(&pool, &exe, &root, &req, false), Outcome::Ok);
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
            let (started_w1, served_w1, _, _) = pool.counts();
            assert!(started_w1 >= 1 && started_w1 <= 2, "expected started <= 2, got {started_w1}");
            assert_eq!(served_w1, 20);
            assert!(pool.live_count() <= 2);

            let pids_w1: BTreeSet<i32> = read_pids(&root).into_iter().collect();
            assert!(pids_w1.len() <= 2, "expected <= 2 unique worker PIDs, got {pids_w1:?}");

            // Wave 2 must reuse existing workers with zero new spawns.
            for id in 20..28u64 {
                let req = root.join(format!("req_{id}.req.json"));
                assert_eq!(run_on(&pool, &exe, &root, &req, false), Outcome::Ok);
            }
            let (started_w2, served_w2, _, _) = pool.counts();
            assert_eq!(started_w2, started_w1, "wave 2 must spawn 0 new workers");
            assert_eq!(served_w2, 28);

            // Switching (exe, root) must evict mismatched idle workers and spawn a matching one.
            let req_r2 = root2.join("req_r2.req.json");
            assert_eq!(run_on(&pool, &exe, &root2, &req_r2, false), Outcome::Ok);
            let (started_r2, served_r2, _, _) = pool.counts();
            assert_eq!(started_r2, started_w2 + 1);
            assert_eq!(served_r2, 29);

            let mut all_pids = read_pids(&root);
            all_pids.extend(read_pids(&root2));
            shutdown_pool(&pool);
            assert_eq!(pool.live_count(), 0);
            for pid in all_pids {
                assert!(wait_pid_dead(pid, Duration::from_secs(2)), "worker pid {pid} survived shutdown");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn linux_transient_caller_thread_worker_survives() {
            let dir = scratch_dir("linux-thread");
            let root = dir.join("root");
            std::fs::create_dir_all(&root).unwrap();
            let exe = write_mock_translator(&dir);

            let pool = Arc::new(Pool::new(2, 0));
            let req1 = root.join("req1.req.json");
            {
                let pool = Arc::clone(&pool);
                let exe = exe.clone();
                let root = root.clone();
                let req1 = req1.clone();
                std::thread::spawn(move || {
                    assert_eq!(run_on(&pool, &exe, &root, &req1, false), Outcome::Ok);
                })
                .join()
                .unwrap();
            }
            let pid1 = read_pid(&root.join("req1.req.json.pid"));
            std::thread::sleep(Duration::from_millis(50));
            assert!(pid_is_running(pid1), "worker pid {pid1} died when transient caller thread exited");

            let req2 = root.join("req2.req.json");
            assert_eq!(run_on(&pool, &exe, &root, &req2, false), Outcome::Ok);
            let pid2 = read_pid(&root.join("req2.req.json.pid"));
            assert_eq!(pid1, pid2, "wave 2 must reuse the same worker PID");
            let (started, served, _, _) = pool.counts();
            assert_eq!(started, 1);
            assert_eq!(served, 2);

            shutdown_pool(&pool);
            assert!(wait_pid_dead(pid1, Duration::from_secs(2)));
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn reused_worker_broken_pipe_auto_respawns() {
            let dir = scratch_dir("crash-respawn");
            let root = dir.join("root");
            std::fs::create_dir_all(&root).unwrap();
            let exe = write_mock_translator(&dir);

            let pool = Pool::new(2, 0);
            let req1 = root.join("req1.req.json");
            assert_eq!(run_on(&pool, &exe, &root, &req1, false), Outcome::Ok);
            let pid1 = read_pid(&root.join("req1.req.json.pid"));

            // Kill the idle reused worker so the next request hits broken pipe / EOF.
            unsafe { kill(pid1, 9) };
            assert!(wait_pid_dead(pid1, Duration::from_secs(2)), "killed worker pid {pid1} did not stop");

            let req2 = root.join("req2.req.json");
            assert_eq!(run_on(&pool, &exe, &root, &req2, false), Outcome::Ok);
            let pid2 = read_pid(&root.join("req2.req.json.pid"));
            assert_ne!(pid1, pid2, "broken reused worker must auto-respawn a fresh worker");
            let (started, served, _, _) = pool.counts();
            assert_eq!(started, 2);
            assert_eq!(served, 2);

            shutdown_pool(&pool);
            assert!(wait_pid_dead(pid2, Duration::from_secs(2)));

            // Fresh worker returning `serve-answer err` must fail immediately without respawning.
            let err_pool = Pool::new(1, 0);
            let req_err = root.join("req_FAIL_ERR.req.json");
            assert_eq!(run_on(&err_pool, &exe, &root, &req_err, false), Outcome::Failed);
            assert_eq!(err_pool.counts().0, 1);
            assert_eq!(err_pool.live_count(), 0);
            shutdown_pool(&err_pool);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn serve_orphan_helper() {
            let Some(mode) = std::env::var_os(ORPHAN_MODE_ENV) else { return };
            let exe = PathBuf::from(std::env::var_os(ORPHAN_EXE_ENV).expect("helper exe"));
            let root = PathBuf::from(std::env::var_os(ORPHAN_ROOT_ENV).expect("helper root"));
            let req = root.join("helper.req.json");
            assert_eq!(serve::run(&exe, &root, &req), Outcome::Ok);
            if mode == "exit0" {
                std::process::exit(0);
            }
            if mode == "abort" {
                std::process::abort();
            }
        }

        #[test]
        fn zero_orphan_on_shutdown_exit_and_abort() {
            let dir = scratch_dir("zero-orphan");
            let exe = write_mock_translator(&dir);

            // 1. In-process shutdown_workers() reaps live workers and leaves the pool reusable.
            let root_inproc = dir.join("inproc");
            std::fs::create_dir_all(&root_inproc).unwrap();
            let req1 = root_inproc.join("r1.req.json");
            assert_eq!(serve::run(&exe, &root_inproc, &req1), Outcome::Ok);
            let pid1 = read_pid(&root_inproc.join("r1.req.json.pid"));
            assert!(pid_is_running(pid1));
            shutdown_workers();
            assert!(wait_pid_dead(pid1, Duration::from_secs(2)), "shutdown_workers left pid {pid1} alive");

            let req2 = root_inproc.join("r2.req.json");
            assert_eq!(serve::run(&exe, &root_inproc, &req2), Outcome::Ok);
            let pid2 = read_pid(&root_inproc.join("r2.req.json.pid"));
            assert_ne!(pid1, pid2);
            shutdown_workers();
            assert!(wait_pid_dead(pid2, Duration::from_secs(2)), "second shutdown_workers left pid {pid2} alive");

            // 2. Subprocess exit(0) cleans up workers via atexit hook.
            let me = std::env::current_exe().expect("test exe");
            let root_exit = dir.join("exit0");
            std::fs::create_dir_all(&root_exit).unwrap();
            let st_exit = std::process::Command::new(&me)
                .args(["--exact", "rpc::serve_pool_tests::unix::serve_orphan_helper", "--nocapture", "--test-threads=1"])
                .env(ORPHAN_MODE_ENV, "exit0")
                .env(ORPHAN_EXE_ENV, &exe)
                .env(ORPHAN_ROOT_ENV, &root_exit)
                .status()
                .expect("run exit0 helper");
            assert!(st_exit.success(), "exit0 helper status: {st_exit:?}");
            let exit_pids = read_pids(&root_exit);
            assert!(!exit_pids.is_empty(), "exit0 helper must have started a worker");
            for pid in exit_pids {
                assert!(wait_pid_dead(pid, Duration::from_secs(2)), "exit0 orphan pid {pid} survived");
            }

            // 3. Subprocess abort() cleans up workers via kernel parent-death signal on Linux.
            #[cfg(target_os = "linux")]
            {
                let root_abort = dir.join("abort");
                std::fs::create_dir_all(&root_abort).unwrap();
                let st_abort = std::process::Command::new(&me)
                    .args(["--exact", "rpc::serve_pool_tests::unix::serve_orphan_helper", "--nocapture", "--test-threads=1"])
                    .env(ORPHAN_MODE_ENV, "abort")
                    .env(ORPHAN_EXE_ENV, &exe)
                    .env(ORPHAN_ROOT_ENV, &root_abort)
                    .status()
                    .expect("run abort helper");
                assert!(!st_abort.success(), "abort helper must exit abnormally");
                let abort_pids = read_pids(&root_abort);
                assert!(!abort_pids.is_empty(), "abort helper must have started a worker");
                for pid in abort_pids {
                    assert!(wait_pid_dead(pid, Duration::from_secs(2)), "abort orphan pid {pid} survived");
                }
            }

            let _ = std::fs::remove_dir_all(&dir);
        }

        fn wait_file(path: &Path, timeout: Duration) {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if path.is_file() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timed out waiting for {}", path.display());
        }

        #[test]
        fn shutdown_retires_in_flight_and_late_workers() {
            let dir = scratch_dir("shutdown-gen");
            let root = dir.join("root");
            std::fs::create_dir_all(&root).unwrap();
            let exe = write_mock_translator(&dir);

            let pool = Arc::new(Pool::new(2, 0));

            // 1. In-flight worker finishing during shutdown_pool is reaped before shutdown_pool returns.
            let req1 = root.join("req1_GATE.req.json");
            let started1 = root.join("req1_GATE.req.json.started");
            let go1 = root.join("req1_GATE.req.json.go");
            let worker_t1 = {
                let pool = Arc::clone(&pool);
                let exe = exe.clone();
                let root = root.clone();
                let req1 = req1.clone();
                std::thread::spawn(move || run_on(&pool, &exe, &root, &req1, false))
            };
            wait_file(&started1, Duration::from_secs(2));
            let pid1 = read_pid(&started1);

            let shut_a = {
                let pool = Arc::clone(&pool);
                std::thread::spawn(move || shutdown_pool(&pool))
            };
            let shut_b = {
                let pool = Arc::clone(&pool);
                std::thread::spawn(move || shutdown_pool(&pool))
            };
            std::thread::sleep(Duration::from_millis(30));
            std::fs::write(&go1, b"go").unwrap();
            shut_a.join().unwrap();
            shut_b.join().unwrap();
            assert_eq!(worker_t1.join().unwrap(), Outcome::Ok);
            assert_eq!(pool.live_count(), 0);
            assert_eq!(pool.idle_count(), 0);
            assert!(!pid_is_running(pid1), "worker pid {pid1} must already be reaped when shutdown_pool returns");

            // 2. Late pre-shutdown worker finishing after BUSY_WAIT_MS must retire via generation mismatch.
            let req2 = root.join("req2_GATE.req.json");
            let started2 = root.join("req2_GATE.req.json.started");
            let go2 = root.join("req2_GATE.req.json.go");
            let worker_t2 = {
                let pool = Arc::clone(&pool);
                let exe = exe.clone();
                let root = root.clone();
                let req2 = req2.clone();
                std::thread::spawn(move || run_on(&pool, &exe, &root, &req2, false))
            };
            wait_file(&started2, Duration::from_secs(2));
            let pid2 = read_pid(&started2);

            // Exceed BUSY_WAIT_MS so shutdown_pool returns with shutdown_waiters == 0 and bumped generation.
            shutdown_pool(&pool);
            std::fs::write(&go2, b"go").unwrap();
            assert_eq!(worker_t2.join().unwrap(), Outcome::Ok);
            assert_eq!(pool.idle_count(), 0, "stale-generation worker must not re-enter idle");
            assert_eq!(pool.live_count(), 0);
            assert!(wait_pid_dead(pid2, Duration::from_secs(2)), "stale-generation worker pid {pid2} must retire");

            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
