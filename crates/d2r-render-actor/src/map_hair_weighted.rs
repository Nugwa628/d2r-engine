//! The player hair's weighted (order-independent) pass, pass key 0x2, and its
//! transparent resolve, in the map host (viewer `--play`).
//!
//! Source evidence (labelled):
//! - program: `vs_models_v`-4 + `ps_hair_p`-7 (HairWeighted7, DXBC 7c2cd8ea), the actor177
//!   pair; PS7 returns accumulation 0 / reveal (1,1,1,0) when the albedo alpha is >= 0.5 or
//!   <= 0, so only the 0 < alpha < 0.5 texels (strand tips, brows, lashes) contribute, with
//!   opacity 2*alpha (CPU reading of the retained PS7 text; hair coverage algebra);
//! - pass state (hair/hair pass-state proof): depth GREATER, depth write off, cull none;
//!   RT0 ONE+ONE colour and alpha; RT1 colour ZERO+SRC_COLOR, alpha ZERO+INV_SRC_ALPHA, ADD;
//! - t42: the ASSAO factor target (map_assao `ao_view`, "t42 of the original alpha-blended
//!   foliage / hair"), sampled through s1;
//! - resolve: the original `vs/ps_transparent_resolve`-0 pair translated from the installed
//!   game (resolve_translate), drawn by `WeightedResolve` (accum t11, reveal t12).
//!
//! Host policies (receipt, never presented as native):
//! - the hair has its own accumulation/reveal targets and its own resolve right after its
//!   weighted draws; whether the game shares one OIT target set with other weighted families
//!   (foliage, particles) and where the pass sits in the frame is UNRESOLVED;
//! - the weighted pass runs after the host ASSAO (t42 must exist) and before the particles.
use crate::{Error, Result};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map hair weighted: {}", s.to_string()))
}

/// RT0 accumulation / RT1 reveal colour targets of pass 0x2 (hair pass-state proof).
pub fn weighted_targets() -> [Option<wgpu::ColorTargetState>; 2] {
    let one = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    let colour = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
    let alpha = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let f = wgpu::TextureFormat::Rgba16Float;
    [
        Some(wgpu::ColorTargetState { format: f, blend: Some(wgpu::BlendState { color: one, alpha: one }), write_mask: wgpu::ColorWrites::ALL }),
        Some(wgpu::ColorTargetState { format: f, blend: Some(wgpu::BlendState { color: colour, alpha }), write_mask: wgpu::ColorWrites::ALL }),
    ]
}

/// The original resolve pair as WGSL in the resolve09 binding layout: the first-start prepared
/// entry, else the installed DXBC translated now. No stored fallback text: without the
/// installed game the weighted hair is withheld (`Err` = reason).
#[cfg(feature = "map-particles")]
pub fn resolve_wgsl() -> std::result::Result<(String, String, String), String> {
    use crate::resolve_translate as t;
    if let Some(e) = d2r_assets::prepared::get("resolve-wgsl") {
        let rd = |n: &str| e.read_to_string(n).map_err(|x| format!("{n}: {}", x.0));
        return Ok((rd(t::OUT_FILES[0])?, rd(t::OUT_FILES[1])?, format!("prepared at first start ({})", e.dir.display())));
    }
    let g = d2r_assets::gamefiles::active().ok_or("unresolved input: installed resolve pair (GameFiles inactive)")?;
    let rd = |rel: &str| g.read(rel).map_err(|x| format!("unresolved input: {rel} ({})", x.0));
    let dxbc = t::dxbc_from_containers(&rd(t::VS_BIN)?, &rd(t::PS_BIN)?)?;
    let notes = t::version_notes(&dxbc);
    for n in &notes {
        eprintln!("{n}");
    }
    let [(_, v), (_, f)] = t::translate(&dxbc)?.files;
    Ok((v, f, format!("translated at start from the installed game{}", if notes.is_empty() { String::new() } else { format!(" ({} version notes)", notes.len()) })))
}

/// Accumulation + reveal targets at the HDR extent and the original resolve over them.
#[cfg(feature = "map-particles")]
pub struct WeightedTargets {
    _sum: wgpu::Texture,
    _reveal: wgpu::Texture,
    pub sum_view: wgpu::TextureView,
    pub reveal_view: wgpu::TextureView,
    pub resolve: crate::map_particles::weighted::WeightedResolve,
    pub extent: [u32; 2],
    pub source: String,
}
#[cfg(feature = "map-particles")]
impl WeightedTargets {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2], program: (&str, &str, &str)) -> Result<Self> {
        Self::allocate(device, queue, extent, program, false)
    }

    /// Keeps the resolved transmission available to a subsequent background composite.
    pub(crate) fn with_retained_reveal(device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2], program: (&str, &str, &str)) -> Result<Self> {
        Self::allocate(device, queue, extent, program, true)
    }

    fn allocate(device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2], (vs, ps, source): (&str, &str, &str), retain: bool) -> Result<Self> {
        let target = |label: &str, class| {
            let desc = wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            };
            if retain && class == crate::rt_pool::Class::OitReveal {
                device.create_texture(&desc)
            } else {
                crate::rt_pool::texture(device, &desc, class)
            }
        };
        let sum = target("1138 hair weighted accumulation (RT0)", crate::rt_pool::Class::OitSum);
        let reveal = target("1138 hair weighted reveal (RT1)", crate::rt_pool::Class::OitReveal);
        let sum_view = sum.create_view(&Default::default());
        let reveal_view = reveal.create_view(&Default::default());
        let resolve = crate::map_particles::weighted::WeightedResolve::prepare_at(device, queue, (vs, ps), "1138 hair original transparent resolve0", &sum_view, &reveal_view, extent).map_err(bad)?;
        Ok(Self { _sum: sum, _reveal: reveal, sum_view, reveal_view, resolve, extent, source: source.into() })
    }
}

#[cfg(all(test, feature = "map-particles"))]
mod tests {
    use super::*;
    /// The pass 0x2 blend states equal the particle weighted states (same weighted-blend
    /// proof) and the hair pass-state proof values.
    #[test]
    fn weighted_states_match_the_pass_state_proof() {
        let t = weighted_targets();
        let p = crate::map_particles::weighted::particle_color_targets(crate::map_particles::weighted::ParticlePass::Weighted);
        assert_eq!(t.to_vec(), p);
    }
}
