//! vis (prep, 2026-11-20, hand-over from night): the screen-space vis effect of the visual
//! profiles, the field `VisualDataComponent.screenspaceVfx` (the Terror Zone ash specks of every
//! `*_desecrated` profile, the indoor motes).
//!
//! Evidence (STATIC):
//! - the profile reader keeps the field as a particle resource handle on the profile;
//! - every frame one consumer writes the effect entity's world = translation(camera point), identity rotation,
//!   unit scale;
//! - the camera point getter (re-read b15, 2026-11-22) returns the camera's FOCUS, not its eye: an explicit look-at
//!   target when one was set together with the eye, else the hit of the camera's forward ray (local +z rotated by the
//!   camera orientation) with the ground plane y = 0, and the origin when that ray does not point down;
//! - it plays the effect of the context entry with the LARGEST weight A, the first on ties; a different handle
//!   replaces the one instance, the same handle keeps playing, a profile without the field plays nothing.
//!
//! Port:
//! - [`dominant`]: the argmax of weight A over the frame's visual contexts (SOURCE rule). The viewer's context
//!   list is the time-of-day contexts, then the boxes, then the vis event (`MapEnvironment::contexts`).
//! - [`VisScreen`]: prepared entry [`ENTRY`] with the programs of [`PROGRAMS`], packed by packaging with
//!   the camp town map-effect settings (reference seed, slot added, soft PS, screen-aligned atlas quads;
//!   HYPOTHESIS: the capture settings of a screen effect are not read). Nothing game-derived ships.
//! - [`Screen`]: one streamer instance (serial [`VIS_SERIAL_BASE`] + n, in no window, so `sync` never
//!   despawns it). Its instance world is the camera point at its start (the anchor); its owner pose follows the
//!   camera point every frame (owner pose relative to the anchor, identity rotation; owner velocity = its
//!   displacement per second). This is the cast model of a moving owner entity. Camera point = [`focus`]:
//!   the forward-ray / y = 0 hit of the render view (SOURCE formula). UNRESOLVED: whether the game's gameplay
//!   camera takes the explicit-target branch instead (the viewer has no such target; both lie on the ground under
//!   the camera). HYPOTHESIS: the owner velocity producer. `D2R_VIS_ANCHOR=eye` anchors at the render eye
//!   instead (the earlier port, for comparison).
//! - The instance is never culled (the effect surrounds the camera).
//! - A replaced or ended effect is removed at once (fade or hard kill UNRESOLVED).
//! - Only packed programs play; a dominant profile naming another program prints one WITHHELD line.
//!
//! `D2R_VIS_SCREEN=0`: nothing is packed or started.
use super::{inverse, translate, Catalogue, ParticleEffect, ParticleInstance, ParticleStreamer, M4};
use crate::prepared::packaging;
use d2r_assets::prepared::{self, Inputs, Outputs, Preparer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Off switch (`0` / `off`).
pub const ENV: &str = "D2R_VIS_SCREEN";
/// Prepared cache entry of the screen-space vis programs.
pub const ENTRY: &str = "vis-screen";
/// Serial range of the screen effect instances (below the orb range, so `select` draws them).
pub const VIS_SERIAL_BASE: u64 = 1 << 39;
/// (installed program, bundle key). All installed `VisualDataComponent.screenspaceVfx` programs across Acts I-V:
/// Terror Zone / Act IV mesa ash (`1130mesaash`), Arcane Sanctuary starfield (`1130stars`), River of Flame & Chaos
/// Sanctuary lava ash (`1130lavaash`), Worldstone Keep / Throne motes (`1130baallairmotes`), and Acts I-III dungeon /
/// Travincal atmospheric motes.
pub const PROGRAMS: [(&str, &str); 14] = [
    ("data/hd/vfx/particles/env/vis/vfx_act4_mesa_vis_ash.particles", "1130mesaash"),
    ("data/hd/vfx/particles/env/common/weather/stars.particles", "1130stars"),
    ("data/hd/vfx/particles/env/vis/vfx_act4_lava_vis_ash.particles", "1130lavaash"),
    ("data/hd/vfx/particles/env/vis/vfx_act5_balllair_vis_motes.particles", "1130baallairmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act5_icecave_vis_frost.particles", "1130icecavefrost"),
    ("data/hd/vfx/particles/env/vis/vfx_act2_tomb_vis_motes.particles", "1130tombmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act1_catacombs_vis_motes.particles", "1130catacombsmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act1_barracks_vis_motes.particles", "1130barracksmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act1_caves_vis_motes.particles", "1130cavesmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act2_palace_vis_motes.particles", "1130palacemotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act3_travincal_vis_motes.particles", "1130travincalmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act1_cathedral_vis_motes.particles", "1130cathedralmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act1_crypt_vis_motes.particles", "1130cryptmotes"),
    ("data/hd/vfx/particles/env/vis/vfx_act3_temple_vis_motes.particles", "1130templemotes"),
];
/// Anchor switch: `eye` = the render eye (the earlier port); anything else = the camera focus ([`focus`]).
pub const ANCHOR_ENV: &str = "D2R_VIS_ANCHOR";
/// Half size of the never-culled bounds around the anchor (HD units, AUTHORED).
const NEVER_CULLED: f32 = 1.0e5;

/// The camera point of the source getter from a view (row vectors, LH, local +z forward): the render eye `p`
/// (inverse view row 3) plus `t` times the forward axis `d` (inverse view row 2) with `t = -p.y / d.y`, the
/// hit with the ground plane y = 0; the origin when `d.y >= 0` (the ray does not point down). SOURCE formula.
pub fn focus(iv: &M4) -> [f32; 3] {
    let (p, d) = ([iv[12], iv[13], iv[14]], [iv[8], iv[9], iv[10]]);
    let dn = d[0] * 0.0 + d[1] + d[2] * 0.0;
    if dn >= 0.0 {
        return [0.0; 3];
    }
    let t = ((0.0 - p[0]) * 0.0 + (0.0 - p[1]) + (0.0 - p[2]) * 0.0) / dn;
    [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t]
}

/// True when `D2R_VIS_ANCHOR=eye` (the earlier eye anchor).
pub fn eye_anchor() -> bool {
    std::env::var(ANCHOR_ENV).is_ok_and(|v| v.trim().eq_ignore_ascii_case("eye"))
}

/// ON unless `D2R_VIS_SCREEN=0` / `off`.
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off")
}

pub use crate::map_environment::dominant;

/// `screenspaceVfx` of a visual profile JSON (lowercase game path), `None` when the field is absent or empty.
pub fn screenspace_vfx(profile_json: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(profile_json).ok()?;
    v["entities"].as_array()?.iter().flat_map(|e| e["components"].as_array().into_iter().flatten()).filter(|c| c["type"] == "VisualDataComponent").find_map(|c| c["screenspaceVfx"].as_str().filter(|s| !s.trim().is_empty()).map(|s| s.trim().replace('\\', "/").to_ascii_lowercase()))
}

fn specs() -> Vec<packaging::EffectSpec> {
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
    PROGRAMS
        .iter()
        .map(|(source, key)| packaging::EffectSpec {
            key: key.to_string(),
            source: source.to_string(),
            frames: 600,
            sim: InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, ..Default::default() },
            soft_ps: true,
            atlas_screen_aligned: true,
            lit: false,
            withhold_capsule_quads: false,
        })
        .collect()
}
fn options() -> packaging::PackOptions {
    packaging::PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, ..Default::default() }
}

/// Authentic `scene_view` pack simulation for `vis` screen effects that read
/// `view.axisSide_int_SceneCtx` (Arcane Sanctuary `stars.particles`). Uses `EffectInstance::new_with_source_scene_view`
/// and `tick_with_source_scene_view` with a finite affine probe camera (zero reference stubs).
struct SceneViewSim {
    sim: d2r_particles::pvm::InstanceConfig,
}
impl packaging::EffectSimulation for SceneViewSim {
    fn instance(&self, program: std::sync::Arc<d2r_particles::pvm::EffectProgram>) -> std::result::Result<d2r_particles::pvm::EffectInstance, String> {
        if program.probe_host_functions.is_empty() && program.reference_stubs.as_slice() == ["view.axisSide_int_SceneCtx"] {
            d2r_particles::pvm::EffectInstance::new_with_source_scene_view(program, self.sim.clone())
        } else {
            d2r_particles::pvm::EffectInstance::new(program, self.sim.clone())
        }
        .map_err(|e| format!("{e:?}"))
    }
    fn tick_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, _frame: usize) -> std::result::Result<(), d2r_particles::pvm::runtime::RuntimeError> {
        if inst.program.probe_host_functions.is_empty() && inst.program.reference_stubs.as_slice() == ["view.axisSide_int_SceneCtx"] {
            inst.tick_with_source_scene_view(1.0 / 60.0, d2r_particles::pvm::runtime::ViewInput::probe(self.sim.camera_position))
        } else {
            inst.tick_frame(1.0 / 60.0)
        }
    }
    fn label(&self) -> String {
        format!("vis-scene-view {:?}", self.sim)
    }
}

/// The prepared entry: every program of [`PROGRAMS`] packed (a refused one is listed in `vis-report.json`).
pub struct VisScreen;
impl Preparer for VisScreen {
    fn kind(&self) -> String {
        ENTRY.into()
    }
    fn params(&self) -> Vec<u8> {
        crate::prepared::packaging::pack_rev_tag().into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn version(&self) -> u32 {
        // 2: drharro Batch 11 pack all 9 installed `screenspaceVfx` across Acts I-V (Arcane Sanctuary starfield
        // `stars.particles`, River of Flame lava ash, Worldstone Keep motes, Acts I-III dungeon/Travincal motes).
        // 3: drharro Batch 12 pack `stars.particles` (`1130stars`) via authentic `new_with_source_scene_view`
        // (`view.axisSide_int_SceneCtx`, zero reference stubs) so all 9/9 `vis` programs pack cleanly.
        // 4: drharro Batch 12 enable authentic `Size2D` (`screen_size2d_on`) on `General.EnableSize2D=1`
        // mode-0 screen-aligned billboards so `1130stars` records carry their true cosmic starfield quad sizes.
        // 5: drharro Batch 13 add Act V Ice Cave swirling frost (`vfx_act5_icecave_vis_frost.particles`, 10/10).
        // 6: drharro Batch 13 add Act II Tal Rasha's Tomb motes (`vfx_act2_tomb_vis_motes.particles`, 11/11).
        // 7: drharro Batch 14 add Act I Cathedral, Act I Crypt/Forgotten Tower, and Act III/V Temple motes
        // (`vfx_act1_cathedral_vis_motes`, `vfx_act1_crypt_vis_motes`, `vfx_act3_temple_vis_motes`, 14/14).
        7
    }
    fn label(&self) -> String {
        "screen-space vis effects".into()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let s = packaging::Session::new(input, "vis")?;
        let mut report = Vec::new();
        for spec in specs() {
            input.stopped()?;
            let mut opts = options();
            if spec.key == "1130stars" {
                opts.host = Some(packaging::SimulationHost(std::sync::Arc::new(SceneViewSim { sim: spec.sim.clone() })));
            }
            match packaging::pack_with(&s, &spec, &opts, out) {
                Ok(n) => report.push(json!({"key": spec.key, "source": spec.source, "records": n})),
                Err(e) if e.0.contains(d2r_assets::stop::STOPPED) => return Err(e),
                Err(e) => report.push(json!({"key": spec.key, "source": spec.source, "refused": e.0})),
            }
        }
        s.write_textures(out)?;
        out.put("vis-report.json", serde_json::to_vec_pretty(&report).map_err(|e| d2r_assets::Error(e.to_string()))?)
    }
}

fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// Records whose enabled recorded frames the renderer's own export refuses (other than a zero-area quad), as
/// camp `refused_records`: such a program is withheld whole.
fn refused(e: &ParticleEffect) -> usize {
    let id: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 10., 1.];
    e.records
        .iter()
        .filter(|r| (0..r.store.frames()).filter(|f| r.enabled(*f)).any(|f| matches!(super::export_particles(r, f, &id, &id, &id), Err(e) if !matches!(e, crate::Error::ZeroAreaQuad(_)))))
        .count()
}

/// Bind `vis-screen` directly in memory via `direct` (eliminates
/// 544 loose files / ~21.4 MiB from `D2R_PREPARED_DIR`). Off: `D2R_VIS_DIRECT_PVM=0`
/// (or `D2R_CAST_DIRECT_PVM=0`).
pub const DIRECT_PVM_ENV: &str = "D2R_VIS_DIRECT_PVM";
pub fn direct_pvm_on() -> bool {
    crate::prepared::packaging::direct::direct_pvm_on()
        && std::env::var(DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Adds the packed screen-space programs to the start catalogue (before it is shared), keyed by the lowercase game
/// path. Returns the console lines; every failure withholds only that program.
pub fn extend_catalogue(cat: &mut Catalogue, repo: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    if !on() {
        lines.push(format!("906 vis screen effects off ({ENV}=0)"));
        return lines;
    }
    if direct_pvm_on() {
        use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect_in};
        let t0 = std::time::Instant::now();
        let legacy = repo.join(".local/extracted");
        let session = match DirectSession::shared(&legacy) {
            Ok(s) => s,
            Err(e) => return vec![format!("906 vis screen effects WITHHELD (direct session: {})", e.0)],
        };
        let opts = options();
        for spec in specs() {
            match bind_direct_effect_in(&session, &spec, &opts, None, "vis") {
                Ok(e) => {
                    let check = e.direct_pvm.as_ref().map(|d| {
                        if d.program.probe_host_functions.is_empty()
                            && d.program.reference_stubs.as_slice() == ["view.axisSide_int_SceneCtx"]
                        {
                            d2r_particles::pvm::EffectInstance::new_with_source_scene_view(d.program.clone(), spec.sim.clone()).map(|_| ())
                        } else {
                            d2r_particles::pvm::EffectInstance::new(d.program.clone(), spec.sim.clone()).map(|_| ())
                        }
                    });
                    match check {
                        Some(Err(err)) => lines.push(format!("906 vis screen effect {} WITHHELD (direct: {})", file_name(&spec.source), err.0)),
                        _ => {
                            lines.push(format!(
                                "906 vis screen effect {} loaded ({} template records, direct in {:.0} ms, 0 disk files; plays while its profile has the largest weight A, anchored at the {}; {ENV}=0 off, {DIRECT_PVM_ENV}=0: prepared cache)",
                                file_name(&spec.source),
                                e.records.len(),
                                t0.elapsed().as_secs_f64() * 1e3,
                                if eye_anchor() { "eye" } else { "camera focus" }
                            ));
                            cat.effects.entry(spec.source.to_ascii_lowercase()).or_insert(e);
                        }
                    }
                }
                Err(e) => lines.push(format!("906 vis screen effect {} WITHHELD (direct: {})", file_name(&spec.source), e.0)),
            }
        }
        return lines;
    }
    let entry = (|| -> Result<prepared::Entry, String> {
        let cache = prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("preparation off (D2R_PREPARED=0)")?;
        let source = prepared::source_or(vec![repo.join(".local/extracted")]);
        cache.ensure(&VisScreen, source.as_ref()).map_err(|e| e.0)
    })();
    let entry = match entry {
        Ok(e) => e,
        Err(e) => {
            lines.push(format!("906 vis screen effects WITHHELD (prepared entry {ENTRY}: {e})"));
            return lines;
        }
    };
    let report: Vec<Value> = match entry.read("vis-report.json").map_err(|e| e.0).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(e) => {
            lines.push(format!("906 vis screen effects WITHHELD (prepared entry {ENTRY} report: {e})"));
            return lines;
        }
    };
    for r in &report {
        let (key, source) = (r["key"].as_str().unwrap_or(""), r["source"].as_str().unwrap_or(""));
        if let Some(why) = r["refused"].as_str() {
            lines.push(format!("906 vis screen effect {} WITHHELD (pack: {why})", file_name(source)));
            continue;
        }
        let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
        match ParticleEffect::load(source, &bundle, &entry.dir) {
            Ok(e) if refused(&e) > 0 => lines.push(format!("906 vis screen effect {} WITHHELD ({} records refused by the renderer)", file_name(source), refused(&e))),
            Ok(e) => {
                lines.push(format!("906 vis screen effect {} loaded ({} records, prepared {ENTRY}; plays while its profile has the largest weight A, anchored at the {}; {ENV}=0 off)", file_name(source), e.records.len(), if eye_anchor() { "eye" } else { "camera focus" }));
                cat.effects.entry(source.to_ascii_lowercase()).or_insert(e);
            }
            Err(e) => lines.push(format!("906 vis screen effect {} WITHHELD (bundle load: {e})", file_name(source))),
        }
    }
    lines
}

struct Playing {
    key: String,
    serial: u64,
    anchor: [f32; 3],
    eye: [f32; 3],
    now: f64,
}

/// The one screen-space vis effect instance of the streamer.
#[derive(Default)]
pub struct Screen {
    playing: Option<Playing>,
    next: u64,
    /// Programs that could not start (one line each, no retry every frame).
    refused: BTreeSet<String>,
    pub started: u64,
}
impl Screen {
    /// Once per frame, before `ParticleStreamer::select`: `want` = the `screenspaceVfx` of the dominant profile
    /// ([`dominant`]), `view` = this frame's view (row vectors), `now` = the streamer clock (s).
    /// Returns console lines (start, end, refusal).
    pub fn frame(&mut self, s: &mut ParticleStreamer, want: Option<&str>, view: &M4, now: f64) -> Vec<String> {
        let mut lines = Vec::new();
        let Ok(iv) = inverse(view) else { return lines };
        let eye_mode = eye_anchor();
        // `eye` = the anchor point followed this frame (the camera focus unless D2R_VIS_ANCHOR=eye).
        let eye = if eye_mode { [iv[12], iv[13], iv[14]] } else { focus(&iv) };
        // A streamer that lost the instance (replaced or cleared by its owner): start again from nothing.
        if self.playing.as_ref().is_some_and(|p| !s.instances.contains_key(&p.serial)) {
            self.playing = None;
        }
        if self.playing.as_ref().map(|p| p.key.as_str()) != want {
            if let Some(p) = self.playing.take() {
                stop(s, p.serial);
                lines.push(format!("906 vis screen effect {} ended (the dominant profile changed; removed at once, fade or kill UNRESOLVED)", file_name(&p.key)));
            }
            if let Some(k) = want.filter(|k| !self.refused.contains(*k)) {
                match self.start(s, k, eye, now) {
                    Ok(()) => lines.push(if eye_mode {
                        format!("906 vis screen effect {} started at the eye ({:.1}, {:.1}, {:.1}) (owner pose follows the eye; {ANCHOR_ENV}=eye)", file_name(k), eye[0], eye[1], eye[2])
                    } else {
                        format!("906 vis screen effect {} started at the camera focus ({:.1}, {:.1}, {:.1}) (forward ray hit with y = 0; owner pose follows it; eye ({:.1}, {:.1}, {:.1}); {ANCHOR_ENV}=eye for the eye)", file_name(k), eye[0], eye[1], eye[2], iv[12], iv[13], iv[14])
                    }),
                    Err(e) => {
                        self.refused.insert(k.to_string());
                        lines.push(format!("906 vis screen effect {} WITHHELD ({e})", file_name(k)));
                    }
                }
            }
        }
        if let Some(p) = &mut self.playing {
            let dt = now - p.now;
            let velocity: [f32; 3] = if dt > 0.0 { std::array::from_fn(|j| ((eye[j] - p.eye[j]) as f64 / dt) as f32) } else { [0.0; 3] };
            match s.native.as_mut().and_then(|n| n.sims.get_mut(&p.serial)) {
                Some(sim) => {
                    sim.inst.set_owner_pose(std::array::from_fn(|j| eye[j] - p.anchor[j]), [0.0, 0.0, 0.0, 1.0]);
                    sim.inst.set_owner_velocity(velocity);
                    if let Some(i) = s.instances.get_mut(&p.serial) {
                        i.world_bounds = never_culled(eye);
                    }
                    (p.eye, p.now) = (eye, now);
                }
                None => {
                    // The native set removed it after a simulation error (native report).
                    let p = self.playing.take().unwrap();
                    s.instances.remove(&p.serial);
                    self.refused.insert(p.key.clone());
                    lines.push(format!("906 vis screen effect {} stopped (simulation error, see the native report)", file_name(&p.key)));
                }
            }
        }
        lines
    }
    fn start(&mut self, s: &mut ParticleStreamer, key: &str, eye: [f32; 3], now: f64) -> Result<(), String> {
        if !s.catalogue.effects.contains_key(key) {
            return Err(format!("not in the particle catalogue: only {} packed", PROGRAMS.iter().map(|p| file_name(p.0)).collect::<Vec<_>>().join(", ")));
        }
        let native = s.native.as_mut().ok_or("no native particle simulation attached")?;
        let serial = VIS_SERIAL_BASE + self.next;
        self.next += 1;
        let inst = ParticleInstance { serial, window: (i32::MIN, i32::MIN), key: key.to_string(), world: translate(eye), spawned: now, entity_id: serial, source: format!("vis screenspaceVfx {key}"), owner: None, world_bounds: never_culled(eye) };
        native.start(&inst);
        if !native.sims.contains_key(&serial) {
            return Err("the native simulation refused it (see the native report)".into());
        }
        s.instances.insert(serial, inst);
        self.playing = Some(Playing { key: key.to_string(), serial, anchor: eye, eye, now });
        self.started += 1;
        Ok(())
    }
    /// Serial of the playing instance.
    pub fn playing(&self) -> Option<(&str, u64)> {
        self.playing.as_ref().map(|p| (p.key.as_str(), p.serial))
    }
}

/// Per-frame vis hook taking a pre-computed `MapEnvironment::dominant_profile()` snapshot.
pub fn frame_hook_with(s: &mut ParticleStreamer, dominant: Option<(&str, f64)>, view: &M4, now: f64, repo: &Path) {
    static STATE: std::sync::Mutex<Option<(Screen, ProfileVfx, Option<(String, Option<String>)>)>> = std::sync::Mutex::new(None);
    if !on() {
        return;
    }
    let Ok(mut g) = STATE.lock() else { return };
    let (screen, vfx, last) = g.get_or_insert_with(Default::default);
    let want = dominant.and_then(|(p, _)| vfx.get(repo, p));
    let key = dominant.map(|(p, _)| (p.to_owned(), want.clone()));
    if &key != last {
        let (p, w) = dominant.unwrap_or(("none", 0.0));
        println!("906 vis dominant profile {p} weight A {w:.3} -> screenspaceVfx {}", want.as_deref().unwrap_or("none"));
        *last = key;
    }
    for l in screen.frame(s, want.as_deref(), view, now) {
        println!("{l}");
    }
}

/// The viewer's per-frame hook (before `ParticleStreamer::select`): the dominant profile of the environment's
/// current contexts names the wanted effect; off with `D2R_VIS_SCREEN=0`. Prints a line when the
/// dominant profile's effect changes, and the start / end / refusal lines.
pub fn frame_hook(s: &mut ParticleStreamer, env: &crate::map_environment::MapEnvironment, view: &M4, now: f64, repo: &Path) {
    if !on() {
        return;
    }
    let dominant = env.dominant_profile();
    frame_hook_with(s, dominant.as_ref().map(|(p, w)| (p.as_str(), *w)), view, now, repo);
}

fn stop(s: &mut ParticleStreamer, serial: u64) {
    s.instances.remove(&serial);
    if let Some(n) = s.native.as_mut() {
        n.stop(serial);
    }
}

fn never_culled(eye: [f32; 3]) -> [f32; 6] {
    [eye[0] - NEVER_CULLED, eye[1] - NEVER_CULLED, eye[2] - NEVER_CULLED, eye[0] + NEVER_CULLED, eye[1] + NEVER_CULLED, eye[2] + NEVER_CULLED]
}

/// Profile path -> its `screenspaceVfx` (read once per profile).
#[derive(Default)]
pub struct ProfileVfx(BTreeMap<String, Option<String>>);
impl ProfileVfx {
    pub fn get(&mut self, repo: &Path, profile: &str) -> Option<String> {
        self.0
            .entry(profile.to_string())
            .or_insert_with(|| d2r_assets::gamefiles::read_under(&repo.join(".local/extracted"), profile).ok().and_then(|b| screenspace_vfx(&b)))
            .clone()
    }
}

#[cfg(test)]
#[path = "vis_tests.rs"]
mod tests;
