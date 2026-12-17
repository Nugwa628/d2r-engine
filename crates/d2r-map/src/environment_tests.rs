use super::*;

fn root() -> std::path::PathBuf {
    std::env::var("D2R_ROOT").map(Into::into).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
}
fn light(q: [f64; 4]) -> DirectionalLight {
    DirectionalLight { entity: "global_key_light".into(), color: [1.; 3], power: 1., diffuse: 1., specular: 1., light_mask: 9, shadow_caster: true, orientation: q }
}

#[test]
fn key_light_direction_is_rotated_plus_z() {
    // Day and night quaternions of act1_outdoors; retained pond24 world directions.
    let day = light([-0.378458083, 0.313054949, -0.137747481, -0.8601114]).world_direction();
    let night = light([-0.361212522, 0.404831916, -0.1781303, -0.8209179]).world_direction();
    for (a, b) in day.iter().zip([-0.4342609657279594, -0.7372772844995593, 0.5175321566371449]) {
        assert!((a - b).abs() < 1e-12, "{a} {b}");
    }
    for (a, b) in night.iter().zip([-0.5359817428561596, -0.7372773113211971, 0.41127326747633686]) {
        assert!((a - b).abs() < 1e-12, "{a} {b}");
    }
    // The 878 setter's hard-coded day vector packs to the same f32 values.
    let setter = [-0.434260965728f32, -0.737277284500, 0.517532156637];
    assert_eq!(day.map(|v| v as f32), setter);
}

#[test]
fn sh3_companion_and_time_of_day() {
    assert_eq!(sh3_path("data/hd/env/ibl/act1_outdoors_CUBEMAP.ibls").unwrap(), "data/hd/env/ibl/act1_outdoors_cubemap.sh3");
    assert!(sh3_path("data/hd/env/ibl/x.dds").is_err());
    for t in TimeOfDay::ALL {
        assert_eq!(TimeOfDay::parse(t.suffix()).unwrap(), t);
    }
    assert!(TimeOfDay::parse("noon").is_err());
}

#[test]
fn environment_mask_selects_global_lights() {
    let mut l = light([0., 0., 0., 1.]);
    for (mask, env) in [(9, true), (1, true), (68, false), (4, false), (74, false), (10, false)] {
        l.light_mask = mask;
        assert_eq!(l.is_environment(), env, "mask {mask}");
    }
}

#[test]
fn area_resolution_cells_boxes_and_level_rule() {
    let idx = AreaIndex {
        assembly_sha256: String::new(),
        cells: [((0, 0), "data/hd/env/preset/a.json".to_string())].into(),
        preset_biome: [("data/hd/env/preset/a.json".to_string(), "b1".to_string())].into(),
        cluster_biomes: BTreeMap::new(),
        level_biome: "b1".into(),
        act: 0,
        visual_boxes: vec![
            VisualBox { entity: "lo".into(), source: String::new(), min: [10., 0., 10.], max: [30., 5., 30.], filename: "v1".into(), priority: 1, flags: BTreeMap::new(), target_id: None },
            VisualBox { entity: "hi".into(), source: String::new(), min: [20., 0., 20.], max: [40., 5., 40.], filename: "v2".into(), priority: 2, flags: BTreeMap::new(), target_id: None },
        ],
        override_presets: BTreeMap::new(),
        tile_biomes: BTreeMap::new(),
        preset_rects: Vec::new(),
    };
    let a = idx.resolve(5., 5.);
    assert_eq!(a.source, BiomeSource::Preset { cell: [0, 0], preset: "data/hd/env/preset/a.json".into() });
    assert_eq!(a.visual_box, None);
    let g = idx.resolve(85., 5.);
    assert_eq!((g.biome.as_str(), g.source), ("b1", BiomeSource::ActTable { cell: [1, 0], act: 0 }));
    assert_eq!(idx.resolve(15., 15.).visual_box, Some(0));
    assert_eq!(idx.resolve(25., 25.).visual_box, Some(1), "higher priority wins");
    assert_eq!(idx.boxes_in([0., 0., 12., 12.]).len(), 1);
}

#[test]
#[ignore = "needs D2R_ROOT with CASC-extracted data/hd/env (gitignored)"]
fn installed_act1_outdoors_environment() {
    let mut read = file_reader(root().join(".local/extracted"));
    let data = EnvironmentData::load(&["data/hd/env/biome/act1_outdoors.json"], &mut read).unwrap();
    let b = &data.biomes["data/hd/env/biome/act1_outdoors.json"];
    assert_eq!(b.visual_profiles.len(), 6);
    assert_eq!(b.sh3, "data/hd/env/ibl/act1_outdoors_cubemap.sh3");
    let area = AreaEnvironment { biome: b.path.clone(), source: BiomeSource::ActTable { cell: [0, 0], act: 0 }, visual_box: None };
    let mut seen = BTreeSet::new();
    for t in TimeOfDay::ALL {
        let s = data.select(&area, t).unwrap();
        assert_eq!(s.profile.exposure_value, 4.0, "every act1_outdoors profile is EV 4");
        let env: Vec<_> = s.profile.environment_lights().map(|l| l.entity.as_str()).collect();
        assert_eq!(env, ["global_key_light", "global_fill_light", "global_back_light"]);
        // Fill/back have zero power in all six profiles.
        assert!(s.profile.environment_lights().skip(1).all(|l| l.power == 0.0));
        seen.insert(s.profile.sha256.clone());
    }
    assert_eq!(seen.len(), 6);
    let day = data.select(&area, TimeOfDay::Day).unwrap().profile;
    assert_eq!((day.ibl_intensity, day.key_light().unwrap().power), (0.4, 13.5));
    let night = data.select(&area, TimeOfDay::Night).unwrap().profile;
    assert_eq!((night.ibl_intensity, night.key_light().unwrap().power), (0.1, 4.5));
}

#[test]
#[ignore = "needs D2R_ROOT with the region-5 streamed assembly (124 MB)"]
fn streamed_assembly_area_index() {
    let bytes = std::fs::read(root().join("artifacts/blood-moor-endless151/pipeline17/region-5/assembly.json")).unwrap();
    let t = std::time::Instant::now();
    let idx = AreaIndex::from_assembly(&bytes, 0, 2).unwrap();
    eprintln!("assembly index {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    assert_eq!(idx.assembly_sha256, STREAMED_ASSEMBLY_SHA);
    assert_eq!(idx.cells.len(), 199);
    assert_eq!(idx.level_biome, "data/hd/env/biome/act1_outdoors.json");
    assert!(idx.cells.values().all(|p| idx.preset_biome[p] == idx.level_biome));
    assert_eq!(idx.cluster_biomes.get("data/hd/env/biome/test.json"), Some(&34));
    assert_eq!(idx.visual_boxes.len(), 5);
    assert!(idx.visual_boxes.iter().all(|b| b.filename == "data/hd/env/vis/act1_outdoors_interior01_vis.json" && b.priority == 1));
    // prep roof fade: every cottage box keeps its targetId; the four region-5 roof targetIds are among them (item 5 BYTES).
    let ids: Vec<&str> = idx.visual_boxes.iter().filter_map(|b| b.target_id.as_deref()).collect();
    assert_eq!(ids.len(), 5, "{ids:?}");
    for t in ["313385637", "1032352198", "855520126", "1025548418"] {
        assert!(ids.contains(&t), "{t} in {ids:?}");
    }
    // Streamed windows span x 2240..2880, z 160..480: no visual box inside.
    assert!(idx.boxes_in([2240., 160., 2880., 480.]).is_empty());
    // A cottage box resolves where it is authored (cott6 at cell 4,1).
    let b = &idx.visual_boxes[0];
    let c = [(b.min[0] + b.max[0]) / 2., (b.min[2] + b.max[2]) / 2.];
    assert_eq!(idx.resolve(c[0], c[1]).visual_box, Some(0));
}

#[test]
fn generated_rooms_use_the_act_table() {
    assert_eq!(generated_room_biome(0, 2).unwrap(), "data/hd/env/biome/act1_outdoors.json");
    assert_eq!(generated_room_biome(4, 117).unwrap(), "data/hd/env/biome/expansion_ruins_snow.json");
    assert!(generated_room_biome(5, 1).is_err());
}

#[test]
fn classic_clock_cycles_and_weights() {
    // Real-time cycle lengths (Acts I/II/V): day 819.2 s, dawn/dusk 102.4 s, night 307.2 s.
    let len = |slot: TimeOfDay| {
        let mut c = GameClock::at(slot, 0.0);
        let mut t = 0f64;
        while c.cycle().0 == slot as usize {
            c.advance(0.04);
            t += 0.04;
        }
        t
    };
    for (slot, want) in [(TimeOfDay::Day, 819.2f64), (TimeOfDay::Dawn1, 102.4), (TimeOfDay::Dusk2, 102.4), (TimeOfDay::Night, 307.2)] {
        assert!((len(slot) - want).abs() < 0.05, "{slot:?} {}", len(slot));
    }
    let c = GameClock::allocated();
    assert_eq!(c.cycle(), (TimeOfDay::Day as usize, 0.0));
    assert_eq!(time_of_day_weights(2, 0.0), vec![(TimeOfDay::Day, 0.5), (TimeOfDay::Dawn2, 0.5)]);
    assert_eq!(time_of_day_weights(0, 0.25), vec![(TimeOfDay::Dawn1, 0.75), (TimeOfDay::Night, 0.25)]);
    assert_eq!(time_of_day_weights(0, 0.5), vec![(TimeOfDay::Dawn1, 1.0)]);
    assert_eq!(time_of_day_weights(0, 0.75), vec![(TimeOfDay::Dawn1, 0.75), (TimeOfDay::Dawn2, 0.25)]);
}

#[test]
fn exposure_scalar_and_context_weights() {
    assert_eq!(exposure_scalar(4.0).to_bits(), u32::from_le_bytes([0x8f, 0xc2, 0x95, 0x3d]));
    assert_eq!(exposure_scalar(4.0), 0.073125f32);
    // time of day 1.0 + neighbour 0.3 + box 1.0 -> wA (0, 0, 1), wB (0.7, 0.3, 0)
    let mut ctx = vec![];
    push_context(&mut ctx, "a", 1.0, false);
    push_context(&mut ctx, "b", 0.3, false);
    push_context(&mut ctx, "box", 1.0, true);
    let wa: Vec<f64> = ctx.iter().map(|c| c.w_a).collect();
    let wb: Vec<f64> = ctx.iter().map(|c| c.w_b).collect();
    assert_eq!(wa, [0.0, 0.0, 1.0]);
    assert!((wb[0] - 0.7).abs() < 1e-12 && (wb[1] - 0.3).abs() < 1e-12 && wb[2] == 0.0);
    let mut f = BoxFade { weight: 0., inside: false };
    f.step(true, 0.25);
    assert_eq!(f.weight, 0.5);
    f.step(true, 0.5);
    assert_eq!(f.weight, 1.0);
    f.step(false, 0.1);
    assert!((f.weight - 0.8).abs() < 1e-12);
}

#[test]
#[ignore = "needs D2R_ROOT with CASC-extracted data/hd/env (gitignored)"]
fn installed_blend_day_mid_cycle_and_cottage_box() {
    let mut read = file_reader(root().join(".local/extracted"));
    let mut data = EnvironmentData::load(&["data/hd/env/biome/act1_outdoors.json"], &mut read).unwrap();
    data.load_profile("data/hd/env/vis/act1_outdoors_interior01_vis.json", &mut read).unwrap();
    let b = data.biomes["data/hd/env/biome/act1_outdoors.json"].clone();
    let ctx_for = |w: &[(TimeOfDay, f64)]| time_of_day_contexts(&b, w).unwrap();
    // Mid-day: weight 1 day -> day values (orientation normalised).
    let day = blend(&data.profiles, &ctx_for(&time_of_day_weights(2, 0.5)), BoxFlags::default()).unwrap();
    assert_eq!((day.ibl_intensity, day.key_power, day.exposure_value), (0.4, 13.5, 4.0));
    let d = day.key_world_direction();
    for (a, e) in d.iter().zip([-0.4342609657279594, -0.7372772844995593, 0.5175321566371449]) {
        assert!((a - e).abs() < 1e-7, "{a} {e}");
    }
    // Game-start blend (noon tick 0): day 0.5 + dawn2 0.5.
    let start = blend(&data.profiles, &ctx_for(&time_of_day_weights(2, 0.0)), BoxFlags::default()).unwrap();
    assert!((start.ibl_intensity - 0.4).abs() < 1e-6 && (start.key_power - 9.25).abs() < 1e-5);
    // Cottage box at full weight with its authored flags (global lights/IBL off):
    // terrain inputs keep the outdoor values.
    let mut ctx = ctx_for(&time_of_day_weights(2, 0.5));
    push_context(&mut ctx, "data/hd/env/vis/act1_outdoors_interior01_vis.json", 1.0, true);
    let inside = blend(&data.profiles, &ctx, BoxFlags { global_lights: false, ibl: false }).unwrap();
    assert_eq!(inside, day);
    // With the flags set the box values would be used (power 0, ibl 1).
    let lit = blend(&data.profiles, &ctx, BoxFlags { global_lights: true, ibl: true }).unwrap();
    assert_eq!((lit.key_power, lit.ibl_intensity), (0.0, 1.0));
}

/// KeyLightShadowPitchDeg blends with the outdoor weights only (910 item 5, never box-weighted): act4_mesa day
/// is 50, the PF interior box (45) does not change it; act1_outdoors dawn2 (47.5) + day (45) at the game-start mix.
#[test]
#[ignore = "needs CASC-extracted data/hd/env (D2R_ENV_EXTRACT or .local/extracted; gitignored)"]
fn installed_key_shadow_pitch_blends_outdoor_only() {
    let dir = std::env::var("D2R_ENV_EXTRACT").map(std::path::PathBuf::from).unwrap_or_else(|_| root().join(".local/extracted"));
    let mut read = file_reader(dir);
    let mut data = EnvironmentData::load(&["data/hd/env/biome/act4_mesa.json", "data/hd/env/biome/act1_outdoors.json"], &mut read).unwrap();
    data.load_profile("data/hd/env/vis/act4_fort_interior_vis.json", &mut read).unwrap();
    let mesa = data.biomes["data/hd/env/biome/act4_mesa.json"].clone();
    let mut ctx = time_of_day_contexts(&mesa, &time_of_day_weights(2, 0.5)).unwrap();
    assert_eq!(blend(&data.profiles, &ctx, BoxFlags::default()).unwrap().key_light_shadow_pitch_deg, 50.0);
    push_context(&mut ctx, "data/hd/env/vis/act4_fort_interior_vis.json", 1.0, true);
    assert_eq!(blend(&data.profiles, &ctx, BoxFlags::default()).unwrap().key_light_shadow_pitch_deg, 50.0);
    let a1 = data.biomes["data/hd/env/biome/act1_outdoors.json"].clone();
    let start = blend(&data.profiles, &time_of_day_contexts(&a1, &time_of_day_weights(2, 0.0)).unwrap(), BoxFlags::default()).unwrap();
    assert!((start.key_light_shadow_pitch_deg - 46.25).abs() < 1e-5, "{}", start.key_light_shadow_pitch_deg);
}

// ------------------------------------------------------------ 910 item 5 --
/// 910 item 5: CB1 set selector (EMULATED vectors).
#[test]
fn light_set_selector_matches_the_reference_vectors() {
    for (mask, set) in [(0x13, 0), (0x1b, 2), (0x33, 3), (0x5, 1), (0x9, 2), (0x45, 1), (0x3b, 2), (0x0, 0), (0x20, 3), (0x24, 1)] {
        assert_eq!(light_set_for_mask(mask), set, "mask {mask:#x}");
    }
}

/// 910 item 5: in-box lightMask writer (STATIC): props (mask 19) inside the active box
/// -> 0x33 (set 3), outside while a box is active -> 0x1b (set 2), no active box -> 19 (set 0).
#[test]
fn in_box_writer_selects_sets_three_and_two() {
    assert_eq!(box_light_mask(19, Some(true)), 0x33);
    assert_eq!(box_light_mask(19, Some(false)), 0x1b);
    assert_eq!(box_light_mask(19, None), 19);
    assert_eq!((light_set_for_mask(0x33), light_set_for_mask(0x1b), light_set_for_mask(19)), (3, 2, 0));
    // The writer clears the other bit (idempotent under repeated frames).
    assert_eq!(box_light_mask(box_light_mask(19, Some(true)), Some(false)), 0x1b);
    let f = |i: bool, h: bool| BTreeMap::from([("enableInsideLighting".to_string(), i), ("enableHopeLightShadows".to_string(), h)]);
    assert!(unit_light_shadow_tag(&f(true, true)) && !unit_light_shadow_tag(&f(false, true)) && !unit_light_shadow_tag(&f(true, false)));
    assert!(!unit_light_shadow_tag(&BTreeMap::new()));
}

/// 910 item 5: FadeTarget tick mode 0 (EMULATED vectors): linear 0.5 s ramp from the current value.
#[test]
fn roof_fade_matches_the_reference_tick() {
    let mut f = FadeTarget::default();
    assert_eq!((f.current, FadeTarget::target_for("313385637", &["313385637"]), FadeTarget::target_for("1", &["313385637"])), (1., 0., 1.));
    f.step(0., 0.1);
    assert!((f.current - 0.8).abs() < 1e-12 && (f.elapsed - 0.1).abs() < 1e-12);
    f.step(0., 0.15);
    assert!((f.current - 0.5).abs() < 1e-12);
    f.step(0., 0.3);
    assert_eq!((f.current, f.elapsed), (0., 0.));
    f.step(1., 0.1);
    assert!((f.current - 0.2).abs() < 1e-12);
    f.step(1., 0.5);
    assert_eq!((f.current, f.elapsed), (1., 0.));
    assert_eq!(f.instance_fade(1.0), 1.0);
    // Reversal mid-ramp restarts from the current value.
    f.step(0., 0.25);
    f.step(1., 0.25);
    assert!((f.current - 0.75).abs() < 1e-12, "{}", f.current);
}

fn rd(entity: &str, mask: u32, power: f32, caster: bool) -> RuntimeDirectional {
    RuntimeDirectional { entity: entity.into(), color: [1.; 3], power, diffuse: 1., specular: 1., light_mask: mask, shadow_select: if caster { 0. } else { -1. },
        secondary_color: [1.; 3], secondary_power: power, world_direction: [0., -1., 0.] }
}

/// 910 item 5: CB1 set builder rules on synthetic records: mask bits, FLT_EPSILON skips,
/// mask 0x40 shadow-select in sets 1/2, secondary values in set 3 for lights without bit 1, 3 per set.
#[test]
fn light_sets_follow_the_builder_rules() {
    let mut fill = rd("fill", 1, 0., false);
    fill.power = f32::EPSILON / 2.;
    let mut monster = rd("monster_fill", 74, 30., false);
    monster.secondary_power = 7.;
    monster.secondary_color = [0.5, 0.25, 1.];
    let r = vec![rd("key", 9, 13.5, true), fill, rd("player_key", 68, 30., false), monster, rd("monster_back", 10, 4., false)];
    let s = light_sets(&r);
    let names = |v: &Vec<SetLight>| v.iter().map(|l| l.entity.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s[0]), ["key"]);
    assert_eq!(names(&s[1]), ["player_key"]);
    assert_eq!(s[1][0].shadow_select, 1., "0x40 promotes -1 to 1 in set 1");
    assert_eq!(names(&s[2]), ["monster_back", "monster_fill", "key"], "pool order reversed");
    assert_eq!((s[2][1].shadow_select, s[2][1].power), (1., 30.));
    assert_eq!((s[2][2].shadow_select, s[2][0].shadow_select), (0., -1.));
    assert_eq!(names(&s[3]), ["monster_back", "monster_fill", "key"]);
    assert_eq!((s[3][1].power, s[3][1].color, s[3][1].shadow_select), (7., [0.5, 0.25, 1.], -1.), "set 3: secondary, no 0x40 rule");
    assert_eq!(s[3][2].power, 13.5, "bit-1 lights keep the primary in set 3");
    let many: Vec<_> = (0..5).map(|i| rd(&format!("l{i}"), 1, 1., false)).collect();
    assert_eq!(names(&light_sets(&many)[0]), ["l4", "l3", "l2"]);
}

/// 910 item 5 cottage vector (STATIC, day): outdoor day masks; in-box props (set 3) = key 13.5 primary
/// + box monster fill 30 (1, 0.937, 0.878) + box monster back 4 (0.898, 0.918, 1); outside props
/// while the box is active (set 2) = key 13.5, monster fill 30 (shadow-select 1), monster back 4;
/// no box (set 0) = key 13.5. characterShadowDarkness 0.9 (day = interior01).
#[test]
#[ignore = "needs D2R_ROOT with CASC-extracted data/hd/env (gitignored)"]
fn installed_cottage_directional_sets() {
    let mut read = file_reader(root().join(".local/extracted"));
    let mut data = EnvironmentData::load(&["data/hd/env/biome/act1_outdoors.json"], &mut read).unwrap();
    let boxp = "data/hd/env/vis/act1_outdoors_interior01_vis.json";
    data.load_profile(boxp, &mut read).unwrap();
    let b = data.biomes["data/hd/env/biome/act1_outdoors.json"].clone();
    let day = time_of_day_contexts(&b, &time_of_day_weights(2, 0.5)).unwrap();
    let flags = BoxFlags { global_lights: false, ibl: false };
    let mut ctx = day.clone();
    push_context(&mut ctx, boxp, 1.0, true);
    let inside = light_sets(&runtime_directionals(&data.profiles, &ctx, flags, Some(boxp)).unwrap());
    let none = light_sets(&runtime_directionals(&data.profiles, &day, BoxFlags::default(), None).unwrap());
    let get = |s: &Vec<SetLight>, e: &str| s.iter().find(|l| l.entity == e).cloned();
    let p = |s: &Vec<SetLight>| { let mut v: Vec<(String, f32)> = s.iter().map(|l| (l.entity.clone(), l.power)).collect(); v.sort_by(|a, b| a.0.cmp(&b.0)); v };
    assert_eq!(p(&inside[3]), [("global_key_light".into(), 13.5), ("monster_back_light".into(), 4.), ("monster_fill_light".into(), 30.)]);
    assert_eq!(get(&inside[3], "monster_fill_light").unwrap().color, [1.0, 0.9372549, 0.8784314]);
    assert_eq!(get(&inside[3], "monster_back_light").unwrap().color, [0.8980392, 0.9176471, 1.0]);
    assert_eq!(p(&inside[2]), [("global_key_light".into(), 13.5), ("monster_back_light".into(), 4.), ("monster_fill_light".into(), 30.)]);
    assert_eq!(get(&inside[2], "monster_fill_light").unwrap().shadow_select, 1.);
    assert_eq!(get(&inside[2], "global_key_light").unwrap().shadow_select, 0.);
    assert_eq!(p(&none[0]), [("global_key_light".into(), 13.5)]);
    let k = get(&none[0], "global_key_light").unwrap();
    assert_eq!((k.color, k.diffuse, k.specular, k.shadow_select), ([1.0, 0.9411765, 0.8705882], 1., 1., 0.));
    assert_eq!(blend(&data.profiles, &ctx, flags).unwrap().character_shadow_darkness, 0.9);
    assert!((blend(&data.profiles, &day, BoxFlags::default()).unwrap().character_shadow_darkness - 0.9).abs() < 1e-7);
}

/// Synthetic act1_outdoors files (all differ from the pins): they load, and
/// each changed pinned file yields exactly one `VERSION WARN:` line naming the
/// file, its pinned and its found sha256. The runtime never refuses a version.
#[test]
fn changed_pinned_files_load_and_warn() {
    let biome = "data/hd/env/biome/act1_outdoors.json";
    let times = ["dawn1", "dawn2", "day", "dusk1", "dusk2", "night"];
    let profiles: Vec<String> = times.iter().map(|t| format!("data/hd/env/vis/act1_outdoors_{t}.json")).collect();
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let list: Vec<serde_json::Value> = profiles.iter().map(|p| serde_json::json!({ "visualDataFilename": p })).collect();
    files.insert(biome.into(), serde_json::to_vec(&serde_json::json!({
        "type": "Biome", "name": "synthetic", "visualDataFilenames": list,
        "iblSettings": { "cubemapFilename": "data/hd/env/ibl/act1_outdoors_cubemap.ibls" },
    })).unwrap());
    files.insert("data/hd/env/ibl/act1_outdoors_cubemap.sh3".into(), serde_json::to_vec(&vec![serde_json::json!({ "x": 0.5, "y": 0.25, "z": 0.125 }); 9]).unwrap());
    let profile = serde_json::to_vec(&serde_json::json!({ "type": "VisualDataDefinition", "entities": [{ "name": "visual", "components": [{
        "type": "VisualDataComponent", "exposureValue": 4.0, "iblIntensity": 0.4, "keyLightShadowPitchDeg": 45.0, "characterShadowDarkness": 0.5, "characterBrightnessFactor": 0.4, "characterContrastPoints": { "x": 0.25, "y": 0.25, "z": 0.75, "w": 0.99 },
        "bloomCutoff": 1.0, "bloomIntensity": 0.5, "bloomSoftness": 0.5, "bloomSoftnessMultiplier": 1.0,
    }]}]})).unwrap();
    for p in &profiles {
        files.insert(p.clone(), profile.clone());
    }
    files.insert("data/hd/env/vis/act1_outdoors_interior01_vis.json".into(), profile.clone());
    let mut read = |p: &str| files.get(p).cloned().ok_or_else(|| bad(format!("missing {p}")));
    let mut data = EnvironmentData::load(&[biome], &mut read).expect("a changed pinned file must load");
    data.load_profile("data/hd/env/vis/act1_outdoors_interior01_vis.json", &mut read).expect("a changed pinned profile must load");
    assert_eq!(data.profiles.len(), 7);
    assert_eq!(data.biomes[biome].sh[0], [0.5, 0.25, 0.125]);
    let warnings = version_warnings();
    for (path, pinned) in ACT1_OUTDOORS_PINS {
        let found = sha256_hex(&files[path]);
        let lines: Vec<&String> = warnings.iter().filter(|w| w.starts_with(&format!("VERSION WARN: {path}: "))).collect();
        assert_eq!(lines.len(), 1, "{path}: {lines:?}");
        assert!(lines[0].contains(pinned) && lines[0].contains(&found), "{}", lines[0]);
    }
    // Loading the same changed files again does not repeat the lines.
    EnvironmentData::load(&[biome], &mut read).unwrap();
    assert_eq!(version_warnings().iter().filter(|w| w.contains("act1_outdoors_day.json")).count(), 1);
    // Unpinned paths never warn.
    assert_eq!(pin_warning("data/hd/env/vis/act2_outdoors_day.json", b"x"), None);
}

/// An Act IV preset with perTileBiomeOverrides no longer fails the whole piece environment; the preset's
/// biome covers its tiles and the rows are counted.
#[test]
fn per_tile_overrides_are_counted_not_refused() {
    let a = serde_json::json!({
        "biomes": [{"source": "data/hd/env/preset/act4/town.json", "biomeFilename": "data/hd/env/biome/act4_mesa.json",
            "perTileBiomeOverrides": [{"x": 1, "y": 2}, {"x": 3, "y": 4}]}],
        "entities": []
    });
    let idx = AreaIndex::from_assembly(&serde_json::to_vec(&a).unwrap(), 3, 103).unwrap();
    assert_eq!(idx.override_presets.get("data/hd/env/preset/act4/town.json"), Some(&2));
    assert_eq!(idx.preset_biome["data/hd/env/preset/act4/town.json"], "data/hd/env/biome/act4_mesa.json");
}

/// Act IV: a perTileBiomeOverrides row replaces the preset biome on its tile (preset tile origin +
/// (tileX, tileY), 10 HD units per tile); the other tiles keep the preset biome; incomplete rows (maps: also a
/// blank biomeFilename, which refused Kurast Docks with "unsafe data path") are skipped.
#[test]
fn per_tile_override_rows_resolve_on_their_tile() {
    let a = serde_json::json!({
        "biomes": [{"source": "data/hd/env/preset/act4/fort/fortress.json", "biomeFilename": "data/hd/env/biome/act4_mesa.json",
            "perTileBiomeOverrides": [{"tileX": 1, "tileY": 2, "biomeFilename": "data/hd/env/biome/act4_fort.json"}, {"x": 3, "y": 4},
                {"tileX": 2, "tileY": 2, "biomeFilename": ""}]}],
        "entities": [{"entity": "fortress", "transformChain": [{"source": "data/hd/env/preset/act4/fort/fortress.json", "transform": null}],
            "components": [], "placement": {"kind": "preset", "cell": [2, 3]}}]
    });
    let idx = AreaIndex::from_assembly(&serde_json::to_vec(&a).unwrap(), 3, 103).unwrap();
    assert_eq!(idx.tile_biomes.len(), 1);
    // Tile (16 + 1, 24 + 2) = world [170, 180) x [260, 270).
    assert_eq!(idx.tile_biome(175., 265.), "data/hd/env/biome/act4_fort.json");
    assert_eq!(idx.tile_biome(165., 265.), "data/hd/env/biome/act4_mesa.json");
    // The light biome stays the room preset's biome on the override tile.
    if crate::environment::room_light_biome_on() {
        assert_eq!(idx.resolve(175., 265.).biome, "data/hd/env/biome/act4_mesa.json");
    } else {
        assert_eq!(idx.resolve(175., 265.).biome, "data/hd/env/biome/act4_fort.json");
    }
    assert_eq!(idx.resolve(165., 265.).biome, "data/hd/env/biome/act4_mesa.json");
}

/// A multi-cell preset (`sizeTiles > [8, 8]`) covers every tile of its rectangle in all
/// levels (not only River of Flame), and Arcane Sanctuary void tiles outside any preset stay in `act2_arcane.json`
/// rather than falling back to `act2_outdoors.json` (`act2_town_day.json` sunshine).
#[test]
fn multi_cell_arcane_preset_and_void_resolve_to_arcane_biome() {
    let a = serde_json::json!({
        "biomes": [{"source": "data/hd/env/preset/act2/arcane/arcwp.json", "biomeFilename": "data/hd/env/biome/act2_arcane.json", "perTileBiomeOverrides": []}],
        "entities": [{"entity": "arcwp", "transformChain": [{"source": "data/hd/env/preset/act2/arcane/arcwp.json", "transform": null}],
            "components": [], "placement": {"kind": "preset", "cell": [10, 10], "originTiles": [80, 80], "sizeTiles": [24, 24]}}]
    });
    let idx = AreaIndex::from_assembly(&serde_json::to_vec(&a).unwrap(), 1, 74).unwrap();
    // Top-left cell (80..88, 80..88) and far corner (96..104, 96..104) both resolve via PresetRect.
    assert_eq!(idx.resolve(805., 805.).biome, "data/hd/env/biome/act2_arcane.json");
    let far = idx.resolve(1015., 1025.);
    assert_eq!(far.biome, "data/hd/env/biome/act2_arcane.json");
    assert!(matches!(far.source, BiomeSource::Preset { .. }), "far tile covered by preset rect: {far:?}");
    // Void tile outside the preset still keeps act2_arcane (never snaps to act2_outdoors / act2_town_day).
    assert_eq!(idx.resolve(2005., 2005.).biome, "data/hd/env/biome/act2_arcane.json");
}

/// Non-void dungeons like `act4_lava` keep the 12-tile margin cap (reverting to act4_mesa
/// far outside the preset so `map_pieces::act_iv_scene_keeps_vfx_and_environment_when_one_plane_is_unsupported`
/// resolves `act4_mesa` at `(200, 200)`), while Arcane Sanctuary's floating void remains unbounded `act2_arcane`.
#[test]
fn act4_lava_caps_margin_while_arcane_void_stays_unbounded() {
    let a = serde_json::json!({
        "biomes": [{"source": "data/hd/env/preset/act4/lava/bridge.json", "biomeFilename": "data/hd/env/biome/act4_lava.json", "perTileBiomeOverrides": []}],
        "entities": [{"entity": "bridge", "transformChain": [{"source": "data/hd/env/preset/act4/lava/bridge.json", "transform": null}],
            "components": [], "placement": {"kind": "preset", "cell": [0, 0], "originTiles": [0, 0], "sizeTiles": [8, 8]}}]
    });
    let idx = AreaIndex::from_assembly(&serde_json::to_vec(&a).unwrap(), 3, 107).unwrap();
    // Inside preset [0..8, 0..8] tiles -> [0..80, 0..80) HD.
    assert_eq!(idx.resolve(40., 40.).biome, "data/hd/env/biome/act4_lava.json");
    // Within 12-tile margin (tile 14 => dx=7, dz=0, d2=49 <= 144) -> stays act4_lava.
    assert_eq!(idx.resolve(145., 40.).biome, "data/hd/env/biome/act4_lava.json");
    // Beyond 12-tile margin (tile 20, 20 => dx=13, dz=13, d2=338 > 144) -> falls back to act4_mesa.
    assert_eq!(idx.resolve(205., 205.).biome, "data/hd/env/biome/act4_mesa.json");
}

#[test]
fn unrecorded_preset_leaves_the_preset_map_instead_of_refusing_the_piece() {
    assert!(preset_biome_lenient_for(None));
    assert!(preset_biome_lenient_for(Some("1")));
    assert!(!preset_biome_lenient_for(Some(" 0 ")));
    let rec = "data/hd/env/preset/act1/outdoors/recorded.json".to_string();
    let lost = "data/hd/env/preset/act1/outdoors/lost.json".to_string();
    let mut cells = BTreeMap::from([((0, 0), rec.clone()), ((1, 0), lost.clone()), ((2, 0), lost.clone())]);
    let mut rects = BTreeSet::from([
        PresetRect { origin_tiles: [0, 0], size_tiles: [8, 8], preset: rec.clone() },
        PresetRect { origin_tiles: [8, 0], size_tiles: [16, 8], preset: lost.clone() },
    ]);
    let mut biomes = BTreeMap::from([(rec.clone(), "data/hd/env/biome/act1_outdoors.json".to_string())]);
    // A preset filed under /biome/ keeps its own record (the realm lobby stage's ui_lobby.json).
    let lobby = "data/hd/env/biome/ui_lobby.json".to_string();
    cells.insert((5, 0), lobby.clone());
    unrecorded_presets(&mut cells, &mut rects, &mut biomes, 0, 2, |s| (s == lobby).then(|| "data/hd/env/biome/ui_lobby.json".to_string())).unwrap();
    assert_eq!(biomes[&lobby], "data/hd/env/biome/ui_lobby.json");
    assert_eq!(cells.remove(&(5, 0)), Some(lobby.clone()));
    assert_eq!(cells, BTreeMap::from([((0, 0), rec.clone())]));
    assert!(rects.iter().all(|r| r.preset == rec) && rects.len() == 1);
    // A complete piece is untouched.
    let mut full = cells.clone();
    unrecorded_presets(&mut full, &mut rects, &mut biomes, 0, 2, |_| None).unwrap();
    assert_eq!(full, cells);
}

/// Blending an outdoor biome profile (`act4_lava` `global_key_light` mask 9) with a visual-event
/// profile (`diabloappears_vis.json` `global_key_light` mask 1) must succeed across every fade
/// weight so player directional lighting (CB1 set 1) is never refused when Diablo appears.
#[test]
fn runtime_directionals_accepts_vis_event_light_mask_override() {
    let make_profile = |key_mask: u32, key_caster: bool, key_power: f32| -> VisualProfile {
        let json = serde_json::json!({
            "type": "VisualDataDefinition",
            "entities": [
                {
                    "name": "visual",
                    "components": [{
                        "type": "VisualDataComponent",
                        "exposureValue": 4.0,
                        "iblIntensity": 0.4,
                        "keyLightShadowPitchDeg": 45.0,
                        "characterShadowDarkness": 0.5,
                        "characterBrightnessFactor": 0.4,
                        "characterContrastPoints": { "x": 0.25, "y": 0.25, "z": 0.75, "w": 0.99 },
                        "bloomCutoff": 1.0,
                        "bloomIntensity": 0.5,
                        "bloomSoftness": 0.5,
                        "bloomSoftnessMultiplier": 1.0
                    }]
                },
                {
                    "name": "global_key_light",
                    "components": [
                        { "type": "TransformDefinitionComponent", "orientation": { "x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0 } },
                        { "type": "DirectionalLightDefinitionComponent", "color": { "x": 1.0, "y": 0.8, "z": 0.6 }, "power": key_power, "diffuseContribution": 1.0, "specularContribution": 1.0, "lightMask": key_mask, "shadowCaster": key_caster }
                    ]
                },
                {
                    "name": "player_key_light",
                    "components": [
                        { "type": "TransformDefinitionComponent", "orientation": { "x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0 } },
                        { "type": "DirectionalLightDefinitionComponent", "color": { "x": 1.0, "y": 1.0, "z": 1.0 }, "power": 30.0, "diffuseContribution": 1.0, "specularContribution": 1.0, "lightMask": 68, "shadowCaster": false }
                    ]
                },
                {
                    "name": "player_fill_light",
                    "components": [
                        { "type": "TransformDefinitionComponent", "orientation": { "x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0 } },
                        { "type": "DirectionalLightDefinitionComponent", "color": { "x": 0.8, "y": 0.8, "z": 1.0 }, "power": 4.0, "diffuseContribution": 1.0, "specularContribution": 1.0, "lightMask": 4, "shadowCaster": false }
                    ]
                }
            ]
        });
        VisualProfile::parse("test.json", &serde_json::to_vec(&json).unwrap()).unwrap()
    };

    let mut profiles = BTreeMap::new();
    profiles.insert("act4_lava_day".into(), make_profile(9, false, 2.0));
    profiles.insert("diabloappears_vis".into(), make_profile(1, true, 10.0));
    profiles.insert("indoor_box".into(), make_profile(8, false, 1.0));

    for (w_event, expected_mask, expected_shadow_select) in [
        (0.0, 9u32, -1.0f32),
        (0.25, 9u32, 0.0f32),
        (0.5, 1u32, 0.0f32),
        (1.0, 1u32, 0.0f32),
    ] {
        let mut ctx = vec![Context { profile: "act4_lava_day".into(), is_box: false, w_a: 1.0, w_b: 1.0 }];
        push_context(&mut ctx, "diabloappears_vis", w_event, false);
        // Also verify an indoor visual box pushed on top does not hijack the outdoor light mask.
        push_context(&mut ctx, "indoor_box", 1.0, true);
        let records = runtime_directionals(&profiles, &ctx, BoxFlags::default(), None).unwrap();
        assert_eq!(records[0].entity, "global_key_light");
        assert_eq!(records[0].light_mask, expected_mask, "w_event={w_event}");
        assert_eq!(records[0].shadow_select, expected_shadow_select, "w_event={w_event}");
        let sets = light_sets(&records);
        assert_eq!(sets[1].len(), 2, "player directional set 1 must keep player_key_light and player_fill_light");
        assert!(sets[1].iter().any(|l| l.entity == "player_key_light"));
        assert!(sets[1].iter().any(|l| l.entity == "player_fill_light"));
    }
}
