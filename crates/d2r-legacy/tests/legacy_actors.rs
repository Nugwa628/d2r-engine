//! Unit and installed-CASC verification tests for classic `AnimData.d2`, palette tints
//! (`colors.txt`, `palshift.dat`, `randtransforms.dat`, `pal.pl2`, `states.txt`), and
//! live hero / hireling / summon / monster / boss component resolution.

use d2r_assets::gamefiles;
use d2r_legacy::anim_data::{
    advance_frame, advance_frame_with_rate, cof_name_hash, ticks_for_animation, AnimDataRecord,
    AnimDataTable, AnimEventKind, ANIM_DATA_BUCKETS, ANIM_DATA_FLAGS_LEN, BASE_ANIM_SPEED,
};
use d2r_legacy::cache::LegacyAssetCache;
use d2r_legacy::cof::Component;
use d2r_legacy::dc6::{Dc6, Dc6Frame};
use d2r_legacy::palette::{PalShift, Palette, Pl2};
use d2r_legacy::renderer::LegacyBlendMode;
use d2r_legacy::tints::{
    armor_tier_code, dc6_to_dcc, item_transform_palette_path, resolve_corpse_animation,
    resolve_monster_shift_source, roll_elite_selector, ClassicHeroClass, CorpseAnimation,
    EquipSlot, EquippedItem, HeroEquipmentResolver, HirelingKind, LegacyColorTable, MonsterRank,
    MonsterShiftSource, MonsterTintRequest, StateColorTable, SummonKind, UnitVisualState,
    UnitVisualTint, COLOR_COUNT, COLOR_INDEX_CRYSTAL_RED, MODE_DEAD, MODE_DEATH, PL2_SHIFT_AMBER,
    PL2_SHIFT_COLD, PL2_SHIFT_FADE, PL2_SHIFT_POISON, PL2_SHIFT_RED, RAND_TRANSFORM_COUNT,
};
use std::sync::Arc;

fn make_record(cof_name: &str, frames_per_dir: u32, anim_speed: u32, events: &[(usize, u8)]) -> AnimDataRecord {
    let mut frame_flags = [0u8; ANIM_DATA_FLAGS_LEN];
    for &(idx, flag) in events {
        frame_flags[idx] = flag;
    }
    AnimDataRecord {
        cof_name: cof_name.to_owned(),
        frames_per_dir,
        anim_speed,
        frame_flags,
    }
}

fn synthetic_resolver() -> HeroEquipmentResolver {
    let weapons = concat!(
        "name\tcode\ttype\ttype2\twclass\t2handedwclass\t2handed\t1or2handed\talternategfx\tcomponent\tTransform\tInvTrans\n",
        "Short Staff\tsst\tstaf\t\tstf\tstf\t1\t0\tbst\t5\t1\t6\n",
        "Hand Axe\thax\taxe\t\t1hs\t\t0\t0\thax\t5\t1\t6\n",
        "Short Spear\tspc\tspea\t\t1ht\t\t0\t0\tspc\t5\t1\t6\n",
        "Two-Handed Sword\t2hs\tswor\t\t1hs\t2hs\t1\t1\tgsd\t5\t2\t7\n",
        "Pike\tpik\tspea\t\t2ht\t2ht\t1\t0\tpik\t5\t1\t6\n",
        "Short Bow\tsbw\tbow\t\tbow\tbow\t1\t0\tsbw\t6\t5\t8\n",
        "Light Crossbow\tlxb\txbow\t\txbw\txbw\t1\t0\tlxb\t5\t5\t8\n",
        "Katar\tktr\th2h\t\tht1\t\t0\t0\tktr\t5\t2\t7\n",
        "Eagle Orb\tob1\torb\t\t1hs\t\t0\t0\tob1\t5\t1\t6\n",
        "Wand\twnd\twand\t\t1hs\t\t0\t0\twnd\t5\t1\t6\n",
        "Club\tclb\tclub\t\t1hs\t\t0\t0\tclb\t5\t1\t6\n",
    );
    let armor = concat!(
        "name\tcode\ttype\ttype2\talternategfx\tcomponent\trArm\tlArm\tTorso\tLegs\trSPad\tlSPad\tTransform\tInvTrans\n",
        "Quilted Armor\tqui\ttors\t\tqui\t1\t0\t0\t0\t0\t0\t0\t8\t8\n",
        "Breast Plate\tbrs\ttors\t\tbrs\t1\t1\t1\t2\t1\t2\t2\t8\t8\n",
        "Full Plate Mail\tplt\ttors\t\tplt\t1\t2\t2\t2\t2\t2\t2\t8\t8\n",
        "Cap\tcap\thelm\t\tcap\t0\t0\t0\t0\t0\t0\t0\t2\t6\n",
        "Circlet\tci0\tcirc\t\tci0\t0\t0\t0\t0\t0\t0\t0\t2\t6\n",
        "Buckler\tbuc\tshie\t\tbuc\t7\t0\t0\t0\t0\t0\t0\t3\t6\n",
        "Preserved Head\tne1\thead\t\tne1\t7\t0\t0\t0\t0\t0\t0\t4\t8\n",
        "Targe\tpa1\tashd\t\tpa1\t7\t0\t0\t0\t0\t0\t0\t3\t6\n",
    );
    let misc = "name\tcode\ttype\ttype2\talternategfx\tcomponent\tTransform\tInvTrans\n";
    let itemtypes = concat!(
        "Code\tEquiv1\tEquiv2\n",
        "weap\t\t\n",
        "armo\t\t\n",
        "staf\tweap\t\n",
        "axe\tweap\t\n",
        "swor\tweap\t\n",
        "spea\tweap\t\n",
        "bow\tweap\t\n",
        "xbow\tweap\t\n",
        "h2h\tweap\t\n",
        "orb\tweap\t\n",
        "wand\tweap\t\n",
        "club\tweap\t\n",
        "tors\tarmo\t\n",
        "helm\tarmo\t\n",
        "circ\thelm\t\n",
        "shld\tarmo\t\n",
        "shie\tshld\t\n",
        "ashd\tshld\t\n",
        "head\tshld\t\n",
    );
    let monstats = concat!(
        "Id\t*hcIdx\tBaseId\tMonStatsEx\tCode\tTransLvl\n",
        "fallen1\t0\tfallen1\tfallen1\tFA\t0\n",
        "fallen2\t1\tfallen1\tfallen1\tFA\t1\n",
        "skeleton1\t2\tskeleton1\tskeleton1\tSK\t0\n",
        "diablo\t243\tdiablo\tdiablo\tDI\t0\n",
        "roguehire\t271\troguehire\troguehire\tRG\t0\n",
        "act2hire\t338\tact2hire\tact2hire\tGU\t0\n",
        "act3hire\t359\tact3hire\tact3hire\tIW\t0\n",
        "act5hire1\t560\tact5hire1\tact5hire1\t5A\t0\n",
        "act5hire2\t561\tact5hire1\tact5hire2\t5A\t0\n",
        "necroskeleton\t363\tskeleton1\tskeleton1\tSK\t0\n",
        "claygolem\t289\tclaygolem\tclaygolem\tG1\t0\n",
        "druidwolf\t420\tdruidwolf\tdruidwolf\t40\t0\n",
        "druidbear\t428\tdruidbear\tdruidbear\t42\t0\n",
        "valkyrie\t357\tvalkyrie\tvalkyrie\tVK\t0\n",
        "shadowwarrior\t417\tshadowwarrior\tshadowwarrior\tAI\t0\n",
    );
    let monstats2 = concat!(
        "Id\tBaseW\tShadow\tnoUniqueShift\tUtrans\tUtrans(N)\tUtrans(H)\tmDT\tmDD\tHD\tTR\tLG\tRA\tLA\tRH\tLH\tSH\tHDv\tTRv\tLGv\tRav\tLav\tRHv\tLHv\tSHv\n",
        "fallen1\thth\t1\t0\t0\t0\t0\t1\t1\t0\t1\t0\t0\t0\t1\t0\t1\t\tlit\t\t\t\tclb,ax2\t\tbuc,nil\n",
        "skeleton1\thth\t1\t0\t0\t0\t0\t1\t0\t1\t1\t1\t1\t1\t1\t0\t1\tlit,med\tlit,med,hvy\tlit\tlit\tlit\tsim,ax2\t\tbuc,nil\n",
        "diablo\thth\t1\t1\t2\t3\t4\t1\t0\t1\t1\t1\t1\t1\t0\t0\t0\tlit\tlit\tlit\tlit\tlit\t\t\t\n",
        "roguehire\thth\t1\t1\t0\t0\t0\t1\t0\t1\t1\t1\t1\t1\t0\t1\t0\tlit\tlit,med,hvy\tlit\tlit\tlit\t\tbw1\t\n",
        "act2hire\thth\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t1\t0\t0\t\tlit\t\t\t\tspr\t\t\n",
        "act3hire\thth\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t1\t0\t1\t\tlit\t\t\t\tlsw\t\tksh\n",
        "act5hire1\t1hs\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t1\t0\t0\t\tlit\t\t\t\tlsw\t\t\n",
        "act5hire2\t2hs\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t1\t0\t0\t\tlit\t\t\t\tgsd\t\t\n",
        "claygolem\thth\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t0\t0\t0\t\tlit\t\t\t\t\t\t\n",
        "druidwolf\thth\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t0\t0\t0\t\tlit\t\t\t\t\t\t\n",
        "druidbear\thth\t1\t1\t0\t0\t0\t1\t0\t0\t1\t0\t0\t0\t0\t0\t0\t\tlit\t\t\t\t\t\t\n",
        "valkyrie\thth\t1\t1\t0\t0\t0\t1\t0\t1\t1\t1\t1\t1\t1\t0\t0\tlit\tmed\tmed\tmed\tmed\tpik\t\t\n",
        "shadowwarrior\tht2\t0\t1\t0\t0\t0\t1\t0\t1\t1\t1\t1\t1\t1\t1\t0\tlit\tlit\tlit\tlit\tlit\tktr\tktr\t\n",
    );
    let superuniques = concat!(
        "Superunique\tName\tClass\thcIdx\tUtrans\tUtrans(N)\tUtrans(H)\n",
        "Rakanishu\tRakanishu\tfallen2\t2\t29\t29\t29\n",
        "Radament\tRadament\tradament\t10\t30\t30\t30\n",
    );

    HeroEquipmentResolver::parse(
        weapons.as_bytes(),
        armor.as_bytes(),
        misc.as_bytes(),
        Some(itemtypes.as_bytes()),
        Some(monstats.as_bytes()),
        Some(monstats2.as_bytes()),
        Some(superuniques.as_bytes()),
    )
    .expect("parse synthetic tables")
}

#[test]
fn anim_data_binary_roundtrip_and_case_insensitive_lookup() {
    let mut table = AnimDataTable::new();
    table.insert(make_record("SOTNHTH", 16, 176, &[]));
    table.insert(make_record("DIS1HTH", 18, 256, &[(8, 2)]));
    table.insert(make_record("FAA1HTH", 12, 208, &[(5, 1), (7, 3)]));

    let bytes = table.to_bytes();
    assert_eq!(bytes.len(), ANIM_DATA_BUCKETS * 4 + 3 * 160);

    let parsed = AnimDataTable::parse(&bytes).expect("parse AnimData.d2 roundtrip");
    assert_eq!(parsed.len(), 3);
    assert!(!parsed.is_empty());

    // Case-insensitive lookup and optional `.cof` suffix stripping.
    let dis1 = parsed.get("dis1hth").expect("lowercase lookup");
    assert_eq!(dis1.frames_per_dir, 18);
    assert_eq!(dis1.anim_speed, 256);
    assert!((dis1.fps() - 25.0).abs() < 1e-5);
    assert_eq!(dis1.action_frames(), vec![(8, 2)]);
    assert_eq!(dis1.action_frame_indices(), vec![8]);
    assert_eq!(dis1.first_action_frame(), Some((8, 2)));
    assert_eq!(AnimEventKind::from_flag(dis1.frame_flag(8)), AnimEventKind::Missile);

    let so = parsed.get("SoTnHtH.cof").expect("mixed-case with .cof");
    assert_eq!(so.frames_per_dir, 16);
    assert_eq!(so.anim_speed, 176);

    let fa = parsed.get_unit("fa", "a1", "hth").expect("get_unit lookup");
    assert_eq!(fa.action_frames(), vec![(5, 1), (7, 3)]);
    assert_eq!(AnimEventKind::from_flag(fa.frame_flag(5)), AnimEventKind::Attack);
    assert_eq!(AnimEventKind::from_flag(fa.frame_flag(7)), AnimEventKind::Sound);

    // Hash check: classic bucket hash is sum of uppercase bytes mod 256.
    assert_eq!(cof_name_hash("sotnhth"), cof_name_hash("SOTNHTH.COF"));
    let expected_bucket = usize::from(cof_name_hash("DIS1HTH"));
    assert!(parsed.bucket_counts()[expected_bucket] >= 1);

    // Truncated buffer returns an error cleanly.
    assert!(AnimDataTable::parse(&bytes[..bytes.len() - 1]).is_err());
    assert!(AnimDataTable::parse(&[0u8; 16]).is_err());
}

#[test]
fn anim_data_advance_frame_and_rate_modifiers() {
    // At anim_speed == 256 (25.0 fps), each frame takes 0.04s.
    assert_eq!(advance_frame(0.0, 10, BASE_ANIM_SPEED, true), 0);
    assert_eq!(advance_frame(0.04, 10, BASE_ANIM_SPEED, true), 1);
    assert_eq!(advance_frame(0.36, 10, BASE_ANIM_SPEED, true), 9);
    // Looping wraps modulo frames_per_dir.
    assert_eq!(advance_frame(0.40, 10, BASE_ANIM_SPEED, true), 0);
    assert_eq!(advance_frame(0.44, 10, BASE_ANIM_SPEED, true), 1);
    // Non-looping clamps to final frame (e.g. death animation).
    assert_eq!(advance_frame(10.0, 10, BASE_ANIM_SPEED, false), 9);

    // Half speed (128 == 12.5 fps): 0.08s per frame.
    assert_eq!(advance_frame(0.04, 10, 128, true), 0);
    assert_eq!(advance_frame(0.08, 10, 128, true), 1);

    // Rate modifiers: 50% chill slow vs 150% IAS/FCR boost.
    assert_eq!(advance_frame_with_rate(0.08, 10, 256, 50, true), 1);
    assert_eq!(advance_frame_with_rate(0.08, 10, 256, 150, true), 3);

    // Edge cases never panic.
    assert_eq!(advance_frame(-1.0, 10, 256, true), 0);
    assert_eq!(advance_frame(f32::NAN, 10, 256, true), 0);
    assert_eq!(advance_frame(1.0, 0, 256, true), 0);
    assert_eq!(advance_frame(1.0, 1, 256, false), 0);
    assert_eq!(advance_frame(1.0, 10, 0, true), 0);

    // Classic 25 Hz tick count.
    assert_eq!(ticks_for_animation(18, 256), 18);
    assert_eq!(ticks_for_animation(18, 128), 36);
}

#[test]
fn colors_and_randtransforms_parsing_and_composition() {
    let colors_txt = "Transform\tCode\nWhite\twhit\nLight Grey\tlgry\nCrystal Blue\tcblu\nCrystal Red\tcred\n";
    let mut rand_bytes = vec![0u8; RAND_TRANSFORM_COUNT * 256];
    for t in 0..RAND_TRANSFORM_COUNT {
        for i in 0..256usize {
            rand_bytes[t * 256 + i] = if i == 0 { 0 } else { ((i + t) % 255 + 1) as u8 };
        }
    }

    let table = LegacyColorTable::parse(colors_txt.as_bytes(), &rand_bytes).expect("parse colors");
    assert_eq!(table.color_index("whit"), Some(0));
    assert_eq!(table.color_index("CBLU"), Some(2));
    assert_eq!(table.color_index("3"), Some(3));
    assert_eq!(table.color_code(3), Some("cred"));
    assert_eq!(table.rand_transforms.tables.len(), RAND_TRANSFORM_COUNT);
    assert!(table.rand_transform(29).is_some());
    assert!(table.rand_transform(30).is_none());

    // Item transform paths (`1..=8`).
    assert_eq!(item_transform_palette_path(0), None);
    assert_eq!(
        item_transform_palette_path(1).as_deref(),
        Some("data/global/items/palette/grey.dat")
    );
    assert_eq!(
        item_transform_palette_path(8).as_deref(),
        Some("data/global/items/palette/invgreybrown.dat")
    );
    assert_eq!(item_transform_palette_path(9), None);

    // Palette composition preserves transparency index 0.
    let mut a = [0u8; 256];
    let mut b = [0u8; 256];
    for i in 1..256usize {
        a[i] = ((i % 254) + 1) as u8;
        b[i] = (255 - i).max(1) as u8;
    }
    let composed = LegacyColorTable::compose_tables(&a, &b);
    assert_eq!(composed[0], 0);
    assert_eq!(composed[10], b[a[10] as usize]);
}

#[test]
fn unit_visual_tint_states_and_state_table_priority() {
    let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
    let colors = LegacyColorTable::synthetic();

    let chill = UnitVisualTint::from_state(&pl2, UnitVisualState::Chilled);
    assert_eq!(chill.pl2_colorshift, Some(PL2_SHIFT_COLD));
    assert!(chill.palshift.is_some());
    assert!(!chill.translucent);

    let poison = UnitVisualTint::from_state(&pl2, UnitVisualState::Poisoned);
    assert_eq!(poison.pl2_colorshift, Some(PL2_SHIFT_POISON));
    assert!(poison.palshift.is_some());

    let fade = UnitVisualTint::from_state(&pl2, UnitVisualState::Fade);
    assert_eq!(fade.pl2_colorshift, Some(PL2_SHIFT_FADE));
    assert!(fade.translucent);
    assert_eq!(fade.blend_override, Some(LegacyBlendMode::Alpha50));

    let berserk = UnitVisualTint::from_state(&pl2, UnitVisualState::Berserk);
    assert_eq!(berserk.pl2_colorshift, Some(PL2_SHIFT_RED));

    let fanat = UnitVisualTint::from_state(&pl2, UnitVisualState::Fanaticism);
    assert_eq!(fanat.pl2_colorshift, Some(PL2_SHIFT_AMBER));

    // Combined states: Cold beats Poison, Fade keeps translucency, Enchant keeps weapon cred.
    let combined = UnitVisualTint::from_states(
        &pl2,
        &[
            UnitVisualState::Poisoned,
            UnitVisualState::Chilled,
            UnitVisualState::Fade,
            UnitVisualState::Enchant,
        ],
    );
    assert_eq!(combined.pl2_colorshift, Some(PL2_SHIFT_COLD));
    assert!(combined.translucent);
    assert_eq!(combined.blend_override, Some(LegacyBlendMode::Alpha50));
    assert_eq!(combined.weapon_color_index, Some(COLOR_INDEX_CRYSTAL_RED));

    // Corpse retention: frozen stays blue when keep_frozen == true, otherwise clears.
    let frozen_corpse = combined.for_corpse(true);
    assert_eq!(frozen_corpse.pl2_colorshift, Some(PL2_SHIFT_COLD));
    assert!(!frozen_corpse.translucent);
    let thawed_corpse = combined.for_corpse(false);
    assert!(thawed_corpse.palshift.is_none());

    // StateColorTable parsing from states.txt columns.
    let states_txt = concat!(
        "state\t*ID\tcolorpri\tcolorshift\titemtype\titemtrans\tmonstaydeath\n",
        "freeze\t1\t100\t108\t\t\t1\n",
        "poison\t2\t95\t104\t\t\t0\n",
        "cold\t11\t100\t108\t\t\t0\n",
        "enchant\t16\t0\t0\tweap\tcred\t0\n",
        "fade\t159\t80\t73\t\t\t0\n",
    );
    let st = StateColorTable::parse(states_txt.as_bytes()).expect("parse states.txt");
    let live = UnitVisualTint::from_state_ids(&pl2, &st, &colors, &[2, 16, 159], true);
    assert_eq!(live.pl2_colorshift, Some(104));
    assert!(live.translucent);
    assert_eq!(live.weapon_color_index, Some(COLOR_INDEX_CRYSTAL_RED));

    // Dead unit keeps freeze (monstaydeath=1) but drops poison (monstaydeath=0).
    let dead_poison = UnitVisualTint::from_state_ids(&pl2, &st, &colors, &[2], false);
    assert_eq!(dead_poison.pl2_colorshift, None);
    let dead_freeze = UnitVisualTint::from_state_ids(&pl2, &st, &colors, &[1, 2], false);
    assert_eq!(dead_freeze.pl2_colorshift, Some(108));
}

#[test]
fn monster_rank_tints_and_difficulty_utrans() {
    let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
    let colors = LegacyColorTable::synthetic();

    // Build an 8-table local palshift.dat with distinct entries.
    let mut local_tables = Vec::new();
    for t in 0..8usize {
        let mut tbl = [0u8; 256];
        for i in 1..256usize {
            tbl[i] = (((i + t * 13) % 255) + 1) as u8;
        }
        local_tables.push(tbl);
    }
    let palshift_dat = Arc::new(PalShift {
        tables: local_tables,
    });

    // Normal Fallen (TransLvl=0 -> selector 2) vs Carver (TransLvl=1 -> selector 3).
    assert_eq!(
        resolve_monster_shift_source(&MonsterTintRequest {
            rank: MonsterRank::Normal,
            trans_lvl: 0,
            ..Default::default()
        }),
        MonsterShiftSource::LocalPalShift(2)
    );
    assert_eq!(
        resolve_monster_shift_source(&MonsterTintRequest {
            rank: MonsterRank::Minion,
            trans_lvl: 1,
            ..Default::default()
        }),
        MonsterShiftSource::LocalPalShift(3)
    );

    // SuperUnique Rakanishu (Utrans=29 -> randtransforms[21]).
    assert_eq!(
        resolve_monster_shift_source(&MonsterTintRequest {
            rank: MonsterRank::SuperUnique,
            superunique_utrans: Some([29, 29, 29]),
            ..Default::default()
        }),
        MonsterShiftSource::RandTransform(21)
    );

    // SuperUnique Radament (Utrans=30 >= 30 -> fallback LocalPalShift(2)).
    assert_eq!(
        resolve_monster_shift_source(&MonsterTintRequest {
            rank: MonsterRank::SuperUnique,
            superunique_utrans: Some([30, 30, 30]),
            ..Default::default()
        }),
        MonsterShiftSource::LocalPalShift(2)
    );

    // Boss difficulty Utrans (Normal=2, Nightmare=3, Hell=4).
    for (diff, expected) in [(0u8, 2usize), (1, 3), (2, 4)] {
        assert_eq!(
            resolve_monster_shift_source(&MonsterTintRequest {
                rank: MonsterRank::Unique,
                no_unique_shift: true,
                difficulty: diff,
                class_utrans: [2, 3, 4],
                ..Default::default()
            }),
            MonsterShiftSource::LocalPalShift(expected)
        );
    }

    // Eligible Champion rolls either fallback 2 or randtransforms 9..30.
    let rolled = roll_elite_selector(42, 7);
    assert!(rolled == 2 || (9..30).contains(&rolled));

    // Ghostly Champion gets Alpha50 translucency + palette shift.
    let ghostly = UnitVisualTint::for_monster(
        &MonsterTintRequest {
            rank: MonsterRank::Champion,
            unit_id: 100,
            name_seed: 3,
            ghostly_champion: true,
            ..Default::default()
        },
        Some(&palshift_dat),
        &colors,
        &pl2,
        &[UnitVisualState::Chilled],
    );
    assert!(ghostly.palshift.is_some());
    assert!(ghostly.translucent);
    assert_eq!(ghostly.blend_override, Some(LegacyBlendMode::Alpha50));
    assert_eq!(ghostly.pl2_colorshift, Some(PL2_SHIFT_COLD));
}

#[test]
fn hero_equipment_resolver_all_seven_classes() {
    let resolver = synthetic_resolver();
    let colors = LegacyColorTable::synthetic();
    let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());

    assert_eq!(armor_tier_code(0), "lit");
    assert_eq!(armor_tier_code(1), "med");
    assert_eq!(armor_tier_code(2), "hvy");

    // 1. Amazon with bow -> `bow` weapon class, bow mounted in `Lh`, circlet hides head override.
    let ama = resolver.resolve_hero(
        ClassicHeroClass::Amazon,
        &[
            EquippedItem::new(EquipSlot::Head, "ci0").with_color("cblu"),
            EquippedItem::new(EquipSlot::Torso, "brs").with_color("dpur"),
            EquippedItem::new(EquipSlot::RightArm, "sbw"),
        ],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(ama.weapon_class, "bow");
    assert_eq!(ama.component(Component::Hd).unwrap().code, "lit");
    assert_eq!(ama.component(Component::Lh).unwrap().code, "sbw");
    assert_eq!(ama.component(Component::Tr).unwrap().code, "hvy");
    assert_eq!(ama.component(Component::Ra).unwrap().code, "med");
    assert!(ama.component(Component::Tr).unwrap().palshift.is_some());

    // 2. Sorceress with Short Staff (`sst` -> alternategfx `bst`) -> `stf`, plus Enchant weapon tint.
    let enchant = UnitVisualTint::from_state(&pl2, UnitVisualState::Enchant);
    let sorc = resolver.resolve_hero(
        ClassicHeroClass::Sorceress,
        &[
            EquippedItem::new(EquipSlot::Head, "cap").with_color("cgrn"),
            EquippedItem::new(EquipSlot::RightArm, "sst"),
        ],
        &colors,
        Some(&pl2),
        Some(&enchant),
    );
    assert_eq!(sorc.weapon_class, "stf");
    assert_eq!(sorc.component(Component::Rh).unwrap().code, "bst");
    assert_eq!(sorc.component(Component::Hd).unwrap().code, "cap");
    assert!(sorc.component(Component::Rh).unwrap().palshift.is_some());

    // 3. Necromancer with Wand in LeftArm + Shrunken Head in RightArm -> lone weapon mounts in `Rh`.
    let necro = resolver.resolve_hero(
        ClassicHeroClass::Necromancer,
        &[
            EquippedItem::new(EquipSlot::RightArm, "ne1"),
            EquippedItem::new(EquipSlot::LeftArm, "wnd"),
        ],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(necro.weapon_class, "1hs");
    assert_eq!(necro.component(Component::Rh).unwrap().code, "wnd");
    assert_eq!(necro.component(Component::Sh).unwrap().code, "ne1");
    assert!(necro.component(Component::Lh).is_none());

    // 4. Paladin with Hand Axe + Targe + Full Plate Mail (`plt` -> all `hvy`).
    let pal = resolver.resolve_hero(
        ClassicHeroClass::Paladin,
        &[
            EquippedItem::new(EquipSlot::Torso, "plt"),
            EquippedItem::new(EquipSlot::RightArm, "hax"),
            EquippedItem::new(EquipSlot::LeftArm, "pa1"),
        ],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(pal.weapon_class, "1hs");
    assert_eq!(pal.component(Component::Tr).unwrap().code, "hvy");
    assert_eq!(pal.component(Component::Lg).unwrap().code, "hvy");
    assert_eq!(pal.component(Component::Sh).unwrap().code, "pa1");

    // 5. Barbarian: lone 1or2handed sword -> `2hs`; with shield -> `1hs`; dual-wield -> `1ss` / `1js`.
    let barb_2h = resolver.resolve_hero(
        ClassicHeroClass::Barbarian,
        &[EquippedItem::new(EquipSlot::RightArm, "2hs")],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(barb_2h.weapon_class, "2hs");
    assert_eq!(barb_2h.component(Component::Rh).unwrap().code, "gsd");

    let barb_1h_sh = resolver.resolve_hero(
        ClassicHeroClass::Barbarian,
        &[
            EquippedItem::new(EquipSlot::RightArm, "2hs"),
            EquippedItem::new(EquipSlot::LeftArm, "buc"),
        ],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(barb_1h_sh.weapon_class, "1hs");

    let barb_dual = resolver.resolve_hero(
        ClassicHeroClass::Barbarian,
        &[
            EquippedItem::new(EquipSlot::RightArm, "hax"),
            EquippedItem::new(EquipSlot::LeftArm, "spc"),
        ],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(barb_dual.weapon_class, "1js");
    assert_eq!(barb_dual.component(Component::Rh).unwrap().code, "hax");
    assert_eq!(barb_dual.component(Component::Lh).unwrap().code, "spc");

    // 6. Druid with Pike (`2ht`) and Crossbow (`xbw` fills Rh + Lh).
    let druid_pike = resolver.resolve_hero(
        ClassicHeroClass::Druid,
        &[EquippedItem::new(EquipSlot::RightArm, "pik")],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(druid_pike.weapon_class, "2ht");

    let druid_xbw = resolver.resolve_hero(
        ClassicHeroClass::Druid,
        &[EquippedItem::new(EquipSlot::RightArm, "lxb")],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(druid_xbw.weapon_class, "xbw");
    assert_eq!(druid_xbw.component(Component::Rh).unwrap().code, "lxb");
    assert_eq!(druid_xbw.component(Component::Lh).unwrap().code, "lxb");

    // 7. Assassin: single claw `ht1` vs dual claws `ht2`.
    let sin_1 = resolver.resolve_hero(
        ClassicHeroClass::Assassin,
        &[EquippedItem::new(EquipSlot::RightArm, "ktr")],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(sin_1.weapon_class, "ht1");

    let sin_2 = resolver.resolve_hero(
        ClassicHeroClass::Assassin,
        &[
            EquippedItem::new(EquipSlot::RightArm, "ktr"),
            EquippedItem::new(EquipSlot::LeftArm, "ktr"),
        ],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(sin_2.weapon_class, "ht2");
    assert_eq!(sin_2.component(Component::Rh).unwrap().code, "ktr");
    assert_eq!(sin_2.component(Component::Lh).unwrap().code, "ktr");
}

#[test]
fn hirelings_summons_bosses_shadow_and_corpse_modes() {
    let resolver = synthetic_resolver();
    let colors = LegacyColorTable::synthetic();
    let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());

    // Hirelings resolve tokens, weapon classes, and allowed DCC codes.
    let rogue = resolver.resolve_hireling(
        HirelingKind::Act1Rogue,
        &[EquippedItem::new(EquipSlot::Torso, "plt").with_color("cblu")],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(rogue.token, "rg");
    assert_eq!(rogue.component(Component::Tr).unwrap().code, "hvy");
    assert!(rogue.cast_shadow);

    let act2 = resolver.resolve_hireling(HirelingKind::Act2DesertGuard, &[], &colors, Some(&pl2), None);
    assert_eq!(act2.token, "gu");
    assert_eq!(act2.component(Component::Rh).unwrap().code, "spr");

    let act3 = resolver.resolve_hireling(HirelingKind::Act3IronWolf, &[], &colors, Some(&pl2), None);
    assert_eq!(act3.token, "iw");
    assert_eq!(act3.component(Component::Sh).unwrap().code, "ksh");

    let act5 = resolver.resolve_hireling(
        HirelingKind::Act5Barbarian1H,
        &[EquippedItem::new(EquipSlot::RightArm, "2hs")],
        &colors,
        Some(&pl2),
        None,
    );
    assert_eq!(act5.token, "5a");
    assert_eq!(act5.weapon_class, "2hs");

    // Summons: Shadow Warrior uses chars/ai with Alpha50 and Shadow=0 in monstats2.
    let shadow = resolver.resolve_summon(SummonKind::ShadowWarrior, None, &colors, Some(&pl2), None);
    assert_eq!(shadow.category, "chars");
    assert_eq!(shadow.token, "ai");
    assert_eq!(shadow.weapon_class, "ht2");
    assert_eq!(shadow.blend_override, Some(LegacyBlendMode::Alpha50));
    assert!(!shadow.cast_shadow);

    let valk = resolver.resolve_summon(SummonKind::Valkyrie, None, &colors, Some(&pl2), None);
    assert_eq!(valk.category, "monsters");
    assert_eq!(valk.token, "vk");
    assert_eq!(valk.weapon_class, "hth");

    let skel = resolver.resolve_summon(SummonKind::Skeleton, None, &colors, Some(&pl2), None);
    assert_eq!(skel.category, "monsters");
    assert_eq!(skel.token, "sk");
    assert!(skel.cast_shadow);

    // Monster Shadow=1 and multi-part choices (`nil` becomes empty code).
    assert!(resolver.monster_casts_shadow("fallen1"));
    assert!(resolver.monster_casts_shadow("diablo"));
    assert!(!resolver.monster_casts_shadow("shadowwarrior"));

    let mut choices = [0u8; Component::COUNT];
    choices[Component::Sh as usize] = 1; // "nil"
    let fallen = resolver
        .resolve_monster(
            "fallen1",
            MonsterRank::Normal,
            0,
            None,
            1,
            0,
            false,
            Some(&choices),
            None,
            &colors,
            &pl2,
            &[],
        )
        .expect("resolve fallen1");
    assert_eq!(fallen.component(Component::Sh).unwrap().code, "");
    assert_eq!(fallen.corpse_mode(), MODE_DEAD);

    let diablo = resolver
        .resolve_monster(
            "diablo",
            MonsterRank::Unique,
            2,
            None,
            243,
            0,
            false,
            None,
            None,
            &colors,
            &pl2,
            &[],
        )
        .expect("resolve diablo");
    assert_eq!(diablo.token, "di");
    assert_eq!(diablo.corpse_mode(), MODE_DEATH);
    assert!(diablo.components.len() >= 5);

    // Corpse animation progression: DT -> DD when supported, else DT final frame hold.
    let mut anim = AnimDataTable::new();
    anim.insert(make_record("FADTHTH", 20, 256, &[])); // 0.8s
    anim.insert(make_record("FADDHTH", 1, 256, &[]));
    anim.insert(make_record("DIDTHTH", 25, 256, &[])); // 1.0s, no DD

    let fa_mid = resolve_corpse_animation(&anim, "fa", "hth", true, 0.20);
    assert_eq!(
        fa_mid,
        CorpseAnimation::Dying {
            mode: MODE_DEATH,
            frame: 5,
            finished: false
        }
    );
    let fa_rest = resolve_corpse_animation(&anim, "fa", "hth", true, 1.50);
    assert_eq!(
        fa_rest,
        CorpseAnimation::RestingCorpse {
            mode: MODE_DEAD,
            frame: 0
        }
    );

    let di_rest = resolve_corpse_animation(&anim, "di", "hth", false, 5.0);
    assert_eq!(
        di_rest,
        CorpseAnimation::RestingCorpse {
            mode: MODE_DEATH,
            frame: 24
        }
    );

    // DC6-to-DCC adapter preserves top-left draw_origin and pixel data (for DC6 boss layers like Mephisto).
    let dc6 = Dc6 {
        version: 6,
        flags: 1,
        encoding: 0,
        termination: [0xEE; 4],
        directions: 1,
        frames_per_direction: 1,
        frames: vec![Dc6Frame {
            flip: false,
            width: 2,
            height: 3,
            offset_x: -1,
            offset_y: 2,
            pixels: vec![1, 2, 3, 4, 5, 6],
        }],
    };
    let dcc = dc6_to_dcc(&dc6);
    assert_eq!(dcc.direction_count(), 1);
    assert_eq!(dcc.frames_per_direction, 1);
    let f = dcc.frame(0, 0).expect("converted frame");
    assert_eq!((f.width, f.height), (2, 3));
    assert_eq!((f.offset_x, f.offset_y), (-1, -1)); // draw_origin: offset_y - height = 2 - 3 = -1
    assert_eq!(f.pixels, vec![1, 2, 3, 4, 5, 6]);
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_anim_data_hero_monster_boss_cofs() {
    let gf = gamefiles::require();
    let table = AnimDataTable::load_from_gamefiles(gf).expect("load AnimData.d2 from CASC");
    assert!(
        table.len() > 2000,
        "expected > 2000 classic COF records in AnimData.d2, got {}",
        table.len()
    );

    // Verify all 7 classic hero classes have town-neutral, walk, attack, cast, death, and dead records.
    for class in ClassicHeroClass::ALL {
        let tok = class.token();
        for mode in ["tn", "nu", "wl", "a1", "sc", "dt", "dd"] {
            let rec = table
                .get_unit(tok, mode, "hth")
                .unwrap_or_else(|| panic!("missing AnimData record {tok}{mode}hth"));
            assert!(
                rec.frames_per_dir >= 1,
                "{tok}{mode}hth has zero frames_per_dir"
            );
            assert!(
                rec.anim_speed >= 1,
                "{tok}{mode}hth has zero anim_speed"
            );
        }
        // Attack and cast records must contain at least one action/trigger frame.
        let a1 = table.get_unit(tok, "a1", "hth").unwrap();
        assert!(
            !a1.action_frames().is_empty(),
            "expected action trigger frame on {tok}a1hth"
        );
        let sc = table.get_unit(tok, "sc", "hth").unwrap();
        assert!(
            !sc.action_frames().is_empty(),
            "expected cast trigger frame on {tok}schth"
        );
    }

    // Verify iconic monster and Act Boss COFs and triggers.
    for (cof, expect_action) in [
        ("FAA1HTH", true),
        ("FANUHTH", false),
        ("FADTHTH", false),
        ("FADDHTH", false),
        ("SKNUHTH", false),
        ("SKA1HTH", true),
        ("DIS1HTH", true),
        ("DIWLHTH", false),
        ("DIDTHTH", false),
        ("ANNUHTH", false),
        ("ANA1HTH", true),
        ("DUNUHTH", false),
        ("MENUHTH", false),
    ] {
        let rec = table
            .get(cof)
            .unwrap_or_else(|| panic!("missing AnimData record {cof}"));
        assert!(rec.frames_per_dir > 0, "{cof} frames_per_dir == 0");
        assert!(rec.anim_speed > 0, "{cof} anim_speed == 0");
        if expect_action {
            assert!(
                !rec.action_frames().is_empty(),
                "expected action trigger frame on {cof}"
            );
        }
    }

    // Verify real Diablo fire nova action tag (DIS1HTH has missile event flag == 2).
    let dis1 = table.get("dis1hth").expect("DIS1HTH");
    assert!(
        dis1.action_frames().iter().any(|&(_, flag)| flag == 2),
        "expected missile trigger flag 2 on DIS1HTH, got {:?}",
        dis1.action_frames()
    );
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_colors_randtransforms_palshift_and_pl2_shifts() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();

    let colors =
        LegacyColorTable::load_from_gamefiles(&cache, gf).expect("load colors + randtransforms");
    assert_eq!(colors.entries().len(), COLOR_COUNT);
    assert_eq!(colors.color_index("whit"), Some(0));
    assert_eq!(colors.color_index("cblu"), Some(6));
    assert_eq!(colors.color_index("cred"), Some(9));
    assert_eq!(colors.color_index("cgrn"), Some(12));
    assert_eq!(colors.color_index("dpur"), Some(18));
    assert_eq!(colors.color_index("bwht"), Some(20));
    assert_eq!(colors.rand_transforms.tables.len(), RAND_TRANSFORM_COUNT);

    // All 8 classic item palette .dat files must load with 21 tables each.
    for class in 1..=8u8 {
        let ps = colors
            .item_palette(class)
            .unwrap_or_else(|| panic!("missing item palette class {class}"));
        assert_eq!(
            ps.tables.len(),
            COLOR_COUNT,
            "item palette class {class} expected {COLOR_COUNT} tables"
        );
        assert!(colors.item_palshift(class, "dpur").is_some());
    }

    // Verify Act 1 pal.pl2 state shifts match expected cold (blue), poison (green), red, fade.
    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");

    let mean_rgb = |shift: u8| -> (f64, f64, f64) {
        let tbl = LegacyColorTable::pl2_state_shift_table(&pl2, shift).expect("valid shift");
        let (mut sr, mut sg, mut sb, mut count) = (0.0, 0.0, 0.0, 0.0);
        for i in 1..256usize {
            let [r, g, b] = pl2.base_palette.rgb(i as u8);
            // Sample mid-bright neutral pixels so hue shifts are unmistakably measurable.
            if r.abs_diff(g) <= 24 && g.abs_diff(b) <= 24 && r >= 80 && r <= 220 {
                let mapped = tbl[i];
                let [mr, mg, mb] = pl2.base_palette.rgb(mapped);
                sr += f64::from(mr);
                sg += f64::from(mg);
                sb += f64::from(mb);
                count += 1.0;
            }
        }
        assert!(count > 0.0, "expected neutral palette entries in act1");
        (sr / count, sg / count, sb / count)
    };

    let (cr, cg, cb) = mean_rgb(PL2_SHIFT_COLD);
    assert!(
        cb > cr && cb > cg,
        "PL2_SHIFT_COLD ({PL2_SHIFT_COLD}) should tint blue, got RGB ({cr:.1}, {cg:.1}, {cb:.1})"
    );
    let (pr, pg, pb) = mean_rgb(PL2_SHIFT_POISON);
    assert!(
        pg > pr && pg > pb,
        "PL2_SHIFT_POISON ({PL2_SHIFT_POISON}) should tint green, got RGB ({pr:.1}, {pg:.1}, {pb:.1})"
    );
    let (rr, rg, rb) = mean_rgb(PL2_SHIFT_RED);
    assert!(
        rr > rg && rr > rb,
        "PL2_SHIFT_RED ({PL2_SHIFT_RED}) should tint red, got RGB ({rr:.1}, {rg:.1}, {rb:.1})"
    );

    // Load real states.txt and Fallen palshift.dat.
    let states = StateColorTable::load_from_gamefiles(gf).expect("load states.txt");
    let live_cold_poison = UnitVisualTint::from_state_ids(&pl2, &states, &colors, &[2, 11], true);
    assert_eq!(live_cold_poison.pl2_colorshift, Some(PL2_SHIFT_COLD));

    let fa_ps = cache
        .load_palshift(gf, "data/global/monsters/fa/cof/palshift.dat")
        .expect("load fallen palshift.dat");
    assert!(
        fa_ps.tables.len() >= 8,
        "expected >= 8 tables in fallen palshift.dat, got {}",
        fa_ps.tables.len()
    );

    let rakanishu = UnitVisualTint::for_monster(
        &MonsterTintRequest {
            rank: MonsterRank::SuperUnique,
            trans_lvl: 1,
            superunique_utrans: Some([29, 29, 29]),
            ..Default::default()
        },
        Some(&fa_ps),
        &colors,
        &pl2,
        &[],
    );
    assert_eq!(rakanishu.palshift.as_ref().map(|p| p.table_index), Some(21));
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_hero_equipment_all_seven_classes_hirelings_summons_and_bosses() {
    let gf = gamefiles::require();
    let cache = LegacyAssetCache::new();
    let resolver = HeroEquipmentResolver::load_from_gamefiles(gf).expect("load resolver from CASC");
    let colors =
        LegacyColorTable::load_from_gamefiles(&cache, gf).expect("load colors + randtransforms");
    let pl2 = cache
        .load_pl2(gf, "data/global/palette/act1/pal.pl2")
        .expect("load act1 pal.pl2");
    let anim = AnimDataTable::load_from_gamefiles(gf).expect("load AnimData.d2");

    assert!(resolver.item_count() > 500, "expected > 500 items");
    assert!(resolver.monster_count() > 700, "expected > 700 monsters");

    // Verify all 7 classic hero classes resolve real equipment and load real COF + DCC layers from CASC.
    let hero_loadouts: [(ClassicHeroClass, &[(&str, EquipSlot, Option<&str>)], &str); 7] = [
        (
            ClassicHeroClass::Amazon,
            &[
                ("qui", EquipSlot::Torso, Some("cblu")),
                ("sbw", EquipSlot::RightArm, None),
            ],
            "bow",
        ),
        (
            ClassicHeroClass::Sorceress,
            &[
                ("cap", EquipSlot::Head, Some("cgrn")),
                ("uth", EquipSlot::Torso, Some("dpur")),
                ("sst", EquipSlot::RightArm, None),
            ],
            "stf",
        ),
        (
            ClassicHeroClass::Necromancer,
            &[
                ("qui", EquipSlot::Torso, None),
                ("wnd", EquipSlot::RightArm, None),
                ("ne1", EquipSlot::LeftArm, None),
            ],
            "1hs",
        ),
        (
            ClassicHeroClass::Paladin,
            &[
                ("plt", EquipSlot::Torso, Some("lgld")),
                ("hax", EquipSlot::RightArm, None),
                ("pa1", EquipSlot::LeftArm, None),
            ],
            "1hs",
        ),
        (
            ClassicHeroClass::Barbarian,
            &[
                ("brs", EquipSlot::Torso, Some("dred")),
                ("hax", EquipSlot::RightArm, None),
                ("hax", EquipSlot::LeftArm, None),
            ],
            "1ss",
        ),
        (
            ClassicHeroClass::Druid,
            &[
                ("qui", EquipSlot::Torso, None),
                ("pik", EquipSlot::RightArm, None),
            ],
            "2ht",
        ),
        (
            ClassicHeroClass::Assassin,
            &[
                ("qui", EquipSlot::Torso, None),
                ("ktr", EquipSlot::RightArm, None),
                ("ktr", EquipSlot::LeftArm, None),
            ],
            "ht2",
        ),
    ];

    for (class, items, expected_wc) in hero_loadouts {
        let eq: Vec<EquippedItem> = items
            .iter()
            .map(|&(code, slot, col)| {
                let mut item = EquippedItem::new(slot, code);
                if let Some(c) = col {
                    item = item.with_color(c);
                }
                item
            })
            .collect();
        let plan = resolver.resolve_hero_plan(class, &eq, &colors, Some(&pl2), None);
        assert_eq!(
            plan.weapon_class, expected_wc,
            "class {class:?} expected weapon class {expected_wc}, got {}",
            plan.weapon_class
        );
        let actor = plan
            .load_actor(&cache, gf, "tn")
            .unwrap_or_else(|e| panic!("load {class:?} tn {}: {e}", plan.weapon_class));
        assert!(
            actor.attached_layer_count() >= 4,
            "class {class:?} expected >= 4 attached DCC layers, got {}",
            actor.attached_layer_count()
        );
    }

    // Verify all classic hirelings resolve and load real COF + DCC layers from CASC.
    for kind in HirelingKind::ALL {
        let plan = resolver.resolve_hireling(
            kind,
            &[EquippedItem::new(EquipSlot::Torso, "plt").with_color("cblu")],
            &colors,
            Some(&pl2),
            None,
        );
        let actor = plan
            .load_actor(&cache, gf, "nu")
            .unwrap_or_else(|e| panic!("load hireling {kind:?} ({} {}): {e}", plan.token, plan.weapon_class));
        assert!(
            actor.attached_layer_count() >= 1,
            "hireling {kind:?} had 0 attached DCC layers"
        );
    }

    // Verify core summons resolve and load real COF + DCC layers from CASC.
    for kind in [
        SummonKind::Skeleton,
        SummonKind::ClayGolem,
        SummonKind::BloodGolem,
        SummonKind::IronGolem,
        SummonKind::FireGolem,
        SummonKind::SpiritWolf,
        SummonKind::DireWolf,
        SummonKind::Grizzly,
        SummonKind::Valkyrie,
        SummonKind::ShadowWarrior,
    ] {
        let plan = resolver.resolve_summon(kind, None, &colors, Some(&pl2), None);
        let actor = plan
            .load_actor(&cache, gf, "nu")
            .unwrap_or_else(|e| panic!("load summon {kind:?} ({} {}): {e}", plan.token, plan.weapon_class));
        assert!(
            actor.attached_layer_count() >= 1,
            "summon {kind:?} had 0 attached DCC layers"
        );
    }

    // Verify Act Bosses (multi-part + Shadow=1 + difficulty Utrans + corpse mode).
    for boss_id in ["andariel", "duriel", "mephisto", "diablo", "baalcrab"] {
        let entry = resolver
            .monster_by_id(boss_id)
            .unwrap_or_else(|| panic!("missing boss {boss_id} in monstats"));
        assert_eq!(entry.utrans, [2, 3, 4], "boss {boss_id} expected Utrans [2, 3, 4]");
        let ps_path = format!("data/global/monsters/{}/cof/palshift.dat", entry.token);
        let ps = gf.contains(&ps_path).then(|| cache.load_palshift(gf, &ps_path).ok()).flatten();
        let plan = resolver
            .resolve_monster(
                boss_id,
                MonsterRank::Unique,
                2,
                None,
                entry.class_id,
                0,
                false,
                None,
                ps.as_ref(),
                &colors,
                &pl2,
                &[],
            )
            .expect("resolve boss");
        let actor = plan
            .load_actor(&cache, gf, "nu")
            .unwrap_or_else(|e| panic!("load boss {boss_id} ({} {}): {e}", plan.token, plan.weapon_class));
        assert!(
            actor.attached_layer_count() >= 1,
            "boss {boss_id} had 0 attached DCC layers"
        );

        let corpse = resolve_corpse_animation(&anim, &plan.token, &plan.weapon_class, plan.has_dead_mode, 30.0);
        assert!(
            matches!(corpse, CorpseAnimation::RestingCorpse { .. }),
            "boss {boss_id} expected RestingCorpse after 30s, got {corpse:?}"
        );
    }

    // Verify Fallen Shadow=1 and DT -> DD resting corpse transition against real AnimData.d2.
    let fallen = resolver.monster_by_id("fallen1").expect("fallen1");
    assert!(fallen.casts_shadow(), "fallen1 expected Shadow=1");
    assert!(fallen.has_death_mode && fallen.has_dead_mode, "fallen1 expected mDT=1 and mDD=1");
    let fa_corpse = resolve_corpse_animation(&anim, &fallen.token, &fallen.base_w, fallen.has_dead_mode, 10.0);
    assert_eq!(
        fa_corpse,
        CorpseAnimation::RestingCorpse {
            mode: MODE_DEAD,
            frame: 0
        }
    );
}
