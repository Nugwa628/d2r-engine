//! The two selected S4/S5 composite parts each own their effect for the drawn actor's lifetime.
use super::{FRIENDLY_BIT, ROSTER};
use crate::map_actor::ActorSet;
use crate::map_cows::{ItemVfx, item_vfx, rotation_of};
use crate::map_particles::cast::{CastFx, MissilePlan, Read};
use crate::map_particles::castapi::{EffectMotion, EffectUnit, diabclip::clip_plan};
use crate::prepared::packaging::{FollowTrack, SimulationHost, EffectSpec, follow_poses};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, Weak};

const ENTITY: &str = "data/hd/character/enemy/necromage.json";
const BASE: u32 = 0x1160_b500;
type Matrix = [f32; 16];
type Sources = BTreeMap<String, Arc<[ItemVfx; 2]>>;
static SOURCES: LazyLock<Mutex<Sources>> = LazyLock::new(Default::default);
static PENDING: Mutex<Vec<(Weak<Pair>, usize)>> = Mutex::new(Vec::new());

fn source(bytes: &[u8]) -> Result<Sources, String> {
    let def: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let effects = item_vfx(bytes)?;
    let mut parts = BTreeMap::<String, [Option<ItemVfx>; 2]>::new();
    for entity in def["entities"].as_array().ok_or("missing mage entities")? {
        let Some(part) = entity["components"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["type"] == "UnitPartComponent")
        else {
            continue;
        };
        let hand = match part["part"].as_str() {
            Some("special4") => 0,
            Some("special5") => 1,
            _ => continue,
        };
        let code = part["variant"]
            .as_str()
            .ok_or("missing mage wrist variant")?;
        let Some(effect) = effects.iter().find(|fx| entity["name"] == fx.entity) else {
            continue;
        };
        if effect.target_bone.is_empty() || !effect.hard_kill {
            return Err(format!("unsupported mage wrist binding for {code}"));
        }
        if parts.entry(code.to_owned()).or_default()[hand]
            .replace(effect.clone())
            .is_some()
        {
            return Err(format!("duplicate mage wrist {code}, slot {hand}"));
        }
    }
    parts
        .into_iter()
        .map(|(code, hands)| {
            let [Some(right), Some(left)] = hands else {
                return Err(format!("incomplete mage wrists {code}"));
            };
            if right.program != left.program {
                return Err(format!("unpaired mage wrist programs for {code}"));
            }
            Ok((code, Arc::new([right, left])))
        })
        .collect()
}

pub(super) fn plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    let sources = read(ENTITY).and_then(|bytes| source(&bytes));
    let mut table = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    table.clear();
    match sources {
        Err(e) => vec![(BASE, Err(e))],
        Ok(sources) => {
            *table = sources;
            table
                .iter()
                .enumerate()
                .map(|(i, (code, pair))| {
                    let key = BASE + i as u32;
                    let mut plan = clip_plan(
                        key,
                        &format!("necromage-wrists-{code}"),
                        &pair[0].program,
                        0.,
                    );
                    plan.entity = ENTITY.into();
                    (key, Ok(plan))
                })
                .collect()
        }
    }
}

pub(in crate::map_cows) struct Pair {
    effects: Arc<[ItemVfx; 2]>,
    bones: [usize; 2],
    worlds: Mutex<[Matrix; 2]>,
}

impl Pair {
    fn worlds(
        effects: &[ItemVfx; 2],
        bones: [usize; 2],
        pose: &[Matrix],
        unit: &Matrix,
    ) -> Option<[Matrix; 2]> {
        let hand = |i: usize| {
            Some(d2r_animation::multiply(
                &effects[i].local,
                &d2r_animation::multiply(pose.get(bones[i])?, unit),
            ))
        };
        Some([hand(0)?, hand(1)?])
    }
    fn bind(
        effects: Arc<[ItemVfx; 2]>,
        set: &ActorSet,
        pose: &[Matrix],
        unit: &Matrix,
    ) -> Option<Arc<Self>> {
        let bones = [
            set.bone_index(&effects[0].target_bone)?,
            set.bone_index(&effects[1].target_bone)?,
        ];
        let worlds = Self::worlds(&effects, bones, pose, unit)?;
        Some(Arc::new(Self {
            effects,
            bones,
            worlds: Mutex::new(worlds),
        }))
    }
}

pub(in crate::map_cows) fn stage(
    owner: &mut Option<Arc<Pair>>,
    id: u64,
    set: &ActorSet,
    pose: &[Matrix],
    unit: &Matrix,
) {
    if let Some(pair) = owner {
        if let Some(worlds) = Pair::worlds(&pair.effects, pair.bones, pose, unit) {
            *pair.worlds.lock().unwrap_or_else(|e| e.into_inner()) = worlds;
        }
        return;
    }
    let effects = {
        let roster = ROSTER.lock().unwrap_or_else(|e| e.into_inner());
        let Some(actor) = roster.actors.unit(id & !FRIENDLY_BIT) else {
            return;
        };
        let kind = roster.actors.kind(actor.kind);
        let Some(code) = actor.component_code(kind, 11) else {
            return;
        };
        if actor.component_code(kind, 12) != Some(code) {
            return;
        }
        SOURCES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(code)
            .cloned()
    };
    let Some(effects) = effects else { return };
    let Some(pair) = Pair::bind(effects, set, pose, unit) else {
        return;
    };
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend([0, 1].map(|i| (Arc::downgrade(&pair), i)));
    *owner = Some(pair);
}

/// Stage the elemental wrist flames (`vfx_skmage_*_wrist.particles`)
/// on a connected server `necromage` unit using its confirmed `0xAC` `special4` / `special5` part code.
pub(in crate::map_cows) fn stage_external(
    owner: &mut Option<Arc<Pair>>,
    external_key: u64,
    set: &ActorSet,
    pose: &[Matrix],
    unit: &Matrix,
) {
    if let Some(pair) = owner {
        if let Some(worlds) = Pair::worlds(&pair.effects, pair.bones, pose, unit) {
            *pair.worlds.lock().unwrap_or_else(|e| e.into_inner()) = worlds;
        }
        return;
    }
    let code = crate::map_external_units::with_external_units(|store| {
        let u = store.get(external_key)?;
        let parts = u.parts.as_ref()?;
        parts.code("special4").or_else(|| parts.code("special5")).map(str::to_owned)
    });
    let Some(code) = code else { return };
    let Some(effects) = SOURCES.lock().unwrap_or_else(|e| e.into_inner()).get(&code).cloned() else {
        return;
    };
    let Some(pair) = Pair::bind(effects, set, pose, unit) else {
        return;
    };
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend([0, 1].map(|i| (Arc::downgrade(&pair), i)));
    *owner = Some(pair);
}

/// The raised mage's monstats row and its HD actor directory (the live draw keys the wrists on
/// `monstats == "necromage"`, map_cows `stage` caller).
const MONSTATS: &str = "necromage";
const HD_DIR: &str = "necromage";
type Pose = ([f32; 3], [f32; 4]);

/// Generation of the pose-track set the capacity hosts replay. The tracks derive from
/// installed files and this producer's code, and the cast entry key names the installed files only through the rule
/// token (`wrist_capacity_params`), so a producer change that alters the track set (and so possibly the most-live
/// slot counts) with unchanged installed files raises this number.
/// - 1: single-mode tracks (4f6832e0d live modes and knockback slides; b50fa5578 shared tracks). Keyed without a
///   token: the key of every entry packed before the transitions.
/// - 2: plus the live mode-transition sequences (03e22bdc3 `live_sequences`).
pub(crate) const TRACKS_GENERATION: u32 = 2;

/// Cast entry key token of [`TRACKS_GENERATION`], only for entries that pack these plans with capacity hosts:
/// the wrist plans join the cast pack through `map_monster_missile::plans` (empty unless `on`, read on
/// every call like `params`) and `death_fx::plans`, and get hosts only while `wrist_capacity_on`. Every other
/// entry, and generation 1, adds nothing, so their keys stay as they were.
pub(crate) fn wrist_tracks_params() -> String {
    if TRACKS_GENERATION > 1 && crate::prepared::packaging::wrist_capacity_on() && crate::map_monster_missile::on() {
        format!(" wrist-tracks{TRACKS_GENERATION}")
    } else {
        String::new()
    }
}

/// The moving-owner
/// capacity hosts of one raised Skeleton Mage wrist plan, one `FollowTrack` per (live mode clip,
/// root motion, hand). Every other plan gets none. The poses are the live drive of [`Follow`]
/// replayed off line: both hands are `Pair::worlds` of the installed necromage actor
/// (`load_actor_tier`, the companion clip set and stance binding) under the unit world of
/// `KindActors::world`; clip time follows `cow_clip_t` at the live companion rate 1
/// (looping modes wrap, one-shots hold, Dead holds 0). The clips are those of the modes the live
/// companion path enters ([`live_modes`]); Walk and Knockback move the root by their source
/// rules ([`live_roots`]). No trajectory or speed is authored here.
pub(crate) fn wrist_capacity_hosts(
    read: Read,
    plan: &MissilePlan,
    spec: &EffectSpec,
) -> Vec<SimulationHost> {
    if plan.entity != ENTITY {
        return Vec::new();
    }
    match capacity_tracks(read, &plan.program, spec.frames) {
        Ok(tracks) => tracks
            .into_iter()
            .map(|(source, poses)| {
                SimulationHost(Arc::new(FollowTrack {
                    sim: spec.sim.clone(),
                    poses: poses.into(),
                    source,
                }))
            })
            .collect(),
        Err(e) => {
            eprintln!(
                "raised mage wrist capacity {}: {e}; no capacity hosts",
                plan.program
            );
            Vec::new()
        }
    }
}

/// One element's (source label, shared pose track) pairs; see [`element_tracks`].
type Tracks = Vec<(String, Arc<[Pose]>)>;
/// prep integration (wristcap candidate): the cast job loop asks once per wrist element (pos / cld / fir / lht),
/// but all four bind the same installed actor, clips and hand bones. The first ask samples every element and keeps
/// `Weak` tracks keyed by the installed bytes they derive from (entity, monstats, monstats2, skills) and the frame
/// count; the other elements reuse the live `Arc`s held by the earlier jobs' hosts. Nothing outlives the pack jobs.
static TRACKS: Mutex<Option<([u8; 32], usize, BTreeMap<String, Vec<(String, Weak<[Pose]>)>>)>> =
    Mutex::new(None);

/// The (source label, pose track) pairs of [`wrist_capacity_hosts`]; empty for a program that
/// is not one of the installed necromage wrists.
fn capacity_tracks(read: Read, program: &str, frames: usize) -> Result<Tracks, String> {
    use sha2::{Digest, Sha256};
    let entity = read(ENTITY)?;
    let mut h = Sha256::new();
    h.update((entity.len() as u64).to_le_bytes());
    h.update(&entity);
    for table in ["monstats", "monstats2", "skills"] {
        let bytes = read(&format!("data/global/excel/{table}.txt"))?;
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
    }
    let key: [u8; 32] = h.finalize().into();
    let mut memo = TRACKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, n, elements)) = memo.as_ref() {
        if *k == key && *n == frames {
            let Some(tracks) = elements.get(program) else { return Ok(Vec::new()) };
            let live: Option<Tracks> = tracks.iter().map(|(s, w)| Some((s.clone(), w.upgrade()?))).collect();
            if let Some(live) = live {
                return Ok(live);
            }
        }
    }
    let elements = element_tracks(read, &entity, frames)?;
    let weak = elements
        .iter()
        .map(|(p, t)| (p.clone(), t.iter().map(|(s, a)| (s.clone(), Arc::downgrade(a))).collect()))
        .collect();
    *memo = Some((key, frames, weak));
    Ok(elements.get(program).cloned().unwrap_or_default())
}

/// Every wrist element's tracks from one actor load: per (live mode clip, root motion, hand), elements with the
/// same hand bones and entity locals share one sampled track.
fn element_tracks(
    read: Read,
    entity: &[u8],
    frames: usize,
) -> Result<BTreeMap<String, Tracks>, String> {
    use crate::map_actor::{MODEL_FORWARD, actor_world, facing_yaw};
    use crate::map_units::UnitKind;
    let elements = source(entity)?;
    let table = |name: &str| {
        read(&format!("data/global/excel/{name}.txt"))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    let (monstats, monstats2) = (table("monstats")?, table("monstats2")?);
    let (mut kind, _) = crate::map_monsters::kind_from_tables(
        UnitKind::blank(MONSTATS, HD_DIR),
        &monstats,
        &monstats2,
    );
    // Body tier 0: the tiers select mesh variants of the same entity skeleton and clips.
    let (set, clips) = super::load_actor_tier(read, &mut kind, entity, ENTITY, 0)?;
    // KindActors::world(facing 0, at): facing 0 walks along +X ([cos, 0, sin] of the facing).
    let scale = super::super::root_scale(entity)?;
    let yaw = facing_yaw(set.root_rotation, MODEL_FORWARD, [1., 0., 0.])
        .map_err(|e| format!("{e:?}"))?;
    let unit = |at: [f32; 3]| -> Result<Matrix, String> {
        let w = actor_world(set.root_rotation, yaw, at).map_err(|e| format!("{e:?}"))?;
        let [sx, sy, sz] = scale;
        Ok(if [sx, sy, sz].iter().all(|s| (s - 1.0).abs() < 1e-6) {
            w
        } else {
            d2r_animation::multiply(
                &[sx, 0., 0., 0., 0., sy, 0., 0., 0., 0., sz, 0., 0., 0., 0., 1.],
                &w,
            )
        })
    };
    // Walk: the companion step speed (companions.rs `next_step`: velocity x movement_rate x walk_rate
    // x HD_PER_S_PER_VELOCITY; movement_rate and walk_rate are 1 for a raised mage).
    let walk_hd_per_s = kind.velocity * crate::map_monsters::HD_PER_S_PER_VELOCITY;
    // Chill: the roster advances companion clips with `advance_rated` at rate 1 except the golem's
    // movement rate and the goat's clip rate, and `next_step` has no chill factor, so a raised
    // mage's live clip and step rates are 1 (no chilled track).
    let knock = crate::map_knockback::KnockKind::from_tables(&monstats, &monstats2, MONSTATS)?;
    let modes = live_modes(read, &knock)?;
    let roots = live_roots(&knock, walk_hd_per_s, frames);
    // Mode transitions: the live wrist instance outlives mode changes, so the clip
    // sequences of [`live_sequences`] replay the live mode state machine over the installed clips.
    let duration_of = |mode: crate::map_units::UnitMode| -> Option<f32> {
        clips.iter().any(|c| c == mode.clip()).then(|| set.duration(mode.clip()).ok()).flatten()
    };
    let spawn = modes
        .iter()
        .copied()
        .find(|m| matches!(m, crate::map_units::UnitMode::Skill1 | crate::map_units::UnitMode::Skill3));
    let sequences = live_sequences(walk_hd_per_s, &duration_of, spawn, frames);
    // (hand bones, entity locals) -> per (clip or sequence, root) both hands' tracks, sampled once:
    // (label head, label tail, both hands' tracks).
    type Binding = ([usize; 2], [[u32; 16]; 2]);
    type Sampled = (String, String, [Arc<[Pose]>; 2]);
    let mut sampled: BTreeMap<Binding, Vec<Sampled>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for (code, effects) in &elements {
        let bone = |i: usize| {
            set.bone_index(&effects[i].target_bone)
                .ok_or_else(|| format!("no bone {}", effects[i].target_bone))
        };
        let bones = [bone(0)?, bone(1)?];
        let binding: Binding = (bones, [0, 1].map(|i| effects[i].local.map(f32::to_bits)));
        if !sampled.contains_key(&binding) {
            // Per frame (mode, clip clock, root +X) -> both hands' pose tracks. The clip clock goes
            // through the live draw rule `cow_clip_t` (looped wrap, one-shot hold, Dead at 0).
            let sample = |track: &mut dyn Iterator<Item = (crate::map_units::UnitMode, f32, f32)>|
             -> Result<[Arc<[Pose]>; 2], String> {
                let mut worlds: [Vec<Matrix>; 2] = Default::default();
                for (mode, clock, x) in track {
                    let clip = mode.clip();
                    let duration = set.duration(clip).map_err(|e| format!("{clip}: {e:?}"))?;
                    let t = super::super::cow_clip_t(mode, clock, duration);
                    let pose = set
                        .pose_matrices(clip, t)
                        .map_err(|e| format!("{clip} at {t}: {e:?}"))?;
                    let hands = Pair::worlds(effects, bones, &pose.world, &unit([x, 0., 0.])?)
                        .ok_or_else(|| format!("{clip}: wrist bones outside the pose"))?;
                    for hand in 0..2 {
                        worlds[hand].push(hands[hand]);
                    }
                }
                Ok([0, 1].map(|hand| Arc::<[Pose]>::from(follow_poses(&worlds[hand], &rotation_of))))
            };
            let mut per_clip = Vec::new();
            for clip in &clips {
                let Some(&mode) = modes.iter().find(|m| m.clip() == clip) else {
                    continue;
                };
                let duration = set.duration(clip).map_err(|e| format!("{clip}: {e:?}"))?;
                // A mode with its own root motion (Walk, Knockback) uses it; every other mode stands still
                // (roots[0]).
                let own: Vec<&(String, Root)> = roots.iter().filter(|(_, r)| r.mode == mode).collect();
                let chosen = if own.is_empty() { vec![&roots[0]] } else { own };
                for (root, back) in chosen {
                    let tracks = sample(&mut (0..frames).map(|f| (mode, f as f32 / 60., back.x[f])))?;
                    let head = format!(
                        "{clip} ({duration} s, {})",
                        if mode.looped() { "looped" } else { "once" }
                    );
                    per_clip.push((head, root.clone(), tracks));
                }
            }
            for seq in &sequences {
                let tracks = sample(&mut seq.frames.iter().copied())?;
                per_clip.push((format!("sequence {}", seq.label), String::new(), tracks));
            }
            sampled.insert(binding, per_clip);
        }
        let mut tracks = Vec::new();
        for (head, root, poses) in &sampled[&binding] {
            for (hand, poses) in poses.iter().enumerate() {
                tracks.push((
                    format!("{ENTITY} {code} {head} hand {hand} {}{root}", effects[hand].target_bone),
                    poses.clone(),
                ));
            }
        }
        out.insert(effects[0].program.clone(), tracks);
    }
    Ok(out)
}

/// The modes the live companion path enters for a raised mage (source reading):
/// - spawn: skills.txt `summode` of the skill that summons `necromage` (companions.rs `spec.spawn`:
///   S1 -> Skill1, S3 -> Skill3, NU -> Neutral; Raise Skeletal Mage has S1);
/// - Neutral, Walk and Attack1 from the companion step (`shoot` for skill 80 is Attack1; Attack2 is
///   only set for skill 376);
/// - GetHit from the roster registry's damage path (`UnitRegistry` hit recovery), when the
///   installed monstats2 has `mGH`; Death and Dead;
/// - Knockback when monstats2 has `mKB` and `mGH`, by the classic monster rule ([`live_roots`]).
///
/// Not entered: Run (installed monstats2 `mRN` is empty and no companion code sets Run), Block (the
/// companion clip set has no block clip and `set_mode` refuses Block without one), Cast (no SC).
fn live_modes(
    read: Read,
    knock: &crate::map_knockback::KnockKind,
) -> Result<Vec<crate::map_units::UnitMode>, String> {
    use crate::map_units::UnitMode as Mode;
    use d2r_game::skills::Tsv;
    let skills = Tsv::parse(&read("data/global/excel/skills.txt")?);
    let mut modes = vec![Mode::Neutral, Mode::Walk, Mode::Attack1, Mode::Death, Mode::Dead];
    for row in skills.rows.iter().filter(|r| skills.get(r, "summon").eq_ignore_ascii_case(MONSTATS)) {
        match skills.get(row, "summode") {
            "S1" => modes.push(Mode::Skill1),
            "S3" => modes.push(Mode::Skill3),
            _ => {}
        }
    }
    if knock.has_gh {
        modes.push(Mode::GetHit);
        if knock.has_kb {
            modes.push(Mode::Knockback);
        }
    }
    modes.dedup();
    Ok(modes)
}

/// One root motion of a raised mage: the mode it belongs to and the per-frame root position along
/// +X of the facing-0 unit (the facing points at +X).
struct Root {
    mode: crate::map_units::UnitMode,
    x: Vec<f32>,
}

/// The root motions: still (every mode without its own), Walk at the companion step speed, and the
/// Knockback slides. Knockback (classic monster rule; a raised mage is a monster unit, installed
/// `mKB` and `mGH` set): `map_knockback` `knockback_target` (end cell `(dist >> 1) + 1`
/// sub-tiles away from the attacker) and `slide_step` at `KNOCKBACK_HD_PER_S`, facing the
/// attacker, so the root slides backward (-X). The attacker straight ahead gives the axial slide and
/// one on a diagonal the longer diagonal slide; an open grid (a wall ends the slide early, a prefix of
/// these tracks). The viewer's knockback consumer currently serves the monster registry only, so a
/// companion is not knocked back live yet; the hosts keep the classic capacity.
fn live_roots(
    knock: &crate::map_knockback::KnockKind,
    walk_hd_per_s: f32,
    frames: usize,
) -> Vec<(String, Root)> {
    use crate::map_knockback::{knockback_target, slide_step};
    use crate::map_units::UnitMode as Mode;
    use d2r_game::path::centre_of;
    let mut roots = vec![
        (String::new(), Root { mode: Mode::Neutral, x: vec![0.; frames] }),
        (
            format!(", root +X {walk_hd_per_s} HD/s"),
            Root {
                mode: Mode::Walk,
                x: (0..frames).map(|f| walk_hd_per_s * f as f32 / 60.).collect(),
            },
        ),
    ];
    if knock.has_kb && knock.has_gh {
        let start = [100, 100];
        for (name, dir) in [("axial", [1, 0]), ("diagonal", [1, 1])] {
            let attacker = [start[0] + 8 * dir[0], start[1] + 8 * dir[1]];
            let (from, to) = (
                centre_of(start),
                centre_of(knockback_target(start, attacker, knock.distance())),
            );
            let mut at = from;
            let x = (0..frames)
                .map(|f| {
                    if f > 0 {
                        at = slide_step(at, to, 1. / 60.).0;
                    }
                    -((at[0] - from[0]).powi(2) + (at[1] - from[1]).powi(2)).sqrt()
                })
                .collect::<Vec<f32>>();
            let length = -x.last().copied().unwrap_or(0.);
            roots.push((
                format!(", {name} knockback slide {length} HD back"),
                Root { mode: Mode::Knockback, x },
            ));
        }
    }
    roots
}

/// One live mode sequence of a raised mage: per pack frame (mode, clip clock, root +X).
struct Seq {
    label: String,
    frames: Vec<(crate::map_units::UnitMode, f32, f32)>,
}

/// What the companion step asks for while the unit is in a looped mode (see [`live_sequences`]).
#[derive(Clone, Copy)]
enum Script {
    /// Walk (the follow step moved) for the first `n` frames, then Attack1 (target in sight) on
    /// every step that finds the unit in a looped mode.
    WalkThenAttack(usize),
    /// One Attack1, then Walk (target gone, follow the owner).
    AttackThenWalk,
    /// Spawned in its summode clip, then Walk (follow the owner).
    SpawnThenWalk,
}

/// The live wrist instance (`Follow`, one per `Pair`) is not restarted when the
/// companion changes mode, so particles of one clip are still alive in the next. The single-mode hosts
/// start a fresh instance per clip and miss that overlap. These sequences replay the live mode state
/// machine for a raised Skeletal Mage (skill 80) over the installed clips, frame by frame at the pack
/// rate (1/60 s):
/// - step (companions.rs `tick` pet loop) only while the mode is looped (Neutral, Walk); a moved
///   follow step sets Walk and moves the root at the companion step speed; a target in sight sets
///   Attack1 (skill 80 shoots; no `p.wait` and no 20 % neutral roll for skill 80);
/// - `UnitRegistry::set_mode` restarts the clip clock at 0 (no-op for the same looped mode);
///   clips cut hard (crossfades UNRESOLVED in the viewer and not modelled);
/// - `advance_rated` (rate 1 for a raised mage) then adds the frame time; looped clips wrap, an
///   ended one-shot becomes Neutral at 0, so one Neutral frame lies between repeated attacks.
///
/// The step happens on whatever walk frame the target comes into sight, so Walk -> Attack1 is
/// sampled at four walk clip phases after one whole walk cycle (`WALK_PHASES`, HOST POLICY
/// coverage sampling, not an animation input): walk for (1 + k/4) installed walk durations, then the
/// live attack loop. The other two sequences have no free timing: attack once, then walk; spawn clip,
/// then walk. The facing is kept (target straight ahead on the walk line); a turn toward an off-line
/// target is not covered (any angle is possible). Hits (GetHit / Knockback) interrupt at any time and
/// are not sequenced.
fn live_sequences(
    walk_hd_per_s: f32,
    duration_of: &dyn Fn(crate::map_units::UnitMode) -> Option<f32>,
    spawn: Option<crate::map_units::UnitMode>,
    frames: usize,
) -> Vec<Seq> {
    use crate::map_units::UnitMode as Mode;
    const WALK_PHASES: usize = 4;
    const DT: f32 = 1. / 60.;
    let run = |script: Script, initial: Mode| -> Option<Vec<(Mode, f32, f32)>> {
        let (mut mode, mut clock, mut x, mut attacked) = (initial, 0f32, 0f32, false);
        let mut out = Vec::with_capacity(frames);
        for f in 0..frames {
            if mode.looped() {
                let want = match script {
                    Script::WalkThenAttack(n) if f < n => Mode::Walk,
                    Script::WalkThenAttack(_) => Mode::Attack1,
                    Script::AttackThenWalk if !attacked => Mode::Attack1,
                    Script::AttackThenWalk | Script::SpawnThenWalk => Mode::Walk,
                };
                match want {
                    Mode::Walk => x += walk_hd_per_s * DT,
                    _ => attacked = true,
                }
                if want != mode || !want.looped() {
                    mode = want;
                    clock = 0.;
                }
            }
            clock += DT;
            let d = duration_of(mode)?;
            if mode.looped() {
                if d > 0. {
                    clock %= d;
                }
            } else if clock >= d {
                mode = Mode::Neutral;
                clock = 0.;
            }
            out.push((mode, clock, x));
        }
        Some(out)
    };
    let mut seqs = Vec::new();
    if let (Some(walk), Some(attack)) = (duration_of(Mode::Walk), duration_of(Mode::Attack1)) {
        for k in 0..WALK_PHASES {
            let n = (walk * (1. + k as f32 / WALK_PHASES as f32) / DT).round() as usize;
            if let Some(frames) = run(Script::WalkThenAttack(n), Mode::Neutral) {
                seqs.push(Seq {
                    label: format!(
                        "walk {n} frames ({}/{WALK_PHASES} walk cycles of {walk} s, root +X {walk_hd_per_s} HD/s) -> attack1 loop ({attack} s, one neutral frame between)",
                        WALK_PHASES + k
                    ),
                    frames,
                });
            }
        }
        if let Some(frames) = run(Script::AttackThenWalk, Mode::Neutral) {
            seqs.push(Seq {
                label: format!("attack1 once ({attack} s) -> neutral frame -> walk, root +X {walk_hd_per_s} HD/s"),
                frames,
            });
        }
    }
    if let Some(spawn) = spawn.filter(|_| duration_of(Mode::Walk).is_some()) {
        if let (Some(d), Some(frames)) = (duration_of(spawn), run(Script::SpawnThenWalk, spawn)) {
            seqs.push(Seq {
                label: format!("{} spawn ({d} s) -> neutral frame -> walk, root +X {walk_hd_per_s} HD/s", spawn.clip()),
                frames,
            });
        }
    }
    seqs
}

#[cfg(test)]
pub(super) fn check_installed(read: Read, set: &ActorSet) {
    let prepared = plans(read);
    assert_eq!(prepared.len(), 4);
    assert!(prepared.iter().all(|(_, p)| p.is_ok()));
    let defs = source(&read(ENTITY).unwrap()).unwrap();
    let start = set.pose_matrices("attack1", 0.).unwrap();
    let contact = set.pose_matrices("attack1", 0.4).unwrap();
    let mut root = d2r_animation::identity();
    root[12..15].copy_from_slice(&[6., 3., 12.]);
    for (code, fragment) in [
        ("pos", "pois1"),
        ("cld", "cold1"),
        ("fir", "fire1"),
        ("lht", "ltng"),
    ] {
        let source = defs[code].clone();
        assert!(
            source[0]
                .program
                .ends_with(&format!("vfx_skmage_{fragment}_wrist.particles"))
        );
        assert_eq!(
            [
                source[0].target_bone.as_str(),
                source[1].target_bone.as_str()
            ],
            ["R_weapon_attach", "L_weapon_attach"]
        );
        let program =
            d2r_particles::pvm::EffectProgram::bind(&read(&source[0].program).unwrap()).unwrap();
        let program = Arc::new(program);
        let pair = Pair::bind(source, set, &start.world, &root).unwrap();
        let initial = *pair.worlds.lock().unwrap();
        assert_ne!(initial[0][12..15], initial[1][12..15]);
        let followers = [0, 1].map(|i| Follow {
            owner: Arc::downgrade(&pair),
            hand: i,
            initial: initial[i],
        });
        assert!(
            followers
                .iter()
                .all(|f| f.path(0.).0 == [0.; 3] && f.end_s().is_none())
        );
        let second = Pair::worlds(&pair.effects, pair.bones, &contact.world, &root).unwrap();
        *pair.worlds.lock().unwrap() = second;
        for i in 0..2 {
            let motion = &followers[i];
            assert!(motion.path(0.4).0.iter().any(|v| v.abs() > 0.001));
            assert_eq!(motion.rotation_at(0.4), Some(rotation_of(&second[i])));
            let mut instance = crate::map_particles::cast::new_instance(
                program.clone(),
                Default::default(),
            )
            .unwrap();
            let mut peak = 0;
            for frame in 0..60 {
                let age = frame as f32 / 60.;
                instance.set_owner_pose(motion.path(age).0, motion.rotation_at(age).unwrap());
                instance.tick_frame(1. / 60.).unwrap();
                let count: usize = instance
                    .pools
                    .iter()
                    .map(|pool| pool.particles.iter().filter(|p| !p.is_dead()).count())
                    .sum();
                peak = peak.max(count);
            }
            assert!(peak > 0, "mage wrist {code} hand {i}");
            println!("installed mage {code} wrist {i} peak live particles {peak}");
        }
        drop(pair);
        assert!(followers.iter().all(|f| f.end_s() == Some(0.)));
    }
    // prep integration: the four elements' capacity tracks come from one actor load and share their Arcs
    // (identical R/L_weapon_attach bones and entity locals); labels keep each element's own code.
    let held: Vec<(&str, Vec<(String, Arc<[Pose]>)>)> = ["pos", "cld", "fir", "lht"]
        .into_iter()
        .map(|code| (code, capacity_tracks(read, &defs[code][0].program, 30).unwrap()))
        .collect();
    let first = &held[0].1;
    assert!(!first.is_empty() && first.len() % 2 == 0, "one track per (live mode clip, root motion, hand)");
    for (code, tracks) in &held {
        assert_eq!(tracks.len(), first.len(), "{code}: same clip and root set");
        for ((label, poses), (_, shared)) in tracks.iter().zip(first) {
            assert!(label.contains(&format!(" {code} ")), "{label}");
            assert_eq!(poses.len(), 30);
            assert!(Arc::ptr_eq(poses, shared), "{code}: {label} sampled again instead of shared");
        }
    }
    assert!(capacity_tracks(read, "data/hd/vfx/particles/missiles/fireball/vfx_fireball_trail.particles", 30).unwrap().is_empty());
}

struct Follow {
    owner: Weak<Pair>,
    hand: usize,
    initial: Matrix,
}
impl Follow {
    fn world(&self) -> Matrix {
        self.owner.upgrade().map_or(self.initial, |pair| {
            pair.worlds.lock().unwrap_or_else(|e| e.into_inner())[self.hand]
        })
    }
}
impl EffectMotion for Follow {
    fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
        let w = self.world();
        let len = (w[8] * w[8] + w[9] * w[9] + w[10] * w[10])
            .sqrt()
            .max(f32::EPSILON);
        (
            std::array::from_fn(|i| w[12 + i] - self.initial[12 + i]),
            std::array::from_fn(|i| w[8 + i] / len),
        )
    }
    fn rotation_at(&self, _: f32) -> Option<[f32; 4]> {
        Some(rotation_of(&self.world()))
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn end_s(&self) -> Option<f32> {
        (self.owner.strong_count() == 0).then_some(0.)
    }
}

pub(super) fn frame(streamer: &mut crate::map_particles::ParticleStreamer, root: &Path) {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    for (owner, hand) in pending {
        let Some(pair) = owner.upgrade() else {
            continue;
        };
        let fx = &pair.effects[hand];
        let initial = pair.worlds.lock().unwrap_or_else(|e| e.into_inner())[hand];
        let unit = EffectUnit {
            missile: None,
            program: fx.program.clone(),
            anchor: [initial[12], initial[13], initial[14]],
            delay_s: 0.,
            life_s: f32::INFINITY,
            offset: [0.; 3],
            track: None,
            missile_frames: None,
            motion: Arc::new(Follow {
                owner: owner.clone(),
                hand,
                initial,
            }),
            running_for_life: true,
            hide_at_end: fx.hard_kill,
            light: true,
            label: fx.entity.clone(),
            host_ints: Vec::new(),
            policies: Vec::new(),
            seed: None,
            model_missile: false,
        };
        match CastFx::equipment_fx(root, &streamer.catalogue, unit) {
            Ok(running) => streamer.casts.push(running),
            Err(e) if e.to_string().contains("cast effects not loaded") => PENDING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((owner, hand)),
            Err(e) => eprintln!("raised mage {}: {e}", fx.entity),
        }
    }
}

#[cfg(test)]
mod native_pack_tests {
    use super::*;
    use crate::map_cows::companions::raise_skeleton;
    use crate::map_particles::cast::{missile_pack_options, missile_pack_spec};
    use crate::map_units::D2Seed;

    /// The ordinary Play hold (map seed 3129) raises four mages on its caster seed, and the native
    /// cast pack host must run the wrist programs those raises select (lightning through the
    /// probe_host flight path).
    #[test]
    #[ignore = "requires the installed mage entity and wrist programs"]
    fn installed_mage80_seed3129_cold_and_fire_wrists_pack_natively() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        // Roster::new(_, map_seed) starts the caster seed at D2Seed::for_unit(map_seed, 0); each paid
        // ordinary raise on a corpse without a typed element takes one roll (poison, cold, fire, lightning).
        let mut caster = D2Seed::for_unit(3129, 0);
        let order: Vec<u8> = (0..4)
            .map(|_| {
                let mut parts = [0u8; 16];
                raise_skeleton::apply_mage(&mut parts, 0, &mut caster, None);
                assert_eq!(parts[11], parts[12]);
                parts[11]
            })
            .collect();
        assert_eq!(order, [0, 3, 1, 2], "seed 3129 raises: poison, lightning, cold, fire");
        let plans = plans(&read);
        // plans() enumerates the installed sources in code order.
        let codes: Vec<String> = SOURCES.lock().unwrap().keys().cloned().collect();
        assert_eq!(codes, ["cld", "fir", "lht", "pos"]);
        for ((_, plan), code) in plans.into_iter().zip(&codes) {
            let plan = plan.unwrap();
            let spec = missile_pack_spec(&plan);
            let host = missile_pack_options(&spec, &plan, Default::default()).host.unwrap();
            let program = Arc::new(
                d2r_particles::pvm::EffectProgram::bind(&read(&plan.program).unwrap()).unwrap(),
            );
            let probe_host = program.probe_host_functions.clone();
            let made = host.0.instance(program);
            println!(
                "installed mage wrist {code}: {} host {probe_host:?} -> native pack host {}",
                plan.program,
                made.as_ref().map_or_else(|e| format!("REFUSED {e}"), |_| "runs".into())
            );
            match code.as_str() {
                "cld" | "fir" | "pos" => assert!(made.is_ok(), "{code}"),
                // The lightning wrist binds a probe_host function: the pack host runs it under the
                // cast probe_host profile unless that off switch is set.
                _ if crate::prepared::packaging::flight_host_on() => assert!(made.is_ok(), "{code}"),
                _ => assert!(made.err().is_some_and(|e| e.contains("need new_host"))),
            }
        }
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;
    use crate::map_units::UnitMode as Mode;

    /// The sequences follow the live step / set_mode / advance order on synthetic clip
    /// durations (test input only): Walk -> Attack1 keeps the walked root, restarts the attack clock,
    /// shows one Neutral frame between repeated attacks; the spawn clip ends in Neutral, then Walk.
    #[test]
    fn live_sequences_follow_the_live_mode_order() {
        let duration = |m: Mode| match m {
            Mode::Neutral => Some(1.0),
            Mode::Walk => Some(0.5),
            Mode::Attack1 => Some(0.25),
            Mode::Skill1 => Some(0.5),
            _ => None,
        };
        let seqs = live_sequences(60., &duration, Some(Mode::Skill1), 120);
        assert_eq!(seqs.len(), 6);
        // Walk 30 frames (one cycle of 0.5 s), then attack.
        let walk = &seqs[0].frames;
        assert!(walk[..30].iter().all(|(m, _, _)| *m == Mode::Walk));
        assert!((walk[29].2 - 30.).abs() < 1e-3);
        assert_eq!(walk[30].0, Mode::Attack1);
        assert!((walk[30].1 - 1. / 60.).abs() < 1e-6);
        assert!(walk[30..].iter().all(|f| (f.2 - walk[29].2).abs() < 1e-6));
        // The attack clip of 15 frames ends into one Neutral frame at clock 0, then attacks again.
        let ended = 30 + walk[30..].iter().position(|(m, _, _)| *m == Mode::Neutral).unwrap();
        assert_eq!(walk[ended].1, 0.);
        assert_eq!(walk[ended + 1].0, Mode::Attack1);
        // Attack once, Neutral frame, then walk with a moving root.
        let after = &seqs[4].frames;
        let n = after.iter().position(|(m, _, _)| *m == Mode::Neutral).unwrap();
        assert!(after[n + 1..].iter().all(|(m, _, _)| *m == Mode::Walk));
        assert!(after.last().unwrap().2 > 0.);
        // Spawn clip, Neutral frame, walk.
        let spawn = &seqs[5].frames;
        assert_eq!(spawn[0].0, Mode::Skill1);
        let n = spawn.iter().position(|(m, _, _)| *m == Mode::Neutral).unwrap();
        assert_eq!(spawn[n + 1].0, Mode::Walk);
    }
}
