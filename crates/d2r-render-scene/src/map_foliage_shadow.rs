//! light1124 (root 19:05 item 1, with bush): the original FoliageMaterial shadow casters.
//!
//! Original (STATIC):
//! - every FoliageMaterial binding registers the caster slices 0x2000 (key light, slice 0) and
//!   0x4000 (character, slice 1) with `vs_models_shadows_v` key 1 (the wind variant) +
//!   `ps_alpha_threshold_shadows_p` key 1, depth record `01010400` (on, write, GREATER), no bias;
//! - the caster PS (5478df4a) reads only TEXCOORD0, `t10.a`, `s0` and `cb4[0].x`:
//!   `discard if t10.a - cb4[0].x < 0`, no outputs. The VS outputs fed by CB3 rows 5..8 (o3) and
//!   29..32 (o1, previous clip) are unread, so the 895 caster view CB (rows 21..24 = the light clip)
//!   gives the original caster depth. VS b0 / b10 are the drawn foliage's own frame rows: the
//!   casters sway with the same wind time and rows as the foliage colour passes of the frame;
//! - admission: the placement's ModelDefinitionComponent `shadowMask` (bit 0 = slice 0; Act 1
//!   presets: bushes / trees / wall ivy 3, hanging ivy / weeds / saplings 0), cull BACK, NONE when
//!   `IsDoubleSided`, mirrored placements FRONT (also over NONE) — the 895 caster gate rule
//!   ([`crate::map_shadows::CasterGate`], [`crate::map_shadows::caster_pipeline_index`]).
//!
//! Host: one caster pass per raw24 foliage draw, bound from the same uploaded buffers, textures and
//! frame roots as the colour passes ([`crate::map_foliage_gpu::FoliageCasters`]), recorded into
//! slice 0 after the Standard and AlphaThreshold casters. Rules come from the producer provenance
//! `foliageDraws` (window_producer hook) under the gate key [`gate_key`].
//! Not drawn here (labelled): slice 1 (ours draws no slice-1 casters at all), stride-20 foliage
//! (VS key 0 caster registration UNRESOLVED, as bush's stride-20 prepass), pinned (non
//! generated) windows without `foliageDraws` (no caster rule: withheld per window).
//!
//! Switch: `D2R_FOLIAGE_SHADOW=0` turns the foliage casters off (default ON). The receiver side
//! (foliage reading t39) is bush's.
pub const SHADOW_ENV: &str = "D2R_FOLIAGE_SHADOW";

/// A switch value: only "0" turns it off.
pub fn switch_on(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
/// The foliage casters are on unless `D2R_FOLIAGE_SHADOW=0` (read once).
pub fn casters_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| switch_on(std::env::var(SHADOW_ENV).ok().as_deref()))
}
/// Opt-in switch: `D2R_FOLIAGE_CASTERS_ALL=1` lets every bound foliage window with admitted caster
/// draws cast, as the props and AlphaThreshold casters do (the original directional caster collection
/// has no camera or frustum test; upstream membership UNRESOLVED).
/// OPEN DIFFERENCE: the default is the windows drawn this frame, because
/// the all-windows set costs about 28 ms of shadow pass against 9.9 ms (hold cw1, no visible change at the
/// camp gate). The default flips to all windows once grass's `vs_models_shadows_v` inline fix has
/// landed and the caster cost is re-measured.
pub const ALL_WINDOWS_ENV: &str = "D2R_FOLIAGE_CASTERS_ALL";
/// An opt-in switch value: only "1" turns it on.
pub fn diag_on(v: Option<&str>) -> bool {
    v.map(str::trim) == Some("1")
}
/// See [`ALL_WINDOWS_ENV`] (read once).
pub fn casters_all_windows() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| diag_on(std::env::var(ALL_WINDOWS_ENV).ok().as_deref()))
}
/// Caster gate key of a window's foliage packet draws (the bank draws use the window key).
pub fn gate_key(window: &str) -> String {
    format!("{window}#foliage")
}

/// The caster preparation, pipelines and gate (viewer scene + compiler adapter + 895).
#[cfg(all(feature = "map-scene", feature = "map-shadow"))]
mod passes {
    use super::*;
    use crate::alpha_threshold as at;
    use crate::map_foliage::{self as f};
    use crate::map_foliage_stream::FoliageShared;
    use crate::map_foliage_gpu as g;
    use crate::map_shadows::{self as sh, CasterCull, CasterRule, DepthPolicy};
    use crate::precise_stage::{self as ps, PreciseOwner};
    use crate::{Error, Result};
    use d2r_shader_iridia as shader;
    use shader::resource_contract::CallerContract;

    fn bad(s: impl ToString) -> Error {
        Error::Invalid(format!("map foliage shadow: {}", s.to_string()))
    }
    /// (container, key, 3.3.93847 DXBC sha256 prefix) of the caster pair.
    pub const CASTER_VS: (&str, u32, &str) = (at::SHADOWS_VS_BIN, 1, "d4d1cfb7");
    pub const CASTER_PS: (&str, u32, &str) = (at::CASTERS_PS_BIN, 1, "5478df4a");

    fn installed(rel: &str, key: u32, pinned: &str, stage: shader::Stage, warnings: &mut Vec<String>) -> Result<shader::SourceShader> {
        let files = d2r_assets::gamefiles::active().ok_or_else(|| bad("foliage caster programs read the installed containers (GameFiles inactive)"))?;
        let raw = files.read(rel).map_err(|e| bad(e.0))?;
        let src = at::source(rel, &raw, key, stage).map_err(bad)?;
        if !src.identity().dxbc_sha256.starts_with(pinned) {
            warnings.push(format!("{rel}#{key}: installed DXBC differs from the 3.3.93847 identity {pinned}"));
        }
        Ok(src)
    }

    /// The prepared caster pair (CPU; prepared off the frame thread).
    pub struct CasterPair {
        vs_stage: ps::StagePayload,
        fs_stage: ps::StagePayload,
        vertex: CallerContract,
        pixel: CallerContract,
        vs_inputs: Vec<u32>,
        draw: Option<(u32, u32, u32, u32)>,
        pub receipt: serde_json::Value,
    }
    /// Prepares `vs_models_shadows_v` key 1 + `ps_alpha_threshold_shadows_p` key 1 through the
    /// AlphaThreshold caster route (every resource physical). None when switched off.
    pub fn prepare(route: &str) -> Result<Option<CasterPair>> {
        if !casters_on() {
            return Ok(None);
        }
        let t0 = std::time::Instant::now();
        let mut warnings = vec![];
        let vs = installed(CASTER_VS.0, CASTER_VS.1, CASTER_VS.2, shader::Stage::Vertex, &mut warnings)?;
        let psrc = installed(CASTER_PS.0, CASTER_PS.1, CASTER_PS.2, shader::Stage::Fragment, &mut warnings)?;
        let target = shader::TargetContract { backend: route.into(), ..at::default_target() };
        let pair = at::prepare_casters(&vs, &psrc, &target).map_err(bad)?;
        pair.validate_artifact().map_err(bad)?;
        let vertex = pair.vertex.resource_contract().map_err(bad)?;
        let pixel = pair.fragment.resource_contract().map_err(bad)?;
        let draw = pair.vertex.draw_transport().map_err(bad)?.map(|d| (d.group, d.binding, d.uniform_bytes, d.first_instance_offset));
        let vs_words: std::sync::Arc<[u32]> = match pair.vertex.payload() {
            shader::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => words.clone(),
            other => return Err(bad(format!("VS payload kind {}", other.kind()))),
        };
        // The PS module's bindings must be exactly the contract's (no projection on this route).
        let module_bindings = ps::bindings_from_module(&pair.fragment.payload().module().map_err(bad)?).map_err(bad)?;
        let contract_bindings = ps::ReceiptBinding::from_contract(&pixel).map_err(bad)?;
        for m in &module_bindings {
            match contract_bindings.iter().find(|b| (b.group, b.binding) == (m.group, m.binding)) {
                Some(b) if b.kind == m.kind => {}
                _ => return Err(bad(format!("caster PS module/contract binding ({},{}) differs", m.group, m.binding))),
            }
        }
        let vs_inputs: Vec<u32> = ps::SpirvInterface::scan(&vs_words).map_err(bad)?.inputs.iter().map(|v| v.location).collect();
        let receipt = serde_json::json!({
            "lane": "light1124", "prepare_s": t0.elapsed().as_secs_f64(), "warnings": warnings,
            "vertex": CASTER_VS.2, "pixel": CASTER_PS.2, "profile": at::CASTERS_PROFILE,
            "vertex_payload": pair.vertex.identity().payload_sha256, "fragment_payload": pair.fragment.identity().payload_sha256,
            "vs_inputs": vs_inputs,
            "labels": {"registrations": "STATIC (rows 0x2000/0x4000)", "view_cb_rows_5_8_29_32": "STATIC unread by the caster PS",
                "slice1": "not drawn (host draws no slice-1 casters)", "stride20": "UNRESOLVED (not drawn)"},
        });
        Ok(Some(CasterPair {
            vs_stage: ps::StagePayload::from_shader_payload(pair.vertex.payload()).map_err(bad)?,
            fs_stage: ps::StagePayload::from_shader_payload(pair.fragment.payload()).map_err(bad)?,
            vertex,
            pixel,
            vs_inputs,
            draw,
            receipt,
        }))
    }

    /// The three caster raster variants ([`sh::caster_pipeline_index`] order) over the raw24 stream,
    /// in the 895 caster depth state (`depth`: the policy `CasterPipeline` was built with).
    pub fn create(owner: &PreciseOwner, pair: &CasterPair, depth: DepthPolicy, view_cb: &wgpu::Buffer) -> Result<g::FoliageCasters> {
        let device = owner.device();
        let label = "light1124 foliage shadow casters (vs_models_shadows_v-1 + ps_alpha_threshold_shadows_p-1)";
        let mods = crate::dynoff::create_pair(owner, &pair.vs_stage, &pair.fs_stage, (&pair.vertex, &pair.pixel), label).map_err(bad)?;
        let objects = mods.layout.create(device, label);
        crate::dynoff::register(mods.layout.dynamic(), &objects.bind_group_layouts);
        let state = f::pipeline_state_with(crate::scene_marks::scene_depth_format(device));
        let attributes: Vec<wgpu::VertexAttribute> =
            state.vertex.iter().filter(|(s, _, _)| pair.vs_inputs.contains(s)).map(|(s, format, offset)| wgpu::VertexAttribute { format: *format, offset: *offset, shader_location: *s }).collect();
        if attributes.len() != pair.vs_inputs.len() {
            return Err(bad(format!("caster VS inputs {:?} outside the raw24 stream", pair.vs_inputs)));
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let create = |cull: CasterCull, mirrored: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&objects.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &mods.vertex.module,
                    entry_point: Some(&mods.vertex.entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: state.stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })],
                },
                primitive: sh::caster_variant(cull, mirrored),
                depth_stencil: Some(wgpu::DepthStencilState { format: sh::SHADOW_FORMAT, depth_write_enabled: Some(true), depth_compare: Some(depth.compare), stencil: Default::default(), bias: depth.bias }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState { module: &mods.fragment.module, entry_point: Some(&mods.fragment.entry), compilation_options: Default::default(), targets: &[] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = [create(CasterCull::Back, false), create(CasterCull::None, false), create(CasterCull::Back, true)];
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("caster pipeline validation: {e}")));
        }
        Ok(g::FoliageCasters { pipelines, layouts: objects.bind_group_layouts, vertex: pair.vertex.clone(), pixel: pair.pixel.clone(), draw: pair.draw, view_cb: view_cb.clone() })
    }
    /// Attaches the caster pass to the shared state's raw24 pipeline (before any raw24 window binds).
    pub fn attach(shared: &FoliageShared, casters: g::FoliageCasters) -> Result<()> {
        shared.pipeline.for_draw(false).map_err(bad)?.attach_casters(casters).map_err(bad)
    }

    /// The per-draw caster pipeline index of a window's foliage draws (candidate order = packet
    /// order): `rules[i]` gates draw i into slice 0 by its placement shadowMask; stride-20 draws
    /// have no caster pass. A rule count other than the draw count is refused.
    pub fn gate(rules: &[CasterRule], foliage20: &[bool]) -> Result<Vec<Option<u8>>> {
        if rules.len() != foliage20.len() {
            return Err(bad(format!("{} caster rules for {} foliage draws", rules.len(), foliage20.len())));
        }
        Ok(rules
            .iter()
            .zip(foliage20)
            .map(|(r, f20)| (!f20 && sh::casts_into_slice(0, r.shadow_mask)).then(|| sh::caster_pipeline_index(r.cull, crate::map_standard::mirror_selector(&r.world)) as u8))
            .collect())
    }

    /// Sets a bound window's caster gate from the producer's `foliageDraws` (None: the row has
    /// none). Returns the admitted caster draws; an error withholds this window's casters only.
    pub fn gate_window(caster_gate: &sh::CasterGate, root: &std::path::Path, window: &str, draws: Option<&serde_json::Value>, gpu: &mut g::FoliageWindowGpu) -> std::result::Result<usize, String> {
        if !casters_on() || !gpu.has_caster_groups() {
            // The empty selection over the window's draws (no draw casts), so a pass that
            // records this window's casters with its gate matches its draws (a window without caster groups).
            let n = gpu.foliage20_flags().len();
            gpu.set_caster_gate(vec![None; n])?;
            return Ok(0);
        }
        let draws = draws.ok_or("no foliageDraws in the window row (casters withheld for this window)")?;
        let key = gate_key(window);
        caster_gate.add_generated(root, &key, draws).map_err(|e| e.to_string())?;
        let rules = caster_gate.rules(&key).map_err(|e| e.to_string())?;
        gpu.set_caster_gate(gate(&rules, &gpu.foliage20_flags()).map_err(|e| e.to_string())?)?;
        Ok(gpu.caster_count())
    }

    pub fn faces(caster_gate: &sh::CasterGate, root: &std::path::Path, window: &str, draws: &serde_json::Value) -> std::result::Result<Vec<(u8, bool)>, String> {
        let key = gate_key(window);
        if !caster_gate.has(&key) {
            caster_gate.add_generated(root, &key, draws).map_err(|e| e.to_string())?;
        }
        let rules = caster_gate.rules(&key).map_err(|e| e.to_string())?;
        let fades_arr = draws.as_array();
        Ok(rules
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let face = sh::caster_pipeline_index(r.cull, crate::map_standard::mirror_selector(&r.world)) as u8;
                let fades = fades_arr
                    .and_then(|a| a.get(i))
                    .is_some_and(|d| d["fadeTarget"].as_str().is_some_and(|t| !t.is_empty()) || d["wallTransparency"].as_bool().unwrap_or(false));
                (face, fades)
            })
            .collect())
    }

    /// The pair prepared on the facts worker, handed to the frame thread.
    static SLOT: std::sync::Mutex<Option<std::result::Result<CasterPair, String>>> = std::sync::Mutex::new(None);
    /// Worker side: keeps the outcome of [`prepare`] (call before the raw24 pair is sent).
    pub fn stash(prepared: Result<Option<CasterPair>>) {
        let v = match prepared {
            Ok(Some(p)) => Some(Ok(p)),
            Ok(None) => None,
            Err(e) => Some(Err(e.to_string())),
        };
        if let Ok(mut s) = SLOT.lock() {
            *s = v;
        }
    }
    /// Frame side: the stashed outcome (None: off or nothing prepared).
    pub fn take() -> Option<std::result::Result<CasterPair, String>> {
        SLOT.lock().ok().and_then(|mut s| s.take())
    }
    /// The start line the viewer prints once.
    pub fn start_line(outcome: &std::result::Result<(), String>) -> String {
        format!(
            "FOLIAGE_SHADOW {} (light1124; original foliage casters vs_models_shadows_v-1 + ps_alpha_threshold_shadows_p-1 into slice 0, gated by placement shadowMask from foliageDraws; {}=0 off; casters from the drawn windows, D2R_FOLIAGE_CASTERS_ALL=1 all bound windows; slice 1, stride-20 casters and windows without foliageDraws not drawn)",
            match outcome {
                Ok(()) => "on".to_string(),
                Err(e) => format!("WITHHELD ({e})"),
            },
            SHADOW_ENV
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn rule(mask: u32, cull: CasterCull, mirrored: bool) -> CasterRule {
            let mut world: sh::M4 = [0.; 16];
            world[0] = if mirrored { -1. } else { 1. };
            world[5] = 1.;
            world[10] = 1.;
            world[15] = 1.;
            CasterRule { entity: String::new(), source: String::new(), part: String::new(), shadow_mask: mask, light_mask: None, ghost_roof: false, cull, world, proxy: None }
        }

        /// The gate admits slice-0 placements (shadowMask bit 0) of raw24 draws with the 895 variant rule.
        #[test]
        fn gate_follows_shadow_mask_cull_and_mirror() {
            let rules = [rule(3, CasterCull::Back, false), rule(0, CasterCull::Back, false), rule(1, CasterCull::None, false), rule(3, CasterCull::None, true), rule(3, CasterCull::Back, false), rule(0xc, CasterCull::Back, false)];
            let f20 = [false, false, false, false, true, false];
            assert_eq!(gate(&rules, &f20).unwrap(), vec![Some(0), None, Some(1), Some(2), None, None]);
            assert!(gate(&rules[..2], &f20).is_err());
        }

        /// STATIC: the caster pair prepares through the AlphaThreshold caster route; its VS reads the
        /// raw24 registers 0, 1, 3, 4 and its PS binds b4 (installed game; CPU only).
        #[test]
        #[ignore = "requires the installed game (D2R_GAME_FILES, D2R_CASCLIB); CPU only"]
        fn caster_pair_prepares() {
            let _ = d2r_assets::gamefiles::init_from_env();
            let p = prepare("vulkan").unwrap().expect("switch on in tests");
            assert_eq!(p.vs_inputs, vec![0, 1, 3, 4]);
            let state = f::pipeline_state_with(wgpu::TextureFormat::Depth32FloatStencil8);
            assert!(p.vs_inputs.iter().all(|l| state.vertex.iter().any(|(s, _, _)| s == l)));
            use shader::resource_contract::RegisterClass;
            assert!(p.pixel.resources.iter().any(|r| r.class == RegisterClass::ConstantBuffer && r.register == 4));
            assert!(p.vertex.resources.iter().any(|r| r.class == RegisterClass::ConstantBuffer && r.register == 3));
            assert!(p.vertex.resources.iter().any(|r| r.class == RegisterClass::ConstantBuffer && r.register == 10));
            println!("{}", p.receipt);
        }
    }
}
#[cfg(all(feature = "map-scene", feature = "map-shadow"))]
pub use passes::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_turns_off_only_on_zero() {
        assert!(switch_on(None));
        assert!(switch_on(Some("1")));
        assert!(!switch_on(Some("0")));
        assert!(!switch_on(Some(" 0 ")));
    }
    #[test]
    fn gate_key_is_distinct_from_the_bank_key() {
        assert_eq!(gate_key("w_3_4"), "w_3_4#foliage");
    }
    #[test]
    fn all_windows_opt_in_turns_on_only_on_one() {
        assert!(!diag_on(None));
        assert!(!diag_on(Some("0")));
        assert!(!diag_on(Some("")));
        assert!(diag_on(Some("1")));
        assert!(diag_on(Some(" 1 ")));
        assert_eq!(ALL_WINDOWS_ENV, "D2R_FOLIAGE_CASTERS_ALL");
    }
}
