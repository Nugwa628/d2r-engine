//! The caster a cast effect starts from, and the entry for another player's cast.
//!
//! - [`Caster`]: the caster's actor (skeleton and clips), its model-to-world transform
//!   (`map_actor::actor_world(set.root_rotation, yaw, at)`), the skill's cast clip and name. The release point is
//!   the clip's `AnimationReleasePoint` bone at its time ([`clip_release`]) through that transform
//!   ([`Caster::release_point`]).
//!   - The local avatar: [`Caster::avatar`]. Every local cast (`attach`, `release_due`,
//!     `CastFx::start`) goes through it; the numbers are the ones the cast path read from `Avatars` before.
//!   - Another player's drawn unit (connected client, `world_host::others`): [`Caster::other`], with
//!     the unit's actor, the transform of `Others::cast_anchor` and the clip its cast pose plays.
//! - [`attach_other`]: the whole cast at once (`Part::All`): the caster overlay now, the missiles at the pose
//!   clip's release time. Such an effect never charges local mana, never follows the local caster root, is never
//!   held by the local cast button and is ended only by the same unit's recasts (`CastFx::other`).
//! - The server owns the other player's hits and damage; the drawn missiles are presentation only.

use super::*;

/// The caster of one cast effect (see the module notes).
pub struct Caster<'a> {
    /// The caster's actor: skeleton, clips, place and facing. `None` for a shape-shifted player drawn by `Cows`.
    pub actor: Option<&'a crate::map_actor::PlayerActor>,
    /// The caster's model-to-world transform; None when it cannot be built.
    pub world: Option<[f32; 16]>,
    /// The skill's cast clip; Err(()) when the skill is not in the caster's skill list.
    pub clip: std::result::Result<Option<String>, ()>,
    /// Clip duration & facing yaw for a shape-shifted caster without a `PlayerActor`.
    pub shaped_clip_s: Option<f32>,
    pub shaped_yaw: f32,
    /// Skill name (console lines).
    pub name: String,
    /// None: the local avatar. Some(unit id): another player's drawn unit.
    pub other: Option<u32>,
    local: bool,
    item_skill: Option<u32>,
    peer_level: Option<u8>,
    /// Another player's unit: the clip time (s) its cast pose had reached when the effect started (the pose can join
    /// a clip that began on an earlier frame). The wall-clock release rule counts from the clip start, i.e. this much
    /// before now. 0 for the local avatar.
    pub joined: f32,
    /// Drawn clip time when a missing peer aim became available.
    pub(super) aim_join: Option<f32>,
}

impl<'a> Caster<'a> {
    /// The local avatar casting `c`: its active actor and its skill entry (the numbers the cast path always used).
    pub fn avatar(avatars: &'a Avatars, c: &PendingCast) -> Self {
        let actor = avatars.active_actor();
        let entry = avatars.skills(c.avatar).iter().find(|e| e.id == c.skill);
        Self {
            actor: Some(actor),
            world: world(actor),
            clip: entry.map(|e| e.clip.as_ref().map(|(_, clip)| clip.clone())).ok_or(()),
            shaped_clip_s: None,
            shaped_yaw: actor.yaw(),
            name: entry.map_or_else(|| c.skill.to_string(), |e| e.name.clone()),
            other: None,
            local: true,
            item_skill: None,
            peer_level: None,
            joined: 0.0,
            aim_join: None,
        }
    }

    /// Another player's drawn unit `id` casting `skill`: its actor, its model-to-world transform (`world`, from
    /// `Others::cast_anchor`) and the clip its cast pose plays (`clip`).
    pub fn other(id: u32, actor: &'a crate::map_actor::PlayerActor, world: [f32; 16], clip: &str, skill: u32) -> Self {
        Self { actor: Some(actor), world: Some(world), clip: Ok(Some(clip.to_string())), shaped_clip_s: None, shaped_yaw: actor.yaw(), name: skill_name(skill), other: Some(id), local: false, item_skill: None, peer_level: None, joined: 0.0, aim_join: None }
    }

    /// A shape-shifted player `id` casting `skill` while drawn through `Cows` (`shapeshift`).
    pub fn shaped(id: u32, world: [f32; 16], clip: &str, clip_s: f32, yaw: f32, skill: u32) -> Self {
        Self { actor: None, world: Some(world), clip: Ok(Some(clip.to_string())), shaped_clip_s: Some(clip_s.max(0.04)), shaped_yaw: yaw, name: skill_name(skill), other: Some(id), local: false, item_skill: None, peer_level: None, joined: 0.0, aim_join: None }
    }

    /// An item effect is already released. It has no pose, timeline or release bone.
    pub fn item(id: u32, world: [f32; 16], yaw: f32, skill: u32, level: u32) -> Self {
        let mut caster = Self::shaped(id, world, "", 0.0, yaw, skill);
        caster.item_skill = Some(skill);
        // Item confirmations carry their own rank, independent of ordinary pose metadata.
        caster.peer_level = u8::try_from(level).ok().filter(|&level| level != 0);
        caster.shaped_clip_s = Some(0.0);
        caster
    }

    pub(super) fn item_release(&self) -> Option<Release> {
        self.item_skill.map(|_| Release { time: 0.0, bone: String::new(), offset: [0.0; 3] })
    }

    pub(crate) fn with_item_rank<T>(&self, skill: u32, build: impl FnOnce(crate::map_particles::castapi::CastOwner) -> T) -> Option<T> {
        (self.item_skill == Some(skill)).then(|| {
            crate::classfx::war_cry_presentation::with_item_rank(skill, self.peer_level, || build(self.owner()))
        })
    }

    /// Only a live negotiated session can supply the rank for this opening.
    pub fn with_mirrored_level(mut self, level: Option<u8>) -> Self {
        self.peer_level = level.filter(|&rank| rank != 0 && super::super::castapi::warlock_flights_enabled());
        self
    }

    /// The connected hero uses the same drawn actor path as peers.
    pub fn local_player(mut self) -> Self {
        self.local = true;
        self
    }

    pub(super) fn owner(&self) -> crate::map_particles::castapi::CastOwner {
        use crate::map_particles::castapi::CastOwner;
        match self.other {
            None => CastOwner::Avatar,
            Some(id) if self.local => CastOwner::Local(id),
            Some(id) => CastOwner::Peer(id, self.peer_level),
        }
    }

    /// The clip time `t` (s) the other unit's cast pose had reached when its effect starts ([`Self::joined`]).
    pub fn joined_at(mut self, t: f32) -> Self {
        self.joined = if t.is_finite() { t.max(0.0) } else { 0.0 };
        self
    }

    pub fn joined_after_aim(mut self, t: f32) -> Self {
        self.aim_join = Some(t);
        self.joined_at(t)
    }

    pub(super) fn clip(&self) -> Result<Option<String>> {
        self.clip.clone().map_err(|_| bad("skill not in the caster list"))
    }

    pub(super) fn clip_duration(&self, clip: &str) -> Result<f32> {
        match self.actor {
            Some(a) => a.set().duration(clip),
            None => Ok(self.shaped_clip_s.unwrap_or(0.5)),
        }
    }

    pub(super) fn yaw(&self) -> f32 {
        self.actor.map_or(self.shaped_yaw, |a| a.yaw())
    }

    /// The world point of skeleton bone `bone` in `clip` at clip time `time` through the caster transform.
    pub(super) fn release_point(&self, clip: &str, time: f32, bone: usize) -> Result<[f32; 3]> {
        let actor = self.actor.ok_or_else(|| bad("shaped caster has no human actor skeleton"))?;
        let w = actor.set().pose_matrices(clip, time)?.world[bone];
        let aw = self.world.ok_or_else(|| bad("caster transform UNRESOLVED"))?;
        Ok(std::array::from_fn(|j| w[12] * aw[j] + w[13] * aw[4 + j] + w[14] * aw[8 + j] + aw[12 + j]))
    }
}

/// The model-to-world transform of `actor` (`map_actor::actor_world`).
pub fn world(actor: &crate::map_actor::PlayerActor) -> Option<[f32; 16]> {
    crate::map_actor::actor_world(actor.set().root_rotation, actor.yaw(), actor.at()).ok()
}

/// The skill's name from its bound plan, else its id.
fn skill_name(skill: u32) -> String {
    STATE.lock().ok().and_then(|g| match Option::as_ref(&*g)?.plans.get(&skill)? {
        Ok(p) => Some(p.skill_name.clone()),
        Err(_) => None,
    }).unwrap_or_else(|| skill.to_string())
}

/// Host: another player's cast `c` (origin = the unit's ground, target = the cast's target) from `caster`
/// ([`Caster::other`]): the caster overlay now, the missiles at the pose clip's release time. One console
/// line either way (as `attach`).
pub fn attach_other(s: &mut ParticleStreamer, repo: &Path, caster: &Caster, c: &PendingCast) {
    if caster.other.is_none() {
        println!("906 skill {} effect WITHHELD (attach_other needs another player's caster)", caster.name);
        return;
    }
    // As `attach` for a standing caster: an action projectile waits for its release tick (`release_due_other`),
    // the rest is built at once.
    let now = clock(f64::NAN);
    let part = if now.is_finite() && caster.actor.is_some() && crate::classfx::action_projectile_class(c.skill).is_some() {
        crate::runcast::Part::Press
    } else {
        crate::runcast::Part::All
    };
    attach_part(s, repo, caster, c, part, now);
}

/// One other player's cast waiting for its release tick.
struct OtherWait {
    id: u32,
    local: bool,
    cast: PendingCast,
    press_t: f64,
    release_s: f32,
    clip: String,
}

/// Other players' casts waiting for their release tick (frame thread).
static OTHER_WAITS: Mutex<Vec<OtherWait>> = Mutex::new(Vec::new());
/// Roots from a single host lifetime. Losing the host invalidates its tracked
/// assignments even before the next host publishes its first frame.
#[derive(Default)]
pub struct RootPublisher(Arc<()>);

impl RootPublisher {
    /// A missing generation admits a transform for ordinary overlays only.
    pub fn publish(&self, roots: impl IntoIterator<Item = (u32, Option<u32>, [f32; 3], [f32; 16])>) {
        publish_roots(Some(&self.0), roots);
    }
}

struct DrawnRoot {
    at: [f32; 3],
    world: [f32; 16],
    generation: Option<u32>,
    // Allocated only for an assignment a motion has actually captured.
    identity: Option<Arc<()>>,
}

struct RootFrame {
    source: Option<std::sync::Weak<()>>,
    current: BTreeMap<u32, DrawnRoot>,
}

static OTHER_ROOTS: Mutex<RootFrame> = Mutex::new(RootFrame::empty());

/// One continuously drawn assignment. A motion never retains an actor or a frame.
#[derive(Clone, Debug)]
pub(crate) struct TrackedRoot {
    id: u32,
    identity: Arc<()>,
}

impl TrackedRoot {
    pub(crate) fn capture(id: u32) -> Option<Self> {
        OTHER_ROOTS.lock().ok()?.capture(id)
    }

    pub(crate) fn position(&self) -> Option<[f32; 3]> {
        OTHER_ROOTS.lock().ok()?.position(self)
    }
}

impl RootFrame {
    const fn empty() -> Self {
        Self { source: None, current: BTreeMap::new() }
    }

    fn live(&self) -> bool {
        self.source.as_ref().is_none_or(|source| source.strong_count() > 0)
    }

    fn capture(&mut self, id: u32) -> Option<TrackedRoot> {
        if !self.live() {
            return None;
        }
        let root = self.current.get_mut(&id)?;
        root.generation?;
        let identity = root.identity.get_or_insert_with(|| Arc::new(()));
        Some(TrackedRoot { id, identity: identity.clone() })
    }

    fn position(&self, track: &TrackedRoot) -> Option<[f32; 3]> {
        let root = self.current.get(&track.id)?;
        (self.live() && Arc::ptr_eq(root.identity.as_ref()?, &track.identity)).then_some(root.at)
    }

    fn replace(&mut self, source: Option<&Arc<()>>, mut next: BTreeMap<u32, DrawnRoot>) {
        let source = source.map(Arc::downgrade);
        let same_host = match (&self.source, &source) {
            (Some(old), Some(new)) => old.ptr_eq(new),
            (None, None) => true,
            _ => false,
        };
        if same_host {
            for (id, root) in &mut next {
                if let Some(old) = self.current.get_mut(id)
                    && old.generation == root.generation
                {
                    root.identity = old.identity.take();
                }
            }
        }
        *self = Self { source, current: next };
    }
}

fn drawn_roots(roots: impl IntoIterator<Item = (u32, Option<u32>, [f32; 3], [f32; 16])>) -> BTreeMap<u32, DrawnRoot> {
    let mut next = BTreeMap::new();
    for (id, generation, at, world) in roots {
        // Shaped transforms override the human pose. Conflicting assignments
        // still supply the final overlay transform but cannot own a tether.
        let generation = generation.filter(|_| at.into_iter().all(f32::is_finite));
        let root = DrawnRoot { at, world, generation, identity: None };
        if let Some(old) = next.insert(id, root)
            && old.generation != generation
        {
            next.get_mut(&id).unwrap().generation = None;
        }
    }
    next
}

fn publish_roots(source: Option<&Arc<()>>, roots: impl IntoIterator<Item = (u32, Option<u32>, [f32; 3], [f32; 16])>) {
    let next = drawn_roots(roots);
    if let Ok(mut frame) = OTHER_ROOTS.lock() {
        frame.replace(source, next);
    }
}

/// Off switch of the clip-time release of other players' casts: `0` keeps the wall-clock rule (shifted by the joined
/// clip time) only.
pub const RELEASE_CLIP_ENV: &str = "D2R_OTHER_RELEASE_CLIP";

fn release_clip_on() -> bool {
    std::env::var(RELEASE_CLIP_ENV).map(|v| v.trim() != "0").unwrap_or(true)
}

/// Whether another player's waiting cast releases now. While the unit is drawn playing the cast clip, the release
/// follows the drawn clip time (`drawn_t`, the pose's clip clock): it is due once that clock reaches the release time
/// `release_s` of the clip, so a pose that joined the clip late, or a clip played at another rate, releases at the
/// same pose as the local hero's. Without a drawn clip time (or with [`RELEASE_CLIP_ENV`]`=0`) the wall-clock
/// rule of the local path applies (`runcast::is_due`), counted from `press_t` (the clip start).
pub fn release_due(now: f64, press_t: f64, release_s: f32, drawn_t: Option<f32>) -> bool {
    match drawn_t.filter(|t| t.is_finite() && release_clip_on()) {
        Some(t) => t >= release_s,
        None => crate::runcast::is_due(now, press_t, release_s),
    }
}

/// cast hook (`attach_part`, a deferred press of another player's cast).
pub(super) fn wait(id: u32, local: bool, cast: PendingCast, press_t: f64, release_s: f32, clip: String) {
    if let Ok(mut g) = OTHER_WAITS.lock() {
        g.push(OtherWait { id, local, cast, press_t, release_s, clip });
    }
}

/// Host, every frame: the drawn other units (id, root, model-to-world transform).
pub fn set_other_roots(roots: impl IntoIterator<Item = (u32, [f32; 3], [f32; 16])>) {
    // Standalone callers have no assignment feed. A gap still breaks continuity.
    publish_roots(None, roots.into_iter().map(|(id, at, world)| (id, Some(0), at, world)));
}

/// Current world root position of another player / non-Sorceress local hero `id` (for tickers like
/// Armageddon 249 and Hurricane 250 to follow the caster as they move).
pub(super) fn other_root_pos(id: u32) -> Option<[f32; 3]> {
    OTHER_ROOTS.lock().ok()?.current.get(&id).map(|root| root.at)
}

/// Drops the waiting casts, noted roots, and active caster-overlay retention of other players (world change, harness reset).
pub fn clear_other() {
    super::holy_bolt_overlay::clear();
    if let Ok(mut g) = OTHER_WAITS.lock() {
        g.clear();
    }
    if let Ok(mut g) = OTHER_ROOTS.lock() {
        *g = RootFrame::empty();
    }
}

/// cast hook (caster overlay step) for another player's overlay: (anchor, heading) of unit `id` by the local
/// rules (`runcast::note_root`, `overlay_anchor`, `follow_dir`): the unit root while the follow is on,
/// its model forward (`MODEL_FORWARD` through the transform) while the turn is on. A unit no longer drawn: the
/// overlay keeps its anchor and heading.
pub(super) fn other_follow(id: u32, fire: Option<&crate::runcast::FireCast>, current: [f32; 3]) -> (Option<[f32; 3]>, Option<[f32; 3]>) {
    use crate::runcast::{follow_rule, overlay_follow_on, overlay_turn_on, turn_rule};
    let noted = OTHER_ROOTS.lock().ok().and_then(|g| g.current.get(&id).map(|root| (root.at, root.world)));
    let Some((at, w)) = noted else { return (None, None) };
    let f = crate::map_actor::MODEL_FORWARD;
    let forward: [f32; 3] = std::array::from_fn(|c| f[0] * w[c] + f[1] * w[4 + c] + f[2] * w[8 + c]);
    let follow = follow_rule(overlay_follow_on(), at).map(|a| (a, turn_rule(overlay_turn_on(), Some(forward))));
    let root = follow.map(|(a, _)| a);
    let anchor = match fire {
        Some(fc) => fc.anchor(root, current),
        None => root.unwrap_or(current),
    };
    (Some(anchor), follow.and_then(|(_, d)| d))
}

/// Host, every frame after [`set_other_roots`]: other players' casts whose release tick is due build their main
/// missile plan from the unit root of this tick (as `release_due` for the local avatar). `unit` gives a drawn
/// unit's actor, transform, the clip it plays now and that clip's drawn time ([`release_due`]); a unit no longer
/// drawn, or no longer playing the cast clip, drops its release (one line).
pub fn release_due_other<'a>(s: &mut ParticleStreamer, repo: &Path, unit: impl Fn(u32) -> Option<(&'a crate::map_actor::PlayerActor, [f32; 16], Option<String>, Option<f32>)>) {
    let now = clock(f64::NAN);
    if !now.is_finite() {
        return;
    }
    let waits: Vec<OtherWait> = {
        let Ok(mut g) = OTHER_WAITS.lock() else { return };
        g.drain(..).collect()
    };
    let mut keep = Vec::new();
    let mut due = Vec::new();
    for w in waits {
        // ord26 addendum: when a connected local cast carries its FCR-scaled classic action time (`release_delay_s > 0`),
        // release on wall time (`now - press_t >= release_s`), matching `runcast::due_with_actions`.
        let drawn_t = (w.cast.release_delay_s <= 0.0).then(|| {
            unit(w.id).and_then(|(_, _, playing, t)| t.filter(|_| playing.as_deref() == Some(w.clip.as_str())))
        }).flatten();
        if release_due(now, w.press_t, w.release_s, drawn_t) {
            due.push((w, drawn_t));
        } else {
            keep.push(w);
        }
    }
    if let Ok(mut g) = OTHER_WAITS.lock() {
        g.extend(keep);
    }
    for (w, drawn_t) in due {
        let name = skill_name(w.cast.skill);
        let Some((actor, world, playing, _)) = unit(w.id) else {
            println!("906 cast {name} other player {} release dropped (the unit is not drawn)", w.id);
            continue;
        };
        if playing.as_deref() != Some(w.clip.as_str()) {
            println!("906 cast {name} other player {} release dropped (the unit no longer plays {})", w.id, w.clip);
            continue;
        }
        let c = crate::runcast::release_cast(&w.cast, actor.at());
        // The release's lateness: by the drawn clip time when it decided, else by the wall clock.
        let shift_s = drawn_t.map_or((now - w.press_t) as f32 - w.release_s, |t| t - w.release_s).max(0.0) + w.release_s;
        let part = crate::runcast::Part::Release { shift_s };
        println!("906 cast {name} other player {} release at {} {:.3} s (release time {:.3} s), from {:?}", w.id,
            if drawn_t.is_some() { "drawn clip time" } else { "wall clock since the clip start" }, drawn_t.map_or(now - w.press_t, |t| t as f64), w.release_s, c.origin);
        let mut caster = Caster::other(w.id, actor, world, &w.clip, c.skill);
        caster.local = w.local;
        attach_part(s, repo, &caster, &c, part, now);
    }
}

/// How a same-frames run starts its cast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Entry {
    /// Today's local path: `attach` at the press, `release_due` every frame.
    Today,
    /// [`attach_other`] with the local avatar's numbers (actor, transform, entry clip) as another unit.
    Other,
}

/// Support for the installed same-frames check (clientsorc step 1): resets the cast state and clock, casts
/// `skill` from `origin` at `target` with the local avatar and starts its effect through `entry`, then steps
/// `frames` frames of 1/60 s. Returns one line per frame: every draw (instance renumbered in order of first
/// appearance, record, simulation frame, live data).
pub fn cast_frames(streamer: &mut ParticleStreamer, avatars: &mut Avatars, repo: &Path, skill: u32, origin: [f32; 3], target: [f32; 3], entry: Entry, frames: usize) -> std::result::Result<Vec<String>, String> {
    for fx in streamer.casts.iter_mut() {
        fx.hard_kill();
    }
    streamer.casts.clear();
    clear_tickers();
    super::castapi::casteronly::reset_run();
    super::castapi::state::reset_groups();
    super::castapi::reset::drain_queues();
    crate::runcast::clear_waits();
    holy_bolt_overlay::clear();
    clear_other();
    CAST_COUNTER.store(0, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut clock) = CAST_CLOCK.lock() {
        *clock = None;
    }
    advance_clock(0.);
    const DT: f32 = 1. / 60.;
    avatars.set_player(origin, false, DT);
    match avatars.cast(skill, origin, target) {
        crate::map_avatar::CastOutcome::Started { .. } => {}
        other => return Err(format!("skill {skill}: {other:?}")),
    }
    let casts = avatars.take_casts();
    let [c]: [PendingCast; 1] = casts.try_into().map_err(|v: Vec<_>| format!("skill {skill}: {} casts taken", v.len()))?;
    // The other entry sees the local avatar as unit 7: its root and transform noted every frame, as the host does.
    const ID: u32 = 7;
    let note = |avatars: &Avatars| {
        let actor = avatars.active_actor();
        set_other_roots(world(actor).map(|w| (ID, actor.at(), w)));
    };
    match entry {
        Entry::Today => attach(streamer, repo, avatars, &c),
        Entry::Other => {
            note(avatars);
            let actor = avatars.active_actor();
            let world = world(actor).ok_or("no actor transform")?;
            let clip = avatars.skills(c.avatar).iter().find(|e| e.id == skill).and_then(|e| e.clip.as_ref()).map(|(_, clip)| clip.clone()).ok_or("no cast clip")?;
            attach_other(streamer, repo, &Caster::other(ID, actor, world, &clip, skill), &c);
        }
    }
    let view = glam::Mat4::IDENTITY.to_cols_array();
    let projection = glam::Mat4::from_scale(glam::Vec3::splat(1. / 256.)).to_cols_array();
    let mut order: Vec<u64> = Vec::new();
    let mut out = Vec::with_capacity(frames);
    for _ in 0..frames {
        advance_clock(DT);
        avatars.set_player(origin, false, DT);
        match entry {
            Entry::Today => super::release_due(streamer, repo, avatars),
            Entry::Other => {
                note(avatars);
                let a: &Avatars = avatars;
                release_due_other(streamer, repo, |id| {
                    let actor = a.active_actor();
                    (id == ID).then(|| world(actor).map(|w| (actor, w, actor.action().map(str::to_string), actor.action_time()))).flatten()
                });
            }
        }
        let now = clock(0.);
        let draws = streamer.select(now, &view, &projection, &mut ParticleFrameStats::default());
        let mut line = String::new();
        for d in draws {
            let i = order.iter().position(|x| *x == d.instance).unwrap_or_else(|| {
                order.push(d.instance);
                order.len() - 1
            });
            line.push_str(&format!("[{i} {} {} {:?}]", d.record, d.frame, d.data));
        }
        out.push(line);
    }
    Ok(out)
}


/// Support for the installed same-frames check (clientsorc step 1): for each skill, the local avatar's cast at
/// a point 30 HD ahead through today's local path and through [`attach_other`] with the local avatar's
/// numbers, `frames` frames each. Returns per skill (skill, frames, draws, the first differing frame or None).
/// Needs the installed game (`D2R_ROOT` = `root`, `D2R_GAME_FILES`) and packs the Sorceress cast entry into the
/// prepared cache (`D2R_PREPARED_DIR`) when it is missing.
pub fn same_frames(root: &Path, skills: &[u32], frames: usize) -> std::result::Result<Vec<(u32, usize, usize, Option<usize>)>, String> {
    d2r_assets::gamefiles::init_from_env().map_err(|e| e.to_string())?;
    // The connected client's cost rule: the server owns the resources (no local rank or mana withholds a release).
    crate::map_player_hit::set_server_owned_resources(true);
    let mut catalogue = Catalogue { effects: BTreeMap::new() };
    extend_catalogue(&mut catalogue, root);
    let mut assets = d2r_assets::source::ExtractedFolder::new(root.join(EXTRACTED)).map_err(|e| e.to_string())?;
    let mut avatars = Avatars::load(&mut assets).map_err(|e| e.to_string())?;
    apply(&mut avatars);
    let mut streamer = ParticleStreamer::new(Arc::new(catalogue), BTreeMap::new()).map_err(|e| e.to_string())?;
    let (origin, target) = ([129., 0., 129.], [129., 0., 159.]);
    let mut out = Vec::new();
    for &skill in skills {
        let today = cast_frames(&mut streamer, &mut avatars, root, skill, origin, target, Entry::Today, frames)?;
        let other = cast_frames(&mut streamer, &mut avatars, root, skill, origin, target, Entry::Other, frames)?;
        let draws = today.iter().map(|l| l.matches('[').count()).sum();
        let first = today.iter().zip(&other).position(|(a, b)| a != b);
        if let Some(i) = first {
            println!("same_frames skill {skill} frame {i} differs:\n today {}\n other {}", &today[i][..today[i].len().min(600)], &other[i][..other[i].len().min(600)]);
        }
        out.push((skill, frames, draws, first));
    }
    Ok(out)
}

/// Another player's cast rate from its faster cast rate (FCR, `item_fastercastrate` stat 105 summed over its worn
/// items): the factor its cast clip would play faster than at FCR 0. Source: the classic cast-mode update of the
/// pinned legacy reconstruction (`classfx::holy_bolt::sc_cycle_ticks`): effective FCR = floor(120 FCR /
/// (120 + FCR)), the Q8 frame increment = speed x min(100 + effective, 175) / 100 per game update. HYPOTHESIS: the HD
/// cast clip of another player scales by the same factor; the pose clock that would apply it is clientmove's
/// (`OtherPlayerPose::Cast` carries no rate), and the server's stats of other players' items are clientmove's
/// HYPOTHESIS too. Unused until that clock takes a rate (FROM note in the wiki).
pub fn other_cast_rate(faster_cast_rate: u32) -> f32 {
    let effective = if faster_cast_rate == 0 { 0 } else { 120 * faster_cast_rate / (faster_cast_rate + 120) };
    (100 + effective).min(175) as f32 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: u32, generation: u32, x: f32) -> (u32, Option<u32>, [f32; 3], [f32; 16]) {
        (id, Some(generation), [x, 1., 2.], glam::Mat4::IDENTITY.to_cols_array())
    }

    #[test]
    fn item_release_is_independent_of_the_pose() {
        let world = glam::Mat4::IDENTITY.to_cols_array();
        let item = Caster::item(2, world, 0.0, 48, 5);
        assert_eq!(item.item_release().unwrap().time, 0.0);
        assert!(item.local_player().item_release().unwrap().bone.is_empty());
        assert!(Caster::shaped(2, world, "", 0.0, 0.0, 48).item_release().is_none());
    }

    #[test]
    fn item_rank_restores_the_outer_scope_on_failure() {
        use crate::classfx::war_cry_presentation::local_level;
        let world = glam::Mat4::IDENTITY.to_cols_array();
        let outer = Caster::item(2, world, 0.0, 48, 5);
        let inner = Caster::item(2, world, 0.0, 48, 20);
        assert!(outer.with_item_rank(36, |_| unreachable!()).is_none());
        let before = local_level(48);
        outer.with_item_rank(48, |_| {
            assert_eq!(local_level(48), Some(5));
            let failed = inner.with_item_rank(48, |_| {
                assert_eq!(local_level(48), Some(20));
                Err::<(), _>("unavailable plan")
            });
            assert_eq!(failed, Some(Err("unavailable plan")));
            assert_eq!(local_level(48), Some(5));
        }).unwrap();
        assert_eq!(local_level(48), before);
    }

    #[test]
    fn tracked_root_follows_only_one_continuous_assignment() {
        let mut frame = RootFrame::empty();
        assert!(frame.capture(9).is_none());
        let local = sample(8, 0, 0.);
        frame.replace(None, drawn_roots([local, sample(9, 3, 10.)]));
        let observer = frame.capture(8).unwrap();
        let link = frame.capture(9).unwrap();
        let cloud = frame.capture(9).unwrap();
        frame.replace(None, drawn_roots([sample(8, 0, 1.), sample(9, 3, 11.), sample(9, 3, 12.)]));
        assert_eq!(frame.position(&observer), Some([1., 1., 2.]));
        assert_eq!(frame.position(&link), Some([12., 1., 2.]));
        assert_eq!(frame.position(&cloud), frame.position(&link));

        // New assignment in the same frame, then a later return of the old number.
        frame.replace(None, drawn_roots([local, sample(9, 4, 20.)]));
        assert_eq!(frame.position(&link), None);
        let fresh = frame.capture(9).unwrap();
        assert_eq!(frame.position(&fresh), Some([20., 1., 2.]));
        frame.replace(None, drawn_roots([local]));
        frame.replace(None, drawn_roots([local, sample(9, 4, 21.)]));
        assert_eq!(frame.position(&fresh), None);
        frame.replace(None, drawn_roots([local, sample(9, 3, 22.)]));
        assert_eq!(frame.position(&cloud), None);
        assert_eq!(frame.position(&observer), Some(local.2));
    }

    #[test]
    fn tracked_root_rejects_ambiguous_frames_and_session_reuse() {
        let mut frame = RootFrame::empty();
        let first = RootPublisher::default();
        let second = RootPublisher::default();
        let actor = sample(9, 3, 10.);
        frame.replace(Some(&first.0), drawn_roots([actor]));
        let old = frame.capture(9).unwrap();
        frame.replace(Some(&second.0), drawn_roots([actor]));
        assert_eq!(frame.position(&old), None);
        let current = frame.capture(9).unwrap();
        drop(second);
        assert_eq!(frame.position(&current), None);
        assert!(frame.capture(9).is_none());
        frame.replace(None, drawn_roots([actor]));
        let active = frame.capture(9).unwrap();
        frame = RootFrame::empty();
        frame.replace(None, drawn_roots([actor]));
        assert_eq!(frame.position(&active), None);
        frame.replace(None, drawn_roots([actor, sample(9, 4, 12.)]));
        assert!(frame.capture(9).is_none());
        frame.replace(None, drawn_roots([sample(9, 4, f32::NAN)]));
        assert!(frame.capture(9).is_none());
    }

    /// The release of another player's cast follows its drawn clip clock: a pose that joined the clip 0.2 s in
    /// releases when the drawn clip time reaches the release time, not `release_s` after the effect start; without a
    /// drawn time the wall rule counts from the clip start (`press_t` = start time - joined).
    #[test]
    fn other_release_follows_the_drawn_clip_time() {
        // Release time 0.35 s; the effect started at wall time 10.0 with the pose 0.2 s into the clip.
        let (start, joined, release_s) = (10.0f64, 0.2f32, 0.35f32);
        let press_t = start - joined as f64;
        assert!(!release_due(start + 0.10, press_t, release_s, Some(0.30)));
        assert!(release_due(start + 0.15, press_t, release_s, Some(0.35)));
        // The wall rule from the clip start: due 0.15 s after the effect start, not 0.35 s.
        assert!(!release_due(start + 0.14, press_t, release_s, None));
        assert!(release_due(start + 0.15, press_t, release_s, None));
        // A clip played faster (drawn time ahead of the wall clock) releases earlier by its own clock.
        assert!(release_due(start + 0.05, press_t, release_s, Some(0.36)));
    }

    /// FCR -> rate by the reconstruction's breakpoint arithmetic: 0 -> 1.0, 20 -> 1.17 (eff 17), 200 -> 1.75 (eff 75,
    /// the 175 cap), and the cap holds for any larger FCR.
    #[test]
    fn other_cast_rate_from_faster_cast_rate() {
        assert_eq!(other_cast_rate(0), 1.0);
        assert!((other_cast_rate(20) - 1.17).abs() < 1e-6);
        assert!((other_cast_rate(200) - 1.75).abs() < 1e-6);
        assert!((other_cast_rate(1000) - 1.75).abs() < 1e-6);
    }
}
