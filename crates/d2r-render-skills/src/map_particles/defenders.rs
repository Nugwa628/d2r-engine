//! Whom a monster's missile hits in the connected client: the players where the server has them, and their minions.
//!
//! The server removes the missile at every contact, hit or miss, but reports only hits and blocks. A contact therefore
//! ends the drawn missile without an impact effect. A report also ends one that just flew close by its victim, because
//! the places of a running hero differ between the client and the server.
use super::cast::Read;
use super::hitend::{UnitFlight, Units, WATCH_S};
use crate::classfx::amazon::is_friendly_or_trap;
use d2r_game::missile_collision::{MissileRow, cell_of, world_to_q16};
use d2r_game::missile_unit_hit::{TargetUnit, collide_type_accepts};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Player ids and monster ids overlap, so a player's id carries this bit here.
const PLAYER_BIT: u32 = 1 << 31;
/// How far apart in time a report and its missile can be drawn (AUTHORED).
const MATCH_S: f64 = 0.4;
/// Reports of one hit (mode and life) arrive together.
const SAME_HIT_S: f64 = 0.06;
/// How close, in sub-tiles, a missile must pass for a report to end it (AUTHORED).
const CLOSE: f32 = 4.0;
/// `color_shift` of a revived monster.
pub(crate) const REVIVED: u32 = 73;

/// A player unit at the place the server has it, in the HD ground of the level plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerAt {
    pub id: u32,
    pub ground_hd: [f32; 2],
    pub alive: bool,
}

#[derive(Default)]
struct Book {
    players: Vec<PlayerAt>,
    /// monstats2.txt `SizeX` of the monsters that can be attacked.
    sizes: BTreeMap<String, u8>,
    targets: Arc<Vec<TargetUnit>>,
    fresh: Vec<u32>,
    /// Reported hits whose missile has not ended yet.
    reports: Vec<(u32, f64)>,
    /// When each unit's last hits were reported.
    seen: Vec<(u32, f64)>,
    /// Contacts that no report has confirmed yet.
    contacts: Vec<(u32, f64)>,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);
/// Monster shots in the air: nothing is collected without one.
static FLYING: AtomicUsize = AtomicUsize::new(0);

fn with_book<R>(f: impl FnOnce(&mut Book) -> R) -> R {
    let mut g: MutexGuard<'_, Option<Book>> = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Book::default))
}

/// Whether a monster's shot is in the air: only then the players' places are needed.
pub fn missiles_flying() -> bool {
    FLYING.load(Ordering::Relaxed) > 0
}

pub fn set_players(players: Vec<PlayerAt>) {
    with_book(|b| b.players = players);
}

/// The server reported a hit or block on this player or monster.
pub fn struck(player: bool, id: u32) {
    if missiles_flying() {
        with_book(|b| b.fresh.push(if player { id | PLAYER_BIT } else { id }));
    }
}

fn load_sizes(read: Read) -> Option<BTreeMap<String, u8>> {
    let text = read("data/global/excel/monstats2.txt").ok()?;
    let mut ex: BTreeMap<String, Option<u8>> = BTreeMap::new();
    let mut sizes: BTreeMap<String, u8> = BTreeMap::new();
    for r in super::cast::tsv_rows(&text).iter() {
        let Some(id) = r.get("Id").map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty()) else {
            continue;
        };
        let size = if r.get("isAtt").is_some_and(|v| v.trim() == "1") {
            r.get("SizeX").and_then(|v| v.trim().parse::<u8>().ok())
        } else {
            None
        };
        ex.insert(id.clone(), size);
        if let Some(s) = size {
            sizes.insert(id, s);
        }
    }
    if let Ok(monstats) = read("data/global/excel/monstats.txt") {
        for r in super::cast::tsv_rows(&monstats).iter() {
            let Some(id) = r.get("Id").map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty()) else {
                continue;
            };
            let Some(ex_id) = r.get("MonStatsEx").map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty()) else {
                continue;
            };
            if let Some(&size) = ex.get(&ex_id) {
                match size {
                    Some(s) => {
                        sizes.insert(id, s);
                    }
                    None => {
                        sizes.remove(&id);
                    }
                }
            }
        }
    }
    Some(sizes)
}

/// Reads who can be attacked, and how large it is.
pub(crate) fn note_sizes(read: Read) {
    if let Some(sizes) = load_sizes(read) {
        with_book(|b| b.sizes = sizes);
    }
}

pub(crate) fn sizes_loaded() -> bool {
    with_book(|b| !b.sizes.is_empty())
}

pub(crate) fn attackable_size(monstats: &str) -> Option<u8> {
    with_book(|b| b.attackable_size(monstats))
}

fn cell(xz: [f32; 2]) -> [i64; 2] {
    cell_of(world_to_q16(xz[0], xz[1]))
}

impl Book {
    fn attackable_size(&self, monstats: &str) -> Option<u8> {
        self.sizes.get(&monstats.trim().to_ascii_lowercase()).copied()
    }

    fn collect(&self, store: &crate::map_external_units::ExternalUnits) -> Vec<TargetUnit> {
        let players = self.players.iter().map(|p| TargetUnit { alive: p.alive, hostile_to_owner: true, ..TargetUnit::player(p.id | PLAYER_BIT, cell(p.ground_hd)) });
        let minions = store.iter().filter_map(|(key, u)| {
            if !u.pos[0].is_finite() || !u.pos[2].is_finite() || !(is_friendly_or_trap(&u.monstats) || u.color_shift == Some(REVIVED)) {
                return None;
            }
            let size = *self.sizes.get(&u.monstats.trim().to_ascii_lowercase())?;
            let alive = u.mode.live() && u.life > 0.0;
            Some(TargetUnit { alive, good_alignment: true, ..TargetUnit::monster((key & 0xFFFF_FFFF) as u32, cell([u.pos[0], u.pos[2]]), size) })
        });
        players.chain(minions).collect()
    }

    fn live_positions(&self, store: &crate::map_external_units::ExternalUnits, y: f32, skip_monsters: &[u32]) -> Vec<[f32; 3]> {
        let players = self
            .players
            .iter()
            .filter(|p| p.alive && p.ground_hd[0].is_finite() && p.ground_hd[1].is_finite())
            .map(|p| [p.ground_hd[0], y, p.ground_hd[1]]);
        let minions = store.iter().filter_map(|(key, u)| {
            let id = (key & 0xFFFF_FFFF) as u32;
            if skip_monsters.contains(&id)
                || !u.pos[0].is_finite()
                || !u.pos[2].is_finite()
                || !(is_friendly_or_trap(&u.monstats) || u.color_shift == Some(REVIVED))
                || !(u.mode.live() && u.life > 0.0)
            {
                return None;
            }
            Some(u.pos)
        });
        players.chain(minions).collect()
    }

    fn book_reports(&mut self, now: f64) {
        self.reports.retain(|r| now - r.1 <= MATCH_S);
        self.seen.retain(|r| now - r.1 <= SAME_HIT_S);
        self.contacts.retain(|c| now - c.1 <= MATCH_S);
        for unit in std::mem::take(&mut self.fresh) {
            if self.seen.iter().any(|r| r.0 == unit && now - r.1 <= SAME_HIT_S) {
                continue;
            }
            self.seen.push((unit, now));
            match self.contacts.iter().position(|c| c.0 == unit) {
                Some(i) => drop(self.contacts.remove(i)),
                None => self.reports.push((unit, now)),
            }
        }
    }

    fn take_report(&mut self, unit: u32) -> bool {
        let found = self.reports.iter().position(|r| r.0 == unit);
        found.map(|i| self.reports.remove(i)).is_some()
    }

    fn contact(&mut self, unit: u32, now: f64) {
        if !self.take_report(unit) {
            self.contacts.push((unit, now));
        }
    }
}

/// Live world positions of players and friendly minions, excluding monster ids in `skip_monsters`.
pub(crate) fn live_positions(y: f32, skip_monsters: &[u32]) -> Vec<[f32; 3]> {
    with_book(|b| crate::map_external_units::with_external_units(|store| b.live_positions(store, y, skip_monsters)))
}

/// Collects this frame's targets and reports, before the missiles move.
pub(crate) fn tick(now: f64) {
    if !missiles_flying() {
        return;
    }
    with_book(|b| {
        b.targets = Arc::new(crate::map_external_units::with_external_units(|store| b.collect(store)));
        b.book_reports(now);
    });
}

struct Targets(Arc<Vec<TargetUnit>>);

impl Units for Targets {
    fn targets(&self) -> Vec<TargetUnit> {
        self.0.iter().filter(|u| u.alive).cloned().collect()
    }
    fn fallen(&self) -> Vec<TargetUnit> {
        self.0.iter().filter(|u| !u.alive).cloned().collect()
    }
    fn damage(&mut self, _: u32, _: &str, _: &str) -> bool {
        false
    }
}

/// The straight flight of a monster's missile.
pub(crate) struct HostileFlight {
    flight: Box<UnitFlight>,
    origin: [f32; 3],
    dir: [f32; 3],
    speed: f32,
}

impl Drop for HostileFlight {
    fn drop(&mut self) {
        FLYING.fetch_sub(1, Ordering::Relaxed);
    }
}

impl HostileFlight {
    /// None when the table lets the missile fly through whom it touches.
    pub(crate) fn new(row: &MissileRow, origin: [f32; 3], dir: [f32; 3], speed: f32, life_s: f32) -> Option<Box<Self>> {
        if !row.collide_kill || speed <= 0.0 || !super::cast::connected_hits() {
            return None;
        }
        // The hit function deals the server's damage; the contact ends the missile without it.
        let row = MissileRow { srv_hit_func: 0, ..row.clone() };
        let flight = UnitFlight::weapon(&row, life_s, "Attack", crate::classfx::amazon::ATTACK, 0)?;
        FLYING.fetch_add(1, Ordering::Relaxed);
        Some(Box::new(Self { flight, origin, dir, speed }))
    }

    /// Notes who is alive shortly before the release.
    pub(crate) fn wait(&mut self, wait_s: f32) {
        if wait_s <= WATCH_S {
            self.flight.watch(&Targets(with_book(|b| b.targets.clone())));
        }
    }

    /// Flies up to `age_s`; the age at which the missile ends, if it does.
    pub(crate) fn advance(&mut self, age_s: f32, born: f64, now: f64) -> Option<f32> {
        with_book(|b| self.step(age_s, born, now, b))
    }

    fn step(&mut self, age_s: f32, born: f64, now: f64, book: &mut Book) -> Option<f32> {
        let mut units = Targets(book.targets.clone());
        let (origin, dir, speed) = (self.origin, self.dir, self.speed);
        let at = |age: f32| std::array::from_fn(|j| origin[j] + dir[j] * speed * age);
        let frame = (born * f64::from(d2r_game::missile_collision::TICKS_PER_SECOND)).floor().max(0.0) as u64;
        if let Some(hit) = self.flight.advance(age_s, frame, &mut units, &at).iter().find(|s| s.removed) {
            book.contact(hit.unit, now);
            return Some(hit.age_s);
        }
        let row = self.flight.row.clone();
        let passed = |u: &&TargetUnit| collide_type_accepts(row.collide_type, u) && self.just_passed(u.cell, age_s);
        units.0.iter().filter(passed).any(|u| book.take_report(u.id)).then_some(age_s)
    }

    fn just_passed(&self, cell: [i64; 2], age_s: f32) -> bool {
        let d = [(2 * cell[0] + 1) as f32 - self.origin[0], (2 * cell[1] + 1) as f32 - self.origin[2]];
        let since = age_s - (d[0] * self.dir[0] + d[1] * self.dir[2]) / self.speed;
        let aside = (d[0] * self.dir[2] - d[1] * self.dir[0]).abs() / 2.0;
        since >= 0.0 && since <= age_s && f64::from(since) <= MATCH_S && aside <= CLOSE
    }
}

#[cfg(test)]
#[path = "defenders_tests.rs"]
mod tests;
