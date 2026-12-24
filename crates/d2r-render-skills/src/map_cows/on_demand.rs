//! kinds on demand (monster): a supplied unit's kind that the host did not load at install time is loaded on
//! a worker thread and joins the renderer once it is ready. The frame never waits for it, and no other kind stands in
//! for it meanwhile.
//!
//! - **Same loader, same resources.** The worker runs the install path for one kind: `KindActors::load_tier_body`
//!   with the selectable set, from the host's installed-file reader and
//!   `UnitKind::blank(monstats, token)` with the supplied entity path. The blank kind takes its monstats2 component
//!   lists ([`table_components`]), so its body variant is the install-time kind's. The established pattern is
//!   `ranked_bodies.rs`, which loads raised-skeleton bodies the same way.
//!   - One actor set per kind: skeleton, meshes, clips, attachments.
//!   - Textures are uploaded once per kind: on the loader thread (warm-up below), else at its first staged unit.
//!   - Every unit of the kind shares them.
//! - **Adoption.** [`Cows::poll_on_demand`] runs on the frame thread before the units are staged. It never
//!   blocks: a job is joined only when `is_finished()`. A finished kind is pushed into the renderer's kinds and its
//!   appearance masks are registered. Units of the kind are staged from that frame on; the first one uploads the kind's
//!   textures, as on any first appearance.
//! - **One request per kind.** Many units of a loading kind ask once. A kind that failed is WITHHELD with its reason
//!   and is not retried in this renderer's life.
//! - **Units come and go meanwhile.** Removal or id reuse before the load finishes does not cancel it: the kind is
//!   shared and stays for later units until no area near the hero needs it (`release`). Which units draw is the supplier's store (`map_external_units`).
//! - **Ring.** Once the renderer's own bank ring exists it keeps its size. A late kind needing more banks per unit than
//!   the ring was sized for is still drawn. When a frame fills the ring, its units wait in the existing ring admission
//!   (living first, `admit`; counted in `skipped_ring_full`). Before the ring exists, the size follows the kinds.
//! - **Not on demand:** vine companions (`companions::vines`) and ranked body tiers. They keep their own loaders.
//!   Legacy token callers use `data/hd/character/enemy`. Connected callers pass the installed catalog path.
//! - **Off switch:** `D2R_MONSTER_ON_DEMAND=0`: an unloaded kind stays WITHHELD, as before this file.
//! - **Warm-up (loadperf, late kinds).** The stage's once-only starters (texture upload, key-4 skin meshes, fur
//!   preparation: `Cows::stage_world`) cover the kinds loaded when the first stage runs. A kind adopted later
//!   had none of the three, so its first unit made them on the frame thread (GPU result, `mixed-d`: 120 to 160 ms
//!   for the first unit of each town kind, 67 to 87 ms for each further unit of a furred kind, right after the
//!   loading screen). The first stage now hands the device handles to the loader ([`Cows::supply_warm`]);
//!   from then on a job makes the three on its own thread after the load ([`Warm::run`]) and the frame adopts
//!   the kind with them made. A job that finished its load before the handles arrived and is adopted after them
//!   goes through one more job for the warm-up ([`warm_first`]). The kind's units appear later by the warm-up
//!   time and the frame thread does not make these resources. Same resources, same values; AUTHORED host
//!   scheduling. Off: `D2R_KIND_WARM=0` (the first bind makes them, as before).
//! - **HOST POLICY:** at most [`ON_DEMAND_JOBS`] loader threads at once; further requests queue in order.
//! - **Preload.** [`Cows::preload_kind`] queues a kind no unit names yet (the connected client's
//!   plan levels at world open), behind every queued request. A unit's request for a kind still waiting in the queue
//!   moves it to the front, so a preload never delays a unit the server already sent.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, OnceLock};
use crate::host_jobs::{Job as JoinHandle, WorkerOwner};

use super::appearance::{declared, Declared, Tags};
use super::{entity_path, Cows, KindActors, KindPrepareError};
use crate::map_units::UnitKind;

/// The off switch (module notes). ON by default.
pub const ON_DEMAND_ENV: &str = "D2R_MONSTER_ON_DEMAND";
/// Loader threads at once (HOST POLICY).
pub const ON_DEMAND_JOBS: usize = 2;

/// Concurrent loader cap: while no bank ring exists and no kind is adopted yet, load only one kind
/// at a time so the first queued kind deterministically sizes `ring_windows` instead of racing two
/// loaders with different `banks_per_unit` values.
fn job_limit(ring_created: bool, adopted_kinds: usize) -> usize {
    if !ring_created && adopted_kinds == 0 {
        1
    } else {
        ON_DEMAND_JOBS
    }
}

pub(super) type Reader = dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync;
/// A loaded kind, its appearance registration (or why its masks are unavailable) and whether its job ran the
/// warm-up (loadperf, module notes).
type Loaded = Result<(KindActors, Result<(Declared, Tags), String>, bool), KindPrepareError>;

/// The off switch of the warm-up (module notes). ON by default.
pub const KIND_WARM_ENV: &str = "D2R_KIND_WARM";

fn warm_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var(KIND_WARM_ENV).is_ok_and(|v| v.trim() == "0"))
}

/// The device handles of the stage, for the loader threads (module notes).
pub(super) struct Warm {
    device: wgpu::Device,
    ahead: std::sync::Weak<crate::views_ahead::AheadViews>,
    /// The fur owner, the installation root and the world generation of the fur preparation.
    #[cfg(feature = "map-shadow")]
    fur: std::sync::Mutex<Option<(crate::precise_stage::PreciseOwner, std::path::PathBuf, u64)>>,
}

impl Warm {
    /// Worker thread: what the kind's first bind made on the frame thread and needs no unit for.
    fn run(&self, a: &KindActors) {
        let t0 = std::time::Instant::now();
        let mut sets = 0;
        if let Some(ahead) = self.ahead.upgrade() {
            sets += usize::from(ahead.upload_here(&a.monstats, &a.set.textures));
            for weapon in &a.weapons {
                for (label, payload) in weapon.models.texture_sets() {
                    sets += usize::from(ahead.upload_here(&label, &payload));
                }
            }
        }
        #[cfg(feature = "map-shadow")]
        let skin = crate::map_actor::gpuskin::warm_set(&self.device, &a.set);
        #[cfg(not(feature = "map-shadow"))]
        let skin = false;
        #[cfg(feature = "map-shadow")]
        let fur = {
            let handles = self.fur.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
                .map(|(owner, root, generation)| (crate::fur_ready::owned(owner), root.clone(), *generation));
            handles.filter(|_| a.hair_note.is_empty())
                .and_then(|(owner, root, generation)| crate::fur_ready::prepare_now(&owner, &root, &a.monstats, &a.set, generation))
        };
        #[cfg(not(feature = "map-shadow"))]
        let fur: Option<f64> = None;
        println!("{}", warm_line(&a.monstats, t0.elapsed().as_secs_f64() * 1e3, sets, skin, fur));
    }
}

/// The warm-up line of one kind (pure; CPU-tested).
fn warm_line(kind: &str, ms: f64, sets: usize, skin: bool, fur: Option<f64>) -> String {
    format!(
        "906 monster kind {kind} warmed on its loader thread in {ms:.0} ms: {sets} texture sets uploaded, key-4 meshes {}, fur {} (loadperf late kinds; {KIND_WARM_ENV}=0: made at the first bind on the frame thread)",
        if skin { "made" } else { "left to the first bind" },
        match fur {
            Some(ms) => format!("prepared in {ms:.0} ms"),
            None => "not prepared here".to_string(),
        },
    )
}

/// A finished kind goes through one more job before its adoption when
/// its own job did not run the warm-up (it loaded before the stage supplied the handles) and the handles are
/// there now (the stage's once-only starters ran without this kind).
fn warm_first(warmed: bool, supplied: bool) -> bool {
    !warmed && supplied
}

/// Where a kind stands in a renderer with on-demand loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KindState {
    /// Loaded: its units are staged.
    Ready,
    /// Requested or loading on a worker.
    Loading,
    /// Not loaded, with the reason (failed load, off switch, no loader).
    Withheld(String),
}

impl OnDemand {
    /// Whether [`Cows::request`] loaded `monstats`, so it can load it again.
    pub(super) fn reloads(&self, monstats: &str) -> bool {
        self.sources.contains_key(monstats)
    }

    pub(super) fn forget(&mut self, monstats: &str) {
        self.sources.remove(monstats);
    }

    /// item 6: the installed reader, for the hirelings' item loads (`held_item`).
    pub(super) fn reader(&self) -> Arc<Reader> {
        self.read.clone()
    }
}

pub(super) struct OnDemand {
    owner: WorkerOwner,
    read: Arc<Reader>,
    queue: VecDeque<(String, String)>,
    jobs: BTreeMap<String, JoinHandle<Loaded>>,
    /// Immutable source identity of each queued, loaded or failed request in this renderer.
    sources: BTreeMap<String, String>,
    /// The bank-ring units the host asked for at load (`load_kinds` `ring_windows`), for the size before the ring exists.
    ring_units: u32,
    /// The stage's device handles, once supplied (module notes "Warm-up").
    warm: Arc<OnceLock<Warm>>,
}

/// The worker body: one kind through the install loader (module notes).
fn load_one(read: &Reader, monstats: &str, entity_path: &str) -> Loaded {
    let token = entity_path.rsplit('/').next().and_then(|name| name.strip_suffix(".json"))
        .filter(|token| !token.is_empty()).ok_or_else(|| format!("invalid entity path {entity_path}"))?;
    let mut kind = UnitKind::blank(monstats, token);
    let entity = read(entity_path).and_then(|e| {
        let e = super::strip_valkyrie_vfx_shell(monstats, e);
        declared(&e)
    });
    match table_components(read, &kind, entity.as_ref().ok()) {
        Ok(components) => kind.components = components,
        Err(why) => println!("906 monster kind {monstats} component lists not taken: {why}"),
    }
    let (a, _) = KindActors::load_tier_body_at(read, kind, 0, true, entity_path.to_owned())?;
    let looks = match (entity, Tags::of_set(&a.set)) {
        (Ok(declared), Some(tags)) => Ok((declared, tags)),
        (Err(why), _) => Err(format!("{monstats}: {why}; plain body")),
        (_, None) => Err(format!("{monstats}: mesh part tags incomplete; plain body")),
    };
    Ok((a, looks, false))
}

/// The 16 monstats2 component lists of an on-demand kind, read as for an install-time kind
/// ([`crate::map_monsters::kind_from_tables`]); every other field stays the blank kind's. They decide the body variant
/// ([`crate::map_units::body_variant`]). A variant the entity declares no torso part for is refused, so the kind keeps
/// `lit`.
fn table_components(read: &dyn Fn(&str) -> Result<Vec<u8>, String>, kind: &UnitKind, declared: Option<&Declared>) -> Result<Vec<Vec<String>>, String> {
    let text = |rel: &str| read(rel).map(|b| String::from_utf8_lossy(&b).into_owned());
    let (monstats, monstats2) = (text("data/global/excel/monstats.txt")?, text("data/global/excel/monstats2.txt")?);
    let (table, _) = crate::map_monsters::kind_from_tables(kind.clone(), &monstats, &monstats2);
    let variant = crate::map_units::body_variant(&table);
    if variant != "lit" && !declared.is_some_and(|d| d.body.contains(&("torso".to_owned(), variant.clone()))) {
        return Err(format!("TRv body variant {variant} is no torso part of the entity, lit kept"));
    }
    Ok(table.components)
}

/// Compile-time check: a loaded kind crosses from the worker to the frame thread.
const _: fn() = || {
    fn send<T: Send>() {}
    send::<Loaded>();
};

impl Cows {
    /// Turns on on-demand loading with the host's installed-file reader (the one `install_monsters` read with).
    /// `ring_units`: the units per frame the host sized the ring for. A no-op with the off switch set.
    pub fn enable_on_demand(&mut self, read: impl Fn(&str) -> Result<Vec<u8>, String> + Send + Sync + 'static, ring_units: u32) {
        if std::env::var(ON_DEMAND_ENV).is_ok_and(|v| v == "0") {
            return;
        }
        self.on_demand = Some(OnDemand { owner: WorkerOwner::capture(), read: Arc::new(read), queue: VecDeque::new(), jobs: BTreeMap::new(), sources: BTreeMap::new(), ring_units: ring_units.max(1), warm: Arc::new(OnceLock::new()) });
    }

    /// The stage hands over its device handles once, where its once-only starters have
    /// just covered the kinds loaded so far (module notes "Warm-up"). Does nothing with the off switch set.
    pub(super) fn supply_warm(&self, device: &wgpu::Device, hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>) {
        let Some(d) = self.on_demand.as_ref() else { return };
        if d.warm.get().is_some() || !warm_on() {
            return;
        }
        #[cfg(not(feature = "map-shadow"))]
        let _ = hair;
        let supplied = d.warm.set(Warm {
            device: device.clone(),
            ahead: crate::views_ahead::for_device(device).map_or_else(std::sync::Weak::new, |a| Arc::downgrade(&a)),
            #[cfg(feature = "map-shadow")]
            fur: std::sync::Mutex::new(hair.map(|(owner, root)| (crate::fur_ready::owned(owner), root.to_path_buf(), crate::fur_ready::generation()))),
        });
        if supplied.is_ok() {
            println!("906 monster late kinds: a kind loaded from now on is warmed on its loader thread (textures, key-4 meshes, fur) before the frame adopts it (loadperf; {KIND_WARM_ENV}=0 off)");
        }
    }

    /// Legacy engine callers that only name an enemy token.
    pub fn request_kind(&mut self, monstats: &str, hd_token: &str) -> KindState {
        self.request_resolved_kind(monstats, &entity_path(hd_token))
    }

    /// Request the exact installed entity. A different path cannot borrow a kind, pending load or failure.
    pub fn request_resolved_kind(&mut self, monstats: &str, entity_path: &str) -> KindState {
        self.mark_used(monstats);
        self.request(monstats, entity_path, true)
    }

    /// A unit's request (`urgent`: its kind goes to the front of the queue) or a preload (queued at the back).
    fn request(&mut self, monstats: &str, entity_path: &str, urgent: bool) -> KindState {
        if self.on_demand.as_ref().is_some_and(|d| d.owner.closed()) { return KindState::Withheld("monster renderer retiring".into()); }
        let conflict = || KindState::Withheld(format!("{monstats}: source identity differs from {entity_path}"));
        if let Some(kind) = self.base_kind_idx(monstats).map(|i| &self.kinds[i]) {
            return if kind.entity == entity_path { KindState::Ready } else { conflict() };
        }
        if self.on_demand.as_ref().and_then(|d| d.sources.get(monstats)).is_some_and(|path| path != entity_path) {
            return conflict();
        }
        if let Some((_, why)) = self.withheld.iter().find(|(m, _)| m == monstats) {
            return KindState::Withheld(why.clone());
        }
        let Some(d) = self.on_demand.as_mut() else {
            return KindState::Withheld(format!("{monstats}: not in the install list (on-demand loading off)"));
        };
        if !d.jobs.contains_key(monstats) && !d.queue.iter().any(|(m, _)| m == monstats) {
            #[cfg(feature = "map-viewer")]
            if super::companions::vines::is_vine(monstats) {
                let why = "vine companions load through their own loader, not on demand".to_string();
                self.withheld.push((monstats.to_owned(), why.clone()));
                return KindState::Withheld(why);
            }
            d.sources.insert(monstats.to_owned(), entity_path.to_owned());
            d.queue.push_back((monstats.to_owned(), entity_path.to_owned()));
        }
        // A unit's kind waiting in the queue (behind preloads) goes first.
        if urgent && let Some(i) = d.queue.iter().position(|(m, _)| m == monstats).filter(|&i| i > 0) {
            let item = d.queue.remove(i).expect("queued");
            d.queue.push_front(item);
        }
        KindState::Loading
    }

    /// Queue `monstats` at the back of the loader queue before any unit names it (module notes "Preload").
    /// The same identity checks as a unit's request; a kind that is loaded, loading, queued or withheld is left alone.
    pub fn preload_kind(&mut self, monstats: &str, entity_path: &str) -> KindState {
        self.mark_used(monstats);
        self.preload(monstats, entity_path)
    }

    /// [`Self::preload_kind`] for an area, which is no use of the kind.
    pub(super) fn preload(&mut self, monstats: &str, entity_path: &str) -> KindState {
        if let Some(d) = self.on_demand.as_ref()
            && let Some(i) = d.queue.iter().position(|(m, _)| m == monstats)
        {
            return if d.queue[i].1 == entity_path { KindState::Loading } else { KindState::Withheld(format!("{monstats}: source identity differs from {entity_path}")) };
        }
        self.request(monstats, entity_path, false)
    }

    /// The state of `monstats` without requesting anything.
    pub fn kind_state(&self, monstats: &str) -> KindState {
        if self.base_kind_idx(monstats).is_some() {
            KindState::Ready
        } else if let Some((_, why)) = self.withheld.iter().find(|(m, _)| m == monstats) {
            KindState::Withheld(why.clone())
        } else if self.on_demand.as_ref().is_some_and(|d| d.jobs.contains_key(monstats) || d.queue.iter().any(|(m, _)| m == monstats)) {
            KindState::Loading
        } else {
            KindState::Withheld(format!("{monstats}: not requested"))
        }
    }

    /// Adopts finished kinds and starts queued loads (frame thread, before the units are staged; never blocks).
    /// Returns the kinds adopted in this call.
    pub fn poll_on_demand(&mut self) -> Vec<String> {
        if self.on_demand.as_ref().is_some_and(|d| d.owner.closed()) { return vec![]; }
        self.adopt_held(); // item 6
        let Some(mut d) = self.on_demand.take() else { return vec![] };
        let finished: Vec<String> = d.jobs.iter().filter(|(_, j)| j.is_finished()).map(|(m, _)| m.clone()).collect();
        let mut adopted = vec![];
        for monstats in finished {
            let Some(job) = d.jobs.remove(&monstats) else { continue };
            match job.join().unwrap_or_else(|_| Err(KindPrepareError::Failed("kind loader panicked".into()))) {
                // Loaded before the stage's handles, adopted after them: warm-up first.
                Ok((a, looks, warmed)) if warm_first(warmed, d.warm.get().is_some()) => {
                    let warm = d.warm.clone();
                    match d.owner.spawn(format!("monster kind {monstats} warm"), move || {
                        if let Some(w) = warm.get() {
                            w.run(&a);
                        }
                        Ok((a, looks, true))
                    }) {
                        Ok(job) => {
                            d.jobs.insert(monstats, job);
                        }
                        Err(e) => self.withheld.push((monstats, format!("kind warm-up thread: {e}"))),
                    }
                }
                Ok((a, looks, _)) => {
                    match looks {
                        Ok((declared, tags)) => self.appearance.register(&monstats, declared, &a.body_variant, tags),
                        Err(note) => self.appearance.notes.push(note),
                    }
                    if self.ring.is_none() {
                        self.ring_windows = self.ring_windows.max(a.banks_per_unit * d.ring_units);
                    }
                    println!("906 monster kind {monstats} loaded on demand ({} banks per unit)", a.banks_per_unit);
                    self.push_kind(a);
                    adopted.push(monstats);
                }
                // The job printed the reason ([`kind_gap`]).
                Err(error) => self.withheld.push((monstats, error.into_reason())),
            }
        }
        let limit = job_limit(self.ring.is_some(), self.kinds.len());
        while d.jobs.len() < limit {
            let Some((monstats, entity_path)) = d.queue.pop_front() else { break };
            let read = d.read.clone();
            let name = monstats.clone();
            let warm = d.warm.clone(); // loadperf (late kinds)
            match d.owner.spawn(format!("monster kind {monstats}"), move || {
                let mut loaded = load_one(&*read, &name, &entity_path);
                if let (Ok((a, _, warmed)), Some(w)) = (&mut loaded, warm.get()) {
                    w.run(a);
                    *warmed = true;
                }
                if let Err(error) = &loaded {
                    println!("{}", kind_gap(&name, error));
                    // Test switch (the former rule, for a before/after run): `D2R_KIND_GAP_FAILS=1`.
                    if let (KindPrepareError::Failed(reason), true) = (error, std::env::var("D2R_KIND_GAP_FAILS").is_ok_and(|v| v.trim() == "1")) {
                        crate::host_jobs::record_failure(format!("monster kind {name}: {reason}"));
                    }
                }
                loaded
            }) {
                Ok(job) => {
                    d.jobs.insert(monstats, job);
                }
                Err(e) => self.withheld.push((monstats, format!("kind loader thread: {e}"))),
            }
        }
        self.on_demand = Some(d);
        adopted
    }
}

/// The console line of
/// a kind that could not be prepared on demand, printed by its job so the gap is recorded even if the world closes
/// before the next poll. Such a kind is withheld (its units are not drawn) and nothing else: it is a gap in what
/// this renderer can present, not a failed worker. Before, every reason but missing clips was recorded as a worker
/// failure of the world (`host_jobs::record_failure`); the world's close returned it, the shared app device kept
/// it as its failure (`app_device::Borrowed::finish`) and refused the next world's renderer with that text,
/// so the act change ended the game (`willowisp1`: "actor variant selects visible meshes or posed preview effect
/// contexts").
fn kind_gap(name: &str, error: &KindPrepareError) -> String {
    let (KindPrepareError::MissingClips(reason) | KindPrepareError::Failed(reason)) = error;
    format!("906 monster kind {name} WITHHELD on demand: {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// An on-demand kind takes its monstats2 lists through MonStatsEx: Blood Raven draws her TRv `hvy` body when her
    /// entity declares it, and a kind that lists `lit` keeps it.
    #[test]
    fn on_demand_kinds_take_their_monstats2_lists() {
        use crate::map_units::{body_variant, COMPONENT_RH};
        let monstats = "Id\thcIdx\tBaseId\tMonStatsEx\nbloodraven\t267\tbloodraven\traven2\nskeleton1\t0\tskeleton1\tskeleton1\n";
        let monstats2 = "Id\tHDv\tTRv\tRHv\nraven2\tbrv\thvy\tlit\nskeleton1\t\"cap,skp\"\t\"med,lit\"\taxe\n";
        let read = |rel: &str| match rel {
            "data/global/excel/monstats.txt" => Ok(monstats.as_bytes().to_vec()),
            "data/global/excel/monstats2.txt" => Ok(monstats2.as_bytes().to_vec()),
            _ => Err(format!("{rel} missing")),
        };
        let torso = |variant: &str| Declared { body: [("torso".to_owned(), variant.to_owned())].into(), ..Default::default() };
        let raven = UnitKind::blank("bloodraven", "bloodraven");
        let k = UnitKind { components: table_components(&read, &raven, Some(&torso("hvy"))).unwrap(), ..raven.clone() };
        assert_eq!((body_variant(&k).as_str(), k.components[COMPONENT_RH].as_slice()), ("hvy", &["lit".to_owned()][..]));
        assert!(table_components(&read, &raven, Some(&torso("lit"))).is_err(), "no such torso: lit kept");
        assert!(table_components(&read, &raven, None).is_err(), "no declarations: lit kept");
        let skeleton = UnitKind::blank("skeleton1", "skeleton1");
        let k = UnitKind { components: table_components(&read, &skeleton, Some(&torso("lit"))).unwrap(), ..skeleton.clone() };
        assert_eq!((body_variant(&k).as_str(), k.components[0].len()), ("lit", 2));
        let none = |_: &str| Err::<Vec<u8>, String>("no storage".into());
        assert!(table_components(&none, &raven, Some(&torso("hvy"))).is_err(), "no tables: blank lists kept");
    }

    /// A kind that cannot be prepared is withheld and is no failure of the world that asked for it
    /// (its close stays clean, so the next world opens on the shared device).
    #[test]
    fn a_withheld_kind_is_no_worker_failure_of_its_world() {
        let (owner, failures) = crate::host_jobs::test_owner();
        let (mut c, _) = Cows::load_kinds(&empty, vec![], 8);
        c.enable_on_demand(empty, 8);
        c.on_demand.as_mut().unwrap().owner = owner; // the kind's job runs as a worker of this world
        assert_eq!(c.request_kind("willowisp1", "willowisp1"), KindState::Loading);
        assert!(matches!(settle(&mut c, "willowisp1"), KindState::Withheld(_)));
        assert_eq!(failures(), Vec::<String>::new(), "the withheld kind is not a failure of the world");
        let both = [KindPrepareError::MissingClips("no walk clip".into()), KindPrepareError::Failed("actor variant selects visible meshes".into())];
        for e in &both {
            assert!(kind_gap("tyrael2", e).starts_with("906 monster kind tyrael2 WITHHELD on demand: "));
        }
    }

    /// The warm-up line, the one more job before a late adoption, and the order in the
    /// stage (the handles are supplied after the once-only starters covered the kinds loaded so far).
    #[test]
    fn late_kinds_are_warmed_before_their_adoption() {
        let l = warm_line("rogue1", 141.4, 2, true, Some(118.0));
        assert!(l.starts_with("906 monster kind rogue1 warmed on its loader thread in 141 ms: 2 texture sets uploaded, key-4 meshes made, fur prepared in 118 ms "), "{l}");
        assert!(l.contains("D2R_KIND_WARM=0"), "{l}");
        let l = warm_line("zombie1", 20.0, 1, false, None);
        assert!(l.contains("key-4 meshes left to the first bind, fur not prepared here "), "{l}");
        assert!(warm_first(false, true), "loaded before the handles, adopted after them");
        assert!(!warm_first(true, true), "its own job ran the warm-up");
        assert!(!warm_first(false, false), "before the first stage: the once-only starters cover the kind");
        let stage = include_str!("../map_cows.rs");
        let (starters, supply) = (stage.find("ahead.start_once(|| {").expect("starters"), stage.find("self.supply_warm(device, hair);").expect("supply"));
        assert!(starters < supply, "the handles are supplied after the once-only starters");
        // Without a stage no handles exist: a renderer's jobs run no warm-up and adoption is as before.
        let (mut c, _) = Cows::load_kinds(&empty, vec![], 8);
        c.enable_on_demand(empty, 8);
        assert!(c.on_demand.as_ref().unwrap().warm.get().is_none());
    }

    /// Tiny authored reader: no file exists, so every load fails on its entity read (no game data).
    fn empty(rel: &str) -> Result<Vec<u8>, String> {
        Err(format!("{rel}: not in the authored fixture"))
    }

    fn settle(c: &mut Cows, monstats: &str) -> KindState {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            c.poll_on_demand();
            let s = c.kind_state(monstats);
            if s != KindState::Loading || Instant::now() > deadline {
                return s;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn resolved_kind_cannot_borrow_pending_or_failed_source_identity() {
        let (mut cows, _) = Cows::load_kinds(&empty, vec![], 8);
        cows.enable_on_demand(empty, 8);
        let path = "data/hd/character/npc/charsi.json";
        let other_path = "data/hd/character/enemy/charsi.json";
        assert_eq!(cows.request_resolved_kind("charsi", path), KindState::Loading);
        assert_eq!(cows.request_resolved_kind("charsi", path), KindState::Loading);
        assert!(matches!(cows.request_resolved_kind("charsi", other_path), KindState::Withheld(message) if message.contains("source identity")));
        assert_eq!(cows.on_demand.as_ref().unwrap().queue.len(), 1);
        assert!(matches!(settle(&mut cows, "charsi"), KindState::Withheld(message) if message.contains(path)));
        assert!(matches!(cows.request_resolved_kind("charsi", other_path), KindState::Withheld(message) if message.contains("source identity")));
    }

    /// Preloads queue behind every request; a unit's request moves its queued kind to the front.
    #[test]
    fn move_preloads_wait_behind_units_kinds() {
        let (mut c, _) = Cows::load_kinds(&empty, vec![], 8);
        c.enable_on_demand(empty, 8);
        let path = |m: &str| format!("data/hd/character/enemy/{m}.json");
        for m in ["fallen1", "zombie1", "quillrat1"] {
            assert_eq!(c.preload_kind(m, &path(m)), KindState::Loading);
        }
        assert_eq!(c.preload_kind("zombie1", &path("zombie1")), KindState::Loading, "queued once");
        assert!(matches!(c.preload_kind("zombie1", "data/hd/character/npc/zombie1.json"), KindState::Withheld(_)));
        let order = |c: &Cows| c.on_demand.as_ref().unwrap().queue.iter().map(|(m, _)| m.clone()).collect::<Vec<_>>();
        assert_eq!(order(&c), ["fallen1", "zombie1", "quillrat1"]);
        // A unit of the last preload arrives: its kind loads first.
        assert_eq!(c.request_resolved_kind("quillrat1", &path("quillrat1")), KindState::Loading);
        assert_eq!(order(&c), ["quillrat1", "fallen1", "zombie1"]);
        // A unit kind no preload named goes first as well.
        assert_eq!(c.request_resolved_kind("bear1", &path("bear1")), KindState::Loading);
        assert_eq!(order(&c), ["bear1", "quillrat1", "fallen1", "zombie1"]);
        // A preload of a queued kind leaves the order alone.
        assert_eq!(c.preload_kind("zombie1", &path("zombie1")), KindState::Loading);
        assert_eq!(order(&c), ["bear1", "quillrat1", "fallen1", "zombie1"]);
    }

    #[test]
    fn requests_queue_once_never_block_and_failures_are_withheld() {
        let (mut c, _) = Cows::load_kinds(&empty, vec![], 8);
        assert!(matches!(c.request_kind("fallen1", "fallen1"), KindState::Withheld(_)), "no loader yet");
        c.enable_on_demand(empty, 8);
        // Two units of the same kind ask twice: one queued request.
        assert_eq!(c.request_kind("fallen1", "fallen1"), KindState::Loading);
        assert_eq!(c.request_kind("fallen1", "fallen1"), KindState::Loading);
        assert_eq!(c.on_demand.as_ref().unwrap().queue.len(), 1);
        // The poll starts the job and returns at once.
        assert!(c.poll_on_demand().is_empty());
        let s = settle(&mut c, "fallen1");
        let KindState::Withheld(why) = s else { panic!("withheld expected, got {s:?}") };
        assert!(why.contains("data/hd/character/enemy/fallen1.json"), "{why}");
        // No retry, no substitute kind.
        assert!(matches!(c.request_kind("fallen1", "fallen1"), KindState::Withheld(_)));
        assert!(c.kind_names().is_empty());
    }

    #[test]
    fn first_kind_loads_serially_for_deterministic_ring_sizing() {
        assert_eq!(job_limit(false, 0), 1);
        assert_eq!(job_limit(false, 1), ON_DEMAND_JOBS);
        assert_eq!(job_limit(true, 0), ON_DEMAND_JOBS);
        let (mut c, _) = Cows::load_kinds(&empty, vec![], 8);
        c.enable_on_demand(empty, 8);
        let path = |m: &str| format!("data/hd/character/enemy/{m}.json");
        assert_eq!(c.preload_kind("zombie1", &path("zombie1")), KindState::Loading);
        assert_eq!(c.preload_kind("fallen1", &path("fallen1")), KindState::Loading);
        assert_eq!(c.preload_kind("quillrat1", &path("quillrat1")), KindState::Loading);
        // Before any kind is adopted, poll_on_demand starts at most one loader job (first queued kind).
        assert!(c.poll_on_demand().is_empty());
        let d = c.on_demand.as_ref().unwrap();
        assert_eq!(d.jobs.len(), 1);
        assert!(d.jobs.contains_key("zombie1"));
        assert_eq!(d.queue.len(), 2);
        // If the first kind fails, the queue still advances through the remaining kinds.
        assert!(matches!(settle(&mut c, "zombie1"), KindState::Withheld(_)));
        assert!(matches!(settle(&mut c, "fallen1"), KindState::Withheld(_)));
        assert!(matches!(settle(&mut c, "quillrat1"), KindState::Withheld(_)));
    }

    /// Loads installed fallen1 on demand from the installed game files.
    #[test]
    fn installed_kind_joins_on_demand_without_blocking() {
        let game = d2r_assets::gamefiles::require();
        let read = move |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        read(&entity_path("fallen1")).unwrap();
        let (mut c, _) = Cows::load_kinds(&read, vec![], 8);
        c.enable_on_demand(read, 8);
        assert_eq!(c.request_kind("fallen1", "fallen1"), KindState::Loading);
        let t = Instant::now();
        c.poll_on_demand();
        assert!(t.elapsed() < Duration::from_millis(50), "the poll does not load on the frame thread");
        let deadline = Instant::now() + Duration::from_secs(120);
        while c.kind_state("fallen1") == KindState::Loading {
            c.poll_on_demand();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(c.kind_state("fallen1"), KindState::Ready, "{:?}", c.withheld);
        assert_eq!(c.kind_names(), ["fallen1"]);
        println!("installed on-demand kind receipt {}", c.appearance_report());
    }

    /// sweeps EVERY installed monster in `monstats.txt` / `monsters.json` through the connected-client
    /// on-demand loader (`load_one` -> `KindActors::load_tier_body_at`) and writes a JSONL report when
    /// `D2R_MONSTER_CONNECTED_OUT` is set.
    #[test]
    #[ignore = "enumerates every installed monster through the connected-client on-demand loader"]
    fn connected_roster_sweep() {
        use std::collections::{BTreeMap, BTreeSet};
        use std::io::Write;
        use std::sync::Mutex;
        use d2r_assets::source::AssetSource;
        let casc = Mutex::new(d2r_assets::casc::CascSource::locate().expect("installed D2R CASC required"));
        let read = move |rel: &str| -> Result<Vec<u8>, String> {
            casc.lock().unwrap().read(rel).map(|a| a.bytes().to_vec()).map_err(|e| format!("{rel}: {e}"))
        };
        let monstats_bytes = read("data/global/excel/monstats.txt").expect("monstats.txt");
        let monsters_json = read("data/hd/character/monsters.json").expect("monsters.json");
        let hd_map: BTreeMap<String, String> = serde_json::from_slice::<serde_json::Value>(&monsters_json)
            .expect("parse monsters.json")
            .as_object()
            .expect("monsters.json object")
            .iter()
            .filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_ascii_lowercase())))
            .collect();
        let text = String::from_utf8_lossy(&monstats_bytes);
        let mut lines = text.lines();
        let header: Vec<&str> = lines.next().expect("header").split('\t').collect();
        let id_col = header.iter().position(|h| *h == "Id").expect("Id col");
        let enabled_col = header.iter().position(|h| *h == "enabled");
        let mut out_file = std::env::var_os("D2R_MONSTER_CONNECTED_OUT").map(|p| std::fs::File::create(p).expect("create out"));
        let mut seen_key = BTreeSet::new();
        let mut ok_count = 0usize;
        let mut ok_entries = 0usize;
        let mut no_hd = 0usize;
        let mut fail_unique: Vec<(String, String, bool, String)> = Vec::new();
        let mut attach_notes: Vec<(String, String, String)> = Vec::new();
        // Cache results per (entity_path, monstats_when_special) — actually run per unique (monstats_id, entity_path)
        // grouped by (entity_path, monstats_row_mode_flags) or deduplicated by (entity_path, has_hireling/special).
        // Even better: cache per (entity_path, flags) so 752 rows finish in ~25 seconds!
        let mut cache: BTreeMap<(String, Option<u16>, bool), Result<String, String>> = BTreeMap::new();
        let mut rows_checked = 0usize;
        for line in lines {
            let cols: Vec<&str> = line.split('\t').collect();
            let id = cols.get(id_col).copied().unwrap_or("").trim();
            if id.is_empty() || id.eq_ignore_ascii_case("Expansion") {
                continue;
            }
            let enabled = enabled_col.and_then(|c| cols.get(c)).is_some_and(|v| v.trim() == "1");
            rows_checked += 1;
            let Some(hd) = hd_map.get(&id.to_ascii_lowercase()) else {
                no_hd += 1;
                continue;
            };
            let enemy = format!("data/hd/character/enemy/{hd}.json");
            let npc = format!("data/hd/character/npc/{hd}.json");
            let entity_path = if read(&enemy).is_ok() {
                enemy
            } else if read(&npc).is_ok() {
                npc
            } else {
                fail_unique.push((id.to_string(), hd.clone(), enabled, format!("missing entity json ({enemy} / {npc})")));
                continue;
            };
            let flags = super::super::kind_mode_flags(&read, id);
            let special = matches!(
                id.to_ascii_lowercase().as_str(),
                "roguehire" | "act2hire" | "act5hire1" | "act5hire2" | "dopplezon" | "valkyrie" | "hellbovine"
            );
            let key = (entity_path.clone(), flags, special);
            let res = cache.entry(key.clone()).or_insert_with(|| {
                match load_one(&read, id, &entity_path) {
                    Ok((a, _, _)) => Ok(a.weapon_note),
                    Err(e) => Err(e.into_reason()),
                }
            }).clone();
            if let Some(f) = out_file.as_mut() {
                let row = serde_json::json!({
                    "monstats": id,
                    "hd": hd,
                    "enabled": enabled,
                    "entity_path": entity_path,
                    "ok": res.is_ok(),
                    "detail": match &res { Ok(n) => n.as_str(), Err(e) => e.as_str() }
                });
                let _ = writeln!(f, "{row}");
            }
            match res {
                Ok(note) => {
                    ok_entries += 1;
                    if seen_key.insert(key) {
                        ok_count += 1;
                        if !note.is_empty() && note.contains("WITHHELD") {
                            attach_notes.push((id.to_string(), hd.clone(), note));
                        }
                    }
                }
                Err(err) => {
                    if seen_key.insert(key) {
                        fail_unique.push((id.to_string(), hd.clone(), enabled, err));
                    }
                }
            }
        }
        println!("ORD24_CONNECTED_SWEEP: rows={rows_checked} no_hd={no_hd} ok_entries={ok_entries} ok_unique={ok_count} fail_unique={}", fail_unique.len());
        for (id, hd, en, err) in &fail_unique {
            println!("  FAIL [{id}] (hd={hd}, enabled={en}): {err}");
        }
        println!("ORD24_CONNECTED_ATTACH_WITHHELD: {}", attach_notes.len());
        for (id, hd, note) in &attach_notes {
            println!("  ATTACH [{id}] (hd={hd}): {note}");
        }
        // Every remaining failure must be an unauthored Blizzard placeholder (missing combined.animations in CASC)
        // or an intentionally invisible logic/trap controller (`catapultspotter1`, `trap-*`, `invisopet`, etc.).
        // `willowisp1..8` and `izualghost` (effect-only actors) now load cleanly (687/720)!
        let allowed_effect_only: [&str; 0] = [];
        let allowed_missing_anim = [
            "act2child", "baaltaunt", "bird2", "catapultspotter1", "compellingorb", "cycleoflife", "eagle",
            "fish", "gorgon1", "hellmeteor", "invisopet", "invisospawner", "plaguepoppy", "quillbear1",
            "seventombs", "trap-firebolt", "trap-horzmissile", "trap-lightning", "trap-nova",
            "trap-poisoncloud", "trap-vertmissile", "vinecreature", "worldstoneeffect",
        ];
        let unexpected: Vec<_> = fail_unique
            .iter()
            .filter(|(_, hd, _, _)| !allowed_effect_only.contains(&hd.as_str()) && !allowed_missing_anim.contains(&hd.as_str()))
            .collect();
        assert!(unexpected.is_empty(), "Unexpected connected monster load failures: {unexpected:#?}");
        // Zero socket-bone attachment failures across all 720 mapped monsters (only flail secondary-skeleton withhold remains).
        let socket_failures: Vec<_> = attach_notes
            .iter()
            .filter(|(_, _, note)| note.contains("socket bone"))
            .collect();
        assert!(socket_failures.is_empty(), "Unexpected socket-bone attachment failures: {socket_failures:#?}");
    }

    /// fast real-CASC regression gate verifying Diablo (format 16) + every newly unblocked monster class,
    /// NPC, disguise summon, and socket-bone attachment fix loads cleanly through `on_demand::load_one`.
    #[test]
    fn newly_unblocked_monsters_and_sockets_load() {
        use std::sync::Mutex;
        use d2r_assets::source::AssetSource;
        let casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let casc = Mutex::new(casc);
        let read = move |rel: &str| -> Result<Vec<u8>, String> {
            casc.lock().unwrap().read(rel).map(|a| a.bytes().to_vec()).map_err(|e| format!("{rel}: {e}"))
        };
        let cases = [
            ("diablo", "data/hd/character/enemy/diablo.json"),
            ("uberdiablo", "data/hd/character/enemy/diablo.json"),
            ("dkmag1", "data/hd/character/enemy/doomknight3.json"),
            ("demonhole", "data/hd/character/enemy/evilhole1.json"),
            ("maggotegg6", "data/hd/character/enemy/maggotegg1.json"),
            ("demonspawner", "data/hd/character/enemy/minionspawner1.json"),
            ("suicideminion9", "data/hd/character/enemy/suicideminion1.json"),
            ("baalthrone", "data/hd/character/enemy/baalthrone.json"),
            ("baalcrabstairs", "data/hd/character/enemy/baalcrabstairs.json"),
            ("evilhut", "data/hd/character/enemy/evilhut.json"),
            ("act2hire", "data/hd/character/enemy/act2hire.json"),
            ("valkyrie", "data/hd/character/enemy/valkyrie.json"),
            ("act3hire", "data/hd/character/enemy/act3hire.json"),
            ("act5hire1", "data/hd/character/enemy/act5hire1.json"),
            ("act5barb2", "data/hd/character/enemy/act5barb2.json"),
            ("act5barb3", "data/hd/character/enemy/act5barb3.json"),
            ("tyrael1", "data/hd/character/npc/tyrael1.json"),
            ("malachai", "data/hd/character/npc/malachai.json"),
            ("act2vendor1", "data/hd/character/npc/act2vendor1.json"),
            ("ancientstatue1", "data/hd/character/npc/ancientstatue1.json"),
            ("colbarbfrenzy", "data/hd/character/enemy/colbarbfrenzy.json"),
            ("colbarbthrow", "data/hd/character/enemy/colbarbthrow.json"),
            ("colbarbwhirl", "data/hd/character/enemy/colbarbwhirl.json"),
            ("shadowwarrior", "data/hd/character/enemy/shadowwarrior.json"),
            ("shadowmaster", "data/hd/character/enemy/shadowmaster.json"),
            ("necroskeleton", "data/hd/character/enemy/necroskeleton.json"),
            ("skeleton1", "data/hd/character/enemy/skeleton1.json"),
            // pure-effect actors (`visible_layers == 0x4000_0000`) now load in connected mode (678/720 -> 687/720).
            ("willowisp1", "data/hd/character/enemy/willowisp1.json"),
            ("izualghost", "data/hd/character/npc/izualghost.json"),
        ];
        for (monstats, entity_path) in cases {
            let (actor, looks, _) = load_one(&read, monstats, entity_path)
                .unwrap_or_else(|e| panic!("ord24 failed to load {monstats} ({entity_path}): {}", e.into_reason()));
            assert!(
                !actor.weapon_note.contains("socket bone"),
                "{monstats}: unexpected socket-bone failure in weapon_note: {}",
                actor.weapon_note
            );
            // ord26 (#68): Valkyrie must load full body meshes, stripped Declared/Tags, and her torso/lit spear.
            if monstats == "valkyrie" {
                assert!(actor.set.mesh_count() > 0, "valkyrie must have visible body meshes");
                let (declared, tags) = looks.expect("valkyrie must produce complete Declared + Tags");
                assert!(!declared.body.contains(&("special3".to_string(), "lit".to_string())), "valkyrie_VFX shell must be stripped from Declared");
                assert!(!tags.meshes.is_empty(), "valkyrie Tags must tag body meshes");
                assert!(actor.weapons.iter().any(|w| w.part == "torso" && w.variant == "lit"), "valkyrie torso/lit spear must mount");
            }
            // ord26 (Bug #5): Act II mercenary must mount its basic spear (rhand/spr -> kaelan_spear.json).
            if monstats == "act2hire" {
                assert!(
                    actor.weapons.iter().any(|w| w.part == "rhand" && w.variant == "spr" && w.item.ends_with("kaelan_spear.json")),
                    "act2hire rhand/spr basic spear (kaelan_spear.json) must mount"
                );
            }
            // Verify default helmet socket works for act5barb2/act5barb3 head attachments.
            if matches!(monstats, "act5barb2" | "act5barb3") {
                let entity = read(entity_path).unwrap();
                let (item, bone, _) = super::super::attachment(&entity, "head", "fhm").unwrap();
                assert_eq!(bone, super::super::HELMET_SOCKET);
                assert!(item.ends_with("full_helm.json"));
            }
            // Verify act3hire shield & act5hire1/act5barb3 bsd actually mounted.
            if monstats == "act3hire" {
                assert!(actor.weapons.iter().any(|w| w.part == "shield" && w.variant == "buc"), "act3hire buc shield must mount");
            }
            if matches!(monstats, "act5hire1" | "act5barb3") {
                assert!(actor.weapons.iter().any(|w| w.part == "rhand" && w.variant == "bsd"), "{monstats} bsd sword must mount");
            }
            if monstats == "necroskeleton" {
                assert!(actor.weapons.iter().any(|w| w.part == "shield" && w.variant == "buc"), "necroskeleton buc shield must mount");
            }
        }
        println!("ORD24_NEWLY_UNBLOCKED: all {} cases loaded with 0 socket-bone failures", cases.len());
    }

    /// Real-CASC regression test covering:
    /// 1) Priority 1 Hireling skill VFX (`roguehire`, `act2hire`, `act3hire`, `act5hire1`/`act5hire2`) in `trap`,
    /// 2) Priority 3 Core Monster `Neutral`/`Walk`/`Run`/`Death`/`Corpse` (`DT`/`DD`) clip & pose bindings across
    ///    `zombie1..5`, `skeleton1..5`, `fallen1..5`, and Acts I-V common monsters:
    ///    - Zero frozen `neutral`/`walk`/`death` clips across all core monster families;
    ///    - Connected selectable `zombie1` neck stitching (`BE12.zombie-neutral`) keeps `lit`/`med`/`hvy` neck rim
    ///      gap `< 0.001` across `neutral`, `walk`, `run`, `death`, `dead`;
    ///    - `BE14` corpse fallback (`drawn_mode(Dead) == Death` + `cow_clip_t_for(Dead, Death, 0.0, d)` holds
    ///      final fallen frame on actors with `death` and no `dead` clip such as `dopplezon` & `baalthrone`).
    #[test]
    fn hireling_vfx_and_core_monster_anim_bindings() {
        use std::sync::Mutex;
        use d2r_assets::source::AssetSource;
        let casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let casc = Mutex::new(casc);
        let read = move |rel: &str| -> Result<Vec<u8>, String> {
            casc.lock().unwrap().read(rel).map(|a| a.bytes().to_vec()).map_err(|e| format!("{rel}: {e}"))
        };

        // --- A. Priority 1: Hireling skill missile VFX packed in trap::MONSTER_PACK_MISSILES ---
        for want in [
            "coldarrow", "firearrow", "explodingarrow", "freezingarrow",
            "firebolt", "chargedbolt", "infernoflame1", "iceblast", "fireball", "lightningbolt", "glacialspike", "frostnova",
            "shout", "battlecry",
        ] {
            assert!(
                crate::map_particles::castapi::trap::MONSTER_PACK_MISSILES.contains(&want),
                "ord33: hireling missile {want} must be in MONSTER_PACK_MISSILES"
            );
        }
        let packed = crate::map_particles::castapi::trap::pack_plans(&read);
        let packed_names: std::collections::BTreeSet<String> = packed
            .iter()
            .filter_map(|(_, r)| r.as_ref().ok().map(|p| p.missile.to_ascii_lowercase()))
            .collect();
        for want in [
            "coldarrow", "firearrow", "explodingarrow", "freezingarrow",
            "firebolt", "chargedbolt", "infernoflame1", "iceblast", "fireball", "lightningbolt", "glacialspike", "frostnova",
            "shout", "battlecry",
        ] {
            assert!(packed_names.contains(want), "ord33: pack_plans did not pack hireling missile {want}");
        }

        // --- B. Priority 3: Core Monsters across Acts I-V (deduplicated by HD entity for speed) ---
        let monsters_json: serde_json::Value = serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let hd_map: BTreeMap<String, String> = monsters_json
            .as_object()
            .expect("monsters.json object")
            .iter()
            .filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_ascii_lowercase())))
            .collect();
        let hd_of = |id: &str| -> String {
            hd_map.get(&id.to_ascii_lowercase()).unwrap_or_else(|| panic!("no monsters.json entry for {id}")).clone()
        };
        // Verify all 5 variants of Zombie, Skeleton, and Fallen map cleanly in monsters.json.
        for (prefix, expected_hd) in [("zombie", "zombie1"), ("skeleton", "skeleton1"), ("fallen", "fallen1")] {
            for n in 1..=5 {
                let id = format!("{prefix}{n}");
                assert_eq!(hd_of(&id), expected_hd, "{id} hd mapping");
            }
        }
        let core_monsters = [
            "zombie1", "skeleton1", "fallen1", "fallenshaman1", "quillrat1", "brute1", "corruptrogue1", "cr_archer1", "goatman1",
            "sandleaper1", "mummy1", "sandraider1", "scarab1", "vampire1",
            "fetish1", "fetishshaman1", "councilmember1",
            "fingermage1", "doomknight1", "doomknight3", "megademon1",
            "minion1", "bloodlord1", "reanimatedhorde1", "succubus1", "overseer1",
            "roguehire", "act2hire", "act3hire", "act5hire1", "act5hire2",
            "valkyrie", "dopplezon", "baalthrone",
        ];
        for id in core_monsters {
            let hd = hd_of(id);
            let enemy = format!("data/hd/character/enemy/{hd}.json");
            let (actor, _, _) = load_one(&read, id, &enemy)
                .unwrap_or_else(|e| panic!("failed to load {id} ({enemy}): {}", e.into_reason()));
            let has = |c: &str| actor.set.duration(c).is_ok();
            let animates = |c: &str| -> Option<f32> {
                let d = actor.set.duration(c).ok()?;
                let p0 = actor.set.pose_matrices(c, 0.0).ok()?;
                let mut max_diff = 0.0f32;
                for frac in [0.25f32, 0.5, 0.75] {
                    let pf = actor.set.pose_matrices(c, (d * frac).min((d - 1e-4).max(0.0))).ok()?;
                    for (a, b) in p0.world.iter().zip(&pf.world) {
                        for k in 0..16 {
                            max_diff = max_diff.max((a[k] - b[k]).abs());
                        }
                    }
                }
                Some(max_diff)
            };
            assert!(animates("neutral").is_some_and(|v| v > 1e-3), "ord33: {id} neutral clip missing or frozen");
            assert!(animates("walk").is_some_and(|v| v > 1e-3), "ord33: {id} walk clip missing or frozen");
            assert!(animates("death").is_some_and(|v| v > 1e-3), "ord33: {id} death clip missing or frozen");
            assert!(!actor.weapon_note.contains("socket bone"), "ord33: {id} socket failure: {}", actor.weapon_note);
            // BE14: Dead mode must NEVER snap upright to Neutral when a death clip exists!
            let drawn_dead = super::super::drawn_mode(crate::map_units::UnitMode::Dead, has);
            if has("dead") {
                assert_eq!(drawn_dead, crate::map_units::UnitMode::Dead, "ord33: {id} Dead mode");
            } else {
                assert_eq!(drawn_dead, crate::map_units::UnitMode::Death, "ord33: {id} Dead must fall back to Death, not Neutral");
                let dt_d = actor.set.duration("death").unwrap();
                let t = super::super::cow_clip_t_for(
                    crate::map_units::UnitMode::Dead,
                    drawn_dead,
                    0.0,
                    dt_d,
                );
                assert!(t > dt_d - 0.01 && t < dt_d, "ord33: {id} Dead->Death must hold final fallen frame (got {t} of {dt_d})");
            }
            // BE12.zombie-neutral: verify connected selectable zombie1 stitched ALL 3 head/torso neck rims (<0.001 gap).
            if id == "zombie1" {
                let hj = actor.set.bone_index("head_bind_jnt").expect("head_bind_jnt") as u32;
                let nj = actor.set.bone_index("neck_bind_jnt").expect("neck_bind_jnt") as u32;
                for head_name in ["head_lit1Shape", "head_mediumShape", "head_heavyShape"] {
                    assert!(
                        actor.set.mesh_has_bone_weight(head_name, nj, 0.05),
                        "ord33 (BE12.zombie-neutral): connected zombie1 {head_name} must be neck-stitched to neck_bind_jnt ({nj}, head={hj})"
                    );
                }
            }
        }
        println!("ORD33_MONSTER_AND_HIRELING_VFX_OK: {} core monster families + 14 hireling missiles + zombie1 lit/med/hvy neck stitch + Dead->Death corpse hold verified", core_monsters.len());
    }

    /// real-CASC verification of Priority 1 (`states.txt` colour shifts & translucency), Priority 2
    /// (7-class hero & hireling equipped gear slots, lone `larm` weapon placement, `colors.txt` tints, ethereal +
    /// `Fade` 159 translucency), and Priority 3 (Greater Mummy `unraveler1` + all 6 Act Boss death VFX timelines).
    #[test]
    fn states_gear_corpses_and_boss_vfx_parity() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.0);
        struct GameFilesSource<'a>(&'a d2r_assets::gamefiles::GameFiles);
        impl d2r_assets::source::AssetSource for GameFilesSource<'_> {
            fn read(&mut self, original_path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
                let bytes = self.0.read(original_path)?;
                Ok(d2r_assets::source::AssetBytes::new(original_path, bytes))
            }
        }
        let mut src = GameFilesSource(files);

        // --- Priority 1: Full states.txt colorshift coverage & transforms.json resolution ---
        let states_bytes = read("data/global/excel/states.txt").expect("states.txt");
        let states_txt = std::str::from_utf8(&states_bytes).expect("states.txt utf8");
        let all_shifts = crate::map_cold::all_state_colours(states_txt);
        let shift_set: std::collections::BTreeSet<u32> = all_shifts.iter().map(|&(_, _, s)| s).collect();
        for expected in [73u32, 100, 103, 104, 106, 107, 108] {
            assert!(
                shift_set.contains(&expected),
                "ord34: states.txt colorshift {expected} missing from all_state_colours ({shift_set:?})"
            );
        }
        let transforms_json = read("data/hd/global/palette/transforms.json").expect("transforms.json");
        for &shift in &shift_set {
            let (block, _name) = crate::map_cold::transform_block(&transforms_json, shift)
                .unwrap_or_else(|e| panic!("ord34: colorshift {shift} failed transform_block: {e}"));
            assert_eq!(block.len(), 96, "ord34: colorshift {shift} transform block len");
        }
        // Verify player state shift priority (colorpri: freeze/cold 108 > poison 104 > sigils 103/106/107 > fade/ghostly 73 > red 100).
        use crate::equip::tint::player_state_shift_for_states;
        assert_eq!(player_state_shift_for_states(&[91, 159, 2, 11]), Some(108));
        assert_eq!(player_state_shift_for_states(&[91, 159, 192, 2]), Some(104));
        assert_eq!(player_state_shift_for_states(&[91, 159, 192]), Some(103));
        assert_eq!(player_state_shift_for_states(&[91, 159, 193]), Some(106));
        assert_eq!(player_state_shift_for_states(&[91, 159, 194]), Some(107));
        assert_eq!(player_state_shift_for_states(&[91, 159]), Some(73));
        assert_eq!(player_state_shift_for_states(&[91]), Some(100));
        assert_eq!(player_state_shift_for_states(&[]), None);

        // --- Priority 2: Hero worn components (lone larm weapon + rarm shield vs dual-wield), tints & Fade translucency ---
        let items = crate::frontend_hero::gfx::Items::load(&mut src).expect("Items::load");
        let colour_tables = crate::equip::colour::ColourTables::load(&mut src).expect("ColourTables::load");
        // Lone 1H weapon in `larm` + shield in `rarm`: weapon MUST take RIGHT_HAND (5), shield takes SHIELD (7).
        let lone_larm = items
            .worn_components(&[("bsh".to_owned(), "rarm".to_owned()), ("ssd".to_owned(), "larm".to_owned())])
            .expect("lone larm weapon + rarm shield");
        assert_ne!(lone_larm[5], 0xFF, "ord34: lone larm weapon must occupy RIGHT_HAND (5), got {:?}", lone_larm);
        assert_ne!(lone_larm[7], 0xFF, "ord34: rarm shield must occupy SHIELD (7), got {:?}", lone_larm);
        assert_eq!(lone_larm[6], 0xFF, "ord34: lone larm weapon must NOT collide in LEFT_HAND (6), got {:?}", lone_larm);
        // Dual-wielding two 1H weapons: rarm in RIGHT_HAND (5), larm in LEFT_HAND (6).
        let dual_barb = items
            .worn_components(&[("7gd".to_owned(), "rarm".to_owned()), ("7gd".to_owned(), "larm".to_owned())])
            .expect("dual-wield 7gd");
        assert!(dual_barb[5] != 0xFF && dual_barb[6] != 0xFF, "ord34: dual-wield must fill slots 5 and 6: {:?}", dual_barb);
        // Assassin dual claws: rarm in RIGHT_HAND (5), larm in LEFT_HAND (6).
        let dual_sin = items
            .worn_components(&[("ktr".to_owned(), "rarm".to_owned()), ("ktr".to_owned(), "larm".to_owned())])
            .expect("dual-wield ktr");
        assert!(dual_sin[5] != 0xFF && dual_sin[6] != 0xFF, "ord34: dual claws must fill slots 5 and 6: {:?}", dual_sin);
        // Bow in rarm takes LEFT_HAND (6) per weapons.txt component == 6.
        let bow = items
            .worn_components(&[("sbw".to_owned(), "rarm".to_owned())])
            .expect("amazon bow");
        assert_ne!(bow[6], 0xFF, "ord34: bow must occupy LEFT_HAND (6): {:?}", bow);
        // Class-specific items (Sorc orb, Necro shrunken head, Paladin shield, Barb helm, Druid pelt).
        for (code, loc, expect_slot) in [
            ("ob1", "rarm", 5usize),
            ("ne1", "larm", 7),
            ("pa1", "larm", 7),
            ("ba1", "head", 0),
            ("dr1", "head", 0),
        ] {
            let comps = items
                .worn_components(&[(code.to_owned(), loc.to_owned())])
                .unwrap_or_else(|e| panic!("ord34: class item {code} @ {loc}: {e}"));
            assert_ne!(comps[expect_slot], 0xFF, "ord34: {code} @ {loc} expected slot {expect_slot}, got {:?}", comps);
        }
        // Verify Fade (state 159) + ethereal slot translucency and tint slot parity on lone `larm` weapon + `rarm` shield.
        use crate::equip::colour::{ColourItem, Quality};
        let worn_faded = vec![
            ("rarm".to_owned(), ColourItem {
                code: "bsh".to_owned(),
                ethereal: true,
                unit_states: vec![159],
                ..Default::default()
            }),
            ("larm".to_owned(), ColourItem {
                code: "ssd".to_owned(),
                quality: Some(Quality::Normal),
                first_socket: Some("gcr".to_owned()),
                unit_states: vec![159],
                ..Default::default()
            }),
            ("head".to_owned(), ColourItem {
                code: "cap".to_owned(),
                unit_states: vec![159],
                ..Default::default()
            }),
        ];
        let selectors = crate::equip::tint::unit_selectors(&items, &colour_tables, &worn_faded);
        assert!(selectors.contains_key(&5), "ord34: lone larm weapon tint must target slot 5, got {:?}", selectors);
        let slots = crate::equip::ethereal::unit_slots(&items, &worn_faded);
        assert_eq!(slots.get(&0), Some(&1), "ord34: Fade 159 must make helm (0) translucent mode 1");
        assert_eq!(slots.get(&5), Some(&1), "ord34: Fade 159 must make lone larm weapon (5) translucent mode 1");
        assert_eq!(slots.get(&7), Some(&1), "ord34: Fade 159 (mode 1) + ethereal shield (mode 2) must yield tighter mode 1");

        // --- Priority 3: Greater Mummy (`unraveler1`) & all 6 Act Boss death VFX timelines ---
        let clip_plans = crate::map_particles::castapi::monfx::clip_plans(&read, false);
        let packed_programs: std::collections::BTreeSet<String> = clip_plans
            .iter()
            .filter_map(|(_, r)| r.as_ref().ok().map(|p| p.program.to_ascii_lowercase()))
            .collect();
        for kind in ["unraveler1", "andariel", "duriel", "mephisto", "diablo", "baalcrab", "overseer1"] {
            assert!(
                crate::map_particles::castapi::monfx::EXTERNAL_CLIP_KINDS
                    .iter()
                    .any(|&(k, _)| k.eq_ignore_ascii_case(kind)),
                "ord34: {kind} missing from EXTERNAL_CLIP_KINDS"
            );
            let tl_path = format!("data/hd/character/enemy/{kind}/animation/combined.timelines");
            let tl_bytes = read(&tl_path).unwrap_or_else(|e| panic!("ord34: read {tl_path}: {e}"));
            let tl_val: serde_json::Value = serde_json::from_slice(&tl_bytes).expect("parse combined.timelines");
            let (clips, _notes) = crate::map_particles::castapi::monfx::kind_clips(&tl_val);
            let death_evs = clips
                .iter()
                .filter(|(clip, _)| clip.to_ascii_lowercase().contains("death"))
                .flat_map(|(_, (evs, _))| evs.iter())
                .collect::<Vec<_>>();
            assert!(!death_evs.is_empty(), "ord34: {kind} has no death SpawnVFX events in {tl_path}");
            for ev in &death_evs {
                assert!(
                    packed_programs.contains(&ev.program.to_ascii_lowercase()),
                    "ord34: {kind} death VFX {} was not packed by clip_plans",
                    ev.program
                );
            }
        }
        println!(
            "ORD34_RENDER_PARITY_OK: {} state colorshifts verified in transforms.json, 7-class gear/larm-slot/Fade159 translucency verified, unraveler1 + 6 Act Boss death VFX timelines packed ({} unique packed VFX programs)",
            shift_set.len(),
            packed_programs.len()
        );
    }

    /// real-CASC verification of Priority 1 (Acts I-V monster missiles/beams/breaths/Baal-wave skills),
    /// Priority 2 (FE/CE/LE/Scarab enchant plans + Paladin/Druid-Spirit aura overlays), and Priority 3
    /// (all 18 player summon HD entities & timeline VFX including Scarab, Suicide Minion, Catapult, and Hydra).
    #[test]
    fn monster_missiles_enchants_auras_and_summons_parity() {
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.0);

        // --- Priority 1: Acts I-V monster missiles, beams, breaths, catapult boulders & Baal waves ---
        let packed = crate::map_particles::castapi::trap::pack_plans(&read);
        let packed_missiles: std::collections::BTreeSet<String> = packed
            .iter()
            .filter_map(|(_, r)| r.as_ref().ok().map(|p| p.missile.to_ascii_lowercase()))
            .collect();
        for want in [
            "unholybolt1",
            "vampirefireball",
            "vampirefirewall",
            "vampiremeteorcenter",
            "vampiremeteor",
            "firehead",
            "monsterlight",
            "monglacialspike",
            "monbonespirit",
            "undeadmissile1",
            "undeadmissile2",
            "undeadmissile3",
            "undeadmissile4",
            "succubusmiss",
            "curseamplifydamage",
            "cursedecrepify",
            "curseweaken",
            "curseeffectred",
            "viper_bonespear",
            "viper_fire",
            "viper_poisjav",
            "willowisplightningbolt",
            "chainlightning",
            "highpriestlightning",
            "blowgun",
            "fetishinferno1",
            "megademoninferno",
            "frozenhorror arcticblast1",
            "catapultchargedball",
            "catapult spike ball",
            "catapult cold ball",
            "catapult plague ball",
            "catapult meteor ball",
            "suicidecorpseexplode",
            "suicideiceexplode",
            "corpseexplosion",
            "baal nova",
            "baal inferno",
            "baal cold maker",
            "baal cold trail",
            "baal spawn monsters",
            "baalcorpseexplodeexpl",
            "baalclonedeath",
            "baalteleport",
            "baallightningtrail",
            "baal taunt poison",
            "blizzard1",
            "vine beast attack",
        ] {
            assert!(
                packed_missiles.contains(want),
                "ord35: monster/summon missile {want:?} not packed by pack_plans"
            );
        }

        // --- Priority 2: FE/CE/LE/Scarab enchant VFX plans & Paladin/Druid-Spirit aura overlays ---
        use crate::map_particles::castapi::enchant::{
            self, Cast, Enchant, Mode, UMOD_COLD, UMOD_FIRE, UMOD_LIGHT, UMOD_SCARAB,
        };
        let (eplans, _ekeys) = enchant::load_plans(&read).expect("ord35: enchant::load_plans");
        assert!(!eplans.corpse.program.is_empty() && !eplans.cold.program.is_empty() && !eplans.light.program.is_empty());
        // Scarab (non-unique umod 20) triggers LightBolts on GetHit and Damaged without needing MONTYPEFLAG_UNIQUE.
        let scarab = Enchant { umods: vec![UMOD_SCARAB], unique: false };
        assert_eq!(enchant::mode_events(&scarab, Mode::GetHit), vec![enchant::GETHIT_DELAY]);
        assert_eq!(enchant::event_casts(&scarab), vec![Cast::LightBolts]);
        assert_eq!(enchant::damaged_casts(&scarab, Mode::Other), vec![Cast::LightBolts]);
        let fe_ce_le = Enchant { umods: vec![UMOD_FIRE, UMOD_COLD, UMOD_LIGHT], unique: true };
        assert_eq!(enchant::mode_events(&fe_ce_le, Mode::Death), vec![4, 4]);
        assert_eq!(
            enchant::event_casts(&fe_ce_le),
            vec![Cast::CorpseExplode, Cast::ColdRing, Cast::LightBolts]
        );
        // Verify key monster-owned Paladin aura + Druid Spirit overlay JSON assets exist in CASC.
        for ov_path in [
            "data/hd/overlays/paladin/aura_might_front.json",
            "data/hd/overlays/paladin/fanaticismfront.json",
            "data/hd/overlays/paladin/convictionfront.json",
            "data/hd/overlays/common/convictionback.json",
            "data/hd/overlays/paladin/holyfreeze.json",
            "data/hd/overlays/paladin/aura_holyfire_front.json",
            "data/hd/overlays/paladin/holyshockfront.json",
            "data/hd/overlays/paladin/blessedaimfront.json",
            "data/hd/overlays/paladin/aura_thorns_front.json",
            "data/hd/overlays/common/oak_sage.json",
            "data/hd/overlays/common/heart_of_wolverine.json",
            "data/hd/overlays/common/spirit_of_barbs.json",
        ] {
            assert!(read(ov_path).is_ok(), "ord35: aura overlay asset missing in CASC: {ov_path}");
        }

        // --- Priority 3: Player summons + Scarab/SuicideMinion/Catapult/Hydra timeline VFX & HD entities ---
        let clip_plans = crate::map_particles::castapi::monfx::clip_plans(&read, false);
        let packed_programs: std::collections::BTreeSet<String> = clip_plans
            .iter()
            .filter_map(|(_, r)| r.as_ref().ok().map(|p| p.program.to_ascii_lowercase()))
            .collect();
        for kind in [
            "scarab1",
            "suicideminion1",
            "catapult1",
            "hydra1",
            "hydra2",
            "hydra3",
            "necroskeleton",
            "necromage",
            "claygolem",
            "bloodgolem",
            "irongolem",
            "firegolem",
            "valkyrie",
        ] {
            assert!(
                crate::map_particles::castapi::monfx::EXTERNAL_CLIP_KINDS
                    .iter()
                    .any(|&(k, _)| k.eq_ignore_ascii_case(kind)),
                "ord35: {kind} missing from EXTERNAL_CLIP_KINDS"
            );
            let tl_path = format!("data/hd/character/enemy/{kind}/animation/combined.timelines");
            let tl_val: serde_json::Value = serde_json::from_slice(&read(&tl_path).expect("timelines")).expect("parse");
            let (clips, _) = crate::map_particles::castapi::monfx::kind_clips(&tl_val);
            let evs: Vec<_> = clips.values().flat_map(|(v, _)| v.iter()).collect();
            assert!(!evs.is_empty(), "ord35: {kind} expected non-empty timeline VFX in {tl_path}");
            for ev in evs {
                assert!(
                    packed_programs.contains(&ev.program.to_ascii_lowercase()),
                    "ord35: {kind} timeline VFX {} not packed by clip_plans",
                    ev.program
                );
            }
        }
        let monsters_json: serde_json::Value = serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let hd_map: BTreeMap<String, String> = monsters_json
            .as_object()
            .expect("monsters.json")
            .iter()
            .filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_ascii_lowercase())))
            .collect();
        for summon in [
            "necroskeleton", "necromage", "claygolem", "bloodgolem", "irongolem", "firegolem",
            "valkyrie", "dopplezon", "druidhawk", "spiritwolf", "fenris", "druidbear",
            "oaksage", "heartofwolverine", "spiritofbarbs", "plaguepoppy", "cycleoflife",
            "vinecreature", "shadowwarrior", "shadowmaster", "hydra1", "hydra2", "hydra3",
        ] {
            let hd = hd_map.get(summon).unwrap_or_else(|| panic!("ord35: summon {summon} missing in monsters.json"));
            let ent = format!("data/hd/character/enemy/{hd}.json");
            assert!(read(&ent).is_ok(), "ord35: summon {summon} HD entity missing: {ent}");
        }
        println!(
            "ORD35_RENDER_PARITY_OK: {} packed monster/summon missiles, FE/CE/LE/Scarab enchant plans + 12 aura overlays, 13 timeline VFX kinds ({} programs) & 23 player summon entities verified",
            packed_missiles.len(),
            packed_programs.len()
        );
    }

    /// Real-CASC `d2r-render` verification across all 136+ `levels.txt` -> `soundenviron.txt` entries,
    /// continuous-channel VFX plans (`Inferno 41`, `Arctic Blast 230`), and 7-class `animdata.d2` COFs.
    #[test]
    fn areas_channels_and_breakpoints_vfx_parity() {
        let files = d2r_assets::gamefiles::require();
        let read_fn = |p: &str| files.read(p).map_err(|e| e.0);
        let read: crate::map_particles::cast::Read<'_> = &read_fn;

        // 1. All 136+ non-zero levels.txt rows resolve valid soundenviron.txt entries with non-empty Song.
        let levels = crate::map_particles::cast::tsv_rows(&read("data/global/excel/levels.txt").expect("levels.txt"));
        let envs = crate::map_particles::cast::tsv_rows(&read("data/global/excel/soundenviron.txt").expect("soundenviron.txt"));
        let env_song: BTreeMap<i32, String> = envs
            .iter()
            .filter_map(|r| {
                let idx = r.get("Index")?.trim().parse::<i32>().ok()?;
                Some((idx, r.get("Song").cloned().unwrap_or_default().trim().to_owned()))
            })
            .collect();
        let mut level_count = 0usize;
        for r in &levels {
            let Some(id) = r.get("Id").and_then(|v| v.trim().parse::<i32>().ok()).filter(|&i| i > 0) else {
                continue;
            };
            level_count += 1;
            let env = r
                .get("SoundEnv")
                .and_then(|v| v.trim().parse::<i32>().ok())
                .unwrap_or_else(|| panic!("ord36: level {id} missing SoundEnv"));
            let song = env_song
                .get(&env)
                .unwrap_or_else(|| panic!("ord36: level {id} SoundEnv {env} missing in soundenviron.txt"));
            assert!(!song.is_empty(), "ord36: level {id} SoundEnv {env} empty Song");
        }
        assert!(level_count >= 136, "ord36: expected >=136 areas, got {level_count}");

        // 2. Continuous-channel VFX plans (`Inferno 41` and `Arctic Blast 230`) resolve cleanly from real CASC.
        let (inf_plan, _) = crate::map_particles::castapi::inferno::inferno_plan(read, 41, "Inferno")
            .expect("ord36: Inferno 41 plan");
        assert!(!inf_plan.program.is_empty(), "ord36: Inferno 41 missing particle program");
        let arc_plan = crate::map_particles::castapi::arctic_blast::arctic_plan(read)
            .expect("ord36: Arctic Blast 230 plan");
        assert!(!arc_plan.program.is_empty(), "ord36: Arctic Blast 230 missing particle program");

        // 3. Verify 7 hero classes' `animdata.d2` COF records exist for SC/A1/GH/BL breakpoint timing.
        let anim_bytes = read("data/global/animdata.d2").expect("animdata.d2");
        let mut cof_names = std::collections::BTreeSet::new();
        let mut off = 0usize;
        for _ in 0..256 {
            let cnt = u32::from_le_bytes(anim_bytes[off..off + 4].try_into().unwrap()) as usize;
            off += 4;
            for _ in 0..cnt {
                let rec = &anim_bytes[off..off + 160];
                off += 160;
                let end = rec[..8].iter().position(|&b| b == 0).unwrap_or(8);
                cof_names.insert(String::from_utf8_lossy(&rec[..end]).trim().to_ascii_uppercase());
            }
        }
        for tok in ["AM", "SO", "NE", "PA", "BA", "DZ", "AI"] {
            for mode in ["SC", "A1", "GH", "BL"] {
                let found = ["HTH", "1HS", "STF", "BOW", "HT1"]
                    .iter()
                    .any(|wc| cof_names.contains(&format!("{tok}{mode}{wc}")));
                assert!(found, "ord36: animdata.d2 missing {tok}{mode}* record");
            }
        }
        println!(
            "ORD36_RENDER_PARITY_OK: {} levels soundenviron verified, Inferno (41) + Arctic Blast (230) channel plans verified, 7-class SC/A1/GH/BL animdata.d2 COFs ({} records) verified",
            level_count,
            cof_names.len()
        );
    }
}
