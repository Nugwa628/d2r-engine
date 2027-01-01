//! object_pick actors: server-supplied HD objects (first user: the class-267 stash) as one
//! actor set of the monster world frame (`world_frame::actors::WorldActors`). Mounted by
//! `object_pick` as `object_pick::actors`; every path here is crate-absolute.
//!
//! # Host input ([`ServerObjectHost`])
//!
//! - The world frame host (step 6 `WorldScene`) implements [`ServerObjectHost`] beside
//!   `WorldFrameHost`; no method is added to monster's trait.
//! - `object_command(key, object)` is d2r-client `stash_pick::ObjectCommand::host_command` unchanged: removal is
//!   `None`, and a reassigned or reused GUID arrives as a removal of the old key and a supply of a new key.
//! - [`supply_host`] and [`bounds_host`] are the bodies for a host that keeps an
//!   `Option<ServerObjects>` and the regular camp object models.
//! - Frame lifetime (`world_host::client`, grassref patch): before `Scene::frame` the host clears the
//!   last boxes, calls [`ServerObjects::rebind`], [`ServerObjects::resolve_ground`] and
//!   `begin` with the frame camera; the Scene core stages and records the set after the camp models; right after
//!   `Scene::frame` the host stores [`bounds_host`] under the same camera. A failed frame keeps no boxes, and a
//!   set that did not stage this frame gives none.
//!
//! # What it binds
//!
//! - **Live key:** the host's opaque supplier key per instance ([`object_key`]: the client's object generation
//!   and server GUID, d2r-client `stash_pick::ObjectKey`). Spawn, despawn and reset come from the host's object
//!   commands. A respawned or reassigned GUID gets a new generation, so the old key never matches again.
//! - **Current matrix:** each frame, every placed instance gets its part worlds from the camp placement rule
//!   ([`crate::object_pick::PLACEMENT`], HYPOTHESIS) at the host ground ([`ServerObjects::resolve_ground`]). The set
//!   stores the exact list it passed to `ModelInstances::stage_terrain` this frame.
//! - **Visible projected geometry only:** [`ServerObjects::drawn_bounds`] reads
//!   [`crate::object_pick::drawn_objects`] over that list (staged-prefix rule: only owners whose every part staged), under the
//!   frame's view-projection, and keeps only rectangles that overlap the output.
//!   [`ServerObjects::hit`] gives the exact triangle depth over the same list.
//!
//! # Draw (no pass change)
//!
//! - One shared `ModelInstances` per definition path (immutable meshes and textures shared by every instance).
//! - One own bank ring per kind, as `camp_fx::CampModels::stage` (3 frames). The ring has a fixed
//!   number of windows: the model bind groups capture the ring buffer at their first bind, so a resized ring would
//!   leave them reading the old buffer. Instances beyond the ring are skipped (`skipped_ring_full`), so they are
//!   not drawn and not pickable.
//! - `record_props` draws the staged instances in the Standard props pass, with the original Standard pipeline
//!   depth test and write, so depth and occlusion stay those of the props pass.
//! - No weighted draws.
//!
//! # Unknown geometry stays unpickable
//!
//! - The fallback stage resolves authored model paths and LOD0 alternatives, and applies each retained part's
//!   authored visibility mask. The Act I waypoint retains its installed torso when its special1 model is absent.
//! - A missing definition, an empty retained part list or a refused model (such as non-cloth skinning without
//!   posed rows) leaves the kind without drawn bounds.
//! - No host ground under the instance, or a non-finite placement: no matrix this frame. The instance is not drawn
//!   and not pickable.
//! - A stage error, a missing donor window or a full ring: those instances are not drawn and not pickable.
//!
//! # Regular objects first (supply and rebind)
//!
//! - The host hands every server object to [`ServerObjects::supply`] (record, definition, HD ground), not to
//!   `spawn`.
//! - Each frame, before the begin site, [`ServerObjects::rebind`] binds them against the regular path's
//!   preset objects (`CampModels::presets`, [`crate::object_pick::bind_presets`]):
//!   - a bound object is drawn by the regular path only: it is despawned here, and the host takes its bounds from
//!     [`crate::object_pick::preset_bounds`];
//!   - an unbound object is spawned here (drawn and pickable by this set);
//!   - an ambiguous one (two server objects on one preset) is neither: the preset still draws.
//! - An explicitly disabled camp model comparison also hides the server's Bank. With camp models enabled,
//!   an unavailable preset still allows the supplied Bank to draw here.
//! - A spawn refusal is returned once per supply, not every frame.
//!
//! # UNRESOLVED
//!
//! - Object heading and ground rule ([`crate::object_pick::PLACEMENT`]); live object mode (0x0E); object versus monster hover
//!   priority (host policy, d2r-client `stash_pick::pick_world`).

/// clientportal round 1319: HD door mode clips on both object hosts (this set and the regular camp models).
#[path = "door_anim.rs"]
pub mod door_anim;
#[path = "hidden_doors.rs"]
pub mod hidden_doors;

use crate::object_pick::{bind_presets, drawn_objects, exact_object, object_hit, part_worlds, preset_bounds, root_world, ObjectDefinition, PresetBinding, PresetObject, ServerObject};
use crate::map_actor::ModelInstances;
use crate::map_terrain::BankRing;
use crate::map_viewer::{mul, M4};
use crate::world_frame::actors::{StageInputs, WeightedTargets, WorldActors};
use d2r_assets::source::AssetSource;
use std::cell::RefCell;
use std::collections::BTreeMap;

/// Moves act-space HD ground coordinates into the generated plan's local frame.
pub fn act_to_plan_hd(act_hd: [f32; 2], plan_origin_tiles: [i32; 2]) -> [f32; 2] {
    use d2r_map::placement::{CELL_HD, CELL_TILES};
    let hd_per_tile = CELL_HD as f32 / CELL_TILES as f32;
    let [x, z] = plan_origin_tiles.map(|tile| tile as f32 * hd_per_tile);
    [act_hd[0] - x, act_hd[1] - z]
}

/// Server object input of a world frame host, by supplier key (module notes, "Host input").
pub trait ServerObjectHost {
    /// A server object the client was told about, `Some((objects.txt record, installed HD definition path, act-space
    /// HD ground x z))`, or its removal (`None`).
    fn object_command(&mut self, key: u64, object: Option<(i32, &str, [f32; 2])>);
    /// Screen boxes (output pixels, y down) of the server objects drawn in the last frame: an object on a placed
    /// preset from the regular instance, any other from this set ([`ServerObjects::bounds_with_regular`]).
    fn object_bounds(&self) -> Vec<(u64, [f32; 4])>;
    // Exact screen box for a GPU-posed object; None if object_bounds is already exact, Some(None) if off-screen.
    fn exact_object_box(&self, _key: u64) -> Option<Option<[f32; 4]>> { None }
    /// Interaction only, keyed by supplier, record and the mode that actually hid the model.
    fn hidden_door_bounds(&self) -> Vec<hidden_doors::Row> { Vec::new() }
    /// Object roots in the same frame and output coordinates as their raw boxes.
    fn object_root_pixels(&self) -> &[(u64, [f32; 2])] { &[] }
    /// The drawn Bank root in the same frame and output coordinates as its box.
    fn stash_root_pixels(&self) -> Option<(u64, [f32; 2])> { None }
}

/// Supplies a plan-local object or removal to a host's optional set.
pub fn supply_host(set: Option<&mut ServerObjects>, key: u64, object: Option<(i32, &str, [f32; 2])>) {
    if let Some(set) = set {
        set.supply(key, object);
    }
}

/// The boxes of one host frame, computed right after `Scene::frame` returned for it: `regular` = the camp models'
/// (`models`, `worlds`, `owners`) as that frame staged them, `None` without them or before the owners hook (bound
/// objects then have no box); `vp` = that frame's view x projection (the one the host gave `begin`).
/// The host stores the result for `object_bounds` until its next frame, and clears it when a frame fails.
pub fn bounds_host(set: Option<&ServerObjects>, regular: Option<(&ModelInstances, &[(usize, [f32; 16])], &[usize])>, vp: &M4, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
    set.map_or_else(Vec::new, |s| s.bounds_at(regular, vp, size))
}

/// Frames of each kind's bank ring (camp own ring).
pub const RING_FRAMES: u32 = 3;

/// The supplier key of an object instance: `(generation << 32) | guid`, below the renderer's external bit (62), as
/// `world_frame::server_key`. `None` when `generation` does not fit (2^30 and above): such an instance is
/// not bound, so it is not pickable.
pub fn object_key(generation: u32, guid: u32) -> Option<u64> {
    (generation < 1 << 30).then(|| (u64::from(generation) << 32) | u64::from(guid))
}

/// Whether a pixel rectangle `[x, y, w, h]` overlaps the output `size`.
pub fn on_screen(r: [f32; 4], size: [f32; 2]) -> bool {
    r[0] < size[0] && r[1] < size[1] && r[0] + r[2] > 0. && r[1] + r[3] > 0.
}

/// Root world at the host ground, or `None` (no ground under the instance, or a non-finite placement).
pub fn place(def: &ObjectDefinition, ground_hd: [f32; 2], ground: &dyn Fn(f32, f32) -> Option<f32>) -> Option<[f32; 16]> {
    let y = ground(ground_hd[0], ground_hd[1])?;
    let [x, y, z] = crate::unit_ray::feet(ground_hd, y); // An object is a unit; drawn on the unit ray
    root_world(def, [x, z], y).ok()
}

/// The stage list of one kind: per placed instance (in the given order), every part world with its model index,
/// and the owner key of each entry. An instance whose part worlds do not compose is left out.
pub fn instance_worlds<'a>(def: &ObjectDefinition, part_models: &[usize], roots: impl IntoIterator<Item = (u64, &'a [f32; 16])>) -> (Vec<(usize, [f32; 16])>, Vec<u64>) {
    let (mut worlds, mut owners) = (Vec::new(), Vec::new());
    for (key, root) in roots {
        let Ok(parts) = part_worlds(def, root) else { continue };
        if parts.len() != part_models.len() {
            continue;
        }
        for (mi, w) in part_models.iter().zip(parts) {
            worlds.push((*mi, w));
            owners.push(key);
        }
    }
    (worlds, owners)
}

struct Kind {
    def: ObjectDefinition,
    /// Model index of each part in `models` (part order).
    part_models: Vec<usize>,
    models: ModelInstances,
    ring: Option<BankRing>,
    /// Exactly the list given to this frame's stage call, and the owner key of each entry.
    worlds: Vec<(usize, [f32; 16])>,
    owners: Vec<u64>,
    /// This frame's stage call returned Ok (else nothing of the kind is recorded or pickable).
    staged_ok: bool,
    hidden_doors: hidden_doors::Stage,
    last_error: Option<String>,
    /// clientportal round 1319: the definition's mode clips (`None`: static), the loaded model path of each
    /// part (part order) and the clip state of the placed instances.
    anim: Option<std::sync::Arc<d2r_map::generation::object_anim::ObjectAnim>>,
    part_paths: Vec<String>,
    /// Per-part Neutral/Operating/Opened render-layer masks (part order).
    part_mode_layers: Vec<crate::object_pick::ObjectModeLayers>,
    doors: door_anim::Doors,
    /// ancients-fx 1211: per-part timed masks of the special modes (part order; `None`: the static mode mask).
    part_timed: Vec<Option<crate::object_pick::SpecialTimedLayers>>,
    /// ancients-fx 1211: the part that carries the skeleton (`entity_torso`, else part 0).
    torso_idx: usize,
    /// Per-mode `AnimateMaterialProperty` tracks from `animation/combined.timelines` (e.g. statue dissolves).
    material_tracks: Option<crate::object_pick::ObjectMaterialTracks>,
}

/// Bank windows of each kind's ring for the client host (HOST POLICY sizing: one window per staged instance part; a
/// town has one stash of one part, so this leaves room without growing the ring, which cannot be resized).
pub const RING_WINDOWS: u32 = 8;

/// A server object as the host supplied it.
#[derive(Clone, Debug, PartialEq)]
struct Supplied {
    record: i32,
    definition: String,
    ground_hd: [f32; 2],
}

pub(crate) const BANK_RECORD: i32 = 267;
const BANK_DEFINITION: &str = "data/hd/objects/chests/bank.json";

struct Placed {
    kind: String,
    ground_hd: [f32; 2],
    root: Option<[f32; 16]>,
}

/// loadperf Report 89: skip the redundant per-frame `rebind` (server list, preset binding
/// and spawn scan) when neither the `supplied` objects, the refusal set nor the camp `presets`
/// (compared by value) changed since the last full rebind, and the per-frame ground resolve when
/// every placed object has a root and the floor holds the very same field `Arc`s under the same
/// keys (snapshot held, so no address reuse) with the same unit-ray hosting (`pre_ms`).
/// Off: `D2R_PRE_OBJECT_DIRTY=0`.
pub const PRE_OBJECT_DIRTY_ENV: &str = "D2R_PRE_OBJECT_DIRTY";
pub fn pre_object_dirty_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(PRE_OBJECT_DIRTY_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Server objects as a world-frame actor set (module notes).
pub struct ServerObjects {
    ring_windows: u32,
    bank_visible: bool,
    kinds: BTreeMap<String, Kind>,
    door_catalog: hidden_doors::Catalog,
    withheld: BTreeMap<String, String>,
    placed: BTreeMap<u64, Placed>,
    vp: Option<M4>,
    frame: u64,
    /// Every server object the host supplied (drawn here or bound to the regular path).
    supplied: BTreeMap<u64, Supplied>,
    /// The binding of the last [`Self::rebind`].
    binding: PresetBinding,
    /// Keys whose spawn was refused since their last supply (reported once).
    refused: BTreeMap<u64, String>,
    /// loadperf Report 89: generation of `supplied` / `refused` / `placed` changes made outside
    /// `rebind`, and the generation plus presets of the last full rebind.
    supplied_gen: u64,
    last_rebind: Option<(u64, Option<Vec<PresetObject>>)>,
    /// loadperf Report 89: unit-ray hosting and floor fields of the last ground resolve.
    ground_snap: Option<(bool, Vec<(String, std::sync::Arc<crate::map_viewer::HeightField>)>)>,
    /// The worker source of [`Self::set_worker_source`], the kinds on a worker, and whether objects may wait for them.
    worker_source: Option<crate::ground_actors::WorkerSource>,
    jobs: BTreeMap<String, KindJob>,
    may_wait: bool,
    shared_frame: crate::shared_bank::Frame,
    sb_scratch: Vec<u8>,
}

/// Kinds a worker loads at the same time.
const AHEAD_JOBS: usize = 4;

type KindJob = crate::host_jobs::Job<Result<Kind, String>>;

impl ServerObjects {
    /// `ring_windows`: bank windows of each kind's ring (one per staged instance part, HOST POLICY sizing).
    pub fn new(ring_windows: u32) -> Self {
        Self {
            ring_windows: ring_windows.max(1),
            bank_visible: true,
            kinds: BTreeMap::new(),
            door_catalog: Default::default(),
            withheld: BTreeMap::new(),
            placed: BTreeMap::new(),
            vp: None,
            frame: 0,
            supplied: BTreeMap::new(),
            binding: PresetBinding::default(),
            refused: BTreeMap::new(),
            supplied_gen: 0,
            last_rebind: None,
            ground_snap: None,
            worker_source: None,
            jobs: BTreeMap::new(),
            may_wait: false,
            shared_frame: Default::default(),
            sb_scratch: Vec::new(),
        }
    }

    /// Use the scene's explicit camp model visibility for the supplied Bank.
    pub fn with_bank_visibility(mut self, visible: bool) -> Self {
        self.bank_visible = visible;
        self
    }

    /// The host was told about server object `key` (`Some((objects.txt record, installed definition path, HD ground
    /// x z))`) or that it is gone (`None`). Nothing is spawned here: [`Self::rebind`] decides who draws it.
    pub fn supply(&mut self, key: u64, object: Option<(i32, &str, [f32; 2])>) {
        if self.refused.remove(&key).is_some() {
            // The next rebind retries this key's spawn, as without the dirty skip.
            self.dirty();
        }
        let object = object.filter(|&(record, definition, _)| {
            self.bank_visible || record != BANK_RECORD || definition != BANK_DEFINITION
        });
        match object {
            Some((record, definition, ground_hd)) => {
                let next = Supplied { record, definition: definition.to_owned(), ground_hd };
                if self.supplied.get(&key) != Some(&next) {
                    self.supplied.insert(key, next);
                    self.dirty();
                }
            }
            None => {
                let removed = self.supplied.remove(&key).is_some() | self.placed.remove(&key).is_some();
                if removed {
                    self.dirty();
                }
            }
        }
    }

    /// New kinds load on workers with this source while objects may wait ([`Self::set_may_wait`]); `D2R_OBJECT_AHEAD=0`: off.
    pub fn set_worker_source(&mut self, make: crate::ground_actors::WorkerSource) {
        self.worker_source = std::env::var("D2R_OBJECT_AHEAD").map_or(true, |v| v.trim() != "0").then_some(make);
    }

    /// False under a loading screen: every object is loaded in the frame that asks for it, so none is missing when it lifts.
    pub fn set_may_wait(&mut self, may_wait: bool) {
        self.may_wait = may_wait;
    }

    /// Takes the kinds whose workers ended, or with `wait` that of `definition` too.
    fn finish_kinds(&mut self, wait: Option<&str>) {
        let done: Vec<String> = self.jobs.iter().filter(|(k, j)| j.is_finished() || wait == Some(k.as_str())).map(|(k, _)| k.clone()).collect();
        for definition in done {
            let Some(job) = self.jobs.remove(&definition) else { continue };
            match job.join().unwrap_or_else(|_| Err(format!("{definition}: the object kind worker panicked"))) {
                Ok(kind) => {
                    self.kinds.insert(definition, kind);
                }
                Err(why) => {
                    self.withheld.insert(definition, why);
                }
            }
        }
    }

    /// Whether `definition` is on a worker, started here when it is new; without one it loads in [`Self::spawn`].
    fn waits_for_kind(&mut self, definition: &str) -> bool {
        if !self.may_wait {
            self.finish_kinds(Some(definition));
            return false;
        }
        if self.kinds.contains_key(definition) || self.withheld.contains_key(definition) {
            return false;
        }
        let Some(make) = self.worker_source.clone() else { return false };
        if self.jobs.contains_key(definition) || self.jobs.len() >= AHEAD_JOBS {
            return true;
        }
        let path = definition.to_owned();
        let job = crate::host_jobs::Builder::new().name("object kind".into()).spawn(move || {
            let _span = d2r_assets::hitch::span(format!("object kind load {path}"));
            let mut source = make().ok_or_else(|| format!("{path}: no worker asset source"))?;
            load_kind(&path, &mut *source)
        });
        match job {
            Ok(job) => {
                self.jobs.insert(definition.to_owned(), job);
                true
            }
            Err(e) => {
                eprintln!("object kind {definition}: no worker ({e}); it loads on the frame thread");
                false
            }
        }
    }

    /// Binds the supplied objects against the regular path's preset objects (`None`: the regular path draws none) and
    /// spawns or despawns this set's instances to match (module notes). Returns the spawn refusals new since the last
    /// supply of each key.
    pub fn rebind(&mut self, presets: Option<&[PresetObject]>, source: &mut dyn AssetSource) -> Vec<(u64, String)> {
        if pre_object_dirty_on()
            && self.last_rebind.as_ref().is_some_and(|(g, p)| *g == self.supplied_gen && p.as_deref() == presets)
        {
            return Vec::new();
        }
        // A partial rebind already changes the binding and placements. If
        // presets revert while a kind is pending, the old key is no longer valid.
        self.last_rebind = None;
        self.finish_kinds(None);
        let server: Vec<ServerObject> = self.supplied.iter().map(|(&key, s)| ServerObject { key, record: s.record, hd: s.ground_hd }).collect();
        for object in &server {
            self.door_catalog.prepare(source, object.record);
        }
        self.binding = bind_presets(presets.unwrap_or(&[]), &server);
        let gone: Vec<u64> = self.placed.keys().copied().filter(|k| !self.binding.unbound.contains(k)).collect();
        for key in gone {
            self.placed.remove(&key);
        }
        let mut refusals = Vec::new();
        let mut waiting = false;
        for key in self.binding.unbound.clone() {
            let s = self.supplied[&key].clone();
            let current = self.placed.get(&key).is_some_and(|p| p.kind == s.definition && p.ground_hd == s.ground_hd);
            if current || self.refused.contains_key(&key) {
                continue;
            }
            if self.waits_for_kind(&s.definition) {
                // A definition or position can change while its key stays the same.
                self.placed.remove(&key);
                waiting = true;
                continue;
            }
            if let Err(why) = self.spawn(key, &s.definition, s.ground_hd, source) {
                self.refused.insert(key, why.clone());
                refusals.push((key, why));
            }
        }
        // A waiting object asks again next frame.
        if pre_object_dirty_on() && !waiting {
            self.last_rebind = Some((self.supplied_gen, presets.map(<[PresetObject]>::to_vec)));
        }
        refusals
    }

    /// Screen rectangles of every supplied object drawn in the last frame that overlap the output, by supplier key:
    /// - unbound objects from this set ([`Self::drawn_bounds`]);
    /// - bound objects from the regular path's instances, `regular` = `CampModels` (`models`, `worlds`,
    ///   `owners`) as its last stage took them ([`crate::object_pick::preset_bounds`]), under the view
    ///   of this frame's begin site.
    pub fn bounds_with_regular(&self, regular: Option<(&ModelInstances, &[(usize, [f32; 16])], &[usize])>, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
        self.vp.as_ref().map_or_else(Vec::new, |vp| self.bounds_at(regular, vp, size))
    }

    /// [`Self::bounds_with_regular`] under an explicit view x projection (the host's frame camera). Nothing from
    /// this set unless it staged this frame (`begin` clears the stage lists).
    pub fn bounds_at(&self, regular: Option<(&ModelInstances, &[(usize, [f32; 16])], &[usize])>, vp: &M4, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
        let mut out = self.drawn_bounds_at(vp, size);
        if let Some((models, worlds, owners)) = regular {
            out.extend(preset_bounds(models, worlds, owners, &self.binding.bound, vp, size).into_iter().filter(|(_, r)| on_screen(*r, size)));
        }
        out
    }

    pub fn exact_box_at(
        &self,
        key: u64,
        regular: Option<(&ModelInstances, &[(usize, [f32; 16])], &[usize])>,
        vp: &M4,
        size: [f32; 2],
    ) -> Option<Option<[f32; 4]>> {
        let exact = if let Some(&(_, preset)) = self.binding.bound.iter().find(|(k, _)| *k == key) {
            let (models, worlds, owners) = regular?;
            exact_object(models, worlds, owners, preset, vp, size)
        } else {
            let k = self.kinds.get(&self.placed.get(&key)?.kind).filter(|k| k.staged_ok)?;
            exact_object(&k.models, &k.worlds, &k.owners, key, vp, size)
        };
        exact.map(|r| r.filter(|r| on_screen(*r, size)))
    }

    /// The Bank's drawn root. Ambiguous preset ownership withholds the label anchor.
    pub fn stash_root_at(
        &self,
        regular: Option<(&[PresetObject], &BTreeMap<usize, M4>)>,
        bounds: &[(u64, [f32; 4])],
        vp: &M4,
        extent: [f32; 2],
    ) -> Option<(u64, [f32; 2])> {
        let mut banks = bounds.iter().filter_map(|(key, _)| {
            let supplied = self.supplied.get(key)?;
            (supplied.record == BANK_RECORD && supplied.definition == BANK_DEFINITION)
                .then_some((*key, supplied))
        });
        let (key, supplied) = banks.next()?;
        if banks.next().is_some() {
            return None;
        }
        Some((key, self.drawn_root_at(key, supplied, regular, vp, extent)?))
    }

    pub fn object_roots_at(
        &self,
        regular: Option<(&[PresetObject], &BTreeMap<usize, M4>)>,
        bounds: &[(u64, [f32; 4])],
        vp: &M4,
        extent: [f32; 2],
    ) -> Vec<(u64, [f32; 2])> {
        bounds.iter().filter_map(|(key, _)| {
            let supplied = self.supplied.get(key)?;
            let root = self.drawn_root_at(*key, supplied, regular, vp, extent)?;
            Some((*key, root))
        }).collect()
    }

    fn drawn_root_at(
        &self,
        key: u64,
        supplied: &Supplied,
        regular: Option<(&[PresetObject], &BTreeMap<usize, M4>)>,
        vp: &M4,
        extent: [f32; 2],
    ) -> Option<[f32; 2]> {
        let root = if let Some(&(_, index)) = self.binding.bound.iter().find(|(bound, _)| *bound == key) {
            let (presets, roots) = regular?;
            let object = ServerObject { key, record: supplied.record, hd: supplied.ground_hd };
            let mut matching = presets.iter().filter(|preset| super::same_preset(preset, &object));
            if matching.next()?.index != index || matching.next().is_some() {
                return None;
            }
            roots.get(&index)?
        } else {
            self.placed.get(&key)?.root.as_ref()?
        };
        super::projected_root(root, vp, extent)
    }

    /// The binding of the last [`Self::rebind`]: bound keys take their bounds from the regular path.
    pub fn binding(&self) -> &PresetBinding {
        &self.binding
    }

    /// Places instance `key` of the definition at `definition` (an installed `data/hd/objects/...json` path) at HD
    /// ground `ground_hd` (x, z). The kind loads once and is shared. A withheld kind refuses (the reason), and the
    /// instance is not placed. An existing `key` is replaced.
    pub fn spawn(&mut self, key: u64, definition: &str, ground_hd: [f32; 2], source: &mut dyn AssetSource) -> Result<(), String> {
        self.placed.remove(&key);
        if let Some(why) = self.withheld.get(definition) {
            return Err(why.clone());
        }
        if !self.kinds.contains_key(definition) {
            let _span = d2r_assets::hitch::span(format!("object kind load {definition}"));
            match load_kind(definition, source) {
                Ok(k) => {
                    self.kinds.insert(definition.to_owned(), k);
                }
                Err(why) => {
                    self.withheld.insert(definition.to_owned(), why.clone());
                    return Err(why);
                }
            }
        }
        if !ground_hd.iter().all(|v| v.is_finite()) {
            return Err(format!("{definition}: object position is not finite"));
        }
        self.placed.insert(key, Placed { kind: definition.to_owned(), ground_hd, root: None });
        self.dirty();
        Ok(())
    }

    /// Drops instance `key`: it is not staged, drawn or pickable from the next frame on.
    pub fn despawn(&mut self, key: u64) {
        self.placed.remove(&key);
        self.dirty();
    }

    /// loadperf Report 89: the next `rebind` runs in full.
    fn dirty(&mut self) {
        self.supplied_gen = self.supplied_gen.wrapping_add(1);
        self.last_rebind = None;
    }

    /// Drops every instance and supplied object (act load). The loaded kinds stay shared.
    pub fn reset(&mut self) {
        self.placed.clear();
        self.supplied.clear();
        self.binding = PresetBinding::default();
        self.refused.clear();
        self.dirty();
    }

    /// Current root of every instance from the host ground (`WorldFrameHost::ground`). Call once per frame
    /// before the stage site; no ground means no matrix (not drawn, not pickable).
    pub fn resolve_ground(&mut self, ground: &dyn Fn(f32, f32) -> Option<f32>) {
        self.ground_snap = None;
        self.resolve_ground_inner(ground);
    }

    fn resolve_ground_inner(&mut self, ground: &dyn Fn(f32, f32) -> Option<f32>) {
        for p in self.placed.values_mut() {
            p.root = self.kinds.get(&p.kind).and_then(|k| place(&k.def, p.ground_hd, ground));
        }
    }

    /// loadperf Report 89: [`Self::resolve_ground`] on the floor's unit height, skipped when every placed
    /// instance has a root and neither the floor fields (same keys, same `Arc`s) nor the unit-ray hosting changed
    /// since the last resolve: the roots are then the ones the resolve would compute again.
    pub fn resolve_ground_floor(&mut self, floor: &crate::map_viewer::FloorMap) {
        if !pre_object_dirty_on() {
            self.ground_snap = None;
            return self.resolve_ground_inner(&|x, z| floor.unit_height(x, z));
        }
        let hosted = crate::unit_ray::on();
        let same = self.ground_snap.as_ref().is_some_and(|(h, snap)| {
            *h == hosted && snap.len() == floor.fields.len() && snap.iter().zip(&floor.fields).all(|((ka, a), (kb, b))| ka == kb && std::sync::Arc::ptr_eq(a, b))
        });
        if same && self.placed.values().all(|p| p.root.is_some()) {
            return;
        }
        self.resolve_ground_inner(&|x, z| floor.unit_height(x, z));
        if !same {
            self.ground_snap = Some((hosted, floor.fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect()));
        }
    }

    /// Every placed instance's key, definition path and logical ground point.
    pub fn feet(&self) -> Vec<(u64, String, [f32; 2], bool)> {
        self.placed.iter().map(|(k, p)| (*k, p.kind.clone(), p.ground_hd, p.root.is_some())).collect()
    }

    /// Kinds withheld (definition path, reason).
    pub fn withheld(&self) -> Vec<(String, String)> {
        self.withheld.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Last stage error of each kind that has one (definition path, error).
    pub fn stage_errors(&self) -> Vec<(String, String)> {
        self.kinds.iter().filter_map(|(p, k)| k.last_error.clone().map(|e| (p.clone(), e))).collect()
    }

    /// Screen rectangles `[x, y, w, h]` (output pixels, y down) of the instances drawn this frame that overlap the
    /// output, by supplier key.
    pub fn drawn_bounds(&self, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
        self.vp.as_ref().map_or_else(Vec::new, |vp| self.drawn_bounds_at(vp, size))
    }

    /// [`Self::drawn_bounds`] under an explicit view x projection.
    pub fn drawn_bounds_at(&self, vp: &M4, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
        self.kinds
            .values()
            .filter(|k| k.staged_ok)
            .flat_map(|k| drawn_objects(&k.models, &k.worlds, &k.owners, vp, size))
            .filter(|d| on_screen(d.screen, size))
            .map(|d| (d.key, d.screen))
            .collect()
    }

    /// Clip-space depth `w` of the nearest drawn triangle of `key` under `pixel` this frame, if any.
    pub fn hit(&self, key: u64, size: [f32; 2], pixel: [i32; 2]) -> Option<f32> {
        let vp = self.vp.as_ref()?;
        let k = self.kinds.get(&self.placed.get(&key)?.kind).filter(|k| k.staged_ok)?;
        object_hit(&k.models, &k.worlds, &k.owners, key, vp, size, pixel)
    }
}

/// Keep the installed, enabled parts in definition order, as the regular prop stage does.
/// The returned model paths and the remaining transforms have the same indices.
fn retain_drawable_parts(def: &mut ObjectDefinition, installed: &dyn Fn(&str) -> bool) -> Vec<String> {
    retain_drawable_parts_with_layers(def, installed, &[])
}

/// [`retain_drawable_parts`]; `keep_zero[i]`: part `i` (definition order) authored `visibleLayers` 0 stays (a mode's
/// timeline events show one of its layers, `object_pick::object_part_layers_on`).
fn retain_drawable_parts_with_layers(def: &mut ObjectDefinition, installed: &dyn Fn(&str) -> bool, keep_zero: &[bool]) -> Vec<String> {
    let mut i = 0usize;
    def.parts.retain(|part| {
        let keep = part.visible_layers != Some(0) || keep_zero.get(i).copied().unwrap_or(false);
        i += 1;
        keep
    });
    let mut installed = def.installed_models(installed).into_iter();
    let mut paths = Vec::new();
    let definition = &def.path;
    def.parts.retain(|part| {
        match installed.next().flatten() {
            Some(path) => {
                paths.push(path);
                true
            }
            None => {
                eprintln!("objects: {definition} WITHHELD (part model not installed: {})", part.model);
                false
            }
        }
    });
    paths
}

// The installed Colossal statues use the same state machines and timeline directories
// as the three registered statue clips. Share those plans only for the matching machine.
fn clip_source(def: &ObjectDefinition) -> &str {
    match (def.path.as_str(), def.state_machine.as_deref()) {
        ("data/hd/objects/characters/colossal_statue_1.json", Some("data/hd/objects/characters/curly/curly_state_machine.json")) => "data/hd/objects/characters/curly.json",
        ("data/hd/objects/characters/colossal_statue_2.json", Some("data/hd/objects/characters/larry/larry_state_machine.json")) => "data/hd/objects/characters/larry.json",
        ("data/hd/objects/characters/colossal_statue_3.json", Some("data/hd/objects/characters/moe/moe_state_machine.json")) => "data/hd/objects/characters/moe.json",
        _ => &def.path,
    }
}

fn load_kind(definition: &str, source: &mut dyn AssetSource) -> Result<Kind, String> {
    let bytes = source.read(definition).map_err(|e| format!("{definition}: {e}"))?;
    let mut def = ObjectDefinition::parse(definition, bytes.bytes())?;
    // ancients-fx 1211: a part authored `visibleLayers` 0 that a mode's timeline events show is kept.
    let part_layers = crate::object_pick::object_part_layers_on() && {
        let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
        crate::object_pick::has_special_layer_events(definition, def.state_machine.as_deref(), &mut read)
    };
    let keep_zero: Vec<bool> = def
        .parts
        .iter()
        .map(|part| {
            part_layers && part.visible_layers == Some(0) && {
                let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
                crate::object_pick::part_mode_timeline_layers(definition, def.state_machine.as_deref(), 0, part.attachment, &mut read).union_mask() != 0
            }
        })
        .collect();
    let src = RefCell::new(source);
    let paths = retain_drawable_parts_with_layers(&mut def, &|p| src.borrow_mut().read(p).is_ok(), &keep_zero);
    let source = src.into_inner();
    if paths.is_empty() {
        return Err(format!("{definition}: no installed drawable parts"));
    }
    let mut settings: BTreeMap<&str, (bool, Option<u32>)> = BTreeMap::new();
    // Target `entity_torso` (fallback: part 0) for `SetSingleMeshLayerVisibility`
    // mode masks so multi-part definitions whose auxiliary part precedes `entity_torso` (e.g. Colossal Altar
    // `rec=583` `entity_letters` before `entity_torso`) apply timeline mode layers to the right mesh.
    let original_torso_idx = def.parts.iter().position(|p| p.entity_name.eq_ignore_ascii_case("entity_torso")).unwrap_or(0);
    let mode_layers_torso = {
        let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
        def.parts.get(original_torso_idx).and_then(|p| p.visible_layers).map(|base| {
            crate::object_pick::mode_timeline_layers(definition, def.state_machine.as_deref(), base, &mut read)
        })
    };
    let mut part_mode_layers = Vec::with_capacity(def.parts.len());
    let mut part_timed = Vec::with_capacity(def.parts.len());
    for (idx, (part, path)) in def.parts.iter().zip(&paths).enumerate() {
        let path = path.as_str();
        // A held weapon or shield takes the timeline events marked `applyToAttachments` (the statues drop theirs
        // in mode 4).
        let attachment_layers = (idx != original_torso_idx && part.attachment)
            .then_some(part.visible_layers)
            .flatten()
            .map(|base| {
                let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
                crate::object_pick::part_mode_timeline_layers(definition, def.state_machine.as_deref(), base, true, &mut read)
            });
        // ancients-fx 1211: another part with an authored mask takes the `applyToSelf` events on its own mask (the
        // statues' flesh and gold parts).
        let self_layers = (idx != original_torso_idx && !part.attachment && part_layers).then_some(part.visible_layers).flatten().map(|base| {
            let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
            crate::object_pick::part_mode_timeline_layers(definition, def.state_machine.as_deref(), base, false, &mut read)
        });
        let ml = if idx == original_torso_idx {
            mode_layers_torso.unwrap_or_else(|| crate::object_pick::ObjectModeLayers::constant(part.visible_layers.unwrap_or(u32::MAX)))
        } else if let Some(ml) = attachment_layers.or(self_layers) {
            ml
        } else {
            crate::object_pick::ObjectModeLayers::constant(part.visible_layers.unwrap_or(u32::MAX))
        };
        part_mode_layers.push(ml);
        // ancients-fx 1211: the timed special-mode masks of every part whose mask follows the timelines.
        let timed_attachment = idx != original_torso_idx && part.attachment;
        let follows = idx == original_torso_idx || attachment_layers.is_some() || self_layers.is_some();
        part_timed.push(follows.then_some(part.visible_layers).flatten().and_then(|base| {
            let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
            crate::object_pick::part_special_timed_layers(definition, def.state_machine.as_deref(), base, timed_attachment, &mut read)
        }));
        let load_vis = if idx == original_torso_idx {
            mode_layers_torso.map(|m| m.union_mask()).or(part.visible_layers)
        } else if let Some(ml) = attachment_layers.or(self_layers) {
            Some(ml.union_mask())
        } else {
            part.visible_layers
        };
        if let Some((cloth_prev, vis_prev)) = settings.get_mut(path) {
            if *cloth_prev != part.cloth {
                return Err(format!("{definition}: conflicting draw settings for {path}"));
            }
            *vis_prev = match (*vis_prev, load_vis) {
                (Some(a), Some(b)) => Some(a | b),
                _ => None,
            };
        } else {
            settings.insert(path, (part.cloth, load_vis));
        }
    }
    let unique: Vec<&str> = settings.keys().copied().collect();
    let cloth: Vec<&str> = settings.iter().filter_map(|(&path, &(cloth, _))| cloth.then_some(path)).collect();
    let layers: Vec<(&str, u32)> = settings.iter().filter_map(|(&path, &(_, mask))| mask.map(|mask| (path, mask))).collect();
    // clientportal round 1319: the mode clips, and the skinned meshes posed at the Neutral start as the regular
    // path does (object_pose::neutral_pose), so skinned doors draw here too. D2R_DOOR_ANIM=0: neither (the
    // empty pose of before: skinned parts refused).
    let mut posed = crate::map_actor::Posed::new();
    let mut anim = None;
    if d2r_map::generation::object_anim::enabled() {
        let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes.bytes().strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes.bytes())) {
            // clientportal round 1319l: the pose runs on the installed part models (door_anim::installed_models);
            // a pose error is logged instead of dropped.
            let posed_def = if door_anim::installed_models_on() { door_anim::installed_models(&v, &mut read).0 } else { v.clone() };
            match d2r_map::generation::object_pose::neutral_pose(&posed_def, &mut read) {
                Ok(poses) => {
                    for p in poses {
                        for m in p.meshes {
                            posed.insert((p.model.clone(), m.index), m.rows.bytes);
                        }
                    }
                }
                Err(e) => println!("door {definition}: Neutral pose WITHHELD ({e}); its skinned parts are refused"),
            }
            anim = door_anim::anim(definition, &v, &mut read);
            if door_anim::highlight_on() {
                if let Err(e) = door_anim::load_highlight(&mut read) {
                    println!("door hover highlight WITHHELD ({e})");
                }
            }
        }
    }
    let material_tracks = {
        let mut read = |p: &str| source.read(p).map(|a| a.bytes().to_vec()).map_err(|e| e.to_string());
        crate::object_pick::object_material_tracks(definition, def.state_machine.as_deref(), &mut read)
    };
    let models = match ModelInstances::load_layers(source, &unique, &cloth, &posed, &layers) {
        Ok(m) => m,
        Err(first_err)
            if unique.len() > 1
                && first_err.to_string().contains("drawable meshes")
                && std::env::var("D2R_OBJECT_SKIP_EMPTY_PARTS").map_or(true, |v| v.trim() != "0") =>
        {
            // Arreat Summit Ancient Statues `larry.json` Madawc / `moe.json` Korlic:
            // an auxiliary part whose meshes are all filtered out by `visibleLayers` (or non-Standard) fails
            // `drawable meshes`; drop only those empty parts (logging each) instead of withholding the whole object.
            let mut keep_unique = Vec::new();
            for &p in &unique {
                let c: Vec<&str> = cloth.iter().copied().filter(|&x| x == p).collect();
                let l: Vec<(&str, u32)> = layers.iter().copied().filter(|&(x, _)| x == p).collect();
                match ModelInstances::load_layers(source, &[p], &c, &posed, &l) {
                    Ok(_) => keep_unique.push(p),
                    Err(e) => println!("906 object {definition} part {p} WITHHELD ({e})"),
                }
            }
            if keep_unique.is_empty() {
                return Err(format!("{definition}: {first_err}"));
            }
            let keep_set: std::collections::BTreeSet<String> = keep_unique.iter().map(|s| (*s).to_owned()).collect();
            let keep_cloth: Vec<&str> = cloth.iter().copied().filter(|p| keep_set.contains(*p)).collect();
            let keep_layers: Vec<(&str, u32)> = layers.iter().copied().filter(|(p, _)| keep_set.contains(*p)).collect();
            let loaded = ModelInstances::load_layers(source, &keep_unique, &keep_cloth, &posed, &keep_layers)
                .map_err(|e| format!("{definition}: {e}"))?;
            let mut new_parts = Vec::new();
            let mut new_paths = Vec::new();
            let mut new_mode_layers = Vec::new();
            let mut new_timed = Vec::new();
            let torso_name = def.parts.get(original_torso_idx).map(|p| p.entity_name.clone());
            for (((part, path), ml), timed) in def.parts.into_iter().zip(paths.into_iter()).zip(part_mode_layers.into_iter()).zip(part_timed.into_iter()) {
                if keep_set.contains(path.as_str()) {
                    new_parts.push(part);
                    new_paths.push(path);
                    new_mode_layers.push(ml);
                    new_timed.push(timed);
                }
            }
            def.parts = new_parts;
            let torso_idx = torso_name.and_then(|n| def.parts.iter().position(|p| p.entity_name == n)).unwrap_or(0);
            let part_models = new_paths.iter().map(|p| loaded.index(p).ok_or_else(|| format!("{definition}: model not loaded: {p}"))).collect::<Result<Vec<_>, _>>()?;
            return Ok(Kind {
                def,
                part_models,
                models: loaded,
                ring: None,
                worlds: Vec::new(),
                owners: Vec::new(),
                staged_ok: false,
                hidden_doors: Default::default(),
                last_error: None,
                anim,
                part_paths: new_paths,
                part_mode_layers: new_mode_layers,
                doors: door_anim::Doors::default(),
                part_timed: new_timed,
                torso_idx,
                material_tracks,
            });
        }
        Err(e) => return Err(format!("{definition}: {e}")),
    };
    let part_models = paths.iter().map(|p| models.index(p).ok_or_else(|| format!("{definition}: model not loaded: {p}"))).collect::<Result<Vec<_>, _>>()?;
    Ok(Kind {
        def,
        part_models,
        models,
        ring: None,
        worlds: Vec::new(),
        owners: Vec::new(),
        staged_ok: false,
        hidden_doors: Default::default(),
        last_error: None,
        anim,
        part_paths: paths,
        part_mode_layers,
        doors: door_anim::Doors::default(),
        part_timed,
        torso_idx: original_torso_idx,
        material_tracks,
    })
}

impl WorldActors for ServerObjects {
    fn name(&self) -> &'static str {
        "objects"
    }

    fn begin(&mut self, view: &M4, projection: &M4) {
        self.vp = Some(mul(view, projection));
        for k in self.kinds.values_mut() {
            k.staged_ok = false;
            k.hidden_doors.clear();
            k.worlds.clear();
            k.owners.clear();
        }
    }

    fn stage(&mut self, s: &StageInputs<'_>) {
        self.frame += 1;
        if self.placed.is_empty() {
            return;
        }
        let frame = self.frame;
        let ring_windows = self.ring_windows;
        let mut by_kind: BTreeMap<&str, Vec<(u64, &M4)>> = BTreeMap::new();
        for (key, p) in &self.placed {
            if let Some(r) = p.root.as_ref() {
                by_kind.entry(p.kind.as_str()).or_default().push((*key, r));
            }
        }
        for (path, roots) in by_kind {
            let Some(k) = self.kinds.get_mut(path) else { continue };
            let (worlds, owners) = instance_worlds(&k.def, &k.part_models, roots.into_iter());
            k.worlds = worlds;
            k.owners = owners;
            if k.worlds.is_empty() {
                continue;
            }
            if k.ring.is_none() {
                match BankRing::new(s.device, RING_FRAMES, ring_windows) {
                    Ok(r) => k.ring = Some(r),
                    Err(e) => {
                        k.last_error = Some(format!("bank ring: {e}"));
                        continue;
                    }
                }
            }
            // clientportal round 1319: the door clips by owner key (instance_worlds lists each instance's parts
            // in part order), and the hover highlight flags (default OFF).
            let mut entry_highlights = Vec::new();
            // ancients-fx 1211: the skeleton part's world of each instance before the clip moves it (object clip effects).
            let objclip = k.anim.as_ref().and_then(|_| crate::map_monfx_bones::object_kind(clip_source(&k.def)));
            let torso_worlds: Vec<(u64, [f32; 16])> = match &objclip {
                Some(_) => {
                    let n = k.part_models.len().max(1);
                    k.owners.iter().zip(&k.worlds).enumerate().filter(|(j, _)| j % n == k.torso_idx.min(n - 1)).map(|(_, (&key, w))| (key, w.1)).collect()
                }
                None => Vec::new(),
            };
            if let Some(anim) = k.anim.clone() {
                let n = k.part_models.len().max(1);
                let entries: Vec<Option<door_anim::Entry<'_>>> = k
                    .owners
                    .iter()
                    .enumerate()
                    .map(|(j, &key)| k.part_paths.get(j % n).map(|model| door_anim::Entry { instance: key, key: Some(key), anim: &anim, model }))
                    .collect();
                let now = door_anim::now();
                let (flags, lines) = k.doors.apply(s.queue, &mut k.models, &mut k.worlds, &entries, now);
                entry_highlights = flags;
                for l in lines {
                    println!("{l}");
                }
                if let Some(kind) = &objclip {
                    post_object_clips(&k.doors, &anim, kind, &torso_worlds, now);
                }
            } else {
                entry_highlights = door_anim::highlight_flags(k.owners.iter().map(|&key| Some(key)));
            }
            let Some(ring) = k.ring.as_mut() else { continue };
            let n = k.part_models.len().max(1);
            let hide_open = k.def.hide_all_mesh_when_opened && crate::object_pick::hide_opened_door_on();
            let needs_masks = hide_open || k.part_mode_layers.iter().any(|l| l.is_mode_varying()) || k.part_timed.iter().any(Option::is_some);
            let now = door_anim::now();
            let masks: Vec<u32> = if needs_masks {
                k.owners
                    .iter()
                    .enumerate()
                    .map(|(j, &key)| {
                        let live_mode = door_anim::door_mode(key).unwrap_or(0);
                        if crate::object_pick::hides_all_mesh_in_mode(hide_open, k.anim.is_some(), live_mode) {
                            // The published opening uses the placement before the clip modified its matrix.
                            if let ([layers], [model], Some(anim)) = (k.part_mode_layers.as_slice(), k.part_paths.as_slice(), &k.anim)
                                && layers.neutral != 0
                                && let Some(root) = self.placed.get(&key).and_then(|p| p.root.as_ref())
                                && let Ok(parts) = part_worlds(&k.def, root)
                                && let [part] = parts.as_slice()
                            {
                                k.hidden_doors.hide(j, key, None, live_mode, *part, &k.models, anim, model, layers.neutral);
                            }
                            0
                        } else {
                            // ancients-fx 1211: a special mode's layer events at their time on the instance's mode clock.
                            let timed = k.part_timed.get(j % n).and_then(Option::as_ref).and_then(|t| {
                                let (mode, since, _) = k.doors.clock(key, now)?;
                                (mode == u64::from(live_mode)).then(|| t.mask_at(live_mode, since)).flatten()
                            });
                            timed.unwrap_or_else(|| k.part_mode_layers.get(j % n).map_or(u32::MAX, |l| l.mask_for_mode(live_mode)))
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            mask_log(&k.def.path, &masks);
            let material_overrides: Vec<Vec<crate::object_pick::highlight::MaterialOverride>> = match &k.material_tracks {
                Some(tracks) => k
                    .owners
                    .iter()
                    .map(|&key| {
                        let live_mode = door_anim::door_mode(key).unwrap_or(0);
                        let elapsed = k
                            .doors
                            .clock(key, now)
                            .filter(|&(mode, _, _)| mode == u64::from(live_mode))
                            .map_or(0.0, |(_, since, _)| since);
                        tracks.sample(live_mode, elapsed)
                    })
                    .collect(),
                None => Vec::new(),
            };
            ring.begin_frame(frame);
            self.shared_frame.clear_keep_cap();
            let shared_frame = &mut self.shared_frame;
            let sb_scratch = &mut self.sb_scratch;
            let staged = crate::object_pick::highlight::with_material_overrides(material_overrides, || {
                door_anim::with_layer_masks(masks, || {
                    door_anim::with_highlight(entry_highlights, || {
                        k.models.stage_terrain_with_shared(s.device, s.queue, s.pipeline, ring, s.bank, s.windows, s.terrain, &k.worlds, 1, shared_frame, sb_scratch, true, None)
                    })
                })
            });
            ring.flush(s.queue);
            match staged {
                Ok(()) => {
                    k.hidden_doors.confirm(&k.models.entry_states, &k.owners, |key, _| Some(key));
                    k.staged_ok = true;
                }
                Err(e) => k.last_error = Some(e.to_string()),
            }
        }
    }

    fn record_props(&self, pass: &mut wgpu::RenderPass<'_>) {
        for k in self.kinds.values().filter(|k| k.staged_ok) {
            k.models.record(pass);
        }
    }

    fn encode_weighted(&mut self, _encoder: &mut wgpu::CommandEncoder, _t: &WeightedTargets<'_>) -> Result<usize, String> {
        Ok(0)
    }
}

/// ancients-fx 1211: posts each instance of an object clip kind to the clip-effect store
/// (`map_monfx_bones::post_object`): the timeline of its live mode (the state machine's clip name, which is
/// the timeline key), the event clock (`object_clip_t`: seconds since the mode started, the clip's loop count), the
/// drawn mode pose's bone model worlds and the skeleton part's world.
fn post_object_clips(doors: &door_anim::Doors, anim: &d2r_map::generation::object_anim::ObjectAnim, kind: &str, torso_worlds: &[(u64, [f32; 16])], now: f64) {
    let mut done = std::collections::BTreeSet::new();
    for (key, world) in torso_worlds {
        if !done.insert(*key) {
            continue;
        }
        let Some((mode, since, Some(pose))) = doors.clock(*key, now) else { continue };
        let Some(clip) = anim.clips.get(&mode) else { continue };
        let dur = clip.anim.duration;
        let t = crate::map_monfx_bones::object_clip_t(since, dur, clip.loop_count);
        crate::map_monfx_bones::post_object(*key, kind, &clip.clip, t, dur, clip.loop_count == 0, &pose.world, &|b| anim.bone_index(b), world, now);
    }
}

/// One line per definition and distinct mask list
/// that hides a part (mask 0), the entries the old staged-prefix pick rule mis-counted.
fn mask_log(definition: &str, masks: &[u32]) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static SEEN: std::sync::Mutex<Vec<(String, Vec<u32>)>> = std::sync::Mutex::new(Vec::new());
    if !*ON.get_or_init(|| std::env::var("D2R_OBJECT_MASK_LOG").is_ok_and(|v| v.trim() == "1")) || !masks.contains(&0) {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 256 && !seen.iter().any(|(d, m)| d == definition && m == masks) {
        seen.push((definition.to_owned(), masks.to_vec()));
        println!("objmask {definition}: {} of {} entries hidden (mask 0) {masks:x?}", masks.iter().filter(|&&m| m == 0).count(), masks.len());
    }
}

impl ServerObjects {
    /// Whether any staged server object carries a hover highlight pass scalar.
    pub fn has_highlight(&self) -> bool {
        self.kinds.values().any(|k| k.staged_ok && k.models.has_highlight())
    }

    /// Additive depth-EQUAL brighten pass for hovered server objects.
    pub fn record_highlight(&self, pass: &mut wgpu::RenderPass<'_>) {
        for k in self.kinds.values().filter(|k| k.staged_ok) {
            k.models.record_highlight(pass);
        }
    }

    /// Admit authored `PointLightDefinitionComponent`s of live unbound server objects
    /// (e.g. Horadric Malus `malus.json` power 5000 radius 10) into the map light grid; automatically extinguished
    /// when the object's live mode hides its mesh (e.g. Malus picked up -> mode 2) or when despawned.
    /// Off: `D2R_SERVER_OBJ_LIGHTS=0`.
    pub fn collect_object_lights(&self, sources: &mut crate::map_lights::MapLightSources) -> usize {
        use crate::map_lights::{LightOwner, PointLightDefinition, WorldPointLight, point_light_record};
        sources.points.retain(|l| !l.label.starts_with("serverobj "));
        if !crate::object_pick::server_object_lights_on() {
            return 0;
        }
        let mut admitted = 0;
        for (&key, p) in &self.placed {
            let Some(root) = p.root else { continue };
            let Some(kind) = self.kinds.get(&p.kind) else { continue };
            if kind.def.point_lights.is_empty() {
                continue;
            }
            let live_mode = door_anim::door_mode(key).unwrap_or(0);
            if crate::object_pick::hides_all_mesh_in_mode(kind.def.hide_all_mesh_when_opened, kind.anim.is_some(), live_mode) {
                continue;
            }
            let torso_idx = kind.def.parts.iter().position(|pt| pt.entity_name.eq_ignore_ascii_case("entity_torso")).unwrap_or(0);
            if kind.part_mode_layers.get(torso_idx).is_some_and(|ml| ml.mask_for_mode(live_mode) == 0) {
                continue;
            }
            for light in &kind.def.point_lights {
                let lp = light.position;
                let pos = [
                    lp[0] * root[0] + lp[1] * root[4] + lp[2] * root[8] + root[12],
                    lp[0] * root[1] + lp[1] * root[5] + lp[2] * root[9] + root[13],
                    lp[0] * root[2] + lp[1] * root[6] + lp[2] * root[10] + root[14],
                ];
                let def = PointLightDefinition {
                    color: light.color,
                    power: light.power,
                    radius: light.radius,
                    attenuation: light.attenuation,
                    diffuse_contribution: light.diffuse_contribution,
                    specular_contribution: light.specular_contribution,
                };
                if let Ok(record) = point_light_record(pos, &def) {
                    let label = format!("serverobj {key:#x} {}", light.entity);
                    sources.admit_point(WorldPointLight { owner: LightOwner::Object, label, record }, crate::map_lights::T8_BYTES);
                    admitted += 1;
                }
            }
        }
        admitted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_summit_statues_use_their_installed_clip_source() {
        let game = d2r_assets::gamefiles::require();
        for (i, stem) in [(1, "curly"), (2, "larry"), (3, "moe")] {
            let path = format!("data/hd/objects/characters/colossal_statue_{i}.json");
            let mut def = ObjectDefinition::parse(&path, &game.read(&path).unwrap()).unwrap();
            let source = format!("data/hd/objects/characters/{stem}.json");
            let original = ObjectDefinition::parse(&source, &game.read(&source).unwrap()).unwrap();
            assert_eq!(def.state_machine, original.state_machine);
            assert_eq!(clip_source(&def), source);
            assert_eq!(clip_source(&original), source);
            def.state_machine = None;
            assert_eq!(clip_source(&def), path);
        }
    }

    #[test]
    fn waypoint_torso_retains_its_transform_when_other_parts_are_unavailable() {
        let mut def = ObjectDefinition::parse("waypoint.json", br#"{
            "entities": [
                {"components": [{"type":"ModelDefinitionComponent", "filename":"special1.model"}]},
                {"components": [{"type":"ModelDefinitionComponent", "filename":"hidden.model", "visibleLayers":0}]},
                {"components": [
                    {"type":"TransformDefinitionComponent", "position":{"x":3,"y":2,"z":1}},
                    {"type":"ModelDefinitionComponent", "filename":"torso.model", "visibleLayers":1}
                ]}
            ]
        }"#).unwrap();
        let paths = retain_drawable_parts(&mut def, &|path| matches!(path, "hidden.model" | "torso_lod0.model"));
        assert_eq!(paths, ["torso_lod0.model"]);
        assert_eq!(def.parts.len(), 1);
        assert_eq!(def.parts[0].visible_layers, Some(1));
        // One subtile east of the towns1 waypoint in the joined seed-3101 Camp plan.
        let local = act_to_plan_hd([11_280., 10_988.], [1064, 1080]);
        let world = place(&def, local, &|x, z| ((x, z) == (640., 188.)).then_some(4.)).unwrap();
        let (staged, owners) = instance_worlds(&def, &[7], [(15, &world)]);
        assert_eq!((staged.len(), owners), (1, vec![15]));
        assert_eq!(staged[0].0, 7);
        assert_eq!(&staged[0].1[12..15], &[643., 6., 189.]);
    }

    const BANK_FIELDS: &[u8] = br#"{"entities":[{"components":[{"type":"UnitRootComponent","state_machine_filename":"","doNotInheritRotation":false,"rotationOverride":{"x":0.0,"y":0.3826834,"z":0.0,"w":0.9238795},"doNotUseHDHeight":false}]},{"components":[{"type":"ModelDefinitionComponent","filename":"data/hd/objects/chests/bank/model/torso.model"}]}]}"#;

    #[test]
    fn keys_fit_below_the_external_bit() {
        assert_eq!(object_key(0, 7), Some(7));
        assert_eq!(object_key(3, 0x1234), Some((3 << 32) | 0x1234));
        assert_eq!(object_key(1 << 30, 1), None);
        assert!(object_key((1 << 30) - 1, u32::MAX).unwrap() < 1 << 62);
    }

    #[test]
    fn only_rectangles_overlapping_the_output_count() {
        let size = [1920., 1080.];
        assert!(on_screen([100., 100., 50., 80.], size));
        assert!(on_screen([-40., -40., 50., 50.], size), "partly visible");
        assert!(!on_screen([-60., 10., 50., 50.], size), "left of the output");
        assert!(!on_screen([1920., 10., 50., 50.], size), "right edge is exclusive");
        assert!(!on_screen([10., 1100., 50., 50.], size), "below the output");
    }

    #[test]
    fn no_ground_no_matrix_and_stage_lists_follow_live_keys() {
        let def = ObjectDefinition::parse("data/hd/objects/chests/bank.json", BANK_FIELDS).unwrap();
        assert_eq!(place(&def, [10., 20.], &|_, _| None), None, "no resident ground: unplaced");
        assert_eq!(place(&def, [10., 20.], &|_, _| Some(f32::NAN)), None, "non-finite ground: unplaced");
        let a = place(&def, [10., 20.], &|_, _| Some(2.)).unwrap();
        assert_eq!([a[12], a[13], a[14]], [10., 2., 20.]);
        let b = place(&def, [30., 40.], &|x, _| Some(x / 10.)).unwrap();
        let (worlds, owners) = instance_worlds(&def, &[0], [(5u64, &a), (9u64, &b)]);
        assert_eq!(owners, [5, 9]);
        assert_eq!(worlds, [(0, a), (0, b)]);
        assert_eq!(instance_worlds(&def, &[0, 1], [(5u64, &a)]).0.len(), 0, "part count mismatch: left out");
    }

    /// A source without the definition: every spawn is refused, so the test sees exactly which keys this set tries
    /// to draw (no model, GPU or installed file).
    struct Empty(usize);
    impl AssetSource for Empty {
        fn read(&mut self, path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
            self.0 += 1;
            Err(d2r_assets::Error(format!("{path}: not in the fixture")))
        }
    }

    #[test]
    fn the_regular_preset_draws_bound_objects_and_the_set_draws_the_rest() {
        const BANK: &str = "data/hd/objects/chests/bank.json";
        let presets = [PresetObject { index: 4, record: 267, hd: [200, 100] }];
        let (stash, other) = ((1u64 << 32) | 9, (1u64 << 32) | 10);
        let mut set = ServerObjects::new(4);
        let mut src = Empty(0);
        set.supply(stash, Some((267, BANK, [200., 100.])));
        set.supply(other, Some((267, BANK, [300., 100.])));
        let refused = set.rebind(Some(&presets), &mut src);
        assert_eq!(set.binding().bound, [(stash, 4)], "on the preset: the regular path draws it");
        assert_eq!(refused.iter().map(|r| r.0).collect::<Vec<_>>(), [other], "only the unbound object is spawned here");
        assert_eq!(set.rebind(Some(&presets), &mut src), Vec::<(u64, String)>::new(), "a refusal is reported once per supply");
        assert_eq!(src.0, 1, "the withheld kind is not read again");
        // The regular models are gone: the bound stash falls back to this set, so it stays visible.
        let refused = set.rebind(None, &mut src);
        assert_eq!(refused.iter().map(|r| r.0).collect::<Vec<_>>(), [stash]);
        assert!(set.binding().bound.is_empty());
        // Gone from the server, then an act load.
        set.supply(other, None);
        set.rebind(Some(&presets), &mut src);
        assert_eq!((set.binding().bound.clone(), set.binding().unbound.clone()), (vec![(stash, 4)], vec![]));
        set.reset();
        set.rebind(Some(&presets), &mut src);
        assert_eq!(set.binding(), &PresetBinding::default());
    }

    #[test]
    fn act_coordinates_bind_camp_presets_and_leave_an_off_preset_waypoint_unbound() {
        const BANK: &str = "data/hd/objects/chests/bank.json";
        const WAYPOINT: &str = "data/hd/objects/waypoint_portals/waypoint_outside_act_1.json";
        // Installed towns1 DS1 (objects 102 and 52), in the standalone Camp and the retained
        // seed-3101 Camp + Blood Moor plan. The joined Camp is 40 tiles east of that plan's origin.
        let cases = [
            ([1104, 1080], [252, 248], [238, 188], [240., 188.]),
            ([1064, 1080], [652, 248], [638, 188], [640., 188.]),
        ];
        let (bank, waypoint, off_preset) = (11, 12, 13);
        for (origin, bank_hd, waypoint_hd, off_preset_hd) in cases {
            let presets = [
                PresetObject { index: 37, record: 267, hd: bank_hd },
                PresetObject { index: 36, record: 119, hd: waypoint_hd },
            ];
            let mut set = ServerObjects::new(4);
            for (key, record, path, act_hd) in [
                (bank, 267, BANK, [11_292., 11_048.]),
                (waypoint, 119, WAYPOINT, [11_278., 10_988.]),
                (off_preset, 119, WAYPOINT, [11_280., 10_988.]),
            ] {
                let local = act_to_plan_hd(act_hd, origin);
                supply_host(Some(&mut set), key, Some((record, path, local)));
            }
            let mut source = Empty(0);
            let refused = set.rebind(Some(&presets), &mut source);
            assert_eq!(set.binding().bound, [(bank, 37), (waypoint, 36)]);
            assert_eq!(set.binding().unbound, [off_preset]);
            assert!(set.binding().ambiguous.is_empty());
            // The fixture has no assets. Only the unbound waypoint reaches the independent loader.
            assert_eq!(set.supplied[&off_preset].ground_hd, off_preset_hd);
            assert_eq!(refused.len(), 1);
            assert_eq!(refused[0].0, off_preset);
            assert_eq!(source.0, 1);
        }
    }

    #[test]
    fn camp_bank_filter_applies_to_each_server_generation_and_keeps_other_objects() {
        const WAYPOINT: &str = "data/hd/objects/waypoint_portals/waypoint_outside_act_1.json";
        let bank = Some((BANK_RECORD, BANK_DEFINITION, [252., 248.]));
        let preset = [PresetObject { index: 37, record: BANK_RECORD, hd: [252, 248] }];
        let (old, renewed, waypoint) = (object_key(1, 7).unwrap(), object_key(2, 7).unwrap(), object_key(3, 8).unwrap());
        let mut src = Empty(0);
        let mut visible = ServerObjects::new(4);
        supply_host(Some(&mut visible), old, bank);
        assert!(visible.rebind(Some(&preset), &mut src).is_empty());
        assert_eq!(visible.binding().bound, [(old, 37)]);
        supply_host(Some(&mut visible), old, None);
        supply_host(Some(&mut visible), renewed, bank);
        visible.rebind(Some(&preset), &mut src);
        assert_eq!(visible.binding().bound, [(renewed, 37)]);
        assert_eq!(src.0, 0, "the preset owns the one draw");
        let unbound = visible.rebind(None, &mut src);
        assert_eq!(unbound.iter().map(|r| r.0).collect::<Vec<_>>(), [renewed]);
        assert_eq!(visible.binding().unbound, [renewed], "enabled but unavailable preset allows fallback");

        let mut hidden = ServerObjects::new(4).with_bank_visibility(false);
        let mut src = Empty(0);
        supply_host(Some(&mut hidden), old, bank);
        assert!(hidden.rebind(None, &mut src).is_empty());
        supply_host(Some(&mut hidden), old, None);
        supply_host(Some(&mut hidden), renewed, bank);
        assert!(hidden.rebind(None, &mut src).is_empty());
        assert_eq!(hidden.binding(), &PresetBinding::default());
        assert_eq!(src.0, 0, "hidden Bank never enters the model source");
        supply_host(Some(&mut hidden), waypoint, Some((119, WAYPOINT, [238., 188.])));
        let unbound = hidden.rebind(None, &mut src);
        assert_eq!(unbound.iter().map(|r| r.0).collect::<Vec<_>>(), [waypoint]);
        assert_eq!(hidden.binding().unbound, [waypoint]);
        let vp = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(bounds_host(Some(&hidden), None, &vp, [1920., 1080.]).is_empty());
    }


    #[test]
    fn installed_server_light_moves_and_retires_on_host_updates() {
        use crate::map_lights::{LightOwner, MapLightSources, PointLightDefinition, diagnostic_ring, point_light_record};
        use crate::map_viewer::transform;

        const MALUS: &str = "data/hd/objects/armor_weapons/malus.json";
        assert!(crate::object_pick::server_object_lights_on());
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        // Derive expectations from the installed definition and supplied coordinates,
        // independently of the host's cached kind, placed root and light list.
        let def = ObjectDefinition::parse(MALUS, &game.read(MALUS).unwrap()).unwrap();
        assert_eq!(def.point_lights.len(), 1);
        let light = &def.point_lights[0];
        let photometry = PointLightDefinition {
            color: light.color,
            power: light.power,
            radius: light.radius,
            attenuation: light.attenuation,
            diffuse_contribution: light.diffuse_contribution,
            specular_contribution: light.specular_contribution,
        };
        let key = object_key(7, 108).unwrap();
        let peer = object_key(7, 109).unwrap();
        let mut set = ServerObjects::new(4);
        let mut lights = MapLightSources::default();
        let other = diagnostic_ring("0,0,0,1,0").unwrap().pop().unwrap();
        lights.points.push(other.clone());

        let mut update = |changed: u64, ground: Option<[f32; 2]>, expected: &[(u64, [f32; 2])]| {
            supply_host(Some(&mut set), changed, ground.map(|hd| (108, MALUS, hd)));
            let refused = set.rebind(None, &mut src);
            assert!(refused.is_empty(), "{refused:?}");
            set.resolve_ground(&|_, _| Some(0.0));
            assert_eq!(set.collect_object_lights(&mut lights), expected.len());
            assert_eq!(lights.points.len(), 1 + expected.len());
            assert!(lights.points.iter().any(|p| p.label == other.label && p.record == other.record && p.owner == other.owner));

            let mut primary = None;
            for &(id, hd) in expected {
                let label = format!("serverobj {id:#x} {}", light.entity);
                let actual = lights.points.iter().find(|p| p.label == label).unwrap_or_else(|| panic!("missing {label}"));
                assert_eq!(actual.owner, LightOwner::Object);
                let root = root_world(&def, hd, 0.0).unwrap();
                let [lx, ly, lz] = light.position;
                let [x, y, z, _] = transform([lx, ly, lz, 1.0], &root);
                assert_eq!(actual.record, point_light_record([x, y, z], &photometry).unwrap(), "{label} at {hd:?}");
                if id == key {
                    primary = Some(actual.record);
                }
            }
            primary
        };

        let a = [200., 400.];
        let b = [232., 384.];
        let first = update(key, Some(a), &[(key, a)]).unwrap();
        let moved = update(key, Some(b), &[(key, b)]).unwrap();
        for (i, delta) in [(0usize, 32.0), (4, 0.0), (8, -16.0)] {
            let before = f32::from_le_bytes(first[i..i + 4].try_into().unwrap());
            let after = f32::from_le_bytes(moved[i..i + 4].try_into().unwrap());
            assert!((after - before - delta).abs() < 1e-4, "byte {i}: {before} -> {after}");
        }
        assert_eq!(first[12..], moved[12..]);
        assert!(update(key, None, &[]).is_none());

        // Two instances share one definition. Moving one must preserve the other,
        // and removing the peer must leave the moved light without resupplying it.
        let c = [260., 420.];
        assert!(update(peer, Some(c), &[(peer, c)]).is_none());
        assert_eq!(update(key, Some(a), &[(peer, c), (key, a)]), Some(first));
        assert_eq!(update(key, Some(b), &[(peer, c), (key, b)]), Some(moved));
        assert_eq!(update(peer, None, &[(key, b)]), Some(moved));
        assert!(update(key, None, &[]).is_none());
    }

    #[test]
    fn host_bodies_follow_the_client_commands() {
        const BANK: &str = "data/hd/objects/chests/bank.json";
        let size = [1920., 1080.];
        // No set (a host without server objects): commands are ignored, no boxes.
        supply_host(None, 9, Some((267, BANK, [200., 400.])));
        // The client's reassignment sequence: removal of the old key, supply of the new key at the same ground.
        let (k1, k2) = ((1u64 << 32) | 9, (2u64 << 32) | 9);
        let presets = [PresetObject { index: 4, record: 267, hd: [200, 400] }];
        let mut set = ServerObjects::new(4);
        let mut src = Empty(0);
        supply_host(Some(&mut set), k1, Some((267, BANK, [200., 400.])));
        set.rebind(Some(&presets), &mut src);
        assert_eq!(set.binding().bound, [(k1, 4)]);
        supply_host(Some(&mut set), k1, None);
        supply_host(Some(&mut set), k2, Some((267, BANK, [200., 400.])));
        set.rebind(Some(&presets), &mut src);
        assert_eq!(set.binding().bound, [(k2, 4)], "the new key binds the same preset; the old key is gone");
        assert_eq!(src.0, 0, "nothing spawned here: the regular path draws it");
        // Nothing staged by this set and no regular models: no boxes, whatever the camera.
        const ID4: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(bounds_host(Some(&set), None, &ID4, size).is_empty());
        assert!(bounds_host(None, None, &ID4, size).is_empty());
    }

    #[test]
    fn ground_snapshot_follows_floor_arcs() {
        use crate::map_viewer::{FloorMap, HeightField};
        let tri = || std::sync::Arc::new(HeightField::from_triangles(vec![[[0., 0., 0.], [40., 0., 0.], [0., 0., 40.]]]).unwrap());
        let mut floor = FloorMap::default();
        floor.fields.insert("a".into(), tri());
        let mut set = ServerObjects::new(4);
        set.resolve_ground_floor(&floor);
        let first = set.ground_snap.as_ref().map(|(_, s)| std::sync::Arc::as_ptr(&s[0].1)).unwrap();
        set.resolve_ground_floor(&floor);
        assert_eq!(set.ground_snap.as_ref().map(|(_, s)| std::sync::Arc::as_ptr(&s[0].1)), Some(first));
        // Same key, new field: the snapshot (and the resolve) follow the floor.
        floor.fields.insert("a".into(), tri());
        set.resolve_ground_floor(&floor);
        assert!(std::sync::Arc::ptr_eq(&set.ground_snap.as_ref().unwrap().1[0].1, &floor.fields["a"]));
    }

    #[test]
    fn resolve_ground_invalidates_ground_snapshot_cache() {
        use crate::map_viewer::{FloorMap, HeightField};
        let mut floor = FloorMap::default();
        floor.fields.insert(
            "a".into(),
            std::sync::Arc::new(HeightField::from_triangles(vec![[[0., 0., 0.], [40., 0., 0.], [0., 0., 40.]]]).unwrap()),
        );
        let def = ObjectDefinition::parse(BANK_DEFINITION, BANK_FIELDS).unwrap();
        let mut src = Empty(0);
        let models = ModelInstances::load_layers(&mut src, &[], &[], &Default::default(), &[]).unwrap();
        let mut set = ServerObjects::new(4);
        set.kinds.insert(
            BANK_DEFINITION.to_owned(),
            Kind {
                def,
                part_models: Vec::new(),
                models,
                ring: None,
                worlds: Vec::new(),
                owners: Vec::new(),
                staged_ok: false,
                hidden_doors: hidden_doors::Stage::default(),
                last_error: None,
                anim: None,
                part_paths: Vec::new(),
                part_mode_layers: Vec::new(),
                doors: door_anim::Doors::default(),
                part_timed: Vec::new(),
                torso_idx: 0,
                material_tracks: None,
            },
        );
        let off_floor_key = object_key(1, 55).unwrap();
        set.placed.insert(
            off_floor_key,
            Placed { kind: BANK_DEFINITION.to_owned(), ground_hd: [200.0, 200.0], root: None },
        );

        set.resolve_ground_floor(&floor);
        assert!(set.ground_snap.is_some());
        assert!(set.placed[&off_floor_key].root.is_none());

        set.resolve_ground(&|_, _| Some(0.0));
        assert!(set.ground_snap.is_none());
        assert!(set.placed[&off_floor_key].root.is_some());

        set.resolve_ground_floor(&floor);
        assert!(set.ground_snap.is_some());
        assert!(set.placed[&off_floor_key].root.is_none());
    }

    #[test]
    fn pre_object_dirty_rebind_cache() {
        assert_eq!(PRE_OBJECT_DIRTY_ENV, "D2R_PRE_OBJECT_DIRTY");
        assert!(pre_object_dirty_on());
        const BANK: &str = "data/hd/objects/chests/bank.json";
        let presets = [PresetObject { index: 4, record: 267, hd: [200, 400] }];
        let k1 = (1u64 << 32) | 9;
        let mut set = ServerObjects::new(4);
        let mut src = Empty(0);
        set.supply(k1, Some((267, BANK, [200., 400.])));
        assert!(set.rebind(Some(&presets), &mut src).is_empty());
        assert_eq!(set.binding().bound, [(k1, 4)]);
        // Second call with unchanged supplied + presets hits the dirty cache and preserves binding.
        assert!(set.rebind(Some(&presets), &mut src).is_empty());
        assert_eq!(set.binding().bound, [(k1, 4)]);
        // Supplying a different object invalidates the cache immediately.
        set.supply(k1, None);
        assert!(set.rebind(Some(&presets), &mut src).is_empty());
        assert!(set.binding().bound.is_empty());
    }
    #[test]
    fn returning_to_a_preset_while_a_kind_is_pending_restores_its_binding() {
        let (gate, open) = std::sync::mpsc::channel::<()>();
        let open = std::sync::Mutex::new(open);
        let mut set = ServerObjects::new(4);
        set.worker_source = Some(std::sync::Arc::new(move || {
            let _ = open.lock().unwrap().recv();
            Some(Box::new(Empty(0)))
        }));
        let presets = [PresetObject { index: 4, record: 267, hd: [200, 400] }];
        set.set_may_wait(true);
        set.supply(9, Some((267, "data/hd/objects/chests/bank.json", [200., 400.])));
        let mut src = Empty(0);
        assert!(set.rebind(Some(&presets), &mut src).is_empty());
        assert_eq!(set.binding().bound, [(9, 4)]);
        assert!(set.rebind(None, &mut src).is_empty());
        assert_eq!(set.jobs.len(), 1);
        assert!(set.binding().bound.is_empty());
        assert!(set.rebind(Some(&presets), &mut src).is_empty());
        assert_eq!(set.binding().bound, [(9, 4)]);
        drop(gate);
        set.finish_kinds(Some("data/hd/objects/chests/bank.json"));
    }

    /// Under a loading screen an object's kind is settled in the frame that asks; in play it waits for the worker.
    #[test]
    fn a_new_kind_waits_for_its_worker_only_in_play() {
        const KIND: &str = "data/hd/objects/none.json";
        let (gate, open) = std::sync::mpsc::channel::<()>();
        let open = std::sync::Mutex::new(open);
        let mut set = ServerObjects::new(4);
        set.set_worker_source(std::sync::Arc::new(move || {
            let _ = open.lock().unwrap().recv();
            Some(Box::new(Empty(0)))
        }));
        set.set_may_wait(true);
        set.supply(1, Some((90, KIND, [10., 10.])));
        assert!(set.rebind(None, &mut Empty(0)).is_empty());
        assert!(set.rebind(None, &mut Empty(0)).is_empty(), "still on the worker");
        assert_eq!(set.jobs.len(), 1);
        drop(gate);
        set.set_may_wait(false);
        let refused = set.rebind(None, &mut Empty(0));
        assert_eq!(refused.iter().map(|r| r.0).collect::<Vec<_>>(), [1], "the loading screen waits for the worker");
        assert!(set.jobs.is_empty());
        set.supply(2, Some((91, "data/hd/objects/none2.json", [20., 10.])));
        assert_eq!(set.rebind(None, &mut Empty(0)).len(), 1, "no worker under the loading screen");
    }
}
