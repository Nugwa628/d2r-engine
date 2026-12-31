//! Dynamic exp orbs (904): the four original doomknight3 ambient orb programs spawned, moved, despawned and
//! colour-swapped from the authored exp-orb gameplay timeline (task 903, `S/orbs903/scene/timeline903.json`),
//! simulated natively (`d2r_particles::pvm::set`) and packaged per frame by the 862-builder port for the 887
//! draw path (`MapParticlesGpu`).
//!
//! Host policies (labelled):
//! - height: y = floor + 4.5 (897); floor = the flat y = 0 ground plane of the 878d gameplay camera rule (the
//!   streamed terrain is a y = 0 plane displaced on the GPU; CPU floor sampling UNRESOLVED).
//! - simulation space: each orb simulates around its spawn anchor (owner pose = position - anchor, identity
//!   rotation); the draw world matrix is translate(anchor). view.* = the host view in that space.
//! - owner velocity = finite difference of the timeline positions (dxformdt producer UNRESOLVED; the orb
//!   programs do not call it).
//! - colour change (`replaced` centre + new centre on the same frame): the replaced orb keeps drawing until
//!   the new program draws (every orb program draws from its second tick; first-tick root init has no kicks),
//!   so no frame is without an orb at that spot. Absorbed movers despawn on their event frame.
//! - seeds: native rule, root word = `set::root_word_policy(program, orb id)` (HOST POLICY, provider UNRESOLVED);
//!   CVI = timeline header `color_variant_index`. Live unholy orbs use the ordinary Oblivion Knight's selector.
//! - orb per-tier visual scale (live play path only; the 903/905 timelines draw at 1): the orbscale931 mechanism
//!   (branch orbscale931, user request 2026-11-15, never merged): world = scale(s) * translate(anchor), so every particle
//!   position, billboard size, the wrist mesh and its displacement scale by s about the anchor; owner pose and velocity are
//!   (world - anchor) / s and view.* sees the same camera at (eye - anchor) / s (orthonormal view). Program, source values,
//!   colour and exposure unchanged. OPEN DIFFERENCE: the soft distance is not scaled (931 scaled it through ParticleInstance /
//!   particle_gpu, other owners; root 2026-11-20: listed, no hook). Purple: [`PURPLE_SCALE`] AUTHORED (user 2026-11-20 17:01
//!   "Purple exp orb needs to be a bit bigger in scale", amount proposed by the lane, awaiting the user's choice),
//!   `D2R_ORB_PURPLE_SCALE=<factor>`; blue: `D2R_ORB_BLUE_SCALE=<factor>` (default 1; the 2026-11-15 request 0.75 is not the
//!   default, root 2026-11-20); green and orange 1.
use super::native_particles::NativeEffect;
use super::*;
use d2r_particles::pvm::runtime::ViewInput;
use d2r_particles::pvm::set::{InstanceSet, SpawnParams, root_word_policy};

const UNHOLY_HAND_PROGRAM: &str = "data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_unh.particles";
/// The original palette selector that the ordinary Oblivion Knight supplies to its hand effect.
const UNHOLY_HAND_COLOR_VARIANT: i32 = 2;

/// Original orb programs -> 904 bundles (package + soft on probe captures).
pub const ORB_BUNDLES: [(&str, &str); 4] = [
    ("data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_col.particles", "S/orbvm904/package-soft/bundles/fx-904col"),
    ("data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_fir.particles", "S/orbvm904/package-soft/bundles/fx-904fir"),
    ("data/hd/vfx/particles/character/enemy/doomknight3/vfx_doomknight3_ambient_pos.particles", "S/orbvm904/package-soft/bundles/fx-904pos"),
    (UNHOLY_HAND_PROGRAM, "S/orbvm904/package-soft/bundles/fx-904unh"),
];
/// Root of the original orb containers (`<root>/<key>`).
pub const ORB_SOURCE: &str = "artifacts/oblivion-knight-effects149/source";
pub const TIMELINE: &str = "S/orbs903/scene/timeline903.json";
/// Streamer serials of dynamic orbs (disjoint from placement serials).
pub const ORB_SERIAL_BASE: u64 = 1 << 40;
/// Frames a replaced orb may keep drawing while its replacement has not drawn yet.
const RETIRE_MAX: u32 = 4;

#[derive(Clone, Debug)]
pub struct TimelineOrb {
    pub id: u64,
    pub x: f32,
    pub z: f32,
    pub height: f32,
    pub program: String,
}
#[derive(Clone, Debug, Default)]
pub struct TimelineFrame {
    pub orbs: Vec<TimelineOrb>,
    /// `colour_change` (old centre -> new centre) of this frame.
    pub replaced: Vec<(u64, u64)>,
}
pub struct Timeline {
    pub frames: Vec<TimelineFrame>,
    pub color_variant: Option<i32>,
    pub sha256: String,
}
impl Timeline {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        let sha256 = hash(&bytes);
        let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(bad)?;
        need(v["header"]["schema"] == "d2r-exp-orbs-timeline903/v1", "timeline schema")?;
        let cvi = v["header"]["color_variant_index"].as_i64().map(|c| c as i32);
        let mut frames = Vec::new();
        for (k, f) in v["timeline"].as_array().ok_or_else(|| bad("timeline"))?.iter().enumerate() {
            need(f["frame"].as_u64() == Some(k as u64), "timeline frame order")?;
            let mut tf = TimelineFrame::default();
            for o in f["orbs"].as_array().ok_or_else(|| bad("orbs"))? {
                let num = |n: &str| o[n].as_f64().map(|x| x as f32).ok_or_else(|| bad(format!("orb {n}")));
                tf.orbs.push(TimelineOrb { id: o["id"].as_u64().ok_or_else(|| bad("orb id"))?, x: num("x")?, z: num("z")?, height: num("height_above_floor")?, program: o["program"].as_str().ok_or_else(|| bad("orb program"))?.to_owned() });
            }
            for e in f["events"].as_array().ok_or_else(|| bad("events"))? {
                if e["kind"] == "colour_change" {
                    tf.replaced.push((e["old_centre"].as_u64().ok_or_else(|| bad("old_centre"))?, e["new_centre"].as_u64().ok_or_else(|| bad("new_centre"))?));
                }
            }
            frames.push(tf);
        }
        Ok(Self { frames, color_variant: cvi.filter(|c| *c != 0), sha256 })
    }

    fn spawn_color_variant(&self, program: &str) -> Option<i32> {
        self.color_variant.or_else(|| {
            (self.frames.is_empty() && program == UNHOLY_HAND_PROGRAM).then_some(UNHOLY_HAND_COLOR_VARIANT)
        })
    }
}

/// 905: original soft-particle distance of every orb record, emitted from the source renderer data.
/// The 862 packager writes `source-soft11.d12` (`D2SOFT11` + f32 `SoftParticles.SoftnessDistance`) for quad
/// records only, but the original binder reads `SoftParticles.SoftnessDistance` for every renderer with
/// `SoftParticles` set (cornflakes `renderer_binder.cpp`, `softParticlesDistance`), and the restored mesh PS
/// (SOFT_PARTICLES=1, 149 precedent: mesh 1372 with the original softness) samples t38. Records that already
/// carry the packaged sidecar must match it byte for byte; the others (the wrist-mesh records) receive it.
/// Returns (record part, distance, emitted) per soft record.
pub fn soft_sidecars(repo: &Path, effect: &mut Arc<ParticleEffect>) -> Result<Vec<(u32, f32, bool)>> {
    soft_sidecars_at(&repo.join(ORB_SOURCE), effect)
}
/// `soft_sidecars` for programs under another original container root (1121 Diablo programs).
pub fn soft_sidecars_at(source_root: &Path, effect: &mut Arc<ParticleEffect>) -> Result<Vec<(u32, f32, bool)>> {
    let bytes = d2r_assets::gamefiles::read_under(source_root, &effect.key).map_err(|e| bad(format!("{}: {e}", effect.key)))?;
    let program = d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(bad)?;
    let meta: serde_json::Value = serde_json::from_slice(&super::pack::read_file(&effect.bundle.join("effect.json"))?).map_err(bad)?;
    let metas = meta["records"].as_array().ok_or_else(|| bad("records"))?;
    let e = Arc::get_mut(effect).ok_or_else(|| bad("orb effect shared before soft sidecars"))?;
    need(metas.len() == e.records.len(), "effect.json records == effect.d12 records")?;
    let mut out = Vec::new();
    for (rm, rec) in metas.iter().zip(e.records.iter_mut()) {
        let (li, ri) = (rm["layer"].as_u64().ok_or_else(|| bad("layer"))? as usize, rm["renderer"].as_u64().ok_or_else(|| bad("renderer"))?);
        let props = super::native_particles::renderer_properties(&program, li, ri)?;
        if rm["ribbon"] == true || props.get("SoftParticles").copied().unwrap_or(0) == 0 {
            continue;
        }
        let distance = f32::from_bits(*props.get("SoftParticles.SoftnessDistance").ok_or_else(|| bad("SoftParticles.SoftnessDistance absent"))?);
        need(distance.is_finite() && distance > 0.0, "original softness distance")?;
        let mut sidecar = b"D2SOFT11".to_vec();
        sidecar.extend_from_slice(&distance.to_le_bytes());
        let r = Arc::get_mut(rec).ok_or_else(|| bad("orb record shared before soft sidecars"))?;
        let emitted = match r.files.get("source-soft11.d12") {
            Some(packaged) => {
                need(packaged[..] == sidecar[..], "packaged source-soft11 equals the source renderer softness")?;
                false
            }
            None => {
                r.files.insert("source-soft11.d12".to_owned(), Arc::from(sidecar));
                true
            }
        };
        out.push((r.part, distance, emitted));
    }
    Ok(out)
}

/// orb: purple visual scale, AUTHORED (amount proposed by orb, awaiting the user's choice; sheet 1.00 | 1.15 | 1.30).
pub const PURPLE_SCALE: f32 = 1.15;
/// orb: blue visual scale default (1 = unchanged; orbscale931's 0.75 only through the env switch).
pub const BLUE_SCALE: f32 = 1.0;
pub const PURPLE_SCALE_ENV: &str = "D2R_ORB_PURPLE_SCALE";
pub const BLUE_SCALE_ENV: &str = "D2R_ORB_BLUE_SCALE";
/// AUTHORED accepted range of the env factors (outside: the default is kept and the start-up line says so).
pub const SCALE_RANGE: (f32, f32) = (0.25, 4.0);
/// orb: one tier's scale from its env factor (`value` = the variable, None = unset): (scale, source).
pub fn scale_from(name: &str, value: Option<&str>, default: f32) -> (f32, String) {
    match value {
        Some(v) => match v.trim().parse::<f32>() {
            Ok(x) if x.is_finite() && x >= SCALE_RANGE.0 && x <= SCALE_RANGE.1 => (x, format!("{name}={x}")),
            _ => (default, format!("{name}={v:?} refused (range {:?}), default", SCALE_RANGE)),
        },
        None => (default, "default".to_owned()),
    }
}
/// orb: (program, scale, source) per tier: env factor when set and in range, else the default.
pub fn tier_scales() -> Vec<(&'static str, f32, String)> {
    let env = |name: &str, default: f32| scale_from(name, std::env::var(name).ok().as_deref(), default);
    ORB_BUNDLES
        .iter()
        .map(|(k, _)| {
            let (s, why) = if k.ends_with("_unh.particles") {
                env(PURPLE_SCALE_ENV, PURPLE_SCALE)
            } else if k.ends_with("_col.particles") {
                env(BLUE_SCALE_ENV, BLUE_SCALE)
            } else {
                (1.0, "unchanged".to_owned())
            };
            (*k, s, why)
        })
        .collect()
}

/// One live orb instance.
#[derive(Clone, Debug)]
pub struct Orb {
    pub id: u64,
    pub handle: u64,
    pub key: String,
    pub anchor: [f32; 3],
    pub position: [f32; 3],
    /// orb (931 mechanism): uniform visual scale, fixed at spawn (1 = the original size).
    pub scale: f32,
    /// Replaced orb kept until its replacement draws: (replacement id, frames retired).
    pub retiring: Option<(u64, u32)>,
}
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct OrbReport {
    pub timeline_sha256: String,
    pub frames: u64,
    pub spawned: u64,
    pub despawned: u64,
    pub colour_swaps: u64,
    pub retire_frames: u64,
    pub max_live: usize,
    pub frames_with_missing_orb: u64,
    pub tick_ms_total: f64,
    pub tick_ms_max_frame: f64,
    pub package_ms_total: f64,
    pub errors: Vec<String>,
    pub policies: Vec<String>,
}
pub struct Orbs {
    pub effects: BTreeMap<String, Arc<NativeEffect>>,
    pub timeline: Timeline,
    pub set: InstanceSet,
    pub orbs: Vec<Orb>,
    /// Packaged frames of every live orb handle (this frame): `(record_index, ParticleFrame)`.
    pub frames: BTreeMap<u64, Vec<(usize, ParticleFrame)>>,
    /// Next timeline frame (loops at the end).
    pub cursor: usize,
    playback_start: Option<(f64, u64)>,
    pub report: OrbReport,
    /// orb: visual scale per program (live play path; empty = every orb at 1).
    pub scales: BTreeMap<String, f32>,
}
pub fn floor_y(_x: f32, _z: f32) -> f32 {
    0.0
}
impl Orb {
    /// orb (931): draw world = scale(s) * translate(anchor) (row vectors: scale about the anchor, then place).
    /// s = 1: exactly translate(anchor), the former path.
    pub fn world(&self) -> M4 {
        if self.scale == 1.0 {
            return translate(self.anchor);
        }
        mat(&scale([self.scale; 3]), &translate(self.anchor))
    }
    /// orb (931): owner pose of world position `pos` in the scaled simulation space.
    pub fn local(&self, pos: [f32; 3]) -> [f32; 3] {
        if self.scale == 1.0 {
            return std::array::from_fn(|i| pos[i] - self.anchor[i]);
        }
        std::array::from_fn(|i| (pos[i] - self.anchor[i]) / self.scale)
    }
    /// orb (931): host view in the scaled simulation space, kept orthonormal (camera at (eye - anchor) / s).
    pub fn sim_view(&self, view: &M4) -> M4 {
        if self.scale == 1.0 {
            return mat(&translate(self.anchor), view);
        }
        mat(&mat(&self.world(), view), &scale([1.0 / self.scale; 3]))
    }
}
impl Orbs {
    /// Bind the four orb programs (catalogue must hold the ORB_BUNDLES effects).
    pub fn new(repo: &Path, catalogue: &Catalogue, timeline: Timeline) -> Result<Self> {
        let mut effects = BTreeMap::new();
        for (k, _) in ORB_BUNDLES {
            let e = catalogue.effects.get(k).ok_or_else(|| bad(format!("orb effect {k} not in catalogue")))?;
            effects.insert(k.to_owned(), Arc::new(NativeEffect::load(&repo.join(ORB_SOURCE), e.clone())?));
        }
        let report = OrbReport {
            timeline_sha256: timeline.sha256.clone(),
            policies: vec![
                "y = flat floor 0 + height_above_floor 4.5 (878d flat-ground rule; CPU floor sampling UNRESOLVED)".into(),
                "orb simulates around its spawn anchor; draw world = translate(anchor); view.* = host view in that space".into(),
                "colour change: replaced orb draws until the new program draws (first draw on its 2nd tick)".into(),
                "native seed rule, root word FNV-1a32(program#orb id) HOST POLICY; CVI from timeline or the original normal Oblivion Knight selector 2 for the live unholy hand".into(),
            ],
            ..Default::default()
        };
        // orb: per-tier scale on the live play path (empty timeline = attach_live_orbs); recorded timelines at 1.
        let mut scales = BTreeMap::new();
        if timeline.frames.is_empty() {
            let t = tier_scales();
            println!(
                "906 orb orb scale: {} (purple AUTHORED {PURPLE_SCALE}, amount proposed by the lane, awaiting the user's choice; 931 mechanism; soft distance not scaled)",
                t.iter().map(|(k, s, why)| format!("{} {s} ({why})", k.rsplit('_').next().unwrap_or(k).trim_end_matches(".particles"))).collect::<Vec<_>>().join(", ")
            );
            scales = t.into_iter().filter(|(_, s, _)| *s != 1.0).map(|(k, s, _)| (k.to_owned(), s)).collect();
        }
        Ok(Self { effects, timeline, set: InstanceSet::default(), orbs: Vec::new(), frames: BTreeMap::new(), cursor: 0, playback_start: None, report, scales })
    }
    fn params(&self, key: &str, id: u64, velocity: [f32; 3]) -> SpawnParams {
        SpawnParams { root_word: root_word_policy(key, id), t: [0.0; 3], q: [0.0, 0.0, 0.0, 1.0], velocity, color_variant: self.timeline.spawn_color_variant(key), allow_reference_stubs: true }
    }
    /// A recording starts with frame zero at its first active timestamp.
    /// Additional views of that timestamp reuse the last simulated frame.
    pub(super) fn advance_recording(&mut self, now: f64, running: bool, view: &M4) -> Result<()> {
        if self.timeline.frames.is_empty() {
            return Ok(());
        }
        if !running {
            self.playback_start = None;
            return Ok(());
        }
        let (start, initial) = *self.playback_start.get_or_insert((now, self.report.frames));
        let target = initial + super::placement_frame(now, start) as u64 + 1;
        while self.report.frames < target {
            self.step(view)?;
        }
        Ok(())
    }

    /// Advance one timeline frame (spawn / move / despawn / swap, simulate one 60 Hz tick, package).
    /// `view` = host row-vector world->view matrix of this frame.
    pub fn step(&mut self, view: &M4) -> Result<()> {
        let n = self.timeline.frames.len();
        need(n > 0, "empty timeline")?;
        if self.cursor >= n {
            // loop: restart the authored scene from an empty field
            for o in std::mem::take(&mut self.orbs) {
                self.set.despawn(o.handle);
                self.report.despawned += 1;
            }
            self.cursor = 0;
        }
        let tf = self.timeline.frames[self.cursor].clone();
        self.cursor += 1;
        self.step_frame(view, &tf)
    }

    /// arrow live mode: advance with one frame produced this tick by the running
    /// `d2r_game::exp_orbs` simulation (same schema as a timeline frame).
    pub fn step_frame(&mut self, view: &M4, tf: &TimelineFrame) -> Result<()> {
        self.report.frames += 1;
        let cur: BTreeMap<u64, &TimelineOrb> = tf.orbs.iter().map(|o| (o.id, o)).collect();
        let replaced: BTreeMap<u64, u64> = tf.replaced.iter().copied().collect();
        // despawn / retire
        let mut keep = Vec::new();
        for mut o in std::mem::take(&mut self.orbs) {
            if o.retiring.is_some() || cur.contains_key(&o.id) {
                keep.push(o);
                continue;
            }
            if let Some(&new_id) = replaced.get(&o.id) {
                o.retiring = Some((new_id, 0));
                self.report.colour_swaps += 1;
                keep.push(o);
            } else {
                self.set.despawn(o.handle);
                self.report.despawned += 1;
            }
        }
        self.orbs = keep;
        // spawn / move
        for t in tf.orbs.iter() {
            let pos = [t.x, floor_y(t.x, t.z) + t.height, t.z];
            if let Some(o) = self.orbs.iter_mut().find(|o| o.id == t.id && o.retiring.is_none()) {
                let v = if o.scale == 1.0 { std::array::from_fn(|i| (pos[i] - o.position[i]) * 60.0) } else { std::array::from_fn(|i| (pos[i] - o.position[i]) * 60.0 / o.scale) };
                o.position = pos;
                let local = o.local(pos);
                self.set.set_pose(o.handle, local, [0.0, 0.0, 0.0, 1.0], v);
                continue;
            }
            let program = self.effects.get(&t.program).ok_or_else(|| bad(format!("timeline program {} not bound", t.program)))?.program.clone();
            let hitch_span = d2r_assets::hitch::span(format!("orbs spawn {}", t.program));
            let handle = self.set.spawn(&t.program, program, &self.params(&t.program, t.id, [0.0; 3])).map_err(|e| bad(e.0))?;
            drop(hitch_span);
            let scale = self.scales.get(&t.program).copied().unwrap_or(1.0);
            self.orbs.push(Orb { id: t.id, handle, key: t.program.clone(), anchor: pos, position: pos, scale, retiring: None });
            self.report.spawned += 1;
        }
        // camera in each orb's simulation space: p_world = p * s + anchor (orb; s = 1: p + anchor)
        for o in &self.orbs {
            self.set.set_view_for(o.handle, ViewInput { view: o.sim_view(view) });
        }
        let t0 = std::time::Instant::now();
        let _h = d2r_assets::hitch::span("orbs advance + package");
        for (h, e) in super::orbpar::advance(&mut self.set, 1.0 / 60.0) { // bundles HOOK cut 7: ticks on the worker pool (same results)
            self.report.errors.push(format!("orb handle {h}: {}", e.0));
            self.orbs.retain(|o| o.handle != h);
        }
        let tick = t0.elapsed().as_secs_f64() * 1e3;
        self.report.tick_ms_total += tick;
        self.report.tick_ms_max_frame = self.report.tick_ms_max_frame.max(tick);
        let t1 = std::time::Instant::now();
        self.frames.clear();
        // bundles HOOK cut 7: packaging on the worker pool, inserted in orb order up to the first error.
        let jobs: Vec<_> = self.orbs.iter().map(|o| (o.handle, self.set.get(o.handle), &*self.effects[&o.key])).collect();
        if let Some(packaged) = super::orbpar::package(&jobs) {
            for (h, r) in packaged {
                self.frames.insert(h, r?);
            }
        } else {
            for o in &self.orbs {
                let inst = self.set.get(o.handle).ok_or_else(|| bad("orb instance"))?;
                self.frames.insert(o.handle, self.effects[&o.key].frames_indexed(inst)?);
            }
        }
        self.report.package_ms_total += t1.elapsed().as_secs_f64() * 1e3;
        // retire replaced orbs once their replacement draws (bounded)
        for o in &mut self.orbs {
            if let Some((_, k)) = o.retiring.as_mut() {
                *k += 1;
                self.report.retire_frames += 1;
            }
        }
        self.finish_retire()?;
        let draws = |h: u64| self.frames.get(&h).is_some_and(|fr| fr.iter().any(|(_, f)| f.sample[304..308] != [0; 4]));
        // every timeline orb must draw this frame, unless it was spawned on this frame and nothing it replaces
        // is still drawing (initial drops show from their 2nd tick)
        let mut missing = false;
        for t in &tf.orbs {
            let o = self.orbs.iter().find(|o| o.id == t.id && o.retiring.is_none());
            let drawn = o.is_some_and(|o| draws(o.handle));
            let covered = self.orbs.iter().any(|r| r.retiring.is_some_and(|(n, _)| n == t.id) && draws(r.handle));
            let fresh = self.set.get(o.map(|o| o.handle).unwrap_or(0)).is_some_and(|i| i.frame <= 1);
            if !drawn && !covered && !(fresh && !tf.replaced.iter().any(|(_, n)| *n == t.id)) {
                missing = true;
            }
        }
        if missing {
            self.report.frames_with_missing_orb += 1;
        }
        self.report.max_live = self.report.max_live.max(self.orbs.len());
        Ok(())
    }
    fn orbs_handle(&self, id: u64) -> Option<u64> {
        self.orbs.iter().find(|o| o.id == id && o.retiring.is_none()).map(|o| o.handle)
    }
    fn finish_retire(&mut self) -> Result<()> {
        let mut gone = Vec::new();
        for o in &self.orbs {
            let Some((new_id, k)) = o.retiring else { continue };
            let replacement_draws = self.orbs_handle(new_id).and_then(|h| self.frames.get(&h)).is_some_and(|fr| fr.iter().any(|(_, f)| f.sample[304..308] != [0; 4]));
            if k > RETIRE_MAX || replacement_draws {
                gone.push(o.handle);
            }
        }
        for h in gone {
            self.set.despawn(h);
            self.frames.remove(&h);
            self.orbs.retain(|o| o.handle != h);
            self.report.despawned += 1;
        }
        Ok(())
    }
    /// Streamer instances and draws of this frame (world = translate(anchor)).
    pub fn draws(&self, catalogue: &Catalogue) -> Vec<(ParticleInstance, Vec<(usize, ParticleFrame)>)> {
        let mut out = Vec::new();
        for o in &self.orbs {
            let Some(frames) = self.frames.get(&o.handle) else { continue };
            let effect = &catalogue.effects[&o.key];
            let world = o.world();
            // cull box: recording bounds around the anchor and around the current owner position (orb: scaled)
            let a = transform_bounds(&effect.bounds, &world);
            let b = transform_bounds(&effect.bounds, &Orb { anchor: o.position, ..o.clone() }.world());
            let world_bounds = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2]), a[3].max(b[3]), a[4].max(b[4]), a[5].max(b[5])];
            let inst = ParticleInstance { serial: ORB_SERIAL_BASE + o.handle, window: (0, 0), key: o.key.clone(), world, spawned: 0.0, entity_id: o.id, source: format!("exp-orb #{} (timeline)", o.id), owner: None, world_bounds };
            let recs = frames.iter().filter(|(_, f)| f.sample[304..308] != [0; 4]).cloned().collect();
            out.push((inst, recs));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_unholy_hand_uses_the_original_owner_variant() {
        let mut timeline = Timeline { frames: Vec::new(), color_variant: None, sha256: String::new() };
        assert_eq!(timeline.spawn_color_variant(UNHOLY_HAND_PROGRAM), Some(2));
        for (program, _) in &ORB_BUNDLES[..3] {
            assert_eq!(timeline.spawn_color_variant(program), None);
        }
        timeline.color_variant = Some(0);
        assert_eq!(timeline.spawn_color_variant(UNHOLY_HAND_PROGRAM), Some(0));
        timeline.frames.push(TimelineFrame::default());
        timeline.color_variant = None;
        assert_eq!(timeline.spawn_color_variant(UNHOLY_HAND_PROGRAM), None);
        timeline.color_variant = Some(11);
        assert_eq!(timeline.spawn_color_variant(UNHOLY_HAND_PROGRAM), Some(11));
    }
    use d2r_particles::pvm::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule};
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn catalogue() -> Catalogue {
        let keys = ORB_BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        Catalogue::load_with(&repo(), &keys, false).unwrap()
    }
    /// Native orb simulation -> 862-builder port == the probe-packaged bundle bytes (package + soft on
    /// the static probe captures: reference seed, probe slot rule, default CVI), every record (quads, atlas,
    /// the wrist mesh with per-frame vertex displacement), 600 frames: sample + every per-frame sidecar.
    /// 905: every soft orb record carries the source renderer softness after catalogue load; the wrist-mesh
    /// records (no packaged sidecar) receive D2SOFT11 + SoftnessDistance from the original container, the quad
    /// records' packaged sidecars equal it. Every record whose PS samples t38 then has a softness.
    #[test]
    #[ignore = "reads the 904 orb bundles and the original orb containers; CPU only"]
    fn orb_soft_sidecars() {
        let catalogue = catalogue();
        let mut mesh = 0;
        for (k, e) in &catalogue.effects {
            let mut fresh = ParticleEffect::load(k, &repo().join(ORB_BUNDLES.iter().find(|(f, _)| f == k).unwrap().1), &repo()).unwrap();
            let rows = soft_sidecars(&repo(), &mut fresh).unwrap();
            eprintln!("905 soft {}: {rows:?}", k.rsplit('/').next().unwrap());
            for (r, rec) in e.records.iter().enumerate() {
                if rec.files.contains_key("vertex-displacement.d12") {
                    mesh += 1;
                    let s = rec.files.get("source-soft11.d12").expect("wrist-mesh record softness");
                    let mut want = b"D2SOFT11".to_vec();
                    want.extend_from_slice(&rows.iter().find(|x| x.0 == rec.part).unwrap().1.to_le_bytes());
                    assert_eq!(&s[..], &want[..], "{k} record {r}");
                }
            }
        }
        assert_eq!(mesh, ORB_BUNDLES.len());
        let (pairs, of_record, _) = super::super::particle_gpu::prepare_pairs(&catalogue, &repo()).unwrap();
        for ((k, r), i) in &of_record {
            let uses_t38 = pairs[*i].prepared.fragment.binding_layout().unwrap().resources.iter().any(|b| b.register == 38);
            assert!(!uses_t38 || catalogue.effects[k].records[*r].soft_distance().is_some(), "{k} record {r}: t38 without softness");
        }
    }
    #[test]
    #[ignore = "reads the 904 orb bundles and the original orb containers; CPU only"]
    fn orb_packaging_matches_probe() {
        let catalogue = catalogue();
        for (k, _) in ORB_BUNDLES {
            let effect = catalogue.effects[k].clone();
            let ne = NativeEffect::load(&repo().join(ORB_SOURCE), effect.clone()).unwrap();
            let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
            let mut inst = EffectInstance::new(ne.program.clone(), cfg).unwrap();
            let n = effect.records[0].frames;
            assert_eq!(n, 600);
            let mut mesh = 0;
            for f in 0..n {
                inst.tick_frame(1.0 / 60.0).unwrap();
                let frames = ne.frames(&inst).unwrap();
                for (rec, fr) in effect.records.iter().zip(&frames) {
                    let old = rec.store.frame(f).unwrap();
                    assert_eq!(&old.sample[..], &fr.sample[..], "{k} part {} frame {f} sample", rec.part);
                    assert_eq!(old.side.len(), fr.side.len(), "{k} part {} sidecar set", rec.part);
                    for (name, b) in &fr.side {
                        assert_eq!(old.side.get(name), Some(b), "{k} part {} frame {f} {name}", rec.part);
                    }
                    if f == 0 && fr.side.contains_key("vertex-displacement.d12") {
                        mesh += 1;
                    }
                }
            }
            assert_eq!(mesh, 1, "{k}: one wrist-mesh displacement record");
        }
    }
    /// Orb shader pairs through the controlled preparation of the 887 draw path (CPU). 909: the wrist-mesh pair
    /// (vertex-displacement VS 3059305c / soft mesh PS e12ace22) prepares and links (its four precise integer VS
    /// `iadd` controls are restored from the payload's R2 record), so no orb record is withheld.
    #[test]
    #[ignore = "reads the 904 orb bundles; CPU only"]
    fn orb_pairs_prepare() {
        let catalogue = catalogue();
        let (pairs, of_record, receipt) = super::super::particle_gpu::prepare_pairs(&catalogue, &repo()).unwrap();
        let withheld: Vec<&serde_json::Value> = receipt["pairs"].as_array().unwrap().iter().filter(|r| r["withheld"] == true).collect();
        eprintln!("904 orb pairs: {} prepared, withheld {:?}", pairs.len(), withheld.iter().map(|r| (r["effect"].as_str().unwrap().rsplit('/').next().unwrap().to_owned(), r["part"].as_u64().unwrap())).collect::<Vec<_>>());
        let total: usize = catalogue.effects.values().map(|e| e.records.len()).sum();
        assert_eq!(of_record.len() + withheld.len(), total);
        assert!(withheld.is_empty(), "withheld orb records: {withheld:?}");
        let mesh: Vec<_> = of_record.iter().filter(|((k, r), _)| catalogue.effects[k].records[*r].files.contains_key("vertex-displacement.d12")).collect();
        assert_eq!(mesh.len(), ORB_BUNDLES.len(), "one prepared wrist-mesh record per orb");
        for (_, i) in mesh {
            assert_eq!((&pairs[*i].vs.identity().dxbc_sha256[..8], &pairs[*i].ps.identity().dxbc_sha256[..8]), ("3059305c", "e12ace22"));
        }
        // Every orb draw of the timeline (wrist mesh included) has a prepared pair, so `MapParticlesGpu`
        // builds a GPU record for it (no withheld draws).
        let catalogue = Arc::new(catalogue);
        let mut s = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
        s.attach_orbs(&repo(), &repo().join(TIMELINE)).unwrap();
        let view = mat(&translate([-2340.0, -4.5, -231.0]), &scale([0.01, 0.01, 0.01]));
        let projection = translate([0.0, 0.0, 0.5]);
        let (mut draws_total, mut mesh_draws) = (0, 0);
        for f in 0..s.orbs.as_ref().unwrap().timeline.frames.len() {
            let mut st = ParticleFrameStats::default();
            s.sync(&BTreeSet::new(), f as f64 / 60.0, &mut st);
            for d in s.select(f as f64 / 60.0, &view, &projection, &mut st) {
                let key = s.instances[&d.instance].key.clone();
                assert!(of_record.contains_key(&(key.clone(), d.record)), "frame {f}: draw without a prepared pair");
                mesh_draws += catalogue.effects[&key].records[d.record].files.contains_key("vertex-displacement.d12") as usize;
                draws_total += 1;
            }
        }
        eprintln!("904/909 orb draws {draws_total}, wrist-mesh draws {mesh_draws}");
        assert!(mesh_draws > 0);
    }
    /// Streamer integration (CPU): orbs through `ParticleStreamer::select` for the whole timeline; every draw
    /// references a live streamer instance, orb draws are live frames only (never recordings), the orb
    /// instance set equals the live orbs, and draws happen.
    #[test]
    #[ignore = "reads the 903 timeline, orb bundles and containers; CPU only"]
    fn orb_streamer_select() {
        let catalogue = Arc::new(catalogue());
        let mut s = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
        s.attach_orbs(&repo(), &repo().join(TIMELINE)).unwrap();
        let view = mat(&translate([-2340.0, -4.5, -231.0]), &scale([0.01, 0.01, 0.01]));
        let projection = translate([0.0, 0.0, 0.5]);
        let n = s.orbs.as_ref().unwrap().timeline.frames.len();
        let mut draws_total = 0;
        for f in 0..n + 30 {
            let mut st = ParticleFrameStats::default();
            s.sync(&BTreeSet::new(), f as f64 / 60.0, &mut st);
            let draws = s.select(f as f64 / 60.0, &view, &projection, &mut st);
            let repeated = s.select(f as f64 / 60.0, &view, &projection, &mut ParticleFrameStats::default());
            assert_eq!(s.orbs_report().frames, (f + 1) as u64);
            assert_eq!(draws.len(), repeated.len());
            for d in &draws {
                assert!(s.instances.contains_key(&d.instance), "frame {f}: draw of a missing instance");
                assert!(d.instance >= ORB_SERIAL_BASE && d.data.is_some(), "frame {f}: orb draw from a recording");
            }
            let live: BTreeSet<u64> = s.orbs.as_ref().unwrap().orbs.iter().map(|o| ORB_SERIAL_BASE + o.handle).collect();
            let inst: BTreeSet<u64> = s.instances.keys().copied().collect();
            assert_eq!(live, inst, "frame {f}: streamer orb instances");
            draws_total += draws.len();
        }
        assert!(draws_total > 0);
        assert!(s.orbs_report().errors.is_empty(), "{:?}", s.orbs_report().errors);
    }
    /// The authored timeline end to end: every orb id gets an instance, colour swaps never leave a frame
    /// without an orb, live count matches the timeline, cost reported.
    #[test]
    #[ignore = "reads the 903 timeline, orb bundles and containers; CPU only"]
    fn orb_timeline_lifecycle() {
        let catalogue = catalogue();
        let tl = Timeline::load(&repo().join(TIMELINE)).unwrap();
        let frames = tl.frames.len();
        let mut orbs = Orbs::new(&repo(), &catalogue, tl).unwrap();
        let view = ident();
        let mut max_live_timeline = 0;
        for f in 0..frames {
            orbs.step(&view).unwrap();
            let tf = &orbs.timeline.frames[f];
            max_live_timeline = max_live_timeline.max(tf.orbs.len());
            for t in &tf.orbs {
                assert!(orbs.orbs.iter().any(|o| o.id == t.id && o.retiring.is_none()), "frame {f}: orb {} without instance", t.id);
            }
            let live = orbs.orbs.iter().filter(|o| o.retiring.is_none()).count();
            assert_eq!(live, tf.orbs.len(), "frame {f}: live orbs");
        }
        let r = &orbs.report;
        eprintln!("{}", serde_json::to_string_pretty(r).unwrap());
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.frames_with_missing_orb, 0);
        assert_eq!(r.colour_swaps, 4);
        assert!(r.max_live >= max_live_timeline);
    }
    /// orb CPU (931 mechanism): world = scale(s) * translate(anchor) maps the owner pose back to the live position,
    /// the simulation view stays orthonormal with the camera at (eye - anchor) / s, the scaled draw equals the
    /// unscaled draw of the point scaled by s about the anchor, and s = 1 is the former path bit for bit.
    #[test]
    fn orb_visual_scale() {
        let o = Orb { id: 1, handle: 1, key: String::new(), anchor: [2340.0, 4.5, 236.0], position: [2346.0, 4.5, 232.0], scale: PURPLE_SCALE, retiring: None };
        let apply = |m: &M4, p: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| p[0] * m[c] + p[1] * m[4 + c] + p[2] * m[8 + c] + m[12 + c]) };
        let world = o.world();
        let back = apply(&world, o.local(o.position));
        for i in 0..3 {
            assert!((back[i] - o.position[i]).abs() < 1e-3, "owner pose round trip {back:?}");
        }
        let q = [0.2f32, 0.3, 0.1, (1.0f32 - 0.14).sqrt()];
        let view = mat(&translate([-2340.0, -4.5, -231.0]), &rotation(q));
        let sv = o.sim_view(&view);
        for r in 0..3 {
            let n: f32 = (0..3).map(|c| sv[r * 4 + c] * sv[r * 4 + c]).sum();
            assert!((n - 1.0).abs() < 1e-4, "sim view row {r} not unit: {n}");
        }
        let eye = ViewInput { view }.camera().0;
        let sim_eye = ViewInput { view: sv }.camera().0;
        for i in 0..3 {
            assert!((sim_eye[i] - (eye[i] - o.anchor[i]) / o.scale).abs() < 1e-2, "sim eye {sim_eye:?} vs eye {eye:?}");
        }
        let p = [1.0f32, 2.0, -3.0];
        let scaled = apply(&mat(&world, &view), p);
        let unscaled = apply(&mat(&translate(o.anchor), &view), p.map(|x| x * o.scale));
        for i in 0..3 {
            assert!((scaled[i] - unscaled[i]).abs() < 1e-3, "{scaled:?} vs {unscaled:?}");
        }
        // s = 1: exactly the former matrices and pose
        let one = Orb { scale: 1.0, ..o.clone() };
        assert_eq!(one.world(), translate(o.anchor));
        assert_eq!(one.sim_view(&view), mat(&translate(o.anchor), &view));
        assert_eq!(one.local(o.position), std::array::from_fn::<f32, 3, _>(|i| o.position[i] - o.anchor[i]));
        // env factors: in range taken, else the default (AUTHORED range)
        assert_eq!(scale_from(PURPLE_SCALE_ENV, None, PURPLE_SCALE).0, 1.15);
        assert_eq!(scale_from(PURPLE_SCALE_ENV, Some("1.3"), PURPLE_SCALE).0, 1.3);
        assert_eq!(scale_from(BLUE_SCALE_ENV, Some(" 0.75 "), BLUE_SCALE).0, 0.75);
        assert_eq!(scale_from(BLUE_SCALE_ENV, None, BLUE_SCALE).0, 1.0);
        for bad in ["0", "-1", "nan", "inf", "9", "x"] {
            assert_eq!(scale_from(PURPLE_SCALE_ENV, Some(bad), PURPLE_SCALE).0, PURPLE_SCALE, "{bad}");
        }
        // tiers: purple and blue switchable, green and orange always 1
        let t = tier_scales();
        assert_eq!(t.len(), 4);
        assert!(t.iter().filter(|(k, _, _)| k.ends_with("_fir.particles") || k.ends_with("_pos.particles")).all(|(_, s, _)| *s == 1.0));
    }
}
