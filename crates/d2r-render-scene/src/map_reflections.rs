//! Streamed-map reflections (893): the original PPR (projected planar
//! reflection) pass per frame over the streamed windows.
//!
//! The original terrain PS (6bf62d4e) has no screen-space or planar reflection
//! input. Its specular combines split-sum IBL (t34 cube, t37 DFG) and direct
//! lights. Its second target o1 carries the
//! view-space octahedral normal (xy) and roughness (w). The original PPR family
//! consumes exactly that target after the opaque passes:
//!   1. `vs/ps_linearize_depth` (9f6f7828 / a6c75b5d): D32 -> t38 normalized linear depth;
//!   2. `cs_ppr_init_buffer_c` (ca20b1fa): projection hash buffer <- 0xffffffff;
//!   3. `cs_ppr_projection_c` (b27ad692): per pixel, reflect the world point about every
//!      CB13 plane, reproject, `atomic_umin` the packed source offset;
//!   4. `vs_fullscreen_v` (1564f4db) + `ps_ppr_reflection_p` (bd5584a7): pixels with
//!      roughness < 0.2 on a plane (|y - plane.y| < 0.6) add Fresnel(t37) x reflected colour.
//! CB13 comes from the original collector over the reflective planes of the
//! placed models (`d2r_map::reflective_planes`): in the streamed region every
//! terrain model and the room ground carry a y = 0 plane, so the visible ground
//! merges into one rectangle at y = 0.15 and the original puddle layer
//! (roughness 0.14) receives planar reflections.
//!
//! Derived rows (labelled; their native producers are unresolved): the streamed
//! thin terrain bank leaves CB3[17..20], CB3[37], CB3[3].zw, CB10[1] zero and
//! CB10[53] = (1,0,0,0). They are derived per frame from the bank's current
//! camera rows: CB3[17..20] = inverse(projection) in the bank's view*reflectZ
//! space, CB3[37] = (P32, -P22, 0, 0), CB3[3].zw = 1/CB3[3].xy, CB10[1] = eye
//! (CB3[12].xyz), CB10[53] = (far-near, 1/(far-near), near, 0).
//! Depth (878d): the host draws the original reversed-Z (reversed infinite-far
//! projection, clear 0, GreaterEqual), so the original linearize program reads
//! the host D32 directly (lin = x / max(d - y, 1e-14) with CB3[37] = (near, 0));
//! the former d' = 1 - d adapter pass is gone. CB10[53] = the gameplay camera
//! linear-depth range (550, 1060) -> (510, 1/510, 550, 0) (research 910 item 2;
//! PPR depth is valid below 1060). Host binding adaptation: wgpu cannot filter a depth texture, so
//! t10 (D32 as unfilterable float) is read through a point sampler in place of
//! s0 linear wrap; the full-screen quad samples exact texel centres, where both
//! return the texel. s1 = original quality0 linear clamp, s3 = point clamp;
//! entity visibility for the collector = plane rectangle against the view frustum
//! (the native helper is unresolved).
//!
//! All six programs are product-prepared (iridia prepare_graphics_pair /
//! prepare_compute). The resolve PS reads its UAV u3 (projection hash) only
//! through ld_structured; the compiler admits that read-only fragment storage
//! transport since main 1b17d48c (894b), and u3 is bound exactly: offset 0,
//! 1920 x 1080 x 4 bytes, read-only storage.
use crate::map_streaming_gpu::{self as gpu, Key, Raw};
use crate::{Error, Result, need};
use d2r_map::reflective_planes::{self as rp, Collected, PlacedPlanes};
use d2r_map::renderer_prep::RendererPrepared;
use d2r_shader_iridia::{self as shader, resource_contract as rc};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Arc;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map reflections: {}", s.to_string()))
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Default output extent; 923 hosts pass theirs (`ReflectionPrograms::prepare_at`).
pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;
/// Original shader resources (CASC `data/hd/shaders/*.bin`, extracted copy).
pub const SHADER_SOURCE_ROOT: &str = "artifacts/rust-migration192/shader/corpus42/source";
/// (name, stage, path, resource sha256, resource bytes, offset, bytes, dxbc sha256).
type Prog = (&'static str, shader::Stage, &'static str, &'static str, u64, u64, u64, &'static str);
pub const LINEARIZE_VS: Prog = ("vs_linearize_depth", shader::Stage::Vertex, "data/hd/shaders/vs_linearize_depth.bin", "0a36c37e85e19eaeadfeb100218cf1ff6c8aa6657897ad26dc1fafa081c85208", 664, 236, 428, "9f6f7828122a9304bfe64533f473b68c9f55541b112061d34383f453c57bc964");
pub const LINEARIZE_PS: Prog = ("ps_linearize_depth", shader::Stage::Fragment, "data/hd/shaders/ps_linearize_depth.bin", "7fe8fc0867a3cd6b5c10c9c8707f520139dacacf0d0431096df57d470694ff9c", 864, 236, 628, "a6c75b5d63a38c94900d2a716d6382b0df9e3e9a7b68e98fd49b36474d91f5d2");
pub const INIT_CS: Prog = ("cs_ppr_init_buffer_c", shader::Stage::Compute, "data/hd/shaders/cs_ppr_init_buffer_c.bin", "683e61ef0c719bab31f1c99fca137b14cb07caa7042b7002e4d02b637fee90e8", 708, 236, 472, "ca20b1fa923aa15d586c12a3192574a5a22583f0ec7228dd7fb46ab9c66c1009");
pub const PROJECTION_CS: Prog = ("cs_ppr_projection_c", shader::Stage::Compute, "data/hd/shaders/cs_ppr_projection_c.bin", "b5fb316370f62698cc9ec092c363f55b6ab990c50ce691513cce45af44ac9739", 5784, 236, 5548, "b27ad6927cc33a1f82d066536653ef5cecf9bde6cd091a603e71549475650fa9");
pub const FULLSCREEN_VS: Prog = ("vs_fullscreen_v", shader::Stage::Vertex, "data/hd/shaders/vs_fullscreen_v.bin", "a266bd1a1ca6e1822b5841168b2ef518ffc2e87be2942f0e96713bc333195742", 720, 236, 484, "1564f4db2b4f0b7dab1e4348b36a414f6c68ad8503775bc74b14b5af86c3e302");
pub const REFLECTION_PS: Prog = ("ps_ppr_reflection_p", shader::Stage::Fragment, "data/hd/shaders/ps_ppr_reflection_p.bin", "9aa728f9a2ab61056ba1fe0222a5858bd8feee08b184dede7c5a194473f562e4", 9356, 236, 9120, "bd5584a7a102bdd1e12fbffab23ad5a0c7a17473bb2569a9e689f7270b8f05c7");
pub const PROFILE: &str = "original-ppr893-streamed-map-v1";

fn source(root: &Path, p: &Prog) -> Result<shader::SourceShader> {
    let id = shader::SourceIdentity { path: p.2.into(), resource_sha256: p.3.into(), resource_bytes: p.4, offset: p.5, byte_count: p.6, dxbc_sha256: p.7.into(), stage: p.1 };
    shader::extract_original(&id, |path| Ok(d2r_assets::gamefiles::read_under(&root.join(SHADER_SOURCE_ROOT), path)?)).map_err(bad)
}

/// Destination namespace inside one stage group: CB r, SRV 16+r, UAV 80+r, sampler 96+r.
fn binding(class: rc::RegisterClass, register: u32) -> u32 {
    match class {
        rc::RegisterClass::ConstantBuffer => register,
        rc::RegisterClass::ShaderResource => 16 + register,
        rc::RegisterClass::UnorderedAccess => 80 + register,
        rc::RegisterClass::Sampler => 96 + register,
    }
}
/// One declared original resource and its host binding.
#[derive(Clone, Debug)]
pub struct Decl {
    pub class: rc::RegisterClass,
    pub register: u32,
    pub cb_bytes: u64,
    pub group: u32,
    pub binding: u32,
    /// UAV access from the source inventory ("read", "write", "read_write").
    pub access: String,
}
/// Caller contract from the actual source inventory (every declaration bound).
fn contract(s: &shader::SourceShader, group: u32, extent: [u32; 2]) -> Result<(rc::CallerContract, Vec<Decl>)> {
    let inv = shader::inspect_source(s).map_err(bad)?;
    let mut resources = vec![];
    let mut decls = vec![];
    for r in inv.interface["resources"].as_array().ok_or_else(|| bad("source resource inventory"))? {
        let reg = &r["provenance"]["d3d"];
        let register = reg["register"].as_u64().ok_or_else(|| bad("register"))? as u32;
        need(reg["space"] == 0 && r["count"] == 1, "PPR source resource space/array")?;
        let k = &r["kind"];
        let mut uav_access = String::new();
        let (class, resource, cb_bytes) = match reg["class"].as_str().unwrap_or("") {
            "constant_buffer" => {
                let size = k["constant_buffer"]["layout"]["size"].as_u64().ok_or_else(|| bad("CB size"))?;
                (rc::RegisterClass::ConstantBuffer, rc::ResourceContractKind::ConstantBuffer { bound_bytes: size as u32 }, size)
            }
            "shader_resource" => {
                let t = &k["texture"];
                need(t["dim"] == "d2" && t["arrayed"] != true && t["multisampled"] != true && t["sample"] == "float", "PPR SRVs are 2D float textures")?;
                (rc::RegisterClass::ShaderResource, rc::ResourceContractKind::Texture { dimension: "d2".into(), arrayed: false, multisampled: false, sample: "float".into() }, 0)
            }
            "sampler" => {
                let comparison = k["sampler"]["comparison"].as_bool().unwrap_or(false);
                need(!comparison, "PPR samplers are ordinary")?;
                (rc::RegisterClass::Sampler, rc::ResourceContractKind::Sampler { comparison }, 0)
            }
            "unordered_access" => {
                let stride = k["storage"]["target"]["buffer"]["structured"]["stride"].as_u64().ok_or_else(|| bad(format!("UAV shape {k}")))?;
                let access = k["storage"]["access"].as_str().ok_or_else(|| bad("UAV access"))?.to_owned();
                uav_access = access.clone();
                need(stride == 4, "PPR hash buffer stride 4")?;
                // One u32 per output pixel (the CS/PS index the hash by the CB3[0] viewport).
                let n = u64::from(extent[0]) * u64::from(extent[1]);
                let view = rc::BufferView { source_first_element: 0, source_num_elements: n, source_stride_bytes: 4, source_resource_bytes: n * 4 };
                (rc::RegisterClass::UnorderedAccess, rc::ResourceContractKind::StorageBuffer { access, stride_bytes: 4, view }, 0)
            }
            c => return Err(bad(format!("unsupported PPR source resource class {c}{register}"))),
        };
        let b = binding(class, register);
        resources.push(rc::ResourceContract { class, register, space: 0, count: 1, group, binding: b, resource });
        decls.push(Decl { class, register, cb_bytes, group, binding: b, access: uav_access });
    }
    Ok((rc::CallerContract { revision: rc::RESOURCE_REVISION.into(), resources }, decls))
}
fn target(compute: bool) -> shader::TargetContract {
    shader::TargetContract {
        revision: "d2r-iridia50-target-v1".into(),
        backend: "dx12".into(),
        max_bind_groups: 3,
        max_bindings_per_bind_group: 128,
        max_uniform_buffer_binding_size: 1536,
        max_storage_buffer_binding_size: 134_217_728,
        compute: compute.then_some(shader::ComputeLimits { max_invocations_per_workgroup: 256, max_workgroup_size: [256, 256, 64], max_workgroup_storage_size: 16384 }),
    }
}
fn draw() -> shader::stage_link::DrawContract {
    shader::stage_link::DrawContract { revision: shader::stage_link::DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 }
}

/// Prepared original PPR programs (once, off the frame loop).
pub struct ReflectionPrograms {
    pub linearize: shader::PreparedGraphics,
    pub init: shader::PreparedShader,
    pub projection: shader::PreparedShader,
    /// vs_fullscreen_v + ps_ppr_reflection_p (u3 read-only fragment storage transport).
    pub resolve: shader::PreparedGraphics,
    pub decls: [Vec<Decl>; 6],
    pub receipt: serde_json::Value,
    /// 923: output extent the u0/u3 hash view was prepared for.
    pub extent: [u32; 2],
}
impl ReflectionPrograms {
    pub fn prepare(root: &Path) -> Result<Arc<Self>> {
        Self::prepare_at(root, [WIDTH, HEIGHT])
    }
    /// 923: programs whose exact u0/u3 hash view covers `extent` (w*h*4 bytes).
    pub fn prepare_at(root: &Path, extent: [u32; 2]) -> Result<Arc<Self>> {
        need(extent[0] != 0 && extent[1] != 0 && u64::from(extent[0]) * u64::from(extent[1]) <= 65535 * 128, "PPR extent within one 1D dispatch of 128-thread groups")?;
        let [lvs, lps, ics, pcs, fvs, rps] = [LINEARIZE_VS, LINEARIZE_PS, INIT_CS, PROJECTION_CS, FULLSCREEN_VS, REFLECTION_PS].map(|p| source(root, &p));
        let (lvs, lps, ics, pcs, fvs, rps) = (lvs?, lps?, ics?, pcs?, fvs?, rps?);
        let (lvc, lvd) = contract(&lvs, 0, extent)?;
        let (lpc, lpd) = contract(&lps, 1, extent)?;
        let (icc, icd) = contract(&ics, 0, extent)?;
        let (pcc, pcd) = contract(&pcs, 0, extent)?;
        let (fvc, fvd) = contract(&fvs, 0, extent)?;
        let (rpc, rpd) = contract(&rps, 1, extent)?;
        let linearize = shader::prepare_graphics_pair(&format!("{PROFILE}-linearize"), &lvs, &lps, &lvc, &lpc, &draw(), &target(false), None).map_err(bad)?;
        let init = shader::prepare_compute(&format!("{PROFILE}-init"), &ics, &icc, &target(true)).map_err(bad)?;
        let projection = shader::prepare_compute(&format!("{PROFILE}-projection"), &pcs, &pcc, &target(true)).map_err(bad)?;
        let resolve = shader::prepare_graphics_pair(&format!("{PROFILE}-resolve"), &fvs, &rps, &fvc, &rpc, &draw(), &target(false), None).map_err(bad)?;
        let u3 = rpd.iter().find(|d| d.class == rc::RegisterClass::UnorderedAccess).ok_or_else(|| bad("resolve PS u3"))?;
        need(u3.register == 3 && u3.access == "read", "resolve PS u3 is read-only (ld_structured only)")?;
        for p in [&init, &projection] {
            p.validate_artifact().map_err(bad)?;
        }
        linearize.validate_artifact().map_err(bad)?;
        resolve.validate_artifact().map_err(bad)?;
        let kinds = |p: &shader::PreparedShader| serde_json::json!({"payload":p.payload().kind(),"payload_sha256":p.identity().payload_bytes_sha256}); // the stored digest
        let list: Vec<serde_json::Value> = [LINEARIZE_VS, LINEARIZE_PS, INIT_CS, PROJECTION_CS, FULLSCREEN_VS, REFLECTION_PS].iter().map(|p| serde_json::json!({"name":p.0,"path":p.2,"dxbc_sha256":p.7})).collect();
        let receipt = serde_json::json!({
            "programs": list,
            "linearize": [kinds(&linearize.vertex), kinds(&linearize.fragment)],
            "init": kinds(&init), "projection": kinds(&projection),
            "resolve": [kinds(&resolve.vertex), kinds(&resolve.fragment)],
            "resolve_u3": {"transport": resolve.fragment.manifest()["storage_buffer_transport"].clone(), "binding": format!("exact: offset 0, {}x{}x4 bytes, read-only storage", extent[0], extent[1])},
            "adapter_revision": shader::ADAPTER_REVISION,
        });
        Ok(Arc::new(Self { linearize, init, projection, resolve, decls: [lvd, lpd, icd, pcd, fvd, rpd], receipt, extent }))
    }
}

fn module(device: &wgpu::Device, p: &shader::PreparedShader, label: &str) -> Result<wgpu::ShaderModule> {
    let source = match p.wgsl() {
        Ok(text) => wgpu::ShaderSource::Wgsl(text.to_owned().into()),
        Err(_) => wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(p.payload().module().map_err(bad)?)),
    };
    Ok(crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor { label: Some(label), source }))
}

// ------------------------------------------------------------ CPU frame rows

type M4 = [f32; 16];
fn rows(b: &[u8], at: usize) -> M4 {
    std::array::from_fn(|i| f32::from_le_bytes(b[at + i * 4..at + i * 4 + 4].try_into().unwrap()))
}
fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|i| (0..4).map(|k| a[(i / 4) * 4 + k] * b[k * 4 + i % 4]).sum())
}
fn inverse(m: &M4) -> Option<M4> {
    let m: [f64; 16] = m.map(f64::from);
    let mut a = [[0f64; 8]; 4];
    for r in 0..4 {
        for c in 0..4 {
            a[r][c] = m[r * 4 + c];
        }
        a[r][4 + r] = 1.;
    }
    for c in 0..4 {
        let p = (c..4).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        let d = a[c][c];
        for k in 0..8 {
            a[c][k] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                for k in 0..8 {
                    a[r][k] -= f * a[c][k];
                }
            }
        }
    }
    Some(std::array::from_fn(|i| a[i / 4][4 + i % 4] as f32))
}

/// Byte sizes of the original CB declarations bound by the PPR family.
pub const CB3_BYTES: usize = 38 * 16;
pub const CB10_BYTES: usize = 54 * 16;
/// Per-frame CB3/CB10/CB13 of the PPR family.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameRows {
    pub cb3: Vec<u8>,
    pub cb10: Vec<u8>,
    pub cb13: Vec<u8>,
    pub near_far: [f32; 2],
    pub eye: [f32; 3],
}

/// Number of active reflective planes encoded in `cb13` (row 90.x i32 count).
pub fn cb13_plane_count(cb13: &[u8]) -> usize {
    let at = rp::CAPACITY * rp::RECORD_BYTES;
    if cb13.len() < at + 4 {
        return 0;
    }
    i32::from_le_bytes(cb13[at..at + 4].try_into().unwrap()).max(0) as usize
}

/// Pure fast-path gate: skip all PPR passes when zero reflective planes are active.
pub fn should_skip_ppr_encode(planes_empty: bool) -> bool {
    planes_empty
}

impl FrameRows {
    /// Number of active reflective planes in this frame's `cb13`.
    pub fn plane_count(&self) -> usize {
        cb13_plane_count(&self.cb13)
    }
    /// Whether zero reflective planes were collected for this frame.
    pub fn is_empty(&self) -> bool {
        self.plane_count() == 0
    }
}
fn put(b: &mut [u8], row: usize, v: [f32; 4]) {
    for (i, x) in v.iter().enumerate() {
        b[row * 16 + i * 4..row * 16 + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
fn get(b: &[u8], row: usize) -> [f32; 4] {
    std::array::from_fn(|i| f32::from_le_bytes(b[row * 16 + i * 4..row * 16 + i * 4 + 4].try_into().unwrap()))
}
/// Frame rows from the current (setter-staged) 28-root terrain bank: PS CB3 =
/// root 17, PS CB10 = root 24. See module docs for the derived rows.
pub fn frame_rows(bank: &[u8], planes: &Collected) -> Result<FrameRows> {
    need(bank.len() == 28 * 1536, "whole 28-root terrain bank")?;
    let mut cb3 = bank[17 * 1536..17 * 1536 + CB3_BYTES].to_vec();
    let mut cb10 = bank[24 * 1536..24 * 1536 + CB10_BYTES].to_vec();
    let iv = rows(&cb3, 9 * 16);
    let vp = rows(&cb3, 21 * 16);
    // f64 product: the f32 rows carry translations of ~2000 units.
    let p: M4 = {
        let (a, b) = (iv.map(f64::from), vp.map(f64::from));
        std::array::from_fn(|i| (0..4).map(|k| a[(i / 4) * 4 + k] * b[k * 4 + i % 4]).sum::<f64>() as f32)
    };
    let ortho = p[11].abs() < 1e-3 && (p[15] - 1.).abs() < 1e-2; // Orthographic gameplay camera
    need(ortho || (p[11] + 1.).abs() < 1e-3 && p[15].abs() < 1e-2, "perspective projection with w = -z (view*reflectZ space)")?;
    let ip = inverse(&p).ok_or_else(|| bad("singular projection"))?;
    for r in 0..4 {
        put(&mut cb3, 17 + r, [ip[r * 4], ip[r * 4 + 1], ip[r * 4 + 2], ip[r * 4 + 3]]);
    }
    let (p22, p32) = (p[10], p[14]);
    // The original linearize, lin = x / max(d - y, 1e-14), only accepts reversed depth (d > y).
    // 878d host: reversed infinite-far (w = -z space: d = P32 / z, P22 = 0) -> CB3[37] = (near, 0).
    if ortho {
        put(&mut cb3, 37, crate::camera::ORTHO_DEPTH_ROW); // Original orthographic row (SOURCE near 10 / far 10000)
    } else {
        need(p22.abs() < 1e-6 && p32 > 0., "reversed-Z bank camera (the original linearize refuses forward depth)")?;
        put(&mut cb3, 37, [p32, 0., 0., 0.]);
    }
    let s = get(&cb3, 3);
    need(s[0] != 0. && s[1] != 0., "viewport uv scale CB3[3].xy")?;
    put(&mut cb3, 3, [s[0], s[1], 1. / s[0], 1. / s[1]]);
    // CB10[53] = the gameplay camera linear-depth range (910 item 2), not projection planes.
    let (near, far) = crate::zoom_depth::range(); // = GAMEPLAY_LINEAR_DEPTH_RANGE at the original distance
    need(near.is_finite() && far.is_finite() && near > 0. && far > near, "finite positive depth range")?;
    put(&mut cb10, 53, crate::map_terrain::cb10_53((near, far)));
    let e = get(&cb3, 12);
    put(&mut cb10, 1, [e[0], e[1], e[2], 0.]);
    Ok(FrameRows { cb3, cb10, cb13: rp::cb13_bytes(planes), near_far: [near, far], eye: [e[0], e[1], e[2]] })
}

/// loadperf Report 89: zero-alloc stack `clip` array in `rectangle_visible`, dirty-checked
/// `cb13` write in `MapReflections::write`, and cached `g2` frame bind groups in `LavaPass`
/// and `WaterPass` (eliminating per-frame `device.create_bind_group` in `enc_grass_refl`).
/// Off: `D2R_REFL_LAVA_FAST=0`.
pub const REFL_LAVA_FAST_ENV: &str = "D2R_REFL_LAVA_FAST";
pub fn refl_lava_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(REFL_LAVA_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Collector visibility proposal (HYP): the plane rectangle's world corners at
/// y = 0 are not all outside one clip plane of `view_projection` (row vectors).
pub fn rectangle_visible(vp: &M4, e: &PlacedPlanes) -> bool {
    if refl_lava_fast_on() {
        e.planes.iter().any(|s| {
            let (lo, hi) = rp::corners(e, s);
            let pts = [[lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]], [lo[0], hi[1], hi[2]], [hi[0], hi[1], hi[2]]];
            let clip: [[f32; 4]; 4] = std::array::from_fn(|k| {
                let p = pts[k];
                [
                    p[0] * vp[0] + p[1] * vp[4] + p[2] * vp[8] + vp[12],
                    p[0] * vp[1] + p[1] * vp[5] + p[2] * vp[9] + vp[13],
                    p[0] * vp[2] + p[1] * vp[6] + p[2] * vp[10] + vp[14],
                    p[0] * vp[3] + p[1] * vp[7] + p[2] * vp[11] + vp[15],
                ]
            });
            !(clip.iter().all(|c| c[0] < -c[3])
                || clip.iter().all(|c| c[0] > c[3])
                || clip.iter().all(|c| c[1] < -c[3])
                || clip.iter().all(|c| c[1] > c[3])
                || clip.iter().all(|c| c[2] < 0.)
                || clip.iter().all(|c| c[2] > c[3]))
        })
    } else {
        e.planes.iter().any(|s| {
            let (lo, hi) = rp::corners(e, s);
            let pts = [[lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]], [lo[0], hi[1], hi[2]], [hi[0], hi[1], hi[2]]];
            let clip: Vec<[f32; 4]> = pts.iter().map(|p| std::array::from_fn(|c| p[0] * vp[c] + p[1] * vp[4 + c] + p[2] * vp[8 + c] + vp[12 + c])).collect();
            let out = |f: &dyn Fn(&[f32; 4]) -> bool| clip.iter().all(|c| f(c));
            !(out(&|c| c[0] < -c[3]) || out(&|c| c[0] > c[3]) || out(&|c| c[1] < -c[3]) || out(&|c| c[1] > c[3]) || out(&|c| c[2] < 0.) || out(&|c| c[2] > c[3]))
        })
    }
}
/// Per-frame collection over the census placements with the visibility proposal.
pub fn collect_frame(placed: &[PlacedPlanes], bank: &[u8]) -> Result<Collected> {
    need(bank.len() == 28 * 1536, "whole 28-root terrain bank")?;
    let vp = rows(bank, 17 * 1536 + 21 * 16);
    rp::collect(placed.iter(), |e| rectangle_visible(&vp, e)).map_err(bad)
}

/// Uploaded original t37 (split-sum DFG LUT) of a bound streamed window.
pub fn dfg_view(uploaded: &gpu::UploadedWindow, source: &RendererPrepared) -> Result<wgpu::TextureView> {
    let facts = crate::map_terrain::check_source(source)?;
    let id = facts.images.iter().find(|(s, _)| *s == 37).map(|(_, i)| i.clone()).ok_or_else(|| bad("t37 image"))?;
    let handles = uploaded.source_handles(source).map_err(bad)?;
    let raw = handles.resources().find(|(k, _)| **k == Key::Texture(id.clone())).map(|(_, r)| r).ok_or_else(|| bad("uploaded t37 absent"))?;
    let Raw::Texture(t) = raw else { return Err(bad("t37 role")) };
    Ok(t.create_view(&Default::default()))
}

// ------------------------------------------------------------------- GPU

/// Source host full-screen quad (x, y, z, u, v) x 6.
const QUAD: [f32; 30] = [-1., 1., 0., 0., 0., 1., 1., 0., 1., 0., -1., -1., 0., 0., 1., -1., -1., 0., 0., 1., 1., 1., 0., 1., 0., 1., -1., 0., 1., 1.];

#[derive(Default)]
struct LastRows {
    cb3: Vec<u8>,
    cb10: Vec<u8>,
    cb13: Vec<u8>,
}

/// GPU state of the PPR family for one target set.
pub struct MapReflections {
    lin_pipeline: wgpu::RenderPipeline,
    init_pipeline: wgpu::ComputePipeline,
    proj_pipeline: wgpu::ComputePipeline,
    resolve_pipeline: wgpu::RenderPipeline,
    lin_groups: [wgpu::BindGroup; 2],
    init_group: wgpu::BindGroup,
    proj_group: wgpu::BindGroup,
    resolve_groups: [wgpu::BindGroup; 2],
    /// Resolve PS group with t43 = HDR pair target 0 / 1 (no copy).
    resolve_pair: Option<([wgpu::BindGroup; 2], u64)>,
    cb3: wgpu::Buffer,
    cb10: wgpu::Buffer,
    cb13: wgpu::Buffer,
    hash: wgpu::Buffer,
    linear: wgpu::Texture,
    linear_v: wgpu::TextureView,
    scene: wgpu::Texture,
    quad: wgpu::Buffer,
    pub receipt: serde_json::Value,
    extent: [u32; 2],
    last_rows: std::sync::Mutex<LastRows>,
    active_planes: std::sync::atomic::AtomicUsize,
}

struct Bind<'a> {
    cb3: &'a wgpu::Buffer,
    cb10: &'a wgpu::Buffer,
    cb13: &'a wgpu::Buffer,
    hash: &'a wgpu::Buffer,
    /// (register, view, filterable)
    textures: Vec<(u32, &'a wgpu::TextureView, bool)>,
    /// (register, sampler, filtering)
    samplers: Vec<(u32, &'a wgpu::Sampler, bool)>,
}
fn layout_and_group(device: &wgpu::Device, decls: &[Decl], vis: wgpu::ShaderStages, b: &Bind, label: &str) -> Result<(wgpu::BindGroupLayout, wgpu::BindGroup)> {
    let mut le = vec![];
    let mut ge = vec![];
    for d in decls {
        let (ty, res) = match d.class {
            rc::RegisterClass::ConstantBuffer => {
                let buf = match d.register {
                    3 => b.cb3,
                    10 => b.cb10,
                    13 => b.cb13,
                    r => return Err(bad(format!("unbound PPR CB{r}"))),
                };
                need(buf.size() >= d.cb_bytes, "CB buffer covers the original declaration")?;
                (wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(d.cb_bytes) }, buf.as_entire_binding())
            }
            // Exact u0/u3 view: offset 0, extent w x h x 4 bytes (the caller contract's BufferView; 1162: the minimum is the buffer prepared for the extent, not the 1920x1080 default, so render extents below 1080p bind).
            rc::RegisterClass::UnorderedAccess => (
                wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: d.access == "read" }, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(b.hash.size()) },
                wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: b.hash, offset: 0, size: wgpu::BufferSize::new(b.hash.size()) }),
            ),
            rc::RegisterClass::ShaderResource => {
                let (_, v, f) = b.textures.iter().find(|t| t.0 == d.register).ok_or_else(|| bad(format!("unbound PPR t{}", d.register)))?;
                (wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: *f }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, wgpu::BindingResource::TextureView(v))
            }
            rc::RegisterClass::Sampler => {
                let (_, s, f) = b.samplers.iter().find(|t| t.0 == d.register).ok_or_else(|| bad(format!("unbound PPR s{}", d.register)))?;
                (wgpu::BindingType::Sampler(if *f { wgpu::SamplerBindingType::Filtering } else { wgpu::SamplerBindingType::NonFiltering }), wgpu::BindingResource::Sampler(s))
            }
        };
        le.push(wgpu::BindGroupLayoutEntry { binding: d.binding, visibility: vis, ty, count: None });
        ge.push(wgpu::BindGroupEntry { binding: d.binding, resource: res });
    }
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries: &le });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(label), layout: &layout, entries: &ge });
    Ok((layout, group))
}

/// Bytes of the projection hash (u0 of the projection CS, u3 of the resolve PS) at the default extent.
pub const HASH_BYTES: u64 = (WIDTH * HEIGHT * 4) as u64;
/// 923: projection hash bytes at an output extent (one u32 per pixel).
pub fn hash_bytes(extent: [u32; 2]) -> u64 {
    u64::from(extent[0]) * u64::from(extent[1]) * 4
}
impl MapReflections {
    /// t38/t43/D32 are sampled by filtering original samplers on R32Float targets.
    pub fn required_features() -> wgpu::Features {
        wgpu::Features::FLOAT32_FILTERABLE
    }
    /// `normal` = terrain o1 target (Rgba16Float), `depth` = the host reversed-Z D32 after the
    /// opaque passes (TEXTURE_BINDING), `dfg` = original t37 of a bound window.
    pub fn new(device: &wgpu::Device, programs: &ReflectionPrograms, normal: &wgpu::TextureView, depth: &wgpu::TextureView, dfg: &wgpu::TextureView) -> Result<Self> {
        use wgpu::util::DeviceExt;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let ub = |size: usize, label| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let cb3 = ub(CB3_BYTES, "893 PPR CB3 (bank rows + derived)");
        let cb10 = ub(CB10_BYTES, "893 PPR CB10 (bank rows + derived)");
        let cb13 = ub(rp::CB13_BYTES, "893 PPR CB13 original collector");
        let hash = device.create_buffer(&wgpu::BufferDescriptor { label: Some("893 PPR projection hash u0/u3"), size: hash_bytes(programs.extent), usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let tex = |format, usage, label, class| {
            crate::rt_pool::texture(device, &wgpu::TextureDescriptor { label: Some(label), size: wgpu::Extent3d { width: programs.extent[0], height: programs.extent[1], depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, texture_binding_view_dimension: None, view_formats: &[] }, class)
        };
        let linear = tex(wgpu::TextureFormat::R32Float, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC, "893 t38 original linear depth", crate::rt_pool::Class::LinearDepth);
        let scene = tex(crate::formats::hdr_format(), wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING, "893 t43 pre-PPR HDR copy", crate::rt_pool::Class::HdrCopy);
        let (linear_v, scene_v) = (linear.create_view(&Default::default()), scene.create_view(&Default::default()));
        let sampler = |filter, label: &str| {
            let a = if label.contains("wrap") { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
            device.create_sampler(&wgpu::SamplerDescriptor { label: Some(label), address_mode_u: a, address_mode_v: a, address_mode_w: a, mag_filter: filter, min_filter: filter, mipmap_filter: if filter == wgpu::FilterMode::Linear { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest }, lod_min_clamp: 0., lod_max_clamp: 16., ..Default::default() })
        };
        let s0 = sampler(wgpu::FilterMode::Linear, "893 s0 original quality0 linear wrap");
        let s1 = sampler(wgpu::FilterMode::Linear, "893 s1 original quality0 linear clamp");
        let s3 = sampler(wgpu::FilterMode::Nearest, "893 s3 original quality0 point clamp");
        // HOST binding adaptation for t10 = D32 (not filterable in wgpu): point wrap in place of s0.
        let s0_depth = sampler(wgpu::FilterMode::Nearest, "893 s0 point wrap for the D32 t10 (host adaptation of linear wrap at texel centres)");
        let [lvd, lpd, icd, pcd, fvd, rpd] = &programs.decls;
        let base = |textures, samplers| Bind { cb3: &cb3, cb10: &cb10, cb13: &cb13, hash: &hash, textures, samplers };
        let vs = wgpu::ShaderStages::VERTEX;
        let fs = wgpu::ShaderStages::FRAGMENT;
        let cs = wgpu::ShaderStages::COMPUTE;
        // linearize: t10 = the host reversed-Z D32 (unfilterable float view), s0 -> point wrap (see docs).
        let (l0, g0) = layout_and_group(device, lvd, vs, &base(vec![], vec![]), "893 linearize VS")?;
        let depth_read = crate::scene_marks::depth_read_view(depth);
        let (l1, g1) = layout_and_group(device, lpd, fs, &base(vec![(10, &depth_read, false)], vec![(0, &s0_depth, false)]), "893 linearize PS")?;
        drop(s0);
        let (li, gi) = layout_and_group(device, icd, cs, &base(vec![], vec![]), "893 init CS")?;
        let (lp, gp) = layout_and_group(device, pcd, cs, &base(vec![(38, &linear_v, true)], vec![(3, &s3, true)]), "893 projection CS")?;
        // Resolve (product pair): VS group 0, PS group 1: CB3/10/13, t10 normal, t37 DFG, t38 linear,
        // t43 pre-PPR HDR copy, s1/s3, u3 projection hash (exact read-only view).
        let (r0, rg0) = layout_and_group(device, fvd, vs, &base(vec![], vec![]), "893 resolve VS")?;
        let (r1, rg1) = layout_and_group(device, rpd, fs, &base(vec![(10, normal, true), (37, dfg, true), (38, &linear_v, true), (43, &scene_v, true)], vec![(1, &s1, true), (3, &s3, true)]), "893 resolve PS")?;
        let resolve_groups = [rg0, rg1];
        // The same PS group with t43 = each HDR pair target.
        let resolve_pair = match crate::hdr_pair::views_gen() {
            Some(([p0, p1], pair_generation)) => {
                let (_, q0) = layout_and_group(device, rpd, fs, &base(vec![(10, normal, true), (37, dfg, true), (38, &linear_v, true), (43, &p0, true)], vec![(1, &s1, true), (3, &s3, true)]), "893 resolve PS (t43 = HDR pair 0)")?;
                let (_, q1) = layout_and_group(device, rpd, fs, &base(vec![(10, normal, true), (37, dfg, true), (38, &linear_v, true), (43, &p1, true)], vec![(1, &s1, true), (3, &s3, true)]), "893 resolve PS (t43 = HDR pair 1)")?;
                Some(([q0, q1], pair_generation))
            }
            None => None,
        };
        let pl = |ls: &[&wgpu::BindGroupLayout], label: &str| {
            let v: Vec<Option<&wgpu::BindGroupLayout>> = ls.iter().map(|l| Some(*l)).collect();
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &v, immediate_size: 0 })
        };
        let attrs = [wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 }, wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 3 }];
        let fullscreen = |g: &shader::PreparedGraphics, layout: &wgpu::PipelineLayout, format, label: &str| -> Result<wgpu::RenderPipeline> {
            let v = module(device, &g.vertex, label)?;
            let f = module(device, &g.fragment, label)?;
            Ok(device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: &v, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })] },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &f, entry_point: Some("main"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            }))
        };
        let lin_pipeline = fullscreen(&programs.linearize, &pl(&[&l0, &l1], "893 linearize layout"), wgpu::TextureFormat::R32Float, "893 original linearize depth")?;
        let resolve_pipeline = fullscreen(&programs.resolve, &pl(&[&r0, &r1], "893 resolve layout"), crate::formats::hdr_format(), "893 original PPR reflection")?;
        let compute = |p: &shader::PreparedShader, l: &wgpu::BindGroupLayout, label: &str| -> Result<wgpu::ComputePipeline> {
            let m = module(device, p, label)?;
            Ok(device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(label), layout: Some(&pl(&[l], label)), module: &m, entry_point: Some("main"), compilation_options: Default::default(), cache: None }))
        };
        let init_pipeline = compute(&programs.init, &li, "893 original cs_ppr_init_buffer_c")?;
        let proj_pipeline = compute(&programs.projection, &lp, "893 original cs_ppr_projection_c")?;
        let bytes: Vec<u8> = QUAD.iter().flat_map(|v| v.to_le_bytes()).collect();
        let quad = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("893 source host fullscreen quad 6x20B"), contents: &bytes, usage: wgpu::BufferUsages::VERTEX });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("PPR pipeline validation: {e}")));
        }
        let receipt = serde_json::json!({"programs": programs.receipt, "bindings": programs.decls.iter().map(|d| d.iter().map(|x| format!("{:?}{}->g{}b{}", x.class, x.register, x.group, x.binding)).collect::<Vec<_>>()).collect::<Vec<_>>()});
        Ok(Self {
            lin_pipeline,
            init_pipeline,
            proj_pipeline,
            resolve_pipeline,
            lin_groups: [g0, g1],
            init_group: gi,
            proj_group: gp,
            resolve_groups,
            resolve_pair,
            cb3,
            cb10,
            cb13,
            hash,
            linear,
            linear_v,
            scene,
            quad,
            receipt,
            extent: programs.extent,
            last_rows: std::sync::Mutex::new(LastRows::default()),
            active_planes: std::sync::atomic::AtomicUsize::new(0),
        })
    }
    pub fn write(&self, queue: &wgpu::Queue, r: &FrameRows) {
        let planes = r.plane_count();
        self.active_planes.store(planes, std::sync::atomic::Ordering::Relaxed);
        if refl_lava_fast_on() {
            let mut prev = self.last_rows.lock().unwrap_or_else(|p| p.into_inner());
            if prev.cb3.as_slice() != r.cb3.as_slice() {
                crate::frame_upload::write(queue, &self.cb3, 0, &r.cb3);
                prev.cb3.clear();
                prev.cb3.extend_from_slice(&r.cb3);
            }
            if prev.cb10.as_slice() != r.cb10.as_slice() {
                crate::frame_upload::write(queue, &self.cb10, 0, &r.cb10);
                prev.cb10.clear();
                prev.cb10.extend_from_slice(&r.cb10);
            }
            if planes > 0 && prev.cb13.as_slice() != r.cb13.as_slice() {
                crate::frame_upload::write(queue, &self.cb13, 0, &r.cb13);
                prev.cb13.clear();
                prev.cb13.extend_from_slice(&r.cb13);
            }
        } else {
            crate::frame_upload::write(queue, &self.cb3, 0, &r.cb3);
            crate::frame_upload::write(queue, &self.cb10, 0, &r.cb10);
            crate::frame_upload::write(queue, &self.cb13, 0, &r.cb13);
        }
    }
    /// Whether the most recently written frame rows contain zero active reflective planes.
    pub fn is_empty(&self) -> bool {
        self.active_planes.load(std::sync::atomic::Ordering::Relaxed) == 0
    }
    /// Diagnostic: the projection hash buffer (u32 per pixel, 0xffffffff = no reflection source).
    pub fn hash_buffer(&self) -> &wgpu::Buffer {
        &self.hash
    }
    pub fn linear_depth(&self) -> &wgpu::Texture {
        &self.linear
    }
    /// Cached default TextureView over `self.linear` (avoids creating 1-2 views per frame).
    pub fn linear_depth_view(&self) -> &wgpu::TextureView {
        &self.linear_v
    }
    /// Records only the linearize-depth pass into `self.linear_v` (for downstream consumers such
    /// as water or lava when zero planar reflection planes are visible).
    pub fn encode_linearize_only(&self, encoder: &mut wgpu::CommandEncoder, ts: Option<(&wgpu::QuerySet, u32)>) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("original linearize depth"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.linear_v,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: ts.map(|(q, i)| wgpu::RenderPassTimestampWrites {
                query_set: q,
                beginning_of_pass_write_index: Some(i),
                end_of_pass_write_index: Some(i + 1),
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.lin_pipeline);
        pass.set_bind_group(0, &self.lin_groups[0], &[]);
        pass.set_bind_group(1, &self.lin_groups[1], &[]);
        pass.set_vertex_buffer(0, self.quad.slice(..));
        pass.draw(0..6, 0..1);
    }
    /// Records linearize -> init -> projection -> HDR copy -> reflection into `hdr`.
    /// Short-circuits immediately with zero passes when zero reflective planes are active.
    /// `ts` = (query set, first index): writes 2 timestamps (start, end).
    pub fn encode(&self, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_v: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        need(hdr.format() == crate::formats::hdr_format() && [hdr.width(), hdr.height()] == self.extent && hdr.usage().contains(wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT), "output-extent Rgba16Float HDR for PPR copy/output")?;
        if should_skip_ppr_encode(self.is_empty()) {
            return Ok(());
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("893 original linearize depth"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &self.linear_v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: ts.map(|(q, i)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(i), end_of_pass_write_index: None }),
                ..Default::default()
            });
            pass.set_pipeline(&self.lin_pipeline);
            pass.set_bind_group(0, &self.lin_groups[0], &[]);
            pass.set_bind_group(1, &self.lin_groups[1], &[]);
            pass.set_vertex_buffer(0, self.quad.slice(..));
            pass.draw(0..6, 0..1);
        }
        {
            let groups = (self.extent[0] * self.extent[1]).div_ceil(128);
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("893 original PPR init+projection"), timestamp_writes: None });
            pass.set_pipeline(&self.init_pipeline);
            pass.set_bind_group(0, &self.init_group, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
            pass.set_pipeline(&self.proj_pipeline);
            pass.set_bind_group(0, &self.proj_group, &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        // With the HDR pair the resolve reads the current target as t43 and
        // writes the other one in full (full-screen quad, blend None), then flips; else the copy as before.
        let hdr_views = self.resolve_pair.as_ref().filter(|p| p.1 == crate::hdr_pair::generation()).map(|p| &p.0).zip(crate::hdr_pair::index_of(hdr)).and_then(|(g, i)| Some((&g[i], crate::hdr_pair::get(i ^ 1)?.1)));
        if hdr_views.is_none() {
            encoder.copy_texture_to_texture(hdr.as_image_copy(), self.scene.as_image_copy(), hdr.size());
        }
        {
            let out = hdr_views.as_ref().map_or(hdr_v, |p| &p.1);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("893 original PPR reflection resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: out, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: ts.map(|(q, i)| wgpu::RenderPassTimestampWrites { query_set: q, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(i + 1) }),
                ..Default::default()
            });
            pass.set_pipeline(&self.resolve_pipeline);
            for (i, g) in self.resolve_groups.iter().enumerate() {
                pass.set_bind_group(i as u32, g, &[]);
            }
            if let Some((g, _)) = &hdr_views {
                pass.set_bind_group(1, *g, &[]);
            }
            pass.set_vertex_buffer(0, self.quad.slice(..));
            pass.draw(0..6, 0..1);
        }
        if hdr_views.is_some() {
            crate::hdr_pair::flip();
        }
        Ok(())
    }
}

/// Receipt helper: sha256 of the CB13 bytes of a frame.
pub fn cb13_sha256(r: &FrameRows) -> String {
    hex(&Sha256::digest(&r.cb13))
}

#[cfg(test)]
#[path = "map_reflections_tests.rs"]
mod tests;

#[cfg(test)]
mod fast_path_tests {
    use super::*;

    #[test]
    fn empty_planes_short_circuit_ppr_encode() {
        let empty = rp::collect(std::iter::empty(), |_| true).unwrap();
        let cb13_empty = rp::cb13_bytes(&empty);
        assert_eq!(cb13_plane_count(&cb13_empty), 0);
        let rows_empty = FrameRows {
            cb3: vec![0u8; CB3_BYTES],
            cb10: vec![0u8; CB10_BYTES],
            cb13: cb13_empty,
            near_far: [550.0, 1060.0],
            eye: [0.0; 3],
        };
        assert!(rows_empty.is_empty());
        assert_eq!(rows_empty.plane_count(), 0);
        assert!(should_skip_ppr_encode(rows_empty.is_empty()));

        let plane = rp::SourcePlane {
            position: [0.0, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            size: [10.0, 0.0, 10.0],
        };
        let placed = rp::PlacedPlanes {
            record: "pond".into(),
            model: "pond.model".into(),
            translation: [0.0, 0.0, 0.0],
            scale: [1.0; 3],
            planes: vec![plane],
        };
        let non_empty = rp::collect([&placed], |_| true).unwrap();
        let cb13_non_empty = rp::cb13_bytes(&non_empty);
        assert_eq!(cb13_plane_count(&cb13_non_empty), 1);
        let rows_active = FrameRows {
            cb3: vec![0u8; CB3_BYTES],
            cb10: vec![0u8; CB10_BYTES],
            cb13: cb13_non_empty,
            near_far: [550.0, 1060.0],
            eye: [0.0; 3],
        };
        assert!(!rows_active.is_empty());
        assert_eq!(rows_active.plane_count(), 1);
        assert!(!should_skip_ppr_encode(rows_active.is_empty()));

        // Short or malformed cb13 safely reports zero planes.
        assert_eq!(cb13_plane_count(&[]), 0);
    }
}
