//! diablo D4 (monfx decal plan): the three decal texture arrays the decal receivers sample (t30 RGB, t31 NRM,
//! t32 MISC) and the per-slot upload of the decorated channel textures.
//!
//! Texture array layout and upload order (SOURCE)
//! - Three namespaces, layer capacities 84 / 42 / 252, source format tags 58 / 61 / 63 (DXGI 72 BC1 sRGB, 77 BC3,
//!   80 BC4). Slots come from `d2r_particles::decal_slots` (free list, FNV-1a registry, default alpha first).
//! - Array extent `1 << n` square with `n` mips, n = 9 (`DECAL_ARRAY_LOG2`): 512 x 512, mips 512 .. 2.
//! - Publication: for each pending record, mip 0..n-1, start width / height `1 << n`, halved (min 1) after each mip,
//!   channels in order 0, 1, 2, 4, 5, 6, 3, 7; each copy takes the channel texture's mip into the namespace array at
//!   the slot's layer and that mip. The installed decal channel textures are 512 x 512 with 10 mips (blood decals,
//!   corpse15 sources), so array mip m is texture mip m; the texture's 1 x 1 mip is not copied.
//! HOST POLICY: the arrays are created on first use only (decals ON and a decal present), so the D == 0 path
//! allocates nothing. Sizes: RGB 84 x 512^2 BC1 + NRM 42 x 512^2 BC3 + MISC 252 x 512^2 BC4, 9 mips, about 73 MB VRAM.
use crate::{Result, need};
use d2r_assets::texture::{Format, Texture};
use d2r_particles::decal_slots::{DECAL_ARRAY_LOG2, DecalNamespace, decal_array_shape};

/// Publication order of the eight channel slots (SOURCE).
pub const PUBLISH_ORDER: [usize; 8] = [0, 1, 2, 4, 5, 6, 3, 7];

/// Stored format a namespace array takes (SOURCE tags 58 / 61 / 63).
pub fn namespace_format(ns: DecalNamespace) -> (u32, Format) {
    match ns {
        DecalNamespace::Rgb => (58, Format::Bc1),
        DecalNamespace::Nrm => (61, Format::Bc3),
        DecalNamespace::Misc => (63, Format::Bc4),
    }
}

/// One mip copy of a channel texture into a namespace array: the region bytes (block rows of the top-left
/// `extent` texels of the texture mip, physical block size for mips below 4 x 4), the row pitch and the copy extent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MipCopy {
    pub mip: u32,
    pub bytes: Vec<u8>,
    pub bytes_per_row: u32,
    pub rows: u32,
    /// Copy extent in texels (physical: a multiple of 4).
    pub extent: u32,
}

/// The n mip copies of `tex` into a namespace array (SOURCE publication: mip m of extent `(1 << n) >> m`, min 1).
/// The texture must have the namespace's tag and format, at least n mips, and each mip at least the copied region.
pub fn mip_copies(tex: &Texture, ns: DecalNamespace) -> Result<Vec<MipCopy>> {
    let (tag, format) = namespace_format(ns);
    need(tex.source_format == tag && tex.format == format, "decal channel texture tag / format of its namespace")?;
    let (size, mips) = decal_array_shape();
    need(tex.mips.len() >= mips as usize, "decal channel texture has the array's mip count")?;
    let block = format.block_bytes() as usize;
    let mut out = Vec::with_capacity(mips as usize);
    for m in 0..mips {
        let logical = (size >> m).max(1);
        let src = &tex.mips[m as usize];
        need(src.width >= logical && src.height >= logical, "decal channel mip covers the array region")?;
        let (bx, by) = (logical.div_ceil(4) as usize, logical.div_ceil(4) as usize);
        let pitch = src.width.div_ceil(4) as usize * block;
        need(src.bytes.len() >= pitch * src.height.div_ceil(4) as usize, "decal channel mip bytes")?;
        let mut bytes = Vec::with_capacity(bx * by * block);
        for row in 0..by {
            bytes.extend_from_slice(&src.bytes[row * pitch..row * pitch + bx * block]);
        }
        out.push(MipCopy { mip: m, bytes, bytes_per_row: (bx * block) as u32, rows: by as u32, extent: bx as u32 * 4 });
    }
    Ok(out)
}

#[cfg(feature = "gpu")]
pub use gpu::DecalArrays;

#[cfg(feature = "gpu")]
mod gpu {
    use super::*;
    /// The three namespace arrays (t30 RGB, t31 NRM, t32 MISC) and their 2D-array views.
    /// Clone shares the same textures ( receives_decals: the terrain and model receivers bind one set).
    #[derive(Clone)]
    pub struct DecalArrays {
        pub textures: [wgpu::Texture; 3],
        pub views: [wgpu::TextureView; 3],
    }
    impl DecalArrays {
        pub fn new(device: &wgpu::Device) -> Self {
            let (size, mips) = decal_array_shape();
            let make = |ns: DecalNamespace, label: &'static str| {
                let format = match ns {
                    DecalNamespace::Rgb => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
                    DecalNamespace::Nrm => wgpu::TextureFormat::Bc3RgbaUnorm,
                    DecalNamespace::Misc => wgpu::TextureFormat::Bc4RUnorm,
                };
                let t = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: ns.capacity() },
                    mip_level_count: mips,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                });
                let v = t.create_view(&wgpu::TextureViewDescriptor {
                    label: Some(label),
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    ..Default::default()
                });
                (t, v)
            };
            let (r, rv) = make(DecalNamespace::Rgb, "decal1160 t30 RGB");
            let (n, nv) = make(DecalNamespace::Nrm, "decal1160 t31 NRM");
            let (m, mv) = make(DecalNamespace::Misc, "decal1160 t32 MISC");
            Self { textures: [r, n, m], views: [rv, nv, mv] }
        }
        /// Copies `tex` into layer `slot` of namespace `ns`, mips 0..n-1 (SOURCE publication).
        pub fn upload(&self, queue: &wgpu::Queue, ns: DecalNamespace, slot: u32, tex: &Texture) -> Result<()> {
            need(slot < ns.capacity(), "decal slot inside its namespace")?;
            let target = &self.textures[ns as usize];
            for c in mip_copies(tex, ns)? {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: target,
                        mip_level: c.mip,
                        origin: wgpu::Origin3d { x: 0, y: 0, z: slot },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &c.bytes,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(c.bytes_per_row), rows_per_image: Some(c.rows) },
                    wgpu::Extent3d { width: c.extent, height: c.extent, depth_or_array_layers: 1 },
                );
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_assets::texture::Mip;
    use std::sync::Arc;
    fn tex(tag: u32, format: Format, size: u32, levels: u32) -> Texture {
        let mips = (0..levels)
            .map(|m| {
                let s = (size >> m).max(1);
                let blocks = s.div_ceil(4) as usize;
                let b = format.block_bytes() as usize;
                // Byte value = block row so the region rows can be checked.
                let bytes: Vec<u8> = (0..blocks).flat_map(|r| vec![r as u8; blocks * b]).collect();
                Mip { width: s, height: s, bytes: Arc::from(bytes) }
            })
            .collect();
        Texture { source_format: tag, format, width: size, height: size, mips }
    }
    #[test]
    fn copies_follow_the_publication_shape() {
        assert_eq!(DECAL_ARRAY_LOG2, 9);
        let c = mip_copies(&tex(58, Format::Bc1, 512, 10), DecalNamespace::Rgb).unwrap();
        assert_eq!(c.len(), 9);
        assert_eq!((c[0].extent, c[0].bytes_per_row, c[0].rows, c[0].bytes.len()), (512, 128 * 8, 128, 128 * 128 * 8));
        assert_eq!((c[8].extent, c[8].rows, c[8].bytes.len()), (4, 1, 8), "mip 8 is 2 x 2: one physical block");
        // A larger texture: only the top-left region of each mip, row by row.
        let big = mip_copies(&tex(63, Format::Bc4, 1024, 11), DecalNamespace::Misc).unwrap();
        assert_eq!((big[0].bytes.len(), big[0].bytes[128 * 8 - 1], big[0].bytes[128 * 8]), (128 * 128 * 8, 0, 1));
        // Wrong namespace tag / too few mips / too small are refused.
        assert!(mip_copies(&tex(61, Format::Bc3, 512, 10), DecalNamespace::Rgb).is_err());
        assert!(mip_copies(&tex(61, Format::Bc3, 512, 8), DecalNamespace::Nrm).is_err());
        assert!(mip_copies(&tex(61, Format::Bc3, 256, 9), DecalNamespace::Nrm).is_err());
        assert_eq!(PUBLISH_ORDER, [0, 1, 2, 4, 5, 6, 3, 7]);
    }
}
