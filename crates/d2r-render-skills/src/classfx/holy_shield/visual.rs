//! The Paladin entity's hsh shield part replaces the held shield at its posed socket.
use super::super::{Read, clip_plan};
use crate::map_actor::{ModelInstances, PlayerActor, actor_world};
use crate::map_particles::live_skull::Core;
use crate::map_particles::{
    ParticleStreamer,
    cast::{CastFx, MissilePlan},
    castapi::{EffectMotion, EffectUnit},
};
use glam::Mat4;
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) const PACK_KEY: u32 = 0x1262_0000 + super::ID;
pub(crate) const ENTITY: &str = "data/hd/character/player/paladin.json";
struct Binding {
    socket: String,
    program: String,
}
static BINDING: Mutex<Option<Arc<Binding>>> = Mutex::new(None);
static BINDING_PROBED: AtomicBool = AtomicBool::new(false);

fn resolve_binding(root: &Path) -> Option<Arc<Binding>> {
    if let Some(binding) = BINDING.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(binding);
    }
    if BINDING_PROBED.swap(true, Ordering::AcqRel) {
        return None;
    }
    let src = std::cell::RefCell::new(
        d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).ok()?,
    );
    let read = |path: &str| {
        use d2r_assets::source::AssetSource;
        src.borrow_mut()
            .read(path)
            .map(|b| b.bytes().to_vec())
            .map_err(|e| e.to_string())
    };
    let _ = plan(&read, true);
    BINDING.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) fn plan(read: Read, install: bool) -> Result<MissilePlan, String> {
    let def: Value = serde_json::from_slice(&read(ENTITY)?).map_err(|e| e.to_string())?;
    let components = def["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entity| entity["components"].as_array())
        .find(|parts| {
            parts.iter().any(|c| {
                c["type"] == "UnitPartComponent" && c["part"] == "shield" && c["variant"] == "hsh"
            })
        })
        .ok_or("Paladin hsh part missing")?;
    let component = |kind: &str| components.iter().find(|c| c["type"] == kind);
    let effect = component("VfxDefinitionComponent").ok_or("hsh VFX missing")?;
    let socket = component("EntityAttachmentDefinitionComponent")
        .and_then(|c| c["targetbone"].as_str())
        .ok_or("hsh target bone missing")?;
    if effect["hardKillOnDestroy"] != true
        || socket != "shield_attach"
        || component("ModelDefinitionComponent").is_some()
    {
        return Err("unsupported hsh part lifetime, model or attachment".into());
    }
    let program = effect["filename"]
        .as_str()
        .ok_or("hsh particle program missing")?
        .to_ascii_lowercase();
    let plan = clip_plan(PACK_KEY, "Holy Shield hsh", &program, 1.);
    if install {
        *BINDING.lock().unwrap() = Some(Arc::new(Binding {
            socket: socket.into(),
            program,
        }));
    }
    Ok(plan)
}

#[derive(Clone, Copy)]
struct Pose {
    position: [f32; 3],
    rotation: [f32; 4],
}
fn socket_pose(actor: &PlayerActor, socket: &str) -> Option<Pose> {
    let bone = actor.set().bone_index(socket)?;
    let pose = actor
        .set()
        .pose_matrices_key(&actor.pose_key_now().ok()?)
        .ok()?;
    let world = actor_world(actor.set().root_rotation, actor.yaw(), actor.at()).ok()?;
    let matrix = Mat4::from_cols_array(&d2r_animation::multiply(pose.world.get(bone)?, &world));
    let (_, rotation, position) = matrix.to_scale_rotation_translation();
    (position.is_finite() && rotation.is_finite()).then(|| Pose {
        position: position.to_array(),
        rotation: rotation.normalize().to_array(),
    })
}

struct Follow {
    anchor: [f32; 3],
    pose: Mutex<Pose>,
}
impl EffectMotion for Follow {
    fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
        let p = self.pose.lock().unwrap().position;
        (std::array::from_fn(|i| p[i] - self.anchor[i]), [0., 0., 1.])
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn rotation_at(&self, _: f32) -> Option<[f32; 4]> {
        Some(self.pose.lock().unwrap().rotation)
    }
    fn warps_with_player(&self) -> bool {
        true
    }
    fn tick_cull_safe(&self) -> bool {
        true
    }
}

struct Attached {
    serial: u64,
    follow: Arc<Follow>,
}
#[derive(Default)]
pub(crate) struct ShieldPart {
    attached: Option<Attached>,
    core: Option<Result<ShieldCore, String>>,
    pub(crate) core_world: Option<[f32; 16]>,
}

struct ShieldCore {
    renderer: Core,
    models: ModelInstances,
}

impl ShieldCore {
    fn load(root: &Path, program: &d2r_particles::pvm::EffectProgram) -> Result<Self, String> {
        let renderer = Core::find(program).map_err(|e| e.to_string())?;
        let pk = program.model();
        let model_path = pk
            .objects
            .iter()
            .find(|obj| obj.uid_is(&program.layers[renderer.layer].source_uid))
            .and_then(|layer| layer.links("Renderers").get(renderer.renderer).copied())
            .and_then(|link| pk.object(link))
            .and_then(|r| {
                r.links("Properties")
                    .into_iter()
                    .filter_map(|p| pk.object(p))
                    .find(|p| p.string("PropertyName") == "General.Mesh")
            })
            .map(|p| p.string("PropertyValueStr").to_lowercase())
            .ok_or("Holy Shield Standard renderer lacks its source model")?;
        let path =
            d2r_assets::actor::diagnostic_lod_path(&model_path, 0).map_err(|e| e.to_string())?;
        let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted"))
            .map_err(|e| e.to_string())?;
        let mut models = ModelInstances::load(&mut src, &[&path]).map_err(|e| e.to_string())?;
        let materials = models
            .apply_material_blocks(&mut src)
            .map_err(|e| e.to_string())?;
        println!("906 Holy Shield original Standard model {path}, materials {materials:?}");
        Ok(Self { renderer, models })
    }
}

impl ShieldPart {
    pub(crate) fn core_pose(
        &mut self,
        stream: &mut ParticleStreamer,
        root: &Path,
        view: &[f32; 16],
        now: f64,
    ) {
        self.core_world = None;
        let Some(owner) = &self.attached else { return };
        let Some(fx) = stream
            .casts
            .iter_mut()
            .find(|fx| fx.serial() == owner.serial)
        else {
            return;
        };
        // Step this equipment instance on the same cast clock before the Standard stage.
        // The later particle select sees the already completed ticks.
        if fx.step_for_standard_stage(view, now).is_err() {
            return;
        }
        let Some((_, effect, instance, world)) = fx.light_input() else {
            return;
        };
        let core = self.core.get_or_insert_with(|| {
            let loaded = ShieldCore::load(root, &effect.program);
            if let Err(e) = &loaded {
                println!("906 Holy Shield Standard core WITHHELD ({e})");
            }
            loaded
        });
        let Ok(core) = core else { return };
        let row = core.renderer.row(instance);
        if row.enabled {
            let local = Mat4::from_scale_rotation_translation(
                row.scale.into(),
                glam::Quat::from_array(row.rot),
                row.pos.into(),
            );
            self.core_world = Some(d2r_animation::multiply(&local.to_cols_array(), &world));
        }
    }

    pub(crate) fn core_models(&mut self) -> Option<(&mut ModelInstances, [f32; 16])> {
        Some((
            &mut self.core.as_mut()?.as_mut().ok()?.models,
            self.core_world?,
        ))
    }
    pub(crate) fn record_core(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.core_world.is_some()
            && let Some(Ok(core)) = &self.core
        {
            core.models.record(pass);
        }
    }
    #[cfg(test)]
    pub(crate) fn pose(&self) -> Option<([f32; 3], [f32; 4])> {
        let pose = *self.attached.as_ref()?.follow.pose.lock().unwrap();
        Some((pose.position, pose.rotation))
    }
    pub(crate) fn is_attached(&self) -> bool {
        self.attached.is_some()
    }
    pub(crate) fn replaces(&self, code: &str) -> bool {
        self.attached.is_some() && code == "buc"
    }

    pub(crate) fn update(
        &mut self,
        actor: Option<&PlayerActor>,
        stream: &mut ParticleStreamer,
        root: &Path,
    ) {
        let active = super::current().is_some();
        self.update_for(active, actor, stream, root);
    }

    /// Update the `hsh` Holy Shield VFX and luminous replacement core for either the local viewer
    /// avatar (`super::current().is_some()`) or any connected Paladin with confirmed state 101.
    pub(crate) fn update_for(
        &mut self,
        active: bool,
        actor: Option<&PlayerActor>,
        stream: &mut ParticleStreamer,
        root: &Path,
    ) {
        let binding = actor
            .filter(|_| active)
            .and_then(|_| resolve_binding(root));
        let pose = actor
            .zip(binding.as_deref())
            .and_then(|(actor, b)| socket_pose(actor, &b.socket));
        let Some((pose, binding)) = pose.zip(binding) else {
            self.core_world = None;
            if let Some(old) = self.attached.take()
                && let Some(fx) = stream
                    .casts
                    .iter_mut()
                    .find(|fx| fx.serial() == old.serial)
            {
                fx.hard_kill();
            }
            return;
        };
        if let Some(old) = &self.attached
            && stream
                .casts
                .iter()
                .any(|fx| fx.serial() == old.serial && !fx.report.finished)
        {
            *old.follow.pose.lock().unwrap_or_else(|e| e.into_inner()) = pose;
            return;
        }
        self.attached = None;
        let follow = Arc::new(Follow {
            anchor: pose.position,
            pose: Mutex::new(pose),
        });
        let unit = EffectUnit {
            missile: None,
            program: binding.program.clone(),
            anchor: pose.position,
            offset: [0.; 3],
            delay_s: 0.,
            life_s: f32::INFINITY,
            track: None,
            missile_frames: None,
            motion: follow.clone(),
            running_for_life: true,
            hide_at_end: true,
            light: true,
            label: "Holy Shield hsh".into(),
            host_ints: vec![],
            seed: None,
            policies: vec![],
            model_missile: false,
        };
        if let Ok(fx) = CastFx::equipment_fx(root, &stream.catalogue, unit) {
            self.attached = Some(Attached {
                serial: fx.serial(),
                follow,
            });
            stream.casts.push(fx);
        }
    }
}
