//! Monster kinds given back while the world stays open.
//!
//! A world of joined outdoor areas used to keep every kind it ever loaded: about 3 to 40 MB of textures each, plus
//! meshes and fur. The host now names the kinds of each area ([`Cows::set_level_kinds`]) and calls
//! [`Cows::release_unused`] once per frame.
//!
//! - **Kept.** The kinds of the hero's area, of the areas that touch it and of the area just left. A kind
//!   (a summon, a pet, a boss's guard) also belongs to the area it was last used in.
//! - **Under memory pressure** (the ground windows' headroom rule): only the kinds of the hero's area and those used
//!   there within [`PRESSED_IDLE`]. The pressure ends when twice the headroom is free, so kinds do not load and leave in turn.
//! - **Never released:** a kind with a unit in any state (corpses included), one requested or loaded within the last
//!   [`IN_USE`] calls (server units, form kinds), one with a held item or its fur still loading, and one the on-demand loader did not load.
//! - **Loading again.** An area's kinds are queued as preloads when the hero comes near it; a unit's request always
//!   loads its kind. A released kind keeps no trace, so it loads as if for the first time.
//! - **Indices.** Kind indices live within one stage call; between frames a kind is found by its name.
//! - **Off the frame thread.** [`ReleasedKinds`] owns the actors. The host drops it on its dropper thread after the
//!   GPU completed the frame, and the drop prints the batch's line.
//! - **Off switch:** `D2R_KIND_UNLOAD=0` (every kind stays, every area's kinds are preloaded at the open).

use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::{Cows, KindActors};
use crate::views_ahead::{AheadViews, RetiredViews};

pub const KIND_UNLOAD_ENV: &str = "D2R_KIND_UNLOAD";
/// Calls between two looks for unused kinds while neither the area nor the pressure changes (HOST POLICY).
const CHECK_CALLS: u64 = 30;
/// Areas at most this far apart are neighbours, in map tiles (HOST POLICY).
const TOUCH_TILES: i64 = 8;
/// A kind requested or loaded within this many calls is in use: live units request theirs every frame.
const IN_USE: u64 = 30;
/// How long a kind the hero's area does not name stays under pressure after its last use there (HOST POLICY).
const PRESSED_IDLE: Duration = Duration::from_secs(30);

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var(KIND_UNLOAD_ENV).is_ok_and(|v| v.trim() == "0"))
}

/// One area of the open world and the kinds (monstats, entity path) the server can spawn there.
#[derive(Clone, Debug)]
pub struct LevelKinds {
    /// x, z, width and height in map tiles.
    pub rect: [i64; 4],
    pub kinds: Vec<(String, String)>,
}

/// This process's video memory on the device, and the headroom the host keeps free.
#[derive(Clone, Copy, Debug)]
pub struct Memory {
    pub usage: u64,
    pub budget: u64,
    pub headroom: u64,
}

/// The pressure state after `memory` (None: unknown, no pressure).
pub fn pressed(before: bool, memory: Option<Memory>) -> bool {
    memory.is_some_and(|m| m.usage + m.headroom * if before { 2 } else { 1 } > m.budget)
}

/// When and in which area a kind was last requested.
#[derive(Clone, Copy, Debug)]
pub(super) struct LastUse {
    /// [`Areas::calls`], which a long frame does not advance.
    call: u64,
    at: Instant,
    level: Option<usize>,
}

impl Default for LastUse {
    fn default() -> Self {
        Self { call: 0, at: Instant::now(), level: None }
    }
}

#[derive(Default)]
pub(super) struct Areas {
    levels: Vec<LevelKinds>,
    preload: bool,
    current: Option<usize>,
    left: Option<usize>,
    pressed: bool,
    calls: u64,
}

impl Areas {
    /// The use mark of a kind that joins the renderer now: no unit asked for it yet.
    pub(super) fn loaded_now(&self) -> LastUse {
        LastUse { call: self.calls, ..Default::default() }
    }

    /// Follows the hero to `tile`; true when the area changed. Between two areas the last one stays.
    fn enter(&mut self, tile: [i64; 2]) -> bool {
        let inside = |l: &LevelKinds| (0..2).all(|a| (l.rect[a]..l.rect[a] + l.rect[a + 2]).contains(&tile[a]));
        if self.current.is_some_and(|i| inside(&self.levels[i])) {
            return false;
        }
        let Some(next) = self.levels.iter().position(inside) else { return false };
        self.left = self.current.replace(next);
        true
    }

    /// Whether area `i` keeps its kinds while the hero stands in `current`.
    fn near(&self, i: usize, current: usize) -> bool {
        if i == current {
            return true;
        }
        if self.pressed {
            return false;
        }
        let (a, b) = (self.levels[i].rect, self.levels[current].rect);
        self.left == Some(i) || (0..2).all(|k| a[k] <= b[k] + b[k + 2] + TOUCH_TILES && b[k] <= a[k] + a[k + 2] + TOUCH_TILES)
    }

    /// The areas that keep their kinds. None: the hero's area is not known, so nothing is released.
    fn kept_levels(&self) -> Option<Vec<usize>> {
        let current = self.current?;
        Some((0..self.levels.len()).filter(|&i| self.near(i, current)).collect())
    }

    fn keeps(&self, kept: &[usize], monstats: &str, used: LastUse, now: Instant) -> bool {
        let idle = now.saturating_duration_since(used.at);
        self.calls.saturating_sub(used.call) < IN_USE
            || kept.iter().any(|&i| self.levels[i].kinds.iter().any(|(m, _)| m == monstats))
            || used.level.is_some_and(|l| kept.contains(&l)) && (!self.pressed || idle < PRESSED_IDLE)
    }
}

/// The kinds one call released. Dropping it frees them and prints the line.
pub struct ReleasedKinds {
    kinds: Vec<KindActors>,
    views: RetiredViews,
    #[cfg(feature = "map-shadow")]
    fur: Vec<std::sync::Arc<crate::fur_ready::FurReady>>,
    left: usize,
    pressed: bool,
}

impl ReleasedKinds {
    pub fn names(&self) -> Vec<&str> {
        self.kinds.iter().map(|k| k.monstats.as_str()).collect()
    }
}

impl Drop for ReleasedKinds {
    fn drop(&mut self) {
        let names = self.names().join(", ");
        let count = self.kinds.len();
        let mut bytes: u64 = self.kinds.iter().flat_map(|k| &k.weapons).map(|w| w.models.mesh_bytes()).sum();
        #[cfg(feature = "map-shadow")]
        {
            bytes += self.kinds.iter().map(|k| crate::map_actor::gpuskin::retire_set(&k.set)).sum::<u64>();
            bytes += self.fur.iter().map(|f| f.shared.volume_bytes()).sum::<u64>();
            self.fur.clear();
        }
        self.kinds.clear();
        bytes += std::mem::take(&mut self.views).release();
        println!("{}", released_line(count, &names, bytes, self.left, self.pressed));
    }
}

fn released_line(count: usize, names: &str, bytes: u64, left: usize, pressed: bool) -> String {
    format!(
        "906 monster kinds released: {count} ({names}), {:.1} MB of textures, meshes and fur freed, {left} kinds stay{} ({KIND_UNLOAD_ENV}=0 off)",
        bytes as f64 / f64::from(1 << 20),
        if pressed { ", video memory is short" } else { "" },
    )
}

impl Cows {
    /// The kinds of each area of the open world. `preload`: an area's kinds load when the hero comes near it.
    pub fn set_level_kinds(&mut self, levels: Vec<LevelKinds>, preload: bool) {
        self.areas = Areas { levels, preload, ..Default::default() };
    }

    pub(super) fn mark_used(&mut self, monstats: &str) {
        if let Some(i) = self.base_kind_idx(monstats) {
            self.kinds[i].used = LastUse { level: self.areas.current, ..self.areas.loaded_now() };
        }
    }

    /// Whether video memory was short at the last [`Self::release_unused`].
    pub fn memory_pressed(&self) -> bool {
        self.areas.pressed
    }

    /// Takes the kinds nothing near the hero needs out of the renderer (frame thread, after the frame's requests and
    /// before the stage). `tile`: the hero's map tile; `uploads`: the device's texture cache. The caller drops the
    /// result off the frame thread.
    pub fn release_unused(&mut self, tile: [i64; 2], memory: Option<Memory>, uploads: Option<&AheadViews>) -> Option<ReleasedKinds> {
        self.on_demand.as_ref()?;
        let entered = self.areas.enter(tile);
        let was_pressed = self.areas.pressed;
        self.areas.pressed = pressed(was_pressed, memory);
        let changed = entered || was_pressed != self.areas.pressed;
        self.areas.calls += 1;
        if !changed && self.areas.calls % CHECK_CALLS != 0 {
            return None;
        }
        let kept = self.areas.kept_levels()?;
        if changed && self.areas.preload {
            let wanted: Vec<_> = kept.iter().flat_map(|&i| self.areas.levels[i].kinds.iter().cloned()).collect();
            for (monstats, entity_path) in wanted {
                self.preload(&monstats, &entity_path);
            }
        }
        let unused = self.unused(&kept, Instant::now());
        (!unused.is_empty()).then(|| self.take_kinds(&unused, uploads))
    }

    /// The indices of the kinds to release, ascending.
    fn unused(&self, kept: &[usize], now: Instant) -> Vec<usize> {
        let Some(loader) = self.on_demand.as_ref() else { return vec![] };
        let mut unused: Vec<usize> = self.kinds.iter().enumerate()
            .filter(|(_, k)| k.body_tier == 0 && k.cows.is_empty() && k.states.is_empty() && k.drawn_last_frame == 0)
            .filter(|(_, k)| !self.areas.keeps(kept, &k.monstats, k.used, now))
            .filter(|(_, k)| loader.reloads(&k.monstats) && !self.held_items.loading(&k.monstats))
            .map(|(i, _)| i)
            .collect();
        #[cfg(feature = "map-shadow")]
        unused.retain(|&i| !crate::fur_ready::pending(&self.kinds[i].monstats));
        if !unused.is_empty() {
            let units = unit_kinds();
            unused.retain(|&i| !units.contains(&self.kinds[i].monstats));
        }
        unused
    }

    fn take_kinds(&mut self, indices: &[usize], uploads: Option<&AheadViews>) -> ReleasedKinds {
        let mut kinds: Vec<KindActors> = indices.iter().rev().map(|&i| self.kinds.remove(i)).collect();
        kinds.reverse();
        self.base_kind_index.clear();
        for (i, k) in self.kinds.iter().enumerate().filter(|(_, k)| k.body_tier == 0) {
            self.base_kind_index.entry(k.monstats.clone()).or_insert(i);
        }
        let mut textures: Vec<u64> = Vec::new();
        for k in &kinds {
            textures.push(k.set.textures.id());
            textures.extend(k.weapons.iter().flat_map(|w| w.models.texture_ids()));
            self.appearance.forget(&k.monstats);
            self.held_items.forget(&k.monstats);
            if let Some(d) = self.on_demand.as_mut() {
                d.forget(&k.monstats);
            }
        }
        ReleasedKinds {
            views: uploads.map(|u| u.retire(&textures)).unwrap_or_default(),
            #[cfg(feature = "map-shadow")]
            fur: kinds.iter().filter_map(|k| crate::fur_ready::retire(&k.monstats)).collect(),
            kinds,
            left: self.kinds.len(),
            pressed: self.areas.pressed,
        }
    }
}

/// The kinds of every unit any of the three unit stores holds.
fn unit_kinds() -> BTreeSet<String> {
    let mut names: BTreeSet<String> = crate::map_units::with_units(|r| r.units().iter().map(|u| u.monstats.clone()).collect());
    #[cfg(feature = "map-viewer")]
    names.extend(super::companions::render_units(|u, _, _| u.monstats.clone()));
    crate::map_external_units::with_external_units(|store| names.extend(store.iter().map(|(_, u)| u.monstats.clone())));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    /// Four areas in a row, one kind each; the last one lies apart.
    fn areas() -> Areas {
        let level = |x: i64, kind: &str| LevelKinds { rect: [x, 0, 40, 40], kinds: vec![(kind.into(), format!("{kind}.json"))] };
        Areas { levels: vec![level(0, "camp"), level(40, "moor"), level(80, "plains"), level(200, "field")], calls: 1000, ..Default::default() }
    }

    fn ago(now: Instant, secs: u64, level: Option<usize>) -> LastUse {
        LastUse { call: 0, at: now.checked_sub(Duration::from_secs(secs)).unwrap(), level }
    }

    /// The kinds of `areas` kept for a hero at `x`, all of them unused for ten minutes.
    fn kept(a: &mut Areas, x: i64) -> Vec<&'static str> {
        a.enter([x, 5]);
        let (levels, now) = (a.kept_levels().unwrap(), Instant::now() + Duration::from_secs(3600));
        ["camp", "moor", "plains", "field"].into_iter().filter(|k| a.keeps(&levels, k, ago(now, 600, None), now)).collect()
    }

    #[test]
    fn the_area_its_neighbours_and_the_area_just_left_keep_their_kinds() {
        let mut a = areas();
        assert_eq!(a.kept_levels(), None, "no area known: nothing is released");
        assert_eq!(kept(&mut a, 5), ["camp", "moor"]);
        assert_eq!(kept(&mut a, 45), ["camp", "moor", "plains"]);
        assert_eq!(kept(&mut a, 85), ["moor", "plains"]);
        assert_eq!(kept(&mut a, 205), ["plains", "field"], "a jump keeps the area just left");
        assert_eq!(kept(&mut a, 150), ["plains", "field"], "between two areas the last one counts");
    }

    #[test]
    fn under_pressure_only_the_heros_area_keeps_its_kinds() {
        let mut a = areas();
        a.pressed = true;
        assert_eq!(kept(&mut a, 45), ["moor"]);
        let (levels, now) = (a.kept_levels().unwrap(), Instant::now() + Duration::from_secs(3600));
        assert!(a.keeps(&levels, "wolf", ago(now, 10, Some(1)), now), "a pet's kind used a moment ago");
        assert!(!a.keeps(&levels, "wolf", ago(now, 31, Some(1)), now));
        assert!(!a.keeps(&levels, "camp", ago(now, 1, Some(0)), now), "a kind of the area just left leaves at once");
    }

    #[test]
    fn a_used_kind_stays_and_an_unnamed_kind_belongs_to_the_area_of_its_last_use() {
        let mut a = areas();
        a.enter([5, 5]);
        let (levels, now) = (a.kept_levels().unwrap(), Instant::now() + Duration::from_secs(3600));
        let stalled = LastUse { call: a.calls - 1, ..ago(now, 20, None) };
        assert!(a.keeps(&levels, "field", stalled, now), "requested in the last frame, however long that took");
        assert!(a.keeps(&levels, "wolf", ago(now, 600, Some(1)), now));
        assert!(!a.keeps(&levels, "wolf", ago(now, 600, Some(2)), now));
    }

    #[test]
    fn pressure_starts_at_the_headroom_and_ends_at_twice_the_headroom() {
        let free = |mb: u64| Some(Memory { usage: 8192 * MB - mb * MB, budget: 8192 * MB, headroom: 512 * MB });
        assert!(!pressed(false, free(600)) && pressed(false, free(500)));
        assert!(pressed(true, free(600)) && !pressed(true, free(1100)));
        assert!(!pressed(true, None), "no budget: no pressure");
    }

    #[test]
    fn the_line_names_the_kinds_and_the_bytes() {
        let l = released_line(2, "fallen1, zombie1", 55 * MB, 4, true);
        assert!(l.starts_with("906 monster kinds released: 2 (fallen1, zombie1), 55.0 MB "), "{l}");
        assert!(l.contains("4 kinds stay, video memory is short"), "{l}");
    }

    /// Installed kinds through the real loader, without a device: in use, still loading, left behind, loaded again.
    #[test]
    fn a_released_kind_loads_again_and_the_others_stay_reachable() {
        use crate::map_cows::on_demand::KindState;
        let game = d2r_assets::gamefiles::require();
        let read = move |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let (mut c, _) = Cows::load_kinds(&read, vec![], 8);
        c.enable_on_demand(read, 8);
        let path = |m: &str| crate::map_cows::entity_path(m);
        let level = |x: i64, kinds: &[&str]| LevelKinds { rect: [x, 0, 40, 40], kinds: kinds.iter().map(|m| (m.to_string(), path(m))).collect() };
        c.set_level_kinds(vec![level(0, &["fallen1"]), level(200, &["zombie1"]), level(400, &["quillrat1"]), level(600, &[])], true);
        let settle = |c: &mut Cows, m: &str| {
            let deadline = Instant::now() + Duration::from_secs(120);
            while c.kind_state(m) == KindState::Loading {
                c.poll_on_demand();
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(c.kind_state(m), KindState::Ready, "{:?}", c.withheld);
        };
        let age = |c: &mut Cows| {
            c.areas.calls += IN_USE;
            for k in &mut c.kinds {
                k.used.at = k.used.at.checked_sub(Duration::from_secs(60)).unwrap();
            }
        };
        assert!(c.release_unused([5, 5], None, None).is_none());
        assert_eq!(c.kind_state("fallen1"), KindState::Loading, "the area's kinds are queued");
        assert!(matches!(c.kind_state("zombie1"), KindState::Withheld(_)), "a far area's kinds are not");
        assert!(c.release_unused([205, 5], None, None).is_none(), "a loading kind stays");
        settle(&mut c, "fallen1");
        settle(&mut c, "zombie1");
        age(&mut c);
        c.request_resolved_kind("fallen1", &path("fallen1"));
        assert!(c.release_unused([405, 5], None, None).is_none(), "fallen1 was just requested, zombie1 is of the area just left");
        settle(&mut c, "quillrat1");
        age(&mut c);
        c.areas.calls = c.areas.calls.next_multiple_of(CHECK_CALLS) - 1;
        assert!(c.release_unused([405, 5], None, None).is_none(), "fallen1 was last used in the area just left");
        let gone = c.release_unused([605, 5], None, None).expect("two kinds are left behind");
        assert_eq!(gone.names().into_iter().collect::<BTreeSet<_>>(), BTreeSet::from(["fallen1", "zombie1"]));
        drop(gone);
        assert_eq!(c.kinds[c.base_kind_idx("quillrat1").unwrap()].monstats, "quillrat1", "indices follow the removal");
        assert_eq!(c.request_resolved_kind("fallen1", &path("fallen1")), KindState::Loading);
        settle(&mut c, "fallen1");
        assert!(c.appearance.selectable("fallen1"));
    }
}
