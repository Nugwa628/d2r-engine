//! srvdofunc 0 with lob 1 creation (SKILLS_CreateMissileFromOrigin): the missile flies for the frames the distance to the target point takes.
use super::{straight_units, Create, Ctx, Launch, Registry};
use crate::map_particles::cast::MissilePlan;
use crate::map_particles::castapi::{CastInput, EffectUnit};

/// Create-parameter flags of the lob path: target x / y added to the start, taken as they are, own speed, and frames from the distance.
const FLAG_REL_TARGET: u32 = 0x2;
const FLAG_OWN_VELOCITY: u32 = 0x4;
const FLAG_RAW_VELOCITY: u32 = 0x10;
const FLAG_ABS_TARGET: u32 = 0x20;
const FLAG_LOB: u32 = 0x400;

/// The target point in world sub-tiles (relative ones added to the start); `false` when the flags name no point.
fn resolve_point(flags: u32, ox: i32, oy: i32, tx: &mut i32, ty: &mut i32) -> bool {
    if flags & FLAG_REL_TARGET != 0 {
        *tx += ox;
        *ty += oy;
        return true;
    }
    flags & FLAG_ABS_TARGET != 0
}

/// The create speed: the own speed (`<< 8` unless raw) with flag 4, else `(Vel + VelLev * level / 8) << 8`; then 75 %.
fn velocity(flags: u32, own: i32, vel: i32, vel_lev: i32, level: i32) -> i32 {
    let v = if flags & FLAG_OWN_VELOCITY != 0 {
        if flags & FLAG_RAW_VELOCITY != 0 { own } else { own << 8 }
    } else {
        (vel + vel_lev * level / 8) << 8
    };
    v * 75 / 100
}

/// The unit-to-point distance in sub-tiles: the longer axis plus half the shorter.
fn distance(dx: i32, dy: i32) -> i32 {
    let (ax, ay) = (dx.abs(), dy.abs());
    (2 * ax.max(ay) + ax.min(ay)) / 2
}

/// The frames the lob branch gives a missile for a distance (0 counts as 1): `(distance << 16) / (velocity << 4)`.
fn frames(distance: i32, velocity: i32) -> u32 {
    let d = (if distance == 0 { 1 } else { distance } as u32) << 16;
    let v = (velocity as u32) << 4;
    if v == 0 { 0 } else { d / v }
}

/// The sub-tile cell of a world coordinate (2 world units per sub-tile).
fn subtile(world: f32) -> i32 {
    (world / 2.0).floor() as i32
}

/// The flight frames of `plan` from the cast origin to the cast target (at least 1, so the unit exists for one update).
pub(crate) fn lob_frames(plan: &MissilePlan, cast: &CastInput) -> Result<f32, String> {
    let (ox, oy) = (subtile(cast.origin[0]), subtile(cast.origin[2]));
    let (mut tx, mut ty) = (subtile(cast.target[0]), subtile(cast.target[2]));
    if !resolve_point(FLAG_ABS_TARGET | FLAG_LOB, ox, oy, &mut tx, &mut ty) {
        return Err("lob missile has no target point".into());
    }
    let v = velocity(FLAG_LOB, 0, plan.vel, 0, 0);
    if v == 0 {
        return Err(format!("lob missile {} has no velocity", plan.missile));
    }
    Ok(frames(distance(tx - ox, ty - oy), v).max(1) as f32)
}

/// Units of one lob launch: the straight table flight with its range set to the distance frames (entity scales ride in `effect_units`).
pub(crate) fn lob_units(plan: &MissilePlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
    let mut lob = plan.clone();
    lob.range_frames = lob_frames(plan, cast)?;
    Ok(straight_units(&lob, cast, launch))
}

pub(crate) struct LobCreate;
pub(crate) static LOB_CREATE: LobCreate = LobCreate;

impl Create for LobCreate {
    fn ids(&self) -> &'static [u32] {
        &[]
    }
    fn lob(&self) -> bool {
        true
    }
    fn plan(&self, cx: &Ctx) -> Result<MissilePlan, String> {
        super::create::single_plan(cx)
    }
    fn units(&self, plan: &MissilePlan, cast: &CastInput, launch: &Launch) -> Result<Vec<EffectUnit>, String> {
        lob_units(plan, cast, launch)
    }
}

static ENTRIES: Registry<dyn Create> = &[&LOB_CREATE];

pub(crate) fn register() -> Registry<dyn Create> {
    ENTRIES
}

#[cfg(test)]
mod tests {
    use super::super::create::fixture::{cast, files};
    use super::super::{creator_of, plan, Tables};
    use super::*;

    #[test]
    fn velocity_golden() {
        let v = velocity(0x420, 0, 24, 0, 20);
        assert_eq!(v, 4608, "(24 << 8) * 75 / 100");
        assert_eq!(velocity(0x4, 3, 24, 0, 1), (3 << 8) * 75 / 100, "flag 4: the own speed << 8");
        assert_eq!(velocity(0x14, 300, 24, 0, 1), 225, "flags 4 | 0x10: the own speed as it is");
        assert_eq!(velocity(0, 0, 10, 8, 3), ((10 + 3) << 8) * 75 / 100, "VelLev per 8 levels");
    }

    #[test]
    fn distance_golden() {
        assert!(distance(10, 0) == 10 && distance(0, -10) == 10, "straight");
        assert!(distance(10, 10) == 15 && distance(-10, 4) == 12, "longer axis plus half the shorter");
    }

    #[test]
    fn frames_golden() {
        let v = velocity(0x420, 0, 24, 0, 20);
        assert_eq!(frames(0, v), 65536 / 73728, "0 counts as 1");
        assert!(frames(14, v) == 12 && frames(15, v) == 13, "12 frames reach 14 sub-tiles");
        assert_eq!(frames(10, 0), 0, "no speed");
        assert!(frames(60, v) > 12, "a far click flies longer than the table range");
    }

    #[test]
    fn point_golden() {
        for dx in (-200..=200).step_by(5) {
            for dy in (-200..=200).step_by(5) {
                let (mut tx, mut ty) = (dx, dy);
                assert!(resolve_point(FLAG_REL_TARGET | FLAG_LOB, 5000, 3000, &mut tx, &mut ty), "relative point accepted");
                assert_eq!((tx, ty), (5000 + dx, 3000 + dy), "near and far points kept as they are");
                assert!(resolve_point(FLAG_ABS_TARGET | FLAG_LOB, 5000, 3000, &mut tx, &mut ty), "absolute point accepted");
                assert_eq!((tx, ty), (5000 + dx, 3000 + dy), "absolute points unchanged");
            }
        }
        let (mut tx, mut ty) = (42, 12);
        assert!(!resolve_point(FLAG_LOB, 5000, 3000, &mut tx, &mut ty), "missing target flags refused");
        assert!(FLAG_LOB == 0x400 && FLAG_ABS_TARGET == 0x20, "the lob and point flags");
    }

    fn read_of(files: &std::collections::BTreeMap<String, Vec<u8>>) -> impl Fn(&str) -> Result<Vec<u8>, String> + '_ {
        move |rel| files.get(rel).cloned().ok_or(format!("{rel}: missing"))
    }

    /// The plan of the fixture lob skill 902 (missile Vel 16, VelLev 8 at level 8 = 24).
    fn lob_plan() -> MissilePlan {
        plan(&read_of(&files()), 902, 8).unwrap().base
    }

    #[test]
    fn lob_rows_resolve_to_this_handler() {
        let files = files();
        let tables = Tables::read(&read_of(&files)).unwrap();
        assert!(creator_of(tables.skill(902).unwrap()).unwrap().lob());
        assert!(!creator_of(tables.skill(901).unwrap()).unwrap().lob());
        let p = lob_plan();
        assert_eq!((p.missile.as_str(), p.vel), ("genbolt", 24));
    }

    #[test]
    fn flight_frames_follow_the_distance_not_the_range() {
        let p = lob_plan();
        // v = 4608: 14 sub-tiles (28 world units along z) take 12 frames, 60 sub-tiles 53.
        assert_eq!(lob_frames(&p, &cast([0.0; 3], [0.0, 0.0, 28.0])).unwrap(), 12.0);
        assert_eq!(lob_frames(&p, &cast([0.0; 3], [0.0, 0.0, 120.0])).unwrap(), 53.0);
        // 10 x 10 sub-tiles is distance 15.
        assert_eq!(lob_frames(&p, &cast([0.0; 3], [20.0, 0.0, 20.0])).unwrap(), 13.0);
        // a click on the caster still lives one update.
        assert_eq!(lob_frames(&p, &cast([6.0, 0.0, 6.0], [6.0, 0.0, 6.0])).unwrap(), 1.0);
    }

    #[test]
    fn lob_unit_lives_the_distance_frames_at_the_table_speed() {
        let p = lob_plan();
        let c = cast([0.0; 3], [0.0, 0.0, 120.0]);
        let launch = Launch { index: 0, anchor: c.origin, dir: [0.0, 0.0, 1.0], delay_s: 0.0 };
        let units = lob_units(&p, &c, &launch).unwrap();
        assert_eq!(units.len(), 1);
        let u = &units[0];
        assert_eq!(u.missile_frames, Some((53.0, 25.0)));
        assert!((u.life_s - 53.0 / 25.0).abs() < 1e-6);
        let (pos, dir) = u.motion.path(10.0);
        assert_eq!(dir, [0.0, 0.0, 1.0]);
        assert!((pos[2] - p.speed_world_per_s * 53.0 / 25.0).abs() < 1e-3, "stops at the lob range: {pos:?}");
        assert_eq!(u.motion.speed_at(0.5), p.speed_world_per_s);
    }
}
