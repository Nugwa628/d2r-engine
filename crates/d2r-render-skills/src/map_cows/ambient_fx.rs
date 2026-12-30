//! Data-driven actor ambient effects: the `ObjectEffectDefinitionComponent` / `VfxDefinitionComponent` entities of a
//! loaded kind's entity definition become ambient effect specs, so a monster no longer needs a row in
//! `ACTOR_AMBIENT_FX`. The retail rows stay authoritative for their own entity paths; only the retail-only context
//! mesh override is a fixed table here.

use super::ActorAmbientFxSpec;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Retail entities whose effect programs name the default sphere and therefore bind the authored context mesh.
pub const CONTEXT_OVERRIDE_ENTITIES: [&str; 2] = ["data/hd/character/npc/tyrael2.json", "data/hd/character/npc/malachai.json"];

// Retail entities whose persistent bone-attached effects are owned by dedicated companion drivers.
pub const COMPANION_DRIVER_ENTITIES: [&str; 2] = ["data/hd/character/enemy/firegolem.json", "data/hd/character/enemy/necromage.json"];

/// One ambient effect derived from an entity definition (owned form of [`ActorAmbientFxSpec`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedAmbientFx {
    pub key: String,
    pub part_entity: String,
    pub program: String,
    pub context_model: Option<String>,
    pub context_override: bool,
    pub target_bone: Option<String>,
    pub local: [f32; 16],
}

/// Lowercase `/` path with the Tyrael variants folded onto the one entity that carries their wings.
pub fn canonical_entity_path(entity_path: &str) -> String {
    let norm = entity_path.replace('\\', "/").to_ascii_lowercase();
    match norm.as_str() {
        "data/hd/character/npc/tyrael1.json" | "data/hd/character/npc/tyrael3.json" => "data/hd/character/npc/tyrael2.json".into(),
        _ => norm,
    }
}

pub fn context_override_for(entity_path: &str) -> bool {
    let canonical = canonical_entity_path(entity_path);
    CONTEXT_OVERRIDE_ENTITIES.contains(&canonical.as_str())
}

/// The non-empty `filename` of the component of type `kind` in an entity's component list.
pub fn component_file(components: &[serde_json::Value], kind: &str) -> Option<String> {
    components
        .iter()
        .find(|c| c["type"] == kind)
        .and_then(|c| c["filename"].as_str())
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
}

fn component_target_bone(components: &[serde_json::Value]) -> Option<String> {
    components
        .iter()
        .find(|c| c["type"] == "EntityAttachmentDefinitionComponent")
        .and_then(|c| c["targetbone"].as_str())
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
}

fn component_local_transform(components: &[serde_json::Value]) -> [f32; 16] {
    let Some(t) = components.iter().find(|c| c["type"] == "TransformDefinitionComponent") else {
        return d2r_animation::identity();
    };
    let f = |k: &str, a: &str, d: f64| t[k][a].as_f64().unwrap_or(d) as f32;
    let s = [f("scale", "x", 1.), f("scale", "y", 1.), f("scale", "z", 1.)];
    let tr = d2r_animation::Transform {
        flags: 0,
        translation: [f("position", "x", 0.), f("position", "y", 0.), f("position", "z", 0.)],
        rotation: [f("orientation", "x", 0.), f("orientation", "y", 0.), f("orientation", "z", 0.), f("orientation", "w", 1.)],
        scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]],
    };
    d2r_animation::compose(&tr).unwrap_or_else(|_| d2r_animation::identity())
}

fn fnv1a64(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in s.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn sanitize_key_part(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '_' })
        .collect();
    if out.is_empty() { "unnamed".to_owned() } else { out }
}

fn slot_key(canonical: &str, entity_idx: usize, name: &str, kind: &str) -> String {
    let stem = canonical.rsplit('/').next().unwrap_or(canonical).trim_end_matches(".json");
    format!(
        "ambient-{}-{:016x}-e{entity_idx}-{}-{kind}",
        sanitize_key_part(stem),
        fnv1a64(canonical),
        sanitize_key_part(name),
    )
}

/// Every effect entity of an entity definition, in file order: an object effect (`ObjectEffectDefinitionComponent`)
/// draws the entity's own `ModelDefinitionComponent` as its context mesh; a plain `VfxDefinitionComponent` has none.
pub fn derive(entity_path: &str, entity: &[u8]) -> Result<Vec<DerivedAmbientFx>, String> {
    let bytes = entity.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(entity);
    let doc: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| format!("{entity_path}: {e}"))?;
    let canonical = canonical_entity_path(entity_path);
    let context_override = context_override_for(&canonical);
    let mut out = Vec::new();
    for (entity_idx, e) in doc["entities"].as_array().into_iter().flatten().enumerate() {
        let (Some(name), Some(components)) = (e["name"].as_str(), e["components"].as_array()) else { continue };
        let target_bone = component_target_bone(components);
        let local = component_local_transform(components);
        if let Some(program) = component_file(components, "ObjectEffectDefinitionComponent") {
            out.push(DerivedAmbientFx {
                key: slot_key(&canonical, entity_idx, name, "objfx"),
                part_entity: name.to_owned(),
                program,
                context_model: component_file(components, "ModelDefinitionComponent"),
                context_override,
                target_bone: target_bone.clone(),
                local,
            });
        }
        if let Some(program) = component_file(components, "VfxDefinitionComponent") {
            out.push(DerivedAmbientFx {
                key: slot_key(&canonical, entity_idx, name, "vfx"),
                part_entity: name.to_owned(),
                program,
                context_model: None,
                context_override,
                target_bone,
                local,
            });
        }
    }
    Ok(out)
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

// Leaked once per distinct entity path (a kind set is small and fixed for a session).
static REGISTRY: Mutex<BTreeMap<String, &'static [ActorAmbientFxSpec]>> = Mutex::new(BTreeMap::new());

/// Register the derived effects of a loaded kind entity. A retail entity (a row in `ACTOR_AMBIENT_FX`) and a path
/// registered before are left alone. Returns the number of specs now held for the path.
pub fn register_entity(entity_path: &str, entity: &[u8]) -> usize {
    let canonical = canonical_entity_path(entity_path);
    if super::ACTOR_AMBIENT_FX.iter().any(|s| s.entity_path == canonical)
        || COMPANION_DRIVER_ENTITIES.contains(&canonical.as_str())
    {
        return 0;
    }
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(held) = registry.get(&canonical) {
        return held.len();
    }
    let derived = derive(&canonical, entity).unwrap_or_else(|e| {
        println!("906 monster actor ambient fx not derived ({e})");
        Vec::new()
    });
    let entity_path: &'static str = leak(canonical.clone());
    let specs: Vec<ActorAmbientFxSpec> = derived
        .into_iter()
        .map(|d| ActorAmbientFxSpec {
            key: leak(d.key),
            entity_path,
            part_entity: leak(d.part_entity),
            program: leak(d.program),
            context_model: d.context_model.map(leak),
            context_override: d.context_override,
            target_bone: d.target_bone.map(leak),
            local: d.local,
        })
        .collect();
    let n = specs.len();
    registry.insert(canonical, Box::leak(specs.into_boxed_slice()));
    n
}

/// Registered (data-derived) ambient effects for a canonical entity path.
pub fn registered_specs(canonical_path: &str) -> Vec<&'static ActorAmbientFxSpec> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.get(canonical_path).map(|s| s.iter().collect()).unwrap_or_default()
}

/// Every registered data-derived ambient effect.
pub fn all_registered() -> Vec<&'static ActorAmbientFxSpec> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.values().flat_map(|s| s.iter()).collect()
}

/// The registered effect with unique slot key `key`, if any.
pub fn registered_for_key(key: &str) -> Option<&'static ActorAmbientFxSpec> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.values().flat_map(|s| s.iter()).find(|s| s.key == key)
}

/// The registered effect that runs `program`, if any.
pub fn registered_for_program(program: &str) -> Option<&'static ActorAmbientFxSpec> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.values().flat_map(|s| s.iter()).find(|s| s.program.eq_ignore_ascii_case(program))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_cows::{actor_ambient_specs, ACTOR_AMBIENT_FX};
    use serde_json::json;

    type Part<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);

    fn entity_json(parts: &[Part]) -> Vec<u8> {
        let entities: Vec<_> = parts
            .iter()
            .map(|(name, model, objfx, vfx)| {
                let mut comps = Vec::new();
                if let Some(m) = model {
                    comps.push(json!({"type": "ModelDefinitionComponent", "filename": m, "visibleLayers": 1}));
                }
                if let Some(o) = objfx {
                    comps.push(json!({"type": "ObjectEffectDefinitionComponent", "filename": o}));
                }
                if let Some(v) = vfx {
                    comps.push(json!({"type": "VfxDefinitionComponent", "filename": v}));
                }
                json!({"name": name, "components": comps})
            })
            .collect();
        serde_json::to_vec(&json!({"entities": entities})).unwrap()
    }

    // Retail rows rebuilt as an entity definition: a context model means an object effect, none means a plain vfx.
    fn retail_entity(path: &str) -> Vec<u8> {
        let parts: Vec<Part> = ACTOR_AMBIENT_FX
            .iter()
            .filter(|s| s.entity_path == path)
            .map(|s| match s.context_model {
                Some(m) => (s.part_entity, Some(m), Some(s.program), None),
                None => (s.part_entity, None, None, Some(s.program)),
            })
            .collect();
        entity_json(&parts)
    }

    #[test]
    fn derivation_matches_all_thirteen_retail_rows() {
        let mut paths: Vec<&str> = ACTOR_AMBIENT_FX.iter().map(|s| s.entity_path).collect();
        paths.dedup();
        let mut matched = 0;
        for path in paths {
            let derived = derive(path, &retail_entity(path)).unwrap();
            let rows: Vec<_> = ACTOR_AMBIENT_FX.iter().filter(|s| s.entity_path == path).collect();
            assert_eq!(derived.len(), rows.len(), "{path}");
            for (d, row) in derived.iter().zip(&rows) {
                assert_eq!(d.part_entity, row.part_entity, "{path}");
                assert_eq!(d.program, row.program, "{path}");
                assert_eq!(d.context_model.as_deref(), row.context_model, "{path} {}", row.key);
                assert_eq!(d.context_override, row.context_override, "{path} {}", row.key);
                matched += 1;
            }
        }
        assert_eq!(matched, 13);
        assert_eq!(matched, ACTOR_AMBIENT_FX.len());
    }

    #[test]
    fn context_override_table_is_exactly_the_retail_override_entities() {
        for row in &ACTOR_AMBIENT_FX {
            assert_eq!(context_override_for(row.entity_path), row.context_override, "{}", row.key);
        }
        assert!(context_override_for("data/hd/character/npc/tyrael3.json"));
        assert!(!context_override_for("data/hd/character/enemy/glowfungus.json"));
    }

    #[test]
    fn synthetic_mod_monster_derives_object_effects_and_vfx() {
        let model = "data/hd/character/enemy/custom/glowfungus/torso.model";
        let entity = entity_json(&[
            ("entity_root", None, None, None),
            ("entity_torso", Some(model), None, None),
            ("fungus_glow_cap", Some(model), Some("data/hd/vfx/particles/custom/glowfungus/fungus_glow_cap.particles"), None),
            ("fungus_glow_body", Some(model), Some("data/hd/vfx/particles/custom/glowfungus/fungus_glow_body.particles"), None),
            ("entity_spores", None, None, Some("data/hd/vfx/particles/custom/glowfungus/spores.particles")),
            ("entity_empty", Some(model), Some(""), Some("")),
        ]);
        let d = derive("data/hd/character/enemy/custom_glowfungus.json", &entity).unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].part_entity, "fungus_glow_cap");
        assert_eq!(d[0].program, "data/hd/vfx/particles/custom/glowfungus/fungus_glow_cap.particles");
        assert_eq!(d[0].context_model.as_deref(), Some(model));
        assert_eq!(d[1].part_entity, "fungus_glow_body");
        assert_eq!(d[1].context_model.as_deref(), Some(model));
        assert_eq!((d[2].part_entity.as_str(), d[2].context_model.as_deref()), ("entity_spores", None));
        assert!(d.iter().all(|x| !x.context_override), "a mod monster takes no retail override");
        let keys: std::collections::BTreeSet<_> = d.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(keys.len(), 3, "keys unique");
    }

    #[test]
    fn registered_mod_monster_resolves_through_actor_ambient_specs() {
        let path = "data/hd/character/enemy/Custom_Spore.JSON";
        let model = "data/hd/character/enemy/custom/spore/torso.model";
        let program = "data/hd/vfx/particles/custom/spore/spore_glow.particles";
        let mut entity = b"\xEF\xBB\xBF".to_vec();
        entity.extend(entity_json(&[("spore_glow", Some(model), Some(program), None)]));
        assert!(actor_ambient_specs(path).is_empty());
        assert_eq!(register_entity(path, &entity), 1);
        assert_eq!(register_entity(path, b"not json"), 1, "second registration is a no-op");
        let specs = actor_ambient_specs("data\\hd\\character\\enemy\\custom_spore.json");
        assert_eq!(specs.len(), 1);
        assert_eq!((specs[0].part_entity, specs[0].program, specs[0].context_model), ("spore_glow", program, Some(model)));
        assert!(!specs[0].context_override);
        assert_eq!(registered_for_program(&program.to_ascii_uppercase()).map(|s| s.key), Some(specs[0].key));
        assert!(all_registered().iter().any(|s| s.program == program));
    }

    #[test]
    fn retail_entities_are_never_registered() {
        let path = "data/hd/character/npc/tyrael3.json";
        assert_eq!(register_entity(path, &retail_entity("data/hd/character/npc/tyrael2.json")), 0);
        assert_eq!(actor_ambient_specs(path).len(), 2);
        assert!(registered_specs("data/hd/character/npc/tyrael2.json").is_empty());
    }

    #[test]
    fn invalid_entity_registers_nothing() {
        assert_eq!(register_entity("data/hd/character/enemy/broken_entity.json", b"{"), 0);
        assert!(actor_ambient_specs("data/hd/character/enemy/broken_entity.json").is_empty());
    }

    #[test]
    fn derives_bone_attachments_local_transforms_and_duplicate_programs() {
        let doc = json!({
            "entities": [
                {
                    "name": "vfx_wrist_l",
                    "components": [
                        {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/custom/wrist.particles"},
                        {"type": "EntityAttachmentDefinitionComponent", "targetbone": "L_Wrist"},
                        {"type": "TransformDefinitionComponent", "position": {"x": 0.0, "y": 1.5, "z": 0.0}}
                    ]
                },
                {
                    "name": "vfx_wrist_r",
                    "components": [
                        {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/custom/wrist.particles"},
                        {"type": "EntityAttachmentDefinitionComponent", "targetbone": "R_Wrist"}
                    ]
                }
            ]
        });
        let raw = serde_json::to_vec(&doc).unwrap();
        let d = derive("data/hd/character/enemy/custom_dual_wrist.json", &raw).unwrap();
        assert_eq!(d.len(), 2);
        assert_ne!(d[0].key, d[1].key);
        assert_eq!(d[0].program, d[1].program);
        assert_eq!(d[0].target_bone.as_deref(), Some("L_Wrist"));
        assert_eq!(d[1].target_bone.as_deref(), Some("R_Wrist"));
        assert!((d[0].local[13] - 1.5).abs() < 1e-5);
        assert_eq!(d[1].local, d2r_animation::identity());
    }

    #[test]
    fn companion_driver_entities_are_skipped_by_ambient_registry() {
        let raw = entity_json(&[("vfx_head", None, None, Some("data/hd/vfx/particles/custom/head.particles"))]);
        assert_eq!(register_entity("data/hd/character/enemy/firegolem.json", &raw), 0);
        assert_eq!(register_entity("data/hd/character/enemy/necromage.json", &raw), 0);
        assert!(actor_ambient_specs("data/hd/character/enemy/firegolem.json").is_empty());
    }

    #[test]
    fn same_stem_across_directories_and_duplicate_entity_names_get_unique_keys() {
        let enemy_raw = entity_json(&[
            ("vfx_aura", None, None, Some("data/hd/vfx/particles/custom/enemy_aura.particles")),
            ("vfx_aura", None, None, Some("data/hd/vfx/particles/custom/enemy_aura_2.particles")),
        ]);
        let npc_raw = entity_json(&[
            ("vfx_aura", None, None, Some("data/hd/vfx/particles/custom/npc_aura.particles")),
        ]);
        assert_eq!(register_entity("data/hd/character/enemy/custom_shared_stem.json", &enemy_raw), 2);
        assert_eq!(register_entity("data/hd/character/npc/custom_shared_stem.json", &npc_raw), 1);

        let enemy_specs = actor_ambient_specs("data/hd/character/enemy/custom_shared_stem.json");
        let npc_specs = actor_ambient_specs("data/hd/character/npc/custom_shared_stem.json");
        assert_eq!(enemy_specs.len(), 2);
        assert_eq!(npc_specs.len(), 1);
        let keys: std::collections::BTreeSet<&str> = [enemy_specs[0].key, enemy_specs[1].key, npc_specs[0].key].into_iter().collect();
        assert_eq!(keys.len(), 3);
        assert_eq!(registered_for_key(enemy_specs[0].key).map(|s| s.program), Some("data/hd/vfx/particles/custom/enemy_aura.particles"));
        assert_eq!(registered_for_key(enemy_specs[1].key).map(|s| s.program), Some("data/hd/vfx/particles/custom/enemy_aura_2.particles"));
        assert_eq!(registered_for_key(npc_specs[0].key).map(|s| s.program), Some("data/hd/vfx/particles/custom/npc_aura.particles"));
    }
}
