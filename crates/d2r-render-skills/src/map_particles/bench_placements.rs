//! Frame-bench only. Set D2R_BENCH_PARTICLE_TRACE to a fresh JSONL path.
//! Sync rows track placement lifetimes, including windows known before terrain
//! binding and windows bound before placements arrive. Selection rows hash the
//! ordered CPU inputs before host filtering, export, batching or GPU recording.
//! No recorded frame is demand-loaded for the trace.
use super::{ParticleDraw, ParticleInstance, M4, VfxPlacement, WindowKey, live_particles, native_particles, experience_orbs, placement_frame, visible};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;

const ENV: &str = "D2R_BENCH_PARTICLE_TRACE";
const LAST: u64 = 491;
const MAX_BYTES: usize = 32 * 1024 * 1024;

fn detail(host: u64) -> bool {
    matches!(host, 400..=412 | 488..=LAST)
}

fn requested(path: &OsStr, verb: Option<&OsStr>) -> bool {
    !path.is_empty() && path != "0" && verb == Some(OsStr::new("frame-bench"))
}

pub(super) struct Trace {
    path: PathBuf,
    file: Option<File>,
    remaining: usize,
    history: History,
}

impl Trace {
    pub(super) fn requested() -> Option<Box<Self>> {
        let path = std::env::var_os(ENV)?;
        requested(&path, std::env::args_os().nth(1).as_deref()).then(|| {
            Box::new(Self {
                path: path.into(),
                file: None,
                remaining: MAX_BYTES,
                history: History::default(),
            })
        })
    }

    fn stop(&mut self, host: u64, error: impl std::fmt::Display) {
        eprintln!("{ENV} stopped at host {host} ({}): {error}", self.path.display());
        self.remaining = 0;
        self.file = None;
    }

    fn write(&mut self, host: u64, row: Value) {
        let result = (|| -> io::Result<()> {
            let mut bytes = serde_json::to_vec(&row)?;
            bytes.push(b'\n');
            self.remaining = self
                .remaining
                .checked_sub(bytes.len())
                .ok_or_else(|| io::Error::other("byte limit"))?;
            let file = match &mut self.file {
                Some(file) => file,
                None => self.file.insert(File::create_new(&self.path)?),
            };
            file.write_all(&bytes)
        })();
        if let Err(e) = result {
            self.stop(host, e);
        }
    }

    #[cold]
    pub(super) fn sync(
        &mut self,
        host: u64,
        now: f64,
        known: &BTreeMap<WindowKey, Vec<VfxPlacement>>,
        bound: &BTreeMap<WindowKey, Vec<u64>>,
        instances: &BTreeMap<u64, ParticleInstance>,
    ) {
        if self.remaining == 0 || !(1..=LAST).contains(&host) {
            return;
        }
        if host != self.history.host + 1 {
            return self.stop(host, "expected consecutive host syncs starting at 1");
        }
        if known.len() > 1024 || bound.len() > 1024 || instances.len() > 4096 {
            return self.stop(host, "window or instance limit");
        }
        let row = self.history.sync(host, now, known, bound, instances);
        self.write(host, row);
    }

    #[cold]
    pub(super) fn selected(
        &mut self,
        host: u64,
        now: f64,
        instances: &BTreeMap<u64, ParticleInstance>,
        native: Option<&native_particles::NativeSet>,
        camera: (&M4, &M4),
        draws: &[ParticleDraw],
    ) {
        if self.remaining == 0 || !detail(host) {
            return;
        }
        if host != self.history.host || instances.len() > 4096 || draws.len() > 16384 {
            return self.stop(host, "missing sync or selection limit");
        }
        let row = self.history.selection(now, instances, native, camera, draws);
        self.write(host, row);
        if host == LAST {
            self.file = None;
            self.remaining = 0;
        }
    }
}

// The logical identity excludes the admission serial and time. A preset can
// repeat the same entity in one window. Include all transform bits and report
// the placement slot separately to disambiguate exact duplicates.
fn key(i: &ParticleInstance) -> Value {
    json!({
        "window": i.window, "id": format!("{:016x}", i.entity_id),
        "source": i.source, "effect": i.key,
        "world_sha256": d2r_shader::sha256(i.world.map(f32::to_le_bytes).as_flattened()),
    })
}

fn clock(seconds: f64) -> Value {
    json!({"seconds": seconds, "bits": format!("{:016x}", seconds.to_bits()), "tick": placement_frame(seconds, 0.)})
}

#[derive(Default)]
struct Window {
    first_known: Option<u64>,
    first_bound: Option<u64>,
    misses_before_bind: u64,
}

#[derive(Default)]
struct History {
    host: u64,
    windows: BTreeMap<WindowKey, Window>,
    // Local joins only. Serials are monotonically allocated by this streamer.
    active: BTreeMap<u64, u64>,
}

impl History {
    fn sync(
        &mut self,
        host: u64,
        now: f64,
        known: &BTreeMap<WindowKey, Vec<VfxPlacement>>,
        bound: &BTreeMap<WindowKey, Vec<u64>>,
        instances: &BTreeMap<u64, ParticleInstance>,
    ) -> Value {
        self.host = host;
        let mut windows = Vec::new();
        let mut births = Vec::new();
        let mut missing = Vec::new();
        let mut previous = std::mem::take(&mut self.active);
        for w in known.keys().chain(bound.keys()).copied().collect::<BTreeSet<_>>() {
            let state = self.windows.entry(w).or_default();
            let declared = known.get(&w).map(Vec::len);
            let resident = bound.get(&w);
            if declared.is_some() {
                state.first_known.get_or_insert(host);
            }
            if let Some(serials) = resident {
                state.first_bound.get_or_insert(host);
                for (slot, &serial) in serials.iter().enumerate() {
                    let Some(i) = instances.get(&serial) else {
                        missing.push(serial);
                        continue;
                    };
                    let birth = previous.remove(&serial).unwrap_or_else(|| {
                        births.push(
                            json!({"serial": serial, "key": key(i), "slot": slot, "birth": clock(i.spawned),
                             "seed": live_particles::PlacementSeed::word(i)}),
                        );
                        host
                    });
                    self.active.insert(serial, birth);
                }
            } else if state.first_bound.is_none() {
                // Only count a miss when placements were actually known at sync.
                state.misses_before_bind += 1;
            }
            windows.push(json!({"window": w, "declared": declared, "bound_count": resident.map(Vec::len),
                 "first_known": state.first_known, "first_bound": state.first_bound, "misses_before_bind": state.misses_before_bind}));
        }
        // Includes removals by remove_window/set_window/move_placements
        // since the previous sync. The timestamp is the observation at sync.
        json!({"phase": "sync", "host": host, "now": clock(now), "windows": windows,
             "births": births, "removed_serials": previous.into_keys().collect::<Vec<_>>(), "missing_serials": missing})
    }

    fn selection(
        &self,
        now: f64,
        instances: &BTreeMap<u64, ParticleInstance>,
        native: Option<&native_particles::NativeSet>,
        (view, projection): (&M4, &M4),
        draws: &[ParticleDraw],
    ) -> Value {
        let mut grouped = BTreeMap::<u64, Vec<_>>::new();
        for (order, draw) in draws.iter().enumerate() {
            grouped.entry(draw.instance).or_default().push((order, draw));
        }
        let mut rows = Vec::new();
        for (&serial, i) in instances {
            let map = serial < experience_orbs::ORB_SERIAL_BASE;
            let sim = native.and_then(|n| n.sims.get(&serial));
            // Native advance_to ticks while frame <= target, up to its catch-up
            // limit. A draw's frame can still be the target on a held tick.
            let next = sim.map(|s| s.inst.frame);
            let selected = grouped.remove(&serial).unwrap_or_default();
            let mut digest = Sha256::new();
            let mut items = Vec::new();
            for (order, draw) in selected {
                let payload = payload_hash(draw);
                // Independent of serial, global submission index and target
                // age. Preserve local record order and recorded-frame refs.
                digest.update((draw.record as u64).to_le_bytes());
                digest.update([u8::from(payload.is_some())]);
                if let Some(hash) = &payload {
                    digest.update(hash.as_bytes());
                } else {
                    digest.update((draw.frame as u64).to_le_bytes());
                }
                items.push(json!({"order": order, "record": draw.record, "frame": draw.frame, "live_sha256": payload}));
            }
            rows.push(json!({
                "serial": serial, "key": key(i), "birth_host": self.active.get(&serial), "birth": clock(i.spawned),
                "effect_id": sim.map(|s| s.inst.cfg.effect_id),
                "visible": map.then(|| visible(&i.world_bounds, view, projection)),
                "target_tick": map.then(|| placement_frame(now, i.spawned)),
                 "next_tick": next, "current_tick": current_tick(next),
                "payload_sha256": format!("{:x}", digest.finalize()), "items": items,
            }));
        }
        json!({"phase": "select", "host": self.host, "now": clock(now), "draws": draws.len(),
             "instances": rows, "missing_serials": grouped.into_keys().collect::<Vec<_>>()})
    }
}

fn current_tick(next: Option<u64>) -> Option<u64> {
    next?.checked_sub(1)
}

// A null digest is a recorded reference (effect, record, frame), never
// evidence of empty payload bytes. Sidecars are in BTreeMap name order.
fn payload_hash(draw: &ParticleDraw) -> Option<String> {
    let frame = draw.data.as_ref()?;
    let mut hash = Sha256::new();
    hash.update(frame.sample.as_slice());
    for (name, bytes) in &frame.side {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    Some(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::super::{ParticleFrame, SAMPLE, ident};
    use super::*;

    fn instance(serial: u64, spawned: f64) -> ParticleInstance {
        ParticleInstance {
            serial,
            window: (64, 144),
            key: "test.particles".into(),
            world: ident(),
            spawned,
            entity_id: u64::MAX,
            source: "fixture".into(),
            owner: None,
            world_bounds: [-1., -1., -1., 1., 1., 1.],
        }
    }

    fn draw(serial: u64, record: usize) -> ParticleDraw {
        ParticleDraw {
            instance: serial,
            record,
            frame: 160,
            data: Some(std::sync::Arc::new(ParticleFrame {
                sample: [0; SAMPLE],
                side: BTreeMap::from([("test", std::sync::Arc::from([1u8, 2]))]),
            })),
        }
    }

    #[test]
    fn bench_only_and_bounded() {
        let bench = Some(OsStr::new("frame-bench"));
        assert!(requested(OsStr::new("trace.jsonl"), bench));
        assert!(!requested(OsStr::new(""), bench));
        assert!(!requested(OsStr::new("0"), bench));
        assert!(!requested(OsStr::new("trace.jsonl"), None));
        assert!(!requested(OsStr::new("trace.jsonl"), Some(OsStr::new("play"))));
        let hosts: Vec<_> = (0..=730).filter(|&host| detail(host)).collect();
        assert_eq!(hosts, (400..=412).chain(488..=491).collect::<Vec<_>>());
    }

    #[test]
    fn known_misses_first_bind_and_rebind_are_distinct() {
        let mut history = History::default();
        let i = instance(17, 11. / 30.);
        let w = i.window;
        let known = BTreeMap::from([(
            w,
            vec![VfxPlacement {
                window: w,
                entity: "fixture".into(),
                id: i.entity_id,
                source: i.source.clone(),
                filename: i.key.clone(),
                hard_kill_on_destroy: false,
                world: [[0.; 4]; 4],
            }],
        )]);
        let mut bound = BTreeMap::from([((80, 144), vec![])]);
        let mut instances = BTreeMap::new();
        let a = history.sync(1, 0., &known, &bound, &instances);
        assert!(a["windows"][0]["bound_count"].is_null());
        assert_eq!(a["windows"][0]["misses_before_bind"], 1);
        assert_eq!(a["windows"][1]["bound_count"], 0);
        assert!(a["windows"][1]["first_known"].is_null());
        bound.insert(w, vec![i.serial]);
        instances.insert(i.serial, i);
        let b = history.sync(2, 11. / 30., &known, &bound, &instances);
        assert_eq!(b["births"][0]["birth"]["tick"], 22);
        assert_eq!(b["births"][0]["key"]["id"], "ffffffffffffffff");
        assert_eq!(b["windows"][0]["first_bound"], 2);
        let c = history.sync(3, 12. / 30., &known, &bound, &instances);
        assert_eq!(c["births"], json!([]));
        bound.remove(&w);
        instances.clear();
        let d = history.sync(4, 13. / 30., &known, &bound, &instances);
        assert_eq!(d["removed_serials"], json!([17]));
        bound.insert(w, vec![31]);
        instances.insert(31, instance(31, 14. / 30.));
        let e = history.sync(5, 14. / 30., &known, &bound, &instances);
        assert_eq!(e["windows"][0]["misses_before_bind"], 1);
        assert_eq!(e["windows"][0]["first_bound"], 2);
        assert_eq!(e["births"][0]["key"], b["births"][0]["key"]);
        assert_eq!(history.active[&31], 5);
    }

    fn selected(i: ParticleInstance, draws: &[ParticleDraw]) -> Value {
        let history = History {
            host: 491,
            ..History::default()
        };
        let row = history.selection(
            91. / 30.,
            &BTreeMap::from([(i.serial, i)]),
            None,
            (&ident(), &ident()),
            draws,
        );
        row["instances"][0].clone()
    }

    #[test]
    fn current_tick_excludes_the_next_step_even_during_catch_up() {
        assert_eq!(current_tick(None), None);
        assert_eq!(current_tick(Some(0)), None);
        assert_eq!(current_tick(Some(1)), Some(0));
        assert_eq!(current_tick(Some(120)), Some(119));
        assert_eq!(current_tick(Some(183)), Some(182));
    }

    #[test]
    fn age_is_relative_and_payload_is_independent_of_serial_and_target() {
        let late = selected(instance(17, 11. / 30.), &[draw(17, 2)]);
        let mut earlier = draw(5, 2);
        earlier.frame = 182;
        let early = selected(instance(5, 0.), &[earlier]);
        assert_eq!(late["target_tick"], 160);
        assert_eq!(early["target_tick"], 182);
        assert!(late["current_tick"].is_null());
        assert_eq!(late["key"], early["key"]);
        assert_eq!(late["payload_sha256"], early["payload_sha256"]);
        let mut moved = instance(5, 0.);
        moved.world[12] = 0.00001;
        assert_ne!(key(&moved), early["key"]);
    }

    #[test]
    fn ordered_live_bytes_and_recorded_references_are_distinguishable() {
        let hash = |draws: &[ParticleDraw]| selected(instance(7, 0.), draws)["payload_sha256"].clone();
        let mut a = draw(7, 0);
        let b = draw(7, 1);
        let base = hash(&[a.clone(), b.clone()]);
        assert_ne!(base, hash(&[b.clone(), a.clone()]));
        let row = selected(instance(7, 0.), &[draw(8, 1), a.clone(), b.clone()]);
        assert_eq!(row["payload_sha256"], base);
        assert_eq!(row["items"][0]["order"], 1);
        std::sync::Arc::make_mut(a.data.as_mut().unwrap()).sample[0] = 1;
        assert_ne!(base, hash(&[a.clone(), b.clone()]));
        std::sync::Arc::make_mut(a.data.as_mut().unwrap()).sample[0] = 0;
        std::sync::Arc::make_mut(a.data.as_mut().unwrap()).side.insert("test", std::sync::Arc::from([2u8, 1]));
        assert_ne!(base, hash(&[a.clone(), b.clone()]));
        a.data = None;
        let recorded = hash(&[a.clone(), b.clone()]);
        assert_ne!(base, recorded);
        a.frame += 1;
        assert_ne!(recorded, hash(&[a, b]));
    }
}
