//! Streamed-traversal glue for the original grass domain (881 modules).
//!
//! The grass programs, placement runtime and draws are owned by `map_grass`,
//! `map_grass_placement` and `map_grass_draw` (881). This module only adapts
//! them to the 878 traversal host: placement inputs are parsed off the frame
//! thread when a window is prepared, per-window GPU state is created when the
//! window's terrain is bound, and each drawn window records placement,
//! visibility and lighting after the opaque passes, fed by the same current
//! Bank45 bytes as the window's terrain draw (881 harness policy).
//!
//! Inputs that stay explicit host policy (881): reference setters (CB3 rows
//! 21..24 = bank root3 view*projection, eye from the bank inverse view, source
//! wind, elapsed = frame seconds), empty light grid. Samplers: the original global table
//! at the original Texture Anisotropy quality (922), replacing the Bank45 diagnostic samplers.
use d2r_render_skills::map_grass::Dxbc;
use crate::map_grass_draw as gd;
use crate::map_grass_placement as pl;
use crate::{Error, Result};
use d2r_map::renderer_prep::RendererPrepared;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// grass B1: the game's t41 height pass (`D2R_GRASS_HEIGHT_PASS=1`).
#[path = "map_grass_height.rs"]
pub mod height;
/// grass B2: one grass square per frame (default ON since grassref, `D2R_GRASS_FRAME=0` off).
#[path = "grass_frame.rs"]
pub mod grass_frame; // grassref hook: grass/Clutter game world frame (own file)
#[path = "map_grass_frame.rs"]
pub mod frame_grass;
#[cfg(feature = "map-scene")]
#[path = "map_grass_secondary.rs"]
pub(crate) mod secondary;

#[path = "town_grass_density.rs"]
mod town_grass_density;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("map grass: {}", s.to_string()))
}

/// Compiler WGSL payload file names (pinned by SHA in the 881 modules).
pub const WGSL_FILES: [&str; 5] = ["grass-vis-vs-881.wgsl", "grass-vis-fs-881.wgsl", "grass-lit-vs-881.wgsl", "grass-lit-fs-881.wgsl", "grass-cs-881.wgsl"];
/// Grass passes timed per window: placement (compute), visibility, lighting.
pub const QUERIES_PER_WINDOW: u32 = 6;
/// 900b: frames between two grass pool trim steps.
pub const TRIM_EVERY_FRAMES: u64 = pl::TRIM_EVERY_FRAMES;

/// The game adds 10 x trunc(1.224745 x Y / 10) world units to
/// CB10[47].z and .w, Y = the player's (selected unit's) world Y. Our container writes key x 10, i.e.
/// that term = 0, which holds only for |Y| < 8.165. Whether Act I reaches it is UNRESOLVED.
pub const CB10_47_ZERO_BELOW_Y: f32 = 8.165;
/// Warning text when the player's world Y leaves the range where our CB10[47].zw equals the game's
/// (diagnostic only; no behaviour change).
pub fn cb10_47_warning(player_y: f32) -> Option<String> {
    (player_y.abs() >= CB10_47_ZERO_BELOW_Y).then(|| {
        let term = 10.0 * (1.224745 * player_y / 10.0).trunc();
        format!("WARNING grass CB10[47]: player Y {player_y:.3} has |Y| >= {CB10_47_ZERO_BELOW_Y}; the game adds {term} to CB10[47].zw, ours stays key x 10 (UNRESOLVED, grass)")
    })
}

/// Device-wide grass state (pipelines and shared targets).
pub struct GrassDomain {
    pub draw: gd::GrassDraw,
    pub placement: pl::PlacementPipeline,
    /// Swappable (a live DLSS SR switch makes them at the new render size).
    targets: std::sync::RwLock<Arc<gd::GrassTargets>>,
    pub receipt: serde_json::Value,
    /// 900: recycled per-window device resources (see [`pl::GrassPool`]).
    pub grass_pool: Arc<pl::GrassPool>,
    /// 908-int4: one device texture per distinct original atlas (typed content identity).
    pub atlas_share: Arc<AtlasShare>,
    /// grass B1: the resident t41 height target and its depth-only terrain pass (None: t41
    /// uploaded from the window packet).
    pub height: Option<Arc<height::HeightPass>>,
    /// grass B2 (default ON, `D2R_GRASS_FRAME=0` off): the frame's grass, created at the first window bind.
    pub frame_grass: std::sync::Mutex<Option<Arc<frame_grass::FrameGrass>>>,
    /// The shared shadow array and s6 bound to the lighting PS of windows bound after
    /// [`Self::with_shadow_receiver`] (None: t39 typed NULL, no receiver rows, as before).
    pub shadow: Option<gd::ShadowReceiver>,
    /// grass_clutter: the terrain-layer Clutter (table, placement CS, draw), created once by the first
    /// window prebuild or bind (needs the queue); None inside = withheld (line printed) or off.
    #[cfg(feature = "map-scene")]
    pub(super) grass_clutter: crate::map_clutter_draw::ClutterDomains,
}
/// grasseye off switch: `D2R_GRASS_SHADOW=0` keeps t39 typed NULL and the grass bank without
/// the receiver rows (the grass then never takes its shadow branch).
pub fn grass_shadow_enabled() -> bool {
    std::env::var("D2R_GRASS_SHADOW").map_or(true, |v| v.trim() != "0")
}
/// 908-int4: windows whose original grass atlas has the same typed content identity
/// (shape + payload SHA-256, `renderer_prep::Texture::identity`) sample one immutable
/// device texture instead of one copy each (same bytes; ~52 MiB per window saved).
/// The texture returns to the grass pool when its last window is dropped.
#[derive(Default)]
pub struct AtlasShare {
    map: std::sync::Mutex<std::collections::HashMap<String, (wgpu::Texture, usize)>>,
    /// (atlases created, window binds served from a shared atlas)
    pub counts: [std::sync::atomic::AtomicU64; 2],
}
/// 908-int4: one window's hold on a shared atlas; the last release returns the
/// texture to the grass pool (also when a prebuilt window is dropped unbound).
pub struct AtlasLease {
    key: String,
    share: Arc<AtlasShare>,
    pool: Arc<pl::GrassPool>,
}
impl Drop for AtlasLease {
    fn drop(&mut self) {
        if let Some(t) = self.share.release(&self.key) {
            self.pool.give_texture(t);
        }
    }
}
impl AtlasShare {
    fn acquire(&self, key: &str) -> Option<wgpu::Texture> {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let e = m.get_mut(key)?;
        e.1 += 1;
        self.counts[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(e.0.clone())
    }
    /// Publish this submitted texture or acquire the existing one under
    /// the same lock. Return the duplicate to the pool outside the lock.
    fn publish(&self, key: &str, fresh: wgpu::Texture, pool: &pl::GrassPool) -> wgpu::Texture {
        let winner = {
            let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            let Some((texture, holds)) = m.get_mut(key) else {
                m.insert(key.to_owned(), (fresh.clone(), 1));
                self.counts[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return fresh;
            };
            *holds += 1;
            self.counts[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            texture.clone()
        };
        pool.give_texture(fresh);
        winner
    }
    /// The texture once its last window released it.
    fn release(&self, key: &str) -> Option<wgpu::Texture> {
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let e = m.get_mut(key)?;
        e.1 -= 1;
        if e.1 == 0 { m.remove(key).map(|e| e.0) } else { None }
    }
    /// (distinct atlases resident, atlases created, shared binds)
    pub fn stats(&self) -> (usize, u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.map.lock().map(|m| m.len()).unwrap_or(0), self.counts[0].load(Relaxed), self.counts[1].load(Relaxed))
    }
}
fn hex32(text: &str) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(text.as_bytes()))
}
/// The five grass WGSL texts ([`WGSL_FILES`] order) and where they came from.
///
/// - `wgsl` non-empty: the labelled DIAGNOSTIC override (`--grass-wgsl <dir>`), read as given;
/// - else the first-start prepared entry `grass-wgsl` (prep cache);
/// - else (cache off) the installed DXBC translated now, in process (`grass_translate`).
///
/// No stored shader text is needed by default; a translator refusal is returned as the error.
pub fn grass_wgsl(wgsl: &Path) -> Result<([String; 5], String)> {
    let read_dir = |dir: &Path| -> Result<[String; 5]> {
        let rd = |n: &str| std::fs::read_to_string(dir.join(n)).map_err(|e| bad(format!("{n}: {e}")));
        Ok([rd(WGSL_FILES[0])?, rd(WGSL_FILES[1])?, rd(WGSL_FILES[2])?, rd(WGSL_FILES[3])?, rd(WGSL_FILES[4])?])
    };
    if !wgsl.as_os_str().is_empty() {
        eprintln!("map grass: DIAGNOSTIC OVERRIDE --grass-wgsl: grass WGSL read from {} (not translated from the installed game)", wgsl.display());
        return Ok((read_dir(wgsl)?, format!("diagnostic override --grass-wgsl {}", wgsl.display())));
    }
    #[cfg(feature = "iridia-adapter")]
    {
        use crate::grass_translate as t;
        if let Some(e) = d2r_assets::prepared::get("grass-wgsl") {
            let rd = |n: &str| e.read_to_string(n).map_err(|x| bad(format!("{n}: {}", x.0)));
            return Ok(([rd(WGSL_FILES[0])?, rd(WGSL_FILES[1])?, rd(WGSL_FILES[2])?, rd(WGSL_FILES[3])?, rd(WGSL_FILES[4])?], format!("prepared at first start ({})", e.dir.display())));
        }
        let rd = |rel: &str| d2r_assets::gamefiles::active().ok_or_else(|| bad("grass translation needs the installed game (GameFiles) or --grass-wgsl"))?.read(rel).map_err(|e| bad(e.0));
        let dxbc = t::dxbc_from_containers(&rd(t::CS_BIN)?, &rd(t::VS_BIN)?, &rd(t::VIS_BIN)?, &rd(t::LIT_BIN)?).map_err(bad)?;
        for n in t::version_notes(&dxbc) {
            eprintln!("{n}");
        }
        let started = std::time::Instant::now();
        let w = t::translate(&dxbc).map_err(bad)?;
        eprintln!("map grass: grass programs translated from the installed game in {:.0} ms", started.elapsed().as_secs_f64() * 1e3);
        let [a, b, c, d, e] = w.files.map(|(_, text)| text);
        return Ok(([a, b, c, d, e], "translated at start from the installed game".into()));
    }
    #[cfg(not(feature = "iridia-adapter"))]
    Err(bad("this build has no grass translator (feature iridia-adapter); pass --grass-wgsl <dir>"))
}
impl GrassDomain {
    pub fn new(device: &wgpu::Device, root: &Path, wgsl: &Path, extent: [u32; 2]) -> Result<Self> {
        let originals = crate::map_draw::OriginalPrograms::load(root).map_err(bad)?;
        let dx = |r| Dxbc::from_original(originals.get(r).ok_or_else(|| bad("original grass program"))?).map_err(bad);
        let (vs, vis, lit) = (dx(crate::map_draw::Program::GrassVertex)?, dx(crate::map_draw::Program::GrassVisibilityPixel)?, dx(crate::map_draw::Program::GrassLightingPixel)?);
        let (texts, wgsl_source) = grass_wgsl(wgsl)?;
        let [vis_vs, vis_fs, lit_vs, lit_fs, cs_text] = texts;
        let payload_sha256 = serde_json::json!({"cs": hex32(&cs_text), "vis_vs": hex32(&vis_vs), "vis_fs": hex32(&vis_fs), "lit_vs": hex32(&lit_vs), "lit_fs": hex32(&lit_fs)});
        let progs = gd::GrassPrograms::from_compiler_wgsl(vis_vs, vis_fs, lit_vs, lit_fs).map_err(bad)?;
        let mut draw = gd::GrassDraw::new(device, &progs, &vs, &vis, &lit).map_err(bad)?;
        // 922: the original global sampler table (s0 WRAP[q], s1 CLAMP[q] at the original
        // Texture Anisotropy quality; s3/s4 fixed) instead of the Bank45 diagnostic samplers.
        let table = crate::map_environment::original_sampler_table(root).map_err(bad)?;
        let descs = gd::GrassDraw::LINEAR_REGISTERS.iter().map(|&r| Ok((r, crate::map_environment::wgpu_sampler(&table[r as usize]).map_err(bad)?))).collect::<Result<Vec<_>>>()?;
        draw.use_samplers(device, &descs).map_err(bad)?;
        let shader = pl::PlacementShader::from_compiler_wgsl(&cs_text).map_err(bad)?;
        // grass B1: with the height pass, t41 is the resident D16 target, drawn from the 878
        // terrain VS prefix, and s3 is the game's s3 (original table entry 3: point, clamp).
        let (placement, height) = if height::enabled() {
            let programs = crate::map_terrain::TerrainPrograms::prepare(root)?;
            let hp = Arc::new(height::HeightPass::new(device, &programs.vertex_wgsl)?);
            let s3 = crate::map_environment::wgpu_sampler(table.get(3).ok_or_else(|| bad("original sampler s3"))?).map_err(bad)?;
            (pl::PlacementPipeline::with_height(device, &shader, &s3, hp.t41_view().clone()).map_err(bad)?, Some(hp))
        } else {
            (pl::PlacementPipeline::new(device, &shader), None)
        };
        let receipt = serde_json::json!({"wgsl_source":wgsl_source,"payload_sha256":payload_sha256,
            "policies":["881 reference setters (CB3 rows 21..24, eye, source wind, elapsed)",format!("922 original global sampler table s0/s1/s3/s4 (Texture Anisotropy quality {})", crate::map_environment::texture_anisotropy()),"light grid: empty unless the host writes the shared map_lights grid (922 GrassDraw::write_light_grid)","compare Never for comparison samplers whose users are typed NULL"]});
        let mut receipt = receipt;
        receipt["height"] = serde_json::json!(height.as_ref().map(|h| serde_json::json!({"t41":"resident Depth16Unorm 2048^2, game height pass (key 0x800 terrain, ortho RH, clear 1.0, LESS)","s3":"original table entry 3","bytes":h.resident_bytes()})));
        receipt["frame"] = serde_json::json!(frame_grass::enabled().then(|| "one square per frame; HYPOTHESIS ring origin = player cell - 9; frame ring from the windows' resident rings"));
        Ok(Self { draw, placement, targets: std::sync::RwLock::new(Arc::new(gd::GrassTargets::new(device, extent))), receipt, grass_pool: Arc::default(), atlas_share: Arc::default(), height, frame_grass: Default::default(), shadow: None, #[cfg(feature = "map-scene")] grass_clutter: Default::default() })
    }
    /// Early prefetch for pinned and generated Act I windows.
    #[cfg(feature = "map-scene")]
    pub fn grass_clutter(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Arc<crate::map_clutter_draw::ClutterDomain>> {
        self.clutter_for(device, queue, crate::map_clutter_draw::DEFAULT_BIOME)
    }

    /// Early prefetch of the domain of `biome` (a window's biome stem, `GrassFacts::biome`).
    #[cfg(feature = "map-scene")]
    pub fn clutter_biome(&self, device: &wgpu::Device, queue: &wgpu::Queue, biome: &str) -> Option<Arc<crate::map_clutter_draw::ClutterDomain>> {
        self.clutter_for(device, queue, biome)
    }

    #[cfg(feature = "map-scene")]
    fn clutter_for(&self, device: &wgpu::Device, queue: &wgpu::Queue, biome: &str) -> Option<Arc<crate::map_clutter_draw::ClutterDomain>> {
        self.grass_clutter.get(biome, device, queue, self.height.is_some())
    }
}

/// CPU facts of a window's grass (parsed off the frame thread).
pub struct GrassFacts {
    town_density: Option<town_grass_density::TownDensity>,
    pub inputs: pl::PlacementInputs,
    pub wind: [f32; 8],
    pub check_ms: f64,
    #[cfg(feature = "map-scene")]
    biome: String,
    /// Window-independent GPU objects (placement inputs/records and the atlas),
    /// created on the facts worker (878c) and taken by the frame-thread bind.
    prebuilt: Mutex<Option<Prebuilt>>,
}

struct Prebuilt {
    placement: pl::WindowPlacement,
    atlas: wgpu::Texture,
    lease: Option<AtlasLease>,
    #[cfg(feature = "map-scene")]
    pending: Option<Box<secondary::Pending>>,
}
impl GrassFacts {
    fn window_constants(&self) -> Result<[Vec<u8>; 4]> {
        let mut constants = self.inputs.constants.clone().map(|c| c.to_vec());
        if let Some(rows) = &self.town_density {
            rows.write(&mut constants[2])?;
        }
        Ok(constants)
    }

    /// Creates and uploads the placement resources and the atlas (no uploaded
    /// window resources involved), off the frame thread.
    pub fn prebuild(&self, device: &wgpu::Device, queue: &wgpu::Queue, d: &GrassDomain, source: &RendererPrepared) -> Result<f64> {
        self.prebuild_impl(device, queue, d, source, None)
    }

    /// Prebuild on the viewer facts worker using the streaming store's submission gate.
    pub fn prebuild_with_submission(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        d: &GrassDomain,
        source: &RendererPrepared,
        gate: &Mutex<()>,
    ) -> Result<f64> {
        self.prebuild_impl(device, queue, d, source, Some(gate))
    }

    fn prebuild_impl(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        d: &GrassDomain,
        source: &RendererPrepared,
        gate: Option<&Mutex<()>>,
    ) -> Result<f64> {
        let t0 = std::time::Instant::now();
        // The first window of a biome prepares its clutter off the frame thread.
        #[allow(unused_mut)]
        let mut consts = self.window_constants()?;
        #[cfg(feature = "map-scene")]
        if let Some(clutter) = d.clutter_for(device, queue, &self.biome) {
            crate::map_clutter::patch_constants(&clutter.table, &mut consts[2])?;
        }
        // 900: no queue writes here (the queue's pending-writes lock blocked the
        // frame thread for the whole staging allocation + copy): contents are
        // staged in buffers mapped at creation.
        let placement = pl::WindowPlacement::new_pooled(device, &d.placement, &self.inputs, &consts, &d.grass_pool).map_err(bad)?;
        let src_atlas = source.grass().map_err(bad)?.atlas();
        let key = src_atlas.identity().to_string();
        // 908-int4: an atlas with the same content identity already on the device is shared.
        let shared = d.atlas_share.acquire(&key);
        let (atlas, copies) = match &shared {
            Some(t) => (t.clone(), vec![]),
            None => gd::upload_atlas_pooled(device, src_atlas, Some(&d.grass_pool)).map_err(bad)?,
        };
        // 900c: the staged copies are submitted here (one command buffer, no queue
        // write), not at the window's first record: a prebuilt lookahead window held
        // its staging set until it was first drawn, so arriving pairs found the pool's
        // sets in use and allocated new staging (900c-vk-r14 frames 444-460, +114, GPU
        // waits 76-141 ms). The staging returns to the pool once this submission completed.
        // 900e: in submissions of <= PREBUILD_CHUNK_BYTES, each after the previous one
        // completed on the GPU. One submission of a whole window (inputs + atlas) kept
        // the shared queue busy for 15-25 ms, so the next frame's submit waited inside the
        // driver (900e-dx12-diag2: NtGdiDdDDIWaitForSynchronizationObjectFromCpu in
        // ExecuteCommandLists / command list Reset; the frame before showed 16-23 ms
        // completion latency for a 2.2-2.7 ms frame). Same bytes, same order.
        let staged = placement.take_pending();
        // An existing share is already acquired. Balance it even on submission failure.
        let hold = || AtlasLease { key: key.clone(), share: d.atlas_share.clone(), pool: d.grass_pool.clone() };
        let mut lease = shared.is_some().then(hold);
        submit_grass_copies(device, queue, gate, &staged, &copies, || true)?;
        drop((staged, copies));
        let atlas = if lease.is_some() { atlas } else {
            let texture = d.atlas_share.publish(&key, atlas, &d.grass_pool);
            lease = Some(hold());
            texture
        };
        *self.prebuilt.lock().map_err(|_| bad("prebuilt poisoned"))? = Some(Prebuilt {
            placement, atlas, lease,
            #[cfg(feature = "map-scene")]
            pending: None,
        });
        Ok(t0.elapsed().as_secs_f64() * 1e3)
    }
}
fn submit_grass_copies(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    gate: Option<&Mutex<()>>,
    staged: &[pl::PendingTextureCopy],
    copies: &[pl::PendingTextureCopy],
    wanted: impl Fn() -> bool,
) -> Result<()> {
    let pieces: Vec<_> = staged
        .iter()
        .chain(copies.iter())
        .flat_map(|c| {
            c.pieces(PREBUILD_CHUNK_BYTES)
                .into_iter()
                .map(move |p| (c, p))
        })
        .collect();
    let mut at = 0;
    while at < pieces.len() {
        if !wanted() {
            return Err(bad("grass prebuild cancelled"));
        }
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("900c grass prebuild staged copies"),
        });
        let mut bytes = 0u64;
        while at < pieces.len() && (bytes == 0 || bytes + pieces[at].1.3 <= PREBUILD_CHUNK_BYTES) {
            let (c, (layer, y0, y1, b)) = pieces[at];
            c.encode_rows(&mut enc, layer, y0, y1);
            bytes += b;
            at += 1;
        }
        let commands = enc.finish();
        let done = {
            let _submission = gate.map(|gate| gate.lock().unwrap_or_else(|e| e.into_inner()));
            if queue.submit([commands]).is_none() {
                return Err(bad("grass prebuild submission refused"));
            }
            crate::submit_log::submitted(queue, "grass_prebuild", bytes);
            (at < pieces.len()).then(|| {
                let (tx, rx) = std::sync::mpsc::channel();
                // wgpu can flush pending writes while registering the callback.
                queue.on_submitted_work_done(move || {
                    let _ = tx.send(());
                });
                rx
            })
        };
        if let Some(done) = done {
            wait_submitted(device, done);
        }
    }
    Ok(())
}
/// 900e: staging bytes per grass prebuild submission (~1-2 ms of upload copy).
pub const PREBUILD_CHUNK_BYTES: u64 = 16 << 20;
/// 900e: waits (on the calling worker) until the queue's work submitted so far
/// completed. Completion callbacks are delivered by the upload thread's 1 ms poll;
/// this thread polls itself only if none arrived within 50 ms.
fn wait_submitted(device: &wgpu::Device, rx: std::sync::mpsc::Receiver<()>) {
    let t0 = std::time::Instant::now();
    loop {
        match rx.recv_timeout(std::time::Duration::from_millis(5)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if t0.elapsed() > std::time::Duration::from_millis(50) => {
                let _ = device.poll(wgpu::PollType::Poll);
                if t0.elapsed() > std::time::Duration::from_secs(10) {
                    return;
                }
            }
            Err(_) => {}
        }
    }
}
impl GrassDomain {
    /// The current shared ID/UV/normal targets.
    pub fn targets(&self) -> Arc<gd::GrassTargets> {
        self.targets.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Build the targets for a candidate extent without publishing them to grass readers.
    /// Check the device error scopes before committing this candidate.
    pub fn prepare_targets(
        &self,
        device: &wgpu::Device,
        extent: [u32; 2],
    ) -> Arc<gd::GrassTargets> {
        Arc::new(gd::GrassTargets::new(device, extent))
    }
    /// Publish the checked targets at the frame boundary where the grass bindings are updated.
    pub fn commit_targets(&self, prepared: Arc<gd::GrassTargets>) {
        *self.targets.write().unwrap_or_else(|e| e.into_inner()) = prepared;
    }
    /// The shared targets at a new render extent; bound windows take
    /// them with [`GrassWindow::rebind_targets`].
    pub fn resize_targets(&self, device: &wgpu::Device, extent: [u32; 2]) {
        self.commit_targets(self.prepare_targets(device, extent));
    }
    /// grass B2 (default ON, `D2R_GRASS_FRAME=0` off): once per frame, after the windows' grass
    /// records (atlas uploads): the frame's height pass, placement, Clutter placement and draws for the
    /// square around `player` (world position of the selected unit). `bank`: the current whole terrain
    /// bank of a bound window; `receiver`: the frame's shadow receiver rows. No-op until a grass
    /// window was bound or in the per-window form.
    #[allow(clippy::too_many_arguments)]
    pub fn record_frame(&self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, player: [f32; 3], bank: &[u8], receiver: Option<&crate::map_shadows::ReceiverRows>, seconds: f32, hdr: &wgpu::TextureView, depth: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        let Some(f) = self.frame_grass.lock().map_err(|_| bad("frame poisoned"))?.clone() else { return Ok(()) };
        f.record(self, device, queue, encoder, player, bank, receiver, seconds, hdr, depth, ts)
    }
    /// The frame (None in the per-window form or before the first bind).
    pub fn frame_grass(&self) -> Option<Arc<frame_grass::FrameGrass>> {
        self.frame_grass.lock().ok().and_then(|f| f.clone())
    }
    /// grass B2 status text (empty without the frame).
    pub fn frame_status(&self) -> String {
        self.frame_grass.lock().ok().and_then(|f| f.as_ref().map(|f| format!("{} ring {:.1} MiB", f.status(), f.resident_bytes() as f64 / 1048576.0))).unwrap_or_default()
    }
    /// Windows bound from now on read the shared directional shadow array (t39) with
    /// the original s6, so the grass lighting PS takes its own receiver branch once the frame's
    /// receiver rows are written ([`GrassWindow::record_receiving`]). Honours `D2R_GRASS_SHADOW=0`.
    pub fn with_shadow_receiver(mut self, targets: &crate::map_shadows::ShadowTargets) -> Self {
        if grass_shadow_enabled() {
            self.shadow = Some(gd::ShadowReceiver { array: targets.array_view.clone(), s6: targets.s6.clone() });
        }
        self
    }
    /// 900: fills the resource pool at the shapes of `facts` (before the traversal).
    pub fn prewarm_pool(&self, device: &wgpu::Device, facts: &GrassFacts, source: &RendererPrepared, dest: usize, staging: usize) -> Result<()> {
        let atlas = gd::atlas_desc(source.grass().map_err(bad)?.atlas()).map_err(bad)?;
        self.grass_pool.prewarm(device, &facts.inputs, &atlas, dest, staging, self.placement.height_pass()).map_err(bad)
    }
}
/// CB10[47].zw of the window's grass CB10 (the t41 square origin).
#[path = "grass_layer_dump.rs"]
mod layer_dump; // grassref hook: diagnostic module in its own file
fn cb10_47_origin(cb10: &[u8]) -> [f32; 2] {
    let f = |at: usize| f32::from_le_bytes(cb10[at..at + 4].try_into().unwrap());
    [f(47 * 16 + 8), f(47 * 16 + 12)]
}
pub fn grass_facts(source: &RendererPrepared) -> Result<GrassFacts> {
    grass_facts_for_biome(source, None)
}

/// `biome` is the biome used to produce this window's layer ring. Pinned windows use Act I.
pub fn grass_facts_for_biome(source: &RendererPrepared, biome: Option<&str>) -> Result<GrassFacts> {
    let town_density = town_grass_density::for_window(biome)?;
    let t0 = std::time::Instant::now();
    let g = source.grass().map_err(bad)?;
    let inputs = pl::PlacementInputs::from_grass_for(g, height::enabled()).map_err(bad)?;
    let mut wb = [0u8; 32];
    g.wind().read_exact_at(0, &mut wb).map_err(bad)?;
    let wind = std::array::from_fn(|i| f32::from_le_bytes(wb[i * 4..i * 4 + 4].try_into().unwrap()));
    Ok(GrassFacts { inputs, wind, town_density, check_ms: t0.elapsed().as_secs_f64() * 1e3, prebuilt: Default::default(),
        #[cfg(feature = "map-scene")]
        biome: biome.unwrap_or(crate::map_clutter_draw::DEFAULT_BIOME).to_owned(),
    })
}

impl Drop for GrassWindow {
    fn drop(&mut self) {
        let _retired = self.detach_frame();
        if let Some(pool) = &self.grass_pool {
            // A shared atlas returns through its lease (dropped with the window).
            if self.atlas_lease.is_none() {
                pool.give_texture(self._atlas.clone());
            }
        }
    }
}

/// Only the runtime terrain producer omits the secondary tile lists to mean
/// "all cells use the primary". Missing provenance cannot make that promise.
#[cfg(any(feature = "map-scene", test))]
#[derive(Debug)]
pub(crate) enum GrassOwners {
    Unknown,
    Single,
    Mixed(Box<d2r_map::grass::biomes::WindowBiomes>),
}

#[cfg(any(feature = "map-scene", test))]
impl GrassOwners {
    fn from_row(enabled: bool, key: &str, row: Option<&serde_json::Value>) -> Self {
        let Some(row) = row.filter(|_| enabled) else { return Self::Unknown };
        let provenance = &row["provenance"];
        if row["storageSchema"].as_str() != Some(d2r_map::generation::stream_source::ROW_SCHEMA)
            || provenance["producer"] != "d2r-map generation::window_producer (908)"
            || provenance["window"].as_str() != Some(key)
        {
            return Self::Unknown;
        }
        // Check the grass input carried by this row, never a later plan overlay.
        let Some(label) = provenance["grassInput"].as_str().filter(|s| !s.is_empty()) else { return Self::Unknown };
        let Some(inputs) = row["inputs"].as_array() else { return Self::Unknown };
        let mut grass = inputs.iter().filter(|i| i["role"] == "grass-input");
        if grass.next().and_then(|i| i["reference"]["path"].as_str()) != Some(label) || grass.next().is_some() {
            return Self::Unknown;
        }
        match provenance.get("grassBiomes") {
            None => Self::Single,
            Some(data) => d2r_map::grass::biomes::WindowBiomes::from_provenance(data).map_or(Self::Unknown, Self::Mixed),
        }
    }

    pub(crate) fn verified(&self, biome: &str) -> bool {
        match self {
            Self::Unknown => false,
            Self::Single => !biome.is_empty(),
            Self::Mixed(owners) => owners.primary() == biome,
        }
    }

    pub(crate) fn stem<'a>(&'a self, biome: &'a str, cell: [i32; 2]) -> Option<&'a str> {
        if !self.verified(biome) {
            return None;
        }
        match self {
            Self::Unknown => None,
            Self::Single => cell.into_iter().all(|i| (0..d2r_map::generation::terrain_cache::RING_TILES).contains(&i64::from(i))).then_some(biome),
            Self::Mixed(owners) => owners.stem(cell),
        }
    }
}

/// Consume a registration on eviction. A deferred drop then has no key
/// left with which to remove the next occupant of this slot.
struct FrameRegistration<R, T> {
    owner: Arc<R>,
    key: Option<String>,
    remove: fn(&R, &str) -> Option<T>,
}
impl<R, T> FrameRegistration<R, T> {
    fn new(owner: Arc<R>, key: String, remove: fn(&R, &str) -> Option<T>) -> Self {
        Self {
            owner,
            key: Some(key),
            remove,
        }
    }
    fn detach(&mut self) -> Option<T> {
        (self.remove)(&self.owner, &self.key.take()?)
    }
}
impl<R, T> Drop for FrameRegistration<R, T> {
    fn drop(&mut self) {
        drop(self.detach());
    }
}

#[test]
fn late_grass_release_preserves_same_key_replacement() {
    use std::collections::HashMap;
    type Owners = Mutex<HashMap<String, Arc<u8>>>;
    fn remove(owners: &Owners, key: &str) -> Option<Arc<u8>> {
        owners.lock().unwrap().remove(key)
    }
    let owners = Arc::new(Owners::default());
    let bind = |tag| {
        let key = "64-128".to_owned();
        let lease = Arc::new(tag);
        let held = Arc::downgrade(&lease);
        assert!(owners.lock().unwrap().insert(key.clone(), lease).is_none());
        (FrameRegistration::new(owners.clone(), key, remove), held)
    };
    let (mut old, first) = bind(1u8);
    let retired = old.detach().unwrap();
    let (replacement, second) = bind(2u8);
    assert!(first.upgrade().is_some());
    // Drop the exact pair sent to the completion worker after re-entry.
    std::thread::spawn(move || drop((old, retired)))
        .join()
        .unwrap();
    assert!(first.upgrade().is_none());
    assert_eq!(owners.lock().unwrap().get("64-128").map(|v| **v), Some(2));
    assert!(second.upgrade().is_some());
    drop(replacement);
    assert!(owners.lock().unwrap().is_empty());
    assert!(second.upgrade().is_none());
}

/// One window's grass GPU state.
pub struct GrassWindow {
    consts: [Vec<u8>; 4],
    wind: [f32; 8],
    placement: pl::WindowPlacement,
    draw: gd::WindowGrass,
    /// 900: staged atlas uploads, encoded by the first record.
    atlas_copies: std::sync::Mutex<Vec<pl::PendingTextureCopy>>,
    _atlas: wgpu::Texture,
    /// 900: the atlas returns to the pool when the window is dropped.
    grass_pool: Option<Arc<pl::GrassPool>>,
    /// 908-int4: hold on a shared atlas (released to [`AtlasShare`], not the pool).
    atlas_lease: Option<AtlasLease>,
    pub capacity: u32,
    pub base_slots: Vec<u32>,
    /// grass B1: this window's terrain (registered for every square it overlaps), its square and
    /// its strip probe (records below -100 for the status line).
    height: Option<(Arc<height::HeightDraw>, Option<(height::HeightSquare, Arc<height::StripProbe>)>)>,
    /// grass B2: the frame this window feeds (ring, atlas, base views) and its key.
    frame_grass: Option<FrameRegistration<frame_grass::FrameGrass, frame_grass::FrameWindow>>,
    /// grass_clutter: this window's Clutter placement and draw state.
    #[cfg(feature = "map-scene")]
    grass_clutter: Option<(Arc<crate::map_clutter_draw::ClutterDomain>, crate::map_clutter_draw::ClutterWindowState)>,
}
impl GrassWindow {
    /// Stop contributing immediately but let the caller retain the old ring
    /// views and material leases through its GPU completion gate.
    pub(crate) fn detach_frame(&mut self) -> Option<frame_grass::FrameWindow> {
        self.frame_grass.as_mut()?.detach()
    }

    /// The lighting views over the domain's current targets. Ok(false)
    /// when already bound on them.
    pub fn rebind_targets(&mut self, device: &wgpu::Device, d: &GrassDomain) -> Result<bool> {
        self.draw.rebind_targets(device, &d.draw, &d.targets()).map_err(bad)
    }

    /// Prepare this resident window's lighting group while its current draw stays usable.
    pub fn prepare_binding(
        &self,
        device: &wgpu::Device,
        d: &GrassDomain,
        targets: &gd::GrassTargets,
    ) -> Option<gd::PreparedGrassBinding> {
        self.draw.prepare_binding(device, &d.draw, targets)
    }

    /// Install a checked token on the same resident window at the resize boundary.
    pub fn install_binding(&mut self, prepared: gd::PreparedGrassBinding) {
        self.draw.install_binding(prepared);
    }

    pub fn bind(device: &wgpu::Device, queue: &wgpu::Queue, d: &GrassDomain, facts: &Arc<GrassFacts>, source: &RendererPrepared, uploaded: &crate::map_streaming_gpu::UploadedWindow) -> Result<Self> {
        Self::bind_with_biomes(device, queue, d, facts, source, uploaded, None)
    }

    pub(crate) fn bind_with_biomes(device: &wgpu::Device, queue: &wgpu::Queue, d: &GrassDomain, facts: &Arc<GrassFacts>, source: &RendererPrepared, uploaded: &crate::map_streaming_gpu::UploadedWindow, generated_row: Option<&serde_json::Value>) -> Result<Self> {
        #[cfg(not(feature = "map-scene"))]
        let _ = generated_row;
        #[allow(unused_mut)]
        let mut consts = facts.window_constants()?;
        // grass_clutter: the Clutter rows of the shared grass/clutter CB11 (rows the grass CS never reads).
        #[cfg(feature = "map-scene")]
        let clutter = d.clutter_for(device, queue, &facts.biome);
        #[cfg(feature = "map-scene")]
        if let Some(c) = &clutter {
            crate::map_clutter::patch_constants(&c.table, &mut consts[2])?;
        }
        let prebuilt = facts.prebuilt.lock().map_err(|_| bad("prebuilt poisoned"))?.take();
        let grass_pool = prebuilt.is_some().then(|| d.grass_pool.clone());
        #[cfg(feature = "map-scene")]
        let mut pending = None;
        let (placement, atlas, copies, atlas_lease) = match prebuilt {
            Some(p) => {
                #[cfg(feature = "map-scene")]
                {
                    pending = p.pending.filter(|m| m.matches(source, generated_row));
                }
                (p.placement, p.atlas, vec![], p.lease)
            }
            None => (
                pl::WindowPlacement::new(device, queue, &d.placement, &facts.inputs, &consts).map_err(bad)?,
                gd::upload_atlas(device, queue, source.grass().map_err(bad)?.atlas()).map_err(bad)?,
                vec![],
                None,
            ),
        };
        // T35/t36 read the window's resident terrain ring (no copy).
        let ring = placement.needs_ring();
        let mut ring_textures = None;
        if ring {
            let [t35, t36] = gd::uploaded_ring_textures(uploaded, source).map_err(bad)?;
            placement.bind_ring(device, &d.placement, &t35, &t36).map_err(bad)?;
            layer_dump::dump(device, queue, source.key(), &consts[0], &t36); // grassref hook: t36 read-back, off unless D2R_GRASS_LAYER_DUMP
            ring_textures = Some([t35, t36]);
        }
        ab_dump(device, queue, d, &placement, source.key(), ring);
        #[cfg(feature = "map-scene")]
        let grass_clutter = match &clutter {
            Some(c) if !frame_grass::enabled() => c.bind_window(device, &d.placement, &placement)?.map(|w| (c.clone(), w)),
            _ => None,
        };
        let base = gd::uploaded_base_views(uploaded, source).map_err(bad)?;
        let base_slots = base.iter().map(|(s, _)| *s).collect();
        let draw = gd::WindowGrass::new_receiving(device, &d.draw, &placement, &atlas, &base, &d.targets(), d.shadow.as_ref()).map_err(bad)?;
        let frame = frame_grass::enabled();
        let height = match &d.height {
            Some(hp) => {
                let (terrain, bank) = height::HeightDraw::bind(device, hp, uploaded, source)?;
                let terrain = Arc::new(terrain);
                hp.register(&terrain);
                // B2: the frame places and draws; the window only registers its terrain.
                let own = if frame {
                    None
                } else {
                    let square = height::HeightSquare::new(device, hp, &bank, cb10_47_origin(&consts[0]))?;
                    let probe = height::StripProbe::new(device, hp, source.key(), &placement.records, &placement.counter, placement.plan.capacity);
                    Some((square, probe))
                };
                Some((terrain, own))
            }
            None => None,
        };
        let frame_grass = if frame {
            let ring = ring_textures.ok_or_else(|| bad("frame mode needs the ring-resident grass inputs"))?;
            let mut slot = d.frame_grass.lock().map_err(|_| bad("frame poisoned"))?;
            let f = match slot.as_ref() {
                Some(f) => f.clone(),
                None => {
                    let f = Arc::new(frame_grass::FrameGrass::new(device, queue, d, &facts.inputs, facts.wind, &ring)?);
                    *slot = Some(f.clone());
                    f
                }
            };
            let cells = cb10_47_origin(&consts[0]).map(|v| (v / frame_grass::CELL).round() as i32);
            f.register(source.key(), frame_grass::FrameWindow { cells, ring, town_density: facts.town_density.clone(), atlas: atlas.clone(), base: gd::uploaded_base_views(uploaded, source).map_err(bad)?,
                #[cfg(feature = "map-scene")]
                secondary: None,
                #[cfg(feature = "map-scene")]
                pending,
                #[cfg(feature = "map-scene")]
                tile_biomes: GrassOwners::from_row(frame_grass::mixed_enabled(), source.key(), generated_row),
                grass_cb11: facts.inputs.constants[2].clone(),
                #[cfg(feature = "map-scene")]
                biome: facts.biome.clone(),
                #[cfg(feature = "map-scene")]
                clutter,
            });
            Some(FrameRegistration::new(f, source.key().to_string(), frame_grass::FrameGrass::remove_window))
        } else {
            None
        };
        Ok(Self { consts, wind: facts.wind, capacity: placement.plan.capacity, placement, draw, atlas_copies: std::sync::Mutex::new(copies), _atlas: atlas, grass_pool, atlas_lease, base_slots, height, frame_grass, #[cfg(feature = "map-scene")] grass_clutter })
    }
    /// grass_clutter: this window's Clutter draws into the open Foliage OIT pass, with the region
    /// Foliage window of the same key (its draw-0 resources). 0 without Clutter.
    #[cfg(feature = "map-scene")]
    pub fn record_clutter(&self, _d: &GrassDomain, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, foliage: &crate::map_foliage_stream::FoliageWindow, shared: &crate::map_foliage_stream::FoliageShared) -> Result<usize> {
        match &self.grass_clutter {
            Some((c, w)) => c.record_draw(device, pass, w, &foliage.gpu, &shared.zero, &shared.samplers),
            _ => Ok(0),
        }
    }
    /// The Clutter draws of one extra original pass (`PREPASS` key 4 /
    /// `OPAQUE` key 1) into an open pass over the HDR + normal targets and the scene depth.
    pub fn record_clutter_extra(&self, _d: &GrassDomain, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, foliage: &crate::map_foliage_stream::FoliageWindow, shared: &crate::map_foliage_stream::FoliageShared, which: usize) -> Result<usize> {
        match &self.grass_clutter {
            Some((c, w)) => c.record_extra(device, pass, w, &foliage.gpu, &shared.zero, &shared.samplers, which),
            _ => Ok(0),
        }
    }
    #[cfg(feature = "map-scene")]
    pub fn record_terrain_clutter(&self, d: &GrassDomain, pass: &mut wgpu::RenderPass<'_>, frame: &crate::map_clutter_draw::ClutterTerrainFrame<'_>, which: usize) -> Result<usize> {
        match &self.grass_clutter {
            Some((domain, window)) => domain.record_terrain_extra(&d.grass_clutter, pass, window, frame, which),
            None => Ok(0),
        }
    }
    /// grass_clutter: device bytes of this window's own Clutter buffers.
    #[cfg(feature = "map-scene")]
    pub fn clutter_bytes(&self) -> u64 {
        self.grass_clutter.as_ref().map_or(0, |(_, w)| w.place.bytes())
    }
    /// Per frame: the window's current terrain bank feeds the grass bank and
    /// the reference setters; then placement, visibility and lighting.
    #[allow(clippy::too_many_arguments)]
    pub fn record(&self, d: &GrassDomain, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, bank: &[u8], seconds: f32, hdr: &wgpu::TextureView, depth: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        self.record_receiving(d, queue, encoder, bank, None, seconds, hdr, depth, ts)
    }
    /// As [`Self::record`]; `receiver` = the frame's shadow receiver rows (CB10 rows 14..33, 48, 49,
    /// the terrain's own patch). Written only when this window binds the shared shadow array: with a
    /// typed-NULL t39 the rows would make the PS read zero shadow.
    #[allow(clippy::too_many_arguments)]
    pub fn record_receiving(&self, d: &GrassDomain, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, bank: &[u8], receiver: Option<&crate::map_shadows::ReceiverRows>, seconds: f32, hdr: &wgpu::TextureView, depth: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        // 900: staged atlas uploads (the frame's draw set reads the host window's atlas too).
        for c in self.atlas_copies.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default() {
            c.encode(encoder);
        }
        // grass B2: the frame places and draws ([`GrassDomain::record_frame`]); this
        // window's own bank and constants are not read (grassref: not written).
        if self.frame_grass.is_some() {
            return Ok(());
        }
        let patched;
        let bank = match receiver.filter(|_| self.draw.receives_shadow()) {
            Some(r) => {
                let mut b = bank.to_vec();
                r.patch_terrain_bank(&mut b).map_err(|e| bad(e.to_string()))?;
                patched = b;
                &patched[..]
            }
            None => bank,
        };
        self.draw.write_bank(queue, bank).map_err(bad)?;
        let fw = |at: usize| f32::from_le_bytes(bank[at..at + 4].try_into().unwrap());
        let r3 = 3 * 1536;
        let mut cbs = self.consts.clone();
        let live_wind = frame_grass::live_wind_from_bank(bank, self.wind);
        pl::apply_reference_setters(
            &mut cbs,
            &pl::ReferenceSetters { world_view_projection: std::array::from_fn(|i| fw(r3 + 336 + 4 * i)), eye_object: [fw(r3 + 144 + 48), fw(r3 + 144 + 52), fw(r3 + 144 + 56)], wind: Some((live_wind, seconds)) },
        )
        .map_err(bad)?;
        self.placement.write_constants(queue, &cbs).map_err(bad)?;
        // grass B1: the game's height pass for this window's square, right before its dispatch.
        if let (Some(hp), Some((_, Some((square, _))))) = (&d.height, &self.height) {
            hp.record(encoder, square, &hp.overlapping(square.origin));
        }
        self.placement.record_timed(&d.placement, encoder, ts.map(|(q, b)| wgpu::ComputePassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(b), end_of_pass_write_index: Some(b + 1) }));
        // grass_clutter: the Clutter placement over the same square, constants and t41.
        #[cfg(feature = "map-scene")]
        if let Some((c, w)) = &self.grass_clutter {
            c.record_place(encoder, w);
        }
        // Count this window's underground records before the next window reuses them.
        if let (Some(hp), Some((_, Some((_, probe))))) = (&d.height, &self.height) {
            probe.record(hp, encoder);
        }
        self.draw.record(&d.draw, &self.placement, encoder, hdr, depth, &d.targets(), ts.map(|(q, b)| (q, b + 2)));
        Ok(())
    }
}

/// a5ring A/B (memory A5 proof; diagnostics only): with `D2R_GRASS_AB_DUMP=<dir>` the first
/// `D2R_GRASS_AB_MAX` (default 6) bound windows run one extra placement at bind with the source CB
/// bytes (no camera or wind setters, so two runs are comparable) and write
/// `<dir>/<key>.json`: record count and the SHA-256 of the records sorted bytewise (the GPU's
/// atomic order is not stable). Readback and hashing run off the frame thread.
fn ab_dump(device: &wgpu::Device, queue: &wgpu::Queue, d: &GrassDomain, placement: &pl::WindowPlacement, key: &str, ring: bool) {
    static DONE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Some(dir) = std::env::var_os("D2R_GRASS_AB_DUMP").map(std::path::PathBuf::from) else { return };
    let max = std::env::var("D2R_GRASS_AB_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(6usize);
    if DONE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= max { return; }
    let bytes = placement.plan.record_bytes;
    let rc = device.create_buffer(&wgpu::BufferDescriptor { label: Some("a5ring A/B counter"), size: 32, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let rr = device.create_buffer(&wgpu::BufferDescriptor { label: Some("a5ring A/B records"), size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut e = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("a5ring A/B placement") });
    placement.record(&d.placement, &mut e);
    e.copy_buffer_to_buffer(&placement.counter, 0, &rc, 0, 32);
    e.copy_buffer_to_buffer(&placement.records, 0, &rr, 0, bytes);
    queue.submit([e.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    for b in [&rc, &rr] {
        let tx = tx.clone();
        b.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r.is_ok()); });
    }
    let key = key.to_string();
    if let Err(e) = crate::host_jobs::Builder::new().name("grass AB readback".into()).spawn(move || {
        let ok = (0..2).all(|_| rx.recv_timeout(std::time::Duration::from_secs(120)).unwrap_or(false));
        if !ok { crate::host_jobs::record_failure("grass AB readback callback failed or timed out".into()); }
        let views = if ok { rc.slice(..).get_mapped_range().ok().zip(rr.slice(..).get_mapped_range().ok()) } else { None };
        let report = if let Some((vc, vr)) = views {
            use sha2::Digest;
            let counter: Vec<u32> = vc.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            let n = (counter[1] as u64).min(bytes / 160) as usize;
            let mut recs: Vec<[u8; 160]> = vr[..n * 160].chunks_exact(160).map(|c| c.try_into().unwrap()).collect();
            drop((vc, vr));
            recs.sort_unstable();
            let mut h = sha2::Sha256::new();
            for r in &recs { h.update(r); }
            let sha: String = h.finalize().iter().map(|x| format!("{x:02x}")).collect();
            serde_json::json!({"visibility":"private","publish":false,"draft":true,"key":key,"ring_resident":ring,"records":n,"counter":counter,"sorted_sha256":sha})
        } else {
            serde_json::json!({"key":key,"ring_resident":ring,"error":"readback failed or timed out"})
        };
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(format!("{key}.json")), serde_json::to_vec_pretty(&report).unwrap_or_default());
    }) { crate::host_jobs::record_failure(format!("grass AB readback worker refused: {e}")); }
}

#[cfg(test)]
mod grass_owner_tests {
    use super::GrassOwners;
    use serde_json::{Value, json};

    fn row() -> Value {
        let label = d2r_map::generation::stream_source::content_label(&[17; 32]);
        json!({
            "storageSchema": d2r_map::generation::stream_source::ROW_SCHEMA,
            "inputs": [{"role":"grass-input", "reference":{"path":label}}],
            "provenance": {"producer":"d2r-map generation::window_producer (908)", "window":"16-32", "grassInput":label}
        })
    }

    #[test]
    fn single_requires_the_generated_row_for_this_window_and_grass_input() {
        let data = row();
        let single = GrassOwners::from_row(true, "16-32", Some(&data));
        assert!(matches!(single, GrassOwners::Single));
        assert_eq!(single.stem("expansion_town", [17, 17]), Some("expansion_town"));
        assert_eq!(single.stem("expansion_town", [18, 0]), None);
        assert_eq!(single.stem("", [0, 0]), None);
        assert!(matches!(GrassOwners::from_row(true, "16-32", None), GrassOwners::Unknown));
        assert!(matches!(GrassOwners::from_row(true, "0-0", Some(&data)), GrassOwners::Unknown));
        for path in ["/storageSchema", "/provenance", "/provenance/producer", "/provenance/window", "/provenance/grassInput", "/inputs/0/reference/path"] {
            let mut bad = data.clone();
            *bad.pointer_mut(path).unwrap() = Value::Null;
            let owners = GrassOwners::from_row(true, "16-32", Some(&bad));
            assert!(!owners.verified("expansion_town"), "{path}");
            assert_eq!(owners.stem("expansion_town", [0, 0]), None, "{path}");
        }
    }

    #[test]
    fn malformed_or_disabled_ownership_only_withholds_mixing() {
        let mut data = row();
        data["provenance"]["grassBiomes"] = json!({"primary":"expansion_town", "parts":[["expansion_siege", [1, 323]]]});
        let mixed = GrassOwners::from_row(true, "16-32", Some(&data));
        assert_eq!(mixed.stem("expansion_town", [0, 0]), Some("expansion_town"));
        assert_eq!(mixed.stem("expansion_town", [17, 17]), Some("expansion_siege"));
        assert_eq!(mixed.stem("expansion_siege", [1, 0]), None);
        assert!(!mixed.verified("expansion_siege"));
        assert!(matches!(GrassOwners::from_row(false, "16-32", Some(&data)), GrassOwners::Unknown));
        for invalid in [Value::Null, json!({}), json!({"primary":"expansion_town", "parts":[["expansion_siege", [1, 1]]]})] {
            data["provenance"]["grassBiomes"] = invalid;
            for enabled in [false, true] {
                let owners = GrassOwners::from_row(enabled, "16-32", Some(&data));
                assert!(matches!(owners, GrassOwners::Unknown));
                assert_eq!(owners.stem("expansion_town", [0, 0]), None);
            }
        }
    }
}

#[cfg(test)]
mod cb10_47_warning_tests {
    #[test]
    fn warns_only_from_8_165() {
        assert!(super::cb10_47_warning(0.0).is_none());
        assert!(super::cb10_47_warning(-8.16).is_none());
        let w = super::cb10_47_warning(8.2).expect("warns at |Y| >= 8.165");
        assert!(w.contains("adds 10"), "{w}");
        assert!(super::cb10_47_warning(-9.0).expect("negative Y").contains("adds -10"));
    }
}
