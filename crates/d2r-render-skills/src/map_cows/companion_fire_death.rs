//! The Fire Golem's intrinsic goboom modifier dispatches on death mode + four game frames.
use super::{FRIENDLY_BIT, Mode, Tsv, UnitRegistry, nav, units, vines, xz};
use crate::map_monster_missile::FlightShared;
use d2r_game::missile_collision::MissileRow;
use std::sync::Arc;

pub(super) struct DeathBlast {
    missile: MissileRow,
    physical256: i32,
    fire256: i32,
    radius: i32,
    root_rotation: Option<[f32; 4]>,
    due: Vec<(u64, u64)>,
    effects: Vec<(Arc<FlightShared>, u64)>,
}

impl DeathBlast {
    pub(super) fn read(read: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Option<Self> {
        let table = |name: &str| {
            read(&format!("data/global/excel/{name}.txt"))
                .ok()
                .map(|b| Tsv::parse(&b))
        };
        let mods = table("monumod")?;
        if !mods.rows.iter().any(|r| {
            mods.get(r, "id") == "31"
                && mods.get(r, "uniquemod") == "goboom"
                && mods.get(r, "enabled") == "1"
        }) {
            return None;
        }
        let stats = table("monstats")?;
        if !stats.rows.iter().any(|r| {
            stats.get(r, "Id") == "firegolem"
                && stats.get(r, "BaseId") == "firegolem"
                && stats.get(r, "killable") == "1"
        }) {
            return None;
        }
        if !crate::skill_identity::retail(94) {
            return None;
        }
        let skills = table("skills")?;
        let row = skills
            .rows
            .iter()
            .find(|r| skills.get(r, "*Id") == "94" && skills.get(r, "skill") == "FireGolem")?;
        let get = |key| skills.get(row, key);
        let calc = |key| get(key).parse::<i32>().ok().filter(|v| *v > 0);
        let missile = MissileRow::find(&table("missiles")?, get("srvmissilea"))?;
        if missile.name != "monstercorpseexplode"
            || missile.id != 117
            || missile.srv_do_func != 1
            || missile.clt_do_func != 11
            || missile.range <= 0
            || missile.vel != 0
        {
            return None;
        }
        let root_rotation = (|| {
            let map: serde_json::Value =
                serde_json::from_slice(&read("data/hd/missiles/missiles.json").ok()?).ok()?;
            super::corpse_fx::root_rotation(read, &map, &missile.name)
        })();
        Some(Self {
            root_rotation,
            missile,
            physical256: calc("calc2")?.checked_mul(256)?,
            fire256: calc("calc3")?.checked_mul(256)?,
            radius: calc("calc4")?,
            due: Vec::new(),
            effects: Vec::new(),
        })
    }
    pub(super) fn schedule(&mut self, actor: &units::Unit, frame: u64) {
        if actor.mode == Mode::Death && actor.monstats.eq_ignore_ascii_case("firegolem") {
            self.due.push((frame + 4, actor.id));
        }
    }
    pub(super) fn advance(
        &mut self,
        actors: &UnitRegistry,
        enemies: &mut UnitRegistry,
        serial: &mut u64,
    ) {
        let frame = actors.frame;
        let duration = self.missile.range as u64;
        self.due.retain(|&(due, id)| {
            if frame < due {
                return true;
            }
            // The event belongs to this dying monster. A removed unit cannot create its missile.
            let Some(body) = actors
                .unit(id)
                .filter(|u| matches!(u.mode, Mode::Death | Mode::Dead))
            else {
                return false;
            };
            let credit = id | FRIENDLY_BIT;
            let heading = crate::map_particles::diablo::heading_quat([
                body.facing.cos(),
                0.,
                body.facing.sin(),
            ]);
            let root = self.root_rotation.map_or(heading, |[_, y, _, w]| {
                [
                    0.,
                    heading[1] * w + heading[3] * y,
                    0.,
                    heading[3] * w - heading[1] * y,
                ]
            });
            let state = vines::stationary(
                &self.missile,
                credit,
                &body.monstats,
                body.pos,
                body.facing,
                Some(root),
                duration as f32 / 25.,
                serial,
            );
            self.effects.push((state, due));
            let [x, z] = nav::cell_of(xz(body.pos));
            // Unit-find 0x583 excludes town targets and allies and has no missile-barrier check.
            let targets: Vec<_> = enemies
                .units()
                .iter()
                .filter(|u| enemies.companion_enemy(u) && !enemies.curse_neutral(u.id))
                .filter(|u| {
                    let [tx, tz] = nav::cell_of(xz(u.pos));
                    (tx - x).pow(2) + (tz - z).pow(2) <= self.radius.pow(2)
                })
                .map(|u| u.id)
                .collect();
            enemies.with_companion_attacker(credit, |reg| {
                for target in targets {
                    reg.fire_golem_death_damage(
                        target,
                        &self.missile.name,
                        self.physical256,
                        self.fire256,
                    );
                }
            });
            false
        });
        self.effects.retain(|(effect, start)| {
            if frame.saturating_sub(*start) < duration {
                return true;
            }
            effect.set_end(duration as f32 / 25.);
            false
        });
    }
    pub(super) fn clear(&mut self, frame: u64) {
        self.due.clear();
        for (effect, start) in self.effects.drain(..) {
            effect
                .set_end((frame.saturating_sub(start).min(self.missile.range as u64)) as f32 / 25.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Roster, SupportFrame, UnitKind, holy_fire};
    use super::*;
    use crate::map_monster_missile as missile;
    use d2r_game::walkability::CollisionGrid;

    #[test]
    #[ignore = "requires the installed Fire Golem, monumod and original death missile"]
    fn installed_fire_golem_death_mode_recast_unsummon_and_owner_exit() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let excel = |name: &str| read(&format!("data/global/excel/{name}.txt")).unwrap();
        let mons = excel("monstats");
        let map =
            serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let spec = super::super::specs(
            &Tsv::parse(&excel("skills")),
            &Tsv::parse(&mons),
            &Tsv::parse(&excel("pettype")),
            &Tsv::parse(&excel("missiles")),
            &map,
            1,
        )
        .into_iter()
        .find(|s| s.skill == 94)
        .unwrap();
        let actor = holy_fire::installed_actor(&read, &spec, &mons, &excel("monstats2"));
        let mut roster = Roster::new(vec![spec], 37);
        roster.register(actor);
        roster.load_unsummon(&read);
        roster.fire_death = DeathBlast::read(&read);
        assert!(
            DeathBlast::read(&|p| if p.ends_with("/missiles.txt") {
                Ok(b"Missile\t*ID\n".to_vec())
            } else {
                read(p)
            })
            .is_none()
        );
        let source = roster.fire_death.as_ref().unwrap();
        assert_eq!(
            (
                source.physical256,
                source.fire256,
                source.radius,
                source.missile.range
            ),
            (25600, 25600, 6, 13)
        );
        let hd: serde_json::Value =
            serde_json::from_slice(&read("data/hd/missiles/missiles.json").unwrap()).unwrap();
        assert_eq!(hd[source.missile.name.as_str()], "corpse_explode_guts");
        let (prepared, _) =
            crate::map_particles::castapi::enchant::load_plans(&read).unwrap();
        let plan = &prepared.corpse;
        assert_eq!(
            (plan.missile.as_str(), plan.range_frames, plan.light),
            ("monstercorpseexplode", 13., Some(5))
        );
        assert!(
            plan.program
                .ends_with("corpse_explode_guts/vfx_corpse_explosion.particles")
        );
        let model: serde_json::Value =
            serde_json::from_slice(&read("data/hd/missiles/corpse_explode_guts.json").unwrap())
                .unwrap();
        assert!(
            model["dependencies"]["particles"][0]["path"]
                .as_str()
                .unwrap()
                .ends_with("vfx_corpse_explosion.particles")
        );
        assert!(source.missile.travel_sound.is_empty() && source.missile.hit_sound.is_empty());
        let mut reg = UnitRegistry::new();
        reg.set_damage_tables(
            Some(
                crate::map_monsters::damage_tables(
                    &String::from_utf8_lossy(&excel("skills")),
                    &String::from_utf8_lossy(&excel("missiles")),
                    None,
                    1,
                )
                .unwrap(),
            ),
            units::D2Seed::for_unit(37, 1),
        );
        let mut target = UnitKind::blank("fallen1", "fallen");
        target.hp_range = [1024; 2];
        target.corpse.hostile = true;
        let k = reg.add_kind(target);
        let origin = [40., 0., 40.];
        let ids = [
            [42., 40.],
            [44., 40.],
            [38., 40.],
            [52., 40.],
            [54., 40.],
            [40., 46.],
        ]
        .map(|[x, z]| reg.spawn(k, [x, 0., z], 0.));
        reg.unit_mut(ids[1]).unwrap().resist_add = [50, 0, 75, 0, 0, 0];
        reg.unit_mut(ids[2]).unwrap().resist_add = [100, 0, 100, 0, 0, 0];
        reg.corpse_towns.push([39., 45., 41., 47.]);
        let mut grid = CollisionGrid {
            width: 64,
            height: 64,
            flags: vec![0; 4096],
            known: vec![1; 4096],
            sha256: String::new(),
        };
        grid.flags[20 * 64 + 24] = nav::mask::MISSILE_BARRIER;
        let spawn = |r: &mut Roster, at| r.spawn_if(94, at, &grid, |_| true).unwrap();
        let tick = |r: &mut Roster, reg: &mut UnitRegistry, dt| {
            r.tick(
                reg,
                &grid,
                origin,
                dt,
                false,
                &|_, _| Some(0.),
                &mut SupportFrame::default(),
            )
        };
        let hp = |r: &UnitRegistry| ids.map(|id| r.unit(id).unwrap().hp256);
        let take = || {
            missile::take_launches()
                .into_iter()
                .filter(|s| s.missile == "monstercorpseexplode" && s.unit & FRIENDLY_BIT != 0)
                .collect::<Vec<_>>()
        };
        let _ = take();
        let pet = spawn(&mut roster, origin);
        assert!(roster.spawn_if(94, origin, &grid, |_| false).is_err());
        assert!(!roster.unsummon(pet ^ 8));
        assert!(roster.fire_death.as_ref().unwrap().due.is_empty());
        let before = hp(&reg);
        let result =
            roster
                .actors
                .companion_melee_contact(pet & !FRIENDLY_BIT, 1000000, None, false);
        assert_eq!(result, units::UnitHitResult::Killed);
        tick(&mut roster, &mut reg, 0.121);
        assert!(take().is_empty());
        assert_eq!(hp(&reg), before);
        tick(&mut roster, &mut reg, 0.040);
        let shots = take();
        assert_eq!(shots.len(), 1);
        let shot = &shots[0];
        assert_eq!(
            (
                shot.unit,
                shot.plan_key,
                shot.origin,
                shot.speed_world_per_s,
                shot.life_s
            ),
            (pet, plan.skill, origin, 0., 13. / 25.)
        );
        let lost: [i32; 6] = std::array::from_fn(|i| before[i] - hp(&reg)[i]);
        assert_eq!(lost, [200 * 256, 75 * 256, 0, 200 * 256, 0, 0]);
        println!(
            "Fire Golem death frame {} damage256 {:?}, missile serial {}",
            roster.actors.frame, lost, shot.serial
        );
        tick(&mut roster, &mut reg, 0.521);
        assert_eq!(shot.shared.end_s(), Some(13. / 25.));
        assert!(take().is_empty());
        // Replace and dismiss on the same frame. Each dying actor owns exactly one event.
        let a = spawn(&mut roster, origin);
        let b = spawn(&mut roster, [70., 0., 70.]);
        assert!(roster.unsummon(b));
        assert!(!roster.unsummon(b));
        tick(&mut roster, &mut reg, 0.161);
        let shots = take();
        assert_eq!(
            shots.iter().map(|s| (s.unit, s.origin)).collect::<Vec<_>>(),
            vec![(a, origin), (b, [70., 0., 70.])]
        );
        assert_ne!(shots[0].serial, shots[1].serial);
        // A live owner teardown is silent and also cancels a previously scheduled death.
        let a = spawn(&mut roster, origin);
        let b = spawn(&mut roster, origin);
        assert_ne!(a, b);
        let at_exit = hp(&reg);
        roster.clear();
        tick(&mut roster, &mut reg, 0.561);
        assert_eq!(at_exit, hp(&reg));
        assert!(take().is_empty());
        assert!(shots.iter().all(|s| s.shared.end_s() == Some(0.)));
    }
}
