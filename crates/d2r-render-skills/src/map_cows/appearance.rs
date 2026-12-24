//! appearance: the server's model part choice of an external unit drawn from one shared
//! actor set per kind, with a per-unit visibility mask.
//!
//! Input: the unit's [`PartSelection`] (d2r-assets `monster_catalog::parts`: the `0xAC` component choices through
//! the class's monstats2 lists, D2MOO `D2Common_11069`), kept per unit by the client registry (`d2r-client`
//! `ModelParts::shared`) and handed over with the external unit (`ExternalUnit::parts`, HOOK).
//!
//! Resources (one copy per model):
//! - [`Cows::load_kinds_selectable`] loads each kind ONCE as a **selectable set**: every body part variant
//!   the entity declares (`actor::read_actor_definition_where`), plus the hand parts at the kind's body variant
//!   (notes below). Skeleton, meshes, textures and clips are the set's shared immutable `Arc`s; textures are
//!   uploaded once per kind (`KindActors::views`), as before.
//! - Each drawn mesh carries its (part, variant) tag from the loader (`ActorSet::preview_sources`, filled for
//!   every load; the Bestiary resident parts use the same tags). A unit's **mask** ([`Mask`]) lists the draws
//!   (mesh, first index) and the fur meshes its body does not show. The stage records the unit's bound draws minus
//!   the mask (`ActorGpu::record_except` / `record_split_except`, HOOKs) and flags its fur draws
//!   (`HairGpu::hide_meshes`). Per-unit GPU state stays what it was: one bank, one binding.
//! - Masks are interned per (kind, body): units with the same body share one `Arc<Mask>`. There is no tier, no
//!   per-body set and no capacity limit, so no unit ever draws a substitute body.
//! - Attachments: the kind's `Weapon` items (every declared `rhand` / `shield` variant, loaded once per kind)
//!   are picked per unit by code (`attachment_for`), as before; this file only supplies the codes.
//! - A kind whose tags are incomplete (the loader could not keep them parallel) cannot be masked. Its set is then the
//!   plain body (`ActorSet::load` at the body variant), every unit draws that body, and the kind is listed in
//!   [`Bodies::notes`] (renderer limitation, not a choice).
//!
//! Semantics per part, as far as the sources go:
//! - **Chosen and declared**: drawn. INSTALLED: the HD reader selects part models by exact variant string; codes and
//!   variants are lower case.
//! - **Hidden** ([`Appearance::hidden`]): an undeclared `nil` (classic: no graphic; zealot1's head is the one
//!   entity declaring `nil`, which then draws), or an Act II table entry without a code (`PartChoice::Blank`).
//! - **Kept at the body variant** ([`Appearance::kept`]): the class lists no code ([`Kept::Unlisted`]: HD-only
//!   geometry such as the `des` sets and `skeleton1` special3), the choice is UNRESOLVED (`OutOfRange`, `ActUnknown`:
//!   [`Kept::Unknown`]), or there is no qualified binding for an undeclared code
//!   ([`Kept::Undeclared`]). Such a part draws what the renderer drew for it before this lane
//!   (the kind's body variant, `body_variant`): HOST POLICY, no new variant is chosen.
//! - **Elemental overlay model** ([`Appearance::sole`]): among the 42 installed classic overlay codes,
//!   poison, fire and lightning skeletal mages (21 rows) have an installed model for `special4/lit`.
//!   `skmage_pois1` declares `sk_archer1/special2_med`; `skmage_fire1` and `skmage_ltng1` declare
//!   `sk_archer1/special2_lit`. The LOD 0–4 meshes use render layer 1, matching the entity mask. The shared
//!   actor loader must yield a draw for that part. The element code selects the sole `lit` variant independently of the body.
//!   The mapping is a host interpretation of the installed declarations; retail HD parity remains unverified.
//!   - Off: `D2R_MONSTER_SOLE_VARIANT=0` keeps the earlier body-variant draw.
//! - **Hand parts** (`rhand`, `lhand`, `shield`; [`Kept::Hand`]): drawn through attachments. Their body
//!   `UnitPartComponent`s mirror the item attachments (parts4 probe: rhand 106, shield 34, lhand 26 entities declare
//!   both) and their models can be absent (necroskeleton `rhand_fla_lod0.model`), so the body keeps the body variant
//!   rule there and the selectable set loads only that variant of them.
//! - **No selection** (`ModelParts::NotSent` / `Unknown`, `ExternalUnit::parts` None) and every companion unit
//!   drawn from a selectable set: the kind's default body mask (what `ActorSet::load` at the body variant drew)
//!   and the supplier's own `rh` / `sh`. What the original draws when the component flag is clear is UNRESOLVED
//!   (monsters.rs "Model parts").
//! - **Registry units** (the local simulation, `map_units`; HOOK C8 [`Bodies::registry`]): the unit's own
//!   16 component choices, rolled at spawn on the unit seed (`roll_components`, D2MOO `MONSTER_SetComponents`)
//!   and kept per unit (revive, bind and the skeletal mage copy or set them), go through the same lookup as a server
//!   unit's (`PartSelection::resolve`, `D2Common_11069`: the kind's monstats2 lists and `BaseId`). The lookup is by
//!   value every frame, so a unit whose choices change draws its new body in that frame, and a reused registry id
//!   never keeps the old unit's mask. The registry's own `rh` / `sh` (the list entry, `component_code`) are kept: the
//!   attachment draw does not change. The act of the level is the host's input; without it the Act II tables of
//!   `skeleton1` / `sk_archer1` bases give `ActUnknown` and those parts keep the body variant (UNRESOLVED input, never
//!   guessed).
//!
//! ORIGINAL EFFECTS STILL AWAITING RENDERER SUPPORT (listed, not drawn or not exact):
//! - classic elemental overlays with absent model files: skeletal mage `special4/cld` (6 rows) and
//!   Panther Woman / Slinger `special5/bld` (15 rows). The original HD appearance is UNRESOLVED.
//!   - The skeletal mages' per-element wrist effects (`vfx_skmage_*_wrist.particles` on the `entity_VFX_*` sockets)
//!     belong to the world unit-effect path. The current raised-mage wrist hook is for `necromage`.
//!   - The skeletal mages' `S5v` element code has no HD `special5` part at all, so nothing is drawn for it
//!     (UNRESOLVED);
//! - `lhand` attachments (36 entities, the `sk_archer` / `corruptarcher` bows): the stage has no left-hand slot;
//! - chosen torso / head / special attachments ([`Appearance::not_switched`]): the stage draws the kind's torso
//!   attachment rule and has no slot for the others; attachment state machines (bow string) are not
//!   played (existing UNRESOLVED);
//! - the flail (`rhand fla`, WITHHELD_ATTACHMENTS: its own secondary skeleton is not animated);
//! - DLSS velocity of a masked unit (`InstanceVelocity` draws every bound mesh: hidden meshes still write motion
//!   vectors) and the title pick's posed triangles (hidden meshes still pick): both need the mask passed in;
//! - skinning: a unit's hidden meshes are still skinned (CPU raw20 or key-4 palettes) and uploaded each pose; a
//!   per-unit skip there would save the work (cost only, nothing drawn);
//! - the native variant colourisation (`TransLvl`, existing UNRESOLVED in `load_tier`).
//!
//! Off switch: `D2R_MONSTER_APPEARANCE=0` draws every unit of a selectable set with the default body mask and
//! the supplier's `rh` / `sh`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[cfg(test)]
use d2r_assets::monster_catalog::parts::PartChoice;
use d2r_assets::monster_catalog::parts::PartSelection;
use serde_json::{json, Value};

use super::{entity_path, Cows, KindActors};
use crate::map_actor::ActorSet;
use crate::map_units::{UnitId, UnitKind};
use crate::mesh_layers::{KindLayers, LayerKey, Timelines};

/// Off switch (module notes). ON by default.
pub const APPEARANCE_ENV: &str = "D2R_MONSTER_APPEARANCE";
/// Whether external units draw their selected appearance (`D2R_MONSTER_APPEARANCE=0` off).
pub fn appearance_on() -> bool {
    std::env::var(APPEARANCE_ENV).map_or(true, |v| v != "0")
}

/// Off switch of the elemental overlay model binding (module notes). ON by default.
pub const SOLE_VARIANT_ENV: &str = "D2R_MONSTER_SOLE_VARIANT";
/// Whether a qualified elemental code selects the entity's sole HD overlay variant.
pub fn sole_variant_on() -> bool {
    std::env::var(SOLE_VARIANT_ENV).map_or(true, |v| v != "0")
}

pub use crate::map_actor::SELECTABLE_LABEL;
/// Parts drawn through attachments only (module notes).
pub const HAND_PARTS: [&str; 3] = ["rhand", "lhand", "shield"];

/// The (part, variant) pairs one HD entity declares, split by component type: `UnitPartComponent` (body models, as
/// the `actor.rs` reader sees them on an `Entity`) and `UnitAttachmentComponent` (items on a socket).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    pub body: BTreeSet<(String, String)>,
    pub attach: BTreeSet<(String, String)>,
}

/// [`Declared`] of an entity JSON (a UTF-8 BOM is skipped). Empty part or variant strings are left out.
pub fn declared(entity: &[u8]) -> Result<Declared, String> {
    let bytes = entity.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(entity);
    let root: Value = serde_json::from_slice(bytes).map_err(|e| format!("entity JSON: {e}"))?;
    let mut out = Declared::default();
    let mut stack = vec![&root];
    while let Some(v) = stack.pop() {
        match v {
            Value::Object(o) => {
                if o.get("type").and_then(Value::as_str) == Some("Entity") {
                    for c in o.get("components").and_then(Value::as_array).into_iter().flatten() {
                        let text = |k: &str| c.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
                        let (Some(part), Some(variant)) = (text("part"), text("variant")) else { continue };
                        let pair = (part.to_owned(), variant.to_owned());
                        match c.get("type").and_then(Value::as_str) {
                            Some("UnitPartComponent") => out.body.insert(pair),
                            Some("UnitAttachmentComponent") => out.attach.insert(pair),
                            _ => false,
                        };
                    }
                }
                stack.extend(o.values());
            }
            Value::Array(a) => stack.extend(a),
            _ => {}
        }
    }
    Ok(out)
}

/// The body the plain set draws: every declared body part whose variant is the kind's body variant (the selection
/// `actor::read_actor_definition(entity, default_variant)` makes).
pub fn default_body(d: &Declared, default_variant: &str) -> BTreeMap<String, String> {
    d.body.iter().filter(|(_, v)| v == default_variant).map(|(p, v)| (p.clone(), v.clone())).collect()
}

/// Whether the selectable set loads a body (part, variant): every variant of a non-hand part; a hand part only at
/// the body variant (module notes). Unkeyed models are always loaded by the reader.
pub fn selectable(part: &str, variant: &str, default_variant: &str) -> bool {
    !HAND_PARTS.contains(&part) || variant == default_variant
}

/// Why a part keeps its body-variant draw (module notes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// The class lists no code for the component: HD-only geometry.
    Unlisted,
    /// The original lookup's result is UNRESOLVED (`OutOfRange`, `ActUnknown`).
    Unknown,
    /// The chosen code is neither declared for the part nor `nil` and has no qualified HD binding.
    Undeclared(String),
    /// A hand part: drawn through attachments.
    Hand,
}

/// One unit's drawn appearance (module notes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Appearance {
    /// part -> variant of every shown body part.
    pub body: BTreeMap<String, String>,
    /// Declared body parts that draw nothing, with the chosen code (`None`: no code).
    pub hidden: Vec<(String, Option<String>)>,
    /// Declared body parts that keep the body-variant draw, and why.
    pub kept: Vec<(String, Kept)>,
    /// (part, chosen code, drawn variant) of a qualified elemental overlay.
    pub sole: Vec<(String, String, String)>,
    /// Right-hand, left-hand and shield attachment codes; `None` draws none.
    pub rh: Option<String>,
    pub lh: Option<String>,
    pub sh: Option<String>,
    /// Chosen attachment variants the stage does not switch per unit (torso, head, special).
    pub not_switched: Vec<(String, String)>,
}

impl Appearance {
    /// Resolve exact choices from declarations alone, with the kind's body variant as the default.
    pub fn of(selection: &PartSelection, d: &Declared, default_variant: &str) -> Self {
        Self::with_elemental_overlay(selection, d, default_variant, None)
    }

    fn with_elemental_overlay(
        selection: &PartSelection,
        d: &Declared,
        default_variant: &str,
        overlay: Option<(&'static str, &'static str)>,
    ) -> Self {
        let mut out = Self { body: default_body(d, default_variant), ..Self::default() };
        let switchable: BTreeSet<(String, String)> = d.body.iter().filter(|(p, _)| !HAND_PARTS.contains(&p.as_str())).cloned().collect();
        let body = selection.drawable(&switchable);
        out.body.extend(body.variants);
        for (part, code) in body.hidden {
            out.body.remove(part);
            out.hidden.push((part.to_owned(), code));
        }
        out.kept.extend(body.unlisted.into_iter().map(|p| (p.to_owned(), Kept::Unlisted)));
        out.kept.extend(body.unknown.into_iter().map(|p| (p.to_owned(), Kept::Unknown)));
        for (p, code) in body.undeclared {
            let matching_code = overlay.is_some_and(|(part, expected)| part == p && code == expected);
            let variants = switchable.iter().filter(|(part, _)| part == p).map(|(_, v)| v.as_str());
            if matching_code && variants.eq(["lit"]) {
                out.body.insert(p.to_owned(), "lit".into());
                out.sole.push((p.to_owned(), code, "lit".into()));
            } else {
                out.kept.push((p.to_owned(), Kept::Undeclared(code)));
            }
        }
        out.kept.extend(HAND_PARTS.iter().filter(|h| d.body.iter().any(|(p, _)| p.as_str() == **h)).map(|h| (h.to_string(), Kept::Hand)));
        for (part, code) in selection.drawable(&d.attach).variants {
            if part == "rhand" {
                out.rh = Some(code);
            } else if part == "lhand" {
                out.lh = Some(code);
            } else if part == "shield" {
                out.sh = Some(code);
            } else {
                out.not_switched.push((part, code));
            }
        }
        out
    }
}

/// The (part, variant) tags of a selectable set's drawn meshes and fur meshes, and each drawn mesh's draw first
/// indices (the keys `ActorGpu::record_except` skips by).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub meshes: Vec<(String, String)>,
    pub firsts: Vec<Vec<u32>>,
    pub hair: Vec<(String, String)>,
    elemental_overlay: Option<(&'static str, &'static str)>,
    /// Each drawn mesh's (render layer, authored model mask) (`ActorSet::mesh_layers`).
    pub layers: Vec<(u32, u32)>,
}

impl Tags {
    /// The tags of a loaded set; `None` when the set is not a selectable set or its tags are incomplete.
    pub fn of_set(set: &ActorSet) -> Option<Self> {
        let s = &set.preview_sources;
        if set.variant != SELECTABLE_LABEL || !s.complete(set.mesh_count(), set.casters.len(), set.hair.len()) || s.meshes.is_empty() {
            return None;
        }
        let mut firsts = vec![Vec::new(); s.meshes.len()];
        for (mesh, first) in set.preview_hidden_meshes(&vec![true; s.meshes.len()]) {
            firsts.get_mut(mesh)?.push(first);
        }
        let mut tags = Self { meshes: s.meshes.clone(), firsts, hair: s.hair.clone(), layers: set.mesh_layers(), ..Self::default() };
        tags.qualify_elemental_overlay(&set.entity);
        Some(tags)
    }

    fn qualify_elemental_overlay(&mut self, entity: &str) {
        // The tags and index groups come from the ordinary actor loader after the source layer check.
        self.elemental_overlay = elemental_overlay(entity).filter(|&(part, _)| {
            self.meshes.iter().zip(&self.firsts).any(|((p, v), draws)| p == part && v == "lit" && !draws.is_empty())
        });
    }
}

fn elemental_overlay(entity: &str) -> Option<(&'static str, &'static str)> {
    let code = match entity.strip_prefix("data/hd/character/enemy/")?.strip_suffix(".json")? {
        "skmage_pois1" => "pos",
        "skmage_fire1" => "fir",
        "skmage_ltng1" => "lht",
        _ => return None,
    };
    Some(("special4", code))
}

/// What one body hides in a selectable set (shared by every unit with that body).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mask {
    /// (mesh, first index) of every hidden drawn group.
    pub draws: Vec<(usize, u32)>,
    /// Per fur mesh: hidden.
    pub hair: Vec<bool>,
    /// Per drawn mesh: shown by the body (before the mesh layers).
    pub shown: Vec<bool>,
}

impl Mask {
    /// A mesh shows when it has no part key or its (part, variant) is the body's, and its render layer is in its
    /// model's authored mask (a mesh loaded for a timeline layer waits for its event).
    pub fn of(tags: &Tags, body: &BTreeMap<String, String>) -> Self {
        let hidden = |(part, variant): &(String, String)| !part.is_empty() && body.get(part) != Some(variant);
        let shown: Vec<bool> = tags.meshes.iter().map(|tag| !hidden(tag)).collect();
        Self { draws: layered_draws(tags, &shown, &LayerKey::default()), hair: tags.hair.iter().map(hidden).collect(), shown }
    }
}

/// The hidden draws of a body (`shown`) under a unit's mesh layer state.
fn layered_draws(tags: &Tags, shown: &[bool], key: &LayerKey) -> Vec<(usize, u32)> {
    tags.firsts
        .iter()
        .enumerate()
        .filter(|(i, _)| !shown.get(*i).copied().unwrap_or(true) || tags.layers.get(*i).is_some_and(|&(layer, base)| layer & key.effective(base) == 0))
        .flat_map(|(i, firsts)| firsts.iter().map(move |&f| (i, f)))
        .collect()
}

/// Switch of the per-unit mesh layer events (`D2R_MESH_LAYERS=0`: off; the authored masks only, as before).
pub fn mesh_layers_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_MESH_LAYERS").map_or(true, |v| v != "0"))
}

/// The timelines files a set of this entity may read its clips beside (state machine, entity and skeleton folders).
fn timelines_candidates(entity_path: &str, definition: &d2r_assets::actor::ActorDefinition) -> Vec<String> {
    let mut dirs: Vec<String> = vec![];
    if let Some((dir, _)) = definition.state_machine.rsplit_once('/') {
        dirs.push(dir.to_owned());
    }
    if let Some(stem) = entity_path.strip_suffix(".json") {
        dirs.push(stem.to_owned());
    }
    if let Some(dir) = d2r_assets::actor::skeleton_parent_dir(&definition.skeleton) {
        dirs.push(dir.to_owned());
    }
    let mut out: Vec<String> = vec![];
    for dir in dirs {
        let path = format!("{dir}/animation/combined.timelines");
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// Admits the layers the timeline events can show to every model of `definition` (loaded, hidden until shown).
fn admit_timeline_layers(read: &dyn Fn(&str) -> Result<Vec<u8>, String>, entity_path: &str, definition: &mut d2r_assets::actor::ActorDefinition) {
    let shown = timelines_candidates(entity_path, definition)
        .iter()
        .filter_map(|path| read(path).ok())
        .filter_map(|bytes| Timelines::parse(&bytes).ok())
        .fold(0, |acc, t| acc | t.shown_layers());
    for model in &mut definition.models {
        model.admitted_layers = shown & !model.visible_layers;
    }
}

/// Harness trace of the units' layer state (`D2R_MESH_LAYERS_TRACE=1`): unit -> (layer state, OR of the drawn
/// meshes' render layers).
static TRACE: std::sync::Mutex<BTreeMap<UnitId, (LayerKey, u32)>> = std::sync::Mutex::new(BTreeMap::new());

pub fn trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_MESH_LAYERS_TRACE").is_some_and(|v| v == "1"))
}

/// The last traced (layer state, drawn render layers) of a unit ([`trace_on`]).
pub fn layers_trace(id: UnitId) -> Option<(LayerKey, u32)> {
    TRACE.lock().ok()?.get(&id).copied()
}

pub(super) fn trace(id: UnitId, key: LayerKey, drawn: u32) {
    if let Ok(mut t) = TRACE.lock() {
        t.insert(id, (key, drawn));
    }
}

/// The layer tables of a loaded kind set: None when its timelines show or hide nothing, or the switch is off.
pub(super) fn kind_layers(read: &dyn Fn(&str) -> Result<Vec<u8>, String>, set: &ActorSet) -> Option<Arc<KindLayers>> {
    if !mesh_layers_on() || set.mesh_count() == 0 {
        return None;
    }
    let path = set.timelines_path().or_else(|| set.state_machine.rsplit_once('/').map(|(dir, _)| format!("{dir}/animation/combined.timelines")))?;
    let timelines = Timelines::parse(&read(&path).ok()?).ok()?;
    (!timelines.is_empty()).then(|| Arc::new(KindLayers { timelines, meshes: set.mesh_layers() }))
}

/// Loads a kind's selectable set (module notes); the plain body set when its tags come out incomplete.
pub(super) fn load_selectable_set(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    entity_path: &str,
    entity: &[u8],
    default_variant: &str,
    clips: &[&str],
) -> Result<ActorSet, String> {
    load_selectable_with(read, entity_path, entity, default_variant, |src, variant, definition| {
        ActorSet::load_selected(src, entity_path, entity, variant, definition, clips, 0)
    })
}

/// Selectable and plain bodies use the same source animation loader.
pub(super) fn load_selectable_with(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    entity_path: &str,
    entity: &[u8],
    default_variant: &str,
    load: impl Fn(&mut super::ReadSource<'_>, &str, &d2r_assets::actor::ActorDefinition) -> crate::Result<ActorSet>,
) -> Result<ActorSet, String> {
    let mut src = super::ReadSource(read);
    let mut definition = d2r_assets::actor::read_actor_definition_where(entity, &|part, variant| selectable(part, variant, default_variant))
        .map_err(|e| format!("{entity_path}: {e:?}"))?;
    // A kind that registers no masks (no declared parts) would draw the admitted meshes: no admission then.
    if mesh_layers_on() && declared(entity).is_ok() {
        admit_timeline_layers(read, entity_path, &mut definition);
    }
    let set = load(&mut src, SELECTABLE_LABEL, &definition)
        .map_err(|e| format!("{entity_path} selectable: {e:?}"))?;
    if Tags::of_set(&set).is_some() || (set.mesh_count() == 0 && !set.parts().is_empty()) {
        return Ok(set);
    }
    let definition = d2r_assets::actor::read_actor_definition(entity, default_variant)
        .map_err(|e| format!("{entity_path}: {e:?}"))?;
    load(&mut src, default_variant, &definition).map_err(|e| format!("{entity_path}: {e:?}"))
}

struct KindLooks {
    declared: Declared,
    default_variant: String,
    tags: Tags,
    default_mask: Arc<Mask>,
    masks: HashMap<BTreeMap<String, String>, Arc<Mask>>,
    /// Registry units: (16 rolled choices, act) -> interned mask ([`Bodies::registry`]).
    rolled: HashMap<([u8; 16], Option<u8>), Arc<Mask>>,
    /// (body mask address, layer state) -> (the body mask kept, the layered mask) ([`Bodies::layered`]).
    layered: HashMap<(usize, LayerKey), (Arc<Mask>, Arc<Mask>)>,
}

impl KindLooks {
    fn appearance(&self, selection: &PartSelection) -> Appearance {
        let overlay = self.tags.elemental_overlay.filter(|_| sole_variant_on());
        Appearance::with_elemental_overlay(selection, &self.declared, &self.default_variant, overlay)
    }
}

/// What a unit's lookup resolved to (cached per shared selection).
#[derive(Clone, Debug)]
struct Resolved {
    mask: Arc<Mask>,
    rh: Option<String>,
    lh: Option<String>,
    sh: Option<String>,
}

/// Cache bound: cleared when it holds more selections than this.
const CACHE_MAX: usize = 4096;

/// The appearance masks of one `Cows` (HOOK field `appearance`).
#[derive(Default)]
pub struct Bodies {
    kinds: BTreeMap<String, KindLooks>,
    /// Keyed by the shared selection's address; the entry keeps the `Arc` (the address is not reused) and the kind.
    cache: HashMap<usize, (String, Arc<PartSelection>, Resolved)>,
    /// The masks of this frame's external units with a selection.
    frame: HashMap<UnitId, Arc<Mask>>,
    /// This frame's units whose mesh layers changed: the body mask under their layer state.
    layers: HashMap<UnitId, Arc<Mask>>,
    /// The off switch, read at registration.
    off: bool,
    /// Lookups of a selection whose kind has no masks (plain set or not loaded): drawn with the plain body.
    pub unmasked: u64,
    /// Kinds without masks, with the reason.
    pub notes: Vec<String>,
}

impl Bodies {
    /// Registers a selectable kind (no file access): its declarations, body variant and set tags.
    pub fn register(&mut self, monstats: &str, declared: Declared, default_variant: &str, tags: Tags) {
        let default_mask = Arc::new(Mask::of(&tags, &default_body(&declared, default_variant)));
        self.kinds.insert(monstats.to_owned(), KindLooks { declared, default_variant: default_variant.to_owned(), tags, default_mask, masks: HashMap::new(), rolled: HashMap::new(), layered: HashMap::new() });
        self.cache.clear();
        self.off = !appearance_on();
    }

    /// Forgets a kind the renderer gives back.
    pub fn forget(&mut self, monstats: &str) {
        self.kinds.remove(monstats);
        self.cache.retain(|_, (kind, ..)| kind != monstats);
    }

    /// Whether a kind draws from a selectable set (every unit then needs a mask).
    pub fn selectable(&self, monstats: &str) -> bool {
        self.kinds.contains_key(monstats)
    }

    /// Starts a frame: forgets the last frame's unit masks (HOOK, before the units are collected).
    pub fn begin_frame(&mut self) {
        self.frame.clear();
        self.layers.clear();
        if trace_on()
            && let Ok(mut t) = TRACE.lock()
        {
            t.clear();
        }
    }

    /// A unit's body mask under its mesh layer state for this frame (after its body mask is known: HOOK in
    /// `Cows::stage` after the kinds' stage). The identity state keeps the body mask.
    pub fn layered(&mut self, monstats: &str, id: UnitId, key: LayerKey) {
        if key.is_identity() {
            return;
        }
        let Some(k) = self.kinds.get_mut(monstats) else { return };
        let body = self.frame.get(&id).unwrap_or(&k.default_mask).clone();
        let at = (Arc::as_ptr(&body) as usize, key);
        let mask = match k.layered.get(&at) {
            Some((kept, mask)) if Arc::ptr_eq(kept, &body) => mask.clone(),
            _ => {
                let mask = Arc::new(Mask { draws: layered_draws(&k.tags, &body.shown, &key), hair: body.hair.clone(), shown: body.shown.clone() });
                if k.layered.len() >= CACHE_MAX {
                    k.layered.clear();
                }
                k.layered.insert(at, (body, mask.clone()));
                mask
            }
        };
        self.layers.insert(id, mask);
    }

    /// The (RH code, LH code, SH code) an external unit draws with, keeping its mask for this frame (module notes).
    /// `parts` None, the switch off, or a kind without masks: the supplier's `rh` / None / `sh` and the default mask.
    pub fn unit(&mut self, monstats: &str, id: UnitId, parts: Option<&Arc<PartSelection>>, rh: Option<String>, sh: Option<String>) -> (Option<String>, Option<String>, Option<String>) {
        let Some(selection) = parts.filter(|_| !self.off) else { return (rh, None, sh) };
        let key = Arc::as_ptr(selection) as usize;
        let resolved = match self.cache.get(&key) {
            Some((kind, kept, r)) if kind == monstats && Arc::ptr_eq(kept, selection) => r.clone(),
            _ => {
                let Some(r) = self.resolve(monstats, selection) else {
                    self.unmasked += 1;
                    return (rh, None, sh);
                };
                if self.cache.len() >= CACHE_MAX {
                    self.cache.clear();
                }
                self.cache.insert(key, (monstats.to_owned(), selection.clone(), r.clone()));
                r
            }
        };
        self.frame.insert(id, resolved.mask);
        (resolved.rh, resolved.lh, resolved.sh)
    }

    /// A registry unit's body mask for this frame from its own rolled `components` (module notes "Registry units";
    /// HOOK C8 in `Cows::stage`). `act`: the 0-based act of the level when the host knows it. Returns whether the
    /// unit got a mask of its own; the switch off or a kind without masks keeps the default body. The caller keeps the
    /// registry's own RH / SH codes.
    pub fn registry(&mut self, kind: &UnitKind, id: UnitId, components: &[u8; 16], act: Option<u8>) -> bool {
        if self.off {
            return false;
        }
        let Some(k) = self.kinds.get_mut(&kind.monstats) else { return false };
        let key = (*components, act);
        let mask = match k.rolled.get(&key) {
            Some(mask) => mask.clone(),
            None => {
                let codes: [Vec<String>; 16] = std::array::from_fn(|i| kind.components.get(i).cloned().unwrap_or_default());
                let selection = PartSelection::resolve(&codes, components, &kind.base_id, act);
                let body = k.appearance(&selection).body;
                let tags = &k.tags;
                let mask = k.masks.entry(body).or_insert_with_key(|body| Arc::new(Mask::of(tags, body))).clone();
                if k.rolled.len() >= CACHE_MAX {
                    k.rolled.clear();
                }
                k.rolled.insert(key, mask.clone());
                mask
            }
        };
        self.frame.insert(id, mask);
        true
    }

    /// Appearance and mask interning of one selection.
    fn resolve(&mut self, monstats: &str, selection: &PartSelection) -> Option<Resolved> {
        let k = self.kinds.get_mut(monstats)?;
        let a = k.appearance(selection);
        let tags = &k.tags;
        let mask = k.masks.entry(a.body).or_insert_with_key(|body| Arc::new(Mask::of(tags, body))).clone();
        Some(Resolved { mask, rh: a.rh, lh: a.lh, sh: a.sh })
    }

    fn mask(&self, monstats: &str, id: UnitId) -> Option<&Mask> {
        let default_mask = self.default_mask(monstats)?;
        Some(self.mask_for(default_mask, id))
    }

    /// Default body mask for a selectable kind, hoisted once per kind in hot draw loops.
    pub(super) fn default_mask(&self, monstats: &str) -> Option<&Mask> {
        self.kinds.get(monstats).map(|k| k.default_mask.as_ref())
    }

    /// Resolves a unit's effective mask using a pre-fetched kind default mask.
    pub(super) fn mask_for<'a>(&'a self, default_mask: &'a Mask, id: UnitId) -> &'a Mask {
        self.layers.get(&id).or_else(|| self.frame.get(&id)).map_or(default_mask, Arc::as_ref)
    }

    /// The draws a unit of `monstats` does not record this frame (HOOK, `KindActors::record`); empty for a kind
    /// drawn from a plain set.
    pub fn skip(&self, monstats: &str, id: UnitId) -> &[(usize, u32)] {
        self.mask(monstats, id).map_or(&[][..], |m| m.draws.as_slice())
    }

    /// OR of the render layers of the meshes a unit draws this frame (None for a kind without masks).
    pub fn drawn_layers(&self, monstats: &str, id: UnitId) -> Option<u32> {
        let k = self.kinds.get(monstats)?;
        let m = self.mask(monstats, id)?;
        Some(k.tags.layers.iter().enumerate()
            .filter(|(i, _)| !k.tags.firsts[*i].is_empty() && !m.draws.iter().any(|&(mesh, _)| mesh == *i))
            .fold(0, |acc, (_, &(layer, _))| acc | layer))
    }

    /// The unit's hidden fur meshes (parallel to `ActorSet::hair`); empty for a plain set.
    pub fn hair(&self, monstats: &str, id: UnitId) -> &[bool] {
        self.mask(monstats, id).map_or(&[][..], |m| m.hair.as_slice())
    }

    /// Receipt (selectable kinds with their distinct bodies, counts, notes).
    pub fn report(&self) -> Value {
        let kinds: Vec<Value> = self
            .kinds
            .iter()
            .map(|(name, k)| json!({"monstats": name, "meshes": k.tags.meshes.len(), "bodies": k.masks.len(), "defaultHidden": k.default_mask.draws.len()}))
            .collect();
        json!({"on": !self.off, "kinds": kinds, "unmasked": self.unmasked, "notes": self.notes})
    }
}

impl Cows {
    /// `load_kinds` for units with server part choices (the world host's install): each kind's selectable set and
    /// masks (module notes). Same return as `load_kinds`.
    pub fn load_kinds_selectable(read: &dyn Fn(&str) -> Result<Vec<u8>, String>, kinds: Vec<UnitKind>, ring_windows: u32) -> (Self, Vec<UnitKind>) {
        let (mut s, mut out) = Self::load_kinds(read, vec![], ring_windows);
        for k in kinds {
            let name = k.monstats.clone();
            #[cfg(feature = "map-viewer")]
            if super::companions::vines::is_vine(&name) {
                match super::companions::vines::load(read, k) {
                    Ok(k) => out.push(k),
                    Err(e) => s.withheld.push((name, e)),
                }
                continue;
            }
            let entity = read(&entity_path(&k.hd_dir)).and_then(|e| declared(&e));
            // Selectable = true.
            match KindActors::load_tier_body(read, k, 0, true) {
                Ok((a, k)) => {
                    match (entity, Tags::of_set(&a.set)) {
                        (Ok(declared), Some(tags)) => s.appearance.register(&name, declared, &a.body_variant, tags),
                        (Err(why), _) => s.appearance.notes.push(format!("{name}: {why}; plain body")),
                        (_, None) => s.appearance.notes.push(format!("{name}: mesh part tags incomplete; plain body")),
                    }
                    s.push_kind(a);
                    out.push(k);
                }
                Err(e) => s.withheld.push((name, e)),
            }
        }
        let per_unit = s.kinds.iter().map(|k| k.banks_per_unit).max().unwrap_or(1);
        s.ring_windows = per_unit * ring_windows.max(1);
        (s, out)
    }

    /// [`Bodies::report`] of this renderer.
    pub fn appearance_report(&self) -> Value {
        self.appearance.report()
    }
}

/// Flags each staged unit's fur draws by its mask (HOOK: `Cows::stage` after the kinds' stage).
#[cfg(feature = "map-shadow")]
pub(super) fn hide_fur(looks: &Bodies, kinds: &mut [KindActors]) {
    for k in kinds.iter_mut() {
        if k.body_tier != 0 || k.set.hair.is_empty() || k.cows.is_empty() {
            continue;
        }
        let Some(default_mask) = looks.default_mask(&k.monstats) else { continue };
        for (id, c) in k.cows.iter_mut() {
            if let Some(h) = c.hair.as_mut() {
                h.hide_meshes(&k.set.hair, looks.mask_for(default_mask, *id).hair.as_slice());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiny authored entity (no game data): a skeleton-like unit with switchable body parts, a hand part declared as
    /// body and attachment, a left-hand bow, an HD-only special3 and a special4 overlay part.
    fn entity() -> Vec<u8> {
        let part = |name: &str, part: &str, variant: &str| {
            json!({"type": "Entity", "name": name, "components": [
                {"type": "UnitPartComponent", "part": part, "variant": variant},
                {"type": "ModelDefinitionComponent", "name": name, "filename": format!("data/hd/x/{name}_lod0.model"), "visibleLayers": 1}
            ]})
        };
        let attach = |part: &str, variant: &str| json!({"type": "UnitAttachmentComponent", "part": part, "variant": variant, "filename": format!("data/hd/items/{variant}.json")});
        let mut entities = vec![json!({"type": "Entity", "name": "root", "components": [
            {"type": "SkeletonDefinitionComponent", "filename": "data/hd/x/skeleton/x.skeleton"},
            attach("rhand", "axe"), attach("rhand", "hax"), attach("shield", "buc"), attach("lhand", "sbw"), attach("torso", "lit"),
            {"type": "UnitAttachmentComponent", "part": "", "variant": "lit"}
        ]})];
        let parts = [("head", "lit"), ("head", "med"), ("head", "des"), ("torso", "lit"), ("torso", "med"), ("legs", "lit"), ("rhand", "axe"), ("special1", "lit"), ("special3", "lit"), ("special4", "lit")];
        for (p, v) in parts {
            entities.push(part(&format!("{p}_{v}"), p, v));
        }
        // A part outside an Entity's components is not a body declaration.
        entities.push(json!({"type": "Other", "components": [{"type": "UnitPartComponent", "part": "legs", "variant": "hvy"}]}));
        serde_json::to_vec(&json!({"entities": entities})).unwrap()
    }

    /// The tags the selectable set of [`entity`] would carry: every non-hand variant (rhand only at `lit`: none), an
    /// unkeyed mesh, two draws on each torso mesh, and fur on head med plus an unkeyed fur mesh.
    fn tags() -> Tags {
        let t = |p: &str, v: &str| (p.to_string(), v.to_string());
        let meshes = vec![t("head", "lit"), t("head", "med"), t("head", "des"), t("torso", "lit"), t("torso", "med"), t("legs", "lit"), t("special1", "lit"), t("special3", "lit"), t("special4", "lit"), t("", "")];
        let firsts = meshes.iter().map(|(p, _)| if p == "torso" { vec![0, 300] } else { vec![0] }).collect();
        Tags { meshes, firsts, hair: vec![t("head", "med"), t("", "")], ..Tags::default() }
    }

    fn selection(set: &[(usize, PartChoice)]) -> PartSelection {
        let mut s = PartSelection { parts: std::array::from_fn(|_| PartChoice::Unlisted) };
        for (i, c) in set {
            s.parts[*i] = c.clone();
        }
        s
    }

    fn code(c: &str) -> PartChoice {
        PartChoice::Code(c.to_string())
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(p, v)| (p.to_string(), v.to_string())).collect()
    }

    fn pair(p: &str, v: &str) -> (String, String) {
        (p.to_string(), v.to_string())
    }

    #[test]
    fn declarations_split_body_and_attachments() {
        let d = declared(&entity()).unwrap();
        let pairs = |s: &BTreeSet<(String, String)>| s.iter().map(|(p, v)| format!("{p}/{v}")).collect::<Vec<_>>().join(" ");
        assert_eq!(pairs(&d.body), "head/des head/lit head/med legs/lit rhand/axe special1/lit special3/lit special4/lit torso/lit torso/med");
        assert_eq!(pairs(&d.attach), "lhand/sbw rhand/axe rhand/hax shield/buc torso/lit");
        assert_eq!(default_body(&d, "lit"), map(&[("head", "lit"), ("legs", "lit"), ("special1", "lit"), ("special3", "lit"), ("special4", "lit"), ("torso", "lit")]));
        let bom = [b"\xEF\xBB\xBF".as_slice(), entity().as_slice()].concat();
        assert_eq!(declared(&bom).unwrap(), d);
        assert!(declared(b"{").is_err());
        // The selectable set: every non-hand variant; hand parts at the body variant only.
        assert!(selectable("head", "des", "lit") && selectable("rhand", "lit", "lit"));
        assert!(!selectable("rhand", "axe", "lit") && !selectable("shield", "buc", "lit"));
    }

    #[test]
    fn a_multi_variant_choice_splits_into_body_hidden_kept_and_slots() {
        let d = declared(&entity()).unwrap();
        // head med, torso med, legs out of range, rhand hax, lhand sbw, shield nil, special1 nil, special4 pos (overlay).
        let s = selection(&[
            (0, code("med")),
            (1, code("med")),
            (2, PartChoice::OutOfRange { choice: 3, count: 1 }),
            (5, code("hax")),
            (6, code("sbw")),
            (7, code("nil")),
            (8, code("nil")),
            (11, code("pos")),
        ]);
        let a = Appearance::of(&s, &d, "lit");
        assert_eq!(a.body, map(&[("head", "med"), ("legs", "lit"), ("special3", "lit"), ("special4", "lit"), ("torso", "med")]));
        assert_eq!(a.hidden, vec![("special1".to_string(), Some("nil".to_string()))]);
        assert_eq!(
            a.kept,
            vec![
                ("special3".to_string(), Kept::Unlisted),
                ("legs".to_string(), Kept::Unknown),
                ("special4".to_string(), Kept::Undeclared("pos".to_string())),
                ("rhand".to_string(), Kept::Hand),
            ]
        );
        assert!(a.sole.is_empty(), "an unqualified entity keeps the default body");
        assert_eq!((a.rh.as_deref(), a.lh.as_deref(), a.sh.as_deref()), (Some("hax"), Some("sbw"), None), "shield nil: no item; lhand switched");
        assert!(a.not_switched.is_empty(), "lhand is now switched through COMPONENT_LH");
        // Act II: the des head; a blank special1; an unknown act keeps the body variant.
        let a = Appearance::of(&selection(&[(0, code("des")), (8, PartChoice::Blank), (1, PartChoice::ActUnknown { choice: 2 })]), &d, "lit");
        assert_eq!(a.body, map(&[("head", "des"), ("legs", "lit"), ("special3", "lit"), ("special4", "lit"), ("torso", "lit")]));
        assert_eq!(a.hidden, vec![("special1".to_string(), None)]);
        assert!(a.kept.contains(&("torso".to_string(), Kept::Unknown)));
        // A torso attachment code is listed, not switched; an undeclared rhand code draws no item.
        let a = Appearance::of(&selection(&[(1, code("lit")), (5, code("scm"))]), &d, "lit");
        assert_eq!((a.rh, a.not_switched), (None, vec![pair("torso", "lit")]));
    }

    #[test]
    fn elemental_overlays_require_a_matching_entity_code_and_draw() {
        let d = declared(&entity()).unwrap();
        let mut t = tags();
        let path = entity_path("skmage_pois1");
        t.qualify_elemental_overlay(&path);
        let choose = |code_at_special4: &str, declared: &Declared, overlay| {
            Appearance::with_elemental_overlay(
                &selection(&[(11, code(code_at_special4)), (12, code("pos")), (0, code("xyz"))]),
                declared,
                "hvy",
                overlay,
            )
        };
        let a = choose("pos", &d, t.elemental_overlay);
        assert_eq!(a.body, map(&[("special4", "lit")]));
        assert_eq!(a.sole, vec![("special4".to_owned(), "pos".to_owned(), "lit".to_owned())]);
        assert!(a.kept.contains(&("head".into(), Kept::Undeclared("xyz".into()))));
        assert!(!Mask::of(&t, &a.body).draws.contains(&(8, 0)));
        assert!(Mask::of(&t, &default_body(&d, "hvy")).draws.contains(&(8, 0)));

        for unresolved in [choose("fir", &d, t.elemental_overlay), choose("pos", &d, None)] {
            assert!(unresolved.sole.is_empty() && unresolved.body.is_empty());
        }
        let nil = choose("nil", &d, t.elemental_overlay);
        assert_eq!(nil.hidden, vec![("special4".to_owned(), Some("nil".to_owned()))]);
        let exact = choose("lit", &d, t.elemental_overlay);
        assert_eq!(exact.body, a.body);
        assert!(exact.sole.is_empty());

        let mut ambiguous = d.clone();
        ambiguous.body.insert(pair("special4", "med"));
        assert!(choose("pos", &ambiguous, t.elemental_overlay).sole.is_empty());

        let mut bodies = Bodies::default();
        let mut kind = registry_kind("skmage_pois1", "skmage_pois1");
        kind.components[11] = vec!["pos".into()];
        bodies.register(&kind.monstats, d, "hvy", t.clone());
        let selection = Arc::new(selection(&[(11, code("pos"))]));
        bodies.unit(&kind.monstats, 1, Some(&selection), None, None);
        assert!(bodies.registry(&kind, 2, &[0; 16], None));
        for id in [1, 2] {
            assert!(!bodies.skip(&kind.monstats, id).contains(&(8, 0)));
        }
        assert!(bodies.skip(&kind.monstats, 3).contains(&(8, 0)));

        for unresolved in ["skmage_cold1", "slinger1", "pantherwoman1", "necromage"] {
            t.qualify_elemental_overlay(&entity_path(unresolved));
            assert!(t.elemental_overlay.is_none());
        }
        t.firsts[8].clear();
        t.qualify_elemental_overlay(&path);
        assert!(t.elemental_overlay.is_none(), "a part without a normal draw cannot bind the code");
    }

    #[test]
    #[ignore = "requires installed game files"]
    fn elemental_overlays_installed_models_and_layers() {
        use d2r_assets::{actor, gr2::Reader, model::read_model, monster_catalog::MonsterCatalog};

        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let catalog = MonsterCatalog::load(files, "enUS");
        for (token, part, code, model, count, installed) in [
            ("skmage_pois1", "special4", "pos", "sk_archer1/special2_med", 7, true),
            ("skmage_cold1", "special4", "cld", "sk_archer1/special4", 6, false),
            ("skmage_fire1", "special4", "fir", "sk_archer1/special2_lit", 7, true),
            ("skmage_ltng1", "special4", "lht", "sk_archer1/special2_lit", 7, true),
            ("pantherwoman1", "special5", "bld", "pantherwoman1/special5", 6, false),
            ("slinger1", "special5", "bld", "slinger1/special5", 7, false),
            ("slinger5", "special5", "bld", "slinger1/special5", 2, false),
        ] {
            let context = format!("{token} {part}/{code}");
            let path = entity_path(token);
            let bytes = read(&path).unwrap();
            let declared = declared(&bytes).unwrap();
            let definition = actor::read_actor_definition_where(&bytes, &|_, _| true).unwrap();
            let mut models = definition.models.iter().filter(|m| m.part == part);
            let component = models.next().unwrap();
            assert!(models.next().is_none(), "{context}: sole model definition");
            assert_eq!(component.variant, "lit", "{context}");
            assert_eq!(component.logical_filename, format!("data/hd/character/enemy/{model}.model"), "{context}");
            assert_eq!(component.visible_layers, 1, "{context}");
            let model_path = actor::diagnostic_lod_path(&component.logical_filename, 0).unwrap();
            assert_eq!(files.contains(&model_path), installed, "{context}: LOD0 availability");

            let mut tags = Tags::default();
            if installed {
                let mesh_bytes = read(&model_path).unwrap();
                let model = read_model(&mut Reader::new(&mesh_bytes).unwrap()).unwrap();
                let layers: Vec<_> = model.meshes.iter().map(|mesh| mesh.render_layer).collect();
                assert_eq!(layers, [1], "{context}: the original mesh intersects the entity mask");
                let set = load_selectable_set(&read, &path, &bytes, "lit", &[]).unwrap();
                tags = Tags::of_set(&set).unwrap();
                assert_eq!(tags.elemental_overlay, Some((part, code)), "{context}: ordinary actor draw");
                eprintln!("{context}: mesh layers {layers:?}, ordinary draw qualified");
            } else {
                assert!(elemental_overlay(&path).is_none(), "{context}: missing model stays unresolved");
                eprintln!("{context}: unresolved, missing {model_path}");
            }

            let index = if part == "special4" { 11 } else { 12 };
            let mut matched = 0;
            for row in catalog.entries().iter().filter(|row| row.hd_token.as_deref() == Some(token)) {
                let Some(codes) = &row.component_codes else { continue };
                if codes[index].len() != 1 || codes[index][0] != code {
                    continue;
                }
                assert_eq!(catalog.entity(row.class).unwrap().path, path, "{}", row.id);
                let selection = PartSelection::resolve(codes, &[0; 16], &row.base_id, Some(0));
                assert_eq!(selection.code(part), Some(code), "{}", row.id);
                let appearance = Appearance::with_elemental_overlay(&selection, &declared, "lit", tags.elemental_overlay);
                if tags.elemental_overlay.is_some() {
                    assert_eq!(appearance.sole, vec![(part.to_owned(), code.to_owned(), "lit".to_owned())], "{}", row.id);
                    let mask = Mask::of(&tags, &appearance.body);
                    for (i, tag) in tags.meshes.iter().enumerate().filter(|(_, tag)| tag.0 == part) {
                        assert_eq!(tag.1, "lit");
                        assert!(!mask.draws.iter().any(|&(mesh, _)| mesh == i), "{}", row.id);
                    }
                } else {
                    assert!(appearance.kept.contains(&(part.into(), Kept::Undeclared(code.into()))), "{}", row.id);
                }
                if part == "special4" {
                    assert_eq!(selection.code("special5"), Some(code), "{}", row.id);
                    assert!(!declared.body.iter().any(|(part, _)| part == "special5"), "{}", row.id);
                }
                matched += 1;
            }
            assert_eq!(matched, count, "{context}: installed census");
        }
    }

    #[test]
    fn masks_hide_the_other_variants_of_one_shared_set() {
        let d = declared(&entity()).unwrap();
        let t = tags();
        let default = Mask::of(&t, &default_body(&d, "lit"));
        // The plain body: head med / des and torso med hidden (both torso med draws), the fur on head med too.
        assert_eq!(default.draws, vec![(1, 0), (2, 0), (4, 0), (4, 300)]);
        assert_eq!(default.hair, vec![true, false], "unkeyed fur always shows");
        let a = Appearance::of(&selection(&[(0, code("med")), (1, code("med")), (8, code("nil")), (11, code("cld"))]), &d, "lit");
        let m = Mask::of(&t, &a.body);
        assert_eq!(m.draws, vec![(0, 0), (2, 0), (3, 0), (3, 300), (6, 0)], "head lit, head des, torso lit, special1 (nil)");
        assert_eq!(m.hair, vec![false, false]);
        assert!(!m.draws.iter().any(|&(i, _)| i == 8 || i == 9), "the overlay part keeps its draw; the unkeyed mesh shows");
    }

    #[test]
    fn units_share_masks_and_fall_back_to_the_default_body() {
        let mut b = Bodies::default();
        b.register("skeleton1", declared(&entity()).unwrap(), "lit", tags());
        let sel = |set: &[(usize, PartChoice)]| Arc::new(selection(set));
        let default_draws = b.skip("skeleton1", 7).to_vec();
        assert_eq!(default_draws.len(), 4, "a unit without a selection (registry, companion, NotSent) draws the plain body");
        assert!(b.skip("fallen1", 7).is_empty() && b.hair("fallen1", 7).is_empty(), "plain set: nothing skipped");
        // No selection: the supplier's codes and the default mask.
        b.begin_frame();
        assert_eq!(b.unit("skeleton1", 1, None, Some("axe".to_string()), None), (Some("axe".to_string()), None, None));
        assert_eq!(b.skip("skeleton1", 1), default_draws.as_slice());
        // Two units with equal bodies (other items) share one mask.
        let med = sel(&[(0, code("med")), (5, code("hax"))]);
        let med2 = sel(&[(0, code("med")), (5, code("axe")), (7, code("buc"))]);
        assert_eq!(b.unit("skeleton1", 2, Some(&med), None, None), (Some("hax".to_string()), None, None));
        assert_eq!(b.unit("skeleton1", 3, Some(&med2), None, None), (Some("axe".to_string()), None, Some("buc".to_string())));
        assert!(Arc::ptr_eq(&b.frame[&2u64], &b.frame[&3u64]));
        assert_eq!(b.kinds["skeleton1"].masks.len(), 1);
        // Many distinct bodies: every one gets its own mask, none falls back (no capacity limit).
        let t = tags();
        for (i, head) in ["lit", "med", "des"].into_iter().enumerate() {
            for (j, torso) in ["lit", "med"].into_iter().enumerate() {
                let id = 10 + (i * 2 + j) as u64;
                b.unit("skeleton1", id, Some(&sel(&[(0, code(head)), (1, code(torso)), (8, code("nil"))])), None, None);
                let shows = |part: &str, v: &str| !b.skip("skeleton1", id).iter().any(|&(m, _)| t.meshes[m] == pair(part, v));
                assert!(shows("head", head) && shows("torso", torso) && !shows("special1", "lit"));
            }
        }
        assert_eq!(b.kinds["skeleton1"].masks.len(), 7);
        // A kind without masks: counted, the supplier's codes.
        assert_eq!(b.unit("fallen1", 4, Some(&med), None, Some("tch".to_string())), (None, None, Some("tch".to_string())));
        assert_eq!(b.unmasked, 1);
        // Hoisted kind default_mask + mask_for matches skip() and hair() across all units.
        assert!(b.default_mask("fallen1").is_none());
        let dm = b.default_mask("skeleton1").expect("registered selectable kind");
        for id in [1u64, 2, 3, 7, 10, 11, 12, 13, 14, 15] {
            let mask = b.mask_for(dm, id);
            assert_eq!(mask.draws.as_slice(), b.skip("skeleton1", id), "draws parity for unit {id}");
            assert_eq!(mask.hair.as_slice(), b.hair("skeleton1", id), "hair parity for unit {id}");
        }
        // The next frame forgets the units.
        b.begin_frame();
        assert_eq!(b.skip("skeleton1", 2), default_draws.as_slice());
        assert_eq!(b.report()["kinds"][0]["bodies"], 7);
    }

    /// Two simultaneous same-class server units with different received parts, then the first one's server id reused
    /// by a new unit (next spawn): renderer ids follow the external key layout (`server_key` + external bit), so
    /// each unit reads its own mask and the reused id never draws the old unit's body (authored data only).
    #[test]
    fn simultaneous_units_and_a_reused_id_keep_their_own_masks() {
        use crate::map_external_units::external_id;
        use crate::world_frame::server_key;
        let mut b = Bodies::default();
        b.register("skeleton1", declared(&entity()).unwrap(), "lit", tags());
        let t = tags();
        let id = |spawn: u32, server_id: u32| external_id(server_key(spawn, server_id).unwrap()).unwrap();
        let shows = |b: &Bodies, unit: UnitId, part: &str, v: &str| !b.skip("skeleton1", unit).iter().any(|&(m, _)| t.meshes[m] == pair(part, v));
        let (a, c) = (id(1, 7), id(1, 8));
        // Frame 1: unit 7 med head + hax, unit 8 des head + torso med + shield buc + no special1.
        let med = Arc::new(selection(&[(0, code("med")), (5, code("hax"))]));
        let des = Arc::new(selection(&[(0, code("des")), (1, code("med")), (7, code("buc")), (8, code("nil"))]));
        b.begin_frame();
        assert_eq!(b.unit("skeleton1", a, Some(&med), None, None), (Some("hax".to_string()), None, None));
        assert_eq!(b.unit("skeleton1", c, Some(&des), None, None), (None, None, Some("buc".to_string())));
        assert!(shows(&b, a, "head", "med") && !shows(&b, a, "head", "des") && shows(&b, a, "torso", "lit") && shows(&b, a, "special1", "lit"));
        assert!(shows(&b, c, "head", "des") && !shows(&b, c, "head", "med") && shows(&b, c, "torso", "med") && !shows(&b, c, "torso", "lit") && !shows(&b, c, "special1", "lit"));
        assert!(!Arc::ptr_eq(&b.frame[&a], &b.frame[&c]), "different bodies, different masks");
        assert_eq!(b.hair("skeleton1", a), &[false, false][..], "med head fur shows");
        assert_eq!(b.hair("skeleton1", c), &[true, false][..], "the des body hides the med head fur");
        // Frame 2: unit 7 died and its server id came back as a new unit (spawn 2) with the plain body selection,
        // while unit 8 keeps its received parts. The old renderer id is not in this frame's units.
        let plain = Arc::new(selection(&[(0, code("lit")), (5, code("axe"))]));
        let reused = id(2, 7);
        assert_ne!(reused, a, "a reused server id is a new renderer id");
        b.begin_frame();
        assert_eq!(b.unit("skeleton1", reused, Some(&plain), None, None), (Some("axe".to_string()), None, None));
        assert_eq!(b.unit("skeleton1", c, Some(&des), None, None), (None, None, Some("buc".to_string())));
        assert!(shows(&b, reused, "head", "lit") && !shows(&b, reused, "head", "med"), "no stale med head on the reused id");
        assert!(shows(&b, c, "head", "des"), "the other unit keeps its body across the reuse");
        let default = b.skip("skeleton1", u64::MAX >> 2).to_vec();
        assert_eq!(b.skip("skeleton1", a), default.as_slice(), "the despawned id falls back to the plain body");
        assert_eq!(b.kinds["skeleton1"].masks.len(), 3, "three distinct bodies interned once each");
        assert_eq!(b.unmasked, 0);
    }

    /// A registry kind like [`entity`]: monstats2 lists head lit/med/des, torso lit/med, RH axe/hax, SH nil/buc,
    /// special1 lit/nil (authored, no game data).
    fn registry_kind(monstats: &str, base_id: &str) -> UnitKind {
        let mut k = UnitKind::hell_bovine();
        k.monstats = monstats.into();
        k.base_id = base_id.into();
        let list = |codes: &[&str]| codes.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        k.components = vec![Vec::new(); 16];
        k.components[0] = list(&["lit", "med", "des"]);
        k.components[1] = list(&["lit", "med"]);
        k.components[5] = list(&["axe", "hax"]);
        k.components[7] = list(&["nil", "buc"]);
        k.components[8] = list(&["lit", "nil"]);
        k
    }

    /// Registry units draw their own rolled choices through the server lookup: two units in one frame with different
    /// rolls, a unit whose choices change (revive / bind copy) draws its new body in the same frame, equal rolls
    /// share one interned mask, out-of-range and Act II (act unknown) choices keep the body variant, the switch
    /// keeps the default.
    #[test]
    fn registry_units_draw_their_rolled_components() {
        let mut b = Bodies::default();
        b.register("bone1", declared(&entity()).unwrap(), "lit", tags());
        let t = tags();
        let shows = |b: &Bodies, unit: UnitId, part: &str, v: &str| !b.skip("bone1", unit).iter().any(|&(m, _)| t.meshes[m] == pair(part, v));
        let kind = registry_kind("bone1", "bone1");
        let roll = |pairs: &[(usize, u8)]| {
            let mut c = [0u8; 16];
            for &(i, v) in pairs {
                c[i] = v;
            }
            c
        };
        let default = b.skip("bone1", 1).to_vec();
        b.begin_frame();
        // Unit 1: all zero = the lists' first entries = the plain body (special1 lit shown).
        assert!(b.registry(&kind, 1, &[0; 16], None));
        assert_eq!(b.skip("bone1", 1), default.as_slice());
        // Unit 2: head med, torso med, special1 nil.
        assert!(b.registry(&kind, 2, &roll(&[(0, 1), (1, 1), (8, 1)]), None));
        assert!(shows(&b, 2, "head", "med") && shows(&b, 2, "torso", "med") && !shows(&b, 2, "head", "lit") && !shows(&b, 2, "special1", "lit"));
        assert_eq!(b.hair("bone1", 2), &[false, false][..], "med head fur shows");
        // Unit 3: same body, other hand rolls: one interned mask, one cache entry per roll.
        assert!(b.registry(&kind, 3, &roll(&[(0, 1), (1, 1), (8, 1), (5, 1), (7, 1)]), None));
        assert!(Arc::ptr_eq(&b.frame[&2u64], &b.frame[&3u64]));
        assert_eq!(b.kinds["bone1"].rolled.len(), 3);
        // A choice past its list keeps the body variant (OutOfRange, UNRESOLVED draw).
        assert!(b.registry(&kind, 4, &roll(&[(0, 9)]), None));
        assert!(shows(&b, 4, "head", "lit") && !shows(&b, 4, "head", "med"));
        // Next frame: unit 2's choices were replaced (revive / bind copy): its new body at once, no stale mask.
        b.begin_frame();
        assert!(b.registry(&kind, 2, &roll(&[(0, 2)]), None));
        assert!(shows(&b, 2, "head", "des") && !shows(&b, 2, "head", "med") && shows(&b, 2, "torso", "lit") && shows(&b, 2, "special1", "lit"));
        assert_eq!(b.skip("bone1", 3), default.as_slice(), "a unit not staged this frame falls back to the plain body");
        // A kind without masks: nothing kept, the default (empty) skip.
        assert!(!b.registry(&registry_kind("fallen1", "fallen1"), 5, &roll(&[(0, 1)]), None));
        assert!(b.skip("fallen1", 5).is_empty());
        // Act II remap base (skeleton1) without a known act: the table parts keep the body variant; in Act II the
        // table gives des for choice 2 of the head.
        b.register("skeleton1", declared(&entity()).unwrap(), "lit", tags());
        let sk = registry_kind("skeleton1", "skeleton1");
        let skel = |b: &Bodies, unit: UnitId, part: &str, v: &str| !b.skip("skeleton1", unit).iter().any(|&(m, _)| t.meshes[m] == pair(part, v));
        assert!(b.registry(&sk, 6, &roll(&[(0, 1), (1, 1)]), None));
        assert!(skel(&b, 6, "head", "lit") && skel(&b, 6, "torso", "lit") && !skel(&b, 6, "head", "med"));
        assert!(b.registry(&sk, 7, &roll(&[(0, 2)]), Some(d2r_assets::monster_catalog::parts::ACT_II)));
        assert!(skel(&b, 7, "head", "des"));
        // The off switch: no mask of its own.
        b.off = true;
        assert!(!b.registry(&kind, 8, &roll(&[(0, 1)]), None));
        assert_eq!(b.skip("bone1", 8), default.as_slice());
    }

    /// Installed check (no GPU): skeleton1's selectable definition holds every body variant and the Act II des body.
    #[test]
    #[ignore = "requires the installed game (D2R_GAME_DIR)"]
    fn installed_skeleton_selectable_definition_has_every_body_variant() {
        let files = d2r_assets::gamefiles::require();
        let entity = files.read("data/hd/character/enemy/skeleton1.json").unwrap();
        let def = d2r_assets::actor::read_actor_definition_where(&entity, &|p, v| selectable(p, v, "lit")).unwrap();
        for (part, variant) in [("head", "des"), ("head", "lit"), ("legs", "des")] {
            assert!(def.models.iter().any(|m| m.part == part && m.variant == variant), "{part} {variant}");
        }
        assert!(!def.models.iter().any(|m| HAND_PARTS.contains(&m.part.as_str()) && m.variant != "lit"), "hand parts only at the body variant");
        let d = declared(&entity).unwrap();
        let a = Appearance::of(&selection(&[(0, code("des")), (2, code("des"))]), &d, "lit");
        assert_eq!((a.body["head"].as_str(), a.body["legs"].as_str()), ("des", "des"));
    }

    /// mesh_layers: installed kinds whose death clips show a corpse layer load that layer hidden, and a unit's
    /// layer state after its death clip swaps the drawn meshes.
    #[test]
    #[ignore = "requires installed game files"]
    fn mesh_layers_installed_death_layers() {
        use crate::mesh_layers::UnitLayers;
        let files = d2r_assets::gamefiles::init_from_env().unwrap().unwrap();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let mut report = vec![];
        // (token, death time to advance to, layers shown after death, layers hidden after death)
        for (token, death_t, shown, hidden) in [
            ("sandmaggot1", 0.0f32, 16u32, 8u32),
            ("zombie1", 0.0, 16, 8),
            ("suicideminion1", 0.31, 16, 2 | 4 | 8),
            ("succubuswitch1", 0.81, 16, 8),
        ] {
            let path = entity_path(token);
            let bytes = read(&path).unwrap();
            let set = load_selectable_set(&read, &path, &bytes, "lit", &[]).unwrap();
            let layers = set.mesh_layers();
            let admitted: Vec<usize> = layers.iter().enumerate().filter(|(_, (l, b))| l & b == 0).map(|(i, _)| i).collect();
            assert!(!admitted.is_empty(), "{token}: a mesh loaded for a timeline layer: {layers:?}");
            assert!(admitted.iter().all(|&i| layers[i].0 & shown != 0 && layers[i].0 & crate::mesh_layers::VFX_SHELL_LAYER == 0), "{token}: {layers:?}");
            let kind = kind_layers(&read, &set).expect("timeline layers");
            let tags = Tags::of_set(&set).expect("tags");
            let declared = declared(&bytes).unwrap();
            let body_shown = Mask::of(&tags, &default_body(&declared, "lit")).shown;
            let mut bodies = Bodies::default();
            bodies.register(token, declared, "lit", tags.clone());
            bodies.begin_frame();
            let hidden_meshes = |b: &Bodies| -> BTreeSet<usize> { b.skip(token, 1).iter().map(|&(m, _)| m).collect() };
            let before = hidden_meshes(&bodies);
            assert!(admitted.iter().all(|i| before.contains(i)), "{token}: the admitted meshes wait for their event");
            let mut unit = UnitLayers::default();
            unit.advance(&kind.timelines, "neutral", 0.2, 0.2, 1.0);
            let death = kind.timelines.clip("death");
            assert!(!death.is_empty(), "{token}: death events");
            if token == "suicideminion1" {
                use crate::mesh_layers::Change;

                // Sample both sides of the authored switch, independently of render cadence.
                let switch = death.iter().find(|event| match event.change {
                    Change::Single { bit, visible } => visible && bit & 16 != 0,
                    Change::Whole(mask) => mask & 16 != 0,
                }).expect("corpse layer activation").t;
                assert!(switch > 0.0 && switch <= death_t);
                let mut stepped = UnitLayers::default();
                stepped.advance(&kind.timelines, "neutral", 0.2, 0.2, 1.0);
                for (time, expected) in [(0.0, 2), (switch.next_down(), 2), (switch, 16)] {
                    stepped.advance(&kind.timelines, "death", time, time, 5.0);
                    bodies.begin_frame();
                    bodies.layered(token, 1, stepped.key());
                    let drawn = bodies.drawn_layers(token, 1).expect("default body");
                    assert_eq!(drawn & (2 | 4 | 8 | 16), expected, "{token} at {time:?}");
                }
                bodies.begin_frame();
            }
            unit.advance(&kind.timelines, "death", death_t, death_t, 5.0);
            bodies.layered(token, 1, unit.key());
            let after = hidden_meshes(&bodies);
            for (i, &(layer, base)) in layers.iter().enumerate() {
                if !body_shown[i] {
                    continue;
                }
                if layer & hidden != 0 && layer & shown == 0 {
                    assert!(after.contains(&i), "{token}: mesh {i} layer {layer} (base {base}) hidden after death");
                } else if layer & shown != 0 {
                    assert!(!after.contains(&i), "{token}: mesh {i} layer {layer} shown after death");
                }
            }
            unit.advance(&kind.timelines, "dead", 0.0, 0.0, 0.033);
            bodies.layered(token, 1, unit.key());
            assert_eq!(hidden_meshes(&bodies), after, "{token}: the dead clip keeps the corpse layers");
            report.push(format!("{token}: meshes {layers:?} admitted {admitted:?} hidden before {before:?} after death {after:?}"));
        }
        let maggot = Timelines::parse(&read("data/hd/character/enemy/sandmaggot1/animation/combined.timelines").unwrap()).unwrap();
        for clip in ["neutral", "walk", "skill1", "skill2", "skill3", "sequence", "attack1", "attack2", "gethit"] {
            assert!(maggot.clip(clip).is_empty(), "sandmaggot1 {clip}: no layer events (the egg laying keeps the body)");
        }
        eprintln!("{}", report.join("; "));
    }
}
