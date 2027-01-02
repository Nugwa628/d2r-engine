//! equip: the connected client's worn equipment on the hero rigs, and the clip of a skill in the weapon class.
//!
//! Inputs are the server's item messages (0x9C / 0x9D: items.txt code and body location of each worn item, d2r-client
//! `play::movement::others::worn_of`). The look itself is the character select rule (`frontend_hero::gfx`:
//! the statstring components of `INVENTORY_GetItemSaveGfxInfo`, the armor parts, the held item units and the weapon
//! family of `COMPOSIT_GetWeaponClassCode`). This module adds what the connected world needs beyond that:
//!
//! - **Skill action clips** ([`skill_action`]): skills.txt `anim` is the plrmode of a skill (SC, A1, A2, S1..S4,
//!   TH, KK, SQ). The clip is the skill's own state of the class state machine (`skillIndex` = the skill row, its
//!   first step; a changed row takes only states of its own plrmode, a renamed one only those that name it) when it has one, else the generic state of
//!   that plrmode, of `seqtrans` for a sequence (`locomotion::family_clip`), in both cases the binding of the
//!   weapon family (`animationBindings[<family>]`). SOURCE: the installed state machines. A state without a binding
//!   of the family plays its `hth` binding (HYPOTHESIS, noted per look; the original fallback is UNRESOLVED). A
//!   plrmode with no binding at all plays the clip of [`fallback_modes`] (HYPOTHESIS).
//! - **Helm** ([`helm`]): the helm unit (items.json asset of the item's gfx code) is attached in composit slot 0 at
//!   the hero's head socket ([`HEAD_SOCKET`]) with the item's `OverrideAttachmentTransformComponent` row of the
//!   class, else the hero's `DefaultAttachmentTransformComponent` slot 0 (the hand slots' order, `attachment`).
//!   Its `ChangeMeshLayersOnAttachComponent` (the default change, or the class override: the Warlock row) hides
//!   `layersToHide` and shows `layersToShow` on the hero's model components ([`apply_layers`]): every installed
//!   hero head has `visibleLayers` 33 (1 + 32) and the helms hide 32 and show 128 (helmet hair). SOURCE fields;
//!   HYPOTHESIS: the change acts on the components that show a hidden layer (the heads; the other parts carry layer
//!   1 only). The helm mesh is skinned to the ground-drop squash rig; worn, it is drawn at its bind pose (authored
//!   rows, HYPOTHESIS: the squash bones animate only the drop).
//! - **Sorceress hands** ([`hands`]): the viewer's Sorceress equipment (`weaponcast::Held`) draws a
//!   right-hand weapon and a shield; the worn weapon and shield go there.
//!
//! Off switch: `D2R_CLIENT_EQUIP=0` (the local hero is drawn bare as before; other players keep their looks).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::frontend_hero::gfx::Items;

pub const ENV: &str = "D2R_CLIENT_EQUIP";

/// Whether the local hero wears its items (default on).
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

pub const HELM_ENV: &str = "D2R_CLIENT_HELM";

/// Whether worn helms are drawn on the hero rigs (default on; `D2R_CLIENT_HELM=0` off).
pub fn helm_on() -> bool {
    std::env::var(HELM_ENV).map_or(true, |v| v.trim() != "0")
}

pub const OWN_UNIT_ENV: &str = "D2R_CLIENT_OWN_UNIT";

/// Whether a worn item draws the HD unit of its own code (default on; `D2R_CLIENT_OWN_UNIT=0`: the unit of its
/// `alternategfx`, the character select rule).
pub fn own_unit_on() -> bool {
    std::env::var(OWN_UNIT_ENV).map_or(true, |v| v.trim() != "0")
}

/// the worn helm and held items draw the HD unit of their own item code, not of their `alternategfx`.
/// The statstring rule ([`decode_appearance`](crate::frontend_hero::gfx::decode_appearance)) knows
/// only the component slot, i.e. the gfx code: a scepter (`scp`, gfx `mac`) decodes to the mace. In the world the
/// server names each worn item's code. SOURCE (installed `data/hd/items/items.json`): every one of the 420
/// weapons.txt / armor.txt records with an `alternategfx` has its own entry, 205 of them with another unit than
/// their gfx code (`scp` -> `scepter/scepter`, `mac` -> `mace/mace`; `sml` -> `shield/small_shield`, `buc` ->
/// `shield/buckler`). The user's capture of an ethereal scepter (2026-11-29) shows a scepter head, not a mace.
/// HYPOTHESIS that the HD client picks the unit by the item's own code (the entries are otherwise unused).
/// Each decoded slot (0 head, 5 right hand, 6 left hand, 7 shield) is matched back to the worn item whose gfx unit it
/// is (5 prefers `rarm`, 6 prefers `larm`). Returns the replacements made.
pub fn own_units(items: &Items, worn: &[(String, String)], a: &mut crate::frontend_hero::gfx::Appearance) -> Vec<String> {
    let mut notes = Vec::new();
    if !own_unit_on() {
        return notes;
    }
    let gfx_unit = |code: &str| items.row(code).ok().and_then(|r| items.component_unit_path(&r.gfx).ok());
    let own = |unit: &str, locs: &[&str]| -> Option<String> {
        let mut c: Vec<&(String, String)> = worn.iter().filter(|(k, l)| locs.contains(&l.as_str()) && gfx_unit(k).as_deref() == Some(unit)).collect();
        c.sort_by_key(|(_, l)| locs.iter().position(|x| x == l));
        c.first().and_then(|(k, _)| items.unit_path(k).ok())
    };
    if let Some(h) = a.head.clone() {
        if let Some(u) = own(&h, &["head"]).filter(|u| *u != h) {
            notes.push(format!("0: {h} -> {u}"));
            a.head = Some(u);
        }
    }
    for (slot, unit) in a.held.iter_mut() {
        let locs: &[&str] = match slot { 5 => &["rarm", "larm"], 6 => &["larm", "rarm"], _ => &["larm", "rarm"] };
        if let Some(u) = own(unit, locs).filter(|u| u != unit) {
            notes.push(format!("{slot}: {unit} -> {u}"));
            *unit = u;
        }
    }
    notes
}

type LocoRows = Vec<(crate::locomotion::Locomotion, String, String)>;

/// The Sorceress avatar's locomotion rows per weapon family (registered by the avatar load).
static AVATAR_LOCO: std::sync::Mutex<BTreeMap<String, LocoRows>> = std::sync::Mutex::new(BTreeMap::new());

/// Avatar load (`map_avatar`, equip HOOK): the walk / run / neutral rows of every weapon family of the
/// Sorceress state machine (`family_clips`), kept to the clips the bundle `bundle` holds (a missing family clip
/// takes the hth row of the mode, HYPOTHESIS, one note). Returns the clips to load with the avatar and the notes.
pub fn register_avatar_loco(source: &mut dyn d2r_assets::source::AssetSource, states: &Value, plrmode: &[BTreeMap<String, String>], bundle: &str) -> (Vec<String>, Vec<String>) {
    let mut notes = Vec::new();
    let Ok(bytes) = source.read(bundle) else {
        notes.push(format!("equip avatar family locomotion WITHHELD (bundle {bundle} unreadable)"));
        return (vec![], notes);
    };
    let mut seen: BTreeMap<String, bool> = BTreeMap::new();
    let mut present = |c: &str| *seen.entry(c.to_string()).or_insert_with(|| {
        d2r_assets::gr2::Reader::new(bytes.bytes()).ok().and_then(|mut r| d2r_animation::decode::read_animation(&mut r, c).ok()).is_some_and(|a| a.duration.is_finite() && a.duration > 0.)
    });
    let hth = crate::locomotion::family_clips(states, plrmode, "hth").loco;
    let mut all = BTreeMap::new();
    let mut clips = Vec::new();
    for class in crate::weaponcast::WeaponClass::ALL {
        let family = class.token();
        let mut rows = LocoRows::new();
        for (m, label, clip) in crate::locomotion::family_clips(states, plrmode, family).loco {
            if present(&clip) {
                rows.push((m, label, clip));
            } else if let Some(h) = hth.iter().find(|r| r.0 == m).filter(|r| present(&r.2)) {
                notes.push(format!("equip avatar {family} {m:?}: {clip} not in the bundle, hth {} (HYPOTHESIS)", h.2));
                rows.push(h.clone());
            }
        }
        clips.extend(rows.iter().map(|r| r.2.clone()));
        all.insert(family.to_string(), rows);
    }
    if let Ok(mut g) = AVATAR_LOCO.lock() {
        *g = all;
    }
    clips.sort();
    clips.dedup();
    (clips, notes)
}

/// A weapon class switch of the Sorceress avatar (`Held`, equip HOOK): its locomotion rows become the rows of
/// `family`, so the client's walk / run / neutral (`apply_hero_motion`) plays that family. Notes.
pub fn avatar_family(actor: &mut crate::map_actor::PlayerActor, family: &str) -> Vec<String> {
    let rows = AVATAR_LOCO.lock().ok().and_then(|g| g.get(family).cloned());
    match rows {
        Some(r) if !r.is_empty() => {
            let mut notes = actor.enable_locomotion(&r);
            notes.push(format!("locomotion {family}: {:?}", r.iter().map(|x| x.2.as_str()).collect::<Vec<_>>()));
            notes
        }
        _ => vec![format!("locomotion {family}: no registered rows, the previous rows stay")],
    }
}

/// The hero socket of composit slot 0 (head): every installed hero rig (all eight classes) has a bone `helmet` next
/// to `R_weapon_attach`, `L_weapon_attach` and `shield_attach` (CPU, `installed_equipment_batch`); only the Amazon
/// also has `head_attach`. HYPOTHESIS: `helmet` is the slot 0 socket (the hand slots' names are SOURCE).
pub const HEAD_SOCKET: &str = "helmet";
/// Bone names tried for the head slot, in order (the first present in the rig).
pub const HEAD_SOCKETS: [&str; 2] = ["helmet", "head_attach"];

/// The generic plrmode codes a look prepares besides locomotion (attacks, casts, skills, throw, kick).
pub const ACTION_MODES: [&str; 9] = ["A1", "A2", "SC", "S1", "S2", "S3", "S4", "TH", "KK"];

/// The plrmodes played instead of `mode`, in order, when a class has no state or record for it (HYPOTHESIS).
pub(crate) fn fallback_modes(mode: &str, use_attack_rate: bool) -> &'static [&'static str] {
    match mode {
        "A2" => &["A1", "SC"],
        "S1" | "S2" | "S3" | "S4" | "TH" | "KK" if use_attack_rate => &["A1", "SC"],
        "S1" | "S2" | "S3" | "S4" | "TH" | "KK" => &["SC", "A1"],
        _ => &[],
    }
}

/// The plrmode of a sequence without a usable own state: its `seqtrans`, else A1 with `UseAttackRate`, else SC.
pub(crate) fn sequence_action_mode(seqtrans: &str, use_attack_rate: bool) -> &str {
    if ACTION_MODES.contains(&seqtrans) { seqtrans } else if use_attack_rate { "A1" } else { "SC" }
}

/// Which of a state machine's `skillIndex` states belong to a skills.txt row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowIdentity<'a> {
    Retail,
    Changed,
    /// Another skill than the installed row of this id, by its `skill` name.
    Renamed(&'a RenamedRow),
}

/// A renamed row's new `skill` name and the labels of its id's states in the installed machines.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct RenamedRow {
    pub name: String,
    pub installed: BTreeSet<String>,
}

impl RowIdentity<'static> {
    pub(crate) fn of(id: u32) -> Self {
        if d2r_assets::skill_identity::retail(id) {
            return Self::Retail;
        }
        mounted_renames().get(&id).map_or(Self::Changed, Self::Renamed)
    }
}

impl RowIdentity<'_> {
    /// A renamed row owns only authored states: none the installed machines hold, and labelled with the whole new name.
    pub(crate) fn names(self, state: &Value) -> bool {
        let Self::Renamed(row) = self else { return true };
        let squash = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        let (label, name) = (state_label(state), squash(&row.name));
        !name.is_empty()
            && !row.installed.contains(&label)
            && std::iter::once(0)
                .chain(label.match_indices(|c: char| !c.is_ascii_alphanumeric()).map(|(at, sep)| at + sep.len()))
                .any(|start| squash(&label[start..]) == name)
    }

    pub(crate) fn owns(self, state: &Value, mode_id: Option<u64>) -> bool {
        self == Self::Retail || (mode_id.is_some() && state["modeId"].as_u64() == mode_id && self.names(state))
    }
}

/// The rows of `active` skills.txt whose `skill` name differs from the row of the same id in `base`: id -> new name.
pub(crate) fn renamed_rows(active: &[u8], base: &[u8]) -> BTreeMap<u32, String> {
    let names = |bytes: &[u8]| -> BTreeMap<u32, String> {
        crate::attack::tsv(bytes).iter().filter_map(|r| Some((r.get("*Id")?.parse().ok()?, r.get("skill")?.clone()))).collect()
    };
    let base = names(base);
    names(active).into_iter().filter(|(id, name)| base.get(id).is_some_and(|b| !b.eq_ignore_ascii_case(name))).collect()
}

/// The class folders of the installed player state machines.
const PLAYER_FOLDERS: [&str; 8] = ["amazon", "sorceress", "necromancer", "paladin", "barbarian", "druid", "assassin", "warlock"];

/// The renamed rows with their installed state labels; `installed` reads a file of the installed game.
pub(crate) fn renamed_states(renames: BTreeMap<u32, String>, installed: impl Fn(&str) -> Result<Vec<u8>, String>) -> BTreeMap<u32, RenamedRow> {
    let mut rows: BTreeMap<u32, RenamedRow> = renames.into_iter().map(|(id, name)| (id, RenamedRow { name, installed: BTreeSet::new() })).collect();
    for folder in PLAYER_FOLDERS {
        let path = format!("data/hd/character/player/{folder}/{folder}_state_machine.json");
        let machine = installed(&path).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()));
        match machine {
            Ok(machine) => {
                for s in machine["states"].as_array().into_iter().flatten() {
                    if let Some(row) = s["skillIndex"].as_u64().and_then(|id| u32::try_from(id).ok()).and_then(|id| rows.get_mut(&id)) {
                        row.installed.insert(state_label(s));
                    }
                }
            }
            Err(e) => eprintln!("equip: installed states of {path} UNRESOLVED ({e}): renamed rows match them by name only"),
        }
    }
    rows
}

fn mounted_renames() -> &'static BTreeMap<u32, RenamedRow> {
    static NONE: BTreeMap<u32, RenamedRow> = BTreeMap::new();
    static RENAMES: std::sync::OnceLock<BTreeMap<u32, RenamedRow>> = std::sync::OnceLock::new();
    let Some(gf) = d2r_assets::gamefiles::active().filter(|gf| gf.has_overlays()) else { return &NONE };
    RENAMES.get_or_init(|| {
        const SKILLS: &str = "data/global/excel/skills.txt";
        match gf.read(SKILLS).and_then(|active| Ok(renamed_rows(&active, &gf.read_base(SKILLS)?))) {
            Ok(rows) => renamed_states(rows, |path| gf.read_base(path).map_err(|e| e.to_string())),
            Err(e) => {
                eprintln!("equip: renamed skill rows UNRESOLVED ({e}): changed rows match states by plrmode only");
                BTreeMap::new()
            }
        }
    })
}

/// The right-hand weapon and the shield of a worn list for the Sorceress avatar (`Held`): the first weapon in
/// `rarm`, else in `larm`; the first shield in either arm. Codes the install does not know are left out.
pub fn hands(items: &Items, worn: &[(String, String)]) -> (Option<String>, Option<String>) {
    let of = |loc: &str, kind: &str| {
        worn.iter().filter(|(_, l)| l == loc).find(|(c, _)| items.row(c).is_ok_and(|r| items.types.is(&r.type_code, kind))).map(|(c, _)| c.clone())
    };
    (of("rarm", "weap").or_else(|| of("larm", "weap")), of("rarm", "shld").or_else(|| of("larm", "shld")))
}

/// One active skill of a class: skills.txt row id and `anim` (plrmode code).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillMode {
    pub id: u32,
    pub mode: String,
}

/// skills.txt active skills by `charclass` (playerclass.txt `Code`), plus the modes of every row (any class: item
/// charges and oskills cast a skill of another class with that skill's `anim`).
#[derive(Clone, Debug, Default)]
pub struct SkillModes {
    pub by_class: BTreeMap<String, Vec<SkillMode>>,
    pub mode_of: std::sync::Arc<BTreeMap<u32, String>>,
    /// Passive rows: a state that names one is no action.
    pub passive: BTreeSet<u32>,
    /// The generic mode of every active sequence (`anim` SQ): its `seqtrans` action mode, else A1 with `UseAttackRate`, else SC.
    pub sequence_mode: std::sync::Arc<BTreeMap<u32, String>>,
    /// Rows with `UseAttackRate` = 1.
    pub use_attack_rate: std::sync::Arc<BTreeSet<u32>>,
}

impl SkillModes {
    pub fn from_rows(rows: &[BTreeMap<String, String>]) -> Self {
        let mut out = Self::default();
        let (mut mode_of, mut sequence_mode) = (BTreeMap::new(), BTreeMap::new());
        let mut use_attack_rate = BTreeSet::new();
        for r in rows {
            let get = |k: &str| r.get(k).map_or("", |v| v.trim());
            let (Ok(id), mode) = (get("*Id").parse::<u32>(), get("anim")) else { continue };
            if mode.is_empty() {
                continue;
            }
            mode_of.insert(id, mode.to_string());
            if get("passive") == "1" {
                out.passive.insert(id);
                continue;
            }
            let attack_rate = get("UseAttackRate") == "1";
            if attack_rate {
                use_attack_rate.insert(id);
            }
            if mode == "SQ" {
                let next = sequence_action_mode(get("seqtrans"), attack_rate);
                sequence_mode.insert(id, next.to_string());
            }
            if !get("charclass").is_empty() {
                out.by_class.entry(get("charclass").to_string()).or_default().push(SkillMode { id, mode: mode.to_string() });
            }
        }
        out.mode_of = std::sync::Arc::new(mode_of);
        out.sequence_mode = std::sync::Arc::new(sequence_mode);
        out.use_attack_rate = std::sync::Arc::new(use_attack_rate);
        out
    }
}

/// The clip of `family` in state `s` (first variant when the state lists randomized attack variants like Fend / Zeal),
/// else its `hth` clip (bool: the hth fallback was taken).
fn binding(s: &Value, family: &str) -> Option<(String, bool)> {
    let first = |f: &str| {
        s["animationBindings"][f]
            .as_array()
            .filter(|c| !c.is_empty())
            .and_then(|c| c[0].as_str())
            .filter(|c| !c.is_empty())
            .map(str::to_string)
    };
    first(family).map(|c| (c, false)).or_else(|| first("hth").map(|c| (c, family != "hth")))
}

fn mode_id(plrmode: &[BTreeMap<String, String>], mode: &str) -> Option<u64> {
    plrmode.iter().position(|r| r.get("Code").map(|c| c.trim()) == Some(mode)).map(|i| i as u64)
}

/// The states of skill `id` in stepIndex order, those its row [`RowIdentity::owns`].
fn own_states<'a>(states: &'a Value, plrmode: &[BTreeMap<String, String>], id: u32, row: RowIdentity, mode: &str) -> Vec<(u64, &'a Value)> {
    let want = mode_id(plrmode, mode);
    let mut own: Vec<(u64, &Value)> = states["states"].as_array().into_iter().flatten()
        .filter(|s| s["skillIndex"].as_i64() == Some(i64::from(id)) && row.owns(s, want))
        .map(|s| (s["stepIndex"].as_u64().unwrap_or(0), s))
        .collect();
    own.sort_by_key(|(step, _)| *step);
    own
}

/// The generic state of `mode` and the first clip it lists for `family`, else for `hth`.
fn first_variant(states: &Value, plrmode: &[BTreeMap<String, String>], mode: &str, family: &str) -> Option<(String, String, bool)> {
    let id = mode_id(plrmode, mode)?;
    let state = states["states"].as_array()?.iter().find(|s| {
        s["modeId"].as_u64() == Some(id) && s["skillIndex"].as_i64().is_none_or(|i| i < 0) && s["stepIndex"].as_u64().is_none_or(|k| k == 0)
    })?;
    let (clip, fallback) = binding(state, family)?;
    Some((state_label(state), clip, fallback))
}

/// The generic state of `mode` in `family` ([`crate::locomotion::family_clip`]); a state that lists variants (claw attacks) plays its first.
fn mode_action(states: &Value, plrmode: &[BTreeMap<String, String>], mode: &str, family: &str) -> Result<(String, String, bool), String> {
    crate::locomotion::family_clip(states, plrmode, mode, family).or_else(|e| first_variant(states, plrmode, mode, family).ok_or(e))
}

fn state_label(s: &Value) -> String {
    s["_name"].as_str().filter(|n| !n.is_empty()).or_else(|| s["name"].as_str()).unwrap_or_default().to_string()
}

/// The (state label, clip, hth fallback) of skill `id` cast in plrmode `mode` with the weapon family `family`: the
/// skill's own first-step state, else the generic state of `mode` (module note).
pub fn skill_action(states: &Value, plrmode: &[BTreeMap<String, String>], id: u32, mode: &str, family: &str) -> Result<(String, String, bool), String> {
    skill_action_of(states, plrmode, id, RowIdentity::of(id), mode, family)
}

fn skill_action_of(states: &Value, plrmode: &[BTreeMap<String, String>], id: u32, row: RowIdentity, mode: &str, family: &str) -> Result<(String, String, bool), String> {
    states["states"].as_array().ok_or("state machine has no states")?;
    let own = own_states(states, plrmode, id, row, mode);
    if let [(step, s), rest @ ..] = own.as_slice()
        && rest.first().is_none_or(|(next, _)| next != step)
        && let Some((clip, fallback)) = binding(s, family)
    {
        return Ok((state_label(s), clip, fallback));
    }
    generic_action(states, plrmode, row == RowIdentity::Retail, mode, family).map_err(|e| format!("skill {id} mode {mode}: {e}"))
}

/// The generic state of `mode` for a skill without a usable own state.
fn generic_action(states: &Value, plrmode: &[BTreeMap<String, String>], retail: bool, mode: &str, family: &str) -> Result<(String, String, bool), String> {
    // A mod's own skill plays a variant of its weapon rather than the single bare-hand clip.
    if !retail && let Some(own) = first_variant(states, plrmode, mode, family).filter(|(_, _, fallback)| !fallback) {
        return Ok(own);
    }
    mode_action(states, plrmode, mode, family)
}

/// The action clips of one look: generic plrmode codes and the class's skills, each (state label, clip).
#[derive(Clone, Debug, Default)]
pub struct Actions {
    /// Unarmed A1 in binding order, independent of sorted preload order.
    pub unarmed_a1: Vec<String>,
    pub modes: BTreeMap<String, (String, String)>,
    pub skills: BTreeMap<u32, (String, String)>,
    pub notes: Vec<String>,
    /// skills.txt `anim` of every row (a skill of another class: item charges, oskills).
    pub mode_of: std::sync::Arc<BTreeMap<u32, String>>,
    /// [`SkillModes::sequence_mode`].
    pub sequence_mode: std::sync::Arc<BTreeMap<u32, String>>,
    /// [`SkillModes::use_attack_rate`].
    pub use_attack_rate: std::sync::Arc<BTreeSet<u32>>,
    /// [`SkillModes::passive`].
    pub passive: std::sync::Arc<BTreeSet<u32>>,
    /// The installed steps (stepIndex order, each (state label, clip)) of a skill whose own states have
    /// more than one step (Barbarian Leap 132: windup, air, land; Leap Attack 143: windup, air, land, land without
    /// a target).
    pub steps: BTreeMap<u32, Vec<(String, String)>>,
}

impl Actions {
    /// Every clip the actions name (sorted, unique).
    pub fn clips(&self) -> Vec<String> {
        let mut v: Vec<String> = self.modes.values().chain(self.skills.values()).chain(self.steps.values().flatten()).map(|(_, c)| c.clone()).collect();
        v.extend(self.unarmed_a1.iter().cloned());
        v.sort();
        v.dedup();
        v
    }

    /// Drops every action that plays `clip` (a clip the install lacks); true when one was dropped.
    pub fn drop_clip(&mut self, clip: &str) -> bool {
        let before = self.modes.len() + self.skills.len();
        let n = self.unarmed_a1.len();
        self.unarmed_a1.retain(|name| name != clip);
        if let Some(next) = self.unarmed_a1.first() {
            if let Some((_, current)) = self.modes.get_mut("A1") {
                current.clone_from(next);
            }
        }
        self.modes.retain(|_, (_, c)| c != clip);
        self.skills.retain(|_, (_, c)| c != clip);
        self.steps.retain(|_, steps| steps.iter().all(|(_, c)| c != clip));
        let dropped = n != self.unarmed_a1.len() || before != self.modes.len() + self.skills.len();
        if dropped {
            self.notes.push(format!("{clip}: bound but not installed, removed from actions"));
        }
        dropped
    }

    /// The (state label, clip) of skill `id`: its own entry, else the generic entry of its skills.txt mode (a sequence:
    /// `seqtrans`) or of that mode's [`fallback_modes`]; a passive row has no generic entry.
    pub fn for_skill(&self, id: u32) -> Option<&(String, String)> {
        if let Some(own) = self.skills.get(&id) {
            return Some(own);
        }
        if self.passive.contains(&id) {
            return None;
        }
        let mode = self.sequence_mode.get(&id).or_else(|| self.mode_of.get(&id))?;
        let fallbacks = fallback_modes(mode, self.use_attack_rate.contains(&id));
        std::iter::once(mode.as_str()).chain(fallbacks.iter().copied()).find_map(|m| self.modes.get(m))
    }
}

/// The action clips of one class in `family`: its `charclass` skills and every skill its machine has a state for.
pub fn actions(states: &Value, plrmode: &[BTreeMap<String, String>], skills: &SkillModes, class_code: &str, family: &str) -> Actions {
    actions_of(states, plrmode, skills, class_code, family, &RowIdentity::of)
}

fn actions_of(states: &Value, plrmode: &[BTreeMap<String, String>], skills: &SkillModes, class_code: &str, family: &str, row_of: &dyn Fn(u32) -> RowIdentity<'static>) -> Actions {
    let mut out = Actions {
        mode_of: skills.mode_of.clone(),
        sequence_mode: skills.sequence_mode.clone(),
        use_attack_rate: skills.use_attack_rate.clone(),
        passive: std::sync::Arc::new(skills.passive.clone()),
        ..Default::default()
    };
    for m in ACTION_MODES {
        if m == "A1" && family == "hth" {
            if let Some((label, clips)) = crate::attack::unarmed_a1(states, plrmode) {
                out.modes.insert(m.to_owned(), (label, clips[0].clone()));
                out.unarmed_a1 = clips;
            } else {
                out.notes.push("mode A1 withheld (missing or ambiguous unarmed binding)".into());
            }
            continue;
        }
        match mode_action(states, plrmode, m, family) {
            Ok((label, clip, fallback)) => {
                if fallback {
                    out.notes.push(format!("mode {m}: no {family} clip, hth {clip} (HYPOTHESIS)"));
                }
                out.modes.insert(m.to_string(), (label, clip));
            }
            Err(e) => out.notes.push(format!("mode {m} withheld ({e})")),
        }
    }
    let class_skills = skills.by_class.get(class_code).into_iter().flatten().map(|s| s.id);
    // Innate skills and oskills: the machine's state serves them whatever the row's `charclass`.
    let state_skills = states["states"].as_array().into_iter().flatten()
        .filter_map(|s| s["skillIndex"].as_u64().and_then(|i| u32::try_from(i).ok()))
        .filter(|id| !skills.passive.contains(id));
    let mut seen = BTreeSet::new();
    for id in class_skills.chain(state_skills) {
        let Some(mode) = skills.mode_of.get(&id).filter(|_| seen.insert(id)) else { continue };
        let row = row_of(id);
        let retail = row == RowIdentity::Retail;
        if let Some(steps) = skill_steps(&own_states(states, plrmode, id, row, mode), family) {
            out.steps.insert(id, steps);
        }
        // A sequence whose own state is not usable plays its `seqtrans` mode.
        let (mut played, mut resolved) = (mode.as_str(), skill_action_of(states, plrmode, id, row, mode, family));
        if let (Err(_), Some(next)) = (&resolved, skills.sequence_mode.get(&id)) {
            (played, resolved) = (next.as_str(), generic_action(states, plrmode, retail, next, family));
        }
        if resolved.is_err() {
            let hit = fallback_modes(played, skills.use_attack_rate.contains(&id))
                .iter()
                .find_map(|&m| generic_action(states, plrmode, retail, m, family).ok().map(|a| (m, a)));
            if let Some((next, action)) = hit {
                out.notes.push(format!("skill {id}: no {played} state, plays {next} (HYPOTHESIS)"));
                (played, resolved) = (next, Ok(action));
            }
        }
        match resolved {
            Ok((label, clip, fallback)) => {
                // Generic states are already listed; only skill-own clips are kept per skill.
                if out.modes.get(played).is_some_and(|(_, c)| *c == clip) {
                    continue;
                }
                if fallback {
                    out.notes.push(format!("skill {id}: no {family} clip, hth {clip} (HYPOTHESIS)"));
                }
                out.skills.insert(id, (label, clip));
            }
            Err(e) => out.notes.push(format!("skill {id} withheld ({e})")),
        }

    }
    out
}

/// The (state label, clip) of every step of a skill's [`own_states`], when it has more than one step, their indices
/// are contiguous and every step binds a clip in `family` (else its `hth` clip); None otherwise.
fn skill_steps(own: &[(u64, &Value)], family: &str) -> Option<Vec<(String, String)>> {
    if own.len() < 2 {
        return None;
    }
    let first = own[0].0;
    if own.iter().zip(first..).any(|((step, _), want)| *step != want) {
        return None;
    }
    own.iter().map(|(_, s)| {
        let (clip, _) = binding(s, family)?;
        let label = s["_name"].as_str().filter(|n| !n.is_empty()).or_else(|| s["name"].as_str()).unwrap_or_default();
        Some((label.to_string(), clip))
    }).collect()
}

/// A helm attachment: the unit, its models, the local transform and the hero layer change (hide, show).
#[derive(Clone, Debug, PartialEq)]
pub struct Helm {
    pub unit: String,
    pub models: Vec<String>,
    pub local: [f32; 16],
    pub placement: &'static str,
    pub layers: Option<(u32, u32)>,
}

/// `ChangeMeshLayersOnAttachComponent` of an item unit for playerclass row `class_id`: the class override when the
/// unit has one, else the default change; None without the component.
pub fn attach_layers(unit: &[u8], class_id: u32) -> Result<Option<(u32, u32)>, String> {
    let v: Value = serde_json::from_slice(unit).map_err(|e| e.to_string())?;
    for e in v["entities"].as_array().into_iter().flatten() {
        for c in e["components"].as_array().into_iter().flatten().filter(|c| c["type"] == "ChangeMeshLayersOnAttachComponent") {
            let pick = c["playerClassOverrides"].get(class_id.to_string()).unwrap_or(&c["defaultLayerChange"]);
            let n = |k: &str| pick[k].as_u64().map(|x| x as u32).ok_or_else(|| format!("ChangeMeshLayersOnAttach {k}"));
            return Ok(Some((n("layersToHide")?, n("layersToShow")?)));
        }
    }
    Ok(None)
}

/// Applies a layer change to the hero's model components that show a hidden layer (the heads: `visibleLayers` 33);
/// returns the changed (entity, before, after). HYPOTHESIS: a component without a hidden layer keeps its layers
/// (shown layers are alternatives of the hidden ones, the helmet hair of the bare hair).
pub fn apply_layers(def: &mut d2r_assets::actor::ActorDefinition, (hide, show): (u32, u32)) -> Vec<(String, u32, u32)> {
    let mut changed = Vec::new();
    for m in def.models.iter_mut().filter(|m| m.visible_layers & hide != 0) {
        let after = (m.visible_layers & !hide) | show;
        if after != m.visible_layers {
            changed.push((m.entity.clone(), m.visible_layers, after));
            m.visible_layers = after;
        }
    }
    changed
}

/// The helm of `unit_path` on the class `class_id` (playerclass row) with the hero entity's slot defaults.
pub fn helm(source: &mut dyn d2r_assets::source::AssetSource, unit_path: &str, defaults: &BTreeMap<u32, [f32; 16]>, class_id: u32) -> Result<Helm, String> {
    let bytes = source.read(unit_path).map_err(|e| format!("{unit_path}: {e}"))?.bytes().to_vec();
    let models = crate::map_cows::item_models(&bytes).map_err(|e| format!("{unit_path}: {e}"))?;
    let (local, placement) = crate::frontend_hero::attachment(defaults, &bytes, 0, class_id).map_err(|e| format!("{unit_path}: {e}"))?;
    let layers = attach_layers(&bytes, class_id).map_err(|e| format!("{unit_path}: {e}"))?;
    Ok(Helm { unit: unit_path.to_string(), models, local, placement, layers })
}

/// The head socket of a rig: the first of [`HEAD_SOCKETS`] whose bone exists.
pub fn head_socket(has: impl Fn(&str) -> bool) -> Option<&'static str> {
    HEAD_SOCKETS.into_iter().find(|b| has(b))
}

/// The bone names of an installed skeleton.
pub fn skeleton_bones(source: &mut dyn d2r_assets::source::AssetSource, path: &str) -> Result<Vec<String>, String> {
    let bytes = source.read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut r = d2r_assets::gr2::Reader::new(bytes.bytes()).map_err(|e| format!("{path}: {e}"))?;
    Ok(d2r_assets::skeleton::read_skeleton(&mut r).map_err(|e| format!("{path}: {e}"))?.bones.into_iter().map(|b| b.name).collect())
}

/// Puts the helm `head` (items.json unit path) on a resolved hero before its set loads: a held item in slot 0 at
/// the head socket, and the item's layer change on the hero's model components. Returns notes; a helm the rig or
/// the unit cannot carry is WITHHELD with a note and the hero keeps its bare head (no layer change).
pub fn dress(source: &mut dyn d2r_assets::source::AssetSource, hero: &mut crate::frontend_hero::FrontendHero, head: Option<&str>) -> Vec<String> {
    let Some(unit) = head else { return vec![] };
    let mut notes = Vec::new();
    let r = (|| -> Result<(), String> {
        let bones = skeleton_bones(source, &hero.definition.skeleton)?;
        let socket = head_socket(|b| bones.iter().any(|n| n == b)).ok_or_else(|| format!("no head socket bone ({HEAD_SOCKETS:?}) in {}", hero.definition.skeleton))?;
        let entity = source.read(&hero.entity).map_err(|e| format!("{}: {e}", hero.entity))?.bytes().to_vec();
        let defaults = crate::weaponcast::default_transforms(&entity)?;
        let helm = helm(source, unit, &defaults, hero.class_id)?;
        if helm.models.is_empty() {
            return Err("helm unit has no models".into());
        }
        if let Some(l) = helm.layers {
            for (entity, before, after) in apply_layers(&mut hero.definition, l) {
                notes.push(format!("helm {unit}: {entity} visibleLayers {before} -> {after}"));
            }
        }
        notes.push(format!("helm {unit} at {socket} ({})", helm.placement));
        hero.items.push(crate::frontend_hero::HeldItem { slot: 0, unit: helm.unit, socket, models: helm.models, local: helm.local, placement: helm.placement });
        Ok(())
    })();
    if let Err(e) = r {
        notes.push(format!("helm {unit} WITHHELD ({e})"));
    }
    notes
}

/// The Sorceress avatar's dressed body set for `worn` (the other player path's look steps: worn components,
/// appearance, hero definition, the helm's head layers), sharing `own`'s skeleton and clips
/// (`ActorSet::dressed`). Returns (look key, the set (None: the base look, all lit and no helm: `own`
/// itself), the worn helm's item code when the helm is attached, notes).
pub fn dress_avatar(
    source: &mut dyn d2r_assets::source::AssetSource,
    items: &Items,
    classes: &[crate::classes::HeroClass],
    own: &crate::map_actor::ActorSet,
    worn: &[(String, String)],
) -> Result<(String, Option<crate::map_actor::ActorSet>, Option<String>, Vec<String>), String> {
    use crate::frontend_hero::gfx::{decode_appearance, spec_from_appearance};
    let row = classes.get(usize::from(crate::weaponcast::SORCERESS_CLASS as u8)).ok_or("installed Sorceress row unavailable")?;
    let known: Vec<(String, String)> = worn
        .iter()
        .filter(|(c, l)| matches!(l.as_str(), "tors" | "head") && items.row(c).is_ok())
        .cloned()
        .collect();
    let comps = items.worn_components(&known)?;
    let mut a = decode_appearance(items, &row.name, &comps)?;
    own_units(items, &known, &mut a); // the worn items' own units
    let head = a.head.clone().filter(|_| helm_on());
    let key = dress_key(&a.variants, head.as_deref());
    if a.variants.iter().all(|v| v == "lit") && head.is_none() {
        return Ok((key, None, None, vec![]));
    }
    let mut hero = crate::frontend_hero::resolve_hero(source, classes, &spec_from_appearance(&row.name, &a))?;
    if hero.entity != own.entity {
        return Err(format!("dressed entity {} is not the avatar's {}", hero.entity, own.entity));
    }
    let notes = if head.is_some() { dress(source, &mut hero, head.as_deref()) } else { vec![] };
    let helm = if hero.items.iter().any(|i| i.slot == 0) { known.iter().find(|w| w.1 == "head").map(|w| w.0.clone()) } else { None };
    let entity = source.read(&hero.entity).map_err(|e| format!("{}: {e}", hero.entity))?.bytes().to_vec();
    let set = own.dressed(source, &entity, "equip", &hero.definition).map_err(|e| format!("dressed set {key}: {e}"))?;
    Ok((key, Some(set), helm, notes))
}

fn dress_key(variants: &[String; 6], head: Option<&str>) -> String {
    format!("{variants:?} {head:?}")
}

pub fn resident_avatar_key(items: &Items, worn: &[(String, String)]) -> Option<String> {
    use crate::frontend_hero::gfx::decode_appearance;
    let known = worn
        .iter()
        .filter(|(code, loc)| matches!(loc.as_str(), "tors" | "head") && items.row(code).is_ok())
        .cloned()
        .collect::<Vec<_>>();
    let components = items.worn_components(&known).ok()?;
    let appearance = decode_appearance(items, "Sorceress", &components).ok()?;
    let bare = appearance.variants.iter().all(|v| v == "lit") && (!helm_on() || appearance.head.is_none());
    bare.then(|| dress_key(&appearance.variants, None))
}

/// The key of a skinned held item of one look (its rig poses the look's units; rigid items share the unit key).
pub fn skin_key(unit: &str, look: &str) -> String {
    format!("{unit}#{look}")
}

/// Writes one frame's skinned rows (`skinned_rows`) into the item's bound vertex buffers (after its stage).
pub fn write_skin(models: &crate::map_actor::ModelInstances, queue: &wgpu::Queue, rows: Option<&Vec<(String, Vec<(String, Vec<u8>)>)>>) -> Result<(), String> {
    for (model, r) in rows.into_iter().flatten() {
        let refs: Vec<(&str, &[u8])> = r.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        models.write_model_vertices(queue, model, &refs).map_err(|e| format!("{model}: {e}"))?;
    }
    Ok(())
}

/// Extracts authored `(lod0_model_path, visible_layers)` pairs from an item unit JSON.
pub fn item_unit_layers(unit_bytes: &[u8]) -> Vec<(String, u32)> {
    let Ok(root) = serde_json::from_slice::<Value>(unit_bytes) else {
        return Vec::new();
    };
    root["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .filter(|c| c["type"] == "ModelDefinitionComponent")
        .filter_map(|c| {
            let filename = c["filename"].as_str().filter(|s| !s.is_empty())?;
            let mask = c["visibleLayers"].as_f64()?;
            if !(0.0..=u32::MAX as f64).contains(&mask) || mask != mask.floor() {
                return None;
            }
            let lod0 = d2r_assets::actor::diagnostic_lod_path(filename, 0).ok()?;
            Some((lod0, mask as u32))
        })
        .collect()
}

/// Returns true when an item unit JSON declares a `PlayerAttachedItemAnimationComponent`.
pub fn has_player_item_animation(unit_bytes: &[u8]) -> bool {
    let Ok(root) = serde_json::from_slice::<Value>(unit_bytes) else {
        return false;
    };
    root["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .any(|c| c["type"] == "PlayerAttachedItemAnimationComponent")
}

/// A skinned held item of a hero rig: its models and one CPU rig per skinned model.
pub type SkinnedItem = (crate::map_actor::ModelInstances, Vec<crate::weaponcast::ItemRig>);

/// Skinned held items (the short bow's string, the crossbow body: meshes skinned to the item's own skeleton): the
/// viewer's articulated item path (`weaponcast::ItemRig`, wiki Weapon casts) for player class
/// `player_class` and weapon family `family`. The item's `PlayerAttachedItemAnimationComponent.stateMachineTable`
/// row of (playerClass, attachLocation = the item's composit slot) names its state machine (SOURCE: installed unit
/// files); the models load with the first item state's pose and each frame writes the pose of the item state the
/// body state selects ([`skinned_rows`]). Ok(None): no model of the unit holds a skinned mesh (a rigid item).
/// Err: a family the item rig does not know (the dual families 1ss / ht1 / ht2 ...: UNRESOLVED), or no table row.
pub fn skinned_item(source: &mut dyn d2r_assets::source::AssetSource, unit_path: &str, models: &[String], family: &str, slot: u32, player_class: u32) -> Result<Option<SkinnedItem>, String> {
    use crate::weaponcast::{ItemRig, WeaponClass};
    let read = |source: &mut dyn d2r_assets::source::AssetSource, p: &str| -> Result<d2r_assets::model::Model, String> {
        let asset = source.read(p).map_err(|e| format!("{p}: {e}"))?;
        d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(asset.bytes()).map_err(|e| format!("{p}: {e}"))?).map_err(|e| format!("{p}: {e}"))
    };
    let mut skinned = false;
    for p in models {
        skinned |= read(source, p)?.meshes.iter().any(|m| m.skinned);
    }
    if !skinned {
        return Ok(None);
    }
    let class = WeaponClass::from_token(family).ok_or_else(|| format!("{unit_path}: skinned item in family {family}, which the item rig does not know (UNRESOLVED)"))?;
    let unit = source.read(unit_path).map_err(|e| format!("{unit_path}: {e}"))?.bytes().to_vec();
    let def = d2r_assets::actor::read_actor_definition(&unit, "").map_err(|e| e.to_string())?;
    let visible = def.models.iter().map(|c| c.visible_layers).fold(0, |a, b| a | b);
    let (mut rigs, mut posed, mut layers) = (vec![], crate::map_actor::Posed::new(), vec![]);
    for p in models {
        if let Some(rig) = ItemRig::load_for_player(source, unit_path, &unit, p, class, slot, player_class)? {
            let index: Vec<(String, usize)> = read(source, p)?.meshes.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
            posed.extend(rig.posed(&index)?);
            layers.push((p.clone(), visible));
            rigs.push(rig);
        }
    }
    let refs: Vec<&str> = models.iter().map(String::as_str).collect();
    let lref: Vec<(&str, u32)> = layers.iter().map(|(p, m)| (p.as_str(), *m)).collect();
    let m = crate::map_actor::ModelInstances::load_layers_with_worn_masks(source, &refs, &[], &posed, &lref, true).map_err(|e| format!("{unit_path}: {e:?}"))?;
    Ok(Some((m, rigs)))
}

/// One frame of a skinned held item: per rig (model path, raw20 rows of its skinned meshes) for the body state
/// `body_state` drawing `clip` at `t` (the item state of the body state, else the item clip of the body clip; the
/// viewer's `active_item_clip`). The item clock is the body clip's clock (HYPOTHESIS, as in the viewer); no item
/// crossfade on this path (AUTHORED: the pose cuts at a state change). None for a rig without an item clip of `clip`.
pub fn skinned_rows(rigs: &[crate::weaponcast::ItemRig], states: &Value, family: &str, body_state: Option<i64>, clip: &str, t: f32) -> Result<Vec<(String, Vec<(String, Vec<u8>)>)>, String> {
    let class = crate::weaponcast::WeaponClass::from_token(family).ok_or_else(|| format!("family {family} unknown to the item rig"))?;
    let mut out = vec![];
    for rig in rigs {
        let Some((item_clip, time, _, _)) = rig.active_item_clip(states, class, body_state, clip, t) else { continue };
        let rows = rig.pose(&item_clip, time, None).and_then(|p| rig.rows_of(&p))?;
        out.push((rig.model.clone(), rows));
    }
    Ok(out)
}

/// Item colours: the (class, color) selector and the colour transform block (CPU rule; the draw: [`tint`]).
#[path = "equip_colour.rs"]
pub mod colour;

/// Item colours on the GPU: `ps_models_p` keys 112 (items) / 104 (body armor parts) with the colour CB2 rows.
#[path = "equip_tint.rs"]
pub mod tint;

/// worn ethereal weapons and shields drawn see-through (classic draw modes 1 / 2, HD fade rows).
#[path = "equip_ethereal.rs"]
pub mod ethereal;

#[cfg(test)]
#[path = "equip_tests.rs"]
mod tests;
