//! Direct in-memory `.particles` binding and
//! direct BCn `.texture` parsing from native CASC without any 600-frame `.pack` bake or PNG mirror.
//!
//! Instead of running a 600-frame PVM capture and emitting `max_particles` duplicate `ParticleRecord`
//! folders per renderer (3.3–11.3 GiB on disk in `<prepared>/cast-sorc@*`), this module binds
//! each `.particles` program once (`EffectProgram::bind`), performs the exact static per-renderer
//! shader/material/geometry/sidecar setup of `packaging`, and emits **one template `ParticleRecord` per
//! active `(layer, renderer, mesh_group)`** entirely in memory:
//! - VS/PS DXBC bytes live inline on `ParticleRecord::container_bytes` (zero disk `.d12`/`.pack`).
//! - Texture slots keep their original `data/.../*.texture` CASC paths and upload directly as BCn
//!   GPU textures with stored mip chains (zero CPU BCn decode or PNG encode/decode).
//! - At runtime, `NativeEffect::frames_indexed` packages every live particle / ribbon segment
//!   dynamically against its single template record index, rendered through `particle_gpu`'s growable
//!   `Ring` and automatic `batch` batching (zero pre-baked particle capacity cap).
//!
//! Off: `D2R_CAST_DIRECT_PVM=0` restores the legacy `CastSorc` `.pack` prepared entry for A/B.
use super::*;
use crate::map_particles::{
    DirectEffect, DirectTemplate, DirectTexMode, ParticleEffect, ParticleFrameStore, ParticleRecord,
    atlas_vertices, default_mesh, enchant, skull,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Env kill-switch for direct in-memory PVM cast binding (`=0` restores legacy `CastSorc` `.pack`).
pub const DIRECT_PVM_ENV: &str = "D2R_CAST_DIRECT_PVM";

/// On unless `D2R_CAST_DIRECT_PVM=0`.
pub fn direct_pvm_on() -> bool {
    std::env::var(DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Env kill-switch for direct in-memory PVM binding of core particle sets (`prep-orbs`,
/// `prep-particles`, `prep-particles-lit`, `prep-diablo`), eliminating
/// ~30.6 MiB / 542 files of 600-frame `.pack` bakes. Off: `D2R_CORE_DIRECT_PVM=0`,
/// `D2R_CAST_DIRECT_PVM=0`, or `D2R_PREPARED=0`.
pub const CORE_DIRECT_PVM_ENV: &str = "D2R_CORE_DIRECT_PVM";

/// On unless `D2R_CORE_DIRECT_PVM=0`, `D2R_CAST_DIRECT_PVM=0`, or `D2R_PREPARED=0`.
pub fn core_direct_pvm_on() -> bool {
    direct_pvm_on()
        && std::env::var("D2R_PREPARED").map_or(true, |v| v.trim() != "0")
        && std::env::var(CORE_DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Env kill-switch for direct in-memory PVM binding of Bestiary preview/ambient/object/knight/Diablo
/// particle programs (zero `.d12`/`.pack`/`.png` writes). Off: `D2R_BESTIARY_DIRECT_PVM=0` or
/// `D2R_CAST_DIRECT_PVM=0`.
pub const BESTIARY_DIRECT_PVM_ENV: &str = "D2R_BESTIARY_DIRECT_PVM";

/// On unless `D2R_BESTIARY_DIRECT_PVM=0` or `D2R_CAST_DIRECT_PVM=0`.
pub fn bestiary_direct_pvm_on() -> bool {
    direct_pvm_on()
        && std::env::var(BESTIARY_DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Env kill-switch for direct in-memory PVM binding of late-discovered map/object `.particles`
/// programs (`late_fx`), eliminating loose `prep-fx-*` `.d12`/`.png` dumps during gameplay.
/// Off: `D2R_LATE_FX_DIRECT_PVM=0` or `D2R_CAST_DIRECT_PVM=0`.
pub const LATE_FX_DIRECT_PVM_ENV: &str = "D2R_LATE_FX_DIRECT_PVM";

/// On unless `D2R_LATE_FX_DIRECT_PVM=0` or `D2R_CAST_DIRECT_PVM=0`.
pub fn late_fx_direct_pvm_on() -> bool {
    direct_pvm_on()
        && std::env::var(LATE_FX_DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Bind one late-discovered map/object `.particles` program directly in memory from
/// CASC via `DirectSession::shared` (0 `.d12`/`.png` disk writes, matching `late_fx::Job`
/// options and `D2R_MAP_NATIVE_AXES`).
pub fn bind_late_fx_direct(
    root: &Path,
    source: &str,
    key: &str,
    owner: Option<([f32; 4], u32)>,
    lit: bool,
) -> std::result::Result<Arc<ParticleEffect>, String> {
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
    let session = DirectSession::shared(&root.join(".local/extracted")).map_err(|e| e.0)?;
    let options = PackOptions {
        soft_all_records: true,
        painted_meshes: true,
        axial_quads: true,
        ..Default::default()
    };
    let object = owner.is_some();
    let sim = InstanceConfig {
        seed: if object {
            SeedPolicy::Native { root_word: 0 }
        } else {
            SeedPolicy::Reference
        },
        slot_rule: SlotRule::ReferenceAddsSlot,
        owner_q: owner.map(|(q, _)| q),
        object_state: owner.map(|(_, s)| s as i32),
        native_axes: std::env::var_os("D2R_MAP_NATIVE_AXES").map_or(true, |v| v != "0"),
        ..Default::default()
    };
    let spec = EffectSpec {
        key: key.to_string(),
        source: source.to_string(),
        frames: 600,
        sim,
        soft_ps: true,
        atlas_screen_aligned: !object,
        lit,
        withhold_capsule_quads: false,
    };
    bind_direct_effect_in(&session, &spec, &options, None, "latefx").map_err(|e| e.0)
}

/// mem-footprint 1212: bound `.particles` programs shared between bindings of the same source.
///
/// Census (Druid 1080p camp, heap sampled by call stack): the programs bound here held about 1 GB of heap at the
/// camp, one `EffectProgram` (its whole decoded PKB `Model`) per binding, and the same source is bound once per
/// spec, namespace and catalogue (cast, camp, object, vis). A program is immutable once bound (the instances own
/// their pools), so bindings of one source with the same object-model override now share one `Arc`. The table
/// holds `Weak`s: a program leaves memory with its last effect, as before. `D2R_PVM_SHARE=0` binds a fresh
/// program per call (the former path; the table still counts what would have been shared).
pub mod share {
    use super::{DirectSession, Result, bad};
    use d2r_particles::pvm::EffectProgram;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{Arc, Mutex, OnceLock, Weak};

    /// The switch of [`on`].
    pub const ENV: &str = "D2R_PVM_SHARE";
    /// On unless `D2R_PVM_SHARE=0` (read once).
    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| from_env(std::env::var(ENV).ok().as_deref()))
    }
    /// The decision of [`on`] for a `D2R_PVM_SHARE` value (`None` = unset).
    pub fn from_env(v: Option<&str>) -> bool {
        v.is_none_or(|v| v.trim() != "0")
    }

    type Key = (std::path::PathBuf, String, bool);
    static TABLE: Mutex<Option<HashMap<Key, Weak<EffectProgram>>>> = Mutex::new(None);
    /// Bind calls, programs bound, calls served by a live program (or, switched off, that could have been).
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static BOUND: AtomicU64 = AtomicU64::new(0);
    static SHARED: AtomicU64 = AtomicU64::new(0);

    fn live(key: &Key) -> Option<Arc<EffectProgram>> {
        let g = TABLE.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref()?.get(key)?.upgrade()
    }

    /// The program of `source` (`object_model`: with `bind_object_model`), bound once while any binding holds it.
    pub fn program(s: &DirectSession, source: &str, object_model: bool) -> Result<Arc<EffectProgram>> {
        CALLS.fetch_add(1, Relaxed);
        let key: Key = (s.legacy.clone(), source.to_ascii_lowercase(), object_model);
        let share = on();
        if let Some(p) = live(&key) {
            SHARED.fetch_add(1, Relaxed);
            if share {
                return Ok(p);
            }
        }
        let bytes = s.game(source)?;
        let mut program = EffectProgram::bind(&bytes).map_err(|e| bad(format!("{source}: {e:?}")))?;
        drop(bytes);
        if object_model {
            program.bind_object_model().map_err(|e| bad(e.0))?;
        }
        BOUND.fetch_add(1, Relaxed);
        let program = Arc::new(program);
        let mut g = TABLE.lock().unwrap_or_else(|e| e.into_inner());
        let t = g.get_or_insert_with(HashMap::new);
        if share {
            // Another thread may have bound the same source meanwhile: keep the first.
            if let Some(p) = t.get(&key).and_then(Weak::upgrade) {
                return Ok(p);
            }
        }
        if t.get(&key).is_none_or(|w| w.strong_count() == 0) {
            t.insert(key, Arc::downgrade(&program));
        }
        if t.len() > 64 && t.len().is_power_of_two() {
            t.retain(|_, w| w.strong_count() > 0);
        }
        Ok(program)
    }

    /// One line for the census: calls, programs bound, shared calls, live programs in the table.
    pub fn census() -> String {
        let g = TABLE.lock().unwrap_or_else(|e| e.into_inner());
        let live = g.as_ref().map_or(0, |t| t.values().filter(|w| w.strong_count() > 0).count());
        format!(
            "pvm share {}: bind calls {}, programs bound {}, calls on a live program {}, live distinct programs {live}",
            if on() { "on" } else { "off (D2R_PVM_SHARE=0)" },
            CALLS.load(Relaxed),
            BOUND.load(Relaxed),
            SHARED.load(Relaxed)
        )
    }
}

/// mem-footprint 1212: the shared session's file cache (entries and bytes by extension) and model caches, for the
/// census.
pub fn session_census() -> String {
    let g = lock(&SHARED_SESSION);
    let Some((_, _, s)) = g.as_ref() else { return "direct shared session: none".into() };
    let mut by: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for (k, v) in lock(&s.files).iter() {
        let ext = k.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let e = by.entry(ext).or_default();
        e.0 += 1;
        e.1 += v.len();
    }
    let files: Vec<String> = by.iter().map(|(k, (n, b))| format!("{k} {n} = {:.1} MB", *b as f64 / 1048576.0)).collect();
    format!(
        "direct shared session files: {}; models {}, tangents {}; texture facts{} {}",
        files.join(", "),
        lock(&s.models).len(),
        lock(&s.tangents).len(),
        if texmeta::on() { "" } else { " (D2R_PVM_TEXMETA=0: whole files kept)" },
        lock(&s.tex_meta).len()
    )
}

/// mem-footprint 1212: the direct-PVM session keeps only the facts it reads of a texture file, not the file. Census
/// (Druid camp and Blood Moor, 1080p and 4K): the whole files were 539 textures = 183.7 MB held for the session, read
/// only for these three facts; the textures themselves are uploaded by their own path. `D2R_PVM_TEXMETA=0` keeps
/// the files.
pub mod texmeta {
    use std::sync::OnceLock;

    pub const ENV: &str = "D2R_PVM_TEXMETA";

    pub fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| from_env(std::env::var(ENV).ok().as_deref()))
    }

    /// Off only for `0`.
    pub fn from_env(v: Option<&str>) -> bool {
        v.map_or(true, |v| v.trim() != "0")
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TexMeta {
        /// More than one stored mip and a BC3 or BC4 source view (DXGI 77, 78, 80), as `supports_native_mips` read it.
        pub native_mips: bool,
        /// Byte 4 of the file (62 marks an sRGB albedo in `dmesh_srgb`).
        pub byte4: Option<u8>,
    }

    impl TexMeta {
        pub fn of(bytes: &[u8]) -> Self {
            let native_mips = (|| {
                let tex = d2r_assets::texture::read_texture(bytes).ok()?;
                if tex.mips.len() <= 1 {
                    return Some(false);
                }
                let fmt = tex.source_view_format().ok()?;
                Some(matches!(fmt.dxgi_format(), 77 | 78 | 80))
            })()
            .unwrap_or(false);
            Self { native_mips, byte4: bytes.get(4).copied() }
        }
    }
}

/// Shared, thread-safe in-memory asset/shader session for binding cast `.particles` programs
/// directly from CASC (`d2r_assets::gamefiles::read_under`). Built once per cast load and
/// shared across parallel binding threads.
pub struct DirectSession {
    legacy: PathBuf,
    uber: Mutex<Option<Arc<Uber>>>,
    uber_init: Mutex<()>,
    packing: std::sync::atomic::AtomicBool,
    files: Mutex<HashMap<String, Arc<[u8]>>>,
    models: Mutex<HashMap<String, Arc<Vec<mesh::Part>>>>,
    tangents: Mutex<HashMap<String, Arc<Vec<Vec<u8>>>>>,
    /// mem-footprint 1212: what the binding reads of a texture file (see [`texmeta`]), per path.
    tex_meta: Mutex<HashMap<String, texmeta::TexMeta>>,
}

/// Double-checked single-flight initializer so concurrent callers after `release_idle` load once.
fn get_or_init_single_flight<T, E>(
    slot: &Mutex<Option<Arc<T>>>,
    init_guard: &Mutex<()>,
    load: impl FnOnce() -> std::result::Result<Arc<T>, E>,
) -> std::result::Result<Arc<T>, E> {
    if let Some(v) = lock(slot).as_ref() {
        return Ok(Arc::clone(v));
    }
    let _init = lock(init_guard);
    if let Some(v) = lock(slot).as_ref() {
        return Ok(Arc::clone(v));
    }
    let built = load()?;
    let mut g = lock(slot);
    Ok(Arc::clone(g.get_or_insert(built)))
}

/// Env kill-switch for sharing one process-wide `DirectSession` (avoids re-reading ~160 MB
/// of PopcornFX uber `.bin` shaders across `camp_fx`, `object_fx`, `rain`, `vis`,
/// `cast`, and Act-to-Act travel / rejoins). Off: `D2R_DIRECT_SESSION_SHARE=0`.
pub const SHARED_SESSION_ENV: &str = "D2R_DIRECT_SESSION_SHARE";

fn shared_session_on() -> bool {
    std::env::var(SHARED_SESSION_ENV).map_or(true, |v| v.trim() != "0")
}

static SHARED_SESSION: Mutex<Option<(bool, PathBuf, Arc<DirectSession>)>> = Mutex::new(None);
static SHARED_SESSION_INIT: Mutex<()> = Mutex::new(());

impl DirectSession {
    fn load_uber(legacy: &Path) -> Result<Arc<Uber>> {
        let read = |rel: &str| -> Result<Arc<[u8]>> {
            d2r_assets::gamefiles::read_under(legacy, rel)
                .map(Arc::from)
                .map_err(|e| bad(format!("{rel}: {e}")))
        };
        Uber::new_parallel(&read).map(Arc::new)
    }

    pub fn new(legacy: &Path) -> Result<Self> {
        let uber = Self::load_uber(legacy)?;
        Ok(Self {
            legacy: legacy.to_path_buf(),
            uber: Mutex::new(Some(uber)),
            uber_init: Mutex::new(()),
            packing: std::sync::atomic::AtomicBool::new(false),
            files: Mutex::new(HashMap::new()),
            models: Mutex::new(HashMap::new()),
            tangents: Mutex::new(HashMap::new()),
            tex_meta: Mutex::new(HashMap::new()),
        })
    }

    fn uber(&self) -> Result<Arc<Uber>> {
        get_or_init_single_flight(&self.uber, &self.uber_init, || Self::load_uber(&self.legacy))
    }

    /// Release the cached model/file/tangent buffers once startup particle binding finishes, keeping the lightweight
    /// `tex_meta` facts, and pack the uber shader containers (~115 MiB) on their own thread: a first cast after
    /// this selects from the packed form instead of reading and parsing them again.
    pub fn release_idle(self: &Arc<Self>) -> usize {
        let mut freed = 0usize;
        if lock(&self.uber).as_ref().is_some_and(|u| u.is_raw()) && !self.packing.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let session = Arc::clone(self);
            let spawned = std::thread::Builder::new().name("uber-pack".into()).spawn(move || session.pack_uber());
            if spawned.is_ok() {
                freed += 109 << 20;
            } else {
                self.packing.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        {
            let mut f = lock(&self.files);
            freed += f.values().map(|v| v.len()).sum::<usize>();
            f.clear();
            f.shrink_to_fit();
        }
        {
            let mut m = lock(&self.models);
            m.clear();
            m.shrink_to_fit();
        }
        {
            let mut t = lock(&self.tangents);
            t.clear();
            t.shrink_to_fit();
        }
        freed
    }

    fn pack_uber(&self) {
        struct Done<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        let _done = Done(&self.packing);
        let t0 = std::time::Instant::now();
        let raw = lock(&self.uber).clone();
        if let Some(raw) = raw.filter(|u| u.is_raw()) {
            match raw.packed() {
                Ok(packed) => {
                    println!("906 direct uber shaders packed to {:.1} MiB in {:.0} ms", packed.packed_bytes() as f64 / 1048576.0, t0.elapsed().as_secs_f64() * 1e3);
                    *lock(&self.uber) = Some(Arc::new(packed));
                }
                Err(e) => {
                    println!("906 direct uber shaders not packed ({}); the next bind reads them again", e.0);
                    *lock(&self.uber) = None;
                }
            }
            drop(raw);
            crate::workers::collect_current_thread();
        }
    }

    /// Release idle caches on the process-wide shared `DirectSession`, if initialized.
    pub fn release_shared_idle() -> usize {
        let session = lock(&SHARED_SESSION).as_ref().map(|(_, _, s)| Arc::clone(s));
        session.map_or(0, |s| s.release_idle())
    }

    /// Process-wide shared `DirectSession` (`Uber` `.bin` shaders read & parsed once on 4 threads
    /// and reused across camp, object/shrine, rain, vis, cast, and Act-to-Act travel / rejoins).
    /// When `D2R_DIRECT_SESSION_SHARE=0`, builds a fresh session each call.
    pub fn shared(legacy: &Path) -> Result<Arc<Self>> {
        if !shared_session_on() {
            return Self::new(legacy).map(Arc::new);
        }
        let gf_active = d2r_assets::gamefiles::active().is_some();
        if let Some((was_gf, was_legacy, s)) = lock(&SHARED_SESSION).as_ref() {
            if *was_gf == gf_active && (gf_active || was_legacy == legacy) {
                return Ok(s.clone());
            }
        }
        // Serialize first initialization so concurrent callers (camp + object + rain + vis + cast)
        // never read the ~160 MB uber `.bin` shaders more than once.
        let _init = lock(&SHARED_SESSION_INIT);
        if let Some((was_gf, was_legacy, s)) = lock(&SHARED_SESSION).as_ref() {
            if *was_gf == gf_active && (gf_active || was_legacy == legacy) {
                return Ok(s.clone());
            }
        }
        let t0 = std::time::Instant::now();
        let s = Arc::new(Self::new(legacy)?);
        println!(
            "906 direct shared session ready in {:.0} ms (4-thread parallel Uber parse; {SHARED_SESSION_ENV}=0: fresh per caller)",
            t0.elapsed().as_secs_f64() * 1e3
        );
        *lock(&SHARED_SESSION) = Some((gf_active, legacy.to_path_buf(), s.clone()));
        Ok(s)
    }

    /// Start warming the shared `DirectSession` on a background thread (e.g. right after
    /// `gamefiles::init` during login / character select) so the 4 Uber `.bin` shaders are
    /// already loaded before world open begins.
    pub fn prewarm_shared() {
        if !direct_pvm_on() || !shared_session_on() || d2r_assets::gamefiles::active().is_none() {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("direct-session-prewarm".into())
            .spawn(|| {
                let _ = Self::shared(Path::new(".local/extracted"));
            });
    }

    fn game(&self, rel: &str) -> Result<Vec<u8>> {
        d2r_assets::gamefiles::read_under(&self.legacy, rel)
            .map_err(|e| bad(format!("{rel}: {e}")))
    }

    fn game_cached(&self, rel: &str) -> Result<Arc<[u8]>> {
        if let Some(b) = lock(&self.files).get(rel) {
            return Ok(b.clone());
        }
        let b: Arc<[u8]> = Arc::from(self.game(rel)?);
        lock(&self.files).insert(rel.to_string(), b.clone());
        Ok(b)
    }

    /// Mirrors `Session::supports_native_mips` in `packaging.rs` so
    /// `EnableMipBiasing` particle renderers keep full native BC3/BC4 mip chains on the live direct-PVM path too.
    fn supports_native_mips(&self, path: &str) -> bool {
        self.tex_meta(path).is_ok_and(|m| m.native_mips)
    }

    /// mem-footprint 1212: the texture facts the binding reads (the file exists, its native mips, its format byte).
    /// With `D2R_PVM_TEXMETA` on (default) only these facts are kept per path; off, the whole file stays in the
    /// session cache as before.
    fn tex_meta(&self, path: &str) -> Result<texmeta::TexMeta> {
        if !texmeta::on() {
            return self.game_cached(path).map(|b| texmeta::TexMeta::of(&b));
        }
        if let Some(m) = lock(&self.tex_meta).get(path) {
            return Ok(*m);
        }
        // The metadata path never inserts textures in the shader/model cache. Keep that
        // mutex out of parallel CASC reads and release the bytes after extracting the facts.
        let m = texmeta::TexMeta::of(&self.game(path)?);
        lock(&self.tex_meta).insert(path.to_string(), m);
        Ok(m)
    }

    fn shader_at(&self, family: &str, index: u32) -> Result<(Vec<u8>, Selected)> {
        shaders::at(&self.game_cached(&format!("data/hd/shaders/{family}.bin"))?, family, index)
    }

    fn water_tint(&self, mesh_path: &str) -> Option<[f32; 4]> {
        let (path, bytes) = match self.game_cached(mesh_path) {
            Ok(b) => (mesh_path.to_string(), b),
            Err(_) => {
                let lod0 = format!("{}_lod0.model", mesh_path.trim_end_matches(".model"));
                let b = self.game_cached(&lod0).ok()?;
                (lod0, b)
            }
        };
        d2r_map::generation::window_packets::water_materials::read_water_model(&path, &bytes)
            .ok()
            .and_then(|w| w.meshes.into_iter().flat_map(|m| m.sections).next())
            .map(|sec| {
                let f = |i: usize| f32::from_bits(sec.words[i]);
                [f(4), f(5), f(6), f(7).clamp(0.0, 1.0)]
            })
    }

    fn standard_mesh_albedo(&self, mesh_path: &str) -> Option<String> {
        let (path, bytes) = match self.game_cached(mesh_path) {
            Ok(b) => (mesh_path.to_string(), b),
            Err(_) => {
                let lod0 = format!("{}_lod0.model", mesh_path.trim_end_matches(".model"));
                let b = self.game_cached(&lod0).ok()?;
                (lod0, b)
            }
        };
        d2r_map::generation::model_import::import_model(&path, &bytes)
            .ok()
            .and_then(|m| {
                m.materials.into_iter().find_map(|mat| {
                    if mat.technique.as_deref() != Some("StandardMaterial") {
                        return None;
                    }
                    match mat.map_binding("AlbedoTexture") {
                        d2r_map::generation::model_import::MapBinding::File(tex) if !tex.is_empty() => Some(tex.to_owned()),
                        _ => None,
                    }
                })
            })
            .filter(|tex| self.tex_meta(tex).is_ok())
    }

    fn mesh_parts(&self, mesh_path: &str) -> Result<Arc<Vec<mesh::Part>>> {
        if let Some(p) = lock(&self.models).get(mesh_path) {
            return Ok(p.clone());
        }
        let bytes = match self.game(mesh_path) {
            Ok(b) => b,
            Err(_) => {
                let lod0 = format!("{}_lod0.model", mesh_path.trim_end_matches(".model"));
                self.game(&lod0)?
            }
        };
        let parts = Arc::new(mesh::parts(&bytes)?);
        lock(&self.models).insert(mesh_path.to_string(), parts.clone());
        Ok(parts)
    }

    fn mesh_tangents(&self, mesh_path: &str) -> Result<Arc<Vec<Vec<u8>>>> {
        if let Some(t) = lock(&self.tangents).get(mesh_path) {
            return Ok(t.clone());
        }
        let bytes = match self.game(mesh_path) {
            Ok(b) => b,
            Err(_) => {
                let lod0 = format!("{}_lod0.model", mesh_path.trim_end_matches(".model"));
                self.game(&lod0)?
            }
        };
        let t = Arc::new(default_mesh::mesh_tangents(&bytes)?);
        lock(&self.tangents).insert(mesh_path.to_string(), t.clone());
        Ok(t)
    }

    /// `layer/renderer` of every BillboardingMode 4 renderer (for `camp` capsule receipt lines).
    pub fn capsule_layers(&self, source: &str) -> Result<Vec<String>> {
        let bytes = self.game(source)?;
        let program = EffectProgram::bind(&bytes).map_err(|e| bad(format!("{source}: {e:?}")))?;
        let mut out = Vec::new();
        for (li, lp) in program.layers.iter().enumerate() {
            for ri in 0..lp.renderers.len() {
                let props = crate::map_particles::native_particles::renderer_properties(&program, li, ri as u64)
                    .map_err(|e| bad(e.to_string()))?;
                if props.get("General.BillboardingMode") == Some(&4) {
                    out.push(format!("{li}/{ri}"));
                }
            }
        }
        Ok(out)
    }

    /// `layer/renderer` of every FastLit/FullLit renderer in BillboardingMode 1 (camplit guard).
    pub fn lit_mode1_layers(&self, source: &str) -> Result<Vec<String>> {
        let bytes = self.game(source)?;
        let program = EffectProgram::bind(&bytes).map_err(|e| bad(format!("{source}: {e:?}")))?;
        let mut out = Vec::new();
        for (li, lp) in program.layers.iter().enumerate() {
            for ri in 0..lp.renderers.len() {
                let props = crate::map_particles::native_particles::renderer_properties(&program, li, ri as u64)
                    .map_err(|e| bad(e.to_string()))?;
                let lit = props.get("FastLit").copied().unwrap_or(0) != 0
                    || props.get("FullLit").copied().unwrap_or(0) != 0;
                if lit && props.get("General.BillboardingMode") == Some(&1) {
                    out.push(format!("{li}/{ri}"));
                }
            }
        }
        Ok(out)
    }
}

fn dxbc_blob(b: &[u8], at: &mut usize) -> Result<(usize, usize, String)> {
    let n = b
        .get(*at..*at + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize)
        .ok_or_else(|| bad("shader size"))?;
    need(n > 0 && n <= 1024 * 1024, "original shader size")?;
    let off = *at + 4;
    let s = b.get(off..off + n).ok_or_else(|| bad("shader extent"))?;
    need(&s[..4] == b"DXBC", "original program is not DXBC")?;
    *at = off + n;
    Ok((off, n, d2r_assets::prepared::sha256_hex(s)))
}

fn part_to_vfx76(p: &mesh::Part) -> Vec<u8> {
    let n = p.positions.len() / 3;
    let mut out = Vec::with_capacity(n * 76);
    for i in 0..n {
        let mut v = [0u8; 76];
        for (c, x) in p.positions[3 * i..3 * i + 3].iter().enumerate() {
            v[c * 4..c * 4 + 4].copy_from_slice(&x.to_le_bytes());
        }
        for (c, x) in p.normals[3 * i..3 * i + 3].iter().enumerate() {
            v[16 + c * 4..16 + c * 4 + 4].copy_from_slice(&x.to_le_bytes());
        }
        for (c, x) in p.uvs[2 * i..2 * i + 2].iter().enumerate() {
            v[44 + c * 4..44 + c * 4 + 4].copy_from_slice(&x.to_le_bytes());
        }
        out.extend_from_slice(&v);
    }
    out
}

fn indices_u32_le(indices: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(indices.len() * 4);
    for &i in indices {
        out.extend_from_slice(&i.to_le_bytes());
    }
    out
}

/// Bind one cast `.particles` program directly into an in-memory `ParticleEffect` with 1 template
/// `ParticleRecord` per active `(layer, renderer, mesh_group)` — zero 600-frame PVM bake, zero `.pack`.
pub fn bind_direct_effect(
    s: &DirectSession,
    spec: &EffectSpec,
    opt: &PackOptions,
) -> Result<Arc<ParticleEffect>> {
    let context = crate::map_particles::castapi::diabclip::context_mesh(&spec.source);
    bind_direct_effect_with_context(s, spec, opt, context.as_deref())
}

pub fn bind_direct_effect_with_context(
    s: &DirectSession,
    spec: &EffectSpec,
    opt: &PackOptions,
    context: Option<&str>,
) -> Result<Arc<ParticleEffect>> {
    bind_direct_effect_in(s, spec, opt, context, crate::map_particles::cast::ENTRY)
}

/// Bind one `.particles` program directly into an in-memory `ParticleEffect` under `namespace`
/// (use `ENTRY` for deferred casts; use `"objfx"` / `"objshrine"` / `"camp"`
/// for start-catalogue effects so `deferred_cast` keeps them in the start catalogue).
pub fn bind_direct_effect_in(
    s: &DirectSession,
    spec: &EffectSpec,
    opt: &PackOptions,
    context: Option<&str>,
    namespace: &str,
) -> Result<Arc<ParticleEffect>> {
    if d2r_assets::stop::requested() {
        return Err(bad(d2r_assets::stop::STOPPED));
    }
    let context_override = if opt.context_mesh_override {
        Some(context.ok_or_else(|| bad("object effect context override without an original model"))?)
    } else {
        None
    };
    let program = share::program(s, &spec.source, opt.context_mesh_override)?;
    bind_direct_program(s, spec, opt, context, context_override, namespace, program)
}

fn bind_direct_program(
    s: &DirectSession,
    spec: &EffectSpec,
    opt: &PackOptions,
    context: Option<&str>,
    context_override: Option<&str>,
    namespace: &str,
    program: Arc<EffectProgram>,
) -> Result<Arc<ParticleEffect>> {
    need(program.unresolved_functions.is_empty() || spec.sim.allow_reference_stubs, "unported particle functions")?;
    let arach_spurt = spec.source.eq_ignore_ascii_case(ARACH_SLIME_SPURT);

    // ---- static per-renderer packaging (exact same rules as packaging::pack_with_context).
    let mut renderers: Vec<(Renderer, [DirectTexMode; 10])> = Vec::new();
    let stored_es = opt.default_mesh_adapter && default_mesh::stored_levels_program(&spec.source);
    let default_tex_mode = if stored_es {
        DirectTexMode::EnergyShieldSrgb1024
    } else {
        DirectTexMode::ParticleUnorm1024
    };

    let mut omitted_liquid = false;
    let mut omitted_standard = false;
    let mut omitted_decal = false;
    let mut omitted_light = false;
    for li in 0..program.layers.len() {
        for CLayerCompileCacheRenderer { ri, rid: _, class, feature_set, props } in renderer_props(&program, li)? {
            if opt.decal_receiver && feature_set.eq_ignore_ascii_case("vfx/materials/Diablo_Decal.pkma") {
                omitted_decal = true;
                continue;
            }
            if arach_spurt && feature_set == "vfx/materials/Diablo_Liquid.pkma" {
                omitted_liquid = true;
                continue;
            }
            if (opt.omit_liquid || super::omit_unbound_liquid_on()) && feature_set == "vfx/materials/Diablo_Liquid.pkma" {
                omitted_liquid = true;
                continue;
            }
            if super::omits_stencil_mesh(&feature_set, &spec.source, super::omit_stencil_mesh_on()) {
                continue;
            }
            if super::omit_liquid_ribbon_on() && feature_set.eq_ignore_ascii_case(super::LIQUID_RIBBON_FAMILY) {
                continue;
            }
            if drops_layer(&spec.source, li) {
                continue;
            }
            if feature_set == "vfx/materials/Diablo_Liquid.pkma"
                && spec.source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles")
            {
                continue;
            }
            if super::omits_default_billboard(&feature_set, &spec.source, &props, opt.default_billboard_mode0) {
                continue;
            }
            if opt.bestiary_detonation {
                let omitted = match (spec.source.as_str(), feature_set.as_str(), li) {
                    (SUICIDE_CORPSE, "vfx/materials/Diablo_Liquid.pkma", _) => true,
                    (SUICIDE_COLD, "vfx/Library/PopcornFXCore/Materials/Default_Billboard.pkma", 20)
                    | (SUICIDE_WARM, "vfx/Library/PopcornFXCore/Materials/Default_Billboard.pkma", 17 | 25) => true,
                    _ => false,
                };
                if omitted {
                    continue;
                }
            }
            let mesh_path = props.path("General.Mesh");
            let mesh_path = if props.num("GeometryMesh") != 0 {
                context_override
                    .or(context.filter(|_| mesh_path.is_empty()))
                    .map_or(mesh_path, str::to_owned)
            } else {
                mesh_path
            };
            let quad = mesh_path.is_empty();
            let is_ribbon = props.num("GeometryRibbon") != 0;
            if quad && props.num("GeometryBillboard") == 0 && !is_ribbon {
                if opt.light_receiver && super::is_light_only_renderer(&props) {
                    omitted_light = true;
                }
                continue;
            }
            let atlas_capsule = quad && !is_ribbon && props.num("General.BillboardingMode") == 4 && props.num("Atlas") != 0;
            let capsule = quad && !is_ribbon && opt.axial_quads && !spec.withhold_capsule_quads && !atlas_capsule && props.num("General.BillboardingMode") == 4;
            let (geometry, water_tint, standard_albedo): (Vec<mesh::Part>, Option<[f32; 4]>, Option<String>) = if capsule {
                (capsule_part(), None, None)
            } else if quad {
                (mesh::quad(), None, None)
            } else {
                let water_tint = if feature_set.ends_with("Diablo_Standard_Mesh.pkma")
                    && std::env::var("D2R_WATER_MESH_TINT").map_or(true, |v| v.trim() != "0")
                {
                    s.water_tint(&mesh_path)
                } else {
                    None
                };
                let standard_albedo = if opt.standard_mesh_albedo
                    && feature_set.ends_with("Diablo_Standard_Mesh.pkma")
                    && water_tint.is_none()
                {
                    s.standard_mesh_albedo(&mesh_path)
                } else {
                    None
                };
                ((*s.mesh_parts(&mesh_path)?).clone(), water_tint, standard_albedo)
            };
            let mut features: Features = FEATURE_FLAGS
                .iter()
                .filter(|(_, p)| props.num(p) != 0)
                .map(|(f, _)| (f.to_string(), "1".to_string()))
                .collect();
            let selector = material_alpha_selector(&feature_set, class);
            let source_mode = selector.map(|_| source_transparency_mode(&props));
            let dmesh = if opt.default_mesh_adapter && default_mesh::is_family(&feature_set) {
                use default_mesh::{FAMILIES, bind, select};
                let colors = geometry.iter().any(|g| g.colors.is_some());
                match bind(source_transparency_mode(&props), &|n| props.num(n), &|n| props.path(n), colors, quad) {
                    Ok(mut b) => {
                        let es_orb = default_mesh::stored_levels_program(&spec.source);
                        if spec.source.eq_ignore_ascii_case(crate::classfx::blessed_hammer::PROGRAM)
                            && mesh_path == crate::classfx::blessed_hammer::SHELL_MODEL
                        {
                            need(
                                (li, ri, b.mode) == (2, 1, 1) && props.num("Diffuse") & 0xff != 0,
                                "Blessed Hammer shell renderer differs from the installed Diffuse stream",
                            )?;
                            b.vs.insert("COLORS".into(), "1".into());
                        } else if !es_orb
                            && props.num("Diffuse") & 0xff != 0
                            && std::env::var("D2R_DMESH_COLORS").map_or(true, |v| v != "0")
                        {
                            // `COLORS=1` reads per-particle `Diffuse.Color` on Diablo_Default_Mesh
                            // (Stamina/Exp/shrine shells); Energy Shield keeps permutation 0.
                            b.vs.insert("COLORS".into(), "1".into());
                        }
                        if (opt.prison_debris_surface && spec.source.eq_ignore_ascii_case(default_mesh::PRISON_DEBRIS))
                            || (opt.bestiary_detonation && spec.source == SUICIDE_WARM && matches!(li, 5 | 7))
                        {
                            default_mesh::bind_prison_surface(
                                &mut b,
                                props.num("Lit"),
                                props.path("Lit.NormalMap"),
                                props.path("Lit.RoughMetalMap"),
                            )
                            .map_err(bad)?;
                        } else if default_mesh::necro_lit_mesh_on()
                            && default_mesh::is_necro_lit_program(&spec.source)
                            && matches!(b.mode, 2 | 3 | 4)
                            && props.num("Lit") & 0xff != 0
                            && !props.path("Lit.NormalMap").is_empty()
                            && !props.path("Lit.RoughMetalMap").is_empty()
                        {
                            default_mesh::bind_lit_surface(
                                &mut b,
                                props.num("Lit"),
                                props.path("Lit.NormalMap"),
                                props.path("Lit.RoughMetalMap"),
                            )
                            .map_err(bad)?;
                        }
                        let vs = select(&s.game_cached(&format!("data/hd/shaders/{}.bin", FAMILIES[0]))?, FAMILIES[0], &b.vs)?;
                        let ps = select(&s.game_cached(&format!("data/hd/shaders/{}.bin", FAMILIES[1]))?, FAMILIES[1], &b.ps)?;
                        Some((b, [vs, ps]))
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            let blend = props.num_or("Transparent.Type", props.num_or("Transparency.Type", 2));
            let mut additive = (props.num("Transparent") != 0 || props.num("Transparency") != 0) && blend <= 1;
            if let Some(m) = source_mode {
                additive = m <= 1;
            }
            if let Some((b, _)) = &dmesh {
                additive = b.additive;
            }
            if additive {
                features.insert("POPCORN_ADDITIVE".into(), "1".into());
            }
            let mode = props.num("General.BillboardingMode");
            let mut atlas = None;
            if props.num("Atlas") != 0 {
                if quad
                    && !is_ribbon
                    && props.num("Atlas.Source") != 0
                    && props.num("Atlas.Blending") == 0
                    && props.num("TextureUVs") == 0
                    && props.num("FlipUVs") == 0
                    && props.num("Fresnel") == 0
                    && [0, 1, 2, 3, 5].contains(&mode)
                {
                    let sub = props.words("Atlas.SubDiv")?;
                    need(sub.len() >= 2 && sub[0] >= 1 && sub[1] >= 1, "atlas dimensions")?;
                    atlas = Some([
                        sub[0],
                        sub[1],
                        0,
                        source_bool(props.num("AlphaMask.AtlasAlphaOnly")),
                        source_bool(props.num("Atlas.Flipbook")),
                    ]);
                    features.insert("UV_MODE".into(), "2".into());
                }
            }
            let uber = s.uber()?;
            let shaders = uber.select(&features, atlas.is_some())?;
            let mut ps = [0u32; 28];
            ps[1] = if additive { (blend == 0) as u32 } else { 3 };
            if let Some(m) = source_mode {
                ps[1] = m;
            }
            if let Some(a) = atlas {
                ps[16..20].copy_from_slice(&[a[2], a[3], a[0], a[1]]);
            }
            for (ix, n) in [
                (2, "Blend.BaseSample"),
                (4, "Blend.BlendOp"),
                (5, "BlendMask.MaskOp"),
                (6, "AlphaMask.MaskOp"),
                (7, "AlphaMask.AlphaOnly"),
                (8, "BlendMask.Invert"),
                (9, "AlphaMask.Invert"),
                (12, "Fresnel.BlendOp"),
                (13, "Fresnel.ApplyToColor"),
                (14, "Fresnel.ApplyToAlpha"),
                (15, "Fresnel.DoubleSided"),
                (24, "AlphaRemap.Dissolve"),
                (25, "General.MipBias"),
            ] {
                ps[ix] = props.num(n);
            }
            for (ix, n) in [(7, "AlphaMask.AlphaOnly"), (8, "BlendMask.Invert"), (9, "AlphaMask.Invert")] {
                ps[ix] = source_bool(props.num(n));
            }
            if opt.uber_fresnel_bools && feature_set.ends_with("/Diablo_Uber_Mesh.pkma") {
                for ix in 13..=15 {
                    ps[ix] = source_bool(ps[ix]);
                }
            }
            let physical = source_bool(props.num("Exposure")) & source_bool(props.num("Exposure.PhysicalExposure"));
            ps[3] = physical;
            match selector {
                Some(sel) => ps[2] = sel,
                None if dmesh.is_some() => {}
                None => {
                    need(
                        !(props.num("GradientRemap") != 0
                            && props.numeric.contains_key("GradientRemap.Sample")
                            && props.num("GradientRemap.Sample") == 0
                            && props.numeric.contains_key("Blend.BaseSample")
                            && props.num("Blend.BaseSample") == 1),
                        "inferred scalar-alpha binding not covered",
                    )?;
                }
            }
            let mut textures: [String; 10] = Default::default();
            let mut tex_modes = [default_tex_mode; 10];
            let mip_biased = super::native_mips_on()
                && (props.num("EnableMipBiasing") != 0 || spec.source.eq_ignore_ascii_case(ACT2_GUSTS))
                && !default_mesh::stored_levels_program(&spec.source);
            for (i, n) in TEXTURE_SLOTS.iter().enumerate() {
                let p = n.map(|n| props.path(n)).unwrap_or_default();
                let mote_mask = spec.source.eq_ignore_ascii_case(ACT1_MOTES)
                    && *n == Some("AlphaMask.Mask")
                    && p.eq_ignore_ascii_case(ACT1_MOTES_MASK);
                let wing_noise = (li, ri) == (2, 0)
                    && is_wraith_wing_program(&spec.source)
                    && WRAITH_WING_NOISE.get(i).is_some_and(|texture| p.eq_ignore_ascii_case(texture));
                let use_native_mips = mip_biased && !p.is_empty() && s.supports_native_mips(&p);
                if mote_mask || wing_noise || use_native_mips {
                    textures[i] = p;
                    tex_modes[i] = DirectTexMode::NativeSourceView;
                } else {
                    textures[i] = if p.is_empty() { WHITE.to_string() } else { p };
                }
            }
            if let Some(albedo) = &standard_albedo {
                textures[0] = albedo.clone();
                if s.tex_meta(albedo).ok().is_some_and(|m| m.byte4 == Some(62)) {
                    tex_modes[0] = DirectTexMode::NativeSourceView;
                }
            }
            let displacement = props.num("VertexDisplacement") != 0;
            let withheld = quad && mode == 4 && (spec.withhold_capsule_quads || atlas_capsule);
            // Mirror packaging — keep verified GR2 `WaterMaterial` meshes
            // (`water_tint.is_some()`) and verified GR2 `StandardMaterial` meshes with an installed
            // `AlbedoTexture` (`standard_albedo.is_some()`) on `Diablo_Standard_Mesh.pkma`.
            let omitted = opt.omit_standard_mesh
                && feature_set.ends_with("Diablo_Standard_Mesh.pkma")
                && water_tint.is_none()
                && standard_albedo.is_none();
            if omitted {
                omitted_standard = true;
            }
            if omitted && spec.source.eq_ignore_ascii_case(crate::classfx::blessed_hammer::PROGRAM) {
                need(
                    (li, ri, mesh_path.as_str()) == (2, 0, crate::classfx::blessed_hammer::BODY_MODEL),
                    "Blessed Hammer Standard renderer differs from the installed body",
                )?;
            }
            let default_pair2 = quad && mode == 2 && opt.default_billboard_mode2 && feature_set.ends_with("Default_Billboard.pkma");
            let default_pair0 = quad
                && !is_ribbon
                && mode == 0
                && atlas.is_none()
                && opt.default_billboard_mode0
                && feature_set.ends_with("Default_Billboard.pkma")
                && default_pair0_props(&props, default_soft_pair(&spec.source, default_soft_glow_on())).is_ok();
            if default_pair0 {
                let p = props.path("Diffuse.DiffuseMap");
                textures[0] = if p.is_empty() { WHITE.to_string() } else { p };
            }
            let default_pair = default_pair2 || default_pair0;
            let axial = quad && !is_ribbon && !default_pair && opt.axial_quads && (1..=3).contains(&mode);
            let ribbon = is_ribbon.then_some(mode);
            if is_ribbon {
                need(!displacement, "vertex displacement on a ribbon renderer")?;
                need(!withheld && !default_pair && !axial, "ribbon renderer under a quad rule")?;
                need(mode <= 2, &format!("ribbon billboarding mode {mode} outside source-modes-v1 (layer {li} renderer {ri})"))?;
            }
            let (mut screen_aligned, mut plane5) = (false, false);
            if quad && !is_ribbon {
                if default_pair2 {
                    default_pair_props(&props)?;
                } else if default_pair0 {
                } else if !axial {
                    need(
                        mode != 2,
                        &format!(
                            "AxisAligned quads (axis-camera.d12) are not covered by the prepared sets (layer {li} renderer {ri}, {feature_set}; only Default_Billboard with the restore_birth property set is)"
                        ),
                    )?;
                }
                if default_pair || axial || capsule {
                } else if withheld {
                } else {
                    need(mode == 0 || mode == 5, "quad billboarding mode outside package coverage")?;
                }
                plane5 = mode == 5;
                screen_aligned = (mode == 0 && (atlas.is_none() || spec.atlas_screen_aligned)) || (axial && mode == 1);
            }
            let convert = ConversionConfig {
                layer: li,
                renderer: ri,
                particle: 0,
                atlas: atlas.map(|a| (a[0], a[1])),
                mode,
                size2d: props.num("General.EnableSize2D") != 0,
                screen_size2d: spec.source == ACT2_GUSTS || crate::map_particles::live_particles::screen_size2d_on(),
                screen_aligned,
                plane5,
                mesh: !quad,
                displacement,
                axis_camera: default_pair2 || (axial && mode != 1) || capsule,
                default_billboard: default_pair,
                default_mesh: dmesh.is_some(),
                water_tint,
            };
            let (mut ps, mut physical, mut source_mode) = (ps, physical, source_mode);
            if let Some((b, _)) = &dmesh {
                (ps, physical, source_mode) = (b.words, b.physical, Some(b.mode));
            }
            renderers.push((
                Renderer {
                    withheld,
                    omitted,
                    default_pair,
                    ribbon,
                    layer: li,
                    renderer: ri,
                    props,
                    geometry,
                    quad,
                    additive,
                    atlas,
                    shaders,
                    ps,
                    physical,
                    source_mode,
                    selector,
                    feature_set,
                    class,
                    textures,
                    convert,
                    dmesh,
                    water_tint,
                    normal_map: None,
                },
                tex_modes,
            ));
        }
    }

    for (r, _) in &mut renderers {
        resolve_uber_normal(r, spec, opt, |path| d2r_assets::texture::read_texture(&s.game(path).ok()?).ok());
    }
    // ---- emit 1 template ParticleRecord per active (layer, renderer, mesh_group) directly in memory.
    let bundle = PathBuf::from(format!("direct/{namespace}/bundles/fx-{}", spec.key));
    let mut records: Vec<Arc<ParticleRecord>> = Vec::new();
    let mut geometry_out: Vec<(Arc<[u8]>, Arc<[u8]>)> = Vec::new();
    let mut textures_out: Vec<Vec<PathBuf>> = Vec::new();
    let mut atlas_tiles_out: Vec<Option<[u8; 32]>> = Vec::new();
    let mut templates_out: Vec<DirectTemplate> = Vec::new();
    let mut total_parts = 0usize;
    let frames = 1usize;

    for (r, base_tex_modes) in &renderers {
        let lit_mesh = r.dmesh.as_ref().is_some_and(|(b, _)| b.ps.contains_key("POPCORN_LIGHTING"));
        let tangents = if lit_mesh {
            let mesh = r.props.path("General.Mesh");
            let groups = s.mesh_tangents(&mesh)?;
            need(groups.len() == r.geometry.len(), "original mesh tangent group count")?;
            Some(groups)
        } else {
            None
        };

        for (group, g) in r.geometry.iter().enumerate() {
            let part = total_parts as u32;
            total_parts += 1;
            if r.withheld || r.omitted {
                continue;
            }
            let folder = bundle.join(part.to_string());
            let mut files: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
            let mut shaders = r.shaders.clone();
            let mut tex = r.textures.clone();
            let mut tex_modes = *base_tex_modes;

            if r.props.num("SoftParticles") != 0 && (r.quad || opt.soft_all_records) && r.ribbon.is_none() {
                let d = *r.props.words("SoftParticles.SoftnessDistance")?.first().ok_or_else(|| bad("SoftnessDistance payload"))?;
                files.insert("source-soft11.d12".into(), Arc::from([&b"D2SOFT11"[..], &d.to_le_bytes()].concat()));
            }
            if r.convert.screen_aligned && r.convert.mode == 1 {
                files.insert("billboard-mode.d12".into(), Arc::from([&b"D2BMOD01"[..], &1u32.to_le_bytes()].concat()));
            }
            if r.convert.axis_camera && !r.default_pair {
                files.insert("billboard-mode.d12".into(), Arc::from([&b"D2BMOD01"[..], &r.convert.mode.to_le_bytes()].concat()));
            }
            if r.convert.displacement {
                need(r.atlas.is_none(), "vertex displacement on an atlas record")?;
                let uber = s.uber()?;
                let mut f = uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                f.insert("VERTEX_DISPLACEMENT".into(), "1".into());
                let sel = uber.select(&f, false)?;
                shaders[0].0 = sel[0].0.clone();
                shaders[0].1 = sel[0].1.clone();
                shaders[1].1 = sel[1].1.clone();
                let mut v = b"D2VDS001".to_vec();
                v.extend_from_slice(&(frames as u32).to_le_bytes());
                v.extend_from_slice(&[0u8; 20]);
                files.insert("vertex-displacement.d12".into(), Arc::from(v));
                let disp = r.props.path("VertexDisplacement.DisplacementMap");
                tex[8] = if disp.is_empty() { WHITE.to_string() } else { disp };
                tex_modes[8] = default_tex_mode;
            }
            if opt.painted_meshes && !r.quad {
                if let Some(c) = &g.colors {
                    let mut v = b"D2VCOL01".to_vec();
                    v.extend_from_slice(&(c.len() as u32).to_le_bytes());
                    for px in c {
                        for x in px {
                            v.extend_from_slice(&((*x as f64 / 255.0) as f32).to_le_bytes());
                        }
                    }
                    files.insert("vertex-colors.d12".into(), Arc::from(v));
                    let uber = s.uber()?;
                    let mut f = uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                    f.insert("VERTEX_ALPHA".into(), "1".into());
                    let sel = uber.select(&f, false)?;
                    shaders[0] = sel[0].clone();
                }
            }
            let mut baked_atlas: Option<[u8; 32]> = None;
            if let Some(a) = r.atlas {
                let (_, zside) = convert_rows(&r.convert, &[]).map_err(|e| bad(e.to_string()))?;
                let tile_frame = zside
                    .iter()
                    .find(|(n, _)| *n == "atlas.d12")
                    .map(|(_, b)| b.as_slice())
                    .filter(|b| b.len() == 36)
                    .ok_or_else(|| bad("atlas tile-0 frame"))?;
                let mut v = b"D2ATLS01".to_vec();
                for w in [frames as u32, a[0], a[1], a[2], a[3], a[4]] {
                    v.extend_from_slice(&w.to_le_bytes());
                }
                v.extend_from_slice(tile_frame);
                files.insert("atlas.d12".into(), Arc::from(v));
                baked_atlas = Some(tile_frame[..32].try_into().unwrap());
            }
            let mut sp = b"D2SAMP01".to_vec();
            for w in std::iter::once(1).chain(source_addresses(&r.props)) {
                sp.extend_from_slice(&w.to_le_bytes());
            }
            files.insert("samplers.d12".into(), Arc::from(sp));

            let lit = r.normal_map.is_some() || (spec.lit && (r.props.num("FastLit") != 0 || r.props.num("FullLit") != 0));
            let capsule = r.quad && r.convert.axis_camera && r.convert.mode == 4;
            let plain_billboard = r.quad && r.atlas.is_none() && r.ribbon.is_none();
            let lit_plain_billboard = lit && plain_billboard && !capsule;
            let normal = &r.normal_map;
            let lighting = if normal.is_some() { "2" } else { "1" };
            let meditation_fog = (r.layer, r.renderer) == (4, 0)
                && spec.source.eq_ignore_ascii_case(crate::classfx::paladin_aura::MEDITATION)
                && r.convert.mode == 0
                && r.props.num("SoftParticles") != 0;
            // Plane-aligned (mode 5) FastLit Uber billboards have original vertex normal/tangent
            // generation in `plane_lit::corners` for every `source-plane5.d12` + `source-lit.d12` draw.
            let plane5_fastlit = r.convert.mode == 5 && r.convert.plane5;
            let source_fastlit = lit_plain_billboard
                && (opt.cinematic_fastlit_billboards || meditation_fog || plane5_fastlit)
                && cinematic_fastlit_billboard(r, arach_spurt);
            if lit_plain_billboard {
                need(
                    source_fastlit || knight_fire_lit_billboard(&spec.source, r),
                    &format!("unsupported lit billboard {}/{} (mode {}, {})", r.layer, r.renderer, r.convert.mode, r.feature_set),
                )?;
            }
            let pair = if r.default_pair {
                // ancients-bloom 1212: SoftParticles default-pair records take the soft PS.
                Some([s.shader_at("vs_popcorn_default_v", 37)?, s.shader_at("ps_popcorn_default_p", default_pair_ps(r.props.num("SoftParticles") != 0))?])
            } else {
                None
            };
            if let Some(pr) = &pair {
                let mut v = b"D2NVB101".to_vec();
                v.extend_from_slice(&(frames as u32).to_le_bytes());
                for (b, _) in pr {
                    v.extend_from_slice(&(b.len() as u32).to_le_bytes());
                    v.extend_from_slice(b);
                }
                files.insert("billboard-source.d12".into(), Arc::from(v));
                shaders = pr.clone();
            } else if plain_billboard {
                need(r.class == 0 && r.props.num("CorrectDeformation") == 0, "source ABI renderer class")?;
                let mut f: Features = FEATURE_FLAGS
                    .iter()
                    .filter(|(_, p)| r.props.num(p) != 0)
                    .map(|(f, _)| (f.to_string(), "1".to_string()))
                    .collect();
                if r.additive {
                    f.insert("POPCORN_ADDITIVE".into(), "1".into());
                }
                if lit_plain_billboard {
                    if source_fastlit {
                        if spec.soft_ps && r.props.num("SoftParticles") != 0 {
                            f.insert("SOFT_PARTICLES".into(), "1".into());
                        }
                        if r.convert.mode == 1 {
                            use crate::map_particles::fastlit_billboard::{VIEWPOS_NORMALS, VIEWPOS_NORMALS_MAGIC};
                            files.insert(VIEWPOS_NORMALS.into(), Arc::from(&VIEWPOS_NORMALS_MAGIC[..]));
                        }
                        if r.convert.mode == 2 {
                            use crate::map_particles::fastlit_billboard::{AXIAL_NORMALS, AXIAL_NORMALS_MAGIC};
                            files.insert(AXIAL_NORMALS.into(), Arc::from(&AXIAL_NORMALS_MAGIC[..]));
                        }
                    } else {
                        need(f.len() == 2 && f.contains_key("POPCORN_BLEND") && f.contains_key("POPCORN_BLEND_MASK"), "Knight fire lit billboard feature set")?;
                    }
                    f.insert("POPCORN_LIGHTING".into(), lighting.into());
                }
                let uber = s.uber()?;
                let soft_bb = opt.soft_billboards && spec.soft_ps && !lit_plain_billboard && r.props.num("SoftParticles") != 0;
                let soft_sel = if soft_bb {
                    let mut fs = f.clone();
                    fs.insert("SOFT_PARTICLES".into(), "1".into());
                    uber.select(&fs, true).ok()
                } else {
                    None
                };
                let sel = match soft_sel {
                    Some(sel) => sel,
                    None => uber.select(&f, true)?,
                };
                let mut v = b"D2NVB101".to_vec();
                v.extend_from_slice(&(frames as u32).to_le_bytes());
                for (b, _) in &sel {
                    v.extend_from_slice(&(b.len() as u32).to_le_bytes());
                    v.extend_from_slice(b);
                }
                files.insert("billboard-source.d12".into(), Arc::from(v));
                if lit_plain_billboard {
                    shaders = sel;
                }
            }
            let mut ribbon_soft_put = false;
            let soft_ribbon_requested = spec.soft_ps && soft_ribbon_on() && r.props.num("SoftParticles") != 0;
            if r.ribbon.is_some() {
                let uber = s.uber()?;
                let lit = spec.lit && (r.props.num("FastLit") != 0 || r.props.num("FullLit") != 0);
                let soft_ribbon = soft_ribbon_requested;
                let mut soft_put = false;
                let select_variant = |f: &BTreeMap<String, String>, soft: bool| {
                    if soft {
                        let mut f = f.clone();
                        f.insert("SOFT_PARTICLES".into(), "1".into());
                        uber.select(&f, true)
                    } else {
                        uber.select(f, true)
                    }
                };
                let make_ribbon = |soft: bool| enchant::ribbon_source(&|n| r.props.num(n), r.additive, lit, frames, &|f| select_variant(f, soft));
                let mut got = if soft_ribbon { make_ribbon(true).map(|v| v.map(|x| (x, true))) } else { Ok(None) };
                if !matches!(got, Ok(Some(_))) {
                    got = make_ribbon(false).map(|v| v.map(|x| (x, false)));
                }
                if let Ok(Some(((name, v), soft))) = got {
                    files.insert(name.into(), Arc::from(v));
                    soft_put |= soft;
                }
                let make_atlas_ribbon = |soft: bool| {
                    crate::map_particles::atlasribbon::ribbon_atlas_source(
                        &|n| r.props.num(n),
                        &|n| r.props.words(n).ok().map(<[u32]>::to_vec),
                        r.additive,
                        lit,
                        frames,
                        &|f| select_variant(f, soft),
                    )
                };
                let mut got = if soft_ribbon { make_atlas_ribbon(true).map(|v| v.map(|x| (x, true))) } else { Ok(None) };
                if !matches!(got, Ok(Some(_))) {
                    got = make_atlas_ribbon(false).map(|v| v.map(|x| (x, false)));
                }
                if let Ok(Some((v, soft))) = got {
                    files.insert(crate::map_particles::atlasribbon::RIBBON_ATLAS.into(), Arc::from(v));
                    soft_put |= soft;
                }
                if soft_put {
                    let d = *r.props.words("SoftParticles.SoftnessDistance")?.first().ok_or_else(|| bad("SoftnessDistance payload"))?;
                    files.insert("source-soft11.d12".into(), Arc::from([&b"D2SOFT11"[..], &d.to_le_bytes()].concat()));
                }
                ribbon_soft_put = soft_put;
            }
            let mut ps_blob = shaders[1].0.clone();
            let additive = r.additive || r.default_pair;
            if spec.soft_ps && !source_fastlit && r.props.num("SoftParticles") != 0 && !r.default_pair {
                if r.ribbon.is_none() {
                    let uber = s.uber()?;
                    let mut f = uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                    f.insert("SOFT_PARTICLES".into(), "1".into());
                    let sel = uber.select(&f, r.atlas.is_some())?;
                    need(sel[0].1.sha256 == shaders[0].1.sha256, "soft PS: VS must stay the packaged original VS")?;
                    ps_blob = sel[1].0.clone();
                    shaders[1].1 = sel[1].1.clone();
                } else if soft_ribbon_requested && !ribbon_soft_put {
                    let uber = s.uber()?;
                    if let Ok(mut f) = uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>()) {
                        f.insert("SOFT_PARTICLES".into(), "1".into());
                        if let Ok(sel) = uber.select(&f, r.atlas.is_some()) {
                            if sel[0].1.sha256 == shaders[0].1.sha256 {
                                ps_blob = sel[1].0.clone();
                                shaders[1].1 = sel[1].1.clone();
                                let d = *r.props.words("SoftParticles.SoftnessDistance")?.first().ok_or_else(|| bad("SoftnessDistance payload"))?;
                                files.insert("source-soft11.d12".into(), Arc::from([&b"D2SOFT11"[..], &d.to_le_bytes()].concat()));
                            }
                        }
                    }
                }
            }
            if capsule && lit {
            } else if lit {
                need(!(r.quad && r.convert.mode == 1) || (arach_spurt && source_fastlit), "lit billboarding mode 1 quad: bent normals not ported (UNRESOLVED)")?;
                if !lit_plain_billboard {
                    let uber = s.uber()?;
                    let mut f = uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                    f.insert("POPCORN_LIGHTING".into(), lighting.into());
                    let sel = uber.select(&f, r.atlas.is_some())?;
                    shaders[0] = sel[0].clone();
                    ps_blob = sel[1].0.clone();
                    shaders[1].1 = sel[1].1.clone();
                }
                let wrap = if r.props.num("NormalWrap") != 0 { r.props.num("NormalWrap.WrapFactor") } else { 0 };
                let mut v = b"D2LIT001".to_vec();
                for w in [wrap, 3, (r.props.num("NormalBend") != 0) as u32, r.props.num("NormalBend.NormalBendingFactor")] {
                    v.extend_from_slice(&w.to_le_bytes());
                }
                files.insert("source-lit.d12".into(), Arc::from(v));
            }
            if let Some((b, pair)) = &r.dmesh {
                shaders = pair.clone();
                ps_blob = pair[1].0.clone();
                if let Some(tangents) = &tangents {
                    files.insert(default_mesh::MESH_TANGENTS.into(), Arc::from(tangents[group].clone()));
                }
                let dmesh_srgb_on = !default_mesh::stored_levels_program(&spec.source)
                    && std::env::var("D2R_DMESH_SRGB").map_or(true, |v| v != "0");
                for (i, p) in b.textures.iter().enumerate() {
                    tex[i] = p.clone();
                    tex_modes[i] = if i < 3 && lit_mesh {
                        DirectTexMode::NativeSourceView
                    } else if i == 0 && dmesh_srgb_on && s.tex_meta(p).ok().is_some_and(|m| m.byte4 == Some(62)) {
                        DirectTexMode::NativeSourceView
                    } else {
                        default_tex_mode
                    };
                }
                files.insert(default_mesh::SIDECAR.into(), Arc::from(&default_mesh::MARKER[..]));
            }

            // Build deterministic in-memory mesh-preview.d12 header (no 600-frame samples).
            let mut m = b"D2ICE001".to_vec();
            m.extend_from_slice(&(frames as u32).to_le_bytes());
            m.extend_from_slice(&60f32.to_le_bytes());
            for b in [&shaders[0].0, &ps_blob] {
                m.extend_from_slice(&(b.len() as u32).to_le_bytes());
                m.extend_from_slice(b);
            }
            let mut mat_words: [u32; 29] = [0; 29];
            mat_words[..28].copy_from_slice(&r.ps);
            mat_words[28] = r.physical;
            if r.default_pair {
                mat_words[1] = 1;
                mat_words[28] = 0;
            }
            let mut material = [0u8; 112];
            for (idx, w) in mat_words[..28].iter().enumerate() {
                let le = w.to_le_bytes();
                material[idx * 4..idx * 4 + 4].copy_from_slice(&le);
                m.extend_from_slice(&le);
            }
            let physical = mat_words[28];
            m.extend_from_slice(&physical.to_le_bytes());
            let mut at = 16usize;
            let mut vs = dxbc_blob(&m, &mut at)?;
            let mut ps = dxbc_blob(&m, &mut at)?;
            let mesh_preview_arc: Arc<[u8]> = Arc::from(m);
            let mut container = folder.join("mesh-preview.d12");
            let mut container_bytes = mesh_preview_arc.clone();

            if let Some(side) = files.get("billboard-source.d12") {
                let mut sat = 12usize;
                vs = dxbc_blob(side, &mut sat)?;
                ps = dxbc_blob(side, &mut sat)?;
                container = folder.join("billboard-source.d12");
                container_bytes = side.clone();
            }
            if let Some(([v, p], name)) = enchant::ribbon_pair(&files, frames).map_err(|e| bad(e.to_string()))? {
                (vs, ps) = (v, p);
                container = folder.join(name);
                container_bytes = files.get(name).cloned().ok_or_else(|| bad("ribbon sidecar absent"))?;
            }

            let rec = ParticleRecord {
                part,
                additive,
                folder,
                frames,
                container,
                vs,
                ps,
                material,
                physical,
                store: Arc::new(ParticleFrameStore::default()),
                files,
                container_bytes: Some(container_bytes),
            };

            let mut vertex = part_to_vfx76(g);
            if let Some(tangents) = rec.files.get(default_mesh::MESH_TANGENTS) {
                need(tangents.len() == vertex.len() / 76 * 16, "source tangent count must match mesh vertices")?;
                for (v, tangent) in vertex.chunks_exact_mut(76).zip(tangents.chunks_exact(16)) {
                    v[28..44].copy_from_slice(tangent);
                }
            }
            if let Some(tile) = baked_atlas {
                vertex = atlas_vertices(&vertex, &tile).map_err(|e| bad(e.to_string()))?;
            }
            if let Some(c) = rec.files.get("vertex-colors.d12") {
                skull::paint(&mut vertex, c).map_err(|e| bad(e.to_string()))?;
            }
            let index = enchant::node_geometry(&rec, &mut vertex);
            let index_arc = match index {
                Some(ix) => Arc::<[u8]>::from(ix),
                None => Arc::<[u8]>::from(indices_u32_le(&g.indices)),
            };
            let mut tex_paths: Vec<PathBuf> = tex.iter().map(PathBuf::from).collect();
            if let Some(path) = normal {
                tex_paths.push(PathBuf::from(path));
            }

            let mut convert = r.convert.clone();
            convert.particle = 0;
            convert.default_billboard = convert.default_billboard
                || enchant::capsule_color(Some(&r.feature_set), convert.mode, r.props.num("Diffuse"));

            records.push(Arc::new(rec));
            geometry_out.push((Arc::<[u8]>::from(vertex), index_arc));
            textures_out.push(tex_paths);
            atlas_tiles_out.push(baked_atlas);
            templates_out.push(DirectTemplate {
                convert,
                ribbon: r.ribbon,
                beta_default_mesh: default_mesh::is_family(&r.feature_set) && r.dmesh.is_none(),
                tex_modes,
                part_name: g.name.clone(),
                vertex_count: g.positions.len() / 3,
            });
        }
    }

    need(!records.is_empty() || total_parts > 0 || omitted_standard || omitted_liquid || omitted_decal || omitted_light, "no renderable mesh/billboard samples")?;

    let bounds = direct_bounds(namespace, &spec.source);
    Ok(Arc::new(ParticleEffect {
        key: spec.source.clone(),
        bundle,
        duration: 10.0,
        bounds,
        records,
        geometry: geometry_out,
        textures: textures_out,
        atlas_tiles: atlas_tiles_out,
        direct_pvm: Some(Arc::new(DirectEffect {
            legacy: s.legacy.clone(),
            program,
            templates: templates_out,
        })),
    }))
}

/// Tight local AABB bounds matching the legacy `effect.d12` cull boxes so off-screen ambient
/// fog/mist/torch/shrine placements are frustum-culled instead of keeping 3.5x extra instances live.
fn direct_bounds(namespace: &str, source: &str) -> [f32; 6] {
    let low = source.to_ascii_lowercase();
    match namespace {
        "orbs" => [-5.0, -5.0, -5.0, 5.0, 6.0, 5.0],
        "diablo" => [-15.0, -10.0, -15.0, 15.0, 20.0, 15.0],
        "particles" => {
            if low.contains("mist_30x30") {
                [-32.0, -30.0, -32.0, 32.0, 32.0, 32.0]
            } else if low.contains("forest_altar") {
                [-4.0, 0.0, -4.0, 6.0, 8.0, 6.0]
            } else {
                // fog_20x20 (10.53) and fogbase (11.70)
                [-12.5, -12.5, -12.5, 12.5, 12.5, 12.5]
            }
        }
        "camp" | "objfx" | "objshrine" => {
            if low.contains("beam") || low.contains("lightning_bolt_big") || low.contains("lightning_cairn") {
                [-32.0, -4.0, -32.0, 32.0, 48.0, 32.0]
            } else if low.contains("mist") {
                [-24.0, -16.0, -24.0, 24.0, 24.0, 24.0]
            } else if low.contains("fog") || low.contains("haze") || low.contains("pondflies") || low.contains("firewall") {
                [-16.0, -12.0, -16.0, 16.0, 16.0, 16.0]
            } else {
                // Torches, bonfires, waypoint fires, shrines, portals
                [-14.0, -4.0, -14.0, 14.0, 24.0, 14.0]
            }
        }
        _ => [-64.0, -32.0, -64.0, 64.0, 64.0, 64.0],
    }
}

/// Decoded direct BCn (or RGBA8 fallback) particle texture ready for GPU upload.
#[derive(Clone, Debug)]
pub struct ParsedBcn {
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    /// Source tag: 31 (RGBA8), 57/58 (BC1), 61/62 (BC3), 63 (BC4), 65 (BC5).
    pub format_tag: u16,
    /// True when the GPU texture format should be sRGB (`Bc1RgbaUnormSrgb` / `Bc3RgbaUnormSrgb` / `Rgba8UnormSrgb`).
    pub srgb: bool,
    /// Contiguous LayerMajor mip payload bytes ready for `device.create_texture_with_data`.
    pub data: Vec<u8>,
}

/// Parse an original D2R `.texture` file directly from CASC bytes for GPU upload (zero PNG roundtrip,
/// zero CPU BCn decompression for 4x4-aligned BC1/BC3/BC4/BC5 textures).
pub fn parse_particle_texture(bytes: &[u8], mode: DirectTexMode) -> Result<ParsedBcn> {
    let u32_le = |at: usize| -> Result<u32> {
        bytes
            .get(at..at + 4)
            .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
            .ok_or_else(|| bad("truncated .texture header"))
    };
    need(bytes.len() >= 44 && u32_le(0)? == 0x2845443c, "unknown .texture header")?;
    let tag = (u32_le(4)? & 0xffff) as u16;
    let w0 = u32_le(8)?;
    let h0 = u32_le(12)?;
    let levels = u32_le(28)?;
    need(
        w0 > 0 && h0 > 0 && w0 <= 32768 && h0 <= 32768 && levels > 0 && levels <= 16 && bytes.len() >= 36 + levels as usize * 8,
        "invalid .texture dimensions or mip count",
    )?;
    let (block_edge, block_bytes): (u32, u32) = match tag {
        31 => (1, 4),
        57 | 58 | 63 => (4, 8),
        61 | 62 | 65 => (4, 16),
        _ => return Err(bad(format!("unsupported .texture format tag {tag}"))),
    };
    let srgb = match mode {
        DirectTexMode::ParticleUnorm1024 => false,
        DirectTexMode::EnergyShieldSrgb1024 => default_mesh::orb_on() && default_mesh::srgb_tag(u32::from(tag)),
        DirectTexMode::NativeSourceView => matches!(tag, 58 | 62),
    };
    let max_dim = match mode {
        DirectTexMode::NativeSourceView => u32::MAX,
        DirectTexMode::ParticleUnorm1024 | DirectTexMode::EnergyShieldSrgb1024 => 1024,
    };
    let mut first_mip = 0u32;
    while first_mip + 1 < levels && ((w0 >> first_mip).max(1)).max((h0 >> first_mip).max(1)) > max_dim {
        first_mip += 1;
    }
    let width = (w0 >> first_mip).max(1);
    let height = (h0 >> first_mip).max(1);

    // wgpu requires block-compressed textures to have mip-0 dimensions divisible by block_edge (4).
    // For tiny or non-multiple-of-4 BCn textures, fall back cleanly to RGBA8 decode.
    if block_edge > 1 && (width % block_edge != 0 || height % block_edge != 0) {
        let cap = if max_dim == u32::MAX { 8192 } else { max_dim as i32 };
        let img = texture::decode(bytes, cap)?;
        return Ok(ParsedBcn {
            width: img.width,
            height: img.height,
            mips: 1,
            format_tag: 31,
            srgb,
            data: img.pixels,
        });
    }

    let mut data = Vec::new();
    let mut mip_count = 0u32;
    for mip in first_mip..levels {
        let entry = 36 + mip as usize * 8;
        let size = u32_le(entry)? as usize;
        let rel = u32_le(entry + 4)? as i32 as i64;
        let offset = entry as i64 + 4 + rel;
        let w = (w0 >> mip).max(1);
        let h = (h0 >> mip).max(1);
        let expected = u64::from(w.div_ceil(block_edge)) * u64::from(h.div_ceil(block_edge)) * u64::from(block_bytes);
        need(
            offset >= 36 + levels as i64 * 8
                && (offset as usize) <= bytes.len()
                && size <= bytes.len() - offset as usize
                && size as u64 == expected,
            "invalid .texture mip payload",
        )?;
        data.extend_from_slice(&bytes[offset as usize..offset as usize + size]);
        mip_count += 1;
    }
    need(mip_count > 0, "empty .texture mip chain")?;
    Ok(ParsedBcn {
        width,
        height,
        mips: mip_count,
        format_tag: tag,
        srgb,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_texture(tag: u16, width: u32, height: u32, mips: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0x2845443cu32.to_le_bytes());
        out.extend_from_slice(&(u32::from(tag)).to_le_bytes());
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&(mips.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        let header_end = 36 + mips.len() * 8;
        let mut cur = header_end;
        for (_, _, bytes) in mips {
            let entry = out.len();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            let rel = (cur as i64 - (entry as i64 + 4)) as i32;
            out.extend_from_slice(&rel.to_le_bytes());
            cur += bytes.len();
        }
        for (_, _, bytes) in mips {
            out.extend_from_slice(bytes);
        }
        out
    }

    #[test]
    fn uber_normal_requires_loaded_alpha_and_green() {
        let path = "data/hd/vfx/textures/test.texture".to_string();
        assert_eq!(valid_normal_path(String::new(), |_| unreachable!()), None);
        assert_eq!(valid_normal_path(WHITE.into(), |_| unreachable!()), None);
        assert_eq!(valid_normal_path(path.clone(), |_| None), None);
        for (tag, len, ok) in [(61, 16, true), (62, 16, true), (65, 16, false), (61, 3, false)] {
            let bytes = synthetic_texture(tag, 4, 4, &[(4, 4, vec![0; len])]);
            let resolved = valid_normal_path(path.clone(), |_| d2r_assets::texture::read_texture(&bytes).ok());
            assert_eq!(resolved.is_some(), ok, "tag {tag}, length {len}");
        }
    }

    #[test]
    fn parse_bcn_modes_and_bc5() {
        // BC3 sRGB tag 62, 2 mips: 8x8 (4 blocks = 64B) + 4x4 (1 block = 16B)
        let tex62 = synthetic_texture(62, 8, 8, &[(8, 8, vec![0xaa; 64]), (4, 4, vec![0xbb; 16])]);
        let p_unorm = parse_particle_texture(&tex62, DirectTexMode::ParticleUnorm1024).unwrap();
        assert_eq!((p_unorm.width, p_unorm.height, p_unorm.mips, p_unorm.format_tag, p_unorm.srgb), (8, 8, 2, 62, false));
        assert_eq!(p_unorm.data.len(), 80);

        let p_native = parse_particle_texture(&tex62, DirectTexMode::NativeSourceView).unwrap();
        assert!(p_native.srgb);

        // BC5 tag 65, 4x4 (1 block = 16B)
        let tex65 = synthetic_texture(65, 4, 4, &[(4, 4, vec![0x11; 16])]);
        let p65 = parse_particle_texture(&tex65, DirectTexMode::ParticleUnorm1024).unwrap();
        assert_eq!((p65.width, p65.height, p65.mips, p65.format_tag, p65.srgb), (4, 4, 1, 65, false));
        assert_eq!(p65.data, vec![0x11; 16]);

        // 2048x2048 capped to 1024 for ParticleUnorm1024 (starts at mip 1), kept at 2048 for NativeSourceView
        let m0 = vec![0u8; (2048 / 4) * (2048 / 4) * 8];
        let m1 = vec![1u8; (1024 / 4) * (1024 / 4) * 8];
        let tex57 = synthetic_texture(57, 2048, 2048, &[(2048, 2048, m0), (1024, 1024, m1)]);
        let p_cap = parse_particle_texture(&tex57, DirectTexMode::ParticleUnorm1024).unwrap();
        assert_eq!((p_cap.width, p_cap.height, p_cap.mips), (1024, 1024, 1));
        let p_full = parse_particle_texture(&tex57, DirectTexMode::NativeSourceView).unwrap();
        assert_eq!((p_full.width, p_full.height, p_full.mips), (2048, 2048, 2));

        // Non-multiple-of-4 BC1 (2x2) falls back to RGBA8 decode
        let tex_tiny = synthetic_texture(57, 2, 2, &[(2, 2, vec![0u8; 8])]);
        let p_tiny = parse_particle_texture(&tex_tiny, DirectTexMode::ParticleUnorm1024).unwrap();
        assert_eq!((p_tiny.width, p_tiny.height, p_tiny.mips, p_tiny.format_tag), (2, 2, 1, 31));
        assert_eq!(p_tiny.data.len(), 16);
    }

    #[test]
    fn uber_single_flight_loads_once_across_concurrent_workers_and_after_idle_release() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Barrier;
        use std::time::Duration;

        let slot: Arc<Mutex<Option<Arc<usize>>>> = Arc::new(Mutex::new(None));
        let init_guard: Arc<Mutex<()>> = Arc::new(Mutex::new(()));
        let loads = Arc::new(AtomicUsize::new(0));

        let run_wave = |expected_loads: usize| {
            let barrier = Arc::new(Barrier::new(8));
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let slot = Arc::clone(&slot);
                    let init_guard = Arc::clone(&init_guard);
                    let loads = Arc::clone(&loads);
                    let barrier = Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        get_or_init_single_flight(&slot, &init_guard, || -> Result<Arc<usize>> {
                            let n = loads.fetch_add(1, Ordering::SeqCst) + 1;
                            std::thread::sleep(Duration::from_millis(15));
                            Ok(Arc::new(n))
                        })
                        .unwrap()
                    })
                })
                .collect();
            let results: Vec<Arc<usize>> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            assert_eq!(loads.load(Ordering::SeqCst), expected_loads);
            for r in &results[1..] {
                assert!(Arc::ptr_eq(&results[0], r));
            }
            assert_eq!(*results[0], expected_loads);
        };

        run_wave(1);
        assert!(lock(&slot).take().is_some());
        run_wave(2);
    }

    #[test]
    fn light_only_program_requires_light_receiver_and_binds_zero_records() {
        use d2r_particles::pvm::{
            asset::{Field, Model, Object},
            bind::LayerProgram,
        };

        fn link_array(ids: &[u32]) -> Vec<u8> {
            let mut out = Vec::with_capacity(4 + ids.len() * 4);
            out.extend_from_slice(&(ids.len() as u32).to_le_bytes());
            for id in ids {
                out.extend_from_slice(&id.to_le_bytes());
            }
            out
        }

        fn synth_program(renderers: Option<(u32, u32)>) -> Arc<EffectProgram> {
            let mut objects = vec![Object {
                uid: 1,
                kind: "CLayerCompileCache".into(),
                fields: vec![Field::new(
                    "Renderers",
                    "link[]",
                    &link_array(if renderers.is_some() { &[2] } else { &[] }),
                    "",
                    Vec::new(),
                )],
            }];
            if let Some((geom_light, decal)) = renderers {
                objects.push(Object {
                    uid: 2,
                    kind: "CLayerCompileCacheRenderer".into(),
                    fields: vec![
                        Field::new("FeatureSetPath", "string", &[], "vfx/materials/Diablo_Light.pkma", Vec::new()),
                        Field::new("RendererClass", "uint", &0u32.to_le_bytes(), "", Vec::new()),
                        Field::new("Properties", "link[]", &link_array(&[3, 4]), "", Vec::new()),
                    ],
                });
                objects.push(Object {
                    uid: 3,
                    kind: "CLayerCompileCacheRendererProperty".into(),
                    fields: vec![
                        Field::new("PropertyName", "string", &[], "GeometryLight", Vec::new()),
                        Field::new("PropertyValueNumeric", "uint", &geom_light.to_le_bytes(), "", Vec::new()),
                    ],
                });
                objects.push(Object {
                    uid: 4,
                    kind: "CLayerCompileCacheRendererProperty".into(),
                    fields: vec![
                        Field::new("PropertyName", "string", &[], "Decal", Vec::new()),
                        Field::new("PropertyValueNumeric", "uint", &decal.to_le_bytes(), "", Vec::new()),
                    ],
                });
            }
            Arc::new(EffectProgram::from_layers_and_model(
                vec![LayerProgram {
                    id: 0,
                    source_uid: "$00000001".into(),
                    ..LayerProgram::default()
                }],
                Model { version: (2, 9, 5), revision: 8000, objects },
            ))
        }

        let session = DirectSession {
            legacy: PathBuf::new(),
            uber: Mutex::new(None),
            uber_init: Mutex::new(()),
            packing: std::sync::atomic::AtomicBool::new(false),
            files: Mutex::new(HashMap::new()),
            models: Mutex::new(HashMap::new()),
            tangents: Mutex::new(HashMap::new()),
            tex_meta: Mutex::new(HashMap::new()),
        };
        let spec = EffectSpec {
            key: "test_light_only".into(),
            source: "data/hd/vfx/particles/test/fx_companion_light.particles".into(),
            frames: 60,
            sim: d2r_particles::pvm::InstanceConfig::default(),
            soft_ps: false,
            atlas_screen_aligned: true,
            lit: false,
            withhold_capsule_quads: false,
        };

        let light_prog = synth_program(Some((1, 0)));
        let Err(refused) = bind_direct_program(&session, &spec, &PackOptions::default(), None, None, "cast", light_prog.clone()) else {
            panic!("light-only program must fail without light_receiver");
        };
        assert!(refused.0.contains("no renderable mesh/billboard samples"), "{}", refused.0);

        let light_opt = PackOptions { light_receiver: true, ..Default::default() };
        let bound = bind_direct_program(&session, &spec, &light_opt, None, None, "cast", light_prog).unwrap();
        assert_eq!(bound.key, spec.source);
        assert!(bound.records.is_empty());
        assert!(bound.direct_pvm.as_ref().is_some_and(|d| d.templates.is_empty()));

        let decal_light = synth_program(Some((1, 1)));
        assert!(bind_direct_program(&session, &spec, &light_opt, None, None, "cast", decal_light).is_err());

        let empty_prog = synth_program(None);
        assert!(bind_direct_program(&session, &spec, &light_opt, None, None, "cast", empty_prog).is_err());
    }
}

/// Diagnostic layer isolation for GPU comparisons: `D2R_DIRECT_DROP_LAYERS=<program name part>:<layer>,<layer>`
/// leaves those layers of the matching directly bound programs out (unset: nothing is dropped).
pub const DROP_LAYERS_ENV: &str = "D2R_DIRECT_DROP_LAYERS";

fn drops_layer(source: &str, li: usize) -> bool {
    static SPEC: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SPEC.get_or_init(|| std::env::var(DROP_LAYERS_ENV).ok()).as_deref().is_some_and(|v| drop_layers_from(v, source, li))
}

/// The decision of [`DROP_LAYERS_ENV`] value `spec` for layer `li` of program `source`.
pub fn drop_layers_from(spec: &str, source: &str, li: usize) -> bool {
    let Some((name, layers)) = spec.split_once(':') else { return false };
    !name.trim().is_empty()
        && source.to_ascii_lowercase().contains(&name.trim().to_ascii_lowercase())
        && layers.split(',').any(|l| l.trim().parse::<usize>().is_ok_and(|n| n == li))
}

#[cfg(test)]
mod drop_layers_tests {
    #[test]
    fn drop_layers_spec() {
        let tp = "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff.particles";
        assert!(super::drop_layers_from("town_portal_newstuff:6,18", tp, 6));
        assert!(super::drop_layers_from("Town_Portal_NewStuff: 18", tp, 18));
        assert!(!super::drop_layers_from("town_portal_newstuff:6,18", tp, 8));
        assert!(!super::drop_layers_from("sandmaggot:6", tp, 6));
        assert!(!super::drop_layers_from("town_portal", tp, 6));
        assert!(!super::drop_layers_from(":6", tp, 6));
    }
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod share_tests;
