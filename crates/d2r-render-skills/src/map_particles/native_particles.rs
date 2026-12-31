//! Native in-engine original particle simulation for map-placed effects (899).
//!
//! Replaces the external particle_probe/probe_b processes of `live_particles`: every resident instance owns a
//! `d2r_particles::pvm::EffectInstance` (the Rust port of the reference runtime; byte-identical
//! `captureFrame` output to probe_b) that runs the ORIGINAL
//! programs of the `.particles` container in-process. Programs are bound once per effect and shared
//! (`Arc`); per-instance state is the particle pools only. Frames are packaged with the unchanged
//! 862-builder port (`live_particles::convert_rows`), so the GPU path (`particle_gpu`) is unchanged.
//!
//! Host inputs and policies (labelled, see 887r): root random word = FNV-1a32 placement key
//! (HOST POLICY, native root provider UNRESOLVED); child seed = parentWord + RandomSeedModifier + 111
//! without the destination slot (887r A.1 native; `SlotRule::ReferenceAddsSlot` reproduces the probe
//! default); EffectID per instance; object owner rotation/state from the objects domain (mapping
//! UNRESOLVED); `view.*` camera = the host camera eye transformed into effect space by the inverse
//! placement world (`set_eye`, every frame before ticking; 878d gameplay camera), the probe inspection
//! camera (3,2,-8) only until a host eye is set; 60 Hz host frames (887r B.2: n = 1 sub-step).
use super::live_particles::{InputRow, PlacementSeed, ParticleSource, convert_rows};
use super::*;
use d2r_particles::pvm::{self, EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, SlotRule, capture::LayerPlan};
pub mod parallel_pack; // Many-record instances package their records on the worker pool
mod animated_mesh;
mod claim; // Cost-balanced chunks claimed through one atomic cursor
pub mod stage_axes; // Native coordinate selector 0 for the front-end stage placements

const FLOOR_HAZE: &str = "data/hd/vfx/particles/env/common/generic/fx_floorhaze_20x20.particles";
const ACT2_SAND: &str = "data/hd/vfx/particles/env/ui/fx_uifrontendact2_sand_30x30.particles";
pub const LIGHT_EXEMPT_RADIUS: f32 = 64.0;
pub const REENTRY_CATCH_UP: usize = 4;

/// Native simulation configuration (`ParticleStreamer::attach_native`).
#[derive(Clone, Debug)]
pub struct NativeConfig {
    /// `<repo>/.local/extracted` (original containers by effect key).
    pub extracted: PathBuf,
    /// Child seed destination-slot rule (default native, 887r A.1).
    pub slot_rule: SlotRule,
    /// Most simulation frames advanced per instance and render frame (bounded catch-up after a stall).
    pub catch_up: usize,
    /// Camera position for `view.*` functions in effect space until the host sets an eye (`set_eye`).
    pub camera: [f32; 3],
}
impl NativeConfig {
    pub fn new(repo: &Path) -> Self {
        Self { extracted: d2r_assets::gamefiles::root_or(repo.join(".local/extracted")), slot_rule: SlotRule::Native, catch_up: 120, camera: [3.0, 2.0, -8.0] }
    }

    fn instance_config(&self, instance: &ParticleInstance) -> InstanceConfig {
        InstanceConfig {
            seed: SeedPolicy::Native { root_word: PlacementSeed::word(instance) },
            slot_rule: self.slot_rule,
            effect_id: (instance.serial as u32 & 0x7fff_ffff) as i32,
            owner_q: instance.owner.as_ref().map(|o| o.q),
            owner_scale: 1.0,
            owner_velocity: [0.0; 3],
            object_state: instance.owner.as_ref().map(|o| o.state as i32),
            camera_position: self.camera,
            // 904: map effects keep the program default CVI and refuse reference stubs.
            color_variant: None,
            allow_reference_stubs: false,
            missile_frames: None,
            // Both ground cards read effect.axisUp into their plane normal; drharro (user burning-hut ref
            // 2026-12-06): map and object effects in the Y-up game world also take D2R's native selector 0
            // (Right +X / Up +Y / Forward -Z), standing up vertical plane/beam flames (e.g. cott7 Tristram fire)
            // instead of cancelling their +90 deg X mesh orientation onto the horizontal plane.
            // Off: `D2R_MAP_NATIVE_AXES=0`.
            native_axes: instance.key == ACT2_SAND
                || (instance.key == FLOOR_HAZE && instance.source == "frontendact2/act1")
                || stage_axes::native_axes(instance)
                || map_native_axes(instance),
            no_scene_hit: false,
            scene_collider: None,
            host_ints: Vec::new(),
        }
    }
}

/// D2R's Y-up coordinate selector 0
/// (`InstanceConfig::native_axes = true`) applies to gameplay map/object effects (e.g. `cott7` Tristram
/// fire planes/beams), keeping the legacy Z-up reference mapping only on the `frontendact2` gusts/floor-haze
/// fixtures that explicitly assert `!native_axes`. Off: `D2R_MAP_NATIVE_AXES=0`.
fn map_native_axes(instance: &ParticleInstance) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| std::env::var_os("D2R_MAP_NATIVE_AXES").map_or(true, |v| v != "0"));
    if !on {
        return false;
    }
    if instance.key == FLOOR_HAZE && instance.source == "gameplay" {
        return false;
    }
    !instance.key.eq_ignore_ascii_case("data/hd/vfx/particles/env/ui/fx_uifrontendact2_gusts_30x30.particles")
}
/// One bound effect: shared program, capture plan and per-record packaging configs.
pub struct NativeEffect {
    pub program: Arc<EffectProgram>,
    pub plans: Vec<LayerPlan>,
    pub configs: Vec<live_particles::ConversionConfig>,
    /// ribbon: `General.BillboardingMode` of each ribbon record (effect.json `ribbon`), `None` otherwise.
    pub ribbons: Vec<Option<u32>>,
    /// Original CustomU kernel orientation flags of each ribbon record (None = former UVs).
    pub ribbon_uv: Vec<Option<[bool; 3]>>,
    pub effect: Arc<ParticleEffect>,
    animated_mesh: Option<animated_mesh::EffectMesh>,
    #[cfg(feature = "map-viewer")]
    pub(super) hammer_body112: Option<super::live_skull::Core>,
    /// The omitted Standard model bodies of a routed program.
    #[cfg(feature = "map-viewer")]
    pub(super) standard_bodies: Option<super::standard_body::Bodies>,
    /// True when built from a direct in-memory `ParticleEffect` (1 template record per
    /// active renderer/mesh group; `frames_indexed` emits dynamically for all live particles).
    pub direct_pvm: bool,
    /// Resolve the SelfID / ParentID renderer inputs from the live particle (see [`selfid_rows`]).
    selfid: bool,
    /// Precompiled per-record packaging plans (None for ribbon records).
    pub(super) pack_plans: Vec<Option<live_particles::RecordPackPlan>>,
    pub(crate) light_renderers: Vec<crate::map_particle_lights::LightRenderer>,
    pub(crate) static_light_range: f32,
}
/// The programs whose unbound SelfID / ParentID renderer inputs (semantic 9 / 10, native type 26 = int2)
/// resolve to the live particle's own runtime ids. In the original every particle carries both fields, so the
/// renderer always has them; this host resolves them only under probe source identities, and a record with an
/// unresolved input is never drawn. A billboard record's sample does not read the values (only that the inputs
/// resolve). A census of the installed programs finds 540 such billboard renderers in 312 programs, including
/// approved skills, so the default scope is the Thorns attacker hit overlay only (hit_thorns, root item 2;
/// before, it drew nothing). `D2R_SELFID_ROWS=all` widens it to every program, `0` turns it off.
pub fn selfid_rows(key: &str) -> bool {
    static MODE: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| std::env::var("D2R_SELFID_ROWS").ok());
    match MODE.as_deref() {
        Some("0") => false,
        Some("all") => true,
        _ => key.eq_ignore_ascii_case("data/hd/vfx/particles/overlays/paladin/hit_thorns/FX_hit_thorn_Overlay.particles"),
    }
}
/// First numeric word of every property of the source renderer `ri` of layer `li` in the original container
/// (the 862 builder's `PropertyValueNumeric` read; floats as raw bits).
pub fn renderer_properties(program: &EffectProgram, li: usize, ri: u64) -> Result<BTreeMap<String, u32>> {
    let model = program.model();
    let uid = &program.layers.get(li).ok_or_else(|| bad("record layer"))?.source_uid;
    let cache = model.objects.iter().find(|o| o.uid_is(uid)).ok_or_else(|| bad("layer cache"))?;
    let rid = *cache.links("Renderers").get(ri as usize).ok_or_else(|| bad("record renderer"))?;
    let rr = model.object(rid).ok_or_else(|| bad("renderer object"))?;
    let mut props = BTreeMap::new();
    for u in rr.links("Properties") {
        let o = model.object(u).ok_or_else(|| bad("renderer property"))?;
        let b = o.bytes("PropertyValueNumeric");
        props.insert(o.string("PropertyName").to_owned(), if b.len() >= 4 { u32::from_le_bytes(b[..4].try_into().unwrap()) } else { 0 });
    }
    Ok(props)
}
/// `live_configs` from the original container (no capture JSON); refuses ribbon records (see [`native_records`]).
pub fn native_configs(program: &EffectProgram, effect: &ParticleEffect) -> Result<Vec<live_particles::ConversionConfig>> {
    let (configs, ribbons) = native_records(program, effect)?;
    need(ribbons.iter().all(Option::is_none), "live conversion covers non-ribbon records only")?;
    Ok(configs)
}
/// [`native_configs`] plus, per record, the billboarding mode of a ribbon record (ribbon: segments are
/// built per frame by `live_particles::ribbon_segments`; `particleIndex` is the segment slot).
pub fn native_records(program: &EffectProgram, effect: &ParticleEffect) -> Result<(Vec<live_particles::ConversionConfig>, Vec<Option<u32>>)> {
    let meta: serde_json::Value = serde_json::from_slice(&pack::read_file(&effect.bundle.join("effect.json"))?).map_err(bad)?; // In-entry packs
    let mut out = Vec::new();
    let mut ribbons = Vec::new();
    let all = meta["records"].as_array().ok_or_else(|| bad("records"))?;
    // One config per scene record, matched by original part: effect.json may also list records that the
    // packager omitted from the scene (149 `omittedUnsupported149`); without `part` the order is the index.
    for (r, scene) in effect.records.iter().enumerate() {
        let rec = all.iter().find(|m| m["part"].as_u64() == Some(scene.part as u64)).or_else(|| all.get(r).filter(|m| m["part"].is_null())).ok_or_else(|| bad(format!("effect.json lists no record for part {}", scene.part)))?;
        let (li, ri, pi) = (rec["layer"].as_u64().unwrap() as usize, rec["renderer"].as_u64().unwrap(), rec["particleIndex"].as_u64().unwrap() as usize);
        let props = renderer_properties(program, li, ri)?;
        let num = |k: &str| props.get(k).copied().unwrap_or(0);
        ribbons.push((rec["ribbon"] == true).then(|| num("General.BillboardingMode")));
        let atlas = rec["atlas"].as_array().map(|a| (a[0].as_u64().unwrap() as u32, a[1].as_u64().unwrap() as u32));
        let names = effect.records[r].store.sidecar_names();
        let water_tint = rec["waterTint1204"].as_array().filter(|a| a.len() == 4).and_then(|a| {
            Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32, a[3].as_f64()? as f32])
        });
        out.push(live_particles::ConversionConfig {
            layer: li,
            renderer: ri,
            particle: pi,
            atlas,
            mode: num("General.BillboardingMode"),
            size2d: num("General.EnableSize2D") != 0,
            screen_size2d: effect.key == live_particles::ACT2_GUSTS || live_particles::screen_size2d_on(),
            screen_aligned: names.iter().any(|n| n == "screen-aligned.d12"),
            plane5: names.iter().any(|n| n == "source-plane5.d12"),
            mesh: rec["quad"] != true,
            displacement: names.iter().any(|n| n == "vertex-displacement.d12"),
            axis_camera: names.iter().any(|n| n == "axis-camera.d12"),
            // Default_Billboard capsules (mode 4) take the 168 rule's Diffuse.Color / MonsterFade.Fade
            // sample fields too (the Sparks drew white: D2R_SPARKS_COLOR=0 = former).
            default_billboard: live_particles::uses_default_billboard(rec, num("General.BillboardingMode")) || super::enchant::capsule_color(rec["featureSetPath"].as_str(), num("General.BillboardingMode"), num("Diffuse")),
            default_mesh: super::default_mesh::bound_record(rec),
            water_tint,
        });
    }
    Ok((out, ribbons))
}
pub(super) fn cast_instance_config(unit: &super::castapi::EffectUnit, sequence: u64) -> InstanceConfig {
    InstanceConfig {
        seed: SeedPolicy::Native {
            root_word: unit.seed.unwrap_or_else(|| pvm::set::root_word_policy(&unit.program, sequence)),
        },
        slot_rule: SlotRule::Native,
        effect_id: 1 + (sequence % 1_000_000) as i32,
        missile_frames: unit.missile_frames,
        owner_scale: unit.motion.scale_at(0.0),
        native_axes: true,
        ..Default::default()
    }
}

/// A program with unported functions is refused as [`Error::UnportedProgram`], so a host can tell it from a fault.
fn refuse_unported(key: &str, program: &EffectProgram) -> Result<()> {
    if program.unresolved_functions.is_empty() {
        return Ok(());
    }
    Err(Error::UnportedProgram(format!("{key}: unported functions {:?} (UNRESOLVED)", program.unresolved_functions)))
}
/// A bound effect joins the set; an unported program is left out with a diagnostic, any other failure propagates.
fn admit<T>(key: &str, bound: Result<T>) -> Result<Option<T>> {
    match bound {
        Ok(n) => Ok(Some(n)),
        Err(Error::UnportedProgram(why)) => {
            println!("906 native {key}: left out of the set: {why}");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
impl NativeEffect {
    /// The placeholder of an effect whose program is still being bound: no layer, no record.
    pub(super) fn pending() -> Self {
        Self {
            program: Arc::new(EffectProgram::empty()),
            plans: Vec::new(),
            configs: Vec::new(),
            ribbons: Vec::new(),
            ribbon_uv: Vec::new(),
            effect: Arc::new(ParticleEffect { key: String::new(), bundle: PathBuf::new(), duration: 0.0, bounds: [0.0; 6], records: Vec::new(), geometry: Vec::new(), textures: Vec::new(), atlas_tiles: Vec::new(), direct_pvm: None }),
            animated_mesh: None,
            #[cfg(feature = "map-viewer")]
            hammer_body112: None,
            #[cfg(feature = "map-viewer")]
            standard_bodies: None,
            direct_pvm: true,
            selfid: false,
            pack_plans: Vec::new(),
            light_renderers: Vec::new(),
            static_light_range: 0.0,
        }
    }
    /// True when any packed record is a view-aligned (BillboardingMode 0) ribbon whose vertex
    /// side vectors depend on the live camera eye position.
    pub fn has_view_aligned_ribbon(&self) -> bool {
        self.ribbons.iter().any(|mode| *mode == Some(0))
    }
    pub(crate) fn has_light_renderers(&self) -> bool {
        !self.light_renderers.is_empty()
    }
    #[cfg(test)]
    pub(crate) fn synthetic(light_range: f32) -> Arc<Self> {
        let program = Arc::new(EffectProgram::empty());
        let light_renderers = if light_range > 0.0 {
            vec![crate::map_particle_lights::LightRenderer { layer: 0, renderer: 0, inputs: [0; 4], steepness: 1.0 }]
        } else {
            Vec::new()
        };
        let effect = Arc::new(ParticleEffect {
            key: "synthetic/test.particles".into(),
            bundle: PathBuf::new(),
            duration: 1.0,
            bounds: [-1.0, -1.0, -1.0, 1.0, 1.0, 1.0],
            records: Vec::new(),
            geometry: Vec::new(),
            textures: Vec::new(),
            atlas_tiles: Vec::new(),
            direct_pvm: None,
        });
        Arc::new(Self {
            program,
            plans: Vec::new(),
            configs: Vec::new(),
            ribbons: Vec::new(),
            ribbon_uv: Vec::new(),
            effect,
            animated_mesh: None,
            #[cfg(feature = "map-viewer")]
            hammer_body112: None,
            #[cfg(feature = "map-viewer")]
            standard_bodies: None,
            direct_pvm: true,
            selfid: false,
            pack_plans: Vec::new(),
            light_renderers,
            static_light_range: light_range,
        })
    }
    pub(crate) fn max_live_light_range(&self, inst: &EffectInstance) -> f32 {
        let mut max_range = self.static_light_range;
        for r in &self.light_renderers {
            let (Some(pool), Some(plan)) = (inst.pools.get(r.layer), self.plans.get(r.layer)) else { continue };
            let ec = pool.ext_count;
            let power_inp = &plan.inputs[r.inputs[2]];
            let range_inp = &plan.inputs[r.inputs[3]];
            for (pi, p) in pool.particles.iter().enumerate() {
                if p.is_dead() {
                    continue;
                }
                let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                let read_x = |inp: &d2r_particles::pvm::capture::InputPlan| -> f32 {
                    let w = match (inp.slot.filter(|x| (*x as usize) < ec), inp.constant) {
                        (Some(x), _) => ext[x as usize].l[0],
                        (None, Some(c)) => c[0],
                        _ => 0,
                    };
                    f32::from_bits(w)
                };
                let power = read_x(power_inp);
                let range = read_x(range_inp);
                if power.is_finite() && power > 0.0 && range.is_finite() && range > max_range {
                    max_range = range;
                }
            }
        }
        max_range
    }
    pub fn load(extracted: &Path, effect: Arc<ParticleEffect>) -> Result<Self> {
        let (program, plans, configs, ribbons, direct_pvm) = if let Some(d) = &effect.direct_pvm {
            let program = d.program.clone();
            refuse_unported(&effect.key, &program)?;
            let plans = pvm::capture::plan(&program).map_err(bad)?;
            let configs: Vec<live_particles::ConversionConfig> = d.templates.iter().map(|t| t.convert.clone()).collect();
            let ribbons: Vec<Option<u32>> = d.templates.iter().map(|t| t.ribbon).collect();
            (program, plans, configs, ribbons, true)
        } else {
            let bytes = d2r_assets::gamefiles::read_under(extracted, &effect.key).map_err(|e| bad(format!("{}: {e}", effect.key)))?;
            let program = Arc::new(EffectProgram::bind(&bytes).map_err(bad)?);
            refuse_unported(&effect.key, &program)?;
            let plans = pvm::capture::plan(&program).map_err(bad)?;
            let (configs, ribbons) = native_records(&program, &effect)?;
            (program, plans, configs, ribbons, false)
        };
        let ribbon_uv = super::enchant::ribbon_uv_flags(&program, &effect.key, &configs, &ribbons);
        let animated_mesh = match animated_mesh::EffectMesh::load(extracted, &effect, &program, &plans, &configs) {
            // A Grim Ward totem the mesh hook cannot pose keeps the program's other records (as before).
            Err(e) if animated_mesh::grim_ward(&effect.key) => {
                println!("906 native {}: Grim Ward totem mesh not posed: {e}", effect.key);
                None
            }
            other => other?,
        };
        #[cfg(feature = "map-viewer")]
        let hammer_body112 = if effect.key == crate::classfx::blessed_hammer::PROGRAM
            && !configs.iter().any(|c| (c.layer, c.renderer) == (2, 0))
        {
            let body = super::live_skull::Core::find(&program)?;
            need((body.layer, body.renderer) == (2, 0) && configs.iter().any(|c| (c.layer, c.renderer) == (2, 1)),
                "Blessed Hammer needs the original body and shell renderers")?;
            Some(body)
        } else {
            None
        };
        // Standard renderers without a packed record of a routed program.
        #[cfg(feature = "map-viewer")]
        let standard_bodies = if super::standard_body::routed(&effect.key) {
            super::standard_body::Bodies::find(&program,
                |l, r| configs.iter().any(|c| c.layer == l && c.renderer == r as u64),
                |p| d2r_assets::gamefiles::read_under(extracted, p).is_ok())
                .map_err(|e| bad(format!("{}: standard-body {e}", effect.key)))?
                .map(|mut b| {
                    // druid-skills3: the clip duration of every animated Standard body (bind pose when it does not read).
                    for line in b.animate(|p| d2r_assets::gamefiles::read_under(extracted, p).ok()) {
                        println!("906 standard-body {}: {line}", effect.key);
                    }
                    b
                })
        } else {
            None
        };
        #[cfg(feature = "map-viewer")]
        {
            if hammer_body112.is_some() {
                super::model_ahead::want(crate::classfx::blessed_hammer::BODY_LOD0);
            }
            for body in standard_bodies.iter().flat_map(|b| &b.bodies) {
                // The local ticker owns this set and starts it only after confirmation.
                if body.set != super::standard_body::rock_ahead::MODEL {
                    super::model_ahead::want(body.set);
                }
            }
        }
        let selfid = selfid_rows(&effect.key);
        let pack_plans = configs
            .iter()
            .zip(&ribbons)
            .map(|(c, mode)| {
                if mode.is_some() {
                    return None;
                }
                let plan = plans.get(c.layer)?;
                let ext_count = program.layers.get(c.layer)?.external_count;
                Some(live_particles::RecordPackPlan::compile(c, plan, ext_count, selfid))
            })
            .collect();
        let light_renderers = crate::map_particle_lights::light_renderers(&program, &plans).unwrap_or_default();
        let static_light_range = light_renderers
            .iter()
            .filter_map(|r| {
                let c = plans.get(r.layer)?.inputs.get(r.inputs[3])?.constant?;
                let v = f32::from_bits(c[0]);
                (v.is_finite() && v > 0.0).then_some(v)
            })
            .fold(0.0f32, f32::max);
        Ok(Self {
            program, plans, configs, ribbons, ribbon_uv, effect, animated_mesh,
            #[cfg(feature = "map-viewer")]
            hammer_body112,
            #[cfg(feature = "map-viewer")]
            standard_bodies,
            direct_pvm,
            selfid,
            pack_plans,
            light_renderers,
            static_light_range,
        })
    }
    /// The input rows of live particle `pi` of `layer` (captureFrame words).
    fn rows<'p>(&'p self, inst: &EffectInstance, layer: usize, pi: usize) -> Vec<InputRow<'p>> {
        let pool = &inst.pools[layer];
        let ec = pool.ext_count;
        let ext = &pool.ext[pi * ec..(pi + 1) * ec];
        let identity = pool.particles[pi].source_identity;
        self.plans[layer]
            .inputs
            .iter()
            .map(|inp| {
                let slot = inp.slot.filter(|s| (*s as usize) < ec);
                // Host source identity (probe rule, `capture::source_identity_words`) only when the
                // instance runs with source identities; the captureFrame JSON writes it before the slot
                // and constant words, so those take precedence (the packager's JSON reader keeps the last).
                let source = pvm::capture::source_identity_words(inp, identity).or_else(|| {
                    // The live particle's own SelfID / ParentID.
                    let p = &pool.particles[pi];
                    let id = if inp.semantic == 9 { p.self_id } else { p.parent_self_id };
                    (self.selfid && inp.native_type == 26 && matches!(inp.semantic, 9 | 10)).then(|| [id as u32, (id >> 32) as u32, 0, 0])
                });
                let words = match (slot, inp.constant, source) {
                    (Some(s), _, _) => ext[s as usize].l,
                    (None, Some(k), _) => k,
                    (None, None, Some(w)) => w,
                    _ => [0; 4],
                };
                InputRow { renderer: Some(inp.renderer as u64), semantic: inp.semantic as u64, name: &inp.name, resolved: slot.is_some() || inp.constant.is_some() || source.is_some(), words }
            })
            .collect()
    }
    pub(super) fn pack_non_ribbon_slot(
        &self,
        inst: &EffectInstance,
        r: usize,
        c: &live_particles::ConversionConfig,
        pi: usize,
        skip_disabled: bool,
    ) -> Result<Option<ParticleFrame>> {
        if live_particles::convert_fast_on()
            && let Some(Some(plan)) = self.pack_plans.get(r)
        {
            let pool = &inst.pools[c.layer];
            if pool.ext_count == plan.layer_ext_count {
                let ec = pool.ext_count;
                let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                let p = &pool.particles[pi];
                return live_particles::pack_particle_frame(
                    c,
                    plan,
                    ext,
                    p.source_identity,
                    p.self_id,
                    p.parent_self_id,
                    skip_disabled,
                );
            }
        }
        let (sample, side) = convert_rows(c, &self.rows(inst, c.layer, pi))?;
        if skip_disabled && sample[304..308] == [0; 4] {
            return Ok(None);
        }
        Ok(Some(ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: shared_side(side) }))
    }

    /// Package the instance's current state into one `ParticleFrame` per record.
    pub fn frames(&self, inst: &EffectInstance) -> Result<Vec<ParticleFrame>> {
        if self.pack_parallel() {
            let mut frames = self.frames_parallel(inst)?;
            if let Some(mesh) = &self.animated_mesh {
                mesh.bind(inst, &self.configs, &mut frames)?;
            }
            return Ok(frames);
        }
        let mut out = Vec::with_capacity(self.configs.len());
        // ribbon: per (layer, renderer), this frame's live points and segments (built once).
        let mut ribbon: BTreeMap<(usize, u64), (Vec<Vec<InputRow>>, Vec<live_particles::RibbonSeg>)> = BTreeMap::new();
        let camera = inst.view_camera().map(|x| x as f64);
        // Each layer's live particle indices (slot order) listed once per call, not
        // scanned again for every record (`live().nth(c.particle)` per record was quadratic: rain.particles has
        // 601 records over its live pool). Same indices, same order.
        let mut live_ids: Vec<Option<Vec<usize>>> = vec![None; inst.pools.len()];
        for (r, (((rec, c), mode), uv)) in self.effect.records.iter().zip(&self.configs).zip(&self.ribbons).zip(&self.ribbon_uv).enumerate() {
            let pool = &inst.pools[c.layer];
            let live = || pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).map(|(i, _)| i);
            match mode {
                Some(mode) => {
                    if !ribbon.contains_key(&(c.layer, c.renderer)) {
                        let ids: Vec<usize> = live().collect();
                        let rows: Vec<Vec<InputRow>> = ids.iter().map(|&pi| self.rows(inst, c.layer, pi)).collect();
                        let points: Vec<live_particles::RibbonPoint> = ids.iter().zip(&rows).map(|(&pi, r)| (pool.particles[pi].self_id, pool.particles[pi].parent_self_id, &r[..])).collect();
                        let (segs, _) = live_particles::ribbon_segments(&points, c.renderer, *mode, camera)?;
                        ribbon.insert((c.layer, c.renderer), (rows, segs));
                    }
                    let (rows, segs) = &ribbon[&(c.layer, c.renderer)];
                    let (sample, side) = super::enchant::ribbon_frame(rec, c, rows, segs, *mode, camera, *uv)?;
                    need(rec.files.contains_key("atlas.d12") == side.iter().any(|(n, _)| *n == "atlas.d12"), "live atlas sidecar layout")?;
                    out.push(ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: shared_side(side) });
                }
                // c.particle = index among the live particles in slot order (captureFrame order).
                None => {
                    let fr = match live_ids[c.layer].get_or_insert_with(|| live().collect()).get(c.particle).copied() {
                        Some(pi) => self.pack_non_ribbon_slot(inst, r, c, pi, false)?.unwrap(),
                        None => {
                            if live_particles::convert_fast_on() {
                                live_particles::pack_empty_frame(c)
                            } else {
                                let (sample, side) = convert_rows(c, &[])?;
                                ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: shared_side(side) }
                            }
                        }
                    };
                    need(rec.files.contains_key("atlas.d12") == fr.side.contains_key("atlas.d12"), "live atlas sidecar layout")?;
                    out.push(fr);
                }
            }
        }
        if let Some(mesh) = &self.animated_mesh {
            mesh.bind(inst, &self.configs, &mut out)?;
        }
        Ok(out)
    }

    /// loadperf direct PVM: package all live particles and ribbon segments into `(record_index, ParticleFrame)` pairs.
    /// For direct-bound effects (`self.direct_pvm == true`), each renderer has 1 template record and every live
    /// particle / ribbon segment emits dynamically against that template index (no pre-baked slot cap).
    /// For legacy `.pack` effects (`self.direct_pvm == false`), delegates to [`Self::frames`] and returns enabled slots.
    pub fn frames_indexed(&self, inst: &EffectInstance) -> Result<Vec<(usize, ParticleFrame)>> {
        self.frames_indexed_with(inst, parallel_pack::indexed_parallel_on() && parallel_pack::on() && crate::workers::steal_on())
    }

    pub(super) fn frames_indexed_with(&self, inst: &EffectInstance, allow_parallel: bool) -> Result<Vec<(usize, ParticleFrame)>> {
        if !self.direct_pvm {
            return Ok(self
                .frames(inst)?
                .into_iter()
                .enumerate()
                .filter(|(_, f)| f.sample[304..308] != [0; 4])
                .collect());
        }
        let fast = live_particles::convert_fast_on();
        if self.animated_mesh.is_none() && self.configs.len() == 1 && self.ribbons[0].is_none() && fast {
            let rec = &self.effect.records[0];
            let base_c = &self.configs[0];
            let pool = &inst.pools[base_c.layer];
            if let Some(Some(plan)) = self.pack_plans.first()
                && plan.layer_ext_count == pool.ext_count
            {
                if allow_parallel && pool.particles.len() >= parallel_pack::PACK_PARALLEL_FROM {
                    let ids: Vec<usize> = pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).map(|(i, _)| i).collect();
                    if ids.len() >= parallel_pack::PACK_PARALLEL_FROM {
                        return Ok(self
                            .pack_indexed_non_ribbon_parallel(inst, 0, rec, base_c, &ids)?
                            .into_iter()
                            .filter(|(_, _, f)| f.sample[304..308] != [0; 4])
                            .map(|(r, _, f)| (r, f))
                            .collect());
                    }
                }
                let has_atlas_file = rec.files.contains_key("atlas.d12");
                let ec = pool.ext_count;
                let mut out = Vec::new();
                for (pi, p) in pool.particles.iter().enumerate() {
                    if p.is_dead() {
                        continue;
                    }
                    let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                    let Some(fr) = live_particles::pack_particle_frame(
                        base_c,
                        plan,
                        ext,
                        p.source_identity,
                        p.self_id,
                        p.parent_self_id,
                        true,
                    )? else {
                        continue;
                    };
                    need(has_atlas_file == fr.side.contains_key("atlas.d12"), "live atlas sidecar layout")?;
                    if fr.sample[304..308] != [0; 4] {
                        out.push((0, fr));
                    }
                }
                return Ok(out);
            }
        }
        let mut out_mesh: Vec<(usize, usize, ParticleFrame)> = Vec::new();
        let mut out_direct: Vec<(usize, ParticleFrame)> = Vec::new();
        let has_mesh = self.animated_mesh.is_some();
        let mut ribbon: BTreeMap<(usize, u64), (Vec<Vec<InputRow>>, Vec<live_particles::RibbonSeg>)> = BTreeMap::new();
        let camera = inst.view_camera().map(|x| x as f64);
        let mut live_ids: Vec<Option<Vec<usize>>> = vec![None; inst.pools.len()];
        let mut cached_rows: Vec<Option<Vec<Vec<InputRow>>>> = Vec::new();

        for (r, (((rec, base_c), mode), uv)) in self
            .effect
            .records
            .iter()
            .zip(&self.configs)
            .zip(&self.ribbons)
            .zip(&self.ribbon_uv)
            .enumerate()
        {
            let pool = &inst.pools[base_c.layer];
            let ids = live_ids[base_c.layer].get_or_insert_with(|| {
                pool.particles
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| !p.is_dead())
                    .map(|(i, _)| i)
                    .collect()
            });
            if ids.is_empty() {
                continue;
            }
            match mode {
                Some(mode) => {
                    if !ribbon.contains_key(&(base_c.layer, base_c.renderer)) {
                        let rows: Vec<Vec<InputRow>> = ids.iter().map(|&pi| self.rows(inst, base_c.layer, pi)).collect();
                        let points: Vec<live_particles::RibbonPoint> = ids
                            .iter()
                            .zip(&rows)
                            .map(|(&pi, r)| (pool.particles[pi].self_id, pool.particles[pi].parent_self_id, &r[..]))
                            .collect();
                        let (segs, _) = live_particles::ribbon_segments(&points, base_c.renderer, *mode, camera)?;
                        ribbon.insert((base_c.layer, base_c.renderer), (rows, segs));
                    }
                    let (rows, segs) = &ribbon[&(base_c.layer, base_c.renderer)];
                    let mut c = base_c.clone();
                    for si in 0..segs.len() {
                        c.particle = si;
                        let (sample, side) = super::enchant::ribbon_frame(rec, &c, rows, segs, *mode, camera, *uv)?;
                        if sample[304..308] == [0; 4] {
                            continue;
                        }
                        need(rec.files.contains_key("atlas.d12") == side.iter().any(|(n, _)| *n == "atlas.d12"), "live atlas sidecar layout")?;
                        let fr = ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: shared_side(side) };
                        if has_mesh {
                            out_mesh.push((r, si, fr));
                        } else {
                            out_direct.push((r, fr));
                        }
                    }
                }
                None => {
                    if allow_parallel && ids.len() >= parallel_pack::PACK_PARALLEL_FROM {
                        let chunk = self.pack_indexed_non_ribbon_parallel(inst, r, rec, base_c, ids)?;
                        if has_mesh {
                            out_mesh.extend(chunk);
                        } else {
                            out_direct.extend(chunk.into_iter().filter(|(_, _, f)| f.sample[304..308] != [0; 4]).map(|(r, _, f)| (r, f)));
                        }
                    } else if fast
                        && let Some(Some(plan)) = self.pack_plans.get(r)
                        && plan.layer_ext_count == pool.ext_count
                    {
                        let has_atlas_file = rec.files.contains_key("atlas.d12");
                        let ec = pool.ext_count;
                        for (slot_idx, &pi) in ids.iter().enumerate() {
                            let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                            let p = &pool.particles[pi];
                            let Some(fr) = live_particles::pack_particle_frame(
                                base_c,
                                plan,
                                ext,
                                p.source_identity,
                                p.self_id,
                                p.parent_self_id,
                                true,
                            )? else {
                                continue;
                            };
                            need(has_atlas_file == fr.side.contains_key("atlas.d12"), "live atlas sidecar layout")?;
                            if has_mesh {
                                out_mesh.push((r, slot_idx, fr));
                            } else if fr.sample[304..308] != [0; 4] {
                                out_direct.push((r, fr));
                            }
                        }
                    } else {
                        if cached_rows.is_empty() {
                            cached_rows.resize_with(inst.pools.len(), || None);
                        }
                        let layer_rows = cached_rows[base_c.layer].get_or_insert_with(|| {
                            ids.iter().map(|&pi| self.rows(inst, base_c.layer, pi)).collect()
                        });
                        let mut c = base_c.clone();
                        for (slot_idx, rw) in layer_rows.iter().enumerate() {
                            c.particle = slot_idx;
                            let (sample, side) = convert_rows(&c, rw)?;
                            if sample[304..308] == [0; 4] {
                                continue;
                            }
                            need(rec.files.contains_key("atlas.d12") == side.iter().any(|(n, _)| *n == "atlas.d12"), "live atlas sidecar layout")?;
                            let fr = ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: shared_side(side) };
                            if has_mesh {
                                out_mesh.push((r, slot_idx, fr));
                            } else {
                                out_direct.push((r, fr));
                            }
                        }
                    }
                }
            }
        }
        if let Some(mesh) = &self.animated_mesh {
            mesh.bind_indexed(inst, &mut out_mesh)?;
            return Ok(out_mesh
                .into_iter()
                .filter(|(_, _, f)| f.sample[304..308] != [0; 4])
                .map(|(r, _, f)| (r, f))
                .collect());
        }
        Ok(out_direct)
    }
}
/// One resident instance's native simulation.
pub struct NativeSim {
    pub inst: EffectInstance,
    effect: Arc<NativeEffect>,
    /// Placement world (row vectors): transforms effect space -> world space for `view.*` basis.
    world: M4,
    /// Inverse placement world (row vectors): host eye -> effect space for `view.*`.
    world_inv: Option<M4>,
    /// True when constructed via `EffectInstance::new_with_source_scene_view`
    /// (`view.axisSide_int_SceneCtx`, e.g. Arcane Sanctuary `stars.particles`).
    source_scene_view: bool,
    /// An object effect whose program reads the camera (`view.*`) ticks under the host view
    /// ([`object_view`]) instead of the probe camera.
    game_view: bool,
    /// Packaged frames of simulation frame `inst.frame - 1`: `(template_or_record_index, ParticleFrame)`.
    current: Option<Vec<(usize, ParticleFrame)>>,
    /// Effect-space camera eye baked into `current` for view-aligned (mode 0) ribbons.
    last_ribbon_camera: Option<[f32; 3]>,
    pub tick_ms: f64,
    /// perf trace (timing only): frame epoch of `trace_ns` and this frame's advance time.
    trace_epoch: u64,
    trace_ns: u64,
    culled: bool,
    frame_offset: usize,
    active_light_range: f32,
}
/// The host view (row vectors, renderer world) as the `view.*` input of an effect placed at `world`.
/// Map renderer view looks along +Z (LH), while PopcornFX `ViewInput::camera()` reads forward
/// from -Z (RH). Reflect optical depth column 2 (exact same conversion as `classfx::paladin_aura::particle_view`)
/// so `view.direction` points into the scene while keeping camera position, `view.axisUp`, and
/// `scene_view::side()` (`view.axisSide`) exact.
pub fn host_view_input(world: &M4, view: &M4) -> d2r_particles::pvm::runtime::ViewInput {
    let mut mv = mat(world, view);
    for row in mv.chunks_exact_mut(4) {
        row[2] = -row[2];
    }
    // Sanitize affine last column so `-0.0` never trips `scene_view::inverse_cofactors`.
    mv[3] = 0.0;
    mv[7] = 0.0;
    mv[11] = 0.0;
    mv[15] = 1.0;
    d2r_particles::pvm::runtime::ViewInput { view: mv }
}

/// Whether `program` calls a camera function other than `view.position` (`view.direction`, `view.axis*`): the
/// functions that read the camera rotation, which the probe camera (identity rotation at the host eye) got wrong.
pub fn program_reads_view_basis(program: &EffectProgram) -> bool {
    program.layers.iter().any(|l| {
        [&l.init, &l.physics, &l.time_fixed, &l.time_varying]
            .iter()
            .any(|p| p.functions.iter().any(|f| f.symbol.starts_with("view.") && !f.symbol.starts_with("view.position")))
    })
}

/// Whether `program` calls a camera function (`view.direction`, `view.position`, `view.axis*`).
pub fn program_reads_view(program: &EffectProgram) -> bool {
    program.layers.iter().any(|l| {
        [&l.init, &l.physics, &l.time_fixed, &l.time_varying].iter().any(|p| p.functions.iter().any(|f| f.symbol.starts_with("view.")))
    })
}

/// 1209 ( Q41a: the town portal is not face-on; row effect-object-yaw-unchecked).
/// SOURCE (installed programs, CPU probe `portal_face`): the town portal mesh layers (portalBack, the wave and
/// wavelet rings) read `view.direction` at birth, place the ring 3 units toward the camera and build its
/// orientation with `scene.orientation` from that direction. The orientation does not depend on the owner rotation.
/// Under the game camera it maps local +Z onto the reversed view ray (0.612, 0.5, 0.612): the ring faces the camera.
/// Under the probe camera (identity rotation, `view.direction` = (0, 0, -1)) it stays identity: the ring faces +Z,
/// 45 deg off the game camera in yaw and without the 30 deg tilt, the Q41a capture. The fire programs (`fire_*`,
/// `hellfire_*`) read the camera the same way (cards facing it, the fire cylinder 2 units behind along the ray).
/// Object effects never received the host view (only `source_scene_view` effects did), so every object program
/// that reads the camera ticked under the probe camera. Rule: an object effect (an instance with an owner: server
/// objects and map-placed objects) whose program calls a `view.*` function ticks under the host view, converted as
/// the Batch 12 scene-view effects are ([`host_view_input`]).
/// `D2R_OBJECT_FX_VIEW=0`: the probe camera (before); `=portal`: the town portal programs only.
pub fn object_view(key: &str, program: &EffectProgram) -> bool {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    let mode = *MODE.get_or_init(|| match std::env::var("D2R_OBJECT_FX_VIEW").as_deref().map(str::trim) {
        Ok("0") => 0,
        Ok("portal") => 1,
        _ => 2,
    });
    match mode {
        0 => false,
        1 => key.replace('\\', "/").to_ascii_lowercase().contains("/vfx_only/town_portal/vfx_town_portal_") && program_reads_view(program),
        _ => program_reads_view(program),
    }
}

/// An effect without an owner (map ambience: the env presets of the map windows)
/// takes the host view too when its program reads the camera ([`object_view`]). CPU census (`d2r-particles`
/// example `view_census`, installed programs): 718 of 1991 programs call `view.*`. Among the env presets the
/// ones that read `view.direction` or `view.axis*` (the Rogue Encampment `fx_campfiresmoke` and `fx_forgefx`, the
/// low hazes, the Lut Gholein sand haze, the forges, lava splashes, the Siege craters, the Arcane nebula and stardust)
/// ticked under the probe camera, so their camera-facing parts faced +Z. `view.position` was already the host eye
/// (the probe camera sits at the eye). Weather (`rain`, `snow`) and the `screenspaceVfx` programs (except `stars`,
/// which has its own scene view) do not read the camera. Excluded: the frontend scenes (source `frontend*`, keys
/// under `env/ui/`), whose camera is a separate question (unchanged).
/// `D2R_AMBIENT_FX_VIEW=0`: effects without an owner keep the probe camera (`D2R_OBJECT_FX_VIEW=0` turns
/// both off).
pub fn ambient_view(key: &str, source: &str) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = match AMBIENT_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::var("D2R_AMBIENT_FX_VIEW").map_or(true, |v| v.trim() != "0")),
    };
    on && ambient_scope(key, source)
}

/// Whether an effect without an owner is in the scope of [`ambient_view`]: not a frontend scene (the cinematic
/// stage sources `frontend*`, the realm create/select stage sources `data/hd/env/preset/ui/*.json`, and every
/// program under `env/ui/`).
pub fn ambient_scope(key: &str, source: &str) -> bool {
    let source = source.replace('\\', "/").to_ascii_lowercase();
    !source.starts_with("frontend") && !source.starts_with("data/hd/env/preset/ui/") && !key.replace('\\', "/").to_ascii_lowercase().contains("/env/ui/")
}

/// 1209 order 3 (harness `client-ambient`): 0 = `D2R_AMBIENT_FX_VIEW` decides, 1 = off, 2 = on.
/// Read at each instance start, so a world reopened after [`set_ambient_view_override`] uses the new value.
static AMBIENT_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Batch harness switch for [`ambient_view`] (`None`: the environment variable decides again).
pub fn set_ambient_view_override(on: Option<bool>) {
    AMBIENT_OVERRIDE.store(
        match on {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// 1209 order 3: started effects without an owner whose program reads the camera, in the scope of
/// [`ambient_view`]: `(key, world translation, reads the camera rotation)`. Recorded only after `ambient_log(true)` (batch harness), at
/// most 4096 rows.
static AMBIENT_LOG: std::sync::Mutex<Option<Vec<(String, [f32; 3], bool)>>> = std::sync::Mutex::new(None);
/// Starts (`true`, empty log) or stops (`false`) the ambient reader log.
pub fn ambient_log(on: bool) {
    if let Ok(mut g) = AMBIENT_LOG.lock() {
        *g = on.then(Vec::new);
    }
}
/// The rows recorded since `ambient_log(true)`.
pub fn ambient_log_rows() -> Vec<(String, [f32; 3], bool)> {
    AMBIENT_LOG.lock().ok().and_then(|g| g.clone()).unwrap_or_default()
}

/// Most worker threads that advance map particle instances in parallel (AUTHORED, as cast).
pub const ADVANCE_WORKERS: usize = 8;
/// Fewest instances worth spreading over workers (AUTHORED).
pub const ADVANCE_PARALLEL_FROM: usize = 8;
impl NativeSim {
    pub(crate) fn effect(&self) -> &Arc<NativeEffect> { &self.effect }
    /// Relative cost of advancing or packaging this instance, for balancing the workers' chunks.
    fn cost(&self) -> u64 {
        1 + self.inst.pools.iter().map(|pool| pool.particles.len() as u64).sum::<u64>()
    }
    pub(crate) fn world(&self) -> &M4 { &self.world }
    pub(crate) fn mark_culled(&mut self) {
        self.culled = true;
        self.current = None;
    }
    #[cfg(test)]
    pub(crate) fn is_culled(&self) -> bool { self.culled }
    #[cfg(test)]
    pub(crate) fn frame_offset(&self) -> usize { self.frame_offset }
    pub(crate) fn light_exempt_radius(&self) -> Option<f32> {
        self.effect
            .has_light_renderers()
            .then(|| self.active_light_range.max(self.effect.static_light_range).max(LIGHT_EXEMPT_RADIUS))
    }
    fn effective_target_peek(&self, raw_frame: usize) -> usize {
        raw_frame.saturating_sub(self.frame_offset)
    }
    fn incoming_view_camera(&self, eye: Option<[f32; 3]>, view: Option<M4>) -> [f32; 3] {
        if self.game_view
            && !self.source_scene_view
            && let Some(v) = view
        {
            return host_view_input(&self.world, &v).camera().0;
        }
        if self.source_scene_view {
            return self.inst.view_camera();
        }
        if let (Some(e), Some(w)) = (eye, self.world_inv.as_ref()) {
            return std::array::from_fn(|j| e[0] * w[j] + e[1] * w[4 + j] + e[2] * w[8 + j] + w[12 + j]);
        }
        self.inst.view_camera()
    }
    fn needs_advance(&self, f: usize, eye: Option<[f32; 3]>, view: Option<M4>) -> bool {
        if self.culled || (self.inst.frame as usize) <= self.effective_target_peek(f) {
            return true;
        }
        if !self.effect.has_view_aligned_ribbon() {
            return false;
        }
        let cam = self.incoming_view_camera(eye, view);
        self.inst.view_camera() != cam || (self.current.is_some() && self.last_ribbon_camera != Some(cam))
    }
    fn resolve_reentry(&mut self, raw_frame: usize, reentry_cap: usize) -> usize {
        if self.culled {
            self.culled = false;
            let nominal = raw_frame.saturating_sub(self.frame_offset);
            let needed = nominal.saturating_add(1).saturating_sub(self.inst.frame as usize);
            let cap = reentry_cap.max(1);
            if needed > cap {
                self.frame_offset = self.frame_offset.saturating_add(needed - cap);
            }
        }
        raw_frame.saturating_sub(self.frame_offset)
    }
    /// Steps this instance to simulation frame `f` (at most `catch_up` steps); the host eye
    /// `eye` (renderer world) sets the program's camera position first.
    fn advance_to(&mut self, f: usize, catch_up: usize, eye: Option<[f32; 3]>, view: Option<M4>) -> std::result::Result<(), String> {
        self.advance_to_with_pool(f, catch_up, eye, view, None)
    }

    /// Like [`Self::advance_to`], forwarding an optional worker pool runner for
    /// intra-layer parallel evolve of pure large layers (`rain.particles`, `snow.particles`).
    fn advance_to_with_pool(
        &mut self,
        f: usize,
        catch_up: usize,
        eye: Option<[f32; 3]>,
        view: Option<M4>,
        pool_run: Option<&(dyn Fn(usize, &(dyn Fn() + Sync)) + Sync)>,
    ) -> std::result::Result<(), String> {
        let target_f = self.resolve_reentry(f, REENTRY_CATCH_UP);
        if let (Some(e), Some(w)) = (eye, self.world_inv.as_ref()) {
            self.inst.cfg.camera_position = std::array::from_fn(|j| e[0] * w[j] + e[1] * w[4 + j] + e[2] * w[8 + j] + w[12 + j]);
        }
        let scene_view = self.source_scene_view.then(|| match view {
            Some(v) => host_view_input(&self.world, &v),
            None => d2r_particles::pvm::runtime::ViewInput::probe(self.inst.cfg.camera_position),
        });
        // The host view for an object effect that reads the camera (else the probe camera stays).
        if let (true, None, Some(v)) = (self.game_view, scene_view, view) {
            self.inst.set_view(host_view_input(&self.world, &v));
        }
        let t = std::time::Instant::now();
        let mut stepped = 0;
        let mut err = None;
        while (self.inst.frame as usize) <= target_f && stepped < catch_up {
            let step_res = match (scene_view, pool_run) {
                (Some(v), _) => self.inst.tick_with_source_scene_view(1.0 / 60.0, v),
                (None, Some(pool)) => self.inst.tick_frame_with_pool(1.0 / 60.0, pool),
                (None, None) => self.inst.tick_frame(1.0 / 60.0),
            };
            if let Err(e) = step_res {
                err = Some(e.0);
                break;
            }
            stepped += 1;
        }
        if stepped > 0 && self.effect.has_light_renderers() {
            self.active_light_range = self.effect.max_live_light_range(&self.inst);
        }
        let ns = t.elapsed().as_nanos() as u64;
        self.tick_ms += ns as f64 / 1e6;
        if crate::frame_trace::enabled() {
            use crate::frame_trace::{Slot, add, frame_epoch};
            let epoch = frame_epoch();
            if self.trace_epoch != epoch {
                self.trace_epoch = epoch;
                self.trace_ns = 0;
                add(Slot::ParticleInstances, 1);
            }
            self.trace_ns += ns;
            add(Slot::ParticleTickNs, ns);
            add(Slot::ParticleTicks, stepped as u64);
        }
        let ribbon_camera_changed = self.effect.has_view_aligned_ribbon()
            && self.last_ribbon_camera != Some(self.inst.view_camera());
        if stepped > 0 || ribbon_camera_changed {
            self.current = None;
        }
        err.map_or(Ok(()), Err)
    }
}
#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct NativeReport {
    pub seed_source: String,
    pub slot_rule: String,
    pub started: u64,
    pub stopped: u64,
    pub active: usize,
    pub max_active: usize,
    pub ticks: u64,
    pub tick_ms_total: f64,
    pub tick_ms_max_frame: f64,
    pub package_ms_total: f64,
    pub hold_draws: u64,
    pub errors: Vec<String>,
}
/// The native simulations of a streamer (one per resident instance).
pub struct NativeSet {
    pub cfg: NativeConfig,
    pub effects: BTreeMap<String, Arc<NativeEffect>>,
    pub sims: BTreeMap<u64, NativeSim>,
    report: NativeReport,
    /// Host camera eye in renderer world space (current frame), when set.
    eye: Option<[f32; 3]>,
    /// Host view matrix (row vectors, current frame) for `source_scene_view` effects.
    view: Option<M4>,
    /// [`Self::advance_all`] may spread instances over worker threads
    /// (`D2R_PARTICLE_PARALLEL=0` at start = off).
    pub(crate) parallel: bool,
    last_select_tick: Option<i64>,
    advancing_streak: u8,
    same_tick_reuse: bool,
    /// Effect keys left out because their program is unported: never parsed again, never reported again.
    unported: BTreeSet<String>,
    /// Every effect that ever started a simulation, once each.
    pub(crate) started: Vec<Arc<NativeEffect>>,
}
/// A closing scene hands its effect programs and recordings to a thread that frees them. They are plain
/// memory (bound programs, recorded frames, file bytes; no device object), and freeing the set of the character
/// select scene took 0.6 s on the thread that closes it at the Play click (join-bench profile, 2026-12-04).
/// `D2R_PARTICLE_FREE_THREAD=0`: freed in place, as before.
impl Drop for NativeSet {
    fn drop(&mut self) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if self.effects.len() < 8 || !*ON.get_or_init(|| !std::env::var("D2R_PARTICLE_FREE_THREAD").is_ok_and(|v| v.trim() == "0")) {
            return;
        }
        // The instances first (each holds its effect), so the map below holds the last references.
        self.sims.clear();
        let effects = (std::mem::take(&mut self.effects), std::mem::take(&mut self.started));
        if let Err(e) = std::thread::Builder::new().name("particle-set-free".into()).spawn(move || drop(effects)) {
            eprintln!("particle set freed in place ({e})");
        }
    }
}
/// Share the cast state's bound programs (only with GameFiles active, where both
/// bindings read the same installed bytes by key). `D2R_NATIVE_SHARE=0` off. AUTHORED host policy.
pub fn share() -> bool {
    d2r_assets::gamefiles::active().is_some() && std::env::var("D2R_NATIVE_SHARE").map_or(true, |v| v != "0")
}
impl NativeSet {
    /// Bind every catalogue effect up front (no binding on the frame thread).
    pub fn new(cfg: NativeConfig, catalogue: &Catalogue) -> Result<Self> {
        let mut effects = BTreeMap::new();
        let mut shared = 0usize;
        let mut todo: Vec<(&String, &Arc<ParticleEffect>)> = Vec::new();
        for (k, e) in &catalogue.effects {
            // 904: the dynamic exp-orb programs are bound and simulated by `experience_orbs::Orbs`.
            // The skull missiles are drawn from their recordings (`skull`), never simulated here.
            if super::experience_orbs::ORB_BUNDLES.iter().any(|(f, _)| f == k) || super::skull::is_skull(k) {
                continue;
            }
            // A program the cast state bound from this same effect (same
            // `Arc<ParticleEffect>`, same installed bytes through GameFiles) is shared, not bound a second time on the
            // open thread (192 cast programs, about 2.7 s in the user's int log). D2R_NATIVE_SHARE=0: bound again.
            if let Some(n) = share().then(|| super::cast::shared_effect(k)).flatten().filter(|n| Arc::ptr_eq(&n.effect, e)) {
                shared += 1;
                effects.insert(k.clone(), n);
                continue;
            }
            todo.push((k, e));
        }
        // The programs left are bound beside each other. Each binding reads only its own effect (the
        // cast state binds the same way on its threads), and one after the other they held the thread that builds
        // the scene for 0.6 s (join-bench profile, 2026-12-04). D2R_NATIVE_BIND_THREADS=0: one by one, as before.
        static THREADS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let threads = if *THREADS.get_or_init(|| !std::env::var("D2R_NATIVE_BIND_THREADS").is_ok_and(|v| v.trim() == "0")) { todo.len().min(8) } else { 1 };
        let slots: Vec<std::sync::Mutex<Option<Result<NativeEffect>>>> = todo.iter().map(|_| std::sync::Mutex::new(None)).collect();
        if threads > 1 {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let (todo, slots, next, dir) = (&todo, &slots, &next, cfg.extracted.as_path());
            std::thread::scope(|sc| {
                for _ in 0..threads {
                    let _ = std::thread::Builder::new().name("native bind".into()).spawn_scoped(sc, move || {
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((_, e)) = todo.get(i) else { break };
                            let r = NativeEffect::load(dir, (*e).clone());
                            *slots[i].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
                        }
                    });
                }
            });
        }
        let mut unported = BTreeSet::new();
        for ((k, e), slot) in todo.iter().zip(slots) {
            // A slot no thread filled (no thread could start, or the one-by-one route) is bound here.
            let bound = match slot.into_inner().unwrap_or_else(|p| p.into_inner()) {
                Some(r) => r,
                None => NativeEffect::load(&cfg.extracted, (*e).clone()),
            };
            match admit(k, bound)? {
                Some(n) => {
                    effects.insert((*k).clone(), Arc::new(n));
                }
                None => {
                    unported.insert((*k).clone());
                }
            }
        }
        if shared > 0 {
            println!("906 nativeshare: {shared} of {} catalogue programs shared with the cast state's binding (D2R_NATIVE_SHARE=0: bound again)", effects.len());
        }
        let report = NativeReport { seed_source: "HOST POLICY root word = FNV-1a32(source#entity@x,z) (887r A.3); native child rule parentWord+RandomSeedModifier+111 (887r A.1)".into(), slot_rule: format!("{:?}", cfg.slot_rule), ..Default::default() };
        Ok(Self { cfg, effects, sims: BTreeMap::new(), report, eye: None, view: None, parallel: std::env::var("D2R_PARTICLE_PARALLEL").map_or(true, |v| v != "0"), last_select_tick: None, advancing_streak: 0, same_tick_reuse: false, unported, started: Vec::new() })
    }
    /// Bind and register a lazily-loaded catalogue effect into `self.effects` if not already bound.
    pub fn ensure_registered(&mut self, key: &str, effect: Arc<ParticleEffect>) {
        if self.effects.contains_key(key)
            || self.unported.contains(key)
            || super::experience_orbs::ORB_BUNDLES.iter().any(|(f, _)| *f == key)
            || super::skull::is_skull(key)
        {
            return;
        }
        let bound = if let Some(n) = share()
            .then(|| super::cast::shared_effect(key))
            .flatten()
            .filter(|n| Arc::ptr_eq(&n.effect, &effect))
        {
            Ok(n)
        } else {
            NativeEffect::load(&self.cfg.extracted, effect).map(Arc::new)
        };
        match admit(key, bound) {
            Ok(Some(n)) => {
                self.effects.insert(key.to_owned(), n);
            }
            Ok(None) => {
                self.unported.insert(key.to_owned());
            }
            Err(e) => self.error(format!("register {key}: {e}")),
        }
    }
    pub fn start(&mut self, instance: &ParticleInstance) {
        if self.unported.contains(&instance.key) {
            return;
        }
        let Some(effect) = self.effects.get(&instance.key).cloned() else {
            self.error(format!("#{}: effect {} not bound", instance.serial, instance.key));
            return;
        };
        let cfg = self.cfg.instance_config(instance);
        let source_scene_view = !cfg.allow_reference_stubs
            && effect.program.probe_host_functions.is_empty()
            && effect.program.reference_stubs.as_slice() == ["view.axisSide_int_SceneCtx"];
        // A server object effect that the default host refuses (probe host
        // function or verified reference stub) starts under the cast instance rule, as its pack did.
        let game_view = !source_scene_view
            && object_view(&instance.key, &effect.program)
            && (instance.owner.is_some() || ambient_view(&instance.key, &instance.source));
        if instance.owner.is_none() && !source_scene_view {
            if let Ok(mut g) = AMBIENT_LOG.lock() {
                if let Some(rows) = g.as_mut().filter(|r| r.len() < 4096) {
                    if ambient_scope(&instance.key, &instance.source) && program_reads_view(&effect.program) {
                        rows.push((instance.key.clone(), [instance.world[12], instance.world[13], instance.world[14]], program_reads_view_basis(&effect.program)));
                    }
                }
            }
        }
        let made = if source_scene_view {
            EffectInstance::new_with_source_scene_view(effect.program.clone(), cfg.clone())
        } else {
            let probe = !effect.program.probe_host_functions.is_empty();
            #[cfg(feature = "map-viewer")]
            let probe = probe && instance.entity_id & crate::world_host::object_state::DYN_ID != crate::world_host::object_state::DYN_ID;
            crate::prepared::packaging::render_instance(effect.program.clone(), cfg.clone(), probe)
        };
        #[cfg(feature = "map-viewer")]
        let made = if source_scene_view {
            made
        } else {
            crate::world_host::object_state::live_retry(made, &effect.program, cfg, instance.entity_id)
        };
        match made {
            Ok(inst) => {
                let active_light_range = effect.static_light_range;
                if !self.started.iter().any(|e| Arc::ptr_eq(e, &effect)) {
                    self.started.push(effect.clone());
                }
                self.sims.insert(instance.serial, NativeSim { inst, effect, world: instance.world, world_inv: inverse(&instance.world).ok(), source_scene_view, game_view, current: None, last_ribbon_camera: None, tick_ms: 0.0, trace_epoch: u64::MAX, trace_ns: 0, culled: false, frame_offset: 0, active_light_range });
                self.report.started += 1;
                self.report.max_active = self.report.max_active.max(self.sims.len());
            }
            Err(e) => self.error(format!("#{}: {}", instance.serial, e.0)),
        }
    }
    pub fn stop(&mut self, serial: u64) {
        if let Some(s) = self.sims.remove(&serial) {
            self.report.stopped += 1;
            self.report.ticks += s.inst.frame;
            self.report.tick_ms_total += s.tick_ms;
        }
    }
    fn error(&mut self, e: String) {
        if self.report.errors.len() < 16 {
            self.report.errors.push(e);
        }
    }
    /// Host camera eye (renderer world) of the current frame for the `view.*` functions.
    pub fn set_eye(&mut self, eye: [f32; 3]) {
        self.eye = Some(eye);
    }
    /// Host camera view matrix (row vectors) for `source_scene_view` effects.
    pub fn set_view(&mut self, view: M4) {
        self.view = Some(view);
    }
    pub(crate) fn sim_light_exempt(&self, serial: u64, world: &M4, frustum: &Frustum) -> bool {
        let Some(r) = self.sims.get(&serial).and_then(NativeSim::light_exempt_radius) else {
            return false;
        };
        frustum.contains_point_radius([world[12], world[13], world[14]], r)
    }
    pub fn advance(&mut self, serial: u64, f: usize) {
        let (catch_up, eye, view) = (self.cfg.catch_up, self.eye, self.view);
        let Some(sim) = self.sims.get_mut(&serial) else { return };
        if let Err(e) = sim.advance_to(f, catch_up, eye, view) {
            self.error(format!("#{serial}: {e}"));
            self.sims.remove(&serial);
        }
    }
    pub fn advance_all(&mut self, targets: &BTreeMap<u64, usize>) {
        let sorted: Vec<(u64, usize)> = targets.iter().map(|(&s, &f)| (s, f)).collect();
        self.advance_sorted(&sorted, false);
    }
    /// Advances sorted `(serial, target_frame)` pairs, optionally marking skipped sims culled.
    pub(crate) fn advance_sorted(&mut self, targets: &[(u64, usize)], mark_skipped_culled: bool) {
        let workers = crate::workers::cores().saturating_sub(1).clamp(1, ADVANCE_WORKERS);
        let (catch_up, eye, view) = (self.cfg.catch_up, self.eye, self.view);
        let steal_on = crate::workers::steal_on();
        let evolve_par_on = d2r_particles::pvm::pvm_evolve_par_on();
        let can_large = self.parallel && workers > 1 && steal_on && evolve_par_on;
        let mut small_raw: Vec<(u64, usize, &mut NativeSim)> = Vec::with_capacity(targets.len());
        let mut large: Vec<(u64, usize, &mut NativeSim)> = Vec::new();
        let mut ti = 0usize;
        for (&serial, sim) in self.sims.iter_mut() {
            while ti < targets.len() && targets[ti].0 < serial {
                ti += 1;
            }
            if ti < targets.len() && targets[ti].0 == serial {
                let f = targets[ti].1;
                ti += 1;
                if can_large && sim.inst.has_large_parallel_layer() {
                    large.push((serial, f, sim));
                } else {
                    small_raw.push((serial, f, sim));
                }
            } else if mark_skipped_culled {
                sim.mark_culled();
            }
        }
        let has_large = !large.is_empty();
        let parallel = self.parallel && workers > 1 && (small_raw.len() + large.len() >= ADVANCE_PARALLEL_FROM || has_large);
        if !parallel {
            let mut errors: Vec<(u64, String)> = Vec::new();
            for (s, f, sim) in small_raw.into_iter().chain(large) {
                if let Err(e) = sim.advance_to(f, catch_up, eye, view) {
                    errors.push((s, e));
                }
            }
            for (serial, e) in errors {
                self.error(format!("#{serial}: {e}"));
                self.sims.remove(&serial);
            }
            return;
        }
        use crate::frame_trace::{Slot as TraceSlot, max as max};
        if steal_on {
            let errors = std::sync::Mutex::new(Vec::new());
            if !small_raw.is_empty() {
                if small_raw.len() >= ADVANCE_PARALLEL_FROM {
                    let n = workers.min(crate::workers::capacity() + 1).min(small_raw.len());
                    let mut small_raw = small_raw;
                    let costs: Vec<u64> = small_raw.iter().map(|(_, _, sim)| sim.cost()).collect();
                    let t = std::time::Instant::now();
                    let (r, failed) = claim::run(n, &mut small_raw, &costs, &|(s, f, sim), failed| {
                        if let Err(e) = sim.advance_to(*f, catch_up, eye, view) {
                            failed.push((*s, e));
                        }
                    });
                    max(TraceSlot::SelAdvWorkMaxNs, t.elapsed().as_nanos() as u64);
                    errors.lock().unwrap_or_else(|p| p.into_inner()).extend(failed);
                    max(TraceSlot::SelAdvStartNs, r.start_max_ns);
                    crate::frame_trace::add(TraceSlot::SelAdvJoinNs, r.join_wait_ns);
                    crate::frame_trace::add(TraceSlot::SelAdvRevoked, r.revoked as u64);
                    if r.panicked {
                        errors.lock().unwrap_or_else(|p| p.into_inner()).push((u64::MAX, "particle advance worker panicked".to_string()));
                    }
                } else {
                    let t = std::time::Instant::now();
                    for (s, f, sim) in small_raw {
                        if let Err(e) = sim.advance_to(f, catch_up, eye, view) {
                            errors.lock().unwrap_or_else(|p| p.into_inner()).push((s, e));
                        }
                    }
                    max(TraceSlot::SelAdvWorkMaxNs, t.elapsed().as_nanos() as u64);
                }
            }
            let max_w = workers.min(crate::workers::capacity() + 1);
            let pool_run = |want: usize, work: &(dyn Fn() + Sync)| {
                let n = want.min(max_w).max(1);
                let r = crate::workers::steal(n, work);
                max(TraceSlot::SelAdvStartNs, r.start_max_ns);
                crate::frame_trace::add(TraceSlot::SelAdvJoinNs, r.join_wait_ns);
                crate::frame_trace::add(TraceSlot::SelAdvRevoked, r.revoked as u64);
            };
            for (s, f, sim) in large {
                let t = std::time::Instant::now();
                if let Err(e) = sim.advance_to_with_pool(f, catch_up, eye, view, Some(&pool_run)) {
                    errors.lock().unwrap_or_else(|p| p.into_inner()).push((s, e));
                }
                max(TraceSlot::SelAdvWorkMaxNs, t.elapsed().as_nanos() as u64);
            }
            let mut errors = errors.into_inner().unwrap_or_else(|p| p.into_inner());
            errors.sort();
            for (serial, e) in errors {
                self.error(format!("#{serial}: {e}"));
                self.sims.remove(&serial);
            }
            return;
        }
        let pooled = crate::workers::pool_on();
        let workers = if pooled { workers.min(crate::workers::capacity() + 1) } else { workers };
        let total = small_raw.len() + large.len();
        let n = workers.min(total).max(1);
        let mut parts: Vec<Vec<(u64, usize, &mut NativeSim)>> = (0..n).map(|_| Vec::new()).collect();
        for (i, entry) in small_raw.into_iter().chain(large).enumerate() {
            parts[i % n].push(entry);
        }
        let errors: Vec<(u64, String)> = if pooled {
            let parts: Vec<std::sync::Mutex<Vec<(u64, usize, &mut NativeSim)>>> = parts.into_iter().map(std::sync::Mutex::new).collect();
            let errors = std::sync::Mutex::new(Vec::new());
            let r = crate::workers::broadcast(n, &|i| {
                let t = std::time::Instant::now();
                let mut part = parts[i].lock().unwrap_or_else(|p| p.into_inner());
                for (s, f, sim) in part.iter_mut() {
                    if let Err(e) = sim.advance_to(*f, catch_up, eye, view) {
                        errors.lock().unwrap_or_else(|p| p.into_inner()).push((*s, e));
                    }
                }
                max(TraceSlot::SelAdvWorkMaxNs, t.elapsed().as_nanos() as u64);
            });
            max(TraceSlot::SelAdvStartNs, r.start_max_ns);
            crate::frame_trace::add(TraceSlot::SelAdvJoinNs, r.join_wait_ns);
            let mut errors = errors.into_inner().unwrap_or_else(|p| p.into_inner());
            if r.panicked {
                errors.push((u64::MAX, "particle advance worker panicked".to_string()));
            }
            errors
        } else {
            let t0 = std::time::Instant::now();
            std::thread::scope(|sc| {
                let mut parts = parts.into_iter();
                let mine = parts.next().unwrap_or_default();
                let handles: Vec<_> = parts
                    .map(|part| {
                        sc.spawn(move || {
                            max(TraceSlot::SelAdvStartNs, t0.elapsed().as_nanos() as u64);
                            let t = std::time::Instant::now();
                            let e = part.into_iter().filter_map(|(s, f, sim)| sim.advance_to(f, catch_up, eye, view).err().map(|e| (s, e))).collect::<Vec<_>>();
                            max(TraceSlot::SelAdvWorkMaxNs, t.elapsed().as_nanos() as u64);
                            e
                        })
                    })
                    .collect();
                let t = std::time::Instant::now();
                let mut errors: Vec<(u64, String)> = mine.into_iter().filter_map(|(s, f, sim)| sim.advance_to(f, catch_up, eye, view).err().map(|e| (s, e))).collect();
                max(TraceSlot::SelAdvWorkMaxNs, t.elapsed().as_nanos() as u64);
                let tj = std::time::Instant::now();
                for h in handles {
                    errors.extend(h.join().unwrap_or_else(|_| vec![(u64::MAX, "particle advance worker panicked".to_string())]));
                }
                crate::frame_trace::add(TraceSlot::SelAdvJoinNs, tj.elapsed().as_nanos() as u64);
                errors
            })
        };
        let mut errors = errors;
        errors.sort();
        for (serial, e) in errors {
            self.error(format!("#{serial}: {e}"));
            self.sims.remove(&serial);
        }
    }
    pub fn package_visible(&mut self, visible: &[(u64, usize)]) {
        if visible.windows(2).all(|w| w[0].0 < w[1].0) {
            self.package_visible_sorted(visible);
        } else {
            let mut sorted = visible.to_vec();
            sorted.sort_unstable_by_key(|&(s, _)| s);
            sorted.dedup_by_key(|(s, _)| *s);
            self.package_visible_sorted(&sorted);
        }
    }
    pub(crate) fn package_visible_sorted(&mut self, visible: &[(u64, usize)]) {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ON.get_or_init(|| std::env::var("D2R_PARTICLE_PACKAGE_PARALLEL").map_or(true, |v| v.trim() != "0")) {
            return;
        }
        if !self.parallel || !crate::workers::steal_on() || visible.is_empty() {
            return;
        }
        let (catch_up, eye, view) = (self.cfg.catch_up, self.eye, self.view);
        let mut small_raw: Vec<(u64, &mut NativeSim)> = Vec::new();
        let mut large: Vec<(u64, &mut NativeSim)> = Vec::new();
        let mut adv_errors: Vec<(u64, String)> = Vec::new();
        let mut vi = 0usize;
        for (&serial, sim) in self.sims.iter_mut() {
            while vi < visible.len() && visible[vi].0 < serial {
                vi += 1;
            }
            if vi >= visible.len() || visible[vi].0 != serial {
                continue;
            }
            let f = visible[vi].1;
            vi += 1;
            if sim.needs_advance(f, eye, view) {
                if let Err(e) = sim.advance_to(f, catch_up, eye, view) {
                    adv_errors.push((serial, e));
                    continue;
                }
            }
            if sim.current.is_some() {
                continue;
            }
            let is_large = if sim.effect.direct_pvm {
                sim.effect.has_large_non_ribbon(&sim.inst)
            } else {
                sim.effect.pack_parallel()
            };
            if is_large {
                large.push((serial, sim));
            } else {
                small_raw.push((serial, sim));
            }
        }
        if small_raw.len() < 4 && large.is_empty() && adv_errors.is_empty() {
            return;
        }
        let t2 = std::time::Instant::now();
        let errors = std::sync::Mutex::new(adv_errors);
        let mut panicked = false;
        if small_raw.len() >= 4 {
            let workers = crate::workers::cores().saturating_sub(1).clamp(1, ADVANCE_WORKERS);
            let n = workers.min(crate::workers::capacity() + 1).min(small_raw.len());
            if n >= 2 {
                let mut small_raw = small_raw;
                let costs: Vec<u64> = small_raw.iter().map(|(_, sim)| sim.cost()).collect();
                let (r, failed) = claim::run(n, &mut small_raw, &costs, &|(serial, sim), failed| {
                    let res = if sim.effect.direct_pvm {
                        sim.effect.frames_indexed_with(&sim.inst, false)
                    } else {
                        sim.effect.frames(&sim.inst).map(|v| v.into_iter().enumerate().collect())
                    };
                    match res {
                        Ok(fr) => {
                            sim.last_ribbon_camera = Some(sim.inst.view_camera());
                            sim.current = Some(fr);
                        }
                        Err(e) => failed.push((*serial, e.to_string())),
                    }
                });
                errors.lock().unwrap_or_else(|p| p.into_inner()).extend(failed);
                panicked |= r.panicked;
            }
        }
        for (serial, sim) in large {
            let res = if sim.effect.direct_pvm {
                sim.effect.frames_indexed(&sim.inst)
            } else {
                sim.effect.frames(&sim.inst).map(|v| v.into_iter().enumerate().collect())
            };
            match res {
                Ok(fr) => {
                    sim.last_ribbon_camera = Some(sim.inst.view_camera());
                    sim.current = Some(fr);
                }
                Err(e) => errors.lock().unwrap_or_else(|p| p.into_inner()).push((serial, e.to_string())),
            }
        }
        self.report.package_ms_total += t2.elapsed().as_secs_f64() * 1e3;
        crate::frame_trace::add_since(crate::frame_trace::Slot::ParticlePackageNs, t2);
        let mut errors = errors.into_inner().unwrap_or_else(|p| p.into_inner());
        if panicked {
            errors.push((u64::MAX, "particle package worker panicked".to_string()));
        }
        errors.sort();
        for (serial, e) in errors {
            self.error(format!("#{serial}: {e}"));
            self.sims.remove(&serial);
        }
    }

    fn update_tick_reuse(&mut self, now: f64) {
        let tick = (now * 60.0).floor() as i64;
        if self.last_select_tick == Some(tick) {
            self.advancing_streak = 0;
            self.same_tick_reuse = true;
        } else {
            self.last_select_tick = Some(tick);
            self.advancing_streak = self.advancing_streak.saturating_add(1);
            if self.advancing_streak >= 16 {
                self.same_tick_reuse = false;
            }
        }
    }

    /// Emit visible draws for sorted `(serial, age)` map instances in a single lockstep scan.
    pub(super) fn emit_visible_into(
        &mut self,
        visible: &[(u64, usize)],
        instances: &BTreeMap<u64, ParticleInstance>,
        now: f64,
        out: &mut Vec<ParticleDraw>,
        stats: &mut ParticleFrameStats,
        hold_out: &mut u64,
    ) -> Vec<(u64, usize)> {
        self.update_tick_reuse(now);
        let reuse = self.same_tick_reuse;
        let (catch_up, eye, view) = (self.cfg.catch_up, self.eye, self.view);
        let trace_on = crate::frame_trace::enabled();
        let mut unhandled = Vec::new();
        let mut failed: Vec<(u64, String)> = Vec::new();
        let mut vi = 0usize;
        for (&serial, sim) in self.sims.iter_mut() {
            while vi < visible.len() && visible[vi].0 < serial {
                unhandled.push(visible[vi]);
                vi += 1;
            }
            if vi >= visible.len() || visible[vi].0 != serial {
                continue;
            }
            let f = visible[vi].1;
            vi += 1;
            if sim.needs_advance(f, eye, view) {
                if let Err(e) = sim.advance_to(f, catch_up, eye, view) {
                    failed.push((serial, e));
                    unhandled.push((serial, f));
                    continue;
                }
            }
            if trace_on {
                crate::frame_trace::add(crate::frame_trace::Slot::ParticleVisibleInstances, 1);
                crate::frame_trace::add(crate::frame_trace::Slot::ParticleVisibleTickNs, std::mem::take(&mut sim.trace_ns));
            }
            if sim.current.is_none() {
                let t2 = std::time::Instant::now();
                let res = if sim.effect.direct_pvm {
                    sim.effect.frames_indexed(&sim.inst)
                } else {
                    sim.effect.frames(&sim.inst).map(|v| v.into_iter().enumerate().collect())
                };
                self.report.package_ms_total += t2.elapsed().as_secs_f64() * 1e3;
                crate::frame_trace::add_since(crate::frame_trace::Slot::ParticlePackageNs, t2);
                match res {
                    Ok(fr) => {
                        sim.last_ribbon_camera = Some(sim.inst.view_camera());
                        sim.current = Some(fr);
                    }
                    Err(e) => {
                        failed.push((serial, e.to_string()));
                        unhandled.push((serial, f));
                        continue;
                    }
                }
            }
            let target_f = sim.effective_target_peek(f);
            let hold = (sim.inst.frame as usize) <= target_f;
            if hold {
                self.report.hold_draws += 1;
            }
            let key = instances.get(&serial).map_or("", |i| i.key.as_str());
            if reuse {
                let Some(frames) = sim.current.as_ref() else {
                    unhandled.push((serial, f));
                    continue;
                };
                out.reserve(frames.len());
                for (r, frame) in frames {
                    if hold {
                        stats.tail_hold_draws += 1;
                        *hold_out += 1;
                    }
                    plane_lit::diag(key, *r, "select", || format!("live alive {:?} hold {hold} f {f}", &frame.sample[304..308]));
                    if frame.sample[304..308] != [0; 4] {
                        stats.live_draws += 1;
                        out.push(ParticleDraw { instance: serial, record: *r, frame: f, data: Some(frame.clone()) });
                    }
                }
            } else {
                let Some(frames) = sim.current.take() else {
                    unhandled.push((serial, f));
                    continue;
                };
                out.reserve(frames.len());
                for (r, frame) in frames {
                    if hold {
                        stats.tail_hold_draws += 1;
                        *hold_out += 1;
                    }
                    plane_lit::diag(key, r, "select", || format!("live alive {:?} hold {hold} f {f}", &frame.sample[304..308]));
                    if frame.sample[304..308] != [0; 4] {
                        stats.live_draws += 1;
                        out.push(ParticleDraw { instance: serial, record: r, frame: f, data: Some(frame) });
                    }
                }
            }
        }
        while vi < visible.len() {
            unhandled.push(visible[vi]);
            vi += 1;
        }
        for (serial, e) in failed {
            self.error(format!("#{serial}: {e}"));
            self.sims.remove(&serial);
        }
        unhandled
    }

    /// Advance (if needed) and package instance `serial` at simulation frame `f` with dynamic
    /// `(record_index, ParticleSource)` pairs (supports direct-PVM template records with zero slot cap).
    pub fn view_indexed(&mut self, serial: u64, f: usize) -> Option<Vec<(usize, ParticleSource)>> {
        self.advance(serial, f);
        let sim = self.sims.get_mut(&serial)?;
        if crate::frame_trace::enabled() {
            crate::frame_trace::add(crate::frame_trace::Slot::ParticleVisibleInstances, 1);
            crate::frame_trace::add(crate::frame_trace::Slot::ParticleVisibleTickNs, std::mem::take(&mut sim.trace_ns));
        }
        let mut err = None;
        let t2 = std::time::Instant::now();
        if sim.current.is_none() {
            let res = if sim.effect.direct_pvm {
                sim.effect.frames_indexed(&sim.inst)
            } else {
                sim.effect.frames(&sim.inst).map(|v| v.into_iter().enumerate().collect())
            };
            match res {
                Ok(fr) => {
                    sim.last_ribbon_camera = Some(sim.inst.view_camera());
                    sim.current = Some(fr);
                }
                Err(e) => err = Some(e.to_string()),
            }
        }
        let target_f = sim.effective_target_peek(f);
        let have = sim.inst.frame as usize;
        let current = sim.current.clone();
        self.report.package_ms_total += t2.elapsed().as_secs_f64() * 1e3;
        crate::frame_trace::add_since(crate::frame_trace::Slot::ParticlePackageNs, t2);
        if let Some(e) = err {
            self.error(format!("#{serial}: {e}"));
            self.sims.remove(&serial);
            return None;
        }
        let hold = have <= target_f;
        if hold {
            self.report.hold_draws += 1;
        }
        current.map(|v| v.into_iter().map(|(r, frame)| (r, ParticleSource::Live { frame, hold })).collect())
    }
    /// Advance (if needed) and package instance `serial` at simulation frame `f`.
    pub fn view(&mut self, serial: u64, f: usize) -> Option<Vec<ParticleSource>> {
        self.view_indexed(serial, f).map(|v| v.into_iter().map(|(_, s)| s).collect())
    }
    pub fn note_frame(&mut self, ms: f64) {
        self.report.tick_ms_max_frame = self.report.tick_ms_max_frame.max(ms);
    }
    pub fn report(&self) -> NativeReport {
        let mut r = self.report.clone();
        r.active = self.sims.len();
        for s in self.sims.values() {
            r.ticks += s.inst.frame;
            r.tick_ms_total += s.tick_ms;
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }

    /// 1209 order 2: effects without an owner take the host view outside the frontend scenes.
    #[test]
    fn ambient_view_scope() {
        if std::env::var_os("D2R_AMBIENT_FX_VIEW").is_some() {
            return;
        }
        assert!(ambient_view("data/hd/vfx/particles/env/act1/outdoors/fx_campfiresmoke.particles", "generated 32-48"));
        assert!(!ambient_view("data/hd/vfx/particles/env/ui/fx_uifrontendact1_clouds.particles", "generated 0-0"));
        assert!(!ambient_view("data/hd/vfx/particles/env/common/generic/fx_floorhaze_20x20.particles", "frontendact2/act1"));
        assert!(!ambient_view("data/hd/vfx/particles/objects/braziers/tiki_torch_1/vfx_tikitorch1_opened.particles", "data/hd/env/preset/ui/frontendact2.json"));
        // Order 3 batch override (the only test that sets it; restored before the asserts can fail the run).
        let smoke = "data/hd/vfx/particles/env/act1/outdoors/fx_campfiresmoke.particles";
        set_ambient_view_override(Some(false));
        let off = ambient_view(smoke, "generated 32-48");
        set_ambient_view_override(Some(true));
        let on = ambient_view(smoke, "generated 32-48") && !ambient_view(smoke, "frontendact2/act1");
        set_ambient_view_override(None);
        assert!(!off && on && ambient_view(smoke, "generated 32-48"));
    }

    /// 1209 order 2: the census facts the ambient rule rests on.
    #[test]
    #[ignore = "reads the installed ambient and waypoint programs; CPU only"]
    fn ambient_and_waypoint_programs_that_read_the_camera() {
        let _ = d2r_assets::gamefiles::init_from_env().unwrap();
        let config = NativeConfig::new(&repo());
        let read = |key: &str| {
            let bytes = d2r_assets::gamefiles::read_under(&config.extracted, key).unwrap();
            program_reads_view(&EffectProgram::bind(&bytes).unwrap())
        };
        assert!(read("data/hd/vfx/particles/env/act1/outdoors/fx_campfiresmoke.particles"));
        assert!(read("data/hd/vfx/particles/env/common/generic/fx_ambienthaze_low_20x20.particles"));
        assert!(read("data/hd/vfx/particles/objects/waypoint_portals/waypoint_fire/vfx_waypoint_fire.particles"));
        assert!(!read(crate::map_particles::rain::RAIN_PROGRAM));
        assert!(!read(crate::map_particles::rain::SNOW_PROGRAM));
    }

    /// The town portal and fire programs call `view.*` (they take the host view); the census of
    /// the other packed effect-only programs is printed.
    #[test]
    #[ignore = "reads the installed object effect programs; CPU only"]
    fn object_effects_that_read_the_camera() {
        let _ = d2r_assets::gamefiles::init_from_env().unwrap();
        let config = NativeConfig::new(&repo());
        let read = |key: &str| {
            let bytes = d2r_assets::gamefiles::read_under(&config.extracted, key).unwrap();
            program_reads_view(&EffectProgram::bind(&bytes).unwrap())
        };
        for key in [
            "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff.particles",
            "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff_newred.particles",
            "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff_redversion.particles",
            "data/hd/vfx/particles/objects/vfx_only/fire_small/vfx_fire_small.particles",
        ] {
            assert!(read(key), "{key} reads the camera");
        }
        for key in [
            "data/hd/vfx/particles/objects/vfx_only/arcane_rune_1/vfx_arcanerune_1.particles",
            "data/hd/vfx/particles/objects/waypoint_portals/arcane_sanctuary_portal/vfx_arcaneportal.particles",
            "data/hd/vfx/particles/objects/vfx_only/ripple_1/vfx_ripple_1.particles",
            "data/hd/vfx/particles/objects/vfx_only/hellfire_1/vfx_hellfire_1.particles",
        ] {
            match d2r_assets::gamefiles::read_under(&config.extracted, key) {
                Ok(bytes) => println!("VIEW {key}: reads view {}", program_reads_view(&EffectProgram::bind(&bytes).unwrap())),
                Err(e) => println!("VIEW {key}: not read ({e})"),
            }
        }
    }

    #[test]
    #[ignore = "reads the installed Act II sand particle program; CPU only"]
    fn cinematic_act2_sand_uses_the_original_ground_normal() {
        check_ground_normal(ACT2_SAND, "frontendact2/act2", 5);
    }

    #[test]
    #[ignore = "reads the installed Act I floor haze particle program; CPU only"]
    fn cinematic_act1_floor_haze_uses_the_original_ground_normal() {
        check_ground_normal(FLOOR_HAZE, "frontendact2/act1", 2);
    }

    fn check_ground_normal(key: &str, source: &str, layer: usize) {
        let _ = d2r_assets::gamefiles::init_from_env().unwrap();
        let config = NativeConfig::new(&repo());
        let mut placement = ParticleInstance {
            serial: 7,
            window: (0, 0),
            key: key.to_owned(),
            world: ident(),
            spawned: 0.,
            entity_id: 6,
            source: source.to_owned(),
            owner: None,
            world_bounds: [0.; 6],
        };
        let sim = config.instance_config(&placement);
        if key == FLOOR_HAZE {
            placement.source = "gameplay".to_owned();
            assert!(!config.instance_config(&placement).native_axes);
        }
        placement.key = "data/hd/vfx/particles/env/ui/fx_uifrontendact2_gusts_30x30.particles".to_owned();
        assert!(!config.instance_config(&placement).native_axes);

        let bytes = d2r_assets::gamefiles::read_under(&config.extracted, key).unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plan = pvm::capture::plan(&program).unwrap();
        let axis_slot = plan[layer]
            .inputs
            .iter()
            .find(|input| input.renderer == 0 && input.name.is_empty() && input.semantic == 5)
            .and_then(|input| input.slot)
            .unwrap() as usize;
        let mut nominal = EffectInstance::new(program.clone(), sim.clone()).unwrap();
        let mut reference = EffectInstance::new(program, InstanceConfig { native_axes: false, ..sim }).unwrap();
        let mut checked = 0;
        for _ in 0..600 {
            nominal.tick_frame(1. / 60.).unwrap();
            reference.tick_frame(1. / 60.).unwrap();
            let (nominal, reference) = (&nominal.pools[layer], &reference.pools[layer]);
            assert_eq!(nominal.particles.len(), reference.particles.len());
            for (index, (actual, old)) in nominal.particles.iter().zip(&reference.particles).enumerate() {
                assert_eq!(actual.is_dead(), old.is_dead());
                if actual.is_dead() {
                    continue;
                }
                let [actual, old] = [nominal, reference].map(|pool| {
                    pool.ext[index * pool.ext_count + axis_slot].l.map(f32::from_bits)
                });
                assert_eq!(actual[..3], [0., 1., 0.]);
                assert_eq!(old[..3], [0., 0., 1.]);
                checked += 1;
            }
        }
        assert!(checked > 0);
    }

    /// Native runtime + 862-builder port reproduce EVERY packaged byte (samples and per-frame
    /// sidecars) of the four recorded placed records for 600 frames, with the recording inputs:
    /// fog20/mist30/FogBase = probe867 reference seed (slot added), altar = probe_b root word 0,
    /// owner q, state 0, EffectID 1 (slot added).
    #[test]
    #[ignore = "reads the local 887 bundles and extracted containers; CPU only"]
    fn native_packaging_matches_recorded() {
        let keys = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let catalogue = Catalogue::load(&repo(), &keys).unwrap();
        let extracted = repo().join(".local/extracted");
        for (k, _) in BUNDLES {
            let effect = catalogue.effects[k].clone();
            let ne = NativeEffect::load(&extracted, effect.clone()).unwrap();
            let altar = k.contains("forest_altar");
            let cfg = InstanceConfig {
                seed: if altar { SeedPolicy::Native { root_word: 0 } } else { SeedPolicy::Reference },
                slot_rule: SlotRule::ReferenceAddsSlot,
                owner_q: altar.then_some([0.0, 0.3826834, 0.0, 0.9238795]),
                object_state: altar.then_some(0),
                ..Default::default()
            };
            let mut inst = EffectInstance::new(ne.program.clone(), cfg).unwrap();
            let n = effect.records[0].frames;
            assert!(n >= 600);
            for f in 0..n {
                inst.tick_frame(1.0 / 60.0).unwrap();
                let frames = ne.frames(&inst).unwrap();
                for (rec, fr) in effect.records.iter().zip(&frames) {
                    let old = rec.store.frame(f).unwrap();
                    assert_eq!(&old.sample[..], &fr.sample[..], "{k} part {} frame {f} sample", rec.part);
                    assert_eq!(old.side.len(), fr.side.len(), "{k} sidecar set");
                    for (name, b) in &fr.side {
                        assert_eq!(old.side.get(name), Some(b), "{k} part {} frame {f} {name}", rec.part);
                    }
                }
            }
        }
    }
    /// Streamer integration over the real region-5 placements: native simulations start/stop with
    /// window residency, seeded instances are reproducible per placement and distinct between
    /// placements, and the per-frame simulation cost is reported.
    #[test]
    #[ignore = "reads the local region-5 assembly, bundles and extracted containers; CPU only"]
    fn native_streamer_lifecycle() {
        let bytes = std::fs::read(repo().join(PARTICLE_ASSEMBLY)).unwrap();
        let windows: Vec<WindowKey> = ["224-32", "240-32", "272-16"].iter().map(|w| d2r_map::map_vfx::parse_window(w).unwrap()).collect();
        let index = d2r_map::map_vfx::WindowVfx::build(&bytes, assembly_anchor(&repo()).unwrap(), &windows).unwrap();
        let mut keys = index.effect_keys();
        let objects = object_effects(&repo(), &bytes, &windows).unwrap();
        for o in &objects {
            keys.insert(o.placement.effect_key());
        }
        let catalogue = Arc::new(Catalogue::load(&repo(), &keys).unwrap());
        let (view, projection) = (ident(), scale([1. / 4000., 1. / 4000., 1. / 4000.]));
        let mut runs = Vec::new();
        for _ in 0..2 {
            let mut s = ParticleStreamer::new(catalogue.clone(), index.windows.clone()).unwrap();
            s.add_objects(objects.clone()).unwrap();
            s.attach_native(NativeConfig::new(&repo())).unwrap();
            let resident: BTreeSet<WindowKey> = windows.iter().copied().collect();
            let mut samples = BTreeMap::new();
            let mut max_ms = 0f64;
            for f in 0..600 {
                let mut st = ParticleFrameStats::default();
                s.sync(&resident, f as f64 / 60., &mut st);
                let t = std::time::Instant::now();
                let draws = s.select(f as f64 / 60., &view, &projection, &mut st);
                max_ms = max_ms.max(t.elapsed().as_secs_f64() * 1e3);
                if f == 599 {
                    for d in &draws {
                        let inst = &s.instances[&d.instance];
                        samples.insert((inst.entity_id, inst.world[12].to_bits(), d.record), d.data.as_ref().map(|x| x.sample.to_vec()));
                    }
                }
            }
            let r = s.native_report();
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            assert_eq!(r.active, s.instances.len());
            println!("native lifecycle: {} instances, {} draws at f599, max select {max_ms:.3} ms, report {}", s.instances.len(), samples.len(), serde_json::to_string(&r).unwrap());
            // eviction stops every simulation
            let mut st = ParticleFrameStats::default();
            s.sync(&BTreeSet::new(), 10.0, &mut st);
            assert_eq!(s.native_report().active, 0);
            runs.push(samples);
        }
        assert_eq!(runs[0], runs[1], "same placements reproduce the same frames");
        let vals: Vec<_> = runs[0].values().filter_map(|v| v.clone()).collect();
        assert!(vals.len() >= 4);
        assert!(vals.windows(2).any(|w| w[0] != w[1]), "distinct placements draw distinct frames");
    }
    /// The parallel advance (`advance_all` on worker threads) draws the same bytes as the
    /// serial order, every frame, over the real region-5 placements (600 frames, all draws compared).
    #[test]
    #[ignore = "reads the local region-5 assembly, bundles and extracted containers; CPU only"]
    fn native_parallel_advance_equals_serial() {
        let bytes = std::fs::read(repo().join(PARTICLE_ASSEMBLY)).unwrap();
        let windows: Vec<WindowKey> = ["224-32", "240-32", "272-16"].iter().map(|w| d2r_map::map_vfx::parse_window(w).unwrap()).collect();
        let index = d2r_map::map_vfx::WindowVfx::build(&bytes, assembly_anchor(&repo()).unwrap(), &windows).unwrap();
        let mut keys = index.effect_keys();
        let objects = object_effects(&repo(), &bytes, &windows).unwrap();
        for o in &objects {
            keys.insert(o.placement.effect_key());
        }
        let catalogue = Arc::new(Catalogue::load(&repo(), &keys).unwrap());
        let (view, projection) = (ident(), scale([1. / 4000., 1. / 4000., 1. / 4000.]));
        let resident: BTreeSet<WindowKey> = windows.iter().copied().collect();
        let mut runs = Vec::new();
        for parallel in [false, true] {
            let mut s = ParticleStreamer::new(catalogue.clone(), index.windows.clone()).unwrap();
            s.add_objects(objects.clone()).unwrap();
            s.attach_native(NativeConfig::new(&repo())).unwrap();
            s.native.as_mut().unwrap().parallel = parallel;
            let mut frames = Vec::new();
            let t = std::time::Instant::now();
            for f in 0..600 {
                let mut st = ParticleFrameStats::default();
                s.sync(&resident, f as f64 / 60., &mut st);
                let draws = s.select(f as f64 / 60., &view, &projection, &mut st);
                frames.push(draws.iter().map(|d| (d.instance, d.record, d.frame, d.data.as_ref().map(|x| (x.sample.to_vec(), x.side.clone())))).collect::<Vec<_>>());
            }
            let r = s.native_report();
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            println!("perf parallel={parallel}: {} instances, 600 frames in {:.1} ms", s.instances.len(), t.elapsed().as_secs_f64() * 1e3);
            // The parallel path must actually run (at least ADVANCE_PARALLEL_FROM instances).
            assert!(s.instances.len() >= ADVANCE_PARALLEL_FROM, "{} instances", s.instances.len());
            runs.push(frames);
        }
        assert!(runs[0].iter().map(Vec::len).sum::<usize>() > 0);
        assert_eq!(runs[0], runs[1], "parallel advance draws the serial bytes");
    }

    #[test]
    fn offscreen_tick_cull_light_exemption_and_bounded_reentry() {
        let mk_sim = |effect: Arc<NativeEffect>, pos: [f32; 3]| -> NativeSim {
            let inst = EffectInstance::new(effect.program.clone(), InstanceConfig::default()).unwrap();
            let mut world = ident();
            world[12] = pos[0];
            world[13] = pos[1];
            world[14] = pos[2];
            let active_light_range = effect.static_light_range;
            NativeSim {
                effect,
                inst,
                current: None,
                world,
                world_inv: inverse(&world).ok(),
                source_scene_view: false,
                game_view: false,
                last_ribbon_camera: None,
                tick_ms: 0.0,
                trace_epoch: 0,
                trace_ns: 0,
                culled: false,
                frame_offset: 0,
                active_light_range,
            }
        };

        let ortho_vp: M4 = [
            1.0 / 50.0, 0.0, 0.0, 0.0,
            0.0, 1.0 / 50.0, 0.0, 0.0,
            0.0, 0.0, 1.0 / 100.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let frustum = super::super::Frustum::from_vp(&ortho_vp);

        let plain = NativeEffect::synthetic(0.0);
        let lit = NativeEffect::synthetic(LIGHT_EXEMPT_RADIUS);
        let mut set = NativeSet {
            cfg: NativeConfig::new(Path::new(".")),
            effects: BTreeMap::new(),
            sims: BTreeMap::new(),
            report: NativeReport::default(),
            eye: None,
            view: None,
            parallel: false,
            last_select_tick: None,
            advancing_streak: 0,
            same_tick_reuse: false,
            unported: BTreeSet::new(),
            started: Vec::new(),
        };
        set.sims.insert(1, mk_sim(plain.clone(), [0.0, 0.0, 50.0]));
        set.sims.insert(2, mk_sim(plain, [200.0, 0.0, 50.0]));
        set.sims.insert(3, mk_sim(lit.clone(), [95.0, 0.0, 50.0]));
        set.sims.insert(4, mk_sim(lit, [250.0, 0.0, 50.0]));

        assert!(!set.sim_light_exempt(1, set.sims[&1].world(), &frustum));
        assert!(!set.sim_light_exempt(2, set.sims[&2].world(), &frustum));
        assert!(set.sim_light_exempt(3, set.sims[&3].world(), &frustum));
        assert!(!set.sim_light_exempt(4, set.sims[&4].world(), &frustum));

        for f in 0..10 {
            set.advance_sorted(&[(1, f), (3, f)], true);
        }
        assert_eq!(set.sims[&1].inst.frame, 10);
        assert!(!set.sims[&1].is_culled());
        assert_eq!(set.sims[&2].inst.frame, 0);
        assert!(set.sims[&2].is_culled());
        assert_eq!(set.sims[&3].inst.frame, 10);
        assert!(!set.sims[&3].is_culled());
        assert_eq!(set.sims[&4].inst.frame, 0);
        assert!(set.sims[&4].is_culled());

        // Instance 2 re-enters view at frame 600 after 10 seconds culled: catch-up is bounded to REENTRY_CATCH_UP ticks.
        set.advance_sorted(&[(1, 600), (2, 600), (3, 600)], true);
        assert!(!set.sims[&2].is_culled());
        assert_eq!(set.sims[&2].inst.frame, REENTRY_CATCH_UP as u64);
        assert_eq!(set.sims[&2].frame_offset(), 601 - REENTRY_CATCH_UP);

        // Next frame advances by exactly 1 tick.
        set.advance_sorted(&[(1, 601), (2, 601), (3, 601)], true);
        assert_eq!(set.sims[&2].inst.frame, (REENTRY_CATCH_UP + 1) as u64);
    }

    #[test]
    fn tick_reuse_hysteresis_and_ribbon_camera_advance_check() {
        let mut set = NativeSet {
            cfg: NativeConfig::new(Path::new(".")),
            effects: BTreeMap::new(),
            sims: BTreeMap::new(),
            report: NativeReport::default(),
            eye: None,
            view: None,
            parallel: false,
            last_select_tick: None,
            advancing_streak: 0,
            same_tick_reuse: false,
            unported: BTreeSet::new(),
            started: Vec::new(),
        };

        // Enter reuse mode on a repeated 60 Hz tick, then stay in reuse across 15 advancing ticks (61-119 FPS).
        set.update_tick_reuse(0.0);
        assert!(!set.same_tick_reuse);
        set.update_tick_reuse(0.008);
        assert!(set.same_tick_reuse);
        for tick in 1..=15 {
            set.update_tick_reuse(tick as f64 / 60.0 + 0.001);
            assert!(set.same_tick_reuse, "must stay in reuse at advancing streak {tick}");
        }
        set.update_tick_reuse(16.0 / 60.0 + 0.001);
        assert!(!set.same_tick_reuse, "drops back to move mode after 16 advancing ticks");

        let mut ribbon_eff = NativeEffect::synthetic(0.0);
        Arc::get_mut(&mut ribbon_eff).unwrap().ribbons = vec![Some(0)];
        let inst = EffectInstance::new(ribbon_eff.program.clone(), InstanceConfig::default()).unwrap();
        let world = ident();
        let mut sim = NativeSim {
            effect: ribbon_eff,
            inst,
            current: None,
            world,
            world_inv: inverse(&world).ok(),
            source_scene_view: false,
            game_view: false,
            last_ribbon_camera: None,
            tick_ms: 0.0,
            trace_epoch: 0,
            trace_ns: 0,
            culled: false,
            frame_offset: 0,
            active_light_range: 0.0,
        };

        // After advance_to syncs camera and invalidates `current`, needs_advance is false (no redundant advance_to).
        sim.advance_to(0, 8, Some([10.0, 20.0, 30.0]), None).unwrap();
        assert!(!sim.needs_advance(0, Some([10.0, 20.0, 30.0]), None));

        // Simulate packaging at the synced camera, then moving the camera without calling advance_sorted first.
        sim.current = Some(Vec::new());
        sim.last_ribbon_camera = Some(sim.inst.view_camera());
        assert!(!sim.needs_advance(0, Some([10.0, 20.0, 30.0]), None));
        assert!(sim.needs_advance(0, Some([11.0, 20.0, 30.0]), None));
    }

    fn bare_set() -> NativeSet {
        NativeSet {
            cfg: NativeConfig::new(Path::new(".")),
            effects: BTreeMap::new(),
            sims: BTreeMap::new(),
            report: NativeReport::default(),
            eye: None,
            view: None,
            parallel: false,
            last_select_tick: None,
            advancing_streak: 0,
            same_tick_reuse: false,
            unported: BTreeSet::new(),
            started: Vec::new(),
        }
    }

    fn ticked_sim() -> NativeSim {
        let effect = NativeEffect::synthetic(0.0);
        let inst = EffectInstance::new(effect.program.clone(), InstanceConfig::default()).unwrap();
        let world = ident();
        let mut sim = NativeSim {
            effect,
            inst,
            current: None,
            world,
            world_inv: inverse(&world).ok(),
            source_scene_view: false,
            game_view: false,
            last_ribbon_camera: None,
            tick_ms: 0.0,
            trace_epoch: 0,
            trace_ns: 0,
            culled: false,
            frame_offset: 0,
            active_light_range: 0.0,
        };
        sim.advance_to(0, 8, None, None).unwrap();
        sim
    }

    fn frame_with(alive: bool, tag: u8) -> ParticleFrame {
        let mut sample = [tag; SAMPLE];
        sample[304..308].fill(u8::from(alive));
        ParticleFrame { sample, side: BTreeMap::from([("tag.d12", SharedBytes::from([tag; 3]))]) }
    }

    #[test]
    fn same_tick_reuse_hands_every_draw_the_same_shared_sidecars() {
        let (alive, dead) = (frame_with(true, 7), frame_with(false, 9));
        let mut set = bare_set();
        let mut sim = ticked_sim();
        sim.current = Some(vec![(0, alive.clone()), (1, dead), (2, alive.clone())]);
        set.sims.insert(1, sim);
        set.last_select_tick = Some(0);
        set.same_tick_reuse = true;
        let mut draws = Vec::new();
        for _ in 0..3 {
            let (mut stats, mut held) = (ParticleFrameStats::default(), 0u64);
            let _ = set.emit_visible_into(&[(1, 0)], &BTreeMap::new(), 0.001, &mut draws, &mut stats, &mut held);
            assert_eq!(stats.live_draws, 2, "the dead record is not drawn");
        }
        assert!(set.same_tick_reuse);
        assert_eq!(draws.len(), 6);
        for d in &draws {
            let shared = d.data.as_ref().unwrap();
            assert!(SharedBytes::ptr_eq(&shared.side["tag.d12"], &alive.side["tag.d12"]), "reuse must share sidecar bytes");
            assert_eq!(shared.sample, alive.sample);
            assert_eq!(shared.side, alive.side);
        }
        assert_eq!(draws.iter().map(|d| d.record).collect::<Vec<_>>(), [0, 2, 0, 2, 0, 2]);
        assert!(set.sims[&1].current.is_some(), "reuse keeps the frames for the next call");
    }

    #[test]
    fn a_new_tick_moves_the_frames_out_without_copying_them() {
        let alive = frame_with(true, 5);
        let mut set = bare_set();
        let mut sim = ticked_sim();
        sim.current = Some(vec![(4, alive.clone())]);
        set.sims.insert(1, sim);
        let (mut draws, mut stats, mut held) = (Vec::new(), ParticleFrameStats::default(), 0u64);
        let _ = set.emit_visible_into(&[(1, 0)], &BTreeMap::new(), 0.0, &mut draws, &mut stats, &mut held);
        assert!(!set.same_tick_reuse);
        assert!(set.sims[&1].current.is_none());
        assert_eq!(draws.len(), 1);
        assert!(SharedBytes::ptr_eq(&draws[0].data.as_ref().unwrap().side["tag.d12"], &alive.side["tag.d12"]));
    }

    #[test]
    fn parallel_advance_and_package_match_serial_with_uneven_instances() {
        let n = 40u64;
        let visible: Vec<(u64, usize)> = (1..=n).map(|s| (s, (s % 5) as usize)).collect();
        let run = |parallel: bool| {
            let mut set = bare_set();
            set.parallel = parallel;
            for serial in 1..=n {
                set.sims.insert(serial, ticked_sim());
            }
            for _ in 0..3 {
                set.advance_sorted(&visible, true);
            }
            set.package_visible_sorted(&visible);
            assert!(set.report.errors.is_empty(), "{:?}", set.report.errors);
            set.sims.iter().map(|(&serial, sim)| (serial, sim.inst.frame, sim.current.as_ref().map(Vec::len))).collect::<Vec<_>>()
        };
        let (serial, parallel) = (run(false), run(true));
        assert_eq!(serial.len(), n as usize);
        assert_eq!(serial.iter().map(|r| r.0).collect::<Vec<_>>(), (1..=n).collect::<Vec<_>>());
        assert_eq!(parallel.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), serial.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>());
        assert!(serial.iter().all(|r| r.2.is_none()), "the serial set does not pre-package");
        let workers = crate::workers::cores().saturating_sub(1).clamp(1, ADVANCE_WORKERS);
        if crate::workers::steal_on() && workers.min(crate::workers::capacity() + 1) >= 2 {
            assert!(parallel.iter().all(|r| r.2 == Some(0)), "every instance is packaged (no records) by the parallel path");
        } else {
            assert!(parallel.iter().all(|r| r.2.is_none() || r.2 == Some(0)));
        }
    }

    #[test]
    fn an_unported_program_is_left_out_and_other_faults_propagate() {
        let unported: Result<NativeEffect> = Err(Error::UnportedProgram("a.particles: unported functions [\"f\"] (UNRESOLVED)".into()));
        assert!(matches!(admit("a.particles", unported), Ok(None)));
        assert!(matches!(admit::<NativeEffect>("b.particles", Err(Error::Invalid("records".into()))), Err(Error::Invalid(_))));
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "gone");
        assert!(matches!(admit::<NativeEffect>("c.particles", Err(Error::Io(io))), Err(Error::Io(_))));
    }

    #[test]
    fn an_unported_key_is_a_silent_no_op_for_register_and_start() {
        let key = "data/hd/vfx/particles/test/unported.particles";
        let effect = Arc::new(ParticleEffect {
            key: key.into(),
            bundle: PathBuf::new(),
            duration: 1.,
            bounds: [0.; 6],
            records: Vec::new(),
            geometry: Vec::new(),
            textures: Vec::new(),
            atlas_tiles: Vec::new(),
            direct_pvm: None,
        });
        let cfg = NativeConfig::new(Path::new("/nonexistent"));
        let mut set = NativeSet::new(cfg, &Catalogue { effects: BTreeMap::new() }).unwrap();
        set.unported.insert(key.to_owned());
        let instance = ParticleInstance {
            serial: 1,
            window: (0, 0),
            key: key.into(),
            world: ident(),
            spawned: 0.,
            entity_id: 1,
            source: "fixture".into(),
            owner: None,
            world_bounds: [0.; 6],
        };
        for _ in 0..3 {
            set.ensure_registered(key, effect.clone());
            set.start(&instance);
        }
        assert!(set.effects.is_empty() && set.sims.is_empty());
        assert!(set.report.errors.is_empty(), "{:?}", set.report.errors);
    }
}
