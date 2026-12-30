//! The class-independent item effects of drawn units (the
//! Fallen torch flame, torch), moved unchanged from the d2r-es viewer (map-viewer/monsters.rs) into the
//! engine so that one copy serves every host:
//! - the d2r-es viewer installs these functions in its scene hook table (main.rs, unchanged call sites; monsters.rs
//!   re-exports them);
//! - a host without a table (the connected client, d2r-client `world`) opts in with [`use_engine_item_fx`];
//!   `scene_hooks::{extend_catalogue_actors, item_fx_frame}` then call them. Without the opt-in a hostless
//!   scene stays inert (tests, batches).
//!
//! Only change against the moved text: a unit "exists" when it is in the local registry (the viewer simulation) OR in
//! the external unit store (`map_external_units`, the server units the connected client draws). The viewer
//! registry-only check removed every external unit's torch pose each frame.
//!
//! Off switches: `D2R_MONSTER_TORCH=0` (torch model and flame, every host, unchanged), `D2R_CLIENT_ITEM_FX=0`
//! (the hostless opt-in only: the client draws the torch model without its flame, as before this change).
//! Evidence page: `wiki/Technical/Retail combat boundary.md` (torch section), wiki/Monsters/Fallen torch and
//! equipment FX174.

use crate::map_units::with_units;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A hostless scene (no `scene_hooks` table) runs these item effects.
static ENGINE_HOST: AtomicBool = AtomicBool::new(false);

/// The hostless off switch, read once.
pub fn client_item_fx_switch() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CLIENT_ITEM_FX").map_or(true, |v| v.trim() != "0"))
}

/// A host without a scene hook table (the connected client) runs the engine item effects; false (and nothing is
/// enabled) under `D2R_CLIENT_ITEM_FX=0`. Call before the scene opens.
pub fn use_engine_item_fx() -> bool {
    let on = client_item_fx_switch();
    ENGINE_HOST.store(on, Ordering::Release);
    println!("classfx engine item effects (torch flame) for the hostless scene: {}", if on { "on" } else { "OFF (D2R_CLIENT_ITEM_FX=0)" });
    on
}

/// The hostless scene runs the engine item effects ([`use_engine_item_fx`] was called and not switched off).
pub fn engine_item_fx_on() -> bool {
    ENGINE_HOST.load(Ordering::Acquire)
}

/// A drawn unit is alive: in the local unit registry or in the external (server) unit store.
pub fn unit_exists(id: u64) -> bool {
    match crate::map_external_units::external_key(id) {
        Some(key) => crate::map_external_units::with_external_units(|e| e.get(key).is_some()),
        None => with_units(|r| r.units().iter().any(|u| u.id == id)),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The Fallen torch flame, as approved in wiki/Monsters/Fallen torch and
// equipment FX174 (human-placement174 "Placement looks correct", human-motion174 "Looks usable").
//
// * Program: the torch item's `torch_flame` entity, `vfx_item_misc_torch_flame.particles` (SOURCE torch.json), packed
//   by the prep packaging port into the prepared entry [`TORCH_ENTRY`] (nothing game-derived ships) and added to
//   the start catalogue ([`extend_catalogue_torch`]).
// * Placement: `entity local (0, 2.25, 0) x translate bone x torch world` of every drawn unit's torch
//   (`map_cows::item_fx_poses`); the torch world is the approved placement (identity attachment entry x
//   L_weapon_attach x unit world).
// * Run: one live instance per torch unit through cast (`CastFx::equipment_fx`, overlay lifecycle) with
//   owner motion `ItemFxFollow`; effect.isRunning while the unit exists; hard kill when the unit leaves the
//   registry (hardKillOnDestroy=true, SOURCE).
// * HYPOTHESES / UNRESOLVED (FX174 notEstablished): `__a_MonsterState` 1 for the unit's life including its corpse
//   (the explicit inspection input of the approved captures; the native producer is UNRESOLVED); owner velocity 0
//   (no original effect.velocity provider); the root scale of the unit is not carried by the owner pose; no torch
//   light (original light allocation UNRESOLVED, none added); seed = cast host policy (FNV of program + serial).
// `D2R_MONSTER_TORCH=0` withholds the torch model and flame.

/// Prepared cache entry of the torch flame program.
pub const TORCH_ENTRY: &str = "torch-flame";
const TORCH_REPORT: &str = "torch-report.json";
/// The flame bundle key.
const TORCH_KEY: &str = "1160torchflame";

/// Pack simulation of the flame: the owner at the origin with identity rotation, effect.isRunning true,
/// `__a_MonsterState` 1 (the FX174 inspection input), one 60 Hz tick per frame.
#[derive(Clone, Debug)]
struct TorchHost {
    sim: d2r_particles::pvm::InstanceConfig,
}
impl crate::prepared::packaging::EffectSimulation for TorchHost {
    fn instance(&self, program: Arc<d2r_particles::pvm::EffectProgram>) -> Result<d2r_particles::pvm::EffectInstance, String> {
        crate::map_particles::cast::new_instance(program, self.sim.clone()).map_err(|e| format!("{e:?}"))
    }
    fn before_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, _frame: usize) {
        inst.set_owner_pose([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
        inst.set_effect_running(true);
        let _ = inst.set_host_int("__a_MonsterState", 1);
    }
    fn label(&self) -> String {
        format!("torch identity owner, isRunning true, __a_MonsterState 1 (FX174 inspection input), sim {:?}", self.sim)
    }
    fn reseeded(&self, root_word: u32) -> Option<crate::prepared::packaging::SimulationHost> {
        let sim = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(crate::prepared::packaging::SimulationHost(Arc::new(Self { sim })))
    }
}

fn torch_spec() -> crate::prepared::packaging::EffectSpec {
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
    crate::prepared::packaging::EffectSpec {
        key: TORCH_KEY.into(),
        source: crate::map_cows::APPROVED_ITEM_VFX[0].into(),
        frames: 600,
        sim: InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() },
        soft_ps: true,
        atlas_screen_aligned: false,
        lit: false,
        withhold_capsule_quads: false,
    }
}

/// The torch flame entry: the cast pack options (soft records, painted meshes, axial/capsule quads, default mesh
/// adapter, variant seeds as the casts), host [`TorchHost`].
pub struct TorchFlame;
impl d2r_assets::prepared::Preparer for TorchFlame {
    fn kind(&self) -> String {
        TORCH_ENTRY.into()
    }
    fn version(&self) -> u32 {
        3 // v2 may already be virtual in entries1204.bin. Rebuild once with physical effect files.
    }
    fn label(&self) -> String {
        "Fallen torch flame".into()
    }
    fn params(&self) -> Vec<u8> {
        // shape_frame tag: own key under D2R_SHAPE_FRAME=0.
        format!("variants{} {}{}{}", crate::map_particles::cast::variant_seeds(), crate::prepared::packaging::EffectSimulation::label(&TorchHost { sim: torch_spec().sim }), d2r_particles::pvm::bind::shape_frame_tag(), crate::prepared::packaging::pack_rev_tag()).into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
        use crate::prepared::packaging;
        let s = packaging::Session::new(input, "torch")?;
        let spec = torch_spec();
        let host = packaging::SimulationHost(Arc::new(TorchHost { sim: spec.sim.clone() }));
        let opt = packaging::PackOptions { host: Some(host), soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true, variant_seeds: crate::map_particles::cast::variant_seeds(), ..Default::default() };
        let row = match packaging::pack_with(&s, &spec, &opt, out) {
            Ok(n) => serde_json::json!({"key": spec.key, "source": spec.source, "records": n}),
            Err(e) => serde_json::json!({"key": spec.key, "source": spec.source, "refused": e.0}),
        };
        s.write_textures(out)?;
        // ParticleEffect needs a directory tree for record listings and texture paths. Streaming one
        // output keeps the entire entry on disk even when it fits in the compact cache.
        out.put_streamed(TORCH_REPORT, serde_json::to_vec_pretty(&[row]).map_err(|e| d2r_assets::Error(e.to_string()))?)
    }
}

/// Direct in-memory PVM binding for the Fallen torch flame (0 disk files, eliminates
/// `torch-flame@*` ~5.94 MiB / 125 files). Off: `D2R_TORCH_DIRECT_PVM=0` or `D2R_CAST_DIRECT_PVM=0`.
pub const TORCH_DIRECT_PVM_ENV: &str = "D2R_TORCH_DIRECT_PVM";

fn torch_direct_pvm_on() -> bool {
    crate::prepared::packaging::direct::direct_pvm_on()
        && std::env::var(TORCH_DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

fn torch_options() -> crate::prepared::packaging::PackOptions {
    crate::prepared::packaging::PackOptions {
        soft_all_records: true,
        painted_meshes: true,
        axial_quads: true,
        default_mesh_adapter: true,
        ..Default::default()
    }
}

/// Bind `torch.particles` directly into an in-memory `ParticleEffect` (0 disk files).
pub(crate) fn bind_torch_direct(root: &std::path::Path) -> Result<std::sync::Arc<crate::map_particles::ParticleEffect>, String> {
    use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect_in};
    let legacy = root.join(".local/extracted");
    let session = DirectSession::shared(&legacy).map_err(|e| e.0)?;
    let spec = torch_spec();
    let opt = torch_options();
    bind_direct_effect_in(&session, &spec, &opt, None, "torch").map_err(|e| e.0)
}

/// Scene start (base catalogue, before it is shared): the flame program (direct in-memory PVM by default,
/// or prepared `torch-flame` under `D2R_TORCH_DIRECT_PVM=0`) and ambient actor effects. Every failure
/// is one console line and leaves the actor drawn without its effect.
pub fn extend_catalogue_torch(cat: &mut crate::map_particles::Catalogue, root: &std::path::Path) {
    extend_catalogue_actor_ambient(cat, root);
    if !crate::map_monsters::enabled() || !crate::map_cows::torch_on() || !crate::map_monsters::kind_enabled("fallen1") {
        return;
    }
    let source = crate::map_cows::APPROVED_ITEM_VFX[0];
    if torch_direct_pvm_on() {
        let t0 = std::time::Instant::now();
        match bind_torch_direct(root) {
            Ok(e) => {
                println!(
                    "906 monster torch flame loaded ({} template records, direct in {:.0} ms, 0 disk files; {TORCH_DIRECT_PVM_ENV}=0: prepared {TORCH_ENTRY}); {}",
                    e.records.len(),
                    t0.elapsed().as_secs_f64() * 1e3,
                    TORCH_POLICY
                );
                let e = cat.effects.entry(source.to_string()).or_insert(e).clone();
                crate::effect_preload::preload(&root.join(".local/extracted"), source, e); // Load the program off the frame thread
            }
            Err(e) => println!("906 monster torch flame WITHHELD (direct: {e})"),
        }
        return;
    }
    let entry = (|| -> Result<d2r_assets::prepared::Entry, String> {
        let cache = d2r_assets::prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("preparation off (D2R_PREPARED=0)")?;
        let src = d2r_assets::prepared::source_or(vec![root.join(".local/extracted")]);
        cache.ensure(&TorchFlame, src.as_ref()).map_err(|e| e.0)
    })();
    let entry = match entry {
        Ok(e) => e,
        Err(e) => return println!("906 monster torch flame WITHHELD (prepared entry {TORCH_ENTRY}: {e})"),
    };
    match load_prepared_torch(&entry, source) {
        Ok(e) => {
            println!("906 monster torch flame loaded ({} records, prepared {TORCH_ENTRY}); {}", e.records.len(), TORCH_POLICY);
            let e = cat.effects.entry(source.to_string()).or_insert(e).clone();
            crate::effect_preload::preload(&root.join(".local/extracted"), source, e); // Load the program off the frame thread
        }
        Err(e) => println!("906 monster torch flame WITHHELD ({e})"),
    }
}

fn load_prepared_torch(entry: &d2r_assets::prepared::Entry, source: &str) -> Result<Arc<crate::map_particles::ParticleEffect>, String> {
    let bytes = entry.read(TORCH_REPORT).map_err(|e| format!("report: {e}"))?;
    let report: Vec<serde_json::Value> = serde_json::from_slice(&bytes).map_err(|e| format!("report: {e}"))?;
    let [row] = report.as_slice() else { return Err("report rows".into()) };
    if let Some(reason) = row["refused"].as_str() {
        return Err(format!("pack: {reason}"));
    }
    crate::map_particles::ParticleEffect::load(source, &entry.dir.join("bundles").join(format!("fx-{TORCH_KEY}")), &entry.dir)
        .map_err(|e| format!("bundle load: {e}"))
}

/// Policies printed with the flame (console and the first instance's cast report).
const TORCH_POLICY: &str = "torch: SOURCE torch.json torch_flame entity (translate bone, local (0, 2.25, 0), hardKillOnDestroy) on the approved FX174 placement (identity attachment x L_weapon_attach x unit world); HYPOTHESIS __a_MonsterState 1 for the unit's life incl. its corpse (FX174 inspection input; native producer UNRESOLVED); UNRESOLVED owner velocity 0 (no original effect.velocity provider), unit root scale not carried by the owner pose, no torch light (original light allocation UNRESOLVED); HOST POLICY cast seed; D2R_MONSTER_TORCH=0 off";

/// Live flame instances: ((unit, program), instance serial).
static TORCH_FX: Mutex<Vec<((u64, String), u64)>> = Mutex::new(Vec::new());
/// Counters (started, hard kills, start retries) for the play report.
static TORCH_COUNTS: Mutex<(u64, u64, u64)> = Mutex::new((0, 0, 0));

/// Every frame (scene, after the casts of this tick): a flame instance for every drawn torch that has none, a hard
/// kill for every instance whose unit left the registry. A start failure (cast effects not installed yet) retries
/// next frame; the first failure is printed.
pub fn item_fx_frame(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path) {
    actor_ambient_fx_frame(s, root);
    use crate::map_cows as mc;
    if !mc::torch_on() {
        return;
    }
    let exists = |id: u64| unit_exists(id); // Registry or external (server) unit
    mc::retain_item_fx_poses(&exists);
    let poses = mc::item_fx_poses();
    let Ok(mut live) = TORCH_FX.lock() else { return };
    let mut counts = TORCH_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    // Hard kill (hardKillOnDestroy) of the instances whose unit is gone, and prune stale serials
    // after a world reopen (`s.casts` was rebuilt empty on the new `WorldScene`).
    live.retain(|((unit, _), serial)| {
        let in_streamer = s.casts.iter().any(|f| f.serial() == *serial);
        if exists(*unit) && in_streamer {
            return true;
        }
        if let Some(fx) = s.casts.iter_mut().find(|f| f.serial() == *serial) {
            fx.hard_kill();
            counts.1 += 1;
        }
        false
    });
    for ((unit, program), pose) in poses {
        if live.iter().any(|(k, _)| k.0 == unit && k.1 == program) || !s.catalogue.effects.contains_key(&program) {
            continue;
        }
        let motion = Arc::new(mc::ItemFxFollow::new(unit, &program, &pose));
        let u = crate::map_particles::castapi::EffectUnit {
            missile: None,
            program: program.clone(),
            anchor: motion.anchor,
            delay_s: 0.0,
            life_s: f32::MAX,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion,
            running_for_life: false,
            hide_at_end: false,
            light: false,
            label: format!("Fallen torch flame (torch, unit {unit})"),
            host_ints: vec![("__a_MonsterState".into(), 0.0, 1)],
            seed: None,
            policies: vec![TORCH_POLICY.into()],
            model_missile: false,
        };
        match crate::map_particles::cast::CastFx::equipment_fx(root, &s.catalogue, u) {
            Ok(fx) => {
                if counts.0 == 0 {
                    println!("906 monster torch flame first instance: unit {unit} at {:?}", [pose.world[12], pose.world[13], pose.world[14]]);
                }
                counts.0 += 1;
                live.push(((unit, program), fx.serial()));
                s.casts.push(fx);
            }
            Err(e) => {
                if counts.2 == 0 {
                    println!("906 monster torch flame not started yet ({e}); retried each frame");
                }
                counts.2 += 1;
            }
        }
    }
}

/// torch receipt (play report `monsters.torch`).
pub fn torch_report() -> serde_json::Value {
    let c = TORCH_COUNTS.lock().map(|c| *c).unwrap_or_default();
    serde_json::json!({"on": crate::map_cows::torch_on(), "offSwitch": "D2R_MONSTER_TORCH=0", "started": c.0, "hardKills": c.1, "startRetries": c.2, "live": TORCH_FX.lock().map(|l| l.len()).unwrap_or(0), "policy": TORCH_POLICY})
}

// ---------------------------------------------------------------------------------------------------------------
// Ambient actor effects
// (`ObjectEffectDefinitionComponent` and `VfxDefinitionComponent`) for Tyrael's wings (`tyrael1/2/3`),
// Hadriel's wings (`malachai`), and Willowisp (`willowisp1..7`).
//
// * Packed into prepared entry `actorfx-ambient` using `packaging::pack_with_context` with each entity's
//   authored `.model` and `context_mesh_override` where the program names the default sphere (`tyrael1`,
//   `malachai`; matching `bestiary_fx.rs`).
// * Live instances follow each drawn unit via `ActorAmbientFxFollow` (`CastFx::equipment_fx`)
//   and skin the hidden `PartMesh` into `OBJFX_SIDE` on matching mesh records each frame.
// * Off switch: `D2R_ACTOR_AMBIENT_FX=0`.

pub const ACTOR_AMBIENT_ENTRY: &str = "actorfx-ambient";
const ACTOR_AMBIENT_REPORT: &str = "actorfx-report.json";

/// Whether `program` requires `EffectProgram::bind_object_model()` at live load time
/// (Tyrael / Hadriel wings whose `General.Mesh` names the default sphere rather than empty).
pub fn needs_context_override(program: &str) -> bool {
    crate::map_cows::ACTOR_AMBIENT_FX
        .iter()
        .any(|s| s.context_override && s.program.eq_ignore_ascii_case(program))
        || crate::map_cows::ambient_fx::registered_for_program(program).is_some_and(|s| s.context_override)
}

fn ambient_effect_spec(spec_row: &crate::map_cows::ActorAmbientFxSpec, frames: usize) -> crate::prepared::packaging::EffectSpec {
    crate::prepared::packaging::EffectSpec {
        key: spec_row.key.into(),
        source: spec_row.program.into(),
        frames,
        sim: d2r_particles::pvm::InstanceConfig {
            native_axes: true,
            allow_reference_stubs: true,
            ..d2r_particles::pvm::InstanceConfig::default()
        },
        soft_ps: true,
        atlas_screen_aligned: false,
        lit: true,
        withhold_capsule_quads: false,
    }
}

fn ambient_pack_options(spec_row: &crate::map_cows::ActorAmbientFxSpec) -> crate::prepared::packaging::PackOptions {
    crate::prepared::packaging::PackOptions {
        axial_quads: true,
        painted_meshes: true,
        soft_all_records: true,
        default_mesh_adapter: true,
        ribbon_slots_power_of_two: true,
        variant_seeds: 1,
        context_mesh_override: spec_row.context_override,
        ..Default::default()
    }
}

/// Bind one ambient program in memory; a lit bind that is refused is retried unlit.
fn bind_ambient_direct(
    session: &crate::prepared::packaging::direct::DirectSession,
    spec_row: &crate::map_cows::ActorAmbientFxSpec,
) -> Result<Arc<crate::map_particles::ParticleEffect>, d2r_assets::Error> {
    use crate::prepared::packaging::{self, direct::bind_direct_effect_in};
    let spec = ambient_effect_spec(spec_row, 1);
    let opt = ambient_pack_options(spec_row);
    bind_direct_effect_in(session, &spec, &opt, spec_row.context_model, ACTOR_AMBIENT_ENTRY).or_else(|_| {
        let unlit = packaging::EffectSpec { key: format!("{}-unlit", spec_row.key), lit: false, ..spec };
        bind_direct_effect_in(session, &unlit, &opt, spec_row.context_model, ACTOR_AMBIENT_ENTRY)
    })
}

pub struct ActorAmbientFx;

impl d2r_assets::prepared::Preparer for ActorAmbientFx {
    fn kind(&self) -> String {
        ACTOR_AMBIENT_ENTRY.into()
    }
    fn version(&self) -> u32 {
        2
    }
    fn label(&self) -> String {
        "Actor ambient effects (Tyrael/Hadriel wings, Izual spirit, Willowisp, Druid spirits)".into()
    }
    fn params(&self) -> Vec<u8> {
        format!(
            "actorfx1204-v2 {}{}",
            d2r_particles::pvm::bind::shape_frame_tag(),
            crate::prepared::packaging::pack_rev_tag()
        )
        .into_bytes()
    }
    fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
        use crate::prepared::packaging;
        let s = packaging::Session::new(input, "actorfx")?;
        let mut rows = Vec::new();
        for spec_row in crate::map_cows::ACTOR_AMBIENT_FX {
            let spec = ambient_effect_spec(&spec_row, 180);
            let opt = ambient_pack_options(&spec_row);
            let pack_one = |sp: &packaging::EffectSpec, out: &mut d2r_assets::prepared::Outputs| -> d2r_assets::Result<usize> {
                let mut one = d2r_assets::prepared::Outputs::default();
                let n = packaging::pack_with_context(&s, sp, &opt, spec_row.context_model, &mut one)?;
                let rel = format!("bundles/fx-{}", sp.key);
                let pack = crate::map_particles::pack::entry_pack(&rel, &one.into_files())
                    .map_err(|e| d2r_assets::Error(format!("{rel}: pack: {e}")))?;
                out.put_streamed(&format!("{rel}.pack"), pack)?;
                Ok(n)
            };
            match pack_one(&spec, out) {
                Ok(n) => rows.push(serde_json::json!({"key": spec_row.key, "source": spec_row.program, "records": n})),
                Err(e) => {
                    let unlit = packaging::EffectSpec { key: format!("{}-unlit", spec_row.key), lit: false, ..spec };
                    match pack_one(&unlit, out) {
                        Ok(n) => rows.push(serde_json::json!({"key": spec_row.key, "bundle": format!("fx-{}", unlit.key), "source": spec_row.program, "records": n, "lit_refused": e.0})),
                        Err(e2) => rows.push(serde_json::json!({"key": spec_row.key, "source": spec_row.program, "refused": e2.0, "lit_refused": e.0})),
                    }
                }
            }
        }
        s.write_textures(out)?;
        out.put(
            ACTOR_AMBIENT_REPORT,
            serde_json::to_vec_pretty(&rows).map_err(|e| d2r_assets::Error(e.to_string()))?,
        )
    }
}

pub const ACTOR_AMBIENT_DIRECT_ENV: &str = "D2R_ACTOR_AMBIENT_DIRECT_PVM";

pub fn actor_ambient_direct_pvm_on() -> bool {
    std::env::var(ACTOR_AMBIENT_DIRECT_ENV).map_or(true, |v| v.trim() != "0")
}

fn extend_catalogue_actor_ambient_direct(cat: &mut crate::map_particles::Catalogue, root: &std::path::Path) {
    use crate::prepared::packaging::direct::DirectSession;
    let t0 = std::time::Instant::now();
    let legacy = root.join(".local/extracted");
    let session = match DirectSession::shared(&legacy) {
        Ok(s) => s,
        Err(e) => return println!("906 monster actor ambient fx WITHHELD (direct session: {})", e.0),
    };
    let mut loaded = 0usize;
    let mut templates = 0usize;
    // Retail rows, then the data-derived effects of the kinds already loaded (later kinds bind on first use).
    let retail: &'static [crate::map_cows::ActorAmbientFxSpec] = &crate::map_cows::ACTOR_AMBIENT_FX;
    let rows: Vec<&'static crate::map_cows::ActorAmbientFxSpec> =
        retail.iter().chain(crate::map_cows::ambient_fx::all_registered()).collect();
    let total = rows.len();
    for spec_row in rows {
        match bind_ambient_direct(&session, spec_row) {
            Ok(e) => {
                templates += e.records.len();
                cat.effects.entry(spec_row.program.to_string()).or_insert(e);
                loaded += 1;
            }
            Err(e) => println!("906 monster actor ambient fx {} WITHHELD (direct: {})", spec_row.key, e.0),
        }
    }
    println!(
        "906 monster actor ambient fx direct: {loaded} of {total} programs bound ({templates} template records, 0 .pack files) in {:.0} ms ({ACTOR_AMBIENT_DIRECT_ENV}=0: prepared .pack; D2R_ACTOR_AMBIENT_FX=0 off)",
        t0.elapsed().as_secs_f64() * 1000.0
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AmbientBindState {
    Pending,
    Bound(usize),
    Withheld(String),
}

static ACTOR_AMBIENT_LATE: Mutex<(u64, std::collections::BTreeMap<String, AmbientBindState>)> =
    Mutex::new((0, std::collections::BTreeMap::new()));

fn bind_actor_ambient_late(spec_row: &'static crate::map_cows::ActorAmbientFxSpec, root: &std::path::Path) {
    let key = spec_row.program.to_ascii_lowercase();
    let world = crate::map_particles::cast::world();
    {
        let mut late = ACTOR_AMBIENT_LATE.lock().unwrap_or_else(|e| e.into_inner());
        if late.0 != world {
            *late = (world, Default::default());
        }
        if late.1.contains_key(&key) {
            return;
        }
        late.1.insert(key.clone(), AmbientBindState::Pending);
    }
    let legacy = root.join(".local/extracted");
    std::thread::spawn(move || {
        let bound = crate::prepared::packaging::direct::DirectSession::shared(&legacy)
            .map_err(|e| e.0)
            .and_then(|session| bind_ambient_direct(&session, spec_row).map_err(|e| e.0));
        let outcome = match bound {
            Ok(effect) => {
                let records = effect.records.len();
                println!("906 monster actor ambient fx {} bound on first use ({records} template records)", spec_row.key);
                crate::map_particles::cast::enqueue_lazy_effect_of(world, spec_row.program.to_string(), effect);
                AmbientBindState::Bound(records)
            }
            Err(e) => {
                println!("906 monster actor ambient fx {} WITHHELD (direct: {e})", spec_row.key);
                AmbientBindState::Withheld(e)
            }
        };
        let mut late = ACTOR_AMBIENT_LATE.lock().unwrap_or_else(|e| e.into_inner());
        if late.0 == world {
            late.1.insert(key, outcome);
        }
    });
}

pub fn extend_catalogue_actor_ambient(cat: &mut crate::map_particles::Catalogue, root: &std::path::Path) {
    if !crate::map_monsters::enabled() || !crate::map_cows::actor_ambient_fx_on() {
        return;
    }
    if actor_ambient_direct_pvm_on() {
        return extend_catalogue_actor_ambient_direct(cat, root);
    }
    let entry = (|| -> Result<d2r_assets::prepared::Entry, String> {
        let cache = d2r_assets::prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("preparation off (D2R_PREPARED=0)")?;
        let src = d2r_assets::prepared::source_or(vec![root.join(".local/extracted")]);
        cache.ensure(&ActorAmbientFx, src.as_ref()).map_err(|e| e.0)
    })();
    let entry = match entry {
        Ok(e) => e,
        Err(e) => return println!("906 monster actor ambient fx WITHHELD (prepared entry {ACTOR_AMBIENT_ENTRY}: {e})"),
    };
    let report: Result<Vec<serde_json::Value>, String> = std::fs::read(entry.dir.join(ACTOR_AMBIENT_REPORT))
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()));
    let rows = match report {
        Ok(r) => r,
        Err(e) => return println!("906 monster actor ambient fx WITHHELD (report: {e})"),
    };
    let mut loaded = 0usize;
    for r in &rows {
        let key = r["key"].as_str().unwrap_or("");
        let source = r["source"].as_str().unwrap_or("");
        if let Some(why) = r["refused"].as_str() {
            println!("906 monster actor ambient fx {key} WITHHELD (pack: {why})");
            continue;
        }
        let bundle = r["bundle"].as_str().map_or_else(|| format!("fx-{key}"), str::to_string);
        match crate::map_particles::ParticleEffect::load(source, &entry.dir.join("bundles").join(&bundle), &entry.dir) {
            Ok(e) => {
                cat.effects.entry(source.to_string()).or_insert(e);
                loaded += 1;
            }
            Err(e) => println!("906 monster actor ambient fx {key} WITHHELD (bundle load: {e})"),
        }
    }
    println!(
        "906 monster actor ambient fx loaded ({loaded}/{} programs, prepared {ACTOR_AMBIENT_ENTRY}; D2R_ACTOR_AMBIENT_FX=0 off)",
        rows.len()
    );
}

static ACTOR_AMBIENT_FX_LIVE: Mutex<Vec<((u64, String), u64)>> = Mutex::new(Vec::new());
static ACTOR_AMBIENT_FX_COUNTS: Mutex<(u64, u64, u64)> = Mutex::new((0, 0, 0));

#[derive(Clone, Debug)]
pub struct ActorAmbientFxSlotSnapshot {
    pub unit: u64,
    pub slot_key: String,
    pub part_entity: String,
    pub target_bone: Option<String>,
    pub program: String,
    pub object_context: bool,
    pub world_pos: [f32; 3],
    pub serial: Option<u64>,
    pub late_bind: Option<AmbientBindState>,
}

#[derive(Clone, Debug)]
pub struct ActorAmbientFxSnapshot {
    pub on: bool,
    pub engine_host: bool,
    pub started: u64,
    pub hard_kills: u64,
    pub start_retries: u64,
    pub pending_binds: usize,
    pub slots: Vec<ActorAmbientFxSlotSnapshot>,
}

pub fn actor_ambient_fx_snapshot() -> ActorAmbientFxSnapshot {
    let poses = crate::map_cows::actor_ambient_fx_poses();
    let live = ACTOR_AMBIENT_FX_LIVE.lock().map(|l| l.clone()).unwrap_or_default();
    let counts = ACTOR_AMBIENT_FX_COUNTS.lock().map(|c| *c).unwrap_or_default();
    let world = crate::map_particles::cast::world();
    let late_map = ACTOR_AMBIENT_LATE
        .lock()
        .ok()
        .filter(|g| g.0 == world)
        .map(|g| g.1.clone())
        .unwrap_or_default();
    let pending_binds = late_map.values().filter(|s| matches!(s, AmbientBindState::Pending)).count();
    let slots = poses
        .into_iter()
        .map(|((unit, slot_key), pose)| {
            let serial = live.iter().find(|((u, k), _)| *u == unit && *k == slot_key).map(|(_, s)| *s);
            let late_bind = late_map.get(&pose.program.to_ascii_lowercase()).cloned();
            ActorAmbientFxSlotSnapshot {
                unit,
                slot_key,
                part_entity: pose.part_entity,
                target_bone: pose.target_bone,
                program: pose.program,
                object_context: pose.object_context,
                world_pos: [pose.world[12], pose.world[13], pose.world[14]],
                serial,
                late_bind,
            }
        })
        .collect();
    ActorAmbientFxSnapshot {
        on: crate::map_cows::actor_ambient_fx_on(),
        engine_host: engine_item_fx_on(),
        started: counts.0,
        hard_kills: counts.1,
        start_retries: counts.2,
        pending_binds,
        slots,
    }
}

pub fn actor_ambient_fx_frame(s: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path) {
    use crate::map_cows as mc;
    if !mc::actor_ambient_fx_on() {
        return;
    }
    let exists = |id: u64| unit_exists(id);
    mc::retain_actor_ambient_fx_poses(&exists);
    let poses = mc::actor_ambient_fx_poses();
    let Ok(mut live) = ACTOR_AMBIENT_FX_LIVE.lock() else { return };
    let mut counts = ACTOR_AMBIENT_FX_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    live.retain(|((unit, slot_key), serial)| {
        let in_streamer = s.casts.iter().any(|f| f.serial() == *serial);
        let still_posed = exists(*unit) && in_streamer && poses.iter().any(|((u, k), _)| *u == *unit && k == slot_key);
        if still_posed {
            return true;
        }
        if let Some(fx) = s.casts.iter_mut().find(|f| f.serial() == *serial) {
            fx.hard_kill();
            counts.1 += 1;
        }
        false
    });
    for ((unit, slot_key), pose) in poses {
        if live.iter().any(|(k, _)| k.0 == unit && k.1 == slot_key) {
            continue;
        }
        let Some(eff) = s.catalogue.effects.get(&pose.program) else {
            if let Some(spec_row) = mc::ambient_fx::registered_for_key(&slot_key)
                .or_else(|| mc::ambient_fx::registered_for_program(&pose.program))
            {
                bind_actor_ambient_late(spec_row, root);
            }
            continue;
        };
        let mesh_records: Vec<bool> = match &pose.posed {
            Some(posed) => {
                let vcounts: Vec<usize> = posed.iter().map(|m| m.len()).collect();
                eff.geometry
                    .iter()
                    .map(|(vb, _)| {
                        let n = vb.len() / 76;
                        n > 4 && vcounts.contains(&n)
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        let motion = Arc::new(mc::ActorAmbientFxFollow::new(unit, &slot_key, &pose, mesh_records));
        let u = crate::map_particles::castapi::EffectUnit {
            missile: None,
            program: pose.program.clone(),
            anchor: motion.anchor,
            delay_s: 0.0,
            life_s: f32::MAX,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion,
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: format!("Actor ambient fx ({} / {}, unit {unit})", pose.part_entity, pose.program),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["actorfx: SOURCE entity ObjectEffectDefinitionComponent / VfxDefinitionComponent; D2R_ACTOR_AMBIENT_FX=0 off".into()],
            model_missile: false,
        };
        match crate::map_particles::cast::CastFx::equipment_fx(root, &s.catalogue, u) {
            Ok(fx) => {
                if counts.0 < 24 {
                    println!(
                        "906 monster actor ambient fx started: unit {unit} {} ({}) bone={:?} at {:?}",
                        pose.part_entity,
                        pose.program.rsplit('/').next().unwrap_or(&pose.program),
                        pose.target_bone,
                        [pose.world[12], pose.world[13], pose.world[14]]
                    );
                }
                counts.0 += 1;
                live.push(((unit, slot_key), fx.serial()));
                s.casts.push(fx);
            }
            Err(e) => {
                if counts.2 < 8 {
                    println!("906 monster actor ambient fx {} ({}) not started yet ({e}); retried each frame", pose.part_entity, pose.program);
                }
                counts.2 += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_units_exist_while_in_the_store() {
        let id = crate::map_external_units::external_id(0x1329_0001).unwrap();
        assert!(!unit_exists(id));
        let unit = crate::map_external_units::ExternalUnit {
            monstats: "fallen1".into(),
            pos: [0.0; 3],
            facing: Some(0.0),
            mode: crate::map_units::UnitMode::Neutral,
            clip_t: 0.0,
            life: 1.0,
            rh: None,
            sh: None,
            ghostly_mode: None,
            parts: None,
            color_shift: None,
        };
        crate::map_external_units::with_external_units(|e| e.set(0x1329_0001, unit));
        assert!(unit_exists(id));
        crate::map_external_units::with_external_units(|e| e.remove(0x1329_0001));
        assert!(!unit_exists(id));
        assert!(!unit_exists(0x1329_0001), "a registry id that no registry unit holds");
    }

    #[test]
    fn hostless_item_fx_needs_the_opt_in() {
        assert!(!engine_item_fx_on());
        let mut cat = crate::map_particles::Catalogue { effects: Default::default() };
        crate::world_host::scene_hooks::extend_catalogue_actors(&mut cat, std::path::Path::new("."));
        assert!(cat.effects.is_empty());
    }

    #[test]
    #[ignore = "reads installed D2R assets and prepares actorfx-ambient"]
    fn prepare_and_verify_tyrael_hadriel_willowisp() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());

        // 1. Verify tyrael2 (stationary NPC, mWL=0) loads with torso mesh + 2 wing PartMesh contexts.
        let tyrael_bytes = read("data/hd/character/npc/tyrael2.json").unwrap();
        let tyrael_def = d2r_assets::actor::read_actor_definition(&tyrael_bytes, "lit").unwrap();
        let tyrael_clips = crate::map_cows::load_npc_clips_for_test(&read, &tyrael_def.state_machine, false).unwrap();
        assert!(tyrael_clips.iter().any(|(n, _)| n == "neutral"), "tyrael2 neutral clip");
        let mut src = crate::map_cows::ReadSource(&read);
        let tyrael_set = crate::map_actor::ActorSet::load_bound_modes(
            &mut src,
            "data/hd/character/npc/tyrael2.json",
            &tyrael_bytes,
            "lit",
            &tyrael_def,
            tyrael_clips,
        ).unwrap();
        assert!(tyrael_set.mesh_count() > 0, "tyrael2 drawn torso mesh");
        assert!(tyrael_set.parts().iter().any(|p| p.entity == "entity_wings"), "tyrael2 entity_wings part");
        assert!(tyrael_set.parts().iter().any(|p| p.entity == "entity_wings_shell"), "tyrael2 entity_wings_shell part");

        // 2. Verify willowisp1 (effects-only actor, visibleLayers 0x4000_0000) loads cleanly in live world mode!
        let wisp_bytes = read("data/hd/character/enemy/willowisp1.json").unwrap();
        let wisp_def = d2r_assets::actor::read_actor_definition(&wisp_bytes, "lit").unwrap();
        let wisp_set = crate::map_actor::ActorSet::load_selected(
            &mut src,
            "data/hd/character/enemy/willowisp1.json",
            &wisp_bytes,
            "lit",
            &wisp_def,
            &["neutral", "walk"],
            0,
        ).unwrap();
        assert_eq!(wisp_set.mesh_count(), 0, "willowisp1 has 0 standard visible meshes");
        assert!(!wisp_set.parts().is_empty(), "willowisp1 has torso.model object-effect part");
        let r = crate::map_actor::gpuskin::bind_radius(&wisp_set);
        assert!(r > 0.5, "willowisp1 bind_radius must be non-zero from parts, got {r}");

        // 3. Check each prepared key against its installed entity, independently of catalogue order.
        // Only the spirit's shell object effect belongs here, not its separate glowcard.
        let expected = [
            ("1204tyraelwings", "npc/tyrael2", "entity_wings", true),
            ("1204tyraelwingsshell", "npc/tyrael2", "entity_wings_shell", true),
            ("1204malachaiwings", "npc/malachai", "entity_wings", true),
            ("1204malachaiwingsshell", "npc/malachai", "entity_wings_vfxshell", true),
            ("1204willowispobjfx", "enemy/willowisp1", "entity_torso", false),
            ("1204willowispneutral", "enemy/willowisp1", "entity_vfx", false),
            ("1300spiritobjfx", "enemy/spiritofbarbs", "vfx_entity_objectFX", false),
        ];
        let cache = d2r_assets::prepared::Cache::from_env().unwrap().expect("prepared cache");
        let src_in = d2r_assets::prepared::source_or(vec![]);
        let entry = cache.ensure(&ActorAmbientFx, src_in.as_ref()).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(entry.dir.join(ACTOR_AMBIENT_REPORT)).unwrap()).unwrap();
        eprintln!("actorfx-report: {}", serde_json::to_string_pretty(&report).unwrap());
        assert_eq!(report.len(), expected.len());
        for (key, actor, part, override_mesh) in expected {
            let path = format!("data/hd/character/{actor}.json");
            let bytes = read(&path).unwrap();
            let def: serde_json::Value = serde_json::from_slice(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).unwrap();
            let entity = def["entities"].as_array().unwrap().iter().find(|e| e["name"] == part)
                .unwrap_or_else(|| panic!("missing {part} in {path}"));
            let filename = |kind: &str| entity["components"].as_array().unwrap().iter()
                .find(|c| c["type"] == kind).and_then(|c| c["filename"].as_str());
            let kind = if key == "1204willowispneutral" { "VfxDefinitionComponent" } else { "ObjectEffectDefinitionComponent" };
            let source = filename(kind).unwrap_or_else(|| panic!("missing {kind} for {key}"));
            let spec = crate::map_cows::actor_ambient_specs(&path).into_iter().find(|s| s.key == key)
                .unwrap_or_else(|| panic!("missing {key} for {path}"));
            assert_eq!(spec.part_entity, part, "{key}");
            assert_eq!(spec.program, source, "{key}");
            assert_eq!(spec.context_model, filename("ModelDefinitionComponent"), "{key}");
            assert_eq!(needs_context_override(source), override_mesh, "{key}");

            let row = report.iter().find(|r| r["key"] == key).unwrap_or_else(|| panic!("missing prepared {key}"));
            assert_eq!(row["source"], source, "{key}");
            assert!(row["refused"].is_null(), "refused actor ambient fx: {row}");
            assert!(row["records"].as_u64().unwrap_or(0) > 0, "0 records: {row}");
        }
    }

    #[test]
    #[ignore = "requires installed D2R assets and prepares the Fallen torch in an isolated cache"]
    fn prepared_torch_survives_bundled_v2_and_cache_reopen() {
        use d2r_assets::prepared::{Cache, Inputs, InstalledGame, Mode, Outputs, Preparer};
        use d2r_assets::prepared_bundle::set_thread_override_for_test;

        // Recreate v2 with the same installed inputs and payloads, all published via put.
        struct BundledV2;
        impl Preparer for BundledV2 {
            fn kind(&self) -> String { TORCH_ENTRY.into() }
            fn version(&self) -> u32 { 2 }
            fn params(&self) -> Vec<u8> { TorchFlame.params() }
            fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
                let mut scratch = Outputs::default();
                TorchFlame.prepare(input, &mut scratch)?;
                for (name, bytes) in scratch.into_files() {
                    out.put(&name, bytes)?;
                }
                Ok(())
            }
        }

        d2r_assets::gamefiles::require();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("torch-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                set_thread_override_for_test(None);
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        set_thread_override_for_test(Some(true));
        // Reopen for every ensure to bypass the per-Cache ready map keyed by kind.
        let open = || Cache::open(&root.join("prepared"), Mode::On).unwrap();
        open().ensure(&BundledV2, &InstalledGame).unwrap();
        let old = open().cached(&BundledV2, &InstalledGame).unwrap().expect("valid v2 cache hit");
        let scene = format!("bundles/fx-{TORCH_KEY}/effect.d12");
        assert!(old.read(&scene).is_ok() && !old.path(&scene).exists(), "expected a virtual v2 effect");
        assert!(old.read(TORCH_REPORT).is_ok() && !old.path(TORCH_REPORT).exists());

        let source = crate::map_cows::APPROVED_ITEM_VFX[0];
        for cold in [true, false] {
            let entry = open().ensure(&TorchFlame, &InstalledGame).unwrap();
            assert_eq!(entry.converted, cold, "convert once, then reuse the physical entry");
            assert_ne!(entry.dir, old.dir);
            assert!(entry.path(TORCH_REPORT).is_file() && entry.path(&scene).is_file());
            let effect = load_prepared_torch(&entry, source).unwrap();
            assert!(effect.direct_pvm.is_none() && !effect.records.is_empty());
            let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read(TORCH_REPORT).unwrap()).unwrap();
            assert_eq!(report[0]["key"], TORCH_KEY);
            assert_eq!(report[0]["source"], source);
            assert_eq!(report[0]["records"], effect.records.len());
            for path in effect.textures.iter().flatten() {
                assert!(path.is_file(), "missing prepared torch texture {}", path.display());
            }
        }
    }

    #[test]
    #[ignore = "requires installed D2R CASC (D2R_GAME_FILES); CPU only"]
    fn torch_flame_binds_directly_with_zero_disk_files() {
        d2r_assets::gamefiles::init_from_env().expect("gamefiles init");
        let fx = bind_torch_direct(std::path::Path::new(".")).expect("direct torch flame bind");
        assert!(fx.direct_pvm.is_some(), "expected direct_pvm in-memory template effect");
        assert!(!fx.records.is_empty(), "expected at least one template record");
        for r in &fx.records {
            assert!(r.container_bytes.is_some(), "expected inline DXBC bytes on record {}", r.folder.display());
        }
    }
}
