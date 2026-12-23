//! Fresh glow drops start both the arrival burst and the persistent light pillar
//! together at the floor destination during flight. Already-settled items spawn
//! their pillar without replaying the one-shot burst.
use super::super::item_gleam::GleamOwner;
use crate::ground_actors::GroundItemActors;
use crate::map_particles::{
    Catalogue, ParticleStreamer,
    cast::{self, CastFx, Release},
    castapi::EffectUnit,
    castbg,
    native_particles::NativeEffect,
};
use crate::prepared::packaging::{
    self,
    direct::{DirectSession, bind_direct_effect_in},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const PROGRAM: &str =
    "data/hd/vfx/particles/overlays/object/horadric_light/FX_Horadric_Light.particles";
type Landing = (u64, [f32; 3]);

mod burst;

#[derive(Default)]
pub(super) struct Pillars {
    selected: BTreeSet<u64>,
    live: BTreeMap<u64, (Landing, u64)>,
    effect: Option<Arc<NativeEffect>>,
    refused: bool,
    bursts: burst::Bursts,
}

impl Pillars {
    /// Only newly dropped supplier keys accepted by the glow filter.
    pub(super) fn arriving(&mut self, keys: impl Iterator<Item = u64>) {
        self.bursts.arriving(keys);
    }

    #[cfg(test)]
    pub(super) fn burst_serial(&self, key: u64) -> Option<u64> {
        self.bursts.serial(key)
    }

    #[cfg(test)]
    pub(super) fn pillar_serial(&self, key: u64) -> Option<u64> {
        self.live.get(&key).map(|&(_, id)| id)
    }

    pub(super) fn select(&mut self, keys: impl Iterator<Item = u64>) {
        self.selected.clear();
        self.selected.extend(keys);
    }

    /// Retires all tracked pillars and arrival bursts immediately (e.g. on world/act unload).
    pub(super) fn clear(&mut self, s: &mut ParticleStreamer) {
        self.selected.clear();
        for (_, id) in self.live.values() {
            if let Some(fx) = s.casts.iter_mut().find(|fx| fx.serial() == *id && !fx.report.finished) {
                fx.hard_kill();
            }
        }
        self.live.clear();
        self.bursts.clear(s);
    }

    fn changes(
        &mut self,
        anchor: impl Fn(u64) -> Option<Landing>,
        alive: impl Fn(u64) -> bool,
    ) -> (Vec<u64>, Vec<(u64, Landing)>) {
        let mut wanted: BTreeMap<_, _> = self
            .selected
            .iter()
            .filter_map(|&k| Some((k, anchor(k)?)))
            .collect();
        let mut stop = Vec::new();
        self.live.retain(|key, (point, id)| {
            if wanted.get(key) == Some(&*point) && alive(*id) {
                wanted.remove(key);
                true
            } else {
                stop.push(*id);
                false
            }
        });
        (stop, wanted.into_iter().collect())
    }

    pub(super) fn frame(&mut self, s: &mut ParticleStreamer, actors: Option<&GroundItemActors>) {
        if self.selected.is_empty() && self.live.is_empty() && self.bursts.is_empty() {
            return;
        }
        self.selected
            .retain(|&key| actors.is_some_and(|g| g.has_ground_item(key)));
        let active: BTreeMap<_, _> = s
            .casts
            .iter()
            .enumerate()
            .filter(|(_, fx)| !fx.report.finished)
            .map(|(index, fx)| (fx.serial(), index))
            .collect();
        // Start the arrival burst and persistent light pillar together at the same floor anchor.
        // Fall back to landed_item for already-settled items whose floor point is off-screen.
        self.bursts.frame(&self.selected, s, actors, &active);
        let (stop, start) = self.changes(
            |k| actors.and_then(|g| pillar_anchor(g, k)),
            |id| active.contains_key(&id),
        );
        for id in stop {
            if let Some(&index) = active.get(&id) {
                s.casts[index].hard_kill();
            }
        }
        if self.refused {
            return;
        }
        for (key, landing) in start {
            match self.spawn(s, landing.1) {
                Ok(Some(id)) => {
                    self.live.insert(key, (landing, id));
                }
                Ok(None) => break, // its program is on its way; the next frame asks again
                Err(e) => {
                    self.refused = true;
                    eprintln!("Loot pillars withheld for this scene ({PROGRAM}): {e}");
                    break;
                }
            }
        }
    }

    fn spawn(&mut self, s: &mut ParticleStreamer, anchor: [f32; 3]) -> Result<Option<u64>, String> {
        let effect = match &self.effect {
            Some(e) => e.clone(),
            None => {
                // Overlay 182 is prepared under its exact definition path. GPU
                // records are keyed by that string, even on case-insensitive CASC.
                let listed = s.catalogue.effects.contains_key(PROGRAM);
                let e = if let Some(e) = cast::bound_now(PROGRAM) {
                    if !listed {
                        return Ok(None);
                    }
                    e
                } else if cast::effect_available(PROGRAM) || castbg::preparing().is_some() {
                    return Ok(None);
                } else if listed {
                    return Err("overlay 182 missing its prepared native effect".into());
                } else {
                    // Standalone CPU streams have no world preparation pass.
                    let e = bind()?;
                    cast::enqueue_lazy_effect(PROGRAM.into(), e.effect.clone());
                    let mut effects = s.catalogue.effects.clone();
                    effects.insert(PROGRAM.into(), e.effect.clone());
                    s.catalogue = Arc::new(Catalogue { effects });
                    e
                };
                self.effect = Some(e.clone());
                e
            }
        };
        let unit = EffectUnit {
            missile: None,
            program: PROGRAM.into(),
            anchor,
            motion: Arc::new(GleamOwner),
            delay_s: 0.,
            life_s: f32::INFINITY,
            offset: [0.; 3],
            track: None,
            missile_frames: None,
            running_for_life: true,
            hide_at_end: true,
            light: true,
            label: "Loot pillar".into(),
            host_ints: vec![],
            seed: None,
            policies: vec![],
            model_missile: false,
        };
        let release = Release {
            time: 0.,
            bone: String::new(),
            offset: [0.; 3],
        };
        let fx = CastFx::from_bound_unit(effect, unit, &release, None, 0, 1, false)
            .map_err(|e| e.to_string())?;
        let serial = fx.serial();
        s.casts.push(fx);
        Ok(Some(serial))
    }
}

fn pillar_anchor(actors: &GroundItemActors, key: u64) -> Option<Landing> {
    actors.destination_item(key).or_else(|| actors.landed_item(key))
}

fn bind() -> Result<Arc<NativeEffect>, String> {
    if d2r_assets::gamefiles::active().is_none() {
        return Err("installed game files unavailable".into());
    }
    let root = d2r_assets::gamefiles::root_or(Default::default());
    let session = DirectSession::shared(&root).map_err(|e| e.to_string())?;
    let spec = packaging::EffectSpec {
        key: "horadric_light".into(),
        source: PROGRAM.into(),
        frames: 1,
        sim: d2r_particles::pvm::InstanceConfig {
            native_axes: true,
            ..Default::default()
        },
        soft_ps: true,
        atlas_screen_aligned: false,
        lit: true,
        withhold_capsule_quads: false,
    };
    let options = packaging::PackOptions {
        soft_all_records: true,
        axial_quads: true,
        painted_meshes: true,
        default_mesh_adapter: true,
        ribbon_slots_power_of_two: true,
        variant_seeds: 1,
        ..Default::default()
    };
    let effect = bind_direct_effect_in(&session, &spec, &options, None, "loot-pillar")
        .map_err(|e| e.to_string())?;
    NativeEffect::load(&root, effect)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loot_pillar_lifecycle() {
        let mut p = Pillars::default();
        let a = (1, [12., 3., 4.]);
        let b = (2, a.1);
        let alive = |_| true;
        assert!(p.changes(|_| Some(a), alive).1.is_empty());
        p.select([7, 7, 9].into_iter());
        assert!(p.changes(|_| None, alive).1.is_empty());
        assert_eq!(p.changes(|k| (k == 7).then_some(a), alive).1, vec![(7, a)]);
        p.live.insert(7, (a, 42));
        assert_eq!(p.changes(|_| Some(a), alive), (vec![], vec![(9, a)]));
        p.select([7].into_iter());
        assert_eq!(p.changes(|_| Some(b), alive), (vec![42], vec![(7, b)]));
        p.live.insert(7, (b, 43));
        assert_eq!(p.changes(|_| None, alive), (vec![43], vec![]));
        p.live.insert(7, (b, 44));
        p.select(std::iter::empty());
        assert_eq!(p.changes(|_| Some(b), alive), (vec![44], vec![]));
    }

    // Test the draw list, not just the PVM's enabled sample word. Point lights
    // and decals can brighten the ground without putting geometry above it.
    fn surface_only(props: &BTreeMap<String, u32>) -> bool {
        props.get("GeometryLight").copied().unwrap_or(0) != 0
            || props.get("Decal").copied().unwrap_or(0) & 0xff != 0
    }

    #[test]
    fn loot_pillar_rejects_light_and_decal_only_evidence() {
        let props = |name: &str, value| BTreeMap::from([(name.to_owned(), value)]);
        assert!(surface_only(&props("GeometryLight", 1)));
        assert!(surface_only(&props("Decal", 1)));
        assert!(!surface_only(&props("Decal", 0x100)));
        assert!(!surface_only(&props("GeometryMesh", 1)));
    }

    fn inspect_binding(effect: &NativeEffect) -> Vec<bool> {
        use crate::map_particles::{
            cast, castapi::castoverlay, native_particles::renderer_properties,
        };
        use crate::world_frame::unit_overlay::{OVERLAY_ASSETS, HORADRIC_LIGHT_ID};
        let files = d2r_assets::gamefiles::require();
        let asset = OVERLAY_ASSETS
            .iter()
            .find(|row| row.id == HORADRIC_LIGHT_ID)
            .unwrap();
        let json = cast::json_of(
            &|rel| files.read(rel).map_err(|e| e.to_string()),
            asset.definition,
        )
        .unwrap();
        let (source, offset, hard_kill) =
            castoverlay::overlay_program(&json, asset.definition).unwrap();
        println!(
            "loot pillar overlay {source}, definition offset {offset:?}, hard kill {hard_kill}"
        );
        assert_eq!(source, PROGRAM, "must match the prepared overlay key exactly");
        let mut geometry = vec![false; effect.configs.len()];
        for (layer, lp) in effect.program.layers.iter().enumerate() {
            for renderer in 0..lp.renderers.len() {
                let props = renderer_properties(&effect.program, layer, renderer as u64).unwrap();
                let mut records = vec![];
                for (idx, cfg) in effect.configs.iter().enumerate() {
                    if cfg.layer == layer && cfg.renderer == renderer as u64 {
                        geometry[idx] = !surface_only(&props);
                        records.push(idx);
                        println!(
                            "loot pillar template {idx} mode {} axis {} mesh {} textures {:?}",
                            cfg.mode, cfg.axis_camera, cfg.mesh, effect.effect.textures[idx]
                        );
                    }
                }
                println!(
                    "loot pillar layer {layer} renderer {renderer} records {records:?} properties {props:?}"
                );
            }
        }
        geometry
    }

    #[test]
    #[ignore = "CPU only, requires D2R_GAME_FILES"]
    fn loot_pillar_installed_particle() {
        assert!(d2r_assets::gamefiles::init_from_env().unwrap().is_some());
        let mut s = ParticleStreamer::new(
            Arc::new(Catalogue {
                effects: BTreeMap::new(),
            }),
            BTreeMap::new(),
        )
        .unwrap();
        let mut p = Pillars::default();
        let at = [12., 3., 4.];
        let serial = p.spawn(&mut s, at).unwrap().expect("bound here, not deferred");
        p.live.insert(7, ((1, at), serial));
        let geometry = inspect_binding(p.effect.as_ref().unwrap());
        let mut per_record = vec![0usize; geometry.len()];
        let fx = &mut s.casts[0];
        let view = d2r_animation::identity();
        for tick in 0..180 {
            fx.step_at(&view, tick as f64 / 60.).unwrap();
            let parts = fx
                .draw(&s.catalogue)
                .expect("live effect missing from catalogue");
            for (inst, rows) in parts {
                assert_eq!(inst.serial, serial);
                for (idx, frame) in rows {
                    per_record[idx] += 1;
                    if per_record[idx] == 1 || tick == 60 || tick == 179 {
                        println!(
                            "loot pillar tick {tick} record {idx} bounds {:?} side {:?} live {:?}",
                            inst.world_bounds,
                            frame.side.keys().collect::<Vec<_>>(),
                            fx.probe()
                        );
                    }
                }
            }
        }
        assert_eq!(fx.probe().0, at);
        println!("loot pillar draw counts {per_record:?}");
        assert!(
            geometry
                .iter()
                .zip(&per_record)
                .any(|(&mesh_or_quad, &count)| mesh_or_quad && count > 0),
            "no non-light, non-decal draw record survived draw filtering"
        );
        assert!(!fx.report.finished);
        p.frame(&mut s, None);
        assert!(s.casts[0].report.finished);
        assert!(s.casts[0].probe().1.is_empty());
    }
}
