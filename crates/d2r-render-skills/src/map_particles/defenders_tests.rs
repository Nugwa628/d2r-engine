use super::*;
use crate::map_external_units::ExternalUnits;

fn javelin() -> MissileRow {
    MissileRow { name: "pantherjav1".into(), vel: 20, max_vel: 20, range: 50, collide_type: 3, collide_kill: true, last_collide: true, to_hit: true, size: 1, ..Default::default() }
}

/// A book of its own, so tests do not share the global one.
fn book(players: &[(u32, [f32; 2], bool)]) -> Book {
    let mut b = Book { players: players.iter().map(|&(id, ground_hd, alive)| PlayerAt { id, ground_hd, alive }).collect(), ..Default::default() };
    b.targets = Arc::new(b.collect(&ExternalUnits::default()));
    b
}

/// A javelin from sub-tile (5, 5) along +x at 45 world units per second.
fn thrown(row: &MissileRow) -> HostileFlight {
    let flight = UnitFlight::weapon(row, 2.0, "Attack", crate::classfx::amazon::ATTACK, 0).unwrap();
    FLYING.fetch_add(1, Ordering::Relaxed);
    HostileFlight { flight, origin: [11.0, 0.0, 11.0], dir: [1.0, 0.0, 0.0], speed: 45.0 }
}

fn fly(row: &MissileRow, b: &mut Book, reports: &[(f64, u32)]) -> Option<f32> {
    let mut f = thrown(row);
    (1..=50).find_map(|k| {
        let now = f64::from(k) / 25.0;
        b.fresh.extend(reports.iter().filter(|r| r.0 <= now && r.0 > now - 0.04).map(|r| r.1));
        b.book_reports(now);
        f.step(now as f32, 0.0, now, b)
    })
}

const HERO: u32 = 1 | PLAYER_BIT;

#[test]
fn a_javelin_ends_at_the_hero_it_touches() {
    let mut b = book(&[(1, [41.0, 11.0], true)]);
    let end = fly(&javelin(), &mut b, &[]).expect("ends");
    assert!((0.56..=0.68).contains(&end), "at the hero 30 units away: {end}");
    assert_eq!(b.contacts.len(), 1, "an unconfirmed contact");
}

#[test]
fn a_javelin_beside_the_hero_or_over_a_body_flies_on() {
    assert_eq!(fly(&javelin(), &mut book(&[(1, [41.0, 17.0], true)]), &[]), None, "three sub-tiles aside");
    assert_eq!(fly(&javelin(), &mut book(&[(1, [41.0, 11.0], false)]), &[]), None, "a body from before");
    assert_eq!(fly(&MissileRow { collide_type: 2, ..javelin() }, &mut book(&[(1, [41.0, 11.0], true)]), &[]), None, "a row that takes no players");
}

#[test]
fn a_reported_hit_ends_a_javelin_that_just_passed_close_by() {
    let aside = [(1, [41.0, 17.0], true)];
    for (at, name) in [(0.5, "before it passes"), (0.8, "after it passed")] {
        let end = fly(&javelin(), &mut book(&aside), &[(at, HERO)]).unwrap_or_else(|| panic!("{name}"));
        assert!((0.64..=0.88).contains(&end), "{name}: {end}");
    }
    assert_eq!(fly(&javelin(), &mut book(&aside), &[(1.5, HERO)]), None, "long after");
    assert_eq!(fly(&javelin(), &mut book(&aside), &[(0.8, 7)]), None, "another unit");
    assert_eq!(fly(&javelin(), &mut book(&[(1, [41.0, 31.0], true)]), &[(0.8, HERO)]), None, "ten sub-tiles aside");
}

#[test]
fn one_report_ends_one_javelin() {
    let mut b = book(&[(1, [41.0, 11.0], true)]);
    fly(&javelin(), &mut b, &[]).expect("contact");
    b.fresh.extend([HERO, HERO]);
    b.book_reports(0.7);
    assert!(b.contacts.is_empty() && b.reports.is_empty(), "{:?}", b.reports);
    let mut c = book(&[(1, [41.0, 11.0], true)]);
    c.fresh.extend([HERO, HERO]);
    c.book_reports(0.5);
    assert_eq!(c.reports.len(), 1, "mode and life of one hit");
    assert!(c.take_report(HERO) && !c.take_report(HERO));
}

#[test]
fn missiles_that_pass_through_are_not_followed() {
    assert!(HostileFlight::new(&MissileRow { collide_kill: false, ..javelin() }, [0.0; 3], [1.0, 0.0, 0.0], 45.0, 2.0).is_none());
}

#[test]
fn load_sizes_resolves_monstats_ex_and_filters_non_attackable() {
    let monstats2 = b"Id\tSizeX\tisAtt\nfallen1\t2\t1\nquillrat1\t1\t1\nnpc1\t2\t0\n";
    let monstats = b"Id\tMonStatsEx\nfallen2\tFallen1\nquillrat6\tquillrat1\ntownfolk\tnpc1\nExpansion\t\n";
    let read_both = |p: &str| match p {
        "data/global/excel/monstats2.txt" => Ok(monstats2.to_vec()),
        "data/global/excel/monstats.txt" => Ok(monstats.to_vec()),
        _ => Err("missing".into()),
    };
    let mut b = Book { sizes: load_sizes(&read_both).expect("sizes"), ..Default::default() };
    assert_eq!(b.attackable_size("fallen1"), Some(2));
    assert_eq!(b.attackable_size("fallen2"), Some(2));
    assert_eq!(b.attackable_size("FALLEN2"), Some(2));
    assert_eq!(b.attackable_size("quillrat6"), Some(1));
    assert_eq!(b.attackable_size("npc1"), None);
    assert_eq!(b.attackable_size("townfolk"), None);
    assert_eq!(b.attackable_size("expansion"), None);

    let read_only_ms2 = |p: &str| match p {
        "data/global/excel/monstats2.txt" => Ok(monstats2.to_vec()),
        _ => Err("missing".into()),
    };
    b.sizes = load_sizes(&read_only_ms2).expect("fallback sizes");
    assert_eq!(b.attackable_size("fallen1"), Some(2));
    assert_eq!(b.attackable_size("fallen2"), None);
    assert_eq!(b.attackable_size("npc1"), None);
}

#[test]
fn live_positions_exposes_alive_players_and_deduplicated_friendly_minions() {
    use crate::map_external_units::ExternalUnit;
    use crate::map_units::UnitMode;
    let b = book(&[(1, [12.0, 34.0], true), (2, [50.0, 60.0], false), (3, [f32::NAN, 10.0], true)]);
    let mut store = ExternalUnits::default();
    let unit = |monstats: &str, pos: [f32; 3], alive: bool, color_shift: Option<u32>| ExternalUnit {
        monstats: monstats.into(),
        pos,
        facing: Some(0.0),
        mode: if alive { UnitMode::Neutral } else { UnitMode::Dead },
        clip_t: 0.0,
        life: if alive { 1.0 } else { 0.0 },
        rh: None,
        sh: None,
        ghostly_mode: None,
        parts: None,
        color_shift,
    };
    store.set(10, unit("valkyrie", [20.0, 1.5, 22.0], true, None));
    store.set(11, unit("valkyrie", [24.0, 1.5, 26.0], true, None));
    store.set(12, unit("fallen1", [30.0, 1.5, 32.0], true, Some(REVIVED)));
    store.set(13, unit("fallen1", [34.0, 1.5, 36.0], true, None));
    store.set(14, unit("valkyrie", [38.0, 1.5, 40.0], false, None));

    let positions = b.live_positions(&store, 1.5, &[11]);
    assert!(positions.contains(&[12.0, 1.5, 34.0]), "alive player included: {positions:?}");
    assert!(positions.contains(&[20.0, 1.5, 22.0]), "alive minion included: {positions:?}");
    assert!(positions.contains(&[30.0, 1.5, 32.0]), "alive revived monster included: {positions:?}");
    assert!(!positions.contains(&[24.0, 1.5, 26.0]), "already-listed minion skipped: {positions:?}");
    assert!(!positions.contains(&[34.0, 1.5, 36.0]), "hostile monster excluded: {positions:?}");
    assert!(!positions.contains(&[38.0, 1.5, 40.0]), "dead minion excluded: {positions:?}");
    assert_eq!(positions.len(), 3);
}
