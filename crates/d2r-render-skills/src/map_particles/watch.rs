//! Finds the few placed instances a host looks at every frame without walking all of them.
use super::*;

/// The serials of the placed instances one rule keeps, in serial order. Placed serials only rise and an instance
/// keeps its program and entity id, so each instance is tested once.
#[derive(Default)]
pub struct Watch {
    seen: u64,
    kept: Vec<u64>,
}

impl Watch {
    /// The live instances `keep` accepts, in serial order. `keep` may read only the key and the entity id.
    pub fn live<'a>(&mut self, instances: &'a BTreeMap<u64, ParticleInstance>, keep: impl Fn(&ParticleInstance) -> bool) -> Vec<&'a ParticleInstance> {
        for (&serial, inst) in instances.range(self.seen + 1..vis::VIS_SERIAL_BASE) {
            self.seen = serial;
            if keep(inst) {
                self.kept.push(serial);
            }
        }
        let mut out = Vec::with_capacity(self.kept.len());
        self.kept.retain(|s| instances.get(s).map(|i| out.push(i)).is_some());
        // The host's own series above the placed ones reuse their serials.
        out.extend(instances.range(vis::VIS_SERIAL_BASE..).map(|(_, i)| i).filter(|i| keep(i)));
        out
    }
}

/// The streamer's watches for the lights of the frame.
#[derive(Default)]
pub struct LightWatches {
    pub fires: Watch,
    pub objects: Watch,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(serial: u64, key: &str) -> ParticleInstance {
        ParticleInstance { serial, window: (0, 0), key: key.into(), world: [0.0; 16], spawned: 0.0, entity_id: 0, source: String::new(), owner: None, world_bounds: [0.0; 6] }
    }

    #[test]
    fn watch_equals_a_full_walk_over_spawns_and_despawns() {
        let mut all = BTreeMap::new();
        let mut watch = Watch::default();
        let keep = |i: &ParticleInstance| i.key == "fire";
        let mut serial = 0;
        for round in 0..40u64 {
            for n in 0..5 {
                serial += 1;
                all.insert(serial, inst(serial, if (round + n) % 3 == 0 { "fire" } else { "fog" }));
            }
            if round % 2 == 0 {
                all.remove(&serial.saturating_sub(7));
                all.remove(&(round + 1));
            }
            let host = vis::VIS_SERIAL_BASE + round % 4;
            all.insert(host, inst(host, if round % 8 < 4 { "fire" } else { "fog" }));
            let walked: Vec<u64> = all.values().filter(|i| keep(i)).map(|i| i.serial).collect();
            assert_eq!(watch.live(&all, keep).iter().map(|i| i.serial).collect::<Vec<_>>(), walked, "round {round}");
        }
    }
}
