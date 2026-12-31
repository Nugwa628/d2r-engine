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

impl Admission {
    fn reserve(&mut self) -> Result<u64, String> {
        if let Some(reason) = &self.failure {
            return Err(reason.clone());
        }
        if self.live.is_some() {
            return Err("the previous app scene still owns its device borrow".into());
        }
        self.last_issued = self
            .last_issued
            .checked_add(1)
            .ok_or("app scene serial exhausted")?;
        self.pending = Some(self.last_issued);
        Ok(self.last_issued)
    }

    fn revoke_unclaimed(&mut self, serial: u64) {
        if self.pending == Some(serial) {
            self.pending = None;
        }
    }

    fn cancel(&mut self, serial: u64) -> Result<(), String> {
        if self.live.is_some() {
            return Err("app scene already claimed the ticket".into());
        }
        if self.pending != Some(serial) {
            return Err("stale app scene cancellation".into());
        }
        self.pending = None;
        Ok(())
    }

    fn claim(&mut self, serial: u64) -> Result<(), String> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        if self.pending != Some(serial) || self.live.is_some() {
            return Err("stale app scene ticket".into());
        }
        self.pending = None;
        self.live = Some(serial);
        Ok(())
    }

    fn finish(&mut self, serial: u64, mut result: Result<(), String>) -> Result<(), String> {
        if self.live != Some(serial) {
            result = super::scene_workers::outcomes([
                result,
                Err("app scene serial changed during close".into()),
            ]);
        }
        if let Err(e) = &result {
            self.failure = Some(e.clone());
        }
        self.live = None;
        result
    }

    fn abandoned_live(&mut self) {
        self.failure
            .get_or_insert_with(|| "app scene dropped before checked close".into());
    }
}

fn check_retention_owner<T>(gpu: &Arc<T>, retained_gpu: &Arc<T>) -> Result<(), String> {
    if !Arc::ptr_eq(gpu, retained_gpu) {
        return Err("foreign immutable retention owner".into());
    }
    Ok(())
}

fn check_ticket_target(ticket_host: Host, expected_host: Host, backend: &str) -> Result<(), String> {
    if ticket_host != expected_host || backend != APP_BACKEND {
        return Err("app scene ticket role or backend differs".into());
    }
    Ok(())
}

fn check_device_identity<O, D: PartialEq, Q: PartialEq>(
    owner: &Arc<O>,
    expected_owner: &Arc<O>,
    device: &D,
    expected_device: &D,
    queue: &Q,
    expected_queue: &Q,
) -> Result<(), String> {
    if !Arc::ptr_eq(owner, expected_owner)
        || device != expected_device
        || queue != expected_queue
    {
        return Err("scene device or precise owner differs from app negotiation".into());
    }
    Ok(())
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
            #[cfg(feature = "map-particles")]
            crate::map_particles::particle_gpu::release_pair_pipeline_cache();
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
        check_retention_owner(self, &retained.gpu)?;
        self.check_health()?;
        let mut a = self
            .admission
            .lock()
            .map_err(|_| "app device admission poisoned")?;
        let serial = a.reserve()?;
        Ok(SceneTicket {
            retained: retained.clone(),
            serial,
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
            a.revoke_unclaimed(self.serial);
        }
    }
    /// Cancel only this dispatched, unclaimed opener. A claimed opener requires checked close.
    pub fn cancel(self) -> Result<(), String> {
        let gpu = self.gpu.upgrade().ok_or("app device retired")?;
        let mut a = gpu
            .admission
            .lock()
            .map_err(|_| "app device admission poisoned")?;
        a.cancel(self.serial)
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
        check_ticket_target(self.host, host, backend)?;
        gpu.check_health()?;
        {
            let mut a = gpu
                .admission
                .lock()
                .map_err(|_| "app device admission poisoned")?;
            a.claim(self.serial)?;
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
        check_device_identity(
            &d.owner,
            &gpu.dev.owner,
            &d.device,
            &gpu.dev.device,
            &d.queue,
            &gpu.dev.queue,
        )?;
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
        let result = super::scene_workers::outcomes([
            result,
            gpu.check_health(),
            self.retained.uploads.status(),
        ]);
        let mut a = gpu.admission.lock().unwrap_or_else(|e| e.into_inner());
        let result = a.finish(self.serial, result);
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
            a.abandoned_live();
        }
    }
}

const APP_BACKEND: &str = if cfg!(windows) { "dx12" } else if cfg!(target_vendor = "apple") { "metal" } else { "vulkan" };

fn advance_generation(counter: &AtomicU64) -> Result<u64, String> {
    counter
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
        .map_err(|_| "app device generation exhausted".into())
}

fn next_generation() -> Result<u64, String> {
    // Standalone scenes use 1. Never recycle the physical app generation, including after device loss.
    static NEXT: AtomicU64 = AtomicU64::new(2);
    advance_generation(&NEXT)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn admission_rejects_stale_tickets_and_cancellations_after_newer_reservation() {
        let mut a = Admission::default();
        let first = a.reserve().expect("first reservation");
        assert_eq!(first, 1);

        // A newer reservation invalidates the unopened earlier ticket.
        let second = a.reserve().expect("second reservation supersedes first");
        assert_eq!(second, 2);

        assert_eq!(a.claim(first), Err("stale app scene ticket".into()));
        assert_eq!(a.cancel(first), Err("stale app scene cancellation".into()));

        // Revoking the superseded serial must leave the newer pending serial intact.
        a.revoke_unclaimed(first);
        assert_eq!(a.pending, Some(second));

        // Cancelling the current pending serial succeeds once and then becomes stale.
        a.cancel(second).expect("cancel active pending ticket");
        assert_eq!(a.claim(second), Err("stale app scene ticket".into()));
        assert_eq!(a.cancel(second), Err("stale app scene cancellation".into()));

        // Revoking a pending serial clears it so a late claim is rejected.
        let third = a.reserve().expect("third reservation");
        assert_eq!(third, 3);
        a.revoke_unclaimed(third);
        assert_eq!(a.claim(third), Err("stale app scene ticket".into()));
    }

    #[test]
    fn admission_blocks_overlap_while_live_and_allows_next_lease_after_clean_finish() {
        let mut a = Admission::default();
        let stage = a.reserve().expect("reserve stage");
        a.claim(stage).expect("claim stage");

        assert_eq!(
            a.reserve(),
            Err("the previous app scene still owns its device borrow".into())
        );
        assert_eq!(
            a.cancel(stage),
            Err("app scene already claimed the ticket".into())
        );
        assert_eq!(a.claim(stage), Err("stale app scene ticket".into()));

        // revoke_unclaimed must never clear a live borrow.
        a.revoke_unclaimed(stage);
        assert_eq!(a.live, Some(stage));

        a.finish(stage, Ok(())).expect("clean close releases borrow");
        assert_eq!(a.live, None);

        let world = a.reserve().expect("reserve world after clean close");
        assert_eq!(world, stage + 1);
        a.claim(world).expect("claim world");
        a.finish(world, Ok(())).expect("clean world close");
    }

    #[test]
    fn admission_poisons_device_on_failed_finish_or_unchecked_drop() {
        let mut failed_close = Admission::default();
        let s1 = failed_close.reserve().unwrap();
        failed_close.claim(s1).unwrap();
        assert_eq!(
            failed_close.finish(s1, Err("upload fence failed".into())),
            Err("upload fence failed".into())
        );
        assert_eq!(failed_close.live, None);
        assert_eq!(failed_close.reserve(), Err("upload fence failed".into()));
        assert_eq!(failed_close.claim(s1), Err("upload fence failed".into()));

        let mut abandoned = Admission::default();
        let s2 = abandoned.reserve().unwrap();
        abandoned.claim(s2).unwrap();
        abandoned.abandoned_live();
        assert_eq!(
            abandoned.reserve(),
            Err("app scene dropped before checked close".into())
        );
        assert_eq!(
            abandoned.claim(s2),
            Err("app scene dropped before checked close".into())
        );
        assert_eq!(
            abandoned.cancel(s2),
            Err("app scene already claimed the ticket".into())
        );
    }

    #[test]
    fn admission_finish_detects_mismatched_live_serial_and_exhaustion() {
        let mut a = Admission::default();
        let s1 = a.reserve().unwrap();
        a.claim(s1).unwrap();
        let err = a
            .finish(s1 + 99, Err("close err".into()))
            .expect_err("serial mismatch must fail close");
        assert_eq!(err, "close err; app scene serial changed during close");
        assert_eq!(a.live, None);
        assert_eq!(a.reserve(), Err(err));

        let mut exhausted = Admission {
            last_issued: u64::MAX,
            ..Default::default()
        };
        assert_eq!(exhausted.reserve(), Err("app scene serial exhausted".into()));
    }

    #[test]
    fn identity_and_target_checks_reject_foreign_owner_role_backend_and_device_mismatch() {
        let gpu_a = Arc::new(1u8);
        let gpu_b = Arc::new(1u8);
        assert_eq!(check_retention_owner(&gpu_a, &gpu_a), Ok(()));
        assert_eq!(
            check_retention_owner(&gpu_a, &gpu_b),
            Err("foreign immutable retention owner".into())
        );

        assert_eq!(check_ticket_target(Host::Stage, Host::Stage, APP_BACKEND), Ok(()));
        assert_eq!(check_ticket_target(Host::World, Host::World, APP_BACKEND), Ok(()));
        assert_eq!(
            check_ticket_target(Host::Stage, Host::World, APP_BACKEND),
            Err("app scene ticket role or backend differs".into())
        );
        let other_backend = if APP_BACKEND == "dx12" { "vulkan" } else { "dx12" };
        assert_eq!(
            check_ticket_target(Host::World, Host::World, other_backend),
            Err("app scene ticket role or backend differs".into())
        );

        let owner_a = Arc::new(10u32);
        let owner_b = Arc::new(10u32);
        assert_eq!(
            check_device_identity(&owner_a, &owner_a, &1u32, &1u32, &2u32, &2u32),
            Ok(())
        );
        assert_eq!(
            check_device_identity(&owner_b, &owner_a, &1u32, &1u32, &2u32, &2u32),
            Err("scene device or precise owner differs from app negotiation".into())
        );
        assert_eq!(
            check_device_identity(&owner_a, &owner_a, &9u32, &1u32, &2u32, &2u32),
            Err("scene device or precise owner differs from app negotiation".into())
        );
        assert_eq!(
            check_device_identity(&owner_a, &owner_a, &1u32, &1u32, &9u32, &2u32),
            Err("scene device or precise owner differs from app negotiation".into())
        );
    }

    #[test]
    fn health_events_block_healthy_checks_once_marked() {
        let _test_lock = super::super::scene::HEALTH_HOOK_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let health = Health::default();
        assert_eq!(health.checked_events(), Ok(()));
        assert_eq!(health.first(), None);

        health.mark("uncaptured: validation fault".into());
        health.mark("device lost: removed".into());

        let err = health.checked_events().expect_err("marked health must fail");
        assert!(err.contains("uncaptured: validation fault"), "unexpected health err: {err}");
        assert!(err.contains("device lost: removed"), "unexpected health err: {err}");
        assert_eq!(health.first().as_deref(), Some("uncaptured: validation fault"));
    }

    #[test]
    fn generations_never_recycle_and_disambiguate_multi_generation_leases() {
        let counter = AtomicU64::new(2);
        let g1 = advance_generation(&counter).expect("gen 1");
        let g2 = advance_generation(&counter).expect("gen 2");
        let g3 = advance_generation(&counter).expect("gen 3");
        assert_eq!((g1, g2, g3), (2, 3, 4));
        assert!(g1 > 1, "standalone scenes reserve generation 1");

        let capped = AtomicU64::new(u64::MAX);
        assert_eq!(
            advance_generation(&capped),
            Err("app device generation exhausted".into())
        );

        let live_a = next_generation().expect("process generation a");
        let live_b = next_generation().expect("process generation b");
        assert!(live_a >= 2 && live_b > live_a);

        // Two recreated AppGpu generations restart Admission serials from 1,
        // yet their (device_generation, scene_serial) entry leases stay globally unique.
        let mut leases = BTreeSet::new();
        for generation in [g1, g2, g3] {
            let mut admission = Admission::default();
            for _ in 0..3 {
                let serial = admission.reserve().unwrap();
                admission.claim(serial).unwrap();
                assert!(
                    leases.insert((generation, serial)),
                    "lease ({generation}, {serial}) collided across generations"
                );
                admission.finish(serial, Ok(())).unwrap();
            }
        }
        assert_eq!(leases.len(), 9);
    }
}
