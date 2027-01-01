//! Map-placed original particle effects streamed with the map windows (887).
//!
//! Inputs are the original `VfxDefinitionComponent` placements of the streamed
//! assembly (`d2r_map::map_vfx`) and, per placed `.particles` file, one
//! immutable original recording bundle: the unchanged 867 CPU probe running the
//! original particle program, packaged by the unchanged 862 packager (records,
//! per-frame 308-byte source samples, original DXBC pair, PS material, atlas,
//! soft-distance, sampler and PNG texture sidecars).
//!
//! Reuse of the authored-scene particle path (875/866, product
//! `scene-composition588`):
//! * per-record bank/stream construction is the `export_ap.py` particle loop,
//!   made frame- and camera-parametric (`export_particles`); `particle_export_tests` prove it is
//!   byte-exact against every one of the 41 accepted shared_ap particle banks
//!   and streams;
//! * draw state is `recorded_particles_gpu` / `scene_particles647`: original
//!   pair through `prepare_controlled_graphics` with the `caller` caller
//!   contract, the `layout_entry` bindings, VFX76 billboard layout, original
//!   additive ONE+ONE and weighted mode3 MRT blend, then the ORIGINAL resolve09
//!   transparent resolve between the weighted and additive passes.
//!   Those product files are not in git; the needed helpers are copied
//!   VERBATIM below (marked) pending a shared module.
//!
//! Host policies (labelled, unresolved against the native engine):
//! * spawn: an instance starts at age 0 when its window becomes resident;
//!   native prewarm (`PrewarmMaxTickCount = 10`) is not applied;
//! * the probe records at most 600 frames (10 s); the placed programs never
//!   expire their particles (invLife 0) and keep scrolling UVs/rotating, so ages
//!   beyond the recording HOLD the last recorded frame (`tail_hold` counter);
//! * distance culling: none is authored (layer LODDistanceMin/Max = -1); the
//!   residency set is the streamed window set and visibility is a frustum test
//!   of the recording's effect-space bounds under the placement world;
//! * draw order: instance order, record order (weighted is order independent by
//!   construction; additive is commutative).
use crate::{need, Error, Result};
use d2r_map::map_vfx::{VfxPlacement, WindowKey};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};
fn bad(x: impl ToString) -> Error {
    Error::Invalid(format!("map_particles: {}", x.to_string()))
}
fn hash(b: &[u8]) -> String {
    crate::actor_materials::sha(b)
}
pub type M4 = [f32; 16];
pub const BANK: usize = 3072;
pub const STREAM: usize = 512;
const SAMPLE: usize = 308;

// ------------------------------------------------- export_ap f32 math ----
// Exact transliteration of the export_ap.py helpers: every Python `f()` is a
// round to f32; `dot` is sequential f32 multiply/add; cross/norm/rotation/cos/
// sin and the screen/plane basis are computed in f64 and rounded once.
fn dot4(a: &[f32], b: [f32; 4]) -> f32 {
    let mut v = a[0] * b[0];
    for k in 1..4 {
        v = v + a[k] * b[k];
    }
    v
}
pub fn mat(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|n| {
        let (i, j) = (n / 4, n % 4);
        dot4(&a[i * 4..i * 4 + 4], [b[j], b[4 + j], b[8 + j], b[12 + j]])
    })
}
pub fn ident() -> M4 {
    std::array::from_fn(|n| if n % 5 == 0 { 1. } else { 0. })
}
pub fn translate(v: [f32; 3]) -> M4 {
    let mut m = ident();
    m[12..15].copy_from_slice(&v);
    m
}
pub fn scale(v: [f32; 3]) -> M4 {
    let mut m = ident();
    m[0] = v[0];
    m[5] = v[1];
    m[10] = v[2];
    m
}
/// export_ap `inverse`: f64 Gauss-Jordan, first maximal pivot, f32 result.
pub fn inverse(a: &M4) -> Result<M4> {
    let mut q: [[f64; 8]; 4] = std::array::from_fn(|i| std::array::from_fn(|j| if j < 4 { a[i * 4 + j] as f64 } else if j - 4 == i { 1. } else { 0. }));
    for i in 0..4 {
        let mut at = i;
        for j in i + 1..4 {
            if q[j][i].abs() > q[at][i].abs() {
                at = j;
            }
        }
        q.swap(i, at);
        let v = q[i][i];
        need(v.abs() >= 1e-30, "singular source transform")?;
        for x in q[i].iter_mut() {
            *x /= v;
        }
        for j in 0..4 {
            if j != i {
                let v = q[j][i];
                let row = q[i];
                for (x, y) in q[j].iter_mut().zip(row) {
                    *x -= v * y;
                }
            }
        }
    }
    Ok(std::array::from_fn(|n| q[n / 4][4 + n % 4] as f32))
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let (a, b) = (a.map(f64::from), b.map(f64::from));
    [(a[1] * b[2] - a[2] * b[1]) as f32, (a[2] * b[0] - a[0] * b[2]) as f32, (a[0] * b[1] - a[1] * b[0]) as f32]
}
fn norm(a: [f32; 3]) -> Result<[f32; 3]> {
    let d = a.map(f64::from);
    let n = (0.0 + d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    need(n >= 1e-20, "degenerate source axis; no replacement")?;
    Ok(d.map(|x| (x / n) as f32))
}
/// camp: native PopcornFX billboarder positions (modes 2 and 3, scalar and SIMD paths; checked
/// against 336 randomized reference cases). `p` position, `a` Axis0, `s` Size
/// (Size2.x), `eye` in the same space. Returns the full-width and full-height rows of the unit quad (corners
/// ±0.5; native corner v0 = row -0.5/-0.5 at UV (0,1)). Rotation is never read by these modes.
/// * mode 2: side S = normalize((P - E) x A); corners P ± A/2 ± s S.
/// * mode 3: D = normalize(P - E), S = normalize(A x D), up = A/2 + s (D x S); corners P ± up ∓ s S.
/// * degenerate |side|² <= 1e-8: side = normalize(V x W), W = (V.x + 0.01) Z - V.z X (coordinate selector 0;
///   mode 2 V = P - E, mode 3 V = D; mode 3 D falls back to +X when P = E).
fn axial(mode: u32, p: [f32; 3], a: [f32; 3], s: f32, eye: [f32; 3]) -> Result<([f32; 3], [f32; 3])> {
    let dot = |x: [f32; 3], y: [f32; 3]| 0.0 + x[0] as f64 * y[0] as f64 + x[1] as f64 * y[1] as f64 + x[2] as f64 * y[2] as f64;
    let side = |c: [f32; 3], v: [f32; 3]| if dot(c, c) > 1e-8 { norm(c) } else { norm(cross(v, [-v[2], 0., v[0] + 0.01])) };
    let v: [f32; 3] = std::array::from_fn(|i| p[i] - eye[i]);
    match mode {
        2 => Ok((side(cross(v, a), v)?.map(|x| x * 2. * s), a)),
        3 => {
            let d = if dot(v, v) > 1e-8 { norm(v)? } else { [1., 0., 0.] };
            let sd = side(cross(a, d), d)?;
            let cap = cross(d, sd);
            Ok((sd.map(|x| x * -2. * s), std::array::from_fn(|i| (a[i] * 0.5 + s * cap[i]) * 2.)))
        }
        m => Err(bad(format!("billboarding mode {m}: no axial expansion (modes 2 and 3 only; mode 1 is viewpos; mode 4 is capsule)"))),
    }
}
/// capsule: `D2R_CAPSULE=0` skips BillboardingMode 4 capsule draws (counted as zero-area skips).
pub fn capsule_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAPSULE").map_or(true, |v| v != "0"))
}
/// Native PopcornFX mode 4 (Capsule), scalar path, compared in 36 Firewall cases. Inputs: position `p`,
/// Axis0 `a`, scalar Size `s` and `eye` in the same space. D = normalize(P - E) (+X when P = E).
/// Use the mode-3 side direction: normalize(A x D), or normalize(D x W) when degenerate.
/// side = dir * sqrt(2) * s, up = D x side.
/// Returns the (side, up) rows; the record mesh is the 6-vertex capsule template of packaging in the frame
/// [A | side | up | P]: e0/e1 = P +- A/2, vertices e0+side, e1+side, e1-side, e0-side, e0+up, e1-up.
pub fn capsule(p: [f32; 3], a: [f32; 3], s: f32, eye: [f32; 3]) -> Result<([f32; 3], [f32; 3])> {
    let dot = |x: [f32; 3], y: [f32; 3]| 0.0 + x[0] as f64 * y[0] as f64 + x[1] as f64 * y[1] as f64 + x[2] as f64 * y[2] as f64;
    let zero = |_| Error::ZeroAreaQuad("billboarding mode 4 capsule spans no plane".into());
    let v: [f32; 3] = std::array::from_fn(|i| p[i] - eye[i]);
    let d = if dot(v, v) > 1e-8 { norm(v).map_err(zero)? } else { [1., 0., 0.] };
    let c = cross(a, d);
    let sd = if dot(c, c) > 1e-8 { norm(c) } else { norm(cross(d, [-d[2], 0., d[0] + 0.01])) }.map_err(zero)?;
    let k = std::f32::consts::SQRT_2 * s;
    let side = sd.map(|x| x * k);
    Ok((side, cross(d, side)))
}
/// camp: the native fast sin/cos of the mode-1 billboarder (scalar and SIMD twin, same arithmetic per
/// lane): t = x/2π (f32 0x3e22f983), a = ±(2|frac t| - 1) with the sign of t,
/// y = -4a(1 - |a|), out = y + 0.224008173 (y|y| - y) (f32 0x3e656266); cos is the same from t + 0.25. All in
/// f32 as the original; up to 9e-4 off the exact functions. cvttps2dq outside i32 range gives i32::MIN.
fn sincos(x: f32) -> (f32, f32) {
    let trunc = |t: f32| if t.is_finite() && t > -2147483648.0 && t < 2147483648.0 { t.trunc() } else { -2147483648.0 };
    let wave = |t: f32| {
        let sign = t.to_bits() & 0x8000_0000;
        let a = f32::from_bits((t - trunc(t)).to_bits() ^ sign);
        let a = f32::from_bits(((a + a) + -1.0f32).to_bits() ^ sign);
        let y = a * -4.0;
        let y = y - a.abs() * y;
        (y.abs() * y - y) * 0.224_008_17 + y
    };
    let t = x * 0.159_154_94;
    (wave(t), wave(t + 0.25))
}
/// camp: native billboarder mode 1 (ViewposAligned; scalar and SIMD paths with and without rotation;
/// 4e-7 against the reference with the native sin/cos). `p` position, `half` = (Size, Size) or (Size2.x, Size2.y), `angle` the Rotation input (0 without
/// one: the native sin/cos gives exactly (0, 1) there), `eye` in the same space. D = normalize(E - P),
/// R = normalize((0, 1, 0.01 D.y) x D), U = D x R; R' = cos R + sin U, U' = cos U - sin R; corners
/// v0 = P - U' - R' .. v2 = P + U' + R'. Returns the full-width and full-height rows of the unit quad (corners
/// ±0.5, same convention as [`axial`]). Axis0 is not read. E = P has no native fallback (NaN corners).
fn viewpos(p: [f32; 3], half: [f32; 2], angle: f32, eye: [f32; 3]) -> Result<([f32; 3], [f32; 3])> {
    let d = norm(std::array::from_fn(|i| eye[i] - p[i])).map_err(|_| Error::ZeroAreaQuad("billboarding mode 1: eye at the particle (native corners are NaN)".into()))?;
    let r = norm(cross([0., 1., 0.01 * d[1]], d))?;
    let u = cross(d, r);
    let (s, c) = sincos(angle);
    let r2: [f32; 3] = std::array::from_fn(|i| r[i] * c + u[i] * s);
    let u2: [f32; 3] = std::array::from_fn(|i| u[i] * c - r[i] * s);
    Ok((r2.map(|x| x * 2. * half[0]), u2.map(|x| x * 2. * half[1])))
}
fn rotation(q: [f32; 4]) -> M4 {
    let [x, y, z, w] = q.map(f64::from);
    [1. - 2. * (y * y + z * z), 2. * (x * y + w * z), 2. * (x * z - w * y), 0., 2. * (x * y - w * z), 1. - 2. * (x * x + z * z), 2. * (y * z + w * x), 0., 2. * (x * z + w * y), 2. * (y * z - w * x), 1. - 2. * (x * x + y * y), 0., 0., 0., 0., 1.].map(|v| v as f32)
}
fn floats<const N: usize>(b: &[u8], at: usize) -> Result<[f32; N]> {
    let s = b.get(at..at + 4 * N).ok_or_else(|| bad("float range"))?;
    Ok(std::array::from_fn(|i| f32::from_le_bytes(s[i * 4..i * 4 + 4].try_into().unwrap())))
}
/// PS CB10 row 53 for t38 containing absolute linear eye depth.
fn set_absolute_soft_depth(ps_cb10: &mut [u8]) {
    put(ps_cb10, 53 * 16, &[1., 1., 0.]);
}

fn put(b: &mut [u8], at: usize, v: &[f32]) {
    for (i, x) in v.iter().enumerate() {
        b[at + i * 4..at + i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
}
fn word(cb: &mut [u8], index: usize, v: u32) {
    cb[512 + 4 * index..516 + 4 * index].copy_from_slice(&v.to_le_bytes());
}
fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(at..at + 4).ok_or_else(|| bad("u32 range"))?.try_into().unwrap()))
}

// ------------------------------------------------------ original records ----
/// One original recorded draw record (bundle folder), immutable and shared.
pub struct ParticleRecord {
    pub part: u32,
    pub additive: bool,
    pub folder: PathBuf,
    pub frames: usize,
    /// Effective original DXBC (billboard-source.d12 when present, else mesh-preview).
    pub container: PathBuf,
    pub vs: (usize, usize, String),
    pub ps: (usize, usize, String),
    pub material: [u8; 112],
    pub physical: u32,
    /// Recorded per-frame data (immutable, shared).
    pub store: Arc<ParticleFrameStore>,
    pub files: BTreeMap<String, Arc<[u8]>>,
    /// loadperf direct PVM: inline bytes of `container` (VS/PS DXBC container) so `particle_gpu::shader_source`
    /// reads directly from memory without any disk `.pack` or `.d12` file. `None` for legacy disk records.
    pub container_bytes: Option<Arc<[u8]>>,
}
/// Source mode-5 half-extents (two float32 values per frame).
pub const PLANE5_SIZE2D: &str = "source-plane5-size2d.d12";
/// Per-frame sidecars: (file name, header bytes, bytes per frame).
pub const PER_FRAME: [(&str, usize, usize); 6] = [("atlas.d12", 32, 36), ("screen-aligned.d12", 12, 4), ("source-plane5.d12", 12, 28), ("vertex-displacement.d12", 12, 20), ("axis-camera.d12", 12, 12), (PLANE5_SIZE2D, 12, 8)];
/// Immutable recorded per-frame store in the packaged byte layout (headers
/// stripped), shared by every instance of the effect. Live frames past the
/// recording live in the per-instance rings of `live_particles` (bounded state).
/// particle_frame_store: the store borrows the record's file bytes (`ParticleRecord::files`, same `Arc`) at the
/// body offset instead of holding a second copy; nothing writes the store after `ParticleRecord::load`.
#[derive(Default)]
pub struct ParticleFrameStore {
    frames: usize,
    /// mesh-preview.d12 bytes and the offset of the first 308-byte sample.
    samples: Option<(Arc<[u8]>, usize)>,
    /// Per-frame sidecar file bytes and their header length.
    sidecars: BTreeMap<String, (Arc<[u8]>, usize)>,
    /// start: sample bodies released after load ([`ParticleRecord::release_samples`]): read back from
    /// the record's mesh-preview.d12 on the first [`ParticleFrameStore::frame`] (the prepared entry is immutable).
    lazy: Option<LazySamples>,
    /// The first enabled frame, when the pack read that left the bodies unread found it
    /// ([`pack::Head::first_enabled`]).
    first_enabled: Option<usize>,
}
/// start: where released sample bodies are read back from, once.
pub struct LazySamples {
    path: PathBuf,
    at: usize,
    cell: std::sync::OnceLock<std::result::Result<Arc<[u8]>, String>>,
}
impl LazySamples {
    fn get(&self, frames: usize) -> Result<&[u8]> {
        let r = self.cell.get_or_init(|| {
            let b = pack::read_file(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?; // In-entry packs
            if b.len() != self.at + SAMPLE * frames || b.get(..8) != Some(&b"D2ICE001"[..]) {
                return Err(format!("{}: recorded frame layout changed since load", self.path.display()));
            }
            Ok(Arc::from(b))
        });
        r.as_deref().map_err(|e| bad(format!("released recorded samples: {e}")))
    }
    /// Read back already (tests, census).
    pub fn loaded(&self) -> bool {
        self.cell.get().is_some()
    }
}
/// Refcounted sidecar bytes so cloning a [`ParticleFrame`] shares its payload.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SharedBytes(Arc<[u8]>);
impl SharedBytes {
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}
impl std::ops::Deref for SharedBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl std::borrow::Borrow<[u8]> for SharedBytes {
    fn borrow(&self) -> &[u8] {
        &self.0
    }
}
impl From<Arc<[u8]>> for SharedBytes {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self(bytes)
    }
}
impl From<Vec<u8>> for SharedBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Arc::from(bytes))
    }
}
impl From<&[u8]> for SharedBytes {
    fn from(bytes: &[u8]) -> Self {
        Self(Arc::from(bytes))
    }
}
impl From<Box<[u8]>> for SharedBytes {
    fn from(bytes: Box<[u8]>) -> Self {
        Self(Arc::from(bytes))
    }
}
impl<const N: usize> From<[u8; N]> for SharedBytes {
    fn from(bytes: [u8; N]) -> Self {
        Self(Arc::from(bytes))
    }
}
impl FromIterator<u8> for SharedBytes {
    fn from_iter<T: IntoIterator<Item = u8>>(iter: T) -> Self {
        Self(Arc::from_iter(iter))
    }
}
impl PartialEq<[u8]> for SharedBytes {
    fn eq(&self, other: &[u8]) -> bool {
        &*self.0 == other
    }
}
impl PartialEq<&[u8]> for SharedBytes {
    fn eq(&self, other: &&[u8]) -> bool {
        &*self.0 == *other
    }
}
impl PartialEq<Vec<u8>> for SharedBytes {
    fn eq(&self, other: &Vec<u8>) -> bool {
        &*self.0 == other.as_slice()
    }
}
impl<const N: usize> PartialEq<[u8; N]> for SharedBytes {
    fn eq(&self, other: &[u8; N]) -> bool {
        &*self.0 == other.as_slice()
    }
}
pub struct SharedBytesIter {
    bytes: Arc<[u8]>,
    index: usize,
    end: usize,
}
impl Iterator for SharedBytesIter {
    type Item = u8;
    fn next(&mut self) -> Option<u8> {
        if self.index < self.end {
            let b = self.bytes[self.index];
            self.index += 1;
            Some(b)
        } else {
            None
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.end - self.index;
        (rem, Some(rem))
    }
}
impl DoubleEndedIterator for SharedBytesIter {
    fn next_back(&mut self) -> Option<u8> {
        if self.index < self.end {
            self.end -= 1;
            Some(self.bytes[self.end])
        } else {
            None
        }
    }
}
impl ExactSizeIterator for SharedBytesIter {}
impl std::iter::FusedIterator for SharedBytesIter {}
impl IntoIterator for SharedBytes {
    type Item = u8;
    type IntoIter = SharedBytesIter;
    fn into_iter(self) -> Self::IntoIter {
        let end = self.0.len();
        SharedBytesIter { bytes: self.0, index: 0, end }
    }
}
impl<'a> IntoIterator for &'a SharedBytes {
    type Item = &'a u8;
    type IntoIter = std::slice::Iter<'a, u8>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
/// One frame of a record, copied out of the store (or produced live).
#[derive(Clone, Debug)]
pub struct ParticleFrame {
    pub sample: [u8; SAMPLE],
    pub side: BTreeMap<&'static str, SharedBytes>,
}
/// Owned sidecar payloads as the shared payloads a [`ParticleFrame`] holds.
pub(crate) fn shared_side(side: impl IntoIterator<Item = (&'static str, Vec<u8>)>) -> BTreeMap<&'static str, SharedBytes> {
    side.into_iter().map(|(name, bytes)| (name, SharedBytes::from(bytes))).collect()
}
impl ParticleFrameStore {
    pub fn frames(&self) -> usize {
        self.frames
    }
    pub fn frame(&self, f: usize) -> Result<ParticleFrame> {
        need(f < self.frames(), "frame not yet available")?;
        let (s, at): (&[u8], usize) = match (&self.samples, &self.lazy) {
            (Some((s, at)), _) => (s, *at),
            (None, Some(l)) => (l.get(self.frames)?, l.at),
            (None, None) => return Err(bad("frame not yet available")),
        };
        let sample: [u8; SAMPLE] = s[at + f * SAMPLE..at + (f + 1) * SAMPLE].try_into().unwrap();
        let mut side = BTreeMap::new();
        for (name, _, stride) in PER_FRAME {
            if let Some((b, header)) = self.sidecars.get(name) {
                side.insert(name, SharedBytes::from(b[*header..].get(f * stride..(f + 1) * stride).ok_or_else(|| bad("sidecar frame"))?));
            }
        }
        Ok(ParticleFrame { sample, side })
    }
    pub fn sidecar_names(&self) -> Vec<String> {
        self.sidecars.keys().cloned().collect()
    }
    /// start: the released sample bodies, when they were released.
    pub fn released(&self) -> Option<&LazySamples> {
        self.lazy.as_ref()
    }
}
fn blob(b: &[u8], at: &mut usize) -> Result<(usize, usize, String)> {
    let n = u32_at(b, *at)? as usize;
    need(n > 0 && n <= 1024 * 1024, "original shader size")?;
    let off = *at + 4;
    let s = b.get(off..off + n).ok_or_else(|| bad("shader extent"))?;
    need(&s[..4] == b"DXBC", "original program is not DXBC")?;
    *at = off + n;
    Ok((off, n, hash(s)))
}
impl ParticleRecord {
    /// export_b `particles` record parse (D2ICE001 + optional D2NVB101).
    pub fn load(part: u32, additive: bool, folder: &Path) -> Result<Self> {
        Self::load_in(&pack::Disk::plain(), part, additive, folder)
    }
    /// start: [`ParticleRecord::load`] reading through `fs` (the files, or the bundle's pack).
    pub fn load_in(fs: &dyn pack::Files, part: u32, additive: bool, folder: &Path) -> Result<Self> {
        let p = folder.join("mesh-preview.d12");
        // particle_frame_store: every file of the folder is read once into `files`; mesh-preview.d12 is one of them.
        // start: through `fs` (the files, or the bundle's pack).
        // A source that left the sample bodies unread hands the head and the whole length.
        let head = fs.head(&p);
        let mut files = BTreeMap::new();
        for name in fs.list(folder)? {
            if head.is_some() && name == "mesh-preview.d12" {
                continue;
            }
            let bytes = fs.read(&folder.join(&name))?;
            files.insert(name, bytes);
        }
        let (b, whole): (Arc<[u8]>, usize) = match (&head, files.get("mesh-preview.d12")) {
            (Some(h), _) => (h.head.clone(), h.whole as usize),
            (None, Some(b)) => (b.clone(), b.len()),
            (None, None) => {
                let b = fs.read(&p)?;
                let n = b.len();
                (b, n)
            }
        };
        need(b.len() > 16 && &b[..8] == b"D2ICE001", "recorded particle signature")?;
        let frames = u32_at(&b, 8)? as usize;
        let fps = f32::from_le_bytes(b[12..16].try_into().unwrap());
        let mut at = 16;
        let mut vs = blob(&b, &mut at)?;
        let mut ps = blob(&b, &mut at)?;
        let material: [u8; 112] = b.get(at..at + 112).ok_or_else(|| bad("material"))?.try_into().unwrap();
        at += 112;
        let physical = u32_at(&b, at)?;
        at += 4;
        need(fps == 60. && frames > 0 && whole == at + SAMPLE * frames, "recorded frame layout")?;
        let mut store = if head.is_some() {
            // The state `release_samples` leaves (prefix kept, bodies read back on first use)
            need(b.len() == at, "recorded head extent")?;
            files.insert("mesh-preview.d12".to_owned(), b.clone());
            RELEASED.fetch_add((whole - at) as u64, std::sync::atomic::Ordering::Relaxed);
            let first_enabled = head.as_ref().and_then(|h| h.first_enabled).filter(|f| *f < frames);
            ParticleFrameStore { frames, samples: None, sidecars: BTreeMap::new(), lazy: Some(LazySamples { path: p.clone(), at, cell: std::sync::OnceLock::new() }), first_enabled }
        } else {
            ParticleFrameStore { frames, samples: Some((b.clone(), at)), sidecars: BTreeMap::new(), lazy: None, first_enabled: None }
        };
        let mut container = p.clone();
        if let Some(side) = files.get("billboard-source.d12") {
            need(&side[..8] == b"D2NVB101" && u32_at(side, 8)? as usize == frames, "source billboard layout")?;
            let mut at = 12;
            vs = blob(side, &mut at)?;
            ps = blob(side, &mut at)?;
            container = folder.join("billboard-source.d12");
        }
        // The original ribbon pair of a ribbon record (ribbon-source.d12; D2R_RIBBON_NODES=0 off).
        if let Some(([v, p], name)) = enchant::ribbon_pair(&files, frames)? {
            (vs, ps) = (v, p);
            container = folder.join(name); // ribbon-deform-source.d12 for a CorrectDeformation ribbon (D2R_RIBBON_DEFORM=0 off)
        }
        for (name, header, stride) in PER_FRAME {
            if let Some(d) = files.get(name) {
                need(d.len() == header + stride * frames, "per-frame sidecar layout")?;
                store.sidecars.insert(name.to_owned(), (d.clone(), header));
            }
        }
        Ok(Self { part, additive, folder: folder.to_owned(), frames, container, vs, ps, material, physical, store: Arc::new(store), files, container_bytes: None })
    }
    /// start (bank_template census): drops the recorded sample bodies (mesh-preview.d12 after the
    /// shaders, material and physical word; ~94% of a cast or buff record) once the effect is loaded.
    /// `files["mesh-preview.d12"]` keeps that prefix; [`ParticleFrameStore::frame`] reads the bodies back
    /// from the file on first use (same bytes: prepared entries are immutable). Cast and buff draws
    /// carry their own live frames (`ParticleDraw::data`), so they never read them. False (nothing done)
    /// when the store is shared or holds no bodies.
    pub fn release_samples(&mut self) -> bool {
        let Some(store) = Arc::get_mut(&mut self.store) else { return false };
        let Some((b, at)) = store.samples.take() else { return false };
        RELEASED.fetch_add((b.len() - at) as u64, std::sync::atomic::Ordering::Relaxed);
        drop(b);
        let path = self.folder.join("mesh-preview.d12");
        if let Some(b) = self.files.get_mut("mesh-preview.d12") {
            *b = Arc::from(&b[..at]);
        }
        store.lazy = Some(LazySamples { path, at, cell: std::sync::OnceLock::new() });
        true
    }
    /// The first enabled recorded frame. loadperf: a record whose pack read went as far as that frame
    /// knows it without reading its released bodies back.
    pub fn first_enabled(&self) -> Option<usize> {
        self.store.first_enabled.or_else(|| (0..self.frames).find(|f| self.enabled(*f)))
    }
    /// Recorded frames.
    pub fn available(&self) -> usize {
        self.store.frames()
    }
    pub fn enabled(&self, frame: usize) -> bool {
        self.store.frame(frame).map(|f| u32::from_le_bytes(f.sample[304..308].try_into().unwrap()) != 0).unwrap_or(false)
    }
    pub fn billboard(&self) -> bool {
        self.files.contains_key("billboard-source.d12") || self.files.contains_key("atlas.d12") || enchant::node_record(self)
    }
    pub fn soft_distance(&self) -> Option<f32> {
        soft_depth_values(self.files.get("source-soft11.d12")?).map(|(distance, _)| distance)
    }
}

/// export_ap particle loop body for one record at `frame` (the accepted
/// exporter hard-codes frame 114), effect world `world` and the current
/// camera `view`/`projection` (row-major, export convention). Returns the
/// 3072-byte CB page bank and the 512-byte raw stream.
pub fn export_particles(rec: &ParticleRecord, frame: usize, world: &M4, view: &M4, projection: &M4) -> Result<(Box<[u8; BANK]>, Box<[u8; STREAM]>)> {
    export_frame(rec, &rec.store.frame(frame)?, world, view, projection)
}
/// `export_particles` for an explicit frame (recorded, or a live per-instance frame).
pub fn export_frame(rec: &ParticleRecord, fr: &ParticleFrame, world: &M4, view: &M4, projection: &M4) -> Result<(Box<[u8; BANK]>, Box<[u8; STREAM]>)> {
    export_frame_at(rec, fr, world, view, projection, [WIDTH, HEIGHT])
}
/// 923: `export_particles` at an output extent.
pub fn export_at(rec: &ParticleRecord, frame: usize, world: &M4, view: &M4, projection: &M4, extent: [u32; 2]) -> Result<(Box<[u8; BANK]>, Box<[u8; STREAM]>)> {
    export_frame_at(rec, &rec.store.frame(frame)?, world, view, projection, extent)
}
/// 923: `export_frame` at an output extent. The only resolution-dependent
/// word is the soft-particle b3 row (bank+2560) `[0, 0, 1/w, 1/h]`: the
/// SourceBank camera-row reciprocal (export_ap `f(1/1920), f(1/1080)`,
/// f64 reciprocal rounded to f32) of the current target extent.
/// camp: the record's billboarding mode from `billboard-mode.d12` (D2BMOD01, u32), None without it.
fn record_mode(f: &BTreeMap<String, Arc<[u8]>>) -> Result<Option<u32>> {
    f.get("billboard-mode.d12")
        .map(|m| {
            need(m.len() == 12 && &m[..8] == b"D2BMOD01", "billboard-mode sidecar")?;
            Ok(u32::from_le_bytes(m[8..12].try_into().unwrap()))
        })
        .transpose()
}
pub fn export_frame_at(rec: &ParticleRecord, fr: &ParticleFrame, world: &M4, view: &M4, projection: &M4, extent: [u32; 2]) -> Result<(Box<[u8; BANK]>, Box<[u8; STREAM]>)> {
    export_camera(rec, fr, &mut ExportCamera::new(world, view, projection), extent)
}

/// Constant for every record drawn from one placement in the current view.
struct ExportCamera {
    model_view: M4,
    flipped_projection: M4,
    inverse_model_view: Option<M4>,
}

impl ExportCamera {
    fn new(world: &M4, view: &M4, projection: &M4) -> Self {
        Self { model_view: mat(world, view), flipped_projection: mat(&scale([1., 1., -1.]), projection), inverse_model_view: None }
    }

    // Only camera-aligned records require an invertible placement.
    fn inverse(&mut self) -> Result<M4> {
        if let Some(m) = self.inverse_model_view {
            return Ok(m);
        }
        let m = inverse(&self.model_view)?;
        self.inverse_model_view = Some(m);
        Ok(m)
    }
}

fn export_camera(rec: &ParticleRecord, fr: &ParticleFrame, camera: &mut ExportCamera, extent: [u32; 2]) -> Result<(Box<[u8; BANK]>, Box<[u8; STREAM]>)> {
    let mut cb = Box::new([0u8; BANK]);
    let mut stream = Box::new([0u8; STREAM]);
    export_camera_into(rec, fr, camera, extent, &mut cb, &mut stream)?;
    Ok((cb, stream))
}

/// Both the source distance and its shader constant must be positive and representable.
pub(crate) fn soft_depth_reciprocal(distance: f32) -> Option<f32> {
    if !distance.is_finite() || distance <= 0.0 {
        return None;
    }
    let inverse = (1.0f64 / distance as f64) as f32;
    (inverse.is_finite() && inverse > 0.0).then_some(inverse)
}

fn soft_depth_values(sidecar: &[u8]) -> Option<(f32, f32)> {
    let distance = f32::from_le_bytes(sidecar.strip_prefix(b"D2SOFT11")?.try_into().ok()?);
    Some((distance, soft_depth_reciprocal(distance)?))
}

/// Writes soft-particle depth-fade constants from `source-soft11.d12`:
/// PS CB4[5].y (`1 / SoftnessDistance`), PS CB3[0].zw (viewport reciprocals) and PS CB10[53].
fn write_soft_depth(f: &BTreeMap<String, Arc<[u8]>>, extent: [u32; 2], cb: &mut [u8]) -> Result<()> {
    if let Some(s) = f.get("source-soft11.d12") {
        let (_, inverse) = soft_depth_values(s).ok_or_else(|| bad("invalid soft-particle distance sidecar"))?;
        put(cb, 1280 + 84, &[inverse]);
        put(cb, 2560, &[0., 0., (1.0f64 / extent[0] as f64) as f32, (1.0f64 / extent[1] as f64) as f32]);
        set_absolute_soft_depth(&mut cb[1536..]);
    }
    Ok(())
}

/// Write the exact `export_camera` bytes into caller-owned slab buffers (zero heap allocation).
fn export_camera_into(rec: &ParticleRecord, fr: &ParticleFrame, camera: &mut ExportCamera, extent: [u32; 2], cb: &mut [u8; BANK], stream: &mut [u8; STREAM]) -> Result<()> {
    need(extent[0] != 0 && extent[1] != 0, "particle target extent")?;
    let mv = camera.model_view;
    let sample = &fr.sample[..];
    let pos: [f32; 4] = floats(sample, 0)?;
    let sc: [f32; 4] = floats(sample, 16)?;
    let q: [f32; 4] = floats(sample, 32)?;
    stream.fill(0);
    stream[..256].copy_from_slice(&sample[48..304]);
    cb.fill(0);
    cb[1280..1392].copy_from_slice(&rec.material);
    word(&mut cb[..], 3, rec.physical);
    for (index, v) in [(36, 5), (37, 6), (38, 7), (39, 8), (54, 144), (55, 148), (60, 168), (66, 4), (67, 160), (68, 156), (69, 152), (70, 0), (73, 176), (40, 12), (41, 13), (56, 240), (57, 244), (58, 248), (59, 14)] {
        word(&mut cb[..], index, v);
    }
    let f = &rec.files;
    // A segment of the original ribbon strip (2-point SoA stream, effect-space vertices). A frame
    // without node data (recorded frames) draws the former segment quad with the same pair (one point, below).
    if let Some(nodes) = fr.side.get(enchant::NODES).filter(|_| enchant::node_record(rec)) {
        enchant::export_nodes(nodes, &mut cb[..], &mut stream[..])?;
        atlasribbon::export(rec, fr, &mut cb[..], &mut stream[..]); // Atlas words 16..19 / 65 and the TextureIDs (SoA place 164 x 2)
        write_soft_depth(f, extent, &mut cb[..])?;
        put(&mut cb[..], 1024, &[1.]);
        let flip = scale([1., 1., -1.]);
        put(&mut cb[..], 80, &mat(&mv, &flip));
        put(&mut cb[..], 208, &camera.flipped_projection);
        return Ok(());
    }
    if let Some(d) = fr.side.get("vertex-displacement.d12") {
        stream[272..292].copy_from_slice(d);
        word(&mut cb[..], 71, 17);
        word(&mut cb[..], 72, 288);
    }
    // Native standardMesh material words (ice_source_preview.h) for Default-mesh adapter records.
    if f.contains_key(default_mesh::SIDECAR) {
        for (index, v) in default_mesh::WORDS {
            word(&mut cb[..], index, v);
        }
    }
    write_soft_depth(f, extent, &mut cb[..])?;
    if let Some(a) = f.get("atlas.d12") {
        let ap: [u32; 5] = std::array::from_fn(|i| u32::from_le_bytes(a[12 + i * 4..16 + i * 4].try_into().unwrap()));
        for (index, v) in [(16, ap[2]), (17, ap[3]), (18, ap[0]), (19, ap[1]), (29, ap[4]), (31, 1), (32, 1), (65, 256)] {
            word(&mut cb[..], index, v);
        }
        stream[256..260].copy_from_slice(&fr.side.get("atlas.d12").ok_or_else(|| bad("atlas frame"))?[32..36]);
    }
    if let Some(l) = f.get("source-lit.d12") {
        // 887c lit material words:
        // cb4[5].z = NormalWrap.WrapFactor; cb4[5].w = 3.
        need(l.len() == 24 && &l[..8] == b"D2LIT001", "source-lit sidecar")?;
        cb[1280 + 88..1280 + 96].copy_from_slice(&l[8..16]);
    }
    let billboard = f.contains_key("billboard-source.d12") || enchant::node_record(rec);
    if billboard {
        word(&mut cb[..], 30, 0);
        word(&mut cb[..], 31, 1);
        word(&mut cb[..], 32, 1);
    }
    put(&mut cb[..], 1024, &[1.]);
    let tr: M4 = if let Some(p) = fr.side.get("source-plane5.d12") {
        let a: [f32; 7] = floats(p, 0)?;
        let zero = |_| Error::ZeroAreaQuad("source-plane5 axes span no plane".into());
        // The verified zero-Axis0 plane (light_cast_2 layer 7 flash draws; D2R_FLARE_PLANE=0 off).
        let (mut rr, mut up) = match flare::zero_axis([a[0], a[1], a[2]], [a[3], a[4], a[5]]) {
            Some(b) => b,
            None => {
                let rr = norm(cross([a[0], a[1], a[2]], [a[3], a[4], a[5]])).map_err(zero)?;
                (rr, cross([a[3], a[4], a[5]], rr))
            }
        };
        let c = (a[6] as f64).cos() as f32;
        let s = (a[6] as f64).sin() as f32;
        let rr0 = rr;
        rr = std::array::from_fn(|i| (rr[i] as f64 * c as f64 - up[i] as f64 * s as f64) as f32);
        up = std::array::from_fn(|i| (up[i] as f64 * c as f64 + rr0[i] as f64 * s as f64) as f32);
        let nn = norm(cross(rr, up)).map_err(zero)?;
        // The source 2D sizes are half-extents, applied after rotating the two
        // plane axes. The original up axis already carries Axis1's magnitude.
        let [width, height] = match fr.side.get(PLANE5_SIZE2D) {
            Some(bytes) => floats::<2>(bytes, 0)?.map(|half_extent| 2. * half_extent),
            None => [sc[0]; 2],
        };
        [rr[0] * width, rr[1] * width, rr[2] * width, 0., up[0] * height, up[1] * height, up[2] * height, 0., nn[0], nn[1], nn[2], 0., pos[0], pos[1], pos[2], 1.]
    } else if let (Some(sa), Some(1)) = (fr.side.get("screen-aligned.d12"), record_mode(f)?) {
        // camp: original billboarder mode 1 (ViewposAligned) from the CURRENT eye; the record's
        // screen-aligned.d12 carries the Rotation input. Records without billboard-mode.d12 are mode 0.
        let inv = camera.inverse()?;
        let (rr, up) = viewpos([pos[0], pos[1], pos[2]], [sc[0] * 0.5, sc[1] * 0.5], floats::<1>(sa, 0)?[0], [inv[12], inv[13], inv[14]])?;
        let nn = norm(cross(rr, up)).map_err(|_| Error::ZeroAreaQuad("billboarding mode 1 quad spans no plane".into()))?;
        [rr[0], rr[1], rr[2], 0., up[0], up[1], up[2], 0., nn[0], nn[1], nn[2], 0., pos[0], pos[1], pos[2], 1.]
    } else if let Some(sa) = fr.side.get("screen-aligned.d12") {
        let inv = camera.inverse()?;
        let mut rr = norm([inv[0], inv[1], inv[2]])?;
        let mut up = norm([inv[4], inv[5], inv[6]])?;
        let angle = floats::<1>(sa, 0)?[0];
        let c = (angle as f64).cos() as f32;
        let s = (angle as f64).sin() as f32;
        let old = rr;
        rr = std::array::from_fn(|i| (rr[i] as f64 * c as f64 + up[i] as f64 * s as f64) as f32);
        up = std::array::from_fn(|i| (up[i] as f64 * c as f64 - old[i] as f64 * s as f64) as f32);
        let nn = norm(cross(rr, up))?;
        let basis = [rr[0], rr[1], rr[2], 0., up[0], up[1], up[2], 0., nn[0], nn[1], nn[2], 0., 0., 0., 0., 1.];
        mat(&mat(&scale([sc[0], sc[1], sc[2]]), &basis), &translate([pos[0], pos[1], pos[2]]))
    } else if let Some(ax) = fr.side.get("axis-camera.d12") {
        // camp: original billboarder modes 2/3 from the CURRENT eye (replaces the sample's quaternion,
        // which live_particles bakes toward a fixed inspection camera). Mode from the record's billboard-mode.d12;
        // records without it are the restore_birth Default_Billboard pair, mode 2 by construction.
        let mode = record_mode(f)?.unwrap_or(2);
        let inv = camera.inverse()?;
        if mode == 4 {
            // capsule: rows [Axis0 | side | up | P] over packaging's 6-vertex capsule template.
            if !capsule_on() || enchant::sparks_off(rec) {
                return Err(Error::ZeroAreaQuad("BillboardingMode 4 capsule off (D2R_CAPSULE=0)".into()));
            }
            let a: [f32; 3] = floats(ax, 0)?;
            let (sd, up) = capsule([pos[0], pos[1], pos[2]], a, sc[0] * 0.5, [inv[12], inv[13], inv[14]])?;
            // A pure capsule draw has no quad before its six vertices: quad count 0, so all six read
            // node 0 (accepted count binding; D2R_CAPSULE_COUNT=0 = former 1).
            word(&mut cb[..], 32, enchant::capsule_quad_count());
            [a[0], a[1], a[2], 0., sd[0], sd[1], sd[2], 0., up[0], up[1], up[2], 0., pos[0], pos[1], pos[2], 1.]
        } else {
            let (rr, up) = axial(mode, [pos[0], pos[1], pos[2]], floats(ax, 0)?, sc[0] * 0.5, [inv[12], inv[13], inv[14]])?;
            let nn = norm(cross(rr, up)).map_err(|_| Error::ZeroAreaQuad(format!("billboarding mode {mode} quad spans no plane")))?;
            [rr[0], rr[1], rr[2], 0., up[0], up[1], up[2], 0., nn[0], nn[1], nn[2], 0., pos[0], pos[1], pos[2], 1.]
        }
    } else {
        mat(&mat(&scale([sc[0], sc[1], sc[2]]), &rotation(q)), &translate([pos[0], pos[1], pos[2]]))
    };
    put(&mut stream[..], 0, &tr);
    let current = if billboard || f.contains_key("atlas.d12") { mat(&tr, &mv) } else { mv };
    let flip = scale([1., 1., -1.]);
    put(&mut cb[..], 80, &mat(&current, &flip));
    put(&mut cb[..], 208, &camera.flipped_projection);
    Ok(())
}

// ------------------------------------------------------- effect bundles ----
/// loadperf direct PVM: how one direct CASC `.texture` slot should be uploaded to the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectTexMode {
    /// Standard cast particle texture: first mip <= 1024, all stored mips uploaded as BCn UNORM
    /// (preserves accepted linear particle brightness while avoiding CPU BCn decode and RGBA8 bloat).
    ParticleUnorm1024,
    /// Energy Shield orb (`stored_levels_program`): first mip <= 1024, all stored mips,
    /// source tag 62 viewed as sRGB when `default_mesh::orb_on()` is on.
    EnergyShieldSrgb1024,
    /// Native material texture (mote mask, wraith wing noise, lit prison debris mesh): mip 0,
    /// full mip chain, exact `source_view_format()`.
    NativeSourceView,
}

/// loadperf direct PVM: per-template-record metadata (1 template per active `(layer, renderer, mesh_group)`).
#[derive(Clone, Debug)]
pub struct DirectTemplate {
    pub convert: live_particles::ConversionConfig,
    pub ribbon: Option<u32>,
    /// True when `featureSetPath` is `Diablo_Default_Mesh.pkma` and the Default-mesh adapter did not bind it.
    pub beta_default_mesh: bool,
    /// Direct CASC `.texture` upload mode for each of the 10 texture slots.
    pub tex_modes: [DirectTexMode; 10],
    /// Source geometry part name and vertex count (for in-memory posed context mesh matching without `asset.d12`).
    pub part_name: String,
    pub vertex_count: usize,
}

impl DirectTemplate {
    /// t20 is an optional additional image with its original material view.
    fn texture_mode(&self, slot: usize) -> DirectTexMode {
        if slot == 10 { DirectTexMode::NativeSourceView } else { self.tex_modes[slot] }
    }
}

fn uber_normal_path(bytes: &[u8]) -> Result<&str> {
    let path = std::str::from_utf8(bytes.strip_prefix(b"D2NRM001").ok_or_else(|| bad("normal map version"))?).map_err(bad)?;
    need(path.starts_with("textures/") && path.ends_with(".texture")
        && path.split('/').all(|c| !matches!(c, "" | "." | "..") && !c.contains([':', '\\', '\0'])),
        "invalid normal map path")?;
    Ok(path)
}

#[cfg(test)]
#[test]
fn normal_sidecar_requires_versioned_relative_texture() {
    assert_eq!(uber_normal_path(b"D2NRM001textures/spell/normal.texture").unwrap(), "textures/spell/normal.texture");
    for invalid in ["", "D2NRM002textures/a.texture", "D2NRM001textures/../a.texture",
        "D2NRM001textures/..\\a.texture", "D2NRM001textures/a.png"] {
        assert!(uber_normal_path(invalid.as_bytes()).is_err());
    }
}

/// loadperf direct PVM: immutable in-memory program and per-renderer template list built directly from
/// `.particles` without a 600-frame `.pack` bake.
pub struct DirectEffect {
    pub legacy: PathBuf,
    pub program: Arc<d2r_particles::pvm::EffectProgram>,
    pub templates: Vec<DirectTemplate>,
}

/// One immutable original effect: shared by every placement of its file.
pub struct ParticleEffect {
    pub key: String,
    pub bundle: PathBuf,
    pub duration: f32,
    /// Effect-space recording bounds (min xyz, max xyz).
    pub bounds: [f32; 6],
    pub records: Vec<Arc<ParticleRecord>>,
    /// Per record VFX76 vertices (host64 + original atlas UV) and u32 indices.
    pub geometry: Vec<(Arc<[u8]>, Arc<[u8]>)>,
    /// Per record ten texture paths (PNG paths for legacy `.pack`, or direct CASC `.texture` paths for direct PVM).
    pub textures: Vec<Vec<PathBuf>>,
    /// Per atlas record: the selected tile corners baked into the shared VFX76 VB (32 bytes).
    pub atlas_tiles: Vec<Option<[u8; 32]>>,
    /// Present for direct in-memory PVM effects (1 template record per active renderer/mesh group,
    /// no pre-baked `.pack` cache). `None` for legacy `.pack` / recorded effects.
    pub direct_pvm: Option<Arc<DirectEffect>>,
}
/// scene_particles647: the selected-frame atlas corners written into VFX76 uv/uv2 of a four-corner quad.
pub fn atlas_vertices(shared: &[u8], tile: &[u8]) -> Result<Vec<u8>> {
    need(shared.len() == 4 * 76 && tile.len() >= 32, "four-corner atlas geometry")?;
    let mut v = shared.to_vec();
    for i in 0..4 {
        v[i * 76 + 44..i * 76 + 52].copy_from_slice(&tile[i * 8..i * 8 + 8]);
        v[i * 76 + 52..i * 76 + 60].copy_from_slice(&tile[i * 8..i * 8 + 8]);
    }
    Ok(v)
}
/// VERBATIM product `recorded_particles::host64_to_vfx76` (sha 9134bb74...).
pub fn host64_to_vfx76(bytes: &[u8]) -> Result<Vec<u8>> {
    need(!bytes.is_empty() && bytes.len() % 64 == 0, "particle566 host64 geometry stride")?;
    let mut out = Vec::with_capacity(bytes.len() / 64 * 76);
    for v in bytes.chunks_exact(64) {
        let mut b = [0u8; 76];
        b[..12].copy_from_slice(&v[..12]);
        b[16..28].copy_from_slice(&v[12..24]);
        b[44..52].copy_from_slice(&v[24..32]);
        out.extend(b);
    }
    Ok(out)
}
/// 902: native NormalBend vertex normals/tangents of a lit BillboardingMode-0 record
/// (`d2r_particles::normal_bend`), as VFX76 ATTR1/ATTR2 of the
/// shared four-corner quad. `None` when the record does not take the mode-0 bend
/// path (unlit, or no screen-aligned per-frame basis) or the particle has zero size.
///
/// Native inputs: factor = NormalBend ? NormalBendingFactor : 0 (source-lit.d12 words
/// 2/3, written by 887c from the record properties); A, B = the unrotated camera
/// right/up rows the screen-aligned basis is built from (same arithmetic as
/// `export_frame`); C = A x B (rows 0..2 of the original camera world matrix, a
/// proper rotation; the host view is left-handed, so its third row is -C); angle =
/// the screen-aligned per-frame angle; axis sign +1. The port draws the corner
/// `(u, v) / 2` through `cb3[5..8] = tr * mv * flip` with
/// `tr = scale(sc) * basis(rr, up, rr x up) * translate(pos)`, so ATTR1/ATTR2 = the
/// native effect-space vectors times `inverse(tr3)`: the VS then reproduces the
/// native effect-space normal/tangent exactly as it reproduces the corner position.
pub fn record_normal_bend(rec: &ParticleRecord, fr: &ParticleFrame, world: &M4, view: &M4) -> Result<Option<[d2r_particles::normal_bend::Corner; 4]>> {
    record_normal_bend_with_inverse(rec, fr, || inverse(&mat(world, view)))
}
pub(super) fn record_normal_bend_with_inverse(rec: &ParticleRecord, fr: &ParticleFrame, inverse_model_view: impl FnOnce() -> Result<M4>) -> Result<Option<[d2r_particles::normal_bend::Corner; 4]>> {
    let (Some(lit), Some(sa)) = (rec.files.get("source-lit.d12"), fr.side.get("screen-aligned.d12")) else { return Ok(None) };
    if fr.side.contains_key("source-plane5.d12") || rec.files.contains_key(fastlit_billboard::VIEWPOS_NORMALS) {
        return Ok(None);
    }
    // camp: mode-1 quads share the angle stream but not the camera-row basis; package refuses them lit.
    need(record_mode(&rec.files)? != Some(1), "lit billboarding mode 1 quad: bent normals not ported (UNRESOLVED)")?;
    let sc: [f32; 4] = floats(&fr.sample[..], 16)?;
    normal_bend_corners_with_inverse(lit, floats::<1>(sa, 0)?[0], [sc[0], sc[1], sc[2]], inverse_model_view)
}
/// [`record_normal_bend`] from its inputs: the source-lit.d12 words, the screen-aligned
/// angle, the sample scale and the effect world / host view.
pub fn normal_bend_corners(lit: &[u8], angle: f32, sc: [f32; 3], world: &M4, view: &M4) -> Result<Option<[d2r_particles::normal_bend::Corner; 4]>> {
    normal_bend_corners_with_inverse(lit, angle, sc, || inverse(&mat(world, view)))
}
fn normal_bend_corners_with_inverse(lit: &[u8], angle: f32, sc: [f32; 3], inverse_model_view: impl FnOnce() -> Result<M4>) -> Result<Option<[d2r_particles::normal_bend::Corner; 4]>> {
    need(lit.len() == 24 && &lit[..8] == b"D2LIT001", "source-lit sidecar")?;
    let enabled = u32_at(lit, 16)? != 0;
    let factor = if enabled { floats::<1>(lit, 20)?[0] } else { 0. };
    if sc.iter().any(|v| *v == 0.) {
        return Ok(None);
    }
    // export_frame screen-aligned branch, same f32/f64 rounding.
    let inv = inverse_model_view()?;
    let a = norm([inv[0], inv[1], inv[2]])?;
    let b = norm([inv[4], inv[5], inv[6]])?;
    let c = (angle as f64).cos() as f32;
    let s = (angle as f64).sin() as f32;
    let rr: [f32; 3] = std::array::from_fn(|i| (a[i] as f64 * c as f64 + b[i] as f64 * s as f64) as f32);
    let up: [f32; 3] = std::array::from_fn(|i| (b[i] as f64 * c as f64 - a[i] as f64 * s as f64) as f32);
    let nn = norm(cross(rr, up))?;
    let corners = d2r_particles::normal_bend::billboard(a, b, norm(cross(a, b))?, factor, angle, 1.);
    // local = effect * inverse(tr3), tr3 rows = rr*sc0, up*sc1, nn*sc2 (row vectors).
    let m: [[f64; 3]; 3] = [0, 1, 2].map(|r| {
        let (v, k) = [(rr, sc[0]), (up, sc[1]), (nn, sc[2])][r];
        v.map(|x| x as f64 * k as f64)
    });
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    need(det.is_finite() && det != 0., "invertible screen-aligned basis")?;
    let co = |r: usize, c: usize| {
        let (r0, r1) = ((r + 1) % 3, (r + 2) % 3);
        let (c0, c1) = ((c + 1) % 3, (c + 2) % 3);
        m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0]
    };
    // inverse[i][j] = cofactor(j, i) / det
    let local = |v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|j| ((0..3).map(|i| v[i] as f64 * co(j, i)).sum::<f64>() / det) as f32) };
    Ok(Some(corners.map(|k| {
        let t = local([k.tangent[0], k.tangent[1], k.tangent[2]]);
        d2r_particles::normal_bend::Corner { normal: local(k.normal), tangent: [t[0], t[1], t[2], k.tangent[3]] }
    })))
}
/// Writes [`record_normal_bend`] corners into VFX76 normal (16) / tangent (28) of a four-corner quad.
pub fn apply_normal_bend(vertices: &mut [u8], corners: &[d2r_particles::normal_bend::Corner; 4]) -> Result<()> {
    need(vertices.len() == 4 * 76, "four-corner VFX76 quad")?;
    for (i, (u, v)) in d2r_particles::normal_bend::CORNERS.iter().enumerate() {
        let p: [f32; 2] = floats(&vertices[i * 76..], 0)?;
        need(p[0] * u > 0. && p[1] * v > 0., "quad vertex order = native corner order (-1,-1) (+1,-1) (+1,+1) (-1,+1)")?;
    }
    for (i, k) in corners.iter().enumerate() {
        put(&mut vertices[i * 76..], 16, &k.normal);
        put(&mut vertices[i * 76..], 28, &k.tangent);
    }
    Ok(())
}
impl ParticleEffect {
    /// start: through the bundle's pack when it has one ([`pack`]), else its files.
    pub fn load(key: &str, bundle: &Path, repo: &Path) -> Result<Arc<Self>> {
        pack::with_files(bundle, |fs| Self::load_in(fs, key, bundle, repo))
    }
    /// [`ParticleEffect::load`] for a caller that releases the recorded sample bodies right
    /// after ([`ParticleRecord::release_samples`]): a pack read leaves them unread and the records come
    /// out as released ones (`D2R_PACK_HEADS=0`: as `load`).
    pub fn load_heads(key: &str, bundle: &Path, repo: &Path) -> Result<Arc<Self>> {
        pack::with_files_heads(bundle, true, |fs| Self::load_in(fs, key, bundle, repo))
    }
    fn load_in(fs: &dyn pack::Files, key: &str, bundle: &Path, repo: &Path) -> Result<Arc<Self>> {
        let b = fs.read(&bundle.join("effect.d12"))?;
        need(b.len() >= 40 && &b[..8] == b"D2FXSC01", "recorded scene signature")?;
        let count = u32_at(&b, 8)? as usize;
        let duration = f32::from_le_bytes(b[12..16].try_into().unwrap());
        let bounds: [f32; 6] = floats(&b, 16)?;
        // liquid: a liquid-only program (Fallen death sprays) packs zero records; the cast liquid
        // receiver draws its renderers from the live instance. (druid standard-body routes also pack zero.)
        need(count <= d2r_particles::playback::CAPTURED_PART_LIMIT, "recorded scene draw count")?;
        let parts = if count == 0 {
            Vec::new()
        } else {
            let asset = fs.read(&bundle.join("asset.d12"))?;
            d2r_particles::playback::read_captured_geometry(&d2r_assets::source::AssetBytes::new(bundle.join("asset.d12").to_string_lossy().as_ref(), asset)).map_err(bad)?
        };
        let (mut at, mut records, mut geometry, mut textures, mut atlas_tiles) = (40, Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for _ in 0..count {
            if d2r_assets::stop::requested() {
                return Err(bad(d2r_assets::stop::STOPPED)); // start: a stop request ends the load here
            }
            let (part, additive, n) = (u32_at(&b, at)?, u32_at(&b, at + 4)?, u32_at(&b, at + 8)? as usize);
            at += 12;
            let folder = PathBuf::from(std::str::from_utf8(b.get(at..at + n).ok_or_else(|| bad("folder"))?).map_err(bad)?);
            at += n;
            let folder = if folder.is_absolute() { folder } else { repo.join(folder) };
            let rec = ParticleRecord::load_in(fs, part, additive != 0, &folder)?;
            let mesh = parts.get(part as usize).ok_or_else(|| bad("original part outside exact native asset"))?;
            let mut vertex = host64_to_vfx76(mesh.vertices64.bytes())?;
            if let Some(tangents) = rec.files.get(default_mesh::MESH_TANGENTS) {
                need(tangents.len() == vertex.len() / 76 * 16, "source tangent count must match mesh vertices")?;
                for (v, tangent) in vertex.chunks_exact_mut(76).zip(tangents.chunks_exact(16)) {
                    v[28..44].copy_from_slice(tangent);
                }
            }
            let mut baked = None;
            if let Some(atlas) = rec.files.get("atlas.d12") {
                // scene_particles647 writes the selected-frame atlas corners into VFX76 uv/uv2.
                // The shared VB carries the first enabled tile; a frame with another tile (live
                // frames, and recordings whose tile varies, e.g. the 904 poison orb) draws from the
                // per-slot VB that MapParticlesGpu::update writes with that frame's corners.
                let frames = rec.frames;
                need(atlas.len() == 32 + frames * 36 && &atlas[..8] == b"D2ATLS01" && mesh.vertex_count == 4 && mesh.index_count == 6, "whole original four-corner atlas geometry")?;
                // A seed-variant / static-floor record (packaging variant_slots) has no
                // enabled capture frame; it bakes frame 0's tile, and the live path writes each frame's own corners
                // (particle_gpu: a tile other than the baked one draws from the per-slot VB).
                let first = rec.first_enabled().unwrap_or(0); // From the pack read where it found it
                let tile = |f: usize| &atlas[32 + f * 36..32 + f * 36 + 32];
                vertex = atlas_vertices(&vertex, tile(first))?;
                baked = Some(tile(first).try_into().unwrap());
            }
            atlas_tiles.push(baked);
            // finalize_birth painted mesh: the original vertex paint at VFX76 colour (60), as the
            // skull route (`skull::paint`); particle_gpu selects the five-attribute layout for it.
            if let Some(c) = rec.files.get("vertex-colors.d12") {
                skull::paint(&mut vertex, c)?;
            }
            let tb = rec.files.get("textures.d12").ok_or_else(|| bad("textures.d12"))?;
            let (mut o, mut paths) = (0usize, Vec::new());
            for _ in 0..10 {
                let n = u32_at(tb, o)? as usize;
                o += 4;
                let s = std::str::from_utf8(tb.get(o..o + n).ok_or_else(|| bad("texture path"))?).map_err(bad)?;
                o += n;
                let p = PathBuf::from(s);
                paths.push(if p.is_absolute() { p } else { repo.join(p) });
            }
            need(o == tb.len(), "texture list trailing data")?;
            if let Some(normal) = rec.files.get("uber-normal.d12") {
                paths.push(repo.join(uber_normal_path(normal)?));
            }
            // A node record's quad in the original vertex order with the original triangles.
            let index = enchant::node_geometry(&rec, &mut vertex);
            geometry.push((Arc::<[u8]>::from(vertex), index.map_or_else(|| Arc::<[u8]>::from(mesh.indices32.bytes()), Arc::<[u8]>::from)));
            textures.push(paths);
            records.push(Arc::new(rec));
        }
        need(at == b.len(), "scene trailing bytes")?;
        Ok(Arc::new(Self { key: key.into(), bundle: bundle.into(), duration, bounds, records, geometry, textures, atlas_tiles, direct_pvm: None }))
    }
}

/// start: bundle loads and program binds of a start-up set (cast and buff programs) made
/// ahead, in parallel: jobs (effect key, bundle folder, bundle root); `extracted` = the binds' game
/// file root. Result by (key, bundle). The callers take each one where they loaded and bound it
/// before ([`take_ahead`]) and do it there when it is absent, so errors, order of effects,
/// console lines and catalogue contents are the serial ones (both steps are pure: file reads,
/// parse, bind). Up to 8 threads (AUTHORED host limit, like the texture decodes);
/// `D2R_BUNDLE_PARALLEL=0`: nothing ahead (one by one, as before). A stop request skips the
/// jobs not started.
/// start: cast and buff bundles drop their recorded sample bodies after load
/// ([`ParticleRecord::release_samples`]); `D2R_RELEASE_SAMPLES=0` keeps them.
pub const RELEASE_ENV: &str = "D2R_RELEASE_SAMPLES";
/// start: sample body bytes released so far (console line).
pub static RELEASED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn load_released(key: &str, bundle: &Path, root: &Path) -> Result<Arc<ParticleEffect>> {
    if std::env::var(RELEASE_ENV).is_ok_and(|v| v == "0") {
        return ParticleEffect::load(key, bundle, root);
    }
    let e = ParticleEffect::load_heads(key, bundle, root)?; // Bodies unread where the pack allows
    match Arc::try_unwrap(e) {
        Ok(mut e) => {
            for r in &mut e.records {
                if let Some(r) = Arc::get_mut(r) {
                    r.release_samples();
                }
            }
            Ok(Arc::new(e))
        }
        Err(e) => Ok(e),
    }
}
pub type Bound = (std::result::Result<native_particles::NativeEffect, String>, f64);
pub type Ahead = BTreeMap<(String, PathBuf), std::result::Result<(Arc<ParticleEffect>, Bound), String>>;
pub fn load_ahead(what: &str, extracted: &Path, jobs: &[(String, PathBuf, PathBuf)]) -> Ahead {
    if jobs.is_empty() || std::env::var("D2R_BUNDLE_PARALLEL").is_ok_and(|v| v == "0") {
        return BTreeMap::new();
    }
    let t = std::time::Instant::now();
    // castbg: background work (after the first frame) loads on fewer threads, at background priority.
    let background = castbg::in_background();
    let most = if background { castbg::workers() } else { 8 };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(most).min(jobs.len()).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(BTreeMap::new());
    let (load_ms, bind_ms) = (std::sync::Mutex::new(0f64), std::sync::Mutex::new(0f64));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                if background && !castbg::in_background() {
                    castbg::background_thread();
                }
                if d2r_assets::stop::requested() {
                    break;
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((key, bundle, root)) = jobs.get(i) else { break };
                let t0 = std::time::Instant::now();
                let r = load_released(key, bundle, root).map_err(|e| e.to_string()).map(|e| {
                    let t1 = std::time::Instant::now();
                    *load_ms.lock().unwrap_or_else(|p| p.into_inner()) += (t1 - t0).as_secs_f64() * 1e3;
                    let n = native_particles::NativeEffect::load(extracted, e.clone()).map_err(|x| x.to_string());
                    let b = t1.elapsed().as_secs_f64() * 1e3;
                    *bind_ms.lock().unwrap_or_else(|p| p.into_inner()) += b;
                    (e, (n, b))
                });
                done.lock().unwrap_or_else(|p| p.into_inner()).insert((key.clone(), bundle.clone()), r);
            });
        }
    });
    let done: Ahead = done.into_inner().unwrap_or_else(|p| p.into_inner());
    let (l, b) = (load_ms.into_inner().unwrap_or_default(), bind_ms.into_inner().unwrap_or_default());
    println!(
        "906 {what} bundles loaded and bound ahead (start): {} of {} in {:.0} ms on {threads} threads (summed: loads {l:.0} ms, binds {b:.0} ms; D2R_BUNDLE_PARALLEL=0: one by one; loadperf: {:.1} MiB of sample bodies left unread by the pack reads so far, {}=0 reads them)",
        done.len(),
        jobs.len(),
        t.elapsed().as_secs_f64() * 1e3,
        pack::UNREAD.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1048576.,
        pack::HEADS_ENV
    );
    done
}
/// start: the bundle (and its bind) made ahead for (`key`, `bundle`), else the bundle loaded
/// now and no bind (the caller binds it, the serial route).
pub fn take_ahead(ahead: &mut Ahead, key: &str, bundle: &Path, root: &Path) -> std::result::Result<(Arc<ParticleEffect>, Option<Bound>), String> {
    match ahead.remove(&(key.to_string(), bundle.to_path_buf())) {
        Some(r) => r.map(|(e, b)| (e, Some(b))),
        None => load_released(key, bundle, root).map(|e| (e, None)).map_err(|e| e.to_string()),
    }
}
/// start: the bind made ahead, else the program bound now; (result, bind ms).
pub fn bind(bound: Option<Bound>, extracted: &Path, effect: &Arc<ParticleEffect>) -> Bound {
    bound.unwrap_or_else(|| {
        let t0 = std::time::Instant::now();
        let n = native_particles::NativeEffect::load(extracted, effect.clone()).map_err(|x| x.to_string());
        (n, t0.elapsed().as_secs_f64() * 1e3)
    })
}

/// Immutable catalogue: one effect per placed `.particles` key.
pub struct Catalogue {
    pub effects: BTreeMap<String, Arc<ParticleEffect>>,
}
/// The bundle map of the qualified placed set (particles packaging).
pub const BUNDLES: [(&str, &str); 4] = [
    ("data/hd/vfx/particles/env/act1/outdoors/fx_act1outdoors_fog_20x20.particles", "S/particles887/package-soft/bundles/fx-887fog20"),
    ("data/hd/vfx/particles/env/act1/outdoors/fx_act1outdoors_mist_30x30.particles", "S/particles887/package-soft/bundles/fx-887mist30"),
    ("data/hd/vfx/particles/env/act1/outdoors/fx_fogbase.particles", "S/particles887/package-soft/bundles/fx-887fogbase"),
    // probe_b capture (887r host functions; root word 0 packaging capture), unchanged 862 packager.
    ("data/hd/vfx/particles/objects/env_stone/forest_altar/vfx_forest_altar.particles", "S/particles887/package-altar/bundles/fx-887altar"),
];
/// Streamed Blood Moor region-5 assembly (sha 102bbf4e..., equals owner.json).
pub const PARTICLE_ASSEMBLY: &str = "artifacts/blood-moor-endless151/pipeline17/region-5/assembly.json";
/// Selected-window anchor that bank.rs adds to preset placements.
pub fn assembly_anchor(repo: &Path) -> Result<[f64; 3]> {
    // arrow GameFiles: the AUTHORED preset anchor constant, no repository proof file.
    if d2r_assets::gamefiles::active().is_some() {
        return Ok(d2r_map::generation::window_packets::PRESET_ANCHOR);
    }
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(repo.join("artifacts/developer-update43/bank45/shore27/anchor-proof.json"))?).map_err(bad)?;
    let a = v["anchor"].as_array().filter(|a| a.len() >= 3).ok_or_else(|| bad("anchor"))?;
    Ok([0, 1, 2].map(|i| a[i].as_f64().unwrap_or(f64::NAN)))
}
/// Pinned SDK compiler with its internal validator.
pub const SDK_DXC: &str = "C:/Program Files (x86)/Windows Kits/10/bin/10.0.26100.0/x64/dxcompiler.dll";
pub const SDK_DXIL: &str = SDK_DXC;
/// Host policies of this module (reported verbatim).
pub const POLICIES: [&str; 7] = [
    "device: qualified DX12 owner (pinned DXC with internal validation, explicit FTZ, arithmetic-control out-results) because the original pairs carry precise operations; terrain shares it",
    "spawn: instance age 0 when its window becomes GPU resident; no prewarm (EnablePrewarm false / PrewarmTime 0 for the placed effects, 887r B.1); native sub-step rule n = clamp(ceil(dt/0.2),1,10) (n = 1 at 60 Hz). Seeds: native child rule; root word HOST POLICY FNV-1a32(placement key) per instance (native provider unresolved). Object effects (forest altar, objects.txt 81): original host functions (light pool, w2w mask 11, dxformdt mask 17); position room/subtile HYPOTHESIS, y 0, state 0 Neutral HYPOTHESIS, static owner velocity 0 HYPOTHESIS, light hostFlag 0 host policy",
    "simulation: with the native runtime attached (899, Streamer::attach_native), ONE in-engine original program instance per resident instance (started on window residency, stopped on eviction, advanced every frame independent of visibility, bounded catch-up 120 frames), packaged per frame by the 862-builder port; view.* camera position = the current host camera eye in effect space (inverse placement world; 878d). Without a runtime the 600 recorded frames are drawn and later ages HOLD the last recorded frame (tail_hold). The probe process path is a reference test only (probe)",
    "screen-aligned basis from the CURRENT camera via package semantic-6 sidecar written for atlas mode-0 quads (HOST packaging adaptation)",
    "visibility: clip-space frustum test of recording effect-space bounds x placement world; no distance cull (layer LODDistanceMin/Max = -1)",
    "draw order: instance then record; weighted -> original resolve09 -> additive; D32 read-only. Soft particles: original SOFT_PARTICLES=1 PS variants (restore_soft precedent) read t38 = SourceLinearDepth45 HOST linear depth (875 SoftDepth transport); FastLit: D2R_PARTICLE_FAST_LIT=1 selects the original POPCORN_LIGHTING VS1/PS1 variants fed from the frame's environment bank (PS CB0/CB1/CB3 rows 0..12/CB10) and the 886 light grid (887c)",
    "pairs prepared in-process via prepare_controlled_graphics + caller contract; no SDK/HAL runtime qualification (like 878 Terrain53)",
];
/// 887c: original FastLit variants selected (`D2R_PARTICLE_FAST_LIT=1`).
pub fn lighting_enabled() -> bool {
    std::env::var("D2R_PARTICLE_FAST_LIT").map(|v| v == "1").unwrap_or(false)
}
impl Catalogue {
    /// Variants selected by `D2R_PARTICLE_FAST_LIT` (reference tests); hosts call `load_with`.
    pub fn load(repo: &Path, keys: &BTreeSet<String>) -> Result<Self> {
        Self::load_with(repo, keys, lighting_enabled())
    }
    /// `lit` = the original FastLit variants (the placed renderers' FastLit flag, 887b-4/887c).
    pub fn load_with(repo: &Path, keys: &BTreeSet<String>, lit: bool) -> Result<Self> {
        // The effects load at the same time (`crate::load::each_in_order`, up to half
        // the logical processors) and are taken in key order, so the catalogue, the first error and the WITHHELD lines
        // are those of the former loop (cold first start: 29.8 s for 25 effects one after another on the start thread,
        // 10.7 s of it waited for by Scene::new). D2R_LOAD_PARALLEL1177=0: one after another.
        let keys: Vec<&String> = keys.iter().collect();
        let loaded = crate::load::each_in_order(&keys, |k| Self::load_one(repo, k, lit));
        let mut effects = BTreeMap::new();
        for (k, r) in keys.into_iter().zip(loaded) {
            match r? {
                Ok(e) => drop(effects.insert(k.clone(), e)),
                Err(withheld) => println!("{withheld}"),
            }
        }
        Ok(Self { effects })
    }
    /// One effect of [`Self::load_with`] (the former loop body). `Ok(Err(line))`: withheld, with its line.
    fn load_one(repo: &Path, k: &String, lit: bool) -> Result<std::result::Result<std::sync::Arc<ParticleEffect>, String>> {
        {
            if d2r_assets::stop::requested() {
                return Err(bad(d2r_assets::stop::STOPPED)); // start: a stop request ends the load here
            }
            // 904: the dynamic exp-orb programs (unlit soft package; FastLit not inventoried for the orbs).
            if let Some((_, dir)) = experience_orbs::ORB_BUNDLES.iter().find(|(f, _)| f == k) {
                if crate::prepared::packaging::direct::core_direct_pvm_on() {
                    if let Some(spec) = crate::prepared::Orbs::specs().into_iter().find(|s| s.source == *k) {
                        let s = crate::prepared::packaging::direct::DirectSession::shared(&repo.join(experience_orbs::ORB_SOURCE))
                            .map_err(|e| bad(e.0))?;
                        let opt = crate::prepared::packaging::PackOptions { soft_all_records: true, ..Default::default() };
                        let effect = crate::prepared::packaging::direct::bind_direct_effect_in(&s, &spec, &opt, None, "orbs")
                            .map_err(|e| bad(e.0))?;
                        return Ok(Ok(effect));
                    }
                }
                // The bundle converted at first start; the orbvm package is the labelled
                // diagnostic override (D2R_PREPARED=0).
                let mut effect = match crate::prepared::particle_bundle(dir) {
                    Some((bundle, root)) => ParticleEffect::load(k, &bundle, &root)?,
                    None => ParticleEffect::load(k, &repo.join(dir), repo)?,
                };
                // 905: original softness for every soft orb record (wrist-mesh records included).
                experience_orbs::soft_sidecars(repo, &mut effect)?;
                return Ok(Ok(effect));
            }
            // Skull missiles of attracted orbs (recorded 168 bundles, painted meshes).
            // A missing or unreadable input withholds only the skull flight (orbs keep the walk-in pickup).
            if skull::is_skull(k) {
                return Ok(match skull::load_effect(k, repo) {
                    Ok(e) => Ok(e),
                    Err(e) => Err(format!("906 skull flight WITHHELD ({})", skull::reason(&e))),
                });
            }
            // Original Diablo skill programs (unlit soft package, like the orbs).
            if let Some((_, dir)) = diablo::DIABLO_BUNDLES.iter().find(|(f, _)| f == k) {
                if crate::prepared::packaging::direct::core_direct_pvm_on() {
                    if let Some(spec) = crate::prepared::Diablo::specs().into_iter().find(|s| s.source == *k) {
                        let s = crate::prepared::packaging::direct::DirectSession::shared(&repo.join(diablo::DIABLO_SOURCE))
                            .map_err(|e| bad(e.0))?;
                        let opt = crate::prepared::Diablo::options();
                        let effect = crate::prepared::packaging::direct::bind_direct_effect_in(&s, &spec, &opt, None, "diablo")
                            .map_err(|e| bad(e.0))?;
                        return Ok(Ok(effect));
                    }
                }
                // The bundle prepared at first start from the installed.particles (kind
                // prep-diablo); the repo package is the developer fallback (D2R_PREPARED=0).
                let mut effect = match crate::prepared::particle_bundle(dir) {
                    Some((bundle, root)) => ParticleEffect::load(k, &bundle, &root)?,
                    None => ParticleEffect::load(k, &repo.join(dir), repo)?,
                };
                experience_orbs::soft_sidecars_at(&repo.join(diablo::DIABLO_SOURCE), &mut effect)?;
                return Ok(Ok(effect));
            }
            let (_, dir) = BUNDLES.iter().find(|(f, _)| f == k).ok_or_else(|| bad(format!("no original recording for placed effect {k} (unresolved; not drawn)")))?;
            if crate::prepared::packaging::direct::core_direct_pvm_on() {
                let spec = crate::prepared::Particles { lit }
                    .specs()
                    .into_iter()
                    .find(|s| s.source == *k)
                    .or_else(|| crate::prepared::Particles { lit: false }.specs().into_iter().find(|s| s.source == *k));
                if let Some(spec) = spec {
                    let s = crate::prepared::packaging::direct::DirectSession::shared(&repo.join(".local/extracted"))
                        .map_err(|e| bad(e.0))?;
                    let opt = crate::prepared::packaging::PackOptions::default();
                    let effect = crate::prepared::packaging::direct::bind_direct_effect_in(&s, &spec, &opt, None, "particles")
                        .map_err(|e| bad(e.0))?;
                    return Ok(Ok(effect));
                }
            }
            // 887c: D2R_PARTICLE_FAST_LIT=1 selects the original FastLit variants (POPCORN_LIGHTING VS 1 / PS 1, package-lit);
            // the host must then supply `MapParticlesGpu::set_lit_images` and `set_environment`.
            let dir = if lit { dir.replace("package-soft", "package-lit") } else { dir.to_string() };
            // Prepared bundle first; the particles packages are the labelled diagnostic
            // override (D2R_PREPARED=0).
            let effect = match crate::prepared::particle_bundle(&dir) {
                Some((bundle, root)) => ParticleEffect::load(k, &bundle, &root)?,
                None => ParticleEffect::load(k, &repo.join(dir), repo)?,
            };
            Ok(Ok(effect))
        }
    }
}

// ------------------------------------------------------------ streaming ----
/// Native programs run at 60 Hz. Snap only floating-point roundoff at an exact tick
/// boundary (including the subtraction of two accumulated scene timestamps).
pub fn placement_frame(now: f64, spawned: f64) -> usize {
    let roundoff = 8. * f64::EPSILON * now.abs().max(spawned.abs()).max(1.);
    ((now - spawned + roundoff).max(0.) * 60.).floor() as usize
}

/// A spawned map effect instance (window resident).
#[derive(Clone, Debug)]
pub struct ParticleInstance {
    pub serial: u64,
    pub window: WindowKey,
    pub key: String,
    pub world: M4,
    /// Scene seconds at spawn.
    pub spawned: f64,
    /// Placement identity (seed-source hook inputs).
    pub entity_id: u64,
    pub source: String,
    /// Object owner inputs (object-attached effects only).
    pub owner: Option<ParticleOwner>,
    pub world_bounds: [f32; 6],
}
fn world_f32(p: &VfxPlacement) -> M4 {
    std::array::from_fn(|n| p.world[n / 4][n % 4] as f32)
}
fn transform_bounds(b: &[f32; 6], w: &M4) -> [f32; 6] {
    let mut o = [f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for c in 0..8 {
        let p = [b[if c & 1 == 0 { 0 } else { 3 }], b[if c & 2 == 0 { 1 } else { 4 }], b[if c & 4 == 0 { 2 } else { 5 }]];
        for j in 0..3 {
            let v = p[0] * w[j] + p[1] * w[4 + j] + p[2] * w[8 + j] + w[12 + j];
            o[j] = o[j].min(v);
            o[3 + j] = o[3 + j].max(v);
        }
    }
    o
}
/// Inflate transformed particle AABB for viewport frustum culling so large soft
/// environmental billboards (e.g. `FX_Act1Town_fog_20x20`, `FX_Act1Town_mist01`, `FX_AmbientHaze_Low_10x10`,
/// outdoor mist) never pop-cull when their emitter center leaves the viewport while their billboard quads still
/// overlap the screen.
fn cull_world_bounds(b: &[f32; 6], w: &M4) -> [f32; 6] {
    let mut o = transform_bounds(b, w);
    let max_span = (o[3] - o[0]).max(o[4] - o[1]).max(o[5] - o[2]).max(0.0);
    let pad = (max_span * 0.75).max(20.0);
    for j in 0..3 {
        o[j] -= pad;
        o[3 + j] += pad;
    }
    o
}
pub const TICK_CULL_ENV: &str = "D2R_PARTICLE_TICK_CULL";
pub const TICK_CULL_MARGIN: f32 = 8.0;

pub(crate) fn tick_cull_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}

pub fn tick_cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| tick_cull_for(std::env::var(TICK_CULL_ENV).ok().as_deref()))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Frustum {
    planes: [[f32; 4]; 6],
    abs_sums: [f32; 6],
}

impl Frustum {
    pub(crate) fn from_vp(vp: &M4) -> Self {
        let planes = [
            [vp[0] + vp[3], vp[4] + vp[7], vp[8] + vp[11], vp[12] + vp[15]],
            [vp[3] - vp[0], vp[7] - vp[4], vp[11] - vp[8], vp[15] - vp[12]],
            [vp[1] + vp[3], vp[5] + vp[7], vp[9] + vp[11], vp[13] + vp[15]],
            [vp[3] - vp[1], vp[7] - vp[5], vp[11] - vp[9], vp[15] - vp[13]],
            [vp[2], vp[6], vp[10], vp[14]],
            [vp[3] - vp[2], vp[7] - vp[6], vp[11] - vp[10], vp[15] - vp[14]],
        ];
        let abs_sums = planes.map(|p| p[0].abs() + p[1].abs() + p[2].abs());
        Self { planes, abs_sums }
    }

    #[inline]
    pub(crate) fn contains_aabb(&self, b: &[f32; 6]) -> bool {
        self.contains_aabb_expanded(b, 0.0)
    }

    #[inline]
    pub(crate) fn contains_aabb_expanded(&self, b: &[f32; 6], margin: f32) -> bool {
        let (x0, x1) = if b[0] <= b[3] { (b[0], b[3]) } else { (b[3], b[0]) };
        let (y0, y1) = if b[1] <= b[4] { (b[1], b[4]) } else { (b[4], b[1]) };
        let (z0, z1) = if b[2] <= b[5] { (b[2], b[5]) } else { (b[5], b[2]) };
        for i in 0..6 {
            let p = self.planes[i];
            let px = if p[0] >= 0.0 { x1 } else { x0 };
            let py = if p[1] >= 0.0 { y1 } else { y0 };
            let pz = if p[2] >= 0.0 { z1 } else { z0 };
            if p[0] * px + p[1] * py + p[2] * pz + p[3] + margin * self.abs_sums[i] < 0.0 {
                return false;
            }
        }
        true
    }

    #[inline]
    pub(crate) fn contains_point_radius(&self, pos: [f32; 3], radius: f32) -> bool {
        for i in 0..6 {
            let p = self.planes[i];
            if p[0] * pos[0] + p[1] * pos[1] + p[2] * pos[2] + p[3] + radius * self.abs_sums[i] < 0.0 {
                return false;
            }
        }
        true
    }
}

pub(crate) fn visible_vp(b: &[f32; 6], vp: &M4) -> bool {
    Frustum::from_vp(vp).contains_aabb(b)
}
/// Clip-space frustum test of a world AABB under `view * projection` (row vectors,
/// D3D depth 0..1). True when not provably outside one clip plane.
pub fn visible(b: &[f32; 6], view: &M4, projection: &M4) -> bool {
    visible_vp(b, &mat(view, projection))
}
/// Owner inputs of an object-attached effect (probe_b D2R_OWNER / D2R_OBJECT_STATE).
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleOwner {
    /// Owner rotation (x, y, z, w): HD UnitRootComponent.rotationOverride; applied as the probe emitter rotation.
    pub q: [f32; 4],
    /// `__a_ObjectState` (object mode mapping UNRESOLVED; 0 = Neutral HYPOTHESIS).
    pub state: u32,
}
/// An object-attached original effect placement.
#[derive(Clone, Debug)]
pub struct ObjectEffect {
    pub placement: VfxPlacement,
    pub owner: ParticleOwner,
}
/// objects.txt class id -> HD object definition (the qualified object set; others are not drawn).
pub const OBJECTS: [(u64, &str); 1] = [(81, "data/hd/objects/env_stone/forest_altar.json")];
/// Objects-domain hook (narrow, labelled): object units (`units[]`, type 2) of the streamed assembly whose
/// HD object definition carries a VfxDefinitionComponent. World x/z = (room - 1024) * 10 + 2 * subtile
/// (HYPOTHESIS, matches the window ownership of the shrine rooms), y = 0 (ground height UNRESOLVED); the
/// renderer world is the translation only, the owner rotation runs in the simulation (887r C.3: mask 17
/// offsets are unrotated, mask 19 rotated). Object state 0 (Neutral HYPOTHESIS), velocity 0 (static).
pub fn object_effects(repo: &Path, assembly: &[u8], windows: &[WindowKey]) -> Result<Vec<ObjectEffect>> {
    object_effects_where(repo, assembly, &|w| windows.contains(&w))
}
/// `object_effects` with an arbitrary window predicate (908 generated pieces
/// pass `|_| true` over one piece's `units[]`; the identity fields then carry the
/// piece-local units index and are re-keyed by the caller).
pub fn object_effects_where(repo: &Path, assembly: &[u8], keep: &dyn Fn(WindowKey) -> bool) -> Result<Vec<ObjectEffect>> {
    let a: serde_json::Value = serde_json::from_slice(assembly).map_err(bad)?;
    object_effects_from_units(repo, &a["units"], keep, false)
}

/// Direct `&serde_json::Value` units scan with per-definition JSON cache,
/// skipping `serde_json::to_vec(&json!({ "units": a.units }))` + `serde_json::from_slice` and
/// repeated HD object definition file reads (`D2R_PIECE_OBJ_DIRECT=0`: legacy round-trip).
pub fn piece_obj_direct_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}

pub fn piece_obj_direct_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| piece_obj_direct_for(std::env::var("D2R_PIECE_OBJ_DIRECT").ok().as_deref()))
}

pub fn object_effects_from_units(
    repo: &Path,
    units: &serde_json::Value,
    keep: &dyn Fn(WindowKey) -> bool,
    cache_defs: bool,
) -> Result<Vec<ObjectEffect>> {
    let mut out = Vec::new();
    let mut def_cache: std::collections::HashMap<&str, (Option<String>, [f32; 4])> = std::collections::HashMap::new();
    let extracted = repo.join(".local/extracted");
    for (index, u) in units.as_array().into_iter().flatten().enumerate() {
        let id = u["id"].as_u64().unwrap_or(u64::MAX);
        let Some((_, def)) = OBJECTS.iter().find(|(c, _)| u["type"].as_u64() == Some(2) && *c == id) else { continue };
        let room = [u["room"][0].as_f64().ok_or_else(|| bad("unit room"))?, u["room"][1].as_f64().ok_or_else(|| bad("unit room"))?];
        let st = [u["subtile"][0].as_f64().ok_or_else(|| bad("unit subtile"))?, u["subtile"][1].as_f64().ok_or_else(|| bad("unit subtile"))?];
        let (x, z) = ((room[0] - 1024.) * 10. + 2. * st[0], (room[1] - 1024.) * 10. + 2. * st[1]);
        let window: WindowKey = (((x / 160.).floor() * 16.) as i32, ((z / 160.).floor() * 16.) as i32);
        if !keep(window) {
            continue;
        }
        let (vfx, q) = if cache_defs {
            if let Some(cached) = def_cache.get(def) {
                cached.clone()
            } else {
                let parsed = parse_object_effect_def(&extracted, def)?;
                def_cache.insert(def, parsed.clone());
                parsed
            }
        } else {
            parse_object_effect_def(&extracted, def)?
        };
        let Some(filename) = vfx else { continue };
        let world = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, 0., z, 1.]];
        out.push(ObjectEffect {
            placement: VfxPlacement { window, entity: format!("object{id}@units[{index}]"), id: 0x8000_0000_0000_0000 | index as u64, source: format!("assembly units[{index}] objects.txt id {id} ({def})"), filename, hard_kill_on_destroy: false, world },
            owner: ParticleOwner { q, state: 0 },
        });
    }
    Ok(out)
}

fn parse_object_effect_def(extracted: &Path, def: &str) -> Result<(Option<String>, [f32; 4])> {
    let hd: serde_json::Value = serde_json::from_slice(&d2r_assets::gamefiles::read_under(extracted, def)?).map_err(bad)?;
    let (mut vfx, mut q) = (None, [0f32, 0., 0., 1.]);
    for e in hd["entities"].as_array().into_iter().flatten() {
        for c in e["components"].as_array().into_iter().flatten() {
            match c["type"].as_str() {
                Some("VfxDefinitionComponent") => vfx = c["filename"].as_str().map(str::to_owned),
                Some("UnitRootComponent") if c["rotationOverride"].is_object() => {
                    let r = &c["rotationOverride"];
                    q = [r["x"].as_f64().unwrap_or(0.) as f32, r["y"].as_f64().unwrap_or(0.) as f32, r["z"].as_f64().unwrap_or(0.) as f32, r["w"].as_f64().unwrap_or(1.) as f32];
                }
                _ => {}
            }
        }
    }
    Ok((vfx, q))
}
/// One frame's draw item.
#[derive(Clone, Debug)]
pub struct ParticleDraw {
    pub instance: u64,
    pub record: usize,
    /// Simulation frame (recorded frame when `data` is None).
    pub frame: usize,
    /// Live per-instance frame past the shared recorded prefix.
    pub data: Option<ParticleFrame>,
}
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ParticleFrameStats {
    pub resident_instances: usize,
    pub visible_instances: usize,
    pub culled_instances: usize,
    pub draws: usize,
    pub tail_hold_draws: usize,
    pub spawned: usize,
    pub despawned: usize,
    pub update_ms: f64,
    /// Draws from live per-instance frames / instances whose seeded simulation has no frame yet.
    pub live_draws: usize,
    pub pending_draws: usize,
    /// particle_probe processes not yet reaped.
    pub live_processes: usize,
}
mod bench_placements;

/// Window-driven instance lifecycle and per-frame selection. GPU-free.
pub struct ParticleStreamer {
    pub catalogue: Arc<Catalogue>,
    placements: BTreeMap<WindowKey, Vec<VfxPlacement>>,
    pub instances: BTreeMap<u64, ParticleInstance>,
    by_window: BTreeMap<WindowKey, Vec<u64>>,
    bench: Option<Box<bench_placements::Trace>>,
    serial: u64,
    /// Reference tests only: per-instance particle_probe simulations (`particle_probe`).
    #[cfg(test)]
    pub live: Option<particle_probe::LiveSet>,
    /// Owner inputs of object-attached placements (by placement id).
    owners: BTreeMap<u64, ParticleOwner>,
    /// 899: native in-engine original simulations (replaces `live`; takes precedence when attached).
    pub native: Option<native_particles::NativeSet>,
    #[cfg(feature = "map-viewer")]
    pub footprints: crate::footprint::Movement,
    /// 904: dynamic exp orbs driven by the authored gameplay timeline (`attach_orbs`).
    pub orbs: Option<experience_orbs::Orbs>,
    /// 904: advance the orb timeline this frame (the host holds it during its initial load).
    pub orbs_run: bool,
    /// Original Diablo skill effect instances (`attach_diablo`).
    pub diablo: Option<diablo::DiabloFx>,
    /// This frame's flying skulls (set by the host before `select`).
    pub skulls: Vec<skull::SkullDraw>,
    /// Played Sorceress casts (`cast::attach`).
    pub casts: Vec<cast::CastFx>,
    #[cfg(feature = "map-viewer")]
    armageddon_pending: bool,
    /// Live skull flights (`attach_skulls_live`); None = recorded 168 frames.
    pub skulls_live: Option<live_skull::LiveSkulls>,
    vis_map_scratch: Vec<(u64, usize)>,
    tick_targets_scratch: Vec<(u64, usize)>,
    last_draw_count: usize,
    pub light_watches: watch::LightWatches,
}
impl ParticleStreamer {
    pub fn new(catalogue: Arc<Catalogue>, placements: BTreeMap<WindowKey, Vec<VfxPlacement>>) -> Result<Self> {
        for p in placements.values().flatten() {
            need(catalogue.effects.contains_key(&p.effect_key()), "placement without loaded original effect")?;
        }
        Ok(Self { catalogue, placements, instances: BTreeMap::new(), by_window: BTreeMap::new(), bench: bench_placements::Trace::requested(), serial: 0, #[cfg(test)] live: None, owners: BTreeMap::new(), native: None, orbs: None, orbs_run: true, diablo: None, skulls: Vec::new(), casts: Vec::new(), #[cfg(feature = "map-viewer")] armageddon_pending: false, skulls_live: None, #[cfg(feature = "map-viewer")] footprints: Default::default(), vis_map_scratch: Vec::new(), tick_targets_scratch: Vec::new(), last_draw_count: 0, light_watches: Default::default() })
    }
    /// Add object-attached effects (objects-domain hook, `object_effects`).
    pub fn add_objects(&mut self, objects: Vec<ObjectEffect>) -> Result<()> {
        for o in objects {
            need(self.catalogue.effects.contains_key(&o.placement.effect_key()), "object effect without loaded original effect")?;
            need(!self.owners.contains_key(&o.placement.id), "object placement id collision")?;
            self.owners.insert(o.placement.id, o.owner);
            self.placements.entry(o.placement.window).or_default().push(o.placement);
        }
        Ok(())
    }
    /// 908 generated windows: replace the map VFX placements and object effects of
    /// `window` (produced after start). Validated before any change; instances
    /// already spawned for the window are despawned so the next `sync` spawns the
    /// new set if the window is resident. Every effect key must be in the catalogue.
    pub fn set_window(&mut self, window: WindowKey, placements: Vec<VfxPlacement>, objects: Vec<ObjectEffect>) -> Result<usize> {
        let mine: BTreeSet<u64> = self.placements.get(&window).into_iter().flatten().map(|p| p.id).collect();
        let mut ids = BTreeSet::new();
        for p in placements.iter().chain(objects.iter().map(|o| &o.placement)) {
            need(p.window == window, "placement of another window")?;
            need(self.catalogue.effects.contains_key(&p.effect_key()), "placement without loaded original effect")?;
        }
        for o in &objects {
            need(ids.insert(o.placement.id) && (!self.owners.contains_key(&o.placement.id) || mine.contains(&o.placement.id)), "object placement id collision")?;
        }
        let despawned = self.remove_window(window);
        // Map VFX first, objects after (the order `new` + `add_objects` produce).
        let mut list = placements;
        for o in objects {
            self.owners.insert(o.placement.id, o.owner);
            list.push(o.placement);
        }
        if !list.is_empty() {
            self.placements.insert(window, list);
        }
        Ok(despawned)
    }
    /// move HOOK (: the Act IV town waypoint showed no flames, its camp placements stood at y 0 under the
    /// raised fortress floor): move the placements in `targets` (placement id -> world position) and despawn the
    /// instances of their windows, so the next `sync` respawns the window there. Returns the moved placement count.
    pub fn move_placements(&mut self, targets: &BTreeMap<u64, [f64; 3]>) -> usize {
        let mut windows = BTreeSet::new();
        for (w, list) in self.placements.iter_mut() {
            for p in list.iter_mut() {
                let Some(t) = targets.get(&p.id) else { continue };
                if (0..3).all(|k| (p.world[3][k] - t[k]).abs() < 1e-3) {
                    continue;
                }
                p.world[3] = [t[0], t[1], t[2], 1.];
                windows.insert(*w);
            }
        }
        let mut moved = 0;
        for w in windows {
            moved += 1;
            for s in self.by_window.remove(&w).unwrap_or_default() {
                self.instances.remove(&s);
                #[cfg(test)]
                if let Some(l) = &mut self.live {
                    l.stop(s);
                }
                if let Some(n) = &mut self.native {
                    n.stop(s);
                }
            }
        }
        moved
    }
    /// 908 generated windows: forget the placements (and object owners) of
    /// `window` and despawn its instances. Returns the despawned instance count.
    pub fn remove_window(&mut self, window: WindowKey) -> usize {
        for p in self.placements.remove(&window).unwrap_or_default() {
            self.owners.remove(&p.id);
        }
        let serials = self.by_window.remove(&window).unwrap_or_default();
        for s in &serials {
            self.instances.remove(s);
            #[cfg(test)]
            if let Some(l) = &mut self.live {
                l.stop(*s);
            }
            if let Some(n) = &mut self.native {
                n.stop(*s);
            }
        }
        serials.len()
    }
    /// Write object mode `state` into `__a_ObjectState` of every object placement whose effect
    /// key is `key` (lower-case program path): the stored owner (later spawns), the resident instance and its
    /// running native simulation (the program reacts itself, as the client writes the unit mode into the HD
    /// variable ObjectState). Returns the number of running simulations changed.
    pub fn set_object_state(&mut self, key: &str, state: u32) -> usize {
        let ids: BTreeSet<u64> = self.placements.values().flatten().filter(|p| p.effect_key() == key).map(|p| p.id).collect();
        for id in &ids {
            if let Some(o) = self.owners.get_mut(id) {
                o.state = state;
            }
        }
        let mut changed = 0;
        for (serial, inst) in self.instances.iter_mut().filter(|(_, i)| i.key == key && ids.contains(&i.entity_id)) {
            if let Some(o) = inst.owner.as_mut() {
                o.state = state;
            }
            if let Some(sim) = self.native.as_mut().and_then(|n| n.sims.get_mut(serial)) {
                sim.inst.cfg.object_state = Some(state as i32);
                changed += 1;
            }
        }
        changed
    }
    /// Windows that hold placements (908 diagnostics/tests).
    pub fn placement_windows(&self) -> BTreeMap<WindowKey, usize> {
        self.placements.iter().map(|(w, p)| (*w, p.len())).collect()
    }
    /// Reference tests only: one particle_probe simulation per resident instance (bounded state).
    /// Call once after `new`, before the first `sync`.
    #[cfg(test)]
    pub fn attach_live(&mut self, cfg: particle_probe::LiveConfig) {
        self.live = Some(particle_probe::LiveSet::new(cfg));
    }
    /// 899: run the original programs natively (one `pvm::EffectInstance` per resident instance).
    /// Binds every catalogue effect now; call once after `new`/`add_objects`, before the first `sync`.
    /// Replaces `attach_live` (no external probe processes).
    pub fn attach_native(&mut self, cfg: native_particles::NativeConfig) -> Result<()> {
        self.native = Some(native_particles::NativeSet::new(cfg, &self.catalogue)?);
        Ok(())
    }
    /// 904: dynamic exp orbs from the 903 timeline (the catalogue must hold `experience_orbs::ORB_BUNDLES`).
    /// The traversal driver advances this recording on its authored 60 Hz timeline.
    pub fn attach_orbs(&mut self, repo: &Path, timeline: &Path) -> Result<()> {
        let tl = experience_orbs::Timeline::load(timeline)?;
        self.orbs = Some(experience_orbs::Orbs::new(repo, &self.catalogue, tl)?);
        Ok(())
    }
    /// Live exp orbs are advanced by the gameplay world clock. `color_variant` as the timeline header (None = default).
    pub fn attach_live_orbs(&mut self, repo: &Path, color_variant: Option<i32>) -> Result<()> {
        let tl = experience_orbs::Timeline { frames: Vec::new(), color_variant, sha256: "live simulation (arrow)".into() };
        self.orbs = Some(experience_orbs::Orbs::new(repo, &self.catalogue, tl)?);
        Ok(())
    }
    /// Draw the flying skulls from live original programs (`live_skull`) instead of the recorded
    /// 168 frames. `recorded_rows`: the recorded owner history rows (frames equal the recordings, flights hold
    /// after 180 frames); false: rows from the owner poses (play mode, no frame limit).
    pub fn attach_skulls_live(&mut self, repo: &Path, recorded_rows: bool) -> Result<()> {
        let rows = if recorded_rows { live_skull::Rows::Recorded(live_skull::recorded_rows(repo)?) } else { live_skull::Rows::Poses };
        self.skulls_live = Some(live_skull::LiveSkulls::new(&repo.join(skull::SKULL_SOURCE), &self.catalogue, rows)?);
        Ok(())
    }
    /// grass package route: [`Self::attach_skulls_live`] with the recorded rows when they are under `repo`,
    /// else the pose rows (a host without recordings). Returns the row choice for the console line.
    pub fn attach_skulls_live_auto(&mut self, repo: &Path) -> Result<&'static str> {
        let (rows, label) = live_skull::rows_or_poses(repo);
        self.skulls_live = Some(live_skull::LiveSkulls::new(&repo.join(skull::SKULL_SOURCE), &self.catalogue, rows)?);
        Ok(label)
    }
    /// 904 orb report (default when not attached).
    /// Diablo skill effect (the catalogue must hold its `diablo::DIABLO_BUNDLES` key).
    pub fn attach_diablo(&mut self, fx: diablo::DiabloFx) {
        self.diablo = Some(fx);
    }
    pub fn diablo_report(&self) -> Option<diablo::DiabloFxReport> {
        self.diablo.as_ref().map(|d| d.report.clone())
    }
    pub fn orbs_report(&self) -> experience_orbs::OrbReport {
        self.orbs.as_ref().map(|o| o.report.clone()).unwrap_or_default()
    }
    /// 899 native simulation report (JSON; a string when not attached).
    pub fn native_report(&self) -> native_particles::NativeReport {
        self.native.as_ref().map(|n| n.report()).unwrap_or_default()
    }
    /// Reference tests only: stop and join every probe simulation; returns the final report.
    #[cfg(test)]
    pub fn shutdown_live(&mut self) -> Option<particle_probe::LiveReport> {
        self.live.as_mut().map(|l| l.shutdown())
    }
    /// Spawn the placements of newly resident windows; despawn evicted ones.
    pub fn sync(&mut self, resident: &BTreeSet<WindowKey>, now: f64, stats: &mut ParticleFrameStats) {
        let gone: Vec<WindowKey> = self.by_window.keys().filter(|w| !resident.contains(w)).copied().collect();
        for w in gone {
            for s in self.by_window.remove(&w).unwrap_or_default() {
                self.instances.remove(&s);
                #[cfg(test)]
                if let Some(l) = &mut self.live {
                    l.stop(s);
                }
                if let Some(n) = &mut self.native {
                    n.stop(s);
                }
                stats.despawned += 1;
            }
        }
        for w in resident {
            if self.by_window.contains_key(w) {
                continue;
            }
            let mut ids = Vec::new();
            for p in self.placements.get(w).map(Vec::as_slice).unwrap_or(&[]) {
                self.serial += 1;
                let effect = &self.catalogue.effects[&p.effect_key()];
                let world = world_f32(p);
                let inst = ParticleInstance { serial: self.serial, window: *w, key: p.effect_key(), world, spawned: now, entity_id: p.id, source: p.source.clone(), owner: self.owners.get(&p.id).cloned(), world_bounds: cull_world_bounds(&effect.bounds, &world) };
                if let Some(n) = &mut self.native {
                    n.ensure_registered(&inst.key, effect.clone());
                    n.start(&inst);
                }
                #[cfg(test)]
                if let (None, Some(l)) = (&self.native, &mut self.live) {
                    l.start(&inst, effect.clone());
                }
                self.instances.insert(self.serial, inst);
                ids.push(self.serial);
                stats.spawned += 1;
            }
            self.by_window.insert(*w, ids);
        }
        stats.resident_instances = self.instances.len();
        if let Some(trace) = &mut self.bench {
            trace.sync(crate::timeline::frame(), now, &self.placements, &self.by_window, &self.instances);
        }
        #[cfg(test)]
        if let Some(l) = &mut self.live {
            l.reap();
            stats.live_processes = l.running();
        }
    }
    /// Tick resident map programs even when the live window cannot present.
    pub fn advance_placements(&mut self, now: f64) {
        if let Some(n) = self.native.as_mut() {
            let mut targets = std::mem::take(&mut self.tick_targets_scratch);
            targets.clear();
            for (&serial, i) in self.instances.range(..experience_orbs::ORB_SERIAL_BASE) {
                targets.push((serial, placement_frame(now, i.spawned)));
            }
            n.advance_sorted(&targets, false);
            self.tick_targets_scratch = targets;
        }
    }
    /// Visible draws at scene time `now` (60 Hz simulation frames since spawn).
    pub fn select(&mut self, now: f64, view: &M4, projection: &M4, stats: &mut ParticleFrameStats) -> Vec<ParticleDraw> {
        let mut out = Vec::with_capacity(self.last_draw_count);
        let mut hold = 0u64;
        #[cfg(test)]
        let mut pending = 0u64;
        if let (Some(n), Ok(iv)) = (self.native.as_mut(), inverse(view)) {
            n.set_eye([iv[12], iv[13], iv[14]]);
            n.set_view(*view);
        }
        use crate::frame_trace::{Slot as TraceSlot, add_since as lap};
        let trace_start = std::time::Instant::now();
        let vp = mat(view, projection);
        let frustum = Frustum::from_vp(&vp);
        let tick_cull = tick_cull_on();
        let mut vis_map = std::mem::take(&mut self.vis_map_scratch);
        let mut tick_targets = std::mem::take(&mut self.tick_targets_scratch);
        vis_map.clear();
        tick_targets.clear();
        for (&serial, i) in self.instances.range(..experience_orbs::ORB_SERIAL_BASE) {
            if frustum.contains_aabb(&i.world_bounds) {
                stats.visible_instances += 1;
                let age = placement_frame(now, i.spawned);
                vis_map.push((serial, age));
                tick_targets.push((serial, age));
                continue;
            }
            stats.culled_instances += 1;
            if !tick_cull
                || frustum.contains_aabb_expanded(&i.world_bounds, TICK_CULL_MARGIN)
                || self.native.as_ref().is_some_and(|n| n.sim_light_exempt(serial, &i.world, &frustum))
            {
                tick_targets.push((serial, placement_frame(now, i.spawned)));
            }
        }
        if let Some(n) = self.native.as_mut() {
            n.advance_sorted(&tick_targets, tick_cull);
        }
        self.tick_targets_scratch = tick_targets;
        lap(TraceSlot::SelAdvanceNs, trace_start);
        let trace_start = std::time::Instant::now();
        if let Some(n) = self.native.as_mut() {
            n.package_visible_sorted(&vis_map);
            let unhandled = n.emit_visible_into(&vis_map, &self.instances, now, &mut out, stats, &mut hold);
            for (serial, age) in unhandled {
                self.emit_non_native_draw(serial, age, &mut out, stats, &mut hold, #[cfg(test)] &mut pending);
            }
        } else {
            for &(serial, age) in &vis_map {
                self.emit_non_native_draw(serial, age, &mut out, stats, &mut hold, #[cfg(test)] &mut pending);
            }
        }
        self.vis_map_scratch = vis_map;
        lap(TraceSlot::SelMapNs, trace_start);
        let trace_start = std::time::Instant::now();
        if let Some(orbs) = &mut self.orbs {
            if let Err(e) = orbs.advance_recording(now, self.orbs_run && !crate::pause::held(), view) {
                if orbs.report.errors.len() < 16 {
                    orbs.report.errors.push(e.to_string());
                }
            }
        }
        // Draw the most recently simulated orb state, including between world ticks.
        if let Some(o) = self.orbs.as_mut().filter(|_| self.orbs_run) {
            let _ = self.instances.split_off(&experience_orbs::ORB_SERIAL_BASE);
            for (inst, recs) in o.draws(&self.catalogue) {
                let serial = inst.serial;
                let f = o.set.get(serial - experience_orbs::ORB_SERIAL_BASE).map(|i| i.frame as usize).unwrap_or(0);
                let vis = frustum.contains_aabb(&inst.world_bounds);
                self.instances.insert(serial, inst);
                if !vis {
                    stats.culled_instances += 1;
                    continue;
                }
                stats.visible_instances += 1;
                for (r, frame) in recs {
                    stats.live_draws += 1;
                    out.push(ParticleDraw { instance: serial, record: r, frame: f, data: Some(frame) });
                }
            }
        }
        lap(TraceSlot::SelOrbsNs, trace_start);
        let trace_start = std::time::Instant::now();
        // Diablo skill effect instances (live frames only).
        if let Some(d) = self.diablo.as_mut() {
            // skills: Diablo's casts (Flame Circle) step by the cast clock too (scene clock without a player).
            if let Err(e) = d.step_at(view, cast::clock(now)) {
                if d.report.errors.len() < 16 {
                    d.report.errors.push(e.to_string());
                }
            }
            for (inst, recs) in d.draws(&self.catalogue) {
                let serial = inst.serial;
                let f = d.frame_of((serial - diablo::DIABLO_SERIAL_BASE) as usize);
                let vis = frustum.contains_aabb(&inst.world_bounds);
                self.instances.insert(serial, inst);
                if !vis {
                    stats.culled_instances += 1;
                    continue;
                }
                stats.visible_instances += 1;
                for (r, frame) in recs {
                    stats.live_draws += 1;
                    out.push(ParticleDraw { instance: serial, record: r, frame: f, data: Some(frame) });
                }
            }
        }
        lap(TraceSlot::SelDiabloNs, trace_start);
        let trace_start = std::time::Instant::now();
        // Sorceress cast missiles (live original programs).
        // skills: cast effects step by the cast clock (viewer dt), not by the frame counter.
        let cast_now = cast::clock(now);
        if outcomes::is_active() {
            outcomes::tick(cast_now);
        }
        // Also when monster missile launches / ends wait (path Seam B); without it they waited for
        // the player's first cast and were drawn late (Andariel's first spray, observed on GPU).
        if !self.casts.is_empty()
            || self.instances.range(cast::CAST_SERIAL_BASE..cast::CAST_SERIAL_BASE << 1).next().is_some()
            || crate::map_monster_missile::pending()
            || crate::classfx::throw::pending() // A queued potion throw
            // Queued launches and impacts only the select drains: nothing else has to be alive for them.
            || crate::classfx::double_throw::model_launches_pending()
            || castapi::trap::monster_model_launches_pending()
            || castapi::state::shatter::pending()
            || castapi::amazon::pending_impacts()
            || crate::classfx::rabies_ticker_pending()
            || crate::classfx::war_cry_presentation::pending()
            || crate::classfx::ring_presentation::pending()
            || crate::classfx::bind_demon_overlay_pending()
            || castapi::modelmissile::has_pending_or_active()
            || cast::druid_ticker_pending()
        {
            cast::select(self, cast_now, view, projection, &frustum, stats, &mut out);
        } else if let Some(actor) = crate::classfx::spirit_aura_overlay::queued_oak_actor() {
            cast::run_tickers(&mut self.casts, cast_now, Some(actor));
        }
        lap(TraceSlot::SelCastsNs, trace_start);
        let trace_start = std::time::Instant::now();
        // Flying skulls (recorded 168 frames, per-frame pickup170 world).
        if !self.skulls.is_empty() || self.instances.range(skull::SKULL_SERIAL_BASE..skull::SKULL_SERIAL_BASE << 1).next().is_some() {
            skull::select(self, view, projection, stats, &mut out);
        }
        lap(TraceSlot::SelSkullsNs, trace_start);
        #[cfg(test)]
        if let Some(l) = &mut self.live {
            l.note(hold, pending);
        }
        #[cfg(not(test))]
        let _ = hold;
        stats.draws = out.len();
        self.last_draw_count = out.len();
        if let Some(trace) = &mut self.bench {
            trace.selected(crate::timeline::frame(), now, &self.instances, self.native.as_ref(), (view, projection), &out);
        }
        vfx::note_frame(out.len());
        out
    }

    fn emit_non_native_draw(
        &self,
        serial: u64,
        age: usize,
        out: &mut Vec<ParticleDraw>,
        stats: &mut ParticleFrameStats,
        hold: &mut u64,
        #[cfg(test)] pending: &mut u64,
    ) {
        let i = &self.instances[&serial];
        let effect = &self.catalogue.effects[&i.key];
        #[cfg(test)]
        if let Some((sources, f)) = self.live.as_ref().and_then(|l| l.sims.get(&i.serial)).map(|sim| {
            let f = age + sim.prewarm;
            (sim.view(f, effect.records.len()).into_iter().enumerate().collect::<Vec<_>>(), f)
        }) {
            for (r, src) in sources {
                match src {
                    live_particles::ParticleSource::Recorded(frame) => {
                        if frame < f {
                            stats.tail_hold_draws += 1;
                            *hold += 1;
                        }
                        if effect.records[r].enabled(frame) {
                            out.push(ParticleDraw { instance: i.serial, record: r, frame, data: None });
                        }
                    }
                    live_particles::ParticleSource::Live { frame, hold: h } => {
                        if h {
                            stats.tail_hold_draws += 1;
                            *hold += 1;
                        }
                        plane_lit::diag(&i.key, r, "select", || format!("live alive {:?} hold {h} f {f}", &frame.sample[304..308]));
                        if frame.sample[304..308] != [0; 4] {
                            stats.live_draws += 1;
                            out.push(ParticleDraw { instance: i.serial, record: r, frame: f, data: Some(frame) });
                        }
                    }
                    live_particles::ParticleSource::Pending => {
                        stats.pending_draws += 1;
                        *pending += 1;
                    }
                }
            }
            return;
        }
        #[cfg(not(test))]
        let _ = hold;
        for (r, rec) in effect.records.iter().enumerate() {
            let n = rec.available();
            if n == 0 {
                continue;
            }
            let frame = age.min(n - 1);
            if age >= n {
                stats.tail_hold_draws += 1;
            }
            if rec.enabled(frame) {
                out.push(ParticleDraw { instance: i.serial, record: r, frame, data: None });
            }
        }
    }
}

// --------------------------------------- VERBATIM product draw helpers ----
// From product recorded_particles_gpu.rs (sha f9d29467...) and
// scene_environment.rs `caller` (sha b3d0b60a...), unchanged semantics.
#[cfg(feature = "map-particles")]
pub mod particle_gpu;
pub mod liquid_billboard;
pub mod liquid; // The cast path's original liquid receiver
#[cfg(feature = "map-particles")]
pub mod stencil_mesh; // Original Diablo_Stencil_Mesh receiver and PopcornStencil terrain-cutout pass
#[cfg(feature = "map-particles")]
pub use d2r_render_scene::map_particles::*;
pub mod live_particles;
pub mod diablo;
pub(crate) mod entity_vfx;
pub use entity_vfx::EntityVfx;
pub mod cast;
pub mod castapi; // castapi: one file per castable skill (registry)
#[allow(dead_code)] // seam API consumed by the family lanes and the cast host
pub(crate) mod generic; // generic: data-driven skill / missile presenter registries
pub mod aura_turn; // aura-turn 1212: the classic aura turn for every tagged aura overlay (D2R_AURA_TURN_ALL=0 off)
pub mod defenders; // Whom a monster's missile hits: players and their minions
pub mod outcomes;
pub mod hitend; // hitend: missile end at a hit, hit-effect host profiles
pub mod enchant; // enchant: Enchant spiral, pvm update context on vfx_enchant (cast hook)
pub mod shrinepair;
pub mod default_mesh;
pub mod buff;
pub mod native_particles;
pub mod cast_decals; // Decal renderers of cast programs (Corpse Explosion blood) -> terrain receiver (D2R_CAST_DECALS=0 off)
pub mod native_decals; // Decal renderers of native programs (fire pools) -> terrain receiver (D2R_NATIVE_DECALS=0 off)
pub mod vis; // Screen-space vis effect (Terror Zone ash; D2R_VIS_SCREEN=0 off)
pub mod rain; // Client weather clock + rain.particles player (A23; D2R_RAIN=0 off)
pub mod batch; // One draw per original renderer for billboard quads (D2R_BATCH=0 off)
pub mod ribbon_batch; // One strip draw for the node segments of a ribbon renderer (D2R_RIBBON_BATCH=0 off)
pub mod pack; // start: one pack file per prepared bundle
pub mod castbg; // castbg (P2): cast effects converted after the first frame
pub mod resume; // A stopped cast conversion resumes at the next start
pub mod castspawn; // Loading-screen gate, kept late load, hero class first
pub mod shared_tsv; // One parse per excel table per load, shared rows
pub mod castclasses; // D2R_CAST_CLASSES, the named classes' cast plans only
pub mod exposure; // Particle frame exposure (VS b10) for the light ball
pub mod flare;
pub mod plane_lit;
pub(crate) mod fastlit_billboard;
pub mod atlasribbon;
pub mod experience_orbs;
pub mod orbpar; // Exp-orb tick and packaging on the worker pool
pub mod skull;
pub mod live_skull;
pub mod standard_body;
#[cfg(feature = "map-viewer")]
pub mod model_ahead;
pub mod vfx;
mod dynamic; // Server object effect instances outside the window lifecycle (world_host::object_fx)
pub mod watch;
#[cfg(test)]
pub mod particle_probe;
#[cfg(all(test, feature = "map-viewer"))]
mod druid_probe; // druid-skills2 census (renderers and live draws of the Druid programs)

#[cfg(test)]
mod tests {
    use super::*;
    /// camp: `axial` corners against the reference controls (scalar path, one particle; inputs and
    /// output corners of verify_out.json, rounded to 6 digits; reference error 2.3e-7).
    /// camp: `viewpos` (mode 1) corners against the reference controls (scalar path, first particle of three verify_out.json cases: no rotation input, per-particle rotation with Size2,
    /// constant rotation). The sin/cos port is checked bit-exact against both native sin/cos paths on 2015
    /// inputs; here a few of its values.
    #[test]
    fn viewpos_matches_reference() {
        let cases: [([f64; 3], [f64; 3], [f64; 2], f64, [[f32; 3]; 4]); 3] = [
            ([-2.0188484227323205, -5.804472528134088, 3.672128091387867], [1.2502724788436161, 1.8429699054069175, -0.720632269692449], [0.5378281874459924; 2], 0.,
                [[1.085717797279358, 1.5272382497787476, -1.3927583694458008], [1.944212555885315, 1.5325074195861816, -0.7446877360343933], [1.4148272275924683, 2.1587016582489014, -0.048506081104278564], [0.5563324689865112, 2.1534323692321777, -0.6965767741203308]]),
            ([-9.909380900280212, -4.279125478751249, -9.916116098731278], [1.420922042795314, -2.9926069207019523, -1.321272455196808], [0.12402906527201395, 0.13791640548236944], 2.271777538107239,
                [[1.3091506958007812, -2.998289108276367, -1.1730774641036987], [1.3924260139465332, -2.809380054473877, -1.3111333847045898], [1.5326933860778809, -2.986924648284912, -1.4694675207138062], [1.449418067932129, -3.1758337020874023, -1.331411600112915]]),
            ([9.628835799839791, -6.085738691062364, -5.476741980434698], [1.5789680851827192, 2.9624337501285014, 0.8474821016806247], [0.6350011284498358; 2], 0.36729305230470466,
                [[1.3820099830627441, 2.34942364692688, 1.4738253355026245], [0.8804112672805786, 2.6845669746398926, 0.3558640480041504], [1.775926113128662, 3.575443983078003, 0.2211388349533081], [2.277524948120117, 3.2403006553649902, 1.3391001224517822]]),
        ];
        for (eye, p, half, angle, want) in cases {
            let (eye, p) = (eye.map(|x| x as f32), p.map(|x| x as f32));
            let (r, u) = viewpos(p, half.map(|x| x as f32), angle as f32, eye).unwrap();
            for (k, (x, y)) in [(-0.5f32, -0.5f32), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].into_iter().enumerate() {
                for i in 0..3 {
                    let got = p[i] + x * r[i] + y * u[i];
                    assert!((got - want[k][i]).abs() < 2e-5, "mode 1 corner {k} axis {i}: {got} vs {}", want[k][i]);
                }
            }
        }
        // Native sin/cos: exact (0, 1) at 0 (the no-rotation path), and its known 9e-4 envelope.
        assert_eq!(sincos(0.), (0., 1.));
        for x in [0.3f32, 1.5707963, -1.2, 4., 100.] {
            let (s, c) = sincos(x);
            assert!((s - x.sin()).abs() < 1e-3 && (c - x.cos()).abs() < 1e-3, "{x}: {s} {c}");
        }
        assert!(viewpos([1., 2., 3.], [1., 1.], 0., [1., 2., 3.]).is_err());
    }
    /// Firewall cases with vertex inputs (32 of 36; the other 4 are the enable/size-path
    /// cases): position, eye, Axis0, Size, native scalar vertices.
    const CAPSULE_CASES: [([f32; 3], [f32; 3], [f32; 3], f32, [[f32; 3]; 6]); 32] = [
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 2.0, 0.0], 0.0, [[1.0, 3.0, 3.0], [1.0, 1.0, 3.0], [1.0, 1.0, 3.0], [1.0, 3.0, 3.0], [1.0, 3.0, 3.0], [1.0, 1.0, 3.0]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 2.0, 0.0], 0.25, [[1.352101445198059, 3.0, 2.9679908752441406], [1.352101445198059, 1.0, 2.9679908752441406], [0.6478985548019409, 1.0, 3.0320091247558594], [0.6478985548019409, 3.0, 3.0320091247558594], [0.9942967891693115, 3.347896099090576, 2.9372646808624268], [1.0057032108306885, 0.6521037817001343, 3.0627353191375732]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 2.0, 0.0], 1.0, [[2.4084057807922363, 3.0, 2.8719630241394043], [2.4084057807922363, 1.0, 2.8719630241394043], [-0.4084056615829468, 1.0, 3.1280369758605957], [-0.4084056615829468, 3.0, 3.1280369758605957], [0.9771871566772461, 4.391584873199463, 2.749058485031128], [1.022812843322754, -0.39158475399017334, 3.250941514968872]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [2.0, 0.0, 0.0], 0.0, [[2.0, 2.0, 3.0], [0.0, 2.0, 3.0], [0.0, 2.0, 3.0], [2.0, 2.0, 3.0], [2.0, 2.0, 3.0], [0.0, 2.0, 3.0]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [2.0, 0.0, 0.0], 0.25, [[2.0, 1.6521494388580322, 3.0632455348968506], [0.0, 1.6521494388580322, 3.0632455348968506], [0.0, 2.3478505611419678, 2.9367544651031494], [2.0, 2.3478505611419678, 2.9367544651031494], [2.3521475791931152, 1.9943656921386719, 2.969011068344116], [-0.35214763879776, 2.005634307861328, 3.030988931655884]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [2.0, 0.0, 0.0], 1.0, [[2.0, 0.6085978746414185, 3.2529821395874023], [0.0, 0.6085978746414185, 3.2529821395874023], [0.0, 3.391402244567871, 2.7470178604125977], [2.0, 3.391402244567871, 2.7470178604125977], [3.40859055519104, 1.9774625301361084, 2.8760440349578857], [-1.40859055519104, 2.0225374698638916, 3.1239559650421143]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 0.0, 2.0], 0.0, [[1.0, 2.0, 4.0], [1.0, 2.0, 2.0], [1.0, 2.0, 2.0], [1.0, 2.0, 4.0], [1.0, 2.0, 4.0], [1.0, 2.0, 2.0]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 0.0, 2.0], 0.25, [[0.6837722063064575, 2.158113956451416, 4.0], [0.6837722063064575, 2.158113956451416, 2.0], [1.3162277936935425, 1.8418861627578735, 2.0], [1.3162277936935425, 1.8418861627578735, 4.0], [0.8450550436973572, 1.6901100873947144, 4.07042932510376], [1.154944896697998, 2.309889793395996, 1.9295704364776611]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 0.0, 2.0], 1.0, [[-0.26491105556488037, 2.632455587387085, 4.0], [-0.26491105556488037, 2.632455587387085, 2.0], [2.26491117477417, 1.367544412612915, 2.0], [2.26491117477417, 1.367544412612915, 4.0], [0.3802201747894287, 0.7604403495788574, 4.2817182540893555], [1.6197798252105713, 3.2395596504211426, 1.718281865119934]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [1.0, 2.0, 3.0], 0.0, [[1.5, 3.0, 4.5], [0.5, 1.0, 1.5], [0.5, 1.0, 1.5], [1.5, 3.0, 4.5], [1.5, 3.0, 4.5], [0.5, 1.0, 1.5]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [1.0, 2.0, 3.0], 0.25, [[1.8162277936935425, 2.841886043548584, 4.5], [0.8162277936935425, 0.8418861031532288, 1.5], [0.1837722361087799, 1.1581138372421265, 1.5], [1.1837722063064575, 3.158113956451416, 4.5], [1.654944896697998, 3.309889793395996, 4.42957067489624], [0.3450550436973572, 0.6901100873947144, 1.5704295635223389]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [1.0, 2.0, 3.0], 1.0, [[2.76491117477417, 2.367544412612915, 4.5], [1.7649110555648804, 0.3675444722175598, 1.5], [-0.7649110555648804, 1.632455587387085, 1.5], [0.23508894443511963, 3.632455587387085, 4.5], [2.1197798252105713, 4.239559650421143, 4.2182817459106445], [-0.11977982521057129, -0.23955965042114258, 1.781718134880066]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 0.0, 0.0], 0.0, [[1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 0.0, 0.0], 0.25, [[1.0063375234603882, 1.652104377746582, 3.0626776218414307], [1.0063375234603882, 1.652104377746582, 3.0626776218414307], [0.993662416934967, 2.347895622253418, 2.9373223781585693], [0.993662416934967, 2.347895622253418, 2.9373223781585693], [1.35209059715271, 2.000626802444458, 2.9678778648376465], [0.64790940284729, 1.999373197555542, 3.0321221351623535]]),
        ([1.0, 2.0, 3.0], [0.0, 0.0, -8.0], [0.0, 0.0, 0.0], 1.0, [[1.0253502130508423, 0.6084175109863281, 3.2507104873657227], [1.0253502130508423, 0.6084175109863281, 3.2507104873657227], [0.9746497869491577, 3.391582489013672, 2.7492895126342773], [0.9746497869491577, 3.391582489013672, 2.7492895126342773], [2.40836238861084, 2.002507209777832, 2.871511220932007], [-0.40836238861083984, 1.9974929094314575, 3.128488779067993]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 2.0, 0.0], 0.0, [[1.0, 3.0, 3.0], [1.0, 1.0, 3.0], [1.0, 1.0, 3.0], [1.0, 3.0, 3.0], [1.0, 3.0, 3.0], [1.0, 1.0, 3.0]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 2.0, 0.0], 0.25, [[1.3478505611419678, 3.0, 3.0632455348968506], [1.3478505611419678, 1.0, 3.0632455348968506], [0.6521494388580322, 1.0, 2.9367544651031494], [0.6521494388580322, 3.0, 2.9367544651031494], [1.0, 3.353553295135498, 3.0], [1.0, 0.6464465856552124, 3.0]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 2.0, 0.0], 1.0, [[2.391402244567871, 3.0, 3.2529821395874023], [2.391402244567871, 1.0, 3.2529821395874023], [-0.3914022445678711, 1.0, 2.7470178604125977], [-0.3914022445678711, 3.0, 2.7470178604125977], [1.0, 4.41421365737915, 3.0], [1.0, -0.4142136573791504, 3.0]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [2.0, 0.0, 0.0], 0.0, [[2.0, 2.0, 3.0], [0.0, 2.0, 3.0], [0.0, 2.0, 3.0], [2.0, 2.0, 3.0], [2.0, 2.0, 3.0], [0.0, 2.0, 3.0]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [2.0, 0.0, 0.0], 0.25, [[2.0, 1.6464465856552124, 3.0], [0.0, 1.6464465856552124, 3.0], [0.0, 2.353553295135498, 3.0], [2.0, 2.353553295135498, 3.0], [2.3478505611419678, 2.0, 3.0632455348968506], [-0.3478505611419678, 2.0, 2.9367544651031494]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [2.0, 0.0, 0.0], 1.0, [[2.0, 0.5857864618301392, 3.0], [0.0, 0.5857864618301392, 3.0], [0.0, 3.4142136573791504, 3.0], [2.0, 3.4142136573791504, 3.0], [3.391402244567871, 2.0, 3.2529821395874023], [-1.391402244567871, 2.0, 2.7470178604125977]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 0.0, 2.0], 0.0, [[1.0, 2.0, 4.0], [1.0, 2.0, 2.0], [1.0, 2.0, 2.0], [1.0, 2.0, 4.0], [1.0, 2.0, 4.0], [1.0, 2.0, 2.0]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 0.0, 2.0], 0.25, [[1.0, 1.6464465856552124, 4.0], [1.0, 1.6464465856552124, 2.0], [1.0, 2.353553295135498, 2.0], [1.0, 2.353553295135498, 4.0], [1.3478505611419678, 2.0, 4.06324577331543], [0.6521494388580322, 2.0, 1.9367544651031494]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 0.0, 2.0], 1.0, [[1.0, 0.5857864618301392, 4.0], [1.0, 0.5857864618301392, 2.0], [1.0, 3.4142136573791504, 2.0], [1.0, 3.4142136573791504, 4.0], [2.391402244567871, 2.0, 4.252982139587402], [-0.3914022445678711, 2.0, 1.747017741203308]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [1.0, 2.0, 3.0], 0.0, [[1.5, 3.0, 4.5], [0.5, 1.0, 1.5], [0.5, 1.0, 1.5], [1.5, 3.0, 4.5], [1.5, 3.0, 4.5], [0.5, 1.0, 1.5]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [1.0, 2.0, 3.0], 0.25, [[1.7769103050231934, 2.7860238552093506, 4.550347328186035], [0.7769103050231934, 0.7860238552093506, 1.5503473281860352], [0.22308966517448425, 1.2139761447906494, 1.4496526718139648], [1.2230896949768066, 3.2139761447906494, 4.449652671813965], [1.7105247974395752, 3.2814502716064453, 4.5382771492004395], [0.2894752621650696, 0.7185498476028442, 1.461722731590271]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [1.0, 2.0, 3.0], 1.0, [[2.6076412200927734, 2.1440954208374023, 4.701389312744141], [1.607641339302063, 0.1440953016281128, 1.7013893127441406], [-0.607641339302063, 1.8559046983718872, 1.2986106872558594], [0.392358660697937, 3.8559045791625977, 4.298610687255859], [2.3420989513397217, 4.125800609588623, 4.653109073638916], [-0.3420989513397217, -0.1258007287979126, 1.346891164779663]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 0.0, 0.0], 0.0, [[1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0], [1.0, 2.0, 3.0]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 0.0, 0.0], 0.25, [[1.0, 1.646446704864502, 3.0], [1.0, 1.646446704864502, 3.0], [1.0, 2.353553295135498, 3.0], [1.0, 2.353553295135498, 3.0], [1.3478505611419678, 2.0, 3.0632455348968506], [0.6521494388580322, 2.0, 2.9367544651031494]]),
        ([1.0, 2.0, 3.0], [3.0, 2.0, -8.0], [0.0, 0.0, 0.0], 1.0, [[1.0, 0.5857865810394287, 3.0], [1.0, 0.5857865810394287, 3.0], [1.0, 3.4142134189605713, 3.0], [1.0, 3.4142134189605713, 3.0], [2.391402244567871, 2.0, 3.2529821395874023], [-0.39140212535858154, 2.0, 2.7470178604125977]]),
        ([0.0, 0.0, 0.0], [0.0, 0.0, -8.0], [0.0, 0.0, 2.0], 0.25, [[0.0, -0.3535533845424652, 1.0], [0.0, -0.3535533845424652, -1.0], [0.0, 0.3535533845424652, -1.0], [0.0, 0.3535533845424652, 1.0], [0.3535533845424652, 0.0, 1.0], [-0.3535533845424652, 0.0, -1.0]]),
        ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 2.0, 0.0], 0.25, [[0.0, 1.0, -0.3535533845424652], [0.0, -1.0, -0.3535533845424652], [0.0, -1.0, 0.3535533845424652], [0.0, 1.0, 0.3535533845424652], [0.0, 1.3535534143447876, 0.0], [0.0, -1.3535534143447876, 0.0]]),
    ];
    /// capsule: the 6 native mode-4 vertices from packaging's capsule template in the rows
    /// [Axis0 | side | up | P] of [`capsule`], against the emulated original (Firewall cases),
    /// including the zero-axis, eye-at-particle and view-parallel-axis cases.
    #[test]
    fn capsule_matches_reference() {
        let part = &crate::prepared::packaging::capsule_part()[0];
        assert_eq!((part.positions.len(), part.indices.as_slice()), (18, &[0, 1, 2, 2, 3, 0, 3, 4, 0, 1, 5, 2][..]));
        for (n, (p, eye, a, s, want)) in CAPSULE_CASES.iter().enumerate() {
            let (side, up) = capsule(*p, *a, *s, *eye).unwrap();
            for (k, w) in want.iter().enumerate() {
                let t = &part.positions[k * 3..k * 3 + 3];
                for i in 0..3 {
                    let got = p[i] + t[0] * a[i] + t[1] * side[i] + t[2] * up[i];
                    assert!((got - w[i]).abs() <= 2e-5 * w[i].abs().max(1.), "case {n} vertex {k} axis {i}: {got} vs native {}", w[i]);
                }
            }
        }
    }
    #[test]
    fn axial_matches_reference() {
        let cases: [(u32, [f32; 3], [f32; 3], [f32; 3], f32, [[f32; 3]; 4]); 2] = [
            (2, [6.628055, -7.099518, 6.557954], [1.285365, 1.631924, -2.954075], [-0.98945, 1.388876, -1.140382], 0.544628,
                [[1.411286, 0.561302, -2.522049], [2.148894, 1.31367, -2.24572], [1.159444, 2.702547, -3.386102], [0.421836, 1.950178, -3.662431]]),
            (3, [3.109042, -1.348676, -6.417527], [0.772793, -0.010015, 2.042975], [-0.745765, -1.240356, 0.818044], 0.812105,
                [[0.72002, 1.639353, 1.35357], [2.168671, 1.08955, 1.840587], [0.825567, -1.659383, 2.732379], [-0.623084, -1.109581, 2.245362]]),
        ];
        for (mode, eye, p, a, s, want) in cases {
            let (r, u) = axial(mode, p, a, s, eye).unwrap();
            // Unit-quad corners v0..v3 = (-,-), (+,-), (+,+), (-,+) half rows (native UVs (0,1), (1,1), (1,0), (0,0)).
            for (k, (x, y)) in [(-0.5f32, -0.5f32), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].into_iter().enumerate() {
                for i in 0..3 {
                    let got = p[i] + x * r[i] + y * u[i];
                    assert!((got - want[k][i]).abs() < 2e-5, "mode {mode} corner {k} axis {i}: {got} vs {}", want[k][i]);
                }
            }
        }
        assert!(axial(1, [0.; 3], [0., 1., 0.], 1., [0., 0., -5.]).is_err());
    }
    fn record_without_frames() -> Arc<ParticleRecord> {
        Arc::new(ParticleRecord {
            part: 0,
            additive: false,
            folder: PathBuf::new(),
            frames: 0,
            container: PathBuf::new(),
            vs: (0, 0, String::new()),
            ps: (0, 0, String::new()),
            material: [0; 112],
            physical: 0,
            store: Arc::default(),
            files: BTreeMap::new(),
            container_bytes: None,
        })
    }
    #[test]
    fn a_placed_effect_without_recorded_frames_draws_nothing_and_does_not_underflow() {
        let key = "data/hd/vfx/particles/test/empty.particles";
        let effect = Arc::new(ParticleEffect {
            key: key.into(),
            bundle: PathBuf::new(),
            duration: 1.,
            bounds: [-0.5, -0.5, 0.25, 0.5, 0.5, 0.75],
            records: vec![record_without_frames()],
            geometry: Vec::new(),
            textures: Vec::new(),
            atlas_tiles: Vec::new(),
            direct_pvm: None,
        });
        let catalogue = Arc::new(Catalogue { effects: BTreeMap::from([(key.to_owned(), effect)]) });
        let mut s = ParticleStreamer::new(catalogue, BTreeMap::new()).unwrap();
        s.instances.insert(1, ParticleInstance {
            serial: 1,
            window: (0, 0),
            key: key.into(),
            world: ident(),
            spawned: 0.,
            entity_id: 1,
            source: "fixture".into(),
            owner: None,
            world_bounds: [-0.5, -0.5, 0.25, 0.5, 0.5, 0.75],
        });
        let mut st = ParticleFrameStats::default();
        let draws = s.select(5., &ident(), &ident(), &mut st);
        assert!(draws.is_empty());
        assert_eq!((st.visible_instances, st.tail_hold_draws), (1, 0));
    }
}

#[cfg(test)]
mod particle_export_tests {
    use super::*;
    // 878b integration: repository root from D2R_ROOT (default: this checkout).
    fn repo() -> std::path::PathBuf {
        std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    #[test]
    fn math_matches_python_reference_shapes() {
        let m: M4 = [2., 0., 0., 0., 0., 4., 0., 0., 0., 0., 8., 0., 1., 2., 3., 1.];
        let i = inverse(&m).unwrap();
        let p = mat(&m, &i);
        for n in 0..16 {
            assert!((p[n] - ident()[n]).abs() < 1e-6);
        }
        assert!(inverse(&[0.; 16]).is_err());
        let r = rotation([0., 0., 0., 1.]);
        assert_eq!(r, ident());
        assert!(norm([0., 0., 0.]).is_err());
        let b = transform_bounds(&[-1., -1., -1., 1., 1., 1.], &translate([10., 0., 5.]));
        assert_eq!(b, [9., -1., 4., 11., 1., 6.]);
    }
    /// The frame-parametric port reproduces every accepted shared_ap particle
    /// bank and stream byte-for-byte (frame 114, 843 camera, row-swapped worlds):
    /// screen-aligned, atlas, source-plane5, vertex-displacement and soft records.
    #[test]
    #[ignore = "reads the local shared_ap contract and 149f2 bundles; CPU only"]
    fn export_reproduces_accepted_shared_banks() {
        let c: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("D2R_SCENE_CONTRACT").expect("D2R_SCENE_CONTRACT: shared_ap SHARED_SCENE_CONTRACTAP")).unwrap()).unwrap();
        let view: M4 = std::array::from_fn(|i| c["camera"]["view_f32"][i].as_f64().unwrap() as f32);
        let projection: M4 = std::array::from_fn(|i| c["camera"]["projection_f32"][i].as_f64().unwrap() as f32);
        let mut n = 0;
        for p in c["particles"].as_array().unwrap() {
            let s = &p["source"];
            let rec = ParticleRecord::load(s["part"].as_u64().unwrap() as u32, s["additive"].as_bool().unwrap(), Path::new(s["actual_folder"].as_str().unwrap())).unwrap();
            let sel = s["selected_frame_bytes"]["offset"].as_u64().unwrap() as usize;
            let mesh = std::fs::read(Path::new(s["actual_folder"].as_str().unwrap()).join("mesh-preview.d12")).unwrap();
            let frame = (sel - (mesh.len() - rec.frames * SAMPLE)) / SAMPLE;
            assert_eq!(frame, 114);
            let w: [f32; 3] = std::array::from_fn(|i| p["world_translation"][i].as_f64().unwrap() as f32);
            let (bank, stream) = export_particles(&rec, frame, &translate(w), &view, &projection).unwrap();
            assert_eq!(hash(&bank[..]), p["bank"]["sha256"].as_str().unwrap(), "bank record {n}");
            assert_eq!(hash(&stream[..]), p["stream"]["sha256"].as_str().unwrap(), "stream record {n}");
            assert_eq!(rec.enabled(frame), p["enabled"].as_bool().unwrap());
            n += 1;
        }
        assert_eq!(n, 41);
    }
    #[test]
    #[ignore = "reads the local 887 bundles and region-5 placements; CPU only"]
    fn placed_effects_stream_cull_and_export() {
        let bytes = std::fs::read(repo().join("artifacts/blood-moor-endless151/pipeline17/region-5/assembly.json")).unwrap();
        let windows: Vec<WindowKey> = ["224-16", "224-32", "240-16", "240-32", "256-16", "256-32", "272-16", "272-32"].iter().map(|w| d2r_map::map_vfx::parse_window(w).unwrap()).collect();
        let index = d2r_map::map_vfx::WindowVfx::build(&bytes, [-1.4142135381698608, 0., -1.4142135381698608], &windows).unwrap();
        let catalogue = Arc::new(Catalogue::load(&repo(), &index.effect_keys()).unwrap());
        assert_eq!(catalogue.effects.len(), 3);
        let records: usize = catalogue.effects.values().map(|e| e.records.len()).sum();
        assert_eq!(records, 4);
        let mut s = ParticleStreamer::new(catalogue.clone(), index.windows.clone()).unwrap();
        let mut st = ParticleFrameStats::default();
        s.sync(&windows[..4].iter().copied().collect(), 0., &mut st);
        assert_eq!((st.spawned, st.resident_instances), (16, 16));
        let mut st = ParticleFrameStats::default();
        s.sync(&windows[2..].iter().copied().collect(), 1., &mut st);
        assert_eq!((st.despawned, st.spawned), (9, 9));
        // Original 843 contract camera focused over window 240-32 (x 2400..2560, z 320..480).
        let cam = std::fs::read(std::env::var("D2R_CONTRACT_CAMERA").expect("D2R_CONTRACT_CAMERA: 843 contract camera.bin")).unwrap();
        let view0: M4 = floats(&cam, 0).unwrap();
        let projection: M4 = floats(&cam, 64).unwrap();
        let mut t = ident();
        for (i, v) in [2480f32 - 118., 0., 400. - 40.].iter().enumerate() {
            t[12 + i] = -v;
        }
        let view = mat(&t, &view0);
        let mut st = ParticleFrameStats::default();
        let draws = s.select(12.5, &view, &projection, &mut st);
        assert!(st.visible_instances > 0 && st.culled_instances > 0, "{st:?}");
        let t0 = std::time::Instant::now();
        for d in &draws {
            let i = &s.instances[&d.instance];
            let rec = &catalogue.effects[&i.key].records[d.record];
            let (bank, stream) = export_particles(rec, d.frame, &i.world, &view, &projection).unwrap();
            assert!(bank.iter().any(|b| *b != 0) && stream.iter().any(|b| *b != 0));
        }
        eprintln!("887 select {st:?}; export {} draws {:.3} ms", draws.len(), t0.elapsed().as_secs_f64() * 1e3);
    }
}

/// 902: NormalBend port checks (CPU).
#[cfg(test)]
mod normal_bend_tests {
    use super::*;
    use d2r_particles::normal_bend::{Corner, billboard};
    fn lit(enabled: u32, factor: f32) -> Vec<u8> {
        let mut b = b"D2LIT001".to_vec();
        for w in [1f32.to_bits(), 3, enabled, factor.to_bits()] {
            b.extend(w.to_le_bytes());
        }
        b
    }
    /// The port frame: local corner attributes times tr3 (rows rr*sc0, up*sc1, nn*sc2 as in export_frame).
    fn effect(k: &Corner, angle: f32, sc: [f32; 3], world: &M4, view: &M4) -> ([f32; 3], [f32; 3]) {
        let inv = inverse(&mat(world, view)).unwrap();
        let a = norm([inv[0], inv[1], inv[2]]).unwrap();
        let b = norm([inv[4], inv[5], inv[6]]).unwrap();
        let (c, s) = ((angle as f64).cos() as f32, (angle as f64).sin() as f32);
        let rr: [f32; 3] = std::array::from_fn(|i| (a[i] as f64 * c as f64 + b[i] as f64 * s as f64) as f32);
        let up: [f32; 3] = std::array::from_fn(|i| (b[i] as f64 * c as f64 - a[i] as f64 * s as f64) as f32);
        let nn = norm(cross(rr, up)).unwrap();
        let f = |v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|j| v[0] * rr[j] * sc[0] + v[1] * up[j] * sc[1] + v[2] * nn[j] * sc[2]) };
        (f(k.normal), f([k.tangent[0], k.tangent[1], k.tangent[2]]))
    }
    /// Gameplay host view (map_terrain OriginalCamera::gameplay: original rotation, z column negated).
    fn gameplay_view() -> M4 {
        crate::map_terrain::OriginalCamera::gameplay([2454.5, 0., 373.6]).unwrap().view
    }
    /// Under the gameplay camera the port's A/B/C are the 901 "tilted" basis (901 derived it from the 887
    /// eye offset; it differs from the original camera rotation by < 1e-3), so the VS-side effect-space
    /// vectors equal the EMULATED native vectors (angle 0.5) within that basis difference.
    /// Exactness against the formula in the port's own basis: `port_frame_is_exact_for_rotated_scaled_worlds`.
    #[test]
    fn gameplay_port_reproduces_reference_vectors() {
        let view = gameplay_view();
        let world = translate([2454.5, 0., 373.6]);
        let sc = [21.066532, 21.066532, 1.];
        let got = normal_bend_corners(&lit(1, 0.5), 0.5, sc, &world, &view).unwrap().unwrap();
        let n = [[0.467_748_34, -0.390_656_83, 0.792_842_15], [0.988_881_7, 0.089_025_56, -0.119_110_75], [0.239_737_18, 0.967_078_2, -0.085_356_63], [-0.281_396_15, 0.487_395_9, 0.826_596_26]];
        let t = [[0.883_493_5, 0.232_543_89, -0.406_648_07], [-0.146_499_6, 0.445_829_4, -0.883_048_1], [0.383_225_56, -0.175_047_67, -0.906_915_9], [0.353_768_26, 0.853_420_97, -0.382_780_25]];
        for i in 0..4 {
            let (en, et) = effect(&got[i], 0.5, sc, &world, &view);
            for c in 0..3 {
                assert!((en[c] - n[i][c]).abs() < 2e-3, "N{i} {en:?} vs {:?}", n[i]);
                assert!((et[c] - t[i][c]).abs() < 2e-3, "T{i} {et:?} vs {:?}", t[i]);
            }
            assert_eq!(got[i].tangent[3], 1.0);
        }
    }
    /// The port is the native formula in the port frame for any basis/scale: VS-side vectors
    /// = billboard(A, B, A x B, f, angle, +1), including the clamp and the unbent path.
    #[test]
    fn port_frame_is_exact_for_rotated_scaled_worlds() {
        let view = gameplay_view();
        let world = mat(&rotation([0.1, 0.7, -0.2, 0.68]), &translate([2400., 3., 400.]));
        for (enabled, f, angle, sc) in [(1, 0.5, 0.3, [21., 21., 1.]), (1, 1.0, -2.0, [3., 7., 2.]), (0, 0.5, 1.1, [5., 5., 1.]), (1, 0.0, 0.0, [1., 1., 1.])] {
            let got = normal_bend_corners(&lit(enabled, f), angle, sc, &world, &view).unwrap().unwrap();
            let mut camera = ExportCamera::new(&world, &view, &view);
            for _ in 0..2 {
                let kept = normal_bend_corners_with_inverse(&lit(enabled, f), angle, sc, || camera.inverse()).unwrap().unwrap();
                for (x, y) in kept.iter().zip(&got) {
                    assert_eq!((x.normal.map(f32::to_bits), x.tangent.map(f32::to_bits)), (y.normal.map(f32::to_bits), y.tangent.map(f32::to_bits)));
                }
            }
            let inv = inverse(&mat(&world, &view)).unwrap();
            let a = norm([inv[0], inv[1], inv[2]]).unwrap();
            let b = norm([inv[4], inv[5], inv[6]]).unwrap();
            let want = billboard(a, b, norm(cross(a, b)).unwrap(), if enabled != 0 { f } else { 0. }, angle, 1.);
            for i in 0..4 {
                let (en, et) = effect(&got[i], angle, sc, &world, &view);
                for c in 0..3 {
                    assert!((en[c] - want[i].normal[c]).abs() < 2e-5 && (et[c] - want[i].tangent[c]).abs() < 2e-5, "case f {f} angle {angle} sc {sc:?} v{i}");
                }
            }
        }
        assert!(normal_bend_corners(&lit(1, 0.5), 0.3, [0., 0., 1.], &world, &view).unwrap().is_none());
    }
    /// C = A x B is the camera row toward the eye (901 tilted C = eye offset direction); the captured
    /// static quad normal (0,0,-1) that 887c fed as ATTR1 maps to -C (away from the eye).
    #[test]
    fn unbent_normal_points_to_the_eye_unlike_the_captured_quad_normal() {
        let view = gameplay_view();
        let world = translate([2454.5, 0., 373.6]);
        let sc = [21.066532, 21.066532, 1.];
        let got = normal_bend_corners(&lit(0, 0.), 0.7, sc, &world, &view).unwrap().unwrap();
        let o = crate::map_terrain::GAMEPLAY_MODE0_OFFSET;
        let l = (o[0] * o[0] + o[1] * o[1] + o[2] * o[2]).sqrt();
        let (n, _) = effect(&got[0], 0.7, sc, &world, &view);
        assert!((n[0] * o[0] + n[1] * o[1] + n[2] * o[2]) / l > 0.9999, "{n:?}");
        let captured = Corner { normal: [0., 0., -1.], tangent: [0.; 4] };
        let (m, _) = effect(&captured, 0.7, sc, &world, &view);
        assert!((m[0] * o[0] + m[1] * o[1] + m[2] * o[2]) / l < -0.9999, "{m:?}");
    }
    /// The placed lit mode-0 records (fog20/0, fogbase/0, fogbase/1) take the bend; mist30/0 (mode 5,
    /// no screen-aligned basis) keeps its VB. VB vertex order = native corner order.
    #[test]
    #[ignore = "reads the local 887 package-lit bundles; CPU only"]
    fn placed_lit_records_take_the_mode0_bend() {
        let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let view = gameplay_view();
        let world = translate([2454.5, 0., 373.6]);
        let mut bent = vec![];
        for (key, part) in [("fx-887fog20", 0), ("fx-887fogbase", 0), ("fx-887fogbase", 1), ("fx-887mist30", 0)] {
            let bundle = root.join("S/particles887/package-lit/bundles").join(key);
            let rec = ParticleRecord::load(part, false, &bundle.join(part.to_string())).unwrap();
            let f = (0..rec.frames).find(|f| rec.enabled(*f)).unwrap();
            let fr = rec.store.frame(f).unwrap();
            let asset = std::fs::read(bundle.join("asset.d12")).unwrap();
            let parts = d2r_particles::playback::read_captured_geometry(&d2r_assets::source::AssetBytes::new("asset.d12", asset)).unwrap();
            let mut vb = host64_to_vfx76(parts[part as usize].vertices64.bytes()).unwrap();
            match record_normal_bend(&rec, &fr, &world, &view).unwrap() {
                Some(c) => {
                    apply_normal_bend(&mut vb, &c).unwrap();
                    bent.push(format!("{key}/{part}"));
                }
                None => assert!(!fr.side.contains_key("screen-aligned.d12")),
            }
        }
        assert_eq!(bent, ["fx-887fog20/0", "fx-887fogbase/0", "fx-887fogbase/1"]);
    }

    #[test]
    fn piece_obj_direct_gate() {
        assert!(piece_obj_direct_for(None));
        assert!(piece_obj_direct_for(Some("1")));
        assert!(!piece_obj_direct_for(Some("0")));
        assert!(!piece_obj_direct_for(Some(" 0 ")));
    }

    #[test]
    fn invalid_soft_depth_sidecars_leave_constants_untouched() {
        let mut files = BTreeMap::new();
        let mut cb = [0u8; BANK];
        let malformed = [b"D2SOFT11".to_vec(), b"D2SOFT11\x00\x00\x40\x40\x00".to_vec(), b"BADMAGIC\x00\x00\x40\x40".to_vec()];
        let invalid = [0.0, -0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::from_bits(1)];
        for bytes in malformed.into_iter().chain(invalid.map(|d| [&b"D2SOFT11"[..], &d.to_le_bytes()].concat())) {
            assert!(soft_depth_values(&bytes).is_none());
            files.insert("source-soft11.d12".to_owned(), Arc::from(bytes));
            assert!(write_soft_depth(&files, [1920, 1080], &mut cb).is_err());
            assert_eq!(cb, [0; BANK]);
        }
    }

    #[test]
    fn live_ribbon_node_export_writes_soft_depth_constants() {
        let mut files = BTreeMap::new();
        files.insert("source-soft11.d12".to_owned(), Arc::from([&b"D2SOFT11"[..], &3.0f32.to_le_bytes()].concat()));
        let rec = ParticleRecord {
            part: 0,
            additive: true,
            folder: PathBuf::from("test-ribbon"),
            frames: 1,
            container: PathBuf::from("test-ribbon").join(enchant::RIBBON_SOURCE),
            vs: (0, 0, String::new()),
            ps: (0, 0, String::new()),
            material: [0u8; 112],
            physical: 0,
            store: Arc::new(ParticleFrameStore { frames: 1, samples: None, sidecars: BTreeMap::new(), lazy: None, first_enabled: Some(0) }),
            files,
            container_bytes: None,
        };
        let mut sample = [0u8; SAMPLE];
        sample[304..308].copy_from_slice(&1u32.to_le_bytes());
        let mut side = BTreeMap::new();
        side.insert(enchant::NODES, SharedBytes::from(vec![0u8; 512 + 4 * 20 + 16]));
        let fr = ParticleFrame { sample, side };
        let id: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let (cb, _) = export_frame_at(&rec, &fr, &id, &id, &id, [1920, 1080]).unwrap();
        let inv_soft = floats::<1>(&cb[..], 1280 + 84).unwrap()[0];
        assert_eq!(inv_soft, (1.0f64 / 3.0f64) as f32, "live ribbon must write PS CB4[5].y = 1/SoftnessDistance");
        let vp = floats::<4>(&cb[..], 2560).unwrap();
        assert_eq!(vp, [0., 0., (1.0f64 / 1920.0) as f32, (1.0f64 / 1080.0) as f32], "live ribbon must write PS CB3[0].zw viewport reciprocals");
        let depth_row = floats::<3>(&cb[..], 1536 + 53 * 16).unwrap();
        assert_eq!(depth_row, [1., 1., 0.], "live ribbon must set PS CB10[53] absolute soft depth decode");

        // Reduced-resolution transparent pass updates viewport reciprocals.
        let (cb_half, _) = export_frame_at(&rec, &fr, &id, &id, &id, [960, 540]).unwrap();
        assert_eq!(floats::<4>(&cb_half[..], 2560).unwrap(), [0., 0., (1.0f64 / 960.0) as f32, (1.0f64 / 540.0) as f32]);

        // Without source-soft11.d12, soft depth constants remain zeroed.
        let mut hard_rec = rec;
        hard_rec.files.remove("source-soft11.d12");
        let (cb_hard, _) = export_frame_at(&hard_rec, &fr, &id, &id, &id, [1920, 1080]).unwrap();
        assert_eq!(floats::<1>(&cb_hard[..], 1280 + 84).unwrap()[0], 0.);
        assert_eq!(floats::<4>(&cb_hard[..], 2560).unwrap(), [0.; 4]);
        assert_eq!(floats::<3>(&cb_hard[..], 1536 + 53 * 16).unwrap(), [0.; 3]);
    }
    #[test]
    fn frustum_cull_margin_and_gate() {
        assert!(tick_cull_for(None));
        assert!(tick_cull_for(Some("1")));
        assert!(!tick_cull_for(Some("0")));
        assert!(!tick_cull_for(Some(" 0 ")));

        let ortho_vp: M4 = [
            1.0 / 50.0, 0.0, 0.0, 0.0,
            0.0, 1.0 / 50.0, 0.0, 0.0,
            0.0, 0.0, 1.0 / 100.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let frustum = Frustum::from_vp(&ortho_vp);
        let visible_box = [-5.0, -5.0, 10.0, 5.0, 5.0, 20.0];
        let edge_box = [52.0, -5.0, 10.0, 56.0, 5.0, 20.0];
        let far_box = [80.0, -5.0, 10.0, 84.0, 5.0, 20.0];
        assert!(frustum.contains_aabb(&visible_box));
        assert!(!frustum.contains_aabb(&edge_box));
        assert!(frustum.contains_aabb_expanded(&edge_box, TICK_CULL_MARGIN));
        assert!(!frustum.contains_aabb_expanded(&far_box, TICK_CULL_MARGIN));
        assert!(frustum.contains_point_radius([100.0, 0.0, 50.0], 64.0));
        assert!(!frustum.contains_point_radius([140.0, 0.0, 50.0], 64.0));

        let view = gameplay_view();
        let proj: M4 = [
            1.0 / 1.777, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 500.0 / 499.0, 1.0,
            0.0, 0.0, -500.0 / 499.0, 0.0,
        ];
        let vp = mat(&view, &proj);
        let persp = Frustum::from_vp(&vp);
        let corners_visible = |b: &[f32; 6]| -> bool {
            let mut m = [true; 6];
            for c in 0..8 {
                let p = [b[if c & 1 == 0 { 0 } else { 3 }], b[if c & 2 == 0 { 1 } else { 4 }], b[if c & 4 == 0 { 2 } else { 5 }]];
                let q = |j: usize| p[0] * vp[j] + p[1] * vp[4 + j] + p[2] * vp[8 + j] + vp[12 + j];
                let (x, y, z, w) = (q(0), q(1), q(2), q(3));
                m[0] &= x < -w;
                m[1] &= x > w;
                m[2] &= y < -w;
                m[3] &= y > w;
                m[4] &= z < 0.0;
                m[5] &= z > w;
            }
            !m.iter().any(|&outside| outside)
        };
        for box_i in [
            [-5.0, -5.0, -5.0, 5.0, 5.0, 5.0],
            [2440.0, -5.0, 360.0, 2460.0, 5.0, 380.0],
            [5000.0, 0.0, 5000.0, 5010.0, 10.0, 5010.0],
            [-500.0, -50.0, -500.0, -490.0, -40.0, -490.0],
        ] {
            assert_eq!(persp.contains_aabb(&box_i), corners_visible(&box_i), "{box_i:?}");
        }
    }

    #[test]
    fn shared_bytes_shares_payload_and_iterates_bytes() {
        let collected: SharedBytes = [1.0f32, 2.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let cloned = collected.clone();
        assert!(SharedBytes::ptr_eq(&collected, &cloned));
        assert_eq!(collected.len(), 8);
        assert_eq!(collected.as_slice(), &*cloned);
        assert_eq!(collected, vec![0, 0, 128, 63, 0, 0, 0, 64]);
        let mut iter = cloned.into_iter();
        assert_eq!(iter.len(), 8);
        assert_eq!(iter.next(), Some(0));
        assert_eq!(iter.next_back(), Some(64));
        let mut out = Vec::new();
        out.extend(collected);
        assert_eq!(out, [0, 0, 128, 63, 0, 0, 0, 64]);
    }
}

#[cfg(test)]
mod model_missile_select_tests {
    use super::*;

    #[test]
    fn select_ticks_queued_model_missile_when_casts_empty() {
        let _guard = castapi::modelmissile::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        castapi::modelmissile::clear_for_test();
        let row = castapi::modelmissile::ModelRow {
            missile: "selectemptybolt".into(),
            entity: "select_bolt".into(),
            model: "data/hd/missiles/select_empty/bolt.model".into(),
            position: [0.0, 2.0, 0.0],
            orientation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            root_override: [0.0, 0.0, 0.0, 1.0],
            do_not_inherit_rotation: false,
            vel: 16,
            range: 25,
        };
        castapi::modelmissile::add_thrown_rows(vec![row.clone()]);
        struct StraightMotion;
        impl castapi::EffectMotion for StraightMotion {
            fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
                ([0.0, 0.0, 10.0 * t], [0.0, 0.0, 1.0])
            }
            fn speed_at(&self, _t: f32) -> f32 {
                10.0
            }
        }
        let mut streamer = ParticleStreamer::new(Arc::new(Catalogue { effects: BTreeMap::new() }), BTreeMap::new()).unwrap();
        assert!(streamer.casts.is_empty());
        assert!(castapi::modelmissile::queue_motion_launch(
            "selectemptybolt",
            [4.0, 0.0, 8.0],
            Arc::new(StraightMotion),
            0.5,
            0.0,
        ));
        let id: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let mut stats = ParticleFrameStats::default();
        let _ = streamer.select(100.0, &id, &id, &mut stats);
        let first: Vec<[f32; 16]> = castapi::modelmissile::worlds()
            .into_iter()
            .filter(|(p, _)| p == &row.model)
            .map(|(_, w)| w)
            .collect();
        assert_eq!(first.len(), 1, "queued model missile must tick immediately even when casts is empty");
        assert!((first[0][12] - 4.0).abs() < 1e-4 && (first[0][13] - 2.0).abs() < 1e-4 && (first[0][14] - 8.0).abs() < 1e-4);

        let _ = streamer.select(100.2, &id, &id, &mut stats);
        let mid: Vec<[f32; 16]> = castapi::modelmissile::worlds()
            .into_iter()
            .filter(|(p, _)| p == &row.model)
            .map(|(_, w)| w)
            .collect();
        assert_eq!(mid.len(), 1, "active model missile must keep advancing while casts remains empty");
        assert!(mid[0][14] > first[0][14] + 1.0);

        let _ = streamer.select(101.0, &id, &id, &mut stats);
        assert!(castapi::modelmissile::worlds().iter().all(|(p, _)| p != &row.model));
        assert!(!castapi::modelmissile::has_pending_or_active());
    }
}
