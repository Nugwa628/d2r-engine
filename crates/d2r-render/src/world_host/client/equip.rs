//! equip: the local hero of the connected client wears the items the server reports
//! (`WorldFrameHost::set_local_worn`, d2r-client `play::movement::others::worn_of`) and casts in their
//! weapon family.
//!
//! - **Sorceress avatar** (`cast`, class 1 with `D2R_CLIENT_AVATAR` on): the viewer's held equipment
//!   (`weaponcast::Held`, loaded here on its own thread once the avatar is resident) draws the worn
//!   right-hand weapon and shield (`equip::hands`; `Held::set_hands`). Its set switch applies the
//!   weapon class to every skill clip (`apply_class`) and to the client's walk / run / neutral rows
//!   (`equip::avatar_family`). Armor parts and helm: a dressed body set (the worn part variants and the helm's
//!   head layers; `ActorSet::dressed` shares the avatar's skeleton and clips) is built on a thread when the
//!   worn list changes. The old set draws until it is ready, then the set swap (`PlayerActor::swap_set`) and
//!   the helm item (`Held::set_helm`) apply in the same frame. A base look (all lit, no helm) returns the
//!   avatar's own set.
//! - **Every other class** (and the Sorceress without the avatar): the hero is drawn through the other player path
//!   (`others::Others`) as one more unit with its own id: the armor variants, the held items, the helm and the
//!   family's locomotion, and its death (`set_local_down`: dying plays the death clip once, dead holds the dead
//!   clip). Until its look is drawn, the connected hero sample keeps drawing it (no gap). A sent cast
//!   plays the skill's clip in the family (`Others::action`).
//!
//! Off switch: `D2R_CLIENT_EQUIP=0` (as before: the bare hero sample or the avatar's fixed set).

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use crate::host_jobs::Job as JoinHandle;

use super::super::others::{LocalGroundDelivery, Others};
use super::super::scene::Scene;
use crate::world_frame::{LocalGroundFrame, LocalGroundLeg, LocalGroundPoseOwner};
use crate::map_actor::ActorSet;
use crate::frontend_hero::gfx::Items;
use crate::locomotion::HeroMotion;
use crate::weaponcast::Held;
use crate::world_frame::{LocalHero, OtherPlayer, OtherPlayerPose, PlayerCast};

type Loaded = Result<(Held, Items), String>;
/// A dressed avatar set: (look key, the set, the helm item code, notes).
type Dressed = Result<(String, Arc<ActorSet>, Option<String>, Vec<String>), String>;

/// Keep the last accepted identity for retirement, but require a new confirmation for each sample.
#[derive(Default)]
pub(super) struct LocalGround {
    current: Option<LocalGroundFrame>,
    fresh: bool,
}

impl LocalGround {
    pub(super) fn update(&mut self, input: Option<LocalGroundFrame>, actors: Option<&mut Others>) {
        let next = input.filter(|f| f.pose_owner == LocalGroundPoseOwner::Ordinary
            && f.confirmed == f.leg.owner && f.predecessor.is_none_or(|p|
                p.owner == f.confirmed && p.press == f.leg.press && p.serial != f.leg.serial));
        if let Some(old) = self.current {
            let continuous = next.is_some_and(|n| n == old || (!old.reached && n.predecessor == Some(old.leg)));
            if !continuous {
                if let Some(actors) = actors {
                    actors.clear_local_ground(old.confirmed.player);
                }
            }
        }
        self.current = next;
        self.fresh = next.is_some();
    }

    /// This frame's accepted leg for the local hero drawn by the Avatars path (the others path
    /// never draws it, so `sample` delivers nothing for it). Same identity rules as `LocalGroundDelivery::from_written`:
    /// the leg belongs to the confirmed hero and its predecessor shares the assignment and press. Read before `sample`
    /// (which retires the frame), without consuming `fresh`.
    pub(super) fn avatar_leg(&self, hero: Option<crate::world_frame::LocalHero>) -> Option<crate::map_actor::AcceptedGroundLeg> {
        let f = self.current.filter(|_| self.fresh)?;
        let hero = hero?;
        if f.confirmed.player != hero.player {
            return None;
        }
        let id: crate::map_actor::GroundLegId = f.leg.into();
        let predecessor = match f.predecessor {
            Some(p) => {
                let p: crate::map_actor::GroundLegId = p.into();
                if p.serial == id.serial || p != (crate::map_actor::GroundLegId { serial: p.serial, ..id }) {
                    return None;
                }
                Some(p.serial)
            }
            None => None,
        };
        Some(crate::map_actor::AcceptedGroundLeg { id, predecessor, partial: !f.reached })
    }

    pub(super) fn sample(&mut self, scene: &mut Scene, players: &[OtherPlayer], appended: Option<u32>,
        floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32,
        selection: Option<super::super::others::fitted_body::Selection<'_>>,
    ) {
        // split filters stably by id. A unique appended local, if retained, is still last.
        // Borrow the final slice itself: a pre-split clone cannot own this actor sample.
        let delivery = self.current.filter(|_| std::mem::take(&mut self.fresh)).and_then(|f| {
            let row = players.last().filter(|row| appended == Some(row.id))?;
            LocalGroundDelivery::from_written(row, f.confirmed.player, f.confirmed.placement_epoch,
                f.confirmed.assignment, f.leg.into(), f.predecessor.map(Into::into), f.reached)
        });
        if let (Some(local), Some(actors)) = (delivery, scene.others.as_mut()) {
            actors.sample_with_fitted_body(players, floor, dt, Some(local), selection);
        } else {
            self.update(None, scene.others.as_mut());
            // Includes the original first-nonempty loader and the empty/disabled tracker paths.
            scene.sample_others(players, floor, dt, selection);
        }
    }
}

/// The host's equipment state of the local hero.
#[derive(Default)]
pub(in super::super) struct Equip {
    worn: Option<Vec<(String, String)>>,
    loading: Option<JoinHandle<Loaded>>,
    /// Direct handle from `prewarm_equip_ahead` (no racing wrapper thread).
    ahead_loading: Option<std::thread::JoinHandle<Loaded>>,
    items: Option<Items>,
    /// The avatar's equipment failed to load (one line): the hero keeps the avatar's fixed set.
    withheld: bool,
    /// Which path drew the hero last (one line per change).
    path: Option<&'static str>,
    /// The hero's life when not alive (`set_local_down`): Death (dying) or Dead.
    down: Option<OtherPlayerPose>,
    /// The avatar's dressed body set: the worn list it is built for, its thread, the applied look key, and the
    /// avatar's own set (the base look and the source of every dressed set).
    dress_for: Option<Vec<(String, String)>>,
    dressing: Option<(Arc<()>, JoinHandle<Dressed>)>,
    dress_revision: Arc<()>,
    dressed_key: Option<String>,
    own_set: Option<Arc<ActorSet>>,
    /// the drawn players' worn colour inputs (`set_worn_colours`), handed to the other player path.
    colours: Option<Arc<std::collections::BTreeMap<u32, Vec<(String, crate::equip::colour::ColourItem)>>>>,
}

type DressedHit = (String, Arc<ActorSet>, Option<String>, Vec<String>);
const DRESSED_CACHE_MAX: usize = 8;

static DRESSED_CACHE: std::sync::Mutex<Vec<((PathBuf, Vec<(String, String)>), DressedHit)>> =
    std::sync::Mutex::new(Vec::new());

fn avatar_dress_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| avatar_dress_cache_for(std::env::var("D2R_AVATAR_DRESS_CACHE").ok().as_deref()))
}

fn avatar_dress_cache_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn dressed_cache_get(root: &Path, worn: &[(String, String)]) -> Option<DressedHit> {
    if !avatar_dress_cache_on() {
        return None;
    }
    let mut cache = DRESSED_CACHE.lock().ok()?;
    let idx = cache.iter().position(|((r, w), _)| r == root && w.as_slice() == worn)?;
    let entry = cache.remove(idx);
    let hit = entry.1.clone();
    cache.insert(0, entry);
    Some(hit)
}

fn dressed_cache_put(root: PathBuf, worn: Vec<(String, String)>, hit: DressedHit) {
    if !avatar_dress_cache_on() {
        return;
    }
    if let Ok(mut cache) = DRESSED_CACHE.lock() {
        cache.retain(|((r, w), _)| !(r == &root && w == &worn));
        cache.insert(0, ((root, worn), hit));
        cache.truncate(DRESSED_CACHE_MAX);
    }
}

/// The avatar's dressed body set for `worn`, on a thread: the other player path's look steps (worn components,
/// appearance, hero definition, helm head layers), sharing `own`'s skeleton and clips. The base look (all lit, no
/// helm) is `own` itself.
fn dress_avatar(root: &Path, own: Arc<ActorSet>, worn: &[(String, String)]) -> Dressed {
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
    let items = Items::load(&mut src)?;
    let classes = crate::classes::hero_classes(&mut src)?;
    let (key, set, helm, notes) = crate::equip::dress_avatar(&mut src, &items, &classes, &own, worn)?;
    let result = (key, set.map_or(own, Arc::new), helm, notes);
    dressed_cache_put(root.to_path_buf(), worn.to_vec(), result.clone());
    Ok(result)
}

fn load(root: &Path) -> Loaded {
    let held = Held::load(root).map_err(|e| e.to_string())?;
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
    let items = Items::load(&mut src)?;
    Ok((held, items))
}

static AHEAD_EQUIP: std::sync::Mutex<Option<(PathBuf, std::thread::JoinHandle<Loaded>)>> =
    std::sync::Mutex::new(None);

fn equip_ahead_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_EQUIP_AHEAD").map_or(true, |v| v.trim() != "0"))
}

/// Start loading `Held` + `Items` off-thread as soon as `open_host` starts
/// (before `WorldScene::open` / `Scene::new`, ~2.6 s earlier than `prewarm_local_worn`) so
/// `Held` is already finished by frame 1 and `dress_avatar` completes before the first resident
/// terrain frame instead of stalling +345 ms and double-binding `player_caster`/`player_hair`/`player_skin`.
/// Off: `D2R_EQUIP_AHEAD=0`.
pub fn prewarm_equip_ahead(root: &Path, class: u8) {
    if !equip_ahead_on()
        || !crate::equip::on()
        || !avatar_class(class)
        || !crate::weaponcast::enabled()
    {
        return;
    }
    let Ok(mut slot) = AHEAD_EQUIP.lock() else { return };
    if slot.as_ref().is_some_and(|(r, _)| r == root) {
        return;
    }
    let root_buf = root.to_path_buf();
    let root_spawn = root_buf.clone();
    if let Ok(h) = std::thread::Builder::new()
        .name("world equip ahead".into())
        .spawn(move || load(&root_spawn))
    {
        *slot = Some((root_buf, h));
    }
}

fn take_equip_ahead(root: &Path) -> Option<std::thread::JoinHandle<Loaded>> {
    let mut slot = AHEAD_EQUIP.lock().ok()?;
    if slot.as_ref().is_some_and(|(r, _)| r == root) {
        slot.take().map(|(_, h)| h)
    } else {
        None
    }
}

/// Whether the hero of `class` is drawn by the Sorceress avatar (`cast`).
fn avatar_class(class: u8) -> bool {
    class == super::cast::SORCERESS && super::cast::on()
}

impl Equip {
    /// Begin loading `Held` + `Items` off-thread before priming frame 1 so cold joins
    /// (which only run 2 priming frames) can finish `Held` and start `dress_avatar` during priming instead
    /// of stalling after `adopt_host`. When `prewarm_equip_ahead` already finished, adopt synchronously in
    /// 0 ms so frame 1 starts `dress_avatar` immediately without losing a thread-schedule race.
    pub(in super::super) fn start_loading(&mut self, scene: &mut Scene) {
        if self.withheld || self.loading.is_some() || self.ahead_loading.is_some() || self.items.is_some() {
            return;
        }
        if !crate::weaponcast::enabled() {
            println!("world local hero equipment WITHHELD (weaponcast off)");
            self.withheld = true;
            return;
        }
        if let Some(ahead) = take_equip_ahead(&scene.args.root) {
            if ahead.is_finished() {
                self.install_loaded(scene, ahead.join());
            } else {
                self.ahead_loading = Some(ahead);
            }
            return;
        }
        let root: PathBuf = scene.args.root.clone();
        match crate::host_jobs::Builder::new().name("world avatar equipment (equip)".into()).spawn(move || load(&root)) {
            Ok(j) => self.loading = Some(j),
            Err(e) => {
                println!("world local hero equipment WITHHELD (thread: {e})");
                self.withheld = true;
            }
        }
    }

    fn install_loaded(&mut self, scene: &mut Scene, joined: std::thread::Result<Loaded>) {
        match joined {
            Ok(Ok((held, items))) => {
                println!("world local hero equipment (equip): {}", held.receipt()["defaults"]);
                scene.weapons = Some(held);
                self.items = Some(items);
            }
            Ok(Err(e)) => {
                println!("world local hero equipment WITHHELD ({e})");
                self.withheld = true;
            }
            Err(_) => {
                println!("world local hero equipment WITHHELD (the load thread panicked)");
                self.withheld = true;
            }
        }
    }

    pub(in super::super) fn set_worn(&mut self, worn: Option<Vec<(String, String)>>) -> bool {
        let changed = self.worn != worn && {
            let key = |items: &Vec<(String, String)>| super::super::others::request_key(0, items);
            self.worn.as_ref().map(key) != worn.as_ref().map(key)
        };
        if changed {
            self.dress_revision = Arc::new(());
            self.dress_for = None;
            self.worn = worn;
        }
        changed
    }

    pub(in super::super) fn set_colours(&mut self, colours: Arc<std::collections::BTreeMap<u32, Vec<(String, crate::equip::colour::ColourItem)>>>) {
        self.colours = Some(colours);
    }

    pub(in super::super) fn set_down(&mut self, down: Option<OtherPlayerPose>) {
        if self.down != down {
            println!("world local hero life (equip): {down:?} (None: alive)");
        }
        self.down = down.filter(|d| !matches!(d, OtherPlayerPose::Loco(_)));
    }

    fn note_path(&mut self, path: &'static str) {
        if self.path != Some(path) {
            println!("world local hero equipment (equip): {path}; worn {:?}", self.worn);
            self.path = Some(path);
        }
    }

    /// The local hero as one more other player unit (the other player path), when that path draws it.
    fn as_other(&self, hero: Option<LocalHero>, motion: Option<HeroMotion>) -> Option<OtherPlayer> {
        let (hero, worn) = (hero?, self.worn.as_ref()?);
        if !crate::equip::on() || !super::super::others::on() || avatar_class(hero.class) {
            return None;
        }
        // Dying plays the death clip once, dead holds the dead clip (the others path's pose rule); alive: locomotion.
        let pose = self.down.unwrap_or(OtherPlayerPose::Loco(motion.unwrap_or(HeroMotion { mode: Default::default(), rate: 1.0 })));
        Some(OtherPlayer { id: hero.player, generation: 0, class: hero.class, ground_hd: hero.ground_hd, pose, worn: worn.clone(), corpse_of: None })
    }

    /// Whether the other player path draws the local hero now.
    pub(in super::super) fn drawn_as_other(&self, scene: &Scene, hero: Option<LocalHero>) -> bool {
        hero.is_some_and(|h| self.as_other(Some(h), None).is_some() && scene.others.as_ref().is_some_and(|o| o.actor(h.player).is_some()))
    }

    pub(in super::super) fn other_fallback_terminal(&self, scene: &Scene, hero: LocalHero) -> bool {
        !crate::equip::on()
            || !super::super::others::on()
            || self.worn.as_ref().is_some_and(|w| {
                scene.others.as_ref().is_some_and(|o| o.look_withheld(hero.class, w))
            })
    }

    /// The resident avatar's equipment or dressed set is still on its way (a load or
    /// dressing thread runs, or the worn list has no set yet). False when the avatar path does not draw the hero.
    pub(in super::super) fn settling(&self, scene: &Scene, hero: Option<LocalHero>) -> bool {
        if !crate::equip::on() || self.withheld || scene.player_actor.is_none() || !hero.is_some_and(|h| avatar_class(h.class)) {
            return false;
        }
        self.loading.is_some() || self.ahead_loading.is_some() || scene.weapons.is_none() || self.dressing.as_ref().is_some_and(|(r, _)| Arc::ptr_eq(r, &self.dress_revision)) || (self.worn.is_some() && self.dress_for.as_ref() != self.worn.as_ref())
    }

    /// Once per frame before the samples: the avatar's worn hands, and the hero the connected hero sample draws
    /// (`sample`: the cast choice; None once the other player path draws the hero).
    pub(in super::super) fn frame(&mut self, scene: &mut Scene, hero: Option<LocalHero>, sample: Option<LocalHero>) -> Option<LocalHero> {
        let hide_dead_on = std::env::var("D2R_HIDE_DEAD_AVATAR").map_or(true, |v| v.trim() != "0");
        scene.hide_avatar_dead = hide_dead_on && self.down == Some(OtherPlayerPose::Dead);
        if let (Some(c), Some(o)) = (&self.colours, scene.others.as_mut()) {
            o.set_worn_colours(c.clone()); // the units' worn colours (a pointer check when unchanged)
        }
        if !crate::equip::on() {
            return sample;
        }
        let Some(h) = hero else { return sample };
        if avatar_class(h.class) {
            self.avatar(scene);
            self.avatar_colours(scene, h.player); // round 4
            return sample;
        }
        if let Some(o) = scene.others.as_mut() {
            o.set_avatar(None); // the avatar does not draw this hero
        }
        if self.drawn_as_other(scene, hero) {
            self.note_path("other player path (armor, held items, helm, family clips)");
            return None;
        }
        sample
    }

    /// The other player units of this frame with the local hero added when the other player path draws it.
    pub(in super::super) fn others<'a>(&self, others: &'a [OtherPlayer], hero: Option<LocalHero>, motion: Option<HeroMotion>) -> (Cow<'a, [OtherPlayer]>, Option<u32>) {
        match self.as_other(hero, motion) {
            Some(me) => {
                let appended = (!others.iter().any(|peer| peer.id == me.id)).then_some(me.id);
                let mut all = others.to_vec();
                all.push(me);
                (Cow::Owned(all), appended)
            }
            None => (Cow::Borrowed(others), None),
        }
    }

    /// the avatar's worn colours: its armor parts (the tracker's `stage_avatar`, scene hook) and its held
    /// items and helm (`Held::set_colours`). The colour programs live in the other player tracker, which is
    /// made here when the avatar has colour inputs and no other player made it yet.
    fn avatar_colours(&mut self, scene: &mut Scene, id: u32) {
        let Some(c) = self.colours.clone() else { return };
        if scene.player_actor.is_none() {
            return;
        }
        if scene.others.is_none() {
            if !c.contains_key(&id) || !super::super::others::on()
                || !(crate::equip::tint::on() || crate::equip::ethereal::on()) {
                return;
            }
            scene.others = Some(super::super::others::Others::new(scene.args.root.clone()));
        }
        let Some(o) = scene.others.as_mut() else { return };
        o.set_worn_colours(c);
        o.set_avatar(Some(id));
        let held = o.held_colours(id);
        if let Some(w) = scene.weapons.as_mut() {
            w.set_colours(held);
        }
    }

    fn avatar(&mut self, scene: &mut Scene) {
        if scene.player_actor.is_none() || self.withheld {
            return;
        }
        if scene.weapons.is_none() && self.loading.is_none() && self.ahead_loading.is_none() && self.items.is_none() {
            self.start_loading(scene);
            if scene.weapons.is_none() {
                return;
            }
        }
        if self.ahead_loading.as_ref().is_some_and(std::thread::JoinHandle::is_finished) {
            let joined = self.ahead_loading.take().expect("checked").join();
            self.install_loaded(scene, joined);
        }
        if self.loading.as_ref().is_some_and(JoinHandle::is_finished) {
            let joined = self.loading.take().expect("checked").join();
            self.install_loaded(scene, joined);
        }
        let (Some(items), Some(worn), Some(w)) = (self.items.as_ref(), self.worn.as_ref(), scene.weapons.as_mut()) else { return };
        let (right, shield) = crate::equip::hands(items, worn);
        w.set_hands(right, shield);
        self.note_path("Sorceress avatar (held weapon and shield, weapon class clips, armor variants and helm)");
        self.dress_avatar(scene);
    }

    /// The avatar's armor variants and helm: a dressed set built on a thread per worn list, swapped in when ready
    /// (the old set draws meanwhile).
    fn dress_avatar(&mut self, scene: &mut Scene) {
        if self.dressing.as_ref().is_some_and(|(_, job)| job.is_finished()) {
            let (revision, job) = self.dressing.take().expect("checked");
            let result = job.join().unwrap_or_else(|_| Err("the dressing thread panicked".into()));
            match result {
                _ if !Arc::ptr_eq(&revision, &self.dress_revision) => {}
                Ok((key, set, helm, notes)) => {
                    let first_base = self.dressed_key.is_none() && self.own_set.as_ref().is_some_and(|o| Arc::ptr_eq(o, &set));
                    if !first_base && self.dressed_key.as_ref() != Some(&key) {
                        if let Some(av) = scene.avatars() {
                            av.sorceress_mut().1.swap_set(set);
                        }
                        println!("world avatar dressed (equip): {key}; helm item {helm:?}; notes {notes:?}");
                    }
                    if let Some(w) = scene.weapons.as_mut() {
                        w.set_helm(helm);
                    }
                    self.dressed_key = Some(key);
                }
                Err(e) => println!("world avatar dressed set WITHHELD ({e}); the avatar keeps its set"),
            }
        }
        if self.dress_for.as_ref() == self.worn.as_ref() {
            return;
        }
        let (Some(worn), Some(av)) = (self.worn.clone(), scene.avatars()) else { return };
        let own = self.own_set.get_or_insert_with(|| av.sorceress_mut().1.shared_set()).clone();
        // An undressed body with no visible helm is the resident avatar set. Keep the
        // equipped hands on their independent path; a superseded worker can finish off-screen.
        if let Some(key) = self.items.as_ref().and_then(|items| crate::equip::resident_avatar_key(items, &worn)) {
            if !Arc::ptr_eq(&own, &av.sorceress_mut().1.shared_set()) {
                av.sorceress_mut().1.swap_set(own);
            }
            if let Some(held) = scene.weapons.as_mut() {
                held.set_helm(None);
            }
            self.dressed_key = Some(key);
            self.dress_for = Some(worn);
            return;
        }
        if self.dressing.is_some() {
            return;
        }
        let root: PathBuf = scene.args.root.clone();
        // Reuse cached dressed ActorSet across warps before Frame 1 binds the
        // undressed avatar, preventing double hair/skin GPU bind and settle spikes (`D2R_AVATAR_DRESS_CACHE=0` off).
        if let Some((key, set, helm, notes)) = dressed_cache_get(&root, &worn) {
            let first_base = self.dressed_key.is_none() && Arc::ptr_eq(&own, &set);
            if !first_base && self.dressed_key.as_ref() != Some(&key) {
                if let Some(av) = scene.avatars() {
                    av.sorceress_mut().1.swap_set(set);
                }
                println!("world avatar dressed (equip, cached): {key}; helm item {helm:?}; notes {notes:?}");
            }
            if let Some(w) = scene.weapons.as_mut() {
                w.set_helm(helm);
            }
            self.dressed_key = Some(key);
            self.dress_for = Some(worn);
            return;
        }
        self.dress_for = Some(worn.clone());
        match crate::host_jobs::Builder::new().name("world avatar dressing (equip)".into()).spawn(move || dress_avatar(&root, own, &worn)) {
            Ok(j) => self.dressing = Some((self.dress_revision.clone(), j)),
            Err(e) => println!("world avatar dressed set WITHHELD (thread: {e})"),
        }
    }

    /// equip batch: the avatar's applied dressed look key, and whether a dressing thread runs.
    pub(in super::super) fn avatar_dress_state(&self) -> (Option<&str>, bool) {
        (self.dressed_key.as_deref(), self.dressing.is_some())
    }

    /// A sent cast of the hero drawn by the other player path (None: the cast avatar path presents it).
    pub(in super::super) fn cast(
        &self,
        scene: &mut Scene,
        hero: Option<LocalHero>,
        cast: &PlayerCast,
        timing: Option<&crate::attack::SpellTiming>,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
    ) -> Option<Result<(), String>> {
        let h = hero?;
        if !self.drawn_as_other(scene, hero) {
            return None;
        }
        let target = floor(cast.target_xz[0], cast.target_xz[1]).map(|y| crate::unit_ray::feet(cast.target_xz, y));
        let o = scene.others.as_mut()?;
        Some(o.action_timed(h.player, cast.skill, target, timing).map(|line| println!("world player cast (equip) {line}")))
    }

    /// Whether the hero drawn by the other player path still plays its cast.
    pub(in super::super) fn busy(&self, scene: &Scene, hero: Option<LocalHero>) -> bool {
        hero.is_some_and(|h| self.drawn_as_other(scene, hero) && scene.others.as_ref().is_some_and(|o| o.acting(h.player)))
    }
}

// A naked avatar can receive a whole-body colour state before wearing any item.
fn prewarm_avatar_colours(worn: bool, tint: bool, ethereal: bool) -> bool {
    tint || (worn && ethereal)
}

#[test]
fn hero_cold_prewarms_without_equipment_and_respects_switches() {
    assert!(prewarm_avatar_colours(false, true, false));
    assert!(!prewarm_avatar_colours(false, false, true));
    assert!(prewarm_avatar_colours(true, false, true));
    assert!(prewarm_avatar_colours(true, true, false));
    assert!(!prewarm_avatar_colours(true, false, false));
}

/// Queue the confirmed wardrobe first. A torso-only removal can reuse the same immutable
/// cache with every other confirmed slot preserved. Neither request installs an actor.
fn prewarm_looks(worn: &[(String, String)], mut request: impl FnMut(&[(String, String)])) {
    request(worn);
    if worn.iter().any(|(_, loc)| loc == "tors") {
        let without_torso: Vec<_> = worn.iter().filter(|(_, loc)| loc != "tors").cloned().collect();
        request(&without_torso);
    }
}

impl super::WorldScene {
    /// Start loading `Held` + `Items` beside `WorldScene::open` / `Scene::new`
    /// (`D2R_EQUIP_AHEAD=0` off).
    pub fn prewarm_equip_ahead(root: &Path, class: u8) {
        prewarm_equip_ahead(root, class);
    }

    /// Start fitted look preparation on the ordinary world-open thread before terrain priming.
    /// Also seed the Sorceress avatar's worn list
    /// and pre-create `others` tint/ethereal shader compilation so held items (`weaponcast`),
    /// dressed armor/helm (`dress_avatar`), and tint/ethereal DXC compiles run in parallel with
    /// open-thread terrain priming instead of stalling after `adopt_host`.
    pub fn prewarm_local_worn(&mut self, class: u8, worn: &[(String, String)]) {
        if !crate::equip::on() || !super::super::others::on() {
            return;
        }
        if avatar_class(class) {
            if std::env::var("D2R_AVATAR_PREWARM").map_or(true, |v| v.trim() != "0") {
                self.equip.set_worn(Some(worn.to_vec()));
                if self.scene.weapons.is_none() {
                    self.equip.start_loading(&mut self.scene);
                }
                if prewarm_avatar_colours(!worn.is_empty(), crate::equip::tint::on(), crate::equip::ethereal::on()) {
                    let root = self.scene.args.root.clone();
                    let tracker = self.scene.others.get_or_insert_with(|| Others::new(root));
                    tracker.supply_warm(&self.scene.dev.owner, &self.scene.args.root);
                }
            }
            return;
        }
        let root = self.scene.args.root.clone();
        let tracker = self.scene.others.get_or_insert_with(|| Others::new(root));
        tracker.supply_warm(&self.scene.dev.owner, &self.scene.args.root); // Off-thread hair/caster/skin warm
        prewarm_looks(worn, |look| tracker.prewarm(class, look));
    }

    /// equip batch (`bin/client-equip`): the look of the unit `id` drawn by the other player path (the local
    /// hero too, when that path draws it): (look key, weapon family, held item units).
    pub fn other_look(&self, id: u32) -> Option<(String, String, Vec<String>)> {
        let (key, family, items) = self.scene.others.as_ref()?.look(id)?;
        Some((key.to_string(), family.to_string(), items.iter().map(|s| s.to_string()).collect()))
    }

    /// equip batch: the Sorceress avatar's applied dressed look key (None: not dressed yet) and whether its
    /// dressing thread still runs.
    pub fn avatar_dress(&self) -> (Option<String>, bool) {
        let (key, busy) = self.equip.avatar_dress_state();
        (key.map(str::to_string), busy)
    }

    /// equip batch: the other player path's item units staged in the last frame and its skinned items (keys
    /// `equip::skin_key`) with CPU rigs.
    pub fn other_items(&self) -> (Vec<String>, Vec<String>) {
        self.scene.others.as_ref().map_or_else(Default::default, |o| {
            let (staged, rigs) = o.items_staged();
            (staged.into_iter().map(str::to_string).collect(), rigs.into_iter().map(str::to_string).collect())
        })
    }

    /// equip batch: the colour programs, the units' coloured composits, the body colour draws and the
    /// item set copies with their shared geometry (`Others::tint_report`).
    pub fn tint_report(&self) -> serde_json::Value {
        let mut r = self.scene.others.as_ref().map_or(serde_json::json!({}), |o| o.tint_report());
        r["avatarHeld"] = self.scene.weapons.as_ref().map_or(serde_json::Value::Null, |w| w.colour_report()); // round 4
        r
    }

    /// equip batch (round 6 diagnosis): the ethereal fade rows' diagnosis mode (`Ethereal::diag`).
    pub fn ethereal_diag(&mut self, diag: u8) {
        if let Some(o) = self.scene.others.as_mut() {
            o.ethereal_diag(diag);
        }
    }

    /// equip batch: (item colour programs ready, every look's action clips loaded).
    pub fn equip_ready(&mut self) -> (bool, bool) {
        self.scene.others.as_mut().map_or((false, false), |o| (o.tint_ready(), o.actions_settled()))
    }

    /// equip batch: drops the Sorceress avatar, its held equipment and the local player state, so the next
    /// confirmed hero (another class) is drawn by the other player path (one world serves both batch heroes).
    pub fn drop_avatar(&mut self) {
        self.local_ground.update(None, self.scene.others.as_mut());
        self.scene.player_actor = None;
        self.scene.weapons = None;
        self.player = Default::default();
        self.equip = Default::default();
        println!("world avatar dropped (equip batch)");
    }

    /// equip batch (`bin/client-equip` close-ups): the on-foot eye distance (HD along the original view
    /// direction, unclamped); None restores the original game framing.
    pub fn foot_distance(&mut self, distance: Option<f32>) {
        self.rig.foot_distance = distance.unwrap_or(crate::map_viewer::ORIGINAL_MODE1_DISTANCE);
        self.rig.repose();
        self.rig.zoom_depth();
    }
}

#[cfg(test)]
mod dress_cache_tests {
    #[test]
    fn avatar_dress_cache_gate_defaults_on_and_rolls_back() {
        assert!(super::avatar_dress_cache_for(None));
        assert!(super::avatar_dress_cache_for(Some("1")));
        assert!(!super::avatar_dress_cache_for(Some("0")));
        assert!(!super::avatar_dress_cache_for(Some(" 0 ")));
    }

    #[test]
    fn sorceress_two_handed_swords_resolve_right_hand_from_either_arm() {
        let items = crate::frontend_hero::gfx::Items::from_texts(
            "code\tequiv1\tequiv2\nweap\t\t\nswor\tweap\t\nshld\t\t\n",
            [
                "code\ttype\talternategfx\twclass\t2handed\t1or2handed\t2handedwclass\tcomponent\n\
                 2hs\tswor\tclm\t1hs\t1\t1\t2hs\t5\n\
                 clm\tswor\tclm\t1hs\t1\t1\t2hs\t5\n\
                 gis\tswor\tgsd\t1hs\t1\t1\t2hs\t5\n\
                 bsw\tswor\tclm\t1hs\t1\t1\t2hs\t5\n\
                 flb\tswor\tclm\t1hs\t1\t1\t2hs\t5\n\
                 gsd\tswor\tgsd\t1hs\t1\t1\t2hs\t5\n",
                "code\ttype\n",
                "code\ttype\n",
            ],
            "class\tbaseWClass\nSorceress\thth\n",
            br#"[{"2hs":{"asset":"sword/two_handed_sword"}},{"clm":{"asset":"sword/claymore"}},{"gis":{"asset":"sword/giant_sword"}},{"bsw":{"asset":"sword/bastard_sword"}},{"flb":{"asset":"sword/flamberge"}},{"gsd":{"asset":"sword/great_sword"}}]"#,
        )
        .unwrap();
        for code in ["2hs", "clm", "gis", "bsw", "flb", "gsd"] {
            for loc in ["rarm", "larm"] {
                let worn = vec![(code.to_string(), loc.to_string())];
                assert_eq!(
                    crate::equip::hands(&items, &worn),
                    (Some(code.to_string()), None),
                    "Sorceress avatar hands must resolve {code} from {loc}"
                );
            }
        }
    }
}

#[cfg(test)]
mod avatar_leg_tests {
    use super::*;
    use crate::world_frame::{LocalGroundAssignment, LocalHero};

    fn frame(serial: u64, predecessor: Option<u64>, reached: bool) -> LocalGroundFrame {
        let owner = LocalGroundAssignment { player: 7, placement_epoch: 2, assignment: 3 };
        let leg = |serial| LocalGroundLeg { owner, press: 11, serial };
        LocalGroundFrame { confirmed: owner, leg: leg(serial), predecessor: predecessor.map(leg), reached,
            pose_owner: LocalGroundPoseOwner::Ordinary }
    }

    #[test]
    fn avatar_leg_hands_the_confirmed_hero_its_leg_without_consuming_the_sample() {
        let hero = LocalHero { player: 7, class: 1, ground_hd: [0.0; 2] };
        let mut g = LocalGround::default();
        assert!(g.avatar_leg(Some(hero)).is_none(), "no frame: no leg");
        g.update(Some(frame(5, Some(4), false)), None);
        let leg = g.avatar_leg(Some(hero)).expect("fresh ordinary frame");
        assert_eq!((leg.id.player, leg.id.press, leg.id.serial, leg.predecessor, leg.partial), (7, 11, 5, Some(4), true));
        assert!(g.fresh, "avatar_leg must not take the sample's fresh flag");
        assert!(g.avatar_leg(Some(LocalHero { player: 8, ..hero })).is_none(), "another hero gets no leg");
        assert!(g.avatar_leg(None).is_none(), "no confirmed hero: no leg");
        g.fresh = false;
        assert!(g.avatar_leg(Some(hero)).is_none(), "a retired frame is not handed out again");
        g.update(Some(LocalGroundFrame { pose_owner: LocalGroundPoseOwner::Whirlwind, ..frame(6, Some(5), true) }), None);
        assert!(g.avatar_leg(Some(hero)).is_none(), "a special pose owner keeps the leg-less step");
        g.update(Some(frame(9, None, true)), None);
        let leg = g.avatar_leg(Some(hero)).expect("first leg of a press");
        assert_eq!((leg.predecessor, leg.partial), (None, false));
    }
}
