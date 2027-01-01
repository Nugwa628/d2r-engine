//! `Diablo_Standard_Mesh.pkma` model bodies of the Druid elemental programs
//! drawn as models with their own embedded material, the route of the Blessed Hammer body (`hammer_body112`).
//!
//! Source: the installed renderers of these programs are `Diablo_Standard_Mesh.pkma` with only `General.Mesh`
//! set (no texture property; renderer dump with the `d2r-particles` example `bonfire_state`). As found for the
//! Blessed Hammer (docs/BLESSED_HAMMER_BETA.md), the Standard feature set takes the model and its embedded albedo
//! (ALB / NRM / ORM groups of the `.model`). The particle packager has no Standard material adapter (packaging
//! `omit_standard_mesh`), so these records drew as flat white meshes (Molten Boulder ball, Volcano base, Volcano
//! rocks, Armageddon rocks). Here the records are omitted from the pack and every live particle of each Standard
//! renderer stages its model (`ModelInstances`, `apply_material_blocks`) at the particle's position,
//! scale and orientation (the `Core` input rule: unnamed semantic 0 / 1 / 14, enable 2), relative to the
//! effect anchor as the hammer body.
//!
//! druid-skills3 (CL1.skill-222/231/241): a Standard renderer with a set `Animation` property draws its model posed by
//! its own clip (`Animation.Skeleton`, `Animation.AnimationFile` in the folder's `combined.animations`,
//! `Animation.Speed`, `Animation.LoopCount`; SOURCE renderer properties, e.g. the vine pods' `vine_beast_neutralfade`
//! clip that sinks the dirt mound). Clip time = particle age x speed; a finite LoopCount holds the last pose after its
//! plays, 0 wraps (the vine pod rule of `animated_mesh`, HYPOTHESIS). The clip is sampled at
//! [`ANIM_HZ`] into pose variants of one model set (shared textures); each live particle stages the variant of
//! its clip time. Before: the bind pose (large mounds that piled up). `D2R_STANDARD_ANIM=0` off (bind pose).
//!
//! HYPOTHESIS: drawn opaque through the Standard actor pipeline as the hammer body; the renderer's
//! `Transparency.Type` (boulder 2, Volcano base 4) and any `Diffuse.Color` fade are not applied (UNRESOLVED).
//! The sibling `Diablo_Uber_Mesh` shells (Volcano lava, Armageddon cap / rock glow) stay particle records.
//! `vfx_expansion_molten_fragment_d` is not routed: its `vfx_lava_rock_small.model` has no installed model at the
//! authored path or its `_lod0` sibling. Off switch: `D2R_STANDARD_BODY=0` (records packed white, own key).
use d2r_particles::pvm::{EffectInstance, EffectProgram, capture::InputPlan};
use std::collections::BTreeSet;
use std::sync::Mutex;

#[cfg(feature = "map-viewer")]
mod vine_death;
#[cfg(feature = "map-viewer")]
pub use vine_death::VineDeathAhead;
#[cfg(feature = "map-viewer")]
pub(super) mod rock_ahead;
#[cfg(feature = "map-viewer")]
pub use rock_ahead::RockAhead;

const ARMAGEDDON_PROGRAM: &str =
    "data/hd/vfx/particles/missiles/expansion_armageddon_rock/fx_armageddon_rock.particles";

/// The routed programs (installed paths, compared without case).
pub const PROGRAMS: [&str; 31] = [
    "data/hd/vfx/particles/missiles/expansion_molten_boulder_roll/vfx_expansion_molten_boulder_roll.particles",
    "data/hd/vfx/particles/missiles/expansion_volcano_base/vfx_expansion_volcano_base.particles",
    "data/hd/vfx/particles/missiles/expansion_volcano_rock/vfx_expansion_volcano_rock.particles",
    ARMAGEDDON_PROGRAM,
    "data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_eruption_crack.particles",
    "data/hd/vfx/particles/missiles/expansion_ice_cave_eruption/ice_cave_eruption.particles",
    "data/hd/vfx/particles/missiles/korlic_coldfissure/vfx_korlic_coldfissure.particles",
    "data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_ice_cracks.particles",
    "data/hd/vfx/particles/overlays/warlock/apocalypse/vfx_chaos_apocalypse.particles",
    "data/hd/vfx/particles/missiles/smithholebirth/vfx_smithholebirth.particles",
    "data/hd/vfx/particles/missiles/smithholeneutral/vfx_smithholeneutral.particles",
    "data/hd/vfx/particles/missiles/smithholedeath/vfx_smithholedeath.particles",
    "data/hd/vfx/particles/missiles/smithholedead/vfx_smithholedead.particles",
    "data/hd/vfx/particles/missiles/rock_large/duriel_rock_large.particles",
    "data/hd/vfx/particles/missiles/rock_small/duriel_rock_small.particles",
    "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_1/B_Ceiling_Chunk_Fall_01.particles",
    "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_2/B_ceiling_chunk_fall_02.particles",
    "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_3/b_ceiling_chunk_fall_3.particles",
    "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_break/b_ceiling_chunk_break.particles",
    "data/hd/vfx/particles/character/enemy/baalcrab/Baal_death.particles",
    "data/hd/vfx/particles/missiles/meteor/vfx_meteor_catapult_ball.particles",
    "data/hd/vfx/particles/missiles/expansion_fire_spikes/vfx_expansion_fire_spikes.particles",
    "data/hd/vfx/particles/missiles/expansion_fire_spikes_ground/vfx_expansion_fire_spikes_ground.particles",
    "data/hd/vfx/particles/missiles/expansion_molten_fragment_d/vfx_expansion_molten_fragment_d.particles",
    "data/hd/vfx/particles/missiles/mslopl/vfx_mslopl.particles",
    "data/hd/vfx/particles/missiles/mslopm/vfx_mslopm.particles",
    "data/hd/vfx/particles/missiles/mslops/vfx_mslops.particles",
    "data/hd/vfx/particles/missiles/mslgpl/vfx_mslgpl.particles",
    "data/hd/vfx/particles/missiles/mslgpm/vfx_mslgpm.particles",
    "data/hd/vfx/particles/missiles/mslgps/vfx_mslgps.particles",
    "data/hd/vfx/particles/missiles/panther_pot_orange/vfx_panther_pot_orange.particles",
];
const STANDARD: &str = "Diablo_Standard_Mesh.pkma";

pub fn on() -> bool {
    std::env::var("D2R_STANDARD_BODY").map_or(true, |v| v != "0")
}

/// The cast pack omits the Standard records of `source` (drawn here instead).
pub fn routed(source: &str) -> bool {
    on() && (PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(source))
        || crate::classfx::standard_routed(source)) // The Assassin port programs' Standard bodies
}

/// Cache-key token of the cast entry.
pub fn params() -> &'static str {
    if on() { " standard-body-stencil-v2" } else { "" }
}

fn intern(path: String) -> &'static str {
    static PATHS: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut set = PATHS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = set.get(path.as_str()) {
        return p;
    }
    let p: &'static str = Box::leak(path.into_boxed_str());
    set.insert(p);
    p
}

/// Pose samples per second of an animated Standard body (HOST POLICY: the display frame is 60 Hz; 30 Hz keeps the
/// variant count of a 2 s clip at 61).
pub const ANIM_HZ: f32 = 30.0;

pub fn anim_on() -> bool {
    std::env::var("D2R_STANDARD_ANIM").map_or(true, |v| v.trim() != "0")
}

/// The renderer's own skeletal clip (installed renderer properties).
#[derive(Clone, Debug, PartialEq)]
pub struct BodyAnim {
    pub skeleton: String,
    pub file: String,
    pub speed: f32,
    /// `Animation.LoopCount` (0 = unlimited).
    pub loops: u32,
    /// Clip duration (s), read by [`Bodies::animate`]; None until read (the body then draws its bind pose).
    pub duration: Option<f32>,
}

impl BodyAnim {
    /// Clip time at particle `age` (s): age x speed; a finite LoopCount holds the clip end after its plays.
    pub fn clip_time(&self, age: f32, duration: f32) -> f32 {
        let played = (age * self.speed).max(0.0);
        if self.loops > 0 && played >= duration * self.loops as f32 {
            duration
        } else {
            played % duration
        }
    }
    /// The sampled pose variant of clip time `t` (0 ..= [`Self::variants`] - 1).
    pub fn variant(&self, t: f32, duration: f32) -> usize {
        ((t.clamp(0.0, duration) * ANIM_HZ).round() as usize).min(Self::variants(duration) - 1)
    }
    pub fn variants(duration: f32) -> usize {
        // a float tolerance: 3.966667 s * 30 Hz is 119.00001 steps, not 120
        (duration * ANIM_HZ - 1e-3).ceil().max(0.0) as usize + 1
    }
}

/// One Standard renderer: its layer, renderer index, installed model and unnamed resolved inputs.
pub struct Body {
    pub layer: usize,
    pub renderer: usize,
    pub model: &'static str,
    /// druid-skills3: the renderer's skeletal clip (None = static model).
    pub anim: Option<BodyAnim>,
    /// The scene's model-set key: the model path, or [`anim_key`] of model and clip.
    pub set: &'static str,
    inputs: Vec<InputPlan>,
}

const ANIM_SEP: char = '|';

/// Model-set key of an animated body: `model|skeleton|clip file|speed|loops` (the variant index travels as `@k`).
fn anim_key(model: &str, a: &BodyAnim) -> String {
    format!("{model}{ANIM_SEP}{}{ANIM_SEP}{}{ANIM_SEP}{}{ANIM_SEP}{}", a.skeleton, a.file, a.speed, a.loops)
}

/// Split a staged body key into (model-set key, pose variant): `set@k` for an animated body, else (key, 0).
pub fn split_key(key: &'static str) -> (&'static str, usize) {
    match key.rsplit_once('@') {
        Some((set, k)) if set.contains(ANIM_SEP) => (set, k.parse().unwrap_or(0)),
        _ => (key, 0),
    }
}

fn staged_key(set: &str, variant: usize) -> &'static str {
    static KEYS: Mutex<std::collections::BTreeMap<(String, usize), &'static str>> = Mutex::new(std::collections::BTreeMap::new());
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    *keys.entry((set.to_owned(), variant)).or_insert_with(|| -> &'static str { Box::leak(format!("{set}@{variant}").into_boxed_str()) })
}

/// One live particle's model pose (the `Core` row rule).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub scale: [f32; 3],
    pub rot: [f32; 4],
}

/// A pose with a model area: finite rows, no zero scale axis and a nonzero orientation. A zero-scale particle
/// (a falling rock at its spawn tick) covers no pixel, and its singular world refused the whole model set of
/// that frame in the Standard stage.
fn drawable(pose: &Pose) -> bool {
    pose.pos.iter().chain(&pose.scale).chain(&pose.rot).all(|x| x.is_finite())
        && pose.scale.iter().all(|s| *s != 0.0)
        && pose.rot.iter().any(|q| *q != 0.0)
}

pub struct Bodies {
    pub bodies: Vec<Body>,
}

impl Bodies {
    /// Every Standard renderer of `program` that has no packed record (`packed(layer, renderer)` false) and an
    /// installed model (`General.Mesh` or its `_lod0` sibling, `exists`). None when there is none.
    pub fn find(program: &EffectProgram, packed: impl Fn(usize, usize) -> bool, exists: impl Fn(&str) -> bool)
        -> Result<Option<Self>, String> {
        let model = program.model();
        let plans = d2r_particles::pvm::capture::plan(program).map_err(|e| format!("{e:?}"))?;
        let mut bodies = vec![];
        for (li, lp) in program.layers.iter().enumerate() {
            let Some(cache) = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)) else { continue };
            for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                let Some(rr) = model.object(rid) else { continue };
                if !rr.string("FeatureSetPath").ends_with(STANDARD) || packed(li, ri) {
                    continue;
                }
                let props: Vec<_> = rr.links("Properties").into_iter().filter_map(|u| model.object(u)).collect();
                let prop = |name: &str| props.iter().find(|o| o.string("PropertyName") == name);
                let text = |name: &str| prop(name).map(|o| o.string("PropertyValueStr")).filter(|s| !s.is_empty()).map(str::to_owned);
                let word = |name: &str| prop(name).and_then(|o| o.bytes("PropertyValueNumeric").get(..4).map(|b| u32::from_le_bytes(b.try_into().unwrap())));
                let mesh = text("General.Mesh").map(|m| m.to_ascii_lowercase()).unwrap_or_default();
                // druid-skills3: a set `Animation` property with its skeleton and clip (the animated_mesh rule).
                let anim = (anim_on() && word("Animation").is_some_and(|w| w != 0)).then(|| -> Option<BodyAnim> {
                    let speed = f32::from_bits(word("Animation.Speed")?);
                    (speed.is_finite() && speed > 0.0).then_some(())?;
                    Some(BodyAnim { skeleton: text("Animation.Skeleton")?, file: text("Animation.AnimationFile")?, speed,
                        loops: word("Animation.LoopCount").unwrap_or_default(), duration: None })
                }).flatten();
                if mesh.is_empty() {
                    return Err(format!("layer {li} renderer {ri}: Standard renderer without General.Mesh"));
                }
                let lod0 = format!("{}_lod0.model", mesh.trim_end_matches(".model"));
                let path = [mesh.clone(), lod0].into_iter().find(|p| exists(p))
                    .ok_or_else(|| format!("layer {li} renderer {ri}: {mesh} not installed (nor _lod0)"))?;
                let inputs: Vec<InputPlan> = plans[li].inputs.iter().filter(|i| i.renderer == ri && i.name.is_empty()).cloned().collect();
                if ![0, 1, 14].iter().all(|s| inputs.iter().any(|i| i.semantic == *s)) {
                    return Err(format!("layer {li} renderer {ri}: Standard renderer without position / scale / orientation inputs"));
                }
                let set = match &anim {
                    Some(a) => intern(anim_key(&path, a)),
                    None => intern(path.clone()),
                };
                bodies.push(Body { layer: li, renderer: ri, model: intern(path), anim, set, inputs });
            }
        }
        Ok((!bodies.is_empty()).then_some(Self { bodies }))
    }

    /// druid-skills3: read the clip duration of every animated body (`read` = installed file bytes). A clip that does
    /// not read leaves its body at the bind pose (listed in the returned lines).
    pub fn animate(&mut self, read: impl Fn(&str) -> Option<Vec<u8>>) -> Vec<String> {
        let mut lines = vec![];
        for b in &mut self.bodies {
            let Some(a) = b.anim.as_mut() else { continue };
            let clip = std::path::Path::new(&a.file).file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
            let bundle = d2r_map::generation::object_pose::bundle_path(&a.file);
            let duration = read(&bundle).ok_or(format!("{bundle} not installed")).and_then(|bytes| {
                let mut r = d2r_assets::gr2::Reader::new(&bytes).map_err(|e| e.to_string())?;
                d2r_animation::decode::read_animation(&mut r, &clip).map(|c| c.duration).map_err(|e| e.to_string())
            });
            match duration {
                Ok(d) if d.is_finite() && d > 0.0 => a.duration = Some(d),
                Ok(d) => lines.push(format!("{} {clip}: duration {d} (bind pose)", b.model)),
                Err(e) => lines.push(format!("{} {clip}: {e} (bind pose)", b.model)),
            }
            if a.duration.is_none() {
                b.anim = None;
                b.set = b.model;
            }
        }
        lines
    }

    /// (model, pose) of every enabled live particle of every body; an animated body's key is its set key with the
    /// pose variant of the particle's clip time ([`split_key`]).
    pub fn poses(&self, inst: &EffectInstance) -> Vec<(&'static str, Pose)> {
        let mut out = vec![];
        for b in &self.bodies {
            let Some(pool) = inst.pools.get(b.layer) else { continue };
            let ec = pool.ext_count;
            for (pi, p) in pool.particles.iter().enumerate() {
                if p.is_dead() || pool.ext.len() < (pi + 1) * ec {
                    continue;
                }
                let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                let mut pose = Pose { pos: [0.0; 3], scale: [0.0; 3], rot: [0.0, 0.0, 0.0, 1.0] };
                let (mut enabled, mut any) = (true, false);
                for inp in &b.inputs {
                    let Some(w) = super::live_skull::input_words(inp, ext, p.source_identity) else { continue };
                    any = true;
                    let f = w.map(f32::from_bits);
                    match inp.semantic {
                        0 => pose.pos = [f[0], f[1], f[2]],
                        1 => pose.scale = [f[0], f[1], f[2]],
                        14 => pose.rot = f,
                        2 => enabled = w[0] != 0,
                        _ => {}
                    }
                }
                if any && enabled && drawable(&pose) {
                    let key = match b.anim.as_ref().and_then(|a| Some((a, a.duration?))) {
                        Some((a, d)) => {
                            let age = inst.scene_time() - p.init_scene_time;
                            staged_key(b.set, a.variant(a.clip_time(if age.is_finite() { age } else { 0.0 }, d), d))
                        }
                        None => b.model,
                    };
                    out.push((key, pose));
                }
            }
        }
        out
    }
}

/// druid-skills3: the scene's model set of a body set key: a static model (its own material, bind pose), or an animated
/// model with one pose variant per [`ANIM_HZ`] sample of its clip (variant k = clip time k / ANIM_HZ, the
/// last one the clip end). Skinned meshes blend their palette; a rigid mesh follows its one bone; a mesh without a
/// bone binding keeps its rows (the `skinned_ground` rules). Material blocks are applied (before the variants, which
/// copy them). Returns the set, its variant count and the material lines.
#[cfg(feature = "map-viewer")]
pub fn load_set(src: &mut dyn d2r_assets::source::AssetSource, set: &str)
    -> Result<(crate::map_actor::ModelInstances, usize, Vec<String>), String> {
    use d2r_map::generation::object_pose::{bundle_path, gr2_skin_scale, raw_block, skin_rows};
    let text = |e: &dyn std::fmt::Display| e.to_string();
    let parts: Vec<&str> = set.split(ANIM_SEP).collect();
    let &[model_path, skeleton_path, file, _speed, _loops] = parts.as_slice() else {
        // `load_cloth` admits both rigid 20-byte and skinned 28-byte
        // Standard meshes (bind pose, full ALB/NRM/ORM PBR material).
        let mut models = crate::map_actor::ModelInstances::load_cloth(src, &[set], &[set]).map_err(|e| text(&e))?;
        let lines = models.apply_material_blocks(src).map_err(|e| text(&e))?;
        return Ok((models, 1, lines));
    };
    let model_bytes = src.read(model_path).map_err(|e| text(&e))?;
    let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(model_bytes.bytes()).map_err(|e| text(&e))?).map_err(|e| text(&e))?;
    let sk_bytes = src.read(skeleton_path).map_err(|e| text(&e))?;
    let skeleton = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(sk_bytes.bytes()).map_err(|e| text(&e))?).map_err(|e| text(&e))?;
    let clip_name = std::path::Path::new(file).file_stem().and_then(|s| s.to_str()).ok_or("clip name")?;
    let bundle = src.read(&bundle_path(file)).map_err(|e| text(&e))?;
    let clip = d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(bundle.bytes()).map_err(|e| text(&e))?, clip_name).map_err(|e| text(&e))?;
    let duration = clip.duration;
    if !(duration.is_finite() && duration > 0.0) {
        return Err(format!("{file}: clip duration {duration}"));
    }
    enum Bind {
        Skinned(Vec<u32>),
        Rigid(usize),
    }
    let mut bound = Vec::new();
    for (index, mesh) in model.meshes.iter().enumerate() {
        let bind = if mesh.skinned {
            Bind::Skinned(d2r_assets::actor::bone_palette(mesh, &skeleton).map_err(|e| format!("{model_path} {}: {e}", mesh.name))?)
        } else if let Some(bone) = mesh.rigid_bone.as_deref().and_then(|b| skeleton.bones.iter().position(|s| s.name == b)) {
            Bind::Rigid(bone)
        } else {
            continue;
        };
        let weights: Vec<_> = mesh.vertices.iter().map(|v| (v.joints, v.weights)).collect();
        bound.push((index, mesh.name.clone(), bind, raw_block(&mesh.raw_vertices)?, weights, gr2_skin_scale(mesh.vertex_scale)));
    }
    let rows = |k: usize| -> Result<Vec<(String, Vec<u8>)>, String> {
        let t = (k as f32 / ANIM_HZ).min(duration);
        let pose = d2r_animation::pose_original(&skeleton, &clip, t).map_err(|e| text(&e))?;
        bound.iter().map(|(_, name, bind, raw, weights, scale)| {
            let posed = match bind {
                Bind::Skinned(palette) => {
                    let skins: Vec<_> = palette.iter().map(|&j| pose.skin[j as usize]).collect();
                    skin_rows(raw, weights, &skins, *scale)
                }
                Bind::Rigid(bone) => skin_rows(raw, &vec![([0u32; 4], [1., 0., 0., 0.]); weights.len()], &[pose.skin[*bone]], *scale),
            }.map_err(|e| format!("{model_path} {name}: {e}"))?;
            Ok((name.clone(), posed.bytes))
        }).collect()
    };
    let n = BodyAnim::variants(duration);
    let first = rows(0)?;
    let posed: crate::map_actor::Posed = bound.iter().zip(&first)
        .filter(|((.., bind, _, _, _), _)| matches!(bind, Bind::Skinned(_)))
        .map(|((index, ..), (_, r))| ((model_path.to_owned(), *index), r.clone()))
        .collect();
    let mut models = crate::map_actor::ModelInstances::load_posed(src, &[model_path], &[], &posed).map_err(|e| text(&e))?;
    let mut lines = models.apply_material_blocks(src).map_err(|e| text(&e))?;
    models.set_named_pose(&first).map_err(|e| text(&e))?;
    for k in 1..n {
        models.append_named_pose(&rows(k)?).map_err(|e| text(&e))?;
    }
    lines.push(format!("{model_path}: {n} pose variants of {file} ({duration} s at {ANIM_HZ} Hz)"));
    Ok((models, n, lines))
}

#[cfg(all(test, feature = "map-viewer"))]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Every routed program binds, has Standard bodies with installed models, and each model loads with its own
    /// Standard material groups (AlbedoTexture / NormalTexture / ORMTexture); the matched pack records are omitted.
    #[test]
    fn installed_standard_bodies_load_their_own_material() {
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        for program_path in PROGRAMS.into_iter().chain(crate::classfx::DRUID_STANDARD_PROGRAMS) {
            let program = Arc::new(EffectProgram::bind(&game.read(program_path).unwrap()).unwrap());
            let bodies = Bodies::find(&program, |_, _| false, |p| game.read(p).is_ok()).unwrap()
                .unwrap_or_else(|| panic!("{program_path}: no Standard body"));
            for b in &bodies.bodies {
                let mut models = crate::map_actor::ModelInstances::load_cloth(&mut src, &[b.model], &[b.model])
                    .unwrap_or_else(|e| panic!("{program_path} {}: {e}", b.model));
                let lines = models.apply_material_blocks(&mut src).unwrap();
                println!("standard-body {program_path} layer {} renderer {} -> {} {lines:?}", b.layer, b.renderer, b.model);
                assert!(!lines.iter().any(|l| l.contains("WITHHELD")), "{lines:?}");
                let i = models.index(b.model).unwrap();
                for mesh in models.drawable_meshes(i) {
                    for g in mesh.groups.iter() {
                        for usage in ["AlbedoTexture", "NormalTexture", "ORMTexture"] {
                            let t = &g.maps[usage];
                            println!("  {} {usage} {t}", mesh.name);
                            assert!(game.read(t).is_ok(), "{t}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn smithhole_programs_route_through_standard_body() {
        for program in [
            "data/hd/vfx/particles/missiles/smithholebirth/vfx_smithholebirth.particles",
            "data/hd/vfx/particles/missiles/smithholeneutral/vfx_smithholeneutral.particles",
            "data/hd/vfx/particles/missiles/smithholedeath/vfx_smithholedeath.particles",
            "data/hd/vfx/particles/missiles/smithholedead/vfx_smithholedead.particles",
        ] {
            assert!(routed(program), "{program} must route through PBR standard_body");
        }
    }

    #[test]
    fn baal_ceiling_debris_programs_route_through_standard_body() {
        for program in [
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_1/B_Ceiling_Chunk_Fall_01.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_2/B_Ceiling_Chunk_Fall_02.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_2/B_ceiling_chunk_fall_02.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_3/b_ceiling_chunk_fall_3.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_break/b_ceiling_chunk_break.particles",
            "data/hd/vfx/particles/character/enemy/baalcrab/Baal_death.particles",
        ] {
            assert!(routed(program), "{program} must route through PBR standard_body");
        }
        assert!(crate::map_particles::default_mesh::is_necro_lit_program(
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_break/b_ceiling_chunk_break.particles"
        ));
        assert!(crate::map_particles::default_mesh::is_necro_lit_program(
            "data/hd/vfx/particles/character/enemy/baalcrab/death_guts.particles"
        ));
    }

    #[test]
    fn installed_baal_ceiling_debris_bind_pbr_and_simulate_cleanly() {
        use crate::map_particles::cast::new_instance;
        use crate::prepared::packaging::{direct::DirectSession, EffectSpec, PackOptions};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let session = DirectSession::shared(std::path::Path::new(".")).expect("direct session");
        let opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            omit_standard_mesh: true,
            ..Default::default()
        };
        for program_path in [
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_1/B_Ceiling_Chunk_Fall_01.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_2/B_ceiling_chunk_fall_02.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_fall_3/b_ceiling_chunk_fall_3.particles",
            "data/hd/vfx/particles/missiles/expansion_b_ceiling_chunk_break/b_ceiling_chunk_break.particles",
            "data/hd/vfx/particles/character/enemy/baalcrab/Baal_death.particles",
        ] {
            assert!(routed(program_path), "{program_path} must be routed");
            let spec = EffectSpec {
                key: format!("test_{program_path}"),
                source: program_path.to_owned(),
                frames: 1,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false,
            };
            let eff = crate::prepared::packaging::direct::bind_direct_effect_in(&session, &spec, &opt, None, "cast")
                .unwrap_or_else(|e| panic!("bind_direct_effect_in failed for {program_path}: {}", e.0));
            let direct = eff.direct_pvm.as_ref().expect("direct_pvm");
            let mut bodies = Bodies::find(
                &direct.program,
                |li, ri| direct.templates.iter().any(|t| t.convert.layer == li && t.convert.renderer == ri as u64),
                |p| game.contains(p),
            )
            .unwrap_or_else(|e| panic!("Bodies::find failed for {program_path}: {e}"))
            .unwrap_or_else(|| panic!("Bodies::find returned None for {program_path}"));
            let anim_notes = bodies.animate(|p| game.read(p).ok());
            assert!(anim_notes.is_empty(), "{program_path}: anim_notes {anim_notes:?}");
            assert!(!bodies.bodies.is_empty(), "{program_path}: expected Standard bodies");
            for b in &bodies.bodies {
                let (models, variants, lines) = load_set(&mut src, b.set)
                    .unwrap_or_else(|e| panic!("{program_path} {}: {e}", b.set));
                assert!(!lines.iter().any(|l| l.contains("WITHHELD")), "{program_path}: {lines:?}");
                let i = models.index(b.model).unwrap();
                for mesh in models.drawable_meshes(i) {
                    for g in mesh.groups.iter() {
                        for usage in ["AlbedoTexture", "NormalTexture", "ORMTexture"] {
                            let t = &g.maps[usage];
                            assert!(game.read(t).is_ok(), "{program_path} {usage} missing: {t}");
                        }
                    }
                }
                println!("baal-debris {program_path} -> {} variants={variants} lines={lines:?}", b.model);
            }
            let mut inst = new_instance(direct.program.clone(), spec.sim.clone())
                .unwrap_or_else(|e| panic!("new_instance failed for {program_path}: {}", e.0));
            let mut max_alive = 0usize;
            let mut max_poses = 0usize;
            for f in 0..40 {
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{program_path} tick {f} failed: {}", e.0));
                let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                max_alive = max_alive.max(alive);
                max_poses = max_poses.max(bodies.poses(&inst).len());
            }
            println!(
                "baal-debris sim {program_path}: packed_records={} bodies={} max_alive={max_alive} max_poses={max_poses}",
                eff.records.len(),
                bodies.bodies.len()
            );
            assert!(max_alive > 0, "{program_path}: expected live particles across 40 ticks");
            // `b_ceiling_chunk_break` emits its sub-emitter Standard debris shards on child events,
            // while the falling chunks and `Baal_death` emit live Standard poses within 40 ticks.
            if !program_path.ends_with("b_ceiling_chunk_break.particles") {
                assert!(max_poses > 0, "{program_path}: expected live Standard model poses across 40 ticks");
            }
        }
    }

    #[test]
    fn catapult_ball_and_spike_programs_route_through_standard_body() {
        for program in [
            "data/hd/vfx/particles/missiles/meteor/vfx_meteor_catapult_ball.particles",
            "data/hd/vfx/particles/missiles/expansion_fire_spikes/vfx_expansion_fire_spikes.particles",
            "data/hd/vfx/particles/missiles/expansion_fire_spikes_ground/vfx_expansion_fire_spikes_ground.particles",
            "data/hd/vfx/particles/missiles/expansion_molten_fragment_d/vfx_expansion_molten_fragment_d.particles",
        ] {
            assert!(routed(program), "{program} must route through PBR standard_body");
        }
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn installed_catapult_standard_bodies_bind_pbr_textures_and_simulate() {
        use crate::map_particles::cast::new_instance;
        use crate::prepared::packaging::{direct::DirectSession, EffectSpec, PackOptions};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let session = DirectSession::shared(std::path::Path::new(".")).expect("direct session");
        let opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            omit_standard_mesh: true,
            ..Default::default()
        };
        for program_path in [
            "data/hd/vfx/particles/missiles/meteor/vfx_meteor_catapult_ball.particles",
            "data/hd/vfx/particles/missiles/expansion_fire_spikes/vfx_expansion_fire_spikes.particles",
            "data/hd/vfx/particles/missiles/expansion_fire_spikes_ground/vfx_expansion_fire_spikes_ground.particles",
            "data/hd/vfx/particles/missiles/expansion_molten_fragment_d/vfx_expansion_molten_fragment_d.particles",
        ] {
            assert!(routed(program_path), "{program_path} must be routed");
            let spec = EffectSpec {
                key: format!("test_{program_path}"),
                source: program_path.to_owned(),
                frames: 1,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false,
            };
            let eff = crate::prepared::packaging::direct::bind_direct_effect_in(&session, &spec, &opt, None, "cast")
                .unwrap_or_else(|e| panic!("bind_direct_effect_in failed for {program_path}: {}", e.0));
            let direct = eff.direct_pvm.as_ref().expect("direct_pvm");
            let mut bodies = Bodies::find(
                &direct.program,
                |li, ri| direct.templates.iter().any(|t| t.convert.layer == li && t.convert.renderer == ri as u64),
                |p| game.contains(p),
            )
            .unwrap_or_else(|e| panic!("Bodies::find failed for {program_path}: {e}"))
            .unwrap_or_else(|| panic!("Bodies::find returned None for {program_path}"));
            let anim_notes = bodies.animate(|p| game.read(p).ok());
            assert!(anim_notes.is_empty(), "{program_path}: anim_notes {anim_notes:?}");
            assert!(!bodies.bodies.is_empty(), "{program_path}: expected Standard bodies");
            for b in &bodies.bodies {
                let (models, variants, lines) = load_set(&mut src, b.set)
                    .unwrap_or_else(|e| panic!("{program_path} {}: {e}", b.set));
                assert!(!lines.iter().any(|l| l.contains("WITHHELD")), "{program_path}: {lines:?}");
                let i = models.index(b.model).unwrap();
                for mesh in models.drawable_meshes(i) {
                    for g in mesh.groups.iter() {
                        for usage in ["AlbedoTexture", "NormalTexture", "ORMTexture"] {
                            let t = &g.maps[usage];
                            assert!(game.read(t).is_ok(), "{program_path} {usage} missing: {t}");
                        }
                    }
                }
                println!("catapult-std {program_path} -> {} variants={variants} lines={lines:?}", b.model);
            }
            let mut inst = new_instance(direct.program.clone(), spec.sim.clone())
                .unwrap_or_else(|e| panic!("new_instance failed for {program_path}: {}", e.0));
            let mut max_alive = 0usize;
            let mut max_poses = 0usize;
            for f in 0..40 {
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{program_path} tick {f} failed: {}", e.0));
                let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                max_alive = max_alive.max(alive);
                max_poses = max_poses.max(bodies.poses(&inst).len());
            }
            println!(
                "catapult-std sim {program_path}: packed_records={} bodies={} max_alive={max_alive} max_poses={max_poses}",
                eff.records.len(),
                bodies.bodies.len()
            );
            assert!(max_alive > 0, "{program_path}: expected live particles across 40 ticks");
            assert!(max_poses > 0, "{program_path}: expected live Standard model poses across 40 ticks");
        }
    }

    #[test]
    fn installed_throwing_potion_programs_bind_pbr_and_simulate() {
        use crate::map_particles::cast::new_instance;
        use crate::prepared::packaging::{direct::DirectSession, EffectSpec, PackOptions};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let Some(game) = d2r_assets::gamefiles::active()
            .or_else(|| d2r_assets::gamefiles::init_from_env().ok().flatten())
        else {
            return;
        };
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let session = DirectSession::shared(std::path::Path::new(".")).expect("direct session");
        let opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            omit_standard_mesh: true,
            ..Default::default()
        };
        for (program_path, expected_model) in [
            ("data/hd/vfx/particles/missiles/mslopl/vfx_mslopl.particles", "oil_potion_lod0.model"),
            ("data/hd/vfx/particles/missiles/mslopm/vfx_mslopm.particles", "exploding_potion_lod0.model"),
            ("data/hd/vfx/particles/missiles/mslops/vfx_mslops.particles", "fulminating_potion_lod0.model"),
            ("data/hd/vfx/particles/missiles/mslgpl/vfx_mslgpl.particles", "strangling_gas_potion_lod0.model"),
            ("data/hd/vfx/particles/missiles/mslgpm/vfx_mslgpm.particles", "choking_gas_potion_lod0.model"),
            ("data/hd/vfx/particles/missiles/mslgps/vfx_mslgps.particles", "rancid_gas_potion_lod0.model"),
            ("data/hd/vfx/particles/missiles/panther_pot_orange/vfx_panther_pot_orange.particles", "fx_mesh_panther_pot_orange_lod0.model"),
        ] {
            assert!(routed(program_path), "{program_path} must be routed");
            let spec = EffectSpec {
                key: format!("test_{program_path}"),
                source: program_path.to_owned(),
                frames: 1,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false,
            };
            let eff = crate::prepared::packaging::direct::bind_direct_effect_in(&session, &spec, &opt, None, "cast")
                .unwrap_or_else(|e| panic!("bind_direct_effect_in failed for {program_path}: {}", e.0));
            assert!(eff.records.is_empty(), "{program_path}: pure Standard mesh program packs 0 records");
            let direct = eff.direct_pvm.as_ref().expect("direct_pvm");
            let mut bodies = Bodies::find(
                &direct.program,
                |li, ri| direct.templates.iter().any(|t| t.convert.layer == li && t.convert.renderer == ri as u64),
                |p| game.contains(p),
            )
            .unwrap_or_else(|e| panic!("Bodies::find failed for {program_path}: {e}"))
            .unwrap_or_else(|| panic!("Bodies::find returned None for {program_path}"));
            let anim_notes = bodies.animate(|p| game.read(p).ok());
            assert!(anim_notes.is_empty(), "{program_path}: anim_notes {anim_notes:?}");
            assert_eq!(bodies.bodies.len(), 1, "{program_path}: expected 1 Standard body");
            let b = &bodies.bodies[0];
            assert!(b.model.ends_with(expected_model), "{program_path}: resolved {} expected *{expected_model}", b.model);
            let (models, variants, lines) = load_set(&mut src, b.set)
                .unwrap_or_else(|e| panic!("{program_path} {}: {e}", b.set));
            assert_eq!(variants, 1, "{program_path}: static potion model");
            assert!(!lines.iter().any(|l| l.contains("WITHHELD")), "{program_path}: {lines:?}");
            let i = models.index(b.model).unwrap();
            let mut meshes_checked = 0usize;
            for mesh in models.drawable_meshes(i) {
                meshes_checked += 1;
                for g in mesh.groups.iter() {
                    for usage in ["AlbedoTexture", "NormalTexture", "ORMTexture"] {
                        let t = &g.maps[usage];
                        assert!(game.read(t).is_ok(), "{program_path} {usage} missing: {t}");
                    }
                }
            }
            assert!(meshes_checked > 0, "{program_path}: expected drawable meshes");
            let mut inst = new_instance(direct.program.clone(), spec.sim.clone())
                .unwrap_or_else(|e| panic!("new_instance failed for {program_path}: {}", e.0));
            let mut max_alive = 0usize;
            let mut max_poses = 0usize;
            for f in 0..20 {
                let t = f as f32 / 60.0;
                inst.set_owner_velocity([0.0, 0.0, 15.0]);
                inst.set_owner_pose([0.0, 0.0, 15.0 * t], [0.0, 0.0, 0.0, 1.0]);
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{program_path} tick {f} failed: {}", e.0));
                let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                max_alive = max_alive.max(alive);
                max_poses = max_poses.max(bodies.poses(&inst).len());
            }
            println!("throwing-potion {program_path} -> {} lines={lines:?} max_alive={max_alive} max_poses={max_poses}", b.model);
            assert!(max_alive > 0, "{program_path}: expected live particles");
            assert!(max_poses > 0, "{program_path}: expected live Standard model poses");
        }
    }
}

#[cfg(all(test, feature = "map-viewer"))]
mod anim_tests {
    use super::*;
    use std::sync::Arc;

    /// druid-skills3: every routed Standard renderer with a set `Animation` property reads its clip, and its model set
    /// loads with one pose variant per sample; the vine pod programs (the fade clips included) are animated.
    #[test]
    fn installed_animated_standard_bodies_load_their_clip_variants() {
        let game = d2r_assets::gamefiles::require();
        let mut src = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
        let mut animated = 0;
        for program_path in PROGRAMS.into_iter().chain(crate::classfx::DRUID_STANDARD_PROGRAMS) {
            let program = Arc::new(EffectProgram::bind(&game.read(program_path).unwrap()).unwrap());
            let mut bodies = Bodies::find(&program, |_, _| false, |p| game.read(p).is_ok()).unwrap().unwrap();
            let lines = bodies.animate(|p| game.read(p).ok());
            assert!(lines.is_empty(), "{program_path}: {lines:?}");
            for b in &bodies.bodies {
                let Some(a) = &b.anim else {
                    println!("anim {program_path} layer {} renderer {}: static {}", b.layer, b.renderer, b.model);
                    assert!(!program_path.contains("vfx_vine_beast_"), "{program_path}: vine body without a clip");
                    continue;
                };
                animated += 1;
                let d = a.duration.unwrap();
                let (models, n, lines) = load_set(&mut src, b.set).unwrap_or_else(|e| panic!("{program_path} {}: {e}", b.set));
                println!("anim {program_path} layer {} renderer {}: {} clip {} speed {} loops {} duration {d} -> {n} variants {lines:?}",
                    b.layer, b.renderer, b.model, a.file, a.speed, a.loops);
                assert_eq!(n, BodyAnim::variants(d));
                assert!(models.index(b.model).is_some());
                // the clip-time rule: wrap with LoopCount 0, hold the end after a finite count
                let end = a.variant(a.clip_time(d * (a.loops.max(1) as f32) * 3.0 / a.speed, d), d);
                if a.loops > 0 { assert_eq!(end, n - 1) }
                assert_eq!(split_key(staged_key(b.set, 3)), (b.set, 3));
            }
        }
        assert!(animated >= 8, "animated Standard bodies {animated}");
    }
}

#[cfg(test)]
mod pose_tests {
    use super::*;

    #[test]
    fn throwing_potion_programs_route_through_standard_body() {
        for program in [
            "data/hd/vfx/particles/missiles/mslopl/vfx_mslopl.particles",
            "data/hd/vfx/particles/missiles/mslopm/vfx_mslopm.particles",
            "data/hd/vfx/particles/missiles/mslops/vfx_mslops.particles",
            "data/hd/vfx/particles/missiles/mslgpl/vfx_mslgpl.particles",
            "data/hd/vfx/particles/missiles/mslgpm/vfx_mslgpm.particles",
            "data/hd/vfx/particles/missiles/mslgps/vfx_mslgps.particles",
            "data/hd/vfx/particles/missiles/panther_pot_orange/vfx_panther_pot_orange.particles",
        ] {
            assert!(routed(program), "{program} must route through PBR standard_body");
        }
        assert_eq!(params(), " standard-body-stencil-v2");
    }

    #[test]
    fn zero_scale_or_zero_orientation_poses_are_not_staged() {
        let ok = Pose { pos: [1.0, 2.0, 3.0], scale: [0.5, 0.5, 0.5], rot: [0.0, 0.0, 0.0, 1.0] };
        assert!(drawable(&ok));
        assert!(!drawable(&Pose { scale: [0.0, 0.0, 0.0], ..ok }));
        assert!(!drawable(&Pose { scale: [0.5, 0.0, 0.5], ..ok }));
        assert!(!drawable(&Pose { rot: [0.0; 4], ..ok }));
        assert!(!drawable(&Pose { pos: [f32::NAN, 0.0, 0.0], ..ok }));
    }

    #[test]
    fn installed_fissure_keeps_valid_rocks_around_invalid_poses() {
        let game = d2r_assets::gamefiles::require();
        let source = crate::classfx::DRUID_STANDARD_PROGRAMS.into_iter()
            .find(|p| p.ends_with("/vfx_expansion_eruption_crack.particles")).unwrap();
        let program = std::sync::Arc::new(EffectProgram::bind(&game.read(source).unwrap()).unwrap());
        let bodies = Bodies::find(&program, |_, _| false, |p| game.contains(p)).unwrap().unwrap();
        let mut inst = crate::map_particles::cast::new_instance(program, Default::default()).unwrap();

        // Inject one frame at the live register boundary, using the installed slots of each rock renderer.
        // Every bad row is alive and enabled so only the pose check can discard it.
        let rocks: Vec<_> = bodies.bodies.iter().filter(|b| b.model.contains("/falling_rocks_")).collect();
        assert_eq!(rocks.len(), 3);
        let mut expected = Vec::new();
        for (i, body) in rocks.into_iter().enumerate() {
            let mesh = body.model.rsplit('/').next().unwrap().trim_end_matches(".model").trim_end_matches("_lod0");
            assert_eq!(mesh, format!("falling_rocks_0{}", i + 1));
            let [pos, scale, rot, enable] = [0, 1, 14, 2].map(|semantic| {
                body.inputs.iter().find(|inp| inp.semantic == semantic).and_then(|inp| inp.slot)
                    .unwrap_or_else(|| panic!("{} missing slot for semantic {semantic}", body.model)) as usize
            });
            let x = i as f32;
            let first = Pose { pos: [x, 3.0, 1.0], scale: [0.5; 3], rot: [0.0, 0.0, 0.0, 1.0] };
            let middle = Pose { pos: [x, 1.0, 2.0], scale: [1.0, 0.5, 2.0], ..first };
            let last = Pose { pos: [x, 2.0, 3.0], rot: [0.0, 1.0, 0.0, 0.0], ..first };
            let rows = [
                first,
                Pose { scale: [0.0; 3], ..first },
                Pose { scale: [0.5, 0.0, 0.5], ..first },
                middle,
                Pose { rot: [0.0; 4], ..first },
                Pose { pos: [x, f32::NAN, 0.0], ..first },
                last,
            ];
            let pool = &mut inst.pools[body.layer];
            pool.particles.resize(rows.len(), pool.particles[0].clone());
            assert!(pool.particles.iter().all(|p| !p.is_dead()));
            pool.ext.resize(rows.len() * pool.ext_count, Default::default());
            for (ext, row) in pool.ext.chunks_exact_mut(pool.ext_count).zip(rows) {
                ext[pos].l[..3].copy_from_slice(&row.pos.map(f32::to_bits));
                ext[scale].l[..3].copy_from_slice(&row.scale.map(f32::to_bits));
                ext[rot].l = row.rot.map(f32::to_bits);
                ext[enable].l[0] = 1;
            }
            expected.extend([first, middle, last].map(|pose| (body.model, pose)));
        }
        assert_eq!(bodies.poses(&inst), expected);
    }
}
