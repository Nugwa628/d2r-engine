//! Installed Poison Nova (SrvDo22) releases a ring whose rays carry the skill's poison stats.
use super::battle_cry::text;
use super::ring_presentation::{self, Identity, Layer, Row};
use super::transformed_melee::ManaCost;
use super::{cast, int, sweep_on, BTreeMap, Mutex, Read};
use super::war_cry_presentation::Ray;
use crate::map_particles::cast::MissilePlan;
use crate::map_units::{DamageRule, DamageTables, UnitId, UnitRegistry};
use d2r_game::{missile_collision::MissileRow, skills::Tsv};
use std::sync::Arc;

pub(super) const ID: u32 = 92;
pub(super) const SKILL: &str = "Poison Nova";
pub(super) const MISSILE: &str = "poisonnova";
pub(super) const EVENT: &str = "poison nova";
const IDENTITY: Identity = Identity { id: ID, skill: SKILL, missile: MISSILE, event: EVENT };
const TRAVEL_SOUND: &str = "necromancer_poisonnova";
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);

pub(super) struct Source {
    pub missile: Arc<MissileRow>,
    pub mana: ManaCost,
    visual: Option<Layer>,
    travel_sound: bool,
}

fn source_missile(read: Read, skill: &Row) -> Result<MissileRow, String> {
    let fields = [
        ("skill", SKILL), ("charclass", "nec"), ("anim", "SC"), ("srvdofunc", "22"),
        ("srvmissilea", MISSILE), ("cltdofunc", "25"), ("cltmissilea", MISSILE),
        ("EType", "pois"), ("stsound", "necromancer_poison_cast"),
    ];
    if int(skill, "*Id") != Some(ID as i32)
        || fields.into_iter().any(|(field, expected)| text(skill, field) != expected)
        || ["cltcalc1", "calc1", "SrcDam", "stsounddelay", "stsuccessonly"]
            .into_iter().any(|field| !matches!(text(skill, field), "" | "0"))
        || ["srvmissile", "srvmissileb", "srvmissilec", "aurastate", "auratargetstate", "castoverlay", "stsoundclass"]
            .into_iter().any(|field| !text(skill, field).is_empty())
    {
        return Err("Poison Nova differs from the installed fixed-velocity poison ring".into());
    }
    let table = Tsv::parse(&read(cast::MISSILES_TXT)?);
    let row = MissileRow::find(&table, MISSILE).ok_or("Poison Nova missile missing")?;
    if row.id != 118 || row.skill != SKILL || row.src_damage != 0
        || row.srv_do_func != 1 || row.clt_do_func != 1 || row.srv_dmg_func != 0 || row.srv_hit_func != 0
        || row.clt_hit_func != 0 || row.collide_type != 3 || row.collide_friend || row.to_hit
        || row.explosion || row.always_explode || row.pierce || !row.collide_kill
        || !row.last_collide || !row.next_hit || row.next_delay <= 0 || row.range <= 0 || row.vel <= 0
    {
        return Err("Poison Nova missile differs from the supported table contact".into());
    }
    let raw = table.rows.iter().find(|r| table.get(r, "Missile") == MISSILE).ok_or("Poison Nova missile row missing")?;
    if !matches!(table.get(raw, "VelLev"), "" | "0") {
        return Err("Poison Nova missile requires level-dependent velocity".into());
    }
    Ok(row)
}

fn mana(skill: &Row) -> Result<ManaCost, String> {
    let mut row = skill.clone();
    if text(skill, "lvlmana").is_empty() {
        row.insert("lvlmana".into(), "0".into());
    }
    ManaCost::parse(&row)
}

fn travel_sound(read: Read, missile: &Row) -> Result<bool, String> {
    let table = Tsv::parse(&read("data/global/excel/sounds.txt")?);
    let sound = |name| table.rows.iter().find(|r| table.get(r, "Sound") == name);
    let Some(base) = sound(TRAVEL_SOUND) else { return Ok(false) };
    let hd_name = "necromancer_poisonnova_hd1";
    let Some(hd) = sound(hd_name) else { return Ok(false) };
    Ok(text(missile, "TravelSound") == TRAVEL_SOUND && table.get(base, "Redirect") == hd_name
        && ["HitSound", "ProgSound", "OnDiedSound"].into_iter().all(|field| text(missile, field).is_empty())
        && [("Group Size", "4"), ("Compound", "4"), ("Loop", "0"), ("Tracking", "1"), ("Delay", "0")]
            .into_iter().all(|(key, value)| table.get(hd, key) == value))
}

pub(super) fn load(read: Read, skill: &Row, install: bool) -> Result<MissilePlan, String> {
    let missile = Arc::new(source_missile(read, skill)?);
    let raw = ring_presentation::missile_row(read, MISSILE)?;
    let visual = ring_presentation::filtered_layer(read, &raw, IDENTITY).map(|mut layer| {
        // The player ray supplies the heading. Composing the entity's bind yaw
        // turns the original ribbon axis about 45 degrees away from that ray.
        layer.root = [0., 0., 0., 1.];
        layer.interpolate = true;
        layer
    });
    let plan = visual.as_ref().map(|layer| layer.plan.clone()).map_err(Clone::clone);
    if install {
        let travel_sound = travel_sound(read, &raw).unwrap_or(false);
        if !travel_sound {
            println!("906 classes Poison Nova travel audio WITHHELD (installed route differs)");
        }
        *SOURCE.lock().map_err(|_| "Poison Nova source lock poisoned")? =
            Some(Arc::new(Source { missile, mana: mana(skill)?, visual: visual.ok(), travel_sound }));
    }
    plan
}

pub(super) fn source() -> Option<Arc<Source>> {
    SOURCE.lock().ok()?.clone()
}

/// Fail closed before launch if the registry would use its generic unresolved-damage fallback.
pub(super) fn payload(tables: &DamageTables) -> Option<([i32; 2], i32)> {
    if tables.missile(MISSILE)?.skill != SKILL {
        return None;
    }
    let DamageRule::Table { row, elem: 5, range256 } = tables.rule(SKILL, Some(MISSILE)) else { return None };
    let len = tables.poison_len(SKILL, Some(MISSILE)).filter(|&len| len > 0)?;
    (row == SKILL && range256[0] > 0 && range256[0] <= range256[1]).then_some((range256, len))
}

pub(super) fn release(source: &Source, born: u64, caster: [f32; 3], dirs: &[[f32; 3]]) -> Vec<Arc<Ray>> {
    ring_presentation::release(IDENTITY, source.visual.as_ref(), source.travel_sound,
        born, caster, dirs, source.missile.range)
}

/// Spawn the 64-ray `poisonnova` ring from `origin` at `delay_s`
/// using the installed filtered player layer (`root = [0, 0, 0, 1]`, `Vel 12`, `Range 30`).
pub(super) fn connected_units(
    origin: [f32; 3],
    delay_s: f32,
    grid: Option<&d2r_game::walkability::CollisionGrid>,
) -> Result<Vec<crate::map_particles::castapi::EffectUnit>, String> {
    let source = source().ok_or_else(|| "Poison Nova source unavailable".to_string())?;
    let layer = source.visual.as_ref().ok_or_else(|| "Poison Nova visual layer unavailable".to_string())?;
    let dirs: Vec<[f32; 3]> = (0..crate::map_particles::diablo::RING_X.len())
        .map(crate::map_particles::diablo::ring_dir)
        .collect();
    let contacts: Vec<Option<d2r_game::missile_collision::Contact>> = match grid {
        Some(grid) => cast::trace_dirs(grid, &source.missile, origin, &dirs).into_iter().map(Some).collect(),
        None => vec![None; dirs.len()],
    };
    let delay = delay_s.max(0.);
    let speed = layer.plan.speed_world_per_s;
    let range_s = layer.plan.range_s();
    let mut units = Vec::with_capacity(dirs.len());
    for (dir, contact) in dirs.into_iter().zip(contacts) {
        let life_s = cast::wall_range_s(contact.as_ref(), range_s);
        units.push(crate::map_particles::castapi::EffectUnit {
            missile: None,
            program: layer.plan.program.clone(),
            anchor: origin,
            delay_s: delay,
            life_s,
            offset: layer.plan.offset,
            track: None,
            missile_frames: Some((layer.plan.range_frames, crate::map_particles::diablo::CLASSIC_HZ)),
            motion: Arc::new(crate::map_particles::castapi::Straight { dir, speed, range_s: life_s }),
            running_for_life: true,
            hide_at_end: layer.hard_kill,
            light: true,
            label: MISSILE.into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        });
    }
    if source.travel_sound {
        crate::map_particles::castapi::push_life(crate::map_particles::castapi::LifeEvent {
            skill: ID,
            missile: MISSILE.into(),
            world: origin,
            life_s: range_s,
            after_cast_s: delay,
            program: layer.plan.program.clone(),
            live_end: false,
        });
    }
    Ok(units)
}

#[derive(Default)]
pub(super) struct Observations(BTreeMap<UnitId, Observation>);

struct Observation {
    until: u64,
    rate: i32,
    lowest_hp256: i32,
}

impl Observations {
    pub(super) fn contact(&mut self, registry: &UnitRegistry, id: u32, born: u64, ray: usize) {
        if !sweep_on() {
            return;
        }
        let Some(unit) = registry.units().iter().find(|unit| unit.id as u32 == id) else { return };
        let Some(poison) = registry.poison_of(unit.id).filter(|poison| poison.skill == SKILL) else {
            println!("906 classes poison nova contact without state {}", serde_json::json!({
                "cast_tick": born, "unit": unit.id, "monstats": unit.monstats, "registry_tick": registry.frame,
                "hp256": unit.hp256, "alive": unit.live(),
            }));
            return;
        };
        let observation = Observation { until: poison.until, rate: poison.rate256, lowest_hp256: unit.hp256 };
        self.0.insert(unit.id, observation);
        println!("906 classes poison nova contact {}", serde_json::json!({
            "cast_tick": born, "unit": unit.id, "monstats": unit.monstats, "ray": ray,
            "registry_tick": registry.frame, "hp256": unit.hp256, "rate256": poison.rate256, "until": poison.until,
        }));
    }

    pub(super) fn update(&mut self, registry: &UnitRegistry) {
        self.0.retain(|&id, observation| {
            let unit = registry.unit(id);
            let active = registry.poison_of(id).is_some_and(|poison| poison.skill == SKILL);
            if active {
                if let Some(unit) = unit {
                    observation.lowest_hp256 = observation.lowest_hp256.min(unit.hp256);
                }
            } else {
                println!("906 classes poison nova state end {}", serde_json::json!({
                    "unit": id, "registry_tick": registry.frame, "due": observation.until, "rate256": observation.rate,
                    "alive": unit.is_some_and(|unit| unit.live()), "hp256": unit.map(|unit| unit.hp256),
                    "lowest_active_hp256": observation.lowest_hp256,
                }));
            }
            active
        });
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classfx::tsv_rows;

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_poison_nova_uses_the_player_layer_and_source_mana() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let rows = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let skill = rows.iter().find(|row| text(row, "skill") == SKILL).unwrap();
        let missile = source_missile(&read, skill).unwrap();
        assert_eq!((missile.id, missile.vel, missile.range, missile.next_delay), (118, 12, 30, 4));
        assert_eq!(mana(skill).unwrap().cost256(20), 20 << 8);
        let raw = ring_presentation::missile_row(&read, MISSILE).unwrap();
        let layer = ring_presentation::filtered_layer(&read, &raw, IDENTITY).unwrap();
        assert!(layer.plan.program.ends_with("/fx_poison_nova.particles"));
        assert_eq!(layer.root, [0., 0.3826834, 0., 0.9238795]);
        assert!(!layer.hard_kill);
        assert!(travel_sound(&read, &raw).unwrap());
        load(&read, skill, true).unwrap();
        assert_eq!(source().unwrap().visual.as_ref().unwrap().root, [0., 0., 0., 1.]);
        let timelines = super::super::json_of(&read, "data/hd/character/player/necromancer/animation/combined.timelines").unwrap();
        assert!((cast::clip_release(&timelines, "hth_cast").unwrap().time - 0.3).abs() < 1e-6);
    }
}
