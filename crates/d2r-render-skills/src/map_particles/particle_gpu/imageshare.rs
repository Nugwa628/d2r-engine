//! imageshare (perfb PF4 proposal, integrated by hitch): opt-in reuse of immutable particle
//! images between the separate `SharedResources` caches of one wgpu device.
//!
//! - **Switch.** `D2R_PARTICLE_IMAGE_SHARE=1` turns it on. Unset (default): every `SharedResources` uploads its
//!   own copy, as before. The proposal defaulted to on; this integration keeps the default unchanged until
//!   a binary run qualifies it.
//! - **Why.** A Bestiary preview core, the deferred cast builder and castbg's late builder each start
//!   from their own `SharedResources`. Without the registry, an image that another live cache already holds is
//!   decoded and uploaded again: same texels, a second GPU copy.
//! - **What is shared.** Only the two immutable, content-keyed kinds:
//!   - single-mip PNG images: key = SHA-256 of the PNG file. `decode_texture_pixels` is deterministic, so the key fixes
//!     the texels, the extent, `Rgba8Unorm` and the single mip;
//!   - sorccold stored levels: the cache key `levels:{tag}:{sha256(level 0)}` hashes level 0 only.
//!     The registry key therefore adds a digest of every level's extent and texels ([`levels_key`]). The tag
//!     fixes the view format.
//!
//!   Native mesh materials (keyed by path, not content) are not shared.
//! - **Checks on every hit:**
//!   - device: the image's own `wgpu::Device` (wgpu 30 compares devices by their wgpu-core id, index and
//!     epoch) must equal the caller's;
//!   - format and mip layout: the view key (view format, mip count) and the texture extent must equal what
//!     the caller would create.
//!
//!   A mismatch is a miss: the caller uploads its own copy.
//! - **Lifetime.** The registry holds `Weak` references only and never extends an image's or a device's
//!   lifetime. Each image carries its device (its texture already keeps the device alive). Dead entries
//!   are pruned on every registration.
//! - **Mutation.** Images are written once, at creation (`write_texture` before the `Arc` is shared), and never
//!   again, so a reused image is identical to a fresh upload of the same key.
use super::{ParticleImage, SharedResources, view_key};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

pub const ENV: &str = "D2R_PARTICLE_IMAGE_SHARE";

/// loadperf Report 89: share and retain immutable start-particle textures across worlds on
/// `keepdev` so act changes reuse all ~189 live start images instead of re-uploading them
/// (~420–432 ms/act). Off: `D2R_START_IMAGE_SHARE=0`.
pub const START_IMAGE_SHARE_ENV: &str = "D2R_START_IMAGE_SHARE";
pub fn start_image_share_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(START_IMAGE_SHARE_ENV).map_or(true, |v| v.trim() != "0"))
}

static IMAGES: Mutex<BTreeMap<String, Vec<Weak<ParticleImage>>>> = Mutex::new(BTreeMap::new());

/// `true` only when `D2R_PARTICLE_IMAGE_SHARE=1` (read once), or on a thread that [`late_share`] marked.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).is_ok_and(|v| v == "1")) || LATE.with(|c| c.get())
}

// The late cast stream's thread shares its images
// through this registry (the same checks: device, format, mips, extent), and its images stay alive on the kept
// device between worlds ([`keep`]); the next world's late stream finds them. Other caches keep the 1248 default.
thread_local! {
    static LATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// The images the last late cast stream created or reused, kept for the next world on the same device.
static KEPT: Mutex<Vec<Arc<ParticleImage>>> = Mutex::new(Vec::new());
/// loadperf Report 89: start-particle images kept across worlds on a long-lived device.
static KEPT_START: Mutex<Vec<Arc<ParticleImage>>> = Mutex::new(Vec::new());
/// Marks the calling thread (the late cast stream) as sharing its images.
pub(super) fn late_share(on: bool) {
    LATE.with(|c| c.set(on));
}
/// Scoped RAII guard enabling `imageshare` on the current thread (restores prior state on drop).
pub(super) struct StartShareGuard(bool);
impl StartShareGuard {
    pub(super) fn enter(on: bool) -> Self {
        let prev = LATE.with(|c| c.get());
        if on {
            LATE.with(|c| c.set(true));
        }
        Self(prev)
    }
}
impl Drop for StartShareGuard {
    fn drop(&mut self) {
        LATE.with(|c| c.set(self.0));
    }
}
/// Keeps `images` (they replace the earlier world's list: the reused ones are among them).
#[cfg(feature = "map-viewer")]
pub struct AppImages {
    device: wgpu::Device,
    images: Mutex<Vec<Arc<ParticleImage>>>,
    start_images: Mutex<Vec<Arc<ParticleImage>>>,
}
#[cfg(feature = "map-viewer")]
impl AppImages {
    pub fn new(device:wgpu::Device)->Self{Self{device,images:Default::default(),start_images:Default::default()}}
    fn replace(&self, device:&wgpu::Device, images:Vec<Arc<ParticleImage>>)->Result<(),String>{
        if self.device!=*device || images.iter().any(|i|i.device!=*device){return Err("foreign device in app cast-image retention".into());}
        *self.images.lock().map_err(|_|"app cast-image retention poisoned")?=images;
        Ok(())
    }
    fn add(&self, device: &wgpu::Device, images: Vec<Arc<ParticleImage>>) -> Result<(), String> {
        if self.device != *device || images.iter().any(|i| i.device != *device) {
            return Err("foreign device in app cast-image retention".into());
        }
        merge(&mut *self.images.lock().map_err(|_| "app cast-image retention poisoned")?, images);
        Ok(())
    }
    fn replace_start(&self, device:&wgpu::Device, images:Vec<Arc<ParticleImage>>)->Result<(),String>{
        if self.device!=*device || images.iter().any(|i|i.device!=*device){return Err("foreign device in app start-image retention".into());}
        *self.start_images.lock().map_err(|_|"app start-image retention poisoned")?=images;
        Ok(())
    }
}
pub(super) fn keep(_device:&wgpu::Device, images: Vec<Arc<ParticleImage>>) {
    #[cfg(feature = "map-viewer")]
    if let Some(app)=crate::host_jobs::app_images(){
        if let Err(e)=app.replace(_device,images){crate::host_jobs::record_failure(e);}
        return;
    }
    *KEPT.lock().unwrap_or_else(|p| p.into_inner()) = images;
}
fn merge(kept: &mut Vec<Arc<ParticleImage>>, images: Vec<Arc<ParticleImage>>) {
    for i in images {
        if !kept.iter().any(|k| Arc::ptr_eq(k, &i)) {
            kept.push(i);
        }
    }
}
/// Keeps `images` of a first use beside those of the world's late cast stream, until the next world's stream.
pub(super) fn keep_more(device: &wgpu::Device, images: Vec<Arc<ParticleImage>>) {
    #[cfg(feature = "map-viewer")]
    if let Some(app) = crate::host_jobs::app_images() {
        if let Err(e) = app.add(device, images) {
            crate::host_jobs::record_failure(e);
        }
        return;
    }
    let mut kept = KEPT.lock().unwrap_or_else(|p| p.into_inner());
    if kept.first().is_none_or(|k| k.device == *device) {
        merge(&mut kept, images);
    }
}
/// Retain start-particle images for the next world: on `keepdev` (the app retention) when the host
/// has one, else here until a new device or the next world's start images replace them (as [`keep`]).
pub(super) fn keep_start(_device: &wgpu::Device, images: Vec<Arc<ParticleImage>>) {
    if !start_image_share_on() {
        return;
    }
    #[cfg(feature = "map-viewer")]
    if let Some(app) = crate::host_jobs::app_images() {
        if let Err(e) = app.replace_start(_device, images) {
            crate::host_jobs::record_failure(e);
        }
        return;
    }
    *KEPT_START.lock().unwrap_or_else(|p| p.into_inner()) = images;
}
/// Live registry keys on the long-lived app device, for skipping redundant CASC
/// reads in `read_bcn_parallel` before `prepare_core_scoped` runs.
pub(super) fn live_keys_for_app_device() -> std::collections::HashSet<String> {
    if !start_image_share_on() {
        return std::collections::HashSet::new();
    }
    #[cfg(feature = "map-viewer")]
    if let Some(app) = crate::host_jobs::app_images() {
        let _guard = StartShareGuard::enter(true);
        return live_keys_on(&app.device);
    }
    // Without the app retention: the device of the kept start images (a new device released them).
    let device = KEPT_START.lock().unwrap_or_else(|p| p.into_inner()).first().map(|i| i.device.clone());
    match device {
        Some(d) => {
            let _guard = StartShareGuard::enter(true);
            live_keys_on(&d)
        }
        None => std::collections::HashSet::new(),
    }
}
/// A new device: the kept images of the earlier one go. Returns how many were released.
pub fn release_kept() -> usize {
    let a = std::mem::take(&mut *KEPT.lock().unwrap_or_else(|p| p.into_inner())).len();
    let b = std::mem::take(&mut *KEPT_START.lock().unwrap_or_else(|p| p.into_inner())).len();
    a + b
}

/// What the caller would create for this key: view format, mip count, extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Expect {
    pub view_format: wgpu::TextureFormat,
    pub levels: u32,
    pub width: u32,
    pub height: u32,
}

impl Expect {
    fn accepts(&self, i: &ParticleImage, device: &wgpu::Device) -> bool {
        let size = i._texture.size();
        i.device == *device && i.view_key == view_key(self.view_format, self.levels) && i._texture.mip_level_count() == self.levels && (size.width, size.height, size.depth_or_array_layers) == (self.width, self.height, 1)
    }
}

/// The registry key of stored levels: the cache key plus a digest of every level (extent and texels).
pub(super) fn levels_key(cache_key: &str, levels: &[super::super::default_mesh::Level]) -> String {
    let mut all = Vec::with_capacity(levels.iter().map(|l| l.rgba.len() + 8).sum());
    for l in levels {
        all.extend_from_slice(&l.width.to_le_bytes());
        all.extend_from_slice(&l.height.to_le_bytes());
        all.extend_from_slice(&l.rgba);
    }
    format!("{cache_key}|levels:{}|{}", levels.len(), super::super::hash(&all))
}

/// A live image of `registry_key` on `device` that matches `expect` (off: `None`). When found, `shared`
/// also holds it under `cache_key`.
pub(super) fn find(device: &wgpu::Device, registry_key: &str, expect: Option<Expect>, cache_key: &str, shared: &mut SharedResources) -> Option<Arc<ParticleImage>> {
    if !on() {
        return None;
    }
    let i = {
        let all = IMAGES.lock().unwrap_or_else(|p| p.into_inner());
        all.get(registry_key)?.iter().filter_map(Weak::upgrade).find(|i| i.device == *device && expect.is_none_or(|e| e.accepts(i, device)))?
    };
    shared.images.insert(cache_key.to_string(), i.clone());
    Some(i)
}

/// loadperf Report 88: snapshot of registry keys with a live image on `device`,
/// so `stream` decode-ahead skips CASC reads for direct BCn textures already resident on `device`.
pub(super) fn live_keys_on(device: &wgpu::Device) -> std::collections::HashSet<String> {
    if !on() {
        return std::collections::HashSet::new();
    }
    let all = IMAGES.lock().unwrap_or_else(|p| p.into_inner());
    all.iter()
        .filter_map(|(k, v)| {
            v.iter()
                .filter_map(Weak::upgrade)
                .any(|i| i.device == *device)
                .then(|| k.clone())
        })
        .collect()
}

/// Registers a newly uploaded image (off: nothing).
pub(super) fn register(registry_key: &str, image: &Arc<ParticleImage>) {
    if !on() {
        return;
    }
    let mut all = IMAGES.lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, v| {
        v.retain(|w| w.strong_count() > 0);
        !v.is_empty()
    });
    all.entry(registry_key.to_string()).or_default().push(Arc::downgrade(image));
}

/// The extent in a PNG file's IHDR chunk (the decoder checks the rest; `None`: no PNG header).
pub(super) fn png_extent(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..8)? != b"\x89PNG\r\n\x1a\n" || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let be = |at: usize| bytes.get(at..at + 4).map(|x| u32::from_be_bytes(x.try_into().unwrap()));
    Some((be(16)?, be(20)?))
}

/// The PNG expectation: what `record_gpu` creates for a decoded PNG of this extent.
pub(super) fn png_expect(width: u32, height: u32) -> Expect {
    Expect { view_format: wgpu::TextureFormat::Rgba8Unorm, levels: 1, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::default_mesh::Level;

    #[test]
    fn levels_key_covers_every_level() {
        let a = vec![Level { width: 2, height: 2, rgba: vec![1; 16] }, Level { width: 1, height: 1, rgba: vec![2; 4] }];
        let mut b = a.clone();
        b[1].rgba = vec![3; 4]; // same level 0, other lower level
        let c = vec![a[0].clone()]; // same level 0, fewer levels
        let (ka, kb, kc) = (levels_key("levels:1:x", &a), levels_key("levels:1:x", &b), levels_key("levels:1:x", &c));
        assert!(ka != kb && ka != kc && kb != kc);
        assert_eq!(ka, levels_key("levels:1:x", &a.clone()));
        assert!(ka.starts_with("levels:1:x|levels:2|"));
    }

    #[test]
    fn png_extent_reads_the_header() {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend_from_slice(&300u32.to_be_bytes());
        b.extend_from_slice(&7u32.to_be_bytes());
        assert_eq!(png_extent(&b), Some((300, 7)));
        assert_eq!(png_extent(&b[..20]), None);
        assert_eq!(png_extent(b"GIF89a"), None);
    }

    #[test]
    fn png_expectation_is_one_unorm_level() {
        assert_eq!(png_expect(64, 32), Expect { view_format: wgpu::TextureFormat::Rgba8Unorm, levels: 1, width: 64, height: 32 });
    }

    #[test]
    fn start_image_share_gate_and_guard() {
        assert_eq!(START_IMAGE_SHARE_ENV, "D2R_START_IMAGE_SHARE");
        assert!(start_image_share_on());
        let before = LATE.with(|c| c.get());
        {
            let _g = StartShareGuard::enter(true);
            assert!(on());
        }
        assert_eq!(LATE.with(|c| c.get()), before);
    }
}
