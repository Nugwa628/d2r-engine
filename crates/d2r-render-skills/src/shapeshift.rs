//! shapeshift (clientgrass round 1317, NET.client-shapeshift-draw): a shape-shifted player draws as the
//! monster of its disguise state, through the client's monster path (`map_cows` external units).
//!
//! SOURCES:
//! - Installed states.txt: the `disguise` states are `dopplezon` (63), `valkyrie` (93), `shadowwarrior` (119), `wolf`
//!   (139), `bear` (140), `monsterset` (176) and `delerium` (177). Of these, `wolf`, `bear`, `monsterset` and
//!   `delerium` have gfxtype 1 (a monster), with gfxclass 430, 431, 135 and 212. Those are the monstats rows (`*hcIdx`)
//!   `wolf`, `bear`, `vampire5` and `bonefetish1`.
//! - D2MOO `2eef3a65` (public legacy code reconstruction):
//!   - `DataTbls.cpp`: the transform list is every states.txt row with the disguise flag, in row order.
//!   - `D2StatList.cpp`: a unit is shape-shifted while it has any disguise state (`UNITFLAGEX_ISSHAPESHIFTED`).
//!   - `D2Skills.cpp` `D2COMMON_11013_ConvertMode`. The first transform state the unit has decides:
//!     - gfxtype 1: the unit draws as UNIT_MONSTER of the gfxclass;
//!     - gfxtype 2: it draws as a player class;
//!     - gfxtype 0: the next state is checked.
//!   - A player's mode is converted by `D2Common_11014_ConvertShapeShiftedMode` ([`convert_mode`]). The first
//!     table maps the plrmode row to a monmode row. The monstats2 mode flags then decide; when a flag is missing, the
//!     fallbacks are:
//!     - A2 and SC fall back to A1;
//!     - BL falls back to GH;
//!     - S2, S3 and S4 fall back to S1;
//!     - RN falls back to WL;
//!     - NU is kept;
//!     - any other mode falls back to NU.
//!   - `D2Skills.cpp` (skill allocation): a player's skill mode is skills.txt `anim` (a plrmode code).
//! - Installed monstats2: `wolf` and `bear` have the flags NU WL GH A1 A2 BL SC S1 S3 S4 KB RN and no DT / DD. Their
//!   HD models (`enemy/wolf`, `enemy/bear`, monsters.json) have no `death` and no `dead` clip.
//!
//! The draw (d2r-client world host, `client` HOOK lines):
//! - **States.** d2r-client publishes the state set of every known unit (`wire::WireView::unit_states`).
//!   [`set_player_states`] takes the player rows once per frame.
//! - **Split** ([`split`], before the samples). A player whose first gfx disguise state is a gfxtype-1 form, and
//!   whose form kind is Ready in the monster renderer, leaves the other player list. The local hero's connected sample
//!   is withheld as well, so the human actor is not drawn. Until the kind is Ready the player draws as before (port
//!   choice: no gap).
//! - **Stage** ([`stage`], after the server units' `stage`, which removes every key it did not write).
//!   - It requests every form kind on demand.
//!   - It writes one `ExternalUnit` per shaped player under [`shape_key`], at the player's ground.
//!   - The mode is the converted plrmode of the pose:
//!     - Loco: NU / TN / WL / TW / RN;
//!     - Death: DT; Dead: DD;
//!     - Cast: the skill's `anim`, once per serial, then the stand locomotion.
//!   - A converted mode without an engine mode (S4, SQ) or without a loaded clip draws the stand locomotion
//!     (UNRESOLVED; noted once).
//! - **Multi-hit melee** ([`Rewind`]): skills.txt rows with srvdofunc 13 (Fend, Zeal, Fury) strike `calc1`
//!   times at the cast level (Fury: `min(par5 + lvl - 1, par6)`, 2 at level 1, 5 from level 4). After each strike
//!   but the last, the attack clip rolls back to `(100 - Param2)%` of the action frame (D2MOO `SKILLS_SrvDo013` +
//!   `SUNIT_RewindAnimationByPercentage`, the legacy client's own do-func 21 rewinds the same way locally). The action
//!   frame is the classic animdata action event of `{monstats Code}A1{monstats2 BaseW}` (wolf `40A1HTH`: frame 7 of
//!   13, so Fury repeats 5 of 13 frames). The HD clip is cut at the same fractions (HYPOTHESIS: the HD attack clip
//!   spans the classic frames evenly). The level comes from the cast packet (others) or the planned cast (the local
//!   hero); without one, level 1.
//! - **Early stop** ([`multi_hit_target`]): the 1.14d server rolls the animation back only while its next-target
//!   search finds a unit within melee range + 4 subtiles of the attacker (D2MOO `SKILLS_SrvDo013_MultiHitAttack`,
//!   `GetMeleeRangePlusFour`; the legacy client's do-func 21 searches its own units the same way). No message tells
//!   the client of the stop, so the draw repeats that search at each rollback over the server monsters of the
//!   external store: a living server monster (not dying or dead) whose ground lies within the radius, not one the
//!   client names as no target ([`set_multi_hit_exempt`]: town NPCs and pets). Without a strike target the clip
//!   is not rolled back and plays out. The player's melee range is taken as 0 (the weapon's range of another player
//!   is not known here; UNRESOLVED), hostile players are not counted (UNRESOLVED), and positions are the drawn ones.
//!   Until the client names the exempt set (offline, the mini scene) every strike is drawn.
//! - **Clock.** The clip clock is 1x from the mode's start, as for server monsters. The form's walk / run clip rate
//!   from the player's speed is UNRESOLVED.
//! - **Facing.**
//!   - A moving player faces its ground motion.
//!   - A new form takes the drawn human actor's facing (others actor yaw). Without one it faces +X (port choice).
//!   - A cast faces its target.
//! - **Keys.** [`shape_key`] is `server_key(SHAPE_SPAWN, player id)`. No server monster has that spawn
//!   count, so the client's picks find no server unit under it (HYPOTHESIS: the generation check of the pick lookup;
//!   the shapes are not pickable).
//! - **Kind load** (map_cows `kind_mode_flags`, the one rule for every kind): a non-attack clip is needed
//!   only when its monstats2 mode flag is set. The forms have no mDT / mDD, so they load without `death` / `dead`; a
//!   kind without a monstats2 row keeps the former rule.
//! - Footprints follow through `footprint::units` (external units). Clip effects follow through monfx
//!   (external units, round 1317).
//!
//! NOT COVERED:
//! - gfxtype-2 disguises (a player class) are UNRESOLVED; those players draw as themselves.
//! - The local Sorceress avatar (`set_player` path) is not hidden; that path is clientsorc's.
//! - The local hero's own casts are drawn by the other player path's action clip, not by the pose; in a form they show
//!   locomotion (UNRESOLVED).
//! - Monster disguises of monsters (the other ConvertMode branch) are not drawn.
//!
//! Off switch: `D2R_CLIENT_SHAPESHIFT=0` (no split, no form units, and the kind load requires every clip again).
//! New work; no reference capture of a shape-shifted player in this client; human approval none.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use crate::locomotion::{HeroMotion, Locomotion};
use crate::map_external_units::ExternalUnit;
use crate::map_units::UnitMode;
use crate::world_frame::{LocalHero, OtherPlayer, OtherPlayerPose};

/// Off switch (module notes). ON by default.
pub const ENV: &str = "D2R_CLIENT_SHAPESHIFT";
/// The spawn count of the shape keys (above any server spawn the client counts).
pub const SHAPE_SPAWN: u32 = (1 << 30) - 1;

pub const STATES: &str = "data/global/excel/states.txt";
pub const MONSTATS: &str = "data/global/excel/monstats.txt";
pub const MONSTATS2: &str = "data/global/excel/monstats2.txt";
pub const PLRMODE: &str = "data/global/excel/plrmode.txt";
pub const SKILLS: &str = "data/global/excel/skills.txt";
pub const PLAYERCLASS: &str = "data/global/excel/playerclass.txt";
pub const MONSTERS_JSON: &str = "data/hd/character/monsters.json";

/// Classic monmode rows (monmode.txt order; the bit of a monstats2 mode flag).
pub const MONMODES: [&str; 16] = ["DT", "NU", "WL", "GH", "A1", "A2", "BL", "SC", "S1", "S2", "S3", "S4", "DD", "KB", "SQ", "RN"];
/// D2MOO `D2Skills.cpp` mode conversion table: plrmode row -> monmode row.
pub const PLAYER_TO_MONSTER: [u8; 20] = [0, 1, 2, 15, 3, 1, 2, 4, 5, 6, 7, 4, 11, 8, 9, 10, 11, 12, 14, 13];

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).map_or(true, |v| v.trim() != "0"))
}

/// The external unit key of a shape-shifted player.
pub fn shape_key(player: u32) -> u64 {
    crate::world_frame::server_key(SHAPE_SPAWN, player).expect("spawn below 2^30")
}

/// D2MOO `D2Common_11014_ConvertShapeShiftedMode`: the monmode row a player in `player_mode` (plrmode row) draws in,
/// for a monster with monstats2 mode flags `flags` (bit = monmode row).
pub fn convert_mode(player_mode: u8, flags: u16) -> u8 {
    let mut mode = PLAYER_TO_MONSTER.get(usize::from(player_mode)).copied().unwrap_or(1);
    // The fallbacks end at NU, which returns: at most a few steps.
    for _ in 0..8 {
        if flags & (1 << mode) != 0 {
            return mode;
        }
        mode = match MONMODES[usize::from(mode)] {
            "NU" => return mode,
            "A2" | "SC" => 4,
            "BL" => 3,
            "S2" | "S3" | "S4" => 8,
            "RN" => 2,
            _ => 1,
        };
    }
    1
}

/// One gfxtype-1 disguise form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub state: u16,
    pub state_name: String,
    /// monstats Id of the gfxclass row.
    pub monstats: String,
    /// HD dir (monsters.json; the monstats Id when absent).
    pub hd_dir: String,
    /// monstats2 mode flags (bit = monmode row).
    pub flags: u16,
    /// Classic animdata of the A1 mode: (frames, action frame).
    pub a1_action: Option<(u32, u32)>,
}

/// A multi-hit melee skill (skills.txt srvdofunc 13): the strike count calc and the anim rollback percent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewind {
    /// Param2: the percent of the frames up to the action frame that are rolled back after a strike.
    pub pct: u32,
    /// calc1: the strike count.
    pub calc: String,
    pub params: [i32; 8],
}

impl Rewind {
    /// The strikes of a cast at `level` (at least 1).
    pub fn strikes(&self, level: u8) -> u32 {
        let calc = self.calc.trim();
        if calc.starts_with('"') || calc.ends_with('"') {
            return 1;
        }
        d2r_game::missile_unit_hit::eval_skill_calc(calc, &self.params, i32::from(level.max(1)), &|_| None).map_or(1, |n| n.max(1) as u32)
    }

    /// The frame a strike rolls back to from the action frame `action`.
    pub fn keep_frame(&self, action: u32) -> u32 {
        (100 - self.pct.min(100)) * action / 100
    }
}

/// The installed tables of the shapes.
#[derive(Clone, Debug, Default)]
pub struct Tables {
    /// Every disguise state in row order: (state, gfxtype, index into `forms` for gfxtype 1).
    pub disguise: Vec<(u16, u8, Option<usize>)>,
    pub forms: Vec<Form>,
    /// skills.txt `*Id` -> `anim` plrmode row.
    pub skill_anim: BTreeMap<u32, u8>,
    /// skills.txt `*Id` -> the multi-hit melee rollback (srvdofunc 13).
    pub rewinds: BTreeMap<u32, Rewind>,
    /// druid-skills3 prefetch (CL1.skill-223/228): playerclass.txt class index (rows with a Code) -> indices into
    /// `forms` that a skill of that class can apply (skills.txt `charclass` + `aurastate` naming a gfxtype-1 disguise
    /// state).
    pub class_forms: BTreeMap<u8, Vec<usize>>,
    pub notes: Vec<String>,
}

fn table(text: &str) -> Vec<BTreeMap<&str, &str>> {
    let mut lines = text.lines();
    let Some(head) = lines.next() else { return Vec::new() };
    let head: Vec<&str> = head.split('\t').collect();
    lines.filter(|l| !l.trim().is_empty()).map(|l| head.iter().copied().zip(l.split('\t').chain(std::iter::repeat(""))).collect()).collect()
}

fn col<'a>(r: &BTreeMap<&str, &'a str>, k: &str) -> &'a str {
    r.get(k).map_or("", |v| v.trim())
}

/// The gfxtype-1 disguise monstats ids of the installed states.txt / monstats.txt (the form kinds).
pub fn form_monstats(states: &str, monstats: &str) -> Vec<String> {
    let ms = table(monstats);
    table(states)
        .iter()
        .filter(|r| col(r, "disguise") == "1" && col(r, "gfxtype") == "1")
        .filter_map(|r| ms.iter().find(|m| col(m, "*hcIdx") == col(r, "gfxclass")).map(|m| col(m, "Id").to_string()))
        .filter(|id| !id.is_empty())
        .collect()
}

impl Tables {
    /// The tables from the installed text (monsters.json optional).
    pub fn parse(states: &str, monstats: &str, monstats2: &str, plrmode: &str, skills: &str, monsters_json: Option<&serde_json::Value>, animdata: Option<&[u8]>) -> Self {
        let mut t = Self::default();
        let ms = table(monstats);
        let ms2 = table(monstats2);
        let dirs: BTreeMap<String, String> = monsters_json
            .and_then(|v| v.as_object())
            .map(|o| o.iter().filter_map(|(k, v)| Some((k.to_ascii_lowercase(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        for (i, r) in table(states).iter().enumerate() {
            if col(r, "disguise") != "1" {
                continue;
            }
            let Ok(state) = u16::try_from(i) else { continue };
            let gfxtype: u8 = col(r, "gfxtype").parse().unwrap_or(0);
            let mut form = None;
            if gfxtype == 1 {
                let id = ms.iter().find(|m| col(m, "*hcIdx") == col(r, "gfxclass")).map(|m| col(m, "Id").to_string()).filter(|id| !id.is_empty());
                match id {
                    Some(id) => {
                        let flags = ms2.iter().find(|m| col(m, "Id").eq_ignore_ascii_case(&id)).map_or(0u16, |m| {
                            MONMODES.iter().enumerate().filter(|(_, c)| col(m, &format!("m{c}")) == "1").fold(0, |f, (b, _)| f | 1 << b)
                        });
                        let hd_dir = dirs.get(&id.to_ascii_lowercase()).cloned().unwrap_or_else(|| id.clone());
                        let code = ms.iter().find(|m| col(m, "Id").eq_ignore_ascii_case(&id)).map(|m| col(m, "Code")).unwrap_or("");
                        let base_w = ms2.iter().find(|m| col(m, "Id").eq_ignore_ascii_case(&id)).map(|m| col(m, "BaseW")).unwrap_or("");
                        let key = format!("{code}A1{}", base_w.to_ascii_uppercase());
                        let a1_action = animdata.and_then(|b| crate::map_avatar::diablo_timing::read_animdata(b, &key).ok()).and_then(|a| {
                            let action = a.events.iter().find(|(_, f)| *f == 1).map(|(fr, _)| *fr)?;
                            (a.frames > 0 && action > 0 && action < a.frames).then_some((a.frames, action))
                        });
                        if animdata.is_some() && a1_action.is_none() {
                            t.notes.push(format!("{id}: no animdata action frame for {key}"));
                        }
                        form = Some(t.forms.len());
                        t.forms.push(Form { state, state_name: col(r, "state").to_string(), monstats: id, hd_dir, flags, a1_action });
                    }
                    None => t.notes.push(format!("state {i} {}: gfxclass {} not in monstats.txt", col(r, "state"), col(r, "gfxclass"))),
                }
            }
            t.disguise.push((state, gfxtype, form));
        }
        let codes: Vec<String> = table(plrmode).iter().map(|r| if col(r, "Code").is_empty() { col(r, "code") } else { col(r, "Code") }.to_string()).collect();
        for r in table(skills) {
            let (Ok(id), anim) = (col(&r, "*Id").parse::<u32>(), col(&r, "anim")) else { continue };
            if let Some(row) = codes.iter().position(|c| c == anim).and_then(|p| u8::try_from(p).ok()) {
                t.skill_anim.insert(id, row);
            }
            let pct: u32 = col(&r, "Param2").parse().unwrap_or(0);
            let calc = col(&r, "calc1");
            if col(&r, "srvdofunc") == "13" && (1..=100).contains(&pct) && !calc.is_empty() {
                let mut params = [0i32; 8];
                for (i, p) in params.iter_mut().enumerate() {
                    *p = col(&r, &format!("Param{}", i + 1)).parse().unwrap_or(0);
                }
                // Fury's strike formula can be a quoted TSV field. Decode one
                // matching pair here so the evaluator sees the expression.
                let calc = if crate::skill_identity::retail(id) && id == 248 {
                    calc.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(calc)
                } else {
                    calc
                };
                t.rewinds.insert(id, Rewind { pct, calc: calc.to_string(), params });
            }
        }
        t
    }

    /// The installed tables through `read`.
    pub fn read(read: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let s = |p: &str| read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        let json = read(MONSTERS_JSON).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&b)).ok());
        let animdata = read(crate::map_avatar::diablo_timing::ANIMDATA).ok();
        let skills = s(SKILLS)?;
        let mut t = Self::parse(&s(STATES)?, &s(MONSTATS)?, &s(MONSTATS2)?, &s(PLRMODE)?, &skills, json.as_ref(), animdata.as_deref());
        match s(PLAYERCLASS) {
            Ok(pc) => t.class_forms = t.class_forms(&pc, &skills),
            Err(e) => t.notes.push(format!("{PLAYERCLASS}: {e} (no form prefetch)")),
        }
        Ok(t)
    }

    /// The forms each player class can take: skills.txt rows of `charclass` whose `aurastate` is a form's state name.
    /// Class index = the playerclass.txt row among the rows with a Code (the `Expansion` separator row has none), the
    /// index the 0x59 assignment carries.
    pub fn class_forms(&self, playerclass: &str, skills: &str) -> BTreeMap<u8, Vec<usize>> {
        let codes: Vec<String> = table(playerclass).iter().map(|r| col(r, "Code").to_ascii_lowercase()).filter(|c| !c.is_empty()).collect();
        let mut out: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
        for r in table(skills) {
            let (class, state) = (col(&r, "charclass").to_ascii_lowercase(), col(&r, "aurastate"));
            if class.is_empty() || state.is_empty() {
                continue;
            }
            let (Some(ci), Some(fi)) = (codes.iter().position(|c| *c == class), self.forms.iter().position(|f| f.state_name.eq_ignore_ascii_case(state))) else { continue };
            let Ok(ci) = u8::try_from(ci) else { continue };
            let v = out.entry(ci).or_default();
            if !v.contains(&fi) {
                v.push(fi);
            }
        }
        out
    }

    /// ConvertMode on a state set: the form of the first disguise state the unit has, when that state is gfxtype 1.
    pub fn form_of(&self, states: &BTreeSet<u16>) -> Option<&Form> {
        for (state, gfxtype, form) in &self.disguise {
            if !states.contains(state) {
                continue;
            }
            return match gfxtype {
                1 => form.map(|i| &self.forms[i]),
                0 => continue,
                // gfxtype 2 (a player class): UNRESOLVED, drawn as the player.
                _ => None,
            };
        }
        None
    }
}

/// plrmode row of a locomotion (plrmode.txt codes).
pub fn loco_mode(m: Locomotion) -> u8 {
    match m {
        Locomotion::Neutral => 1,
        Locomotion::Walk => 2,
        Locomotion::Run => 3,
        Locomotion::TownNeutral => 5,
        Locomotion::TownWalk => 6,
    }
}

/// One shaped player's drawn state.
#[derive(Clone, Debug)]
struct Track {
    monstats: String,
    mode: UnitMode,
    clip_t: f32,
    facing: f32,
    last: [f32; 2],
    /// The cast serial whose clip played (or plays).
    serial: Option<u32>,
    casting: bool,
    /// Multi-hit melee: the rollbacks left of this cast and (frame rolled back to, action frame, frames).
    rewinds_left: u32,
    rewind: Option<(u32, u32, u32)>,
}

/// A player of this frame the split took out of the human draw.
#[derive(Clone, Debug)]
pub struct Shaped {
    pub id: u32,
    pub ground_hd: [f32; 2],
    pub pose: OtherPlayerPose,
    pub form: Form,
    /// The drawn human actor's facing (direction angle in XZ) when the form starts.
    pub was_facing: Option<f32>,
}

/// Pending local-hero cast in a shape-shifted form (because `equip.cast` only drives `others`,
/// which `split` removed the shaped local hero from).
#[derive(Clone, Copy, Debug)]
struct LocalCast {
    skill: u32,
    serial: u32,
    target_hd: [f32; 2],
}

#[derive(Default)]
struct State {
    /// Player id -> states (d2r-client `unit_states`, unit type 0).
    states: BTreeMap<u32, BTreeSet<u16>>,
    tables: Option<Result<Tables, String>>,
    loading: Option<crate::host_jobs::Job<Result<Tables, String>>>,
    /// The forms of this frame (also the not yet Ready ones: their kinds are requested).
    wanted: Vec<(u32, Form)>,
    shaped: Vec<Shaped>,
    tracks: BTreeMap<u32, Track>,
    /// Active local casts triggered on shaped players via [`local_cast`].
    local_casts: BTreeMap<u32, LocalCast>,
    local_serial: u32,
    /// (player, skill) -> the level of its latest cast (cast packets; the local hero's planned cast).
    levels: BTreeMap<(u32, u32), u8>,
    /// The local hero's planned cast levels (skill -> level).
    local_levels: BTreeMap<u32, u8>,
    /// Server monster ids that are no multi-hit target (town NPCs, pets); None until the client names them.
    exempt: Option<BTreeSet<u32>>,
    noted: BTreeSet<String>,
    drawn: u64,
    /// druid-skills2 (CL1.skill-223/228): players this client drew as humans since their last form. A form that starts
    /// after one (or a form change) is a witnessed transform; a player first seen already shaped is not.
    human_seen: BTreeSet<u32>,
    /// druid-skills3 (CL1.skill-223/228): the form kinds of the classes present this frame (preloaded, module notes).
    prefetch: Vec<Form>,
}

/// druid-skills3 (CL1.skill-223/228) HOST POLICY: preload the form kinds a present player's class can take, so the
/// body swap draws when the server's form state arrives. Without it the kind loaded on demand after the state
/// (GPU run druid-skills2 cast-20261211T140019Z: state wolf 250 ms after the cast, wolf drawn at 700 ms, the human in
/// between). Off: `D2R_FORM_PREFETCH=0`.
pub fn prefetch_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FORM_PREFETCH").map_or(true, |v| v.trim() != "0"))
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn discard_pending() {
    if let Some(state) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        state.loading.take();
    }
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

fn note(st: &mut State, line: String) {
    if st.noted.insert(line.clone()) {
        println!("world shapeshift: {line}");
    }
}

/// The skill level of a player's cast packet (0x4C / 0x4D), for the multi-hit strike count.
pub fn note_cast_level(player: u32, skill: u32, level: u8) {
    with(|st| {
        st.levels.insert((player, skill), level);
    });
}

/// The local hero's planned cast level of `skill` (None: unknown).
pub fn note_local_level(skill: u32, level: Option<u8>) {
    with(|st| match level {
        Some(l) => {
            st.local_levels.insert(skill, l);
        }
        None => {
            st.local_levels.remove(&skill);
        }
    });
}

/// The server monster ids that are never a multi-hit strike target (town NPCs, pets). From the first
/// call on, a multi-hit attack rolls back only while a strike target is in reach ([`multi_hit_target`]).
pub fn set_multi_hit_exempt(ids: BTreeSet<u32>) {
    with(|st| st.exempt = Some(ids));
}

/// Subtiles beyond the attacker's melee range in which the next multi-hit target is searched (`GetMeleeRangePlusFour`).
pub const MULTI_HIT_REACH: f32 = 4.0;
/// HD ground units per subtile (d2r-client `world_feed::ground_hd`).
const HD_PER_SUBTILE: f32 = 2.0;

/// Whether a server monster of `store` is a strike target for an attacker at `ground_hd`: alive, not `exempt`, its
/// ground within (melee range 0 +) [`MULTI_HIT_REACH`] subtiles. Shape-shifted players are not counted.
pub fn multi_hit_target(store: &crate::map_external_units::ExternalUnits, ground_hd: [f32; 2], exempt: &BTreeSet<u32>) -> bool {
    let r = MULTI_HIT_REACH * HD_PER_SUBTILE;
    store.iter().any(|(key, u)| {
        let Some((id, spawn)) = crate::world_frame::server_unit(key) else { return false };
        let (dx, dz) = (u.pos[0] - ground_hd[0], u.pos[2] - ground_hd[1]);
        spawn != SHAPE_SPAWN && !exempt.contains(&id) && !matches!(u.mode, UnitMode::Death | UnitMode::Dead) && dx * dx + dz * dz <= r * r
    })
}

/// d2r-client HOOK, once per frame: the state sets of the known units (`WireView::unit_states`); player rows only.
pub fn set_player_states(units: &[((u8, u32), Vec<u16>)]) {
    with(|st| st.states = units.iter().filter(|((t, _), _)| *t == 0).map(|((_, id), s)| (*id, s.iter().copied().collect())).collect());
}

/// The player state sets of this frame (player id -> states).
pub fn player_states() -> BTreeMap<u32, BTreeSet<u16>> {
    with(|st| st.states.clone())
}

/// Whether `id` is currently drawn as a Ready shape-shifted form unit.
pub fn is_shaped(id: u32) -> bool {
    on() && with(|st| st.shaped.iter().any(|s| s.id == id))
}

/// Whether `id` currently plays a local cast clip in its shape-shifted form.
pub fn local_busy(id: u32) -> bool {
    on() && with(|st| st.tracks.get(&id).is_some_and(|t| t.casting))
}

/// Form state name of `id` for `druid::set_form` (`"wolf"`, `"bear"`, or `"human"`).
pub fn form_name(id: u32) -> &'static str {
    with(|st| {
        let Some(states) = st.states.get(&id) else { return "human" };
        if states.contains(&139) {
            "wolf"
        } else if states.contains(&140) {
            "bear"
        } else {
            "human"
        }
    })
}

/// Current drawn `(id, pos, world)` of every Ready shape-shifted player (for `set_other_roots`,
/// so tickers like Hurricane/Armageddon and caster overlays follow shape-shifted players too).
pub fn shaped_roots() -> Vec<(u32, [f32; 3], [f32; 16])> {
    if !on() {
        return Vec::new();
    }
    let ids: Vec<u32> = with(|st| st.shaped.iter().map(|s| s.id).collect());
    crate::map_external_units::with_external_units(|store| {
        ids.into_iter().filter_map(|id| {
            let u = store.get(shape_key(id))?;
            let f = u.facing.unwrap_or(0.0);
            let (s, c) = f.sin_cos();
            // Columns match actor_world: +Z forward = (c, 0, s), +X right = (-s, 0, c), +Y up = (0, 1, 0).
            let world = [
                -s, 0.0, c, 0.0,
                0.0, 1.0, 0.0, 0.0,
                c, 0.0, s, 0.0,
                u.pos[0], u.pos[1], u.pos[2], 1.0,
            ];
            Some((id, u.pos, world))
        }).collect()
    })
}

/// Trigger a local cast animation on a Ready shape-shifted player `id` (`skill` at `target_hd` in plan HD).
/// Returns `Some((monstats, clip_name, pos, facing))` when `id` is currently drawn as a shape-shifted form.
pub fn local_cast(
    id: u32,
    skill: u32,
    target_hd: [f32; 2],
    clip_s: &dyn Fn(&str, &str) -> Option<f32>,
    floor: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<(String, String, [f32; 3], f32, f32)> {
    if !on() {
        return None;
    }
    with(|st| {
        let s = st.shaped.iter().find(|s| s.id == id)?.clone();
        let tables = st.tables.as_ref()?.as_ref().ok()?.clone();
        st.local_serial = st.local_serial.wrapping_add(1).max(1);
        let serial = st.local_serial;
        st.local_casts.insert(id, LocalCast { skill, serial, target_hd });
        if let Some(l) = st.local_levels.get(&skill).copied() {
            st.levels.insert((id, skill), l);
        }
        // Resolve the monster clip that `unit` will play for this skill.
        let player_mode = if crate::skill_identity::retail(skill) && skill == 0 {
            7 // A1 (Attack)
        } else {
            tables.skill_anim.get(&skill).copied().unwrap_or(10) // SC fallback
        };
        let row = convert_mode(player_mode, s.form.flags);
        let mode = crate::map_external_units::mode_from_monmode(row)
            .filter(|m| clip_s(&s.form.monstats, m.clip()).is_some())
            .unwrap_or(UnitMode::Neutral);
        let clip = mode.clip().to_string();
        let dur = clip_s(&s.form.monstats, &clip).unwrap_or(0.5);
        let (dx, dz) = (target_hd[0] - s.ground_hd[0], target_hd[1] - s.ground_hd[1]);
        let facing = if dx * dx + dz * dz > 1e-8 {
            dz.atan2(dx)
        } else {
            st.tracks.get(&id).map_or(0.0, |t| t.facing)
        };
        let y = floor(s.ground_hd[0], s.ground_hd[1]).unwrap_or(0.0);
        let pos = crate::unit_ray::feet(s.ground_hd, y);
        Some((s.form.monstats, clip, pos, facing, dur))
    })
}

/// Read-only cast anchor for a remote shape-shifted player (`OtherPlayer` in Werewolf / Werebear),
/// returning `(clip, origin, facing, duration_s)` when `id` is currently drawn as a shape-shifted form.
pub fn other_shaped_cast_anchor(
    id: u32,
    skill: u32,
    target_hd: Option<[f32; 2]>,
    clip_s: &dyn Fn(&str, &str) -> Option<f32>,
    floor: &dyn Fn(f32, f32) -> Option<f32>,
) -> Option<(String, [f32; 3], f32, f32)> {
    if !on() {
        return None;
    }
    with(|st| {
        let s = st.shaped.iter().find(|s| s.id == id)?;
        let tables = st.tables.as_ref()?.as_ref().ok()?;
        let player_mode = if crate::skill_identity::retail(skill) && skill == 0 {
            7 // A1 (Attack)
        } else {
            tables.skill_anim.get(&skill).copied().unwrap_or(10) // SC fallback
        };
        let row = convert_mode(player_mode, s.form.flags);
        let mode = crate::map_external_units::mode_from_monmode(row)
            .filter(|m| clip_s(&s.form.monstats, m.clip()).is_some())
            .unwrap_or(UnitMode::Neutral);
        let clip = mode.clip().to_string();
        let dur = clip_s(&s.form.monstats, &clip).unwrap_or(0.5);
        let facing = target_hd
            .and_then(|t| {
                let (dx, dz) = (t[0] - s.ground_hd[0], t[1] - s.ground_hd[1]);
                (dx * dx + dz * dz > 1e-8).then(|| dz.atan2(dx))
            })
            .unwrap_or_else(|| st.tracks.get(&id).map_or(0.0, |t| t.facing));
        let y = floor(s.ground_hd[0], s.ground_hd[1]).unwrap_or(0.0);
        let pos = crate::unit_ray::feet(s.ground_hd, y);
        Some((clip, pos, facing, dur))
    })
}

/// Read the same published player states and installed disguise table used by the split.
pub fn witnessed_human(player: u32) -> bool {
    on() && with(|st| {
        let Some(states) = st.states.get(&player) else { return false };
        st.tables.as_ref().and_then(|result| result.as_ref().ok()).is_some_and(|tables|
            !tables.disguise.is_empty()
                && tables.disguise.iter().all(|(id, _, _)| !states.contains(id)))
    })
}

/// The tables, loading on a thread on first ask (never blocks). `root`: the install root (`.local/extracted` below).
fn tables<'a>(st: &'a mut State, root: &std::path::Path) -> Option<&'a Tables> {
    if st.tables.is_none() {
        match st.loading.take() {
            None => {
                let legacy = root.join(".local/extracted");
                st.loading = crate::host_jobs::Builder::new()
                    .name("shapeshift tables".into())
                    .spawn(move || Tables::read(&|rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"))))
                    .ok();
                if st.loading.is_none() {
                    st.tables = Some(Err("table thread did not start".into()));
                }
            }
            Some(j) if j.is_finished() => {
                let t = j.join().unwrap_or_else(|_| Err("table thread panicked".into()));
                match &t {
                    Ok(t) => println!("world shapeshift: forms {:?} (states.txt disguise gfxtype 1); notes {:?}", t.forms.iter().map(|f| (f.state, f.state_name.as_str(), f.monstats.as_str(), f.hd_dir.as_str())).collect::<Vec<_>>(), t.notes),
                    Err(e) => println!("world shapeshift WITHHELD (tables: {e})"),
                }
                st.tables = Some(t);
            }
            Some(j) => st.loading = Some(j),
        }
    }
    st.tables.as_ref()?.as_ref().ok()
}

/// Direction angle (XZ, `ExternalUnit::facing`) of a player actor's yaw (`facing_yaw` inverse).
pub fn facing_of_yaw(root_rotation: [f32; 4], yaw: f32) -> Option<f32> {
    let w = crate::map_actor::actor_world(root_rotation, yaw, [0.0; 3]).ok()?;
    let f = crate::map_actor::MODEL_FORWARD;
    let d: [f32; 3] = std::array::from_fn(|c| f[0] * w[c] + f[1] * w[4 + c] + f[2] * w[8 + c]);
    (d[0].abs() + d[2].abs() > 1e-4).then(|| d[2].atan2(d[0]))
}

/// Takes the shaped players (module notes) out of `others` and withholds the
/// local hero's connected `sample` when the local hero is shaped. `ready(monstats)`: the form kind is drawn by the
/// monster renderer now; `facing(id)`: the drawn human actor's facing.
pub fn split(
    others: &[OtherPlayer],
    sample: Option<LocalHero>,
    local: Option<LocalHero>,
    motion: Option<HeroMotion>,
    root: &std::path::Path,
    ready: &dyn Fn(&str) -> bool,
    facing: &dyn Fn(u32) -> Option<f32>,
) -> (Vec<OtherPlayer>, Option<LocalHero>) {
    if !on() {
        return (others.to_vec(), sample);
    }
    with(|st| {
        st.wanted.clear();
        st.shaped.clear();
        if prefetch_on() {
            let classes: BTreeSet<u8> = others.iter().map(|p| p.class).chain(local.map(|h| h.class)).chain(sample.map(|h| h.class)).collect();
            let pre: Vec<Form> = tables(st, root)
                .map(|t| classes.iter().flat_map(|c| t.class_forms.get(c).into_iter().flatten()).map(|&i| t.forms[i].clone()).collect())
                .unwrap_or_default();
            st.prefetch = pre;
        }
        if st.states.is_empty() {
            st.tracks.clear();
            st.human_seen.extend(others.iter().map(|p| p.id).chain(local.map(|h| h.player)));
            return (others.to_vec(), sample);
        }
        let Some(t) = tables(st, root).cloned() else { return (others.to_vec(), sample) };
        let mut players: Vec<(u32, [f32; 2], OtherPlayerPose)> = others.iter().map(|p| (p.id, p.ground_hd, p.pose)).collect();
        // The local hero drawn by its connected sample (not in the list): its locomotion pose (or active local cast).
        if let Some(h) = local.filter(|h| !others.iter().any(|p| p.id == h.player)) {
            let stand = motion.unwrap_or(HeroMotion { mode: Default::default(), rate: 1.0 });
            let pose = match st.local_casts.get(&h.player).copied() {
                Some(lc) => OtherPlayerPose::Cast { level: None, skill: lc.skill, serial: lc.serial, target_hd: Some(lc.target_hd), stand, rates: None },
                None => OtherPlayerPose::Loco(stand),
            };
            players.push((h.player, h.ground_hd, pose));
        }
        // When the local hero IS in `fitted` (drawn by `others` while human) and has an active local
        // cast in `local_casts`, promote its pose to `OtherPlayerPose::Cast` so `unit` plays the form's cast/attack clip.
        if let Some(h) = local
            && let Some(lc) = st.local_casts.get(&h.player).copied()
            && let Some(entry) = players.iter_mut().find(|(id, _, _)| *id == h.player)
            && matches!(entry.2, OtherPlayerPose::Loco(_))
        {
            let stand = motion.unwrap_or(HeroMotion { mode: Default::default(), rate: 1.0 });
            entry.2 = OtherPlayerPose::Cast { level: None, skill: lc.skill, serial: lc.serial, target_hd: Some(lc.target_hd), stand, rates: None };
        }
        let mut out_ids = BTreeSet::new();
        for (id, ground_hd, pose) in players {
            let Some(form) = st.states.get(&id).and_then(|s| t.form_of(s)).cloned() else {
                st.human_seen.insert(id);
                continue;
            };
            st.wanted.push((id, form.clone()));
            if !ready(&form.monstats) {
                note(st, format!("player {id} in {} ({}): drawn as the player until the kind is ready", form.state_name, form.monstats));
                continue;
            }
            out_ids.insert(id);
            st.shaped.push(Shaped { id, ground_hd, pose, form, was_facing: facing(id) });
        }
        st.tracks.retain(|id, _| out_ids.contains(id));
        st.local_casts.retain(|id, _| out_ids.contains(id));
        let kept = others.iter().filter(|p| !out_ids.contains(&p.id)).cloned().collect();
        let sample = sample.filter(|s| !out_ids.contains(&s.player));
        (kept, sample)
    })
}

/// The kinds of this frame's forms (monstats, HD dir) to request on demand.
pub fn wanted_kinds() -> Vec<(String, String)> {
    with(|st| st.wanted.iter().map(|(_, f)| (f.monstats.clone(), f.hd_dir.clone())).collect::<BTreeSet<_>>().into_iter().collect())
}

/// druid-skills3: the form kinds to preload (monstats, HD dir) for the classes present ([`prefetch_on`]).
pub fn prefetch_kinds() -> Vec<(String, String)> {
    with(|st| st.prefetch.iter().map(|f| (f.monstats.clone(), f.hd_dir.clone())).collect::<BTreeSet<_>>().into_iter().collect())
}

/// One shaped player's external unit this frame. `clip_s(monstats, clip)`: the loaded clip duration (None: not
/// loaded); `skill_anim`: skills.txt `anim` rows.
/// `target`: a multi-hit strike target is in reach (None: unknown, every strike is drawn).
#[allow(clippy::too_many_arguments)]
fn unit(st: &mut State, s: &Shaped, skill_anim: &BTreeMap<u32, u8>, rewinds: &BTreeMap<u32, Rewind>, clip_s: &dyn Fn(&str, &str) -> Option<f32>, y: f32, dt: f32, target: Option<bool>) -> ExternalUnit {
    let form = &s.form;
    let stand = |pose: OtherPlayerPose| match pose {
        OtherPlayerPose::Loco(m) => loco_mode(m.mode),
        OtherPlayerPose::Cast { stand, .. } => loco_mode(stand.mode),
        OtherPlayerPose::Death => 0,
        OtherPlayerPose::Dead => 17,
    };
    let changed = st.tracks.get(&s.id).is_some_and(|t| t.monstats != form.monstats);
    let fresh = !st.tracks.contains_key(&s.id) || changed;
    if fresh {
        // A witnessed transform plays the form's skill1 timeline effects once
        // on the new body (s1_objfx; S1 on transform HYPOTHESIS there).
        if st.human_seen.remove(&s.id) || changed {
            crate::classfx::s1_objfx::form_started(shape_key(s.id), &form.state_name);
        }
        let facing = s.was_facing.unwrap_or(0.0);
        st.tracks.insert(s.id, Track { monstats: form.monstats.clone(), mode: UnitMode::Neutral, clip_t: 0.0, facing, last: s.ground_hd, serial: None, casting: false, rewinds_left: 0, rewind: None });
    }
    let level = match s.pose {
        OtherPlayerPose::Cast { skill, .. } => st.levels.get(&(s.id, skill)).copied(),
        _ => None,
    };
    let mut notes = Vec::new();
    let t = st.tracks.get_mut(&s.id).expect("inserted");
    // The player mode of the pose: a new cast serial plays the skill's anim once, then the stand locomotion.
    let mut player_mode = stand(s.pose);
    if let OtherPlayerPose::Cast { skill, serial, target_hd, .. } = s.pose {
        if t.serial != Some(serial) {
            t.serial = Some(serial);
            t.casting = true;
            t.clip_t = 0.0;
            t.rewinds_left = 0;
            t.rewind = None;
            if let (Some(r), Some((frames, action))) = (rewinds.get(&skill), form.a1_action) {
                t.rewinds_left = r.strikes(level.unwrap_or(1)) - 1;
                t.rewind = Some((r.keep_frame(action), action, frames));
            }
            if let Some(to) = target_hd {
                let (dx, dz) = (to[0] - s.ground_hd[0], to[1] - s.ground_hd[1]);
                if dx * dx + dz * dz > 1e-8 {
                    t.facing = dz.atan2(dx);
                }
            }
        }
        if t.casting {
            let anim = if crate::skill_identity::retail(skill) && skill == 0 { Some(7u8) } else { skill_anim.get(&skill).copied() };
            match anim {
                Some(m) => player_mode = m,
                None => {
                    notes.push(format!("skill {skill}: no skills.txt anim (stand locomotion; UNRESOLVED)"));
                    t.casting = false;
                }
            }
        }
    } else {
        t.casting = false;
    }
    let row = convert_mode(player_mode, form.flags);
    let mut mode = crate::map_external_units::mode_from_monmode(row).filter(|m| clip_s(&form.monstats, m.clip()).is_some());
    if mode.is_none() {
        notes.push(format!("{} monmode {}: no engine mode or loaded clip (stand locomotion; UNRESOLVED)", form.monstats, MONMODES[usize::from(row)]));
        let row = convert_mode(stand(s.pose), form.flags);
        mode = crate::map_external_units::mode_from_monmode(row).filter(|m| clip_s(&form.monstats, m.clip()).is_some());
        t.casting = false;
    }
    let mode = mode.unwrap_or(UnitMode::Neutral);
    if mode != t.mode {
        t.mode = mode;
        t.clip_t = 0.0;
    } else {
        t.clip_t += dt;
    }
    // Multi-hit melee: past the action frame with strikes left, the attack clip rolls back while a strike target is in
    // reach; without one the server ends the strikes there and the clip plays out.
    if t.casting && mode == UnitMode::Attack1 && t.rewinds_left > 0 {
        if let (Some((keep, action, frames)), Some(d)) = (t.rewind, clip_s(&form.monstats, mode.clip())) {
            let action_t = d * action as f32 / frames as f32;
            let keep_t = d * keep as f32 / frames as f32;
            if action_t > keep_t {
                while t.rewinds_left > 0 && t.clip_t >= action_t {
                    if target == Some(false) {
                        t.rewinds_left = 0;
                    } else {
                        t.clip_t = keep_t + (t.clip_t - action_t);
                        t.rewinds_left -= 1;
                    }
                }
            }
        }
    }
    // A cast clip ends: the stand locomotion from the next frame.
    let mut clear_local = false;
    if t.casting && !mode.looped() && clip_s(&form.monstats, mode.clip()).is_some_and(|d| t.clip_t >= d) {
        t.casting = false;
        clear_local = true;
    }
    let (dx, dz) = (s.ground_hd[0] - t.last[0], s.ground_hd[1] - t.last[1]);
    if dx * dx + dz * dz > 1e-8 {
        t.facing = dz.atan2(dx);
    }
    t.last = s.ground_hd;
    let states_vec: Vec<u16> = st.states.get(&s.id).map(|set| set.iter().copied().collect()).unwrap_or_default();
    let states_slice = states_vec.as_slice();
    let color_shift = if states_slice.iter().any(|st_id| matches!(*st_id, 1 | 11 | 44 | 90)) {
        Some(108)
    } else if states_slice.contains(&2) {
        Some(104)
    } else if states_slice.contains(&192) {
        Some(103)
    } else if states_slice.contains(&193) {
        Some(106)
    } else if states_slice.contains(&194) {
        Some(107)
    } else if states_slice.contains(&119) {
        Some(73)
    } else if states_slice.contains(&91) {
        Some(100)
    } else {
        None
    };
    let fade_u32: Vec<u32> = states_slice.iter().copied().map(u32::from).collect();
    let ghostly_mode = crate::equip::ethereal::unit_see_through_mode(false, &fade_u32);
    let unit = ExternalUnit { monstats: form.monstats.clone(), pos: crate::unit_ray::feet(s.ground_hd, y), facing: Some(t.facing), mode, clip_t: t.clip_t, life: 1.0, rh: None, sh: None, ghostly_mode, parts: None, color_shift };
    if clear_local {
        st.local_casts.remove(&s.id);
    }
    for n in notes {
        note(st, n);
    }
    unit
}

/// The shaped players' external units (module notes), written
/// into the store. `clip_s(monstats, clip)`: the loaded clip duration; `floor`: the ground height.
pub fn stage(store: &mut crate::map_external_units::ExternalUnits, clip_s: &dyn Fn(&str, &str) -> Option<f32>, floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32) -> usize {
    if !on() {
        return 0;
    }
    with(|st| {
        let shaped = std::mem::take(&mut st.shaped);
        let (anim, rewinds) = st.tables.as_ref().and_then(|t| t.as_ref().ok()).map(|t| (t.skill_anim.clone(), t.rewinds.clone())).unwrap_or_default();
        let mut n = 0;
        for s in &shaped {
            let Some(y) = floor(s.ground_hd[0], s.ground_hd[1]) else { continue };
            let target = st.exempt.as_ref().map(|ex| multi_hit_target(store, s.ground_hd, ex));
            let u = unit(st, s, &anim, &rewinds, clip_s, y, dt, target);
            if st.drawn == 0 {
                println!("world shapeshift: player {} draws as {} ({}) mode {:?} (first form unit)", s.id, s.form.monstats, s.form.state_name, u.mode);
            }
            if store.set(shape_key(s.id), u) {
                n += 1;
                st.drawn += 1;
            }
        }
        st.shaped = shaped;
        n
    })
}

/// Receipt: (forms of this frame, drawn units in total).
pub fn report() -> serde_json::Value {
    with(|st| serde_json::json!({"on": on(), "offSwitch": ENV, "wanted": st.wanted.len(), "shaped": st.shaped.len(), "drawnTotal": st.drawn,
        "forms": st.tables.as_ref().and_then(|t| t.as_ref().ok()).map(|t| t.forms.iter().map(|f| format!("{} {} -> {} ({})", f.state, f.state_name, f.monstats, f.hd_dir)).collect::<Vec<_>>())}))
}

/// The mini scene's hook (footprint mini, round 1317): one player `id` in `states` with `pose` at `ground_hd`;
/// returns its external unit as [`split`] + [`stage`] would write it (None: not a Ready form).
#[allow(clippy::too_many_arguments)]
pub fn mini_unit(root: &std::path::Path, id: u32, states: &[u16], ground_hd: [f32; 2], pose: OtherPlayerPose, ready: &dyn Fn(&str) -> bool,
    clip_s: &dyn Fn(&str, &str) -> Option<f32>, y: f32, dt: f32) -> Option<(u64, ExternalUnit)> {
    set_player_states(&[((0, id), states.to_vec())]);
    let p = OtherPlayer { id, generation: 0, class: 5, ground_hd, pose, worn: Vec::new(), corpse_of: None };
    let (kept, _) = split(std::slice::from_ref(&p), None, None, None, root, ready, &|_| None);
    if !kept.is_empty() {
        return None;
    }
    let mut store = crate::map_external_units::ExternalUnits::default();
    stage(&mut store, clip_s, &|_, _| Some(y), dt);
    store.get(shape_key(id)).cloned().map(|u| (shape_key(id), u))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WOLF_FLAGS: &[&str] = &["NU", "WL", "GH", "A1", "A2", "BL", "SC", "S1", "S3", "S4", "KB", "RN"];

    fn flags(f: &[&str]) -> u16 {
        f.iter().map(|c| 1u16 << MONMODES.iter().position(|m| m == c).unwrap()).fold(0, |a, b| a | b)
    }

    /// D2MOO ConvertShapeShiftedMode on the installed wolf / bear flags, every plrmode row.
    #[test]
    fn converts_player_modes_like_d2moo() {
        let plr = ["DT", "NU", "WL", "RN", "GH", "TN", "TW", "A1", "A2", "BL", "SC", "TH", "KK", "S1", "S2", "S3", "S4", "DD", "SQ", "KB"];
        let want = ["NU", "NU", "WL", "RN", "GH", "NU", "WL", "A1", "A2", "BL", "SC", "A1", "S4", "S1", "S1", "S3", "S4", "NU", "NU", "KB"];
        let f = flags(WOLF_FLAGS);
        for (i, (p, w)) in plr.iter().zip(want).enumerate() {
            assert_eq!(MONMODES[usize::from(convert_mode(i as u8, f))], w, "plrmode {p}");
        }
        // Without A2 / BL / S1 / RN flags the fallbacks: A2 -> A1, BL -> GH, S2 -> S1 -> NU, RN -> WL.
        let few = flags(&["NU", "WL", "GH", "A1"]);
        assert_eq!(MONMODES[usize::from(convert_mode(8, few))], "A1");
        assert_eq!(MONMODES[usize::from(convert_mode(9, few))], "GH");
        assert_eq!(MONMODES[usize::from(convert_mode(14, few))], "NU");
        assert_eq!(MONMODES[usize::from(convert_mode(3, few))], "WL");
        // No flags at all: NU.
        assert_eq!(convert_mode(7, 0), 1);
    }

    /// The ConvertMode order: the first disguise state the unit has decides; gfxtype 0 is skipped, gfxtype 2 draws
    /// the player.
    #[test]
    fn form_of_follows_the_transform_order() {
        let states = "state\tdisguise\tgfxtype\tgfxclass\nnone\t0\t0\t0\nzon\t1\t2\t0\nghost\t1\t0\t0\nwolf\t1\t1\t7\n";
        let monstats = "Id\t*hcIdx\nfoo\t6\nwolfy\t7\n";
        let ms2 = "Id\tmNU\tmWL\nwolfy\t1\t1\n";
        let plr = "Name\tCode\nDeath\tDT\nNeutral\tNU\n";
        let skills = "skill\t*Id\tanim\nx\t5\tNU\n";
        let t = Tables::parse(states, monstats, ms2, plr, skills, None, None);
        assert_eq!(t.forms.len(), 1);
        assert_eq!(t.forms[0].monstats, "wolfy");
        assert_eq!(t.forms[0].flags, flags(&["NU", "WL"]));
        assert_eq!(t.skill_anim.get(&5), Some(&1));
        let set = |s: &[u16]| s.iter().copied().collect::<BTreeSet<u16>>();
        assert_eq!(t.form_of(&set(&[3])).map(|f| f.state), Some(3));
        assert_eq!(t.form_of(&set(&[2, 3])).map(|f| f.state), Some(3), "gfxtype 0 skipped");
        assert_eq!(t.form_of(&set(&[1, 3])), None, "gfxtype 2 first: the player draws");
        assert_eq!(t.form_of(&set(&[0])), None);
        assert_eq!(form_monstats(states, monstats), vec!["wolfy".to_string()]);
    }

    #[test]
    fn a_form_on_a_state_row_above_254_is_kept() {
        let mut states = "state\tdisguise\tgfxtype\tgfxclass\n".to_string();
        (0..300).for_each(|i| states += &format!("s{i}\t0\t0\t0\n"));
        states += "form\t1\t1\t7\n";
        let t = Tables::parse(&states, "Id\t*hcIdx\nwolfy\t7\n", "Id\tmNU\nwolfy\t1\n", "Name\tCode\nNeutral\tNU\n", "skill\t*Id\tanim\n", None, None);
        assert_eq!(t.form_of(&BTreeSet::from([300])).map(|f| f.state), Some(300));
        assert_eq!(t.form_of(&BTreeSet::from([44])), None);
    }

    /// One animdata.d2 with the single record `name` (frames, speed 256, action event at `action`).
    fn animdata(name: &str, frames: u32, action: usize) -> Vec<u8> {
        let mut b = 1u32.to_le_bytes().to_vec();
        let mut rec = [0u8; 160];
        rec[..name.len()].copy_from_slice(name.as_bytes());
        rec[8..12].copy_from_slice(&frames.to_le_bytes());
        rec[12..16].copy_from_slice(&256u32.to_le_bytes());
        rec[16 + action] = 1;
        b.extend_from_slice(&rec);
        b.extend(vec![0u8; 255 * 4]);
        b
    }

    #[test]
    fn fury_rewind_reads_one_quoted_calc_field() {
        let rule = |id: u32, calc: &str| {
            let skills = format!(
                "*Id\tsrvdofunc\tParam2\tParam5\tParam6\tcalc1\n{id}\t13\t70\t3\t6\t{calc}\n"
            );
            let mut tables = Tables::parse("", "", "", "", &skills, None, None);
            tables.rewinds.remove(&id).unwrap()
        };
        // Different parameters from the installed row ensure the program drives the count.
        let expr = "min(par5 + lvl - 1, par6)";
        let quoted = format!("\"{expr}\"");
        let fury = rule(248, &quoted);
        assert_eq!(fury, rule(248, expr));
        assert_eq!([1, 2, 4, 20].map(|level| fury.strikes(level)), [3, 4, 6, 6]);
        for invalid in ["\"3", "3\"", "\"\"3\"\"", "\"min(3,)\"", "\"\""] {
            assert_eq!(rule(248, invalid).strikes(20), 1, "{invalid:?}");
        }
        assert_eq!(rule(106, &quoted).calc, quoted);
        assert_eq!(rule(30, "12").strikes(20), 12);
    }

    /// The srvdofunc-13 rollback (Fury row): strikes = calc1 at the level, each strike but the last rolls the A1 clip
    /// back from the action frame (7 of 13) to (100 - Param2)% of it (frame 2): 5 frames per repeat.
    #[test]
    fn fury_rolls_the_attack_back_per_strike() {
        let states = "state	disguise	gfxtype	gfxclass
wolf	1	1	7
";
        let monstats = "Id	Code	*hcIdx
wolfy	WW	7
";
        let ms2 = format!("Id	BaseW	{}
wolfy	hth	{}
", WOLF_FLAGS.iter().map(|f| format!("m{f}")).collect::<Vec<_>>().join("	"), vec!["1"; WOLF_FLAGS.len()].join("	"));
        let plr = "Name	Code
Death	DT
Neutral	NU
Walk	WL
Run	RN
GetHit	GH
TownNeutral	TN
TownWalk	TW
Attack1	A1
";
        let skills = "skill	*Id	anim	srvdofunc	Param1	Param2	Param3	Param4	Param5	Param6	calc1
            Fury	248	A1	13		70	100	17	2	5	min((par5 + lvl -1), par6)
            Maul	232	A1	0		70					
";
        let ad = animdata("WWA1HTH", 13, 7);
        let t = Tables::parse(states, monstats, &ms2, plr, skills, None, Some(&ad));
        assert_eq!(t.forms[0].a1_action, Some((13, 7)), "{:?}", t.notes);
        let r = &t.rewinds[&248];
        assert!(!t.rewinds.contains_key(&232), "srvdofunc 13 only");
        assert_eq!((r.pct, r.keep_frame(7)), (70, 2));
        assert_eq!([1, 2, 3, 4, 20].map(|l| r.strikes(l)), [2, 3, 4, 5, 5]);
        // The draw: one clip frame per step (clip 13 s, dt 1 s): A1 steps = 14 + 5 per rollback.
        let stand = HeroMotion { mode: Locomotion::Neutral, rate: 1.0 };
        let clip_s = |_: &str, _: &str| Some(13.0f32);
        let steps_with = |level: Option<u8>, serial: u32, target: &dyn Fn(usize) -> Option<bool>| {
            let mut st = State::default();
            if let Some(l) = level {
                st.levels.insert((9, 248), l);
            }
            let s = Shaped { id: 9, ground_hd: [0.0; 2], pose: OtherPlayerPose::Cast { level: None, skill: 248, serial, target_hd: None, stand, rates: None }, form: t.forms[0].clone(), was_facing: None };
            let mut clips = Vec::new();
            loop {
                let u = unit(&mut st, &s, &t.skill_anim, &t.rewinds, &clip_s, 0.0, 1.0, target(clips.len()));
                if u.mode != UnitMode::Attack1 {
                    return clips;
                }
                clips.push(u.clip_t);
                assert!(clips.len() < 100);
            }
        };
        let steps = |level: Option<u8>, serial: u32| steps_with(level, serial, &|_| None);
        let l4 = steps(Some(4), 1);
        assert_eq!(l4.len(), 14 + 4 * 5, "{l4:?}");
        assert_eq!(&l4[..10], &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 2.0, 3.0, 4.0], "rolls back to frame 2 at the action frame");
        assert_eq!(steps(None, 1).len(), 14 + 5, "no level: level 1, two strikes");
        assert_eq!(steps(Some(2), 1).len(), 14 + 2 * 5);
        // The server's early stop: a target in reach at every rollback keeps the count; none at the first rollback
        // (the 8th step) plays the clip out once; a target gone after the first rollback stops after two strikes.
        assert_eq!(steps_with(Some(4), 1, &|_| Some(true)).len(), 14 + 4 * 5);
        assert_eq!(steps_with(Some(4), 1, &|_| Some(false)).len(), 14, "no target: no rollback");
        let two = steps_with(Some(4), 1, &|n| Some(n < 10));
        assert_eq!(two.len(), 14 + 5, "{two:?}");
        assert_eq!(&two[12..], &[7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0], "the second action frame plays on");
        // A large frame-hitch dt spanning multiple rollback intervals consumes all covered rewinds without overshooting.
        let mut st = State::default();
        st.levels.insert((9, 248), 5);
        let s = Shaped { id: 9, ground_hd: [0.0; 2], pose: OtherPlayerPose::Cast { level: None, skill: 248, serial: 99, target_hd: None, stand, rates: None }, form: t.forms[0].clone(), was_facing: None };
        let u0 = unit(&mut st, &s, &t.skill_anim, &t.rewinds, &clip_s, 0.0, 1.0, Some(true));
        assert_eq!((u0.mode, u0.clip_t), (UnitMode::Attack1, 0.0));
        // Jump dt = 17.0 (past 7 -> rewind #1 to 12 -> rewind #2 to 7 -> rewind #3 to 2): 3 rewinds consumed, 1 left.
        let u1 = unit(&mut st, &s, &t.skill_anim, &t.rewinds, &clip_s, 0.0, 17.0, Some(true));
        assert_eq!((u1.mode, u1.clip_t), (UnitMode::Attack1, 2.0));
        assert_eq!(st.tracks[&9].rewinds_left, 1);
    }

    /// The strike target search of the early stop: living server monsters within 4 subtiles (8 HD units) of the
    /// attacker's ground, not exempt, not dying or dead, never a shape-shifted player.
    #[test]
    fn multi_hit_target_is_a_living_server_monster_in_reach() {
        use crate::map_external_units::{ExternalUnit, ExternalUnits};
        let unit = |x: f32, z: f32, mode: UnitMode| ExternalUnit {
            monstats: "zombie1".into(), pos: [x, 0.0, z], facing: Some(0.0), mode, clip_t: 0.0, life: 1.0, rh: None, sh: None,
            ghostly_mode: None, parts: None, color_shift: None,
        };
        let key = |id: u32| crate::world_frame::server_key(1, id).unwrap();
        let none = BTreeSet::new();
        let mut store = ExternalUnits::default();
        assert!(!multi_hit_target(&store, [10.0, 10.0], &none), "empty");
        store.set(shape_key(5), unit(10.0, 10.0, UnitMode::Neutral));
        assert!(!multi_hit_target(&store, [10.0, 10.0], &none), "a shape-shifted player is no target");
        store.set(key(7), unit(18.5, 10.0, UnitMode::Neutral));
        assert!(!multi_hit_target(&store, [10.0, 10.0], &none), "8.5 HD units: beyond 4 subtiles");
        store.set(key(8), unit(10.0, 2.0, UnitMode::Dead));
        store.set(key(9), unit(4.0, 10.0, UnitMode::Death));
        assert!(!multi_hit_target(&store, [10.0, 10.0], &none), "dying and dead units are no targets");
        store.set(key(10), unit(15.0, 15.0, UnitMode::Attack1));
        assert!(multi_hit_target(&store, [10.0, 10.0], &none), "7.07 HD units: in reach");
        assert!(!multi_hit_target(&store, [10.0, 10.0], &[10].into_iter().collect()), "an exempt unit (pet, NPC) is no target");
    }

    #[test]
    fn shape_keys_are_not_server_spawns() {
        let k = shape_key(7);
        assert_eq!(crate::world_frame::server_unit(k), Some((7, SHAPE_SPAWN)));
        assert!(crate::map_external_units::external_id(k).is_some());
    }

    fn installed_read() -> impl Fn(&str) -> Result<Vec<u8>, String> {
        move |rel: &str| d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// druid-skills3 (CL1.skill-223/228): the form prefetch map from the installed skills.txt / playerclass.txt: the
    /// Druid (class 5, the 0x59 index) takes wolf and bear; no other class takes a form.
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_class_forms_prefetch_the_druid_wereforms() {
        let read = installed_read();
        let t = Tables::read(&read).unwrap();
        let named: BTreeMap<u8, Vec<&str>> = t.class_forms.iter().map(|(c, v)| (*c, v.iter().map(|&i| t.forms[i].monstats.as_str()).collect())).collect();
        println!("FORMPREFETCH class forms {named:?} notes {:?}", t.notes);
        assert_eq!(named.keys().copied().collect::<Vec<_>>(), vec![5u8], "{named:?}");
        let mut druid = named[&5].clone();
        druid.sort_unstable();
        assert_eq!(druid, vec!["bear", "wolf"]);
    }

    /// Installed data: the forms of states.txt, the Druid skills' anims, and the kind load (map_cows flag rule):
    /// wolf / bear (no mDT / mDD) load without death / dead, fallen1 (every flag) loads as before, Andariel has no mKB,
    /// and a kind without a monstats2 row (`notaform`, the wolf files under another dir) loads by the general rule
    /// for a kind with neutral, walk and an attack but no death clip (the ally admission, as `act5barb2`), not by the
    /// form flags.
    #[test]
    #[ignore = "needs the installed game files (D2R_GAME_FILES)"]
    fn installed_forms_and_form_kind_load() {
        let read = installed_read();
        let t = Tables::read(&read).unwrap();
        let forms: Vec<(u16, &str, &str, &str)> = t.forms.iter().map(|f| (f.state, f.state_name.as_str(), f.monstats.as_str(), f.hd_dir.as_str())).collect();
        println!("SHAPE forms {forms:?} disguise {:?} notes {:?}", t.disguise, t.notes);
        assert!(forms.contains(&(139, "wolf", "wolf", "wolf")) && forms.contains(&(140, "bear", "bear", "bear")), "{forms:?}");
        for f in t.forms.iter().filter(|f| f.monstats == "wolf" || f.monstats == "bear") {
            assert_eq!(f.flags, flags(WOLF_FLAGS), "{} monstats2 flags", f.monstats);
        }
        let skills = String::from_utf8(read(SKILLS).unwrap()).unwrap();
        for (name, want) in [("Fury", "A1"), ("Rabies", "S3"), ("Shock Wave", "SC"), ("Maul", "A1")] {
            let r = table(&skills).into_iter().find(|r| col(r, "skill") == name).unwrap();
            let id: u32 = col(&r, "*Id").parse().unwrap();
            let row = t.skill_anim[&id];
            let wolf = t.forms.iter().find(|f| f.monstats == "wolf").unwrap();
            println!("SHAPE skill {name} ({id}) anim {want} -> plrmode {row} -> wolf {}", MONMODES[usize::from(convert_mode(row, wolf.flags))]);
        }
        use crate::map_cows::{flag_unset, kind_mode_flags};
        for k in ["wolf", "bear"] {
            let f = kind_mode_flags(&read, k);
            assert!(flag_unset(f, "death") && flag_unset(f, "dead") && !flag_unset(f, "walk"), "{k} {f:?}");
        }
        let f = kind_mode_flags(&read, "fallen1");
        assert!(["death", "dead", "neutral", "walk", "gethit", "knockback"].iter().all(|c| !flag_unset(f, c)), "fallen1 {f:?}");
        let f = kind_mode_flags(&read, "andariel");
        assert!(flag_unset(f, "knockback") && !flag_unset(f, "death"), "andariel {f:?}");
        assert_eq!(kind_mode_flags(&read, "notaform"), None);
        // The kind load: the ordinary rule kept for a non-form kind (wolf files under another dir and monstats id).
        let alias = |rel: &str| read(&rel.replace("enemy/notaform", "enemy/wolf"));
        use crate::map_units::UnitKind;
        let rows = vec![UnitKind::blank("wolf", "wolf"), UnitKind::blank("bear", "bear"), UnitKind::blank("fallen1", "fallen1"), UnitKind::blank("notaform", "notaform")];
        let (c, loaded) = crate::map_cows::Cows::load_kinds_selectable(&alias, rows, 4);
        let names: Vec<String> = loaded.iter().map(|k| k.monstats.clone()).collect();
        println!("SHAPE loaded {names:?} withheld {:?}", c.withheld);
        assert!(["wolf", "bear", "fallen1", "notaform"].iter().all(|k| names.iter().any(|n| n == k)), "{names:?} {:?}", c.withheld);
        assert!(c.withheld.is_empty(), "{:?}", c.withheld);
        for k in ["wolf", "bear"] {
            for clip in ["neutral", "walk", "run", "attack1", "gethit"] {
                assert!(c.clip_seconds(k, clip).is_some(), "{k} {clip}");
            }
            assert!(c.clip_seconds(k, "death").is_none());
        }
        // The per-frame unit: walk -> WL, Run -> RN, Death -> NU (no DT flag), a Fury cast -> A1 then the stand pose.
        let clip_s = |m: &str, clip: &str| c.clip_seconds(m, clip);
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let ready = |_: &str| true;
        let walk = OtherPlayerPose::Loco(HeroMotion { mode: Locomotion::Walk, rate: 1.0 });
        let t0 = std::time::Instant::now();
        while mini_unit(&root, 9, &[139], [0.0, 0.0], walk, &ready, &clip_s, 0.0, 0.0).is_none() {
            assert!(t0.elapsed().as_secs() < 30, "tables did not load");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut at = [0.0f32, 0.0];
        let mut step = |pose: OtherPlayerPose, states: &[u16], dxz: [f32; 2]| {
            at = [at[0] + dxz[0], at[1] + dxz[1]];
            mini_unit(&root, 9, states, at, pose, &ready, &clip_s, 0.0, 1.0 / 60.0)
        };
        let u = step(walk, &[139], [0.1, 0.0]).unwrap().1;
        assert_eq!((u.monstats.as_str(), u.mode), ("wolf", UnitMode::Walk));
        assert!(u.facing.unwrap().abs() < 1e-4, "faces +X motion");
        let run = OtherPlayerPose::Loco(HeroMotion { mode: Locomotion::Run, rate: 1.0 });
        assert_eq!(step(run, &[140], [0.0, 0.1]).unwrap().1.mode, UnitMode::Run, "bear runs");
        assert_eq!(step(OtherPlayerPose::Death, &[140], [0.0; 2]).unwrap().1.mode, UnitMode::Neutral, "DT -> NU");
        let fury = table(&skills).into_iter().find(|r| col(r, "skill") == "Fury").and_then(|r| col(&r, "*Id").parse::<u32>().ok()).unwrap();
        let stand = HeroMotion { mode: Locomotion::Neutral, rate: 1.0 };
        // The unit stands at (0.1, 0.1) after the two moves: the target lies along -X.
        let cast = OtherPlayerPose::Cast { level: None, skill: fury, serial: 1, target_hd: Some([-5.0, 0.1]), stand, rates: None };
        let u = step(cast, &[139], [0.0; 2]).unwrap().1;
        assert_eq!(u.mode, UnitMode::Attack1, "Fury A1 in the wolf");
        assert!((u.facing.unwrap().abs() - std::f32::consts::PI).abs() < 1e-3, "faces its target (-X)");
        let d = c.clip_seconds("wolf", "attack1").unwrap();
        let mut frames = 0;
        while step(cast, &[139], [0.0; 2]).unwrap().1.mode == UnitMode::Attack1 {
            frames += 1;
            assert!(frames < 600);
        }
        let wolf = t.forms.iter().find(|f| f.monstats == "wolf").unwrap();
        let (n, action) = wolf.a1_action.expect("wolf A1 animdata");
        let r = &t.rewinds[&fury];
        // A failed formula used to predict and play the same single clip.
        assert_eq!([1, 2, 3, 4, 5, 20].map(|level| r.strikes(level)), [2, 3, 4, 5, 5, 5]);
        assert_eq!(r.keep_frame(action), 2);
        let span = |repeats: u32| d * (1.0 + repeats as f32 * (action - r.keep_frame(action)) as f32 / n as f32);
        println!("SHAPE Fury A1 {d:.3} s, animdata {n} frames action {action}, rollback {}% to {}, level 1 played {frames} frames ({:.3} s expected), then {:?}",
            r.pct, r.keep_frame(action), span(1), step(cast, &[139], [0.0; 2]).unwrap().1.mode);
        assert_eq!((n, action, r.pct), (13, 7, 70));
        assert!((frames as f32 / 60.0 - span(1)).abs() < 0.05);
        // Level 5 from the cast packet: five strikes.
        note_cast_level(9, fury, 5);
        let cast5 = OtherPlayerPose::Cast { level: None, skill: fury, serial: 2, target_hd: Some([-5.0, 0.1]), stand, rates: None };
        let mut frames5 = 0;
        while step(cast5, &[139], [0.0; 2]).unwrap().1.mode == UnitMode::Attack1 {
            frames5 += 1;
            assert!(frames5 < 600);
        }
        println!("SHAPE Fury level 5: {frames5} frames ({:.3} s expected)", span(4));
        assert!((frames5 as f32 / 60.0 - span(4)).abs() < 0.05);
        // No form state: the player draws as the player.
        assert!(step(walk, &[], [0.1, 0.0]).is_none());
    }
}
