//! light1124: the particle Light layers of live programs become moving map point lights.
//!
//! The approved showcase renderers (Fire Bolt 49, Frozen Orb 51, showcase100) read every live
//! particle of each point-light renderer per frame: the semantic-0 position, `Light.Color`,
//! `Light.Power`, `LightAttenuation.Range` streams and the renderer's
//! `LightAttenuation.AttenuationSteepness` property. Each became one 48-byte particle light record.
//! Here the same values come from the live PVM instance (pool ext slots or plan constants).
//! [`crate::map_lights::particle_light_record`] writes the record. Nothing is set by the host.
//!
//! `Light.IncludeInLightGrid` (0 in every Sorceress cast and camp fire program): STATIC, no reader in the original
//! . The material's `Decal` flag routes GeometryLight records to the decal pool.
//!
//! Admission ([`admit`]): the original particle light pool holds 1024 records. Per-class
//! admission tables decide an overflow byte, whose shading consequence is UNRESOLVED, and the
//! table entry in use is UNRESOLVED. The map grid holds the points the bound t8 fits
//! (AUTHORED host limit); particles above it are WITHHELD and counted.
//!
//! Users: camp fire lights (native sims) and cast skill casts (`CastFx`).
use crate::map_lights::{GRID_BYTES, LightOwner, MapLightSources, POINT_RECORD, T8_BYTES, WorldPointLight, particle_light_record, points_capacity};
use crate::map_particles::native_particles::{NativeEffect, renderer_properties};
use d2r_particles::pvm::{EffectInstance, EffectProgram, capture::LayerPlan};

/// Row-vector 4x4 (row 3 = translation), as the particle instances' `world`.
pub type M4 = [f32; 16];

/// One `GeometryLight` renderer: layer, renderer index, plan input indices of the position
/// (semantic 0), Light.Color, Light.Power, LightAttenuation.Range, and its steepness property.
#[derive(Clone, Debug, PartialEq)]
pub struct LightRenderer {
    pub layer: usize,
    pub renderer: usize,
    pub inputs: [usize; 4],
    pub steepness: f32,
}

/// The `GeometryLight` renderers of a bound program (empty when it has none). Errors name the
/// layer/renderer whose light inputs or steepness are missing.
pub fn light_renderers(program: &EffectProgram, plans: &[LayerPlan]) -> Result<Vec<LightRenderer>, String> {
    let mut out = Vec::new();
    for (li, lp) in program.layers.iter().enumerate() {
        for ri in 0..lp.renderers.len() {
            let props = renderer_properties(program, li, ri as u64).map_err(|x| x.to_string())?;
            // The original material cache reads the low byte of Decal. A decal can use
            // GeometryLight and Light.* streams but writes a separate 112-byte record.
            if props.get("GeometryLight").copied().unwrap_or(0) == 0 || props.get("Decal").copied().unwrap_or(0) & 0xff != 0 {
                continue;
            }
            let plan = &plans.get(li).ok_or_else(|| format!("layer {li}: no input plan"))?.inputs;
            let find = |f: &dyn Fn(&d2r_particles::pvm::capture::InputPlan) -> bool| plan.iter().position(|i| i.renderer == ri && f(i));
            let idx = [
                find(&|i| i.semantic == 0 && i.name.is_empty()),
                find(&|i| i.name == "Light.Color"),
                find(&|i| i.name == "Light.Power"),
                find(&|i| i.name == "LightAttenuation.Range"),
            ];
            let steep = props.get("LightAttenuation.AttenuationSteepness").map(|b| f32::from_bits(*b));
            match (idx, steep) {
                ([Some(a), Some(b), Some(c), Some(d)], Some(st)) => out.push(LightRenderer { layer: li, renderer: ri, inputs: [a, b, c, d], steepness: st }),
                _ => return Err(format!("layer {li} renderer {ri}: light inputs or steepness missing")),
            }
        }
    }
    Ok(out)
}

/// One live particle light of this frame (world position, original stream values).
#[derive(Clone, Debug, PartialEq)]
pub struct LightSample {
    pub layer: usize,
    pub renderer: usize,
    pub particle: usize,
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub power: f32,
    pub range: f32,
    pub steepness: f32,
}
impl LightSample {
    pub fn record(&self) -> Option<[u8; POINT_RECORD]> {
        particle_light_record(self.position, self.color, self.power, self.range, self.steepness)
    }
}

/// The live particle lights of `inst` (pool order per renderer). `world` maps the semantic-0
/// position to world space (row-vector), the same matrix the instance's draw records use.
pub fn light_samples(inst: &EffectInstance, plans: &[LayerPlan], renderers: &[LightRenderer], world: &M4) -> Vec<LightSample> {
    let mut out = Vec::new();
    for r in renderers {
        let (Some(pool), Some(plan)) = (inst.pools.get(r.layer), plans.get(r.layer)) else { continue };
        let ec = pool.ext_count;
        for (pi, p) in pool.particles.iter().enumerate() {
            if p.is_dead() {
                continue;
            }
            let ext = &pool.ext[pi * ec..(pi + 1) * ec];
            let read = |k: usize| -> [f32; 4] {
                let inp = &plan.inputs[r.inputs[k]];
                let w = match (inp.slot.filter(|x| (*x as usize) < ec), inp.constant) {
                    (Some(x), _) => ext[x as usize].l,
                    (None, Some(c)) => c,
                    _ => [0; 4],
                };
                w.map(f32::from_bits)
            };
            let (lp, col) = (read(0), read(1));
            let w = world;
            let position = [0, 1, 2].map(|j| lp[0] * w[j] + lp[1] * w[4 + j] + lp[2] * w[8 + j] + w[12 + j]);
            out.push(LightSample { layer: r.layer, renderer: r.renderer, particle: pi, position, color: [col[0], col[1], col[2]], power: read(2)[0], range: read(3)[0], steepness: r.steepness });
        }
    }
    out
}

/// Point capacity of the map grid for particle lights: the bound t8 (`T8_BYTES`) next to the unit
/// record, at most the grid's index words (AUTHORED host limit; the original admission tables'
/// entry in use is UNRESOLVED).
pub fn grid_point_cap() -> usize {
    points_capacity(T8_BYTES).min(GRID_BYTES / 4 - 1)
}

/// Admits the samples as `LightOwner::Particle` points labelled `"{label} layer L particle P"`
/// while the grid holds them. Returns (admitted, over the cap, rejected by the record writer).
pub fn admit(sources: &mut MapLightSources, label: &str, samples: &[LightSample]) -> (usize, usize, usize) {
    let cap = grid_point_cap();
    let mut n = (0, 0, 0);
    for s in samples {
        let Some(record) = s.record() else {
            n.2 += 1;
            continue;
        };
        if sources.points.len() >= cap {
            n.1 += 1;
            continue;
        }
        if sources.admit_point(WorldPointLight { owner: LightOwner::Particle, label: format!("{label} layer {} particle {}", s.layer, s.particle), record }, T8_BYTES) {
            n.0 += 1;
        } else {
            n.1 += 1;
        }
    }
    n
}

/// Skill-cast particle lights: on by default (user rule 2026-11-19: running features ship on);
/// `D2R_CAST_LIGHT=0` turns them off.
pub fn cast_lights_enabled() -> bool {
    std::env::var("D2R_CAST_LIGHT").map_or(true, |v| v != "0")
}

/// Cast entry cache-key token for `PackOptions::light_receiver`.
pub fn pack_params() -> &'static str {
    " light-receiver1"
}

/// GeometryLight renderers per program key, resolved once per process (an error is printed once
/// and the program stays unlit: WITHHELD).
static RENDERERS: std::sync::Mutex<std::collections::BTreeMap<String, Option<std::sync::Arc<Vec<LightRenderer>>>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Light renderers of `effect` under `key`, from the per-process cache.
pub fn cached_renderers(key: &str, effect: &NativeEffect) -> Option<std::sync::Arc<Vec<LightRenderer>>> {
    let mut g = RENDERERS.lock().ok()?;
    if let Some(v) = g.get(key) {
        return v.clone();
    }
    let name = key.rsplit('/').next().unwrap_or(key);
    let v = match light_renderers(&effect.program, &effect.plans) {
        Ok(v) => {
            println!("906 light1124 {name}: {} point-light renderer(s) {:?} (material Decal flag checked; gather span and admission entry UNRESOLVED)", v.len(), v.iter().map(|r| (r.layer, r.renderer, r.steepness)).collect::<Vec<_>>());
            Some(std::sync::Arc::new(v))
        }
        Err(e) => {
            println!("906 light1124 {name} lights WITHHELD ({e})");
            None
        }
    };
    g.insert(key.to_string(), v.clone());
    v
}

/// Whether a cast's `GeometryLight` renderer still has a live emitting particle.
pub(crate) fn live(key: &str, effect: &NativeEffect, inst: &EffectInstance) -> bool {
    if !cast_lights_enabled() {
        return false;
    }
    let Some(renderers) = cached_renderers(key, effect) else {
        return false;
    };
    if renderers.is_empty() {
        return false;
    }
    const ID: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
    light_samples(inst, &effect.plans, &renderers, &ID).iter().any(|s| s.record().is_some())
}

/// Per frame: the live particle lights of the shown skill casts become map point lights labelled
/// `cast ...` (replaced every frame). `casts` yields (program key, bound effect, live
/// instance, draw world) of every cast missile still shown (cast `light_input`; a hidden
/// or finished missile yields nothing, so its light goes with it). Returns (admitted, WITHHELD
/// over the host cap, rejected by the record writer).
pub fn cast_lights<'a>(casts: impl Iterator<Item = (&'a str, &'a NativeEffect, &'a EffectInstance, M4)>, sources: &mut MapLightSources, frame: u64) -> (usize, usize, usize) {
    sources.points.retain(|l| !l.label.starts_with("cast "));
    let mut n = (0, 0, 0);
    let mut programs = 0;
    for (i, (key, effect, inst, world)) in casts.enumerate() {
        let Some(renderers) = cached_renderers(key, effect) else { continue };
        if renderers.is_empty() {
            continue;
        }
        programs += 1;
        let samples = light_samples(inst, &effect.plans, &renderers, &world);
        let name = key.rsplit('/').next().unwrap_or(key);
        let k = admit(sources, &format!("cast {name} #{i}"), &samples);
        (n.0, n.1, n.2) = (n.0 + k.0, n.1 + k.1, n.2 + k.2);
    }
    if programs > 0 && (frame % 60 == 0 || n.1 > 0 && frame % 10 == 0) {
        println!("906 light1124 cast lights frame {frame}: {programs} lit missile(s), {} particle lights admitted, {} over the host cap {} WITHHELD (AUTHORED cap; the original admission entry is UNRESOLVED), {} rejected (zero power/range)", n.0, n.1, grid_point_cap(), n.2);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule, set::root_word_policy};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    const FIRE_BOLT: &str = "data/hd/vfx/particles/missiles/firebolt/vfx_firebolt_trail.particles";

    #[test]
    #[ignore = "reads the installed Rogue Encampment bonfire program"]
    fn bonfire_decal_stays_out_of_the_point_grid() {
        const BONFIRE: &str = "data/hd/vfx/particles/objects/env_wood/rogue_bonfire/rogue_bonfire.particles";
        d2r_assets::gamefiles::init_from_env().unwrap();
        let bytes = d2r_assets::gamefiles::read_under(&repo().join(".local/extracted"), BONFIRE).unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
        let renderers = light_renderers(&program, &plans).unwrap();
        assert_eq!(renderers.iter().map(|r| (r.layer, r.renderer)).collect::<Vec<_>>(), [(7, 0), (12, 0)]);

        let cfg = InstanceConfig { object_state: Some(0), seed: SeedPolicy::Native { root_word: 0 }, slot_rule: SlotRule::Native, ..Default::default() };
        let mut inst = EffectInstance::new(program, cfg).unwrap();
        let world = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        for (state, expected_layer) in [(0, 12), (1, 7), (0, 12)] {
            inst.cfg.object_state = Some(state);
            for _ in 0..240 {
                inst.tick_frame(1. / 60.).unwrap();
            }
            let samples = light_samples(&inst, &plans, &renderers, &world);
            let active: Vec<_> = samples.iter().filter(|s| s.record().is_some()).map(|s| s.layer).collect();
            assert_eq!(active, [expected_layer], "settled ObjectState {state}");
        }
    }

    #[test]
    fn record_layout_of_the_fire_bolt_values() {
        let s = LightSample { layer: 0, renderer: 0, particle: 0, position: [1., 2., 3.], color: [1., 0.545_724_7, 0.052_860_65], power: 5000., range: 20., steepness: 0.2 };
        let r = s.record().unwrap();
        let w = |i: usize| u32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().unwrap());
        let scaled = 5000f32 * f32::from_bits(0x3DA2_F983);
        assert_eq!([w(0), w(1), w(2), w(3)], [1f32.to_bits(), 2f32.to_bits(), 3f32.to_bits(), scaled.to_bits()]);
        assert_eq!([w(4), w(5), w(6)], [scaled.to_bits(), (0.545_724_7f32 * scaled).to_bits(), (0.052_860_65f32 * scaled).to_bits()]);
        assert_eq!([w(7), w(8), w(9), w(10), w(11)], [20f32.to_bits(), (0.2f32 * 8.).to_bits(), u32::MAX, u32::MAX, 0]);
        assert!(LightSample { power: 0., ..s.clone() }.record().is_none());
        assert!(LightSample { range: 0., ..s }.record().is_none());
    }

    /// Fire Bolt (skill 36) missile program, live in the PVM as cast runs it: its Light layer
    /// gives the showcase49 projectile light (1, .5457, .0529), power 5000, range 20, steepness .2.
    #[test]
    #[ignore = "reads the installed Fire Bolt program (D2R_ROOT/.local/extracted)"]
    fn fire_bolt_projectile_light_from_the_live_program() {
        let bytes = d2r_assets::gamefiles::read_under(&repo().join(".local/extracted"), FIRE_BOLT).unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
        let renderers = light_renderers(&program, &plans).unwrap();
        eprintln!("{renderers:?}");
        assert!(!renderers.is_empty(), "Fire Bolt has a GeometryLight renderer");
        assert!(renderers.iter().all(|r| (r.steepness - 0.2).abs() < 1e-6), "{renderers:?}");
        // cast instance configuration (native seed policy, Range 50 frames at 25 Hz).
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: root_word_policy(FIRE_BOLT, 0) }, slot_rule: SlotRule::Native, effect_id: 1, missile_frames: Some((50.0, 25.0)), ..Default::default() };
        let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
        let anchor = [100f32, 0., 50.];
        let world: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., anchor[0], anchor[1], anchor[2], 1.];
        let mut seen = 0;
        for k in 0..60 {
            let x = k as f32 / 60. * 46.875;
            inst.set_owner_velocity([46.875, 0., 0.]);
            inst.set_owner_pose([x, 4., 0.], [0., 0., 0., 1.]);
            inst.tick_frame(1. / 60.).unwrap();
            let s = light_samples(&inst, &plans, &renderers, &world);
            if k % 10 == 9 {
                eprintln!("tick {k}: {s:?}");
            }
            for l in &s {
                // showcase49 printed values (8 significant digits): compare within 1e-7.
                let want = [1., 0.545_724_69, 0.052_860_65];
                assert!((0..3).all(|c| (l.color[c] - want[c]).abs() < 1e-7), "{l:?}");
                assert_eq!((l.power, l.range), (5000., 20.), "{l:?}");
            }
            seen = seen.max(s.len());
        }
        assert_eq!(seen, 1, "one live projectile light");
    }

    /// The Thunder Storm strike's GeometryLight as the live unit runs it (cast
    /// missile config, Fall owner motion from `STRIKE_HEIGHT` at `STRIKE_STEP` per 25 Hz frame, anchor =
    /// target + height). Prints per 60 Hz tick the live lights: height above the target, power, range, steepness, and
    /// the original flat-ground irradiance factor under the light (power/(4 pi) * max(1-(h/range)^(8 s),0)^2 /
    /// (1 + 0.09290304 h^2)). Original capture to compare (thunder134 light-source-audit):
    /// range 60, steepness 0.5, RGB (.3738, .5331, 1), heights 20.607 / 11.607, power 51840..120000, at most 3 lights.
    #[test]
    #[ignore = "reads the installed strike program (D2R_ROOT/.local/extracted)"]
    fn strike_light_samples_along_the_fall() {
        use crate::map_particles::castapi::casteronly::{STRIKE_HEIGHT, STRIKE_STEP};
        use crate::map_particles::diablo::CLASSIC_HZ;
        const STRIKE: &str = "data/hd/vfx/particles/missiles/lightningbolt_big/lightning_Bolt_Big.particles";
        let bytes = d2r_assets::gamefiles::read_under(&repo().join(".local/extracted"), STRIKE).unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
        let renderers = light_renderers(&program, &plans).unwrap();
        eprintln!("STRIKE renderers {renderers:?}");
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: root_word_policy(STRIKE, 0) }, slot_rule: SlotRule::Native, effect_id: 1, missile_frames: Some((9.0, CLASSIC_HZ)), native_axes: true, ..Default::default() };
        let mut inst = crate::map_particles::cast::new_instance(program.clone(), cfg).unwrap();
        let target = [100f32, 0., 50.];
        let anchor = [target[0], target[1] + STRIKE_HEIGHT, target[2]];
        let world: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., anchor[0], anchor[1], anchor[2], 1.];
        let (speed, range_s) = (STRIKE_STEP * CLASSIC_HZ, 9.0 / CLASSIC_HZ);
        let (mut peak, mut most) = (0f32, 0usize);
        for k in 0..60 {
            let t = k as f32 / 60.;
            let fall = (speed * t).min(STRIKE_HEIGHT);
            let moving = t < range_s && fall < STRIKE_HEIGHT;
            inst.set_owner_velocity(if moving { [0., -speed, 0.] } else { [0.; 3] });
            inst.set_owner_pose([0., -fall, 0.], [0., 0., 0., 1.]);
            inst.tick_frame(1. / 60.).unwrap();
            let s = light_samples(&inst, &plans, &renderers, &world);
            most = most.max(s.len());
            let row: Vec<String> = s
                .iter()
                .map(|l| {
                    let h = l.position[1] - target[1];
                    let e = l.power * 0.079_577_47 * (1. - (h / l.range).powf(8. * l.steepness)).max(0.).powi(2) / (1. + 0.092_903_04 * h * h);
                    peak = peak.max(e);
                    format!("h {h:.3} dxz ({:.2},{:.2}) power {:.1} range {} steep {} rgb {:?} ground-under {e:.1}", l.position[0] - target[0], l.position[2] - target[2], l.power, l.range, l.steepness, l.color)
                })
                .collect();
            eprintln!("STRIKE tick {k} t {t:.3} fall {fall:.3} lights {}: {}", s.len(), row.join(" | "));
        }
        // The player unit light under itself for scale: 159.15494 / (1 + 0.09290304 * 64) (range 34.657997, exp 5.5).
        let player = 159.154_94 * (1. - (8f32 / 34.657_997).powf(5.5)).powi(2) / (1. + 0.092_903_04 * 64.);
        eprintln!("STRIKE most lights at once {most}; peak ground-under factor {peak:.1} = {:.1} x the player light's {player:.2}", peak / player);
        assert!(most >= 1, "the strike program emits its light while falling");
    }
}
