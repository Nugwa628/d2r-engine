//! The GlassMaterial groups of the object / item models that
//! [`super::ModelInstances`] draws (Crystal Sword blade, lantern and bottle glass).
//!
//! The Standard object pass refuses those groups (`object_kept_groups`). This child module keeps them on the
//! model instead: their raw20 rows (the same rows the Standard meshes get: authored, CPU-posed or named-pose rows),
//! their material block (`d2r_map` `window_packets::glass`, constructor layout) and their maps. When a model's
//! Standard draws are bound, the glass groups get their GPU geometry, the 64-byte b4 block and the donor inputs of the
//! same bind (source bank roots 16/18/20, root 16, the environment images of the donor window).
//!
//! Each frame, [`super::ModelInstances::record`] (the Standard props pass) queues one [`GlassDraw`] per
//! staged instance and glass group, with the bank ring offsets the Standard draw of that instance uses. The glass pass
//! of the world scene (`d2r-render-scene` `map_glass`) draws the queue after the water and lava draws, in the
//! forward position of pass key 0x400000, with the original `vs_glass_v` / `ps_glass_p` and one copy of the scene
//! colour (t43). Nothing is queued unless a glass pass consumes it ([`set_consumer`]); the world frame clears the
//! queue at the start of its props pass ([`begin_frame`]), so another host's draws never reach it.
//! Off: `D2R_GLASS=0` (the groups stay refused, as before).
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Whether GlassMaterial groups are kept for the glass pass (`D2R_GLASS=0`: refused, as before).
pub fn glass_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GLASS").map_or(true, |v| v.trim() != "0"))
}

/// One GlassMaterial group of a kept glass mesh.
#[derive(Clone)]
pub struct GlassGroupCpu {
    pub first_index: u32,
    pub index_count: u32,
    /// (texture slot, installed map path): the declared slots of the PS key, absent maps = the fallback texture.
    pub maps: Vec<(u32, String)>,
    pub cb4: [[f32; 4]; 4],
    pub vs_key: u32,
    pub ps_key: u32,
}
/// One mesh with GlassMaterial groups (whole original vertex / index arrays).
#[derive(Clone)]
pub struct GlassMesh {
    pub name: String,
    pub raw20: Vec<u8>,
    pub indices: Arc<Vec<u32>>,
    pub groups: Vec<GlassGroupCpu>,
    /// Source `meshRenderLayer` (per-instance layer masks, as the Standard meshes).
    pub layer: u32,
}

/// The glass part of one [`super::InstancedModel`]: CPU meshes (cloned by pose variants) and their GPU binding.
#[derive(Default)]
pub struct ModelGlass {
    pub meshes: Vec<GlassMesh>,
    gpu: Option<GlassGpu>,
}
impl Clone for ModelGlass {
    /// Pose variants and per-unit copies share the CPU meshes; every copy binds its own GPU state.
    fn clone(&self) -> Self {
        Self { meshes: self.meshes.clone(), gpu: None }
    }
}

struct GlassGpu {
    /// (vertex buffer, index buffer) per glass mesh.
    buffers: Vec<(wgpu::Buffer, wgpu::Buffer)>,
    /// Per glass mesh, per group.
    materials: Vec<Vec<Arc<GlassMaterialGpu>>>,
    source: Arc<GlassSource>,
}

/// The per-group GPU inputs: the b4 material block (VS and PS) and the group's images.
pub struct GlassMaterialGpu {
    pub vs_key: u32,
    pub ps_key: u32,
    /// 1536 bytes: rows 0..3 = the constructor's block, the rest zero.
    pub cb4: wgpu::Buffer,
    /// (texture slot, view) of the material slots.
    pub images: Vec<(u32, wgpu::TextureView)>,
    pub label: String,
}
/// The donor inputs of one model bind (shared by its groups).
pub struct GlassSource {
    /// The host's bank ring (roots 0..27, dynamic offsets per staged instance).
    pub ring: wgpu::Buffer,
    /// The model's source bank (roots 16/18/20 of the donor window); PS b6 = its root 20.
    pub source: wgpu::Buffer,
    /// PS b2: the Standard draw's root 16 (steady-state AO weight, unit-light flag).
    pub root16: wgpu::Buffer,
    /// t4 / t5 / t8: the Standard pipeline's light grid buffers (as the Standard draw).
    pub lights: [wgpu::Buffer; 3],
    /// The donor window's images (t34 / t37 environment and the rest the Standard draw binds).
    pub donor_images: Vec<(u32, wgpu::TextureView)>,
}
/// One queued glass draw (a staged instance and one glass group).
pub struct GlassDraw {
    pub vb: wgpu::Buffer,
    pub ib: wgpu::Buffer,
    pub first: u32,
    pub count: u32,
    pub material: Arc<GlassMaterialGpu>,
    pub source: Arc<GlassSource>,
    /// Dynamic offsets: root 0 (the instance's own world rows) and every other ring root (its frame bank).
    pub root0: u32,
    pub frame: u32,
    /// The placement's world has a negative determinant (`map_standard::mirror_selector`): the
    /// mirrored raster variant (cull FRONT). Object and item instances are never mirrored.
    pub mirrored: bool,
}

static CONSUMER: AtomicBool = AtomicBool::new(false);
static QUEUE: Mutex<Vec<GlassDraw>> = Mutex::new(Vec::new());
/// A queue longer than this is a host that never drains it: dropped (and counted on the console).
const QUEUE_LIMIT: usize = 4096;

/// The world scene's glass pass announces itself (only then are draws queued).
pub fn set_consumer(on: bool) {
    CONSUMER.store(on, Ordering::Relaxed);
    if !on {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}
/// The world frame's props pass starts: earlier (other hosts', earlier frames') draws are dropped.
pub fn begin_frame() {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}
/// The glass pass takes this frame's draws.
pub fn take_frame() -> Vec<GlassDraw> {
    std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()))
}
fn push(d: GlassDraw) {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= QUEUE_LIMIT {
        println!("1211 glass queue: {} draws never drained, dropped", q.len());
        q.clear();
    }
    q.push(d);
}

/// The material maps of one glass group (slots of its PS key; absent = the constructor's fallback texture).
pub(super) fn group_maps(g: &d2r_map::generation::window_packets::glass::GlassGroup, maps: &TextureMaps) -> Vec<(u32, String)> {
    use d2r_map::generation::window_packets::glass::FALLBACK_TEXTURE;
    g.slots()
        .into_iter()
        .map(|(slot, name)| (slot, maps.get(name).filter(|p| !p.is_empty()).cloned().unwrap_or_else(|| FALLBACK_TEXTURE.to_string())))
        .collect()
}

/// Load side: the glass groups of mesh `index` of `path` (the installed model `bytes`), read once per model.
pub(super) struct GlassReader<'a> {
    path: &'a str,
    bytes: &'a [u8],
    groups: Option<std::result::Result<Vec<d2r_map::generation::window_packets::glass::GlassGroup>, String>>,
}
impl<'a> GlassReader<'a> {
    pub(super) fn new(path: &'a str, bytes: &'a [u8]) -> Self {
        Self { path, bytes, groups: None }
    }
    /// The kept glass mesh of source mesh `index` (`raw20` = the rows the Standard part of the mesh gets), loading its
    /// maps into `textures`. None: no glass group, or the pass is off; a group that cannot be read is reported and
    /// stays refused.
    pub(super) fn mesh(
        &mut self,
        index: usize,
        m: &d2r_assets::model::Mesh,
        raw20: impl FnOnce() -> Result<Vec<u8>>,
        source: &mut dyn AssetSource,
        textures: &mut Vec<LoadedTexture>,
    ) -> Result<Option<GlassMesh>> {
        use d2r_map::generation::window_packets::glass as gl;
        if !glass_on() || !m.groups.iter().any(|g| g.technique.as_deref() == Some(gl::GLASS)) {
            return Ok(None);
        }
        let path = self.path;
        let all = self.groups.get_or_insert_with(|| gl::read_glass_groups(path, self.bytes).map_err(|e| e.0));
        let all = match all {
            Ok(v) => v,
            Err(e) => {
                println!("1211 glass {path} {}: WITHHELD (material fields: {e})", m.name);
                return Ok(None);
            }
        };
        let mut groups = vec![];
        for g in all.iter().filter(|g| g.mesh == index) {
            let topology = &m.groups[g.group];
            let maps = group_maps(g, &topology.texture_maps);
            let mut ok = true;
            for (_, p) in &maps {
                if textures.iter().any(|t| t.path() == p) {
                    continue;
                }
                match source.read(p).map_err(|e| format!("{e:?}")).and_then(|b| LoadedTexture::decode(p.clone(), &b).map_err(|e| format!("{e:?}"))) {
                    Ok(t) => textures.push(t),
                    Err(e) => {
                        println!("1211 glass {path} {} group {}: WITHHELD (map {p}: {e})", m.name, g.group);
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                continue;
            }
            println!(
                "1211 glass {path} {} group {} ({} indices): kept for the glass pass, vs key {} ps key {}, maps {:?}, b4 {:?}",
                m.name, g.group, g.index_count, g.vs_key(), g.ps_key(), maps, g.cb4_rows()
            );
            groups.push(GlassGroupCpu { first_index: g.first_index, index_count: g.index_count, maps, cb4: g.cb4_rows(), vs_key: g.vs_key(), ps_key: g.ps_key() });
        }
        if groups.is_empty() {
            return Ok(None);
        }
        Ok(Some(GlassMesh { name: m.name.clone(), raw20: raw20()?, indices: m.indices.clone().into(), groups, layer: m.render_layer }))
    }
}

impl ModelGlass {
    /// Named-pose rows (`rows` by mesh name) put into the glass meshes, as `named_pose` does for the Standard ones.
    pub(super) fn posed(&self, rows: &[(String, Vec<u8>)]) -> Result<Self> {
        let mut meshes = self.meshes.clone();
        for mesh in &mut meshes {
            if let Some((_, r)) = rows.iter().find(|(n, _)| *n == mesh.name) {
                need(r.len() == mesh.raw20.len(), &format!("{} glass pose variant row count", mesh.name))?;
                mesh.raw20 = r.clone();
            }
        }
        Ok(Self { meshes, gpu: None })
    }
    /// Takes the binding out; the next [`Self::bind`] makes it again.
    pub(super) fn unbind(&mut self) -> Self {
        Self { gpu: self.gpu.take(), ..Default::default() }
    }
    /// Binds the glass groups with the inputs of the model's Standard bind (`gpu`), or drops them on failure.
    pub(super) fn bind(&mut self, device: &wgpu::Device, ring: &BankRing, lights: &[wgpu::Buffer; 3], gpu: &ActorGpu, donor_images: &[(u32, wgpu::TextureView)], views: &[(String, wgpu::TextureView)], path: &str) {
        use wgpu::util::DeviceExt;
        self.gpu = None;
        if self.meshes.is_empty() {
            return;
        }
        let source = Arc::new(GlassSource { ring: ring.buffer.clone(), source: gpu._source_buffer.clone(), root16: gpu.root16.clone(), lights: lights.clone(), donor_images: donor_images.to_vec() });
        let mut buffers = vec![];
        let mut materials = vec![];
        for mesh in &self.meshes {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 glass raw20"), contents: &mesh.raw20, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST });
            let ib_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 glass indices"), contents: &ib_bytes, usage: wgpu::BufferUsages::INDEX });
            buffers.push((vb, ib));
            let mut per = vec![];
            for g in &mesh.groups {
                let mut cb4 = vec![0u8; 1536];
                for (i, v) in g.cb4.iter().flatten().enumerate() {
                    cb4[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                let cb4 = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1211 glass b4"), contents: &cb4, usage: wgpu::BufferUsages::UNIFORM });
                let mut images = vec![];
                for (slot, p) in &g.maps {
                    match views.iter().find(|(q, _)| q == p) {
                        Some((_, v)) => images.push((*slot, v.clone())),
                        None => {
                            println!("1211 glass {path} {}: WITHHELD (map {p} not uploaded)", mesh.name);
                            return;
                        }
                    }
                }
                per.push(Arc::new(GlassMaterialGpu { vs_key: g.vs_key, ps_key: g.ps_key, cb4, images, label: format!("{path} {} @{}", mesh.name, g.first_index) }));
            }
            materials.push(per);
        }
        self.gpu = Some(GlassGpu { buffers, materials, source });
    }
    /// Queue this frame's glass draws of one staged instance (`mask`: its render-layer mask, `u32::MAX` = all).
    pub(super) fn queue(&self, root0: u32, frame: u32, mask: u32) {
        let Some(g) = &self.gpu else { return };
        if !CONSUMER.load(Ordering::Relaxed) {
            return;
        }
        for (mi, mesh) in self.meshes.iter().enumerate() {
            if mask != u32::MAX && mesh.layer & mask == 0 {
                continue;
            }
            let (vb, ib) = &g.buffers[mi];
            for (gi, grp) in mesh.groups.iter().enumerate() {
                push(GlassDraw {
                    vb: vb.clone(),
                    ib: ib.clone(),
                    first: grp.first_index,
                    count: grp.index_count,
                    material: g.materials[mi][gi].clone(),
                    source: g.source.clone(),
                    root0,
                    frame,
                    mirrored: false,
                });
            }
        }
    }
    /// Writes CPU-posed rows of a glass mesh into its bound vertex buffer (held skinned items). Some(written) when
    /// `name` is a glass mesh.
    pub(super) fn write_vertices(&self, queue: &wgpu::Queue, name: &str, bytes: &[u8]) -> Option<Result<()>> {
        let i = self.mesh_index(name)?;
        Some(self.write_index(queue, i, bytes))
    }
    /// The glass mesh named `name` (glass2: resolved once for indexed held-item writes).
    pub fn mesh_index(&self, name: &str) -> Option<usize> {
        self.meshes.iter().position(|m| m.name == name)
    }
    /// Writes CPU-posed rows into the bound vertex buffer of glass mesh `i` (nothing while unbound).
    pub(super) fn write_index(&self, queue: &wgpu::Queue, i: usize, bytes: &[u8]) -> Result<()> {
        let queue = crate::map_actor::FrameQueue(queue);
        include!("glass_write_index.in")
    }
}

/// Whether a mesh has a GlassMaterial group the glass pass may keep.
pub(super) fn has_glass(m: &d2r_assets::model::Mesh) -> bool {
    glass_on() && m.groups.iter().any(|g| g.technique.as_deref() == Some(d2r_map::generation::window_packets::glass::GLASS))
}

/// The raw20 rows of an object mesh, exactly as the loaders made them before (`pre`: CPU-posed rows of a skinned
/// mesh). `glass_only` (every Standard group refused, kept only for its glass): a mesh without rows is reported and
/// passed over (None) instead of failing the model, as before when such a mesh was skipped.
pub(super) fn mesh_rows(path: &str, m: &d2r_assets::model::Mesh, bind: bool, pre: Option<&Vec<u8>>, glass_only: bool) -> Result<Option<Vec<u8>>> {
    let rows = (|| -> Result<Vec<u8>> {
        need(!m.skinned || bind || pre.is_some(), &format!("{path} {}: static mesh", m.name))?;
        if let Some(rows) = pre {
            need(rows.len() == m.vertices.len() * 20, &format!("{path} {}: posed raw20 rows", m.name))?;
            Ok(rows.clone())
        } else {
            object_raw20(path, m)
        }
    })();
    match rows {
        Ok(r) => Ok(Some(r)),
        Err(e) if glass_only => {
            println!("1211 glass {path} {}: WITHHELD (no raw20 rows: {e:?})", m.name);
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

impl ModelGlass {
    /// Load receipt: the kept glass meshes and groups.
    pub fn receipt(&self) -> Value {
        self.meshes
            .iter()
            .map(|m| json!({"mesh": m.name, "vertices": m.raw20.len() / 20, "groups": m.groups.iter().map(|g| json!({"first": g.first_index, "count": g.index_count, "vs_key": g.vs_key, "ps_key": g.ps_key, "maps": g.maps, "b4": g.cb4})).collect::<Vec<_>>()}))
            .collect::<Vec<_>>()
            .into()
    }
    /// Whether the glass groups are bound (tests and receipts).
    pub fn bound(&self) -> bool {
        self.gpu.is_some()
    }
    /// Pose-variant rows of a glass mesh: the CPU copy and, when bound, the vertex buffer. Some when `name` is a glass
    /// mesh.
    pub(super) fn write_rows(&mut self, queue: &wgpu::Queue, name: &str, bytes: &[u8]) -> Option<Result<()>> {
        let i = self.meshes.iter().position(|m| m.name == name)?;
        if bytes.len() != self.meshes[i].raw20.len() {
            return Some(Err(bad("posed raw20 size of the glass variant mesh")));
        }
        self.meshes[i].raw20.copy_from_slice(bytes);
        Some(self.write_vertices(queue, name, bytes).unwrap_or(Ok(())))
    }
}
