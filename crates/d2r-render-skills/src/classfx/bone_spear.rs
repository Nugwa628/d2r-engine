//! The original moving Bone Spear uses its ordinary table flight and contact route.
use super::{Read, cast, int, json_of, tsv_rows};
use crate::map_particles::M4;
use crate::map_particles::cast::{MissilePlan, SubPlan, SubRole};
use crate::map_particles::castapi::{
    CastSkill, EffectUnit, Fixed,
    curse_area::{AreaOwner, AreaProfile},
};
use crate::map_particles::diablo::{CLASSIC_HZ, heading_quat};
use crate::prepared::packaging::{SimulationHost, EffectSimulation};
use glam::{Mat4, Vec3};
use d2r_game::{missile_collision::MissileRow, skills::Tsv};
use d2r_particles::pvm::{
    EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, native_host::Pose,
    runtime::RuntimeError, set::root_word_policy,
};
use std::sync::{Arc, Mutex};

pub(crate) const ID: u32 = 84;
pub(crate) const PROGRAM: &str =
    "data/hd/vfx/particles/missiles/bone_spear/vfx_bone_spear.particles";
pub(crate) const CAST_MISSILE: &str = "bonecast";
pub(crate) const CAST_PROGRAM: &str =
    "data/hd/vfx/particles/missiles/bone_cast/vfx_bone_cast.particles";
const VECTOR_FIELD_LIMIT: usize = 1;
pub(super) static SKILL: BoneSpear = BoneSpear;
pub(super) struct BoneSpear;

pub(super) fn plan(read: Read) -> Result<MissilePlan, String> {
    let mut plan = cast::plan(read, ID)?;
    let skills = tsv_rows(&read(cast::SKILLS_TXT)?);
    let skill = skills
        .iter()
        .find(|row| int(row, "*Id") == Some(ID as i32))
        .ok_or("Bone Spear skill row missing")?;
    let missile_bytes = read(cast::MISSILES_TXT)?;
    let rows = Tsv::parse(&missile_bytes);
    let row = MissileRow::find(&rows, &plan.missile).ok_or("Bone Spear missile missing")?;
    if plan.program != PROGRAM
        || int(skill, "cltstfunc") != Some(19)
        || skill.get("cltmissilec").map(|s| s.trim()) != Some(CAST_MISSILE)
        || row.id != 192
        || row.skill != "Bone Spear"
        || row.name != "bonespear"
        || row.srv_do_func != 1
        || row.srv_hit_func != 0
        || row.srv_dmg_func != 0
        || row.clt_do_func != 18
        || row.clt_hit_func != 24
        || row.collide_type != 3
        || row.collide_kill
        || !row.last_collide
        || row.to_hit
        || row.vel != 24
        || row.range != 40
        || row.accel != 0
    {
        return Err(
            "Bone Spear differs from its installed straight projectile and contact route".into(),
        );
    }
    let map = json_of(read, cast::MISSILES_JSON)?;
    let missile_rows = tsv_rows(&missile_bytes);
    let bonecast =
        cast::explosion_plan(read, &map, &missile_rows, CAST_MISSILE, ID, "Bone Spear")?;
    if bonecast.program != CAST_PROGRAM {
        return Err("Bone Spear bonecast start flash differs from installed program".into());
    }
    plan.subs.push(SubPlan {
        role: SubRole::Unit,
        plan: bonecast,
    });
    Ok(plan)
}

/// Build the stationary `bonecast` (`cltstfunc 19`, `cltmissilec = bonecast`) cast-start unit
/// from the planned `SubRole::Unit` entry at the caster's origin facing `dir`.
pub(crate) fn cast_unit(plan: &MissilePlan, origin: [f32; 3], dir: [f32; 3]) -> Option<EffectUnit> {
    let sub = plan
        .subs
        .iter()
        .find(|sub| sub.role == SubRole::Unit && sub.plan.missile == CAST_MISSILE)
        .map(|sub| &sub.plan)?;
    let facing = if dir.iter().all(|v| v.is_finite()) && (dir[0] * dir[0] + dir[2] * dir[2]) > 1e-8 {
        dir
    } else {
        [0., 0., 1.]
    };
    Some(EffectUnit {
        missile: None,
        program: sub.program.clone(),
        anchor: origin,
        delay_s: 0.,
        life_s: sub.range_s(),
        offset: sub.offset,
        track: None,
        missile_frames: Some((sub.range_frames, CLASSIC_HZ)),
        motion: Arc::new(Fixed { dir: facing }),
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label: CAST_MISSILE.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: vec!["Bone Spear cltstfunc 19: installed bonecast start flash".into()],
        model_missile: false,
    })
}

impl CastSkill for BoneSpear {
    fn id(&self) -> u32 {
        ID
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed Bone Spear 84 / bonespear 192",
            "installed moving effect derivative mask 19",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        plan(read)
    }

    fn pack_host(&self, plan: &MissilePlan) -> Option<SimulationHost> {
        (plan.program == PROGRAM).then(|| SimulationHost(Arc::new(FlightCapture::new(plan))))
    }
}

pub(crate) enum FlightSource {
    Pending { config: InstanceConfig, serial: u64 },
    Live(Box<AreaOwner>),
}

impl FlightSource {
    pub(crate) fn tick(
        &mut self,
        instance: &mut EffectInstance,
        pose: Pose,
        velocity: [f32; 3],
        range_s: f32,
        scene_start: f64,
        view: &M4,
        projection: &M4,
    ) -> Result<(), RuntimeError> {
        if let Self::Pending { config, serial } = self {
            let profile = AreaProfile::load(PROGRAM).map_err(RuntimeError)?;
            let mut config = config.clone();
            config.owner_velocity = velocity;
            let (mut owner, runtime) = AreaOwner::new_projectile(
                instance.program.clone(),
                &profile,
                1,
                *serial,
                pose,
                config,
                view,
                projection,
            )?;
            owner.bind_source_vector_fields(scene_start, *serial, VECTOR_FIELD_LIMIT)?;
            *instance = runtime;
            *self = Self::Live(Box::new(owner));
        }
        let Self::Live(owner) = self else {
            unreachable!("projectile source must be mounted")
        };
        owner.stop_at(f64::from(range_s));
        owner.tick_mounted(instance, pose, view, projection)
    }
}

struct FlightCapture {
    config: InstanceConfig,
    offset: [f32; 3],
    speed: f32,
    range_s: f32,
    view: M4,
    projection: M4,
    owner: Mutex<Option<AreaOwner>>,
}

impl FlightCapture {
    fn new(plan: &MissilePlan) -> Self {
        Self {
            config: cast::missile_instance_config(
                root_word_policy(PROGRAM, 0),
                0,
                plan.range_frames,
            ),
            offset: plan.offset,
            speed: plan.speed_world_per_s,
            range_s: plan.range_s(),
            view: Mat4::look_at_rh(Vec3::new(10., 20., -35.), Vec3::ZERO, Vec3::Y).to_cols_array(),
            projection: Mat4::perspective_rh(std::f32::consts::FRAC_PI_3, 16. / 9., 0.1, 180.)
                .to_cols_array(),
            owner: Mutex::new(None),
        }
    }

    fn pose(&self, age: f32) -> Pose {
        let [x, y, z] = self.offset;
        Pose {
            t: [x, y, z + self.speed * age.min(self.range_s)],
            q: heading_quat([0., 0., 1.]),
        }
    }
}

impl EffectSimulation for FlightCapture {
    fn instance(&self, program: Arc<EffectProgram>) -> Result<EffectInstance, String> {
        let profile = AreaProfile::load(PROGRAM)?;
        let mut config = self.config.clone();
        config.owner_velocity = [0., 0., self.speed];
        let (mut owner, instance) = AreaOwner::new_projectile(
            program,
            &profile,
            1,
            1,
            self.pose(0.),
            config,
            &self.view,
            &self.projection,
        )
        .map_err(|error| error.0)?;
        owner
            .bind_source_vector_fields(0., 1, VECTOR_FIELD_LIMIT)
            .map_err(|error| error.0)?;
        *self
            .owner
            .lock()
            .map_err(|_| "Bone Spear pack owner poisoned")? = Some(owner);
        Ok(instance)
    }

    fn before_frame(&self, _instance: &mut EffectInstance, _frame: usize) {}

    fn tick_frame(&self, instance: &mut EffectInstance, frame: usize) -> Result<(), RuntimeError> {
        let mut owner = self
            .owner
            .lock()
            .map_err(|_| RuntimeError("Bone Spear pack owner poisoned".into()))?;
        let owner = owner
            .as_mut()
            .ok_or_else(|| RuntimeError("Bone Spear pack owner unavailable".into()))?;
        owner.stop_at(f64::from(self.range_s));
        owner
            .tick_mounted(
                instance,
                self.pose(frame as f32 / 60.),
                &self.view,
                &self.projection,
            )
            .map_err(|error| {
                RuntimeError(format!("Bone Spear capture at frame {frame}: {}", error.0))
            })
    }

    fn label(&self) -> String {
        "Bone Spear installed moving projectile".into()
    }

    fn reseeded(&self, root_word: u32) -> Option<SimulationHost> {
        Some(SimulationHost(Arc::new(Self {
            config: InstanceConfig {
                seed: SeedPolicy::Native { root_word },
                ..self.config.clone()
            },
            offset: self.offset,
            speed: self.speed,
            range_s: self.range_s,
            view: self.view,
            projection: self.projection,
            owner: Mutex::new(None),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_spear_cast_unit_uses_bonecast_sub_plan_at_cast_start() {
        let mut plan = cast::MissilePlan {
            skill: ID,
            skill_name: "Bone Spear".into(),
            missile: "bonespear".into(),
            entity: "bone_spear".into(),
            program: PROGRAM.into(),
            creation: cast::Creation::Single,
            vel: 24,
            subtiles_per_frame: 24. / 16.,
            speed_world_per_s: 48.,
            range_frames: 40.,
            accel: 0,
            offset: [0., 4., -3.],
            programs: Vec::new(),
            light: None,
            always_explode: false,
            explosion: Some("bonespearexplode".into()),
            track_transition: None,
            caster: None,
            caster_withheld: None,
            subs: Vec::new(),
            model_missile: false,
        };
        assert!(cast_unit(&plan, [10., 0., 20.], [1., 0., 0.]).is_none());
        let mut bonecast = plan.clone();
        bonecast.missile = CAST_MISSILE.into();
        bonecast.entity = "bone_cast".into();
        bonecast.program = CAST_PROGRAM.into();
        bonecast.vel = 0;
        bonecast.speed_world_per_s = 0.;
        bonecast.range_frames = 20.;
        bonecast.offset = [0., 3.6, 0.3];
        bonecast.explosion = None;
        plan.subs.push(SubPlan {
            role: SubRole::Unit,
            plan: bonecast,
        });
        let unit = cast_unit(&plan, [10., 0., 20.], [1., 0., 0.]).expect("bonecast start unit");
        assert_eq!(unit.program, CAST_PROGRAM);
        assert_eq!(unit.label, CAST_MISSILE);
        assert_eq!(unit.anchor, [10., 0., 20.]);
        assert_eq!(unit.offset, [0., 3.6, 0.3]);
        assert_eq!(unit.delay_s, 0.);
        assert!((unit.life_s - 0.8).abs() < 1e-6);
        assert_eq!(unit.missile_frames, Some((20., CLASSIC_HZ)));
        assert_eq!(unit.motion.path(0.4), ([0., 0., 0.], [1., 0., 0.]));
    }
}
