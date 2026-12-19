//! clientgrass diagnosis (root 2026-11-29): what the two Act I footprint programs bind and emit on the CPU, under
//! the cast path's instance settings (`CastFx::from_bound_unit`: native seed, native slot rule, native axes,
//! static owner at the foot, velocity 0, `effect.isRunning` until the clip end) and under single-input variants.
//! Output: `$FOOT_DUMP/<program>-<variant>.jsonl` (`captureFrame` lines of the first 15 ticks = 250 ms) and
//! `<program>-bindings.txt`; one summary line per variant on stdout.

use std::fmt::Write as _;
use std::sync::Arc;

use d2r_particles::pvm::{EffectProgram, InstanceConfig, SeedPolicy, SlotRule, capture};

const PROGRAMS: [&str; 2] = [
    "data/hd/vfx/particles/character/common/FX_HardPathDirt_Footprint.particles",
    "data/hd/vfx/particles/character/common/FX_Wet_Footprint.particles",
];

fn read_game(rel: &str) -> Vec<u8> {
    let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), rel).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Everything the program binds: layers, attribute defaults, externals per scope, functions, samplers, events.
fn bindings(p: &EffectProgram) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "unresolved functions {:?}\nreference stubs {:?}\nhost functions {:?}\nroutes {}", p.unresolved_functions, p.reference_stubs, p.probe_host_functions, p.routes.len());
    for (li, lp) in p.layers.iter().enumerate() {
        let _ = writeln!(o, "\n== layer {li} id {} source {}", lp.id, lp.source_uid);
        for (name, w) in &lp.attribute_defaults {
            let _ = writeln!(o, "  attribute {name} = f32 {:?} / u32 {:?}", w.map(f32::from_bits), w);
        }
        for (si, (scope, prog)) in ["init", "physics", "timeFixed", "timeVarying"].iter().zip(lp.scopes()).enumerate() {
            if !prog.has_code {
                continue;
            }
            let ext: Vec<String> = prog.externals.iter().map(|b| format!("{}:{}", b.name, b.native_type)).collect();
            let fns: Vec<&str> = prog.functions.iter().map(|f| f.symbol.as_str()).collect();
            let _ = writeln!(o, "  scope {si} {scope}: {} instructions\n    externals {ext:?}\n    functions {fns:?}", prog.instructions.len());
        }
        for s in &lp.samplers {
            let kind = match &s.kind {
                d2r_particles::pvm::bind::SamplerKind::EventStream(v) => format!("EventStream {v:?}"),
                k => format!("{k:?}").chars().take(160).collect(),
            };
            let _ = writeln!(o, "  sampler {}: {kind}", s.name);
        }
        let _ = writeln!(o, "  event externals {:?}\n  kicked events {:?}\n  root event {:?}", lp.event_externals, lp.kicked_events, lp.root_event);
        for (ri, r) in lp.renderers.iter().enumerate() {
            let inputs: Vec<&str> = r.inputs.iter().map(|i| i.name.as_str()).collect();
            let _ = writeln!(o, "  renderer {ri} class {} inputs {inputs:?}", r.class);
            match crate::map_particles::native_particles::renderer_properties(p, li, ri as u64) {
                Ok(props) => {
                    let _ = writeln!(o, "  renderer {ri} properties {props:?}");
                }
                Err(e) => {
                    let _ = writeln!(o, "  renderer {ri} properties error {e}");
                }
            }
        }
    }
    o
}

struct Variant {
    name: &'static str,
    velocity: [f32; 3],
    /// effect.isRunning while t < running_s.
    running_s: f32,
    no_scene_hit: bool,
}

const VARIANTS: [Variant; 5] = [
    Variant { name: "cast-path", velocity: [0.0; 3], running_s: 0.6, no_scene_hit: false },
    Variant { name: "vel-forward-run", velocity: [0.0, 0.0, 28.125], running_s: 0.6, no_scene_hit: false },
    Variant { name: "vel-back-run", velocity: [0.0, 0.0, -28.125], running_s: 0.6, no_scene_hit: false },
    Variant { name: "no-scene-hit", velocity: [0.0; 3], running_s: 0.6, no_scene_hit: true },
    Variant { name: "stop-at-spawn", velocity: [0.0; 3], running_s: 0.0, no_scene_hit: false },
];

#[test]
#[ignore = "needs the installed game files (D2R_GAME_FILES); writes FOOT_DUMP"]
fn footprint_programs_dump() {
    let _ = d2r_assets::gamefiles::init_from_env();
    let out = std::path::PathBuf::from(std::env::var("FOOT_DUMP").unwrap_or_else(|_| "footprint-dump".into()));
    std::fs::create_dir_all(&out).unwrap();
    for rel in PROGRAMS {
        let stem = rel.rsplit('/').next().unwrap().trim_end_matches(".particles").to_string();
        let program = Arc::new(EffectProgram::bind(&read_game(rel)).unwrap());
        std::fs::write(out.join(format!("{stem}-bindings.txt")), bindings(&program)).unwrap();
        let plans = capture::plan(&program).unwrap();
        for v in &VARIANTS {
            let mut cfg = InstanceConfig {
                seed: SeedPolicy::Native { root_word: d2r_particles::pvm::set::root_word_policy(rel, 1) },
                slot_rule: SlotRule::Native,
                effect_id: 2,
                native_axes: true,
                no_scene_hit: v.no_scene_hit,
                ..Default::default()
            };
            crate::map_particles::hitend::impact_host(rel, &mut cfg);
            let mut inst = crate::map_particles::cast::new_instance(program.clone(), cfg).unwrap();
            let q = crate::map_particles::diablo::heading_quat([0.0, 0.0, 1.0]);
            let mut lines = String::new();
            let mut summary = Vec::new();
            for k in 0..60u64 {
                let t = k as f32 / 60.0;
                inst.set_owner_velocity(v.velocity);
                inst.set_owner_pose([0.0; 3], q);
                if t >= v.running_s && !inst.is_stopped() {
                    inst.stop_effect();
                }
                inst.tick_frame(1.0 / 60.0).unwrap();
                if k < 15 {
                    lines.push_str(&inst.frame_json(&plans, k + 1, 24));
                    lines.push('\n');
                }
                if [0, 1, 2, 4, 9, 14, 29, 59].contains(&k) {
                    summary.push(format!("t{}:{:?}", k + 1, (0..inst.layer_count()).map(|l| inst.alive(l)).collect::<Vec<_>>()));
                }
            }
            std::fs::write(out.join(format!("{stem}-{}.jsonl", v.name)), lines).unwrap();
            println!("FOOTDUMP {stem} {}: alive per layer {}", v.name, summary.join(" "));
        }
    }
}

/// Builds the cast catalogue on the CPU (the prepared cast pack entry, footprint programs included), so the GPU hold
/// starts warm, and checks that both Act I footprint programs bind.
#[test]
#[ignore = "needs D2R_ROOT and the installed game files; writes the prepared cache"]
fn footprint_cast_pack_warm() {
    let _ = d2r_assets::gamefiles::init_from_env();
    let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("set D2R_ROOT to the viewer asset root"));
    let t0 = std::time::Instant::now();
    let mut catalogue = crate::map_particles::Catalogue { effects: Default::default() };
    crate::map_particles::cast::extend_catalogue(&mut catalogue, &root);
    println!("FOOTWARM catalogue {} effects in {:.1} s; lit {}", catalogue.effects.len(), t0.elapsed().as_secs_f32(), super::lit_on());
    assert!(super::footprint_plan_ready(), "footprint programs bound");
    for k in catalogue.effects.keys().filter(|k| k.contains("ootprint")) {
        println!("FOOTWARM {k}");
    }
}

/// Direct PVM records are templates with empty stores. Both direct and packed casts produce
/// indexed live frames through step_at / draw, including the per-particle screen-aligned angle.
#[test]
#[ignore = "needs D2R_ROOT and the installed game files (D2R_GAME_FILES)"]
fn footprint_records_lit_check() {
    use crate::map_particles::{Catalogue, cast, castapi, record_normal_bend};

    d2r_assets::gamefiles::require();
    let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("set D2R_ROOT to the viewer asset root"));
    let mut catalogue = Catalogue { effects: Default::default() };
    cast::extend_catalogue(&mut catalogue, &root);
    let key = PROGRAMS[0];
    let fx = catalogue.effects.get(key).expect("HardPathDirt footprint in the cast catalogue");
    let f32_at = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    println!("FOOTLIT effect {key}: {} records, duration {:.3} s", fx.records.len(), fx.duration);
    for (ri, rec) in fx.records.iter().enumerate() {
        // HardPathDirt layer 2, renderer 0: FastLit atlas, NormalWrap, NormalBend and SoftParticles.
        let lit = rec.files.get("source-lit.d12").expect("HardPathDirt lighting");
        let soft = rec.files.get("source-soft11.d12").expect("HardPathDirt softness");
        assert_eq!(&lit[..8], b"D2LIT001");
        assert_eq!((f32_at(lit, 8), u32_at(lit, 12)), (1.0, 3), "NormalWrap");
        assert_eq!((u32_at(lit, 16), f32_at(lit, 20)), (1, 0.3), "NormalBend");
        assert_eq!(&soft[..8], b"D2SOFT11");
        assert_eq!(f32_at(soft, 8), 0.5, "soft distance");
        assert!(rec.files.contains_key("atlas.d12"));
        println!("FOOTLIT record {ri} part {} additive {} stored frames {} files {:?}", rec.part, rec.additive, rec.store.frames(), rec.files.keys());
        println!("FOOTLIT record {ri} wrap {} NormalBend {} factor {} soft distance {}", f32_at(lit, 8), u32_at(lit, 16), f32_at(lit, 20), f32_at(soft, 8));
    }

    // Same stationary foot and native seed as the cast-path dump, independent of other tests' cast serials.
    let unit = castapi::EffectUnit {
        missile: None,
        program: key.into(),
        anchor: [0.0; 3],
        delay_s: 0.0,
        life_s: VARIANTS[0].running_s,
        offset: [0.0; 3],
        track: None,
        missile_frames: None,
        motion: Arc::new(castapi::Fixed { dir: [0.0, 0.0, 1.0] }),
        running_for_life: true,
        hide_at_end: false,
        light: false,
        label: "HardPathDirt footprint".into(),
        host_ints: Vec::new(),
        seed: Some(d2r_particles::pvm::set::root_word_policy(key, 1)),
        policies: Vec::new(),
        model_missile: false,
    };
    let view = crate::map_terrain::OriginalCamera::gameplay(unit.anchor).unwrap().view;
    let mut cast = cast::CastFx::equipment_fx(&root, &catalogue, unit).unwrap();
    for fi in 0..=36 {
        cast.step_at(&view, fi as f64 / 60.0).unwrap();
        if !matches!(fi, 0 | 6 | 12 | 24 | 36) {
            continue;
        }
        let mut checked = 0;
        for (instance, records) in cast.draw(&catalogue).expect("footprint draw") {
            for (ri, mut fr) in records {
                let rec = &fx.records[ri];
                let sc = [16, 20, 24].map(|at| f32_at(&fr.sample, at));
                let angle = f32_at(fr.side.get("screen-aligned.d12").expect("live screen-aligned angle"), 0);
                assert!(angle.is_finite() && sc.iter().all(|v| v.is_finite() && *v > 0.0));
                assert!(fr.side.contains_key("atlas.d12"));
                let corners = record_normal_bend(rec, &fr, &instance.world, &view).unwrap().expect("lit mode-0 corners");
                let mut tilt = Vec::new();
                for (corner, (u, v)) in corners.iter().zip(d2r_particles::normal_bend::CORNERS) {
                    assert!(corner.normal.iter().all(|n| n.is_finite()));
                    let [x, y, z] = corner.normal;
                    assert!(x * u > 0.0 && y * v > 0.0 && z > 0.0, "frame {fi} expected outward bend, got {corner:?}");
                    let degrees = x.hypot(y).atan2(z).to_degrees();
                    assert!(degrees.is_finite() && degrees > 0.0 && degrees < 90.0);
                    tilt.push(degrees);
                }
                println!("FOOTLIT record {ri} frame {fi}: size {sc:?} screen-aligned angle {angle} corner normal tilt deg {tilt:?}");
                checked += 1;

                // Without the live basis the same lit record must not take the mode-0 bend path.
                fr.side.remove("screen-aligned.d12");
                assert!(record_normal_bend(rec, &fr, &instance.world, &view).unwrap().is_none());
            }
        }
        println!("FOOTLIT frame {fi}: {checked} live draws");
        // The first tick only kicks the event. Two dust particles share one template on direct PVM.
        if fi == 0 {
            assert_eq!(checked, 0, "before child emission");
        } else if fi < 36 {
            assert_eq!(checked, 2, "lit screen-aligned HardPathDirt draws at frame {fi}");
        }
    }
}
