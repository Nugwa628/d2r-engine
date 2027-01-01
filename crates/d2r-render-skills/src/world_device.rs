//! world (monster): the world renderer's device recipe in the engine, so every host of the world frame
//! (the d2r-es viewer and the parity client) opens the same device and presents from its instance.
//!
//! Moved without change from the d2r-es viewer's `scene.rs` (`limits_dev`, `memory_hints`, the `map-scene` branch
//! of `open_device`): the same features, limits, memory hints, precise owner (DX12 with the pinned SDK DXC and the
//! instance flags of timeline, or Vulkan through the host's owner hook) and labels. The viewer keeps its
//! `open_device` / `limits_dev` / `memory_hints` entry points and calls these.
//!
//! Domain neutral: nothing here knows a product, a map or a unit. The Vulkan owner is a host hook because the
//! viewer opens it with the optional NGX device extensions (921); a host without DLSS passes
//! [`plain_vulkan_owner`].

/// The device limits the world renderer prepares against (moved from the viewer's `limits_dev`;
/// `Scene::new` checks the opened device against them).
pub fn limits() -> wgpu::Limits {
    let mut l = wgpu::Limits::default();
    l.max_sampled_textures_per_shader_stage = 32;
    l.max_storage_buffer_binding_size = 1 << 30;
    l.max_buffer_size = 1 << 30;
    l.max_compute_invocations_per_workgroup = 512;
    l.max_compute_workgroup_size_z = l.max_compute_workgroup_size_z.max(8);
    l.max_inter_stage_shader_variables = 31; // 887 lit particles (878d)
    l
}

/// 908-int4 AUTHORED allocator policy (placement only, no rendering change; moved from the viewer's
/// `memory_hints`): suballocation blocks of D2R_MEMBLOCK_MIB (default 16 MiB; 0 = wgpu's Performance
/// 128-256 MiB). Same hint on Vulkan.
pub fn memory_hints() -> wgpu::MemoryHints {
    memory_hints_from(std::env::var("D2R_MEMBLOCK_MIB").ok().as_deref())
}

/// [`memory_hints`] for a given D2R_MEMBLOCK_MIB value (unset or junk: 16 MiB).
pub fn memory_hints_from(env: Option<&str>) -> wgpu::MemoryHints {
    let mib: u64 = env.and_then(|v| v.parse().ok()).unwrap_or(16);
    if mib == 0 {
        wgpu::MemoryHints::Performance
    } else {
        wgpu::MemoryHints::Manual { suballocated_device_memory_block_size: (mib << 20)..(mib << 20) }
    }
}

/// Ghostly unit fade: the source linear-depth pass MIN-blends into R32Float. The pinned DX12 adapter always
/// advertises it; the Vulkan path takes it only when offered, and the Ghostly passes report themselves
/// unavailable on a device without it (moved from the viewer's `open_device`).
pub const GHOSTLY_BLEND: wgpu::Features = wgpu::Features::FLOAT32_BLENDABLE;

/// Windows and Linux world hosts require a discrete GPU. Apple Silicon reports its unified-memory
/// GPUs as [`wgpu::DeviceType::IntegratedGpu`], so macOS accepts that type as well.
pub fn world_gpu_accepted(device_type: wgpu::DeviceType) -> bool {
    match device_type {
        wgpu::DeviceType::DiscreteGpu => true,
        wgpu::DeviceType::IntegratedGpu => cfg!(target_os = "macos"),
        _ => false,
    }
}

#[cfg(all(feature = "map-scene", feature = "map-shadow", feature = "map-reflections", feature = "map-display"))]
pub use open::*;

#[cfg(all(feature = "map-scene", feature = "map-shadow", feature = "map-reflections", feature = "map-display"))]
mod open {
    use super::{limits, memory_hints, GHOSTLY_BLEND};
    use crate::map_display as md;
    use crate::map_reflections as refl;
    use crate::map_shadows as sh;
    use crate::map_terrain as t;
    use crate::precise_stage as ps;
    use std::sync::Arc;

    /// The opened world device. The client creates its window surface from `instance` and records its UI with
    /// `device` / `queue`: one device for the world and the UI.
    pub struct WorldDevice {
        pub adapter: wgpu::Adapter,
        pub instance: wgpu::Instance,
        pub device: wgpu::Device,
        pub queue: wgpu::Queue,
        pub info: wgpu::AdapterInfo,
        pub owner: Arc<ps::PreciseOwner>,
    }

    /// The features the world renderer's passes require (terrain, shadows, reflections, display, timestamps).
    pub fn required_features() -> wgpu::Features {
        t::TerrainPipeline::required_features()
            | sh::ShadowTargets::required_features()
            | refl::MapReflections::required_features()
            | wgpu::Features::TIMESTAMP_QUERY
            | md::required_features()
    }

    /// The Vulkan precise owner without device extensions (the viewer's owner hook without DLSS NR).
    pub fn plain_vulkan_owner(adapter: &wgpu::Adapter, desc: wgpu::DeviceDescriptor<'_>) -> Result<ps::VulkanPreciseOwner, String> {
        ps::VulkanPreciseOwner::open(adapter, desc, ps::PreciseMode::NagaIr).map_err(|e| e.to_string())
    }

    /// The host's device recipe: `backend` "vulkan" opens Vulkan through `vulkan_owner` (device label
    /// `vulkan_label`); "metal" opens the Apple Metal owner; any other value opens the pinned-SDK DX12
    /// precise owner (`warp`: WARP dry run).
    pub fn open_world_device(
        backend: &str,
        warp: bool,
        vulkan_label: &str,
        vulkan_owner: &dyn Fn(&wgpu::Adapter, wgpu::DeviceDescriptor<'_>) -> Result<ps::VulkanPreciseOwner, String>,
    ) -> Result<WorldDevice, String> {
        let features = required_features();
        let limits = limits();
        let (instance, adapter, owner) = if backend == "metal" {
            #[cfg(not(target_vendor = "apple"))]
            {
                let _ = (warp, vulkan_label, vulkan_owner);
                return Err(format!("unsupported world backend {backend:?}, expected dx12 or vulkan"));
            }
            #[cfg(target_vendor = "apple")]
            {
                let _ = (warp, vulkan_label, vulkan_owner);
                let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
                desc.backends = wgpu::Backends::METAL;
                let instance = wgpu::Instance::new(desc);
                let adapter = t::pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false })).map_err(|e| e.to_string())?;
                let o = ps::MetalPreciseOwner::open(&adapter, wgpu::DeviceDescriptor { label: Some("world Metal owner"), required_features: features | (adapter.features() & (GHOSTLY_BLEND | crate::scene_marks::SCENE_STENCIL)), required_limits: limits, memory_hints: memory_hints(), ..Default::default() }, ps::PreciseMode::NagaIr).map_err(|e| e.to_string())?;
                (instance, adapter, ps::PreciseOwner::Metal(o))
            }
        } else if backend == "vulkan" {
            ps::VulkanPreciseOwner::require_support().map_err(|e| e.to_string())?;
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = wgpu::Backends::VULKAN;
            let instance = wgpu::Instance::new(desc);
            let adapter = t::pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false })).map_err(|e| e.to_string())?;
            let o = vulkan_owner(&adapter, wgpu::DeviceDescriptor { label: Some(vulkan_label), required_features: features | (adapter.features() & (GHOSTLY_BLEND | crate::scene_marks::SCENE_STENCIL)), required_limits: limits, memory_hints: memory_hints(), ..Default::default() })?;
            #[cfg(not(target_vendor = "apple"))]
            {
                (instance, adapter, ps::PreciseOwner::Vulkan(o))
            }
            #[cfg(target_vendor = "apple")]
            {
                let _ = (instance, adapter, o);
                return Err("Vulkan world backend is unavailable on Apple targets".into());
            }
        } else {
            #[cfg(not(windows))]
            {
                let _ = warp;
                return Err(format!("unsupported world backend {backend:?}, expected metal or vulkan"));
            }
            #[cfg(windows)]
            {
                // The DX12 backend supports in-pass timestamps. Keep the ordinary
                // device request unchanged unless a Standard breakdown is requested.
                let features = if std::env::var("D2R_STANDARD_TIMINGS").as_deref() == Ok("1")
                    && std::env::var_os("D2R_FRAME_TRACE").is_some() {
                    features | wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES
                } else { features };
                let o = ps::dx12::Dx12PreciseOwner::open_with_memory(features | GHOSTLY_BLEND | crate::scene_marks::SCENE_STENCIL, limits, crate::timeline::instance_flags(), warp, /* bundles HOOK cut 5 */ ps::PreciseMode::NagaIr, memory_hints()).map_err(|e| e.to_string())?;
                (o.instance.clone(), o.adapter.clone(), ps::PreciseOwner::Dx12(o))
            }
        };
        let (device, queue, info) = (owner.device().clone(), owner.queue().clone(), owner.adapter_info().clone());
        Ok(WorldDevice { instance, adapter, device, queue, info, owner: Arc::new(owner) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limits and memory hints are the viewer's (moved values; the viewer's `limits_dev` now returns these).
    #[test]
    fn limits_and_memory_hints_are_the_moved_recipe() {
        let l = limits();
        assert_eq!(l.max_sampled_textures_per_shader_stage, 32);
        assert_eq!(l.max_storage_buffer_binding_size, 1 << 30);
        assert_eq!(l.max_buffer_size, 1 << 30);
        assert_eq!(l.max_compute_invocations_per_workgroup, 512);
        assert!(l.max_compute_workgroup_size_z >= 8);
        assert_eq!(l.max_inter_stage_shader_variables, 31);
        let block = |h: wgpu::MemoryHints| match h {
            wgpu::MemoryHints::Manual { suballocated_device_memory_block_size: r } => Some((r.start, r.end)),
            _ => None,
        };
        assert_eq!(block(memory_hints_from(None)), Some((16 << 20, 16 << 20)));
        assert_eq!(block(memory_hints_from(Some("junk"))), Some((16 << 20, 16 << 20)));
        assert_eq!(block(memory_hints_from(Some("64"))), Some((64 << 20, 64 << 20)));
        assert!(matches!(memory_hints_from(Some("0")), wgpu::MemoryHints::Performance));
    }

    #[test]
    fn world_gpu_accepts_discrete_everywhere_and_integrated_on_macos() {
        assert!(world_gpu_accepted(wgpu::DeviceType::DiscreteGpu));
        assert_eq!(
            world_gpu_accepted(wgpu::DeviceType::IntegratedGpu),
            cfg!(target_os = "macos")
        );
        assert!(!world_gpu_accepted(wgpu::DeviceType::Cpu));
        assert!(!world_gpu_accepted(wgpu::DeviceType::VirtualGpu));
        assert!(!world_gpu_accepted(wgpu::DeviceType::Other));
    }
}
