//! TerrainMaterial parts of an original `.model` (GR2), as scene selects them.
//!
//! Original: mesh names, `MaterialBindings` -> material `ExtendedData.technique`
//! (the field the from_window_sources material inventory records per mesh), mesh
//! `meshRenderLayer`, vertex positions (VertexScale applied by
//! [`d2r_assets::model::read_model`]) and topology indices.
//!
//! AUTHORED (from_window_sources adapter rules, retained unchanged):
//! * A part is terrain iff the sorted set of techniques of every material bound
//!   to meshes with that name is exactly `["TerrainMaterial"]` (scene
//!   `tech != ['TerrainMaterial']` skip).
//! * The from_window_sources importer emits one part per topology group (full vertex
//!   array, group index range) and scene keeps only the first part per
//!   `(source, name)`; so only the first mesh with a given name and its first
//!   topology group contribute. All terrain meshes of region-5 have one group.
use super::{GroundError, Result};
use d2r_assets::gr2::{Node, Reader};
use d2r_assets::model::{SourceModel, TopologyGroup, read_model, source_models};
use std::collections::{BTreeSet, HashMap, HashSet};

/// One terrain part: placement-independent source geometry.
#[derive(Debug)]
pub struct TerrainPart {
    pub name: String,
    pub render_layer: u32,
    pub positions: Vec<[f32; 3]>,
    /// Indices of the first topology group (triples).
    pub indices: Vec<u32>,
}

/// Terrain parts of one model in mesh order (empty for non-terrain models).
#[derive(Debug, Default)]
pub struct ModelGround {
    pub parts: Vec<TerrainPart>,
}

fn g<T>(r: d2r_assets::Result<T>) -> Result<T> {
    r.map_err(|e| GroundError(format!("gr2: {e}")))
}

/// Python `fields.get('technique',{}).get('value')`: last member named
/// `technique` wins; a string member yields its text, anything else is a
/// non-terrain technique value.
fn technique(r: &mut Reader, material: Node) -> Result<Option<String>> {
    if !material.data.valid() || !material.type_ref.valid() || !g(r.has(material, "ExtendedData"))? {
        return Ok(None);
    }
    let f = g(r.find(material, "ExtendedData"))?;
    let ext = g(r.object(f))?;
    if !ext.data.valid() || !ext.type_ref.valid() {
        return Ok(None);
    }
    let members = g(r.members(ext))?;
    let Some(m) = members.iter().rev().find(|m| m.name == "technique") else { return Ok(None) };
    if m.kind != 8 || m.array != 0 {
        return Ok(Some(format!("<non-string technique kind {}>", m.kind)));
    }
    let p = g(r.pointer(g(ext.data.add(m.offset))?))?;
    if !p.valid() {
        return Ok(None);
    }
    Ok(Some(g(r.text(p))?))
}

pub fn read(bytes: &[u8]) -> Result<ModelGround> {
    let mut r = g(Reader::new(bytes))?;
    let root = r.root();
    let f = g(r.find(root, "Meshes"))?;
    let meshes = g(r.array(f))?;
    // name -> (first mesh index, technique set)
    let mut order: Vec<String> = Vec::new();
    let mut by: HashMap<String, (usize, BTreeSet<Option<String>>)> = HashMap::new();
    for (i, node) in meshes.iter().enumerate() {
        let f = g(r.find(*node, "Name"))?;
        let name = g(r.string(f))?;
        let mut techs = BTreeSet::new();
        if g(r.has(*node, "MaterialBindings"))? {
            let f = g(r.find(*node, "MaterialBindings"))?;
            for b in g(r.array(f))? {
                let f = g(r.find(b, "Material"))?;
                let m = g(r.object(f))?;
                techs.insert(technique(&mut r, m)?);
            }
        }
        let e = by.entry(name.clone()).or_insert_with(|| {
            order.push(name.clone());
            (i, BTreeSet::new())
        });
        e.1.extend(techs);
    }
    let terrain = BTreeSet::from([Some("TerrainMaterial".to_string())]);
    let wanted: Vec<(String, usize)> =
        order.iter().filter(|n| by[*n].1 == terrain).map(|n| (n.clone(), by[n].0)).collect();
    if wanted.is_empty() {
        return Ok(ModelGround::default());
    }
    let model = g(read_model(&mut r))?;
    let mut parts = Vec::new();
    for (name, i) in wanted {
        let m = &model.meshes[i];
        let group = m.groups.first().ok_or_else(|| GroundError("terrain mesh without topology group".into()))?;
        let (a, n) = (group.first_index as usize, group.index_count as usize);
        parts.push(TerrainPart {
            name,
            render_layer: m.render_layer,
            positions: m.vertices.iter().map(|v| v.position).collect(),
            indices: m.indices[a..a + n].to_vec(),
        });
    }
    Ok(ModelGround { parts })
}

pub(super) fn is_floor_model_group_technique(technique: Option<&str>) -> bool {
    !matches!(technique, Some("TerrainMaterial" | "GrungeMaterial"))
}

pub(super) fn is_floor_model_techniques(techs: &BTreeSet<Option<String>>) -> bool {
    techs.is_empty() || techs.iter().any(|t| is_floor_model_group_technique(t.as_deref()))
}

pub(super) fn shadow_proxy_only_meshes(models: &[SourceModel]) -> HashSet<String> {
    let mut proxy = HashSet::new();
    let mut non_proxy = HashSet::new();
    for m in models {
        let is_proxy = m.shadow_proxy.is_some_and(|v| v.is_finite() && v != 0.0);
        for mesh in &m.meshes {
            if is_proxy {
                proxy.insert(mesh.clone());
            } else {
                non_proxy.insert(mesh.clone());
            }
        }
    }
    proxy.retain(|name| !non_proxy.contains(name));
    proxy
}

pub(super) fn collect_floor_model_indices(groups: &[TopologyGroup], mesh_indices: &[u32]) -> Result<Vec<u32>> {
    let mut indices = Vec::new();
    for group in groups {
        if !is_floor_model_group_technique(group.technique.as_deref()) {
            continue;
        }
        let (a, n) = (group.first_index as usize, group.index_count as usize);
        if n == 0 {
            continue;
        }
        let Some(end) = a.checked_add(n) else {
            return Err(GroundError("floor model group index range out of bounds".into()));
        };
        if end > mesh_indices.len() {
            return Err(GroundError("floor model group index range out of bounds".into()));
        }
        indices.extend_from_slice(&mesh_indices[a..end]);
    }
    Ok(indices)
}

pub fn read_floor_model(bytes: &[u8]) -> Result<ModelGround> {
    let mut r = g(Reader::new(bytes))?;
    let root = r.root();
    if !g(r.has(root, "Meshes"))? {
        return Ok(ModelGround::default());
    }
    let shadow_proxy_only = if g(r.has(root, "Models"))? {
        source_models(&mut r).map(|(_, models)| shadow_proxy_only_meshes(&models)).unwrap_or_default()
    } else {
        HashSet::new()
    };
    let f = g(r.find(root, "Meshes"))?;
    let meshes = g(r.array(f))?;
    let mut wanted: Vec<(String, usize)> = Vec::new();
    for (i, node) in meshes.iter().enumerate() {
        let f = g(r.find(*node, "Name"))?;
        let name = g(r.string(f))?;
        if shadow_proxy_only.contains(&name) {
            continue;
        }
        let mut techs = BTreeSet::new();
        if g(r.has(*node, "MaterialBindings"))? {
            let f = g(r.find(*node, "MaterialBindings"))?;
            for b in g(r.array(f))? {
                let f = g(r.find(b, "Material"))?;
                let m = g(r.object(f))?;
                techs.insert(technique(&mut r, m)?);
            }
        }
        if is_floor_model_techniques(&techs) {
            wanted.push((name, i));
        }
    }
    if wanted.is_empty() {
        return Ok(ModelGround::default());
    }
    let model = g(read_model(&mut r))?;
    let mut parts = Vec::new();
    for (name, i) in wanted {
        let m = model.meshes.get(i).ok_or_else(|| GroundError("floor model mesh index out of range".into()))?;
        let indices = collect_floor_model_indices(&m.groups, &m.indices)?;
        if indices.is_empty() {
            continue;
        }
        parts.push(TerrainPart {
            name,
            render_layer: m.render_layer,
            positions: m.vertices.iter().map(|v| v.position).collect(),
            indices,
        });
    }
    Ok(ModelGround { parts })
}
