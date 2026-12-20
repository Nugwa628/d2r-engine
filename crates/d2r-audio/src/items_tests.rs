//! items group tests: synthetic resolution / cue / gate cases, then one whole-table check on the installed
//! game.
use super::*;

fn tsv(text: &str) -> Tsv {
    Tsv::parse(text.replace("|", "\t").as_bytes())
}

fn tables() -> ItemTables {
    let w = tsv("name|code|dropsound|dropsfxframe|usesound|useable\nShort Sword|ssd|item_sword|12|item_sword|0\nGas Potion|gps|item_potion|14|item_potion|0");
    let a = tsv("name|code|dropsound|dropsfxframe|usesound|useable\nCap|cap|item_cap|0|item_cap|0\nSilent|nos||9|item_cap|0");
    let m = tsv("name|code|dropsound|dropsfxframe|usesound|useable\nHealing Potion|hp1|item_potion|14|item_potion_drink|1\nHoradric Cube|box|item_rare|12||1\nSmall Charm|cm1|item_charm|12|item_charm|0\nShort Sword copy|ssd|item_gem|12|item_gem|0");
    let u = tsv("index|*ID|code|dropsound|dropsfxframe|usesound\nGrandfather|0|ssd|||\nExpansion|||||\nAnnihilus|1|cm1|item_gem|10|item_gem\nNoUse|2|cap|item_ring|0|");
    let s = tsv("index|*ID|dropsound|dropsfxframe|usesound\nSet A|0|||");
    ItemTables::from_tables(&w, &a, &m, &u, &s).unwrap()
}

#[test]
fn item_codes_match_regardless_of_ascii_case() {
    let w = tsv("name|code|dropsound|dropsfxframe|usesound|useable\nMixed|AbC|item_sword|12|item_sword|0");
    let m = tsv("name|code|dropsound|dropsfxframe|usesound|useable\nSymbols|!@B|item_potion|14|item_potion|0");
    let u = tsv("index|*ID|code|dropsound|dropsfxframe|usesound\nExpansion|||||");
    let s = tsv("index|*ID|dropsound|dropsfxframe|usesound\nSet A|0|||");
    let t = ItemTables::from_tables(&w, &tsv("name|code|dropsound|dropsfxframe|usesound|useable"), &m, &u, &s).unwrap();
    for code in ["AbC", "abc", "ABC", "!@B", "!@b"] {
        assert!(t.sounds(code, Quality::Other).is_ok(), "{code}");
    }
    assert_eq!(t.sounds("AbC", Quality::Other).unwrap(), t.sounds("abc", Quality::Other).unwrap());
    assert!(t.codes().all(|c| c == c.to_ascii_lowercase()));
    assert!(t.sounds("abd", Quality::Other).is_err());
}

#[test]
fn items_resolution_overrides_and_cues() {
    let t = tables();
    // load order weapons, armor, misc: the first code wins
    let sword = t.sounds("ssd", Quality::Other).unwrap();
    assert_eq!((sword.drop.as_deref(), sword.drop_frame, sword.use_.as_deref()), (Some("item_sword"), 12, Some("item_sword")));
    assert!(sword.source.starts_with("weapons.txt line 2"), "{}", sword.source);
    // frame 0 keeps the default 12
    assert_eq!(t.sounds("cap", Quality::Other).unwrap().drop_frame, DROP_FRAME_DEFAULT);
    // no drop sound: no use sound either, and the base frame is ignored
    let silent = t.sounds("nos", Quality::Other).unwrap();
    assert_eq!((silent.drop.as_deref(), silent.use_.as_deref(), silent.drop_frame), (None, None, 12));
    // potion: placement / landing item_potion, use item_potion_drink
    let hp = t.sounds("hp1", Quality::Other).unwrap();
    assert_eq!((hp.drop.as_deref(), hp.use_.as_deref(), hp.drop_frame, hp.useable), (Some("item_potion"), Some("item_potion_drink"), 14, true));
    assert!((hp.drop_delay() - 14.0 / 25.0).abs() < 1e-9);
    // unique with its own drop sound replaces drop, frame and use; one without keeps the base
    let anni = t.sounds("cm1", Quality::Unique(1)).unwrap();
    assert_eq!((anni.drop.as_deref(), anni.drop_frame, anni.use_.as_deref()), (Some("item_gem"), 10, Some("item_gem")));
    assert!(anni.source.contains("uniqueitems.txt file index 1"), "the separator row does not shift the index: {}", anni.source);
    assert_eq!(t.sounds("ssd", Quality::Unique(0)).unwrap(), sword);
    // an override drop with an empty use sound empties the use sound; frame 0 keeps the current frame
    let nouse = t.sounds("cap", Quality::Unique(2)).unwrap();
    assert_eq!((nouse.drop.as_deref(), nouse.use_.as_deref(), nouse.drop_frame), (Some("item_ring"), None, 12));
    assert_eq!(t.sounds("ssd", Quality::Set(0)).unwrap(), sword);
    assert!(t.sounds("ssd", Quality::Unique(9)).is_err() && t.sounds("zzz", Quality::Other).is_err());

    // cues
    use ItemSoundEvent as E;
    use ItemSoundMode as M;
    let names = |v: Vec<ItemCue>| v.into_iter().map(|c| (c.sound, c.at, c.delay_ticks)).collect::<Vec<_>>();
    let drop = vec![("item_flippy".to_string(), CueAt::Item, 0), ("item_potion".to_string(), CueAt::Item, 14)];
    assert_eq!(names(item_cues(&hp, E::Mode { mode: M::Dropping, fresh_drop: false })), drop);
    assert_eq!(names(item_cues(&hp, E::Mode { mode: M::Ground, fresh_drop: true })), drop);
    assert!(item_cues(&hp, E::Mode { mode: M::Ground, fresh_drop: false }).is_empty(), "a ground item of the snapshot is silent");
    assert_eq!(names(item_cues(&silent, E::Mode { mode: M::Dropping, fresh_drop: false })), vec![("item_flippy".to_string(), CueAt::Item, 0)]);
    assert_eq!(names(item_cues(&hp, E::Mode { mode: M::Cursor, fresh_drop: false })), vec![("item_pickup".to_string(), CueAt::Ui, 0)]);
    for m in [M::Stored, M::Equip, M::Belt, M::Socketed] {
        assert!(item_cues(&hp, E::Mode { mode: m, fresh_drop: false }).is_empty(), "{m:?}");
    }
    assert_eq!(names(item_cues(&hp, E::Stored { page: 1, local_owner: true })), vec![("item_potion".to_string(), CueAt::Ui, 0)]);
    assert!(item_cues(&hp, E::Stored { page: 1, local_owner: false }).is_empty());
    assert!(item_cues(&hp, E::Stored { page: 0, local_owner: true }).is_empty());
    assert_eq!(names(item_cues(&hp, E::PanelPlaced)), vec![("item_potion".to_string(), CueAt::Ui, 0)]);
    assert_eq!(names(item_cues(&hp, E::Used)), vec![("item_potion_drink".to_string(), CueAt::Ui, 0)]);
    assert!(item_cues(&sword, E::Used).is_empty(), "not useable: no use sound");
    let cube = t.sounds("box", Quality::Other).unwrap();
    assert!(cube.useable && item_cues(&cube, E::Used).is_empty(), "useable without a use sound is silent");
}

#[test]
fn items_gate_snapshot_and_double_updates() {
    let t = tables();
    let hp = t.sounds("hp1", Quality::Other).unwrap();
    use ItemSoundEvent as E;
    use ItemSoundMode as M;
    let mut g = ItemCueGate::new();
    // join snapshot: nothing plays, states are recorded
    assert!(g.server_event(7, &hp, E::Stored { page: 1, local_owner: true }).is_empty());
    assert!(g.server_event(8, &hp, E::Mode { mode: M::Dropping, fresh_drop: false }).is_empty());
    assert!(!g.is_live());
    g.go_live();
    // the same state again (a repeated update) stays silent
    assert!(g.server_event(7, &hp, E::Stored { page: 1, local_owner: true }).is_empty());
    // a real change plays once, its echo does not
    assert_eq!(g.server_event(7, &hp, E::Mode { mode: M::Cursor, fresh_drop: false }).len(), 1);
    assert!(g.server_event(7, &hp, E::Mode { mode: M::Cursor, fresh_drop: false }).is_empty());
    assert_eq!(g.server_event(7, &hp, E::Stored { page: 1, local_owner: true }).len(), 1);
    // another page is a change but the original page rule keeps it silent
    assert!(g.server_event(7, &hp, E::Stored { page: 4, local_owner: true }).is_empty());
    // drop: flippy + delayed landing; forgetting the item makes the next state new
    assert_eq!(g.server_event(7, &hp, E::Mode { mode: M::Dropping, fresh_drop: false }).len(), 2);
    g.forget(7);
    assert_eq!(g.server_event(7, &hp, E::Mode { mode: M::Dropping, fresh_drop: false }).len(), 2);
    // local events always pass
    assert_eq!(g.local_event(&hp, E::Used).len(), 1);
    assert_eq!(g.server_event(9, &hp, E::PanelPlaced).len(), 1);
    assert_eq!(ItemSoundMode::from_index(5), Some(M::Dropping));
    assert_eq!(ItemSoundMode::from_index(7), None);
}

/// Installed 3.3 tables: every item code resolves, every sound name the item tables use resolves in sounds.txt to
/// an installed file with a non-zero channel gain, the potion / unique / cube cases hold, and the `*ID` comment agrees
/// with the override index (row position without the one "Expansion" separator row) wherever it is filled.
#[test]
fn items_installed_tables() {
    let c = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
    let c = std::cell::RefCell::new(c);
    let read = |rel: &str| c.borrow_mut().read_raw(rel).map_err(|e| e.0);
    let t = ItemTables::load(&read).expect("item tables");
    let bank = Bank::load(&read).expect("sounds bank");
    assert_eq!(unresolved_names(&t, &bank), Vec::<(String, String)>::new());
    for name in t.every_sound_name() {
        let r = bank.resolve(&name).unwrap();
        let row = &bank.rows[r.base];
        let (g, _) = bank.channel_gain(&row.channel).unwrap_or_else(|e| panic!("{name} -> {}: {e}", row.sound));
        assert!(g > 0.0, "{name}: channel {} gain {g}", row.channel);
        assert!(row.paths().iter().any(|p| read(p).is_ok()), "{name} -> {}: no installed file {:?}", row.sound, row.paths());
    }
    let mut n = 0;
    let codes: Vec<String> = t.codes().map(str::to_owned).collect();
    for code in &codes {
        let s = t.sounds(code, Quality::Other).unwrap();
        assert!(s.drop.is_some(), "{code}: every installed item has a drop sound ({})", s.source);
        n += 1;
    }
    assert!(n > 600, "{n} item codes");
    let hp = t.sounds("hp1", Quality::Other).unwrap();
    assert_eq!((hp.drop.as_deref(), hp.use_.as_deref(), hp.useable), (Some("item_potion"), Some("item_potion_drink"), true));
    let cube = t.sounds("box", Quality::Other).unwrap();
    assert!(cube.useable && cube.use_.is_none());
    let tsv = |p: &str| Tsv::parse(&read(p).unwrap());
    for p in [UNIQUEITEMS_TXT, SETITEMS_TXT] {
        let f = tsv(p);
        assert_eq!(f.rows.iter().filter(|r| f.get(r, "index") == SEPARATOR_ROW).count(), 1, "{p}: one separator row");
        let items: Vec<&Vec<String>> = f.rows.iter().filter(|r| f.get(r, "index") != SEPARATOR_ROW).collect();
        let mut empty = Vec::new();
        for (i, r) in items.iter().enumerate() {
            if f.get(r, "*ID").is_empty() {
                empty.push((i, f.get(r, "index").to_owned()));
            } else {
                assert_eq!(f.int(r, "*ID"), i as i64, "{p}: *ID of {:?}", f.get(r, "index"));
            }
        }
        eprintln!("items {p}: {} item rows, *ID empty at {empty:?}", items.len());
    }
    let u = tsv(UNIQUEITEMS_TXT);
    let anni = u.rows.iter().filter(|r| u.get(r, "index") != SEPARATOR_ROW).position(|r| u.get(r, "index") == "Annihilus").expect("Annihilus");
    let s = t.sounds("cm1", Quality::Unique(anni)).unwrap();
    assert_eq!((s.drop.as_deref(), s.use_.as_deref()), (Some("item_gem"), Some("item_gem")));
    assert_eq!(t.sounds("cm1", Quality::Other).unwrap().drop.as_deref(), Some("item_charm"));
}
