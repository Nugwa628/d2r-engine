//! Original effect-owned model poses on the existing objfx vertex path.

use crate::map_particles::castapi::diabclip::OBJFX_SIDE;
use crate::map_particles::live_skull::enabled;
use glam::{Mat4, Vec3};
use d2r_animation::{Animation, pose_original};
use d2r_assets::{actor, gr2::Reader, model, skeleton};
use d2r_map::generation::object_pose::bundle_path;
use d2r_particles::pvm::model::INVALID;

use super::*;

const BONE_SPIRIT_FLIGHT: &str =
    "data/hd/vfx/particles/missiles/bone_spirit/vfx_bone_spirit.particles";
const BONE_ARMOR_FRONT: &str =
    "data/hd/vfx/particles/overlays/necro/bonearmor_front/vfx_BoneArmor_Front.particles";
/// druid: the vine pod programs (`missiles/expansion_pod_*/vfx_vine_beast_*.particles`) draw the same effect-owned
/// animated model instance (`vine_beast.model` / `.skeleton` / `vine_beast_*.animation`). `D2R_VINE_POD_MESH=0` off.
pub(super) fn vine_pod(key: &str) -> bool {
    key.starts_with("data/hd/vfx/particles/missiles/expansion_pod_")
        && key.contains("/vfx_vine_beast_")
        && std::env::var("D2R_VINE_POD_MESH").map_or(true, |v| v.trim() != "0")
}
/// The Grim Ward programs (`missiles/grim_ward_{small,medium,large}[_start|_stop]/fx_grim_ward_*.particles`)
/// draw the effect-owned animated totem (`lit_mesh/grimward*/grimward*.model` / `.skeleton` / `Player_GrimWard*`
/// clips; wiki Particles/fx_grim_ward_medium). Before this hook the ward's mesh records had no posed vertices and drew
/// nothing (connected GPU run r14). Same rules as the vine pods: renderers with a set `Animation` property, a finite
/// `LoopCount` holds the last pose (HYPOTHESIS). `D2R_GRIM_WARD_MESH=0` off.
pub(super) fn grim_ward(key: &str) -> bool {
    key.starts_with("data/hd/vfx/particles/missiles/grim_ward_")
        && key.contains("/fx_grim_ward_")
        && std::env::var("D2R_GRIM_WARD_MESH").map_or(true, |v| v.trim() != "0")
}
const MODEL_IDS: &str = "ModelInstanceTracking.AnimatedModelInstanceIds";

/// The program's effect-owned animated meshes: Bone Spirit / Bone Armor declare exactly one; a vine pod program may
/// declare several renderers over meshes of one multi-mesh model (druid).
pub(super) struct EffectMesh {
    parts: Vec<MeshPart>,
}

impl EffectMesh {
    pub(super) fn load(
        root: &Path,
        effect: &ParticleEffect,
        program: &EffectProgram,
        plans: &[LayerPlan],
        configs: &[live_particles::ConversionConfig],
    ) -> Result<Option<Self>> {
        // The Grim Ward totems follow the vine pod rules (several animated renderers, finite LoopCount).
        let vine = vine_pod(&effect.key) || grim_ward(&effect.key);
        if !matches!(effect.key.as_str(), BONE_SPIRIT_FLIGHT | BONE_ARMOR_FRONT) && !vine {
            return Ok(None);
        }
        // When standard_body routes a vine pod program, its Diablo_Standard_Mesh renderers are
        // intentionally omitted from `configs` and drawn with PBR materials by `standard_bodies`; skip those
        // omitted renderers here so the program binds instead of withholding with "lacks prepared records".
        #[cfg(feature = "map-viewer")]
        let standard_routed = vine && crate::map_particles::standard_body::routed(&effect.key);
        #[cfg(not(feature = "map-viewer"))]
        let standard_routed = false;
        let declared: Vec<(usize, usize)> = program
            .layers
            .iter()
            .enumerate()
            .flat_map(|(layer, entry)| {
                entry
                    .renderers
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.model == Some(false))
                    .map(move |(renderer, _)| (layer, renderer))
            })
            // Vine pods (druid): the pod program also draws static lava-rock meshes (empty `Animation` property, no
            // skeleton or clip). Only renderers with a set `Animation` property create an animated model instance.
            // Bone Spirit and Bone Armor each keep their single mesh.
            .filter(|&(layer, renderer)| !vine || animated_renderer(program, layer, renderer))
            .filter(|&(layer, renderer)| {
                !standard_routed
                    || configs.iter().any(|c| c.layer == layer && c.renderer == renderer as u64 && c.mesh)
            })
            .collect();
        if standard_routed && declared.is_empty() {
            return Ok(None);
        }
        need(!declared.is_empty(), "effect-owned model: has no effect-owned mesh")?;
        need(declared.len() == 1 || vine, "ambiguous Bone Spirit effect-owned mesh")?;
        let parts = declared
            .into_iter()
            .map(|(layer, renderer)| MeshPart::load(root, effect, program, plans, configs, layer, renderer, vine))
            .collect::<Result<Vec<_>>>()?;
        Ok(Some(Self { parts }))
    }

    pub(super) fn bind(
        &self,
        inst: &EffectInstance,
        configs: &[live_particles::ConversionConfig],
        frames: &mut [ParticleFrame],
    ) -> Result<()> {
        self.parts.iter().try_for_each(|part| part.bind(inst, configs, frames))
    }

    /// loadperf direct PVM: bind posed vertices for dynamic `(template_record, live_particle_slot, frame)` tuples.
    pub(super) fn bind_indexed(
        &self,
        inst: &EffectInstance,
        frames: &mut [(usize, usize, ParticleFrame)],
    ) -> Result<()> {
        self.parts.iter().try_for_each(|part| part.bind_indexed(inst, frames))
    }
}

/// Whether the source renderer's `Animation` property is set (nonempty numeric value with a nonzero first word).
fn animated_renderer(program: &EffectProgram, layer: usize, renderer: usize) -> bool {
    let pkb = program.model();
    let Some(cache) = pkb.objects.iter().find(|o| o.uid_is(&program.layers[layer].source_uid)) else {
        return false;
    };
    let Some(draw) = cache.links("Renderers").get(renderer).and_then(|&u| pkb.object(u)) else {
        return false;
    };
    draw.links("Properties")
        .iter()
        .filter_map(|&u| pkb.object(u))
        .find(|p| p.string("PropertyName") == "Animation")
        .and_then(|p| p.bytes("PropertyValueNumeric").get(..4).map(|b| u32::from_le_bytes(b.try_into().unwrap())))
        .is_some_and(|w| w != 0)
}

pub(super) struct MeshPart {
    records: Vec<usize>,
    layer: usize,
    id_slot: usize,
    id_lane: usize,
    skeleton: skeleton::Skeleton,
    animation: Animation,
    speed: f32,
    /// `Animation.LoopCount` (0 = unlimited, the qualified control).
    loops: u32,
    /// Per drawn model mesh: its vertices and bone palette. Bone Spirit / Bone Armor have one; a vine pod renderer
    /// draws both meshes of vine_beast.model, one prepared record per mesh (druid).
    meshes: Vec<(Vec<model::Vertex>, Vec<u32>)>,
    /// The mesh of each record (parallel to `records`).
    record_mesh: Vec<usize>,
}

impl MeshPart {
    #[allow(clippy::too_many_arguments)]
    fn load(
        root: &Path,
        effect: &ParticleEffect,
        program: &EffectProgram,
        plans: &[LayerPlan],
        configs: &[live_particles::ConversionConfig],
        layer: usize,
        renderer: usize,
        vine: bool,
    ) -> Result<Self> {
        let id_slot = plans[layer]
            .inputs
            .iter()
            .find(|f| f.renderer == renderer && f.name == MODEL_IDS && f.native_type == 28)
            .and_then(|f| f.slot)
            .map(usize::from)
            .ok_or_else(|| bad("effect-owned model: mesh lacks its animated-model ID input"))?;
        let id_lane = program.layers[layer].renderers[..renderer]
            .iter()
            .filter(|r| r.model.is_some())
            .count();
        need(id_lane < 4, "effect-owned model: animated model ID lane")?;
        let records: Vec<usize> = configs
            .iter()
            .enumerate()
            .filter(|(_, c)| c.layer == layer && c.renderer == renderer as u64 && c.mesh)
            .map(|(record, _)| record)
            .collect();
        need(
            !records.is_empty(),
            "effect-owned model: effect-owned mesh lacks prepared records",
        )?;

        let pkb = program.model();
        let cache = pkb
            .objects
            .iter()
            .find(|o| o.uid_is(&program.layers[layer].source_uid))
            .ok_or_else(|| bad("effect-owned model: source mesh layer cache"))?;
        let draw = cache
            .links("Renderers")
            .get(renderer)
            .and_then(|&u| pkb.object(u))
            .ok_or_else(|| bad("effect-owned model: source mesh renderer"))?;
        let properties = draw.links("Properties");
        let property = |name| {
            properties
                .iter()
                .filter_map(|&u| pkb.object(u))
                .find(|p| p.string("PropertyName") == name)
        };
        let path = |name| {
            property(name)
                .map(|p| p.string("PropertyValueStr"))
                .filter(|s| !s.is_empty())
                .ok_or_else(|| bad(format!("effect-owned model: missing source {name}")))
        };
        let numeric = |name| {
            property(name)
                .and_then(|p| p.bytes("PropertyValueNumeric").get(..4))
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        };
        let speed = f32::from_bits(numeric("Animation.Speed").unwrap_or_default());
        need(
            speed.is_finite() && speed > 0.0,
            "effect-owned model: animation speed",
        )?;
        // The native numeric getter 9a4550 returns zero for absent LoopCount.
        // Control dfe070 advances that mode through the wrap helper at every end.
        let loops = numeric("Animation.LoopCount").unwrap_or_default();
        need(
            loops == 0 || vine,
            "effect-owned model: only qualifies the original unlimited control",
        )?;
        let read = |relative: &str| {
            d2r_assets::gamefiles::read_under(root, relative)
                .map_err(|e| bad(format!("{relative}: {e}")))
        };
        let mesh_path = actor::diagnostic_lod_path(path("General.Mesh")?, 0).map_err(bad)?;
        let skeleton_bytes = read(path("Animation.Skeleton")?)?;
        let skeleton = skeleton::read_skeleton(&mut Reader::new(&skeleton_bytes).map_err(bad)?)
            .map_err(bad)?;
        let animation_path = path("Animation.AnimationFile")?;
        let clip = Path::new(animation_path)
            .file_stem()
            .and_then(|p| p.to_str())
            .ok_or_else(|| bad("effect-owned model: animation clip name"))?;
        let archive = read(&bundle_path(animation_path))?;
        let animation =
            d2r_animation::decode::read_animation(&mut Reader::new(&archive).map_err(bad)?, clip)
                .map_err(bad)?;
        let mesh_bytes = read(&mesh_path)?;
        let original =
            model::read_model(&mut Reader::new(&mesh_bytes).map_err(bad)?).map_err(bad)?;
        let geometry_matches = |mesh: &model::Mesh, index: usize| {
            let (vertices, indices) = &effect.geometry[index];
            vertices.len() == mesh.vertices.len() * 76
                && indices.len() == mesh.indices.len() * 4
                && vertices.chunks_exact(76).zip(&mesh.vertices).all(|(p, v)| {
                    p[..12]
                        .chunks_exact(4)
                        .zip(v.position)
                        .all(|(bytes, x)| bytes == x.to_le_bytes())
                })
                && indices
                    .chunks_exact(4)
                    .zip(&mesh.indices)
                    .all(|(bytes, v)| bytes == v.to_le_bytes())
        };
        // Bone Spirit / Bone Armor: the one mesh of the model. Vine pods (druid): every record is the model mesh whose
        // vertices and indices equal its prepared geometry (vine_beast.model has two meshes; each renderer draws both).
        if original.meshes.len() != 1 && !vine {
            return Err(bad("effect-owned model: original mesh count"));
        }
        let mut used: Vec<usize> = Vec::new();
        let mut record_mesh = Vec::with_capacity(records.len());
        for &record in &records {
            let found = original.meshes.iter().position(|m| geometry_matches(m, record)).ok_or_else(|| {
                // druid diagnostic: the prepared record sizes against every model mesh (76-byte vertices).
                let prepared = (effect.geometry[record].0.len() / 76, effect.geometry[record].1.len() / 4);
                let meshes: Vec<(usize, usize)> = original.meshes.iter().map(|m| (m.vertices.len(), m.indices.len())).collect();
                bad(format!("effect-owned model: prepared vertices differ from original skinned mesh ({mesh_path}: record {record} (vertices, indices) {prepared:?}, model meshes {meshes:?})"))
            })?;
            let slot = match used.iter().position(|&u| u == found) {
                Some(slot) => slot,
                None => {
                    used.push(found);
                    used.len() - 1
                }
            };
            record_mesh.push(slot);
        }
        let mut meshes = Vec::with_capacity(used.len());
        for &m in &used {
            let mesh = &original.meshes[m];
            let [group] = mesh.groups.as_slice() else {
                return Err(bad("effect-owned model: original topology group count"));
            };
            need(
                mesh.skinned
                    && group.first_index == 0
                    && group.index_count as usize == mesh.indices.len(),
                "effect-owned model: original skinned mesh layout",
            )?;
            meshes.push((mesh.vertices.clone(), actor::bone_palette(mesh, &skeleton).map_err(bad)?));
        }
        Ok(Self {
            records,
            layer,
            id_slot,
            id_lane,
            skeleton,
            animation,
            speed,
            loops,
            meshes,
            record_mesh,
        })
    }

    pub(super) fn bind(
        &self,
        inst: &EffectInstance,
        configs: &[live_particles::ConversionConfig],
        frames: &mut [ParticleFrame],
    ) -> Result<()> {
        let pool = &inst.pools[self.layer];
        let live: Vec<_> = pool
            .particles
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.is_dead())
            .collect();
        let mut poses = BTreeMap::new();
        for (&index, &mesh) in self.records.iter().zip(&self.record_mesh) {
            let frame = &mut frames[index];
            if !enabled(frame) {
                continue;
            }
            let &(slot, particle) = live
                .get(configs[index].particle)
                .ok_or_else(|| bad("effect-owned model: active mesh has no particle"))?;
            let id = pool
                .ext
                .get(slot * pool.ext_count + self.id_slot)
                .filter(|_| self.id_slot < pool.ext_count)
                .ok_or_else(|| bad("effect-owned model: active mesh has no ID slot"))?
                .i(self.id_lane);
            if id == INVALID {
                // Native invalid-model IDs cause no model draw.
                frame.sample[304..308].fill(0);
                continue;
            }
            need(
                inst.models().live.contains(&(id, false)),
                "effect-owned model: mesh model ID is not live",
            )?;
            let age = inst.scene_time() - particle.init_scene_time;
            need(
                age.is_finite() && age >= 0.0,
                "effect-owned model: particle model clock",
            )?;
            let key = (age.to_bits(), mesh);
            if let std::collections::btree_map::Entry::Vacant(entry) = poses.entry(key) {
                entry.insert(Arc::<[u8]>::from(self.mesh_vertices_at(age, mesh)?));
            }
            frame.side.insert(OBJFX_SIDE, poses[&key].clone());
        }
        Ok(())
    }

    /// loadperf direct PVM: pose every drawn frame whose template record belongs to this animated mesh part.
    pub(super) fn bind_indexed(
        &self,
        inst: &EffectInstance,
        frames: &mut [(usize, usize, ParticleFrame)],
    ) -> Result<()> {
        let pool = &inst.pools[self.layer];
        let live: Vec<_> = pool
            .particles
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.is_dead())
            .collect();
        let mut poses = BTreeMap::new();
        for (record_idx, particle_idx, frame) in frames.iter_mut() {
            let Some(pos) = self.records.iter().position(|&r| r == *record_idx) else {
                continue;
            };
            if !enabled(frame) {
                continue;
            }
            let mesh = self.record_mesh[pos];
            let &(slot, particle) = live
                .get(*particle_idx)
                .ok_or_else(|| bad("effect-owned model: active mesh has no particle"))?;
            let id = pool
                .ext
                .get(slot * pool.ext_count + self.id_slot)
                .filter(|_| self.id_slot < pool.ext_count)
                .ok_or_else(|| bad("effect-owned model: active mesh has no ID slot"))?
                .i(self.id_lane);
            if id == INVALID {
                frame.sample[304..308].fill(0);
                continue;
            }
            need(
                inst.models().live.contains(&(id, false)),
                "effect-owned model: mesh model ID is not live",
            )?;
            let age = inst.scene_time() - particle.init_scene_time;
            need(
                age.is_finite() && age >= 0.0,
                "effect-owned model: particle model clock",
            )?;
            let key = (age.to_bits(), mesh);
            if let std::collections::btree_map::Entry::Vacant(entry) = poses.entry(key) {
                entry.insert(Arc::<[u8]>::from(self.mesh_vertices_at(age, mesh)?));
            }
            frame.side.insert(OBJFX_SIDE, poses[&key].clone());
        }
        Ok(())
    }

    #[cfg(test)]
    fn vertices_at(&self, age: f32) -> Result<Vec<u8>> {
        self.mesh_vertices_at(age, 0)
    }

    fn mesh_vertices_at(&self, age: f32, mesh: usize) -> Result<Vec<u8>> {
        let (vertices, palette) = &self.meshes[mesh];
        let played = age * self.speed;
        // druid (vine pods): a finite LoopCount holds the last pose after its plays (HYPOTHESIS; the native
        // control's finite-count end is not analysed). 0 keeps the qualified unlimited wrap.
        let time = if self.loops > 0 && played >= self.animation.duration * self.loops as f32 {
            self.animation.duration
        } else {
            played % self.animation.duration
        };
        let pose = pose_original(&self.skeleton, &self.animation, time).map_err(bad)?;
        let mut bytes = Vec::with_capacity(8 + vertices.len() * 24);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(vertices.len() as u32).to_le_bytes());
        for v in vertices {
            let mut skin = [0.0; 16];
            for (&slot, weight) in v.joints.iter().zip(v.weights).filter(|(_, w)| *w != 0.0) {
                let bone = *palette
                    .get(slot as usize)
                    .ok_or_else(|| bad("effect-owned model: joint outside mesh palette"))?;
                for (dst, src) in skin.iter_mut().zip(pose.skin[bone as usize]) {
                    *dst += src * weight;
                }
            }
            let skin = Mat4::from_cols_array(&skin);
            let position = skin.transform_point3(Vec3::from_array(v.position));
            let normal = skin
                .transform_vector3(Vec3::from_array(v.normal))
                .normalize_or_zero();
            need(
                position.is_finite() && normal.is_finite(),
                "effect-owned model: animated model produced nonfinite vertices",
            )?;
            // Positions stay in mesh space. The original particle sample still
            // supplies all model-to-effect transforms and material parameters.
            for coord in position.to_array().into_iter().chain(normal.to_array()) {
                bytes.extend_from_slice(&coord.to_le_bytes());
            }
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::{
        cast::missile_instance_config,
        castapi::{bone_spirit::BoneSpiritSource, diabclip::objfx_vb},
    };

    #[test]
    #[ignore = "requires installed sources and the separately prepared Bone Spirit flight and impact packets"]
    fn installed_spirit_own_mesh_changes_vertices_on_both_missiles() {
        let game = d2r_assets::gamefiles::require();
        let read = |p: &str| game.read(p).map_err(|e| format!("{p}: {e}"));
        let root = d2r_assets::gamefiles::root_or(PathBuf::from(".local/extracted"));
        let plan = |id| BoneSpiritSource::load(&read, id).unwrap();
        let [hero, knight] = [plan(93), plan(211)];
        let packaged = |env, key| {
            let dir = PathBuf::from(
                std::env::var_os(env)
                    .unwrap_or_else(|| panic!("set {env} to the original prepared bundle")),
            );
            let entry = dir.parent().unwrap().parent().unwrap();
            let effect = ParticleEffect::load(key, &dir, entry).unwrap();
            NativeEffect::load(&root, effect).unwrap()
        };
        let flight = packaged("D2R_BONE_SPIRIT_FLIGHT", &hero.flight.program);
        let impact = packaged("D2R_BONE_SPIRIT_IMPACT", &hero.impact.program);
        let mesh = &flight.animated_mesh.as_ref().unwrap().parts[0];
        assert!(impact.animated_mesh.is_none());
        let index = mesh.records[0];
        assert_eq!(flight.configs[index].layer, 2);
        let shared = &flight.effect.geometry[index].0;
        let initial = mesh.vertices_at(0.0).unwrap();
        assert_eq!(initial, mesh.vertices_at(mesh.animation.duration).unwrap());
        assert_ne!(
            mesh.vertices_at(0.15).unwrap(),
            mesh.vertices_at(0.36).unwrap()
        );

        let spawn = |source: &BoneSpiritSource, key: u32| {
            let config =
                missile_instance_config(key, u64::from(key), source.flight.range_frames);
            EffectInstance::new(flight.program.clone(), config).unwrap()
        };
        let mut a = spawn(&hero, 193);
        let mut b = spawn(&knight, 329);
        let mut vertex_frames = [Vec::new(), Vec::new()];
        let dt = 1.0 / 60.0;
        let lead = 15;
        let step = |inst: &mut EffectInstance, source: &BoneSpiritSource, yaw: f32| {
            let [x, z] = [yaw.sin(), yaw.cos()];
            let direction = [x, 0.0, z];
            let speed = source.flight.speed_world_per_s;
            let t = inst.scene_time();
            inst.set_owner_velocity(direction.map(|v| v * speed));
            let position = [x * speed * t, source.flight.offset[1], z * speed * t];
            inst.set_owner_pose(
                position,
                crate::map_particles::diablo::heading_quat(direction),
            );
            inst.tick_frame(dt).unwrap();
            let frames = flight.frames(inst).unwrap();
            for (record, frame) in frames.iter().enumerate() {
                if !mesh.records.contains(&record) {
                    assert!(!frame.side.contains_key(OBJFX_SIDE));
                }
            }
            let frame = &frames[index];
            let vertices = objfx_vb(frame, shared);
            if vertices.is_some() {
                let particle = inst.pools[mesh.layer]
                    .particles
                    .iter()
                    .find(|p| !p.is_dead())
                    .unwrap();
                assert!(particle.init_scene_time > 0.0);
                assert_eq!(
                    &*frame.side[OBJFX_SIDE],
                    &mesh.vertices_at(inst.scene_time() - particle.init_scene_time)
                        .unwrap()[..]
                );
            }
            (vertices, frames.iter().filter(|f| enabled(f)).count())
        };
        for tick in 0..105 {
            vertex_frames[0].push(step(&mut a, &hero, 0.0).0);
            if tick >= lead {
                vertex_frames[1].push(step(&mut b, &knight, 1.3).0);
            }
        }
        for (source, frames) in [hero.row.id, knight.row.id].into_iter().zip(&vertex_frames) {
            let active: Vec<_> = frames.iter().filter_map(Option::as_ref).collect();
            assert!(
                active.len() > 72,
                "missile {source}: animated mesh did not survive two loops"
            );
            assert!(
                active.windows(2).any(|w| w[0] != w[1]),
                "missile {source}: vertices never animate"
            );
            assert!(active.iter().all(|v| v.len() == shared.len()));
            for posed in &active {
                assert!(
                    posed
                        .chunks_exact(76)
                        .zip(shared.chunks_exact(76))
                        .all(|(a, b)| a[12..16] == b[12..16] && a[28..] == b[28..])
                );
            }
            println!(
                "Bone Spirit {source}: {} active animated frames at independent launch time",
                active.len()
            );
        }
        let same_app_tick = lead + 18;
        assert_ne!(
            vertex_frames[0][same_app_tick],
            vertex_frames[1][same_app_tick - lead]
        );
        assert_eq!(vertex_frames[0][18], vertex_frames[1][18]);
        for (mut inst, source, yaw) in [(a, &hero, 0.0), (b, &knight, 1.3)] {
            inst.stop_effect();
            let last = (1..=180)
                .find(|_| step(&mut inst, source, yaw).1 == 0)
                .expect("the original flight must stop drawing after soft stop");
            assert!(step(&mut inst, source, yaw).0.is_none());
            // The cast host retires the stopped effect when no records draw.
            // The private model table goes away with its owning EffectInstance.
            println!(
                "Bone Spirit {}: flight retired {last} ticks after stop ({} model IDs still owned at removal)",
                source.row.id,
                inst.models().live.len()
            );
        }

        let config = missile_instance_config(327, 327, hero.impact.range_frames);
        let mut child = EffectInstance::new(impact.program.clone(), config).unwrap();
        let mut draw_count = 0;
        for _ in 0..36 {
            child.tick_frame(dt).unwrap();
            let frames = impact.frames(&child).unwrap();
            assert!(frames.iter().all(|f| !f.side.contains_key(OBJFX_SIDE)));
            draw_count += frames.iter().filter(|f| enabled(f)).count();
        }
        assert!(
            draw_count > 0,
            "original child 327 should draw through the unchanged particle path"
        );
    }
}
