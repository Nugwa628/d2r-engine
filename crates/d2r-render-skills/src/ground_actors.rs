//! ground_actors: server ground items as one actor set of the
//! monster world frame (`world_frame::actors::WorldActors`), drawn with the original HD dropped-item
//! models. Mounted by lib.rs under `map-viewer` (the client's d2r-render feature). Every path is crate-absolute.
//!
//! # Host input ([`GroundItemHost`])
//!
//! - Each frame the client host passes the confirmed ground items (d2r-client `ground_pick::ground_items`,
//!   `Snapshot::ground_items`) as one list to [`GroundItemActors::sync`]: `(supplier key, code, table, HD ground,
//!   dropped)`. The list is the whole state: a key that is missing is removed. The set does the diff, so the host keeps
//!   no second item reducer.
//! - **Supplier key:** `GroundKey::supplier_key` = `(spawn << 32) | id` ([`ground_key`] is the same rule). A
//!   reused server id has a later `spawn`, so it is a new key. The old key drops out of the list and is removed.
//!   Keys at or above bit 62 (the renderer's external range) are ignored.
//! - A key that comes back with another position or table is updated (a table change resolves its entity again). A
//!   key that comes back with another code is a new item: its whole state starts again, as for a new key.
//! - **Drop state** ([`drop_start`]: `dropped` = `GroundItemView::fresh_drop`, the 0x9C
//!   `AddToGround` / `DropToGround` action; `false` = `OnGround` or any other action, already at rest):
//!   - a new key that is `dropped` starts its clip now; a new key at rest is settled at once;
//!   - a kept key that stays `dropped` at the same place with the same `arrival` keeps its clip start (the flag
//!     persists while the action does, so it never restarts the clip by itself);
//!   - a kept key whose action turns fresh (at rest before), that is `dropped` at another place, or that is `dropped`
//!     with another `arrival` (picked up and dropped again between two frames, so it never left the list, the same
//!     subtile included), starts its clip again now;
//!   - a kept key at rest (an `OnGround` resend, or a move on the ground) is settled, a running clip included.
//! - **Arrival revision** (`arrival`, automap order x: `GroundItemView::arrival` = `LiveItems::ground_arrival`,
//!   session-wide increasing, never repeated): the producer gives a new value with each 0x9C packet that puts the item
//!   on the ground fresh (`AddToGround` / `DropToGround`, the same place included) or at another place, and keeps it
//!   for repeated snapshots. Only a change is read, never its size or order, and only while `dropped` (a new value at
//!   rest, a move, is settled as before). A producer without it passes one constant (0), and the place and edge rules
//!   above still apply.
//! - **Id reuse:** the reused id comes with a later `spawn`, so it is another key. Nothing of the old key (clip start,
//!   entity, refusal report, place) carries over: the old key is removed with its list entry.
//! - [`sync_host`] and [`bounds_host`] are the bodies for a host that keeps an `Option<GroundItemActors>`.
//!
//! # Frame lifetime (client hook patch)
//!
//! Before `Scene::frame`, the host does these in order:
//! 1. clears the last boxes;
//! 2. calls [`GroundItemActors::realize`] (resolves new kinds and loads at most [`LOADS_PER_FRAME`] new
//!    models);
//! 3. calls [`GroundItemActors::resolve_ground`] (host floor, host clock);
//! 4. calls `begin` with the frame camera.
//!
//! The Scene core stages the set beside the server objects and records it at the ground-item site (after the
//! player, in the stencil-marking unit group, as `ground_item::scene`). Right after `Scene::frame` the host stores
//! [`bounds_host`] under the same camera. A failed frame keeps no boxes. A set that did not stage this frame
//! gives none.
//!
//! # Original HD mapping (installed data)
//!
//! - **Code to entity:** `data/hd/items/items.json` (`[{code: {asset}}]`, first entry wins, as `ground_item::scene`).
//!   The entity is `data/hd/items/<table dir>/<asset>.json`. The table dir is `weapon`, `armor` or `misc`
//!   (d2r-assets `ItemTable`, the folder rule of the HD inventory art):
//!   - when the host's catalog gives the base's table (`ItemEntry::table`), only that folder is used;
//!   - without it, the one folder whose entity is installed is used;
//!   - none installed, or more than one: the kind is absent (with the reason).
//! - **Model and pose:** `ground_item::appearance::Appearance::load_connected_ground` (shared model loader). It covers the
//!   entity models (LOD0), the UnitRootComponent rotation override, the optional TransformDefinitionComponent, and
//!   the Ground-mode (3) clip of the entity's state machine, held at its last cog transform.
//!   - Wiki "Perfect Sapphire ground item" and "Iron Golem ground items": the cog hold is a HYPOTHESIS there; the
//!     Ground-mode pose is UNRESOLVED.
//! - **Drop animation:** an item whose clip started (module notes, "Drop state") plays that same Ground clip from its
//!   start. The cog is sampled at [`DROP_STEPS`] + 1 even times (`appearance::cog_samples`, the same track group as
//!   the hold), and the nearest sample is used ([`item_local`]). Then the item holds the settled pose. An item
//!   already at rest is drawn settled at once. A clip that does not sample leaves the item settled
//!   (`drop_withheld`).
//!
//! # Draw
//!
//! - One shared `ModelInstances` per entity (codes with one asset share it), and one own bank ring per kind
//!   ([`RING_FRAMES`] frames, [`RING_WINDOWS`] windows, HOST POLICY sizing). Instances beyond the ring are not
//!   drawn and not pickable.
//! - Only items whose box touches the frame's view are staged (`map_view::View`, half extent
//!   `VIEW_MARGIN` x the kind's posed half extent, so the drop flip stays inside it).
//! - An item with several model parts is drawn only when all of its parts staged
//!   (`retain_complete_instances`, as `ground_item::scene`).
//!
//! # Boxes (generation-tagged, drawn only)
//!
//! [`GroundItemActors::drawn_bounds_at`] reads `object_pick::drawn_objects`. That covers only the staged
//! instances of this frame whose every part staged, under the frame's view-projection. It keeps only rectangles that
//! overlap the output, keyed by the supplier key (spawn generation and id), so a stale or reused id never matches.
//! [`GroundItemActors::hit`] gives the exact triangle depth over the same list.
//!
//! # Absent, never a fallback
//!
//! In each case below the item is neither drawn nor boxed:
//! - an unknown code;
//! - an asset that is not installed or is ambiguous;
//! - an entity or model the loader refuses;
//! - no host floor under the item, or a non-finite position;
//! - a stage error.
//!
//! Each refusal is reported once per key.
//!
//! # UNRESOLVED
//!
//! - **`dropped` meaning:** the action names are SOURCE (1.14d `ITEMACTION_*`); fresh versus at rest is a HYPOTHESIS
//!   (community packet notes), D2R parity open. So is settling a running clip on an at-rest
//!   resend.
//! - **Arrival time:** the view has no packet time, so an item that arrived fresh before the host first sees its key
//!   (for example while the world opens) plays its clip at first sight.
//! - **Same-place re-drop between two frames:** connected through `arrival` (module notes, "Arrival revision"); it
//!   holds once the producer's `GroundItemView::arrival` and the `feed_ground_items` hook pass it (a constant leaves
//!   the clip running, as before).
//! - **Model loads** can run on a worker (hitch-prewarm 1212, [`ground_ahead_on`]): a new kind's item waits, its
//!   drop clip not started, until the worker returns the kind (`drop_pending`), then plays from its start. With
//!   `D2R_GROUND_AHEAD=0`, or without a worker source ([`GroundItemActors::set_worker_source`]), the kinds load
//!   on the frame thread as before (40-154 ms frames at the first sight of a new kind in the connected census).
//! - **Ground name labels** (Alt highlight) and **item light / quality tint** are not drawn here.

use crate::ground_item::appearance::{cog_samples, Appearance};
use crate::map_cows::view::{View, VIEW_MARGIN};
use crate::map_terrain::BankRing;
use crate::map_viewer::{mul, M4};
use crate::object_pick::actors::on_screen;
use crate::object_pick::{drawn_objects, object_hit};
use crate::weaponcast::ITEMS_JSON;
use crate::world_frame::actors::{StageInputs, WeightedTargets, WorldActors};
use d2r_animation::multiply;
use d2r_assets::item_catalog::ItemTable;
use d2r_assets::source::AssetSource;
use d2r_map::generation::object_pose::bundle_path;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

/// Kinds load on a worker (module notes); `D2R_GROUND_AHEAD=0` loads them on the frame thread.
pub fn ground_ahead_on() -> bool {
    std::env::var("D2R_GROUND_AHEAD").map_or(true, |v| v.trim() != "0")
}

/// hitch-prewarm: makes the asset source of a ground item kind worker.
pub type WorkerSource = Arc<dyn Fn() -> Option<Box<dyn AssetSource + Send>> + Send + Sync>;

type EntityId = (String, Option<&'static str>, Option<&'static str>);

struct Loaded {
    kind: Result<Kind, String>,
    poses: BTreeMap<(String, String), M4>,
    tracks: BTreeMap<(String, String), Result<DropTrack, String>>,
    drop_withheld: Option<String>,
}

struct ResolvedLoaded {
    items_json: Option<Arc<Result<Value, String>>>,
    entity: Result<String, String>,
    loaded: Option<Loaded>,
}

/// Kind workers running at once at most (HOST POLICY).
const AHEAD_JOBS: usize = 4;

/// Frames of each kind's bank ring (camp own ring, as `actors`).
pub const RING_FRAMES: u32 = 3;
/// Bank windows of each kind's ring (HOST POLICY: one per staged part of a visible item; the ring cannot grow).
pub const RING_WINDOWS: u32 = 32;
/// New kinds loaded per frame at most (drharro ZIP 33 multi-item drop: 8 so simultaneous chest/monster drops
/// load & launch their drop arcs together instead of staggering across frames).
pub const LOADS_PER_FRAME: usize = 8;
/// Cog samples of the drop clip after the first (HOST POLICY: about 120 per second for the 0.83 s gem clip).
pub const DROP_STEPS: usize = 100;
/// The Ground mode of the dropped-item state machines (wiki "Iron Golem ground items": the Ground state binds the
/// flip clip).
pub const GROUND_MODE: u64 = 3;
/// HD item folders by table (d2r-assets `ItemTable` order: weapons, armor, misc).
pub const ITEM_DIRS: [&str; 3] = ["weapon", "armor", "misc"];

/// The supplier key of a ground item: `(spawn << 32) | id`, below the renderer's external bit (62), as d2r-client
/// `GroundKey::supplier_key`. `None` when `spawn` does not fit (2^30 and above).
pub fn ground_key(spawn: u32, id: u32) -> Option<u64> {
    (spawn < 1 << 30).then(|| (u64::from(spawn) << 32) | u64::from(id))
}

/// HD item folder of a base table.
pub fn table_dir(table: ItemTable) -> &'static str {
    match table {
        ItemTable::Weapons => ITEM_DIRS[0],
        ItemTable::Armor => ITEM_DIRS[1],
        ItemTable::Misc => ITEM_DIRS[2],
    }
}

/// Smooth continuous TRS drop-clip interpolation, horizontal
/// flight arc from drop origin (chest / dying monster / player) to final landing tile, and mid-arc `OnGround`
/// resend preservation so a 17-frame classic server settle never snaps a 25-frame D2R flip clip mid-air.
/// Off switch: `D2R_GROUND_DROP_PHYSICS=0`.
pub fn drop_physics_on() -> bool {
    std::env::var_os("D2R_GROUND_DROP_PHYSICS").map_or(true, |v| v != "0")
}

/// Horizontal airborne flight completes at this fraction of the D2R flip clip duration so the final landing
/// settle/bounce happens cleanly on the exact confirmed landing tile.
const DROP_FLIGHT_FRACTION: f32 = 0.85;
/// Maximum horizontal flight distance from drop origin to landing tile (HD units, ~11 subtiles).
const MAX_DROP_ORIGIN_DIST: f32 = 45.0;
/// Same-tile `OnGround` grace window (seconds): preserves an active fresh drop clip when the server sends a
/// classic 17-frame (~0.68 s) `OnGround` settle before D2R's 25-frame (~0.833 s) flip animation lands.
const ON_GROUND_GRACE_S: f32 = 0.85;

/// One confirmed ground item as the host supplies it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundItemInput<'a> {
    /// Base code (`GroundItemView::code`).
    pub code: &'a str,
    /// The base's table when the host's catalog resolved it; `None`: the installed entity decides (module notes).
    pub table: Option<ItemTable>,
    /// HD ground x z (d2r-client `world_feed::ground_hd` of the server subtile).
    pub ground_hd: [f32; 2],
    /// The item's last 0x9C action is a fresh drop (`GroundItemView::fresh_drop`: `AddToGround` / `DropToGround`);
    /// `false`: already at rest (`OnGround`, any other action). It persists while the action does; [`drop_start`]
    /// turns it into a clip start.
    pub dropped: bool,
    /// The item's ground arrival revision (`GroundItemView::arrival`; module notes, "Arrival revision"): it changes
    /// with each fresh 0x9C ground packet, so a re-drop on the same subtile between two frames restarts the clip. Only
    /// a change is read, only while `dropped`; 0 for a producer without it.
    pub arrival: u64,
    /// The decoded gold amount of a gold item (`GroundAmount::Gold`); it picks one of the four
    /// pile assets (`gold_ground`) in place of the items.json asset. `None` for any other item.
    pub gold: Option<u32>,
    /// Optional HD ground `[x, z]` origin where this fresh drop launched from (player feet
    /// for `DropToGround`, opened chest/container or dying monster for `AddToGround`). `None` launches vertically
    /// directly above `ground_hd`.
    pub origin_hd: Option<[f32; 2]>,
}

/// What the set kept of a key from the last list: its `dropped` flag, its place, its arrival revision and its clip
/// start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropState {
    pub dropped: bool,
    pub ground_hd: [f32; 2],
    pub arrival: u64,
    pub start: Option<Instant>,
}

/// The clip start of an item supplied at `now` (module notes, "Drop state"). `kept`: the same key's state from the
/// last list with the same code, `None` for a new key (a reused id, a code change or a key back after it left the
/// list). `None` result: settled.
pub fn drop_start(kept: Option<DropState>, dropped: bool, ground_hd: [f32; 2], arrival: u64, now: Instant) -> Option<Instant> {
    match kept {
        Some(k)
            if !dropped
                && drop_physics_on()
                && k.ground_hd == ground_hd
                && k.arrival == arrival
                && k.start.is_some_and(|st| now.checked_duration_since(st).is_some_and(|d| d.as_secs_f32() < ON_GROUND_GRACE_S)) =>
        {
            k.start
        }
        _ if !dropped => None,
        Some(k) if k.dropped && k.ground_hd == ground_hd && k.arrival == arrival => k.start,
        _ => Some(now),
    }
}

/// Extract unit quaternion `[x, y, z, w]` from the normalized upper-left 3x3 rotation of a row-vector `M4`.
fn mat_to_quat(m: &M4) -> ([f32; 3], [f32; 4]) {
    let sx = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt().max(1e-6);
    let sy = (m[4] * m[4] + m[5] * m[5] + m[6] * m[6]).sqrt().max(1e-6);
    let sz = (m[8] * m[8] + m[9] * m[9] + m[10] * m[10]).sqrt().max(1e-6);
    // Row-vector basis rows -> column-major rotation elements r[row][col] = m[col*4 + row] / s_col.
    let (r00, r01, r02) = (m[0] / sx, m[4] / sy, m[8] / sz);
    let (r10, r11, r12) = (m[1] / sx, m[5] / sy, m[9] / sz);
    let (r20, r21, r22) = (m[2] / sx, m[6] / sy, m[10] / sz);
    let tr = r00 + r11 + r22;
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [(r21 - r12) / s, (r02 - r20) / s, (r10 - r01) / s, 0.25 * s]
    } else if r00 > r11 && r00 > r22 {
        let s = (1.0 + r00 - r11 - r22).sqrt() * 2.0;
        [0.25 * s, (r01 + r10) / s, (r02 + r20) / s, (r21 - r12) / s]
    } else if r11 > r22 {
        let s = (1.0 + r11 - r00 - r22).sqrt() * 2.0;
        [(r01 + r10) / s, 0.25 * s, (r12 + r21) / s, (r02 - r20) / s]
    } else {
        let s = (1.0 + r22 - r00 - r11).sqrt() * 2.0;
        [(r02 + r20) / s, (r12 + r21) / s, 0.25 * s, (r10 - r01) / s]
    };
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt().max(1e-6);
    ([sx, sy, sz], [q[0] / len, q[1] / len, q[2] / len, q[3] / len])
}

/// Shortest-arc quaternion slerp between two unit quaternions.
fn slerp(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        dot = -dot;
        for v in &mut b {
            *v = -*v;
        }
    }
    let q = if dot > 0.9995 {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]
    } else {
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sin_t = theta.sin().max(1e-6);
        let w0 = ((1.0 - t) * theta).sin() / sin_t;
        let w1 = (t * theta).sin() / sin_t;
        [
            a[0] * w0 + b[0] * w1,
            a[1] * w0 + b[1] * w1,
            a[2] * w0 + b[2] * w1,
            a[3] * w0 + b[3] * w1,
        ]
    };
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt().max(1e-6);
    [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
}

/// Smooth TRS interpolation between two row-vector `M4` drop samples.
fn interp_m4(a: &M4, b: &M4, t: f32) -> M4 {
    let (sa, qa) = mat_to_quat(a);
    let (sb, qb) = mat_to_quat(b);
    let s = [sa[0] + (sb[0] - sa[0]) * t, sa[1] + (sb[1] - sa[1]) * t, sa[2] + (sb[2] - sa[2]) * t];
    let [x, y, z, w] = slerp(qa, qb, t);
    let (xx, yy, zz) = (x * x, y * y, z * z);
    let (xy, xz, yz) = (x * y, x * z, y * z);
    let (wx, wy, wz) = (w * x, w * y, w * z);
    let r00 = 1.0 - 2.0 * (yy + zz);
    let r01 = 2.0 * (xy - wz);
    let r02 = 2.0 * (xz + wy);
    let r10 = 2.0 * (xy + wz);
    let r11 = 1.0 - 2.0 * (xx + zz);
    let r12 = 2.0 * (yz - wx);
    let r20 = 2.0 * (xz - wy);
    let r21 = 2.0 * (yz + wx);
    let r22 = 1.0 - 2.0 * (xx + yy);
    [
        r00 * s[0], r10 * s[0], r20 * s[0], 0.0,
        r01 * s[1], r11 * s[1], r21 * s[1], 0.0,
        r02 * s[2], r12 * s[2], r22 * s[2], 0.0,
        a[12] + (b[12] - a[12]) * t,
        a[13] + (b[13] - a[13]) * t,
        a[14] + (b[14] - a[14]) * t,
        1.0,
    ]
}

/// Continuous TRS-interpolated drop local matrix (eliminating discrete 120 Hz step jitter
/// on rigid items at high framerates), or `None` once the clip completes.
pub fn drop_local_smooth(track: &DropTrack, tail: &M4, elapsed: f32) -> Option<M4> {
    let last = track.samples.len().checked_sub(1)?;
    if !(elapsed >= 0. && elapsed < track.duration) || last == 0 {
        return None;
    }
    let f = (elapsed / track.duration) * last as f32;
    let i0 = (f.floor() as usize).min(last);
    let i1 = (i0 + 1).min(last);
    let frac = (f - i0 as f32).clamp(0.0, 1.0);
    let cog = if i0 == i1 || frac <= 1e-5 {
        track.samples[i0]
    } else {
        interp_m4(&track.samples[i0], &track.samples[i1], frac)
    };
    Some(multiply(&cog, tail))
}

/// Smooth horizontal flight position `[x, y, z]` from `origin` to `land` over the
/// airborne phase (`u = elapsed / (dur * DROP_FLIGHT_FRACTION)` clamped to `0..=1`). Returns exact `land`
/// once landed or when `origin` is absent/out of range.
pub fn drop_flight_ground(
    origin: Option<[f32; 2]>,
    land: [f32; 3],
    origin_y: Option<f32>,
    elapsed: f32,
    duration: f32,
) -> [f32; 3] {
    let Some([ox, oz]) = origin else { return land };
    if !drop_physics_on() || !(elapsed >= 0.0 && elapsed < duration && duration > 0.0) {
        return land;
    }
    let dx = land[0] - ox;
    let dz = land[2] - oz;
    let dist = (dx * dx + dz * dz).sqrt();
    if !dist.is_finite() || dist < 0.25 || dist > MAX_DROP_ORIGIN_DIST {
        return land;
    }
    let u = (elapsed / (duration * DROP_FLIGHT_FRACTION)).clamp(0.0, 1.0);
    let oy = origin_y.filter(|y| y.is_finite()).unwrap_or(land[1]);
    [ox + dx * u, oy + (land[1] - oy) * u, oz + dz * u]
}

/// The drop origin rides the unit ray like the landing point. `land` is the drawn
/// foot `feet([x, z], ground)`, but the flight used to start at the unsheared logical origin, so on a raised
/// floor (Harrogath stairs, bridges, Arcane platforms) the arc began `SHEAR * oy` HD off the dropper and slid
/// sideways. Returns the drawn origin `[x, z]` and its drawn height. Off: `D2R_DROP_ORIGIN_RAY=0` (the
/// Batch 15 logical origin with the drawn height only).
pub fn drop_origin_ray_on() -> bool {
    std::env::var_os("D2R_DROP_ORIGIN_RAY").map_or(true, |v| v != "0")
}

pub fn drop_origin(
    origin: Option<[f32; 2]>,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    ray: bool,
) -> (Option<[f32; 2]>, Option<f32>) {
    let Some([ox, oz]) = origin else { return (None, None) };
    let Some(oy) = ground(ox, oz).filter(|y| y.is_finite()) else { return (origin, None) };
    if ray {
        let [x, y, z] = crate::unit_ray::feet([ox, oz], oy);
        (Some([x, z]), Some(y))
    } else {
        (origin, Some(crate::unit_ray::feet([0.0, 0.0], oy)[1]))
    }
}

/// The item's local matrix at `now`: the drop clip since `start` while it runs ([`drop_local_smooth`] when
/// [`drop_physics_on`] is enabled, else discrete [`drop_local`]), else the settled pose.
pub fn item_local(start: Option<Instant>, now: Instant, track: Option<&DropTrack>, tail: &M4, settled: &M4) -> M4 {
    let elapsed = start.map(|t| now.saturating_duration_since(t).as_secs_f32());
    elapsed
        .and_then(|e| {
            track.and_then(|t| {
                if drop_physics_on() {
                    drop_local_smooth(t, tail, e)
                } else {
                    drop_local(t, tail, e)
                }
            })
        })
        .unwrap_or(*settled)
}

/// Ground-item input of a world frame host, by supplier key (module notes, "Host input").
pub trait GroundItemHost {
    /// Replace the selected ground keys. An empty slice disables all loot pillars.
    fn loot_pillars(&mut self, _keys: &[u64]) {}
    /// Supply newly arrived selected keys once, before processing this frame.
    fn loot_arrivals(&mut self, keys: &[u64]);
    /// The whole confirmed ground-item list of this frame (keys missing from it are removed).
    fn ground_item_actors(&mut self, items: &[(u64, GroundItemInput<'_>)]);
    /// Screen boxes `[x, y, w, h]` (output pixels, y down) of the ground items drawn in the last frame, by supplier key.
    fn ground_item_bounds(&self) -> Vec<(u64, [f32; 4])>;
    /// Supplier keys and arrivals still playing a drop clip. Intersect with this frame's drawn boxes.
    fn ground_item_flights(&self) -> Vec<(u64, u64)>;
}

/// The `ground_item_actors` body for a host holding `Option<GroundItemActors>`: ignored without the set.
pub fn sync_host(set: Option<&mut GroundItemActors>, items: &[(u64, GroundItemInput<'_>)]) {
    if let Some(set) = set {
        set.sync(items, Instant::now());
    }
}

/// The boxes of one host frame, computed right after `Scene::frame` returned for it, under that frame's view x
/// projection. The host stores them for `ground_item_bounds` until its next frame, and clears them when a frame
/// fails.
pub fn bounds_host(set: Option<&GroundItemActors>, vp: &M4, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
    set.map_or_else(Vec::new, |s| s.drawn_bounds_at(vp, size))
}

/// The installed asset of `code` in `items.json` (`[{code: {"asset": ...}}]`; the first entry with the code).
pub fn item_asset<'a>(items: &'a Value, code: &str) -> Option<&'a str> {
    items.as_array()?.iter().find_map(|e| e.get(code))?["asset"].as_str()
}

/// Safe retail HD ground entities per item table used when a custom item's HD asset is absent.
fn fallback_entity(dirs: &[&str], installed: &mut dyn FnMut(&str) -> bool) -> Option<String> {
    let candidates: &[&str] = match dirs {
        ["weapon"] => &[
            "data/hd/items/weapon/sword/short_sword.json",
            "data/hd/items/weapon/axe/hand_axe.json",
            "data/hd/items/weapon/mace/flail.json",
            "data/hd/items/weapon/bow/short_bow.json",
        ],
        ["armor"] => &[
            "data/hd/items/armor/helmet/cap_hat.json",
            "data/hd/items/armor/armor/quilted_armor.json",
            "data/hd/items/armor/helmet/bone_helm.json",
        ],
        _ => &[
            "data/hd/items/misc/charm/charm_small.json",
            "data/hd/items/misc/gem/chipped_ruby.json",
            "data/hd/items/misc/potion/lesser_healing_potion.json",
        ],
    };
    candidates.iter().find(|&&p| installed(p)).map(|&p| p.to_owned())
}

/// The entity path of `asset` under the given folders: exactly one installed entity, else the reason.
pub fn entity_path(asset: &str, dirs: &[&str], installed: &mut dyn FnMut(&str) -> bool) -> Result<String, String> {
    let relative = !asset.is_empty() && !asset.contains('\\') && asset.split('/').all(|s| !s.is_empty() && s != "." && s != "..");
    if !relative {
        return Err(format!("items.json asset {asset:?} is not a relative item path"));
    }
    let found: Vec<String> = dirs.iter().map(|d| format!("data/hd/items/{d}/{asset}.json")).filter(|p| installed(p.as_str())).collect();
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap_or_default()),
        0 => Err(format!("no installed HD entity for asset {asset} under {}", dirs.join(", "))),
        _ => Err(format!("asset {asset} is installed under several item tables: {}", found.join(", "))),
    }
}

/// The Ground clip's cog samples (even times over `duration`, the first at 0, the last at `duration`).
#[derive(Clone, Debug, PartialEq)]
pub struct DropTrack {
    pub duration: f32,
    pub samples: Vec<M4>,
}

/// The item's local matrix `elapsed` seconds into its drop (the nearest cog sample x the appearance tail), or `None`
/// once the clip is over or for a time that is not a clip time (the settled pose applies).
pub fn drop_local(track: &DropTrack, tail: &M4, elapsed: f32) -> Option<M4> {
    let last = track.samples.len().checked_sub(1)?;
    let i = drop_sample(track.duration, last, elapsed)?;
    Some(multiply(&track.samples[i], tail))
}

fn drop_sample(duration: f32, last: usize, elapsed: f32) -> Option<usize> {
    if !(elapsed >= 0. && elapsed < duration) || last == 0 {
        return None;
    }
    Some((((elapsed / duration) * last as f32).round() as usize).min(last))
}

/// `local` moved to the ground point `pos` (as `Appearance::world`).
pub fn at_ground(local: &M4, pos: [f32; 3]) -> M4 {
    let mut world = *local;
    for (v, offset) in world[12..15].iter_mut().zip(pos) {
        *v += offset;
    }
    world
}

/// The stage list of one kind: every visible placed instance (in the given order) with one entry per model part,
/// and the owner key of each entry.
pub fn stage_list(instances: impl IntoIterator<Item = (u64, M4, [f32; 3])>, count: usize, sees: &dyn Fn([f32; 3]) -> bool) -> (Vec<(usize, M4)>, Vec<u64>) {
    stage_pose_list(instances.into_iter().map(|(key, world, pos)| (key, world, pos, 0)), count, sees)
}

fn stage_pose_list(
    instances: impl IntoIterator<Item = (u64, M4, [f32; 3], usize)>,
    count: usize,
    sees: &dyn Fn([f32; 3]) -> bool,
) -> (Vec<(usize, M4)>, Vec<u64>) {
    let (mut worlds, mut owners) = (Vec::new(), Vec::new());
    for (key, world, pos, base) in instances {
        if count == 0 || !sees(pos) {
            continue;
        }
        for i in base..base + count {
            worlds.push((i, world));
            owners.push(key);
        }
    }
    (worlds, owners)
}

fn resolve_entity_with(
    items: &Result<Value, String>,
    code: &str,
    table: Option<&'static str>,
    pile: Option<&'static str>,
    source: &mut dyn AssetSource,
) -> Result<String, String> {
    let items = items.as_ref().map_err(Clone::clone)?;
    let one;
    let dirs: &[&str] = match table {
        Some(d) => {
            one = [d];
            &one
        }
        None => &ITEM_DIRS,
    };
    let asset = match item_asset(items, code) {
        Some(asset) => pile.unwrap_or(asset),
        None => {
            if code != "gld"
                && let Some(fallback) = fallback_entity(dirs, &mut |p| source.read(p).is_ok())
            {
                return Ok(fallback);
            }
            return Err(format!("{code}: not in {ITEMS_JSON}"));
        }
    };
    match entity_path(asset, dirs, &mut |p| source.read(p).is_ok()) {
        Ok(path) => Ok(path),
        Err(why) => {
            if code != "gld"
                && why.starts_with("no installed HD entity for asset ")
                && let Some(fallback) = fallback_entity(dirs, &mut |p| source.read(p).is_ok())
            {
                return Ok(fallback);
            }
            Err(format!("{code}: {why}"))
        }
    }
}

fn read_items_json(source: &mut dyn AssetSource) -> Result<Value, String> {
    let bytes = source.read(ITEMS_JSON).map_err(|e| format!("{ITEMS_JSON}: {e}"))?;
    serde_json::from_slice(bytes.bytes()).map_err(|e| format!("{ITEMS_JSON}: {e}"))
}

/// One ground item kind from `source` (frame thread or a kind worker): the kind or why it is absent, and the drop
/// clip refusal of the kind. `poses` and `tracks` are the caches of settled poses and drop tracks.
fn load_kind_with(
    entity: &str,
    source: &mut dyn AssetSource,
    poses: &mut BTreeMap<(String, String), M4>,
    tracks: &mut BTreeMap<(String, String), Result<DropTrack, String>>,
) -> (Result<Kind, String>, Option<String>) {
    let app = match Appearance::load_connected_ground(source, entity, poses) {
        Ok(app) => app,
        Err(e) => return (Err(format!("{entity}: {e}")), None),
    };
    let track = app.connected_skin_duration.is_none().then(|| tracks.entry(app.rig.clone()).or_insert_with(|| load_track(source, &app.rig)));
    let (track, drop_withheld) = match track {
        None => (None, None),
        Some(Ok(t)) => (Some(t.clone()), None),
        Some(Err(why)) => (None, Some(why.clone())),
    };
    (Ok(Kind { app, track, ring: None, worlds: Vec::new(), owners: Vec::new(), staged_ok: false, last_error: None, used: 0 }), drop_withheld)
}

fn load_track(src: &mut dyn AssetSource, rig: &(String, String)) -> Result<DropTrack, String> {
    let (skeleton, machine) = rig;
    let states = src.read(machine).map_err(|e| format!("{machine}: {e}"))?;
    let states: Value = serde_json::from_slice(states.bytes()).map_err(|e| format!("{machine}: {e}"))?;
    let (clip, file) = crate::ground_item::appearance::ground_mode_clip(&states)?;
    let sk = src.read(skeleton).map_err(|e| format!("{skeleton}: {e}"))?;
    let bundle = bundle_path(&file);
    let anim = src.read(&bundle).map_err(|e| format!("{bundle}: {e}"))?;
    let (duration, samples) = cog_samples(sk.bytes(), anim.bytes(), &clip, Some(&file), DROP_STEPS)
        .map_err(|e| format!("{clip}: {e}"))?;
    Ok(DropTrack { duration, samples })
}

/// Anchor ground-item gleams at the settled mesh XZ centre and
/// start them only once the drop clip lands (`D2R_ITEM_GLEAM_SETTLED=0` restores unit-root + immediate).
fn gleam_settled_on() -> bool {
    std::env::var_os("D2R_ITEM_GLEAM_SETTLED").map_or(true, |v| v != "0")
}

#[derive(Clone, Debug)]
struct Supplied {
    code: String,
    /// The gold pile asset (`gold_ground`) in place of the items.json asset.
    asset: Option<&'static str>,
    table: Option<&'static str>,
    ground_hd: [f32; 2],
    /// The last supplied `dropped` flag (an edge to fresh restarts the clip).
    dropped: bool,
    /// The last supplied arrival revision (a change while `dropped` restarts the clip).
    arrival: u64,
    dropped_at: Option<Instant>,
    /// True until the item's kind is loaded into `self.kinds` and its
    /// drop clip clock begins in `resolve_ground`, preventing simultaneous new-kind drops from starting mid-arc
    /// while waiting behind `LOADS_PER_FRAME`.
    drop_pending: bool,
    /// Latched launch origin `[x, z]` in plan HD coordinates for the active drop arc.
    origin_hd: Option<[f32; 2]>,
    /// The resolved entity path or why the kind is absent; `None` until [`GroundItemActors::realize`].
    entity: Option<Result<String, String>>,
    /// The refusal of this key was reported.
    reported: bool,
    /// This frame's matrix and ground point ([`GroundItemActors::resolve_ground`]).
    placed: Option<(M4, [f32; 3], usize)>,
    /// Unit-ray landing point before flight interpolation, valid only for this placement.
    destination: Option<[f32; 3]>,
    /// Gleam world anchor (settled mesh XZ centre on the floor),
    /// `None` while the drop clip is still in flight so sparkles start right after the item hits the ground.
    gleam_anchor: Option<[f32; 3]>,
    in_flight: bool,
    /// A gold amount whose first placement is not logged yet (`gold ground` line).
    gold_log: Option<u32>,
}

struct Kind {
    app: Appearance,
    track: Option<DropTrack>,
    ring: Option<BankRing>,
    /// Exactly the list given to this frame's stage call, and the owner key of each entry.
    worlds: Vec<(usize, M4)>,
    owners: Vec<u64>,
    staged_ok: bool,
    last_error: Option<String>,
    /// The last [`GroundItemActors::release_idle`] look that saw an item of the kind (or its load).
    used: u64,
}

/// Idle kinds that stay on the device for the next item of theirs (HOST POLICY: each holds about 4 MB of bank ring).
pub const IDLE_KINDS_KEPT: usize = 16;
/// Calls between two looks for idle kinds (HOST POLICY).
const IDLE_CHECK_CALLS: u64 = 30;

/// The GPU side of idle ground item kinds. Dropping it frees it and prints the line.
pub struct ReleasedItems {
    models: Vec<crate::map_actor::TakenModels>,
    rings: Vec<BankRing>,
    views: crate::views_ahead::RetiredViews,
    mesh_bytes: u64,
    left: usize,
}

impl Drop for ReleasedItems {
    fn drop(&mut self) {
        let count = self.models.len();
        self.models.clear();
        let bytes = self.mesh_bytes + self.rings.drain(..).map(|r| r.buffer.size()).sum::<u64>() + std::mem::take(&mut self.views).release();
        println!("906 ground item kinds released: {count} idle, {:.1} MB of bank rings, textures and meshes freed, {} kinds stay on the device ({}=0 off)",
            bytes as f64 / f64::from(1 << 20), self.left, crate::map_cows::release::KIND_UNLOAD_ENV);
    }
}

/// Server ground items as a world-frame actor set (module notes).
pub struct GroundItemActors {
    ring_windows: u32,
    items_json: Option<Arc<Result<Value, String>>>,
    entities: BTreeMap<EntityId, Result<String, String>>,
    kinds: BTreeMap<String, Kind>,
    withheld: BTreeMap<String, String>,
    drop_withheld: BTreeMap<String, String>,
    poses: BTreeMap<(String, String), M4>,
    tracks: BTreeMap<(String, String), Result<DropTrack, String>>,
    supplied: BTreeMap<u64, Supplied>,
    vp: Option<M4>,
    view: Option<View>,
    frame: u64,
    realized_any: bool,
    worker_source: Option<WorkerSource>,
    jobs: BTreeMap<String, crate::host_jobs::Job<Loaded>>,
    resolve_jobs: BTreeMap<EntityId, crate::host_jobs::Job<ResolvedLoaded>>,
    shared_frame: crate::shared_bank::Frame,
    sb_scratch: Vec<u8>,
    /// [`Self::release_idle`]: its calls, and its looks at the kinds.
    idle_calls: u64,
    looks: u64,
}

impl GroundItemActors {
    /// `ring_windows`: bank windows of each kind's ring (HOST POLICY sizing, [`RING_WINDOWS`]).
    pub fn new(ring_windows: u32) -> Self {
        Self {
            ring_windows: ring_windows.max(1),
            items_json: None,
            entities: BTreeMap::new(),
            kinds: BTreeMap::new(),
            withheld: BTreeMap::new(),
            drop_withheld: BTreeMap::new(),
            poses: BTreeMap::new(),
            tracks: BTreeMap::new(),
            supplied: BTreeMap::new(),
            vp: None,
            view: None,
            frame: 0,
            realized_any: false,
            worker_source: None,
            jobs: BTreeMap::new(),
            resolve_jobs: BTreeMap::new(),
            shared_frame: Default::default(),
            sb_scratch: Vec::new(),
            idle_calls: 0,
            looks: 0,
        }
    }

    /// hitch-prewarm: kinds load on workers that read from `make` (module notes). Ignored with
    /// `D2R_GROUND_AHEAD=0`.
    pub fn set_worker_source(&mut self, make: WorkerSource) {
        if ground_ahead_on() {
            eprintln!("ground kinds ahead: new ground item kinds load on a worker; their items wait for it (D2R_GROUND_AHEAD=0: on the frame thread)");
            self.worker_source = Some(make);
        }
    }

    /// The whole confirmed ground-item list (module notes, "Host input" and "Drop state"): new keys are added, kept
    /// keys are updated (clip start by [`drop_start`]), missing keys are removed with all of their state. Nothing
    /// loads here.
    pub fn sync(&mut self, items: &[(u64, GroundItemInput<'_>)], now: Instant) {
        let mut next = BTreeMap::new();
        for (key, item) in items {
            if key >> 62 != 0 {
                continue;
            }
            let table = item.table.map(table_dir);
            // A code change on a kept key is another item: nothing of the old one carries over.
            let asset = item.gold.map(crate::gold_ground::gold_asset);
            let kept = self.supplied.remove(key).filter(|s| s.code == item.code && s.asset == asset);
            let state = kept.as_ref().map(|s| DropState { dropped: s.dropped, ground_hd: s.ground_hd, arrival: s.arrival, start: s.dropped_at });
            let start = drop_start(state, item.dropped, item.ground_hd, item.arrival, now);
            let new_drop = start.is_some() && state.is_none_or(|st| st.start != start);
            let s = match kept {
                Some(mut s) => {
                    if s.table != table {
                        s.table = table;
                        s.entity = None;
                        s.reported = false;
                    }
                    s.destination = None;
                    s.ground_hd = item.ground_hd;
                    s.dropped = item.dropped;
                    s.arrival = item.arrival;
                    s.dropped_at = start;
                    if new_drop {
                        s.drop_pending = true;
                        s.origin_hd = item.origin_hd;
                    } else if start.is_none() {
                        s.drop_pending = false;
                        s.origin_hd = None;
                    }
                    s
                }
                None => Supplied {
                    code: item.code.to_owned(),
                    asset,
                    table,
                    ground_hd: item.ground_hd,
                    dropped: item.dropped,
                    arrival: item.arrival,
                    dropped_at: start,
                    drop_pending: start.is_some(),
                    origin_hd: if start.is_some() { item.origin_hd } else { None },
                    entity: None,
                    reported: false,
                    placed: None,
                    destination: None,
                    gleam_anchor: None,
                    in_flight: false,
                    gold_log: item.gold,
                },
            };
            next.insert(*key, s);
        }
        self.supplied = next;
    }

    /// Drops every item (act load). The loaded kinds stay shared.
    pub fn reset(&mut self) {
        self.supplied.clear();
    }

    /// Resolves the entity of every new key and loads at most [`LOADS_PER_FRAME`] new kinds from `source`.
    /// Returns the refusals new since each key's supply (unknown code, asset not installed or ambiguous, model refused).
    pub fn realize(&mut self, source: &mut dyn AssetSource) -> Vec<(u64, String)> {
        let mut out = Vec::new();
        // A pickup or act change can remove the last item of a kind before its worker
        // finishes. Drain completed jobs independently of the supplied keys so those
        // items cannot permanently occupy every worker slot.
        let mut loads = self.finish_kinds();
        let keys: Vec<u64> = self.supplied.keys().copied().collect();
        for key in keys {
            let (cached, id) = match self.supplied.get(&key) {
                None => continue,
                Some(s) if s.reported => continue,
                Some(Supplied { entity: Some(Ok(path)), .. }) if self.kinds.contains_key(path) => continue,
                Some(s) => (s.entity.clone(), (s.code.clone(), s.table, s.asset)),
            };
            let entity = match cached {
                Some(e) => e,
                None => match self.entities.get(&id).cloned() {
                    Some(e) => {
                        if let Some(s) = self.supplied.get_mut(&key) {
                            s.entity = Some(e.clone());
                        }
                        e
                    }
                    None if self.worker_source.is_some() => {
                        if let Some(why) = self.start_resolve(id)
                            && let Some(s) = self.supplied.get_mut(&key)
                            && !s.reported
                        {
                            s.entity = Some(Err(why.clone()));
                            s.reported = true;
                            out.push((key, why));
                        }
                        continue;
                    }
                    None => {
                        let e = self.resolve(&id.0, id.1, id.2, source);
                        self.entities.insert(id, e.clone());
                        if let Some(s) = self.supplied.get_mut(&key) {
                            s.entity = Some(e.clone());
                        }
                        e
                    }
                },
            };
            let refusal = match entity {
                Err(why) => Some(why),
                Ok(path) if self.kinds.contains_key(&path) => None,
                Ok(path) => match self.withheld.get(&path).cloned() {
                    Some(why) => Some(why),
                    // hitch-prewarm: the kind is on a worker; its items wait.
                    None if self.worker_source.is_some() => self.start_kind(&path),
                    None if loads >= LOADS_PER_FRAME => None,
                    None => {
                        loads += 1;
                        let _h = d2r_assets::hitch::span(format!("ground kind load {path}"));
                        let loaded = load_kind_with(&path, source, &mut self.poses, &mut self.tracks);
                        self.adopt(path, loaded)
                    }
                },
            };
            if let (Some(why), Some(s)) = (refusal, self.supplied.get_mut(&key))
                && !s.reported
            {
                s.reported = true;
                out.push((key, why));
            }
        }
        if loads > 0 {
            self.realized_any = true;
        }
        out
    }

    fn resolve(&mut self, code: &str, table: Option<&'static str>, pile: Option<&'static str>, source: &mut dyn AssetSource) -> Result<String, String> {
        let items = self.items_json.get_or_insert_with(|| Arc::new(read_items_json(source)));
        resolve_entity_with(items, code, table, pile, source)
    }

    /// The loaded kind (or its refusal) into the set; `Some(why)` for a refused kind.
    fn adopt(&mut self, path: String, (kind, drop_withheld): (Result<Kind, String>, Option<String>)) -> Option<String> {
        if let Some(why) = drop_withheld {
            self.drop_withheld.insert(path.clone(), why);
        }
        match kind {
            Ok(mut k) => {
                k.used = self.looks;
                // One line per loaded kind (GPU run evidence of NET.world-ground-items).
                eprintln!("ground kind {path}: loaded ({} pose rows, skinned Ground clip {:?})", k.app.models.raw20_vertex_streams().count(), k.app.connected_skin_duration);
                self.kinds.insert(path, k);
                None
            }
            Err(why) => {
                self.withheld.insert(path, why.clone());
                Some(why)
            }
        }
    }

    /// Takes the GPU side of the kinds without an item, but of the [`IDLE_KINDS_KEPT`] last used ones (none under
    /// memory pressure). Their textures leave only under memory pressure: a dropped item that decodes them again
    /// costs its frame about 10 ms. The caller drops the result off the frame thread.
    pub fn release_idle(&mut self, pressed: bool, uploads: &crate::views_ahead::AheadViews) -> Option<ReleasedItems> {
        let idle = self.idle(if pressed { 0 } else { IDLE_KINDS_KEPT }, |k| k.ring.is_some() || pressed && k.app.models.has_textures());
        if idle.is_empty() {
            return None;
        }
        let (mut models, mut rings, mut textures, mut mesh_bytes) = (vec![], vec![], vec![], 0);
        for path in &idle {
            let k = self.kinds.get_mut(path)?;
            mesh_bytes += k.app.models.mesh_bytes();
            if pressed {
                textures.extend(k.app.models.texture_ids());
            }
            models.push(k.app.models.take_gpu(pressed));
            rings.extend(k.ring.take());
            k.staged_ok = false;
        }
        let left = self.kinds.values().filter(|k| k.ring.is_some()).count();
        Some(ReleasedItems { models, rings, views: uploads.retire(&textures), mesh_bytes, left })
    }

    /// The kinds on the device (`resident`) without an item, oldest use first, without the last `keep`.
    fn idle(&mut self, keep: usize, resident: impl Fn(&Kind) -> bool) -> Vec<String> {
        self.idle_calls += 1;
        if self.idle_calls % IDLE_CHECK_CALLS != 0 {
            return vec![];
        }
        self.looks += 1;
        for s in self.supplied.values() {
            if let Some(Ok(path)) = &s.entity
                && let Some(k) = self.kinds.get_mut(path)
            {
                k.used = self.looks;
            }
        }
        let mut idle: Vec<_> = self.kinds.iter().filter(|(_, k)| k.used < self.looks && resident(k)).map(|(path, k)| (k.used, path.clone())).collect();
        idle.sort();
        idle.truncate(idle.len().saturating_sub(keep));
        idle.into_iter().map(|(_, path)| path).collect()
    }

    fn finish_kinds(&mut self) -> usize {
        let finished: Vec<_> = self.jobs.iter().filter(|(_, job)| job.is_finished()).map(|(path, _)| path.clone()).collect();
        let mut loaded_count = 0;
        for path in finished {
            let job = self.jobs.remove(&path).expect("finished job still present");
            let loaded = job.join().unwrap_or_else(|_| Loaded {
                kind: Err(format!("{path}: ground item kind worker panicked")),
                poses: BTreeMap::new(),
                tracks: BTreeMap::new(),
                drop_withheld: None,
            });
            for (k, v) in loaded.poses {
                self.poses.entry(k).or_insert(v);
            }
            for (k, v) in loaded.tracks {
                self.tracks.entry(k).or_insert(v);
            }
            if self.adopt(path, (loaded.kind, loaded.drop_withheld)).is_none() {
                loaded_count += 1;
            }
        }
        let finished_res: Vec<_> = self.resolve_jobs.iter().filter(|(_, job)| job.is_finished()).map(|(id, _)| id.clone()).collect();
        for id in finished_res {
            let job = self.resolve_jobs.remove(&id).expect("finished resolve job still present");
            let code = id.0.clone();
            let resolved = job.join().unwrap_or_else(|_| ResolvedLoaded {
                items_json: None,
                entity: Err(format!("{code}: ground item resolve worker panicked")),
                loaded: None,
            });
            if self.items_json.is_none()
                && let Some(items) = resolved.items_json
            {
                self.items_json = Some(items);
            }
            if let (Ok(path), Some(loaded)) = (&resolved.entity, resolved.loaded) {
                for (k, v) in loaded.poses {
                    self.poses.entry(k).or_insert(v);
                }
                for (k, v) in loaded.tracks {
                    self.tracks.entry(k).or_insert(v);
                }
                if !self.kinds.contains_key(path)
                    && !self.withheld.contains_key(path)
                    && self.adopt(path.clone(), (loaded.kind, loaded.drop_withheld)).is_none()
                {
                    loaded_count += 1;
                }
            }
            self.entities.insert(id, resolved.entity);
        }
        loaded_count
    }

    fn worker_slots_full(&self) -> bool {
        self.jobs.len() + self.resolve_jobs.len() >= AHEAD_JOBS
    }

    fn start_resolve(&mut self, id: EntityId) -> Option<String> {
        if self.worker_slots_full() || self.resolve_jobs.contains_key(&id) {
            return None;
        }
        let make = self.worker_source.clone()?;
        let known_paths: std::collections::BTreeSet<String> = self
            .kinds
            .keys()
            .chain(self.withheld.keys())
            .chain(self.jobs.keys())
            .cloned()
            .collect();
        let (items_cached, mut poses, mut tracks) = (self.items_json.clone(), self.poses.clone(), self.tracks.clone());
        let job_id = id.clone();
        let spawned = crate::host_jobs::Builder::new().name(format!("ground item {}", id.0)).spawn(move || {
            let _h = d2r_assets::hitch::span(format!("ground kind resolve {}", job_id.0));
            let Some(mut source) = make() else {
                return ResolvedLoaded {
                    items_json: None,
                    entity: Err(format!("{}: no worker asset source", job_id.0)),
                    loaded: None,
                };
            };
            let (items_out, items_ref) = match items_cached {
                Some(items) => (None, items),
                None => {
                    let loaded = Arc::new(read_items_json(&mut *source));
                    (Some(Arc::clone(&loaded)), loaded)
                }
            };
            let entity = resolve_entity_with(&items_ref, &job_id.0, job_id.1, job_id.2, &mut *source);
            let loaded = match &entity {
                Ok(path) if !known_paths.contains(path) => {
                    let _h = d2r_assets::hitch::span(format!("ground kind load {path}"));
                    let (kind, drop_withheld) = load_kind_with(path, &mut *source, &mut poses, &mut tracks);
                    Some(Loaded { kind, poses, tracks, drop_withheld })
                }
                _ => None,
            };
            ResolvedLoaded { items_json: items_out, entity, loaded }
        });
        match spawned {
            Ok(job) => {
                self.resolve_jobs.insert(id, job);
                None
            }
            Err(e) => {
                let why = format!("{}: ground item resolve worker: {e}", id.0);
                self.entities.insert(id, Err(why.clone()));
                Some(why)
            }
        }
    }

    /// Start at most one worker per kind. Only a spawn failure is reported immediately.
    fn start_kind(&mut self, path: &str) -> Option<String> {
        if self.worker_slots_full() || self.jobs.contains_key(path) {
            return None;
        }
        let make = self.worker_source.clone()?;
        let (entity, mut poses, mut tracks) = (path.to_owned(), self.poses.clone(), self.tracks.clone());
        let spawned = crate::host_jobs::Builder::new().name(format!("ground kind {path}")).spawn(move || {
            let _h = d2r_assets::hitch::span(format!("ground kind load {entity}"));
            let (kind, drop_withheld) = match make() {
                Some(mut source) => load_kind_with(&entity, &mut *source, &mut poses, &mut tracks),
                None => (Err(format!("{entity}: no worker asset source")), None),
            };
            Loaded { kind, poses, tracks, drop_withheld }
        });
        match spawned {
            Ok(job) => {
                self.jobs.insert(path.to_owned(), job);
                None
            }
            Err(e) => {
                let why = format!("{path}: ground item kind worker: {e}");
                self.withheld.insert(path.to_owned(), why.clone());
                Some(why)
            }
        }
    }

    /// This frame's matrix of every item of a loaded kind from the host floor (`WorldFrameHost::ground`) and the
    /// host clock. Call once per frame before the stage site; no floor means no matrix (not drawn, not pickable).
    pub fn resolve_ground(&mut self, ground: &dyn Fn(f32, f32) -> Option<f32>, now: Instant) {
        let gleam_settled = gleam_settled_on();
        for s in self.supplied.values_mut() {
            s.destination = None;
            s.placed = None;
            s.gleam_anchor = None;
            s.in_flight = false;
            let Some(Ok(entity)) = &s.entity else { continue };
            let Some(k) = self.kinds.get(entity) else { continue };
            if s.drop_pending {
                // Latch drop start to post-realize `now` when a fresh kind load happened
                // right before this frame (so multi-item chest bursts launch together at elapsed=0 instead of
                // skipping the launch frames), while preserving caller-injected synthetic clocks in unit tests.
                if s.dropped_at.is_none() || self.realized_any {
                    s.dropped_at = Some(now);
                }
                s.drop_pending = false;
            }
            let [x, z] = s.ground_hd;
            let Some(y) = ground(x, z).filter(|y| y.is_finite() && x.is_finite() && z.is_finite()) else { continue };
            let [x, y, z] = crate::unit_ray::feet([x, z], y); // An item is a unit; drawn on the unit ray
            let local = item_local(s.dropped_at, now, k.track.as_ref(), &k.app.tail, &k.app.local);
            if local.iter().all(|v| v.is_finite()) {
                let drop_dur = k.app.connected_skin_duration.or_else(|| k.track.as_ref().map(|t| t.duration));
                let elapsed = s.dropped_at.and_then(|start| now.checked_duration_since(start)).map(|d| d.as_secs_f32());
                let model = k.app.connected_skin_duration.map_or(0, |duration| {
                    elapsed
                        .and_then(|age| drop_sample(duration, DROP_STEPS, age))
                        .unwrap_or(DROP_STEPS)
                });
                let draw_pos = match (elapsed, drop_dur) {
                    (Some(age), Some(dur)) => {
                        let (origin, origin_y) = drop_origin(s.origin_hd, ground, drop_origin_ray_on());
                        drop_flight_ground(origin, [x, y, z], origin_y, age, dur)
                    }
                    _ => [x, y, z],
                };
                s.destination = Some([x, y, z]);
                s.placed = Some((at_ground(&local, draw_pos), draw_pos, model));
                let settled = match (elapsed, drop_dur) {
                    (Some(age), Some(dur)) => age >= dur,
                    _ => true,
                };
                s.in_flight = !settled;
                if !gleam_settled {
                    s.gleam_anchor = Some([x, y, z]);
                } else if settled {
                    let [cx, cz] = k.app.settled_center_xz;
                    s.gleam_anchor = Some([x + cx, y, z + cz]);
                }
                // Which pile entity a gold amount draws, once per item (GPU run evidence).
                if let Some(amount) = s.gold_log.take() {
                    eprintln!("gold ground: amount {amount} asset {} entity {entity} placed at [{x:.1}, {y:.1}, {z:.1}]", s.asset.unwrap_or("-"));
                }
            }
        }
        self.realized_any = false;
    }

    /// This frame's gleam anchor of every settled ground item (after
    /// [`Self::resolve_ground`]). Centred on the settled mesh XZ AABB and withheld while the drop clip is in
    /// flight so sparkles begin right after landing (`D2R_ITEM_GLEAM_SETTLED=0` restores unit-root + immediate).
    pub fn placed_points(&self) -> Vec<(u64, [f32; 3])> {
        self.supplied.iter().filter_map(|(&key, s)| s.gleam_anchor.map(|p| (key, p))).collect()
    }

    /// Includes pending and airborne items, but excludes pickups and previous sessions.
    pub fn has_ground_item(&self, key: u64) -> bool {
        self.supplied.contains_key(&key)
    }

    /// Floor anchor for an arrival, including during flight. Use the same moving
    /// position and conservative visibility test as staging, before draws are known.
    pub fn destination_item(&self, key: u64) -> Option<(u64, [f32; 3])> {
        let s = self.supplied.get(&key)?;
        let (_, moving, _) = s.placed?;
        let [x, y, z] = s.destination?;
        let k = self.kinds.get(s.entity.as_ref()?.as_ref().ok()?)?;
        if self.view.is_some_and(|v| !v.sees(moving, VIEW_MARGIN * k.app.half_extent)) {
            return None;
        }
        let [cx, cz] = k.app.settled_center_xz;
        Some((s.arrival, [x + cx, y, z + cz]))
    }

    /// Settled mesh centre and arrival revision, independent of gleam diagnostics.
    pub fn landed_item(&self, key: u64) -> Option<(u64, [f32; 3])> {
        let s = self.supplied.get(&key)?;
        if s.in_flight || s.drop_pending {
            return None;
        }
        let (_, [x, y, z], _) = s.placed?;
        let [cx, cz] = self.kinds.get(s.entity.as_ref()?.as_ref().ok()?)?.app.settled_center_xz;
        Some((s.arrival, [x + cx, y, z + cz]))
    }

    /// Clip phase from resolve_ground, independent of gleam settings and pose quantization.
    pub fn flights(&self) -> Vec<(u64, u64)> {
        self.supplied.iter().filter_map(|(&key, s)| s.in_flight.then_some((key, s.arrival))).collect()
    }

    /// Kinds withheld (entity path, reason) and codes without an entity (code, reason).
    pub fn withheld(&self) -> Vec<(String, String)> {
        let codes = self.entities.iter().filter_map(|((code, _, _), e)| e.as_ref().err().map(|why| (code.clone(), why.clone())));
        self.withheld.iter().map(|(k, v)| (k.clone(), v.clone())).chain(codes).collect()
    }

    /// Kinds drawn settled only because their drop clip did not sample (entity path, reason).
    pub fn drop_withheld(&self) -> Vec<(String, String)> {
        self.drop_withheld.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Last stage error of each kind that has one (entity path, error).
    pub fn stage_errors(&self) -> Vec<(String, String)> {
        self.kinds.iter().filter_map(|(p, k)| k.last_error.clone().map(|e| (p.clone(), e))).collect()
    }

    /// Screen rectangles of the items drawn this frame that overlap the output, by supplier key (begin site camera).
    pub fn drawn_bounds(&self, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
        self.vp.as_ref().map_or_else(Vec::new, |vp| self.drawn_bounds_at(vp, size))
    }

    /// [`Self::drawn_bounds`] under an explicit view x projection.
    pub fn drawn_bounds_at(&self, vp: &M4, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
        self.kinds
            .values()
            .filter(|k| k.staged_ok)
            .flat_map(|k| drawn_objects(&k.app.models, &k.worlds, &k.owners, vp, size))
            .filter(|d| on_screen(d.screen, size))
            .map(|d| (d.key, d.screen))
            .collect()
    }

    /// Clip-space depth `w` of the nearest drawn triangle of `key` under `pixel` this frame, if any.
    pub fn hit(&self, key: u64, size: [f32; 2], pixel: [i32; 2]) -> Option<f32> {
        let vp = self.vp.as_ref()?;
        let Some(Ok(entity)) = &self.supplied.get(&key)?.entity else { return None };
        let k = self.kinds.get(entity).filter(|k| k.staged_ok)?;
        object_hit(&k.app.models, &k.worlds, &k.owners, key, vp, size, pixel)
    }
}

impl WorldActors for GroundItemActors {
    fn name(&self) -> &'static str {
        "ground_items"
    }

    fn begin(&mut self, view: &M4, projection: &M4) {
        self.vp = Some(mul(view, projection));
        self.view = Some(View::new(view, projection));
        for k in self.kinds.values_mut() {
            k.staged_ok = false;
            k.worlds.clear();
            k.owners.clear();
        }
    }

    fn stage(&mut self, s: &StageInputs<'_>) {
        self.frame += 1;
        if self.supplied.is_empty() {
            return;
        }
        let (frame, ring_windows, view) = (self.frame, self.ring_windows, self.view);
        for (entity, k) in self.kinds.iter_mut() {
            let h = VIEW_MARGIN * k.app.half_extent;
            let instances = self.supplied.iter().filter_map(|(key, it)| match (&it.entity, it.placed) {
                (Some(Ok(e)), Some((world, pos, model))) if e == entity => Some((*key, world, pos, model)),
                _ => None,
            });
            let (worlds, owners) = stage_pose_list(instances, k.app.count, &|p| view.is_none_or(|v| v.sees(p, h)));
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
            let Some(ring) = k.ring.as_mut() else { continue };
            ring.begin_frame(frame);
            self.shared_frame.clear_keep_cap();
            let staged = k.app.models.stage_terrain_with_shared(
                s.device,
                s.queue,
                s.pipeline,
                ring,
                s.bank,
                s.windows,
                s.terrain,
                &k.worlds,
                1,
                &mut self.shared_frame,
                &mut self.sb_scratch,
                true,
                None,
            );
            ring.flush(s.queue);
            match staged {
                Ok(()) => {
                    k.staged_ok = true;
                    let drawn = k.app.models.drawn_last_frame;
                    if drawn != k.worlds.len() {
                        // An item is drawn whole or not at all (ground_item::scene rule).
                        k.app.models.retain_complete_instances(drawn / k.app.count.max(1));
                    }
                }
                Err(e) => k.last_error = Some(e.to_string()),
            }
        }
    }

    fn record_props(&self, pass: &mut wgpu::RenderPass<'_>) {
        for k in self.kinds.values().filter(|k| k.staged_ok && !k.worlds.is_empty()) {
            k.app.models.record(pass);
        }
    }

    fn encode_weighted(&mut self, _encoder: &mut wgpu::CommandEncoder, _t: &WeightedTargets<'_>) -> Result<usize, String> {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    //! Authored fixtures only (a two-entry items.json, stub entities, a hand-made cog track); no installed file or GPU.
    use super::*;
    use d2r_assets::source::AssetBytes;
    use std::time::Duration;

    const ID4: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

    /// An in-memory source that counts reads by path.
    #[derive(Default)]
    struct Fixture {
        files: BTreeMap<String, Vec<u8>>,
        reads: BTreeMap<String, usize>,
    }
    impl AssetSource for Fixture {
        fn read(&mut self, path: &str) -> d2r_assets::Result<AssetBytes> {
            *self.reads.entry(path.to_owned()).or_default() += 1;
            match self.files.get(path) {
                Some(b) => Ok(AssetBytes::new(path.to_owned(), b.clone())),
                None => Err(d2r_assets::Error(format!("{path}: not in the fixture"))),
            }
        }
    }

    fn fixture() -> Fixture {
        let mut f = Fixture::default();
        let items = br#"[{"gpb":{"asset":"gem/perfect_saphire"}},{"ssd":{"asset":"sword/short_sword"}},{"two":{"asset":"both/item"}},{"gpb":{"asset":"gem/second"}}]"#;
        f.files.insert(ITEMS_JSON.into(), items.to_vec());
        // Installed but not a loadable entity: the kind is refused by the loader, so it stays absent.
        f.files.insert("data/hd/items/misc/gem/perfect_saphire.json".into(), b"{}".to_vec());
        f.files.insert("data/hd/items/weapon/both/item.json".into(), b"{}".to_vec());
        f.files.insert("data/hd/items/armor/both/item.json".into(), b"{}".to_vec());
        f
    }

    fn input(code: &str, x: f32) -> GroundItemInput<'_> {
        GroundItemInput { code, table: None, ground_hd: [x, 0.], dropped: false, arrival: 0, gold: None, origin_hd: None }
    }

    #[test]
    fn supplier_keys_match_the_client_rule() {
        assert_eq!(ground_key(0, 7), Some(7));
        assert_eq!(ground_key(3, 0x1234), Some((3 << 32) | 0x1234));
        assert_eq!(ground_key(1 << 30, 1), None);
        assert!(ground_key((1 << 30) - 1, u32::MAX).unwrap() < 1 << 62);
        assert_ne!(ground_key(1, 9), ground_key(2, 9), "a reused id is a new key");
    }

    #[test]
    fn codes_map_to_one_installed_entity_or_stay_absent() {
        let f = fixture();
        let items: Value = serde_json::from_slice(&f.files[ITEMS_JSON]).unwrap();
        assert_eq!(item_asset(&items, "gpb"), Some("gem/perfect_saphire"), "first entry wins");
        assert_eq!(item_asset(&items, "zzz"), None);
        let mut installed = |p: &str| f.files.contains_key(p);
        assert_eq!(entity_path("gem/perfect_saphire", &ITEM_DIRS, &mut installed).as_deref(), Ok("data/hd/items/misc/gem/perfect_saphire.json"));
        assert_eq!(entity_path("gem/perfect_saphire", &[table_dir(ItemTable::Misc)], &mut installed).as_deref(), Ok("data/hd/items/misc/gem/perfect_saphire.json"));
        assert!(entity_path("gem/perfect_saphire", &[table_dir(ItemTable::Weapons)], &mut installed).is_err(), "the catalog table decides");
        assert!(entity_path("sword/short_sword", &ITEM_DIRS, &mut installed).unwrap_err().contains("no installed"));
        assert!(entity_path("both/item", &ITEM_DIRS, &mut installed).unwrap_err().contains("several"));
        assert_eq!(entity_path("both/item", &[table_dir(ItemTable::Armor)], &mut installed).as_deref(), Ok("data/hd/items/armor/both/item.json"));
        for bad in ["", "../x", "a//b", "a\\b", "/abs", "a/./b"] {
            assert!(entity_path(bad, &ITEM_DIRS, &mut |_| true).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_drop_clip_plays_from_its_start_then_the_settled_pose_holds() {
        let at = |y: f32| {
            let mut m = ID4;
            m[13] = y;
            m
        };
        let track = DropTrack { duration: 1., samples: vec![at(0.), at(5.), at(10.)] };
        let mut tail = ID4;
        tail[12] = 2.;
        let local = |e: f32| drop_local(&track, &tail, e).map(|m| [m[12], m[13]]);
        assert_eq!(local(0.), Some([2., 0.]), "first sample at the drop");
        assert_eq!(local(0.5), Some([2., 5.]), "nearest sample");
        assert_eq!(local(0.8), Some([2., 10.]));
        assert_eq!(local(1.), None, "clip over: settled");
        assert_eq!(local(-0.1), None);
        assert_eq!(local(f32::NAN), None);
        assert_eq!(drop_local(&DropTrack { duration: 1., samples: vec![at(1.)] }, &tail, 0.2), None, "one sample: settled");
        let w = at_ground(&tail, [10., 3., 20.]);
        assert_eq!([w[12], w[13], w[14]], [12., 3., 20.]);
    }

    #[test]
    fn only_visible_placed_items_are_staged_whole() {
        let a = at_ground(&ID4, [1., 0., 0.]);
        let b = at_ground(&ID4, [50., 0., 0.]);
        let (worlds, owners) = stage_list([(5u64, a, [1., 0., 0.]), (9u64, b, [50., 0., 0.])], 2, &|p| p[0] < 10.);
        assert_eq!(owners, [5, 5], "off-view item left out, one entry per part");
        assert_eq!(worlds, [(0, a), (1, a)]);
        assert!(stage_list([(5u64, a, [1., 0., 0.])], 0, &|_| true).0.is_empty(), "no parts: nothing");
        // The camera rule the stage uses (map_view).
        let p: M4 = [0.1, 0., 0., 0., 0., 0.1, 0., 0., 0., 0., 0.01, 0., 0., 0., 0., 1.];
        let view = View::new(&ID4, &p);
        assert!(view.sees([0., 0., 50.], 1.));
        assert!(!view.sees([30., 0., 50.], 1.));
    }

    #[test]
    fn sync_follows_the_confirmed_list_and_unresolved_kinds_stay_absent() {
        let t0 = Instant::now();
        let mut set = GroundItemActors::new(RING_WINDOWS);
        let mut src = fixture();
        let (k1, k1_reused, k2, k3, k4) = ((1u64 << 32) | 9, (2u64 << 32) | 9, (1u64 << 32) | 10, (1u64 << 32) | 11, (1u64 << 32) | 12);
        let mut dropped = input("gpb", 0.);
        dropped.dropped = true;
        set.sync(&[(k1, dropped), (k2, input("zzz", 1.)), (k3, input("ssd", 2.)), (k4, input("two", 3.)), (1u64 << 62, input("gpb", 4.))], t0);
        assert_eq!(set.supplied.keys().copied().collect::<Vec<_>>(), [k1, k2, k3, k4], "external-range key ignored");
        assert_eq!(set.supplied[&k1].dropped_at, Some(t0));
        let refused: BTreeMap<u64, String> = set.realize(&mut src).into_iter().collect();
        assert_eq!(refused.keys().copied().collect::<Vec<_>>(), [k1, k2, k3, k4], "loader refusal, unknown code, not installed, ambiguous");
        assert!(refused[&k2].contains("not in"));
        assert!(refused[&k3].contains("no installed"));
        assert!(refused[&k4].contains("several"));
        assert!(refused[&k1].contains("perfect_saphire"), "{}", refused[&k1]);
        assert!(set.kinds.is_empty(), "nothing loaded: nothing drawn");
        assert_eq!(set.realize(&mut src), Vec::<(u64, String)>::new(), "each refusal once per key");
        // Same list again: no restamp; a reused id arrives as removal of the old key and supply of a new key.
        set.sync(&[(k1, dropped)], t0 + Duration::from_secs(5));
        assert_eq!(set.supplied[&k1].dropped_at, Some(t0), "a resupplied key keeps its clip start");
        let reads = src.reads.get("data/hd/items/misc/gem/perfect_saphire.json").copied();
        set.sync(&[(k1_reused, input("gpb", 0.))], t0);
        assert_eq!(set.supplied.keys().copied().collect::<Vec<_>>(), [k1_reused]);
        let refused = set.realize(&mut src);
        assert_eq!(refused.iter().map(|r| r.0).collect::<Vec<_>>(), [k1_reused], "the new key reports its own refusal");
        assert_eq!(src.reads.get("data/hd/items/misc/gem/perfect_saphire.json").copied(), reads, "the withheld kind is not read again");
        assert_eq!(src.reads[ITEMS_JSON], 1, "items.json read once");
        // No kind: no matrix, no stage list, no boxes, whatever the camera.
        set.resolve_ground(&|_, _| Some(0.), t0);
        assert!(set.supplied.values().all(|s| s.placed.is_none()));
        WorldActors::begin(&mut set, &ID4, &ID4);
        assert!(set.drawn_bounds([1920., 1080.]).is_empty());
        assert!(bounds_host(Some(&set), &ID4, [1920., 1080.]).is_empty());
        assert!(bounds_host(None, &ID4, [1920., 1080.]).is_empty());
        assert_eq!(set.hit(k1_reused, [1920., 1080.], [960, 540]), None);
        assert!(set.withheld().iter().any(|(code, _)| code == "zzz"));
        set.sync(&[], t0);
        assert!(set.supplied.is_empty(), "an empty list removes every item");
        sync_host(None, &[(k1, dropped)]);
    }

    /// Ground-item lifecycle (d2r-client `ground_pick::tests::renderer_inputs_follow_the_item_lifecycle_and_
    /// keep_one_key`) as the inputs `feed_ground_items` makes of each step: `table` = `GroundItemView::table`,
    /// `dropped` = `fresh_drop()`. Poses go through the same `item_local` the frame uses (authored clip: 1 s, cog y
    /// 0 / 5 / 10; settled y -1).
    #[test]
    fn existing_and_new_drops_follow_the_item_lifecycle_and_id_reuse_clears_state() {
        let t0 = Instant::now();
        let s = |secs: f32| t0 + Duration::from_secs_f32(secs);
        let at = |y: f32| {
            let mut m = ID4;
            m[13] = y;
            m
        };
        let track = DropTrack { duration: 1., samples: vec![at(0.), at(5.), at(10.)] };
        let settled = at(-1.);
        let pose = |set: &GroundItemActors, key: u64, now: Instant| item_local(set.supplied[&key].dropped_at, now, Some(&track), &ID4, &settled)[13];
        let item = |code, table, x: f32, dropped| GroundItemInput { code, table, ground_hd: [x, 0.], dropped, arrival: 0, gold: None, origin_hd: None };
        let (hax, cap, unknown) = (ground_key(1, 40).unwrap(), ground_key(1, 41).unwrap(), ground_key(1, 42).unwrap());
        let mut set = GroundItemActors::new(RING_WINDOWS);
        let mut src = fixture();

        // Initial assignment: OnGround (at rest, Weapons), AddToGround (fresh, Armor), an unknown base (no table).
        let first = [(hax, item("two", Some(ItemTable::Weapons), 1., false)), (cap, item("two", Some(ItemTable::Armor), 2., true)), (unknown, item("zzz", None, 3., false))];
        set.sync(&first, s(0.));
        assert_eq!(set.supplied[&hax].dropped_at, None, "an item already on the ground is settled at once");
        assert_eq!(pose(&set, hax, s(0.)), -1.);
        assert_eq!(set.supplied[&cap].dropped_at, Some(s(0.)), "a fresh drop starts its clip");
        assert_eq!(pose(&set, cap, s(0.)), 0., "from the clip start");
        // Two frames: one new kind loads per frame (the loader refuses the stub entities).
        let mut refused: BTreeMap<u64, String> = set.realize(&mut src).into_iter().collect();
        refused.extend(set.realize(&mut src));
        assert!(refused[&hax].contains("weapon/both/item"), "the known table picks the folder: {}", refused[&hax]);
        assert!(refused[&cap].contains("armor/both/item"), "{}", refused[&cap]);
        assert!(refused.values().all(|why| !why.contains("several")), "no ambiguity with a known table");
        assert!(refused[&unknown].contains("not in"));

        // The same list later: the persistent fresh flag never restarts the clip; the clip ends in the settled pose.
        set.sync(&first, s(0.5));
        assert_eq!(set.supplied[&cap].dropped_at, Some(s(0.)));
        assert_eq!((pose(&set, cap, s(0.5)), pose(&set, hax, s(0.5))), (5., -1.));
        set.sync(&first, s(1.));
        assert_eq!(pose(&set, cap, s(1.)), -1., "clip over: settled");

        // New drop: GroundToCursor takes the item off the list, DropToGround elsewhere keeps the key and is fresh again.
        set.sync(&[first[0], first[2]], s(2.));
        assert!(!set.supplied.contains_key(&cap), "on the cursor: removed");
        set.sync(&[first[0], (cap, item("two", Some(ItemTable::Armor), 5., true)), first[2]], s(3.));
        assert_eq!(set.supplied[&cap].dropped_at, Some(s(3.)));
        assert_eq!(pose(&set, cap, s(3.)), 0.);

        // Movement: an OnGround resend at a new place keeps the key, at rest (a running clip is settled too).
        set.sync(&[first[0], (cap, item("two", Some(ItemTable::Armor), 8., false)), first[2]], s(3.5));
        assert_eq!((set.supplied[&cap].dropped_at, set.supplied[&cap].ground_hd), (None, [8., 0.]));
        assert_eq!(pose(&set, cap, s(3.5)), -1.);
        let cap_rest = (cap, item("two", Some(ItemTable::Armor), 8., false));

        // Picked up and dropped again between two frames (the key never left the list): the action turns fresh, or a
        // fresh item shows at another place: the clip starts again. Fresh at the same place keeps its start.
        set.sync(&[(hax, item("two", Some(ItemTable::Weapons), 6., true)), cap_rest, first[2]], s(4.));
        assert_eq!(set.supplied[&hax].dropped_at, Some(s(4.)), "at rest -> fresh");
        set.sync(&[(hax, item("two", Some(ItemTable::Weapons), 6., true)), cap_rest, first[2]], s(4.2));
        assert_eq!(set.supplied[&hax].dropped_at, Some(s(4.)), "fresh, same place: kept");
        set.sync(&[(hax, item("two", Some(ItemTable::Weapons), 7., true)), cap_rest, first[2]], s(4.5));
        assert_eq!(set.supplied[&hax].dropped_at, Some(s(4.5)), "fresh at another place");
        assert_eq!(pose(&set, hax, s(5.)), 5.);

        // The table becoming unknown on a kept key resolves the entity again, the clip keeps going.
        set.realize(&mut src);
        set.sync(&[(hax, item("two", None, 7., true)), cap_rest, first[2]], s(4.6));
        assert_eq!((set.supplied[&hax].dropped_at, set.supplied[&hax].entity.clone(), set.supplied[&hax].reported), (Some(s(4.5)), None, false));
        assert!(set.realize(&mut src).iter().any(|(k, why)| *k == hax && why.contains("several")), "without a table: ambiguous, absent");

        // Id reuse: the old key leaves, the id comes back with a later spawn, another base and the Armor table. Nothing
        // of the old key carries over.
        set.sync(&[cap_rest, first[2]], s(6.));
        let reused = ground_key(2, 40).unwrap();
        set.sync(&[cap_rest, first[2], (reused, item("ssd", Some(ItemTable::Armor), 7., true))], s(7.));
        assert_eq!(set.supplied.keys().copied().collect::<Vec<_>>(), [cap, unknown, reused], "the old key is gone");
        let r = &set.supplied[&reused];
        assert_eq!((r.code.as_str(), r.table, r.dropped_at, r.entity.clone(), r.reported, r.placed), ("ssd", Some("armor"), Some(s(7.)), None, false, None));
        assert_eq!(pose(&set, reused, s(7.)), 0., "a new key's own clip from its start");
        assert!(set.realize(&mut src).iter().any(|(k, why)| *k == reused && why.contains("no installed")), "its own refusal");

        // A code change on a kept key is another item too: a fresh one starts its clip now.
        set.sync(&[(cap, item("gpb", Some(ItemTable::Misc), 8., true)), first[2], (reused, item("ssd", Some(ItemTable::Armor), 7., true))], s(8.));
        assert_eq!((set.supplied[&cap].dropped_at, set.supplied[&cap].entity.clone()), (Some(s(8.)), None));

        // The rule itself.
        let kept = |dropped: bool, x: f32| Some(DropState { dropped, ground_hd: [x, 0.], arrival: 0, start: dropped.then_some(t0) });
        assert_eq!(drop_start(None, true, [0., 0.], 0, s(1.)), Some(s(1.)));
        assert_eq!(drop_start(None, false, [0., 0.], 0, s(1.)), None);
        assert_eq!(drop_start(kept(true, 0.), true, [0., 0.], 0, s(1.)), Some(t0));
        assert_eq!(drop_start(kept(true, 0.), true, [1., 0.], 0, s(1.)), Some(s(1.)));
        assert_eq!(drop_start(kept(false, 0.), true, [0., 0.], 0, s(1.)), Some(s(1.)));
        assert_eq!(drop_start(kept(true, 0.), false, [0., 0.], 0, s(1.)), None);
        assert_eq!(drop_start(kept(true, 0.), true, [0., 0.], 1, s(1.)), Some(s(1.)), "same place, new arrival");
        assert_eq!(drop_start(kept(true, 0.), false, [0., 0.], 1, s(1.)), None, "an at-rest item ignores arrival");
        assert_eq!(item_local(Some(t0), s(0.5), None, &ID4, &settled), settled, "no sampled clip: settled");
    }

    #[test]
    fn custom_missing_hd_asset_falls_back_to_installed_category_entity() {
        let mut src = fixture();
        src.files.insert(
            ITEMS_JSON.into(),
            br#"[{"c01":{"asset":"custom/orb_01"}},{"w01":{"asset":"custom/blade_01"}},{"a01":{"asset":"custom/helm_01"}},{"gld":{"asset":"gold/gold"}}]"#.to_vec(),
        );
        src.files.insert("data/hd/items/misc/charm/charm_small.json".into(), b"{}".to_vec());
        src.files.insert("data/hd/items/weapon/sword/short_sword.json".into(), b"{}".to_vec());
        src.files.insert("data/hd/items/armor/helmet/cap_hat.json".into(), b"{}".to_vec());
        let mut set = GroundItemActors::new(RING_WINDOWS);
        assert_eq!(
            set.resolve("c01", Some("misc"), None, &mut src).as_deref(),
            Ok("data/hd/items/misc/charm/charm_small.json")
        );
        assert_eq!(
            set.resolve("unlisted", Some("misc"), None, &mut src).as_deref(),
            Ok("data/hd/items/misc/charm/charm_small.json")
        );
        assert_eq!(
            set.resolve("w01", Some("weapon"), None, &mut src).as_deref(),
            Ok("data/hd/items/weapon/sword/short_sword.json")
        );
        assert_eq!(
            set.resolve("a01", Some("armor"), None, &mut src).as_deref(),
            Ok("data/hd/items/armor/helmet/cap_hat.json")
        );
        assert!(set.resolve("gld", Some("misc"), None, &mut src).is_err(), "gold without amount stays withheld");
    }

    /// The same-place re-drop between two host frames (module notes, "Arrival revision"): GroundToCursor and
    /// DropToGround on the same subtile both land before the next list, so key, code, place and the fresh flag all
    /// match the last list; only the producer's arrival revision changed. Authored clip and revisions, as above.
    #[test]
    fn a_same_place_re_drop_between_two_frames_restarts_the_clip_by_its_arrival() {
        let t0 = Instant::now();
        let s = |secs: f32| t0 + Duration::from_secs_f32(secs);
        let at = |y: f32| {
            let mut m = ID4;
            m[13] = y;
            m
        };
        let track = DropTrack { duration: 1., samples: vec![at(0.), at(5.), at(10.)] };
        let settled = at(-1.);
        let pose = |set: &GroundItemActors, key: u64, now: Instant| item_local(set.supplied[&key].dropped_at, now, Some(&track), &ID4, &settled)[13];
        let item = |x: f32, dropped, arrival| GroundItemInput { code: "gpb", table: Some(ItemTable::Misc), ground_hd: [x, 0.], dropped, arrival, gold: None, origin_hd: None };
        let (gem, other) = (ground_key(1, 50).unwrap(), ground_key(1, 51).unwrap());
        let mut set = GroundItemActors::new(RING_WINDOWS);

        // A fresh drop (arrival 7) and another item at rest.
        set.sync(&[(gem, item(4., true, 7)), (other, item(9., false, 3))], s(0.));
        assert_eq!(set.supplied[&gem].dropped_at, Some(s(0.)));
        // The same list: kept, mid-clip.
        set.sync(&[(gem, item(4., true, 7)), (other, item(9., false, 3))], s(0.5));
        assert_eq!((set.supplied[&gem].dropped_at, pose(&set, gem, s(0.5))), (Some(s(0.)), 5.));

        // Picked up and dropped on the same subtile between two frames: only the arrival changed. The clip starts again.
        set.sync(&[(gem, item(4., true, 8)), (other, item(9., false, 3))], s(0.6));
        assert_eq!(set.supplied[&gem].dropped_at, Some(s(0.6)), "same key, place and flag, new arrival: restart");
        assert_eq!(pose(&set, gem, s(0.6)), 0., "from the clip start");
        assert_eq!(set.supplied[&other].dropped_at, None, "the at-rest item is untouched");
        // The new arrival then persists like the flag: no further restart, and the clip ends settled.
        set.sync(&[(gem, item(4., true, 8)), (other, item(9., false, 3))], s(1.1));
        assert_eq!(set.supplied[&gem].dropped_at, Some(s(0.6)));
        set.sync(&[(gem, item(4., true, 8)), (other, item(9., false, 3))], s(1.7));
        assert_eq!(pose(&set, gem, s(1.7)), -1., "clip over: settled");

        // A same-place re-drop after the clip ended plays it again; an at-rest resend with a new arrival does not.
        set.sync(&[(gem, item(4., true, 9)), (other, item(9., false, 4))], s(2.));
        assert_eq!((set.supplied[&gem].dropped_at, set.supplied[&other].dropped_at), (Some(s(2.)), None));
        // A producer without the revision (one constant) keeps the earlier rule: the same-place re-drop is not seen.
        set.sync(&[(gem, item(4., true, 0)), (other, item(9., false, 0))], s(2.2));
        assert_eq!(set.supplied[&gem].dropped_at, Some(s(2.2)), "9 -> 0 is a change too");
        set.sync(&[(gem, item(4., true, 0)), (other, item(9., false, 0))], s(2.4));
        assert_eq!(set.supplied[&gem].dropped_at, Some(s(2.2)), "a constant never restarts by itself");

        // A re-drop that left the list for a frame is a new entry anyway; its revision does not matter.
        set.sync(&[(other, item(9., false, 0))], s(3.));
        set.sync(&[(gem, item(4., true, 0)), (other, item(9., false, 0))], s(3.1));
        assert_eq!(set.supplied[&gem].dropped_at, Some(s(3.1)));
    }

    /// `gld` maps to `gold/gold` (no installed entity); a decoded amount picks one of the four
    /// pile entities (`gold_ground`), each with its own rig and Ground-mode drop clip; an unknown amount stays
    /// absent with its reason.
    #[test]
    #[ignore = "reads the installed original gold pile assets"]
    fn installed_wire_gold_piles_load_their_size_entity() {
        use d2r_assets::source::ExtractedFolder;

        d2r_assets::gamefiles::require();
        let mut source = ExtractedFolder::new(".").unwrap();
        let mut set = GroundItemActors::new(RING_WINDOWS);
        let gold = |x: f32, gold| GroundItemInput { code: "gld", table: Some(ItemTable::Misc), ground_hd: [x, 0.], dropped: true, arrival: 1, gold, origin_hd: None };
        let list = [(1, gold(1., Some(42))), (2, gold(2., Some(250))), (3, gold(3., Some(1200))), (4, gold(4., Some(5000))), (5, gold(5., None))];
        set.sync(&list, Instant::now());
        let mut refused = Vec::new();
        for _ in 0..6 {
            refused.extend(set.realize(&mut source));
        }
        assert_eq!(refused.iter().map(|r| r.0).collect::<Vec<_>>(), [5], "{refused:?}");
        assert!(refused[0].1.contains("gold/gold"), "{refused:?}");
        for (key, size) in [(1, "small"), (2, "medium"), (3, "large"), (4, "xlarge")] {
            let path = match &set.supplied[&key].entity { Some(Ok(path)) => path.clone(), e => panic!("{size}: {e:?}") };
            assert_eq!(path, format!("data/hd/items/misc/gold/gold_{size}.json"));
            let app = &set.kinds[&path].app;
            assert!(app.connected_skin_duration.is_some_and(|d| d > 0.), "{size}: no skinned drop clip");
            let streams: Vec<_> = app.models.raw20_vertex_streams().collect();
            assert_eq!(streams.len(), DROP_STEPS + 1, "{size}: one skinned pose per drop step");
            assert_ne!(streams[0], streams[DROP_STEPS], "{size}: the flip clip moves the coins");
        }
        assert!(set.drop_withheld().is_empty(), "{:?}", set.drop_withheld());
        // The same key with another pile asset is another item.
        set.sync(&[(1, gold(1., Some(100)))], Instant::now());
        assert_eq!(set.supplied[&1].asset, Some("gold/gold_medium"));
        assert_eq!(set.supplied[&1].entity, None);
    }

    #[test]
    fn worker_kinds_refuse_like_the_frame_thread() {
        let t0 = Instant::now();
        let mut set = GroundItemActors::new(RING_WINDOWS);
        set.worker_source = Some(Arc::new(|| Some(Box::new(fixture()) as Box<dyn AssetSource + Send>)));
        let mut src = fixture();
        let (k1, k2) = ((1u64 << 32) | 9, (1u64 << 32) | 10);
        set.sync(&[(k1, input("gpb", 0.)), (k2, input("zzz", 1.))], t0);
        let mut refused: BTreeMap<u64, String> = BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while refused.len() < 2 && Instant::now() < deadline {
            refused.extend(set.realize(&mut src));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(refused[&k2].contains("not in"), "{refused:?}");
        assert!(refused[&k1].contains("perfect_saphire"), "{refused:?}");
        assert!(set.jobs.is_empty() && set.resolve_jobs.is_empty(), "the workers were adopted");
        assert!(set.kinds.is_empty());
        assert!(src.reads.is_empty(), "the frame thread reads nothing when a worker source is set: {:?}", src.reads);
        assert_eq!(set.realize(&mut src), Vec::<(u64, String)>::new(), "each refusal once per key");
    }

    #[test]
    fn pickup_before_worker_completion_releases_the_slot() {
        let mut set = GroundItemActors::new(RING_WINDOWS);
        set.worker_source = Some(Arc::new(|| Some(Box::new(fixture()) as Box<dyn AssetSource + Send>)));
        let mut src = fixture();
        set.sync(&[(1, input("gpb", 0.))], Instant::now());
        assert!(set.realize(&mut src).is_empty());
        assert_eq!(set.resolve_jobs.len(), 1);
        set.sync(&[], Instant::now());
        let deadline = Instant::now() + Duration::from_secs(20);
        while (!set.jobs.is_empty() || !set.resolve_jobs.is_empty()) && Instant::now() < deadline {
            assert!(set.realize(&mut src).is_empty(), "no refusal for a vanished key");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(set.jobs.is_empty() && set.resolve_jobs.is_empty());
        assert_eq!(set.withheld.len(), 1);
        assert!(src.reads.is_empty(), "frame thread never touched storage: {:?}", src.reads);
        set.sync(&[(2, input("gpb", 0.))], Instant::now());
        assert_eq!(set.realize(&mut src)[0].0, 2, "cached refusal for the new key");
    }

    /// Installed kinds: an item on the ground keeps its kind on the device, idle kinds leave oldest first.
    #[test]
    fn idle_item_kinds_leave_oldest_first() {
        use d2r_assets::source::ExtractedFolder;
        d2r_assets::gamefiles::require();
        let mut set = GroundItemActors::new(RING_WINDOWS);
        let mut src = ExtractedFolder::new(".").unwrap();
        let mut place = |set: &mut GroundItemActors, codes: &[&'static str]| {
            let list: Vec<_> = codes.iter().enumerate().map(|(i, &code)| (i as u64 + 1, input(code, 0.))).collect();
            set.sync(&list, Instant::now());
            assert_eq!(set.realize(&mut src), Vec::<(u64, String)>::new());
        };
        let look = |set: &mut GroundItemActors, keep: usize| {
            set.idle_calls = IDLE_CHECK_CALLS - 1;
            set.idle(keep, |_| true)
        };
        place(&mut set, &["ssd"]);
        assert!(look(&mut set, 0).is_empty(), "its item lies on the ground");
        place(&mut set, &["cap", "gpb"]);
        assert!(look(&mut set, 1).is_empty(), "one idle kind may stay");
        place(&mut set, &["cap"]);
        let oldest = look(&mut set, 1);
        assert!(oldest.len() == 1 && oldest[0].contains("sword"), "the sword was used before the gem: {oldest:?}");
        assert_eq!(look(&mut set, 0).len(), 2, "under pressure only the cap on the ground stays");
        set.idle_calls = IDLE_CHECK_CALLS - 1;
        assert!(set.idle(0, |_| false).is_empty(), "nothing on the device");
        assert!(set.idle(0, |_| true).is_empty(), "not a look");
    }

    /// hitch-prewarm: the kinds a worker loads equal the frame thread's (poses, tails, clips, drop tracks), the
    /// items of a kind still loading wait, and a dropped item starts its clip when its kind arrives.
    #[test]
    #[ignore = "reads the installed original item assets"]
    fn installed_worker_kinds_equal_frame_thread_kinds() {
        use d2r_assets::source::ExtractedFolder;

        d2r_assets::gamefiles::require();
        let codes = ["lbt", "lbl", "lea", "qui", "aqv", "cap", "gpb", "ssd", "hp1", "rin", "amu"];
        let list: Vec<_> = codes.iter().enumerate().map(|(i, &code)| (i as u64 + 1, GroundItemInput {
            code, table: None, ground_hd: [i as f32, 0.], dropped: true, arrival: 1, gold: None, origin_hd: None,
        })).collect();
        let t0 = Instant::now();
        let mut frame = GroundItemActors::new(RING_WINDOWS);
        let mut source = ExtractedFolder::new(".").unwrap();
        frame.sync(&list, t0);
        for _ in 0..4 {
            frame.realize(&mut source);
        }
        let mut ahead = GroundItemActors::new(RING_WINDOWS);
        ahead.worker_source = Some(Arc::new(|| ExtractedFolder::new(".").ok().map(|s| Box::new(s) as Box<dyn AssetSource + Send>)));
        ahead.sync(&list, t0);
        ahead.realize(&mut source);
        assert!(ahead.kinds.is_empty() && (!ahead.jobs.is_empty() || !ahead.resolve_jobs.is_empty()), "the first realize only starts workers");
        ahead.resolve_ground(&|_, _| Some(0.), t0);
        assert!(ahead.supplied.values().all(|s| s.placed.is_none()), "items wait for their kind");
        let deadline = Instant::now() + Duration::from_secs(120);
        while (!ahead.jobs.is_empty() || !ahead.resolve_jobs.is_empty() || ahead.kinds.len() + ahead.withheld.len() < frame.kinds.len() + frame.withheld.len()) && Instant::now() < deadline {
            ahead.realize(&mut source);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!frame.kinds.is_empty());
        assert_eq!(ahead.kinds.keys().collect::<Vec<_>>(), frame.kinds.keys().collect::<Vec<_>>());
        assert_eq!(ahead.withheld, frame.withheld);
        assert_eq!(ahead.drop_withheld, frame.drop_withheld);
        assert_eq!(ahead.poses, frame.poses);
        for (path, a) in &ahead.kinds {
            let f = &frame.kinds[path];
            assert_eq!((a.app.local, a.app.tail, a.app.count, a.app.half_extent.to_bits(), &a.app.rig), (f.app.local, f.app.tail, f.app.count, f.app.half_extent.to_bits(), &f.app.rig), "{path}");
            assert_eq!(a.app.connected_skin_duration.map(f32::to_bits), f.app.connected_skin_duration.map(f32::to_bits), "{path}");
            assert!(a.app.models.raw20_vertex_streams().eq(f.app.models.raw20_vertex_streams()), "{path}: skinned pose rows");
            assert_eq!(a.track.as_ref().map(|t| (t.duration.to_bits(), t.samples.clone())), f.track.as_ref().map(|t| (t.duration.to_bits(), t.samples.clone())), "{path}");
        }
        let t1 = t0 + Duration::from_millis(700);
        ahead.resolve_ground(&|_, _| Some(0.), t1);
        let loaded: Vec<_> = ahead.supplied.values().filter(|s| matches!(&s.entity, Some(Ok(p)) if ahead.kinds.contains_key(p))).collect();
        assert!(!loaded.is_empty());
        for s in loaded {
            assert!(!s.drop_pending && s.dropped_at == Some(t1), "the clip starts when the kind arrives");
        }
        println!("hitch-prewarm ground kinds: {} loaded on workers equal the frame thread's; withheld {:?}", ahead.kinds.len(), ahead.withheld.keys().collect::<Vec<_>>());
    }

    /// Every installed items.json code in one pass. The
    /// skinned dropped-item meshes the barb run withheld as "static mesh" (leather boots, sash, leather / quilted
    /// armor, arrows) now load with a skinned Ground clip; the remaining refusals are printed with their reasons.
    #[test]
    #[ignore = "reads the installed original item assets"]
    fn installed_harro_every_ground_item_kind_loads() {
        use d2r_assets::source::ExtractedFolder;

        d2r_assets::gamefiles::require();
        let mut source = ExtractedFolder::new(".").unwrap();
        let items: serde_json::Value = serde_json::from_slice(source.read("data/hd/items/items.json").unwrap().bytes()).unwrap();
        let mut codes: Vec<String> = items.as_array().unwrap().iter()
            .filter_map(|e| e.as_object()).flat_map(|o| o.keys().cloned()).collect();
        codes.sort();
        codes.dedup();
        codes.retain(|c| c != "gld");
        let codes: Vec<&'static str> = codes.into_iter().map(|c| &*Box::leak(c.into_boxed_str())).collect();
        let mut set = GroundItemActors::new(RING_WINDOWS);
        let list: Vec<_> = codes.iter().enumerate().map(|(i, &code)| (i as u64 + 1, GroundItemInput {
            code, table: None, ground_hd: [i as f32, 0.], dropped: true, arrival: 1, gold: None, origin_hd: None,
        })).collect();
        set.sync(&list, Instant::now());
        let mut refused = Vec::new();
        for _ in 0..codes.len() + 2 {
            refused.extend(set.realize(&mut source));
        }
        let mut skinned = 0;
        let mut rigid = 0;
        for app in set.kinds.values().map(|k| &k.app) {
            if app.connected_skin_duration.is_some() { skinned += 1 } else { rigid += 1 }
        }
        let static_mesh: Vec<_> = refused.iter().filter(|(_, why)| why.contains("static mesh")).collect();
        let mut reasons: Vec<_> = refused.iter().map(|(k, why)| format!("{} {why}", codes[*k as usize - 1])).collect();
        reasons.sort();
        for r in &reasons {
            println!("harro ground kind refused: {r}");
        }
        println!("harro ground kinds: {} codes, {} kinds loaded ({skinned} skinned Ground clip, {rigid} rigid), {} refused ({} static mesh), drop clip withheld {:?}",
            codes.len(), set.kinds.len(), refused.len(), static_mesh.len(), set.drop_withheld());
        for code in ["lbt", "lbl", "lea", "qui", "aqv"] {
            let key = codes.iter().position(|c| *c == code).map(|i| i as u64 + 1).unwrap_or_else(|| panic!("{code} not in items.json"));
            let path = match &set.supplied[&key].entity { Some(Ok(path)) => path.clone(), e => panic!("{code}: {e:?}") };
            let app = &set.kinds.get(&path).unwrap_or_else(|| panic!("{code} {path} not loaded: {:?}", set.withheld.get(&path))).app;
            assert!(app.connected_skin_duration.is_some_and(|d| d > 0.), "{code}: no skinned Ground clip");
            let streams: Vec<_> = app.models.raw20_vertex_streams().collect();
            assert_eq!(streams.len(), DROP_STEPS + 1, "{code}: one skinned pose per drop step");
        }
        assert!(static_mesh.is_empty(), "{static_mesh:?}");
    }

    #[test]
    #[ignore = "reads the installed original Cap and Hand Axe assets"]
    fn installed_cap_stages_distinct_skin_phases_with_one_ground_transform() {
        use crate::object_pick::raw20_streams_aabb;
        use d2r_assets::source::ExtractedFolder;

        d2r_assets::gamefiles::require();
        let mut source = ExtractedFolder::new(".").unwrap();
        let mut set = GroundItemActors::new(RING_WINDOWS);
        let cap = |at, dropped, arrival| GroundItemInput {
            code: "cap", table: Some(ItemTable::Armor), ground_hd: at, dropped, arrival, gold: None, origin_hd: None,
        };
        let axe = GroundItemInput {
            code: "hax", table: Some(ItemTable::Weapons), ground_hd: [8., 5.], dropped: true, arrival: 1, gold: None, origin_hd: None,
        };
        let start = Instant::now();
        let list = [(1, cap([2., 4.], true, 1)), (2, cap([9., 5.], false, 2)), (3, axe)];
        set.sync(&list, start);
        assert!(set.realize(&mut source).is_empty());
        assert!(set.realize(&mut source).is_empty(), "one original model kind per frame");
        assert!(set.withheld().is_empty());
        assert!(set.drop_withheld().is_empty());
        let cap_path = match &set.supplied[&1].entity { Some(Ok(path)) => path.clone(), _ => panic!("Cap was not loaded") };
        let app = &set.kinds[&cap_path].app;
        let duration = app.connected_skin_duration.unwrap();
        assert!((duration - 0.9).abs() < 0.0001);
        assert_eq!(app.count, 1);
        assert_eq!(app.models.raw20_vertex_streams().count(), DROP_STEPS + 1);
        assert!(app.models.raw20_vertex_streams().all(|r| r.len() == 884 * 20));

        let quarter = start + Duration::from_secs_f32(duration / 4.);
        let floor = |x, z| match [x, z] { [2., 4.] => Some(3.), [9., 5.] => Some(6.), [8., 5.] => Some(7.), _ => None };
        set.resolve_ground(&floor, start);
        set.resolve_ground(&floor, quarter);
        assert!(set.flights().contains(&(1, 1)));
        assert!(!set.flights().contains(&(2, 2)));
        let (in_flight, p1, mid) = set.supplied[&1].placed.unwrap();
        let (resting, p2, last) = set.supplied[&2].placed.unwrap();
        assert_eq!((p1, p2, mid, last), ([2., 3., 4.], [9., 6., 5.], 25, DROP_STEPS));
        assert_eq!((in_flight[13], resting[13]), (3., 6.), "floor plus entity transform; COG lift is already in the mesh");
        assert_eq!(set.supplied[&3].placed.unwrap().2, 0, "Hand Axe still uses the rigid COG path");
        let rows = |index| &set.kinds[&cap_path].app.models.drawable_meshes(index)[0].raw20;
        assert_ne!(rows(0), rows(mid));
        assert_ne!(rows(mid), rows(last));
        let bbox = |index, world: &M4| raw20_streams_aabb([rows(index).as_slice()], world).unwrap();
        let mid_box = bbox(mid, &in_flight);
        let rest_box = bbox(last, &resting);
        assert!((16.0..20.0).contains(&mid_box[0][1]), "original mid-flight lift applied once: {mid_box:?}");
        assert!((5.0..7.0).contains(&rest_box[0][1]), "settled original rows at floor: {rest_box:?}");

        let (worlds, owners) = stage_pose_list([(1, in_flight, p1, mid), (2, resting, p2, last)], 1, &|_| true);
        assert_eq!(worlds.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [mid, last]);
        let kind = set.kinds.get_mut(&cap_path).unwrap();
        kind.worlds = worlds;
        kind.owners = owners;
        kind.staged_ok = true;
        let mut vp = ID4;
        vp[0] = 0.025;
        vp[5] = 0.025;
        assert!(set.drawn_bounds_at(&vp, [1920., 1080.]).is_empty(), "unstaged rows are never clickable");
        set.kinds.get_mut(&cap_path).unwrap().app.models.drawn_last_frame = 2;
        let bounds = set.drawn_bounds_at(&vp, [1920., 1080.]);
        assert_eq!(bounds.iter().map(|(key, _)| *key).collect::<Vec<_>>(), [1, 2]);
        assert!(bounds[0].1[1] < bounds[1].1[1], "the exact posed rows also drive the in-flight label bounds");

        set.resolve_ground(&floor, start + Duration::from_secs(1));
        assert_eq!(set.supplied[&1].placed.unwrap().2, last);
        assert!(!set.flights().contains(&(1, 1)));
        let landing = set.landed_item(1).unwrap().1;
        let mut returning = cap([2., 4.], true, 3);
        returning.origin_hd = Some([9., 5.]);
        let re_drop = [(1, returning), list[1], list[2]];
        let next = start + Duration::from_secs(2);
        set.sync(&re_drop, next);
        assert_eq!(set.destination_item(1), None, "no stale anchor before resolution");
        set.resolve_ground(&floor, next);
        assert_eq!(set.supplied[&1].placed.unwrap().2, 0, "same-place new arrival restarts at the first skin");
        assert_eq!(set.supplied[&2].placed.unwrap().2, last, "the other instance stays settled");
        assert!(set.flights().contains(&(1, 3)));
        assert_eq!(set.landed_item(1), None);
        assert_eq!(set.destination_item(1), Some((3, landing)));
        if drop_physics_on() {
            assert_eq!(set.supplied[&1].placed.unwrap().1, [9., 6., 5.]);
            // Put the right clip plane between the two conservative boxes' left edges.
            let mut view = ID4;
            view[12] = 1. + VIEW_MARGIN * set.kinds[&cap_path].app.half_extent - 5.;
            set.view = Some(View::new(&view, &ID4));
            assert_eq!(set.destination_item(1), None, "moving item outside the view");
        }
        set.resolve_ground(&floor, next + Duration::from_secs_f32(duration));
        assert!(!set.flights().contains(&(1, 3)), "first settled frame");
        assert_eq!(set.landed_item(1), Some((3, landing)));
        assert_eq!(set.destination_item(1), Some((3, landing)));
        set.resolve_ground(&|_, _| None, next);
        assert!(set.supplied.values().all(|item| item.placed.is_none()));
        assert_eq!(set.destination_item(1), None, "missing floor clears the destination");
    }

    /// Verify smooth continuous TRS interpolation (no discrete
    /// quantization step jumps), monotonic horizontal flight arc from drop origin to exact final landing tile,
    /// mid-arc `OnGround` resend preservation (never snapping mid-flight), and settled-gleam timing.
    #[test]
    fn drop_physics_smooth_arc_landing_and_settled_gleam() {
        let at = |y: f32| {
            let mut m = ID4;
            m[13] = y;
            m
        };
        let track = DropTrack { duration: 1.0, samples: vec![at(0.0), at(10.0), at(0.0)] };
        // Smooth continuous interpolation between discrete samples (0.25 -> 5.0, 0.75 -> 5.0).
        let y25 = drop_local_smooth(&track, &ID4, 0.25).unwrap()[13];
        let y50 = drop_local_smooth(&track, &ID4, 0.50).unwrap()[13];
        let y75 = drop_local_smooth(&track, &ID4, 0.75).unwrap()[13];
        assert!((y25 - 5.0).abs() < 1e-4, "smooth rise y25={y25}");
        assert!((y50 - 10.0).abs() < 1e-4, "peak y50={y50}");
        assert!((y75 - 5.0).abs() < 1e-4, "smooth fall y75={y75}");
        assert!(drop_local_smooth(&track, &ID4, 1.0).is_none(), "settled at duration");

        // Monotonic horizontal flight arc from chest/hero origin [0, 0] to landing tile [10, 6].
        let origin = Some([0.0f32, 0.0]);
        let land = [10.0f32, 2.0, 6.0];
        let mut prev_x = -1.0f32;
        for step in 0..=10 {
            let t = step as f32 * 0.1;
            let p = drop_flight_ground(origin, land, Some(1.0), t, 1.0);
            assert!(p[0] >= prev_x - 1e-5, "monotonic flight x at t={t}: {p:?}");
            prev_x = p[0];
        }
        assert_eq!(drop_flight_ground(origin, land, Some(1.0), 0.0, 1.0), [0.0, 1.0, 0.0]);
        assert_eq!(drop_flight_ground(origin, land, Some(1.0), 0.85, 1.0), land, "arrives at exact tile before bounce settle");
        assert_eq!(drop_flight_ground(origin, land, Some(1.0), 1.0, 1.0), land, "exact final landing tile");

        // on a raised floor the origin is the drawn foot of the dropper (same unit ray as `land`).
        let floor = |_: f32, _: f32| Some(100.0f32);
        let hosted = crate::unit_ray::on();
        let (o, oy) = drop_origin(Some([50.0, 80.0]), &floor, true);
        let want = crate::unit_ray::feet([50.0, 80.0], 100.0);
        assert_eq!((o, oy), (Some([want[0], want[2]]), Some(want[1])));
        let (o_off, oy_off) = drop_origin(Some([50.0, 80.0]), &floor, false);
        assert_eq!(o_off, Some([50.0, 80.0]), "rollback keeps the logical origin");
        assert_eq!(oy_off, Some(want[1]));
        if hosted {
            assert!((want[0] - 50.0 - crate::unit_ray::SHEAR * 100.0).abs() < 1e-3);
        }
        let land_raised = crate::unit_ray::feet([60.0, 80.0], 100.0);
        let start = drop_flight_ground(o, land_raised, oy, 0.0, 1.0);
        assert_eq!(start, want, "flight starts exactly on the dropper's drawn foot");
        assert_eq!(drop_origin(Some([1.0, 2.0]), &|_, _| None, true), (Some([1.0, 2.0]), None));
        assert_eq!(drop_origin(None, &floor, true), (None, None));

        // Mid-arc OnGround resend (classic 17-frame ~0.68 s) at same tile preserves running D2R flip clip.
        let t0 = Instant::now();
        let kept = Some(DropState { dropped: true, ground_hd: [10.0, 6.0], arrival: 7, start: Some(t0) });
        assert_eq!(drop_start(kept, false, [10.0, 6.0], 7, t0 + Duration::from_millis(680)), Some(t0), "mid-arc OnGround must not snap");
        assert_eq!(drop_start(kept, false, [10.0, 6.0], 7, t0 + Duration::from_millis(900)), None, "past grace window settles");
        assert_eq!(drop_start(kept, false, [12.0, 6.0], 7, t0 + Duration::from_millis(300)), None, "moved tile settles");
    }
}
