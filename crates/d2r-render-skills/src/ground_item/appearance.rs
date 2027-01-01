use crate::map_actor::{ModelInstances, actor_world};
use crate::map_viewer::M4;
use d2r_animation::{Transform, compose, multiply};
use d2r_assets::{
    actor::read_actor_definition, gr2::Reader, skeleton::read_skeleton, source::AssetSource,
};
use d2r_map::generation::object_pose::{bundle_path, mode_clip};
use serde_json::Value;

mod cap_ground;
// The four skinned gold pile meshes.
mod gold_ground;
// The other skinned dropped-item meshes (boots, belts, armor, quivers).
mod skinned_ground;

pub struct Appearance {
    pub models: ModelInstances,
    pub local: M4,
    pub count: usize,
    pub half_extent: f32,
    /// The part of `local` after the cog pose (definition offset x root rotation),
    /// so a cog sample of the drop clip gives the instance matrix at that time.
    pub tail: M4,
    /// (skeleton, state machine) of the entity, the key of the Ground clip.
    pub rig: (String, String),
    /// Cap's poses are stored in model-index order, including the settled final pose.
    pub connected_skin_duration: Option<f32>,
    /// XZ centre of the settled drawn mesh AABB relative to the unit
    /// root, so the ground-item gleam centres on items whose entity carries a non-zero `TransformDefinitionComponent`
    /// offset (such as `gold_small..xlarge.json`).
    pub settled_center_xz: [f32; 2],
}

/// Raw GR2 `Position` SNORM16x4 rows already carry
/// `exp2(13 * snorm16(w)) == mesh.vertex_scale` (verified on `quilted_armor` 5.7631 vs 5.7623, `leather_armor`
/// 5.4547 vs 5.4544, `breast_plate` 5.6176 vs 5.6183, `cap_hat` 1.0, `leather_boots` 1.0, matching
/// `map_actor` and `caster_bounds::raw20_position`). Passing `mesh.vertex_scale` to `object_pose::skin_rows`
/// scales positions by `vertex_scale` a second time and divides the result by `vertex_scale`, shrinking every bone
/// translation by `1 / vertex_scale` (5.76x on chest armors: underground swing and 3.5 HD landing offset).
/// Passing `1.0` keeps positions and skin translations in model units. Off: `D2R_GROUND_SKIN_UNIT_SCALE=0`.
pub(super) fn skin_scale(vertex_scale: f32) -> f32 {
    if std::env::var_os("D2R_GROUND_SKIN_UNIT_SCALE").is_some_and(|v| v == "0") {
        vertex_scale
    } else {
        d2r_map::generation::object_pose::gr2_skin_scale(vertex_scale)
    }
}

type Error = Box<dyn std::error::Error>;

/// Read the dropped-item flip clip from Ground mode 3, falling back to Dropping mode 5
/// (installed `dropped_items_xbows_flip_sw.json` used by `circlet`, `coronet`, `tiara`, and `diadem` declares only
/// `modeId: 5` and `modeId: 0`).
pub(crate) fn ground_mode_clip(states: &Value) -> std::result::Result<(String, String), String> {
    mode_clip(states, 3).or_else(|_| mode_clip(states, 5))
}

// Exported clips include authoring helpers and a second, static copy of the rig. Select the
// animated track group with the installed skeleton name before binding its transform tracks.
fn settled(skeleton: &[u8], bundle: &[u8], clip: &str, file: Option<&str>) -> Result<M4, Error> {
    let (_, track) = cog_samples(skeleton, bundle, clip, file, 0)?;
    track.last().copied().ok_or_else(|| "missing animated dropped-item rig".into())
}

/// The cog world of `clip` from the same animated track group as [`settled`],
/// with the clip duration. `steps == 0`: one sample at the duration (the settled pose); otherwise `steps + 1`
/// samples at `duration * i / steps`.
pub(crate) fn cog_samples(
    skeleton: &[u8],
    bundle: &[u8],
    clip: &str,
    file: Option<&str>,
    steps: usize,
) -> Result<(f32, Vec<M4>), Error> {
    let (sk, group) = ground_clip(skeleton, bundle, clip, file)?;
    let bone = sk.bones.iter().position(|b| b.name == "cog").ok_or("no dropped-item cog")?;
    // Multiplying then dividing in f32 can round the final sample past the clip.
    // Append the authored endpoint directly, also the only sample for a settled pose.
    let times = (0..steps)
        .map(|i| group.duration * i as f32 / steps as f32)
        .chain(std::iter::once(group.duration));
    let mut track = Vec::with_capacity(steps + 1);
    for t in times {
        track.push(d2r_animation::pose_original(&sk, &group, t)?.world[bone]);
    }
    Ok((group.duration, track))
}

fn ground_clip(skeleton: &[u8], bundle: &[u8], clip: &str, file: Option<&str>)
    -> Result<(d2r_assets::skeleton::Skeleton, d2r_animation::Animation), Error>
{
    let sk = read_skeleton(&mut Reader::new(skeleton)?)?;
    let mut r = Reader::new(bundle)?;
    // The state binding can be an alias for the animation named by its filename.
    // Ground cap flips use `dropped_items_cap_flip_NE_2` for the installed `dropped_items_cap_flip_NE`.
    let clip = if let Some(stem) = file.and_then(|file| file.rsplit('/').next()).and_then(|file| file.strip_suffix(".animation"))
        && stem != clip
    {
        let names = d2r_animation::decode::animation_names(&mut r)?;
        if !names.iter().any(|name| name == clip) && names.iter().filter(|name| *name == stem).count() == 1 {
            stem
        } else {
            clip
        }
    } else {
        clip
    };
    let a = d2r_animation::decode::read_animation(&mut r, clip)?;
    let f = r.find(r.root(), "Animations")?;
    for an in r.array(f)? {
        let f = r.find(an, "Name")?;
        if r.string(f)? != clip {
            continue;
        }
        let f = r.find(an, "TrackGroups")?;
        let mut start = 0;
        let mut selected = None;
        for g in r.array(f)? {
            let f = r.find(g, "Name")?;
            let name = r.string(f)?;
            let f = r.find(g, "TransformTracks")?;
            let count = r.array(f)?.len();
            let tracks = &a.tracks[start..start + count];
            start += count;
            if name != sk.name
                || !tracks.iter().any(|t| {
                    [&t.position, &t.orientation, &t.scale]
                        .into_iter()
                        .any(|c| c.controls.windows(2).any(|pair| pair[0] != pair[1]))
                })
            {
                continue;
            }
            if selected.is_some() {
                return Err("ambiguous animated dropped-item rig".into());
            }
            let group = d2r_animation::Animation {
                name: a.name.clone(),
                duration: a.duration,
                time_step: a.time_step,
                tracks: tracks.to_vec(),
            };
            selected = Some(group);
        }
        return selected.map(|group| (sk, group)).ok_or_else(|| "missing animated dropped-item rig".into());
    }
    Err("missing Ground clip".into())
}

impl Appearance {
    pub fn load(
        src: &mut dyn AssetSource,
        unit: &str,
        poses: &mut std::collections::BTreeMap<(String, String), M4>,
    ) -> Result<Self, Error> {
        Self::load_inner(src, unit, poses, false)
    }

    pub fn load_connected_ground(
        src: &mut dyn AssetSource,
        unit: &str,
        poses: &mut std::collections::BTreeMap<(String, String), M4>,
    ) -> Result<Self, Error> {
        Self::load_inner(src, unit, poses, true)
    }

    fn load_inner(
        src: &mut dyn AssetSource,
        unit: &str,
        poses: &mut std::collections::BTreeMap<(String, String), M4>,
        use_authored_filename: bool,
    ) -> Result<Self, Error> {
        let asset = src.read(unit)?;
        let def = read_actor_definition(asset.bytes(), "")?;
        let json: Value = serde_json::from_slice(asset.bytes())?;
        let paths = crate::map_cows::item_models_lod0(asset.bytes())?;
        let key = (def.skeleton.clone(), def.state_machine.clone());
        let use_cap_skin = use_authored_filename && unit == cap_ground::ENTITY;
        let use_gold_skin = use_authored_filename && gold_ground::ENTITIES.contains(&unit);
        // One model with one skinned mesh is skinned over its Ground clip (`skinned_ground`).
        let use_item_skin = use_authored_filename && !use_cap_skin && !use_gold_skin && {
            let refs: Vec<_> = paths.iter().map(String::as_str).collect();
            skinned_ground::applies(src, &refs)?
        };
        let pose = if use_cap_skin || use_gold_skin || use_item_skin {
            // Palette bones are descendants of COG. Their posed vertices already include that motion.
            d2r_animation::identity()
        } else if let Some(&pose) = poses.get(&key) {
            pose
        } else {
            let states: Value = serde_json::from_slice(src.read(&def.state_machine)?.bytes())?;
            let (clip, file) = ground_mode_clip(&states)?;
            let pose = settled(
                src.read(&def.skeleton)?.bytes(),
                src.read(&bundle_path(&file))?.bytes(),
                &clip,
                use_authored_filename.then_some(file.as_str()),
            )?;
            poses.insert(key, pose);
            pose
        };
        let root = json["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| {
                e["components"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|v| v["type"] == "UnitRootComponent"))
            })
            .ok_or("no item root")?;
        let component = |name: &str| {
            root["components"]
                .as_array()?
                .iter()
                .find(|c| c["type"] == name)
        };
        let vec3 = |v: &Value| -> Result<[f32; 3], Error> {
            Ok([
                v["x"].as_f64().ok_or("x")? as f32,
                v["y"].as_f64().ok_or("y")? as f32,
                v["z"].as_f64().ok_or("z")? as f32,
            ])
        };
        let quat = |v: &Value| -> Result<[f32; 4], Error> {
            let [x, y, z] = vec3(v)?;
            Ok([x, y, z, v["w"].as_f64().ok_or("w")? as f32])
        };
        let root_def = component("UnitRootComponent").ok_or("item root")?;
        let rotation = actor_world(quat(&root_def["rotationOverride"])?, 0., [0.; 3])?;
        let offset = if let Some(t) = component("TransformDefinitionComponent") {
            let [x, y, z] = vec3(&t["scale"])?;
            compose(&Transform {
                flags: 7,
                translation: vec3(&t["position"])?,
                rotation: quat(&t["orientation"])?,
                scale: [x, 0., 0., 0., y, 0., 0., 0., z],
            })?
        } else {
            d2r_animation::identity()
        };
        let mut layers = Vec::new();
        for model in &def.models {
            let path = d2r_assets::actor::diagnostic_lod_path(&model.logical_filename, 0)?;
            layers.push((path, model.visible_layers));
        }
        let refs: Vec<_> = paths.iter().map(String::as_str).collect();
        let layers: Vec<_> = layers.iter().map(|(p, m)| (p.as_str(), *m)).collect();
        let (models, connected_skin_duration) = if use_cap_skin {
            let (models, duration) = cap_ground::load(src, (&def.skeleton, &def.state_machine), &refs, &layers)?;
            (models, Some(duration))
        } else if use_gold_skin {
            // The gold pile skin (`gold_ground`).
            let (models, duration) = gold_ground::load(src, (&def.skeleton, &def.state_machine), &refs, &layers)?;
            (models, Some(duration))
        } else if use_item_skin {
            // The skinned dropped-item meshes of any other kind (`skinned_ground`).
            let (models, duration) = skinned_ground::load(src, (&def.skeleton, &def.state_machine), &refs, &layers)?;
            (models, Some(duration))
        } else {
            (ModelInstances::load_layers(src, &refs, &[], &Default::default(), &layers)?, None)
        };
        if !models.raw20_vertex_streams().any(|s| !s.is_empty()) {
            return Err("no drawable ground mesh".into());
        }
        let local = multiply(&multiply(&pose, &offset), &rotation);
        let tail = multiply(&offset, &rotation);
        let mut half_extent = 0.0_f32;
        for rows in models.raw20_vertex_streams() {
            let bounds = d2r_map::caster_bounds::raw20_world_aabb(rows, &local)?;
            for value in bounds.into_iter().flatten() {
                half_extent = half_extent.max(value.abs());
            }
        }
        // XZ centre of the settled pose (last model index for skinned drop clips, else all rigid parts).
        let mut settled_aabb = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        let settled_indices: std::ops::Range<usize> = if connected_skin_duration.is_some() {
            let last = crate::ground_actors::DROP_STEPS;
            last..last + 1
        } else {
            0..paths.len()
        };
        for idx in settled_indices {
            let standard = models.drawable_meshes(idx).iter().map(|mesh| mesh.raw20.as_slice());
            for rows in standard.chain(models.glass_vertex_streams(idx)) {
                if let Ok(b) = d2r_map::caster_bounds::raw20_world_aabb(rows, &local) {
                    for c in 0..3 {
                        settled_aabb[0][c] = settled_aabb[0][c].min(b[0][c]);
                        settled_aabb[1][c] = settled_aabb[1][c].max(b[1][c]);
                    }
                }
            }
        }
        let settled_center_xz = if settled_aabb[0][0].is_finite() && settled_aabb[1][0].is_finite() {
            [0.5 * (settled_aabb[0][0] + settled_aabb[1][0]), 0.5 * (settled_aabb[0][2] + settled_aabb[1][2])]
        } else {
            [0.0, 0.0]
        };
        Ok(Self {
            models,
            count: paths.len(),
            local,
            half_extent,
            tail,
            rig: (def.skeleton.clone(), def.state_machine.clone()),
            connected_skin_duration,
            settled_center_xz,
        })
    }
    pub fn world(&self, pos: [f32; 3]) -> M4 {
        let mut world = self.local;
        for (v, offset) in world[12..15].iter_mut().zip(pos) {
            *v += offset
        }
        world
    }
}

#[cfg(test)]
mod drop_trajectory_audit_tests {
    use super::*;

    #[test]
    #[ignore = "reads installed Bone Helm and Quill ground clips"]
    fn installed_drop_tracks_end_at_the_settled_pose() {
        use crate::ground_actors::DROP_STEPS;
        let game = d2r_assets::gamefiles::require();
        for unit in [
            "data/hd/items/armor/helmet/bone_helm.json",
            "data/hd/items/misc/body_part/quill.json",
        ] {
            let def = read_actor_definition(&game.read(unit).unwrap(), "").unwrap();
            let states: Value = serde_json::from_slice(&game.read(&def.state_machine).unwrap()).unwrap();
            let (clip, file) = ground_mode_clip(&states).unwrap();
            let skeleton = game.read(&def.skeleton).unwrap();
            let bundle = game.read(&bundle_path(&file)).unwrap();
            let (sk, group) = ground_clip(&skeleton, &bundle, &clip, Some(&file)).unwrap();
            let cog = sk.bones.iter().position(|b| b.name == "cog").unwrap();
            let pose = |t| d2r_animation::pose_original(&sk, &group, t).unwrap().world[cog];
            let old_end = group.duration * DROP_STEPS as f32 / DROP_STEPS as f32;
            println!("DROP_ENDPOINT {unit} clip={clip} duration={:08x} prior_end={:08x}",
                group.duration.to_bits(), old_end.to_bits());
            let (duration, track) = cog_samples(&skeleton, &bundle, &clip, Some(&file), DROP_STEPS).unwrap();
            assert_eq!(duration, group.duration);
            assert_eq!(track.len(), DROP_STEPS + 1);
            assert_eq!(track[0], pose(0.), "{unit}");
            assert_eq!(track[DROP_STEPS], pose(duration), "{unit}");
            assert_eq!(track[DROP_STEPS], settled(&skeleton, &bundle, &clip, Some(&file)).unwrap(), "{unit}");
        }
    }

    #[test]
    fn rigid_cog_inverse_world_audit() {
        let gf = d2r_assets::gamefiles::require();
        for unit in [
            "data/hd/items/weapon/sword/short_sword.json",
            "data/hd/items/misc/potion/greater_healing_potion.json",
            "data/hd/items/misc/gem/chipped_diamond.json",
            "data/hd/items/armor/torso/leather_armor.json",
        ] {
            let Ok(asset) = gf.read(unit) else { continue };
            let Ok(def) = read_actor_definition(&asset, "") else { continue };
            let Ok(states) = gf.read(&def.state_machine).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| d2r_assets::Error(e.to_string()))) else { continue };
            let Ok((clip, file)) = mode_clip(&states, 3) else { continue };
            let Ok(sk_b) = gf.read(&def.skeleton) else { continue };
            let Ok(an_b) = gf.read(&bundle_path(&file)) else { continue };
            let Ok((sk, grp)) = ground_clip(&sk_b, &an_b, &clip, Some(&file)) else { continue };
            let Some(bone) = sk.bones.iter().position(|b| b.name == "cog") else { continue };
            let inv = sk.bones[bone].inverse;
            let p0 = d2r_animation::pose_original(&sk, &grp, 0.0).unwrap();
            let pm = d2r_animation::pose_original(&sk, &grp, grp.duration * 0.5).unwrap();
            let p1 = d2r_animation::pose_original(&sk, &grp, grp.duration).unwrap();
            eprintln!(
                "DROP_AUDIT {unit} dur={:.3}s inv_t=[{:.3},{:.3},{:.3}] inv_diag=[{:.3},{:.3},{:.3}] world0=[{:.2},{:.2},{:.2}] worldM=[{:.2},{:.2},{:.2}] world1=[{:.2},{:.2},{:.2}] skin0=[{:.2},{:.2},{:.2}] skin1=[{:.2},{:.2},{:.2}]",
                grp.duration,
                inv[12], inv[13], inv[14], inv[0], inv[5], inv[10],
                p0.world[bone][12], p0.world[bone][13], p0.world[bone][14],
                pm.world[bone][12], pm.world[bone][13], pm.world[bone][14],
                p1.world[bone][12], p1.world[bone][13], p1.world[bone][14],
                p0.skin[bone][12], p0.skin[bone][13], p0.skin[bone][14],
                p1.skin[bone][12], p1.skin[bone][13], p1.skin[bone][14],
            );
        }
    }

    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES)"]
    fn ground_item_full_census() {
        let gf = d2r_assets::gamefiles::require();
        let read = |p: &str| gf.read(p).map_err(|e| e.to_string());
        let mut src = crate::map_cows::ReadSource(&read);
        let items_bytes = gf.read(crate::weaponcast::ITEMS_JSON).unwrap();
        let items: Value = serde_json::from_slice(&items_bytes).unwrap();
        let mut seen_entities = std::collections::BTreeSet::new();
        let mut poses = std::collections::BTreeMap::new();
        let mut ok_rigid = 0usize;
        let mut ok_skinned = 0usize;
        let mut err_load: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        let mut err_track: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        let mut anomalies: Vec<String> = Vec::new();

        for entry in items.as_array().unwrap() {
            let Some(obj) = entry.as_object() else { continue };
            for (code, info) in obj {
                let Some(asset) = info["asset"].as_str() else { continue };
                let entity = match crate::ground_actors::entity_path(
                    asset,
                    &crate::ground_actors::ITEM_DIRS,
                    &mut |p| gf.read(p).is_ok(),
                ) {
                    Ok(p) => p,
                    Err(e) => {
                        err_load.entry(format!("resolve: {e}")).or_default().push(format!("{code}:{asset}"));
                        continue;
                    }
                };
                if !seen_entities.insert(entity.clone()) {
                    continue;
                }
                match Appearance::load_connected_ground(&mut src, &entity, &mut poses) {
                    Ok(app) => {
                        if let Some(dur) = app.connected_skin_duration {
                            ok_skinned += 1;
                            let mut ys = Vec::new();
                            let mut xzs = Vec::new();
                            for step in [0usize, 10, 25, 40, 50, 75, 90, 100] {
                                let mut ymin = f32::INFINITY;
                                let mut ymax = f32::NEG_INFINITY;
                                let mut xc = 0.0f32;
                                let mut zc = 0.0f32;
                                let mut n = 0usize;
                                for m in app.models.drawable_meshes(step) {
                                    if let Ok(b) = d2r_map::caster_bounds::raw20_world_aabb(&m.raw20, &app.local) {
                                        ymin = ymin.min(b[0][1]);
                                        ymax = ymax.max(b[1][1]);
                                        xc += 0.5 * (b[0][0] + b[1][0]);
                                        zc += 0.5 * (b[0][2] + b[1][2]);
                                        n += 1;
                                    }
                                }
                                ys.push((ymin, ymax));
                                xzs.push(if n > 0 { (xc / n as f32, zc / n as f32) } else { (0.0, 0.0) });
                            }
                            let peak = ys.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
                            let low = ys.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
                            if low < -2.0 || peak < 3.0 || entity.contains("quilted_armor") || entity.contains("breast_plate") || entity.contains("leather_armor") || entity.contains("gold_") || entity.contains("cap_hat") || entity.contains("flail") {
                                anomalies.push(format!(
                                    "SKIN {entity} dur={dur:.3}s y0=[{:.2},{:.2}] y25=[{:.2},{:.2}] y50=[{:.2},{:.2}] y100=[{:.2},{:.2}] low={low:.2} peak={peak:.2} xz0=({:.2},{:.2}) xz100=({:.2},{:.2})",
                                    ys[0].0, ys[0].1, ys[2].0, ys[2].1, ys[4].0, ys[4].1, ys[7].0, ys[7].1,
                                    xzs[0].0, xzs[0].1, xzs[7].0, xzs[7].1
                                ));
                            }
                        } else {
                            ok_rigid += 1;
                            let states_b = gf.read(&app.rig.1).unwrap();
                            let states: Value = serde_json::from_slice(&states_b).unwrap();
                            match ground_mode_clip(&states).and_then(|(clip, file)| {
                                let sk = gf.read(&app.rig.0).map_err(|e| e.to_string())?;
                                let an = gf.read(&bundle_path(&file)).map_err(|e| e.to_string())?;
                                cog_samples(&sk, &an, &clip, Some(&file), 20).map_err(|e| e.to_string())
                            }) {
                                Ok((dur, samples)) => {
                                    let mut ymins = Vec::new();
                                    let mut ymaxs = Vec::new();
                                    for s in &samples {
                                        let m = multiply(s, &app.tail);
                                        let mut y0 = f32::INFINITY;
                                        let mut y1 = f32::NEG_INFINITY;
                                        for rows in app.models.raw20_vertex_streams() {
                                            if let Ok(b) = d2r_map::caster_bounds::raw20_world_aabb(rows, &m) {
                                                y0 = y0.min(b[0][1]);
                                                y1 = y1.max(b[1][1]);
                                            }
                                        }
                                        ymins.push(y0);
                                        ymaxs.push(y1);
                                    }
                                    let low = ymins.iter().copied().fold(f32::INFINITY, f32::min);
                                    let peak = ymaxs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                                    if low < -2.0 || peak < 3.0 || entity.contains("short_sword") || entity.contains("potion") || entity.contains("javelin") || entity.contains("ring") || entity.contains("amulet") {
                                        anomalies.push(format!(
                                            "RIGID {entity} dur={dur:.3}s y0=[{:.2},{:.2}] yM=[{:.2},{:.2}] y1=[{:.2},{:.2}] low={low:.2} peak={peak:.2}",
                                            ymins[0], ymaxs[0], ymins[10], ymaxs[10], ymins[20], ymaxs[20]
                                        ));
                                    }
                                }
                                Err(e) => {
                                    err_track.entry(e).or_default().push(entity.clone());
                                }
                            }
                        }
                    }
                    Err(e) => {
                        err_load.entry(e.to_string()).or_default().push(entity.clone());
                    }
                }
            }
        }
        eprintln!("ITEM_CENSUS unique={} ok_rigid={} ok_skinned={} load_err_groups={} track_err_groups={}", seen_entities.len(), ok_rigid, ok_skinned, err_load.len(), err_track.len());
        for (k, v) in &err_load {
            eprintln!("  LOAD_ERR ({}): {} -> {:?}", v.len(), k, &v[..v.len().min(6)]);
        }
        for (k, v) in &err_track {
            eprintln!("  TRACK_ERR ({}): {} -> {:?}", v.len(), k, &v[..v.len().min(6)]);
        }
        for a in anomalies.iter().take(60) {
            eprintln!("  {a}");
        }
        assert_eq!(err_track.len(), 0, "unexpected ground item drop-track errors: {err_track:?}");
        let unexpected_load: Vec<_> = err_load.iter().filter(|(k, _)| !k.contains("gold/gold")).collect();
        assert!(unexpected_load.is_empty(), "unexpected ground item load errors: {unexpected_load:?}");
    }
}
