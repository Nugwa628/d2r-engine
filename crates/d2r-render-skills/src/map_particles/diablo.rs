//! Original Diablo skill effects attached to the installed Diablo actor of map-traversal.
//!
//! Flame Circle (DiabFire 195): `srvdofunc 22` = classic `SKILLS_SrvDo022_NovaAttack` ->
//! `SKILLS_CreateMissileRing` (D2MOO 2eef3a65 Skills.cpp:3267): 64 `diabfire` missiles from the caster position,
//! directions = the original 64-entry offset table (radius 30 subtiles). Each `diabfire` missile carries the HD unit
//! `ground_fire_big` entity `entity_vfx_diabloFire` (filter sourceSkill DiabFire) = the original program
//! `vfx_DiabloFire_Skill3.particles` with its TransformDefinition (position (0,-3,0), identity, scale 1).
//!
//! Host policies (labelled, reported):
//! - missile host attributes: Range 50 frames at 25 Hz (`__a_MissileFrames`, `__a_MissileCurrentFrame`,
//!   `__a_MissileSlowFactor = 1`; probe D2R_MISSILE_FRAMES semantics).
//! - missile motion: classic speed relation (Missiles.cpp: velocity = Vel 30 << 8, x 75/100; frames = (d << 16) /
//!   (16 v)) = 1.40625 subtiles per 25 Hz frame; subtile -> world (2x, 0, 2y) (native-analyzed unit position
//!   conversion). D2R missile motion UNVERIFIED (classic logic, not the modern client).
//! - missile unit orientation UNRESOLVED (identity emitter rotation).
//! - floor: the actor floor (camera focus height); terrain sampling UNRESOLVED.
//! - seeds: native rule, root word FNV-1a32(program#ring index) HOST POLICY (as experience_orbs).
//! - still: every instance is simulated once to the requested missile age at 60 Hz and the packaged frame is held.
use super::native_particles::NativeEffect;
use super::*;
use d2r_particles::pvm::runtime::ViewInput;
use d2r_particles::pvm::set::root_word_policy;
use d2r_particles::pvm::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule};

/// Original Diablo skill programs -> 1121 bundles (package + soft on probe captures).
pub const DIABLO_BUNDLES: [(&str, &str); 1] = [("data/hd/vfx/particles/character/enemy/diablo/vfx_DiabloFire_Skill3.particles", "S/diablo1121/package-soft/bundles/fx-1121flame")];
pub const FLAME_KEY: &str = DIABLO_BUNDLES[0].0;
/// Original container root of the Diablo programs.
pub const DIABLO_SOURCE: &str = ".local/extracted";
/// Whether the Flame Circle bundle `dir` (a [`DIABLO_BUNDLES`] entry) can be loaded: prepared at first
/// start (prep, the package case without an `S/` folder) or present in the repo (developer fallback).
pub fn bundle_available(repo: &std::path::Path, dir: &str) -> bool {
    if crate::prepared::packaging::direct::core_direct_pvm_on()
        && DIABLO_BUNDLES
            .iter()
            .find(|(_, d)| *d == dir)
            .is_some_and(|(src, _)| d2r_assets::gamefiles::read_under(&repo.join(DIABLO_SOURCE), src).is_ok())
    {
        return true;
    }
    crate::prepared::particle_bundle(dir).is_some() || repo.join(dir).is_dir()
}
/// Streamer serials of the Diablo effect instances (above the orb range).
pub const DIABLO_SERIAL_BASE: u64 = 1 << 41;
/// D2MOO `SKILLS_CreateMissileRing` offset tables (subtiles).
pub const RING_X: [i32; 64] = [
    30, 29, 29, 28, 27, 26, 24, 23, 21, 19, 16, 14, 11, 8, 5, 2, 0, -2, -5, -8, -11, -14, -16, -19, -21, -23, -24, -26, -27, -28, -29, -29, -30, -29, -29, -28, -27, -26, -24, -23, -21, -19, -16, -14, -11, -8, -5, -2, 0, 2, 5, 8, 11, 14, 16, 19, 21,
    23, 24, 26, 27, 28, 29, 29,
];
pub const RING_Y: [i32; 64] = [
    0, 2, 5, 8, 11, 14, 16, 19, 21, 23, 24, 26, 27, 28, 29, 29, 30, 29, 29, 28, 27, 26, 24, 23, 21, 19, 16, 14, 11, 8, 5, 2, 0, -2, -5, -8, -11, -14, -16, -19, -21, -23, -24, -26, -27, -28, -29, -29, -30, -29, -29, -28, -27, -26, -24, -23, -21,
    -19, -16, -14, -11, -8, -5, -2,
];
/// missiles.txt `diabfire`: Vel 30, Range 50.
pub const DIABFIRE_VEL: i32 = 30;
pub const DIABFIRE_RANGE: f32 = 50.0;
pub const CLASSIC_HZ: f32 = 25.0;
/// `ground_fire_big.json` entity_vfx_diabloFire TransformDefinition position.
pub const DIABFIRE_OFFSET: [f32; 3] = [0.0, -3.0, 0.0];
/// Classic missile speed in subtiles per 25 Hz frame: v = (Vel << 8) * 75 / 100; 16 v / 65536.
/// axes (gap follow-up 2026-11-20): the ring missiles read `effect.axisUp` / `effect.axisForward` through the
/// native axis selector 0 (`InstanceConfig::native_axes`, the cast rule). The reference mapping (Up = l2w
/// column 2, Forward = column 1) is Z-up; under the Y-up `heading_quat` owner it returned Forward = world up, which
/// made layer 2 degenerate (Axis0 = +Y, Axis1 = 0) and put the travel axis where the program expects up.
/// `D2R_DIABFIRE_AXES=0` restores the reference mapping.
pub fn diabfire_native_axes() -> bool {
    std::env::var("D2R_DIABFIRE_AXES").map_or(true, |v| v != "0")
}
pub fn classic_subtiles_per_frame(vel: i32) -> f32 {
    let v = (vel << 8) * 75 / 100;
    16.0 * v as f32 / 65536.0
}
/// Unit-heading root rotation of a moving missile: `ground_fire_big.json` UnitRootComponent
/// doNotInheritRotation = false selects the heading branch, whose local +Z follows
/// the normalized travel direction; entity_vfx_diabloFire inheritOnlyPosition = false passes it on.
/// Rotation about +Y by atan2(d.x, d.z) as [x, y, z, w].
pub fn heading_quat(d: [f32; 3]) -> [f32; 4] {
    let a = d[0].atan2(d[2]) * 0.5;
    [0.0, a.sin(), 0.0, a.cos()]
}
/// World direction of ring missile `i` (subtile XY -> world XZ).
pub fn ring_dir(i: usize) -> [f32; 3] {
    let (x, z) = (RING_X[i] as f32, RING_Y[i] as f32);
    let l = (x * x + z * z).sqrt();
    [x / l, 0.0, z / l]
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct DiabloFxReport {
    pub skill: String,
    pub program: String,
    pub instances: usize,
    pub missile_age_s: f32,
    pub ticks: usize,
    pub speed_world_per_s: f32,
    pub anchor: [f32; 3],
    pub drawn_records: usize,
    /// Live plane-aligned (mode 5) draws whose source plane axes are parallel or zero: the original invalid-axis
    /// branch is UNRESOLVED, so these draws are withheld (not replaced).
    pub degenerate_plane5_withheld: usize,
    /// Records withheld by the diagnostic D2R_DIABLO_FX_WITHHOLD_RECORDS filter (empty = none).
    pub diagnostic_withheld_records: Vec<usize>,
    pub simulate_ms: f64,
    pub withheld: serde_json::Value,
    pub errors: Vec<String>,
    pub policies: Vec<String>,
    /// Live cast (play): simulated one 60 Hz tick at a time from the release; `finished` once every
    /// missile is past its range and draws nothing.
    pub live: bool,
    pub live_ticks: usize,
    pub finished: bool,
    /// Unit hits of the ring missiles (diabfire row vs the monster registry), and the units
    /// that took the damage point.
    pub unit_hits: usize,
    pub unit_damage_dealt: usize,
}
/// Live clock of a played cast: host time of the first step, release delay after it.
struct Live {
    start: Option<f64>,
    release_delay_s: f32,
}
struct Missile {
    inst: EffectInstance,
    position: [f32; 3],
    frames: Vec<(usize, ParticleFrame)>,
}
/// Flame Circle: 64 ring missiles, each one original program instance, simulated to `age` and held.
pub struct DiabloFx {
    effect: Arc<NativeEffect>,
    anchor: [f32; 3],
    age: f32,
    missiles: Vec<Missile>,
    simulated: bool,
    live: Option<Live>,
    pub report: DiabloFxReport,
    /// Missile vs unit of each ring missile (empty without the plan grid, the diabfire row or
    /// with `D2R_CAST_UNITS=0`).
    units: Vec<super::hitend::UnitFlight>,
    caster: [f32; 3],
}
impl DiabloFx {
    /// `caster` = Diablo's world position (floor); `age` = seconds since the missiles were created.
    pub fn flame_circle(repo: &Path, catalogue: &Catalogue, caster: [f32; 3], age: f32) -> Result<Self> {
        let e = catalogue.effects.get(FLAME_KEY).ok_or_else(|| bad("Flame Circle effect not in catalogue"))?;
        let effect = Arc::new(NativeEffect::load(&repo.join(DIABLO_SOURCE), e.clone())?);
        let anchor = [caster[0] + DIABFIRE_OFFSET[0], caster[1] + DIABFIRE_OFFSET[1], caster[2] + DIABFIRE_OFFSET[2]];
        // Diagnostic isolation only: D2R_DIABLO_FX_LIFT = world units added to the effect height (not a fix,
        // default 0); recorded in the report policies.
        let lift: f32 = std::env::var("D2R_DIABLO_FX_LIFT").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let anchor = [anchor[0], anchor[1] + lift, anchor[2]];
        let mut missiles = Vec::new();
        for i in 0..64usize {
            let cfg = InstanceConfig {
                seed: SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) },
                slot_rule: SlotRule::Native,
                effect_id: 1 + i as i32,
                missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)),
                native_axes: diabfire_native_axes(),
                ..Default::default()
            };
            missiles.push(Missile { inst: EffectInstance::new(effect.program.clone(), cfg).map_err(|e| bad(e.0))?, position: anchor, frames: Vec::new() });
        }
        let withheld = super::pack::read_file(&e.bundle.join("effect.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).map(|v| v["withheld1121"].clone()).unwrap_or_default();
        let speed = classic_subtiles_per_frame(DIABFIRE_VEL) * 2.0 * CLASSIC_HZ;
        let report = DiabloFxReport {
            skill: "Flame Circle (DiabFire 195)".into(),
            program: FLAME_KEY.into(),
            instances: 64,
            missile_age_s: age,
            ticks: (age * 60.0).round() as usize,
            speed_world_per_s: speed,
            anchor,
            withheld,
            policies: vec![
                "ring: classic SKILLS_CreateMissileRing (D2MOO 2eef3a65): 64 diabfire missiles, original offset table directions; D2R equivalence UNVERIFIED".into(),
                format!("motion: classic speed {} subtiles/frame at 25 Hz, subtile = 2 world units -> {speed} world/s; D2R missile motion UNVERIFIED", classic_subtiles_per_frame(DIABFIRE_VEL)),
                "missile host attributes: Range 50 frames at 25 Hz (MissileFrames/MissileCurrentFrame/SlowFactor 1)".into(),
                "emitter: ground_fire_big entity_vfx_diabloFire TransformDefinition (0,-3,0), inheritOnlyPosition false".into(),
                "orientation: unit-heading branch (UnitRootComponent doNotInheritRotation false; original behaviour: local +Z along travel), rotation about +Y by atan2(d.x, d.z) of the ring direction; 64-direction heading quantization of the path builder not reproduced (UNRESOLVED residual)".into(),
                "floor = actor floor (camera focus height); terrain sampling UNRESOLVED".into(),
                "seeds: native rule, root word FNV-1a32(program#ring index) HOST POLICY".into(),
                "still: simulated once to the missile age at 60 Hz and held".into(),
                "trails (prepared v2): trail mesh fx_mesh_DiabloFireSkill3 with its original vertex paint (VERTEX_ALPHA VS); layer 11 BillboardingMode 4 sparks drawn as capsule capsules (default UVs, UV0 HYPOTHESIS; D2R_CAPSULE=0 off), at most the 17 packaged slots per missile; renderer 528 (light, class 5) omitted by the packager".into(),
            ],
            ..Default::default()
        };
        let mut report = report;
        report.policies.push(if diabfire_native_axes() {
            "axes: effect.axisUp / effect.axisForward by the native axis selector 0 (owner +Y up, owner -Z forward), the rule of every cast skill (SOURCE on identity owners, rotated owner HYPOTHESIS); D2R_DIABFIRE_AXES=0 = reference Z-up mapping".into()
        } else {
            "D2R_DIABFIRE_AXES=0: reference Z-up axis mapping (effect.axisForward = owner +Y = world up; layer 2 degenerate)".into()
        });
        if lift != 0.0 {
            report.policies.push(format!("DIAGNOSTIC D2R_DIABLO_FX_LIFT: effect raised by {lift} world units (isolation run, not a fix)"));
        }
        Ok(Self { effect, anchor, age, missiles, simulated: false, live: None, report, units: Vec::new(), caster: caster })
    }
    /// Played Flame Circle (diablo avatar cast): the same 64 ring missiles, simulated live from
    /// the release, `release_delay_s` after the first step (the cast clip's release point).
    pub fn flame_circle_live(repo: &Path, catalogue: &Catalogue, caster: [f32; 3], release_delay_s: f32) -> Result<Self> {
        let mut fx = Self::flame_circle(repo, catalogue, caster, 0.0)?;
        fx.live = Some(Live { start: None, release_delay_s: release_delay_s.max(0.0) });
        fx.report.live = true;
        // Every ring missile tests units (USER BUG zip -18 "Diablo's DiabFire doesn't kill").
        let (units, why) = super::hitend::ring_flights(caster, (0..fx.missiles.len()).map(ring_dir), "DiabFire", 195);
        fx.units = units;
        fx.report.policies.push(why);
        fx.report.policies.retain(|p| !p.starts_with("still:"));
        fx.report.policies.push(format!("live: one 60 Hz program tick per elapsed 1/60 s of host time (at most 8 per frame), missiles from {release_delay_s} s after the cast start; position clamped at Range 50 frames / 25 Hz; finished when every missile is past range and draws nothing"));
        Ok(fx)
    }
    /// Host step with the host time `now` (s): live casts advance, stills simulate once and hold.
    pub fn step_at(&mut self, view: &M4, now: f64) -> Result<()> {
        let Some(live) = self.live.as_mut() else { return self.step(view) };
        if self.report.finished {
            return Ok(());
        }
        let start = *live.start.get_or_insert(now);
        let elapsed = (now - start) as f32 - live.release_delay_s;
        if elapsed < 0.0 {
            return Ok(());
        }
        let target = (elapsed * 60.0).floor() as usize + 1;
        let first = self.report.live_ticks;
        let last = target.min(first + 8);
        if last <= first {
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        let speed = self.report.speed_world_per_s;
        let range_s = DIABFIRE_RANGE / CLASSIC_HZ;
        // The 25 Hz unit ticks due by the last 60 Hz tick (spawn = the release).
        if !self.units.is_empty() {
            let spawn_frame = ((start + live.release_delay_s as f64) * CLASSIC_HZ as f64).floor().max(0.0) as u64;
            let age = (last - 1) as f32 / 60.0;
            let c = self.caster;
            for (i, f) in self.units.iter_mut().enumerate() {
                if f.done {
                    continue;
                }
                let d = ring_dir(i);
                let pos = |a: f32| {
                    let s = a.min(range_s) * speed;
                    [c[0] + d[0] * s, c[1], c[2] + d[2] * s]
                };
                for st in crate::map_units::with_units(|reg| f.advance(age, spawn_frame, reg, &pos)) {
                    self.report.unit_hits += 1;
                    self.report.unit_damage_dealt += st.dealt as usize;
                    println!("906 hitend DiabFire ring missile {i}: tick {} unit {} {}", st.tick, st.unit, if st.dealt { "took 1 damage" } else { "no damage" });
                }
            }
        }
        let v = ViewInput { view: mat(&translate(self.anchor), view) };
        let mut any = false;
        for (i, m) in self.missiles.iter_mut().enumerate() {
            let d = ring_dir(i);
            let q = heading_quat(d);
            m.inst.set_view(v);
            m.inst.set_owner_velocity(d.map(|c| c * speed));
            for k in first..last {
                let s = (k as f32 / 60.0).min(range_s) * speed;
                m.inst.set_owner_pose(d.map(|c| c * s), q);
                m.inst.tick_frame(1.0 / 60.0).map_err(|e| bad(format!("ring missile {i}: {}", e.0)))?;
            }
            let s = ((last - 1) as f32 / 60.0).min(range_s) * speed;
            m.position = std::array::from_fn(|j| self.anchor[j] + d[j] * s);
            m.frames = self.effect.frames_indexed(&m.inst)?;
            any |= m.frames.iter().any(|(_, f)| f.sample[304..308] != [0; 4]);
        }
        self.report.live_ticks = last;
        self.report.missile_age_s = last as f32 / 60.0;
        self.report.simulate_ms += t0.elapsed().as_secs_f64() * 1e3;
        if last as f32 / 60.0 > range_s && !any {
            self.report.finished = true;
            for m in &mut self.missiles {
                m.frames.clear();
            }
        }
        Ok(())
    }
    /// Simulate (first call only) with the host view of this frame, then hold.
    pub fn step(&mut self, view: &M4) -> Result<()> {
        if self.simulated {
            return Ok(());
        }
        self.simulated = true;
        let t0 = std::time::Instant::now();
        let speed = self.report.speed_world_per_s;
        let v = ViewInput { view: mat(&translate(self.anchor), view) };
        for (i, m) in self.missiles.iter_mut().enumerate() {
            let d = ring_dir(i);
            let q = heading_quat(d);
            m.inst.set_view(v);
            m.inst.set_owner_velocity(d.map(|c| c * speed));
            for k in 0..self.report.ticks {
                let s = k as f32 / 60.0 * speed;
                m.inst.set_owner_pose(d.map(|c| c * s), q);
                m.inst.tick_frame(1.0 / 60.0).map_err(|e| bad(format!("ring missile {i}: {}", e.0)))?;
            }
            let s = self.age * speed;
            m.position = std::array::from_fn(|j| self.anchor[j] + d[j] * s);
            m.frames = self.effect.frames_indexed(&m.inst)?;
        }
        self.report.simulate_ms = t0.elapsed().as_secs_f64() * 1e3;
        Ok(())
    }
    /// Streamer instances and draws (world = translate(anchor); simulation space around the anchor).
    pub fn draws(&mut self, catalogue: &Catalogue) -> Vec<(ParticleInstance, Vec<(usize, ParticleFrame)>)> {
        let mut out = Vec::new();
        let effect = &catalogue.effects[FLAME_KEY];
        let world = translate(self.anchor);
        let mut drawn = 0;
        let mut degenerate = 0;
        // Diagnostic isolation only (literal retakes): D2R_DIABLO_FX_WITHHOLD_RECORDS = comma list of
        // effect record indices not drawn this run; recorded in the report.
        let skip: Vec<usize> = std::env::var("D2R_DIABLO_FX_WITHHOLD_RECORDS").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default();
        self.report.diagnostic_withheld_records = skip.clone();
        for (i, m) in self.missiles.iter().enumerate() {
            let a = transform_bounds(&effect.bounds, &world);
            let b = transform_bounds(&effect.bounds, &translate(m.position));
            let world_bounds = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2]), a[3].max(b[3]), a[4].max(b[4]), a[5].max(b[5])];
            let inst = ParticleInstance { serial: DIABLO_SERIAL_BASE + i as u64, window: (0, 0), key: FLAME_KEY.into(), world, spawned: 0.0, entity_id: i as u64, source: format!("diabfire ring missile {i} (1121)"), owner: None, world_bounds };
            let mut recs: Vec<(usize, ParticleFrame)> = m.frames.iter().filter(|(r, f)| f.sample[304..308] != [0; 4] && !skip.contains(r)).cloned().collect();
            let before = recs.len();
            recs.retain(|(_, f)| !degenerate_plane5(f));
            degenerate += before - recs.len();
            drawn += recs.len();
            out.push((inst, recs));
        }
        self.report.drawn_records = drawn;
        self.report.degenerate_plane5_withheld = degenerate;
        out
    }
    pub fn frame_of(&self, i: usize) -> usize {
        self.missiles.get(i).map(|m| m.inst.frame as usize).unwrap_or(0)
    }
}

/// The export's plane-aligned basis needs `cross(axis0, axis1)` (`norm` refuses a zero axis).
/// Layer 2 of vfx_DiabloFire_Skill3 has Axis0 = +Y, Axis1 = 0 on every live frame. The original
/// scalar and SIMD mode-5 kernels return 1 and write four NaN vertices, leaving no
/// valid primitive. Withholding these draws is therefore treated as equivalent to the original
/// output; this assumes the D3D rule that primitives with NaN positions are culled (not tested on the game).
pub(super) fn degenerate_plane5(f: &ParticleFrame) -> bool {
    let Some(p) = f.side.get("source-plane5.d12") else { return false };
    let Ok(a) = floats::<7>(p, 0) else { return true };
    let (x, y) = ([a[0], a[1], a[2]].map(f64::from), [a[3], a[4], a[5]].map(f64::from));
    let c = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    !((c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() >= 1e-20)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    #[test]
    fn heading_quat_follows_the_documented_heading_controls() {
        // Heading branch: heading 8 -> +Z, 24 -> -X, 40 -> -Z, 56 -> +X (local +Z along travel).
        for d in [[0.0f32, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.7071068, 0.0, 0.7071068]] {
            let [x, y, z, w] = heading_quat(d);
            let fwd = [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)];
            for k in 0..3 {
                assert!((fwd[k] - d[k]).abs() < 1e-6, "{d:?} -> {fwd:?}");
            }
        }
    }
    #[test]
    fn classic_ring_tables() {
        assert_eq!(classic_subtiles_per_frame(30), 1.40625);
        for i in 0..64 {
            let r = ((RING_X[i] * RING_X[i] + RING_Y[i] * RING_Y[i]) as f32).sqrt();
            // the original integer table: radius 28.8..30 subtiles
            assert!((28.5..=30.0).contains(&r), "{i}: {r}");
            let a = (RING_Y[i] as f32).atan2(RING_X[i] as f32).rem_euclid(std::f32::consts::TAU);
            assert!((a - i as f32 * std::f32::consts::TAU / 64.0).abs() < 0.04, "{i}");
        }
    }
    /// Native Flame Circle simulation (reference seed, probe slot rule, missile Range 50 at 25 Hz, stationary
    /// identity emitter) == the probe capture packaged by package/soft, every kept record, 600 frames.
    #[test]
    #[ignore = "reads the 1121 Diablo bundle and the original container; CPU only"]
    fn flame_packaging_matches_probe() {
        let keys = DIABLO_BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let catalogue = Catalogue::load_with(&repo(), &keys, false).unwrap();
        let effect = catalogue.effects[FLAME_KEY].clone();
        let ne = NativeEffect::load(&repo().join(DIABLO_SOURCE), effect.clone()).unwrap();
        let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)), ..Default::default() };
        let mut inst = EffectInstance::new(ne.program.clone(), cfg).unwrap();
        let n = effect.records[0].frames;
        assert_eq!(n, 600);
        let mut drawn = 0;
        for f in 0..n {
            inst.tick_frame(1.0 / 60.0).unwrap();
            let frames = ne.frames(&inst).unwrap();
            for (rec, fr) in effect.records.iter().zip(&frames) {
                let old = rec.store.frame(f).unwrap();
                assert_eq!(&old.sample[..], &fr.sample[..], "part {} frame {f} sample", rec.part);
                for (name, b) in &fr.side {
                    assert_eq!(old.side.get(name), Some(b), "part {} frame {f} {name}", rec.part);
                }
                drawn += (fr.sample[304..308] != [0; 4]) as usize;
            }
        }
        eprintln!("1121 flame: {} records, {drawn} drawn record-frames", effect.records.len());
        assert!(drawn > 0);
    }
    /// diabfire trails: every source renderer of the Flame Circle program (layer, class, feature set, all
    /// properties) and the live particle count per layer over the missile life. CPU only.
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn dump_flame_renderers() {
        let bytes = std::fs::read(repo().join(DIABLO_SOURCE).join(FLAME_KEY)).unwrap();
        let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        let model = program.model();
        for (li, layer) in program.layers.iter().enumerate() {
            let cache = model.objects.iter().find(|o| o.uid_is(&layer.source_uid)).unwrap();
            for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                let rr = model.object(rid).unwrap();
                let class = rr.bytes("RendererClass").get(..4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
                println!("== L{li} R{ri} rid {rid} class {class} feature_set {}", rr.string("FeatureSetPath"));
                for u in rr.links("Properties") {
                    let o = model.object(u).unwrap();
                    let b = o.bytes("PropertyValueNumeric");
                    let w: Vec<String> = b.chunks_exact(4).map(|c| { let v = u32::from_le_bytes(c.try_into().unwrap()); let f = f32::from_bits(v); if v > 0x0100_0000 && f.is_finite() { format!("{v}/{f}") } else { format!("{v}") } }).collect();
                    println!("   {} = [{}] {}", o.string("PropertyName"), w.join(", "), o.string("PropertyValueStr"));
                }
            }
        }
        let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)), ..Default::default() };
        let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
        for f in 0..180 {
            inst.tick_frame(1.0 / 60.0).unwrap();
            if f % 10 == 0 {
                let live: Vec<usize> = inst.pools.iter().map(|p| p.particles.iter().filter(|q| !q.is_dead()).count()).collect();
                println!("frame {f}: live per layer {live:?}");
            }
        }
    }
    /// diabfire trails: renderer inputs of the drawn and withheld records of ring missile 16 under the live
    /// host motion (owner pose/velocity as `step_at`), at early/mid/late ticks. CPU only.
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn dump_flame_inputs_live() {
        let bytes = std::fs::read(repo().join(DIABLO_SOURCE).join(FLAME_KEY)).unwrap();
        let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
        let i: usize = std::env::var("RING_I").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
        let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) }, slot_rule: SlotRule::Native, effect_id: 1 + i as i32, missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)), ..Default::default() };
        let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
        let speed = classic_subtiles_per_frame(DIABFIRE_VEL) * 2.0 * CLASSIC_HZ;
        let range_s = DIABFIRE_RANGE / CLASSIC_HZ;
        let d = ring_dir(i);
        let q = heading_quat(d);
        println!("missile {i} dir {d:?} speed {speed} world/s range {range_s} s");
        inst.set_owner_velocity(d.map(|c| c * speed));
        for k in 0..150usize {
            let s = (k as f32 / 60.0).min(range_s) * speed;
            inst.set_owner_pose(d.map(|c| c * s), q);
            inst.tick_frame(1.0 / 60.0).unwrap();
            if k % 5 == 0 {
                println!("tick {k}: live per layer {:?}", inst.pools.iter().map(|p| p.particles.iter().filter(|q| !q.is_dead()).count()).collect::<Vec<_>>());
            }
            if ![12, 40, 80, 110].contains(&k) {
                continue;
            }
            println!("==== tick {k} owner at {s} along dir");
            for li in [1usize, 2, 4, 11] {
                let pool = &inst.pools[li];
                let ec = pool.ext_count;
                for (p, part) in pool.particles.iter().enumerate().filter(|(_, q)| !q.is_dead()).take(if li == 11 { 2 } else { 1 }) {
                    println!("  L{li} particle {p}");
                    let ext = &pool.ext[p * ec..(p + 1) * ec];
                    for inp in &plans[li].inputs {
                        let sl = inp.slot.filter(|x| (*x as usize) < ec);
                        let src = d2r_particles::pvm::capture::source_identity_words(inp, part.source_identity);
                        let w = match (sl, inp.constant, src) { (Some(x), _, _) => ext[x as usize].l, (None, Some(c), _) => c, (None, None, Some(w)) => w, _ => [u32::MAX; 4] };
                        let f: Vec<f32> = w.iter().map(|x| f32::from_bits(*x)).collect();
                        println!("    r{} sem {} {:<44} {} {:?}", inp.renderer, inp.semantic, inp.name, if sl.is_some() { "slot" } else if inp.constant.is_some() { "const" } else { "-" }, f);
                    }
                }
            }
        }
    }
    /// diabfire trails: which instance setting decides the layer 10/11 spawn (stationary, 180 ticks).
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn flame_spawn_by_config() {
        let bytes = std::fs::read(repo().join(DIABLO_SOURCE).join(FLAME_KEY)).unwrap();
        let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        println!("unresolved {:?} stubs {:?} host {:?}", program.unresolved_functions, program.reference_stubs, program.probe_host_functions);
        let i = 16usize;
        for (name, seed, slot, stubs) in [
            ("ref/refslot/stubs", SeedPolicy::Reference, SlotRule::ReferenceAddsSlot, true),
            ("native/native/stubs", SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) }, SlotRule::Native, true),
            ("native/refslot/stubs", SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) }, SlotRule::ReferenceAddsSlot, true),
            ("ref/native/stubs", SeedPolicy::Reference, SlotRule::Native, true),
            ("native/native/nostubs", SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) }, SlotRule::Native, false),
        ] {
            let cfg = InstanceConfig { seed, slot_rule: slot, allow_reference_stubs: stubs, effect_id: 1 + i as i32, missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)), ..Default::default() };
            let mut inst = match EffectInstance::new(program.clone(), cfg) { Ok(x) => x, Err(e) => { println!("{name}: refused {}", e.0); continue; } };
            let mut max = vec![0usize; inst.pools.len()];
            for _ in 0..180 {
                inst.tick_frame(1.0 / 60.0).unwrap();
                for (m, p) in max.iter_mut().zip(&inst.pools) {
                    *m = (*m).max(p.particles.iter().filter(|q| !q.is_dead()).count());
                }
            }
            println!("{name}: max live per layer {max:?}");
        }
    }
    /// diabfire trails: layer 10/11 spawn over the 64 ring missiles under the live config (native seed policy).
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn flame_spawn_ring64() {
        let bytes = std::fs::read(repo().join(DIABLO_SOURCE).join(FLAME_KEY)).unwrap();
        let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        let speed = classic_subtiles_per_frame(DIABFIRE_VEL) * 2.0 * CLASSIC_HZ;
        let range_s = DIABFIRE_RANGE / CLASSIC_HZ;
        let mut with = 0;
        for i in 0..64usize {
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) }, slot_rule: SlotRule::Native, effect_id: 1 + i as i32, missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)), ..Default::default() };
            let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
            let d = ring_dir(i);
            inst.set_owner_velocity(d.map(|c| c * speed));
            let mut max = vec![0usize; inst.pools.len()];
            let mut first11 = None;
            for k in 0..180usize {
                let s = (k as f32 / 60.0).min(range_s) * speed;
                inst.set_owner_pose(d.map(|c| c * s), heading_quat(d));
                inst.tick_frame(1.0 / 60.0).unwrap();
                for (m, p) in max.iter_mut().zip(&inst.pools) {
                    *m = (*m).max(p.particles.iter().filter(|q| !q.is_dead()).count());
                }
                if first11.is_none() && max[11] > 0 { first11 = Some(k); }
            }
            with += (max[11] > 0) as usize;
            println!("missile {i}: max live L10 {} L11 {} first L11 tick {first11:?}", max[10], max[11]);
        }
        println!("missiles with layer 11 particles: {with} / 64");
    }
    /// diabfire trails: the L1 mesh (fx_mesh_DiabloFireSkill3 lod0) bounds and UV ranges per part. CPU only.
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn flame_mesh_bounds() {
        let p = repo().join(DIABLO_SOURCE).join("data/hd/vfx/meshes/character/enemy/Diablo/fx_mesh_diablofireskill3_lod0.model");
        for part in crate::prepared::mesh::parts(&std::fs::read(p).unwrap()).unwrap() {
            let mut lo = [f32::MAX; 5];
            let mut hi = [f32::MIN; 5];
            for v in 0..part.positions.len() / 3 {
                let x = [part.positions[v * 3], part.positions[v * 3 + 1], part.positions[v * 3 + 2], part.uvs[v * 2], part.uvs[v * 2 + 1]];
                for k in 0..5 { lo[k] = lo[k].min(x[k]); hi[k] = hi[k].max(x[k]); }
            }
            println!("part {} vertices {} triangles {} xyz {:?}..{:?} uv {:?}..{:?}", part.name, part.positions.len() / 3, part.indices.len() / 3, &lo[..3], &hi[..3], &lo[3..], &hi[3..]);
            match &part.colors {
                None => println!("  no DiffuseColor0"),
                Some(c) => {
                    for k in 0..4 { println!("  colour channel {k}: min {} max {}", c.iter().map(|x| x[k]).min().unwrap(), c.iter().map(|x| x[k]).max().unwrap()); }
                    for v in 0..part.positions.len() / 3 { println!("  v{v} xyz [{:.2}, {:.2}, {:.2}] uv [{:.3}, {:.3}] rgba {:?}", part.positions[v * 3], part.positions[v * 3 + 1], part.positions[v * 3 + 2], part.uvs[v * 2], part.uvs[v * 2 + 1], c[v]); }
                }
            }
        }
    }
    /// diabfire trails step 5: registered casts (cast entry: missiles, sub-missiles, caster overlays) whose
    /// programs carry BillboardingMode 4 capsule renderers (packed WITHHELD by cast `withhold_capsule_quads`)
    /// or painted meshes (DiffuseColor0). CPU only.
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn casts_with_capsules_or_paint() {
        let root = repo().join(DIABLO_SOURCE);
        let read = |rel: &str| d2r_assets::gamefiles::read_under(&root, rel).map_err(|e| e.to_string());
        let mut programs: Vec<(u32, String, String)> = Vec::new();
        for skill in super::super::cast::admitted() {
            match super::super::castapi::plan_of(&read, skill) {
                Ok(p) => {
                    for q in p.all() {
                        if !q.program.is_empty() { programs.push((skill, format!("{} {}", p.skill_name, q.missile), q.program.clone())); }
                    }
                    if let Some(c) = &p.caster { programs.push((skill, format!("{} caster {}", p.skill_name, c.overlay), c.program.clone())); }
                }
                Err(e) => println!("skill {skill}: plan refused: {e}"),
            }
        }
        programs.push((195, "DiabFire diabfire".into(), FLAME_KEY.into()));
        let mut seen = std::collections::BTreeSet::new();
        for (skill, what, prog) in programs {
            if !seen.insert(prog.clone()) { continue; }
            let Ok(bytes) = read(&prog) else { println!("{skill} {what}: {prog} unreadable"); continue };
            let Ok(program) = d2r_particles::pvm::EffectProgram::bind(&bytes) else { println!("{skill} {what}: {prog} bind refused"); continue };
            let mut caps = Vec::new();
            let mut painted = Vec::new();
            for li in 0..program.layers.len() {
                for ri in 0..program.layers[li].renderers.len() as u64 {
                    let Ok(props) = super::native_particles::renderer_properties(&program, li, ri) else { continue };
                    if props.get("GeometryBillboard").copied().unwrap_or(0) != 0 && props.get("General.BillboardingMode").copied() == Some(4) { caps.push(format!("L{li}R{ri}")); }
                }
            }
            let model = program.model();
            for (li, layer) in program.layers.iter().enumerate() {
                let Some(cache) = model.objects.iter().find(|o| o.uid_is(&layer.source_uid)) else { continue };
                for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                    let Some(rr) = model.object(rid) else { continue };
                    for u in rr.links("Properties") {
                        let Some(o) = model.object(u) else { continue };
                        if o.string("PropertyName") == "General.Mesh" && !o.string("PropertyValueStr").is_empty() {
                            let m = o.string("PropertyValueStr").to_string();
                            let b = read(&m).or_else(|_| read(&format!("{}_lod0.model", m.trim_end_matches(".model"))));
                            if let Ok(b) = b {
                                if let Ok(parts) = crate::prepared::mesh::parts(&b) {
                                    if parts.iter().any(|p| p.colors.is_some()) { painted.push(format!("L{li}R{ri} {m}")); }
                                }
                            }
                        }
                    }
                }
            }
            println!("{skill} {what}: {prog}: capsule renderers {caps:?}; painted meshes {painted:?}");
        }
    }
    /// Per ring missile and tick,
    /// the layer 1 mesh head (mesh model z = 0, the painted alpha maximum) against the layer 4 plane quad (native
    /// mode-5 extent: half-width = size, half-height = |Axis1| * size along Axis0), both in simulation space, under
    /// the live host motion of `step_at`. `GAP_SPEED` scales the owner speed (offset authored or motion-made).
    /// Also the layer 11 capsule inputs of the first live particles. CPU only.
    #[test]
    #[ignore = "reads the original container; CPU only"]
    fn flame_gap_measure() {
        let bytes = std::fs::read(repo().join(DIABLO_SOURCE).join(FLAME_KEY)).unwrap();
        let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
        let mul: f32 = std::env::var("GAP_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let list: Vec<usize> = std::env::var("GAP_RING").ok().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or(vec![0, 16, 40, 63]);
        let speed = classic_subtiles_per_frame(DIABFIRE_VEL) * 2.0 * CLASSIC_HZ * mul;
        let range_s = DIABFIRE_RANGE / CLASSIC_HZ;
        println!("speed {speed} world/s (x{mul}); floor = simulation y {} (anchor = caster + DIABFIRE_OFFSET)", -DIABFIRE_OFFSET[1]);
        let input = |inst: &EffectInstance, li: usize, p: usize, sem: u32| -> Option<[f32; 4]> {
            let pool = &inst.pools[li];
            let ec = pool.ext_count;
            let part = &pool.particles[p];
            let ext = &pool.ext[p * ec..(p + 1) * ec];
            plans[li].inputs.iter().filter(|i| i.renderer == 0 && i.semantic == sem).find_map(|inp| {
                let sl = inp.slot.filter(|x| (*x as usize) < ec);
                let src = d2r_particles::pvm::capture::source_identity_words(inp, part.source_identity);
                match (sl, inp.constant, src) { (Some(x), _, _) => Some(ext[x as usize].l), (None, Some(c), _) => Some(c), (None, None, Some(w)) => Some(w), _ => None }
            }).map(|w| w.map(f32::from_bits))
        };
        let live = |inst: &EffectInstance, li: usize| inst.pools[li].particles.iter().enumerate().filter(|(_, q)| !q.is_dead()).map(|(p, _)| p).collect::<Vec<_>>();
        for &i in &list {
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: root_word_policy(FLAME_KEY, i as u64) }, slot_rule: SlotRule::Native, effect_id: 1 + i as i32, missile_frames: Some((DIABFIRE_RANGE, CLASSIC_HZ)), native_axes: std::env::var("GAP_NATIVE_AXES").map_or(diabfire_native_axes(), |v| v == "1"), ..Default::default() };
            let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
            let d = ring_dir(i);
            let q = heading_quat(d);
            inst.set_owner_velocity(d.map(|c| c * speed));
            for k in 0..150usize {
                let s = (k as f32 / 60.0).min(range_s) * speed;
                let owner = d.map(|c| c * s);
                inst.set_owner_pose(owner, q);
                inst.tick_frame(1.0 / 60.0).unwrap();
                if ![6, 12, 24, 40, 60, 80, 110, 140].contains(&k) {
                    continue;
                }
                let (l1, l4, l11) = (live(&inst, 1), live(&inst, 4), live(&inst, 11));
                let (Some(&p1), Some(&p4)) = (l1.first(), l4.first()) else { println!("missile {i} tick {k}: L1 {} L4 {} live", l1.len(), l4.len()); continue };
                let pos1 = input(&inst, 1, p1, 0).unwrap();
                let sc1 = input(&inst, 1, p1, 1).unwrap();
                let rot1 = input(&inst, 1, p1, 14).unwrap();
                let pos4 = input(&inst, 4, p4, 0).unwrap();
                let size4 = input(&inst, 4, p4, 1).unwrap()[0];
                let ax4 = input(&inst, 4, p4, 5).unwrap();
                let half_h = (ax4[0] * ax4[0] + ax4[1] * ax4[1] + ax4[2] * ax4[2]).sqrt() * size4;
                let dv: [f32; 3] = std::array::from_fn(|j| pos4[j] - pos1[j]);
                let along = dv[0] * d[0] + dv[2] * d[2];
                let side = dv[0] * -d[2] + dv[2] * d[0];
                // mesh +Z (head end) after the particle rotation
                let [x, y, z, w] = rot1;
                let fwd = [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)];
                println!(
                    "missile {i} tick {k} owner {:?}: L1 head {:?} scale {:?} fwd {:?} | L4 centre {:?} size {size4} Axis1 {:?} quad y {:.3}..{:.3} | flame - head: along travel {along:.4} side {side:.4} up {:.4}; flame base above floor {:.3}; head above floor {:.3}",
                    owner.map(|c| (c * 1e3).round() / 1e3), &pos1[..3], &sc1[..3], fwd.map(|c| (c * 1e4).round() / 1e4), &pos4[..3], &ax4[..3], pos4[1] - half_h, pos4[1] + half_h, dv[1], pos4[1] - half_h + DIABFIRE_OFFSET[1], pos1[1] + DIABFIRE_OFFSET[1]
                );
                for &p in live(&inst, 2).iter().take(1) {
                    let row: Vec<String> = plans[2].inputs.iter().filter(|x| x.renderer == 0).map(|x| format!("sem{} {} {:?}", x.semantic, x.name, input(&inst, 2, p, x.semantic))).collect();
                    println!("    L2 particle {p}: {}", row.join("; "));
                }
                println!("    L4 Axis0(sem4) {:?}", input(&inst, 4, p4, 4));
                for &p in l11.iter().take(3) {
                    let row: Vec<String> = plans[11].inputs.iter().filter(|x| x.renderer == 0).map(|x| format!("sem{} {} {:?}", x.semantic, x.name, input(&inst, 11, p, x.semantic))).collect();
                    println!("    L11 particle {p} of {}: {}", l11.len(), row.join("; "));
                }
            }
        }
    }
}
