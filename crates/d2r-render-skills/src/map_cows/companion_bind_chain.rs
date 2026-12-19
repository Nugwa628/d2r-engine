//! The initial Bind Demon start creates a source-anchored, target-linked missile.
use crate::map_particles::castapi::{LifeEvent, EffectMotion, EffectUnit, push_life};
use d2r_game::skills::Tsv;
use serde_json::Value;
use std::sync::{Arc, Mutex, Weak};

const TARGET: &str = "__a_Target";
const FLOAT3: u32 = 33;

#[derive(Clone)]
pub(in super::super) struct ChainSource {
    missile: String,
    program: String,
    duration: f32,
    offset: [f32; 3],
    bone: String,
}

impl ChainSource {
    pub(in super::super) fn read(
        read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let missiles = Tsv::parse(&read("data/global/excel/missiles.txt")?);
        let maker = missiles
            .rows
            .iter()
            .find(|r| missiles.get(r, "Missile") == "binddemonchannelmaker")
            .ok_or("Bind Demon chain maker absent")?;
        if [("pSrvDoFunc", "43"), ("Param1", "0"), ("Param2", "0")]
            .iter()
            .any(|&(k, v)| missiles.get(maker, k) != v)
        {
            return Err("unknown Bind Demon link anchor".into());
        }
        let missile = missiles.get(maker, "SubMissile1");
        let row = missiles
            .rows
            .iter()
            .find(|r| missiles.get(r, "Missile") == missile)
            .ok_or("Bind Demon chain missile absent")?;
        if missiles.get(row, "pCltDoFunc") != "74" || missiles.get(row, "TravelSound").is_empty() {
            return Err("unknown Bind Demon link client function/audio".into());
        }
        let duration = missiles
            .get(row, "Range")
            .parse::<u32>()
            .map_err(|_| "invalid Bind Demon chain range")? as f32
            / 25.;
        let hd: Value = serde_json::from_slice(&read("data/hd/missiles/missiles.json")?)
            .map_err(|e| e.to_string())?;
        let entity = hd[missile]
            .as_str()
            .ok_or("Bind Demon HD missile missing")?;
        let def: Value = serde_json::from_slice(&read(&format!("data/hd/missiles/{entity}.json"))?)
            .map_err(|e| e.to_string())?;
        let comps = def["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["components"].as_array())
            .find(|cs| cs.iter().any(|c| c["type"] == "VfxDefinitionComponent"))
            .ok_or("Bind Demon VFX entity missing")?;
        let program = comps
            .iter()
            .find(|c| c["type"] == "VfxDefinitionComponent" && c["hardKillOnDestroy"] == false)
            .and_then(|c| c["filename"].as_str())
            .ok_or("Bind Demon particle missing")?;
        let bone = comps
            .iter()
            .find(|c| c["type"] == "EntityAttachmentDefinitionComponent")
            .and_then(|c| c["targetbone"].as_str())
            .filter(|b| !b.is_empty())
            .ok_or("Bind Demon attachment missing")?;
        let transform = comps
            .iter()
            .find(|c| c["type"] == "TransformDefinitionComponent")
            .ok_or("Bind Demon local transform missing")?;
        let position = |axis: &str| {
            transform["position"][axis]
                .as_f64()
                .map(|v| v as f32)
                .ok_or("invalid Bind Demon local position")
        };
        let offset = [position("x")?, position("y")?, position("z")?];
        if offset[0] != 0. || offset[2] != 0. {
            return Err("Bind Demon has a nonvertical emitter offset".into());
        }
        let effect =
            d2r_particles::pvm::EffectProgram::bind(&read(program)?).map_err(|e| e.to_string())?;
        let mut targets = effect
            .layers
            .iter()
            .filter_map(|l| l.binding(TARGET))
            .peekable();
        if targets.peek().is_none() || targets.any(|b| b.native_type != FLOAT3) {
            return Err("Bind Demon particle Target float3 missing".into());
        }
        Ok(Self {
            missile: missile.into(),
            program: program.into(),
            duration,
            offset,
            bone: bone.into(),
        })
    }

    /// TravelSound is a one-shot on the original linked missile. Queue only after a paid,
    /// same-handle opener. Subsequent held refreshes reuse the existing link.
    pub(in super::super) fn started(&self, source_world: [f32; 3]) -> ChainOwner {
        push_life(LifeEvent {
            skill: 382,
            missile: self.missile.clone(),
            program: self.program.clone(),
            after_cast_s: 0.,
            life_s: self.duration,
            world: source_world,
            live_end: false,
        });
        let live = self.live(source_world);
        *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(&live);
        ChainOwner(live)
    }

    fn live(&self, source_world: [f32; 3]) -> Arc<Live> {
        Arc::new(Live {
            source: self.clone(),
            anchor: source_world,
            pose: Mutex::new(LinkPose {
                source_world,
                wrist: None,
                age: 0.,
                ended: None,
                issued: false,
            }),
        })
    }
}

static CURRENT: Mutex<Weak<Live>> = Mutex::new(Weak::new());

struct LinkPose {
    source_world: [f32; 3],
    wrist: Option<[f32; 3]>,
    age: f32,
    ended: Option<f32>,
    issued: bool,
}

struct Live {
    source: ChainSource,
    anchor: [f32; 3],
    pose: Mutex<LinkPose>,
}

pub(in super::super) struct ChainOwner(Arc<Live>);

impl ChainOwner {
    pub(in super::super) fn follow(&self, source_world: [f32; 3]) {
        self.0
            .pose
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .source_world = source_world;
    }
}

impl Drop for ChainOwner {
    fn drop(&mut self) {
        let mut p = self.0.pose.lock().unwrap_or_else(|e| e.into_inner());
        p.ended = Some(p.age);
    }
}

impl EffectMotion for Live {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let mut p = self.pose.lock().unwrap_or_else(|e| e.into_inner());
        p.age = t.max(p.age);
        let at = std::array::from_fn(|i| p.source_world[i] - self.anchor[i]);
        (at, [0., 0., 1.])
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn host_float3_at(&self, _: f32) -> Option<(&'static str, [f32; 3], u32)> {
        let end = self.pose.lock().unwrap_or_else(|e| e.into_inner()).wrist?;
        Some((
            TARGET,
            std::array::from_fn(|i| end[i] - self.anchor[i]),
            FLOAT3,
        ))
    }
    fn live_range_s(&self) -> Option<f32> {
        let p = self.pose.lock().unwrap_or_else(|e| e.into_inner());
        Some(
            p.ended
                .unwrap_or(self.source.duration.max(p.age + 7. / 25.)),
        )
    }
}

impl Live {
    fn frame(self: &Arc<Self>, wrist: [f32; 3]) -> Option<EffectUnit> {
        let mut p = self.pose.lock().unwrap_or_else(|e| e.into_inner());
        if p.ended.is_some() {
            return None;
        }
        p.wrist = Some(wrist);
        if p.issued {
            return None;
        }
        p.issued = true;
        Some(EffectUnit {
            missile: None,
            program: self.source.program.clone(),
            anchor: self.anchor,
            delay_s: 0.,
            life_s: self.source.duration,
            offset: self.source.offset,
            track: None,
            missile_frames: None,
            motion: self.clone(),
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: self.source.missile.clone(),
            host_ints: vec![],
            seed: None,
            policies: vec![],
            model_missile: false,
        })
    }
}

/// The child missile follows the selected demon's dynamic position. Its HD Target follows
/// the caster's original attachment, with the caster's entity origin as the native fallback.
pub fn bind_chain_frame(
    s: &mut crate::map_particles::ParticleStreamer,
    root: &std::path::Path,
    avatars: Option<&crate::map_avatar::Avatars>,
) {
    let Some(live) = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).upgrade() else {
        return;
    };
    if live
        .pose
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .ended
        .is_some()
    {
        return;
    }
    let Some(actor) = avatars.map(|a| a.active_actor()) else {
        return;
    };
    let set = actor.set();
    let wrist = match set.bone_index(&live.source.bone) {
        Some(i) => {
            let Some(pose) = actor
                .pose_key_now()
                .ok()
                .and_then(|k| set.pose_matrices_key(&k).ok())
            else {
                return;
            };
            let Some(bone) = pose.world.get(i) else {
                return;
            };
            let Ok(world) =
                crate::map_actor::actor_world(set.root_rotation, actor.yaw(), actor.at())
            else {
                return;
            };
            let w = d2r_animation::multiply(bone, &world);
            [w[12], w[13], w[14]]
        }
        None => actor.at(),
    };
    if let Some(unit) = live.frame(wrist) {
        match crate::map_particles::cast::CastFx::equipment_fx(root, &s.catalogue, unit)
        {
            Ok(fx) => s.casts.push(fx),
            Err(e) => println!("906 Bind Demon linked missile unavailable ({e})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires installed Bind Demon missile and Warlock skeleton"]
    fn installed_bind_chain_endpoints_and_cleanup() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let source = ChainSource::read(&read).unwrap();
        assert_eq!(source.bone, "R_Wrist");
        assert_eq!(source.offset, [0., 1., 0.]);
        let bytes = read("data/hd/character/player/warlock/skeleton/warlock.skeleton").unwrap();
        let skeleton =
            d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(&bytes).unwrap())
                .unwrap();
        let wrist = skeleton.bones.iter().position(|b| b.name == source.bone);
        eprintln!(
            "installed Warlock {} index {wrist:?}, {} bones",
            source.bone,
            skeleton.bones.len()
        );
        let caster_origin = [10., 1., 12.];
        let end = wrist.map_or(caster_origin, |i| {
            let parent = skeleton.bones.iter().map(|b| b.parent).collect::<Vec<_>>();
            let inv = skeleton.bones.iter().map(|b| b.inverse).collect::<Vec<_>>();
            let local = skeleton
                .bones
                .iter()
                .map(|b| d2r_animation::compose(&b.local).unwrap())
                .collect::<Vec<_>>();
            let pose = d2r_animation::build_pose(&parent, &inv, &local).unwrap();
            let world =
                crate::map_actor::actor_world([0., 0., 0., 1.], 0.2, caster_origin).unwrap();
            let m = d2r_animation::multiply(&pose.world[i], &world);
            [m[12], m[13], m[14]]
        });
        let origin = [20., 0., 17.];
        let link = source.live(origin);
        let owner = ChainOwner(link.clone());
        let unit = link.frame(end).expect("initial unit");
        assert_eq!(unit.anchor, origin);
        assert_eq!(unit.offset, [0., 1., 0.]);
        let program =
            d2r_particles::pvm::EffectProgram::bind(&read(&unit.program).unwrap()).unwrap();
        let mut effect =
            crate::map_particles::cast::new_instance(Arc::new(program), Default::default())
                .unwrap();
        for tick in 0..12 {
            let t = tick as f32 / 60.;
            let moved = [origin[0] + t, origin[1], origin[2]];
            owner.follow(moved);
            let wrist = [end[0], end[1] + t, end[2]];
            assert!(
                link.frame(wrist).is_none(),
                "one missile over all refreshes"
            );
            let (position, _) = unit.motion.path(t);
            assert_eq!(position, [moved[0] - origin[0], 0., 0.]);
            let (key, v, ty) = unit.motion.host_float3_at(t).unwrap();
            assert_eq!((key, ty), (TARGET, FLOAT3));
            assert_eq!(v, std::array::from_fn(|i| wrist[i] - origin[i]));
            effect.set_owner_pose(
                std::array::from_fn(|i| position[i] + unit.offset[i]),
                [0., 0., 0., 1.],
            );
            effect.set_host_float3(key, v, ty).unwrap();
            effect.tick_frame(1. / 60.).unwrap();
        }
        drop(owner);
        let last = link.host_float3_at(0.);
        assert!(link.frame([999.; 3]).is_none());
        assert_eq!(link.host_float3_at(0.), last);
        assert_eq!(unit.motion.live_range_s(), Some(11. / 60.));
    }
}
