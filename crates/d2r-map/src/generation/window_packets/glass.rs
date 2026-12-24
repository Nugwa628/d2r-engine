//! glass: the GlassMaterial groups of one original `.model`, CPU side.
//!
//! The renderer's GlassMaterial constructor reads these
//! material fields by name and fills one 64-byte material block, bound to the VS and the PS as b4:
//!
//! * row 0 = (1 / max(IndexOfRefraction, 1), RefractionAlbedoTintEnabled ? 1 : 0,
//!   RefractionDistanceOverrideEnabled ? 1 : 0, RefractionDistanceOverride);
//! * row 1 = (ForwardScatteringPower, ForwardScatteringScale, ForwardScatteringDistortion, ForwardScatteringAmbient);
//! * row 2 = (mesh ExtendedData bbMin, 0); row 3 = (mesh ExtendedData bbMax, 0).
//!
//! Absent fields are zero (an absent IndexOfRefraction gives row 0.x = 1). The permutations: VS
//! `FORWARD_SCATTERING` (multiplier 1) + `SKINNING_MODE` (multiplier 2), PS `FORWARD_SCATTERING` (1) +
//! `COLOR_VARIANT` (2), where COLOR_VARIANT = ColorizationEnabled ? 2 : 0. The texture slots are t10 Albedo, t11 Normal,
//! t12 ORM, t13 MaskTexture (only with ColorizationEnabled), t14 ForwardScatteringThicknessTexture (only with
//! ForwardScatteringEnabled); an absent map binds the installed fallback [`FALLBACK_TEXTURE`].
//!
//! Grades: the field names, the block layout, the key rule and the slot order are STATIC (constructor reading); that
//! the ExtendedData members carry those names in the installed models is read here (CPU test
//! `glass_material_fields`). Nothing is substituted: a field of another type is reported, not guessed.
use super::{Result, WindowError};
use d2r_assets::gr2::{Member, Node, Reader};
use d2r_assets::model;

pub use super::water_materials::GLASS;

/// The renderer's fallback for an absent glass map (constructor string).
pub const FALLBACK_TEXTURE: &str = "data/hd/global/textures/white4x4_alb.texture";
/// The original glass programs (installed `data/hd/shaders`).
pub const VS_BIN: &str = "data/hd/shaders/vs_glass_v.bin";
pub const PS_BIN: &str = "data/hd/shaders/ps_glass_p.bin";
/// Texture slots of `ps_glass_p` and the material map each takes (constructor order).
pub const SLOT_MAPS: [(u32, &str); 5] =
    [(10, "AlbedoTexture"), (11, "NormalTexture"), (12, "ORMTexture"), (13, "MaskTexture"), (14, "ForwardScatteringThicknessTexture")];
/// Scalar fields of the material block.
pub const SCALAR_FIELDS: [&str; 10] = [
    "IndexOfRefraction",
    "RefractionAlbedoTintEnabled",
    "RefractionDistanceOverrideEnabled",
    "RefractionDistanceOverride",
    "ForwardScatteringPower",
    "ForwardScatteringScale",
    "ForwardScatteringDistortion",
    "ForwardScatteringAmbient",
    "ForwardScatteringEnabled",
    "ColorizationEnabled",
];

/// One GlassMaterial topology group.
#[derive(Clone, Debug, PartialEq)]
pub struct GlassGroup {
    pub mesh: usize,
    pub mesh_name: String,
    pub group: usize,
    pub first_index: u32,
    pub index_count: u32,
    /// [`SCALAR_FIELDS`] values (None: the member is absent).
    pub scalars: [Option<f32>; 10],
    /// Mesh ExtendedData bbMin / bbMax (None: absent).
    pub bb_min: Option<[f32; 3]>,
    pub bb_max: Option<[f32; 3]>,
    /// Every ExtendedData member of the material: (name, GR2 kind, array length, value text) for the evidence.
    pub members: Vec<(String, u32, u32, String)>,
}

impl GlassGroup {
    fn scalar(&self, name: &str) -> Option<f32> {
        SCALAR_FIELDS.iter().position(|f| *f == name).and_then(|i| self.scalars[i])
    }
    fn flag(&self, name: &str) -> bool {
        self.scalar(name).is_some_and(|v| v != 0.)
    }
    pub fn forward_scattering(&self) -> bool {
        self.flag("ForwardScatteringEnabled")
    }
    pub fn colorization(&self) -> bool {
        self.flag("ColorizationEnabled")
    }
    /// The `vs_glass_v` key with SKINNING_MODE 0 (the host's CPU-posed raw20 rows, as the Standard object path).
    pub fn vs_key(&self) -> u32 {
        self.forward_scattering() as u32
    }
    /// The `ps_glass_p` key: FORWARD_SCATTERING + 2 x COLOR_VARIANT (0 or 2).
    pub fn ps_key(&self) -> u32 {
        self.forward_scattering() as u32 + 2 * if self.colorization() { 2 } else { 0 }
    }
    /// Texture slots the PS key declares (t13 only with colorization, t14 only with forward scattering).
    pub fn slots(&self) -> Vec<(u32, &'static str)> {
        SLOT_MAPS.iter().copied().filter(|(s, _)| *s <= 12 || (*s == 13 && self.colorization()) || (*s == 14 && self.forward_scattering())).collect()
    }
    /// The 64-byte material block (b4 of both stages).
    pub fn cb4_rows(&self) -> [[f32; 4]; 4] {
        let s = |n: &str| self.scalar(n).unwrap_or(0.);
        let ior = self.scalar("IndexOfRefraction").unwrap_or(0.).max(1.);
        let b = |v: Option<[f32; 3]>| v.map_or([0.; 4], |v| [v[0], v[1], v[2], 0.]);
        [
            [1. / ior, self.flag("RefractionAlbedoTintEnabled") as u32 as f32, self.flag("RefractionDistanceOverrideEnabled") as u32 as f32, s("RefractionDistanceOverride")],
            [s("ForwardScatteringPower"), s("ForwardScatteringScale"), s("ForwardScatteringDistortion"), s("ForwardScatteringAmbient")],
            b(self.bb_min),
            b(self.bb_max),
        ]
    }
}

fn gr2<T>(r: d2r_assets::Result<T>) -> Result<T> {
    r.map_err(|e| WindowError(format!("glass GR2: {}", e.0)))
}
fn object(r: &mut Reader, n: Node, key: &str) -> Result<Node> {
    let f = gr2(r.find(n, key))?;
    gr2(r.object(f))
}
fn array(r: &mut Reader, n: Node, key: &str) -> Result<Vec<Node>> {
    let f = gr2(r.find(n, key))?;
    gr2(r.array(f))
}
fn numbers(r: &mut Reader, n: Node, m: &Member) -> Option<Vec<f32>> {
    let f = r.find(n, &m.name).ok()?;
    (0..m.array.max(1)).map(|i| r.number(f.clone(), i).ok()).collect()
}
fn vec3(r: &mut Reader, n: Node, name: &str) -> Result<Option<[f32; 3]>> {
    if !gr2(r.has(n, name))? {
        return Ok(None);
    }
    let m = gr2(r.members(n))?.into_iter().find(|m| m.name == name).ok_or_else(|| WindowError(format!("{name}: member")))?;
    match numbers(r, n, &m) {
        Some(v) if v.len() == 3 => Ok(Some([v[0], v[1], v[2]])),
        other => Err(WindowError(format!("{name}: kind {} array {} is not three numbers ({other:?})", m.kind, m.array))),
    }
}

/// The GlassMaterial groups of one original `.model` (`path` for messages only).
pub fn read_glass_groups(path: &str, bytes: &[u8]) -> Result<Vec<GlassGroup>> {
    let mut r = gr2(Reader::new(bytes))?;
    let m = gr2(model::read_model(&mut r))?;
    if !m.meshes.iter().any(|mesh| mesh.groups.iter().any(|g| g.technique.as_deref() == Some(GLASS))) {
        return Ok(vec![]);
    }
    let root = r.root();
    let nodes = array(&mut r, root, "Meshes")?;
    if nodes.len() != m.meshes.len() {
        return Err(WindowError(format!("{path}: GR2 Meshes {} != model meshes {}", nodes.len(), m.meshes.len())));
    }
    let mut out = vec![];
    for (mi, mesh) in m.meshes.iter().enumerate() {
        if !mesh.groups.iter().any(|g| g.technique.as_deref() == Some(GLASS)) {
            continue;
        }
        let (mut bb_min, mut bb_max) = (None, None);
        if gr2(r.has(nodes[mi], "ExtendedData"))? {
            let ext = object(&mut r, nodes[mi], "ExtendedData")?;
            if ext.data.valid() && ext.type_ref.valid() {
                bb_min = vec3(&mut r, ext, "bbMin")?;
                bb_max = vec3(&mut r, ext, "bbMax")?;
            }
        }
        let bindings = array(&mut r, nodes[mi], "MaterialBindings")?;
        for (gi, g) in mesh.groups.iter().enumerate() {
            if g.technique.as_deref() != Some(GLASS) {
                continue;
            }
            let binding = *bindings.get(g.material as usize).ok_or_else(|| WindowError(format!("{path} {}: material binding {}", mesh.name, g.material)))?;
            let mat = object(&mut r, binding, "Material")?;
            let ext = object(&mut r, mat, "ExtendedData")?;
            let mut scalars = [None; 10];
            let mut members = vec![];
            for mem in gr2(r.members(ext))? {
                let value = if mem.kind == 8 {
                    r.find(ext, &mem.name).and_then(|f| r.string(f)).map(|s| format!("{s:?}")).unwrap_or_else(|e| format!("<{}>", e.0))
                } else {
                    numbers(&mut r, ext, &mem).map_or_else(|| "<not numeric>".to_string(), |v| format!("{v:?}"))
                };
                if let Some(i) = SCALAR_FIELDS.iter().position(|f| *f == mem.name) {
                    let v = numbers(&mut r, ext, &mem).filter(|v| v.len() == 1).map(|v| v[0]);
                    if v.is_none() {
                        return Err(WindowError(format!("{path} {} group {gi}: {} kind {} array {} is not one number", mesh.name, mem.name, mem.kind, mem.array)));
                    }
                    scalars[i] = v;
                }
                members.push((mem.name.clone(), mem.kind, mem.array, value));
            }
            out.push(GlassGroup {
                mesh: mi,
                mesh_name: mesh.name.clone(),
                group: gi,
                first_index: g.first_index,
                index_count: g.index_count,
                scalars,
                bb_min,
                bb_max,
                members,
            });
        }
    }
    Ok(out)
}

/// One placed map mesh with GlassMaterial groups (static raw20 rows, as the lava and water surfaces).
#[derive(Clone, Debug)]
pub struct GlassEnvMesh {
    pub name: String,
    pub render_layer: u32,
    pub raw: Vec<u8>,
    pub indices: Vec<u32>,
    /// The mesh's glass groups and, per group, (slot, lower-case map path) of the PS key's slots
    /// ([`FALLBACK_TEXTURE`] for an absent map).
    pub groups: Vec<(GlassGroup, Vec<(u32, String)>)>,
}
/// The GlassMaterial meshes of one placed map model and the groups that cannot be drawn (with reasons).
#[derive(Clone, Debug, Default)]
pub struct GlassEnvModel {
    pub meshes: Vec<GlassEnvMesh>,
    pub withheld: Vec<String>,
}
fn norm(p: &str) -> String {
    p.replace('\\', "/").to_ascii_lowercase()
}
/// The model imported and its skinned meshes baked to raw20 rows by the map path's rule (`rest_bake`; the
/// placement key is the model path, so the pose is the rest pose: no glass model is a cloth canvas).
fn rest_baked(path: &str, bytes: &[u8]) -> std::result::Result<crate::generation::model_import::ImportedModel, String> {
    use super::scene::rest_bake as rb;
    let mut imp = crate::generation::model_import::import_model(path, bytes).map_err(|e| e.to_string())?;
    if rb::mode() == rb::Mode::Off {
        return Err("D2R_REST_BAKE=0".into());
    }
    rb::apply_mode(path, bytes, &mut imp, rb::mode()).ok_or("no skinned mesh")?;
    Ok(imp)
}
fn raw20_block(b: &crate::generation::model_import::RawBlock) -> bool {
    b.stride == 20
        && b.fields.len() == super::water_materials::RAW20.len()
        && b.fields.iter().zip(super::water_materials::RAW20).all(|(f, (n, k, a, o, sz))| f.name == n && f.kind == k && f.array == a && f.offset == o && f.size == sz)
}
/// The GlassMaterial groups of one placed map `.model` with their geometry (`path` for messages only).
/// Static raw20 meshes as stored; skinned meshes as the map path's rest bake re-encodes them (raw20 rows); another
/// vertex declaration is withheld with its reason.
pub fn read_glass_env_model(path: &str, bytes: &[u8]) -> Result<GlassEnvModel> {
    let groups = read_glass_groups(path, bytes)?;
    let mut out = GlassEnvModel::default();
    if groups.is_empty() {
        return Ok(out);
    }
    let mut r = gr2(Reader::new(bytes))?;
    let m = gr2(model::read_model(&mut r))?;
    let mut baked: Option<std::result::Result<crate::generation::model_import::ImportedModel, String>> = None;
    for (mi, mesh) in m.meshes.iter().enumerate() {
        let mine: Vec<&GlassGroup> = groups.iter().filter(|g| g.mesh == mi).collect();
        if mine.is_empty() {
            continue;
        }
        let raw = &mesh.raw_vertices;
        let f = raw.fields();
        let raw20 = !mesh.skinned
            && raw.stride() == 20
            && f.len() == super::water_materials::RAW20.len()
            && f.iter().zip(super::water_materials::RAW20).all(|(f, (n, k, a, o, b))| f.name == n && f.original_kind == k && f.array_len == a && f.offset == o && f.byte_size == b);
        // A skinned env mesh (the Act II street lantern, a partial-ragdoll prop) takes the rows of the map Standard
        // path's CPU bake (`rest_bake`, the same pose rule as the Standard parts of the same placement).
        let rows: Vec<u8> = if raw20 {
            raw.bytes().to_vec()
        } else if mesh.skinned {
            if baked.is_none() {
                baked = Some(rest_baked(path, bytes));
            }
            let nth = m.meshes[..mi].iter().filter(|x| x.name == mesh.name).count();
            match baked.as_ref().unwrap() {
                Ok(imp) => match imp.raw.iter().filter(|r| r.name == mesh.name).nth(nth).and_then(|r| r.vertices.as_ref()).filter(|b| raw20_block(b) && b.count == raw.count()) {
                    Some(b) => b.bytes.clone(),
                    None => {
                        out.withheld.push(format!("{path} mesh {mi} '{}': {} glass groups, skinned mesh not re-encoded to raw20 by the rest bake", mesh.name, mine.len()));
                        continue;
                    }
                },
                Err(e) => {
                    out.withheld.push(format!("{path} mesh {mi} '{}': {} glass groups, rest bake: {e}", mesh.name, mine.len()));
                    continue;
                }
            }
        } else {
            out.withheld.push(format!("{path} mesh {mi} '{}': {} glass groups, vertex declaration is not the original static raw20 declaration", mesh.name, mine.len()));
            continue;
        };
        let mut kept = vec![];
        for g in mine {
            let t = &mesh.groups[g.group];
            if g.index_count == 0 || g.index_count % 3 != 0 || g.first_index as usize + g.index_count as usize > mesh.indices.len() {
                out.withheld.push(format!("{path} mesh {mi} '{}' group {}: index range", mesh.name, g.group));
                continue;
            }
            if mesh.indices[g.first_index as usize..][..g.index_count as usize].iter().any(|&i| i >= raw.count()) {
                out.withheld.push(format!("{path} mesh {mi} '{}' group {}: index beyond the vertex rows", mesh.name, g.group));
                continue;
            }
            let maps = g.slots().into_iter().map(|(slot, name)| (slot, t.texture_maps.get(name).map(|p| norm(p)).filter(|p| !p.is_empty()).unwrap_or_else(|| FALLBACK_TEXTURE.to_string()))).collect();
            kept.push((g.clone(), maps));
        }
        if !kept.is_empty() {
            out.meshes.push(GlassEnvMesh { name: mesh.name.clone(), render_layer: mesh.render_layer, raw: rows, indices: mesh.indices.clone(), groups: kept });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(scalars: &[(&str, f32)]) -> GlassGroup {
        let mut g = GlassGroup { mesh: 0, mesh_name: "m".into(), group: 0, first_index: 0, index_count: 3, scalars: [None; 10], bb_min: Some([-1., -2., -3.]), bb_max: Some([1., 2., 3.]), members: vec![] };
        for (n, v) in scalars {
            g.scalars[SCALAR_FIELDS.iter().position(|f| f == n).unwrap()] = Some(*v);
        }
        g
    }

    #[test]
    fn glass_block_and_keys_follow_the_constructor() {
        let g = group(&[]);
        assert_eq!(g.cb4_rows(), [[1., 0., 0., 0.], [0.; 4], [-1., -2., -3., 0.], [1., 2., 3., 0.]], "absent IOR: row0.x = 1");
        assert_eq!((g.vs_key(), g.ps_key()), (0, 0));
        assert_eq!(g.slots().iter().map(|s| s.0).collect::<Vec<_>>(), [10, 11, 12]);
        let g = group(&[("IndexOfRefraction", 1.5), ("RefractionAlbedoTintEnabled", 1.), ("RefractionDistanceOverrideEnabled", 1.), ("RefractionDistanceOverride", 0.25),
            ("ForwardScatteringPower", 2.), ("ForwardScatteringScale", 3.), ("ForwardScatteringDistortion", 4.), ("ForwardScatteringAmbient", 5.), ("ForwardScatteringEnabled", 1.), ("ColorizationEnabled", 1.)]);
        assert_eq!(g.cb4_rows()[0], [1. / 1.5, 1., 1., 0.25]);
        assert_eq!(g.cb4_rows()[1], [2., 3., 4., 5.]);
        assert_eq!((g.vs_key(), g.ps_key()), (1, 5));
        assert_eq!(g.slots().iter().map(|s| s.0).collect::<Vec<_>>(), [10, 11, 12, 13, 14]);
        let g = group(&[("IndexOfRefraction", 0.5), ("ColorizationEnabled", 1.)]);
        assert_eq!(g.cb4_rows()[0][0], 1., "IOR below 1 is clamped to 1");
        assert_eq!(g.ps_key(), 4);
    }

    /// glass_material_fields: every installed lod0 `.model` with a GlassMaterial group (items included), and the
    /// fields, keys, maps and b4 rows of the Crystal Sword and the Act II street lantern. Reads the installed game
    /// files (`D2R_GAME_FILES`); a missing storage fails the test.
    #[test]
    fn glass_material_fields() {
        let g = d2r_assets::gamefiles::require();
        let mut paths: Vec<String> = g.paths().filter(|p| p.ends_with("_lod0.model")).map(str::to_string).collect();
        paths.sort();
        let (mut models, mut groups, mut errors, mut unparsed) = (vec![], 0usize, vec![], 0usize);
        let started = std::time::Instant::now();
        let scan = |p: &str| {
            let bytes = g.read(p).unwrap_or_else(|e| panic!("{p}: {e:?}"));
            // The installed GR2 sections are compressed: the technique names are found by parsing, not by bytes.
            let Ok(m) = Reader::new(&bytes).and_then(|mut r| model::read_model(&mut r)) else { return Err(()) };
            let glass = m.meshes.iter().any(|mesh| mesh.groups.iter().any(|g| g.technique.as_deref() == Some(GLASS)));
            Ok(glass.then(|| read_glass_groups(p, &bytes)))
        };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut done = vec![];
            while let Some(p) = paths.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                done.push((p, scan(p)));
            }
            done
        };
        let mut scanned: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..std::thread::available_parallelism().map_or(1, |n| n.get().min(8))).map(|_| scope.spawn(&work)).collect();
            workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
        });
        scanned.sort_by_key(|(p, _)| *p);
        assert_eq!(scanned.len(), paths.len());
        for (p, result) in scanned {
            match result {
                Err(()) => {
                    unparsed += 1;
                    println!("glass not a parsable model (skipped): {p}");
                }
                Ok(None) => {}
                Ok(Some(Ok(v))) if v.is_empty() => {}
                Ok(Some(Ok(v))) => {
                    groups += v.len();
                    let keys: std::collections::BTreeSet<_> = v.iter().map(|g| (g.vs_key(), g.ps_key())).collect();
                    println!("glass model {p} groups {} keys {keys:?}", v.len());
                    models.push(p.clone());
                }
                Ok(Some(Err(e))) => errors.push(format!("{p}: {e:?}")),
            }
        }
        println!("glass scanned {} lod0 models ({unparsed} unparsable) in {:?}: {} GlassMaterial models, {groups} groups",
            paths.len(), started.elapsed(), models.len());
        assert!(errors.is_empty(), "unreadable glass models: {errors:#?}");
        for want in [
            "data/hd/items/weapon/sword/crystal_sword/crystal_sword_lod0.model",
            "data/hd/env/model/global/prop/act2/town/act2_town_lights/street_lantern01_lod0.model",
        ] {
            assert!(models.iter().any(|m| m == want), "{want} has no GlassMaterial group");
            let bytes = g.read(want).unwrap();
            let mut r = Reader::new(&bytes).unwrap();
            let m = model::read_model(&mut r).unwrap();
            for gg in read_glass_groups(want, &bytes).unwrap() {
                let tg = &m.meshes[gg.mesh].groups[gg.group];
                println!("glass {want} mesh {} {:?} group {} indices {}+{} vs {} ps {} bb {:?}..{:?}",
                    gg.mesh, gg.mesh_name, gg.group, gg.first_index, gg.index_count, gg.vs_key(), gg.ps_key(), gg.bb_min, gg.bb_max);
                println!("glass   b4 {:?}", gg.cb4_rows());
                println!("glass   maps {:?}", tg.texture_maps);
                for (slot, usage) in gg.slots() {
                    println!("glass   t{slot} {usage} = {:?}", tg.texture_maps.get(usage).map_or(FALLBACK_TEXTURE, String::as_str));
                }
                for mem in &gg.members {
                    println!("glass   member {mem:?}");
                }
                assert!(gg.index_count > 0 && gg.index_count % 3 == 0);
                assert!(gg.bb_min.is_some() && gg.bb_max.is_some(), "{want}: mesh bbMin/bbMax");
            }
        }
        // Every map environment glass model reads as placed static raw20 geometry (or names why not).
        let (mut env, mut env_meshes, mut env_groups, mut env_withheld) = (0usize, 0usize, 0usize, vec![]);
        for p in models.iter().filter(|p| p.starts_with("data/hd/env/")) {
            let e = read_glass_env_model(p, &g.read(p).unwrap()).unwrap_or_else(|e| panic!("{p}: {e:?}"));
            env += 1;
            env_meshes += e.meshes.len();
            for m in &e.meshes {
                env_groups += m.groups.len();
                assert_eq!(m.raw.len() % 20, 0, "{p} {}", m.name);
                for (gg, maps) in &m.groups {
                    assert!((gg.first_index + gg.index_count) as usize <= m.indices.len());
                    assert_eq!(maps.iter().map(|(s, _)| *s).collect::<Vec<_>>(), gg.slots().iter().map(|(s, _)| *s).collect::<Vec<_>>());
                    assert!(maps.iter().all(|(_, m)| m.ends_with(".texture") && !m.contains('\\')), "{p}: {maps:?}");
                }
            }
            env_withheld.extend(e.withheld);
        }
        println!("glass2 env glass: {env} models, {env_meshes} meshes, {env_groups} groups, {} withheld: {env_withheld:#?}", env_withheld.len());
        assert!(env >= 100 && env_groups > 0, "the map environment glass models read ({env})");
        let lantern = read_glass_env_model(
            "data/hd/env/model/global/prop/act2/town/act2_town_lights/street_lantern01_lod0.model",
            &g.read("data/hd/env/model/global/prop/act2/town/act2_town_lights/street_lantern01_lod0.model").unwrap(),
        )
        .unwrap();
        assert!(!lantern.meshes.is_empty() && lantern.withheld.is_empty(), "the Lut Gholein street lantern glass is drawable: {lantern:?}");
    }
}
