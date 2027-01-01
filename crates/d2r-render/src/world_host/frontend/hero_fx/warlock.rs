//! Persistent selection-screen effects. The item and its effect use the same
//! local * animated socket * actor transform. No synthetic levitation curve.
use super::super::{Slot, fe_skin_key};
use super::*;
use crate::frontend_hero::HeldItem;
use crate::prepared::packaging::{
    self,
    direct::{DirectSession, bind_direct_effect_in},
};
use d2r_animation::multiply;

#[derive(Debug)]
struct Binding {
    program: String,
    bone: String,
    local: [f32; 16],
    model: Option<String>,
}

fn bindings(def: &Value, item: Option<&HeldItem>) -> Vec<Binding> {
    let mut out = Vec::new();
    let mut next_model = 0;
    for entity in def["entities"].as_array().into_iter().flatten() {
        let Some(parts) = entity["components"].as_array() else {
            continue;
        };
        let single = |ty: &str| {
            let mut rows = parts.iter().filter(|p| p["type"] == ty);
            let row = rows.next()?;
            rows.next().is_none().then_some(row)
        };
        let (fx, bone, local, model) = if let Some(item) = item {
            // Even entities without an effect occupy slots in the held model list.
            let index = next_model;
            next_model += parts.iter().filter(|p| p["type"] == "ModelDefinitionComponent").count();
            let Some(fx) = single("ObjectEffectDefinitionComponent") else {
                continue;
            };
            if fx["isWarlockWeaponVfx"] != true {
                continue;
            }
            let Some(path) =
                single("ModelDefinitionComponent").and_then(|m| m["filename"].as_str())
            else {
                continue;
            };
            let Some(model) = item.component_view(index, path) else {
                continue;
            };
            (fx, item.socket, item.local, Some(model.to_owned()))
        } else {
            let Some(fx) = single("VfxDefinitionComponent") else {
                continue;
            };
            let Some(bone) = single("EntityAttachmentDefinitionComponent")
                .and_then(|a| a["targetbone"].as_str())
            else {
                continue;
            };
            (fx, bone, d2r_animation::identity(), None)
        };
        let Some(program) = fx["filename"]
            .as_str()
            .filter(|p| p.ends_with(".particles"))
        else {
            continue;
        };
        if !bone.is_empty() {
            out.push(Binding {
                program: program.into(),
                bone: bone.into(),
                local,
                model,
            });
        }
    }
    out
}

fn read(root: &Path, path: &str, item: Option<&HeldItem>) -> Result<Vec<Binding>, String> {
    let bytes =
        d2r_assets::gamefiles::read_under(root, path).map_err(|e| format!("{path}: {e}"))?;
    let def = serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))?;
    Ok(bindings(&def, item))
}

fn bind(root: &Path, binding: &Binding) -> Result<Arc<NativeEffect>, String> {
    let session = DirectSession::shared(root).map_err(|e| e.to_string())?;
    let spec = packaging::EffectSpec {
        key: binding.program.rsplit('/').next().unwrap().into(),
        source: binding.program.clone(),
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
        axial_quads: true,
        painted_meshes: true,
        soft_all_records: true,
        default_mesh_adapter: true,
        ribbon_slots_power_of_two: true,
        variant_seeds: 1,
        ..Default::default()
    };
    let effect = bind_direct_effect_in(
        &session,
        &spec,
        &options,
        binding.model.as_deref(),
        "frontend-warlock",
    )
    .map_err(|e| e.to_string())?;
    NativeEffect::load(root, effect)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

const WEAPON_STATE_ATTR: &str = "__a_WeaponState";
const WARLOCK_EFFECT_VALUE_ATTR: &str = "__a_WarlockEffectValue";

struct Follow {
    world: Arc<Mutex<[f32; 16]>>,
    anchor: [f32; 3],
    object: bool,
    weapon_state: Option<i32>,
    effect_value: Option<Arc<Mutex<f32>>>,
}

impl EffectMotion for Follow {
    fn path(&self, _: f32) -> ([f32; 3], [f32; 3]) {
        let w = self.world.lock().unwrap_or_else(|e| e.into_inner());
        let [x, y, z, wq] = crate::map_cows::rotation_of(&w);
        let forward = [
            2. * (x * z + wq * y),
            2. * (y * z - wq * x),
            1. - 2. * (x * x + y * y),
        ];
        (std::array::from_fn(|i| w[12 + i] - self.anchor[i]), forward)
    }
    fn speed_at(&self, _: f32) -> f32 {
        0.
    }
    fn rotation_at(&self, _: f32) -> Option<[f32; 4]> {
        Some(crate::map_cows::rotation_of(
            &self.world.lock().unwrap_or_else(|e| e.into_inner()),
        ))
    }
    fn object_context(&self) -> bool {
        self.object
    }
    fn host_int_at(&self, _: f32) -> Option<(&'static str, i32)> {
        self.weapon_state.map(|v| (WEAPON_STATE_ATTR, v))
    }
    fn host_float_at(&self, _: f32) -> Option<(&'static str, f32)> {
        self.effect_value
            .as_ref()
            .map(|v| (WARLOCK_EFFECT_VALUE_ATTR, *v.lock().unwrap_or_else(|e| e.into_inner())))
    }
}

struct Live {
    serial: u64,
    bone: usize,
    local: [f32; 16],
    world: Arc<Mutex<[f32; 16]>>,
    effect_value: Option<Arc<Mutex<f32>>>,
}

#[derive(Default)]
pub(super) struct Attachments {
    owner: Option<(usize, usize, u64)>,
    live: Vec<Live>,
    effects: BTreeMap<String, Arc<NativeEffect>>,
    pending: BTreeMap<String, Arc<crate::map_particles::ParticleEffect>>,
    // Only the non-streaming builder needs an explicit completion poll.
    awaiting_batch: bool,
}

fn visible_weapon<'a>(heroes: &FrontendHeroes, slot: &'a Slot) -> Option<&'a HeldItem> {
    if slot.class_id != 7 || slot.selected.is_some() {
        return None;
    }
    slot.items.iter().find(|item| {
        matches!(item.slot, 5 | 6)
            && super::super::is_warlock_weapon_unit(&item.unit)
            && (heroes.items.contains_key(&item.unit)
                || heroes.items.contains_key(&fe_skin_key(
                    &item.unit,
                    slot.class_id,
                    &slot.family,
                    item.slot,
                )))
    })
}

impl Attachments {
    /// Updates the live `WarlockEffectValue` host float on active hand particle attachments.
    pub(super) fn set_hand_effect_value(&self, value: f32) {
        for entry in &self.live {
            if let Some(slot) = &entry.effect_value {
                if let Ok(mut guard) = slot.lock() {
                    *guard = value;
                }
            }
        }
    }

    // These programs arrive after the initial catalogue was translated. The
    // streamer alone can simulate them and emit lights, but the GPU also needs
    // their records. Submit both attachments together, once per cached program.
    pub(super) fn prepare_gpu(&mut self, scene: &mut super::super::Scene, projection: &[f32; 16]) {
        let gpu = &mut scene.p_gpu;
        if self.awaiting_batch {
            let Some(result) = gpu.late_done() else { return };
            self.awaiting_batch = false;
            match result {
                Ok(line) => println!("Warlock selection: {line}"),
                Err(error) => eprintln!("Warlock selection GPU effects withheld: {error}"),
            }
        }
        // Leave the shared late builder to any existing cast catalogue job.
        // The regular particle update absorbs streamed records as they arrive.
        if self.pending.is_empty() || scene.castbg.is_some() || !gpu.late_idle() {
            return;
        }
        let effects = std::mem::take(&mut self.pending);
        match gpu.add_late(&scene.dev.device, &scene.dev.queue, &scene.args.root, effects, projection) {
            Ok(streaming) => self.awaiting_batch = !streaming,
            Err(error) => eprintln!("Warlock selection GPU effects withheld: {error}"),
        }
    }

    pub(super) fn frame(
        &mut self,
        heroes: &FrontendHeroes,
        stage: usize,
        s: &mut ParticleStreamer,
        root: &Path,
    ) {
        let visible = heroes.active.and_then(|(st, only)| {
            if st != stage {
                return None;
            }
            let index = only?;
            let slot = heroes.stages.get(st)?.get(index)?;
            Some((
                (st, index, slot.revision),
                slot,
                visible_weapon(heroes, slot)?,
            ))
        });
        let owner = visible.map(|v| v.0);
        let changed = owner != self.owner;
        if changed {
            for fx in &mut s.casts {
                if self.live.iter().any(|a| a.serial == fx.serial()) {
                    fx.hard_kill();
                }
            }
            self.live.clear();
            self.owner = None;
        }
        let Some((_, slot, item)) = visible else {
            return;
        };
        if !changed && self.live.is_empty() {
            return;
        }
        let (key, shared) = &heroes.looks[slot.look];
        let actor = slot.own.as_ref().unwrap_or(shared);
        let Ok(pose_key) = actor.pose_key_now() else {
            return;
        };
        let Ok(pose) = actor.set().pose_matrices_key(&pose_key) else {
            return;
        };
        let Ok(world) = actor_world(actor.set().root_rotation, actor.yaw(), actor.at()) else {
            return;
        };
        let at = |bone: usize, local: &[f32; 16]| {
            pose.world
                .get(bone)
                .map(|socket| multiply(&multiply(local, socket), &world))
        };
        if !changed {
            for a in &self.live {
                if let Some(w) = at(a.bone, &a.local) {
                    *a.world.lock().unwrap_or_else(|e| e.into_inner()) = w;
                }
            }
            return;
        }
        self.owner = owner;
        let extracted = root.join(".local/extracted");
        let entity = key.split_whitespace().next().unwrap_or_default();
        for result in [
            read(&extracted, entity, None),
            read(&extracted, &item.unit, Some(item)),
        ] {
            let list = match result {
                Ok(list) => list,
                Err(e) => {
                    eprintln!("Warlock selection effect withheld: {e}");
                    continue;
                }
            };
            for b in list {
                let Some(bone) = actor.set().bone_index(&b.bone) else {
                    eprintln!("Warlock selection effect missing bone {}", b.bone);
                    continue;
                };
                let Some(w) = at(bone, &b.local) else {
                    continue;
                };
                if let Err(e) = self.start(s, &extracted, &b, bone, w) {
                    eprintln!("Warlock selection effect {} withheld: {e}", b.program);
                }
            }
        }
    }

    fn start(
        &mut self,
        s: &mut ParticleStreamer,
        root: &Path,
        b: &Binding,
        bone: usize,
        w: [f32; 16],
    ) -> Result<(), String> {
        let effect = match self.effects.get(&b.program) {
            Some(e) => e.clone(),
            None => {
                let e = bind(root, b)?;
                let mut effects = s.catalogue.effects.clone();
                effects.insert(b.program.clone(), e.effect.clone());
                s.catalogue = Arc::new(crate::map_particles::Catalogue { effects });
                self.pending.insert(b.program.clone(), e.effect.clone());
                self.effects.insert(b.program.clone(), e.clone());
                e
            }
        };
        let world = Arc::new(Mutex::new(w));
        let anchor = [w[12], w[13], w[14]];
        let is_hand = b.model.is_none();
        let weapon_state = d2r_assets::warlock_effects::DEFAULT_WEAPON_STATE as i32;
        let effect_value = is_hand.then(|| Arc::new(Mutex::new(1.0_f32)));
        let motion = Arc::new(Follow {
            world: world.clone(),
            anchor,
            object: b.model.is_some(),
            weapon_state: Some(weapon_state),
            effect_value: effect_value.clone(),
        });
        let unit = EffectUnit {
            missile: None,
            program: b.program.clone(),
            anchor,
            motion,
            delay_s: 0.,
            life_s: f32::INFINITY,
            offset: [0.; 3],
            track: None,
            missile_frames: None,
            running_for_life: true,
            hide_at_end: true,
            light: light_on(),
            label: format!("Warlock selection {}", b.bone),
            host_ints: vec![(WEAPON_STATE_ATTR.into(), 0.0, weapon_state)],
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
        self.live.push(Live {
            serial: fx.serial(),
            bone,
            local: b.local,
            world,
            effect_value,
        });
        s.casts.push(fx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sword() -> HeldItem {
        let path = "data/hd/items/weapon/sword/falchion/falchion.model";
        HeldItem {
            slot: 5,
            socket: "R_weapon_attach",
            unit: "data/hd/items/weapon/sword/falchion.json".into(),
            models: vec![d2r_assets::actor::diagnostic_lod_path(path, 0).unwrap()],
            local: d2r_animation::identity(),
            placement: "socket",
        }
    }

    #[test]
    fn warlock_attachments_require_matching_components_on_one_entity() {
        let item = sword();
        let model = json!({"type":"ModelDefinitionComponent","filename":"data/hd/items/weapon/sword/falchion/falchion.model"});
        let fx = json!({"type":"ObjectEffectDefinitionComponent","isWarlockWeaponVfx":true,"filename":"original.particles"});
        let def = |parts: Value| json!({"entities":[{"components":parts}]});
        assert_eq!(bindings(&def(json!([model, fx])), Some(&item)).len(), 1);
        assert!(bindings(&def(json!([model, fx, fx])), Some(&item)).is_empty());
        assert!(
            bindings(
                &json!({"entities":[{"components":[model]},{"components":[fx]}]}),
                Some(&item)
            )
            .is_empty()
        );
        let mut unrelated = fx.clone();
        unrelated["isWarlockWeaponVfx"] = json!(false);
        assert!(bindings(&def(json!([model, unrelated])), Some(&item)).is_empty());
        let mut other = item.clone();
        other.models.clear();
        assert!(bindings(&def(json!([model, fx])), Some(&other)).is_empty());
    }

    #[test]
    fn warlock_levitation_uses_the_resident_view_of_its_own_component() {
        let model = |path: &str| json!({"type":"ModelDefinitionComponent","filename":path});
        let fx = json!({"type":"ObjectEffectDefinitionComponent","isWarlockWeaponVfx":true,"filename":"blade.particles"});
        let def = |path: &str| json!({"entities":[{"components":[model(path),fx]}]});
        let mut item = sword();
        for view in ["a_lod0.model", "a_lod3.model"] {
            item.models = vec![view.into()];
            let found = bindings(&def("a.model"), Some(&item));
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].model.as_deref(), Some(view));
            assert!(bindings(&def("b.model"), Some(&item)).is_empty());
            assert!(bindings(&def("a_lod2.model"), Some(&item)).is_empty());
        }
        let explicit = "a_lod2.model";
        item.models = vec![explicit.into()];
        let found = bindings(&def(explicit), Some(&item));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].model.as_deref(), Some(explicit));

        let parts = json!({"entities":[
            {"components":[model("b.model")]},
            {"components":[model(explicit),fx]}
        ]});
        item.models.insert(0, "b_lod0.model".into());
        let found = bindings(&parts, Some(&item));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].model.as_deref(), Some(explicit));
        item.models.swap(0, 1);
        assert!(bindings(&parts, Some(&item)).is_empty());
    }

    #[test]
    fn installed_warlock_dual_slot_selection_precedes_model_matching() {
        use crate::map_actor::ModelInstances;

        let root = d2r_assets::gamefiles::require().mirror();
        let mut heroes = FrontendHeroes::load(root, &[]).unwrap();
        let blade = sword();
        // Keep the installed definition fixed. The second slot has a distinct
        // skin cache key but no matching model. Neither entry needs GPU data.
        let mut other = blade.clone();
        other.slot = 6;
        other.models.clear();
        let mut slot = Slot {
            look: 0,
            at: [0.; 3],
            yaw_degrees: 0.,
            clip: String::new(),
            selected: None,
            items: vec![blade, other],
            family: "1hs".into(),
            class_id: 7,
            states: Arc::new(Value::Null),
            state_id: None,
            colors: [0xff; 11],
            own: None,
            capture_clock: Default::default(),
            revision: 0,
        };
        let resident = |item: &HeldItem| {
            fe_skin_key(&item.unit, slot.class_id, &slot.family, item.slot)
        };
        let matching = resident(&slot.items[0]);
        let unrelated = resident(&slot.items[1]);
        assert_ne!(matching, unrelated);
        assert!(visible_weapon(&heroes, &slot).is_none());
        for key in [matching, unrelated.clone()] {
            let empty = ModelInstances::from_loaded_models(Vec::new());
            assert!(heroes.items.insert(key, (empty, 0)).is_none());
        }

        let check = |heroes: &FrontendHeroes, slot: &Slot, index: usize, count: usize| {
            let picked = visible_weapon(heroes, slot).unwrap();
            assert!(std::ptr::eq(picked, &slot.items[index]));
            let bound = read(root, &picked.unit, Some(picked)).unwrap();
            assert_eq!(bound.len(), count);
            if let Some(binding) = bound.first() {
                assert_eq!(binding.model.as_ref(), picked.models.first());
                assert_eq!(binding.bone, picked.socket);
            }
        };
        check(&heroes, &slot, 0, 1);
        slot.items.swap(0, 1);
        // Current behavior: no second search when the first resident fails binding.
        check(&heroes, &slot, 0, 0);
        assert!(heroes.items.remove(&unrelated).is_some());
        check(&heroes, &slot, 1, 1);
    }

    #[test]
    fn warlock_follow_uses_current_socket_without_an_added_offset() {
        let world = Arc::new(Mutex::new(d2r_animation::identity()));
        let follow = Follow {
            world: world.clone(),
            anchor: [1., 2., 3.],
            object: true,
            weapon_state: Some(8),
            effect_value: None,
        };
        world.lock().unwrap()[12..15].copy_from_slice(&[4., 6., 8.]);
        assert_eq!(follow.path(0.).0, [3., 4., 5.]);
        assert!(follow.object_context());
        assert_eq!(follow.rotation_at(0.), Some([0., 0., 0., 1.]));
        assert_eq!(follow.host_int_at(0.), Some((WEAPON_STATE_ATTR, 8)));
        assert_eq!(follow.host_float_at(0.), None);
    }

    #[test]
    fn installed_warlock_selection_programs_bind() {
        let root = d2r_assets::gamefiles::require().mirror();
        let hand = read(root, "data/hd/character/player/warlock.json", None).unwrap();
        let mut item = sword();
        let bytes = d2r_assets::gamefiles::read_under(root, &item.unit).unwrap();
        item.models = crate::map_cows::item_models(&bytes).unwrap();
        let blade = read(root, &item.unit, Some(&item)).unwrap();
        assert_eq!(hand.len(), 1);
        assert_eq!(hand[0].bone, "R_Wrist_END");
        assert!(hand[0].program.ends_with("/vfx_warlock_hand.particles"));
        assert_eq!(blade.len(), 1);
        assert_eq!(blade[0].bone, item.socket);
        assert_eq!(blade[0].model.as_ref(), item.models.first());
        assert!(
            blade[0]
                .program
                .to_ascii_lowercase()
                .ends_with("/vfx_levitating_falchion_objectfx.particles")
        );
        for binding in hand.iter().chain(&blade) {
            let native = bind(root, binding).unwrap_or_else(|e| panic!("{}: {e}", binding.program));
            assert!(!native.effect.records.is_empty());
        }
    }

    /// Verifies that every installed weapon JSON with `isWarlockWeaponVfx: true` binds one
    /// levitate program and that `OverrideAttachmentTransformComponent` replaces (rather than
    /// multiplies) `DefaultAttachmentTransformComponent` for class 7 (falchion scale 0.97 vs
    /// scimitar slot default 0.87).
    #[test]
    fn installed_warlock_all_weapon_vfx_and_override_scale() {
        let game = d2r_assets::gamefiles::require();
        let warlock_bytes = game.read("data/hd/character/player/warlock.json").unwrap();
        let defaults = crate::weaponcast::default_transforms(&warlock_bytes).unwrap();
        let default_s5 = defaults.get(&5).expect("warlock slot 5 default transform");
        assert!((default_s5[0] - 0.87).abs() < 1e-4, "expected default scale 0.87, got {}", default_s5[0]);

        // Falchion has class-7 override 0.97 which must replace 0.87 (not multiply to 0.8439).
        let falchion_bytes = game.read("data/hd/items/weapon/sword/falchion.json").unwrap();
        let (flc_local, flc_place) = crate::frontend_hero::attachment(&defaults, &falchion_bytes, 5, 7).unwrap();
        assert_eq!(flc_place, "class override");
        let axis_len = |m: &[f32; 16], row: usize| {
            (m[row * 4] * m[row * 4] + m[row * 4 + 1] * m[row * 4 + 1] + m[row * 4 + 2] * m[row * 4 + 2]).sqrt()
        };
        for row in 0..3 {
            assert!((axis_len(&flc_local, row) - 0.97).abs() < 1e-4, "falchion axis {row} scale {}", axis_len(&flc_local, row));
        }

        // Scimitar has no class-7 override and falls back to slot default 0.87.
        let scimitar_bytes = game.read("data/hd/items/weapon/sword/scimitar.json").unwrap();
        let (scm_local, scm_place) = crate::frontend_hero::attachment(&defaults, &scimitar_bytes, 5, 7).unwrap();
        assert_eq!(scm_place, "slot default");
        for row in 0..3 {
            assert!((axis_len(&scm_local, row) - 0.87).abs() < 1e-4, "scimitar axis {row} scale {}", axis_len(&scm_local, row));
        }

        // Iterate every installed weapon JSON with isWarlockWeaponVfx: true.
        let mut vfx_weapons = 0usize;
        let mut override_weapons = 0usize;
        let weapon_jsons: Vec<String> = game
            .paths()
            .filter(|p| p.starts_with("data/hd/items/weapon/") && p.ends_with(".json"))
            .map(str::to_owned)
            .collect();
        for unit_path in &weapon_jsons {
            let bytes = game.read(unit_path).unwrap();
            let def: Value = serde_json::from_slice(&bytes).unwrap();
            let has_vfx = def["entities"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["components"].as_array())
                .flatten()
                .any(|c| c["type"] == "ObjectEffectDefinitionComponent" && c["isWarlockWeaponVfx"] == true);
            if !has_vfx {
                continue;
            }
            vfx_weapons += 1;
            let models = crate::map_cows::item_models(&bytes).unwrap_or_else(|e| panic!("{unit_path}: {e}"));
            let (local, placement) = crate::frontend_hero::attachment(&defaults, &bytes, 5, 7).unwrap();
            let override_m = crate::weaponcast::override_transform(&bytes, 7).unwrap();
            if let Some(expected) = override_m {
                override_weapons += 1;
                assert_eq!(placement, "class override", "{unit_path}");
                assert_eq!(local, expected, "{unit_path}: override must replace default");
            } else {
                assert_eq!(placement, "slot default", "{unit_path}");
                assert_eq!(local, *default_s5, "{unit_path}: must use slot default");
            }
            let item = HeldItem {
                slot: 5,
                socket: "R_weapon_attach",
                unit: unit_path.clone(),
                models,
                local,
                placement,
            };
            let bound = bindings(&def, Some(&item));
            assert_eq!(bound.len(), 1, "{unit_path}: expected 1 levitate binding, got {}", bound.len());
            assert!(
                bound[0].program.to_ascii_lowercase().contains("/levitate/"),
                "{unit_path}: unexpected program {}",
                bound[0].program
            );
        }
        println!("WARLOCK_WEAPONS total={vfx_weapons} class7_overrides={override_weapons}");
        assert!(vfx_weapons >= 140, "expected >=140 Warlock weapon VFX JSONs, got {vfx_weapons}");
        assert!(override_weapons >= 1, "expected at least falchion class-7 override");
    }

    /// CPU probe evaluating `vfx_warlock_hand.particles` over WeaponState {0, 8} x
    /// WarlockEffectValue {0.0, 0.5, 1.0} to inspect which render layers emit particles.
    #[test]
    fn installed_warlock_hand_fx_attribute_probe() {
        let game = d2r_assets::gamefiles::require();
        let path = "data/hd/vfx/particles/character/player/warlock/vfx_warlock_hand.particles";
        let bytes = game.read(path).unwrap();
        let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
        for weapon_state in [0_i32, 8_i32] {
            for effect_value in [0.0_f32, 0.5_f32, 1.0_f32] {
                let mut cfg = d2r_particles::pvm::InstanceConfig {
                    native_axes: true,
                    allow_reference_stubs: true,
                    ..Default::default()
                };
                cfg.host_ints.push((WEAPON_STATE_ATTR.into(), weapon_state));
                let mut inst = d2r_particles::pvm::EffectInstance::new(program.clone(), cfg).unwrap();
                inst.set_host_int(WEAPON_STATE_ATTR, weapon_state).unwrap();
                inst.set_host_float(WARLOCK_EFFECT_VALUE_ATTR, effect_value).unwrap();
                inst.set_effect_running(true);
                let mut max_alive: Vec<(usize, u32, usize, usize)> = program
                    .layers
                    .iter()
                    .enumerate()
                    .map(|(i, l)| (i, l.id, l.renderers.len(), 0usize))
                    .collect();
                for _ in 0..180 {
                    inst.tick_frame(1.0 / 60.0).unwrap();
                    for (i, _, _, max_n) in &mut max_alive {
                        let n = inst.alive(*i);
                        if n > *max_n {
                            *max_n = n;
                        }
                    }
                }
                let active: Vec<String> = max_alive
                    .iter()
                    .filter(|(_, _, _, n)| *n > 0)
                    .map(|(i, id, r, n)| format!("L{i}(id={id},ren={r})={n}"))
                    .collect();
                println!(
                    "WARLOCK_HAND_PROBE WeaponState={weapon_state} WarlockEffectValue={effect_value:.1} active={active:?}"
                );
            }
        }
    }
}

#[cfg(all(test, windows))]
mod fixture;
