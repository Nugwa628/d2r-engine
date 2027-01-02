//! The original FoliageMaterial depth prepass (pass key 4) and main opaque colour pass
//! (pass key 1) for the raw24 Foliage draws, before ASSAO, as the original draws a foliage mesh
//! at Environment Detail 4/5.
//!
//! What the original registers for every FoliageMaterial binding (STATIC, constructor):
//! - key 4: `vs_models_shadows_v` key 1 + `ps_alpha_threshold_velocity_p` key 1, depth GREATER
//!   (reversed Z) with write; the PS discards `albedo(t10).a - cb4[0].x < 0`, cb4[0].x = the
//!   material AlphaThreshold (x 1.0 at Environment Detail 4/5); colour: velocity only.
//! - key 1: `vs_models_v` key 1 + `ps_foliage_p` key 0 (ALPHA_BLEND 0), depth EQUAL, no write;
//!   HDR + normal targets, no blend. Key 0 declares exactly key 1's resources without t42 and never
//!   reads the texture alpha: the leaf shape comes from the prepass depth and the EQUAL test.
//! - key 0x1000000: the weighted pass the viewer already draws (`ps_foliage_p` key 1), depth EQUAL
//!   against the prepass depth ([`oit_compare`]).
//! The three registrations are unconditional, so every foliage draw is in all three (STATIC). The
//! per-item list selection of the layered pass (0x21800000) is UNRESOLVED.
//!
//! Host (this module): both passes reuse the window's Foliage bindings (same uploaded vertex /
//! index buffers, textures, frame roots and original bank: nothing is uploaded twice;
//! `map_foliage_gpu::ExtraPass`). They record in the viewer's Standard props pass after the
//! AlphaThreshold draws, before grass and ASSAO. Both use the same per-part face selection as
//! the weighted region foliage pass.
//! Not drawn here (UNRESOLVED / later): stride-20 draws (VS key 0 prepass), the stencil bit 0x02
//! test of key 1, foliage shadow casters, the key-4 velocity target (silent, as parts's AT
//! prepass).
//!
//! Switches (ON by default): `D2R_FOLIAGE_OPAQUE=0` turns both passes off and the weighted pass
//! back to the host GreaterEqual; `D2R_FOLIAGE_AO=0` keeps the neutral t42 (no ASSAO factor on
//! the weighted pass); `D2R_FOLIAGE_OIT_EQUAL=0` (diagnostic) keeps both passes but the
//! weighted pass at GreaterEqual.
use std::sync::atomic::{AtomicBool, Ordering};

pub const OPAQUE_ENV: &str = "D2R_FOLIAGE_OPAQUE";
pub const AO_ENV: &str = "D2R_FOLIAGE_AO";
pub const EQUAL_ENV: &str = "D2R_FOLIAGE_OIT_EQUAL";

/// A switch value: only "0" turns it off.
pub fn switch_on(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
fn env_on(name: &str) -> bool {
    switch_on(std::env::var(name).ok().as_deref())
}
pub fn opaque_on() -> bool {
    env_on(OPAQUE_ENV)
}
pub fn ao_on() -> bool {
    env_on(AO_ENV)
}

/// Set once the raw24 extra pipelines exist (before the raw24 OIT pipeline is created).
static ARMED24: AtomicBool = AtomicBool::new(false);
/// Arms (or disarms) the EQUAL weighted pass for raw24 draws; call right before the raw24 OIT
/// pipeline is created, with true only when the extra passes were created.
pub fn arm(created: bool) {
    ARMED24.store(created, Ordering::Release);
}
/// Depth test of the weighted pass: EQUAL for raw24 draws when the prepass is drawn (original
/// 0x1000000 registration), None (host GreaterEqual) otherwise.
pub fn oit_compare(foliage20: bool) -> Option<wgpu::CompareFunction> {
    (!foliage20 && ARMED24.load(Ordering::Acquire) && env_on(EQUAL_ENV)).then_some(wgpu::CompareFunction::Equal)
}

/// The pass preparation, pipelines and recording (viewer scene + compiler adapter).
#[cfg(all(feature = "map-scene", feature = "iridia-adapter"))]
mod passes {
    use super::*;
    use crate::alpha_threshold as at;
    use crate::map_foliage::{self as f};
    use crate::map_foliage_stream::{FoliageFacts, FoliageShared, FoliageWindow};
    use crate::map_foliage_gpu as g;
    use crate::precise_stage::{self as ps, PreciseOwner};
    use crate::{Error, Result};
    use d2r_shader_iridia as shader;
    use shader::resource_contract::{CallerContract, RegisterClass, ResourceContractKind as K};

    fn bad(s: impl ToString) -> Error {
        Error::Invalid(format!("map foliage opaque: {}", s.to_string()))
    }
    /// `ps_foliage_p` key 0 in the installed containers.
    pub const FOLIAGE_PS_BIN: &str = "data/hd/shaders/ps_foliage_p.bin";
    /// (container, key, 3.3.93847 DXBC sha256 prefix) of the three new programs.
    pub const PREPASS_VS: (&str, u32, &str) = (at::SHADOWS_VS_BIN, 1, "d4d1cfb7");
    pub const PREPASS_VS20: (&str, u32, &str) = (at::SHADOWS_VS_BIN, 0, "bb14a605");
    pub const PREPASS_PS: (&str, u32, &str) = (at::VELOCITY_PS_BIN, 1, "bc3bc5bc");
    pub const OPAQUE_PS: (&str, u32, &str) = (FOLIAGE_PS_BIN, 0, shader::caller_projection::foliage_policy::PS0);

    fn installed(rel: &str, key: u32, pinned: &str, stage: shader::Stage, warnings: &mut Vec<String>) -> Result<shader::SourceShader> {
        let g = d2r_assets::gamefiles::active().ok_or_else(|| bad("foliage prepass/opaque programs read the installed containers (GameFiles inactive)"))?;
        let raw = g.read(rel).map_err(|e| bad(e.0))?;
        let src = at::source(rel, &raw, key, stage).map_err(bad)?;
        if !src.identity().dxbc_sha256.starts_with(pinned) {
            warnings.push(format!("{rel}#{key}: installed DXBC differs from the 3.3.93847 identity {pinned}"));
        }
        Ok(src)
    }

    /// One prepared pass: stage payloads, contracts, VS inputs and draw transport.
    struct PassParts {
        vs_stage: ps::StagePayload,
        fs_stage: ps::StagePayload,
        vs_contract: CallerContract,
        effective_ps: CallerContract,
        vs_inputs: Vec<u32>,
        draw: Option<(u32, u32, u32, u32)>,
        vertex_payload: String,
        fragment_payload: String,
    }
    /// The effective PS contract over the module's declared bindings, as `map_foliage_stream` builds it
    /// for the weighted pair (unread comparison samplers take the module's declared kind).
    fn parts(pair: &shader::PreparedGraphics, physical_ps: &CallerContract) -> Result<PassParts> {
        let vs_contract = pair.vertex.resource_contract().map_err(bad)?;
        let ps_projected = pair.fragment.resource_contract().map_err(bad)?;
        let draw = pair.vertex.draw_transport().map_err(bad)?.map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
        let vs_words: std::sync::Arc<[u32]> = match pair.vertex.payload() {
            shader::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => words.clone(),
            other => return Err(bad(format!("VS payload kind {}", other.kind()))),
        };
        let ps_module = pair.fragment.payload().module().map_err(bad)?;
        let module_bindings = ps::bindings_from_module(&ps_module).map_err(bad)?;
        let declared: std::collections::BTreeSet<(u32, u32)> = module_bindings.iter().map(|b| (b.group, b.binding)).collect();
        let unread: std::collections::BTreeSet<(u32, u32)> =
            ps_projected.resources.iter().filter(|r| matches!(r.resource, K::UnreadDeclaration { .. })).map(|r| (r.group, r.binding)).collect();
        let effective_ps = CallerContract {
            revision: ps_projected.revision.clone(),
            resources: physical_ps
                .resources
                .iter()
                .filter(|r| declared.contains(&(r.group, r.binding)))
                .map(|r| {
                    let mut r = r.clone();
                    if let K::Sampler { comparison } = &mut r.resource {
                        if unread.contains(&(r.group, r.binding)) {
                            if let Some(ps::BindingKind::Sampler { comparison: c }) = module_bindings.iter().find(|m| (m.group, m.binding) == (r.group, r.binding)).map(|m| m.kind) {
                                *comparison = c;
                            }
                        }
                    }
                    r
                })
                .collect(),
        };
        let ps_bindings = ps::ReceiptBinding::from_contract(&effective_ps).map_err(bad)?;
        for m in &module_bindings {
            match ps_bindings.iter().find(|b| (b.group, b.binding) == (m.group, m.binding)) {
                Some(b) if b.kind == m.kind => {}
                _ => return Err(bad(format!("PS module/contract binding ({},{}) differs", m.group, m.binding))),
            }
        }
        let vs_inputs = ps::SpirvInterface::scan(&vs_words).map_err(bad)?.inputs.iter().map(|v| v.location).collect();
        Ok(PassParts {
            vs_stage: ps::StagePayload::from_shader_payload(pair.vertex.payload()).map_err(bad)?,
            fs_stage: ps::StagePayload::from_shader_payload(pair.fragment.payload()).map_err(bad)?,
            vs_contract,
            effective_ps,
            vs_inputs,
            draw,
            vertex_payload: pair.vertex.identity().payload_sha256.clone(),
            fragment_payload: pair.fragment.identity().payload_sha256.clone(),
        })
    }

    /// The declarations of `ps_foliage_p` key 0 must be key 1's without t42 (resource ids aside).
    pub fn key0_is_key1_without_t42(k0: &[f::Declaration], k1: &[f::Declaration]) -> bool {
        let strip = |d: &f::Declaration| (d.class, d.register, d.cb_bytes, d.comparison, d.shape);
        let a: Vec<_> = k0.iter().map(strip).collect();
        let b: Vec<_> = k1.iter().filter(|d| !(d.class == f::DeclClass::ShaderResource && d.register == 42)).map(strip).collect();
        a == b && k1.len() == k0.len() + 1
    }

    /// The two prepared pairs of one mesh kind (CPU; prepared off the frame thread with its weighted pair).
    pub struct OpaquePairs {
        foliage20: bool,
        prepass: PassParts,
        opaque: PassParts,
        #[cfg(feature = "map-shadow")]
        dither: Option<PassParts>,
        pub receipt: serde_json::Value,
    }

    pub fn prepare(facts: &FoliageFacts, route: &str) -> Result<Option<OpaquePairs>> {
        prepare_kind(facts, route, false)
    }

    pub fn prepare_kind(facts: &FoliageFacts, route: &str, foliage20: bool) -> Result<Option<OpaquePairs>> {
        use shader::caller_projection::foliage_policy::PS0;
        if !opaque_on() {
            return Ok(None);
        }
        let Some(first) = facts.candidate.draws().iter().position(|d| d.foliage20 == foliage20) else { return Ok(None) };
        let t0 = std::time::Instant::now();
        let (mut prepass_out, mut opaque_out) = (None, None);
        crate::pretrans::at_once(vec![
            Box::new(|| prepass_out = Some(prepare_prepass(route, foliage20))),
            Box::new(|| opaque_out = Some(prepare_opaque(facts, route, first))),
        ]);
        let (prepass, mut warnings) = prepass_out.expect("prepass job ran")?;
        let (opaque, opaque_warnings) = opaque_out.expect("opaque job ran")?;
        warnings.extend(opaque_warnings);
        #[cfg(feature = "map-shadow")]
        let dither = prepare_dither(route, foliage20)
            .map_err(|e| println!("foliage ghost dither WITHHELD (foliage20 {foliage20}: {e})"))
            .ok();
        let prepass_vs = if foliage20 { PREPASS_VS20 } else { PREPASS_VS };
        let receipt = serde_json::json!({
            "lane": "bush", "foliage20": foliage20, "first_draw": first, "prepare_s": t0.elapsed().as_secs_f64(), "warnings": warnings,
            "prepass": {"key": 4, "vertex": prepass_vs.2, "pixel": PREPASS_PS.2, "profile": at::PREPASS_PROFILE, "vertex_payload": prepass.vertex_payload, "fragment_payload": prepass.fragment_payload},
            "opaque": {"key": 1, "vertex": if foliage20 { f::VS20_SHA } else { f::VS_SHA }, "pixel": PS0, "profile": f::FOLIAGE_PROFILE, "vertex_payload": opaque.vertex_payload, "fragment_payload": opaque.fragment_payload,
                "ps_resources": opaque.effective_ps.resources.len()},
            "labels": {"registrations": "STATIC", "stencil_0x02": "UNRESOLVED (not drawn)"},
        });
        Ok(Some(OpaquePairs {
            foliage20,
            prepass,
            opaque,
            #[cfg(feature = "map-shadow")]
            dither,
            receipt,
        }))
    }

    pub fn warm_prepass(route: &str) {
        if opaque_on() {
            let _ = prepare_prepass(route, false);
        }
    }

    fn prepare_prepass(route: &str, foliage20: bool) -> Result<(PassParts, Vec<String>)> {
        let mut warnings = vec![];
        let vs_id = if foliage20 { PREPASS_VS20 } else { PREPASS_VS };
        let vs4 = installed(vs_id.0, vs_id.1, vs_id.2, shader::Stage::Vertex, &mut warnings)?;
        let ps4 = installed(PREPASS_PS.0, PREPASS_PS.1, PREPASS_PS.2, shader::Stage::Fragment, &mut warnings)?;
        let target4 = shader::TargetContract { backend: route.into(), ..at::default_target() };
        let prepass_pair = at::prepare_prepass(&vs4, &ps4, &target4).map_err(bad)?;
        prepass_pair.validate_artifact().map_err(bad)?;
        Ok((parts(&prepass_pair, &at::contract(&ps4, 1).map_err(bad)?)?, warnings))
    }

    #[cfg(feature = "map-shadow")]
    fn prepare_dither(route: &str, foliage20: bool) -> Result<PassParts> {
        let mut warnings = vec![];
        let vs_id = if foliage20 { PREPASS_VS20 } else { PREPASS_VS };
        let vs = installed(vs_id.0, vs_id.1, vs_id.2, shader::Stage::Vertex, &mut warnings)?;
        let target = shader::TargetContract { backend: route.into(), ..at::default_target() };
        let (pair, contract) = crate::map_alpha_threshold::alpha_ghost::prepare_dither(&vs, &target).map_err(bad)?;
        parts(&pair, &contract)
    }

    /// key 1: the Foliage23 route with ps_foliage_p key 0 (the key-1 caller without t42).
    fn prepare_opaque(facts: &FoliageFacts, route: &str, first: usize) -> Result<(PassParts, Vec<String>)> {
        use shader::caller_projection::foliage_policy::{FoliageCapability, PS0};
        let candidate = &facts.candidate;
        let mut warnings = vec![];
        let stages = candidate.stages();
        let ps0 = installed(OPAQUE_PS.0, OPAQUE_PS.1, OPAQUE_PS.2, shader::Stage::Fragment, &mut warnings)?;
        if ps0.identity().dxbc_sha256 != PS0 {
            return Err(bad("ps_foliage_p key 0 differs from the admitted identity (WITHHELD)"));
        }
        let foliage20 = candidate.draws()[first].foliage20;
        let vertex = stages.vertex_of(foliage20).map_err(bad)?;
        let vertex_inventory = if foliage20 { stages.vertex20_inventory() } else { stages.vertex_inventory() }.map_err(bad)?;
        let k1_inv = stages.pixel_inventory().map_err(bad)?;
        let k0_inv = shader::inspect_source(&ps0).map_err(bad)?;
        let (d0, d1) = (f::declarations(&k0_inv).map_err(bad)?, f::declarations(k1_inv).map_err(bad)?);
        if !key0_is_key1_without_t42(&d0, &d1) {
            return Err(bad("ps_foliage_p key 0 declarations are not key 1's without t42"));
        }
        let vc = candidate.caller_contract(0, first, &vertex_inventory, &facts.grid).map_err(bad)?;
        let mut pc = candidate.caller_contract(1, first, k1_inv, &facts.grid).map_err(bad)?;
        pc.contract.resources.retain(|r| !(r.class == RegisterClass::ShaderResource && r.register == 42));
        for n in &mut pc.null_images {
            n.original_dxbc_sha256 = PS0.into();
        }
        let grid = &facts.grid;
        let cap = if u32::from_le_bytes(grid.count) >> 24 != 0 {
            FoliageCapability::seal_unit_lights(vertex, &ps0, pc.null_images.clone(), &grid.count, &grid.indices, &grid.records)
        } else {
            FoliageCapability::seal(vertex, &ps0, pc.null_images.clone(), &grid.count)
        }
        .map_err(|e| bad(format!("Foliage23 seal (key 0): {e}")))?;
        let opaque_pair = shader::prepare_foliage_graphics(vertex, &ps0, &vc.contract, &pc.contract, &f::draw_contract(), &f::target_contract(route), &cap).map_err(|e| bad(format!("Foliage23 key-0 pair: {e}")))?;
        Ok((parts(&opaque_pair, &pc.contract)?, warnings))
    }

    fn prepass_diag() -> Option<&'static str> {
        static D: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
        *D.get_or_init(|| match std::env::var("D2R_FOLIAGE_PREPASS_DIAG").as_deref() {
            Ok("opaquepair") => Some("opaquepair"),
            Ok("nowrite") => Some("nowrite"),
            _ => None,
        })
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        Prepass,
        Opaque,
        #[cfg(feature = "map-shadow")]
        Dither,
    }
    fn pipeline(owner: &PreciseOwner, p: &PassParts, kind: Kind, foliage20: bool) -> Result<g::ExtraPass> {
        let device = owner.device();
        let label = match kind {
            Kind::Prepass => "bush foliage key-4 prepass",
            Kind::Opaque => "bush foliage key-1 opaque",
            #[cfg(feature = "map-shadow")]
            Kind::Dither => "foliage ghost depth dither",
        };
        let vs = p.vs_stage.for_depth_pair(owner, true).map_err(bad)?;
        let mods = crate::dynoff::create_pair(owner, &vs, &p.fs_stage, (&p.vs_contract, &p.effective_ps), label).map_err(bad)?;
        let objects = mods.layout.create(device, label);
        crate::dynoff::register(mods.layout.dynamic(), &objects.bind_group_layouts);
        let depth_fmt = crate::scene_marks::scene_depth_format(device);
        let state = if foliage20 { f::pipeline_state20_with(depth_fmt) } else { f::pipeline_state_with(depth_fmt) };
        let attributes: Vec<wgpu::VertexAttribute> =
            state.vertex.iter().filter(|(s, _, _)| p.vs_inputs.contains(s)).map(|(s, format, offset)| wgpu::VertexAttribute { format: *format, offset: *offset, shader_location: *s }).collect();
        if attributes.len() != p.vs_inputs.len() {
            return Err(bad(format!("{label}: VS inputs {:?} outside the stream", p.vs_inputs)));
        }
        let [o0, o1] = crate::formats::opaque_formats();
        let target = |format, write_mask| Some(wgpu::ColorTargetState { format, blend: None, write_mask });
        let plain = |format, write: bool| wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(write),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let (targets, depth): (Vec<Option<wgpu::ColorTargetState>>, wgpu::DepthStencilState) = match kind {
            Kind::Prepass => (
                vec![target(o0, wgpu::ColorWrites::empty()), target(o1, wgpu::ColorWrites::empty())],
                plain(state.depth.format, prepass_diag() != Some("nowrite")),
            ),
            Kind::Opaque => (
                vec![target(o0, wgpu::ColorWrites::ALL), target(o1, wgpu::ColorWrites::ALL)],
                wgpu::DepthStencilState {
                    format: state.depth.format,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Equal),
                    stencil: crate::scene_marks::keeps_off_units(state.depth.format),
                    bias: Default::default(),
                },
            ),
            #[cfg(feature = "map-shadow")]
            Kind::Dither => {
                let min_blend = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Min,
                };
                (
                    vec![Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::R32Float,
                        blend: Some(wgpu::BlendState { color: min_blend, alpha: min_blend }),
                        write_mask: wgpu::ColorWrites::RED,
                    })],
                    plain(state.depth.format, false),
                )
            }
        };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let make_as = |primitive, targets: &[Option<wgpu::ColorTargetState>], depth: &wgpu::DepthStencilState| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&objects.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mods.vertex.module,
                entry_point: Some(&mods.vertex.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: state.stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })],
            },
            primitive,
            depth_stencil: Some(depth.clone()),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets }),
            multiview_mask: None,
            cache: None,
        });
        let make = |primitive| make_as(primitive, &targets, &depth);
        let pipeline = make(state.primitive);
        let region = g::region_variants(state.primitive, make);
        #[cfg(feature = "map-shadow")]
        let layer = (kind == Kind::Prepass).then(|| {
            let silent = crate::map_hair_weighted::weighted_targets().map(|t| {
                t.map(|t| wgpu::ColorTargetState { blend: None, write_mask: wgpu::ColorWrites::empty(), ..t })
            });
            let priv_depth = plain(wgpu::TextureFormat::Depth32Float, true);
            [Some(wgpu::Face::Back), None, Some(wgpu::Face::Front)].map(|cull_mode| {
                make_as(wgpu::PrimitiveState { cull_mode, ..state.primitive }, &silent, &priv_depth)
            })
        });
        #[cfg(not(feature = "map-shadow"))]
        let layer = None;
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("{label}: pipeline validation: {e}")));
        }
        Ok(g::ExtraPass { pipeline, region, layer, layouts: objects.bind_group_layouts, vertex: p.vs_contract.clone(), pixel: p.effective_ps.clone(), draw: p.draw, shares_groups: false })
    }

    static SLOT: std::sync::Mutex<[Option<std::result::Result<OpaquePairs, String>>; 2]> = std::sync::Mutex::new([None, None]);
    pub fn stash(prepared: Result<Option<OpaquePairs>>) {
        stash_kind(false, prepared);
    }
    pub fn stash_kind(foliage20: bool, prepared: Result<Option<OpaquePairs>>) {
        let v = match prepared {
            Ok(Some(p)) => Some(Ok(p)),
            Ok(None) => None,
            Err(e) => Some(Err(e.to_string())),
        };
        if let Ok(mut g) = SLOT.lock() {
            g[usize::from(foliage20)] = v;
        }
    }
    pub fn take() -> Option<std::result::Result<OpaquePairs, String>> {
        take_kind(false)
    }
    pub fn take_kind(foliage20: bool) -> Option<std::result::Result<OpaquePairs, String>> {
        SLOT.lock().ok().and_then(|mut g| g[usize::from(foliage20)].take())
    }
    /// The start line the viewer prints once (switch states and labels).
    pub fn start_line(outcome: &std::result::Result<usize, String>) -> String {
        format!(
            "FOLIAGE_OPAQUE {} (bush; original foliage key-4 depth prepass + key-1 opaque pass for raw24 foliage, weighted pass EQUAL{}; D2R_FOLIAGE_OPAQUE=0 off; AO t42 {} (D2R_FOLIAGE_AO=0 off); stride-20 prepass, stencil 0x02, foliage casters UNRESOLVED)",
            match outcome {
                Ok(n) => format!("on ({n} passes)"),
                Err(e) => format!("WITHHELD ({e})"),
            },
            if env_on(EQUAL_ENV) { "" } else { " OFF by D2R_FOLIAGE_OIT_EQUAL=0" },
            if ao_on() { "on" } else { "off" }
        )
    }
    pub fn create(owner: &PreciseOwner, pairs: &OpaquePairs) -> Result<Vec<g::ExtraPass>> {
        let pre = if prepass_diag() == Some("opaquepair") { &pairs.opaque } else { &pairs.prepass };
        let mut passes = vec![
            pipeline(owner, pre, Kind::Prepass, pairs.foliage20)?,
            pipeline(owner, &pairs.opaque, Kind::Opaque, pairs.foliage20)?,
        ];
        #[cfg(feature = "map-shadow")]
        if let Some(d) = pairs.dither.as_ref().filter(|_| owner.device().features().contains(wgpu::Features::FLOAT32_BLENDABLE)) {
            passes.extend(pipeline(owner, d, Kind::Dither, pairs.foliage20).map_err(|e| println!("foliage ghost dither WITHHELD (pipeline: {e})")).ok());
        }
        Ok(passes)
    }
    pub fn attach(shared: &FoliageShared, passes: Vec<g::ExtraPass>) -> Result<()> {
        attach_kind(shared, passes, false)
    }
    pub fn attach_kind(shared: &FoliageShared, mut passes: Vec<g::ExtraPass>, foliage20: bool) -> Result<()> {
        let dither = passes.drain(2.min(passes.len())..).next();
        shared.pipeline.for_draw(foliage20).map_err(bad)?.attach_extra_with_dither(passes, dither).map_err(bad)
    }
    /// Sets the weighted pass's t42 to the ASSAO factor (original FA40), unless `D2R_FOLIAGE_AO=0`.
    /// Must run before the first window binds. Returns true when bound.
    pub fn bind_ao(shared: &FoliageShared, ao: Option<&wgpu::TextureView>) -> bool {
        match ao {
            Some(v) if ao_on() => shared.zero.set_ao_t42(v.clone()),
            _ => false,
        }
    }

    pub fn record_pass(pass: &mut wgpu::RenderPass<'_>, shared: &FoliageShared, windows: &[&FoliageWindow], which: usize) -> Result<usize> {
        let mut n = 0;
        for w in windows {
            n += w.gpu.record_extra(pass, &shared.pipeline, which).map_err(bad)?;
        }
        Ok(n)
    }
    /// Records the prepass of every window, then the opaque pass of every window, into a pass with
    /// the HDR + normal targets and the scene depth. Returns (prepass draws, opaque draws).
    pub fn record(pass: &mut wgpu::RenderPass<'_>, shared: &FoliageShared, windows: &[&FoliageWindow]) -> Result<(usize, usize)> {
        if ![false, true].into_iter().any(|k| shared.pipeline.for_draw(k).is_ok_and(|p| p.extra().len() >= 2)) {
            return Ok((0, 0));
        }
        // Diagnostic (timing only): D2R_FOLIAGE_PASSES=prepass | opaque records one of the two passes.
        static ONLY: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        let only = *ONLY.get_or_init(|| match std::env::var("D2R_FOLIAGE_PASSES").as_deref() {
            Ok("prepass") => Some(0),
            Ok("opaque") => Some(1),
            _ => None,
        });
        let mut n = [0usize; 2];
        for (i, out) in n.iter_mut().enumerate() {
            if only.is_some_and(|o| o != i) {
                continue;
            }
            for w in windows {
                *out += w.gpu.record_extra(pass, &shared.pipeline, i).map_err(bad)?;
            }
        }
        Ok((n[0], n[1]))
    }
    /// As [`record`] (same draws, same order: every window's prepass, then
    /// every window's opaque pass), with `between` called once between the two keys. The viewer ends the pass
    /// there and resumes it in a new encoder, so each key's commands are finished on their own thread.
    pub fn record_between(
        mut pass: wgpu::RenderPass<'static>,
        shared: &FoliageShared,
        windows: &[&FoliageWindow],
        between: &mut dyn FnMut(wgpu::RenderPass<'static>) -> wgpu::RenderPass<'static>,
    ) -> (wgpu::RenderPass<'static>, Result<(usize, usize)>) {
        let Ok(p24) = shared.pipeline.for_draw(false) else { return (pass, Ok((0, 0))) };
        if p24.extra().len() < 2 {
            return (pass, Ok((0, 0)));
        }
        let mut n = [0usize; 2];
        for (i, out) in n.iter_mut().enumerate() {
            if i == 1 {
                pass = between(pass);
            }
            for w in windows {
                match w.gpu.record_extra(&mut pass, &shared.pipeline, i) {
                    Ok(k) => *out += k,
                    Err(e) => return (pass, Err(bad(e))),
                }
            }
        }
        (pass, Ok((n[0], n[1])))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn installed_test(rel: &str, key: u32, stage: shader::Stage) -> shader::SourceShader {
            let _ = d2r_assets::gamefiles::init_from_env();
            let files = d2r_assets::gamefiles::active().expect("D2R_GAME_FILES");
            at::source(rel, &files.read(rel).unwrap(), key, stage).unwrap()
        }

        /// STATIC: `ps_foliage_p` key 0 declares key 1's resources without t42, and seals under the
        /// Foliage23 profile with the shared unit-light grid (installed game; CPU only).
        #[test]
        #[ignore = "requires the installed game (D2R_GAME_FILES, D2R_CASCLIB); CPU only"]
        fn key0_is_key1_without_t42_and_seals() {
            use shader::caller_projection::foliage_policy as fp;
            let k0 = installed_test(FOLIAGE_PS_BIN, 0, shader::Stage::Fragment);
            let k1 = installed_test(FOLIAGE_PS_BIN, 1, shader::Stage::Fragment);
            assert_eq!(k0.identity().dxbc_sha256, fp::PS0);
            let d0 = f::declarations(&shader::inspect_source(&k0).unwrap()).unwrap();
            let d1 = f::declarations(&shader::inspect_source(&k1).unwrap()).unwrap();
            assert!(key0_is_key1_without_t42(&d0, &d1), "k0 {} k1 {}", d0.len(), d1.len());
            assert!(!key0_is_key1_without_t42(&d1, &d1));
            let vs24 = installed_test(at::MODELS_VS_BIN, 1, shader::Stage::Vertex);
            let g = crate::map_foliage_stream::unit_light_grid().unwrap();
            fp::FoliageCapability::seal_unit_lights(&vs24, &k0, fp::fixtures_for(fp::PS0), &g.count, &g.indices, &g.records).expect("key 0 seals");
            // The key-1 fixtures do not seal key 0 (the identity is part of the evidence).
            assert!(fp::FoliageCapability::seal_unit_lights(&vs24, &k0, fp::fixtures(), &g.count, &g.indices, &g.records).is_err());
        }

        /// The key-4 prepass pair for raw24 rows (shadows VS key 1 + velocity PS key 1) prepares through
        /// the AlphaThreshold prepass route, and its VS reads registers 0, 1, 3, 4 (no v2).
        #[test]
        #[ignore = "requires the installed game (D2R_GAME_FILES, D2R_CASCLIB); CPU only"]
        fn raw24_prepass_pair_prepares() {
            let vs = installed_test(PREPASS_VS.0, PREPASS_VS.1, shader::Stage::Vertex);
            let ps = installed_test(PREPASS_PS.0, PREPASS_PS.1, shader::Stage::Fragment);
            assert!(vs.identity().dxbc_sha256.starts_with(PREPASS_VS.2) && ps.identity().dxbc_sha256.starts_with(PREPASS_PS.2));
            let pair = at::prepare_prepass(&vs, &ps, &at::default_target()).unwrap();
            pair.validate_artifact().unwrap();
            let parts = parts(&pair, &at::contract(&ps, 1).unwrap()).unwrap();
            assert_eq!(parts.vs_inputs, vec![0, 1, 3, 4]);
            let state = f::pipeline_state_with(wgpu::TextureFormat::Depth32FloatStencil8);
            assert!(parts.vs_inputs.iter().all(|l| state.vertex.iter().any(|(s, _, _)| s == l)));
            // PS b4 (root 18) is bound from the original bank: the packet's foliage b4.x.
            assert!(parts.effective_ps.resources.iter().any(|r| r.class == RegisterClass::ConstantBuffer && r.register == 4));
        }
    }
}
#[cfg(all(feature = "map-scene", feature = "iridia-adapter"))]
pub use passes::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_turn_off_only_on_zero() {
        assert!(switch_on(None));
        assert!(switch_on(Some("1")));
        assert!(switch_on(Some("")));
        assert!(!switch_on(Some("0")));
        assert!(!switch_on(Some(" 0 ")));
    }

    #[test]
    fn oit_compare_is_equal_only_for_armed_raw24() {
        arm(false);
        assert_eq!(oit_compare(false), None);
        arm(true);
        assert_eq!(oit_compare(true), None);
        if std::env::var(EQUAL_ENV).ok().as_deref() != Some("0") {
            assert_eq!(oit_compare(false), Some(wgpu::CompareFunction::Equal));
        }
        arm(false);
    }
}
