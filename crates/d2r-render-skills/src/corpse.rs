//! Monster corpse eligibility, death identity and atomic use by player skills and companions.
use crate::map_units::{
    Unit, UnitClass, UnitId, UnitMode, UnitRegistry, with_units,
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CorpseRules {
    pub selectable: bool,
    pub soft: bool,
    pub revive: bool,
    pub switch_ai: bool,
    pub hostile: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CorpseHandle {
    pub id: UnitId,
    pub death: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LivingHandle {
    pub id: UnitId,
    pub life_generation: u64,
}

impl From<&Unit> for LivingHandle {
    fn from(unit: &Unit) -> Self {
        Self { id: unit.id, life_generation: unit.life_generation }
    }
}

/// Validate identity and hostile targetability while the caller still owns the registry lock.
pub fn resolve_living(reg: &UnitRegistry, handle: LivingHandle) -> Option<&Unit> {
    resolve_actor(reg, handle).filter(|u| !u.converted())
}

pub(crate) fn resolve_actor(reg: &UnitRegistry, handle: LivingHandle) -> Option<&Unit> {
    let unit = reg.unit(handle.id)?;
    (unit.life_generation == handle.life_generation
        && unit.targetable()
        && reg.kind(unit.kind).corpse.hostile)
        .then_some(unit)
}

pub(crate) fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn in_town(reg: &UnitRegistry, pos: [f32; 3]) -> bool {
    reg.corpse_towns
        .iter()
        .any(|b| (b[0]..b[2]).contains(&pos[0]) && (b[1]..b[3]).contains(&pos[2]))
}

pub fn handle_for(reg: &UnitRegistry, skill: u32, id: UnitId) -> Option<CorpseHandle> {
    if !crate::skill_identity::retail(skill) {
        return None;
    }
    let unit = reg.unit(id)?;
    let kind = reg.kind(unit.kind);
    if unit.mode != UnitMode::Dead || unit.corpse_death == 0 || !kind.corpse.selectable {
        return None;
    }
    if matches!(skill, 70 | 74 | 80 | 83 | 379) && in_town(reg, unit.pos) {
        return None;
    }
    let eligible = match skill {
        70 | 80 => kind.velocity != 0.,
        95 => {
            kind.velocity != 0.
                && kind.corpse.revive
                && kind.corpse.switch_ai
                && matches!(unit.class, UnitClass::Normal | UnitClass::Minion)
        }
        131 | 150 | 314 => kind.corpse.soft,
        74 | 83 | 142 | 307 | 325 | 379 => true,
        _ => false,
    };
    eligible.then_some(CorpseHandle {
        id,
        death: unit.corpse_death,
    })
}

pub fn resolve(reg: &UnitRegistry, skill: u32, handle: CorpseHandle) -> Option<&Unit> {
    (handle_for(reg, skill, handle.id)? == handle).then(|| reg.unit(handle.id))?
}

pub fn aim(skill: u32, handle: CorpseHandle) -> Option<[f32; 3]> {
    with_units(|reg| resolve(reg, skill, handle).map(|unit| unit.pos))
}

/// Recheck, perform the caller's fallible commitment, then spend this death under one registry lock.
/// The closure must not re-enter the registry. Find Item and Find Potion manage their own reuse states.
pub fn consume_if(
    reg: &mut UnitRegistry,
    skill: u32,
    handle: CorpseHandle,
    commit: impl FnOnce(&Unit) -> bool,
) -> bool {
    if !crate::skill_identity::retail(skill)
        || !matches!(skill, 70 | 74 | 80 | 83 | 95 | 150 | 307 | 314 | 325 | 379)
        || !resolve(reg, skill, handle).is_some_and(commit)
    {
        return false;
    }
    if matches!(skill, 83 | 307 | 325) {
        // Poison Explosion and the vines set corpse_noselect (118), which has no hide flag.
        reg.unit_mut(handle.id).unwrap().corpse_death = 0;
        true
    } else {
        reg.remove(handle.id)
    }
}

static DRAWN: Mutex<BTreeMap<UnitId, u64>> = Mutex::new(BTreeMap::new());
pub(crate) fn set_drawn(identities: impl IntoIterator<Item = (UnitId, u64)>) {
    let mut drawn = DRAWN.lock().unwrap_or_else(|e| e.into_inner());
    drawn.clear();
    drawn.extend(identities);
}

/// Identity recorded alongside the last displayed monster pose.
pub(crate) fn displayed_identity(id: UnitId) -> Option<u64> {
    DRAWN.lock().ok()?.get(&id).copied()
}

pub(crate) fn drawn_living(id: UnitId) -> Option<LivingHandle> {
    with_units(|reg| {
        let handle = LivingHandle {
            id,
            life_generation: *DRAWN.lock().ok()?.get(&id)?,
        };
        resolve_living(reg, handle).map(|_| handle)
    })
}

fn drawn_death(reg: &UnitRegistry, skill: u32, id: UnitId) -> Option<CorpseHandle> {
    let handle = handle_for(reg, skill, id)?;
    (DRAWN.lock().ok()?.get(&id) == Some(&handle.death)).then_some(handle)
}

pub(crate) fn drawn_handle(skill: u32, id: UnitId) -> Option<CorpseHandle> {
    with_units(|reg| {
        let handle = drawn_death(reg, skill, id)?;
        #[cfg(feature = "map-viewer")]
        if crate::skill_identity::retail(skill) && skill == 95 {
            let roster = crate::map_cows::companions::ROSTER.lock().unwrap_or_else(|e| e.into_inner());
            if !roster.supports_revive(reg.kind(reg.unit(id)?.kind)) {
                return None;
            }
        }
        Some(handle)
    })
}

#[derive(Clone, Copy)]
enum MonsterPress {
    Corpse(u32, CorpseHandle),
    Living(u32, LivingHandle),
}

thread_local! {
    static PRESS: Cell<Option<MonsterPress>> = const { Cell::new(None) };
}

pub fn pressed(skill: u32) -> Option<CorpseHandle> {
    match PRESS.get()? {
        MonsterPress::Corpse(s, h) if s == skill => Some(h),
        _ => None,
    }
}

pub fn pressed_living(skill: u32) -> Option<LivingHandle> {
    match PRESS.get()? {
        MonsterPress::Living(s, h) if s == skill => Some(h),
        _ => None,
    }
}

pub fn with_press<T>(target: Option<(u32, CorpseHandle)>, cast: impl FnOnce() -> T) -> T {
    with_monster_press(target.map(|(s, h)| MonsterPress::Corpse(s, h)), cast)
}

pub fn with_living_press<T>(skill: u32, target: Option<LivingHandle>, cast: impl FnOnce() -> T) -> T {
    with_monster_press(target.map(|handle| MonsterPress::Living(skill, handle)), cast)
}

pub fn with_attract_press<T>(target: Option<LivingHandle>, cast: impl FnOnce() -> T) -> T {
    with_living_press(86, target.filter(|_| crate::skill_identity::retail(86)), cast)
}

fn with_monster_press<T>(target: Option<MonsterPress>, cast: impl FnOnce() -> T) -> T {
    struct Reset(Option<MonsterPress>);
    impl Drop for Reset {
        fn drop(&mut self) {
            PRESS.set(self.0);
        }
    }
    let _reset = Reset(PRESS.replace(target));
    cast()
}

static PLAYER_ROWS: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

pub fn install_player_rows(table: &d2r_game::skills::Tsv) {
    let mut rows = PLAYER_ROWS.lock().unwrap_or_else(|e| e.into_inner());
    *rows = table
        .rows
        .iter()
        .filter_map(|row| {
            let class = table.get(row, "charclass");
            if class.is_empty() || table.get(row, "TargetCorpse") != "1" {
                return None;
            }
            Some((class.to_owned(), table.get(row, "*Id").parse().ok()?))
        })
        .collect();
}

pub fn player_skill(selection: Option<(String, u32)>) -> Option<u32> {
    selection
        .filter(|row| PLAYER_ROWS.lock().is_ok_and(|rows| rows.contains(row)))
        .map(|(_, skill)| skill)
}

type Hover = (u32, CorpseHandle);
static HOVER: Mutex<Option<Hover>> = Mutex::new(None);

pub fn set_hover(target: Option<Hover>) {
    let mut current = HOVER.lock().unwrap_or_else(|e| e.into_inner());
    if *current != target {
        println!("906 corpse hover {target:?}");
    }
    *current = target;
}

/// The connected client's hovered server corpse, as its external supplier key (`map_external_units`). The
/// client sets it from the unit whose corpse name bar it shows, and clears it when the pointer leaves.
static EXTERNAL_HOVER: Mutex<Option<u64>> = Mutex::new(None);

pub fn set_external_hover(key: Option<u64>) {
    let mut current = EXTERNAL_HOVER.lock().unwrap_or_else(|e| e.into_inner());
    if *current != key {
        println!("906 corpse hover external {key:?}");
    }
    *current = key;
}

/// One line when the highlighted body reaches another stage of the monster draw (listed, bank written).
pub(crate) fn note_highlight(id: UnitId, kind: &str, stage: &str) {
    static SEEN: Mutex<Vec<(UnitId, String)>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.iter().any(|(i, s)| *i == id && s == stage) {
        println!("906 corpse highlight {id:#x} {kind}: {stage}");
        seen.push((id, stage.to_string()));
    }
}

pub(crate) fn highlighted_id() -> Option<UnitId> {
    let registry = HOVER.lock().ok().and_then(|h| *h).and_then(|(skill, handle)| {
        with_units(|reg| (drawn_death(reg, skill, handle.id) == Some(handle)).then_some(handle.id))
    });
    registry.or_else(|| {
        let key = (*EXTERNAL_HOVER.lock().ok()?)?;
        crate::map_external_units::external_id(key)
    })
}

/// Original monster highlight from hd/global/excel/translation_settings.json and the model
/// material composer. The caller owns this body's complete frame bank.
#[cfg(feature = "map-shadow")]
pub(crate) fn highlight_bank(bank: &mut [u8]) {
    let cb = &mut bank[16 * 1536..17 * 1536];
    cb[304..308].copy_from_slice(&0.5_f32.to_le_bytes());
    cb[316..320].copy_from_slice(&1_u32.to_le_bytes());
    let mask = u32::from_le_bytes(cb[320..324].try_into().unwrap()) | 8;
    cb[320..324].copy_from_slice(&mask.to_le_bytes());
    cb[324..328].copy_from_slice(&0_f32.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_units::UnitKind;

    #[test]
    fn attract_press_tracks_one_life_through_reset_and_resurrection() {
        let mut kind = UnitKind::blank("fallen1", "fallen");
        kind.corpse.hostile = true;
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(kind.clone());
        let id = reg.spawn(k, [0.; 3], 0.);
        let target = LivingHandle {
            id,
            life_generation: reg.unit(id).unwrap().life_generation,
        };
        assert!(resolve_living(&reg, target).is_some());
        with_attract_press(Some(target), || {
            assert_eq!(pressed_living(73), None);
            assert_eq!(pressed_living(86), Some(target));
            assert_eq!(pressed_living(74), None);
            assert_eq!(pressed(86), None);
            with_press(None, || assert_eq!(pressed_living(86), None));
            assert_eq!(pressed_living(86), Some(target));
        });
        assert_eq!(pressed_living(86), None);
        reg.damage(id, 1000, "weapon", None);
        assert!(resolve_living(&reg, target).is_none());
        reg.advance(5.);
        let shaman = reg.spawn(k, [4., 0., 0.], 0.);
        reg.resurrect(shaman, id).unwrap();
        assert!(reg.unit(id).unwrap().live());
        assert!(resolve_living(&reg, target).is_none());
        reg.remove(id);
        assert!(resolve_living(&reg, target).is_none());
        let mut replacement = UnitRegistry::new();
        let k = replacement.add_kind(kind);
        assert_eq!(replacement.spawn(k, [0.; 3], 0.), id);
        assert!(resolve_living(&replacement, target).is_none());
    }

    #[cfg(feature = "map-shadow")]
    #[test]
    fn corpse_highlight_per_unit_material() {
        let donor = vec![0x02; 28 * 1536];
        let mut unit = donor.clone();
        highlight_bank(&mut unit);
        let cb = 16usize * 1536;
        let at = |i: usize| cb + i;
        assert_eq!(unit[at(304)..at(308)], 0.5f32.to_le_bytes());
        assert_eq!(unit[at(316)..at(320)], 1u32.to_le_bytes());
        assert_eq!(unit[at(320)..at(324)], (0x02020202u32 | 8).to_le_bytes());
        assert_eq!(unit[at(324)..at(328)], 0f32.to_le_bytes());
        for i in 0..unit.len() {
            if !(at(304)..at(308)).contains(&i) && !(at(316)..at(328)).contains(&i) {
                assert_eq!(unit[i], donor[i]);
            }
        }
    }

    #[test]
    fn corpse_registered_eligibility_and_transactional_consumption() {
        let mut r = UnitRegistry::new();
        let mut k = UnitKind::blank("fallen1", "fallen");
        k.velocity = 5.;
        k.corpse = CorpseRules {
            selectable: true,
            soft: false,
            revive: true,
            switch_ai: true,
            hostile: true,
        };
        let k = r.add_kind(k);
        let a = r.spawn(k, [0.; 3], 0.);
        let b = r.spawn(k, [0.; 3], 0.);
        r.damage(a, 1000, "weapon", None);
        r.advance(5.);
        let back = handle_for(&r, 74, a).unwrap();
        assert!(handle_for(&r, 74, b).is_none());
        r.damage(b, 1000, "weapon", None);
        r.advance(5.);
        let front = handle_for(&r, 74, b).unwrap();
        for skill in [70, 74, 80, 83, 95, 142, 379] {
            assert_eq!(handle_for(&r, skill, b), Some(front));
        }
        for skill in [1, 131, 150, 314] {
            assert_eq!(handle_for(&r, skill, b), None);
        }

        with_press(Some((74, front)), || {
            assert_eq!(pressed(74), Some(front));
            assert_eq!(pressed(70), None)
        });
        assert_eq!(pressed(74), None);
        assert!(!consume_if(&mut r, 70, front, |_| false));
        assert!(resolve(&r, 70, front).is_some());
        assert!(consume_if(&mut r, 70, front, |_| true));
        assert!(!consume_if(&mut r, 70, front, |_| panic!("spent handle")));
        assert_eq!(handle_for(&r, 74, a), Some(back));
        r.corpse_towns = vec![[-2., -2., 2., 2.]];
        assert_eq!(handle_for(&r, 74, a), None);
        r.remove(a);
        assert!(resolve(&r, 142, back).is_none());
    }
}
