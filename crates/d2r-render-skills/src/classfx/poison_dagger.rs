//! Ordinary Necromancer Poison Dagger with the mounted plain dagger.
use super::battle_cry::text;
use super::transformed_melee::{Defense, defend};
use super::{
    CasterPlan, MissilePlan, Read, cast, clip_plan, int, named_overlay,
    sweep_on, tsv_rows,
};
use crate::corpse::{LivingHandle, pressed_living, resolve_living};
use crate::map_monsters::{MASK_PLAYER_FLYING, units_test_collision};
use crate::map_particles::castapi::{
    collision,
    diabskills::{ANIMDATA, read_animdata, event_tick},
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_player_hit::{
    chance_to_hit, player_level, roll_to_hit, spend_player_mana,
};
use crate::map_units::{
    D2Seed, DamageRule, PLAYER_SIZE, Unit, UnitRegistry, apply_ratio,
    in_melee_range, with_units,
};
use crate::weaponcast::MountedWeaponStats;
use d2r_game::{path::cell_of, walkability::CollisionGrid};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

pub const ID: u32 = 73;
const NAME: &str = "Poison Dagger";
const CLIP: &str = "1ht_attack1";
type Row = BTreeMap<String, String>;
static SOURCE: Mutex<Option<Arc<Source>>> = Mutex::new(None);
static SESSION: Mutex<Session> = Mutex::new(Session {
    pending: None,
    seed: None,
});

struct Source {
    skill: Row,
    strength: i32,
    dexterity: i32,
    base_attack: i32,
    to_hit: [i32; 2],
    due_ticks: u32,
    defense: BTreeMap<String, Defense>,
    shields: BTreeSet<String>,
    poison_start: Option<(CasterPlan, f32)>,
}

struct Session {
    pending: Option<(u64, Strike)>,
    seed: Option<D2Seed>,
}

pub struct Strike {
    source: Arc<Source>,
    grid: Arc<CollisionGrid>,
    target: LivingHandle,
    weapon: MountedWeaponStats,
}

fn load_source(read: Read, skill: &Row) -> Result<Source, String> {
    let fields = [
        ("skill", NAME),
        ("charclass", "nec"),
        ("anim", "A1"),
        ("itypea1", "knif"),
        ("srvstfunc", "16"),
        ("srvdofunc", "32"),
        ("AttackNoMana", "1"),
        ("TargetableOnly", "1"),
        ("SrcDam", "128"),
        ("EType", "pois"),
        ("calc1", "0"),
        ("calc4", "0"),
        ("range", "h2h"),
    ];
    if int(skill, "*Id") != Some(ID as i32)
        || fields
            .into_iter()
            .any(|(key, value)| text(skill, key) != value)
    {
        return Err("Poison Dagger does not match the installed melee-and-poison route".into());
    }
    let stats = tsv_rows(&read("data/global/excel/charstats.txt")?);
    let necro = stats
        .iter()
        .find(|row| text(row, "class") == "Necromancer")
        .ok_or("Necromancer charstats missing")?;
    let dexterity = int(necro, "dex").ok_or("Necromancer base dexterity missing")?;
    let strength = int(necro, "str").ok_or("Necromancer base strength missing")?;
    let base_attack =
        5 * dexterity - 35 + int(necro, "ToHitFactor").ok_or("Necromancer ToHitFactor missing")?;
    let to_hit = [
        int(skill, "ToHit").ok_or("Poison Dagger ToHit missing")?,
        int(skill, "LevToHit").ok_or("Poison Dagger LevToHit missing")?,
    ];
    let action = read_animdata(&read(ANIMDATA)?, "NEA11HT")?;
    let frames: Vec<_> = action
        .events
        .iter()
        .filter(|&&(frame, event)| frame < action.frames && event == 1)
        .collect();
    let [frame] = frames.as_slice() else {
        return Err("Necromancer dagger has no unique attack event".into());
    };
    let due_ticks = event_tick(frame.0, action.speed)
        .ok_or("Necromancer dagger attack speed unavailable")?;
    let monsters = tsv_rows(&read("data/global/excel/monstats.txt")?);
    let levels = tsv_rows(&read("data/global/excel/monlvl.txt")?);
    let armor = tsv_rows(&read("data/global/excel/armor.txt")?);
    let shields = armor
        .iter()
        .filter(|row| text(row, "type") == "shie")
        .map(|row| text(row, "code").to_owned())
        .collect();
    Ok(Source {
        skill: skill.clone(),
        strength,
        dexterity,
        base_attack,
        to_hit,
        due_ticks,
        defense: defend(&monsters, &levels),
        shields,
        poison_start: None,
    })
}

fn poison_overlay(
    read: Read,
    states: &[Row],
    overlays: &[Row],
) -> Result<(CasterPlan, f32), String> {
    let state = states
        .iter()
        .find(|s| text(s, "state") == "poison")
        .ok_or("missing poison state")?;
    let name = text(state, "castoverlay");
    let row = overlays
        .iter()
        .find(|o| text(o, "overlay") == name)
        .ok_or("missing poison castoverlay")?;
    let rate = int(row, "AnimRate")
        .filter(|r| *r > 0)
        .ok_or("invalid poison overlay rate")?;
    let file = text(row, "Filename")
        .replace('\\', "/")
        .to_ascii_lowercase();
    let dcc = read(&format!("data/global/overlays/{file}.dcc"))?;
    let header = dcc
        .get(..7)
        .filter(|h| h[..3] == [0x74, 6, 1])
        .ok_or("invalid poison overlay DCC")?;
    let frames = u32::from_le_bytes(header[3..7].try_into().unwrap());
    if frames == 0 {
        return Err("empty poison overlay DCC".into());
    }
    // The client advances the DCC's Q8 frame by AnimRate << 4 per classic tick.
    let life_s = (u64::from(frames) * 16).div_ceil(rate as u64) as f32 / CLASSIC_HZ;
    Ok((named_overlay(read, name, overlays)?, life_s))
}

pub(super) fn load(
    read: Read,
    row: &Row,
    states: &[Row],
    overlays: &[Row],
    install: bool,
) -> Result<MissilePlan, String> {
    let mut plan = clip_plan(ID, NAME, "", 0.);
    let source = load_source(read, row).map(|mut source| {
        match poison_overlay(read, states, overlays) {
            Ok((overlay, life_s)) => {
                plan = clip_plan(ID, NAME, &overlay.program, life_s);
                plan.entity = overlay.definition.clone();
                plan.offset = overlay.offset;
                source.poison_start = Some((overlay, life_s));
            }
            Err(error) if install => eprintln!("Poison Dagger victim overlay unavailable: {error}"),
            Err(_) => {}
        }
        Arc::new(source)
    });
    if install {
        *SOURCE.lock().unwrap_or_else(|e| e.into_inner()) = source.as_ref().ok().cloned();
    }
    source.map(|_| plan)
}

impl Source {
    fn block_rate(&self, defense: &Defense, registry: &UnitRegistry, unit: &Unit) -> i32 {
        match defense.shield_override {
            1 => defense.block_rate,
            0 if unit
                .component_code(registry.kind(unit.kind), 7)
                .is_some_and(|code| code != "tch" && self.shields.contains(code)) =>
            {
                defense.block_rate
            }
            _ => 0,
        }
    }

    fn physical(&self, weapon: &MountedWeaponStats) -> [i32; 2] {
        let percent =
            self.strength * weapon.str_bonus / 100 + self.dexterity * weapon.dex_bonus / 100;
        weapon.damage.map(|base| {
            let base256 = base << 8;
            base256 + apply_ratio(base256, percent, 100)
        })
    }
}

fn can_strike(
    registry: &UnitRegistry,
    unit: &Unit,
    grid: &CollisionGrid,
    origin: [f32; 3],
    source: &Source,
    weapon: &MountedWeaponStats,
) -> Result<(), &'static str> {
    if !unit.targetable() || crate::corpse::in_town(registry, unit.pos) {
        return Err("Poison Dagger requires a living hostile outside town");
    }
    let [at, target] = [origin, unit.pos].map(|p| cell_of([p[0], p[2]]));
    if !in_melee_range(
        at,
        target,
        PLAYER_SIZE,
        unit.size[0],
        weapon.range_adder as u32,
        1,
    ) {
        return Err("Poison Dagger target is out of melee reach");
    }
    if units_test_collision(
        grid,
        at,
        PLAYER_SIZE,
        target,
        unit.size[0],
        MASK_PLAYER_FLYING,
    ) {
        return Err("Poison Dagger approach is obstructed");
    }
    if !source.defense.contains_key(&unit.monstats) {
        return Err("Poison Dagger target defense unresolved");
    }
    Ok(())
}

pub fn prepare(
    weapon: MountedWeaponStats,
    origin: [f32; 3],
    clip: &str,
    clip_s: f32,
) -> Result<Strike, &'static str> {
    let source = SOURCE
        .lock()
        .ok()
        .and_then(|source| source.clone())
        .ok_or("Poison Dagger source unavailable")?;
    if clip != CLIP
        || source.due_ticks as f32 / CLASSIC_HZ > clip_s
        || (
            weapon.code.as_str(),
            weapon.item_type.as_str(),
            weapon.family.as_str(),
        ) != ("dgr", "knif", "1ht")
        || weapon.damage[0] <= 0
        || weapon.damage[1] < weapon.damage[0]
        || weapon.range_adder < 0
    {
        return Err("Poison Dagger requires the ready installed dagger and its attack clip");
    }
    let grid = collision().ok_or("Poison Dagger collision grid missing")?;
    with_units(|registry| Strike::from_press(registry, source, grid, origin, weapon))
}

fn tick_now() -> u64 {
    (cast::clock(0.) * f64::from(CLASSIC_HZ) + 1e-6)
        .floor()
        .max(0.) as u64
}

pub fn begin(strike: Strike) {
    if let Ok(mut session) = SESSION.lock() {
        let due = tick_now() + u64::from(strike.source.due_ticks);
        session.pending = Some((due, strike));
    }
}

pub(super) fn cancel() {
    if let Ok(mut session) = SESSION.lock() {
        session.pending = None;
    }
}

pub fn tick(caster: Option<[f32; 3]>, action: Option<&str>) {
    let Ok(mut session) = SESSION.lock() else {
        return;
    };
    let Some(caster) = caster.filter(|_| action == Some(CLIP)) else {
        session.pending = None;
        return;
    };
    let Some((_, strike)) = session.pending.take_if(|(due, _)| *due <= tick_now()) else {
        return;
    };
    let seed = session
        .seed
        .get_or_insert_with(|| D2Seed::for_unit(u64::from(ID), 0));
    let contact = with_units(|registry| {
        strike.release(registry, caster, seed, |cost| {
            spend_player_mana(cost).map(|(_, _, paid)| paid)
        })
    });
    match contact {
        Ok((_, Some(event))) => super::ring_presentation::enqueue(event),
        Ok((_, None)) => {}
        Err(reason) => println!("906 classes Poison Dagger contact WITHHELD ({reason})"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Contact {
    Miss,
    Block,
    Hit,
}

impl Strike {
    fn from_press(
        registry: &UnitRegistry,
        source: Arc<Source>,
        grid: Arc<CollisionGrid>,
        origin: [f32; 3],
        weapon: MountedWeaponStats,
    ) -> Result<Self, &'static str> {
        let target = pressed_living(ID).ok_or("Poison Dagger requires a selected hostile")?;
        let unit = resolve_living(registry, target).ok_or("Poison Dagger target left")?;
        can_strike(registry, unit, &grid, origin, &source, &weapon)?;
        Ok(Self {
            source,
            grid,
            target,
            weapon,
        })
    }

    fn release(
        &self,
        registry: &mut UnitRegistry,
        caster: [f32; 3],
        seed: &mut D2Seed,
        pay: impl FnOnce(i32) -> Option<bool>,
    ) -> Result<(Contact, Option<super::ring_presentation::Presentation>), &'static str> {
        let target = self.target.id;
        let unit = resolve_living(registry, self.target).ok_or("Poison Dagger target left")?;
        can_strike(
            registry,
            unit,
            &self.grid,
            caster,
            &self.source,
            &self.weapon,
        )?;
        let defense = &self.source.defense[&unit.monstats];
        let block_rate = self.source.block_rate(defense, registry, unit);
        let hp = unit.hp256;
        let tables = registry
            .damage_tables()
            .ok_or("Poison Dagger damage tables unavailable")?;
        let rank = tables.level;
        let DamageRule::Table {
            row,
            elem: 5,
            range256,
        } = tables.rule(NAME, None)
        else {
            return Err("Poison Dagger poison rate is unavailable");
        };
        let length = tables
            .poison_len(NAME, None)
            .filter(|&length| length > 0)
            .ok_or("Poison Dagger duration is unavailable")?;
        if row != NAME || range256[0] <= 0 || range256[1] < range256[0] {
            return Err("Poison Dagger poison payload differs from its installed table");
        }
        let cost = super::cast_mana_cost256(&self.source.skill, rank)
            .map_err(|_| "Poison Dagger mana formula unresolved")?;
        let paid = pay(cost).ok_or("Poison Dagger resource unavailable")?;
        let [base, per_rank] = self.source.to_hit;
        let base_armor = registry.battle_cry_defense(target, defense.armor);
        let hit = chance_to_hit(
            self.source.base_attack,
            if paid {
                base + (rank - 1) * per_rank
            } else {
                0
            },
            base_armor,
            player_level(),
            defense.level,
        );
        let damage = self.source.physical(&self.weapon);
        let outcome = if !roll_to_hit(seed, hit) {
            Contact::Miss
        } else if block_rate > 0
            && registry
                .unit_mut(target)
                .unwrap()
                .corpse_seed
                .roll_limited(100)
                < block_rate as u32
        {
            // Only a successful attack advances the eligible defender's unit seed.
            registry.set_mode(target, crate::map_units::UnitMode::Block);
            Contact::Block
        } else {
            Contact::Hit
        };
        let landed = outcome == Contact::Hit;
        let already_poisoned = registry.is_poisoned(target);
        let result = if landed && paid {
            Some(registry.damage_poison_strike(target, NAME, damage, range256, length))
        } else if landed {
            Some(registry.damage_physical_table(target, "Attack", None, damage))
        } else {
            None
        };
        if sweep_on() {
            println!(
                "906 classes poison dagger {}",
                serde_json::json!({
                    "id": target, "equipped": self.weapon.code, "rank": rank, "paid": paid, "chance": hit,
                    "landed": landed, "contact": format!("{outcome:?}"), "block_chance": block_rate, "result": format!("{result:?}"), "before256": hp,
                    "after256": registry.unit(target).map(|unit| unit.hp256),
                })
            );
        }
        if already_poisoned || !registry.is_poisoned(target) {
            return Ok((outcome, None));
        }
        let Some((overlay, life_s)) = &self.source.poison_start else {
            return Ok((outcome, None));
        };
        let Some(victim) = registry.unit(target) else {
            return Ok((outcome, None));
        };
        let unit = crate::map_particles::castapi::EffectUnit {
            missile: None,
            program: overlay.program.clone(),
            anchor: victim.pos,
            delay_s: 0.,
            life_s: *life_s,
            offset: overlay.offset,
            track: None,
            missile_frames: None,
            motion: Arc::new(
                crate::map_particles::castapi::state::FollowUnit::for_life(victim),
            ),
            running_for_life: true,
            hide_at_end: overlay.hard_kill_on_destroy,
            light: true,
            label: overlay.overlay.clone(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        Ok((
            outcome,
            Some(super::ring_presentation::Presentation {
                skill: ID,
                name: NAME,
                missile: None,
                event: "poisonhit",
                clock: registry.frame,
                target: Some(target),
                units: vec![unit],
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_poison_dagger_press_hit_miss_fallback_and_state_presentation() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let row = skills
            .iter()
            .find(|row| int(row, "*Id") == Some(ID as i32))
            .unwrap();
        let mut source = load_source(&read, row).unwrap();
        assert_eq!(
            (source.strength, source.dexterity, source.base_attack),
            (15, 25, 80)
        );
        assert_eq!((source.due_ticks, source.to_hit), (9, [30, 20]));
        let weapons = tsv_rows(&read("data/global/excel/weapons.txt").unwrap());
        let dagger = weapons
            .iter()
            .find(|row| text(row, "code") == "dgr")
            .unwrap();
        let val = |key| int(dagger, key).unwrap();
        let weapon = MountedWeaponStats {
            code: text(dagger, "code").to_owned(),
            item_type: text(dagger, "type").to_owned(),
            family: text(dagger, "wclass").to_owned(),
            damage: [val("mindam"), val("maxdam")],
            str_bonus: val("StrBonus"),
            dex_bonus: val("DexBonus"),
            range_adder: int(dagger, "rangeadder").unwrap_or(0),
        };
        assert_eq!(source.physical(&weapon), [330, 1320]);
        assert_eq!(super::super::cast_mana_cost256(row, 1).unwrap(), 3 * 256);

        let states = tsv_rows(&read("data/global/excel/states.txt").unwrap());
        let overlays = tsv_rows(&read("data/global/excel/overlay.txt").unwrap());
        let plan = load(&read, row, &states, &overlays, false).unwrap();
        let overlay = poison_overlay(&read, &states, &overlays).unwrap();
        assert_eq!(plan.program, overlay.0.program);
        assert!(plan.program.ends_with("/poisonhit/fx_poison_hit.particles"));
        assert_eq!(plan.range_frames, 16.);
        let dcc = read("data/global/overlays/expansion/poisonhit.dcc").unwrap();
        assert_eq!(u32::from_le_bytes(dcc[3..7].try_into().unwrap()), 8);
        let program =
            d2r_particles::pvm::EffectProgram::bind(&read(&plan.program).unwrap()).unwrap();
        assert!(program.unresolved_functions.is_empty());
        let layers = program.layers.len();
        let captures = d2r_particles::pvm::capture::plan(&program).unwrap();
        let lights =
            crate::map_particle_lights::light_renderers(&program, &captures).unwrap();
        let mut instance =
            cast::new_instance(Arc::new(program), Default::default()).unwrap();
        let mut peak = 0;
        for _ in 0..39 {
            instance.tick_frame(1. / 60.).unwrap();
            let live: usize = instance
                .pools
                .iter()
                .map(|pool| pool.particles.iter().filter(|p| !p.is_dead()).count())
                .sum();
            peak = peak.max(live);
        }
        assert!(peak > 0);
        source.poison_start = Some(overlay);
        let source = Arc::new(source);
        let mut bytes = b"BMCOL151".to_vec();
        bytes.extend(64u32.to_le_bytes());
        bytes.extend(64u32.to_le_bytes());
        bytes.extend([0; 4096]);
        bytes.extend([1; 4096]);
        let grid = Arc::new(CollisionGrid::from_bmcol(&bytes).unwrap());
        let mut reg = UnitRegistry::new();
        let mut kind = crate::map_units::UnitKind::blank("zombie1", "zombie");
        kind.corpse.hostile = true;
        kind.hp_range = [100; 2];
        let k = reg.add_kind(kind.clone());
        kind.monstats = "zombie2".into();
        kind.resist[5] = 100;
        let immune = reg.add_kind(kind);
        let caster = [49., 0., 51.];
        let pos = [51., 0., 51.];
        let victim = reg.spawn(k, pos, 0.);
        let other = reg.spawn(k, pos, 0.);
        let immune = reg.spawn(immune, pos, 0.);
        let tables = crate::map_monsters::damage_tables(
            &String::from_utf8_lossy(&read(cast::SKILLS_TXT).unwrap()),
            &String::from_utf8_lossy(&read(cast::MISSILES_TXT).unwrap()),
            None,
            1,
        )
        .unwrap();
        reg.set_damage_tables(Some(tables), D2Seed::for_unit(1, 73));
        let press = |reg: &UnitRegistry| {
            Strike::from_press(reg, source.clone(), grid.clone(), caster, weapon.clone())
        };
        let handle = |reg: &UnitRegistry, id| LivingHandle {
            id,
            life_generation: reg.unit(id).unwrap().life_generation,
        };
        let target = handle(&reg, victim);
        assert!(press(&reg).is_err());
        assert!(crate::corpse::with_living_press(86, Some(target), || press(&reg)).is_err());
        let strike = crate::corpse::with_living_press(ID, Some(target), || press(&reg)).unwrap();
        let hit = || D2Seed { lo: 0, hi: 0 };
        let miss = || D2Seed { lo: 0, hi: 99 };
        let paid = |cost| {
            assert_eq!(cost, 3 * 256);
            Some(true)
        };
        let initial = reg.unit(victim).unwrap().hp256;
        let unshielded_seed = reg.unit(victim).unwrap().corpse_seed;
        assert!(matches!(
            strike.release(&mut reg, caster, &mut miss(), paid).unwrap(),
            (Contact::Miss, None)
        ));
        assert_eq!(reg.unit(victim).unwrap().hp256, initial);
        assert!(!reg.is_poisoned(victim));
        assert!(
            strike
                .release(&mut reg, caster, &mut hit(), |_| Some(false))
                .unwrap()
                .1
                .is_none()
        );
        let after_plain = reg.unit(victim).unwrap().hp256;
        assert!(initial > after_plain && !reg.is_poisoned(victim));
        let start = strike
            .release(&mut reg, caster, &mut hit(), paid)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(reg.unit(victim).unwrap().corpse_seed, unshielded_seed);
        let after_strike = reg.unit(victim).unwrap().hp256;
        assert_eq!(
            (start.target, start.event, start.units.len()),
            (Some(victim), "poisonhit", 1)
        );
        assert_eq!(start.units[0].anchor, pos);
        assert_eq!(start.units[0].program, plan.program);
        assert!(!start.units[0].hide_at_end);
        assert!(start.units[0].light);
        assert_eq!(reg.unit(other).unwrap().hp256, initial);
        assert!(!reg.is_poisoned(other) && after_strike < after_plain);
        let poison = reg.poison_of(victim).unwrap().clone();
        assert!((36..=80).contains(&poison.rate256));
        assert_eq!(poison.until - reg.frame, 50);
        reg.step_frames(0.041);
        assert_eq!(
            reg.unit(victim).unwrap().hp256,
            after_strike - poison.rate256
        );
        assert!(
            strike
                .release(&mut reg, caster, &mut hit(), paid)
                .unwrap()
                .1
                .is_none()
        );
        let immune_strike =
            crate::corpse::with_living_press(ID, Some(handle(&reg, immune)), || press(&reg))
                .unwrap();
        assert!(
            immune_strike
                .release(&mut reg, caster, &mut hit(), paid)
                .unwrap()
                .1
                .is_none()
        );
        assert!(!reg.is_poisoned(immune));
        reg.unit_mut(other).unwrap().hp = 1;
        reg.unit_mut(other).unwrap().hp256 = 256;
        let lethal =
            crate::corpse::with_living_press(ID, Some(handle(&reg, other)), || press(&reg))
                .unwrap();
        assert!(
            lethal
                .release(&mut reg, caster, &mut hit(), paid)
                .unwrap()
                .1
                .is_none()
        );
        assert!(!reg.unit(other).unwrap().live());
        assert!(!reg.is_poisoned(other));
        reg.unit_mut(victim).unwrap().pos = [99., 0., 99.];
        assert!(
            strike
                .release(&mut reg, caster, &mut hit(), |_| panic!("out of reach"))
                .is_err()
        );
        reg.unit_mut(victim).unwrap().pos = pos;
        reg.unit_mut(victim).unwrap().life_generation = crate::corpse::next_generation();
        assert!(
            strike
                .release(&mut reg, caster, &mut hit(), |_| panic!("stale life"))
                .is_err()
        );
        reg.remove(victim);
        assert!(
            strike
                .release(&mut reg, caster, &mut hit(), |_| panic!("removed"))
                .is_err()
        );
        println!(
            "dagger 73 victim {victim} HP256 {initial} -> {after_plain} (unpaid) -> {after_strike} (paid), poison {} x 50; victim overlay {layers} layers, {peak} peak particles, {} light renderers",
            poison.rate256,
            lights.len()
        );

        let sheet = |p: &str| String::from_utf8(read(p).unwrap()).unwrap();
        use crate::map_units::{UnitKind, UnitMode as Mode};
        let ms = sheet("data/global/excel/monstats.txt");
        let ms2 = sheet("data/global/excel/monstats2.txt");
        let animdata =
            crate::map_units::animdata_records(&read(ANIMDATA).unwrap()).unwrap();
        let kind = |id: &str| {
            let mut kind = crate::map_monsters::kind_from_tables(
                UnitKind::blank(id, id),
                &ms,
                &ms2,
            )
            .0;
            kind.bind_block_recovery(&animdata);
            if kind.block_mode {
                let bytes = read(&format!(
                    "data/hd/character/enemy/{id}/animation/combined.animations"
                ))
                .unwrap();
                let mut reader = d2r_assets::gr2::Reader::new(&bytes).unwrap();
                let clip =
                    d2r_animation::decode::read_animation(&mut reader, Mode::Block.clip()).unwrap();
                kind.clip_seconds.push((clip.name, clip.duration));
            }
            kind
        };
        let mut fallen = kind("fallen1");
        assert_eq!(fallen.components[7], ["nil", "sml", "buc", "tch"]);
        fallen.hp_range = [100; 2];
        let fallen = reg.add_kind(fallen);
        let guarded = reg.spawn(fallen, pos, 0.);
        let seed_for_roll = |n| D2Seed { lo: 0, hi: n };
        let defense = &source.defense["fallen1"];
        assert_eq!((defense.block_rate, defense.shield_override), (9, 0));
        for (slot, expected) in [(0, 0), (1, 9), (2, 9), (3, 0)] {
            reg.unit_mut(guarded).unwrap().components[7] = slot;
            assert_eq!(
                source.block_rate(defense, &reg, reg.unit(guarded).unwrap()),
                expected
            );
        }
        let devil_kind = reg.add_kind(crate::map_units::UnitKind::blank(
            "diablo", "diablo",
        ));
        let devil = reg.spawn(devil_kind, pos, 0.);
        assert_eq!(
            source.block_rate(&source.defense["diablo"], &reg, reg.unit(devil).unwrap()),
            25
        );
        reg.unit_mut(guarded).unwrap().components[7] = 2;
        let stab =
            crate::corpse::with_living_press(ID, Some(handle(&reg, guarded)), || press(&reg))
                .unwrap();
        // A miss does not consume the defender's block roll. The strict comparison
        // blocks an 8 against 9%, and lets a 9 through on the same shield.
        reg.unit_mut(guarded).unwrap().corpse_seed = seed_for_roll(8);
        let before = reg.unit(guarded).unwrap().hp256;
        assert!(matches!(
            stab.release(&mut reg, caster, &mut miss(), paid).unwrap(),
            (Contact::Miss, None)
        ));
        assert_eq!(reg.unit(guarded).unwrap().corpse_seed, seed_for_roll(8));
        assert_eq!(reg.unit(guarded).unwrap().mode, Mode::Walk);
        assert!(matches!(
            stab.release(&mut reg, caster, &mut hit(), paid).unwrap(),
            (Contact::Block, None)
        ));
        assert_eq!(reg.unit(guarded).unwrap().hp256, before);
        assert!(!reg.is_poisoned(guarded));
        let block = reg.unit(guarded).unwrap();
        assert_eq!((block.mode, block.clip_t), (Mode::Block, 0.));
        assert_eq!(reg.kind(block.kind).block_recovery_ticks, 10);
        reg.advance(0.2);
        assert_eq!(reg.unit(guarded).unwrap().mode, Mode::Block);
        reg.advance(0.201);
        assert_eq!(reg.unit(guarded).unwrap().mode, Mode::Neutral);
        assert_eq!(
            reg.unit(guarded).unwrap().corpse_seed,
            D2Seed { lo: 8, hi: 0 }
        );
        reg.unit_mut(guarded).unwrap().corpse_seed = seed_for_roll(9);
        let (outcome, event) = stab.release(&mut reg, caster, &mut hit(), paid).unwrap();
        assert_eq!(outcome, Contact::Hit);
        assert_ne!(reg.unit(guarded).unwrap().mode, Mode::Block);
        let event = event.unwrap();
        assert_eq!((event.target, event.event), (Some(guarded), "poisonhit"));
        let after = reg.unit(guarded).unwrap().hp256;
        let state = reg.poison_of(guarded).unwrap().clone();
        assert!(after < before && state.rate256 > 0);
        reg.unit_mut(guarded).unwrap().corpse_seed = seed_for_roll(8);
        assert!(matches!(
            stab.release(&mut reg, caster, &mut hit(), |_| Some(false))
                .unwrap(),
            (Contact::Block, None)
        ));
        assert_eq!(reg.unit(guarded).unwrap().hp256, after);
        assert_eq!(reg.poison_of(guarded).unwrap(), &state);
        assert_eq!(reg.unit(guarded).unwrap().mode, Mode::Block);
        reg.step_frames(0.041);
        assert_eq!(reg.unit(guarded).unwrap().hp256, after - state.rate256);
        reg.unit_mut(guarded).unwrap().components[7] = 3;
        reg.unit_mut(guarded).unwrap().corpse_seed = seed_for_roll(8);
        assert!(matches!(
            stab.release(&mut reg, caster, &mut hit(), paid).unwrap(),
            (Contact::Hit, None)
        ));
        assert_eq!(reg.unit(guarded).unwrap().corpse_seed, seed_for_roll(8));
        println!(
            "fallen1 buckler: miss and block kept {before} HP256; roll 9 hit for {} HP256 and started poison {} x 50",
            before - after,
            state.rate256
        );

        let mut skeleton = kind("skeleton1");
        assert_eq!(skeleton.components[7][1], "buc");
        skeleton.hp_range = [100; 2];
        let sk = reg.add_kind(skeleton);
        let sk = reg.spawn(sk, pos, 0.);
        reg.unit_mut(sk).unwrap().components[7] = 1;
        // Mephisto can block without an mBL. Diablo is excluded even though his row has mBL.
        for id in ["mephisto", "diablo"] {
            let mut boss = kind(id);
            assert!(!boss.block_mode);
            boss.hp_range = [100; 2];
            let k = reg.add_kind(boss);
            let id = reg.spawn(k, pos, 0.);
            let cast = crate::corpse::with_living_press(ID, Some(handle(&reg, id)), || press(&reg))
                .unwrap();
            reg.unit_mut(id).unwrap().corpse_seed = seed_for_roll(0);
            assert!(matches!(
                cast.release(&mut reg, caster, &mut hit(), paid).unwrap(),
                (Contact::Block, None)
            ));
            assert_eq!(
                (reg.unit(id).unwrap().mode, reg.unit(id).unwrap().hp256),
                (Mode::Walk, 25_600)
            );
            assert!(!reg.is_poisoned(id));
        }
        let cast =
            crate::corpse::with_living_press(ID, Some(handle(&reg, sk)), || press(&reg)).unwrap();
        reg.unit_mut(sk).unwrap().corpse_seed = seed_for_roll(0);
        reg.set_mode(sk, Mode::Attack1);
        assert!(matches!(
            cast.release(&mut reg, caster, &mut hit(), paid).unwrap(),
            (Contact::Block, None)
        ));
        let unit = reg.unit(sk).unwrap();
        assert_eq!(
            (unit.mode, unit.clip_t, unit.hp256),
            (Mode::Block, 0., 25_600)
        );
        assert_eq!(reg.kind(unit.kind).block_recovery_ticks, 10);
        use crate::map_monsters::{Frame, MonsterSim, SpawnRules};
        let mut sim = MonsterSim::with_kind(
            unit.kind,
            73,
            SpawnRules {
                max_alive: 0,
                ..Default::default()
            },
        );
        sim.ai = Some(
            crate::map_monster_ai::MonsterAi::from_tables(&ms, &ms2, &["skeleton1"], 0, 73)
                .0,
        );
        let frame = Frame {
            player: caster,
            dt: 0.0401,
            walking: false,
            floor: &|_, _| Some(0.),
            hidden: &|_| false,
        };
        for _ in 0..9 {
            sim.tick_on(&mut reg, &*grid, &frame);
            let unit = reg.unit(sk).unwrap();
            assert_eq!((unit.mode, unit.pos), (Mode::Block, pos));
        }
        sim.tick_on(&mut reg, &*grid, &frame);
        assert_eq!(reg.unit(sk).unwrap().mode, Mode::Neutral);
        let thinks = |s: &MonsterSim| {
            s.ai.as_ref().unwrap().report()["stats"]["skeleton1"]["thinks"]
                .as_u64()
                .unwrap_or(0)
        };
        assert_eq!(thinks(&sim), 0);
        for _ in 0..=reg.kind(reg.unit(sk).unwrap().kind).ai_delay {
            sim.tick_on(&mut reg, &*grid, &frame);
        }
        assert!(thinks(&sim) > 0);
    }
}
