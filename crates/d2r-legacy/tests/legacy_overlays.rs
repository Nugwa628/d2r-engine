//! Unit and installed D2R CASC tests for classic 2D overlays, states, skills,
//! shrines, and portals (`d2r_legacy::overlays`).

use d2r_assets::gamefiles;
use d2r_legacy::cache::LegacyAssetCache;
use d2r_legacy::dc6::{Dc6, Dc6Frame};
use d2r_legacy::overlays::{
    overlay_sprite_candidates, LegacyOverlayDef, LegacyOverlayResolver, LegacyOverlayTable,
    LegacyPortalKind, LegacyPortalPhase, LegacyShrineKind, LegacySkillOverlayMap, LegacyStateTable,
    OverlayDrawCall,
};
use d2r_legacy::renderer::{LegacyActorSprite, LegacyBlendMode};
use std::sync::Arc;

fn sample_overlay_tsv() -> &'static str {
    concat!(
        "overlay\t*ID\tFilename\tPreDraw\t1ofN\tXoffset\tYoffset\tHeight1\tHeight2\tHeight3\tHeight4\tAnimRate\tLoopWaitTime\tTrans\tInitRadius\tRadius\tRed\tGreen\tBlue\tDir\tNumDirections\tLocalBlood\tCharacter\tNoDraw\n",
        "null\t0\tnull\t0\t1\t0\t0\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tcommon\t0\n",
        "aura_might_front\t11\tAuraMightFront\t0\t1\t4\t-2\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tpaladin\t0\n",
        "aura_might_back\t12\tAuraMightBack\t1\t1\t4\t0\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tpaladin\t0\n",
        "doubledamage1\t54\timpacting01\t0\t3\t0\t0\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tcommon\t0\n",
        "doubledamage2\t55\timpacting02\t0\t2\t0\t0\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tcommon\t0\n",
        "doubledamage3\t56\timpacting03\t0\t1\t0\t0\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tcommon\t0\n",
        "energyshield\t86\tManaShieldBall\t0\t1\t0\t-20\t10\t20\t30\t40\t8\t0\t5\t0\t0\t255\t255\t255\t0\t1\t0\tsorceress\t0\n",
        "curseamplifydamage\t128\tCurseAmplifyDamageEffect\t0\t1\t0\t0\t0\t0\t0\t0\t16\t0\t3\t1\t6\t255\t64\t64\t0\t1\t0\tnecro\t0\n",
        "tentacleheadbloodripple\t157\tBloodRipple\t0\t1\t0\t0\t0\t0\t0\t0\t16\t0\t8\t0\t0\t255\t255\t255\t0\t1\t1\tmonster\t0\n",
        "whirlwind\t167\tBAWhirlwind01\t0\t1\t0\t0\t0\t0\t0\t0\t16\t0\t0\t0\t0\t255\t255\t255\t0\t1\t0\tbarbarian\t0\n",
        "hidden_marker\t189\tHiddenSprite\t0\t1\t0\t0\t0\t0\t0\t0\t16\t0\t3\t0\t0\t255\t255\t255\t0\t1\t0\tcommon\t1\n",
        "Expansion\txxx\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\n",
        "cyclonearmor1front\t207\tExpansion\\CycloneArmorAFront\t0\t1\t0\t0\t0\t0\t0\t0\t16\t4000\t3\t0\t0\t0\t0\t0\t2\t4\t1\tdruid\t0\n",
    )
}

fn sample_states_tsv() -> &'static str {
    concat!(
        "state\t*ID\tnosend\taura\tcurse\tactive\tdisguise\tattblue\tdamblue\tarmblue\tshatter\tgreen\tnooverlays\toverlay1\toverlay2\toverlay3\toverlay4\tpgsvoverlay\tcastoverlay\tremoverlay\titemtrans\tcolorshift\tlight-r\tlight-g\tlight-b\n",
        "none\t0\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\n",
        "freeze\t1\t\t\t\t\t\t\t\t\t1\t\t\t\t\t\t\t\t\t\t\t108\t150\t215\t255\n",
        "poison\t2\t\t\t\t\t\t\t\t\t\t1\t\t\t\t\t\t\tpoisonhit\t\t\t104\t128\t255\t128\n",
        "amplifydamage\t9\t\t\t1\t\t\t\t\t\t\t\t\tcurseamplifydamage\t\t\t\t\tcurse_hit\t\t\t\t\t\t\n",
        "enchant\t16\t\t\t\t\t\t1\t\t\t\t\t\t\t\t\t\t\tenchant\t\tcred\t\t\t\t\n",
        "energyshield\t30\t\t\t\t\t\t\t\t\t\t\t\tenergyshield\t\t\t\t\t\t\t\t\t\t\t\n",
        "might\t33\t\t1\t\t\t\t\t1\t\t\t\t\taura_might_front\taura_might_back\t\t\t\t\t\t\t\t\t\t\n",
        "shiverarmor\t88\t\t\t\t1\t\t\t\t1\t\t\t\tshiverarmor\t\t\t\t\t\t\t\t\t\t\t\n",
        "shrine_experience\t137\t\t\t1\t\t\t\t\t\t\t\t\tshrine_experience\tshrine_shimmer00\t\t\t\t\t\t\t\t\t\t\n",
        "wolf\t139\t1\t\t\t\t1\t1\t\t\t\t\t1\twolf_unused\t\t\t\tpgsv_wolf\twolf_into\twolf_out\tcgrn\t\t\t\t\n",
    )
}

fn sample_skills_tsv() -> &'static str {
    concat!(
        "skill\t*Id\tsrvoverlay\taurastate\tauratargetstate\tpassivestate\ttgtoverlay\tprgoverlay\tcastoverlay\tcltoverlaya\tcltoverlayb\n",
        "Shiver Armor\t50\t\tshiverarmor\t\t\t\t\tice_cast_2\tshiverarmor_hit\t\n",
        "Enchant\t52\t\tenchant\t\t\t\t\t\t\t\n",
        "Teleport\t54\t\t\t\t\t\t\tteleport\t\t\n",
        "Amplify Damage\t66\t\t\tamplifydamage\t\t\t\t\t\t\n",
        "Might\t98\t\tmight\tmight\t\t\t\t\t\t\n",
        "Blessed Aim\t108\tsrv_aim\tblessedaim\tblessedaim\tpenetrate\ttgt_aim\tprg_aim\tcast_aim\tclt_a\tclt_b\n",
    )
}

fn draw_call_opaque_pixels(call: &OverlayDrawCall) -> usize {
    match &call.sprite {
        LegacyActorSprite::Dcc {
            sprite,
            direction,
            frame,
            ..
        } => sprite
            .frame(*direction, *frame)
            .map_or(0, |f| f.pixels.iter().filter(|&&p| p != 0).count()),
        LegacyActorSprite::Dc6 {
            sprite,
            direction,
            frame,
            ..
        } => sprite
            .frame(*direction, *frame)
            .map_or(0, |f| f.pixels.iter().filter(|&&p| p != 0).count()),
        LegacyActorSprite::Composite {
            actor,
            direction,
            frame,
        } => actor
            .ordered_layers(*direction, *frame)
            .iter()
            .map(|l| l.frame.pixels.iter().filter(|&&p| p != 0).count())
            .sum(),
    }
}

fn sprite_total_opaque_pixels(sprite: &LegacyActorSprite) -> usize {
    match sprite {
        LegacyActorSprite::Dcc {
            sprite, direction, ..
        } => (0..sprite.frames_per_direction as usize)
            .filter_map(|f| sprite.frame(*direction, f))
            .map(|f| f.pixels.iter().filter(|&&p| p != 0).count())
            .sum(),
        LegacyActorSprite::Dc6 {
            sprite, direction, ..
        } => (0..sprite.frames_per_direction as usize)
            .filter_map(|f| sprite.frame(*direction, f))
            .map(|f| f.pixels.iter().filter(|&&p| p != 0).count())
            .sum(),
        LegacyActorSprite::Composite {
            actor,
            direction,
            frame,
        } => actor
            .ordered_layers(*direction, *frame)
            .iter()
            .map(|l| l.frame.pixels.iter().filter(|&&p| p != 0).count())
            .sum(),
    }
}

#[test]
fn overlay_table_parses_all_fields_and_skips_expansion_separator() {
    let table = LegacyOverlayTable::from_tsv(sample_overlay_tsv()).expect("parse overlay TSV");
    assert_eq!(table.len(), 12, "Expansion separator row must be skipped");
    assert!(!table.is_empty());

    let null_def = table.by_name("NULL").expect("case-insensitive null");
    assert!(!null_def.is_drawable());
    assert!(null_def.sprite_candidates().is_empty());

    let hidden = table.by_name("hidden_marker").expect("hidden_marker");
    assert!(hidden.no_draw);
    assert!(!hidden.is_drawable());

    let might_front = table.by_id(11).expect("might front by id");
    assert_eq!(might_front.name, "aura_might_front");
    assert!(!might_front.pre_draw);
    assert_eq!(might_front.blend_mode, LegacyBlendMode::Additive);
    assert_eq!(might_front.offset(), [4, -2]);
    assert_eq!(might_front.character, "paladin");
    assert_eq!(
        might_front.sprite_candidates(),
        vec![
            "data/global/overlays/auramightfront.dcc",
            "data/global/overlays/auramightfront.dc6",
        ]
    );

    let might_back = table.by_name("aura_might_back").expect("might back");
    assert!(might_back.pre_draw);

    let es = table.by_name("energyshield").expect("energyshield");
    assert_eq!(es.trans, 5);
    assert_eq!(es.blend_mode, LegacyBlendMode::Opaque);
    assert_eq!(es.heights, [10, 20, 30, 40]);
    assert_eq!(es.fps(), 8.0);

    let ww = table.by_name("whirlwind").expect("whirlwind");
    assert_eq!(ww.blend_mode, LegacyBlendMode::Alpha25);

    let ripple = table.by_name("tentacleheadbloodripple").expect("ripple");
    assert_eq!(ripple.blend_mode, LegacyBlendMode::MaxComponent);
    assert_eq!(ripple.local_blood, 1);

    let amp = table.by_name("curseamplifydamage").expect("amp");
    assert_eq!(amp.init_radius, 1);
    assert_eq!(amp.radius, 6);
    assert_eq!(amp.light_radius(), 6.0);
    assert!((amp.light_radius_at(0.5) - 3.5).abs() < 1e-5);
    assert!((amp.light_rgb()[0] - 1.0).abs() < 1e-5);
    assert!((amp.light_rgb()[1] - 64.0 / 255.0).abs() < 1e-5);

    let cyc = table.by_id(207).expect("cyclonearmor1front");
    assert_eq!(cyc.dir, 2);
    assert_eq!(cyc.num_directions, 4);
    assert_eq!(cyc.loop_wait_time, 4000);
    assert_eq!(cyc.local_blood, 1);
    assert_eq!(
        cyc.sprite_candidates(),
        vec![
            "data/global/overlays/expansion/cyclonearmorafront.dcc",
            "data/global/overlays/expansion/cyclonearmorafront.dc6",
        ]
    );
    // 16 frames at 16 fps = 1.0 s animation + 4.0 s wait = 5.0 s cycle.
    assert!(!cyc.is_in_loop_wait(0.5, 16));
    assert!(cyc.is_in_loop_wait(2.0, 16));
    assert!(!cyc.is_in_loop_wait(5.2, 16));
    assert_eq!(cyc.frame_index_at(0.5, 16, true), 8);
    assert_eq!(cyc.frame_index_at(2.0, 16, false), 15);
    assert!(cyc.is_one_shot_finished(1.0, 16));
    assert!(!cyc.is_one_shot_finished(0.5, 16));

    // `1ofN = 3` selects across consecutive rows by unit seed.
    assert_eq!(
        table.resolve_one_of_n("doubledamage1", 0).unwrap().name,
        "doubledamage1"
    );
    assert_eq!(
        table.resolve_one_of_n("doubledamage1", 1).unwrap().name,
        "doubledamage2"
    );
    assert_eq!(
        table.resolve_one_of_n("doubledamage1", 2).unwrap().name,
        "doubledamage3"
    );
    assert_eq!(
        table.resolve_one_of_n("doubledamage1", 3).unwrap().name,
        "doubledamage1"
    );

    // Exhaustive Trans -> LegacyBlendMode check.
    assert_eq!(LegacyOverlayDef::blend_from_trans(0), LegacyBlendMode::Alpha25);
    assert_eq!(LegacyOverlayDef::blend_from_trans(1), LegacyBlendMode::Alpha50);
    assert_eq!(LegacyOverlayDef::blend_from_trans(2), LegacyBlendMode::Alpha75);
    assert_eq!(LegacyOverlayDef::blend_from_trans(3), LegacyBlendMode::Additive);
    assert_eq!(LegacyOverlayDef::blend_from_trans(4), LegacyBlendMode::Multiplicative);
    assert_eq!(LegacyOverlayDef::blend_from_trans(5), LegacyBlendMode::Opaque);
    assert_eq!(LegacyOverlayDef::blend_from_trans(6), LegacyBlendMode::MaxComponent);
    assert_eq!(LegacyOverlayDef::blend_from_trans(8), LegacyBlendMode::MaxComponent);

    // Direct extension preservation for `.dc6` filenames.
    assert_eq!(
        overlay_sprite_candidates("Custom\\Orb.DC6"),
        vec![
            "data/global/overlays/custom/orb.dc6",
            "data/global/overlays/custom/orb.dcc",
        ]
    );
}

#[test]
fn state_table_parses_overlays_flags_and_color_transforms() {
    let states = LegacyStateTable::from_tsv(sample_states_tsv()).expect("parse states TSV");
    assert_eq!(states.len(), 10);

    let freeze = states.by_id(1).expect("freeze");
    assert!(freeze.shatter);
    assert_eq!(freeze.color_shift, Some(108));
    assert_eq!(freeze.light_rgb, Some([150, 215, 255]));

    let poison = states.by_name("POISON").expect("poison");
    assert!(poison.green);
    assert_eq!(poison.cast_overlay.as_deref(), Some("poisonhit"));
    assert_eq!(poison.color_shift, Some(104));

    let might = states.by_name("might").expect("might");
    assert!(might.aura);
    assert!(might.blue);
    assert_eq!(
        might.active_overlay_names(),
        vec!["aura_might_front", "aura_might_back"]
    );

    let amp = states.by_name("amplifydamage").expect("amp");
    assert!(amp.curse);
    assert!(amp.is_curse_non_shrine());
    assert_eq!(amp.active_overlay_names(), vec!["curseamplifydamage"]);
    assert_eq!(amp.cast_overlay.as_deref(), Some("curse_hit"));

    let enchant = states.by_name("enchant").expect("enchant");
    assert!(enchant.blue);
    assert_eq!(enchant.transform_color.as_deref(), Some("cred"));
    assert_eq!(enchant.cast_overlay.as_deref(), Some("enchant"));

    let shiver = states.by_id(88).expect("shiverarmor");
    assert!(shiver.active);
    assert!(shiver.blue);

    let shrine = states.by_id(137).expect("shrine_experience");
    assert!(shrine.is_shrine());
    assert!(!shrine.is_curse_non_shrine());
    assert_eq!(
        shrine.active_overlay_names(),
        vec!["shrine_experience", "shrine_shimmer00"]
    );

    let wolf = states.by_name("wolf").expect("wolf");
    assert!(wolf.no_send);
    assert!(wolf.disguise);
    assert!(wolf.no_overlays);
    assert!(wolf.generic_overlay_names().is_empty());
    assert_eq!(wolf.active_overlay_names(), vec!["wolf_unused"]);
    assert_eq!(wolf.pgsv_overlay.as_deref(), Some("pgsv_wolf"));
    assert_eq!(wolf.cast_overlay.as_deref(), Some("wolf_into"));
    assert_eq!(wolf.rem_overlay.as_deref(), Some("wolf_out"));
    assert_eq!(wolf.transform_color.as_deref(), Some("cgrn"));

    assert_eq!(states.aura_states().count(), 1);
    assert_eq!(states.curse_states().count(), 1);
    assert_eq!(states.shrine_states().count(), 1);
}

#[test]
fn skill_overlay_map_binds_caster_target_and_cast_overlays() {
    let states = LegacyStateTable::from_tsv(sample_states_tsv()).expect("parse states");
    let skills = LegacySkillOverlayMap::from_tsv(sample_skills_tsv()).expect("parse skills");
    assert_eq!(skills.len(), 6);

    let might = skills.by_name("Might").expect("Might");
    assert_eq!(might.id, 98);
    assert_eq!(
        skills.caster_overlay_names("Might", &states),
        vec!["aura_might_front", "aura_might_back"]
    );
    assert_eq!(
        skills.target_overlay_names("Might", &states),
        vec!["aura_might_front", "aura_might_back"]
    );

    assert_eq!(
        skills.target_overlay_names("Amplify Damage", &states),
        vec!["curseamplifydamage"]
    );
    assert_eq!(
        skills.cast_overlay_names("Amplify Damage", &states),
        vec!["curse_hit"]
    );
    assert_eq!(
        skills.cast_overlay_names("Enchant", &states),
        vec!["enchant"]
    );
    assert_eq!(
        skills.cast_overlay_names("Teleport", &states),
        vec!["teleport"]
    );
    assert_eq!(
        skills.caster_overlay_names("Shiver Armor", &states),
        vec!["shiverarmor"]
    );
    assert_eq!(
        skills.cast_overlay_names("Shiver Armor", &states),
        vec!["ice_cast_2"]
    );

    let aim = skills.by_id(108).expect("Blessed Aim");
    assert_eq!(aim.srv_overlay.as_deref(), Some("srv_aim"));
    assert_eq!(aim.passive_state.as_deref(), Some("penetrate"));
    assert_eq!(aim.tgt_overlay.as_deref(), Some("tgt_aim"));
    assert_eq!(aim.prg_overlay.as_deref(), Some("prg_aim"));
    assert_eq!(aim.clt_overlay_a.as_deref(), Some("clt_a"));
    assert_eq!(aim.clt_overlay_b.as_deref(), Some("clt_b"));
    assert_eq!(
        skills.state_names_for_skill("Blessed Aim"),
        vec!["blessedaim", "penetrate"]
    );
}

#[test]
fn shrine_portal_helpers_and_cached_draw_call_builder() {
    assert_eq!(LegacyShrineKind::ALL.len(), 10);
    for (idx, kind) in LegacyShrineKind::ALL.into_iter().enumerate() {
        let expected_id = 128 + idx as u32;
        assert_eq!(kind.state_id(), expected_id);
        assert_eq!(LegacyShrineKind::from_state_id(expected_id), Some(kind));
        assert_eq!(
            LegacyShrineKind::from_state_name(&kind.state_name().to_ascii_uppercase()),
            Some(kind)
        );
    }
    assert_eq!(LegacyShrineKind::from_state_id(999), None);
    assert_eq!(LegacyShrineKind::from_state_name("not_a_shrine"), None);

    assert_eq!(LegacyPortalKind::TownPortal.token(), "tp");
    assert_eq!(LegacyPortalKind::TownPortal.object_id(), 59);
    assert_eq!(LegacyPortalKind::RedPortal.token(), "pp");
    assert_eq!(LegacyPortalKind::RedPortal.object_id(), 60);
    assert!(LegacyPortalKind::TownPortal.light_rgb()[2] > LegacyPortalKind::TownPortal.light_rgb()[0]);
    assert!(LegacyPortalKind::RedPortal.light_rgb()[0] > LegacyPortalKind::RedPortal.light_rgb()[2]);
    assert_eq!(
        LegacyPortalKind::TownPortal.glow_dcc_path(LegacyPortalPhase::Open),
        "data/global/objects/tp/hd/tphdlitonhth.dcc"
    );
    assert_eq!(
        LegacyPortalKind::RedPortal.body_dcc_path(LegacyPortalPhase::Opening),
        "data/global/objects/pp/tr/pptrlitophth.dcc"
    );
    assert!(LegacyPortalPhase::Open.is_looping());
    assert!(!LegacyPortalPhase::Opening.is_looping());
    assert!(!LegacyPortalPhase::Closing.is_looping());

    // Verify cache-backed draw-call construction with a synthetic 4-frame DC6 sprite.
    let overlays = LegacyOverlayTable::from_tsv(sample_overlay_tsv()).unwrap();
    let states = LegacyStateTable::from_tsv(sample_states_tsv()).unwrap();
    let skills = LegacySkillOverlayMap::from_tsv(sample_skills_tsv()).unwrap();
    let cache = Arc::new(LegacyAssetCache::new());
    let frames: Vec<Dc6Frame> = (0..4)
        .map(|i| Dc6Frame {
            flip: false,
            width: 2,
            height: 2,
            offset_x: -1,
            offset_y: 0,
            pixels: vec![(i + 1) as u8; 4],
        })
        .collect();
    cache.insert_dc6(
        "data/global/overlays/manashieldball.dc6",
        Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: 4,
            frames,
        },
    );

    let resolver = LegacyOverlayResolver::with_cache(overlays, states, skills, Arc::clone(&cache));
    let es_def = resolver.overlays().by_name("energyshield").unwrap();
    let sprite = resolver
        .load_overlay_sprite_cached(es_def)
        .expect("cached DC6 overlay hit");
    assert_eq!(sprite.direction_count(), 1);
    assert_eq!(sprite.frames_per_direction(), 4);

    // At 8 fps, t = 0.25 s advances to frame index 2.
    let call = resolver.build_draw_call(es_def, &sprite, 0.25, 0, true);
    assert!(!call.pre_draw);
    assert_eq!(call.offset, [0, -20]);
    assert_eq!(call.blend, LegacyBlendMode::Opaque);
    assert_eq!(call.frame_index, 2);
    assert_eq!(draw_call_opaque_pixels(&call), 4);
}

#[test]
fn invalid_tsv_headers_return_clean_error() {
    assert!(LegacyOverlayTable::from_tsv("").is_err());
    assert!(LegacyOverlayTable::from_tsv("foo\tbar\n1\t2\n").is_err());
    assert!(LegacyStateTable::from_tsv("").is_err());
    assert!(LegacyStateTable::from_tsv("foo\tbar\n1\t2\n").is_err());
    assert!(LegacySkillOverlayMap::from_tsv("").is_err());
    assert!(LegacySkillOverlayMap::from_tsv("foo\tbar\n1\t2\n").is_err());
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_parse_overlay_states_and_skills_tables() {
    let gf = gamefiles::require();
    let resolver = LegacyOverlayResolver::from_game_files(gf)
        .expect("load overlay.txt, states.txt, and skills.txt from CASC");

    let overlays = resolver.overlays();
    let states = resolver.states();
    let skills = resolver.skills();

    assert!(
        overlays.len() >= 300,
        "expected >=300 overlay.txt definitions, got {}",
        overlays.len()
    );
    assert!(
        states.len() >= 200,
        "expected >=200 states.txt definitions, got {}",
        states.len()
    );
    assert!(
        skills.len() >= 350,
        "expected >=350 skills.txt bindings, got {}",
        skills.len()
    );

    // Expansion separator row skipped cleanly while post-Expansion IDs remain intact.
    assert!(overlays.by_name("Expansion").is_none());
    let phh = overlays
        .by_name("psychic_hammer_hit")
        .expect("post-Expansion overlay row");
    assert_eq!(phh.id, 190);

    // Spot-check key overlay.txt metadata.
    let might_front = overlays.by_name("aura_might_front").expect("aura_might_front");
    let might_back = overlays.by_name("aura_might_back").expect("aura_might_back");
    assert!(!might_front.pre_draw);
    assert!(might_back.pre_draw);
    assert_eq!(might_front.blend_mode, LegacyBlendMode::Additive);

    let es = overlays.by_name("energyshield").expect("energyshield");
    assert_eq!(es.trans, 5);
    assert_eq!(es.blend_mode, LegacyBlendMode::Opaque);

    let amp_ov = overlays
        .by_name("curseamplifydamage")
        .expect("curseamplifydamage");
    assert_eq!(amp_ov.radius, 6);
    assert!(amp_ov.red > amp_ov.green);

    // Spot-check key states.txt flags.
    assert!(states.by_name("might").unwrap().aura);
    assert!(states.by_name("amplifydamage").unwrap().is_curse_non_shrine());
    assert!(states.by_name("poison").unwrap().green);
    assert!(states.by_name("freeze").unwrap().shatter);
    assert_eq!(
        states
            .by_name("enchant")
            .unwrap()
            .transform_color
            .as_deref(),
        Some("cred")
    );
    assert_eq!(states.shrine_states().count(), 10);
}

#[test]
#[ignore = "requires installed D2R game files"]
fn casc_decode_paladin_auras_curses_buffs_shrines_and_portals() {
    let gf = gamefiles::require();
    let resolver = LegacyOverlayResolver::from_game_files(gf).expect("load legacy tables");

    // 1. Paladin Auras: Might, Fanaticism, Conviction, Redemption.
    for (skill_name, expect_back, expect_front) in [
        ("Might", true, true),
        ("Fanaticism", true, true),
        ("Conviction", true, false),
        ("Redemption", true, false),
    ] {
        let calls = resolver
            .resolve_skill_caster_overlays(gf, skill_name, 0.25, 0, 0)
            .unwrap_or_else(|e| panic!("resolve Paladin aura {skill_name}: {e}"));
        assert!(
            !calls.is_empty(),
            "Paladin aura {skill_name} resolved 0 drawable overlays"
        );
        let has_back = calls.iter().any(|c| c.pre_draw);
        let has_front = calls.iter().any(|c| !c.pre_draw);
        assert_eq!(
            has_back, expect_back,
            "aura {skill_name} back-layer presence mismatch"
        );
        assert_eq!(
            has_front, expect_front,
            "aura {skill_name} front-layer presence mismatch"
        );
        // Back layers must always precede front layers.
        let mut seen_front = false;
        for call in &calls {
            if !call.pre_draw {
                seen_front = true;
            } else {
                assert!(!seen_front, "back layer appeared after front layer for {skill_name}");
            }
            assert_eq!(call.blend, LegacyBlendMode::Additive);
            let opaque = draw_call_opaque_pixels(call);
            assert!(
                opaque > 20,
                "aura {skill_name} decoded frame had only {opaque} opaque pixels"
            );
        }
    }

    // Active-state aura rotation alternates between Might and Fanaticism across rotation periods.
    let might_id = resolver.states().by_name("might").unwrap().id;
    let fanat_id = resolver.states().by_name("fanaticism").unwrap().id;
    let rot_a = resolver
        .resolve_active_states(gf, &[might_id, fanat_id], 0.5, 0, 0)
        .expect("aura rotation slot 0");
    let rot_b = resolver
        .resolve_active_states(gf, &[might_id, fanat_id], 4.5, 0, 0)
        .expect("aura rotation slot 1");
    assert_eq!(rot_a.len(), 2);
    assert_eq!(rot_b.len(), 2);
    assert_ne!(
        rot_a[0].offset, rot_b[0].offset,
        "aura rotation at t=0.5s (Might) vs t=4.5s (Fanaticism) must select different auras"
    );

    // 2. Curses: Amplify Damage, Decrepify, Lower Resist, Life Tap.
    for (curse_skill, expect_light) in [
        ("Amplify Damage", true),
        ("Decrepify", true),
        ("Lower Resist", true),
        ("Life Tap", false),
    ] {
        let calls = resolver
            .resolve_skill_target_overlays(gf, curse_skill, 0.25, 0, 0)
            .unwrap_or_else(|e| panic!("resolve curse {curse_skill}: {e}"));
        assert_eq!(calls.len(), 1, "expected 1 sustained overlay for {curse_skill}");
        assert!(!calls[0].pre_draw);
        assert_eq!(calls[0].blend, LegacyBlendMode::Additive);
        if expect_light {
            assert!(
                calls[0].light_radius > 0.0,
                "expected light radius > 0 for curse {curse_skill}"
            );
        }
        assert!(
            draw_call_opaque_pixels(&calls[0]) > 20,
            "curse {curse_skill} decoded empty frame"
        );
    }

    // 3. Buffs: Battle Orders, Energy Shield, Cold Armors, Fade, Burst of Speed, Cyclone Armor, Bone Armor, Enchant.
    for (buff_skill, expected_blend, expect_pre_draw) in [
        ("Battle Orders", LegacyBlendMode::Additive, false),
        ("Energy Shield", LegacyBlendMode::Opaque, false),
        ("Frozen Armor", LegacyBlendMode::Additive, false),
        ("Shiver Armor", LegacyBlendMode::Additive, false),
        ("Chilling Armor", LegacyBlendMode::Additive, false),
        ("Fade", LegacyBlendMode::Additive, true),
        ("Quickness", LegacyBlendMode::Additive, true),
        ("Cyclone Armor", LegacyBlendMode::Additive, false),
        ("Bone Armor", LegacyBlendMode::Additive, true),
    ] {
        let calls = resolver
            .resolve_skill_caster_overlays(gf, buff_skill, 0.25, 0, 0)
            .unwrap_or_else(|e| panic!("resolve buff {buff_skill}: {e}"));
        assert!(
            !calls.is_empty(),
            "buff {buff_skill} resolved 0 drawable overlays"
        );
        assert_eq!(
            calls[0].blend, expected_blend,
            "buff {buff_skill} blend mismatch"
        );
        assert_eq!(
            calls[0].pre_draw, expect_pre_draw,
            "buff {buff_skill} pre_draw mismatch"
        );
        for call in &calls {
            assert!(
                draw_call_opaque_pixels(call) > 10,
                "buff {buff_skill} decoded empty frame"
            );
        }
    }

    // Enchant resolves its fire visual via castoverlay (FireEnchant) with warm light radius.
    let enchant_casts = resolver
        .resolve_skill_cast_overlays(gf, "Enchant", 0.15, 0, 0)
        .expect("resolve Enchant cast overlay");
    assert_eq!(enchant_casts.len(), 1);
    assert!(enchant_casts[0].light_radius > 0.0);
    assert!(enchant_casts[0].light_rgb[0] > enchant_casts[0].light_rgb[2]);
    assert!(draw_call_opaque_pixels(&enchant_casts[0]) > 20);

    // 4. All 10 flying-head Shrine buffs resolve icon + shimmer companion (`shrine_shimmer00`/`01`).
    // In retail Diablo II / D2R assets, `ShrineShimmer00`/`01.dcc` are 86-byte transparent
    // placeholder DCCs while `calls[0]` holds the visible floating shrine emblem above the unit.
    for shrine in LegacyShrineKind::ALL {
        let calls = resolver
            .resolve_shrine(gf, shrine, 0.25, 0)
            .unwrap_or_else(|e| panic!("resolve shrine {shrine:?}: {e}"));
        assert_eq!(
            calls.len(),
            2,
            "expected icon + shimmer overlays for shrine {shrine:?}, got {}",
            calls.len()
        );
        assert!(
            draw_call_opaque_pixels(&calls[0]) > 10,
            "shrine {shrine:?} flying-head icon frame had <=10 opaque pixels"
        );
        assert!(
            sprite_total_opaque_pixels(&calls[0].sprite) > 50,
            "shrine {shrine:?} flying-head icon animation was empty"
        );
        match &calls[1].sprite {
            LegacyActorSprite::Dcc { sprite, .. } => {
                assert!(
                    sprite.frames_per_direction > 0,
                    "shrine {shrine:?} shimmer DCC had 0 frames"
                );
            }
            other => panic!("expected DCC shimmer for shrine {shrine:?}, got {other:?}"),
        }
    }

    // 5. Town Portal (blue) and Red Portal (crimson) decode across Opening / Open / Closing phases.
    for kind in [LegacyPortalKind::TownPortal, LegacyPortalKind::RedPortal] {
        for phase in [
            LegacyPortalPhase::Opening,
            LegacyPortalPhase::Open,
            LegacyPortalPhase::Closing,
        ] {
            let calls = resolver
                .resolve_portal(gf, kind, phase, 0.25)
                .unwrap_or_else(|e| panic!("resolve portal {kind:?}/{phase:?}: {e}"));
            assert!(
                !calls.is_empty(),
                "portal {kind:?}/{phase:?} resolved 0 layers"
            );
            for call in &calls {
                assert_eq!(call.light_radius, kind.light_radius());
                assert_eq!(call.light_rgb, kind.light_rgb());
                assert!(
                    sprite_total_opaque_pixels(&call.sprite) > 100,
                    "portal {kind:?}/{phase:?} decoded empty animation"
                );
                if phase == LegacyPortalPhase::Open {
                    assert!(
                        draw_call_opaque_pixels(call) > 30,
                        "open portal {kind:?} active frame was empty"
                    );
                }
            }
        }
    }

    // 6. Verify `.dc6` overlay fallback (`mephisto` -> `data/global/overlays/mephistooverlay.dc6`).
    let mephisto = resolver
        .resolve_overlay(gf, "mephisto", 0.1, 0, 0, true)
        .expect("resolve mephisto DC6 overlay")
        .expect("mephisto DC6 draw call");
    assert!(
        matches!(mephisto.sprite, LegacyActorSprite::Dc6 { .. }),
        "expected DC6 sprite for mephisto overlay, got {:?}",
        mephisto.sprite
    );
    assert!(draw_call_opaque_pixels(&mephisto) > 20);

    // 7. Verify immutable Arc caching: re-resolving Might reuses exact same Arc<Dcc> allocations.
    let hits_before = resolver.cache().stats().hits;
    let first = resolver
        .resolve_skill_caster_overlays(gf, "Might", 0.0, 0, 0)
        .unwrap();
    let second = resolver
        .resolve_skill_caster_overlays(gf, "Might", 0.5, 0, 0)
        .unwrap();
    assert!(resolver.cache().stats().hits > hits_before);
    match (&first[0].sprite, &second[0].sprite) {
        (
            LegacyActorSprite::Dcc { sprite: a, .. },
            LegacyActorSprite::Dcc { sprite: b, .. },
        ) => assert!(Arc::ptr_eq(a, b), "expected shared Arc<Dcc> cache hit"),
        other => panic!("expected DCC sprites for Might aura, got {other:?}"),
    }
}
