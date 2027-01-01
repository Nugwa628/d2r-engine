//! The terrain cache CS as DXIL for a passthrough compute pipeline on the
//! render device, so the ring is produced where it is sampled (no second device, no readback).
//!
//! The compute device (`terrain_cache_compute::TerrainCacheGpu`, route `sdk-dxc-od`) gets its
//! DXIL from wgpu-hal 30.0.1 DX12: `load_shader` writes HLSL with the pipeline layout's naga
//! options and `compile_dxc` runs the `DynamicDxc` SDK compiler with `InstanceFlags::DEBUG`.
//! This module repeats both steps on the CPU, with no device:
//!
//! - [`hal_hlsl_options`]: the register map of `dx12/device.rs` `create_pipeline_layout` for any
//!   bind group layout list (wgpu-core hands the hal each group's entries sorted by binding):
//!   one space-0 counter per class (CBV / SRV / UAV) over all groups; per group the non-dynamic
//!   entries in binding order, then the samplers as indices 0.. in space 255 with the group's
//!   sampler index buffer as the next SRV, then each dynamic uniform buffer as a root CBV
//!   (`restrict_indexing: true`); after all groups the special-constants CBV (wgpu-core always
//!   requests `NUM_WORK_GROUPS` for compute layouts). Sampler heaps s0 / s2048.
//! - [`terrain_hlsl`]: WGSL front end (the payload wgpu-core parses), validation,
//!   `process_overrides` with no constants, HLSL writer with
//!   `set_experimental_arithmetic_control_inline_isolated(false)` (the compute device
//!   leaves arithmetic-control out-results disabled).
//! - [`compile_dxil`]: the same dxcompiler.dll (`terrain_cache_compute::sdk_dxc`), arguments in
//!   the hal order `[source name] -E <entry> -T cs_6_x -HV 2018 -no-warnings -Ges -Zi -Od`
//!   (`dxc_arguments(debug = true, enable_16bit = false, denormal = None)`; the compute device
//!   requests no features). The source name is the shader module label, as the hal passes
//!   `raw_name`.
//!
//! The shader model is `min(device highest, DXC highest)` (`dx12/adapter.rs`); the DXC part is
//! read here ([`dxc_shader_model`]), the device part needs the GPU and is a parameter.
//!
//! Evidence: STATIC (hal / wgpu-core 30.0.1 source reading) and CPU tests. Byte-equal ring
//! outputs on a passthrough pipeline are a GPU gate not yet run.

use crate::terrain_cache_compute::{RingFormat, layout_entries};
use naga::back::hlsl;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub type Result<T> = std::result::Result<T, String>;

/// Label of the compute device's shader module (`build_pipeline`); the hal passes it to DXC as
/// the source name (first argument).
pub const SOURCE_NAME: &str = "tc original CS";

/// Version of this writer (HLSL options, register map, DXC arguments): a key field of the
/// prepared terrain DXIL (prep `dxil`). Bump it on any change of those.
pub const WRITER_VERSION: u32 = 2;

pub use crate::terrain_cache_compute::{DllIdentity, dll_identity, sdk_dxc_facts, sdk_dxc_identity};

/// The device's highest shader model, as wgpu-hal 30.0.1 DX12 `dx12/adapter.rs` queries it
/// (`CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL)` from 6.9 down). `None` when the device is
/// not DX12 or no 6.x model is supported.
pub fn device_shader_model(device: &wgpu::Device) -> Option<hlsl::ShaderModel> {
    use hlsl::ShaderModel as S;
    use windows::Win32::Graphics::Direct3D12 as D;
    // SAFETY: the raw device is only queried; the hal device outlives this call.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
    let raw = hal.raw_device();
    let models = [
        (D::D3D_SHADER_MODEL_6_9, S::V6_9),
        (D::D3D_SHADER_MODEL_6_8, S::V6_8),
        (D::D3D_SHADER_MODEL_6_7, S::V6_7),
        (D::D3D_SHADER_MODEL_6_6, S::V6_6),
        (D::D3D_SHADER_MODEL_6_5, S::V6_5),
        (D::D3D_SHADER_MODEL_6_4, S::V6_4),
        (D::D3D_SHADER_MODEL_6_3, S::V6_3),
        (D::D3D_SHADER_MODEL_6_2, S::V6_2),
        (D::D3D_SHADER_MODEL_6_1, S::V6_1),
        (D::D3D_SHADER_MODEL_6_0, S::V6_0),
    ];
    for (asked, _) in models {
        let mut data = D::D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: asked };
        // SAFETY: the out structure and its size match D3D12_FEATURE_SHADER_MODEL.
        if unsafe { raw.CheckFeatureSupport(D::D3D12_FEATURE_SHADER_MODEL, (&mut data as *mut D::D3D12_FEATURE_DATA_SHADER_MODEL).cast(), size_of_val(&data) as u32) }.is_ok() {
            return models.iter().find(|(m, _)| *m == data.HighestShaderModel).map(|(_, s)| *s);
        }
    }
    None
}

/// [`compile_terrain`] uses the lower of the device limit and the model supported by
/// the qualified DXC API in this version of wgpu.
pub fn effective_shader_model(device_model: hlsl::ShaderModel, dxc_version: (u32, u32)) -> hlsl::ShaderModel {
    let d = dxc_shader_model(dxc_version.0, dxc_version.1);
    if device_model < d { device_model } else { d }
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// The hal 30.0.1 DX12 register map and naga options for `groups` (see the module docs).
pub fn hal_hlsl_options(groups: &[Vec<wgpu::BindGroupLayoutEntry>], shader_model: hlsl::ShaderModel, limits: &wgpu::Limits) -> Result<hlsl::Options> {
    let mut binding_map = hlsl::BindingMap::default();
    let mut sampler_buffer_binding_map = hlsl::SamplerIndexBufferBindingMap::default();
    let mut bind_cbv = hlsl::BindTarget::default();
    let mut bind_srv = hlsl::BindTarget::default();
    let mut bind_uav = hlsl::BindTarget::default();
    for (index, entries) in groups.iter().enumerate() {
        let group = index as u32;
        let mut entries = entries.clone();
        entries.sort_by_key(|e| e.binding);
        for e in &entries {
            let count = e.count.map_or(1, |c| c.get());
            let bt = match e.ty {
                wgpu::BindingType::Buffer { has_dynamic_offset: true, ty: wgpu::BufferBindingType::Uniform, .. } => continue,
                wgpu::BindingType::Buffer { has_dynamic_offset: true, .. } => return Err("dynamic storage buffers are not mapped".into()),
                wgpu::BindingType::Sampler(_) => continue,
                wgpu::BindingType::ExternalTexture => return Err("external textures are not mapped".into()),
                wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, .. } => &mut bind_cbv,
                wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, .. } | wgpu::BindingType::Texture { .. } | wgpu::BindingType::AccelerationStructure { .. } => &mut bind_srv,
                wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, .. } | wgpu::BindingType::StorageTexture { .. } => &mut bind_uav,
            };
            binding_map.insert(naga::ResourceBinding { group, binding: e.binding }, hlsl::BindTarget { binding_array_size: e.count.map(|c| c.get()), dynamic_storage_buffer_offsets_index: None, ..*bt });
            bt.register += count;
        }
        let mut sampler_index = 0;
        for e in &entries {
            if let wgpu::BindingType::Sampler(_) = e.ty {
                binding_map.insert(
                    naga::ResourceBinding { group, binding: e.binding },
                    hlsl::BindTarget { space: 255, register: sampler_index, binding_array_size: None, dynamic_storage_buffer_offsets_index: None, restrict_indexing: false },
                );
                sampler_index += 1;
            }
        }
        if sampler_index != 0 {
            sampler_buffer_binding_map.insert(hlsl::SamplerIndexBufferKey { group }, bind_srv);
            bind_srv.register += 1;
        }
        for e in &entries {
            if let wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, .. } = e.ty {
                binding_map.insert(naga::ResourceBinding { group, binding: e.binding }, hlsl::BindTarget { binding_array_size: e.count.map(|c| c.get()), restrict_indexing: true, ..bind_cbv });
                bind_cbv.register += e.count.map_or(1, |c| c.get());
            }
        }
    }
    let special_constants_binding = Some(bind_cbv);
    let heap = |register| hlsl::BindTarget { space: 0, register, binding_array_size: None, dynamic_storage_buffer_offsets_index: None, restrict_indexing: false };
    Ok(hlsl::Options {
        experimental_arithmetic_control_out_results: false,
        shader_model,
        binding_map,
        fake_missing_bindings: false,
        special_constants_binding,
        immediates_target: None,
        dynamic_storage_buffer_offsets_targets: Default::default(),
        zero_initialize_workgroup_memory: true,
        restrict_indexing: true,
        sampler_heap_target: hlsl::SamplerHeapBindTargets { standard_samplers: heap(0), comparison_samplers: heap(2048) },
        sampler_buffer_binding_map,
        external_texture_binding_map: Default::default(),
        force_loop_bounding: false,
        task_dispatch_limits: Some(naga::back::TaskDispatchLimits {
            max_mesh_workgroups_per_dim: limits.max_mesh_workgroups_per_dimension,
            max_mesh_workgroups_total: limits.max_mesh_workgroup_total_count,
        }),
        mesh_shader_primitive_indices_clamp: true,
        ray_query_initialization_tracking: true,
    })
}

/// HLSL of the terrain CS WGSL `wgsl` for ring format `format`, as the hal writes it.
/// Returns (text, entry point name in the HLSL).
pub fn terrain_hlsl(wgsl: &str, entry: &str, format: RingFormat, shader_model: hlsl::ShaderModel, limits: &wgpu::Limits) -> Result<(String, String)> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| format!("WGSL: {e}"))?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).map_err(|e| format!("validation: {e:?}"))?;
    let (module, info) = naga::back::pipeline_constants::process_overrides(&module, &info, Some((naga::ShaderStage::Compute, entry)), &Default::default()).map_err(|e| format!("overrides: {e:?}"))?;
    let options = hal_hlsl_options(&layout_entries(format), shader_model, limits)?;
    let pipeline = hlsl::PipelineOptions { entry_point: Some((naga::ShaderStage::Compute, entry.to_string())), multisampled: false };
    let mut text = String::new();
    let mut writer = hlsl::Writer::new(&mut text, &options, &pipeline);
    writer.set_experimental_arithmetic_control_inline_isolated(options.experimental_arithmetic_control_out_results);
    let mut reflection = writer.write(&module, &info, None).map_err(|e| format!("HLSL: {e:?}"))?;
    if reflection.entry_point_names.len() != 1 {
        return Err("HLSL writer: one entry point expected".into());
    }
    let name = reflection.entry_point_names.pop().unwrap().map_err(|e| format!("{e}"))?;
    Ok((text, name))
}

/// The DXC argument list of hal `dxc_arguments` for a compute stage (debug, no 16-bit types, no
/// denormal mode), with the source name first.
pub fn dxc_args(entry: &str, profile: &str, debug: bool) -> Vec<String> {
    let mut a: Vec<String> = [SOURCE_NAME, "-E", entry, "-T", profile, "-HV", "2018", "-no-warnings", "-Ges"].iter().map(|s| s.to_string()).collect();
    if debug {
        a.push("-Zi".into());
        a.push("-Od".into());
    }
    a
}

/// `cs_<sm>` as the hal forms it.
pub fn profile(shader_model: hlsl::ShaderModel) -> String {
    format!("{}_{}", hlsl::shader_stage_to_hlsl_str(naga::ShaderStage::Compute), shader_model.to_str())
}

/// The DXC dynamic library and its compiler object.
pub struct Dxc {
    // Field order: the compiler is released before the library is unloaded.
    compiler: windows::Win32::Graphics::Direct3D::Dxc::IDxcCompiler3,
    _lib: libloading::Library,
    pub path: PathBuf,
    /// Same pinned compiler key used for prepared terrain DXIL lookups.
    pub identity: String,
    pub version: (u32, u32),
}

impl Dxc {
    /// The compute device's compiler, including the shared startup check.
    pub fn sdk() -> Result<Self> {
        Self::open_qualified(crate::dxc::qualified()?)
    }
    pub fn open(path: &Path) -> Result<Self> {
        let dxc = crate::dxc::qualified()?;
        if std::path::absolute(path).map_err(|e| e.to_string())? != dxc.path {
            return Err(format!("{} differs from the selected compiler {}", path.display(), dxc.path.display()));
        }
        Self::open_qualified(dxc)
    }
    fn open_qualified(dxc: &crate::dxc::QualifiedCompiler) -> Result<Self> {
        use windows::Win32::Graphics::Direct3D::Dxc as D;
        use windows_core::Interface;
        let path = &dxc.path;
        let identity = dxc.terrain_key();
        type Create = unsafe extern "system" fn(*const windows_core::GUID, *const windows_core::GUID, *mut *mut core::ffi::c_void) -> windows_core::HRESULT;
        // SAFETY: loading the DXC library runs its initialisation, as wgpu-hal does for DynamicDxc.
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| format!("{}: {e}", path.display()))?;
        let compiler: D::IDxcCompiler3 = unsafe {
            let create: libloading::Symbol<Create> = lib.get(b"DxcCreateInstance").map_err(|e| format!("DxcCreateInstance: {e}"))?;
            let mut raw: Option<D::IDxcCompiler3> = None;
            create(&D::CLSID_DxcCompiler, &D::IDxcCompiler3::IID, (&mut raw as *mut Option<D::IDxcCompiler3>).cast()).ok().map_err(|e| format!("DxcCreateInstance: {e}"))?;
            raw.ok_or("DxcCreateInstance returned nothing")?
        };
        let mut version = (1, 0);
        if let Ok(v) = compiler.cast::<D::IDxcVersionInfo>() {
            unsafe { v.GetVersion(&mut version.0, &mut version.1) }.map_err(|e| format!("GetVersion: {e}"))?;
        }
        if version != dxc.api {
            return Err(format!("DXC API version {version:?} differs from the pinned {:?}", dxc.api));
        }
        Ok(Self { compiler, _lib: lib, path: path.to_path_buf(), identity, version })
    }

    /// The highest shader model of this DXC (`DxcShaderModel::from_dxc_version`).
    pub fn shader_model(&self) -> hlsl::ShaderModel {
        dxc_shader_model(self.version.0, self.version.1)
    }

    /// Compiles `hlsl` with `args` (from [`dxc_args`]); returns the DXIL container.
    pub fn compile(&self, hlsl: &str, args: &[String]) -> Result<Vec<u8>> {
        use windows::Win32::Graphics::Direct3D::Dxc as D;
        let wide: Vec<Vec<u16>> = args.iter().map(|a| a.encode_utf16().chain(std::iter::once(0)).collect()).collect();
        let ptrs: Vec<windows_core::PCWSTR> = wide.iter().map(|w| windows_core::PCWSTR(w.as_ptr())).collect();
        let buffer = D::DxcBuffer { Ptr: hlsl.as_ptr().cast(), Size: hlsl.len(), Encoding: D::DXC_CP_UTF8.0 };
        let res: D::IDxcResult = unsafe { self.compiler.Compile(&buffer, Some(&ptrs), None) }.map_err(|e| format!("Compile: {e}"))?;
        drop(ptrs);
        drop(wide);
        let mut errors: Option<D::IDxcBlobUtf8> = None;
        unsafe { res.GetOutput(D::DXC_OUT_ERRORS, &mut None, &mut errors) }.map_err(|e| format!("GetOutput errors: {e}"))?;
        if let Some(b) = errors {
            let len = unsafe { b.GetStringLength() };
            if len != 0 {
                let text = unsafe { std::slice::from_raw_parts(b.GetStringPointer().0, len) };
                return Err(format!("DXC compile error: {}", String::from_utf8_lossy(text)));
            }
        }
        let status = unsafe { res.GetStatus() }.map_err(|e| format!("GetStatus: {e}"))?;
        status.ok().map_err(|e| format!("DXC status: {e}"))?;
        let mut object: Option<D::IDxcBlob> = None;
        unsafe { res.GetOutput(D::DXC_OUT_OBJECT, &mut None, &mut object) }.map_err(|e| format!("GetOutput object: {e}"))?;
        let b = object.ok_or("DXC returned no object")?;
        Ok(unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()) }.to_vec())
    }
}

/// hal `DxcShaderModel::from_dxc_version` as a naga shader model.
pub fn dxc_shader_model(major: u32, minor: u32) -> hlsl::ShaderModel {
    use hlsl::ShaderModel as S;
    if major > 1 {
        return S::V6_9;
    }
    match minor {
        0 => S::V6_0,
        1 => S::V6_1,
        2 => S::V6_2,
        3 => S::V6_3,
        4 => S::V6_4,
        5 => S::V6_5,
        6 => S::V6_6,
        7 => S::V6_7,
        8 => S::V6_8,
        _ => S::V6_9,
    }
}

/// A DXIL container is signed when its 16-byte digest after the `DXBC` magic is not zero.
pub fn dxil_signed(dxil: &[u8]) -> bool {
    dxil.len() >= 20 && &dxil[..4] == b"DXBC" && dxil[4..20].iter().any(|&b| b != 0)
}

/// The terrain CS compiled for a passthrough pipeline.
#[derive(Clone, Debug)]
pub struct TerrainDxil {
    pub format: RingFormat,
    pub shader_model: hlsl::ShaderModel,
    pub hlsl: String,
    pub hlsl_sha256: String,
    pub entry: String,
    pub args: Vec<String>,
    pub dxil: Vec<u8>,
    pub dxil_sha256: String,
    pub signed: bool,
    pub dxc_identity: String,
    pub dxc_version: (u32, u32),
}

/// The terrain CS (`wgsl`, `entry` from the prepared lift of ring format `format`) as the compute
/// device would compile it, for a device whose highest shader model is `device_model`.
pub fn compile_terrain(dxc: &Dxc, wgsl: &str, entry: &str, format: RingFormat, device_model: hlsl::ShaderModel, limits: &wgpu::Limits) -> Result<TerrainDxil> {
    let dxc_model = dxc.shader_model();
    let shader_model = if device_model < dxc_model { device_model } else { dxc_model };
    let (hlsl, name) = terrain_hlsl(wgsl, entry, format, shader_model, limits)?;
    let args = dxc_args(&name, &profile(shader_model), true);
    let dxil = dxc.compile(&hlsl, &args)?;
    Ok(TerrainDxil {
        format,
        shader_model,
        hlsl_sha256: sha(hlsl.as_bytes()),
        hlsl,
        entry: name,
        args,
        dxil_sha256: sha(&dxil),
        signed: dxil_signed(&dxil),
        dxil,
        dxc_identity: dxc.identity.clone(),
        dxc_version: dxc.version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain_cache_compute::{SAMPLERS, SRV_SLOTS, payload_pin, payload_sha256, prepare_for};

    fn repo() -> PathBuf {
        d2r_assets::gamefiles::require();
        PathBuf::new()
    }
    fn reg(o: &hlsl::Options, group: u32, binding: u32) -> (u8, u32, bool) {
        let t = o.binding_map[&naga::ResourceBinding { group, binding }];
        (t.space, t.register, t.restrict_indexing)
    }

    /// STATIC + CPU: the terrain layout gets b0 (binding 4), root CBV b1 (dynamic binding 7), t0..t7
    /// (SRVs in binding order), sampler indices 0..2 (space 255) with the index buffer at t8, u0..u3
    /// (u4..u7) and the special constants at b2.
    #[test]
    fn terrain_register_map_is_the_hal_map() {
        for f in [RingFormat::Rgba8Unorm, RingFormat::Rgba32Float] {
            let o = hal_hlsl_options(&layout_entries(f), hlsl::ShaderModel::V6_2, &wgpu::Limits::default()).unwrap();
            assert_eq!(reg(&o, 0, 4), (0, 0, false));
            assert_eq!(reg(&o, 0, 7), (0, 1, true));
            let mut slots = SRV_SLOTS;
            slots.sort();
            for (i, t) in slots.iter().enumerate() {
                assert_eq!(reg(&o, 1, *t), (0, i as u32, false), "t{t}");
            }
            for (i, (s, _)) in SAMPLERS.iter().enumerate() {
                assert_eq!(reg(&o, 1, 64 + s), (255, i as u32, false), "sampler {s}");
            }
            let sb = o.sampler_buffer_binding_map[&hlsl::SamplerIndexBufferKey { group: 1 }];
            assert_eq!((sb.space, sb.register), (0, 8));
            for u in 4..8 {
                assert_eq!(reg(&o, 2, u), (0, u - 4, false), "u{u}");
            }
            let sc = o.special_constants_binding.unwrap();
            assert_eq!((sc.space, sc.register), (0, 2));
            assert_eq!(o.binding_map.len(), 2 + 3 + 8 + 4);
            assert!(!o.experimental_arithmetic_control_out_results);
        }
    }

    #[test]
    fn hal_argument_order() {
        assert_eq!(dxc_args("main", "cs_6_2", true), [SOURCE_NAME, "-E", "main", "-T", "cs_6_2", "-HV", "2018", "-no-warnings", "-Ges", "-Zi", "-Od"]);
        assert_eq!(profile(hlsl::ShaderModel::V6_8), "cs_6_8");
        assert_eq!(dxc_shader_model(1, 8), hlsl::ShaderModel::V6_8);
        assert_eq!(dxc_shader_model(1, 9), hlsl::ShaderModel::V6_9);
        assert_eq!(dxc_shader_model(1, 10), hlsl::ShaderModel::V6_9);
        assert_eq!(effective_shader_model(hlsl::ShaderModel::V6_2, (1, 10)), hlsl::ShaderModel::V6_2);
        assert_eq!(dxc_shader_model(2, 0), hlsl::ShaderModel::V6_9);
    }

    /// CPU: the RGBA8 lift compiles with the compute device's DXC and arguments, deterministically,
    /// R1, CPU: the pinned API version (selected without loading DXC) is the compiler's
    /// `IDxcVersionInfo` version, so the prepared-DXIL key's shader model is the model
    /// `compile_terrain` compiles at; the real RGBA8 compile stores and loads back byte-equal
    /// (prep `dxil` store in a temporary folder) and another writer version misses.
    #[test]
    fn prepared_dxil_key_and_round_trip() {
        use crate::prepared::dxil as store;
        let dxc = Dxc::sdk().expect("SDK dxcompiler (D2R_SDK_DXC)");
        let (identity, api_version) = sdk_dxc_facts().unwrap();
        assert_eq!(identity, dxc.identity);
        assert_eq!(api_version, dxc.version, "pinned API = IDxcVersionInfo");
        let limits = wgpu::Limits::default();
        let f = RingFormat::Rgba8Unorm;
        let p = prepare_for(&repo(), &limits, f).expect("original terrain CS lift (installed game files)");
        let pay = payload_sha256(&p).unwrap();
        for device in [hlsl::ShaderModel::V6_6, hlsl::ShaderModel::V6_9] {
            let sm = effective_shader_model(device, api_version);
            let c = compile_terrain(&dxc, p.wgsl().unwrap(), p.entry_point().unwrap(), f, device, &limits).unwrap();
            assert_eq!(c.shader_model, sm, "key model = compiled model ({device:?})");
            let dir = std::env::temp_dir().join(format!("r1-terrain-{}-{device:?}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let key = store::DxilKey { format: f, shader_model: sm, dxc_identity: &identity, writer_version: WRITER_VERSION, limits: &limits };
            store::store_at(&dir, "test-lift", &key, &pay, &serde_json::json!({"test": true}), &c).unwrap();
            let h = store::load_at(&dir, "test-lift", &key).unwrap();
            assert_eq!(h.dxil.dxil, c.dxil);
            assert_eq!((h.dxil.entry.as_str(), h.payload_sha256.as_str()), (c.entry.as_str(), pay.as_str()));
            let other = store::DxilKey { writer_version: WRITER_VERSION + 1, ..key.clone() };
            assert!(store::load_at(&dir, "test-lift", &other).is_err());
            println!("R1 {device:?} -> {sm:?}: {} bytes, dxil {}", c.dxil.len(), &c.dxil_sha256[..16]);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// and the HLSL carries the hal registers. Needs the SDK dxcompiler and the installed game files.
    #[test]
    fn terrain_dxil_is_deterministic() {
        let dxc = Dxc::sdk().expect("SDK dxcompiler (D2R_SDK_DXC)");
        println!("DXC {} {:?} identity {} max {:?}", dxc.path.display(), dxc.version, dxc.identity, dxc.shader_model());
        let limits = wgpu::Limits::default();
        for f in [RingFormat::Rgba8Unorm, RingFormat::Rgba32Float] {
            let p = prepare_for(&repo(), &limits, f).expect("original terrain CS lift (installed game files)");
            assert_eq!(payload_sha256(&p).unwrap(), payload_pin(f));
            let wgsl = p.wgsl().unwrap();
            let entry = p.entry_point().unwrap();
            for sm in [hlsl::ShaderModel::V6_2, hlsl::ShaderModel::V6_9] {
                let a = compile_terrain(&dxc, wgsl, entry, f, sm, &limits).unwrap();
                let b = compile_terrain(&dxc, wgsl, entry, f, sm, &limits).unwrap();
                if let Some(d) = std::env::var_os("D2R_TERRAIN_DXIL_DUMP") {
                    std::fs::write(Path::new(&d).join(format!("terrain-{f:?}-{}.hlsl", a.args[4])), &a.hlsl).unwrap();
                }
                assert_eq!(a.hlsl, b.hlsl);
                assert_eq!(a.dxil, b.dxil, "{f:?} {sm:?}");
                assert!(a.args.ends_with(&["-Zi".to_string(), "-Od".to_string()]));
                assert_eq!(a.args[4], profile(a.shader_model));
                for r in ["register(b0)", "register(b1)", "register(t7)", "register(t8, space0)", "register(u3)", "register(b2)"] {
                    assert!(a.hlsl.contains(r), "{f:?}: {r} missing");
                }
                assert!(!a.hlsl.contains("register(u4)"));
                println!("{f:?} {:?} {} hlsl {} dxil {} bytes {} signed {}", a.shader_model, a.args[4], a.hlsl_sha256, a.dxil_sha256, a.dxil.len(), a.signed);
            }
        }
    }
}
