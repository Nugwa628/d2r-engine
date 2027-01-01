//! Component-10 off-hand attachments for Select and Lobby rows:
//! - Necromancer voodoo heads (`type == "head"`, `component == 10`, `ne1`..`nef`) mounted at
//!   left-hand slot `6` (`L_weapon_attach`) with their authored Necromancer item rig;
//! - Warlock grimoires (`type == "grim"`, `component == 10`, `wa1`..`waf`) mounted at shield
//!   slot `7` (`shield_attach`) with their authored class-7 attachment override.
//!
//! Classic `.d2s` headers and realm statstrings store these off-hands in component `10`
//! (`COMPOSIT_SPECIAL3`), leaving components `6` and `7` at `0xFF`.

use crate::frontend_hero::{FrontendHero, HeldItem, attachment, gfx::Items, slot_socket};
use d2r_assets::source::{AssetSource, ExtractedFolder};

fn trophy_unit(items: &Items, gfx: &[u8; 11], worn: &[(String, String)]) -> Option<String> {
    if matches!(gfx[10], 0 | 0xff) || !matches!(gfx[6], 0 | 0xff) || !matches!(gfx[7], 0 | 0xff) {
        return None;
    }
    let mut left = worn.iter().filter(|(_, location)| location == "larm");
    let (code, _) = left.next()?;
    if left.next().is_some() {
        return None;
    }
    let base = items.row(code).ok()?;
    if base.type_code != "head" || base.component != Some(10) || items.component_index(code).ok()? != gfx[10] {
        return None;
    }
    items.unit_path(code).ok()
}

fn grimoire_unit(items: &Items, gfx: &[u8; 11], worn: &[(String, String)]) -> Option<String> {
    if matches!(gfx[10], 0 | 0xff) || !matches!(gfx[6], 0 | 0xff) || !matches!(gfx[7], 0 | 0xff) {
        return None;
    }
    // Prefer a confirmed off-hand (`larm` or `rarm`) grimoire matching `gfx[10]` so upgraded
    // tiers (`wa4`..`waf`) render their exact HD unit instead of the shared `alternategfx`.
    for loc in ["larm", "rarm"] {
        let mut at_loc = worn.iter().filter(|(_, location)| location == loc);
        let Some((code, _)) = at_loc.next() else {
            continue;
        };
        if at_loc.next().is_some() {
            continue;
        }
        let Ok(base) = items.row(code) else {
            continue;
        };
        if items.types.is(&base.type_code, "grim")
            && base.component == Some(10)
            && items.component_index(code).ok() == Some(gfx[10])
        {
            return items.unit_path(code).ok();
        }
    }
    // Remote lobby peers carry only the 11-byte statstring without a local confirmed worn list:
    // fall back to the `alternategfx` grimoire unit (`wa1`..`wa3`) named by `gfx[10]`.
    if !worn.is_empty() {
        return None;
    }
    let code = items.component_code(gfx[10]).ok()??;
    let base = items.component_row(code).ok()?;
    if !items.types.is(&base.type_code, "grim") || base.component != Some(10) {
        return None;
    }
    items.unit_path(&base.code).ok()
}

// The save component and the item's player animation attachment have
// different indices. Require a unique authored left-hand state machine row.
fn left_attachment(data: &[u8]) -> Result<(), String> {
    let root: serde_json::Value = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    let mut rows = root["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|entity| entity["components"].as_array().into_iter().flatten())
        .filter(|c| c["type"] == "PlayerAttachedItemAnimationComponent")
        .flat_map(|c| c["stateMachineTable"].as_array().into_iter().flatten())
        .filter(|row| {
            row["playerClass"] == 2
                && row["attachLocation"] == 6
                && row["attachLocationParam"] == 0
                && row["stateMachineFilename"]
                    .as_str()
                    .is_some_and(|p| !p.trim().is_empty())
        });
    if rows.next().is_none() {
        return Err("missing left-hand animation".into());
    }
    if rows.next().is_some() {
        return Err("ambiguous left-hand animation".into());
    }
    Ok(())
}

fn resolve_trophy(
    source: &mut ExtractedFolder,
    unit: String,
    hero: &FrontendHero,
) -> Result<HeldItem, String> {
    let data = source.read(&unit).map_err(|e| e.to_string())?;
    left_attachment(data.bytes())?;
    let models = crate::map_cows::item_models(data.bytes())?;
    let entity = source.read(&hero.entity).map_err(|e| e.to_string())?;
    let defaults = crate::weaponcast::default_transforms(entity.bytes())?;
    let slot = 6;
    let socket = slot_socket(slot)?;
    let (local, placement) = attachment(&defaults, data.bytes(), slot, hero.class_id)?;
    Ok(HeldItem {
        slot,
        unit,
        socket,
        models,
        local,
        placement,
    })
}

fn resolve_grimoire(
    source: &mut ExtractedFolder,
    unit: String,
    hero: &FrontendHero,
) -> Result<HeldItem, String> {
    let data = source.read(&unit).map_err(|e| e.to_string())?;
    let models = crate::map_cows::item_models(data.bytes())?;
    if models.is_empty() {
        return Err(format!("{unit}: grimoire has no models"));
    }
    let entity = source.read(&hero.entity).map_err(|e| e.to_string())?;
    let defaults = crate::weaponcast::default_transforms(entity.bytes())?;
    let slot = 7;
    let socket = slot_socket(slot)?;
    let (local, placement) = attachment(&defaults, data.bytes(), slot, hero.class_id)?;
    Ok(HeldItem {
        slot,
        unit,
        socket,
        models,
        local,
        placement,
    })
}

/// Call after applying the header colors. The caller supplies only confirmed
/// active equipment belonging to this row. Preserve all existing items on error.
pub(super) fn select_trophy(
    source: &mut ExtractedFolder,
    items: &Items,
    gfx: &[u8; 11],
    worn: &[(String, String)],
    hero: &mut FrontendHero,
) {
    if hero.class_id != 2 || hero.items.iter().any(|i| matches!(i.slot, 6 | 7)) {
        return;
    }
    let Some(unit) = trophy_unit(items, gfx, worn) else {
        return;
    };
    match resolve_trophy(source, unit, hero) {
        Ok(item) => {
            println!(
                "FRONTEND select Necromancer trophy {} at {}",
                item.unit, item.socket
            );
            hero.colors[6] = hero.colors[10];
            hero.items.push(item);
        }
        Err(e) => eprintln!("FRONTEND select Necromancer trophy omitted: {e}"),
    }
}

/// Resolves a Warlock off-hand grimoire from component `10` for Select and Lobby rows.
/// Uses confirmed `worn` items when available, falling back to the statstring `gfx[10]`
/// graphic for remote lobby peers. Copies `colors[10]` to `colors[7]` on success.
pub(super) fn select_grimoire(
    source: &mut ExtractedFolder,
    items: &Items,
    gfx: &[u8; 11],
    worn: &[(String, String)],
    hero: &mut FrontendHero,
) {
    if hero.class_id != 7 || hero.items.iter().any(|i| matches!(i.slot, 6 | 7)) {
        return;
    }
    let Some(unit) = grimoire_unit(items, gfx, worn) else {
        return;
    };
    match resolve_grimoire(source, unit, hero) {
        Ok(item) => {
            println!(
                "FRONTEND select Warlock grimoire {} at {} ({})",
                item.unit, item.socket, item.placement
            );
            hero.colors[7] = hero.colors[10];
            hero.items.push(item);
        }
        Err(e) => eprintln!("FRONTEND select Warlock grimoire omitted: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worn() -> [(String, String); 1] {
        [("nea".into(), "larm".into())]
    }

    #[test]
    fn component_ten_alone_cannot_identify_a_trophy() {
        let mut items = Items::from_texts(
            "Code\tEquiv1\tEquiv2\nhead\tshld\tnecr\nshld\tarmo\t\n",
            [
                "code\ttype\n",
                "code\ttype\tcomponent\talternategfx\nne1\thead\t10\tne1\nnea\thead\t10\tne2\nne2\thead\t10\tne2\n",
                "code\ttype\n",
            ],
            "class\tbaseWClass\nNecromancer\thth\n",
            br#"[{"ne1":{"asset":"voodoo_head/preserved_head"}},{"nea":{"asset":"voodoo_head/demon_head"}},{"ne2":{"asset":"voodoo_head/zombie_head"}}]"#,
        )
        .unwrap();
        let mut gfx = [0xff; 11];
        gfx[10] = items.component_index("nea").unwrap();
        assert_eq!(items.component_code(gfx[10]).unwrap(), Some("ne2"));
        assert_ne!(items.unit_path("nea").unwrap(), items.unit_path("ne2").unwrap());
        assert_eq!(
            trophy_unit(&items, &gfx, &worn()),
            Some(items.unit_path("nea").unwrap())
        );
        // Any Necromancer trophy whose component index matches gfx[10] resolves to its own unit.
        assert_eq!(
            trophy_unit(&items, &gfx, &[("ne2".into(), "larm".into())]),
            Some(items.unit_path("ne2").unwrap())
        );
        for (index, value) in [(6, 5), (7, 5), (10, 0xff), (10, 0), (10, 1)] {
            let mut conflict = gfx;
            conflict[index] = value;
            assert!(trophy_unit(&items, &conflict, &worn()).is_none());
        }
        for other in [
            vec![],
            vec![("ne1".into(), "larm".into())],
            vec![("nea".into(), "rarm".into())],
            [worn().to_vec(), worn().to_vec()].concat(),
        ] {
            assert!(trophy_unit(&items, &gfx, &other).is_none());
        }
        items.assets.remove("nea");
        assert!(trophy_unit(&items, &gfx, &worn()).is_none());
    }

    #[test]
    fn warlock_grimoire_resolves_from_confirmed_worn_and_statstring_fallback() {
        let items = Items::from_texts(
            "Code\tEquiv1\tEquiv2\ngrim\tshld\twarl\nshld\tarmo\t\n",
            [
                "code\ttype\n",
                "code\ttype\tcomponent\talternategfx\nwa1\tgrim\t10\twa1\nwa2\tgrim\t10\twa2\nwa5\tgrim\t10\twa2\nwaf\tgrim\t10\twa2\n",
                "code\ttype\n",
            ],
            "class\tbaseWClass\nWarlock\thth\n",
            br#"[{"wa1":{"asset":"grimoires/oldbook"}},{"wa2":{"asset":"grimoires/tome_book"}},{"wa5":{"asset":"grimoires/grimoire"}},{"waf":{"asset":"grimoires/grimoire"}}]"#,
        )
        .unwrap();
        let mut gfx = [0xff; 11];
        gfx[10] = items.component_index("waf").unwrap();
        // Confirmed worn list disambiguates upgraded grimoire (`waf` -> `grimoire`, not `tome_book`).
        assert_eq!(
            grimoire_unit(&items, &gfx, &[("waf".into(), "larm".into())]),
            Some("data/hd/items/armor/grimoires/grimoire.json".into())
        );
        // Grimoire in `rarm` (e.g. weapon-in-larm swap) also resolves cleanly.
        assert_eq!(
            grimoire_unit(&items, &gfx, &[("wa5".into(), "rarm".into())]),
            Some("data/hd/items/armor/grimoires/grimoire.json".into())
        );
        // Remote lobby peer with empty worn list falls back to the statstring `alternategfx` (`wa2` -> `tome_book`).
        assert_eq!(
            grimoire_unit(&items, &gfx, &[]),
            Some("data/hd/items/armor/grimoires/tome_book.json".into())
        );
        // Mismatched confirmed item or occupied off-hand slot rejects cleanly.
        assert!(grimoire_unit(&items, &gfx, &[("wa1".into(), "larm".into())]).is_none());
        let mut occupied = gfx;
        occupied[7] = 5;
        assert!(grimoire_unit(&items, &occupied, &[("waf".into(), "larm".into())]).is_none());
    }

    #[test]
    fn warlock_grimoire_remote_fallback_resolves_recoded_alternategfx() {
        let items = Items::from_texts(
            "Code\tEquiv1\tEquiv2\ngrim\tshld\twarl\nshld\tarmo\t\n",
            [
                "code\ttype\n",
                "code\ttype\tcomponent\talternategfx\ng01\tgrim\t10\twa2\n",
                "code\ttype\n",
            ],
            "class\tbaseWClass\nWarlock\thth\n",
            br#"[{"g01":{"asset":"grimoires/tome_book"}}]"#,
        )
        .unwrap();
        let mut gfx = [0xff; 11];
        gfx[10] = items.component_index("g01").unwrap();
        assert_eq!(
            grimoire_unit(&items, &gfx, &[]),
            Some("data/hd/items/armor/grimoires/tome_book.json".into())
        );
    }

    #[test]
    fn warlock_sacred_qgrm_resolves_in_select_and_remote_lobby() {
        let items = Items::from_texts(
            "Code\tEquiv1\tEquiv2\nqgrm\tgrim\tct1a\ngrim\tshld\twarl\nshld\tarmo\t\nswor\tmele\t\nmele\tweap\t\n",
            [
                "code\ttype\tcomponent\talternategfx\twclass\t2handed\t2handedwclass\n2hs\tswor\t5\tclm\t1hs\t1\t2hs\n",
                "code\ttype\tcomponent\talternategfx\nv11\tgrim\t10\twa1\n@v5\tqgrm\t10\twa5\n",
                "code\ttype\n",
            ],
            "class\tbaseWClass\nWarlock\thth\n",
            br#"[{"2hs":{"asset":"sword/two_handed_sword"}},{"v11":{"asset":"grimoires/oldbook"}},{"@v5":{"asset":"grimoires/grimoire"}}]"#,
        )
        .unwrap();
        let mut gfx = [0xff; 11];
        gfx[5] = items.component_index("2hs").unwrap();
        gfx[10] = items.component_index("@v5").unwrap();
        assert_eq!(
            grimoire_unit(&items, &gfx, &[("2hs".into(), "rarm".into()), ("@v5".into(), "larm".into())]),
            Some("data/hd/items/armor/grimoires/grimoire.json".into())
        );
        assert_eq!(
            grimoire_unit(&items, &gfx, &[("@v5".into(), "rarm".into()), ("2hs".into(), "larm".into())]),
            Some("data/hd/items/armor/grimoires/grimoire.json".into())
        );
        assert_eq!(
            grimoire_unit(&items, &gfx, &[]),
            Some("data/hd/items/armor/grimoires/grimoire.json".into())
        );
        let mut tiered = gfx;
        tiered[10] = items.component_index("v11").unwrap();
        assert_eq!(
            grimoire_unit(&items, &tiered, &[("2hs".into(), "rarm".into()), ("v11".into(), "larm".into())]),
            Some("data/hd/items/armor/grimoires/oldbook.json".into())
        );
        let mut unequipped = gfx;
        unequipped[10] = 0xff;
        assert!(grimoire_unit(&items, &unequipped, &[("2hs".into(), "rarm".into())]).is_none());
    }

    #[test]
    fn only_a_unique_left_hand_animation_is_accepted() {
        use serde_json::json;
        let row =
            json!({"playerClass":2,"attachLocation":6,"attachLocationParam":0,"stateMachineFilename":"test.json"});
        let empty_row =
            json!({"playerClass":2,"attachLocation":6,"attachLocationParam":0,"stateMachineFilename":""});
        let accepts = |rows: Vec<serde_json::Value>| {
            let data = json!({"entities":[{"components":[{"type":"PlayerAttachedItemAnimationComponent","stateMachineTable":rows}]}]});
            left_attachment(&serde_json::to_vec(&data).unwrap()).is_ok()
        };
        assert!(accepts(vec![row.clone()]));
        // `zombie_head.json` declares a secondary empty-filename row on `entity_model`.
        assert!(accepts(vec![row.clone(), empty_row]));
        assert!(!accepts(vec![row.clone(), row.clone()]));
        for (key, value) in [
            ("playerClass", json!(1)),
            ("attachLocation", json!(7)),
            ("attachLocationParam", json!(1)),
            ("stateMachineFilename", json!("")),
        ] {
            let mut invalid = row.clone();
            invalid[key] = value;
            assert!(!accepts(vec![invalid]));
        }
    }

    #[test]
    #[ignore = "requires installed game files including the Necromancer trophy rig"]
    fn installed_trophy_and_wand_share_the_select_pose() {
        use crate::frontend_hero::gfx::{decode_appearance, spec_from_appearance};
        use crate::frontend_hero::resolve_heroes;
        let game = d2r_assets::gamefiles::require();
        let mut src = ExtractedFolder::new(game.mirror()).unwrap();
        let items = Items::load(&mut src).unwrap();
        let mut gfx = [0xff; 11];
        gfx[5] = items.component_index("9bw").unwrap();
        gfx[10] = items.component_index("nea").unwrap();
        assert_eq!(gfx[10], 0x60);
        let appearance = decode_appearance(&items, "Necromancer", &gfx).unwrap();
        let spec = spec_from_appearance("Necromancer", &appearance);
        let mut hero = resolve_heroes(&mut src, &[spec]).unwrap().remove(0);
        hero.colors[10] = 0x4d;
        let base = hero.items.len();
        let mut other = hero.clone();
        other.class_id = 1;
        select_trophy(&mut src, &items, &gfx, &worn(), &mut other);
        assert_eq!(other.items.len(), base);
        select_trophy(&mut src, &items, &gfx, &worn(), &mut hero);
        select_trophy(&mut src, &items, &gfx, &worn(), &mut hero);
        assert_eq!(hero.items.len(), base + 1);
        assert!(
            hero.items
                .iter()
                .any(|i| i.slot == 5 && i.unit.ends_with("/bone_wand.json"))
        );
        let item = hero.items.iter().find(|i| i.slot == 6).unwrap();
        assert_eq!(item.unit, "data/hd/items/armor/voodoo_head/demon_head.json");
        assert_eq!(item.socket, "L_weapon_attach");
        assert_eq!(hero.colors[6], 0x4d);
        let (_, rigs) = crate::equip::skinned_item(
            &mut src,
            &item.unit,
            &item.models,
            &hero.family,
            item.slot,
            hero.class_id,
        )
        .unwrap()
        .expect("skinned trophy");
        let posed =
            crate::equip::skinned_rows(&rigs, &hero.states, &hero.family, hero.state_id, &hero.clip, 0.0)
                .unwrap();
        assert!(
            posed
                .iter()
                .any(|(_, rows)| rows.iter().any(|(_, bytes)| !bytes.is_empty()))
        );
    }
}
