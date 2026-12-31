//! Source-preserving CPU views for the retained renderer packet profiles.
//! No GPU allocation, shader lowering, residency or world publication occurs.
use crate::{
    authority::{AssetSpec, Domain, Pin, SourceCapability, Ticket},
    cache::ReadyWindow,
    encoded::{self, ByteSpan, EncodedPacket},
    snapshot::Snapshot,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, Weak},
};
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ready owner: {0}")]
    Owner(#[from] crate::cache::Error),
    #[error("encoded source: {0}")]
    Source(#[from] encoded::Error),
    #[error("typed source: {0}")]
    Authority(#[from] crate::authority::Error),
    #[error("grass input: {0}")]
    Input(#[from] crate::inputs::Error),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported renderer input: {0}")]
    Invalid(&'static str),
}
pub type Result<T> = std::result::Result<T, Error>;
fn require(ok: bool, why: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Invalid(why)) }
}
struct Life {
    ready: ReadyWindow,
    ticket: Ticket,
    pin: Pin,
}
impl Life {
    fn check(&self) -> Result<()> {
        self.ready.for_demand(&self.ticket)?;
        self.pin.check()?;
        Ok(())
    }
}
/// Checked immutable Arc-backed ranges. Retaining a view retains the SAME
/// source/window pin. A borrowed slice is data, never a future draw permit.
#[derive(Clone)]
pub struct ByteView {
    life: Arc<Life>,
    parts: Arc<[ByteSpan]>,
    length: u64,
    logical_offset: u64,
    /// loadperf build 8: the content hash of a view of [`SHA_MEMO_MIN`] bytes or more, computed once for the
    /// view and its clones (the bytes are immutable). The producer, the fact checks, the binder and the upload plan
    /// each hashed the same mesh buffers of a window (join profile: 1.0 CPU-second, a quarter of it on the one
    /// upload thread). `D2R_VIEW_SHA_MEMO=0`: hashed at every call, as before.
    sha: Option<Arc<std::sync::OnceLock<[u8; 32]>>>,
    /// mesh (user decision 2026-12-09): the upload name of a model draw's vertex rows, index rows or
    /// constant bank, from the 64-bit key the packet stored at emit ([`mesh_name`]); `None` for every other
    /// view, which [`Self::upload_identity`] names by its backing identity.
    name: Option<[u8; 32]>,
}
/// Smaller views (header fields) carry no memo.
const SHA_MEMO_MIN: u64 = 4096;
fn sha_memo_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_VIEW_SHA_MEMO").map_or(true, |v| v.trim() != "0"))
}
#[derive(Clone, Debug, Serialize)]
pub struct BackingRange {
    pub sha256: String,
    pub source_bytes: u64,
    pub offset: u64,
    pub bytes: u64,
}
impl ByteView {
    pub fn check(&self) -> Result<()> {
        self.life.check()
    }
    pub fn len(&self) -> u64 {
        self.length
    }
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
    pub fn logical_offset(&self) -> u64 {
        self.logical_offset
    }
    pub fn chunks(&self) -> Result<impl Iterator<Item = &[u8]>> {
        self.check()?;
        Ok(self
            .parts
            .iter()
            .flat_map(|p| p.data.chunks(p.offset, p.length).expect("validated backing range")))
    }
    pub fn backing_ranges(&self) -> Result<Vec<BackingRange>> {
        self.check()?;
        Ok(self
            .parts
            .iter()
            .map(|p| BackingRange {
                sha256: hex(p.data.sha256()),
                source_bytes: p.data.len(),
                offset: p.offset,
                bytes: p.length,
            })
            .collect())
    }
    pub fn shares_allocation(&self, other: &Self) -> Result<bool> {
        self.check()?;
        other.check()?;
        Ok(self
            .parts
            .iter()
            .any(|a| other.parts.iter().any(|b| a.data.same_allocation(&b.data))))
    }
    pub fn sha256(&self) -> Result<[u8; 32]> {
        let memo = self.sha.as_ref().filter(|_| sha_memo_on());
        if let Some(sha) = memo.and_then(|m| m.get()) {
            self.check()?;
            return Ok(*sha);
        }
        VIEW_CONTENT_HASHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut h = Sha256::new();
        for b in self.chunks()? {
            h.update(b);
        }
        let sha: [u8; 32] = h.finalize().into();
        if let Some(m) = memo {
            let _ = m.set(sha);
        }
        Ok(sha)
    }
    /// A metadata identity of the view; no byte is read. It names the
    /// view's ranges of its backing snapshots by their stored content addresses ([`Snapshot::sha256`], set when
    /// each snapshot was admitted and never recomputed here), the backing lengths and the ranges. Two views of the
    /// same ranges of snapshots with the same address get the same identity; any other view gets a different one,
    /// so bytes that can differ never share it. Equal bytes at a different backing or offset get a different
    /// identity (they do not share where [`Self::sha256`] made them share). Relies on the invariant
    /// [`crate::generation::stream_source::ContentStore::insert`] already relies on: equal snapshot addresses mean
    /// equal snapshot bytes.
    /// mesh (user decision 2026-12-09): the identity the upload store keys this view by; no byte is read and
    /// nothing is hashed. A model draw's vertex rows, index rows and constant bank carry the name built from the
    /// key the packet stored at emit ([`mesh_name`]); every other view (terrain, points, grass, a packet
    /// without stored keys) is named by [`Self::backing_identity`].
    pub fn upload_identity(&self) -> Result<[u8; 32]> {
        match self.name {
            Some(name) => {
                self.check()?;
                Ok(name)
            }
            None => self.backing_identity(),
        }
    }
    /// mesh: whether this view carries a stored upload name ([`Self::upload_identity`]).
    pub fn is_named(&self) -> bool {
        self.name.is_some()
    }
    fn named(mut self, name: [u8; 32]) -> Self {
        self.name = Some(name);
        self
    }
    pub fn backing_identity(&self) -> Result<[u8; 32]> {
        self.check()?;
        Ok(backing_identity_of(
            self.length,
            self.parts.iter().map(|p| (p.data.sha256(), p.data.len(), p.offset, p.length)),
        ))
    }
    pub fn read_exact_at(&self, at: u64, out: &mut [u8]) -> Result<()> {
        self.check()?;
        require(
            at.checked_add(out.len() as u64)
                .is_some_and(|n| n <= self.length),
            "view read bounds",
        )?;
        let mut skip = at;
        let mut wrote = 0;
        for p in self.parts.iter() {
            if skip >= p.length {
                skip -= p.length;
                continue;
            }
            let n = (out.len() - wrote).min((p.length - skip) as usize);
            require(p.data.read_exact_at(p.offset + skip, &mut out[wrote..wrote + n]), "view read bounds")?;
            wrote += n;
            skip = 0;
            if wrote == out.len() {
                break;
            }
        }
        Ok(())
    }
    /// loadperf build 14: the bytes `at..at + len` as borrowed slices, in order, without a copy (the staging
    /// of an upload writes them straight into mapped memory).
    pub fn slices_at(&self, at: u64, len: u64, mut f: impl FnMut(&[u8])) -> Result<()> {
        self.check()?;
        require(at.checked_add(len).is_some_and(|n| n <= self.length), "view read bounds")?;
        let (mut skip, mut left) = (at, len);
        for p in self.parts.iter() {
            if left == 0 {
                break;
            }
            if skip >= p.length {
                skip -= p.length;
                continue;
            }
            let n = left.min(p.length - skip);
            for c in p.data.chunks(p.offset + skip, n).ok_or(Error::Invalid("view read bounds"))? {
                f(c);
            }
            left -= n;
            skip = 0;
        }
        require(left == 0, "view read bounds")
    }
}
fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|x| format!("{x:02x}")).collect()
}
/// mesh: [`ByteView::sha256`] calls that hashed view bytes (memo hits excluded), process-wide. The load path
/// test checks that preparing a packet with stored mesh keys adds none.
static VIEW_CONTENT_HASHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn view_content_hashes() -> u64 {
    VIEW_CONTENT_HASHES.load(std::sync::atomic::Ordering::Relaxed)
}
/// mesh: the upload kinds of a model draw's named views.
const NAME_VERTEX: u8 = 1;
const NAME_INDEX: u8 = 2;
const NAME_BANK: u8 = 3;
/// mesh (user decision 2026-12-09): the 32-byte upload name of a model draw view from the 64-bit key stored
/// at emit (`window_packets::packet::MeshIds`), laid out without hashing: `D2NAME09`, the kind, the id
/// table revision, the key. The keys are independent of the window and the process, so equal names in the
/// process-wide upload store name equal bytes (up to the accepted 64-bit collision).
fn mesh_name(kind: u8, key: u64) -> [u8; 32] {
    let mut n = [0u8; 32];
    n[..8].copy_from_slice(b"D2NAME09");
    n[8] = kind;
    n[12..16].copy_from_slice(&crate::generation::window_packets::packet::MESH_IDS_REVISION.to_le_bytes());
    n[16..24].copy_from_slice(&key.to_le_bytes());
    n
}
/// [`ByteView::backing_identity`] of a view of `length` bytes over `parts` (backing content
/// address, backing length, offset, length), in order. Fixed-size records and a trailing count: unambiguous.
fn backing_identity_of(length: u64, parts: impl Iterator<Item = ([u8; 32], u64, u64, u64)>) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"d2r-map/view-backing1209/v1\0");
    h.update(length.to_le_bytes());
    let mut count = 0u64;
    for (address, backing, offset, bytes) in parts {
        h.update(address);
        h.update(backing.to_le_bytes());
        h.update(offset.to_le_bytes());
        h.update(bytes.to_le_bytes());
        count += 1;
    }
    h.update(count.to_le_bytes());
    h.finalize().into()
}
/// The identity of a texture from the backing identities of its subresource views, in order.
fn texture_identity_of(views: &[[u8; 32]]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"d2r-map/texture-views1209/v1\0");
    h.update((views.len() as u64).to_le_bytes());
    for v in views {
        h.update(v);
    }
    h.finalize().into()
}
/// The `payloadSHA256` field of a texture the renderer declares from
/// window snapshot views (the grass inputs and the grass atlas). A resident texture (every view empty: grass
/// t35/t36 ring slots) keeps the SHA-256 of its empty payload, as before (no byte to read). Any other texture is
/// named by the backing identities of its views ([`ByteView::backing_identity`]) instead of the SHA-256 of
/// its bytes, which was computed on every load: the field is then a payload identity, not a payload digest
/// (nothing compares it with the bytes; the upload store and the grass atlas share key on it in-process).
fn texture_payload(views: &[ByteView]) -> Result<String> {
    if views.iter().all(ByteView::is_empty) {
        for v in views {
            v.check()?;
        }
        return Ok(hex(Sha256::digest(b"")));
    }
    let mut ids = Vec::with_capacity(views.len());
    for v in views {
        ids.push(v.backing_identity()?);
    }
    Ok(hex(texture_identity_of(&ids)))
}
enum Input<'a> {
    Packet(&'a EncodedPacket),
    Original(&'a Snapshot),
}
struct Cursor<'a> {
    input: Input<'a>,
    at: u64,
    life: Arc<Life>,
}
impl Cursor<'_> {
    fn len(&self) -> u64 {
        match &self.input {
            Input::Packet(p) => p.len(),
            Input::Original(p) => p.len(),
        }
    }
    fn view(&mut self, n: u64) -> Result<ByteView> {
        self.life.check()?;
        let at = self.at;
        require(
            at.checked_add(n).is_some_and(|end| end <= self.len()),
            "packet range",
        )?;
        self.at += n;
        let parts = match &self.input {
            Input::Packet(p) => p.ranges(at, n)?,
            Input::Original(p) => {
                if n == 0 {
                    Vec::new()
                } else {
                    vec![ByteSpan {
                        data: (*p).clone(),
                        offset: at,
                        length: n,
                    }]
                }
            }
        };
        Ok(ByteView {
            life: self.life.clone(),
            parts: parts.into(),
            length: n,
            logical_offset: at,
            sha: (n >= SHA_MEMO_MIN).then(Default::default),
            name: None,
        })
    }
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut b = [0; N];
        self.view(N as u64)?.read_exact_at(0, &mut b)?;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn finish(&self) -> Result<()> {
        require(self.at == self.len(), "unconsumed packet bytes")
    }
    fn string(&mut self) -> Result<String> {
        let n = self.u32()?;
        require(n <= 1024 * 1024, "string bound")?;
        let mut b = vec![0; n as usize];
        self.view(n.into())?.read_exact_at(0, &mut b)?;
        String::from_utf8(b).map_err(|_| Error::Invalid("UTF8 source path"))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Topology {
    PatchList3,
    TriangleList,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VertexFormat {
    Float32x4,
    Float32x3,
    Float32x2,
    Snorm16x4,
    Snorm8x4,
    Unorm8x4,
    Float16x2,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribute {
    pub semantic_index: u32,
    pub format: VertexFormat,
    pub offset: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[serde(rename = "SourceBank45")]
    SourceBank,
    #[serde(rename = "SourceFoliage23")]
    SourceFoliage,
}
/// light1124 foliage20: AUTHORED host-container extension of BMMP2101 (our packet
/// format, not game data). In the SourceFoliage packet, a model draw whose vertex-count
/// word has this bit set is a FoliageMaterial section on 20-byte rows (the SourceBank
/// raw20 layout; original pair vs_models_v key 0 + ps_foliage_p). Flagged draws are
/// contiguous at the end (`foliage20First`, cross-checked against the producer provenance
/// in the viewer). Vertex counts are at most 4_000_000, so the bit is free; parsers
/// without this extension refuse it ("geometry counts"). Draws without the bit parse
/// exactly as before.
pub const FOLIAGE20_BIT: u32 = 0x8000_0000;
/// light1124 foliage20: decodes one model draw's vertex-count word (model index `draw`)
/// and keeps the stride-20 boundary: returns (vertex count, stride-20). Refuses the bit
/// outside the foliage packet and a raw24 draw after the first stride-20 draw.
pub fn model_draw_word(word: u32, profile: Profile, draw: usize, first: &mut Option<usize>) -> Result<(u32, bool)> {
    let foliage20 = word & FOLIAGE20_BIT != 0;
    if foliage20 {
        require(profile == Profile::SourceFoliage, "stride-20 draw outside the foliage packet")?;
        first.get_or_insert(draw);
    } else {
        require(first.is_none(), "raw24 draw after the first stride-20 foliage draw")?;
    }
    Ok((word & !FOLIAGE20_BIT, foliage20))
}
/// The vertex layout of a model draw (stride-20 foliage draws use the raw20 layout).
fn model_layout(profile: Profile, foliage20: bool) -> (u32, Topology, Vec<Attribute>) {
    layout(if foliage20 { Profile::SourceBank } else { profile }, false)
}
fn layout(profile: Profile, terrain: bool) -> (u32, Topology, Vec<Attribute>) {
    use VertexFormat::*;
    let fields = if terrain {
        vec![
            (Float32x4, 0),
            (Float32x3, 16),
            (Float32x4, 0),
            (Float32x2, 16),
        ]
    } else if profile == Profile::SourceBank {
        vec![
            (Snorm16x4, 0),
            (Snorm8x4, 8),
            (Snorm8x4, 12),
            (Float16x2, 16),
        ]
    } else {
        vec![
            (Snorm16x4, 0),
            (Snorm8x4, 8),
            (Snorm8x4, 12),
            (Unorm8x4, 16),
            (Float16x2, 20),
        ]
    };
    (
        if terrain {
            28
        } else if profile == Profile::SourceBank {
            20
        } else {
            24
        },
        if terrain {
            Topology::PatchList3
        } else {
            Topology::TriangleList
        },
        fields
            .into_iter()
            .enumerate()
            .map(|(i, (format, offset))| Attribute {
                semantic_index: i as u32,
                format,
                offset,
            })
            .collect(),
    )
}
/// Original descriptor, no wgpu format reinterpretation. Declaration includes
/// exact resource/SRV dimensions, sample fields, component mapping and mip view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TextureFormat {
    Rgba32Float,
    Rgba16Float,
    Rgba8Unorm,
    Rgba8Srgb,
    Bc3Unorm,
    Bc3Srgb,
    Bc4Unorm,
    Bc6hUf16,
    /// bank_template A5: DXGI 41 (grass t41 height, one float per texel).
    R32Float,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TextureView {
    Texture2d,
    Texture2dArray,
    Texture3d,
    Cube,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ResourceDimension {
    Texture2d,
    Texture3d,
}
/// Exact supported source fields. Component mapping is the original default;
/// nondefault mappings/flags/view subsets are rejected upstream, not discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct TextureDescriptor {
    pub kind: u32,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub mips: u32,
    pub source_format: u32,
    pub format: TextureFormat,
    pub dimension: ResourceDimension,
    pub view: TextureView,
    pub sample_count: u32,
    pub sample_quality: u32,
    pub resource_flags: u32,
    pub most_detailed_mip: u32,
    pub first_array_slice: u32,
    pub array_size: Option<u32>,
    pub plane_slice: u32,
    pub min_lod_clamp_bits: u32,
}
fn descriptor(v: &Value) -> Result<TextureDescriptor> {
    // bank_template A5: a declaration without bytes is a GPU-resident slot (grass t35/t36).
    if v["bytes"].as_u64() == Some(0) {
        AssetSpec::from_resident_declaration(v)?;
    } else {
        AssetSpec::from_declaration(v)?;
    }
    let s = &v["shape"];
    let n = |key: &str| -> Result<u32> {
        s[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(Error::Invalid("typed texture descriptor integer"))
    };
    let source_format = n("format")?;
    let format = match source_format {
        2 => TextureFormat::Rgba32Float,
        10 => TextureFormat::Rgba16Float,
        28 => TextureFormat::Rgba8Unorm,
        29 => TextureFormat::Rgba8Srgb,
        77 => TextureFormat::Bc3Unorm,
        78 => TextureFormat::Bc3Srgb,
        80 => TextureFormat::Bc4Unorm,
        95 => TextureFormat::Bc6hUf16,
        41 => TextureFormat::R32Float,
        _ => return Err(Error::Invalid("unsupported source texture format")),
    };
    let view = match s["viewDimension"].as_str() {
        Some("texture2d") => TextureView::Texture2d,
        Some("texture2darray") => TextureView::Texture2dArray,
        Some("texture3d") => TextureView::Texture3d,
        Some("cube") => TextureView::Cube,
        _ => return Err(Error::Invalid("unsupported source texture view")),
    };
    let dimension = match s["resourceDimension"].as_str() {
        Some("texture2d") => ResourceDimension::Texture2d,
        Some("texture3d") => ResourceDimension::Texture3d,
        _ => return Err(Error::Invalid("unsupported source resource dimension")),
    };
    Ok(TextureDescriptor {
        kind: n("kind")?,
        width: n("width")?,
        height: n("height")?,
        layers: n("layers")?,
        mips: n("mips")?,
        source_format,
        format,
        dimension,
        view,
        sample_count: n("sampleCount")?,
        sample_quality: n("sampleQuality")?,
        resource_flags: n("resourceFlags")?,
        most_detailed_mip: n("mostDetailedMip")?,
        first_array_slice: n("firstArraySlice")?,
        array_size: if s["arraySize"].is_null() {
            None
        } else {
            Some(n("arraySize")?)
        },
        plane_slice: n("planeSlice")?,
        min_lod_clamp_bits: 0,
    })
}
pub struct Texture {
    descriptor: TextureDescriptor,
    declaration: Value,
    subresources: Vec<ByteView>,
    reserved_asset: bool,
}
impl Texture {
    pub fn descriptor(&self) -> TextureDescriptor {
        self.descriptor
    }
    pub fn declaration(&self) -> &Value {
        &self.declaration
    }
    pub fn subresources(&self) -> &[ByteView] {
        &self.subresources
    }
    pub fn reserved_asset(&self) -> bool {
        self.reserved_asset
    }
    pub fn identity(&self) -> &str {
        self.declaration["id"]
            .as_str()
            .expect("validated typed identity")
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum BindingStage {
    VertexPixelMask(u32),
    Compute,
}
pub struct TextureBinding {
    header: Option<[u32; 8]>,
    stage: BindingStage,
    slot: u32,
    reference: Option<u32>,
    texture: Arc<Texture>,
}
impl TextureBinding {
    pub fn header(&self) -> Option<[u32; 8]> {
        self.header
    }
    pub fn stage(&self) -> BindingStage {
        self.stage
    }
    pub fn slot(&self) -> u32 {
        self.slot
    }
    pub fn prior_reference(&self) -> Option<u32> {
        self.reference
    }
    pub fn texture(&self) -> &Arc<Texture> {
        &self.texture
    }
}
pub struct Mesh {
    vertices: ByteView,
    indices: ByteView,
    constants: ByteView,
    nv: u32,
    ni: u32,
    stride: u32,
    topology: Topology,
    attributes: Vec<Attribute>,
    bindings: Vec<TextureBinding>,
    geometry_sha: [u8; 32],
}
impl Mesh {
    pub fn vertices(&self) -> &ByteView {
        &self.vertices
    }
    pub fn indices(&self) -> &ByteView {
        &self.indices
    }
    pub fn constants(&self) -> &ByteView {
        &self.constants
    }
    pub fn vertex_count(&self) -> u32 {
        self.nv
    }
    pub fn index_count(&self) -> u32 {
        self.ni
    }
    pub fn stride(&self) -> u32 {
        self.stride
    }
    pub fn topology(&self) -> Topology {
        self.topology
    }
    pub fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
    pub fn bindings(&self) -> &[TextureBinding] {
        &self.bindings
    }
    /// Exact geometry+declaration+topology content key. Renderer must ALSO include
    /// actual shader consumption and device generation in its GPU cache key.
    pub fn geometry_sha256(&self) -> [u8; 32] {
        self.geometry_sha
    }
}
pub struct Packet {
    profile: Profile,
    extent: [u32; 2],
    terrain: Mesh,
    models: Vec<Mesh>,
    /// light1124 foliage20: index into `models` of the first stride-20 foliage draw.
    foliage20_first: Option<usize>,
    points: ByteView,
    point_count: u32,
    logical_sha: [u8; 32],
    logical_bytes: u64,
}
impl Packet {
    pub fn profile(&self) -> Profile {
        self.profile
    }
    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
    pub fn terrain(&self) -> &Mesh {
        &self.terrain
    }
    pub fn models(&self) -> &[Mesh] {
        &self.models
    }
    /// light1124 foliage20: index into [`Self::models`] of the first stride-20 foliage draw
    /// ([`FOLIAGE20_BIT`]); None when the packet has none (byte-identical to the raw24 format).
    pub fn foliage20_first(&self) -> Option<usize> {
        self.foliage20_first
    }
    pub fn points(&self) -> &ByteView {
        &self.points
    }
    pub fn point_count(&self) -> u32 {
        self.point_count
    }
    pub fn logical_sha256(&self) -> [u8; 32] {
        self.logical_sha
    }
    pub fn logical_bytes(&self) -> u64 {
        self.logical_bytes
    }
}
pub struct Grass {
    extent: [u32; 2],
    capacity: u32,
    constants: Vec<ByteView>,
    inputs: Vec<TextureBinding>,
    compute: ByteView,
    vertex: ByteView,
    triangles: ByteView,
    triangle_count: u32,
    atlas: Arc<Texture>,
    wind: ByteView,
}
impl Grass {
    pub fn extent(&self) -> [u32; 2] {
        self.extent
    }
    pub fn capacity(&self) -> u32 {
        self.capacity
    }
    pub fn constants(&self) -> &[ByteView] {
        &self.constants
    }
    pub fn inputs(&self) -> &[TextureBinding] {
        &self.inputs
    }
    pub fn compute_shader(&self) -> &ByteView {
        &self.compute
    }
    pub fn vertex_shader(&self) -> &ByteView {
        &self.vertex
    }
    pub fn triangles(&self) -> &ByteView {
        &self.triangles
    }
    pub fn triangle_count(&self) -> u32 {
        self.triangle_count
    }
    pub fn atlas(&self) -> &Arc<Texture> {
        &self.atlas
    }
    pub fn wind(&self) -> &ByteView {
        &self.wind
    }
}
struct Bundle {
    life: Arc<Life>,
    packets: [Packet; 2],
    grass: Grass,
}
#[derive(Clone)]
pub struct RendererPrepared {
    inner: Arc<Bundle>,
}
impl RendererPrepared {
    /// Cheap association with an already checked background upload plan.
    /// Identity is ownership identity, not a new source/draw capability.
    pub fn shares_bundle(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
    pub fn check(&self) -> Result<()> {
        self.inner.life.check()
    }
    pub fn pin(&self) -> Result<Pin> {
        self.check()?;
        Ok(self.inner.life.pin.clone())
    }
    pub fn key(&self) -> &str {
        self.inner.life.ready.key()
    }
    /// Sealed authority handles remain distinct from descriptive hashes.
    pub fn source(&self) -> Result<crate::authority::SourceCapability> {
        Ok(self
            .inner
            .life
            .ready
            .for_demand(&self.inner.life.ticket)?
            .source()
            .clone())
    }
    pub fn ticket(&self) -> Result<Ticket> {
        self.check()?;
        Ok(self.inner.life.ticket.clone())
    }
    pub fn catalog_sequence(&self) -> u64 {
        self.inner.life.ready.catalog_sequence()
    }
    pub fn packet(&self, index: usize) -> Result<&Packet> {
        self.check()?;
        self.inner
            .packets
            .get(index)
            .ok_or(Error::Invalid("packet role"))
    }
    /// Catalogue data of this demand, including its sparse terrain owners.
    pub fn grass_source_row(&self) -> Result<&Value> {
        self.check()?;
        let life = &self.inner.life;
        Ok(life.ready.for_demand(&life.ticket)?.row())
    }

    /// A queued donor request must not pin the packet while another upload runs.
    /// This grants only the same checked material operation while the source lives.
    pub fn deferred_grass_tile(&self) -> GrassTileSource {
        GrassTileSource(Arc::downgrade(&self.inner))
    }

    /// Only secondary owners from this packet can supply a material. The
    /// returned atlas views have the same lifetime checks as primary views.
    pub fn grass_tile_material(&self, stem: &str) -> Result<Option<(Arc<[u8]>, Arc<Texture>)>> {
        let row = self.grass_source_row()?;
        let owners =
            crate::grass::biomes::WindowBiomes::from_provenance(&row["provenance"]["grassBiomes"])?;
        if !owners.stems().skip(1).any(|s| s == stem) {
            return Ok(None);
        }
        let mut host = vec![0; crate::clutter_table::CB11_BYTES];
        self.grass()?.constants()[2].read_exact_at(0, &mut host)?;
        let Some((table, meta)) =
            crate::generation::window_packets::grass::GrassTemplate::tile_material(
                owners.primary(),
                stem,
                &host,
            )
        else {
            return Ok(None);
        };
        let cursor = Cursor {
            input: Input::Original(&meta),
            at: 0,
            life: self.inner.life.clone(),
        };
        Ok(Some((table, grass_atlas(cursor, &meta)?)))
    }

    pub fn grass(&self) -> Result<&Grass> {
        self.check()?;
        Ok(&self.inner.grass)
    }
    /// bank_template P3 (S1): the payload-free identity of this bundle. See [`PreparedToken`].
    pub fn token(&self) -> PreparedToken {
        let life = &self.inner.life;
        PreparedToken {
            source: life.ready.graph.source().clone(),
            ticket: life.ticket.clone(),
            graph_domain: life.ready.graph.inner.pin.domain(),
            pin_domain: life.pin.domain(),
            key: life.ready.key().to_owned(),
            content: life.ready.content,
            catalog_sequence: life.ready.catalog_sequence(),
            bundle: Arc::downgrade(&self.inner),
        }
    }
}
/// Weak access to one prepared window's checked grass tile material.
pub struct GrassTileSource(Weak<Bundle>);
impl GrassTileSource {
    /// Once the bundle is gone this queued read can never succeed.
    /// A live bundle still needs the checks in read at the time of use.
    pub fn expired(&self) -> bool {
        self.0.strong_count() == 0
    }

    pub fn read(self, stem: &str) -> Result<Option<(Arc<[u8]>, Arc<Texture>)>> {
        let Some(inner) = self.0.upgrade() else { return Ok(None) };
        RendererPrepared { inner }.grass_tile_material(stem)
    }
}

/// bank_template P3 (S1): what a GPU window needs from its source after bind, without the payload.
///
/// A [`RendererPrepared`], every [`ByteView`] and the `Life` they share reach the window's
/// pin and through it every payload snapshot, so any retained clone keeps the whole window
/// payload alive. The token keeps only the demand ticket, the source capability, the two pin
/// domains, the key/content and a weak bundle reference:
/// - [`Self::check`] gives the same outcome, in the same order and with the same error, as
///   [`RendererPrepared::check`] (`ReadyWindow::for_demand` = source + graph pin domain +
///   ticket epoch/live + key + content, then the pin domain), for as long as the window stays
///   demanded, whether or not the payload is still alive;
/// - [`Self::is`] is the ownership association of [`RendererPrepared::shares_bundle`];
/// - it grants no packet or byte access. Bytes needed after bind must be copied out at bind.
#[derive(Clone)]
pub struct PreparedToken {
    source: SourceCapability,
    ticket: Ticket,
    graph_domain: Domain,
    pin_domain: Domain,
    key: String,
    content: [u8; 32],
    catalog_sequence: u64,
    bundle: Weak<Bundle>,
}
impl PreparedToken {
    pub fn check(&self) -> Result<()> {
        // ReadyWindow::for_demand -> PreparedWindow::check_ticket (encoded errors).
        let graph = || -> encoded::Result<()> {
            self.source.check()?;
            self.graph_domain.check()?;
            self.source.check_ticket(&self.ticket)?;
            if self.ticket.key() != self.key {
                return Err(encoded::Error::Invalid("prepared key"));
            }
            Ok(())
        };
        // ReadyWindow::for_demand content match (cache errors).
        let demand = || -> crate::cache::Result<()> {
            graph()?;
            if self.ticket.content() != self.content {
                return Err(crate::cache::Error::Invalid("current demand content"));
            }
            Ok(())
        };
        demand()?;
        self.pin_domain.check()?;
        Ok(())
    }
    /// Same bundle as `prepared` (pointer identity; the weak reference keeps the allocation,
    /// so the address is never reused while the token lives).
    pub fn is(&self, prepared: &RendererPrepared) -> bool {
        std::ptr::eq(self.bundle.as_ptr(), Arc::as_ptr(&prepared.inner))
    }
    /// Two tokens of the same bundle (`Weak::ptr_eq`).
    pub fn same(&self, other: &PreparedToken) -> bool {
        Weak::ptr_eq(&self.bundle, &other.bundle)
    }
    /// Whether any [`RendererPrepared`] clone of the bundle is still alive (diagnostics only:
    /// the payload can still be held by a retained [`ByteView`]).
    pub fn bundle_alive(&self) -> bool {
        self.bundle.strong_count() > 0
    }
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn content(&self) -> [u8; 32] {
        self.content
    }
    pub fn catalog_sequence(&self) -> u64 {
        self.catalog_sequence
    }
    pub fn source(&self) -> Result<SourceCapability> {
        self.check()?;
        Ok(self.source.clone())
    }
    pub fn ticket(&self) -> Result<Ticket> {
        self.check()?;
        Ok(self.ticket.clone())
    }
}

/// The empty terrain mesh of a window without a TerrainMaterial model (no
/// vertex and no index). The packet readers admit it for the terrain mesh only; the producer reaches
/// it only for such a stage scene (the world producer reports a window without terrain vertex
/// Outside before conversion, rof), so the packets of normal windows are unchanged.
/// bug 2: the grass ownership triangles are the window's terrain triangles (the
/// `D2GRRUN1` writer copies every terrain index triple), so their bound is the terrain mesh bound of
/// [`mesh`] (12 000 000 indices / 3). The former 65 536 was a host sanity bound without a source; Act IV
/// windows (Pandemonium Fortress and its plan neighbours) exceed it, their source failed, the on-screen
/// window stayed missing and the world never became resident (loading screen forever).
/// `D2R_GRASS_TRI_BOUND=0`: the former bound.
pub fn grass_triangle_bound() -> u32 {
    grass_triangle_bound_for(std::env::var("D2R_GRASS_TRI_BOUND").ok().as_deref())
}

fn grass_triangle_bound_for(value: Option<&str>) -> u32 {
    if value.is_some_and(|v| v.trim() == "0") { 65_536 } else { 12_000_000 / 3 }
}

#[cfg(test)]
mod grass_triangle_bound_tests {
    #[test]
    fn grass_triangle_bound_is_the_terrain_bound_by_default() {
        assert_eq!(super::grass_triangle_bound_for(None), 4_000_000);
        assert_eq!(super::grass_triangle_bound_for(Some("1")), 4_000_000);
        assert_eq!(super::grass_triangle_bound_for(Some(" 0 ")), 65_536);
    }
}

pub fn empty_terrain(nv: u32, ni: u32) -> bool {
    nv == 0 && ni == 0
}
/// `names`: the stored upload keys of a model draw's `[vertex rows, index rows, constant bank]` (mesh).
fn mesh(c: &mut Cursor, profile: Profile, terrain: bool, foliage20: bool, nv: u32, ni: u32, names: Option<[u64; 3]>) -> Result<Mesh> {
    require(
        (nv != 0 || (terrain && empty_terrain(nv, ni))) && nv <= 4_000_000 && ni <= 12_000_000 && ni % 3 == 0,
        "geometry counts/topology",
    )?;
    let (stride, topology, attributes) = if terrain { layout(profile, true) } else { model_layout(profile, foliage20) };
    let mut constants = c.view(28 * 1536)?;
    let mut vertices = c.view(u64::from(nv) * u64::from(stride))?;
    let mut indices = c.view(u64::from(ni) * 4)?;
    if let Some([v, i, b]) = names {
        vertices = vertices.named(mesh_name(NAME_VERTEX, v));
        indices = indices.named(mesh_name(NAME_INDEX, i));
        constants = constants.named(mesh_name(NAME_BANK, b));
    }
    // One pass over the view's chunks (the per-index read walked the view's
    // parts for every index); the same rule, every index below the vertex count.
    let mut top = 0u32;
    words(&indices, |w| top = top.max(w))?;
    require(ni == 0 || top < nv, "index bounds")?;
    let layout_index = (terrain as u8) | ((matches!(profile, Profile::SourceFoliage) as u8) << 1) | ((foliage20 as u8) << 2);
    if let Some([v, i, _]) = names {
        // mesh (user decision 2026-12-09): the geometry key of a named model draw is laid out from its stored
        // keys, the stride and the layout (no hash): `D2GEOM09`, layout index, stride, vertex key, index key.
        let mut geometry_sha = [0u8; 32];
        geometry_sha[..8].copy_from_slice(b"D2GEOM09");
        geometry_sha[8] = layout_index;
        geometry_sha[12..16].copy_from_slice(&stride.to_le_bytes());
        geometry_sha[16..24].copy_from_slice(&v.to_le_bytes());
        geometry_sha[24..32].copy_from_slice(&i.to_le_bytes());
        return Ok(Mesh { vertices, indices, constants, nv, ni, stride, topology, attributes, bindings: Vec::new(), geometry_sha });
    }
    let mut h = Sha256::new();
    h.update(b"d2r-map/immutable-geometry04/v1\0");
    h.update(stride.to_le_bytes());
    if encoded::prep_fast_resolve_on() {
        let idx = layout_index as usize;
        static LAYOUT_JSON: [std::sync::OnceLock<Vec<u8>>; 8] = [const { std::sync::OnceLock::new() }; 8];
        let bytes = LAYOUT_JSON[idx].get_or_init(|| {
            serde_json::to_vec(&(topology, &attributes)).expect("static layout encoding")
        });
        h.update(bytes);
    } else {
        h.update(
            serde_json::to_vec(&(topology, &attributes))
                .map_err(|_| Error::Invalid("layout encoding"))?,
        );
    }
    // mesh (user decision 2026-12-09): no view content hash on load. A mesh without stored keys (the
    // terrain, a packet written without `meshIds1209`) is named by the backing identities of its views
    // (metadata only, no byte read): its views share only with views of the same backing ranges.
    h.update(vertices.upload_identity()?);
    h.update(indices.upload_identity()?);
    Ok(Mesh {
        vertices,
        indices,
        constants,
        nv,
        ni,
        stride,
        topology,
        attributes,
        bindings: Vec::new(),
        geometry_sha: h.finalize().into(),
    })
}
fn textures(c: &mut Cursor, cache: &mut Vec<Arc<Texture>>) -> Result<Vec<TextureBinding>> {
    let count = c.u32()?;
    require(count <= 128, "texture binding count")?;
    let mut bindings = Vec::new();
    for _ in 0..count {
        let header_at = c.at;
        let mut h = [0; 8];
        for n in &mut h {
            *n = c.u32()?;
        }
        require((1..=3).contains(&h[0]) && h[1] < 64, "texture stage/slot")?;
        if h[2] == 0 {
            let texture = cache
                .get(h[3] as usize)
                .ok_or(Error::Invalid("forward texture reference"))?
                .clone();
            bindings.push(TextureBinding {
                header: Some(h),
                stage: BindingStage::VertexPixelMask(h[0]),
                slot: h[1],
                reference: Some(h[3]),
                texture,
            });
            continue;
        }
        let typed = match &c.input {
            Input::Packet(p) => p.texture_use(header_at),
            _ => None,
        }
        .ok_or(Error::Invalid("missing typed original texture use"))?
        .clone();
        require(typed.header == h, "texture header alias")?;
        // b3ring S1b: a resident ring slot (0-byte levels) is bound from the GPU registry.
        let spec = AssetSpec::from_packet_declaration(&typed.declaration)?;
        let lengths = typed.declaration["lengths"]
            .as_array()
            .ok_or(Error::Invalid("typed mip lengths"))?;
        let mut subresources = Vec::new();
        for n in lengths {
            let bytes = c.u64()?;
            require(n.as_u64() == Some(bytes), "texture subresource bytes")?;
            subresources.push(c.view(bytes)?);
        }
        require(
            subresources.iter().map(ByteView::len).sum::<u64>() == spec.bytes(),
            "complete texture payload",
        )?;
        let texture = Arc::new(Texture {
            descriptor: descriptor(&typed.declaration)?,
            declaration: typed.declaration,
            subresources,
            reserved_asset: true,
        });
        cache.push(texture.clone());
        bindings.push(TextureBinding {
            header: Some(h),
            stage: BindingStage::VertexPixelMask(h[0]),
            slot: h[1],
            reference: None,
            texture,
        });
    }
    Ok(bindings)
}
fn packet(life: Arc<Life>, source: &EncodedPacket, profile: Profile) -> Result<Packet> {
    let mut c = Cursor {
        input: Input::Packet(source),
        at: 0,
        life,
    };
    require(c.bytes::<8>()? == *b"BMMP2101", "BMMP2101 magic")?;
    let extent = [c.u32()?, c.u32()?];
    require(
        extent.iter().all(|n| *n != 0 && *n <= 4096),
        "packet extent",
    )?;
    let nv = c.u32()?;
    let ni = c.u32()?;
    let count = c.u32()?;
    require(count <= 7500, "model count")?;
    // mesh: the draws' upload keys stored at emit; checked against the draw count, never recomputed.
    let names = source.mesh_ids();
    if let Some(ids) = names {
        ids.check(count as usize).map_err(Error::Invalid)?;
    }
    let mut terrain = mesh(&mut c, profile, true, false, nv, ni, None)?;
    let mut cache = Vec::new();
    terrain.bindings = textures(&mut c, &mut cache)?;
    let mut models = Vec::new();
    let mut foliage20_first = None;
    for draw in 0..count as usize {
        let (nv, foliage20) = model_draw_word(c.u32()?, profile, draw, &mut foliage20_first)?;
        let ni = c.u32()?;
        let mut m = mesh(&mut c, profile, false, foliage20, nv, ni, names.and_then(|n| n.draw_keys(draw)))?;
        m.bindings = textures(&mut c, &mut cache)?;
        models.push(m);
    }
    let point_count = c.u32()?;
    require(point_count <= 256, "point record count")?;
    let points = c.view(u64::from(point_count) * 48)?;
    c.finish()?;
    Ok(Packet {
        profile,
        extent,
        terrain,
        models,
        foliage20_first,
        points,
        point_count,
        logical_sha: source.logical_sha256(),
        logical_bytes: source.len(),
    })
}
/// loadperf Report 88: parallelize `bank` / `foliage` / `grass` inside `prepare_renderer`.
/// Off: `D2R_PREP_PAR_RENDERER=0`. (The grass atlas declaration memo of the same report,
/// [`grass_atlas_decl`], no longer depends on this switch since deps 1209.)
pub const PREP_PAR_RENDERER_ENV: &str = "D2R_PREP_PAR_RENDERER";
pub fn prep_par_renderer_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(PREP_PAR_RENDERER_ENV).map_or(true, |v| v.trim() != "0"))
}

/// The grass atlas declaration, memoized by the immutable `Arc<[u8]>` allocation that holds the atlas bytes
/// (loadperf Report 88; `Weak`-checked, so a later allocation at the same address is a new entry).
/// The declaration names the atlas by the backing identity of its
/// views ([`texture_payload`]), no longer by the SHA-256 of its ~53 MiB (once per template per process).
/// That identity contains the runtime grass snapshot's address, which differs per window (its prefix is the
/// window's), so the memo is what keeps one identity, and one shared GPU atlas, for every window whose runtime
/// grass holds the same template tail allocation (the generated and stage-cache paths). It is on whatever
/// `D2R_PREP_PAR_RENDERER` says. A window whose atlas is not in a shared allocation names its own atlas.
/// The template's build identity (`GrassTemplate::identity`) is not reachable here: this function sees the
/// window's snapshots only.
#[allow(clippy::type_complexity)]
fn grass_atlas_decl(
    meta: &Snapshot,
    atlas_start: u64,
    atlas_len: u64,
    width: u32,
    height: u32,
    layers: u32,
    mips: u32,
    subs: &[ByteView],
) -> Result<Value> {
    let Some((arc, off, len)) = meta.shared_arc_slice(atlas_start, atlas_len) else {
        return texture_declaration(width, height, layers, mips, 29, true, subs);
    };
    type Key = (usize, usize, usize, u32, u32, u32, u32);
    type Entry = (Weak<[u8]>, Arc<std::sync::OnceLock<std::result::Result<Value, String>>>);
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<Key, Entry>>> =
        std::sync::OnceLock::new();
    let map = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let key: Key = (Arc::as_ptr(&arc) as *const u8 as usize, off, len, width, height, layers, mips);
    let cell = {
        let mut g = map.lock().unwrap_or_else(|p| p.into_inner());
        g.retain(|_, (w, _)| w.strong_count() > 0);
        if let Some((w, existing)) = g.get(&key) {
            if w.upgrade().is_some_and(|a| Arc::ptr_eq(&a, &arc)) {
                Arc::clone(existing)
            } else {
                let c = Arc::new(std::sync::OnceLock::new());
                g.insert(key, (Arc::downgrade(&arc), Arc::clone(&c)));
                c
            }
        } else {
            let c = Arc::new(std::sync::OnceLock::new());
            g.insert(key, (Arc::downgrade(&arc), Arc::clone(&c)));
            c
        }
    };
    let res = cell.get_or_init(|| {
        texture_declaration(width, height, layers, mips, 29, true, subs).map_err(|e| e.to_string())
    });
    match res {
        Ok(v) => Ok(v.clone()),
        Err(_) => texture_declaration(width, height, layers, mips, 29, true, subs),
    }
}

fn texture_declaration(
    width: u32,
    height: u32,
    layers: u32,
    mips: u32,
    format: u32,
    array: bool,
    views: &[ByteView],
) -> Result<Value> {
    // A payload identity, no byte read (see [`texture_payload`]).
    let payload = texture_payload(views)?;
    let lengths: Vec<_> = views.iter().map(ByteView::len).collect();
    let declaration = declaration_of(width, height, layers, mips, format, array, &lengths, payload)?;
    if views.iter().all(|v| v.len() == 0) {
        AssetSpec::from_resident_declaration(&declaration)?;
    } else {
        AssetSpec::from_declaration(&declaration)?;
    }
    Ok(declaration)
}
/// The typed declaration (identity, path, shape) of a texture with these subresource lengths and
/// payload field (`payload`: the SHA-256 over all subresources in order for [`legacy_r32_texture`], the
/// payload identity of [`texture_payload`] for [`texture_declaration`]); not validated.
#[allow(clippy::too_many_arguments)]
fn declaration_of(width: u32, height: u32, layers: u32, mips: u32, format: u32, array: bool, lengths: &[u64], payload: String) -> Result<Value> {
    let shape = json!({"kind":2,"width":width,"height":height,"layers":layers,"mips":mips,"format":format,"resourceDimension":"texture2d","sampleCount":1,"sampleQuality":0,"resourceFlags":0,"viewDimension":if array{"texture2darray"}else{"texture2d"},"componentMapping":"D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING","mostDetailedMip":0,"firstArraySlice":0,"arraySize":layers,"planeSlice":0,"minLODClamp":0});
    let identity = json!({"shape":shape,"lengths":lengths,"payloadSHA256":payload});
    let mut h = Sha256::new();
    h.update(b"d2rvs/texture-asset49/v1\0");
    h.update(serde_json::to_vec(&identity).map_err(|_| Error::Invalid("texture identity"))?);
    let id = hex(h.finalize());
    Ok(json!({"id":id,"path":format!("assets/{}/{}.bin",&id[..2],id),"shape":shape,"lengths":lengths,"payloadSHA256":payload,"bytes":lengths.iter().sum::<u64>()}))
}
/// bank_template: the from_window_sources (RGBA32F) form of an A5 R32Float texture (grass t41), as
/// the pinned region-5 path declares it: every texel `x` re-expanded to `(x, 0, 0, 0)` exactly as
/// [`crate::generation::window_packets::legacy_grass_input`] does for the container. Returns the
/// RGBA32F descriptor, declaration and per-subresource `(length, SHA-256)`, computed by streaming
/// (nothing is materialised); `None` for every other format. For content comparisons only.
#[allow(clippy::type_complexity)]
pub fn legacy_r32_texture(t: &Texture) -> Result<Option<(TextureDescriptor, Value, Vec<(u64, [u8; 32])>)>> {
    let d = t.descriptor();
    if d.format != TextureFormat::R32Float {
        return Ok(None);
    }
    const ZERO: [u8; 12] = [0; 12];
    let mut all = Sha256::new();
    let mut subs = Vec::new();
    for v in t.subresources() {
        require(v.len() % 4 == 0, "R32Float subresource alignment")?;
        let mut one = Sha256::new();
        let mut buf = Vec::with_capacity(1 << 16);
        let mut carry = Vec::with_capacity(4);
        for c in v.chunks()? {
            let mut c = c;
            if !carry.is_empty() {
                let k = (4 - carry.len()).min(c.len());
                carry.extend_from_slice(&c[..k]);
                c = &c[k..];
                if carry.len() < 4 {
                    continue;
                }
                buf.extend_from_slice(&carry);
                buf.extend_from_slice(&ZERO);
                carry.clear();
            }
            let whole = c.len() / 4 * 4;
            for x in c[..whole].chunks_exact(4) {
                buf.extend_from_slice(x);
                buf.extend_from_slice(&ZERO);
                if buf.len() >= 1 << 16 {
                    one.update(&buf);
                    all.update(&buf);
                    buf.clear();
                }
            }
            carry.extend_from_slice(&c[whole..]);
        }
        one.update(&buf);
        all.update(&buf);
        subs.push((v.len() * 4, one.finalize().into()));
    }
    let lengths: Vec<u64> = subs.iter().map(|s| s.0).collect();
    let array = d.view == TextureView::Texture2dArray;
    let declaration = declaration_of(d.width, d.height, d.layers, d.mips, 2, array, &lengths, hex(all.finalize()))?;
    Ok(Some((TextureDescriptor { source_format: 2, format: TextureFormat::Rgba32Float, ..d }, declaration, subs)))
}
fn finite(view: &ByteView) -> Result<()> {
    require(view.len() % 4 == 0, "float record alignment")?;
    let mut all = true;
    words(view, |w| all &= f32::from_bits(w).is_finite())?;
    require(all, "nonfinite source float")
}
/// Every little-endian u32 of `view` (a length that is a multiple of 4), in order,
/// read chunk by chunk; a word that straddles two chunks is assembled.
fn words(view: &ByteView, each: impl FnMut(u32)) -> Result<()> {
    require(view.len() % 4 == 0, "word view alignment")?;
    words_of(view.chunks()?, each)
}
fn words_of<'a>(chunks: impl Iterator<Item = &'a [u8]>, mut each: impl FnMut(u32)) -> Result<()> {
    let mut carry = [0u8; 4];
    let mut held = 0;
    for mut chunk in chunks {
        if held != 0 {
            let n = (4 - held).min(chunk.len());
            carry[held..held + n].copy_from_slice(&chunk[..n]);
            held += n;
            chunk = &chunk[n..];
            if held < 4 {
                continue;
            }
            each(u32::from_le_bytes(carry));
            held = 0;
        }
        let whole = chunk.chunks_exact(4);
        let rest = whole.remainder();
        for w in whole {
            each(u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
        }
        carry[..rest.len()].copy_from_slice(rest);
        held = rest.len();
    }
    require(held == 0, "word view coverage")
}
fn grass_atlas(mut c: Cursor<'_>, meta: &Snapshot) -> Result<Arc<Texture>> {
    let width = c.u32()?;
    let height = c.u32()?;
    let mips = c.u32()?;
    let layers = c.u32()?;
    require(
        width != 0
            && height != 0
            && width <= 4096
            && height <= 4096
            && mips != 0
            && mips <= 13
            && layers == 10,
        "grass atlas shape",
    )?;
    let atlas_start = c.at;
    let mut subs = Vec::new();
    for _ in 0..layers {
        for mip in 0..mips {
            let n = c.u32()?;
            let expected = u64::from((width >> mip).max(1)) * u64::from((height >> mip).max(1)) * 4;
            require(
                u64::from(n) == expected,
                "grass atlas original mip footprint",
            )?;
            subs.push(c.view(expected)?);
        }
    }
    let atlas_len = c.at.saturating_sub(atlas_start);
    c.finish()?;
    let declaration = grass_atlas_decl(meta, atlas_start, atlas_len, width, height, layers, mips, &subs)?;
    Ok(Arc::new(Texture {
        descriptor: descriptor(&declaration)?,
        declaration,
        subresources: subs,
        reserved_asset: false,
    }))
}

fn grass(life: Arc<Life>, empty_terrain: bool) -> Result<Grass> {
    let graph = life.ready.for_demand(&life.ticket)?;
    let raw = graph.original(1)?;
    let parsed = crate::inputs::grass(&mut raw.reader())?;
    let mut input = Cursor {
        input: Input::Original(raw),
        at: 20,
        life: life.clone(),
    };
    let mut constants = Vec::new();
    for n in [928, 400, 56336, 64] {
        constants.push(input.view(n)?);
    }
    let mut bindings = Vec::new();
    for t in &parsed.textures {
        let mut subs = Vec::new();
        for s in &t.subresources {
            let mut c = Cursor {
                input: Input::Original(raw),
                at: s.offset,
                life: life.clone(),
            };
            subs.push(c.view(s.bytes)?);
        }
        let array = t.view == crate::inputs::View::Texture2dArray;
        // DXGI word: 28 for an RGBA8 UNORM ring texture (t35/t36), 41 for an R32Float t41
        // (bank_template A5), else 2 (RGBA32F).
        let dxgi = match t.format {
            crate::inputs::Format::Rgba8Unorm => 28,
            crate::inputs::Format::R32Float => 41,
            _ => 2,
        };
        let declaration = texture_declaration(t.width, t.height, t.layers, 1, dxgi, array, &subs)?;
        bindings.push(TextureBinding {
            header: None,
            stage: BindingStage::Compute,
            slot: t.slot,
            reference: None,
            texture: Arc::new(Texture {
                descriptor: descriptor(&declaration)?,
                declaration,
                subresources: subs,
                reserved_asset: false,
            }),
        });
    }
    let meta = graph.original(0)?;
    let mut c = Cursor {
        input: Input::Original(meta),
        at: 0,
        life: life.clone(),
    };
    require(c.bytes::<8>()? == *b"D2GRRUN1", "runtime grass magic")?;
    let path = c.string()?;
    let input_ref = graph.row()["inputs"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["role"] == "grass-input"))
        .map(|r| &r["reference"])
        .ok_or(Error::Invalid("grass input provenance"))?;
    let expected = input_ref["path"]
        .as_str()
        .ok_or(Error::Invalid("grass input provenance"))?;
    // 908 generated windows name their grass input by content label
    // `generated://sha256/<hex>`. An identical label binds without
    // filesystem access ONLY when it names exactly the admitted grass-input
    // bytes (SHA-256 and size equal to the row reference); any other label
    // still needs the disk path identity below.
    let admitted = hex(raw.sha256());
    let content_bound = path == expected
        && expected.strip_prefix("generated://sha256/") == Some(admitted.as_str())
        && input_ref["sha256"].as_str() == Some(admitted.as_str())
        && input_ref["bytes"].as_u64() == Some(raw.len());
    require(
        content_bound
            || Path::new(&path).canonicalize()? == Path::new(expected).canonicalize()?,
        "runtime grass source path binding",
    )?;
    let mut shaders = Vec::new();
    for _ in 0..2 {
        let n = c.u32()?;
        require((32..=4 * 1024 * 1024).contains(&n), "grass shader size")?;
        let v = c.view(n.into())?;
        let mut tag = [0; 4];
        v.read_exact_at(0, &mut tag)?;
        require(tag == *b"DXBC", "grass shader source magic")?;
        shaders.push(v);
    }
    let triangle_count = c.u32()?;
    require(
        // A window whose terrain mesh is empty (see [`empty_terrain`]) has no
        // ground triangle to crop; any other window keeps the non-empty rule.
        (triangle_count != 0 || empty_terrain) && triangle_count <= grass_triangle_bound(),
        "grass crop triangle count",
    )?;
    let triangles = c.view(u64::from(triangle_count) * 24)?;
    finite(&triangles)?;
    let atlas = grass_atlas(c, meta)?;
    let source_wind = graph.original(2)?;
    let mut w = Cursor {
        input: Input::Original(source_wind),
        at: 0,
        life: life.clone(),
    };
    require(w.bytes::<8>()? == *b"D2GWIND1", "source wind magic")?;
    let wind = w.view(32)?;
    w.finish()?;
    finite(&wind)?;
    let mut b = [0; 32];
    wind.read_exact_at(0, &mut b)?;
    let values: Vec<f32> = b
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    require(
        values[0] * values[0] + values[1] * values[1] + values[2] * values[2] >= 0.99
            && values[3] >= 0.,
        "source wind vector",
    )?;
    Ok(Grass {
        extent: [parsed.width, parsed.height],
        capacity: parsed.count,
        constants,
        inputs: bindings,
        compute: shaders.remove(0),
        vertex: shaders.remove(0),
        triangles,
        triangle_count,
        atlas,
        wind,
    })
}
pub fn prepare_renderer(ready: ReadyWindow, ticket: Ticket) -> Result<RendererPrepared> {
    let pin = ready.for_demand(&ticket)?.pin()?;
    let life = Arc::new(Life { ready, ticket, pin });
    life.check()?;
    let (bank, foliage, grass) = if prep_par_renderer_on() {
        let graph = life.ready.for_demand(&life.ticket)?;
        let bank_src = graph.packet(0)?;
        let fol_src = graph.packet(1)?;
        let mut hdr = Cursor {
            input: Input::Packet(bank_src),
            at: 0,
            life: life.clone(),
        };
        require(hdr.bytes::<8>()? == *b"BMMP2101", "BMMP2101 magic")?;
        let _ = [hdr.u32()?, hdr.u32()?];
        let empty = empty_terrain(hdr.u32()?, hdr.u32()?);
        std::thread::scope(|s| -> Result<(Packet, Packet, Grass)> {
            let l_fol = life.clone();
            let l_gr = life.clone();
            let h_fol = s.spawn(move || packet(l_fol, fol_src, Profile::SourceFoliage));
            let h_gr = s.spawn(move || grass(l_gr, empty));
            let bank = packet(life.clone(), bank_src, Profile::SourceBank)?;
            let foliage = h_fol.join().map_err(|_| Error::Invalid("prepare foliage panic"))??;
            let grass = h_gr.join().map_err(|_| Error::Invalid("prepare grass panic"))??;
            Ok((bank, foliage, grass))
        })?
    } else {
        let bank = packet(
            life.clone(),
            life.ready.for_demand(&life.ticket)?.packet(0)?,
            Profile::SourceBank,
        )?;
        let foliage = packet(
            life.clone(),
            life.ready.for_demand(&life.ticket)?.packet(1)?,
            Profile::SourceFoliage,
        )?;
        let empty = empty_terrain(bank.terrain().vertex_count(), bank.terrain().index_count());
        let grass = grass(life.clone(), empty)?;
        (bank, foliage, grass)
    };
    life.check()?;
    Ok(RendererPrepared {
        inner: Arc::new(Bundle {
            life,
            packets: [bank, foliage],
            grass,
        }),
    })
}

// ------------------------------------------------ 923: output extent ----
// The retained BMMP2101 packets were written by the region packet preparers
// (from_window_sources `prepare_packet.generated.py` / `prepare_foliage.generated.py`)
// with `w,h=1920,1080`. The fields they derive from (w, h) are:
//   1. header words 8..16: `struct.pack('<5I',w,h,...)`;
//   2. every 28-root bank (terrain bank and each per-draw copy), stage s in
//      {0,1}, rows 0 and 1 of root 3+14s: `pack_into('<4f',...,w,h,1/w,1/h)`
//      (Python f64 reciprocal, packed to f32);
//   3. the window camera projection P00 = sy*h/w in the view-projection rows
//      21..24 and 29..32 of the same roots.
// (3) depends on the aspect only: at an extent with the packet's exact aspect
// (w_new*h_old == w_old*h_new) the f64 quotient h/w is identical, so those rows
// are unchanged. Other aspects need the writer's f64 camera replay and are
// refused (UNRESOLVED here). wiki "4K render path923".

/// Extent the retained packets were prepared at (`w,h=1920,1080`).
pub const NATIVE_EXTENT: [u32; 2] = [1920, 1080];
/// Camera roots whose rows 0 and 1 carry `[w, h, 1/w, 1/h]` (stage 0, stage 1).
pub const VIEWPORT_ROOTS: [usize; 2] = [3, 17];
/// The writer's derived row `[w, h, 1/w, 1/h]`: f64 reciprocal rounded to f32.
pub fn viewport_row(extent: [u32; 2]) -> [f32; 4] {
    let [w, h] = extent.map(f64::from);
    [w as f32, h as f32, (1. / w) as f32, (1. / h) as f32]
}
fn viewport_bytes(extent: [u32; 2]) -> [u8; 16] {
    let mut b = [0; 16];
    for (i, v) in viewport_row(extent).iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    b
}
/// Extents a packet prepared at `source` can be re-derived to: nonzero, the
/// packet bound 4096, and exactly the source aspect (see the note above).
pub fn check_extent(source: [u32; 2], extent: [u32; 2]) -> Result<()> {
    require(
        extent.iter().chain(&source).all(|n| *n != 0 && *n <= 4096),
        "packet extent",
    )?;
    require(
        u64::from(extent[0]) * u64::from(source[1]) == u64::from(source[0]) * u64::from(extent[1]),
        "extent aspect differs from the packet aspect (projection re-derivation UNRESOLVED)",
    )
}
/// Validates a runtime render extent (1..=4096 per axis, any aspect ratio).
pub fn check_runtime_extent(extent: [u32; 2]) -> Result<()> {
    require(
        extent.iter().all(|n| (1..=4096).contains(n)),
        "runtime extent out of bounds (expected 1..=4096 per axis)",
    )
}
/// Rewrites the derived viewport rows of one whole 28-root bank prepared at
/// `source` to `extent`. The bank's current rows must equal the writer's
/// formula at `source` (proves the field identity before replacing it).
pub fn bank_at_extent(bank: &mut [u8], source: [u32; 2], extent: [u32; 2]) -> Result<()> {
    require(bank.len() == 28 * 1536, "whole 28-root bank")?;
    check_extent(source, extent)?;
    let (old, new) = (viewport_bytes(source), viewport_bytes(extent));
    for root in VIEWPORT_ROOTS {
        for row in 0..2 {
            let at = root * 1536 + row * 16;
            require(bank[at..at + 16] == old, "bank viewport row differs from the writer formula")?;
            bank[at..at + 16].copy_from_slice(&new);
        }
    }
    Ok(())
}
/// Byte offsets of every whole bank of a raw BMMP2101 packet (the
/// self-describing walk of `native/streaming/encoded_preparation/prepare11.cpp`).
pub fn packet_banks(bytes: &[u8], profile: Profile) -> Result<Vec<usize>> {
    let mut at = 0usize;
    let mut take = |n: u64| -> Result<usize> {
        let start = at;
        let end = u64::try_from(at).ok().and_then(|a| a.checked_add(n)).filter(|e| *e <= bytes.len() as u64);
        at = end.ok_or(Error::Invalid("packet truncated"))? as usize;
        Ok(start)
    };
    let u32_at = |p: usize| u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
    require(bytes.len() >= 28 && bytes[..8] == *b"BMMP2101", "BMMP2101 magic")?;
    take(28)?;
    let draws = u32_at(24);
    require(draws <= 7500, "model count")?;
    let mut banks = Vec::new();
    let mut counts = [u32_at(16), u32_at(20)];
    let mut first = None;
    let mut stride = 28u64;
    for draw in 0..=draws {
        if draw > 0 {
            let p = take(8)?;
            let (nv, foliage20) = model_draw_word(u32_at(p), profile, draw as usize - 1, &mut first)?;
            counts = [nv, u32_at(p + 4)];
            stride = u64::from(model_layout(profile, foliage20).0);
        }
        let empty = draw == 0 && empty_terrain(counts[0], counts[1]); // The empty terrain mesh
        let [nv, ni] = counts.map(u64::from);
        require((nv != 0 || empty) && nv <= 4_000_000 && ni <= 12_000_000, "geometry counts")?;
        banks.push(take(28 * 1536)?);
        take(nv * stride + ni * 4)?;
        let count = u32_at(take(4)?);
        require(count <= 128, "texture binding count")?;
        for _ in 0..count {
            let h = take(32)?;
            let (kind, layers, mips) = (u32_at(h + 8), u32_at(h + 20), u32_at(h + 24));
            if kind == 0 {
                continue;
            }
            require(layers != 0 && layers <= 256 && mips != 0 && mips <= 14, "texture count/shape")?;
            for _ in 0..if kind == 3 { mips } else { layers * mips } {
                let p = take(8)?;
                take(u64::from_le_bytes(bytes[p..p + 8].try_into().unwrap()))?;
            }
        }
    }
    let points = u32_at(take(4)?);
    require(points <= 256, "point record count")?;
    take(u64::from(points) * 48)?;
    require(at == bytes.len(), "packet suffix")?;
    Ok(banks)
}
/// A raw BMMP2101 packet with every resolution-derived field re-derived at
/// `extent` (header words and both viewport rows of both camera roots of every
/// bank). At the packet's own extent the result is the input, byte for byte.
pub fn packet_at_extent(bytes: &[u8], profile: Profile, extent: [u32; 2]) -> Result<Vec<u8>> {
    let banks = packet_banks(bytes, profile)?;
    let source = [8, 12].map(|p| u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap()));
    check_extent(source, extent)?;
    let mut out = bytes.to_vec();
    out[8..12].copy_from_slice(&extent[0].to_le_bytes());
    out[12..16].copy_from_slice(&extent[1].to_le_bytes());
    for at in banks {
        bank_at_extent(&mut out[at..at + 28 * 1536], source, extent)?;
    }
    Ok(out)
}
impl RendererPrepared {
    /// Logical bytes of packet `index` (0 bank, 1 foliage) re-derived at `extent`.
    pub fn packet_bytes_at_extent(&self, index: usize, extent: [u32; 2]) -> Result<Vec<u8>> {
        let profile = self.packet(index)?.profile();
        let source = self.inner.life.ready.for_demand(&self.inner.life.ticket)?.packet(index)?;
        let mut bytes = vec![0; usize::try_from(source.len()).map_err(|_| Error::Invalid("packet size"))?];
        source.read_exact_at(0, &mut bytes)?;
        packet_at_extent(&bytes, profile, extent)
    }
}

#[cfg(test)]
mod extent_tests {
    use super::*;
    /// Minimal valid packet: terrain (1 vertex, 0 indices) with one owned
    /// texture, one model with a backreference, one point record.
    fn packet(extent: [u32; 2]) -> Vec<u8> {
        let mut b = b"BMMP2101".to_vec();
        let put = |b: &mut Vec<u8>, v: u32| b.extend(v.to_le_bytes());
        for v in [extent[0], extent[1], 1, 0, 1] {
            put(&mut b, v);
        }
        let bank = |b: &mut Vec<u8>, salt: u8| {
            let mut k = vec![salt; 28 * 1536];
            for root in VIEWPORT_ROOTS {
                for row in 0..2 {
                    k[root * 1536 + row * 16..root * 1536 + row * 16 + 16].copy_from_slice(&viewport_bytes(extent));
                }
            }
            b.extend(k);
        };
        bank(&mut b, 7);
        b.extend([1u8; 28]);
        put(&mut b, 1);
        for v in [2u32, 0, 2, 4, 4, 1, 1, 28] {
            put(&mut b, v);
        }
        b.extend(64u64.to_le_bytes());
        b.extend([9u8; 64]);
        put(&mut b, 1);
        put(&mut b, 3);
        bank(&mut b, 5);
        b.extend([2u8; 20 + 12]);
        put(&mut b, 1);
        for v in [2u32, 1, 0, 0, 0, 0, 0, 0] {
            put(&mut b, v);
        }
        put(&mut b, 1);
        b.extend([3u8; 48]);
        b
    }
    /// light1124 foliage20: like [`packet`] with model draws of the given (row stride,
    /// vertex-count word flag) and one vertex / one triangle each.
    fn models_packet(extent: [u32; 2], draws: &[(usize, u32)]) -> Vec<u8> {
        let mut b = b"BMMP2101".to_vec();
        let put = |b: &mut Vec<u8>, v: u32| b.extend(v.to_le_bytes());
        for v in [extent[0], extent[1], 1, 0, draws.len() as u32] {
            put(&mut b, v);
        }
        let bank = |b: &mut Vec<u8>, salt: u8| {
            let mut k = vec![salt; 28 * 1536];
            for root in VIEWPORT_ROOTS {
                for row in 0..2 {
                    k[root * 1536 + row * 16..root * 1536 + row * 16 + 16].copy_from_slice(&viewport_bytes(extent));
                }
            }
            b.extend(k);
        };
        bank(&mut b, 7);
        b.extend([1u8; 28]);
        put(&mut b, 0);
        for (i, (stride, flag)) in draws.iter().enumerate() {
            put(&mut b, 1 | flag);
            put(&mut b, 3);
            bank(&mut b, 5 + i as u8);
            b.extend(vec![2u8; stride + 12]);
            put(&mut b, 0);
        }
        put(&mut b, 0);
        b
    }
    /// light1124 foliage20: a window with zero stride-20 draws keeps today's format: every
    /// unflagged vertex-count word decodes to itself, the raw24/raw20 layouts are unchanged,
    /// and the walk and the 4K re-derivation of a raw24 foliage packet are as before.
    #[test]
    fn foliage20_absent_is_todays_format() {
        let mut first = None;
        for w in [1u32, 3, 4_000_000] {
            for profile in [Profile::SourceBank, Profile::SourceFoliage] {
                assert_eq!(model_draw_word(w, profile, 0, &mut first).unwrap(), (w, false));
            }
        }
        assert_eq!(first, None);
        assert_eq!(model_layout(Profile::SourceFoliage, false), layout(Profile::SourceFoliage, false));
        assert_eq!(model_layout(Profile::SourceBank, false), layout(Profile::SourceBank, false));
        assert_eq!(layout(Profile::SourceFoliage, false).0, 24);
        let p = models_packet(NATIVE_EXTENT, &[(24, 0), (24, 0)]);
        let banks = packet_banks(&p, Profile::SourceFoliage).unwrap();
        assert_eq!(banks, vec![28, 28 + 28 * 1536 + 28 + 4 + 8, 28 + 2 * (28 * 1536) + 28 + 4 + 2 * 8 + 36 + 4]);
        assert_eq!(packet_at_extent(&p, Profile::SourceFoliage, NATIVE_EXTENT).unwrap(), p);
        assert_eq!(packet_at_extent(&p, Profile::SourceFoliage, [3840, 2160]).unwrap(), models_packet([3840, 2160], &[(24, 0), (24, 0)]));
        // The pre test packet (bank profile, raw20 model) is unchanged too.
        assert_eq!(packet_banks(&packet(NATIVE_EXTENT), Profile::SourceBank).unwrap().len(), 2);
    }
    /// light1124 foliage20: flagged draws walk with 20-byte rows, keep the 4K rewrite, and
    /// take the raw20 (SourceBank) layout.
    #[test]
    fn foliage20_draws_walk_with_raw20_rows() {
        let draws = [(24, 0), (24, 0), (20, FOLIAGE20_BIT), (20, FOLIAGE20_BIT)];
        let p = models_packet(NATIVE_EXTENT, &draws);
        assert_eq!(packet_banks(&p, Profile::SourceFoliage).unwrap().len(), 5);
        assert_eq!(packet_at_extent(&p, Profile::SourceFoliage, NATIVE_EXTENT).unwrap(), p);
        assert_eq!(packet_at_extent(&p, Profile::SourceFoliage, [3840, 2160]).unwrap(), models_packet([3840, 2160], &draws));
        let mut first = None;
        let words: Vec<_> = draws.iter().enumerate().map(|(i, (_, f))| model_draw_word(7 | f, Profile::SourceFoliage, i, &mut first).unwrap()).collect();
        assert_eq!(words, vec![(7, false), (7, false), (7, true), (7, true)]);
        assert_eq!(first, Some(2));
        let (stride, topology, attributes) = model_layout(Profile::SourceFoliage, true);
        assert_eq!((stride, topology), (20, Topology::TriangleList));
        assert_eq!(attributes, layout(Profile::SourceBank, false).2);
    }
    /// light1124 foliage20: the bit is refused in the bank packet, after a gap, or with
    /// raw24 bytes; old (unflagged) walkers would refuse the flagged count word.
    #[test]
    fn foliage20_refusals() {
        let flagged = models_packet(NATIVE_EXTENT, &[(20, FOLIAGE20_BIT)]);
        assert!(packet_banks(&flagged, Profile::SourceBank).is_err());
        assert!(packet_banks(&models_packet(NATIVE_EXTENT, &[(20, FOLIAGE20_BIT), (24, 0)]), Profile::SourceFoliage).is_err());
        assert!(packet_banks(&models_packet(NATIVE_EXTENT, &[(24, FOLIAGE20_BIT)]), Profile::SourceFoliage).is_err());
        assert!(packet_banks(&models_packet(NATIVE_EXTENT, &[(20, 0)]), Profile::SourceFoliage).is_err());
        assert!(1 | FOLIAGE20_BIT > 4_000_000);
        let mut first = None;
        assert!(model_draw_word(1 | FOLIAGE20_BIT, Profile::SourceBank, 0, &mut first).is_err());
    }
    #[test]
    fn native_extent_is_byte_identity_and_4k_rewrites_only_derived_words() {
        let p = packet(NATIVE_EXTENT);
        assert_eq!(packet_banks(&p, Profile::SourceBank).unwrap().len(), 2);
        assert_eq!(packet_at_extent(&p, Profile::SourceBank, NATIVE_EXTENT).unwrap(), p);
        let uhd = packet_at_extent(&p, Profile::SourceBank, [3840, 2160]).unwrap();
        assert_eq!(uhd, packet([3840, 2160]));
        assert_eq!(packet_at_extent(&uhd, Profile::SourceBank, NATIVE_EXTENT).unwrap(), p);
        let changed = p.iter().zip(&uhd).filter(|(a, b)| a != b).count();
        assert!(changed > 0 && changed <= 8 + 2 * 2 * 2 * 16);
    }
    #[test]
    fn refuses_other_aspects_wrong_rows_and_truncation() {
        let p = packet(NATIVE_EXTENT);
        assert!(packet_at_extent(&p, Profile::SourceBank, [2560, 1600]).is_err());
        assert!(packet_at_extent(&p, Profile::SourceBank, [8192, 4608]).is_err());
        assert!(packet_at_extent(&p[..p.len() - 1], Profile::SourceBank, NATIVE_EXTENT).is_err());
        let mut q = p.clone();
        q[28 + 3 * 1536 + 8] ^= 1;
        assert!(packet_at_extent(&q, Profile::SourceBank, [3840, 2160]).is_err());
        assert_eq!(viewport_row([1920, 1080]), [1920., 1080., (1f64 / 1920.) as f32, (1f64 / 1080.) as f32]);
    }
    #[test]
    fn runtime_extent_allows_arbitrary_aspects_within_bounds_while_packet_helpers_stay_strict() {
        for ext in [
            [2560, 1600],
            [1920, 1200],
            [2560, 1369],
            [1366, 768],
            [1280, 960],
            [1920, 1080],
            [3840, 2160],
            [3040, 1440],
            [3440, 1440],
            [4096, 4096],
        ] {
            assert!(check_runtime_extent(ext).is_ok(), "expected runtime extent {ext:?} to be accepted");
        }
        for ext in [[0, 1080], [1920, 0], [5120, 1440], [5120, 2880], [4097, 1080], [1920, 4097]] {
            let err = check_runtime_extent(ext).unwrap_err().to_string();
            assert!(err.contains("1..=4096"), "expected 1..=4096 in error for {ext:?}, got: {err}");
        }
        let p = packet(NATIVE_EXTENT);
        let mut bank = vec![0u8; 28 * 1536];
        for root in VIEWPORT_ROOTS {
            for row in 0..2 {
                bank[root * 1536 + row * 16..root * 1536 + row * 16 + 16].copy_from_slice(&viewport_bytes(NATIVE_EXTENT));
            }
        }
        for ext in [[2560, 1600], [2560, 1369], [3440, 1440]] {
            assert!(check_extent(NATIVE_EXTENT, ext).is_err(), "check_extent must reject {ext:?}");
            assert!(packet_at_extent(&p, Profile::SourceBank, ext).is_err(), "packet_at_extent must reject {ext:?}");
            assert!(bank_at_extent(&mut bank, NATIVE_EXTENT, ext).is_err(), "bank_at_extent must reject {ext:?}");
        }
    }
    /// The pinned region packets (from_window_sources region-5): re-derivation at the
    /// native extent reproduces every file byte for byte, and 4K changes only
    /// the derived words.
    /// light1124 foliage20: the producer's real camp packet (parts foliage20_dump, seed
    /// 3101, rogue-encampment window 32-16, D2R_FOLIAGE20=1): the draw walk ends at the packet
    /// end with raw20 rows from the provenance `foliage20First` on, bit 31 is set on exactly
    /// those draws, every raw20 uv half is finite, an old (Bank45) parser refuses the packet,
    /// and the 1920x1080 re-derivation is the identity (4K re-derives).
    #[test]
    #[ignore = "requires the parts camp dump (D2R_F20_PACKET, D2R_F20_PROVENANCE); CPU only"]
    fn real_camp_foliage20_packet_parses() {
        let bytes = std::fs::read(std::env::var("D2R_F20_PACKET").unwrap()).unwrap();
        let prov: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("D2R_F20_PROVENANCE").unwrap()).unwrap()).unwrap();
        let want = prov["foliage20First"].as_u64().expect("provenance foliage20First") as usize;
        let u32_at = |p: usize| u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
        let banks = packet_banks(&bytes, Profile::SourceFoliage).unwrap();
        let draws = u32_at(24) as usize;
        assert_eq!(banks.len(), draws + 1);
        let words: Vec<u32> = banks[1..].iter().map(|b| u32_at(b - 8)).collect();
        assert_eq!(words.iter().position(|w| w & FOLIAGE20_BIT != 0), Some(want));
        assert!(words[want..].iter().all(|w| w & FOLIAGE20_BIT != 0));
        let mut rows = 0u64;
        for (i, w) in words.iter().enumerate().skip(want) {
            let base = banks[i + 1] + 28 * 1536;
            for v in 0..(w & !FOLIAGE20_BIT) as usize {
                for h in 0..2 {
                    let at = base + v * 20 + 16 + 2 * h;
                    let half = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
                    assert_ne!(half & 0x7c00, 0x7c00, "draw {i} vertex {v}: raw20 uv half {h} not finite");
                }
                rows += 1;
            }
        }
        assert!(packet_banks(&bytes, Profile::SourceBank).is_err());
        assert!(packet_at_extent(&bytes, Profile::SourceFoliage, NATIVE_EXTENT).unwrap() == bytes);
        packet_at_extent(&bytes, Profile::SourceFoliage, [3840, 2160]).unwrap();
        println!("camp foliage20 packet: {} bytes, {draws} model draws, foliage20First {want}, {} stride-20 draws, {rows} raw20 rows", bytes.len(), draws - want);
    }
    /// light1124 foliage20 (root 07:52 hypothesis check): per model draw of the real camp packet,
    /// the indices stay inside the draw's own vertex rows, and no triangle spans more than a
    /// fraction of the draw's own position box (a far or unbaked vertex would show as a long edge).
    #[test]
    #[ignore = "requires the parts camp dump (D2R_F20_PACKET); CPU only"]
    fn real_camp_foliage20_draw_index_ranges() {
        let bytes = std::fs::read(std::env::var("D2R_F20_PACKET").unwrap()).unwrap();
        let u32_at = |p: usize| u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap());
        let i16_at = |p: usize| i16::from_le_bytes([bytes[p], bytes[p + 1]]) as f64;
        let banks = packet_banks(&bytes, Profile::SourceFoliage).unwrap();
        let mut worst = (0.0f64, 0usize);
        for (i, &b) in banks[1..].iter().enumerate() {
            let (word, ni) = (u32_at(b - 8), u32_at(b - 4) as usize);
            let f20 = word & FOLIAGE20_BIT != 0;
            let (nv, stride) = ((word & !FOLIAGE20_BIT) as usize, if f20 { 20 } else { 24 });
            let vb = b + 28 * 1536;
            let ib = vb + nv * stride;
            let pos = |v: usize| [i16_at(vb + v * stride), i16_at(vb + v * stride + 2), i16_at(vb + v * stride + 4), i16_at(vb + v * stride + 6)];
            let idx: Vec<usize> = (0..ni).map(|k| u32_at(ib + 4 * k) as usize).collect();
            let max = idx.iter().copied().max().unwrap_or(0);
            assert!(max < nv, "draw {i} (stride {stride}): index {max} outside its {nv} vertex rows");
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            let mut ws = std::collections::BTreeSet::new();
            for v in 0..nv {
                let p = pos(v);
                ws.insert(p[3] as i64);
                for a in 0..3 {
                    lo[a] = lo[a].min(p[a]);
                    hi[a] = hi[a].max(p[a]);
                }
            }
            let diag = (0..3).map(|a| (hi[a] - lo[a]).powi(2)).sum::<f64>().sqrt().max(1.0);
            let mut long = 0.0f64;
            for t in idx.chunks(3) {
                for (x, y) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    let (p, q) = (pos(x), pos(y));
                    long = long.max((0..3).map(|a| (p[a] - q[a]).powi(2)).sum::<f64>().sqrt() / diag);
                }
            }
            if f20 && long > worst.0 {
                worst = (long, i);
            }
            if f20 || long > 0.9 {
                println!("draw {i:3} stride {stride} nv {nv:6} ni {ni:6} max index {max:6} box {lo:?}..{hi:?} w {:?} longest edge / box diagonal {long:.3}", ws.iter().take(4).collect::<Vec<_>>());
            }
        }
        println!("stride-20 worst longest edge / box diagonal {:.3} at draw {}", worst.0, worst.1);
    }
    #[test]
    #[ignore = "requires D2R_RENDERER_PACKETS (the pinned region terrain directory with draw-*/packet.bin and foliage/draw-*/packet.bin); CPU only"]
    fn pinned_packets_rederive_byte_equal() {
        let root = std::path::PathBuf::from(std::env::var("D2R_RENDERER_PACKETS").unwrap());
        let mut files = vec![];
        for (dir, profile) in [(root.clone(), Profile::SourceBank), (root.join("foliage"), Profile::SourceFoliage)] {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path().join("packet.bin");
                if e.file_name().to_string_lossy().starts_with("draw-") && p.is_file() {
                    files.push((p, profile));
                }
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(!files.is_empty());
        for (path, profile) in files {
            let bytes = std::fs::read(&path).unwrap();
            let again = packet_at_extent(&bytes, profile, NATIVE_EXTENT).unwrap();
            assert!(again == bytes, "{}", path.display());
            let uhd = packet_at_extent(&bytes, profile, [3840, 2160]).unwrap();
            let banks = packet_banks(&bytes, profile).unwrap().len();
            let changed = bytes.iter().zip(&uhd).filter(|(a, b)| a != b).count();
            println!("{} {:?} bytes={} banks={banks} sha256={:x} uhd_changed_bytes={changed}", path.display(), profile, bytes.len(), Sha256::digest(&again));
        }
    }
}

#[cfg(test)]
mod words_tests {
    /// The chunked word scan reads the same words as a flat read for every
    /// way the bytes are split into chunks, and refuses a trailing partial word.
    #[test]
    fn chunked_words_equal_the_flat_words_for_every_split() {
        let bytes: Vec<u8> = (0..40u8).map(|b| b.wrapping_mul(37).wrapping_add(11)).collect();
        let flat: Vec<u32> = bytes.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
        for first in 0..=bytes.len() {
            for second in first..=bytes.len().min(first + 9) {
                let parts = [&bytes[..first], &bytes[first..second], &[][..], &bytes[second..]];
                let mut got = vec![];
                super::words_of(parts.into_iter(), |w| got.push(w)).unwrap();
                assert_eq!(got, flat, "split at {first}, {second}");
            }
        }
        for step in 1..=5 {
            let mut got = vec![];
            super::words_of(bytes.chunks(step), |w| got.push(w)).unwrap();
            assert_eq!(got, flat, "chunks of {step}");
        }
        assert!(super::words_of([&bytes[..7]].into_iter(), |_| {}).is_err());
    }

    #[test]
    fn prep_par_renderer_gate() {
        assert_eq!(super::PREP_PAR_RENDERER_ENV, "D2R_PREP_PAR_RENDERER");
        assert!(super::prep_par_renderer_on());
    }
}

#[cfg(test)]
mod identity_tests {
    use super::{backing_identity_of, hex, texture_identity_of};
    use sha2::{Digest, Sha256};

    fn id(length: u64, parts: &[([u8; 32], u64, u64, u64)]) -> [u8; 32] {
        backing_identity_of(length, parts.iter().copied())
    }

    /// The same ranges of the same backing addresses always name the same view (two windows of one
    /// snapshot, or the same window reloaded, share); any changed field gives another identity.
    #[test]
    fn backing_identity_is_structural_and_never_shared_by_other_ranges() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let base = id(64, &[(a, 1000, 16, 64)]);
        assert_eq!(base, id(64, &[(a, 1000, 16, 64)]));
        assert_ne!(base, id(64, &[(b, 1000, 16, 64)]), "another backing address");
        assert_ne!(base, id(64, &[(a, 1001, 16, 64)]), "another backing length");
        assert_ne!(base, id(64, &[(a, 1000, 20, 64)]), "another offset");
        assert_ne!(base, id(60, &[(a, 1000, 16, 60)]), "another length");
        let split = id(64, &[(a, 1000, 16, 32), (a, 1000, 48, 32)]);
        assert_ne!(base, split, "the same bytes split over two parts are another view");
        assert_eq!(split, id(64, &[(a, 1000, 16, 32), (a, 1000, 48, 32)]));
        assert_ne!(split, id(64, &[(a, 1000, 48, 32), (a, 1000, 16, 32)]), "part order counts");
        assert_ne!(id(0, &[]), base);
    }

    #[test]
    fn texture_identity_depends_on_every_view_in_order() {
        let (x, y) = ([7u8; 32], [9u8; 32]);
        assert_eq!(texture_identity_of(&[x, y]), texture_identity_of(&[x, y]));
        assert_ne!(texture_identity_of(&[x, y]), texture_identity_of(&[y, x]));
        assert_ne!(texture_identity_of(&[x]), texture_identity_of(&[x, x]));
        assert_ne!(texture_identity_of(&[]), texture_identity_of(&[x]));
    }

    /// A resident texture (no view, or only empty views) keeps the SHA-256 of its empty payload.
    #[test]
    fn resident_payload_stays_the_empty_sha256() {
        assert_eq!(
            super::texture_payload(&[]).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(hex(Sha256::digest(b"")), super::texture_payload(&[]).unwrap());
    }
}

#[cfg(test)]
mod mesh_names_tests {
    /// The text of `fn name(` up to the next top-level `\nfn ` in this file.
    fn body<'a>(src: &'a str, start: &str) -> &'a str {
        let at = src.find(start).unwrap_or_else(|| panic!("{start}"));
        let rest = &src[at + start.len()..];
        let end = [rest.find("\nfn "), rest.find("\npub fn ")].into_iter().flatten().min().unwrap_or(rest.len());
        &rest[..end]
    }

    /// mesh (user decision 2026-12-09): no load path reads buffer bytes for identity. The mesh
    /// preparation names its views from the packet's stored keys or their backings and never calls
    /// the view content hash; the packet walk takes the stored keys from the packet and checks them
    /// against the draw count. (Structural: a `Life` needs a ready window, which a unit test lacks.)
    #[test]
    fn mesh_load_path_hashes_no_view_bytes() {
        let src = include_str!("renderer_prep.rs").replace("\r\n", "\n");
        let mesh = body(&src, "\nfn mesh(");
        assert!(!mesh.contains(".sha256()"), "mesh() must not hash view bytes");
        assert!(mesh.contains("named(mesh_name(NAME_VERTEX"));
        assert!(mesh.contains("named(mesh_name(NAME_INDEX"));
        assert!(mesh.contains("named(mesh_name(NAME_BANK"));
        assert!(mesh.contains("upload_identity()"));
        let packet = body(&src, "\nfn packet(life");
        assert!(packet.contains("source.mesh_ids()") && packet.contains(".check(count as usize)"));
        assert!(packet.contains("draw_keys(draw)"));
        let identity = body(&src, "pub fn upload_identity(");
        let identity = &identity[..identity.find("pub fn is_named").unwrap()];
        assert!(!identity.contains("sha256") && !identity.contains("Sha256"), "upload identity reads no bytes");
    }

    /// mesh: the upload names are laid out without hashing and differ by kind and key.
    #[test]
    fn mesh_names_layout() {
        use super::{NAME_BANK, NAME_INDEX, NAME_VERTEX, mesh_name};
        let n = mesh_name(NAME_INDEX, 0x0102_0304_0506_0708);
        assert_eq!(&n[..8], b"D2NAME09");
        assert_eq!(n[8], NAME_INDEX);
        assert_eq!(u32::from_le_bytes(n[12..16].try_into().unwrap()), crate::generation::window_packets::packet::MESH_IDS_REVISION);
        assert_eq!(u64::from_le_bytes(n[16..24].try_into().unwrap()), 0x0102_0304_0506_0708);
        let names = [NAME_VERTEX, NAME_INDEX, NAME_BANK].map(|k| mesh_name(k, 5));
        assert!(names[0] != names[1] && names[1] != names[2] && names[0] != names[2]);
        assert_ne!(mesh_name(NAME_VERTEX, 5), mesh_name(NAME_VERTEX, 6));
    }
}
