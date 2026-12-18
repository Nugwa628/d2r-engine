use super::*;

const TYPES: &str = "ItemType\tCode\tEquiv1\tEquiv2\nAny\t\t\t\nNone\tnone\t\t\nShield\tshie\tshld\t\nArmor\ttors\tarmo\t\nHelm\thelm\tarmo\t\nCirclet\tcirc\thelm\t\nAny Armor\tarmo\t\t\nAny Shield\tshld\tarmo\t\nWeapon\tweap\t\t\nMelee\tmele\tweap\t\nSword\tswor\tmele\t\nKnife\tknif\tmele\t\nStaff\tstaf\tmele\t\nBow\tbow\tmiss\t\nMissile\tmiss\tweap\t\nCrossbow\txbow\tmiss\t\nH2H\th2h\tmele\t\nRing\tring\tmisc\t\nMisc\tmisc\t\t\n";
const WEAPONS: &str = "name\ttype\tcode\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\n\
Short Sword\tswor\tssd\t\t0\t0\t1hs\t1hs\n\
Bastard Sword\tswor\tbsw\tclm\t1\t1\t1hs\t2hs\n\
Claymore\tswor\tclm\t\t0\t1\t2hs\t2hs\n\
Dagger\tknif\tdgr\t\t0\t0\t1ht\t1ht\n\
Short Staff\tstaf\tsst\tbst\t0\t1\tstf\tstf\n\
Long Staff\tstaf\tbst\t\t0\t1\tstf\tstf\n\
Expansion\t\t\t\t\t\t\t\n\
Katar\th2h\tktr\t\t0\t0\tht1\tht1\n\
Light Crossbow\txbow\tlxb\t\t0\t1\txbw\txbw\n\
Short Bow\tbow\tsbw\t\t0\t1\tbow\tbow\n";
const ARMOR: &str = "name\tcode\talternategfx\ttype\nCap\tcap\t\thelm\nCirclet\tci0\t\tcirc\nQuilted\tqui\t\ttors\nBuckler\tbuc\t\tshie\n";
const MISC: &str = "name\tcode\talternategfx\ttype\nRing\trin\t\tring\n";
const CHARSTATS: &str = "class\tbaseWClass\nAmazon\thth\nSorceress\thth\nBarbarian\thth\nExpansion\t\nAssassin\thth\n";
const JSON: &str = r#"[{"ssd":{"asset":"sword/short_sword"}},{"bsw":{"asset":"sword/bastard_sword"}},{"clm":{"asset":"sword/claymore"}},
{"dgr":{"asset":"knife/dagger"}},{"sst":{"asset":"staff/short_staff"}},{"bst":{"asset":"staff/long_staff"}},{"ktr":{"asset":"h2h/katar"}},
{"lxb":{"asset":"crossbow/light_crossbow"}},{"sbw":{"asset":"bow/short_bow"}},{"cap":{"asset":"helmet/cap_hat"}},{"buc":{"asset":"shield/buckler"}}]"#;

fn items() -> Items {
    Items::from_texts(TYPES, [WEAPONS, ARMOR, MISC], CHARSTATS, JSON.as_bytes()).unwrap()
}

fn index(items: &Items, code: &str) -> u8 {
    items.components.iter().position(|c| c == code).unwrap_or_else(|| panic!("{code} has no slot")) as u8
}

fn look(items: &Items, parts: &[(usize, &str)]) -> [u8; COMPONENTS] {
    let mut a = [0xFF; COMPONENTS];
    for (c, code) in parts {
        a[*c] = index(items, code);
    }
    a
}

#[test]
fn table_places_gfx_codes_and_skips_static_slots_of_their_kind() {
    let it = items();
    assert_eq!(&it.components[..4], ["", "lit", "med", "hvy"]);
    // Weapons from 4 on (static slots 4.. are classic armor, free for weapons); alternategfx shares a slot.
    assert_eq!(index(&it, "ssd"), 4);
    assert_eq!(index(&it, "clm"), 5);
    assert!(!it.components.contains(&"bsw".to_string()) && !it.components.contains(&"sst".to_string()));
    // Armor skips the static armor slots (4..=42 here are armor in the classic table) and lands after them.
    let cap = index(&it, "cap") as usize;
    assert!(STATIC_TYPES[cap] != "helm" && STATIC_TYPES[cap] != "tors" && STATIC_TYPES[cap] != "shie", "cap at {cap}");
    // Circlets and misc records take no slot.
    assert!(!it.components.iter().any(|c| c == "ci0" || c == "rin"));
}

#[test]
fn decode_parts_hands_and_families() {
    let it = items();
    let none = [0xFF; COMPONENTS];
    let fresh = decode_appearance(&it, "Amazon", &none).unwrap();
    assert_eq!(fresh, Appearance { variants: std::array::from_fn(|_| "lit".into()), head: None, held: vec![], family: "hth".into() });

    let mut a = look(&it, &[(0, "cap"), (5, "bst")]);
    for (c, v) in [(1, 3u8), (2, 2), (3, 1), (4, 1), (8, 2), (9, 2)] {
        a[c] = v;
    }
    let d = decode_appearance(&it, "Sorceress", &a).unwrap();
    assert_eq!(d.variants, ["hvy", "med", "lit", "lit", "med", "med"].map(String::from));
    assert_eq!(d.head.as_deref(), Some("data/hd/items/armor/helmet/cap_hat.json"));
    assert_eq!(d.held, vec![(5, "data/hd/items/weapon/staff/long_staff.json".to_string())]);
    assert_eq!(d.family, "stf");

    let fam = |class: &str, parts: &[(usize, &str)]| decode_appearance(&it, class, &look(&it, parts)).unwrap().family;
    // A Barbarian swings a lone 1-or-2-handed sword two-handed, and one-handed with a shield.
    assert_eq!(fam("Barbarian", &[(5, "clm")]), "2hs");
    assert_eq!(fam("Barbarian", &[(5, "ssd"), (7, "buc")]), "1hs");
    assert_eq!(fam("Barbarian", &[(5, "ssd"), (6, "ssd")]), "1ss");
    assert_eq!(fam("Barbarian", &[(5, "ssd"), (6, "dgr")]), "1js");
    assert_eq!(fam("Barbarian", &[(5, "dgr"), (6, "ssd")]), "1st");
    assert_eq!(fam("Assassin", &[(5, "ktr"), (6, "ktr")]), "ht2");
    assert_eq!(fam("Assassin", &[(5, "ktr")]), "ht1");
    assert_eq!(fam("Assassin", &[(5, "ktr"), (6, "dgr")]), "ht2");
    assert_eq!(fam("Amazon", &[(5, "ssd"), (7, "buc")]), "1hs");
    assert_eq!(fam("Amazon", &[(6, "sbw")]), "bow");
    // Crossbow: the left hand repeats the right hand index.
    let x = decode_appearance(&it, "Amazon", &look(&it, &[(5, "lxb"), (6, "lxb")])).unwrap();
    assert_eq!((x.family.as_str(), x.held.len()), ("xbw", 1));

    let mut bad = none;
    bad[1] = index(&it, "ssd");
    assert!(decode_appearance(&it, "Amazon", &bad).is_err(), "an armor component must name lit/med/hvy");
    bad = none;
    bad[5] = 200;
    assert!(decode_appearance(&it, "Amazon", &bad).is_err(), "an empty slot names no item");
}

fn installed_source() -> d2r_assets::source::ExtractedFolder {
    // With GameFiles active, AssetSource reads from storage even when the disk mirror is empty.
    let game = d2r_assets::gamefiles::require();
    d2r_assets::source::ExtractedFolder::new(game.mirror()).expect("installed game files")
}

fn installed_items() -> Items {
    Items::load(&mut installed_source()).expect("installed item tables and HD item mappings")
}

/// The 1.14d engine saved a level 1 Sorceress with right hand component 0x25 (37): her Short Staff.
#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_tables_put_the_starting_short_staff_at_37() {
    let it = installed_items();
    assert_eq!(it.row("sst").unwrap().gfx, "bst");
    assert_eq!(it.components[37], "bst");
    let mut a = [0xFF; COMPONENTS];
    a[RIGHT_HAND] = 37;
    let d = decode_appearance(&it, "Sorceress", &a).unwrap();
    assert_eq!(d.family, "stf");
    assert_eq!(d.held.len(), 1);
    assert!(d.held[0].1.starts_with("data/hd/items/weapon/staff/"), "{:?}", d.held);
    // The starting loadout encodes to the bytes the 1.14d engine saved (header offset 136: ff ff ff ff ff 25 ff ...).
    let mut saved = [0xFF; COMPONENTS];
    saved[RIGHT_HAND] = 0x25;
    assert_eq!(it.starting_components("Sorceress").unwrap(), saved);
    for class in ["Amazon", "Sorceress", "Necromancer", "Paladin", "Barbarian", "Druid", "Assassin"] {
        let a = it.starting_components(class).unwrap();
        let d = decode_appearance(&it, class, &a).unwrap();
        eprintln!("starting appearance {class}: {a:02x?} -> {} {:?}", d.family, d.held);
        assert!(!d.held.is_empty());
    }
}

/// With the 1.14d tables (`D2R_REALM_EXCEL114`: Weapons.txt, Armor.txt, Misc.txt, ItemTypes.txt from the
/// classic archives), every slot 1.14d fills holds the same code in the installed table.
#[test]
#[ignore = "needs D2R_GAME_FILES and separate 1.14d tables (D2R_REALM_EXCEL114)"]
fn installed_table_extends_the_classic_table() {
    let classic = std::env::var_os("D2R_REALM_EXCEL114")
        .filter(|root| !root.is_empty())
        .map(std::path::PathBuf::from)
        .expect("D2R_REALM_EXCEL114 must point to the 1.14d tables");
    // Keep the 1.14d reference independent of the installed D2R storage.
    let read_classic = |name: &str| {
        let bytes = std::fs::read(classic.join(name)).unwrap_or_else(|e| panic!("1.14d {name}: {e}"));
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let types = ItemTypes::parse(&read_classic("ItemTypes.txt")).unwrap();
    let mut rows = Vec::new();
    for (t, n) in Table::ALL.into_iter().zip(["Weapons.txt", "Armor.txt", "Misc.txt"]) {
        rows.extend(parse_items(t, &read_classic(n)).unwrap());
    }
    let old = component_table(&types, &rows);
    assert_eq!(old[37], "bst");
    let new = installed_items().components;
    let mut added = Vec::new();
    for (i, (o, n)) in old.iter().zip(&new).enumerate() {
        if o.is_empty() {
            if !n.is_empty() {
                added.push(n.clone());
            }
        } else {
            assert_eq!(o, n, "slot {i}");
        }
    }
    eprintln!("{} classic slots, {} installed additions {added:?}", old.iter().filter(|c| !c.is_empty()).count(), added.len());
}

/// The save rule over worn items (`worn_components`): Archon Plate (`xtp`; armor.txt rArm 2, lArm 0, Torso 1,
/// Legs 1, rSPad 2, lSPad 2) fills the armor parts with the armtype token slots (1 lit, 2 med, 3 hvy); the Shako,
/// Flail and Monarch take their component table slots in the head, right hand and shield.
#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn worn_items_encode_by_the_save_rule() {
    let it = installed_items();
    assert_eq!(it.row("xtp").unwrap().armor_comp, [2, 0, 1, 1, 2, 2]);
    let worn: Vec<(String, String)> = [("uap", "head"), ("xtp", "tors"), ("fla", "rarm"), ("uit", "larm"), ("amu", "neck")]
        .map(|(c, l)| (c.to_string(), l.to_string())).into();
    let a = it.worn_components(&worn).unwrap();
    let slot = |c: &str| it.component_index(c).unwrap();
    assert_eq!(a, [slot("uap"), 2, 2, 3, 1, slot("fla"), 0xFF, slot("uit"), 3, 3, 0xFF]);
    let d = decode_appearance(&it, "Paladin", &a).unwrap();
    eprintln!("worn Paladin appearance: {a:02x?} -> {:?} {} {:?} {:?}", d.variants, d.family, d.held, d.head);
    assert_eq!(d.variants, ["med", "med", "hvy", "lit", "hvy", "hvy"].map(String::from));
    assert_eq!(d.held.len(), 2);
}

#[test]
fn bow_lit_right_hand_and_zero_slots_decode() {
    let it = items();
    // 1.14d `INVENTORY_UpdateCompositeWeaponGfx` writes `1` ("lit") into RIGHT_HAND when a character holds a bow
    // in LEFT_HAND (6). Before the fix, `items.row("lit")` errored and aborted Character Select rendering.
    let bow = index(&it, "sbw");
    let a = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 1, bow, 0x00, 0xFF, 0xFF, 0xFF];
    let d = decode_appearance(&it, "Amazon", &a).expect("bow with lit right hand and 0x00 empty slots must decode");
    assert_eq!(d.family, "bow");
    assert_eq!(d.head, None);
    assert_eq!(d.held, vec![(6, "data/hd/items/weapon/bow/short_bow.json".to_string())]);
}

#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_tables_match_statstring_indices() {
    let it = installed_items();
    assert_eq!(it.components[0x39], "cap");
    assert_eq!(it.components[0x0f], "fla");
    assert_eq!(it.components[0x51], "kit");
    assert_eq!(it.components[0x14], "crs");
    assert_eq!(it.components[0x30], "lbb");
    assert_eq!(it.components[0x1c], "pil");
}

#[test]
fn statstring_color_bytes_decode_shako_bow_and_class8_wrap() {
    assert_eq!(decode_statstring_color(0xFF), None);
    assert_eq!(decode_statstring_color(0x00), None);
    // Harlequin Crest Shako: Transform=2, cgrn=12 -> ((2 << 5) + 12) + 1 = 0x4d
    assert_eq!(decode_statstring_color(0x4d), Some((2, 12)));
    // Bow: Transform=5, dylw=14 -> ((5 << 5) + 14) + 1 = 0xaf
    assert_eq!(decode_statstring_color(0xaf), Some((5, 14)));
    // Class 8 overflow wrap (e.g. Tal Rasha's Guardianship: Transform=8, dpur=18 -> ((8<<5)+18)+1 = 0x13)
    assert_eq!(decode_statstring_color(0x13), Some((8, 18)));
    // Out-of-range color index (>= 21) rejected
    assert_eq!(decode_statstring_color(((2 << 5) + 21) + 1), None);

    let mut colors = [0xFF; COMPONENTS];
    colors[HEAD] = 0x4d;
    colors[LEFT_HAND] = 0xaf;
    let decoded = decode_statstring_colors(&colors);
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[&(HEAD as u32)].0, 2);
    assert_eq!(decoded[&(HEAD as u32)].1, 12);
    assert_eq!(decoded[&(LEFT_HAND as u32)].0, 5);
    assert_eq!(decoded[&(LEFT_HAND as u32)].1, 14);
}

#[test]
#[ignore = "needs installed game files (D2R_GAME_FILES)"]
fn installed_flail_and_bow_skinned_items_and_color_blocks_load() {
    use d2r_assets::source::AssetSource;
    let mut src = installed_source();
    let transforms = src.read(crate::equip::colour::ITEM_TRANSFORMS_JSON).unwrap().bytes().to_vec();
    for (byte, want_class, want_color) in [(0x4d, 2, 12), (0xaf, 5, 14), (0x13, 8, 18)] {
        let (class, color) = decode_statstring_color(byte).unwrap();
        assert_eq!((class, color), (want_class, want_color));
        let (block, name) = crate::equip::colour::item_block(&transforms, class, color).unwrap();
        assert_eq!(block.len(), 96, "0x{byte:02x} -> {name}");
    }
    let flail_unit = "data/hd/items/weapon/mace/flail.json";
    let flail_models = crate::map_cows::item_models(src.read(flail_unit).unwrap().bytes()).unwrap();
    for (class_id, label) in [(1, "Sorceress"), (3, "Paladin"), (4, "Barbarian"), (6, "Assassin")] {
        let (m, rigs) = crate::equip::skinned_item(&mut src, flail_unit, &flail_models, "1hs", 5, class_id)
            .unwrap_or_else(|e| panic!("flail {label} (class {class_id}): {e}"))
            .expect("flail must be a skinned item");
        assert!(!rigs.is_empty(), "flail {label} must produce item rigs");
        assert!(m.worn_masks_ready, "flail {label} must load worn mask textures");
        // Verify the flail chain/ball stays attached to the handle tip (regression for vertex_scale double-multiply).
        let clip = rigs[0].by_state.values().find(|(c, _)| c.contains("townneutral") || c.contains("frontend_neutral")).map(|(c, _)| c.as_str()).unwrap();
        let rows = rigs[0].rows(clip, 0.0).unwrap();
        let decode_pts = |b: &[u8]| -> Vec<[f32; 3]> {
            b.chunks_exact(20).map(|r| {
                let s = |i: usize| (i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]) as f32 / 32767.0).max(-1.0);
                let k = (13.0 * s(3)).exp2();
                [s(0) * k, s(1) * k, s(2) * k]
            }).collect()
        };
        let handle = decode_pts(&rows.iter().find(|(n, _)| n.contains("handle")).unwrap().1);
        let ball = decode_pts(&rows.iter().find(|(n, _)| n.contains("ball")).unwrap().1);
        let handle_tip_y = handle.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
        let min_gap = ball.iter().map(|p| (p[0].hypot(p[2])).hypot(p[1] - handle_tip_y)).fold(f32::INFINITY, f32::min);
        assert!(min_gap < 0.25, "flail {label} ({clip}): chain detached from handle tip y={handle_tip_y:.3}, min_gap={min_gap:.3}");
    }
    let bow_unit = "data/hd/items/weapon/bow/long_battle_bow.json";
    let bow_models = crate::map_cows::item_models(src.read(bow_unit).unwrap().bytes()).unwrap();
    let (m, rigs) = crate::equip::skinned_item(&mut src, bow_unit, &bow_models, "bow", 6, 0)
        .unwrap_or_else(|e| panic!("long_battle_bow Amazon: {e}"))
        .expect("long_battle_bow must be a skinned item");
    assert!(!rigs.is_empty(), "long_battle_bow Amazon must produce item rigs");
    assert!(m.worn_masks_ready, "long_battle_bow Amazon must load worn mask textures");
}

#[test]
fn alternategfx_without_matching_code_row_encodes_and_decodes() {
    let weapons = "name\ttype\tcode\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\n\
        Blade A\tswor\tw01\tg01\t0\t0\t1hs\t1hs\n\
        Blade B\tswor\tw02\tg01\t0\t0\t1hs\t1hs\n\
        Unmapped\tswor\tw03\tg02\t0\t0\t1hs\t1hs\n";
    let armor = "name\tcode\talternategfx\ttype\nCrown\th01\thg1\thelm\n";
    let json = br#"[{"w02":{"asset":"sword/short_sword"}},{"h01":{"asset":"helmet/cap_hat"}}]"#;
    let it = Items::from_texts(TYPES, [weapons, armor, MISC], CHARSTATS, json).unwrap();
    assert!(it.row("g01").is_err());
    assert_eq!(it.component_row("g01").unwrap().code, "w02");
    assert_eq!(it.component_row("g02").unwrap().code, "w03");
    assert!(it.component_unit_path("g02").unwrap_err().contains("items.json has no w03"));

    let worn = vec![("w01".to_string(), "rarm".to_string()), ("h01".to_string(), "head".to_string())];
    let comps = it.worn_components(&worn).unwrap();
    let decoded = decode_appearance(&it, "Amazon", &comps).unwrap();
    assert_eq!(decoded.family, "1hs");
    assert_eq!(decoded.held, vec![(5, "data/hd/items/weapon/sword/short_sword.json".to_string())]);
    assert_eq!(decoded.head.as_deref(), Some("data/hd/items/armor/helmet/cap_hat.json"));
}

#[test]
fn alternategfx_colliding_with_misc_row_resolves_wearable_weapon() {
    let types = format!("{TYPES}Amulet\tamul\tmisc\t\n");
    let weapons = "name\ttype\tcode\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\n\
        Claw\th2h\tc01\tktr\t0\t0\tht1\tht1\n";
    let misc = "name\tcode\talternategfx\ttype\twclass\nCharm\tktr\t\tamul\t\n";
    let json = br#"[{"c01":{"asset":"h2h/katar"}}]"#;
    let it = Items::from_texts(&types, [weapons, ARMOR, misc], CHARSTATS, json).unwrap();
    assert_eq!(it.row("ktr").unwrap().table, Table::Misc);
    assert_eq!(it.component_row("ktr").unwrap().code, "c01");
    assert_eq!(it.component_row("ktr").unwrap().table, Table::Weapons);

    let one = it.worn_components(&[("c01".into(), "rarm".into())]).unwrap();
    let d1 = decode_appearance(&it, "Assassin", &one).unwrap();
    assert_eq!(d1.family, "ht1");
    assert_eq!(d1.held, vec![(5, "data/hd/items/weapon/h2h/katar.json".to_string())]);

    let two = it.worn_components(&[("c01".into(), "rarm".into()), ("c01".into(), "larm".into())]).unwrap();
    let d2 = decode_appearance(&it, "Assassin", &two).unwrap();
    assert_eq!(d2.family, "ht2");
    assert_eq!(
        d2.held,
        vec![
            (5, "data/hd/items/weapon/h2h/katar.json".to_string()),
            (6, "data/hd/items/weapon/h2h/katar.json".to_string()),
        ]
    );
}
