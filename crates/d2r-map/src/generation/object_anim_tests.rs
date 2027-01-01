use super::*;
use crate::generation::object_pose::neutral_pose;

fn anim(duration: f32, loop_count: u64) -> ModeClip {
    ModeClip { clip: "c".into(), anim: Animation { name: "c".into(), duration, time_step: 1. / 30., tracks: vec![] }, loop_count, hold: false }
}

fn fixture() -> ObjectAnim {
    let clips = BTreeMap::from([(0, anim(1. / 30., 0)), (1, anim(0.3, 1)), (2, anim(1. / 30., 0)), (6, anim(0.1, 0))]);
    ObjectAnim { definition: "x".into(), skeleton: Skeleton { name: "s".into(), bones: vec![] }, skeleton_embedded: false, clips, models: BTreeMap::new() }
}

/// AUTHORED fixture: the clip clock (module notes, HYPOTHESIS rule).
#[test]
fn anim_clip_clock_plays_once_or_loops() {
    let a = fixture();
    // Operating, loopCount 1: runs 0.3 s, then holds the last pose.
    assert_eq!(a.clip_time(1, 0.1).map(|(_, t)| t), Some(0.1));
    assert_eq!(a.clip_time(1, 0.3).map(|(_, t)| t), Some(0.3));
    assert_eq!(a.clip_time(1, 5.).map(|(_, t)| t), Some(0.3));
    assert!(a.running(1, 0.29) && !a.running(1, 0.31));
    // loopCount 0: loops.
    let (_, t) = a.clip_time(6, 0.25).unwrap();
    assert!((t - 0.05).abs() < 1e-5, "{t}");
    assert!(a.running(6, 100.));
    // A one-frame loop never changes.
    assert!(!a.running(0, 0.) && !a.running(2, 9.));
    assert!(a.clip_time(4, 0.).is_none(), "no state for the mode");
    // The clock restarts on a mode change only.
    let c = ModeClock::observe(None, 0, 1.0);
    assert_eq!(ModeClock::observe(Some(c), 0, 2.0), c);
    let o = ModeClock::observe(Some(c), 2, 2.5);
    assert_eq!((o.mode, o.since), (2, 2.5));
    assert!((o.elapsed(2.75) - 0.25).abs() < 1e-6);
}

fn installed() -> &'static d2r_assets::gamefiles::GameFiles {
    d2r_assets::gamefiles::require()
}

fn defn(g: &d2r_assets::gamefiles::GameFiles, p: &str) -> Value {
    json(&g.read(p).unwrap_or_else(|e| panic!("{p}: {}", e.0)), p).unwrap()
}

/// Rotation angle (degrees) between the 3x3 parts of two row-major matrices.
fn angle(a: &Matrix, b: &Matrix) -> f32 {
    let r = |m: &Matrix, i: usize, j: usize| m[i * 4 + j];
    let mut tr = 0.;
    for i in 0..3 {
        for k in 0..3 {
            tr += r(a, i, k) * r(b, i, k);
        }
    }
    ((tr - 1.) / 2.).clamp(-1., 1.).acos().to_degrees()
}

/// Installed data (D2R_GAME_FILES), one run: the census of every door / stairs definition. Clip duration, loop
/// count and end pose (largest skin element change of the bound bones from the Neutral start), the draw form of
/// each part, and the Neutral start's distance from the bind pose. `ANIM_CENSUS=<file>`: also as JSON.
#[test]
#[ignore = "needs the installed game (D2R_GAME_FILES)"]
fn anim_door_census_installed() {
    let g = installed();
    let extra = ["destructibles/breakable_door.json", "trapdoor", "stair", "mephisto_door"];
    let mut defs: Vec<String> = g
        .paths()
        .map(|p| p.to_ascii_lowercase())
        .filter(|p| p.starts_with("data/hd/objects/") && p.ends_with(".json") && !p.contains("state_machine") && !p.contains("statemachine") && p.matches('/').count() == 4)
        .filter(|p| p.starts_with("data/hd/objects/doors/") || extra.iter().any(|e| p.contains(e)))
        .collect();
    defs.sort();
    defs.dedup();
    assert!(defs.len() >= 30, "{} definitions", defs.len());
    let mut read = |p: &str| g.read(p).map_err(|e| format!("{p}: {}", e.0));
    let mut rows = vec![];
    let (mut animated, mut matrix, mut rows_form) = (0, 0, 0);
    for d in &defs {
        let def = json(&read(d).unwrap(), d).unwrap();
        let Some(a) = ObjectAnim::load_all(d, &def, &mut read).unwrap_or_else(|e| panic!("{d}: {e}")) else {
            println!("anim {d}: no state machine / skeleton / clip");
            rows.push(serde_json::json!({"definition": d, "animated": false, "reason": "no state machine, skeleton or clip"}));
            continue;
        };
        let moves = a.moves().unwrap();
        animated += usize::from(moves);
        let bones = a.bound_bones();
        let base = a.pose_at(0, 0.).unwrap();
        let id = d2r_animation::identity();
        let neutral_dev = base.as_ref().map_or(f32::NAN, |p| bones.iter().map(|&b| max_diff(&p.skin[b], &id)).fold(0., f32::max));
        let mut modes = vec![];
        for (&mode, c) in &a.clips {
            let end = a.pose_at(mode, c.anim.duration).unwrap().unwrap();
            let delta = base.as_ref().map_or(f32::NAN, |p| bones.iter().map(|&b| max_diff(&end.skin[b], &p.skin[b])).fold(0., f32::max));
            modes.push(serde_json::json!({"mode": mode, "clip": c.clip, "duration": c.anim.duration, "loop_count": c.loop_count, "end_vs_neutral": delta}));
        }
        let mut parts = vec![];
        for (model, meshes) in &a.models {
            let form = if meshes.iter().all(|m| m.bind == Bind::Static) {
                "static"
            } else if a.needs_rows(model) {
                "rows"
            } else {
                "matrix"
            };
            if moves {
                match form {
                    "matrix" => matrix += 1,
                    "rows" => rows_form += 1,
                    _ => {}
                }
            }
            let binds: Vec<String> = meshes.iter().map(|m| format!("{}={:?}", m.name, m.bind)).collect();
            parts.push(serde_json::json!({"model": model, "form": form, "meshes": binds}));
        }
        println!("anim {d}: moves {moves}, neutral |skin-I| {neutral_dev:.4}, modes {}, parts {}", serde_json::to_string(&modes).unwrap(), serde_json::to_string(&parts).unwrap());
        rows.push(serde_json::json!({"definition": d, "animated": moves, "neutral_skin_dev": neutral_dev, "modes": modes, "parts": parts}));
    }
    println!("anim census: {} definitions, {animated} animated, {matrix} matrix parts, {rows_form} rows parts", defs.len());
    if let Ok(out) = std::env::var("ANIM_CENSUS") {
        std::fs::write(&out, serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
    }

    // The wooden doors: one rigid mesh on `main_bind_jnt`, an instance matrix; Opened is 90 degrees from Neutral.
    for d in ["data/hd/objects/doors/door_wooden_left.json", "data/hd/objects/doors/door_wooden_right.json", "data/hd/objects/doors/door_wooden_left_2.json"] {
        let a = ObjectAnim::load(d, &defn(g, d), &mut read).unwrap().unwrap_or_else(|| panic!("{d}: animated"));
        let (model, meshes) = a.models.iter().next().unwrap();
        assert!(matches!(meshes[..], [MeshAnim { bind: Bind::Rigid(_), .. }]), "{d}: {meshes:?}");
        let n = a.rigid_matrix(model, &a.pose(0, 0.).unwrap().unwrap()).unwrap();
        let o = a.rigid_matrix(model, &a.pose(2, 0.).unwrap().unwrap()).unwrap();
        let op_end = a.rigid_matrix(model, &a.pose(1, 10.).unwrap().unwrap()).unwrap();
        let ang = angle(&n, &o);
        println!("anim {d}: Neutral -> Opened {ang:.2} deg; Operating end -> Opened {:.3} deg", angle(&op_end, &o));
        assert!((ang - 90.).abs() < 2., "{d}: {ang}");
        assert!(angle(&op_end, &o) < 1., "{d}: Operating ends at the Opened pose");
        assert!(matches!(a.draw(model, &a.pose(2, 0.).unwrap().unwrap()).unwrap(), Draw::Matrix(_)));
        // The matrix form and the posed rows agree (the rows are the matrix applied per vertex).
        let pose = a.pose(2, 0.).unwrap().unwrap();
        let rows = a.rows(model, &pose).unwrap();
        assert_eq!(rows.len(), 1);
        let m = &meshes[0];
        let to_model = |b: &[u8], i: usize| {
            let r = &b[i * 20..i * 20 + 8];
            let k = (13. * crate::generation::object_pose::snorm16(r, 3)).exp2();
            [0, 1, 2].map(|c| crate::generation::object_pose::snorm16(r, c) * k)
        };
        let mut worst = 0f32;
        for i in (0..m.raw.count as usize).step_by(97) {
            let src = to_model(&m.raw.bytes[i * m.raw.stride as usize..], 0);
            let via = crate::generation::object_pose::point(&o, src);
            let got = to_model(&rows[0].1, i);
            worst = worst.max(via.iter().zip(&got).map(|(x, y)| (x - y).abs()).fold(0., f32::max));
        }
        println!("anim {d}: matrix vs rows max |d| {worst:.4} raw units");
        assert!(worst < 0.05, "{d}: {worst}");
    }
    // Two leaves on two bones: per-model rows.
    let d = "data/hd/objects/doors/door_cathedral_double.json";
    let a = ObjectAnim::load(d, &defn(g, d), &mut read).unwrap().unwrap();
    assert!(a.models.keys().all(|m| a.needs_rows(m)), "{d}");
}

/// Installed data: the skinned meshes pose exactly as before (`object_pose::neutral_pose`, the regular path's
/// rows) at the Neutral start, for the skinned objects and the skinned doors; rigid binding does not touch them.
#[test]
#[ignore = "needs the installed game (D2R_GAME_FILES)"]
fn anim_skinned_objects_pose_identically_installed() {
    let g = installed();
    let mut read = |p: &str| g.read(p).map_err(|e| format!("{p}: {}", e.0));
    let defs = [
        "data/hd/objects/chests/chest_5.json",
        "data/hd/objects/env_manmade/bed_1_act_1.json",
        "data/hd/objects/doors/door_courtyard_double_left.json",
        "data/hd/objects/doors/door_monastery_double_right.json",
        "data/hd/objects/doors/andariel_door.json",
        "data/hd/objects/doors/trapdoor.json",
    ];
    let mut compared = 0;
    for d in defs {
        let def = defn(g, d);
        let before = neutral_pose(&def, &mut read).unwrap();
        let a = ObjectAnim::load_all(d, &def, &mut read).unwrap().unwrap();
        let pose = a.pose(0, 0.).unwrap().unwrap();
        assert!(!before.is_empty(), "{d}: skinned");
        for p in &before {
            let rows = a.rows(&p.model, &pose).unwrap();
            let meshes = &a.models[&p.model];
            for m in &p.meshes {
                let mine = meshes.iter().find(|x| x.index == m.index).unwrap();
                assert!(matches!(mine.bind, Bind::Skinned(_)), "{d} {}", m.name);
                let (_, bytes) = rows.iter().find(|(n, _)| *n == m.name).unwrap();
                assert_eq!(bytes, &m.rows.bytes, "{d} {}: the same rows as neutral_pose", m.name);
                compared += 1;
            }
        }
        // read_model: skinned meshes keep their palette names and get no rigid bone.
        for (model, _) in &a.models {
            let bytes = read(model).unwrap();
            let src = read_model(&mut Reader::new(&bytes).unwrap()).unwrap();
            for m in src.meshes.iter().filter(|m| m.skinned) {
                assert!(m.rigid_bone.is_none() && !m.bone_names.is_empty(), "{model} {}", m.name);
            }
        }
    }
    println!("anim skinned identity: {compared} meshes byte-equal over {} definitions", defs.len());
    assert!(compared >= 6);
}

/// Installed data, round 1319 addition (root: every server object, containers too): every HD object definition with
/// a state machine. Per directory: definitions, animated ones, matrix and rows parts; one line per animated
/// definition outside `doors/` (its modes with duration x loop count, and its part forms).
#[test]
#[ignore = "needs the installed game (D2R_GAME_FILES)"]
fn anim_object_census_installed() {
    let g = installed();
    let mut read = |p: &str| g.read(p).map_err(|e| format!("{p}: {}", e.0));
    let mut defs: Vec<String> = g
        .paths()
        .map(|p| p.to_ascii_lowercase())
        .filter(|p| p.starts_with("data/hd/objects/") && p.ends_with(".json") && p.matches('/').count() == 4 && !p.contains("state_machine") && !p.contains("statemachine"))
        .collect();
    defs.sort();
    defs.dedup();
    // dir -> (definitions, with clips, animated, matrix parts, rows parts)
    let mut per: BTreeMap<String, [usize; 5]> = BTreeMap::new();
    let mut errors = vec![];
    let mut embedded = 0;
    for d in &defs {
        let dir = d.split('/').nth(3).unwrap_or("").to_string();
        let Ok(def) = json(&read(d).unwrap(), d) else { continue };
        if def["entities"].as_array().is_none() {
            continue;
        }
        let row = per.entry(dir.clone()).or_default();
        row[0] += 1;
        let a = match ObjectAnim::load_all(d, &def, &mut read) {
            Ok(Some(a)) => a,
            Ok(None) => continue,
            Err(e) => {
                errors.push(format!("{d}: {e}"));
                continue;
            }
        };
        row[1] += 1;
        if a.skeleton_embedded {
            embedded += 1;
        }
        if !a.moves().unwrap_or(false) {
            continue;
        }
        row[2] += 1;
        let mut forms = vec![];
        for (model, meshes) in &a.models {
            if meshes.iter().all(|m| m.bind == Bind::Static) {
                continue;
            }
            let rows = a.needs_rows(model);
            row[if rows { 4 } else { 3 }] += 1;
            forms.push(format!("{}={}", model.rsplit('/').next().unwrap_or(model), if rows { "rows" } else { "matrix" }));
        }
        if dir != "doors" {
            let modes: Vec<String> = a.clips.iter().map(|(m, c)| format!("{m}:{:.2}x{}", c.anim.duration, c.loop_count)).collect();
            println!("anim object {d}: modes [{}] parts [{}]", modes.join(" "), forms.join(" "));
        }
    }
    for (dir, r) in &per {
        println!("anim objects/{dir}: {} definitions, {} with clips, {} animated, {} matrix parts, {} rows parts", r[0], r[1], r[2], r[3], r[4]);
    }
    for e in &errors {
        println!("anim object load WITHHELD {e}");
    }
    let total: [usize; 5] = per.values().fold([0; 5], |mut t, r| {
        for i in 0..5 {
            t[i] += r[i];
        }
        t
    });
    println!("anim objects: {} definitions, {} with clips, {} animated, {} matrix parts, {} rows parts, {} load errors, {} on the embedded skeleton", total[0], total[1], total[2], total[3], total[4], errors.len(), embedded);
    assert!(per.get("containers").or(per.get("chests")).is_some_and(|r| r[2] > 0), "an animated container");
}

/// loadperf Report 71A: `ObjectAnim::rows_fast` must match `ObjectAnim::rows`
/// bit-for-bit for both `Bind::Rigid` and `Bind::Skinned` meshes.
#[test]
fn object_anim_rows_fast_matches_legacy() {
    let mut raw_bytes = Vec::with_capacity(4 * 20);
    for i in 0..4i16 {
        let mut row = [0u8; 20];
        row[0..2].copy_from_slice(&(i * 1200 + 300).to_le_bytes());
        row[2..4].copy_from_slice(&(i * 900 - 400).to_le_bytes());
        row[4..6].copy_from_slice(&(i * 700 + 150).to_le_bytes());
        row[6..8].copy_from_slice(&0i16.to_le_bytes());
        // Packed normal/tangent bytes (valid non-zero 4-byte oct/snorm fields)
        row[8..12].copy_from_slice(&[127u8, 128, 200, 128]);
        row[12..16].copy_from_slice(&[200u8, 128, 127, 255]);
        row[16..20].copy_from_slice(&[10u8, 20, 30, 40]);
        raw_bytes.extend_from_slice(&row);
    }
    let fields = vec![
        crate::generation::model_import::RawField { name: "Position".into(), kind: 17, array: 4, offset: 0, size: 8 },
        crate::generation::model_import::RawField { name: "Normal".into(), kind: 13, array: 4, offset: 8, size: 4 },
        crate::generation::model_import::RawField { name: "Tangent".into(), kind: 13, array: 4, offset: 12, size: 4 },
        crate::generation::model_import::RawField { name: "TextureCoordinates0".into(), kind: 21, array: 2, offset: 16, size: 4 },
    ];
    let raw = RawBlock { stride: 20, count: 4, bytes: raw_bytes, fields };
    let vscale = 0.0025_f32;
    let scale = gr2_skin_scale(vscale);
    let prep = prepare_skin_vertices(&raw, scale).unwrap();
    let rigid_weights = vec![([0u32; 4], [1.0, 0.0, 0.0, 0.0]); 4];
    let skin_weights = vec![
        ([0, 1, 0, 0], [0.7, 0.3, 0.0, 0.0]),
        ([0, 1, 0, 0], [0.25, 0.75, 0.0, 0.0]),
        ([1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        ([0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0]),
    ];
    let mut models = BTreeMap::new();
    models.insert(
        "test.model".to_string(),
        vec![
            MeshAnim { index: 0, name: "rigid_leaf".into(), bind: Bind::Rigid(0), raw: raw.clone(), weights: vec![], vertex_scale: vscale, prepared: Some((scale, Arc::new(SkinSource::new(prep.clone(), rigid_weights, 1)))) },
            MeshAnim { index: 1, name: "skinned_body".into(), bind: Bind::Skinned(vec![0, 1]), raw, weights: vec![], vertex_scale: vscale, prepared: Some((scale, Arc::new(SkinSource::new(prep, skin_weights, 2)))) },
        ],
    );
    let anim = ObjectAnim {
        definition: "test.json".into(),
        skeleton: d2r_assets::skeleton::Skeleton { name: "test".into(), bones: vec![] },
        skeleton_embedded: false,
        clips: BTreeMap::new(),
        models,
    };
    let pose = Pose {
        local: vec![],
        world: vec![],
        skin: vec![
            [0.8660254, 0.0, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, -0.5, 0.0, 0.8660254, 0.0, 1.2, -0.4, 0.8, 1.0],
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.8660254, -0.5, 0.0, 0.0, 0.5, 0.8660254, 0.0, -0.3, 0.9, 0.2, 1.0],
        ],
    };
    let legacy = anim.rows("test.model", &pose).unwrap();
    let fast = anim.rows_fast("test.model", &pose).unwrap();
    assert_eq!(fast, legacy, "rows_fast must match rows bit-for-bit");
}

/// AUTHORED fixture: a held mode stays on its first pose and never runs.
#[test]
fn still_held_mode_holds_the_first_pose() {
    let mut a = fixture();
    a.clips.get_mut(&6).unwrap().hold = true;
    assert_eq!(a.clip_time(6, 0.25).map(|(_, t)| t), Some(0.));
    assert!(!a.running(6, 0.05) && !a.running(6, 100.));
    assert_eq!(a.held_modes(), vec![6]);
    let j = "{\n  \"null\":   { \"asset_path\": \"dummy\" },\n  \"casket_5\":   { \"asset_path\": \"caskets\" },\n  \"casket_5\":   { \"asset_path\": \"caskets\" },\n  \"fountain_1\":   { \"asset_path\": \"wells\" }\n}";
    let t = "Name\t*ID\tFrameDelta0\tFrameDelta1\tFrameDelta2\tFrameDelta3\tFrameDelta4\tFrameDelta5\tFrameDelta6\tFrameDelta7\n\
Null\t0\t0\t0\t0\t0\t0\t0\t0\t0\nCasket5\t1\t0\t256\t0\t0\t0\t0\t0\t0\nExpansion\t\t\t\t\t\t\t\t\t\nCasketX\t2\t0\t256\t128\t0\t0\t0\t0\t0\nFountain1\t3\t128\t128\t128\t0\t0\t0\t0\t0";
    let m = classic_still_table(j, t).unwrap();
    assert_eq!(&m["casket_5"][..3], &[true, false, false], "a key holds a mode only when every row with it is still");
    assert_eq!(&m["fountain_1"][..3], &[false, false, false]);
    assert!(classic_still_table(j, "Name\t*ID\tFrameDelta0\tFrameDelta1\tFrameDelta2\tFrameDelta3\tFrameDelta4\tFrameDelta5\tFrameDelta6\tFrameDelta7\nA\t0\t0\t0\t0\t0\t0\t0\t0\t0").is_err());
}

/// INSTALLED: the Catacombs casket holds its closed pose in Neutral; the opening still plays; ambient seamless
/// FrameDelta-0 loops keep running; wells keep their water loops.
#[test]
fn still_installed_census() {
    let g = installed();
    let mut read = |p: &str| g.read(p).map_err(|e| format!("{p}: {}", e.0));
    let load = |d: &str, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>| {
        let def = json(&read(d).unwrap(), d).unwrap();
        ObjectAnim::load_all(d, &def, read).unwrap().unwrap_or_else(|| panic!("{d}: animated"))
    };
    let c = load("data/hd/objects/caskets/casket_5.json", &mut read);
    println!("still casket_5: held modes {:?}", c.held_modes());
    assert!(c.held_modes().contains(&0), "casket_5 Neutral held");
    assert!(!c.running(0, 0.1) && c.clip_time(0, 0.1).map(|(_, t)| t) == Some(0.));
    assert!(!c.clips[&1].hold && c.running(1, 0.05), "Operating plays");
    for (d, held) in [
        ("data/hd/objects/env_manmade/hole_in_ground.json", true),
        ("data/hd/objects/env_manmade/diablo_seal_1.json", true),
        ("data/hd/objects/characters/guard_on_a_stick.json", false),
        ("data/hd/objects/fountains/fountain_1.json", false),
    ] {
        let Ok(b) = read(d) else { continue };
        let def = json(&b, d).unwrap();
        if let Some(a) = ObjectAnim::load_all(d, &def, &mut read).unwrap() {
            let (p0, p1) = (a.pose_at(0, 0.).unwrap().unwrap(), a.pose_at(0, a.clips[&0].anim.duration).unwrap().unwrap());
            let seam = a.bound_bones().iter().map(|&j| max_diff(&p0.skin[j], &p1.skin[j])).fold(0f32, f32::max);
            println!("still {d}: held modes {:?}, Neutral end-start {seam:e}", a.held_modes());
            assert_eq!(a.held_modes().contains(&0), held, "{d}");
        }
    }
}
