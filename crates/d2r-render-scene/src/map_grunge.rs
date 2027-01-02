//! parts 2f: GrungeMaterial ground decals of the streamed windows, drawn by their original
//! weighted pass (public wiki `Model part admission`, section 2f).
//!
//! Source (labelled):
//! - constructor (STATIC): one pass, key 2, `vs_models_v` default +
//!   `ps_grunge_p`; maps from the Standard name table (t10 Albedo / t11 Normal / t12 ORM);
//!   `AlphaIntensity` is the key-21 constant = PS b4.x (the producer writes it);
//! - pass state (STATIC + CPU byte compare): the blend and depth bytes equal the hair weighted
//!   pass row (`map_hair_weighted`): RT0 ONE+ONE; RT1 colour ZERO+SRC_COLOR, alpha
//!   ZERO+INV_SRC_ALPHA; depth record 0x40001 = GREATER, no write;
//! - stencil (mudfeet, STATIC): for a model of root type 2 the constructor's stencil record is enabled, read mask
//!   0x34, GREATER_EQUAL, and the key-2 pass draws that model list with reference 0: the decal
//!   never draws on a monster / player (0x10), item (0x20) or TerrainMask (0x04) pixel. The host
//!   form is [`crate::map_grunge_mask`] (units and items; the TerrainMask bit is not ported);
//! - cull from `IsDoubleSided` by the same code as the other materials; the API value for 0 is not
//!   decoded: BACK is a HYPOTHESIS (the caster gate's per-draw rule, mirrored FRONT);
//! - PS CB2[19].z (the per-draw fade the PS multiplies its output by) = 1.0, the original per-draw
//!   CB2 initializer default and a non-fading entity's settled FadeTarget (STATIC; written by the
//!   producer).
//!
//! Programs: the pair is prepared through the normal map translation route
//! ([`crate::alpha_threshold`]) under the map typed-NULL authority of the AT colour pair. That
//! authority is structural (no program pin, no AT-specific check): the host NULL set is the
//! Standard630 source-null set restricted to the declared images. `ps_grunge_p` declares exactly
//! the AT colour pair's shape: t10..t12, t34 / t35 / t37 from the Standard image set, and the
//! NULL slots t30..t33, t39, t40, t41, t44, t45..t48.
//!
//! `ps_grunge_p` runs the directional shadow code of
//! `ps_models_p` (t39 through s6 / s3 with b10[14..21] at quality b10[31].w / b10[33].w). With t39 typed NULL that
//! factor folded to 0 in every prop receiver window, whose banks carry pf's live receiver rows, so the decals kept
//! only the ambient term. The pair is now the shadow receiver variant (t39 / t40 bound, the AT colour authority's
//! `map-alpha-threshold-shadow-receiver1212-v1`) and binds the window's prop receiver inputs
//! ([`crate::map_alpha_threshold`] module docs). Off: `D2R_GRUNGE_RECEIVER=0` (typed-NULL pair, as before).
//! The decal arrays t30..t32 stay typed NULL for grunge (no decal receiver variant of this pass).
//!
//! UNRESOLVED / host policy (labelled, never presented as native):
//! - terrain blend: the PS blends toward t35 when the pixel lies inside a height band from t41 and
//!   CB10 rows 69+ (indexed by CB10 rows 7.. and CB2[28].x). The map host binds t41 as typed NULL
//!   and its bank CB10 rows 47 / 69+ are zero (as for the Standard pair), so the band is empty and
//!   the branch never runs. The original values of those rows are UNRESOLVED;
//! - the grunge pass has its own accumulation / reveal targets and the original transparent
//!   resolve right after its draws (the hair precedent); whether the original shares one weighted
//!   target set with the other key-2 families and where the pass sits in the frame is UNRESOLVED.
//!   It runs after the Standard props and before the foliage weighted pass (host order).
use crate::alpha_threshold as at;
use crate::map_alpha_threshold::AlphaThresholdWindow;
use crate::{Error, Result};
use d2r_shader_iridia::{SourceShader, Stage, TargetContract};

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map grunge: {}", s.to_string()))
}

/// Installed `ps_grunge_p` of 3.3.93847 (single variant; cache identity, another build warns only).
pub const GRUNGE_PS: (&str, u32, &str) = ("data/hd/shaders/ps_grunge_p.bin", 0, "c78f003c");
pub const PIPELINE_LABEL: &str = "1127 GrungeMaterial weighted key 2 (vs_models_v-0 + ps_grunge_p-0, depth GREATER no write)";

/// The grunge pair under the map typed-NULL authority (module docs): the shadow receiver variant when
/// [`crate::map_alpha_threshold::grunge_receiver_on`] (a refusal falls back to the typed-NULL pair with a
/// warning).
pub fn prepare(models_vs: &SourceShader, target: &TargetContract, warnings: &mut Vec<String>) -> Result<at::ColourPair> {
    prepare_variant(models_vs, target, warnings, at::ColourVariant { decals: false, shadows: crate::map_alpha_threshold::grunge_receiver_on() })
}
/// [`prepare`] of an explicit variant.
pub fn prepare_variant(models_vs: &SourceShader, target: &TargetContract, warnings: &mut Vec<String>, variant: at::ColourVariant) -> Result<at::ColourPair> {
    let ps = crate::map_alpha_threshold::installed(GRUNGE_PS.0, GRUNGE_PS.1, GRUNGE_PS.2, Stage::Fragment, warnings)?;
    let (pair, notes) = crate::map_alpha_threshold::prepare_colour_variant(models_vs, &ps, target, variant, "grunge pair").map_err(|e| bad(format!("grunge pair: {e}")))?;
    warnings.extend(notes);
    pair.pair.validate_artifact().map_err(bad)?;
    Ok(pair)
}

pub fn program_receipt(p: &at::ColourPair) -> serde_json::Value {
    serde_json::json!({
        "programs": [crate::map_alpha_threshold::COLOUR_VS, GRUNGE_PS],
        "payload": {"vertex": p.pair.vertex.identity().payload_sha256, "fragment": p.pair.fragment.identity().payload_sha256},
        "nullImages": p.null_images,
        "authority": p.receipt,
        "authorityNote": "map typed-NULL rule of the AT colour pair (structural, Standard630 NULL set); ps_grunge_p declares the same slot shape",
        "shadowReceiver": !p.null_images.contains(&39),
        "terrainBlend": "UNRESOLVED: t41 typed NULL and bank CB10 rows 47/69+ zero (as the Standard pair): the height band is empty, the branch never runs",
        "cull": "IsDoubleSided 0 = BACK (HYPOTHESIS), mirrored FRONT",
        "fade": "CB2[19].z = 1.0 (original per-draw initializer default, STATIC)",
    })
}

/// Original depth record 0x40001 of pass key 2: GREATER, no depth write (hair weighted row).
pub fn depth_state(format: wgpu::TextureFormat) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::Greater),
        stencil: Default::default(),
        bias: Default::default(),
    }
}

/// The grunge pass's frame state: its own weighted targets and the original resolve, created at
/// the first frame with grunge draws (and again when the HDR extent changes).
#[derive(Default)]
pub struct GrungeFrame {
    #[cfg(feature = "map-particles")]
    targets: std::sync::Mutex<Option<crate::map_hair_weighted::WeightedTargets>>,
    reported: std::sync::atomic::AtomicBool,
}

/// Draws every window's grunge draws into the weighted targets (sum cleared to 0, reveal to 1,
/// depth read-only) and resolves them over `hdr` with the original transparent resolve. Returns
/// draws recorded (0 = nothing recorded, nothing resolved).
#[cfg(feature = "map-particles")]
pub fn encode<'a>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    hdr: &wgpu::Texture,
    hdr_view: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    windows: impl IntoIterator<Item = &'a AlphaThresholdWindow>,
) -> Result<usize> {
    let list: Vec<&AlphaThresholdWindow> = windows.into_iter().filter(|w| w.grunge_count() > 0).collect();
    let Some(frame) = list.first().and_then(|w| w.grunge_frame()).cloned() else { return Ok(0) };
    let extent = [hdr.width(), hdr.height()];
    let mut guard = frame.targets.lock().map_err(|_| bad("grunge targets lock"))?;
    if guard.as_ref().is_none_or(|t| t.extent != extent) {
        let (vs, ps, source) = crate::map_hair_weighted::resolve_wgsl().map_err(|e| bad(format!("transparent resolve: {e}")))?;
        *guard = Some(crate::map_hair_weighted::WeightedTargets::new(device, queue, extent, (&vs, &ps, &source))?);
    }
    let t = guard.as_ref().unwrap();
    let mut draws = 0;
    let joined = crate::weighted_frame::join(encoder, &t.sum_view, &t.reveal_view, hdr);
    {
        let [sum_load, reveal_load] = joined.unwrap_or([wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]);
        let colors = [
            Some(wgpu::RenderPassColorAttachment { view: &t.sum_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: sum_load, store: wgpu::StoreOp::Store } }),
            Some(wgpu::RenderPassColorAttachment { view: &t.reveal_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: reveal_load, store: wgpu::StoreOp::Store } }),
        ];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grunge weighted key 2"),
            color_attachments: &colors,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }),
            ..Default::default()
        });
        // The decals of floor models (root modelType 2) first, then the erase on
        // the unit mask (host form of their original stencil test, `map_grunge_mask`), then
        // the decals of the other model types, which the original does not stencil-test. Without
        // a mask of this frame the erase draws nothing (former host).
        for w in &list {
            draws += w.record_grunge_part(&mut pass, true);
        }
        if draws > 0 {
            crate::map_grunge_mask::record_erase(device, &mut pass, [t.sum_view.texture().format(), t.reveal_view.texture().format()], depth.texture().format());
        }
        for w in &list {
            draws += w.record_grunge_part(&mut pass, false);
        }
    }
    if joined.is_some() {
        crate::weighted_frame::drawn(draws);
    } else if draws > 0 {
        t.resolve.encode(encoder, hdr, hdr_view)?;
    }
    if !frame.reported.swap(true, std::sync::atomic::Ordering::Relaxed) {
        println!("906 grunge: {draws} draws in {} windows, pass key 2 + original transparent resolve ({}); cull for IsDoubleSided 0 HYPOTHESIS BACK; terrain blend UNRESOLVED (inactive); shadow receiver1212 {} of {} windows (off: D2R_GRUNGE_RECEIVER=0)", list.len(), t.source, list.iter().filter(|w| w.shadows()).count(), list.len());
    }
    Ok(draws)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The grunge pass state is the hair weighted row (pass-state byte compare).
    #[test]
    fn grunge_state_is_the_weighted_row() {
        let d = depth_state(wgpu::TextureFormat::Depth32FloatStencil8);
        assert_eq!(d.depth_compare, Some(wgpu::CompareFunction::Greater));
        assert_eq!(d.depth_write_enabled, Some(false));
        let t = crate::map_hair_weighted::weighted_targets();
        assert_eq!(t.len(), 2);
    }

    /// Installed game: the grunge pair prepares under the map typed-NULL rule, its NULL set is the
    /// map table restricted to the declared slots, and every binding is in the map rule.
    #[test]
    #[ignore = "needs D2R_GAME_FILES (installed shaders)"]
    fn grunge_pair_prepares_and_binds_by_the_map_rule() {
        d2r_assets::gamefiles::require();
        let mut warnings = vec![];
        let vs = crate::map_alpha_threshold::installed(crate::map_alpha_threshold::COLOUR_VS.0, 0, crate::map_alpha_threshold::COLOUR_VS.2, Stage::Vertex, &mut warnings).unwrap();
        let target = TargetContract { backend: "vulkan".into(), ..at::default_target() };
        use crate::map_alpha_threshold::Source as S;
        let bindings = |p: &at::ColourPair| {
            let vsp = crate::precise_stage::StagePayload::from_shader_payload(p.pair.vertex.payload()).unwrap();
            let fsp = crate::precise_stage::StagePayload::from_shader_payload(p.pair.fragment.payload()).unwrap();
            let mut list = vec![];
            for b in vsp.bindings().iter().chain(fsp.bindings()) {
                list.push((b.group, b.binding, crate::map_alpha_threshold::binding_source(b.group, b.binding, &b.kind, &p.null_images).unwrap()));
            }
            list
        };
        // the typed-NULL pair (D2R_GRUNGE_RECEIVER=0)
        let p = prepare_variant(&vs, &target, &mut warnings, at::ColourVariant::TYPED_NULL).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(p.null_images, vec![30, 31, 32, 33, 39, 40, 41, 44, 45, 46, 47, 48]);
        assert_eq!(p.receipt["profile"], at::COLOUR_PROFILE);
        let list = bindings(&p);
        println!("grunge bindings: {list:?}");
        assert!(list.iter().any(|(_, _, s)| *s == S::BankRoot(18)), "PS b4 = AlphaIntensity bank root 18");
        assert!(list.iter().any(|(_, _, s)| *s == S::Image(35)), "t35 from the Standard image set");
        assert!(!list.iter().any(|(_, _, s)| matches!(s, S::ShadowArray(_) | S::ShadowSampler(_) | S::SpotRows)));
        // The shadow receiver pair binds t39 / t40, s3 / s6 and b6 from the prop receiver
        let p = prepare_variant(&vs, &target, &mut warnings, at::ColourVariant { decals: false, shadows: true }).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(p.null_images, vec![30, 31, 32, 33, 41, 44, 45, 46, 47, 48]);
        assert_eq!(p.receipt["profile"], at::COLOUR_SHADOW_PROFILE);
        let list = bindings(&p);
        println!("grunge receiver bindings: {list:?}");
        for want in [(1, 71, S::ShadowArray(0)), (1, 72, S::ShadowArray(1)), (1, 99, S::ShadowSampler(3)), (1, 102, S::ShadowSampler(6)), (1, 6, S::SpotRows)] {
            assert!(list.contains(&want), "{want:?}");
        }
        assert!(list.iter().any(|(_, _, s)| *s == S::BankRoot(18)) && !list.iter().any(|(_, _, s)| *s == S::BankRoot(20)));
        // the default follows the switch (on unless D2R_GRUNGE_RECEIVER=0 / D2R_PROP_RECEIVER=0)
        let d = prepare(&vs, &target, &mut warnings).unwrap();
        assert_eq!(d.null_images.contains(&39), !crate::map_alpha_threshold::grunge_receiver_on());
    }
}
