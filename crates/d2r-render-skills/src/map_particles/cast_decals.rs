//! The Decal renderers of skill cast programs reach the resident-terrain decal receiver.
//!
//! SOURCE (installed CASC): the Corpse Explosion guts program
//! `missiles/corpse_explode_guts/vfx_corpse_explosion.particles` carries four `Diablo_Decal.pkma` renderers (layers 4,
//! 6, 8 and 21; textures `T_FX_BloodSplat_01`, `T_FX_blood_splatter_decal_05` / `_06`,
//! `T_FX_blood_pool_decal_organic_02_ORM`). The cast pack draws no Decal renderer, so the blood splatter under an
//! exploded corpse never drew. This route samples them from the live cast instance with the same functions as the
//! native map decals (`decal_renderers` / `decal_samples`) and the cast's draw world as the attachment.
//!
//! Like the native route, the set is published by the particle select and the receiver draws the set of the
//! previous select (one frame late). A set older than [`super::native_decals::STALE_MS`] is dropped.
//!
//! Scope: the Corpse Explosion guts programs and vine pod programs, plus connected Sigils by default. `D2R_CAST_DECALS=all` routes
//! every cast program with a Decal renderer (other skills' decals are not compared with retail yet),
//! `D2R_CAST_DECALS=0` is off.
//!
//! druid-skills4 (CL1.skill-222/231/241): every vine pod program (`expansion_pod_*/vfx_vine_beast_*.particles`, SOURCE
//! renderer dump `druid_vine_pod_census`) carries a `Diablo_Decal.pkma` renderer (layer 2, plus layer 7 on the walk
//! pods) with `T_FX_decal_vine_beast_dirt_{ALB,NRM,ORM}` and ApplyToAlbedo / Normal / Occlusion / Roughness /
//! Metalness. The Solar Creeper retail recording shows a flat dirt patch under the rising vine at +0.0 s.
//! Without decal routing, only the pod's Standard dirt mesh drew.
//! HOST POLICY: the receiver holds 63 records per frame; records past that are withheld by the existing packer.
use super::M4;
use super::native_particles::NativeEffect;
use super::native_decals::{NativeDecal, STALE_MS};
use crate::map_particle_decals as pd;
use d2r_particles::pvm::EffectInstance;
use std::{collections::BTreeMap, sync::{Arc, Mutex, OnceLock}, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Off,
    /// Default routes include Corpse Explosion guts, vine pods and connected Sigils.
    Compared,
    All,
}

pub fn scope_of(value: Option<&str>) -> Scope {
    match value.map(str::trim) {
        Some("0") => Scope::Off,
        Some(v) if v.eq_ignore_ascii_case("all") => Scope::All,
        _ => Scope::Compared,
    }
}

pub fn scope() -> Scope {
    static S: OnceLock<Scope> = OnceLock::new();
    *S.get_or_init(|| scope_of(std::env::var("D2R_CAST_DECALS").ok().as_deref()))
}

/// Whether the cast program `key` routes its Decal renderers under `scope`.
pub fn routed(scope: Scope, key: &str) -> bool {
    match scope {
        Scope::Off => false,
        Scope::All => true,
        Scope::Compared => {
            let k = key.to_ascii_lowercase();
            if matches!(k.as_str(),
                "data/hd/vfx/particles/missiles/seal_leathargy/vfx_seal_lethargy.particles"
                | "data/hd/vfx/particles/missiles/seal_rancor/vfx_seal_rancor.particles"
                | "data/hd/vfx/particles/missiles/seal_death/vfx_seal_death.particles"
                | "data/hd/vfx/particles/missiles/chaos_apocalypse/vfx_chaos_apocalypse_pentagram.particles"
                | "data/hd/vfx/particles/missiles/blood_boil/vfx_blood_boil.particles"
                | "data/hd/vfx/particles/missiles/blood_large_01/vfx_bloodlarge_1.particles"
                | "data/hd/vfx/particles/missiles/blood_large_02/vfx_bloodlarge_2.particles"
                | "data/hd/vfx/particles/missiles/engorge/vfx_demon_engorgecorpseeffect.particles"
                | "data/hd/vfx/particles/missiles/chaos_miasma/vfx_chaos_miasma_bolt_chain.particles"
                | "data/hd/vfx/particles/missiles/chaos_abyss/vfx_chaos_abyss_hole.particles"
            ) {
                return true;
            }
            k.contains("/corpse_explode_guts")
                || is_vine_pod(&k)
                || super::castapi::monfx::decal_clip_program(&k)
        }
    }
}

/// druid-skills4: a vine pod program (`missiles/expansion_pod_*/vfx_vine_beast_*.particles`, lower case).
fn is_vine_pod(key: &str) -> bool {
    key.contains("/expansion_pod_") && key.contains("/vfx_vine_beast_")
}

type Renderers = BTreeMap<String, Option<Arc<Vec<pd::DecalRenderer>>>>;
fn renderers() -> &'static Mutex<Renderers> {
    static R: OnceLock<Mutex<Renderers>> = OnceLock::new();
    R.get_or_init(Default::default)
}
fn latest() -> &'static Mutex<Option<(Instant, Vec<NativeDecal>)>> {
    static L: OnceLock<Mutex<Option<(Instant, Vec<NativeDecal>)>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// The Decal renderers of a routed cast program (cached per key; None = none or not routed).
fn renderers_of(key: &str, effect: &NativeEffect) -> Option<Arc<Vec<pd::DecalRenderer>>> {
    if !routed(scope(), key) {
        return None;
    }
    let mut cache = renderers().lock().unwrap_or_else(|p| p.into_inner());
    cache
        .entry(key.to_owned())
        .or_insert_with(|| match pd::decal_renderers(&effect.program, &effect.plans) {
            Ok(r) if r.is_empty() => None,
            Ok(r) => {
                println!("906 cast decal {key}: {} decal renderer(s) routed to the terrain receiver (D2R_CAST_DECALS=0 off)", r.len());
                Some(Arc::new(r))
            }
            Err(e) => {
                eprintln!("906 cast decal {key} withheld: {e}");
                None
            }
        })
        .clone()
}

/// Reads the decal textures of a just bound program on a worker, so its first decal finds them in the file cache.
pub(super) fn read_textures_ahead(key: &str, effect: &NativeEffect) {
    let Some(renderers) = renderers_of(key, effect) else { return };
    let mut textures = d2r_particles::decal_slots::DecalTextures::new();
    let _ = pd::bind_slots(&renderers, &mut textures);
    let spawned = crate::host_jobs::Builder::new().name("decal textures ahead".into()).spawn(move || {
        for (_, _, path) in &textures.requested {
            if let (Some(game), Some(rel)) = (d2r_assets::gamefiles::active(), d2r_assets::gamefiles::normal(path)) {
                let _ = game.read_io(&rel);
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("906 cast decal {key}: textures not read ahead ({e})");
    }
}

/// Whether a routed cast still has a live decal sample (keeps the cast shown after its drawn records end).
pub fn live(key: &str, effect: &NativeEffect, inst: &EffectInstance) -> bool {
    renderers_of(key, effect).is_some_and(|r| !pd::decal_samples(inst, &effect.plans, &r).is_empty())
}

/// Samples the live decal particles of the shown casts: (program key, effect, instance, draw world, serial).
pub fn publish<'a>(casts: impl Iterator<Item = (&'a str, &'a NativeEffect, &'a EffectInstance, M4, u64)>) {
    if scope() == Scope::Off {
        return;
    }
    let mut out = Vec::new();
    for (key, effect, inst, world, serial) in casts {
        let Some(renderers) = renderers_of(key, effect) else { continue };
        let samples = pd::decal_samples(inst, &effect.plans, &renderers);
        if samples.is_empty() {
            continue;
        }
        out.push(NativeDecal { serial, tick: inst.frame, key: key.to_owned(), renderers, samples, world });
    }
    *latest().lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), out));
}

/// The last published cast set (empty when off, never published, or stale).
pub fn latest_set() -> Vec<NativeDecal> {
    if scope() == Scope::Off {
        return Vec::new();
    }
    match &*latest().lock().unwrap_or_else(|p| p.into_inner()) {
        Some((at, set)) if at.elapsed().as_millis() <= STALE_MS => set.clone(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_switch_and_routed_programs() {
        assert_eq!(scope_of(None), Scope::Compared);
        assert_eq!(scope_of(Some("0")), Scope::Off);
        assert_eq!(scope_of(Some(" ALL ")), Scope::All);
        assert_eq!(scope_of(Some("1")), Scope::Compared);
        let guts = "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles";
        let poison = "data/hd/vfx/particles/missiles/corpse_explode_guts_poison/vfx_corpse_explosion_poison.particles";
        let pod = "data/hd/vfx/particles/missiles/expansion_pod_neutral_1/vfx_vine_beast_neutral1.particles";
        let walk = "data/hd/vfx/particles/missiles/expansion_pod_walk_2/vfx_vine_beast_walk2_fade.particles";
        let other = "data/hd/vfx/particles/missiles/vine_beast/vfx_vine_beast_neutral.particles";
        let fire = "data/hd/vfx/particles/missiles/fire_small/vfx_fire_small.particles";
        let apoc = "data/hd/vfx/particles/missiles/chaos_apocalypse/vfx_chaos_apocalypse_pentagram.particles";
        let boil = "data/hd/vfx/particles/missiles/blood_boil/vfx_blood_boil.particles";
        let blood1 = "data/hd/vfx/particles/missiles/blood_large_01/vfx_BloodLarge_1.particles";
        let blood2 = "data/hd/vfx/particles/missiles/blood_large_02/vfx_BloodLarge_2.particles";
        let engorge_corpse = "data/hd/vfx/particles/missiles/engorge/vfx_demon_engorgeCorpseEffect.particles";
        let miasma_chain = "data/hd/vfx/particles/missiles/chaos_miasma/vfx_chaos_miasma_bolt_chain.particles";
        let abyss_hole = "data/hd/vfx/particles/missiles/chaos_abyss/vfx_chaos_abyss_hole.particles";
        assert!(routed(Scope::Compared, guts) && routed(Scope::Compared, poison));
        assert!(routed(Scope::Compared, pod) && routed(Scope::Compared, &walk.to_ascii_uppercase()));
        assert!(routed(Scope::Compared, apoc) && routed(Scope::Compared, boil));
        assert!(routed(Scope::Compared, blood1) && routed(Scope::Compared, blood2));
        assert!(routed(Scope::Compared, engorge_corpse) && routed(Scope::Compared, miasma_chain) && routed(Scope::Compared, abyss_hole));
        for mon_decal in [
            crate::map_particles::castapi::monfx::ARACH_SLIME_POOL,
            crate::map_particles::castapi::monfx::FALLEN_BLOODARC,
            crate::map_particles::castapi::monfx::FALLEN_BLOODSPRAY,
            crate::map_particles::castapi::monfx::MAGGOTBABY_ATTACK2,
        ] {
            assert!(routed(Scope::Compared, mon_decal), "{mon_decal}");
            assert!(!routed(Scope::Off, mon_decal), "{mon_decal}");
        }
        assert!(!routed(Scope::Compared, other) && !routed(Scope::Compared, fire) && routed(Scope::All, fire));
        assert!(!routed(Scope::Off, guts));
    }

    /// The installed guts program binds four Decal renderers (layers 4, 6, 8, 21) with blood decal textures, and a
    /// guts instance ticked for 3 s at the floor still has live decal samples (the pool outlasts the meshes' fade).
    #[test]
    #[ignore = "reads the installed Corpse Explosion guts program"]
    fn installed_guts_decal_renderers() {
        use d2r_particles::pvm::{EffectProgram, capture, set::root_word_policy};
        let Some(_g) = d2r_assets::gamefiles::init_from_env().ok().flatten() else {
            panic!("D2R_GAME_FILES not set");
        };
        let path = "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles";
        let bytes = d2r_assets::gamefiles::read_under(std::path::Path::new("."), path).unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = capture::plan(&program).unwrap();
        let renderers = pd::decal_renderers(&program, &plans).unwrap();
        let layers: Vec<usize> = renderers.iter().map(|r| r.layer).collect();
        assert_eq!(layers, [4, 6, 8, 21]);
        for r in &renderers {
            let p = &r.cache.paths;
            let any = [&p.diffuse, &p.normal, &p.orm].into_iter().flatten().any(|s| s.to_ascii_lowercase().contains("blood"));
            println!("CASTDECAL layer {} diffuse {:?} normal {:?} orm {:?}", r.layer, p.diffuse, p.normal, p.orm);
            assert!(any, "layer {} has no blood decal texture", r.layer);
        }
        let mut cfg = super::super::cast::missile_instance_config(root_word_policy(path, 1), 1, 13.0);
        cfg.no_scene_hit = true;
        cfg.missile_frames = None;
        let mut inst = super::super::cast::new_instance(program.clone(), cfg).unwrap();
        inst.set_view(d2r_particles::pvm::runtime::ViewInput { view: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.] });
        for _ in 0..180 {
            inst.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
            inst.set_owner_velocity([0.; 3]);
            inst.tick_frame(1. / 60.).unwrap();
        }
        let samples = pd::decal_samples(&inst, &plans, &renderers);
        for s in &samples {
            println!("CASTDECAL tick 180 layer {} position {:?} size {:?} threshold {}", s.layer, s.inputs.position, s.inputs.size, s.inputs.threshold_value);
        }
        assert!(samples.len() >= 3, "{} samples", samples.len());
        // The pool boxes reach the floor (unit box [-0.5, 0.5] scaled by the size, straight down).
        assert!(samples.iter().filter(|s| s.layer == 4).all(|s| s.inputs.position[1] - 0.5 * s.inputs.size[1] <= 0.));
    }

    /// CPU equivalent of the terrain pixel shader's decal loop for one record.
    /// Compute local = rows 0..2 . (p, 1). The point is inside when |local| <= 0.5 on
    /// every axis; with flag 0x01 the alpha is kept only when cos_out < dot(axis, N) < cos_in, axis = normalized column
    /// 1 of the inverse of the record's 3 x 3 ((row2 x row0) / det), cos = signed byte +31 / +32 x (1 / 127).
    /// Returns (inside, dot, angle window passes).
    fn receiver_loop(rec: &[u8; 112], p: [f32; 3], n: [f32; 3]) -> (bool, f32, bool) {
        let f = |at: usize| f32::from_le_bytes(rec[at..at + 4].try_into().unwrap());
        let row = |r: usize| [f(r * 16), f(r * 16 + 4), f(r * 16 + 8), f(r * 16 + 12)];
        let (r0, r1, r2) = (row(0), row(1), row(2));
        let local = [r0, r1, r2].map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]);
        let inside = local.iter().all(|v| v.abs() <= 0.5);
        let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (a0, a1, a2) = ([r0[0], r0[1], r0[2]], [r1[0], r1[1], r1[2]], [r2[0], r2[1], r2[2]]);
        let det = dot(a0, cross(a1, a2));
        let axis = cross(a2, a0).map(|v| v / det);
        let norm = |v: [f32; 3]| { let l = dot(v, v).sqrt(); v.map(|x| x / l) };
        let d = dot(norm(axis), norm(n));
        let flags = u16::from_le_bytes([rec[0x3e], rec[0x3f]]);
        let (cos_out, cos_in) = ((rec[0x31] as i8) as f32 * (1. / 127.), (rec[0x32] as i8) as f32 * (1. / 127.));
        let window = flags & 1 == 0 || (cos_out.max(-1.) < d && d < cos_in.max(-1.));
        (inside, d, window)
    }

    /// ce-pool 1211 (diagnostic + check, installed programs): the decal records of the Corpse Explosion guts program,
    /// the `bigblood2` decal program, the fire-pool program (drawn on GPU) and a critter squish under the identity
    /// view and the gameplay camera, run through [`receiver_loop`] at the ground below each decal (y 0, world up
    /// normal in receiver space) and through the receiver's tile binning. Prints every input the loop reads.
    #[test]
    #[ignore = "reads the installed Corpse Explosion, blood, fire and critter programs"]
    fn installed_blood_decal_receiver_loop() {
        use super::super::{mat, translate};
        use d2r_particles::pvm::{EffectProgram, capture, set::root_word_policy};
        let Some(_g) = d2r_assets::gamefiles::init_from_env().ok().flatten() else {
            panic!("D2R_GAME_FILES not set");
        };
        let anchor = [291.0f32, 0.0, 559.0];
        let distance = crate::map_viewer::ORIGINAL_MODE1_DISTANCE;
        let view = crate::camera::pose(anchor, distance).view();
        let projection = crate::camera::foot_projection(1920., 1080., distance);
        let vr = crate::map_lights::decal_attachment(&view);
        // World up in receiver space (row vector (0, 1, 0, 0) x vr).
        let up = [vr[1][0], vr[1][1], vr[1][2]];
        let to_receiver = |p: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| p[0] * vr[0][c] + p[1] * vr[1][c] + p[2] * vr[2][c] + vr[3][c]) };
        let identity = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let programs = [
            ("guts", "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles", 180usize),
            ("bigblood2", "data/hd/vfx/particles/missiles/blood_large_02/vfx_BloodLarge_2.particles", 120),
            ("fire", "data/hd/vfx/particles/objects/vfx_only/fire_small/vfx_fire_small.particles", 120),
            ("critter", "data/hd/vfx/particles/character/enemy/rat/death/vfx_critter_death_blood_squish.particles", 12),
        ];
        let mut verdicts = Vec::new();
        for (name, path, ticks) in programs {
            let bytes = d2r_assets::gamefiles::read_under(std::path::Path::new("."), path).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let plans = capture::plan(&program).unwrap();
            let renderers = pd::decal_renderers(&program, &plans).unwrap();
            let mut tex = d2r_particles::decal_slots::DecalTextures::new();
            let slots = pd::bind_slots(&renderers, &mut tex);
            for (vname, particle_view, rotation) in [
                ("identity", identity, [0., 0., 0., 1.]),
                ("gameplay", mat(&translate(anchor), &view), [0., 0., 0., 1.]),
                ("gameplay-heading", mat(&translate(anchor), &view), crate::map_particles::diablo::heading_quat([0.7071, 0., 0.7071])),
            ] {
                let mut cfg = super::super::cast::missile_instance_config(root_word_policy(path, 1), 1, 13.0);
                cfg.no_scene_hit = true;
                cfg.missile_frames = None;
                let mut inst = super::super::cast::new_instance(program.clone(), cfg).unwrap();
                let mut samples = Vec::new();
                for _ in 0..ticks {
                    inst.set_view(d2r_particles::pvm::runtime::ViewInput { view: particle_view });
                    inst.set_owner_pose([0.; 3], rotation);
                    inst.set_owner_velocity([0.; 3]);
                    inst.tick_frame(1. / 60.).unwrap();
                    let s = pd::decal_samples(&inst, &plans, &renderers);
                    if !s.is_empty() {
                        samples = s;
                    }
                }
                let attachment = pd::attachment(&translate(anchor), &view);
                let mut records = Vec::new();
                let mut accepted = Vec::new();
                let held = pd::append_records(&mut records, &samples, &renderers, &slots, &attachment, |_, s, _| accepted.push(s.clone()));
                let mut passes = 0;
                for (s, rec) in accepted.iter().zip(&records) {
                    let i = &s.inputs;
                    let ground = to_receiver([anchor[0] + i.position[0], 0., anchor[2] + i.position[2]]);
                    let (inside, d, window) = receiver_loop(rec, ground, up);
                    passes += usize::from(inside && window);
                    println!("CEPOOL {name} {vname} L{} p{}: dir {:?} in {} out {} size {:?} pos {:?} edge {} thr {} weight {} | flags {:#06x} +31 {} +32 {} | inside {inside} dot {d:.4} window {window}",
                        s.layer, s.particle, i.direction, i.fade_in_angle, i.fade_out_angle, i.size, i.position, i.edge_fade, i.threshold_value, i.decal_weight,
                        u16::from_le_bytes([rec[0x3e], rec[0x3f]]), rec[0x31] as i8, rec[0x32] as i8);
                }
                // Tile binning of the same records (one-cell pack, gameplay camera).
                let tiles = if records.is_empty() { "no records".to_owned() } else {
                    let one = crate::map_lights::pack_decals(&records, &[], None, &view).unwrap();
                    let corners: Vec<_> = records.iter().map(|r| crate::map_lights::decal_corners(r).unwrap()).collect();
                    let tiled = crate::map_lights::tile_decals(&one, &corners, &[], &view, &projection, [1920, 1080], true).unwrap();
                    let [tw, th] = crate::map_lights::TILES.map(|v| v as usize);
                    let m = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum()) };
                    let c = m(m([anchor[0], 0., anchor[2], 1.], &view), &projection);
                    let (sx, sy) = ((c[0] / c[3] * 0.5 + 0.5) * 1920., (0.5 - c[1] / c[3] * 0.5) * 1080.);
                    let t = ((sy / 1080. * th as f32) as usize).min(th - 1) * tw + ((sx / 1920. * tw as f32) as usize).min(tw - 1);
                    let count = u32::from_le_bytes(tiled.count[t * 4..t * 4 + 4].try_into().unwrap()) & 63;
                    format!("anchor screen ({sx:.0}, {sy:.0}) tile {t}: {count} decal entries of {}", records.len())
                };
                println!("CEPOOL {name} {vname}: {} samples, {} records ({held} withheld), {passes} reach the ground pixel; {tiles}", samples.len(), records.len());
                if vname == "gameplay" && name != "bigblood2" {
                    verdicts.push((name, vname, samples.len(), passes));
                }
            }
        }
        println!("CEPOOL verdicts {verdicts:?}");
        assert!(verdicts.iter().all(|v| v.2 > 0 && v.3 > 0), "a decal program has no record that reaches the ground pixel: {verdicts:?}");
    }

    /// Compare the packed medium blood box with and without the installed entity offset, holding
    /// motion and seed fixed. The plane through the anchor says nothing about actual terrain depth.
    #[test]
    #[ignore = "reads the installed bigblood2 missile, entity and particle program"]
    fn installed_medium_blood_entity_box() {
        use super::super::{cast as cast, diablo::{CLASSIC_HZ, heading_quat}, mat, translate};
        use d2r_particles::pvm::{EffectProgram, capture, set::root_word_policy};
        let files = d2r_assets::gamefiles::require();
        let read = |path: &str| files.read(path).map_err(|e| e.to_string());
        let rows = cast::tsv_rows(&read(cast::MISSILES_TXT).unwrap());
        let row = rows.iter().find(|r| r.get("Missile").is_some_and(|s| s == "bigblood2")).unwrap();
        let map = cast::json_of(&read, cast::MISSILES_JSON).unwrap();
        let plan = cast::missile_unit_plan(&read, &map, row, 74, "Corpse Explosion", cast::Creation::Single, 0).unwrap();
        assert_eq!(plan.entity, "blood_large_02");
        assert_eq!(plan.offset, [0., 2., 0.]);
        let entity = cast::json_of(&read, &format!("data/hd/missiles/{}.json", plan.entity)).unwrap();
        let root = entity["entities"].as_array().unwrap().iter()
            .flat_map(|e| e["components"].as_array().unwrap())
            .find(|c| c["type"] == "UnitRootComponent").unwrap();
        let rotation = ["x", "y", "z", "w"].map(|k| root["rotationOverride"][k].as_f64().unwrap() as f32);
        // Mirror corpse_explosion::Layer::unit quadrant zero and the blood receiver's owner pose.
        // The world host lives above this crate. This only exercises placement, sampling and packing.
        let d = std::f32::consts::FRAC_1_SQRT_2;
        let velocity = [-d, 0., -d].map(|x| x * plan.speed_world_per_s);
        let yaw = glam::Quat::from_array(heading_quat([-d, 0., d])) * glam::Quat::from_array(rotation);
        let moving_s = ((cast::int(row, "AnimLen").unwrap() as f32 * 16. / cast::int(row, "AnimSpeed").unwrap() as f32).ceil() - 1.) / CLASSIC_HZ;
        let program = Arc::new(EffectProgram::bind(&read(&plan.program).unwrap()).unwrap());
        let plans = capture::plan(&program).unwrap();
        let renderers = pd::decal_renderers(&program, &plans).unwrap();
        let mut tex = d2r_particles::decal_slots::DecalTextures::new();
        let slots = pd::bind_slots(&renderers, &mut tex);
        let anchor = [291., 0., 559.];
        let view = crate::camera::pose(anchor, crate::map_viewer::ORIGINAL_MODE1_DISTANCE).view();
        let world = translate(anchor);
        let attachment = pd::attachment(&world, &view);
        let to_world = glam::Mat4::from_cols_array_2d(&crate::map_lights::decal_attachment(&view)).inverse();
        for offset in [[0.; 3], plan.offset] {
            let mut cfg = cast::missile_instance_config(root_word_policy(&plan.program, 1), 1, plan.range_frames);
            cfg.no_scene_hit = true;
            cfg.missile_frames = None;
            let mut inst = cast::new_instance(program.clone(), cfg).unwrap();
            inst.set_view(d2r_particles::pvm::runtime::ViewInput { view: mat(&world, &view) });
            for tick in 0..30 {
                let age = tick as f32 / 60.;
                let pose = std::array::from_fn(|i| offset[i] + velocity[i] * age.min(moving_s));
                inst.set_owner_pose(pose, yaw.to_array());
                inst.set_owner_velocity(if age < moving_s { velocity } else { [0.; 3] });
                inst.tick_frame(1. / 60.).unwrap();
            }
            let samples = pd::decal_samples(&inst, &plans, &renderers);
            assert_eq!(samples.len(), 1);
            assert_eq!(samples[0].layer, 4);
            assert_eq!(samples[0].inputs.size[1], 2.);
            let mut records = Vec::new();
            assert_eq!(pd::append_records(&mut records, &samples, &renderers, &slots, &attachment, |_, _, _| {}), 0);
            let heights = crate::map_lights::decal_corners(&records[0]).unwrap()
                .map(|p| to_world.transform_point3(glam::Vec3::from_array(p)).y - anchor[1]);
            assert!(heights.iter().all(|y| y.is_finite()));
            let low = heights.into_iter().reduce(f32::min).unwrap();
            let high = heights.into_iter().reduce(f32::max).unwrap();
            println!("CEPOOL medium offset {offset:?} packed Y relative to anchor [{low}, {high}]");
            assert!(low < offset[1] && high > offset[1]);
            assert_eq!(low > 0., offset == plan.offset);
        }
    }

    /// ce-pool 1211 (installed guts program): the first and last instance tick (60 Hz) with decal samples per guts
    /// decal layer under the cast pack's instance clocks: `none` (no missile clock, isRunning always true), `range`
    /// (the missile clock: isRunning false at the 13 Range frames, as the cast pack ran the guts before ce-pool) and
    /// `resident` (Range attributes, isRunning to the guts residence: animation end + CltParam1 = 30.48 s), each
    /// with and without scene hits. Also exercise the live cast's soft stop for three instance sequences.
    #[test]
    #[ignore = "reads the installed Corpse Explosion guts program"]
    fn installed_guts_pool_residence() {
        use d2r_particles::pvm::{EffectProgram, capture, set::root_word_policy};
        let Some(_g) = d2r_assets::gamefiles::init_from_env().ok().flatten() else {
            panic!("D2R_GAME_FILES not set");
        };
        let path = "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles";
        let bytes = d2r_assets::gamefiles::read_under(std::path::Path::new("."), path).unwrap();
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = capture::plan(&program).unwrap();
        let renderers = pd::decal_renderers(&program, &plans).unwrap();
        let hz = crate::map_particles::diablo::CLASSIC_HZ;
        // corpse_explosion.rs: anim end ((13 * 16 / 16).ceil() - 1) / 25 + 750 / 25 = 30.48 s.
        let residence_s = 12. / hz + 750. / hz;
        // Independent installed-program expectations. L8's eighth random draw sets C (1..4 s).
        // Evolve adds dt/C to B while stopped, killing on saturation. Use repeated f32 additions,
        // not ceil(C * 60). L4/C and L6/D use dt directly. Last ticks exclude the kill step.
        let ticks = 2100usize;
        let c1 = 2.0502005_f32;
        let range = Some((13., hz));
        let residence = Some(residence_s * hz);
        for (clock, frames, resident, sequence, duration, first_fade, last_short, last_long) in [
            ("none", None, None, 1, c1, ticks + 1, ticks, ticks),
            ("range", range, None, 1, c1, 33, 92, 155),
            ("resident", range, residence, 1, c1, 1830, 1889, 1952),
            ("live", range, residence, 1, c1, 1830, 1889, 1952),
            ("live", range, residence, 3, 2.5630417, 1830, 1889, 1982),
            ("live", range, residence, 4, 3.768096, 1830, 1889, 2055),
        ] {
            for no_hit in [true, false] {
                let case = format!("{clock} sequence {sequence} no_hit {no_hit}");
                let mut cfg = super::super::cast::missile_instance_config(root_word_policy(path, sequence), sequence, 13.0);
                cfg.no_scene_hit = no_hit;
                cfg.missile_frames = frames;
                let mut inst = super::super::cast::new_instance(program.clone(), cfg).unwrap();
                inst.set_missile_residence(resident);
                inst.set_view(d2r_particles::pvm::runtime::ViewInput { view: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.] });
                let slot = |layer: usize, name: &str| usize::from(inst.program.layers[layer].binding(name).unwrap().resolved_slot());
                let duration_slot = slot(8, "C");
                let fades = [(4, slot(4, "C"), last_short), (6, slot(6, "D"), last_short), (8, slot(8, "B"), last_long)];
                let mut handles = [None; 3];
                let mut last_odd = [0; 3];
                let mut progress = [0.0_f32; 3];
                let mut seen: BTreeMap<usize, (usize, usize, usize)> = BTreeMap::new();
                for tick in 1..=ticks {
                    inst.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
                    inst.set_owner_velocity([0.; 3]);
                    // The live cast soft-stops at frame-start age. Keep a separate residence-only control.
                    if clock == "live" && (tick - 1) as f32 / 60. >= residence_s && !inst.is_stopped() {
                        assert_eq!(tick, first_fade, "{case}");
                        inst.stop_effect();
                    }
                    inst.tick_frame(1. / 60.).unwrap();
                    let samples = pd::decal_samples(&inst, &plans, &renderers);
                    // Retain first/last and peak counts for the other renderer (scene-hit splashes) too.
                    for r in &renderers {
                        let count = samples.iter().filter(|s| s.layer == r.layer).count();
                        if count > 0 {
                            let e = seen.entry(r.layer).or_insert((tick, tick, 0));
                            e.1 = tick;
                            e.2 = e.2.max(count);
                        }
                    }
                    for (i, (layer, fade_slot, last)) in fades.into_iter().enumerate() {
                        if tick >= first_fade {
                            let seconds = if layer == 8 { duration } else { 1. };
                            progress[i] = (progress[i] + (1. / 60.) / seconds).min(1.);
                        }
                        let mut matches = samples.iter().filter(|s| s.layer == layer);
                        let sample = matches.next();
                        assert_eq!(sample.is_some(), (2..=last).contains(&tick), "{case} L{layer} tick {tick}");
                        assert!(matches.next().is_none(), "{case} L{layer} duplicate at tick {tick}");
                        assert_eq!(progress[i] == 1., tick > last, "{case} L{layer} saturation at tick {tick}");
                        let Some(s) = sample else { continue };
                        let id = (s.particle, s.handle);
                        assert_eq!(*handles[i].get_or_insert(id), id, "{case} L{layer} tick {tick}");
                        let pool = &inst.pools[layer];
                        let read = |slot: usize| pool.ext[s.particle * pool.ext_count + slot].f(0);
                        if layer == 8 {
                            assert_eq!(read(duration_slot), duration, "{case} L8 C at tick {tick}");
                        }
                        assert_eq!(read(fade_slot), progress[i], "{case} L{layer} fade at tick {tick}");
                        if tick % 2 == 1 { last_odd[i] = tick; }
                    }
                }
                assert_eq!(inst.is_stopped(), clock == "live", "{case}");
                let hit = if no_hit { "no-hit" } else { "hit" };
                for (layer, (first, last, max)) in &seen {
                    println!("CEPOOL residence {clock} {hit} L{layer}: first tick {first} last tick {last} ({:.2} s) max {max} samples, sequence {sequence}", *last as f32 / 60.);
                }
                let last = [last_short, last_short, last_long];
                assert_eq!(last_odd, last.map(|t| t - usize::from(t % 2 == 0)), "{case}");
                println!("CEPOOL {case} L4/6/8 last {last:?}, odd ticks {last_odd:?}, L8 C {duration}");
            }
        }
    }
    /// druid-skills4 (CL1.skill-222/231/241, installed programs): every vine pod program routes under the default scope
    /// and binds its dirt decal renderer(s) (`T_FX_decal_vine_beast_dirt_*`); under the missile clock (Range at 25 Hz,
    /// the pod driver's life) the dirt decal has a live sample from the first ticks (the retail patch shows at once),
    /// and at the gameplay camera its records reach the ground pixel under the pod (receiver loop). Prints first and
    /// last decal tick and the box size per program.
    #[test]
    #[ignore = "reads the installed vine pod programs"]
    fn installed_vine_pod_decals() {
        use super::super::{mat, translate};
        use d2r_particles::pvm::{EffectProgram, capture, set::root_word_policy};
        let Some(_g) = d2r_assets::gamefiles::init_from_env().ok().flatten() else {
            panic!("D2R_GAME_FILES not set");
        };
        let hz = crate::map_particles::diablo::CLASSIC_HZ;
        let anchor = [291.0f32, 0.0, 559.0];
        let distance = crate::map_viewer::ORIGINAL_MODE1_DISTANCE;
        let view = crate::camera::pose(anchor, distance).view();
        let vr = crate::map_lights::decal_attachment(&view);
        let up = [vr[1][0], vr[1][1], vr[1][2]];
        let to_receiver = |p: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| p[0] * vr[0][c] + p[1] * vr[1][c] + p[2] * vr[2][c] + vr[3][c]) };
        // (program, missiles.txt Range of its row)
        let programs = [
            ("data/hd/vfx/particles/missiles/expansion_pod_neutral_1/vfx_vine_beast_neutral1.particles", 200.),
            ("data/hd/vfx/particles/missiles/expansion_pod_neutral_fade_out/vfx_vine_beast_neutral_fadeout.particles", 11.),
            ("data/hd/vfx/particles/missiles/expansion_pod_walk_1/vfx_vine_beast_walk1.particles", 200.),
            ("data/hd/vfx/particles/missiles/expansion_pod_walk_2/vfx_vine_beast_walk2.particles", 200.),
            ("data/hd/vfx/particles/missiles/expansion_pod_attack_1/vfx_vine_beast_attack1.particles", 75.),
        ];
        let mut verdicts = Vec::new();
        for (path, range) in programs {
            let routed = routed(Scope::Compared, path);
            let bytes = d2r_assets::gamefiles::read_under(std::path::Path::new("."), path).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let plans = capture::plan(&program).unwrap();
            let renderers = pd::decal_renderers(&program, &plans).unwrap();
            let dirt = renderers.iter().filter(|r| r.cache.paths.diffuse.as_deref().is_some_and(|d| d.to_ascii_lowercase().contains("vine_beast_dirt"))).count();
            for r in &renderers {
                let p = &r.cache.paths;
                println!("PODDECAL {path} layer {} diffuse {:?} normal {:?} orm {:?}", r.layer, p.diffuse, p.normal, p.orm);
            }
            let mut tex = d2r_particles::decal_slots::DecalTextures::new();
            let slots = pd::bind_slots(&renderers, &mut tex);
            let mut cfg = super::super::cast::missile_instance_config(root_word_policy(path, 1), 1, range);
            cfg.no_scene_hit = true;
            cfg.missile_frames = Some((range, hz));
            let mut inst = super::super::cast::new_instance(program.clone(), cfg).unwrap();
            let particle_view = mat(&translate(anchor), &view);
            let ticks = ((range / hz + 3.) * 60.) as usize;
            let (mut first, mut last, mut early) = (None, None, Vec::new());
            for tick in 1..=ticks {
                inst.set_view(d2r_particles::pvm::runtime::ViewInput { view: particle_view });
                inst.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
                inst.set_owner_velocity([0.; 3]);
                inst.tick_frame(1. / 60.).unwrap();
                let s = pd::decal_samples(&inst, &plans, &renderers);
                if !s.is_empty() {
                    first.get_or_insert(tick);
                    last = Some(tick);
                    if early.is_empty() && tick >= 6 {
                        early = s.clone();
                    }
                    if [1, 6, 15, 30, 60, 120, 240, 480].contains(&tick) {
                        for x in &s {
                            println!("PODDECAL {path} tick {tick} L{} pos {:?} size {:?} thr {} weight {} edge {}", x.layer, x.inputs.position, x.inputs.size, x.inputs.threshold_value, x.inputs.decal_weight, x.inputs.edge_fade);
                        }
                    }
                }
            }
            let attachment = pd::attachment(&translate(anchor), &view);
            let mut records = Vec::new();
            let mut accepted = Vec::new();
            pd::append_records(&mut records, &early, &renderers, &slots, &attachment, |_, s, _| accepted.push(s.clone()));
            let mut passes = 0;
            for (s, rec) in accepted.iter().zip(&records) {
                let i = &s.inputs;
                let ground = to_receiver([anchor[0] + i.position[0], 0., anchor[2] + i.position[2]]);
                let (inside, _, window) = receiver_loop(rec, ground, up);
                passes += usize::from(inside && window);
            }
            println!("PODDECAL {path}: routed {routed} renderers {} dirt {dirt} first tick {first:?} last tick {last:?} ({:.2} s, Range {:.2} s) records {} reach-ground {passes}",
                renderers.len(), last.unwrap_or(0) as f32 / 60., range / hz, records.len());
            verdicts.push((path, routed, dirt, first, passes));
        }
        println!("PODDECAL verdicts {verdicts:?}");
        for (path, routed, dirt, first, passes) in &verdicts {
            assert!(*routed, "{path} not routed");
            if path.contains("neutral1") || path.contains("walk1.") || path.contains("walk2.") {
                assert!(*dirt > 0, "{path}: no vine dirt decal renderer");
                assert!(first.is_some_and(|t| t <= 6), "{path}: the dirt decal is not live in the first ticks ({first:?})");
                assert!(*passes > 0, "{path}: no dirt decal record reaches the ground pixel");
            }
        }
    }

    /// pod-decal-evidence (CL1.skill-222/231/241, installed programs): how long the pod dirt (decal and the Standard
    /// DirtShape body) lasts. Per pod program two runs under the missile clock (Range at 25 Hz): `range` keeps the
    /// effect running to Range; `stop36` soft-stops it after 36 client frames (1.44 s, the classic standing-pod
    /// replacement: `Skills_CltDoFunc_EMon_VineAttack` explodes the standing pod when the next one fires; missile
    /// removal is a soft stop, `hardKillOnDestroy` false). Prints, every 6 ticks around the stop and at the end, the
    /// live counts per layer, each dirt decal sample (size, threshold, weight, edge fade) and each body pose (scale),
    /// then the last tick of the decal and of the body. For death also observe enabled samples in the VM alone
    /// past the cast's cleanup cap. A sample at the observation limit gives only a lower bound on its lifetime.
    #[test]
    #[ignore = "reads the installed vine pod programs"]
    fn installed_vine_pod_soft_stop() {
        use d2r_particles::pvm::{EffectProgram, capture, set::root_word_policy};
        use super::super::cast::AFTER_RANGE_CAP_S;
        let game = d2r_assets::gamefiles::require();
        let hz = crate::map_particles::diablo::CLASSIC_HZ;
        const DEATH: &str = "data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles";
        let programs = [
            ("data/hd/vfx/particles/missiles/expansion_pod_neutral_1/vfx_vine_beast_neutral1.particles", 200.),
            ("data/hd/vfx/particles/missiles/expansion_pod_walk_1/vfx_vine_beast_walk1.particles", 200.),
            ("data/hd/vfx/particles/missiles/expansion_pod_walk_2/vfx_vine_beast_walk2.particles", 200.),
            ("data/hd/vfx/particles/missiles/expansion_pod_neutral_fade_out/vfx_vine_beast_neutral_fadeout.particles", 11.),
            (DEATH, 51.),
        ];
        let mut verdicts = Vec::new();
        for (path, range) in programs {
            let bytes = game.read(path).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let plans = capture::plan(&program).unwrap();
            let renderers = pd::decal_renderers(&program, &plans).unwrap();
            let mut bodies = crate::map_particles::standard_body::Bodies::find(&program, |_, _| false, |p| game.contains(p)).unwrap();
            if let Some(b) = bodies.as_mut() {
                let errors = b.animate(|p| Some(game.read(p).unwrap()));
                assert!(errors.is_empty(), "{path}: {errors:?}");
            }
            for (label, stop_tick) in [("range", None), ("stop36", Some((36.0 / hz * 60.0) as usize))] {
                let mut cfg = super::super::cast::missile_instance_config(root_word_policy(path, 1), 1, range);
                cfg.no_scene_hit = true;
                cfg.missile_frames = Some((range, hz));
                let mut inst = super::super::cast::new_instance(program.clone(), cfg).unwrap();
                let cap_s = range / hz + AFTER_RANGE_CAP_S;
                // cast tests (tick - 1) / 60 > cap_s after stepping. Keep observing the VM independently.
                let cleanup = (cap_s * 60.).floor() as usize + 2;
                let ticks = if path == DEATH { cleanup + 30 * 60 } else { (cap_s * 60.) as usize };
                let mut last_enabled = BTreeMap::new();
                let (mut decal_last, mut body_last, mut drained) = (None, None, None);
                for tick in 1..=ticks {
                    if stop_tick.is_some_and(|s| tick > s) && !inst.is_stopped() {
                        inst.stop_effect();
                        println!("PODSTOP {path} {label} stop at tick {tick}");
                    }
                    inst.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
                    inst.set_owner_velocity([0.; 3]);
                    inst.tick_frame(1. / 60.).unwrap();
                    let s = pd::decal_samples(&inst, &plans, &renderers);
                    if path == DEATH {
                        for sample in &s {
                            let i = &sample.inputs;
                            last_enabled.insert(sample.layer, (tick, i.decal_weight, i.edge_fade, i.threshold_value));
                        }
                    }
                    let poses = bodies.as_ref().map(|b| b.poses(&inst)).unwrap_or_default();
                    if !s.is_empty() { decal_last = Some(tick) }
                    if !poses.is_empty() { body_last = Some(tick) }
                    if drained.is_none() && inst.is_stopped() && inst.stopped_and_drained() { drained = Some(tick) }
                    let near_stop = stop_tick.is_some_and(|st| tick + 6 >= st && tick <= st + 150);
                    let near_range = stop_tick.is_none() && tick as f32 + 12. >= range / hz * 60. && tick as f32 <= range / hz * 60. + 90.;
                    let near_cleanup = path == DEATH && tick.abs_diff(cleanup) <= 1;
                    if near_cleanup || (tick % 6 == 0 && (near_stop || near_range)) || [2, 30, 60].contains(&tick) {
                        let live: Vec<usize> = (0..inst.layer_count()).map(|l| inst.alive(l)).collect();
                        let ds: Vec<String> = s.iter().map(|x| format!("L{} size [{:.2} {:.2} {:.2}] thr {:.3} w {:.3} edge {:.3}", x.layer,
                            x.inputs.size[0], x.inputs.size[1], x.inputs.size[2], x.inputs.threshold_value, x.inputs.decal_weight, x.inputs.edge_fade)).collect();
                        let bs: Vec<String> = poses.iter().map(|(k, p)| format!("{} scale [{:.2} {:.2} {:.2}]", k.rsplit('|').next().unwrap_or(""),
                            p.scale[0], p.scale[1], p.scale[2])).collect();
                        println!("PODSTOP {path} {label} tick {tick} ({:.2} s) live {live:?} decals {ds:?} bodies {bs:?}", tick as f32 / 60.);
                    }
                }
                if path == DEATH {
                    for (&layer, &(last, weight, edge, threshold)) in &last_enabled {
                        println!("PODSTOP death {label} L{layer} cleanup tick {cleanup} last enabled tick {last} weight {weight} edge {edge} threshold {threshold} observed through {ticks} still enabled at limit {}", last == ticks);
                    }
                    // The early stop is a diagnostic control. The normal Range clock has both decals past cleanup.
                    if stop_tick.is_none() {
                        for layer in [6, 11] {
                            assert!(last_enabled.get(&layer).is_some_and(|v| v.0 > cleanup),
                                "death L{layer} has no enabled decal past tick {cleanup}: {last_enabled:?}");
                        }
                    }
                }
                println!("PODSTOP {path} {label}: decal last tick {decal_last:?} body last tick {body_last:?} drained {drained:?} (Range {:.2} s)", range / hz);
                verdicts.push((path, label, decal_last, body_last));
            }
        }
        println!("PODSTOP verdicts {verdicts:?}");
        for (path, label, decal_last, _) in &verdicts {
            if !path.contains("fadeout") {
                assert!(decal_last.is_some(), "{path} {label}: no dirt decal sample");
            }
        }
    }
}
