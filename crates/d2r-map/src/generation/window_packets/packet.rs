//! BMMP2101 bank (SourceBank) and foliage (SourceFoliage) window packets.
//!
//! Port of the project's Python bank and foliage packet generators with
//! their region-5 specialisations for each terrain window.
//!
//! Layout: `BMMP2101`, u32 width, height, terrain vertex count, terrain index
//! count, draw count; root constants (28 x 1536 B); terrain vertices (7 f32) and
//! u32 indices; u32 global count + globals; draws; u32 0.
//!
//! AUTHORED host rules (not original game behaviour): the fixed overview camera
//! ([`Camera::source_fixture`]), the root-constant row placement inherited from
//! the project's base pond packet, the cache projection origin
//! `x*10 - (x mod 18)*10`, admission of only StandardMaterial/raw20 (bank) and
//! FoliageMaterial/raw24 (foliage) parts, the BC3 ORM all-255 alpha gate for bank
//! slot 12, the neutral slot-42 1x1 (1,1,1,1) foliage global and the foliage
//! default fade 1.0 at block 16 row 19 column 2.
use super::numerics::{det_positive, dot, gemm, inv, norm};
use super::scene::{TextureFile, WindowScene, WindowTerrain, normal_matrix, world3};
use super::{Result, err};
use crate::terrain::Mat;
use std::{collections::HashMap, path::Path, sync::Arc};

mod spans;
mod river_ibl;
pub use spans::PacketSpans;
pub(crate) use spans::ThinRope;
#[cfg(test)]
pub(crate) use spans::borrow_test_packets;
use spans::{Level, SpanWriter};

pub const BLOCK: usize = 1536;
pub const CB_BYTES: usize = 28 * BLOCK;
pub const RING_SIZE: u32 = 2304;

/// Ring extent of outputs whose u4 header says `n`: the default or the switched size
/// (`terrain_cache::ring_texels`).
fn ring_extent(u4: &[u8]) -> Result<u32> {
    let n = u32_at(u4, 8)?;
    if n == RING_SIZE || n == crate::generation::terrain_cache::ring_texels() {
        Ok(n)
    } else {
        err("ring output size")
    }
}

/// Byte ranges (offset, length) of the packet root constants (relative to the
/// constants start, packet offset 28) that depend on the baked camera. Per-draw
/// constants additionally carry `normal @ view` in block 0 rows 8..10.
pub const CAMERA_DEPENDENT_CB: [(usize, usize, &str); 9] = [
    (8 * 16, 48, "block0 rows8..10 view[:3,:3]"),
    (3 * BLOCK + 5 * 16, 64, "stage0 block3 rows5..8 view"),
    (3 * BLOCK + 9 * 16, 64, "stage0 block3 rows9..12 inverse view"),
    (3 * BLOCK + 21 * 16, 64, "stage0 block3 rows21..24 view@proj"),
    (3 * BLOCK + 29 * 16, 64, "stage0 block3 rows29..32 view@proj"),
    (17 * BLOCK + 5 * 16, 64, "stage1 block17 rows5..8 view"),
    (17 * BLOCK + 9 * 16, 64, "stage1 block17 rows9..12 inverse view"),
    (17 * BLOCK + 21 * 16, 64, "stage1 block17 rows21..24 view@proj"),
    (17 * BLOCK + 29 * 16, 64, "stage1 block17 rows29..32 view@proj"),
];
/// Raster-size rows (width, height, 1/width, 1/height) in blocks 3 and 17 rows 0..1.
pub const RASTER_CB: [(usize, usize); 2] = [(3 * BLOCK, 32), (17 * BLOCK, 32)];
/// Window-dependent cache projection origin (two f32) in blocks 10 and 24.
pub const WINDOW_CB: [(usize, usize); 2] = [(10 * BLOCK + 56, 8), (24 * BLOCK + 56, 8)];

/// Kept globals of the base packet (all but the ring slots 35/36).
pub struct BasePacket {
    cb: Vec<u8>,
    globals: Arc<[u8]>,
    count: u32,
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| super::WindowError("packet range".into()))
}

impl BasePacket {
    pub(super) fn global_count(&self) -> u32 { self.count }

    pub(super) fn cache_inputs(&self) -> [&[u8]; 2] { [&self.cb, &self.globals] }

    pub fn parse(base: &[u8]) -> Result<Self> {
        let nv = u32_at(base, 16)? as usize;
        let ni = u32_at(base, 20)? as usize;
        let cb = base.get(24..24 + CB_BYTES).ok_or_else(|| super::WindowError("base cb".into()))?.to_vec();
        let mut at = 24 + CB_BYTES + nv * 28 + ni * 4;
        let nt = u32_at(base, at)?;
        at += 4;
        let (mut globals, mut count) = (Vec::new(), 0);
        for _ in 0..nt {
            let start = at;
            let head: Vec<u32> = (0..8).map(|i| u32_at(base, at + 4 * i)).collect::<Result<_>>()?;
            at += 32;
            let levels = if head[2] == 3 { head[6] } else { head[5] * head[6] };
            for _ in 0..levels {
                let n = u64::from_le_bytes(base.get(at..at + 8).ok_or_else(|| super::WindowError("base level".into()))?.try_into().unwrap());
                at += 8 + n as usize;
            }
            if at > base.len() {
                return err("base global range");
            }
            if head[1] != 35 && head[1] != 36 {
                globals.extend_from_slice(&base[start..at]);
                count += 1;
            }
        }
        Ok(Self { cb, globals: globals.into(), count })
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::parse(&std::fs::read(path)?)
    }
    /// bank_template (P3): the base packet computed from installed game files: root-constant
    /// template (`CB_BYTES`), the kept globals t34 + t37 and their count.
    pub fn from_parts(cb: Vec<u8>, globals: Vec<u8>, count: u32) -> Result<Self> {
        if cb.len() != CB_BYTES {
            return err(format!("bank template {} B, expected {CB_BYTES}", cb.len()));
        }
        Ok(Self { cb, globals: globals.into(), count })
    }
}

/// Ring output file magic: RGBA32F texels (the old float target of our compute host and the
/// from_window_sources captures).
pub const RING_MAGIC_RGBA32F: &[u8; 8] = b"D2TCGPU1";
/// Ring output file magic: R8G8B8A8_UNORM texels, the game's own ring format (terrain_packet A8:
/// engine format code 31 -> DXGI 28 for the resource, its SRV and its UAVs; STATIC).
pub const RING_MAGIC_RGBA8: &[u8; 8] = b"D2TCGPU8";

/// Texel form of a ring output file, from its magic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingFormat {
    Rgba8Unorm,
    Rgba32Float,
}
impl RingFormat {
    pub fn of(file: &[u8]) -> Option<Self> {
        match file.get(..8) {
            Some(m) if m == RING_MAGIC_RGBA8 => Some(Self::Rgba8Unorm),
            Some(m) if m == RING_MAGIC_RGBA32F => Some(Self::Rgba32Float),
            _ => None,
        }
    }
    pub fn magic(self) -> &'static [u8; 8] {
        match self {
            Self::Rgba8Unorm => RING_MAGIC_RGBA8,
            Self::Rgba32Float => RING_MAGIC_RGBA32F,
        }
    }
    /// Bytes per texel.
    pub fn texel_bytes(self) -> usize {
        match self {
            Self::Rgba8Unorm => 4,
            Self::Rgba32Float => 16,
        }
    }
    /// DXGI format word of the packet texture records (28 / 2).
    pub fn dxgi(self) -> u32 {
        match self {
            Self::Rgba8Unorm => 28,
            Self::Rgba32Float => 2,
        }
    }
}

/// Original terrain cache compute outputs of one window (u4..u7, all four in one [`RingFormat`]).
#[derive(Clone)]
pub struct RingOutputs {
    pub u4: Arc<[u8]>,
    pub u5: Arc<[u8]>,
    pub u6: Arc<[u8]>,
    pub u7: Arc<[u8]>,
    pub format: RingFormat,
    /// b3ring S1b: the outputs stayed on the GPU. u4..u7 are their 16-byte headers only and
    /// these are the payload identities of the two ring textures (t35 = u4+u6, t36 = u5+u7) that
    /// the packet slots 35/36 declare with 0-byte levels; the GPU side binds them by identity.
    pub resident: Option<[[u8; 32]; 2]>,
}

impl RingOutputs {
    pub fn new(u4: Arc<[u8]>, u5: Arc<[u8]>, u6: Arc<[u8]>, u7: Arc<[u8]>) -> Result<Self> {
        let Some(format) = RingFormat::of(&u4) else {
            return err("ring output magic (D2TCGPU8 / D2TCGPU1)");
        };
        let n = ring_extent(&u4)?;
        for (u, size) in [(&u4, n), (&u5, n), (&u6, n / 2), (&u7, n / 2)] {
            if RingFormat::of(u) != Some(format) {
                return err("ring outputs of mixed format");
            }
            if u32_at(u, 8)? != size || u32_at(u, 12)? != size || u.len() != 16 + (size * size) as usize * format.texel_bytes() {
                return err("ring output size");
            }
        }
        Ok(Self { u4, u5, u6, u7, format, resident: None })
    }
    /// b3ring S1b: outputs kept on the GPU (headers only; `ids` = t35, t36 payload identities).
    pub fn resident(u4: Arc<[u8]>, u5: Arc<[u8]>, u6: Arc<[u8]>, u7: Arc<[u8]>, ids: [[u8; 32]; 2]) -> Result<Self> {
        let Some(format) = RingFormat::of(&u4) else {
            return err("ring output magic (D2TCGPU8 / D2TCGPU1)");
        };
        let n = ring_extent(&u4)?;
        for (u, size) in [(&u4, n), (&u5, n), (&u6, n / 2), (&u7, n / 2)] {
            if RingFormat::of(u) != Some(format) {
                return err("ring outputs of mixed format");
            }
            if u32_at(u, 8)? != size || u32_at(u, 12)? != size || u.len() != 16 {
                return err("resident ring output header");
            }
        }
        if ids[0] == ids[1] {
            return err("resident ring identities alias");
        }
        Ok(Self { u4, u5, u6, u7, format, resident: Some(ids) })
    }
    /// `ring-X-Z/gpu/u4..u7.d12`.
    pub fn load(gpu: &Path) -> Result<Self> {
        let r = |n: &str| -> Result<Arc<[u8]>> { Ok(std::fs::read(gpu.join(n))?.into()) };
        Self::new(r("u4.d12")?, r("u5.d12")?, r("u6.d12")?, r("u7.d12")?)
    }
}

/// Camera baked into packet root constants.
#[derive(Clone, Debug)]
pub struct Camera {
    pub width: u32,
    pub height: u32,
    pub view: Mat,
    pub inverse_view: Mat,
    pub view_projection: Mat,
}

impl Camera {
    /// AUTHORED fixture from the project's bank packet generator: target (440,0,360), yaw -38,
    /// pitch 50, distance 230, RH perspective fov 55, near 1, far 1000, 1920x1080.
    /// Identical for every window (not a streamed-view camera).
    pub fn source_fixture() -> Self {
        let (w, h) = (1920.0f64, 1080.0f64);
        let target = [440.0, 0.0, 360.0];
        let (yr, pr) = ((-38.0f64).to_radians(), 50.0f64.to_radians());
        let distance = 230.0;
        let dir = [pr.cos() * yr.sin(), pr.sin(), pr.cos() * yr.cos()];
        let eye: [f64; 3] = std::array::from_fn(|i| target[i] + distance * dir[i]);
        let mut z: [f64; 3] = std::array::from_fn(|i| eye[i] - target[i]);
        let n = norm(&z);
        z.iter_mut().for_each(|v| *v /= n);
        let up = [0.0, 1.0, 0.0];
        let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let mut x = cross(up, z);
        let n = norm(&x);
        x.iter_mut().for_each(|v| *v /= n);
        let y = cross(z, x);
        let mut view = crate::terrain::identity();
        for i in 0..3 {
            view[i][0] = x[i];
            view[i][1] = y[i];
            view[i][2] = z[i];
        }
        let neg = |a: [f64; 3]| a.map(|v| -v);
        view[3][0] = dot(&neg(x), &eye);
        view[3][1] = dot(&neg(y), &eye);
        view[3][2] = dot(&neg(z), &eye);
        let inverse_view = inv(&view).expect("rigid view");
        let (near, far, fov) = (1.0f64, 1000.0f64, 55.0f64);
        let sy = 1.0 / (fov.to_radians() / 2.0).tan();
        let proj = [
            [sy * h / w, 0.0, 0.0, 0.0],
            [0.0, sy, 0.0, 0.0],
            [0.0, 0.0, far / (near - far), -1.0],
            [0.0, 0.0, near * far / (near - far), 0.0],
        ];
        let view_projection = gemm(&view, &proj);
        Self { width: 1920, height: 1080, view, inverse_view, view_projection }
    }
    fn view3(&self) -> [[f64; 3]; 3] {
        world3(&self.view)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// SourceBank Standard parts.
    Bank,
    /// SourceFoliage Foliage parts.
    Foliage,
}

impl Family {
    fn technique(self) -> &'static str {
        match self {
            Family::Bank => "StandardMaterial",
            Family::Foliage => "FoliageMaterial",
        }
    }
    fn stride(self) -> u64 {
        match self {
            Family::Bank => 20,
            Family::Foliage => 24,
        }
    }
    fn maps(self) -> &'static [(u32, &'static str)] {
        match self {
            Family::Bank => &[(10, "AlbedoTexture"), (11, "NormalTexture"), (12, "ORMTexture")],
            Family::Foliage => &[
                (10, "AlbedoTexture"),
                (11, "NormalTexture"),
                (12, "ORMTexture"),
                (13, "BackscatterTexture"),
            ],
        }
    }
    fn format(self, tag: u16) -> Option<u32> {
        match (self, tag) {
            (_, 61) => Some(77),
            (_, 62) => Some(78),
            (Family::Foliage, 63) => Some(80),
            _ => None,
        }
    }
}

fn put4(b: &mut [u8], at: usize, v: [f64; 4]) {
    for (i, x) in v.iter().enumerate() {
        b[at + 4 * i..at + 4 * i + 4].copy_from_slice(&(*x as f32).to_le_bytes());
    }
}
fn push_u32(b: &mut impl PacketOut, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}
fn push_words(b: &mut impl PacketOut, v: [u32; 8]) {
    for x in v {
        push_u32(b, x);
    }
}

/// AUTHORED gate: every alpha index of every BC3 block selects 255.
pub(super) fn bc3_alpha_opaque(level: &[u8]) -> bool {
    // The original gate tests the unrounded alpha palette for exact 255. An
    // interpolated entry can equal 255 only if both endpoints are 255.
    const LOW_BITS: u64 = 0x2492_4924_9249;
    level.chunks(16).filter(|block| block.len() >= 8).all(|b| {
        let bits = u64::from_le_bytes([b[2], b[3], b[4], b[5], b[6], b[7], 0, 0]);
        match (b[0], b[1]) {
            (255, 255) => (bits >> 2) & (bits >> 1) & !bits & LOW_BITS == 0, // all but selector 6
            (255, _) => bits == 0, // selector 0
            (_, 255) => bits & LOW_BITS == LOW_BITS && ((bits >> 1) ^ (bits >> 2)) & LOW_BITS == 0, // 1 or 7
            (a, c) => a <= c && bits == (1 << 48) - 1, // selector 7 in six-alpha mode
        }
    })
}

/// Window root constants (shared by terrain and as the per-draw template).
fn root_constants(base: &BasePacket, camera: &Camera, key: [i32; 2]) -> Vec<u8> {
    let mut cb = base.cb.clone();
    let (w, h) = (camera.width as f64, camera.height as f64);
    for stage in 0..2 {
        let blk = (stage * 14 + 3) * BLOCK;
        for row in 0..2 {
            put4(&mut cb, blk + row * 16, [w, h, 1.0 / w, 1.0 / h]);
        }
        for (start, m) in [(5, &camera.view), (9, &camera.inverse_view), (21, &camera.view_projection), (29, &camera.view_projection)] {
            for (i, r) in m.iter().enumerate() {
                put4(&mut cb, blk + (start + i) * 16, *r);
            }
        }
    }
    put4(&mut cb, 0, [1.0, 0.0, 0.0, 0.0]);
    put4(&mut cb, 16, [0.0, 1.0, 0.0, 0.0]);
    put4(&mut cb, 32, [0.0, 0.0, 1.0, 0.0]);
    put4(&mut cb, 48, [0.0, 0.0, 0.0, 1.0]);
    let v3 = camera.view3();
    for (j, r) in v3.iter().enumerate() {
        put4(&mut cb, (8 + j) * 16, [r[0], r[1], r[2], 0.0]);
    }
    // grassref GR1: ring origin = key - (key - anchor) mod 18 (game_ring).
    let origin = crate::generation::game_ring::ring_base(key).map(|t| (t as i64 * 10) as f32);
    for stage in 0..2 {
        let at = (stage * 14 + 10) * BLOCK + 3 * 16 + 8;
        cb[at..at + 4].copy_from_slice(&origin[0].to_le_bytes());
        cb[at + 4..at + 8].copy_from_slice(&origin[1].to_le_bytes());
    }
    cb
}

fn push_ring(out: &mut impl PacketOut, slot: u32, format: RingFormat, levels: [&Arc<[u8]>; 2]) {
    let n = u32::from_le_bytes(levels[0][8..12].try_into().expect("ring output header"));
    push_words(out, [2, slot, 2, n, n, 1, 2, format.dxgi()]);
    for l in levels {
        // b3ring S1b: a resident ring (headers only) declares 0-byte levels.
        out.extend_from_slice(&((l.len() - 16) as u64).to_le_bytes());
        out.level(Level::Bytes(l.clone(), 16..l.len()));
    }
}

/// Packet statistics (not part of the bytes).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PacketStats {
    pub draws: u32,
    pub skipped: u32,
    pub unique_textures: u32,
    /// Per emitted draw, in packet order: the placement it came from (the
    /// from_window_sources `preparation.json` draw receipt fields + placement shadowMask).
    pub receipts: Vec<DrawReceipt>,
    /// parts 2b: index of the first AlphaThresholdMaterial draw appended after every
    /// Standard draw of a bank packet (default; `D2R_AT_IN_BANK=0` turns it off); `None` = no AT draws.
    pub alpha_threshold_first: Option<u32>,
    /// parts 2c: index of the first FoliageMaterial draw on 20-byte rows appended after every
    /// raw24 draw of a foliage packet (`D2R_FOLIAGE20=1`); those draws carry [`FOLIAGE20_BIT`] in
    /// their vertex-count word. `None` = no stride-20 draws.
    pub foliage20_first: Option<u32>,
    /// parts 2f: index of the first GrungeMaterial draw (stride 20) appended after every
    /// AlphaThreshold draw of a bank packet ([`grunge_in_bank`], producer provenance
    /// `grungeFirst`). Draws `[grunge_first..]` are drawn only by the weighted grunge consumer;
    /// the AT range is `[alpha_threshold_first..grunge_first)`. `None` = no grunge draws.
    pub grunge_first: Option<u32>,
    /// mesh: the upload keys of the draws' vertex rows, index rows and constant banks, assigned
    /// here at emit ([`MeshIds`]). Stored with the stats in the stage manifest and carried with
    /// the span packet into `packet.json`, so the renderer keys uploads by them without reading or
    /// hashing a buffer. Empty (revision 0) in stats written before mesh.
    #[serde(default)]
    #[serde(rename = "mesh_ids")]
    pub mesh_ids: MeshIds,
}

/// A technique name interned against the supported original material programs.
type MaterialTechnique = &'static str;

/// Placement facts of one packet draw (not part of the bytes).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DrawReceipt {
    pub source: String,
    pub entity: String,
    pub part: String,
    /// The part's position in the original model's `Meshes` array (`None` for
    /// folder parts). The caster gate takes the mesh by position when a model repeats a mesh name.
    #[serde(default)]
    pub mesh: Option<u32>,
    /// The drawn section's binding index in its mesh's `MaterialBindings`
    /// (original `Groups[k].MaterialIndex`); `None` for folder parts (whole-mesh rule).
    pub material: Option<u32>,
    pub shadow_mask: Option<u32>,
    /// The placement's `model.lightMask` (PS CB2[20].x of the original object CB builder).
    #[serde(default)]
    pub light_mask: Option<u32>,
    #[serde(with = "super::cooked::world_bits")]
    pub world: [[f64; 4]; 4],
    /// parts 2b: material technique of the drawn section.
    #[serde(deserialize_with = "super::cooked::read_technique")]
    pub technique: MaterialTechnique,
    /// parts 2b: raw bits of the section's original `AlphaThreshold` (PS b4.x), AT draws only.
    pub alpha_threshold: Option<u32>,
}

/// mesh: format revision of [`MeshIds`] (0 = absent: stats written before mesh).
pub const MESH_IDS_REVISION: u32 = 1;
/// mesh: revision of the vertex and index rows a model source key names: model import
/// (`model_import`), the skinned rest bake (`rest_bake`), the part slicing and the u32 index
/// widening. Bump it with any change to the rows those produce from the same installed file.
pub const MESH_SOURCE_REVISION: u32 = 1;

/// Upload keys of one packet's
/// draws, assigned at emit and never recomputed on load.
///
/// `keys` is the packet's table of 64-bit upload keys in first-use order; a dense u32 id is an index
/// into it. `draws` holds, per emitted draw in packet order, the ids of its `[vertex rows, index
/// rows, constant bank]`. Keys (XXH3-64, [`mesh_key`], [`bank_key`]):
/// * vertex rows: the model file's CASC content key (or, for a file outside the installed storage,
///   its canonical path), the import pose (rest bake / cloth bind), the model detail settings,
///   [`MESH_SOURCE_REVISION`], the raw mesh index and the row stride;
/// * index rows: the same plus the drawn group's range in the part buffer;
/// * constant bank: the packet's root constants (XXH3-64 of the bytes, once per packet), the
///   placement's world matrix bits, the PS b4 block (16 B) and the fade word.
///
/// Equal keys name equal bytes up to a 64-bit collision, which the user accepts (no fallback
/// compare). The keys do not depend on the window or the process, so they are unique in the
/// process-wide upload store across windows, stage caches and builds.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshIds {
    pub revision: u32,
    pub keys: Vec<u64>,
    pub draws: Vec<[u32; 3]>,
}

impl MeshIds {
    /// The ids of `draws` packet draws: this revision, one entry per draw, every id inside `keys`.
    pub fn check(&self, draws: usize) -> std::result::Result<(), &'static str> {
        if self.revision != MESH_IDS_REVISION {
            return Err("mesh id revision");
        }
        if self.draws.len() != draws {
            return Err("mesh id draw count");
        }
        let n = self.keys.len();
        if self.draws.iter().any(|d| d.iter().any(|&id| id as usize >= n)) {
            return Err("mesh id range");
        }
        Ok(())
    }
    /// The upload keys of draw `draw`: `[vertex rows, index rows, constant bank]`.
    pub fn draw_keys(&self, draw: usize) -> Option<[u64; 3]> {
        let ids = self.draws.get(draw)?;
        Some([self.keys.get(ids[0] as usize).copied()?, self.keys.get(ids[1] as usize).copied()?, self.keys.get(ids[2] as usize).copied()?])
    }
    /// The ids as the span packet carries them (`None` when absent).
    pub fn shared(&self) -> Option<Arc<Self>> {
        (self.revision != 0).then(|| Arc::new(self.clone()))
    }
}

/// mesh: a hasher for keys that are already XXH3-64 values: `write_u64` keeps the value (no
/// SipHash, no mixing). Only `u64` keys go into maps built with [`KeyMap`].
#[derive(Clone, Copy, Default)]
pub struct KeyHasher(u64);
impl std::hash::Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
}
/// mesh: a map keyed by 64-bit keys through [`KeyHasher`].
pub type KeyMap<V> = HashMap<u64, V, std::hash::BuildHasherDefault<KeyHasher>>;

/// mesh: dense u32 ids for 64-bit keys, in first-use order.
#[derive(Default)]
pub struct KeyInterner {
    ids: KeyMap<u32>,
    keys: Vec<u64>,
}
impl KeyInterner {
    /// The id of `key`: its existing id, or the next dense id.
    pub fn intern(&mut self, key: u64) -> u32 {
        let next = self.keys.len() as u32;
        let id = *self.ids.entry(key).or_insert(next);
        if id == next {
            self.keys.push(key);
        }
        id
    }
    pub fn keys(&self) -> &[u64] {
        &self.keys
    }
    pub fn into_keys(self) -> Vec<u64> {
        self.keys
    }
}

/// mesh: where a model's rows come from: the installed file's CASC content key, or the
/// canonical path of a file outside the installed storage (legacy folder roots).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshFile<'a> {
    ContentKey([u8; 16]),
    Path(&'a str),
}

/// mesh: the upload key of a draw's vertex rows (`group: None`) or index rows
/// (`group: Some([byte offset of the group's index words in the model's part buffer, index count])`)
/// of raw mesh `mesh` of `file`. `pose` is the
/// import pose byte (0 rest, 1 cloth bind), `detail` the model detail settings and `stride` the
/// vertex row stride. The fields are packed into a stack buffer (a path is reduced to its XXH3-64
/// first) and hashed with standard XXH3-64 (seed 0).
pub fn mesh_key(file: MeshFile, pose: u8, detail: [u8; 2], mesh: u32, stride: u32, group: Option<[u64; 2]>) -> u64 {
    const TAG: &[u8; 13] = b"d2r-mesh1209\0";
    let mut b = [0u8; 13 + 4 + 1 + 16 + 1 + 2 + 4 + 4 + 1 + 16];
    b[..13].copy_from_slice(TAG);
    b[13..17].copy_from_slice(&MESH_SOURCE_REVISION.to_le_bytes());
    match file {
        MeshFile::ContentKey(k) => {
            b[17] = 1;
            b[18..34].copy_from_slice(&k);
        }
        MeshFile::Path(p) => {
            b[17] = 2;
            b[18..26].copy_from_slice(&twox_hash::XxHash3_64::oneshot(p.as_bytes()).to_le_bytes());
            b[26..34].copy_from_slice(&(p.len() as u64).to_le_bytes());
        }
    }
    b[34] = pose;
    b[35..37].copy_from_slice(&detail);
    b[37..41].copy_from_slice(&mesh.to_le_bytes());
    b[41..45].copy_from_slice(&stride.to_le_bytes());
    if let Some([first, count]) = group {
        b[45] = 1;
        b[46..54].copy_from_slice(&first.to_le_bytes());
        b[54..62].copy_from_slice(&count.to_le_bytes());
    }
    twox_hash::XxHash3_64::oneshot(&b)
}

/// mesh: the upload key of a constant bank of a packet whose root constants have identity
/// `root` ([`root_identity`]): the bank is the root constants with the placement's world rows,
/// normal rows and sign (functions of `world` and the packet's camera), blocks 4 and 18 zeroed, the
/// PS b4 block and the fade word written, so these inputs determine its bytes.
pub fn bank_key(root: u64, world: &[[f64; 4]; 4], b4: &[u8; 16], fade: &[u8; 4]) -> u64 {
    const TAG: &[u8; 13] = b"d2r-bank1209\0";
    let mut b = [0u8; 13 + 8 + 128 + 16 + 4];
    b[..13].copy_from_slice(TAG);
    b[13..21].copy_from_slice(&root.to_le_bytes());
    for (k, v) in world.iter().flatten().enumerate() {
        b[21 + 8 * k..29 + 8 * k].copy_from_slice(&v.to_bits().to_le_bytes());
    }
    b[149..165].copy_from_slice(b4);
    b[165..169].copy_from_slice(fade);
    twox_hash::XxHash3_64::oneshot(&b)
}

/// mesh: the identity of a packet's root constants (XXH3-64 of the 43,008 bytes, once per
/// packet at emit).
pub fn root_identity(cb: &[u8]) -> u64 {
    twox_hash::XxHash3_64::oneshot(cb)
}

/// mesh: per emit, the key table and the per-draw ids ([`MeshIds`]).
struct MeshNames {
    root: u64,
    detail: [u8; 2],
    rest_bake: super::scene::rest_bake::Mode,
    interner: KeyInterner,
    draws: Vec<[u32; 3]>,
    /// The model file identity per model key (one storage index lookup per model and packet).
    files: HashMap<Arc<str>, Option<[u8; 16]>>,
}
impl MeshNames {
    fn new(cb: &[u8]) -> Self {
        let detail = crate::model_detail::settings();
        Self {
            root: root_identity(cb),
            detail: [detail.character_detail, detail.environment_detail],
            rest_bake: super::scene::rest_bake::mode(),
            interner: KeyInterner::default(),
            draws: Vec::new(),
            files: HashMap::new(),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn draw(&mut self, catalog: &super::scene::SourceCatalog, model: &Arc<str>, imported: bool, raw_mesh: usize, stride: u64, group: [u64; 2], world: &[[f64; 4]; 4], rc: &[u8]) {
        use super::scene::rest_bake::{Pose, pose_of, source_path};
        let path = source_path(model);
        // Only an imported part's rows come from the installed file; a catalogue folder part's rows
        // come from the folder's exported files and are keyed by path under a separate prefix.
        let ckey = if imported { *self.files.entry(model.clone()).or_insert_with(|| catalog.content_key(path)) } else { None };
        let canonical;
        let file = match ckey {
            Some(k) => MeshFile::ContentKey(k),
            None => {
                canonical = format!("{}:{}", if imported { "import" } else { "folder" }, path.to_ascii_lowercase());
                MeshFile::Path(&canonical)
            }
        };
        let pose = match pose_of(model, self.rest_bake) {
            Pose::Rest => 0,
            Pose::Bind => 1,
        };
        let stride = stride as u32;
        let v = mesh_key(file, pose, self.detail, raw_mesh as u32, stride, None);
        let i = mesh_key(file, pose, self.detail, raw_mesh as u32, stride, Some(group));
        let b4: [u8; 16] = rc[PS_B4_AT..PS_B4_AT + 16].try_into().expect("PS b4 block");
        let fade: [u8; 4] = rc[FADE_AT..FADE_AT + 4].try_into().expect("fade word");
        let b = bank_key(self.root, world, &b4, &fade);
        let ids = [self.interner.intern(v), self.interner.intern(i), self.interner.intern(b)];
        self.draws.push(ids);
    }
    fn finish(self) -> MeshIds {
        MeshIds { revision: MESH_IDS_REVISION, keys: self.interner.into_keys(), draws: self.draws }
    }
}
/// mesh: PS CB2[19].z, the per-draw fade word (block 16 row 19 column 2).
const FADE_AT: usize = 16 * BLOCK + 19 * 16 + 8;

/// parts 2b: AlphaThresholdMaterial sections (stride 20) are appended after every Standard
/// draw of the bank packet and drawn with their original prepass / colour / caster programs
/// (route B). On by default since the at5 GPU check;
/// `D2R_AT_IN_BANK=0` turns it off. The state is part of the packet identity
/// ([`PacketStats::alpha_threshold_first`], producer provenance `alphaThresholdFirst`).
pub fn alpha_threshold_in_bank() -> bool {
    static MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let on = alpha_threshold_mode(std::env::var("D2R_AT_IN_BANK").ok().as_deref());
        eprintln!(
            "AT_IN_BANK {} (parts; default on, D2R_AT_IN_BANK=0 turns it off; AlphaThresholdMaterial draws follow the Standard draws; AT velocity UNRESOLVED; depth EQUAL parity with the original UNRESOLVED)",
            if on { "on" } else { "off" }
        );
        on
    })
}

/// `D2R_AT_IN_BANK` value to state: unset or anything but `0` = on.
fn alpha_threshold_mode(v: Option<&str>) -> bool {
    v != Some("0")
}

/// parts 2c: `D2R_FOLIAGE20=1` appends FoliageMaterial sections on 20-byte (raw20) rows after
/// every raw24 draw of the SourceFoliage packet. AUTHORED host-container marker (contract with
/// light1124): bit 31 of each such draw's vertex-count word ([`FOLIAGE20_BIT`]); a parser without
/// the consumer refuses it. Off by default until the stride-20 Foliage pipeline (original
/// vs_models_v key 0 + ps_foliage_p) is checked on the GPU.
pub fn foliage20_in_packet() -> bool {
    static MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let on = foliage20_mode(std::env::var("D2R_FOLIAGE20").ok().as_deref());
        eprintln!(
            "FOLIAGE20 {} (parts; default on, D2R_FOLIAGE20=0 turns it off; FoliageMaterial draws on 20-byte rows follow the raw24 draws, vertex-count bit 31 set; tent canvases at the CPU-baked rest pose, cloth simulation / wind WITHHELD (UNRESOLVED))",
            if on { "on" } else { "off" }
        );
        on
    })
}

fn foliage20_mode(v: Option<&str>) -> bool {
    v != Some("0")
}

/// Foliage draws carry the material AlphaThreshold in PS b4.x (the original key-4
/// prepass threshold). On by default; `D2R_FOLIAGE_OPAQUE=0` (the switch of the foliage
/// prepass + opaque passes) leaves b4 zero.
pub fn foliage_threshold_b4() -> bool {
    static MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| foliage20_mode(std::env::var("D2R_FOLIAGE_OPAQUE").ok().as_deref()))
}

/// parts 2f: GrungeMaterial sections (stride 20) are appended after the AlphaThreshold draws
/// of the bank packet (only with the AT append on: [`bank_passes`]) and drawn by the
/// original weighted pass (`vs_models_v` default + `ps_grunge_p`). On by default; `D2R_GRUNGE=0`
/// turns it off. The state is part of the packet identity ([`PacketStats::grunge_first`],
/// producer provenance `grungeFirst`).
pub fn grunge_in_bank() -> bool {
    static MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let on = grunge_mode(std::env::var("D2R_GRUNGE").ok().as_deref());
        eprintln!(
            "GRUNGE {} (parts; default on, D2R_GRUNGE=0 turns it off; GrungeMaterial decals follow the AlphaThreshold draws of the bank packet, drawn by the original weighted pass; cull for IsDoubleSided 0 HYPOTHESIS back)",
            if on { "on" } else { "off" }
        );
        on
    })
}

fn grunge_mode(v: Option<&str>) -> bool {
    v != Some("0")
}

/// parts 2c: vertex-count word flag of a stride-20 draw in the foliage packet.
pub const FOLIAGE20_BIT: u32 = 0x8000_0000;
const FOLIAGE20_PASS: &str = "FoliageMaterial20";

/// Byte offset of PS b4 (root 18) in a draw's 28-root constant block.
pub const PS_B4_AT: usize = 18 * BLOCK;
const ALPHA_THRESHOLD_TECHNIQUE: &str = "AlphaThresholdMaterial";
/// parts 2f: GrungeMaterial admission (census only). The original registers one weighted
/// pass (key 2) with `vs_models_v` default + `ps_grunge_p`, maps from the Standard name table
/// (Albedo / Normal / ORM), PS b4.x = `AlphaIntensity` and cull from `IsDoubleSided` (STATIC).
/// Drawn after the AT draws of the bank packet ([`grunge_in_bank`]).
pub const GRUNGE_PASS: &str = "GrungeMaterial";

/// bank_template: destination of the packet bytes. The same emitter ([`emit`]) writes a `Vec`
/// ([`build_with`]), counts the bytes, or fills an exact-size shared buffer ([`build_shared`]),
/// so every path produces the same bytes in the same order.
trait PacketOut {
    fn extend_from_slice(&mut self, b: &[u8]);
    fn level(&mut self, level: Level) {
        self.extend_from_slice(level.bytes());
    }
    fn globals(&mut self, base: &BasePacket) -> Result<()> {
        self.extend_from_slice(&base.globals);
        Ok(())
    }
    /// Overwrites already written bytes `at..at + b.len()`.
    fn patch(&mut self, at: usize, b: &[u8]);
    fn borrows_draw_data(&self) -> bool {
        false
    }
    /// perfb PF3: `b` is a range of the immutable allocation `owner()` returns. A writer may
    /// keep that range instead of a copy (the streamed packet's thin); the default copies.
    fn shared(&mut self, b: &[u8], owner: &dyn Fn() -> crate::snapshot::SharedOwner) {
        let _ = owner;
        self.extend_from_slice(b);
    }
}

/// perfb PF3: one raw mesh's vertex rows inside the model's shared raw meshes, as an
/// allocation a packet thin may borrow (the rows a draw repeats are the whole `bytes`).
struct RawRows(Arc<Vec<super::scene::RawMesh>>, usize);
impl AsRef<[u8]> for RawRows {
    fn as_ref(&self) -> &[u8] {
        self.0[self.1].vertices.as_ref().map_or(&[], |v| &v.bytes)
    }
}
impl PacketOut for Vec<u8> {
    fn extend_from_slice(&mut self, b: &[u8]) {
        Vec::extend_from_slice(self, b);
    }
    fn patch(&mut self, at: usize, b: &[u8]) {
        self[at..at + b.len()].copy_from_slice(b);
    }
}
/// Size pass: counts the bytes without writing them.
struct Count(usize);
impl PacketOut for Count {
    fn extend_from_slice(&mut self, b: &[u8]) {
        self.0 += b.len();
    }
    fn patch(&mut self, _: usize, _: &[u8]) {}
}
/// Write pass: an exact-size buffer from the size pass (no growth copies, no second copy into
/// the shared `Arc<[u8]>` the window holds).
struct Fill {
    buf: Arc<[std::mem::MaybeUninit<u8>]>,
    at: usize,
}
impl Fill {
    /// Copies `b` to `at..at + b.len()` (bounds-checked by the slice index).
    fn put(&mut self, at: usize, b: &[u8]) {
        let dst = &mut Arc::get_mut(&mut self.buf).expect("packet buffer is uniquely owned")[at..at + b.len()];
        // SAFETY: `dst` and `b` have the same length and do not overlap (`b` never borrows the
        // buffer under construction); `u8` and `MaybeUninit<u8>` have the same layout.
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), dst.as_mut_ptr().cast::<u8>(), b.len()) };
    }
}
impl PacketOut for Fill {
    fn extend_from_slice(&mut self, b: &[u8]) {
        self.put(self.at, b);
        self.at += b.len();
    }
    fn patch(&mut self, at: usize, b: &[u8]) {
        assert!(at + b.len() <= self.at, "patch inside written bytes");
        self.put(at, b);
    }
}

/// Build one BMMP2101 packet in memory.
pub fn build(
    family: Family,
    scene: &WindowScene,
    camera: &Camera,
    base: &BasePacket,
    ring: &RingOutputs,
    key: [i32; 2],
    terrain: &WindowTerrain,
) -> Result<(Vec<u8>, PacketStats)> {
    build_with(family, scene, camera, base, ring, key, terrain, alpha_threshold_in_bank())
}

/// The bank passes in packet order for the switch states (`""` = the family's own). The grunge
/// draws ride the AT route (every consumer leaves draws from `alphaThresholdFirst` on to
/// `map_alpha_threshold`, which splits them at `grungeFirst`), so `D2R_AT_IN_BANK=0` leaves
/// them out too: without that route the Standard program would draw them.
fn bank_passes(at_in_bank: bool, grunge: bool) -> &'static [&'static str] {
    match (at_in_bank, grunge) {
        (true, true) => &["StandardMaterial", ALPHA_THRESHOLD_TECHNIQUE, GRUNGE_PASS],
        (true, false) => &["StandardMaterial", ALPHA_THRESHOLD_TECHNIQUE],
        (false, _) => &[""],
    }
}

/// [`build`] with the AlphaThreshold append state given explicitly (tests).
#[allow(clippy::too_many_arguments)]
pub fn build_with(
    family: Family,
    scene: &WindowScene,
    camera: &Camera,
    base: &BasePacket,
    ring: &RingOutputs,
    key: [i32; 2],
    terrain: &WindowTerrain,
    at_in_bank: bool,
) -> Result<(Vec<u8>, PacketStats)> {
    build_with_foliage20(family, scene, camera, base, ring, key, terrain, at_in_bank, foliage20_in_packet())
}

/// [`build_with`] with the stride-20 Foliage append state given explicitly too (tests).
#[allow(clippy::too_many_arguments)]
pub fn build_with_foliage20(
    family: Family,
    scene: &WindowScene,
    camera: &Camera,
    base: &BasePacket,
    ring: &RingOutputs,
    key: [i32; 2],
    terrain: &WindowTerrain,
    at_in_bank: bool,
    foliage20: bool,
) -> Result<(Vec<u8>, PacketStats)> {
    let mut out = Vec::with_capacity(400 << 20);
    let stats = emit(family, scene, camera, base, ring, key, terrain, at_in_bank, foliage20, grunge_in_bank(), &mut HashMap::new(), &mut out)?;
    Ok((out, stats))
}

/// bank_template: [`build`] into an exact-size shared buffer: a size pass, then a write pass of the
/// same emitter (the same bytes as [`build`]; the slot-12 opaque scans are shared by both passes).
/// Saves the growth copy of packets over the 400 MiB start capacity and the copy of the `Vec`
/// into the window's `Arc<[u8]>`.
#[allow(clippy::too_many_arguments)]
pub fn build_shared(
    family: Family,
    scene: &WindowScene,
    camera: &Camera,
    base: &BasePacket,
    ring: &RingOutputs,
    key: [i32; 2],
    terrain: &WindowTerrain,
) -> Result<(Arc<[u8]>, PacketStats)> {
    let at_in_bank = alpha_threshold_in_bank();
    let foliage20 = foliage20_in_packet();
    let grunge = grunge_in_bank();
    let mut opaque = HashMap::new();
    let mut count = Count(0);
    emit(family, scene, camera, base, ring, key, terrain, at_in_bank, foliage20, grunge, &mut opaque, &mut count)?;
    let mut fill = Fill { buf: Arc::new_uninit_slice(count.0), at: 0 };
    let stats = emit(family, scene, camera, base, ring, key, terrain, at_in_bank, foliage20, grunge, &mut opaque, &mut fill)?;
    if fill.at != count.0 {
        return err(format!("packet size pass {} bytes, write pass {} bytes", count.0, fill.at));
    }
    // SAFETY: the write pass initialised every byte `0..count.0` (checked just above).
    Ok((unsafe { fill.buf.assume_init() }, stats))
}

/// Streamer representation. Patch the draw count in thin storage before admission hashes the wire.
pub fn build_spans(
    family: Family,
    scene: &WindowScene,
    camera: &Camera,
    base: &BasePacket,
    ring: &RingOutputs,
    key: [i32; 2],
    terrain: &WindowTerrain,
) -> Result<(PacketSpans, PacketStats)> {
    let (at_in_bank, foliage20, grunge) = (alpha_threshold_in_bank(), foliage20_in_packet(), grunge_in_bank());
    let mut opaque = HashMap::new();
    // perfb PF3: a size pass, then the write pass into an exact-size thin buffer (no growth
    // copies, no copy of the `Vec` into the packet's `Arc<[u8]>`); the same bytes in the same
    // order. `D2R_SPAN_EXACT=0`: the former growing `Vec`.
    // perfb PF3: the thin keeps the vertex rows and root-constant blocks it repeats as
    // ranges of their source allocations (`D2R_THIN_BORROW=0`: copied); same bytes.
    let exact = spans::exact_thin_enabled();
    let borrow = spans::thin_borrow_enabled();
    let mut out = if exact {
        let mut count = SpanWriter::counting().borrowing(borrow);
        emit(family, scene, camera, base, ring, key, terrain, at_in_bank, foliage20, grunge, &mut opaque, &mut count)?;
        SpanWriter::exact(count.own_len())
    } else {
        SpanWriter::default()
    }
    .borrowing(borrow);
    let stats = emit(family, scene, camera, base, ring, key, terrain, at_in_bank, foliage20, grunge, &mut opaque, &mut out)?;
    if !out.complete() {
        return err(format!("span size pass and write pass differ ({} own thin bytes written)", out.own_len()));
    }
    let pieces = out.borrowed().1;
    // mesh: the draws' upload keys travel with the packet into `packet.json`.
    let packet = out.finish(ring.resident).with_mesh_ids(stats.mesh_ids.shared());
    if borrow {
        spans::borrow_census(&packet, pieces);
    }
    Ok((packet, stats))
}

#[allow(clippy::too_many_arguments)]
fn emit(
    family: Family,
    scene: &WindowScene,
    camera: &Camera,
    base: &BasePacket,
    ring: &RingOutputs,
    key: [i32; 2],
    terrain: &WindowTerrain,
    at_in_bank: bool,
    foliage20: bool,
    grunge: bool,
    opaque: &mut HashMap<String, bool>,
    out: &mut impl PacketOut,
) -> Result<PacketStats> {
    let catalog = &scene.catalog;
    let cb = root_constants(base, camera, key);
    // perfb PF3: the root constants as one allocation the per-draw constant blocks equal to
    // them may borrow (see `PacketOut::shared`).
    let shared_constants = out.borrows_draw_data().then(|| Arc::<[u8]>::from(&cb[..]));
    // mesh: the draws' upload keys, assigned as they are emitted.
    let mut names = MeshNames::new(&cb);
    out.extend_from_slice(b"BMMP2101");
    for v in [camera.width, camera.height, terrain.vertices.len() as u32, terrain.indices.len() as u32, 0] {
        push_u32(out, v);
    }
    out.extend_from_slice(&cb);
    for v in &terrain.vertices {
        for x in v {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    for i in &terrain.indices {
        push_u32(out, *i);
    }
    let extra = if family == Family::Foliage { 3 } else { 2 };
    push_u32(out, base.count + extra);
    out.globals(base)?;
    push_ring(out, 35, ring.format, [&ring.u4, &ring.u6]);
    push_ring(out, 36, ring.format, [&ring.u5, &ring.u7]);
    if family == Family::Foliage {
        push_words(out, [2, 42, 2, 1, 1, 1, 1, 2]);
        out.extend_from_slice(&16u64.to_le_bytes());
        const WHITE: [[u8; 4]; 4] = [1.0f32.to_le_bytes(); 4];
        out.level(Level::Static(WHITE.as_flattened()));
    }
    let mut next = base.count + extra;
    let mut registered: HashMap<(String, u32), u32> = HashMap::new();
    let mut stats = PacketStats::default();
    let view3 = camera.view3();
    let passes: &[&'static str] = if family == Family::Bank {
        bank_passes(at_in_bank, grunge)
    } else if family == Family::Foliage && foliage20 {
        &["", FOLIAGE20_PASS]
    } else {
        &[""]
    };
    warm_sources(family, scene, key, passes);
    for &pass in passes {
    let at_pass = pass == ALPHA_THRESHOLD_TECHNIQUE;
    // parts 2c: second foliage pass = FoliageMaterial sections on 20-byte rows.
    let f20_pass = pass == FOLIAGE20_PASS;
    let grunge_pass = pass == GRUNGE_PASS;
    let technique = if at_pass { ALPHA_THRESHOLD_TECHNIQUE } else if grunge_pass { GRUNGE_PASS } else { family.technique() };
    if at_pass {
        stats.alpha_threshold_first = Some(stats.draws);
    }
    if grunge_pass {
        stats.grunge_first = Some(stats.draws);
    }
    if f20_pass {
        stats.foliage20_first = Some(stats.draws);
    }
    for place in scene.owned(key) {
        let Some(rec) = catalog.record(&place.model) else { continue };
        let raw = catalog.raw_model(&rec)?;
        let normal = gemm(&normal_matrix(&place.world)?, &view3);
        let sign = if det_positive(&world3(&place.world)) { 1.0 } else { -1.0 };
        for part in catalog.parts(&place.model).iter() {
            // Some original lower LODs retain a material group with zero triangles.
            // Such a group contributes no color/depth and has no index buffer to bind.
            if part.indices.count == 0 || place.visible & part.render_layer == 0 {
                continue;
            }
            let (vd, alpha_threshold, textures) = match admit(family, pass, &rec, part, &raw, catalog, opaque)? {
                Admit::Draw { vd, alpha_threshold, textures } => (vd, alpha_threshold, textures),
                Admit::Skip(why) => {
                    stats.skipped += why.counted_in(pass) as u32;
                    continue;
                }
            };
            if grunge_pass {
                super::grunge_dump::note(key, place, part, terrain); // grassref hook: G4 probe, off unless D2R_GRUNGE_DUMP
            }
            let mut rc = cb.clone();
            // parts 2f: PS CB2[19].z is the per-draw fade the grunge PS multiplies its output
            // by. The original per-draw CB2 initializer writes 1.0 there and a non-fading entity's
            // FadeTarget settles at 1.0 (STATIC); the foliage rows below
            // take the same value.
            if family == Family::Foliage || grunge_pass {
                let at = 16 * BLOCK + 19 * 16 + 8;
                rc[at..at + 4].copy_from_slice(&1.0f32.to_le_bytes());
            }
            for stage in 0..2 {
                let s = (stage * 14 + 4) * BLOCK;
                rc[s..s + BLOCK].fill(0);
            }
            for i in 0..4 {
                put4(&mut rc, i * 16, place.world[i]);
            }
            for i in 0..3 {
                put4(&mut rc, (8 + i) * 16, [normal[i][0], normal[i][1], normal[i][2], 0.0]);
            }
            put4(&mut rc, 16 * 16, [sign, 0.0, 0.0, 0.0]);
            // parts 2a: a Standard section's nonzero original scalar block is its PS b4
            // (the original per-draw upload, unchanged); zero blocks keep the zero fill.
            if family == Family::Bank && !at_pass && !grunge_pass {
                if let Some(b4) = super::instance_generation::scalar_b4(part) {
                    rc[PS_B4_AT..PS_B4_AT + 16].copy_from_slice(&b4);
                }
            }
            if let Some(bits) = alpha_threshold {
                // Original: the AlphaThreshold callback (key 21 = PS b4) writes the raw 4 bytes
                // at b4 offset 0 over the zero scalar block. The grunge pass's key-21 constant
                // is AlphaIntensity (the same upload).
                rc[PS_B4_AT..PS_B4_AT + 4].copy_from_slice(&bits.to_le_bytes());
            }
            // The Foliage constructor attaches AlphaThreshold (x 1.0 at Environment
            // Detail 4/5) to its passes on the PS b4 key, as AlphaThresholdMaterial does; the key-4
            // prepass PS reads cb4[0].x (STATIC). ps_foliage_p reads no cb4,
            // so the weighted pass is unchanged. A part without an original material record takes
            // the constructor's absent-field default 0.5 (STATIC default; that a folder part equals
            // an absent field is HYPOTHESIS). D2R_FOLIAGE_OPAQUE=0: b4 stays zero, as before.
            if family == Family::Foliage && foliage_threshold_b4() {
                let bits = part.original_maps.as_ref().map_or(0.5f32.to_bits(), |m| m.alpha_threshold);
                rc[PS_B4_AT..PS_B4_AT + 4].copy_from_slice(&bits.to_le_bytes());
            }
            let indices = part.index_bytes();
            if vd.count & FOLIAGE20_BIT != 0 {
                return err("vertex count overflows the stride-20 marker bit");
            }
            push_u32(out, if f20_pass { vd.count | FOLIAGE20_BIT } else { vd.count });
            push_u32(out, part.indices.count as u32);
            // perfb PF3: a constant block equal to the root constants' block is that block;
            // the draw's vertex rows are its raw mesh's rows (index rows stay copies: their mesh
            // buffers are far larger than the rows).
            if let Some(root) = &shared_constants {
                for (block, original) in rc.chunks_exact(BLOCK).zip(root.chunks_exact(BLOCK)) {
                    if block == original {
                        out.shared(original, &|| crate::snapshot::SharedOwner::Bytes(root.clone()));
                    } else {
                        out.extend_from_slice(block);
                    }
                }
                if let Some(i) = part.raw_index(&raw).filter(|&i| {
                    raw[i].vertices.as_ref().is_some_and(|v| std::ptr::eq(v, vd))
                }) {
                    out.shared(&vd.bytes, &|| crate::snapshot::SharedOwner::Owner(Arc::new(RawRows(raw.clone(), i))));
                } else {
                    out.extend_from_slice(&vd.bytes);
                }
            } else {
                out.extend_from_slice(&rc);
                out.extend_from_slice(&vd.bytes);
            }
            out.extend_from_slice(indices);
            push_u32(out, textures.len() as u32);
            for (slot, lower, t, format) in textures {
                if let Some(&idx) = registered.get(&(lower.clone(), slot)) {
                    push_words(out, [2, slot, 0, idx, 0, 0, 0, 0]);
                    continue;
                }
                registered.insert((lower, slot), next);
                next += 1;
                push_words(out, [2, slot, 2, t.width, t.height, 1, t.levels.len() as u32, format]);
                for i in 0..t.levels.len() {
                    let l = t.level(i);
                    out.extend_from_slice(&(l.len() as u64).to_le_bytes());
                    out.level(Level::Texture(t.clone(), i));
                }
            }
            let raw_mesh = part.raw_index(&raw).ok_or_else(|| super::WindowError("admitted part without raw mesh".into()))?;
            names.draw(catalog, &place.model, part.raw_mesh.is_some(), raw_mesh, vd.stride, [part.indices.offset as u64, part.indices.count as u64], &place.world, &rc);
            stats.receipts.push(DrawReceipt { source: super::scene::rest_bake::source_path(&place.model).to_owned(), entity: place.entity.to_string(), part: part.name.clone(), mesh: part.raw_mesh.filter(|&i| raw.get(i).is_some_and(|m| m.name == part.name)).map(|i| i as u32), material: part.material_binding, shadow_mask: place.shadow_mask, light_mask: place.light_mask, world: place.world, technique, alpha_threshold });
            stats.draws += 1;
        }
    }
    }
    push_u32(out, 0);
    out.patch(24, &stats.draws.to_le_bytes());
    stats.unique_textures = registered.len() as u32;
    stats.mesh_ids = names.finish();
    Ok(stats)
}

/// Why [`admit`] leaves a part out of one packet pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartSkip {
    /// The section's technique is not the pass's technique (or the part has none).
    Technique,
    /// The section's vertex rows are not the pass's stride (`None`: no vertex data).
    Stride(Option<u64>),
    /// AlphaThreshold pass: a folder part carries no original material record.
    NoAlphaThresholdSource,
    /// The original material binds no file for this map (refused entry).
    MissingMap(&'static str),
    /// The texture's container tag has no packet format.
    TextureFormat(&'static str, u16),
    /// AUTHORED bank slot-12 gate: the ORM alpha is read and not 255 in every block.
    OrmAlphaGate,
    /// Grunge pass: the material has no `AlphaIntensity` (the original then takes a constant of
    /// the binary that is not read here) or the part has no original material record.
    NoAlphaIntensity,
}

impl PartSkip {
    /// Whether the skip is counted in [`PacketStats::skipped`] for `pass` (the counting rule
    /// the emitter had before the extraction: the appended AT / stride-20 passes do not count
    /// parts the first pass already judged).
    fn counted_in(&self, pass: &str) -> bool {
        let (at, f20, gr) = (pass == ALPHA_THRESHOLD_TECHNIQUE, pass == FOLIAGE20_PASS, pass == GRUNGE_PASS);
        match self {
            PartSkip::Technique => !(at || f20 || gr),
            PartSkip::Stride(_) => !f20,
            _ => true,
        }
    }
}

pub(super) enum Admit<'a> {
    Draw { vd: &'a super::scene::RawVertices, alpha_threshold: Option<u32>, textures: Vec<(u32, String, Arc<TextureFile>, u32)> },
    Skip(PartSkip),
}

/// The admission rule of one part in one packet pass (`""` = the family's own
/// technique and stride; [`ALPHA_THRESHOLD_TECHNIQUE`]; [`FOLIAGE20_PASS`]). Shared by the
/// emitter and [`part_census`], so the census reports exactly what the packet draws.
#[allow(clippy::too_many_arguments)]
/// loadperf build 10: the models and textures the passes below admit, loaded into the catalogue's shared caches
/// on helper threads first. The packet loop read them one file at a time on the window's thread (profile of build 9:
/// 1.4 of 3.3 CPU-seconds of the seed windows, 0.4 to 0.5 s of the camp window alone). The admissions run again in
/// the loop, in order, on the cached files; a failed load is not cached and fails there as before.
/// `D2R_PACKET_WARM_THREADS=<n>` (default 4, at most 8; 0 or 1: off).
fn warm_sources(family: Family, scene: &WindowScene, key: [i32; 2], passes: &[&'static str]) {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let threads = *THREADS.get_or_init(|| std::env::var("D2R_PACKET_WARM_THREADS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4usize).min(8));
    if threads < 2 {
        return;
    }
    let catalog = &scene.catalog;
    let mut seen = std::collections::HashSet::new();
    let places: Vec<_> = scene.owned(key).filter(|p| seen.insert((p.model.as_ref(), p.visible))).collect();
    if places.len() < 2 * threads {
        return;
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads {
            let work = || {
                let mut opaque = HashMap::new();
                while let Some(place) = places.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let Some(rec) = catalog.record(&place.model) else { continue };
                    let Ok(raw) = catalog.raw_model(&rec) else { continue };
                    for part in catalog.parts(&place.model).iter() {
                        if part.indices.count == 0 || place.visible & part.render_layer == 0 {
                            continue;
                        }
                        for &pass in passes {
                            let _ = admit(family, pass, &rec, part, &raw, catalog, &mut opaque);
                        }
                    }
                }
            };
            if std::thread::Builder::new().name("packet sources".into()).spawn_scoped(s, work).is_err() {
                break;
            }
        }
    });
}

/// loadperf build 12: [`warm_sources`] for both packets of window `key`, for a thread that runs beside the
/// window's terrain packet serialisation and terrain compute. The sources depend on the scene alone, so they need
/// not wait for the compute result the packets embed; the packet builds then find every file cached.
/// `D2R_WINDOW_SOURCES_BESIDE=0`: loaded by the packet builds, as before.
/// Merge Bank + Foliage warming into a single thread scope (one placement dedup,
/// one record/raw_model/parts lookup per placement) and memoise BC3 ORM opacity per `TextureFile`
/// (`D2R_WARM_WINDOW_SINGLE_PASS=0`: legacy two-pass warm + per-thread BC3 scan).
pub(in crate::generation) fn warm_window_single_pass_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WARM_WINDOW_SINGLE_PASS").map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 86: shared bounded prewarm worker pool + two-phase model->texture
/// fine-grained fan-out across concurrent seed windows (replaces per-window `std::thread::scope`
/// spawning 40+ competing threads across 5+ windows). Off: `D2R_WARM_POOL=0`.
pub(in crate::generation) fn warm_pool_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WARM_POOL").map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 87: skip already-cached models/textures before dispatching to `WarmPool`
/// across concurrent seed windows and allow up to 10 bounded pool workers.
/// Off: `D2R_WARM_SKIP_CACHED=0`.
pub(in crate::generation) const WARM_SKIP_CACHED_ENV: &str = "D2R_WARM_SKIP_CACHED";
pub(in crate::generation) fn warm_skip_cached_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(WARM_SKIP_CACHED_ENV).map_or(true, |v| v.trim() != "0"))
}

struct WarmPool {
    workers: usize,
    queue: Arc<(std::sync::Mutex<std::collections::VecDeque<Box<dyn FnOnce() + Send>>>, Arc<std::sync::Condvar>)>,
}

impl WarmPool {
    fn global() -> &'static Self {
        static POOL: std::sync::OnceLock<WarmPool> = std::sync::OnceLock::new();
        POOL.get_or_init(|| {
            let default_max = if warm_skip_cached_on() { 10 } else { 8 };
            let workers = std::env::var("D2R_WARM_POOL_THREADS")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or_else(|| std::thread::available_parallelism().map_or(6, |n| n.get()).clamp(4, default_max))
                .clamp(2, 12);
            let cv = Arc::new(std::sync::Condvar::new());
            d2r_assets::mem_hooks::register_idle_condvar(&cv);
            let queue: Arc<(std::sync::Mutex<std::collections::VecDeque<Box<dyn FnOnce() + Send>>>, Arc<std::sync::Condvar>)> =
                Arc::new((std::sync::Mutex::new(std::collections::VecDeque::new()), cv));
            for i in 0..workers {
                let q = Arc::clone(&queue);
                let _ = std::thread::Builder::new().name(format!("warm pool-{i}")).spawn(move || {
                    let mut my_epoch = d2r_assets::mem_hooks::collect_epoch();
                    let mut ran_since_collect = false;
                    loop {
                        let task = {
                            let (m, cv) = &*q;
                            let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
                            loop {
                                if let Some(f) = g.pop_front() {
                                    break Some(f);
                                }
                                let cur = d2r_assets::mem_hooks::collect_epoch();
                                if cur != my_epoch {
                                    my_epoch = cur;
                                    ran_since_collect = false;
                                    break None;
                                }
                                if ran_since_collect {
                                    let (next_g, timeout) = cv
                                        .wait_timeout(g, std::time::Duration::from_millis(300))
                                        .unwrap_or_else(|p| p.into_inner());
                                    g = next_g;
                                    if timeout.timed_out() && g.is_empty() {
                                        my_epoch = d2r_assets::mem_hooks::collect_epoch();
                                        ran_since_collect = false;
                                        break None;
                                    }
                                } else {
                                    g = cv.wait(g).unwrap_or_else(|p| p.into_inner());
                                }
                            }
                        };
                        match task {
                            Some(f) => {
                                f();
                                ran_since_collect = true;
                            }
                            None => d2r_assets::mem_hooks::collect_current_thread(),
                        }
                    }
                });
            }
            Self { workers, queue }
        })
    }

    /// Runs `f(0..total)` across the bounded worker pool plus the calling thread (work-helping:
    /// deadlock-free even under nested/concurrent callers).
    pub(in crate::generation) fn for_each<F>(&self, total: usize, f: F)
    where
        F: Fn(usize) + Send + Sync + 'static,
    {
        if total == 0 {
            return;
        }
        if total == 1 {
            f(0);
            return;
        }
        struct Batch<F> {
            next: std::sync::atomic::AtomicUsize,
            remaining: std::sync::atomic::AtomicUsize,
            failures: std::sync::Mutex<Vec<Box<dyn std::any::Any + Send>>>,
            total: usize,
            done: (std::sync::Mutex<bool>, std::sync::Condvar),
            f: F,
        }
        impl<F: Fn(usize)> Batch<F> {
            fn drain(&self) {
                loop {
                    let i = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= self.total {
                        break;
                    }
                    // Publish failures before retiring the claim. Keep payload drops off the helper.
                    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.f)(i))) {
                        self.failures.lock().unwrap_or_else(|p| p.into_inner()).push(payload);
                    }
                    if self.remaining.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
                        let mut g = self.done.0.lock().unwrap_or_else(|p| p.into_inner());
                        *g = true;
                        self.done.1.notify_all();
                    }
                }
            }
        }
        let batch = Arc::new(Batch {
            next: std::sync::atomic::AtomicUsize::new(0),
            remaining: std::sync::atomic::AtomicUsize::new(total),
            failures: std::sync::Mutex::new(Vec::new()),
            total,
            done: (std::sync::Mutex::new(false), std::sync::Condvar::new()),
            f,
        });
        let helpers = self.workers.min(total - 1);
        {
            let (m, cv) = &*self.queue;
            let mut g = m.lock().unwrap_or_else(|p| p.into_inner());
            for _ in 0..helpers {
                let b = Arc::clone(&batch);
                g.push_back(Box::new(move || b.drain()));
            }
            cv.notify_all();
        }
        batch.drain();
        let mut g = batch.done.0.lock().unwrap_or_else(|p| p.into_inner());
        while !*g {
            g = batch.done.1.wait(g).unwrap_or_else(|p| p.into_inner());
        }
        drop(g);
        // Match the single-item path. The source thread's join handles failed prewarming.
        let failures = std::mem::take(&mut *batch.failures.lock().unwrap_or_else(|p| p.into_inner()));
        if let Some(payload) = failures.into_iter().next() {
            std::panic::resume_unwind(payload);
        }
    }
}

pub(in crate::generation) fn warm_pool_for_each<F>(total: usize, f: F)
where
    F: Fn(usize) + Send + Sync + 'static,
{
    WarmPool::global().for_each(total, f);
}

pub(in crate::generation) fn warm_window(scene: &WindowScene, key: [i32; 2]) {
    let (at_in_bank, foliage20, grunge) = (alpha_threshold_in_bank(), foliage20_in_packet(), grunge_in_bank());
    let b_passes = bank_passes(at_in_bank, grunge);
    let f_passes: &[&'static str] = if foliage20 { &["", FOLIAGE20_PASS] } else { &[""] };
    if !warm_window_single_pass_on() {
        warm_sources(Family::Bank, scene, key, b_passes);
        warm_sources(Family::Foliage, scene, key, f_passes);
        return;
    }
    if warm_pool_on() {
        let catalog = Arc::clone(&scene.catalog);
        let skip_cached = warm_skip_cached_on();
        let mut seen_models = std::collections::HashSet::new();
        let mut models: Vec<Arc<str>> = Vec::new();
        let mut seen_places = std::collections::HashSet::new();
        let mut places: Vec<(Arc<str>, u32)> = Vec::new();
        for p in scene.owned(key) {
            if seen_models.insert(p.model.as_ref())
                && (!skip_cached || !catalog.has_model_warmed(p.model.as_ref()))
            {
                models.push(Arc::clone(&p.model));
            }
            if seen_places.insert((p.model.as_ref(), p.visible)) {
                places.push((Arc::clone(&p.model), p.visible));
            }
        }
        if places.is_empty() {
            return;
        }
        // Phase 1: warm unique uncached models (record + raw_model + parts) on the shared bounded pool.
        if !models.is_empty() {
            let cat_m = Arc::clone(&catalog);
            let models_arc = Arc::new(models);
            let m_len = models_arc.len();
            WarmPool::global().for_each(m_len, move |i| {
                let m = &models_arc[i];
                let stage_start = std::time::Instant::now();
                if let Some(rec) = cat_m.record(m) {
                    let _ = cat_m.raw_model(&rec);
                    let _ = cat_m.parts(m);
                }
                if crate::generation::window_producer::warm_trace::on() {
                    crate::generation::window_producer::warm_trace::add(crate::generation::window_producer::warm_trace::MODEL, stage_start);
                }
            });
        }
        // Phase 2: collect every unique uncached admitted texture path across all parts of all placements
        // and fan them out individually on the shared bounded pool (no single-model serial tail).
        let mut tex_idx: HashMap<String, usize> = HashMap::new();
        let mut tex_jobs: Vec<(String, bool)> = Vec::new();
        let mut add_tex = |path: &str, need_bc3: bool| {
            let lower = path.to_lowercase();
            if skip_cached
                && let Some(cached) = catalog.cached_texture(&lower)
                && (!need_bc3 || cached.bc3_opaque_ready())
            {
                return;
            }
            if let Some(&idx) = tex_idx.get(&lower) {
                tex_jobs[idx].1 |= need_bc3;
            } else {
                tex_idx.insert(lower, tex_jobs.len());
                tex_jobs.push((path.to_owned(), need_bc3));
            }
        };
        for (model, visible) in &places {
            let Some(rec) = catalog.record(model) else { continue };
            let Ok(raw) = catalog.raw_model(&rec) else { continue };
            for part in catalog.parts(model).iter() {
                if part.indices.count == 0 || visible & part.render_layer == 0 || !part.maps.is_object() {
                    continue;
                }
                let tech = rec.part_techniques(part);
                if tech.is_empty() {
                    continue;
                }
                let Some(vd) = part.raw_index(&raw).and_then(|idx| raw[idx].vertices.as_ref()) else {
                    continue;
                };
                for (family, passes) in [(Family::Bank, b_passes), (Family::Foliage, f_passes)] {
                    for &pass in passes {
                        let at_pass = pass == ALPHA_THRESHOLD_TECHNIQUE;
                        let f20_pass = pass == FOLIAGE20_PASS;
                        let grunge_pass = pass == GRUNGE_PASS;
                        let technique = if at_pass || grunge_pass { pass } else { family.technique() };
                        let stride = if f20_pass { 20 } else { family.stride() };
                        if vd.stride != stride || tech.iter().any(|t| *t != Some(technique)) {
                            continue;
                        }
                        if at_pass && part.original_maps.is_none() {
                            continue;
                        }
                        if grunge_pass && part.original_maps.as_ref().and_then(|m| m.grunge.alpha_intensity).is_none() {
                            continue;
                        }
                        for &(slot, name) in family.maps() {
                            if let Ok(Some(path)) = part.texture_path(name) {
                                let need_bc3 = family == Family::Bank
                                    && !at_pass
                                    && !grunge_pass
                                    && slot == 12
                                    && !super::instance_generation::orm_alpha_unread(part);
                                add_tex(path, need_bc3);
                            }
                        }
                    }
                }
            }
        }
        if !tex_jobs.is_empty() {
            let cat_t = Arc::clone(&catalog);
            let tex_arc = Arc::new(tex_jobs);
            let t_len = tex_arc.len();
            WarmPool::global().for_each(t_len, move |i| {
                let (ref path, need_bc3) = tex_arc[i];
                if let Ok(t) = cat_t.texture(path)
                    && need_bc3
                {
                    let stage_start = std::time::Instant::now();
                    let _ = t.bc3_opaque();
                    if crate::generation::window_producer::warm_trace::on() {
                        crate::generation::window_producer::warm_trace::add(crate::generation::window_producer::warm_trace::TEX_BC3, stage_start);
                    }
                }
            });
        }
        return;
    }
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let threads = *THREADS.get_or_init(|| std::env::var("D2R_PACKET_WARM_THREADS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4usize).min(8));
    if threads < 2 {
        return;
    }
    let catalog = &scene.catalog;
    let mut seen = std::collections::HashSet::new();
    let places: Vec<_> = scene.owned(key).filter(|p| seen.insert((p.model.as_ref(), p.visible))).collect();
    if places.len() < 2 * threads {
        return;
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads {
            let work = || {
                let mut opaque = HashMap::new();
                while let Some(place) = places.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let Some(rec) = catalog.record(&place.model) else { continue };
                    let Ok(raw) = catalog.raw_model(&rec) else { continue };
                    for part in catalog.parts(&place.model).iter() {
                        if part.indices.count == 0 || place.visible & part.render_layer == 0 {
                            continue;
                        }
                        for &pass in b_passes {
                            let _ = admit(Family::Bank, pass, &rec, part, &raw, catalog, &mut opaque);
                        }
                        for &pass in f_passes {
                            let _ = admit(Family::Foliage, pass, &rec, part, &raw, catalog, &mut opaque);
                        }
                    }
                }
            };
            if std::thread::Builder::new().name("packet sources".into()).spawn_scoped(s, work).is_err() {
                break;
            }
        }
    });
}
pub(in crate::generation) fn window_sources_beside() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_WINDOW_SOURCES_BESIDE").is_ok_and(|v| v.trim() == "0"))
}

pub(super) fn admit<'a>(
    family: Family,
    pass: &str,
    rec: &super::scene::MaterialRecord,
    part: &super::scene::Part,
    raw: &'a [super::scene::RawMesh],
    catalog: &super::scene::SourceCatalog,
    opaque: &mut HashMap<String, bool>,
) -> Result<Admit<'a>> {
    let at_pass = pass == ALPHA_THRESHOLD_TECHNIQUE;
    let f20_pass = pass == FOLIAGE20_PASS;
    let grunge_pass = pass == GRUNGE_PASS;
    let technique = if at_pass || grunge_pass { pass } else { family.technique() };
    let stride = if f20_pass { 20 } else { family.stride() };
    let tech = rec.part_techniques(part);
    let vd = match part.raw_index(raw).map(|i| &raw[i]) {
        Some(m) => Some(m.vertices.as_ref().ok_or_else(|| super::WindowError("PrimaryVertexData".into()))?),
        None => None,
    };
    if tech.is_empty() || tech.iter().any(|t| *t != Some(technique)) {
        return Ok(Admit::Skip(PartSkip::Technique));
    }
    let Some(vd) = vd.filter(|v| v.stride == stride) else {
        return Ok(Admit::Skip(PartSkip::Stride(vd.map(|v| v.stride))));
    };
    let alpha_threshold = if at_pass {
        // Folder parts carry no original material record: no AlphaThreshold source.
        let Some(m) = &part.original_maps else {
            return Ok(Admit::Skip(PartSkip::NoAlphaThresholdSource));
        };
        Some(m.alpha_threshold)
    } else if grunge_pass {
        // parts 2f: the key-21 constant of the grunge pass (PS b4.x) is AlphaIntensity.
        let Some(bits) = part.original_maps.as_ref().and_then(|m| m.grunge.alpha_intensity) else {
            return Ok(Admit::Skip(PartSkip::NoAlphaIntensity));
        };
        Some(bits)
    } else {
        None
    };
    if !part.maps.is_object() {
        return err("materialMaps is not an object");
    }
    let mut textures: Vec<(u32, String, Arc<TextureFile>, u32)> = Vec::new();
    for &(slot, name) in family.maps() {
        let Some(path) = part.texture_path(name)? else {
            return Ok(Admit::Skip(PartSkip::MissingMap(name)));
        };
        let t = catalog.texture(path)?;
        let Some(format) = family.format(t.tag) else {
            return Ok(Admit::Skip(PartSkip::TextureFormat(name, t.tag)));
        };
        // The slot-12 gate belongs to the Standard program path only; the original
        // registers every AlphaThreshold section's passes.
        if family == Family::Bank && !at_pass && !grunge_pass && slot == 12 && !super::instance_generation::orm_alpha_unread(part) {
            let o = if warm_window_single_pass_on() {
                t.bc3_opaque()
            } else {
                let lower = path.to_lowercase();
                *opaque.entry(lower).or_insert_with(|| t.omitted_bc3_opaque && (0..t.levels.len()).all(|i| bc3_alpha_opaque(t.level(i))))
            };
            if !o {
                return Ok(Admit::Skip(PartSkip::OrmAlphaGate));
            }
        }
        textures.push((slot, path.to_lowercase(), t, format));
    }
    Ok(Admit::Draw { vd, alpha_threshold, textures })
}

/// The packet verdict of one part of one placement of a window ([`part_census`]).
#[derive(Clone, Debug)]
pub struct PartStatus {
    /// Placement model path (with the `#cloth` key suffix for cloth placements).
    pub model: String,
    pub entity: String,
    pub part: String,
    /// The section's technique(s) as the admission reads them.
    pub techniques: Vec<Option<String>>,
    /// Vertex stride of the part's raw rows (`None`: no vertex data).
    pub stride: Option<u64>,
    /// The part's render layer bit and the placement's `visibleLayers`.
    pub layer: (u32, u32),
    /// `drawn bank` / `drawn bank AT` / `drawn foliage` / `drawn foliage20`, or `skipped: ...`,
    /// or `hidden layer` (the placement's visibleLayers exclude the part's render layer), or
    /// `no material record` (the model is not in the catalogue).
    pub verdict: String,
}

/// Every part of every placement `key` owns, judged by the same [`admit`] rule and
/// the same pass order as [`build`] (bank Standard, bank AT, foliage raw24, foliage stride 20),
/// with the current switch states ([`alpha_threshold_in_bank`], [`foliage20_in_packet`]).
pub fn part_census(scene: &WindowScene, key: [i32; 2]) -> Result<Vec<PartStatus>> {
    let catalog = &scene.catalog;
    let mut opaque = HashMap::new();
    let mut passes: Vec<(Family, &'static str, &'static str)> = vec![(Family::Bank, "", "bank")];
    if alpha_threshold_in_bank() {
        passes.push((Family::Bank, ALPHA_THRESHOLD_TECHNIQUE, "bank AT"));
    }
    passes.push((Family::Foliage, "", "foliage"));
    if foliage20_in_packet() {
        passes.push((Family::Foliage, FOLIAGE20_PASS, "foliage20"));
    }
    if alpha_threshold_in_bank() && grunge_in_bank() {
        passes.push((Family::Bank, GRUNGE_PASS, "bank grunge"));
    }
    let mut out = Vec::new();
    for place in scene.owned(key) {
        let Some(rec) = catalog.record(&place.model) else {
            out.push(PartStatus { model: place.model.to_string(), entity: place.entity.to_string(), part: String::new(), techniques: vec![], stride: None, layer: (0, place.visible), verdict: "no material record".into() });
            continue;
        };
        let raw = catalog.raw_model(&rec)?;
        for part in catalog.parts(&place.model).iter() {
            let techniques: Vec<Option<String>> = rec.part_techniques(part).into_iter().map(|t| t.map(str::to_owned)).collect();
            let stride = part.raw_index(&raw).and_then(|i| raw[i].vertices.as_ref()).map(|v| v.stride);
            let verdict = if place.visible & part.render_layer == 0 {
                "hidden layer".to_string()
            } else {
                let mut reasons = Vec::new();
                let mut drawn = None;
                for &(family, pass, label) in &passes {
                    match admit(family, pass, &rec, part, &raw, catalog, &mut opaque)? {
                        Admit::Draw { .. } => {
                            drawn = Some(label);
                            break;
                        }
                        Admit::Skip(PartSkip::Technique) => {}
                        Admit::Skip(why) => reasons.push(format!("{label}: {why:?}")),
                    }
                }
                match drawn {
                    Some(l) => format!("drawn {l}"),
                    None if reasons.is_empty() => format!("skipped: technique {techniques:?} has no packet pass"),
                    None => format!("skipped: {}", reasons.join("; ")),
                }
            };
            out.push(PartStatus { model: place.model.to_string(), entity: place.entity.to_string(), part: part.name.clone(), techniques, stride, layer: (part.render_layer, place.visible), verdict });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod lightmask_tests {
    /// The receipt carries the placement's `model.lightMask`; a receipt written before the
    /// field (cache) reads back as None (the consumers keep today's per-draw word).
    #[test]
    fn draw_receipt_light_mask_round_trip_and_default() {
        let r = super::DrawReceipt { technique: "StandardMaterial", light_mask: Some(17), shadow_mask: Some(1), ..Default::default() };
        let mut v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["light_mask"], 17);
        let back: super::DrawReceipt = serde_json::from_value(v.clone()).unwrap();
        assert_eq!((back.light_mask, back.shadow_mask), (Some(17), Some(1)));
        v.as_object_mut().unwrap().remove("light_mask");
        let old: super::DrawReceipt = serde_json::from_value(v).unwrap();
        assert_eq!(old.light_mask, None);
    }
}

#[cfg(test)]
mod at_default_tests {
    #[test]
    fn warm_pool_reports_helper_panic_after_draining() {
        use std::sync::{Arc, Mutex, mpsc, atomic::{AtomicUsize, Ordering}};
        use std::time::Duration;

        // Hold the caller on index zero until the queued helper has returned.
        let pool = super::WarmPool { workers: 1, queue: Default::default() };
        let queue = pool.queue.clone();
        let (ready, started) = mpsc::channel();
        let (send, result) = mpsc::channel();
        let limit = Duration::from_secs(5);
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let visits = Arc::new(AtomicUsize::new(0));
        let tail = visits.clone();
        let caller = std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pool.for_each(3, move |i| {
                    if i == 0 {
                        ready.send(()).unwrap();
                        wait.lock().unwrap().recv_timeout(limit * 3).expect("helper stalled");
                    } else if i == 1 {
                        panic!("helper failed");
                    } else {
                        tail.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }));
            send.send(outcome).unwrap();
        });
        started.recv_timeout(limit).unwrap();
        let helper = queue.0.try_lock().unwrap().pop_front().unwrap();
        let (report, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let survived = std::panic::catch_unwind(std::panic::AssertUnwindSafe(helper));
            let _ = report.send(survived.is_ok());
        });
        let survived = finished.recv_timeout(limit).expect("helper stranded");
        release.send(()).unwrap();
        let failure = result.recv_timeout(limit).expect("caller stranded").unwrap_err();
        caller.join().unwrap();
        assert!(survived);
        assert_eq!(visits.load(Ordering::Relaxed), 1);
        assert_eq!(failure.downcast_ref::<&str>(), Some(&"helper failed"));
    }

    #[test]
    fn warm_pool_isolates_nested_panics_and_remains_reusable() {
        use std::sync::{Arc, Mutex, mpsc};
        use std::time::Duration;

        // Bound the entire scenario, including nested waits and replay of queued helpers.
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            // No active helpers. Each submitter must make progress on its own batches.
            let pool = Arc::new(super::WarmPool { workers: 1, queue: Default::default() });
            let outer = pool.clone();
            let inner = pool.clone();
            let visits = Arc::new(Mutex::new(Vec::new()));
            let log = visits.clone();
            let (ready, started) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let wait = Arc::new(Mutex::new(wait));
            let caller = std::thread::spawn(move || {
                outer.for_each(2, move |i| {
                    log.lock().unwrap().push((i, None));
                    if i == 0 {
                        let nested = log.clone();
                        let ready = ready.clone();
                        let wait = wait.clone();
                        inner.for_each(3, move |j| {
                            if j == 1 {
                                ready.send(()).unwrap();
                                wait.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                            }
                            nested.lock().unwrap().push((i, Some(j)));
                            match j {
                                0 => panic!("first read failed"),
                                1 => panic!("second read failed"),
                                _ => {}
                            }
                        });
                    }
                });
            });

            // Submit while the inner batch already holds a failure. An ordinary Err is data.
            started.recv_timeout(Duration::from_secs(5)).unwrap();
            let results = Arc::new(Mutex::new(Vec::new()));
            let output = results.clone();
            pool.for_each(2, move |i| {
                let value = ["missing", "7"][i].parse::<usize>().map_err(|_| "invalid");
                output.lock().unwrap().push(value);
            });
            assert_eq!(*results.lock().unwrap(), [Err("invalid"), Ok(7)]);
            release.send(()).unwrap();
            let failure = caller.join().unwrap_err();
            assert_eq!(failure.downcast_ref::<&str>(), Some(&"first read failed"));
            let expected = [(0, None), (0, Some(0)), (0, Some(1)), (0, Some(2)), (1, None)];
            assert_eq!(*visits.lock().unwrap(), expected);

            let clean = visits.clone();
            pool.for_each(2, move |i| clean.lock().unwrap().push((i + 2, None)));
            let mut all = expected.to_vec();
            all.extend([(2, None), (3, None)]);
            assert_eq!(*visits.lock().unwrap(), all);

            let queued = std::mem::take(&mut *pool.queue.0.lock().unwrap());
            assert!(!queued.is_empty());
            for helper in queued {
                helper();
            }
            assert!(pool.queue.0.lock().unwrap().is_empty());
            assert_eq!(*results.lock().unwrap(), [Err("invalid"), Ok(7)]);
            assert_eq!(*visits.lock().unwrap(), all);
            done.send(()).unwrap();
        });
        finished.recv_timeout(Duration::from_secs(15)).expect("warm pool stalled or failed");
    }

    /// AT append is on by default; only `D2R_AT_IN_BANK=0` turns it off.
    #[test]
    fn alpha_threshold_default_on() {
        assert!(super::alpha_threshold_mode(None));
        assert!(super::alpha_threshold_mode(Some("1")));
        assert!(!super::alpha_threshold_mode(Some("0")));
    }

    /// parts 2c: the stride-20 Foliage append is on by default; only `D2R_FOLIAGE20=0` turns it off.
    #[test]
    fn foliage20_default_on() {
        assert!(super::foliage20_mode(None));
        assert!(super::foliage20_mode(Some("1")));
        assert!(!super::foliage20_mode(Some("0")));
    }

    /// parts 2f: the grunge append is on by default; only `D2R_GRUNGE=0` turns it off.
    #[test]
    fn grunge_default_on() {
        assert!(super::grunge_mode(None));
        assert!(super::grunge_mode(Some("1")));
        assert!(!super::grunge_mode(Some("0")));
    }

    /// loadperf Report 86: bounded prewarm pool visits every index exactly once even under
    /// concurrent multi-window callers.
    #[test]
    fn warm_pool_for_each_exact_coverage() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let n = 128usize;
        let hits: Arc<Vec<AtomicUsize>> = Arc::new((0..n).map(|_| AtomicUsize::new(0)).collect());
        std::thread::scope(|s| {
            for _ in 0..4 {
                let h = Arc::clone(&hits);
                s.spawn(move || {
                    super::warm_pool_for_each(n, move |i| {
                        h[i].fetch_add(1, Ordering::Relaxed);
                    });
                });
            }
        });
        for (i, c) in hits.iter().enumerate() {
            assert_eq!(c.load(Ordering::Relaxed), 4, "index {i} must execute once per caller");
        }
    }

    #[test]
    fn warm_skip_cached_gate() {
        assert_eq!(super::WARM_SKIP_CACHED_ENV, "D2R_WARM_SKIP_CACHED");
        assert!(super::warm_skip_cached_on());
    }
}

#[cfg(test)]
mod mesh_ids_tests {
    use super::{KeyHasher, KeyInterner, MESH_IDS_REVISION, MeshFile, MeshIds, bank_key, mesh_key, root_identity};
    use std::hash::{BuildHasher, BuildHasherDefault, Hasher};

    const CKEY: [u8; 16] = [7; 16];

    /// mesh: equal keys share one dense id; different keys never share; ids are dense in
    /// first-use order and index the key table.
    #[test]
    fn interner_shares_equal_keys_and_separates_others() {
        let mut n = KeyInterner::default();
        assert_eq!(n.intern(0xdead_beef), 0);
        assert_eq!(n.intern(42), 1);
        assert_eq!(n.intern(0xdead_beef), 0);
        assert_eq!(n.intern(u64::MAX), 2);
        assert_eq!(n.intern(42), 1);
        assert_eq!(n.intern(0), 3);
        assert_eq!(n.keys(), &[0xdead_beef, 42, u64::MAX, 0]);
        assert_eq!(n.into_keys(), vec![0xdead_beef, 42, u64::MAX, 0]);
    }

    /// mesh: the identity hasher passes an already hashed u64 key through (no SipHash).
    #[test]
    fn key_hasher_passes_u64_through() {
        let b = BuildHasherDefault::<KeyHasher>::default();
        for k in [0u64, 1, 0x0123_4567_89ab_cdef, u64::MAX] {
            assert_eq!(b.hash_one(k), k);
            let mut h = KeyHasher::default();
            h.write_u64(k);
            assert_eq!(h.finish(), k);
        }
    }

    /// mesh: the vertex and index row keys are a pure function of their inputs and change
    /// with every input: file (content key or path, and the kind), pose, detail, mesh, stride, group.
    #[test]
    fn mesh_key_depends_on_every_input() {
        let base = |group| mesh_key(MeshFile::ContentKey(CKEY), 0, [4, 4], 3, 28, group);
        let v = base(None);
        let i = base(Some([96, 12]));
        assert_eq!(v, base(None));
        assert_eq!(i, base(Some([96, 12])));
        let others = [
            i,
            mesh_key(MeshFile::ContentKey([8; 16]), 0, [4, 4], 3, 28, None),
            mesh_key(MeshFile::Path("import:data/hd/env/model/a.model"), 0, [4, 4], 3, 28, None),
            mesh_key(MeshFile::Path("folder:data/hd/env/model/a.model"), 0, [4, 4], 3, 28, None),
            mesh_key(MeshFile::ContentKey(CKEY), 1, [4, 4], 3, 28, None),
            mesh_key(MeshFile::ContentKey(CKEY), 0, [3, 4], 3, 28, None),
            mesh_key(MeshFile::ContentKey(CKEY), 0, [4, 3], 3, 28, None),
            mesh_key(MeshFile::ContentKey(CKEY), 0, [4, 4], 4, 28, None),
            mesh_key(MeshFile::ContentKey(CKEY), 0, [4, 4], 3, 20, None),
            base(Some([0, 12])),
            base(Some([96, 13])),
            base(Some([0, 0])),
        ];
        let mut all = vec![v];
        all.extend(others);
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len(), "{all:x?}");
    }

    /// mesh: the bank key changes with the root constants, every world matrix element (by
    /// bits, so -0.0 differs from 0.0), the PS b4 block and the fade word.
    #[test]
    fn bank_key_depends_on_every_input() {
        let mut cb = vec![0u8; super::CB_BYTES];
        let root = root_identity(&cb);
        cb[super::CB_BYTES - 1] = 1;
        let root2 = root_identity(&cb);
        assert_ne!(root, root2);
        let world = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [10.0, 20.0, 30.0, 1.0]];
        let b4 = [0u8; 16];
        let fade = 1.0f32.to_le_bytes();
        let k = bank_key(root, &world, &b4, &fade);
        assert_eq!(k, bank_key(root, &world, &b4, &fade));
        let mut all = vec![k, bank_key(root2, &world, &b4, &fade)];
        for r in 0..4 {
            for c in 0..4 {
                let mut w = world;
                w[r][c] = if w[r][c] == 0.0 { -0.0 } else { w[r][c] + 0.5 };
                all.push(bank_key(root, &w, &b4, &fade));
            }
        }
        for at in [0, 15] {
            let mut b = b4;
            b[at] = 1;
            all.push(bank_key(root, &world, &b, &fade));
        }
        all.push(bank_key(root, &world, &b4, &[0; 4]));
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len(), "{all:x?}");
    }

    /// mesh: the per-packet table checks its revision, draw count and id range, names each
    /// draw's keys, and round-trips through JSON (the `packet.json` and stage manifest form);
    /// stats written before mesh (no field) read back as absent.
    #[test]
    fn mesh_ids_check_keys_and_json() {
        let ids = MeshIds { revision: MESH_IDS_REVISION, keys: vec![11, 22, 33, 44], draws: vec![[0, 1, 2], [0, 1, 3]] };
        assert_eq!(ids.check(2), Ok(()));
        assert_eq!(ids.check(3), Err("mesh id draw count"));
        assert_eq!(ids.draw_keys(1), Some([11, 22, 44]));
        assert_eq!(ids.draw_keys(2), None);
        let mut bad = ids.clone();
        bad.draws[1][2] = 4;
        assert_eq!(bad.check(2), Err("mesh id range"));
        let mut old = ids.clone();
        old.revision = 0;
        assert_eq!(old.check(2), Err("mesh id revision"));
        assert!(old.shared().is_none());
        assert_eq!(ids.shared().as_deref(), Some(&ids));
        let v = serde_json::to_value(&ids).unwrap();
        assert_eq!(serde_json::from_value::<MeshIds>(v.clone()).unwrap(), ids);
        let mut extra = v;
        extra["other"] = serde_json::json!(1);
        assert!(serde_json::from_value::<MeshIds>(extra).is_err());
        let mut stats = serde_json::to_value(super::PacketStats { mesh_ids: ids.clone(), ..Default::default() }).unwrap();
        assert_eq!(serde_json::from_value::<super::PacketStats>(stats.clone()).unwrap().mesh_ids, ids);
        stats.as_object_mut().unwrap().remove("mesh_ids").unwrap();
        let old_stats: super::PacketStats = serde_json::from_value(stats).unwrap();
        assert_eq!(old_stats.mesh_ids, MeshIds::default());
    }
}
