//! Iron Golem equips the identified ground item at its first permitted body location.
use super::*;
use crate::ground_item::{GroundItem, ItemKind};

impl Roster {
    fn iron_spec(&self, item: &GroundItem, grid: &impl PathGrid) -> Result<Spec, String> {
        if !item.eligible() || item.base.body_locations[0].is_empty() {
            return Err("Iron Golem requires an identified equippable metal ground item".into());
        }
        if !crate::skill_identity::retail(90) {
            return Err("Iron Golem unavailable".into());
        }
        let (source, kind) = self.ready(90)?;
        Self::place(source, kind, item.pos, grid)?;
        let mut spec = source.clone();
        let Attack::Iron { base, .. } = &mut spec.attack else {
            return Err("Iron Golem attack unavailable".into());
        };
        if item.base.kind == ItemKind::Weapon {
            // A1 supplies the monster's primary min/max. Two-handed attacks select
            // the separate secondary stat pair from the equipped item.
            let (min_stat, max_stat) = if item.base.two_handed {
                ("secondary_mindamage", "secondary_maxdamage")
            } else {
                ("mindamage", "maxdamage")
            };
            let min = item
                .stats
                .get(min_stat)
                .copied()
                .ok_or("weapon minimum damage unavailable")?;
            let max = item
                .stats
                .get(max_stat)
                .copied()
                .ok_or("weapon maximum damage unavailable")?;
            if min < 0 || max < min {
                return Err("invalid weapon damage".into());
            }
            let item_range = [min, max].map(|v| v.saturating_mul(256));
            if item.base.two_handed {
                *base = item_range;
            } else {
                base[0] = base[0].saturating_add(item_range[0]);
                base[1] = base[1].saturating_add(item_range[1]);
            }
        }
        Ok(spec)
    }

    pub fn admit_iron(&self, item: &GroundItem, owner: [f32; 3], grid: &impl PathGrid) -> Result<(), String> {
        if !bound_actor::visible(owner, item.pos, grid) {
            return Err("Iron Golem item is out of sight".into());
        }
        let spec = self.iron_spec(item, grid)?;
        if crate::map_player_hit::can_afford_cast_mana(spec.mana256) != Some(true) {
            return Err("insufficient cast mana".into());
        }
        Ok(())
    }
    pub fn iron_if(
        &mut self,
        item: &GroundItem,
        grid: &impl PathGrid,
        pay: impl FnOnce(i32) -> bool,
    ) -> Result<u64, String> {
        let spec = self.iron_spec(item, grid)?;
        let index = self
            .actors
            .kind_index(&spec.monster)
            .ok_or("Iron Golem actor unavailable")?;
        self.create_equipped(spec, index, item.pos, Some(item), pay)
    }
    pub fn iron_paid(&mut self, item: &GroundItem, grid: &impl PathGrid) -> Result<u64, String> {
        self.iron_if(item, grid, |n| {
            crate::map_player_hit::spend_player_mana(n).is_some_and(|(_, _, ok)| ok)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground_item::GroundItemBase;
    use crate::map_monsters as monsters;
    use d2r_game::walkability::CollisionGrid;

    #[test]
    #[ignore = "uses installed Iron Golem, item rows and original A1 action"]
    fn installed_iron_golem_checks_item_sight_equips_the_wielded_range_and_regenerates() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let excel = |name: &str| read(&format!("data/global/excel/{name}.txt")).unwrap();
        let mons = excel("monstats");
        let mon2 = excel("monstats2");
        let skills = Tsv::parse(&excel("skills"));
        let row = skills.rows.iter().find(|r| skills.get(r, "*Id") == "90").unwrap();
        assert_eq!(["LineOfSight", "TargetItem", "InTown", "summode", "aurastate", "petmax"]
            .map(|col| skills.get(row, col)), ["4", "1", "1", "S1", "thorns", "1"]);
        let dirs = serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let spec = specs(&skills, &Tsv::parse(&mons), &Tsv::parse(&excel("pettype")),
            &Tsv::parse(&excel("missiles")), &dirs, 3).into_iter().find(|s| s.skill == 90).unwrap();
        let mut kind = holy_fire::installed_actor(&read, &spec, &mons, &mon2);
        monsters::apply_hp_tables(&mut kind, &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&excel("monlvl")));
        monsters::apply_resist_tables(&mut kind, &String::from_utf8_lossy(&mons));
        assert_eq!((kind.hp_range, kind.damage_regen), ([306; 2], 3));
        let mut roster = Roster::new(vec![spec], 37);
        roster.load_golem_mastery(&read, 3, 1);
        roster.register(kind);
        let mut grid = CollisionGrid { width: 96, height: 96, flags: vec![0; 9216],
            known: vec![1; 9216], sha256: String::new() };
        let weapons = Tsv::parse(&excel("weapons"));
        let types = Tsv::parse(&excel("itemtypes"));
        let at = [40., 0., 40.];
        let owner = [20., 0., 40.];
        let weapon = |code: &str| {
            let row = weapons.rows.iter().find(|r| weapons.get(r,"code") == code).unwrap();
            let col = |k| weapons.get(row,k);
            let ty = types.rows.iter().find(|r| types.get(r,"Code") == col("type")).unwrap();
            GroundItem { code: code.into(), item_type: col("type").into(), level: col("level").parse().unwrap(), pos: at,
                base: GroundItemBase { kind: ItemKind::Weapon, two_handed: col("2handed") == "1",
                    weapon_class: col("wclass").into(), body_locations: ["BodyLoc1","BodyLoc2"].map(|k| types.get(ty,k).into()) },
                identified: true, bitfield1: col("bitfield1").parse().unwrap(),
                stats: [("mindamage","mindam"), ("maxdamage","maxdam"), ("secondary_mindamage","2handmindam"),
                    ("secondary_maxdamage","2handmaxdam")].into_iter().filter_map(|(stat,k)|
                        Some((stat.to_owned(), col(k).parse().ok()?))).collect() }
        };
        let barrier = 20 * grid.width as usize + 15;
        for mask in [nav::mask::DOOR, nav::mask::MISSILE_BARRIER, nav::mask::BLANK] {
            grid.flags[barrier] = mask;
            assert_eq!(roster.admit_iron(&weapon("ssd"), owner, &grid).unwrap_err(), "Iron Golem item is out of sight");
        }
        grid.flags[barrier] = 0;
        assert!(bound_actor::visible(owner, at, &grid));
        let mut enemies = UnitRegistry::new();
        enemies.set_damage_tables(Some(units::DamageTables::default()), D2Seed::for_unit(37, 1));
        let mut fallen = monsters::kind_from_tables(UnitKind::blank("fallen1","fallen1"),
            &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&mon2)).0;
        fallen.hp_range = [512; 2];
        let hostile_kind = enemies.add_kind(fallen);
        let hp = |r: &Roster, id| r.actors.unit(id).unwrap().hp256;
        let mut support = SupportFrame::default();
        let (key, effect) = holy_fire::fx::plan(&read, crate::classfx::GolemAura::IronThorns);
        let effect = effect.unwrap();
        assert_eq!(key, 0x1160_b401);
        assert!(effect.program.to_lowercase().ends_with("/fx_thorns_overlay.particles"));
        assert!(!read(&effect.program).unwrap().is_empty());
        let states = Tsv::parse(&excel("states"));
        let state = states.rows.iter().find(|r| states.get(r,"state") == "thorns").unwrap();
        assert_eq!(["*ID","overlay1","overlay2","onsound"].map(|k| states.get(state,k)),
            ["36","aura_thorns_front","aura_thorns_back","paladin_aura_thorns"]);
        let onset = |id| crate::classfx::take_monster_curse_sounds().into_iter()
            .filter(|&(skill, actor, pos, sound)| (skill, actor, pos, sound) == (90, id, at, "paladin_aura_thorns")).count();
        let mut last_layer: Option<crate::map_particles::castapi::EffectUnit> = None;
        let mut previous = None;
        for (code, range) in [("ssd",[9,26]), ("gax",[9,30]), ("2hs",[8,17])] {
            let item = weapon(code);
            let friendly = roster.iron_if(&item, &grid, |mana| mana == 35 << 8).unwrap();
            let id = friendly & !FRIENDLY_BIT;
            if let Some(old) = &last_layer { assert_eq!(old.motion.end_s(), Some(0.)); }
            assert_eq!(onset(friendly), 1);
            let (token, layer) = holy_fire::fx::pending(&roster).unwrap();
            assert_eq!(layer.anchor, at);
            assert!(layer.running_for_life && layer.hide_at_end && layer.life_s.is_infinite());
            assert_eq!(layer.motion.end_s(), None);
            assert!(holy_fire::fx::mark_published(&mut roster, &token));
            assert!(!holy_fire::fx::mark_published(&mut roster, &token));
            assert!(holy_fire::fx::pending(&roster).is_none());
            assert_eq!(roster.pets.len(), 1);
            assert_ne!(previous, Some(id));
            previous = Some(id);
            let pet = &roster.pets[0];
            assert_eq!(pet.equipment.as_ref(), Some(&item));
            assert_eq!(roster.actors.unit(id).unwrap().pos, item.pos);
            let Attack::Iron { base, bonus_armor, thorns256 } = pet.spec.attack else { panic!("missing Iron A1") };
            assert_eq!((base, bonus_armor, thorns256), (range.map(|n| n << 8), 105, 27 << 8));
            let cap = pet.max_life256;
            assert_eq!(pet.golem_regen256, 57);
            roster.actors.companion_melee_contact(id, 32 << 8, None, false);
            let wounded = hp(&roster, id);
            assert_eq!(wounded, cap - (32 << 8));
            roster.advance_actor_frames(1., false);
            assert_eq!(hp(&roster, id), wounded + 1425);
            let target = enemies.spawn(hostile_kind, [42., 0., 40.], 0.);
            let start = enemies.unit(target).unwrap().hp256;
            let mut tick = |r: &mut Roster, e: &mut UnitRegistry, dt| {
                r.tick(e, &grid, at, dt, false, &|_,_| Some(0.), &mut support)
            };
            roster.actors.set_mode(id, Mode::Neutral);
            roster.pets[0].seed = D2Seed { lo: 0, hi: 80 };
            tick(&mut roster, &mut enemies, 0.01);
            assert_eq!(roster.pets[0].wait, 10. / 25.);
            assert_eq!(enemies.unit(target).unwrap().hp256, start);
            roster.pets[0].seed = D2Seed { lo: 0, hi: 79 };
            for _ in 0..100 {
                tick(&mut roster, &mut enemies, 0.04);
                if enemies.unit(target).unwrap().hp256 != start { break }
            }
            let loss = start - enemies.unit(target).unwrap().hp256;
            assert!((base[0]..=base[1]).contains(&loss), "{code} lost {loss} HP256");
            println!("Iron Golem {code}: A1 {range:?}, Fallen lost {loss} HP256, 25 frames regained 1425 HP256");
            enemies.remove(target);
            roster.actors.unit_mut(id).unwrap().pos[0] += 2.;
            tick(&mut roster, &mut enemies, 0.04);
            assert_eq!(layer.motion.path(0.).0, [2., 0., 0.]);
            assert_eq!(onset(friendly), 0);
            last_layer = Some(layer);
        }
        let mut malformed = weapon("2hs");
        malformed.stats.remove("secondary_maxdamage");
        let mut unidentified = weapon("gax");
        unidentified.identified = false;
        for item in [malformed, unidentified] {
            assert!(roster.iron_if(&item, &grid, |_| panic!("charged for ineligible item")).is_err());
        }
        assert!(roster.iron_if(&weapon("ssd"), &grid, |_| false).is_err());
        assert_eq!(Some(roster.pets[0].id), previous);
        assert_eq!(roster.pets[0].equipment.as_ref().unwrap().code, "2hs");
        assert!(crate::classfx::take_monster_curse_sounds().is_empty());
        let layer = last_layer.unwrap();
        assert_eq!(layer.motion.end_s(), None);
        roster.clear();
        assert!(roster.actors.unit(previous.unwrap()).is_none());
        assert_eq!(layer.motion.end_s(), Some(0.));
        assert!(holy_fire::fx::pending(&roster).is_none());
        let last = roster.iron_if(&weapon("ssd"), &grid, |_| true).unwrap();
        assert_eq!(onset(last), 1);
        let (token, layer) = holy_fire::fx::pending(&roster).unwrap();
        roster.actors.kill(last & !FRIENDLY_BIT, "test", None);
        assert!(!holy_fire::fx::mark_published(&mut roster, &token));
        roster.tick(&mut enemies, &grid, at, 0.04, false, &|_,_| Some(0.), &mut support);
        assert_eq!(layer.motion.end_s(), Some(0.));
    }
}
