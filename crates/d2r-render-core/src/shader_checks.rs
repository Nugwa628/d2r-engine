//! perf sprint (2026-11-22): shader modules of the scene passes without wgpu's runtime checks.
//!
//! wgpu writes index / buffer / texel-load clamps and a per-loop iteration bound into every module made
//! with `create_shader_module`. The scene programs are the original, hash-pinned programs, so the
//! clamps guard nothing the original did not already do. `D2R_SHADER_UNCHECKED=1` makes the
//! scene passes' modules with `ShaderRuntimeChecks::unchecked()` (experiment switch, default off).
use std::borrow::Cow;
use std::sync::OnceLock;

pub use crate::wgsl_hooks::{resolve_wgsl, resolve_wgsl_with};

/// `D2R_SHADER_UNCHECKED=1`.
pub fn unchecked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_SHADER_UNCHECKED").is_ok_and(|v| v == "1");
        if on {
            println!("perf SHADER_UNCHECKED on: scene pass modules without wgpu runtime checks");
        }
        on
    })
}

const DEFAULT_SHADER_MEMO_CAP: usize = 512;

struct BoundedMemoBuckets<V> {
    buckets: [std::collections::HashMap<[u8; 32], (V, u64)>; 5],
    cap: usize,
    next_tick: u64,
}

impl<V> BoundedMemoBuckets<V> {
    fn new(cap: usize) -> Self {
        Self {
            buckets: std::array::from_fn(|_| std::collections::HashMap::new()),
            cap,
            next_tick: 0,
        }
    }

    fn len(&self) -> usize {
        self.buckets.iter().map(std::collections::HashMap::len).sum()
    }

    fn bump_tick(&mut self) -> u64 {
        let tick = self.next_tick;
        self.next_tick = self.next_tick.wrapping_add(1);
        tick
    }

    fn get(&mut self, kind: usize, key: &[u8; 32]) -> Option<&V> {
        let tick = self.next_tick;
        let entry = self.buckets[kind].get_mut(key)?;
        self.next_tick = tick.wrapping_add(1);
        entry.1 = tick;
        Some(&entry.0)
    }

    fn insert(&mut self, kind: usize, key: [u8; 32], value: V) -> Option<V> {
        if self.cap == 0 {
            return Some(value);
        }
        let tick = self.bump_tick();
        if let Some((slot, last_used)) = self.buckets[kind].get_mut(&key) {
            *last_used = tick;
            return Some(std::mem::replace(slot, value));
        }
        let evicted = if self.len() >= self.cap {
            self.evict_lru()
        } else {
            None
        };
        self.buckets[kind].insert(key, (value, tick));
        evicted
    }

    fn evict_lru(&mut self) -> Option<V> {
        let mut oldest: Option<(usize, [u8; 32], u64)> = None;
        for (bucket_idx, bucket) in self.buckets.iter().enumerate() {
            for (&key, (_, tick)) in bucket {
                if oldest.is_none_or(|(_, _, best)| *tick < best) {
                    oldest = Some((bucket_idx, key, *tick));
                }
            }
        }
        let (bucket_idx, key, _) = oldest?;
        self.buckets[bucket_idx].remove(&key).map(|(v, _)| v)
    }

    fn clear(&mut self) -> usize {
        let count = self.len();
        for bucket in &mut self.buckets {
            bucket.clear();
        }
        count
    }
}

/// The WGSL modules one device has made, keyed by SHA-256 of their source text so full WGSL
/// source strings are not retained in memory. The memo holds the modules of one device; a call
/// with another device starts it again. Index: runtime checks off (1), depth vertex contract (2).
/// `D2R_SHADER_MODULE_MEMO=0`: every module made anew, as before.
struct Memo {
    modules: BoundedMemoBuckets<wgpu::ShaderModule>,
    device: wgpu::Device,
}
static MEMO: std::sync::Mutex<Option<Memo>> = std::sync::Mutex::new(None);
static MEMO_COUNTS: [std::sync::atomic::AtomicU64; 2] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn wgsl_key(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).into()
}

fn memo_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SHADER_MODULE_MEMO").map_or(true, |v| v.trim() != "0"))
}

fn memo_get(device: &wgpu::Device, kind: usize, key: &[u8; 32]) -> Option<wgpu::ShaderModule> {
    if !memo_on() {
        return None;
    }
    let found = {
        let mut slot = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_mut()
            .filter(|m| m.device == *device)
            .and_then(|m| m.modules.get(kind, key).cloned())
    };
    MEMO_COUNTS[found.is_some() as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    found
}

fn memo_put(device: &wgpu::Device, kind: usize, key: [u8; 32], module: &wgpu::ShaderModule) {
    if !memo_on() {
        return;
    }
    let mut dropped_memo: Option<Memo> = None;
    let evicted = {
        let mut slot = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_none_or(|m| m.device != *device) {
            dropped_memo = slot.replace(Memo {
                device: device.clone(),
                modules: BoundedMemoBuckets::new(DEFAULT_SHADER_MEMO_CAP),
            });
        }
        slot.as_mut()
            .and_then(|m| m.modules.insert(kind, key, module.clone()))
    };
    drop(evicted);
    drop(dropped_memo);
}

/// Drop cached WGSL shader module handles once startup pipeline compilation settles.
pub fn clear_memo() -> usize {
    let old = {
        let mut slot = MEMO.lock().unwrap_or_else(|e| e.into_inner());
        slot.take()
    };
    old.map_or(0, |mut m| m.modules.clear())
}

/// WGSL modules made anew and taken from the memo so far in this process.
pub fn memo_counts() -> (u64, u64) {
    (MEMO_COUNTS[0].load(std::sync::atomic::Ordering::Relaxed), MEMO_COUNTS[1].load(std::sync::atomic::Ordering::Relaxed))
}

/// `device.create_shader_module(desc)`, or the trusted form without runtime checks when the switch is on.
/// A WGSL text this device already has a module of returns that module.
///
/// Named WGSL shader slots pass through `shader.resolve_wgsl` when mod hooks are active; modded
/// WGSL modules always use full wgpu runtime checks even when `D2R_SHADER_UNCHECKED=1`.
pub fn game_checks() -> wgpu::ShaderRuntimeChecks {
    wgpu::ShaderRuntimeChecks {
        force_loop_bounding: false,
        ..wgpu::ShaderRuntimeChecks::checked()
    }
}

pub fn module(device: &wgpu::Device, desc: wgpu::ShaderModuleDescriptor) -> wgpu::ShaderModule {
    module_inner(device, desc, false)
}

pub fn game_module(device: &wgpu::Device, desc: wgpu::ShaderModuleDescriptor) -> wgpu::ShaderModule {
    module_inner(device, desc, true)
}

/// Compile WGSL text after `resolve_wgsl` has already been dispatched once by the caller.
/// Modded shaders (`modded = true`) always use full wgpu runtime checks and bucket 0 memoization.
pub fn wgsl_module_resolved(
    device: &wgpu::Device,
    label: &str,
    text: Cow<'_, str>,
    modded: bool,
    game_shader: bool,
) -> wgpu::ShaderModule {
    let allow_unchecked = !modded && unchecked();
    let use_game = !modded && !allow_unchecked && game_shader;
    let kind = if allow_unchecked {
        1
    } else if use_game {
        4
    } else {
        0
    };
    let key = memo_on().then(|| wgsl_key(&text));
    if let Some(k) = key.as_ref() {
        if let Some(module) = memo_get(device, kind, k) {
            return module;
        }
    }
    let desc = wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(text),
    };
    let module = module_new_mode(device, desc, allow_unchecked, use_game);
    if let Some(k) = key {
        memo_put(device, kind, k, &module);
    }
    module
}

fn module_inner(
    device: &wgpu::Device,
    mut desc: wgpu::ShaderModuleDescriptor,
    game_shader: bool,
) -> wgpu::ShaderModule {
    if let wgpu::ShaderSource::Wgsl(text) = &desc.source {
        let slot = desc.label.unwrap_or("");
        let resolved = resolve_wgsl(slot, text);
        let modded = matches!(resolved, Cow::Owned(_));
        if let Cow::Owned(overridden) = resolved {
            desc.source = wgpu::ShaderSource::Wgsl(Cow::Owned(overridden));
        }
        let wgpu::ShaderSource::Wgsl(final_text) = &desc.source else {
            unreachable!()
        };
        let allow_unchecked = !modded && unchecked();
        let use_game = !modded && !allow_unchecked && game_shader;
        let kind = if allow_unchecked {
            1
        } else if use_game {
            4
        } else {
            0
        };
        let key = memo_on().then(|| wgsl_key(final_text));
        if let Some(k) = key.as_ref() {
            if let Some(module) = memo_get(device, kind, k) {
                return module;
            }
        }
        let module = module_new_mode(device, desc, allow_unchecked, use_game);
        if let Some(k) = key {
            memo_put(device, kind, k, &module);
        }
        return module;
    }
    #[cfg(target_vendor = "apple")]
    if device.adapter_info().backend == wgpu::Backend::Metal {
        if let wgpu::ShaderSource::Naga(module) = &mut desc.source {
            // Leave unsupported input intact so the MSL writer refuses it.
            if module.has_arithmetic_controls() {
                let _ = lower_metal_arithmetic_controls(module.to_mut());
            }
        }
    }
    let allow_unchecked = unchecked();
    module_new_mode(device, desc, allow_unchecked, !allow_unchecked && game_shader)
}

/// naga's MSL writer refuses a module that still carries arithmetic controls, and Metal has no
/// SPIR-V or DXIL precise carrier. Drop those controls and, on a vertex stage, mark the position
/// output invariant for the depth-prepass and color links. This does not
/// preserve the original arithmetic or guarantee cross-backend parity.
pub fn lower_metal_arithmetic_controls(module: &mut naga::Module) -> Result<(), &'static str> {
    if !module.has_arithmetic_controls() {
        return Ok(());
    }
    if module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Vertex) {
        invariant_vertex_position(module)?;
    }
    for (_, function) in module.functions.iter_mut() {
        function.expression_controls.clear();
    }
    for entry in &mut module.entry_points {
        entry.function.expression_controls.clear();
    }
    Ok(())
}

fn module_new_mode(
    device: &wgpu::Device,
    desc: wgpu::ShaderModuleDescriptor,
    allow_unchecked: bool,
    use_game_checks: bool,
) -> wgpu::ShaderModule {
    if allow_unchecked {
        // SAFETY: explicit experiment switch for pinned scene shader modules.
        unsafe { device.create_shader_module_trusted(desc, wgpu::ShaderRuntimeChecks::unchecked()) }
    } else if use_game_checks {
        // SAFETY: keeps all bounds checks; only disables forced loop-bounding counters on translated game shaders.
        unsafe { device.create_shader_module_trusted(desc, game_checks()) }
    } else {
        device.create_shader_module(desc)
    }
}

fn module_new(
    device: &wgpu::Device,
    desc: wgpu::ShaderModuleDescriptor,
    allow_unchecked: bool,
) -> wgpu::ShaderModule {
    module_new_mode(device, desc, allow_unchecked, false)
}

/// Depth prepass and EQUAL color shaders can be linked separately. Keep their final
/// clip-position arithmetic invariant across links. Both links retain their source operations.
pub fn invariant_vertex_position(module: &mut naga::Module) -> Result<(), &'static str> {
    use naga::{Binding, BuiltIn, ShaderStage, TypeInner};

    let [entry] = module.entry_points.as_mut_slice() else { return Err("expected a single vertex entry point"); };
    if entry.stage != ShaderStage::Vertex {
        return Err("expected a vertex stage");
    }
    let result = entry.function.result.as_mut().ok_or("vertex stage has no output")?;
    if let Some(Binding::BuiltIn(BuiltIn::Position { invariant })) = &mut result.binding {
        *invariant = true;
        return Ok(());
    }

    // The result type is also used by the entry's return expression. Replace it in its
    // existing arena slot so that the function and its expressions continue to agree.
    let mut ty = module.types[result.ty].clone();
    if let TypeInner::Struct { members, .. } = &mut ty.inner {
        for member in members {
            if let Some(Binding::BuiltIn(BuiltIn::Position { invariant })) = &mut member.binding {
                if !*invariant {
                    *invariant = true;
                    // Anonymous structs may have a preexisting invariant counterpart.
                    // Keep this handle (including all its expression users) distinct.
                    while module.types.get(&ty).is_some() {
                        ty.name.get_or_insert_with(|| "DepthVertex".into()).push('_');
                    }
                    module.types.replace(result.ty, ty);
                }
                return Ok(());
            }
        }
    }
    Err("vertex stage has no position output")
}

/// Import the original WGSL vertex stage once and apply the same position contract used
/// for IR stages. Fragment shaders still use their normal submission path.
pub fn depth_vertex_wgsl(device: &wgpu::Device, label: &str, text: &str) -> Result<wgpu::ShaderModule, String> {
    let resolved = resolve_wgsl(label, text);
    let modded = matches!(resolved, Cow::Owned(_));
    let allow_unchecked = !modded && unchecked();
    let kind = 2 + allow_unchecked as usize; // loadperf (module memo)
    let key = memo_on().then(|| wgsl_key(&resolved));
    if let Some(k) = key.as_ref() {
        if let Some(module) = memo_get(device, kind, k) {
            return Ok(module);
        }
    }
    let mut ir = naga::front::wgsl::parse_str(&resolved).map_err(|e| e.emit_to_string(&resolved))?;
    invariant_vertex_position(&mut ir).map_err(|e| format!("{label}: {e}"))?;
    let module = module_new_mode(
        device,
        wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Naga(Cow::Owned(ir)),
        },
        allow_unchecked,
        !modded && !allow_unchecked,
    );
    if let Some(k) = key {
        memo_put(device, kind, k, &module);
    }
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::back::hlsl;

    fn hlsl(ir: &naga::Module) -> String {
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all(),
        ).validate(ir).unwrap();
        let mut out = String::new();
        hlsl::Writer::new(&mut out, &hlsl::Options::default(), &hlsl::PipelineOptions::default())
            .write(ir, &info, None).unwrap();
        out
    }

    #[test]
    fn paired_vertex_marks_only_the_final_position_in_hlsl() {
        for src in [
            "@vertex fn main(@location(0) p: vec4f) -> @builtin(position) vec4f { return p * 2.0 + 1.0; }",
            "struct Out { @builtin(position) p: vec4f, @location(0) v: vec4f };
             @vertex fn main(@location(0) p: vec4f) -> Out { return Out(p * 2.0 + 1.0, p); }",
        ] {
            let mut ir = naga::front::wgsl::parse_str(src).unwrap();
            let before = hlsl(&ir);
            invariant_vertex_position(&mut ir).unwrap();
            let after = hlsl(&ir);
            assert!(after.lines().any(|line| line.contains("precise float4") && line.to_lowercase().contains("sv_position")));
            assert_eq!(after.replace("precise ", ""), before);
            invariant_vertex_position(&mut ir).unwrap();
            assert_eq!(hlsl(&ir), after);
        }
    }

    #[test]
    fn reflected_vulkan_path_decorates_position_in_spirv() {
        let src = "@vertex fn main(@location(0) p: vec4f) -> @builtin(position) vec4f { return p; }";
        let mut ir = naga::front::wgsl::parse_str(src).unwrap();
        invariant_vertex_position(&mut ir).unwrap();
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all(),
        ).validate(&ir).unwrap();
        let words = naga::back::spv::write_vec(&ir, &info, &Default::default(), None).unwrap();
        let mut words = &words[5..];
        let (mut invariant, mut position) = (None, None);
        while !words.is_empty() {
            let size = (words[0] >> 16) as usize;
            let operands = &words[1..size];
            if words[0] as u16 == 71 { // OpDecorate
                match operands {
                    [id, 18] => invariant = Some(*id), // Invariant
                    [id, 11, 0] => position = Some(*id), // BuiltIn Position
                    _ => {}
                }
            }
            words = &words[size..];
        }
        assert!(position.is_some());
        assert_eq!(invariant, position);
    }

    fn controlled_vertex() -> naga::Module {
        let src = "@vertex fn main(@location(0) p: vec4f) -> @builtin(position) vec4f { return p * 2.0 + 1.0; }";
        let mut ir = naga::front::wgsl::parse_str(src).unwrap();
        let function = &mut ir.entry_points[0].function;
        let handle = function
            .expressions
            .iter()
            .find(|(_, expression)| matches!(expression, naga::Expression::Binary { op: naga::BinaryOperator::Add, .. }))
            .map(|(handle, _)| handle)
            .unwrap();
        function.expression_controls.insert(handle, naga::ArithmeticControl::NoContraction);
        ir
    }

    fn msl(ir: &naga::Module) -> Result<String, naga::back::msl::Error> {
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(ir)
        .unwrap();
        let mut out = String::new();
        let options = naga::back::msl::Options { lang_version: (2, 4), ..Default::default() };
        let pipeline = naga::back::msl::PipelineOptions::default();
        naga::back::msl::Writer::new(&mut out).write(ir, &info, &options, &pipeline)?;
        Ok(out)
    }

    #[test]
    fn metal_lowering_preserves_controls_when_position_cannot_be_marked() {
        let mut ir = controlled_vertex();
        ir.entry_points[0].function.result = None;
        assert!(lower_metal_arithmetic_controls(&mut ir).is_err());
        assert!(ir.has_arithmetic_controls());
    }

    #[test]
    fn metal_lowering_lets_msl_emit_an_invariant_vertex_position() {
        let mut ir = controlled_vertex();
        assert!(ir.has_arithmetic_controls());
        assert!(matches!(msl(&ir), Err(naga::back::msl::Error::UnsupportedArithmeticControls)));
        lower_metal_arithmetic_controls(&mut ir).unwrap();
        assert!(!ir.has_arithmetic_controls());
        let text = msl(&ir).expect("lowered Metal vertex module");
        assert!(text.contains("invariant"), "{text}");
        lower_metal_arithmetic_controls(&mut ir).unwrap();
        assert_eq!(msl(&ir).unwrap(), text);
    }

    #[test]
    fn metal_lowering_clears_fragment_controls_without_a_position_output() {
        let src = "@fragment fn main(@location(0) p: vec4f) -> @location(0) vec4f { return p + p; }";
        let mut ir = naga::front::wgsl::parse_str(src).unwrap();
        let function = &mut ir.entry_points[0].function;
        let handle = function
            .expressions
            .iter()
            .find(|(_, expression)| matches!(expression, naga::Expression::Binary { op: naga::BinaryOperator::Add, .. }))
            .map(|(handle, _)| handle)
            .unwrap();
        function.expression_controls.insert(handle, naga::ArithmeticControl::NoContraction);
        assert!(matches!(msl(&ir), Err(naga::back::msl::Error::UnsupportedArithmeticControls)));
        lower_metal_arithmetic_controls(&mut ir).unwrap();
        assert!(!ir.has_arithmetic_controls());
        let text = msl(&ir).expect("lowered Metal fragment module");
        assert!(!text.contains("invariant"), "{text}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn metal_device_creates_a_pipeline_from_a_controlled_vertex_module() {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(desc);
        let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .expect("Metal adapter");
        assert_eq!(adapter.get_info().backend, wgpu::Backend::Metal);
        let (device, _queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("metal precise lowering"),
            ..Default::default()
        }))
        .expect("Metal device");

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let vs = module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("controlled vertex"),
                source: wgpu::ShaderSource::Naga(Cow::Owned(controlled_vertex())),
            },
        );
        let fs_src = "@fragment fn main() -> @location(0) vec4f { return vec4f(1.0); }";
        let fs = module(
            &device,
            wgpu::ShaderModuleDescriptor {
                label: Some("plain fragment"),
                source: wgpu::ShaderSource::Wgsl(fs_src.into()),
            },
        );
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("metal precise lowering"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("metal precise lowering"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 0,
                        shader_location: 0,
                    }],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &fs,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let err = crate::block_on(scope.pop());
        assert!(err.is_none(), "Metal rejected the lowered controlled vertex module: {err:?}");
    }

    #[test]
    fn fragment_position_is_an_input_and_remains_untouched() {
        let src = "@fragment fn main(@builtin(position) p: vec4f) -> @location(0) vec4f { return p; }";
        let mut ir = naga::front::wgsl::parse_str(src).unwrap();
        let before = hlsl(&ir);
        assert!(invariant_vertex_position(&mut ir).is_err());
        assert_eq!(hlsl(&ir), before);
    }

    #[test]
    fn bounded_memo_buckets_evicts_lru_across_kinds() {
        let mut cache = BoundedMemoBuckets::new(3);
        let k0 = [0u8; 32];
        let k1 = [1u8; 32];
        let k2 = [2u8; 32];
        let k3 = [3u8; 32];
        let k4 = [4u8; 32];

        assert_eq!(cache.insert(0, k0, "k0"), None);
        assert_eq!(cache.insert(1, k1, "k1"), None);
        assert_eq!(cache.insert(2, k2, "k2"), None);
        assert_eq!(cache.len(), 3);

        assert_eq!(cache.get(0, &k0), Some(&"k0"));

        assert_eq!(cache.insert(3, k3, "k3"), Some("k1"));
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(1, &k1), None);
        assert_eq!(cache.get(0, &k0), Some(&"k0"));
        assert_eq!(cache.get(2, &k2), Some(&"k2"));
        assert_eq!(cache.get(3, &k3), Some(&"k3"));

        assert_eq!(cache.insert(0, k0, "k0_v2"), Some("k0"));
        assert_eq!(cache.len(), 3);

        assert_eq!(cache.insert(1, k4, "k4"), Some("k2"));
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(2, &k2), None);
        assert_eq!(cache.get(0, &k0), Some(&"k0_v2"));
        assert_eq!(cache.get(3, &k3), Some(&"k3"));
        assert_eq!(cache.get(1, &k4), Some(&"k4"));

        assert_eq!(cache.clear(), 3);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.clear(), 0);
    }

    #[test]
    fn clear_memo_is_idempotent() {
        let _ = clear_memo();
        assert_eq!(clear_memo(), 0);
    }

    #[test]
    fn game_checks_disables_only_force_loop_bounding() {
        const PROGRAM: &str = "@group(0) @binding(0) var<uniform> c: vec4<u32>;
fn table(i: u32) -> u32 { var t = array<u32, 4>(3u, 1u, 4u, 1u); t[c.x] = 5u; return t[i]; }
fn turns(n: u32) -> u32 { var i = 0u; loop { if (i >= n) { break; } i = i + 3u; } return i; }
@fragment fn main() -> @location(0) vec4<f32> { return vec4<f32>(f32(table(c.y) + turns(c.z))); }";

        let compile = |checks: wgpu::ShaderRuntimeChecks| {
            let module = naga::front::wgsl::parse_str(PROGRAM)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(PROGRAM)));
            let info = naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap();
            let options = hlsl::Options {
                shader_model: hlsl::ShaderModel::V6_0,
                restrict_indexing: checks.bounds_checks,
                force_loop_bounding: checks.force_loop_bounding,
                ..Default::default()
            };
            let mut out = String::new();
            hlsl::Writer::new(&mut out, &options, &hlsl::PipelineOptions::default())
                .write(&module, &info, None)
                .unwrap();
            out
        };

        fn body<'a>(text: &'a str, name: &str) -> &'a str {
            let from = text.find(&format!(" {name}(")).unwrap_or_else(|| panic!("{name}\n{text}"));
            &text[from..from + text[from..].find("\n}").unwrap()]
        }

        let (game, own) = (game_checks(), wgpu::ShaderRuntimeChecks::checked());
        assert!(!game.force_loop_bounding && own.force_loop_bounding);
        assert_eq!(
            format!("{:?}", wgpu::ShaderRuntimeChecks { force_loop_bounding: true, ..game }),
            format!("{own:?}")
        );

        let (game_hlsl, own_hlsl) = (compile(game), compile(own));
        assert!(body(&game_hlsl, "turns").contains("while(true)") && !game_hlsl.contains("loop_bound"), "{game_hlsl}");
        assert!(body(&own_hlsl, "turns").contains("loop_bound"), "{own_hlsl}");
        assert!(game_hlsl.contains("[min(uint("), "{game_hlsl}");
    }
}
