//! `dxbc-shader-translator`, the GPL program that translates the original D2R shaders.
//!
//! The viewer (MIT, `d2r-shader-client`) writes a request file and runs
//! `dxbc-shader-translator run <cache root> <request file>`. This program reads the request, rebuilds
//! the GPL arguments from it (original slices from the blob store, contracts by their serde form,
//! capabilities by re-sealing their recipe), runs the unchanged function of `d2r-shader-iridia` /
//! `d2r-iridia-terrain` and writes its result next to the request (temporary file + rename).
//!
//! Every conversion between the client's types and the GPL types is checked: the converted value
//! must serialize to the same JSON as its source, so a schema difference is an error, never silent.
//!
//! Commands:
//! - `run <cache root> <request.req.json>`: one request (exit 0 = result written);
//! - `identity`: prints this program's identity answer and its SHA-256 folder name;
//! - `warm <cache root>`: translates every logged request of this PC that has no result for this
//!   program build yet (the viewer starts it in the background during the logo).
//!
//! Output is game-derived data written on the user's PC only; it is never shipped.

use d2r_iridia_terrain::terrain_iridia as terrain_backend;
use d2r_shader_client as c;
use d2r_shader_iridia as g;
use c::rpc::{self, CapRecipe, Envelope, Request, Response, SealInfo, WireError, WireSource};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod transid;
#[cfg(test)]
mod transid_tests;
mod built {
    include!(concat!(env!("OUT_DIR"), "/translation_build.rs"));
}

type R<T> = Result<T, WireError>;

fn transport(m: impl std::fmt::Display) -> String {
    format!("PRETRANS ERROR (translator): {m}")
}

/// GPL error -> wire.
fn gerr(e: g::Error) -> WireError {
    match e {
        g::Error::Invalid(s) => WireError::Invalid(s),
        g::Error::Identity(s) => WireError::Identity(s),
        g::Error::Unsupported(s) => WireError::Unsupported(s),
        g::Error::Validation(s) => WireError::Validation(s),
        g::Error::Io(s) => WireError::Io(s),
    }
}

/// Converts between the client's and the GPL definitions of one type through its serde form and
/// requires the result to serialize to the same JSON.
fn conv<A: Serialize, B: Serialize + DeserializeOwned>(what: &str, a: &A) -> Result<B, String> {
    let v = serde_json::to_value(a).map_err(|e| transport(format!("{what}: {e}")))?;
    let b: B = serde_json::from_value(v.clone()).map_err(|e| transport(format!("{what}: {e}")))?;
    if serde_json::to_value(&b).map_err(|e| transport(format!("{what}: {e}")))? != v {
        return Err(transport(format!("{what}: client and translator serde forms differ")));
    }
    Ok(b)
}
fn value(what: &str, a: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(a).map_err(|e| transport(format!("{what}: {e}")))
}

struct Ctx {
    root: PathBuf,
}
impl Ctx {
    fn blob(&self, sha: &str) -> Result<Vec<u8>, String> {
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(transport(format!("blob name {sha:?}")));
        }
        let p = rpc::blob_path(&self.root, sha);
        let b = std::fs::read(&p).map_err(|e| transport(format!("blob {}: {e}", p.display())))?;
        if c::sha256(&b) != sha {
            return Err(transport(format!("blob {} content differs from its name", p.display())));
        }
        Ok(b)
    }
    fn source(&self, w: &WireSource) -> Result<R<g::SourceShader>, String> {
        let identity: g::SourceIdentity = conv("source identity", &w.identity)?;
        let bytes: Arc<[u8]> = self.blob(&w.bytes)?.into();
        Ok(g::SourceShader::from_authenticated_slice(identity, bytes).map_err(gerr))
    }
    fn files(&self, files: &BTreeMap<String, String>) -> Result<BTreeMap<String, Vec<u8>>, String> {
        files.iter().map(|(k, v)| Ok((k.clone(), self.blob(v)?))).collect()
    }
}

/// A rebuilt capability (owners keep their projection alive).
enum Cap {
    Caller(g::caller_projection::CallerCapability),
    Foliage(g::caller_projection::foliage_policy::FoliageCapability),
    MapAlpha(g::caller_projection::map_alpha_threshold::MapAlphaThresholdCapability),
    MapStandard(g::caller_projection::standard_map::MapStandardCapability),
    MapVariant(g::caller_projection::map_variant_body::MapVariantBodyCapability),
    MapLava(g::caller_projection::map_lava::MapLavaCapability),
    MapRoofWeighted(g::caller_projection::map_roof_weighted::MapRoofWeightedCapability),
    MapGlass(g::caller_projection::map_glass::MapGlassCapability),
}
impl Cap {
    fn caller(&self) -> Result<&g::caller_projection::CallerCapability, String> {
        match self {
            Cap::Caller(c) => Ok(c),
            Cap::Foliage(f) => Ok(f.projection()),
            Cap::MapAlpha(m) => Ok(m.projection()),
            Cap::MapVariant(m) => Ok(m.projection()),
            Cap::MapLava(m) => Ok(m.projection()),
            Cap::MapRoofWeighted(m) => Ok(m.projection()),
            Cap::MapGlass(m) => Ok(m.projection()),
            Cap::MapStandard(_) => Err(transport("the map Standard capability exposes no caller projection")),
        }
    }
}
/// Rebuilds a capability. Outer `Err` = transport; inner = the seal's own refusal.
fn build(ctx: &Ctx, r: &CapRecipe) -> Result<R<Cap>, String> {
    use g::caller_projection as cp;
    macro_rules! src {
        ($w:expr) => {
            match ctx.source($w)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            }
        };
    }
    Ok(match r {
        CapRecipe::Caller { profile, fixtures, unit_t4 } => {
            let fixtures: Vec<cp::NullImageFixture> = conv("fixtures", fixtures)?;
            let t4 = match unit_t4 {
                Some(b) => Some(ctx.blob(b)?),
                None => None,
            };
            cp::CallerCapability::seal(profile, fixtures, t4.as_deref().map(|t4| cp::UnitConsumedBytes { t4 })).map(Cap::Caller).map_err(WireError::Message)
        }
        CapRecipe::Act1SelectSkin { fixtures } => {
            cp::CallerCapability::seal_act1_select_skin(conv("fixtures", fixtures)?)
                .map(Cap::Caller).map_err(WireError::Message)
        }
        CapRecipe::Waves { images, buffers } => {
            cp::CallerCapability::seal_waves(conv("fixtures", images)?, conv("buffer fixtures", buffers)?).map(Cap::Caller).map_err(WireError::Message)
        }
        CapRecipe::Foliage { vs, ps, fixtures, t4, units } => {
            let (vs, ps) = (src!(vs), src!(ps));
            let fixtures: Vec<cp::NullImageFixture> = conv("fixtures", fixtures)?;
            let t4 = ctx.blob(t4)?;
            match units {
                None => cp::foliage_policy::FoliageCapability::seal(&vs, &ps, fixtures, &t4),
                Some((t5, t8)) => cp::foliage_policy::FoliageCapability::seal_unit_lights(&vs, &ps, fixtures, &t4, &ctx.blob(t5)?, &ctx.blob(t8)?),
            }
            .map(Cap::Foliage)
            .map_err(gerr)
        }
        CapRecipe::MapAlpha { vs, ps, null_images } => {
            cp::map_alpha_threshold::MapAlphaThresholdCapability::seal(&src!(vs), &src!(ps), null_images).map(Cap::MapAlpha).map_err(gerr)
        }
        CapRecipe::MapStandard { vs, ps, null_images } => {
            cp::standard_map::MapStandardCapability::seal(&src!(vs), &src!(ps), null_images).map(Cap::MapStandard).map_err(gerr)
        }
        CapRecipe::MapVariant { vs, ps, null_images } => {
            cp::map_variant_body::MapVariantBodyCapability::seal(&src!(vs), &src!(ps), null_images).map(Cap::MapVariant).map_err(gerr)
        }
        CapRecipe::MapLava { vs, ps, null_images } => {
            cp::map_lava::MapLavaCapability::seal(&src!(vs), &src!(ps), null_images).map(Cap::MapLava).map_err(gerr)
        }
        CapRecipe::MapRoofWeighted { vs, ps, null_images } => {
            cp::map_roof_weighted::MapRoofWeightedCapability::seal(&src!(vs), &src!(ps), null_images).map(Cap::MapRoofWeighted).map_err(gerr)
        }
        CapRecipe::MapGlass { vs, ps, null_images } => {
            cp::map_glass::MapGlassCapability::seal(&src!(vs), &src!(ps), null_images).map(Cap::MapGlass).map_err(gerr)
        }
        CapRecipe::Projection { of } => return build(ctx, of),
    })
}
fn seal_info(cap: &Cap) -> Result<SealInfo, String> {
    let ev = |c: &g::caller_projection::CallerCapability| -> Result<_, String> { Ok(Some(conv("evidence", c.evidence())?)) };
    Ok(match cap {
        Cap::Caller(c) => SealInfo { evidence: ev(c)?, ..Default::default() },
        Cap::Foliage(f) => SealInfo {
            evidence: ev(f.projection())?,
            consumed_t4: Some(f.consumed_t4()),
            unit_lights: f.unit_lights().map(|u| conv("unit lights", u)).transpose()?,
            receipt: Some(f.receipt()),
            receiver: Some(f.receiver()),
            null_images: None,
        },
        Cap::MapAlpha(m) => SealInfo { evidence: ev(m.projection())?, receipt: Some(m.receipt()), null_images: Some(m.null_images()), ..Default::default() },
        Cap::MapVariant(m) => SealInfo { evidence: ev(m.projection())?, receipt: Some(m.receipt()), null_images: Some(m.null_images()), ..Default::default() },
        Cap::MapLava(m) => SealInfo { evidence: ev(m.projection())?, receipt: Some(m.receipt()), null_images: Some(m.null_images()), ..Default::default() },
        Cap::MapRoofWeighted(m) => SealInfo { evidence: ev(m.projection())?, receipt: Some(m.receipt()), null_images: Some(m.null_images()), ..Default::default() },
        Cap::MapGlass(m) => SealInfo { evidence: ev(m.projection())?, receipt: Some(m.receipt()), null_images: Some(m.null_images()), ..Default::default() },
        Cap::MapStandard(_) => SealInfo::default(),
    })
}

fn identity() -> c::rpc::TranslatorIdentity {
    c::rpc::TranslatorIdentity {
        adapter_revision: g::ADAPTER_REVISION.into(),
        compute_revision: g::COMPUTE_REVISION.into(),
        consumed_build_identity: g::consumed_build_identity().map(str::to_owned),
        consumed_build_identity_sha256: g::consumed_build_identity_sha256().map(str::to_owned),
        require_consumed_build_identity: g::require_consumed_build_identity().map(str::to_owned).map_err(gerr),
        terrain_consumed_identity: d2r_iridia_terrain::require_consumed_identity().map(|(a, b)| (a.to_owned(), b.to_owned())).map_err(str::to_owned),
        qualification_plan: format!("{:?}", g::unary_carrier::QualificationPlan::default()),
    }
}

fn ok(v: Value) -> Result<Response, String> {
    Ok(Response::Ok(v))
}
fn done<T: Serialize>(what: &str, r: R<T>) -> Result<Response, String> {
    match r {
        Ok(t) => ok(value(what, &t)?),
        Err(e) => Ok(Response::Err(e)),
    }
}
/// Runs one request. Outer `Err` = transport failure (not cached by the client).
fn dispatch(ctx: &Ctx, req: &Request) -> Result<Response, String> {
    macro_rules! src {
        ($w:expr) => {
            match ctx.source($w)? {
                Ok(s) => s,
                Err(e) => return Ok(Response::Err(e)),
            }
        };
    }
    macro_rules! cap {
        ($r:expr) => {
            match build(ctx, $r)? {
                Ok(c) => c,
                Err(e) => return Ok(Response::Err(e)),
            }
        };
    }
    match req {
        Request::Identity => ok(value("identity", &identity())?),
        Request::InspectSource { source } => done("inventory", g::inspect_source(&src!(source)).map_err(gerr)),
        Request::PreparePreciseSpirv { source } => match g::prepare_precise_spirv(&src!(source)) {
            Ok(p) => ok(value("precise spirv", &precise_wire(&p)?)?),
            Err(e) => Ok(Response::Err(gerr(e))),
        },
        Request::DiagnosticWgsl { source } => match g::diagnostic_wgsl(&src!(source)) {
            Ok(d) => {
                let w = c::DiagnosticWgsl { inventory: conv("inventory", &d.inventory)?, text: d.text.clone(), sha256: d.sha256.clone(), sampling_report: d.sampling_report.clone() };
                ok(value("diagnostic wgsl", &w)?)
            }
            Err(e) => Ok(Response::Err(gerr(e))),
        },
        Request::PrepareCompute { controlled, profile, source, caller, target } => {
            let s = src!(source);
            let (caller, target): (g::resource_contract::CallerContract, g::TargetContract) = (conv("caller", caller)?, conv("target", target)?);
            let r = if *controlled { g::prepare_controlled_compute(profile, &s, &caller, &target) } else { g::prepare_compute(profile, &s, &caller, &target) }
                .and_then(|p| { p.validate_artifact()?; Ok(p) });
            done("prepared shader", r.map_err(gerr))
        }
        Request::PrepareGraphics { controlled, profile, vs, ps, vertex, fragment, draw, target, projection } => {
            let (vs, ps) = (src!(vs), src!(ps));
            let cap = match projection {
                Some(r) => Some(cap!(r)),
                None => None,
            };
            let caller = match &cap {
                Some(c) => Some(c.caller()?),
                None => None,
            };
            let (vertex, fragment): (g::resource_contract::CallerContract, g::resource_contract::CallerContract) = (conv("vertex", vertex)?, conv("fragment", fragment)?);
            let (draw, target): (g::stage_link::DrawContract, g::TargetContract) = (conv("draw", draw)?, conv("target", target)?);
            let r = if *controlled {
                g::prepare_controlled_graphics(profile, &vs, &ps, &vertex, &fragment, &draw, &target, caller)
            } else {
                g::prepare_graphics_pair(profile, &vs, &ps, &vertex, &fragment, &draw, &target, caller)
            }
            .and_then(|p| { p.validate_artifact()?; Ok(p) });
            done("prepared graphics", r.map_err(gerr))
        }
        Request::PrepareStandardMap { vs, ps, vertex, physical_fragment, draw, target, cap } | Request::PrepareFoliage { vs, ps, vertex, physical_fragment, draw, target, cap } => {
            let (vs, ps) = (src!(vs), src!(ps));
            let cap = cap!(cap);
            let (vertex, fragment): (g::resource_contract::CallerContract, g::resource_contract::CallerContract) = (conv("vertex", vertex)?, conv("fragment", physical_fragment)?);
            let (draw, target): (g::stage_link::DrawContract, g::TargetContract) = (conv("draw", draw)?, conv("target", target)?);
            let r = match (req, &cap) {
                (Request::PrepareStandardMap { .. }, Cap::MapStandard(m)) => g::prepare_standard_map_graphics(&vs, &ps, &vertex, &fragment, &draw, &target, m),
                (Request::PrepareFoliage { .. }, Cap::Foliage(f)) => g::prepare_foliage_graphics(&vs, &ps, &vertex, &fragment, &draw, &target, f),
                _ => return Err(transport(format!("{} with a capability of another kind", req.name()))),
            }
            .and_then(|p| { p.validate_artifact()?; Ok(p) });
            done("prepared graphics", r.map_err(gerr))
        }
        Request::ProjectedCallerContract { source, caller, cap } => {
            let s = src!(source);
            let cap = cap!(cap);
            let caller: g::resource_contract::CallerContract = conv("caller", caller)?;
            done("caller contract", g::projected_caller_contract(&s, &caller, cap.caller()?).map_err(gerr))
        }
        Request::ValidateShader { artifact } => {
            let p: g::PreparedShader = serde_json::from_slice(&ctx.blob(artifact)?).map_err(|e| transport(format!("artifact: {e}")))?;
            done("validation", p.validate_artifact().map_err(gerr))
        }
        Request::ValidateGraphics { artifact } => {
            let p: g::PreparedGraphics = serde_json::from_slice(&ctx.blob(artifact)?).map_err(|e| transport(format!("artifact: {e}")))?;
            done("validation", p.validate_artifact().map_err(gerr))
        }
        Request::Seal { cap } => {
            let cap = cap!(cap);
            ok(value("seal", &seal_info(&cap)?)?)
        }
        Request::TerrainLoad { files } => done("terrain load", terrain_sources(ctx, files)?.map(|_| ())),
        Request::TerrainPrefix { files } => {
            let s = match terrain_sources(ctx, files)? {
                Ok(s) => s,
                Err(e) => return Ok(Response::Err(e)),
            };
            match terrain_backend::prepare_prefix(&s).and_then(|p| { terrain_backend::validate_prefix(&s, &p)?; Ok(p) }) {
                Ok(p) => ok(value("prefix", &terrain_prefix_wire(&p)?)?),
                Err(e) => Ok(Response::Err(e.into())),
            }
        }
        Request::TerrainValidatePrefix { files, prefix } => {
            let s = match terrain_sources(ctx, files)? {
                Ok(s) => s,
                Err(e) => return Ok(Response::Err(e)),
            };
            let given: c::terrain_iridia::PrefixWire = serde_json::from_slice(&ctx.blob(prefix)?).map_err(|e| transport(format!("prefix: {e}")))?;
            let p = match terrain_backend::prepare_prefix(&s) {
                Ok(p) => p,
                Err(e) => return Ok(Response::Err(e.into())),
            };
            let mine = terrain_prefix_wire(&p)?;
            if mine.prefix != given.prefix || mine.spirv != given.spirv {
                return Err(transport("the validated prefix differs from this translator's preparation of the same sources"));
            }
            done("validate prefix", terrain_backend::validate_prefix(&s, &p).map_err(WireError::from))
        }
        Request::TerrainWitness { files, witness } => {
            let s = match terrain_sources(ctx, files)? {
                Ok(s) => s,
                Err(e) => return Ok(Response::Err(e)),
            };
            done("witness", terrain_backend::terrain_scene::load_manifest(&s, Path::new(witness)).map(|_| ()).map_err(WireError::from))
        }
        Request::TerrainPixel { files, witness, shadow, decals } => {
            let s = match terrain_sources(ctx, files)? {
                Ok(s) => s,
                Err(e) => return Ok(Response::Err(e)),
            };
            use terrain_backend::terrain_scene as ts;
            let r = match (witness, *shadow, *decals) {
                (Some(w), sh, true) => ts::load_manifest(&s, Path::new(w)).and_then(|w| ts::decal::prepare_decal_pixel(&s, &w, sh)),
                (None, sh, true) => ts::decal::prepare_decal_pixel_from_sources(&s, sh),
                (Some(w), sh, false) => ts::load_manifest(&s, Path::new(w)).and_then(|w| if sh { ts::terrain_shadow::prepare_shadow_pixel(&s, &w) } else { ts::prepare_pixel(&s, &w) }),
                (None, sh, false) => if sh { ts::terrain_shadow::prepare_shadow_pixel_from_sources(&s) } else { ts::prepare_pixel_from_sources(&s) },
            };
            match r {
                Ok(p) => ok(value("pixel", &p)?),
                Err(e) => Ok(Response::Err(e.into())),
            }
        }
    }
}

fn terrain_sources(ctx: &Ctx, files: &BTreeMap<String, String>) -> Result<R<terrain_backend::Sources>, String> {
    let files = ctx.files(files)?;
    Ok(terrain_backend::Sources::load(|p| files.get(p).cloned().ok_or_else(|| d2r_shader::ShaderError::Io(std::io::Error::other(format!("PRETRANS: terrain source {p} not in the request"))))).map_err(WireError::from))
}
fn terrain_prefix_wire(p: &terrain_backend::PreparedPrefix) -> Result<c::terrain_iridia::PrefixWire, String> {
    Ok(c::terrain_iridia::PrefixWire { prefix: value("prefix", p)?, spirv: p.spirv.clone() })
}

fn precise_wire(p: &g::precision_carrier::PreparedSpirv) -> Result<c::precision_carrier::PreparedSpirvWire, String> {
    Ok(c::precision_carrier::PreparedSpirvWire {
        words: p.words().to_vec(),
        digest: p.payload_sha256().to_owned(),
        receipt: c::precision_carrier::PrecisionReceipt {
            identity: p.receipt().identity().to_string(),
            records: p.receipt().records().iter().map(|r| format!("{r:?}")).collect(),
        },
        r2_dropped_integer_no_contraction: p.emission_report().r2_865.as_ref().map(|r| r.dropped_integer_no_contraction.clone()),
        imported_debug_sha256: c::sha256(format!("{:?}", p.imported_module()).as_bytes()),
        validate_payload: p.validate_payload(p.words()),
        controlled: match g::shader_payload::ShaderPayload::controlled(p) {
            Ok(x) => Ok(conv("controlled payload", &x)?),
            Err(e) => Err(gerr(e).into_error()),
        },
    })
}

// --------------------------------------------------------------------------------- commands --

fn own_sha256() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(transport)?;
    Ok(c::sha256(&std::fs::read(&exe).map_err(|e| transport(format!("{}: {e}", exe.display())))?))
}

/// `D2R_VERSION_TOLERANT` as both readers in the closure parse it (d2r-shader compiler.rs and
/// d2r-shader-iridia source.rs).
fn version_tolerant() -> bool {
    std::env::var_os("D2R_VERSION_TOLERANT").is_some_and(|v| !v.is_empty() && v != "0")
}

/// serde_json behaviour that a feature unification could change (key order, number text).
fn serde_probe() -> String {
    let mut m = serde_json::Map::new();
    m.insert("b".into(), Value::from(1));
    m.insert("a".into(), serde_json::from_str::<Value>("1.0000000000000002").unwrap_or(Value::Null));
    serde_json::to_string(&m).unwrap_or_default()
}

/// Everything the cache id is made of. The build part comes from build.rs; the run-time
/// part is what this process would answer differently on another PC or with another environment:
/// its identity answer (consumed build identity and qualification), D2R_VERSION_TOLERANT and a
/// serde_json probe. This build reads no other local files at run time.
fn cache_inputs(tolerant: bool) -> Value {
    serde_json::json!({
        "schema": "dxbc-shader-translator-id-v1",
        "build": built::TRANSLATION_BUILD,
        "identity": identity(),
        "version_tolerant": tolerant,
        "serde_json_probe": serde_probe(),
    })
}
fn cache_id_of(inputs: &Value) -> Result<String, String> {
    Ok(c::sha256(&rpc::canonical_json(inputs).map_err(transport)?))
}
/// The id that names this translator's cache folder (`t-<16 hex>`).
fn cache_id() -> Result<String, String> {
    cache_id_of(&cache_inputs(version_tolerant()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunOutcome {
    Written,
    /// Void `Ok(())` (`{"ok":null}`) — never stored in `bundle.bin` or `.res.json*`.
    VoidOk,
}

/// One request file: checks its key and folder, runs it and writes the result.
fn run(root: &Path, req_path: &Path, own: &str) -> Result<RunOutcome, String> {
    let bytes = std::fs::read(req_path).map_err(|e| transport(format!("{}: {e}", req_path.display())))?;
    let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|e| transport(format!("{}: {e}", req_path.display())))?;
    if envelope.schema != rpc::SCHEMA {
        return Err(transport(format!("request schema {} (this translator: {})", envelope.schema, rpc::SCHEMA)));
    }
    let (canonical, key) = rpc::request_key(&envelope).map_err(transport)?;
    let dir = rpc::translator_dir(root, own);
    let (expected_req, res) = rpc::request_paths(&dir, &key);
    let req_canon = std::fs::canonicalize(req_path).ok();
    let matched_tmp_res = req_canon
        .as_deref()
        .and_then(|rc| rpc::tmp_result_path_for(&dir, &key, rc));
    let matches_expected = req_canon.is_some()
        && (std::fs::canonicalize(&expected_req).ok() == req_canon || matched_tmp_res.is_some());
    if canonical != bytes || !matches_expected {
        return Err(transport(format!("{} is not the canonical request file of this translator build ({})", req_path.display(), expected_req.display())));
    }
    let ctx = Ctx { root: root.to_owned() };
    let response = dispatch(&ctx, &envelope.request)?;
    if response.is_void_ok() {
        if matched_tmp_res.is_none() {
            let _ = std::fs::remove_file(req_path);
        }
        return Ok(RunOutcome::VoidOk);
    }
    let out = serde_json::to_vec(&response).map_err(transport)?;
    if c::bundle::on() {
        if envelope.request.cacheable() {
            c::bundle::put(&dir, &key, &out).map_err(|e| transport(format!("bundle {}: {e}", dir.display())))?;
        } else {
            let tmp_res = matched_tmp_res.clone().unwrap_or_else(|| rpc::tmp_request_paths(&dir, &key).1);
            rpc::write_atomic(&tmp_res, &out).map_err(|e| transport(format!("{}: {e}", tmp_res.display())))?;
        }
        if matched_tmp_res.is_none() {
            let _ = std::fs::remove_file(req_path);
        }
        return Ok(RunOutcome::Written);
    }
    let written = rpc::write_result_bytes(&res, &out).map_err(|e| transport(format!("{}: {e}", res.display())))?;
    if rpc::compress_on() && written != res {
        // Redundant .req.json is removed once compressed .res.json.zst is committed on disk.
        let _ = std::fs::remove_file(req_path);
    }
    Ok(RunOutcome::Written)
}

/// One process for many requests. Reads one request file path per line from standard input, runs it as
/// `run` does (same checks, same result file) and answers one line on standard output: the mark
/// [`rpc::SERVE_ANSWER`] and `ok` / `ok_null`, or `err` when the run failed or panicked (the mark sets the answer apart from
/// anything a translation prints). The viewer then runs that request again as a `run` process, which prints the error as before,
/// and starts no further request on this process. Ends when standard input closes (the viewer ended or dropped the
/// worker). Warnings of a request go to standard error as they come.
fn serve(root: &Path, own: &str) -> Result<(), String> {
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let path = line.trim();
        if path.is_empty() {
            continue;
        }
        let ran = std::panic::catch_unwind(|| run(root, Path::new(path), own));
        let answer = match ran {
            Ok(Ok(RunOutcome::Written)) => "ok",
            Ok(Ok(RunOutcome::VoidOk)) => rpc::SERVE_OK_NULL,
            _ => "err",
        };
        if writeln!(out, "{} {answer}", rpc::SERVE_ANSWER).and_then(|()| out.flush()).is_err() || answer == "err" {
            break;
        }
    }
    Ok(())
}

/// Ends this worker with the client that started it ([`rpc::SERVE_PARENT_ENV`]), also in the middle of a request.
#[cfg(target_os = "linux")]
fn end_with_parent() {
    const PR_SET_PDEATHSIG: core::ffi::c_int = 1;
    const SIGTERM: core::ffi::c_ulong = 15;
    unsafe extern "C" {
        fn prctl(option: core::ffi::c_int, ...) -> core::ffi::c_int;
    }
    let Some(parent) = std::env::var(rpc::SERVE_PARENT_ENV).ok().and_then(|p| p.parse::<u32>().ok()) else { return };
    // SAFETY: PR_SET_PDEATHSIG only sets this process's own parent-death signal.
    let status = unsafe { prctl(PR_SET_PDEATHSIG, SIGTERM, 0 as core::ffi::c_ulong, 0 as core::ffi::c_ulong, 0 as core::ffi::c_ulong) };
    // The client may have ended before the call above.
    if status != 0 || std::os::unix::process::parent_id() != parent {
        std::process::exit(1);
    }
}

/// Every logged request of this PC without a result for this translator build, on a few worker
/// threads. A request another process holds the lock of (the viewer's own call) is skipped.
/// The viewer holds the write end of this process's standard input. When it ends
/// (normal exit, crash or a stop from the task manager), the read returns its end and this process
/// exits at once. Request locks are delete-on-close handles, so none stays behind; a result being
/// written is a temporary file that is never renamed into place, so no partial result exists.
fn stop_when_stdin_closes() {
    std::thread::spawn(|| {
        use std::io::Read;
        let mut sink = [0u8; 64];
        let mut stdin = std::io::stdin().lock();
        while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
        eprintln!("PRETRANS warm: the viewer ended; warm-up stopped");
        std::process::exit(0);
    });
}
fn warm(root: &Path, own: &str) -> Result<(usize, usize), String> {
    // A program's scoped list (`rpc::start_warm_program`) replaces the whole request log.
    let list = std::env::var_os(rpc::WARM_LIST_ENV).filter(|v| !v.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(|| root.join("requests.log"));
    let log = std::fs::read_to_string(list).unwrap_or_default();
    let dir = rpc::translator_dir(root, own);
    // Requests written with another request schema (an earlier or later program build beside this
    // translator) cannot be run by this build; the schema is part of a request's key, so this build is never asked
    // for them either. They were copied into this build's folder and refused at every start (3,264 error lines per
    // run after the v2 schema). Their keys are kept in one list of this build, so a later warm-up skips them
    // without opening their files.
    let stale_list = dir.join("stale-schema1204.log");
    let stale: std::collections::BTreeSet<String> = std::fs::read_to_string(&stale_list).map(|l| l.lines().map(str::to_owned).collect()).unwrap_or_default();
    let new_stale = std::sync::Mutex::new(Vec::<String>::new());
    let current = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).ok().is_some_and(|v| v.get("schema").and_then(Value::as_str) == Some(rpc::SCHEMA));
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = Vec::new();
    for line in log.lines() {
        // `t-<build>/<kk>/<key>`: the key names the request content; this build has its own folder.
        let Some(key) = line.rsplit('/').next().filter(|k| k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit())) else { continue };
        if stale.contains(key) {
            continue;
        }
        if seen.insert(key.to_owned()) && !rpc::cached_result_exists(&dir, key, &rpc::request_paths(&dir, key).1) {
            pending.push((key.to_owned(), root.join(line).with_extension("req.json")));
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (done_n, failed) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
    let workers = std::thread::available_parallelism().map(|n| (n.get() / 4).clamp(1, 4)).unwrap_or(1);
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| {
                while let Some((key, old)) = pending.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let (req, res) = rpc::request_paths(&dir, key);
                    let Some(_lock) = rpc::Lock::try_take(&res) else { continue };
                    if !req.exists() {
                        match std::fs::read(old) {
                            Ok(b) if !current(&b) => {
                                new_stale.lock().unwrap_or_else(|p| p.into_inner()).push(key.clone());
                                continue;
                            }
                            Ok(b) if rpc::write_atomic(&req, &b).is_ok() => {}
                            _ => continue,
                        }
                    } else if std::fs::read(&req).is_ok_and(|b| !current(&b)) {
                        // Copied here by a warm-up before this check: not a request of this build.
                        let _ = std::fs::remove_file(&req);
                        new_stale.lock().unwrap_or_else(|p| p.into_inner()).push(key.clone());
                        continue;
                    }
                    match run(root, &req, own) {
                        Ok(_) => done_n.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                        Err(e) => {
                            eprintln!("{e}");
                            failed.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        }
                    };
                }
            });
        }
    });
    let new_stale = new_stale.into_inner().unwrap_or_else(|p| p.into_inner());
    if !new_stale.is_empty() {
        use std::io::Write;
        let text: String = new_stale.iter().map(|k| format!("{k}
")).collect();
        let kept = std::fs::OpenOptions::new().create(true).append(true).open(&stale_list).and_then(|mut f| f.write_all(text.as_bytes())).is_ok();
        eprintln!("PRETRANS warm: {} logged requests have another request schema than this translator ({}) and were skipped{}",
            new_stale.len(), rpc::SCHEMA, if kept { format!("; listed in {}", stale_list.display()) } else { String::new() });
    }
    Ok((done_n.into_inner(), failed.into_inner()))
}

/// Every cached result of this translator build is translated again in this process and
/// compared byte for byte with the stored result (`<key>.res.json.zst` or `<key>.res.json`). Returns (equal, differ).
fn verify(root: &Path, own: &str) -> Result<(usize, usize), String> {
    let dir = rpc::translator_dir(root, own);
    let mut results = std::collections::BTreeSet::new();
    for kk in std::fs::read_dir(&dir).map_err(|e| transport(format!("{}: {e}", dir.display())))?.flatten() {
        for f in std::fs::read_dir(kk.path()).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if let Some(key) = name.strip_suffix(".res.json.zst").or_else(|| name.strip_suffix(".res.json")) {
                results.insert(key.to_owned());
            }
        }
    }
    let ctx = Ctx { root: root.to_owned() };
    let (mut equal, mut differ, mut skipped) = (0, 0, 0);
    for key in &results {
        let (req, res) = rpc::request_paths(&dir, key);
        if !req.is_file() {
            skipped += 1;
            continue;
        }
        let stored = rpc::read_result_bytes(&res).map_err(|e| transport(format!("{}: {e}", res.display())))?;
        let bytes = std::fs::read(&req).map_err(|e| transport(format!("{}: {e}", req.display())))?;
        let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|e| transport(format!("{}: {e}", req.display())))?;
        let again = serde_json::to_vec(&dispatch(&ctx, &envelope.request)?).map_err(transport)?;
        if again == stored {
            equal += 1;
        } else {
            differ += 1;
            eprintln!("PRETRANS VERIFY DIFFER {} {key} ({} vs {} bytes) {}", envelope.request.name(), stored.len(), again.len(), String::from_utf8_lossy(&again[..again.len().min(300)]));
        }
    }
    if skipped > 0 {
        eprintln!("PRETRANS verify: {skipped} compressed entries had no retained .req.json and were skipped");
    }
    Ok((equal, differ))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "linux")]
    if args.get(1).is_some_and(|a| a == rpc::SERVE_ARG) {
        end_with_parent();
    }
    let code = match args.get(1).map(String::as_str) {
        Some("run") if args.len() == 4 => cache_id().and_then(|own| run(Path::new(&args[2]), Path::new(&args[3]), &own)).map(|outcome| {
            if outcome == RunOutcome::VoidOk {
                println!("{}", rpc::VOID_OK_SENTINEL);
            }
            0
        }),
        // The viewer reads its cache folder from this line (`rpc::CacheIdLine`).
        Some("cache-id") if args.len() == 2 => cache_id().map(|id| {
            println!("{}", serde_json::json!({"cache_id": id, "folder": format!("t-{}", &id[..16])}));
            0
        }),
        Some("identity") => own_sha256().and_then(|own| {
            let inputs = cache_inputs(version_tolerant());
            let id = cache_id_of(&inputs)?;
            println!(
                "{}",
                serde_json::json!({"cache_id": id, "folder": format!("t-{}", &id[..16]), "cache_inputs": inputs,
                    "build_inputs": built::TRANSLATION_BUILD_LINES, "translator_sha256": own, "identity": identity()})
            );
            Ok(0)
        }),
        Some("warm") if args.len() == 3 || (args.len() == 4 && args[3] == rpc::WARM_PARENT_FLAG) => cache_id().and_then(|own| {
            if args.len() == 4 {
                stop_when_stdin_closes();
            }
            warm(Path::new(&args[2]), &own)
        }).map(|(n, f)| {
            eprintln!("PRETRANS warm: {n} translated, {f} failed");
            i32::from(f > 0)
        }),
        Some(rpc::SERVE_ARG) if args.len() == 3 => cache_id().and_then(|own| serve(Path::new(&args[2]), &own)).map(|()| 0),
        Some("verify") if args.len() == 3 => cache_id().and_then(|own| verify(Path::new(&args[2]), &own)).map(|(e, d)| {
            println!("PRETRANS verify: {e} equal, {d} differ");
            i32::from(d > 0)
        }),
        _ => Err("usage: dxbc-shader-translator run <cache root> <request.req.json> | serve <cache root> | cache-id | identity | warm <cache root> [--until-stdin-closes] | verify <cache root>".into()),
    };
    match code {
        Ok(c) => std::process::exit(c),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    }
}

/// Proof 1 (CPU, no game files): the client's mirrored definitions and the GPL definitions have one
/// serde form. Every argument and result also passes `conv` (strict) at run time, and the client
/// re-serializes every decoded result (see `rpc::decode`).
#[cfg(test)]
mod proof1 {
    use super::*;

    fn both_ways<C: Serialize + DeserializeOwned, G: Serialize + DeserializeOwned>(what: &str, client: &C) {
        let gpl: G = conv(what, client).unwrap();
        let back: C = conv(what, &gpl).unwrap();
        assert_eq!(serde_json::to_vec(&back).unwrap(), serde_json::to_vec(client).unwrap(), "{what}");
        assert_eq!(serde_json::to_vec(&gpl).unwrap(), serde_json::to_vec(client).unwrap(), "{what}");
    }

    fn target(compute: bool) -> c::TargetContract {
        c::TargetContract {
            revision: c::COMPUTE_REVISION.into(),
            backend: "vulkan".into(),
            max_bind_groups: 4,
            max_bindings_per_bind_group: 1000,
            max_uniform_buffer_binding_size: 65536,
            max_storage_buffer_binding_size: 1 << 27,
            compute: compute.then_some(c::ComputeLimits { max_invocations_per_workgroup: 256, max_workgroup_size: [256, 256, 64], max_workgroup_storage_size: 16384 }),
        }
    }

    #[test]
    fn target_contract() {
        both_ways::<_, g::TargetContract>("target", &target(false));
        both_ways::<_, g::TargetContract>("target compute", &target(true));
    }

    #[test]
    fn source_identity() {
        for stage in [c::Stage::Vertex, c::Stage::Fragment, c::Stage::Compute] {
            let id = c::SourceIdentity {
                path: "data/hd/shaders/x.fxc".into(),
                resource_sha256: "a".repeat(64),
                resource_bytes: 4096,
                offset: 16,
                byte_count: 1024,
                dxbc_sha256: "b".repeat(64),
                stage,
            };
            both_ways::<_, g::SourceIdentity>("source identity", &id);
        }
    }

    #[test]
    fn errors() {
        let all = [g::Error::Invalid("i".into()), g::Error::Identity("d".into()), g::Error::Unsupported("u".into()), g::Error::Validation("v".into()), g::Error::Io("o".into())];
        for e in all {
            let text = format!("{e:?}");
            let client = gerr(e).into_error();
            assert_eq!(format!("{client:?}"), text);
            let wire = serde_json::to_vec(&client).unwrap();
            let again: c::Error = serde_json::from_slice(&wire).unwrap();
            assert_eq!(again, client);
        }
    }

    #[test]
    fn identity_revisions() {
        assert_eq!(c::ADAPTER_REVISION, g::ADAPTER_REVISION);
        assert_eq!(c::COMPUTE_REVISION, g::COMPUTE_REVISION);
        assert_eq!(c::PAIR_SCHEMA, g::PAIR_SCHEMA);
        assert_eq!(c::GRAPHICS_SCHEMA, g::GRAPHICS_SCHEMA);
        assert_eq!(c::ICE_PROFILE, g::ICE_PROFILE);
        assert_eq!(c::caller_projection::CALLER_REVISION, g::caller_projection::CALLER_REVISION);
        assert_eq!(c::terrain_iridia::REVISION, terrain_backend::REVISION);
    }

    /// Request envelopes are canonical: the key file holds exactly the canonical bytes.
    #[test]
    fn request_canonical() {
        let req = Request::Identity;
        let env = Envelope { schema: rpc::SCHEMA.into(), request: req };
        let (bytes, key) = rpc::request_key(&env).unwrap();
        let back: Envelope = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(rpc::request_key(&back).unwrap(), (bytes, key));
    }
}
