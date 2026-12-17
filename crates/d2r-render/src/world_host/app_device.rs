//! Device custody for attached scenes. Surface and outer session custody belong to the app.
use super::scene::{Device, Health};
use crate::map_particles::particle_gpu::imageshare::AppImages;
use crate::map_streaming_gpu as gpu;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Number of live shared `AppGpu` instances in this process.
/// Device-scoped pipeline and resident-ring caches remain warm across `Stage <-> World`
/// transitions while an `AppGpu` is live and are released when the last `AppGpu` drops.
static LIVE_APP_GPUS: AtomicUsize = AtomicUsize::new(0);

/// Returns true while a shared `AppGpu` is alive in this process.
pub(crate) fn has_live_app_gpu() -> bool {
    LIVE_APP_GPUS.load(Ordering::Acquire) > 0
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Stage,
    World,
}

#[derive(Default)]
struct Admission {
    last_issued: u64,
    pending: Option<u64>,
    live: Option<u64>,
    failure: Option<String>,
}
pub struct AppGpu {
    dev: Device,
    adapter: wgpu::Adapter,
    generation: u64,
    health: Arc<Health>,
    admission: Mutex<Admission>,
}

impl Drop for AppGpu {
    fn drop(&mut self) {
        if LIVE_APP_GPUS.fetch_sub(1, Ordering::AcqRel) == 1 {
            crate::map_terrain::release_pipeline_cache();
            crate::map_standard::release_pipeline_cache();
            crate::terrain_cache_compute::release_resident_rings();
            crate::shader_checks::clear_memo();
        }
    }
}
pub struct ImmutableRetention {
    definitions: Arc<super::object_fx::Definitions>,
    gpu: Arc<AppGpu>,
    uploads: gpu::RetainedStore,
    images: Arc<AppImages>,
}
pub struct SceneTicket {
    retained: Arc<ImmutableRetention>,
    serial: u64,
    host: Host,
}
pub struct CancelScene {
    gpu: std::sync::Weak<AppGpu>,
    serial: u64,
}
pub(super) struct Borrowed {
    retained: Arc<ImmutableRetention>,
    serial: u64,
    finished: bool,
}
impl AppGpu {
    pub fn instance(&self) -> &wgpu::Instance {
        &self.dev.instance
    }
    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }
    pub fn device(&self) -> &wgpu::Device {
        &self.dev.device
    }
    pub fn queue(&self) -> &wgpu::Queue {
        &self.dev.queue
    }
    pub fn device_generation(&self) -> u64 {
        self.generation
    }
    pub fn check_health(&self) -> Result<(), String> {
        self.health.checked_events()
    }

    /// The outer app reserves after checking its current SceneUse and before dispatching its opener.
    /// Issuing a newer reservation invalidates any unopened ticket on this app device.
    pub fn reserve(
        self: &Arc<Self>,
        retained: &Arc<ImmutableRetention>,
        host: Host,
    ) -> Result<SceneTicket, String> {
        if !Arc::ptr_eq(self, &retained.gpu) {
            return Err("foreign immutable retention owner".into());
        }
        self.check_health()?;
        let mut a = self
            .admission
            .lock()
            .map_err(|_| "app device admission poisoned")?;
        if let Some(reason) = &a.failure {
            return Err(reason.clone());
        }
        if a.live.is_some() {
            return Err("the previous app scene still owns its device borrow".into());
        }
        a.last_issued = a
            .last_issued
            .checked_add(1)
            .ok_or("app scene serial exhausted")?;
        a.pending = Some(a.last_issued);
        Ok(SceneTicket {
            retained: retained.clone(),
            serial: a.last_issued,
            host,
        })
    }
}
impl CancelScene {
    pub fn scene_serial(&self) -> u64 { self.serial }
    /// Outer phase transition. A claim which already won this lock belongs to the opener's join.
    pub fn revoke_unclaimed(self) {
        if let Some(gpu) = self.gpu.upgrade() {
            let mut a = gpu.admission.lock().unwrap_or_else(|e| e.into_inner());
            if a.pending == Some(self.serial) { a.pending = None; }
        }
    }
    /// Cancel only this dispatched, unclaimed opener. A claimed opener requires checked close.
    pub fn cancel(self) -> Result<(), String> {
        let gpu = self.gpu.upgrade().ok_or("app device retired")?;
        let mut a = gpu
            .admission
            .lock()
            .map_err(|_| "app device admission poisoned")?;
        if a.live.is_some() {
            return Err("app scene already claimed the ticket".into());
        }
        if a.pending != Some(self.serial) {
            return Err("stale app scene cancellation".into());
        }
        a.pending = None;
        Ok(())
    }
}
impl SceneTicket {
    pub fn cancellation(&self) -> CancelScene {
        CancelScene {
            gpu: Arc::downgrade(&self.retained.gpu),
            serial: self.serial,
        }
    }
    pub(super) fn open<T>(
        self,
        host: Host,
        backend: &str,
        build: impl FnOnce(&Borrowed) -> Result<T, String>,
    ) -> Result<(T, Borrowed), String> {
        let gpu = &self.retained.gpu;
        if self.host != host || backend != APP_BACKEND {
            return Err("app scene ticket role or backend differs".into());
        }
        gpu.check_health()?;
        {
            let mut a = gpu
                .admission
                .lock()
                .map_err(|_| "app device admission poisoned")?;
            if let Some(error) = &a.failure {
                return Err(error.clone());
            }
            if a.pending != Some(self.serial) || a.live.is_some() {
                return Err("stale app scene ticket".into());
            }
            a.pending = None;
            a.live = Some(self.serial);
        }
        let borrow = Borrowed {
            retained: self.retained,
            serial: self.serial,
            finished: false,
        };
        match build(&borrow) {
            Ok(value) => Ok((value, borrow)),
            Err(error) => Err(borrow.finish(Err(error)).expect_err("failed construction")),
        }
    }
}
/// Identity of a consumed, checked Stage. Only the live FrontendScene closer can return it.
pub struct ClosedStageGpu {
    pub(super) retained: Arc<ImmutableRetention>,
    serial: u64,
}
impl ClosedStageGpu {
    pub fn device(&self) -> &Arc<AppGpu> { &self.retained.gpu }
    pub fn immutable(&self) -> &Arc<ImmutableRetention> { &self.retained }
    pub fn scene_serial(&self) -> u64 { self.serial }
}
impl Borrowed {
    pub(super) fn entry_lease(&self) -> (u64, u64) {
        (self.retained.gpu.device_generation(), self.serial)
    }
    pub(super) fn stage_identity(&self) -> ClosedStageGpu {
        ClosedStageGpu { retained: self.retained.clone(), serial: self.serial }
    }
    pub(super) fn object_definitions(&self) -> Arc<super::object_fx::Definitions> {
        self.retained.definitions.clone()
    }
    pub(super) fn retirement_device(&self) -> wgpu::Device {
        self.retained.gpu.device().clone()
    }
    pub(super) fn scene_device(&self) -> Device {
        let d = &self.retained.gpu.dev;
        Device {
            instance: d.instance.clone(),
            device: d.device.clone(),
            queue: d.queue.clone(),
            info: d.info.clone(),
            owner: d.owner.clone(),
        }
    }
    pub(super) fn bind_images(&self) -> Result<(), String> {
        crate::host_jobs::bind_app_images(self.retained.images.clone())
    }
    pub(super) fn health(&self, d: &Device) -> Result<Arc<Health>, String> {
        let gpu = &self.retained.gpu;
        if !Arc::ptr_eq(&d.owner, &gpu.dev.owner)
            || d.device != gpu.dev.device
            || d.queue != gpu.dev.queue
        {
            return Err("scene device or precise owner differs from app negotiation".into());
        }
        gpu.check_health()?;
        Ok(gpu.health.clone())
    }
    pub(super) fn upload_limits(&self, requested: gpu::Limits) -> Result<gpu::Limits, String> {
        self.retained.uploads.limits_for_host(requested)
    }

    pub(super) fn uploads(
        &self,
        d: &Device,
        limits: gpu::Limits,
        scope: gpu::UploadScope,
    ) -> Result<gpu::UploadQueue, String> {
        let health = self.health(d)?;
        // SAFETY: d was cloned from the precise owner here, and health is the record installed on its device.
        let q = unsafe {
            gpu::UploadQueue::new_scoped(
                d.device.clone(),
                d.queue.clone(),
                self.retained.gpu.generation,
                health,
                limits,
                scope,
            )
        }
        .map_err(|e| e.to_string())?;
        self.retained.uploads.bind(&q)?;
        Ok(q)
    }
    pub(super) fn finish(mut self, result: Result<(), String>) -> Result<(), String> {
        let gpu = &self.retained.gpu;
        let mut result = super::scene_workers::outcomes([
            result,
            gpu.check_health(),
            self.retained.uploads.status(),
        ]);
        let mut a = gpu.admission.lock().unwrap_or_else(|e| e.into_inner());
        if a.live != Some(self.serial) {
            result = super::scene_workers::outcomes([
                result,
                Err("app scene serial changed during close".into()),
            ]);
        }
        if let Err(e) = &result {
            a.failure = Some(e.clone());
        }
        a.live = None;
        self.finished = true;
        result
    }
}
impl Drop for Borrowed {
    fn drop(&mut self) {
        if !self.finished {
            let mut a = self
                .retained
                .gpu
                .admission
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            a.failure
                .get_or_insert_with(|| "app scene dropped before checked close".into());
        }
    }
}

const APP_BACKEND: &str = if cfg!(windows) { "dx12" } else { "vulkan" };

fn next_generation() -> Result<u64, String> {
    // Standalone scenes use 1. Never recycle the physical app generation, including after device loss.
    static NEXT: AtomicU64 = AtomicU64::new(2);
    NEXT.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
        .map_err(|_| "app device generation exhausted".into())
}
pub fn try_negotiate(
    target: impl Into<wgpu::SurfaceTarget<'static>>,
) -> Result<
    Option<(
        Arc<AppGpu>,
        Arc<ImmutableRetention>,
        wgpu::Surface<'static>,
    )>,
    String,
> {
    let d = crate::world_device::open_world_device(
        APP_BACKEND,
        false,
        "realm shared device",
        &crate::world_device::plain_vulkan_owner,
    )?;
    let adapter = d.adapter;
    if cfg!(windows) && d.info.device_type != wgpu::DeviceType::DiscreteGpu {
        return Ok(None);
    }
    let surface = d
        .instance
        .create_surface(target)
        .map_err(|e| format!("shared realm surface: {e}"))?;
    if !adapter.is_surface_supported(&surface)
        || surface.get_capabilities(&adapter).formats.is_empty()
    {
        return Ok(None);
    }
    let dev = Device {
        instance: d.instance,
        device: d.device,
        queue: d.queue,
        info: d.info,
        owner: d.owner,
    };
    let (gpu, retained) = custody(dev, adapter)?;
    Ok(Some((gpu, retained, surface)))
}

/// The shared app device without a window surface, for a headless
/// run of the realm window's order (stage, then world, on one device). `None`: no suitable adapter.
pub fn negotiate_headless() -> Result<Option<(Arc<AppGpu>, Arc<ImmutableRetention>)>, String> {
    let d = crate::world_device::open_world_device(
        APP_BACKEND,
        false,
        "join-bench shared device",
        &crate::world_device::plain_vulkan_owner,
    )?;
    let adapter = d.adapter;
    if cfg!(windows) && d.info.device_type != wgpu::DeviceType::DiscreteGpu {
        return Ok(None);
    }
    let dev = Device {
        instance: d.instance,
        device: d.device,
        queue: d.queue,
        info: d.info,
        owner: d.owner,
    };
    custody(dev, adapter).map(Some)
}

fn custody(dev: Device, adapter: wgpu::Adapter) -> Result<(Arc<AppGpu>, Arc<ImmutableRetention>), String> {
    let health = Health::install(&dev);
    health.checked_events()?;
    let generation = next_generation()?;
    let images = Arc::new(AppImages::new(dev.device.clone()));
    let gpu = Arc::new(AppGpu {
        dev,
        adapter,
        health,
        generation,
        admission: Default::default(),
    });
    LIVE_APP_GPUS.fetch_add(1, Ordering::AcqRel);
    let retained = Arc::new(ImmutableRetention {
        definitions: Default::default(),
        gpu: gpu.clone(),
        uploads: Default::default(),
        images,
    });
    Ok((gpu, retained))
}
