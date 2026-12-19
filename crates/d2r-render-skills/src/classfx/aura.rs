//! Caster visuals of table-driven auras that name no cast animation.

use super::*;
use crate::map_particles::castapi::{state::Follow, unit_sub};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::map_particles::entity_vfx::EntityVfx;

struct AuraOverlay {
    overlay: String,
    definition: String,
    vfx: EntityVfx,
}

pub(super) struct AuraPlan {
    id: u32,
    name: String,
    state: String,
    pub(super) onset: Option<String>,
    overlays: Vec<AuraOverlay>,
    missing: Vec<String>,
    concentration: Option<Concentration>,
}

pub(super) const CONCENTRATION: u32 = 113;

struct Concentration {
    damage_base: i32,
    damage_step: i32,
}

impl Concentration {
    fn read(skill: &BTreeMap<String, String>, state: &BTreeMap<String, String>) -> Result<Self, String> {
        let expected = [("charclass", "pal"), ("srvdofunc", "65"), ("aurastate", "concentration"),
            ("aurastat1", "damagepercent"), ("aurastatcalc1", "ln34")];
        if int(state, "*ID") != Some(42)
            || expected.iter().any(|&(key, value)| skill.get(key).is_none_or(|actual| actual != value))
        {
            return Err("unrecognized installed Concentration damage state".into());
        }
        Ok(Self {
            damage_base: int(skill, "Param3").ok_or("Concentration damage baseline missing")?,
            damage_step: int(skill, "Param4").ok_or("Concentration damage increment missing")?,
        })
    }

    fn damage_percent(&self, rank: i32) -> i32 {
        self.damage_base + (rank - 1) * self.damage_step
    }
}

pub(super) fn is_aura_row(row: &BTreeMap<String, String>) -> bool {
    int(row, "aura") == Some(1) && row.get("anim").is_none_or(|mode| mode.trim().is_empty())
}

impl AuraPlan {
    pub(super) fn read(read: Read, id: u32, name: &str, skill: &BTreeMap<String, String>, states: &[BTreeMap<String, String>], overlays: &[BTreeMap<String, String>]) -> Result<Self, String> {
        let state = skill.get("aurastate").map(|s| s.trim()).filter(|s| !s.is_empty()).ok_or("no aurastate")?;
        let state_row = states.iter().find(|r| r.get("state").is_some_and(|name| name.eq_ignore_ascii_case(state))).ok_or_else(|| format!("states.txt has no {state}"))?;
        let mut parts: Vec<AuraOverlay> = Vec::new();
        let mut missing = Vec::new();
        for column in ["overlay1", "overlay2", "overlay3", "overlay4"] {
            let Some(name) = state_row.get(column).map(|v| v.trim()).filter(|v| !v.is_empty()) else { continue };
            match named_overlay_programs(read, name, overlays) {
                Ok((definition, programs)) => {
                    for vfx in programs {
                        if !parts.iter().any(|p| p.vfx.program.eq_ignore_ascii_case(&vfx.program) && p.vfx.offset == vfx.offset && p.vfx.scale == vfx.scale) {
                            parts.push(AuraOverlay { overlay: name.to_owned(), definition: definition.clone(), vfx });
                        }
                    }
                }
                Err(err) => missing.push(format!("{column} {err}")),
            }
        }
        if parts.is_empty() {
            return Err(format!("state {state} has no resolved HD overlay1–4: {}", missing.join("; ")));
        }
        if let Some(name) = state_row.get("castoverlay").map(|v| v.trim()).filter(|v| !v.is_empty()) {
            let empty_resist_start = matches!(id, 100 | 105 | 110)
                && crate::map_particles::entity_vfx::load_overlay_json(read, "paladin", name)
                    .is_ok_and(|(_, def)| def["entities"].as_array().is_some_and(|entities|
                        entities.iter().all(|e| e["components"].as_array().is_some_and(Vec::is_empty))));
            if !empty_resist_start {
                missing.push(format!("start overlay {name} unverified"));
            }
        }
        let onset = skill.get("charclass").filter(|class| class.as_str() == "pal")
            .and_then(|_| state_row.get("onsound"))
            .map(|name| name.trim()).filter(|name| !name.is_empty()).map(str::to_owned);
        let concentration = (id == CONCENTRATION).then(|| Concentration::read(skill, state_row)).transpose()?;
        Ok(Self { id, name: name.to_owned(), state: state.to_owned(), onset, overlays: parts, missing, concentration })
    }

    pub(super) fn summary(&self) -> String {
        let overlays = self.overlays.iter().map(|o| format!("{} -> {}", o.overlay, o.vfx.program)).collect::<Vec<_>>().join(", ");
        let mut line = format!("aura state {} while selected: {overlays}", self.state);
        #[cfg(feature = "map-viewer")]
        let sanctuary_pulse = self.id == 119 && super::sanctuary::pulse::installed();
        #[cfg(not(feature = "map-viewer"))]
        let sanctuary_pulse = false;
        #[cfg(feature = "map-viewer")]
        let element_pulse = super::damage_aura::installed(self.id);
        #[cfg(not(feature = "map-viewer"))]
        let element_pulse = false;
        #[cfg(feature = "map-viewer")]
        let resist = super::paladin_resistance::rule(self.id).is_some();
        #[cfg(not(feature = "map-viewer"))]
        let resist = false;
        if resist {
            line.push_str("; selected elemental resistance and hard-point maximum resistance");
        } else if sanctuary_pulse {
            line.push_str("; periodic magic damage and knockback against eligible undead");
        } else if element_pulse && self.id == 102 {
            line.push_str("; periodic fire soft hits against enemies in range and caster fire damage for attacks");
        } else if element_pulse {
            line.push_str("; periodic lightning soft hits against enemies in range");
        } else if self.id == 99 && cfg!(feature = "map-viewer") {
            line.push_str("; Prayer heals eligible recipients on the periodic skill clock");
        } else if self.concentration.is_some() {
            line.push_str(". Installed caster damagepercent for weapon strikes and Blessed Hammer");
        } else {
            line.push_str(". Target and periodic gameplay unported");
        }
        if !self.missing.is_empty() {
            line.push_str(&format!("; {}", self.missing.join("; ")));
        }
        line
    }

    pub(super) fn concentration_damage(&self, rank: i32) -> i32 {
        self.concentration.as_ref().filter(|_| rank > 0).map_or(0, |state| state.damage_percent(rank))
    }

    pub(super) fn plan(&self) -> MissilePlan {
        let plan_of = |o: &AuraOverlay| {
            let mut plan = clip_plan(self.id, &self.name, &o.vfx.program, 0.0);
            plan.entity = o.definition.clone();
            plan.offset = o.vfx.offset;
            plan
        };
        let mut top = plan_of(&self.overlays[0]);
        top.subs = self.overlays.iter().skip(1).map(plan_of).map(unit_sub).collect();
        top
    }

    pub(super) fn units(&self, cast: &CastInput) -> Vec<EffectUnit> {
        let root = crate::map_particles::buff::avatar_root();
        let yaw = root.map_or_else(|| cast.facing[0].atan2(cast.facing[2]), |r| r.yaw);
        self.overlays.iter().flat_map(|o| {
            let base = EffectUnit {
                missile: None,
                program: o.vfx.program.clone(),
                anchor: cast.origin,
                delay_s: 0.0,
                life_s: f32::INFINITY, // The cast dispatcher ends the overlay when this skill leaves the right slot.
                offset: o.vfx.offset,
                track: None,
                missile_frames: None,
                motion: Arc::new(Follow::new(cast.origin, yaw, root)),
                running_for_life: true,
                hide_at_end: o.vfx.hard_kill,
                light: true,
                label: self.name.clone(),
                host_ints: Vec::new(),
                seed: None,
                policies: vec![self.summary()],
                model_missile: false,
            };
            cast::entity_units(std::slice::from_ref(&o.vfx), base, None)
        }).collect()
    }
}

// The viewer has one player skill selection. Zero is Attack and cannot be an aura.
static SELECTED: AtomicU32 = AtomicU32::new(0);

pub(super) fn select(id: Option<u32>) -> Option<u32> {
    let next = id.filter(|&id| is_aura(id) && cast::plan_ready(id)).unwrap_or(0);
    let previous = SELECTED.swap(next, Ordering::Relaxed);
    (next != 0 && next != previous).then_some(next)
}

pub(super) fn selected() -> u32 {
    SELECTED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aura_reads_a_program_from_the_second_overlay_when_the_first_is_empty() {
        let row = |entries: &[(&str, &str)]| entries.iter().map(|&(k, v)| (k.to_string(), v.to_string())).collect();
        let skill = row(&[("aura", "1"), ("anim", ""), ("aurastate", "teststate")]);
        let states = [row(&[("state", "teststate"), ("overlay1", "front"), ("overlay2", "back")])];
        let overlays = [row(&[("overlay", "front"), ("Character", "Test")]), row(&[("overlay", "back"), ("Character", "Test")])];
        let read = |path: &str| match path {
            "data/hd/overlays/test/front.json" => Ok(br#"{"entities":[]}"#.to_vec()),
            "data/hd/overlays/test/back.json" => Ok(br#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/test.particles"}]}]}"#.to_vec()),
            _ => Err(path.to_string()),
        };
        assert!(is_aura_row(&skill));
        let aura = AuraPlan::read(&read, 1, "Test Aura", &skill, &states, &overlays).unwrap();
        assert_eq!(aura.plan().program, "data/hd/vfx/test.particles");
        assert!(aura.summary().contains("overlay1"));
    }

    #[test]
    fn aura_resolves_norm_key_and_multi_vfx_overlay_and_rejects_empty_or_missing() {
        let row = |entries: &[(&str, &str)]| entries.iter().map(|&(k, v)| (k.to_string(), v.to_string())).collect();
        let skill = row(&[("aura", "1"), ("anim", ""), ("aurastate", "auramulti")]);
        let states = [
            row(&[("state", "auramulti"), ("overlay1", "aurafx2")]),
            row(&[("state", "auraempty"), ("overlay1", "empty"), ("overlay2", "missing2")]),
        ];
        let overlays = [
            row(&[("overlay", "aurafx2"), ("Character", "Test")]),
            row(&[("overlay", "empty"), ("Character", "Test")]),
            row(&[("overlay", "missing2"), ("Character", "Test")]),
        ];
        let multi = serde_json::json!({"entities": [
            {"name": "main", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/aura_multi_main.particles", "hardKillOnDestroy": false}
            ]},
            {"name": "light", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/aura_multi_light.particles", "hardKillOnDestroy": true},
                {"type": "TransformDefinitionComponent", "position": {"y": 1.5}, "scale": {"x": 1.5, "y": 1.5, "z": 1.5}}
            ]}
        ]});
        let read = |path: &str| match path {
            "data/hd/overlays/test/aurafx_2.json" => Ok(multi.to_string().into_bytes()),
            "data/hd/overlays/test/empty.json" => Ok(br#"{"entities":[]}"#.to_vec()),
            _ => Err(format!("{path} missing")),
        };
        let aura = AuraPlan::read(&read, 1, "Test Aura", &skill, &states, &overlays).unwrap();
        let plan = aura.plan();
        assert_eq!(plan.entity, "data/hd/overlays/test/aurafx_2.json");
        assert_eq!(plan.program, "data/hd/vfx/test/aura_multi_main.particles");
        assert_eq!(plan.subs.len(), 1);
        assert_eq!(plan.subs[0].plan.entity, "data/hd/overlays/test/aurafx_2.json");
        assert_eq!(plan.subs[0].plan.program, "data/hd/vfx/test/aura_multi_light.particles");
        assert_eq!(plan.subs[0].plan.offset, [0.0, 1.5, 0.0]);
        assert_eq!(crate::map_particles::castapi::state::hard_kill_of("data/hd/vfx/test/aura_multi_main.particles"), Some(false));
        assert_eq!(crate::map_particles::castapi::state::hard_kill_of("data/hd/vfx/test/aura_multi_light.particles"), Some(true));

        let cast = cast::druid_context([0.0; 3]);
        let units = aura.units(&cast);
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].program, "data/hd/vfx/test/aura_multi_main.particles");
        assert!(!units[0].hide_at_end);
        assert_eq!(units[0].motion.scale_at(0.0), 1.0);
        assert_eq!(units[1].program, "data/hd/vfx/test/aura_multi_light.particles");
        assert_eq!(units[1].offset, [0.0, 1.5, 0.0]);
        assert!(units[1].hide_at_end);
        assert_eq!(units[1].motion.scale_at(0.0), 1.5);

        let bad_skill = row(&[("aura", "1"), ("anim", ""), ("aurastate", "auraempty")]);
        let err = AuraPlan::read(&read, 2, "Empty Aura", &bad_skill, &states, &overlays).err().unwrap();
        assert!(err.contains("no program") && err.contains("missing2.json missing"), "{err}");
    }
}
