//! Flying skulls of attracted exp orbs in the 887 draw path.
//!
//! What is drawn (original, not tuned): the four Oblivion Knight skull missile programs
//! `data/hd/vfx/particles/missiles/skull_{ice,fire,poison,unholy}/vfx_skull_*.particles`
//! (missiles undeadmissile3/2/1/4), the corresponding missiles of the four doomknight3 hand orbs that
//! the exp orbs show on the ground. The moving-owner captures are the same approved
//! 168 bundles used by pickup prototype170 (`fx-149f5000000{0..3}`, 180 frames at 60 Hz).
//!
//! Host policies (labelled):
//! - transform (pickup170 rule, custom gameplay approved 2026-11-06): the capture owner moved
//!   [`CAPTURE_OWNER_SPEED`] * (frame + 1) / 60 along +Z. The instance world first subtracts that
//!   capture translation, then rotates the capture axes (+Z forward, +Y up) to the current heading,
//!   then translates to the current skull position. The whole recorded snapshot steers with the
//!   skull; native curved world-space birth history is NOT simulated (170 limitation, accepted there).
//! - frame = flight age in 60 Hz frames since the attraction latch (170 rule); flights older than
//!   the recording HOLD the last recorded frame (887 `tail_hold` precedent; AUTHORED host policy).
//! - skull head core: the Standard model renderer (`undeadmissile_0{1,2,4}_lod0`) is omitted by the
//!   149 packager (`omittedUnsupported149`: "Standard model material adapter unresolved") and is NOT
//!   drawn by this module (UNRESOLVED / absent; separate Standard core step).
//! - painted meshes: the records with `vertex-colors.d12` (D2VCOL01, one f32 RGBA per part vertex)
//!   carry their colours in VFX76 bytes 60..76 (`d2r_particles::packing::VfxVertex` colour field,
//!   875 reader); `particle_gpu` binds the painted five-attribute layout for them.
//! - soft particles: `SoftParticles.SoftnessDistance` of every soft record from the original
//!   container (905 rule, matched by record part because effect.json also lists the omitted core).
//!
//! Runtime inputs (route, one console line `906 skull route` at scene start, [`route_line`]):
//! - repo runs: the recorded bundles and core streams under `--root` (native 149/168 captures, host only);
//! - portable package (recordings absent): the prepared entry `prep-skulls`
//!   (`prepared::skull`, converted at first start from the installed skull programs: Rust pvm with
//!   the probe_host skull_capture profile and pose history rows); frames then come live (Poses) from
//!   `live_skull`, the core from the entry's `cores/<colour>-transforms.bin`.
//! The original containers are read through `d2r_assets::gamefiles` (installed game when active).
use super::*;

/// Orb hand program -> skull missile program -> recorded 168 bundle (repo-relative).
pub const SKULL_BUNDLES: [(&str, &str, &str); 4] = [
    (
        "data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_col.particles",
        "data/hd/vfx/particles/missiles/skull_ice/vfx_skull_ice.particles",
        "artifacts/oblivion-knight-effects149/bundles/fx-149f50000000",
    ),
    (
        "data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_fir.particles",
        "data/hd/vfx/particles/missiles/skull_fire/vfx_skull_fire.particles",
        "artifacts/oblivion-knight-effects149/bundles/fx-149f50000001",
    ),
    (
        "data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_pos.particles",
        "data/hd/vfx/particles/missiles/skull_poison/vfx_skull_poison.particles",
        "artifacts/oblivion-knight-effects149/bundles/fx-149f50000002",
    ),
    (
        "data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_unh.particles",
        "data/hd/vfx/particles/missiles/skull_unholy/vfx_skull_unholy.particles",
        "artifacts/oblivion-knight-effects149/bundles/fx-149f50000003",
    ),
];
/// Root of the original skull containers (`<root>/<key>`; installed game when GameFiles is active).
pub const SKULL_SOURCE: &str = "artifacts/oblivion-knight-effects149/source";
/// Streamer serials of flying skulls (disjoint from placements, orbs 1<<40 and Diablo 1<<41).
pub const SKULL_SERIAL_BASE: u64 = 1 << 42;
/// 168 capture: owner speed along +Z in HD units/s (human-approved 22 u/s showcase capture).
pub const CAPTURE_OWNER_SPEED: f32 = 22.0;

/// Skull program of an orb hand program.
pub fn skull_for_orb(orb_program: &str) -> Option<&'static str> {
    SKULL_BUNDLES.iter().find(|(o, _, _)| *o == orb_program).map(|(_, s, _)| *s)
}
pub fn is_skull(key: &str) -> bool {
    SKULL_BUNDLES.iter().any(|(_, s, _)| *s == key)
}
/// Every skull key (catalogue keys of the host).
pub fn skull_keys() -> impl Iterator<Item = &'static str> {
    SKULL_BUNDLES.iter().map(|(_, s, _)| *s)
}

/// Every bundle path under `--root`: a relative path joins the root; an absolute path recorded by the
/// native packager (`<checkout>/artifacts/...`) is rebased onto the root from its `artifacts`
/// component, so the loader never opens anything outside `--root` (portable test zip, pack).
pub fn under_root(repo: &Path, recorded: &str) -> Result<PathBuf> {
    let p = recorded.replace('\\', "/");
    if !Path::new(&p).is_absolute() && !p.contains(':') {
        return Ok(repo.join(p));
    }
    let i = p.find("/artifacts/").ok_or_else(|| bad(format!("recorded path outside the artifacts tree: {recorded}")))?;
    Ok(repo.join(&p[i + 1..]))
}
/// The withheld line's reason (`missing input: <path>` for an absent file).
pub fn reason(e: &Error) -> String {
    match e {
        Error::Invalid(m) => m.clone(),
        e => e.to_string(),
    }
}
fn read(repo: &Path, path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|_| bad(format!("missing input: {}", rel(repo, path))))
}
fn rel(repo: &Path, path: &Path) -> String {
    path.strip_prefix(repo).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// Route of the skull inputs: the recorded 168 files under `--root` (repo runs) or the prepared
/// `prep-skulls` entry converted from the installed game (portable package).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Recorded,
    Prepared,
}
impl Route {
    pub fn label(self) -> &'static str {
        match self {
            Route::Recorded => "recorded 168",
            Route::Prepared => "prepared prep-skulls",
        }
    }
}
/// Route of a loaded skull effect (its bundle folder inside the prepared entry or not).
pub fn route_of(effect: &ParticleEffect) -> Route {
    match d2r_assets::prepared::get(crate::prepared::SKULLS) {
        Some(e) if effect.bundle.starts_with(&e.dir) => Route::Prepared,
        _ => Route::Recorded,
    }
}
/// Live skull frames by default: the skull records came from the prepared entry (no recordings under
/// `--root`, portable package). The scene then attaches `attach_skulls_live_auto` (pose rows without
/// `flight-history22.bin`); with the recordings the recorded frames stay the default.
pub fn live_default(catalogue: &Catalogue) -> bool {
    skull_keys().filter_map(|k| catalogue.effects.get(k)).any(|e| route_of(e) == Route::Prepared)
}
/// Route the core streams will take (`CoreFrames::load`): None = withheld (no input, or
/// `D2R_SKULL_CORE=off`).
pub fn core_route(repo: &Path) -> Option<Route> {
    if std::env::var("D2R_SKULL_CORE").is_ok_and(|v| v == "off") {
        return None;
    }
    if SKULL_CORES.iter().all(|(_, _, rel)| repo.join(rel).is_file()) {
        return Some(Route::Recorded);
    }
    let e = d2r_assets::prepared::get(crate::prepared::SKULLS)?;
    (0..SKULL_CORES.len()).all(|i| e.dir.join(crate::prepared::skull::core_name(i)).is_file()).then_some(Route::Prepared)
}
/// The one console line naming the skull route (scene start): static records, frame source, core.
pub fn route_line(streamer: &ParticleStreamer, repo: &Path) -> String {
    let routes: BTreeSet<&'static str> = skull_keys().filter_map(|k| streamer.catalogue.effects.get(k)).map(|e| route_of(e).label()).collect();
    let records = if routes.is_empty() { "WITHHELD".to_owned() } else { routes.into_iter().collect::<Vec<_>>().join(" + ") };
    let frames = match streamer.skulls_live.as_ref().map(|l| &l.rows) {
        None if routes_prepared(streamer) => "prepared entry frames (Poses capture)",
        None => "recorded 168 frames",
        Some(super::live_skull::Rows::Recorded(_)) => "live (recorded rows)",
        Some(super::live_skull::Rows::Poses) => "live (Poses)",
    };
    let core = core_route(repo).map_or("WITHHELD", Route::label);
    format!("906 skull route: records {records}, frames {frames}, core {core}")
}
fn routes_prepared(streamer: &ParticleStreamer) -> bool {
    live_default(&streamer.catalogue)
}

/// `ParticleEffect::load` for the 168 skull bundles: identical parse, plus the painted-mesh colours.
/// Route: the recorded bundle under `repo` when present, else the prepared `prep-skulls` bundle of the
/// same folder name. Every opened path is under `repo` or the entry; a missing file errors as
/// `missing input: <relative path>`.
pub fn load_effect(key: &str, repo: &Path) -> Result<Arc<ParticleEffect>> {
    let (_, _, dir) = SKULL_BUNDLES.iter().find(|(_, s, _)| *s == key).ok_or_else(|| bad(format!("{key}: not a skull program")))?;
    let recorded = repo.join(dir);
    let mut effect = if recorded.join("effect.d12").is_file() {
        load_bundle(key, &recorded, repo, repo)?
    } else {
        let name = dir.rsplit('/').next().unwrap();
        match crate::prepared::bundle(crate::prepared::SKULLS, name) {
            Some((bundle, root)) => load_bundle(key, &bundle, &root, repo)?,
            None => return Err(bad(format!("missing input: {dir}/effect.d12 (no prepared {} bundle {name})", crate::prepared::SKULLS))),
        }
    };
    // The unholy skull takes the unholy orb's colour (897 / 897b port, both routes).
    if key == UNHOLY_SKULL {
        install(None);
        if !recolour_enabled() {
            println!("906 orb skull recolour OFF ({RECOLOUR_ENV}=0): the unholy skull draws its original white/grey");
        } else {
            match recolour(&mut effect, repo, &recolour_dir()) {
                Ok(r) => {
                    println!("{}", r.line());
                    install(Some(Arc::new(r)));
                }
                Err(e) => println!("906 orb skull recolour WITHHELD ({}): the unholy skull draws its original white/grey", reason(&e)),
            }
        }
    }
    Ok(effect)
}
/// The parse of one skull bundle: record folders and texture paths relative to `root` (the repo for the
/// recorded bundles, the entry for the prepared ones); the original program for the softness under `repo`
/// (installed game when GameFiles is active).
fn load_bundle(key: &str, bundle: &Path, root: &Path, repo: &Path) -> Result<Arc<ParticleEffect>> {
    // start: the record files through the bundle's pack when it has one (prepared skull bundles)
    pack::with_files(bundle, |fs| load_bundle_in(fs, key, bundle, root, repo))
}
fn load_bundle_in(fs: &dyn pack::Files, key: &str, bundle: &Path, root: &Path, repo: &Path) -> Result<Arc<ParticleEffect>> {
    let bundle = bundle.to_path_buf();
    let b = read(root, &bundle.join("effect.d12"))?;
    need(b.len() >= 40 && &b[..8] == b"D2FXSC01", "recorded scene signature")?;
    let count = u32_at(&b, 8)? as usize;
    let duration = f32::from_le_bytes(b[12..16].try_into().unwrap());
    let bounds: [f32; 6] = floats(&b, 16)?;
    need(count > 0 && count <= 512, "recorded scene draw count")?;
    let asset = read(root, &bundle.join("asset.d12"))?;
    let parts = d2r_particles::playback::read_captured_geometry(&d2r_assets::source::AssetBytes::new(bundle.join("asset.d12").to_string_lossy().as_ref(), asset)).map_err(bad)?;
    let (mut at, mut records, mut geometry, mut textures, mut atlas_tiles) = (40, Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for _ in 0..count {
        let (part, additive, n) = (u32_at(&b, at)?, u32_at(&b, at + 4)?, u32_at(&b, at + 8)? as usize);
        at += 12;
        let folder = under_root(root, std::str::from_utf8(b.get(at..at + n).ok_or_else(|| bad("folder"))?).map_err(bad)?)?;
        at += n;
        need(folder.join("mesh-preview.d12").is_file(), &format!("missing input: {}", rel(root, &folder.join("mesh-preview.d12"))))?;
        let rec = ParticleRecord::load_in(fs, part, additive != 0, &folder)?;
        let mesh = parts.get(part as usize).ok_or_else(|| bad("original part outside exact native asset"))?;
        let mut vertex = host64_to_vfx76(mesh.vertices64.bytes())?;
        let mut baked = None;
        if let Some(atlas) = rec.files.get("atlas.d12") {
            let frames = rec.frames;
            need(atlas.len() == 32 + frames * 36 && &atlas[..8] == b"D2ATLS01" && mesh.vertex_count == 4 && mesh.index_count == 6, "whole original four-corner atlas geometry")?;
            let first = (0..frames).find(|f| rec.enabled(*f)).ok_or_else(|| bad("record never enabled"))?;
            let tile = |f: usize| &atlas[32 + f * 36..32 + f * 36 + 32];
            vertex = atlas_vertices(&vertex, tile(first))?;
            baked = Some(tile(first).try_into().unwrap());
        }
        atlas_tiles.push(baked);
        if let Some(c) = rec.files.get("vertex-colors.d12") {
            paint(&mut vertex, c)?;
        }
        let tb = rec.files.get("textures.d12").ok_or_else(|| bad("textures.d12"))?;
        let (mut o, mut paths) = (0usize, Vec::new());
        for _ in 0..10 {
            let n = u32_at(tb, o)? as usize;
            o += 4;
            let s = std::str::from_utf8(tb.get(o..o + n).ok_or_else(|| bad("texture path"))?).map_err(bad)?;
            o += n;
            let p = under_root(root, s)?;
            need(p.is_file(), &format!("missing input: {}", rel(root, &p)))?;
            paths.push(p);
        }
        need(o == tb.len(), "texture list trailing data")?;
        geometry.push((Arc::<[u8]>::from(vertex), Arc::<[u8]>::from(mesh.indices32.bytes())));
        textures.push(paths);
        records.push(Arc::new(rec));
    }
    need(at == b.len(), "scene trailing bytes")?;
    let mut effect = Arc::new(ParticleEffect { key: key.into(), bundle, duration, bounds, records, geometry, textures, atlas_tiles, direct_pvm: None });
    soft(repo, &mut effect)?;
    Ok(effect)
}

/// D2VCOL01 (u32 vertex count, then f32 RGBA per vertex) into VFX76 bytes 60..76.
pub fn paint(vfx76: &mut [u8], colors: &[u8]) -> Result<()> {
    need(colors.len() >= 12 && &colors[..8] == b"D2VCOL01", "vertex colour signature")?;
    let n = u32_at(colors, 8)? as usize;
    need(vfx76.len() == n * 76 && colors.len() == 12 + n * 16, "one original colour per part vertex")?;
    for i in 0..n {
        vfx76[i * 76 + 60..i * 76 + 76].copy_from_slice(&colors[12 + i * 16..28 + i * 16]);
    }
    Ok(())
}

/// 905 rule for the skull records (matched by part; the omitted Standard core has no record).
fn soft(repo: &Path, effect: &mut Arc<ParticleEffect>) -> Result<()> {
    let bytes = d2r_assets::gamefiles::read_under(&repo.join(SKULL_SOURCE), &effect.key).map_err(|e| bad(format!("missing input: {} ({e})", effect.key)))?;
    let program = d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(bad)?;
    let meta: serde_json::Value = serde_json::from_slice(&read(repo, &effect.bundle.join("effect.json"))?).map_err(bad)?;
    let metas = meta["records"].as_array().ok_or_else(|| bad("records"))?;
    let e = Arc::get_mut(effect).ok_or_else(|| bad("skull effect shared before soft sidecars"))?;
    for rec in e.records.iter_mut() {
        let rm = metas.iter().find(|m| m["part"].as_u64() == Some(rec.part as u64)).ok_or_else(|| bad(format!("effect.json has no record for part {}", rec.part)))?;
        let (li, ri) = (rm["layer"].as_u64().ok_or_else(|| bad("layer"))? as usize, rm["renderer"].as_u64().ok_or_else(|| bad("renderer"))?);
        let props = super::native_particles::renderer_properties(&program, li, ri)?;
        if rm["ribbon"] == true || props.get("SoftParticles").copied().unwrap_or(0) == 0 {
            continue;
        }
        let distance = f32::from_bits(*props.get("SoftParticles.SoftnessDistance").ok_or_else(|| bad("SoftParticles.SoftnessDistance absent"))?);
        need(distance.is_finite() && distance > 0.0, "original softness distance")?;
        let mut sidecar = b"D2SOFT11".to_vec();
        sidecar.extend_from_slice(&distance.to_le_bytes());
        let r = Arc::get_mut(rec).ok_or_else(|| bad("skull record shared before soft sidecars"))?;
        match r.files.get("source-soft11.d12") {
            Some(packaged) => need(packaged[..] == sidecar[..], "packaged source-soft11 equals the source renderer softness")?,
            None => {
                r.files.insert("source-soft11.d12".to_owned(), Arc::from(sidecar));
            }
        }
    }
    Ok(())
}

/// One flying skull of this frame (host gameplay state; `orbfly` in the viewer).
#[derive(Clone, Copy, Debug)]
pub struct SkullDraw {
    /// Flight id (stable for the flight; the streamer serial is `SKULL_SERIAL_BASE + id`).
    pub id: u64,
    /// Skull program key (`SKULL_BUNDLES`).
    pub key: &'static str,
    /// Effect origin in world space (release: the orb centre, floor + 4.5).
    pub position: [f32; 3],
    /// Unit flight heading (world).
    pub heading: [f32; 3],
    /// Flight age in 60 Hz frames since the latch.
    pub age_frames: usize,
    /// Flight age x 60 (fractional; the pickup170 core interpolation and core transform use it).
    pub age60: f32,
}

impl SkullDraw {
    /// Recorded frame of this flight (flight age; older flights hold the last frame, tail_hold).
    pub fn frame(&self, recorded_frames: usize) -> usize {
        self.age_frames.min(recorded_frames.saturating_sub(1))
    }
    /// pickup170 instance world of this flight at its recorded frame (`world`); the per-frame
    /// effect world a Standard skull core composes with (`S*R*T(core) x world`, step b).
    pub fn world(&self, recorded_frames: usize) -> M4 {
        world(self.position, self.heading, self.frame(recorded_frames))
    }
}

/// pickup170 instance world for recorded frame `frame`: translate(-capture owner) * heading basis * translate(position).
pub fn world(position: [f32; 3], heading: [f32; 3], frame: usize) -> M4 {
    world_at_fractional_frame(position, heading, frame as f32)
}
/// [`world`] at a fractional recorded frame (pickup170 `Pose170` at age*60).
pub fn world_at_fractional_frame(position: [f32; 3], heading: [f32; 3], frame: f32) -> M4 {
    let f = heading;
    let up = [0.0f32, 1.0, 0.0];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let norm = |a: [f32; 3]| {
        let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        if l > 1e-6 { Some([a[0] / l, a[1] / l, a[2] / l]) } else { None }
    };
    let f = norm(f).unwrap_or([0.0, 0.0, 1.0]);
    // capture axes: +X right = up x forward, +Y up, +Z forward (proper rotation, det +1)
    let r = norm(cross(up, f)).unwrap_or([1.0, 0.0, 0.0]);
    let u = cross(f, r);
    let rot: M4 = [r[0], r[1], r[2], 0.0, u[0], u[1], u[2], 0.0, f[0], f[1], f[2], 0.0, 0.0, 0.0, 0.0, 1.0];
    let owner = CAPTURE_OWNER_SPEED * (frame + 1.0) / 60.0;
    mat(&mat(&translate([0.0, 0.0, -owner]), &rot), &translate(position))
}

/// Step (b) skull head core: skull program -> original Standard model (installed files, LOD0) ->
/// recorded 168 core transform stream (`D2COR149`; class (ii) derived recording, root-relative).
pub const SKULL_CORES: [(&str, &str, &str); 4] = [
    ("data/hd/vfx/particles/missiles/skull_ice/vfx_skull_ice.particles", "data/hd/vfx/meshes/missiles/undeadmissile_01/undeadmissile_01_lod0.model", "artifacts/oblivion-knight-effects149/staged-scene02/ice-transforms.bin"),
    ("data/hd/vfx/particles/missiles/skull_fire/vfx_skull_fire.particles", "data/hd/vfx/meshes/missiles/undeadmissile_02/undeadmissile_02_lod0.model", "artifacts/oblivion-knight-effects149/staged-scene02/fire-transforms.bin"),
    ("data/hd/vfx/particles/missiles/skull_poison/vfx_skull_poison.particles", "data/hd/vfx/meshes/missiles/undeadmissile_01/undeadmissile_01_lod0.model", "artifacts/oblivion-knight-effects149/staged-scene02/poison-transforms.bin"),
    ("data/hd/vfx/particles/missiles/skull_unholy/vfx_skull_unholy.particles", "data/hd/vfx/meshes/missiles/undeadmissile_04/undeadmissile_04_lod0.model", "artifacts/oblivion-knight-effects149/staged-scene02/unholy-transforms.bin"),
];
/// Distinct core model paths, sorted (for `map_actor::ModelInstances::load`).
pub fn core_models() -> Vec<&'static str> {
    let mut v: Vec<&str> = SKULL_CORES.iter().map(|(_, m, _)| *m).collect();
    v.sort();
    v.dedup();
    v
}
/// pickup170 `SkullCoreFrame` {position, scale, orientation (x, y, z, w), enabled} of one recorded frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkullCoreFrame {
    pub position: [f32; 3],
    pub scale: [f32; 3],
    pub orientation: [f32; 4],
    pub enabled: bool,
}
/// The four core streams, indexed like [`SKULL_CORES`].
#[derive(Clone, Debug)]
pub struct CoreFrames {
    pub streams: Vec<Vec<SkullCoreFrame>>,
    /// Where the streams came from (recorded under `--root`, or the prepared entry).
    pub route: Route,
}
impl CoreFrames {
    /// The recorded streams under `repo` when all four are present, else the prepared `prep-skulls`
    /// streams (`cores/<colour>-transforms.bin`, `prepared::skull`); neither = `missing input: <path>`.
    pub fn load(repo: &Path) -> Result<Self> {
        if SKULL_CORES.iter().all(|(_, _, rel)| repo.join(rel).is_file()) {
            return Self::load_recorded(repo);
        }
        let Some(e) = d2r_assets::prepared::get(crate::prepared::SKULLS) else {
            let rel = SKULL_CORES.iter().map(|(_, _, r)| *r).find(|r| !repo.join(r).is_file()).unwrap();
            return Err(bad(format!("missing input: {rel} (no prepared {} entry)", crate::prepared::SKULLS)));
        };
        let mut streams = Vec::new();
        for i in 0..SKULL_CORES.len() {
            let name = crate::prepared::skull::core_name(i);
            streams.push(Self::parse(&read(&e.dir, &e.dir.join(&name))?)?);
        }
        Ok(Self { streams, route: Route::Prepared })
    }
    /// Read the recorded `D2COR149` streams under `repo` (a missing file errors as `missing input: <path>`).
    pub fn load_recorded(repo: &Path) -> Result<Self> {
        let mut streams = Vec::new();
        for (_, _, rel) in SKULL_CORES {
            streams.push(Self::parse(&read(repo, &repo.join(rel))?)?);
        }
        Ok(Self { streams, route: Route::Recorded })
    }
    /// One `D2COR149` stream: u32 row count, then 44-byte rows {pos3, scale3, quat xyzw, u32 enabled}.
    pub fn parse(b: &[u8]) -> Result<Vec<SkullCoreFrame>> {
        need(b.len() >= 12 && &b[..8] == b"D2COR149", "core stream signature")?;
        let n = u32_at(b, 8)? as usize;
        need(n > 0 && b.len() == 12 + n * 44, "core stream rows (44 bytes)")?;
        let row = |i: usize| {
            let r = &b[12 + i * 44..56 + i * 44];
            let f: [f32; 10] = std::array::from_fn(|k| f32::from_le_bytes(r[k * 4..k * 4 + 4].try_into().unwrap()));
            SkullCoreFrame { position: [f[0], f[1], f[2]], scale: [f[3], f[4], f[5]], orientation: [f[6], f[7], f[8], f[9]], enabled: r[40..44].iter().any(|x| *x != 0) }
        };
        Ok((0..n).map(row).collect())
    }
    /// pickup170 core world of one flight: a = min(floor(age60), n-1), b = min(a+1, n-1),
    /// alpha = age60 - a; nothing while frame a is disabled; else lerp position/scale, slerp the
    /// orientation (DirectXMath), world = S * R(q) * T(pos) * Pose170(age60). Row-vector, translation 12..14.
    pub fn world(&self, d: &SkullDraw) -> Option<M4> {
        let k = SKULL_CORES.iter().position(|(s, _, _)| *s == d.key)?;
        let fs = self.streams.get(k)?;
        let ft = d.age60.max(0.0);
        let a = (ft as usize).min(fs.len() - 1);
        let b = (a + 1).min(fs.len() - 1);
        let alpha = ft - a as f32;
        let (fa, fb) = (&fs[a], &fs[b]);
        if !fa.enabled {
            return None;
        }
        let lerp = |x: [f32; 3], y: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| x[i] + (y[i] - x[i]) * alpha) };
        let (p, sc, q) = (lerp(fa.position, fb.position), lerp(fa.scale, fb.scale), slerp_orientation(fa.orientation, fb.orientation, alpha));
        let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
        #[rustfmt::skip]
        let r: M4 = [
            1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w), 0.0,
            2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w), 0.0,
            2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y), 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let s: M4 = [sc[0], 0.0, 0.0, 0.0, 0.0, sc[1], 0.0, 0.0, 0.0, 0.0, sc[2], 0.0, 0.0, 0.0, 0.0, 1.0];
        let core = mat(&mat(&s, &r), &translate(p));
        Some(mat(&core, &world_at_fractional_frame(d.position, d.heading, ft)))
    }
    /// This frame's (model index, world) list for `ModelInstances::stage`; `index` maps a model path.
    pub fn worlds(&self, draws: &[SkullDraw], index: &dyn Fn(&str) -> Option<usize>, out: &mut Vec<(usize, M4)>) {
        out.clear();
        for d in draws {
            let Some((_, model, _)) = SKULL_CORES.iter().find(|(s, _, _)| *s == d.key) else { continue };
            if let (Some(mi), Some(w)) = (index(model), self.world(d)) {
                out.push((mi, w));
            }
        }
    }
}
/// DirectXMath `XMQuaternionSlerp` (shortest arc; linear weights when the arc is below its epsilon).
fn slerp_orientation(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let mut cos = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let sign = if cos < 0.0 { -1.0 } else { 1.0 };
    cos *= sign;
    let (s0, s1) = if cos < 1.0 - 0.000_01 {
        let sin = (1.0 - cos * cos).sqrt();
        let o = sin.atan2(cos);
        (((1.0 - t) * o).sin() / sin, (t * o).sin() / sin)
    } else {
        (1.0 - t, t)
    };
    std::array::from_fn(|i| a[i] * s0 + b[i] * s1 * sign)
}

/// Streamer block: flying skull instances and their recorded draws of this frame.
pub(super) fn select(s: &mut ParticleStreamer, view: &M4, projection: &M4, stats: &mut ParticleFrameStats, out: &mut Vec<ParticleDraw>) {
    s.instances.retain(|k, _| *k < SKULL_SERIAL_BASE || *k >= SKULL_SERIAL_BASE << 1);
    // Live flights (original programs in the pvm, `live_skull`) when attached.
    if let Some(live) = s.skulls_live.as_mut() {
        let draws = &s.skulls;
        live.retain_by(|id| draws.iter().any(|d| d.id == id));
    }
    // orb: the recolour of this frame (unholy skull only; None = original colours).
    let recolour = current();
    for d in &s.skulls {
        let Some(effect) = s.catalogue.effects.get(d.key) else { continue };
        let rc = recolour.as_deref().filter(|r| d.key == UNHOLY_SKULL && r.constant.len() == effect.records.len());
        let n = effect.records.iter().map(|r| r.available()).min().unwrap_or(0);
        if n == 0 {
            continue;
        }
        if let Some(live) = s.skulls_live.as_mut() {
            let frame = live.frame_of(d.age_frames);
            if let Some(frames) = live.frames(d.id, d.key, d.age_frames) {
                // Same pickup170 instance world as the recorded path, at the simulated frame (the live owner
                // moves like the capture owner); recorded rows hold after their last frame.
                let world = world(d.position, d.heading, frame);
                let serial = SKULL_SERIAL_BASE + d.id;
                let inst = ParticleInstance { serial, window: (0, 0), key: d.key.to_owned(), world, spawned: 0.0, entity_id: d.id, source: String::new(), owner: None, world_bounds: transform_bounds(&effect.bounds, &world) };
                let vis = visible(&inst.world_bounds, view, projection);
                s.instances.insert(serial, inst);
                if !vis {
                    stats.culled_instances += 1;
                    continue;
                }
                stats.visible_instances += 1;
                for (r, fr) in frames.iter().enumerate() {
                    if super::live_skull::enabled(fr) {
                        stats.live_draws += 1;
                        let mut fr = fr.clone();
                        if let Some(rc) = rc.filter(|rc| rc.constant[r]) {
                            constant_sample(&mut fr.sample, rc.q16);
                        }
                        out.push(ParticleDraw { instance: serial, record: r, frame, data: Some(Arc::new(fr)) });
                    }
                }
                continue;
            }
            // The live instance failed (reported once in `errors`): this flight falls through to the recorded frames.
        }
        let frame = d.frame(n);
        let hold = d.age_frames >= n;
        let world = d.world(n);
        let serial = SKULL_SERIAL_BASE + d.id;
        let inst = ParticleInstance { serial, window: (0, 0), key: d.key.to_owned(), world, spawned: 0.0, entity_id: d.id, source: String::new(), owner: None, world_bounds: transform_bounds(&effect.bounds, &world) };
        let vis = visible(&inst.world_bounds, view, projection);
        s.instances.insert(serial, inst);
        if !vis {
            stats.culled_instances += 1;
            continue;
        }
        stats.visible_instances += 1;
        for (r, rec) in effect.records.iter().enumerate() {
            if rec.enabled(frame) {
                if hold {
                    stats.tail_hold_draws += 1;
                }
                // orb: a recoloured record draws its recorded frame with the generated colour constant.
                let data = rc.filter(|rc| rc.constant[r]).and_then(|rc| rec.store.frame(frame).ok().map(|mut fr| {
                    constant_sample(&mut fr.sample, rc.q16);
                    fr
                }));
                out.push(ParticleDraw { instance: serial, record: r, frame, data: data.map(Arc::new) });
            }
        }
    }
}

// ------------------------------------------------------------------ orb ----
// Authored deviation (897/897b): at startup, tint the flying unholy skull to match
// its purple experience orb. Read the tint from the installed orb bundle and
// generate the ramp in the host cache. D2R_ORB_SKULL_RECOLOUR=0 disables it.
// - Read stream RGB at byte 64 of orb part 1, frame 114. Negative values clamp
//   to zero. Quantise with q_i = floor(clamp(c_i,0,1)*65536+0.5).
// - For records using the grey ramp at t17, replace only that texture. Each
//   channel becomes (v*q_i + 32768) >> 16. Keep alpha.
// - For the other records (trail billboards and painted smoke meshes), tint the
//   stream on every frame using f32(max(r,g,b) * q_i/65536). Keep alpha.

/// Off switch (`0` = the original white/grey unholy skull).
pub const RECOLOUR_ENV: &str = "D2R_ORB_SKULL_RECOLOUR";
/// The recoloured skull program and the orb whose colour it takes.
pub const UNHOLY_SKULL: &str = SKULL_BUNDLES[3].1;
pub const UNHOLY_ORB: &str = SKULL_BUNDLES[3].0;
/// 897: the orb renderer that colours through the same ramp: record part 1 at frame 114.
pub const ORB_COLOUR_PART: u32 = 1;
pub const ORB_COLOUR_FRAME: usize = 114;
/// Texture slot of the ramp (t17 = textures.d12 entry 7).
pub const RAMP_SLOT: usize = 7;
/// Stream byte 64 (per-particle colour float4) = 308-byte sample byte 48 + 64.
pub const COLOUR_AT: usize = 48 + 64;
/// Documented scope (897 / 897b): 24 ramp records, 19 constant records.
pub const SCOPE: (usize, usize) = (24, 19);

pub fn recolour_enabled() -> bool {
    std::env::var(RECOLOUR_ENV).map_or(true, |v| v.trim() != "0")
}
/// 897: q_i = floor(clamp(c_i, 0, 1) * 65536 + 0.5) (f64 arithmetic as the Python reference).
pub fn color_q16(c: [f32; 3]) -> [u32; 3] {
    c.map(|x| ((x as f64).clamp(0.0, 1.0) * 65536.0 + 0.5).floor() as u32)
}
/// 897 ramp rule on RGBA8 texels: rgb = (v*q + 32768) >> 16, alpha unchanged.
pub fn ramp_rule(rgba: &[u8], q: [u32; 3]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for px in out.chunks_exact_mut(4) {
        for k in 0..3 {
            px[k] = ((px[k] as u32 * q[k] + 32768) >> 16) as u8;
        }
    }
    out
}
/// 897b constant rule: rgb = f32(max(r,g,b) * q_k/65536), alpha unchanged (q_k/65536 is exact in f32; the
/// product is rounded once, as the reference's f64 product rounded to f32).
pub fn constant_rule(c: [f32; 4], q: [u32; 3]) -> [f32; 4] {
    let m = c[0].max(c[1]).max(c[2]);
    let h = q.map(|x| x as f64 / 65536.0);
    [(m as f64 * h[0]) as f32, (m as f64 * h[1]) as f32, (m as f64 * h[2]) as f32, c[3]]
}
/// [`constant_rule`] on a 308-byte frame sample (stream colour at sample byte 112).
pub fn constant_sample(sample: &mut [u8; SAMPLE], q: [u32; 3]) {
    let c: [f32; 4] = std::array::from_fn(|k| f32::from_le_bytes(sample[COLOUR_AT + 4 * k..COLOUR_AT + 4 * k + 4].try_into().unwrap()));
    for (k, v) in constant_rule(c, q).iter().enumerate() {
        sample[COLOUR_AT + 4 * k..COLOUR_AT + 4 * k + 4].copy_from_slice(&v.to_le_bytes());
    }
}

/// The installed recolour of the unholy skull (start-up result).
#[derive(Clone, Debug)]
pub struct Recolour {
    /// f32 bits of the orb colour (stream byte 64, rgb) and its q16.
    pub colour_bits: [u32; 3],
    pub q16: [u32; 3],
    /// Per record of the unholy skull effect: the ramp at t17 replaced / the colour constant recoloured.
    pub ramp: Vec<bool>,
    pub constant: Vec<bool>,
    /// Records of each set that are enabled on at least one recorded frame.
    pub enabled: (usize, usize),
    pub ramp_source: PathBuf,
    pub ramp_out: PathBuf,
    pub ramp_extent: [u32; 2],
    pub ramp_rgba_sha256: String,
}
impl Recolour {
    pub fn line(&self) -> String {
        let n = |v: &[bool]| v.iter().filter(|x| **x).count();
        format!(
            "906 orb skull recolour: USER-REQUESTED AUTHORED DEVIATION (897/897b port) orb colour bits {:08x}/{:08x}/{:08x} q16 {:?}; ramp {}x{} RGBA8 (one shared texture, {} KiB, rgba sha256 {}) at t17 of {} records ({} enabled); colour constant of {} records ({} enabled); {}=0 off",
            self.colour_bits[0], self.colour_bits[1], self.colour_bits[2], self.q16, self.ramp_extent[0], self.ramp_extent[1], self.ramp_extent[0] * self.ramp_extent[1] * 4 / 1024, &self.ramp_rgba_sha256[..16], n(&self.ramp), self.enabled.0, n(&self.constant), self.enabled.1, RECOLOUR_ENV
        )
    }
}
static RECOLOUR: std::sync::Mutex<Option<Arc<Recolour>>> = std::sync::Mutex::new(None);
fn install(r: Option<Arc<Recolour>>) {
    *RECOLOUR.lock().unwrap_or_else(|p| p.into_inner()) = r;
}
/// The recolour in force (None = off, withheld or not loaded).
pub fn current() -> Option<Arc<Recolour>> {
    RECOLOUR.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Host cache folder of the generated ramp: beside the prepared folder (`D2R_PREPARED_DIR`, else the default),
/// like the bundle packs; never in the repository or a package.
pub fn recolour_dir() -> PathBuf {
    let prepared = std::env::var_os(d2r_assets::prepared::ENV_DIR).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(d2r_assets::prepared::default_dir);
    prepared.parent().map(Path::to_path_buf).unwrap_or(prepared).join("recolour")
}

/// The orb colour of the rule from the unholy orb bundle (prepared entry when installed, else the repo package):
/// (colour rgb, f32 bits, file name of the orb record's t17 texture).
pub fn orb_colour(repo: &Path) -> Result<([f32; 3], [u32; 3], String)> {
    let dir = super::experience_orbs::ORB_BUNDLES.iter().find(|(k, _)| *k == UNHOLY_ORB).map(|(_, d)| *d).ok_or_else(|| bad("unholy orb bundle"))?;
    let (bundle, root) = crate::prepared::particle_bundle(dir).unwrap_or_else(|| (repo.join(dir), repo.to_path_buf()));
    orb_colour_at(&bundle, &root)
}
/// [`orb_colour`] of one orb bundle (`root` = the folder its record paths are relative to).
pub fn orb_colour_at(bundle: &Path, root: &Path) -> Result<([f32; 3], [u32; 3], String)> {
    pack::with_files(bundle, |fs| -> Result<([f32; 3], [u32; 3], String)> {
        let b = fs.read(&bundle.join("effect.d12")).map_err(|e| bad(format!("missing input: {} ({e})", rel(root, &bundle.join("effect.d12")))))?;
        need(b.len() >= 40 && &b[..8] == b"D2FXSC01", "recorded scene signature")?;
        let count = u32_at(&b, 8)? as usize;
        let mut at = 40;
        for _ in 0..count {
            let (part, n) = (u32_at(&b, at)?, u32_at(&b, at + 8)? as usize);
            at += 12;
            let folder = PathBuf::from(std::str::from_utf8(b.get(at..at + n).ok_or_else(|| bad("folder"))?).map_err(bad)?);
            at += n;
            if part != ORB_COLOUR_PART {
                continue;
            }
            let folder = if folder.is_absolute() { folder } else { root.join(folder) };
            let rec = ParticleRecord::load_in(fs, part, false, &folder)?;
            let fr = rec.store.frame(ORB_COLOUR_FRAME)?;
            let bits: [u32; 3] = std::array::from_fn(|k| u32::from_le_bytes(fr.sample[COLOUR_AT + 4 * k..COLOUR_AT + 4 * k + 4].try_into().unwrap()));
            let tb = rec.files.get("textures.d12").ok_or_else(|| bad("orb textures.d12"))?;
            let mut o = 0usize;
            let mut ramp = String::new();
            for slot in 0..10 {
                let n = u32_at(tb, o)? as usize;
                let s = std::str::from_utf8(tb.get(o + 4..o + 4 + n).ok_or_else(|| bad("texture path"))?).map_err(bad)?;
                if slot == RAMP_SLOT {
                    ramp = file_name(Path::new(s));
                }
                o += 4 + n;
            }
            need(!ramp.is_empty(), "orb record t17")?;
            return Ok((bits.map(f32::from_bits), bits, ramp));
        }
        Err(bad(format!("unholy orb bundle has no record part {ORB_COLOUR_PART}")))
    })
}
fn file_name(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").rsplit('/').next().unwrap_or_default().to_ascii_lowercase()
}

/// Start-up recolour of the unholy skull `effect` (897 + 897b): reads the orb colour, generates the ramp into
/// `dir` (written once, same bytes reused) and binds it at t17 of the ramp records; marks the constant records.
/// Refuses (original colours stay) when the records do not match the documented scope.
pub fn recolour(effect: &mut Arc<ParticleEffect>, repo: &Path, dir: &Path) -> Result<Recolour> {
    recolour_with(effect, orb_colour(repo)?, dir)
}
/// [`recolour`] with the orb colour already read ([`orb_colour_at`]).
pub fn recolour_with(effect: &mut Arc<ParticleEffect>, orb: ([f32; 3], [u32; 3], String), dir: &Path) -> Result<Recolour> {
    let (c, bits, orb_ramp) = orb;
    let q16 = color_q16(c);
    let e = Arc::get_mut(effect).ok_or_else(|| bad("unholy skull effect shared before the recolour"))?;
    let ramp: Vec<bool> = e.textures.iter().map(|t| t.get(RAMP_SLOT).is_some_and(|p| file_name(p) == orb_ramp)).collect();
    // the ramp is used only at t17 (897 check), so replacing that slot changes nothing else
    need(e.textures.iter().all(|t| t.iter().enumerate().all(|(s, p)| s == RAMP_SLOT || file_name(p) != orb_ramp)), "the ramp is bound only at t17 of the unholy skull")?;
    let constant: Vec<bool> = ramp.iter().map(|r| !r).collect();
    let n = |v: &[bool]| v.iter().filter(|x| **x).count();
    need((n(&ramp), n(&constant)) == SCOPE, &format!("documented scope 24 ramp + 19 constant records (found {} + {})", n(&ramp), n(&constant)))?;
    let enabled = |v: &[bool]| e.records.iter().zip(v).filter(|(r, x)| **x && (0..r.available()).any(|f| r.enabled(f))).count();
    let enabled = (enabled(&ramp), enabled(&constant));
    let src = e.textures[ramp.iter().position(|x| *x).unwrap()][RAMP_SLOT].clone();
    let px = super::particle_gpu::decode_texture_pixels(&std::fs::read(&src).map_err(|err| bad(format!("missing input: {} ({err})", src.display())))?)?;
    let rgba = ramp_rule(&px.rgba, q16);
    let rgba_sha = d2r_assets::prepared::sha256_hex(&rgba);
    let out = write_png(dir, &rgba_sha, px.width, px.height, &rgba)?;
    for (t, r) in e.textures.iter_mut().zip(&ramp) {
        if *r {
            t[RAMP_SLOT] = out.clone();
        }
    }
    Ok(Recolour { colour_bits: bits, q16, ramp, constant, enabled, ramp_source: src, ramp_out: out, ramp_extent: [px.width, px.height], ramp_rgba_sha256: rgba_sha })
}
/// The generated ramp as an RGBA8 PNG `<dir>/unholy-ramp-<rgba sha 16>.png` (written atomically; an existing file
/// that decodes to the same texels is kept, so every start binds the same bytes = one shared GPU image).
fn write_png(dir: &Path, rgba_sha: &str, w: u32, h: u32, rgba: &[u8]) -> Result<PathBuf> {
    let path = dir.join(format!("unholy-ramp-{}.png", &rgba_sha[..16]));
    if let Ok(old) = std::fs::read(&path) {
        if super::particle_gpu::decode_texture_pixels(&old).is_ok_and(|p| p.width == w && p.height == h && p.rgba == rgba) {
            return Ok(path);
        }
    }
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().map_err(bad)?.write_image_data(rgba).map_err(bad)?;
    }
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".tmp-{}-{}.png", std::process::id(), &rgba_sha[..16]));
    std::fs::write(&tmp, &png)?;
    std::fs::rename(&tmp, &path).or_else(|e| if path.is_file() { std::fs::remove_file(&tmp).map(|_| ()) } else { Err(e) })?;
    Ok(path)
}

/// Serialises the tests that install the process-wide prepared entries (`d2r_assets::prepared::install`)
/// against the tests that load a catalogue twice and compare: a concurrent install would switch the orb
/// bundles to the prepared route between the two loads (test-order dependence).
#[cfg(test)]
pub(crate) static PREPARED_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
pub(crate) fn prepared_guard() -> std::sync::MutexGuard<'static, ()> {
    PREPARED_GUARD.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn apply(m: &M4, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|j| p[0] * m[j] + p[1] * m[4 + j] + p[2] * m[8 + j] + m[12 + j])
    }
    /// The recorded core streams: the core origin lands where the recorded core position lands under
    /// the effect world (any heading); at the release frame 29 the core sits at the capture head
    /// (z = 22*30/60 = 11); the world list maps each draw to its model.
    #[test]
    #[ignore = "reads the local 168 core streams; CPU only"]
    fn core_worlds() {
        let c = CoreFrames::load(&repo()).unwrap();
        assert!(c.streams.iter().all(|s| s.len() == 180));
        let first: Vec<usize> = c.streams.iter().map(|s| s.iter().position(|f| f.enabled).unwrap()).collect();
        eprintln!("1136 core streams: first enabled frames {first:?}, models {:?}", core_models());
        for (h, k) in [([0.0f32, 0.0, 1.0], 29usize), ([0.6, 0.0, -0.8], 29), ([1.0, 0.0, 0.0], 90)] {
            for (n, (key, _, _)) in SKULL_CORES.iter().enumerate() {
                let d = SkullDraw { id: 1, key, position: [50.0, 4.5, 60.0], heading: h, age_frames: k, age60: k as f32 };
                let f = c.streams[n][k];
                let Some(w) = c.world(&d) else {
                    assert!(!f.enabled);
                    continue;
                };
                let o = apply(&w, [0.0, 0.0, 0.0]);
                let expect = apply(&world(d.position, h, k), f.position);
                for j in 0..3 {
                    assert!((o[j] - expect[j]).abs() < 1e-3, "{key} {k}: {o:?} vs {expect:?}");
                }
                if k == 29 {
                    assert!((f.position[2] - 11.0).abs() < 1e-3, "{key}: core at the capture head {:?}", f.position);
                }
            }
        }
        let mut out = Vec::new();
        let models = core_models();
        let draws = [SkullDraw { id: 1, key: SKULL_CORES[1].0, position: [0.0; 3], heading: [0.0, 0.0, 1.0], age_frames: 40, age60: 40.5 }];
        c.worlds(&draws, &|m| models.iter().position(|x| *x == m), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, models.iter().position(|m| *m == SKULL_CORES[1].1).unwrap());
    }
    /// Recorded absolute host paths are rebased onto `--root`; relative paths join it; nothing outside.
    #[test]
    fn paths_stay_under_root() {
        let root = Path::new("D:/zip/game");
        let abs = r"D:\work\game\artifacts\oblivion-knight-effects149\bundles\fx-149f50000000\0";
        assert_eq!(under_root(root, abs).unwrap(), root.join("artifacts/oblivion-knight-effects149/bundles/fx-149f50000000/0"));
        assert_eq!(under_root(root, "artifacts/a/b.png").unwrap(), root.join("artifacts/a/b.png"));
        assert!(under_root(root, r"C:\Windows\x.png").is_err());
    }
    /// The capture head (owner at 22*(k+1)/60 on +Z) lands on the skull position for any heading and frame;
    /// capture +Z maps onto the heading and capture +Y stays up for a level heading.
    #[test]
    fn world_places_the_capture_owner_on_the_skull() {
        for (h, k) in [([0.0f32, 0.0, 1.0], 0usize), ([1.0, 0.0, 0.0], 29), ([-0.6, 0.0, 0.8], 179), ([0.0, -0.3, 0.9539392], 60)] {
            let p = [100.0, 4.5, -20.0];
            let w = world(p, h, k);
            let owner = [0.0, 0.0, 22.0 * (k as f32 + 1.0) / 60.0];
            let o = apply(&w, owner);
            for j in 0..3 {
                assert!((o[j] - p[j]).abs() < 1e-3, "{h:?} {k}: {o:?}");
            }
            let ahead = apply(&w, [owner[0], owner[1], owner[2] + 1.0]);
            for j in 0..3 {
                assert!((ahead[j] - p[j] - h[j]).abs() < 1e-3, "{h:?} {k}: forward {ahead:?}");
            }
            if h[1] == 0.0 {
                let up = apply(&w, [owner[0], owner[1] + 1.0, owner[2]]);
                assert!((up[1] - p[1] - 1.0).abs() < 1e-5);
            }
        }
    }
    /// The four 168 skull bundles load (painted meshes included), every record has 180 frames, every
    /// skull program has an orb, and each painted record received its original colours.
    #[test]
    #[ignore = "reads the local 149f5 skull bundles and original containers; CPU only"]
    fn skull_bundles_load() {
        for (orb, key, _) in SKULL_BUNDLES {
            assert_eq!(skull_for_orb(orb), Some(key));
            let e = load_effect(key, &repo()).unwrap();
            let painted = e.records.iter().filter(|r| r.files.contains_key("vertex-colors.d12")).count();
            assert!(e.records.iter().all(|r| r.available() == 180), "{key}");
            for (r, rec) in e.records.iter().enumerate() {
                if rec.files.contains_key("vertex-colors.d12") {
                    let v = &e.geometry[r].0;
                    assert!(v.chunks_exact(76).any(|x| x[60..76] != [0; 16]), "{key} record {r}: colours");
                }
            }
            let soft = e.records.iter().filter(|r| r.soft_distance().is_some()).count();
            eprintln!("1136 {}: {} records, {painted} painted, {soft} soft", key.rsplit('/').next().unwrap(), e.records.len());
        }
    }
    /// Skull shader pairs through the controlled preparation of the 887 draw path (CPU): every pair
    /// prepares or is reported withheld; the receipt is printed.
    /// The viewer's live-orb streamer (887 placed set + 904 orbs + skulls) attaches the native runtime:
    /// the skull programs (unported EventStream functions) are not bound there (run2 FATAL, 2026-11-19).
    #[test]
    #[ignore = "reads the local 887/904/149f5 bundles and the original containers; CPU only"]
    fn native_set_skips_skulls() {
        let keys: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).chain(super::super::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string())).chain(skull_keys().map(str::to_owned)).collect();
        let catalogue = Arc::new(Catalogue::load_with(&repo(), &keys, false).unwrap());
        assert!(skull_keys().all(|k| catalogue.effects.contains_key(k)));
        let mut s = ParticleStreamer::new(catalogue, BTreeMap::new()).unwrap();
        s.attach_native(super::super::native_particles::NativeConfig::new(&repo())).unwrap();
    }
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "reads the local 149f5 skull bundles; CPU only"]
    fn skull_pairs_prepare() {
        let keys = skull_keys().map(str::to_owned).collect();
        let catalogue = Catalogue::load_with(&repo(), &keys, false).unwrap();
        let (pairs, of_record, receipt) = super::super::particle_gpu::prepare_pairs(&catalogue, &repo()).unwrap();
        let withheld: Vec<&serde_json::Value> = receipt["pairs"].as_array().unwrap().iter().filter(|r| r["withheld"] == true).collect();
        let total: usize = catalogue.effects.values().map(|e| e.records.len()).sum();
        eprintln!("1136 skull pairs: {} prepared, {} records drawn of {total}, withheld {}", pairs.len(), of_record.len(), withheld.len());
        for w in &withheld {
            eprintln!("  withheld {} part {}: {}", w["effect"].as_str().unwrap().rsplit('/').next().unwrap(), w["part"], w["error"]);
        }
        assert_eq!(of_record.len() + withheld.len(), total);
        // grass structural precise rules (main 0cb7165d): every skull record prepares.
        assert!(withheld.is_empty(), "skull records withheld: {}", withheld.len());
    }
    /// The viewer's live-orb catalogue with the prep prepared cache installed (bundles outside
    /// `--root`, as at a real start): every pair source resolves (run3 FATAL "prefix not found" before
    /// the label fix) and the skull records prepare. Installs the process-wide prepared entries (under
    /// `prepared_guard`, so a catalogue comparison never sees the install mid-test).
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "installs the prepared cache (installed game or .local/extracted) and reads the 887/904/149f5 bundles; CPU only"]
    fn prepared_live_orbs_prepare() {
        let _guard = prepared_guard();
        // The two particle entries of the viewer's start list, from the user's prepared cache.
        let r = repo();
        let cache = d2r_assets::prepared::Cache::from_env().unwrap().expect("prepared cache on");
        let source = d2r_assets::prepared::ExtractedRoots(vec![r.join(super::super::experience_orbs::ORB_SOURCE), r.join(".local/extracted")]);
        let entries = vec![cache.ensure(&crate::prepared::Orbs, &source).unwrap(), cache.ensure(&crate::prepared::Particles { lit: false }, &source).unwrap()];
        let n = entries.len();
        d2r_assets::prepared::install(&entries).unwrap();
        let keys: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).chain(super::super::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string())).chain(skull_keys().map(str::to_owned)).collect();
        let catalogue = Catalogue::load_with(&repo(), &keys, false).unwrap();
        let outside = catalogue.effects.values().flat_map(|e| e.records.iter()).filter(|r| !r.container.starts_with(repo())).count();
        let (pairs, of_record, receipt) = super::super::particle_gpu::prepare_pairs(&catalogue, &repo()).unwrap();
        let rows = receipt["pairs"].as_array().unwrap();
        let skull_withheld = rows.iter().filter(|r| r["withheld"] == true && is_skull(r["effect"].as_str().unwrap_or(""))).count();
        eprintln!("1136 prepared live orbs: {n} prepared entries, {outside} records outside root, {} pairs, {} records drawn, skull withheld {skull_withheld}", pairs.len(), of_record.len());
        assert!(outside > 0, "the prepared cache was not in use");
        assert_eq!(skull_withheld, 0);
    }
    /// With `attach_skulls_live(recorded rows)` the skull select emits the same draws as
    /// the recorded path (same instance worlds, records and frames, tail hold included) and every live
    /// draw's frame equals the recorded frame byte for byte (sample and per-frame sidecars).
    #[test]
    #[ignore = "reads the local 149f5 skull bundles, sources and flight history; CPU only"]
    fn live_select_equals_recorded() {
        let keys: BTreeSet<String> = skull_keys().map(str::to_owned).collect();
        let catalogue = Arc::new(Catalogue::load_with(&repo(), &keys, false).unwrap());
        let mut rec = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
        let mut live = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
        live.attach_skulls_live(&repo(), true).unwrap();
        let view = mat(&translate([0.0, -4.5, -60.0]), &scale([0.01, 0.01, 0.01]));
        let projection = translate([0.0, 0.0, 0.5]);
        let mut compared = 0;
        for f in 0..200usize {
            // four flights (one per colour) started at different frames, steering on a curve
            let draws: Vec<SkullDraw> = skull_keys()
                .enumerate()
                .filter(|(i, _)| f >= i * 7)
                .map(|(i, key)| {
                    let age = f - i * 7;
                    let a = age as f32 * 0.02 + i as f32;
                    SkullDraw { id: i as u64, key, position: [i as f32 * 3.0, 4.5, age as f32 * 0.3], heading: [a.sin(), 0.0, a.cos()], age_frames: age, age60: age as f32 }
                })
                .collect();
            rec.skulls = draws.clone();
            live.skulls = draws;
            let (mut sa, mut sb) = (ParticleFrameStats::default(), ParticleFrameStats::default());
            let a = rec.select(f as f64 / 60.0, &view, &projection, &mut sa);
            let b = live.select(f as f64 / 60.0, &view, &projection, &mut sb);
            assert_eq!(a.len(), b.len(), "frame {f}: draw count");
            assert!(live.skulls_live.as_ref().unwrap().errors.is_empty());
            for (x, y) in a.iter().zip(&b) {
                assert_eq!((x.instance, x.record, x.frame), (y.instance, y.record, y.frame), "frame {f}");
                assert_eq!(rec.instances[&x.instance].world, live.instances[&y.instance].world, "frame {f}: world");
                let key = &rec.instances[&x.instance].key;
                let old = catalogue.effects[key].records[x.record].store.frame(x.frame).unwrap();
                let new = y.data.as_ref().expect("live frame");
                assert_eq!(&old.sample[..], &new.sample[..], "frame {f} {key} record {}", x.record);
                assert_eq!(old.side, new.side, "frame {f} {key} record {} sidecars", x.record);
                compared += 1;
            }
        }
        eprintln!("1129 live select: {compared} draws equal the recorded draws over 200 frames (4 flights, tail hold from age 180)");
        assert!(compared > 0);
    }
    /// The painted layout changes no existing pair: the viewer's live-orb catalogue (887 placed set +
    /// 904 orbs) prepares identically alone and with the skull programs added (same original shaders,
    /// byte-identical prepared modules, material state and receipt rows), no existing pair is painted,
    /// and every existing pair binds exactly the unchanged 887c input layout. Only the enumeration
    /// label `map-particles/pair<N>` (and its caller-contract digest) may be renumbered.
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "reads the local 887/904/149f5 bundles; CPU only"]
    fn orb_pairs_unchanged() {
        let _guard = prepared_guard();
        use super::super::particle_gpu::{pair_attributes, prepare_pairs, vertex_attributes_with_lighting};
        use sha2::Digest;
        let base: BTreeSet<String> = BUNDLES.iter().map(|(k, _)| k.to_string()).chain(super::super::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string())).collect();
        let with: BTreeSet<String> = base.iter().cloned().chain(skull_keys().map(str::to_owned)).collect();
        let (a, a_of, a_receipt) = prepare_pairs(&Catalogue::load_with(&repo(), &base, false).unwrap(), &repo()).unwrap();
        let (b, b_of, b_receipt) = prepare_pairs(&Catalogue::load_with(&repo(), &with, false).unwrap(), &repo()).unwrap();
        let id = |p: &super::super::particle_gpu::ShaderPair| (p.vs.bytes().to_vec(), p.ps.bytes().to_vec(), p.pass);
        fn masked(v: serde_json::Value) -> serde_json::Value {
            match v {
                serde_json::Value::Object(m) => m.into_iter().filter(|(k, _)| k != "profile" && k != "caller_contract_sha256").map(|(k, v)| (k, masked(v))).collect::<serde_json::Map<_, _>>().into(),
                serde_json::Value::Array(a) => a.into_iter().map(masked).collect::<Vec<_>>().into(),
                v => v,
            }
        }
        let mut digest = sha2::Sha256::new();
        let mut relabelled = 0;
        for p in &a {
            assert!(!p.painted);
            assert_eq!(pair_attributes(p), vertex_attributes_with_lighting(p.billboard, p.lit));
            let q = b.iter().find(|q| id(q) == id(p)).expect("existing pair present with the skulls loaded");
            let what = format!("pair vs {} ps {}", &p.vs.identity().dxbc_sha256[..19], &p.ps.identity().dxbc_sha256[..19]);
            assert_eq!((q.painted, q.billboard, q.lit), (false, p.billboard, p.lit), "{what}");
            // The only order-dependent part is the pair label `map-particles/pair<N>` (enumeration
            // order of the catalogue) and the caller-contract digest of that label; everything else is equal.
            let (x, y) = (masked(serde_json::to_value(&*p.prepared).unwrap()), masked(serde_json::to_value(&*q.prepared).unwrap()));
            assert!(x == y, "{what}: prepared modules differ beyond the pair label");
            if q.prepared != p.prepared {
                relabelled += 1;
            }
            assert_eq!(pair_attributes(q), pair_attributes(p));
            digest.update(serde_json::to_vec(&x).unwrap());
            digest.update(format!("{:?}{}{}{:?}", p.pass, p.billboard, p.lit, pair_attributes(p)));
        }
        for ((k, r), i) in &a_of {
            assert!(base.contains(k));
            assert_eq!(id(&b[b_of[&(k.clone(), *r)]]), id(&a[*i]), "{k} record {r}");
        }
        let rows = |v: &serde_json::Value| -> Vec<serde_json::Value> { v["pairs"].as_array().unwrap().iter().filter(|r| base.contains(r["effect"].as_str().unwrap_or(""))).cloned().collect() };
        assert_eq!(masked(rows(&a_receipt).into()), masked(rows(&b_receipt).into()));
        eprintln!("1136 existing pairs unchanged: {} pairs, {} records, {relabelled} pair labels renumbered; masked prepared+layout sha256 {:x}", a.len(), a_of.len(), digest.finalize());
    }

    // ------------------------------------------------------------------ orb ----
    fn check_constant(src: [f32; 4], q: [u32; 3], expected: [u32; 4]) {
        assert_eq!(constant_rule(src, q).map(f32::to_bits), expected, "{src:?} {q:?}");
        // Pin the stream layout independently and compare every byte, including alpha.
        let mut sample: [u8; SAMPLE] = std::array::from_fn(|i| (i as u8).wrapping_add(1));
        sample[112..128].copy_from_slice(src.map(f32::to_le_bytes).as_flattened());
        let mut want = sample;
        want[112..124].copy_from_slice(&expected.map(u32::to_le_bytes).as_flattened()[..12]);
        constant_sample(&mut sample, q);
        assert_eq!(sample, want, "{src:?} {q:?}");
    }

    #[test]
    fn recolour_rules() {
        let half = 0.5f32 / 65536.0;
        for (tint, q) in [
            ([1.0 / 3.0, -0.5, 1.25], [21845, 0, 65536]),
            ([0.5, 0.25, 0.75], [32768, 16384, 49152]),
            ([half.next_down(), half, 3.0 * half], [0, 1, 2]),
        ] {
            assert_eq!(color_q16(tint), q);
            // Each channel visits every byte. Round the exact binary fractions
            // to nearest with positive halfway cases rounded up.
            let mut input = Vec::new();
            let mut want = Vec::new();
            for v in 0..=u8::MAX {
                let rgb = [v, !v, v.rotate_left(1)];
                input.extend(rgb);
                input.push(v ^ 0x55);
                for (value, gain) in rgb.into_iter().zip(q) {
                    want.push((f64::from(value) * f64::from(gain) / 65536.0).round() as u8);
                }
                want.push(v ^ 0x55);
            }
            assert_eq!(ramp_rule(&input, q), want);

            // The peak is fixed before permuting RGB. Multiplication by a
            // binary32 Q16 fraction gives one rounding at the final product.
            for peak in [0.0f32, 0.1, 0.875, 1.0, 2.75, 3.1] {
                let alpha = 1.0 - peak / 4.0;
                let [r, g, b] = q.map(|gain| peak * (gain as f32 / 65536.0));
                let mut rgb = [peak, peak * 0.75, peak * 0.875];
                for _ in 0..3 {
                    check_constant([rgb[0], rgb[1], rgb[2], alpha], q, [r, g, b, alpha].map(f32::to_bits));
                    rgb.rotate_left(1);
                }
                check_constant([peak, peak, 0.0, -0.0], q, [r, g, b, -0.0].map(f32::to_bits));
            }
        }
        assert!(recolour_enabled() || std::env::var(RECOLOUR_ENV).is_ok());
    }

    // Only the explicit diagnostics read reference data. Float fields are raw
    // binary32 words so JSON decimal conversion cannot change a low bit.
    struct Reference {
        orb: [u32; 3],
        q: [u32; 3],
        texels: ([u8; 20], [u8; 20]),
        alpha_probe: ([u8; 4], u8),
        ramp: ([u32; 2], String, String),
        ramp_parts: Vec<u32>,
        constant_parts: Vec<u32>,
        frame: usize,
        recorded_enabled: usize,
        constants: [(u32, [u32; 4], [u32; 4]); 13],
    }

    fn reference() -> Reference {
        let path = std::env::var_os("D2R_RECOLOUR_REFERENCE").expect("recolour reference path");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(d2r_assets::prepared::sha256_hex(&bytes), std::env::var("D2R_RECOLOUR_SHA256").unwrap());
        let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        Reference {
            orb: serde_json::from_value(data["orb"].take()).unwrap(),
            q: serde_json::from_value(data["q"].take()).unwrap(),
            texels: serde_json::from_value(data["texels"].take()).unwrap(),
            alpha_probe: serde_json::from_value(data["alpha_probe"].take()).unwrap(),
            ramp: serde_json::from_value(data["ramp"].take()).unwrap(),
            ramp_parts: serde_json::from_value(data["ramp_parts"].take()).unwrap(),
            constant_parts: serde_json::from_value(data["constant_parts"].take()).unwrap(),
            frame: serde_json::from_value(data["frame"].take()).unwrap(),
            recorded_enabled: serde_json::from_value(data["recorded_enabled"].take()).unwrap(),
            constants: serde_json::from_value(data["constants"].take()).unwrap(),
        }
    }

    #[test]
    #[ignore = "requires D2R_RECOLOUR_REFERENCE and D2R_RECOLOUR_SHA256"]
    fn recolour_reference() {
        let reference = reference();
        let q = reference.q;
        assert_eq!(color_q16(reference.orb.map(f32::from_bits)), q);
        assert_eq!(ramp_rule(&reference.texels.0, q), reference.texels.1);
        assert_eq!(ramp_rule(&reference.alpha_probe.0, q)[3], reference.alpha_probe.1);
        for (_, src, expected) in reference.constants {
            check_constant(src.map(f32::from_bits), q, expected);
        }
    }

    // The prepared route re-simulates the effect. Only the recorded route
    // requires an exact enabled ramp count at the comparison frame.
    fn check_route(label: &str, skull: (PathBuf, PathBuf), orb: (PathBuf, PathBuf), recorded: bool) {
        let reference = reference();
        let (extent, ramp_in, ramp_out) = &reference.ramp;
        let repo = repo();
        let mut e = load_bundle(UNHOLY_SKULL, &skull.0, &skull.1, &repo).unwrap();
        let before: Vec<Vec<PathBuf>> = e.textures.clone();
        let colour = orb_colour_at(&orb.0, &orb.1).unwrap();
        assert_eq!(colour.1, reference.orb, "{label}: orb part 1 frame 114 stream colour");
        let src = before[e.textures.iter().position(|t| file_name(&t[RAMP_SLOT]) == colour.2).unwrap()][RAMP_SLOT].clone();
        let px = super::super::particle_gpu::decode_texture_pixels(&std::fs::read(&src).unwrap()).unwrap();
        assert_eq!(d2r_assets::prepared::sha256_hex(&px.rgba), ramp_in.as_str(), "{label}: installed ramp texels");
        let dir = std::env::temp_dir().join(format!("orb-test-{}-{label}", std::process::id()));
        let r = recolour_with(&mut e, colour.clone(), &dir).unwrap();
        eprintln!("{label}: {}", r.line());
        assert_eq!((r.q16, r.ramp_extent, r.ramp_rgba_sha256.as_str()), (reference.q, *extent, ramp_out.as_str()), "{label}");
        let written = super::super::particle_gpu::decode_texture_pixels(&std::fs::read(&r.ramp_out).unwrap()).unwrap();
        assert_eq!(d2r_assets::prepared::sha256_hex(&written.rgba), ramp_out.as_str(), "{label}: decoded PNG texels");
        // scope: t17 replaced on exactly the ramp records, nothing else changed
        for (i, (a, b)) in before.iter().zip(&e.textures).enumerate() {
            for s in 0..10 {
                assert_eq!(a[s] != b[s], s == RAMP_SLOT && r.ramp[i], "{label} record {i} slot {s}");
            }
        }
        let parts = |v: &[bool]| e.records.iter().zip(v).filter(|(_, x)| **x).map(|(r, _)| r.part).collect::<Vec<_>>();
        assert_eq!(parts(&r.ramp), reference.ramp_parts, "{label}: ramp records");
        assert_eq!(parts(&r.constant), reference.constant_parts, "{label}: constant records");
        let frame = reference.frame;
        let enabled = |v: &[bool]| e.records.iter().zip(v).filter(|(x, m)| **m && x.enabled(frame)).count();
        eprintln!("{label}: frame {frame}: ramp {}, constant {}", enabled(&r.ramp), enabled(&r.constant));
        assert_eq!(enabled(&r.constant), reference.constants.len(), "{label}: enabled constants");
        if recorded {
            assert_eq!(enabled(&r.ramp), reference.recorded_enabled, "{label}: enabled ramp records");
        }
        let bits = |sample: &[u8]| -> [u32; 4] {
            std::array::from_fn(|k| u32::from_le_bytes(sample[112 + 4 * k..116 + 4 * k].try_into().unwrap()))
        };
        for (part, src, expect) in reference.constants {
            let rec = e.records.iter().find(|x| x.part == part).unwrap();
            let mut fr = rec.store.frame(frame).unwrap();
            assert_eq!(bits(&fr.sample[..]), src, "{label} part {part}: frame {frame} source constant");
            constant_sample(&mut fr.sample, r.q16);
            assert_eq!(bits(&fr.sample[..]), expect, "{label} part {part}: generated");
        }
        // every frame of the 19 records: the 897b white/grey guard (max - min <= 0.25 max), reported
        let (mut frames, mut grey) = (0usize, 0usize);
        for (rec, _) in e.records.iter().zip(&r.constant).filter(|(_, x)| **x) {
            for f in 0..rec.available() {
                let fr = rec.store.frame(f).unwrap();
                let c: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(fr.sample[COLOUR_AT + 4 * k..COLOUR_AT + 4 * k + 4].try_into().unwrap()));
                if rec.enabled(f) {
                    frames += 1;
                    let (m, n) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
                    grey += (m - n <= 0.25 * m) as usize;
                }
            }
        }
        eprintln!("{label}: 897b guard holds on {grey} of {frames} enabled frames of the 19 constant records");
        assert_eq!(grey, frames, "{label}: every recoloured frame is a white/grey constant (897b guard)");
        // a second generation reuses the same file bytes (one shared texture)
        let bytes = std::fs::read(&r.ramp_out).unwrap();
        let mut e2 = load_bundle(UNHOLY_SKULL, &skull.0, &skull.1, &repo).unwrap();
        let r2 = recolour_with(&mut e2, colour, &dir).unwrap();
        assert_eq!((r2.ramp_out.clone(), std::fs::read(&r2.ramp_out).unwrap()), (r.ramp_out.clone(), bytes));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// orb CPU on the recorded route (skull and orb bundles).
    #[test]
    #[ignore = "requires local bundles, D2R_RECOLOUR_REFERENCE and D2R_RECOLOUR_SHA256"]
    fn recolour_recorded() {
        let repo = repo();
        let skull = repo.join(SKULL_BUNDLES[3].2);
        let orb = repo.join(super::super::experience_orbs::ORB_BUNDLES[3].1);
        check_route("recorded", (skull, repo.clone()), (orb, repo), true);
    }

    /// orb CPU on the prepared (portable) route: the prep-skulls and prep-orbs entries of the
    /// prepared folder (`D2R_PREPARED_DIR`, else the default), as converted from the installed game.
    #[test]
    #[ignore = "requires prepared entries, D2R_RECOLOUR_REFERENCE and D2R_RECOLOUR_SHA256"]
    fn recolour_prepared() {
        let dir = std::env::var_os(d2r_assets::prepared::ENV_DIR).map(PathBuf::from).unwrap_or_else(d2r_assets::prepared::default_dir);
        let entry = |kind: &str, bundle: &str| -> (PathBuf, PathBuf) {
            for k in std::fs::read_dir(&dir).unwrap().flatten().filter(|k| k.file_name().to_string_lossy().starts_with(&format!("{kind}@"))) {
                for e in std::fs::read_dir(k.path()).unwrap().flatten() {
                    let b = e.path().join("bundles").join(bundle);
                    if e.path().join("ENTRY.json").is_file() && b.join("effect.d12").is_file() {
                        return (b, e.path());
                    }
                }
            }
            panic!("no prepared {kind} entry with {bundle} under {}", dir.display());
        };
        let skull = entry(crate::prepared::SKULLS, "fx-149f50000003");
        let orb = entry(crate::prepared::ORBS, "fx-904unh");
        eprintln!("prepared route: {} / {}", skull.1.display(), orb.1.display());
        check_route("prepared", skull, orb, false);
    }
}
