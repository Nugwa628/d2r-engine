//! monster: the registry's monsters drawn as installed skinned actors, one actor set per kind
//! (kinds): the Hell Bovine (`data/hd/character/enemy/hellbovine.json`) and the
//! approved kinds of [`crate::map_monsters::APPROVED_KINDS`] (`data/hd/character/enemy/<hd_dir>.json`),
//! variant `lit`, LOD 0.
//!
//! Shared immutable resources: ONE [`ActorSet`] (skeleton, meshes, clips, decoded
//! textures; `Arc`) and ONE set of uploaded texture views PER KIND for every unit of that kind, and one
//! attachment model set per attachment variant. Per unit only the CPU-skinned vertex buffer and its bind state
//! ([`ActorGpu`]) exist, as for the Hydra heads (`hydra::actors`), the existing multi-instance actor
//! path. All kinds stage into ONE own bank ring.
//!
//! Each frame a unit is posed at its registry mode clip (`walk`, `neutral`, `attack1`, `attack2`,
//! `gethit`, `death`, `dead`) and clip time, at 1x original clip rate, hard cuts between clips (the
//! source crossfades are UNRESOLVED, wiki Hell Bovine animation and sound180; move: external (connected) units
//! crossfade, see [`KindActors::fade_key`]), drawn in the Standard
//! props pass with the frame's unit-light bank and the donor window at its feet (`donor`, HOST
//! POLICY of diablo, as the Hydra heads).
//!
//! Attachments (child units of the entity's `UnitAttachmentComponent`s): the unit's RH component draws the `rhand`
//! attachment of that variant, its SH component the `shield` attachment (kinds), each the item unit's
//! `ModelDefinitionComponent` model (LOD 0) as a rigid instance with world
//! `local(attachmentTransform) x socket bone world (the posed clip) x unit world`. The socket is
//! `overrideBoneName` when set, else the slot default: rhand `R_weapon_attach`, shield `shield_attach` (SOURCE
//! wiki/Monsters/Fallen animation and states.md "Source offhand variants": "The native default socket selector maps
//! the shield slot to shield_attach; an explicit override wins"). An empty `attachmentTransform` is the identity
//! (wiki/Monsters/Fallen torch and equipment FX174.md "First native placement control": the equipped inspection used
//! an explicit identity attachment entry, human "Placement looks correct"). This is the placement of the cow's
//! human-approved first still (cow-animation180 `equipment_packets180.py` + native180, approval 2026-11-06 "Looks
//! correct"). The Fallen torch (`tch`, torch)
//! draws its model and its approved flame: the torch item's `torch_flame` entity (program
//! `vfx_item_misc_torch_flame.particles`, target bone `translate`, local (0, 2.25, 0), hardKillOnDestroy) at
//! `entity local x translate bind world x torch world` each drawn frame ([`item_fx_poses`]); the viewer runs it as
//! a castapi unit (monsters bin, [`ItemFxFollow`]). `D2R_MONSTER_TORCH=0` withholds the torch.
//! Which weapon each cow carries (weapon_b, root 12:28 (b)): SOURCE rule of the classic reference
//! (D2MOO `MONSTER_SetComponents`, per-slot branch): the unit's RH component is rolled from its own
//! seed over the monstats2 `RHv` list (hal, pax, btx), see `map_units::roll_components`; the
//! seed itself is HOST POLICY (map seed, unit id). All rhand variants of the entity are loaded.
//! `D2R_COW_WEAPON=hal|pax|btx` forces one for every cow (pax = the human-approved look), `none`
//! draws no weapon. UNRESOLVED and
//! not applied: the two-hand orientation toward `orientTowardBoneName` (L_weapon_attach) and the
//! item unit's own root rotation (the approved still did not apply them either).
//!
//! Non-identity TransLvl + 2 palettes apply to the body only, with state colours taking priority.
//!
//! Open, labelled in the receipt: StandardHair groups without a MaskTexture (head and tail fur) are
//! withheld by map_actor; the same Standard program substitutions as every map_actor actor.
//!
//! The units stage into their OWN bank ring ([`COW_RING_FRAMES`] frames x max alive + max corpses
//! windows, created at the first stage and flushed by [`Cows::stage`]), never into the scene's
//! shared model ring `ring_m` (root 05:20: its 32 windows per frame are filled by the camp objects;
//! water_materials / hydrahead pattern).
use crate::map_actor::{actor_source_bank, actor_world, donor, donor_inputs, facing_yaw, payload_views, ActorGpu, ActorSet, TerrainWindows, MODEL_FORWARD};
use crate::map_standard::{StandardPipeline, StandardWindow};
use crate::map_terrain::BankRing;
use crate::map_units::{body_variant, UnitId, UnitKind, UnitMode, COMPONENT_RH, COMPONENT_TR};
#[cfg(feature = "map-viewer")]
pub mod companions;
pub mod summon_rings;
#[cfg(feature = "map-viewer")]
#[path = "map_cows/companion_revive_material.rs"]
pub(crate) mod companion_revive_material;
use crate::world_frame::presented_bodies::FrameInventory;
use crate::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The monster stage only for units the frame can show.
#[path = "map_view.rs"]
pub mod view;
#[cfg(feature = "map-viewer")]
pub mod ghostly;
mod corpse_pick;
// The facing-independent classic hover box (COF bounds / monstats2 hit box).
pub mod hover_box;
// Drawn bounds and unloaded kinds of the external units (crate::map_external_units).
mod external_bounds;
pub mod external_body;
mod hireling_trace;
#[cfg(feature = "map-viewer")]
mod ranked_bodies;
pub mod held_item; // item 6
// The server's model part choice of external units (one shared selectable set per kind, a
// per-unit draw mask, RH / SH codes).
pub mod appearance;
// Unlisted server classes loaded on worker threads and adopted without a frame stall.
mod on_demand;
// Kinds no area near the hero needs are given back.
pub mod release;
mod kind_ahead; // The stage starters at the install
mod npc_animation;
mod state_bindings;
pub mod ambient_fx; // Actor ambient effects derived from the loaded entity definition
pub use on_demand::{KindState, ON_DEMAND_ENV, ON_DEMAND_JOBS};

pub const HELL_BOVINE_ENTITY: &str = "data/hd/character/enemy/hellbovine.json";
/// Every mode clip of [`UnitMode`] (timeline keys of `combined.animations`).
/// `knockback` (State_Knockback, modeId 13) for the KB mode.
/// Clips a kind may lack: Run plays walk (`UnitRegistry::set_mode`). knockback stays required (knock int12 rule).
/// Off switch of the flag rule and the drawn-mode fallback (the former rule:
/// every non-attack clip needed, a mode without its clip skips the unit).
pub const OFF_ENV_KINDLOAD: &str = "D2R_KINDLOAD";

fn kindload_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(OFF_ENV_KINDLOAD).map_or(true, |v| v.trim() != "0"))
}

/// The monstats2 mode flags of `monstats` (bit = monmode row: DT NU WL GH A1 A2 BL
/// SC S1 S2 S3 S4 DD KB SQ RN, SOURCE monmode.txt order), read from the installed monstats2.txt through the kind
/// loader's `read`. None (the former rule) when off, unreadable, without the row, or without the mode columns.
///
/// One load rule (root round 1317, with assassin): a kind loads for the modes it has. A non-attack clip is needed
/// only when its mode flag is set (Andariel has no mKB, the Druid wolf / bear forms no mDT / mDD, the Assassin
/// sentries and shadows lack WL / GH / KB); the attack rule is unchanged.
pub fn kind_mode_flags(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, monstats: &str) -> Option<u16> {
    if !kindload_on() {
        return None;
    }
    installed_kind_mode_info(read, monstats).map(|(flags, _)| flags)
}

fn monstats2_row_id(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, monstats: &str) -> String {
    // Follow `monstats.txt` `MonStatsEx` when looking up `monstats2.txt`.
    let mut row2_id = monstats.to_owned();
    if let Ok(ms_bytes) = read("data/global/excel/monstats.txt") {
        let ms_text = String::from_utf8_lossy(&ms_bytes);
        let mut ms_lines = ms_text.lines();
        if let Some(ms_hdr) = ms_lines.next() {
            let hdr: Vec<&str> = ms_hdr.split('\t').map(str::trim).collect();
            if let (Some(id_c), Some(ex_c)) = (
                hdr.iter().position(|h| h.eq_ignore_ascii_case("Id")),
                hdr.iter().position(|h| h.eq_ignore_ascii_case("MonStatsEx")),
            ) {
                if let Some(ex) = ms_lines
                    .map(|l| l.split('\t').collect::<Vec<_>>())
                    .find(|r| r.get(id_c).is_some_and(|id| id.trim().eq_ignore_ascii_case(monstats)))
                    .and_then(|r| r.get(ex_c).copied())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    row2_id = ex.to_owned();
                }
            }
        }
    }
    row2_id
}

fn installed_kind_mode_info(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, monstats: &str) -> Option<(u16, Option<String>)> {
    let row2_id = monstats2_row_id(read, monstats);
    let text = read("data/global/excel/monstats2.txt").ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next()?.split('\t').collect();
    const MODES: [&str; 16] = ["mDT", "mNU", "mWL", "mGH", "mA1", "mA2", "mBL", "mSC", "mS1", "mS2", "mS3", "mS4", "mDD", "mKB", "mSQ", "mRN"];
    let cols: Vec<usize> = MODES.iter().map(|m| header.iter().position(|h| h == m)).collect::<Option<_>>()?;
    let row: Vec<&str> = lines.map(|l| l.split('\t').collect::<Vec<_>>()).find(|r| r.first().is_some_and(|id| id.eq_ignore_ascii_case(&row2_id)))?;
    let flags = cols.iter().enumerate().fold(0u16, |f, (bit, c)| if row.get(*c).is_some_and(|v| v.trim() == "1") { f | 1 << bit } else { f });
    let base_w = header.iter().position(|name| *name == "BaseW").and_then(|i| row.get(i)).map(|value| value.trim().to_owned());
    Some((flags, base_w))
}

/// Default attachment variants per slot resolved from installed `monstats2.txt` (`HD`/`RH`/`LH`/`SH`
/// component flags and `HDv`/`RHv`/`LHv`/`SHv` choice-0 codes) intersected with the entity's loaded attachments.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DefaultAttachments {
    pub(super) hd: Option<String>,
    pub(super) rh: Option<String>,
    pub(super) lh: Option<String>,
    pub(super) sh: Option<String>,
}

/// Resolve one attachment slot's default variant from an installed `monstats2.txt` row (`(enabled, code_list)`)
/// intersected with the entity's declared attachment variants for that slot.
///
/// When `monstats2` defines a row for the class:
/// - an unset component flag suppresses the slot even when a shared entity JSON declares variants for it
///   (e.g. `act5hire2` shares `act5hire1.json` but has no `LH` component);
/// - a set flag with a non-empty code list selects choice 0 (`"nil"` draws nothing);
/// - a set flag with an empty code list falls back to the entity's first declared variant (e.g. `colbarbwhirl`
///   `HD=1, HDv=""` with `head/lit`).
/// When no `monstats2` row is available, falls back to the entity's first declared variant.
fn default_slot_variant(row: Option<(bool, &str)>, entity_variants: &[&str]) -> Option<String> {
    if entity_variants.is_empty() {
        return None;
    }
    match row {
        Some((false, _)) => None,
        Some((true, list)) => {
            let choices = crate::map_units::component_choices(list);
            if let Some(first) = choices.first() {
                if first == "nil" {
                    None
                } else {
                    entity_variants.iter().find(|&&v| v == first.as_str()).map(|&v| v.to_owned())
                }
            } else {
                entity_variants.first().map(|&v| v.to_owned())
            }
        }
        None => entity_variants.first().map(|&v| v.to_owned()),
    }
}

fn installed_default_attachments(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    monstats: &str,
    weapons: &[Weapon],
) -> DefaultAttachments {
    let variants_of = |slot: usize| -> Vec<&str> {
        weapons
            .iter()
            .filter(|w| w.slot == slot && !w.variant.starts_with("item:"))
            .map(|w| w.variant.as_str())
            .collect()
    };
    let hd_v = variants_of(COMPONENT_HD);
    let rh_v = variants_of(COMPONENT_RH);
    let lh_v = variants_of(COMPONENT_LH);
    let sh_v = variants_of(COMPONENT_SH);
    let row2_id = monstats2_row_id(read, monstats);
    let table_bytes = read("data/global/excel/monstats2.txt").ok();
    let table_text = table_bytes.as_deref().map(String::from_utf8_lossy);
    let parsed_row = table_text.as_deref().and_then(|text| {
        let mut lines = text.lines();
        let header: Vec<&str> = lines.next()?.split('\t').map(str::trim).collect();
        let col = |name: &str| header.iter().position(|h| h.eq_ignore_ascii_case(name));
        let row: Vec<&str> = lines
            .map(|l| l.split('\t').collect::<Vec<_>>())
            .find(|r| r.first().is_some_and(|id| id.trim().eq_ignore_ascii_case(&row2_id)))?;
        let slot_entry = |flag_col: &str, list_col: &str| -> Option<(bool, String)> {
            let flag = col(flag_col)
                .and_then(|i| row.get(i))
                .is_some_and(|v| v.trim() == "1");
            let list = col(list_col)
                .and_then(|i| row.get(i))
                .map(|v| v.trim().to_owned())
                .unwrap_or_default();
            Some((flag, list))
        };
        Some((
            slot_entry("HD", "HDv")?,
            slot_entry("RH", "RHv")?,
            slot_entry("LH", "LHv")?,
            slot_entry("SH", "SHv")?,
        ))
    });
    let (hd_row, rh_row, lh_row, sh_row) = match parsed_row.as_ref() {
        Some(((hf, hl), (rf, rl), (lf, ll), (sf, sl))) => (
            Some((*hf, hl.as_str())),
            Some((*rf, rl.as_str())),
            Some((*lf, ll.as_str())),
            Some((*sf, sl.as_str())),
        ),
        None => (None, None, None, None),
    };
    DefaultAttachments {
        hd: default_slot_variant(hd_row, &hd_v),
        rh: default_slot_variant(rh_row, &rh_v),
        lh: default_slot_variant(lh_row, &lh_v),
        sh: default_slot_variant(sh_row, &sh_v),
    }
}

/// Resolve the head attachment code of a unit from its `PartSelection` (`0xAC` component choices),
/// falling back to the kind's installed `monstats2` / entity default when components were not sent
/// or the class leaves `HDv` unlisted.
fn head_attachment_code(
    kind: Option<&KindActors>,
    parts: Option<&d2r_assets::monster_catalog::parts::PartSelection>,
) -> Option<String> {
    use d2r_assets::monster_catalog::parts::PartChoice;
    if let Some(selection) = parts {
        match &selection.parts[COMPONENT_HD] {
            PartChoice::Code(code) => return Some(code.clone()),
            PartChoice::Blank => return None,
            PartChoice::Unlisted | PartChoice::OutOfRange { .. } | PartChoice::ActUnknown { .. } => {}
        }
    }
    kind.and_then(|k| k.default_attachments.hd.clone())
}

/// move sentries / ord24: a kind without any attack clip passes the attack check with the clips of its monstats2
/// S1..S4 modes (Assassin traps, Oblivion Knights `dkmag1..3`, `demonhole`, `maggotegg6`, `suicideminion9..11`).
/// No flags (the rule off or the row unreadable): no skill attack (the former rule).
pub fn skill_attacks<'a>(flags: Option<u16>, names: &[String]) -> Vec<&'a str> {
    [("skill1", 8), ("skill2", 9), ("skill3", 10), ("skill4", 11)]
        .into_iter()
        .filter(|(clip, bit)| flags.is_some_and(|f| f & (1 << bit) != 0) && names.iter().any(|n| n == clip))
        .map(|(clip, _)| clip)
        .collect()
}

/// Off switch for monster uniform material scalar blocks (PS CB4 / root 18, `EmissiveIntensity`).
pub const MONSTER_EMISSIVE_ENV: &str = "D2R_MONSTER_EMISSIVE";

fn monster_emissive_on() -> bool {
    std::env::var(MONSTER_EMISSIVE_ENV).map_or(true, |v| v.trim() != "0")
}

/// Writes the 16-byte material scalar block (`EmissiveIntensity` in word 3) into root 18 (PS b4)
/// of a whole28 actor source bank without modifying any other root.
pub fn apply_emissive_root18(source_bank: &mut [u8], block: [u32; 4]) {
    let base = 18 * 1536;
    if source_bank.len() < base + 16 {
        return;
    }
    for (k, w) in block.iter().enumerate() {
        source_bank[base + k * 4..base + k * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
}

/// Reads the original material scalar blocks of a monster kind's visible body models (LOD 0) via
/// `d2r_map::generation::model_import::import_model`. Returns `Some(block)` only when every visible non-hair
/// material group of the kind shares the exact same nonzero scalar block (e.g. Assassin `chargeboltsentry`,
/// `lightningsentry` and `deathsentry`: `charged_bolt_sentry` with `EmissiveIntensity 100.0`). Mixed groups
/// return `None` (withheld) so non-emissive parts never inherit another group's emissive intensity.
pub fn kind_emissive_block(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    entity_bytes: &[u8],
    body_variant: &str,
) -> (Option<[u32; 4]>, String) {
    let def = match d2r_assets::actor::read_actor_definition(entity_bytes, body_variant) {
        Ok(d) => d,
        Err(e) => return (None, format!("actor def error: {e}")),
    };
    let mut blocks: Vec<[u32; 4]> = Vec::new();
    for component in &def.models {
        let lod0 = component
            .logical_filename
            .strip_suffix(".model")
            .map(|stem| format!("{stem}_lod0.model"))
            .unwrap_or_else(|| component.logical_filename.clone());
        let (path, bytes) = match read(&lod0) {
            Ok(b) => (lod0, b),
            Err(_) => match read(&component.logical_filename) {
                Ok(b) => (component.logical_filename.clone(), b),
                Err(_) => continue,
            },
        };
        let Ok(mut reader) = d2r_assets::gr2::Reader::new(&bytes) else { continue };
        let Ok(model) = d2r_assets::model::read_model(&mut reader) else { continue };
        let Ok(imported) = d2r_map::generation::model_import::import_model(&path, &bytes) else { continue };
        for part in &imported.parts {
            let Some(m) = model.meshes.get(part.raw_mesh) else { continue };
            if m.render_layer & component.visible_layers == 0 {
                continue;
            }
            let Some(mat) = part.material_row.and_then(|r| imported.materials.get(r)) else {
                blocks.push([0; 4]);
                continue;
            };
            if mat.technique.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("StandardHair")) {
                continue;
            }
            blocks.push(mat.scalar_block);
        }
    }
    let Some(&first) = blocks.first() else {
        return (None, "no visible material groups".into());
    };
    if !blocks.iter().all(|b| *b == first) {
        let distinct: std::collections::BTreeSet<[u32; 4]> = blocks.into_iter().collect();
        return (None, format!("mixed material blocks WITHHELD ({} distinct; uniform root 18 only)", distinct.len()));
    }
    if first == [0; 4] {
        return (None, "zero".into());
    }
    (Some(first), format!("uniform PS b4 {first:08x?} (EmissiveIntensity {})", f32::from_bits(first[3])))
}

/// Applies per-group original material scalar blocks (PS `b4`) from a monster kind's visible body
/// models (LOD 0) directly onto `set.meshes[*].groups[*].block` so multi-material monsters (e.g.
/// Mephisto) keep each group's exact authored scalar block instead of withholding mixed blocks.
/// Returns `(applied_nonzero_groups, distinct_blocks)`.
pub fn apply_kind_material_blocks(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    entity_bytes: &[u8],
    body_variant: &str,
    set: &mut ActorSet,
) -> (usize, usize) {
    let Ok(def) = d2r_assets::actor::read_actor_definition(entity_bytes, body_variant) else {
        return (0, 0);
    };
    let mut by_group: BTreeMap<(String, u32, u32), [u32; 4]> = BTreeMap::new();
    let mut distinct: std::collections::BTreeSet<[u32; 4]> = std::collections::BTreeSet::new();
    for component in &def.models {
        let lod0 = component
            .logical_filename
            .strip_suffix(".model")
            .map(|stem| format!("{stem}_lod0.model"))
            .unwrap_or_else(|| component.logical_filename.clone());
        let (path, bytes) = match read(&lod0) {
            Ok(b) => (lod0, b),
            Err(_) => match read(&component.logical_filename) {
                Ok(b) => (component.logical_filename.clone(), b),
                Err(_) => continue,
            },
        };
        let Ok(mut reader) = d2r_assets::gr2::Reader::new(&bytes) else { continue };
        let Ok(model) = d2r_assets::model::read_model(&mut reader) else { continue };
        let Ok(imported) = d2r_map::generation::model_import::import_model(&path, &bytes) else { continue };
        for part in &imported.parts {
            let Some(m) = model.meshes.get(part.raw_mesh) else { continue };
            if m.render_layer & component.visible_layers == 0 {
                continue;
            }
            let Some(mat) = part.material_row.and_then(|r| imported.materials.get(r)) else {
                distinct.insert([0; 4]);
                continue;
            };
            if mat.technique.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("StandardHair")) {
                continue;
            }
            let Ok(first) = u32::try_from(part.group.1.saturating_mul(3)) else { continue };
            let Ok(count) = u32::try_from(part.group.2.saturating_mul(3)) else { continue };
            distinct.insert(mat.scalar_block);
            by_group.insert((m.name.clone(), first, count), mat.scalar_block);
        }
    }
    let applied = set.apply_group_blocks(&by_group);
    (applied, distinct.len())
}

/// `valkyrie.json` declares `entity_vfx_mesh`
/// (`valkyrie_VFX.model`, part `special3`, variant `lit`), a full-body VFX shell used for the
/// summon/despawn golden flash, NOT normal lit armor. Our opaque Standard actor pipeline draws
/// every selected `UnitPartComponent` mesh as solid opaque geometry, so `valkyrie_VFX.model`
/// encloses Valkyrie's real lit Amazon armor in a solid black shell. Strip that VFX-shell entity
/// when loading `valkyrie` so her real Amazon armor renders lit in full color.
/// Off switch: `D2R_VALKYRIE_BODY=0`.
pub fn strip_valkyrie_vfx_shell(monstats: &str, entity: Vec<u8>) -> Vec<u8> {
    if !monstats.eq_ignore_ascii_case("valkyrie") || std::env::var("D2R_VALKYRIE_BODY").is_ok_and(|v| v.trim() == "0") {
        return entity;
    }
    let bytes = entity.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&entity);
    let Ok(mut root) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return entity;
    };
    let Some(entities) = root.get_mut("entities").and_then(|v| v.as_array_mut()) else {
        return entity;
    };
    let before = entities.len();
    entities.retain(|e| {
        if e.get("name").and_then(|v| v.as_str()).is_some_and(|n| n.eq_ignore_ascii_case("entity_vfx_mesh")) {
            return false;
        }
        let is_vfx_shell = e
            .get("components")
            .and_then(|v| v.as_array())
            .is_some_and(|cs| {
                cs.iter().any(|c| {
                    c.get("type").and_then(|v| v.as_str()) == Some("ModelDefinitionComponent")
                        && c.get("filename")
                            .and_then(|v| v.as_str())
                            .is_some_and(|f| f.to_ascii_lowercase().ends_with("valkyrie_vfx.model"))
                })
            });
        !is_vfx_shell
    });
    if entities.len() == before {
        return entity;
    }
    serde_json::to_vec(&root).unwrap_or(entity)
}

/// Whether the mode of a non-attack clip is absent from the kind's flags.
/// Connected selectable monster kinds start from `UnitKind::blank`
/// (with `skill2_mode = false`, `block_mode = false`). Without loading their installed `monstats2` extra mode clips
/// (`mBL` block, `mS2` skill2, `mS3` skill3), `drawn_mode` fell back `Skill2 -> Skill1` — making every Fallen
/// taunt/warcry (`S2`, mode 9) play its `ResurrectMode` stand-up-from-corpse animation (`S1`).
/// `D2R_SELECTABLE_MODES=0` restores the previous load set.
fn selectable_modes_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SELECTABLE_MODES").map_or(true, |v| v.trim() != "0"))
}

fn selectable_wants_mode(selectable: bool, mode_flags: Option<u16>, mode_bit: u8) -> bool {
    selectable && selectable_modes_on() && mode_flags.is_none_or(|f| f & (1 << mode_bit) != 0)
}

pub fn flag_unset(flags: Option<u16>, clip: &str) -> bool {
    let row = match clip {
        "death" => 0,
        "neutral" => 1,
        "walk" => 2,
        "gethit" => 3,
        "attack1" => 4,
        "attack2" => 5,
        "skill1" => 8,
        "skill3" => 10,
        "dead" => 12,
        "knockback" => 13,
        "run" => 15,
        _ => return false,
    };
    flags.is_some_and(|f| f & (1 << row) == 0)
}

/// The mode a unit draws when its kind has no clip for `mode`. SOURCE D2MOO
/// `D2Common/src/D2Skills.cpp` `ConvertShapeShiftedMode` (public legacy code reconstruction): A2 / SC -> A1, BL -> GH,
/// S2..S4 -> S1, RN -> WL, NU stays, every other mode -> NU. The source applies it to a shape-shifted player's monster
/// mode; applying it to every drawn kind is a port choice (a server unit in a mode its kind has no clip for). No
/// fallback clip either: `mode` (the former skip).
pub fn drawn_mode(mode: UnitMode, has: impl Fn(&str) -> bool) -> UnitMode {
    use UnitMode as M;
    if !kindload_on() {
        return mode;
    }
    let mut m = mode;
    for _ in 0..5 {
        if has(m.clip()) {
            return m;
        }
        m = match m {
            // `SQ` (`HirelingJab`, clip `"sequence"`) plays `"sequence"` when the
            // entity provides it (e.g. `act2hire` Jab), otherwise falls back through `Cast` / `Attack2` /
            // `Attack1` (`fallenshaman1_state_machine.json` binds `modeId: 14` SQ directly to `attack2`!).
            // A connected server unit no longer reaches this chain in SQ: it draws its (used skill, step 0)
            // state clip or keeps its current state (sq_state, `drawn_clip`). The chain stays for the
            // simulated units, the Act II Jab receipt and `D2R_MONSTER_SQ=0`.
            M::HirelingJab => {
                if has(M::Cast.clip()) {
                    M::Cast
                } else {
                    M::Attack2
                }
            }
            M::Attack2 | M::Cast => M::Attack1,
            M::Block => M::GetHit,
            M::Skill2 | M::Skill3 => M::Skill1,
            M::Run => M::Walk,
            // ord33 (BE14): a corpse (`Dead` / `DD`) on an actor without a separate `dead` clip (`dopplezon`,
            // `baalthrone`, etc.) holds the fallen `Death` (`DT`) clip rather than snapping upright to `Neutral`.
            M::Dead => M::Death,
            M::Neutral => return mode,
            _ => M::Neutral,
        };
    }
    mode
}

pub const OPTIONAL_CLIPS: [&str; 2] = ["run", "skill1"];
pub const COW_CLIPS: [&str; 10] = ["neutral", "walk", "run", "attack1", "attack2", "gethit", "death", "dead", "knockback", "skill1"];
/// Frames in flight of the cows' own bank ring (the scene rings use 3).
pub const COW_RING_FRAMES: u32 = 3;
/// Env off switch of the cow fur (ON by default): `D2R_COW_FUR=0` (every kind's fur).
pub const COW_FUR_ENV: &str = "D2R_COW_FUR";
/// `D2R_COW_FUR_WEIGHTED=0`: no weighted fur pass 0x2 for the cows (prepass + opaque fur stay).
pub const COW_FUR_WEIGHTED_ENV: &str = "D2R_COW_FUR_WEIGHTED";
/// HOST POLICY: every cow's weighted fur pass 0x2 draws into ONE
/// shared accumulation/reveal pair, resolved once after the player's hair resolve. Whether the game
/// shares one OIT pair across units, or resolves per unit, is UNRESOLVED.
pub const COW_FUR_WEIGHTED_RULE: &str = "HOST POLICY: one shared accumulation/reveal pair for all monster fur (pass 0x2 of each unit's own StandardHair state), one original transparent resolve after the player's hair resolve; sharing across units UNRESOLVED";
/// Weapon variant switch of the Hell Bovine (`hal`, `pax`, `btx`, `none`); default [`COW_WEAPON_DEFAULT`].
pub const COW_WEAPON_ENV: &str = "D2R_COW_WEAPON";
/// Default: `seeded` = each cow's own RH component (SOURCE rule, HOST seed). Before weapon_b the
/// default was `pax` (AUTHORED: the weapon of the human-approved first still, 2026-11-06).
pub const COW_WEAPON_DEFAULT: &str = "seeded";
/// Socket bone of a right-hand attachment without `overrideBoneName` (the approved still's rule).
pub const COW_WEAPON_SOCKET: &str = "R_weapon_attach";
/// Socket bone of a left-hand attachment (`lhand`) without `overrideBoneName`.
pub const LEFT_WEAPON_SOCKET: &str = "L_weapon_attach";
/// kinds: socket bone of a shield attachment without `overrideBoneName` (SOURCE wiki Fallen page, see the module notes).
pub const SHIELD_SOCKET: &str = "shield_attach";
/// Monstats2 component slot index of the head (`HD`, `COMPONENT_SLOTS` index 0).
pub const COMPONENT_HD: usize = 0;
/// Monstats2 component slot index of the left hand (`LH`, `COMPONENT_SLOTS` index 6).
pub const COMPONENT_LH: usize = 6;
/// socket bone of a head/helmet attachment without `overrideBoneName` (SOURCE installed `act5barb1`/`act5hire1`/
/// `colbarb*` all use `"helmet"`, while `act5barb2` and `act5barb3` leave `overrideBoneName` empty on `act5barb1.skeleton`).
pub const HELMET_SOCKET: &str = "helmet";
/// kinds: monstats2 component slot index of the shield (`SH`, [`crate::map_units::COMPONENT_SLOTS`]).
pub const COMPONENT_SH: usize = 7;
/// kinds: attachment variants that are always WITHHELD, with the reason: the Dark Hunter flail (its own 44-bone
/// secondary skeleton with seven animation routes, wiki Act I monster animation and sound; the viewer draws
/// attachments rigid, so it would be a frozen chain). torch: the Fallen torch is drawn with its flame (ON by
/// default, [`TORCH_ENV`]=0 withholds it again).
pub const WITHHELD_ATTACHMENTS: [(&str, &str); 1] = [("rhand", "fla")];
/// Off switch of the Fallen torch (`shield tch`: the torch model and
/// its flame program). ON by default. Approvals: artifacts/fallen-torch174/human-placement174.json ("Placement looks
/// correct") and human-motion174.json ("Looks usable"), wiki/Monsters/Fallen torch and equipment FX174.md.
pub const TORCH_ENV: &str = "D2R_MONSTER_TORCH";
/// Whether the Fallen torch and its flame are drawn (`D2R_MONSTER_TORCH=0` off).
pub fn torch_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(TORCH_ENV).map_or(true, |v| v != "0"))
}
/// Whether the attachment variant is WITHHELD this run ([`WITHHELD_ATTACHMENTS`], or the torch switched off).
pub fn attachment_withheld(part: &str, v: &str) -> bool {
    WITHHELD_ATTACHMENTS.contains(&(part, v)) || ((part, v) == ("shield", "tch") && !torch_on())
}
/// The reason of a withheld attachment ([`attachment_withheld`]).
pub fn withheld_reason(part: &str, v: &str) -> Option<&'static str> {
    match (part, v) {
        ("shield", "tch") => Some("D2R_MONSTER_TORCH=0 (torch model and flame off)"),
        ("rhand", "fla") => Some("the flail's own 44-bone secondary skeleton is not animated by the viewer (wiki Act I monster animation and sound)"),
        _ => None,
    }
}

/// The approved item effect programs (wiki/Monsters/Fallen torch and equipment FX174.md); the effect
/// entity of any other item is WITHHELD (listed in the kind's weapon note).
pub const APPROVED_ITEM_VFX: [&str; 1] = ["data/hd/vfx/particles/items/misc/torch/vfx_item_misc_torch_flame.particles"];

/// An effect entity of an item unit definition (SOURCE torch.json): the entity's `VfxDefinitionComponent`
/// program, its `EntityAttachmentDefinitionComponent` target bone and its `TransformDefinitionComponent` local.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemVfx {
    pub entity: String,
    pub program: String,
    pub target_bone: String,
    /// Row-vector local of the entity (scale, rotation, translation; torch_flame: translation (0, 2.25, 0)).
    pub local: [f32; 16],
    pub hard_kill: bool,
}

/// The effect entities of an item unit definition, in file order.
pub fn item_vfx(item: &[u8]) -> std::result::Result<Vec<ItemVfx>, String> {
    let def: Value = serde_json::from_slice(item).map_err(|e| e.to_string())?;
    let mut out = vec![];
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let Some(v) = comps.iter().find(|c| c["type"] == "VfxDefinitionComponent") else { continue };
        let program = v["filename"].as_str().ok_or("VfxDefinitionComponent filename")?.to_string();
        let target_bone = comps.iter().find(|c| c["type"] == "EntityAttachmentDefinitionComponent").and_then(|c| c["targetbone"].as_str()).unwrap_or("").to_string();
        let local = match comps.iter().find(|c| c["type"] == "TransformDefinitionComponent") {
            None => d2r_animation::identity(),
            Some(t) => {
                let f = |k: &str, a: &str, d: f64| t[k][a].as_f64().unwrap_or(d) as f32;
                let s = [f("scale", "x", 1.), f("scale", "y", 1.), f("scale", "z", 1.)];
                let tr = d2r_animation::Transform {
                    flags: 0,
                    translation: [f("position", "x", 0.), f("position", "y", 0.), f("position", "z", 0.)],
                    rotation: [f("orientation", "x", 0.), f("orientation", "y", 0.), f("orientation", "z", 0.), f("orientation", "w", 1.)],
                    scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]],
                };
                d2r_animation::compose(&tr).map_err(|e| format!("{program}: entity transform: {e}"))?
            }
        };
        out.push(ItemVfx { entity: e["name"].as_str().unwrap_or("").to_string(), program, target_bone, local, hard_kill: v["hardKillOnDestroy"].as_bool().unwrap_or(false) });
    }
    Ok(out)
}

/// The skeleton of an item unit definition (`SkeletonDefinitionComponent` filename).
pub fn item_skeleton(item: &[u8]) -> std::result::Result<Option<String>, String> {
    let def: Value = serde_json::from_slice(item).map_err(|e| e.to_string())?;
    Ok(def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten()).find(|c| c["type"] == "SkeletonDefinitionComponent").and_then(|c| c["filename"].as_str()).map(str::to_string))
}

/// Model-space bind world of `bone` in a skeleton (locals composed parent-first). Name lookup: ASCII case
/// folded, first match (the FX174 source-backed default lookup, artifacts/fallen-torch174/CURRENT.md).
pub fn bind_bone_world(skeleton: &[u8], bone: &str) -> std::result::Result<[f32; 16], String> {
    let s = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(skeleton).map_err(|e| format!("{e:?}"))?).map_err(|e| format!("{e:?}"))?;
    let i = s.bones.iter().position(|b| b.name.eq_ignore_ascii_case(bone)).ok_or(format!("bone {bone} not in skeleton {}", s.name))?;
    let parents: Vec<i32> = s.bones.iter().map(|b| b.parent).collect();
    let inverse: Vec<[f32; 16]> = s.bones.iter().map(|b| b.inverse).collect();
    let local = s.bones.iter().map(|b| d2r_animation::compose(&b.local)).collect::<std::result::Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    let pose = d2r_animation::build_pose(&parents, &inverse, &local).map_err(|e| e.to_string())?;
    Ok(pose.world[i])
}

/// An approved item effect of a loaded attachment: the effect entity and its world relative to the item
/// root (`local x target bone bind world`; the item model draws rigid at its bind pose).
#[derive(Clone, Debug)]
struct WeaponVfx {
    vfx: ItemVfx,
    in_item: [f32; 16],
}

/// This frame's world of an item effect of a drawn unit ([`item_fx_poses`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemFxPose {
    /// Row-vector world of the effect entity: entity local x target bone x attachment world (attachment local x
    /// socket bone world x unit world, with the unit's root scale).
    pub world: [f32; 16],
    /// Frame counter of the last stage that drew the unit.
    pub frame: u64,
    pub hard_kill: bool,
}

/// (unit, program) -> the last drawn pose of the item effect; entries leave with their unit
/// ([`retain_item_fx_poses`]).
static ITEM_FX_POSES: std::sync::Mutex<BTreeMap<(UnitId, String), ItemFxPose>> = std::sync::Mutex::new(BTreeMap::new());
static ITEM_FX_FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The item effects of the drawn units (last drawn pose of each).
pub fn item_fx_poses() -> Vec<((UnitId, String), ItemFxPose)> {
    ITEM_FX_POSES.lock().map(|m| m.iter().map(|(k, v)| (k.clone(), *v)).collect()).unwrap_or_default()
}
/// The pose of one item effect.
pub fn item_fx_pose(unit: UnitId, program: &str) -> Option<ItemFxPose> {
    ITEM_FX_POSES.lock().ok()?.get(&(unit, program.to_string())).copied()
}
/// Drops the poses of units `keep` rejects (removed from the registry).
pub fn retain_item_fx_poses(keep: &dyn Fn(UnitId) -> bool) {
    if let Ok(mut m) = ITEM_FX_POSES.lock() {
        m.retain(|(u, _), _| keep(*u));
    }
}

/// Rotation quaternion (x, y, z, w) of a row-vector affine matrix (per-row scale removed; the inverse of
/// `d2r_animation::compose`'s rotation for a pure rotation).
pub fn rotation_of(m: &[f32; 16]) -> [f32; 4] {
    let row = |r: usize| {
        let v = [m[r * 4], m[r * 4 + 1], m[r * 4 + 2]];
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
        v.map(|c| c / l)
    };
    let rows = [row(0), row(1), row(2)];
    // Column-vector rotation R[i][j] = M[j][i] (compose writes M = R transposed).
    let r = |i: usize, j: usize| rows[j][i];
    let tr = r(0, 0) + r(1, 1) + r(2, 2);
    let q = if tr > 0.0 {
        let s = 0.5 / (tr + 1.0).sqrt();
        [(r(2, 1) - r(1, 2)) * s, (r(0, 2) - r(2, 0)) * s, (r(1, 0) - r(0, 1)) * s, 0.25 / s]
    } else if r(0, 0) > r(1, 1) && r(0, 0) > r(2, 2) {
        let s = 2.0 * (1.0 + r(0, 0) - r(1, 1) - r(2, 2)).sqrt();
        [0.25 * s, (r(0, 1) + r(1, 0)) / s, (r(0, 2) + r(2, 0)) / s, (r(2, 1) - r(1, 2)) / s]
    } else if r(1, 1) > r(2, 2) {
        let s = 2.0 * (1.0 + r(1, 1) - r(0, 0) - r(2, 2)).sqrt();
        [(r(0, 1) + r(1, 0)) / s, 0.25 * s, (r(1, 2) + r(2, 1)) / s, (r(0, 2) - r(2, 0)) / s]
    } else {
        let s = 2.0 * (1.0 + r(2, 2) - r(0, 0) - r(1, 1)).sqrt();
        [(r(0, 2) + r(2, 0)) / s, (r(1, 2) + r(2, 1)) / s, 0.25 * s, (r(1, 0) - r(0, 1)) / s]
    };
    let l = q.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-12);
    q.map(|c| c / l)
}

/// Owner motion of an item effect (castapi unit): the effect entity's world of the unit's last drawn
/// frame ([`item_fx_pose`]); at rest at its last pose once the unit is not drawn. Owner velocity 0: the approved
/// FX174 reel ran the flame under a local-follow capture fixture with no effect.velocity provider ("Original
/// moving-particle birth-history and effect.velocity provider" not established, human-motion174.json): UNRESOLVED.
/// The unit's root scale is not carried (owner pose = position + rotation): UNRESOLVED.
pub struct ItemFxFollow {
    pub unit: UnitId,
    pub program: String,
    pub anchor: [f32; 3],
    last: std::sync::Mutex<([f32; 3], [f32; 4])>,
}
impl ItemFxFollow {
    pub fn new(unit: UnitId, program: &str, pose: &ItemFxPose) -> Self {
        let at = [pose.world[12], pose.world[13], pose.world[14]];
        Self { unit, program: program.to_string(), anchor: at, last: std::sync::Mutex::new((at, rotation_of(&pose.world))) }
    }
    fn now(&self) -> ([f32; 3], [f32; 4]) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = item_fx_pose(self.unit, &self.program) {
            *last = ([p.world[12], p.world[13], p.world[14]], rotation_of(&p.world));
        }
        *last
    }
}
impl crate::map_particles::castapi::EffectMotion for ItemFxFollow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, q) = self.now();
        // Heading: the owner's local +Z rotated by q (only used where the program reads a heading; velocity is 0).
        let [x, y, z, w] = q;
        let d = [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)];
        (std::array::from_fn(|j| at[j] - self.anchor[j]), d)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.now().1)
    }
    fn tick_cull_safe(&self) -> bool {
        true
    }
}

/// Ambient actor effects (`ObjectEffectDefinitionComponent` and `VfxDefinitionComponent`)
/// driven by drawn units. `ACTOR_AMBIENT_FX` holds the retail rows (`tyrael1/2/3`, `malachai`/Hadriel,
/// `willowisp1..7`, Izual, Druid spirits); every other loaded kind derives its rows ([`ambient_fx`]).
/// `D2R_ACTOR_AMBIENT_FX=0` disables them.
pub const IDENTITY_MAT4: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0,
];

#[derive(Clone, Copy, Debug)]
pub struct ActorAmbientFxSpec {
    pub key: &'static str,
    pub entity_path: &'static str,
    pub part_entity: &'static str,
    pub program: &'static str,
    pub context_model: Option<&'static str>,
    pub context_override: bool,
    pub target_bone: Option<&'static str>,
    pub local: [f32; 16],
}

pub const ACTOR_AMBIENT_FX: [ActorAmbientFxSpec; 13] = [
    ActorAmbientFxSpec {
        key: "1204tyraelwings",
        entity_path: "data/hd/character/npc/tyrael2.json",
        part_entity: "entity_wings",
        program: "data/hd/vfx/particles/character/npc/tyrael1/vfx_tyrael_wings.particles",
        context_model: Some("data/hd/character/npc/tyrael1/wings.model"),
        context_override: true,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "1204tyraelwingsshell",
        entity_path: "data/hd/character/npc/tyrael2.json",
        part_entity: "entity_wings_shell",
        program: "data/hd/vfx/particles/character/npc/tyrael1/vfx_tyrael_wings_shell.particles",
        context_model: Some("data/hd/character/npc/tyrael1/Wing_Shell.model"),
        context_override: true,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "1204malachaiwings",
        entity_path: "data/hd/character/npc/malachai.json",
        part_entity: "entity_wings",
        program: "data/hd/vfx/particles/character/npc/malachai/vfx_malachai_wing_objFX.particles",
        context_model: Some("data/hd/character/npc/malachai/wings.model"),
        context_override: true,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "1204malachaiwingsshell",
        entity_path: "data/hd/character/npc/malachai.json",
        part_entity: "entity_wings_vfxshell",
        program: "data/hd/vfx/particles/character/npc/malachai/vfx_malachai_wingShell_objFX.particles",
        context_model: Some("data/hd/character/npc/malachai/vfxshell.model"),
        context_override: true,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "1204willowispobjfx",
        entity_path: "data/hd/character/enemy/willowisp1.json",
        part_entity: "entity_torso",
        program: "data/hd/vfx/particles/character/enemy/willowisp1/vfx_willowisp1_objectFX.particles",
        context_model: Some("data/hd/character/enemy/willowisp1/torso.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "1204willowispneutral",
        entity_path: "data/hd/character/enemy/willowisp1.json",
        part_entity: "entity_vfx",
        program: "data/hd/vfx/particles/character/enemy/willowisp1/vfx_willowisp1_neutral.particles",
        context_model: None,
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    // druid-skills3 (CL1.skill-226/236/246): the Druid spirits (Oak Sage, Heart of Wolverine and Spirit of Barbs share
    // the installed spiritofbarbs.json): entity `vfx_entity_objectFX` = ModelDefinitionComponent VFXshell.model
    // (visibleLayers 0x40000000) + ObjectEffectDefinitionComponent objecfx (one Diablo_Uber_Mesh renderer, empty
    // General.Mesh, ModelInstanceTracking): the effect draws the posed VFXshell context mesh. SOURCE entity; checked
    // against the installed definition by `spirit_objfx_row_from_the_installed_entity`.
    ActorAmbientFxSpec {
        key: "1300spiritobjfx",
        entity_path: "data/hd/character/enemy/spiritofbarbs.json",
        part_entity: "vfx_entity_objectFX",
        program: "data/hd/vfx/particles/character/enemy/spiritofbarbs/vfx_spiritofbarbs_objecfx.particles",
        context_model: Some("data/hd/character/enemy/spiritofbarbs/VFXshell.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    // Izual's spirit NPC (`izualghost.json`) hides all 6 body and wing entities on VFX layer 0x40000000
    // and draws them exclusively through `ObjectEffectDefinitionComponent` (`Diablo_Uber_Mesh.pkma`).
    ActorAmbientFxSpec {
        key: "izualghosttorso",
        entity_path: "data/hd/character/npc/izualghost.json",
        part_entity: "entity_torso",
        program: "data/hd/vfx/particles/character/npc/izualghost/vfx_izualghost_objFX.particles",
        context_model: Some("data/hd/character/npc/izualghost/torso.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "izualghosttorsoshell",
        entity_path: "data/hd/character/npc/izualghost.json",
        part_entity: "entity_torsoShell",
        program: "data/hd/vfx/particles/character/npc/izualghost/vfx_izualghost_shell_objFX.particles",
        context_model: Some("data/hd/character/npc/izualghost/torso.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "izualghosttopwings",
        entity_path: "data/hd/character/npc/izualghost.json",
        part_entity: "entity_topWings",
        program: "data/hd/vfx/particles/character/npc/izualghost/vfx_izualghost_topWings_objFX.particles",
        context_model: Some("data/hd/character/npc/izualghost/topWings.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "izualghostbottomwings",
        entity_path: "data/hd/character/npc/izualghost.json",
        part_entity: "entity_bottomWings",
        program: "data/hd/vfx/particles/character/npc/izualghost/vfx_izualghost_bottomWings_objFX.particles",
        context_model: Some("data/hd/character/npc/izualghost/bottomWings.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "izualghosttopwingsshell",
        entity_path: "data/hd/character/npc/izualghost.json",
        part_entity: "entity_topWingsShell",
        program: "data/hd/vfx/particles/character/npc/izualghost/vfx_izualghost_topWingsShell_objFX.particles",
        context_model: Some("data/hd/character/npc/izualghost/topWing_Vfx.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
    ActorAmbientFxSpec {
        key: "izualghostbottomwingsshell",
        entity_path: "data/hd/character/npc/izualghost.json",
        part_entity: "entity_bottomWingsShell",
        program: "data/hd/vfx/particles/character/npc/izualghost/vfx_izualghost_bottomWingsShell_objFX.particles",
        context_model: Some("data/hd/character/npc/izualghost/bottomWings_Vfx.model"),
        context_override: false,
        target_bone: None,
        local: IDENTITY_MAT4,
    },
];

/// druid-skills3: an `ACTOR_AMBIENT_FX` object-effect row from an installed entity definition: every entity with
/// an `ObjectEffectDefinitionComponent` and a `ModelDefinitionComponent` -> (entity name, program, context model).
pub fn objfx_entities(definition: &serde_json::Value) -> Vec<(String, String, Option<String>)> {
    definition["entities"].as_array().into_iter().flatten().filter_map(|e| {
        let comps = e["components"].as_array()?;
        let file = |t: &str| ambient_fx::component_file(comps, t);
        Some((e["name"].as_str()?.to_owned(), file("ObjectEffectDefinitionComponent")?, file("ModelDefinitionComponent")))
    }).collect()
}

pub fn actor_ambient_fx_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ACTOR_AMBIENT_FX").map_or(true, |v| v.trim() != "0"))
}

fn actor_root_rot_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ACTOR_ROOT_ROT").map_or(true, |v| v.trim() != "0"))
}

/// Matches a loaded part entity name against an `ActorAmbientFxSpec::part_entity`, accounting for
/// `tyrael3.json` using singular `"entity_wing"` / `"entity_wing_shell"` while `tyrael1/2.json`
/// use plural `"entity_wings"` / `"entity_wings_shell"`.
pub fn ambient_part_matches(part_entity: &str, spec_part: &str) -> bool {
    part_entity == spec_part
        || (spec_part == "entity_wings" && part_entity == "entity_wing")
        || (spec_part == "entity_wings_shell" && part_entity == "entity_wing_shell")
}

/// Matching ambient actor effects for a loaded entity definition path: the retail rows of `ACTOR_AMBIENT_FX`, else
/// the effects derived from the entity's own definition when it was registered at load ([`ambient_fx::register_entity`]).
pub fn actor_ambient_specs(entity_path: &str) -> Vec<&'static ActorAmbientFxSpec> {
    let canonical = ambient_fx::canonical_entity_path(entity_path);
    let retail: Vec<_> = ACTOR_AMBIENT_FX.iter().filter(|s| s.entity_path == canonical).collect();
    if retail.is_empty() { ambient_fx::registered_specs(&canonical) } else { retail }
}

/// Live per-frame world & posed context meshes of an ambient actor effect.
#[derive(Clone, Debug)]
pub struct ActorAmbientFxPose {
    pub program: String,
    pub part_entity: String,
    pub target_bone: Option<String>,
    pub world: [f32; 16],
    pub object_context: bool,
    pub posed: Option<Arc<Vec<Vec<([f32; 3], [f32; 3])>>>>,
    pub frame: u64,
}

static ACTOR_AMBIENT_FX_POSES: std::sync::Mutex<BTreeMap<(UnitId, String), ActorAmbientFxPose>> =
    std::sync::Mutex::new(BTreeMap::new());

pub fn actor_ambient_fx_poses() -> Vec<((UnitId, String), ActorAmbientFxPose)> {
    ACTOR_AMBIENT_FX_POSES.lock().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
}

pub fn actor_ambient_fx_pose(unit: UnitId, slot_key: &str) -> Option<ActorAmbientFxPose> {
    ACTOR_AMBIENT_FX_POSES.lock().ok()?.get(&(unit, slot_key.to_string())).cloned()
}

pub fn retain_actor_ambient_fx_poses(keep: &dyn Fn(UnitId) -> bool) {
    if let Ok(mut m) = ACTOR_AMBIENT_FX_POSES.lock() {
        m.retain(|(u, _), _| keep(*u));
    }
}

pub struct ActorAmbientFxFollow {
    pub unit: UnitId,
    pub slot_key: String,
    pub program: String,
    pub anchor: [f32; 3],
    pub object_context: bool,
    pub mesh_records: Vec<bool>,
    last: std::sync::Mutex<([f32; 3], [f32; 4], Option<Arc<Vec<Vec<([f32; 3], [f32; 3])>>>>)>,
}

impl ActorAmbientFxFollow {
    pub fn new(unit: UnitId, slot_key: &str, pose: &ActorAmbientFxPose, mesh_records: Vec<bool>) -> Self {
        let at = [pose.world[12], pose.world[13], pose.world[14]];
        Self {
            unit,
            slot_key: slot_key.to_string(),
            program: pose.program.clone(),
            anchor: at,
            object_context: pose.object_context,
            mesh_records,
            last: std::sync::Mutex::new((at, rotation_of(&pose.world), pose.posed.clone())),
        }
    }
    fn now(&self) -> ([f32; 3], [f32; 4], Option<Arc<Vec<Vec<([f32; 3], [f32; 3])>>>>) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = actor_ambient_fx_pose(self.unit, &self.slot_key) {
            *last = ([p.world[12], p.world[13], p.world[14]], rotation_of(&p.world), p.posed);
        }
        last.clone()
    }
}

impl crate::map_particles::castapi::EffectMotion for ActorAmbientFxFollow {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        let (at, q, _) = self.now();
        let [x, y, z, w] = q;
        let d = [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)];
        (std::array::from_fn(|j| at[j] - self.anchor[j]), d)
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.0
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.now().1)
    }
    fn object_context(&self) -> bool {
        self.object_context
    }
    fn tick_cull_safe(&self) -> bool {
        true
    }
    fn frames_indexed(&self, _t: f32, frames: &mut [(usize, crate::map_particles::ParticleFrame)]) {
        if !self.object_context || !self.mesh_records.iter().any(|&b| b) {
            return;
        }
        let Some(posed) = self.now().2 else { return };
        if posed.is_empty() {
            return;
        }
        let mut sides = crate::map_particles::castapi::diabclip::ObjfxSides::new(&posed, self.anchor);
        for (idx, fr) in frames.iter_mut() {
            if self.mesh_records.get(*idx).copied().unwrap_or(false) && fr.sample[304..308] != [0; 4] {
                fr.side.insert(crate::map_particles::castapi::diabclip::OBJFX_SIDE, sides.side(&fr.sample));
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn load_npc_clips_for_test(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    state_path: &str,
    walk_required: bool,
) -> std::result::Result<Vec<(String, d2r_animation::Animation)>, String> {
    npc_animation::load_with_flags(read, state_path, walk_required)
}

/// kinds: the unit entity of an HD directory.
pub fn entity_path(hd_dir: &str) -> String {
    format!("data/hd/character/enemy/{hd_dir}.json")
}

/// kinds: an attachment of the unit definition for (`part`, `variant`): (item unit json, socket bone, local
/// row-vector matrix = scale, rotation, translation). The socket is `overrideBoneName`, else the slot default.
pub fn attachment(entity: &[u8], part: &str, variant: &str) -> std::result::Result<(String, String, [f32; 16]), String> {
    let default = match part {
        "rhand" => COW_WEAPON_SOCKET,
        "lhand" => LEFT_WEAPON_SOCKET,
        "shield" => SHIELD_SOCKET,
        "head" => HELMET_SOCKET,
        _ => "",
    };
    attachment_with_default(entity, part, variant, default)
}

/// The same original attachment with a socket selected by the caller's unit context.
pub fn attachment_with_default(entity: &[u8], part: &str, variant: &str, default_bone: &str) -> std::result::Result<(String, String, [f32; 16]), String> {
    let def: Value = serde_json::from_slice(entity).map_err(|e| e.to_string())?;
    let entities = def["entities"].as_array().ok_or("unit definition entities")?;
    for e in entities {
        for c in e["components"].as_array().into_iter().flatten() {
            if c["type"] == "UnitAttachmentComponent" && c["part"] == part && c["variant"] == variant {
                return attachment_component(c, default_bone);
            }
        }
    }
    Err(format!("no {part} attachment variant {variant}"))
}

/// Read a specific mount when the actor defines more than one component for the same slot and code.
pub fn attachment_component(c: &Value, default_bone: &str) -> std::result::Result<(String, String, [f32; 16]), String> {
    let t = &c["attachmentTransform"];
    let local = if t.as_object().is_none_or(|o| o.is_empty()) {
        d2r_animation::identity()
    } else {
        let v = |field: &str, axis: &str| t[field][axis].as_f64().map(|x| x as f32).ok_or(format!("attachmentTransform {field}.{axis}"));
        let [sx, sy, sz] = [v("scale", "x")?, v("scale", "y")?, v("scale", "z")?];
        let translation = [v("translation", "x")?, v("translation", "y")?, v("translation", "z")?];
        let degrees = [v("rotation", "x")?, v("rotation", "y")?, v("rotation", "z")?];
        // Native attachment transforms use the same degree-valued qy * qx * qz as map transforms.
        let rotation = d2r_map::generation::assembly::euler_yxz_quaternion(degrees).map(|value| value as f32);
        d2r_animation::compose(&d2r_animation::Transform {
            flags: 7,
            translation,
            rotation,
            scale: [sx, 0., 0., 0., sy, 0., 0., 0., sz],
        }).map_err(|e| e.to_string())?
    };
    let bone = c["overrideBoneName"].as_str().filter(|b| !b.is_empty()).unwrap_or(default_bone);
    if bone.is_empty() {
        return Err("no override bone and no default socket of the slot".into());
    }
    let item = c["filename"].as_str().ok_or("attachment filename")?;
    Ok((item.to_owned(), bone.to_owned(), local))
}

/// A right-hand attachment of the unit definition ([`attachment`] of part `rhand`).
pub fn weapon_attachment(entity: &[u8], variant: &str) -> std::result::Result<(String, String, [f32; 16]), String> {
    attachment(entity, "rhand", variant)
}

/// The attachment variants of one part of the unit definition, in file order.
pub fn part_variants(entity: &[u8], part: &str) -> std::result::Result<Vec<String>, String> {
    let def: Value = serde_json::from_slice(entity).map_err(|e| e.to_string())?;
    let mut out = vec![];
    for e in def["entities"].as_array().into_iter().flatten() {
        for c in e["components"].as_array().into_iter().flatten() {
            if c["type"] == "UnitAttachmentComponent" && c["part"] == part {
                if let Some(v) = c["variant"].as_str() {
                    out.push(v.to_string());
                }
            }
        }
    }
    Ok(out)
}

/// The `rhand` attachment variants of the unit definition, in file order.
pub fn rhand_variants(entity: &[u8]) -> std::result::Result<Vec<String>, String> {
    part_variants(entity, "rhand")
}

/// One attachment of a kind from its item unit, mounted at `(item, socket_name, local)` (the kind loader and
/// [`held_item`]). Unapproved item effects are listed in `vfx_notes`.
fn weapon(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    set: &ActorSet,
    slot: usize,
    part: &str,
    variant: &str,
    (item, socket_name, local): (String, String, [f32; 16]),
    vfx_notes: &mut Vec<String>,
) -> std::result::Result<Weapon, String> {
    // match Bestiary's unique case-insensitive socket fallback (`act3hire` `L_Weapon_Attach` -> `L_weapon_attach`,
    // `act5barb3` / `act5hire1` `R_Weapon_Attach` -> `R_weapon_attach`) and space-typo fallback (`necroskeleton`
    // `"shield attach"` -> `"shield_attach"`).
    let socket = set
        .bone_index(&socket_name)
        .or_else(|| {
            let norm = socket_name.replace(' ', "_");
            let names = set.bone_names();
            let mut matches = names
                .iter()
                .enumerate()
                .filter(|(_, name)| name.eq_ignore_ascii_case(&socket_name) || name.eq_ignore_ascii_case(&norm));
            let (index, _) = matches.next()?;
            matches.next().is_none().then_some(index)
        })
        .ok_or(format!("socket bone {socket_name} not in the skeleton"))?;
    let item_bytes = read(&item)?;
    let model_paths = item_models_lod0(&item_bytes)?;
    let refs: Vec<&str> = model_paths.iter().map(|p| p.as_str()).collect();
    let models = crate::map_actor::ModelInstances::load(&mut ReadSource(read), &refs).map_err(|e| format!("{item}: {e:?}"))?;
    let pick_bounds = (0..refs.len()).map(|i| corpse_pick::rigid_bounds(models.drawable_meshes(i))).collect();
    // The item's effect entities; only approved programs are kept (the rest listed).
    let mut vfx = vec![];
    for x in item_vfx(&item_bytes)? {
        if !APPROVED_ITEM_VFX.contains(&x.program.as_str()) {
            vfx_notes.push(format!("{part} {variant} effect {} WITHHELD (no approval)", x.program));
            continue;
        }
        let skel = item_skeleton(&item_bytes)?.ok_or(format!("{item}: effect {} targets bone {} but the item names no skeleton", x.entity, x.target_bone))?;
        let bone = if x.target_bone.is_empty() { d2r_animation::identity() } else { bind_bone_world(&read(&skel)?, &x.target_bone).map_err(|e| format!("{skel}: {e}"))? };
        vfx.push(WeaponVfx { in_item: d2r_animation::multiply(&x.local, &bone), vfx: x });
    }
    #[cfg(feature = "map-shadow")]
    let held_shadow_inputs = crate::held_casters::read_inputs(&mut ReadSource(read), &item, &model_paths);
    Ok(Weapon { slot, part: part.to_string(), variant: variant.to_string(), item, socket, socket_name, local, models, pick_bounds, model_paths, vfx, drawn_last_frame: 0,
        #[cfg(feature = "map-shadow")] held_key: String::new(),
        #[cfg(feature = "map-shadow")] held_shadow_inputs, #[cfg(feature = "map-shadow")] held_roots: vec![], #[cfg(feature = "map-shadow")] held_casters: Default::default(),
        #[cfg(feature = "map-shadow")] tinted: BTreeMap::new(), #[cfg(feature = "map-shadow")] tinted_now: Vec::new(),
        #[cfg(feature = "map-shadow")] held_tinted_roots: Vec::new() })
}

/// Return the base stem of a physical model view. A declared view is already
/// resolved, even when the process requests a different character detail.
pub(crate) fn item_view_stem(path: &str) -> Option<&str> {
    let (stem, digit) = path.strip_suffix(".model")?.rsplit_once("_lod")?;
    (digit.len() == 1 && digit.as_bytes()[0].is_ascii_hexdigit()).then_some(stem)
}

/// Hero hand models. Animated and multipart items keep the views used by
/// their attachment rigs until their other views are verified together.
pub fn item_models(item: &[u8]) -> std::result::Result<Vec<String>, String> {
    item_model_paths(item, true)
}

/// Ground layers and monster attachments use the original fixed view.
pub(crate) fn item_models_lod0(item: &[u8]) -> std::result::Result<Vec<String>, String> {
    item_model_paths(item, false)
}

fn item_model_paths(item: &[u8], held: bool) -> std::result::Result<Vec<String>, String> {
    let def: Value = serde_json::from_slice(item).map_err(|e| e.to_string())?;
    let components = def["entities"].as_array().into_iter().flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten());
    let mut ordinary = held;
    let mut models = Vec::new();
    for c in components {
        if c["type"] == "ModelDefinitionComponent" {
            models.push(c["filename"].as_str().ok_or("model filename")?);
        } else if c["type"] == "PlayerAttachedItemAnimationComponent" || c.get("stateMachineTable").is_some() {
            ordinary = false;
        }
    }
    if models.is_empty() {
        return Err("item unit has no model".into());
    }
    ordinary &= models.len() == 1;
    models.into_iter().map(|logical| {
        if held && item_view_stem(logical).is_some() {
            return Ok(logical.to_owned());
        }
        if ordinary && logical.starts_with("data/hd/items/weapon/")
            && let Some(view) = d2r_map::model_detail::selected(logical)
        {
            return Ok(view);
        }
        d2r_assets::actor::diagnostic_lod_path(logical, 0).map_err(|e| e.to_string())
    }).collect()
}

struct KindPalette {
    rows: Option<Box<crate::map_cold::VariantRows>>,
    custom: BTreeMap<u32, Vec<u8>>,
    receipt: Value,
}

fn variant_table(entity: &[u8], read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>)
    -> std::result::Result<Option<(String, Value)>, String>
{
    let def: Value = serde_json::from_slice(entity).map_err(|e| e.to_string())?;
    let Some(path) = def["entities"].as_array().into_iter().flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .find(|c| c["type"] == "VariantDefinitionComponent")
        .and_then(|c| c["filename"].as_str()) else { return Ok(None) };
    let table = serde_json::from_slice(&read(path)?).map_err(|e| format!("{path}: {e}"))?;
    Ok(Some((path.to_owned(), table)))
}

pub fn variant_identity(entity: &[u8], read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, trans_lvl: i32)
    -> std::result::Result<Option<(String, usize, bool)>, String>
{
    let Some((path, table)) = variant_table(entity, read)? else { return Ok(None) };
    let entry = crate::map_cold::variant_entry(trans_lvl);
    if table["entries"].get(entry).is_none() {
        return Ok(None);
    }
    let rows = crate::map_cold::variant_rows(&table, trans_lvl, true).map_err(|e| format!("{path}: {e}"))?;
    Ok(Some((path, entry, rows.is_none())))
}

impl KindPalette {
    fn load(entity: &[u8], read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, trans_lvl: i32, enabled: bool)
        -> std::result::Result<Self, String>
    {
        let Some((path, table)) = variant_table(entity, read)? else {
            return Ok(Self { rows: None, custom: BTreeMap::new(), receipt: json!({"table": null}) });
        };
        let entry = crate::map_cold::variant_entry(trans_lvl);
        let custom = crate::map_cold::custom_rows(&table).unwrap_or_else(|e| {
            println!("906 monster custom colour shifts {path}: WITHHELD ({e})");
            BTreeMap::new()
        });
        let rows = crate::map_cold::variant_rows(&table, trans_lvl, enabled)
            .map_err(|e| format!("{path}: {e}"))?.map(Box::new);
        let present = table["entries"].get(entry).is_some();
        let receipt = json!({
            "table": path, "entry": entry, "present": present,
            "identity": (enabled && present).then_some(rows.is_none()),
            "enabled": enabled, "applied": rows.is_some(), "rule": "TransLvl + 2, body only"
        });
        Ok(Self { rows, custom, receipt })
    }

    fn state_rows<'a>(&'a self, cold: &'a crate::map_cold::ColdBodies, shift: u32) -> Option<&'a [u8]> {
        if shift > 128 {
            self.custom.get(&shift).filter(|_| crate::map_cold::custom_shift_on()).map(Vec::as_slice)
        } else {
            cold.state_rows(shift)
        }
    }
}

fn body_colours<'a>(variant: Option<&'a crate::map_cold::VariantRows>, look: Option<u32>, state: impl FnOnce(u32) -> Option<&'a [u8]>)
    -> (Option<&'a [u8]>, Option<u32>)
{
    match variant {
        Some(rows) => (Some(look.and_then(state).unwrap_or(rows)), None),
        None => (None, look),
    }
}

/// kinds / drharro (Batch 14/15): the bundle of a kind's name convention and its clip names, matching
/// `ActorSet::animation_bundle_path` (`state_machine` dir with `neutral` -> own dir with `neutral` ->
/// `SkeletonDefinitionComponent` parent dir -> own dir). The state machine is the entity's
/// `UnitRootComponent.state_machine_filename`, else its `StateMachineDefinitionComponent`.
fn clip_names_for_entity(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    entity: &[u8],
    variant: &str,
    hd_dir: &str,
) -> std::result::Result<state_bindings::Convention, String> {
    let parse_names = |path: &str, b: &[u8]| -> std::result::Result<Vec<String>, String> {
        let mut r = d2r_assets::gr2::Reader::new(b).map_err(|e| format!("{path}: {e:?}"))?;
        d2r_animation::decode::animation_names(&mut r).map_err(|e| format!("{path}: {e:?}"))
    };
    let def = serde_json::from_slice::<Value>(entity).ok();
    let sm_bundle = state_bindings::state_machine_path(entity, variant)
        .and_then(|sm| sm.rsplit_once('/').map(|(dir, _)| format!("{dir}/animation/combined.animations")));
    let skel_bundle = def.as_ref().and_then(|d| {
        state_bindings::component_filename(d, "SkeletonDefinitionComponent").and_then(|skel| {
            d2r_assets::actor::skeleton_parent_dir(&skel)
                .map(|parent| format!("{parent}/animation/combined.animations"))
        })
    });
    let own = format!("data/hd/character/enemy/{hd_dir}/animation/combined.animations");
    let convention = |bundle: String, names| Ok(state_bindings::Convention { bundle, names });
    // 1. State-machine bundle (when distinct and contains `neutral`: fixes `baboon6` -> `baboon1`, `turret1` -> `firetower`).
    if let Some(sm) = sm_bundle
        && Some(sm.as_str()) != skel_bundle.as_deref()
        && let Ok(b) = read(&sm)
        && let Ok(names) = parse_names(&sm, &b)
        && names.iter().any(|n| n == "neutral")
    {
        return convention(sm, names);
    }
    // 2. Entity's own bundle when it contains `neutral` (fixes `skmage_*`, rejects tiny partial overrides like `wargoatman`).
    let own_res = read(&own).and_then(|b| parse_names(&own, &b));
    if let Ok(ref names) = own_res
        && names.iter().any(|n| n == "neutral")
    {
        return convention(own, names.clone());
    }
    // 3. Skeleton parent bundle (`trappedsoul2` -> `trappedsoul1`, `warputriddefiler` -> `putriddefiler1`, `wargoatman` -> `goatman1`).
    if let Some(fb) = skel_bundle
        && fb != own
        && let Ok(b) = read(&fb)
        && let Ok(names) = parse_names(&fb, &b)
    {
        return convention(fb, names);
    }
    own_res.and_then(|names| convention(own, names))
}

#[cfg(test)]
fn clip_names(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, hd_dir: &str) -> std::result::Result<Vec<String>, String> {
    clip_names_at(read, &format!("data/hd/character/enemy/{hd_dir}/animation/combined.animations"))
}

/// move sentries: the `combined.animations` bundle beside the entity's skeleton, the bundle
/// `ActorSet::load` reads (`map_actor`: `{skeleton dir}/animation/combined.animations`). SOURCE: the installed
/// Assassin trap entities name another unit's skeleton (deathsentry and lightningsentry the chargeboltsentry skeleton,
/// infernosentry the wakeofdestruction skeleton), so the hd_dir bundle is not the loaded one. Without a readable
/// definition: the hd_dir bundle (the former rule).
fn kind_bundle(entity: &[u8], variant: &str, hd_dir: &str) -> String {
    d2r_assets::actor::read_actor_definition(entity, variant)
        .ok()
        .and_then(|d| d2r_assets::actor::skeleton_parent_dir(&d.skeleton).map(|parent| format!("{parent}/animation/combined.animations")))
        .unwrap_or_else(|| format!("data/hd/character/enemy/{hd_dir}/animation/combined.animations"))
}

fn clip_names_at(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, path: &str) -> std::result::Result<Vec<String>, String> {
    let path = path.to_string();
    let b = read(&path)?;
    let mut r = d2r_assets::gr2::Reader::new(&b).map_err(|e| format!("{path}: {e:?}"))?;
    d2r_animation::decode::animation_names(&mut r).map_err(|e| format!("{path}: {e:?}"))
}

/// A loaded attachment variant: rigid instances (one per drawn unit), one shared GPU binding.
struct Weapon {
    /// Component slot ([`COMPONENT_RH`], [`COMPONENT_SH`] or the body attachment [`COMPONENT_TR`]) and
    /// entity part.
    slot: usize,
    part: String,
    variant: String,
    item: String,
    socket: usize,
    socket_name: String,
    local: [f32; 16],
    models: crate::map_actor::ModelInstances,
    pick_bounds: Vec<Option<[[f32; 3]; 2]>>,
    model_paths: Vec<String>,
    /// The item's approved effect entities ([`APPROVED_ITEM_VFX`]).
    vfx: Vec<WeaponVfx>,
    /// Units drawn with this attachment on the last stage (aggregated into `receipt`).
    drawn_last_frame: u64,
    /// Precomputed cache key `"<monstats> <part> <variant>"` for slice-0 held shadow casters.
    #[cfg(feature = "map-shadow")]
    held_key: String,
    /// The item unit's slice-0 caster inputs (its preset `shadowMask`, 3 on every
    /// installed item: a monster's UnitAttachmentComponent item loads as category 4, no instance mask write),
    /// this frame's root-0 rows of the admitted owners and the caster buffers.
    #[cfg(feature = "map-shadow")]
    held_shadow_inputs: std::result::Result<crate::held_casters::HeldInputs, String>,
    #[cfg(feature = "map-shadow")]
    held_roots: Vec<Vec<u8>>,
    #[cfg(feature = "map-shadow")]
    held_casters: crate::held_casters::HeldCasters,
    /// The item's copies drawn with the key-112 colour program, one per owner colour shift, and the
    /// shifts staged this frame.
    #[cfg(feature = "map-shadow")]
    tinted: BTreeMap<u32, crate::map_actor::ModelInstances>,
    #[cfg(feature = "map-shadow")]
    tinted_now: Vec<u32>,
    /// This frame's root-0 rows of the admitted tinted placements (joined into `held_roots`).
    #[cfg(feature = "map-shadow")]
    held_tinted_roots: Vec<Vec<u8>>,
}

/// Reader adapter (a closure over the installed game files) for the asset loaders.
pub struct ReadSource<'a>(pub &'a dyn Fn(&str) -> std::result::Result<Vec<u8>, String>);
impl d2r_assets::source::AssetSource for ReadSource<'_> {
    fn read(&mut self, path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
        let b = (self.0)(path).map_err(d2r_assets::Error)?;
        Ok(d2r_assets::source::AssetBytes::new(path, b))
    }
}

/// Root scale of the entity's `UnitRootComponent` entity per axis (1 when absent).
fn root_scale(entity: &[u8]) -> std::result::Result<[f32; 3], String> {
    let def: Value = serde_json::from_slice(entity).map_err(|e| e.to_string())?;
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        if !comps.iter().any(|c| c["type"] == "UnitRootComponent") {
            continue;
        }
        let Some(t) = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent") else { return Ok([1.0; 3]) };
        let s = ["x", "y", "z"].map(|k| t["scale"][k].as_f64().unwrap_or(1.0) as f32);
        if s.iter().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err(format!("root scale {s:?}"));
        }
        return Ok(s);
    }
    Ok([1.0; 3])
}

type AmbientMeshes = Arc<Vec<Vec<([f32; 3], [f32; 3])>>>;

#[derive(Default)]
struct AmbientPoseCache {
    key: Option<((&'static str, u32), [u32; 16])>,
    meshes: Vec<Option<AmbientMeshes>>,
}

impl AmbientPoseCache {
    fn clear(&mut self) {
        self.key = None;
        self.meshes.clear();
    }

    fn resolve(
        &mut self,
        skinned: Option<(&'static str, u32)>,
        physics_driven: bool,
        world: &[f32; 16],
        skin: Option<&[[f32; 16]]>,
        parts: &[crate::map_actor::PartMesh],
        specs: &[&'static ActorAmbientFxSpec],
        part_indices: &[Vec<usize>],
    ) -> Vec<Option<AmbientMeshes>> {
        let cache_key = (!physics_driven)
            .then_some(skinned)
            .flatten()
            .map(|s| (s, world.map(f32::to_bits)));
        if cache_key.is_some() && self.key == cache_key && self.meshes.len() == specs.len() {
            return self.meshes.clone();
        }
        let mut skin_world: Option<Vec<[f32; 12]>> = None;
        let mut out_list = Vec::with_capacity(specs.len());
        for (si, spec) in specs.iter().enumerate() {
            let posed = if spec.context_model.is_some() {
                skin.map(|skin_mats| {
                    let idxs = part_indices.get(si).map_or(&[][..], Vec::as_slice);
                    if idxs.is_empty() {
                        return Arc::new(Vec::new());
                    }
                    let sw = skin_world.get_or_insert_with(|| crate::map_actor::PartMesh::skin_world(skin_mats, world));
                    let meshes: Vec<Vec<([f32; 3], [f32; 3])>> = idxs
                        .iter()
                        .map(|&pi| {
                            let mut out = Vec::new();
                            parts[pi].posed_with_skin_world(sw, &mut out);
                            out
                        })
                        .collect();
                    Arc::new(meshes)
                })
            } else {
                None
            };
            out_list.push(posed);
        }
        if cache_key.is_some() {
            self.key = cache_key;
            self.meshes = out_list.clone();
        } else {
            self.clear();
        }
        out_list
    }
}

#[derive(Default)]
struct Cow {
    #[cfg(feature = "map-viewer")]
    ghost: ghostly::Instance,
    #[cfg(feature = "map-viewer")]
    mage_wrists: Option<Arc<companions::mage_wrists::Pair>>,
    #[cfg(feature = "map-viewer")]
    fire_golem_fx: Option<Arc<companions::fire_golem_fx::Set>>,
    pick_world: [f32; 16],
    /// Original weapon variant, model and socket transform actually staged for this unit.
    pick_items: Vec<(usize, usize, [f32; 16])>,
    gpu: Option<ActorGpu>,
    donor: Option<String>,
    staged: Option<u32>,
    /// The unit's own root-0 slot when `staged` is the donor's shared frame bank.
    split_root0: Option<u32>,
    /// The kind's tail id of this binding's source bank (None until taken; reset on bind).
    tail: Option<u64>,
    /// (clip, time bits) of the vertices in the buffer: an unchanged pose (corpses) is not skinned again.
    skinned: Option<(&'static str, u32)>,
    /// Model-space bone worlds of the drawn pose for the attachment sockets (reset with `skinned`).
    pose_world: Option<Vec<[f32; 16]>>,
    /// Skin matrices of the drawn pose for the fur palette (reset with `skinned`).
    pose_skin: Option<crate::palette_ahead::Skin>,
    /// The unit's own StandardHair state (fur shells), bound at its first staged frame.
    #[cfg(feature = "map-shadow")]
    hair: Option<crate::map_hair::HairGpu>,
    /// The unit's slice-1 caster inputs (cb0, palettes).
    #[cfg(feature = "map-shadow")]
    caster: Option<crate::map_actor_shadow::unit_casters::Unit>,
    /// The unit's caster admission of its last stage (its held items follow it).
    #[cfg(feature = "map-shadow")]
    admitted: bool,
    /// The colour shift of the unit's last stage (its held items take it, `map_cold::held_cb2`).
    #[cfg(feature = "map-shadow")]
    tint: Option<u32>,
    /// The key-8 draw of the chilled unit (map_cold) and whether it draws this frame.
    cold: Option<crate::map_cold::ColdCow>,
    cold_on: bool,
    /// The unit's original velocity inputs while DLSS SR runs.
    #[cfg(feature = "map-shadow")]
    velocity_slot: crate::map_velocity::InstanceVelocity,
    /// Not staged last frame (outside the view): its velocity inputs start fresh on re-entry.
    view_out: bool,
    /// Bound through the CPU skin path while the key-4 pipeline was still made
    /// on the worker; bound again through key 4 once it is ready.
    awaits_skin4: bool,
    variant_bound: bool,
    /// mesh_layers: the unit's mesh layer state from its clips' timeline events.
    layers: crate::mesh_layers::UnitLayers,
    /// True when the last uploaded GPU pose came from the presentation ragdoll/recoil physics solver.
    physics_driven: bool,
    /// True when the sleeping ragdoll's settled pose has already been uploaded to GPU buffers.
    physics_sleeping_uploaded: bool,
    /// Actor world anchor `[x, y, z]` used when the last ragdoll pose was uploaded to GPU buffers.
    physics_uploaded_world_pos: Option<[f32; 3]>,
    /// Previous frame's GetHit flag so newly entered hit-recovery frames trigger recoil once.
    physics_was_gethit: bool,
    ambient_cache: AmbientPoseCache,
}

/// One drawn kind: its shared actor set and attachments, and its units' per-unit state.
struct KindActors {
    #[cfg(feature = "map-viewer")]
    ghost: ghostly::Kind,
    body_tier: u8,
    dead_pick: std::sync::OnceLock<Option<crate::map_actor::corpse_pick::PickPose>>,
    monstats: String,
    entity: String,
    /// The last request of the kind by a unit ([`release`]).
    used: release::LastUse,
    set: Arc<ActorSet>,
    scale: [f32; 3],
    views: Option<Vec<(String, wgpu::TextureView)>>,
    cows: HashMap<UnitId, Cow>,
    drawn_last_frame: usize,
    skipped_no_donor: u64,
    dropped: u64,
    footprint_hd: Option<f32>,
    /// Half extent of the unit box tested against the view (map_view).
    view_h: f32,
    /// The classic cursor hit boxes of the kind ([`hover_box`]).
    hover: hover_box::HoverBox,
    /// Installed monstats2 `pixHeight` of the kind, the classic name lift above the pivot in classic
    /// pixels ([`external_bounds`] name anchors); None when the cell is empty or zero.
    name_lift: Option<f32>,
    /// Uniform nonzero material scalar block (PS b4 / root 18, EmissiveIntensity) for this kind, when
    /// every visible non-hair material group shares the same block (e.g. chargeboltsentry EmissiveIntensity 100).
    emissive_block: Option<[u32; 4]>,
    /// mesh_layers: the kind's timeline layer events and mesh layers (selectable sets with events only).
    layers: Option<Arc<crate::mesh_layers::KindLayers>>,
    /// Loaded attachments (every variant of the slots when seeded, else the forced cow weapon).
    weapons: Vec<Weapon>,
    /// Class default attachments per slot from installed `monstats2.txt` intersected with `weapons`.
    default_attachments: DefaultAttachments,
    /// true: each unit draws its own RH / SH components; false: every cow draws `weapons[0]` (D2R_COW_WEAPON).
    weapon_seeded: bool,
    weapon_note: String,
    /// Precomputed ambient actor effect specs matching `entity` (never changes after load).
    ambient_specs: Vec<&'static ActorAmbientFxSpec>,
    ambient_part_indices: Vec<Vec<usize>>,
    ambient_bone_indices: Vec<Option<usize>>,
    /// Staged units whose RH / SH code had no loaded attachment, and units whose code is a WITHHELD attachment.
    weapon_unmatched: u64,
    attachment_withheld: u64,
    /// Banks per unit: the body and the largest attachment of each slot.
    banks_per_unit: u32,
    /// The part variant of the body ([`body_variant`]).
    body_variant: String,
    /// The palette check ([`variant_identity`]).
    palette: KindPalette,
    /// Fur programs, prepared once from the installed hair containers (shared by every unit of the kind).
    #[cfg(feature = "map-shadow")]
    hair_programs: Option<crate::map_hair::ActorHairPrograms>,
    /// The fur bank root sets by donor key (kept while a bound fur uses them).
    #[cfg(feature = "map-shadow")]
    fur_roots: Vec<(String, crate::map_hair::FurRoots)>,
    /// The kind's slice-1 caster geometry (one copy for every unit).
    #[cfg(feature = "map-shadow")]
    casters: crate::map_actor_shadow::unit_casters::Kind,
    /// The distinct source tails of the bound units (shared_bank::Tails).
    tails: crate::shared_bank::Tails,
    /// Velocity programs and meshes shared by every unit of the kind (one copy).
    #[cfg(feature = "map-shadow")]
    velocity_slot: crate::map_velocity::SetVelocity,
    /// Why the fur is not drawn (prepare/bind failure, no host owner, or D2R_COW_FUR=0); empty = drawn.
    hair_note: String,
    hair_binds: u64,
    hair_bind_ms: f64,
    hair_drawn_last_frame: usize,
    /// Each staged unit's draw state of the last stage.
    states: Vec<(UnitId, DrawState)>,
    /// First binds of the last stage (a new unit or a donor change: bind state + skinned buffer) and
    /// whether the kind's texture set was uploaded in it (its first drawn unit).
    binds: usize,
    first_upload: bool,
    /// True once `gpuskin::skips_cpu_skin(&self.set)` has been observed, skipping per-frame `warm_kinds` probes.
    #[cfg(feature = "map-shadow")]
    skin4_warmed: bool,
    /// The entity's installed state machine (states and transition `crossfadeSeconds`) for the mode
    /// crossfades of external units; None when it did not read (the units cut, as before).
    graph: Option<crate::map_actor::StateGraph>,
}

/// loadperf Report 82: share one `Frame` donor bank, one `Tails`, one source-bank scratch
/// buffer, and hoisted `fades`/`highlighted` across ALL active kinds in `Cows::stage_world`
/// (eliminating N× redundant 43 KiB donor bank builds for multi-kind town NPCs in Lut Gholein & Kurast
/// Docks, plus stack `unit_root0_into` and skipping duplicate `standard_guards`).
/// Off: `D2R_COW_SHARED_CROSS=0`.
pub const COW_SHARED_CROSS_ENV: &str = "D2R_COW_SHARED_CROSS";

pub fn cow_shared_cross_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(COW_SHARED_CROSS_ENV).map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 86: fast `Cows::stage_world` bookkeeping — O(1) kind lookup, skip
/// redundant `classes`/`states`/`with_units` registry lock when no local registry units exist
/// on non-report frames, and cache `DRAW_LINE_ENV`/`D2R_HAIR_WEIGHTED` env vars.
/// Off: `D2R_COW_STAGE_FAST=0`.
pub const COW_STAGE_FAST_ENV: &str = "D2R_COW_STAGE_FAST";

pub fn cow_stage_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(COW_STAGE_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Per-unit staging input collected once per frame before dispatching to each kind.
#[derive(Clone)]
struct StagedUnit {
    id: UnitId,
    pos: [f32; 3],
    facing: f32,
    mode: UnitMode,
    clip_t: f32,
    hd: Option<String>,
    rh: Option<String>,
    lh: Option<String>,
    sh: Option<String>,
    ghost_mode: Option<u8>,
    state_flags: u8,
    color_shift: Option<u32>,
}

/// Resolved kind reference for a unit in one frame's snapshot.
enum KindRef {
    Loaded(usize),
    Unloaded(String),
}

/// Staged unit bank without allocating a per-unit heap `Vec<u8>` on the shared-bank root-0 path.
enum StagedBank {
    Full(Vec<u8>),
    Shared { root0: [u8; crate::shared_bank::ROOT], bank_offset: u32 },
}

impl StagedBank {
    fn stage(&self, ring: &mut BankRing) -> Result<(u32, Option<u32>)> {
        match self {
            Self::Full(b) => Ok((ring.stage(b)?, None)),
            Self::Shared { root0, bank_offset } => Ok((*bank_offset, Some(ring.stage_root(root0)?))),
        }
    }
}

fn weapon_drawn_counts<'a>(weapons: impl IntoIterator<Item = (&'a str, &'a str, u64)>) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for (part, variant, count) in weapons {
        if count > 0 {
            *out.entry(format!("{part} {variant}")).or_default() += count;
        }
    }
    out
}

/// The drawn monsters (scene hook: `stage` after the player, `record` after the player record).
pub struct Cows {
    #[cfg(feature = "map-viewer")]
    ghost_targets: Option<Arc<crate::map_ghostly::Targets>>,
    #[cfg(feature = "map-viewer")]
    ranked_bodies: Vec<ranked_bodies::Loader>,
    kinds: Vec<KindActors>,
    /// O(1) lookup of base-tier (`body_tier == 0`) kinds by monstats name; kept in sync by `push_kind`.
    base_kind_index: HashMap<String, usize>,
    /// Reused per-kind staging buckets across frames to avoid per-frame bucket allocations.
    stage_buckets: Vec<Vec<StagedUnit>>,
    shared_tails: crate::shared_bank::Tails,
    sb_scratch: Vec<u8>,
    external_body_probe: external_body::Probe,
    /// Per-unit appearance masks of the selectable kinds ([`appearance`]).
    appearance: appearance::Bodies,
    /// Kinds that were asked for and not loaded: (monstats, why).
    pub withheld: Vec<(String, String)>,
    pub drawn_last_frame: usize,
    pub skipped_ring_full: u64,
    pub skipped_no_donor: u64,
    pub dropped: u64,
    /// Own bank ring of every kind (created at the first stage; every bound unit's bind group refers to its buffer).
    ring: Option<BankRing>,
    ring_windows: u32,
    pub body_inventory: Option<FrameInventory>,
    frame: u64,
    pub hair_drawn_last_frame: usize,
    /// Shared OIT pair of the fur weighted pass of every kind ([`COW_FUR_WEIGHTED_RULE`]).
    #[cfg(feature = "map-particles")]
    fur_weighted: Option<crate::map_hair_weighted::WeightedTargets>,
    /// Why the weighted fur pass is not drawn (off switch, withheld pipeline, no AO); empty = drawn.
    fur_weighted_note: String,
    fur_weighted_reported: bool,
    pub fur_weighted_cows_last_frame: usize,
    pub fur_weighted_draws_last_frame: usize,
    /// The cold state colour shift (map_cold), shared by every kind.
    cold: crate::map_cold::ColdBodies,
    /// This frame's preskin jobs of every kind posted by [`Self::post`], joined by `stage`.
    posted: Option<crate::preskin::PostedSkin<UnitId>>,
    /// The staging belt of the per-cow buffer writes of every kind.
    belt: Option<crate::upload::Belt>,
    /// Set by a host that submits the stage's upload copies itself (the viewer's segment
    /// frame encoder): the copy encoder waits in `upload_pending` for [`Self::take_upload`], and the host calls
    /// [`Self::recall_upload`] after the frame's submit. False (other hosts): finished and submitted in `stage`.
    pub upload_push: bool,
    upload_pending: Option<wgpu::CommandEncoder>,
    /// hitch HOOK (crowd cut 8) INVARIANT: an encoder taken by the host ([`Self::take_upload`]) MUST be submitted
    /// before the next stage; the host confirms the submit with [`Self::recall_upload`]. The stage skips writes whose
    /// bytes did not change (corpse vertices, body root16, fur constants / palettes / donor roots), so a dropped copy
    /// encoder would leave those buffers stale for good. True = taken and not yet confirmed: the next stage then rebinds
    /// every unit (fresh buffers, full writes) instead of trusting the skipped-write trackers.
    upload_taken: bool,
    /// The last stage's draw count of every registry unit ([`DrawCount`]) and the time of the last
    /// console line.
    pub count: DrawCount,
    count_line_at: Option<std::time::Instant>,
    /// Stages slower than [`SLOW_STAGE_MS`] printed so far (at most [`SLOW_STAGE_LINES`]).
    slow_lines: u32,
    /// This frame's view (set by [`Self::set_view`] before `post`) and the units
    /// not staged last frame because their box was outside it.
    view: Option<view::View>,
    pub view_skipped: usize,
    /// Living units held for their first draw after the last stage, and that stage's new binds,
    /// deferred new units and new-bind ms.
    pub held_count: usize,
    pub binds_last: (usize, usize, f64),
    /// Since the last counter line: new binds, most new units deferred in one stage, most new-bind ms in one stage.
    binds_second: (usize, usize, f64),
    /// Unlisted kinds loaded on worker threads ([`on_demand`]); None until enabled.
    on_demand: Option<on_demand::OnDemand>,
    /// item 6: the hirelings' equipped item loads ([`held_item`]).
    held_items: held_item::Held,
    /// Which areas need which kinds ([`release`]).
    areas: release::Areas,
}

/// Body masks are indexed by colour mesh, whereas shadow and velocity receive
/// only admitted casters followed by the separate list of hair meshes.
#[cfg(feature = "map-shadow")]
fn unit_caster_hidden(mi: usize, draw_meshes: &[usize], mask: Option<&appearance::Mask>) -> bool {
    let Some(mask) = mask else { return false };
    if let Some(&draw) = draw_meshes.get(mi) {
        mask.draws.iter().any(|&(mesh, _)| mesh == draw)
    } else {
        mask.hair.get(mi - draw_meshes.len()).copied().unwrap_or(false)
    }
}

/// A monster stage at least this long prints
/// one line with its first binds and first texture uploads (AUTHORED threshold, diagnostics only).
pub const SLOW_STAGE_MS: f64 = 50.0;
pub const SLOW_STAGE_LINES: u32 = 64;

/// Why a registry unit has (or has no) draw data this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawState {
    /// Staged into the ring: drawn this frame.
    Ready,
    /// Pending: no bank ring window left this frame (living units are admitted first, [`admit`]).
    RingFull,
    /// Pending: no loaded terrain window under the unit (its donor), the unit binds when one is resident.
    NoDonor,
    /// Pending: the pose / bind / stage failed this frame (printed with the reason, first 8).
    Error,
    /// Pending: the kind's fur is still loading off the frame thread (hitch `fur_ready`); drawn when ready.
    FurLoading,
    /// Never drawn: the unit's kind has no loaded actor set (WITHHELD kind or a kind outside the renderer).
    KindNotLoaded,
    /// Pending: a new unit waiting for the frame's new-unit bind budget ([`NewBinds`], spread).
    BindBudget,
    /// Not drawn by its own clip: a Druid summon's skill1 visibility events hide render layer 1 (druid s1-objfx).
    S1Hidden,
    /// Not staged this frame because its box is outside the view (perf item 3a). The kind is
    /// loaded; the unit is staged again when it meets the view. Before this state such a unit had no state and the
    /// draw line named it `KindNotLoaded`.
    OutsideView,
    /// Not staged because the server state `invis` is on (`EXT_STATE_INVIS`): the classic world draw
    /// skips an invisible monster entirely ([`crate::map_external_units::invis_body_on`]).
    Invisible,
}
impl DrawState {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::RingFull => "pending: monster bank ring full this frame",
            Self::NoDonor => "pending: no resident terrain window under the unit",
            Self::Error => "pending: pose / bind failed this frame",
            Self::FurLoading => "pending: fur loading off the frame thread (hitch)",
            Self::KindNotLoaded => "kind not loaded (no actor set)",
            Self::BindBudget => "pending: new-unit bind budget of this frame spent (spread)",
            Self::S1Hidden => "hidden by its skill1 mesh-layer visibility events (s1-objfx)",
            Self::OutsideView => "outside the view (not staged)",
            Self::Invisible => "hidden: server state invis (pf)",
        }
    }
    /// A living unit in this state is held out of the simulation (no think, move or attack, no hit
    /// target) until drawn: the frame-side waits that end by themselves (budget, fur load, ring). A unit without a
    /// resident terrain window or with a failed bind is not held (it could be held for ever); the counter names it.
    pub fn holds(self) -> bool {
        matches!(self, Self::BindBudget | Self::FurLoading | Self::RingFull)
    }
}

/// Per-stage bind spread (about 5.5 ms frame-thread CPU per new unit, 64 units in one
/// frame 315-463 ms): the frame thread time new units may spend on their first bind (unit bind state, first pose
/// when not posted, fur bind) in one monster stage. At least one new unit binds per stage; the rest wait (held,
/// [`DrawState::BindBudget`]) and bind in the next stages. AUTHORED 8 ms (half of a 60 Hz frame).
/// `D2R_MONSTER_BIND_MS=<ms>` overrides, `0` = no budget (every new unit binds in its first stage).
pub const NEW_BIND_MS: f64 = 8.0;

/// One stage's new-unit bind budget over every kind.
#[derive(Clone, Debug, Default)]
pub struct NewBinds {
    /// Budget in ms; 0 = unlimited.
    pub budget_ms: f64,
    pub spent_ms: f64,
    pub binds: usize,
    pub deferred: usize,
}
impl NewBinds {
    pub fn new(budget_ms: f64) -> Self {
        Self { budget_ms: budget_ms.max(0.0), ..Self::default() }
    }
    /// The budget of `D2R_MONSTER_BIND_MS` (default [`NEW_BIND_MS`]).
    pub fn budget_from_env() -> f64 {
        static MS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
        *MS.get_or_init(|| std::env::var("D2R_MONSTER_BIND_MS").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(NEW_BIND_MS))
    }
    /// May one more new unit bind in this stage? The first always may.
    pub fn allow(&self) -> bool {
        self.budget_ms <= 0.0 || self.binds == 0 || self.spent_ms < self.budget_ms
    }
    pub fn charge(&mut self, ms: f64) {
        self.binds += 1;
        self.spent_ms += ms;
    }
}

/// The widening of a unit's view box (its half extent) within which a unit not bound yet is staged ahead
/// of the view (AUTHORED lead: about 24 subtiles at a 6-subtile half extent, 2 s of a running pack).
pub const PREBIND_SCALE: f32 = 4.0;

/// True unless `D2R_MONSTER_PREBIND=0` (then a unit binds on its first frame in the view, as before).
fn prebind_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_MONSTER_PREBIND").is_none_or(|v| v != "0"))
}

/// Whether a unit is staged this frame: in the view, or not bound yet and near it (zip 6 pop-in: a unit
/// announced off screen bound on its first frame in the view, behind the frame's new-unit budget).
/// The ring admission counts only the units the view stages (`D2R_ADMIT_VIEW=0`: every unit).
fn admit_view_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ADMIT_VIEW").map_or(true, |v| v.trim() != "0"))
}

fn staged_view(seen: bool, bound: bool, near: impl FnOnce() -> bool) -> bool {
    seen || (!bound && near())
}

/// True unless `D2R_MONSTER_DRAW_HOLD=0` (then units act before they are drawn, as before).
pub fn draw_hold_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_DRAW_HOLD").map_or(true, |v| v.trim() != "0"))
}

/// The living units of one stage's states that the simulation holds ([`DrawState::holds`]).
pub fn held_units(classes: &[(UnitId, String, DrawClass)], states: &HashMap<UnitId, DrawState>) -> Vec<UnitId> {
    classes.iter().filter(|(id, _, c)| *c == DrawClass::Living && states.get(id).is_some_and(|s| s.holds())).map(|(id, ..)| *id).collect()
}

/// Draw class of a unit: living first, then dying, then corpses (the ring admission order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DrawClass {
    Living,
    Dying,
    Corpse,
}
impl DrawClass {
    pub fn of(mode: UnitMode) -> Self {
        match mode {
            UnitMode::Death => Self::Dying,
            UnitMode::Dead => Self::Corpse,
            _ => Self::Living,
        }
    }
}

/// The ring admission of one frame. `units`: (id, class, banks the unit can stage) in registry order;
/// `windows`: ring windows per frame. Every living unit is admitted before any dying unit, every dying unit before
/// any corpse (registry order inside a class); a unit whose banks no longer fit is refused (HOST POLICY: a full ring
/// hides corpses first, never a living unit while a corpse holds windows). Returns the refused ids.
pub fn admit(units: &[(UnitId, DrawClass, u32)], windows: u32) -> std::collections::HashSet<UnitId> {
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|i| (units[*i].1, *i));
    let mut used = 0u32;
    let mut refused = std::collections::HashSet::new();
    for i in order {
        let (id, _, banks) = units[i];
        if used + banks <= windows {
            used += banks;
        } else {
            refused.insert(id);
        }
    }
    refused
}

/// One kind's row of the draw count: living / submitted to the draw path / ready (staged), and the
/// dying units and corpses (all / ready).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawRow {
    pub monstats: String,
    pub living: usize,
    pub submitted: usize,
    pub ready: usize,
    pub dying: (usize, usize),
    pub corpses: (usize, usize),
}

/// The draw count of one stage: every registry unit is in exactly one row and, when not ready, in
/// `undrawn` with its [`DrawState`] (the invariant "living in sim = drawn or pending with a reason").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawCount {
    pub rows: Vec<DrawRow>,
    pub undrawn: Vec<(UnitId, String, DrawClass, DrawState)>,
    pub windows_used: u32,
    pub windows: u32,
}
impl DrawCount {
    /// Build from the registry units (id, monstats, class) and the stage states (a unit with no state was not
    /// submitted: its kind is not loaded).
    pub fn build(units: &[(UnitId, String, DrawClass)], states: &HashMap<UnitId, DrawState>, windows_used: u32, windows: u32) -> Self {
        let mut rows: BTreeMap<String, DrawRow> = BTreeMap::new();
        let mut undrawn = vec![];
        for (id, m, class) in units {
            let r = rows.entry(m.clone()).or_insert_with(|| DrawRow { monstats: m.clone(), ..Default::default() });
            let st = states.get(id).copied().unwrap_or(DrawState::KindNotLoaded);
            let ready = st == DrawState::Ready;
            match class {
                DrawClass::Living => {
                    r.living += 1;
                    if st != DrawState::KindNotLoaded {
                        r.submitted += 1;
                    }
                    if ready {
                        r.ready += 1;
                    }
                }
                DrawClass::Dying => {
                    r.dying.0 += 1;
                    r.dying.1 += ready as usize;
                }
                DrawClass::Corpse => {
                    r.corpses.0 += 1;
                    r.corpses.1 += ready as usize;
                }
            }
            if !ready {
                undrawn.push((*id, m.clone(), *class, st));
            }
        }
        undrawn.sort_by_key(|u| (u.2, u.0));
        Self { rows: rows.into_values().collect(), undrawn, windows_used, windows }
    }
    /// Living units without draw data this frame.
    pub fn living_undrawn(&self) -> usize {
        self.undrawn.iter().filter(|u| u.2 == DrawClass::Living).count()
    }
    /// The units not staged because they are outside the view (every class).
    pub fn outside_view(&self) -> usize {
        self.undrawn.iter().filter(|u| u.3 == DrawState::OutsideView).count()
    }
    /// The console line (`906 monster draw ...`).
    pub fn line(&self) -> String {
        let rows: Vec<String> = self
            .rows
            .iter()
            .map(|r| {
                let mut s = format!("{} {}/{}/{}", r.monstats, r.living, r.submitted, r.ready);
                if r.dying.0 > 0 {
                    s += &format!(" dying {}/{}", r.dying.0, r.dying.1);
                }
                if r.corpses.0 > 0 {
                    s += &format!(" corpses {}/{}", r.corpses.0, r.corpses.1);
                }
                s
            })
            .collect();
        let mut s = format!(
            "906 monster draw living/submitted/ready per kind: {}; ring {}/{} windows; living not drawn {}",
            rows.join(", "),
            self.windows_used,
            self.windows,
            self.living_undrawn()
        );
        const NAMED: usize = 12;
        // A unit outside the view is counted, not named (it is loaded and not an error)
        let outside = self.outside_view();
        if outside > 0 {
            s += &format!(" ({outside} of all classes outside the view, not staged)");
        }
        let inside: Vec<_> = self.undrawn.iter().filter(|u| u.3 != DrawState::OutsideView).collect();
        if !inside.is_empty() {
            let named: Vec<String> = inside.iter().take(NAMED).map(|(id, m, c, st)| format!("unit {id} {m} {c:?} ({})", st.reason())).collect();
            s += &format!("; not drawn: {}", named.join(", "));
            if inside.len() > NAMED {
                s += &format!(" and {} more", inside.len() - NAMED);
            }
        }
        s
    }
}

/// The draw count line once per second while monsters exist; `D2R_MONSTER_DRAW_LINE=0` off.
pub const DRAW_LINE_ENV: &str = "D2R_MONSTER_DRAW_LINE";

enum KindPrepareError {
    // The animation bundle was decoded, but its clips cannot present this kind.
    MissingClips(String),
    Failed(String),
}

fn is_missing_asset_error(e: &str) -> bool {
    e.contains("not in the game storage")
        || e.contains("NotFound")
        || e.contains("missing from the offline mirror")
        || e.contains("absent from every root")
}

fn rest_pose_neutral_clips() -> Vec<(String, d2r_animation::Animation)> {
    vec![("neutral".into(), d2r_animation::Animation {
        name: "neutral".into(),
        duration: 1.0,
        time_step: 1.0 / 30.0,
        tracks: vec![],
    })]
}

fn enemy_rest_pose_fallback(
    read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>,
    entity: &[u8],
    body_variant: &str,
    bundle_err: &str,
) -> Option<Vec<(String, d2r_animation::Animation)>> {
    if !is_missing_asset_error(bundle_err) {
        return None;
    }
    let def = d2r_assets::actor::read_actor_definition(entity, body_variant)
        .or_else(|_| d2r_assets::actor::read_actor_definition_where(entity, &|_, _| true))
        .ok()?;
    if def.models.is_empty() || read(&def.skeleton).is_err() {
        return None;
    }
    let has_model = def.models.iter().any(|m| {
        d2r_assets::actor::diagnostic_lod_path(&m.logical_filename, 0)
            .ok()
            .is_some_and(|p| read(&p).is_ok())
            || read(&m.logical_filename).is_ok()
    });
    has_model.then(rest_pose_neutral_clips)
}

impl From<String> for KindPrepareError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl KindPrepareError {
    fn into_reason(self) -> String {
        match self {
            Self::MissingClips(reason) | Self::Failed(reason) => reason,
        }
    }
}

impl KindActors {
    /// Load one kind once; returns the renderer and the kind with the installed clip durations.
    fn load(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, kind: UnitKind) -> std::result::Result<(Self, UnitKind), String> {
        Self::load_tier(read, kind, 0)
    }

    fn load_tier(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, kind: UnitKind, body_tier: u8) -> std::result::Result<(Self, UnitKind), String> {
        Self::load_tier_body(read, kind, body_tier, false)
    }

    /// [`Self::load_tier`]; `selectable` loads the kind's selectable set (every declared body
    /// variant, per-unit masks: [`appearance::load_selectable_set`]) and never a companion set.
    fn load_tier_body(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, kind: UnitKind, body_tier: u8, selectable: bool) -> std::result::Result<(Self, UnitKind), String> {
        let entity_path = entity_path(&kind.hd_dir);
        Self::load_tier_body_at(read, kind, body_tier, selectable, entity_path)
            .map_err(KindPrepareError::into_reason)
    }

    fn load_tier_body_at(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, mut kind: UnitKind, body_tier: u8, selectable: bool, entity_path: String) -> std::result::Result<(Self, UnitKind), KindPrepareError> {
        let entity = strip_valkyrie_vfx_shell(&kind.monstats, read(&entity_path)?);
        ambient_fx::register_entity(&entity_path, &entity);
        let scale = root_scale(&entity)?;
        let enabled = crate::map_cold::variant_enabled(std::env::var("D2R_VARIANT_COLOR").ok().as_deref());
        let palette = KindPalette::load(&entity, read, kind.trans_lvl, enabled)?;
        // kinds: every clip of the non-attack modes must exist (a kind without one is WITHHELD); at least one
        // attack clip must exist. An attack without its HD clip is not used (UnitKind::attack_modes after load).
        #[cfg(feature = "map-viewer")]
        let companion = !selectable && (body_tier != 0 || {
            let roster = companions::ROSTER.lock().unwrap_or_else(|e| e.into_inner());
            roster.specs.iter().any(|s| s.monster == kind.monstats)
                || kind.monstats == companions::barriers::ACTOR
                    && roster.kinds().iter().any(|registered| registered.monstats == kind.monstats)
        }); // A selectable set is not a companion body
        #[cfg(not(feature = "map-viewer"))]
        let companion = false;
        let companion_set = if companion {
            #[cfg(feature = "map-viewer")]
            { Some(companions::load_actor_tier(read,&mut kind,&entity,&entity_path,body_tier)?) }
            #[cfg(not(feature = "map-viewer"))]
            { None::<(ActorSet,Vec<String>)> }
        } else { None };
        let body_variant = body_variant(&kind);
        let npc = entity_path.starts_with("data/hd/character/npc/");
        let hireling_modes = if selectable {
            // The on-demand worker starts from a blank kind. Read this actor's installed row here.
            npc_animation::hireling_modes(&kind.monstats, &entity_path, || installed_kind_mode_info(read, &kind.monstats))?
        } else {
            None
        };
        let mut state_clips = if npc || hireling_modes.is_some() {
            let definition = d2r_assets::actor::read_actor_definition(&entity, &body_variant)
                .map_err(|e| format!("{entity_path}: {e}"))?;
            let clips = if let Some((stance, flags)) = hireling_modes {
                npc_animation::load_hireling(read, &kind.monstats, &definition.state_machine, stance, flags)?
            } else {
                // Stationary NPCs
                // (`tyrael2`, `tyrael3`, `malachai`/Hadriel, `act2vendor1/2`, `izualghost`) have `monstats2.txt`
                // `mWL = 0` and ship no `walk` clip. Require `walk` only when `mWL` is set (or table unavailable).
                let mode_flags = kind_mode_flags(read, &kind.monstats);
                let walk_required = !flag_unset(mode_flags, "walk");
                match npc_animation::load_with_flags(read, &definition.state_machine, walk_required) {
                    Ok(clips) => clips,
                    // Static rest-pose NPCs (e.g. `ancientstatue1..3`) have valid skeleton + models and no animation archive.
                    Err(e) if is_missing_asset_error(&e) && read(&definition.skeleton).is_ok() => rest_pose_neutral_clips(),
                    Err(e) => return Err(e.into()),
                }
            };
            Some(clips)
        } else {
            None
        };
        // Clips chosen by mode name (the convention bundle, or the modes the state machine binds): not a fixed state-clip set.
        let mut bound_by_state = false;
        let mut names = if let Some(clips) = &state_clips {
            clips.iter().map(|(name, _)| name.clone()).collect()
        } else if let Some((_, names)) = &companion_set {
            names.clone()
        } else {
            let bundle = kind_bundle(&entity, &body_variant, &kind.hd_dir);
            let convention = clip_names_for_entity(read, &entity, &body_variant, &kind.hd_dir).or_else(|_| {
                clip_names_at(read, &bundle).map(|names| state_bindings::Convention { bundle, names })
            });
            // A state machine that binds a mode to another clip than the convention's wins (stand-in fill machines).
            let stance = installed_kind_mode_info(read, &kind.monstats).and_then(|(_, base_w)| base_w);
            let sm_path = state_bindings::state_machine_path(&entity, &body_variant);
            let bound = sm_path
                .as_deref()
                .map(|sm| state_bindings::load(read, sm, stance.as_deref(), convention.as_ref().ok()))
                .transpose()
                .map(Option::flatten);
            match (bound, convention) {
                (Ok(Some(bound)), _) => {
                    println!("state bindings {}: modes {:?} bound through {}", kind.monstats, bound.remapped, sm_path.as_deref().unwrap_or_default());
                    let loaded_names = bound.clips.iter().map(|(n, _)| n.clone()).collect();
                    state_clips = Some(bound.clips);
                    bound_by_state = true;
                    loaded_names
                }
                (_, Ok(convention)) => convention.names,
                // enemy actors without a local `combined.animations`: try cross-archive state machine
                // (e.g. `baalcrabstairs`), then a static rest-pose clip when skeleton and mesh exist.
                (bound_res, Err(bundle_err)) => {
                    let recovered = if selectable {
                        npc_animation::load_enemy_state_machine(
                            read,
                            sm_path.as_deref().unwrap_or_default(),
                            stance.as_deref(),
                        )
                        .ok()
                    } else {
                        None
                    }
                    .or_else(|| enemy_rest_pose_fallback(read, &entity, &body_variant, &bundle_err));
                    if let Some(clips) = recovered {
                        let loaded_names = clips.iter().map(|(n, _)| n.clone()).collect();
                        state_clips = Some(clips);
                        loaded_names
                    } else if let Err(bound_err) = bound_res {
                        return Err(format!("{bundle_err}; state bindings: {bound_err}").into());
                    } else {
                        return Err(bundle_err.into());
                    }
                }
            }
        };
        // Combat/summon actors whose `combined.animations` uses player-skeleton stance
        // prefixes (`colbarbwhirl`/`colbarbfrenzy`/`colbarbthrow` = the 3 Arreat Summit Ancients, plus `valkyrie`,
        // `dopplezon`, `shadowwarrior`, `shadowmaster`) lack plain `"neutral"` — load via their installed state machine.
        if state_clips.is_none() && !companion && !names.iter().any(|n| n == "neutral") {
            if let Ok(definition) = d2r_assets::actor::read_actor_definition(&entity, &body_variant) {
                let base_w = installed_kind_mode_info(read, &kind.monstats).and_then(|(_, bw)| bw);
                if let Ok(clips) = npc_animation::load_enemy_with_stance_fallback(read, &definition.state_machine, &definition.skeleton, &kind.monstats, base_w.as_deref()) {
                    names = clips.iter().map(|(name, _)| name.clone()).collect();
                    state_clips = Some(clips);
                }
            }
        }
        let mode_flags = ((state_clips.is_none() || bound_by_state) && (!companion || selectable))
            .then(|| kind_mode_flags(read, &kind.monstats))
            .flatten(); // The kind's monstats2 mode flags; a non-attack clip is needed only when its mode flag is set (module fn notes)
        if (state_clips.is_none() || bound_by_state) && !companion {
            // A missile attack (monstats MissA1 / MissA2, path Seam B) counts too. Blood Raven's and
            // Coldcrow's (cr_archer1) only attack is A1 with a missile (raven1 / cr_arrow1, INSTALLED), so without it their
            // kinds fail the load check below.
            let mode_info = if kindload_on() { installed_kind_mode_info(read, &kind.monstats) } else { None };
            let mode_flags = mode_info.as_ref().map(|(f, _)| *f).or(mode_flags);
            let missile_attacks = [UnitMode::Attack1, UnitMode::Attack2].into_iter().zip(&kind.missiles).filter(|(_, m)| !m.is_empty()).map(|(a, _)| a);
            let mut attacks: Vec<&str> = kind.attack_modes().into_iter().chain(missile_attacks).map(|m| m.clip()).filter(|c| names.iter().any(|n| n == c)).collect();
            if attacks.is_empty() {
                attacks = skill_attacks(mode_flags, &names);
            }
            // Caster/spawner/suicide kinds (`doomknight3` Oblivion Knights, `suicideminion1..10`,
            // `crownest1..4`) have no `attack1`/`attack2` clip because their offensive modes are `skill1..4`/`cast`/`sequence`.
            if attacks.is_empty() {
                attacks.extend(
                    ["skill1", "skill2", "skill3", "skill4", "cast", "sequence"]
                        .into_iter()
                        .filter(|c| names.iter().any(|n| n == c)),
                );
            }
            // move (Druid spirits: oaksage / heartofwolverine / spiritofbarbs) + drharro (Batch 13:
            // non-attacking idle/prop monsters like `compellingorb`, `injuredbarb1..3`, passive `cow`, barricades):
            // monstats2 has `mA1=0, mA2=0`. Allow kinds whose installed monstats2 flags declare no attack modes.
            let passive_kind = flag_unset(mode_flags, "attack1") && flag_unset(mode_flags, "attack2");
            let mut clip_err: Option<String> = None;
            if attacks.is_empty() && !passive_kind {
                clip_err = Some(format!(
                    "{entity_path}: no clip of its attack modes {:?} (clips {names:?})",
                    kind.attack_modes(),
                ));
            } else {
                // `run` is optional (UnitMode::Run plays walk without it).
                // `knockback` is not needed by a kind that never enters KB.
                // `dead` is optional when `death` is present (`baalthrone` teleports away without a corpse).
                // Stationary/spawner/egg kinds (`maggotegg6`/`maggotegg1`, `demonhole`/`evilhole1`,
                // `demonspawner`/`minionspawner1`) ship no `walk` and/or `knockback`; `suicideminion9` ships no `gethit`
                // or `knockback`; ally `act5barb2` ships no `death`. Admit whenever CASC carries `neutral` + active modes.
                let no_kb = crate::andariel::never_knocked_back(&kind.monstats);
                let has_death = names.iter().any(|n| n == "death");
                let has_neutral = names.iter().any(|n| n == "neutral");
                let stationary = kind.velocity <= 0.0 || (has_neutral && has_death && !attacks.is_empty() && !names.iter().any(|n| n == "walk"));
                let no_death_ally = !has_death && has_neutral && names.iter().any(|n| n == "walk") && !attacks.is_empty();
                let needed: Vec<&str> = COW_CLIPS.iter().copied().filter(|c| {
                    !OPTIONAL_CLIPS.contains(c)
                        && (!c.starts_with("attack") || attacks.contains(c))
                        && !(*c == "knockback" && (no_kb || (has_neutral && has_death)))
                        && !(*c == "dead" && (has_death || no_death_ally))
                        && !(*c == "death" && no_death_ally)
                        && !(*c == "walk" && stationary)
                        && !(*c == "gethit" && has_neutral && has_death)
                        && !(!c.starts_with("attack") && flag_unset(mode_flags, c))
                }).collect();
                if let Some(missing) = needed.iter().find(|c| !names.iter().any(|n| n == *c)) {
                    clip_err = Some(format!("{entity_path}: no clip {missing} (clips {names:?})"));
                }
            }
            if let Some(err) = clip_err {
                // enemy actors sharing a player skeleton (e.g. `colbarbfrenzy`, `colbarbthrow`, `colbarbwhirl`)
                // bind stance-prefixed clips (`2hs_neutral`, `1hs_attack1`, etc.) through their state machine.
                let mut recovered = false;
                if selectable {
                    let stance = mode_info.as_ref().and_then(|(_, b)| b.as_deref());
                    if let Ok(def) = d2r_assets::actor::read_actor_definition(&entity, &body_variant) {
                        if let Ok(clips) = npc_animation::load_enemy_state_machine(read, &def.state_machine, stance) {
                            names = clips.iter().map(|(n, _)| n.clone()).collect();
                            state_clips = Some(clips);
                            recovered = true;
                        }
                    }
                }
                if !recovered {
                    return Err(KindPrepareError::MissingClips(err));
                }
            }
        }
        let mut clips: Vec<&str> = COW_CLIPS.iter().copied().filter(|c| names.iter().any(|n| n == c)).collect();
        let jab = UnitMode::HirelingJab.clip();
        if kind.monstats == "act2hire" && state_clips.is_some() && names.iter().any(|name| name == jab) {
            clips.push(jab);
        }
        let block = UnitMode::Block.clip();
        let selectable_block = selectable_wants_mode(selectable && (state_clips.is_none() || bound_by_state), mode_flags, 6)
            && !matches!(kind.monstats.as_str(), "diablo" | "diabloclone" | "uberdiablo");
        if (kind.block_mode || selectable_block) && names.iter().any(|name| name == block) {
            clips.push(block);
        }
        // fallens21160 (M1) + (ZIP 33 Fallen bump-fall): load the approved Fallen `skill2` clip for a kind
        // with monstats2 mS2, including connected `selectable` kinds that start from `UnitKind::blank`.
        let skill2 = UnitMode::Skill2.clip();
        if (kind.skill2_mode || selectable_wants_mode(selectable && (state_clips.is_none() || bound_by_state), mode_flags, 9))
            && names.iter().any(|name| name == skill2)
        {
            clips.push(skill2);
        }
        // move (Druid wolf/bear Rabies 238 & Hunger 242) +: load installed skill3 clip for companions, selectable actors, and shaped wolf/bear forms.
        if (companion || selectable || matches!(kind.monstats.as_str(), "wolf" | "bear"))
            && names.iter().any(|name| name == "skill3")
        {
            clips.push("skill3");
        }
        // Load `skill2`/`skill3`/`sequence` clips for caster/suicide kinds (e.g. `doomknight3`
        // Oblivion Knights) that have no `attack1`/`attack2` clip and act through skill modes.
        if (state_clips.is_none() || bound_by_state) && !companion && !names.iter().any(|n| n == "attack1" || n == "attack2") {
            for extra in ["skill2", "skill3", "skill4", "sequence"] {
                if !clips.contains(&extra) && names.iter().any(|n| n == extra) {
                    clips.push(extra);
                }
            }
        }
        // Selectable actors receive their mode from the server. Shared actor sets on this path
        // load the installed SC clip even though their presentation row has no simulation skills.
        let cast = UnitMode::Cast.clip();
        if (selectable || kind.skills.iter().any(|s| s.mode == Some(UnitMode::Cast))) && names.iter().any(|n| n == cast) {
            clips.push(cast);
        }
        if selectable && !clips.contains(&jab) && names.iter().any(|n| n == jab) {
            clips.push(jab);
        }
        // The kind's (skill, step 0) state clips (sq_state), loaded with its mode clips. A state_clips kind
        // offers a skill clip only when its bound name is one of the mode clips it loaded.
        let skill_wants = if crate::sq_state::on() && !companion {
            let bound: Option<Vec<&str>> = state_clips.as_ref().map(|c| c.iter().map(|(n, _)| n.as_str()).collect());
            skill_wants(read, &entity, &body_variant, &kind.monstats, bound.as_deref(), &names)
        } else {
            (Vec::new(), String::new())
        };
        if state_clips.is_none() {
            for (_, c) in &skill_wants.0 {
                if !clips.contains(c) {
                    clips.push(c);
                }
            }
        }
        let mut src = ReadSource(read);
        let mut set = match (companion_set, state_clips) {
            (Some((set, _)), _) => set,
            (None, Some(state_clips)) => {
                let load = |src: &mut ReadSource<'_>, variant: &str, definition: &d2r_assets::actor::ActorDefinition| {
                    ActorSet::load_bound_modes(src, &entity_path, &entity, variant, definition, state_clips.clone())
                };
                appearance::load_selectable_with(read, &entity_path, &entity, &body_variant, load)?
            }
            // One shared set with every declared body variant (appearance).
            (None, None) if selectable => appearance::load_selectable_set(read, &entity_path, &entity, &body_variant, &clips)?,
            (None, None) => ActorSet::load(&mut src, &entity_path, &body_variant, &clips, 0).map_err(|e| format!("{entity_path}: {e:?}"))?,
        };
        kind.clip_seconds = clips.iter().filter_map(|c| set.duration(c).ok().map(|d| (c.to_string(), d))).collect();
        let layers = if selectable && body_tier == 0 { appearance::kind_layers(read, &set) } else { None };
        if crate::sq_state::on() && !companion {
            let loaded: Vec<(u16, &'static str)> = skill_wants.0.iter().copied().filter(|(_, c)| set.duration(c).is_ok()).collect();
            let list = loaded.iter().map(|(s, c)| format!("{s}:{c}")).collect::<Vec<_>>().join(" ");
            println!("sq skill clips {}: [{list}]{}", kind.monstats, skill_wants.1);
            crate::sq_state::register_skill_clips(&kind.monstats, loaded);
        }
        if !companion {
            crate::cast_shake::register_kind(read, &kind.monstats);
        }
        let footprint_hd = set.footprint_radius_hd("walk", 16)
            .or_else(|_| set.footprint_radius_hd("neutral", 16))
            .ok()
            .map(|r| r * scale[0].max(scale[2]));
        let view_h = view::half_extent(crate::map_actor::gpuskin::bind_radius(&set), scale);
        // The Hell Bovine keeps its weapon switch; every other kind draws its own components.
        let cow = kind.monstats == "hellbovine";
        let choice = if cow { std::env::var(COW_WEAPON_ENV).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| COW_WEAPON_DEFAULT.to_string()) } else { COW_WEAPON_DEFAULT.to_string() };
        let weapon_seeded = choice == "seeded";
        let mut wanted: Vec<(usize, &str, String)> = vec![];
        if choice == "none" {
        } else if kind.monstats == "valkyrie" {
            wanted.push((COMPONENT_RH, "torso", "lit".into()));
        } else if weapon_seeded {
            for (slot, part) in [
                (COMPONENT_HD, "head"),
                (COMPONENT_RH, "rhand"),
                (COMPONENT_LH, "lhand"),
                (COMPONENT_SH, "shield"),
            ] {
                for v in part_variants(&entity, part)? {
                    wanted.push((slot, part, v));
                }
            }
        } else {
            wanted.push((COMPONENT_RH, "rhand", choice.clone()));
        }
        // body SOURCE: an attachment of the body part itself (Blood Raven's bow: `torso` / `hvy`, socket
        // L_weapon_attach, scale 0.8) is drawn on every unit of the kind. Its attachment state machine (the bow
        // string) is not played: UNRESOLVED.
        // Scope (monster BO1 presets): only a non-`lit` body variant takes it. The `lit` kinds keep the earlier
        // rule (no body attachment): Valkyrie draws its torso / lit spear in the RH slot above, and the Fallen Shaman's
        // torso / lit dagger stays undrawn as before (UNRESOLVED, its owner decides).
        if choice != "none" && body_variant != "lit" && part_variants(&entity, "torso")?.contains(&body_variant) {
            wanted.push((COMPONENT_TR, "torso", body_variant.clone()));
        }
        let mut weapons = vec![];
        let mut notes = vec![];
        let mut vfx_notes: Vec<String> = vec![];
        if choice == "none" {
            notes.push(format!("{COW_WEAPON_ENV}=none: no weapon"));
        }
        for (slot, part, v) in wanted {
            if attachment_withheld(part, &v) {
                notes.push(format!("{part} {v} WITHHELD: {}", withheld_reason(part, &v).unwrap_or("withheld")));
                continue;
            }
            match attachment(&entity, part, &v).and_then(|mount| weapon(read, &set, slot, part, &v, mount, &mut vfx_notes)) {
                Ok(w) => weapons.push(w),
                Err(e) => notes.push(format!("{part} {v} WITHHELD: {e}")),
            }
        }
        notes.extend(vfx_notes);
        #[cfg(feature = "map-shadow")]
        for w in &mut weapons {
            w.held_key = format!("{} {} {}", kind.monstats, w.part, w.variant);
        }
        let ambient_specs = actor_ambient_specs(&entity_path);
        let ambient_part_indices: Vec<Vec<usize>> = ambient_specs
            .iter()
            .map(|spec| {
                set.parts()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| ambient_part_matches(&p.entity, spec.part_entity).then_some(i))
                    .collect()
            })
            .collect();
        let ambient_bone_indices: Vec<Option<usize>> = ambient_specs
            .iter()
            .map(|spec| {
                spec.target_bone.and_then(|bone| {
                    set.bone_index(bone).or_else(|| {
                        let norm = bone.replace(' ', "_");
                        let names = set.bone_names();
                        let mut matches = names
                            .iter()
                            .enumerate()
                            .filter(|(_, name)| name.eq_ignore_ascii_case(bone) || name.eq_ignore_ascii_case(&norm));
                        let (index, _) = matches.next()?;
                        matches.next().is_none().then_some(index)
                    })
                })
            })
            .collect();
        let default_attachments = installed_default_attachments(read, &kind.monstats, &weapons);
        // Each drawn unit stages one more bank per model of each slot's attachment (the largest item counts).
        let slot_max = |slot: usize| weapons.iter().filter(|w| w.slot == slot).map(|w| w.model_paths.len() as u32).max().unwrap_or(0);
        let banks_per_unit = 1
            + slot_max(COMPONENT_HD)
            + slot_max(COMPONENT_RH)
            + slot_max(COMPONENT_LH)
            + slot_max(COMPONENT_SH)
            + slot_max(COMPONENT_TR);
        let hair_note = if std::env::var(COW_FUR_ENV).is_ok_and(|v| v == "0") { format!("{COW_FUR_ENV}=0: fur off") } else { String::new() };
        // A kind built without its table columns (on demand: every kind of the connected client) takes
        // its classic token and weapon class from the installed tables (`hover_box::monstats_code`)
        let (hover_code, hover_w) = if kind.code.is_empty() {
            (hover_box::monstats_code(read, &kind.monstats).unwrap_or_default(),
                hover_box::monstats2_cell(read, &kind.monstats, "BaseW").filter(|w| !w.is_empty()).unwrap_or_else(|| kind.base_w.clone()))
        } else {
            (kind.code.clone(), kind.base_w.clone())
        };
        let hover = hover_box::HoverBox::load(read, &hover_code, &hover_w, &|column| hover_box::monstats2_cell(read, &kind.monstats, column));
        println!("906 hover {} ({hover_code} {hover_w}): {}", kind.monstats, hover.summary());
        let name_lift = hover_box::monstats2_cell(read, &kind.monstats, "pixHeight")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.);
        let graph = state_graph(read, &entity, &body_variant, &set);
        println!("move crossfades {}: {}", kind.monstats, graph.1);
        let graph = graph.0;
        let emissive_block = if monster_emissive_on() {
            let (block, note) = kind_emissive_block(read, &entity, &body_variant);
            if block.is_some() {
                println!("906 monster {} material block (move): {note}", kind.monstats);
                block
            } else if note.starts_with("mixed") {
                let (applied, distinct) = apply_kind_material_blocks(read, &entity, &body_variant, &mut set);
                println!(
                    "906 monster {} material block (move): per-group PS b4 applied ({applied} nonzero group(s), {distinct} distinct)",
                    kind.monstats
                );
                None
            } else {
                None
            }
        } else {
            None
        };
        // The kind's monstats2 `Shadow` flag and the model's keep-shadow bit.
        #[cfg(feature = "map-shadow")]
        let casters = {
            use crate::map_actor_shadow::unit_casters as uc;
            let mut k = uc::Kind::default();
            k.set_admission(uc::installed_shadow_flag(read, &kind.monstats), read(&entity_path).map(|b| uc::keep_shadow(&b)).unwrap_or(false));
            k
        };
        Ok((
            Self {
                #[cfg(feature = "map-viewer")]
                ghost: Default::default(),
                dead_pick: Default::default(),
                body_tier,
                monstats: kind.monstats.clone(),
                entity: entity_path,
                used: Default::default(),
                set: Arc::new(set),
                scale,
                views: None,
                cows: HashMap::new(),
                drawn_last_frame: 0,
                skipped_no_donor: 0,
                dropped: 0,
                footprint_hd,
                view_h,
                hover,
                name_lift,
                emissive_block,
                layers,
                weapons,
                default_attachments,
                weapon_seeded,
                weapon_note: notes.join("; "),
                ambient_specs,
                ambient_part_indices,
                ambient_bone_indices,
                weapon_unmatched: 0,
                attachment_withheld: 0,
                banks_per_unit,
                body_variant: body_variant,
                palette,
                #[cfg(feature = "map-shadow")]
                hair_programs: None,
                #[cfg(feature = "map-shadow")]
                fur_roots: vec![],
                #[cfg(feature = "map-shadow")]
                casters,
                tails: Default::default(),
                #[cfg(feature = "map-shadow")]
                velocity_slot: Default::default(),
                hair_note,
                hair_binds: 0,
                hair_bind_ms: 0.0,
                hair_drawn_last_frame: 0,
                states: vec![],
                binds: 0,
                first_upload: false,
                #[cfg(feature = "map-shadow")]
                skin4_warmed: false,
                graph,
            },
            kind,
        ))
    }

    /// The crossfade pose of an external unit whose drawn mode changed
    /// [`crate::map_external_units::UnitFade::elapsed`] seconds ago, or None (a cut, or the fade is over).
    /// - Length: SOURCE, the kind's installed state machine: the `crossfadeSeconds` of the transition item from the
    ///   state binding the outgoing clip to the state binding the incoming clip (`StateGraph::resolve`, the one
    ///   generic `animationBindings.hth` state of the clip), else the original getter's 0.2 s default of a missing
    ///   pair (`StateGraph::crossfade_or_default`, as the avatar). An unresolved state keeps the cut.
    /// - Outgoing clip: keeps its own clock (a looped clip wraps, a one-shot holds its end), as the avatar.
    /// - Weighting: the avatar's AUTHORED blend (user approval 2026-11-20 02:30 for the avatar; the original pose
    ///   weighting is UNRESOLVED): outgoing weight `1 - 3u^2 + 2u^3`, per bone lerp / slerp.
    /// - `D2R_MONSTER_BLEND=0` turns it off (cuts).
    fn fade_key(&self, clip: &'static str, t: f32, fade: Option<crate::map_external_units::UnitFade>) -> Option<crate::map_actor::PoseKey> {
        let f = fade.filter(|_| monster_blend_on())?;
        fade_pose(self.graph.as_ref()?, &|c| self.set.duration(c).ok(), clip, t, f)
    }

    /// Row-vector world of a unit: root scale (per axis), then the actor world (root rotation, yaw, feet).
    fn world(&self, facing: f32, at: [f32; 3]) -> Result<[f32; 16]> {
        // Batch 16A, generic-facing-angles-hadriel-and-river-statues:
        // Units whose HD definition sets `UnitRootComponent.doNotInheritRotation: true` (26 fixed-orientation
        // NPCs/props such as Hadriel `malachai.json`, Tyrael, Baal throne, catapults, sarcophagi, trapped souls)
        // orient purely from `rotationOverride` (`self.set.root_rotation`) and do NOT inherit server path heading.
        // Calling `facing_yaw` on them cancelled `root_rotation` back to path heading. Off: `D2R_ACTOR_ROOT_ROT=0`.
        let yaw = if self.set.do_not_inherit_rotation && actor_root_rot_on() {
            0.0
        } else {
            facing_yaw(self.set.root_rotation, MODEL_FORWARD, [facing.cos(), 0.0, facing.sin()])?
        };
        let w = actor_world(self.set.root_rotation, yaw, at)?;
        let [sx, sy, sz] = self.scale;
        if [sx, sy, sz].iter().all(|s| (s - 1.0).abs() < 1e-6) {
            return Ok(w);
        }
        Ok(d2r_animation::multiply(&[sx, 0., 0., 0., 0., sy, 0., 0., 0., 0., sz, 0., 0., 0., 0., 1.], &w))
    }

    /// The attachment of one slot for a unit's component code (seeded), or the forced cow weapon.
    fn attachment_for(&self, slot: usize, code: Option<&str>) -> Option<usize> {
        if self.monstats == "valkyrie" && slot == COMPONENT_RH {
            if let Some(i) = code.and_then(|c| self.weapons.iter().position(|w| w.slot == slot && w.variant == c)) {
                return Some(i);
            }
            return self.weapons.iter().position(|w| w.slot == slot && w.part == "torso" && w.variant == "lit");
        }
        if slot == COMPONENT_TR {
            // The body attachment of the kind's body variant, on every unit.
            self.weapons.iter().position(|w| w.slot == slot)
        } else if self.weapon_seeded {
            code.and_then(|c| self.weapons.iter().position(|w| w.slot == slot && w.variant == c))
        } else if slot == COMPONENT_RH {
            self.weapons.iter().position(|w| w.slot == slot)
        } else {
            None
        }
    }

    /// The bound cows whose drawn pose differs from this frame's (clip, t) or are mid-crossfade, skinned and
    /// posed by `preskin` (same calls and bytes as the sequential path; workers pool). Empty with
    /// `D2R_COW_PARALLEL=0`. AUTHORED host scheduling; no source value changes.
    fn preskin(&self, units: impl Iterator<Item = (UnitId, UnitMode, f32)>, fades: &HashMap<UnitId, crate::map_external_units::UnitFade>) -> HashMap<UnitId, crate::preskin::Done> {
        if !cow_parallel() {
            return HashMap::new();
        }
        let set: &ActorSet = &self.set;
        let over = crate::map_external_units::with_external_units(|u| u.clips());
        let jobs: Vec<crate::preskin::Job<'_, UnitId>> = units
            .filter_map(|(id, mode, t)| {
                let cow = self.cows.get(&id)?;
                cow.gpu.as_ref()?;
                let requested_mode = mode;
                // The skill-bound clip, else the fallback mode's clip
                let (mode, clip) = drawn_clip(requested_mode, over.get(&id).copied(), |c| set.duration(c).is_ok());
                let t = cow_clip_t_for(requested_mode, mode, t, set.duration(clip).ok()?);
                let blend = self.fade_key(clip, t, fades.get(&id).copied());
                preskin_wants(cow.skinned, clip, t, blend.as_ref()).then_some((id, set, clip, t, blend))
            })
            .collect();
        crate::preskin::preskin(&jobs)
    }

    /// The palettes `cow` rewrites for its next pose and their belt space; None if CPU-skinned or ragdoll-posed.
    fn palettes_ahead(&self, cow: &Cow, mode: UnitMode, belt: &mut crate::upload::Belt) -> Option<crate::preskin::Ahead> {
        if cow.physics_driven || (crate::ragdoll::is_enabled() && matches!(mode, UnitMode::Death | UnitMode::Dead)) {
            return None;
        }
        let mut plan = crate::palette_ahead::Plan::default();
        cow.gpu.as_ref().filter(|g| g.is_skin4())?.plan_palettes(&mut plan);
        #[cfg(feature = "map-shadow")]
        {
            if let Some(hair) = &cow.hair {
                hair.plan_palettes(&mut plan);
            }
            if let Some(caster) = cow.caster.as_ref().filter(|_| cow.admitted && crate::map_actor_shadow::unit_casters::on()) {
                self.casters.plan_palettes(caster, &mut plan);
            }
        }
        let space = belt.reserve(plan.bytes() as u64)?;
        Some(crate::preskin::Ahead { plan, space })
    }

    /// Pose and stage this kind's units (`units`: per-unit staged snapshots).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>,
        ring: &mut BankRing,
        cold: &mut crate::map_cold::ColdBodies,
        #[cfg(feature = "map-viewer")] revived: &std::collections::BTreeSet<UnitId>,
        #[cfg(feature = "map-viewer")] ghost_frame: Option<&ghostly::Frame<'_>>,
        #[cfg(feature = "map-viewer")] ghost_targets: &mut Option<Arc<crate::map_ghostly::Targets>>,
        units: &mut Vec<StagedUnit>,
        ring_full: &mut bool,
        skipped_ring_full: &mut u64,
        posted: Option<&mut HashMap<UnitId, crate::preskin::Done>>,
        up: &mut crate::upload::Writer<'_>,
        refused: &std::collections::HashSet<UnitId>,
        view: Option<&view::View>, // Units outside it are not staged
        renderer_frame: u64,
        binds: &mut NewBinds,
        mut inventory: Option<&mut FrameInventory>,
        cross_shared: Option<(
            &mut crate::shared_bank::Frame,
            &mut crate::shared_bank::Tails,
            &mut Vec<u8>,
            Option<UnitId>,
            &std::collections::HashMap<UnitId, crate::map_external_units::UnitFade>,
            &std::collections::HashMap<UnitId, &'static str>,
        )>,
    ) -> (usize, bool) {
        #[cfg(not(feature = "map-shadow"))]
        let _ = hair;
        if hair.is_none() && self.hair_note.is_empty() && !self.set.hair.is_empty() {
            self.hair_note = "no host precise owner given: fur not drawn".into();
        }
        let prev_cows = self.cows.len();
        if !self.cows.is_empty() {
            self.cows.retain(|id, _| units.iter().any(|u| u.id == *id));
        }
        let dropped_any = self.cows.len() < prev_cows;
        self.drawn_last_frame = 0;
        self.hair_drawn_last_frame = 0;
        self.states.clear();
        self.binds = 0;
        self.first_upload = false;
        let mut weapon_worlds = Vec::new();
        // This stage's item effect worlds (written to ITEM_FX_POSES after the units).
        let mut fx_poses: Vec<((UnitId, String), ItemFxPose)> = vec![];
        let mut ambient_fx_poses: Vec<((UnitId, String), ActorAmbientFxPose)> = vec![];
        let mut ambient_fx_drop: Vec<UnitId> = vec![];
        let ambient_fx_on = !self.ambient_specs.is_empty() && actor_ambient_fx_on();
        let fx_frame = ITEM_FX_FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The CPU skins + pose matrices of the bound units whose pose changed,
        // on scoped threads before the sequential staging; same calls, same bytes. D2R_COW_PARALLEL=0 off.
        let preskin_start = std::time::Instant::now();
        let view_height = self.view_h;
        let seen = |pos: [f32; 3]| view.map_or(true, |v| v.sees(pos, view_height));
        // A unit not bound yet is staged (bound and drawn once, clipped) while its box widened by
        // PREBIND_SCALE meets the view, so it is bound before it walks or scrolls into the view.
        let near = |pos: [f32; 3]| prebind_on() && view.map_or(true, |v| v.sees(pos, view_height * PREBIND_SCALE));
        let mut view_out: Vec<UnitId> = vec![];
        let mut invisible: Vec<UnitId> = vec![]; // Units hidden by the server state invis
        let mut local_shared = crate::shared_bank::Frame::default();
        let mut local_sb = Vec::new();
        let local_fades;
        let local_clips;
        let (frame_bank, mut ext_tails, sb_scratch, highlighted, fades, over, cross_fast) = match cross_shared {
            Some((sf, st, sb, hl, fd, cl)) => (sf, Some(st), sb, hl, fd, cl, true),
            None => {
                let (fd, cl) = crate::map_external_units::with_external_units(|u| (u.fades(), u.clips()));
                local_fades = fd;
                local_clips = cl;
                (&mut local_shared, None, &mut local_sb, crate::corpse::highlighted_id(), &local_fades, &local_clips, false)
            }
        };
        let mut local_pre;
        let pre = match posted {
            Some(p) => p,
            None => {
                local_pre = self.preskin(units.iter().filter(|u| seen(u.pos)).map(|u| (u.id, u.mode, u.clip_t)), fades);
                &mut local_pre
            }
        };
        crate::frame_trace::add_since(crate::frame_trace::Slot::CowPreskinNs, preskin_start);
        if let Some(h) = highlighted {
            if units.iter().any(|u| u.id == h) {
                crate::corpse::note_highlight(h, &self.monstats, "listed");
            }
        }
        let trace = crate::world_frame::monster_admission::enabled();
        let trace_hireling = hireling_trace::enabled(&self.monstats);
        let kind_monfx = crate::map_monfx_bones::wants(&self.monstats);
        static COW_SLOTS_SCRATCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let slots_scratch = *COW_SLOTS_SCRATCH.get_or_init(|| {
            std::env::var("D2R_COW_SLOTS_SCRATCH").map_or(true, |v| v.trim() != "0")
        });
        let invis_body_on = crate::map_external_units::invis_body_on();
        let mut any_binding = false;
        for StagedUnit {
            id,
            pos,
            facing,
            mode,
            clip_t: t,
            hd,
            rh,
            lh,
            sh,
            ghost_mode: _ghost_mode,
            state_flags,
            color_shift: ext_color_shift,
        } in units.drain(..)
        {
            // Out of the map for this unit's staging (the closure below borrows `self` mutably); put back below.
            let mut cow = self.cows.remove(&id).unwrap_or_default();
            cow.pick_items.clear();
            cow.staged = None;
            cow.split_root0 = None;
            cow.cold_on = false;
            #[cfg(feature = "map-viewer")]
            cow.ghost.begin();
            // A unit the frame's ring admission refused (corpses first) is pending, as a full ring.
            if *ring_full || refused.contains(&id) {
                *skipped_ring_full += 1;
                self.states.push((id, DrawState::RingFull));
                self.cows.insert(id, cow);
                continue;
            }
            // A unit whose box is outside the view is not staged (bound state kept; nothing drawn).
            // For physics-driven corpses, also check the simulated ragdoll COM so corpses blasted
            // or carried into view stay rendered even when their original death tile scrolls away.
            let ragdoll_vis_pos = if crate::ragdoll::is_enabled() && matches!(mode, UnitMode::Death | UnitMode::Dead) {
                crate::ragdoll::with_global_world(|pw| pw.ragdoll_visual_pos(id))
            } else {
                None
            };
            let unit_seen = seen(pos) || ragdoll_vis_pos.is_some_and(seen);
            if !staged_view(unit_seen, cow.gpu.is_some(), || near(pos) || ragdoll_vis_pos.is_some_and(near)) {
                if trace && let Some(key) = crate::map_external_units::external_key(id) {
                    use crate::world_frame::monster_admission::{Phase, note};
                    note(key, Phase::Render, "outside_frustum", format_args!("position={pos:?} half={}", self.view_h));
                }
                #[cfg(feature = "map-shadow")]
                cow.velocity_slot.unstage();
                cow.view_out = true;
                view_out.push(id);
                self.states.push((id, DrawState::OutsideView)); // Named in the draw line
                self.cows.insert(id, cow);
                continue;
            }
            // A unit with the server state invis is not staged (no body, attachments,
            // item effects, caster or pick), as the classic world draw skips it; its bound state is kept and it is
            // staged again (velocity restarted) when the state ends. D2R_UNIT_INVIS_BODY=0: drawn as before.
            if crate::map_external_units::hidden_by_invis(state_flags, invis_body_on) {
                #[cfg(feature = "map-shadow")]
                cow.velocity_slot.unstage();
                cow.view_out = true;
                invisible.push(id);
                self.states.push((id, DrawState::Invisible));
                self.cows.insert(id, cow);
                continue;
            }
            // A Druid summon's skill1 and death timelines fire its object effects; its drawn
            // body is hidden over each clip's visibility windows.
            #[cfg(feature = "map-viewer")]
            if crate::classfx::s1_objfx::stage(id, &self.set, mode, t, || self.world(facing, pos).ok()) {
                self.states.push((id, DrawState::S1Hidden));
                self.cows.insert(id, cow);
                continue;
            }
            if std::mem::take(&mut cow.view_out) {
                // Velocity: the previous pose and world of the last staged frame are stale; start as a new unit.
                #[cfg(feature = "map-shadow")]
                {
                    cow.velocity_slot = Default::default();
                }
            }
            // The unit's attachments: its own RH / LH / SH components (seeded) or the forced cow weapon.
            // Avoid per-unit-per-frame `body_variant.clone()` + `Vec<usize>` heap allocs
            // (`D2R_COW_SLOTS_SCRATCH=0` restores the previous Vec/String path).
            let mut slots_arr = [0usize; 5];
            let mut slots_len = 0usize;
            let slots_vec: Vec<usize>;
            let slots: &[usize] = if slots_scratch {
                let tr_wi = self.attachment_for(COMPONENT_TR, Some(self.body_variant.as_str()));
                for (slot, code) in [
                    (COMPONENT_HD, hd.as_deref()),
                    (COMPONENT_RH, rh.as_deref()),
                    (COMPONENT_LH, lh.as_deref()),
                    (COMPONENT_SH, sh.as_deref()),
                ] {
                    if let Some(wi) = self.attachment_for(slot, code) {
                        slots_arr[slots_len] = wi;
                        slots_len += 1;
                    } else {
                        let part = match slot {
                            COMPONENT_HD => "head",
                            COMPONENT_RH => "rhand",
                            COMPONENT_LH => "lhand",
                            _ => "shield",
                        };
                        if code.is_some_and(|c| attachment_withheld(part, c)) {
                            self.attachment_withheld += 1;
                        } else if code.is_some_and(|c| c != "nil") && self.weapon_seeded && self.weapons.iter().any(|w| w.slot == slot) {
                            self.weapon_unmatched += 1;
                        }
                    }
                }
                if let Some(wi) = tr_wi {
                    slots_arr[slots_len] = wi;
                    slots_len += 1;
                }
                &slots_arr[..slots_len]
            } else {
                let body_variant = self.body_variant.clone();
                slots_vec = [
                    (COMPONENT_HD, hd.as_deref()),
                    (COMPONENT_RH, rh.as_deref()),
                    (COMPONENT_LH, lh.as_deref()),
                    (COMPONENT_SH, sh.as_deref()),
                    (COMPONENT_TR, Some(body_variant.as_str())),
                ]
                    .into_iter()
                    .filter_map(|(slot, code)| {
                        let wi = self.attachment_for(slot, code);
                        if wi.is_none() && slot != COMPONENT_TR {
                            let part = match slot {
                                COMPONENT_HD => "head",
                                COMPONENT_RH => "rhand",
                                COMPONENT_LH => "lhand",
                                _ => "shield",
                            };
                            if code.is_some_and(|c| attachment_withheld(part, c)) {
                                self.attachment_withheld += 1;
                            } else if code.is_some_and(|c| c != "nil") && self.weapon_seeded && self.weapons.iter().any(|w| w.slot == slot) {
                                self.weapon_unmatched += 1;
                            }
                        }
                        wi
                    })
                    .collect();
                &slots_vec
            };
            // A unit of a kind whose fur is still prepared off the frame thread is held (not drawn) until ready.
            #[cfg(feature = "map-shadow")]
            if hair.is_some() && cow.hair.is_none() && self.hair_note.is_empty() && !self.set.hair.is_empty() && crate::fur_ready::held(&self.monstats, id) {
                self.states.push((id, DrawState::FurLoading));
                self.cows.insert(id, cow);
                continue;
            }
            // A new unit (no bound state yet) binds only within the stage's new-unit budget.
            let new = cow.gpu.is_none();
            if new && !binds.allow() {
                binds.deferred += 1;
                self.states.push((id, DrawState::BindBudget));
                self.cows.insert(id, cow);
                continue;
            }
            let t_new = std::time::Instant::now();
            let mut tc = t_new; // Crowd split (timing only)
            crate::frame_trace::add(crate::frame_trace::Slot::CowUnits, 1);
            let trace_start = std::time::Instant::now();
            let mut hireling_sample = None;
            let r = (|| -> Result<Option<StagedBank>> { // The staged bank
                let requested_mode = mode;
                // A mode without its clip plays the D2MOO fallback mode.
                // A server unit's skill-bound SQ / SC clip comes first (sq_state).
                let (mode, clip) = drawn_clip(requested_mode, over.get(&id).copied(), |c| self.set.duration(c).is_ok());
                let d = self.set.duration(clip)?;
                #[cfg(feature = "map-shadow")]
                let clip_end = t >= d; // The unclamped clip time reached the clip end
                // The corpse holds the first pose of its one-pose `dead` clip (or the final pose of `death` when `dead` is absent).
                let raw_time = t;
                let t = cow_clip_t_for(requested_mode, mode, t, d); // The former inline expression, shared with preskin
                // mesh_layers: the clip's layer events up to the drawn time (the held one-pose `dead` clip runs
                // its events to its end).
                if let Some(layers) = &self.layers {
                    let events_t = if mode == UnitMode::Dead { raw_time.clamp(0.0, d) } else { t };
                    cow.layers.advance(&layers.timelines, clip, raw_time, events_t, d);
                }
                // A running mode crossfade poses (clip, t) blended from the outgoing clip; its exact preskinned job is used, else it is redone here.
                let fade = fades.get(&id).copied();
                let blend = self.fade_key(clip, t, fade);
                let pose_now = |set: &ActorSet| match &blend { Some(k) => set.pose_matrices_key(k), None => set.pose_matrices(clip, t) };
                let mut staged_pose: Option<d2r_animation::Pose> = None;
                let mut palettes: Option<crate::palette_ahead::Packed> = None; // Of the pose the unit ends up with
                let Some(key) = donor(pos, cow.donor.as_deref(), windows, terrain) else { return Ok(None) };
                let world = self.world(facing, pos)?;
                #[cfg(feature = "map-particles")]
                crate::map_particles::castapi::monfx::stage_object_effects(id, &self.monstats, &self.set, clip, t, world);
                cow.pick_world = world;
                tc = crate::crowd::add(crate::crowd::Part::DonorWorld, tc); // Crowd split (timing only)
                let variant = self.palette.rows.as_deref().and_then(|rows| cold.variant_pipeline().map(|pipe| (rows, pipe)));
                let variant_pending = variant.is_some() && cold.variant_skin_pending();
                if cow.awaits_skin4 && !variant_pending && crate::map_actor::gpuskin::rebind_ready(&self.set) {
                    // The pipeline made on the worker is ready: bind through key 4.
                    cow.awaits_skin4 = false;
                    cow.gpu = None;
                }
                let binding = cow.gpu.is_none() || cow.donor.as_deref() != Some(key.as_str()) || cow.variant_bound != variant.is_some();
                if binding {
                    any_binding = true;
                    #[cfg(feature = "map-viewer")]
                    { cow.ghost = Default::default(); }
                    cow.cold = None;
                    cow.tail = None; // A new binding (the only place `cow.gpu` becomes Some) takes a new tail id
                    let (donor, images) = donor_inputs(&key, windows, terrain)?;
                    let trace_key = if trace { crate::map_external_units::external_key(id) } else { None };
                    if self.views.is_none() {
                        let _h = d2r_assets::hitch::span(format!("monster {} texture upload", self.monstats));
                        let payload = &self.set.textures;
                        self.views = Some(if let Some(key) = trace_key {
                            let started = std::time::Instant::now();
                            let mut route = "before_lookup";
                            let result = crate::map_actor::payload_views_observed(
                                device, queue, &self.monstats, payload, |r| route = r,
                            );
                            crate::world_frame::monster_admission::body_views(
                                key, renderer_frame, payload.id(), route, started.elapsed().as_micros(), result.is_ok(),
                            );
                            result?
                        } else {
                            payload_views(device, queue, &self.monstats, payload)?
                        });
                        self.first_upload = true;
                    } else if let Some(key) = trace_key {
                        crate::world_frame::monster_admission::body_views(
                            key, renderer_frame, self.set.textures.id(), "kind_resident", 0, true,
                        );
                    }
                    self.binds += 1;
                    let mut sb = actor_source_bank(&donor, &world)?;
                    if let Some(block) = self.emissive_block {
                        apply_emissive_root18(&mut sb, block);
                    }
                    let first = bank(&sb)?;
                    let views = self.views.as_ref().ok_or_else(|| crate::Error::Invalid("unit textures".into()))?;
                    let hitch_span = d2r_assets::hitch::span(format!("monster {} unit bind", self.monstats));
                    // The original key-4 GPU skin (map_gpuskin) when it binds; else the CPU skin + raw20 path.
                    let pending = if variant.is_some() { variant_pending } else { crate::map_actor::gpuskin::pending() };
                    let body_pipeline = variant.map_or(pipeline, |(_, pipe)| pipe);
                    cow.awaits_skin4 = pending;
                    let skin4 = if crate::map_actor::gpuskin::on() && !pending {
                        let pm = match pre.remove(&id).filter(|p| p.is(clip, t, None)) { Some(p) => p.pose, None => self.set.pose_matrices(clip, t)? };
                        let bound = if variant.is_some() {
                            let skin = cold.variant_skin(device, &self.set)?;
                            crate::map_actor::gpuskin::bind_unit_with_pipeline(device, body_pipeline, skin, ring, &self.set, &pm.skin, sb.clone(), &first, &images, views)
                        } else {
                            crate::map_actor::gpuskin::bind_unit(device, pipeline, ring, &self.set, &pm.skin, sb.clone(), &first, &images, views)
                        };
                        match bound {
                            Ok(g) => Some((g, pm)),
                            Err(e) if variant.is_some() => return Err(e),
                            Err(_) => None,
                        }
                    } else { None };
                    match skin4 {
                        Some((g, pm)) => {
                            cow.gpu = Some(g);
                            staged_pose = Some(pm);
                        }
                        None => {
                            let pose = { let _h = d2r_assets::hitch::span(format!("monster {} first pose", self.monstats)); self.set.pose(clip, t)? }; // Span
                            cow.gpu = Some(ActorGpu::bind_views(device, body_pipeline, ring, &pose, sb, &first, &images, views)?);
                        }
                    }
                    drop(hitch_span);
                    cow.variant_bound = variant.is_some();
                    cow.donor = Some(key);
                    cow.skinned = Some((clip, t.to_bits()));
                    cow.pose_world = None;
                    cow.pose_skin = None;
                    cow.physics_sleeping_uploaded = false;
                    cow.physics_uploaded_world_pos = None;
                    cow.ambient_cache.clear();
                } else if let Some(g) = &cow.gpu {
                    // When presentation ragdoll physics already owns a dying/dead corpse's GPU
                    // pose, never overwrite its palettes/vertices with the static `dead` clip.
                    let ragdoll_owns_corpse = crate::ragdoll::is_enabled()
                        && matches!(requested_mode, UnitMode::Death | UnitMode::Dead)
                        && cow.physics_driven;
                    if !ragdoll_owns_corpse {
                        if let Some(k) = &blend {
                            // The crossfade pose (key-4 palettes or CPU skin): the exact preskinned job when present, else the former call.
                            let posted_fade = pre.remove(&id).filter(|p| p.is(clip, t, Some(k)));
                            if g.is_skin4() {
                                let pose = match posted_fade {
                                    Some(p) => {
                                        palettes = p.palettes;
                                        p.pose
                                    }
                                    None => self.set.pose_matrices_key(k)?,
                                };
                                g.stage_palettes(up, &pose.skin, palettes.as_ref())?;
                                staged_pose = Some(pose);
                            } else {
                                match posted_fade.filter(|p| !p.raw.is_empty()) { // Empty = pose-only job
                                    Some(p) => {
                                        g.write_vertices_via(up, &p.raw)?;
                                        staged_pose = Some(p.pose);
                                    }
                                    None => {
                                        let mut raw = Vec::new();
                                        self.set.skin_into_key(k, &mut raw)?;
                                        g.write_vertices_via(up, &raw)?;
                                    }
                                }
                            }
                            cow.skinned = None;
                            cow.pose_world = None;
                            cow.pose_skin = None;
                        } else if cow.skinned != Some((clip, t.to_bits())) && g.is_skin4() {
                            // A key-4 unit rewrites its palettes only (the pose, posted or computed here).
                            let pose = match pre.remove(&id).filter(|p| p.is(clip, t, None)) {
                                Some(p) => {
                                    palettes = p.palettes;
                                    p.pose
                                }
                                None => self.set.pose_matrices(clip, t)?,
                            };
                            g.stage_palettes(up, &pose.skin, palettes.as_ref())?;
                            staged_pose = Some(pose);
                            cow.skinned = Some((clip, t.to_bits()));
                            cow.pose_world = None;
                            cow.pose_skin = None;
                        } else if cow.skinned != Some((clip, t.to_bits())) {
                            // The preskinned bytes of this (clip, t) when present, else the former call.
                            match pre.remove(&id).filter(|p| p.is(clip, t, None) && !p.raw.is_empty()) { // Empty = pose-only job
                                Some(p) => {
                                    g.write_vertices_via(up, &p.raw)?; // cut 11
                                    staged_pose = Some(p.pose);
                                }
                                None => g.write_vertices_via(up, &self.set.skin(clip, t)?.0)?, // cut 11
                            }
                            cow.skinned = Some((clip, t.to_bits()));
                            cow.pose_world = None;
                            cow.pose_skin = None;
                        }
                    }
                }
                if let Some(g) = &cow.gpu {
                    if crate::ragdoll::is_enabled() {
                        let is_dying = matches!(requested_mode, UnitMode::Death | UnitMode::Dead);
                        if is_dying {
                            let same_world_pos = cow.physics_uploaded_world_pos == Some(pos);
                            let skip_upload = cow.physics_driven
                                && cow.physics_sleeping_uploaded
                                && same_world_pos
                                && crate::ragdoll::with_global_world_mut(|pw| {
                                    pw.touch_and_is_sleeping(id)
                                });
                            if !skip_upload {
                                let init_pose = match staged_pose.take() {
                                    Some(p) => p,
                                    None => pose_now(&self.set)?,
                                };
                                let already_dead = requested_mode == UnitMode::Dead;
                                let (ragdoll_pose, is_sleeping) = crate::ragdoll::with_global_world_mut(|pw| {
                                    let p = pw.sample_corpse_ragdoll(
                                        id,
                                        self.set.skeleton(),
                                        &init_pose,
                                        &world,
                                        pos,
                                        facing,
                                        already_dead,
                                    );
                                    let slp = pw.ragdoll(id).is_some_and(|r| r.is_sleeping());
                                    (p, slp)
                                });
                                if g.is_skin4() {
                                    g.write_palettes(up, &ragdoll_pose.skin)?;
                                } else {
                                    let mut raw = Vec::new();
                                    self.set.skin_from_matrices(&ragdoll_pose.skin, &mut raw)?;
                                    g.write_vertices_via(up, &raw)?;
                                }
                                cow.pose_world = Some(ragdoll_pose.world.clone());
                                cow.pose_skin = Some(Arc::new(ragdoll_pose.skin.clone()));
                                staged_pose = Some(ragdoll_pose);
                                palettes = None;
                                cow.skinned = None;
                                cow.physics_driven = true;
                                cow.physics_sleeping_uploaded = is_sleeping;
                                cow.physics_uploaded_world_pos = Some(pos);
                            }
                        } else {
                            cow.physics_sleeping_uploaded = false;
                            cow.physics_uploaded_world_pos = None;
                            let in_gethit = requested_mode == UnitMode::GetHit;
                            if in_gethit && !cow.physics_was_gethit {
                                crate::ragdoll::with_global_world_mut(|pw| {
                                    if !pw.has_active_recoil(id) {
                                        pw.record_unit_hit(id, pos, facing, None, 0.9);
                                    }
                                });
                            }
                            cow.physics_was_gethit = in_gethit;
                            let has_recoil = crate::ragdoll::with_global_world_mut(|pw| {
                                if cow.physics_driven {
                                    pw.remove_ragdoll(id);
                                }
                                pw.has_active_recoil(id)
                            });
                            if has_recoil {
                                let base_pose = match staged_pose.take() {
                                    Some(p) => p,
                                    None => pose_now(&self.set)?,
                                };
                                let recoiled = crate::ragdoll::with_global_world(|pw| {
                                    pw.sample_living_recoil(id, self.set.skeleton(), &base_pose, &world)
                                });
                                if let Some(rp) = recoiled {
                                    if g.is_skin4() {
                                        g.write_palettes(up, &rp.skin)?;
                                    } else {
                                        let mut raw = Vec::new();
                                        self.set.skin_from_matrices(&rp.skin, &mut raw)?;
                                        g.write_vertices_via(up, &raw)?;
                                    }
                                    staged_pose = Some(rp);
                                    palettes = None;
                                    cow.skinned = None;
                                    cow.pose_world = None;
                                    cow.pose_skin = None;
                                    cow.physics_driven = true;
                                } else {
                                    staged_pose = Some(base_pose);
                                }
                            } else if cow.physics_driven {
                                cow.physics_driven = false;
                                let normal_pose = pose_now(&self.set)?;
                                if g.is_skin4() {
                                    g.write_palettes(up, &normal_pose.skin)?;
                                } else {
                                    let mut raw = Vec::new();
                                    self.set.skin_from_matrices(&normal_pose.skin, &mut raw)?;
                                    g.write_vertices_via(up, &raw)?;
                                }
                                staged_pose = Some(normal_pose);
                                palettes = None;
                                cow.skinned = Some((clip, t.to_bits()));
                                cow.pose_world = None;
                                cow.pose_skin = None;
                            }
                        }
                    } else if cow.physics_driven {
                        // Physics was just toggled off: immediately restore the animated pose.
                        cow.physics_driven = false;
                        cow.physics_sleeping_uploaded = false;
                        cow.physics_uploaded_world_pos = None;
                        cow.physics_was_gethit = false;
                        let normal_pose = pose_now(&self.set)?;
                        if g.is_skin4() {
                            g.write_palettes(up, &normal_pose.skin)?;
                        } else {
                            let mut raw = Vec::new();
                            self.set.skin_from_matrices(&normal_pose.skin, &mut raw)?;
                            g.write_vertices_via(up, &raw)?;
                        }
                        staged_pose = Some(normal_pose);
                        palettes = None;
                        cow.skinned = Some((clip, t.to_bits()));
                        cow.pose_world = None;
                        cow.pose_skin = None;
                    }
                }
                tc = crate::crowd::add(crate::crowd::Part::Pose, tc); // Crowd split (timing only)
                let fur = self.hair_note.is_empty() && !self.set.hair.is_empty();
                let monfx = kind_monfx; // Clip effect bones need the pose worlds
                #[cfg(feature = "map-viewer")]
                let monfx = monfx
                    || (self.monstats == "necromage"
                        && (id & companions::FRIENDLY_BIT != 0 || crate::map_external_units::external_key(id).is_some()));
                let ambient_needs_skin = ambient_fx_on && mode != UnitMode::Dead;
                if ((!slots.is_empty() || monfx) && cow.pose_world.is_none()) || ((fur || ambient_needs_skin) && cow.pose_skin.is_none()) {
                    let pose = match staged_pose.take() { Some(p) => p, None => pose_now(&self.set)? };
                    cow.pose_world = Some(pose.world);
                    cow.pose_skin = Some(Arc::new(pose.skin));
                }
                let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::CowPoseNs, trace_start); std::time::Instant::now() };
                tc = crate::crowd::add(crate::crowd::Part::PoseFallback, tc); // Crowd split (timing only)
                let g = cow.gpu.as_ref().ok_or_else(|| crate::Error::Invalid("bound unit".into()))?;
                // The donor's frame bank built and staged once per stage (roots 1..27 are the
                // same for every unit of the donor) and the unit's own root 0 (shared_bank). D2R_SHARED_BANK=0 off.
                let selected = highlighted == Some(id);
                // The binding's tail id, taken once per bind; equal ids = equal tails.
                let token = if crate::shared_bank::tail_id_on() {
                    let tails_slot = match ext_tails.as_deref_mut() {
                        Some(t) => t,
                        None => &mut self.tails,
                    };
                    Some(*cow.tail.get_or_insert_with(|| tails_slot.id(g.source_bank())))
                } else {
                    None
                };
                let shared_b = match (crate::shared_bank::on() && !selected, cow.donor.as_deref()) {
                    (true, Some(dk)) => frame_bank.get_known(dk, token, g.source_bank(), || { // Get_known
                        let b = if cross_fast {
                            sb_scratch.clear();
                            sb_scratch.extend_from_slice(g.source_bank());
                            crate::map_actor::actor_source_bank_in_place(sb_scratch, &world)?;
                            bank(sb_scratch)?
                        } else {
                            bank(&actor_source_bank(g.source_bank(), &world)?)?
                        };
                        crate::map_standard::standard_guards(&b)?;
                        let off = ring.stage(&b)?;
                        Ok((b, off))
                    }).ok().flatten(),
                    _ => None,
                };
                let shared_hit = shared_b.is_some();
                let (b, split_root0) = match shared_b {
                    Some((sb, off)) => {
                        let mut stack = [0u8; crate::shared_bank::ROOT];
                        crate::shared_bank::unit_root0_into(g.source_bank(), &world, &sb, &mut stack)?;
                        frame_bank.units += 1;
                        (sb, Some((stack, off)))
                    }
                    None => {
                        let mut b = if cross_fast {
                            sb_scratch.clear();
                            sb_scratch.extend_from_slice(g.source_bank());
                            crate::map_actor::actor_source_bank_in_place(sb_scratch, &world)?;
                            bank(sb_scratch)?
                        } else {
                            bank(&actor_source_bank(g.source_bank(), &world)?)?
                        };
                        if selected {
                            crate::corpse::highlight_bank(&mut b);
                            crate::corpse::note_highlight(id, &self.monstats, if cross_fast { "bank, cross" } else { "bank" });
                        }
                        (std::sync::Arc::new(b), None)
                    }
                };
                // The unit's whole frame bank, only for the consumers that read root 0 from a whole bank (fur bind, velocity).
                let whole = || -> std::borrow::Cow<'_, [u8]> {
                    match &split_root0 {
                        Some((r0, _)) => std::borrow::Cow::Owned(crate::shared_bank::full(&b, r0)),
                        None => std::borrow::Cow::Borrowed(&b[..]),
                    }
                };
                tc = crate::crowd::add(crate::crowd::Part::Bank, tc); // Crowd split (timing only)
                if !(cross_fast && shared_hit) {
                    crate::map_standard::standard_guards(&b)?;
                }
                let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::CowBankNs, trace_start); std::time::Instant::now() };
                // A chilled living unit, a frozen unit, and a unit that died frozen (states.txt freeze
                // monstaydeath 1: frozen_now = u64::MAX) draw with the cold colour shift (map_cold; freeze and
                // cold share colorpri 100 / colorshift 108); a poisoned living unit draws with the poison shift (104)
                // unless freeze / cold (colorpri 100 > 95) hold (map_cold::look). The registry lock is not held here.
                let look = if crate::map_external_units::external_key(id).is_some() {
                    ext_color_shift
                } else {
                    let look = { let _h = d2r_assets::hitch::span("monster cold look"); cold.look(id, mode.live()) }; // Span
                    #[cfg(feature = "map-viewer")]
                    let look = companion_revive_material::select(look, revived.contains(&id));
                    look
                };
                let mut applied_shift = None;
                let (body, held) = body_colours(variant.map(|(rows, _)| rows), look, |shift| {
                    let rows = self.palette.state_rows(cold, shift)?;
                    applied_shift = Some(shift);
                    Some(rows)
                });
                cow.tint = held;
                let wrote_body_root16 = body.is_some();
                if let Some(rows) = body {
                    // Both bank paths bind a private PS CB2, leaving the donor and attachments untouched.
                    let root = crate::map_cold::body_root16(&b, rows).map_err(crate::Error::Invalid)?;
                    g.write_root16_slice_via(up, &root)?;
                    if let Some(shift) = applied_shift {
                        cold.note_tint(shift);
                    }
                }
                let hitch_span = d2r_assets::hitch::span("monster cold stage");
                // A shift above 128 draws the kind's own custom entry (none: no tint); the global
                // transforms.json selector is 0 there (SOURCE STATIC). The key-8 body shares `g`'s
                // GPU-skinned bone palettes (or posed raw20 VBs), so crossfades and ragdoll poses carry over.
                cow.cold_on = if cow.variant_bound {
                    false
                } else {
                    match look {
                        Some(shift) if shift > 128 => match self.palette.custom.get(&shift).filter(|_| crate::map_cold::custom_shift_on()) {
                            Some(rows) => cold.stage_cow_rows(device, up, ring, &self.set, g, self.views.as_ref(), shift, Some(rows), &mut cow.cold, cow.donor.as_deref(), windows, terrain, &b),
                            None => false,
                        },
                        _ => cold.stage_cow(device, up, ring, &self.set, g, self.views.as_ref(), look, &mut cow.cold, cow.donor.as_deref(), windows, terrain, &b),
                    }
                };
                drop(hitch_span);
                let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::CowColdNs, trace_start); std::time::Instant::now() };
                tc = crate::crowd::add(crate::crowd::Part::Cold, tc); // Crowd split (timing only)
                if !cow.cold_on && !wrote_body_root16 {
                    g.write_root16_via(up, &b)?;
                }
                tc = crate::crowd::add(crate::crowd::Part::BankWrite, tc); // Crowd split (timing only)
                let trace_start = { crate::frame_trace::add_since(crate::frame_trace::Slot::CowBankNs, trace_start); std::time::Instant::now() };
                // Fur: the unit's own HairGpu (as the player hair), staged with the same frame bank.
                // A prepare/bind failure stops the fur of every unit of the kind (one line); the body still draws.
                #[cfg(feature = "map-shadow")]
                if let (true, Some((owner, root))) = (fur, hair) {
                    let fur_r = (|| -> Result<()> {
                        // A unit staged with its donor's shared bank binds the donor's fur
                        // root set; a fur bound to another set (donor changed, or no shared bank now) binds again.
                        let donor_index = match (crate::shared_bank::donor_roots_mode() != 0, &split_root0, cow.donor.as_deref()) {
                            (true, Some(_), Some(dk)) => Some(match self.fur_roots.iter().position(|(k, _)| k == dk) {
                                Some(i) => i,
                                None => {
                                    self.fur_roots.push((dk.to_owned(), crate::map_hair::FurRoots::new(device, &b)?));
                                    self.fur_roots.len() - 1
                                }
                            }),
                            _ => None,
                        };
                        if let Some(bound) = cow.hair.as_ref().and_then(|h| h.donor_roots_id()) {
                            if donor_index.map(|i| self.fur_roots[i].1.id) != Some(bound) {
                                cow.hair = None;
                            }
                        }
                        if cow.hair.is_none() {
                            let h0 = std::time::Instant::now();
                            // The kind's programs and shared part prepared off the frame thread.
                            let prepared = crate::fur_ready::ready(&self.monstats);
                            if self.hair_programs.is_none() && prepared.is_none() {
                                let _h = d2r_assets::hitch::span(format!("monster {} fur programs", self.monstats));
                                let shaders = self.set.shaders.as_ref().ok_or_else(|| crate::Error::Invalid("unresolved input: installed hair shader containers".into()))?;
                                self.hair_programs = Some(crate::map_hair::ActorHairPrograms::prepare(shaders, &device.limits())?);
                            }
                            let views = self.views.as_ref().ok_or_else(|| crate::Error::Invalid("unit textures".into()))?;
                            let _h = d2r_assets::hitch::span(format!("monster {} fur bind", self.monstats));
                            let h = match &prepared {
                                Some(f) => crate::map_hair::HairGpu::bind_donor(owner, &f.programs, &f.shared, &self.set.hair, views, &pipeline.lights, &whole(), donor_index.map(|i| &self.fur_roots[i].1))?,
                                None => {
                                    let programs = self.hair_programs.as_ref().ok_or_else(|| crate::Error::Invalid("hair programs".into()))?;
                                    crate::map_hair::HairGpu::bind(owner, root, programs, &self.set.hair, views, &self.set.reflectance, &pipeline.lights, &whole())?
                                }
                            };
                            if self.hair_binds == 0 {
                                println!("906 monster {} fur: {}", self.monstats, h.receipt);
                            }
                            self.hair_binds += 1;
                            self.hair_bind_ms += h0.elapsed().as_secs_f64() * 1e3;
                            #[cfg(feature = "map-viewer")]
                            { cow.ghost.hair_failed = false; }
                            cow.hair = Some(h);
                        }
                        let skin = cow.pose_skin.as_ref().ok_or_else(|| crate::Error::Invalid("unit fur pose".into()))?;
                        let source_bank = cow.gpu.as_ref().ok_or_else(|| crate::Error::Invalid("bound unit".into()))?.source_bank(); // Borrowed, not copied
                        let h = cow.hair.as_mut().ok_or_else(|| crate::Error::Invalid("bound fur".into()))?;
                        // The donor's root set written once per stage, then only root 0 here
                        // (A/B off stages: the unit writes its roots again too, the same bytes into the same buffers).
                        let donor_staged = match (h.donor_roots_id(), donor_index) {
                            (Some(_), Some(i)) => {
                                self.fur_roots[i].1.stage(up, &b)?;
                                crate::shared_bank::donor_roots_on()
                            }
                            _ => false,
                        };
                        h.stage_donor(up, &b, split_root0.as_ref().map(|r| &r.0[..]), source_bank, skin, palettes.as_ref(), donor_staged) // draws HOOK (cut 11); hitch HOOK (crowd cut 1): root 0 of the unit
                    })();
                    if let Err(e) = fur_r {
                        self.hair_note = format!("fur WITHHELD ({e:?})");
                        println!("906 monster {} {}", self.monstats, self.hair_note);
                        cow.hair = None;
                    }
                }
                crate::frame_trace::add_since(crate::frame_trace::Slot::CowFurNs, trace_start);
                tc = crate::crowd::add(crate::crowd::Part::Fur, tc); // Crowd split (timing only)
                #[cfg(feature = "map-viewer")]
                if let Some(frame) = ghost_frame.filter(|_| ghostly::requested(_ghost_mode, look))
                    && let Some((plan, prepared)) = self.ghost.ready(frame, &self.set)
                    && let (Some(donor), Some(views)) = (cow.donor.as_deref(), self.views.as_deref())
                {
                    if cow.pose_skin.is_none() {
                        cow.pose_skin = staged_pose.take().or_else(|| pose_now(&self.set).ok()).map(|p| Arc::new(p.skin));
                    }
                    if let Some(skin) = &cow.pose_skin {
                        let hair = cow.hair.as_mut().filter(|_| self.hair_note.is_empty());
                        cow.ghost.stage(frame, ghost_targets, plan, prepared, g, views, &pipeline.lights,
                            &whole(), || donor_inputs(donor, windows, terrain).map(|(_, images)| images),
                            skin, &self.set, hair);
                    }
                }
                // The unit's original velocity inputs, only while DLSS SR runs.
                // A chilled unit (sorccold key-8 colour body) keeps this draw: ps_models_velocity_p has only the
                // ALPHA_THRESHOLD slices (no colour-shift permutation, STATIC), and the key-8 body skins the same (clip, t) and world.
                #[cfg(feature = "map-shadow")]
                if let Some((owner, root)) = hair.filter(|_| crate::map_velocity::enabled()) {
                    if cow.pose_skin.is_none() {
                        cow.pose_skin = Some(Arc::new(match staged_pose.take() { Some(p) => p.skin, None => pose_now(&self.set)?.skin }));
                    }
                    let label = if self.monstats == "hellbovine" { "cow".to_string() } else { self.monstats.clone() };
                    if let (Some(v), Some(skin)) = (self.velocity_slot.ensure(&label, owner, root, &self.set, self.views.as_deref()), cow.pose_skin.as_ref()) {
                        cow.velocity_slot.stage(v, device, queue, &whole(), skin);
                    }
                }
                // Retain the already-computed GPU-skin pose for zero-repose cursor picking.
                if cow.pose_skin.is_none()
                    && crate::map_actor::corpse_pick::fast_cursor_hits_on()
                    && let Some(pose) = staged_pose.take()
                {
                    cow.pose_skin = Some(Arc::new(pose.skin));
                }
                tc = crate::crowd::add(crate::crowd::Part::Velocity, tc); // Crowd split (timing only)
                // The unit's slice-1 caster (category-1 shadowMask 8 & 0xC) from
                // its bank root 0 and the pose its body is staged with. D2R_UNIT_CASTERS=0: none.
                #[cfg(feature = "map-shadow")]
                // A corpse (dead mode, or the death clip at its end: the classic death
                // cycle end) and a fading unit (the see-through visibility) stage no caster; module notes in unit_casters.
                #[cfg(feature = "map-shadow")]
                let admitted = {
                    let corpse = requested_mode == UnitMode::Dead || (requested_mode == UnitMode::Death && mode == UnitMode::Death && clip_end);
                    // A server-confirmed STATE_INVIS unit (external flags) is opacity 0 (no shadow).
                    let invisible = state_flags & crate::map_external_units::EXT_STATE_INVIS != 0;
                    let opacity = if invisible { 0. } else { _ghost_mode.map_or(1., crate::equip::ethereal::visibility) };
                    !crate::map_actor_shadow::unit_casters::on() || self.casters.admit_unit(&self.monstats, renderer_frame, corpse, opacity)
                };
                #[cfg(feature = "map-shadow")]
                {
                    cow.admitted = admitted;
                }
                #[cfg(feature = "map-shadow")]
                if let Some((owner, root)) = hair.filter(|_| admitted && crate::map_actor_shadow::unit_casters::on()) {
                    if cow.pose_skin.is_none() {
                        cow.pose_skin = staged_pose.take().or_else(|| pose_now(&self.set).ok()).map(|p| Arc::new(p.skin));
                    }
                    if let Some(skin) = cow.pose_skin.as_ref() {
                        let root0: &[u8] = match &split_root0 { Some((r0, _)) => &r0[..], None => &b[..] };
                        self.casters.stage_unit(owner, root, &self.monstats, &self.set.casters, &self.set.hair, self.views.as_deref(),
                            &mut cow.caster, root0, skin, palettes.as_ref(), up, renderer_frame);
                    }
                }
                // Keep the actual pose inputs through bank admission. A bind uses the single clip even
                // when a fade key was resolved. The colour-shift body shares the primary GPU pose.
                if trace_hireling {
                    hireling_sample = Some(Box::new(hireling_trace::Sample {
                        requested_mode, mode, clip, raw: raw_time, t, duration: d, fade,
                        from: blend.and_then(|k| k.from), binding, cold: cow.cold_on,
                    }));
                }
                Ok(Some(match split_root0 {
                    Some((root0, bank_offset)) => StagedBank::Shared { root0, bank_offset },
                    None => StagedBank::Full(std::sync::Arc::try_unwrap(b).unwrap_or_else(|a| (*a).clone())),
                }))
            })();
            if new {
                binds.charge(t_new.elapsed().as_secs_f64() * 1000.0);
            }
            match r {
                Ok(None) => {
                    self.skipped_no_donor += 1;
                    self.states.push((id, DrawState::NoDonor));
                }
                Ok(Some(b)) => match b.stage(ring) {
                    Ok((off, root0)) => {
                        cow.staged = Some(off);
                        cow.split_root0 = root0;
                        self.drawn_last_frame += 1;
                        self.states.push((id, DrawState::Ready));
                        if let Some(sample) = hireling_sample {
                            sample.staged(renderer_frame, &self.monstats, id);
                        }
                        if let Some(inventory) = inventory.as_deref_mut()
                            && (cow.skinned.is_some() || cow.physics_driven)
                            && !crate::ragdoll::is_corpse_airborne(id)
                            && let Some(key) = crate::map_external_units::external_key(id)
                            && let Some((uid, generation)) = crate::world_frame::server_unit(key)
                        {
                            #[cfg(feature = "map-shadow")]
                            let shape = generation == crate::shapeshift::SHAPE_SPAWN;
                            #[cfg(not(feature = "map-shadow"))]
                            let shape = false;
                            if !shape {
                                let centre = if cow.physics_driven && matches!(mode, UnitMode::Death | UnitMode::Dead) {
                                    crate::ragdoll::with_global_world(|pw| pw.ragdoll_visual_pos(id))
                                        .unwrap_or([cow.pick_world[12], cow.pick_world[13], cow.pick_world[14]])
                                } else {
                                    [cow.pick_world[12], cow.pick_world[13], cow.pick_world[14]]
                                };
                                let rect = external_bounds::screen_box(&inventory.vp, centre, self.view_h, inventory.size);
                                let supplied = (0..16).find(|&row| crate::map_external_units::mode_from_monmode(row) == Some(mode));
                                inventory.admit(uid, generation, supplied, rect);
                            }
                        }
                        #[cfg(feature = "map-shadow")]
                        if cow.hair.is_some() && self.hair_note.is_empty() {
                            self.hair_drawn_last_frame += 1;
                        }
                        if ambient_fx_on {
                            if mode == UnitMode::Dead {
                                cow.ambient_cache.clear();
                                ambient_fx_drop.push(id);
                            } else {
                                let cw = cow.pick_world;
                                let posed_list = cow.ambient_cache.resolve(
                                    cow.skinned,
                                    cow.physics_driven,
                                    &cw,
                                    cow.pose_skin.as_ref().map(|s| &s[..]),
                                    &self.set.parts(),
                                    &self.ambient_specs,
                                    &self.ambient_part_indices,
                                );
                                for (si, (spec, posed)) in self.ambient_specs.iter().zip(posed_list).enumerate() {
                                    let bone_world = self
                                        .ambient_bone_indices
                                        .get(si)
                                        .copied()
                                        .flatten()
                                        .and_then(|bi| cow.pose_world.as_ref()?.get(bi).copied());
                                    let fx_world = match bone_world {
                                        Some(bw) => d2r_animation::multiply(&spec.local, &d2r_animation::multiply(&bw, &cw)),
                                        None => d2r_animation::multiply(&spec.local, &cw),
                                    };
                                    ambient_fx_poses.push((
                                        (id, spec.key.to_string()),
                                        ActorAmbientFxPose {
                                            program: spec.program.to_string(),
                                            part_entity: spec.part_entity.to_string(),
                                            target_bone: spec.target_bone.map(str::to_string),
                                            world: fx_world,
                                            object_context: spec.context_model.is_some(),
                                            posed,
                                            frame: fx_frame,
                                        },
                                    ));
                                }
                            }
                        }
                        if let Some(pw) = cow.pose_world.as_ref() {
                            let cw = cow.pick_world;
                            #[cfg(feature = "map-viewer")]
                            if self.monstats == "necromage" {
                                if id & companions::FRIENDLY_BIT != 0 {
                                    companions::mage_wrists::stage(&mut cow.mage_wrists, id, &self.set, pw, &cw);
                                } else if let Some(ext_key) = crate::map_external_units::external_key(id) {
                                    companions::mage_wrists::stage_external(&mut cow.mage_wrists, ext_key, &self.set, pw, &cw);
                                }
                            } else if self.monstats == "firegolem" {
                                companions::fire_golem_fx::stage(&mut cow.fire_golem_fx, mode.live(), &self.set, pw, &cw);
                            }
                            if kind_monfx {
                                crate::map_monfx_bones::put(id, &self.monstats, &|n| self.set.bone_index(n), pw, &cw);
                            }
                            for &i in slots {
                                let w = &self.weapons[i];
                                if let Some(sw) = pw.get(w.socket) {
                                    let ww = d2r_animation::multiply(&d2r_animation::multiply(&w.local, sw), &cw);
                                    // The item's effect worlds of this frame (the flame follows them).
                                    for x in &w.vfx {
                                        fx_poses.push(((id, x.vfx.program.clone()), ItemFxPose { world: d2r_animation::multiply(&x.in_item, &ww), frame: fx_frame, hard_kill: x.vfx.hard_kill }));
                                    }
                                    weapon_worlds.push((i, id, ww));
                                }
                            }
                        }
                    }
                    Err(_) => {
                        *ring_full = true;
                        *skipped_ring_full += 1;
                        self.states.push((id, DrawState::RingFull));
                        #[cfg(feature = "map-shadow")]
                        cow.velocity_slot.unstage();
                    }
                },
                Err(e) => {
                    if self.dropped < 8 {
                        println!("906 monster {} unit {id} not drawn this frame: {e:?}", self.monstats);
                    }
                    self.states.push((id, DrawState::Error));
                    self.dropped += 1;
                    cow.gpu = None;
                    cow.cold = None;
                    cow.skinned = None;
                    #[cfg(feature = "map-shadow")]
                    cow.velocity_slot.unstage();
                }
            }
            crate::crowd::add(crate::crowd::Part::RingStage, tc); // Crowd split (timing only)
            self.cows.insert(id, cow);
        }
        // A donor fur root set no bound fur uses any more is dropped.
        #[cfg(feature = "map-shadow")]
        self.fur_roots.retain(|(_, f)| self.cows.values().any(|c| c.hair.as_ref().and_then(|h| h.donor_roots_id()) == Some(f.id)));
        let tail_dirty = dropped_any || any_binding;
        // A tail no unit holds any more is dropped (ids are never reused).
        if !cross_fast && tail_dirty {
            self.tails.retain(|id| self.cows.values().any(|c| c.tail == Some(id)));
        }
        if !fx_poses.is_empty() {
            if let Ok(mut m) = ITEM_FX_POSES.lock() {
                m.extend(fx_poses);
            }
        }
        if !ambient_fx_poses.is_empty() {
            if let Ok(mut m) = ACTOR_AMBIENT_FX_POSES.lock() {
                m.extend(ambient_fx_poses);
            }
        }
        if !view_out.is_empty() || !ambient_fx_drop.is_empty() || !invisible.is_empty() {
            // An unstaged unit's item effects end (as a removed unit's) and start again on re-entry.
            // Likewise a unit hidden by the state invis.
            if !view_out.is_empty() || !invisible.is_empty() {
                if let Ok(mut m) = ITEM_FX_POSES.lock() {
                    m.retain(|(u, _), _| !view_out.contains(u) && !invisible.contains(u));
                }
            }
            if let Ok(mut m) = ACTOR_AMBIENT_FX_POSES.lock() {
                m.retain(|(u, _), _| !view_out.contains(u) && !ambient_fx_drop.contains(u) && !invisible.contains(u));
            }
        }
        let trace_start = std::time::Instant::now();
        for (wi, w) in self.weapons.iter_mut().enumerate() {
            // Every model of the item unit at the same world (the halberd has one).
            #[allow(unused_mut)]
            let mut mine: Vec<_> = weapon_worlds.iter().filter(|(i, _, _)| *i == wi).collect();
            w.drawn_last_frame = mine.len() as u64;
            #[cfg(feature = "map-shadow")]
            w.tinted_now.clear();
            // The placements whose owner has a colour shift (<= 128) stage on the item's key-112 copies
            // with the owner's rows; the rest below as before.
            #[cfg(feature = "map-shadow")]
            if crate::map_cold::held_tint_on() && let Some(item_pipe) = cold.item_pipeline() {
                let mut groups: BTreeMap<u32, Vec<&(usize, UnitId, [f32; 16])>> = BTreeMap::new();
                mine.retain(|entry| {
                    let shift = self.cows.get(&entry.1).and_then(|c| c.tint).filter(|&s| cold.held_cb2(s).is_some());
                    match shift {
                        Some(s) => { groups.entry(s).or_default().push(*entry); false }
                        None => true,
                    }
                });
                for (shift, list) in groups {
                    let Some(cb2) = cold.held_cb2(shift) else { continue };
                    let copy = match w.tinted.entry(shift) {
                        std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
                        std::collections::btree_map::Entry::Vacant(v) => v.insert(w.models.copy(device, false)),
                    };
                    let worlds: Vec<_> = (0..w.model_paths.len()).flat_map(|mi| list.iter().map(move |(_, _, m)| (mi, *m))).collect();
                    let tinted = |b: &[u8]| -> crate::Result<Vec<u8>> {
                        let mut x = bank(b)?;
                        crate::equip::tint::apply_tint_root16(&mut x, &cb2).map_err(crate::Error::Invalid)?;
                        Ok(x)
                    };
                    let mut roots = Vec::new();
                    let capture = w.held_shadow_inputs.is_ok() && crate::held_casters::held_slice0_on();
                    let mut shared = crate::shared_bank::Frame::default();
                    let mut scratch = Vec::new();
                    let r = copy.stage_terrain_with_shared(device, queue, item_pipe, ring, &tinted, windows, terrain, &worlds, 1, &mut shared, &mut scratch, true, capture.then_some((&mut roots, 1)));
                    for (root, (_, id, _)) in roots.into_iter().zip(list.iter()) {
                        if self.cows.get(id).is_some_and(|c| c.admitted) {
                            w.held_tinted_roots.push(root);
                        }
                    }
                    for ((mi, world), (_, id, _)) in worlds.iter().zip(list.iter().cycle()).take(copy.drawn_last_frame) {
                        if let Some(cow) = self.cows.get_mut(id) {
                            cow.pick_items.push((wi, *mi, *world));
                        }
                    }
                    match r {
                        Ok(()) => w.tinted_now.push(shift),
                        Err(e) => {
                            if self.dropped < 8 {
                                println!("906 monster {} tinted attachments (shift {shift}) not drawn this frame: {e:?}", self.monstats);
                            }
                            self.dropped += 1;
                        }
                    }
                }
            }
            if cross_fast && mine.is_empty() && w.models.drawn_last_frame == 0 {
                #[cfg(feature = "map-shadow")]
                { w.held_roots.clear(); w.held_roots.append(&mut w.held_tinted_roots); }
                continue;
            }
            let worlds: Vec<_> = (0..w.model_paths.len()).flat_map(|mi| mine.iter().map(move |(_, _, m)| (mi, *m))).collect();
            let hitch_span = d2r_assets::hitch::span(format!("monster attachment stage {} {}", w.part, w.variant));
            // `stage_terrain`'s defaults, capturing each placement's root-0 row (worlds
            // are model-major: the first `mine.len()` rows are the placements of model 0, one root per placement).
            #[cfg(feature = "map-shadow")]
            let staging_result = {
                let mut roots = Vec::new();
                let capture = w.held_shadow_inputs.is_ok() && crate::held_casters::held_slice0_on();
                let mut shared = crate::shared_bank::Frame::default();
                let mut scratch = Vec::new();
                let r = w.models.stage_terrain_with_shared(device, queue, pipeline, ring, bank, windows, terrain, &worlds, 1, &mut shared, &mut scratch, true, capture.then_some((&mut roots, 1)));
                w.held_roots.clear();
                for (root, (_, id, _)) in roots.into_iter().zip(mine.iter()) {
                    if self.cows.get(id).is_some_and(|c| c.admitted) {
                        w.held_roots.push(root);
                    }
                }
                w.held_roots.append(&mut w.held_tinted_roots); // The tinted placements cast too
                r
            };
            #[cfg(not(feature = "map-shadow"))]
            let staging_result = w.models.stage_terrain(device, queue, pipeline, ring, bank, windows, terrain, &worlds);
            // stage_terrain submits a prefix of worlds in order, including on a full ring.
            for ((mi, world), (_, id, _)) in worlds.iter().zip(mine.iter().cycle()).take(w.models.drawn_last_frame) {
                if let Some(cow) = self.cows.get_mut(id) {
                    cow.pick_items.push((wi, *mi, *world));
                }
            }
            drop(hitch_span);
            if let Err(e) = staging_result {
                if self.dropped < 8 {
                    println!("906 monster {} attachments not drawn this frame: {e:?}", self.monstats);
                }
                self.dropped += 1;
            }
        }
        crate::frame_trace::add_since(crate::frame_trace::Slot::CowWeaponsNs, trace_start);
        crate::crowd::add(crate::crowd::Part::Attachments, trace_start); // Crowd split (timing only)
        (view_out.len(), tail_dirty)
    }

    fn record(&self, pass: &mut wgpu::RenderPass<'_>, looks: &appearance::Bodies) {
        let default_mask = if self.body_tier == 0 { looks.default_mask(&self.monstats) } else { None };
        for (id, c) in self.cows.iter() {
            if let (Some(g), Some(off)) = (&c.gpu, c.staged) {
                // The draws the unit's body does not show (empty for a plain set and companion tiers).
                let skip: &[(usize, u32)] = default_mask.map_or(&[], |dm| looks.mask_for(dm, *id).draws.as_slice());
                #[cfg(feature = "map-viewer")]
                let opaque_mask = ghostly::opaque_mask(skip, c.ghost.covers());
                #[cfg(feature = "map-viewer")]
                let skip = opaque_mask.as_ref();
                // The chilled unit's key-8 body instead of the Standard body.
                match (&c.cold, c.cold_on) {
                    (Some(cold), true) => cold.record_except(pass, c.split_root0, off, skip), // hitch HOOK (crowd cut 1); bestiaryreuse HOOK: mask
                    _ => match c.split_root0 { Some(r0) => g.record_split_except(pass, r0, off, skip), None => g.record_except(pass, off, skip) }, // hitch HOOK (crowd cut 1); bestiaryreuse HOOK: mask
                }
                // Fur prepass + opaque fur after the body, as the player (map_actor record).
                #[cfg(feature = "map-shadow")]
                if let (Some(h), true) = (&c.hair, self.hair_note.is_empty()) {
                    #[cfg(feature = "map-viewer")]
                    if c.ghost.hair_active { continue; }
                    h.record(pass);
                }
            }
        }
        for w in &self.weapons {
            w.models.record(pass);
            // The colour-shifted owners' placements (key-112 copies staged this frame).
            #[cfg(feature = "map-shadow")]
            for shift in &w.tinted_now {
                if let Some(copy) = w.tinted.get(shift) {
                    copy.record(pass);
                }
            }
        }
    }

    fn receipt(&self) -> Value {
        let cow = self.monstats == "hellbovine";
        // Two objects (the json! macro recursion limit), merged below.
        let mut body = json!({"monstats": self.monstats, "entity": self.entity, "variant": self.body_variant, "lod": 0, "rootScale": self.scale, "meshes": self.set.mesh_count(), "palette": self.palette.receipt,
            "clipSeconds": COW_CLIPS.iter().map(|c| (c.to_string(), self.set.duration(c).ok())).collect::<BTreeMap<_, _>>(),
            "hairMeshes": self.set.hair.len(),
            "hairDefaultMaps": self.set.hair.iter().flat_map(|m| m.groups.iter().map(move |g| (m, g))).flat_map(|(m, g)| g.maps.iter().filter(|(_, p)| p.as_str() == d2r_map::generation::model_import::MISSING_MAP_TEXTURE).map(move |(u, p)| json!({"mesh": m.name, "first": g.first_index, "usage": u, "bound": p}))).collect::<Vec<_>>(),
            "hairRule": "STATED (wiki Technical/Model part admission 2d): a hair map name with no Maps entry binds data/hd/global/textures/black4x4_alb.texture; each unit has its own HairGpu (depth prepass + opaque, as the player); the weighted pass 0x2 by furWeighted",
            "hairNote": self.hair_note, "hairBinds": self.hair_binds, "hairBindMs": self.hair_bind_ms, "hairDrawnLastFrame": self.hair_drawn_last_frame, "skinGroupsAsStandard": self.set.skin.len(), "withheldGroups": self.set.withheld, "footprintHd": self.footprint_hd,
            "instances": self.cows.len(), "banksPerUnit": self.banks_per_unit, "drawnLastFrame": self.drawn_last_frame, "skippedNoDonor": self.skipped_no_donor, "dropped": self.dropped,
            "shared": "one ActorSet (skeleton, meshes, clips, textures) and one uploaded texture set for all units of the kind; per unit only the skinned vertex buffer + bind state"});
        let weapon_drawn = weapon_drawn_counts(self.weapons.iter().map(|w| (w.part.as_str(), w.variant.as_str(), w.drawn_last_frame)));
        let attachments = json!({
            "weapons": self.weapons.iter().map(|w| json!({"part": w.part, "variant": w.variant, "item": w.item, "models": w.model_paths, "socket": w.socket_name, "local": w.local, "instances": w.models.receipt(), "effects": w.vfx.iter().map(|x| json!({"entity": x.vfx.entity, "program": x.vfx.program, "targetBone": x.vfx.target_bone, "local": x.vfx.local, "inItem": x.in_item, "hardKillOnDestroy": x.vfx.hard_kill})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "weaponChoice": if !self.weapon_seeded { "forced by D2R_COW_WEAPON" } else if cow { "seeded: each cow's RH component, SOURCE rule (classic reference D2MOO MONSTER_SetComponents per-slot branch: Hell Bovine TotalPieces 2 outside a palette level), HOST seed splitmix64(map seed, unit id)" } else { "seeded: each unit's RH and SH components, SOURCE rule (classic reference D2MOO MONSTER_SetComponents per-slot branch), HOST seed splitmix64(map seed, unit id); regional component variants (TotalPieces > 2) not modelled" },
            "weaponRule": "local(attachmentTransform; empty = identity) x socket bone world (override bone, else rhand R_weapon_attach / shield shield_attach) x unit world, as the human-approved first cow still (2026-11-06) and the approved Fallen torch placement (FX174); orientToward and the item root rotation UNRESOLVED, not applied",
            "weaponDrawnLastFrame": weapon_drawn, "weaponUnmatched": self.weapon_unmatched, "attachmentWithheld": self.attachment_withheld,
            "weaponNote": self.weapon_note,
            "open": ["two-hand orientation toward L_weapon_attach UNRESOLVED (not applied)", "weapon choice: rule SOURCE (classic reference, not proven for current D2R), seed HOST POLICY; regional component variants of a palette level not modelled", "body part variants: every part draws lit (HOST POLICY; the HD/TR/LG.. components do not choose part variants yet)", "clip crossfades UNRESOLVED (hard cuts)", "fur weighted pass 0x2: one OIT pair shared by all units is HOST POLICY (sharing across units UNRESOLVED)", "Standard program substitutions as map_actor"]});
        if let (Some(b), Value::Object(a)) = (body.as_object_mut(), attachments) {
            b.extend(a);
        }
        body
    }
}

impl Cows {
    /// Load the installed Hell Bovine once; returns the renderer and the kind with the installed
    /// clip durations. `ring_windows` = units per frame of the own ring (max alive + max corpses).
    pub fn load(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, kind: UnitKind, ring_windows: u32) -> std::result::Result<(Self, UnitKind), String> {
        let (c, mut kinds) = Self::load_kinds(read, vec![kind], ring_windows);
        match kinds.pop() {
            Some(k) => Ok((c, k)),
            None => Err(c.withheld.iter().map(|(k, e)| format!("{k}: {e}")).collect::<Vec<_>>().join("; ")),
        }
    }

    /// kinds: load every kind once (one actor set per kind); returns the renderer and the loaded kinds with their
    /// installed clip durations. A kind that fails is WITHHELD (listed in `withheld` with the reason); the others draw.
    pub fn load_kinds(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, kinds: Vec<UnitKind>, ring_windows: u32) -> (Self, Vec<UnitKind>) {
        let mut loaded = vec![];
        let mut out = vec![];
        let mut withheld = vec![];
        for k in kinds {
            let name = k.monstats.clone();
            #[cfg(feature = "map-viewer")]
            if companions::vines::is_vine(&name) {
                match companions::vines::load(read,k) {Ok(k)=>out.push(k),Err(e)=>withheld.push((name,e))}
                continue;
            }
            match KindActors::load(read, k) {
                Ok((a, k)) => {
                    loaded.push(a);
                    out.push(k);
                }
                Err(e) => withheld.push((name, e)),
            }
        }
        let per_unit = loaded.iter().map(|k| k.banks_per_unit).max().unwrap_or(1);
        let mut base_kind_index = HashMap::with_capacity(loaded.len());
        for (i, k) in loaded.iter().enumerate() {
            if k.body_tier == 0 {
                base_kind_index.entry(k.monstats.clone()).or_insert(i);
            }
        }
        let s = Self {
            #[cfg(feature = "map-viewer")]
            ranked_bodies: Vec::new(),
            #[cfg(feature = "map-viewer")]
            ghost_targets: None,
            kinds: loaded,
            base_kind_index,
            stage_buckets: Vec::new(),
            shared_tails: Default::default(),
            sb_scratch: Vec::new(),
            external_body_probe: Default::default(),
            appearance: Default::default(),
            withheld,
            drawn_last_frame: 0,
            skipped_ring_full: 0,
            skipped_no_donor: 0,
            dropped: 0,
            ring: None,
            ring_windows: per_unit * ring_windows.max(1),
            body_inventory: None,
            frame: 0,
            hair_drawn_last_frame: 0,
            #[cfg(feature = "map-particles")]
            fur_weighted: None,
            fur_weighted_note: if std::env::var(COW_FUR_WEIGHTED_ENV).is_ok_and(|v| v == "0") { format!("{COW_FUR_WEIGHTED_ENV}=0: weighted fur off") } else { String::new() },
            fur_weighted_reported: false,
            fur_weighted_cows_last_frame: 0,
            fur_weighted_draws_last_frame: 0,
            count: DrawCount::default(),
            count_line_at: None,
            slow_lines: 0,
            held_count: 0,
            binds_last: (0, 0, 0.0),
            binds_second: (0, 0, 0.0),
            cold: crate::map_cold::ColdBodies::new(read),
            posted: None,
            belt: None,
            upload_push: false,
            upload_pending: None,
            upload_taken: false,
            view: None,
            view_skipped: 0,
            on_demand: None,
            held_items: Default::default(), // item 6
            areas: Default::default(),
        };
        (s, out)
    }

    /// Posts this frame's preskin jobs of every kind (the same jobs each kind's
    /// `stage` would run in `preskin`) to the workers pool, so they run while the host stages other things;
    /// `stage` joins them. Call after the unit tick of the frame and before `stage`. Results are used only where their
    /// (clip, t) is the unit's at `stage`; otherwise the sequential call runs. `D2R_PRESKIN_POST=0` off.
    /// The frame's camera (row-vector view and projection, as `window_in_frustum`); call
    /// once per frame before `post` and `stage`. Units whose box lies outside it are not staged. Off with
    /// `D2R_VIEW_STAGE=0`.
    pub fn set_view(&mut self, view: &crate::map_viewer::M4, projection: &crate::map_viewer::M4) {
        self.external_body_probe.view(view, projection);
        self.view = view::on().then(|| view::View::new(view, projection));
    }

    fn push_kind(&mut self, mut kind: KindActors) {
        kind.used = self.areas.loaded_now();
        let idx = self.kinds.len();
        if kind.body_tier == 0 {
            self.base_kind_index.entry(kind.monstats.clone()).or_insert(idx);
        }
        self.kinds.push(kind);
    }

    fn base_kind_idx(&self, monstats: &str) -> Option<usize> {
        self.base_kind_index.get(monstats).copied()
    }

    #[cfg(feature = "map-viewer")]
    fn kind_idx(&self, monstats: &str, tier: u8) -> Option<usize> {
        if tier == 0 {
            self.base_kind_index.get(monstats).copied()
        } else {
            self.kinds.iter().position(|k| k.monstats == monstats && k.body_tier == tier)
        }
    }

    pub fn post(&mut self) {
        self.posted = None; // a ticket never joined finishes here first
        if !cow_parallel() || !crate::preskin::post_on() || self.kinds.is_empty() {
            return;
        }
        let kinds = &self.kinds;
        let base_kind_index = &self.base_kind_index;
        let mut units: Vec<(usize, UnitId, UnitMode, f32, [f32; 3])> = crate::map_units::with_units(|r| {
            r.units()
                .iter()
                .filter_map(|u| {
                    let ki = base_kind_index.get(u.monstats.as_str()).copied()?;
                    Some((ki, u.id, u.mode, u.clip_t, u.pos))
                })
                .collect()
        });
        #[cfg(feature = "map-viewer")]
        units.extend(
            companions::render_units(|u, _, id| {
                let tier = companions::raise_skeleton::body_tier(u);
                let ki = if tier == 0 {
                    base_kind_index.get(u.monstats.as_str()).copied()
                } else {
                    kinds.iter().position(|k| k.monstats == u.monstats && k.body_tier == tier)
                };
                ki.map(|ki| (ki, id, u.mode, u.clip_t, u.pos))
            })
            .into_iter()
            .flatten(),
        );
        // The external units get posted pose jobs like the registry units.
        let (external, over, fades) = crate::map_external_units::with_external_units(|store| {
            let rows = store.render_units(|u, id, _| {
                base_kind_index
                    .get(u.monstats.as_str())
                    .copied()
                    .map(|ki| (ki, id, u.mode, u.clip_t, u.pos))
            });
            (rows, store.clips(), store.fades())
        });
        units.extend(external.into_iter().flatten());
        let view = self.view; // No job for a unit the frame will not stage
        let mut belt = self.belt.as_mut();
        let jobs: Vec<crate::preskin::OwnedJob<UnitId>> = units
            .into_iter()
            .filter_map(|(ki, id, requested_mode, t, pos)| {
                let k = &kinds[ki];
                if view.is_some_and(|v| !v.sees(pos, k.view_h)) {
                    return None;
                }
                // A unit not bound yet gets a pose-only job when its kind is drawn by the key-4 GPU skin
                // (its first bind takes the posted pose: the first pose off the frame thread); else bound units only.
                let cow = k.cows.get(&id).filter(|c| c.gpu.is_some());
                if cow.is_none() && !crate::map_actor::gpuskin::skips_cpu_skin(&k.set) {
                    return None;
                }
                let (mode, clip) = drawn_clip(requested_mode, over.get(&id).copied(), |c| k.set.duration(c).is_ok());
                let d = k.set.duration(clip).ok()?;
                let t = cow_clip_t_for(requested_mode, mode, t, d);
                // Only a bound unit blends at its stage; a first bind takes the plain pose.
                let blend = cow.and_then(|_| k.fade_key(clip, t, fades.get(&id).copied()));
                preskin_wants(cow.and_then(|c| c.skinned), clip, t, blend.as_ref()).then(|| {
                    let ahead = cow.zip(belt.as_deref_mut()).and_then(|(cow, belt)| k.palettes_ahead(cow, requested_mode, belt));
                    (id, k.set.clone(), clip, t, blend, ahead)
                })
            })
            .collect();
        self.posted = Some(crate::preskin::post(jobs));
    }

    /// Pose and stage every unit of the registry for this frame (each with its kind's actor set).
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>,
    ) {
        self.stage_world(device, queue, pipeline, bank, windows, terrain, hair,
            #[cfg(feature = "map-viewer")] None);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_world(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &StandardPipeline,
        bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
        hair: Option<(&crate::precise_stage::PreciseOwner, &std::path::Path)>,
        #[cfg(feature = "map-viewer")] ghost_frame: Option<&ghostly::Frame<'_>>,
    ) {
        let body_view = self.external_body_probe.start_stage();
        // hitch HOOK (crowd cut 8) INVARIANT guard: the encoder taken in the last frame was not confirmed submitted
        // (its copies may be lost): no skipped-write tracker can be trusted, so every unit binds again (full writes).
        let upload_reset = std::mem::take(&mut self.upload_taken);
        if upload_reset {
            println!("906 hitch crowd cut 8 INVARIANT BROKEN: the taken upload encoder was not confirmed submitted before this stage; every unit binds again (full writes)");
            for k in &mut self.kinds {
                for c in k.cows.values_mut() {
                    c.gpu = None;
                    c.cold = None;
                    c.skinned = None;
                    #[cfg(feature = "map-shadow")]
                    {
                        c.hair = None;
                        c.caster = None;
                    }
                }
                #[cfg(feature = "map-shadow")]
                k.fur_roots.clear();
            }
            if let Some(b) = self.belt.as_mut() {
                b.recall();
            }
        }
        if self.ring.is_none() {
            match BankRing::new(device, COW_RING_FRAMES, self.ring_windows) {
                Ok(r) => self.ring = Some(r),
                Err(e) => {
                    if self.dropped < 8 {
                        println!("906 monster cows: own bank ring not created ({e:?}); nothing drawn");
                    }
                    self.dropped += 1;
                    return;
                }
            }
        }
        let Some(mut ring) = self.ring.take() else { return };
        let stage_start = std::time::Instant::now();
        self.frame += 1;
        // The furred kinds' fur prepared on a worker from the first stage (the first priming frame).
        #[cfg(feature = "map-shadow")]
        if let Some((owner, root)) = hair {
            crate::fur_ready::start_once(owner, root, || self.kinds.iter().filter(|k| k.hair_note.is_empty()).map(|k| (k.monstats.clone(), k.set.clone())).collect());
        }
        // Every kind's and attachment's texture set uploaded on a worker from the first stage.
        // The key-4 skin pipeline and every kind's shared key-4 meshes made on a
        // worker from the first stage, not at the first monster's bind on the frame thread. D2R_GPUSKIN_AHEAD=0 off.
        #[cfg(feature = "map-shadow")]
        crate::map_actor::gpuskin::start_ahead(device, pipeline, || self.kinds.iter().map(|k| k.set.clone()).collect());
        #[cfg(all(feature = "map-shadow", feature = "iridia-adapter"))]
        crate::map_actor::gpuskin::start_alpha_ahead(device, pipeline);
        // With the pipeline made before these kinds, their key-4 meshes on a worker (once per set).
        #[cfg(feature = "map-shadow")]
        if crate::map_actor::gpuskin::on() && self.kinds.iter().any(|k| !k.skin4_warmed) {
            let mut any_pending = false;
            for k in &mut self.kinds {
                if !k.skin4_warmed {
                    if crate::map_actor::gpuskin::skips_cpu_skin(&k.set) {
                        k.skin4_warmed = true;
                    } else {
                        any_pending = true;
                    }
                }
            }
            if any_pending {
                crate::map_actor::gpuskin::warm_kinds(device, || {
                    self.kinds.iter().filter(|k| !k.skin4_warmed).map(|k| k.set.clone()).collect()
                });
            }
        }
        if let Some(ahead) = crate::views_ahead::for_device(device) {
            ahead.start_once(|| {
                let mut jobs: Vec<_> = self.kinds.iter()
                    .map(|kind| (kind.monstats.clone(), Arc::clone(&kind.set.textures)))
                    .collect();
                for kind in &self.kinds {
                    for weapon in &kind.weapons {
                        jobs.extend(weapon.models.texture_sets());
                    }
                }
                jobs
            });
        }
        // The starters above ran once for the kinds loaded so far; a kind loaded on
        // demand from now on makes the same three on its loader thread (on_demand "Warm-up").
        self.supply_warm(device, hair);
        // The key-8 pipeline once translated; per-frame tint count.
        { let _h = d2r_assets::hitch::span("monster cold ready"); self.cold.ready(device, pipeline); } // Span
        self.cold.variant_skin_ahead(device, || self.kinds.iter().find(|k| k.set.shaders.is_some()).map(|k| k.set.clone()));
        self.cold.begin_frame();
        ring.begin_frame(self.frame);
        self.appearance.begin_frame(); // This frame's unit masks
        let mut tc = std::time::Instant::now(); // Crowd split (timing only)
        let mut identities = Vec::new();
        let kinds = &self.kinds;
        let base_kind_index = &self.base_kind_index;
        let mut units: Vec<(KindRef, u8, StagedUnit)> = crate::map_units::with_units(|r| {
            r.units()
                .iter()
                .map(|u| {
                    let k = r.kind(u.kind);
                    identities.push((u.id, if u.live() { u.life_generation } else { u.corpse_death }));
                    let ki = base_kind_index.get(u.monstats.as_str()).copied();
                    let hd = u
                        .component_code(k, COMPONENT_HD)
                        .map(String::from)
                        .or_else(|| ki.and_then(|i| kinds[i].default_attachments.hd.clone()));
                    let kref = match ki {
                        Some(i) => KindRef::Loaded(i),
                        None => KindRef::Unloaded(u.monstats.clone()),
                    };
                    (
                        kref,
                        0,
                        StagedUnit {
                            id: u.id,
                            pos: u.pos,
                            facing: u.facing,
                            mode: u.mode,
                            clip_t: u.clip_t,
                            hd,
                            rh: u.component_code(k, COMPONENT_RH).map(String::from),
                            lh: u.component_code(k, COMPONENT_LH).map(String::from),
                            sh: u.component_code(k, COMPONENT_SH).map(String::from),
                            ghost_mode: None,
                            state_flags: 0,
                            color_shift: None,
                        },
                    )
                })
                .collect()
        });
        #[cfg(feature = "map-viewer")]
        let mut ranked_wants: Vec<(String, u8)> = Vec::new();
        #[cfg(feature = "map-viewer")]
        units.extend(companions::render_units(|u, k, id| {
            let tier = companions::raise_skeleton::body_tier(u);
            if tier != 0 {
                ranked_wants.push((u.monstats.clone(), tier));
            }
            let base_ki = base_kind_index.get(u.monstats.as_str()).copied();
            let ki = if tier == 0 {
                base_ki
            } else {
                kinds.iter().position(|ka| ka.monstats == u.monstats && ka.body_tier == tier)
            };
            let hd = u
                .component_code(k, COMPONENT_HD)
                .map(String::from)
                .or_else(|| base_ki.and_then(|i| kinds[i].default_attachments.hd.clone()));
            let kref = match ki {
                Some(i) => KindRef::Loaded(i),
                None => KindRef::Unloaded(u.monstats.clone()),
            };
            (
                kref,
                tier,
                StagedUnit {
                    id,
                    pos: u.pos,
                    facing: u.facing,
                    mode: u.mode,
                    clip_t: u.clip_t,
                    hd,
                    rh: u.component_code(k, COMPONENT_RH).map(String::from),
                    lh: u.component_code(k, COMPONENT_LH).map(String::from),
                    sh: u.component_code(k, COMPONENT_SH).map(String::from),
                    ghost_mode: None,
                    state_flags: 0,
                    color_shift: None,
                },
            )
        }));
        // The externally supplied units (crate::map_external_units), same kinds and shared sets;
        // never in the registry, so no simulation, hold or corpse bookkeeping touches them.
        // The selected appearance (unit mask kept for record, RH / LH / SH codes; appearance).
        // Without parts: the kind's default body and the supplier's own codes, as before.
        let looks = &mut self.appearance;
        let mut held_wants = Vec::new();
        let states_on = crate::map_external_units::monster_states_on();
        let cross_on = cow_shared_cross_on();
        let (external, supplier_stamp, cross_fades, cross_clips) = crate::map_external_units::with_external_units(|store| {
            let stamp = body_view.as_ref().map(|_| (store.revision(), store.len()));
            let rows = store.render_units(|u, id, facing| {
                let ki = base_kind_index.get(u.monstats.as_str()).copied();
                let kind = ki.map(|i| &kinds[i]);
                let hd = head_attachment_code(kind, u.parts.as_deref());
                let (rh, lh, sh) = looks.unit(&u.monstats, id, u.parts.as_ref(), u.rh.clone(), u.sh.clone());
                let (rh, lh, sh) = held_item::hands_for_kind(kind, &u.monstats, id, rh, lh, sh, &mut held_wants);
                let state_flags = if states_on {
                    crate::map_external_units::external_key(id).map_or(0, |k| store.state_flags(k))
                } else {
                    0
                };
                let kref = match ki {
                    Some(i) => KindRef::Loaded(i),
                    None => KindRef::Unloaded(u.monstats.clone()),
                };
                (
                    kref,
                    0,
                    StagedUnit {
                        id,
                        pos: u.pos,
                        facing,
                        mode: u.mode,
                        clip_t: u.clip_t,
                        hd,
                        rh,
                        lh,
                        sh,
                        ghost_mode: u.ghostly_mode,
                        state_flags,
                        color_shift: u.color_shift,
                    },
                )
            });
            let fades = if cross_on { store.fades() } else { HashMap::new() };
            let clips = if cross_on { store.clips() } else { HashMap::new() };
            (rows, stamp, fades, clips)
        });
        units.extend(external);
        self.request_held(held_wants);
        #[cfg(feature = "map-viewer")]
        {
            let kinds_before = self.kinds.len();
            self.prepare_ranked_bodies(ranked_wants.iter().map(|(kind, tier)| (kind.as_str(), *tier)));
            if self.kinds.len() != kinds_before {
                for (kref, tier, _) in &mut units {
                    if let KindRef::Unloaded(m) = kref
                        && let Some(ki) = self.kind_idx(m, *tier)
                    {
                        *kref = KindRef::Loaded(ki);
                    }
                }
            }
        }
        #[cfg(feature = "map-viewer")]
        let revived = companions::revive_color_ids();
        tc = crate::crowd::add(crate::crowd::Part::Snapshot, tc); // Crowd split (timing only)
        let mut ring_full = false;
        let mut skipped_ring_full = 0u64;
        let fast = cow_stage_fast_on();
        // A unit the kind stage leaves out for the view (outside it, bound) stages no bank and takes no ring window.
        // D2R_ADMIT_VIEW=0: every unit is counted.
        let view = self.view.as_ref().filter(|_| admit_view_on());
        let counted = |k: &KindActors, id: UnitId, pos: [f32; 3]| {
            view.is_none_or(|v| {
                staged_view(v.sees(pos, k.view_h), k.cows.get(&id).is_some_and(|c| c.gpu.is_some()), || {
                    prebind_on() && v.sees(pos, k.view_h * PREBIND_SCALE)
                })
            })
        };
        let total_units = units.len();
        let admission: Vec<(UnitId, DrawClass, u32)> = units
            .iter()
            .filter_map(|(kref, _, u)| {
                let KindRef::Loaded(ki) = *kref else { return None };
                let k = &self.kinds[ki];
                counted(k, u.id, u.pos).then_some((u.id, DrawClass::of(u.mode), k.banks_per_unit))
            })
            .collect();
        let refused = admit(&admission, ring.capacity());
        let reg_empty = identities.is_empty();
        let due = self.count_line_at.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
        let need_classes = !fast || !reg_empty || due || self.held_count != 0 || self.frame == 1;
        let classes: Vec<(UnitId, String, DrawClass)> = if need_classes {
            units
                .iter()
                .map(|(kref, _, u)| {
                    let name = match kref {
                        KindRef::Loaded(ki) => self.kinds[*ki].monstats.clone(),
                        KindRef::Unloaded(m) => m.clone(),
                    };
                    (u.id, name, DrawClass::of(u.mode))
                })
                .collect()
        } else {
            Vec::new()
        };
        tc = crate::crowd::add(crate::crowd::Part::Admission, tc); // Crowd split (timing only)
        // The jobs posted by `post` (every kind), joined here and handed to each kind.
        let preskin_start = std::time::Instant::now();
        let mut joined = self.posted.take().map(|p| p.join());
        crate::frame_trace::add_since(crate::frame_trace::Slot::CowPreskinNs, preskin_start);
        crate::crowd::add(crate::crowd::Part::PreskinJoin, tc); // Crowd split (timing only)
        // The posed vertices, root16 and fur writes of every cow of every kind into one
        // staging belt, copied by one command buffer submitted after the ring flush below. D2R_UPLOAD=0 off.
        let mut belt = self.belt.take();
        self.view_skipped = 0;
        let mut binds = NewBinds::new(NewBinds::budget_from_env());
        // Single-pass O(U) bucketing by kind index + skip empty inactive kinds
        // instead of O(K * U) scanning/cloning `units` and allocating empty `pre` HashMaps
        // (`D2R_COWS_SCRATCH=0`: legacy per-kind filter loop).
        static COWS_SCRATCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let cows_scratch = *COWS_SCRATCH.get_or_init(|| {
            std::env::var("D2R_COWS_SCRATCH").map_or(true, |v| v.trim() != "0")
        });
        let mut cross_frame = crate::shared_bank::Frame::default();
        let cross_highlighted = if cross_on { crate::corpse::highlighted_id() } else { None };
        let mut any_tail_dirty = upload_reset;
        let up = if cows_scratch {
            let mut by_kind = std::mem::take(&mut self.stage_buckets);
            if by_kind.len() < self.kinds.len() {
                by_kind.resize_with(self.kinds.len(), Vec::new);
            }
            for bucket in &mut by_kind {
                bucket.clear();
            }
            for (kref, _, u) in units {
                if let KindRef::Loaded(ki) = kref {
                    by_kind[ki].push(u);
                }
            }
            let has_active = self.kinds.iter().zip(by_kind.iter()).any(|(k, mine)| {
                !(mine.is_empty() && k.cows.is_empty() && k.states.is_empty() && k.drawn_last_frame == 0 && k.hair_drawn_last_frame == 0)
            });
            let mut up = has_active.then(|| crate::upload::Writer::open(&mut belt, device, queue));
            for (k, mine) in self.kinds.iter_mut().zip(by_kind.iter_mut()) {
                if mine.is_empty() && k.cows.is_empty() && k.states.is_empty() && k.drawn_last_frame == 0 && k.hair_drawn_last_frame == 0 {
                    continue;
                }
                let Some(writer) = up.as_mut() else { continue };
                let cross_arg = cross_on.then_some((
                    &mut cross_frame,
                    &mut self.shared_tails,
                    &mut self.sb_scratch,
                    cross_highlighted,
                    &cross_fades,
                    &cross_clips,
                ));
                let (skipped, tail_dirty) = k.stage(
                    device, queue, pipeline, bank, windows, terrain, hair, &mut ring, &mut self.cold,
                    #[cfg(feature = "map-viewer")] &revived,
                    #[cfg(feature = "map-viewer")] ghost_frame,
                    #[cfg(feature = "map-viewer")] &mut self.ghost_targets,
                    mine, &mut ring_full, &mut skipped_ring_full, joined.as_mut(), writer, &refused,
                    self.view.as_ref(), self.frame, &mut binds, self.body_inventory.as_mut(), cross_arg,
                );
                self.view_skipped += skipped;
                any_tail_dirty |= tail_dirty;
            }
            self.stage_buckets = by_kind;
            up
        } else {
            let mut up = (!self.kinds.is_empty()).then(|| crate::upload::Writer::open(&mut belt, device, queue));
            for (ki, k) in self.kinds.iter_mut().enumerate() {
                let mut mine: Vec<StagedUnit> = units
                    .iter()
                    .filter_map(|(kref, _, u)| matches!(*kref, KindRef::Loaded(i) if i == ki).then(|| u.clone()))
                    .collect();
                let Some(writer) = up.as_mut() else { continue };
                let cross_arg = cross_on.then_some((
                    &mut cross_frame,
                    &mut self.shared_tails,
                    &mut self.sb_scratch,
                    cross_highlighted,
                    &cross_fades,
                    &cross_clips,
                ));
                let (skipped, tail_dirty) = k.stage(
                    device, queue, pipeline, bank, windows, terrain, hair, &mut ring, &mut self.cold,
                    #[cfg(feature = "map-viewer")] &revived,
                    #[cfg(feature = "map-viewer")] ghost_frame,
                    #[cfg(feature = "map-viewer")] &mut self.ghost_targets,
                    &mut mine, &mut ring_full, &mut skipped_ring_full, joined.as_mut(), writer, &refused,
                    self.view.as_ref(), self.frame, &mut binds, self.body_inventory.as_mut(), cross_arg,
                );
                self.view_skipped += skipped;
                any_tail_dirty |= tail_dirty;
            }
            up
        };
        if cross_on && any_tail_dirty {
            let kinds = &self.kinds;
            self.shared_tails.retain(|id| kinds.iter().any(|k| k.cows.values().any(|c| c.tail == Some(id))));
        }
        // mesh_layers: each unit's body mask under its mesh layer state.
        for k in self.kinds.iter().filter(|k| k.body_tier == 0 && k.layers.is_some()) {
            for (id, c) in &k.cows {
                self.appearance.layered(&k.monstats, *id, c.layers.key());
                if appearance::trace_on() && c.staged.is_some() && let Some(drawn) = self.appearance.drawn_layers(&k.monstats, *id) {
                    appearance::trace(*id, c.layers.key(), drawn);
                }
            }
        }
        appearance::hide_fur(&self.appearance, &mut self.kinds); // The units' fur masks
        self.skipped_ring_full += skipped_ring_full;
        self.drawn_last_frame = self.kinds.iter().map(|k| k.drawn_last_frame).sum();
        self.hair_drawn_last_frame = self.kinds.iter().map(|k| k.hair_drawn_last_frame).sum();
        self.skipped_no_donor = self.kinds.iter().map(|k| k.skipped_no_donor).sum();
        self.dropped = self.kinds.iter().map(|k| k.dropped).sum();
        tc = std::time::Instant::now(); // Crowd split (timing only)
        let used = (ring.flush(queue) / crate::map_terrain::BANK_BYTES) as u32;
        tc = crate::crowd::add(crate::crowd::Part::RingFlush, tc); // Crowd split (timing only)
        let upload_start = std::time::Instant::now();
        // A host that takes the copy encoder submits it before the frame's segments.
        if let Some(e) = self.upload_pending.take() {
            queue.submit([e.finish()]); // not taken by the host since the last stage: submitted here, before this stage's copies
        }
        if let Some(up) = up {
            if self.upload_push && crate::shared_bank::upload_push_on() {
                self.upload_pending = up.finish_deferred();
            } else {
                up.finish(queue);
            }
        }
        self.belt = belt;
        crate::frame_trace::add_since(crate::frame_trace::Slot::UploadNs, upload_start);
        tc = crate::crowd::add(crate::crowd::Part::Flush, tc); // Crowd split (timing only)
        // The draw count of this stage and its console line once per second while monsters exist.
        let need_states = !fast
            || !reg_empty
            || due
            || self.held_count != 0
            || self.frame == 1
            || crate::world_frame::monster_admission::enabled();
        if need_states {
            let states: HashMap<UnitId, DrawState> = self.kinds.iter().flat_map(|k| k.states.iter().copied()).collect();
            if crate::world_frame::monster_admission::enabled() {
                use crate::world_frame::monster_admission::{Phase, note};
                for (&id, &state) in &states {
                    if state == DrawState::OutsideView {
                        continue; // The stage noted it as "outside_frustum"
                    }
                    if let Some(key) = crate::map_external_units::external_key(id) {
                        note(key, Phase::Render, state.reason(), format_args!("renderer_frame={}", self.frame));
                    }
                }
            }
            if !fast || !reg_empty {
                crate::corpse::set_drawn(identities.into_iter().filter(|(id,_)| states.get(id) == Some(&DrawState::Ready)));
            }
            if need_classes {
                self.count = DrawCount::build(&classes, &states, used, ring.capacity());
            }
            if !fast || !reg_empty || self.held_count != 0 || self.frame == 1 {
                // The units this stage saw are released, its frame-side pending living units held.
                let held = if draw_hold_on() { held_units(&classes, &states) } else { vec![] };
                let seen: Vec<UnitId> = classes.iter().map(|c| c.0).collect();
                let hold = draw_hold_on();
                self.held_count = crate::map_units::with_units(|r| {
                    r.hold_new(hold);
                    r.set_draw_held(&seen, &held)
                });
            }
        }
        crate::crowd::add(crate::crowd::Part::Bookkeeping, tc); // Crowd split (timing only)
        crate::shared_bank::donor_stage_end(self.drawn_last_frame); // The A/B stage count
        if let Some(l) = crate::crowd::end_stage(stage_start, self.drawn_last_frame) { // Crowd split (timing only)
            println!("{l}");
        }
        self.binds_last = (binds.binds, binds.deferred, binds.spent_ms);
        self.binds_second.0 += binds.binds;
        self.binds_second.1 = self.binds_second.1.max(binds.deferred);
        self.binds_second.2 = self.binds_second.2.max(binds.spent_ms);
        self.ring = Some(ring);
        let ms = stage_start.elapsed().as_secs_f64() * 1000.0;
        if ms >= SLOW_STAGE_MS && self.slow_lines < SLOW_STAGE_LINES {
            self.slow_lines += 1;
            let binds: Vec<String> = self.kinds.iter().filter(|k| k.binds > 0).map(|k| format!("{} {}{}", k.monstats, k.binds, if k.first_upload { " + first texture upload" } else { "" })).collect();
            println!(
                "906 monster stage slow frame {}: {ms:.1} ms for {} units ({} ready); first binds {:?} (diagnostics for hitch, at least {SLOW_STAGE_MS} ms, first {SLOW_STAGE_LINES})",
                self.frame,
                total_units,
                self.drawn_last_frame,
                binds
            );
        }
        let draw_line_on = if fast {
            static DRAW_LINE_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *DRAW_LINE_ON.get_or_init(|| std::env::var(DRAW_LINE_ENV).map_or(true, |v| v.trim() != "0"))
        } else {
            std::env::var(DRAW_LINE_ENV).map_or(true, |v| v.trim() != "0")
        };
        if due && !classes.is_empty() && draw_line_on {
            self.count_line_at = Some(std::time::Instant::now());
            let (b, d, ms) = std::mem::take(&mut self.binds_second);
            println!(
                "{}; spread held {} (no think, move, attack or hit until drawn), new binds {b} this second, at most {d} deferred and {ms:.1} ms of new binds in one stage (budget {} ms) ({DRAW_LINE_ENV}=0 off)",
                self.count.line(),
                self.held_count,
                NewBinds::budget_from_env()
            );
        }
        if let (Some(view), Some((revision, count))) = (body_view, supplier_stamp) {
            self.external_body_probe.finish(view, self.frame, revision, count);
        }
    }

    /// The last stage's upload copy encoder (only with `upload_push`), for the host to
    /// submit before any command that reads the units' buffers (the viewer: the frame's first encoder).
    /// INVARIANT: a taken encoder MUST be submitted before the next stage, then confirmed with [`Self::recall_upload`].
    pub fn take_upload(&mut self) -> Option<wgpu::CommandEncoder> {
        let e = self.upload_pending.take();
        self.upload_taken |= e.is_some();
        e
    }

    /// The upload chunks closed by earlier stages are returned to the belt; the host
    /// calls it after the submit of the encoder it took.
    pub fn recall_upload(&mut self) {
        self.upload_taken = false; // the taken encoder was submitted (crowd cut 8 invariant)
        if let Some(b) = self.belt.as_mut() {
            b.recall();
        }
    }

    /// Draw every staged unit in the Standard props pass (after `stage` of the same frame).
    /// Every unit staged this frame whose body draws, into the open
    /// slice-1 pass with the frame's slice-1 `fit` (one fit per frame). `enabled`: the renderer shadow setting
    /// (setup admission). The pass pipeline is reset to `restore` after a draw. Returns the draw count.
    #[cfg(feature = "map-shadow")]
    pub fn record_slice1(&mut self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>,
        fit: &crate::map_actor_shadow::secondary_shadow::Fit, enabled: bool, restore: &wgpu::RenderPipeline) -> usize {
        if !enabled || !crate::map_actor_shadow::unit_casters::on() {
            return 0;
        }
        let (looks, stage) = (&self.appearance, self.frame);
        let mut n = 0;
        let mut last_pipe = usize::MAX;
        for k in &mut self.kinds {
            k.casters.begin_record();
            let Some(body) = k.casters.body_meshes() else { continue };
            let draw_meshes = k.set.caster_draw_meshes();
            debug_assert_eq!(body, draw_meshes.len());
            let default_mask = if k.body_tier == 0 { looks.default_mask(&k.monstats) } else { None };
            for (id, c) in &k.cows {
                let (Some(_), Some(u)) = (c.staged, c.caster.as_ref()) else { continue };
                if u.staged() != stage {
                    continue;
                }
                let mask = default_mask.map(|dm| looks.mask_for(dm, *id));
                let hidden = |mi| unit_caster_hidden(mi, draw_meshes, mask);
                n += k.casters.record_unit(queue, pass, fit, u, &hidden, &mut last_pipe);
            }
        }
        if n > 0 {
            pass.set_pipeline(restore);
        }
        n
    }

    /// The staged attachment items of every admitted unit into the open slice-0
    /// pass with their item units' preset `shadowMask` (category 4 keeps it: 3, slices 0 and 1)
    /// and the original caster programs (`held_casters`). The unit's own part models
    /// (category 1) cast with its slice-1 body. `D2R_HELD_SLICE0=0`: none. Returns the draw count.
    #[cfg(feature = "map-shadow")]
    pub fn record_held_slice0(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>,
        pipe: &crate::map_shadows::CasterPipeline, slot: u32) -> usize {
        if !crate::held_casters::held_slice0_on() {
            return 0;
        }
        let mut n = 0;
        for k in &mut self.kinds {
            for w in &mut k.weapons {
                let (Ok(inputs), false) = (&w.held_shadow_inputs, w.held_roots.is_empty()) else { continue };
                n += w.held_casters.record(device, queue, pass, pipe, slot, &w.held_key, &w.models, &w.held_roots, inputs);
            }
        }
        n
    }

    /// The attachment items without slice-0 caster inputs (kind, part variant, reason).
    #[cfg(feature = "map-shadow")]
    pub fn held_notes(&self) -> Vec<String> {
        self.kinds.iter().flat_map(|k| k.weapons.iter().filter_map(move |w| w.held_shadow_inputs.as_ref().err().map(|e| format!("{} {} {}: {e}", k.monstats, w.part, w.variant)))).collect()
    }

    /// The last stage's slice-1 caster refusals over every kind, by `Refusal` order (no Shadow flag,
    /// corpse, invisible, fading, keep-shadow dither).
    #[cfg(feature = "map-shadow")]
    pub fn casters_refused(&self) -> [usize; crate::map_actor_shadow::unit_casters::REFUSALS] {
        let mut out = [0; crate::map_actor_shadow::unit_casters::REFUSALS];
        for k in &self.kinds {
            for (o, r) in out.iter_mut().zip(k.casters.refused(self.frame)) {
                *o += r;
            }
        }
        out
    }

    /// The unit casters' receipt per kind (kinds with a caster state only).
    #[cfg(feature = "map-shadow")]
    pub fn casters_receipt(&self) -> Value {
        Value::Array(self.kinds.iter().filter(|k| k.casters.body_meshes().is_some() || !k.casters.receipt()["note"].as_str().unwrap_or("").is_empty())
            .map(|k| json!({"monstats": k.monstats, "caster": k.casters.receipt()})).collect())
    }

    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        for k in &self.kinds {
            k.record(pass, &self.appearance); // Per-unit masks
        }
    }

    /// Every staged unit's original velocity draws into the open velocity
    /// pass (after the player's). Returns the draw count.
    #[cfg(feature = "map-shadow")]
    pub fn record_velocity(&mut self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let mut n = 0;
        let looks = &self.appearance;
        for k in &mut self.kinds {
            let shared = k.velocity_slot.get();
            let draw_meshes = k.set.caster_draw_meshes();
            let default_mask = if k.body_tier == 0 { looks.default_mask(&k.monstats) } else { None };
            for (id, c) in &mut k.cows {
                let mask = default_mask.map(|dm| looks.mask_for(dm, *id));
                n += c.velocity_slot.record_filtered(shared, pass, |mi| unit_caster_hidden(mi, draw_meshes, mask));
            }
        }
        n
    }

    /// The units' weighted fur pass 0x2 (scene hook: in the Hair segment, after the player's
    /// `encode_weighted`): every staged unit's fur of every kind into one shared accumulation/reveal pair, then one
    /// original transparent resolve onto the HDR target ([`COW_FUR_WEIGHTED_RULE`]). Returns the
    /// draw count.
    #[cfg(all(feature = "map-shadow", feature = "map-particles"))]
    #[allow(clippy::too_many_arguments)]
    pub fn encode_fur_weighted(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView, depth: &wgpu::TextureView, ao: Option<&wgpu::TextureView>) -> Result<usize> {
        self.fur_weighted_cows_last_frame = 0;
        self.fur_weighted_draws_last_frame = 0;
        if !self.fur_weighted_note.is_empty() {
            return Ok(0);
        }
        // Same diagnostic switch as the player's weighted hair (map_hair encode_weighted).
        static HAIR_WEIGHTED_OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let hair_off = if cow_stage_fast_on() {
            *HAIR_WEIGHTED_OFF.get_or_init(|| std::env::var("D2R_HAIR_WEIGHTED").as_deref() == Ok("0"))
        } else {
            std::env::var("D2R_HAIR_WEIGHTED").as_deref() == Ok("0")
        };
        if hair_off {
            self.fur_weighted_note = "D2R_HAIR_WEIGHTED=0 (diagnostic)".into();
            return Ok(0);
        }
        // Staged units with bound fur, in (kind, id) order (a fixed accumulation order every frame).
        let mut ids: Vec<(usize, UnitId)> = vec![];
        for (ki, k) in self.kinds.iter().enumerate() {
            if !k.hair_note.is_empty() || k.set.hair.is_empty() || k.cows.is_empty() {
                continue;
            }
            let start = ids.len();
            for (&id, c) in &k.cows {
                if c.gpu.is_some() && c.staged.is_some() && c.hair.is_some() {
                    #[cfg(feature = "map-viewer")]
                    if c.ghost.hair_active {
                        continue;
                    }
                    ids.push((ki, id));
                }
            }
            ids[start..].sort_unstable_by_key(|&(_, id)| id);
        }
        if ids.is_empty() {
            return Ok(0);
        }
        for (ki, id) in &ids {
            let h = self.kinds[*ki].cows.get_mut(id).and_then(|c| c.hair.as_mut()).ok_or_else(|| crate::Error::Invalid("staged fur".into()))?;
            let _h = d2r_assets::hitch::span("monster fur weighted prepare");
            if let Some(why) = h.prepare_weighted(device, ao)? {
                self.fur_weighted_note = format!("WITHHELD ({why})");
                println!("906 monster cow fur weighted {}", self.fur_weighted_note);
                return Ok(0);
            }
        }
        let extent = [hdr.width(), hdr.height()];
        if self.fur_weighted.as_ref().is_none_or(|t| t.extent != extent) {
            let wgsl = match crate::map_hair_weighted::resolve_wgsl() {
                Ok(w) => w,
                Err(e) => {
                    self.fur_weighted_note = format!("WITHHELD (transparent resolve: {e})");
                    println!("906 monster cow fur weighted {}", self.fur_weighted_note);
                    return Ok(0);
                }
            };
            let _h = d2r_assets::hitch::span("monster fur weighted targets");
            self.fur_weighted = Some(crate::map_hair_weighted::WeightedTargets::new(device, queue, extent, (&wgsl.0, &wgsl.1, &wgsl.2))?);
        }
        let t = self.fur_weighted.as_ref().ok_or_else(|| crate::Error::Invalid("fur weighted targets".into()))?;
        let mut draws = 0;
        let joined = crate::weighted_frame::join(encoder, &t.sum_view, &t.reveal_view, hdr);
        {
            let [sum_load, reveal_load] = joined.unwrap_or([wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]);
            let colors = [
                Some(wgpu::RenderPassColorAttachment { view: &t.sum_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: sum_load, store: wgpu::StoreOp::Store } }),
                Some(wgpu::RenderPassColorAttachment { view: &t.reveal_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: reveal_load, store: wgpu::StoreOp::Store } }),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("1160 monster fur weighted 0x2 (one shared pair, HOST POLICY)"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }),
                ..Default::default()
            });
            for (ki, id) in &ids {
                if let Some(h) = self.kinds[*ki].cows.get(id).and_then(|c| c.hair.as_ref()) {
                    draws += h.record_weighted(&mut pass);
                }
            }
        }
        if joined.is_some() {
            crate::weighted_frame::drawn(draws);
        } else {
            t.resolve.encode(encoder, hdr, hdr_view)?;
        }
        self.fur_weighted_cows_last_frame = ids.len();
        self.fur_weighted_draws_last_frame = draws;
        if !self.fur_weighted_reported {
            self.fur_weighted_reported = true;
            println!("906 monster cow fur weighted: {} units, {draws} draws into one shared pair + one resolve ({}); {COW_FUR_WEIGHTED_RULE}", ids.len(), t.source);
        }
        Ok(draws)
    }

    pub fn receipt(&self) -> Value {
        json!({"kinds": self.kinds.iter().map(|k| k.receipt()).collect::<Vec<_>>(), "withheld": self.withheld.iter().map(|(k, e)| json!({"monstats": k, "why": e})).collect::<Vec<_>>(),
            "clips": COW_CLIPS,
            "furWeighted": {"enabled": self.fur_weighted_note.is_empty(), "note": self.fur_weighted_note, "unitsLastFrame": self.fur_weighted_cows_last_frame, "drawsLastFrame": self.fur_weighted_draws_last_frame, "rule": COW_FUR_WEIGHTED_RULE, "off": format!("{COW_FUR_WEIGHTED_ENV}=0")},
            "coldTint": self.cold.receipt(),
            "ownRingWindowsPerFrame": self.ring_windows, "ownRingFrames": COW_RING_FRAMES, "drawnLastFrame": self.drawn_last_frame, "skippedRingFull": self.skipped_ring_full, "drawCount": self.count.line(), "skippedNoDonor": self.skipped_no_donor, "dropped": self.dropped, "viewSkippedLastFrame": self.view_skipped,
            "shared": "one ActorSet and one uploaded texture set per kind, one attachment model set per attachment variant, one own bank ring for all kinds; per unit only the skinned vertex buffer + bind state"})
    }

    /// kinds: the loaded kinds (monstats ids).
    pub fn kind_names(&self) -> Vec<String> {
        self.kinds.iter().map(|k| k.monstats.clone()).collect()
    }

    /// The loaded duration of `clip` of the kind `monstats` (base body tier);
    /// None when the kind or that clip is not loaded.
    pub fn clip_seconds(&self, monstats: &str, clip: &str) -> Option<f32> {
        self.base_kind_idx(monstats).and_then(|i| self.kinds[i].set.duration(clip).ok())
    }

    pub fn kind_inspection(&self, monstats: &str) -> Option<Value> {
        let k = &self.kinds[self.base_kind_idx(monstats)?];
        let mut info = k.set.stage_inspection();
        if let Some(obj) = info.as_object_mut() {
            obj.insert("monstats".into(), json!(k.monstats));
            obj.insert("root_scale".into(), json!(k.scale));
            obj.insert("drawn_last_frame".into(), json!(k.drawn_last_frame));
            obj.insert("skipped_no_donor".into(), json!(k.skipped_no_donor));
            obj.insert("dropped".into(), json!(k.dropped));
            obj.insert("hair_note".into(), json!(k.hair_note));
            obj.insert("weapon_note".into(), json!(k.weapon_note));
            obj.insert("weapon_unmatched".into(), json!(k.weapon_unmatched));
            obj.insert("attachment_withheld".into(), json!(k.attachment_withheld));
            obj.insert("weapons_loaded".into(), json!(k.weapons.len()));
            obj.insert("palette".into(), k.palette.receipt.clone());
        }
        Some(info)
    }
}

/// The drawn time of a unit's clip (the former inline expression of `stage`): the corpse holds
/// the first pose of its one-pose `dead` clip; looped clips wrap; others clamp inside the clip.
fn cow_clip_t(mode: UnitMode, t: f32, d: f32) -> f32 {
    if mode == UnitMode::Dead { 0.0 } else if mode.looped() { t.rem_euclid(d) } else { t.clamp(0.0, (d - 1e-4).max(0.0)) }
}

/// ord33 (BE14): [`cow_clip_t`] aware of `requested == Dead` falling back to `drawn == Death` (actors with `death`
/// and no separate `dead` clip hold the final fallen frame of `death` instead of restarting `death` from `t = 0`).
pub(crate) fn cow_clip_t_for(requested: UnitMode, drawn: UnitMode, t: f32, d: f32) -> f32 {
    if requested == UnitMode::Dead && drawn == UnitMode::Death {
        (d - 1e-4).max(0.0)
    } else {
        cow_clip_t(drawn, t, d)
    }
}

#[cfg(test)]
#[test]
/// SQ falls back like every other mode without a clip. SOURCE D2MOO `D2Common/src/D2Skills.cpp`
/// `D2Common_11014_ConvertShapeShiftedMode` (public legacy code reconstruction): SEQUENCE has no case of its own, so a
/// monster without SQ takes the default branch, NEUTRAL. The town_b rule (SQ never falls back) was replaced by the
/// Batch 16B chain (810b55c17: Cast / Attack2 / Attack1, then Neutral); both reach Neutral for a neutral-only actor.
fn hireling_jab_clip_is_one_shot_and_falls_back_like_the_source() {
    use UnitMode as M;
    let mode = M::HirelingJab;
    assert_eq!((mode.token(), mode.clip(), mode.looped()), ("SQ", "sequence", false));
    if kindload_on() {
        assert_eq!(drawn_mode(mode, |name| name == "sequence" || name == "neutral"), mode, "the own sequence clip plays");
        assert_eq!(drawn_mode(mode, |name| name == "neutral"), M::Neutral, "no SQ clip: Neutral (ConvertShapeShiftedMode default)");
        assert_eq!(drawn_mode(mode, |name| name == "neutral" || name == "attack1"), M::Attack1, "Batch 16B: Attack1 first");
        assert_eq!(drawn_mode(mode, |name| name == "neutral" || name == "attack2" || name == "attack1"), M::Attack2);
    }
    assert_eq!(cow_clip_t(mode, 0.25, 0.733), 0.25);
    let end = cow_clip_t(mode, 1.0, 0.733);
    assert!((0.732..0.733).contains(&end));
    assert_eq!(cow_clip_t(mode, 2.0, 0.733), end);
}

/// The classic mode state of a drawn mode clip: `State_<Mode>` (the installed machines name one state per
/// monmode row, `State_Neutral` .. `State_Run`), the state that plays the mode whatever it binds. The former lookup by
/// the bound clip name alone missed every state that binds another stance (`1hs` skeleton1, `2hs` goatman1), several
/// clips (fallen1 `State_Walk` = walk, walk2) or an item name (act2hire `neutral001`, `attack3`), so those mode
/// changes cut (run log receipts "move crossfades": fallen1 walk(cut) run(cut), skeleton1 and goatman1 every
/// mode). The Jab clip `sequence` has no classic mode state: its skill state binds the clip (act2hire state 15,
/// modeId 14, skillIndex 10). SOURCE: the installed state machines (act2hire, fallen1, skeleton1, goatman1 read
/// 2026-12-04). `D2R_MONSTER_FADE_STATE=0`: the bound clip name only, as before.
fn mode_state(g: &crate::map_actor::StateGraph, clip: &str) -> Option<i64> {
    let label = match clip {
        "neutral" => "State_Neutral",
        "walk" => "State_Walk",
        "run" => "State_Run",
        "attack1" => "State_Attack1",
        "attack2" => "State_Attack2",
        "cast" => "State_Cast",
        "gethit" => "State_GetHit",
        "block" => "State_Block",
        "knockback" => "State_Knockback",
        "skill1" => "State_Skill1",
        "skill2" => "State_Skill2",
        "skill3" => "State_Skill3",
        "death" => "State_Death",
        "dead" => "State_Dead",
        _ => "",
    };
    g.resolve((fade_state_on() && !label.is_empty()).then_some(label), clip)
}

/// Off switch of the mode-state lookup of the monster crossfades (`D2R_MONSTER_FADE_STATE=0`).
fn fade_state_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_FADE_STATE").map_or(true, |v| v.trim() != "0"))
}

/// Whether a bound unit is posed ahead of its stage: mid-crossfade (skinned every frame of the fade) or its (clip, t) moved.
fn preskin_wants(skinned: Option<(&'static str, u32)>, clip: &'static str, t: f32, blend: Option<&crate::map_actor::PoseKey>) -> bool {
    blend.is_some() || skinned != Some((clip, t.to_bits()))
}

/// [`KindActors::fade_key`] on a state graph and the kind's clip durations.
fn fade_pose(g: &crate::map_actor::StateGraph, duration: &dyn Fn(&str) -> Option<f32>, clip: &'static str, t: f32, f: crate::map_external_units::UnitFade) -> Option<crate::map_actor::PoseKey> {
    let (from_mode, from_clip) = drawn_clip(f.from, f.from_clip, |c| duration(c).is_some());
    let seconds = g.crossfade_or_default(mode_state(g, from_clip)?, mode_state(g, clip)?)?;
    if !(seconds > 0.) || f.elapsed >= seconds {
        return None;
    }
    let w_out = crate::map_actor::fade_weight(f.elapsed / seconds);
    let from_t = cow_clip_t_for(f.from, from_mode, f.from_t, duration(from_clip)?);
    (w_out > 0.).then(|| crate::map_actor::PoseKey { clip: clip.to_string(), t, from: Some((from_clip.to_string(), from_t, w_out)), run_cast_layer: None, equipment_layer: None, xr: None })
}

/// A unit mid-crossfade is posed ahead whatever it was last skinned at; a plain unit only when its pose moved.
#[cfg(test)]
#[test]
fn preskin_wants_crossfading_units_and_moved_poses() {
    let key = crate::map_actor::PoseKey { clip: "attack1".into(), t: 0.05, from: Some(("walk".into(), 0.2, 0.5)), run_cast_layer: None, equipment_layer: None, xr: None };
    assert!(preskin_wants(None, "walk", 0.1, None), "never skinned");
    assert!(!preskin_wants(Some(("walk", 0.1f32.to_bits())), "walk", 0.1, None), "same (clip, t)");
    assert!(preskin_wants(Some(("walk", 0.1f32.to_bits())), "walk", 0.2, None), "time moved");
    assert!(preskin_wants(Some(("walk", 0.1f32.to_bits())), "attack1", 0.1, None), "clip changed");
    assert!(preskin_wants(Some(("attack1", 0.05f32.to_bits())), "attack1", 0.05, Some(&key)), "a crossfade skins every frame of the fade");
}

/// The store's skill-bound clip is drawn when the kind has it, under the requested mode's clock law; without
/// it (or a clip the kind did not load) the mode draws as before (`drawn_mode`), and so does the fade's outgoing side.
#[cfg(test)]
#[test]
fn sq_drawn_clip_takes_the_skill_clip_the_kind_has() {
    use UnitMode as M;
    let has = |names: &'static [&'static str]| move |c: &str| names.contains(&c);
    assert_eq!(drawn_clip(M::HirelingJab, Some("attack2"), has(&["neutral", "attack2"])), (M::HirelingJab, "attack2"));
    assert_eq!(drawn_clip(M::HirelingJab, Some("jab"), has(&["neutral", "attack2"])), (M::Attack2, "attack2"), "not loaded: the former chain");
    assert_eq!(drawn_clip(M::Cast, None, has(&["neutral", "cast"])), (M::Cast, "cast"));
    assert_eq!(drawn_clip(M::Cast, Some("sequence"), has(&["neutral", "cast", "sequence"])), (M::Cast, "sequence"));
    // A held one-shot skill clip keeps its end under the SQ clock law (not looped).
    assert!(!M::HirelingJab.looped());
    assert_eq!(cow_clip_t_for(M::HirelingJab, M::HirelingJab, 5.0, 0.8), 0.8 - 1e-4);
}

/// A unit not bound yet is staged ahead of the view (bound before it enters); a bound one only in it.
#[cfg(test)]
#[test]
fn move_a_unit_not_bound_yet_is_staged_ahead_of_the_view() {
    assert!(staged_view(true, true, || false), "in the view: staged");
    assert!(staged_view(false, false, || true), "new and near: bound ahead of the view");
    assert!(!staged_view(false, true, || true), "bound and out of the view: not staged");
    assert!(!staged_view(false, false, || false), "new and far: not staged");
}

/// The crossfade follows the installed transition: its length, the outgoing clock (a looped walk wraps,
/// a one-shot attack holds its end), the eased weight, the 0.2 s default of a missing pair, and a cut for a clip no
/// state binds.
#[cfg(test)]
#[test]
fn move_monster_mode_change_crossfades_by_the_installed_transition() {
    use crate::map_external_units::UnitFade;
    let g = crate::map_actor::StateGraph::parse(&json!({
        "states": [
            {"stateId": 0, "name": "State_Neutral", "_name": "Neutral", "animationBindings": {"hth": ["neutral"]}},
            {"stateId": 1, "_name": "Walk", "animationBindings": {"hth": ["walk"]}},
            {"stateId": 2, "_name": "Attack1", "animationBindings": {"hth": ["attack1"]}},
            {"stateId": 3, "_name": "GetHit", "animationBindings": {"hth": ["gethit"]}}
        ],
        "transitions": [
            {"from": 1, "settings": [{"to": 2, "crossfadeSeconds": 0.1}]},
            {"from": 2, "settings": [{"to": 0, "crossfadeSeconds": 0.2}]}
        ]
    }));
    let d = |c: &str| match c { "neutral" => Some(1.0), "walk" => Some(0.8), "attack1" => Some(0.5), "gethit" => Some(0.4), _ => None };
    let fade = |from, from_t, elapsed| UnitFade { from, from_t, elapsed, from_clip: None };
    // Walk -> Attack1, 0.1 s: halfway the eased weight is 0.5; the walk clock wraps (1.0 s into 0.8 s = 0.2).
    let k = fade_pose(&g, &d, "attack1", 0.05, fade(UnitMode::Walk, 1.0, 0.05)).unwrap();
    let (from, from_t, w) = k.from.clone().unwrap();
    assert_eq!((k.clip.as_str(), k.t, from.as_str()), ("attack1", 0.05, "walk"));
    assert!((from_t - 0.2).abs() < 1e-5 && (w - 0.5).abs() < 1e-6, "{from_t} {w}");
    assert!(fade_pose(&g, &d, "attack1", 0.1, fade(UnitMode::Walk, 1.05, 0.1)).is_none(), "over at 0.1 s");
    // Attack1 -> Neutral, 0.2 s: the one-shot attack holds its end.
    let k = fade_pose(&g, &d, "neutral", 0.02, fade(UnitMode::Attack1, 0.9, 0.02)).unwrap();
    let (_, from_t, w) = k.from.unwrap();
    assert!((0.499..0.5).contains(&from_t) && (w - crate::map_actor::fade_weight(0.1)).abs() < 1e-6);
    // Neutral -> GetHit has no item: the 0.2 s default of a missing pair.
    assert!(fade_pose(&g, &d, "gethit", 0.15, fade(UnitMode::Neutral, 3.0, 0.15)).is_some());
    assert!(fade_pose(&g, &d, "gethit", 0.2, fade(UnitMode::Neutral, 3.0, 0.2)).is_none());
    // A clip no state binds (death): cut.
    assert!(fade_pose(&g, &d, "death", 0.0, fade(UnitMode::Walk, 0.3, 0.0)).is_none());
}

/// The crossfade finds the classic mode state whatever the state binds: an item name (act2hire
/// `neutral001`), another stance (skeleton1 `1hs`) or two clips (fallen1 walk, walk2), with the installed act2hire
/// lengths (Jab_Sequence -> Neutral 0.05 s, Walk -> Attack1 0.2 s). The Jab clip resolves through its skill state.
#[cfg(test)]
#[test]
fn move_monster_crossfade_finds_the_mode_state_of_every_binding() {
    use crate::map_external_units::UnitFade;
    let g = crate::map_actor::StateGraph::parse(&json!({
        "states": [
            {"stateId": 1, "name": "State_Neutral", "_name": "Neutral", "animationBindings": {"hth": ["neutral001"]}},
            {"stateId": 2, "name": "State_Walk", "_name": "Walk", "animationBindings": {"hth": ["walk", "walk2"]}},
            {"stateId": 4, "name": "State_Attack1", "_name": "Attack1", "animationBindings": {"1hs": ["attack1"]}},
            {"stateId": 15, "name": "AnimationState", "_name": "Jab_Sequence", "skillIndex": 10, "animationBindings": {"hth": ["sequence"]}}
        ],
        "transitions": [
            {"from": 2, "settings": [{"to": 4, "crossfadeSeconds": 0.2}]},
            {"from": 15, "settings": [{"to": 1, "crossfadeSeconds": 0.05}, {"to": 15, "crossfadeSeconds": 0.05}]}
        ]
    }));
    assert_eq!((mode_state(&g, "neutral"), mode_state(&g, "walk"), mode_state(&g, "attack1")), (Some(1), Some(2), Some(4)));
    assert_eq!(mode_state(&g, "sequence"), Some(15));
    assert_eq!((g.resolve(None, "neutral"), g.resolve(None, "walk")), (None, None), "the clip name alone missed them");
    let d = |c: &str| match c { "neutral" => Some(1.333), "walk" => Some(0.667), "attack1" => Some(0.8), "sequence" => Some(0.733), _ => None };
    let fade = |from, from_t, elapsed| UnitFade { from, from_t, elapsed, from_clip: None };
    // Walk -> Attack1 now blends over the installed 0.2 s.
    let k = fade_pose(&g, &d, "attack1", 0.1, fade(UnitMode::Walk, 0.4, 0.1)).unwrap();
    assert_eq!(k.from.as_ref().map(|f| f.0.as_str()), Some("walk"));
    // Jab -> Neutral: 0.05 s from the Jab at its own time.
    let k = fade_pose(&g, &d, "neutral", 0.02, fade(UnitMode::HirelingJab, 0.6, 0.02)).unwrap();
    let (from, from_t, _) = k.from.unwrap();
    assert_eq!((from.as_str(), from_t), ("sequence", 0.6));
    assert!(fade_pose(&g, &d, "neutral", 0.05, fade(UnitMode::HirelingJab, 0.63, 0.05)).is_none(), "over at 0.05 s");
}

/// Off switch of the external units' mode crossfades (`D2R_MONSTER_BLEND=0`: cuts).
fn monster_blend_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_BLEND").map_or(true, |v| v.trim() != "0"))
}

/// The skill-bound clips a kind can draw (`sq_state`): its installed state machine's (skill, step 0)
/// states (`npc_animation::skill_clips`, stance from monstats2 `BaseW`) whose archive key is a clip of the
/// kind's loaded bundle (`names`), or for a state_clips kind (`bound`: the mode clips it loaded) whose bound name is one
/// of them. Second: a receipt suffix naming the states left out.
fn skill_wants(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, entity: &[u8], body_variant: &str, monstats: &str, bound: Option<&[&str]>, names: &[String]) -> (Vec<(u16, &'static str)>, String) {
    let state = (|| -> std::result::Result<Value, String> {
        let definition = d2r_assets::actor::read_actor_definition(entity, body_variant).map_err(|e| e.to_string())?;
        if definition.state_machine.is_empty() {
            return Err("no state machine".into());
        }
        serde_json::from_slice(&read(&definition.state_machine)?).map_err(|e| format!("{}: {e}", definition.state_machine))
    })();
    let state = match state {
        Ok(v) => v,
        Err(e) => return (Vec::new(), format!(" UNREAD ({e})")),
    };
    let stance = installed_kind_mode_info(read, monstats).and_then(|(_, b)| b);
    let mut wants = Vec::new();
    let mut left = Vec::new();
    for (skill, bind, _archive, key) in npc_animation::skill_clips(&state, stance.as_deref()) {
        let name = match bound {
            Some(bound) => bound.iter().find(|n| **n == bind).map(|n| crate::sq_state::intern(n)),
            None => names.iter().find(|n| **n == key).map(|n| crate::sq_state::intern(n)),
        };
        match name {
            Some(n) => wants.push((skill, n)),
            None => left.push(format!("{skill}:{bind}")),
        }
    }
    let note = if left.is_empty() { String::new() } else { format!(" not in the loaded clips: {}", left.join(" ")) };
    (wants, note)
}

/// The drawn mode and clip of a unit: the skill-bound clip the external store names for it (`over`, when the
/// kind has it; the requested mode's clock law), else [`drawn_mode`]'s mode and clip.
fn drawn_clip(requested: UnitMode, over: Option<&'static str>, has: impl Fn(&str) -> bool) -> (UnitMode, &'static str) {
    match over.filter(|c| has(c)) {
        Some(c) => (requested, c),
        None => {
            let m = drawn_mode(requested, has);
            (m, m.clip())
        }
    }
}

/// The kind's installed state machine (the entity's `AnimationStateMachineComponent`, read as the
/// avatar's [`crate::map_actor::StateGraph`]) and a one-line receipt: which drawn clips resolve to a state.
fn state_graph(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, entity: &[u8], body_variant: &str, set: &ActorSet) -> (Option<crate::map_actor::StateGraph>, String) {
    let graph = (|| -> std::result::Result<crate::map_actor::StateGraph, String> {
        let definition = d2r_assets::actor::read_actor_definition(entity, body_variant).map_err(|e| e.to_string())?;
        if definition.state_machine.is_empty() {
            return Err("no state machine".into());
        }
        let bytes = read(&definition.state_machine)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", definition.state_machine))?;
        Ok(crate::map_actor::StateGraph::parse(&value))
    })();
    match graph {
        Ok(g) => {
            let clips: Vec<String> = set.clips().iter().map(|(name, _)| format!("{name}{}", if mode_state(&g, name).is_some() { "" } else { "(cut)" })).collect();
            let note = format!("states read; clips {}", clips.join(" "));
            (Some(g), note)
        }
        Err(e) => (None, format!("UNREAD ({e}): cuts")),
    }
}

/// Cut 1 switch, ON by default; `D2R_COW_PARALLEL=0` restores the sequential skin.
fn cow_parallel() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_COW_PARALLEL").map_or(true, |v| v.trim() != "0"))
}

#[cfg(test)]
pub(crate) fn test_load_summon_clips(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>, monstats: &str) -> std::result::Result<Vec<String>, String> {
    let entity_path = entity_path(monstats);
    let entity = read(&entity_path)?;
    let (stance, flags) = npc_animation::hireling_modes(monstats, &entity_path, || installed_kind_mode_info(read, monstats))?
        .ok_or_else(|| format!("{monstats}: not a hireling/summon mode kind"))?;
    let def = d2r_assets::actor::read_actor_definition(&entity, "lit").map_err(|e| format!("{entity_path}: {e}"))?;
    let clips = npc_animation::load_hireling(read, monstats, &def.state_machine, stance, flags)?;
    Ok(clips.into_iter().map(|(n, _)| n).collect())
}

#[cfg(test)]
mod mod_kind_census_tests;

#[cfg(test)]
mod variant_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "map-shadow")]
    #[test]
    fn caster_mask_uses_colour_mesh_indices_and_separate_hair_indices() {
        let mask = appearance::Mask {
            draws: vec![(0, 0), (2, 0), (2, 3)],
            hair: vec![true, false],
            ..Default::default()
        };
        // The first colour mesh has no caster. One hidden mesh has two groups.
        let hidden = |mi| unit_caster_hidden(mi, &[1, 2, 4], Some(&mask));
        assert_eq!([0, 1, 2, 3, 4].map(hidden), [false, true, false, true, false]);
        assert!(unit_caster_hidden(0, &[], Some(&mask)));
        assert!(!unit_caster_hidden(0, &[2], None));
        assert!(!unit_caster_hidden(1, &[2], None));
    }

    #[test]
    fn ambient_indexed_draws_reconstruct_posed_world_vertices() {
        use crate::map_particles::{ParticleFrame, castapi::{EffectMotion, diabclip::objfx_vb}};
        use glam::{Mat4, Quat, Vec3};

        let anchor = Vec3::new(281., 2., 559.);
        let root = Mat4::from_scale_rotation_translation(Vec3::splat(0.9), Quat::from_rotation_y(std::f32::consts::FRAC_PI_4), anchor);
        let vertex = root.transform_point3(Vec3::new(1., 4., -2.));
        let pose = ActorAmbientFxPose {
            program: "test-shell".into(),
            part_entity: "entity_shell".into(),
            target_bone: None,
            world: root.to_cols_array(),
            object_context: true,
            posed: Some(Arc::new(vec![vec![(vertex.to_array(), Vec3::Y.to_array()); 5]])),
            frame: 1,
        };
        let follow = ActorAmbientFxFollow::new(1, "test-shell-slot", &pose, vec![false, false, true]);
        let offset = Vec3::new(0.2, -0.4, 1.);
        let scale = Vec3::new(2., 0.75, 1.5);
        let rotation = Quat::from_rotation_y(-0.6);
        let frame = || {
            let mut sample = [0; 308];
            sample[..12].copy_from_slice(bytemuck::bytes_of(&offset.to_array()));
            sample[16..28].copy_from_slice(bytemuck::bytes_of(&scale.to_array()));
            sample[32..48].copy_from_slice(bytemuck::bytes_of(&rotation.to_array()));
            sample[304] = 1;
            ParticleFrame { sample, side: BTreeMap::new() }
        };
        let mut draws = [(2, frame()), (0, frame()), (2, frame())];
        follow.frames_indexed(0., &mut draws);
        assert!(draws[1].1.side.is_empty());
        for i in [0, 2] {
            let vb = objfx_vb(&draws[i].1, &[0; 5 * 76]).unwrap();
            let local = Vec3::from_array(bytemuck::pod_read_unaligned(&vb[..12]));
            let drawn = Vec3::from_array(follow.anchor) + offset + rotation * (scale * local);
            assert!(drawn.abs_diff_eq(vertex, 1e-4), "{drawn:?} != {vertex:?}");
        }
    }

    #[test]
    fn installed_dagger_block_poses_move_both_shields() {
        let read = installed_read();
        let ms = String::from_utf8(read("data/global/excel/monstats.txt").unwrap()).unwrap();
        let ms2 = String::from_utf8(read("data/global/excel/monstats2.txt").unwrap()).unwrap();
        for id in ["fallen1", "skeleton1"] {
            let (kind, _) = crate::map_monsters::kind_from_tables(UnitKind::blank(id, id), &ms, &ms2);
            assert!(kind.block_mode);
            let (actor, kind) = KindActors::load(&read, kind).unwrap();
            let mode = UnitMode::Block;
            let clip = mode.clip();
            let duration = actor.set.duration(clip).unwrap();
            assert_eq!(kind.clip_seconds(clip), duration);
            let shield = actor.weapons.iter().find(|w| w.slot == COMPONENT_SH && w.variant == "buc").unwrap();
            assert!(!shield.model_paths.is_empty());
            let pose = |name, t| actor.set.pose_matrices(name, t).unwrap().world[shield.socket];
            let start = pose(clip, 0.);
            let mid = pose(clip, cow_clip_t(mode, duration * 0.5, duration));
            assert_ne!(mid, start, "{id} stationary shield");
            assert_ne!(mid, pose("neutral", 0.), "{id} neutral shield");
            println!("{id} BL {duration:.3}s on {} ({})", shield.socket_name, shield.item);
        }
    }

    /// New units bind over stages within the budget. With the hitch CPU number
    /// (about 5.5 ms per new unit) 64 new units take 32 stages of 2 binds; no stage spends more than the budget plus
    /// one unit. Budget 0 binds every unit in its first stage; one unit over the budget still binds (no starvation).
    #[test]
    fn new_unit_binds_spread_over_stages() {
        let mut pending = 64usize;
        let mut stages = 0;
        let mut worst = 0.0f64;
        while pending > 0 {
            let mut b = NewBinds::new(NEW_BIND_MS);
            for _ in 0..pending {
                if b.allow() {
                    b.charge(5.5);
                } else {
                    b.deferred += 1;
                }
            }
            assert!(b.binds >= 1);
            assert_eq!(b.binds + b.deferred, pending);
            pending -= b.binds;
            worst = worst.max(b.spent_ms);
            stages += 1;
        }
        assert_eq!(stages, 32);
        assert!(worst <= NEW_BIND_MS + 5.5, "{worst}");
        let mut all = NewBinds::new(0.0);
        for _ in 0..64 {
            assert!(all.allow());
            all.charge(5.5);
        }
        let mut one = NewBinds::new(1.0);
        assert!(one.allow());
        one.charge(30.0);
        assert!(!one.allow());
    }

    /// move sentries: a trap (mS1 mS2, no attack clip) attacks with its skill clips; no flags, no skill attack.
    #[test]
    fn trap_kinds_attack_with_their_skill_clips() {
        let names: Vec<String> = ["dead", "death", "neutral", "skill1", "skill2"].iter().map(|s| s.to_string()).collect();
        // DT NU S1 S2 DD (chargeboltsentry row): bits 0 1 8 9 12.
        let trap = Some(1u16 | 1 << 1 | 1 << 8 | 1 << 9 | 1 << 12);
        assert_eq!(skill_attacks(trap, &names), ["skill1", "skill2"]);
        // bladecreeper-like S1 only.
        assert_eq!(skill_attacks(Some(1 << 8), &names), ["skill1"]);
        assert!(skill_attacks(None, &names).is_empty());
        assert!(skill_attacks(trap, &["neutral".to_string()]).is_empty());
    }

    /// move sentries (installed game files): each trap's bundle beside its entity's skeleton holds the
    /// skill clips; deathsentry / lightningsentry read the chargeboltsentry bundle, infernosentry the wakeofdestruction one.
    #[test]
    #[ignore]
    fn installed_trap_bundles_follow_the_skeleton() {
        let read = installed_read();
        for id in ["chargeboltsentry", "lightningsentry", "deathsentry", "infernosentry", "wakeofdestruction"] {
            let entity_path = format!("data/hd/character/enemy/{id}.json");
            let entity = read(&entity_path).unwrap();
            let bundle = kind_bundle(&entity, "lit", id);
            let names = clip_names_at(&read, &bundle).unwrap();
            let flags = kind_mode_flags(&read, id);
            println!("TRAP {id}: bundle {bundle} clips {names:?} skill attacks {:?}", skill_attacks(flags, &names));
            assert!(!skill_attacks(flags, &names).is_empty(), "{id}");
        }
    }

    /// The state machine and variant files of each trap kind, printed to find
    /// a bound effect (particles, light, overlay) the trap draws while it stands. CPU only, read-only.
    #[test]
    #[ignore]
    fn installed_trap_state_files() {
        let read = installed_read();
        for id in ["chargeboltsentry", "lightningsentry", "deathsentry", "infernosentry", "wakeofdestruction"] {
            for f in [format!("data/hd/character/enemy/{id}.json"), format!("data/hd/character/enemy/{id}/{id}_state_machine.json"), format!("data/hd/character/enemy/{id}/{id}_variant.json")] {
                match read(&f) {
                    Ok(b) => println!("TRAPSTATE {f}: {}", String::from_utf8_lossy(&b).chars().filter(|c| !c.is_whitespace()).take(4000).collect::<String>()),
                    Err(e) => println!("TRAPSTATE {f}: {e}"),
                }
            }
            // The model's embedded material names and parameters (printable runs of 4+ bytes).
            let f = format!("data/hd/character/enemy/{}/torso_lod0.model", if matches!(id, "infernosentry" | "wakeofdestruction") { "wakeofdestruction" } else { "chargeboltsentry" });
            match read(&f) { Err(e) => println!("TRAPMODEL {f}: {e}"), Ok(b) => {
                let mut runs = Vec::new();
                let mut cur = String::new();
                for &c in &b {
                    if (0x20..0x7f).contains(&c) {
                        cur.push(c as char);
                    } else {
                        if cur.len() >= 4 {
                            runs.push(std::mem::take(&mut cur));
                        }
                        cur.clear();
                    }
                }
                let _ = runs;
                match d2r_map::generation::model_import::import_model(&f, &b) {
                    Ok(m) => {
                        for (i, mat) in m.materials.iter().enumerate() {
                            println!("TRAPMODEL {f} material {i}: {mat:?} EmissiveIntensity {}", f32::from_bits(mat.scalar_block[3]));
                        }
                    }
                    Err(e) => println!("TRAPMODEL {f}: import {e}"),
                }
            } }
        }
    }

    #[test]
    fn emissive_root18_writes_ps_b4_words_only() {
        let mut sb = vec![0xA5u8; crate::map_terrain::BANK_BYTES];
        let block = [0u32, 0, 0, 100.0f32.to_bits()];
        apply_emissive_root18(&mut sb, block);
        let base = 18 * 1536;
        assert!(sb[..base].iter().all(|&b| b == 0xA5));
        assert_eq!(&sb[base..base + 12], &[0u8; 12]);
        assert_eq!(f32::from_le_bytes(sb[base + 12..base + 16].try_into().unwrap()), 100.0);
        assert!(sb[base + 16..].iter().all(|&b| b == 0xA5));
    }

    #[test]
    fn strip_valkyrie_vfx_shell_removes_special3_shell() {
        let raw = serde_json::to_vec(&serde_json::json!({
            "entities": [
                {"type": "Entity", "name": "entity_torso_lit", "components": [
                    {"type": "UnitPartComponent", "part": "torso", "variant": "lit"},
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/character/player/amazon/torso_hvy.model", "visibleLayers": 1}
                ]},
                {"type": "Entity", "name": "entity_vfx_mesh", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/character/player/amazon/valkyrie_VFX.model", "visibleLayers": 1},
                    {"type": "UnitPartComponent", "part": "special3", "variant": "lit"}
                ]}
            ]
        })).unwrap();
        let stripped = strip_valkyrie_vfx_shell("valkyrie", raw.clone());
        let parsed: serde_json::Value = serde_json::from_slice(&stripped).unwrap();
        let names: Vec<&str> = parsed["entities"].as_array().unwrap().iter().filter_map(|e| e["name"].as_str()).collect();
        assert_eq!(names, vec!["entity_torso_lit"]);
        let untouched = strip_valkyrie_vfx_shell("dopplezon", raw.clone());
        assert_eq!(untouched, raw);
    }

    #[test]
    #[ignore]
    fn installed_necro_summons_casc_audit() {
        let read = installed_read();
        for ov in [
            "data/hd/overlays/necro/bonearmor_cast.json",
            "data/hd/overlays/necro/bonearmor_front.json",
            "data/hd/overlays/necro/bonearmor_back.json",
            "data/hd/overlays/common/poisonhit.json",
            "data/hd/overlays/common/curse_hit.json",
        ] {
            match read(ov) {
                Ok(b) => {
                    let s = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b);
                    let v: serde_json::Value = serde_json::from_slice(s).unwrap();
                    let mut vfx = Vec::new();
                    for e in v["entities"].as_array().into_iter().flatten() {
                        for c in e["components"].as_array().into_iter().flatten() {
                            if c["type"] == "VfxDefinitionComponent" {
                                vfx.push((c["filename"].as_str().unwrap_or("").to_string(), c["hardKillOnDestroy"].as_bool()));
                            }
                        }
                    }
                    println!("OV {ov}: {vfx:?}");
                }
                Err(e) => println!("OV {ov}: ERR {e}"),
            }
        }
        for m in ["necroskeleton", "necromage", "claygolem", "bloodgolem", "irongolem", "firegolem", "bonewall"] {
            let ep = format!("data/hd/character/enemy/{m}.json");
            let eb = read(&ep).unwrap();
            let es = eb.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&eb);
            let ev: serde_json::Value = serde_json::from_slice(es).unwrap();
            let mut models = Vec::new();
            let mut vfxs = Vec::new();
            for e in ev["entities"].as_array().into_iter().flatten() {
                let en = e["name"].as_str().unwrap_or("");
                for c in e["components"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("ModelDefinitionComponent") => {
                            let f = c["filename"].as_str().unwrap_or("");
                            if f.to_ascii_lowercase().contains("vfx") || en.to_ascii_lowercase().contains("vfx") {
                                models.push(format!("{en}:{f}"));
                            }
                        }
                        Some("VfxDefinitionComponent") => {
                            vfxs.push(format!("{en}:{}", c["filename"].as_str().unwrap_or("")));
                        }
                        _ => {}
                    }
                }
            }
            let (em, em_note) = kind_emissive_block(&read, &eb, "lit");
            println!("MON {m}: vfx_models={models:?} vfx_comps={vfxs:?} emissive={:?} ({em_note})", em.map(|b| f32::from_bits(b[3])));
            let tp = format!("data/hd/character/enemy/{m}/animation/combined.timelines");
            match read(&tp) {
                Ok(tb) => {
                    let ts = tb.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&tb);
                    let tv: serde_json::Value = serde_json::from_slice(ts).unwrap();
                    let (clips, notes) = crate::map_particles::castapi::monfx::kind_clips(&tv);
                    println!("TL {m}: spawn_vfx_clips={:?} notes={notes:?}", clips.keys().collect::<Vec<_>>());
                    for (cn, (evs, dur)) in &clips {
                        for e in evs {
                            println!("  TL {m} {cn} ({dur:.2}s): t={:.3} bone={} attach={} hk={} prog={}", e.time, e.bone, e.attach, e.hard_kill, e.program);
                        }
                    }
                    if let Some(dead) = tv["timelines"]["dead"].as_object() {
                        let s = serde_json::to_string(dead).unwrap();
                        let vis = s.contains("SetSingleMeshLayerVisibility") || s.contains("Visibility");
                        println!("  TL {m} dead: has_visibility={vis} len={}", s.len());
                    }
                }
                Err(e) => println!("TL {m}: ERR {e}"),
            }
        }
    }

    /// Compare the Standard key-0 PS input, not the three threshold words it ignores.
    /// The selectable body and the uniform-block scan may see different sets of groups.
    #[test]
    #[ignore = "installed chicken models and animations, default connected material settings"]
    fn installed_chicken_standard_group_emissive_inputs() {
        let read = installed_read();
        let paths = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let tracked = |path: &str| {
            let bytes = read(path)?;
            if path.to_ascii_lowercase().ends_with(".model") {
                paths.borrow_mut().insert(path.to_owned());
            }
            Ok(bytes)
        };
        assert!(monster_emissive_on(), "requires default monster materials");
        let (actor, _) = KindActors::load_tier_body(&tracked, UnitKind::blank("chicken", "chicken"), 0, true).unwrap();
        let pose = actor.set.pose("neutral", 0.).unwrap();
        let bank = actor.emissive_block.unwrap_or_default();
        let mut rows = Vec::new();
        for path in paths.into_inner() {
            let bytes = read(&path).unwrap();
            let mut reader = d2r_assets::gr2::Reader::new(&bytes).unwrap();
            let model = d2r_assets::model::read_model(&mut reader).unwrap();
            let imported = d2r_map::generation::model_import::import_model(&path, &bytes).unwrap();
            rows.push((path, model, imported));
        }
        let mut checked = 0;
        let mut mismatches = Vec::new();
        for mesh in &pose.meshes {
            for group in mesh.groups.iter() {
                let mut matches = Vec::new();
                for (path, model, imported) in &rows {
                    for part in &imported.parts {
                        let raw = &model.meshes[part.raw_mesh];
                        if raw.name != mesh.name || raw.indices.as_slice() != mesh.indices.as_slice()
                            || part.group.1 * 3 != i64::from(group.first_index)
                            || part.group.2 * 3 != i64::from(group.index_count)
                        {
                            continue;
                        }
                        let mat = &imported.materials[part.material_row.expect("missing source binding")];
                        matches.push((path, part.raw_mesh, mat));
                    }
                }
                assert_eq!(matches.len(), 1, "ambiguous or missing source for {} at {}", mesh.name, group.first_index);
                let (path, raw, mat) = matches[0];
                // bind_draws overrides the donor only for a nonzero group block.
                let effective = if group.block == [0; 4] { bank } else { group.block };
                let source = mat.scalar_block;
                println!("{path} mesh={raw} first={} technique={:?} source={source:08x?} effective={effective:08x?}",
                    group.first_index, mat.technique);
                checked += 1;
                if source[3] != effective[3] {
                    mismatches.push((mesh.name.clone(), group.first_index, source[3], effective[3]));
                }
            }
        }
        assert!(checked > 0, "no Standard chicken groups");
        assert!(mismatches.is_empty(), "PS b4 word 3 (mesh, first, source, effective): {mismatches:?}");
    }

    #[test]
    #[ignore]
    fn installed_monster_emissive_blocks() {
        let read = installed_read();
        for (id, want) in [
            ("chargeboltsentry", Some(100.0f32)),
            ("lightningsentry", Some(100.0f32)),
            ("deathsentry", Some(100.0f32)),
            ("infernosentry", None),
            ("wakeofdestruction", None),
        ] {
            let entity = read(&format!("data/hd/character/enemy/{id}.json")).unwrap();
            let (block, note) = kind_emissive_block(&read, &entity, "lit");
            println!("EMISSIVE {id}: {block:?} ({note})");
            assert_eq!(block.map(|b| f32::from_bits(b[3])), want, "{id}: {note}");
        }
        for id in ["bladecreeper", "fallen1", "hellbovine", "valkyrie"] {
            let entity = read(&format!("data/hd/character/enemy/{id}.json")).unwrap();
            let (block, note) = kind_emissive_block(&read, &entity, "lit");
            println!("EMISSIVE {id}: {block:?} ({note})");
        }
    }

    /// The flag rule needs a non-attack clip only with its mode flag; no flags is the
    /// former rule; the drawn mode follows the D2MOO fallback chain to a loaded clip.
    #[test]
    fn kind_load_follows_mode_flags() {
        let table = "Id\tmDT\tmNU\tmWL\tmGH\tmA1\tmA2\tmBL\tmSC\tmS1\tmS2\tmS3\tmS4\tmDD\tmKB\tmSQ\tmRN\n\
                     wolf\t0\t1\t1\t1\t1\t1\t1\t1\t1\t0\t1\t1\t0\t1\t0\t1\n\
                     fallen1\t1\t1\t1\t1\t1\t0\t0\t0\t1\t1\t0\t0\t1\t1\t0\t1\n";
        let read = |p: &str| if p == "data/global/excel/monstats2.txt" { Ok(table.as_bytes().to_vec()) } else { Err(format!("{p}: none")) };
        let wolf = kind_mode_flags(&read, "wolf");
        let fallen = kind_mode_flags(&read, "Fallen1");
        assert!(flag_unset(wolf, "death") && flag_unset(wolf, "dead") && !flag_unset(wolf, "walk") && !flag_unset(wolf, "knockback"));
        assert!(["death", "dead", "neutral", "walk", "gethit", "knockback"].iter().all(|c| !flag_unset(fallen, c)), "an ordinary kind keeps every clip");
        assert_eq!(kind_mode_flags(&read, "notarow"), None);
        assert!(!flag_unset(None, "death"), "no flags: the former rule");
        use UnitMode as M;
        let has = |set: &'static [&'static str]| move |c: &str| set.contains(&c);
        assert_eq!(drawn_mode(M::Death, has(&["neutral", "walk"])), M::Neutral);
        assert_eq!(drawn_mode(M::Cast, has(&["neutral", "attack1"])), M::Attack1);
        assert_eq!(drawn_mode(M::Block, has(&["neutral", "gethit"])), M::GetHit);
        assert_eq!(drawn_mode(M::Skill3, has(&["neutral", "skill1"])), M::Skill1);
        assert_eq!(drawn_mode(M::Run, has(&["neutral", "walk"])), M::Walk);
        assert_eq!(drawn_mode(M::Knockback, has(&["neutral"])), M::Neutral);
        assert_eq!(drawn_mode(M::Walk, has(&["walk"])), M::Walk);
        assert_eq!(drawn_mode(M::GetHit, has(&[])), M::GetHit, "nothing loaded: the former skip");
        // Selectable fallen1 has mS2 (bit 9) set and loads `skill2`, so S2
        // plays its real warcry clip instead of falling back to S1 (ResurrectMode stand-up-from-corpse).
        assert!(selectable_wants_mode(true, fallen, 9));
        assert!(!selectable_wants_mode(true, fallen, 6));
        assert!(!selectable_wants_mode(true, wolf, 9));
        assert!(selectable_wants_mode(true, wolf, 6));
        assert!(selectable_wants_mode(true, wolf, 10));
        assert_eq!(drawn_mode(M::Skill2, has(&["neutral", "skill1", "skill2"])), M::Skill2);
    }

    /// spread + invis invariant (M-3): every living unit of a stage is drawn, held out of the simulation
    /// for a frame-side wait (budget, fur, ring), or pending with a named reason that does not hold it (no terrain
    /// window, failed bind, kind not loaded). Dying units and corpses are never held (they no longer act).
    #[test]
    fn held_units_are_the_living_frame_side_pending_units() {
        let classes: Vec<(UnitId, String, DrawClass)> = vec![
            (1, "hellbovine".into(), DrawClass::Living),
            (2, "goatman1".into(), DrawClass::Living),
            (3, "quillrat1".into(), DrawClass::Living),
            (4, "fallen1".into(), DrawClass::Living),
            (5, "fallen1".into(), DrawClass::Living),
            (6, "zombie1".into(), DrawClass::Living),
            (7, "brute1".into(), DrawClass::Living),
            (8, "fallen1".into(), DrawClass::Dying),
            (9, "fallen1".into(), DrawClass::Corpse),
        ];
        let states: HashMap<UnitId, DrawState> = [
            (1, DrawState::Ready),
            (2, DrawState::BindBudget),
            (3, DrawState::FurLoading),
            (4, DrawState::RingFull),
            (5, DrawState::NoDonor),
            (6, DrawState::Error),
            (8, DrawState::BindBudget),
            (9, DrawState::RingFull),
        ]
        .into_iter()
        .collect();
        assert_eq!(held_units(&classes, &states), vec![2, 3, 4]);
        let count = DrawCount::build(&classes, &states, 3, 456);
        let line = count.line();
        for id in [2u64, 3, 4, 5, 6, 7] {
            assert!(line.contains(&format!("unit {id} ")), "{line}");
        }
        assert!(line.contains(DrawState::BindBudget.reason()), "{line}");
    }

    /// At the user's settings (all kinds, density x8 = 64
    /// living, corpses, three banks per unit) every living unit is admitted to the ring sized by
    /// `draw_units_reachable`; a full ring refuses corpses first, then dying units, never a living unit while a
    /// corpse holds windows. The old x1 sizing (40 units) refused 24 living units in the same frame.
    #[test]
    fn ring_admits_every_living_unit_before_corpses() {
        let rules = crate::map_monsters::SpawnRules::default();
        let banks = 3u32;
        let live = crate::map_monsters::live_cap(rules.max_alive, 8);
        assert_eq!(live, 64);
        // Registry order mixes the classes (corpses of earlier kills come first in the registry).
        let classes: Vec<DrawClass> = std::iter::repeat_n(DrawClass::Living, live)
            .chain(std::iter::repeat_n(DrawClass::Dying, 20))
            .chain(std::iter::repeat_n(DrawClass::Corpse, rules.max_corpses))
            .collect();
        let n = classes.len();
        let units: Vec<(UnitId, DrawClass, u32)> = (0..n).map(|i| ((i + 1) as u64, classes[(i * 37) % n], banks)).collect();
        let living: Vec<u64> = units.iter().filter(|u| u.1 == DrawClass::Living).map(|u| u.0).collect();
        assert_eq!(living.len(), live);
        assert!(units.iter().take(8).any(|u| u.1 != DrawClass::Living), "classes interleaved");
        let windows = banks * crate::map_monsters::draw_units_reachable(&rules, 1) as u32;
        let refused = admit(&units, windows);
        assert!(refused.is_empty(), "the reachable ring holds every unit: {refused:?}");
        // The pre-invis ring (2 x max_alive + max_corpses units) refuses; living units still go first.
        let old = banks * (2 * rules.max_alive + rules.max_corpses) as u32;
        let refused = admit(&units, old);
        let fits = (old / banks) as usize;
        assert_eq!(units.len() - refused.len(), fits.min(units.len()));
        let living_refused = living.iter().filter(|id| refused.contains(id)).count();
        let corpse_admitted = units.iter().filter(|u| u.1 != DrawClass::Living && !refused.contains(&u.0)).count();
        assert!(living_refused == 0 || corpse_admitted == 0, "a living unit refused while a dying unit or corpse holds windows");
        // Order inside the living class is the registry order.
        let admitted_living: Vec<u64> = living.iter().copied().filter(|id| !refused.contains(id)).collect();
        assert_eq!(admitted_living, living[..admitted_living.len()].to_vec());
    }

    /// The invariant "living in sim = known to the draw list (ready) or explicitly pending with
    /// a reason": every registry unit is counted in exactly one kind row and every unit that is not ready is named
    /// with its state; a unit with no stage state (kind not loaded) is not submitted.
    #[test]
    fn draw_count_names_every_undrawn_unit() {
        let units: Vec<(UnitId, String, DrawClass)> = vec![
            (1, "hellbovine".into(), DrawClass::Living),
            (2, "quillrat1".into(), DrawClass::Living),
            (3, "quillrat1".into(), DrawClass::Living),
            (4, "fallen1".into(), DrawClass::Dying),
            (5, "fallen1".into(), DrawClass::Corpse),
            (6, "goatman1".into(), DrawClass::Living),
            (7, "zombie1".into(), DrawClass::Living),
        ];
        let states: HashMap<UnitId, DrawState> = [
            (1, DrawState::Ready),
            (2, DrawState::Ready),
            (3, DrawState::RingFull),
            (4, DrawState::Ready),
            (5, DrawState::NoDonor),
            (7, DrawState::Error),
        ]
        .into_iter()
        .collect();
        let c = DrawCount::build(&units, &states, 9, 456);
        let total: usize = c.rows.iter().map(|r| r.living + r.dying.0 + r.corpses.0).sum();
        assert_eq!(total, units.len(), "every registry unit in one row");
        let ready: usize = c.rows.iter().map(|r| r.ready + r.dying.1 + r.corpses.1).sum();
        assert_eq!(ready + c.undrawn.len(), units.len(), "ready or named");
        let q = c.rows.iter().find(|r| r.monstats == "quillrat1").unwrap();
        assert_eq!((q.living, q.submitted, q.ready), (2, 2, 1));
        let g = c.rows.iter().find(|r| r.monstats == "goatman1").unwrap();
        assert_eq!((g.living, g.submitted, g.ready), (1, 0, 0));
        assert_eq!(c.living_undrawn(), 3);
        assert_eq!(c.undrawn.iter().map(|u| (u.0, u.3)).collect::<Vec<_>>(), vec![(3, DrawState::RingFull), (6, DrawState::KindNotLoaded), (7, DrawState::Error), (5, DrawState::NoDonor)]);
        let line = c.line();
        assert!(line.contains("quillrat1 2/2/1") && line.contains("ring 9/456 windows") && line.contains("living not drawn 3"), "{line}");
        assert!(line.contains("unit 3 quillrat1 Living (pending: monster bank ring full this frame)"), "{line}");
        assert!(line.contains("fallen1 0/0/0 dying 1/1 corpses 1/0"), "{line}");
    }

    /// A unit outside the view is submitted and counted; the line does not name it as not loaded.
    #[test]
    fn a_unit_outside_the_view_is_counted_not_named() {
        let units: Vec<(UnitId, String, DrawClass)> =
            vec![(1, "zombie1".into(), DrawClass::Living), (2, "zombie1".into(), DrawClass::Living), (3, "zombie1".into(), DrawClass::Corpse), (4, "goatman1".into(), DrawClass::Living)];
        let states: HashMap<UnitId, DrawState> = [(1, DrawState::Ready), (2, DrawState::OutsideView), (3, DrawState::OutsideView)].into_iter().collect();
        let c = DrawCount::build(&units, &states, 1, 456);
        let z = c.rows.iter().find(|r| r.monstats == "zombie1").unwrap();
        assert_eq!((z.living, z.submitted, z.ready, z.corpses), (2, 2, 1, (1, 0)));
        assert_eq!((c.living_undrawn(), c.outside_view()), (2, 2));
        assert!(!DrawState::OutsideView.holds(), "a unit outside the view keeps acting");
        let line = c.line();
        assert!(line.contains("living not drawn 2 (2 of all classes outside the view, not staged)"), "{line}");
        assert!(line.contains("; not drawn: unit 4 goatman1 Living (kind not loaded (no actor set))") && !line.contains("zombie1 Living ("), "{line}");
    }

    fn installed_read() -> impl Fn(&str) -> std::result::Result<Vec<u8>, String> {
        move |rel: &str| d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    /// The connected host's blank presentation row can stage the installed pose named by server SC.
    #[test]
    #[ignore]
    fn installed_connected_cast_mode_keeps_its_original_pose() {
        use crate::map_external_units::ExternalUnits;
        use crate::world_frame::{
            KindReady, WorldUnit, WorldUnitCommand as Command, WorldUnits,
        };

        let read = installed_read();
        let kind = UnitKind::blank("andariel", "andariel");
        assert!(kind.skills.is_empty());
        let (actor, kind) = KindActors::load_tier_body(&read, kind, 0, true).unwrap();
        let duration = actor.set.duration("cast").expect("installed SC clip");
        assert!((duration - 1.166_667).abs() < 0.001, "{duration}");
        assert_eq!(kind.clip_seconds("cast"), duration);
        assert!(kind.skills.is_empty());

        let mut units = WorldUnits::default();
        let mut stage = ExternalUnits::default();
        let mut unit = WorldUnit {
            server_id: 51,
            generation: 1,
            monstats: kind.monstats,
            entity_path: entity_path(&kind.hd_dir),
            ground_xz: [100., 200.],
            destination_xz: None,
            speed_xz: None,
            facing: Some(0.),
            monmode: 1,
            corpse_hidden: false,
            mode_token: 1,
            skill: None,
            life: 1.,
            hit_class: None,
            ghostly_mode: None,
            parts: None,
            color_shift: None,
            frozen: false,
            shattered: false,
        };
        let ready = |_: &str, _: &str| KindReady::Ready;
        let floor = |_: f32, _: f32| Some(2.);
        let key = unit.key().unwrap();
        assert_eq!(units.apply(vec![Command::Spawn(unit.clone())], 2.).spawned, 1);
        assert_eq!(units.stage(2., &ready, &floor, &mut stage).drawn, 1);

        unit.monmode = 7;
        unit.mode_token = 2;
        unit.ground_xz = [102., 202.];
        assert_eq!(units.apply(vec![Command::Update(unit.clone())], 3.).updated, 1);
        assert_eq!(units.stage(3.4, &ready, &floor, &mut stage).drawn, 1);
        let staged = stage.get(key).unwrap();
        assert_eq!(staged.pos, [102., 2., 202.]);
        assert_eq!(staged.mode, UnitMode::Cast);
        let t = cow_clip_t(staged.mode, staged.clip_t, duration);
        assert!((t - 0.4).abs() < 0.001, "{t}");
        let cast = actor.set.pose_matrices(staged.mode.clip(), t).unwrap();
        let neutral = actor.set.pose_matrices("neutral", 0.).unwrap();
        assert_ne!(cast.world, neutral.world);

        let remove = Command::Remove { server_id: unit.server_id, generation: unit.generation };
        assert_eq!(units.apply(vec![remove, Command::Update(unit.clone())], 4.).refused.len(), 1);
        assert_eq!(units.stage(4., &ready, &floor, &mut stage).drawn, 0);
        assert!(stage.is_empty());
        unit.generation += 1;
        unit.monmode = 1;
        unit.mode_token = 3;
        let replacement = unit.key().unwrap();
        assert_eq!(units.apply(vec![Command::Spawn(unit)], 5.).spawned, 1);
        assert_eq!(units.stage(5., &ready, &floor, &mut stage).drawn, 1);
        assert!(stage.get(key).is_none());
        assert_eq!(stage.get(replacement).unwrap().mode, UnitMode::Neutral);
    }

    /// Loads the installed cow when D2R_GAME_FILES (or the extraction root) has it; prints the facts.
    #[test]
    fn installed_hell_bovine_loads_when_present() {
        let read = installed_read();
        let (c, k) = Cows::load(&read, UnitKind::hell_bovine(), 32).unwrap();
        println!("{}", c.receipt());
        let cow = &c.kinds[0];
        for c in COW_CLIPS.iter().filter(|c| !OPTIONAL_CLIPS.contains(*c)) {
            assert!(k.clip_seconds.iter().any(|(n, _)| n == c), "{c}: {:?}", k.clip_seconds);
        }
        assert!((k.clip_seconds("attack1") - 1.1666667).abs() < 1e-3, "{:?}", k.clip_seconds);
        assert!(UnitMode::Dead.looped());
        // head_fur / tail_fur load as StandardHair with the original default MaskTexture (black4x4_alb).
        assert_eq!(cow.set.hair.len(), 2, "{:?}", cow.set.withheld);
        let fur_withheld = cow.set.withheld.iter().filter(|w| w["mesh"].as_str().is_some_and(|m| m.contains("fur"))).count();
        assert_eq!(fur_withheld, 0, "{:?}", cow.set.withheld);
        for m in &cow.set.hair {
            for g in &m.groups {
                // Only the missing name takes the default; the existing Albedo / HRT / Flow entries stay.
                assert_eq!(g.maps.get("MaskTexture").map(|s| s.as_str()), Some(d2r_map::generation::model_import::MISSING_MAP_TEXTURE), "{}", m.name);
                assert!(["AlbedoTexture", "HRTTexture", "FlowTexture"].iter().all(|u| g.maps.get(*u).is_some_and(|p| p != d2r_map::generation::model_import::MISSING_MAP_TEXTURE)), "{}: {:?}", m.name, g.maps);
            }
        }
        if std::env::var(COW_WEAPON_ENV).is_err() {
            // seeded: every rhand variant of the entity, in file order (= the monstats2 RHv order)
            assert!(cow.weapon_seeded && cow.weapon_note.is_empty(), "{}", cow.weapon_note);
            assert_eq!(cow.weapons.iter().map(|w| w.variant.as_str()).collect::<Vec<_>>(), ["hal", "pax", "btx"]);
            assert_eq!(cow.weapons.iter().map(|w| w.socket_name.as_str()).collect::<Vec<_>>(), ["R_weapon_attach"; 3]);
            assert_eq!(cow.weapons[1].model_paths, ["data/hd/items/weapon/polearm/_monsters/hell_bovine_halberd/hell_bovine_halberd_lod0.model"]);
            assert_eq!(c.ring_windows, 64, "one cow bank + one weapon bank per unit");
        }
    }

    /// The effect entity of the torch unit definition (shape of the installed torch.json).
    #[test]
    fn item_vfx_reads_the_torch_flame_entity() {
        let item = br#"{"entities":[{"name":"entity_root","components":[{"type":"SkeletonDefinitionComponent","filename":"data/hd/items/dropped_items/skeleton/dropped_items.skeleton"},{"type":"TransformDefinitionComponent","position":{"x":0.78,"y":0.0,"z":0.2},"orientation":{"x":0.0,"y":-0.21643962,"z":0.0,"w":0.976296},"scale":{"x":1,"y":1,"z":1}}]},
            {"name":"torch_flame","components":[{"type":"EntityAttachmentDefinitionComponent","targetbone":"translate"},{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/items/misc/torch/vfx_item_misc_torch_flame.particles","hardKillOnDestroy":true},{"type":"TransformDefinitionComponent","position":{"x":0.0,"y":2.25,"z":0.0},"orientation":{"x":0,"y":0,"z":0,"w":1},"scale":{"x":1,"y":1,"z":1}}]},
            {"name":"entity_model","components":[{"type":"ModelDefinitionComponent","filename":"data/hd/items/misc/torch/torch/torch.model"}]}]}"#;
        let v = item_vfx(item).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].entity.as_str(), v[0].program.as_str(), v[0].target_bone.as_str(), v[0].hard_kill), ("torch_flame", APPROVED_ITEM_VFX[0], "translate", true));
        let mut want = d2r_animation::identity();
        want[13] = 2.25;
        assert_eq!(v[0].local, want);
        assert_eq!(item_skeleton(item).unwrap().as_deref(), Some("data/hd/items/dropped_items/skeleton/dropped_items.skeleton"));
    }

    /// The owner rotation read back from a composed matrix (with per-axis scale) is the source quaternion.
    #[test]
    fn rotation_of_inverts_compose() {
        for q in [[0.0f32, -0.21643962, 0.0, 0.976296], [0.0, 0.3826834, 0.0, 0.9238795], [0.5, 0.5, -0.5, 0.5], [1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]] {
            let m = d2r_animation::compose(&d2r_animation::Transform { flags: 0, translation: [1.0, 2.0, 3.0], rotation: q, scale: [1.2, 0., 0., 0., 1.1, 0., 0., 0., 1.1] }).unwrap();
            let r = rotation_of(&m);
            let dot: f32 = r.iter().zip(q).map(|(a, b)| a * b).sum();
            assert!((dot.abs() - 1.0).abs() < 1e-5, "{q:?} -> {r:?}");
        }
    }

    /// The flame owner is the torch entity world of
    /// the Fallen's last drawn frame: it follows the unit while it is drawn, holds the last drawn pose while the unit
    /// is not drawn and after its pose left with the unit (until the hard kill), and never falls back to the origin
    /// or another unit. World = anchor + path offset (the instance's view is translate(anchor)).
    #[test]
    fn torch_flame_holds_the_last_drawn_fallen_pose() {
        use crate::map_particles::castapi::EffectMotion;
        let (unit, other, program) = (0x1160_f1a3_u64, 0x1160_f1a4_u64, APPROVED_ITEM_VFX[0]);
        let pose_at = |x: f32, frame: u64| {
            let mut w = d2r_animation::identity();
            (w[12], w[13], w[14]) = (x, 1.5, -12.0);
            ItemFxPose { world: w, frame, hard_kill: true }
        };
        let put = |u: u64, p: ItemFxPose| ITEM_FX_POSES.lock().unwrap().insert((u, program.to_string()), p);
        let world = |f: &ItemFxFollow| {
            let (s, _) = f.path(0.0);
            std::array::from_fn::<f32, 3, _>(|j| f.anchor[j] + s[j])
        };
        put(unit, pose_at(40.0, 1));
        let f = ItemFxFollow::new(unit, program, &pose_at(40.0, 1));
        assert_eq!(world(&f), [40.0, 1.5, -12.0]);
        // Drawn again after a step: the flame follows.
        put(unit, pose_at(42.0, 2));
        put(other, pose_at(3.0, 2));
        assert_eq!(world(&f), [42.0, 1.5, -12.0]);
        // Not drawn (out of view, ring full, no donor): the pose is not rewritten; the flame stays at the torch.
        put(other, pose_at(4.0, 3));
        assert_eq!(world(&f), [42.0, 1.5, -12.0]);
        // The unit left the registry: its pose is dropped; the flame holds the last pose until its hard kill.
        retain_item_fx_poses(&|u| u != unit);
        assert_eq!(item_fx_pose(unit, program), None);
        assert_eq!(world(&f), [42.0, 1.5, -12.0]);
        assert_eq!(f.speed_at(0.0), 0.0);
        retain_item_fx_poses(&|u| u != other);
    }

    /// torch_fix record guard (user zip -42 log: layer 14 had 10 live particles, 9 packed records): most live
    /// particles per layer of the installed flame under the pack's host (SlotRule::ReferenceAddsSlot) and the live
    /// cast host (SlotRule::Native), stationary and walking owner, for `D2R_TORCH_PROBE_S` seconds (default 120).
    #[test]
    #[ignore = "reads the installed flame program (GameFiles)"]
    fn torch_flame_live_counts() {
        use d2r_particles::pvm::{EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
        let bytes = installed_read()(APPROVED_ITEM_VFX[0]).unwrap();
        let program = std::sync::Arc::new(EffectProgram::bind(&bytes).unwrap());
        let secs: usize = std::env::var("D2R_TORCH_PROBE_S").ok().and_then(|v| v.parse().ok()).unwrap_or(120);
        for (rule, label) in [(SlotRule::ReferenceAddsSlot, "pack host"), (SlotRule::Native, "live host")] {
            for walk in [0.0f32, 5.0] {
                let mut most_all = vec![0usize; program.layers.len()];
                let mut first_over: Vec<(u64, usize, usize)> = vec![];
                for n in 0..24u64 {
                    let root_word = d2r_particles::pvm::set::root_word_policy(APPROVED_ITEM_VFX[0], n);
                    let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word }, slot_rule: rule, native_axes: matches!(rule, SlotRule::Native), allow_reference_stubs: true, ..Default::default() };
                    let mut inst = crate::map_particles::cast::new_instance(program.clone(), cfg).unwrap();
                    let mut most = vec![0usize; program.layers.len()];
                    for f in 0..secs * 60 {
                        inst.set_owner_pose([walk * f as f32 / 60.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
                        inst.set_effect_running(true);
                        let _ = inst.set_host_int("__a_MonsterState", 1);
                        inst.tick_frame(1.0 / 60.0).unwrap();
                        for (l, x) in most.iter_mut().enumerate() {
                            let a = inst.alive(l);
                            if a > *x && f >= 600 && a > most_all[l].max(*x) {
                                first_over.push((n, l, f));
                            }
                            *x = (*x).max(a);
                        }
                    }
                    for (a, b) in most_all.iter_mut().zip(&most) {
                        *a = (*a).max(*b);
                    }
                }
                eprintln!("TORCH {label} walk {walk}: most live per layer over 24 seeds x {secs} s: {most_all:?}; new maxima after frame 600 (seed, layer, frame): {:?}", &first_over[..first_over.len().min(12)]);
            }
        }
    }

    #[test]
    fn torch_switch_withholds_only_the_torch() {
        assert!(attachment_withheld("rhand", "fla"));
        assert!(!attachment_withheld("rhand", "axe"));
        if std::env::var(TORCH_ENV).is_err() {
            assert!(!attachment_withheld("shield", "tch"));
        }
    }

    /// The attachment rows of the unit definition (shape of the installed hellbovine.json).
    #[test]
    fn weapon_attachment_reads_local_scale_translation_and_socket() {
        let entity = br#"{"entities":[{"name":"entity_rhand_hal","components":[{"type":"UnitAttachmentComponent","filename":"data/hd/items/a.json","overrideBoneName":"","part":"rhand","variant":"hal",
            "attachmentTransform":{"translation":{"x":0.0,"y":-0.3,"z":0.0},"rotation":{"x":0.0,"y":0.0,"z":0.0},"scale":{"x":1.4,"y":1.4,"z":1.4}}}]},
            {"name":"entity_rhand_pax","components":[{"type":"UnitAttachmentComponent","filename":"data/hd/items/b.json","overrideBoneName":"","part":"rhand","variant":"pax",
            "attachmentTransform":{"translation":{"x":0.0,"y":0.0,"z":0.0},"rotation":{"x":0.0,"y":0.0,"z":0.0},"scale":{"x":1.4,"y":1.0,"z":1.4}}}]}]}"#;
        let (item, bone, m) = weapon_attachment(entity, "hal").unwrap();
        assert_eq!((item.as_str(), bone.as_str()), ("data/hd/items/a.json", "R_weapon_attach"));
        assert_eq!(m, [1.4, 0., 0., 0., 0., 1.4, 0., 0., 0., 0., 1.4, 0., 0., -0.3, 0., 1.]);
        let (_, _, p) = weapon_attachment(entity, "pax").unwrap();
        assert_eq!(p[5], 1.0);
        assert!(weapon_attachment(entity, "btx").is_err());
        let item = br#"{"entities":[{"components":[{"type":"ModelDefinitionComponent","filename":"data/hd/items/x/halberd.model"}]}]}"#;
        assert_eq!(item_models(item).unwrap(), ["data/hd/items/x/halberd_lod0.model"]);
    }

    /// Blood Raven's body draws monstats2 TRv `hvy` (her entity has only a torso / hvy part); her bow is an
    /// attachment of that part (socket L_weapon_attach, scale 0.8); kinds listing `lit` (or nothing) keep `lit`.
    #[test]
    fn body_variant_and_torso_attachment() {
        let mut k = UnitKind::hell_bovine();
        assert_eq!(crate::map_units::body_variant(&k), "lit");
        k.components[COMPONENT_TR] = vec!["hvy".into()];
        assert_eq!(crate::map_units::body_variant(&k), "hvy");
        k.components[COMPONENT_TR] = vec!["med".into(), "lit".into()];
        assert_eq!(crate::map_units::body_variant(&k), "lit");
        k.components[COMPONENT_TR] = vec![];
        assert_eq!(crate::map_units::body_variant(&k), "lit");
        let entity = br#"{"entities":[{"name":"u","components":[{"type":"UnitRootComponent"}]},
            {"name":"t","components":[{"type":"UnitPartComponent","part":"torso","variant":"hvy"},{"type":"UnitAttachmentComponent","filename":"data/hd/items/weapon/bow/_monsters/corrupt_rogue_bow.json","overrideBoneName":"L_weapon_attach","part":"torso","variant":"hvy","attachmentTransform":{"translation":{"x":0.0,"y":0.0,"z":0.0},"rotation":{"x":0.0,"y":0.0,"z":0.0},"scale":{"x":0.8,"y":0.8,"z":0.8}}}]}]}"#;
        assert_eq!(part_variants(entity, "torso").unwrap(), ["hvy"]);
        let (item, bone, m) = attachment(entity, "torso", "hvy").unwrap();
        assert_eq!((item.as_str(), bone.as_str()), ("data/hd/items/weapon/bow/_monsters/corrupt_rogue_bow.json", "L_weapon_attach"));
        assert_eq!(m, [0.8, 0., 0., 0., 0., 0.8, 0., 0., 0., 0., 0.8, 0., 0., 0., 0., 1.]);
    }

    /// kinds: an empty attachmentTransform is the identity; the shield slot defaults to shield_attach; an
    /// override bone wins; the root scale and the variant identity check read the entity shape.
    #[test]
    fn shield_attachment_defaults_and_identity_transform() {
        let entity = br#"{"entities":[{"name":"u","components":[{"type":"UnitRootComponent"},{"type":"TransformDefinitionComponent","scale":{"x":1.2,"y":1.1,"z":1.1}},{"type":"VariantDefinitionComponent","filename":"v.json"}]},
            {"name":"sh","components":[{"type":"UnitAttachmentComponent","filename":"data/hd/items/buc.json","overrideBoneName":"","part":"shield","variant":"buc","attachmentTransform":{}}]},
            {"name":"tch","components":[{"type":"UnitAttachmentComponent","filename":"data/hd/items/tch.json","overrideBoneName":"L_weapon_attach","part":"shield","variant":"tch","attachmentTransform":{}}]}]}"#;
        let (item, bone, m) = attachment(entity, "shield", "buc").unwrap();
        assert_eq!((item.as_str(), bone.as_str()), ("data/hd/items/buc.json", "shield_attach"));
        assert_eq!(m, [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]);
        assert_eq!(attachment(entity, "shield", "tch").unwrap().1, "L_weapon_attach");
        assert_eq!(part_variants(entity, "shield").unwrap(), ["buc", "tch"]);
        assert_eq!(root_scale(entity).unwrap(), [1.2, 1.1, 1.1]);
        let id = r#"{"colorAdjustment":{"x":0,"y":0,"z":0,"w":1},"hueAdjustment0":{"x":0,"y":0,"z":0,"w":0},"hueAdjustment1":{"x":0,"y":0,"z":0,"w":0},"satAdjustment0":{"x":0,"y":0,"z":0,"w":0},"satAdjustment1":{"x":0,"y":0,"z":0,"w":0},"colorTint":{"x":0,"y":0,"z":0,"w":0}}"#;
        let tint = id.replace(r#""colorTint":{"x":0"#, r#""colorTint":{"x":0.5"#);
        let table = format!(r#"{{"entries":[{{"transforms":[{tint},{tint},{tint}]}},{{"transforms":[{tint},{tint},{tint}]}},{{"transforms":[{id},{id},{id}]}},{{"transforms":[{tint},{tint},{tint}]}}]}}"#);
        let read = |p: &str| if p == "v.json" { Ok(table.clone().into_bytes()) } else { Err(p.to_string()) };
        assert_eq!(variant_identity(entity, &read, 0).unwrap(), Some(("v.json".to_string(), 2, true)));
        assert_eq!(variant_identity(entity, &read, 1).unwrap(), Some(("v.json".to_string(), 3, false)));
    }

    /// With the installed tables, every rolled RH code of the kind names a loaded rhand
    /// variant (killorb hold: the seeded build drew no weapon at all).
    #[test]
    fn installed_rh_codes_match_loaded_weapons() {
        let read = installed_read();
        let (ms, ms2) = (read("data/global/excel/monstats.txt").unwrap(), read("data/global/excel/monstats2.txt").unwrap());
        let (ms, ms2) = (String::from_utf8_lossy(&ms).into_owned(), String::from_utf8_lossy(&ms2).into_owned());
        let head = ms2.lines().next().unwrap_or("");
        let row = ms2.lines().find(|l| l.split('\t').next().is_some_and(|v| v.eq_ignore_ascii_case("hellbovine"))).unwrap_or("");
        for (h, v) in head.split('\t').zip(row.split('\t')) {
            if h.ends_with('v') || h.contains("Pieces") || h.eq_ignore_ascii_case("id") {
                println!("monstats2 hellbovine {h:?} = {v:?}");
            }
        }
        let (k, notes) = crate::map_monsters::kind_from_tables(UnitKind::hell_bovine(), &ms, &ms2);
        println!("notes {notes:?} components {:?}", k.components);
        let (c, _) = Cows::load(&read, UnitKind::hell_bovine(), 32).unwrap();
        let variants: Vec<&str> = c.kinds[0].weapons.iter().map(|w| w.variant.as_str()).collect();
        for code in &k.components[crate::map_units::COMPONENT_RH] {
            assert!(variants.contains(&code.as_str()), "RH code {code:?} not among loaded variants {variants:?}");
        }
        assert!(!k.components[crate::map_units::COMPONENT_RH].is_empty());
    }

    /// kinds: the approved batch-1 kinds load from the installed files with the tables (one actor set each,
    /// one shared ring), their AnimData hit frames read, and the cow's AnimData matches its known hit frames.
    #[test]
    fn installed_approved_kinds_load() {
        let read = installed_read();
        let (ms, ms2, ad) = (read("data/global/excel/monstats.txt").unwrap(), read("data/global/excel/monstats2.txt").unwrap(), read("data/global/animdata.d2").unwrap());
        let (ms, ms2) = (String::from_utf8_lossy(&ms).into_owned(), String::from_utf8_lossy(&ms2).into_owned());
        let records = crate::map_units::animdata_records(&ad).unwrap();
        let mut kinds = vec![];
        for a in crate::map_monsters::APPROVED_KINDS {
            let base = if a.monstats == "hellbovine" { UnitKind::hell_bovine() } else { UnitKind::blank(a.monstats, a.hd_dir) };
            let (mut k, notes) = crate::map_monsters::kind_from_tables(base, &ms, &ms2);
            let (hits, missing) = crate::map_units::hit_frames_from_animdata(&k, &records);
            println!("{} code {} basew {} notes {notes:?} hits {hits:?} missing {missing:?} components {:?}", k.monstats, k.code, k.base_w, k.components);
            if a.monstats == "hellbovine" {
                let get = |m: &str| hits.iter().find(|h| h.0 == m).map(|h| (h.1, h.2));
                assert_eq!(get("attack1"), Some((9, 19)), "{hits:?}");
                assert_eq!(get("attack2"), Some((8, 19)), "{hits:?}");
            }
            if !hits.is_empty() {
                k.hit_frames = hits;
            }
            // Her skills (the viewer's start reads them the same way) so the cast clip loads.
            if a.monstats == "andariel" {
                let txt = |p: &str| String::from_utf8_lossy(&read(p).unwrap()).into_owned();
                let notes = crate::map_monsters::kind_skills(&mut k, &ms, &txt("data/global/excel/skills.txt"), &txt("data/global/excel/monseq.txt"), &txt("data/global/excel/missiles.txt"));
                println!("andariel skills {notes:?}");
            }
            kinds.push(k);
        }
        let (c, loaded) = Cows::load_kinds(&read, kinds, 32);
        println!("{}", c.receipt());
        assert!(c.withheld.is_empty(), "{:?}", c.withheld);
        // Fallenshaman1 and andariel (andariel) in the list.
        assert_eq!(c.kind_names(), ["hellbovine", "fallen1", "zombie1", "quillrat1", "brute1", "corruptrogue1", "cr_lancer1", "fallen2", "foulcrow1", "goatman1", "fallenshaman1", "andariel", "duriel", "bloodraven", "cowking", "cr_archer1"]); // duriel HOOK; boss preset-only kinds last
        // The preset-only kinds load (missile A1 counts; Blood Raven draws her TRv hvy body, the others lit).
        for (id, missile, variant) in [("bloodraven", "raven1", "hvy"), ("cr_archer1", "cr_arrow1", "lit"), ("cowking", "", "lit")] {
            let k = loaded.iter().find(|k| k.monstats == id).unwrap();
            let actor = c.kinds.iter().find(|k| k.monstats == id).unwrap();
            assert!(crate::map_monsters::PRESET_ONLY_KINDS.contains(&id));
            assert_eq!((k.missiles[0].as_str(), actor.body_variant.as_str()), (missile, variant), "{id}");
            assert!(k.clip_seconds.iter().any(|(clip, _)| clip == "attack1"), "{id} {:?}", k.clip_seconds);
        }
        // Her cast clip loads with her SC spray; no knockback clip is required.
        let andy = loaded.iter().find(|k| k.monstats == "andariel").unwrap();
        println!("ANDARIEL clips {:?} attacks {:?}", andy.clip_seconds, andy.attack_modes());
        assert!(!andy.clip_seconds.iter().any(|(c, _)| c == "knockback"));
        assert!((andy.clip_seconds("cast") - 1.1666667).abs() < 1e-3, "{:?}", andy.clip_seconds);
        assert!((andy.cast_action_seconds(&andy.skills[1]).unwrap() - 9.0 / 16.0 * andy.clip_seconds("attack1")).abs() < 1e-5);
        for id in ["fallen2", "foulcrow1", "goatman1"] {
            let k = loaded.iter().find(|k| k.monstats == id).unwrap();
            println!("TEASERKIND {id} attacks {:?} clips {:?}", k.attack_modes(), k.clip_seconds);
        }
        // no attack2 clip in the Dark units (A1 only); the Beast has both; the flail is withheld.
        for (id, modes) in [("corruptrogue1", vec![UnitMode::Attack1]), ("cr_lancer1", vec![UnitMode::Attack1]), ("brute1", vec![UnitMode::Attack1, UnitMode::Attack2])] {
            let k = loaded.iter().find(|k| k.monstats == id).unwrap();
            assert_eq!(k.attack_modes(), modes, "{id} {:?}", k.clip_seconds);
        }
        let hunter = c.kinds.iter().find(|k| k.monstats == "corruptrogue1").unwrap();
        let hunter_parts: Vec<(&str, &str)> = hunter.weapons.iter().map(|w| (w.part.as_str(), w.variant.as_str())).collect();
        println!("corruptrogue1 attachments {hunter_parts:?} notes {}", hunter.weapon_note);
        assert!(hunter_parts.contains(&("rhand", "clb")) && !hunter_parts.contains(&("rhand", "fla")), "{hunter_parts:?}");
        let beast = c.kinds.iter().find(|k| k.monstats == "brute1").unwrap();
        let enabled = crate::map_cold::variant_enabled(std::env::var("D2R_VARIANT_COLOR").ok().as_deref());
        assert_eq!(beast.palette.receipt["applied"], json!(enabled), "{}", beast.palette.receipt);
        for k in &loaded {
            for m in k.attack_modes() {
                assert!(k.clip_seconds(m.clip()) > 0.0, "{} {:?}", k.monstats, k.clip_seconds);
            }
            assert!(k.clip_seconds("walk") > 0.0 && k.clip_seconds("death") > 0.0, "{} {:?}", k.monstats, k.clip_seconds);
        }
        let quill = loaded.iter().find(|k| k.monstats == "quillrat1").unwrap();
        assert_eq!(quill.attack_modes(), [UnitMode::Attack1], "A2 fires spike1 (withheld)");
        let fallen = c.kinds.iter().find(|k| k.monstats == "fallen1").unwrap();
        assert_eq!(fallen.scale, [1.2, 1.1, 1.1]);
        let fallen_parts: Vec<(&str, &str)> = fallen.weapons.iter().map(|w| (w.part.as_str(), w.variant.as_str())).collect();
        // The torch loads with its approved flame entity (translate bone, local (0, 2.25, 0), hard kill).
        assert!(fallen_parts.contains(&("shield", "tch")), "torch drawn: {fallen_parts:?}");
        let torch = fallen.weapons.iter().find(|w| w.variant == "tch").unwrap();
        assert_eq!((torch.socket_name.as_str(), torch.vfx.len()), ("L_weapon_attach", 1));
        let flame = &torch.vfx[0];
        assert_eq!((flame.vfx.program.as_str(), flame.vfx.target_bone.as_str(), flame.vfx.hard_kill), (APPROVED_ITEM_VFX[0], "translate", true));
        assert_eq!(&flame.vfx.local[12..15], &[0.0, 2.25, 0.0]);
        println!("TORCH flame in item {:?}", flame.in_item);
        println!("fallen1 attachments {:?}", fallen.weapons.iter().map(|w| (w.part.as_str(), w.variant.as_str(), w.socket_name.as_str(), w.model_paths.len())).collect::<Vec<_>>());
        assert!(fallen_parts.iter().any(|p| p.0 == "rhand"), "{fallen_parts:?}");
    }

    /// kinds batch 2 probe: the Cold Plains kinds' HD entity, palette entry and load result (prints only).
    #[test]
    fn installed_cold_plains_monster_probe() {
        let read = installed_read();
        let (ms, ms2, ad) = (read("data/global/excel/monstats.txt").unwrap(), read("data/global/excel/monstats2.txt").unwrap(), read("data/global/animdata.d2").unwrap());
        let (ms, ms2) = (String::from_utf8_lossy(&ms).into_owned(), String::from_utf8_lossy(&ms2).into_owned());
        let records = crate::map_units::animdata_records(&ad).unwrap();
        for p in ["data/hd/character/monsters.json", "data/hd/character/enemy/monsters.json", "data/hd/global/excel/monsters.json"] {
            if let Ok(b) = read(p) {
                let t = String::from_utf8_lossy(&b);
                for id in ["brute1", "corruptrogue1", "cr_lancer1"] {
                    let low = t.to_ascii_lowercase();
                    if let Some(i) = low.find(&format!("\"{id}\"")) {
                        println!("PROBE {p} {id}: {}", &t[i..(i + 120).min(t.len())].replace(char::from(10), " "));
                    }
                }
            }
        }
        for (id, dirs) in [("brute1", ["brute1", "brute2"]), ("corruptrogue1", ["corruptrogue1", "corruptrogue1"]), ("cr_lancer1", ["cr_lancer1", "cr_lancer1"])] {
            for d in dirs {
                let path = entity_path(d);
                let Ok(e) = read(&path) else {
                    println!("PROBE {id} {path}: not readable");
                    continue;
                };
                let (mut k, notes) = crate::map_monsters::kind_from_tables(UnitKind::blank(id, d), &ms, &ms2);
                let (hits, missing) = crate::map_units::hit_frames_from_animdata(&k, &records);
                if !hits.is_empty() {
                    k.hit_frames = hits.clone();
                }
                println!("PROBE {id} dir {d}: TransLvl {} code {} attacks {:?} hits {hits:?} missing {missing:?} components {:?} notes {notes:?}", k.trans_lvl, k.code, k.attack_modes(), k.components);
                println!("PROBE {id} palette {:?}", variant_identity(&e, &read, k.trans_lvl));
                println!("PROBE {id} clips {:?}", clip_names(&read, d));
                match Cows::load(&read, k, 32) {
                    Ok((c, k2)) => println!("PROBE {id} LOADED clips {:?} receipt {}", k2.clip_seconds, c.receipt()),
                    Err(e) => println!("PROBE {id} LOAD ERROR {e}"),
                }
            }
        }
    }

    /// kinds batch 2 probe: TrackGroups of the Dark units' clips and their repeated track names (prints only).
    #[test]
    fn installed_dark_track_groups_probe() {
        let read = installed_read();
        for d in ["corruptrogue1", "cr_lancer1"] {
            let path = format!("data/hd/character/enemy/{d}/animation/combined.animations");
            let b = read(&path).unwrap();
            let mut r = d2r_assets::gr2::Reader::new(&b).unwrap();
            let root = r.root();
            let f = r.find(root, "Animations").unwrap();
            for a in r.array(f).unwrap() {
                let nf = r.find(a, "Name").unwrap();
                let name = r.string(nf).unwrap();
                if !["walk", "attack1", "neutral"].contains(&name.as_str()) {
                    continue;
                }
                let gf = r.find(a, "TrackGroups").unwrap();
                let mut seen: std::collections::BTreeMap<String, Vec<usize>> = Default::default();
                let groups = r.array(gf).unwrap();
                let mut gnames = vec![];
                for (gi, g) in groups.iter().enumerate() {
                    let gn = r.find(*g, "Name").ok().and_then(|x| r.string(x).ok()).unwrap_or_default();
                    let tf = r.find(*g, "TransformTracks").unwrap();
                    let tracks = r.array(tf).unwrap();
                    gnames.push((gn, tracks.len()));
                    for t in tracks {
                        let x = r.find(t, "Name").unwrap();
                        seen.entry(r.string(x).unwrap()).or_default().push(gi);
                    }
                }
                let dups: Vec<(&String, &Vec<usize>)> = seen.iter().filter(|(_, v)| v.len() > 1).collect();
                println!("TRACKS {d} {name}: groups {gnames:?} duplicates {dups:?}");
            }
        }
    }

    /// kinds batch 2 probe: are the repeated Dark-unit walk tracks equal, and are those bones in the skeleton (prints only).
    #[test]
    fn installed_dark_track_equal_probe() {
        let read = installed_read();
        for d in ["corruptrogue1", "cr_lancer1"] {
            let Ok(ent) = read(&format!("data/hd/character/enemy/{d}.json")) else { continue };
            let text = String::from_utf8_lossy(&ent).to_string();
            let skel = text.split('"').find(|x| x.ends_with(".skeleton")).map(str::to_string);
            let bones: Vec<String> = skel.as_ref().and_then(|p| read(p).ok()).map(|b| {
                let s = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(&b).unwrap()).unwrap();
                s.bones.iter().map(|b| b.name.clone()).collect()
            }).unwrap_or_default();
            println!("EQUAL {d} skeleton {skel:?} bones {}", bones.len());
            let b = read(&format!("data/hd/character/enemy/{d}/animation/combined.animations")).unwrap();
            let mut r = d2r_assets::gr2::Reader::new(&b).unwrap();
            let root = r.root();
            let f = r.find(root, "Animations").unwrap();
            for a in r.array(f).unwrap() {
                let nf = r.find(a, "Name").unwrap();
                let name = r.string(nf).unwrap();
                let gf = r.find(a, "TrackGroups").unwrap();
                let groups = r.array(gf).unwrap();
                let mut seen: std::collections::BTreeMap<String, Vec<(String, Vec<f32>)>> = Default::default();
                for g in groups.iter() {
                    let gn = r.find(*g, "Name").ok().and_then(|x| r.string(x).ok()).unwrap_or_default();
                    let tf = r.find(*g, "TransformTracks").unwrap();
                    for t in r.array(tf).unwrap() {
                        let x = r.find(t, "Name").unwrap();
                        let tn = r.string(x).unwrap();
                        let mut flat = vec![];
                        for (c, dim) in [("OrientationCurve", 4usize), ("PositionCurve", 3), ("ScaleShearCurve", 9)] {
                            let cf = r.find(t, c).unwrap();
                            let node = r.object(cf).unwrap();
                            let cv = d2r_animation::decode::read_curve(&mut r, node, dim).unwrap();
                            flat.extend(cv.times.iter().copied());
                            flat.extend(cv.controls.iter().flatten().copied());
                        }
                        seen.entry(tn).or_default().push((gn.clone(), flat));
                    }
                }
                for (tn, v) in seen.iter().filter(|(_, v)| v.len() > 1) {
                    let same = v.windows(2).all(|w| w[0].1 == w[1].1);
                    let maxd = v.iter().skip(1).map(|x| if x.1.len() == v[0].1.len() { x.1.iter().zip(&v[0].1).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max) } else { f32::INFINITY }).fold(0f32, f32::max);
                    println!("EQUAL {d} {name} {tn}: groups {:?} identical {same} maxdiff {maxd} inSkeleton {}", v.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), bones.contains(tn));
                }
            }
        }
    }

    /// Cross-skeleton enemies (`skmage_fire1`/`skmage_ltng1`/`skmage_pois1` sharing
    /// `sk_archer1.skeleton` with their own `combined.animations`, plus `trappedsoul2` -> `trappedsoul1` and
    /// `warputriddefiler` -> `putriddefiler1` falling back to their skeleton parent's `combined.animations`) must
    /// load cleanly via `KindActors::load_tier_body_at` without `Source animation not found`.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn cross_skeleton_enemy_loads_own_or_parent_bundle() {
        d2r_assets::gamefiles::require();
        let read = installed_read();
        let (ms, ms2) = (
            String::from_utf8_lossy(&read("data/global/excel/monstats.txt").unwrap()).into_owned(),
            String::from_utf8_lossy(&read("data/global/excel/monstats2.txt").unwrap()).into_owned(),
        );
        for (monstats, hd_dir) in [
            ("skmage_fire1", "skmage_fire1"),
            ("skmage_ltng1", "skmage_ltng1"),
            ("skmage_pois1", "skmage_pois1"),
            ("trappedsoul2", "trappedsoul2"),
            ("putriddefiler5", "warputriddefiler"),
        ] {
            let (kind, _) = crate::map_monsters::kind_from_tables(UnitKind::blank(monstats, hd_dir), &ms, &ms2);
            let res = KindActors::load_tier_body(&read, kind, 0, true);
            assert!(res.is_ok(), "{monstats} ({hd_dir}) failed to load: {:?}", res.err());
        }
    }

    /// Exhaustive roster census across every row in `monstats.txt` mapped through
    /// `data/hd/character/monsters.json` (plus any standalone `enemy/*.json`), grouping every refusal by exact reason.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn full_monster_roster_census() {
        d2r_assets::gamefiles::require();
        let read = installed_read();
        let (ms, ms2) = (
            String::from_utf8_lossy(&read("data/global/excel/monstats.txt").unwrap()).into_owned(),
            String::from_utf8_lossy(&read("data/global/excel/monstats2.txt").unwrap()).into_owned(),
        );
        let mj_bytes = read("data/hd/character/monsters.json").unwrap();
        let mj: Value = serde_json::from_slice(&mj_bytes).unwrap();
        let mut hd_map: std::collections::BTreeMap<String, String> = Default::default();
        if let Some(obj) = mj.as_object() {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    hd_map.insert(k.to_ascii_lowercase(), s.to_string());
                }
            }
        } else if let Some(arr) = mj.as_array() {
            for e in arr {
                if let Some(obj) = e.as_object() {
                    for (k, v) in obj {
                        if let Some(s) = v.as_str().or_else(|| v["asset"].as_str()) {
                            hd_map.insert(k.to_ascii_lowercase(), s.to_string());
                        }
                    }
                }
            }
        }
        let mut lines = ms.lines();
        let header: Vec<&str> = lines.next().unwrap().split('\t').collect();
        let id_col = header.iter().position(|&h| h == "Id").unwrap();
        let spawn_col = header.iter().position(|&h| h == "spawn");
        let killable_col = header.iter().position(|&h| h == "killable");
        let npc_col = header.iter().position(|&h| h == "npc");

        let mut tested_sig: std::collections::BTreeSet<(String, String, u32)> = Default::default();
        let mut ok_count = 0usize;
        let mut ok_rows = 0usize;
        let mut skip_no_entity = 0usize;
        let mut failures: std::collections::BTreeMap<String, Vec<String>> = Default::default();

        for line in lines {
            let cols: Vec<&str> = line.split('\t').collect();
            let Some(&id) = cols.get(id_col) else { continue };
            let id = id.trim();
            if id.is_empty() || id == "Expansion" {
                continue;
            }
            let hd_dir = hd_map.get(&id.to_ascii_lowercase()).cloned().unwrap_or_else(|| id.to_string());
            let ep = entity_path(&hd_dir);
            if read(&ep).is_err() {
                skip_no_entity += 1;
                continue;
            }
            let (kind, _) = crate::map_monsters::kind_from_tables(UnitKind::blank(id, &hd_dir), &ms, &ms2);
            let flags = kind_mode_flags(&read, id).unwrap_or(0);
            let atk_mask = (kind.attack_modes().len() as u32) << 24 | ((kind.missiles.iter().any(|m| !m.is_empty()) as u32) << 28) | (u32::from(flags) & 0x00ff_ffff);
            let sig = (ep.clone(), hd_dir.clone(), atk_mask);
            if !tested_sig.insert(sig) {
                ok_rows += 1;
                continue;
            }
            match KindActors::load_tier_body(&read, kind, 0, true) {
                Ok(_) => {
                    ok_count += 1;
                    ok_rows += 1;
                }
                Err(why) => {
                    let k_flag = killable_col.and_then(|c| cols.get(c)).copied().unwrap_or("");
                    let n_flag = npc_col.and_then(|c| cols.get(c)).copied().unwrap_or("");
                    let s_flag = spawn_col.and_then(|c| cols.get(c)).copied().unwrap_or("");
                    let bucket = if why.contains("combined.animations") {
                        "no_combined_animations".to_string()
                    } else if why.contains("no clip of its attack modes") {
                        format!("missing_attack_clip: {}", why.split(':').nth(1).unwrap_or(&why).trim())
                    } else if why.contains("no clip ") {
                        format!("missing_clip: {}", why.split(':').nth(1).unwrap_or(&why).trim())
                    } else if why.contains("Source animation not found") {
                        format!("anim_not_found: {}", why.split("Source animation not found:").nth(1).unwrap_or(&why).trim())
                    } else {
                        why.chars().take(120).collect()
                    };
                    failures.entry(bucket).or_default().push(format!("{id}({hd_dir},k={k_flag},npc={n_flag},sp={s_flag}) => {why}"));
                }
            }
        }
        eprintln!("ROSTER_CENSUS unique_ok={ok_count} rows_ok={ok_rows} skip_no_entity={skip_no_entity} failure_buckets={}", failures.len());
        for (bucket, items) in &failures {
            eprintln!("  FAIL_BUCKET ({}): {bucket}", items.len());
            for item in items.iter().take(12) {
                eprintln!("    - {item}");
            }
            if items.len() > 12 {
                eprintln!("    ... +{} more", items.len() - 12);
            }
        }
        let unexpected: Vec<_> = failures
            .iter()
            .filter(|(k, _)| k.as_str() != "no_combined_animations")
            .collect();
        assert!(
            unexpected.is_empty(),
            "unexpected monster roster admission failures ({}): {unexpected:?}",
            unexpected.len()
        );
    }

    #[test]
    fn default_slot_variant_respects_monstats2_flags_and_choice_zero() {
        // Shared entity JSON (`act5hire1.json` has rhand=[axe, lsd, bsd], lhand=[axe, lsd], head=[fhm, ghm]).
        let rh = ["axe", "lsd", "bsd"];
        let lh = ["axe", "lsd"];
        let hd = ["fhm", "ghm"];

        // act5hire2: RH=1 RHv="bsd", LH unset -> single bastard sword, no off-hand.
        assert_eq!(default_slot_variant(Some((true, "bsd")), &rh).as_deref(), Some("bsd"));
        assert_eq!(default_slot_variant(Some((false, "")), &lh), None);
        assert_eq!(default_slot_variant(Some((true, "\"fhm,ghm\"")), &hd).as_deref(), Some("fhm"));

        // act5hire1: RH=1 RHv="lsd", LH=1 LHv="lsd" -> dual long swords + full helm.
        assert_eq!(default_slot_variant(Some((true, "lsd")), &rh).as_deref(), Some("lsd"));
        assert_eq!(default_slot_variant(Some((true, "lsd")), &lh).as_deref(), Some("lsd"));

        // act2hire: RH=1 RHv="spr,glv", no head attachment on entity -> spear only.
        assert_eq!(default_slot_variant(Some((true, "\"spr,glv\"")), &["spr", "glv"]).as_deref(), Some("spr"));
        assert_eq!(default_slot_variant(Some((true, "\"lit,med\"")), &[]), None);

        // nil choice-0 suppresses attachment; set flag with empty list falls back to entity first (`colbarbwhirl`).
        assert_eq!(default_slot_variant(Some((true, "\"nil,buc\"")), &["buc"]), None);
        assert_eq!(default_slot_variant(Some((true, "")), &["lit"]).as_deref(), Some("lit"));

        // Missing monstats2 row falls back to entity first variant.
        assert_eq!(default_slot_variant(None, &rh).as_deref(), Some("axe"));
    }

    #[test]
    fn head_attachment_code_respects_part_selection_and_default() {
        use d2r_assets::monster_catalog::parts::{PartChoice, PartSelection};
        let mut selection = PartSelection {
            parts: std::array::from_fn(|_| PartChoice::Unlisted),
        };
        let resolve_with = |default_hd: Option<&str>, parts: Option<&PartSelection>| {
            if let Some(sel) = parts {
                match &sel.parts[COMPONENT_HD] {
                    PartChoice::Code(code) => return Some(code.clone()),
                    PartChoice::Blank => return None,
                    PartChoice::Unlisted | PartChoice::OutOfRange { .. } | PartChoice::ActUnknown { .. } => {}
                }
            }
            default_hd.map(str::to_owned)
        };
        assert_eq!(head_attachment_code(None, None), None);
        assert_eq!(resolve_with(Some("fhm"), None).as_deref(), Some("fhm"));
        selection.parts[COMPONENT_HD] = PartChoice::Code("ghm".into());
        assert_eq!(head_attachment_code(None, Some(&selection)).as_deref(), Some("ghm"));
        selection.parts[COMPONENT_HD] = PartChoice::Code("nil".into());
        assert_eq!(head_attachment_code(None, Some(&selection)).as_deref(), Some("nil"));
        selection.parts[COMPONENT_HD] = PartChoice::Blank;
        assert_eq!(resolve_with(Some("fhm"), Some(&selection)), None);
        selection.parts[COMPONENT_HD] = PartChoice::Unlisted;
        assert_eq!(resolve_with(Some("lit"), Some(&selection)).as_deref(), Some("lit"));
    }

    #[test]
    fn izualghost_ambient_fx_specs_cover_all_six_spirit_shells() {
        let specs = actor_ambient_specs("data/hd/character/npc/izualghost.json");
        assert_eq!(specs.len(), 6);
        let parts: Vec<&str> = specs.iter().map(|s| s.part_entity).collect();
        for expected in [
            "entity_torso",
            "entity_torsoShell",
            "entity_topWings",
            "entity_bottomWings",
            "entity_topWingsShell",
            "entity_bottomWingsShell",
        ] {
            assert!(parts.contains(&expected), "missing izualghost ambient spec for {expected}");
        }
        assert!(specs.iter().all(|s| !s.context_override && s.context_model.is_some()));
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_izualghost_objfx_entities_match_actor_ambient_specs() {
        let game = d2r_assets::gamefiles::require();
        let bytes = game.read("data/hd/character/npc/izualghost.json").expect("izualghost.json");
        let doc: serde_json::Value = serde_json::from_slice(&bytes).expect("parse izualghost.json");
        let found = objfx_entities(&doc);
        let specs = actor_ambient_specs("data/hd/character/npc/izualghost.json");
        assert_eq!(found.len(), specs.len(), "izualghost objfx count mismatch: {found:?}");
        for (entity, prog, model) in &found {
            let row = specs
                .iter()
                .find(|s| s.part_entity == entity)
                .unwrap_or_else(|| panic!("missing ACTOR_AMBIENT_FX row for izualghost {entity}"));
            assert!(row.program.eq_ignore_ascii_case(prog), "{entity}: {} vs {prog}", row.program);
            assert_eq!(row.context_model, model.as_deref(), "{entity}: model mismatch");
        }
    }

    #[test]
    fn tyrael3_ambient_part_names_and_indexed_wing_follow() {
        use crate::map_particles::castapi::EffectMotion;
        use crate::map_particles::castapi::diabclip::OBJFX_SIDE;

        assert!(ambient_part_matches("entity_wings", "entity_wings"));
        assert!(ambient_part_matches("entity_wing", "entity_wings"));
        assert!(ambient_part_matches("entity_wings_shell", "entity_wings_shell"));
        assert!(ambient_part_matches("entity_wing_shell", "entity_wings_shell"));
        assert!(!ambient_part_matches("entity_torso", "entity_wings"));

        let specs = actor_ambient_specs("data/hd/character/npc/tyrael3.json");
        assert_eq!(specs.len(), 2);

        let unit_id: UnitId = 0x5459_5233;
        let program = "data/hd/vfx/particles/character/npc/tyrael1/vfx_tyrael_wings.particles";
        let initial_world = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            10.0, 32.0, 20.0, 1.0,
        ];
        let initial_pose = ActorAmbientFxPose {
            program: program.into(),
            part_entity: "entity_wings".into(),
            target_bone: None,
            world: initial_world,
            object_context: true,
            posed: Some(Arc::new(vec![vec![([10.0, 32.0, 20.0], [0.0, 1.0, 0.0])]])),
            frame: 1,
        };
        let follow = ActorAmbientFxFollow::new(unit_id, "1204tyraelwings", &initial_pose, vec![false, true]);

        // Update Tyrael's live descending pose to floor Y=2.0.
        let mut descended = initial_world;
        descended[13] = 2.0;
        {
            let mut m = ACTOR_AMBIENT_FX_POSES.lock().unwrap();
            m.insert(
                (unit_id, "1204tyraelwings".to_string()),
                ActorAmbientFxPose {
                    program: program.into(),
                    part_entity: "entity_wings".into(),
                    target_bone: None,
                    world: descended,
                    object_context: true,
                    posed: Some(Arc::new(vec![vec![([10.0, 2.0, 20.0], [0.0, 1.0, 0.0])]])),
                    frame: 2,
                },
            );
        }

        let (disp, _) = follow.path(1.0);
        assert!((disp[1] + 30.0).abs() < 1e-4, "follow path should track vertical descent, got {disp:?}");

        let mut sample = [0u8; 308];
        sample[304..308].copy_from_slice(&1u32.to_le_bytes()); // live particle count
        sample[16..20].copy_from_slice(&1.0f32.to_le_bytes());
        sample[20..24].copy_from_slice(&1.0f32.to_le_bytes());
        sample[24..28].copy_from_slice(&1.0f32.to_le_bytes());
        sample[44..48].copy_from_slice(&1.0f32.to_le_bytes());
        let mut frames = vec![
            (0usize, crate::map_particles::ParticleFrame { sample, side: Default::default() }),
            (1usize, crate::map_particles::ParticleFrame { sample, side: Default::default() }),
        ];
        follow.frames_indexed(1.0, &mut frames);
        assert!(!frames[0].1.side.contains_key(OBJFX_SIDE), "non-mesh record must not receive OBJFX_SIDE");
        let side = frames[1].1.side.get(OBJFX_SIDE).expect("matching wing mesh record must receive OBJFX_SIDE");
        // Header: 1 mesh (4B), 1 vertex (4B), then vertex xyz (12B): local_y = 2.0 - anchor(32.0) = -30.0.
        let local_y = f32::from_le_bytes(side[12..16].try_into().unwrap());
        assert!((local_y + 30.0).abs() < 1e-4, "OBJFX_SIDE vertex Y must track descended Tyrael, got {local_y}");

        let mut m = ACTOR_AMBIENT_FX_POSES.lock().unwrap();
        m.remove(&(unit_id, program.to_string()));
    }

    #[test]
    fn enemy_rest_pose_fallback_requires_missing_bundle_plus_present_skeleton_and_mesh() {
        let skel_path = "data/hd/character/enemy/static_prop/skeleton/static_prop.skeleton";
        let model_logical = "data/hd/character/enemy/static_prop/torso.model";
        let model_lod0 = "data/hd/character/enemy/static_prop/torso_lod0.model";
        let static_entity = serde_json::to_vec(&json!({
            "type": "UnitDefinition",
            "entities": [
                {"type": "Entity", "name": "root", "components": [
                    {"type": "SkeletonDefinitionComponent", "filename": skel_path}
                ]},
                {"type": "Entity", "name": "torso", "components": [
                    {"type": "ModelDefinitionComponent", "name": "torso", "filename": model_logical, "visibleLayers": 1}
                ]}
            ]
        })).unwrap();
        let meshless_entity = serde_json::to_vec(&json!({
            "type": "UnitDefinition",
            "entities": [
                {"type": "Entity", "name": "root", "components": [
                    {"type": "SkeletonDefinitionComponent", "filename": skel_path}
                ]}
            ]
        })).unwrap();
        let skeletonless_entity = serde_json::to_vec(&json!({
            "type": "UnitDefinition",
            "entities": [
                {"type": "Entity", "name": "torso", "components": [
                    {"type": "ModelDefinitionComponent", "name": "torso", "filename": model_logical, "visibleLayers": 1}
                ]}
            ]
        })).unwrap();

        let missing_err = "data/hd/character/enemy/static_prop/animation/combined.animations: not in the game storage";
        let has_both = |p: &str| {
            if p == skel_path || p == model_lod0 { Ok(vec![1]) } else { Err(format!("{p}: not in the game storage")) }
        };
        let clips = enemy_rest_pose_fallback(&has_both, &static_entity, "lit", missing_err).expect("rest-pose fallback");
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].0, "neutral");
        assert!(clips[0].1.tracks.is_empty());

        assert!(enemy_rest_pose_fallback(&has_both, &static_entity, "lit", "corrupt gr2 header").is_none());
        assert!(enemy_rest_pose_fallback(&has_both, &meshless_entity, "lit", missing_err).is_none());
        assert!(enemy_rest_pose_fallback(&has_both, &skeletonless_entity, "lit", missing_err).is_none());

        let only_skel = |p: &str| {
            if p == skel_path { Ok(vec![1]) } else { Err(format!("{p}: not in the game storage")) }
        };
        assert!(enemy_rest_pose_fallback(&only_skel, &static_entity, "lit", missing_err).is_none());

        let only_model = |p: &str| {
            if p == model_lod0 { Ok(vec![1]) } else { Err(format!("{p}: not in the game storage")) }
        };
        assert!(enemy_rest_pose_fallback(&only_model, &static_entity, "lit", missing_err).is_none());
    }

    #[test]
    fn status_tinted_monster_staging_skips_primary_root16_and_never_takes_cpu_clip_pose() {
        // Compile-time signature check: ColdBodies::stage_cow and stage_cow_rows reuse the
        // primary ActorGpu directly via the staging write sink and accept no CPU clip/time inputs.
        type StageCowFn = fn(
            &mut crate::map_cold::ColdBodies,
            &wgpu::Device,
            &mut dyn crate::upload::Write,
            &BankRing,
            &ActorSet,
            &ActorGpu,
            Option<&Vec<(String, wgpu::TextureView)>>,
            Option<u32>,
            &mut Option<crate::map_cold::ColdCow>,
            Option<&str>,
            &BTreeMap<String, StandardWindow>,
            &TerrainWindows,
            &[u8],
        ) -> bool;
        let _stage_cow_ref: StageCowFn = crate::map_cold::ColdBodies::stage_cow;

        // Frozen corpses keep their status look even when physics-driven (ragdoll shares primary palettes).
        let states = crate::map_cold::ColourStates {
            freeze: Some((100, 108)),
            poison: Some((95, 104)),
            cold: Some((100, 108)),
        };
        assert_eq!(crate::map_cold::colour_look(&states, false, false, Some(u64::MAX), None), Some(("freeze", 108)));
        assert_eq!(crate::map_cold::colour_look(&states, true, false, None, Some(10)), Some(("poison", 104)));
        assert_eq!(crate::map_cold::colour_look(&states, true, true, None, Some(10)), Some(("cold", 108)));
    }

    #[test]
    fn weapon_drawn_counts_omits_zero_and_aggregates_matching_part_variant() {
        let counts = weapon_drawn_counts([
            ("rhand", "axe", 0),
            ("rhand", "pax", 3),
            ("shield", "buc", 2),
            ("rhand", "pax", 4),
            ("shield", "tch", 0),
        ]);
        assert_eq!(counts.len(), 2);
        assert_eq!(counts.get("rhand pax"), Some(&7));
        assert_eq!(counts.get("shield buc"), Some(&2));
        assert!(!counts.contains_key("rhand axe"));
        assert!(!counts.contains_key("shield tch"));
    }

    #[test]
    fn dead_fallback_to_death_uses_terminal_clip_time_in_cow_clip_t_for() {
        let end = cow_clip_t_for(UnitMode::Dead, UnitMode::Death, 0.0, 1.0);
        assert!((end - (1.0 - 1e-4)).abs() < 1e-6, "Dead falling back to Death holds terminal pose, got {end}");
        assert_eq!(cow_clip_t_for(UnitMode::Dead, UnitMode::Dead, 0.5, 1.0), 0.0);
        assert!((cow_clip_t_for(UnitMode::Walk, UnitMode::Walk, 1.25, 1.0) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn ambient_pose_cache_hits_on_same_pose_and_invalidates_on_pose_world_or_physics() {
        let specs = actor_ambient_specs("data/hd/character/npc/tyrael2.json");
        assert!(!specs.is_empty());
        let part_indices: Vec<Vec<usize>> = vec![Vec::new(); specs.len()];
        let skin = vec![d2r_animation::identity()];
        let w1 = d2r_animation::identity();
        let mut w2 = d2r_animation::identity();
        w2[12] = 5.0;
        let mut cache = AmbientPoseCache::default();

        let first = cache.resolve(Some(("neutral", 10)), false, &w1, Some(&skin), &[], &specs, &part_indices);
        let second = cache.resolve(Some(("neutral", 10)), false, &w1, Some(&skin), &[], &specs, &part_indices);
        assert!(Arc::ptr_eq(first[0].as_ref().unwrap(), second[0].as_ref().unwrap()), "same pose and world reuses Arc");

        let moved = cache.resolve(Some(("neutral", 10)), false, &w2, Some(&skin), &[], &specs, &part_indices);
        assert!(!Arc::ptr_eq(first[0].as_ref().unwrap(), moved[0].as_ref().unwrap()), "world change invalidates cache");

        let posed = cache.resolve(Some(("neutral", 11)), false, &w2, Some(&skin), &[], &specs, &part_indices);
        assert!(!Arc::ptr_eq(moved[0].as_ref().unwrap(), posed[0].as_ref().unwrap()), "clip time change invalidates cache");

        let crossfade = cache.resolve(None, false, &w2, Some(&skin), &[], &specs, &part_indices);
        assert!(!Arc::ptr_eq(posed[0].as_ref().unwrap(), crossfade[0].as_ref().unwrap()), "crossfade bypasses cache");
        assert!(cache.key.is_none());

        let ragdoll = cache.resolve(Some(("death", 1)), true, &w2, Some(&skin), &[], &specs, &part_indices);
        assert!(ragdoll[0].is_some());
        assert!(cache.key.is_none(), "physics-driven pose never caches");
    }
}
