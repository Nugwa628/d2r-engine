use super::*;
use d2r_bestiary::tsv::Tsv;

#[test]
fn chance_to_hit_clamps_and_transfers_negatives() {
    assert_eq!(chance_to_hit(1, 1_000_000, 1, 99), 5);
    assert_eq!(chance_to_hit(1_000_000, 0, 99, 1), 95);
    assert_eq!(chance_to_hit(0, 0, 10, 10), 95, "0/0 is a ratio of 100");
    assert_eq!(chance_to_hit(0, 0, 1, 3), 50, "0/0 ratio 100 scaled by levels");
    assert_eq!(chance_to_hit(300, 100, 30, 30), 75);
    assert_eq!(chance_to_hit(100, -100, 1, 1), 95, "negative defense adds to the rating");
    assert_eq!(chance_to_hit(-300, 100, 30, 30), 5, "negative rating adds to the defense");
    assert_eq!(chance_to_hit(100, 100, 0, 0), 5, "zero levels do not divide by zero");
    assert_eq!(chance_to_hit(i32::MAX, i32::MIN, i32::MAX, i32::MAX), 95);
}

#[test]
fn block_chance_by_edition_and_weapon() {
    let shield = BlockStats { has_shield: true, to_block: 40, block_factor: 25, dexterity: 115, level: 50, expansion: true, weapon_block_pct: 0 };
    assert_eq!(chance_to_block(shield), 65);
    assert_eq!(chance_to_block(BlockStats { dexterity: 1000, ..shield }), 75);
    assert_eq!(chance_to_block(BlockStats { dexterity: 10, ..shield }), 0);
    assert_eq!(chance_to_block(BlockStats { expansion: false, ..shield }), 65);
    assert_eq!(chance_to_block(BlockStats { expansion: false, to_block: 70, level: 99, ..shield }), 75);
    assert_eq!(chance_to_block(BlockStats {
        to_block: i32::MAX, block_factor: i32::MAX, dexterity: i32::MIN, ..shield
    }), 0);
    let claws = BlockStats { has_shield: false, weapon_block_pct: 55, ..shield };
    assert_eq!(chance_to_block(claws), 55);
    assert_eq!(chance_to_block(BlockStats { weapon_block_pct: 90, ..claws }), 75);
    assert_eq!(chance_to_block(BlockStats { weapon_block_pct: 0, ..claws }), 0);
}

#[test]
fn monster_figures_follow_attack_order_and_classic_difficulty() {
    let mut t = Tables::default();
    t.monstats = Tsv::parse(
        b"Id\tAlign\tnoRatio\tAC(N)\tA1TH(N)\tA2TH(N)\tS1TH(N)\n\
          foe\t0\t1\t120\t150\t90\t30\n\
          second\t0\t1\t120\t0\t90\t30\n\
          skill\t0\t1\t120\t0\t0\t30\n\
          friend\t1\t1\t120\t150\t0\t0\n",
    );
    let figures = |class, expansion| monster_defense_and_attack_rating(&t, class, 1, 40, false, expansion);
    assert_eq!(figures(0, true), (120, 150));
    assert_eq!(figures(0, false), (100, 100));
    assert_eq!(figures(1, true), (120, 90));
    assert_eq!(figures(2, true), (120, 30));
    assert_eq!(figures(3, false), (120, 150), "allies are not lowered");
    assert_eq!(classic_difficulty_scaled(120, 150, 0, false, false), (120, 150), "Normal is not lowered");
}

const FALLEN: Monster<'static> = Monster { name: "Fallen", level: 30, defense: 100, attack_rating: 300 };

#[test]
fn combat_tooltips_use_vanilla_and_localized_formats() {
    let none = CombatTemplates::default();
    assert_eq!(attack_rating_tooltip(Some(FALLEN), 30, 300, none).as_deref(), Some("Fallen: 75%\nAverage chance to hit"));
    assert_eq!(attack_rating_tooltip(Some(FALLEN), 30, 0, none), None);
    assert_eq!(attack_rating_tooltip(None, 30, 300, none), None);
    assert_eq!(attack_rating_tooltip(Some(Monster { name: "", ..FALLEN }), 30, 300, none), None);
    assert_eq!(defense_tooltip(Some(FALLEN), 30, 100, 0, 0, none).as_deref(), Some("Average chance Fallen will hit you: 75%"));
    assert_eq!(defense_tooltip(Some(FALLEN), 30, 100, 200, 0, none).as_deref(), Some("Average chance Fallen will hit you: 50%"));
    assert_eq!(
        defense_tooltip(Some(FALLEN), 30, 100, 0, 40, none).as_deref(),
        Some("Chance to Block: 40%\nAverage chance Fallen will hit you: 75%")
    );
    assert_eq!(defense_tooltip(None, 30, 100, 0, 40, none), None);
    let localized = CombatTemplates {
        monster_line: Some("%s = %d%%"),
        average_hit: Some("Trefferchance"),
        to_be_hit: Some("@charmontohit1X"),
        block_and_to_be_hit: Some("B %d%% %s %d%%"),
    };
    assert_eq!(attack_rating_tooltip(Some(FALLEN), 30, 300, localized).as_deref(), Some("Fallen = 75%\nTrefferchance"));
    assert_eq!(defense_tooltip(Some(FALLEN), 30, 100, 0, 40, localized).as_deref(), Some("B 40% Fallen 75%"));
    assert_eq!(
        defense_tooltip(Some(FALLEN), 30, 100, 0, 0, localized).as_deref(),
        Some("Average chance Fallen will hit you: 75%"),
        "an unresolved key falls back"
    );
}

#[test]
fn resistance_breakdown_order_and_suppression() {
    let tip = |max, penalty, raw| resistance_tooltip(max, penalty, raw, ResistanceTemplates::default());
    assert_eq!(tip(5, -100, 120).as_deref(), Some("Max: +5%\nDifficulty Penalty: -100%\nBonus: +120%"));
    assert_eq!(tip(0, -40, 30).as_deref(), Some("Difficulty Penalty: -40%\nBonus: +30%"));
    assert_eq!(tip(0, -40, 0).as_deref(), Some("Difficulty Penalty: -40%"));
    assert_eq!(tip(0, 0, 76).as_deref(), Some("Bonus: +76%"));
    assert_eq!(tip(5, 0, 80).as_deref(), Some("Max: +5%"), "a total at the raised cap has no bonus line");
    assert_eq!(tip(0, 0, 75), None);
    assert_eq!(tip(0, 0, -20), None);
}

#[test]
fn base_value_only_for_raised_values() {
    assert_eq!(base_value_tooltip(120, 100, None).as_deref(), Some("Base Value: 100"));
    assert_eq!(base_value_tooltip(120, 100, Some("Basis: %d")).as_deref(), Some("Basis: 100"));
    assert_eq!(base_value_tooltip(100, 100, None), None);
    assert_eq!(base_value_tooltip(90, 100, None), None);
}
