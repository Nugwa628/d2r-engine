//! Original Act IV lava and object-attached brazier particles through packaging and native_particles.
use d2r_assets::prepared::{self, Inputs, Outputs, Preparer};
use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
use crate::map_particles::{Catalogue, ParticleEffect};
use crate::prepared::packaging;
use std::collections::BTreeMap;
use std::path::Path;

const LAVA: [(&str, &str); 2] = [
    ("data/hd/vfx/particles/env/act4/expansion/fx_act4expansion_lavaglow_30x30.particles", "1261lavaglow"),
    ("data/hd/vfx/particles/env/act4/expansion/fx_act4expansion_lavasplash.particles", "1261lavasplash"),
];
const BRAZIERS: [(&str, &str); 2] = [
    ("data/hd/vfx/particles/objects/braziers/hell_brazier_1/vfx_hellbrazier1_neutral.particles", "hellbrazier1"),
    ("data/hd/vfx/particles/objects/braziers/hell_brazier_2/vfx_hellbrazier2_neutral.particles", "hellbrazier2"),
];
/// Act IV: the Pandemonium Fortress object programs (level 103). Each object definition's
/// VfxDefinitionComponent names its program; all eight UnitRootComponents carry the rotation of the brazier family.
const FORTRESS: [(&str, &str); 8] = [
    ("data/hd/vfx/particles/objects/braziers/pandemonium_brazier_1/vfx_pandemoniumbrazier1_neutral.particles", "pandemoniumbrazier1"),
    ("data/hd/vfx/particles/objects/braziers/pandemonium_brazier_2/vfx_pandemoniumbrazier2_neutral.particles", "pandemoniumbrazier2"),
    ("data/hd/vfx/particles/objects/braziers/hell_brazier_3/vfx_hellbrazier3_neutral.particles", "hellbrazier3"),
    ("data/hd/vfx/particles/objects/braziers/tomb_wall_torch_left/vfx_tombwalltorchleft_neutral.particles", "tombwalltorchleft"),
    ("data/hd/vfx/particles/objects/vfx_only/hellfire_1/vfx_hellfire_1.particles", "hellfire1"),
    ("data/hd/vfx/particles/objects/vfx_only/hellfire_2/vfx_hellfire_2.particles", "hellfire2"),
    ("data/hd/vfx/particles/objects/vfx_only/hellfire_3/vfx_hellfire_3.particles", "hellfire3"),
    ("data/hd/vfx/particles/objects/vfx_only/fog/fx_fog.particles", "fog"),
];
const REPORT: &str = "lava-fx-report.json";
const SPLASH_RECORDING_FRAMES: usize = 1800;
const SPLASH_VARIANT_SEEDS: u32 = 8;
type PackReport = BTreeMap<String, Result<usize, String>>;

/// The prewarm worker starts before the map is assembled. Levels 107 and 108 are the original River of Flame and
/// Chaos Sanctuary placement plans; 103..=106 the Pandemonium Fortress and the levels of its connected
/// group (`103+104+105+106`): the first level of a joined plan decides. `None`: no Act IV families.
pub fn prewarm_for(plan: Option<&crate::world_host::generated::PlanArg>) -> Option<u32> {
    let Some(crate::world_host::generated::PlanArg::Seed { level, .. }) = plan else { return None };
    let first = *d2r_map::generation::seed_world::level_refs(level)?.first()?;
    level_with_fx(first.try_into().ok()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum LavaBucket {
    Fortress,
    Lava,
}

/// Classifies Act IV (103..=108) and Act V Hell portal (125..=127) levels into their catalogue bucket.
pub(crate) fn bucket_for(level: u32) -> Option<LavaBucket> {
    if (103..=106).contains(&level) {
        Some(LavaBucket::Fortress)
    } else if matches!(level, 107 | 108) || (super::lava::act5_lava_on() && (125..=127).contains(&level)) {
        Some(LavaBucket::Lava)
    } else {
        None
    }
}

/// The Act IV level (103..=108) or Act V Hell portal (125..=127, `LvlType 35: Act 5 - Lava`, Batch 27)
/// if it loads families of this module.
pub fn level_with_fx(level: u32) -> Option<u32> {
    bucket_for(level).map(|_| level)
}

#[derive(Clone, Copy)]
enum Family {
    Lava { expanded_splash: bool },
    Braziers,
    /// Level 103 objects ([`FORTRESS`]).
    Fortress,
}

struct RiverFx {
    lit: bool,
    family: Family,
}

impl RiverFx {
    fn programs(&self) -> &[(&'static str, &'static str)] {
        match self.family { Family::Lava { .. } => &LAVA, Family::Braziers => &BRAZIERS, Family::Fortress => &FORTRESS }
    }
    fn name(&self) -> &'static str {
        match self.family { Family::Lava { .. } => "lava", Family::Braziers => "brazier", Family::Fortress => "fortress object" }
    }
}

impl Preparer for RiverFx {
    fn kind(&self) -> String {
        let base = match self.family { Family::Lava { .. } => "lava-fx", Family::Braziers => "river-braziers", Family::Fortress => "fortress-objects" };
        if self.lit { format!("{base}-lit") } else { base.into() }
    }

    fn params(&self) -> Vec<u8> {
        crate::prepared::packaging::pack_rev_tag().into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn version(&self) -> u32 { if matches!(self.family, Family::Lava { expanded_splash: true }) { 2 } else { 1 } }

    fn label(&self) -> String { format!("Act IV {} particles", self.name()) }

    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let session = packaging::Session::new(input, match self.family { Family::Lava { .. } => "map-lava", Family::Braziers => "river-braziers", Family::Fortress => "fortress-objects" })?;
        let mut report = PackReport::new();
        for &(source, key) in self.programs() {
            let expanded_splash = matches!(self.family, Family::Lava { expanded_splash: true }) && key == "1261lavasplash";
            // The reference run starts its first splash at frame 570. Reserving
            // only the slots seen by frame 599 clipped later and overlapping
            // bursts when native_particles mapped live particles to the prepared records.
            let options = packaging::PackOptions {
                soft_all_records: true,
                painted_meshes: true,
                axial_quads: true,
                variant_seeds: if expanded_splash { SPLASH_VARIANT_SEEDS } else { 0 },
                ..Default::default()
            };
            let object = matches!(self.family, Family::Braziers | Family::Fortress);
            // Both installed UnitRootComponents specify this rotation. The live instances get
            // their individual attachments from the normal DS1 object placement path.
            let sim = InstanceConfig {
                seed: if object { SeedPolicy::Native { root_word: 0 } } else { SeedPolicy::Reference },
                slot_rule: SlotRule::ReferenceAddsSlot,
                owner_q: object.then_some([0., 0.3826834, 0., 0.9238795]),
                object_state: object.then_some(0),
                ..Default::default()
            };
            let spec = packaging::EffectSpec {
                key: key.into(), source: source.into(), frames: if expanded_splash { SPLASH_RECORDING_FRAMES } else { 600 },
                sim, soft_ps: true, atlas_screen_aligned: !object, lit: self.lit, withhold_capsule_quads: false,
            };
            report.insert(key.into(), packaging::pack_with(&session, &spec, &options, out).map_err(|e| e.0));
            if d2r_assets::stop::requested() {
                return Err(d2r_assets::Error(d2r_assets::stop::STOPPED.into()));
            }
        }
        session.write_textures(out)?;
        out.put(REPORT, serde_json::to_vec(&report).map_err(|e| d2r_assets::Error(e.to_string()))?)
    }
}

pub(crate) fn extend_catalogue_bucket(catalogue: &mut Catalogue, root: &Path, lit: bool, bucket: LavaBucket) {
    let expanded_splash = std::env::var("D2R_LAVA_BURST_SLOTS").as_deref() != Ok("0");
    let families: &[(&str, Family)] = match bucket {
        LavaBucket::Fortress => &[("D2R_FORTRESS_OBJECTS", Family::Fortress), ("D2R_RIVER_BRAZIERS", Family::Braziers)],
        LavaBucket::Lava => &[("D2R_LAVA_FX", Family::Lava { expanded_splash }), ("D2R_RIVER_BRAZIERS", Family::Braziers)],
    };
    for &(switch, family) in families {
        if std::env::var(switch).as_deref() != Ok("0") {
            let prep = RiverFx { lit, family };
            if let Err(error) = load_catalogue(catalogue, root, &prep) {
                println!("906 {} particles WITHHELD ({error})", prep.name());
            }
        }
    }
}

/// `level`: the Act IV level ([`level_with_fx`]); 107/108 load the lava and brazier families, 103..=106 the fortress
/// objects and the braziers.
pub fn extend_catalogue(catalogue: &mut Catalogue, root: &Path, lit: bool, level: u32) {
    let bucket = if level < 107 { LavaBucket::Fortress } else { LavaBucket::Lava };
    extend_catalogue_bucket(catalogue, root, lit, bucket);
}

/// Bind Act IV lava and river brazier particle programs directly in memory via `direct`
/// (zero `.d12`/`.pack`/`.png` writes). Off: `D2R_LAVA_DIRECT_PVM=0` (or `D2R_CAST_DIRECT_PVM=0`).
pub const DIRECT_PVM_ENV: &str = "D2R_LAVA_DIRECT_PVM";

pub fn direct_pvm_on() -> bool {
    packaging::direct::direct_pvm_on()
        && std::env::var(DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

fn load_catalogue_direct(catalogue: &mut Catalogue, root: &Path, prep: &RiverFx) -> Result<(), String> {
    use packaging::direct::{DirectSession, bind_direct_effect_in};

    let t0 = std::time::Instant::now();
    let legacy = root.join(".local/extracted");
    let session = DirectSession::shared(&legacy).map_err(|e| e.0)?;
    let family = prep.name();
    let ns = match prep.family {
        Family::Lava { .. } => "lava",
        Family::Braziers => "river-braziers",
        Family::Fortress => "fortress-objects",
    };
    let object = matches!(prep.family, Family::Braziers | Family::Fortress);
    let mut loaded = 0usize;
    let mut templates = 0usize;
    for &(source, key) in prep.programs() {
        let expanded_splash = matches!(prep.family, Family::Lava { expanded_splash: true }) && key == "1261lavasplash";
        let options = packaging::PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            variant_seeds: if expanded_splash { SPLASH_VARIANT_SEEDS } else { 0 },
            ..Default::default()
        };
        let sim = InstanceConfig {
            seed: if object { SeedPolicy::Native { root_word: 0 } } else { SeedPolicy::Reference },
            slot_rule: SlotRule::ReferenceAddsSlot,
            owner_q: object.then_some([0., 0.3826834, 0., 0.9238795]),
            object_state: object.then_some(0),
            ..Default::default()
        };
        let spec = packaging::EffectSpec {
            key: key.into(),
            source: source.into(),
            frames: if expanded_splash { SPLASH_RECORDING_FRAMES } else { 600 },
            sim,
            soft_ps: true,
            atlas_screen_aligned: !object,
            lit: prep.lit,
            withhold_capsule_quads: false,
        };
        match bind_direct_effect_in(&session, &spec, &options, None, ns) {
            Ok(effect) => {
                templates += effect.records.len();
                loaded += 1;
                println!("906 {family} particle {key} loaded direct ({} templates, 0 disk files)", effect.records.len());
                catalogue.effects.entry(source.into()).or_insert(effect);
            }
            Err(error) => println!("906 {family} particle {key} WITHHELD (direct: {})", error.0),
        }
    }
    println!(
        "906 {family} particles direct: {loaded}/{} bound ({templates} templates, 0 disk files) in {:.0} ms ({DIRECT_PVM_ENV}=0: prepared {})",
        prep.programs().len(),
        t0.elapsed().as_secs_f64() * 1000.0,
        prep.kind(),
    );
    Ok(())
}

fn load_catalogue(catalogue: &mut Catalogue, root: &Path, prep: &RiverFx) -> Result<(), String> {
    if direct_pvm_on() {
        return load_catalogue_direct(catalogue, root, prep);
    }
    let cache = prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("prepared cache disabled")?;
    let source = prepared::source_or(vec![root.join(".local/extracted")]);
    let entry = cache.ensure(prep, source.as_ref()).map_err(|e| e.0)?;
    let bytes = std::fs::read(entry.dir.join(REPORT)).map_err(|e| e.to_string())?;
    let report: PackReport = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let family = prep.name();
    for &(source, key) in prep.programs() {
        let Some(Ok(records)) = report.get(key) else {
            let reason = report.get(key).and_then(|r| r.as_ref().err()).map_or("no pack result", String::as_str);
            println!("906 {family} particle {key} WITHHELD ({reason})");
            continue;
        };
        let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
        match ParticleEffect::load(source, &bundle, &entry.dir) {
            Ok(effect) => {
                let refused = crate::world_host::camp::fx::refused_records(&effect, &bundle);
                if refused.is_empty() {
                    catalogue.effects.entry(source.into()).or_insert(effect);
                    println!("906 {family} particle {key} loaded ({records} records)");
                } else {
                    println!("906 {family} particle {key} WITHHELD (degenerate source axes in {})", refused.join(", "));
                }
            }
            Err(error) => println!("906 {family} particle {key} WITHHELD ({error})"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires installed game assets and the prepared cache"]
    fn both_brazier_programs_draw_across_the_recording() {
        let game = d2r_assets::gamefiles::require();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for lit in [true, false] {
            let mut catalogue = Catalogue { effects: BTreeMap::new() };
            load_catalogue(&mut catalogue, &root, &RiverFx { lit, family: Family::Braziers }).unwrap();
            for (source, _) in BRAZIERS {
                let effect = catalogue.effects.get(source).expect("original placed effect loaded");
                assert_eq!(effect.direct_pvm.is_some(), direct_pvm_on(), "{source} (lit={lit})");
                // Direct templates have no recording. Replay the neutral object with RiverFx's
                // capture inputs, including the rotation from both installed UnitRootComponents.
                let mut live = effect.direct_pvm.as_ref().map(|_| {
                    let native = crate::map_particles::native_particles::NativeEffect::load(game.mirror(), effect.clone()).unwrap();
                    let sim = InstanceConfig {
                        seed: SeedPolicy::Native { root_word: 0 },
                        slot_rule: SlotRule::ReferenceAddsSlot,
                        owner_q: Some([0., 0.3826834, 0., 0.9238795]),
                        object_state: Some(0),
                        ..Default::default()
                    };
                    let inst = d2r_particles::pvm::EffectInstance::new(native.program.clone(), sim).unwrap();
                    (native, inst)
                });
                for frame in [120, 300, 599] {
                    let active = if let Some((native, inst)) = &mut live {
                        // packaging frame zero is the sample after the first tick.
                        for tick in inst.frame as usize..=frame {
                            inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{source} (lit={lit}) tick {tick}: {e:?}"));
                        }
                        assert_eq!(inst.frame as usize, frame + 1);
                        let draws = native.frames_indexed(inst).unwrap_or_else(|e| panic!("{source} (lit={lit}) frame {frame}: {e:?}"));
                        for (index, draw) in &draws {
                            assert!(*index < effect.records.len(), "{source} invalid template {index} at frame {frame}");
                            assert_ne!(draw.sample[304..308], [0; 4], "{source} disabled draw at frame {frame}");
                        }
                        !draws.is_empty()
                    } else {
                        effect.records.iter().any(|r| r.enabled(frame))
                    };
                    assert!(active, "{source} (lit={lit}) has no active draw at frame {frame}");
                }
            }
        }
    }

    /// The eight Pandemonium Fortress object programs pack and draw across the recording (also fills the
    /// prepared cache before a GPU hold).
    #[test]
    #[ignore = "requires installed game assets and the prepared cache"]
    fn fortress_object_programs_draw() {
        d2r_assets::gamefiles::require();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for lit in [true, false] {
            let mut catalogue = Catalogue { effects: BTreeMap::new() };
            load_catalogue(&mut catalogue, &root, &RiverFx { lit, family: Family::Fortress }).unwrap();
            for (source, key) in FORTRESS {
                // fx_fog: the pack refuses its lit billboard (mode 5, Diablo_Uber.pkma); it stays WITHHELD.
                let Some(effect) = catalogue.effects.get(source) else {
                    assert_eq!(key, "fog", "{source} not loaded (lit {lit})");
                    println!("fortress lit {lit} {source}: WITHHELD");
                    continue;
                };
                let drawn = [120, 300, 599].iter().filter(|&&f| effect.records.iter().any(|r| r.enabled(f))).count();
                println!("fortress lit {lit} {source}: {} records, active at {drawn}/3 sampled frames", effect.records.len());
            }
        }
    }
}
