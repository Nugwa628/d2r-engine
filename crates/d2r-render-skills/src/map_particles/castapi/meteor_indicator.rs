//! Meteor target indicator (lane meteor_indicator, user request 2026-11-22 00:33: "we are missing the ground indicator effect
//! where the meteor falls"): the program of meteorcenter, the missile `SKILLS_SrvDo028` creates at the target.
//!
//! Sources (wiki/Skills/Sorceress/056-Meteor, wiki/Technical/Meteor impact and ground indicator):
//! - skills.txt Meteor (56) srvdofunc / cltdofunc 28, srvmissilea / cltmissilea `meteorcenter` (SOURCE); D2MOO
//!   SkillSor.cpp:921 `SKILLS_SrvDo028` creates it at the target position at the release (SOURCE, classic).
//! - missiles.json meteorcenter -> `meteor_target_indicator` (SOURCE); its `entity_vfx1` has the empty (default)
//!   source-skill filter and selects `vfx_meteor_target_indicator.particles`; the `VampireMeteor` branch does not
//!   pass for Meteor (source-filter predicate, firewall `source_program`). `hardKillOnDestroy` false.
//! - Life: meteorcenter Range 60 game frames (2.4 s at 25 Hz) from the release; the instance runs the missile
//!   clock (`__a_MissileFrames` / `__a_MissileCurrentFrame` = Range at 25 Hz), so the program's own phases (the
//!   start, the ring, the end) follow the original attributes; no phase, scale or time is authored here.
//! - The falling meteor (meteor) is created with meteorcenter at elapsed 0 and reaches the target at game
//!   frame CltParam1 = 59; the impact children start at frame 60, the end of meteorcenter's Range (meteor).
//!   The indicator therefore plays from the release until the meteor lands.
//! - Placement: the target cell centre on the target floor height, as the impact children (meteor).
//! - Owner rotation: the unit root's `rotationOverride` (meteor_target_indicator.json UnitRootComponent, a 45
//!   degree yaw); HYPOTHESIS that it is the owner rotation of a missile unit (camp applies the same rule to
//!   camp objects); without it the heading toward the target.
//!
//! Open items (UNRESOLVED, printed with the first cast): the native destroy of meteorcenter at its Range (the
//! effect stops softly: `hardKillOnDestroy` false, isRunning false from the missile clock); the legacy animation
//! CltParam1/2/3 of the classic cel file is not part of the HD program; layers the pack does not support are
//! named in the pack report (effect.json `withheld1121`).
//!
//! Off switch: `D2R_METEOR_INDICATOR=0` (Meteor then plays as before, without the indicator).
use super::super::cast::{int, json_of, tsv_rows, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT, SKILL_LEVEL};
use super::firewall::{range_expr, source_program};
use super::{CastInput, EffectMotion, EffectUnit};
use std::collections::BTreeMap;
use std::sync::Arc;

pub const OFF_ENV_INDICATOR: &str = "D2R_METEOR_INDICATOR";
/// The indicator is ON unless `D2R_METEOR_INDICATOR=0`.
pub fn indicator_on() -> bool {
    std::env::var(OFF_ENV_INDICATOR).map_or(true, |v| v.trim() != "0")
}

pub const INDICATOR_SOURCES: &[&str] = &[
    "Meteor (timing table, speed/range audit, particle relationships)",
    "Meteor impact and ground indicator (indicator component diagnostic 2026-11-01; Meteorcenter child/timing control; capsule feature audit)",
    "data/hd/missiles/meteor_target_indicator.json (entity_vfx1, default filter; UnitRootComponent rotationOverride)",
    "missiles.txt meteorcenter (Range 60, CltParam1 59)",
];

fn row<'a>(rows: &'a [BTreeMap<String, String>], name: &str) -> std::result::Result<&'a BTreeMap<String, String>, String> {
    rows.iter().find(|r| r.get("Missile").map(String::as_str) == Some(name)).ok_or(format!("missiles.txt has no row {name}"))
}

/// The unit root's `rotationOverride` of an HD missile entity file (x, y, z, w), if it declares one.
pub fn root_rotation(def: &serde_json::Value) -> Option<[f32; 4]> {
    def["entities"].as_array()?.iter().flat_map(|e| e["components"].as_array().into_iter().flatten()).find(|c| c["type"] == "UnitRootComponent").and_then(|c| {
        let q = &c["rotationOverride"];
        let v: Option<Vec<f32>> = ["x", "y", "z", "w"].iter().map(|k| q[*k].as_f64().map(|v| v as f32)).collect();
        v.map(|v| [v[0], v[1], v[2], v[3]])
    })
}

/// The indicator plan: Meteor's `srvmissilea` (meteorcenter) row and its source-filtered program; plus the root
/// rotation of its HD entity file.
pub fn indicator_plan(read: Read, name: &str) -> std::result::Result<(MissilePlan, Option<[f32; 4]>), String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| int(r, "*Id") == Some(super::meteor::METEOR as i32)).ok_or("skills.txt has no row 56")?;
    let center = s.get("srvmissilea").filter(|v| !v.is_empty()).ok_or(format!("{name} srvmissilea"))?.clone();
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let c = row(&rows, &center)?;
    let range = range_expr(c.get("Range").map(String::as_str).unwrap_or(""), SKILL_LEVEL)?;
    let map = json_of(read, MISSILES_JSON)?;
    let (entity, program, offset) = source_program(read, &map, &center, name)?;
    let rot = root_rotation(&json_of(read, &format!("data/hd/missiles/{entity}.json"))?);
    let plan = MissilePlan {
        skill: super::meteor::METEOR,
        skill_name: name.into(),
        creation: Creation::Single,
        missile: center,
        vel: 0,
        subtiles_per_frame: 0.0,
        speed_world_per_s: 0.0,
        range_frames: range as f32,
        accel: 0,
        light: int(c, "Light"),
        explosion: None,
        always_explode: false,
        entity,
        program,
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    };
    Ok((plan, rot))
}

/// Stationary owner with a fixed rotation (the entity root override), else the heading `dir`.
#[derive(Clone, Copy, Debug)]
pub struct Root {
    pub dir: [f32; 3],
    pub q: Option<[f32; 4]>,
}
impl EffectMotion for Root {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0; 3], self.dir)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        self.q
    }
}

/// The indicator unit at `anchor` (the target cell centre): starts at the release, runs the meteorcenter missile
/// clock for its Range, then stops softly (the program ends its own particles).
pub fn indicator_unit(plan: &MissilePlan, cast: &CastInput, anchor: [f32; 3], rot: Option<[f32; 4]>, fall_frames: Option<u32>) -> EffectUnit {
    let mut u = EffectUnit::ground(plan, cast, anchor, 0.0, plan.range_s());
    u.motion = Arc::new(Root { dir: cast.facing, q: rot });
    u.label = "Meteor target indicator".into();
    u.light = true;
    u.policies = vec![format!(
        "target indicator: {} ({}) = meteorcenter's HD entity {} (default source-skill filter; SOURCE) at the target cell centre from the release for meteorcenter Range {} game frames ({} s, missile clock __a_MissileFrames / __a_MissileCurrentFrame; SOURCE); the falling meteor lands at game frame {} and the impact starts at frame {} (meteor); owner rotation {} (HYPOTHESIS, as camp objects); stop at the Range = isRunning false, hardKillOnDestroy false (soft stop; native destroy UNRESOLVED); light: the program's own light layer (light1124); {}=0 turns the indicator off",
        plan.missile,
        plan.program,
        plan.entity,
        plan.range_frames,
        plan.range_s(),
        fall_frames.map_or("?".to_string(), |f| f.to_string()),
        plan.range_frames,
        rot.map_or("the heading (no rotationOverride)".to_string(), |q| format!("= the entity root rotationOverride {q:?}")),
        OFF_ENV_INDICATOR,
    )];
    u
}

/// Root rotation of the plan read (one table read per run).
static ROT: std::sync::Mutex<Option<[f32; 4]>> = std::sync::Mutex::new(None);

/// Adds the indicator sub-plan to the Meteor plan (packed and bound like the other
/// sub-plans). Returns the policy text for the first-cast line (the reason when it is off or withheld).
pub fn plan_hook(read: Read, plan: &mut MissilePlan) -> String {
    if !indicator_on() {
        return format!("target indicator turned off by {OFF_ENV_INDICATOR}=0");
    }
    match indicator_plan(read, &plan.skill_name.clone()) {
        Ok((p, rot)) => {
            if let Ok(mut g) = ROT.lock() {
                *g = rot;
            }
            let text = format!("target indicator: {} (meteor)", p.program);
            plan.subs.push(super::unit_sub(p));
            text
        }
        Err(e) => format!("target indicator WITHHELD ({e})"),
    }
}

/// The indicator unit when the plan carries the indicator sub-plan (missile = Meteor's
/// srvmissilea, meteorcenter); `anchor` = the target cell centre, `fall_frames` = the fall's CltParam1.
pub fn spawn_hook(plan: &MissilePlan, cast: &CastInput, anchor: [f32; 3], fall_frames: Option<u32>) -> Option<EffectUnit> {
    if !indicator_on() {
        return None;
    }
    let p = plan.subs.iter().map(|s| &s.plan).find(|p| p.missile == "meteorcenter" && p.entity == "meteor_target_indicator")?;
    let rot = ROT.lock().ok().and_then(|g| *g);
    Some(indicator_unit(p, cast, anchor, rot, fall_frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// The registry: meteorcenter, its default-filter program (not the VampireMeteor one), Range 60 frames = 2.4 s,
    /// the 45 degree root yaw; the fall lands one game frame before the indicator's Range ends.
    #[test]
    #[ignore = "reads the installed tables (D2R_GAME_FILES)"]
    fn indicator_plan_from_the_tables() {
        let (plan, rot) = indicator_plan(&read, "Meteor").unwrap();
        assert_eq!(plan.missile, "meteorcenter");
        assert_eq!(plan.entity, "meteor_target_indicator");
        assert_eq!(plan.program, "data/hd/vfx/particles/missiles/meteor_target_indicator/vfx_meteor_target_indicator.particles");
        assert_eq!(plan.range_frames, 60.0);
        assert!((plan.range_s() - 2.4).abs() < 1e-6);
        assert_eq!(plan.offset, [0.0; 3]);
        let q = rot.unwrap();
        assert!((q[1] - 0.3826834).abs() < 1e-6 && (q[3] - 0.9238795).abs() < 1e-6 && q[0] == 0.0 && q[2] == 0.0, "{q:?}");
        // meteor's fall reaches the target at CltParam1 = 59 < Range 60.
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let (_, _, frames) = super::super::meteor::fall_payload(row(&rows, "meteorcenter").unwrap()).unwrap();
        assert_eq!(frames, 59);
        assert!((frames as f32) < plan.range_frames);
        // The Meteor plan carries the indicator program (packed and bound like its other sub-plans).
        let full = super::super::CastSkill::plan(&super::super::meteor::METEOR_SKILL, &read).unwrap();
        assert!(full.all().iter().any(|p| p.program == plan.program), "indicator program in the Meteor plan");
    }

    /// Timing: the unit starts at the release, emits (isRunning) for exactly meteorcenter's Range and runs its missile
    /// clock at 25 Hz; it sits at the anchor with the root rotation.
    #[test]
    fn indicator_starts_at_the_release_and_ends_at_the_range() {
        let plan = MissilePlan {
            skill: 56,
            skill_name: "Meteor".into(),
            creation: Creation::Single,
            missile: "meteorcenter".into(),
            vel: 0,
            subtiles_per_frame: 0.0,
            speed_world_per_s: 0.0,
            range_frames: 60.0,
            accel: 0,
            light: Some(4),
            explosion: None,
            always_explode: false,
            entity: "meteor_target_indicator".into(),
            program: "p".into(),
            offset: [0.0; 3],
            programs: Vec::new(),
            track_transition: None,
            subs: Vec::new(),
            caster: None,
            caster_withheld: None,
            model_missile: false,
        };
        let release = super::super::super::cast::Release { time: 0.333_333_34, bone: "L_weapon_attach".into(), offset: [0.0; 3] };
        let cast = CastInput { origin: [0.0; 3], target: [10.0, 2.0, 20.0], facing: [0.0, 0.0, 1.0], release, release_rel: None, clip: "hth_cast".into(), clip_s: 0.96666676, caster: None, grid: None };
        let q = Some([0.0, 0.3826834, 0.0, 0.9238795]);
        let u = indicator_unit(&plan, &cast, [10.5, 2.0, 20.5], q, Some(59));
        assert!((u.delay_s - 0.333_333_34).abs() < 1e-7, "starts at the release");
        assert!((u.life_s - 2.4).abs() < 1e-6, "emits for meteorcenter Range");
        assert_eq!(u.missile_frames, Some((60.0, 25.0)));
        assert!(u.running_for_life && !u.hide_at_end && u.light);
        assert_eq!(u.anchor, [10.5, 2.0, 20.5]);
        assert_eq!(u.motion.path(1.0).0, [0.0; 3]);
        assert_eq!(u.motion.rotation_at(0.5), q);
        assert_eq!(u.motion.speed_at(0.5), 0.0);
        // The meteor lands (frame 59) before the indicator's end (frame 60): release + 59 / 25 s < start + life.
        assert!(cast.release.time + 59.0 / 25.0 < u.delay_s + u.life_s);
        assert!(u.policies[0].contains("D2R_METEOR_INDICATOR=0"));
    }

    /// Packs the indicator as cast packs a plan program (cast `pack_specs` settings: reference seed, probe
    /// slot rule, reference stubs, the missile clock = meteorcenter Range at 25 Hz, capsules packed, stationary
    /// EffectFlight host, the cast PackOptions with the seed variants), then loads it as the viewer does. PROBE lines:
    /// records per layer, withheld and notes.
    struct PackProbe;
    impl d2r_assets::prepared::Preparer for PackProbe {
        fn kind(&self) -> String {
            "meteor-indicator-probe".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn label(&self) -> String {
            "meteor indicator pack probe".into()
        }
        fn params(&self) -> Vec<u8> {
            format!("variants {}{}", super::super::super::cast::variant_seeds(), crate::prepared::packaging::pack_rev_tag()).into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
        }
        fn prepare(&self, input: &d2r_assets::prepared::Inputs, out: &mut d2r_assets::prepared::Outputs) -> d2r_assets::Result<()> {
            use crate::prepared::packaging::{EffectFlight, SimulationHost, PackOptions, Session, EffectSpec};
            use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
            let hz = super::super::super::diablo::CLASSIC_HZ;
            let rd = |rel: &str| input.game(rel).map(|b| b.to_vec()).map_err(|e| e.0);
            let (p, _) = indicator_plan(&rd, "Meteor").map_err(d2r_assets::Error)?;
            let mut sim = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((p.range_frames, hz)), ..Default::default() };
            super::super::super::hitend::impact_host_pack(&p.program, &mut sim);
            let spec = EffectSpec { key: p.bundle_key(), source: p.program.clone(), frames: 600, sim: sim.clone(), soft_ps: true, atlas_screen_aligned: super::super::state::atlas_screen_aligned(&p.program), lit: false, withhold_capsule_quads: false };
            let flight = EffectFlight { sim, velocity: [0.0; 3], q: [0.0, 0.0, 0.0, 1.0], range_s: Some(p.range_s()) };
            let opt = PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, default_mesh_adapter: true, variant_seeds: super::super::super::cast::variant_seeds(), host: Some(SimulationHost(Arc::new(flight))), ..Default::default() };
            let s = Session::new(input, "meteor_probe")?;
            let n = crate::prepared::packaging::pack_with(&s, &spec, &opt, out)?;
            s.write_textures(out)?;
            out.put("probe.txt", format!("{} {n}", spec.key).into_bytes())
        }
    }
    #[test]
    #[ignore = "packs the installed vfx_meteor_target_indicator (D2R_GAME_FILES)"]
    fn indicator_packs_and_loads_with_the_cast_settings() {
        d2r_assets::gamefiles::require();
        let dir = std::env::temp_dir().join(format!("meteor-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = d2r_assets::prepared::Cache::open(&dir, d2r_assets::prepared::Mode::On).unwrap();
        let src = d2r_assets::prepared::InstalledGame;
        let e = cache.ensure(&PackProbe, &src).unwrap();
        let txt = String::from_utf8(e.read("probe.txt").unwrap().to_vec()).unwrap();
        let (key, n) = txt.split_once(' ').unwrap();
        let n: usize = n.parse().unwrap();
        let meta: serde_json::Value = serde_json::from_slice(&e.read(&format!("bundles/fx-{key}/effect.json")).unwrap()).unwrap();
        let mut per: BTreeMap<String, usize> = BTreeMap::new();
        for r in meta["records"].as_array().into_iter().flatten() {
            *per.entry(format!("{}/{}", r["layer"], r["renderer"])).or_default() += 1;
        }
        eprintln!("PROBE {key}: {n} records drawn, {} json records, per layer/renderer {per:?}", meta["records"].as_array().map_or(0, |v| v.len()));
        for w in meta["withheld1121"].as_array().into_iter().flatten() {
            eprintln!("PROBE withheld {w}");
        }
        for note in meta["notes"].as_array().into_iter().flatten() {
            eprintln!("PROBE note {note}");
        }
        let fx = super::super::super::ParticleEffect::load(key, &e.dir.join(format!("bundles/fx-{key}")), &e.dir).unwrap();
        eprintln!("PROBE loaded {} records, duration {} s", fx.records.len(), fx.duration);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(n > 0);
    }

    #[test]
    fn root_rotation_reads_the_unit_root() {
        let def: serde_json::Value = serde_json::from_str(r#"{"entities":[{"components":[{"type":"UnitRootComponent","rotationOverride":{"x":0.0,"y":0.5,"z":0.0,"w":0.75}}]},{"components":[{"type":"TransformDefinitionComponent"}]}]}"#).unwrap();
        assert_eq!(root_rotation(&def), Some([0.0, 0.5, 0.0, 0.75]));
        assert_eq!(root_rotation(&serde_json::json!({"entities": []})), None);
    }
}
