//! item 6: a hireling draws its equipped hand items.
//!
//! The server sends a hireling's equipped items as 0x9D with the hireling unit as owner (d2r-client
//! `hireling_feed::held_codes`: wire body locations 4 right arm and 5 left arm). Its 0xAC components name only
//! a classic token (act2hire RH `spr`), not the item. HYPOTHESIS (the user's ZIP 7 report "paladin mercs weapon
//! (thresher) is not rendered", retail reference requested): D2R draws the HD item unit of
//! the equipped item code (`data/hd/items/items.json`, the hero's own-code rule `equip::own_units`) in the
//! hand. Mount (HYPOTHESIS): the socket and `attachmentTransform` of the unit's own token attachment (the `rhand` /
//! `shield` component of its RH / SH code), else the part's first attachment. A unit without an equipped item keeps
//! its token attachment. The item unit loads off the frame thread; the token is drawn until it is ready.
//!
//! Off switch: `D2R_HIRELING_ITEM=0`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock};

use super::{Cows, KindActors, Weapon, COMPONENT_HD, COMPONENT_LH, COMPONENT_SH};
use crate::map_units::{COMPONENT_RH, COMPONENT_TR};

pub const ENV: &str = "D2R_HIRELING_ITEM";

/// Whether hirelings override their authentic `0xAC` token weapon with their equipped `0x9D` item model.
///
/// Default OFF (ord26, confirmed by retail D2R + user ZIP 46 playtest): in retail Diablo II / D2R, mercenaries do not
/// visually swap weapon models when equipped with different items — an Act II mercenary always renders its basic spear
/// (`act2hire.json` `rhand/spr` -> `kaelan_spear.json`), not an equipped Thresher (`polearm/scythe.json`).
/// Opt-in: `D2R_HIRELING_ITEM=1`.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).map_or(false, |v| v.trim() == "1"))
}

static HELD: Mutex<BTreeMap<u32, [Option<String>; 2]>> = Mutex::new(BTreeMap::new());

/// The client's hand items of each monster unit: server id -> [right arm, left arm] item codes. Replaces the last.
pub fn publish(held: BTreeMap<u32, [Option<String>; 2]>) {
    let mut h = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if *h != held {
        *h = held;
    }
}

fn held_items(server_id: u32) -> [Option<String>; 2] {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).get(&server_id).cloned().unwrap_or_default()
}

/// The attachment variant of an equipped item code (kept apart from the entity's token variants).
pub(super) fn variant(code: &str) -> String {
    format!("item:{code}")
}

/// A load request: (monstats, slot, item code, the unit's token code for the mount).
pub(super) type Want = (String, usize, String, Option<String>);
type Key = (String, usize, String);

/// The renderer's item loads.
#[derive(Default)]
pub(super) struct Held {
    jobs: BTreeMap<Key, std::thread::JoinHandle<Result<Weapon, String>>>,
    /// Adopted or failed (never requested again in this renderer).
    done: BTreeSet<Key>,
}

#[cfg(test)]
fn hands(
    kinds: &[KindActors],
    monstats: &str,
    id: u64,
    rh: Option<String>,
    lh: Option<String>,
    sh: Option<String>,
    wants: &mut Vec<Want>,
) -> (Option<String>, Option<String>, Option<String>) {
    let kind = kinds.iter().find(|k| k.monstats == monstats && k.body_tier == 0);
    hands_for_kind(kind, monstats, id, rh, lh, sh, wants)
}

/// Resolve the three hand slots from the selected base kind and request missing item variants.
pub(super) fn hands_for_kind(
    kind: Option<&KindActors>,
    monstats: &str,
    id: u64,
    rh: Option<String>,
    lh: Option<String>,
    sh: Option<String>,
    wants: &mut Vec<Want>,
) -> (Option<String>, Option<String>, Option<String>) {
    let Some(kind) = kind else { return (rh, lh, sh) };
    // When a hireling has no 0xAC component selection (ModelParts::NotSent),
    // fall back to its class defaults from installed monstats2.txt intersected with its
    // entity attachments (e.g. act2hire `spr`, act5hire1 dual `lsd`, act5hire2 single `bsd`,
    // act3hire `lsd`+`buc`, roguehire/rogue2 `sbw`) before any 0x9D equipped item override.
    let (mut rh, mut lh, mut sh) = (rh, lh, sh);
    if rh.is_none() && lh.is_none() && sh.is_none()
        && matches!(monstats, "act2hire" | "act3hire" | "act5hire1" | "act5hire2" | "roguehire" | "rogue2")
    {
        rh = kind.default_attachments.rh.clone();
        lh = kind.default_attachments.lh.clone();
        sh = kind.default_attachments.sh.clone();
    }
    if !on() {
        return (rh, lh, sh);
    }
    // External unit ids keep the server id in their low 32 bits (`world_frame::server_key`).
    let items = held_items(id as u32);
    if items.iter().all(Option::is_none) {
        return (rh, lh, sh);
    }
    // Left arm (body loc 5) mounts in `lhand` for dual-wield/bow kinds that declare `lhand` (e.g. `act5hire1`),
    // otherwise in `shield` (e.g. `act3hire`).
    let left_is_lhand = kind.weapons.iter().any(|w| w.slot == COMPONENT_LH)
        && !kind.weapons.iter().any(|w| w.slot == COMPONENT_SH);
    if let Some(code) = items[0].as_ref() {
        let variant = variant(code);
        if kind.weapons.iter().any(|w| w.slot == COMPONENT_RH && w.variant == variant) {
            rh = Some(variant);
        } else {
            wants.push((monstats.to_owned(), COMPONENT_RH, code.clone(), rh.clone()));
        }
    }
    if let Some(code) = items[1].as_ref() {
        let slot = if left_is_lhand { COMPONENT_LH } else { COMPONENT_SH };
        let variant = variant(code);
        if kind.weapons.iter().any(|w| w.slot == slot && w.variant == variant) {
            if left_is_lhand { lh = Some(variant); } else { sh = Some(variant); }
        } else {
            let token = if left_is_lhand { lh.clone() } else { sh.clone() };
            wants.push((monstats.to_owned(), slot, code.clone(), token));
        }
    }
    (rh, lh, sh)
}

type Read = dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync;

/// items.txt / items.json lookups, read once per process (installed tables).
fn items(read: &Read) -> Result<&'static crate::frontend_hero::gfx::Items, String> {
    static ITEMS: OnceLock<Result<crate::frontend_hero::gfx::Items, String>> = OnceLock::new();
    ITEMS.get_or_init(|| crate::frontend_hero::gfx::Items::load(&mut super::ReadSource(read))).as_ref().map_err(Clone::clone)
}

/// The entity part of a component slot.
fn part(slot: usize) -> &'static str {
    if slot == COMPONENT_RH {
        "rhand"
    } else if slot == COMPONENT_LH {
        "lhand"
    } else {
        "shield"
    }
}

/// The mount of an equipped item on `entity` (module notes): (token variant used, socket bone, attachment transform).
pub(super) fn mount(entity: &[u8], part: &str, token: Option<&str>) -> Result<(String, String, [f32; 16]), String> {
    let variants = super::part_variants(entity, part)?;
    if let Some(mount) = token
        .filter(|t| variants.iter().any(|v| v == t))
        .map(str::to_string)
        .or_else(|| variants.first().cloned())
    {
        let (_, socket_name, local) = super::attachment(entity, part, &mount)?;
        return Ok((mount, socket_name, local));
    }
    // Valkyrie.json mounts its weapon attachment (`spear.json`,
    // `overrideBoneName: "R_weapon_attach"`) on `torso`/`lit` rather than `rhand`.
    if part == "rhand" {
        if let Ok((_, socket_name, local)) = super::attachment(entity, "torso", "lit") {
            if socket_name == "R_weapon_attach" {
                return Ok(("torso:lit".to_string(), socket_name, local));
            }
        }
    }
    Err(format!("no {part} attachment to mount the item on"))
}

/// One equipped item as an attachment of `entity_path` (worker thread).
fn load(read: &Read, set: &crate::map_actor::ActorSet, entity_path: &str, slot: usize, code: &str, token: Option<&str>) -> Result<(Weapon, Vec<String>), String> {
    let part = part(slot);
    let (mount, socket_name, local) = mount(&read(entity_path)?, part, token).map_err(|e| format!("{entity_path}: {e}"))?;
    let item = items(read)?.unit_path(code)?;
    let mut notes = vec![format!("mount {part} {mount} ({socket_name})")];
    let w = super::weapon(read, set, slot, part, &variant(code), (item, socket_name, local), &mut notes)?;
    Ok((w, notes))
}

impl Held {
    pub(super) fn loading(&self, monstats: &str) -> bool {
        self.jobs.keys().any(|(kind, ..)| kind == monstats)
    }

    /// Forgets the adopted items of a kind the renderer gives back, so its next load asks for them again.
    pub(super) fn forget(&mut self, monstats: &str) {
        self.done.retain(|(kind, ..)| kind != monstats);
    }
}

impl Cows {
    /// Starts the item loads `wants` names that are neither loading nor done.
    pub(super) fn request_held(&mut self, wants: Vec<Want>) {
        for (monstats, slot, code, token) in wants {
            let key = (monstats.clone(), slot, code.clone());
            if self.held_items.done.contains(&key) || self.held_items.jobs.contains_key(&key) {
                continue;
            }
            let Some(kind) = self.base_kind_idx(&monstats).map(|i| &self.kinds[i]) else { continue };
            let Some(read) = self.on_demand.as_ref().map(|d| d.reader()) else {
                println!("906 monster held {monstats}: item {code} WITHHELD (no on-demand reader in this renderer)");
                self.held_items.done.insert(key);
                continue;
            };
            let (set, entity) = (kind.set.clone(), kind.entity.clone());
            let job = std::thread::Builder::new().name(format!("held item {monstats} {code}")).spawn(move || {
                load(&*read, &set, &entity, slot, &code, token.as_deref()).map(|(w, notes)| {
                    println!("906 monster held {}: {}", w.item, notes.join("; "));
                    w
                })
            });
            match job {
                Ok(job) => {
                    self.held_items.jobs.insert(key, job);
                }
                Err(e) => {
                    println!("906 monster held {monstats}: item WITHHELD (worker not started: {e})");
                    self.held_items.done.insert(key);
                }
            }
        }
    }

    /// Adopts the finished item loads into their kinds (frame thread, never blocks).
    pub(super) fn adopt_held(&mut self) {
        let finished: Vec<Key> = self.held_items.jobs.iter().filter(|(_, j)| j.is_finished()).map(|(k, _)| k.clone()).collect();
        for key in finished {
            let Some(job) = self.held_items.jobs.remove(&key) else { continue };
            let (monstats, slot, code) = &key;
            match job.join().unwrap_or_else(|_| Err("item loader panicked".into())) {
                Ok(mut w) => match self.base_kind_idx(monstats).map(|i| &mut self.kinds[i]) {
                    Some(kind) => {
                        println!("906 monster held {monstats}: equipped {code} drawn in slot {slot} ({}, {} models) (HYPOTHESIS; {ENV}=0 off)", w.item, w.model_paths.len());
                        #[cfg(feature = "map-shadow")]
                        {
                            w.held_key = format!("{monstats} {} {}", w.part, w.variant);
                        }
                        kind.weapons.push(w);
                        let slot_max = |s: usize| kind.weapons.iter().filter(|w| w.slot == s).map(|w| w.model_paths.len() as u32).max().unwrap_or(0);
                        kind.banks_per_unit = 1
                            + slot_max(COMPONENT_HD)
                            + slot_max(COMPONENT_RH)
                            + slot_max(COMPONENT_LH)
                            + slot_max(COMPONENT_SH)
                            + slot_max(COMPONENT_TR);
                    }
                    None => println!("906 monster held {monstats}: equipped {code} loaded after its kind left"),
                },
                Err(e) => println!("906 monster held {monstats}: equipped {code} WITHHELD: {e} (the token stays drawn)"),
            }
            self.held_items.done.insert(key);
        }
    }
}

#[cfg(test)]
mod tests {
    fn installed_read() -> impl Fn(&str) -> std::result::Result<Vec<u8>, String> {
        move |rel: &str| d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    #[test]
    fn hands_keep_the_token_until_the_item_is_loaded() {
        assert_eq!(super::variant("7s8"), "item:7s8");
        assert!(!super::on(), "default OFF so act2hire renders its authentic basic spear (rhand/spr)");
        super::publish([(77u32, [Some("7s8".to_string()), None])].into_iter().collect());
        let mut wants = vec![];
        // Default OFF (retail D2R parity): act2hire keeps its basic spear token (`spr`) even with Thresher (`7s8`) equipped.
        let got = super::hands(&[], "act2hire", (1u64 << 62) | (1 << 32) | 77, Some("spr".into()), None, None, &mut wants);
        assert_eq!(got, (Some("spr".to_string()), None, None));
        assert!(wants.is_empty());
        // Another unit without items keeps its token.
        let got = super::hands(&[], "act2hire", (1u64 << 62) | (1 << 32) | 78, Some("glv".into()), None, None, &mut wants);
        assert_eq!(got, (Some("glv".to_string()), None, None));
        super::publish(Default::default());
    }

    #[test]
    fn the_item_mounts_on_the_units_own_token_attachment() {
        let entity = serde_json::json!({"entities": [
            {"components": [{"type": "UnitAttachmentComponent", "part": "rhand", "variant": "spr", "filename": "a.json", "overrideBoneName": "", "orientTowardBoneName": "L_weapon_attach",
                "attachmentTransform": {"scale": {"x": 0.8, "y": 0.8, "z": 0.8}, "rotation": {"x": 0.0, "y": 0.0, "z": 0.0}, "translation": {"x": 0.0, "y": 1.5, "z": 0.0}}}]},
            {"components": [{"type": "UnitAttachmentComponent", "part": "rhand", "variant": "glv", "filename": "b.json", "overrideBoneName": "", "orientTowardBoneName": "L_weapon_attach",
                "attachmentTransform": {"scale": {"x": 1.0, "y": 1.0, "z": 1.0}, "rotation": {"x": 0.0, "y": 0.0, "z": 0.0}, "translation": {"x": 0.0, "y": 2.0, "z": 0.0}}}]}]});
        let b = serde_json::to_vec(&entity).unwrap();
        let (v, _, local) = super::mount(&b, "rhand", Some("glv")).unwrap();
        assert_eq!((v.as_str(), local[13]), ("glv", 2.0));
        let (v, _, local) = super::mount(&b, "rhand", None).unwrap();
        assert_eq!((v.as_str(), local[13]), ("spr", 1.5), "no token: the part's first attachment");
        assert!(super::mount(&b, "shield", None).is_err());

        // Valkyrie mounts her spear on torso/lit with overrideBoneName R_weapon_attach (no rhand attachment).
        let valk = serde_json::to_vec(&serde_json::json!({"entities": [
            {"components": [{"type": "UnitAttachmentComponent", "part": "torso", "variant": "lit", "filename": "data/hd/items/weapon/spear/spear.json",
                "overrideBoneName": "R_weapon_attach", "orientTowardBoneName": "",
                "attachmentTransform": {"scale": {"x": 1.0, "y": 1.0, "z": 1.0}, "rotation": {"x": 0.0, "y": 0.0, "z": 0.0}, "translation": {"x": 0.0, "y": 0.0, "z": 0.0}}}]}
        ]})).unwrap();
        let (v, bone, _) = super::mount(&valk, "rhand", None).unwrap();
        assert_eq!((v.as_str(), bone.as_str()), ("torso:lit", "R_weapon_attach"));
    }

    /// item 6: the installed act2hire mount and the Thresher's own HD unit (prints the paths).
    #[test]
    #[ignore]
    fn installed_act2hire_thresher_mount_and_unit() {
        let read = installed_read();
        let entity = read("data/hd/character/enemy/act2hire.json").unwrap();
        let mount = super::mount(&entity, "rhand", Some("spr")).unwrap();
        println!("HELD act2hire mount {:?}", (&mount.0, &mount.1, &mount.2[12..15]));
        let boxed: Box<super::Read> = Box::new(read);
        let unit = super::items(&*boxed).unwrap().unit_path("7s8").unwrap();
        let models = super::super::item_models(&boxed(&unit).unwrap()).unwrap();
        println!("HELD 7s8 unit {unit} models {models:?}");
        assert!(!models.is_empty());
    }

    /// item 7: the installed colour tables give the HarroPal rune-socketed gear no colour, gems still colour.
    #[test]
    #[ignore]
    fn installed_rune_sockets_give_no_colour() {
        use crate::equip::colour::{ColourItem, ColourTables, Quality};
        let read = installed_read();
        let t = ColourTables::load(&mut super::super::ReadSource(&read)).unwrap();
        let item = |code: &str, gem: &str| ColourItem { code: code.into(), quality: Some(Quality::Normal), first_socket: Some(gem.into()), ..Default::default() };
        for (code, gem, colours) in [("xtp", "r31", false), ("fla", "r18", false), ("uit", "r07", false), ("cap", "gpr", true), ("ssd", "gpb", true), ("xtp", "jew", false)] {
            let got = t.selector(&item(code, gem));
            println!("RUNE {code} + {gem}: {got:?} (gems.txt transform {:?}, gemsockets {:?})", t.gems.get(gem), t.gem_sockets.get(code));
            assert_eq!(got.is_some(), colours, "{code} + {gem}: {got:?}");
        }
    }

    /// Enchant (states.txt `enchant`: itemtype weap, itemtrans cred) on a Sorceress holding a rune-socketed flail
    /// and a shield: the installed tables give the flail the state colour, and the avatar's held list carries it.
    #[test]
    #[ignore]
    fn installed_enchant_colours_the_held_flail() {
        use crate::equip::colour::{ColourItem, ColourTables, Quality};
        let read = installed_read();
        let t = ColourTables::load(&mut super::super::ReadSource(&read)).unwrap();
        let items = crate::frontend_hero::gfx::Items::load(&mut super::super::ReadSource(&read)).unwrap();
        let enchant = t.colour_states.iter().find(|(id, ..)| *id == 16).cloned();
        println!("ENCHANT states.txt row 16: {enchant:?}; fla is weap: {}", t.is_type("fla", "weap"));
        let item = |code: &str, gem: Option<&str>| ColourItem {
            code: code.into(), quality: Some(Quality::Normal), first_socket: gem.map(Into::into), unit_states: vec![16], ..Default::default()
        };
        let worn = vec![
            ("head".to_string(), item("uap", Some("r31"))),
            ("tors".to_string(), item("xtp", Some("r31"))),
            ("rarm".to_string(), item("fla", Some("r18"))),
            ("larm".to_string(), item("uit", Some("r07"))),
        ];
        for (loc, it) in &worn {
            let comps = items.worn_components(&[(it.code.clone(), loc.clone())]);
            println!("ENCHANT {loc} {}: selector {:?}, components {comps:?}", it.code, t.selector(it));
        }
        let selectors = crate::equip::tint::unit_selectors(&items, &t, &worn);
        let held = crate::equip::tint::held_selectors(&selectors);
        println!("ENCHANT selectors {selectors:?}; held {held:?}");
        let transform = t.transform.get("fla").copied();
        assert_eq!(t.selector(&worn[2].1).map(|(c, k, _)| (c, k)), transform.zip(enchant.and_then(|e| e.2)), "the flail's state colour");
        assert!(held.contains_key("fla"), "the avatar's held colours carry the enchanted flail: {held:?}");
    }

    /// Probe: the hireling's hand attachments and the items.json units of polearms / spears (prints only).
    #[test]
    #[ignore]
    fn installed_hire_hands_probe() {
        let read = installed_read();
        for hire in ["act1hire", "act2hire", "act3hire", "act5hire1"] {
            let path = format!("data/hd/character/enemy/{hire}.json");
            let Ok(entity) = read(&path) else { println!("HIRE {path}: missing"); continue };
            let def: serde_json::Value = serde_json::from_slice(&entity).unwrap();
            for e in def["entities"].as_array().into_iter().flatten() {
                for c in e["components"].as_array().into_iter().flatten() {
                    if c["type"] == "UnitAttachmentComponent" {
                        println!("HIRE {hire} entity {} attach {}", e["name"], c);
                    }
                }
            }
        }
        let items: serde_json::Value = serde_json::from_slice(&read("data/hd/items/items.json").unwrap()).unwrap();
        for e in items.as_array().into_iter().flatten() {
            for (code, v) in e.as_object().into_iter().flatten() {
                if ["7s8", "spr", "glv", "pik", "7pa", "9s8", "brn", "gpl", "lax"].contains(&code.as_str()) {
                    println!("HIRE items.json {code}: {v}");
                }
            }
        }
        for unit in ["data/hd/items/weapons/polearm/thresher.json", "data/hd/items/weapons/spear/spear.json"] {
            match read(unit) {
                Ok(b) => println!("HIRE {unit}: {}", String::from_utf8_lossy(&b).chars().take(3000).collect::<String>()),
                Err(e) => println!("HIRE {unit}: {e}"),
            }
        }
    }

    #[test]
    fn installed_merc_default_weapons_and_helm_match_monstats2() {
        use d2r_assets::monster_catalog::parts::{PartChoice, PartSelection};
        let read = installed_read();
        let load = |monstats: &str, hd_dir: &str| {
            super::super::KindActors::load_tier_body(
                &read,
                crate::map_units::UnitKind::blank(monstats, hd_dir),
                0,
                true,
            )
            .unwrap_or_else(|e| panic!("{monstats} ({hd_dir}): {e}"))
            .0
        };
        let kinds = vec![
            load("act2hire", "act2hire"),
            load("act3hire", "act3hire"),
            load("act5hire1", "act5hire1"),
            load("act5hire2", "act5hire1"),
            load("roguehire", "roguehire"),
        ];
        for kind in &kinds {
            assert!(
                !kind.weapon_note.contains("socket bone"),
                "{}: unexpected socket-bone failure: {}",
                kind.monstats,
                kind.weapon_note
            );
        }

        let mut wants = vec![];
        // Act II Desert Guard (class 338): spear (`rhand/spr`), no head attachment.
        let a2 = kinds.iter().find(|k| k.monstats == "act2hire").unwrap();
        assert_eq!(super::hands(&kinds, "act2hire", 1, None, None, None, &mut wants), (Some("spr".into()), None, None));
        assert_eq!(super::super::head_attachment_code(Some(a2), None), None);
        let a2_rh = a2.attachment_for(super::COMPONENT_RH, Some("spr")).expect("act2hire rhand/spr");
        assert!(a2.weapons[a2_rh].item.ends_with("kaelan_spear.json"));

        // Act V Frenzy mercenary (class 560, `act5hire1`): dual long swords (`lsd` + `lsd`) and full helm (`head/fhm`).
        let a5f = kinds.iter().find(|k| k.monstats == "act5hire1").unwrap();
        assert_eq!(
            super::hands(&kinds, "act5hire1", 2, None, None, None, &mut wants),
            (Some("lsd".into()), Some("lsd".into()), None)
        );
        assert_eq!(super::super::head_attachment_code(Some(a5f), None).as_deref(), Some("fhm"));
        let a5f_hd = a5f.attachment_for(super::COMPONENT_HD, Some("fhm")).expect("act5hire1 head/fhm");
        assert!(a5f.weapons[a5f_hd].item.ends_with("full_helm.json"));
        assert_eq!(a5f.weapons[a5f_hd].socket_name, super::super::HELMET_SOCKET);
        let a5f_rh = a5f.attachment_for(super::COMPONENT_RH, Some("lsd")).expect("act5hire1 rhand/lsd");
        let a5f_lh = a5f.attachment_for(super::COMPONENT_LH, Some("lsd")).expect("act5hire1 lhand/lsd");
        assert!(a5f.weapons[a5f_rh].item.ends_with("long_sword.json"));
        assert!(a5f.weapons[a5f_lh].item.ends_with("long_sword.json"));
        assert!(a5f.banks_per_unit >= 4, "body + head + rhand + lhand banks");

        // Act V Bash mercenary (class 561, `act5hire2`): single bastard sword (`rhand/bsd`, no off-hand) and full helm (`head/fhm`).
        let a5b = kinds.iter().find(|k| k.monstats == "act5hire2").unwrap();
        assert_eq!(
            super::hands(&kinds, "act5hire2", 3, None, None, None, &mut wants),
            (Some("bsd".into()), None, None)
        );
        assert_eq!(super::super::head_attachment_code(Some(a5b), None).as_deref(), Some("fhm"));
        let a5b_hd = a5b.attachment_for(super::COMPONENT_HD, Some("fhm")).expect("act5hire2 head/fhm");
        assert!(a5b.weapons[a5b_hd].item.ends_with("full_helm.json"));
        let a5b_rh = a5b.attachment_for(super::COMPONENT_RH, Some("bsd")).expect("act5hire2 rhand/bsd");
        assert!(a5b.weapons[a5b_rh].item.ends_with("bastard_sword.json"));
        // Server 0xAC part selection can still switch to great helm (`ghm`) or suppress (`nil`).
        let mut sel = PartSelection { parts: std::array::from_fn(|_| PartChoice::Unlisted) };
        sel.parts[super::COMPONENT_HD] = PartChoice::Code("ghm".into());
        assert_eq!(super::super::head_attachment_code(Some(a5b), Some(&sel)).as_deref(), Some("ghm"));
        let a5b_ghm = a5b.attachment_for(super::COMPONENT_HD, Some("ghm")).expect("act5hire2 head/ghm");
        assert!(a5b.weapons[a5b_ghm].item.ends_with("great_helm.json"));
        sel.parts[super::COMPONENT_HD] = PartChoice::Code("nil".into());
        assert_eq!(a5b.attachment_for(super::COMPONENT_HD, super::super::head_attachment_code(Some(a5b), Some(&sel)).as_deref()), None);

        // Act III Iron Wolf (`act3hire`): long sword + buckler.
        assert_eq!(
            super::hands(&kinds, "act3hire", 4, None, None, None, &mut wants),
            (Some("lsd".into()), None, Some("buc".into()))
        );
        // Act I Rogue (`roguehire`): monstats2 lists `sbw,lbw` in `LHv`; rigid attachment loader withholds
        // skinned bow meshes, so `hands()` never returns an unloaded attachment code.
        let a1 = kinds.iter().find(|k| k.monstats == "roguehire").unwrap();
        assert_eq!(
            super::hands(&kinds, "roguehire", 5, None, None, None, &mut wants),
            (a1.default_attachments.rh.clone(), a1.default_attachments.lh.clone(), a1.default_attachments.sh.clone())
        );
        assert!(wants.is_empty());
    }
}
