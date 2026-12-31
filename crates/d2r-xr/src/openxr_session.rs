//! The live OpenXR session (feature `openxr_session`, Windows): `XR_KHR_D3D12_enable` on the renderer's own wgpu DX12
//! device and queue.
//!
//! Why D3D12: the engine renders through the DX12 precise owner (translated original DXIL shaders on a hardware
//! D3D12 device, `Dx12PreciseOwner`); a Vulkan binding would need the whole renderer on Vulkan. The PC OpenXR
//! runtimes that stream to a Quest (Meta Quest Link / Air Link, SteamVR, Virtual Desktop's VDXR) all offer
//! `XR_KHR_D3D12_enable`.
//!
//! Order of use:
//! 1. [`XrSystem::open`] before the renderer: loader, instance, the head-mounted system, the recommended eye size
//!    (the scene extent is claimed from it) and the adapter the runtime wants;
//! 2. [`XrSession::new`] once the renderer's device exists: the adapter check (LUID), the session, the Touch
//!    actions, the `STAGE` (else `LOCAL`) space and one swapchain per eye of the scene's size, each image wrapped as
//!    a wgpu texture;
//! 3. per frame: [`XrRuntime::begin_frame`] (events, `xrWaitFrame`, `xrBeginFrame`, the views and the controllers);
//!    per eye [`XrSession::acquire_eye`], the scene rendered with that eye's view and [`EyeFit::render`] field of
//!    view, [`XrSession::set_eye_fit`], [`XrSession::encode_eye`]
//!    in the frame's encoder after the scene, the submit, [`XrSession::release_eye`]; then
//!    [`XrRuntime::end_frame`] (the projection layer).
//!
//! Eye shape: the engine renders only 16:9 scene images ([`crate::math::fit_aspect`]); each eye renders a 16:9
//! frustum around its own and the projection layer submits the eye's columns of it ([`EyeFit::rect`] with
//! [`EyeFit::submit`]). [`scene_extent`] picks the 16:9 size from the runtime's recommended eye height.
//!
//! Colour: the scene's presentation is display-referred SDR in an 8-bit UNORM texture. The eye swapchain is the sRGB
//! view of the same bytes (`R8G8B8A8_UNORM_SRGB`), so the compositor decodes them once (a UNORM swapchain would be
//! read as linear and look washed out). The bytes are copied, not re-encoded.
//!
//! Loader: `openxr_loader.dll` (Khronos, Apache-2.0) from `D2R_OPENXR_LOADER=<path>` or the DLL search path (next to
//! the executable). It is not in git; the active runtime comes from the system's OpenXR registration.

use crate::input::{Controller, View, XrInputFrame, button};
use crate::math::{EyeFit, Fov, Pose};
use crate::pacing::FrameTiming;
use crate::runtime::{FrameStart, XrRuntime};
use crate::{Error, Result};
use openxr as xr;
use wgpu::hal::api::Dx12;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource};
use windows::core::Interface;

/// The environment variable with an explicit loader path.
pub const LOADER_ENV: &str = "D2R_OPENXR_LOADER";
const VIEW_TYPE: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;
/// DXGI formats of the eye swapchain, in preference order (with the wgpu format the scene bytes are copied into).
const FORMATS: [(u32, wgpu::TextureFormat); 2] = [(29, wgpu::TextureFormat::Rgba8UnormSrgb), (91, wgpu::TextureFormat::Bgra8UnormSrgb)];

fn xe(what: &str) -> impl Fn(xr::sys::Result) -> Error + '_ {
    move |e| Error::Unavailable(format!("{what}: {e:?}"))
}
fn pose_of(p: &xr::Posef) -> Pose {
    Pose { position: [p.position.x, p.position.y, p.position.z], orientation: [p.orientation.x, p.orientation.y, p.orientation.z, p.orientation.w] }
}
fn fov_of(f: &xr::Fovf) -> Fov {
    Fov { left: f.angle_left, right: f.angle_right, up: f.angle_up, down: f.angle_down }
}

/// The 16:9 scene size for a recommended eye image: height `scale` times the recommended height, rounded to a
/// multiple of 9 (exact 16:9), the width at most 4096 (the engine's extent limit).
pub fn scene_extent(recommended: [u32; 2], scale: f32) -> [u32; 2] {
    let h = ((recommended[1] as f32 * scale.clamp(0.1, 2.)) / 9.).round().max(1.) as u32 * 9;
    let h = h.min(4096 * 9 / 16 / 9 * 9);
    [h / 9 * 16, h]
}

/// What [`XrSystem::open`] reached (the probe prints it; each step needs the previous one).
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub loader: Option<String>,
    pub runtime: Option<String>,
    pub d3d12_extension: Option<bool>,
    pub system: Option<String>,
    pub error: Option<String>,
}

/// The instance and the head-mounted system: opened before the renderer.
pub struct XrSystem {
    pub instance: xr::Instance,
    pub system: xr::SystemId,
    pub runtime: String,
    pub system_name: String,
    /// The recommended eye image size (the larger of the two eyes).
    pub eye_extent: [u32; 2],
    pub blend: xr::EnvironmentBlendMode,
    /// The adapter the runtime renders on (`LUID` low, high).
    pub adapter_luid: (u32, i32),
    pub min_feature_level: i32,
    /// `XR_FB_touch_controller_proximity` enabled.
    pub proximity: bool,
}
impl XrSystem {
    /// Loader, instance and system; `probe` records how far it got.
    pub fn open(app: &str, probe: &mut Probe) -> Result<Self> {
        let r = Self::open_inner(app, probe);
        if let Err(e) = &r {
            probe.error = Some(e.to_string());
        }
        r
    }
    fn open_inner(app: &str, probe: &mut Probe) -> Result<Self> {
        let explicit = std::env::var_os(LOADER_ENV);
        // SAFETY: loads the Khronos loader library; its exported entry points follow the OpenXR ABI.
        let entry = unsafe {
            match &explicit {
                Some(p) => xr::Entry::load_from(std::path::Path::new(p), &()),
                None => xr::Entry::load(&()),
            }
        }
        .map_err(|e| Error::Unavailable(format!("OpenXR loader ({}): {e:?}", explicit.as_ref().map_or("openxr_loader.dll on the DLL search path".into(), |p| p.to_string_lossy().into_owned()))))?;
        probe.loader = Some(explicit.map_or("openxr_loader.dll (search path)".into(), |p| p.to_string_lossy().into_owned()));
        let avail = entry.enumerate_extensions().map_err(xe("xrEnumerateInstanceExtensionProperties"))?;
        probe.d3d12_extension = Some(avail.khr_d3d12_enable);
        if !avail.khr_d3d12_enable {
            return Err(Error::Unavailable("the OpenXR runtime does not offer XR_KHR_D3D12_enable".into()));
        }
        let mut ext = xr::ExtensionSet::default();
        ext.khr_d3d12_enable = true;
        ext.fb_touch_controller_proximity = avail.fb_touch_controller_proximity;
        let info = xr::ApplicationInfo { application_name: app, application_version: 0, engine_name: "d2r-engine", engine_version: 0, api_version: xr::Version::new(1, 0, 0) };
        let instance = entry.create_instance(&info, &ext, &[], &()).map_err(xe("xrCreateInstance"))?;
        let props = instance.properties().map_err(xe("xrGetInstanceProperties"))?;
        let runtime = format!("{} {}", props.runtime_name, props.runtime_version);
        probe.runtime = Some(runtime.clone());
        // ERROR_FORM_FACTOR_UNAVAILABLE: no headset connected (or the runtime's link is down).
        let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY).map_err(xe("xrGetSystem(HEAD_MOUNTED_DISPLAY)"))?;
        let sp = instance.system_properties(system).map_err(xe("xrGetSystemProperties"))?;
        probe.system = Some(sp.system_name.clone());
        let views = instance.enumerate_view_configuration_views(system, VIEW_TYPE).map_err(xe("xrEnumerateViewConfigurationViews"))?;
        if views.len() != 2 {
            return Err(Error::Unavailable(format!("primary stereo has {} views", views.len())));
        }
        let eye_extent = [
            views.iter().map(|v| v.recommended_image_rect_width).max().unwrap_or(0),
            views.iter().map(|v| v.recommended_image_rect_height).max().unwrap_or(0),
        ];
        let blends = instance.enumerate_environment_blend_modes(system, VIEW_TYPE).map_err(xe("xrEnumerateEnvironmentBlendModes"))?;
        let blend = if blends.contains(&xr::EnvironmentBlendMode::OPAQUE) { xr::EnvironmentBlendMode::OPAQUE } else { *blends.first().ok_or_else(|| Error::Unavailable("no blend mode".into()))? };
        let req = instance.graphics_requirements::<xr::D3D12>(system).map_err(xe("xrGetD3D12GraphicsRequirementsKHR"))?;
        Ok(XrSystem {
            instance,
            system,
            runtime,
            system_name: sp.system_name,
            eye_extent,
            blend,
            adapter_luid: (req.adapter_luid.LowPart, req.adapter_luid.HighPart),
            min_feature_level: req.min_feature_level,
            proximity: avail.fb_touch_controller_proximity,
        })
    }
}

/// The Touch controller actions (`/interaction_profiles/oculus/touch_controller`), per hand by subaction path.
struct Actions {
    set: xr::ActionSet,
    hands: [xr::Path; 2],
    grip: xr::Action<xr::Posef>,
    aim: xr::Action<xr::Posef>,
    trigger: xr::Action<f32>,
    squeeze: xr::Action<f32>,
    trigger_touch: xr::Action<bool>,
    primary_touch: xr::Action<bool>,
    secondary_touch: xr::Action<bool>,
    thumbstick_touch: xr::Action<bool>,
    thumbrest_touch: xr::Action<bool>,
    primary_click: xr::Action<bool>,
    secondary_click: xr::Action<bool>,
    thumbstick_click: xr::Action<bool>,
    menu: xr::Action<bool>,
    thumbstick: xr::Action<xr::Vector2f>,
    trigger_proximity: Option<xr::Action<bool>>,
    thumb_proximity: Option<xr::Action<bool>>,
}
impl Actions {
    fn new(sys: &XrSystem) -> Result<Self> {
        let i = &sys.instance;
        let set = i.create_action_set("d2r_vr", "D2R VR", 0).map_err(xe("xrCreateActionSet"))?;
        let hands = [i.string_to_path("/user/hand/left").map_err(xe("path"))?, i.string_to_path("/user/hand/right").map_err(xe("path"))?];
        macro_rules! act {
            ($t:ty, $n:expr) => {
                set.create_action::<$t>($n, $n, &hands).map_err(xe("xrCreateAction"))?
            };
        }
        let prox = sys.proximity;
        Ok(Actions {
            grip: act!(xr::Posef, "grip_pose"),
            aim: act!(xr::Posef, "aim_pose"),
            trigger: act!(f32, "trigger"),
            squeeze: act!(f32, "squeeze"),
            trigger_touch: act!(bool, "trigger_touch"),
            primary_touch: act!(bool, "primary_touch"),
            secondary_touch: act!(bool, "secondary_touch"),
            thumbstick_touch: act!(bool, "thumbstick_touch"),
            thumbrest_touch: act!(bool, "thumbrest_touch"),
            primary_click: act!(bool, "primary_click"),
            secondary_click: act!(bool, "secondary_click"),
            thumbstick_click: act!(bool, "thumbstick_click"),
            menu: set.create_action::<bool>("menu", "menu", &hands[..1]).map_err(xe("xrCreateAction"))?,
            thumbstick: act!(xr::Vector2f, "thumbstick"),
            trigger_proximity: if prox { Some(act!(bool, "trigger_proximity")) } else { None },
            thumb_proximity: if prox { Some(act!(bool, "thumb_proximity")) } else { None },
            set,
            hands,
        })
    }
    fn suggest(&self, i: &xr::Instance, with_proximity: bool) -> Result<()> {
        let p = |s: &str| i.string_to_path(s).map_err(xe("path"));
        let mut b: Vec<xr::Binding<'_>> = Vec::new();
        for (h, (lo, hi)) in [("left", ("x", "y")), ("right", ("a", "b"))] {
            let u = |s: &str| format!("/user/hand/{h}/input/{s}");
            b.push(xr::Binding::new(&self.grip, p(&u("grip/pose"))?));
            b.push(xr::Binding::new(&self.aim, p(&u("aim/pose"))?));
            b.push(xr::Binding::new(&self.trigger, p(&u("trigger/value"))?));
            b.push(xr::Binding::new(&self.squeeze, p(&u("squeeze/value"))?));
            b.push(xr::Binding::new(&self.trigger_touch, p(&u("trigger/touch"))?));
            b.push(xr::Binding::new(&self.primary_touch, p(&u(&format!("{lo}/touch")))?));
            b.push(xr::Binding::new(&self.secondary_touch, p(&u(&format!("{hi}/touch")))?));
            b.push(xr::Binding::new(&self.primary_click, p(&u(&format!("{lo}/click")))?));
            b.push(xr::Binding::new(&self.secondary_click, p(&u(&format!("{hi}/click")))?));
            b.push(xr::Binding::new(&self.thumbstick_touch, p(&u("thumbstick/touch"))?));
            b.push(xr::Binding::new(&self.thumbstick_click, p(&u("thumbstick/click"))?));
            b.push(xr::Binding::new(&self.thumbrest_touch, p(&u("thumbrest/touch"))?));
            b.push(xr::Binding::new(&self.thumbstick, p(&u("thumbstick"))?));
            if with_proximity {
                if let (Some(tp), Some(th)) = (&self.trigger_proximity, &self.thumb_proximity) {
                    b.push(xr::Binding::new(tp, p(&u("trigger/proximity_fb"))?));
                    b.push(xr::Binding::new(th, p(&u("thumb_fb/proximity_fb"))?));
                }
            }
        }
        b.push(xr::Binding::new(&self.menu, p("/user/hand/left/input/menu/click")?));
        i.suggest_interaction_profile_bindings(p("/interaction_profiles/oculus/touch_controller")?, &b).map_err(xe("xrSuggestInteractionProfileBindings"))
    }
}

struct Eye {
    swapchain: xr::Swapchain<xr::D3D12>,
    textures: Vec<wgpu::Texture>,
    acquired: Option<usize>,
    released: bool,
    fit: Option<EyeFit>,
}

/// The running session.
pub struct XrSession {
    // Field order is drop order: swapchains and spaces before the session, the session before the instance.
    eyes: Vec<Eye>,
    grip_spaces: [xr::Space; 2],
    aim_spaces: [xr::Space; 2],
    space: xr::Space,
    actions: Actions,
    stream: xr::FrameStream<xr::D3D12>,
    waiter: xr::FrameWaiter,
    session: xr::Session<xr::D3D12>,
    pub sys: XrSystem,
    pub format: wgpu::TextureFormat,
    /// The scene (and swapchain image) size.
    pub extent: [u32; 2],
    pub floor_level: bool,
    events: xr::EventDataBuffer,
    running: bool,
    exiting: bool,
    frame: Option<(xr::FrameState, Vec<xr::View>)>,
    index: u64,
    t0: Option<i64>,
    last_display: Option<i64>,
    /// Session state changes, for the log.
    pub log: Vec<String>,
}

impl XrSession {
    /// The session on the renderer's device, with eye images of the scene size `extent`. Fails when the device is not
    /// DX12 or not on the runtime's adapter.
    pub fn new(sys: XrSystem, device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2]) -> Result<Self> {
        // SAFETY: the raw D3D12 objects are only read (adapter LUID) and handed to the runtime, which keeps its own
        // references; wgpu keeps owning them.
        let (raw_device, raw_queue) = unsafe {
            let d = device.as_hal::<Dx12>().ok_or_else(|| Error::Unavailable("the renderer's device is not DX12".into()))?;
            let q = queue.as_hal::<Dx12>().ok_or_else(|| Error::Unavailable("the renderer's queue is not DX12".into()))?;
            let dev: ID3D12Device = d.raw_device().clone();
            (dev, q.as_raw().clone())
        };
        let luid = unsafe { raw_device.GetAdapterLuid() };
        if (luid.LowPart, luid.HighPart) != sys.adapter_luid {
            return Err(Error::Unavailable(format!(
                "the renderer's adapter (LUID {:08x}:{:08x}) is not the one the OpenXR runtime renders on ({:08x}:{:08x})",
                luid.HighPart, luid.LowPart, sys.adapter_luid.1, sys.adapter_luid.0
            )));
        }
        let info = xr::d3d::SessionCreateInfoD3D12 { device: raw_device.as_raw() as *mut _, queue: raw_queue.as_raw() as *mut _ };
        // SAFETY: valid D3D12 device and queue of the runtime's adapter, alive as long as the wgpu device.
        let (session, waiter, stream) = unsafe { sys.instance.create_session::<xr::D3D12>(sys.system, &info) }.map_err(xe("xrCreateSession"))?;
        let actions = Actions::new(&sys)?;
        if actions.suggest(&sys.instance, sys.proximity).is_err() {
            actions.suggest(&sys.instance, false)?;
        }
        session.attach_action_sets(&[&actions.set]).map_err(xe("xrAttachSessionActionSets"))?;
        let mk = |a: &xr::Action<xr::Posef>, h: xr::Path| a.create_space(&session, h, xr::Posef::IDENTITY).map_err(xe("xrCreateActionSpace"));
        let grip_spaces = [mk(&actions.grip, actions.hands[0])?, mk(&actions.grip, actions.hands[1])?];
        let aim_spaces = [mk(&actions.aim, actions.hands[0])?, mk(&actions.aim, actions.hands[1])?];
        let spaces = session.enumerate_reference_spaces().map_err(xe("xrEnumerateReferenceSpaces"))?;
        let floor_level = spaces.contains(&xr::ReferenceSpaceType::STAGE);
        let space = session
            .create_reference_space(if floor_level { xr::ReferenceSpaceType::STAGE } else { xr::ReferenceSpaceType::LOCAL }, xr::Posef::IDENTITY)
            .map_err(xe("xrCreateReferenceSpace"))?;
        let have = session.enumerate_swapchain_formats().map_err(xe("xrEnumerateSwapchainFormats"))?;
        let (dxgi, format) = *FORMATS.iter().find(|(f, _)| have.contains(f)).ok_or_else(|| Error::Unavailable(format!("no sRGB 8-bit swapchain format among {have:?}")))?;
        let [w, h] = extent;
        let mut eyes = Vec::new();
        for e in 0..2 {
            let swapchain = session
                .create_swapchain(&xr::SwapchainCreateInfo {
                    create_flags: xr::SwapchainCreateFlags::EMPTY,
                    usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::TRANSFER_DST,
                    format: dxgi,
                    sample_count: 1,
                    width: w,
                    height: h,
                    face_count: 1,
                    array_size: 1,
                    mip_count: 1,
                })
                .map_err(xe("xrCreateSwapchain"))?;
            let mut textures = Vec::new();
            for raw in swapchain.enumerate_images().map_err(xe("xrEnumerateSwapchainImages"))? {
                // SAFETY: a live ID3D12Resource of the swapchain; cloned (AddRef) for the wgpu texture, which is dropped
                // before the swapchain (field order).
                let raw = raw as *mut std::ffi::c_void;
                let res = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }
                    .ok_or_else(|| Error::Unavailable("null swapchain image".into()))?
                    .clone();
                let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
                let hal = unsafe { wgpu::hal::dx12::Device::texture_from_raw(res, format, wgpu::TextureDimension::D2, size, 1, 1, None) };
                let desc = wgpu::TextureDescriptor {
                    label: Some(if e == 0 { "vr left eye" } else { "vr right eye" }),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                };
                // OpenXR D3D12 colour images are in RENDER_TARGET state while the application holds them.
                // The swapchain does not guarantee initialized pixel contents on first use.
                textures.push(unsafe { device.create_texture_from_hal::<Dx12>(hal, &desc, wgpu::TextureUses::COLOR_TARGET, false) });
            }
            eyes.push(Eye { swapchain, textures, acquired: None, released: false, fit: None });
        }
        Ok(XrSession {
            eyes,
            grip_spaces,
            aim_spaces,
            space,
            actions,
            stream,
            waiter,
            session,
            sys,
            format,
            extent,
            floor_level,
            events: xr::EventDataBuffer::new(),
            running: false,
            exiting: false,
            frame: None,
            index: 0,
            t0: None,
            last_display: None,
            log: Vec::new(),
        })
    }

    fn poll(&mut self) -> Result<()> {
        while let Some(ev) = self.sys.instance.poll_event(&mut self.events).map_err(xe("xrPollEvent"))? {
            match ev {
                xr::Event::SessionStateChanged(e) => {
                    self.log.push(format!("session state {:?}", e.state()));
                    match e.state() {
                        xr::SessionState::READY => {
                            self.session.begin(VIEW_TYPE).map_err(xe("xrBeginSession"))?;
                            self.running = true;
                        }
                        xr::SessionState::STOPPING => {
                            self.session.end().map_err(xe("xrEndSession"))?;
                            self.running = false;
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => self.exiting = true,
                        _ => {}
                    }
                }
                xr::Event::InstanceLossPending(_) => self.exiting = true,
                xr::Event::EventsLost(e) => self.log.push(format!("{} events lost", e.lost_event_count())),
                _ => {}
            }
        }
        Ok(())
    }

    /// Asks the runtime to end the session (the next frames see it stop).
    pub fn request_exit(&self) -> Result<()> {
        self.session.request_exit().map_err(xe("xrRequestExitSession"))
    }

    fn controllers(&self, time: xr::Time) -> Result<[Controller; 2]> {
        let a = &self.actions;
        let s = &self.session;
        let mut out = [Controller::default(); 2];
        for (k, c) in out.iter_mut().enumerate() {
            let h = a.hands[k];
            let b = |x: &xr::Action<bool>| x.state(s, h).map(|v| v.is_active && v.current_state).unwrap_or(false);
            let f = |x: &xr::Action<f32>| x.state(s, h).map(|v| if v.is_active { v.current_state } else { 0. }).unwrap_or(0.);
            let loc = |sp: &xr::Space| -> Option<Pose> {
                let l = sp.locate(&self.space, time).ok()?;
                (l.location_flags.contains(xr::SpaceLocationFlags::POSITION_VALID) && l.location_flags.contains(xr::SpaceLocationFlags::ORIENTATION_VALID)).then(|| pose_of(&l.pose))
            };
            c.grip = loc(&self.grip_spaces[k]);
            c.aim = loc(&self.aim_spaces[k]);
            c.touch.trigger = f(&a.trigger);
            c.touch.squeeze = f(&a.squeeze);
            c.touch.trigger_touch = b(&a.trigger_touch);
            c.touch.primary_touch = b(&a.primary_touch);
            c.touch.secondary_touch = b(&a.secondary_touch);
            c.touch.thumbstick_touch = b(&a.thumbstick_touch);
            c.touch.thumbrest_touch = b(&a.thumbrest_touch);
            c.touch.trigger_proximity = a.trigger_proximity.as_ref().map(|x| b(x));
            c.touch.thumb_proximity = a.thumb_proximity.as_ref().map(|x| b(x));
            if let Ok(v) = a.thumbstick.state(s, h) {
                if v.is_active {
                    c.thumbstick = [v.current_state.x, v.current_state.y];
                }
            }
            c.buttons = (b(&a.primary_click) as u32 * button::PRIMARY)
                | (b(&a.secondary_click) as u32 * button::SECONDARY)
                | (b(&a.thumbstick_click) as u32 * button::THUMBSTICK)
                | (if k == 0 { b(&a.menu) as u32 * button::MENU } else { 0 });
        }
        Ok(out)
    }

    /// The wgpu texture of eye `eye`'s acquired swapchain image (after [`Self::acquire_eye`]).
    pub fn eye_texture(&self, eye: usize) -> Option<&wgpu::Texture> {
        let e = self.eyes.get(eye)?;
        e.acquired.map(|i| &e.textures[i])
    }
    /// Acquires and waits for eye `eye`'s next swapchain image.
    pub fn acquire_eye(&mut self, eye: usize) -> Result<()> {
        let e = self.eyes.get_mut(eye).ok_or_else(|| Error::Invalid(format!("eye {eye}")))?;
        if e.acquired.is_none() {
            let i = e.swapchain.acquire_image().map_err(xe("xrAcquireSwapchainImage"))? as usize;
            e.swapchain.wait_image(xr::Duration::INFINITE).map_err(xe("xrWaitSwapchainImage"))?;
            e.acquired = Some(i);
            e.released = false;
        }
        Ok(())
    }
    /// Records into `encoder` (after the scene): the scene's presentation bytes into eye `eye`'s image, then an empty
    /// pass that leaves the image in render-target state, as the runtime expects it back. The source must be the
    /// eye size and an 8-bit RGBA/BGRA format matching the swapchain's channel order.
    pub fn encode_eye(&self, encoder: &mut wgpu::CommandEncoder, src: &wgpu::Texture, eye: usize) -> Result<()> {
        let dst = self.eye_texture(eye).ok_or_else(|| Error::Invalid(format!("eye {eye} not acquired")))?;
        if src.format().remove_srgb_suffix() != dst.format().remove_srgb_suffix() || src.width() != dst.width() || src.height() != dst.height() {
            return Err(Error::Invalid(format!("scene {:?} {}x{} does not match the eye image {:?} {}x{}", src.format(), src.width(), src.height(), dst.format(), dst.width(), dst.height())));
        }
        encoder.copy_texture_to_texture(src.as_image_copy(), dst.as_image_copy(), dst.size());
        let view = dst.create_view(&wgpu::TextureViewDescriptor::default());
        let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("vr eye to render target"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        Ok(())
    }
    /// The fit eye `eye` rendered with this frame (its rectangle and field of view go to the projection layer).
    pub fn set_eye_fit(&mut self, eye: usize, fit: EyeFit) {
        if let Some(e) = self.eyes.get_mut(eye) {
            e.fit = Some(fit);
        }
    }
    /// Releases eye `eye`'s image (after the submit of the encoder that wrote it).
    pub fn release_eye(&mut self, eye: usize) -> Result<()> {
        let e = self.eyes.get_mut(eye).ok_or_else(|| Error::Invalid(format!("eye {eye}")))?;
        if e.acquired.is_some() && !e.released {
            e.swapchain.release_image().map_err(xe("xrReleaseSwapchainImage"))?;
            e.released = true;
        }
        Ok(())
    }
}

impl XrRuntime for XrSession {
    fn name(&self) -> String {
        format!("OpenXR {} / {} ({:?})", self.sys.runtime, self.sys.system_name, self.format)
    }
    fn rate_hz(&self) -> f32 {
        match self.frame.as_ref().map(|f| f.0.predicted_display_period.as_nanos()) {
            Some(p) if p > 0 => 1e9 / p as f32,
            _ => 90.,
        }
    }
    fn eye_extent(&self) -> [u32; 2] {
        self.extent
    }
    fn begin_frame(&mut self) -> Result<Option<FrameStart>> {
        loop {
            self.poll()?;
            if self.exiting {
                return Ok(None);
            }
            if self.running {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let fs = self.waiter.wait().map_err(xe("xrWaitFrame"))?;
        self.stream.begin().map_err(xe("xrBeginFrame"))?;
        self.session.sync_actions(&[(&self.actions.set).into()]).map_err(xe("xrSyncActions"))?;
        let time = fs.predicted_display_time;
        let (_, views) = self.session.locate_views(VIEW_TYPE, time, &self.space).map_err(xe("xrLocateViews"))?;
        let hands = self.controllers(time)?;
        let ns = time.as_nanos();
        let period = fs.predicted_display_period.as_nanos();
        let t0 = *self.t0.get_or_insert(ns);
        let missed = self.last_display.map_or(0, |l| (((ns - l) + period / 2) / period.max(1) - 1).max(0) as u32);
        self.last_display = Some(ns);
        let mut input = XrInputFrame { time: (ns - t0) as f64 * 1e-9, floor_level: self.floor_level, hands, ..Default::default() };
        for (k, v) in views.iter().take(2).enumerate() {
            input.views[k] = View { pose: pose_of(&v.pose), fov: fov_of(&v.fov) };
        }
        let timing = FrameTiming { index: self.index, display_time_ns: ns, period_ns: period, missed, should_render: fs.should_render && views.len() == 2 };
        self.index += 1;
        self.frame = Some((fs, views));
        Ok(Some(FrameStart { timing, input }))
    }
    fn end_frame(&mut self, _cost_ns: i64) -> Result<()> {
        let Some((fs, views)) = self.frame.take() else { return Ok(()) };
        let all = self.eyes.iter().all(|e| e.acquired.is_some() && e.released && e.fit.is_some());
        let r = if fs.should_render && all && views.len() == 2 {
            let pv: Vec<xr::CompositionLayerProjectionView<'_, xr::D3D12>> = (0..2)
                .map(|k| {
                    let fit = self.eyes[k].fit.unwrap();
                    let [x, y, w, h] = fit.rect;
                    let rect = xr::Rect2Di { offset: xr::Offset2Di { x: x as i32, y: y as i32 }, extent: xr::Extent2Di { width: w as i32, height: h as i32 } };
                    let f = fit.submit;
                    xr::CompositionLayerProjectionView::new()
                        .pose(views[k].pose)
                        .fov(xr::Fovf { angle_left: f.left, angle_right: f.right, angle_up: f.up, angle_down: f.down })
                        .sub_image(xr::SwapchainSubImage::new().swapchain(&self.eyes[k].swapchain).image_array_index(0).image_rect(rect))
                })
                .collect();
            let layer = xr::CompositionLayerProjection::new().space(&self.space).views(&pv);
            self.stream.end(fs.predicted_display_time, self.sys.blend, &[&layer])
        } else {
            self.stream.end(fs.predicted_display_time, self.sys.blend, &[])
        };
        for e in &mut self.eyes {
            if e.acquired.is_some() && !e.released {
                // A frame abandoned between acquire and release: give the image back.
                let _ = e.swapchain.release_image();
            }
            e.acquired = None;
            e.released = false;
            e.fit = None;
        }
        r.map_err(xe("xrEndFrame"))
    }
}
