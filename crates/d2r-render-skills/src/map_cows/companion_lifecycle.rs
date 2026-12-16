use super::*;

impl Roster {
    pub(super) fn load_unsummon(&mut self, read: &dyn Fn(&str) -> Result<Vec<u8>, String>) {
        self.unsummon_types.clear();
        // CL1.skill-54: the owner-move branches need only pettype.txt.
        self.owner_moves = read("data/global/excel/pettype.txt")
            .map(|b| owner_move::read_owner_moves(&Tsv::parse(&b)))
            .unwrap_or_default();
        let (Ok(skills), Ok(types)) = (
            read("data/global/excel/skills.txt"),
            read("data/global/excel/pettype.txt"),
        ) else {
            return;
        };
        let skills = Tsv::parse(&skills);
        let types = Tsv::parse(&types);
        if crate::skill_identity::retail(3) && skills.rows.iter().any(|r| {
            [
                ("*Id", "3"),
                ("skill", "Unsummon"),
                ("srvstfunc", "3"),
                ("srvdofunc", "4"),
                ("TargetPet", "1"),
                ("mana", "0"),
            ]
            .iter()
            .all(|&(c, v)| skills.get(r, c) == v)
        }) {
            self.unsummon_types.extend(
                types
                    .rows
                    .iter()
                    .filter(|r| types.get(r, "unsummon") == "1")
                    .map(|r| types.get(r, "pet type").to_owned()),
            );
        }
    }

    pub fn active_count(&self) -> usize {
        self.pets.len()
    }

    pub fn active(&self, id: u64) -> bool {
        id & FRIENDLY_BIT != 0
            && self.pets.iter().any(|p| {
                p.id | FRIENDLY_BIT == id && self.actors.unit(p.id).is_some_and(|u| u.live())
            })
    }

    pub fn revived_ids(&self) -> BTreeSet<u64> {
        if !crate::skill_identity::retail(95) {
            return BTreeSet::new();
        }
        self.pets
            .iter()
            .filter(|p| p.spec.skill == 95)
            .map(|p| p.id)
            .chain(
                self.retired
                    .iter()
                    .filter_map(|(&id, &skill)| (skill == 95).then_some(id)),
            )
            .map(|id| id | FRIENDLY_BIT)
            .collect()
    }

    fn eligible_unsummon(&self, p: &Pet) -> bool {
        self.unsummon_types.contains(&p.spec.pet_type)
            && self.actors.unit(p.id).is_some_and(|u| u.targetable())
    }

    pub fn unsummon_pick(&self, at: [f32; 3]) -> Option<u64> {
        if !at.into_iter().all(f32::is_finite) {
            return None;
        }
        self.pets
            .iter()
            .filter(|p| self.eligible_unsummon(p))
            .filter_map(|p| {
                let u = self.actors.unit(p.id)?;
                let d = (u.pos[0] - at[0]).powi(2) + (u.pos[2] - at[2]).powi(2);
                (d <= u.radius_hd * u.radius_hd).then_some((d, p.id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
            .map(|(_, id)| id | FRIENDLY_BIT)
    }

    pub fn unsummon(&mut self, id: u64) -> bool {
        let Some(index) = self
            .pets
            .iter()
            .position(|p| (p.id | FRIENDLY_BIT) == id && self.eligible_unsummon(p))
        else {
            return false;
        };
        self.retire(index, "Unsummon");
        true
    }

    pub(super) fn retire(&mut self, index: usize, cause: &str) {
        let p = self.pets.remove(index);
        if p.spec.skill == 377 && crate::skill_identity::retail(377) {
            self.revoked_links.push(p.id | FRIENDLY_BIT);
        }
        self.actors.kill(p.id, cause, None);
        let frame = self.actors.frame;
        if let Some(u) = self.actors.unit_mut(p.id) {
            if p.spec.skill == 94 && crate::skill_identity::retail(94) && let Some(blast) = &mut self.fire_death {
                blast.schedule(u, frame);
            }
            // Each actor leaves the live pet list exactly once, including a hostile's terminal hit.
            death_fx::queue(u);
            // The vine's DT (Monster.cpp: `vine beast death` + sound 790).
            if let (Some(pod), true) = (&p.spec.pod, vines::on()) {
                vines::death(pod, p.id | FRIENDLY_BIT, &p.spec.monster, u.pos, u.facing);
            }
            // A friendly actor can finish DT/DD while the previously consumed hostile identity stays spent.
            u.corpse_death = 0;
            self.retired.insert(p.id, p.spec.skill);
        }
    }

    pub(super) fn cull_retired(&mut self, owner: [f32; 3]) {
        let mut dead = Vec::new();
        self.retired.retain(|&id, skill| {
            let Some(u) = self.actors.unit(id) else {
                return false;
            };
            let far =
                (u.pos[0] - owner[0]).hypot(u.pos[2] - owner[2]) > self.corpse_rules.despawn_hd;
            if far || (!(*skill == 95 && crate::skill_identity::retail(95)) && u.mode == Mode::Dead) {
                self.actors.remove(id);
                return false;
            }
            if u.mode == Mode::Dead {
                dead.push(id);
            }
            true
        });
        for &id in dead
            .iter()
            .take(dead.len().saturating_sub(self.corpse_rules.max_corpses))
        {
            self.retired.remove(&id);
            self.actors.remove(id);
        }
    }
}
