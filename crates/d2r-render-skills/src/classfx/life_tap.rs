//! The original one-shot recovery overlay on the actor healed by a combat event.
use super::ring_presentation::{self, Presentation, Row};
use super::{CasterPlan, Read, cast, int, named_overlay};
use crate::map_avatar::AvatarId;
use crate::map_particles::buff::avatar_root;
use crate::map_particles::castapi::{
    EffectMotion, EffectUnit, diabclip::clip_plan, unit_sub,
};
use crate::map_particles::cast::SubPlan;
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{HeroCurseRecipient, unit};
use std::sync::{Arc, Mutex};

const ID: u32 = super::weaken::LIFE_TAP;
static SOURCE: Mutex<Option<(CasterPlan, i32)>> = Mutex::new(None);

pub(super) fn load(
    read: Read,
    skill: &Row,
    overlays: &[Row],
    install: bool,
) -> Result<SubPlan, String> {
    let result = (|| {
        let name = skill.get("prgoverlay").filter(|name| name.as_str() == "steallife")
            .ok_or("Life Tap prgoverlay is not the installed steallife")?;
        let row = overlays.iter()
            .find(|row| row.get("overlay") == Some(name) && int(row, "*ID") == Some(151))
            .ok_or("Life Tap is missing original overlay 151")?;
        let frames = int(row, "*Frames").filter(|frames| *frames > 0)
            .ok_or("Life Tap recovery overlay frame count invalid")?;
        let overlay = named_overlay(read, name, overlays)?;
        Ok::<_, String>((overlay, frames))
    })();
    if install {
        *SOURCE.lock().unwrap_or_else(|error| error.into_inner()) = result.as_ref().ok().cloned();
    }
    let (overlay, frames) = result?;
    let mut plan = clip_plan(ID, "Life Tap recovery", &overlay.program, 0.);
    plan.range_frames = frames as f32;
    plan.entity = overlay.definition;
    plan.offset = overlay.offset;
    Ok(unit_sub(plan))
}

fn actor_pose(owner: HeroCurseRecipient) -> Option<([f32; 3], [f32; 3])> {
    let pos_facing = match owner {
        HeroCurseRecipient::Player => {
            let root = avatar_root().filter(|root| root.avatar == AvatarId::Sorceress)?;
            let (sin, cos) = root.yaw.sin_cos();
            return Some((root.at, [sin, 0., cos]));
        }
        HeroCurseRecipient::Monster(id) => unit(id).filter(|unit| unit.live())
            .map(|unit| (unit.pos, unit.facing)),
        #[cfg(feature = "map-viewer")]
        HeroCurseRecipient::Companion(id) => crate::map_cows::companions::position_facing(id),
        #[cfg(not(feature = "map-viewer"))]
        HeroCurseRecipient::Companion(_) => None,
    };
    let (at, facing) = pos_facing?;
    let (sin, cos) = facing.sin_cos();
    Some((at, [cos, 0., sin]))
}

struct FollowRecipient {
    owner: HeroCurseRecipient,
    anchor: [f32; 3],
    last: Mutex<([f32; 3], [f32; 3])>,
}

impl EffectMotion for FollowRecipient {
    fn path(&self, _age: f32) -> ([f32; 3], [f32; 3]) {
        let current = actor_pose(self.owner);
        let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(current) = current {
            *last = current;
        }
        (std::array::from_fn(|axis| last.0[axis] - self.anchor[axis]), last.1)
    }

    fn speed_at(&self, _age: f32) -> f32 {
        0.
    }

    fn warps_with_player(&self) -> bool {
        self.owner == HeroCurseRecipient::Player
    }
}

pub(super) fn present(owner: HeroCurseRecipient, at: [f32; 3]) {
    let Some((overlay, frames)) = SOURCE.lock().ok().and_then(|source| source.clone()) else { return };
    let unit = EffectUnit {
        missile: None,
        program: overlay.program,
        anchor: at,
        delay_s: 0.,
        life_s: frames as f32 / CLASSIC_HZ,
        offset: overlay.offset,
        track: None,
        missile_frames: None,
        motion: Arc::new(FollowRecipient { owner, anchor: at, last: Mutex::new((at, [0., 0., 1.])) }),
        running_for_life: true,
        hide_at_end: overlay.hard_kill_on_destroy,
        light: false,
        label: "steallife on healed actor".into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    };
    let target = match owner {
        HeroCurseRecipient::Player => None,
        HeroCurseRecipient::Monster(id) | HeroCurseRecipient::Companion(id) => Some(id),
    };
    ring_presentation::enqueue(Presentation {
        skill: ID,
        name: "Life Tap recovery",
        missile: None,
        event: "steallife",
        clock: (cast::clock(0.) * f64::from(CLASSIC_HZ)) as u64,
        target,
        units: vec![unit],
    });
}
