use super::*;
use d2r_assets::source::AssetSource;
use serde_json::json;

fn plrmode() -> Vec<BTreeMap<String, String>> {
    ["DT", "NU", "WL", "GH", "TN", "TW", "A1", "A2", "BL", "SC", "TH", "KK", "S1", "S2", "S3", "S4", "DD", "SQ", "KB", "RN"]
        .iter().map(|c| BTreeMap::from([("Code".to_string(), c.to_string())])).collect()
}

fn states() -> Value {
    json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["sor_hth_cast"], "1hs": ["sor_1hs_cast"]}},
        {"_name": "State_Attack1", "modeId": 6, "skillIndex": -1, "animationBindings": {"hth": ["sor_hth_attack1"], "1hs": ["sor_1hs_attack1"], "stf": ["sor_stf_attack1"]}},
        {"_name": "State_FrozenOrb", "modeId": 9, "skillIndex": 64, "stepIndex": 0, "animationBindings": {"hth": ["sor_hth_orb"], "stf": ["sor_stf_orb"]}},
        {"_name": "State_FrozenOrb_2", "modeId": 9, "skillIndex": 64, "stepIndex": 1, "animationBindings": {"hth": ["sor_hth_orb2"]}},
    ]})
}

fn skill_rows() -> Vec<BTreeMap<String, String>> {
    let row = |id: &str, class: &str, anim: &str, passive: &str| {
        BTreeMap::from([("*Id".to_string(), id.to_string()), ("charclass".to_string(), class.to_string()), ("anim".to_string(), anim.to_string()), ("passive".to_string(), passive.to_string())])
    };
    vec![row("0", "", "A1", ""), row("36", "sor", "SC", ""), row("64", "sor", "SC", ""), row("61", "sor", "", "1"), row("6", "ama", "A1", "")]
}

#[test]
fn skills_txt_modes_by_class() {
    let m = SkillModes::from_rows(&skill_rows());
    assert_eq!(m.by_class["sor"], vec![SkillMode { id: 36, mode: "SC".into() }, SkillMode { id: 64, mode: "SC".into() }]);
    assert_eq!(m.mode_of.get(&0).map(String::as_str), Some("A1"), "a classless row keeps its mode (charges, oskills)");
    assert!(!m.mode_of.contains_key(&61), "no anim, no mode");
}

#[test]
fn skill_clip_is_its_own_state_then_the_generic_mode_in_the_family() {
    let (s, p) = (states(), plrmode());
    assert_eq!(skill_action(&s, &p, 64, "SC", "stf").unwrap(), ("State_FrozenOrb".into(), "sor_stf_orb".into(), false));
    assert_eq!(skill_action(&s, &p, 64, "SC", "1hs").unwrap(), ("State_FrozenOrb".into(), "sor_hth_orb".into(), true), "own state without the family: hth");
    assert_eq!(skill_action(&s, &p, 36, "SC", "1hs").unwrap(), ("State_Cast".into(), "sor_1hs_cast".into(), false), "no own state: generic SC");
    assert_eq!(skill_action(&s, &p, 36, "SC", "stf").unwrap().1, "sor_hth_cast");
    assert!(skill_action(&s, &p, 99, "SQ", "hth").is_err(), "no SQ generic state");
}


#[test]
fn shared_first_clip_keeps_steps_without_changing_scalar_playback() {
    let mut machine = states();
    let skills = SkillModes::from_rows(&skill_rows());
    machine["states"][2]["animationBindings"]["hth"] = json!(["sor_hth_cast"]);
    for label in ["State_FrozenOrb", "State_Cast"] {
        machine["states"][2]["_name"] = json!(label);
        let mut a = actions(&machine, &plrmode(), &skills, "sor", "hth");
        let generic = a.modes["SC"].clone();
        assert_eq!(a.steps.get(&64), Some(&vec![
            (label.to_owned(), "sor_hth_cast".to_owned()),
            ("State_FrozenOrb_2".to_owned(), "sor_hth_orb2".to_owned()),
        ]));
        assert_eq!(a.for_skill(64), Some(&generic));
        assert!(!a.skills.contains_key(&64));
        for clip in ["sor_hth_cast", "sor_hth_orb2"] {
            assert_eq!(a.clips().iter().filter(|c| c.as_str() == clip).count(), 1);
        }
        a.drop_clip("sor_hth_orb2");
        assert!(!a.steps.contains_key(&64));
        assert_eq!(a.for_skill(64), Some(&generic));
    }
}

#[test]
fn actions_list_generic_modes_and_own_skill_clips() {
    let a = actions(&states(), &plrmode(), &SkillModes::from_rows(&skill_rows()), "sor", "stf");
    assert_eq!(a.modes["A1"].1, "sor_stf_attack1");
    assert_eq!(a.modes["SC"].1, "sor_hth_cast");
    assert_eq!(a.skills.get(&64).map(|c| c.1.as_str()), Some("sor_stf_orb"));
    assert!(!a.skills.contains_key(&36), "a skill on the generic state is served by its mode");
    assert_eq!(a.for_skill(36).map(|c| c.1.as_str()), Some("sor_hth_cast"));
    assert_eq!(a.for_skill(0).map(|c| c.1.as_str()), Some("sor_stf_attack1"), "Attack (row 0) plays A1");
    let mut b = a.clone();
    assert!(b.drop_clip("sor_stf_orb"));
    assert_eq!(b.for_skill(64).map(|c| c.1.as_str()), Some("sor_hth_cast"), "a missing own clip falls back to the mode");
    assert!(a.clips().contains(&"sor_stf_orb".to_string()));
}

#[test]
fn helm_layer_change_default_and_class_override() {
    let unit = json!({"entities": [{"components": [{"type": "ChangeMeshLayersOnAttachComponent",
        "defaultLayerChange": {"layersToHide": 32, "layersToShow": 128}, "playerClassOverrides": {"7": {"layersToHide": 32, "layersToShow": 0}}}]}]});
    let b = serde_json::to_vec(&unit).unwrap();
    assert_eq!(attach_layers(&b, 1).unwrap(), Some((32, 128)));
    assert_eq!(attach_layers(&b, 7).unwrap(), Some((32, 0)));
    assert_eq!(attach_layers(br#"{"entities": []}"#, 1).unwrap(), None);
    let m = |e: &str, l: u32| d2r_assets::actor::ModelDefinition { entity: e.into(), name: e.into(), part: e.into(), variant: "lit".into(), logical_filename: String::new(), visible_layers: l, admitted_layers: 0 };
    let mut def = d2r_assets::actor::ActorDefinition { skeleton: String::new(), state_machine: String::new(), models: vec![m("head", 33), m("torso", 1)] };
    assert_eq!(apply_layers(&mut def, (32, 128)), vec![("head".to_string(), 33, 129)]);
    assert_eq!(def.models[1].visible_layers, 1);
}

#[test]
fn head_socket_lookup_order() {
    assert_eq!(head_socket(|b| b == "helmet" || b == "head_attach"), Some("helmet"));
    assert_eq!(head_socket(|_| false), None);
}

#[test]
fn item_colour_selector_order_and_cb2_rows() {
    use colour::*;
    let r = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<String, String>>();
    let bases = vec![r(&[("code", "uth"), ("Transform", "8")]), r(&[("code", "cap"), ("Transform", "0")]), r(&[("code", "ssd"), ("Transform", "2"), ("gemsockets", "2")]),
        r(&[("code", "xtp"), ("Transform", "7"), ("gemsockets", "3")]), r(&[("code", "tor"), ("Transform", "7"), ("gemsockets", "0")]),
        r(&[("code", "gsr"), ("type", "gemr")]), r(&[("code", "r01"), ("type", "rune")]), r(&[("code", "r31"), ("type", "rune")])];
    let gem_types = vec![r(&[("Code", "sock")]), r(&[("Code", "gem"), ("Equiv1", "sock")]), r(&[("Code", "gemr"), ("Equiv1", "gem")]), r(&[("Code", "rune"), ("Equiv1", "sock")])];
    let colors: Vec<_> = ["whit", "lgry", "dgry", "blac", "lblu", "dblu", "cblu", "lred", "dred", "cred", "lgrn", "dgrn", "cgrn", "lyel", "dyel", "lgld", "dgld", "lpur", "dpur", "oran", "bwht"]
        .iter().map(|c| r(&[("Code", c)])).collect();
    let set = vec![r(&[("*ID", "79"), ("chrtransform", "dpur")]), r(&[("*ID", "80"), ("chrtransform", "")])];
    let unique = vec![r(&[("*ID", "3"), ("chrtransform", "cred")])];
    let prefix = vec![r(&[("transformcolor", "")]), r(&[("transformcolor", "lblu")])];
    let suffix = vec![r(&[("transformcolor", "dgld")])];
    let automagic = vec![r(&[("transformcolor", "oran")])];
    let gems = vec![r(&[("code", "gsr"), ("transform", "lred")]), r(&[("code", "r01"), ("transform", "")]), r(&[("code", "r31"), ("transform", "18")])];
    let t = ColourTables::from_rows(&[&bases], &colors, &unique, &set, &prefix, &suffix, &automagic, &gems).with_colour_states(&[], &gem_types);
    let item = |code: &str, q: Quality| ColourItem { code: code.into(), quality: Some(q), ..Default::default() };
    assert_eq!(t.selector(&ColourItem { quality_row: Some(79), ..item("uth", Quality::Set) }), Some((8, 18, "setitems chrtransform")), "Tal Rasha's armor (8, 18)");
    assert_eq!(t.selector(&ColourItem { quality_row: Some(80), auto_affix: Some(1), ..item("uth", Quality::Set) }), None, "set without chrtransform: no colour, no automagic step");
    assert_eq!(t.selector(&ColourItem { prefixes: vec![2], suffixes: vec![1], ..item("ssd", Quality::Magic) }), Some((2, 16, "affix transformcolor")), "suffix before prefix (dgld = colors.txt row 16)");
    assert_eq!(t.selector(&ColourItem { prefixes: vec![1, 2], ..item("ssd", Quality::Rare) }), Some((2, 4, "affix transformcolor")), "first affix with a colour");
    assert_eq!(t.selector(&ColourItem { prefixes: vec![1], auto_affix: Some(1), ..item("ssd", Quality::Magic) }), Some((2, 19, "automagic affix")));
    assert_eq!(t.selector(&ColourItem { first_socket: Some("gsr".into()), ..item("ssd", Quality::Normal) }), Some((2, 7, "gems transform")));
    assert_eq!(t.selector(&ColourItem { first_socket: Some("r01".into()), ..item("ssd", Quality::Superior) }), None, "runes give no colour");
    // The installed gems.txt gives runes transform 18 (dpur); only a gem child colours.
    assert_eq!(t.selector(&ColourItem { first_socket: Some("r31".into()), ..item("xtp", Quality::Normal) }), None, "Jah in a mage plate: no colour");
    assert_eq!(t.selector(&ColourItem { first_socket: Some("gsr".into()), ..item("tor", Quality::Normal) }), None, "a base without gem sockets: no colour");
    assert_eq!(t.selector(&ColourItem { first_socket: Some("gsr".into()), ..item("xtp", Quality::Normal) }), Some((7, 7, "gems transform")));
    assert_eq!(t.selector(&ColourItem { quality_row: Some(3), ..item("cap", Quality::Unique) }), None, "Transform 0: none");
    // the colour states (states.txt rows with an itemtype, row order; itemtypes Equiv ancestors).
    let bases = vec![
        r(&[("code", "uth"), ("Transform", "8"), ("type", "tors")]), r(&[("code", "ssd"), ("Transform", "2"), ("type", "swor")]),
        r(&[("code", "clw"), ("Transform", "1"), ("type", "h2h"), ("type2", "")]), r(&[("code", "sbw"), ("Transform", "5"), ("type", "bow")]),
    ];
    let bases: Vec<_> = bases.into_iter().chain([r(&[("code", "gsr"), ("type", "gemr")])]).collect();
    let types = vec![
        r(&[("Code", "gem")]), r(&[("Code", "gemr"), ("Equiv1", "gem")]),
        r(&[("Code", "weap")]), r(&[("Code", "mele"), ("Equiv1", "weap")]), r(&[("Code", "blde"), ("Equiv1", "mele")]), r(&[("Code", "swor"), ("Equiv1", "blde")]),
        r(&[("Code", "h2h"), ("Equiv1", "mele"), ("Equiv2", "assn")]), r(&[("Code", "miss"), ("Equiv1", "weap")]), r(&[("Code", "bow"), ("Equiv1", "miss")]),
        r(&[("Code", "tors"), ("Equiv1", "armo")]),
    ];
    let states = vec![
        r(&[("state", "none"), ("*ID", "0")]), r(&[("state", "enchant"), ("*ID", "16"), ("itemtype", "weap"), ("itemtrans", "cred")]),
        r(&[("state", "venomclaws"), ("*ID", "31"), ("itemtype", "mele"), ("itemtrans", "cgrn")]),
        r(&[("state", "hexbane"), ("*ID", "198"), ("itemtype", "mele"), ("itemtrans", "")]),
    ];
    let t = ColourTables::from_rows(&[&bases], &colors, &unique, &set, &prefix, &suffix, &automagic, &gems).with_colour_states(&states, &types);
    assert_eq!(t.colour_states, vec![(16, "weap".to_string(), Some(9)), (31, "mele".to_string(), Some(12)), (198, "mele".to_string(), None)]);
    let st = |code: &str, q: Quality, s: &[u32]| ColourItem { unit_states: s.to_vec(), ..item(code, q) };
    assert_eq!(t.selector(&st("ssd", Quality::Normal, &[16])), Some((2, 9, "state itemtrans")), "enchant: a sword is a weapon (swor -> blde -> mele -> weap)");
    assert_eq!(t.selector(&st("sbw", Quality::Normal, &[16])), Some((5, 9, "state itemtrans")), "enchant: a bow (bow -> miss -> weap)");
    assert_eq!(t.selector(&st("ssd", Quality::Normal, &[])), None, "no state: no colour");
    assert_eq!(t.selector(&ColourItem { quality_row: Some(79), ..st("uth", Quality::Set, &[16]) }), Some((8, 18, "setitems chrtransform")), "enchant: armor keeps its own colour");
    assert_eq!(t.selector(&st("sbw", Quality::Normal, &[31])), None, "venomclaws: a bow is no melee weapon");
    assert_eq!(t.selector(&st("clw", Quality::Normal, &[31, 16])), Some((1, 9, "state itemtrans")), "row order: enchant (16) before venomclaws (31)");
    assert_eq!(t.selector(&st("clw", Quality::Normal, &[31])), Some((1, 12, "state itemtrans")), "venomclaws on a claw: cgrn");
    assert_eq!(t.selector(&ColourItem { first_socket: Some("gsr".into()), ..st("ssd", Quality::Normal, &[198]) }), Some((2, 7, "gems transform")), "hexbane: no itemtrans, skipped");
    assert_eq!(t.selector(&ColourItem { prefixes: vec![2], ..st("ssd", Quality::Magic, &[16]) }), Some((2, 9, "state itemtrans")), "the state comes before the affixes");
    let block: Vec<u8> = (0..96u8).collect();
    let cb2 = item_cb2(&block).unwrap();
    assert_eq!((&cb2[0..96], &cb2[96..192], &cb2[192..288]), (&block[..], &block[..], &block[..]));
    assert!(cb2[288..].iter().all(|b| *b == 0), "mask floor 0 at +0x148 for items");
}

/// One launch over the installed data: the head socket bone of every class rig, the helm attachment of every class,
/// a dressed look per class (helm, body armor, weapons: every weapon family the classes reach) through the other
/// player loader with its action clips, the Sorceress avatar's family locomotion rows and the worn-hands set.
#[test]
#[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
#[cfg(feature = "map-viewer")]
fn installed_equipment_batch() {
    let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), std::path::PathBuf::from);
    d2r_assets::gamefiles::init_from_env().expect("installed game data");
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).unwrap();
    let classes = crate::classes::hero_classes(&mut src).unwrap();
    let items = Items::load(&mut src).unwrap();
    let mut verdicts = Vec::new();
    // 1. Head sockets and helms.
    let cap = items.unit_path("cap").unwrap();
    for (id, c) in classes.iter().enumerate() {
        let entity = c.entity();
        let bytes = src.read(&entity).unwrap().bytes().to_vec();
        let def = d2r_assets::actor::read_actor_definition(&bytes, "lit").unwrap();
        let bones = skeleton_bones(&mut src, &def.skeleton).unwrap();
        let near: Vec<&String> = bones.iter().filter(|b| { let l = b.to_ascii_lowercase(); l.contains("head") || l.contains("attach") || l.contains("helm") }).collect();
        let socket = head_socket(|b| bones.iter().any(|n| n == b));
        println!("equip bones {} ({} bones): head socket {socket:?}; head/attach bones {near:?}", c.name, bones.len());
        let defaults = crate::weaponcast::default_transforms(&bytes).unwrap();
        match helm(&mut src, &cap, &defaults, id as u32) {
            Ok(h) => println!("equip helm {} {}: models {:?} placement {} layers {:?} local t [{:.3} {:.3} {:.3}]", c.name, h.unit, h.models, h.placement, h.layers, h.local[12], h.local[13], h.local[14]),
            Err(e) => verdicts.push(format!("helm on {}: {e}", c.name)),
        }
        if socket.is_none() {
            verdicts.push(format!("{}: no head socket", c.name));
        }
        let heads: Vec<(String, u32)> = def.models.iter().map(|m| (m.part.clone(), m.visible_layers)).collect();
        println!("equip layers {}: {heads:?}", c.name);
    }
    // 2. Dressed looks of every class through the other player loader (the world's path).
    let dressed: [(u8, &[(&str, &str)]); 9] = [
        (0, &[("cap", "head"), ("qui", "tors"), ("sbw", "rarm")]),
        (1, &[("cap", "head"), ("qui", "tors"), ("ssd", "rarm"), ("buc", "larm")]),
        (1, &[("sst", "rarm")]),
        (2, &[("cap", "head"), ("wnd", "rarm")]),
        (3, &[("cap", "head"), ("plt", "tors"), ("2hs", "rarm")]),
        (4, &[("cap", "head"), ("axe", "rarm"), ("axe", "larm")]),
        (5, &[("cap", "head"), ("spr", "rarm")]),
        (6, &[("cap", "head"), ("ktr", "rarm"), ("ktr", "larm")]),
        (7, &[("cap", "head"), ("mxb", "rarm")]),
    ];
    let players: Vec<(u8, Vec<(String, String)>)> = dressed.iter().map(|(c, w)| (*c, w.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect())).collect();
    for line in crate::world_host::others::prepare_equip(&root, &players).unwrap() {
        println!("equip look {line}");
        if line.contains("helm data/hd/items/armor/helmet/cap_hat.json WITHHELD") || line.contains("cap_hat.json: render input") || !line.contains("at helmet") && line.contains("cap_hat") {
            verdicts.push(format!("helm: {}", &line[..line.len().min(160)]));
        }
    }
    // 3. The Sorceress avatar: family locomotion rows and the worn-hands set.
    let entity = src.read(crate::map_actor::SORCERESS_ENTITY).unwrap().bytes().to_vec();
    let def = d2r_assets::actor::read_actor_definition(&entity, "lit").unwrap();
    let sm: Value = serde_json::from_slice(src.read(&def.state_machine).unwrap().bytes()).unwrap();
    let plr = crate::map_avatar::excel_rows(&mut src, crate::classes::PLRMODE_TXT).unwrap();
    let (clips, notes) = register_avatar_loco(&mut src, &sm, &plr, crate::weaponcast::SORCERESS_ANIMATIONS);
    println!("equip avatar locomotion: {} clips {clips:?}; notes {notes:?}", clips.len());
    for f in ["hth", "1hs", "stf", "bow"] {
        let rows = AVATAR_LOCO.lock().unwrap().get(f).cloned().unwrap_or_default();
        println!("equip avatar {f}: {:?}", rows.iter().map(|r| (r.0, r.2.as_str())).collect::<Vec<_>>());
        if rows.is_empty() {
            verdicts.push(format!("avatar {f}: no locomotion rows"));
        }
    }
    let worn: Vec<(String, String)> = [("ssd", "rarm"), ("buc", "larm"), ("cap", "head")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    let hands = hands(&items, &worn);
    assert_eq!(hands, (Some("ssd".into()), Some("buc".into())));
    assert_eq!(super::hands(&items, &[("buc".into(), "rarm".into()), ("wnd".into(), "larm".into())]), (Some("wnd".into()), Some("buc".into())));
    let mut held = crate::weaponcast::Held::load(&root).unwrap();
    assert!(held.set_hands(hands.0.clone(), hands.1.clone()));
    assert!(!held.set_hands(hands.0.clone(), hands.1.clone()), "the same hands request once");
    assert_eq!(held.set_at(crate::weaponcast::WORN_SET), ("worn".into(), hands.0, hands.1));
    // 4. Skinned held items (bow, crossbow, flail) through the other player loader: the item rig of the class.
    let skinned: Vec<(u8, Vec<(String, String)>)> = [(0u8, "sbw"), (7, "mxb"), (4, "fla"), (1, "sbw")].iter().map(|(c, w)| (*c, vec![(w.to_string(), "rarm".to_string())])).collect();
    for line in crate::world_host::others::prepare_equip(&root, &skinned).unwrap() {
        println!("equip skinned {line}");
        // the flail's Barbarian row is the one at its composit slot (attachLocationParam 0).
        let bow = line.contains("short_bow") || line.contains("crossbow") || line.contains("flail");
        if bow && (line.contains("rigs []") || !line.contains("models withheld []")) {
            verdicts.push(format!("skinned: {}", &line[..line.len().min(200)]));
        }
    }
    // 5. Item colours: the installed colour columns; Tal Rasha's armor (set *ID 79, uth) is (8, 18) with the
    // executed original's block.
    let tables = colour::ColourTables::load(&mut src).unwrap();
    let tal = colour::ColourItem { code: "uth".into(), quality: Some(colour::Quality::Set), quality_row: Some(79), ..Default::default() };
    let sel = tables.selector(&tal);
    println!("equip colour Tal Rasha's Howling Wind: {sel:?}; transforms of {} codes, {} colors", tables.transform.len(), tables.colors.len());
    if sel.map(|s| (s.0, s.1)) != Some((8, 18)) {
        verdicts.push(format!("colour selector of Tal Rasha's armor {sel:?}"));
    }
    let table = match src.read(colour::ITEM_TRANSFORMS_JSON) {
        Ok(b) => Some((b.bytes().to_vec(), "installed")),
        Err(e) => {
            println!("equip colour: {} not readable from the install ({e}); the pinned copy of the executed proof", colour::ITEM_TRANSFORMS_JSON);
            std::fs::read(root.join("artifacts/sorc-run-melee173/source/data/hd/global/palette/itemtransforms.json")).ok().map(|b| (b, "pinned copy"))
        }
    };
    match table.map(|(t, from)| (colour::item_block(&t, 8, 18), from)) {
        Some((Ok((block, name)), from)) => {
            let f: Vec<f32> = block.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
            println!("equip colour block (8, 18) {name} ({from}): colorAdjustment {:?} colorTint {:?}", &f[0..4], &f[20..24]);
            let want = [0.3254902f32, 0., 0.4666667, 1.];
            if name != "ClassInvGreyBrown_DarkPurple" || f[2] != -0.45 || f[20..24].iter().zip(want).any(|(a, b)| (a - b).abs() > 1e-6) {
                verdicts.push(format!("colour block (8, 18) {name}: {f:?}"));
            }
        }
        Some((Err(e), _)) => verdicts.push(format!("colour block: {e}")),
        None => verdicts.push("colour block: no itemtransforms.json".into()),
    }
    // 6. The Sorceress avatar dressed: plate (hvy parts) and cap on the avatar's own set; the base look is the set.
    let rows = AVATAR_LOCO.lock().unwrap().get("hth").cloned().unwrap_or_default();
    let clip = rows.first().map(|r| r.2.clone()).unwrap_or_default();
    let own = crate::map_actor::ActorSet::load(&mut src, crate::map_actor::SORCERESS_ENTITY, "lit", &[clip.as_str()], 0).unwrap();
    let plate: Vec<(String, String)> = [("cap", "head"), ("plt", "tors")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    match dress_avatar(&mut src, &items, &classes, &own, &plate) {
        Ok((key, set, helm, notes)) => {
            println!("equip avatar dressed {key}: set {} helm {helm:?} notes {notes:?}", set.is_some());
            if set.is_none() || helm.as_deref() != Some("cap") || !key.contains("hvy") {
                verdicts.push(format!("avatar dressed {key}: set {} helm {helm:?}", set.is_some()));
            }
        }
        Err(e) => verdicts.push(format!("avatar dressed: {e}")),
    }
    let base = dress_avatar(&mut src, &items, &classes, &own, &[("ssd".into(), "rarm".into())]).unwrap();
    if base.1.is_some() || base.2.is_some() {
        verdicts.push(format!("avatar base look {}: a set or helm", base.0));
    }
    // 7. Round 3: ps_models_p keys 112 / 104 translate with vs_models_v key 0 under the variant body rule (t20..t24
    // bound, HOST POLICY), and the late action clips join the set's clip list.
    let read = |src: &mut dyn AssetSource, p: &str| src.read(p).map(|b| b.bytes().to_vec()).map_err(|e| format!("{p}: {e}"));
    match (read(&mut src, tint::VS_BIN), read(&mut src, tint::PS_BIN)) {
        (Ok(vs), Ok(ps)) => {
            for key in [tint::ITEM_KEY, tint::BODY_KEY] {
                match tint::tint_program(&vs, &ps, key) {
                    Ok((_, r)) => {
                        println!("equip tint program {key}: declared {} null {} bindings {}", r["declaredImages"], r["nullImages"], r["pixelBindings"]);
                        let declared: Vec<u64> = r["declaredImages"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
                        if ![13, 20, 21, 22, 23, 24].iter().all(|s| declared.contains(s)) {
                            verdicts.push(format!("tint program {key}: declared {declared:?}"));
                        }
                    }
                    Err(e) => verdicts.push(format!("tint program {key}: {e}")),
                }
            }
        }
        (Err(e), _) | (_, Err(e)) => verdicts.push(format!("tint containers: {e}")),
    }
    // 8. Round 3: Tal Rasha's armor worn at tors colours the six armor parts with (8, 18); a magic ring-less
    // normal helm has no colour.
    let worn = vec![("tors".to_string(), tal.clone()), ("head".to_string(), colour::ColourItem { code: "cap".into(), quality: Some(colour::Quality::Normal), ..Default::default() })];
    let sel = tint::unit_selectors(&items, &tables, &worn);
    let body = tint::body_groups(&sel);
    println!("equip tint selectors {sel:?} body {body:?}");
    if body.iter().map(|(c, p)| (*c, p.len())).collect::<Vec<_>>() != vec![((8, 18), 6)] || sel.contains_key(&0) {
        verdicts.push(format!("tint selectors {sel:?} body {body:?}"));
    }
    // the installed colour states (enchant, lightningenchant, coldenchant: weap cred; venomclaws: mele cgrn;
    // the hex states: mele, no itemtrans) and the GPU case's Barbarian axes with Enchant.
    println!("equip colour states {:?}", tables.colour_states);
    for (row, ty, trans) in [(16, "weap", Some(9)), (31, "mele", Some(12)), (222, "weap", Some(9)), (223, "weap", Some(9)), (198, "mele", None)] {
        if !tables.colour_states.iter().any(|(r, t, c)| (*r, t.as_str(), *c) == (row, ty, trans)) {
            verdicts.push(format!("colour state {row} {ty} {trans:?} missing in {:?}", tables.colour_states));
        }
    }
    let with = |code: &str, s: &[u32], gem: Option<&str>| colour::ColourItem {
        code: code.into(), quality: Some(colour::Quality::Normal), unit_states: s.to_vec(), first_socket: gem.map(Into::into), ..Default::default()
    };
    let cases: [(&str, &[u32], Option<&str>, Option<(u32, u32, &str)>); 8] = [
        ("axe", &[16], None, Some((2, 9, "state itemtrans"))),
        ("sbw", &[16], None, Some((5, 9, "state itemtrans"))),
        ("plt", &[16], Some("gpg"), Some((0, 0, "gems transform"))),
        ("axe", &[31], None, Some((2, 12, "state itemtrans"))),
        ("sbw", &[31], None, None),
        ("axe", &[198], None, None),
        ("axe", &[223], None, Some((2, 9, "state itemtrans"))),
        ("axe", &[], None, None),
    ];
    for (code, states, gem, want) in cases {
        let got = tables.selector(&with(code, states, gem));
        println!("equip colour state {code} {states:?} {gem:?}: {got:?}");
        // (0, 0, step): only the step is checked (the plate's gem colour is case 00's).
        let ok = match (got, want) {
            (Some(g), Some((0, 0, step))) => g.2 == step,
            (g, w) => g == w,
        };
        if !ok {
            verdicts.push(format!("colour state {code} {states:?}: {got:?}, want {want:?}"));
        }
    }
    // The GPU batch's socketed Paladin items (cap + perfect ruby, short sword + perfect sapphire): gems.txt transform.
    for (code, gem) in [("cap", "gpr"), ("ssd", "gpb")] {
        let it = colour::ColourItem { code: code.into(), quality: Some(colour::Quality::Normal), first_socket: Some(gem.into()), ..Default::default() };
        let got = tables.selector(&it);
        println!("equip tint selector {code} + {gem}: {got:?}");
        if got.is_none() {
            verdicts.push(format!("tint selector {code} + {gem}: none"));
        }
    }
    let more = rows.iter().map(|r| r.2.as_str()).find(|c| *c != clip);
    match more {
        Some(extra) => {
            let bundle = read(&mut src, own.bundle_path()).unwrap();
            let before = own.clips_now().len();
            match own.add_clips(&bundle, &[extra, "equip_no_such_clip"]) {
                Ok(missing) => {
                    println!("equip late clips: {before} -> {} (+{extra}), missing {:?}", own.clips_now().len(), missing.keys().collect::<Vec<_>>());
                    if own.clips_now().len() != before + 1 || !missing.contains_key("equip_no_such_clip") || own.add_clips(&bundle, &[extra]).is_ok() {
                        verdicts.push("late clips: the set's list".into());
                    }
                }
                Err(e) => verdicts.push(format!("late clips: {e}")),
            }
        }
        None => println!("equip late clips: one locomotion clip only, not checked"),
    }
    println!("equip verdicts: {} open {verdicts:#?}", verdicts.len());
    assert!(verdicts.is_empty(), "{verdicts:#?}");
}

#[test]
fn tint_rows_and_draw_keys() {
    // each armor part keeps its own item's selector (one group per colour, part order); the held items and
    // the helm by item code.
    let s = |c: u32, k: u32, code: &str| (c, k, "test", code.to_string());
    let sel: BTreeMap<u32, tint::Selector> = [(0, s(2, 9, "cap")), (1, s(8, 18, "uth")), (2, s(8, 18, "uth")), (3, s(1, 6, "xyz")), (4, s(8, 18, "uth")), (5, s(1, 6, "ssd")), (9, s(8, 18, "uth"))].into_iter().collect();
    let groups = tint::body_groups(&sel);
    assert_eq!(groups, vec![((8, 18), vec!["torso", "legs", "larm", "special2"]), ((1, 6), vec!["rarm"])]);
    let held = tint::held_selectors(&sel);
    assert_eq!(held.into_iter().collect::<Vec<_>>(), vec![("cap".to_string(), (2, 9)), ("ssd".to_string(), (1, 6))]);
    assert!(tint::body_groups(&BTreeMap::new()).is_empty());
    let block: Vec<u8> = (0..24).flat_map(|i| (i as f32).to_le_bytes()).collect();
    let cb2 = colour::item_cb2(&block).unwrap();
    let mut bank = vec![0xAAu8; 28 * 1536];
    tint::apply_tint_root16(&mut bank, &cb2).unwrap();
    let r = 16 * 1536;
    assert_eq!(&bank[r..r + 96], &block[..], "transform 0");
    assert_eq!(&bank[r + 192..r + 288], &block[..], "transform 2");
    assert_eq!(&bank[r + 0x120..r + 0x148], &[0xAAu8; 0x28][..], "CB2 18..20.y kept");
    assert_eq!(&bank[r + 0x148..r + 0x14C], &0f32.to_le_bytes(), "item mask floor 0");
    assert_eq!(&bank[r + 0x14C..r + 0x1B0], &[0xAAu8; 0x64][..], "CB2 20.w..26 kept (AO weight 21.z)");
    assert_eq!(&bank[r + 0x1B0..r + 0x1B4], &0f32.to_le_bytes(), "CB2[27].x = 0 (HOST POLICY)");
    assert_eq!(&bank[r + 0x1B4..r + 0x1B8], &0f32.to_le_bytes(), "CB2[27].y = 0 (outline gate)");
    assert_eq!(bank[r - 1], 0xAA);
    assert_eq!(bank[r + 0x1B8], 0xAA);
    assert!(tint::apply_tint_root16(&mut bank, &cb2[..0x120]).is_err());
    let k = tint::draw_key("bow#Amazon look", Some(7), Some((8, 18)));
    assert_eq!(k, "bow#Amazon look#u7#c8.18");
    assert_eq!(tint::key_colour(&k), Some((8, 18)));
    assert_eq!(tint::template_of(&k), "bow#Amazon look");
    assert_eq!(tint::template_of("ssd"), "ssd");
    assert_eq!(tint::key_colour("ssd#u3"), None);
    assert_eq!(tint::template_of("ssd#u3"), "ssd");
}

/// Round 5 follow-up (no GPU): the Barbarian flail rig (slot 5, 1hs) posed by each of its item clips; per mesh the
/// vertex count and the decoded position bounds (model units / vertex scale). The r13b close-up shows the handle and
/// no chain or ball: this tells whether the posed chain and ball lie near the handle, collapse or fly away.
#[test]
#[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
#[cfg(feature = "map-viewer")]
fn installed_flail_rig_pose_bounds() {
    let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), std::path::PathBuf::from);
    d2r_assets::gamefiles::init_from_env().expect("installed game data");
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).unwrap();
    let unit_path = "data/hd/items/weapon/mace/flail.json";
    let model = "data/hd/items/weapon/mace/flail/flail_lod0.model";
    let unit = src.read(unit_path).unwrap().bytes().to_vec();
    let class = crate::weaponcast::WeaponClass::from_token("1hs").unwrap();
    let rig = crate::weaponcast::ItemRig::load_for_player(&mut src, unit_path, &unit, model, class, 5, 4).unwrap().expect("a skinned flail rig");
    let bounds = |b: &[u8]| {
        let mut o = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
        for r in b.chunks_exact(20) {
            let s = |i: usize| (i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]) as f32 / 32767.).max(-1.);
            let k = (13. * s(3)).exp2();
            for c in 0..3 {
                o[c] = o[c].min(s(c) * k);
                o[c + 3] = o[c + 3].max(s(c) * k);
            }
        }
        o.map(|x| (x * 1000.).round() / 1000.)
    };
    println!("equip flail rig {} states {:?}", rig.state_machine, rig.by_state);
    let mut clips: Vec<String> = rig.by_state.values().map(|(c, _)| c.clone()).collect();
    clips.sort();
    clips.dedup();
    for clip in clips.iter().filter(|c| c.contains("neutral") || c.contains("walk") || c.contains("run")) {
        for t in [0f32, 0.5] {
            match rig.pose(clip, t, None).and_then(|p| rig.rows_of(&p)) {
                Ok(rows) => {
                    for (mesh, b) in rows {
                        println!("equip flail {clip} t {t}: {mesh} {} vertices bounds {:?}", b.len() / 20, bounds(&b));
                    }
                }
                Err(e) => println!("equip flail {clip} t {t}: {e}"),
            }
        }
    }
}

/// the ethereal slot rule (weapons and shields only), the draw-mode visibility table, the `#e` key suffix, the
/// fade-row request and the visibility word in the bank; the whole-unit see-through modes with a synthetic state.
#[test]
fn ethereal_slot_rule_keys_and_visibility() {
    use super::ethereal as e;
    let modes: Vec<Option<u8>> = (0..16).map(e::draw_mode).collect();
    let want: Vec<Option<u8>> = (0..16).map(|s| match s { 5 | 6 => Some(1), 7 => Some(2), _ => None }).collect();
    assert_eq!(modes, want, "only composits 5 / 6 (mode 1) and 7 (mode 2)");
    assert_eq!([0u8, 1, 2, 3].map(e::mode_alpha), [Some(0x40), Some(0x80), Some(0xC0), None], "classic D3D alpha");
    assert_eq!([0u8, 1, 2, 5].map(e::visibility), [0.25, 0.5, 0.75, 1.0], "HD draw-mode table");
    assert_eq!(e::visibility(3), 1.0, "no HD value: opaque");
    let k = e::ethereal_key("scepter#u1#c8.18", 1);
    assert_eq!(k, "scepter#u1#c8.18#e1");
    assert_eq!(e::split_ethereal(&k), ("scepter#u1#c8.18", Some(1)));
    assert_eq!(e::split_ethereal("scepter#u1"), ("scepter#u1", None));
    assert_eq!(e::split_ethereal("data/hd/items/weapon/x#e"), ("data/hd/items/weapon/x#e", None));
    assert_eq!(tint::key_colour(&k), Some((8, 18)));
    assert_eq!(tint::template_of(&k), "scepter");
    assert_eq!(tint::template_of("buckler#e2"), "buckler");
    assert_eq!(e::weighted_key(0, 24, 2), Ok(24));
    assert_eq!(e::weighted_key(112, 24, 2), Ok(136));
    assert!(e::weighted_key(24, 24, 2).is_err(), "already ALPHA_BLEND = 1");
    assert!(e::weighted_key(0, 0, 2).is_err());
    let mut bank = vec![0xAAu8; 28 * 1536];
    e::apply_visibility(&mut bank, 0.75).unwrap();
    let at = 16 * 1536 + 19 * 16 + 8;
    assert_eq!(&bank[at..at + 4], &0.75f32.to_le_bytes(), "PS CB2[19].z");
    assert_eq!(bank[at - 1], 0xAA);
    assert_eq!(bank[at + 4], 0xAA);
    assert!(e::apply_visibility(&mut [0u8; 100], 0.5).is_err());
    // Fade order (synthetic states): Ghostly and `fade` (159) draw the whole unit at mode 1; an ethereal shield on such
    // a unit takes the lower visibility.
    assert_eq!(e::unit_see_through_mode(true, &[]), Some(1));
    assert_eq!(e::unit_see_through_mode(false, &[16, e::FADE_STATE]), Some(1));
    assert_eq!(e::unit_see_through_mode(false, &[16]), None);
    assert_eq!(e::combined_mode(Some(1), Some(2)), Some(1));
    assert_eq!(e::combined_mode(None, Some(2)), Some(2));
    assert_eq!(e::combined_mode(Some(1), None), Some(1));
    assert_eq!(e::combined_mode(None, None), None);
}

/// Round 6 (installed): the ethereal composits of worn lists through `worn_components`, and the weighted
/// `ps_models_p` requests of the opaque item keys 0 and 112 translated with the item colour images.
#[test]
#[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
#[cfg(feature = "map-viewer")]
fn installed_ethereal_slots_and_programs() {
    use super::ethereal as e;
    let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), std::path::PathBuf::from);
    d2r_assets::gamefiles::init_from_env().expect("installed game data");
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).unwrap();
    let items = Items::load(&mut src).unwrap();
    let item = |code: &str, ethereal: bool| colour::ColourItem { code: code.into(), ethereal, ..Default::default() };
    let w = |l: &[(&str, &str, bool)]| l.iter().map(|(loc, c, eth)| (loc.to_string(), item(c, *eth))).collect::<Vec<_>>();
    let cases: [(&str, Vec<(String, colour::ColourItem)>, Vec<(u32, u8)>); 6] = [
        ("scepter + buckler", w(&[("head", "cap", true), ("tors", "qui", true), ("rarm", "scp", true), ("larm", "buc", true)]), vec![(5, 1), (7, 2)]),
        ("large shield only", w(&[("rarm", "scp", false), ("larm", "lrg", true)]), vec![(7, 2)]),
        ("two axes", w(&[("rarm", "axe", true), ("larm", "axe", true)]), vec![(5, 1), (6, 1)]),
        ("plain", w(&[("rarm", "scp", false), ("larm", "buc", false)]), vec![]),
        ("helm and armor only", w(&[("head", "cap", true), ("tors", "plt", true)]), vec![]),
        ("two-handed sword", w(&[("rarm", "2hs", true)]), vec![(5, 1)]),
    ];
    let mut bad = vec![];
    for (name, worn, want) in &cases {
        let got: Vec<(u32, u8)> = e::unit_slots(&items, worn).into_iter().collect();
        println!("equip ethereal slots {name}: {got:?}");
        if got != *want {
            bad.push(format!("{name}: {got:?} != {want:?}"));
        }
    }
    let bow: Vec<(u32, u8)> = e::unit_slots(&items, &w(&[("rarm", "sbw", true)])).into_iter().collect();
    println!("equip ethereal slots short bow (own component): {bow:?}");
    if bow.is_empty() || bow.iter().any(|(s, m)| !matches!(s, 5 | 6) || *m != 1) {
        bad.push(format!("short bow: {bow:?}"));
    }
    // the worn items' own HD units (installed items.json: `scp` has its own unit, the statstring decodes its
    // gfx `mac` to the mace).
    let own_cases: [(&str, &str, Vec<(&str, &str)>, Vec<(u32, &str)>); 2] = [
        ("scepter + small shield", "Paladin", vec![("cap", "head"), ("scp", "rarm"), ("sml", "larm")],
            vec![(5, "data/hd/items/weapon/scepter/scepter.json"), (7, "data/hd/items/armor/shield/small_shield.json")]),
        ("double axe + axe", "Barbarian", vec![("2ax", "rarm"), ("axe", "larm")],
            vec![(5, "data/hd/items/weapon/axe/double_axe.json"), (6, "data/hd/items/weapon/axe/axe.json")]),
    ];
    for (name, class, worn, want) in &own_cases {
        let worn: Vec<(String, String)> = worn.iter().map(|(c, l)| (c.to_string(), l.to_string())).collect();
        let mut a = crate::frontend_hero::gfx::decode_appearance(&items, class, &items.worn_components(&worn).unwrap()).unwrap();
        let gfx = a.held.clone();
        let notes = crate::equip::own_units(&items, &worn, &mut a);
        println!("equip own units {name}: gfx {gfx:?} -> {:?} ({notes:?}), head {:?}", a.held, a.head);
        let got: Vec<(u32, &str)> = a.held.iter().map(|(s, u)| (*s, u.as_str())).collect();
        if got != *want {
            bad.push(format!("own units {name}: {got:?} != {want:?}"));
        }
    }
    let mut read = |p: &str| src.read(p).unwrap().bytes().to_vec();
    let (vs, ps) = (read(tint::VS_BIN), read(tint::PS_BIN));
    for (base, want) in [(0u32, 24u32), (tint::ITEM_KEY, 136)] {
        match e::weighted_request(&ps, base) {
            Ok(k) if k == want => match tint::program(&vs, &ps, k, &[10, 11, 12, 34, 37]) {
                Ok((_, r)) => println!("equip ethereal weighted ps_models_p#{k} (opaque {base}): {r}"),
                Err(err) => bad.push(format!("ps_models_p#{k}: {err}")),
            },
            other => bad.push(format!("weighted request of {base}: {other:?}, want {want}")),
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Verifies that Amazon (class 0) and Assassin (class 6)
/// flail rigs load cleanly despite `1hs_skill2_flail` missing from Amazon's archive, AND that `flail_ball_meshShape`
/// attaches cleanly to the tip of `flail_handle_meshShape` (no ~2-unit double-VertexScale detachment).
#[test]
#[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
#[cfg(feature = "map-viewer")]
fn flail_amazon_loads_and_chain_attaches_to_handle_tip() {
    use d2r_assets::source::AssetSource;
    let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), std::path::PathBuf::from);
    d2r_assets::gamefiles::init_from_env().expect("installed game data");
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).unwrap();
    let unit_path = "data/hd/items/weapon/mace/flail.json";
    let model = "data/hd/items/weapon/mace/flail/flail_lod0.model";
    let unit = src.read(unit_path).unwrap().bytes().to_vec();
    let class = crate::weaponcast::WeaponClass::from_token("1hs").unwrap();
    let bounds = |b: &[u8]| {
        let mut o = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
        for r in b.chunks_exact(20) {
            let s = |i: usize| (i16::from_le_bytes([r[i * 2], r[i * 2 + 1]]) as f32 / 32767.).max(-1.);
            let k = (13. * s(3)).exp2();
            for c in 0..3 {
                o[c] = o[c].min(s(c) * k);
                o[c + 3] = o[c + 3].max(s(c) * k);
            }
        }
        o
    };
    for (cname, cid) in [("Amazon", 0u32), ("Assassin", 6), ("Barbarian", 4)] {
        let rig = crate::weaponcast::ItemRig::load_for_player(&mut src, unit_path, &unit, model, class, 5, cid)
            .unwrap_or_else(|e| panic!("{cname} flail must load: {e}"))
            .expect("flail is skinned");
        let clip = rig.by_state.values().find(|(c, _)| c == "1hs_neutral_flail").map(|(c, _)| c.as_str())
            .expect("1hs_neutral_flail clip present");
        let rows = rig.pose(clip, 0.0, None).and_then(|p| rig.rows_of(&p)).unwrap();
        let handle = bounds(&rows.iter().find(|(n, _)| n == "flail_handle_meshShape").unwrap().1);
        let ball = bounds(&rows.iter().find(|(n, _)| n == "flail_ball_meshShape").unwrap().1);
        println!("flail {cname} {clip}: handle={handle:.3?} ball={ball:.3?}");
        // The chain starts at the handle top (handle max Y ~= 1.5..1.8); before the double-VertexScale fix
        // ball max Y was -0.459 (~2.0 units below handle tip!).
        assert!(ball[4] >= handle[4] - 0.35, "{cname}: flail chain top ({:.3}) detached below handle tip ({:.3})", ball[4], handle[4]);
        assert!(ball[4] <= handle[4] + 0.50, "{cname}: flail chain top ({:.3}) far above handle tip ({:.3})", ball[4], handle[4]);
    }

    // Also verify Commit 2 installed plans: valkyrie death SpawnVFX, dopllezon_appear overlay 171,
    // dopplezonexplode missile 328, and BasicBowAttack (skill 0) arrow/bolt model missiles.
    let read_src = |p: &str| {
        let mut s = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
        s.read(p).map(|b| b.bytes().to_vec()).map_err(|e| e.to_string())
    };
    let clip_plans = crate::map_particles::castapi::monfx::clip_plans(&read_src, false);
    assert!(
        clip_plans.iter().any(|(_, r)| r.as_ref().is_ok_and(|p| p.program.contains("Dopplezon_Death_fx.particles"))),
        "valkyrie death Dopplezon_Death_fx.particles missing from clip_plans"
    );
    assert!(
        clip_plans.iter().any(|(_, r)| r.as_ref().is_ok_and(|p| p.program.contains("Doppleson_death_WhiteFlare.particles"))),
        "valkyrie death Doppleson_death_WhiteFlare.particles missing from clip_plans"
    );
    let rev_plans: Vec<_> = crate::map_particles::castapi::revealed_missiles::plans(&read_src).collect();
    assert!(
        rev_plans.iter().any(|(_, r)| r.as_ref().is_ok_and(|p| p.missile == "dopplezonexplode" && p.program.contains("Dopplezon_explode.particles"))),
        "dopplezonexplode (328) missing from revealed_missiles::plans"
    );
}

#[test]
fn own_units_swaps_when_alternategfx_absent_from_items_json() {
    let types = "ItemType\tCode\tEquiv1\tEquiv2\nWeapon\tweap\t\t\nSword\tswor\tweap\t\nArmor\tarmo\t\t\nHelm\thelm\tarmo\t\nCirclet\tcirc\thelm\t\nBody\ttors\tarmo\t\nShield\tshld\tarmo\t\n";
    let weapons = "name\ttype\tcode\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\n\
        Blade One\tswor\tc01\tg01\t0\t0\t1hs\t1hs\n\
        Blade Two\tswor\tc02\tg01\t0\t0\t1hs\t1hs\n\
        Unmapped\tswor\tbad\tbad\t0\t0\t1hs\t1hs\n";
    let armor = "name\tcode\talternategfx\ttype\nHelm One\th01\thg1\thelm\nHelm Two\th02\thg1\thelm\n";
    let misc = "name\tcode\talternategfx\ttype\n";
    let charstats = "class\tbaseWClass\nSorceress\thth\n";
    let json = br#"[{"c01":{"asset":"sword/short_sword"}},{"c02":{"asset":"sword/crystal_sword"}},{"h01":{"asset":"helmet/cap_hat"}},{"h02":{"asset":"helmet/skull_cap"}}]"#;
    let items = Items::from_texts(types, [weapons, armor, misc], charstats, json).unwrap();

    let worn = vec![("c02".to_string(), "rarm".to_string()), ("h02".to_string(), "head".to_string())];
    let comps = items.worn_components(&worn).unwrap();
    let mut appearance = crate::frontend_hero::gfx::decode_appearance(&items, "Sorceress", &comps).unwrap();
    assert_eq!(appearance.held, vec![(5, "data/hd/items/weapon/sword/short_sword.json".to_string())]);
    assert_eq!(appearance.head.as_deref(), Some("data/hd/items/armor/helmet/cap_hat.json"));

    let notes = own_units(&items, &worn, &mut appearance);
    assert_eq!(notes.len(), 2);
    assert_eq!(appearance.held, vec![(5, "data/hd/items/weapon/sword/crystal_sword.json".to_string())]);
    assert_eq!(appearance.head.as_deref(), Some("data/hd/items/armor/helmet/skull_cap.json"));

    assert!(resident_avatar_key(&items, &[("bad".into(), "rarm".into())]).is_some());
}

#[test]
fn a_generic_attack_with_several_variants_plays_its_first() {
    let states = json!({"states": [
        {"_name": "State_Attack1", "modeId": 6, "skillIndex": -1, "animationBindings": {"hth": ["hth_a", "hth_b"], "ht2": ["ht2_a", "ht2_b"]}},
    ]});
    let Ok((label, clip, fallback)) = skill_action(&states, &plrmode(), 327, "A1", "ht2") else { panic!("no clip") };
    assert_eq!((label.as_str(), clip.as_str(), fallback), ("State_Attack1", "ht2_a", false));
    assert_eq!(skill_action(&states, &plrmode(), 327, "A1", "1hs").unwrap().1, "hth_a");
    let one_bare_hand = json!({"states": [
        {"_name": "State_Attack1", "modeId": 6, "skillIndex": -1, "animationBindings": {"hth": ["hth_a"], "ht2": ["ht2_a", "ht2_b"]}},
    ]});
    assert_eq!(skill_action_of(&one_bare_hand, &plrmode(), 327, RowIdentity::Changed, "A1", "ht2").unwrap(), ("State_Attack1".into(), "ht2_a".into(), false));
    assert_eq!(skill_action_of(&one_bare_hand, &plrmode(), 327, RowIdentity::Retail, "A1", "ht2").unwrap(), ("State_Attack1".into(), "hth_a".into(), true), "a retail skill as before");
}

fn row_of(cells: &[(&str, &str)]) -> BTreeMap<String, String> {
    cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn sequence_rows() -> Vec<BTreeMap<String, String>> {
    let sq = |id: &str, class: &str, trans: &str, passive: &str| row_of(&[("*Id", id), ("charclass", class), ("anim", "SQ"), ("seqtrans", trans), ("passive", passive)]);
    vec![
        row_of(&[("*Id", "328"), ("charclass", "ass"), ("anim", "SC")]),
        sq("65", "", "A1", ""),
        sq("151", "bar", "A1", ""),
        sq("152", "nec", "A1", ""),
        sq("66", "", "A1", ""),
        sq("67", "", "SQ", ""),
        sq("92", "", "A1", "1"),
        sq("93", "", "A1", ""),
    ]
}

fn sequence_states() -> Value {
    let own = |name: &str, skill: i64, step: u64, bindings: Value| json!({"_name": name, "modeId": 17, "skillIndex": skill, "stepIndex": step, "animationBindings": bindings});
    json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"], "ht1": ["ht1_cast"], "ht2": ["ht2_cast"]}},
        {"_name": "State_Attack1", "modeId": 6, "skillIndex": -1, "animationBindings": {"hth": ["hth_attack1"], "ht1": ["ht1_attack1"], "ht2": ["ht2_attack1"]}},
        own("Innate_Sequence", 65, 0, json!({"hth": ["ht2_cast"], "ht1": ["ht1_attack1", "ht1_attack2"], "ht2": ["ht2_sequence"]})),
        own("Cross_Class_Sequence", 151, 0, json!({"ht1": ["ht1_whirlwind"], "ht2": ["ht2_whirlwind"]})),
        own("Passive_State", 92, 0, json!({"hth": ["hth_passive"]})),
        own("Later_Step_Sequence", 93, 1, json!({"hth": ["hth_later"]})),
    ]})
}

#[test]
fn a_classless_skill_with_its_own_state_plays_it_in_every_family() {
    let skills = SkillModes::from_rows(&sequence_rows());
    for (family, clip) in [("ht2", "ht2_sequence"), ("ht1", "ht1_attack1"), ("hth", "ht2_cast")] {
        let a = actions(&sequence_states(), &plrmode(), &skills, "ass", family);
        assert_eq!(a.for_skill(65), Some(&("Innate_Sequence".to_string(), clip.to_string())), "{family}");
    }
}

#[test]
fn a_skill_of_another_class_with_an_own_state_plays_it() {
    let skills = SkillModes::from_rows(&sequence_rows());
    assert!(skills.by_class.get("ass").is_some_and(|v| v.iter().all(|s| s.id != 151)));
    for (family, clip) in [("ht2", "ht2_whirlwind"), ("ht1", "ht1_whirlwind")] {
        let a = actions(&sequence_states(), &plrmode(), &skills, "ass", family);
        assert_eq!(a.for_skill(151).map(|c| c.1.as_str()), Some(clip), "{family}");
    }
}

#[test]
fn a_sequence_without_a_usable_state_plays_its_seqtrans_mode() {
    let a = actions(&sequence_states(), &plrmode(), &SkillModes::from_rows(&sequence_rows()), "ass", "hth");
    let clip = |id| a.for_skill(id).map(|c| c.1.as_str());
    assert_eq!(clip(66), Some("hth_attack1"), "classless, no state");
    assert_eq!(clip(152), Some("hth_attack1"), "another class, no state");
    assert_eq!(clip(151), Some("hth_attack1"), "a state without this family");
    assert_eq!(clip(67), Some("hth_cast"), "a sequence without a transition mode casts");
    assert!(!a.skills.contains_key(&92), "a passive row with a state is not an action");
    assert!(a.for_skill(92).is_none(), "a passive sequence has no generic clip either");
    assert!(a.notes.iter().all(|n| !n.starts_with("skill ")), "{:?}", a.notes);
}

#[test]
fn a_state_at_a_later_step_only_is_the_skills_clip() {
    let a = actions(&sequence_states(), &plrmode(), &SkillModes::from_rows(&sequence_rows()), "ass", "hth");
    assert_eq!(a.for_skill(93), Some(&("Later_Step_Sequence".to_string(), "hth_later".to_string())));
}

#[test]
fn a_sequence_with_a_state_is_resolved_only_once() {
    let a = actions(&sequence_states(), &plrmode(), &SkillModes::from_rows(&sequence_rows()), "ass", "stf");
    assert_eq!(a.notes.iter().filter(|n| n.starts_with("skill 65:")).count(), 1, "{:?}", a.notes);
    assert_eq!(a.for_skill(65).map(|c| c.1.as_str()), Some("ht2_cast"), "a family without a binding takes hth");
}

#[test]
fn a_repurposed_skill_ignores_the_stale_states_of_the_retail_row() {
    let stale = |name: &str, step: u64| json!({"_name": name, "modeId": 17, "skillIndex": 30, "stepIndex": step, "animationBindings": {"1ht": ["1ht_attack1"]}});
    let states = json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"], "1ht": ["1ht_cast"]}},
        stale("Stale_First", 0),
        stale("Stale_Follow_Up", 1),
    ]});
    assert_eq!(skill_action_of(&states, &plrmode(), 30, RowIdentity::Changed, "SC", "1ht").unwrap(), ("State_Cast".into(), "1ht_cast".into(), false));
    assert_eq!(skill_action_of(&states, &plrmode(), 30, RowIdentity::Retail, "SC", "1ht").unwrap().0, "Stale_First", "the retail row keeps its states");
    let skills = SkillModes::from_rows(&[row_of(&[("*Id", "30"), ("charclass", ""), ("anim", "SC")])]);
    let a = actions_of(&states, &plrmode(), &skills, "ama", "1ht", &|_| RowIdentity::Changed);
    assert_eq!(a.for_skill(30), Some(&("State_Cast".to_string(), "1ht_cast".to_string())));
    assert!(a.steps.is_empty(), "stale steps are no steps: {:?}", a.steps);
}

#[test]
fn the_seqtrans_fallback_does_not_pick_up_a_stale_state() {
    let states = json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"]}},
        {"_name": "Stale_Shape_Change", "modeId": 9, "skillIndex": 30, "stepIndex": 0, "animationBindings": {"hth": ["hth_transformation"]}},
    ]});
    let skills = SkillModes::from_rows(&[row_of(&[("*Id", "30"), ("charclass", ""), ("anim", "SQ"), ("seqtrans", "SC")])]);
    let a = actions_of(&states, &plrmode(), &skills, "ama", "hth", &|_| RowIdentity::Changed);
    assert_eq!(a.for_skill(30), Some(&("State_Cast".to_string(), "hth_cast".to_string())));
}

#[test]
fn a_changed_row_binds_no_state_without_a_resolved_mode_id() {
    let states = json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"]}},
        {"_name": "No_Mode_Id", "skillIndex": 30, "stepIndex": 0, "animationBindings": {"hth": ["hth_stale"]}},
    ]});
    assert!(skill_action_of(&states, &plrmode(), 30, RowIdentity::Changed, "XX", "hth").is_err(), "neither the mode nor the state has a mode id");
    assert_eq!(skill_action_of(&states, &plrmode(), 30, RowIdentity::Changed, "SC", "hth").unwrap().0, "State_Cast", "a state without a mode id");
}

#[test]
fn steps_that_start_later_are_all_kept() {
    let step = |skill: i64, i: u64| json!({"_name": format!("Step_{i}"), "modeId": 17, "skillIndex": skill, "stepIndex": i, "animationBindings": {"hth": [format!("hth_step{i}")]}});
    let states = json!({"states": [step(93, 3), step(93, 1), step(93, 2), step(94, 1), step(94, 3)]});
    let rows = [row_of(&[("*Id", "93"), ("charclass", ""), ("anim", "SQ")]), row_of(&[("*Id", "94"), ("charclass", ""), ("anim", "SQ")])];
    let a = actions_of(&states, &plrmode(), &SkillModes::from_rows(&rows), "ass", "hth", &|_| RowIdentity::Changed);
    let clips: Vec<&str> = a.steps.get(&93).into_iter().flatten().map(|s| s.1.as_str()).collect();
    assert_eq!(clips, ["hth_step1", "hth_step2", "hth_step3"]);
    assert_eq!(a.for_skill(93).map(|c| c.1.as_str()), Some("hth_step1"));
    assert!(!a.steps.contains_key(&94), "a gap in the steps");
}

#[test]
fn a_changed_classless_sequence_binds_its_own_state() {
    let own = skill_action_of(&sequence_states(), &plrmode(), 65, RowIdentity::Changed, "SQ", "ht2");
    assert_eq!(own.unwrap(), ("Innate_Sequence".into(), "ht2_sequence".into(), false));
    let a = actions_of(&sequence_states(), &plrmode(), &SkillModes::from_rows(&sequence_rows()), "ass", "ht2", &|_| RowIdentity::Changed);
    assert_eq!(a.for_skill(65).map(|c| c.1.as_str()), Some("ht2_sequence"));
}

fn attack_only_states() -> Value {
    json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"]}},
        {"_name": "State_Attack1", "modeId": 6, "skillIndex": -1, "animationBindings": {"hth": ["hth_attack1"], "bow": ["bow_attack1"]}},
        {"_name": "State_Attack2", "modeId": 7, "skillIndex": -1, "animationBindings": {"1hs": ["1hs_attack2"]}},
        {"_name": "State_Special3", "modeId": 14, "skillIndex": -1, "animationBindings": {"1js": ["1js_special3"]}},
    ]})
}

#[test]
fn a_mode_without_a_family_binding_plays_its_fallback_mode() {
    let skill = |id: &str, anim: &str, rate: &str| row_of(&[("*Id", id), ("charclass", "bar"), ("anim", anim), ("UseAttackRate", rate)]);
    let rows = [
        skill("100", "A2", "1"),
        skill("101", "S3", "1"),
        skill("102", "S3", ""),
        skill("103", "WL", ""),
        row_of(&[("*Id", "104"), ("charclass", "bar"), ("anim", "S3"), ("passive", "1")]),
    ];
    for retail in [true, false] {
        let a = actions_of(&attack_only_states(), &plrmode(), &SkillModes::from_rows(&rows), "bar", "bow", &|_| if retail { RowIdentity::Retail } else { RowIdentity::Changed });
        assert!(!a.modes.contains_key("A2") && !a.modes.contains_key("S3"));
        let clip = |id| a.for_skill(id).map(|c| c.1.as_str());
        assert_eq!(clip(100), Some("bow_attack1"));
        assert_eq!(clip(101), Some("bow_attack1"), "A1 first with UseAttackRate");
        assert_eq!(clip(102), Some("hth_cast"), "SC first without it");
        assert_eq!(clip(103), None, "not an action mode");
        assert_eq!(clip(104), None, "passive");
        assert!(a.notes.iter().all(|n| !n.starts_with("skill 10") || n.starts_with("skill 103") || !n.contains("withheld")), "{:?}", a.notes);
    }
    let public = actions(&attack_only_states(), &plrmode(), &SkillModes::from_rows(&rows), "bar", "hth");
    assert_eq!(public.for_skill(100).map(|c| c.1.as_str()), Some("hth_attack1"));
    assert_eq!(public.for_skill(101).map(|c| c.1.as_str()), Some("hth_attack1"));
    assert!(public.for_skill(104).is_none());
}

#[test]
fn a_sequence_without_a_transition_mode_follows_use_attack_rate() {
    let sq = |id: &str, trans: &str, rate: &str| row_of(&[("*Id", id), ("charclass", "bar"), ("anim", "SQ"), ("seqtrans", trans), ("UseAttackRate", rate)]);
    let rows = [sq("110", "SQ", "1"), sq("111", "", "1"), sq("112", "SQ", "0"), sq("113", "", "")];
    let a = actions_of(&attack_only_states(), &plrmode(), &SkillModes::from_rows(&rows), "bar", "hth", &|_| RowIdentity::Changed);
    for (id, clip) in [(110, "hth_attack1"), (111, "hth_attack1"), (112, "hth_cast"), (113, "hth_cast")] {
        assert_eq!(a.for_skill(id).map(|c| c.1.as_str()), Some(clip), "{id}");
    }
}

fn renamed(name: &str) -> RowIdentity<'static> {
    RowIdentity::Renamed(Box::leak(Box::new(RenamedRow { name: name.into(), ..Default::default() })))
}

/// (id, renamed `skill`, `anim`, the installed state of the id) of every audited collision.
const COLLISIONS: [(i64, &str, &str, &str); 28] = [
    (15, "Shunpo", "A1", "PoisonJavelin_Seq"),
    (19, "Black Lotus Strike", "A1", "Impale_Seq"),
    (20, "Death Blossom", "A1", "LightningBolt_Seq"),
    (24, "OHMAN", "A1", "ChargedStrike_Seq"),
    (25, "Hypnotoad Prince", "SC", "PlagueJavelin_Seq"),
    (26, "Mon Engage Frenzy Mode", "SC", "Strafe_FirstAttack"),
    (30, "Rain of Bombs", "SC", "Fend_FirstAttack"),
    (34, "Item Superbeast", "SC", "LightningStrike_Seq"),
    (35, "Mon Binding Circle", "SC", "LightningFury_Seq"),
    (41, "Mon Fire Barrier", "SC", "Inferno_Start"),
    (53, "Snake Poison", "SC", "SKILL_CHAINLIGHTNING"),
    (106, "Wraithverge Attack", "SC", "Zeal_FirstAttack"),
    (131, "Hireling Vindicate", "SC", "SKILL_FINDHEART"),
    (142, "Firebolt Nova", "SC", "SKILL_FINDITEM"),
    (147, "Item Thunderfury", "SC", "SKILL_FRENZY"),
    (223, "Poison Flash Proc", "SC", "Transformation_werewolf"),
    (228, "Catapult Spike Ball", "SQ", "Transformation"),
    (230, "Cry Help", "SQ", "ArcticBlast_Start"),
    (254, "fenris rage", "A1", "Skill_TigerStrike"),
    (255, "Baal Tentacle", "S2", "Skill_DragonTalon_FirstAttack"),
    (259, "MegademonInferno", "SQ", "Skill_FistsOfFire"),
    (260, "EvilHutSpawner", "SQ", "Skill_DragonClaw"),
    (265, "VineCycler", "SQ", "Skill_CobraStrike"),
    (266, "BearSmite", "S1", "Skill_BladeFury_Start"),
    (269, "Baal Teleport", "SQ", "Skill_ClawsOfThunder"),
    (270, "Imp Teleport", "SQ", "Skill_DragonTail"),
    (274, "MephistoMissile", "SC", "Skill_BladesOfIce"),
    (275, "DoomKnightMissile", "SC", "Skill_DragonFlight_Start"),
];

#[test]
fn a_renamed_row_takes_no_installed_state_even_of_its_own_plrmode() {
    let p = plrmode();
    for (id, name, anim, installed) in COLLISIONS {
        let mode = mode_id(&p, anim).unwrap();
        let state = |label: &str, clip: &str| json!({"_name": label, "modeId": mode, "skillIndex": id, "stepIndex": 0, "animationBindings": {"hth": [clip]}});
        let stale = json!({"states": [state(installed, "stale")]});
        let row = renamed(name);
        assert!(own_states(&stale, &p, id as u32, row, anim).is_empty(), "{id} {name}: {installed}");
        let authored = json!({"states": [state(installed, "stale"), state(&format!("Authored_{name}"), "own")]});
        assert_eq!(skill_action_of(&authored, &p, id as u32, row, anim, "hth").unwrap().1, "own", "{id} {name}");
        assert_eq!(skill_action_of(&stale, &p, id as u32, RowIdentity::Retail, anim, "hth").unwrap().1, "stale", "{id}: the installed row");
    }
}

#[test]
fn a_retuned_row_keeps_the_installed_states() {
    let states = json!({"states": [{"_name": "SKILL_LEAP_LAND", "modeId": 17, "skillIndex": 143, "stepIndex": 0, "animationBindings": {"hth": ["leap"]}}]});
    assert_eq!(skill_action_of(&states, &plrmode(), 143, RowIdentity::Changed, "SQ", "hth").unwrap().1, "leap");
}

#[test]
fn renamed_rows_compare_the_skill_name_by_id() {
    let base = b"skill\t*Id\nFend\t30\nLeap Attack\t143\n";
    let active = b"skill\t*Id\nRain of Bombs\t30\nleap attack\t143\nNew Row\t900\n";
    assert_eq!(renamed_rows(active, base), BTreeMap::from([(30, "Rain of Bombs".to_string())]));
}

#[test]
fn a_sequence_whose_state_lacks_the_family_plays_its_seqtrans() {
    let states = json!({"states": [
        {"_name": "State_Cast", "modeId": 9, "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"]}},
        {"_name": "State_Attack1", "modeId": 6, "skillIndex": -1, "animationBindings": {"hth": ["hth_attack1"], "1ht": ["1ht_attack1"]}},
        {"_name": "Authored_Enfilade", "modeId": 17, "skillIndex": 309, "stepIndex": 0, "animationBindings": {"2hs": ["2hs_attack1"]}},
    ]});
    let sq = |trans: &str, rate: &str| SkillModes::from_rows(&[row_of(&[("*Id", "309"), ("charclass", "ama"), ("anim", "SQ"), ("seqtrans", trans), ("UseAttackRate", rate)])]);
    for (trans, rate, clip) in [("A1", "", "1ht_attack1"), ("SQ", "1", "1ht_attack1"), ("SQ", "", "hth_cast")] {
        let a = actions_of(&states, &plrmode(), &sq(trans, rate), "ama", "1ht", &|_| renamed("Enfilade"));
        assert_eq!(a.for_skill(309).map(|c| c.1.as_str()), Some(clip), "{trans} {rate}");
    }
}

/// `D2R_TEST_MOD_DIR` (a mod's folder holding `data/`) over `D2R_TEST_BASE_DIR` (the installed game's extract).
#[test]
fn mod_data_binds_no_stale_state_and_withholds_no_audited_skill() {
    let (Some(active), Some(base)) = (std::env::var_os("D2R_TEST_MOD_DIR"), std::env::var_os("D2R_TEST_BASE_DIR")) else {
        eprintln!("skipped: D2R_TEST_MOD_DIR / D2R_TEST_BASE_DIR unset");
        return;
    };
    let (active, base) = (std::path::PathBuf::from(active), std::path::PathBuf::from(base));
    let read = |dir: &std::path::Path, rel: &str| std::fs::read(dir.join(rel)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(rel).display()));
    const SKILLS: &str = "data/global/excel/skills.txt";
    let skills_txt = read(&active, SKILLS);
    let rows_renamed = renamed_states(renamed_rows(&skills_txt, &read(&base, SKILLS)), |path| std::fs::read(base.join(path)).map_err(|e| e.to_string()));
    let renames: &'static BTreeMap<u32, RenamedRow> = Box::leak(Box::new(rows_renamed));
    let row = move |id: u32| renames.get(&id).map_or(RowIdentity::Changed, RowIdentity::Renamed);
    let rows = crate::attack::tsv(&skills_txt);
    let skills = SkillModes::from_rows(&rows);
    let p = crate::attack::tsv(&read(&base, "data/global/excel/plrmode.txt"));
    let timing = crate::attack::ModeTables::parse(read(&active, "data/global/animdata.d2"), &read(&base, "data/global/excel/plrtype.txt"), &skills_txt);
    for (id, name, ..) in COLLISIONS {
        assert_eq!(renames.get(&(id as u32)).map(|r| r.name.as_str()), Some(name), "{id}");
    }
    assert!(!renames.contains_key(&143), "a retuned row, not a renamed one");
    let id_of = |skill: &str| rows.iter().find(|r| r.get("skill").is_some_and(|s| s == skill)).and_then(|r| r["*Id"].parse::<u32>().ok()).unwrap_or_else(|| panic!("{skill}"));
    let audited = ["Blood Hatred", "Angel of Death", "Enfilade", "Exorcism", "Left Hand Swing"].map(id_of);
    let mut authored: BTreeSet<u32> = [27, 65, 68, 177, 309, 326, 352, 462, 672, 724, 821, 844, 924, 1036].into();
    let classes = [("ama", "amazon"), ("sor", "sorceress"), ("nec", "necromancer"), ("pal", "paladin"), ("bar", "barbarian"), ("dru", "druid"), ("ass", "assassin")];
    for (class, (code, folder)) in classes.into_iter().enumerate() {
        let states: Value = serde_json::from_slice(&read(&active, &format!("data/hd/character/player/{folder}/{folder}_state_machine.json"))).unwrap();
        for (id, name, anim, _) in COLLISIONS {
            let bound: Vec<String> = own_states(&states, &p, id as u32, row(id as u32), anim).iter().map(|s| state_label(s.1)).collect();
            assert!(bound.is_empty(), "{folder} {id} {name}: {bound:?}");
        }
        authored.retain(|&id| {
            let anim = skills.mode_of.get(&id).map_or("", String::as_str);
            own_states(&states, &p, id, row(id), anim).is_empty()
        });
        for family in ["hth", "bow", "xbw", "stf", "1hs", "1ht", "2hs", "2ht", "1js", "1jt", "1ss", "1st", "ht1", "ht2"] {
            let a = actions_of(&states, &p, &skills, code, family, &row);
            for id in audited {
                assert!(a.for_skill(id).is_some(), "{code} {family} skill {id} withheld: {:?}", a.notes);
                timing.mode_s(class as u8, id, family).unwrap_or_else(|e| panic!("{code} {family} skill {id}: {e}"));
            }
        }
    }
    assert!(authored.is_empty(), "authored states no longer bound: {authored:?}");
}

#[test]
fn a_renamed_row_matches_only_the_whole_new_name() {
    let states = json!({"states": [
        {"_name": "SKILL_FINDITEM", "modeId": 9, "skillIndex": 142, "stepIndex": 0, "animationBindings": {"hth": ["stale"]}},
        {"_name": "!!!", "modeId": 9, "skillIndex": 142, "stepIndex": 0, "animationBindings": {"hth": ["junk"]}},
    ]});
    for name in ["Item", "Find", "!!!", "", "\u{706b}"] {
        assert!(own_states(&states, &plrmode(), 142, renamed(name), "SC").is_empty(), "{name:?}");
    }
}

#[test]
fn a_renamed_row_takes_no_installed_state_even_when_its_label_ends_in_the_new_name() {
    let state = |label: &str| json!({"_name": label, "modeId": 9, "skillIndex": 223, "stepIndex": 0, "animationBindings": {"hth": ["clip"]}});
    let installed = serde_json::to_vec(&json!({"states": [state("Transformation_werewolf")]})).unwrap();
    let rows = renamed_states(BTreeMap::from([(223, "Werewolf".to_string())]), |_| Ok(installed.clone()));
    let row = RowIdentity::Renamed(&rows[&223]);
    assert!(!row.names(&state("Transformation_werewolf")));
    assert!(row.names(&state("Authored_Werewolf")));
}

#[test]
fn unarmed_attack_promotes_in_binding_order() {
    let mut machine = states();
    let modes = plrmode();
    let skills = SkillModes::from_rows(&skill_rows());
    machine["states"][1]["animationBindings"]["hth"] = json!(["", "z", "a", "m"]);
    let mut table = actions(&machine, &modes, &skills, "sor", "hth");
    let rows = crate::attack::a1_rows(&machine, &modes, &|c| c != "z", &mut vec![]);
    assert_eq!(rows.get("hth").map(|v| v.1.as_str()), Some("a"), "missing first A1 must promote");
    assert_eq!(rows["1hs"].1, "sor_1hs_attack1");
    assert!(crate::attack::a1_rows(&machine, &modes, &|_| false, &mut vec![]).is_empty());
    assert!(!table.clips().iter().any(String::is_empty));
    table.drop_clip("a");
    for clip in ["z", "m"] {
        assert_eq!(table.for_skill(0).unwrap().1, clip);
        table.drop_clip(clip);
    }
    assert!(table.for_skill(0).is_none());
}

#[test]
fn unarmed_attack_rejects_ambiguous_generic_rows() {
    let mut machine = states();
    let duplicate = machine["states"][1].clone();
    machine["states"].as_array_mut().unwrap().push(duplicate);
    let modes = plrmode();
    assert!(crate::attack::a1_rows(&machine, &modes, &|_| true, &mut vec![]).is_empty());
    assert!(actions(&machine, &modes, &SkillModes::from_rows(&skill_rows()), "sor", "hth").for_skill(0).is_none());
}
