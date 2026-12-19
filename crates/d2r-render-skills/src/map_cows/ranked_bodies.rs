use super::{Cows, KindActors, UnitKind};
use std::collections::BTreeSet;
use std::sync::Arc;
use crate::host_jobs::{Job as JoinHandle, WorkerOwner};

type Reader = dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync;
type Job = JoinHandle<Result<KindActors, String>>;

pub(super) struct Loader {
    owner: WorkerOwner,
    kind: UnitKind,
    read: Arc<Reader>,
    requested: BTreeSet<u8>,
    pending: Option<(u8, Job)>,
}

impl Cows {
    pub fn enable_ranked_skeletons(
        &mut self,
        kinds: &[UnitKind],
        read: impl Fn(&str) -> Result<Vec<u8>, String> + Send + Sync + 'static,
    ) {
        let read: Arc<Reader> = Arc::new(read);
        self.ranked_bodies = kinds
            .iter()
            .filter(|k| matches!(k.monstats.as_str(), "necroskeleton" | "necromage"))
            .map(|k| Loader {
                owner: WorkerOwner::capture(),
                kind: k.clone(),
                read: read.clone(),
                requested: BTreeSet::new(),
                pending: None,
            }).collect();
    }

    pub(super) fn prepare_ranked_bodies<'a>(&mut self, visible: impl Clone + Iterator<Item = (&'a str, u8)>) {
        for loader in &mut self.ranked_bodies {
            if let Some(done) = loader.poll(visible.clone()) {
                match done {
                    Ok(kind) => {
                        // Ranked loaders only request nonzero tiers, never base kinds.
                        debug_assert_ne!(kind.body_tier, 0);
                        self.kinds.push(kind);
                    }
                    Err(reason) => self.withheld.push((loader.kind.monstats.clone(), reason)),
                }
            }
        }
    }
}

impl Loader {
    fn poll<'a>(&mut self, visible: impl Iterator<Item = (&'a str, u8)>) -> Option<Result<KindActors, String>> {
        let loader = self;
        if loader.owner.closed() { return None; }
        if let Some((_, job)) = &loader.pending {
            if !job.is_finished() {
                return None;
            }
            let (tier, job) = loader.pending.take().unwrap();
            return Some(job
                .join()
                .unwrap_or_else(|_| Err("body loader panicked".into()))
                .map_err(|e| format!("tier {tier}: {e}")));
        }
        let (_, tier) = visible.filter(|&(name, tier)| tier != 0 && name == loader.kind.monstats)
            .find(|&(_,tier)| loader.requested.insert(tier))?;
        let read = loader.read.clone();
        let kind = loader.kind.clone();
        match loader.owner.spawn(format!("raised skeleton tier {tier}"), move || {
                KindActors::load_tier(&*read, kind, tier).map(|(renderer, _)| renderer)
                    .inspect_err(|e| crate::host_jobs::record_failure(format!("raised skeleton tier {tier}: {e}")))
            }) {
            Ok(job) => loader.pending = Some((tier, job)),
            Err(e) => {
                loader.requested.remove(&tier);
                eprintln!("906 skeleton body worker: {e}");
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_cows::companions::raise_skeleton;
    use crate::map_units::{D2Seed, UnitRegistry};
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "requires installed Necromancer original models and animations"]
    fn installed_raise_skeleton_ranked_bodies_use_distinct_posed_meshes() {
        let files = d2r_assets::gamefiles::require();
        let read = move |p: &str| files.read(p).map_err(|e| e.to_string());
        let (kind, _) = crate::map_monsters::kind_from_tables(
            UnitKind::blank("necroskeleton", "necroskeleton"),
            &String::from_utf8_lossy(&read("data/global/excel/monstats.txt").unwrap()),
            &String::from_utf8_lossy(&read("data/global/excel/monstats2.txt").unwrap()),
        );
        let (mut render, _) = Cows::load_kinds(&read, vec![], 8);
        let mut reg = UnitRegistry::new();
        let index = reg.add_kind(kind.clone());
        let mut seed = D2Seed::for_unit(24, 0);
        let mut ids = Vec::new();
        for rank in [0, 4, 5, 6, 10] {
            let id = reg.spawn(index, [4., 0., rank as f32], 0.);
            raise_skeleton::apply_components(
                &mut reg.unit_mut(id).unwrap().components,
                rank,
                &mut seed,
                Some(5),
            );
            ids.push(id);
        }
        let tiers = || {
            ids.iter()
                .map(|id| raise_skeleton::body_tier(reg.unit(*id).unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(tiers(), [0, 4, 4, 6, 9]);
        // The parent declares an absent hand mesh. The articulated weapon is the child item.
        assert!(read("data/hd/character/enemy/necroskeleton/rhand_fla_lod0.model")
            .unwrap_err().contains("not in the game storage"));
        let flail = read("data/hd/items/weapon/mace/flail/flail_lod0.model").unwrap();
        let model = d2r_assets::model::read_model(
            &mut d2r_assets::gr2::Reader::new(&flail).unwrap(),
        ).unwrap();
        let meshes: Vec<_> = model.meshes.iter().map(|m| (m.vertices.len(), &m.bone_names)).collect();
        assert!(meshes.iter().any(|(vertices, bones)| *vertices > 0 && bones.len() > 1));
        println!("installed child flail mesh vertices and bone bindings {meshes:?}");
        render.enable_ranked_skeletons(std::slice::from_ref(&kind), read);
        let deadline = Instant::now() + Duration::from_secs(120);
        while render.kinds.len() < 3 {
            render.prepare_ranked_bodies(tiers().into_iter().map(|t| ("necroskeleton",t)));
            assert!(render.withheld.is_empty(), "{:?}", render.withheld);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut bodies = Vec::new();
        for (r, tier) in render.kinds.iter().zip([4, 6, 9]) {
            assert_eq!(r.body_tier, tier);
            let (start, _) = r.set.skin("attack1", 0.).unwrap();
            let (contact, _) = r.set.skin("attack1", 0.41).unwrap();
            assert!(!start.is_empty() && start != contact);
            bodies.push(contact);
        }
        assert!(bodies[0] != bodies[1] && bodies[1] != bodies[2]);
        render.prepare_ranked_bodies(tiers().into_iter().map(|t| ("necroskeleton",t)));
        assert!(render.ranked_bodies.iter().all(|l| l.pending.is_none()));
    }
}
