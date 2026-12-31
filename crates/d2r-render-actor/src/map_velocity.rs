//! dlss stage B: the original pass-0x4 velocity draws of the player actor, only while DLSS
//! Super Resolution runs.
//!
//! Programs (SOURCE: installed original containers through the Iridia translation path; no
//! replacement shader):
//! - VariantMaterial body/armour parts at skinning I=4, ALPHA_THRESHOLD P=S=0:
//!   `vs_models_shadows_v`-4 + `ps_models_velocity_p`-0. The velocity request uses the same
//!   ALPHA_THRESHOLD=A=P+2*S selection as the shadow pair,
//!   so key 0 is the first slice, as `ps_models_shadows_p`-0 is for
//!   the caster (STATIC: same four-variant layout, slice 0 at offset 336).
//!   `ps_models_velocity_p`-0 declares cb3[0..1] only (SOURCE: its DXBC) and reads SV_Position
//!   and the previous clip position (o1 of the VS).
//! - StandardHair parts: `vs_models_shadows_v`-4 + `ps_hair_velocity_p`-0, the same pair the
//!   hair prepass prepares (map_hair "depth" pair), t10 = AlbedoTexture, s0 = table s0.
//!
//! Inputs (VS-4: o0 = skinned position x cb0[0..3] x cb3[21..24]; o1 = previous skinned
//! position x cb0[12..15] x cb3[29..32]):
//! - CB0 = bank root 0 of the frame with rows 12..15 = the previous frame's rows 0..3 (the
//!   actor world). The original retains a copy of the last update.
//!   HYPOTHESIS: the previous rows use the same layout as rows 0..3.
//! - CB2 palette = current pose at j, previous pose at j+256 (as the caster stages it).
//! - VS CB3 = bank root 3 and PS CB3 = bank root 17 of the frame: the scene camera rows, with
//!   rows 29..32 = the previous jittered VP while SR runs (bank_template `set_viewer_previous_vp`)
//!   and rows 0..1 = (W, H, 1/W, 1/H) of the render size.
//!
//! HOST POLICY (labelled in the receipt): the draws run after the stage A camera-only transport
//! and overwrite its vectors on the player's pixels (the original draws the pass-0x4 prepass
//! before colour and clears with `ps_velocity_clear_p`); depth test GREATER_EQUAL against the
//! finished scene depth, no depth write, constant depth bias 64 (the body colour pass is CPU
//! skinned, so an EQUAL test against this GPU-skinned position is not exact); cull none like the
//! host actor colour passes.
//! Multi-instance actors (the cows, monster) share one [`ActorVelocity`] per actor set and
//! keep only per-instance inputs ([`InstanceVelocity`]).
//! UNRESOLVED: missiles, weapons and other moving models keep the stage A vectors.
#![cfg(feature = "map-shadow")]

use crate::map_hair::{HAIR_MAPS, PALETTE_BYTES, RAW28, palette_bytes};
use crate::{Error, Result, need};
use serde_json::{Value, json};
use std::path::Path;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map velocity: {}", s.to_string()))
}

/// `ps_models_velocity_p`-0 (3.3.93847 container; installed game at run time).
pub const BODY_VELOCITY_PS: crate::map_hair::ContainerSlice = (
    "data/hd/shaders/ps_models_velocity_p.bin",
    "fa998b1f63945888253e5cc304d8e57456030e9cc51b5803f7d3671149d01e11",
    3452,
    336,
    520,
    "15b71014e328ab7567a125e34bb43fc013d071ff757f5fcf6247b2d7c9b92da8",
);
pub const BODY_PROFILE: &str = "dlss1162-player-velocity-vs4-models-velocity0-v1";
/// Render-size velocity target of the SR inputs (stage A transport target).
pub const TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// HOST POLICY: constant depth bias of the velocity draws (see module notes).
pub const DEPTH_BIAS: i32 = 64;

/// Use the original previous-VP bank while SR or gameplay NR stages velocity.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_DLSS_SR_VELOCITY").as_deref() != Ok("0")) && d2r_map::bank_template::viewer_previous_vp().is_some()
}

thread_local! {
    static GAMEPLAY_NR_FRAME: std::cell::Cell<Option<GameplayFrame>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
struct GameplayFrame {
    ordinal: u64,
    continuous: bool,
}

pub struct GameplayVelocityScope {
    previous_vp: Option<[f32; 16]>,
    previous_frame: Option<GameplayFrame>,
}

pub fn gameplay_velocity_scope(ordinal: u64, continuous: bool, vp: [f32; 16]) -> GameplayVelocityScope {
    let previous_vp = d2r_map::bank_template::viewer_previous_vp();
    let previous_frame = GAMEPLAY_NR_FRAME.replace(Some(GameplayFrame { ordinal, continuous }));
    d2r_map::bank_template::set_viewer_previous_vp(Some(vp));
    GameplayVelocityScope { previous_vp, previous_frame }
}

impl Drop for GameplayVelocityScope {
    fn drop(&mut self) {
        GAMEPLAY_NR_FRAME.set(self.previous_frame);
        d2r_map::bank_template::set_viewer_previous_vp(self.previous_vp);
    }
}

/// CPU-prepared velocity pairs (no device).
pub struct VelocityPrograms {
    pub body: d2r_shader_iridia::PreparedGraphics,
    pub hair: d2r_shader_iridia::PreparedGraphics,
    pub receipt: Value,
}
impl VelocityPrograms {
    /// `shaders`: the actor's installed hair/caster containers; `ps_models_velocity_p.bin` is
    /// added from the installed CASC storage when absent (never a repository file).
    pub fn prepare(shaders: &crate::map_hair::HairShaders, limits: &wgpu::Limits) -> Result<Self> {
        use d2r_shader::actor::ActorShader as A;
        use d2r_shader_iridia::Stage;
        use d2r_shader_iridia::resource_contract::CallerContract;
        let t0 = std::time::Instant::now();
        let mut sh = shaders.clone();
        let mut from = "actor shader set";
        if sh.get(BODY_VELOCITY_PS.0).is_err() {
            let path = BODY_VELOCITY_PS.0;
            let mut casc = d2r_assets::casc::CascSource::locate().map_err(|e| bad(format!("unresolved input: {path} (CASC: {})", e.0)))?;
            let b = d2r_assets::source::AssetSource::read(&mut casc, path).map_err(|e| bad(format!("unresolved input: {path} ({})", e.0)))?;
            sh.files.push((path.to_string(), b.shared_bytes(), "installed CASC storage (CascSource::locate)"));
            from = "installed CASC storage";
        }
        let version_warnings = sh.version_warnings(&[(BODY_VELOCITY_PS.0, BODY_VELOCITY_PS.1)]);
        for w in &version_warnings {
            eprintln!("{w}");
        }
        let contracts = crate::map_hair::hair_contracts()?;
        let target = crate::map_hair::ActorHairPrograms::target(limits);
        let vp = d2r_shader::actor::profile(A::ActorDepthVertex4);
        let vs = crate::actor_prepare::source_from(&sh, &vp).map_err(|e| bad(format!("{}: {e}", vp.path)))?;
        let body_ps = sh.extract(BODY_VELOCITY_PS, Stage::Fragment)?;
        let vc: CallerContract = serde_json::from_value(contracts["actor"]["ActorDepthVertex4"]["caller"].clone()).map_err(bad)?;
        // AUTHORED host caller of ps_models_velocity_p-0: the constant-buffer row (b3, group 1
        // binding 3, 1536 bytes) of the ps_hair_velocity_p-0 caller; the DXBC declares only cb3.
        let mut pc = contracts["actor"]["HairDepthVelocity0"]["caller"].clone();
        if let Some(rows) = pc["resources"].as_array_mut() {
            rows.retain(|r| r["class"] == "constant_buffer");
        }
        let pc: CallerContract = serde_json::from_value(pc).map_err(bad)?;
        need(pc.resources.len() == 1, "one constant-buffer row in the hair velocity caller")?;
        let draw = d2r_shader_iridia::stage_link::DrawContract { revision: d2r_shader_iridia::stage_link::DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let body = d2r_shader_iridia::prepare_controlled_graphics(BODY_PROFILE, &vs, &body_ps, &vc, &pc, &draw, &target, None).map_err(bad)?;
        body.validate_artifact().map_err(bad)?;
        let hair = crate::map_hair::prepare_pair_with(&sh, &contracts, &target, (A::ActorDepthVertex4, A::HairDepthVelocity0), None).map_err(|e| bad(format!("hair velocity pair: {e}")))?;
        let receipt = json!({
            "vs": {"file": vp.path, "dxbc_sha256": vs.identity().dxbc_sha256, "caller": "embedded map_hair_contracts.json ActorDepthVertex4", "payload": body.vertex.identity().payload_sha256},
            "body_ps": {"file": BODY_VELOCITY_PS.0, "from": from, "dxbc_sha256": body_ps.identity().dxbc_sha256, "payload": body.fragment.identity().payload_sha256, "selection": "ps_models_velocity_p ALPHA_THRESHOLD=0 (VariantMaterial at I=4, P=S=0), slice 0 (STATIC)", "caller": "AUTHORED: cb3 row of the HairDepthVelocity0 caller"},
            "hair_ps": {"file": "data/hd/shaders/ps_hair_velocity_p.bin", "payload": hair.fragment.identity().payload_sha256, "selection": "ps_hair_velocity_p-0 (the hair prepass pair)"},
            "version_warnings": version_warnings,
            "prepare_ms": t0.elapsed().as_secs_f64() * 1e3,
        });
        Ok(Self { body, hair, receipt })
    }
}

struct Draw {
    first: u32,
    count: u32,
    /// 0 body, 1 body IsDoubleSided, 2 hair (all cull none)
    pipeline: usize,
    ps: Vec<wgpu::BindGroup>,
}
/// Immutable mesh state shared by every instance of an actor set (one copy, shared between instances).
struct Mesh {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    bones: Vec<u32>,
    /// 0 body layout, 1 hair layout (VS group 0)
    layout: usize,
    draws: Vec<Draw>,
}

/// GPU side of one actor set's velocity draws, shared by all its instances: pipelines, the
/// unchanged raw28 meshes, the PS groups (PS CB3 = render size rows, the same for every instance).
pub struct ActorVelocity {
    pipelines: [wgpu::RenderPipeline; 3],
    meshes: Vec<Mesh>,
    /// VS group 0 layouts: body, hair
    vs_layouts: [wgpu::BindGroupLayout; 2],
    vs_bindings: [Vec<u32>; 2],
    cb3_ps: wgpu::Buffer,
    draw_word: wgpu::Buffer,
    _sampler: wgpu::Sampler,
    pub receipt: Value,
}
/// Per-instance inputs: CB0 (world + previous world), VS CB3 (bank root 3), one palette per mesh
/// (current pose j, previous pose j+256), and the previous frame's pose and world.
pub struct VelocityInstance {
    cb0: wgpu::Buffer,
    cb3_vs: wgpu::Buffer,
    palettes: Vec<wgpu::Buffer>,
    vs: Vec<wgpu::BindGroup>,
    previous: Option<Vec<[f32; 16]>>,
    previous_world: Option<[u8; 64]>,
}
impl ActorVelocity {
    /// `body`: the Standard (VariantMaterial) caster meshes of the actor (unchanged raw28 +
    /// groups); `hair`: the StandardHair meshes; `views`: the actor's uploaded textures.
    pub fn bind(
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        programs: &VelocityPrograms,
        body: &[crate::map_actor_shadow::CasterMesh],
        hair: &[crate::map_hair::HairMesh],
        views: &[(String, wgpu::TextureView)],
    ) -> Result<Self> {
        use crate::map_shadows as sh;
        use crate::precise_stage as ps;
        use wgpu::util::DeviceExt;
        let device = owner.device();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pair = |p: &d2r_shader_iridia::PreparedGraphics| -> Result<(ps::StagePayload, ps::StagePayload)> {
            Ok((ps::StagePayload::from_shader_payload(p.vertex.payload())?, ps::StagePayload::from_shader_payload(p.fragment.payload())?))
        };
        let (bvs, bfs) = pair(&programs.body)?;
        let (hvs, hfs) = pair(&programs.hair)?;
        let bmods = ps::create_pair(owner, &bvs, &bfs)?;
        let hmods = ps::create_pair(owner, &hvs, &hfs)?;
        let bobj = bmods.layout.create(device, "1162 actor velocity body");
        let hobj = hmods.layout.create(device, "1162 actor velocity hair");
        let formats = [wgpu::VertexFormat::Snorm16x4, wgpu::VertexFormat::Unorm8x4, wgpu::VertexFormat::Uint8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Snorm8x4, wgpu::VertexFormat::Float16x2];
        let attrs: Vec<wgpu::VertexAttribute> =
            RAW28.iter().zip(formats).enumerate().map(|(i, ((off, ..), format))| wgpu::VertexAttribute { format, offset: *off as u64, shader_location: i as u32 }).collect();
        need(crate::map_terrain::HOST_DEPTH == crate::map_terrain::DepthConvention::Reversed, "reversed host depth (original convention)")?;
        // DIAGNOSTIC (never in a package): D2R_DLSS_SR_VELOCITY_DEPTH=always draws without the depth test.
        let compare = if std::env::var("D2R_DLSS_SR_VELOCITY_DEPTH").is_ok_and(|v| v == "always") {
            println!("1162 DLSS SR DIAGNOSTIC: actor velocity depth compare ALWAYS (D2R_DLSS_SR_VELOCITY_DEPTH)");
            wgpu::CompareFunction::Always
        } else {
            wgpu::CompareFunction::GreaterEqual
        };
        let create = |label: &str, mods: &ps::PrecisePipelineModules, layout: &wgpu::PipelineLayout, cull: sh::CasterCull| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &mods.vertex.module,
                    entry_point: Some(&mods.vertex.entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
                },
                primitive: sh::caster_primitive(cull),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::map_terrain::scene_depth_format(), // the scene depth it tests against (depth24)
                    depth_write_enabled: Some(false),
                    depth_compare: Some(compare),
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState { constant: DEPTH_BIAS, slope_scale: 0.0, clamp: 0.0 },
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &mods.fragment.module,
                    entry_point: Some(&mods.fragment.entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: TARGET, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = [
            // HOST POLICY: cull NONE like the host actor colour passes (map_standard base raster);
            // the original pass-0x4 raster of these parts is not established.
            create("1162 actor velocity vs_models_shadows_v-4 + ps_models_velocity_p-0 (cull none)", &bmods, &bobj.pipeline_layout, sh::CasterCull::None),
            create("1162 actor velocity vs_models_shadows_v-4 + ps_models_velocity_p-0 (cull none, IsDoubleSided)", &bmods, &bobj.pipeline_layout, sh::CasterCull::None),
            create("1162 actor velocity vs_models_shadows_v-4 + ps_hair_velocity_p-0 (cull none)", &hmods, &hobj.pipeline_layout, sh::CasterCull::None),
        ];
        let uniform = |label: &str, bytes: &[u8]| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: bytes, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST });
        let cb3_ps = uniform("1162 actor velocity PS CB3 (bank root 17)", &[0u8; 1536]);
        let draw_word = uniform("1162 actor velocity draw base 0", &d2r_shader::draw::uniform_bytes(0));
        let table = crate::map_environment::original_sampler_table(root)?;
        let (sampler, s0_fact) = crate::map_hair::table_sampler(device, table.first().ok_or_else(|| bad("sampler table s0"))?, false)?;
        let vs_bindings = |bindings: &[ps::ReceiptBinding]| -> Result<Vec<u32>> {
            let mut out = vec![];
            for r in bindings {
                need(r.group == 0, "velocity VS bindings in group 0")?;
                need(matches!(r.binding, 0 | 2 | 3 | 127), "velocity VS bindings 0, 2, 3, 127")?;
                out.push(r.binding);
            }
            Ok(out)
        };
        let view = |path: &str| -> Result<&wgpu::TextureView> { views.iter().find(|(p, _)| p == path).map(|(_, v)| v).ok_or_else(|| bad(format!("uploaded {path}"))) };
        // PS groups 1.. of a layout: cb3 = PS CB3, t10 = `t10` (hair), s0 = table s0.
        let ps_groups = |layouts: &[wgpu::BindGroupLayout], bindings: &[ps::ReceiptBinding], t10: Option<&wgpu::TextureView>| -> Result<Vec<wgpu::BindGroup>> {
            let mut out = vec![];
            for (g, layout) in layouts.iter().enumerate().skip(1) {
                let mut e = vec![];
                for r in bindings.iter().filter(|r| r.group as usize == g) {
                    let resource = match (r.binding, r.kind, t10) {
                        (3, _, _) => cb3_ps.as_entire_binding(),
                        (42, ps::BindingKind::Texture { .. }, Some(v)) => wgpu::BindingResource::TextureView(v),
                        (128, ps::BindingKind::Sampler { comparison: false }, Some(_)) => wgpu::BindingResource::Sampler(&sampler),
                        (b, k, _) => return Err(bad(format!("unbound velocity PS binding {g}/{b} {k:?}"))),
                    };
                    e.push(wgpu::BindGroupEntry { binding: r.binding, resource });
                }
                out.push(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1162 actor velocity PS"), layout, entries: &e }));
            }
            Ok(out)
        };
        need(bfs.bindings().iter().all(|r| r.group != 0), "velocity PS bindings outside group 0")?;
        need(hfs.bindings().iter().all(|r| r.group != 0), "hair velocity PS bindings outside group 0")?;
        let albedo = HAIR_MAPS.iter().find(|(s, _)| *s == 10).map(|(_, n)| *n).ok_or_else(|| bad("hair t10 map name"))?;
        let mut meshes = vec![];
        let mut facts = vec![];
        let mesh_gpu = |raw28: &[u8], indices: &[u32]| {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1162 actor velocity raw28"), contents: raw28, usage: wgpu::BufferUsages::VERTEX });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("1162 actor velocity indices"), contents: &indices.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<u8>>(), usage: wgpu::BufferUsages::INDEX });
            (vb, ib)
        };
        for m in body {
            let (vb, ib) = mesh_gpu(&m.raw28, &m.indices);
            let mut draws = vec![];
            for (first, count, double) in &m.groups {
                draws.push(Draw { first: *first, count: *count, pipeline: if *double { 1 } else { 0 }, ps: ps_groups(&bobj.bind_group_layouts, bfs.bindings(), None)? });
            }
            facts.push(json!({"mesh": m.name, "program": "body", "groups": m.groups.len()}));
            meshes.push(Mesh { vb, ib, bones: m.palette.clone(), layout: 0, draws });
        }
        for m in hair {
            let (vb, ib) = mesh_gpu(&m.raw28, &m.indices);
            let mut draws = vec![];
            for g in &m.groups {
                let path = g.maps.get(albedo).ok_or_else(|| bad(format!("{}: hair {albedo}", m.name)))?;
                draws.push(Draw { first: g.first_index, count: g.index_count, pipeline: 2, ps: ps_groups(&hobj.bind_group_layouts, hfs.bindings(), Some(view(path)?))? });
            }
            facts.push(json!({"mesh": m.name, "program": "hair", "groups": m.groups.len()}));
            meshes.push(Mesh { vb, ib, bones: m.palette.clone(), layout: 1, draws });
        }
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("velocity pipeline/bind validation: {e}")));
        }
        let list = |b: &[ps::ReceiptBinding]| -> Vec<Value> { b.iter().map(|r| json!({"group": r.group, "binding": r.binding, "kind": format!("{:?}", r.kind)})).collect() };
        let receipt = json!({
            "programs": programs.receipt,
            "bindings": {"body_vs": list(bvs.bindings()), "body_ps": list(bfs.bindings()), "hair_vs": list(hvs.bindings()), "hair_ps": list(hfs.bindings())},
            "s0": s0_fact,
            "meshes": facts,
            "inputs": "CB0 = bank root 0 + previous rows 0..3 at 12..15 (HYPOTHESIS: same layout); CB2 = pose j + previous pose j+256; VS CB3 = bank root 3, PS CB3 = bank root 17 (rows 29..32 previous jittered VP)",
            "shared": "pipelines, meshes and PS groups once per actor set; per instance only CB0, VS CB3 and one palette per mesh",
            "host_policy": format!("after the stage A transport into the Rg16Float velocity target; cull none (host actor colour raster); depth {compare:?}, no write, constant bias {DEPTH_BIAS} (CPU-skinned body colour pass)"),
            "unresolved": ["missiles, weapons and other moving models keep the stage A camera-only vectors", "original pass order (prepass before colour, ps_velocity_clear_p) not hosted"],
        });
        let vs_layouts = [bobj.bind_group_layouts[0].clone(), hobj.bind_group_layouts[0].clone()];
        let vs_bindings = [vs_bindings(bvs.bindings())?, vs_bindings(hvs.bindings())?];
        Ok(Self { pipelines, meshes, vs_layouts, vs_bindings, cb3_ps, draw_word, _sampler: sampler, receipt })
    }

    /// One instance's buffers and VS groups (no pose yet).
    pub fn instance(&self, device: &wgpu::Device) -> VelocityInstance {
        let uniform = |label: &str, size: usize| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: size as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let cb0 = uniform("1162 actor velocity VS CB0 (bank root 0 + previous world rows 12..15)", 1536);
        let cb3_vs = uniform("1162 actor velocity VS CB3 (bank root 3)", 1536);
        let palettes: Vec<wgpu::Buffer> = self.meshes.iter().map(|_| uniform("1162 actor velocity CB2 palette", PALETTE_BYTES)).collect();
        let vs = self
            .meshes
            .iter()
            .zip(&palettes)
            .map(|(m, palette)| {
                let entries: Vec<wgpu::BindGroupEntry> = self.vs_bindings[m.layout]
                    .iter()
                    .map(|b| wgpu::BindGroupEntry {
                        binding: *b,
                        resource: match b {
                            0 => cb0.as_entire_binding(),
                            2 => palette.as_entire_binding(),
                            3 => cb3_vs.as_entire_binding(),
                            _ => self.draw_word.as_entire_binding(),
                        },
                    })
                    .collect();
                device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("1162 actor velocity VS"), layout: &self.vs_layouts[m.layout], entries: &entries })
            })
            .collect();
        VelocityInstance { cb0, cb3_vs, palettes, vs, previous: None, previous_world: None }
    }

    /// Per-frame rows of the instance's bank and the palettes of its current and previous pose.
    pub fn stage(&self, inst: &mut VelocityInstance, queue: &wgpu::Queue, bank: &[u8], skin: &[[f32; 16]]) -> Result<()> {
        need(bank.len() == crate::map_terrain::BANK_BYTES, "whole28 bank")?;
        let (cb0, world) = cb0_rows(bank, inst.previous_world.as_ref())?;
        self.write_pose(inst, queue, bank, &cb0, skin, inst.previous.as_deref().unwrap_or(skin), None)?;
        inst.previous_world = Some(world);
        let previous = inst.previous.get_or_insert_with(Vec::new);
        previous.clear();
        previous.extend_from_slice(skin);
        Ok(())
    }

    /// Use the previous displayed preview, independent of gameplay's previous-VP bank override.
    /// Preparing a preview dispatch does not advance the caller's displayed-pose history.
    pub fn stage_displayed(
        &self, inst: &VelocityInstance, queue: &wgpu::Queue,
        (bank, skin): (&[u8], &[[f32; 16]]), (old_bank, old_skin): (&[u8], &[[f32; 16]]),
    ) -> Result<()> {
        need(bank.len() == crate::map_terrain::BANK_BYTES && old_bank.len() == bank.len(), "two whole28 preview banks")?;
        const CURRENT_VP: usize = 3 * 1536 + 21 * 16;
        let (cb0, _) = cb0_rows(bank, Some(old_bank[..64].try_into().map_err(bad)?))?;
        self.write_pose(inst, queue, bank, &cb0, skin, old_skin, Some(&old_bank[CURRENT_VP..CURRENT_VP + 64]))
    }

    fn write_pose(
        &self, inst: &VelocityInstance, queue: &wgpu::Queue, bank: &[u8], cb0: &[u8],
        skin: &[[f32; 16]], previous: &[[f32; 16]], previous_vp: Option<&[u8]>,
    ) -> Result<()> {
        let mut cb3: [u8; 1536] = bank[3 * 1536..4 * 1536].try_into().map_err(bad)?;
        if let Some(vp) = previous_vp {
            cb3[29 * 16..33 * 16].copy_from_slice(vp);
        }
        queue.write_buffer(&inst.cb0, 0, cb0);
        queue.write_buffer(&inst.cb3_vs, 0, &cb3);
        queue.write_buffer(&self.cb3_ps, 0, &bank[17 * 1536..18 * 1536]);
        for (m, p) in self.meshes.iter().zip(&inst.palettes) {
            queue.write_buffer(p, 0, &palette_bytes(skin, &m.bones, previous)?);
        }
        Ok(())
    }

    /// Records the instance's velocity draws into the open velocity pass. Returns the draw count.
    pub fn record(&self, inst: &VelocityInstance, pass: &mut wgpu::RenderPass<'_>) -> usize {
        self.record_filtered(inst, pass, |_| false)
    }

    fn record_filtered(&self, inst: &VelocityInstance, pass: &mut wgpu::RenderPass<'_>, hidden: impl Fn(usize) -> bool) -> usize {
        let mut n = 0;
        let mut bound = usize::MAX;
        for (mi, (m, vs)) in self.meshes.iter().zip(&inst.vs).enumerate() {
            if hidden(mi) {
                continue;
            }
            pass.set_vertex_buffer(0, m.vb.slice(..));
            pass.set_index_buffer(m.ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(0, vs, &[]);
            for d in &m.draws {
                if d.pipeline != bound {
                    bound = d.pipeline;
                    pass.set_pipeline(&self.pipelines[bound]);
                }
                for (i, g) in d.ps.iter().enumerate() {
                    pass.set_bind_group(1 + i as u32, g, &[]);
                }
                pass.draw_indexed(d.first..d.first + d.count, 0, 0..1);
                n += 1;
            }
        }
        n
    }
}

/// CB0 of the velocity VS: bank root 0 with rows 12..15 = `previous` rows 0..3 (the current
/// rows when there is no previous frame). Returns the CB0 bytes and this frame's rows 0..3.
pub fn cb0_rows(bank: &[u8], previous: Option<&[u8; 64]>) -> Result<(Vec<u8>, [u8; 64])> {
    need(bank.len() >= 1536, "bank root 0")?;
    let mut cb0 = bank[..1536].to_vec();
    let world: [u8; 64] = cb0[..64].try_into().map_err(bad)?;
    cb0[192..256].copy_from_slice(previous.unwrap_or(&world));
    Ok((cb0, world))
}

/// An actor set's shared velocity state: bound on the first staged instance with SR on, withheld
/// (one line) when an input or translation fails; its instances then keep the stage A vectors.
#[derive(Default)]
pub struct SetVelocity {
    gpu: Option<ActorVelocity>,
    withheld: bool,
    pub ms: f64,
}
impl SetVelocity {
    /// The bound shared state (binds it at the first call; `label` names the actor in the lines).
    pub fn ensure(
        &mut self,
        label: &str,
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        set: &crate::map_actor::ActorSet,
        views: Option<&[(String, wgpu::TextureView)]>,
    ) -> Option<&ActorVelocity> {
        if self.withheld {
            return None;
        }
        if self.gpu.is_none() {
            let t0 = std::time::Instant::now();
            let bound = (|| -> Result<ActorVelocity> {
                let shaders = set.shaders.as_ref().ok_or_else(|| bad("unresolved input: installed hair/caster shader containers"))?;
                let programs = VelocityPrograms::prepare(shaders, &owner.device().limits())?;
                let views = views.ok_or_else(|| bad("uploaded actor textures"))?;
                ActorVelocity::bind(owner, root, &programs, &set.casters, &set.hair, views)
            })();
            self.ms = t0.elapsed().as_secs_f64() * 1e3;
            match bound {
                Ok(v) => {
                    println!("1162 DLSS SR stage B {label} velocity (original pass-0x4 programs, bound in {:.1} ms): {}", self.ms, v.receipt);
                    self.gpu = Some(v);
                }
                Err(e) => {
                    println!("1162 DLSS SR stage B {label} velocity WITHHELD ({e}); it keeps the stage A camera-only vectors");
                    self.withheld = true;
                    return None;
                }
            }
        }
        self.gpu.as_ref()
    }
    pub fn get(&self) -> Option<&ActorVelocity> {
        self.gpu.as_ref()
    }
    pub fn bound(&self) -> bool {
        self.gpu.is_some()
    }
}

/// One instance's velocity state (per drawn unit), staged per frame.
#[derive(Default)]
pub struct InstanceVelocity {
    inst: Option<VelocityInstance>,
    staged: bool,
    last_gameplay_frame: Option<u64>,
    stage_error: bool,
}
impl InstanceVelocity {
    pub fn stage(&mut self, shared: &ActorVelocity, device: &wgpu::Device, queue: &wgpu::Queue, bank: &[u8], skin: &[[f32; 16]]) {
        self.staged = false;
        let inst = self.inst.get_or_insert_with(|| shared.instance(device));
        if let Some(frame) = GAMEPLAY_NR_FRAME.get()
            && (!frame.continuous || self.last_gameplay_frame.and_then(|n| n.checked_add(1)) != Some(frame.ordinal))
        {
            inst.previous = None;
            inst.previous_world = None;
        }
        match shared.stage(inst, queue, bank, skin) {
            Ok(()) => self.staged = true,
            Err(e) if !self.stage_error => {
                println!("1162 DLSS SR stage B actor velocity not staged ({e}); first occurrence only");
                self.stage_error = true;
            }
            Err(_) => {}
        }
    }
    /// Drops this frame's staging (the unit was not drawn after all).
    pub fn unstage(&mut self) {
        self.staged = false;
    }
    /// The staged frame's draws (none when the instance was not staged this frame).
    pub fn record(&mut self, shared: Option<&ActorVelocity>, pass: &mut wgpu::RenderPass<'_>) -> usize {
        self.record_filtered(shared, pass, |_| false)
    }

    /// Body meshes use the caster order, followed by hair in its own order.
    pub fn record_filtered(&mut self, shared: Option<&ActorVelocity>, pass: &mut wgpu::RenderPass<'_>, hidden: impl Fn(usize) -> bool) -> usize {
        if !std::mem::take(&mut self.staged) {
            return 0;
        }
        match (shared, &self.inst) {
            (Some(s), Some(i)) => {
                self.last_gameplay_frame = GAMEPLAY_NR_FRAME.get().map(|frame| frame.ordinal);
                s.record_filtered(i, pass, hidden)
            }
            _ => 0,
        }
    }
}

/// The player's velocity state (one actor set, one instance).
#[derive(Default)]
pub struct Slot {
    set: SetVelocity,
    one: InstanceVelocity,
    pub ms: f64,
}
impl Slot {
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        owner: &crate::precise_stage::PreciseOwner,
        root: &Path,
        queue: &wgpu::Queue,
        set: &crate::map_actor::ActorSet,
        views: Option<&[(String, wgpu::TextureView)]>,
        bank: &[u8],
        skin: &[[f32; 16]],
    ) {
        let t0 = std::time::Instant::now();
        if let Some(shared) = self.set.ensure("player", owner, root, set, views) {
            self.one.stage(shared, owner.device(), queue, bank, skin);
        }
        self.ms = t0.elapsed().as_secs_f64() * 1e3;
    }
    /// The staged frame's draws (none when the actor was not staged this frame).
    pub fn record(&mut self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        self.one.record(self.set.get(), pass)
    }
    pub fn bound(&self) -> bool {
        self.set.bound()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cb0_previous_world_rows() {
        let mut bank = vec![0u8; 1536];
        for (i, b) in bank.iter_mut().enumerate().take(64) {
            *b = i as u8 + 1;
        }
        bank[200] = 0xee;
        let (first, world) = cb0_rows(&bank, None).unwrap();
        assert_eq!(&first[192..256], &bank[..64], "no previous frame: rows 12..15 = current rows 0..3");
        assert_eq!(&world[..], &bank[..64]);
        let mut next = bank.clone();
        next[..64].fill(9);
        let (second, _) = cb0_rows(&next, Some(&world)).unwrap();
        assert_eq!(&second[..64], &next[..64]);
        assert_eq!(&second[192..256], &bank[..64], "rows 12..15 = previous rows 0..3");
        assert_eq!(&second[64..192], &next[64..192]);
        assert_eq!(&second[256..], &next[256..1536]);
    }
    #[test]
    fn body_slice_is_first_of_four() {
        // STATIC: same four-variant layout as ps_models_shadows_p (slice 0 at offset 336).
        assert_eq!(BODY_VELOCITY_PS.3, crate::map_actor_shadow::BODY_PS.3);
        assert_eq!(TARGET, wgpu::TextureFormat::Rg16Float);
    }
}
