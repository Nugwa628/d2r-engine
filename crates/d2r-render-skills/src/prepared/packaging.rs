//! In-process port of the particle packaging chain the viewer's recorded bundles come from:
//! the probe capture (now: the Rust pvm, which reproduces the probe/probe_b captures byte for byte,
//! `experience_orbs::orb_packaging_matches_probe`), S/mage862/builder862/owned_builder862.py `Builder.build`
//! (policies of S/mage862/package862.py: source-material-v3, no visibility fallback, particle limits =
//! the capture's live maxima, 512 draws, source-samplers-v1, source-grid-v1), package's sidecars
//! (source-soft11, source-plane5, screen-aligned, vertex displacement), tools/ice_blast_worker_correction_
//! prepare.py `source_abi` (billboard-source.d12) and soft.py / soft.py (original SOFT_PARTICLES=1
//! pixel shader). Per-frame samples and sidecars are the existing port `live_particles::convert_rows`.
//!
//! Output (entry-relative, no absolute paths): `bundles/fx-<key>/{effect.d12, asset.d12, effect.json,
//! <n>/...}` and `textures/<namespace>/<sha1(path)[:16]>.png`; effect.d12 folders and textures.d12 paths
//! are relative to the entry directory (`ParticleEffect::load(key, entry/bundles/fx-<key>, entry)`).
//! Differences from the Python package, all non-consumed: path strings (relative), PNG compression
//! (decoded pixels equal), effect.json reduced to the fields the runtime reads (+ provenance), no
//! meshes/ or recipes/ folders (asset.d12 holds the geometry).
//!
//! The 149/168 skull chain
//! (artifacts/oblivion-knight-effects149: owned_builder 149, staged-scene02 finalize_birth.py,
//! restore_birth.py, soft_birth.py) as rules over original data: caller simulation ([`EffectSimulation`],
//! probe_host skull_capture with owner motion), Default_Billboard mode-2 quads (axis-camera.d12 and the original
//! default pair vs_popcorn_default_v #37 / ps_popcorn_default_p #181), painted meshes (vertex-colors.d12
//! from the .model DiffuseColor0 stream + VERTEX_ALPHA=1 VS), omitted Diablo_Standard_Mesh records and the
//! soft rule on every soft record.
use super::{mesh, shaders::{self, Features, Selected, Uber}, texture};
use crate::map_particles::live_particles::{ACT2_GUSTS, ConversionConfig, InputRow, RibbonPoint, convert_ribbon, convert_rows, ribbon_segments};
use d2r_assets::prepared::{Inputs, Outputs, PublishedDonor};
use d2r_assets::{Error, Result};
use d2r_particles::pvm::{self, EffectInstance, EffectProgram, InstanceConfig};
use std::sync::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;

pub mod direct;
#[cfg(test)]
#[path = "packaging/stencil_tests.rs"]
mod stencil_tests;
#[cfg(test)]
#[path = "packaging/bloom_tests.rs"]
mod bloom_tests;

const SAMPLE: usize = 308;
/// Records (geometry parts) per bundle. package.py's policy was 512 draws (an AUTHORED tool bound,
/// not a source value); the Meteor target indicator (vfx_meteor_target_indicator, live peak above 600 particles under
/// the cast pack settings) needs more. AUTHORED bound, shared with `ParticleEffect::load` and the D2NATIVE reader.
pub const DRAW_LIMIT: usize = d2r_particles::playback::CAPTURED_PART_LIMIT;
const WHITE: &str = "data/hd/vfx/textures/default/white.texture";
pub const ACT1_MOTES: &str = "data/hd/vfx/particles/env/ui/fx_uifrontendact1_motes_30x30.particles";
pub const ACT1_MOTES_MASK: &str = "data/hd/vfx/textures/mask/t_fx_circlesoft_mask_01.texture";
pub const ARACH_SLIME_SPURT: &str = "data/hd/vfx/particles/character/enemy/arach1/vfx_arach1_death_slime_spurt.particles";
pub const SUICIDE_WARM: &str = "data/hd/vfx/particles/overlays/common/suicide_death/suicide_death.particles";
pub const SUICIDE_CORPSE: &str = "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles";
pub const SUICIDE_COLD: &str = "data/hd/vfx/particles/missiles/ice_icefreezeexplodecenter/fx_ice_freeze_explode_center.particles";

pub fn bestiary_detonation_program(path: &str) -> bool {
    matches!(path, SUICIDE_WARM | SUICIDE_CORPSE | SUICIDE_COLD)
}
const WRAITH_WING_PROGRAMS: [&str; 2] = [
    "data/hd/vfx/particles/character/enemy/wraith1/vfx_wraith1_neutral_lwing.particles",
    "data/hd/vfx/particles/character/enemy/wraith1/vfx_wraith1_neutral_rwing.particles",
];
pub const WRAITH_WING_NOISE: [&str; 2] = [
    "data/hd/vfx/textures/noise/t_fx_billowy_cloud_noise_blurred.texture",
    "data/hd/vfx/textures/noise/t_fx_cloudnoise_generic.texture",
];

pub fn is_wraith_wing_program(path: &str) -> bool {
    WRAITH_WING_PROGRAMS.iter().any(|program| path.eq_ignore_ascii_case(program))
}
const TEXTURE_SLOTS: [Option<&str>; 10] = [
    Some("Blend.TextureBase"), Some("Blend.TextureBlend"), Some("BlendMask.Mask"), Some("AlphaMask.Mask"), Some("UVDistortion.BlendDistort"),
    Some("UVDistortion.MaskDistort"), Some("AlphaRemap.AlphaMap"), Some("GradientRemap.GradientMap"), None, Some("Fresnel.Gradient"),
];
const FEATURE_FLAGS: [(&str, &str); 6] =
    [("GRADIENT_REMAP", "GradientRemap"), ("FRESNEL", "Fresnel"), ("UV_DISTORTION", "UVDistortion"), ("ALPHA_REMAP", "AlphaRemap"), ("POPCORN_BLEND", "Blend"), ("POPCORN_BLEND_MASK", "BlendMask")];

fn bad(s: impl std::fmt::Display) -> Error {
    Error(format!("prepared 862: {s}"))
}
fn need(ok: bool, s: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(bad(s)) }
}

/// One packaged effect (one `package.py NAME=CAPTURE=KEY=SOURCE` argument).
#[derive(Clone, Debug)]
pub struct EffectSpec {
    /// Bundle key (`fx-<key>`), e.g. `904col`.
    pub key: String,
    /// Original `.particles` game path.
    pub source: String,
    /// Captured frames (probe 600).
    pub frames: usize,
    /// Capture simulation settings (the probe's seed/slot rule/stubs).
    pub sim: InstanceConfig,
    /// soft/soft: original SOFT_PARTICLES=1 PS for SoftParticles renderers.
    pub soft_ps: bool,
    /// sidecar.py: `screen-aligned.d12` also for atlas quads in mode 0 (HOST packaging adaptation).
    pub atlas_screen_aligned: bool,
    /// lighting_enabled.py + litside_c.py: original lit VS and PS for FastLit/FullLit renderers and
    /// their `source-lit.d12` material words.
    pub lit: bool,
    /// package.py: quad records of `General.BillboardingMode` 4 (original capsule billboards, six-vertex
    /// topology; no packager or renderer) are WITHHELD (UNRESOLVED) instead of refused. Only the Diablo
    /// Flame Circle spec sets it; every other set keeps failing loudly on mode 4.
    pub withhold_capsule_quads: bool,
}

/// Caller-supplied simulation of a packaged effect (prep: probe_host skull_capture with owner motion).
/// `label()` must name every authored input of the simulation; callers put it in their `params()`.
pub trait EffectSimulation: Send + Sync {
    /// New instance of the bound program (replaces `EffectInstance::new(program, spec.sim)`).
    fn instance(&self, program: Arc<EffectProgram>) -> std::result::Result<EffectInstance, String>;
    /// Before tick `frame` (0-based, one 60 Hz tick per frame), e.g. `set_owner_pose`.
    fn before_frame(&self, _inst: &mut EffectInstance, _frame: usize) {}
    /// Advance a capture frame. A source-specific host can supply inputs that an ordinary tick cannot take.
    fn tick_frame(&self, inst: &mut EffectInstance, _frame: usize) -> std::result::Result<(), pvm::runtime::RuntimeError> {
        inst.tick_frame(1.0 / 60.0)
    }
    /// After tick `frame` (e.g. exporting a core stream of an omitted renderer).
    fn after_frame(&self, _inst: &EffectInstance, _frame: usize) {}
    fn label(&self) -> String;
    /// The same simulation under the native seed rule with root word `root_word` (the
    /// [`PackOptions::variant_seeds`] probe); None = this host has no seeded variant (no probe).
    fn reseeded(&self, _root_word: u32) -> Option<SimulationHost> {
        None
    }
    /// Every input this simulation reads (what `instance`, `before_frame`, `tick_frame` and
    /// `after_frame` use), as bytes, when the host can state it. Two hosts with equal bytes run the same program
    /// identically, and so do their `reseeded` copies, so [`capacity_slots`] runs only the first of them. None =
    /// not stated; the host always runs.
    fn sim_input(&self) -> Option<Vec<u8>> {
        None
    }
    /// `label()` names every input of this host's simulation (its code is versioned with the
    /// entry that packs it), so a per-job cache record may key on the label (cast `jobs`). Default false:
    /// a job with such a host is always packed.
    fn complete_label(&self) -> bool {
        false
    }
}
/// ribbon: a missile flight as cast `step_at` drives it: before tick `frame` the owner velocity is
/// `velocity` while t = frame / 60 s is below `range_s` (zero after), the owner pose `velocity * min(t,
/// range_s)` with heading `q`. Ribbon programs need it: their points span the emission point to the moving
/// effect, and some ribbon layers spawn only in flight, so a static simulation under-reserves ribbon slots.
#[derive(Clone, Debug)]
pub struct EffectFlight {
    pub sim: InstanceConfig,
    pub velocity: [f32; 3],
    pub q: [f32; 4],
    pub range_s: Option<f32>,
}
/// The probe_host profile of the live cast instance (cast `new_instance`, which marks the
/// profile HYPOTHESIS), so a pack simulation and the cast run one program under the same host flags. Only programs
/// that bind probe_host functions use it; every other program keeps `EffectInstance::new` (and its bytes).
pub fn cast_probe_host() -> pvm::probe_host::ProbeHost {
    pvm::probe_host::ProbeHost { mask107_history: true, equal_birth: true, source_orientation: false, no_scene_hit: false, native_axis_selector0: false, source_identities: false, rows: None }
}
/// Off switch of [`flight_instance`]'s probe_host path: `D2R_FLIGHT_HOST=0` = the former refusal.
pub const FLIGHT_HOST_ENV: &str = "D2R_FLIGHT_HOST";
/// ON unless [`FLIGHT_HOST_ENV`] is `0` (read on every call).
pub fn flight_host_on() -> bool {
    flight_host_from(std::env::var(FLIGHT_HOST_ENV).ok().as_deref())
}
/// The decision of [`flight_host_on`] for a [`FLIGHT_HOST_ENV`] value (`None` = unset).
pub fn flight_host_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}
/// Cache key tag of the switch for the entries that pack with EffectFlight: empty when on (the default key), its
/// own key when off.
pub fn flight_host_tag() -> &'static str {
    flight_host_tag_of(flight_host_on())
}
fn flight_host_tag_of(on: bool) -> &'static str {
    if on { "" } else { " flight-host-off" }
}
pub(crate) fn render_instance(program: Arc<EffectProgram>, sim: InstanceConfig, probe: bool) -> std::result::Result<EffectInstance, pvm::runtime::RuntimeError> {
    if program.reference_stubs.as_slice() == ["view.axisSide_int_SceneCtx"] && program.probe_host_functions.is_empty() {
        EffectInstance::new_with_render_view(program, sim)
    } else if probe {
        EffectInstance::new_probe_host(program, sim, cast_probe_host())
    } else {
        EffectInstance::new(program, sim)
    }
}

fn capture_instance(program: Arc<EffectProgram>, sim: InstanceConfig) -> std::result::Result<EffectInstance, pvm::runtime::RuntimeError> {
    let probe = !program.probe_host_functions.is_empty();
    render_instance(program, sim, probe)
}

pub fn flight_instance(program: Arc<EffectProgram>, sim: InstanceConfig) -> std::result::Result<EffectInstance, String> {
    let probe = !program.probe_host_functions.is_empty() && flight_host_on();
    render_instance(program, sim, probe).map_err(|e| format!("{e:?}"))
}
impl EffectSimulation for EffectFlight {
    fn instance(&self, program: Arc<EffectProgram>) -> std::result::Result<EffectInstance, String> {
        // probe_host programs (the lightning Skeleton Mage wrist) were refused here.
        flight_instance(program, self.sim.clone())
    }
    fn before_frame(&self, inst: &mut EffectInstance, frame: usize) {
        let t = frame as f32 / 60.0;
        let range = self.range_s.unwrap_or(f32::INFINITY);
        inst.set_owner_velocity(if t < range { self.velocity } else { [0.0; 3] });
        let s = t.min(range);
        inst.set_owner_pose(self.velocity.map(|c| c * s), self.q);
    }
    fn label(&self) -> String {
        format!("flight velocity {:?} heading {:?} range {:?} s, sim {:?}", self.velocity, self.q, self.range_s, self.sim)
    }
    fn complete_label(&self) -> bool {
        true // Every field is in the label; the probe_host profile follows flight_host_tag (entry parameters)
    }
    fn reseeded(&self, root_word: u32) -> Option<SimulationHost> {
        let sim = InstanceConfig { seed: pvm::SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(SimulationHost(Arc::new(Self { sim, ..self.clone() })))
    }
}
/// An attachment that follows a pose track the way cast drives a `EffectMotion` whose
/// speed is zero (map_cows companion wrists `Follow`): before tick `frame` the owner velocity is zero and the
/// owner pose is `poses[frame]` (translation relative to the track's first pose, rotation x, y, z, w); after the
/// track the last pose holds (no jump). The caller derives the poses from installed data ([`follow_poses`]);
/// this host authors no motion. Instances are built like [`EffectFlight`] ([`flight_instance`]).
#[derive(Clone, Debug)]
pub struct FollowTrack {
    pub sim: InstanceConfig,
    pub poses: Arc<[([f32; 3], [f32; 4])]>,
    /// The source of the poses (entity, bone, clips, sampling); part of [`EffectSimulation::label`].
    pub source: String,
}
impl FollowTrack {
    /// SHA-256 (hex, 16 digits) of the pose words, so the label names the exact track.
    pub fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        for (t, q) in self.poses.iter() {
            for w in t.iter().chain(q) {
                h.update(w.to_bits().to_le_bytes());
            }
        }
        h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
    }
}
impl EffectSimulation for FollowTrack {
    fn instance(&self, program: Arc<EffectProgram>) -> std::result::Result<EffectInstance, String> {
        flight_instance(program, self.sim.clone())
    }
    fn before_frame(&self, inst: &mut EffectInstance, frame: usize) {
        if let Some(&(t, q)) = self.poses.get(frame).or_else(|| self.poses.last()) {
            inst.set_owner_velocity([0.0; 3]);
            inst.set_owner_pose(t, q);
        }
    }
    fn label(&self) -> String {
        format!("follow {} ({} poses, sha256 {}), sim {:?}", self.source, self.poses.len(), self.digest(), self.sim)
    }
    fn complete_label(&self) -> bool {
        true // The pose words by their SHA-256 (first 64 bits), the sim, the source
    }
    fn reseeded(&self, root_word: u32) -> Option<SimulationHost> {
        let sim = InstanceConfig { seed: pvm::SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(SimulationHost(Arc::new(Self { sim, ..self.clone() })))
    }
    /// The instance configuration (derived `Debug`, every field) and every pose word. `source` only names the
    /// track and is not read by the simulation; the default `tick_frame` / `after_frame` read nothing of `self`.
    fn sim_input(&self) -> Option<Vec<u8>> {
        let mut b = format!("follow {:?} {}\n", self.sim, self.poses.len()).into_bytes();
        for (t, q) in self.poses.iter() {
            for w in t.iter().chain(q) {
                b.extend_from_slice(&w.to_bits().to_le_bytes());
            }
        }
        Some(b)
    }
}
/// The poses of [`FollowTrack`] from per-frame attachment world matrices (row-vector affine,
/// as map_cows `Pair::worlds`), exactly as companion wrists `Follow::path` / `rotation_at` feed the live
/// instance: translation = world row 3 minus the first world's, rotation = `rotation(world)` (the caller passes
/// map_cows `rotation_of`).
pub fn follow_poses(worlds: &[[f32; 16]], rotation: &dyn Fn(&[f32; 16]) -> [f32; 4]) -> Vec<([f32; 3], [f32; 4])> {
    let Some(first) = worlds.first() else { return Vec::new() };
    worlds.iter().map(|w| (std::array::from_fn(|i| w[12 + i] - first[12 + i]), rotation(w))).collect()
}
/// `D2R_WRIST_CAPACITY=0`: callers leave `capacity_hosts` empty (former records and key).
pub const WRIST_CAPACITY_ENV: &str = "D2R_WRIST_CAPACITY";
pub fn wrist_capacity_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(WRIST_CAPACITY_ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off"))
}
/// Entry parameter token of a preparer whose plans may carry `capacity_hosts` (empty when off). The poses
/// derive from installed files and code only, so the rule token names the identity.
pub fn wrist_capacity_params() -> &'static str {
    if wrist_capacity_on() { " wrist-capacity" } else { "" }
}
/// The cast entry token of the raised-mage wrist pose-track generation
/// (`map_cows::companions::wrist_tracks_params`; empty for entries without those plans or hosts). The
/// rule token above does not change when the producer's track set does.
#[cfg(feature = "map-viewer")]
pub fn wrist_tracks_params() -> String {
    crate::map_cows::companions::wrist_tracks_params()
}
/// Without map-viewer the cast pack has no companion plans (`map_monster_missile` chains them only there).
#[cfg(not(feature = "map-viewer"))]
pub fn wrist_tracks_params() -> String {
    String::new()
}

/// Entry-key tokens of the process-wide switches that change what [`pack_with`] writes for
/// every spec (program decode and simulation) and that no preparer named. Each token is derived from the value
/// the pack actually uses, the reader's own `OnceLock` accessor (the first read of the process), not a fresh
/// environment read. Empty in the default configuration, so default keys stay byte-identical; a non-default value
/// gets its own entry instead of replaying packs made under the other value.
/// - `D2R_SHAPE_V29=1`: Shape samplers decoded in the previous v29 reference order (`pvm::asset`).
/// - `D2R_PVM_UPDATE_CONTEXT=all`: every new instance starts with `UpdateContext::Update` (`pvm::runtime`).
///
/// Not a token: `D2R_PVM_SAMPLER` (read by `EffectProgram::bind` on every bind). It only chooses how a call
/// finds its sampler. On, `build_layer` stores the index of the first layer sampler named by the call's object
/// binding. Off, `funcs::target_sampler` searches the same name in the same list at run time. The list is final
/// before the indices are stored (only the Shape `y_up` flag changes afterwards), so both give the same sampler
/// and the same pack bytes for every consumer (source reading; CPU check `sampler_index_names_the_runtime_sampler`).
pub fn pvm_params() -> String {
    PackSwitches::from_env().pvm_params()
}

/// SoftParticles ribbon records select the SOFT_PARTICLES=1 ribbon pair and carry
/// `source-soft11.d12` (the original binder reads SoftnessDistance for every SoftParticles renderer).
/// ON unless `D2R_SOFT_RIBBON=0` (former hard ribbon pair). Read once per process.
pub fn soft_ribbon_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| soft_ribbon_from(std::env::var(SOFT_RIBBON_ENV).ok().as_deref()))
}
/// The switch of [`soft_ribbon_on`].
pub const SOFT_RIBBON_ENV: &str = "D2R_SOFT_RIBBON";
/// The decision of [`soft_ribbon_on`] for a [`SOFT_RIBBON_ENV`] value (`None` = unset).
pub fn soft_ribbon_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

/// Systemically omit all unbound `vfx/materials/Diablo_Liquid.pkma` renderers
/// (which otherwise fall back to the retained Uber binding with `White.texture` and draw opaque white stripes on
/// monster bloodsprays like `vfx_fallen_bloodspray.particles` and Health/Mana Shrine splashes). Off: `D2R_OMIT_UNBOUND_LIQUID=0`.
pub fn omit_unbound_liquid_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| omit_unbound_liquid_from(std::env::var(OMIT_UNBOUND_LIQUID_ENV).ok().as_deref()))
}
/// The switch of [`omit_unbound_liquid_on`].
pub const OMIT_UNBOUND_LIQUID_ENV: &str = "D2R_OMIT_UNBOUND_LIQUID";
/// The decision of [`omit_unbound_liquid_on`] for a [`OMIT_UNBOUND_LIQUID_ENV`] value (`None` = unset).
pub fn omit_unbound_liquid_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

/// The original material family of stencil mask meshes.
pub const STENCIL_MESH_FAMILY: &str = "vfx/materials/Diablo_Stencil_Mesh.pkma";
/// The program whose stencil renderer was omitted before [`omit_stencil_mesh_on`] (kept when the switch is off).
const STENCIL_ERUPTION_CRACK: &str = "data/hd/vfx/particles/missiles/expansion_eruption_crack/vfx_expansion_eruption_crack.particles";
/// Omit every `Diablo_Stencil_Mesh.pkma` renderer. The original material factory builds a separate stencil
/// material class for that family (not the Uber material); the pack has no stencil material, so the renderer fell back to
/// the Uber binding with `White.texture` and drew its mask mesh as an opaque white shape (Sand Maggot burrow disc,
/// Nihlathak death crack splotch). The stencil this material writes and the draws that read it are UNRESOLVED.
/// Off: `D2R_OMIT_STENCIL_MESH=0` (only the Eruption crack missile omits it, as before).
pub fn omit_stencil_mesh_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| omit_stencil_mesh_from(std::env::var(OMIT_STENCIL_MESH_ENV).ok().as_deref()))
}
/// The switch of [`omit_stencil_mesh_on`].
pub const OMIT_STENCIL_MESH_ENV: &str = "D2R_OMIT_STENCIL_MESH";
/// The decision of [`omit_stencil_mesh_on`] for a [`OMIT_STENCIL_MESH_ENV`] value (`None` = unset).
pub fn omit_stencil_mesh_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}
/// True when the renderer of `feature_set` in program `source` is omitted as a stencil mask mesh.
pub fn omits_stencil_mesh(feature_set: &str, source: &str, on: bool) -> bool {
    feature_set.eq_ignore_ascii_case(STENCIL_MESH_FAMILY) && (on || source.eq_ignore_ascii_case(STENCIL_ERUPTION_CRACK))
}

/// The original material family of liquid ribbons.
pub const LIQUID_RIBBON_FAMILY: &str = "vfx/materials/Diablo_Liquid_Ribbon.pkma";
/// Omit every `Diablo_Liquid_Ribbon.pkma` renderer. Its textures are the `Liquid.*` slots (base, mask, normal map), which
/// the Uber binding does not read: like an unbound `Diablo_Liquid.pkma` renderer it drew as a white ribbon sheet
/// (Nihlathak death "Blood stringy"). The original liquid ribbon draw is UNRESOLVED.
/// Off: `D2R_OMIT_LIQUID_RIBBON=0`.
pub fn omit_liquid_ribbon_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| omit_liquid_ribbon_from(std::env::var(OMIT_LIQUID_RIBBON_ENV).ok().as_deref()))
}
/// The switch of [`omit_liquid_ribbon_on`].
pub const OMIT_LIQUID_RIBBON_ENV: &str = "D2R_OMIT_LIQUID_RIBBON";
/// The decision of [`omit_liquid_ribbon_on`] for a [`OMIT_LIQUID_RIBBON_ENV`] value (`None` = unset).
pub fn omit_liquid_ribbon_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

/// The PopcornFX default billboard material family.
pub const DEFAULT_BILLBOARD_FAMILY: &str = "vfx/Library/PopcornFXCore/Materials/Default_Billboard.pkma";
/// The poison hit program whose Default_Billboard flash was omitted first.
const POISON_HIT: &str = "data/hd/vfx/particles/overlays/common/poisonhit/fx_poison_hit.particles";
/// The shards of a burst potion: their `sphere` layer is a marker with the debug texture.
pub const POTION_SHARDS: &str = "data/hd/vfx/particles/missiles/potion_explode_debris_01/vfx_potion_explode_debris_01.particles";
/// ancients-fx 1211: the Ancients' statue depetrify program (`curly/larry/moe` `_special0` SpawnVFX).
pub const DEPETRIFY: &str = "data/hd/vfx/particles/character/enemy/ancientbarb1/fx_ancientbarb_depetrify_anyaver.particles";
/// ancients-fx 1211: omit the depetrify program's `Glow` renderer (Default_Billboard with SoftParticles and
/// `Diffuse.DiffuseMap` = `T_FX_ParaboloidGradient_Padded.texture`). It is outside the prepared Default sets
/// (`default_pair0_props`: SoftParticles on), so it fell back to the Uber binding, which does not read the diffuse
/// map: GPU r1 (ancients-fx) drew it as a large opaque white square around each awakening statue. The original
/// Default_Billboard SoftParticles draw is UNRESOLVED; the program's other layers stay.
/// Off: `D2R_OMIT_DEPETRIFY_GLOW=0`.
pub fn omit_depetrify_glow_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(OMIT_DEPETRIFY_GLOW_ENV).map_or(true, |v| v.trim() != "0"))
}
/// The switch of [`omit_depetrify_glow_on`].
pub const OMIT_DEPETRIFY_GLOW_ENV: &str = "D2R_OMIT_DEPETRIFY_GLOW";
/// True when the Default_Billboard renderer of `feature_set` in program `source` is omitted as an unported flash that
/// draws a solid square on the Uber binding (fx_poison_hit; the depetrify glow of either depetrify program while
/// `depetrify` is on). ancients-bloom 1212: the colossal copy [`COLOSSAL_DEPETRIFY`] follows the same rule.
pub fn omits_unported_default_billboard(feature_set: &str, source: &str, depetrify: bool) -> bool {
    feature_set == DEFAULT_BILLBOARD_FAMILY
        && (source.eq_ignore_ascii_case(POISON_HIT) || source.eq_ignore_ascii_case(POTION_SHARDS) || depetrify && depetrify_program(source))
}

/// ancients-bloom 1212: the colossal statue's copy of the depetrify program (same Default_Billboard `Glow`).
pub const COLOSSAL_DEPETRIFY: &str = "data/hd/vfx/particles/character/enemy/colossal1/fx_colossal_depetrify_anyaver.particles";
/// ancients-bloom 1212: the original Default PS of the mode-0 default pair with SOFT_PARTICLES=1. `ps_popcorn_default_p`
/// symbols (installed package, SYM order): DRAW_MODE x3, UV_MODE x3, ALPHA_REMAP x2, POPCORN_LIGHTING x2, COLORS x2,
/// SOFT_PARTICLES x2 (multiplier 72), POPCORN_ADDITIVE x2. #181 = DRAW_MODE 1, COLORS 1, POPCORN_ADDITIVE 1; #253 =
/// #181 + 72 is the same request with SOFT_PARTICLES=1. Its soft term reads t38 / s3 (linear scene depth), CB3[0].zw
/// (viewport reciprocals), CB10[53] (depth encoding), CB4[5].y (1 / SoftnessDistance) and TEXCOORD4.z, which
/// `vs_popcorn_default_v` #37 writes as the view-space position: the interface of the soft Uber PS that the 887
/// runtime already binds for every `source-soft11.d12` record (CPU test `installed_default_soft_ps_is_the_soft_sibling`).
pub const DEFAULT_SOFT_PS: u32 = 253;
/// The hard default pair PS (restore_birth / orb).
pub const DEFAULT_PS: u32 = 181;
/// The `ps_popcorn_default_p` permutation of a default-pair record: [`DEFAULT_SOFT_PS`] when the renderer has
/// SoftParticles (only admitted under [`default_soft_pair`]), else [`DEFAULT_PS`].
pub fn default_pair_ps(soft: bool) -> u32 {
    if soft { DEFAULT_SOFT_PS } else { DEFAULT_PS }
}
/// ancients-bloom 1212: the depetrify programs (Arreat Summit statues and the colossal copy).
pub fn depetrify_program(source: &str) -> bool {
    source.eq_ignore_ascii_case(DEPETRIFY) || source.eq_ignore_ascii_case(COLOSSAL_DEPETRIFY)
}
/// ancients-bloom 1212: the depetrify `Glow` (mode-0 Default_Billboard, SoftParticles, own diffuse map
/// `T_FX_ParaboloidGradient_Padded`) draws with the original default pair VS37 / soft PS instead of being omitted.
/// ON unless `D2R_DEFAULT_SOFT_GLOW=0` (then the former omission). Read once per process.
pub fn default_soft_glow_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| default_soft_glow_from(std::env::var(DEFAULT_SOFT_GLOW_ENV).ok().as_deref()))
}
/// The switch of [`default_soft_glow_on`].
pub const DEFAULT_SOFT_GLOW_ENV: &str = "D2R_DEFAULT_SOFT_GLOW";
/// The decision of [`default_soft_glow_on`] for a [`DEFAULT_SOFT_GLOW_ENV`] value (`None` = unset).
pub fn default_soft_glow_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}
/// The burst of the `frozenorbexplode` missile row: its `Glow` and `flash_Center` drew as white squares on the Uber binding.
pub const ORB_BURST: &str = "data/hd/vfx/particles/missiles/ice_icefrozenorbexplode/fx_ice_frozenorbexplode.particles";
/// ancients-bloom 1212: programs whose mode-0 Default_Billboard renderers take the default pair with SoftParticles
/// admitted (scope: the depetrify programs and the orb burst, while `on`).
pub fn default_soft_pair(source: &str, on: bool) -> bool {
    on && (depetrify_program(source) || source.eq_ignore_ascii_case(ORB_BURST))
}
/// ancients-bloom 1212: the omission of the unported Default_Billboard renderer `props` of `feature_set` in `source`
/// under the process switches; `pair_mode0` = [`PackOptions::default_billboard_mode0`] of the pack.
fn omits_default_billboard(feature_set: &str, source: &str, props: &RendererProperties, pair_mode0: bool) -> bool {
    omits_default_billboard_from(feature_set, source, props, omit_depetrify_glow_on(), pair_mode0 && default_soft_glow_on())
}
/// The decision of [`omits_default_billboard`]: the depetrify Glow is omitted when `omit` is on and the soft
/// default pair does not take it (`soft_pair` off: switch off or a pack without the mode-0 default pair; or a renderer
/// outside the soft orb set), so the Glow never falls back to the white Uber square.
fn omits_default_billboard_from(feature_set: &str, source: &str, props: &RendererProperties, omit: bool, soft_pair: bool) -> bool {
    if !omits_unported_default_billboard(feature_set, source, omit) {
        return false;
    }
    let paired = default_soft_pair(source, soft_pair)
        && props.num("General.BillboardingMode") == 0
        && props.num("GeometryRibbon") == 0
        && default_pair0_props(props, true).is_ok();
    !paired
}

/// Preserve original multi-level BC3/BC4 `.texture` mip chains for particle renderers
/// whose PopcornFX material sets `EnableMipBiasing` (e.g. Amazon `InnerSight_overlay.particles`), instead of decoding
/// them into single-mip PNGs that alias into jagged edges under minification. Off: `D2R_PARTICLE_NATIVE_MIPS=0`.
pub fn native_mips_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| native_mips_from(std::env::var(NATIVE_MIPS_ENV).ok().as_deref()))
}
/// The switch of [`native_mips_on`].
pub const NATIVE_MIPS_ENV: &str = "D2R_PARTICLE_NATIVE_MIPS";
/// The decision of [`native_mips_on`] for a [`NATIVE_MIPS_ENV`] value (`None` = unset).
pub fn native_mips_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

/// Entry-key tokens of default-ON changes of the pack bytes of every [`pack_with`]
/// preparer: the native-parity procedural vector field (`turb-native`, `D2R_TURB_NATIVE=0` off), the
/// soft ribbon pair (`soft-ribbon`, `D2R_SOFT_RIBBON=0` off), lit Necro/Druid/Sand Maggot meshes (`lit-mesh-maggot`),
/// systemic unbound `Diablo_Liquid.pkma` omission (`omit-liq`), native BC3/BC4 mip chains (`nat-mips`), the
/// stencil mask mesh omission (`omit-stencil`), the liquid ribbon omission (`omit-liqrib`) and the Default
/// Mesh `DiffuseColor0` binding (`dmesh-color0`).
pub fn pack_rev_tag() -> String {
    PackSwitches::from_env().pack_rev_tag() + &pack_drop_tag()
}

/// Diagnostic layer isolation for GPU comparisons of packed effects (cast, monster clip and other pack entries):
/// `D2R_PACK_DROP_LAYERS=<program name part>:<layer>,<layer>` leaves those layers of the matching programs out of
/// the pack. Unset: nothing is dropped and the pack token is unchanged; set, [`pack_rev_tag`] names it.
pub const PACK_DROP_LAYERS_ENV: &str = "D2R_PACK_DROP_LAYERS";

fn pack_drop_spec() -> Option<&'static str> {
    static SPEC: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    SPEC.get_or_init(|| std::env::var(PACK_DROP_LAYERS_ENV).ok().filter(|v| !v.trim().is_empty())).as_deref()
}

/// The pack token of [`PACK_DROP_LAYERS_ENV`] (empty when unset).
pub fn pack_drop_tag() -> String {
    pack_drop_spec().map_or(String::new(), |v| format!(" drop[{}]", v.trim()))
}

fn pack_drops_layer(source: &str, li: usize) -> bool {
    pack_drop_spec().is_some_and(|v| direct::drop_layers_from(v, source, li))
}

/// The pack-time switch tokens of a preparer that calls [`pack_with`] outside the cast entry
/// (Bestiary packages), with the same tokens and effective values the cast entry names in `CastSorc::params`:
/// the typed-int carrier (`D2R_TYPED_INT`), the Atlas ribbon pair (`D2R_RIBBON_ATLAS`), the EffectFlight /
/// FollowTrack probe_host profile ([`flight_host_tag`]) and [`pvm_params`]. Empty by default. The Shape
/// frame tag (`shape_frame_tag`) is not included: a caller appends it itself, as the cast entry does.
pub fn pack_params() -> String {
    PackSwitches::from_env().pack_params()
}

/// The switch values behind the shared pack tokens ([`pvm_params`], [`pack_rev_tag`],
/// [`pack_params`]). [`PackSwitches::from_env`] takes the values the pack uses (each reader's own accessor,
/// so the `OnceLock` readers give the first read of the process); [`PackSwitches::from_vars`] decides them from
/// a variable lookup with the readers' own decision functions, so a configuration (the default one: every variable
/// unset) can be named without the process environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackSwitches {
    pub shape_v29: bool,
    pub update_context: bool,
    pub typed_int: bool,
    pub atlas: bool,
    pub flight_host: bool,
    pub turb_native: bool,
    pub soft_ribbon: bool,
    pub necro_lit_mesh: bool,
    pub omit_liquid: bool,
    pub native_mips: bool,
    pub omit_stencil: bool,
    pub omit_liquid_ribbon: bool,
    pub dmesh_color0: bool,
    pub uber_mesh_fresnel: bool,
}
impl PackSwitches {
    /// The variables of the switches, in field order.
    pub const ENVS: [&'static str; 14] = [
        d2r_particles::pvm::asset::SHAPE_V29_ENV,
        d2r_particles::pvm::UpdateContext::ENV,
        d2r_particles::pvm::typed_integer_events::ENV,
        crate::map_particles::atlasribbon::ENV,
        FLIGHT_HOST_ENV,
        d2r_particles::pvm::turbulence::NATIVE_ENV,
        SOFT_RIBBON_ENV,
        crate::map_particles::default_mesh::NECRO_LIT_MESH_ENV,
        OMIT_UNBOUND_LIQUID_ENV,
        NATIVE_MIPS_ENV,
        OMIT_STENCIL_MESH_ENV,
        OMIT_LIQUID_RIBBON_ENV,
        crate::map_particles::default_mesh::VERTEX_ALPHA_ENV,
        UBER_MESH_FRESNEL_ENV,
    ];
    /// The values the pack uses in this process.
    pub fn from_env() -> Self {
        Self {
            shape_v29: d2r_particles::pvm::asset::shape_v29(),
            update_context: d2r_particles::pvm::UpdateContext::env_default() != d2r_particles::pvm::UpdateContext::Off,
            typed_int: d2r_particles::pvm::typed_integer_events::on(),
            atlas: crate::map_particles::atlasribbon::atlas_on(),
            flight_host: flight_host_on(),
            turb_native: d2r_particles::pvm::turbulence::native_on(),
            soft_ribbon: soft_ribbon_on(),
            necro_lit_mesh: crate::map_particles::default_mesh::necro_lit_mesh_on(),
            omit_liquid: omit_unbound_liquid_on(),
            native_mips: native_mips_on(),
            omit_stencil: omit_stencil_mesh_on(),
            omit_liquid_ribbon: omit_liquid_ribbon_on(),
            dmesh_color0: crate::map_particles::default_mesh::vertex_alpha_on(),
            uber_mesh_fresnel: uber_mesh_fresnel_on(),
        }
    }
    /// The values the readers decide when `var(name)` gives each variable (`None` = unset).
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Self {
        let [shape, update, typed, atlas, flight, turb, soft, necro, liq, mips, stencil, liqrib, color0, fresnel] = Self::ENVS.map(|name| var(name));
        Self {
            shape_v29: d2r_particles::pvm::asset::shape_v29_from(shape.as_deref()),
            update_context: d2r_particles::pvm::UpdateContext::from_var(update.as_deref()) != d2r_particles::pvm::UpdateContext::Off,
            typed_int: d2r_particles::pvm::typed_integer_events::on_from(typed.as_deref()),
            atlas: crate::map_particles::atlasribbon::atlas_from(atlas.as_deref()),
            flight_host: flight_host_from(flight.as_deref()),
            turb_native: d2r_particles::pvm::turbulence::native_from(turb.as_deref()),
            soft_ribbon: soft_ribbon_from(soft.as_deref()),
            necro_lit_mesh: crate::map_particles::default_mesh::necro_lit_mesh_from(necro.as_deref()),
            omit_liquid: omit_unbound_liquid_from(liq.as_deref()),
            native_mips: native_mips_from(mips.as_deref()),
            omit_stencil: omit_stencil_mesh_from(stencil.as_deref()),
            omit_liquid_ribbon: omit_liquid_ribbon_from(liqrib.as_deref()),
            dmesh_color0: crate::map_particles::default_mesh::vertex_alpha_from(color0.as_deref()),
            uber_mesh_fresnel: uber_mesh_fresnel_from(fresnel.as_deref()),
        }
    }
    /// The default configuration: every switch variable unset.
    pub fn defaults() -> Self {
        Self::from_vars(|_| None)
    }
    /// [`pvm_params`] of these values.
    pub fn pvm_params(&self) -> String {
        let mut s = String::new();
        if self.shape_v29 {
            s.push_str(" shape-v29");
        }
        if self.update_context {
            s.push_str(" update-context-all");
        }
        s
    }
    /// [`flight_host_tag`] of these values.
    pub fn flight_tag(&self) -> &'static str {
        flight_host_tag_of(self.flight_host)
    }
    /// [`pack_rev_tag`] of these values.
    pub fn pack_rev_tag(&self) -> String {
        let turb = if self.turb_native { " turb-native" } else { "" };
        let soft = if self.soft_ribbon { " soft-ribbon" } else { "" };
        let necro = if self.necro_lit_mesh { " lit-mesh-maggot" } else { "" };
        let liq = if self.omit_liquid { " omit-liq" } else { "" };
        let mips = if self.native_mips { " nat-mips" } else { "" };
        let stencil = if self.omit_stencil { " omit-stencil" } else { "" };
        let liqrib = if self.omit_liquid_ribbon { " omit-liqrib" } else { "" };
        let color0 = if self.dmesh_color0 { " dmesh-color0" } else { "" };
        // Whole-pack hits bypass the per-effect reuse signature. Both keys
        // must account for changes to material constants and shader inputs.
        let fresnel = if self.uber_mesh_fresnel { UBER_MESH_FRESNEL_TAG } else { "" };
        format!("{turb}{soft}{necro}{liq}{mips}{stencil}{liqrib}{color0} render-host-v1 uber-normal-v1 {SOFT_DEPTH_REV}{fresnel}")
    }
    /// [`pack_params`] of these values.
    pub fn pack_params(&self) -> String {
        let typed = if self.typed_int { "" } else { " typedint-off" };
        let atlas = if self.atlas { "" } else { " atlas-off" };
        format!("{typed}{atlas}{}{}{}", self.flight_tag(), self.pvm_params(), self.pack_rev_tag())
    }
}

/// Shared handle of a [`EffectSimulation`].
#[derive(Clone)]
pub struct SimulationHost(pub Arc<dyn EffectSimulation>);
impl std::fmt::Debug for SimulationHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Host({})", self.0.label())
    }
}

/// prep packaging rules of the 149/168 skull chain (every field off = `pack`).
#[derive(Clone, Debug, Default)]
pub struct PackOptions {
    /// Use the original Uber material writer's 0/1 Fresnel Boolean words.
    pub uber_fresnel_bools: bool,
    /// Keep a program's explicit raw-material comparison independent of the global switch.
    pub raw_uber_mesh_fresnel: bool,
    /// druid softbb: an unlit SoftParticles plain billboard selects its billboard-source pair with
    /// SOFT_PARTICLES=1 (the original binder reads SoftnessDistance for every SoftParticles renderer), as the fastlit
    /// branch and the soft ribbons do. A soft pair the uber set cannot select keeps the hard pair (pack note).
    pub soft_billboards: bool,
    /// Admit screen-aligned Uber atlas renderers with a resolved normal map
    /// independently of other, potentially unsupported lit layers in a cast.
    pub normal_mapped_atlas: bool,
    /// The original animated-model owner already supplied an entity model.
    pub context_mesh_override: bool,
    /// Caller simulation instead of `EffectInstance::new(program, spec.sim)`.
    pub host: Option<SimulationHost>,
    /// restore_birth.py: `Default_Billboard.pkma` quads in billboarding mode 2 with the asserted property
    /// set (Diffuse + MonsterFade, white debug diffuse, no Lit/LegacyLit/SoftParticles/Atlas/AlphaRemap/
    /// Emissive/TransformUVs) get the original default pair (#37/#181) in mesh-preview.d12 and
    /// billboard-source.d12, material[1] = 1, material[28] = 0, additive, per-frame axis-camera.d12 and the
    /// Diffuse.Color / MonsterFade.Fade sample fields. Other mode-2 quads stay refused.
    pub default_billboard_mode2: bool,
    /// shrinepair: `Default_Billboard.pkma` quads in billboarding mode 0 whose
    /// properties match the orb Default set (Diffuse + MonsterFade, Transparent.Type 0, no Lit/LegacyLit/
    /// SoftParticles/Atlas/AlphaRemap/Emissive/TransformUVs/FlipUVs/EnableSize2D) get the same original default pair
    /// (#37/#181) with the renderer's own `Diffuse.DiffuseMap` at t10 (Default
    /// resource t10/s0), the per-frame screen-aligned.d12 basis and the Diffuse.Color / MonsterFade.Fade sample
    /// fields. Without it these quads keep the Uber binding, which has no Diffuse slot: every texture slot white and the
    /// quad draws as a white square. A mode-0 Default quad outside the set keeps that former binding (pack note).
    pub default_billboard_mode0: bool,
    /// camp native billboarder (modes 2/3, checked against 336 reference cases): quads in billboarding mode 2 (AxisAligned) or 3
    /// on any feature set get the per-frame Axis0 (`axis-camera.d12`) and the record file `billboard-mode.d12`
    /// (D2BMOD01, u32 mode); `map_particles::export_frame_at` expands them with the original equations from
    /// the current eye. Mode 1 (ViewposAligned, same evidence) gets the per-frame Rotation input
    /// (`screen-aligned.d12`) and `billboard-mode.d12` = 1 instead; lit mode-1 quads stay refused (their bent
    /// normals are not ported).
    /// capsule: under the same option, mode-4 (Capsule) quads of a spec that does not set
    /// `withhold_capsule_quads` pack the 6-vertex capsule template ([`capsule_part`]) with the per-frame
    /// Axis0 and `billboard-mode.d12` = 4; `export_frame_at` builds the rows [Axis0 | side | up | P] from the
    /// current eye (`map_particles::capsule`). FastLit/FullLit capsules pack unlit (noted): the lit
    /// variant has no capsule normals.
    pub axial_quads: bool,
    /// finalize_birth.py: meshes whose vertex type declares `DiffuseColor0` get `vertex-colors.d12`
    /// (D2VCOL01, count, f32 RGBA = u8/255 per vertex) and the VERTEX_ALPHA=1 VS.
    pub painted_meshes: bool,
    /// finalize/restore_birth.py: `Diablo_Standard_Mesh.pkma` records (no original Standard material
    /// adapter) are packaged (part, folder, effect.json record) but not drawn: absent from effect.d12,
    /// listed in effect.json `omittedUnsupported149`.
    pub omit_standard_mesh: bool,
    /// soft_birth.py: `source-soft11.d12` on every soft non-ribbon record (meshes too), not only quads.
    pub soft_all_records: bool,
    /// Original cinematic FastLit Uber billboards and their source normal streams.
    pub cinematic_fastlit_billboards: bool,
    /// Tools/standard_mesh_material.py `bind_default_meshes` (map_particles::default_mesh):
    /// `Diablo_Default_Mesh.pkma` mesh records get the original vs_popcorn_mesh_v / ps_popcorn_mesh_p pair, the
    /// source textures, `standard-mesh.d12` and alphaBinding `default-mesh-source-fields-v1` instead of the retained
    /// beta Uber binding. Records outside the adapter's coverage keep the beta binding (note).
    pub default_mesh_adapter: bool,
    /// Preserve the authored lit mesh and original texture views for DiabPrison in the Bestiary.
    pub prison_debris_surface: bool,
    /// Admit the source-backed Bestiary detonation subset. Other consumers keep their own profiles.
    pub bestiary_detonation: bool,
    /// Omit `Diablo_Liquid.pkma` renderers. The pack has no original liquid
    /// receiver (vs_popcorn_liquid_v / ps_popcorn_liquid_*). Without one, the retained Uber binding draws the
    /// liquid with white base, mask and speckle slots, which shows as opaque white quads. Same reason as the
    /// Bestiary detonation of this program.
    pub omit_liquid: bool,
    /// With `omit_liquid`, a program whose only renderers are liquid still packs (zero
    /// records): the cast liquid receiver draws it from the live instance (cast entry only).
    pub liquid_receiver: bool,
    /// When set, a program whose only renderers are `Diablo_Decal.pkma` still binds directly with
    /// zero template records so the world terrain decal receiver (`cast_decals`) draws its live samples.
    pub decal_receiver: bool,
    /// When set, a program whose only renderers are non-decal `GeometryLight` still binds with zero template records for the cast light path.
    pub light_receiver: bool,
    /// Reserve whole storage classes for camera-dependent ribbon joins. The
    /// recorded and live source rows still decide which slots draw.
    pub ribbon_slots_power_of_two: bool,
    /// A ribbon renderer also takes slots from the
    /// [`PackOptions::capacity_hosts`] runs: their most live points of its layer minus one, the joined pairs of one
    /// chain (an upper bound: pairs = points - chains). The source ribbon draws every joined live pair; the slot count
    /// is this pack's storage rule (AUTHORED). Off: ribbons keep their pack-flight slots (wristcap rule).
    pub capacity_ribbons: bool,
    /// The capture runs
    /// one seed (the spec's), so a layer that the program picks per instance from a random draw (Fire Wall:
    /// tall flame layer 4 or layer 5) got records only for the variant of that seed, and live instances that
    /// picked the other one drew nothing. With n > 0: slot 0 of every non-ribbon renderer is recorded (static
    /// floor) and the slot counts come from at least n native root words (see [`variant_slots`]; sampling
    /// needs [`EffectSimulation::reseeded`] or no host). 0 = off (former records).
    pub variant_seeds: u32,
    /// Further simulations of the same program whose per-layer most-live counts raise
    /// the non-ribbon slot counts, e.g. [`FollowTrack`] replaying an attachment's pose track derived from installed
    /// animation (the capture and its samples stay the `host` simulation). Each host runs as given and, when it has
    /// [`EffectSimulation::reseeded`], under the native root words the `variant_seeds` sampling ran. Ribbon slots are kept
    /// (their moving-owner peak is a pack note only). Empty = former records. See [`capacity_slots`].
    pub capacity_hosts: Vec<SimulationHost>,
    /// When `omit_standard_mesh` is set, still admit `Diablo_Standard_Mesh.pkma`
    /// mesh renderers whose GR2 `.model` defines a `StandardMaterial` with an installed `AlbedoTexture`
    /// (e.g. Hellforge `smithhole/torso_lod0.model` -> `evilhole1_alb.texture`), binding that source albedo
    /// into slot 0 instead of omitting the renderer into a 0-draw pack.
    pub standard_mesh_albedo: bool,
}

/// Per-job content signature over every field of [`EffectSpec`] and [`PackOptions`].
/// Returns `None` if `host` or any `capacity_hosts` does not declare [`EffectSimulation::complete_label`]
/// (such jobs are always packed fresh). Exhaustive destructuring ensures any new field must be hashed.
pub fn job_sig(spec: &EffectSpec, opt: &PackOptions) -> Option<String> {
    job_sig_with_fresnel(spec, opt, uber_mesh_fresnel_on())
}

fn job_sig_with_fresnel(spec: &EffectSpec, opt: &PackOptions, fresnel: bool) -> Option<String> {
    use sha2::{Digest, Sha256};
    let EffectSpec {
        key,
        source,
        frames,
        sim,
        soft_ps,
        atlas_screen_aligned,
        lit,
        withhold_capsule_quads,
    } = spec;
    let PackOptions {
        uber_fresnel_bools,
        raw_uber_mesh_fresnel,
        soft_billboards,
        normal_mapped_atlas,
        context_mesh_override,
        host,
        default_billboard_mode2,
        default_billboard_mode0,
        axial_quads,
        painted_meshes,
        omit_standard_mesh,
        soft_all_records,
        cinematic_fastlit_billboards,
        default_mesh_adapter,
        prison_debris_surface,
        bestiary_detonation,
        omit_liquid,
        standard_mesh_albedo,
        ribbon_slots_power_of_two,
        capacity_ribbons,
        variant_seeds,
        capacity_hosts,
        // The liquid-only admission below (`|| omitted_liquid`) already covers the receiver.
        liquid_receiver: _,
        decal_receiver: _,
        light_receiver: _,
    } = opt;
    if host.as_ref().is_some_and(|h| !h.0.complete_label()) {
        return None;
    }
    if capacity_hosts.iter().any(|h| !h.0.complete_label()) {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"pack862-job-sig1204/v1\n");
    let mut field = |tag: &str, val: &str| {
        h.update(tag.as_bytes());
        h.update(b"=");
        h.update((val.len() as u64).to_le_bytes());
        h.update(val.as_bytes());
        h.update(b"\n");
    };
    if *lit || *normal_mapped_atlas {
        field("uber_normal_binding", if *normal_mapped_atlas { "atlas" } else { "1" });
    }
    field("soft_depth", SOFT_DEPTH_REV);
    if fresnel && !*uber_fresnel_bools && !*raw_uber_mesh_fresnel {
        // Explicit raw and normalized requests retain their original job signatures.
        field("uber_mesh_fresnel", UBER_MESH_FRESNEL_TAG);
    }
    field("key", key);
    field("source", &source.to_ascii_lowercase());
    field("frames", &frames.to_string());
    field("sim", &format!("{sim:?}"));
    field("spec_bools", &format!("{soft_ps},{atlas_screen_aligned},{lit},{withhold_capsule_quads}"));
    field(
        "opt_bools",
        &format!(
            "{uber_fresnel_bools},{soft_billboards},{context_mesh_override},{default_billboard_mode2},{default_billboard_mode0},{axial_quads},\
             {painted_meshes},{omit_standard_mesh},{soft_all_records},{cinematic_fastlit_billboards},\
             {default_mesh_adapter},{prison_debris_surface},{bestiary_detonation},{omit_liquid},{standard_mesh_albedo},\
             {ribbon_slots_power_of_two},{capacity_ribbons}"
        ),
    );
    field("variant_seeds", &variant_seeds.to_string());
    if let Some(host) = host {
        field("host", &host.0.label());
    }
    for cap in capacity_hosts {
        field("cap_host", &cap.0.label());
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Shared state of one entry's conversion (game file memo, shader resources, texture set).
pub struct Session<'i, 'a> {
    pub input: &'i Inputs<'a>,
    files: Mutex<BTreeMap<String, Arc<[u8]>>>,
    pub uber: Uber,
    pub namespace: String,
    textures: Mutex<BTreeMap<String, String>>,
    /// Shared entry-level native `.texture` containers (preserves BC3 sRGB tag 62 and lit-mesh normal/rough-metal outside cpack bundles).
    native_textures: Mutex<BTreeMap<String, String>>,
}
impl<'i, 'a> Session<'i, 'a> {
    pub fn new(input: &'i Inputs<'a>, namespace: &str) -> Result<Self> {
        let uber = Uber::new(&|rel| input.game(rel))?;
        Ok(Self { input, files: Mutex::default(), uber, namespace: namespace.into(), textures: Mutex::default(), native_textures: Mutex::default() })
    }
    pub fn game(&self, rel: &str) -> Result<Arc<[u8]>> {
        let k = rel.to_ascii_lowercase();
        if let Some(b) = lock(&self.files).get(&k) {
            self.input.note_read(&d2r_assets::prepared::game_key(&k)); // A memo hit is a read of this job too
            return Ok(b.clone());
        }
        let b = self.input.game(&k)?;
        lock(&self.files).insert(k, b.clone());
        Ok(b)
    }
    pub fn game_exists(&self, rel: &str) -> Result<bool> {
        let k = rel.to_ascii_lowercase();
        if lock(&self.files).contains_key(&k) {
            self.input.note_read(&d2r_assets::prepared::game_key(&k));
            return Ok(true);
        }
        Ok(match self.input.game_opt(&k)? {
            Some(b) => {
                lock(&self.files).insert(k, b);
                true
            }
            None => false,
        })
    }
    /// Original permutation `index` of shader family `family` (`data/hd/shaders/<family>.bin`).
    pub fn shader_at(&self, family: &str, index: u32) -> Result<(Vec<u8>, Selected)> {
        shaders::at(&self.game(&format!("data/hd/shaders/{family}.bin"))?, family, index)
    }
    /// owned_builder `texture(path)`: entry-relative PNG name (converted once per entry).
    pub fn texture(&self, path: &str) -> Result<String> {
        let lower = path.to_ascii_lowercase();
        self.input.note_job(&format!("texture:{lower}")); // The job's texture outputs
        if let Some(n) = lock(&self.textures).get(&lower) {
            return Ok(n.clone());
        }
        let name = self.texture_name(&lower);
        lock(&self.textures).insert(lower, name.clone());
        Ok(name)
    }
    /// The entry name [`Self::texture`] gives `path` (nothing registered).
    pub fn texture_name(&self, path: &str) -> String {
        format!("textures/{}/{}.png", self.namespace, &sha1_hex(path.to_ascii_lowercase().as_bytes())[..16])
    }
    /// Registers an entry-level native `.texture` container (written by [`Self::write_textures`],
    /// outside per-bundle `cpack` packs, preserving BC3 sRGB tag 62 and the full mip chain).
    pub fn native_texture_shared(&self, path: &str) -> Result<String> {
        let lower = path.to_ascii_lowercase();
        self.input.note_job(&format!("native-texture:{lower}"));
        if let Some(n) = lock(&self.native_textures).get(&lower) {
            return Ok(n.clone());
        }
        let name = format!("textures/{}/{}.texture", self.namespace, sha1_hex(lower.as_bytes()));
        lock(&self.native_textures).insert(lower, name.clone());
        Ok(name)
    }
    /// True when `path` is a multi-mip BC3/BC4 `.texture` supported by
    /// `particle_gpu::native_material_image` (`DXGI` 77/78 BC3 RGBA or 80 BC4 R — matching `texture::decode`'s `(r,0,0,255)`).
    fn supports_native_mips(&self, path: &str) -> bool {
        let Ok(bytes) = self.game(path) else { return false };
        let Ok(tex) = d2r_assets::texture::read_texture(&bytes) else { return false };
        if tex.mips.len() <= 1 {
            return false;
        }
        let Ok(fmt) = tex.source_view_format() else { return false };
        matches!(fmt.dxgi_format(), 77 | 78 | 80)
    }
    /// Stores the installed texture container for the existing native material upload.
    fn native_texture(&self, path: &str, out: &mut Outputs) -> Result<String> {
        let lower = path.to_ascii_lowercase();
        let name = format!("textures/{}/{}.texture", self.namespace, sha1_hex(lower.as_bytes()));
        if out.get(&name).is_none() {
            out.put(&name, self.game(&lower)?.to_vec())?;
        }
        Ok(name)
    }
    /// Converts every texture named so far into `out` (sorted by name: deterministic).
    /// first C3: decoded on [`texture_workers`] threads, written in name order (same bytes).
    pub fn write_textures(&self, out: &mut Outputs) -> Result<()> {
        let native_list: BTreeMap<String, String> = lock(&self.native_textures).iter().map(|(p, n)| (n.clone(), p.clone())).collect();
        for (name, path) in &native_list {
            self.input.stopped()?;
            if out.get(name).is_none() {
                out.put(name, self.game(path)?.to_vec())?;
            }
        }
        let list: BTreeMap<String, String> = lock(&self.textures).iter().map(|(p, n)| (n.clone(), p.clone())).collect();
        let total = list.len();
        let workers = texture_workers(total);
        if workers > 1 {
            let list: Vec<(&String, &String)> = list.iter().collect();
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done = std::sync::atomic::AtomicUsize::new(0);
            let pngs: Vec<Mutex<Option<Result<Vec<u8>>>>> = (0..total).map(|_| Mutex::new(None)).collect();
            std::thread::scope(|sc| {
                for _ in 0..workers {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= total || self.input.stopped().is_err() {
                            break;
                        }
                        let path = list[i].1;
                        let png = self.game(path).and_then(|b| texture::decode(&b, 1024).map_err(|e| bad(format!("{path}: {}", e.0)))).and_then(|img| texture::png(&img));
                        *lock(&pngs[i]) = Some(png);
                        let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        self.input.progress(d, total, &format!("texture {path}"));
                    });
                }
            });
            self.input.stopped()?; // exit
            for ((name, _), png) in list.into_iter().zip(pngs) {
                let png = png.into_inner().unwrap_or_else(|p| p.into_inner()).ok_or_else(|| bad("texture not converted"))??;
                out.put(name, png)?;
            }
            return Ok(());
        }
        for (i, (name, path)) in list.iter().enumerate() {
            self.input.stopped()?;
            self.input.progress(i + 1, total, &format!("texture {path}"));
            let img = texture::decode(&self.game(path)?, 1024).map_err(|e| bad(format!("{path}: {}", e.0)))?;
            out.put(name, texture::png(&img)?)?;
        }
        Ok(())
    }
    /// Writes every texture named so far into `out`, hard-linking unchanged PNGs from
    /// `donors` (newest first, confirmed via `confirm_game` against the source texture input)
    /// and decoding/encoding only the rest in parallel. Returns `(linked, decoded)`.
    pub fn write_textures_reuse(&self, out: &mut Outputs, donors: &[PublishedDonor]) -> Result<(usize, usize)> {
        let streaming = out.streaming();
        let native_list: BTreeMap<String, String> = lock(&self.native_textures).iter().map(|(p, n)| (n.clone(), p.clone())).collect();
        for (name, path) in &native_list {
            self.input.stopped()?;
            let raw = self.game(path)?.to_vec();
            if streaming {
                out.put_streamed(name, raw)?;
            } else {
                out.put(name, raw)?;
            }
        }
        let list: BTreeMap<String, String> = lock(&self.textures).iter().map(|(p, n)| (n.clone(), p.clone())).collect();
        let mut linked = 0usize;
        let mut todo: Vec<(String, String)> = Vec::new();
        for (name, path) in list {
            self.input.stopped()?;
            let mut reused = false;
            if streaming && !donors.is_empty() {
                let gk = d2r_assets::prepared::game_key(&path);
                for donor in donors {
                    let Some((png_sz, png_sha)) = donor.outputs.get(&name) else { continue };
                    let Some((dds_sz, dds_sha)) = donor.inputs.get(&gk) else { continue };
                    if self.input.confirm_game(&gk, (*dds_sz, dds_sha), &donor.keys)?
                        && out.link_published(&name, &donor.dir.join(&name), *png_sz, png_sha, self.input.full_check())?
                    {
                        reused = true;
                        break;
                    }
                }
            }
            if reused {
                linked += 1;
            } else {
                todo.push((name, path));
            }
        }
        let decoded = todo.len();
        if decoded == 0 {
            return Ok((linked, 0));
        }
        let workers = texture_workers(decoded);
        if workers > 1 {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done = std::sync::atomic::AtomicUsize::new(0);
            let pngs: Vec<Mutex<Option<Result<Vec<u8>>>>> = (0..decoded).map(|_| Mutex::new(None)).collect();
            std::thread::scope(|sc| {
                for _ in 0..workers {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= decoded || self.input.stopped().is_err() {
                            break;
                        }
                        let path = &todo[i].1;
                        let png = self.game(path).and_then(|b| texture::decode(&b, 1024).map_err(|e| bad(format!("{path}: {}", e.0)))).and_then(|img| texture::png(&img));
                        *lock(&pngs[i]) = Some(png);
                        let d = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        self.input.progress(d, decoded, &format!("texture {path}"));
                    });
                }
            });
            self.input.stopped()?;
            for ((name, _), png) in todo.into_iter().zip(pngs) {
                let png = png.into_inner().unwrap_or_else(|p| p.into_inner()).ok_or_else(|| bad("texture not converted"))??;
                if streaming {
                    out.put_streamed(&name, png)?;
                } else {
                    out.put(&name, png)?;
                }
            }
            return Ok((linked, decoded));
        }
        for (i, (name, path)) in todo.iter().enumerate() {
            self.input.stopped()?;
            self.input.progress(i + 1, decoded, &format!("texture {path}"));
            let img = texture::decode(&self.game(path)?, 1024).map_err(|e| bad(format!("{path}: {}", e.0)))?;
            let png = texture::png(&img)?;
            if streaming {
                out.put_streamed(name, png)?;
            } else {
                out.put(name, png)?;
            }
        }
        Ok((linked, decoded))
    }
}

/// Numeric/string view of one source renderer (owned_builder `props` / `num` / `path`).
struct RendererProperties {
    numeric: BTreeMap<String, Vec<u32>>,
    strings: BTreeMap<String, String>,
}
impl RendererProperties {
    /// `num(name, default)`: present -> first numeric word (0 when the payload is omitted); absent -> default.
    fn num_or(&self, name: &str, default: u32) -> u32 {
        self.numeric.get(name).map_or(default, |w| w.first().copied().unwrap_or(0))
    }
    fn num(&self, name: &str) -> u32 {
        self.num_or(name, 0)
    }
    /// Resolve once for both the pixel shader request and its depth-fade constants.
    fn soft_distance(&self) -> Option<f32> {
        if source_bool(self.num("SoftParticles")) == 0 {
            return None;
        }
        let distance = f32::from_bits(self.num("SoftParticles.SoftnessDistance"));
        crate::map_particles::soft_depth_reciprocal(distance)?;
        Some(distance)
    }
    fn words(&self, name: &str) -> Result<&[u32]> {
        self.numeric.get(name).map(Vec::as_slice).ok_or_else(|| bad(format!("{name} absent")))
    }
    fn path(&self, name: &str) -> String {
        self.strings.get(name).map(|s| s.to_ascii_lowercase()).unwrap_or_default()
    }
}
// Only the weighted Default Mesh adapter has verified soft variants. Opaque meshes
// contribute to scene depth themselves. The original mesh PS replaces the provisional
// Uber pair, so apply the depth request to the final family before resolving it.
fn bind_weighted_mesh_depth(
    b: &mut crate::map_particles::default_mesh::Bound,
    props: &RendererProperties,
    spec: &EffectSpec,
    opt: &PackOptions,
) {
    if b.mode == 3 && opt.soft_all_records && spec.soft_ps && props.soft_distance().is_some() {
        b.ps.insert("SOFT_PARTICLES".into(), "1".into());
        b.notes.retain(|note| !note.starts_with("Default Mesh soft particles"));
    }
}

const SOFT_DEPTH_REV: &str = "soft-depth-v2";

fn soft_sidecar(distance: f32) -> Vec<u8> {
    [&b"D2SOFT11"[..], &distance.to_le_bytes()].concat()
}

fn source_bool(w: u32) -> u32 {
    (w & 0xff != 0) as u32
}

const UBER_MESH_FRESNEL_ENV: &str = "D2R_UBER_MESH_FRESNEL";
const UBER_MESH_FRESNEL_TAG: &str = " uber-mesh-fresnel-v1";

fn uber_mesh_fresnel_from(value: Option<&str>) -> bool {
    value.is_none_or(|s| s.trim() != "0")
}

fn uber_mesh_fresnel_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| uber_mesh_fresnel_from(std::env::var(UBER_MESH_FRESNEL_ENV).ok().as_deref()))
}

impl PackOptions {
    /// Preserve the program-specific material policy even when the general comparison is enabled.
    pub(crate) fn set_uber_mesh_fresnel_override(&mut self, normalize: bool) {
        self.uber_fresnel_bools |= normalize;
        self.raw_uber_mesh_fresnel = !self.uber_fresnel_bools;
    }

    fn apply_uber_mesh_fresnel(&self, ps: &mut [u32; 28], feature_set: &str, general: bool) {
        if self.uber_fresnel_bools && feature_set.ends_with("/Diablo_Uber_Mesh.pkma") {
            for word in &mut ps[13..=15] {
                *word = source_bool(*word);
            }
        } else if general && !self.raw_uber_mesh_fresnel && feature_set == "vfx/materials/Diablo_Uber_Mesh.pkma" && ps[15] == u32::MAX {
            // The Uber mesh PS compares CB4[3].w (DoubleSided) to the integer 1
            // before selecting |N.V|. The baked Boolean true is all bits set.
            ps[15] = 1;
        }
    }
}

/// Only a loaded image carrying both alpha and green can supply the
/// Uber normal. BC5 lacks the alpha used by this shader.
fn resolve_uber_normal(
    r: &mut Renderer, spec: &EffectSpec, opt: &PackOptions,
    load: impl FnOnce(&str) -> Option<d2r_assets::texture::Texture>,
) {
    use d2r_particles::pvm::bind::ids::EBillboardMode::BillboardMode_ScreenAligned;
    let atlas = opt.normal_mapped_atlas && r.class == 0 && r.quad && r.atlas.is_some()
        && r.convert.mode == BillboardMode_ScreenAligned && !r.convert.displacement
        && r.props.num("CorrectDeformation") == 0;
    if !(spec.lit || atlas) || r.withheld || r.omitted || r.default_pair
        || r.dmesh.is_some() || r.ribbon.is_some()
        || (r.quad && r.convert.axis_camera && r.convert.mode == 4)
        || (r.props.num("FastLit") == 0 && r.props.num("FullLit") == 0)
        || !r.feature_set.eq_ignore_ascii_case("vfx/materials/Diablo_Uber.pkma")
    {
        return;
    }
    r.normal_map = valid_normal_path(r.props.path("Lit.NormalMap"), load);
    // Mode zero needs the current camera basis for the normal and tangent.
    if atlas && r.normal_map.is_some() {
        r.convert.screen_aligned = true;
    }
}

fn valid_normal_path(
    path: String, load: impl FnOnce(&str) -> Option<d2r_assets::texture::Texture>,
) -> Option<String> {
    use d2r_assets::texture::SourceViewFormat;
    if path.is_empty() || !path.ends_with(".texture") || path == WHITE {
        return None;
    }
    let image = load(&path)?;
    match image.source_view_format().ok()? {
        SourceViewFormat::Rgba8Unorm => Some(path),
        SourceViewFormat::Bc3RgbaUnorm | SourceViewFormat::Bc3RgbaUnormSrgb
            if image.width % 4 == 0 && image.height % 4 == 0 => Some(path),
        _ => None,
    }
}

/// Convert the source transparency enum to the material selector.
fn source_transparency_mode(p: &RendererProperties) -> u32 {
    fn selector(value: u32, unknown: u32) -> u32 {
        use d2r_particles::pvm::bind::ids::BasicRendererProperties::ETransparentType;
        match value {
            ETransparentType::Additive => 1,
            ETransparentType::AdditiveNoAlpha => 0,
            ETransparentType::AlphaBlend => 3,
            ETransparentType::PremultipliedAlpha => 2,
            _ => unknown,
        }
    }
    if source_bool(p.num("Transparency")) != 0 {
        let v = p.num("Transparency.Type");
        return selector(v, 4);
    }
    if source_bool(p.num("Transparent")) != 0 {
        let v = p.num("Transparent.Type");
        return selector(v, 1);
    }
    if source_bool(p.num("Opaque")) != 0 {
        return 1;
    }
    0
}
/// tools/particle_material.py `material_alpha_selector`.
fn material_alpha_selector(feature_set: &str, kind: u32) -> Option<u32> {
    if kind > 2 || feature_set.contains("Default_Billboard") || feature_set.contains("Default_Ribbon") {
        return None;
    }
    if feature_set.contains("Diablo_Smoke") {
        return Some(1);
    }
    if feature_set.contains("Diablo_Uber") {
        return Some(0);
    }
    None
}
/// tools/particle_sampler.py `source_addresses` (num with the listed defaults).
fn source_addresses(p: &RendererProperties) -> [u32; 8] {
    const PROPS: [(&str, u32); 6] = [("Blend.BaseSample", 1), ("Blend.BlendSample", 1), ("BlendMask.Sample", 1), ("AlphaMask.Sample", 1), ("AlphaRemap.Sample", 0), ("GradientRemap.Sample", 0)];
    let mut a = [1, 0, 0, 0, 0, 0, 0, 3];
    for (i, (n, d)) in PROPS.iter().enumerate() {
        a[i + 1] = if p.num_or(n, *d) & 0xff == 1 { 1 } else { 3 };
    }
    a
}

/// One renderer of one layer that the builder packages.
struct Renderer {
    /// Packed for geometry and bounds, record withheld (`EffectSpec::withhold_capsule_quads`).
    withheld: bool,
    /// Packaged, not drawn (`PackOptions::omit_standard_mesh`).
    omitted: bool,
    /// restore_birth default pair record (`PackOptions::default_billboard_mode2`).
    default_pair: bool,
    /// ribbon: `GeometryRibbon` renderer (package source-modes-v1 / live-segments-v1): its
    /// `General.BillboardingMode`; slots are this frame's segments (`live_particles::ribbon_segments`), the
    /// capacity is the most joined point pairs of a frame (drawn or zero-length).
    ribbon: Option<u32>,
    layer: usize,
    renderer: u64,
    props: RendererProperties,
    geometry: Vec<mesh::Part>,
    quad: bool,
    additive: bool,
    atlas: Option<[u32; 5]>,
    shaders: [(Vec<u8>, Selected); 2],
    ps: [u32; 28],
    physical: u32,
    source_mode: Option<u32>,
    selector: Option<u32>,
    feature_set: String,
    class: u32,
    textures: [String; 10],
    normal_map: Option<String>,
    convert: ConversionConfig,
    /// The Default-mesh adapter binding (`PackOptions::default_mesh_adapter`).
    dmesh: Option<(crate::map_particles::default_mesh::Bound, [(Vec<u8>, Selected); 2])>,
    /// Original `WaterMaterial`
    /// `DeepAlbedo` + `DeepAlpha` read from `Diablo_Standard_Mesh.pkma` water meshes (e.g.
    /// `vfx_shrine_health_water_lod0.model` blood-red / `vfx_shrine_mana_water_lod0.model` mana-blue),
    /// replacing the pure-white `[1,1,1,1]` default fallback on unported WaterMaterial particle meshes.
    water_tint: Option<[f32; 4]>,
}

/// The installed Knight fire renderer uses the mode-0 VFX76 normal/tangent path.
/// Other plain lit billboards still need their own layout and material evidence.
fn knight_fire_lit_billboard(source: &str, r: &Renderer) -> bool {
    matches!(
        source,
        "data/hd/vfx/particles/character/enemy/doomknight2/vfx_doomknight2_ambient_fir.particles"
            | "data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_fir.particles"
    ) && r.layer == 16
        && r.renderer == 0
        && r.class == 0
        && r.feature_set == "vfx/materials/Diablo_Uber.pkma"
        && r.convert.mode == 0
        && r.convert.screen_aligned
        && !r.convert.displacement
        && !r.default_pair
        && r.source_mode == Some(3)
        && r.selector == Some(0)
        && r.props.num("FastLit") != 0
        && r.props.num("FullLit") == 0
        && r.props.num("NormalWrap") != 0
        && r.props.num("NormalBend") != 0
        && r.props.soft_distance().is_none()
        && ["Atlas", "TextureUVs", "FlipUVs"].into_iter().all(|p| r.props.num(p) == 0)
}

fn cinematic_fastlit_billboard(r: &Renderer, arach_spurt: bool) -> bool {
    r.class == 0
        && r.feature_set == "vfx/materials/Diablo_Uber.pkma"
        && !r.default_pair
        && !r.convert.displacement
        && r.selector == Some(0)
        && r.props.num("FastLit") != 0
        && r.props.num("FullLit") == 0
        && ["Atlas", "TextureUVs", "FlipUVs", "CorrectDeformation"].into_iter().all(|p| r.props.num(p) == 0)
        && match r.convert.mode {
            0 => r.convert.screen_aligned,
            1 => arach_spurt && (r.layer, r.renderer) == (4, 0) && r.convert.screen_aligned,
            2 => r.convert.axis_camera,
            5 => r.convert.plane5,
            _ => false,
        }
}

/// Per-particle-slot accumulation over the captured frames.
struct Slot {
    samples: Vec<u8>,
    side: BTreeMap<&'static str, Vec<u8>>,
    enabled: bool,
}

/// Projection of CLayerCompileCacheRenderer with its index and object ID.
struct CLayerCompileCacheRenderer {
    ri: u64,
    rid: u32,
    class: u32,
    feature_set: String,
    props: RendererProperties,
}
fn is_light_only_renderer(props: &RendererProperties) -> bool {
    props.num("GeometryLight") != 0 && props.num("Decal") & 0xff == 0
}

fn renderer_props(program: &EffectProgram, li: usize) -> Result<Vec<CLayerCompileCacheRenderer>> {
    let model = program.model();
    let uid = &program.layers[li].source_uid;
    let Some(cache) = model.objects.iter().find(|o| o.uid_is(uid)) else { return Err(bad("layer cache object")) };
    let mut out = Vec::new();
    for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
        let rr = model.object(rid).ok_or_else(|| bad("renderer object"))?;
        let (mut numeric, mut strings) = (BTreeMap::new(), BTreeMap::new());
        for u in rr.links("Properties") {
            let o = model.object(u).ok_or_else(|| bad("renderer property"))?;
            let property = d2r_particles::pvm::bind::CLayerCompileCacheRendererProperty::read(o);
            let name = property.PropertyName.to_owned();
            let b = property.PropertyValueNumeric;
            numeric.insert(name.clone(), b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect());
            let s = property.PropertyValueStr;
            if !s.is_empty() {
                strings.insert(name, s.to_owned());
            }
        }
        let class = rr.bytes("RendererClass").get(..4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
        out.push(CLayerCompileCacheRenderer { ri: ri as u64, rid, class, feature_set: rr.string("FeatureSetPath").to_owned(), props: RendererProperties { numeric, strings } });
    }
    Ok(out)
}

/// Packages one effect into `out` under `bundles/fx-<key>/`; returns the record count.
pub fn pack(s: &Session, spec: &EffectSpec, out: &mut Outputs) -> Result<usize> {
    pack_with(s, spec, &PackOptions::default(), out)
}

/// The restore_birth property assertions of a Default_Billboard mode-2 renderer.
fn default_pair_props(p: &RendererProperties) -> Result<()> {
    let on = |k: &str| p.numeric.get(k).is_some_and(|w| w.first().copied().unwrap_or(0) != 0);
    need(on("Diffuse") && on("MonsterFade"), "Default_Billboard mode 2: Diffuse and MonsterFade required (restore_birth)")?;
    need(p.soft_distance().is_none(), "Default_Billboard mode 2 with SoftParticles: outside the restore_birth property set")?;
    for k in ["Lit", "LegacyLit", "Atlas", "AlphaRemap", "Emissive", "TransformUVs"] {
        need(!on(k), &format!("Default_Billboard mode 2 with {k}: outside the restore_birth property set"))?;
    }
    need(p.path("Diffuse.DiffuseMap") == "data/hd/vfx/textures/debug/white.texture", "Default_Billboard mode 2: diffuse map is not the white debug texture (restore_birth)")
}

/// shrinepair: effect.json `defaultBillboard` of a mode-0 default-pair record ([`PackOptions::default_billboard_mode0`]).
pub const DEFAULT_PAIR0: &str = "default-pair-mode0-v1";

/// shrinepair: the orb Default set of a mode-0 Default_Billboard renderer ([`PackOptions::default_billboard_mode0`]);
/// Err names the first property outside it. ancients-bloom 1212: `soft` admits SoftParticles (the record then takes
/// the soft PS [`DEFAULT_SOFT_PS`] and `source-soft11.d12`); only for [`default_soft_pair`] programs.
fn default_pair0_props(p: &RendererProperties, soft: bool) -> std::result::Result<(), String> {
    let on = |k: &str| p.numeric.get(k).is_some_and(|w| w.first().copied().unwrap_or(0) & 0xff != 0);
    for k in ["Diffuse", "MonsterFade", "Transparent"] {
        if !on(k) {
            return Err(format!("{k} off"));
        }
    }
    if p.soft_distance().is_some() && !soft {
        return Err("SoftParticles on".into());
    }
    for k in ["Lit", "LegacyLit", "Atlas", "AlphaRemap", "Emissive", "TransformUVs", "FlipUVs", "DiffuseRamp", "EmissiveRamp", "CorrectDeformation", "Distortion", "General.EnableSize2D"] {
        if on(k) {
            return Err(format!("{k} on"));
        }
    }
    if p.num("Transparent.Type") != 0 {
        return Err(format!("Transparent.Type {}", p.num("Transparent.Type")));
    }
    if p.path("Diffuse.DiffuseMap").is_empty() {
        return Err("no Diffuse.DiffuseMap".into());
    }
    Ok(())
}

/// [`pack`] with the prep rules of `opt`.
pub fn pack_with(s: &Session, spec: &EffectSpec, opt: &PackOptions, out: &mut Outputs) -> Result<usize> {
    let context = crate::map_particles::castapi::diabclip::context_mesh(&spec.source);
    pack_with_context(s, spec, opt, context.as_deref(), out)
}

/// Package an object effect with the exact model declared by its owning entity.
pub fn pack_with_context(s: &Session, spec: &EffectSpec, opt: &PackOptions, context: Option<&str>, out: &mut Outputs) -> Result<usize> {
    // start: a stop request ends the conversion here (prepared::Cache publishes nothing then).
    if d2r_assets::stop::requested() {
        return Err(bad(d2r_assets::stop::STOPPED));
    }
    let pack_start = std::time::Instant::now(); // times: stage times, D2R_PACK_TIMES=1
    let bytes = s.game(&spec.source)?;
    let mut program = EffectProgram::bind(&bytes).map_err(|e| bad(format!("{}: {e:?}", spec.source)))?;
    let context_override = if opt.context_mesh_override {
        let model = context.ok_or_else(|| bad("object effect context override without an original model"))?;
        program.bind_object_model().map_err(|e| bad(e.0))?;
        Some(model)
    } else { None };
    let program = Arc::new(program);
    need(program.unresolved_functions.is_empty() || spec.sim.allow_reference_stubs, "unported particle functions")?;
    let plans = pvm::capture::plan(&program).map_err(|e| bad(format!("{e:?}")))?;
    let arach_spurt = spec.source.eq_ignore_ascii_case(ARACH_SLIME_SPURT);
    let mut notes = Vec::new();
    // ---- static per-renderer packaging (Builder.build, before the particle loop).
    let mut renderers = Vec::new();
    let mut omitted_liquid = false;
    let mut omitted_light = false;
    for li in 0..program.layers.len() {
        for CLayerCompileCacheRenderer { ri, rid, class, feature_set, props } in renderer_props(&program, li)? {
            if arach_spurt && feature_set == "vfx/materials/Diablo_Liquid.pkma" {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): original Arachnid liquid geometry and material receiver unavailable"));
                omitted_liquid = true;
                continue;
            }
            if (opt.omit_liquid || omit_unbound_liquid_on()) && feature_set == "vfx/materials/Diablo_Liquid.pkma" {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): original liquid draw unavailable (unbound Diablo_Liquid draws white stripes on Uber binding)"));
                omitted_liquid = true;
                continue;
            }
            if omits_stencil_mesh(&feature_set, &spec.source, omit_stencil_mesh_on()) {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): stencil mask mesh (original stencil material not packed; its Uber fallback draws opaque white)"));
                continue;
            }
            if omit_liquid_ribbon_on() && feature_set.eq_ignore_ascii_case(LIQUID_RIBBON_FAMILY) {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): liquid ribbon (Liquid.* textures unbound; its Uber fallback draws a white sheet)"));
                continue;
            }
            if pack_drops_layer(&spec.source, li) {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): {PACK_DROP_LAYERS_ENV} diagnostic"));
                continue;
            }
            if feature_set == "vfx/materials/Diablo_Liquid.pkma"
                && spec.source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles")
            {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): original vine death liquid draw unavailable"));
                continue;
            }
            if omits_default_billboard(&feature_set, &spec.source, &props, opt.default_billboard_mode0) {
                notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): unported Default_Billboard flash/glow draws solid square on Uber binding"));
                continue;
            }
            if opt.bestiary_detonation {
                let omitted = match (spec.source.as_str(), feature_set.as_str(), li) {
                    (SUICIDE_CORPSE, "vfx/materials/Diablo_Liquid.pkma", _) => Some("original liquid draw unavailable"),
                    (SUICIDE_COLD, "vfx/Library/PopcornFXCore/Materials/Default_Billboard.pkma", 20)
                    | (SUICIDE_WARM, "vfx/Library/PopcornFXCore/Materials/Default_Billboard.pkma", 17 | 25) =>
                        Some("original Default capsule material/UV binding unavailable"),
                    _ => None,
                };
                if let Some(reason) = omitted {
                    notes.push(format!("Omitted renderer {li}/{ri} ({feature_set}): {reason}"));
                    continue;
                }
            }
            let mesh_path = props.path("General.Mesh");
            // A mesh renderer with an empty General.Mesh draws the effect's context
            // model; the registered object-effect programs
            // pack that model.
            let mesh_path = if props.num("GeometryMesh") != 0 {
                context_override.or(context.filter(|_| mesh_path.is_empty())).map_or(mesh_path, str::to_owned)
            } else {
                mesh_path
            };
            let quad = mesh_path.is_empty();
            // ribbon (package.py: GeometryRibbon layers through the charged-bolt ribbon policy).
            let is_ribbon = props.num("GeometryRibbon") != 0;
            if quad && props.num("GeometryBillboard") == 0 && !is_ribbon {
                if opt.light_receiver && is_light_only_renderer(&props) {
                    omitted_light = true;
                }
                notes.push(format!("Omitted non-mesh/non-billboard renderer {li}/{ri} (source {rid}, {feature_set})"));
                continue;
            }
            // capsule: mode-4 quads under axial_quads, unless the spec withholds them.
            // A mode-4 capsule with an Atlas keeps the former withhold (geometry and
            // bounds packed, record withheld) instead of refusing the whole program (capsule has default UVs
            // only); with the cast flag flip the refusal withheld Meteor 56 (meteorexplode) and the Fire Ball
            // wall-hit explosion (explodingarrowexp) entirely.
            let atlas_capsule = quad && !is_ribbon && props.num("General.BillboardingMode") == 4 && props.num("Atlas") != 0;
            let capsule = quad && !is_ribbon && opt.axial_quads && !spec.withhold_capsule_quads && !atlas_capsule && props.num("General.BillboardingMode") == 4;
            let (geometry, water_tint, standard_albedo) = if capsule {
                notes.push(format!("BillboardingMode 4 capsule {li}/{ri}: original 6-vertex expansion, default UVs (UV flag producer UNRESOLVED, UV0 = HYPOTHESIS)"));
                (capsule_part(), None, None)
            } else if quad {
                (mesh::quad(), None, None)
            } else {
                let p = if s.game_exists(&mesh_path)? { mesh_path.clone() } else { format!("{}_lod0.model", mesh_path.trim_end_matches(".model")) };
                let raw = s.game(&p)?;
                let water_tint = if feature_set.ends_with("Diablo_Standard_Mesh.pkma")
                    && std::env::var("D2R_WATER_MESH_TINT").map_or(true, |v| v.trim() != "0")
                {
                    d2r_map::generation::window_packets::water_materials::read_water_model(&p, &raw)
                        .ok()
                        .and_then(|w| w.meshes.into_iter().flat_map(|m| m.sections).next())
                        .map(|sec| {
                            let f = |i: usize| f32::from_bits(sec.words[i]);
                            [f(4), f(5), f(6), f(7).clamp(0.0, 1.0)]
                        })
                } else {
                    None
                };
                let standard_albedo = if opt.standard_mesh_albedo
                    && feature_set.ends_with("Diablo_Standard_Mesh.pkma")
                    && water_tint.is_none()
                {
                    d2r_map::generation::model_import::import_model(&p, &raw)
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
                        .filter(|tex| s.game_exists(tex).unwrap_or(false))
                } else {
                    None
                };
                (mesh::parts(&raw)?, water_tint, standard_albedo)
            };
            let mut features: Features = FEATURE_FLAGS.iter().filter(|(_, p)| props.num(p) != 0).map(|(f, _)| (f.to_string(), "1".to_string())).collect();
            let selector = material_alpha_selector(&feature_set, class);
            let source_mode = selector.map(|_| source_transparency_mode(&props));
            // Default-mesh adapter (standard_mesh_material.py runs after the builder and replaces
            // the shaders, textures, material words and sample fields of the record; the builder's sidecars stay).
            let dmesh = if opt.default_mesh_adapter && crate::map_particles::default_mesh::is_family(&feature_set) {
                use crate::map_particles::default_mesh::{bind, select, FAMILIES};
                let colors = geometry.iter().any(|g| g.colors.is_some());
                match bind(source_transparency_mode(&props), &|n| props.num(n), &|n| props.path(n), colors, quad) {
                    Ok(mut b) => {
                        let es_orb = crate::map_particles::default_mesh::stored_levels_program(&spec.source);
                        if spec.source.eq_ignore_ascii_case(crate::classfx::blessed_hammer::PROGRAM)
                            && mesh_path == crate::classfx::blessed_hammer::SHELL_MODEL
                        {
                            need((li, ri, b.mode) == (2, 1, 1) && props.num("Diffuse") & 0xff != 0,
                                "Blessed Hammer shell renderer differs from the installed Diffuse stream")?;
                            // COLORS reads per-particle Diffuse.Color, with no vertex Color0 input.
                            b.vs.insert("COLORS".into(), "1".into());
                        } else if !es_orb
                            && props.num("Diffuse") & 0xff != 0
                            && std::env::var("D2R_DMESH_COLORS").map_or(true, |v| v != "0")
                        {
                            // `COLORS=1` reads
                            // per-particle `Diffuse.Color` (no vertex Color0 input), restoring authored tints/alphas
                            // such as the warm golden Fresnel rim on Stamina Shrine (`torso_shell.model`).
                            // Energy Shield (`stored_levels_program`) keeps its accepted permutation-0 control.
                            b.vs.insert("COLORS".into(), "1".into());
                        }
                        if (opt.prison_debris_surface && spec.source.eq_ignore_ascii_case(crate::map_particles::default_mesh::PRISON_DEBRIS))
                            || (opt.bestiary_detonation && spec.source == SUICIDE_WARM && matches!(li, 5 | 7))
                        {
                            crate::map_particles::default_mesh::bind_prison_surface(
                                &mut b, props.num("Lit"), props.path("Lit.NormalMap"), props.path("Lit.RoughMetalMap"),
                            ).map_err(bad)?;
                        } else if crate::map_particles::default_mesh::necro_lit_mesh_on()
                            && crate::map_particles::default_mesh::is_necro_lit_program(&spec.source)
                            && matches!(b.mode, 2 | 3 | 4)
                            && props.num("Lit") & 0xff != 0
                            && !props.path("Lit.NormalMap").is_empty()
                            && !props.path("Lit.RoughMetalMap").is_empty()
                        {
                            crate::map_particles::default_mesh::bind_lit_surface(
                                &mut b, props.num("Lit"), props.path("Lit.NormalMap"), props.path("Lit.RoughMetalMap"),
                            ).map_err(bad)?;
                        }
                        if !quad && !is_ribbon {
                            bind_weighted_mesh_depth(&mut b, &props, spec, opt);
                        }
                        let vs = select(&s.game(&format!("data/hd/shaders/{}.bin", FAMILIES[0]))?, FAMILIES[0], &b.vs)?;
                        let ps = select(&s.game(&format!("data/hd/shaders/{}.bin", FAMILIES[1]))?, FAMILIES[1], &b.ps)?;
                        notes.extend(b.notes.iter().cloned());
                        Some((b, [vs, ps]))
                    }
                    Err(e) => {
                        notes.push(format!("Default Mesh adapter not applied ({li}/{ri}): {e}; retained beta binding"));
                        None
                    }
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
                    atlas = Some([sub[0], sub[1], 0, source_bool(props.num("AlphaMask.AtlasAlphaOnly")), source_bool(props.num("Atlas.Flipbook"))]);
                    features.insert("UV_MODE".into(), "2".into());
                } else {
                    notes.push(format!("Atlas renderer outside source-grid-v1 coverage: {li}/{ri}"));
                }
            }
            let shaders = s.uber.select(&features, atlas.is_some())?;
            let mut ps = [0u32; 28];
            ps[1] = if additive { (blend == 0) as u32 } else { 3 };
            if let Some(m) = source_mode {
                ps[1] = m;
            }
            if let Some(a) = atlas {
                ps[16..20].copy_from_slice(&[a[2], a[3], a[0], a[1]]);
            }
            for (ix, n) in [(2, "Blend.BaseSample"), (4, "Blend.BlendOp"), (5, "BlendMask.MaskOp"), (6, "AlphaMask.MaskOp"), (7, "AlphaMask.AlphaOnly"), (8, "BlendMask.Invert"), (9, "AlphaMask.Invert"), (12, "Fresnel.BlendOp"), (13, "Fresnel.ApplyToColor"), (14, "Fresnel.ApplyToAlpha"), (15, "Fresnel.DoubleSided"), (24, "AlphaRemap.Dissolve"), (25, "General.MipBias")] {
                ps[ix] = props.num(n);
            }
            // particle_material.apply_source_boolean_fields
            for (ix, n) in [(7, "AlphaMask.AlphaOnly"), (8, "BlendMask.Invert"), (9, "AlphaMask.Invert")] {
                ps[ix] = source_bool(props.num(n));
            }
            opt.apply_uber_mesh_fresnel(&mut ps, &feature_set, uber_mesh_fresnel_on());
            let physical = source_bool(props.num("Exposure")) & source_bool(props.num("Exposure.PhysicalExposure"));
            ps[3] = physical;
            if physical != 0 {
                notes.push("Original physical exposure enabled; camera exposure remains the beta constant 1, not the D2R adaptation".into());
            }
            match selector {
                Some(sel) => ps[2] = sel,
                None if dmesh.is_some() => {} // Bound by the Default-mesh adapter
                None => {
                    need(!(props.num("GradientRemap") != 0 && props.numeric.contains_key("GradientRemap.Sample") && props.num("GradientRemap.Sample") == 0 && props.numeric.contains_key("Blend.BaseSample") && props.num("Blend.BaseSample") == 1), "inferred scalar-alpha binding not covered")?;
                    notes.push(format!("Unmapped alpha-selector material family; retained beta binding: {feature_set}"));
                }
            }
            let mut textures: [String; 10] = Default::default();
            let mip_biased = native_mips_on()
                && (props.num("EnableMipBiasing") != 0 || spec.source.eq_ignore_ascii_case(ACT2_GUSTS))
                && !crate::map_particles::default_mesh::stored_levels_program(&spec.source);
            for (i, n) in TEXTURE_SLOTS.iter().enumerate() {
                let p = n.map(|n| props.path(n)).unwrap_or_default();
                let mote_mask = spec.source.eq_ignore_ascii_case(ACT1_MOTES)
                    && *n == Some("AlphaMask.Mask") && p.eq_ignore_ascii_case(ACT1_MOTES_MASK);
                // The wing PS uses t10/t11 for both opacity and gradient color.
                let wing_noise = (li, ri) == (2, 0)
                    && is_wraith_wing_program(&spec.source)
                    && WRAITH_WING_NOISE.get(i).is_some_and(|texture| p.eq_ignore_ascii_case(texture));
                let use_native_mips = mip_biased && !p.is_empty() && s.supports_native_mips(&p);
                textures[i] = if mote_mask || wing_noise {
                    s.native_texture(&p, out)?
                } else if use_native_mips {
                    s.native_texture_shared(&p)?
                } else {
                    s.texture(if p.is_empty() { WHITE } else { &p })?
                };
            }
            if let Some(albedo) = &standard_albedo {
                textures[0] = s.texture(albedo)?;
                notes.push(format!("StandardMesh GR2 AlbedoTexture bound on {li}/{ri}: {albedo}"));
            }
            let displacement = props.num("VertexDisplacement") != 0;
            // The builder packs mode-4 capsule quads like any quad (geometry part, bounds); only
            // their records are withheld afterwards.
            let withheld = quad && mode == 4 && (spec.withhold_capsule_quads || atlas_capsule);
            // Keep verified GR2 `WaterMaterial` meshes (`water_tint.is_some()`)
            // and verified GR2 `StandardMaterial` meshes with an installed `AlbedoTexture` (`standard_albedo.is_some()`)
            // even when `omit_standard_mesh` is set, while continuing to omit unported untextured `Diablo_Standard_Mesh.pkma`.
            let omitted = opt.omit_standard_mesh
                && feature_set.ends_with("Diablo_Standard_Mesh.pkma")
                && water_tint.is_none()
                && standard_albedo.is_none();
            if omitted && spec.source.eq_ignore_ascii_case(crate::classfx::blessed_hammer::PROGRAM) {
                need((li, ri, mesh_path.as_str()) == (2, 0, crate::classfx::blessed_hammer::BODY_MODEL),
                    "Blessed Hammer Standard renderer differs from the installed body")?;
            }
            let default_pair2 = quad && mode == 2 && opt.default_billboard_mode2 && feature_set.ends_with("Default_Billboard.pkma");
            // Mode-0 Default quads of the orb set (PackOptions::default_billboard_mode0).
            let default_pair0 = quad && !is_ribbon && mode == 0 && atlas.is_none() && opt.default_billboard_mode0 && feature_set.ends_with("Default_Billboard.pkma")
                && match default_pair0_props(&props, default_soft_pair(&spec.source, default_soft_glow_on())) {
                    Ok(()) => true,
                    Err(e) => {
                        notes.push(format!("Default_Billboard mode 0 {li}/{ri} outside the orb set ({e}): former binding"));
                        false
                    }
                };
            if default_pair0 {
                textures[0] = s.texture(&props.path("Diffuse.DiffuseMap"))?;
            }
            let default_pair = default_pair2 || default_pair0;
            // skills caster_plan: ribbon renderers (no mesh, so `quad`) keep their own source-modes-v1 handling
            // below; axial_quads applies to billboard quads only (the Sorceress caster overlays' mode-1/2 ribbons).
            let axial = quad && !is_ribbon && !default_pair && opt.axial_quads && (1..=3).contains(&mode);
            let ribbon = is_ribbon.then_some(mode);
            if is_ribbon {
                need(!displacement, "vertex displacement on a ribbon renderer")?;
                need(!withheld && !default_pair && !axial, "ribbon renderer under a quad rule")?;
                need(mode <= 2, &format!("ribbon billboarding mode {mode} outside source-modes-v1 (layer {li} renderer {ri})"))?;
                notes.push(format!("Source ribbon endpoints joined by parent/self ID; endpoint width/color and straight segments approximate: {li}"));
            }
            let (mut screen_aligned, mut plane5) = (false, false);
            if quad && !is_ribbon {
                if default_pair2 {
                    default_pair_props(&props)?;
                } else if default_pair0 {
                } else if !axial {
                    need(mode != 2, &format!("AxisAligned quads (axis-camera.d12) are not covered by the prepared sets (layer {li} renderer {ri}, {feature_set}; only Default_Billboard with the restore_birth property set is)"))?;
                }
                if default_pair || axial || capsule {
                } else if withheld {
                    eprintln!("prepared: {}: WITHHELD BillboardingMode 4 capsule quad {li}/{ri} (UNRESOLVED)", spec.key);
                } else {
                    need(mode == 0 || mode == 5, "quad billboarding mode outside package coverage")?;
                }
                plane5 = mode == 5;
                screen_aligned = (mode == 0 && (atlas.is_none() || spec.atlas_screen_aligned)) || (axial && mode == 1);
            }
            let convert = ConversionConfig { layer: li, renderer: ri, particle: 0, atlas: atlas.map(|a| (a[0], a[1])), mode, size2d: props.num("General.EnableSize2D") != 0, screen_size2d: spec.source == ACT2_GUSTS || crate::map_particles::live_particles::screen_size2d_on(), screen_aligned, plane5, mesh: !quad, displacement, axis_camera: default_pair2 || (axial && mode != 1) || capsule, default_billboard: default_pair, default_mesh: dmesh.is_some(), water_tint };
            let (mut ps, mut physical, mut source_mode) = (ps, physical, source_mode);
            if let Some((b, _)) = &dmesh {
                // standard_mesh_material.py material words and mode.
                (ps, physical, source_mode) = (b.words, b.physical, Some(b.mode));
            }
            renderers.push(Renderer { withheld, omitted, default_pair, ribbon, layer: li, renderer: ri, props, geometry, quad, additive, atlas, shaders, ps, physical, source_mode, selector, feature_set, class, textures, convert, dmesh, water_tint, normal_map: None });
        }
    }
    for r in &mut renderers {
        resolve_uber_normal(r, spec, opt, |path| d2r_assets::texture::read_texture(&s.game(path).ok()?).ok());
    }
    // ---- capture simulation: every live particle of every packaged renderer, frame by frame.
    let _lod = d2r_particles::pvm::lod::fixed_scope();
    // Distance-based ribbons need a moving owner to emit any segments during a hostless capture.
    let flight_options;
    let opt = if opt.host.is_none() && !program.probe_host_functions.is_empty() && renderers.iter().any(|r| r.ribbon.is_some()) {
        let flight = EffectFlight {
            sim: spec.sim.clone(),
            velocity: [0.0, 0.0, pvm::probe_host::SKULL_CAPTURE_SPEED_Z],
            q: [0.0, 0.0, 0.0, 1.0],
            range_s: None,
        };
        flight_options = PackOptions { host: Some(SimulationHost(Arc::new(flight))), ..opt.clone() };
        &flight_options
    } else {
        opt
    };
    let mut inst = match &opt.host {
        Some(h) => h.0.instance(program.clone()).map_err(|e| bad(format!("{}: {e}", spec.key)))?,
        None => capture_instance(program.clone(), spec.sim.clone()).map_err(|e| bad(format!("{e:?}")))?,
    };
    if context.is_some() {
        inst.set_object_context(true); // The effect's context model
    }
    let mut slots: Vec<Vec<Slot>> = renderers.iter().map(|_| Vec::new()).collect();
    // The input rows of live particle `p` of `layer` (captureFrame words).
    let rows_of = |inst: &EffectInstance, layer: usize, p: usize| -> Vec<InputRow> {
        let pool = &inst.pools[layer];
        let ec = pool.ext_count;
        let ext = &pool.ext[p * ec..(p + 1) * ec];
        let identity = pool.particles[p].source_identity;
        plans[layer]
            .inputs
            .iter()
            .map(|inp| {
                let sl = inp.slot.filter(|x| (*x as usize) < ec);
                // native_particles precedence: slot > constant > host source identity (probe rule; None
                // unless the instance runs with source identities, so the 862 sets are unchanged).
                let source = pvm::capture::source_identity_words(inp, identity);
                let words = match (sl, inp.constant, source) {
                    (Some(x), _, _) => ext[x as usize].l,
                    (None, Some(k), _) => k,
                    (None, None, Some(w)) => w,
                    _ => [0; 4],
                };
                InputRow { renderer: Some(inp.renderer as u64), semantic: inp.semantic as u64, name: &inp.name, resolved: sl.is_some() || inp.constant.is_some() || source.is_some(), words }
            })
            .collect()
    };
    for f in 0..spec.frames {
        if f % 60 == 0 {
            s.input.stopped()?; // A stop request ends the simulation within 60 frames
            s.input.progress(f, spec.frames, &format!("{} frame {f}", spec.key));
        }
        let tick = if let Some(h) = &opt.host {
            h.0.before_frame(&mut inst, f);
            h.0.tick_frame(&mut inst, f)
        } else {
            inst.tick_frame(1.0 / 60.0)
        };
        tick.map_err(|e| bad(format!("{e:?}")))?;
        if let Some(h) = &opt.host {
            h.0.after_frame(&inst, f);
        }
        for (r, slot) in renderers.iter().zip(slots.iter_mut()) {
            let pool = &inst.pools[r.layer];
            let live: Vec<usize> = pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).map(|(i, _)| i).collect();
            let rows: Vec<Vec<InputRow>> = live.iter().map(|&p| rows_of(&inst, r.layer, p)).collect();
            // ribbon: a ribbon renderer's slots are this frame's segments (compact live-segments-v1),
            // built with the camera the simulation used (`view.*`).
            let segments = match r.ribbon {
                Some(mode) => {
                    let points: Vec<RibbonPoint> = live.iter().zip(&rows).map(|(&p, rw)| (pool.particles[p].self_id, pool.particles[p].parent_self_id, &rw[..])).collect();
                    Some(ribbon_segments(&points, r.renderer, mode, inst.view_camera().map(|x| x as f64)).map_err(|e| bad(e.to_string()))?)
                }
                None => None,
            };
            // A ribbon slot exists for every joined point pair (`pairs`), drawn or not: the static simulation
            // has no missile flight, under which the pairs of a moving missile are zero-length.
            let pairs = segments.as_ref().map(|s| s.1);
            let segments = segments.map(|s| s.0);
            let wanted = segments.as_ref().map_or(live.len(), |s| s.len().max(pairs.unwrap_or(0)));
            let reserve_ribbon = opt.ribbon_slots_power_of_two && r.ribbon.is_some();
            let wanted = if reserve_ribbon && wanted != 0 {
                wanted.checked_next_power_of_two().filter(|count| *count <= DRAW_LIMIT)
                    .ok_or_else(|| bad(format!("{} ribbon {}/{}: {wanted} pairs exceed reserved draw storage", spec.key, r.layer, r.renderer)))?
            } else { wanted };
            while slot.len() < wanted {
                // A slot first seen at frame f: earlier frames are the builder's absent-particle rows.
                let c = ConversionConfig { particle: slot.len(), ..r.convert.clone() };
                let (zero, zside) = convert_rows(&c, &[]).map_err(|e| bad(e.to_string()))?;
                let mut n = Slot { samples: Vec::with_capacity(spec.frames * SAMPLE), side: BTreeMap::new(), enabled: reserve_ribbon };
                for _ in 0..f {
                    n.samples.extend_from_slice(&zero);
                    for (name, b) in &zside {
                        n.side.entry(name).or_default().extend_from_slice(b);
                    }
                }
                slot.push(n);
            }
            for (pi, st) in slot.iter_mut().enumerate() {
                let c = ConversionConfig { particle: pi, ..r.convert.clone() };
                let (sample, side) = match &segments {
                    Some(segs) => {
                        let seg = segs.get(pi);
                        convert_ribbon(&c, seg.map_or(&[][..], |g| &rows[g.a][..]), seg)
                    }
                    None => convert_rows(&c, rows.get(pi).map_or(&[][..], |rw| &rw[..])),
                }
                .map_err(|e| bad(e.to_string()))?;
                st.enabled |= sample[304..308] != [0; 4] || pairs.is_some_and(|n| pi < n);
                st.samples.extend_from_slice(&sample);
                for (name, b) in side {
                    st.side.entry(name).or_default().extend_from_slice(&b);
                }
            }
        }
    }
    s.input.progress(spec.frames, spec.frames, &format!("{} simulated", spec.key));
    let sim = pack_start.elapsed().as_secs_f64();
    let mut seeds = 0;
    let tv = std::time::Instant::now();
    // Seed variants (PackOptions::variant_seeds): slots live under another native seed.
    if opt.variant_seeds > 0 {
        let (sampled_seeds, added) = variant_slots(&program, spec, opt, context.is_some(), &renderers, &mut slots)?;
        seeds = sampled_seeds;
        notes.push(format!("Seed-variant slots (fwblaze): {sampled_seeds} native root words FNV(source#n) sampled; {} slots added (zero capture samples; \"static\" = renderer floor, no sampled seed made the layer live): {}", added.len(), added.join(" ")));
    }
    // Moving-owner capacity (PackOptions::capacity_hosts).
    if !opt.capacity_hosts.is_empty() {
        let (added, ribbons) = capacity_slots(&program, spec, opt, context.is_some(), &renderers, &mut slots, seeds)?;
        notes.push(format!("Moving-owner capacity (wristcap): {} host(s), each also under {seeds} native root word(s); {} slots added (zero capture samples): {}", opt.capacity_hosts.len(), added.len(), added.join(" ")));
        notes.extend(ribbons);
    }
    let variant = tv.elapsed();
    // ---- records (layer, renderer, particle slot, geometry part order), files.
    let dir = format!("bundles/fx-{}", spec.key);
    let mut parts: Vec<&mesh::Part> = Vec::new();
    let mut effect_records = Vec::new();
    let mut json_records = Vec::new();
    let mut bounds: Vec<([f32; 3], f64)> = Vec::new();
    let mut withheld = Vec::new();
    let mut omitted = Vec::new();
    let frames = spec.frames;
    for (r, slot) in renderers.iter().zip(&slots) {
        let lit_mesh = r.dmesh.as_ref().is_some_and(|(b, _)| b.ps.contains_key("POPCORN_LIGHTING"));
        let tangents = if lit_mesh {
            let mesh = r.props.path("General.Mesh");
            let path = if s.game_exists(&mesh)? { mesh } else { format!("{}_lod0.model", mesh.trim_end_matches(".model")) };
            let groups = crate::map_particles::default_mesh::mesh_tangents(&s.game(&path)?)?;
            need(groups.len() == r.geometry.len(), "original mesh tangent group count")?;
            Some(groups)
        } else { None };
        for (pi, st) in slot.iter().enumerate() {
            if !st.enabled {
                continue;
            }
            // Over the slot's emitted frames, max |size[:3]| and max colour alpha (raw 76).
            let f32_at = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
            let (mut max_size, mut max_alpha) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
            for smp in st.samples.chunks_exact(SAMPLE).filter(|smp| smp[304..308] != [0; 4]) {
                max_size = (16..28).step_by(4).map(|a| f32_at(smp, a).abs()).fold(max_size, f32::max);
                max_alpha = max_alpha.max(f32_at(smp, 48 + 76));
            }
            if r.ribbon.is_some() && max_size == f32::NEG_INFINITY {
                // ribbon: a reserved pair slot that the packing simulation never drew.
                notes.push(format!("Ribbon slot reserved, not drawn in the packing simulation: {}/{}/{pi}", r.layer, r.renderer));
            } else if max_size < 1e-6 {
                notes.push(format!("Unit scale fallback: {}/{}", r.layer, r.renderer));
            }
            if max_alpha < 1e-6 && max_size != f32::NEG_INFINITY {
                notes.push(format!("Preserved source zero alpha: {}/{}", r.layer, r.renderer));
            }
            for (group, g) in r.geometry.iter().enumerate() {
                let part = parts.len();
                parts.push(g);
                if parts.len() > DRAW_LIMIT {
                    // DRAW_LIMIT (was 512); rain: the refusal names the enabled slots and parts per drawn layer.
                    let per: Vec<String> = renderers.iter().zip(&slots).map(|(r, sl)| format!("layer {} renderer {}: {} enabled slots x {} parts", r.layer, r.renderer, sl.iter().filter(|s| s.enabled).count(), r.geometry.len())).collect();
                    return Err(bad(format!("draw record limit (more than {DRAW_LIMIT} records; {})", per.join("; "))));
                }
                let gmax = g.positions.iter().fold(0f64, |a, v| a.max((*v as f64).abs()));
                for smp in st.samples.chunks_exact(SAMPLE) {
                    if smp[304..308] == [0; 4] {
                        continue;
                    }
                    let fl = |i: usize| f32::from_le_bytes(smp[i * 4..i * 4 + 4].try_into().unwrap());
                    let smax = (4..7).fold(0f64, |a, i| a.max((fl(i) as f64).abs()));
                    bounds.push(([fl(0), fl(1), fl(2)], gmax * smax));
                }
                if r.withheld {
                    withheld.push(serde_json::json!({"part": part, "layer": r.layer, "renderer": r.renderer, "particle": pi, "reason": "BillboardingMode 4 capsule UNRESOLVED (not implemented); withheld"}));
                    continue;
                }
                let folder = format!("{dir}/{part}");
                let mut shaders = r.shaders.clone();
                let mut tex = r.textures.clone();
                // package: AxisAligned handled above; soft distance for soft quads.
                let soft_distance = r.props.soft_distance();
                if let Some(d) = soft_distance.filter(|_| (r.quad || opt.soft_all_records) && r.ribbon.is_none()) {
                    out.put(&format!("{folder}/source-soft11.d12"), soft_sidecar(d))?;
                }
                let put_stream = |name: &'static str, magic: &[u8; 8], stride: usize, out: &mut Outputs| -> Result<()> {
                    let b = st.side.get(name).ok_or_else(|| bad(format!("{name} stream")))?;
                    need(b.len() == frames * stride, "per-frame sidecar length")?;
                    let mut v = magic.to_vec();
                    v.extend_from_slice(&(frames as u32).to_le_bytes());
                    v.extend_from_slice(b);
                    out.put(&format!("{folder}/{name}"), v)
                };
                if r.convert.plane5 {
                    put_stream("source-plane5.d12", b"D2FWPL51", 28, out)?;
                    if r.convert.size2d {
                        put_stream(crate::map_particles::PLANE5_SIZE2D, b"D2FWSZ21", 8, out)?;
                    }
                }
                if r.convert.screen_aligned {
                    put_stream("screen-aligned.d12", b"D2BSCR01", 4, out)?;
                    if r.convert.mode == 1 {
                        // camp: axial_quads mode 1 (only path to a screen-aligned mode-1 record).
                        out.put(&format!("{folder}/billboard-mode.d12"), [&b"D2BMOD01"[..], &1u32.to_le_bytes()].concat())?;
                    }
                }
                if r.convert.axis_camera {
                    put_stream("axis-camera.d12", b"D2BAX201", 12, out)?;
                    if !r.default_pair {
                        out.put(&format!("{folder}/billboard-mode.d12"), [&b"D2BMOD01"[..], &r.convert.mode.to_le_bytes()].concat())?;
                    }
                }
                if r.convert.displacement {
                    need(r.atlas.is_none(), "vertex displacement on an atlas record")?;
                    let mut f = s.uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                    f.insert("VERTEX_DISPLACEMENT".into(), "1".into());
                    let sel = s.uber.select(&f, false)?;
                    shaders[0].0 = sel[0].0.clone();
                    // package records the displacement pair (the packaged PS bytes stay the original PS).
                    shaders[0].1 = sel[0].1.clone();
                    shaders[1].1 = sel[1].1.clone();
                    put_stream("vertex-displacement.d12", b"D2VDS001", 20, out)?;
                    tex[8] = s.texture(&r.props.path("VertexDisplacement.DisplacementMap"))?;
                }
                // Original vertex paint + VERTEX_ALPHA=1 VS (after the displacement pair).
                if opt.painted_meshes && !r.quad {
                    if let Some(c) = &g.colors {
                        let mut v = b"D2VCOL01".to_vec();
                        v.extend_from_slice(&((c.len()) as u32).to_le_bytes());
                        for px in c {
                            for x in px {
                                v.extend_from_slice(&((*x as f64 / 255.0) as f32).to_le_bytes());
                            }
                        }
                        out.put(&format!("{folder}/vertex-colors.d12"), v)?;
                        let mut f = s.uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                        f.insert("VERTEX_ALPHA".into(), "1".into());
                        let sel = s.uber.select(&f, false)?;
                        shaders[0] = sel[0].clone();
                    }
                }
                if let Some(a) = r.atlas {
                    let b = st.side.get("atlas.d12").ok_or_else(|| bad("atlas stream"))?;
                    need(b.len() == frames * 36, "atlas stream length")?;
                    let mut v = b"D2ATLS01".to_vec();
                    for w in [frames as u32, a[0], a[1], a[2], a[3], a[4]] {
                        v.extend_from_slice(&w.to_le_bytes());
                    }
                    v.extend_from_slice(b);
                    out.put(&format!("{folder}/atlas.d12"), v)?;
                }
                let mut sp = b"D2SAMP01".to_vec();
                for w in std::iter::once(1).chain(source_addresses(&r.props)) {
                    sp.extend_from_slice(&w.to_le_bytes());
                }
                out.put(&format!("{folder}/samplers.d12"), sp)?;
                let lit = r.normal_map.is_some() || (spec.lit && (r.props.num("FastLit") != 0 || r.props.num("FullLit") != 0));
                let capsule = r.quad && r.convert.axis_camera && r.convert.mode == 4;
                let plain_billboard = r.quad && r.atlas.is_none() && r.ribbon.is_none();
                let lit_plain_billboard = lit && plain_billboard && !capsule;
                let normal = &r.normal_map;
                let lighting = if normal.is_some() { "2" } else { "1" };
                let meditation_fog = (r.layer, r.renderer) == (4, 0)
                    && spec.source.eq_ignore_ascii_case(crate::classfx::paladin_aura::MEDITATION)
                    && r.convert.mode == 0 && soft_distance.is_some();
                // Plane-aligned (mode 5) FastLit Uber billboards have original vertex normal/tangent
                // generation in `plane_lit::corners` for every `source-plane5.d12` + `source-lit.d12` draw.
                let plane5_fastlit = r.convert.mode == 5 && r.convert.plane5;
                let source_fastlit = lit_plain_billboard
                    && (opt.cinematic_fastlit_billboards || meditation_fog || plane5_fastlit)
                    && cinematic_fastlit_billboard(r, arach_spurt);
                if lit_plain_billboard {
                    need(source_fastlit || knight_fire_lit_billboard(&spec.source, r),
                        &format!("unsupported lit billboard {}/{} (mode {}, {})", r.layer, r.renderer, r.convert.mode, r.feature_set))?;
                }
                // source_abi: original billboard shaders for plain quads.
                // ancients-bloom 1212: a SoftParticles default-pair record takes the soft PS (default_pair_ps).
                let pair = if r.default_pair { Some([s.shader_at("vs_popcorn_default_v", 37)?, s.shader_at("ps_popcorn_default_p", default_pair_ps(soft_distance.is_some()))?]) } else { None };
                if let Some(pr) = &pair {
                    // The original default pair replaces the packaged VS/PS everywhere.
                    let mut v = b"D2NVB101".to_vec();
                    v.extend_from_slice(&(frames as u32).to_le_bytes());
                    for (b, _) in pr {
                        v.extend_from_slice(&(b.len() as u32).to_le_bytes());
                        v.extend_from_slice(b);
                    }
                    out.put(&format!("{folder}/billboard-source.d12"), v)?;
                    shaders = pr.clone();
                } else if plain_billboard {
                    // package: ribbon records skip the quad-only sidecars (their sample is the segment).
                    need(r.class == 0 && r.props.num("CorrectDeformation") == 0, "source ABI renderer class")?;
                    let mut f: Features = FEATURE_FLAGS.iter().filter(|(_, p)| r.props.num(p) != 0).map(|(f, _)| (f.to_string(), "1".to_string())).collect();
                    if r.additive {
                        f.insert("POPCORN_ADDITIVE".into(), "1".into());
                    }
                    if lit_plain_billboard {
                        if source_fastlit {
                            if spec.soft_ps && soft_distance.is_some() {
                                f.insert("SOFT_PARTICLES".into(), "1".into());
                            }
                            if r.convert.mode == 1 {
                                use crate::map_particles::fastlit_billboard::{VIEWPOS_NORMALS, VIEWPOS_NORMALS_MAGIC};
                                out.put(&format!("{folder}/{VIEWPOS_NORMALS}"), VIEWPOS_NORMALS_MAGIC.to_vec())?;
                            }
                            if r.convert.mode == 2 {
                                use crate::map_particles::fastlit_billboard::{AXIAL_NORMALS, AXIAL_NORMALS_MAGIC};
                                out.put(&format!("{folder}/{AXIAL_NORMALS}"), AXIAL_NORMALS_MAGIC.to_vec())?;
                            }
                        } else {
                            need(f.len() == 2 && f.contains_key("POPCORN_BLEND") && f.contains_key("POPCORN_BLEND_MASK"), "Knight fire lit billboard feature set")?;
                        }
                        f.insert("POPCORN_LIGHTING".into(), lighting.into());
                    }
                    // The unlit branch
                    // never inserted SOFT_PARTICLES, so billboard-source.d12 (which the reader prefers over the soft
                    // mesh-preview PS) drew the hard PS without t38.
                    let soft_bb = opt.soft_billboards && spec.soft_ps && !lit_plain_billboard && soft_distance.is_some();
                    let soft_sel = if soft_bb {
                        let mut fs = f.clone();
                        fs.insert("SOFT_PARTICLES".into(), "1".into());
                        match s.uber.select(&fs, true) {
                            Ok(sel) => Some(sel),
                            Err(e) => {
                                let n = format!("soft billboard pair not selected: {}; hard billboard pair ({}/{})", e.0, r.layer, r.renderer);
                                if !notes.contains(&n) {
                                    notes.push(n);
                                }
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let sel = match soft_sel {
                        Some(sel) => sel,
                        None => s.uber.select(&f, true)?,
                    };
                    let mut v = b"D2NVB101".to_vec();
                    v.extend_from_slice(&(frames as u32).to_le_bytes());
                    for (b, _) in &sel {
                        v.extend_from_slice(&(b.len() as u32).to_le_bytes());
                        v.extend_from_slice(b);
                    }
                    out.put(&format!("{folder}/billboard-source.d12"), v)?;
                    if lit_plain_billboard {
                        // The reader prioritizes billboard-source. Keep mesh-preview and metadata
                        // on the same original pair so all consumers see the lit VFX76 signature.
                        shaders = sel;
                    }
                }
                // The original ribbon pair of a ribbon record as a sidecar (the accepted Enchant
                // packager's `shader(features, billboard=True)`); the loader draws it as a per-node strip.
                // A pair that cannot be selected is a pack note and the record keeps the former quads (prep review).
                // A `default_pair` ribbon gets billboard-source.d12 too: the loader takes the ribbon sidecar last, so
                // the ribbon pair wins. Ribbons that get the lit pair below keep the former quads (no node normals).
                let mut ribbon_soft_put = false;
                let soft_ribbon_requested = spec.soft_ps && soft_ribbon_on() && soft_distance.is_some();
                if r.ribbon.is_some() {
                    let lit = spec.lit && (r.props.num("FastLit") != 0 || r.props.num("FullLit") != 0);
                    // The original binder reads SoftnessDistance for every SoftParticles renderer, ribbons included.
                    // A SoftParticles ribbon selects its ribbon pair with SOFT_PARTICLES=1 and carries source-soft11.d12;
                    // a soft pair the uber set cannot select keeps the hard pair (pack note). D2R_SOFT_RIBBON=0: former hard pair.
                    let soft_ribbon = soft_ribbon_requested;
                    let mut soft_put = false;
                    let select_variant = |f: &BTreeMap<String, String>, soft: bool| {
                        if soft {
                            let mut f = f.clone();
                            f.insert("SOFT_PARTICLES".into(), "1".into());
                            s.uber.select(&f, true)
                        } else {
                            s.uber.select(f, true)
                        }
                    };
                    let make_ribbon = |soft: bool| crate::map_particles::enchant::ribbon_source(&|n| r.props.num(n), r.additive, lit, frames, &|f| select_variant(f, soft));
                    let mut got = if soft_ribbon { make_ribbon(true).map(|v| v.map(|x| (x, true))) } else { Ok(None) };
                    if soft_ribbon && got.is_err() {
                        let n = format!("soft ribbon pair not selected: {}; hard ribbon pair ({}/{})", got.as_ref().err().map(|e| e.0.clone()).unwrap_or_default(), r.layer, r.renderer);
                        if !notes.contains(&n) {
                            notes.push(n);
                        }
                    }
                    if !matches!(got, Ok(Some(_))) {
                        got = make_ribbon(false).map(|v| v.map(|x| (x, false)));
                    }
                    match got {
                        Ok(Some(((name, v), soft))) => {
                            out.put(&format!("{folder}/{name}"), v)?; // ribbon-source.d12, or ribbon-deform-source.d12 (CorrectDeformation: UV_MODE 1 pair)
                            soft_put |= soft;
                        }
                        Ok(None) => {}
                        Err(e) => {
                            let n = format!("ribbon source pair not selected: {}; former quads ({}/{})", e.0, r.layer, r.renderer);
                            if !notes.contains(&n) {
                                notes.push(n);
                            }
                        }
                    }
                    // An Atlas ribbon (light_cast_2 Runes) gets the UV_MODE 2 ribbon pair + D2RATL01 atlas words (D2R_RIBBON_ATLAS=0: former quads).
                    let make_atlas_ribbon = |soft: bool| crate::map_particles::atlasribbon::ribbon_atlas_source(&|n| r.props.num(n), &|n| r.props.words(n).ok().map(<[u32]>::to_vec), r.additive, lit, frames, &|f| select_variant(f, soft));
                    let mut got = if soft_ribbon { make_atlas_ribbon(true).map(|v| v.map(|x| (x, true))) } else { Ok(None) };
                    if soft_ribbon && got.is_err() {
                        notes.push(format!("soft atlas ribbon pair not selected: {}; hard atlas ribbon pair ({}/{})", got.as_ref().err().map(|e| e.0.clone()).unwrap_or_default(), r.layer, r.renderer));
                    }
                    if !matches!(got, Ok(Some(_))) {
                        got = make_atlas_ribbon(false).map(|v| v.map(|x| (x, false)));
                    }
                    match got {
                        Ok(Some((v, soft))) => {
                            out.put(&format!("{folder}/{}", crate::map_particles::atlasribbon::RIBBON_ATLAS), v)?;
                            soft_put |= soft;
                        }
                        Ok(None) => {}
                        Err(e) => notes.push(format!("atlas ribbon pair not selected: {}; former quads ({}/{})", e.0, r.layer, r.renderer)),
                    }
                    if let Some(d) = soft_distance.filter(|_| soft_put) {
                        out.put(&format!("{folder}/source-soft11.d12"), soft_sidecar(d))?;
                    }
                    ribbon_soft_put = soft_put;
                }
                // soft/soft: original SOFT_PARTICLES=1 PS in mesh-preview.d12.
                let mut ps_blob = shaders[1].0.clone();
                let additive = r.additive || r.default_pair;
                // A default-pair record already holds its soft Default PS (no Uber reselection).
                if let Some(d) = soft_distance.filter(|_| spec.soft_ps && !source_fastlit && !r.default_pair) {
                    if r.ribbon.is_none() {
                        let mut f = s.uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                        f.insert("SOFT_PARTICLES".into(), "1".into());
                        let sel = s.uber.select(&f, r.atlas.is_some())?;
                        need(sel[0].1.sha256 == shaders[0].1.sha256, "soft PS: VS must stay the packaged original VS")?;
                        ps_blob = sel[1].0.clone();
                        shaders[1].1 = sel[1].1.clone();
                    } else if soft_ribbon_requested && !ribbon_soft_put {
                        // Fallback quad ribbon (e.g. lit ribbon or unsupported ribbon sidecar): select SOFT_PARTICLES=1 on mesh-preview.d12.
                        if let Ok(mut f) = s.uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>()) {
                            f.insert("SOFT_PARTICLES".into(), "1".into());
                            if let Ok(sel) = s.uber.select(&f, r.atlas.is_some()) {
                                if sel[0].1.sha256 == shaders[0].1.sha256 {
                                    ps_blob = sel[1].0.clone();
                                    shaders[1].1 = sel[1].1.clone();
                                    out.put(&format!("{folder}/source-soft11.d12"), soft_sidecar(d))?;
                                }
                            }
                        }
                    }
                }
                if capsule && lit {
                    notes.push(format!("Lit BillboardingMode 4 capsule {}/{} packed unlit (capsule: no capsule normals)", r.layer, r.renderer));
                } else if lit {
                    need(!(r.quad && r.convert.mode == 1) || (arach_spurt && source_fastlit), "lit billboarding mode 1 quad: bent normals not ported (UNRESOLVED)")?;
                    if !lit_plain_billboard {
                        // Re-select from the soft pair, preserving independent VS and PS lighting.
                        let mut f = s.uber.decode(&shaders.iter().map(|x| x.1.clone()).collect::<Vec<_>>())?;
                        f.insert("POPCORN_LIGHTING".into(), lighting.into());
                        let sel = s.uber.select(&f, r.atlas.is_some())?;
                        shaders[0] = sel[0].clone();
                        ps_blob = sel[1].0.clone();
                        shaders[1].1 = sel[1].1.clone();
                    }
                    // litside_c.py: D2LIT001, cb4[5].z = NormalWrap.WrapFactor (when NormalWrap), cb4[5].w = 3,
                    // NormalBend flag and factor (recorded, not applied by the material writer).
                    let wrap = if r.props.num("NormalWrap") != 0 { r.props.num("NormalWrap.WrapFactor") } else { 0 };
                    let mut v = b"D2LIT001".to_vec();
                    for w in [wrap, 3, (r.props.num("NormalBend") != 0) as u32, r.props.num("NormalBend.NormalBendingFactor")] {
                        v.extend_from_slice(&w.to_le_bytes());
                    }
                    out.put(&format!("{folder}/source-lit.d12"), v)?;
                }
                if let Some((b, pair)) = &r.dmesh {
                    // standard_mesh_material.py rewrites textures.d12 and mesh-preview.d12 with the
                    // original mesh pair and writes the D2STDM01 marker.
                    shaders = pair.clone();
                    ps_blob = pair[1].0.clone();
                    if let Some(tangents) = &tangents {
                        out.put(&format!("{folder}/{}", crate::map_particles::default_mesh::MESH_TANGENTS), tangents[group].clone())?;
                    }
                    let dmesh_srgb_on = !crate::map_particles::default_mesh::stored_levels_program(&spec.source)
                        && std::env::var("D2R_DMESH_SRGB").map_or(true, |v| v != "0");
                    for (i, p) in b.textures.iter().enumerate() {
                        let native_srgb = i == 0
                            && dmesh_srgb_on
                            && s.game(p).ok().is_some_and(|raw| {
                                raw.get(4) == Some(&62)
                                    && d2r_assets::texture::read_texture(&raw)
                                        .ok()
                                        .and_then(|t| t.source_view_format().ok())
                                        .and_then(|f| crate::map_assets::dxgi_format(f.dxgi_format()))
                                        .is_some()
                            });
                        if (i < 3 && lit_mesh) || native_srgb {
                            // Share the installed blocks and full mip chain across every mesh instance at the entry root
                            // (preserves lit-mesh normal/rough-metal and BC3 sRGB tag 62 outside cpack bundles).
                            tex[i] = s.native_texture_shared(p)?;
                        } else {
                            tex[i] = s.texture(p)?;
                        }
                    }
                    out.put(&format!("{folder}/{}", crate::map_particles::default_mesh::SIDECAR), crate::map_particles::default_mesh::MARKER.to_vec())?;
                }
                let mut t = Vec::new();
                for p in &tex {
                    t.extend_from_slice(&(p.len() as u32).to_le_bytes());
                    t.extend_from_slice(p.as_bytes());
                }
                out.put(&format!("{folder}/textures.d12"), t)?;
                if let Some(path) = normal {
                    let mut data = b"D2NRM001".to_vec();
                    data.extend_from_slice(s.native_texture_shared(path)?.as_bytes());
                    out.put(&format!("{folder}/uber-normal.d12"), data)?;
                }
                if opt.default_mesh_adapter && crate::map_particles::default_mesh::stored_levels_program(&spec.source) {
                    // Native05 (accepted07) source view tags and stored texture levels of the
                    // accepted Energy Shield orb's records; level 0 is the packed PNG (same decoder, same 1024 cap).
                    use crate::map_particles::default_mesh as dm;
                    let names: BTreeMap<String, String> = lock(&s.textures).iter().map(|(p, n)| (n.clone(), p.clone())).collect();
                    let mut slots = Vec::new();
                    for n in &tex {
                        let p = names.get(n).ok_or_else(|| bad(format!("{n}: no source texture path")))?;
                        let dec = |b: &[u8], md: i32| texture::decode(b, md).map(|r| dm::Level { width: r.width, height: r.height, rgba: r.pixels }).map_err(|e| e.0);
                        slots.push(dm::source_levels(&s.game(p)?, 1024, &dec).map_err(|e| bad(format!("{p}: {e}")))?);
                    }
                    out.put(&format!("{folder}/{}", dm::LEVELS_SIDECAR), dm::encode_levels(&slots))?;
                }
                let mut m = b"D2ICE001".to_vec();
                m.extend_from_slice(&(frames as u32).to_le_bytes());
                m.extend_from_slice(&60f32.to_le_bytes());
                for b in [&shaders[0].0, &ps_blob] {
                    m.extend_from_slice(&(b.len() as u32).to_le_bytes());
                    m.extend_from_slice(b);
                }
                let mut material: Vec<u32> = r.ps.iter().chain([&r.physical]).copied().collect();
                if r.default_pair {
                    material[1] = 1;
                    material[28] = 0;
                }
                for w in &material {
                    m.extend_from_slice(&w.to_le_bytes());
                }
                m.extend_from_slice(&st.samples);
                out.put(&format!("{folder}/mesh-preview.d12"), m)?;
                if r.omitted {
                    omitted.push(serde_json::json!({"part": part, "reason": "Standard model material adapter unresolved"}));
                } else {
                    effect_records.push((part as u32, additive, folder.clone()));
                }
                json_records.push(serde_json::json!({
                    "part": part, "folder": folder, "additive": additive, "quad": r.quad, "ribbon": r.ribbon.is_some(),
                    "layer": r.layer, "renderer": r.renderer, "particleIndex": pi,
                    "atlas": r.atlas, "shaders": shaders.iter().map(|x| &x.1).collect::<Vec<_>>(),
                    "featureSetPath": r.feature_set, "shaderTransparencyMode": r.ps[1], "sourceTransparencyMode": r.source_mode,
                    "physicalExposureFlag": r.physical, "samplerAddresses": source_addresses(&r.props),
                    "sourceBaseSample": r.props.num("Blend.BaseSample"), "sourceGradientSample": r.props.num("GradientRemap.Sample"),
                    "shaderAlphaSelector": r.ps[2], "alphaBinding": if r.dmesh.is_some() { crate::map_particles::default_mesh::BINDING } else if r.selector.is_some() { "source-material-name" } else { "legacy-unverified" },
                }));
                if r.default_pair && r.convert.mode == 0 {
                    // live_particles / native_particles select the Default sample fields by this marker.
                    if let Some(j) = json_records.last_mut() {
                        j["defaultBillboard"] = serde_json::json!(DEFAULT_PAIR0);
                    }
                }
                if let Some(rgba) = r.water_tint {
                    if let Some(j) = json_records.last_mut() {
                        j["waterTint1204"] = serde_json::json!(rgba);
                    }
                }
            }
        }
    }
    need(
        !effect_records.is_empty()
            || !parts.is_empty()
            || (opt.omit_standard_mesh && !omitted.is_empty())
            || omitted_liquid
            || omitted_light,
        "no renderable mesh/billboard samples",
    )?;
    // asset.d12 (D2NATIVE).
    let mut a = b"D2NATIVE".to_vec();
    let string = |a: &mut Vec<u8>, s: &str| {
        a.extend_from_slice(&(s.len() as u32).to_le_bytes());
        a.extend_from_slice(s.as_bytes());
    };
    for w in [1u32, parts.len() as u32, 1, 1] {
        a.extend_from_slice(&w.to_le_bytes());
    }
    a.extend_from_slice(&60f32.to_le_bytes());
    a.extend_from_slice(&0f32.to_le_bytes());
    let stem = spec.source.rsplit('/').next().unwrap_or(&spec.source);
    let stem = stem.rsplit_once('.').map_or(stem, |x| x.0);
    string(&mut a, &format!("{stem} | beta source layers"));
    string(&mut a, "Captured source effect");
    a.extend_from_slice(&64u64.to_le_bytes());
    for v in [1f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.] {
        a.extend_from_slice(&v.to_le_bytes());
    }
    for p in &parts {
        string(&mut a, &p.name);
        for _ in 0..3 {
            string(&mut a, "");
        }
        let n = p.positions.len() / 3;
        for w in [n as u32, p.indices.len() as u32, 0] {
            a.extend_from_slice(&w.to_le_bytes());
        }
        for i in 0..n {
            for v in p.positions[3 * i..3 * i + 3].iter().chain(&p.normals[3 * i..3 * i + 3]).chain(&p.uvs[2 * i..2 * i + 2]) {
                a.extend_from_slice(&v.to_le_bytes());
            }
            for w in [0u32, 0, 0, 0] {
                a.extend_from_slice(&w.to_le_bytes());
            }
            for v in [1f32, 0., 0., 0.] {
                a.extend_from_slice(&v.to_le_bytes());
            }
        }
        for i in &p.indices {
            a.extend_from_slice(&i.to_le_bytes());
        }
    }
    out.put(&format!("{dir}/asset.d12"), a)?;
    // effect.d12 (D2FXSC01): bounds = animated positions +- min(radius, 50).
    let (mut lo, mut hi) = if bounds.is_empty() {
        ([0.0; 3], [0.0; 3])
    } else {
        ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3])
    };
    for (p, r) in &bounds {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i] as f64 - r.min(50.));
            hi[i] = hi[i].max(p[i] as f64 + r.min(50.));
        }
    }
    need(
        has_effect_pack_output(effect_records.len(), opt.omit_standard_mesh, omitted.len(), omitted_light),
        "no renderable mesh/billboard samples",
    )?;
    let mut e = b"D2FXSC01".to_vec();
    e.extend_from_slice(&(effect_records.len() as u32).to_le_bytes());
    e.extend_from_slice(&((frames as f64 / 60.) as f32).to_le_bytes());
    for v in lo.iter().chain(&hi) {
        e.extend_from_slice(&(*v as f32).to_le_bytes());
    }
    for (part, add, folder) in &effect_records {
        for w in [*part, *add as u32, folder.len() as u32] {
            e.extend_from_slice(&w.to_le_bytes());
        }
        e.extend_from_slice(folder.as_bytes());
    }
    out.put(&format!("{dir}/effect.d12"), e)?;
    notes.sort();
    notes.dedup();
    let mut ribbon_layers: Vec<usize> = renderers.iter().filter(|r| r.ribbon.is_some()).map(|r| r.layer).collect();
    ribbon_layers.dedup();
    let mut json = serde_json::json!({
        "id": spec.key, "source": spec.source, "asset": format!("fx-{}", spec.key), "draws": effect_records.len(), "frames": frames,
        "notes": notes, "materialPolicy": "source-material-v3", "atlasPolicy": "source-grid-v1", "samplerPolicy": "source-samplers-v1",
        "visibilityFallback": false, "drawLimit": DRAW_LIMIT, "ribbonLayers": ribbon_layers, "records": json_records,
        "prepared1130": {"chain": "pvm capture -> owned_builder + package + source_abi + soft/soft (Rust port)", "softPS": spec.soft_ps},
    });
    if !ribbon_layers.is_empty() {
        // package.py with ribbon layers: source-modes-v1 / live-segments-v1 (captured camera policy).
        json["ribbonModePolicy"] = "source-modes-v1".into();
        json["ribbonSlotPolicy"] = "live-segments-v1".into();
    }
    if !withheld.is_empty() {
        json["withheld1121"] = withheld.into();
    }
    if opt.omit_standard_mesh {
        json["omittedUnsupported149"] = omitted.into();
        json["renderedDraws"] = effect_records.len().into();
    }
    if let Some(h) = &opt.host {
        json["prepared1130"]["host"] = h.0.label().into();
    }
    out.put(&format!("{dir}/effect.json"), serde_json::to_vec_pretty(&json).map_err(bad)?)?;
    if times() {
        let all = pack_start.elapsed().as_secs_f64();
        eprintln!("pack times {}: capture simulation {sim:.2} s, seed variants {seeds} in {:.2} s, records and files {:.2} s, all {all:.2} s", spec.key, variant.as_secs_f64(), all - sim - variant.as_secs_f64());
    }
    Ok(effect_records.len())
}

/// times (prep, root 22:35 first-start time): `D2R_PACK_TIMES=1` prints one stage-time line per packed
/// program (stderr). Output bytes do not change.
/// first: a lock that ignores poisoning (a panicking worker already fails the conversion).
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// first: worker count from `env` (1 = one after another, the former path; unset = `auto` of the
/// machine's threads), at most `items`.
pub fn workers(env: &str, items: usize, auto: impl Fn(usize) -> usize) -> usize {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let w = match std::env::var(env) {
        Ok(v) => v.trim().parse::<usize>().unwrap_or(1),
        Err(_) => auto(threads),
    };
    w.clamp(1, items.max(1))
}
/// first C3: texture decode threads (`D2R_TEXTURE_WORKERS`, 1 = off; default half the threads, 2-8).
pub const TEXTURE_WORKERS_ENV: &str = "D2R_TEXTURE_WORKERS";
pub fn texture_workers(items: usize) -> usize {
    workers(TEXTURE_WORKERS_ENV, items, |t| (t / 2).clamp(2, 8))
}

pub fn times() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PACK_TIMES").is_ok_and(|v| v.trim() == "1"))
}

fn has_effect_pack_output(effect_records: usize, omit_standard_mesh: bool, omitted_standard: usize, omitted_light: bool) -> bool {
    effect_records > 0 || (omit_standard_mesh && omitted_standard > 0) || omitted_light
}

/// SHA-1 hex (texture names of the 862 builder: `sha1(lower path)[:16]`).
/// capsule: the native mode-4 (Capsule) billboarder's 6 vertices as a template in the frame
/// [Axis0 | side | up] (`map_particles::capsule`): e0+side, e1+side, e1-side, e0-side, e0+up, e1-up with
/// e0/e1 = +-Axis0/2; native index order and default UVs (Firewall lane, fixture
/// capsule04-position-proof02.json). The UV flag producer is UNRESOLVED (UV0 = HYPOTHESIS).
/// Consecutive seeds without a new slot that end the [`variant_slots`] sampling (AUTHORED).
pub const VARIANT_QUIET: u32 = 16;
/// Seeds [`variant_slots`] simulates at once on scoped threads (AUTHORED).
pub const VARIANT_BATCH: u32 = 8;
/// Most seeds [`variant_slots`] samples per program (AUTHORED bound on the pack time).
pub const VARIANT_CAP: u32 = 256;
/// fwblaze seed-variant slots of one program. (1) STATIC floor: every non-ribbon renderer gets slot 0
/// enabled, whether or not any simulated seed made its layer live, so no layer the program can make live
/// lacks a record (pack by program structure). (2) SAMPLED slot counts: the host simulation runs under native
/// root words `root_word_policy(source, n)`, n = 0, 1, ... (at least `opt.variant_seeds`, then until
/// [`VARIANT_QUIET`] consecutive seeds raise no layer's most-live count, at most [`VARIANT_CAP`]);
/// each renderer gets as many enabled slots as its layer had live particles at once under any seed. Slots
/// the capture never filled get the builder's absent-particle rows for every frame. Returns the seeds run
/// and "layer/renderer/slot" of each slot it enabled (the live path draws its own particles; cast prints
/// one line for an instance with more live particles in a layer than records).
fn variant_slots(program: &Arc<EffectProgram>, spec: &EffectSpec, opt: &PackOptions, object_context: bool, renderers: &[Renderer], slots: &mut [Vec<Slot>]) -> Result<(u32, Vec<String>)> {
    let layers = program.layers.len();
    let mut most = vec![0usize; layers];
    let (mut n, mut quiet) = (0u32, 0u32);
    let sample = opt.host.as_ref().is_none_or(|h| h.0.reseeded(0).is_some());
    // Most live particles per layer under one seed (the host simulation, as the capture).
    let run = |n: u32| -> Result<Vec<usize>> {
        let _lod = d2r_particles::pvm::lod::fixed_scope();
        let root_word = pvm::set::root_word_policy(&spec.source, n as u64);
        let host = opt.host.as_ref().and_then(|h| h.0.reseeded(root_word));
        let mut inst = match &host {
            Some(h) => h.0.instance(program.clone()).map_err(|e| bad(format!("{}: seed variant {n}: {e}", spec.key)))?,
            None => capture_instance(program.clone(), InstanceConfig { seed: pvm::SeedPolicy::Native { root_word }, ..spec.sim.clone() }).map_err(|e| bad(format!("{e:?}")))?,
        };
        if object_context {
            inst.set_object_context(true); // The effect's context model
        }
        let mut m = vec![0usize; layers];
        for f in 0..spec.frames {
            let tick = if let Some(h) = &host {
                h.0.before_frame(&mut inst, f);
                h.0.tick_frame(&mut inst, f)
            } else {
                inst.tick_frame(1.0 / 60.0)
            };
            tick.map_err(|e| bad(format!("{}: seed variant {n}: {e:?}", spec.key)))?;
            for (l, x) in m.iter_mut().enumerate() {
                *x = (*x).max(inst.alive(l));
            }
        }
        Ok(m)
    };
    // Seeds run in batches of VARIANT_BATCH on scoped threads (independent instances); the stop rule is
    // applied in seed order after each batch, so the seeds run and the result do not depend on the threads.
    while sample && n < VARIANT_CAP && (n < opt.variant_seeds || quiet < VARIANT_QUIET) {
        if d2r_assets::stop::requested() {
            return Err(bad(format!("{}: {} (seed variants)", spec.key, d2r_assets::stop::STOPPED)));
        }
        let batch: Vec<u32> = (n..(n + VARIANT_BATCH).min(VARIANT_CAP)).collect();
        let results: Vec<Result<Vec<usize>>> = std::thread::scope(|sc| {
            let handles: Vec<_> = batch.iter().map(|&k| sc.spawn(move || run(k))).collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(bad("seed variant worker panicked")))).collect()
        });
        for m in results {
            let m = m?;
            let before = most.clone();
            for (x, y) in most.iter_mut().zip(&m) {
                *x = (*x).max(*y);
            }
            quiet = if most == before { quiet + 1 } else { 0 };
            n += 1;
        }
    }
    let mut added = Vec::new();
    for (r, slot) in renderers.iter().zip(slots.iter_mut()) {
        if r.ribbon.is_some() {
            continue; // ribbon slots are segments (live-segments-v1), not particles
        }
        let want = most[r.layer].max(1);
        while slot.len() < want {
            let c = ConversionConfig { particle: slot.len(), ..r.convert.clone() };
            let (zero, zside) = convert_rows(&c, &[]).map_err(|e| bad(e.to_string()))?;
            let mut z = Slot { samples: Vec::with_capacity(spec.frames * SAMPLE), side: BTreeMap::new(), enabled: false };
            for _ in 0..spec.frames {
                z.samples.extend_from_slice(&zero);
                for (name, b) in &zside {
                    z.side.entry(name).or_default().extend_from_slice(b);
                }
            }
            slot.push(z);
        }
        for (pi, st) in slot.iter_mut().enumerate().take(want) {
            if !st.enabled {
                st.enabled = true;
                added.push(format!("{}/{}/{pi}{}", r.layer, r.renderer, if most[r.layer] == 0 { " static" } else { "" }));
            }
        }
    }
    Ok((n, added))
}

/// Slot counts of the [`PackOptions::capacity_hosts`] simulations. Every host runs the
/// spec's frames as given and under the native root words `root_word_policy(source, n)`, n < `seeds` (the
/// `variant_seeds` sampling), when it has [`EffectSimulation::reseeded`]; each non-ribbon renderer gets as many enabled
/// slots as its layer had live particles at once in any of these runs (never fewer than before). Slots the
/// capture never filled carry the builder's absent-particle rows. Ribbon renderers keep their slots: their layer's
/// most live points is returned as a note (an upper bound of its segments). Returns the added
/// "layer/renderer/slot" names and the ribbon notes.
fn capacity_slots(program: &Arc<EffectProgram>, spec: &EffectSpec, opt: &PackOptions, object_context: bool, renderers: &[Renderer], slots: &mut [Vec<Slot>], seeds: u32) -> Result<(Vec<String>, Vec<String>)> {
    let layers = program.layers.len();
    let run = |host: &SimulationHost, label: &str| -> Result<Vec<usize>> {
        // The bias is
        // per thread, so each capacity worker thread runs at LOD bias 0 under every Vfx Quality tier.
        let _lod = d2r_particles::pvm::lod::fixed_scope();
        let mut inst = host.0.instance(program.clone()).map_err(|e| bad(format!("{}: {label}: {e}", spec.key)))?;
        if object_context {
            inst.set_object_context(true); // The effect's context model
        }
        let mut m = vec![0usize; layers];
        for f in 0..spec.frames {
            host.0.before_frame(&mut inst, f);
            host.0.tick_frame(&mut inst, f).map_err(|e| bad(format!("{}: {label}: {e:?}", spec.key)))?;
            host.0.after_frame(&inst, f);
            for (l, x) in m.iter_mut().enumerate() {
                *x = (*x).max(inst.alive(l));
            }
        }
        Ok(m)
    };
    let mut jobs: Vec<(SimulationHost, String)> = Vec::new();
    // A host whose complete simulation input equals an earlier host's gives the same per-layer counts
    // (also under every reseeded root word, which replaces only the seed), so it does not run again. The result is
    // a maximum over the runs, so the slots and the pack bytes are unchanged; only repeated work is dropped.
    let (mut inputs, mut same) = (std::collections::BTreeSet::new(), 0usize);
    for (h, host) in opt.capacity_hosts.iter().enumerate() {
        if let Some(input) = host.0.sim_input() {
            if !inputs.insert(input) {
                same += 1;
                continue;
            }
        }
        jobs.push((host.clone(), format!("capacity host {h}")));
        for n in 0..seeds {
            if let Some(r) = host.0.reseeded(pvm::set::root_word_policy(&spec.source, n as u64)) {
                jobs.push((r, format!("capacity host {h} seed {n}")));
            }
        }
    }
    if times() {
        eprintln!("pack wristmove {}: {} capacity host(s), {same} with the input of an earlier host not run again, {} simulation(s)", spec.key, opt.capacity_hosts.len(), jobs.len());
    }
    let mut most = vec![0usize; layers];
    for batch in jobs.chunks(VARIANT_BATCH as usize) {
        if d2r_assets::stop::requested() {
            return Err(bad(format!("{}: {} (capacity hosts)", spec.key, d2r_assets::stop::STOPPED)));
        }
        let results: Vec<Result<Vec<usize>>> = std::thread::scope(|sc| {
            let handles: Vec<_> = batch.iter().map(|job| sc.spawn(move || run(&job.0, &job.1))).collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(bad("capacity worker panicked")))).collect()
        });
        for m in results {
            for (x, y) in most.iter_mut().zip(&m?) {
                *x = (*x).max(*y);
            }
        }
    }
    let (mut added, mut ribbons) = (Vec::new(), Vec::new());
    for (r, slot) in renderers.iter().zip(slots.iter_mut()) {
        if r.ribbon.is_some() && !opt.capacity_ribbons {
            ribbons.push(format!("Moving-owner ribbon {}/{} (wristcap): at most {} live points at once (segments <= points), {} slots kept", r.layer, r.renderer, most[r.layer], slot.len()));
            continue;
        }
        let want = if r.ribbon.is_some() {
            let want = most[r.layer].saturating_sub(1); // Joined pairs <= points - 1
            ribbons.push(format!("Moving-owner ribbon {}/{} (rock-ribbon): at most {} live points at once, slots {} -> {}", r.layer, r.renderer, most[r.layer], slot.len(), want.max(slot.len())));
            want
        } else {
            most[r.layer]
        };
        while slot.len() < want {
            let c = ConversionConfig { particle: slot.len(), ..r.convert.clone() };
            let (zero, zside) = convert_rows(&c, &[]).map_err(|e| bad(e.to_string()))?;
            let mut z = Slot { samples: Vec::with_capacity(spec.frames * SAMPLE), side: BTreeMap::new(), enabled: false };
            for _ in 0..spec.frames {
                z.samples.extend_from_slice(&zero);
                for (name, b) in &zside {
                    z.side.entry(name).or_default().extend_from_slice(b);
                }
            }
            slot.push(z);
        }
        for (pi, st) in slot.iter_mut().enumerate().take(want) {
            if !st.enabled {
                st.enabled = true;
                added.push(format!("{}/{}/{pi}", r.layer, r.renderer));
            }
        }
    }
    Ok((added, ribbons))
}

pub fn capsule_part() -> Vec<mesh::Part> {
    vec![mesh::Part {
        name: "renderer capsule".into(),
        positions: vec![0.5, 1., 0., -0.5, 1., 0., -0.5, -1., 0., 0.5, -1., 0., 0.5, 0., 1., -0.5, 0., -1.],
        normals: [0., 0., -1.].repeat(6),
        uvs: vec![1., 1., 1., 1., 0., 0., 0., 0., 1., 0., 0., 1.],
        indices: vec![0, 1, 2, 2, 3, 0, 3, 4, 0, 1, 5, 2],
        colors: None,
    }]
}

pub fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

#[cfg(test)]
mod uber_mesh_fresnel_tests {
    use super::*;

    const MESH: &str = "vfx/materials/Diablo_Uber_Mesh.pkma";
    const FIRE_CAST: &str = "data/hd/vfx/particles/overlays/sorceress/fire_cast_1/vfx_fire_cast_1.particles";
    const BONE_SPIRIT: &str = "data/hd/vfx/particles/missiles/bone_spirit/vfx_bone_spirit.particles";
    const METEOR: &str = "data/hd/vfx/particles/missiles/meteor/vfx_meteor.particles";

    fn spec(path: &str) -> EffectSpec {
        EffectSpec {
            key: "fresnel".into(),
            source: path.into(),
            frames: 1,
            sim: InstanceConfig { allow_reference_stubs: true, ..Default::default() },
            soft_ps: true,
            atlas_screen_aligned: false,
            lit: false,
            withhold_capsule_quads: false,
        }
    }

    #[test]
    fn only_double_sided_true_in_the_uber_mesh_family_changes() {
        let options = PackOptions::default();
        for family in [MESH, "vfx/materials/Diablo_Default_Mesh.pkma", "vfx/materials/Diablo_Uber_Billboard.pkma"] {
            for word in [0, 1, 0x100, 1f32.to_bits(), u32::MAX] {
                for enabled in [false, true] {
                    let mut ps = [u32::MAX; 28];
                    ps[15] = word;
                    let mut expected = ps;
                    if enabled && family == MESH && word == u32::MAX {
                        expected[15] = 1;
                    }
                    options.apply_uber_mesh_fresnel(&mut ps, family, enabled);
                    assert_eq!(ps, expected);
                }
            }
        }
    }

    #[test]
    fn program_override_precedes_general_switch_and_keeps_cache_identity() {
        let defaults = PackSwitches::defaults();
        let original = PackSwitches::from_vars(|k| (k == UBER_MESH_FRESNEL_ENV).then(|| "0".into()));
        assert_eq!(defaults.pack_rev_tag(), original.pack_rev_tag() + UBER_MESH_FRESNEL_TAG);
        assert_eq!(defaults.pack_params(), original.pack_params() + UBER_MESH_FRESNEL_TAG);
        for value in ["", "0", "1", "true"] {
            let switch = PackSwitches::from_vars(|k| (k == UBER_MESH_FRESNEL_ENV).then(|| value.to_owned()));
            let expected = if value == "0" { &original } else { &defaults };
            assert_eq!(switch.pack_rev_tag(), expected.pack_rev_tag());
            assert_eq!(switch.pack_params(), expected.pack_params());
        }
        let spec = spec(BONE_SPIRIT);
        let sig = |opt: &PackOptions, enabled| job_sig_with_fresnel(&spec, opt, enabled).unwrap();
        let mut opt = PackOptions::default();
        let raw = sig(&opt, false);
        let general = sig(&opt, true);
        assert_ne!(raw, general);
        assert_eq!(job_sig(&spec, &opt).unwrap(), sig(&opt, uber_mesh_fresnel_on()));

        // Armageddon explicitly requests raw words on opt-out and all three Boolean words on opt-in.
        for normalize in [false, true] {
            opt.set_uber_mesh_fresnel_override(normalize);
            assert_eq!(sig(&opt, false), sig(&opt, true));
            assert_ne!(sig(&opt, true), general);
            assert_eq!(sig(&opt, true) == raw, !normalize);
            for enabled in [false, true] {
                let mut ps = [u32::MAX; 28];
                opt.apply_uber_mesh_fresnel(&mut ps, MESH, enabled);
                assert_eq!(&ps[13..=15], &[if normalize { 1 } else { u32::MAX }; 3]);
            }
        }
        // An existing explicit normalization request still wins.
        opt.set_uber_mesh_fresnel_override(false);
        assert!(opt.uber_fresnel_bools && !opt.raw_uber_mesh_fresnel);
    }

    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn installed_uber_mesh_fresnel_preserves_shader_pairs_masks_and_soft_depth() {
        let game = d2r_assets::gamefiles::init_from_env().unwrap().expect("D2R_GAME_FILES");
        let session = direct::DirectSession::new(std::path::Path::new(".")).unwrap();
        let opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            ..Default::default()
        };
        let mut raw = opt.clone();
        raw.set_uber_mesh_fresnel_override(false);
        let yes = u32::MAX;
        for (path, layer, ri, vs, ps, flags, soft) in [
            (BONE_SPIRIT, 2, 0, 1550, 1358, [yes, yes, yes], false),
            (METEOR, 2, 1, 1544, 1160, [0, yes, 0], false),
            (METEOR, 2, 2, 1743, 1375, [yes, yes, yes], true),
            (FIRE_CAST, 12, 0, 1743, 1375, [yes, yes, yes], true),
        ] {
            let spec = spec(path);
            let effect = direct::bind_direct_effect(&session, &spec, &opt).unwrap();
            let baseline = direct::bind_direct_effect(&session, &spec, &raw).unwrap();
            let binding = effect.direct_pvm.as_ref().unwrap();
            let renderer = renderer_props(&binding.program, layer).unwrap().into_iter().find(|r| r.ri == ri).unwrap();
            assert_eq!(renderer.class, 2);
            assert_eq!(renderer.feature_set, MESH);
            let names = ["Fresnel.ApplyToColor", "Fresnel.ApplyToAlpha", "Fresnel.DoubleSided"];
            assert_eq!(names.map(|name| renderer.props.num(name)), flags);
            let index = binding.templates.iter().position(|t| t.convert.layer == layer && t.convert.renderer == ri).unwrap();
            let record = &effect.records[index];
            let reference = &baseline.records[index];
            assert_eq!(record.vs, reference.vs);
            assert_eq!(record.ps, reference.ps);
            for ((family, key), sha) in shaders::MESH.into_iter().zip([vs, ps]).zip([&record.vs.2, &record.ps.2]) {
                let bytes = game.read(&format!("data/hd/shaders/{family}.bin")).unwrap();
                assert_eq!(sha, &shaders::at(&bytes, family, key).unwrap().1.sha256);
            }
            assert_eq!(record.files.contains_key("source-soft11.d12"), soft);
            let mut expected = reference.material;
            assert_eq!(&expected[52..64], &flags.map(u32::to_le_bytes).concat()[..]);
            if flags[2] == yes && uber_mesh_fresnel_on() {
                expected[60..64].copy_from_slice(&1u32.to_le_bytes());
            }
            assert_eq!(record.material, expected);
        }
    }
}

#[cfg(test)]
mod weighted_mesh_depth_tests {
    use super::*;
    use crate::map_particles::default_mesh as dm;

    const ICE: &str = "data/hd/vfx/particles/missiles/ice_break_small/fx_ice_break_sml.particles";

    fn spec(path: &str) -> EffectSpec {
        EffectSpec {
            key: "weightedsurface".into(),
            source: path.into(),
            frames: 1,
            sim: InstanceConfig { allow_reference_stubs: true, ..Default::default() },
            soft_ps: true,
            atlas_screen_aligned: false,
            lit: false,
            withhold_capsule_quads: false,
        }
    }

    fn options() -> PackOptions {
        PackOptions {
            soft_all_records: true, soft_billboards: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            ..Default::default()
        }
    }

    #[test]
    fn weighted_mesh_depth_requires_both_requests_and_valid_distance() {
        let mut effect = spec(ICE);
        let mut opts = options();
        let mut props = RendererProperties {
            numeric: ["Diffuse", "SoftParticles"].map(|k| (k.to_owned(), vec![u32::MAX])).into(),
            strings: [("Diffuse.DiffuseMap".to_owned(), WHITE.to_owned())].into(),
        };
        for mode in [1, 3, 4] {
            for (enabled, all, soft) in [(true, true, true), (true, false, true), (true, true, false), (false, true, true)] {
                props.numeric.insert("SoftParticles".into(), vec![u32::from(enabled)]);
                opts.soft_all_records = all;
                effect.soft_ps = soft;
                for d in [0.25f32, 0., -1., f32::NAN, f32::INFINITY, f32::from_bits(1)] {
                    props.numeric.insert("SoftParticles.SoftnessDistance".into(), vec![d.to_bits()]);
                    let mut b = dm::bind(mode, &|n| props.num(n), &|n| props.path(n), false, false).unwrap();
                    let vs = b.vs.clone();
                    let mut ps = b.ps.clone();
                    if mode == 3 && enabled && all && soft && d == 0.25 {
                        ps.insert("SOFT_PARTICLES".into(), "1".into());
                    }
                    bind_weighted_mesh_depth(&mut b, &props, &effect, &opts);
                    assert_eq!(b.vs, vs);
                    assert_eq!(b.ps, ps);
                }
            }
        }
    }

    #[test]
    #[ignore = "installed game files and default cast options"]
    fn installed_weighted_mesh_depth_and_opaque_control() {
        let game = d2r_assets::gamefiles::init_from_env().unwrap().expect("D2R_GAME_FILES");
        let session = direct::DirectSession::new(std::path::Path::new(".")).unwrap();
        let bins = dm::FAMILIES.map(|f| game.read(&format!("data/hd/shaders/{f}.bin")).unwrap());
        for (path, layer, ri, vs, hard, soft, distance) in [
            (ICE, 29, 0, 4, 4, 12, Some(0.25)),
            (dm::SAND_MAGGOT_BURROW, 1, 0, 28, 6, 14, Some(1.0)),
            (dm::SAND_MAGGOT_BURROW, 1, 1, 28, 2, 2, None),
        ] {
            let effect = spec(path);
            let mut opts = options();
            let current = direct::bind_direct_effect(&session, &effect, &opts).unwrap();
            opts.soft_all_records = false;
            let reference = direct::bind_direct_effect(&session, &effect, &opts).unwrap();
            let binding = current.direct_pvm.as_ref().unwrap();
            let renderer = renderer_props(&binding.program, layer).unwrap().into_iter().find(|r| r.ri == ri).unwrap();
            assert!(dm::is_family(&renderer.feature_set));
            assert_eq!(renderer.props.soft_distance(), distance);
            let index = binding.templates.iter().position(|t| t.convert.layer == layer && t.convert.renderer == ri).unwrap();
            let a = &reference.records[index];
            let b = &current.records[index];
            assert!(b.files.contains_key(dm::SIDECAR));
            assert!(!a.files.contains_key("source-soft11.d12"));
            assert_eq!(b.files.get("source-soft11.d12").map(|v| v.to_vec()), distance.map(soft_sidecar));
            assert_eq!(a.material, b.material);
            assert_eq!(a.vs, b.vs);
            assert_eq!(reference.textures[index], current.textures[index]);
            for (stage, key, actual) in [(0, vs, &b.vs.2), (1, hard, &a.ps.2), (1, soft, &b.ps.2)] {
                assert_eq!(actual, &shaders::at(&bins[stage], dm::FAMILIES[stage], key).unwrap().1.sha256);
            }
        }
    }

    #[test]
    #[ignore = "installed game files and default cast options"]
    fn installed_soft_secondary_and_mask_match_source() {
        let game = d2r_assets::gamefiles::init_from_env().unwrap().expect("D2R_GAME_FILES");
        let session = direct::DirectSession::new(std::path::Path::new(".")).unwrap();
        let family = "ps_popcorn_uber_mesh_p";
        let billboard = "ps_popcorn_uber_billboard_p";
        for (path, layer, ri, stage, key, ops) in [
            (ICE, 53, 0, billboard, 3501, [0, 0, 0]),
            ("data/hd/vfx/particles/missiles/meteor/vfx_meteor.particles", 2, 2, family, 1375, [3, 1, 0]),
            ("data/hd/vfx/particles/overlays/sorceress/fire_cast_1/vfx_fire_cast_1.particles", 12, 0, family, 1375, [3, 0, 1]),
        ] {
            let current = direct::bind_direct_effect(&session, &spec(path), &options()).unwrap();
            let binding = current.direct_pvm.as_ref().unwrap();
            let renderer = renderer_props(&binding.program, layer).unwrap().into_iter().find(|r| r.ri == ri).unwrap();
            let index = binding.templates.iter().position(|t| t.convert.layer == layer && t.convert.renderer == ri).unwrap();
            let record = &current.records[index];
            assert_eq!(record.ps.2, shaders::at(&game.read(&format!("data/hd/shaders/{stage}.bin")).unwrap(), stage, key).unwrap().1.sha256, "{path} L{layer} R{ri}");
            assert_eq!(record.files["source-soft11.d12"].as_ref(), soft_sidecar(renderer.props.soft_distance().unwrap()).as_slice());
            for (slot, field) in [(1, "Blend.TextureBlend"), (2, "BlendMask.Mask")] {
                let source = renderer.props.path(field);
                assert!(!source.is_empty());
                assert_eq!(current.textures[index][slot], std::path::Path::new(&source));
            }
            assert_eq!([4, 5, 8].map(|i| u32::from_le_bytes(record.material[i * 4..i * 4 + 4].try_into().unwrap())), ops);
        }
    }
}

#[cfg(test)]
mod props_tests {
    #[test]
    fn soft_depth_selects_shader_and_sidecar_together() {
        let mut props = super::RendererProperties {
            numeric: ["Diffuse", "MonsterFade", "Transparent", "SoftParticles"].map(|k| (k.to_owned(), vec![1])).into(),
            strings: [("Diffuse.DiffuseMap".to_owned(), super::WHITE.to_owned())].into(),
        };
        let key = "SoftParticles.SoftnessDistance";
        assert_eq!(props.soft_distance(), None);
        props.numeric.insert(key.into(), vec![]);
        assert_eq!(props.soft_distance(), None);
        for enabled in [false, true] {
            props.numeric.insert("SoftParticles".into(), vec![u32::from(enabled)]);
            for d in [0.0, -0.0, -1.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, f32::from_bits(1), 3.0] {
                props.numeric.insert(key.into(), vec![d.to_bits()]);
                let resolved = props.soft_distance();
                let soft = enabled && d == 3.0;
                assert_eq!(resolved, soft.then_some(3.0));
                assert_eq!(super::default_pair0_props(&props, false).is_ok(), !soft);
                assert!(super::default_pair0_props(&props, true).is_ok());
                assert_eq!(super::default_pair_ps(resolved.is_some()), if soft { super::DEFAULT_SOFT_PS } else { super::DEFAULT_PS });
                assert_eq!(resolved.map(super::soft_sidecar), soft.then(|| b"D2SOFT11\x00\x00\x40\x40".to_vec()));
            }
        }
    }

    /// Count authored soft requests separately from supported renderers. Report
    /// unbound programs and layers so an incomplete scan stays visible.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES), CPU particle property census"]
    fn installed_soft_depth_census() {
        let game = d2r_assets::gamefiles::require();
        let (mut programs, mut unbound, mut skipped_layers) = (0, 0, 0);
        let (mut renderers, mut active, mut rejected) = (0, 0, 0);
        for path in game.paths().filter(|p| p.ends_with(".particles")) {
            let bytes = game.read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
            let Ok(program) = super::EffectProgram::bind(&bytes) else {
                unbound += 1;
                continue;
            };
            programs += 1;
            for li in 0..program.layers.len() {
                let Ok(sources) = super::renderer_props(&program, li) else {
                    skipped_layers += 1;
                    continue;
                };
                for r in sources {
                    renderers += 1;
                    let flag = r.props.num("SoftParticles");
                    if let Some(distance) = r.props.soft_distance() {
                        assert_ne!(flag & 0xff, 0);
                        assert!(distance > 0.0 && distance.is_finite() && distance.recip().is_finite());
                        active += 1;
                    } else if flag != 0 {
                        rejected += 1;
                        let raw = r.props.numeric.get("SoftParticles.SoftnessDistance").and_then(|v| v.first()).copied().map(f32::from_bits);
                        eprintln!("soft depth disabled {path} layer {li} renderer {} {} flag {flag:#x} distance {raw:?}", r.ri, r.feature_set);
                    }
                }
            }
        }
        eprintln!("soft depth programs {programs}, unbound {unbound}, skipped layers {skipped_layers}, renderers {renderers}, active {active}, disabled requests {rejected}");
        assert!(active > 0 && renderers > active);
    }

    /// b15 coverage: prints the texture, mask and UV properties of every renderer of the terror-zone ash
    /// program as the installed file stores them (the same `renderer_props` the builder packs from).
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn ash_renderer_mask_and_uv_properties() {
        let g = d2r_assets::gamefiles::require();
        dump(&g.read("data/hd/vfx/particles/env/vis/vfx_act4_mesa_vis_ash.particles").unwrap(), false);
    }
    /// A23: the rain program of `weather_effects.json` (`rain`): layers, attributes (the weather code sets
    /// the exported `intensity`), unresolved functions and every renderer property.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn rain_program_properties() {
        let g = d2r_assets::gamefiles::require();
        dump(&g.read("data/hd/vfx/particles/env/common/weather/rain.particles").unwrap(), true);
    }
    fn dump(bytes: &[u8], all: bool) {
        let program = super::EffectProgram::bind(bytes).unwrap();
        eprintln!("layers {}; unresolved functions {:?}", program.layers.len(), program.unresolved_functions);
        for (li, l) in program.layers.iter().enumerate() {
            if all {
                eprintln!("layer {li} id {} renderers {} attributes {:?}", l.id, l.renderers.len(), l.attribute_defaults.iter().map(|(n, v)| format!("{n}={:?}", v.map(f32::from_bits))).collect::<Vec<_>>());
            }
        }
        for li in 0..program.layers.len() {
            for s in super::renderer_props(&program, li).unwrap() {
                eprintln!("layer {li} renderer {} class {} feature set {}", s.ri, s.class, s.feature_set);
                for (k, v) in &s.props.numeric {
                    let keep = ["Mask", "UV", "Texture", "Atlas", "Billboard", "Soft", "Mesh", "Geometry", "Transparen", "Blend", "Alpha", "Fresnel", "Depth"].iter().any(|w| k.contains(w));
                    if keep || all {
                        eprintln!("  {k} = {v:?} {}", s.props.strings.get(k).map(String::as_str).unwrap_or(""));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod packkey_tests {
    /// With none of the switches set, the pvm and off-switch tokens are empty and the shared pack
    /// tokens are exactly the default-ON pack revisions (paladin packrev; lit-mesh-maggot,
    /// omit-liq, nat-mips, omit-stencil, omit-liqrib, dmesh-color0) and the shared format version.
    /// The default configuration is decided by the readers' own decision functions with every variable
    /// unset, so the process environment (a set switch, a cleared `D2R_*`) does not change the verdict. Each switch
    /// set to its non-default value changes exactly its own token.
    #[test]
    fn pack_switch_tokens_are_empty_by_default() {
        use super::PackSwitches as S;
        const DEFAULT_REV: &str = " turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0 render-host-v1 uber-normal-v1 soft-depth-v2 uber-mesh-fresnel-v1";
        let d = S::defaults();
        assert_eq!(d.pvm_params(), "");
        assert_eq!(d.flight_tag(), "");
        assert_eq!(d.pack_rev_tag(), DEFAULT_REV);
        assert_eq!(d.pack_params(), DEFAULT_REV);
        let set = |name: &'static str, value: &'static str| S::from_vars(move |k| (k == name).then(|| value.to_string())).pack_params();
        let cases = [
            (S::ENVS[0], "1", " turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", " shape-v29"),
            (S::ENVS[1], "all", " turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", " update-context-all"),
            (S::ENVS[2], "0", " typedint-off turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[3], "off", " atlas-off turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[4], "0", " flight-host-off turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[5], "0", " soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[6], "0", " turb-native lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[7], "0", " turb-native soft-ribbon omit-liq nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[8], "0", " turb-native soft-ribbon lit-mesh-maggot nat-mips omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[9], "0", " turb-native soft-ribbon lit-mesh-maggot omit-liq omit-stencil omit-liqrib dmesh-color0", ""),
            (S::ENVS[10], "0", " turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-liqrib dmesh-color0", ""),
            (S::ENVS[11], "0", " turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil dmesh-color0", ""),
            (S::ENVS[12], "0", " turb-native soft-ribbon lit-mesh-maggot omit-liq nat-mips omit-stencil omit-liqrib", ""),
        ];
        for (name, value, rest, pvm) in cases {
            // pvm tokens sit between the off-switch tokens and the pack revision tokens.
            let want = if pvm.is_empty() { rest.to_string() } else { format!("{pvm}{rest}") };
            assert_eq!(set(name, value), format!("{want} render-host-v1 uber-normal-v1 soft-depth-v2 uber-mesh-fresnel-v1"), "{name}={value}");
        }
        // The cast entry names the tokens of the switches in effect and no pvm token the process did not switch on.
        let live = S::from_env();
        let params = String::from_utf8(d2r_assets::prepared::Preparer::params(&crate::map_particles::cast::CastSorc(vec![36]))).unwrap();
        assert_eq!(params.contains(" shape-v29"), live.shape_v29, "{params}");
        assert_eq!(params.contains(" update-context-all"), live.update_context, "{params}");
        assert!(params.contains(&live.pack_rev_tag()), "{params}");
    }

    /// In an installed program with samplers, every sampler
    /// index stored at bind time names the sampler the run-time lookup (`funcs::target_sampler`: object operand ->
    /// external binding name -> first layer sampler of that name) finds, and a call without an index has no such
    /// sampler. So the switch changes no sampler and no pack byte. Under `D2R_PVM_SAMPLER=0` no call has an
    /// index, and the lookup is the only path.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn sampler_index_names_the_runtime_sampler() {
        let g = d2r_assets::gamefiles::require();
        let path = "data/hd/vfx/particles/missiles/meteor_target_indicator/vfx_meteor_target_indicator.particles";
        let program = d2r_particles::pvm::EffectProgram::bind(&g.read(path).unwrap()).unwrap();
        let (mut indexed, mut calls) = (0usize, 0usize);
        for layer in &program.layers {
            for p in [&layer.init, &layer.physics, &layer.time_fixed, &layer.time_varying] {
                for ins in p.instructions.iter().filter(|i| i.op == 0x53) {
                    calls += 1;
                    let by_name = (ins.o[1] != u32::MAX)
                        .then(|| p.externals.iter().find(|b| b.slot == ins.o[1] as u16))
                        .flatten()
                        .filter(|b| !b.name.is_empty())
                        .and_then(|b| layer.samplers.iter().position(|s| s.name == b.name));
                    match ins.sampler_index {
                        Some(i) => {
                            indexed += 1;
                            assert_eq!(Some(usize::from(i.get() - 1)), by_name, "{path}: stored index vs run-time lookup");
                        }
                        None if std::env::var_os("D2R_PVM_SAMPLER").is_none_or(|s| s != "0") => {
                            assert_eq!(by_name, None, "{path}: a call that names a sampler got no index");
                        }
                        None => {}
                    }
                }
            }
        }
        eprintln!("packkey sampler: {indexed} indexed of {calls} calls");
        assert!(calls > 0 && program.layers.iter().any(|l| !l.samplers.is_empty()), "{path}: a program with samplers and calls");
    }
}

#[cfg(test)]
mod wristmove_tests {
    use super::{FollowTrack, EffectSimulation};
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy};

    fn follow(source: &str, poses: &[([f32; 3], [f32; 4])], sim: InstanceConfig) -> FollowTrack {
        FollowTrack { sim, poses: poses.into(), source: source.into() }
    }

    /// Two capacity hosts with the same instance configuration and pose words have the same
    /// simulation input whatever their source label, also after reseeding (which replaces only the seed); a
    /// different pose word, pose count or seed gives a different input, so such a host still runs.
    #[test]
    fn follow_hosts_with_equal_input_share_one_run() {
        let still = [([0.0f32; 3], [0.0, 0.0, 0.0, 1.0]); 4];
        let sim = InstanceConfig { seed: SeedPolicy::Reference, ..Default::default() };
        let a = follow("necromage cld neutral hand 0", &still, sim.clone());
        let b = follow("necromage cld dead hand 0", &still, sim.clone());
        assert!(a.sim_input().is_some());
        assert_eq!(a.sim_input(), b.sim_input());
        let (ra, rb) = (a.reseeded(7).unwrap(), b.reseeded(7).unwrap());
        assert_eq!(ra.0.sim_input(), rb.0.sim_input());
        assert_ne!(ra.0.sim_input(), a.sim_input());
        let mut moved = still;
        moved[3].0[0] = -0.5;
        assert_ne!(a.sim_input(), follow("x", &moved, sim.clone()).sim_input());
        assert_ne!(a.sim_input(), follow("x", &still[..3], sim.clone()).sim_input());
        let native = InstanceConfig { seed: SeedPolicy::Native { root_word: 7 }, ..sim };
        assert_ne!(a.sim_input(), follow("x", &still, native).sim_input());
        // A host that states no input (the trait default) always runs.
        assert!(super::EffectFlight { sim: InstanceConfig::default(), velocity: [0.0; 3], q: [0.0, 0.0, 0.0, 1.0], range_s: None }.sim_input().is_none());
    }
}

#[cfg(test)]
mod standard_mesh_cpack_tests {
    use super::{has_effect_pack_output, pack_with, EffectFlight, EffectSpec, PackOptions, Session, SimulationHost};
    use crate::map_particles::ParticleEffect;
    use d2r_assets::prepared::{Cache, Inputs, InstalledGame, Mode, Outputs, Preparer};
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn pure_standard_mesh_omitted_guard_admits_zero_record_pack() {
        assert!(!has_effect_pack_output(0, false, 0, false));
        assert!(!has_effect_pack_output(0, false, 1, false));
        assert!(!has_effect_pack_output(0, true, 0, false));
        assert!(has_effect_pack_output(0, true, 1, false));
        assert!(has_effect_pack_output(1, false, 0, false));
        assert!(has_effect_pack_output(0, false, 0, true));
    }

    struct StandardOnlyPack(&'static str, &'static str);
    impl Preparer for StandardOnlyPack {
        fn kind(&self) -> String {
            "standard-only-cpack-test".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn label(&self) -> String {
            format!("Pure Standard mesh cpack test ({})", self.0)
        }
        fn params(&self) -> Vec<u8> {
            self.1.as_bytes().to_vec()
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
            let session = Session::new(input, "standard_only_test")?;
            let spec = EffectSpec {
                key: self.0.to_owned(),
                source: self.1.to_owned(),
                frames: 4,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false,
            };
            let flight = EffectFlight {
                sim: spec.sim.clone(),
                velocity: [0.0, 0.0, 15.0],
                q: [0.0, 0.0, 0.0, 1.0],
                range_s: Some(1.0),
            };
            let opt = PackOptions {
                host: Some(SimulationHost(Arc::new(flight))),
                soft_all_records: true,
                painted_meshes: true,
                axial_quads: true,
                default_mesh_adapter: true,
                omit_standard_mesh: true,
                ..Default::default()
            };
            let draws = pack_with(&session, &spec, &opt, out)?;
            assert_eq!(draws, 0, "{}: pure Standard mesh program packs 0 draws", self.1);
            session.write_textures(out)
        }
    }

    #[test]
    fn installed_cpack_accepts_pure_standard_mesh_omitted_programs() {
        let Some(_game) = d2r_assets::gamefiles::active()
            .or_else(|| d2r_assets::gamefiles::init_from_env().ok().flatten())
        else {
            return;
        };
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let scratch = std::env::temp_dir().join(format!("cpack-std-only-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let pack = StandardOnlyPack("mslopl", "data/hd/vfx/particles/missiles/mslopl/vfx_mslopl.particles");
        let entry = Cache::open(&scratch.join("cache"), Mode::On)
            .unwrap()
            .ensure(&pack, &InstalledGame)
            .unwrap();
        let meta: serde_json::Value =
            serde_json::from_slice(&entry.read("bundles/fx-mslopl/effect.json").unwrap()).unwrap();
        assert_eq!(meta["draws"], 0);
        assert_eq!(meta["renderedDraws"], 0);
        assert!(meta["omittedUnsupported149"].as_array().is_some_and(|a| !a.is_empty()), "{meta}");
        let load_root = scratch.join("load");
        for name in entry.files.keys() {
            let dst = load_root.join(name);
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::write(&dst, entry.read(name).unwrap()).unwrap();
        }
        let effect = ParticleEffect::load(pack.1, &load_root.join("bundles/fx-mslopl"), &load_root).unwrap();
        assert!(effect.records.is_empty());
        let _ = std::fs::remove_dir_all(&scratch);
    }
}

#[cfg(test)]
#[path = "softribbon_tests.rs"]
mod softribbon_tests;

/// The town portal program's layers with every renderer
/// property (`probe_tp` lines), for the dark inner layer and the height of the user's retail comparison.
#[cfg(test)]
mod town_portal_probe {
    use super::*;
    /// waypoint batch: writes the game files named in `PARTICLE_PACK_PROBE_FILES` (comma separated) under
    /// `PARTICLE_PACK_PROBE_OUT` for offline inspection (definition JSONs; nothing is committed).
    #[test]
    #[ignore]
    fn probe_dump_files() {
        let gf = d2r_assets::gamefiles::require();
        let out = std::path::PathBuf::from(std::env::var("PARTICLE_PACK_PROBE_OUT").unwrap());
        for f in std::env::var("PARTICLE_PACK_PROBE_FILES").unwrap_or_default().split(',').map(str::trim).filter(|f| !f.is_empty()) {
            match gf.read(f) {
                Ok(b) => {
                    let to = out.join(f);
                    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                    std::fs::write(&to, &b).unwrap();
                    println!("probe_files {f}: {} bytes", b.len());
                }
                Err(e) => println!("probe_files {f}: {e}"),
            }
        }
    }
    #[test]
    #[ignore]
    fn probe_town_portal_layers() {
        let gf = d2r_assets::gamefiles::require();
        let f = std::env::var("PARTICLE_PACK_PROBE_PROGRAM").unwrap_or("data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff.particles".into());
        let bytes = gf.read(&f).unwrap();
        for extra in ["data/hd/objects/vfx_only/town_portal/skeleton/town_portal.skeleton", "data/hd/objects/vfx_only/town_portal/town_portal_state_machine.json", "data/hd/objects/vfx_only/town_portal/model/torso.model", "data/hd/objects/vfx_only/town_portal/model/head.model"] {
            match gf.read(extra) {
                Ok(b) if extra.ends_with(".skeleton") => match d2r_assets::gr2::Reader::new(&b).map_err(|e| e.to_string()).and_then(|mut r| d2r_assets::skeleton::read_skeleton(&mut r).map_err(|e| e.to_string())) {
                    Ok(sk) => {
                        for (i, bone) in sk.bones.iter().enumerate() {
                            println!("probe_tp bone {i} {:?} parent {} t {:?} q {:?} s {:?}", bone.name, bone.parent, bone.local.translation, bone.local.rotation, bone.local.scale);
                        }
                    }
                    Err(e) => println!("probe_tp {extra}: parse {e}"),
                },
                Ok(b) if extra.ends_with(".json") => println!("probe_tp {extra}: {}", String::from_utf8_lossy(&b)),
                Ok(b) => println!("probe_tp {extra}: {} bytes", b.len()),
                Err(e) => println!("probe_tp {extra}: read {e}"),
            }
        }
        let program = EffectProgram::bind(&bytes).unwrap();
        let model = program.model();
        for li in 0..program.layers.len() {
            let uid = &program.layers[li].source_uid;
            let name = model.objects.iter().find(|o| o.uid_is(uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default();
            let Ok(rs) = renderer_props(&program, li) else { println!("probe_tp layer {li} {name:?}: no renderers"); continue };
            for r in rs {
                println!("probe_tp layer {li} {name:?} renderer {} class {} {}", r.ri, r.class, r.feature_set);
                for (k, v) in &r.props.numeric {
                    let fl: Vec<String> = v.iter().map(|w| format!("{:.4}", f32::from_bits(*w))).collect();
                    println!("probe_tp   {k} = {v:?} f32 {fl:?} {}", r.props.strings.get(k).map_or("", String::as_str));
                }
            }
        }
    }
}
