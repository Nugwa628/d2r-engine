//! The two Necromancer skills share one stationary actor and one life/footprint owner.
use super::{Roster, UnitKind, xz};
use crate::corpse::{self, LivingHandle};
use crate::map_particles::cast::{Read, SKILLS_TXT, tsv_rows};
use crate::map_units::{UnitId, UnitMode, UnitRegistry};
use d2r_game::missile_collision::{
    MissileRow, MissileTracer, UnknownPolicy, aim_to_cell_q12, cell_of, world_to_q16,
};
use d2r_game::path::{self as nav, Occupancy, UnitSize};
use d2r_game::{skills::Tsv, walkability::CollisionGrid};
use std::collections::BTreeMap;

pub const WALL: u32 = 78;
pub const PRISON: u32 = 88;
pub const ACTOR: &str = "bonewall";
const PRISON_OFFSETS: [[i32; 2]; 12] = [
    [-1, -4], [1, -4], [3, -3], [4, -1], [4, 1], [3, 3],
    [-1, 4], [1, 4], [-3, 3], [-4, -1], [-4, 1], [-3, -3],
];
// Both existing path modes consume NO_PATH. Keep actor and missile collision masks independent.
const FOOTPRINT: u16 = nav::mask::NO_PATH;

pub fn handles(skill: u32) -> bool {
    crate::skill_identity::retail(skill) && matches!(skill, WALL | PRISON)
}

#[derive(Clone, Copy)]
pub enum Aim {
    Ground([f32; 3]),
    Hostile(LivingHandle),
}

impl Aim {
    fn resolve(self, skill: u32, units: &UnitRegistry) -> Result<[f32; 3], &'static str> {
        if !crate::skill_identity::retail(skill) {
            return Err("invalid Bone barrier aim");
        }
        match (skill, self) {
            (WALL, Self::Ground(at)) => Ok(at),
            (PRISON, Self::Hostile(handle)) => corpse::resolve_living(units, handle).map(|unit| unit.pos)
                .ok_or("Bone Prison requires the same living target at release"),
            _ => Err("invalid Bone barrier aim"),
        }
    }
}

#[derive(Default)]
pub(super) struct Barriers {
    source: Option<Source>,
    groups: Vec<Group>,
}

struct Source {
    cast_rows: [BTreeMap<String, String>; 2],
    duration: u64,
    armor: i32,
    level: i32,
    life: i32,
    wall_count: u32,
    maker: MissileRow,
}

impl Source {
    fn read(read: Read) -> Result<Self, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let row = |id| {
            if !crate::skill_identity::retail(id) {
                return Err(format!("Bone barrier skill {id} unavailable"));
            }
            skills.iter().find(|row| row.get("*Id").and_then(|v| v.parse().ok()) == Some(id))
                .ok_or_else(|| format!("Bone barrier skill {id} unavailable"))
        };
        let wall = row(WALL)?;
        let prison = row(PRISON)?;
        let exact = |row: &BTreeMap<String, String>, fields: &[(&str, &str)]| {
            fields.iter().all(|(key, value)| row.get(*key).is_some_and(|actual| actual.trim() == *value))
        };
        for (row, name, mode, do_func) in [(wall, "Bone Wall", "S1", "60"), (prison, "Bone Prison", "NU", "62")] {
            if !exact(row, &[("skill", name), ("charclass", "nec"), ("anim", "SC"), ("summon", ACTOR),
                ("summode", mode), ("srvdofunc", do_func), ("LineOfSight", "4"), ("Param1", "25")])
            {
                return Err(format!("{name} differs from the installed stationary barrier route"));
            }
            crate::classfx::cast_mana_cost256(row, 1)?;
        }
        if !exact(wall, &[("srvmissilea", "bonewallmaker"), ("calc2", "ln34"), ("Param4", "0")])
            || !exact(prison, &[("srvstfunc", "19"), ("SearchEnemyNear", "1")])
        {
            return Err("Bone barrier callbacks differ from the installed route".into());
        }
        let integer = |row: &BTreeMap<String, String>, key: &str| {
            row.get(key).and_then(|v| v.parse::<i32>().ok()).filter(|&v| v > 0)
                .ok_or_else(|| format!("missing Bone barrier field {key}"))
        };
        let monstats = tsv_rows(&read("data/global/excel/monstats.txt")?);
        let actor = monstats.iter().find(|row| exact(row, &[("Id", ACTOR), ("*hcIdx", "344"),
            ("AI", "BoneWall"), ("Align", "1"), ("killable", "1"), ("noRatio", "1"), ("Skill1", "Bone Wall")]))
            .ok_or("installed Bone Wall actor missing")?;
        let life = integer(actor, "minHP")?;
        if integer(actor, "maxHP")? != life {
            return Err("Bone Wall requires a variable base life roll".into());
        }
        let missiles = Tsv::parse(&read(crate::map_particles::cast::MISSILES_TXT)?);
        let maker = MissileRow::find(&missiles, "bonewallmaker").filter(|row| {
            row.id == 207 && row.srv_do_func == 13 && row.collide_type == 8
                && row.vel > 0 && row.accel == 0 && row.size == 1
        }).ok_or("installed Bone Wall maker missing")?;
        let raw = missiles.rows.iter().find(|row| missiles.get(row, "Missile") == "bonewallmaker")
            .ok_or("installed Bone Wall maker row missing")?;
        if missiles.get(raw, "Range").replace(' ', "") != "7+(lvl*2)" {
            return Err("unsupported Bone Wall maker range formula".into());
        }
        Ok(Self {
            cast_rows: [wall.clone(), prison.clone()],
            duration: u64::try_from(integer(wall, "Param2")?).unwrap(),
            armor: integer(actor, "AC")?,
            level: integer(actor, "Level")?,
            life,
            wall_count: u32::try_from(integer(wall, "Param3")? / 2).unwrap(),
            maker,
        })
    }
}

struct Group {
    skill: u32,
    root: UnitId,
    until: u64,
    updated: u64,
    life256: i32,
    members: Vec<UnitId>,
    makers: Vec<(MissileTracer, u32)>,
}

impl Roster {
    pub fn load_barriers(&mut self, read: Read) -> Result<(), String> {
        self.barriers.source = Some(Source::read(read)?);
        Ok(())
    }

    pub(super) fn clear_barriers(&mut self) {
        for group in self.barriers.groups.drain(..) {
            for member in group.members {
                self.actors.remove(member);
            }
        }
    }

    fn barrier_kind(&self) -> Option<(usize, &UnitKind)> {
        self.actors.kinds().iter().enumerate().find(|(_, kind)| {
            kind.monstats == ACTOR && kind.size == [2, 2] && kind.velocity == 0.
                && ["neutral", "skill1", "gethit", "death"].into_iter().all(|name| {
                    kind.clip_seconds.iter().any(|(clip, seconds)| clip == name && *seconds > 0.)
                })
        })
    }

    pub fn barrier_ready(&self) -> bool {
        self.barriers.source.is_some() && self.barrier_kind().is_some()
    }

    pub fn barrier_preflight(
        &self,
        skill: u32,
        aim: Aim,
        owner: [f32; 3],
        grid: &CollisionGrid,
        units: &UnitRegistry,
    ) -> Result<(), String> {
        let _ = self.barrier_request(skill, aim, owner, grid, units)?;
        Ok(())
    }

    fn barrier_request(
        &self,
        skill: u32,
        aim: Aim,
        owner: [f32; 3],
        grid: &CollisionGrid,
        units: &UnitRegistry,
    ) -> Result<(nav::Cell, i32, i32), String> {
        if !self.barrier_ready() {
            return Err("Bone Wall actor or source rows unavailable".into());
        }
        let source = self.barriers.source.as_ref().unwrap();
        let at = aim.resolve(skill, units)?;
        if !owner.into_iter().chain(at).all(f32::is_finite)
            || corpse::in_town(units, owner) || corpse::in_town(units, at)
        {
            return Err("Bone barrier requires a non-town target and caster".into());
        }
        let center = nav::cell_of(xz(at));
        let origin = nav::cell_of(xz(owner));
        if ![origin, center].into_iter().all(|[x, z]| {
            x >= 0 && z >= 0 && (x as u32) < grid.width && (z as u32) < grid.height
        }) {
            return Err("Bone barrier is outside the active map".into());
        }
        if crate::map_monsters::collision_ray_trace(
            grid, origin, center, nav::mask::MISSILE_BARRIER,
        ) {
            return Err("Bone barrier target is outside line of sight".into());
        }
        let rank = units.damage_tables().map(|tables| tables.level).filter(|&rank| rank > 0)
            .ok_or("Bone barrier cast rank unavailable")?;
        let row = &source.cast_rows[usize::from(skill == PRISON)];
        let cost = crate::classfx::cast_mana_cost256(row, rank)?;
        if crate::map_player_hit::can_afford_cast_mana(cost) != Some(true) {
            return Err("Bone barrier requires mana".into());
        }
        Ok((center, rank, cost))
    }

    pub fn cast_barrier(
        &mut self,
        skill: u32,
        aim: Aim,
        owner: [f32; 3],
        grid: &CollisionGrid,
        units: &UnitRegistry,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
    ) -> Result<UnitId, String> {
        let (center, rank, cost) = self.barrier_request(skill, aim, owner, grid, units)?;
        let (kind, _) = self.barrier_kind().ok_or("Bone Wall actor unavailable")?;
        let source = self.barriers.source.as_ref().unwrap();
        let life256 = ((i64::from(source.life) * (100 + 25 * i64::from(rank - 1)) * 256) / 100)
            .clamp(256, i64::from(i32::MAX)) as i32;
        let start = self.actors.frame;
        let cells = if skill == WALL {
            vec![center]
        } else {
            PRISON_OFFSETS.into_iter().map(|[dx, dz]| [center[0] + dx, center[1] + dz]).collect()
        };
        let positions = cells.into_iter().filter_map(|cell| {
            placement(cell, owner, &self.actors, units, grid, floor)
        }).collect::<Vec<_>>();
        let root_pos = positions.first().copied().ok_or("Bone barrier has no eligible placement")?;
        if !crate::map_player_hit::spend_player_mana(cost).is_some_and(|(_, _, paid)| paid) {
            return Err("Bone barrier requires mana at release".into());
        }
        let makers = if skill == WALL {
            let start = world_to_q16(root_pos[0], root_pos[2]);
            let [x, z] = cell_of(start);
            let owner_cell = nav::cell_of(xz(owner)).map(i64::from);
            let [mut dx, dz] = [owner_cell[0] - x, owner_cell[1] - z];
            if dx == 0 && dz == 0 {
                dx = 1;
            }
            let range = rank.saturating_mul(2).saturating_add(7);
            [[x - dz, z + dx], [x + dz, z - dx]].into_iter().map(|target| {
                (MissileTracer::new(&source.maker, start, aim_to_cell_q12(start, target), Some(range), UnknownPolicy::Block),
                 source.wall_count)
            }).collect()
        } else {
            Vec::new()
        };
        let members: Vec<_> = positions.into_iter().map(|at| {
            let facing = if skill == WALL {
                0.
            } else {
                ((2 * center[0] + 1) as f32 - at[0]).atan2((2 * center[1] + 1) as f32 - at[2])
            };
            spawn_segment(&mut self.actors, kind, skill, at, facing, life256)
        }).collect();
        let root = members[0];
        self.barriers.groups.push(Group {
            skill, root, until: start + source.duration, updated: start, life256, members, makers,
        });
        Ok(root)
    }

    pub(super) fn advance_barriers(
        &mut self,
        units: &UnitRegistry,
        owner: [f32; 3],
        grid: &CollisionGrid,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
    ) {
        let Some((kind, _)) = self.barrier_kind() else { return };
        let now = self.actors.frame;
        for group in &mut self.barriers.groups {
            if now > group.until || !self.actors.unit(group.root).is_some_and(|unit| unit.live()) {
                group.makers.clear();
                for id in group.members.iter().copied() {
                    if self.actors.unit(id).is_some_and(|unit| unit.live()) {
                        self.actors.kill(id, barrier_name(group.skill), None);
                    }
                }
            }
            for _ in group.updated..now {
                for (maker, quota) in &mut group.makers {
                    let previous = cell_of(maker.pos);
                    let _ = maker.tick(grid, None);
                    let current = cell_of(maker.pos);
                    if *quota > 0 && previous != current
                        && let Some(at) = placement(current.map(|axis| axis as i32), owner, &self.actors, units, grid, floor)
                    {
                        group.members.push(spawn_segment(&mut self.actors, kind, group.skill, at, 0., group.life256));
                        *quota -= 1;
                    }
                }
                group.makers.retain(|(maker, quota)| !maker.done && *quota > 0);
            }
            group.updated = now;
            group.members.retain(|&id| {
                if self.actors.unit(id).is_some_and(|unit| unit.mode == UnitMode::Dead) {
                    self.actors.remove(id);
                }
                self.actors.unit(id).is_some()
            });
        }
        self.barriers.groups.retain(|group| !group.members.is_empty());
    }

    pub(crate) fn barrier_ids(&self) -> impl Iterator<Item = UnitId> + '_ {
        self.barriers.groups.iter().flat_map(|group| group.members.iter().copied())
    }

    pub(crate) fn barrier_life_limit256(&self, id: UnitId) -> Option<i32> {
        self.barriers.groups.iter().find(|group| group.members.contains(&id)).map(|group| group.life256)
    }

    pub(crate) fn barrier_defense(&self) -> Option<(i32, i32)> {
        let source = self.barriers.source.as_ref()?;
        Some((source.armor, source.level))
    }

    pub fn barrier_occupancy(&self, origin: [f32; 2]) -> Occupancy {
        let mut occupancy = Occupancy::default();
        for id in self.barriers.groups.iter().flat_map(|group| group.members.iter()) {
            if let Some(unit) = self.actors.unit(*id).filter(|unit| unit.live()) {
                let pos = [unit.pos[0] - origin[0], unit.pos[2] - origin[1]];
                occupancy.add_unit(nav::cell_of(pos), UnitSize::Small, FOOTPRINT);
            }
        }
        occupancy
    }
}

fn placement(
    cell: nav::Cell,
    owner: [f32; 3],
    friends: &UnitRegistry,
    enemies: &UnitRegistry,
    grid: &CollisionGrid,
    floor: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<[f32; 3]> {
    if nav::blocked(grid, cell, UnitSize::Small, nav::mask::MONSTER_PATH | nav::mask::BLANK)
        || nav::cell_of(xz(owner)) == cell
        || friends.units().iter().chain(enemies.units()).any(|unit| {
            unit.live() && nav::cell_of(xz(unit.pos)) == cell
        })
    {
        return None;
    }
    let [x, z] = cell.map(|value| 2. * value as f32 + 1.);
    let at = [x, floor(x, z).filter(|y| y.is_finite())?, z];
    (!corpse::in_town(enemies, at)).then_some(at)
}

fn spawn_segment(
    actors: &mut UnitRegistry,
    kind: usize,
    skill: u32,
    at: [f32; 3],
    facing: f32,
    life256: i32,
) -> UnitId {
    let id = actors.spawn(kind, at, facing);
    let unit = actors.unit_mut(id).unwrap();
    unit.hp256 = life256;
    unit.hp = life256 >> 8;
    unit.hp_max = (life256 >> 8) + i32::from(life256 & 255 != 0);
    unit.no_xp = true;
    let mode = if skill == WALL { UnitMode::Skill1 } else { UnitMode::Neutral };
    actors.set_mode(id, mode);
    id
}

fn barrier_name(skill: u32) -> &'static str {
    if skill == WALL { "Bone Wall" } else { "Bone Prison" }
}

pub fn occupancy(origin: [f32; 2]) -> Occupancy {
    super::ROSTER.lock().unwrap_or_else(|error| error.into_inner()).barrier_occupancy(origin)
}

pub(crate) fn clip_actors() -> Vec<(crate::map_units::UnitClip, u32, f32)> {
    let roster = super::ROSTER.lock().unwrap_or_else(|error| error.into_inner());
    let owners: BTreeMap<_, _> = roster.barriers.groups.iter().flat_map(|group| {
        group.members.iter().map(|&id| (id, group.skill))
    }).collect();
    if owners.is_empty() {
        return Vec::new();
    }
    roster.clips().into_iter().filter_map(|clip| {
        let id = clip.id & !super::FRIENDLY_BIT;
        let skill = *owners.get(&id)?;
        Some((clip, skill, roster.actors.unit(id)?.facing))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_player_hit as player;
    use crate::map_units::{D2Seed, UnitHitResult};

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_barriers_share_the_stationary_actor_life_and_paths() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|error| error.to_string());
        let mut roster = Roster::new(Vec::new(), 13);
        roster.load_barriers(&read).unwrap();
        let monstats = read("data/global/excel/monstats.txt").unwrap();
        let monstats2 = read("data/global/excel/monstats2.txt").unwrap();
        let (mut kind, _) = crate::map_monsters::kind_from_tables(
            UnitKind::blank(ACTOR, ACTOR),
            &String::from_utf8_lossy(&monstats),
            &String::from_utf8_lossy(&monstats2),
        );
        let entity_path = "data/hd/character/enemy/bonewall.json";
        let (set, clips) = super::super::load_actor(&read, &mut kind, &read(entity_path).unwrap(), entity_path).unwrap();
        kind.clip_seconds = clips.into_iter().map(|clip| {
            let seconds = set.duration(&clip).unwrap();
            (clip, seconds)
        }).collect();
        roster.register(kind);
        assert!(roster.barrier_ready());

        let mut enemies = UnitRegistry::new();
        let skills = read(SKILLS_TXT).unwrap();
        let missiles = read(crate::map_particles::cast::MISSILES_TXT).unwrap();
        let damage = crate::map_monsters::damage_tables(
            &String::from_utf8_lossy(&skills), &String::from_utf8_lossy(&missiles), None, 4,
        ).unwrap();
        enemies.set_damage_tables(Some(damage), D2Seed::for_unit(13, 0));
        let mut hostile = UnitKind::blank("quillrat1", "quillrat");
        hostile.corpse.hostile = true;
        let target_kind = enemies.add_kind(hostile);
        let target = enemies.spawn(target_kind, [65., 0., 65.], 0.);
        let target = LivingHandle::from(enemies.unit(target).unwrap());
        let owner = [33., 0., 65.];
        let mut grid = CollisionGrid {
            width: 80, height: 80, flags: vec![0; 80 * 80], known: vec![1; 80 * 80], sha256: String::new(),
        };
        let floor = |_: f32, _: f32| Some(0.);
        player::note_tables_from(&read);
        player::select_player_mana_class("Necromancer");
        player::with_player(13, |_| ()).unwrap();
        player::set_unlimited_cast_mana(true);

        let aim = Aim::Hostile(target);
        let root = roster.cast_barrier(PRISON, aim, owner, &grid, &enemies, &floor).unwrap();
        assert_eq!(roster.barriers.groups[0].members.len(), PRISON_OFFSETS.len());
        assert_eq!(roster.actors.unit(root).unwrap().mode, UnitMode::Neutral);
        let occ = roster.barrier_occupancy([0.; 2]);
        let lane = nav::WithUnits { base: &grid, units: &occ, ignore: None };
        let cell = [31, 28];
        assert!(nav::blocked(&lane, cell, UnitSize::None, nav::mask::PLAYER_PATH));
        assert!(nav::blocked(&lane, cell, UnitSize::None, nav::mask::MONSTER_PATH));
        assert!(!nav::blocked(&lane, cell, UnitSize::None, nav::mask::MISSILE_BARRIER));
        assert_eq!(roster.actors.unit(root).unwrap().hp256, 8512);
        let root_id = root | super::super::FRIENDLY_BIT;
        assert_ne!(roster.fire_contact(root_id, None, 256, 0, None, false), UnitHitResult::NoUnit);
        assert!(roster.actors.unit(root).unwrap().hp256 < 8512);
        assert_ne!(roster.fire_contact(root_id, None, 65536, 0, None, false), UnitHitResult::NoUnit);
        roster.advance_barriers(&enemies, owner, &grid, &floor);
        assert_eq!(roster.barrier_occupancy([0.; 2]).bits(cell), 0);
        assert!(roster.actors.units().iter().all(|unit| !unit.live()));

        let aim = Aim::Ground([49., 0., 65.]);
        grid.flags[32 * 80 + 21] = nav::mask::MISSILE_BARRIER;
        assert!(roster.cast_barrier(WALL, aim, owner, &grid, &enemies, &floor).is_err());
        grid.flags[32 * 80 + 21] = 0;
        let root = roster.cast_barrier(WALL, aim, owner, &grid, &enemies, &floor).unwrap();
        assert_eq!(roster.actors.unit(root).unwrap().mode, UnitMode::Skill1);
        for _ in 0..20 {
            roster.actors.step_frames(0.04);
            roster.advance_barriers(&enemies, owner, &grid, &floor);
        }
        let group = roster.barriers.groups.iter().find(|group| group.root == root).unwrap();
        assert_eq!(group.members.len(), 9);
        for _ in 0..585 {
            roster.actors.step_frames(0.04);
            roster.advance_barriers(&enemies, owner, &grid, &floor);
            roster.actors.advance(0.04);
        }
        assert_eq!(roster.barrier_occupancy([0.; 2]).bits([24, 32]), 0);
        roster.clear_barriers();
        assert!(roster.actors.units().is_empty());
        player::set_unlimited_cast_mana(false);
    }
}
