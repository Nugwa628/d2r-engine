//! First-start preparation list of the viewer (`d2r_assets::prepared`). Every entry is converted
//! in-process from the installed game files once and cached (%LOCALAPPDATA%\D2RVS\cache\prepared); see
//! the wiki page "First-start asset preparation".
//!
//! Entries owned here:
//! * `prep-orbs`: the four exp-orb particle bundles.
//! * `prep-particles`: the placed map effects fog20/mist30/FogBase
//!   and the forest altar.
//! * `prep-particles-lit`: the FastLit variants of fog20/mist30/FogBase.
//! * `prep-runtime-grass` prepares the grass runtime template, including
//!   `runtime-grass.d12` and `source-wind.d12`. See [`grass`].
//!
//! Other lanes' entries assembled here: `bank-base` (d2r_map::bank_template), `terrain-base`
//! (d2r_map::terrain_packet), `grass-wgsl` and `resolve-wgsl` (grass_translate, feature
//! `iridia-adapter`).
//!
//! Consumers ask [`bundle`] for a prepared bundle and fall back to their labelled legacy package path.
pub use d2r_render_scene::prepared::*;
#[cfg(feature = "map-particles")]
pub mod packaging;
#[cfg(feature = "map-particles")]
pub mod skull;
pub mod shaders;

#[cfg(all(test, feature = "map-particles"))]
pub(crate) mod effect_fixture;
#[cfg(all(test, feature = "map-particles"))]
mod pack_tests;
#[cfg(all(test, feature = "map-particles"))]
mod ribbon_tests;
#[cfg(all(test, feature = "map-viewer"))]
mod probe_host_flight_tests;
#[cfg(all(test, feature = "map-viewer"))]
mod wristcap_tests;

use d2r_assets::prepared::Preparer;
#[cfg(feature = "map-particles")]
use d2r_assets::prepared::{Inputs, Outputs};
use std::path::PathBuf;

/// Kind of the exp-orb bundle entry.
pub const ORBS: &str = "prep-orbs";
/// Kind of the placed map effect bundles (soft fog set + altar).
pub const PARTICLES: &str = "prep-particles";
/// Kind of the lit fog set.
pub const PARTICLES_LIT: &str = "prep-particles-lit";
/// Kind of the Diablo skill effects (diablo Flame Circle `fx-1121flame`).
pub const DIABLO: &str = "prep-diablo";
/// Kind of the orbfly skull bundles and core streams.
pub const SKULLS: &str = "prep-skulls";

static SKIP_ES_SKULLS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mark this process as connected `d2r-client` (which never uses Evil Survivors orb-attraction
/// `prep-skulls`), so `preparers()` omits `Skulls` (~25.6 MiB / 1,431 files / ~2.5 s cold bake)
/// unless `D2R_SKIP_ES_SKULLS=0`. Evil Survivors viewer never sets this flag and keeps `Skulls` intact.
pub fn set_skip_es_skulls(skip: bool) {
    SKIP_ES_SKULLS.store(skip, std::sync::atomic::Ordering::Relaxed);
}

/// Whether `preparers()` skips `Skulls` (`D2R_SKIP_ES_SKULLS=0` forces keeping it).
pub fn skip_es_skulls() -> bool {
    SKIP_ES_SKULLS.load(std::sync::atomic::Ordering::Relaxed)
        && std::env::var("D2R_SKIP_ES_SKULLS").map_or(true, |v| v.trim() != "0")
}

/// The preparers of the viewer, in dependency-free order.
pub fn preparers() -> Vec<Box<dyn Preparer>> {
    #[allow(unused_mut)]
    let mut v: Vec<Box<dyn Preparer>> = Vec::new();
    #[cfg(feature = "map-particles")]
    {
        if !packaging::direct::core_direct_pvm_on() {
            v.push(Box::new(Orbs));
            v.push(Box::new(Particles { lit: false }));
            v.push(Box::new(Particles { lit: true }));
            v.push(Box::new(Diablo));
        }
        if !skip_es_skulls() {
            v.push(Box::new(skull::Skulls));
        }
    }
    if !(d2r_map::generation::window_packets::grass::grass_direct_on()
        && d2r_assets::gamefiles::active().is_some())
    {
        v.push(Box::new(grass::RuntimeGrass));
    }
    // Other lanes' entries: bank_template base constants, terrain_packet base packet, grass WGSL translations.
    v.extend(d2r_map::bank_template::preparers());
    v.extend(d2r_map::terrain_packet::preparers());
    #[cfg(feature = "iridia-adapter")]
    v.extend(crate::grass_translate::preparers());
    // Iridia lift of the terrain-cache CS (TerrainCacheGpu loads it, else lifts as before).
    #[cfg(feature = "map-display")]
    v.push(Box::new(crate::lift::TerrainCsLift));
    v
}

/// Viewer start (after GameFiles init, before any consumer loads): every entry of [`preparers`] is
/// converted once into the cache (`D2R_PREPARED_DIR`, else %LOCALAPPDATA%\D2RVS\cache\prepared) and
/// installed for [`bundle`] / [`grass::runtime_grass_dir`]. `D2R_PREPARED=0` turns it off (consumers then
/// use their labelled legacy paths). Source: the installed game when GameFiles is active, else the repo's
/// extraction roots (orb source root, `.local/extracted`). Returns the number of installed entries.
pub fn start(repo: &std::path::Path) -> d2r_assets::Result<usize> {
    start_with(repo, None)
}

/// Realm and connected hosts share one immutable installation for the process's mounted source.
#[cfg(feature = "map-viewer")]
pub fn start_host(root: &std::path::Path) -> Result<usize, String> {
    use std::{path::PathBuf, sync::Mutex};
    static INSTALLED: Mutex<Option<(PathBuf, usize)>> = Mutex::new(None);
    let key = root.canonicalize().map_err(|e| format!("prepared source {}: {e}", root.display()))?;
    let mut installed = INSTALLED.lock().map_err(|_| "prepared installation panicked")?;
    if let Some((existing, count)) = installed.as_ref() {
        return if existing == &key { Ok(*count) } else { Err("prepared source root changed in this process".into()) };
    }
    let count = start(root).map_err(|e| e.0)?;
    *installed = Some((key, count));
    Ok(count)
}

/// [`start`] that also hands every progress line to `sink` (the viewer's window title).
pub fn start_with(repo: &std::path::Path, sink: Option<std::rc::Rc<dyn Fn(&str)>>) -> d2r_assets::Result<usize> {
    use d2r_assets::prepared;
    prepared::set_thread_progress(sink);
    let r = start_inner(repo);
    prepared::set_thread_progress(None);
    r
}
fn start_inner(repo: &std::path::Path) -> d2r_assets::Result<usize> {
    use d2r_assets::prepared;
    let Some(cache) = prepared::Cache::from_env()? else {
        eprintln!("prepared: off (D2R_PREPARED=0); legacy package paths in use");
        return Ok(0);
    };
    // A failed entry is printed (entry, reason, source, folder) and not installed: its consumers use
    // their labelled legacy path instead of ending the process.
    let (entries, _failed) = ensure_each_in(repo, &cache);
    prepared::install(&entries)?;
    grass::register(repo); // Per-biome grass material, converted on first use
    Ok(entries.len())
}
/// Every entry of [`preparers`] ensured in `cache` (not installed); fails on the first failure.
#[cfg(test)]
fn ensure_in(repo: &std::path::Path, cache: &d2r_assets::prepared::Cache) -> d2r_assets::Result<Vec<d2r_assets::prepared::Entry>> {
    let (entries, failed) = ensure_each_in(repo, cache);
    match failed.into_iter().next() {
        Some(e) => Err(e),
        None => Ok(entries),
    }
}
/// Every entry of [`preparers`] ensured in `cache`, continuing past failures (each printed).
fn ensure_each_in(repo: &std::path::Path, cache: &d2r_assets::prepared::Cache) -> (Vec<d2r_assets::prepared::Entry>, Vec<d2r_assets::Error>) {
    use d2r_assets::prepared;
    #[allow(unused_mut)]
    let mut legacy = vec![repo.join(".local/extracted")];
    #[cfg(feature = "map-particles")]
    legacy.insert(0, repo.join(crate::map_particles::experience_orbs::ORB_SOURCE));
    let source = prepared::source_or(legacy);
    let list = preparers();
    let refs: Vec<&dyn Preparer> = list.iter().map(|p| p.as_ref()).collect();
    cache.ensure_each(&refs, source.as_ref())
}

/// Prepared bundle `fx-<key>` of an installed entry: (bundle folder, root for its relative paths).
/// `None` when preparation is off or the entry is not installed (callers use the legacy package path).
pub fn bundle(kind: &str, bundle_dir_name: &str) -> Option<(PathBuf, PathBuf)> {
    entry_bundle(d2r_assets::prepared::get(kind)?, bundle_dir_name)
}

pub(crate) fn entry_bundle(e: &d2r_assets::prepared::Entry, bundle_dir_name: &str) -> Option<(PathBuf, PathBuf)> {
    if matches!(bundle_dir_name, "" | "." | "..") || bundle_dir_name.contains(['/', '\\', ':']) {
        return None;
    }
    let b = e.dir.join("bundles").join(bundle_dir_name);
    let present = if e.is_bundled() {
        e.files.contains_key(&format!("bundles/{bundle_dir_name}/effect.d12"))
    } else {
        b.join("effect.d12").is_file()
    };
    present.then(|| (b, e.dir.clone()))
}

/// Exp-orb bundles (package + soft chain): probe capture settings.
#[cfg(feature = "map-particles")]
pub struct Orbs;
#[cfg(feature = "map-particles")]
impl Orbs {
    pub fn specs() -> Vec<packaging::EffectSpec> {
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        crate::map_particles::experience_orbs::ORB_BUNDLES
            .iter()
            .map(|(source, dir)| packaging::EffectSpec {
                key: dir.rsplit("fx-").next().unwrap().to_owned(),
                source: source.to_string(),
                frames: 600,
                // probe capture: reference seed, probe slot rule, reference stubs, program default CVI.
                sim: InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false,
            })
            .collect()
    }
}
#[cfg(feature = "map-particles")]
impl Preparer for Orbs {
    fn kind(&self) -> String {
        ORBS.into()
    }
    fn params(&self) -> Vec<u8> {
        crate::prepared::packaging::pack_rev_tag().into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn version(&self) -> u32 {
        1
    }
    fn label(&self) -> String {
        "exp-orb effects".into()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let s = packaging::Session::new(input, "mage")?;
        for spec in Self::specs() {
            packaging::pack(&s, &spec, out)?;
        }
        s.write_textures(out)
    }
}

/// Resolve a legacy particle bundle path using [`particle_bundle_kind`] and the final folder name
/// (`fx-904col`, `fx-887...` or `fx-1121flame`). Return the prepared bundle as a pair
/// of the bundle folder and the root for its relative paths.
pub fn particle_bundle(legacy: &str) -> Option<(PathBuf, PathBuf)> {
    let name = legacy.trim_end_matches('/').rsplit('/').next()?;
    bundle(particle_bundle_kind(legacy)?, name)
}
/// Prepared kind that replaces the legacy particle package of `legacy`.
pub fn particle_bundle_kind(legacy: &str) -> Option<&'static str> {
    Some(if legacy.contains("S/orbvm904/") {
        ORBS
    } else if legacy.contains("S/particles887/package-lit/") {
        PARTICLES_LIT
    } else if legacy.contains("S/particles887/package-soft/") || legacy.contains("S/particles887/package-altar/") {
        PARTICLES
    } else if legacy.contains("S/diablo1121/package-soft/") {
        DIABLO
    } else {
        return None;
    })
}

/// Diablo skill effects: the Flame Circle ring missile from the
/// probe capture with the 887 flag set and the host missile clock D2R_MISSILE_FRAMES=50 / D2R_MISSILE_HZ=25,
/// through package (package) and soft (soft).
/// The trail mesh `fx_mesh_DiabloFireSkill3` packs its original vertex
/// paint (`painted_meshes`: DiffuseColor0 -> vertex-colors.d12 + the VERTEX_ALPHA=1 VS, finalize_birth port) and
/// the layer 11 BillboardingMode 4 sparks are packed as capsule capsules (`axial_quads`, no capsule withhold;
/// default UVs, UV0 = HYPOTHESIS). Version 1 withheld the capsules and dropped the vertex paint.
#[cfg(feature = "map-particles")]
pub struct Diablo;
#[cfg(feature = "map-particles")]
impl Diablo {
    pub fn specs() -> Vec<packaging::EffectSpec> {
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        crate::map_particles::diablo::DIABLO_BUNDLES
            .iter()
            .map(|(source, dir)| packaging::EffectSpec {
                key: dir.rsplit("fx-").next().unwrap().to_owned(),
                source: source.to_string(),
                frames: 600,
                // capture: reference seed, probe slot rule, reference stubs, program default CVI, missile clock 50 / 25 Hz.
                sim: InstanceConfig {
                    seed: SeedPolicy::Reference,
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    allow_reference_stubs: true,
                    missile_frames: Some((50.0, 25.0)),
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false, // Capsule draws them
            })
            .collect()
    }
    /// Original vertex paint and capsule capsules (see the type doc).
    pub fn options() -> packaging::PackOptions {
        packaging::PackOptions { painted_meshes: true, axial_quads: true, soft_all_records: true, ..Default::default() }
    }
}
#[cfg(feature = "map-particles")]
impl Preparer for Diablo {
    fn kind(&self) -> String {
        DIABLO.into()
    }
    fn params(&self) -> Vec<u8> {
        crate::prepared::packaging::pack_rev_tag().into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn version(&self) -> u32 {
        3 // The original soft mesh pixel shaders bind scene depth as well as the soft quads.
    }
    fn label(&self) -> String {
        "Diablo skill effects".into()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let s = packaging::Session::new(input, "mage")?;
        for spec in Self::specs() {
            packaging::pack_with(&s, &spec, &Self::options(), out)?;
        }
        s.write_textures(out)
    }
}

/// Placed map effects: fog20/mist30/FogBase from the probe867 captures (reference
/// seed, slot added) through package + sidecar + soft (lighting_enabled/litside_c for `lit`); the
/// forest altar from the probe_b capture (root word 0, owner rotation, state 0) through package only.
#[cfg(feature = "map-particles")]
pub struct Particles {
    pub lit: bool,
}
#[cfg(feature = "map-particles")]
impl Particles {
    pub fn specs(&self) -> Vec<packaging::EffectSpec> {
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let mut v = Vec::new();
        for (source, dir) in crate::map_particles::BUNDLES {
            let altar = source.contains("forest_altar");
            if self.lit && altar {
                continue;
            }
            v.push(packaging::EffectSpec {
                key: dir.rsplit("fx-").next().unwrap().to_owned(),
                source: source.to_string(),
                frames: 600,
                sim: InstanceConfig {
                    seed: if altar { SeedPolicy::Native { root_word: 0 } } else { SeedPolicy::Reference },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    owner_q: altar.then_some([0.0, 0.3826834, 0.0, 0.9238795]),
                    object_state: altar.then_some(0),
                    ..Default::default()
                },
                soft_ps: !altar,
                atlas_screen_aligned: !altar,
                lit: self.lit,
                withhold_capsule_quads: false,
            });
        }
        v
    }
}
#[cfg(feature = "map-particles")]
impl Preparer for Particles {
    fn kind(&self) -> String {
        if self.lit { PARTICLES_LIT } else { PARTICLES }.into()
    }
    fn params(&self) -> Vec<u8> {
        crate::prepared::packaging::pack_rev_tag().into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn version(&self) -> u32 {
        // 1 kept: shape_frame leaves these packed bytes unchanged (identical entry digests under both frames,
        // shape_frame_map_effects_and_exp_orb_controls), so the v0.0.126 entries stay valid.
        1
    }
    fn label(&self) -> String {
        if self.lit { "map effects (lit)" } else { "map effects" }.into()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let s = packaging::Session::new(input, "mage")?;
        for spec in self.specs() {
            packaging::pack(&s, &spec, out)?;
        }
        s.write_textures(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// shape_frame: the map effects (pond flies, floor haze, forest altar; unlit and lit) pack the same bytes under
    /// both frames, so they keep their v0.0.126 identity; the exp orbs (no Shape sampler) are the second control.
    #[test]
    #[cfg(feature = "map-particles")]
    #[ignore = "installed game files (D2R_GAME_FILES): prepares the package under both Shape frames in a scratch cache; run alone with --test-threads=1"]
    fn shape_frame_map_effects_and_exp_orb_controls() {
        let source = shape_frame::installed();
        shape_frame::control(&Particles { lit: false }, &*source, &shape_frame::scratch("particles")).unwrap();
        shape_frame::control(&Particles { lit: true }, &*source, &shape_frame::scratch("particles-lit")).unwrap();
        shape_frame::control(&Orbs, &*source, &shape_frame::scratch("orbs")).unwrap();
    }
    pub(crate) fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    #[test]
    fn sha1_vectors() {
        #[cfg(feature = "map-particles")]
        {
            assert_eq!(packaging::sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
            assert_eq!(packaging::sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        }
    }

    /// B12 start-up profile, CPU side of `MapParticlesGpu::prepare_at`: the viewer's generated-mode
    /// particle catalogue (map effects, live orbs, skulls, Diablo cast; camp's extension lives in the
    /// viewer binary and is not included) and the in-process translation of every original shader pair.
    /// Prints the catalogue load, the pair count and the translation time (sum, slowest).
    #[test]
    #[cfg(feature = "map-particles")]
    #[ignore = "translates every particle shader pair; CPU only"]
    fn particle_pairs_cpu() {
        use crate::map_particles as mp;
        let r = repo();
        if let Some(g) = d2r_assets::gamefiles::init_from_env().unwrap() {
            eprintln!("source: installed game (mirror {})", g.mirror().display());
        }
        let mut keys: std::collections::BTreeSet<String> = mp::BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        keys.extend(mp::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string()));
        keys.extend(mp::skull::skull_keys().map(str::to_owned));
        for (k, dir) in mp::diablo::DIABLO_BUNDLES {
            if mp::diablo::bundle_available(&r, dir) {
                keys.insert(k.to_string());
            }
        }
        for lit in [false, true] {
            let t = std::time::Instant::now();
            let cat = mp::Catalogue::load_with(&r, &keys, lit).unwrap();
            let load = t.elapsed().as_secs_f64();
            let records: usize = cat.effects.values().map(|e| e.records.len()).sum();
            let t = std::time::Instant::now();
            let (pairs, _, receipt) = mp::particle_gpu::prepare_pairs(&cat, &r).unwrap();
            let all = t.elapsed().as_secs_f64();
            let ms: Vec<f64> = receipt["pairs"].as_array().unwrap().iter().filter_map(|p| p["preparation_ms"].as_f64()).collect();
            let slowest = ms.iter().cloned().fold(0., f64::max);
            eprintln!(
                "lit {lit}: catalogue {} effects {records} records in {load:.2} s; {} pairs prepared in {all:.2} s (translation sum {:.2} s, slowest {:.0} ms)",
                cat.effects.len(),
                pairs.len(),
                ms.iter().sum::<f64>() / 1e3,
                slowest
            );
        }
    }

    /// Compares a prepared entry tree to a Python-built package tree: every consumed file byte for
    /// byte, path strings by entry-relative suffix, PNGs by decoded pixels.
    pub(crate) fn compare_tree(entry: &Path, package: &Path, keys: &[&str]) -> Vec<String> {
        let mut diffs = Vec::new();
        let rd = |p: &Path| std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let strings = |b: &[u8], mut at: usize, n: usize| -> (Vec<String>, usize) {
            let mut v = Vec::new();
            for _ in 0..n {
                let k = u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
                v.push(String::from_utf8(b[at + 4..at + 4 + k].to_vec()).unwrap().replace('\\', "/"));
                at += 4 + k;
            }
            (v, at)
        };
        let mut pngs = std::collections::BTreeSet::new();
        for key in keys {
            let (eb, pb) = (entry.join("bundles").join(format!("fx-{key}")), package.join("bundles").join(format!("fx-{key}")));
            let mut names: Vec<String> = Vec::new();
            fn walk(d: &Path, base: &Path, out: &mut Vec<String>) {
                for e in std::fs::read_dir(d).unwrap() {
                    let p = e.unwrap().path();
                    if p.is_dir() { walk(&p, base, out) } else { out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/")) }
                }
            }
            walk(&pb, &pb, &mut names);
            // Part folders the package's effect.json does not reference (package withheld records whose
            // folders the builder had already written) are not part of the effect.
            let used: std::collections::BTreeSet<String> = serde_json::from_slice::<serde_json::Value>(&rd(&pb.join("effect.json"))).unwrap()["records"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["part"].to_string())
                .collect();
            names.retain(|n| n.split('/').next().is_none_or(|top| !n.contains('/') || top.parse::<u32>().is_err() || used.contains(top)));
            let mut mine = Vec::new();
            walk(&eb, &eb, &mut mine);
            names.sort();
            mine.sort();
            if names != mine {
                diffs.push(format!("{key}: file sets differ: package-only {:?} prepared-only {:?}", names.iter().filter(|n| !mine.contains(n)).collect::<Vec<_>>(), mine.iter().filter(|n| !names.contains(n)).collect::<Vec<_>>()));
            }
            for n in names.iter().filter(|n| mine.contains(n)) {
                let (a, b) = (rd(&pb.join(n)), rd(&eb.join(n)));
                if n.ends_with("effect.json") {
                    let (ja, jb): (serde_json::Value, serde_json::Value) = (serde_json::from_slice(&a).unwrap(), serde_json::from_slice(&b).unwrap());
                    let (ra, rb) = (ja["records"].as_array().unwrap(), jb["records"].as_array().unwrap());
                    if ra.len() != rb.len() {
                        diffs.push(format!("{key}/{n}: record count {} vs {}", ra.len(), rb.len()));
                        continue;
                    }
                    for (x, y) in ra.iter().zip(rb) {
                        for f in ["part", "additive", "quad", "ribbon", "layer", "renderer", "particleIndex", "atlas", "shaders", "featureSetPath", "shaderTransparencyMode", "sourceTransparencyMode", "physicalExposureFlag", "samplerAddresses", "shaderAlphaSelector", "alphaBinding"] {
                            if x[f] != y[f] {
                                diffs.push(format!("{key}/{n} part {}: {f} {} vs {}", x["part"], x[f], y[f]));
                            }
                        }
                    }
                    if ja["notes"] != jb["notes"] {
                        diffs.push(format!("{key}/{n}: notes {} vs {}", ja["notes"], jb["notes"]));
                    }
                } else if n.ends_with("effect.d12") {
                    let count = u32::from_le_bytes(a[8..12].try_into().unwrap()) as usize;
                    if a[..40] != b[..40] {
                        diffs.push(format!("{key}/{n}: header {:?} vs {:?}", &a[..40], &b[..40]));
                        continue;
                    }
                    let (mut x, mut y) = (40, 40);
                    for _ in 0..count {
                        let (pa, pb_) = (&a[x..x + 8], &b[y..y + 8]);
                        let (fa, nx) = strings(&a, x + 8, 1);
                        let (fb, ny) = strings(&b, y + 8, 1);
                        if pa != pb_ || !fa[0].ends_with(&fb[0]) {
                            diffs.push(format!("{key}/{n}: record {:?} {} vs {:?} {}", pa, fa[0], pb_, fb[0]));
                        }
                        (x, y) = (nx, ny);
                    }
                    if x != a.len() || y != b.len() {
                        diffs.push(format!("{key}/{n}: trailing bytes"));
                    }
                } else if n.ends_with("textures.d12") {
                    let ((sa, _), (sb, _)) = (strings(&a, 0, 10), strings(&b, 0, 10));
                    for (x, y) in sa.iter().zip(&sb) {
                        if !x.ends_with(y.as_str()) {
                            diffs.push(format!("{key}/{n}: texture {x} vs {y}"));
                        }
                        pngs.insert(y.clone());
                    }
                } else if a != b {
                    let first = a.iter().zip(&b).position(|(p, q)| p != q).unwrap_or(a.len().min(b.len()));
                    diffs.push(format!("{key}/{n}: {} vs {} bytes, first difference at {first}", a.len(), b.len()));
                }
            }
        }
        for p in &pngs {
            let (a, b) = (texture::png_pixels(&rd(&package.join(p))).unwrap(), texture::png_pixels(&rd(&entry.join(p))).unwrap());
            if (a.width, a.height) != (b.width, b.height) || a.pixels != b.pixels {
                let n = a.pixels.chunks(4).zip(b.pixels.chunks(4)).filter(|(x, y)| x != y).count();
                diffs.push(format!("{p}: decoded pixels differ ({}x{} vs {}x{}, {n} pixels)", a.width, a.height, b.width, b.height));
            }
        }
        eprintln!("compared {} PNGs by decoded pixels", pngs.len());
        diffs
    }

    /// The orb entry converted from the original files equals the legacy soft bundle (package +
    /// soft on the probe captures): every consumed bundle file byte for byte (mesh-preview,
    /// billboard-source, sidecars, samplers, atlas, asset.d12, effect.d12 header and records), path strings
    /// by suffix, every texture by decoded pixels.
    #[cfg(feature = "map-particles")]
    /// The viewer's start list on an empty cache (first start) and again (second start), from the installed
    /// game when `D2R_GAME_FILES` is set (as the viewer), else the extraction roots. Prints every progress
    /// line the viewer shows and the time per entry.
    #[test]
    #[ignore = "converts every viewer entry (~250 MB cache, installed game or .local/extracted); CPU only"]
    fn start_first_second() {
        use d2r_assets::prepared::{set_thread_progress, Cache, Mode};
        let r = repo();
        if let Some(g) = d2r_assets::gamefiles::init_from_env().unwrap() {
            eprintln!("source: installed game (mirror {})", g.mirror().display());
        }
        let dir = std::env::temp_dir().join(format!("prep-start-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let kinds: Vec<String> = preparers().iter().map(|p| p.kind()).collect();
        eprintln!("kinds ({}): {}", kinds.len(), kinds.join(", "));
        let mut rows = Vec::new();
        for start in ["first", "second"] {
            let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
            let l = lines.clone();
            set_thread_progress(Some(std::rc::Rc::new(move |s: &str| l.borrow_mut().push(s.to_owned()))));
            let t = std::time::Instant::now();
            let entries = ensure_in(&r, &Cache::open(&dir, Mode::On).unwrap()).unwrap();
            let total = t.elapsed().as_secs_f64();
            set_thread_progress(None);
            eprintln!("--- {start} start: {total:.2} s, {} progress lines", lines.borrow().len());
            for line in lines.borrow().iter() {
                eprintln!("  | {line}");
            }
            assert_eq!(entries.len(), kinds.len());
            assert!(entries.iter().all(|e| e.converted == (start == "first")), "{start} start: converted flags");
            rows.push((start, total, entries.iter().map(|e| (e.kind.clone(), e.seconds)).collect::<Vec<_>>()));
        }
        eprintln!("{:<28} {:>10} {:>10}", "kind", "first s", "second s");
        for (i, (k, a)) in rows[0].2.iter().enumerate() {
            eprintln!("{k:<28} {a:>10.2} {:>10.2}", rows[1].2[i].1);
        }
        eprintln!("{:<28} {:>10.2} {:>10.2}", "total", rows[0].1, rows[1].1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cold-start profile, CPU side: the device-free program preparations of the viewer's
    /// `Scene::new`, timed one by one in the viewer's order (installed game via GameFiles when
    /// `D2R_GAME_FILES` is set). Each runs twice: the first call is the cold cost, the second shows
    /// what an in-process memo would leave. `D2R_PREPARED_STAGE_EXPORT` adds the Standard program.
    #[test]
    #[cfg(feature = "map-viewer")]
    #[ignore = "translates the viewer's original programs; CPU only (~1 min)"]
    fn start_programs_cpu() {
        let r = repo();
        if let Some(g) = d2r_assets::gamefiles::init_from_env().unwrap() {
            eprintln!("source: installed game (mirror {})", g.mirror().display());
        }
        let limits = crate::world_device::limits();
        let ext = [1920u32, 1080];
        let mut rows: Vec<(String, f64, f64)> = Vec::new();
        let mut failures = Vec::new();
        let mut time = |name: &str, f: &dyn Fn() -> Result<(), String>| {
            let mut t = [0f64; 2];
            for (pass, x) in t.iter_mut().enumerate() {
                let t0 = std::time::Instant::now();
                let result = f();
                *x = t0.elapsed().as_secs_f64();
                if let Err(e) = result {
                    failures.push(format!("{name} (pass {}): {e}", pass + 1));
                }
            }
            eprintln!("{name:<40} {:>8.2} s {:>8.2} s", t[0], t[1]);
            rows.push((name.into(), t[0], t[1]));
        };
        let e = |x: &dyn std::fmt::Display| x.to_string();
        time("terrain_cache_compute::prepare (generated CS)", &|| crate::terrain_cache_compute::prepare(&r, &limits).map(|_| ()).map_err(|x| e(&x)));
        time("TerrainPrograms::prepare", &|| crate::map_terrain::TerrainPrograms::prepare(&r).map(|_| ()).map_err(|x| e(&x)));
        if let Ok(se) = std::env::var("D2R_PREPARED_STAGE_EXPORT") {
            time("standard viewer_program", &|| crate::standard_translate::viewer_program(&r, std::path::Path::new(&se)).map(|_| ()).map_err(|x| e(&x)));
        }
        time("ReflectionPrograms::prepare_at", &|| crate::map_reflections::ReflectionPrograms::prepare_at(&r, ext).map(|_| ()).map_err(|x| e(&x)));
        time("CasterPrograms::prepare (dx12)", &|| crate::map_shadows::CasterPrograms::prepare(&r, "dx12").map(|_| ()).map_err(|x| e(&x)));
        time("TerrainShadowProgram::prepare", &|| crate::map_shadows::TerrainShadowProgram::prepare(&r).map(|_| ()).map_err(|x| e(&x)));
        time("DisplayPrograms::prepare", &|| crate::map_display::DisplayPrograms::prepare(&r, &limits).map(|_| ()).map_err(|x| e(&x)));
        time("AtmospherePrograms::prepare", &|| crate::map_atmosphere::AtmospherePrograms::prepare(&r, &limits).map(|_| ()).map_err(|x| e(&x)));
        time("SmaaPrograms::prepare", &|| crate::map_smaa::SmaaPrograms::prepare(&r, &limits).map(|_| ()).map_err(|x| e(&x)));
        time("AssaoPrograms::prepare (High)", &|| crate::map_assao::AssaoPrograms::prepare(&r, &limits, crate::map_assao::AoQuality::High).map(|_| ()).map_err(|x| e(&x)));
        time("map_draw::OriginalPrograms::load", &|| crate::map_draw::OriginalPrograms::load(&r).map(|_| ()).map_err(|x| e(&x)));
        let (a, b) = rows.iter().fold((0., 0.), |(a, b), x| (a + x.1, b + x.2));
        eprintln!("{:<40} {a:>8.2} s {b:>8.2} s", "total");

        // Outside the timed passes, lower only the invocation limit below the 8x8x8 LUT requirement.
        let mut low = limits;
        low.max_compute_invocations_per_workgroup = 511;
        match crate::map_display::DisplayPrograms::prepare(&r, &low) {
            Err(crate::Error::Invalid(reason)) if reason.starts_with("original LUT requires actual 512 invocations") => {}
            Err(e) => failures.push(format!("expected the LUT invocation limit error at 511, got {e}")),
            Ok(_) => failures.push("display preparation accepted 511 invocations for an 8x8x8 LUT group".into()),
        }
        assert!(failures.is_empty(), "program preparation failures:\n{}", failures.join("\n"));
    }

    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "reads the orb source root, .local/extracted and S/orbvm904/package-soft; CPU only (~1 min)"]
    fn orbs_equal_package() {
        let r = repo();
        let dir = std::env::temp_dir().join(format!("prep-orbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let source = d2r_assets::prepared::ExtractedRoots(vec![r.join(crate::map_particles::experience_orbs::ORB_SOURCE), r.join(".local/extracted")]);
        let t = std::time::Instant::now();
        let e = cache.ensure(&Orbs, &source).unwrap();
        eprintln!("orbs converted in {:.1} s, {} files", t.elapsed().as_secs_f64(), e.files.len());
        let keys: Vec<String> = Orbs::specs().into_iter().map(|s| s.key).collect();
        let diffs = compare_tree(&e.dir, &r.join("S/orbvm904/package-soft"), &keys.iter().map(String::as_str).collect::<Vec<_>>());
        for d in &diffs {
            eprintln!("DIFF {d}");
        }
        // Second start (fresh cache handle): cache hit, no conversion.
        let t = std::time::Instant::now();
        let again = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap().ensure(&Orbs, &source).unwrap();
        eprintln!("second start: {:.3} s", t.elapsed().as_secs_f64());
        assert!(!again.converted);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(diffs.is_empty(), "{} differences", diffs.len());
    }

    /// Compare the prepared Diablo Flame Circle bundle (`fx-1121flame`) with the legacy soft bundle,
    /// including the records referenced by `effect.json`.
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "reads .local/extracted and S/diablo1121/package-soft; CPU only"]
    fn diablo_equal_package() {
        let r = repo();
        let dir = std::env::temp_dir().join(format!("prep-diablo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let source = d2r_assets::prepared::ExtractedRoots(vec![r.join(crate::map_particles::diablo::DIABLO_SOURCE)]);
        let t = std::time::Instant::now();
        let e = cache.ensure(&Diablo, &source).unwrap();
        eprintln!("diablo converted in {:.1} s, {} files", t.elapsed().as_secs_f64(), e.files.len());
        let keys: Vec<String> = Diablo::specs().into_iter().map(|s| s.key).collect();
        let diffs = compare_tree(&e.dir, &r.join("S/diablo1121/package-soft"), &keys.iter().map(String::as_str).collect::<Vec<_>>());
        for d in &diffs {
            eprintln!("DIFF {d}");
        }
        assert_eq!(particle_bundle_kind("S/diablo1121/package-soft/bundles/fx-1121flame"), Some(DIABLO));
        let _ = std::fs::remove_dir_all(&dir);
        // The legacy package withheld the capsules and dropped the vertex
        // paint; only those additions may differ (part 0 vertex paint + VERTEX_ALPHA VS, capsule records 3..19).
        let allowed = |d: &String| {
            d.starts_with("1121flame: file sets differ: package-only [] prepared-only [\"0/vertex-colors.d12\"")
                || ["1121flame/0/mesh-preview.d12:", "1121flame/asset.d12:", "1121flame/effect.d12:", "1121flame/effect.json: record count 3 vs 20"].iter().any(|p| d.starts_with(p))
        };
        assert!(diffs.iter().all(allowed), "{} differences", diffs.len());
    }

    /// What the renderer receives: every effect the viewer loads (`ParticleEffect::load`, as `Catalogue::load_with`
    /// does) from the prepared entries equals the one loaded from the legacy packages: duration, bounds, geometry,
    /// atlas tiles, texture pixels, and per record the shaders, material, files and all 600 recorded frames.
    /// `textures.d12` holds path strings (repo- vs entry-relative); the textures they name are compared by pixels.
    /// 12 effects: 4 orbs, 7 placed (soft, lit, altar), the Diablo Flame Circle.
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "reads the orb source root, .local/extracted and the S/ packages; CPU only"]
    fn loaded_effects_equal() {
        use crate::map_particles::{experience_orbs::ORB_BUNDLES, ParticleEffect, BUNDLES};
        let r = repo();
        let dir = std::env::temp_dir().join(format!("prep-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let source = d2r_assets::prepared::ExtractedRoots(vec![r.join(crate::map_particles::experience_orbs::ORB_SOURCE), r.join(".local/extracted")]);
        let mut cases: Vec<(&str, String, &dyn Preparer)> = Vec::new();
        for (k, d) in ORB_BUNDLES {
            cases.push((k, d.to_string(), &Orbs));
        }
        for (k, d) in BUNDLES {
            cases.push((k, d.to_string(), &Particles { lit: false }));
            if !k.contains("forest_altar") {
                cases.push((k, d.replace("package-soft", "package-lit"), &Particles { lit: true }));
            }
        }
        for (k, d) in crate::map_particles::diablo::DIABLO_BUNDLES {
            cases.push((k, d.to_string(), &Diablo));
        }
        let mut checked = 0;
        for (k, legacy, p) in cases {
            let e = cache.ensure(p, &source).unwrap();
            let name = legacy.trim_end_matches('/').rsplit('/').next().unwrap();
            let a = ParticleEffect::load(k, &r.join(&legacy), &r).unwrap();
            let b = ParticleEffect::load(k, &e.dir.join("bundles").join(name), &e.dir).unwrap();
            let what = format!("{legacy}");
            assert_eq!(a.duration, b.duration, "{what} duration");
            assert_eq!(a.bounds, b.bounds, "{what} bounds");
            assert_eq!(a.geometry, b.geometry, "{what} geometry");
            assert_eq!(a.atlas_tiles, b.atlas_tiles, "{what} atlas tiles");
            assert_eq!(a.records.len(), b.records.len(), "{what} records");
            assert_eq!(a.textures.len(), b.textures.len(), "{what} texture lists");
            for (ta, tb) in a.textures.iter().zip(&b.textures) {
                assert_eq!(ta.len(), tb.len(), "{what} texture slots");
                for (x, y) in ta.iter().zip(tb) {
                    let (x, y) = (texture::png_pixels(&std::fs::read(x).unwrap()).unwrap(), texture::png_pixels(&std::fs::read(y).unwrap()).unwrap());
                    assert!((x.width, x.height) == (y.width, y.height) && x.pixels == y.pixels, "{what} texture pixels");
                }
            }
            for (i, (x, y)) in a.records.iter().zip(&b.records).enumerate() {
                assert_eq!((x.part, x.additive, x.frames, &x.vs, &x.ps, x.physical), (y.part, y.additive, y.frames, &y.vs, &y.ps, y.physical), "{what} record {i}");
                assert_eq!(x.material, y.material, "{what} record {i} material");
                assert_eq!(std::fs::read(&x.container).unwrap(), std::fs::read(&y.container).unwrap(), "{what} record {i} container");
                let keys: Vec<&String> = x.files.keys().chain(y.files.keys()).filter(|n| x.files.get(*n) != y.files.get(*n)).filter(|n| *n != "textures.d12").collect();
                assert!(keys.is_empty(), "{what} record {i} files differ: {keys:?}");
                assert_eq!(x.store.frames(), y.store.frames(), "{what} record {i} frames");
                for f in 0..x.store.frames() {
                    let (fa, fb) = (x.store.frame(f).unwrap(), y.store.frame(f).unwrap());
                    assert!(fa.sample == fb.sample && fa.side == fb.side, "{what} record {i} frame {f}");
                }
            }
            checked += 1;
            eprintln!("{what}: {} records equal as loaded", a.records.len());
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(checked, 12);
    }

    /// Compare placed effects with the legacy soft and altar packages (soft) and the FastLit package (lit).
    #[cfg(feature = "map-particles")]
    #[test]
    #[ignore = "reads .local/extracted and S/particles887 packages; CPU only"]
    fn particles_equal_packages() {
        let r = repo();
        let dir = std::env::temp_dir().join(format!("prep-p-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let source = d2r_assets::prepared::ExtractedRoots(vec![r.join(".local/extracted")]);
        let mut diffs = Vec::new();
        for lit in [false, true] {
            let p = Particles { lit };
            let t = std::time::Instant::now();
            let e = cache.ensure(&p, &source).unwrap();
            eprintln!("{} converted in {:.1} s, {} files", p.kind(), t.elapsed().as_secs_f64(), e.files.len());
            let keys: Vec<String> = p.specs().into_iter().map(|s| s.key).collect();
            for k in &keys {
                let pkg = if lit { "package-lit" } else if k.contains("altar") { "package-altar" } else { "package-soft" };
                diffs.extend(compare_tree(&e.dir, &r.join("S/particles887").join(pkg), &[k.as_str()]));
            }
        }
        for d in &diffs {
            eprintln!("DIFF {d}");
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(diffs.is_empty(), "{} differences", diffs.len());
    }

    #[cfg(feature = "map-particles")]
    #[test]
    fn skip_es_skulls_omits_only_skulls_preparer() {
        set_skip_es_skulls(false);
        let with_skulls: Vec<String> = preparers().into_iter().map(|p| p.kind().to_owned()).collect();
        assert!(with_skulls.iter().any(|k| k == SKULLS), "ES default includes {SKULLS}");
        set_skip_es_skulls(true);
        let without_skulls: Vec<String> = preparers().into_iter().map(|p| p.kind().to_owned()).collect();
        set_skip_es_skulls(false);
        assert!(!without_skulls.iter().any(|k| k == SKULLS), "connected client omits {SKULLS}");
        let expected: Vec<String> = with_skulls.into_iter().filter(|k| k != SKULLS).collect();
        assert_eq!(without_skulls, expected, "all other preparers remain identical");
    }
}
