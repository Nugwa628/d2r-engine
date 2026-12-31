//! formats: render targets in the original's formats.
//!
//! Source: cleanup's STATIC read of the original renderer's target creation and format table.
//! Each target is one switch, ON by default once proven; the switches
//! only pick formats and drop targets nobody reads, they change no shader.
//!
//! 1. Grass visibility (STATIC): the original writes an R32_UINT blade id and an R8G8_UNORM uv, and
//!    has no grass-only normal target (its grass lighting writes the shared view-space normal,
//!    MAIN colour1). The viewer wrote R32Uint + RG32Float + an Rgba16Float grass normal that no
//!    pass reads. With the switch: uv = Rg8Unorm (the visibility PS stores the blade TEXCOORD0.xy
//!    there; the original's UNORM store clamps and rounds it to 8 bits the same way), and the
//!    lighting pipelines get no colour target 1, so the unread normal target, its 4K clear and its
//!    writes go away. Writing the lighting normal into the shared normal target as the original
//!    does is a separate change (it alters what the normal readers see): not done here.
//!
//! 2. Scene normal o1 (STATIC): the original's MAIN colour1 is R8G8B8A8_UNORM. The viewer used
//!    Rgba16Float. Every writer is a translated original program (terrain, Standard, AlphaThreshold,
//!    foliage key-1 / key-4, Clutter, skin, hair, GPU skin, water) whose o1 is the original's encoded
//!    view-space normal (xy * 0.5 + 0.5, z, w in 0..1), so the UNORM store keeps it as the original
//!    does; the readers (ASSAO, reflections) are original programs that bind it as a filterable float
//!    texture, as before. With the switch every pipeline and bundle that writes the opaque pair takes
//!    [`opaque_formats`], and the hosts create o1 with [`scene_normal_format`].
//!
//! 3. Scene colour o0 (STATIC): the original's main colour (and its second colour) is R11G11B10_FLOAT.
//!    The viewer used an Rgba16Float pair. With the switch the HDR pair, every pass that draws into it
//!    (the opaque pair, grass lighting, water, PPR resolve, the weighted resolves, particle additive /
//!    opaque, foliage resolve) and every copy of it (the HdrCopy pool class: particle / foliage resolve
//!    base, PPR / water t43, the display's bloom scene, which the bloom apply and the atmosphere write)
//!    take [`hdr_format`]. No alpha (reads give 1, as the original's readers of R11G11B10 get), no
//!    negatives, 6/6/5 mantissa bits, as the original. With DLSS SR the display input is the SR output
//!    (Rgba16Float storage) and the display chain keeps that format.
//!
//! Off switches: `D2R_TARGET_FORMATS=0` = every target as before; per target
//! `D2R_FORMAT_GRASS=0`, `D2R_FORMAT_NORMAL=0`, `D2R_FORMAT_HDR=0`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static KEEP_BEFORE: AtomicBool = AtomicBool::new(false);

/// Hosts that read targets back in the viewer's former layouts (the foliage research bins, GPU tests that
/// upload or read 8-byte HDR texels) keep every target as before. Call before the first frame.
pub fn keep_before(who: &str) {
    if !KEEP_BEFORE.swap(true, Ordering::SeqCst) {
        println!("formats: every target as before ({who})");
    }
}

fn kept_before() -> bool {
    KEEP_BEFORE.load(Ordering::SeqCst)
}

/// The original's scene normal format (MAIN colour1, R8G8B8A8_UNORM, STATIC).
pub const NORMAL_ORIGINAL: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The viewer's scene normal format before formats.
pub const NORMAL_BEFORE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The original's scene colour format (main colour, R11G11B10_FLOAT, STATIC).
pub const HDR_ORIGINAL: wgpu::TextureFormat = wgpu::TextureFormat::Rg11b10Ufloat;
/// The viewer's scene colour format before formats.
pub const HDR_BEFORE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The original's grass uv format (R8G8_UNORM, STATIC).
pub const GRASS_UV_ORIGINAL: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
/// The viewer's grass uv format before formats.
pub const GRASS_UV_BEFORE: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;

fn off(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("0" | "off" | "false"))
}

/// Pure switch rule: a target is on unless the master or its own variable says off.
pub fn target_on(master: Option<&str>, own: Option<&str>) -> bool {
    !off(master) && !off(own)
}

fn read(own: &str) -> bool {
    let master = std::env::var("D2R_TARGET_FORMATS").ok();
    let mine = std::env::var(own).ok();
    target_on(master.as_deref(), mine.as_deref())
}

/// Grass visibility targets in the original's formats (and no unread grass normal target).
pub fn grass() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !kept_before() && *ON.get_or_init(|| {
        let on = read("D2R_FORMAT_GRASS");
        println!(
            "formats grass: {} (uv {:?}, grass normal target {}; off D2R_FORMAT_GRASS=0 or D2R_TARGET_FORMATS=0)",
            if on { "original" } else { "before" },
            grass_uv_format_for(on),
            if on { "none" } else { "Rgba16Float" }
        );
        on
    })
}

/// Scene normal o1 in the original's format.
pub fn normal() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !kept_before() && *ON.get_or_init(|| {
        let on = read("D2R_FORMAT_NORMAL");
        println!(
            "formats normal: {} (o1 {:?}; off D2R_FORMAT_NORMAL=0 or D2R_TARGET_FORMATS=0)",
            if on { "original" } else { "before" },
            scene_normal_format_for(on)
        );
        on
    })
}

/// The scene normal o1 format for a switch state.
pub fn scene_normal_format_for(on: bool) -> wgpu::TextureFormat {
    if on { NORMAL_ORIGINAL } else { NORMAL_BEFORE }
}

/// The scene normal o1 format in use (target creation, pipelines, bundles).
pub fn scene_normal_format() -> wgpu::TextureFormat {
    scene_normal_format_for(normal())
}

/// Scene colour o0 (the HDR pair and its copies) in the original's format.
pub fn hdr() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    !kept_before() && *ON.get_or_init(|| {
        let on = read("D2R_FORMAT_HDR");
        println!(
            "formats hdr: {} (o0 {:?}; off D2R_FORMAT_HDR=0 or D2R_TARGET_FORMATS=0)",
            if on { "original" } else { "before" },
            hdr_format_for(on)
        );
        on
    })
}

/// The scene colour o0 format for a switch state.
pub fn hdr_format_for(on: bool) -> wgpu::TextureFormat {
    if on { HDR_ORIGINAL } else { HDR_BEFORE }
}

/// The scene colour o0 format in use (the HDR pair, the passes drawing into it, its copies).
pub fn hdr_format() -> wgpu::TextureFormat {
    hdr_format_for(hdr())
}

/// The opaque passes' colour targets in attachment order: HDR o0, normal o1.
pub fn opaque_formats() -> [wgpu::TextureFormat; 2] {
    [hdr_format(), scene_normal_format()]
}

/// The grass uv target format for a switch state.
pub fn grass_uv_format_for(on: bool) -> wgpu::TextureFormat {
    if on { GRASS_UV_ORIGINAL } else { GRASS_UV_BEFORE }
}

/// The grass uv target format in use.
pub fn grass_uv_format() -> wgpu::TextureFormat {
    grass_uv_format_for(grass())
}

/// Whether the grass lighting still gets its own normal target (only with the switch off).
pub fn grass_normal_target() -> bool {
    !grass()
}

/// Bytes per pixel the grass visibility + lighting targets cost (written and cleared each frame).
pub fn grass_target_bytes_per_pixel(on: bool) -> u32 {
    let id = 4;
    let uv = if on { 2 } else { 8 };
    let normal = if on { 0 } else { 8 };
    id + uv + normal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_switch_rule() {
        assert!(target_on(None, None));
        assert!(target_on(Some("1"), None));
        assert!(!target_on(Some("0"), None));
        assert!(!target_on(None, Some("0")));
        assert!(!target_on(Some("1"), Some("off")));
        assert!(!target_on(Some(" false "), Some("1")));
    }

    #[test]
    fn formats_grass_formats_are_the_original() {
        assert_eq!(grass_uv_format_for(true), wgpu::TextureFormat::Rg8Unorm);
        assert_eq!(grass_uv_format_for(false), wgpu::TextureFormat::Rg32Float);
        // 20 B against the original's 6 B per pixel (id 4 + uv 2, no grass normal).
        assert_eq!(grass_target_bytes_per_pixel(false), 20);
        assert_eq!(grass_target_bytes_per_pixel(true), 6);
    }

    #[test]
    fn formats_normal_format_is_the_original() {
        assert_eq!(scene_normal_format_for(true), wgpu::TextureFormat::Rgba8Unorm);
        assert_eq!(scene_normal_format_for(false), wgpu::TextureFormat::Rgba16Float);
        // ASSAO and the reflections bind o1 as a filterable float texture; o1 is a plain colour target.
        for f in [NORMAL_ORIGINAL, NORMAL_BEFORE] {
            assert!(matches!(f.sample_type(None, None), Some(wgpu::TextureSampleType::Float { filterable: true })), "{f:?}");
            assert!(f.has_color_aspect() && !f.has_srgb_suffix(), "{f:?}");
        }
        // 8 -> 4 bytes per pixel.
        assert_eq!(NORMAL_ORIGINAL.block_copy_size(None), Some(4));
        assert_eq!(NORMAL_BEFORE.block_copy_size(None), Some(8));
    }


    #[test]
    fn formats_grass_uv_is_filterable_float_like_before() {
        // The lighting layout binds t11 as a filterable float texture: the new format must keep that.
        for f in [GRASS_UV_ORIGINAL, GRASS_UV_BEFORE] {
            assert!(matches!(f.sample_type(None, None), Some(wgpu::TextureSampleType::Float { .. })), "{f:?}");
        }
        assert!(matches!(GRASS_UV_ORIGINAL.sample_type(None, None), Some(wgpu::TextureSampleType::Float { filterable: true })));
    }
}
