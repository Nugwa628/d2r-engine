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
    buckets: [std::collections::HashMap<[u8; 32], (V, u64)>; 4],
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
pub fn module(device: &wgpu::Device, mut desc: wgpu::ShaderModuleDescriptor) -> wgpu::ShaderModule {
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
        let kind = allow_unchecked as usize;
        let key = memo_on().then(|| wgsl_key(final_text));
        if let Some(k) = key.as_ref() {
            if let Some(module) = memo_get(device, kind, k) {
                return module;
            }
        }
        let module = module_new(device, desc, allow_unchecked);
        if let Some(k) = key {
            memo_put(device, kind, k, &module);
        }
        return module;
    }
    module_new(device, desc, unchecked())
}

fn module_new(
    device: &wgpu::Device,
    desc: wgpu::ShaderModuleDescriptor,
    allow_unchecked: bool,
) -> wgpu::ShaderModule {
    if allow_unchecked {
        // SAFETY: the scene modules are the pinned original programs (or their fixed host companions);
        // the switch is an explicit experiment.
        unsafe { device.create_shader_module_trusted(desc, wgpu::ShaderRuntimeChecks::unchecked()) }
    } else {
        device.create_shader_module(desc)
    }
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
    let module = module_new(
        device,
        wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Naga(Cow::Owned(ir)),
        },
        allow_unchecked,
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
}
