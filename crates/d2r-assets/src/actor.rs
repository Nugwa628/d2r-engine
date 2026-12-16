//! Exact source entity component selection; equipment/state-machine execution is separate.
use crate::{Error, Result, require};
use serde_json::Value;
#[derive(Clone, Debug)]
pub struct ModelDefinition {
    pub entity: String,
    pub name: String,
    pub part: String,
    pub variant: String,
    pub logical_filename: String,
    pub visible_layers: u32,
    /// Layers loaded besides `visible_layers` (shown later by timeline events); 0 when read.
    pub admitted_layers: u32,
}
#[derive(Clone, Debug)]
pub struct ActorDefinition {
    pub skeleton: String,
    pub state_machine: String,
    pub models: Vec<ModelDefinition>,
}
/// The actor directory of a skeleton path: `foo/skeleton/bar.skeleton` and the adjacent `foo/bar.skeleton` both give `foo`.
pub fn skeleton_parent_dir(skeleton: &str) -> Option<&str> {
    skeleton.rsplit_once("/skeleton/").or_else(|| skeleton.rsplit_once('/')).map(|(parent, _)| parent)
}
fn text(v: &Value, key: &str) -> Result<String> {
    match v.get(key) {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(Error(format!("Original actor {key} is not string"))),
    }
}
fn required_text(v: &Value, key: &str) -> Result<String> {
    let value = text(v, key)?;
    require(!value.is_empty(), "Missing original actor string")?;
    Ok(value)
}
pub fn read_actor_definition(source: &[u8], armor_variant: &str) -> Result<ActorDefinition> {
    read_selected_definition(source, &|_, variant| variant == armor_variant)
}

/// Select source variants independently for units with no shared armour variant.
pub fn read_actor_definition_parts(
    source: &[u8],
    variants: &std::collections::BTreeMap<String, String>,
) -> Result<ActorDefinition> {
    read_selected_definition(source, &|part, variant| {
        variants.get(part).is_some_and(|selected| selected == variant)
    })
}

/// As [`read_actor_definition_parts`] for an explicit per-part selection that may name no keyed
/// part variant at all (every part hidden). Models of entities without a `UnitPartComponent` stay
/// selected; `models` can be empty. The skeleton is still required.
pub fn read_actor_definition_part_selection(
    source: &[u8],
    variants: &std::collections::BTreeMap<String, String>,
) -> Result<ActorDefinition> {
    read_actor_definition_where(source, &|part, variant| {
        variants.get(part).is_some_and(|selected| selected == variant)
    })
}

/// Every model of the part variants `selects_part` accepts, several variants of one part
/// included (a resident superset of switchable parts), plus the models without a part key.
/// `models` can be empty; the skeleton is required.
pub fn read_actor_definition_where(
    source: &[u8],
    selects_part: &dyn Fn(&str, &str) -> bool,
) -> Result<ActorDefinition> {
    require(
        source.len() <= 16 * 1024 * 1024,
        "Original actor JSON byte limit",
    )?;
    let root: Value =
        serde_json::from_slice(source).map_err(|e| Error(format!("Original actor JSON: {e}")))?;
    let mut out = ActorDefinition {
        skeleton: String::new(),
        state_machine: String::new(),
        models: vec![],
    };
    let (mut saw_parts, mut selected_variant) = (false, false);
    walk(
        &root,
        selects_part,
        &mut out,
        &mut saw_parts,
        &mut selected_variant,
        0,
    )?;
    require(!out.skeleton.is_empty(), "Original entity has no supported skeleton")?;
    Ok(out)
}

fn read_selected_definition(
    source: &[u8],
    selects_part: &dyn Fn(&str, &str) -> bool,
) -> Result<ActorDefinition> {
    require(
        source.len() <= 16 * 1024 * 1024,
        "Original actor JSON byte limit",
    )?;
    let root: Value =
        serde_json::from_slice(source).map_err(|e| Error(format!("Original actor JSON: {e}")))?;
    let mut out = ActorDefinition {
        skeleton: String::new(),
        state_machine: String::new(),
        models: vec![],
    };
    let mut saw_parts = false;
    let mut selected_variant = false;
    walk(
        &root,
        selects_part,
        &mut out,
        &mut saw_parts,
        &mut selected_variant,
        0,
    )?;
    require(
        !saw_parts || selected_variant,
        "Requested original actor part variant does not exist",
    )?;
    require(
        !out.skeleton.is_empty() && !out.models.is_empty(),
        "Original entity has no supported skeleton/models",
    )?;
    Ok(out)
}
fn walk(
    v: &Value,
    selects_part: &dyn Fn(&str, &str) -> bool,
    out: &mut ActorDefinition,
    saw_parts: &mut bool,
    selected_variant: &mut bool,
    depth: u32,
) -> Result<()> {
    require(depth < 128, "Original actor tree depth limit")?;
    match v {
        Value::Object(object) => {
            let kind = text(v, "type")?;
            if kind == "SkeletonDefinitionComponent" {
                let path = text(v, "filename")?;
                require(
                    out.skeleton.is_empty() || out.skeleton == path,
                    "Multiple source skeletons require explicit actor selection",
                )?;
                out.skeleton = path;
            }
            if kind == "UnitRootComponent" {
                out.state_machine = text(v, "state_machine_filename")?;
            }
            if kind == "Entity" && v.get("components").is_some() {
                let components = v["components"]
                    .as_array()
                    .ok_or_else(|| Error("Original entity components is not array".into()))?;
                let mut part = String::new();
                let mut variant = String::new();
                for c in components {
                    if text(c, "type")? == "UnitPartComponent" {
                        part = required_text(c, "part")?;
                        variant = required_text(c, "variant")?;
                    }
                }
                let selected = !part.is_empty() && selects_part(&part, &variant);
                if !part.is_empty() {
                    *saw_parts = true;
                    if selected {
                        *selected_variant = true;
                    }
                }
                if part.is_empty() || selected {
                    for c in components {
                        if text(c, "type")? == "ModelDefinitionComponent" {
                            // Original component slots such as Overseer lhand can explicitly name
                            // no model. They contribute no geometry to the selected variant.
                            if c["filename"].as_str() == Some("") {
                                continue;
                            }
                            let mask = c.get("visibleLayers").and_then(Value::as_f64).ok_or_else(
                                || Error("Original visibleLayers missing/nonnumeric".into()),
                            )?;
                            require(
                                mask >= 0. && mask <= u32::MAX as f64 && mask == mask.floor(),
                                "Invalid original visibleLayers mask",
                            )?;
                            out.models.push(ModelDefinition {
                                entity: text(v, "name")?,
                                name: required_text(c, "name")?,
                                part: part.clone(),
                                variant: variant.clone(),
                                logical_filename: required_text(c, "filename")?,
                                visible_layers: mask as u32,
                                admitted_layers: 0,
                            });
                        }
                    }
                }
            }
            for child in object.values() {
                walk(child, selects_part, out, saw_parts, selected_variant, depth + 1)?;
            }
        }
        Value::Array(array) => {
            for child in array {
                walk(child, selects_part, out, saw_parts, selected_variant, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
/// Caller diagnostic selection, not the game's quality-dependent LOD policy.
pub fn diagnostic_lod_path(logical: &str, lod: u32) -> Result<String> {
    require(
        lod <= 4 && logical.ends_with(".model"),
        "Unsupported diagnostic LOD path",
    )?;
    Ok(format!("{}_lod{lod}.model", &logical[..logical.len() - 6]))
}
/// Resolve mesh-local bone binding names to exact skeleton indices; no numeric substitution.
pub fn bone_palette(
    mesh: &crate::model::Mesh,
    skeleton: &crate::skeleton::Skeleton,
) -> Result<Vec<u32>> {
    let names: std::collections::BTreeMap<_, _> = skeleton
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.as_str(), i as u32))
        .collect();
    mesh.bone_names
        .iter()
        .map(|name| {
            names.get(name.as_str()).copied().ok_or_else(|| {
                Error(format!(
                    "Source mesh bone absent from actor skeleton: {name}"
                ))
            })
        })
        .collect()
}

#[cfg(test)]
mod part_selection_tests {
    use super::*;

    const UNIT: &str = r#"{"type":"UnitDefinition","entities":[
        {"type":"Entity","name":"root","components":[
            {"type":"SkeletonDefinitionComponent","filename":"data/hd/x/skeleton/x.skeleton"},
            {"type":"UnitRootComponent","state_machine_filename":"data/hd/x/x.state"}]},
        {"type":"Entity","name":"torso","components":[
            {"type":"UnitPartComponent","part":"torso","variant":"lit"},
            {"type":"ModelDefinitionComponent","name":"torso","filename":"data/hd/x/torso_lit.model","visibleLayers":1}]},
        {"type":"Entity","name":"cape","components":[
            {"type":"ModelDefinitionComponent","name":"cape","filename":"data/hd/x/cape.model","visibleLayers":1}]}]}"#;

    #[test]
    fn skeleton_parent_dir_handles_subdirectory_and_adjacent_skeletons() {
        assert_eq!(skeleton_parent_dir("data/hd/character/enemy/foo/skeleton/foo.skeleton"), Some("data/hd/character/enemy/foo"));
        assert_eq!(skeleton_parent_dir("data/hd/character/enemy/foo/foo.skeleton"), Some("data/hd/character/enemy/foo"));
        assert_eq!(skeleton_parent_dir("data/hd/a/b/skeleton/c/skeleton/d.skeleton"), Some("data/hd/a/b/skeleton/c"));
        assert_eq!(skeleton_parent_dir("foo.skeleton"), None);
    }

    #[test]
    fn hidden_selection_keeps_unkeyed_models_and_skeleton() {
        let none = std::collections::BTreeMap::new();
        let definition = read_actor_definition_part_selection(UNIT.as_bytes(), &none).unwrap();
        assert_eq!(definition.skeleton, "data/hd/x/skeleton/x.skeleton");
        assert_eq!(definition.models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["cape"]);
        assert!(read_actor_definition_parts(UNIT.as_bytes(), &none).is_err());
        let torso = std::collections::BTreeMap::from([("torso".to_owned(), "lit".to_owned())]);
        let definition = read_actor_definition_part_selection(UNIT.as_bytes(), &torso).unwrap();
        assert_eq!(definition.models.len(), 2);
        let every = read_actor_definition_where(UNIT.as_bytes(), &|_, _| true).unwrap();
        assert_eq!(every.models.iter().map(|m| (m.part.as_str(), m.name.as_str())).collect::<Vec<_>>(), [("torso", "torso"), ("", "cape")]);
    }
}
