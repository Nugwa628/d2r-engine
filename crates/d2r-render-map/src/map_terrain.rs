//! Streamed original-Terrain draw domain (878).
//!
//! One admitted stage domain only: the SourceBank terrain mesh of each
//! uploaded streaming window, drawn with the original Terrain VS/HS/DS/PS.
//! The original hull shader has four raw 1.0 factors (fixed factor-1
//! triangles), so the Terrain53 factory composes VS+HS+DS into one vertex
//! stage that reads the original raw28 vertices and IB as storage. The pixel
//! stage is the Terrain53 source projection of the original PS.
//!
//! Standard models are admitted by `map_standard` (878b). Domains that are
//! NOT admitted stay explicit refusals (see [`refused_domains`]): Foliage23
//! and grass. Upload of those resources is not even requested
//! ([`gpu::UploadScope::OriginalTerrainAndStandardDomain`]).
//!
//! Explicit, labelled host policies:
//! - factor-1 domain corner basis order [2,0,1], zero bits 0 (same hypothesis
//!   the Terrain40 scene captures use; `ExplicitTerrainDomains40`);
//! - retained SourceBank sampler policy (s0 linear/wrap, s1 linear/clamp);
//! - empty light grid: the streamed windows carry zero point records and no
//!   player unit exists in this benchmark, so no light is invented;
//! - authored traversal camera: the windows' original captured orientation,
//!   projection and focus distance, translated along the path.
use crate::map_draw::{Frontier, OriginalPrograms, Program};
use crate::map_streaming_gpu::{self as gpu, BufferRole, Key, Raw, UploadedHandles};
use crate::standard_rock_component::{AuthoredFrame, patch_map_bank45};
use crate::{Error, Result, need};
use d2r_iridia_terrain::terrain_iridia as terrain_backend;
use d2r_map::renderer_prep::{self as src, PreparedToken, RendererPrepared};
use d2r_map::streaming::{Priority, Window};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map terrain: {}", s.to_string()))
}
fn rt(e: d2r_map::streaming_runtime::Error) -> Error {
    bad(e)
}
fn prep(e: src::Error) -> Error {
    bad(e)
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub const BANK_BYTES: usize = 28 * 1536;
/// Native extent of the retained packets and the default output extent.
pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;
/// 923: default output extent (= the packets' prepared extent).
pub const NATIVE_EXTENT: [u32; 2] = [WIDTH, HEIGHT];
/// Validates a runtime output extent for streamed map domains (`1..=4096` per axis, any aspect ratio).
pub fn check_output_extent(extent: [u32; 2]) -> Result<()> {
    src::check_runtime_extent(extent).map_err(prep)
}
/// Authentic Scene40 witness: a development check of the pixel projection only
/// (`D2R_TERRAIN_WITNESS=1`). No witness byte reaches the WGSL, the key or any
/// buffer (witness CPU test `tests/terrain_witness.rs`).
pub const TERRAIN_SCENE_WITNESS: &str = "artifacts/rust-migration192/iridia50/terrain53/AUTHENTIC-SCENE40.json";
/// Explicit switch for the Scene40 witness development check; never an implicit fallback.
pub const WITNESS_ENV: &str = "D2R_TERRAIN_WITNESS";
/// `true` only when `D2R_TERRAIN_WITNESS=1`.
pub fn witness_check() -> bool {
    std::env::var_os(WITNESS_ENV).is_some_and(|v| v == "1")
}
/// Pixel route label for logs and receipts.
pub fn pixel_route() -> &'static str {
    if witness_check() { "Scene40 witness development check (D2R_TERRAIN_WITNESS=1)" } else { "original sources only" }
}
const TERRAIN_SOURCE_ROOT: &str = "artifacts/synchronous-water/native08/source";
/// Same pinned SourceBank host setter rows as `terrain_scene_inputs::SETTERS`.
const SETTERS: [(&str, usize, &str); 3] = [
    (
        "artifacts/synchronous-water/ambient38/source-shader-rows.bin",
        144,
        "8ea6b479783beeb6b969d49706e05de125d45591bbdc75f5ca45f2f68733e6d5",
    ),
    (
        "artifacts/synchronous-water/ibl40/day-profile.bin",
        80,
        "5ca929e14171d2371845baf29e88c74f0a8d566804cdb7429f1dfb0fb418f23f",
    ),
    (
        "artifacts/synchronous-water/moon36/camera.bin",
        1568,
        "91b0d8be0e81c5beeca0aa7d1b00bfab81aa5aafbebff015fd79dc60ab4881b8",
    ),
];
/// Exact physically required PS bindings of the projected original PS.
pub const PIXEL_BINDINGS: [u32; 15] = [0, 1, 2, 3, 6, 10, 36, 37, 40, 66, 67, 68, 69, 128, 129];
/// Original terrain image walk: (slot, kind, format) of t34 cube BC6H,
/// t35/t36 RGBA32F or RGBA8 UNORM (the game's ring format, terrain_packet A8), t37 RGBA16F. Same set the Scene40 witness requires.
const IMAGES: [(u32, u32, u32); 4] = [(34, 6, 95), (35, 2, 2), (36, 2, 2), (37, 2, 10)];
pub const DOMAIN_ORDER: [u32; 3] = [2, 0, 1];
/// Factor-1 domain corner order [2,0,1]: the only order consistent with the native
/// D3D12 stream-output oracle (Terrain28 runtime02: 64 exact of 384 hypotheses, all
/// under [2,0,1]; docs/rust/TERRAIN_COMPUTE_DIAGNOSTIC.md, 886 M2 item 8). The zero
/// sign is unobservable in positions.
pub const DOMAIN_POLICY: &str = "FACTOR1_BASIS_[2, 0, 1]_NATIVE_SO_ORACLE_CONSISTENT_ZERO_SIGN_UNOBSERVABLE";

/// Domains of a streamed window that are not drawn (foliage and grass are
/// integrated by their own owners), with the map_draw frontier that keeps
/// each one refused.
pub fn refused_domains() -> Vec<(&'static str, Frontier)> {
    vec![
        ("Foliage23 models", Frontier::FoliageOriginalCallerDomain),
        ("Grass placement compute", Frontier::GrassOriginalComputePlacementDomain),
        ("Grass visibility", Frontier::GrassOriginalVisibilityDomain),
        ("Grass lighting (GS bridge)", Frontier::GrassOriginalLightingGsBridgeDomain),
    ]
}
/// Terrain-domain host policies that remain unresolved against native behavior.
pub fn terrain_open_frontiers() -> Vec<Frontier> {
    // s0/s1 now come from the original quality0 sampler table (886); the quality
    // level selection (q > 0 anisotropy) stays unresolved.
    vec![Frontier::NativeSamplerTableUnresolved, Frontier::CurrentSourceLightGridAdmission]
}
/// Replace the retained s0/s1 host policy with the original sampler descriptors
/// (886 `original_sampler_table` quality0 s0/s1). Call before binding windows.
pub fn original_samplers(device: &wgpu::Device, descs: &[wgpu::SamplerDescriptor<'static>; 2]) -> [wgpu::Sampler; 2] {
    std::array::from_fn(|i| device.create_sampler(&descs[i]))
}
/// Write one frame's packed t4/t5/t8 light payloads (886 `map_lights`) into the
/// light buffers; the payloads must fit the bound sizes.
pub fn write_light_buffers(queue: &wgpu::Queue, buffers: &[wgpu::Buffer; 3], count: &[u8], grid: &[u8], data: &[u8]) -> Result<()> {
    for (b, bytes) in buffers.iter().zip([count, grid, data]) {
        need(bytes.len() as u64 <= b.size() && bytes.len() % 4 == 0, "light payload fits the bound buffer")?;
        if !bytes.is_empty() {
            crate::frame_upload::write(queue, b, 0, bytes);
        }
    }
    Ok(())
}

/// Extents (t4 count, t5 indices, t8 records) of the shared light buffers terrain
/// allocates; foliage binds these same buffers (test `every_shared_light_consumer_accepts_the_same_t8`).
pub const LIGHT_BUFFER_BYTES: [u64; 3] = [crate::map_lights::TILED_T4_BYTES, crate::map_lights::TILED_T5_BYTES, crate::map_lights::T8_ALLOC_BYTES]; // 640 tiles; one cell = the first word / row

/// Original-source Terrain53 preparation, run once off the frame loop.
pub struct TerrainPrograms {
    pub vertex_wgsl: String,
    pub pixel_wgsl: String,
    pub receipt: serde_json::Value,
}
impl TerrainPrograms {
    /// The depth writer and both color receivers link this same terrain position output.
    pub(crate) fn vertex_shader(&self, device: &wgpu::Device, last: bool) -> Result<wgpu::ShaderModule> {
        let label = "878 original Terrain VS+HS+DS factor-1 prefix";
        if last {
            crate::shader_checks::depth_vertex_wgsl(device, label, &self.vertex_wgsl).map_err(bad)
        } else {
            Ok(crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor {
                label: Some(label), source: wgpu::ShaderSource::Wgsl(self.vertex_wgsl.as_str().into()),
            }))
        }
    }

    pub fn prepare(root: &Path) -> Result<Arc<Self>> {
        let started = std::time::Instant::now();
        // Same four original programs that map_draw's source intake pins.
        let originals = OriginalPrograms::load(root).map_err(rt)?;
        for (stage, program) in [
            (d2r_shader::terrain::OriginalTerrainStage::Vertex, Program::TerrainVertex),
            (d2r_shader::terrain::OriginalTerrainStage::Hull, Program::TerrainHull),
            (d2r_shader::terrain::OriginalTerrainStage::Domain, Program::TerrainDomain),
            (d2r_shader::terrain::OriginalTerrainStage::Fragment, Program::TerrainPixel),
        ] {
            let expected = d2r_shader::terrain::profile(stage).dxbc_sha256;
            let actual = originals.get(program).ok_or_else(|| bad("original program absent"))?;
            if hex(&actual.sha256) != expected {
                if !d2r_shader::compiler::version_tolerant() {
                    need(false, "Terrain53 source differs from map_draw original program")?;
                }
                eprintln!("VERSION WARN: terrain: installed {program:?} differs from the pinned Terrain53 program; preparing from the installed sources");
            }
        }
        let source_root = d2r_assets::gamefiles::root_or(root.join(TERRAIN_SOURCE_ROOT));
        let sources = terrain_backend::Sources::load(|p| Ok(d2r_assets::gamefiles::read_under(&source_root, p)?))?;
        let prefix = terrain_backend::prepare_prefix(&sources)?;
        terrain_backend::validate_prefix(&sources, &prefix)?;
        let pixel = if witness_check() {
            let witness = terrain_backend::terrain_scene::load_manifest(&sources, &root.join(TERRAIN_SCENE_WITNESS))?;
            terrain_backend::terrain_scene::prepare_pixel(&sources, &witness)?
        } else {
            terrain_backend::terrain_scene::prepare_pixel_from_sources(&sources)?
        };
        eprintln!("878 terrain pixel program: {}", pixel_route());
        need(
            pixel.source_math_control_preserved && !pixel.physical_null_substitutes && !pixel.current_world_or_gpu_authority,
            "Terrain53 pixel product claims authority or NULL substitutes",
        )?;
        let physical: Vec<u32> = pixel.bindings["resources"]
            .as_array()
            .ok_or_else(|| bad("pixel binding manifest"))?
            .iter()
            .filter(|r| r["physical_binding_required"] == true)
            .map(|r| r["binding"].as_u64().unwrap_or(u64::MAX) as u32)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        need(physical == PIXEL_BINDINGS, "projected original PS physical binding set changed")?;
        let original_shas: BTreeMap<String, String> = [
            ("TerrainVertex", Program::TerrainVertex),
            ("TerrainHull", Program::TerrainHull),
            ("TerrainDomain", Program::TerrainDomain),
            ("TerrainPixel", Program::TerrainPixel),
        ]
        .into_iter()
        .map(|(n, p)| (n.to_string(), originals.get(p).map(|o| hex(&o.sha256)).unwrap_or_default()))
        .collect();
        let receipt = serde_json::json!({
            "prefix_revision": terrain_backend::REVISION,
            "prefix_wgsl_sha256": hex(&Sha256::digest(prefix.canonical.wgsl.as_bytes())),
            "pixel_revision": pixel.revision,
            "pixel_preparation_key": pixel.preparation_key,
            "pixel_wgsl_sha256": pixel.wgsl_sha256,
            "pixel_source_scope": pixel.source_scope,
            "pixel_route": pixel_route(),
            "original_programs": original_shas,
            "consumed_build_identity": "standalone Terrain53 source/lock (reference-only, not a consumed product build)",
            "preparation_ms": started.elapsed().as_secs_f64()*1e3,
        });
        Ok(Arc::new(Self { vertex_wgsl: prefix.canonical.wgsl, pixel_wgsl: pixel.wgsl, receipt }))
    }
}

/// Pinned SourceBank host setter rows (SH, day profile, exposure).
pub struct MapSetterRows {
    pub sh: [u8; 144],
    pub day: [u8; 80],
    pub exposure: [u8; 1568],
}
impl MapSetterRows {
    /// bank_template: the setter rows produced from the installed game (Blood Moor level biome at
    /// the capture clock, `d2r_map::setter_rows::installed`); every byte the setter reads
    /// equals the retained files. The retained files are no longer opened here.
    pub fn load(root: &Path) -> Result<Self> {
        let r = d2r_map::setter_rows::installed(root).map_err(Error::Invalid)?;
        Ok(Self { sh: r.sh, day: r.day, exposure: r.exposure })
    }
    /// The retained capture files (reference for CPU comparisons only).
    pub fn load_retained(root: &Path) -> Result<Self> {
        let mut rows = Vec::new();
        for (path, n, h) in SETTERS {
            let b = std::fs::read(root.join(path))?;
            need(b.len() == n && hex(&Sha256::digest(&b)) == h, "pinned SourceBank45 setter row changed")?;
            rows.push(b);
        }
        Ok(Self {
            sh: rows[0].as_slice().try_into().unwrap(),
            day: rows[1].as_slice().try_into().unwrap(),
            exposure: rows[2].as_slice().try_into().unwrap(),
        })
    }
}

// ---------------------------------------------------------------- camera ----
type M4 = [f32; 16];
fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0.; 16];
    for i in 0..4 {
        for j in 0..4 {
            for k in 0..4 {
                r[i * 4 + j] += a[i * 4 + k] * b[k * 4 + j];
            }
        }
    }
    r
}
fn inverse(m: &M4) -> Option<M4> {
    let m: [f64; 16] = std::array::from_fn(|i| m[i] as f64);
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
        for v in a[c].iter_mut() {
            *v /= d;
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
fn reflect_z() -> M4 {
    let mut m = [0.; 16];
    m[0] = 1.;
    m[5] = 1.;
    m[10] = -1.;
    m[15] = 1.;
    m
}
fn words_f32<const N: usize>(b: &[u8], at: usize) -> [f32; N] {
    std::array::from_fn(|i| f32::from_le_bytes(b[at + i * 4..at + i * 4 + 4].try_into().unwrap()))
}

/// Original captured window camera (row-vector), decoded from bank root3.
#[derive(Clone, Debug, PartialEq)]
pub struct OriginalCamera {
    pub view: M4,
    pub projection: M4,
    pub eye: [f32; 3],
    pub forward: [f32; 3],
    /// Ground (y=0) focus point of the original camera and its distance.
    pub focus: [f32; 3],
    pub focus_distance: f32,
    /// 923: output extent of the frames this camera authors ([`NATIVE_EXTENT`]
    /// unless a host sets [`Self::with_extent`]).
    pub extent: [u32; 2],
}
impl OriginalCamera {
    /// 923: the same camera authoring frames at an admitted output extent.
    pub fn with_extent(&self, extent: [u32; 2]) -> Result<Self> {
        check_output_extent(extent)?;
        Ok(Self { extent, ..self.clone() })
    }
    /// Inverts the canonical SourceBank setter: root3+80 = view*reflectZ,
    /// root3+336 = view*projection.
    pub fn from_bank(bank: &[u8]) -> Result<Self> {
        need(bank.len() == BANK_BYTES, "whole28 source bank")?;
        let r3 = 3 * 1536;
        let vr: M4 = words_f32(bank, r3 + 80);
        let vp: M4 = words_f32(bank, r3 + 336);
        let view = mul(&vr, &reflect_z());
        let projection = mul(&inverse(&view).ok_or_else(|| bad("singular original view"))?, &vp);
        let iv = inverse(&vr).ok_or_else(|| bad("singular original RH view"))?;
        let eye = [iv[12], iv[13], iv[14]];
        let forward = [-iv[8], -iv[9], -iv[10]];
        need(forward[1] < -0.1, "original camera must look down at the ground")?;
        let t = -eye[1] / forward[1];
        let focus = [eye[0] + t * forward[0], 0., eye[2] + t * forward[2]];
        need(view.iter().chain(&projection).all(|v| v.is_finite()) && t.is_finite() && t > 0., "finite original camera")?;
        Ok(Self { view, projection, eye, forward, focus, focus_distance: t, extent: NATIVE_EXTENT })
    }
    /// The pinned 843 contract camera: view then projection, 2x16 f32 row-major.
    pub fn from_contract(bytes: &[u8]) -> Result<Self> {
        need(bytes.len() == 128 && hex(&Sha256::digest(bytes)) == CONTRACT_CAMERA_SHA, "pinned 843 contract camera bytes")?;
        let view: M4 = words_f32(bytes, 0);
        let projection: M4 = words_f32(bytes, 64);
        let iv = inverse(&view).ok_or_else(|| bad("singular contract view"))?;
        // Left-handed view: the camera looks along +z of its basis.
        let eye = [iv[12], iv[13], iv[14]];
        let forward = [iv[8], iv[9], iv[10]];
        let to = [CONTRACT_TARGET[0] - eye[0], CONTRACT_TARGET[1] - eye[1], CONTRACT_TARGET[2] - eye[2]];
        let d = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
        let along = (to[0] * forward[0] + to[1] * forward[1] + to[2] * forward[2]) / d;
        need((d - CONTRACT_DISTANCE).abs() < 0.05 && along > 0.9999, "contract camera target/distance")?;
        Ok(Self { view, projection, eye, forward, focus: CONTRACT_TARGET, focus_distance: d, extent: NATIVE_EXTENT })
    }
    /// Original gameplay camera at the mode-0 zoom (original camera
    /// initialisation, see [`GAMEPLAY_MODE0_OFFSET`]): eye = selected position +
    /// mode-0 offset, original quaternion rotation, original P00/P11. The view is
    /// expressed in the host's left-handed basis (z column negated, the same
    /// convention as the layout29/843 contract) and the depth mapping is the
    /// original reversed infinite-far projection with near 10 (projection rows
    /// 2/3, z column negated with the view): z_ndc = 10 / z_view,
    /// 1 at the near plane, 0 at infinity (878d; see [`HOST_DEPTH`]).
    /// `focus` = selected position.
    pub fn gameplay(focus: [f32; 3]) -> Result<Self> {
        let r = GAMEPLAY_NATIVE_ROTATION;
        let o = GAMEPLAY_OFFSET;
        let eye = [focus[0] + o[0], focus[1] + o[1], focus[2] + o[2]];
        let mut view = [0f32; 16];
        for row in 0..3 {
            for col in 0..3 {
                view[row * 4 + col] = r[row * 3 + col] * if col == 2 { -1. } else { 1. };
            }
        }
        for col in 0..3 {
            view[12 + col] = -(eye[0] * view[col] + eye[1] * view[4 + col] + eye[2] * view[8 + col]);
        }
        view[15] = 1.;
        let mut projection = [0f32; 16];
        projection[0] = GAMEPLAY_P00;
        projection[5] = GAMEPLAY_P11;
        projection[11] = 1.;
        projection[14] = GAMEPLAY_NEAR;
        let forward = [view[2], view[6], view[10]];
        let d = (o[0] * o[0] + o[1] * o[1] + o[2] * o[2]).sqrt();
        need(forward[1] < -0.1 && view.iter().all(|v| v.is_finite()), "gameplay camera looks down")?;
        Ok(Self { view, projection, eye, forward, focus, focus_distance: d, extent: NATIVE_EXTENT })
    }
    /// Rotation and projection of this camera equal another's (the 843 contract
    /// keeps the same layout29 rotation/projection with an authored distance).
    /// Projections are compared in the reversed infinite-far form (same near).
    pub fn same_rotation_projection(&self, other: &Self, tol: f32) -> bool {
        let rot = |v: &M4| [v[0], v[1], v[2], v[4], v[5], v[6], v[8], v[9], v[10]];
        let (Ok(a), Ok(b)) = (reversed_projection(&self.projection), reversed_projection(&other.projection)) else { return false };
        rot(&self.view).iter().zip(rot(&other.view)).all(|(a, b)| (a - b).abs() <= tol) && a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= tol * a.abs().max(1.))
    }
    /// This camera with its projection in the host depth convention ([`HOST_DEPTH`]):
    /// a forward projection keeps its near plane and becomes reversed infinite-far.
    /// 930: the original gameplay camera zoom (see [`gameplay_zoom_fov_deg`]). Scales the
    /// projection's P00/P11 to the zoomed FOV; the eye offset, rotation and near plane are
    /// unchanged (the original update rebuilds only the FOV).
    pub fn with_zoom(&self, zoom: f32) -> Result<Self> {
        need((1.0..=GAMEPLAY_ZOOM_TO).contains(&zoom), "gameplay zoom within the original 1.0 ..= 2.25 ease")?;
        let s = gameplay_projection_scale(zoom) / gameplay_projection_scale(1.0);
        let mut projection = self.projection;
        projection[0] *= s;
        projection[5] *= s;
        Ok(Self { projection, ..self.clone() })
    }
    pub fn reversed_z(&self) -> Result<Self> {
        Ok(Self { projection: reversed_projection(&self.projection)?, ..self.clone() })
    }
    /// View translated so the original framing looks at `focus` instead.
    pub fn view_at(&self, focus: [f32; 3]) -> M4 {
        let mut t = [0.; 16];
        t[0] = 1.;
        t[5] = 1.;
        t[10] = 1.;
        t[15] = 1.;
        for i in 0..3 {
            t[12 + i] = -(focus[i] - self.focus[i]);
        }
        mul(&t, &self.view)
    }
    pub fn frame(&self, focus: [f32; 3], seconds: f32) -> AuthoredFrame {
        self.frame_at(focus, seconds, self.extent)
    }
    /// Builds an authored frame at an explicit runtime output extent.
    pub fn frame_at(&self, focus: [f32; 3], seconds: f32, extent: [u32; 2]) -> AuthoredFrame {
        AuthoredFrame { width: extent[0], height: extent[1], seconds, view: self.view_at(focus), projection: self.projection }
    }
    /// Ground-plane (y=0) bounds of the view frustum at `focus`: [xmin,zmin,xmax,zmax].
    pub fn ground_footprint(&self, focus: [f32; 3]) -> Result<[f32; 4]> {
        let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        for g in self.ground_corners(focus)? {
            b[0] = b[0].min(g[0]);
            b[1] = b[1].min(g[1]);
            b[2] = b[2].max(g[0]);
            b[3] = b[3].max(g[1]);
        }
        need(b.iter().all(|v| v.is_finite()), "finite ground footprint")?;
        Ok(b)
    }
    /// Ground-plane (y=0) points [x, z] of the four screen corners (NDC (-1,-1),
    /// (1,-1), (-1,1), (1,1)); rays that never reach the ground are clipped to
    /// the demand far plane. [`Self::ground_footprint`] is their bounds.
    pub fn ground_corners(&self, focus: [f32; 3]) -> Result<[[f32; 2]; 4]> {
        let vp = mul(&self.view_at(focus), &self.projection);
        let inv = inverse(&vp).ok_or_else(|| bad("singular view-projection"))?;
        let unproject = |x: f32, y: f32, z: f32| -> [f32; 3] {
            let p = [x, y, z, 1.];
            let mut o = [0f32; 4];
            for c in 0..4 {
                for k in 0..4 {
                    o[c] += p[k] * inv[k * 4 + c];
                }
            }
            [o[0] / o[3], o[1] / o[3], o[2] / o[3]]
        };
        // NDC depth of the near plane and of the demand clip distance: forward (0, 1); reversed
        // infinite-far (1, near / RETAINED_LAYOUT_FAR) = the same 10000-unit host demand clip as before.
        let (zn, zf) = match depth_convention(&self.projection)? {
            DepthConvention::Forward => (0., 1.),
            DepthConvention::Reversed => (1., self.projection[14] / RETAINED_LAYOUT_FAR),
        };
        let mut corners = [[0f32; 2]; 4];
        for (i, (x, y)) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)].into_iter().enumerate() {
            let near = unproject(x, y, zn);
            let far = unproject(x, y, zf);
            let d = [far[0] - near[0], far[1] - near[1], far[2] - near[2]];
            // Rays that never reach the ground are clipped to the far plane.
            let t = if d[1] < 0. { (-near[1] / d[1]).clamp(0., 1.) } else { 1. };
            corners[i] = [near[0] + t * d[0], near[2] + t * d[2]];
        }
        need(corners.iter().flatten().all(|v| v.is_finite()), "finite ground footprint")?;
        Ok(corners)
    }
}

/// Demand tile of a streaming window: key "X-Z" covering world
/// [X*10, Z*10, X*10+160, Z*10+160] (manifest `bounds`).
#[derive(Clone, Debug, PartialEq)]
pub struct WindowTile {
    pub key: String,
    pub bounds: [f32; 4],
}
/// Windows whose bounds intersect the footprint (Current) or the footprint
/// moved `lookahead` world units along the path direction (Forecast).
pub fn demand(tiles: &[WindowTile], footprint: [f32; 4], direction: [f32; 2], lookahead: f32) -> Vec<(String, Priority)> {
    let hit = |b: &[f32; 4], f: &[f32; 4]| b[0] < f[2] && b[2] > f[0] && b[1] < f[3] && b[3] > f[1];
    let ahead = [
        footprint[0] + direction[0] * lookahead,
        footprint[1] + direction[1] * lookahead,
        footprint[2] + direction[0] * lookahead,
        footprint[3] + direction[1] * lookahead,
    ];
    let mut out = Vec::new();
    for t in tiles {
        if hit(&t.bounds, &footprint) {
            out.push((t.key.clone(), Priority::Current));
        } else if hit(&t.bounds, &ahead) {
            out.push((t.key.clone(), Priority::Forecast));
        }
    }
    out
}
/// Piecewise-linear focus path through `points` at constant world speed.
pub fn path_focus(points: &[[f32; 2]], distance: f32) -> ([f32; 3], [f32; 2], bool) {
    let mut left = distance.max(0.);
    for w in points.windows(2) {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        if len <= 0. {
            continue;
        }
        let dir = [d[0] / len, d[1] / len];
        if left <= len {
            return ([w[0][0] + dir[0] * left, 0., w[0][1] + dir[1] * left], dir, false);
        }
        left -= len;
    }
    let n = points.len();
    let last = points[n - 1];
    let prev = points[n.saturating_sub(2)];
    let d = [last[0] - prev[0], last[1] - prev[1]];
    let len = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-6);
    ([last[0], 0., last[1]], [d[0] / len, d[1] / len], true)
}

// ---------------------------------------------------------------- GPU -------
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TerrainPipelineKey {
    vertex_wgsl_sha256: [u8; 32],
    pixel_wgsl_sha256: [u8; 32],
    colour_last: bool,
    opaque_formats: [wgpu::TextureFormat; 2],
    depth_format: wgpu::TextureFormat,
    shader_unchecked: bool,
}

impl TerrainPipelineKey {
    fn from_sources(vertex_wgsl: &str, pixel_wgsl: &str, colour_last: bool, opaque_formats: [wgpu::TextureFormat; 2], depth_format: wgpu::TextureFormat, shader_unchecked: bool) -> Self {
        let vertex_resolved = crate::shader_checks::resolve_wgsl("878 original Terrain VS+HS+DS factor-1 prefix", vertex_wgsl);
        let pixel_resolved = crate::shader_checks::resolve_wgsl("878 original Terrain PS projection", pixel_wgsl);
        Self {
            vertex_wgsl_sha256: Sha256::digest(vertex_resolved.as_bytes()).into(),
            pixel_wgsl_sha256: Sha256::digest(pixel_resolved.as_bytes()).into(),
            colour_last,
            opaque_formats,
            depth_format,
            shader_unchecked,
        }
    }
}

#[derive(Clone)]
struct CachedTerrainPipelines {
    vertex: wgpu::ShaderModule,
    pipeline: wgpu::RenderPipeline,
    depth_only: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 3],
}

struct TerrainPipelineCache {
    device: wgpu::Device,
    entries: std::collections::HashMap<TerrainPipelineKey, CachedTerrainPipelines>,
}

static TERRAIN_PIPELINE_CACHE: std::sync::Mutex<Option<TerrainPipelineCache>> = std::sync::Mutex::new(None);
static TERRAIN_PIPELINE_CACHE_STATS: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// Returns `(misses, hits)` for the device-scoped `TerrainPipeline` cache.
pub fn pipeline_cache_stats() -> (u64, u64) {
    (
        TERRAIN_PIPELINE_CACHE_STATS[0].load(Ordering::Relaxed),
        TERRAIN_PIPELINE_CACHE_STATS[1].load(Ordering::Relaxed),
    )
}

/// Drops all cached `TerrainPipeline` handles (called when the shared GPU device retires or on
/// standalone teardown). Returns the number of cached pipeline sets released. Idempotent.
pub fn release_pipeline_cache() -> usize {
    let Ok(mut slot) = TERRAIN_PIPELINE_CACHE.lock() else { return 0 };
    slot.take().map_or(0, |c| c.entries.len())
}

fn terrain_pipeline_cache_get(device: &wgpu::Device, key: &TerrainPipelineKey) -> Option<CachedTerrainPipelines> {
    let slot = TERRAIN_PIPELINE_CACHE.lock().ok()?;
    let hit = slot.as_ref().filter(|c| c.device == *device)?.entries.get(key).cloned();
    TERRAIN_PIPELINE_CACHE_STATS[hit.is_some() as usize].fetch_add(1, Ordering::Relaxed);
    hit
}

fn terrain_pipeline_cache_put(device: &wgpu::Device, key: TerrainPipelineKey, value: CachedTerrainPipelines) {
    let Ok(mut slot) = TERRAIN_PIPELINE_CACHE.lock() else { return };
    if slot.as_ref().is_none_or(|c| c.device != *device) {
        *slot = Some(TerrainPipelineCache { device: device.clone(), entries: std::collections::HashMap::new() });
    }
    if let Some(c) = slot.as_mut() {
        c.entries.insert(key, value);
    }
}

/// Pipeline and window-independent bindings, created once at startup. Clone shares the wgpu
/// handles (a binder thread binds windows with the same pipeline).
#[derive(Clone)]
pub struct TerrainPipeline {
    pub vertex: wgpu::ShaderModule,
    pub colour_last: bool,
    pub pipeline: wgpu::RenderPipeline,
    /// The terrain depth alone (same VS, no fragment stage) for
    /// the prepass place; [`Self::pipeline`] is then the colour pass (EQUAL, no write).
    pub depth_only: wgpu::RenderPipeline,
    layouts: [wgpu::BindGroupLayout; 3],
    samplers: [wgpu::Sampler; 2],
    pub lights: [wgpu::Buffer; 3],
}
fn uniform(binding: u32, vis: wgpu::ShaderStages, size: u64) -> wgpu::BindGroupLayoutEntry {
    uniform_dyn(binding, vis, size, false)
}
fn uniform_dyn(binding: u32, vis: wgpu::ShaderStages, size: u64, dynamic: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}
fn storage(binding: u32, vis: wgpu::ShaderStages, size: u64) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    }
}
impl TerrainPipeline {
    /// Original quality0 s0/s1 (886) instead of the retained host policy.
    pub fn use_samplers(&mut self, samplers: [wgpu::Sampler; 2]) {
        self.samplers = samplers;
    }
    pub fn required_features() -> wgpu::Features {
        wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::FLOAT32_FILTERABLE
    }
    /// One-pass terrain (depth and colour together; the state before terrainlast).
    pub fn new(device: &wgpu::Device, programs: &TerrainPrograms) -> Result<Self> {
        Self::new_order(device, programs, false)
    }
    /// `last` = [`Self::pipeline`] is the colour pass of the
    /// original main-opaque order (EQUAL, no write) and [`Self::depth_only`] the prepass.
    pub fn new_order(device: &wgpu::Device, programs: &TerrainPrograms, last: bool) -> Result<Self> {
        need(device.features().contains(Self::required_features()), "BC/float32-filterable features")?;
        need(1536 % device.limits().min_uniform_buffer_offset_alignment == 0, "1536B root offset alignment")?;
        need(device.limits().max_dynamic_uniform_buffers_per_pipeline_layout >= 8, "8 dynamic bank roots")?;
        let opaque_formats = crate::formats::opaque_formats();
        let depth_format = crate::scene_marks::scene_depth_format(device);
        let cache_key = TerrainPipelineKey::from_sources(
            &programs.vertex_wgsl,
            &programs.pixel_wgsl,
            last,
            opaque_formats,
            depth_format,
            crate::shader_checks::unchecked(),
        );
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let cached = if let Some(hit) = terrain_pipeline_cache_get(device, &cache_key) {
            hit
        } else {
            let vertex = programs.vertex_shader(device, last)?;
            let fragment = crate::shader_checks::game_module(&device, wgpu::ShaderModuleDescriptor {
                label: Some("878 original Terrain PS projection"),
                source: wgpu::ShaderSource::Wgsl(programs.pixel_wgsl.as_str().into()),
            });
            let vs = wgpu::ShaderStages::VERTEX;
            let fs = wgpu::ShaderStages::FRAGMENT;
            let mut g1 = vec![];
            for b in PIXEL_BINDINGS {
                g1.push(match b {
                    0..14 => uniform_dyn(b, fs, 1536, true),
                    36 => storage(b, fs, 4),
                    37 => storage(b, fs, 1024),
                    40 => storage(b, fs, 160),
                    128 | 129 => wgpu::BindGroupLayoutEntry {
                        binding: b,
                        visibility: fs,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    _ => wgpu::BindGroupLayoutEntry {
                        binding: b,
                        visibility: fs,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: if b == 66 { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 },
                            multisampled: false,
                        },
                        count: None,
                    },
                });
            }
            let entries: [Vec<wgpu::BindGroupLayoutEntry>; 3] = [
                vec![uniform_dyn(0, vs, 1536, true), uniform_dyn(3, vs, 1536, true)],
                g1,
                vec![storage(0, vs, 4), storage(1, vs, 4), storage(2, vs, 4), uniform(3, vs, 32)],
            ];
            let layouts = std::array::from_fn(|g| {
                device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("878 Terrain exact group"),
                    entries: &entries[g],
                })
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("878 Terrain pipeline layout"),
                bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2])],
                immediate_size: 0,
            });
            let [o0, o1] = opaque_formats;
            let target = |format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("878 Original Terrain full source PS"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &vertex,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Cw,
                    cull_mode: None,
                    ..Default::default()
                },
                // With the original main-opaque order the colour pass
                // tests EQUAL without a write; otherwise the terrain prepass state
                depth_stencil: Some(terrain_colour_depth_state_for_format(depth_format, last)),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &fragment,
                    entry_point: Some("main"),
                    compilation_options: Default::default(),
                    targets: &[target(o0), target(o1)],
                }),
                multiview_mask: None,
                cache: None,
            });
            // The terrain prepass depth alone (the same VS module and
            // entry as the colour pipeline, so the EQUAL colour pass meets the same depth)
            let depth_only = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("878 Original Terrain depth (terrainlast prepass)"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &vertex, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Cw, cull_mode: None, ..Default::default() },
                depth_stencil: Some(terrain_prepass_depth_state_for_format(depth_format)),
                multisample: Default::default(),
                fragment: None,
                multiview_mask: None,
                cache: None,
            });
            let built = CachedTerrainPipelines { vertex, pipeline, depth_only, layouts };
            if let Some(e) = pollster_block(scope.pop()) {
                return Err(bad(format!("Terrain shader/pipeline validation: {e}")));
            }
            terrain_pipeline_cache_put(device, cache_key, built.clone());
            // Re-open error scope for per-scene sampler/buffer creation below.
            let per_scene_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let samplers = Self::default_samplers(device);
            let lights = Self::empty_lights(device);
            if let Some(e) = pollster_block(per_scene_scope.pop()) {
                return Err(bad(format!("Terrain sampler/light validation: {e}")));
            }
            return Ok(Self { pipeline: built.pipeline, depth_only: built.depth_only, layouts: built.layouts, samplers, lights, vertex: built.vertex, colour_last: last });
        };
        let samplers = Self::default_samplers(device);
        let lights = Self::empty_lights(device);
        if let Some(e) = pollster_block(scope.pop()) {
            return Err(bad(format!("Terrain shader/pipeline validation: {e}")));
        }
        Ok(Self { pipeline: cached.pipeline, depth_only: cached.depth_only, layouts: cached.layouts, samplers, lights, vertex: cached.vertex, colour_last: last })
    }

    fn default_samplers(device: &wgpu::Device) -> [wgpu::Sampler; 2] {
        std::array::from_fn(|i| {
            let a = if i == 0 { wgpu::AddressMode::Repeat } else { wgpu::AddressMode::ClampToEdge };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("878 retained SourceBank45 host Terrain sampler"),
                address_mode_u: a,
                address_mode_v: a,
                address_mode_w: a,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                lod_min_clamp: 0.,
                lod_max_clamp: f32::MAX,
                anisotropy_clamp: 1,
                ..Default::default()
            })
        })
    }

    fn empty_lights(device: &wgpu::Device) -> [wgpu::Buffer; 3] {
        // Empty Grid26 light payloads (count 0, no unit bit, zero records). t8 is sized for
        // map_lights::MAX_POINTS point records + the unit record.
        LIGHT_BUFFER_BYTES.map(|n| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("878 empty light grid"),
                size: n,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
    }
}
/// Minimal bounded executor for wgpu's immediately-resolving native futures.
pub fn pollster_block<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct W(std::thread::Thread);
    impl Wake for W {
        fn wake(self: Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = Waker::from(Arc::new(W(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = Box::pin(f);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        assert!(std::time::Instant::now() < deadline, "bounded wgpu future");
        std::thread::park_timeout(std::time::Duration::from_millis(1));
    }
}

/// Explicit factor-1 domain corners for `generated` vertices (labelled policy).
pub fn domain_basis(generated: u32) -> Result<Vec<u8>> {
    need(generated > 0 && generated % 3 == 0, "complete generated triangle list")?;
    let mut out = Vec::with_capacity(generated as usize * 12);
    for n in 0..generated {
        for axis in 0..3 {
            let v: u32 = if axis == DOMAIN_ORDER[(n % 3) as usize] { 1f32.to_bits() } else { 0 };
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    Ok(out)
}

/// Roots of a bank that terrain binds (VS CB0, CB3; PS CB0..3, CB6, CB10), packed in this order.
pub const TERRAIN_ROOTS: [usize; 8] = [0, 3, 14, 15, 16, 17, 20, 24];

fn terrain_root_at(r: usize) -> u64 {
    TERRAIN_ROOTS.iter().position(|x| *x == r).expect("a root the terrain ring holds") as u64 * 1536
}

/// CPU-side staging state for [`BankRing`], holding either full 28-root banks or packed terrain roots.
pub struct BankPlaces {
    frames: u32,
    windows: u32,
    frame_slot: u32,
    staged: Vec<u8>,
    root_slot: Option<(usize, usize)>,
    root_align: bool,
    terrain: bool,
}
impl BankPlaces {
    pub fn new(frames: u32, windows: u32, alignment: usize) -> Self {
        let root_align = 1536 % alignment == 0;
        Self { frames, windows, frame_slot: 0, staged: Vec::with_capacity(windows as usize * BANK_BYTES), root_slot: None, root_align, terrain: false }
    }
    pub fn terrain(frames: u32, windows: u32, alignment: usize) -> Self {
        Self {
            staged: Vec::with_capacity(windows as usize * TERRAIN_ROOTS.len() * 1536),
            terrain: true,
            ..Self::new(frames, windows, alignment)
        }
    }
    fn place(&self) -> usize {
        if self.terrain { TERRAIN_ROOTS.len() * 1536 } else { BANK_BYTES }
    }
    pub fn capacity(&self) -> u32 {
        self.windows
    }
    pub fn begin_frame(&mut self, ordinal: u64) {
        self.frame_slot = (ordinal % self.frames as u64) as u32;
        self.staged.clear();
        self.root_slot = None;
    }
    pub fn stage(&mut self, bank: &[u8]) -> Result<u32> {
        need(bank.len() == BANK_BYTES, "whole28 bank")?;
        let place = self.place();
        let n = (self.staged.len() / place) as u32;
        need(n < self.windows, "bank ring windows per frame")?;
        if self.terrain {
            for r in TERRAIN_ROOTS {
                self.staged.extend_from_slice(&bank[r * 1536..(r + 1) * 1536]);
            }
        } else {
            self.staged.extend_from_slice(bank);
        }
        Ok(((self.frame_slot * self.windows + n) as u64 * place as u64) as u32)
    }
    pub fn stage_root(&mut self, root: &[u8]) -> Result<u32> {
        need(root.len() == 1536 && self.root_align && !self.terrain, "one root at an aligned offset")?;
        let (start, used) = match self.root_slot {
            Some((s, u)) if u < BANK_BYTES / 1536 => (s, u),
            _ => {
                let n = (self.staged.len() / BANK_BYTES) as u32;
                need(n < self.windows, "bank ring windows per frame")?;
                let s = self.staged.len();
                self.staged.resize(s + BANK_BYTES, 0);
                (s, 0)
            }
        };
        let at = start + used * 1536;
        self.staged[at..at + 1536].copy_from_slice(root);
        self.root_slot = Some((start, used + 1));
        Ok((self.frame_slot as u64 * self.windows as u64 * BANK_BYTES as u64 + at as u64) as u32)
    }
    /// Staged bytes for this frame and destination offset, trimming any unused tail of a trailing root slot.
    pub fn staged(&self) -> (u64, &[u8]) {
        let end = match self.root_slot {
            Some((start, used)) if start + BANK_BYTES == self.staged.len() => start + used * 1536,
            _ => self.staged.len(),
        };
        (self.frame_slot as u64 * self.windows as u64 * self.place() as u64, &self.staged[..end])
    }
}

/// Preallocated current-bank ring: `frames` x `windows` banks staged contiguously on CPU
/// and uploaded with one coalesced queue write.
pub struct BankRing {
    pub buffer: wgpu::Buffer,
    places: BankPlaces,
}
impl BankRing {
    pub fn new(device: &wgpu::Device, frames: u32, windows: u32) -> Result<Self> {
        Self::with_places(
            device,
            "current SourceBank45 bank ring",
            BankPlaces::new(frames, windows, device.limits().min_uniform_buffer_offset_alignment as usize),
        )
    }
    pub fn new_terrain(device: &wgpu::Device, frames: u32, windows: u32) -> Result<Self> {
        Self::with_places(
            device,
            "current SourceBank45 terrain ring",
            BankPlaces::terrain(frames, windows, device.limits().min_uniform_buffer_offset_alignment as usize),
        )
    }
    fn with_places(device: &wgpu::Device, label: &'static str, places: BankPlaces) -> Result<Self> {
        let (frames, windows, place) = (places.frames, places.windows, places.place() as u64);
        need(frames >= 2 && windows >= 1 && place % device.limits().min_uniform_buffer_offset_alignment as u64 == 0, "bank ring shape/alignment")?;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: frames as u64 * windows as u64 * place,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self { buffer, places })
    }
    pub fn capacity(&self) -> u32 {
        self.places.capacity()
    }
    pub fn begin_frame(&mut self, ordinal: u64) {
        self.places.begin_frame(ordinal);
    }
    pub fn stage(&mut self, bank: &[u8]) -> Result<u32> {
        self.places.stage(bank)
    }
    pub fn stage_root(&mut self, root: &[u8]) -> Result<u32> {
        self.places.stage_root(root)
    }
    pub fn places(&mut self) -> &mut BankPlaces {
        &mut self.places
    }
    pub fn flush(&self, queue: &wgpu::Queue) -> usize {
        let (at, staged) = self.places.staged();
        if !staged.is_empty() {
            crate::frame_upload::write(queue, &self.buffer, at, staged);
        }
        self.places.staged.len()
    }
}

/// Authored 843 scene camera contract (the scene contract's `camera.bin`,
/// supplied at run time): retained layout29 rotation/projection, target and
/// distance pinned by the contract hash below.
pub const CONTRACT_CAMERA_FILE: &str = "camera.bin";
pub const CONTRACT_CAMERA_SHA: &str = "551fa0b2ad8c2acc4460f549fc29f852630f77ebb8c4aa93f081631f1c45383d";
pub const CONTRACT_TARGET: [f32; 3] = [118.0, 2.0, 40.0];
pub const CONTRACT_DISTANCE: f32 = 420.0;
pub use crate::camera::GAMEPLAY_NATIVE_ROTATION;
/// Mode-0 eye offset from the selected/smoothed position
/// (`controls[0].offset`, distance 708.3318632755). Whether mode 0 is the
/// player's default zoom (vs mode 1, distance 885.108) is UNRESOLVED; mode 0 is
/// the mode retained by every human-approved developer scene (layout28/29).
pub const GAMEPLAY_MODE0_OFFSET: [f32; 3] = [434.012_7, 353.553_38, 434.012_7];
pub const GAMEPLAY_MODE0_DISTANCE: f64 = 708.331_863_275_517_2;
/// Mode-1 eye offset (`controls[1]`, distance 885.10846510111).
/// STATIC + EMULATED: the legacy resolution mode selector is `game type != 1`.
/// Every expansion game uses mode 1. Mode 0 (708.33) applies only to Classic games.
pub const GAMEPLAY_MODE1_OFFSET: [f32; 3] = [542.265_87, 441.941_68, 542.265_87];
pub const GAMEPLAY_MODE1_DISTANCE: f64 = 885.108_465_101_11;
/// The 878d gameplay camera uses mode 1 for expansion games. The focus is the ground point
/// of the fixed view ray through the flat game position (2x, 0, 2y).
/// On the flat Blood Moor ground y = 0 there is no height offset (ray collision layers UNRESOLVED).
pub const GAMEPLAY_OFFSET: [f32; 3] = GAMEPLAY_MODE1_OFFSET;
pub const GAMEPLAY_DISTANCE: f64 = GAMEPLAY_MODE1_DISTANCE;
/// 930: original gameplay camera zoom (STATIC + EMULATED).
/// Reset stores (zoomFrom, zoom, zoomTo) = (1, 1, 2.25), t = tTarget = 0,
/// duration 0.5. Update moves t toward tTarget, eases s = t/0.5 (cubic
/// in/out: 4s^3 for s < 0.5, else 0.5(2s-2)^3 + 1; constants 0.5/4/2/1), zoom = lerp(zoomFrom,
/// zoomTo, ease), FOV = 2*atan(24/(2*400*zoom)) in degrees.
/// tTarget is written only by two input handlers registered by the camera:
/// a timed toggle (0 <-> 0.5) and a stepped adjust (t + 0.1*delta, clamped
/// to 0..0.5). The default (no input) is zoom 1. The original-game reference frame
/// (character ~2.25x the zoom-1 size) is at the end of the ease, zoom 2.25.
pub const GAMEPLAY_ZOOM_TO: f32 = 2.25;
/// Original FOV (degrees) of the gameplay camera at `zoom`.
pub fn gameplay_zoom_fov_deg(zoom: f32) -> f32 {
    2.0 * (24.0f32 / (2.0 * zoom * 400.0)).atan() * 180.0 / std::f32::consts::PI
}
/// P11 of the original projection at `zoom` (1 / tan(fov/2)).
pub fn gameplay_projection_scale(zoom: f32) -> f32 {
    1.0 / (gameplay_zoom_fov_deg(zoom) * std::f32::consts::PI / 360.0).tan()
}
pub use crate::camera::{GAMEPLAY_NEAR, GAMEPLAY_P00, GAMEPLAY_P11};
/// layout29 forward-depth stand-in (near 10 / far 10000) that the host used before
/// 878d. The far value survives only as the labelled HOST ground-footprint demand clip
/// (no original visibility/streaming far limit is known). The
/// linear-depth normalisation uses [`GAMEPLAY_LINEAR_DEPTH_RANGE`] instead.
pub const RETAINED_LAYOUT_NEAR: f32 = 10.;
pub const RETAINED_LAYOUT_FAR: f32 = 10_000.;
/// Gameplay camera linear-depth range (min, max)
/// (STATIC: gameplay camera init writes 550.0 / 1060.0, copied unchanged
/// into the renderer camera every frame; the CB10 frame block
/// writes CB10[53] = (max - min, 1/(max - min), min, 0)). The perspective projection itself
/// is reversed infinite (near 10, FOV only). Gameplay frames binding this camera:
/// HYPOTHESIS-strong (view -> camera pointer not traced at runtime); independent of camera
/// mode 0/1. The `nearFar` values 550/1060 describe linear depth separately from the projection planes.
pub const GAMEPLAY_LINEAR_DEPTH_RANGE: (f32, f32) = (550., 1060.);
/// CB10[53] of a linear-depth range (min, max): (max - min, 1/(max - min), min, 0)
/// (f32 as the original: 1.0f / (max - min)). Gameplay: (510, 1/510, 550, 0).
pub fn cb10_53(range: (f32, f32)) -> [f32; 4] {
    let d = range.1 - range.0;
    [d, 1.0 / d, range.0, 0.]
}

/// Depth convention of a projection / of the streamed-map host passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum DepthConvention {
    /// z_ndc = P22 + P32 / z (left-handed D3D), 0 near, 1 far; clear 1, LessEqual.
    Forward,
    /// z_ndc = near / z (P22 = 0, P32 = near), 1 near, 0 at infinity; clear 0, GreaterEqual.
    Reversed,
}
/// 878d: the host draws reversed-Z as the original (reversed infinite-far projection,
/// D32 cleared to 0, depth test GreaterEqual) in every streamed-map pass.
pub const HOST_DEPTH: DepthConvention = DepthConvention::Reversed;
/// depth24: the ONE format of the main scene depth target and of every pipeline
/// or render bundle that attaches it. ORIGINAL (STATIC): the main depth
/// target is created from the settings default format, resource R24G8_TYPELESS, DSV
/// D24_UNORM_S8_UINT, SRV R24_UNORM_X8_TYPELESS; wgpu `Depth24Plus` maps to exactly these on DX12
/// (wgpu-hal auxil/dxgi/conv.rs). The original stencil bits are not ported (no host pass reads
/// them), so the stencil-less wgpu format is used. OFF by default because D24 draws
/// the y-0 leaf cards whole. The visible card itself remains an open defect.
/// `D2R_DEPTH24=1` = this format and the original AT prepass order (see `map_atorder`);
/// unset = Depth32Float and the former order. Read once at start; every pipeline is built from it.
pub fn scene_depth_format() -> wgpu::TextureFormat {
    scene_depth_format_for(depth24())
}
/// [`scene_depth_format`] for an explicit switch state (tests, reports).
pub fn scene_depth_format_for(depth24: bool) -> wgpu::TextureFormat {
    if depth24 { wgpu::TextureFormat::Depth24Plus } else { wgpu::TextureFormat::Depth32Float }
}
/// The original main opaque pass draws
/// the terrain colour LAST, after the model colour lists, with depth EQUAL and no write
/// (STATIC); the terrain depth belongs to the
/// prepass. So a model colour texel whose depth ties the terrain is overwritten by the terrain (the
/// flat y-0 leaf cards). ON unless `D2R_TERRAIN_LAST=0` (former host: terrain depth and colour in
/// one pass before the models). Read once at start.
pub fn terrain_last() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_TERRAIN_LAST").map_or(true, |v| v.trim() != "0");
        println!(
            "terrainlast: {} (D2R_TERRAIN_LAST=0 = former host: terrain depth and colour in one pass before the models)",
            if on { "terrain depth in the prepass, terrain colour EQUAL after the model colour (original main-opaque order)" } else { "OFF" }
        );
        on
    })
}
pub fn terrain_prepass_depth_state_for_format(format: wgpu::TextureFormat) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(true),
        depth_compare: Some(crate::map_atorder::terrain_compare()),
        stencil: Default::default(),
        bias: Default::default(),
    }
}
pub fn terrain_colour_depth_state_for_format(format: wgpu::TextureFormat, last: bool) -> wgpu::DepthStencilState {
    if last {
        wgpu::DepthStencilState {
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Equal),
            ..terrain_prepass_depth_state_for_format(format)
        }
    } else {
        terrain_prepass_depth_state_for_format(format)
    }
}
/// The terrain prepass depth state (atorder compare, write).
pub fn terrain_prepass_depth_state() -> wgpu::DepthStencilState {
    terrain_prepass_depth_state_for_format(scene_depth_format())
}
/// The terrain colour pipelines' depth state: original key 1 EQUAL without a write when the colour
/// is drawn after the models (`last`), else the prepass state (one pass draws both).
pub fn terrain_colour_depth_state_for(last: bool) -> wgpu::DepthStencilState {
    terrain_colour_depth_state_for_format(scene_depth_format(), last)
}
/// depth24: the original D24 scene depth only with `D2R_DEPTH24=1` (read once; default OFF).
pub fn depth24() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_DEPTH24").map_or(false, |v| v.trim() == "1");
        println!(
            "depth24: scene depth {} (D2R_DEPTH24=1 = original D24 and original AT prepass order; default OFF)",
            if on { "Depth24Plus = original D24_UNORM_S8_UINT on DX12" } else { "Depth32Float (default; D24 OFF)" }
        );
        on
    })
}
impl DepthConvention {
    pub fn compare(self) -> wgpu::CompareFunction {
        match self {
            Self::Forward => wgpu::CompareFunction::LessEqual,
            Self::Reversed => wgpu::CompareFunction::GreaterEqual,
        }
    }
    /// Depth clear value (the background / sky depth).
    pub fn clear(self) -> f32 {
        match self {
            Self::Forward => 1.,
            Self::Reversed => 0.,
        }
    }
}
/// Convention of a left-handed row-vector perspective projection (w = z_view). Projections
/// decoded from bank rows (view^-1 * view*projection) carry ~1e-7 noise in P23/P33.
pub fn depth_convention(p: &M4) -> Result<DepthConvention> {
    if crate::camera::is_reversed_orthographic(p) {
        return Ok(DepthConvention::Reversed); // Orthographic gameplay camera, reversed depth (near 1, far 0)
    }
    need((p[11] - 1.).abs() < 1e-4 && p[15].abs() < 1e-4 && p.iter().all(|v| v.is_finite()), "left-handed perspective projection (w = z_view)")?;
    if p[10].abs() < 1e-6 && p[14] > 0. {
        Ok(DepthConvention::Reversed)
    } else {
        let (n, f) = (-p[14] / p[10], p[14] / (1. - p[10]));
        need(p[10] > 1. && p[14] < 0. && n > 0. && f > n && f.is_finite(), "finite forward perspective projection")?;
        Ok(DepthConvention::Forward)
    }
}
/// The reversed infinite-far form of a projection (same near plane; identity on reversed input).
pub fn reversed_projection(p: &M4) -> Result<M4> {
    let mut r = *p;
    if depth_convention(p)? == DepthConvention::Forward {
        r[10] = 0.;
        r[14] = -p[14] / p[10];
        // w = z_view exactly (drops bank-decode noise in P23/P33).
        r[11] = 1.;
        r[15] = 0.;
    }
    Ok(r)
}
/// View-space distance of a device depth value under projection `p` (both conventions:
/// z = P32 / (d - P22)); `None` for the background depth.
pub fn view_depth(p: &M4, d: f32) -> Result<Option<f32>> {
    if crate::camera::is_reversed_orthographic(p) {
        return Ok(crate::camera::ortho_view_depth(p, d)); // Z = (d - P32) / P22
    }
    Ok(match depth_convention(p)? {
        DepthConvention::Forward if d >= 1. => None,
        DepthConvention::Reversed if d <= 0. => None,
        _ => Some(p[14] / (d - p[10])),
    })
}
/// Linear-depth range (min, max) of CB10[53] for the HOST transports: forward = the
/// projection's own planes; reversed infinite (878d host = the original projection) = the
/// gameplay camera range [`GAMEPLAY_LINEAR_DEPTH_RANGE`], which
/// replaces the former (near, RETAINED_LAYOUT_FAR) stand-in. Normalised depth is
/// `(lin - min) / (max - min)` without saturate: 0 at 550, 1 at 1060 (the finite "far").
pub fn transport_near_far(p: &M4) -> Result<(f32, f32)> {
    Ok(match depth_convention(p)? {
        DepthConvention::Forward => (-p[14] / p[10], p[14] / (1. - p[10])),
        DepthConvention::Reversed => crate::zoom_depth::range(), // = GAMEPLAY_LINEAR_DEPTH_RANGE at the original distance
    })
}
/// Cross-checks the constants above against the camera proof JSON.
pub fn check_gameplay_proof(proof: &serde_json::Value) -> Result<()> {
    let f = |v: &serde_json::Value| v.as_f64().unwrap_or(f64::NAN);
    let p = proof["projection"].as_array().ok_or_else(|| bad("proof projection"))?;
    need((f(&p[0]) - GAMEPLAY_P00 as f64).abs() < 1e-5 && (f(&p[5]) - GAMEPLAY_P11 as f64).abs() < 1e-5, "proof P00/P11")?;
    need((f(&proof["projectionNear"]) - 10.).abs() < 1e-9, "proof near 10")?;
    let v = proof["nativeView"].as_array().ok_or_else(|| bad("proof nativeView"))?;
    for row in 0..3 {
        for col in 0..3 {
            need((f(&v[row * 4 + col]) - GAMEPLAY_NATIVE_ROTATION[row * 3 + col] as f64).abs() < 1e-6, "proof nativeView rotation")?;
        }
    }
    let c = &proof["controls"][0];
    need(c["mode"] == 0 && (f(&c["distance"]) - GAMEPLAY_MODE0_DISTANCE).abs() < 1e-9, "proof mode-0 distance")?;
    for i in 0..3 {
        need((f(&c["offset"][i]) - GAMEPLAY_MODE0_OFFSET[i] as f64).abs() < 1e-3, "proof mode-0 offset")?;
    }
    let c1 = &proof["controls"][1];
    need(c1["mode"] == 1 && (f(&c1["distance"]) - GAMEPLAY_MODE1_DISTANCE).abs() < 1e-9, "proof mode-1 distance")?;
    for i in 0..3 {
        need((f(&c1["offset"][i]) - GAMEPLAY_MODE1_OFFSET[i] as f64).abs() < 1e-3, "proof mode-1 offset")?;
    }
    need((f(&proof["fovDegrees"]) - 3.436_715_841).abs() < 1e-6, "proof fov")?;
    Ok(())
}
/// Original run speed: Run9 path velocity 2304 -> 0.5625 subtiles/tick x 2 HD
/// units x 25 ticks/s.
pub const RUN_HD_UNITS_PER_SECOND: f32 = 28.125;

/// 878d: the SourceBank unit-light flag (PSb2[20].x bit 1, value 2) is ON for terrain
/// (Standard props: see map_standard::STANDARD_UNIT_LIGHT): every Act I outdoor terrain entity and prop carries the original lightMask 19
/// (scene lights 1 | unit light 2 | decals 16) and the object CB builder writes it to CB2[20].x
/// (STATIC). This replaces the 878 host default
/// OFF (source host default). Foliage stays OFF until its Foliage23 caller projection admits a
/// unit light in the consumed t4 count (the projection proves t33 unobserved only for count 0).
/// The Terrain53 projection specializes only the bit-16 gate (UNOBS t30..t32
/// samples unobserved under bit 16 off); bit 1 stays a dynamic branch in the
/// projected program, so the same program is valid with the flag word 0.
pub const UNIT_LIGHT_FLAG: bool = true;
fn check_flags(b: &[u8]) -> Result<()> {
    let flags = u32::from_le_bytes(b[16 * 1536 + 320..16 * 1536 + 324].try_into().unwrap());
    need(flags & 16 == 0 && (flags & 2 != 0) == UNIT_LIGHT_FLAG, "Terrain bank flag: bit16 off, unit light per host policy")
}
/// CPU-only setter check used by the preflight (same canonical setter).
pub fn preflight_bank(bank: &[u8], frame: &AuthoredFrame, rows: &MapSetterRows) -> Result<Vec<u8>> {
    let b = patch_map_bank45(bank, frame, &rows.sh, &rows.day, &rows.exposure, UNIT_LIGHT_FLAG)?;
    check_flags(&b)?;
    Ok(b)
}
/// CPU-side facts of one window's original terrain domain (no GPU access).
pub struct TerrainSourceFacts {
    pub original_bank: Vec<u8>,
    pub camera: OriginalCamera,
    pub bounds: [f32; 4],
    pub generated: u32,
    pub params: d2r_shader::terrain::DrawParameters,
    pub domains: Vec<u8>,
    /// (slot, uploaded texture identity) in t34..t37 order.
    pub images: Vec<(u32, String)>,
}
/// Every source-side admission check of the terrain domain: SourceBank
/// profile, native1080 extent, raw28 3-control-point patch list (the original
/// HS input; the factor-1 prefix expands each patch to one triangle), whole
/// bank with base flags 0, original camera, exact t34..t37 image walk and the
/// composed draw ranges.
pub fn check_source(source: &RendererPrepared) -> Result<TerrainSourceFacts> {
    source.check().map_err(prep)?;
    let packet = source.packet(0).map_err(prep)?;
    need(packet.profile() == src::Profile::SourceBank, "SourceBank45 terrain packet")?;
    need(packet.extent() == [WIDTH, HEIGHT], "native1080 source extent")?;
    let m = packet.terrain();
    // The empty terrain mesh (no vertex, no index) of a window without a TerrainMaterial
    // model (`renderer_prep::empty_terrain`). It keeps the bank and image walk and has nothing to draw.
    let empty = src::empty_terrain(m.vertex_count(), m.index_count());
    need(
        m.stride() == 28 && m.topology() == src::Topology::PatchList3 && m.index_count() % 3 == 0 && (m.index_count() > 0 || empty),
        "raw28 3-control-point patch-list terrain mesh",
    )?;
    let original_bank = read(m.constants())?;
    need(original_bank.len() == BANK_BYTES, "whole28 bank")?;
    need(u32::from_le_bytes(original_bank[16 * 1536 + 320..16 * 1536 + 324].try_into().unwrap()) == 0, "original base material flags 0")?;
    let camera = OriginalCamera::from_bank(&original_bank)?;
    let vertices = read(m.vertices())?;
    let indices = read(m.indices())?;
    let mut bounds = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for row in vertices.chunks_exact(28) {
        let p: [f32; 4] = words_f32(row, 0);
        bounds[0] = bounds[0].min(p[0]);
        bounds[1] = bounds[1].min(p[2]);
        bounds[2] = bounds[2].max(p[0]);
        bounds[3] = bounds[3].max(p[2]);
    }
    let mut found = BTreeMap::new();
    for b in m.bindings() {
        need(b.stage() == src::BindingStage::VertexPixelMask(2), "terrain images are pixel-stage")?;
        let h = b.header().ok_or_else(|| bad("terrain image header"))?;
        need(found.insert(b.slot(), (h, b.texture().clone())).is_none(), "duplicate terrain image slot")?;
    }
    need(found.keys().copied().collect::<Vec<_>>() == IMAGES.map(|i| i.0), "exact original terrain image walk t34..t37")?;
    let mut images = vec![];
    for (slot, kind, format) in IMAGES {
        let (h, tex) = &found[&slot];
        // terrain_packet A8: the ring t35/t36 arrive as RGBA8 UNORM (DXGI 28, the game's format) or
        // as the old RGBA32F (2); both slots carry the same form.
        let ring8 = matches!(slot, 35 | 36) && h[7] == 28;
        need(h[2] == kind && (h[7] == format || ring8), "original terrain image kind/format")?;
        let d = tex.descriptor();
        need(d.layers == if slot == 34 { 6 } else { 1 } && d.width > 0 && d.mips > 0, "original terrain image shape")?;
        images.push((slot, tex.identity().to_string()));
    }
    need(found[&35].0[7] == found[&36].0[7], "original terrain ring t35/t36 of mixed format")?;
    let generated = m.index_count();
    let params = d2r_shader::terrain::DrawParameters {
        vertex_word_base: 0,
        index_word_base: 0,
        first_index: 0,
        generated_first_vertex: 0,
        domain_word_base: 0,
        source_base_vertex: 0,
        vertex_count: m.vertex_count(),
        generated_vertex_count: generated,
    };
    let domains = if empty { Vec::new() } else { domain_basis(generated)? };
    if !empty {
        params.validate_ranges(&vertices, &indices, &domains)?;
    }
    Ok(TerrainSourceFacts { original_bank, camera, bounds, generated, params, domains, images })
}
/// One streamed window's terrain domain bound to its genuinely uploaded GPU
/// resources. Retains the upload lease (UploadedHandles) and the payload-free source token
/// (bank_template P3: no RendererPrepared after bind, so the window's CPU payload can go).
pub struct TerrainWindow {
    window: Window,
    token: PreparedToken,
    /// (slot, uploaded texture identity) in t34..t37 order, copied at bind.
    images: Vec<(u32, String)>,
    handles: UploadedHandles,
    original_bank: Vec<u8>,
    _domain: wgpu::Buffer,
    _draw: wgpu::Buffer,
    _views: Vec<wgpu::TextureView>,
    /// None for an empty terrain mesh (nothing to draw; its bank and images stay).
    groups: Option<[wgpu::BindGroup; 3]>,
    generated: u32,
    pub bounds: [f32; 4],
    pub camera: OriginalCamera,
}
fn read(v: &src::ByteView) -> Result<Vec<u8>> {
    let mut b = vec![0; v.len() as usize];
    v.read_exact_at(0, &mut b).map_err(prep)?;
    Ok(b)
}
impl TerrainWindow {
    pub fn bind(
        device: &wgpu::Device,
        pipeline: &TerrainPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        ring: &BankRing,
    ) -> Result<Self> {
        need(ring.places.terrain, "the terrain's own bank ring")?;
        Self::bind_ring(device, pipeline, uploaded, window, source, &ring.buffer)
    }
    /// [`Self::bind`] with only the bank ring's buffer (the [`BankRing`] itself stays with its
    /// frame-thread owner; a binder thread holds a clone of the buffer handle).
    pub fn bind_ring(
        device: &wgpu::Device,
        pipeline: &TerrainPipeline,
        uploaded: &gpu::UploadedWindow,
        window: &Window,
        source: &RendererPrepared,
        ring_buffer: &wgpu::Buffer,
    ) -> Result<Self> {
        source.check().map_err(prep)?;
        let ticket = source.ticket().map_err(prep)?;
        need(ticket.key() == window.key && ticket.content() == window.content, "window/source ticket association")?;
        let handles = uploaded.source_handles(source).map_err(rt)?;
        handles.check(source).map_err(rt)?;
        let facts = check_source(source)?;
        let images = facts.images.clone();
        let m = source.packet(0).map_err(prep)?.terrain();
        // mesh: the upload plan's key (backing identity for terrain views), no content hash.
        let key = |v: &src::ByteView, role| -> Result<Key> { gpu::buffer_key(v, role).map_err(rt) };
        let find = |k: &Key| -> Result<&Raw> {
            handles
                .resources()
                .find(|(kk, _)| *kk == k)
                .map(|(_, r)| r)
                .ok_or_else(|| bad(format!("uploaded terrain resource absent: {k:?}")))
        };
        let buffer = |k: Key, usage: wgpu::BufferUsages| -> Result<gpu::BufferRange> {
            match find(&k)? {
                Raw::Buffer(b) if b.usage().contains(usage) => Ok(b.clone()),
                _ => Err(bad("uploaded terrain buffer role/usage")),
            }
        };
        // An empty terrain mesh (generated 0 after the source checks) has no uploaded vertex or index view.
        let geometry = if facts.generated == 0 {
            None
        } else {
            Some((buffer(key(m.vertices(), BufferRole::Vertex)?, wgpu::BufferUsages::STORAGE)?, buffer(key(m.indices(), BufferRole::Index)?, wgpu::BufferUsages::STORAGE)?))
        };
        // The uploaded original bank is retained; the drawn bank is its current
        // SourceBank setter result, rewritten per frame (never in place).
        let _uploaded_bank = buffer(key(m.constants(), BufferRole::ConstantBank)?, wgpu::BufferUsages::UNIFORM)?;
        let mut views = Vec::new();
        for (slot, identity) in &facts.images {
            let Raw::Texture(t) = find(&Key::Texture(identity.clone()))? else {
                return Err(bad("uploaded terrain texture role"));
            };
            views.push(t.create_view(&wgpu::TextureViewDescriptor {
                label: Some("878 original terrain image"),
                dimension: Some(if *slot == 34 { wgpu::TextureViewDimension::Cube } else { wgpu::TextureViewDimension::D2 }),
                ..Default::default()
            }));
        }
        let TerrainSourceFacts { original_bank, camera, bounds, generated, params, domains, .. } = facts;
        use wgpu::util::DeviceExt;
        let domain = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("878 explicit factor1 domain basis"),
            contents: &domains,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let draw = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("878 draw address words"),
            contents: &params.uniform_bytes(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let root = |r: u32| wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: ring_buffer, offset: terrain_root_at(r as usize), size: wgpu::BufferSize::new(1536) });
        let g0 = vec![wgpu::BindGroupEntry { binding: 0, resource: root(0) }, wgpu::BindGroupEntry { binding: 3, resource: root(3) }];
        let mut g1 = vec![];
        for b in [0u32, 1, 2, 3, 6, 10] {
            g1.push(wgpu::BindGroupEntry { binding: b, resource: root(14 + b) });
        }
        for (b, l) in [36u32, 37, 40].into_iter().zip(&pipeline.lights) {
            g1.push(wgpu::BindGroupEntry { binding: b, resource: l.as_entire_binding() });
        }
        for (i, v) in views.iter().enumerate() {
            g1.push(wgpu::BindGroupEntry { binding: 32 + IMAGES[i].0, resource: wgpu::BindingResource::TextureView(v) });
        }
        for (b, s) in [128u32, 129].into_iter().zip(&pipeline.samplers) {
            g1.push(wgpu::BindGroupEntry { binding: b, resource: wgpu::BindingResource::Sampler(s) });
        }
        let groups = geometry.as_ref().map(|(vb, ib)| { // No draw groups for an empty terrain mesh
        let g2: Vec<_> = [vb.as_entire_binding(), ib.as_entire_binding(), domain.as_entire_binding(), draw.as_entire_binding()]
            .into_iter()
            .enumerate()
            .map(|(b, resource)| wgpu::BindGroupEntry { binding: b as u32, resource })
            .collect();
        let entries = [g0, g1, g2];
        let groups = std::array::from_fn(|g| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("878 Terrain exact source and current views"),
                layout: &pipeline.layouts[g],
                entries: &entries[g],
            })
        });
        drop(entries);
        groups
        });
        Ok(Self {
            window: window.clone(),
            token: source.token(),
            images,
            handles,
            original_bank,
            _domain: domain,
            _draw: draw,
            _views: views,
            groups,
            generated,
            bounds,
            camera,
        })
    }
    pub fn window(&self) -> &Window {
        &self.window
    }
    pub fn generated_vertices(&self) -> u32 {
        self.generated
    }
    /// Live source/upload association; refuses after ticket withdrawal.
    pub fn check(&self) -> Result<()> {
        self.handles.check_token(&self.token).map_err(rt)
    }
    /// Canonical SourceBank current-frame setter on this window's original bank.
    pub fn current_bank(&self, frame: &AuthoredFrame, rows: &MapSetterRows) -> Result<Vec<u8>> {
        let b = patch_map_bank45(&self.original_bank, frame, &rows.sh, &rows.day, &rows.exposure, UNIT_LIGHT_FLAG)?;
        check_flags(&b)?;
        Ok(b)
    }
    /// Canonical setter written straight into this frame's coalesced ring slot.
    pub fn stage_frame(&self, frame: &AuthoredFrame, rows: &MapSetterRows, ring: &mut BankRing) -> Result<u32> {
        let b = self.current_bank(frame, rows)?;
        ring.stage(&b)
    }
    /// The window's original terrain bank (setter input).
    pub fn original_bank(&self) -> &[u8] {
        &self.original_bank
    }
    /// 1121 actor donor without a Standard draw: this window's environment images t34 (cube), t35, t37
    /// (the same packet images the window's Standard draws register).
    pub fn donor_images(&self) -> Result<Vec<(u32, wgpu::TextureView)>> {
        self.token.check().map_err(prep)?;
        need(self.images.iter().map(|i| i.0).eq([34, 35, 36, 37]) && self._views.len() == 4, "terrain image walk t34..t37")?;
        Ok(vec![(34, self._views[0].clone()), (35, self._views[1].clone()), (37, self._views[3].clone())])
    }
    /// 887c: t34 cube / t37 views of the original terrain image walk with their source identities
    /// (FastLit particle PS inputs of the same frame environment).
    pub fn lit_images(&self) -> Result<[(String, wgpu::TextureView); 2]> {
        self.token.check().map_err(prep)?;
        need(self.images.len() == 4 && self.images[0].0 == 34 && self.images[3].0 == 37 && self._views.len() == 4, "terrain image walk t34..t37")?;
        Ok([(self.images[0].1.clone(), self._views[0].clone()), (self.images[3].1.clone(), self._views[3].clone())])
    }
    /// `slot_offset` is the ring byte offset returned for this frame's staged bank.
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, slot_offset: u32) {
        let Some(groups) = &self.groups else { return }; // An empty terrain mesh draws nothing
        pass.set_bind_group(0, &groups[0], &[slot_offset; 2]);
        pass.set_bind_group(1, &groups[1], &[slot_offset; 6]);
        pass.set_bind_group(2, &groups[2], &[]);
        pass.draw(0..self.generated, 0..1);
    }
}

/// Current-frame terrain-domain coverage: which windows were recorded into
/// which submission, completed only by the real queue callback (fence).
pub struct TerrainCoverage {
    pub frame_ordinal: u64,
    pub windows: Vec<Window>,
    pub recorded_draws: usize,
    pub generated_vertices: u64,
    pub required_current: Vec<Window>,
    completed: Arc<AtomicBool>,
}
impl TerrainCoverage {
    pub fn new(frame_ordinal: u64, required_current: Vec<Window>) -> Self {
        Self { frame_ordinal, windows: vec![], recorded_draws: 0, generated_vertices: 0, required_current, completed: Arc::new(AtomicBool::new(false)) }
    }
    pub fn recorded(&mut self, w: &TerrainWindow) {
        self.windows.push(w.window.clone());
        self.recorded_draws += 1;
        self.generated_vertices += w.generated as u64;
    }
    /// Every Current window was recorded for this frame's terrain domain.
    pub fn covers_current(&self) -> bool {
        self.required_current.iter().all(|w| self.windows.contains(w))
    }
    /// Install after submit; the flag is set only by the queue's own callback.
    pub fn on_submitted(&self, queue: &wgpu::Queue) {
        let c = self.completed.clone();
        queue.on_submitted_work_done(move || c.store(true, Ordering::Release));
    }
    pub fn completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }
}

/// IEEE half to f32 for diagnostic readback only.
pub fn f16_to_f32(h: u16) -> f32 {
    let s = ((h >> 15) & 1) as u32;
    let e = ((h >> 10) & 0x1f) as u32;
    let m = (h & 0x3ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s << 31
        } else {
            let mut e = 127 - 15 + 1;
            let mut m = m;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            (s << 31) | (e << 23) | ((m & 0x3ff) << 13)
        }
    } else if e == 31 {
        (s << 31) | 0x7f80_0000 | (m << 13)
    } else {
        (s << 31) | ((e + 127 - 15) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}
/// Diagnostic view transfer of the raw HDR terrain target: clamp to [0,1] and
/// sRGB-encode. NOT the original display/tonemap chain (unresolved here).
pub fn diagnostic_srgb(rgba16f_row: &[u8], out: &mut Vec<u8>) {
    for px in rgba16f_row.chunks_exact(8) {
        for c in 0..3 {
            let v = f16_to_f32(u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]));
            let v = if v.is_nan() { 0. } else { v.clamp(0., 1.) };
            let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 };
            out.push((s * 255. + 0.5) as u8);
        }
    }
}

#[cfg(test)]
mod terrain_tests {
    use super::*;
    fn bank_with_original_camera() -> Vec<u8> {
        // Exact rows of the streamed windows' captured camera (draw-224-16).
        let vr: M4 = [
            0.788_010_8, 0.471_624_05, -0.395_739_56, 0., -0., 0.642_787_6, 0.766_044_4, 0., 0.615_661_5, -0.603_651_3, 0.506_523_55, 0., -568.362_85, 9.799_87, -238.223_07, 1.,
        ];
        let view = mul(&vr, &reflect_z());
        let mut proj = [0.; 16];
        proj[0] = 1.08055;
        proj[5] = 1.92098;
        proj[10] = 1.001;
        proj[11] = 1.;
        proj[14] = -1.001;
        let vp = mul(&view, &proj);
        let mut b = vec![0u8; BANK_BYTES];
        for (i, v) in vr.iter().enumerate() {
            b[3 * 1536 + 80 + i * 4..3 * 1536 + 84 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in vp.iter().enumerate() {
            b[3 * 1536 + 336 + i * 4..3 * 1536 + 340 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }
    #[test]
    fn original_camera_inverts_setter_rows_and_finds_ground_focus() {
        let c = OriginalCamera::from_bank(&bank_with_original_camera()).unwrap();
        assert!((c.focus[0] - 440.).abs() < 0.05 && (c.focus[2] - 360.).abs() < 0.05, "{:?}", c.focus);
        assert!((c.focus_distance - 230.).abs() < 0.05);
        assert!((c.projection[5] - 1.92098).abs() < 1e-3 && (c.projection[11] - 1.).abs() < 1e-4);
        // Translating the focus translates the eye by the same vector.
        let v = c.view_at([2560., 0., 320.]);
        let iv = inverse(&v).unwrap();
        assert!((iv[12] - (c.eye[0] + 2120.)).abs() < 0.05 && (iv[14] - (c.eye[2] - 40.)).abs() < 0.05);
        let f = c.ground_footprint([2560., 0., 320.]).unwrap();
        assert!(f[0] < 2560. && f[2] > 2560. && f[1] < 320. && f[3] > 320.);
        // 878d: the window camera converts to reversed infinite-far with its near plane (1.0).
        let r = c.reversed_z().unwrap();
        assert_eq!(depth_convention(&r.projection).unwrap(), DepthConvention::Reversed);
        assert!((r.projection[14] - 1.).abs() < 1e-3, "{:?}", r.projection);
        let g = r.ground_footprint([2560., 0., 320.]).unwrap();
        assert!(g[0] < 2560. && g[2] > 2560. && g[1] < 320. && g[3] > 320.);
    }
    #[test]
    fn output_extent_frame_and_setter_rows() {
        for ext in [
            [1920, 1080],
            [2560, 1440],
            [3840, 2160],
            [2560, 1600],
            [1920, 1200],
            [2560, 1369],
            [1366, 768],
            [1280, 960],
            [3440, 1440],
            [4096, 4096],
        ] {
            assert!(check_output_extent(ext).is_ok(), "expected output extent {ext:?} to be accepted");
        }
        for ext in [[0, 0], [0, 1080], [1920, 0], [4097, 1080], [1920, 4097], [5120, 1440], [5120, 2880], [7680, 4320]] {
            assert!(check_output_extent(ext).is_err(), "expected output extent {ext:?} to be rejected");
        }
        let c = OriginalCamera::gameplay([2300., 0., 220.]).unwrap().reversed_z().unwrap();
        let n = c.frame([2300., 0., 220.], 1.);
        let u = c.with_extent([3840, 2160]).unwrap().frame([2300., 0., 220.], 1.);
        let w = c.with_extent([2560, 1600]).unwrap().frame([2300., 0., 220.], 1.);
        let uw = c.with_extent([3440, 1440]).unwrap().frame([2300., 0., 220.], 1.);
        assert_eq!((n.width, n.height, u.width, u.height), (1920, 1080, 3840, 2160));
        assert_eq!((w.width, w.height, uw.width, uw.height), (2560, 1600, 3440, 1440));
        assert_eq!((n.view, n.projection), (u.view, u.projection));
        for ext in [[2560, 1369], [1366, 768], [1280, 960]] {
            assert!(c.with_extent(ext).is_ok(), "expected with_extent({ext:?}) to be accepted");
        }
        for ext in [[0, 1080], [1920, 0], [5120, 1440], [5120, 2880], [4097, 1080], [1920, 4097]] {
            assert!(c.with_extent(ext).is_err(), "expected with_extent({ext:?}) to be rejected");
        }
        let rows = |f: &AuthoredFrame| {
            let mut k = bank_with_original_camera();
            for i in [0usize, 5, 10, 15] {
                k[i * 4..i * 4 + 4].copy_from_slice(&1f32.to_le_bytes());
            }
            let b = crate::standard_rock_component::patch_map_bank45(&k, f, &[0; 144], &[0; 80], &[0; 1568], false).unwrap();
            [3usize, 17].map(|r| b[r * 1536..r * 1536 + 32].to_vec())
        };
        let want = |e: [u32; 2]| {
            let v: Vec<u8> = [e[0] as f32, e[1] as f32, 1. / e[0] as f32, 1. / e[1] as f32].iter().flat_map(|x| x.to_le_bytes()).collect();
            [v.repeat(2), v.repeat(2)]
        };
        assert_eq!(rows(&n), want([1920, 1080]));
        assert_eq!(rows(&u), want([3840, 2160]));
        assert_eq!(rows(&w), want([2560, 1600]));
        assert_eq!(rows(&uw), want([3440, 1440]));
    }
    /// grass_clutter: the setter writes CB3 rows 13..16 (P, read by vs_clutter_v) so that rows 5..8
    /// x rows 13..16 = rows 21..24, in both stages; zero rows there left every clutter vertex at
    /// clip 0. At the test position (1135, 0, 575), a clutter vertex's clip position (the VS path:
    /// world x rows 5..8, then x rows 13..16) is finite, inside the reverse-Z frustum and equals
    /// the foliage path's clip position (world x rows 21..24) for the same world point.
    #[test]
    fn clutter_setter_writes_projection_rows() {
        let at = [1135f32, 0., 575.];
        let c = OriginalCamera::gameplay(at).unwrap().reversed_z().unwrap();
        let f = c.with_extent([3840, 2160]).unwrap().frame(at, 1.);
        let mut k = bank_with_original_camera();
        for i in [0usize, 5, 10, 15] {
            k[i * 4..i * 4 + 4].copy_from_slice(&1f32.to_le_bytes());
        }
        let b = crate::standard_rock_component::patch_map_bank45(&k, &f, &[0; 144], &[0; 80], &[0; 1568], false).unwrap();
        let m = |at: usize| -> M4 { std::array::from_fn(|i| f32::from_le_bytes(b[at + i * 4..at + i * 4 + 4].try_into().unwrap())) };
        for stage in 0..2 {
            let base = (stage * 14 + 3) * 1536;
            let (v, p, vp) = (m(base + 80), m(base + 208), m(base + 336));
            assert!(p.iter().any(|x| *x != 0.), "stage {stage}: rows 13..16 zero");
            let got = mul(&v, &p);
            for i in 0..16 {
                assert!((got[i] - vp[i]).abs() <= 1e-4 * vp[i].abs().max(1.), "stage {stage} [{i}]: {} vs {}", got[i], vp[i]);
            }
            let row = |x: [f32; 4], m: &M4| -> [f32; 4] { std::array::from_fn(|k| (0..4).map(|i| x[i] * m[i * 4 + k]).sum()) };
            for w in [[at[0], 0., at[2], 1.], [at[0] + 4., 0.5, at[2] - 3., 1.], [at[0] - 6., 1., at[2] + 5., 1.]] {
                let clutter = row(row(w, &v), &p);
                let foliage = row(w, &vp);
                assert!(clutter.iter().all(|x| x.is_finite()), "stage {stage} {w:?}: {clutter:?}");
                let cw = clutter[3];
                assert!(cw > 0. && clutter[0].abs() <= cw && clutter[1].abs() <= cw && clutter[2] > 0. && clutter[2] <= cw, "stage {stage} {w:?} outside the frustum: {clutter:?}");
                for k in 0..4 {
                    assert!((clutter[k] - foliage[k]).abs() <= 1e-3 * foliage[k].abs().max(1.), "stage {stage} {w:?}: clutter {clutter:?} foliage {foliage:?}");
                }
            }
        }
    }
    #[test]
    fn gameplay_camera_is_the_reference_mode1_framing() {
        let c = OriginalCamera::gameplay([2560., 0., 320.]).unwrap();
        assert!((c.focus_distance as f64 - GAMEPLAY_DISTANCE).abs() < 1e-3 && GAMEPLAY_DISTANCE == GAMEPLAY_MODE1_DISTANCE);
        // 45 deg yaw, 30 deg pitch: forward (-.612, -.5, -.612) in the LH host basis.
        assert!((c.forward[0] + 0.612_372).abs() < 1e-5 && (c.forward[1] + 0.5).abs() < 1e-5 && (c.forward[2] + 0.612_372).abs() < 1e-5, "{:?}", c.forward);
        // The selected position projects to the screen centre (within the
        // original offset/quaternion rounding: 0.707 units of view y).
        let vp = mul(&c.view, &c.projection);
        let p = [2560f32, 0., 320., 1.];
        let clip: Vec<f32> = (0..4).map(|k| (0..4).map(|i| p[i] * vp[i * 4 + k]).sum()).collect();
        assert!((clip[0] / clip[3]).abs() < 1e-3 && (clip[1] / clip[3]).abs() < 0.05, "{clip:?}");
        // Ground footprint at 1920x1080 is ~76-80 x 85 HD units (gameplay scale).
        let f = c.ground_footprint([2560., 0., 320.]).unwrap();
        let (w, d) = (f[2] - f[0], f[3] - f[1]);
        // Mode 1 (885.1 units): ~142 x 142 HD units axis-aligned.
        assert!(w > 120. && w < 165. && d > 120. && d < 165., "axis-aligned {w}x{d}");
        // view_at translation keeps the framing.
        let moved = OriginalCamera::gameplay([2600., 0., 300.]).unwrap();
        let v = c.view_at([2600., 0., 300.]);
        assert!(v.iter().zip(&moved.view).all(|(a, b)| (a - b).abs() < 1e-2));
        // 878d: original reversed infinite-far depth: the selected position (view z ~885) maps
        // to 10/885, the near plane to 1; the footprint equals the old forward stand-in's.
        assert_eq!(depth_convention(&c.projection).unwrap(), DepthConvention::Reversed);
        assert!((clip[2] / clip[3] - 10. / clip[3]).abs() < 1e-6 && (clip[3] - GAMEPLAY_DISTANCE as f32).abs() < 1., "{clip:?}");
        assert!((view_depth(&c.projection, clip[2] / clip[3]).unwrap().unwrap() - clip[3]).abs() < 1e-2);
        assert_eq!(view_depth(&c.projection, 0.).unwrap(), None);
        let mut fwd = c.clone();
        let (n, fa) = (RETAINED_LAYOUT_NEAR, RETAINED_LAYOUT_FAR);
        fwd.projection[10] = fa / (fa - n);
        fwd.projection[14] = -n * fa / (fa - n);
        assert_eq!(depth_convention(&fwd.projection).unwrap(), DepthConvention::Forward);
        let back = reversed_projection(&fwd.projection).unwrap();
        assert!(back.iter().zip(&c.projection).all(|(a, b)| (a - b).abs() < 1e-4), "{back:?}");
        let g = fwd.ground_footprint([2560., 0., 320.]).unwrap();
        assert!(g.iter().zip(&f).all(|(a, b)| (a - b).abs() < 0.05), "{g:?} vs {f:?}");
    }
    /// 930: original zoom FOV formula (constants 24/400): zoom 1 is the
    /// pinned 3.4367 deg projection. Zoom 2.25 (end of the original ease) gives 1.5278 deg on the CPU,
    /// scaling P00/P11 by 2.25x and shrinking the footprint by the same factor.
    #[test]
    fn gameplay_zoom_is_the_original_fov_formula() {
        assert!((gameplay_zoom_fov_deg(1.0) - 3.436_716).abs() < 1e-5);
        assert!((gameplay_zoom_fov_deg(GAMEPLAY_ZOOM_TO) - 1.527_797).abs() < 1e-5);
        assert!((gameplay_projection_scale(1.0) - GAMEPLAY_P11).abs() < 1e-3);
        let c = OriginalCamera::gameplay([2560., 0., 320.]).unwrap();
        assert_eq!(c.with_zoom(1.0).unwrap().projection, c.projection);
        let z = c.with_zoom(GAMEPLAY_ZOOM_TO).unwrap();
        assert!((z.projection[5] / c.projection[5] - 2.25).abs() < 1e-4 && (z.projection[0] / c.projection[0] - 2.25).abs() < 1e-4);
        assert_eq!(z.view, c.view);
        assert!(c.with_zoom(2.5).is_err() && c.with_zoom(0.9).is_err());
        let (f0, f1) = (c.ground_footprint([2560., 0., 320.]).unwrap(), z.ground_footprint([2560., 0., 320.]).unwrap());
        let r = (f0[2] - f0[0]) / (f1[2] - f1[0]);
        assert!(r > 2.1 && r < 2.4, "footprint ratio {r}");
    }
    #[test]
    fn gameplay_camera_matches_authored_rotation_projection() {
        use glam::{Mat4, Vec3};

        // Build a finite forward-depth camera independently, with 45° yaw, 30° pitch
        // and a 24 mm vertical aperture at 400 mm. Convert the view to host +Z.
        let target = Vec3::from_array(CONTRACT_TARGET);
        let (sin, cos) = 30_f32.to_radians().sin_cos();
        let diagonal = cos * std::f32::consts::FRAC_1_SQRT_2;
        let eye = target + CONTRACT_DISTANCE * Vec3::new(diagonal, sin, diagonal);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y).to_cols_array();
        let projection = Mat4::perspective_lh(2. * (12_f32 / 400.).atan(), 16. / 9., 10., 10_000.);
        let g = OriginalCamera::gameplay([0.; 3]).unwrap();
        let mut authored = OriginalCamera {
            view: mul(&view, &reflect_z()),
            projection: projection.to_cols_array(),
            eye: eye.to_array(),
            forward: (target - eye).normalize().to_array(),
            focus: CONTRACT_TARGET,
            focus_distance: CONTRACT_DISTANCE,
            extent: NATIVE_EXTENT,
        };
        assert!(g.same_rotation_projection(&authored, 1e-5));
        assert!(!g.same_rotation_projection(&authored.with_zoom(2.).unwrap(), 1e-5));
        authored.view[0] = -authored.view[0];
        assert!(!g.same_rotation_projection(&authored, 1e-5));
    }
    #[test]
    #[ignore = "requires the pinned camera binary supplied via D2R_CONTRACT_CAMERA"]
    fn gameplay_camera_matches_contract_rotation_projection() {
        let path = std::env::var_os("D2R_CONTRACT_CAMERA").expect("set D2R_CONTRACT_CAMERA to the camera binary");
        let contract = OriginalCamera::from_contract(&std::fs::read(path).unwrap()).unwrap();
        let g = OriginalCamera::gameplay([0., 0., 0.]).unwrap();
        assert!(g.same_rotation_projection(&contract, 1e-5));
    }
    #[test]
    #[ignore = "requires the camera proof JSON supplied via D2R_GAMEPLAY_CAMERA_PROOF"]
    fn gameplay_camera_constants_match_proof() {
        let path = std::env::var_os("D2R_GAMEPLAY_CAMERA_PROOF").expect("set D2R_GAMEPLAY_CAMERA_PROOF to the camera proof JSON");
        let proof = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        check_gameplay_proof(&proof).unwrap();
    }
    #[test]
    fn demand_marks_visible_current_and_lookahead_forecast() {
        let tiles: Vec<_> = [(224, 16), (240, 16), (256, 16), (272, 16)]
            .iter()
            .map(|(x, z)| WindowTile { key: format!("{x}-{z}"), bounds: [*x as f32 * 10., *z as f32 * 10., *x as f32 * 10. + 160., *z as f32 * 10. + 160.] })
            .collect();
        let d = demand(&tiles, [2300., 200., 2420., 300.], [1., 0.], 200.);
        assert_eq!(d, vec![("224-16".into(), Priority::Current), ("240-16".into(), Priority::Current), ("256-16".into(), Priority::Forecast)]);
    }
    #[test]
    fn path_is_constant_speed_and_reports_end() {
        let p = [[0., 0.], [10., 0.], [10., 10.]];
        let (f, d, end) = path_focus(&p, 15.);
        assert_eq!((f, d, end), ([10., 0., 5.], [0., 1.], false));
        assert!(path_focus(&p, 25.).2);
    }
    #[test]
    fn unused_rest_of_last_slot_of_roots_stays_out() {
        let mut places = BankPlaces::new(3, 4, 256);
        places.begin_frame(1);
        places.stage(&[1; BANK_BYTES]).unwrap();
        assert_eq!(places.staged(), (4 * BANK_BYTES as u64, &[1; BANK_BYTES][..]));
        places.stage_root(&[2; 1536]).unwrap();
        assert_eq!(places.stage_root(&[3; 1536]).unwrap() as usize, 5 * BANK_BYTES + 1536);
        let (_, staged) = places.staged();
        assert_eq!((staged.len(), staged[staged.len() - 1]), (BANK_BYTES + 2 * 1536, 3));
        places.stage(&[4; BANK_BYTES]).unwrap();
        assert_eq!(places.staged().1.len(), 3 * BANK_BYTES);
        places.begin_frame(2);
        for _ in 0..28 {
            places.stage_root(&[5; 1536]).unwrap();
        }
        assert_eq!(places.staged().1, [5; BANK_BYTES]);
    }
    #[test]
    fn terrain_ring_holds_every_root_terrain_binds_at_its_place() {
        let bound: Vec<usize> = [0, 3].into_iter().chain(PIXEL_BINDINGS.into_iter().filter(|b| *b < 14).map(|b| 14 + b as usize)).collect();
        assert_eq!(bound, TERRAIN_ROOTS);
        let banks: Vec<Vec<u8>> = (0..3u32).map(|w| (0..BANK_BYTES as u32 / 4).flat_map(|i| (w << 24 | i).to_le_bytes()).collect()).collect();
        let mut places = BankPlaces::terrain(3, 3, 256);
        let mut buffer = vec![0u8; 3 * 3 * places.place()];
        for frame in 0..4 {
            places.begin_frame(frame);
            let offsets: Vec<u32> = banks.iter().map(|b| places.stage(b).unwrap()).collect();
            assert!(places.stage(&banks[0]).is_err());
            let (at, staged) = places.staged();
            assert_eq!(staged.len(), 3 * 8 * 1536);
            buffer[at as usize..at as usize + staged.len()].copy_from_slice(staged);
            for (bank, offset) in banks.iter().zip(offsets) {
                assert_eq!(offset % 256, 0);
                for r in TERRAIN_ROOTS {
                    let from = offset as usize + terrain_root_at(r) as usize;
                    assert_eq!(buffer[from..from + 1536], bank[r * 1536..(r + 1) * 1536], "frame {frame}, root {r}");
                }
            }
        }
    }
    #[test]
    fn explicit_domain_basis_has_three_distinct_unit_corners() {
        let b = domain_basis(6).unwrap();
        assert_eq!(b.len(), 72);
        let w: Vec<u32> = b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(&w[..9], &[0, 0, 0x3f800000, 0x3f800000, 0, 0, 0, 0x3f800000, 0]);
        assert!(domain_basis(4).is_err() && domain_basis(0).is_err());
    }
    #[test]
    fn refusals_name_every_unadmitted_domain() {
        let r = refused_domains();
        assert_eq!(r.len(), 4);
        assert!(!r.iter().any(|(_, f)| *f == Frontier::StandardOriginalCallerDomain));
        assert!(r.iter().any(|(_, f)| *f == Frontier::FoliageOriginalCallerDomain));
        assert!(terrain_open_frontiers().contains(&Frontier::CurrentSourceLightGridAdmission));
    }
    #[test]
    fn half_decode_and_diagnostic_transfer() {
        assert_eq!(f16_to_f32(0x3c00), 1.);
        assert_eq!(f16_to_f32(0xc000), -2.);
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24));
        let mut out = vec![];
        diagnostic_srgb(&[0, 0x3c, 0, 0, 0, 0x7c, 0, 0], &mut out);
        assert_eq!(out, vec![255, 0, 255]);
    }

    #[test]
    fn terrain_pipeline_cache_key_discriminates_inputs_and_release_is_idempotent() {
        let fmts = [wgpu::TextureFormat::Rgba16Float, wgpu::TextureFormat::Rg16Float];
        let depth = wgpu::TextureFormat::Depth32Float;
        let base = TerrainPipelineKey::from_sources("vs_a", "ps_a", true, fmts, depth, false);
        assert_eq!(base, TerrainPipelineKey::from_sources("vs_a", "ps_a", true, fmts, depth, false));
        assert_ne!(base, TerrainPipelineKey::from_sources("vs_b", "ps_a", true, fmts, depth, false));
        assert_ne!(base, TerrainPipelineKey::from_sources("vs_a", "ps_b", true, fmts, depth, false));
        assert_ne!(base, TerrainPipelineKey::from_sources("vs_a", "ps_a", false, fmts, depth, false));
        assert_ne!(base, TerrainPipelineKey::from_sources("vs_a", "ps_a", true, fmts, wgpu::TextureFormat::Depth24Plus, false));
        assert_ne!(base, TerrainPipelineKey::from_sources("vs_a", "ps_a", true, fmts, depth, true));
        assert_eq!(release_pipeline_cache(), 0);
        assert_eq!(release_pipeline_cache(), 0);
        let _ = pipeline_cache_stats();
    }
}
