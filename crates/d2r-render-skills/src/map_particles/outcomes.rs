use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

pub const OWNER_PLAYER: u8 = 0;
pub const OWNER_MONSTER: u8 = 1;
pub const FLAG_STOPPED: u8 = 0x01;
pub const FLAG_LANDED: u8 = 0x02;
pub const FLAG_PIERCED: u8 = 0x04;
pub const FLAG_EXPLODE: u8 = 0x08;

const MATCH_TIME_S: f64 = 0.65;
const MATCH_DOT_MIN: f32 = 0.85;
const MATCH_ORIGIN_HD_MAX: f32 = 12.0;
const PENDING_TTL_S: f64 = 1.0;
const PENDING_CAP: usize = 512;
const FRESH_CAP: usize = 512;
const UNBOUND_TTL_S: f64 = 0.5;
const UNBOUND_CAP: usize = 256;
const UNBOUND_RAY_HD_MAX: f32 = 8.0;
const CURVED_DIST_HD_MAX: f32 = 4.0;
const CURVED_WAIT_S: f64 = 0.16;
const LATE_SNAP_S: f32 = 0.08;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnerRef {
    pub kind: u8,
    pub id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FlightHandle(pub(crate) u64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClientOutcomeEvent {
    Launch {
        guid: u32,
        owner: OwnerRef,
        skill_id: u16,
        missile_id: u16,
        origin_hd: [f32; 2],
        dir_hd: [f32; 2],
        pierce_budget: u8,
    },
    Contact {
        guid: u32,
        target: OwnerRef,
        cell_hd: [f32; 2],
        flags: u8,
    },
    RetireWall {
        guid: u32,
        cell_hd: [f32; 2],
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightMeta {
    pub owner: OwnerRef,
    pub skill_id: u16,
    pub missile_id: u16,
    pub origin_hd: [f32; 2],
    pub dir_hd: [f32; 2],
    pub speed_hd_per_s: f32,
    pub born_s: f64,
    pub life_s: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DueOutcome {
    pub age_s: f32,
    pub pos_hd: [f32; 2],
    pub target: Option<OwnerRef>,
    pub stopped: bool,
    pub landed: bool,
    pub pierced: bool,
    pub explode: bool,
    pub wall: bool,
}

#[derive(Debug, Clone, Copy)]
struct QueuedOutcome {
    recv_s: f64,
    pos_hd: [f32; 2],
    target: Option<OwnerRef>,
    stopped: bool,
    landed: bool,
    pierced: bool,
    explode: bool,
    wall: bool,
}

struct PendingLaunch {
    guid: u32,
    owner: OwnerRef,
    skill_id: u16,
    missile_id: u16,
    origin_hd: [f32; 2],
    dir_hd: [f32; 2],
    #[allow(dead_code)]
    pierce_budget: u8,
    recv_s: f64,
    buffered: Vec<QueuedOutcome>,
}

struct UnboundContact {
    guid: u32,
    recv_s: f64,
    outcome: QueuedOutcome,
}

struct FlightEntry {
    meta: FlightMeta,
    guid: Option<u32>,
    bound_launch: Option<PendingLaunch>,
    locked: bool,
    queue: Vec<QueuedOutcome>,
    stopped: bool,
}

#[derive(Default)]
struct Book {
    next_id: u64,
    clock_s: Option<f64>,
    local_player: Option<u32>,
    fresh: Vec<ClientOutcomeEvent>,
    pending_launches: Vec<PendingLaunch>,
    flights: BTreeMap<u64, FlightEntry>,
    by_guid: BTreeMap<u32, u64>,
    unbound_contacts: Vec<UnboundContact>,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static BOOK: Mutex<Option<Book>> = Mutex::new(None);
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

fn env_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MISSILE_OUTCOMES").map_or(true, |v| v.trim() != "0"))
}

fn with_book<R>(f: impl FnOnce(&mut Book) -> R) -> R {
    let mut g = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Book::default))
}

fn normalize_dir(dir: [f32; 2]) -> [f32; 2] {
    if !dir[0].is_finite() || !dir[1].is_finite() {
        return [0.0, 0.0];
    }
    let len = dir[0].hypot(dir[1]);
    if len > 1e-6 {
        [dir[0] / len, dir[1] / len]
    } else {
        [0.0, 0.0]
    }
}

fn point_to_segment_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ap = [p[0] - a[0], p[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 1e-8 {
        ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let closest = [a[0] + ab[0] * t, a[1] + ab[1] * t];
    (p[0] - closest[0]).hypot(p[1] - closest[1])
}

impl Book {
    fn clear(&mut self, clear_clock: bool) {
        self.fresh.clear();
        self.pending_launches.clear();
        self.flights.clear();
        self.by_guid.clear();
        self.unbound_contacts.clear();
        if clear_clock {
            self.clock_s = None;
            self.local_player = None;
        }
    }

    fn enqueue_outcome(&mut self, now_s: f64, guid: u32, q: QueuedOutcome) {
        if let Some(&fid) = self.by_guid.get(&guid) {
            if let Some(f) = self.flights.get_mut(&fid) {
                if !f.stopped {
                    f.queue.push(q);
                }
                return;
            }
        }
        if let Some(p) = self.pending_launches.iter_mut().find(|p| p.guid == guid) {
            p.buffered.push(q);
            return;
        }
        self.unbound_contacts.push(UnboundContact { guid, recv_s: now_s, outcome: q });
        if self.unbound_contacts.len() > UNBOUND_CAP {
            let drop_n = self.unbound_contacts.len() - UNBOUND_CAP;
            self.unbound_contacts.drain(..drop_n);
        }
    }

    fn ingest(&mut self, now_s: f64, event: ClientOutcomeEvent) {
        match event {
            ClientOutcomeEvent::Launch { guid, owner, skill_id, missile_id, origin_hd, dir_hd, pierce_budget } => {
                if let Some(old_id) = self.by_guid.remove(&guid) {
                    if let Some(f) = self.flights.get_mut(&old_id) {
                        if f.guid == Some(guid) {
                            f.guid = None;
                            f.bound_launch = None;
                            f.locked = false;
                        }
                    }
                }
                self.pending_launches.retain(|p| p.guid != guid);
                let mut buffered = Vec::new();
                let mut kept = Vec::with_capacity(self.unbound_contacts.len());
                for c in self.unbound_contacts.drain(..) {
                    if c.guid == guid {
                        buffered.push(c.outcome);
                    } else {
                        kept.push(c);
                    }
                }
                self.unbound_contacts = kept;
                self.pending_launches.push(PendingLaunch {
                    guid,
                    owner,
                    skill_id,
                    missile_id,
                    origin_hd,
                    dir_hd: normalize_dir(dir_hd),
                    pierce_budget,
                    recv_s: now_s,
                    buffered,
                });
                if self.pending_launches.len() > PENDING_CAP {
                    let drop_n = self.pending_launches.len() - PENDING_CAP;
                    self.pending_launches.drain(..drop_n);
                }
            }
            ClientOutcomeEvent::Contact { guid, target, cell_hd, flags } => {
                let q = QueuedOutcome {
                    recv_s: now_s,
                    pos_hd: cell_hd,
                    target: Some(target),
                    stopped: (flags & FLAG_STOPPED) != 0,
                    landed: (flags & FLAG_LANDED) != 0,
                    pierced: (flags & FLAG_PIERCED) != 0,
                    explode: (flags & FLAG_EXPLODE) != 0,
                    wall: false,
                };
                self.enqueue_outcome(now_s, guid, q);
            }
            ClientOutcomeEvent::RetireWall { guid, cell_hd } => {
                let q = QueuedOutcome {
                    recv_s: now_s,
                    pos_hd: cell_hd,
                    target: None,
                    stopped: true,
                    landed: false,
                    pierced: false,
                    explode: false,
                    wall: true,
                };
                self.enqueue_outcome(now_s, guid, q);
            }
        }
    }

    fn prune(&mut self, now_s: f64) {
        self.pending_launches.retain(|p| now_s - p.recv_s <= PENDING_TTL_S);
        self.unbound_contacts.retain(|c| now_s - c.recv_s <= UNBOUND_TTL_S);
    }

    fn push_fresh(&mut self, events: &[ClientOutcomeEvent]) {
        self.fresh.extend_from_slice(events);
        if self.fresh.len() > FRESH_CAP {
            let drop_n = self.fresh.len() - FRESH_CAP;
            self.fresh.drain(..drop_n);
        }
    }

    fn flush_fresh(&mut self, now_s: f64) {
        self.clock_s = Some(now_s);
        let fresh = std::mem::take(&mut self.fresh);
        for ev in fresh {
            self.ingest(now_s, ev);
        }
        self.prune(now_s);
        self.match_pending();
    }

    fn push_events_at(&mut self, now_s: f64, events: &[ClientOutcomeEvent]) {
        self.clock_s = Some(now_s);
        let fresh = std::mem::take(&mut self.fresh);
        for ev in fresh {
            self.ingest(now_s, ev);
        }
        for &ev in events {
            self.ingest(now_s, ev);
        }
        self.prune(now_s);
        self.match_pending();
    }

    fn match_pending(&mut self) {
        if self.flights.is_empty() {
            return;
        }
        // Re-pool unpolled bindings so fan launches registered one by one match globally without cross-stealing.
        for (&fid, flight) in &mut self.flights {
            if !flight.locked && !flight.stopped {
                if let Some(mut launch) = flight.bound_launch.take() {
                    if let Some(guid) = flight.guid.take() {
                        if self.by_guid.get(&guid) == Some(&fid) {
                            self.by_guid.remove(&guid);
                        }
                    }
                    launch.buffered.append(&mut flight.queue);
                    self.pending_launches.push(launch);
                }
            }
        }
        if self.pending_launches.is_empty() {
            return;
        }
        let mut pairs: Vec<(f32, u64, u32, usize)> = Vec::new();
        for (&fid, flight) in &self.flights {
            if flight.guid.is_some() || flight.stopped {
                continue;
            }
            let f = &flight.meta;
            let f_has_dir = f.dir_hd[0].hypot(f.dir_hd[1]) > 1e-6;
            for (lidx, launch) in self.pending_launches.iter().enumerate() {
                if f.owner != launch.owner {
                    continue;
                }
                let dt_abs = (f.born_s - launch.recv_s).abs();
                if dt_abs > MATCH_TIME_S {
                    continue;
                }
                let l_has_dir = launch.dir_hd[0].hypot(launch.dir_hd[1]) > 1e-6;
                let dot = if f_has_dir && l_has_dir {
                    (f.dir_hd[0] * launch.dir_hd[0] + f.dir_hd[1] * launch.dir_hd[1]).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                if dot < MATCH_DOT_MIN {
                    continue;
                }
                let origin_dist = (f.origin_hd[0] - launch.origin_hd[0]).hypot(f.origin_hd[1] - launch.origin_hd[1]);
                if !origin_dist.is_finite() || origin_dist > MATCH_ORIGIN_HD_MAX {
                    continue;
                }
                let mismatch_penalty = if f.missile_id != 0 && f.missile_id == launch.missile_id {
                    0.0
                } else if f.missile_id == 0 && f.skill_id == launch.skill_id {
                    0.05
                } else if f.skill_id == launch.skill_id {
                    0.25
                } else if f.owner.kind == OWNER_MONSTER {
                    0.35
                } else {
                    continue;
                };
                let cost = (1.0 - dot).max(0.0) * 10.0 + origin_dist * 0.025 + (dt_abs as f32) * 0.15 + mismatch_penalty;
                pairs.push((cost, fid, launch.guid, lidx));
            }
        }
        if pairs.is_empty() {
            return;
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut used_flights = BTreeSet::new();
        let mut used_launches = BTreeSet::new();
        let mut assignments: Vec<(u64, usize)> = Vec::new();
        for (_, fid, _, lidx) in pairs {
            if used_flights.contains(&fid) || used_launches.contains(&lidx) {
                continue;
            }
            used_flights.insert(fid);
            used_launches.insert(lidx);
            assignments.push((fid, lidx));
        }
        let mut slots: Vec<Option<PendingLaunch>> = self.pending_launches.drain(..).map(Some).collect();
        for (fid, lidx) in assignments {
            if let Some(mut launch) = slots[lidx].take() {
                if let Some(flight) = self.flights.get_mut(&fid) {
                    let guid = launch.guid;
                    flight.guid = Some(guid);
                    flight.queue.append(&mut launch.buffered);
                    flight.bound_launch = Some(launch);
                    self.by_guid.insert(guid, fid);
                }
            }
        }
        self.pending_launches = slots.into_iter().flatten().collect();
    }

    fn register_flight(&mut self, mut meta: FlightMeta) -> FlightHandle {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        meta.dir_hd = normalize_dir(meta.dir_hd);
        self.flights.insert(
            id,
            FlightEntry { meta, guid: None, bound_launch: None, locked: false, queue: Vec::new(), stopped: false },
        );
        self.match_pending();
        FlightHandle(id)
    }

    fn update_born(&mut self, handle: FlightHandle, born_s: f64) {
        let needs_match = if let Some(f) = self.flights.get_mut(&handle.0) {
            f.meta.born_s = born_s;
            !f.locked && !f.stopped
        } else {
            false
        };
        if needs_match {
            self.match_pending();
        }
    }

    fn unregister_flight(&mut self, handle: FlightHandle) {
        if let Some(entry) = self.flights.remove(&handle.0) {
            if let Some(guid) = entry.guid {
                if self.by_guid.get(&guid) == Some(&handle.0) {
                    self.by_guid.remove(&guid);
                }
            }
        }
    }

    fn claim_unbound_for(&mut self, fid: u64, origin_hd: [f32; 2], cur_hd: [f32; 2]) {
        if self.unbound_contacts.is_empty() {
            return;
        }
        let best = self
            .unbound_contacts
            .iter()
            .enumerate()
            .filter(|(_, c)| !self.by_guid.contains_key(&c.guid))
            .filter_map(|(i, c)| {
                let d = point_to_segment_dist(c.outcome.pos_hd, origin_hd, cur_hd);
                (d.is_finite() && d <= UNBOUND_RAY_HD_MAX).then_some((d, i))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let Some((_, idx)) = best else { return };
        let guid = self.unbound_contacts[idx].guid;
        let mut claimed = Vec::new();
        let mut kept = Vec::with_capacity(self.unbound_contacts.len());
        for c in self.unbound_contacts.drain(..) {
            if c.guid == guid {
                claimed.push(c.outcome);
            } else {
                kept.push(c);
            }
        }
        self.unbound_contacts = kept;
        if let Some(entry) = self.flights.get_mut(&fid) {
            entry.guid = Some(guid);
            entry.bound_launch = None;
            entry.locked = true;
            entry.queue.extend(claimed);
            self.by_guid.insert(guid, fid);
        }
    }

    fn poll(&mut self, handle: FlightHandle, age_s: f32, pos_at: &dyn Fn(f32) -> [f32; 3]) -> Vec<DueOutcome> {
        if age_s < 0.0 {
            return Vec::new();
        }
        if !self.fresh.is_empty() {
            let born_s = self.flights.get(&handle.0).map_or(0.0, |f| f.meta.born_s);
            let flight_now = born_s + f64::from(age_s);
            let now_s = self.clock_s.map_or(flight_now, |c| c.max(flight_now));
            self.flush_fresh(now_s);
        }
        let Some((unbound, stopped, origin_hd)) = self.flights.get(&handle.0).map(|f| (f.guid.is_none(), f.stopped, f.meta.origin_hd)) else {
            return Vec::new();
        };
        if stopped {
            return Vec::new();
        }
        if unbound && !self.unbound_contacts.is_empty() {
            let cur = pos_at(age_s);
            self.claim_unbound_for(handle.0, origin_hd, [cur[0], cur[2]]);
        }
        let now_s = self.clock_s;
        let Some(entry) = self.flights.get_mut(&handle.0) else {
            return Vec::new();
        };
        if entry.queue.is_empty() {
            if entry.guid.is_some() && age_s > MATCH_TIME_S as f32 {
                entry.locked = true;
                entry.bound_launch = None;
            }
            return Vec::new();
        }
        let life_s = entry.meta.life_s.max(0.0);
        let at_end = age_s >= life_s - 1e-4;
        let eval_now = now_s.unwrap_or(entry.meta.born_s + f64::from(age_s));
        let straight = entry.meta.speed_hd_per_s > 0.01;
        let curved_pos = (!straight).then(|| pos_at(age_s));
        let mut queue = std::mem::take(&mut entry.queue).into_iter();
        let mut due = Vec::new();
        let mut remaining = Vec::new();
        let mut stopped_now = false;
        while let Some(q) = queue.next() {
            let emit_age = if straight {
                let dx = q.pos_hd[0] - entry.meta.origin_hd[0];
                let dz = q.pos_hd[1] - entry.meta.origin_hd[1];
                let proj_dist = (dx * entry.meta.dir_hd[0] + dz * entry.meta.dir_hd[1]).max(0.0);
                let projected_age_s = (proj_dist / entry.meta.speed_hd_per_s).clamp(0.0, life_s);
                if age_s >= projected_age_s {
                    Some(if age_s > projected_age_s + LATE_SNAP_S { age_s.min(life_s) } else { projected_age_s })
                } else if at_end {
                    Some(age_s.min(life_s))
                } else {
                    None
                }
            } else {
                let p = curved_pos.unwrap_or([0.0; 3]);
                let dist = (p[0] - q.pos_hd[0]).hypot(p[2] - q.pos_hd[1]);
                if dist <= CURVED_DIST_HD_MAX || (eval_now - q.recv_s) >= CURVED_WAIT_S || at_end {
                    Some(age_s.min(life_s))
                } else {
                    None
                }
            };
            if let Some(due_age) = emit_age {
                stopped_now = q.stopped;
                due.push(DueOutcome {
                    age_s: due_age,
                    pos_hd: q.pos_hd,
                    target: q.target,
                    stopped: q.stopped,
                    landed: q.landed,
                    pierced: q.pierced,
                    explode: q.explode,
                    wall: q.wall,
                });
                if stopped_now {
                    break;
                }
            } else {
                remaining.push(q);
                remaining.extend(queue);
                break;
            }
        }
        if entry.guid.is_some() && (!due.is_empty() || age_s > MATCH_TIME_S as f32) {
            entry.locked = true;
            entry.bound_launch = None;
        }
        if stopped_now {
            entry.stopped = true;
        } else {
            entry.queue = remaining;
        }
        due
    }

    #[cfg(test)]
    fn bound_guid(&self, handle: FlightHandle) -> Option<u32> {
        self.flights.get(&handle.0).and_then(|f| f.guid)
    }
}

pub fn set_active(active: bool) {
    ACTIVE.store(active, Ordering::Release);
    with_book(|b| b.clear(true));
}

pub fn set_local_player(id: Option<u32>) {
    with_book(|b| b.local_player = id);
}

pub(crate) fn local_player() -> Option<u32> {
    with_book(|b| b.local_player)
}

pub(crate) fn current_clock() -> Option<f64> {
    with_book(|b| b.clock_s)
}

pub fn reset_area() {
    with_book(|b| b.clear(false));
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire) && env_enabled()
}

pub fn tick(now_s: f64) {
    if !is_active() {
        return;
    }
    with_book(|b| b.flush_fresh(now_s));
}

pub fn push_events(events: &[ClientOutcomeEvent]) {
    if !is_active() || events.is_empty() {
        return;
    }
    with_book(|b| b.push_fresh(events));
}

pub fn push_events_at(now_s: f64, events: &[ClientOutcomeEvent]) {
    if !is_active() {
        return;
    }
    with_book(|b| b.push_events_at(now_s, events));
}

pub fn register_flight(meta: FlightMeta) -> Option<FlightHandle> {
    if !is_active() {
        return None;
    }
    Some(with_book(|b| b.register_flight(meta)))
}

pub fn update_born(handle: FlightHandle, born_s: f64) {
    with_book(|b| b.update_born(handle, born_s));
}

pub fn unregister_flight(handle: FlightHandle) {
    with_book(|b| b.unregister_flight(handle));
}

pub fn poll(handle: FlightHandle, age_s: f32, pos_at: &dyn Fn(f32) -> [f32; 3]) -> Vec<DueOutcome> {
    if !is_active() {
        return Vec::new();
    }
    with_book(|b| b.poll(handle, age_s, pos_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(id: u32) -> OwnerRef {
        OwnerRef { kind: OWNER_PLAYER, id }
    }

    fn monster(id: u32) -> OwnerRef {
        OwnerRef { kind: OWNER_MONSTER, id }
    }

    fn straight_pos(origin: [f32; 2], dir: [f32; 2], speed: f32) -> impl Fn(f32) -> [f32; 3] {
        move |age| [origin[0] + dir[0] * speed * age, 1.5, origin[1] + dir[1] * speed * age]
    }

    #[test]
    fn multishot_24_arrow_fan_binds_1_to_1_even_when_one_clipped() {
        let mut book = Book::default();
        let origin = [100.0f32, 100.0];
        let count = 24usize;
        let spread = std::f32::consts::FRAC_PI_2;
        let angles: Vec<f32> = (0..count)
            .map(|i| -spread * 0.5 + spread * (i as f32) / ((count - 1) as f32))
            .collect();
        let clipped_idx = 11usize;
        let mut events = Vec::new();
        for (i, &ang) in angles.iter().enumerate() {
            if i == clipped_idx {
                continue;
            }
            events.push(ClientOutcomeEvent::Launch {
                guid: 1000 + i as u32,
                owner: player(7),
                skill_id: 12,
                missile_id: 6,
                origin_hd: [origin[0] + 0.1, origin[1] - 0.1],
                dir_hd: [ang.cos(), ang.sin()],
                pierce_budget: 0,
            });
        }
        book.push_events_at(10.0, &events);
        let handles: Vec<FlightHandle> = angles
            .iter()
            .map(|&ang| {
                book.register_flight(FlightMeta {
                    owner: player(7),
                    skill_id: 12,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: [ang.cos(), ang.sin()],
                    speed_hd_per_s: 45.0,
                    born_s: 10.02,
                    life_s: 2.0,
                })
            })
            .collect();
        for (i, &h) in handles.iter().enumerate() {
            if i == clipped_idx {
                assert_eq!(book.bound_guid(h), None, "clipped arrow {i} must remain unbound");
            } else {
                assert_eq!(book.bound_guid(h), Some(1000 + i as u32), "arrow {i} cross-matched");
            }
        }
    }

    #[test]
    fn strafe_sequential_arrows_disambiguate_by_born_time() {
        let mut book = Book::default();
        for k in 0..5u32 {
            let t = 20.0 + f64::from(k) * 0.12;
            book.push_events_at(
                t,
                &[ClientOutcomeEvent::Launch {
                    guid: 2000 + k,
                    owner: player(3),
                    skill_id: 26,
                    missile_id: 6,
                    origin_hd: [50.0, 50.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 1,
                }],
            );
        }
        let handles: Vec<FlightHandle> = (0..5u32)
            .map(|k| {
                book.register_flight(FlightMeta {
                    owner: player(3),
                    skill_id: 26,
                    missile_id: 6,
                    origin_hd: [50.0, 50.0],
                    dir_hd: [1.0, 0.0],
                    speed_hd_per_s: 45.0,
                    born_s: 20.0 + f64::from(k) * 0.12 + 0.01,
                    life_s: 2.0,
                })
            })
            .collect();
        for (k, &h) in handles.iter().enumerate() {
            assert_eq!(book.bound_guid(h), Some(2000 + k as u32));
        }
    }

    #[test]
    fn srvmissile_mismatch_binds_by_skill_and_hireling_binds_as_monster() {
        let mut book = Book::default();
        book.push_events_at(
            30.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 3001,
                    owner: player(9),
                    skill_id: 16,
                    missile_id: 101,
                    origin_hd: [10.0, 10.0],
                    dir_hd: [1.0, 0.0],
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Launch {
                    guid: 3002,
                    owner: monster(44),
                    skill_id: 11,
                    missile_id: 202,
                    origin_hd: [20.0, 20.0],
                    dir_hd: [0.0, 1.0],
                    pierce_budget: 0,
                },
            ],
        );
        let player_h = book.register_flight(FlightMeta {
            owner: player(9),
            skill_id: 16,
            missile_id: 999,
            origin_hd: [10.0, 10.0],
            dir_hd: [1.0, 0.0],
            speed_hd_per_s: 40.0,
            born_s: 30.01,
            life_s: 2.0,
        });
        let hireling_h = book.register_flight(FlightMeta {
            owner: monster(44),
            skill_id: 0,
            missile_id: 888,
            origin_hd: [20.0, 20.0],
            dir_hd: [0.0, 1.0],
            speed_hd_per_s: 40.0,
            born_s: 30.01,
            life_s: 2.0,
        });
        assert_eq!(book.bound_guid(player_h), Some(3001));
        assert_eq!(book.bound_guid(hireling_h), Some(3002));
    }

    #[test]
    fn point_blank_contact_during_windup_buffers_until_release() {
        let mut book = Book::default();
        let origin = [10.0, 10.0];
        let dir = [1.0, 0.0];
        book.push_events_at(
            40.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 4001,
                    owner: player(1),
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 4001,
                    target: monster(501),
                    cell_hd: [10.0, 10.0],
                    flags: FLAG_STOPPED | FLAG_LANDED,
                },
            ],
        );
        let h = book.register_flight(FlightMeta {
            owner: player(1),
            skill_id: 0,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: 40.0,
            born_s: 40.25,
            life_s: 2.0,
        });
        let pos = straight_pos(origin, dir, 40.0);
        assert!(book.poll(h, -0.10, &pos).is_empty(), "must buffer during windup");
        let due = book.poll(h, 0.0, &pos);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].target, Some(monster(501)));
        assert!(due[0].stopped && due[0].landed);
        assert!((due[0].age_s - 0.0).abs() < 1e-6);
    }

    #[test]
    fn distant_early_contact_waits_for_projected_arrival_time() {
        let mut book = Book::default();
        let origin = [10.0, 10.0];
        let dir = [1.0, 0.0];
        let speed = 40.0;
        let h = book.register_flight(FlightMeta {
            owner: player(1),
            skill_id: 0,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 50.0,
            life_s: 2.0,
        });
        book.push_events_at(
            50.02,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 5001,
                    owner: player(1),
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 0,
                },
                ClientOutcomeEvent::Contact {
                    guid: 5001,
                    target: monster(601),
                    cell_hd: [34.0, 10.0],
                    flags: FLAG_STOPPED | FLAG_LANDED,
                },
            ],
        );
        let pos = straight_pos(origin, dir, speed);
        assert!(book.poll(h, 0.20, &pos).is_empty(), "projected arrival is 0.60s");
        assert!(book.poll(h, 0.59, &pos).is_empty());
        let due = book.poll(h, 0.61, &pos);
        assert_eq!(due.len(), 1);
        assert!((due[0].age_s - 0.60).abs() < 1e-4, "got {}", due[0].age_s);
        assert!(due[0].stopped && due[0].landed);
    }

    #[test]
    fn unbound_contact_fallback_stops_unbound_flight_when_launch_shed() {
        let mut book = Book::default();
        let origin = [10.0, 10.0];
        let dir = [1.0, 0.0];
        let speed = 40.0;
        let h = book.register_flight(FlightMeta {
            owner: player(2),
            skill_id: 12,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 60.0,
            life_s: 2.0,
        });
        book.push_events_at(
            60.1,
            &[ClientOutcomeEvent::Contact {
                guid: 6999,
                target: monster(701),
                cell_hd: [30.0, 12.0],
                flags: FLAG_STOPPED | FLAG_LANDED,
            }],
        );
        let pos = straight_pos(origin, dir, speed);
        assert!(book.poll(h, 0.10, &pos).is_empty(), "far from contact segment");
        let due = book.poll(h, 0.52, &pos);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].target, Some(monster(701)));
        assert!(due[0].stopped && due[0].landed);
        assert_eq!(book.bound_guid(h), Some(6999));
    }

    #[test]
    fn split_24_arrow_burst_across_frames_with_zero_age_poll_repools_without_cross_match() {
        let mut book = Book::default();
        let origin = [100.0f32, 100.0];
        let count = 24usize;
        let spread = std::f32::consts::FRAC_PI_2;
        let angles: Vec<f32> = (0..count)
            .map(|i| -spread * 0.5 + spread * (i as f32) / ((count - 1) as f32))
            .collect();
        let handles: Vec<FlightHandle> = angles
            .iter()
            .map(|&ang| {
                book.register_flight(FlightMeta {
                    owner: player(7),
                    skill_id: 12,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: [ang.cos(), ang.sin()],
                    speed_hd_per_s: 45.0,
                    born_s: 10.0,
                    life_s: 2.0,
                })
            })
            .collect();
        let launch_for = |i: usize| ClientOutcomeEvent::Launch {
            guid: 7000 + i as u32,
            owner: player(7),
            skill_id: 12,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: [angles[i].cos(), angles[i].sin()],
            pierce_budget: 0,
        };
        let frame1: Vec<_> = (0..count).filter(|i| i % 2 == 0).map(launch_for).collect();
        let frame2: Vec<_> = (0..count).filter(|i| i % 2 == 1).map(launch_for).collect();
        book.push_events_at(10.0, &frame1);
        for (i, &h) in handles.iter().enumerate() {
            let pos = straight_pos(origin, [angles[i].cos(), angles[i].sin()], 45.0);
            assert!(book.poll(h, 0.0, &pos).is_empty());
        }
        book.push_events_at(10.02, &frame2);
        for (i, &h) in handles.iter().enumerate() {
            assert_eq!(book.bound_guid(h), Some(7000 + i as u32), "arrow {i} cross-matched after split burst");
        }
    }

    #[test]
    fn fifo_poll_preserves_earlier_pierced_contact_before_later_smaller_projection_stop() {
        let mut book = Book::default();
        let origin = [10.0, 10.0];
        let dir = [1.0, 0.0];
        let speed = 40.0;
        let h = book.register_flight(FlightMeta {
            owner: player(1),
            skill_id: 0,
            missile_id: 6,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 70.0,
            life_s: 2.0,
        });
        book.push_events_at(
            70.0,
            &[
                ClientOutcomeEvent::Launch {
                    guid: 7100,
                    owner: player(1),
                    skill_id: 0,
                    missile_id: 6,
                    origin_hd: origin,
                    dir_hd: dir,
                    pierce_budget: 1,
                },
                ClientOutcomeEvent::Contact {
                    guid: 7100,
                    target: monster(801),
                    cell_hd: [34.0, 10.0],
                    flags: FLAG_PIERCED | FLAG_LANDED,
                },
                ClientOutcomeEvent::Contact {
                    guid: 7100,
                    target: monster(802),
                    cell_hd: [30.0, 10.0],
                    flags: FLAG_STOPPED | FLAG_LANDED,
                },
            ],
        );
        let pos = straight_pos(origin, dir, speed);
        assert!(book.poll(h, 0.55, &pos).is_empty(), "later stop must wait behind earlier pierced contact");
        let due = book.poll(h, 0.62, &pos);
        assert_eq!(due.len(), 2);
        assert_eq!(due[0].target, Some(monster(801)));
        assert!(due[0].pierced && due[0].landed && !due[0].stopped);
        assert_eq!(due[1].target, Some(monster(802)));
        assert!(due[1].stopped && due[1].landed);
    }

    #[test]
    fn retire_wall_before_launch_buffers_in_unbound_contacts_and_drains() {
        let mut book = Book::default();
        let origin = [10.0, 10.0];
        let dir = [1.0, 0.0];
        let speed = 40.0;
        book.push_events_at(80.0, &[ClientOutcomeEvent::RetireWall { guid: 7200, cell_hd: [26.0, 10.0] }]);
        assert_eq!(book.unbound_contacts.len(), 1);
        book.push_events_at(
            80.01,
            &[ClientOutcomeEvent::Launch {
                guid: 7200,
                owner: player(4),
                skill_id: 36,
                missile_id: 10,
                origin_hd: origin,
                dir_hd: dir,
                pierce_budget: 0,
            }],
        );
        assert!(book.unbound_contacts.is_empty());
        let h = book.register_flight(FlightMeta {
            owner: player(4),
            skill_id: 36,
            missile_id: 10,
            origin_hd: origin,
            dir_hd: dir,
            speed_hd_per_s: speed,
            born_s: 80.01,
            life_s: 2.0,
        });
        let pos = straight_pos(origin, dir, speed);
        let due = book.poll(h, 0.45, &pos);
        assert_eq!(due.len(), 1);
        assert!(due[0].wall && due[0].stopped && !due[0].landed && !due[0].pierced && !due[0].explode);
    }

    #[test]
    fn fresh_queue_is_capped_at_fresh_cap() {
        let mut book = Book::default();
        let batch: Vec<_> = (0..(FRESH_CAP as u32 + 37))
            .map(|i| ClientOutcomeEvent::RetireWall { guid: i, cell_hd: [1.0, 1.0] })
            .collect();
        book.push_fresh(&batch);
        assert_eq!(book.fresh.len(), FRESH_CAP);
        assert!(matches!(book.fresh.first(), Some(ClientOutcomeEvent::RetireWall { guid: 37, .. })));
        let last_guid = FRESH_CAP as u32 + 36;
        assert!(matches!(book.fresh.last(), Some(ClientOutcomeEvent::RetireWall { guid, .. }) if *guid == last_guid));
    }
}
