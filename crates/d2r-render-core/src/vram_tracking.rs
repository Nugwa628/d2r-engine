//! 900: the process's local video-memory budget and usage on the rendering
//! adapter (DXGI `IDXGIAdapter3::QueryVideoMemoryInfo`, local segment group).
//! WDDM accounts per process for every API, so the same query serves the D3D12
//! and the Vulkan backend. The adapter is matched by PCI vendor/device id (the
//! values wgpu reports in `AdapterInfo`). Raw COM calls through the stable
//! vtable slots; `None` when unavailable (no DXGI 1.4 adapter).
//!
//! Linux: the same figures from Vulkan's `VK_EXT_memory_budget`, read on the physical device of the wgpu device
//! last given to [`keep`]. `None` without such a device or without the extension.

/// Bytes of the local (device) segment for this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct VideoMemory {
    /// OS budget for this process.
    pub budget: u64,
    /// This process's current usage.
    pub usage: u64,
}

#[cfg(windows)]
pub fn query(vendor: u32, device: u32) -> Option<VideoMemory> {
    // SAFETY: COM calls on interfaces obtained from DXGI, released after use;
    // vtable slots are the documented IDXGIFactory1 / IDXGIAdapter1/3 layouts.
    unsafe { imp::query(vendor, device) }
}
#[cfg(not(windows))]
pub fn query(vendor: u32, device: u32) -> Option<VideoMemory> {
    kept_heaps(vendor, device).map(|h| h.local.0)
}
/// LUID high/low and dedicated capacity of the adapter serving the local DXGI query.
#[cfg(windows)]
pub fn dedicated_adapter(vendor: u32, device: u32) -> Option<(u32, u32, u64)> {
    // SAFETY: same COM lifetime and matching adapter as query().
    unsafe { imp::query_details(vendor,device,0).map(|(_, id)|id) }
}
#[cfg(windows)]
pub fn largest_dedicated() -> Option<u64> {
    // SAFETY: COM enumeration of hardware DXGI adapters, released after use.
    unsafe { imp::largest_dedicated() }
}
#[cfg(not(windows))]
pub fn largest_dedicated() -> Option<u64> {
    None
}
/// The device whose physical device the Linux budget query reads, with its PCI ids.
#[cfg(not(windows))]
struct KeptDevice {
    ids: (u32, u32),
    device: wgpu::Device,
    // Extension support is per physical device, not process-wide.
    supports_budget: std::sync::OnceLock<bool>,
}
#[cfg(not(windows))]
static KEPT: std::sync::Mutex<Option<std::sync::Arc<KeptDevice>>> = std::sync::Mutex::new(None);

/// Keeps `device` for the budget query (Linux; DXGI needs no device). A later device replaces it.
pub fn keep(device: &wgpu::Device, info: &wgpu::AdapterInfo) {
    #[cfg(not(windows))]
    {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.as_ref().is_none_or(|k| k.device != *device) {
            *kept = Some(std::sync::Arc::new(KeptDevice {
                ids: (info.vendor, info.device),
                device: device.clone(),
                supports_budget: std::sync::OnceLock::new(),
            }));
        }
    }
    #[cfg(windows)]
    let _ = (device, info);
}

/// Drops the kept device with its closed world.
pub fn forget() {
    #[cfg(not(windows))]
    {
        *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The largest device-local and the largest other memory heap: (budget and usage of this process, heap size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heaps {
    pub local: (VideoMemory, u64),
    pub other: (VideoMemory, u64),
}

/// Picks [`Heaps`] from `(device local, size, budget, usage)` rows. `None` without a device-local budget.
/// The largest device-local heap is used alone: a card without resizable BAR has a second, 256 MiB one.
pub fn pick_heaps(rows: &[(bool, u64, u64, u64)]) -> Option<Heaps> {
    let largest = |local: bool| {
        rows.iter().filter(|r| r.0 == local).max_by_key(|r| r.1).map(|r| (VideoMemory { budget: r.2, usage: r.3 }, r.1))
    };
    let local = largest(true).filter(|(v, _)| v.budget > 0)?;
    Some(Heaps { local, other: largest(false).unwrap_or((VideoMemory { budget: 0, usage: 0 }, 0)) })
}

#[cfg(not(windows))]
fn kept_heaps(vendor: u32, device: u32) -> Option<Heaps> {
    let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|k| k.ids == (vendor, device)).cloned()?;
    vulkan_heaps(&kept.device, &kept.supports_budget)
}

/// Whether the driver offers `VK_EXT_memory_budget`. The property query needs only that, not the extension enabled on
/// the device: wgpu leaves it out on RADV, whose figures drift with imported dmabufs, which this program has none of.
#[cfg(all(unix, not(target_vendor = "apple")))]
unsafe fn offered(hal: &wgpu::hal::vulkan::Device) -> bool {
    // SAFETY: the caller's guard keeps the instance and the physical device alive.
    unsafe { hal.shared_instance().raw_instance().enumerate_device_extension_properties(hal.raw_physical_device()) }
        .is_ok_and(|all| all.iter().any(|e| e.extension_name_as_c_str() == Ok(ash::ext::memory_budget::NAME)))
}

#[cfg(all(unix, not(target_vendor = "apple")))]
fn vulkan_heaps(device: &wgpu::Device, supported: &std::sync::OnceLock<bool>) -> Option<Heaps> {
    use ash::vk;
    // SAFETY: the raw handles are borrowed while the hal device guard is alive; only an instance-level property
    // query is made, on a physical device that offers the extension of the chained structure.
    unsafe {
        let hal = device.as_hal::<wgpu::hal::api::Vulkan>()?;
        if hal.shared_instance().instance_api_version() < vk::API_VERSION_1_1 || !*supported.get_or_init(|| offered(&hal)) {
            return None;
        }
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut p2 = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        hal.shared_instance().raw_instance().get_physical_device_memory_properties2(hal.raw_physical_device(), &mut p2);
        let memory = p2.memory_properties;
        let rows: Vec<_> = memory.memory_heaps_as_slice().iter().enumerate()
            .map(|(i, h)| (h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL), h.size, budget.heap_budget[i], budget.heap_usage[i]))
            .collect();
        pick_heaps(&rows)
    }
}
#[cfg(all(not(windows), any(not(unix), target_vendor = "apple")))]
fn vulkan_heaps(_device: &wgpu::Device, _supported: &std::sync::OnceLock<bool>) -> Option<Heaps> {
    None
}

#[cfg(not(windows))]
pub fn dedicated_adapter(_vendor: u32, _device: u32) -> Option<(u32, u32, u64)> { None }

/// arrow A0: (local, non-local) segment groups. Non-local is the
/// system memory the adapter uses for this process (shared / demoted resources).
#[cfg(windows)]
pub fn query_segments(vendor: u32, device: u32) -> Option<(VideoMemory, VideoMemory)> {
    // SAFETY: as [`query`].
    unsafe { Some((imp::query_group(vendor, device, 0)?, imp::query_group(vendor, device, 1).unwrap_or(VideoMemory { budget: 0, usage: 0 }))) }
}
#[cfg(not(windows))]
pub fn query_segments(vendor: u32, device: u32) -> Option<(VideoMemory, VideoMemory)> {
    kept_heaps(vendor, device).map(|h| (h.local.0, h.other.0))
}

/// perfb OP10: the device figures the game's Video options VRAM Usage bar reads (STATIC; public summary
/// in the wiki page Viewer perfb). The game fills its bar
/// with min(settings estimate, `total`) / `total` and turns it red above `budget`; its getter takes the adapter's
/// `DXGI_ADAPTER_DESC1::DedicatedVideoMemory` as the total and the local segment group's OS `Budget` as the
/// threshold, or 9/10 of the total when DXGI reports a zero budget (then its local usage stays 0). The game's
/// numerator is not a device figure: it estimates its render targets and texture pool from the selected settings.
/// The total is `SharedSystemMemory` instead (and the shared field 0) when the device is a unified-memory adapter:
/// the game's pm_dx12 device sets that flag from `ID3D12Device::CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE)`
/// `.UMA` on node 0 (its pm_dx11 device from `D3D11_FEATURE_D3D11_OPTIONS2.UnifiedMemoryArchitecture`); STATIC.
/// The viewer resolves the flag only on its D3D12 device ([`AdapterKey::uma`]); on Vulkan it stays `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BarMemory {
    /// 100 % of the bar: `DedicatedVideoMemory` of the matched adapter, or `SharedSystemMemory` when `uma` is true.
    pub total: u64,
    /// Local `Budget`, or 9/10 of `total` when DXGI reports 0: the red threshold.
    pub budget: u64,
    /// Local `CurrentUsage` of this process (0 when the budget is substituted, as in the game).
    pub usage: u64,
    /// `SharedSystemMemory` of the adapter.
    pub shared: u64,
    /// Viewer field: `budget` is the OS budget (false: substituted). Callers that need the OS budget itself
    /// (the residency check, which [`query`] serves with `None` on a zero budget) filter on it.
    pub os_budget: bool,
    /// The game's unified-memory flag for this adapter: `Some(true)` takes the shared total, `Some(false)` the
    /// dedicated one; `None`: not resolved for this device or backend (the dedicated total is reported, unchanged).
    pub uma: Option<bool>,
}

/// The game's bar figures from the adapter description and the local segment query, flag unresolved (pure).
pub fn bar_memory(dedicated: u64, shared: u64, local: Option<VideoMemory>) -> BarMemory {
    bar_memory_uma(dedicated, shared, local, None)
}

/// The game's bar figures with its unified-memory flag (pure; STATIC rule): under the flag the total is the shared
/// system memory and the shared field 0; the zero-budget substitute is 9/10 of that total.
pub fn bar_memory_uma(dedicated: u64, shared: u64, local: Option<VideoMemory>, uma: Option<bool>) -> BarMemory {
    let (total, shared) = if uma == Some(true) { (shared, 0) } else { (dedicated, shared) };
    match local {
        Some(v) if v.budget > 0 => BarMemory { total, budget: v.budget, usage: v.usage, shared, os_budget: true, uma },
        // the game computes total * 9 / 10 in 64-bit integers
        _ => BarMemory { total, budget: (total as u128 * 9 / 10) as u64, usage: 0, shared, os_budget: false, uma },
    }
}

/// The adapter the viewer renders on, for the bar query. `luid` (high, low) selects the DXGI adapter exactly, so a
/// hybrid or multi-GPU system reads the device wgpu chose even when two adapters share the PCI ids; without it the
/// first DXGI adapter with `vendor`/`device` is taken (as [`query`]). `uma`: the game's flag, see [`BarMemory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AdapterKey {
    pub vendor: u32,
    pub device: u32,
    pub luid: Option<(u32, u32)>,
    pub uma: Option<bool>,
}

/// The viewer's adapter key.
/// - D3D12 device: the device's own adapter LUID (`ID3D12Device::GetAdapterLuid`) and the game's query
///   `CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE)` on node 0 (`UMA`). A failed feature query leaves `uma: None`
///   (the game then reads an adapter-description byte whose source is UNRESOLVED; no substitute here).
/// - Vulkan device: the physical device's LUID from `VkPhysicalDeviceIDProperties` (core Vulkan 1.1,
///   `vkGetPhysicalDeviceProperties2`) when `deviceLUIDValid`, so the DXGI walk reads the same adapter exactly;
///   `uma` stays `None`: the game's flag is a D3D feature query, the viewer holds no D3D device on this backend and
///   creates none for the options row, and no Vulkan property is established as equivalent (UNRESOLVED).
///   Without Vulkan 1.1 on both instance and device, or with an invalid LUID, the PCI ids are matched as before.
#[cfg(all(windows, feature = "map-display"))]
pub fn adapter_key(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> AdapterKey {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE_ARCHITECTURE, D3D12_FEATURE_DATA_ARCHITECTURE};
    let mut key = AdapterKey { vendor: info.vendor, device: info.device, luid: None, uma: None };
    // SAFETY: each raw handle is borrowed while its hal device guard is alive (the guard is dropped at the end of
    // its closure); only GetAdapterLuid / CheckFeatureSupport (free-threaded device methods, zeroed structure of
    // the documented size) and the instance-level property query are called.
    unsafe {
        let dx12 = device.as_hal::<wgpu::hal::api::Dx12>().map(|h| {
            let raw = h.raw_device();
            let l = raw.GetAdapterLuid();
            let mut a = D3D12_FEATURE_DATA_ARCHITECTURE::default();
            let ok = raw.CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE, (&mut a as *mut D3D12_FEATURE_DATA_ARCHITECTURE).cast(), size_of::<D3D12_FEATURE_DATA_ARCHITECTURE>() as u32).is_ok();
            ((l.HighPart as u32, l.LowPart), ok.then(|| a.UMA.as_bool()))
        });
        if let Some((luid, uma)) = dx12 {
            key.luid = Some(luid);
            key.uma = uma;
        } else {
            #[cfg(feature = "vulkan")]
            {
                key.luid = device.as_hal::<wgpu::hal::api::Vulkan>().and_then(|h| vulkan_luid(h.shared_instance().raw_instance(), h.shared_instance().instance_api_version(), h.raw_physical_device()));
            }
        }
    }
    key
}

/// The Vulkan physical device's LUID as DXGI's (high, low) pair (`VkPhysicalDeviceIDProperties::deviceLUID` is the
/// bytes of a Windows `LUID`: `LowPart` then `HighPart`); `None` below Vulkan 1.1 or when `deviceLUIDValid` is false.
#[cfg(all(windows, feature = "map-display", feature = "vulkan"))]
unsafe fn vulkan_luid(instance: &ash::Instance, instance_api: u32, phd: ash::vk::PhysicalDevice) -> Option<(u32, u32)> {
    use ash::vk;
    if instance_api < vk::API_VERSION_1_1 || unsafe { instance.get_physical_device_properties(phd) }.api_version < vk::API_VERSION_1_1 {
        return None;
    }
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    unsafe { instance.get_physical_device_properties2(phd, &mut p2) };
    if id.device_luid_valid == vk::FALSE {
        return None;
    }
    luid_from_bytes(id.device_luid)
}

/// The (high, low) pair of a Windows `LUID` stored as its 8 bytes (little-endian `LowPart`, then `HighPart`).
pub fn luid_from_bytes(b: [u8; 8]) -> Option<(u32, u32)> {
    Some((u32::from_le_bytes(b[4..8].try_into().ok()?), u32::from_le_bytes(b[0..4].try_into().ok()?)))
}
#[cfg(not(all(windows, feature = "map-display")))]
pub fn adapter_key(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> AdapterKey {
    keep(device, info);
    AdapterKey { vendor: info.vendor, device: info.device, luid: None, uma: None }
}

/// The figures of the game's VRAM Usage bar for the adapter with this PCI vendor/device id, flag unresolved.
/// `None` when no DXGI adapter matches or, on Linux, when the Vulkan budget is not available.
pub fn query_bar(vendor: u32, device: u32) -> Option<BarMemory> {
    query_bar_for(AdapterKey { vendor, device, luid: None, uma: None })
}

/// The figures of the game's VRAM Usage bar for this adapter key: one DXGI walk.
#[cfg(windows)]
pub fn query_bar_for(key: AdapterKey) -> Option<BarMemory> {
    // SAFETY: as [`query`].
    unsafe { imp::query_bar(key) }
}
#[cfg(not(windows))]
pub fn query_bar_for(key: AdapterKey) -> Option<BarMemory> {
    kept_heaps(key.vendor, key.device).map(|h| bar_memory(h.local.1, h.other.1, Some(h.local.0)))
}

#[cfg(windows)]
mod imp {
    use super::VideoMemory;
    use std::ffi::c_void;
    use std::ptr::null_mut;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    /// IID_IDXGIFactory1 {770aae78-f26f-4dba-a829-253c83d1b387}
    const IID_FACTORY1: Guid = Guid(0x770a_ae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);
    /// IID_IDXGIAdapter3 {645967a4-1392-4310-a798-8053ce3e93fd}
    const IID_ADAPTER3: Guid = Guid(0x6459_67a4, 0x1392, 0x4310, [0xa7, 0x98, 0x80, 0x53, 0xce, 0x3e, 0x93, 0xfd]);
    #[link(name = "dxgi", kind = "raw-dylib")]
    unsafe extern "system" {
        fn CreateDXGIFactory1(riid: *const Guid, factory: *mut *mut c_void) -> i32;
    }
    /// DXGI_ADAPTER_DESC1
    #[repr(C)]
    struct Desc1 {
        description: [u16; 128],
        vendor: u32,
        device: u32,
        subsys: u32,
        revision: u32,
        dedicated_video: usize,
        dedicated_system: usize,
        shared_system: usize,
        luid_low: u32,
        luid_high: i32,
        flags: u32,
    }
    /// DXGI_QUERY_VIDEO_MEMORY_INFO
    #[repr(C)]
    #[derive(Default)]
    struct Info {
        budget: u64,
        usage: u64,
        available_for_reservation: u64,
        reservation: u64,
    }
    unsafe fn slot<T: Copy>(obj: *mut c_void, i: usize) -> T {
        let vtable = unsafe { *(obj as *const *const *const c_void) };
        let f = unsafe { *vtable.add(i) };
        unsafe { std::mem::transmute_copy::<*const c_void, T>(&f) }
    }
    unsafe fn release(obj: *mut c_void) {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { slot(obj, 2) };
        unsafe { f(obj) };
    }
    pub unsafe fn query(vendor: u32, device: u32) -> Option<VideoMemory> {
        unsafe { query_group(vendor, device, 0) }
    }
    /// `group`: DXGI_MEMORY_SEGMENT_GROUP (0 local, 1 non-local).
    pub unsafe fn query_group(vendor: u32, device: u32, group: u32) -> Option<VideoMemory> {
        unsafe { query_details(vendor,device,group).map(|(usage,_)|usage) }
    }
    /// perfb OP10: the adapter's dedicated / shared capacity and the local segment query of the matched
    /// adapter in one walk; a failed or unavailable query counts as a zero budget, as the game's zeroed structure.
    pub unsafe fn query_bar(key: super::AdapterKey) -> Option<super::BarMemory> {
        let mut factory = null_mut();
        if unsafe { CreateDXGIFactory1(&IID_FACTORY1, &mut factory) } < 0 || factory.is_null() {
            return None;
        }
        let enum1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = unsafe { slot(factory, 12) };
        let mut out = None;
        for i in 0..16u32 {
            let mut adapter = null_mut();
            if unsafe { enum1(factory, i, &mut adapter) } < 0 || adapter.is_null() {
                break;
            }
            let desc1: unsafe extern "system" fn(*mut c_void, *mut Desc1) -> i32 = unsafe { slot(adapter, 10) };
            let mut d: Desc1 = unsafe { std::mem::zeroed() };
            let same = |d: &Desc1| match key.luid {
                Some(l) => (d.luid_high as u32, d.luid_low) == l,
                None => d.vendor == key.vendor && d.device == key.device,
            };
            if unsafe { desc1(adapter, &mut d) } >= 0 && same(&d) {
                let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 = unsafe { slot(adapter, 0) };
                let mut a3 = null_mut();
                let mut local = None;
                if unsafe { qi(adapter, &IID_ADAPTER3, &mut a3) } >= 0 && !a3.is_null() {
                    let qvmi: unsafe extern "system" fn(*mut c_void, u32, u32, *mut Info) -> i32 = unsafe { slot(a3, 14) };
                    let mut info = Info::default();
                    if unsafe { qvmi(a3, 0, 0, &mut info) } >= 0 {
                        local = Some(VideoMemory { budget: info.budget, usage: info.usage });
                    }
                    unsafe { release(a3) };
                }
                out = Some(super::bar_memory_uma(d.dedicated_video as u64, d.shared_system as u64, local, key.uma));
            }
            unsafe { release(adapter) };
            if out.is_some() {
                break;
            }
        }
        unsafe { release(factory) };
        out
    }
    pub unsafe fn largest_dedicated() -> Option<u64> {
        const SOFTWARE: u32 = 2;
        let mut factory = null_mut();
        if unsafe { CreateDXGIFactory1(&IID_FACTORY1, &mut factory) } < 0 || factory.is_null() {
            return None;
        }
        let enum1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = unsafe { slot(factory, 12) };
        let mut largest = None;
        for i in 0..16u32 {
            let mut adapter = null_mut();
            if unsafe { enum1(factory, i, &mut adapter) } < 0 || adapter.is_null() {
                break;
            }
            let desc1: unsafe extern "system" fn(*mut c_void, *mut Desc1) -> i32 = unsafe { slot(adapter, 10) };
            let mut d: Desc1 = unsafe { std::mem::zeroed() };
            if unsafe { desc1(adapter, &mut d) } >= 0 && d.flags & SOFTWARE == 0 {
                largest = largest.max(Some(d.dedicated_video as u64));
            }
            unsafe { release(adapter) };
        }
        unsafe { release(factory) };
        largest
    }
    pub unsafe fn query_details(vendor: u32, device: u32, group: u32) -> Option<(VideoMemory,(u32,u32,u64))> {
        let mut factory = null_mut();
        if unsafe { CreateDXGIFactory1(&IID_FACTORY1, &mut factory) } < 0 || factory.is_null() {
            return None;
        }
        // IDXGIFactory1::EnumAdapters1 = slot 12; IDXGIAdapter1::GetDesc1 = 10;
        // IUnknown::QueryInterface = 0; IDXGIAdapter3::QueryVideoMemoryInfo = 14.
        let enum1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = unsafe { slot(factory, 12) };
        let mut out = None;
        for i in 0..16u32 {
            let mut adapter = null_mut();
            if unsafe { enum1(factory, i, &mut adapter) } < 0 || adapter.is_null() {
                break;
            }
            let desc1: unsafe extern "system" fn(*mut c_void, *mut Desc1) -> i32 = unsafe { slot(adapter, 10) };
            let mut d: Desc1 = unsafe { std::mem::zeroed() };
            if unsafe { desc1(adapter, &mut d) } >= 0 && d.vendor == vendor && d.device == device {
                let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 = unsafe { slot(adapter, 0) };
                let mut a3 = null_mut();
                if unsafe { qi(adapter, &IID_ADAPTER3, &mut a3) } >= 0 && !a3.is_null() {
                    let qvmi: unsafe extern "system" fn(*mut c_void, u32, u32, *mut Info) -> i32 = unsafe { slot(a3, 14) };
                    let mut info = Info::default();
                    if unsafe { qvmi(a3, 0, group, &mut info) } >= 0 && (info.budget > 0 || group != 0) {
                        out = Some((VideoMemory { budget: info.budget, usage: info.usage },(d.luid_high as u32,d.luid_low,d.dedicated_video as u64)));
                    }
                    unsafe { release(a3) };
                }
            }
            unsafe { release(adapter) };
            if out.is_some() {
                break;
            }
        }
        unsafe { release(factory) };
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const M: u64 = 1 << 20;

    /// The largest device-local heap gives the budget; a zero budget counts as no figures.
    #[test]
    fn the_largest_local_heap_is_the_budget() {
        let small_bar = (true, 256 * M, 200 * M, 10 * M);
        let vram = (true, 8_192 * M, 7_000 * M, 3_000 * M);
        let system = (false, 32_000 * M, 30_000 * M, 500 * M);
        let h = pick_heaps(&[small_bar, system, vram]).unwrap();
        assert_eq!(h.local, (VideoMemory { budget: 7_000 * M, usage: 3_000 * M }, 8_192 * M));
        assert_eq!(h.other, (VideoMemory { budget: 30_000 * M, usage: 500 * M }, 32_000 * M));
        assert_eq!(pick_heaps(&[(true, 8_192 * M, 0, 0), system]), None);
        assert_eq!(pick_heaps(&[system]), None);
    }

    /// perfb OP10 (CPU, compile-only here): the game's getter keeps the OS budget and usage, and substitutes
    /// 9/10 of the dedicated memory with zero usage when the budget is 0.
    #[test]
    fn bar_memory_budget_fallback() {
        let b = bar_memory(16_384 * M, 32_000 * M, Some(VideoMemory { budget: 15_000 * M, usage: 3_000 * M }));
        assert_eq!(b, BarMemory { total: 16_384 * M, budget: 15_000 * M, usage: 3_000 * M, shared: 32_000 * M, os_budget: true, uma: None });
        let z = bar_memory(10_000 * M, 0, Some(VideoMemory { budget: 0, usage: 7 * M }));
        assert_eq!((z.total, z.budget, z.usage, z.os_budget), (10_000 * M, 9_000 * M, 0, false));
        assert_eq!(bar_memory(10, 0, None).budget, 9);
    }

    /// perfb OP10 UMA (CPU, compile-only here): under the game's flag the total is the shared memory, the shared
    /// field 0, and the zero-budget substitute 9/10 of the shared total; Some(false) and None keep the dedicated one.
    #[test]
    fn bar_memory_uma_total() {
        let local = Some(VideoMemory { budget: 6_000 * M, usage: 1_000 * M });
        let u = bar_memory_uma(512 * M, 16_000 * M, local, Some(true));
        assert_eq!((u.total, u.shared, u.budget, u.usage, u.uma), (16_000 * M, 0, 6_000 * M, 1_000 * M, Some(true)));
        let z = bar_memory_uma(512 * M, 16_000 * M, None, Some(true));
        assert_eq!((z.total, z.budget, z.os_budget), (16_000 * M, 14_400 * M, false));
        for flag in [Some(false), None] {
            let d = bar_memory_uma(512 * M, 16_000 * M, local, flag);
            assert_eq!((d.total, d.shared, d.uma), (512 * M, 16_000 * M, flag));
        }
    }

    /// perfb OP10 Vulkan LUID (CPU, compile-only here): deviceLUID bytes are a Windows LUID (LowPart first).
    #[test]
    fn luid_bytes_follow_the_windows_layout() {
        assert_eq!(luid_from_bytes([0x78, 0x56, 0x34, 0x12, 0x01, 0, 0, 0]), Some((1, 0x1234_5678)));
    }
}
