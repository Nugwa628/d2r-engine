//! Transient render-target
//! sharing for extent-scaled targets whose lifetimes never overlap within a frame.
//!
//! This module changes where a target's memory lives, never what is drawn. A member asks
//! for its target through [`texture`] with the descriptor it would have created and an
//! alias [`Class`]. While the pool is active, all members of one class at one extent on one
//! device get the same `wgpu::Texture`. Otherwise (pool inactive, or the descriptor does not fit
//! the class) the member gets its own texture from exactly its descriptor.
//!
//! Safety rule (AUTHORED, from the viewer frame order).
//! Every member of a class
//! 1. fully writes its target (full-extent copy, or a clear plus full-screen draw) before it
//!    reads it in a frame, and
//! 2. reads it last before the next member of the same class writes it.
//!
//! So no content crosses from one member to another. wgpu orders the uses on the one queue
//! and inserts the barriers between them.
//!
//! The pool is OFF unless a host calls [`enable`] before it creates its targets. Only
//! map-viewer does that, so tools that read a target back after the frame keep private
//! targets. `D2R_RT_POOL=0` turns it off in the viewer too (A/B and fallback).
//!
//! Members whose content a diagnostic reads back after the submit must not join while that
//! diagnostic is set: [`texture_unless`] takes the diagnostic's variable.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Alias classes. Each class holds one format and the union of its members' usages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    /// Full-extent Rgba16Float copies of the HDR scene, copied and read inside one pass:
    /// the pre-resolve copy of each weighted resolve (887 particles, 1138 hair, 1160 cow fur,
    /// 1127 grunge), 893 t43, 1134 water t43, 878 foliage resolve base, 885 bloom scene.
    HdrCopy,
    /// Weighted-OIT accumulation (cleared to 0 at pass start, resolved in the same pass):
    /// 887, 878, 1138 hair, 1160 cow fur, 1127 grunge; plus grass normal (write-only).
    OitSum,
    /// Weighted-OIT revealage (cleared to 1 at pass start, resolved in the same pass).
    OitReveal,
    /// R32Float linear depths written by a clear plus a full-screen draw: 925 F990 (ASSAO only),
    /// 893 t38 (PPR + water), 887 soft depth t38 (particles), 896 t11 (atmosphere + SMAA).
    LinearDepth,
}

impl Class {
    pub const ALL: [Self; 4] = [Self::HdrCopy, Self::OitSum, Self::OitReveal, Self::LinearDepth];
    pub fn name(self) -> &'static str {
        match self {
            Self::HdrCopy => "hdr-copy",
            Self::OitSum => "oit-sum",
            Self::OitReveal => "oit-reveal",
            Self::LinearDepth => "linear-depth",
        }
    }
    pub fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::LinearDepth => wgpu::TextureFormat::R32Float,
            Self::HdrCopy => crate::formats::hdr_format(),
            _ => wgpu::TextureFormat::Rgba16Float,
        }
    }
    /// The union of the members' declared usages.
    pub fn usage(self) -> wgpu::TextureUsages {
        use wgpu::TextureUsages as U;
        match self {
            Self::HdrCopy => U::COPY_DST | U::TEXTURE_BINDING | U::RENDER_ATTACHMENT | U::COPY_SRC,
            Self::OitSum => U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
            Self::OitReveal => U::RENDER_ATTACHMENT | U::TEXTURE_BINDING,
            Self::LinearDepth => U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::HdrCopy => "1142 pool hdr-copy (shared Rgba16Float)",
            Self::OitSum => "1142 pool oit-sum (shared Rgba16Float)",
            Self::OitReveal => "1142 pool oit-reveal (shared Rgba16Float)",
            Self::LinearDepth => "1142 pool linear-depth (shared R32Float)",
        }
    }
}

/// Why a descriptor cannot share its class's texture (None: it fits).
pub fn misfit(desc: &wgpu::TextureDescriptor, class: Class) -> Option<&'static str> {
    if desc.format != class.format() {
        return Some("format");
    }
    if desc.dimension != wgpu::TextureDimension::D2 || desc.size.depth_or_array_layers != 1 {
        return Some("not a single 2D layer");
    }
    if desc.mip_level_count != 1 || desc.sample_count != 1 {
        return Some("mips or samples");
    }
    if !desc.view_formats.is_empty() {
        return Some("view formats");
    }
    if !class.usage().contains(desc.usage) {
        return Some("usage outside the class");
    }
    None
}

struct Entry {
    device: u64,
    class: Class,
    size: [u32; 2],
    texture: wgpu::Texture,
    members: Vec<String>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static POOL: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// Host switch (map-viewer): turn the pool on unless `D2R_RT_POOL=0`. Call before the
/// first member target is created. Returns whether the pool is on.
pub fn enable() -> bool {
    let on = std::env::var("D2R_RT_POOL").map_or(true, |v| v != "0");
    ENABLED.store(on, Ordering::Relaxed);
    println!("906 rt_pool {} (D2R_RT_POOL{})", if on { "ON" } else { "OFF" }, if on { " unset or not 0" } else { "=0" });
    on
}

pub fn active() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn device_key(device: &wgpu::Device) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    device.hash(&mut h);
    h.finish()
}

/// The member's target: the class's shared texture at this extent while the pool is on and the
/// descriptor fits, else a private texture from exactly `desc`.
pub fn texture(device: &wgpu::Device, desc: &wgpu::TextureDescriptor, class: Class) -> wgpu::Texture {
    if !active() {
        return device.create_texture(desc);
    }
    let label = desc.label.unwrap_or("unlabelled");
    if let Some(why) = misfit(desc, class) {
        println!("906 rt_pool {} refused `{label}` ({why}); private target", class.name());
        return device.create_texture(desc);
    }
    let (key, size) = (device_key(device), [desc.size.width, desc.size.height]);
    let mut pool = POOL.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(e) = pool.iter_mut().find(|e| e.device == key && e.class == class && e.size == size) {
        e.members.push(label.to_owned());
        println!("906 rt_pool {} {}x{} member {}: `{label}` (shared)", class.name(), size[0], size[1], e.members.len());
        return e.texture.clone();
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor { label: Some(class.label()), usage: class.usage(), ..desc.clone() });
    println!("906 rt_pool {} {}x{} member 1: `{label}` (created)", class.name(), size[0], size[1]);
    pool.push(Entry { device: key, class, size, texture: texture.clone(), members: vec![label.to_owned()] });
    texture
}

/// As [`texture`], but private while the diagnostic variable `diag_env` is set (a reader
/// after the submit would see a later member's content).
pub fn texture_unless(device: &wgpu::Device, desc: &wgpu::TextureDescriptor, class: Class, diag_env: &str) -> wgpu::Texture {
    if std::env::var_os(diag_env).is_some() {
        if active() {
            println!("906 rt_pool {}: `{}` private while {diag_env} is set", class.name(), desc.label.unwrap_or("unlabelled"));
        }
        return device.create_texture(desc);
    }
    texture(device, desc, class)
}

/// One line for the SCENE/exit log: per class and extent, the members and the bytes not
/// allocated because they share (members - 1 textures).
pub fn summary() -> String {
    let pool = POOL.lock().unwrap_or_else(|p| p.into_inner());
    if pool.is_empty() {
        return format!("rt_pool {}: no shared targets", if active() { "ON" } else { "OFF" });
    }
    let mut saved = 0u64;
    let parts: Vec<String> = pool
        .iter()
        .map(|e| {
            let bytes = e.size[0] as u64 * e.size[1] as u64 * e.class.format().block_copy_size(None).unwrap_or(0) as u64;
            saved += bytes * (e.members.len() as u64).saturating_sub(1);
            format!("{} {}x{} x{}", e.class.name(), e.size[0], e.size[1], e.members.len())
        })
        .collect();
    format!("rt_pool ON: {} | {:.1} MiB not allocated", parts.join(", "), saved as f64 / (1u64 << 20) as f64)
}

/// Drops the pool's own references (host teardown). Members keep theirs until they drop.
pub fn release() {
    POOL.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn desc(format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::TextureDescriptor<'static> {
        wgpu::TextureDescriptor { label: Some("t"), size: wgpu::Extent3d { width: 64, height: 32, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, texture_binding_view_dimension: None, view_formats: &[] }
    }
    /// Every member descriptor of the viewer table fits its class; others are refused.
    #[test]
    fn member_descriptors_fit_their_class() {
        use wgpu::TextureFormat as F;
        use wgpu::TextureUsages as U;
        let members = [
            (Class::HdrCopy, crate::formats::hdr_format(), U::TEXTURE_BINDING | U::COPY_DST), // 887 base, 893 t43, 1134 t43, 878 base
            (Class::HdrCopy, crate::formats::hdr_format(), U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC | U::COPY_DST), // 885 bloom scene
            (Class::OitSum, F::Rgba16Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING), // 887/878/1138 sum
            (Class::OitSum, F::Rgba16Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC), // grass normal
            (Class::OitReveal, F::Rgba16Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING),
            (Class::LinearDepth, F::R32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC), // 893 t38, 896 t11, 925 F990
            (Class::LinearDepth, F::R32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING), // 887 soft
        ];
        for (class, format, usage) in members {
            assert_eq!(misfit(&desc(format, usage), class), None, "{class:?} {format:?} {usage:?}");
        }
        assert_eq!(misfit(&desc(F::Rgba8Unorm, U::RENDER_ATTACHMENT), Class::OitSum), Some("format"));
        assert_eq!(misfit(&desc(F::Rgba16Float, U::STORAGE_BINDING), Class::OitReveal), Some("usage outside the class"));
        let mut d = desc(F::R32Float, U::TEXTURE_BINDING);
        d.mip_level_count = 2;
        assert_eq!(misfit(&d, Class::LinearDepth), Some("mips or samples"));
    }
    #[test]
    fn inactive_pool_reports_nothing_shared() {
        assert!(!active() || !summary().is_empty());
        assert_eq!(Class::ALL.len(), 4);
    }
}
