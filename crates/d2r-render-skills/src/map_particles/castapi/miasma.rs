//! Original Miasma missile programs for negotiated Warlock sessions.
//! A Bolt cast supplies a direction. A Chains cast supplies neither a live
//! attachment nor a hit. Keep the link assets separate from cast spawning.
use super::super::cast::{
    Creation, MISSILES_JSON, MISSILES_TXT, Read, SKILLS_TXT, SubPlan,
    SubRole, explosion_plan, int, json_of, tsv_rows, missile_unit_plan,
};
use d2r_game::{missile_collision::MissileRow, skills::Tsv};
use std::collections::BTreeMap;
use std::sync::OnceLock;

// Register the predicate once at native startup. Negotiation can change on
// disconnect or reconnect, so capture its result only for the current cast.
static NATIVE: OnceLock<fn() -> bool> = OnceLock::new();

pub fn register_native(warlock_negotiated: fn() -> bool) -> bool {
    NATIVE.set(warlock_negotiated).is_ok()
}

pub(crate) fn policy(skill: u32) -> Policy {
    Policy::new(skill, NATIVE.get().copied())
}

#[derive(Clone, Copy)]
pub(crate) struct Policy {
    skill: u32,
    native: bool,
}

impl Policy {
    fn new(skill: u32, negotiated: Option<fn() -> bool>) -> Self {
        Self {
            skill,
            native: crate::skill_identity::retail(skill)
                && matches!(skill, 395 | 399)
                && negotiated.is_some_and(|check| check()),
        }
    }

    /// The caster overlay is independent of any attached projectile. Even a
    /// prepared link or a changed table must not turn a cast into a link.
    pub(crate) fn caster_only(self, plan: &super::MissilePlan) -> bool {
        if !self.native {
            return false;
        }
        if self.skill == 399 {
            return plan.skill != 399
                || plan.creation != Creation::Single
                || plan.missile != "miasmachains"
                || plan.entity != "miasma_chains"
                || !plan
                    .program
                    .ends_with("/vfx_chaos_miasma_bolt_chain.particles")
                || plan.explosion.is_some();
        }
        plan.skill != self.skill
            || plan.creation != Creation::Single
            || plan.missile != "miasmabolt"
            || plan.entity != "miasma_bolt_missile"
            || !plan
                .program
                .ends_with("/vfx_chaos_miasma_bolt_missile.particles")
            || plan.explosion.is_some()
            || !plan.subs.is_empty()
    }

    pub(crate) fn server_contacts(self, missile: &str) -> bool {
        server_owns_contacts(self.native, self.skill, missile)
    }

    /// Both the straight path and the custom path must use the same lookup.
    /// No row means no predicted barrier, unit removal or RangeEnd dispatch.
    /// Do not clear the plan's missile name. Travel audio still needs its End.
    pub(crate) fn contact_row(self, table: Option<&Tsv>, missile: &str) -> Option<MissileRow> {
        if self.server_contacts(missile) {
            return None;
        }
        MissileRow::find(table?, missile)
    }
}

type Row = BTreeMap<String, String>;

/// Filter the collision row before both the wall trace and UnitFlight creation.
/// Keep the original plan, release timing, missile clock and travel sound.
pub fn server_owns_contacts(native_warlock: bool, skill: u32, missile: &str) -> bool {
    native_warlock
        && crate::skill_identity::retail(skill)
        && matches!(
            (skill, missile),
            (395, "miasmabolt") | (399, "miasmachains" | "miasmachainscloud")
        )
}

fn field<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).map(String::as_str).unwrap_or("")
}

fn check(row: &Row, fields: &[(&str, &str)]) -> Result<(), String> {
    for &(key, expected) in fields {
        if field(row, key) != expected {
            return Err(format!(
                "unsupported Miasma {key} on {} {}",
                field(row, "skill"),
                field(row, "Missile")
            ));
        }
    }
    Ok(())
}

const CLOUD_RANGE: &str =
    "par2+min(((skill('Enhanced Entropy'.lvl)>0)?(skill('Enhanced Entropy'.lvl)*par3):0),100)";

// tsv_rows trims cells but preserves the quotes around comma-bearing formulas.
// Remove only one complete pair. Each cloud still checks its own expression.
pub(super) fn cloud_range(row: &Row) -> Result<&str, String> {
    let raw = row.get("Range").ok_or("missing Miasma cloud Range")?.as_str();
    let expr = raw.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(raw);
    if expr.contains('"') {
        return Err("unsupported Miasma cloud Range quoting".into());
    }
    Ok(expr)
}

/// Catalogue entries only. Never put either program in the top-level cast slot.
/// The cloud's preparation range covers the cap, independent of any player's level.
pub struct ChainPrograms {
    pub link: SubPlan,
    pub cloud: SubPlan,
    baseline: u32,
    per_level: u32,
}

impl ChainPrograms {
    pub fn load(read: Read) -> Result<Self, String> {
        if !crate::skill_identity::retail(399) {
            return Err("skill 399 is not retail Miasma Chains".into());
        }
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let rows = tsv_rows(&read(MISSILES_TXT)?);
        let map = json_of(read, MISSILES_JSON)?;
        let skill = skills
            .iter()
            .find(|r| int(r, "*Id") == Some(399))
            .ok_or("missing skill 399")?;
        check(
            skill,
            &[
                ("skill", "Miasma Chains"),
                ("srvdofunc", "167"),
                ("srvmissilea", "miasmachainsmaker"),
            ],
        )?;
        let name = field(skill, "skill");
        let length = int(skill, "auralencalc")
            .filter(|&v| v > 0)
            .ok_or("invalid Miasma Chains length")?;
        let row = |id, missile: &str| {
            rows.iter()
                .find(|r| int(r, "*ID") == Some(id) && field(r, "Missile") == missile)
                .ok_or_else(|| format!("missing missile {id} {missile}"))
        };
        let maker = row(711, field(skill, "srvmissilea"))?;
        check(
            maker,
            &[
                ("pSrvDoFunc", "43"),
                ("Param1", "0"),
                ("Param2", "0"),
                ("Param4", "1"),
                ("SubMissile1", "miasmachains"),
            ],
        )?;
        let link = row(712, field(maker, "SubMissile1"))?;
        check(
            link,
            &[
                ("pCltDoFunc", "76"),
                ("pCltHitFunc", "65"),
                ("pSrvDoFunc", "45"),
                ("pSrvHitFunc", "41"),
                ("Range", "skill('Miasma Chains'.len)"),
                ("HitSubMissile1", "miasmachainscloudmaker"),
            ],
        )?;
        let ground = row(713, field(link, "HitSubMissile1"))?;
        check(
            ground,
            &[
                ("pSrvDoFunc", "43"),
                ("Param1", "0"),
                ("Param2", "1"),
                ("SubMissile1", "miasmachainscloud"),
            ],
        )?;
        let cloud = row(696, field(ground, "SubMissile1"))?;
        check(
            cloud,
            &[
                ("pCltDoFunc", "74"),
                ("CltCalc1", "rang"),
                ("Vel", ""),
                ("MaxVel", "0"),
            ],
        )?;
        if cloud_range(cloud)? != CLOUD_RANGE {
            return Err("unsupported Miasma Chains cloud Range".into());
        }
        let positive = |key| {
            int(cloud, key)
                .filter(|&v| v > 0)
                .map(|v| v as u32)
                .ok_or_else(|| format!("invalid Miasma Chains cloud {key}"))
        };
        let baseline = positive("Param2")?;
        let per_level = positive("Param3")?;
        let mut moving = link.clone();
        moving.insert("Range".into(), length.to_string());
        let link = missile_unit_plan(read, &map, &moving, 399, name, Creation::Single, 0)?;
        let mut cloud = explosion_plan(read, &map, &rows, field(cloud, "Missile"), 399, name)?;
        cloud.range_frames = (baseline + 100) as f32;
        let pack = |plan| SubPlan {
            role: SubRole::Unit,
            plan,
        };
        Ok(Self {
            link: pack(link),
            cloud: pack(cloud),
            baseline,
            per_level,
        })
    }

    /// Nominal source duration for an independently confirmed creation. No
    /// effective Enhanced Entropy level means the cloud duration is unknown.
    /// Elapsed frames are counted from creation, never from a later observation.
    pub fn remaining_frames(
        &self,
        missile: u16,
        elapsed: u32,
        entropy_level: Option<u32>,
    ) -> Option<u32> {
        let frames = match missile {
            712 => self.link.plan.range_frames as u32,
            696 => self.baseline + entropy_level?.saturating_mul(self.per_level).min(100),
            _ => return None,
        };
        frames.checked_sub(elapsed).filter(|&v| v > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{EffectMotion, Straight, castoverlay::OVERLAY_TXT};
    use super::*;
    use crate::map_particles::{
        cast::{
            entity_program, missile_instance_config, new_instance,
            wall_hit_missiles,
        },
        diablo::{CLASSIC_HZ, heading_quat},
    };
    use d2r_particles::pvm::EffectProgram;

    fn bindings(read: Read, program: &str, required: &[(&str, u32)]) -> EffectProgram {
        let effect = EffectProgram::bind(&read(program).unwrap()).unwrap();
        for &(name, ty) in required {
            let mut types = effect
                .layers
                .iter()
                .filter_map(|l| l.binding(name))
                .map(|b| b.native_type);
            assert_eq!(types.next(), Some(ty), "{program} {name}");
            assert!(types.all(|t| t == ty), "{program} {name}");
        }
        effect
    }

    #[test]
    fn miasma_flight_authority_is_scoped() {
        for (skill, name) in [
            (395, "miasmabolt"),
            (399, "miasmachains"),
            (399, "miasmachainscloud"),
        ] {
            assert!(server_owns_contacts(true, skill, name));
            assert!(!server_owns_contacts(false, skill, name));
        }
        for (skill, name) in [
            (395, "miasmaboltcloud"),
            (399, "miasmabolt"),
            (395, "miasmachains"),
            (36, "firebolt"),
        ] {
            assert!(!server_owns_contacts(true, skill, name));
        }
    }

    #[test]
    fn miasma_flight_negotiation_is_live_and_scoped() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ENABLED: AtomicBool = AtomicBool::new(false);
        let source: fn() -> bool = || ENABLED.load(Ordering::Relaxed);
        let current = || Policy::new(395, Some(source));
        assert!(!Policy::new(395, None).native);
        assert!(!current().native);
        ENABLED.store(true, Ordering::Relaxed);
        let cast = current();
        assert!(cast.native && Policy::new(399, Some(source)).native);
        assert!(!Policy::new(36, Some(|| panic!("unrelated cast"))).native);
        ENABLED.store(false, Ordering::Relaxed);
        assert!(!current().native);
        assert!(cast.native);
    }

    #[test]
    fn miasma_flight_installed_rows_cannot_dispatch_predicted_hits() {
        use d2r_game::missile_collision::{EndKind, hit_result};

        let game = d2r_assets::gamefiles::require();
        let table = Tsv::parse(&game.read(MISSILES_TXT).unwrap());
        let ordinary = Policy::new(395, None);
        let native = Policy::new(395, Some(|| true));
        let missile = "miasmabolt";
        let row = ordinary.contact_row(Some(&table), missile).unwrap();
        assert_eq!(row.id, 697);
        assert!(row.always_explode && row.client_col && row.collide_kill);
        assert!(!row.travel_sound.is_empty());
        // A live collision row would dispatch even at natural expiry.
        for end in [EndKind::Barrier, EndKind::Unit, EndKind::RangeEnd] {
            assert!(hit_result(&row, end).hit_sound.is_some());
            let hit = native
                .contact_row(Some(&table), missile)
                .map(|r| hit_result(&r, end));
            assert!(hit.is_none());
        }
        let chains = Policy::new(399, Some(|| true));
        for name in ["miasmachains", "miasmachainscloud"] {
            assert!(ordinary.contact_row(Some(&table), name).is_some());
            assert!(chains.contact_row(Some(&table), name).is_none());
        }
        // The independently revealed cloud and unrelated skills keep their rows.
        assert_eq!(
            native
                .contact_row(Some(&table), "miasmaboltcloud")
                .unwrap()
                .id,
            705
        );
        assert!(
            Policy::new(36, Some(|| true))
                .contact_row(Some(&table), "firebolt")
                .is_some()
        );
        assert!(ordinary.contact_row(None, missile).is_none());
    }

    #[test]
    fn miasma_flight_installed_cast_keeps_only_the_single_bolt() {
        use super::super::super::cast::plan;
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let mut bolt = plan(&read, 395).unwrap();
        let native = Policy::new(395, Some(|| true));
        assert!(!native.caster_only(&bolt));
        assert!(bolt.always_explode);
        assert_eq!(bolt.range_s(), 2.);
        assert!(plan(&read, 399).is_err());
        let programs = ChainPrograms::load(&read).unwrap();
        let chains = Policy::new(399, Some(|| true));
        assert!(!chains.caster_only(&programs.link.plan));
        assert!(chains.caster_only(&programs.cloud.plan));
        assert!(!Policy::new(399, Some(|| false)).caster_only(&programs.cloud.plan));
        // A changed source cannot send either the ring or link through Bolt.
        bolt.creation = Creation::Ring;
        assert!(native.caster_only(&bolt));
        bolt.creation = Creation::Single;
        let source = std::mem::take(&mut bolt.program);
        assert!(native.caster_only(&bolt));
        bolt.program = source;
        bolt.subs.push(programs.link);
        assert!(native.caster_only(&bolt));
        assert!(!Policy::new(395, None).caster_only(&bolt));
    }

    #[test]
    fn miasma_flight_bolt_expires_without_a_local_impact() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let map = json_of(&read, MISSILES_JSON).unwrap();
        let bolt = rows.iter().find(|r| int(r, "*ID") == Some(697)).unwrap();
        check(
            bolt,
            &[
                ("Missile", "miasmabolt"),
                ("pCltDoFunc", "1"),
                ("pSrvDoFunc", "1"),
                ("pCltHitFunc", ""),
                ("CltHitSubMissile1", "miasmaboltcloudmaker"),
            ],
        )
        .unwrap();
        assert!(wall_hit_missiles(bolt).is_empty());
        let plan = missile_unit_plan(
            &read,
            &map,
            bolt,
            395,
            "Miasma Bolt",
            Creation::Single,
            0,
        )
        .unwrap();
        assert_eq!(plan.entity, "miasma_bolt_missile");
        assert!(
            plan.program
                .ends_with("/vfx_chaos_miasma_bolt_missile.particles")
        );
        assert_eq!(plan.offset, [0., 4., 0.]);
        assert_eq!((plan.vel, plan.accel, plan.light), (20, 0, Some(7)));
        assert_eq!((plan.range_frames, plan.range_s()), (50., 2.));
        assert!(plan.explosion.is_none() && plan.subs.is_empty());
        let path = Straight {
            dir: [0., 0., 1.],
            speed: plan.speed_world_per_s,
            range_s: plan.range_s(),
        };
        assert_eq!(path.path(2.).0, [0., 0., 93.75]);
        assert_eq!(path.path(2.).0, path.path(3.).0);
        let effect = bindings(&read, &plan.program, &[("__a_Fade", 31)]);
        let cfg = missile_instance_config(1, 1, plan.range_frames);
        assert_eq!(cfg.missile_frames, Some((50., CLASSIC_HZ)));
        let effect = std::sync::Arc::new(effect);
        // Exercise both an early owner stop and the original full Range.
        for stop in [Some(60_u32), None] {
            let mut instance = new_instance(effect.clone(), cfg.clone()).unwrap();
            for frame in 0_u32..=121 {
                let elapsed = stop.map_or(frame, |end| frame.min(end)) as f32 / 60.;
                let (at, direction) = path.path(elapsed);
                instance.set_owner_pose(
                    std::array::from_fn(|i| at[i] + plan.offset[i]),
                    heading_quat(direction),
                );
                if stop == Some(frame) {
                    instance.stop_effect();
                }
                instance.tick_frame(1. / 60.).unwrap();
            }
            // is_stopped reports explicit removal only. Natural expiry is
            // driven by the missile clock on the continuing particle instance.
            assert_eq!(instance.is_stopped(), stop.is_some());
        }
    }

    #[test]
    fn miasma_flight_link_programs_and_expiry() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let programs = ChainPrograms::load(&read).unwrap();
        let link = &programs.link.plan;
        let cloud = &programs.cloud.plan;
        assert!(matches!(programs.link.role, SubRole::Unit));
        assert!(matches!(programs.cloud.role, SubRole::Unit));
        assert_eq!(
            (link.vel, link.range_s(), link.offset),
            (35, 5., [0., 4., 0.])
        );
        assert_eq!(
            (cloud.vel, cloud.range_s(), cloud.offset),
            (0, 6., [0., 1., 0.])
        );
        assert!(
            link.program
                .ends_with("/vfx_chaos_miasma_bolt_chain.particles")
        );
        assert!(
            cloud
                .program
                .ends_with("/vfx_chaos_miasma_chain_cloud.particles")
        );
        bindings(
            &read,
            &link.program,
            &[
                ("__a_Target", 33),
                ("__a_MissileSourceIsStatic", 1),
                ("__a_MonsterSize", 25),
            ],
        );
        bindings(
            &read,
            &cloud.program,
            &[
                ("__a_Target", 33),
                ("__a_MissileCurrentFrame", 31),
                ("__a_MissileFrames", 31),
            ],
        );
        let remaining = |id, elapsed, lvl| programs.remaining_frames(id, elapsed, lvl);
        assert_eq!(remaining(712, 124, None), Some(1));
        assert_eq!(remaining(712, 125, None), None);
        assert_eq!(remaining(696, 0, None), None);
        for (level, frames) in [(0, 50), (1, 55), (19, 145), (20, 150), (u32::MAX, 150)] {
            assert_eq!(remaining(696, 0, Some(level)), Some(frames));
            assert_eq!(remaining(696, frames - 1, Some(level)), Some(1));
            assert_eq!(remaining(696, frames, Some(level)), None);
            assert_eq!(remaining(696, u32::MAX, Some(level)), None);
        }
        for id in [693, 697, 698, 705, 711, 713, 736] {
            assert_eq!(remaining(id, 0, Some(1)), None);
        }
    }

    #[test]
    fn miasma_flight_cloud_range_accepts_only_one_complete_quote_pair_or_none() {
        let parse = |cell: &str| {
            let text = format!("Missile\tRange\r\nmiasmachainscloud\t{cell}\r\n");
            let rows = tsv_rows(text.as_bytes());
            cloud_range(&rows[0]).map(str::to_owned)
        };
        assert_eq!(parse(CLOUD_RANGE).unwrap(), CLOUD_RANGE);
        assert_eq!(parse(&format!("\"{CLOUD_RANGE}\"")).unwrap(), CLOUD_RANGE);
        for bad in [
            format!("\"{CLOUD_RANGE}"),
            format!("{CLOUD_RANGE}\""),
            format!("\"\"{CLOUD_RANGE}\"\""),
            CLOUD_RANGE.replace("par3", "\"par3\""),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn miasma_flight_changed_range_is_withheld() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| {
            let data = game.read(path).map_err(|e| e.to_string())?;
            if path != MISSILES_TXT {
                return Ok(data);
            }
            Ok(String::from_utf8_lossy(&data)
                .replace(CLOUD_RANGE, "par2")
                .into_bytes())
        };
        assert!(matches!(ChainPrograms::load(&read), Err(e) if e.contains("Range")));
    }

    #[test]
    fn miasma_flight_installed_branches_and_attachments() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        for id in [395, 399] {
            let s = skills.iter().find(|r| int(r, "*Id") == Some(id)).unwrap();
            let caster = crate::classfx::class_caster(&read, s, &overlays)
                .unwrap()
                .unwrap();
            assert!(
                caster
                    .program
                    .ends_with("/warlock_shadow_cast_1/ShadowCastOverlay.particles")
            );
            bindings(&read, &caster.program, &[]);
            if id == 395 {
                check(
                    s,
                    &[("cltmissile", "miasmabolt"), ("srvmissile", "miasmabolt")],
                )
                .unwrap();
            } else {
                check(
                    s,
                    &[("cltmissile", ""), ("cltmissilea", ""), ("cltdofunc", "")],
                )
                .unwrap();
            }
        }
        let rows = tsv_rows(&read(MISSILES_TXT).unwrap());
        let map = json_of(&read, MISSILES_JSON).unwrap();
        let row = |id| rows.iter().find(|r| int(r, "*ID") == Some(id)).unwrap();
        let overlay =
            crate::classfx::named_overlay(&read, field(row(712), "ProgOverlay"), &overlays)
                .unwrap();
        assert!(
            overlay
                .program
                .ends_with("/lightning/ShockhitSm_overlay.particles")
        );
        bindings(&read, &overlay.program, &[]);
        for id in [711, 713, 736] {
            let name = field(row(id), "Missile");
            assert_eq!(map[name], "null");
            assert!(entity_program(&read, &map, name, "").is_err());
        }
        for (id, entity, hard, bone) in [
            (693, "miasma_sparks", false, None),
            (705, "miasma_sparks", false, None),
            (697, "miasma_bolt_missile", false, None),
            (698, "miasma_smoke_puff", false, None),
            (712, "miasma_chains", false, Some("R_Wrist")),
            (696, "miasma_chains_cloud", true, None),
        ] {
            let m = row(id);
            assert_eq!(map[field(m, "Missile")], entity);
            assert_eq!(int(m, "ClientSend") == Some(1), matches!(id, 693 | 705));
            let def = json_of(&read, &format!("data/hd/missiles/{entity}.json")).unwrap();
            let components = def["entities"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|e| e["components"].as_array().unwrap());
            let vfx = components
                .clone()
                .find(|c| c["type"] == "VfxDefinitionComponent")
                .unwrap();
            assert_eq!(vfx["hardKillOnDestroy"], hard);
            assert_eq!(
                components.filter_map(|c| c["targetbone"].as_str()).next(),
                bone
            );
            let path = vfx["filename"].as_str().unwrap();
            if id == 698 {
                assert!(path.ends_with("/vfx_empty.particles"));
            }
            if id == 693 {
                bindings(&read, path, &[("__a_MissileRadius", 31)]);
            }
        }
        assert!(
            !map.as_object()
                .unwrap()
                .values()
                .any(|e| e == "miasma_cloud_bolt")
        );
        let unused = json_of(&read, "data/hd/missiles/miasma_cloud_bolt.json").unwrap();
        let path = unused["dependencies"]["particles"][0]["path"]
            .as_str()
            .unwrap();
        assert!(path.ends_with("/vfx_chaos_miasma_bolt_cloud_placeholder.particles"));
        bindings(&read, path, &[("__a_MissileRadius", 31)]);
    }
}
