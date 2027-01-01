//! grass B2: one grass square per frame. grassref (frame time):
//! DEFAULT ON; `D2R_GRASS_FRAME=0` goes back to the per-window form. The frame draw receives the
//! directional shadow like the windows and places/draws the Clutter of the same square
//! (grass_clutter). Open difference: the t10 grass force map (a per-frame interaction map written by
//! the renderables' `models_grass_force` pass) is still a neutral 1x1 texture, as in the per-window
//! form.
//!
//! STATIC: the game keeps one records buffer for one
//! 180-unit square and, every frame, runs one height pass, one placement dispatch and one draw set
//! for it. Its CB10[3].zw = (ring origin - ring phase) * 10 and CB10[47].zw = ring origin * 10 +
//! 10 * trunc(4 * H * V.y * V.xz / 10) (H = selected unit Y, V = row 2 of the camera inverse view).
//!
//! Here, per frame ([`FrameGrass::record`]):
//! - square origin O (cells) = [`ring_origin`] of the player position. **HYPOTHESIS: the game's
//!   terrain ring origin is the player's cell - 9 on each axis** (a ring centred on the player).
//!   The desired origin the game passes to its ring manager comes from the player/view selection,
//!   which was not traced (UNRESOLVED). The ring's large-move reset (> 324 cells) is not modelled
//!   either: CB10[3].zw is (O - O mod 18) * 10, the game's value while its ring has not been reset
//!   since start (the same rule as bank_template's ring-resident `constants_for`).
//! - constants ([`frame_constants`]): the shared layer table of any window with the per-window rows
//!   recomputed for O: CB10 rows 1/3/47, CB3 row 24, CB2 row 3. Rows 1, CB3 24 and CB2 3 keep the
//!   window packet's AUTHORED host values (centre of the square), as `constants_for` writes them.
//! - t35/t36: one frame ring ([`FrameRing`]). Every window's resident ring stores cell c at slot
//!   c mod 18 (its CB10[3].zw is a multiple of 180), so the frame ring is filled block by block
//!   (128 x 128 texels per cell) from any bound window holding that cell; a block is copied only
//!   when its cell changes. Cells no bound window holds are zero blocks (HOST POLICY, counted as
//!   missing in the status).
//! - t41: the B1 height pass for the square at CB10[47].zw.
//! - one placement into the shared records, the B1 strip probe, one draw set (atlas and lighting
//!   base views of the window holding the player's cell).
//!
//! The per-window bind still creates its placement and draw state (small: the inputs are resident);
//! in frame mode only [`FrameGrass::record`] dispatches and draws.
use super::height as h;
use crate::map_grass_draw as gd;
use crate::map_grass_placement as pl;
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[path = "map_grass_frame/selector_copy.rs"]
mod selector_copy;
use selector_copy::SelectorCopy;
#[cfg(all(test, feature = "map-scene"))]
#[path = "map_grass_frame/ring_readback.rs"]
mod ring_readback;
#[cfg(all(test, feature = "map-scene"))]
#[path = "map_grass_frame/placement_check.rs"]
mod placement_check;
#[cfg(all(test, feature = "map-scene"))]
#[path = "map_grass_frame/force.rs"]
mod force;
#[cfg(feature = "map-scene")]
#[path = "map_grass_frame/materials.rs"]
mod materials;

pub(crate) fn mixed_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| cfg!(feature = "map-scene") && std::env::var("D2R_GRASS_MIXED").map_or(true, |v| v != "0"))
}

/// `D2R_GRASS_TRACE=1` logs one `grass trace` line per frame with the frame
/// placement's inputs (clock row, wind, host window, ring copies, square, Clutter domain, CB digests).
pub fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_TRACE").is_ok_and(|v| v.trim() == "1"))
}
fn digest(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3))
}

fn bad(s: impl ToString) -> Error {
    Error::Invalid(format!("grass frame: {}", s.to_string()))
}

/// One grass square per frame (implies the B1 height pass). Default ON;
/// `D2R_GRASS_FRAME=0` = the per-window form.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parse_switch(std::env::var("D2R_GRASS_FRAME").ok().as_deref()))
}

/// The `D2R_GRASS_FRAME` value: unset or anything but "0" = frame mode.
pub fn parse_switch(v: Option<&str>) -> bool {
    v.map_or(true, |v| v.trim() != "0")
}

/// The ring anchor the frame ring uses. The windows store tile c at physical slot
/// (c - A) mod 18 (d2r_map game_ring, terrain_cache.rs), and [`FrameRing::update`] copies a
/// window's block at slot s into frame slot s, so the frame ring and CB10[3] must use the same A.
/// `D2R_GRASS_FRAME_ANCHOR=0` = the former unanchored form (A = 0 in the frame ring only, as in
/// client tree 9ebf6f92): with the window anchor ON the grass and Clutter then read the layer map of
/// cell c + (A mod 18). Diagnostic only; it reproduces the connected-client Camp carpet.
pub fn frame_anchor() -> [i32; 2] {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OFF.get_or_init(|| std::env::var("D2R_GRASS_FRAME_ANCHOR").is_ok_and(|v| v.trim() == "0")) {
        [0, 0]
    } else {
        d2r_map::generation::game_ring::ring_anchor()
    }
}

/// World units per ring cell (game .rdata 10.0f).
pub const CELL: f32 = 10.0;
/// Ring side in cells (game ring 18 x 18).
pub const RING: i32 = 18;

/// Square origin in cells for a player at `xz`. HYPOTHESIS (see the module docs): the game's
/// terrain ring origin is the player's cell - 9.
pub fn ring_origin(xz: [f32; 2]) -> [i32; 2] {
    xz.map(|v| (v / CELL).floor() as i32 - RING / 2)
}

/// The row-47 correction (STATIC): r = 4 * H * V.y * V; per axis 10 * trunc_i32(r / 10) (x and z).
pub fn row47_term(player_y: f32, v: [f32; 3]) -> [f32; 2] {
    let s = 4.0 * player_y * v[1];
    [s * v[0], s * v[2]].map(|r| CELL * ((r / CELL).trunc() as i32) as f32)
}

/// Bytes of one bank root.
const ROOT: usize = 1536;

/// Row 2 of the camera inverse view from the terrain bank: root 3 rows 9..12 hold the inverse view
/// (row 12 = the eye the 881 reference setters read). INFERRED from that layout.
pub fn bank_view_row2(bank: &[u8]) -> [f32; 3] {
    let at = 3 * ROOT + 11 * 16;
    std::array::from_fn(|i| f32::from_le_bytes(bank[at + 4 * i..at + 4 * i + 4].try_into().unwrap()))
}

/// The four grass CBs for the square at `origin` (cells) with the row-47 `term`: `template`'s
/// bytes (the shared layer table) with the per-window rows of bank_template's `constants_for(origin,
/// ring_resident = true)`, except CB10[47].zw = origin * 10 + term (the game's two f32 operations).
pub fn frame_constants(template: &[Vec<u8>; 4], origin: [i32; 2], term: [f32; 2]) -> Result<[Vec<u8>; 4]> {
    if template.iter().zip(pl::CB_BYTES).any(|(c, n)| c.len() != n as usize) {
        return Err(bad("grass CB extents"));
    }
    let mut c = template.clone();
    let put = |b: &mut Vec<u8>, row: usize, v: &[f32]| {
        for (i, x) in v.iter().enumerate() {
            let at = (row * 4 + i) * 4;
            b[at..at + 4].copy_from_slice(&x.to_le_bytes());
        }
    };
    let (ox, oz) = (origin[0] as f64 * 10.0, origin[1] as f64 * 10.0);
    let (cx, cz) = (ox + 90.0, oz + 90.0);
    // grassref GR1: the anchored ring origin (d2r_map game_ring), like the windows.
    let ph = d2r_map::generation::game_ring::ring_phase_with(origin, frame_anchor());
    let ring = [origin[0] - ph[0], origin[1] - ph[1]].map(|k| (k as f64 * 10.0) as f32);
    put(&mut c[0], 1, &[cx as f32, 20.0, cz as f32]);
    put(&mut c[0], 3, &[0.0, 0.0, ring[0], ring[1]]);
    put(&mut c[0], 47, &[0.0, 0.0, ox as f32 + term[0], oz as f32 + term[1]]);
    put(&mut c[1], 24, &[(-2.0 * cx / 180.0) as f32, (-2.0 * cz / 180.0) as f32, 0.5, 1.0]);
    put(&mut c[3], 3, &[0.0, 0.0, cx as f32, cz as f32]);
    Ok(c)
}

/// CB10[47].zw of grass CB10 bytes (the t41 square origin).
pub fn row47(cb10: &[u8]) -> [f32; 2] {
    let f = |at: usize| f32::from_le_bytes(cb10[at..at + 4].try_into().unwrap());
    [f(47 * 16 + 8), f(47 * 16 + 12)]
}

/// The frame's t35/t36: one ring texture pair with the windows' slot layout (cell c at slot
/// c mod 18), filled block by block from the bound windows' resident rings.
pub struct FrameRing {
    textures: [wgpu::Texture; 2],
    zero: wgpu::Texture,
    block: u32,
    /// Per slot (z * 18 + x): the cell and current source of its layer block.
    held: Mutex<Vec<Option<([i32; 2], wgpu::Texture, u8)>>>,
    transfer: std::sync::OnceLock<SelectorCopy>,
    invalidate: std::sync::atomic::AtomicBool,
    /// (blocks copied, zero blocks written) since start.
    pub counts: Mutex<[u64; 2]>,
}

/// Physical slots, shared by grass and clutter placement. A zero layer texel
/// alone still selects material zero, which can produce real instances.
#[derive(Default)]
struct PendingCells([u32; 12]);

impl PendingCells {
    fn mark(&mut self, slot: usize) {
        self.0[slot / 32] |= 1 << (slot % 32);
    }

    #[cfg(any(feature = "map-scene", test))]
    fn apply(&self, cb10: &mut [u8]) {
        for (dst, bits) in cb10[4 * 16..7 * 16].chunks_exact_mut(4).zip(self.0) {
            let existing = u32::from_le_bytes(dst[..].try_into().unwrap());
            dst.copy_from_slice(&(existing | bits).to_le_bytes());
        }
    }
}

impl FrameRing {
    /// `format`/`extent`: those of the windows' resident ring textures (extent a multiple of 18).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, extent: [u32; 2]) -> Result<Self> {
        if extent[0] != extent[1] || extent[0] % RING as u32 != 0 {
            return Err(bad(format!("ring extent {extent:?}")));
        }
        let block = extent[0] / RING as u32;
        let tex = |label, w, selectors| {
            let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC;
            if selectors && mixed_enabled() && SelectorCopy::supported(device, format) {
                usage |= wgpu::TextureUsages::STORAGE_BINDING;
            }
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w, height: w, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        };
        // New textures are zero-initialized: every slot starts as a zero block.
        Ok(Self {
            textures: [tex("grass frame ring t35", extent[0], false), tex("grass frame ring t36", extent[0], true)],
            zero: tex("grass frame zero block", block, false),
            block,
            held: Mutex::new(vec![None; (RING * RING) as usize]),
            transfer: Default::default(),
            invalidate: Default::default(),
            counts: Mutex::new([0; 2]),
        })
    }
    pub fn textures(&self) -> &[wgpu::Texture; 2] {
        &self.textures
    }
    /// Device bytes of the two ring textures.
    pub fn resident_bytes(&self) -> u64 {
        let t = &self.textures[0];
        u64::from(t.width()) * u64::from(t.height()) * u64::from(t.format().block_copy_size(None).unwrap_or(4)) * 2
    }
    /// The cell slot `s` holds for the square at `origin`: the c in [origin, origin + 18) with
    /// c = s (mod 18), per axis.
    pub fn cell(origin: [i32; 2], slot: [i32; 2]) -> [i32; 2] {
        Self::cell_with(origin, slot, frame_anchor())
    }
    /// [`Self::cell`] for ring anchor `a` (grassref GR1): the c in [origin, origin + 18)
    /// with c - a = s (mod 18), the slot the windows store c at.
    pub fn cell_with(origin: [i32; 2], slot: [i32; 2], a: [i32; 2]) -> [i32; 2] {
        [origin[0] + (slot[0] + a[0] - origin[0]).rem_euclid(RING), origin[1] + (slot[1] + a[1] - origin[1]).rem_euclid(RING)]
    }
    /// Fills the slots for the square at `origin`; `source(c)` gives a bound window ring pair that
    /// holds cell c. Returns (blocks copied now, cells without a source).
    pub fn update(&self, encoder: &mut wgpu::CommandEncoder, origin: [i32; 2], mut source: impl FnMut([i32; 2]) -> Option<[wgpu::Texture; 2]>) -> Result<[u32; 2]> {
        self.update_slots(None, encoder, origin, |c, _| source(c).map(|textures| (textures, 0))).map(|(counts, _)| counts)
    }

    fn update_slots(&self, device: Option<&wgpu::Device>, encoder: &mut wgpu::CommandEncoder, origin: [i32; 2], mut source: impl FnMut([i32; 2], usize) -> Option<([wgpu::Texture; 2], u8)>) -> Result<([u32; 2], PendingCells)> {
        let mut pending = PendingCells::default();
        let mut held = self.held.lock().map_err(|_| bad("ring poisoned"))?;
        let reset = self.invalidate.swap(false, std::sync::atomic::Ordering::Relaxed);
        let mut transfers: Vec<(wgpu::Texture, Vec<(u32, u32, u8)>)> = Vec::new();
        let (mut copied, mut missing, mut zeroed) = (0u32, 0u32, 0u32);
        let b = self.block;
        let extent = wgpu::Extent3d { width: b, height: b, depth_or_array_layers: 1 };
        for sz in 0..RING {
            for sx in 0..RING {
                let c = Self::cell(origin, [sx, sz]);
                let slot = (sz * RING + sx) as usize;
                let (x, y) = (sx as u32 * b, sz as u32 * b);
                let src = source(c, slot).filter(|(s, _)| s.iter().zip(&self.textures).all(|(a, d)| a.format() == d.format() && a.width() == d.width() && a.height() == d.height()));
                match src {
                    Some((s, selector)) => {
                        let same = held[slot].as_ref().filter(|(cell, layer, _)| *cell == c && *layer == s[1]);
                        if !same.is_some_and(|(_, _, last)| *last == selector) {
                            if same.is_none() {
                                encoder.copy_texture_to_texture(at(&s[0], x, y), at(&self.textures[0], x, y), extent);
                            }
                            if selector == 0 {
                                encoder.copy_texture_to_texture(at(&s[1], x, y), at(&self.textures[1], x, y), extent);
                            } else {
                                let i = transfers.iter().position(|(t, _)| *t == s[1]).unwrap_or_else(|| {
                                    transfers.push((s[1].clone(), Vec::new()));
                                    transfers.len() - 1
                                });
                                transfers[i].1.push((sx as u32, sz as u32, selector));
                            }
                            held[slot] = Some((c, s[1].clone(), selector));
                            copied += 1;
                        }
                    }
                    None => {
                        missing += 1;
                        pending.mark(slot);
                        if reset || held[slot].is_some() {
                            for d in &self.textures {
                                encoder.copy_texture_to_texture(at(&self.zero, 0, 0), at(d, x, y), extent);
                            }
                            held[slot] = None;
                            zeroed += 1;
                        }
                    }
                }
            }
        }
        for (src, blocks) in transfers {
            let device = device.expect("nonzero material slots require the transfer device");
            let copy = self.transfer.get_or_init(|| SelectorCopy::new(device));
            if let Err(e) = copy.record(device, encoder, &src, &self.textures[1], &blocks) {
                held.fill(None);
                self.invalidate.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(e);
            }
        }
        if let Ok(mut n) = self.counts.lock() {
            n[0] += u64::from(copied);
            n[1] += u64::from(zeroed);
        }
        Ok(([copied, missing], pending))
    }
}

fn at(t: &wgpu::Texture, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo { texture: t, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All }
}

/// A bound grass window as the frame sees it.
pub struct FrameWindow {
    /// Only mixed windows need a per-cell terrain material lookup.
    #[cfg(feature = "map-scene")]
    pub(super) tile_biomes: super::GrassOwners,
    #[cfg(feature = "map-scene")]
    pub(super) secondary: Option<super::secondary::Material>,
    #[cfg(feature = "map-scene")]
    pub(super) pending: Option<Box<super::secondary::Pending>>,
    pub(super) town_density: Option<super::town_grass_density::TownDensity>,
    /// Window origin in cells (CB10[47].zw / 10 of its packet constants).
    pub cells: [i32; 2],
    /// Its resident ring textures (t35, t36).
    pub ring: [wgpu::Texture; 2],
    /// Its grass atlas and lighting base views (the draw set when it holds the player's cell).
    pub atlas: wgpu::Texture,
    pub base: Vec<(u32, wgpu::TextureView)>,
    /// Authored CB11 grass layer table for this window's biome (replaces the initial window template on biome switch).
    pub grass_cb11: Arc<[u8]>,
    #[cfg(feature = "map-scene")]
    pub biome: String,
    #[cfg(feature = "map-scene")]
    pub clutter: Option<Arc<crate::map_clutter_draw::ClutterDomain>>,
}
impl FrameWindow {
    #[cfg(feature = "map-scene")]
    fn owns_atlas(&self, atlas: &wgpu::Texture) -> bool {
        &self.atlas == atlas || self.secondary.as_ref().is_some_and(|m| &m.atlas == atlas)
    }

    fn holds(&self, c: [i32; 2]) -> bool {
        (0..2).all(|i| c[i] >= self.cells[i] && c[i] < self.cells[i] + RING)
    }
}

/// Prefer the window that supplies the centre cell. While it streams in, keep
/// drawing the nearest part of the ring that still has terrain. Break ties by
/// the same key order as the texture copy, independent of bind order.
fn ring_host<'a>(origin: [i32; 2], windows: impl Iterator<Item = (&'a str, [i32; 2])>) -> Option<&'a str> {
    windows.filter_map(|(key, cells)| {
        let mut distance = 0;
        for axis in 0..2 {
            let start = i64::from(cells[axis]) - i64::from(origin[axis]);
            let end = start + i64::from(RING);
            if start >= i64::from(RING) || end <= 0 {
                return None;
            }
            let centre = i64::from(RING / 2);
            let delta = centre - centre.clamp(start, end - 1);
            distance += delta * delta;
        }
        Some((distance, key))
    }).min().map(|(_, key)| key)
}

/// The frame's grass state: one placement, the frame ring, one draw set.
pub struct FrameGrass {
    #[cfg(all(test, feature = "map-scene"))]
    lit_probe: Mutex<placement_check::LitProbe>,
    placement: pl::WindowPlacement,
    template: [Vec<u8>; 4],
    wind: [f32; 8],
    ring: FrameRing,
    #[cfg(feature = "map-scene")]
    materials: Mutex<materials::Materials>,
    #[cfg(feature = "map-scene")]
    pub(super) donor_changed: std::sync::atomic::AtomicBool,
    windows: Mutex<HashMap<String, FrameWindow>>,
    host: Mutex<Option<(String, gd::WindowGrass)>>,
    square: Mutex<Option<h::HeightSquare>>,
    probe: Arc<h::StripProbe>,
    status: Mutex<String>,
    /// The Clutter placement over the frame square (None: clutter off or withheld).
    #[cfg(feature = "map-scene")]
    clutter: Mutex<Option<(Arc<crate::map_clutter_draw::ClutterDomain>, Option<crate::map_clutter_draw::ClutterWindowState>)>>,
    /// The key of the window whose draw set the last frame used.
    host_key: Mutex<Option<String>>,
}

/// A prepared frame-host binding. Holding the host lock keeps the draw that built it
/// current until the token is installed or dropped at the resize boundary.
pub struct PreparedFrameGrassBinding<'a> {
    host: std::sync::MutexGuard<'a, Option<(String, gd::WindowGrass)>>,
    binding: gd::PreparedGrassBinding,
}

impl PreparedFrameGrassBinding<'_> {
    pub fn install(mut self) {
        let (_, draw) = self.host.as_mut().expect("prepared grass host remains locked");
        draw.install_binding(self.binding);
    }
}

impl FrameGrass {
    #[cfg(all(test, feature = "map-scene"))]
    pub(crate) fn mixed_ring_ready(&self) -> bool {
        self.materials.lock().unwrap().combined.is_some()
    }

    #[cfg(all(test, feature = "map-scene"))]
    pub(crate) fn complete_ring(&self) -> bool {
        self.ring.held.lock().unwrap().iter().all(Option::is_some)
    }

    /// Attribute resident layer blocks to the source texture actually copied into the ring.
    #[cfg(all(test, feature = "map-scene"))]
    pub(crate) fn biome_coverage(&self) -> (Option<String>, std::collections::BTreeMap<String, usize>) {
        let windows = self.windows.lock().unwrap();
        let held = self.ring.held.lock().unwrap();
        let host = self.host_key.lock().unwrap().as_ref().and_then(|k| windows.get(k)).map(|w| w.biome.clone());
        let mut counts = std::collections::BTreeMap::new();
        for (cell, source, _) in held.iter().flatten() {
            if let Some(window) = windows.values().find(|w| w.holds(*cell) && w.ring[1] == *source) {
                *counts.entry(window.biome.clone()).or_default() += 1;
            }
        }
        (host, counts)
    }

    /// Prepare the active host's lighting group within the caller's wgpu error scopes.
    pub fn prepare_host_binding(
        &self,
        device: &wgpu::Device,
        d: &super::GrassDomain,
        targets: &gd::GrassTargets,
    ) -> Result<Option<PreparedFrameGrassBinding<'_>>> {
        let host = self.host.lock().map_err(|_| bad("host poisoned"))?;
        let Some((_, draw)) = host.as_ref() else {
            return Ok(None);
        };
        let Some(binding) = draw.prepare_binding(device, &d.draw, targets) else {
            return Ok(None);
        };
        Ok(Some(PreparedFrameGrassBinding { host, binding }))
    }

    /// From the first bound window: its inputs (ring- and height-resident) give the template CBs and
    /// the domain; `ring` its resident ring textures (format and extent of the frame ring).
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, d: &super::GrassDomain, inputs: &pl::PlacementInputs, wind: [f32; 8], ring: &[wgpu::Texture; 2]) -> Result<Self> {
        let hp = d.height.as_ref().ok_or_else(|| bad("frame mode needs the B1 height pass"))?;
        let resident = |s: u32| inputs.textures.iter().any(|t| t.slot == s && t.texels.is_empty());
        if !(resident(35) && resident(36)) {
            return Err(bad("frame mode needs the ring-resident grass inputs (D2R_GRASS_RING_RESIDENT=0 is not supported)"));
        }
        let _ = queue;
        let template = inputs.constants.clone().map(|c| c.to_vec());
        let placement = pl::WindowPlacement::new_pooled(device, &d.placement, inputs, &template, &d.grass_pool).map_err(bad)?;
        let frame_ring = FrameRing::new(device, ring[0].format(), [ring[0].width(), ring[0].height()])?;
        placement.bind_ring(device, &d.placement, &frame_ring.textures[0], &frame_ring.textures[1]).map_err(bad)?;
        let probe = h::StripProbe::new(device, hp, "frame", &placement.records, &placement.counter, placement.plan.capacity);
        Ok(Self {
            placement,
            template,
            wind,
            ring: frame_ring,
            #[cfg(feature = "map-scene")]
            materials: Default::default(),
            #[cfg(feature = "map-scene")]
            donor_changed: Default::default(),
            windows: Mutex::default(),
            host: Mutex::default(),
            square: Mutex::default(),
            probe,
            #[cfg(all(test, feature = "map-scene"))]
            lit_probe: Mutex::default(),
            status: Mutex::new("grass frame waiting for the first frame".into()),
            #[cfg(feature = "map-scene")]
            clutter: Default::default(),
            host_key: Mutex::default(),
        })
    }
    pub fn register(&self, key: &str, w: FrameWindow) {
        if let Ok(mut m) = self.windows.lock() {
            #[cfg(feature = "map-scene")]
            if w.pending.is_some() {
                self.donor_changed.store(true, std::sync::atomic::Ordering::Release);
            }
            let replaced = m.insert(key.to_string(), w);
            #[cfg(feature = "map-scene")]
            if mixed_enabled() {
                let mut state = self.materials.lock().unwrap();
                state.origin = None;
                if let Some(old) = &replaced
                    && state.atlases.iter().any(|(_, t)| old.owns_atlas(t) && !m.values().any(|w| w.owns_atlas(t))) {
                    *state = Default::default();
                }
            }
            if replaced.is_some() {
                *self.host.lock().unwrap() = None;
            }
        }
    }
    /// The window left: its ring is no longer a copy source and its draw set is dropped.
    pub fn unregister(&self, key: &str) {
        drop(self.remove_window(key));
    }
    pub(super) fn remove_window(&self, key: &str) -> Option<FrameWindow> {
        #[cfg(feature = "map-scene")]
        let mut retired = false;
        // Hold both leases until all dependent bindings have been invalidated.
        #[allow(unused_mut)]
        let mut old;
        if let Ok(mut m) = self.windows.lock() {
            old = m.remove(key);
            // Cancel demand now, even when GPU retirement of this window is deferred.
            #[cfg(feature = "map-scene")]
            if let Some(window) = old.as_mut() {
                window.pending = None;
            }
            #[cfg(feature = "map-scene")]
            if let Some(old) = old.as_ref().filter(|_| mixed_enabled()) {
                let mut materials = self.materials.lock().unwrap();
                materials.origin = None;
                if materials.atlases.iter().any(|(_, t)| old.owns_atlas(t) && !m.values().any(|w| w.owns_atlas(t))) {
                    *materials = Default::default();
                    retired = true;
                }
            }
        } else {
            return None;
        }
        #[cfg(not(feature = "map-scene"))]
        let retired = false;
        if let Ok(mut host) = self.host.lock() {
            if retired || host.as_ref().is_some_and(|(k, _)| k == key) {
                *host = None;
            }
        }
        old
    }
    /// Device bytes the frame adds (ring pair; the records are the shared buffer).
    pub fn resident_bytes(&self) -> u64 {
        self.ring.resident_bytes()
    }
    pub fn status(&self) -> String {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
    /// Use the same resident window for both the lighting bank and the draw set.
    pub fn host_for(&self, player: [f32; 3]) -> Option<String> {
        let origin = ring_origin([player[0], player[2]]);
        let windows = self.windows.lock().ok()?;
        ring_host(origin, windows.iter().map(|(k, w)| (k.as_str(), w.cells))).map(str::to_owned)
    }
    #[cfg(feature = "map-scene")]
    pub(crate) fn prepare_clutter_blend(&self, encoder: &mut wgpu::CommandEncoder, donor: Option<&crate::map_foliage_stream::FoliageWindow>) -> Result<()> {
        if let Some(c) = self.materials.lock().map_err(|_| bad("materials poisoned"))?.combined.as_ref() {
            c.prepare_foliage_blend(encoder, donor.map(|w| &w.gpu));
        }
        Ok(())
    }

    /// The key of the window whose draw set the last frame used.
    pub fn host_key(&self) -> Option<String> {
        self.host_key.lock().ok().and_then(|k| k.clone())
    }
    /// Read only in the selected frame-bench encoder, after record and before reuse.
    #[cfg(feature = "map-viewer")]
    pub(crate) fn bench_placement(&self) -> &pl::WindowPlacement {
        &self.placement
    }
    /// The frame square's Clutter draws into the open Foliage OIT pass, with the region
    /// Foliage window `foliage` (the host window's: its draw-0 resources). 0 without Clutter.
    #[cfg(feature = "map-scene")]
    pub fn record_clutter(&self, _d: &super::GrassDomain, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, foliage: &crate::map_foliage_stream::FoliageWindow, shared: &crate::map_foliage_stream::FoliageShared) -> Result<usize> {
        if crate::grass_probe::on("noclutter") {
            return Ok(0); // 1208 probe (diagnostics, OFF by default)
        }
        #[cfg(feature = "map-scene")]
        if let Some(c) = self.materials.lock().map_err(|_| bad("materials poisoned"))?.combined.as_ref() {
            return c.record_draw(device, pass, &foliage.gpu, &shared.zero, &shared.samplers);
        }
        match self.clutter.lock().map_err(|_| bad("clutter poisoned"))?.as_ref() {
            Some((c, Some(w))) => c.record_draw(device, pass, w, &foliage.gpu, &shared.zero, &shared.samplers),
            _ => Ok(0),
        }
    }
    /// The Clutter draws of one extra original pass (`PREPASS` key 4 /
    /// `OPAQUE` key 1) into an open pass over the HDR + normal targets and the scene depth.
    pub fn record_clutter_extra(&self, _d: &super::GrassDomain, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, foliage: &crate::map_foliage_stream::FoliageWindow, shared: &crate::map_foliage_stream::FoliageShared, which: usize) -> Result<usize> {
        if crate::grass_probe::on("noclutter") {
            return Ok(0); // 1208 probe (diagnostics, OFF by default)
        }
        #[cfg(feature = "map-scene")]
        if let Some(c) = self.materials.lock().map_err(|_| bad("materials poisoned"))?.combined.as_ref() {
            return c.record_extra(device, pass, &foliage.gpu, &shared.zero, &shared.samplers, which);
        }
        match self.clutter.lock().map_err(|_| bad("clutter poisoned"))?.as_ref() {
            Some((c, Some(w))) => c.record_extra(device, pass, w, &foliage.gpu, &shared.zero, &shared.samplers, which),
            _ => Ok(0),
        }
    }
    #[cfg(feature = "map-scene")]
    pub fn record_terrain_clutter(&self, d: &super::GrassDomain, pass: &mut wgpu::RenderPass<'_>, frame: &crate::map_clutter_draw::ClutterTerrainFrame<'_>, which: usize) -> Result<usize> {
        if crate::grass_probe::on("noclutter") {
            return Ok(0); // 1208 probe (diagnostics, OFF by default)
        }
        if let Some(c) = self.materials.lock().map_err(|_| bad("materials poisoned"))?.combined.as_ref() {
            return c.record_terrain_extra(&d.grass_clutter, pass, frame, which);
        }
        match self.clutter.lock().map_err(|_| bad("clutter poisoned"))?.as_ref() {
            Some((domain, Some(window))) => domain.record_terrain_extra(&d.grass_clutter, pass, window, frame, which),
            _ => Ok(0),
        }
    }
    /// Device bytes of the frame's own Clutter buffers.
    #[cfg(feature = "map-scene")]
    pub fn clutter_bytes(&self) -> u64 {
        if let Some(c) = self.materials.lock().unwrap().combined.as_ref() {
            return c.bytes();
        }
        self.clutter.lock().ok().and_then(|s| s.as_ref().and_then(|(_, w)| w.as_ref().map(|w| w.place.bytes()))).unwrap_or(0)
    }
    /// One frame: frame ring, constants, height pass, placement, strip probe, draw set.
    /// `player`: world position of the player (selected unit); `bank`: a bound window's current
    /// whole terrain bank (identity world, the frame camera in root 3). `receiver`: the frame's
    /// shadow receiver rows, patched into the draw's bank when the draw binds the shared shadow array
    /// (as [`super::GrassWindow::record_receiving`]).
    #[allow(clippy::too_many_arguments)]
    pub fn record(&self, d: &super::GrassDomain, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, player: [f32; 3], bank: &[u8], receiver: Option<&crate::map_shadows::ReceiverRows>, seconds: f32, hdr: &wgpu::TextureView, depth: &wgpu::TextureView, ts: Option<(&wgpu::QuerySet, u32)>) -> Result<()> {
        let hp = d.height.as_ref().ok_or_else(|| bad("frame mode needs the B1 height pass"))?;
        if bank.len() != 28 * ROOT {
            return Err(bad("whole28 terrain bank"));
        }
        let origin = ring_origin([player[0], player[2]]);
        let term = row47_term(player[1], bank_view_row2(bank));
        #[cfg(feature = "map-scene")]
        let mut clutter_sources = std::collections::BTreeMap::new();
        #[cfg(feature = "map-scene")]
        let mut host_clutter = None;
        let mut selectors = [0u8; 324];
        let mut rebuild = false;
        #[cfg(feature = "map-scene")]
        let mut rows: [Option<Arc<[u8]>>; 4] = Default::default();
        let (copied, missing, host_key, host_cb11, town_density, _pending) = {
            let mut all_town = true;
            #[allow(unused_mut)]
            let mut windows = self.windows.lock().map_err(|_| bad("windows poisoned"))?;
            let host_key = ring_host(origin, windows.iter().map(|(k, w)| (k.as_str(), w.cells))).map(str::to_owned);
            let mut atlases: Vec<(u32, wgpu::Texture)> = Vec::new();
            #[cfg(feature = "map-scene")]
            if mixed_enabled() && !matches!(gd::lit_mode(), gd::LitMode::Replay) {
                let mut state = self.materials.lock().map_err(|_| bad("materials poisoned"))?;
                if self.donor_changed.load(std::sync::atomic::Ordering::Relaxed)
                    && self.donor_changed.swap(false, std::sync::atomic::Ordering::AcqRel) {
                    for window in windows.values_mut() {
                        if window.secondary.is_none()
                            && let Some(material) = window.pending.as_deref().and_then(super::secondary::Pending::ready)
                        {
                            window.secondary = Some(material);
                            state.origin = None;
                        }
                    }
                }
                if state.origin != Some(origin) {
                    let plan = host_key.as_ref()
                        .filter(|key| materials::crossing_material(&windows[*key].biome) && windows[*key].tile_biomes.verified(&windows[*key].biome))
                        .and_then(|k| materials::Plan::resolve(origin, &windows, &self.ring.textures[1], &state.slots, windows[k].biome == super::secondary::SIEGE));
                    state.cached = None;
                    if let Some(plan) = plan {
                        let domains = plan.domains();
                        if !state.combined.as_ref().is_some_and(|c| c.matches(&domains)) {
                            state.combined = crate::map_clutter_draw::CombinedClutter::bind(device, &d.placement, &self.placement, &domains)
                                .unwrap_or_else(|e| { if trace() { eprintln!("grass mixed frame unavailable: {e}"); } None });
                        }
                        if state.combined.is_some() {
                            rebuild = !plan.same_atlases(&state);
                            let mut cached = Box::new(materials::Cached { selectors: plan.selectors, rows: Default::default() });
                            for (slot, w) in &plan.materials {
                                cached.rows[*slot as usize] = Some(w.grass_cb11.clone());
                            }
                            state.cached = Some(cached);
                            if rebuild {
                                state.atlases = plan.materials.iter().map(|(i, w)| (u32::from(*i), w.atlas.clone())).collect();
                                state.slots = plan.slots;
                            }
                        }
                    }
                    if state.cached.is_none() && !state.atlases.is_empty() {
                        *state = Default::default();
                        rebuild = true;
                    }
                    state.origin = Some(origin);
                }
                if let Some(cached) = &state.cached {
                    selectors = cached.selectors;
                    rows.clone_from(&cached.rows);
                    if rebuild || self.host.lock().map_err(|_| bad("host poisoned"))?.as_ref().map(|(key, _)| key) != host_key.as_ref() {
                        atlases.clone_from(&state.atlases);
                    }
                }
            }
            let ([copied, missing], pending) = self.ring.update_slots(Some(device), encoder, origin, |c, index| {
                let (_, window) = windows.iter().filter(|(_, w)| w.holds(c)).min_by_key(|(key, _)| *key)?;
                all_town &= window.town_density.is_some();
                #[cfg(feature = "map-scene")]
                if !clutter_sources.contains_key(&window.biome) {
                    clutter_sources.insert(window.biome.clone(), window.clutter.clone());
                }
                Some((window.ring.clone(), selectors[index]))
            })?;
            #[cfg(feature = "map-scene")]
            {
                host_clutter = host_key.as_ref().and_then(|k| windows[k].clutter.clone());
            }
            let mut host = self.host.lock().map_err(|_| bad("host poisoned"))?;
            match &host_key {
                Some(k) if rebuild || host.as_ref().map(|(hk, _)| hk) != Some(k) => {
                    let w = &windows[k];
                    // The receiving draw set of the windows.
                    let draw = if atlases.is_empty() {
                        gd::WindowGrass::new_receiving(device, &d.draw, &self.placement, &w.atlas, &w.base, &d.targets(), d.shadow.as_ref())
                    } else {
                        let slots: Vec<_> = atlases.iter().map(|(slot, texture)| (*slot, texture)).collect();
                        gd::WindowGrass::new_receiving_slots(device, &d.draw, &self.placement, &slots, &w.base, &d.targets(), d.shadow.as_ref())
                    }.map_err(bad)?;
                    *host = Some((k.clone(), draw));
                }
                None => *host = None,
                _ => {}
            }
            // After a live DLSS SR switch the host draw takes the new targets.
            if let Some((_, w)) = host.as_mut() {
                w.rebind_targets(device, &d.draw, &d.targets()).map_err(bad)?;
            }
            if let Ok(mut hk) = self.host_key.lock() {
                hk.clone_from(&host_key);
            }
            let host_cb11 = host_key.as_ref().map(|k| windows[k].grass_cb11.clone());
            let host_rows = host_key.as_ref().and_then(|k| windows[k].town_density.as_ref());
            let rows = super::town_grass_density::frame_rows(all_town, host_rows);
            (copied, missing, host_key, host_cb11, rows, pending)
        };
        let fw = |at: usize| f32::from_le_bytes(bank[at..at + 4].try_into().unwrap());
        let r3 = 3 * ROOT;
        let mut cbs = frame_constants(&self.template, origin, term)?;
        if let Some(cb11) = host_cb11.as_deref() {
            apply_host_cb11(&mut cbs[2], cb11);
        }
        if let Some(rows) = town_density {
            rows.write(&mut cbs[2])?;
        }
        #[cfg(feature = "map-scene")]
        let active = self.materials.lock().map_err(|_| bad("materials poisoned"))?;
        #[cfg(feature = "map-scene")]
        let mut clutter = self.clutter.lock().map_err(|_| bad("clutter poisoned"))?;
        #[cfg(feature = "map-scene")]
        if let Some(combined) = &active.combined {
            *clutter = None;
            d2r_map::grass::biomes::pack_cb11(&mut cbs[2], rows.iter().enumerate()
                .filter_map(|(i, r)| r.as_deref().map(|b| (i as u8, b)))).map_err(|e| bad(e.to_string()))?;
            combined.write(&mut cbs[2])?;
            #[cfg(test)]
            let _pending = if self.lit_probe.lock().unwrap().mask_all {
                let mut all = PendingCells::default();
                for slot in 0..(RING * RING) as usize { all.mark(slot); }
                all
            } else { _pending };
            _pending.apply(&mut cbs[0]);
            if trace() { eprintln!("grass mixed selectors {:?}", active.slots); }
        } else {
            // Frigid Highlands grass/clutter popping across biome seam:
            // when the 200-HD ring overlaps windows from >1 biome, selecting `None` wiped out ALL tall
            // grass/clutter across the entire screen and popped it back in a few steps later. Keep the
            // player's host window clutter domain (falling back to the first resident domain if host has
            // none) so clutter never vanishes at biome boundaries. Off: `D2R_CLUTTER_MIXED_HOST=0`.
            let mixed_host = std::env::var_os("D2R_CLUTTER_MIXED_HOST").is_none_or(|v| v != "0");
            if clutter_sources.len() > 1 && !mixed_host && crate::map_clutter::enabled() {
                static NOTE: std::sync::Once = std::sync::Once::new();
                NOTE.call_once(|| println!("clutter mixed frame ring WITHHELD (biome slot remapping UNRESOLVED): {:?}", clutter_sources.keys().collect::<Vec<_>>()));
            }
            let selected = if clutter_sources.len() == 1 {
                clutter_sources.into_values().next().flatten()
            } else if mixed_host {
                host_clutter.or_else(|| clutter_sources.into_values().flatten().next())
            } else {
                None
            };
            match selected {
                Some(domain) => {
                    crate::map_clutter::patch_constants(&domain.table, &mut cbs[2])?;
                    crate::grass_probe::mask_clutter_layers(&mut cbs[2]); // 1208 probe (OFF by default)
                    if !clutter.as_ref().is_some_and(|(c, _)| Arc::ptr_eq(c, &domain)) {
                        let window = domain.bind_window(device, &d.placement, &self.placement)?;
                        *clutter = Some((domain, window));
                    }
                }
                None => *clutter = None,
            }
        }
        let live_wind = live_wind_from_bank(bank, self.wind);
        pl::apply_reference_setters(
            &mut cbs,
            &pl::ReferenceSetters { world_view_projection: std::array::from_fn(|i| fw(r3 + 336 + 4 * i)), eye_object: [fw(r3 + 144 + 48), fw(r3 + 144 + 52), fw(r3 + 144 + 56)], wind: Some((live_wind, seconds)) },
        )
        .map_err(bad)?;
        // grassref hook: placement in the game's world frame (grass_frame.rs).
        let fd = super::grass_frame::offset();
        if let Some(d) = fd {
            super::grass_frame::shift_constants(&mut cbs, d);
        }
        self.placement.write_constants(queue, &cbs).map_err(bad)?;
        let shifted = self.placement.shift_positions(queue, fd.unwrap_or_default());
        let sq = super::grass_frame::our_square(row47(&cbs[0]), fd);
        if trace() {
            let fl = |at: usize| f32::from_le_bytes(cbs[0][at..at + 4].try_into().unwrap());
            #[cfg(feature = "map-scene")]
            let cl = clutter.as_ref().map(|(c, w)| (Arc::as_ptr(c) as usize, w.is_some()));
            #[cfg(not(feature = "map-scene"))]
            let cl: Option<(usize, bool)> = None;
            let dg: Vec<String> = cbs.iter().map(|c| format!("{:016x}", digest(c))).collect();
            eprintln!(
                "grass trace s {seconds:.4} cb10.2w {:.4} wind55 [{:.3} {:.3} {:.3} {:.3}] wind57 [{:.3} {:.3} {:.3} {:.3}] host {host_key:?} origin {origin:?} square {sq:?} ring copied {copied} missing {missing} clutter {cl:?} fd {} height_draws {} cb {dg:?}",
                fl(44), fl(55 * 16), fl(55 * 16 + 4), fl(55 * 16 + 8), fl(55 * 16 + 12), fl(57 * 16), fl(57 * 16 + 4), fl(57 * 16 + 8), fl(57 * 16 + 12), fd.is_some(), hp.overlapping(sq).len()
            );
        }
        crate::frame_gpu::begin(encoder, crate::frame_gpu::Pass::GrassPlace);
        {
            let mut square = self.square.lock().map_err(|_| bad("square poisoned"))?;
            if square.as_ref().map(|s| s.origin) != Some(sq) {
                *square = Some(h::HeightSquare::new(device, hp, bank, sq)?);
            }
            hp.record(encoder, square.as_ref().unwrap(), &hp.overlapping(sq));
        }
        self.placement.record_timed(&d.placement, encoder, ts.map(|(q, b)| wgpu::ComputePassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(b), end_of_pass_write_index: Some(b + 1) }));
        if let Some(d) = fd.filter(|_| !shifted) {
            super::grass_frame::shared(device).record_grass(device, queue, encoder, &self.placement.records, &self.placement.counter, self.placement.plan.capacity, d);
        }
        // The Clutter placement over the same square, constants and t41 (grass_clutter order).
        #[cfg(feature = "map-scene")]
        if let Some(combined) = &active.combined {
            combined.set_frame_rows(queue, &cbs[0], fd, &selectors)?;
            combined.record_place(device, queue, encoder, fd);
        } else if let Some((c, Some(w))) = clutter.as_ref() {
            c.set_frame_rows(queue, w, &cbs[0], fd); // g8 (D2R_CLUTTER_TBLEND, off by default)
            let shifted = w.place.shift_positions(queue, fd.unwrap_or_default());
            c.record_place(encoder, w);
            if let Some(d) = fd.filter(|_| !shifted) {
                super::grass_frame::shared(device).record_clutter(device, queue, encoder, &w.place.records, &w.place.counter, d);
            }
        }
        #[cfg(feature = "map-scene")]
        drop((active, clutter));
        self.probe.record(hp, encoder);
        crate::frame_gpu::end(encoder, crate::frame_gpu::Pass::GrassPlace);
        // 1208 probe (diagnostics, OFF by default): `nograss` skips the blade draw.
        if let Some((_, draw)) = self.host.lock().map_err(|_| bad("host poisoned"))?.as_ref().filter(|_| !crate::grass_probe::on("nograss")) {
            let patched;
            let bank = match receiver.filter(|_| draw.receives_shadow()) {
                Some(r) => {
                    let mut b = bank.to_vec();
                    r.patch_terrain_bank(&mut b).map_err(|e| bad(e.to_string()))?;
                    patched = b;
                    &patched[..]
                }
                None => bank,
            };
            draw.write_bank(queue, bank).map_err(bad)?;
            crate::frame_gpu::begin(encoder, crate::frame_gpu::Pass::GrassDraw);
            #[cfg(all(test, feature = "map-scene"))]
            let lit = self.lit_probe.lock().unwrap().begin(device, encoder, hdr.texture());
            // The lighting program once over the screen (D2R_GRASS_LIT), else the blade replay.
            if !draw.record_full(&d.draw, &self.placement, device, queue, encoder, hdr, depth, &d.targets()) {
                draw.record(&d.draw, &self.placement, encoder, hdr, depth, &d.targets(), ts.map(|(q, b)| (q, b + 2)));
            }
            #[cfg(all(test, feature = "map-scene"))]
            if let Some(pair) = lit {
                pair.copy(encoder, hdr.texture(), 1);
                self.lit_probe.lock().unwrap().pair = Some(pair);
            }
            crate::frame_gpu::end(encoder, crate::frame_gpu::Pass::GrassDraw);
        }
        let [total, zeroed] = self.ring.counts.lock().map(|n| *n).unwrap_or_default();
        let probe = self.probe.last().map(|[b, n]| format!("{b} of {n} below -100")).unwrap_or_else(|| "probe pending".into());
        if let Ok(mut s) = self.status.lock() {
            *s = format!(
                "grass frame origin {},{} term {},{} host {} ring copies {copied} (total {total}, zero {zeroed}) missing {missing} windows {} records {probe}",
                origin[0],
                origin[1],
                term[0],
                term[1],
                host_key.as_deref().unwrap_or("none"),
                self.windows.lock().map(|m| m.len()).unwrap_or(0)
            );
        }
        Ok(())
    }
}

/// Replace the frame's grass layer table (CB11) with the active host window's authored biome table.
pub(super) fn apply_host_cb11(dst: &mut [u8], host_cb11: &[u8]) {
    if dst.len() == host_cb11.len() {
        dst.copy_from_slice(host_cb11);
    }
}

/// Combine the live blended `CB10[55]` wind row from `bank` with `fallback[4..8]` (`CB10[57]`),
/// keeping `fallback` when `bank` carries no valid wind vector.
pub(super) fn live_wind_from_bank(bank: &[u8], fallback: [f32; 8]) -> [f32; 8] {
    let at = 10 * ROOT + 55 * 16;
    if bank.len() < at + 16 {
        return fallback;
    }
    let mut out = fallback;
    for i in 0..4 {
        let v = f32::from_le_bytes(bank[at + i * 4..at + i * 4 + 4].try_into().unwrap());
        if !v.is_finite() {
            return fallback;
        }
        out[i] = v;
    }
    if out[0] == 0.0 && out[1] == 0.0 && out[2] == 0.0 {
        return fallback;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_physical_cells_preserve_authored_rows_and_clear_on_rebuild() {
        let mut template = [0x55; 128];
        template[64..112].fill(0);
        template[111] = 0x80;
        for i in 0..(RING * RING) as usize {
            let mut mask = PendingCells::default();
            mask.mark(i);
            let mut cb = template;
            mask.apply(&mut cb);
            let mut expected = template;
            expected[64 + i / 8] |= 1 << (i % 8);
            assert_eq!(cb, expected);
            let mut next = template;
            PendingCells::default().apply(&mut next);
            assert_eq!(next, template);
        }
    }

    #[test]
    fn frame_mode_is_the_default() {
        // Unset = frame mode; only "0" returns to the per-window form.
        assert!(parse_switch(None));
        assert!(parse_switch(Some("1")));
        assert!(parse_switch(Some("")));
        assert!(!parse_switch(Some("0")));
        assert!(!parse_switch(Some(" 0 ")));
    }

    #[test]
    fn ring_host_keeps_resident_grass_during_a_centre_miss() {
        let origin = [295, 139];
        let town = ("town", [305, 139]); // eight columns on the ring, 144 blocks
        let far = ("far", [279, 139]);
        let outside = ("outside", [313, 139]);
        let siege = ("siege", [287, 139]);
        let mut windows = vec![outside];
        assert_eq!(ring_host(origin, windows.iter().copied()), None);
        windows.extend([far, town]);
        assert_eq!(ring_host(origin, windows.iter().copied()), Some("town"));
        windows.push(siege);
        assert_eq!(ring_host(origin, windows.iter().copied()), Some("siege"));
        windows.push(("first", origin));
        assert_eq!(ring_host(origin, windows.into_iter().rev()), Some("first"));
        assert_eq!(ring_host([-9, -9], [("past", [-27, -9]), ("next", [-9, 9])].into_iter()), None);
    }

    #[test]
    fn ring_origin_and_slots() {
        assert_eq!(ring_origin([2655.0, 165.0]), [256, 7]);
        assert_eq!(ring_origin([-0.5, 0.0]), [-10, -9]);
        // Every slot maps to one cell of the square, and slot = cell mod 18.
        for o in [[256, 16], [264, 24], [-7, 5]] {
            let mut seen = std::collections::HashSet::new();
            for sz in 0..RING {
                for sx in 0..RING {
                    let c = FrameRing::cell_with(o, [sx, sz], [0, 0]);
                    assert!((0..2).all(|i| c[i] >= o[i] && c[i] < o[i] + RING));
                    assert_eq!([c[0].rem_euclid(RING), c[1].rem_euclid(RING)], [sx, sz]);
                    assert!(seen.insert(c));
                    // grassref GR1: with an anchor the slot is (cell - anchor) mod 18.
                    let a = [5, -12];
                    let c = FrameRing::cell_with(o, [sx, sz], a);
                    assert!((0..2).all(|i| c[i] >= o[i] && c[i] < o[i] + RING));
                    assert_eq!(d2r_map::generation::game_ring::ring_phase_with(c, a), [sx, sz]);
                }
            }
        }
    }

    /// The tile whose window block the grass CS reads for world tile `t`. The CS takes
    /// slot (t - CB10[3].zw / 10) mod 18; frame slot s holds the window block at slot s, and a window
    /// stores tile w at (w - window anchor) mod 18. Returns that w.
    fn read_tile(origin: [i32; 2], t: [i32; 2], frame_a: [i32; 2], window_a: [i32; 2]) -> [i32; 2] {
        let ph = d2r_map::generation::game_ring::ring_phase_with(origin, frame_a);
        let base = [origin[0] - ph[0], origin[1] - ph[1]];
        let slot = [(t[0] - base[0]).rem_euclid(RING), (t[1] - base[1]).rem_euclid(RING)];
        let c = FrameRing::cell_with(origin, slot, frame_a);
        assert_eq!(d2r_map::generation::game_ring::ring_phase_with(c, frame_a), slot);
        // The frame copies the source window's block at the same slot position: the window tile w
        // with (w - window_a) mod 18 = slot, in the square.
        let w = [0, 1].map(|i| origin[i] + (slot[i] + window_a[i] - origin[i]).rem_euclid(RING));
        assert_eq!(d2r_map::generation::game_ring::ring_phase_with(w, window_a), slot);
        w
    }

    /// With the window anchor of the user's 9ebf6f92 Camp log (A = [57, 54], class [3, 0]),
    /// the unanchored frame ring makes the grass CS read the layers of the tile 3 tiles over in x; the
    /// anchored frame ring reads the tile itself for every tile of the square.
    #[test]
    fn frame_ring_reads_its_own_tile_only_with_the_window_anchor() {
        let a = [57, 54];
        for origin in [[57, 54], [58, 55], [60, 70], [-7, 5]] {
            for dz in 0..RING {
                for dx in 0..RING {
                    let t = [origin[0] + dx, origin[1] + dz];
                    assert_eq!(read_tile(origin, t, a, a), t, "anchored frame ring");
                    let off = read_tile(origin, t, [0, 0], a);
                    let d = [(off[0] - t[0]).rem_euclid(RING), (off[1] - t[1]).rem_euclid(RING)];
                    assert_eq!(d, [3, 0], "unanchored frame ring: tile {t:?} reads {off:?}");
                }
            }
        }
    }

    #[test]
    fn row47_term_matches_the_static_bound() {
        // Gameplay camera V = (0.612372, 0.5, 0.612372): r = 1.224745 * H; zero below |H| 8.165.
        let v = [0.612372, 0.5, 0.612372];
        assert_eq!(row47_term(8.1, v), [0.0, 0.0]);
        assert_eq!(row47_term(8.2, v), [10.0, 10.0]);
        assert_eq!(row47_term(-8.2, v), [-10.0, -10.0]);
        assert_eq!(row47_term(16.4, v), [20.0, 20.0]);
    }

    #[test]
    fn frame_constants_rows() {
        let template = pl::CB_BYTES.map(|n| vec![0x5au8; n as usize]);
        let c = frame_constants(&template, [256, 16], [0.0, 0.0]).unwrap();
        let f = |b: &[u8], row: usize, col: usize| f32::from_le_bytes(b[(row * 4 + col) * 4..(row * 4 + col) * 4 + 4].try_into().unwrap());
        assert_eq!([f(&c[0], 1, 0), f(&c[0], 1, 1), f(&c[0], 1, 2)], [2650.0, 20.0, 250.0]);
        assert_eq!([f(&c[0], 3, 2), f(&c[0], 3, 3)], [2520.0, 0.0]);
        assert_eq!(row47(&c[0]), [2560.0, 160.0]);
        assert_eq!([f(&c[3], 3, 2), f(&c[3], 3, 3)], [2650.0, 250.0]);
        let t = frame_constants(&template, [256, 16], [10.0, -10.0]).unwrap();
        assert_eq!(row47(&t[0]), [2570.0, 150.0]);
        // Only the per-window rows change.
        let rows = |i: usize| -> &[usize] { match i { 0 => &[1, 3, 47], 1 => &[24], 3 => &[3], _ => &[] } };
        for i in 0..4 {
            for (k, (a, b)) in c[i].iter().zip(&template[i]).enumerate() {
                if !rows(i).contains(&(k / 16)) {
                    assert_eq!(a, b);
                }
            }
        }
    }
}

/// grass B2 WARP A/B (6a) on the retained region-5 windows (CPU adapter; no game, no GPU).
#[cfg(test)]
mod ab_tests {
    use super::*;
    use h::ab_tests::{packet, region5, repo};
    use std::path::PathBuf;

    type Rec = [u8; 160];

    /// Env: D2R_GRASS_WGSL, D2R_GRASS_OUT, D2R_GRASS_BACKEND=dx12-warp, D2R_GRASS_FRAME_KEY (window,
    /// default 256-16). Its +x / +z neighbours must exist for the non-aligned square key + (8, 8).
    /// - B1: the window's own form (packet CBs, packet t35/t36 permuted to its origin), t41 from the
    ///   B1 height pass for its square.
    /// - B2 aligned: [`frame_constants`] at origin = key, t35/t36 from the frame ring filled from the
    ///   windows' resident rings, the same height pass.
    /// - B2 non-aligned at key + (8, 8): its interior cells against the union of the four windows' B1
    ///   records (x/z keys; the D16 grid differs, so heights may differ).
    #[test]
    #[ignore = "device: WARP (CPU) or a GPU under a root grant"]
    fn b2_frame_square_ab() {
        let root = repo();
        let wgsl = std::fs::read_to_string(std::env::var("D2R_GRASS_WGSL").unwrap()).unwrap();
        let out = PathBuf::from(std::env::var("D2R_GRASS_OUT").unwrap());
        std::fs::create_dir_all(&out).unwrap();
        let key = std::env::var("D2R_GRASS_FRAME_KEY").unwrap_or("256-16".into());
        let kk: Vec<i32> = key.split('-').map(|v| v.parse().unwrap()).collect();
        let k = [kk[0], kk[1]];
        let names: Vec<String> = [[0, 0], [16, 0], [0, 16], [16, 16]].iter().map(|d| format!("{}-{}", k[0] + d[0], k[1] + d[1])).collect();
        let inputs: Vec<pl::PlacementInputs> = names.iter().map(|n| pl::PlacementInputs::parse_d2grass1(&std::fs::read(region5().join(format!("grass-height-{n}/input.d12"))).unwrap()).unwrap()).collect();
        let plan = pl::PlacementPlan::new(&inputs[0]).unwrap();
        let warp = std::env::var("D2R_GRASS_BACKEND").as_deref() == Ok("dx12-warp");
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if warp { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = crate::map_terrain::pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: warp, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        if warp {
            assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        }
        let (device, queue) = crate::map_terrain::pollster_block(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("b2 frame A/B"), required_features: pl::required_features(), required_limits: pl::required_limits(&plan, wgpu::Limits::default()), ..Default::default() })).unwrap();
        let shader = pl::PlacementShader::from_compiler_wgsl(&wgsl).unwrap();
        let programs = crate::map_terrain::TerrainPrograms::prepare(&root).unwrap();
        let hp = h::HeightPass::new(&device, &programs.vertex_wgsl).unwrap();
        let table = crate::map_environment::original_sampler_table(&root).unwrap();
        let s3 = crate::map_environment::wgpu_sampler(&table[3]).unwrap();
        let pipe = pl::PlacementPipeline::with_height(&device, &shader, &s3, hp.t41_view().clone()).unwrap();
        // Every region-5 terrain (the height pass picks the ones overlapping each square).
        let mut draws = vec![];
        let mut banks = HashMap::new();
        for e in std::fs::read_dir(region5()).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().to_string();
            let Some(dk) = name.strip_prefix("draw-") else { continue };
            let (bank, v, ix, nv, ni) = packet(&e.path());
            use wgpu::util::DeviceExt;
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &v, usage: wgpu::BufferUsages::STORAGE });
            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &ix, usage: wgpu::BufferUsages::STORAGE });
            let mut d = h::HeightDraw::from_parts(&device, &hp, vb.as_entire_binding(), ib.as_entire_binding(), &bank, nv, ni, &v).unwrap();
            d.key = dk.to_string();
            let d = Arc::new(d);
            hp.register(&d);
            draws.push((d, vb, ib));
            banks.insert(dk.to_string(), bank);
        }
        let bank = banks[&key].clone();
        let v = bank_view_row2(&bank);
        // Each window's resident ring (packet t35/t36 rotated back by its phase) and its B1 inputs.
        let mut rings: Vec<([i32; 2], [wgpu::Texture; 2], [Vec<u8>; 2])> = vec![];
        let mut b1_inputs = vec![];
        for (n, inp) in names.iter().zip(&inputs) {
            let cells = row47(&inp.constants[0]).map(|v| (v / CELL) as i32);
            let ph = d2r_map::generation::game_ring::ring_phase(cells).map(|c| c as usize);
            let mut texs = vec![];
            let mut bytes = vec![];
            for slot in [35, 36] {
                let t = inp.textures.iter().find(|t| t.slot == slot).unwrap();
                let px = t.stride() as usize;
                let (w, hh) = (t.width as usize, t.height as usize);
                let (sx, sz) = (ph[0] * w / 18, ph[1] * hh / 18);
                let mut rot = vec![0u8; t.texels.len()];
                for row in 0..hh {
                    for col in 0..w {
                        let dd = (((row + sz) % hh) * w + (col + sx) % w) * px;
                        let s = (row * w + col) * px;
                        rot[dd..dd + px].copy_from_slice(&t.texels[s..s + px]);
                    }
                }
                let size = wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 };
                let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("b2 window ring"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: pl::input_format(t), usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
                queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, &rot, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t.width * px as u32), rows_per_image: Some(t.height) }, size);
                texs.push(tex);
                bytes.push(rot);
            }
            let [t35, t36]: [wgpu::Texture; 2] = texs.try_into().unwrap();
            let [b35, b36]: [Vec<u8>; 2] = bytes.try_into().unwrap();
            rings.push((cells, [t35, t36], [b35, b36]));
            let mut hi = inp.clone();
            for t in hi.textures.iter_mut().filter(|t| t.slot == 41) {
                t.texels = Arc::from(Vec::<u8>::new());
            }
            b1_inputs.push((n.clone(), hi));
        }
        let mut frame_inputs = b1_inputs[0].1.clone();
        for t in frame_inputs.textures.iter_mut().filter(|t| matches!(t.slot, 35 | 36)) {
            t.texels = Arc::from(Vec::<u8>::new());
        }
        let first = &inputs[0].textures.iter().find(|t| t.slot == 35).unwrap();
        let ring = FrameRing::new(&device, pl::input_format(first), [first.width, first.height]).unwrap();
        let px = first.stride() as usize;
        let source = |c: [i32; 2]| rings.iter().find(|(o, _, _)| (0..2).all(|i| c[i] >= o[i] && c[i] < o[i] + RING)).map(|(_, t, _)| t.clone());
        // Readback of records (sorted) after optional pre-passes.
        let run = |w: &pl::WindowPlacement, sq: [f32; 2], pre: Option<[i32; 2]>| -> Vec<Rec> {
            let square = h::HeightSquare::new(&device, &hp, &bank, sq).unwrap();
            let rc = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 32, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let rr = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: plan.record_bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let mut e = device.create_command_encoder(&Default::default());
            if let Some(o) = pre {
                ring.update(&mut e, o, source).unwrap();
            }
            hp.record(&mut e, &square, &hp.overlapping(sq));
            w.record(&pipe, &mut e);
            e.copy_buffer_to_buffer(&w.counter, 0, &rc, 0, 32);
            e.copy_buffer_to_buffer(&w.records, 0, &rr, 0, plan.record_bytes);
            let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
            let (tx, rx) = std::sync::mpsc::channel();
            for buf in [&rc, &rr] {
                let tx = tx.clone();
                buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
            }
            device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(1800)) }).unwrap();
            for _ in 0..2 {
                rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap();
            }
            let n = bytemuck::pod_read_unaligned::<u32>(&rc.slice(..).get_mapped_range().unwrap()[4..8]) as usize;
            let mut recs: Vec<Rec> = rr.slice(..).get_mapped_range().unwrap()[..n * 160].chunks_exact(160).map(|c| c.try_into().unwrap()).collect();
            recs.sort_unstable();
            recs
        };
        // The frame ring's texels against the windows' rings, block by block.
        let ring_check = |o: [i32; 2]| -> usize {
            let t = &ring.textures()[1];
            let (w, row) = (t.width() as usize, t.width() as usize * px);
            let rb = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * w) as u64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let mut e = device.create_command_encoder(&Default::default());
            e.copy_texture_to_buffer(t.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &rb, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row as u32), rows_per_image: Some(w as u32) } }, t.size());
            let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
            rb.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(600)) }).unwrap();
            let got = rb.slice(..).get_mapped_range().unwrap();
            let b = w / RING as usize;
            let mut bad_blocks = 0;
            for sz in 0..RING {
                for sx in 0..RING {
                    let c = FrameRing::cell(o, [sx, sz]);
                    let want = rings.iter().find(|(oo, _, _)| (0..2).all(|i| c[i] >= oo[i] && c[i] < oo[i] + RING)).map(|(_, _, by)| &by[1]);
                    let ok = (0..b).all(|y| {
                        let at = (sz as usize * b + y) * row + sx as usize * b * px;
                        match want {
                            Some(wb) => got[at..at + b * px] == wb[at..at + b * px],
                            None => got[at..at + b * px].iter().all(|v| *v == 0),
                        }
                    });
                    bad_blocks += (!ok) as usize;
                }
            }
            bad_blocks
        };
        let consts = |i: &pl::PlacementInputs| i.constants.clone().map(|c| c.to_vec());
        // B1 for the four windows.
        let mut b1 = vec![];
        for (n, hi) in &b1_inputs {
            let w = pl::WindowPlacement::new(&device, &queue, &pipe, hi, &consts(hi)).unwrap();
            let sq = row47(&hi.constants[0]);
            b1.push((n.clone(), run(&w, sq, None)));
        }
        // B2 aligned (origin = key, no row-47 term: the region is flat, |H| < 8.165).
        let ca = frame_constants(&consts(&frame_inputs), k, [0.0, 0.0]).unwrap();
        let packet_cb = consts(&inputs[0]);
        let mut cb_diff_rows = std::collections::BTreeSet::new();
        for i in 0..4 {
            for (at, (a, b)) in ca[i].iter().zip(&packet_cb[i]).enumerate() {
                if a != b {
                    cb_diff_rows.insert(format!("cb{i}[{}]", at / 16));
                }
            }
        }
        let wa = pl::WindowPlacement::new(&device, &queue, &pipe, &frame_inputs, &ca).unwrap();
        wa.bind_ring(&device, &pipe, &ring.textures()[0], &ring.textures()[1]).unwrap();
        let ra = run(&wa, row47(&ca[0]), Some(k));
        let ring_bad_aligned = ring_check(k);
        // B2 non-aligned at key + (8, 8).
        let o = [k[0] + 8, k[1] + 8];
        let cn = frame_constants(&consts(&frame_inputs), o, [0.0, 0.0]).unwrap();
        let wn = pl::WindowPlacement::new(&device, &queue, &pipe, &frame_inputs, &cn).unwrap();
        wn.bind_ring(&device, &pipe, &ring.textures()[0], &ring.textures()[1]).unwrap();
        let rn = run(&wn, row47(&cn[0]), Some(o));
        let ring_bad_nonaligned = ring_check(o);
        type Set = std::collections::BTreeSet<Rec>;
        let set = |r: &[Rec]| r.iter().copied().collect::<Set>();
        let (s1, sa) = (set(&b1[0].1), set(&ra));
        let fy = |x: &Rec, at: usize| f32::from_le_bytes(x[at..at + 4].try_into().unwrap());
        // Interior of the non-aligned square: one cell away from its border (the CS reads the ring
        // at x - 1.224745 * Y, so border cells alias across the ring in both forms).
        let lo = o.map(|v| (v + 1) as f32 * CELL);
        let hi_ = o.map(|v| (v + RING - 1) as f32 * CELL);
        let inside = |x: &Rec| fy(x, 0) >= lo[0] && fy(x, 0) < hi_[0] && fy(x, 8) >= lo[1] && fy(x, 8) < hi_[1];
        let xz = |x: &Rec| {
            let mut kk = [0u8; 8];
            kk[..4].copy_from_slice(&x[..4]);
            kk[4..].copy_from_slice(&x[8..12]);
            kk
        };
        // Control: the four B1 windows with only the centre rows (CB10[1], CB3[24], CB2[3]) of the
        // frame square; the rest of the difference is then the centre dependence of the CS.
        let mut b1c = vec![];
        for (_, hi) in &b1_inputs {
            let mut c = consts(hi);
            for (i, row) in [(0usize, 1usize), (1, 24), (3, 3)] {
                c[i][row * 16..row * 16 + 16].copy_from_slice(&cn[i][row * 16..row * 16 + 16]);
            }
            let w = pl::WindowPlacement::new(&device, &queue, &pipe, hi, &c).unwrap();
            b1c.push(run(&w, row47(&hi.constants[0]), None));
        }
        let interior_union = |sets: &[&Vec<Rec>]| -> std::collections::BTreeSet<[u8; 8]> {
            sets.iter()
                .zip(&rings)
                .flat_map(|(r, (wo, _, _))| {
                    let (a, b) = (wo.map(|v| (v + 1) as f32 * CELL), wo.map(|v| (v + RING - 1) as f32 * CELL));
                    r.iter().filter(move |x| fy(x, 0) >= a[0] && fy(x, 0) < b[0] && fy(x, 8) >= a[1] && fy(x, 8) < b[1]).filter(|x| inside(x)).map(xz)
                })
                .collect()
        };
        let centred_in = interior_union(&b1c.iter().collect::<Vec<_>>());
        // Each B1 window contributes only its own interior cells (one cell from its border, where its
        // ring read aliases); the four interiors tile the frame square's interior.
        let union_in: std::collections::BTreeSet<[u8; 8]> = b1
            .iter()
            .zip(&rings)
            .flat_map(|((_, r), (wo, _, _))| {
                let (a, b) = (wo.map(|v| (v + 1) as f32 * CELL), wo.map(|v| (v + RING - 1) as f32 * CELL));
                r.iter().filter(move |x| fy(x, 0) >= a[0] && fy(x, 0) < b[0] && fy(x, 8) >= a[1] && fy(x, 8) < b[1]).filter(|x| inside(x)).map(xz)
            })
            .collect();
        // Aligned: x/z keys, and for records with the same key the largest float difference per word.
        let (k1, ka): (std::collections::BTreeMap<[u8; 8], Rec>, std::collections::BTreeMap<[u8; 8], Rec>) = (b1[0].1.iter().map(|x| (xz(x), *x)).collect(), ra.iter().map(|x| (xz(x), *x)).collect());
        let mut word_max = [0f32; 40];
        let mut same_key_differing = 0usize;
        for (kx, a) in &k1 {
            if let Some(b) = ka.get(kx) {
                if a != b {
                    same_key_differing += 1;
                    for (w, m) in word_max.iter_mut().enumerate() {
                        let d = (fy(a, 4 * w) - fy(b, 4 * w)).abs();
                        if d.is_finite() && d > *m {
                            *m = d;
                        }
                    }
                }
            }
        }
        let aligned_xz = serde_json::json!({"xz_only_b1": k1.keys().filter(|x| !ka.contains_key(*x)).count(), "xz_only_b2": ka.keys().filter(|x| !k1.contains_key(*x)).count(), "same_xz_differing": same_key_differing, "word_max_abs_diff": word_max.to_vec()});
        let frame_in: std::collections::BTreeSet<[u8; 8]> = rn.iter().filter(|x| inside(x)).map(xz).collect();
        let centred = serde_json::json!({"interior_b1_centred_xz": centred_in.len(), "xz_only_b1_centred": centred_in.difference(&frame_in).count(), "xz_only_b2": frame_in.difference(&centred_in).count()});
        // Non-aligned: where the x/z differences lie (per cell column/row), and how far each B2-only
        // key is from the nearest B1-only key.
        let f2 = |k: &[u8; 8]| [f32::from_le_bytes(k[..4].try_into().unwrap()), f32::from_le_bytes(k[4..].try_into().unwrap())];
        let only1: Vec<[f32; 2]> = union_in.difference(&frame_in).map(f2).collect();
        let only2: Vec<[f32; 2]> = frame_in.difference(&union_in).map(f2).collect();
        let mut by_cell_x = std::collections::BTreeMap::<i32, [usize; 2]>::new();
        let mut by_cell_z = std::collections::BTreeMap::<i32, [usize; 2]>::new();
        for (i, set) in [&only1, &only2].iter().enumerate() {
            for p in set.iter() {
                by_cell_x.entry((p[0] / CELL).floor() as i32).or_default()[i] += 1;
                by_cell_z.entry((p[1] / CELL).floor() as i32).or_default()[i] += 1;
            }
        }
        let mut grid = HashMap::<(i32, i32), Vec<[f32; 2]>>::new();
        for p in &only1 {
            grid.entry(((p[0] * 4.0).floor() as i32, (p[1] * 4.0).floor() as i32)).or_default().push(*p);
        }
        let mut near = [0usize; 4];
        for p in &only2 {
            let (gx, gz) = ((p[0] * 4.0).floor() as i32, (p[1] * 4.0).floor() as i32);
            let mut best = f32::INFINITY;
            for dx in -1..=1 {
                for dz in -1..=1 {
                    for q in grid.get(&(gx + dx, gz + dz)).into_iter().flatten() {
                        best = best.min(((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt());
                    }
                }
            }
            near[if best < 1e-3 { 0 } else if best < 0.02 { 1 } else if best < 0.25 { 2 } else { 3 }] += 1;
        }
        let non_aligned_where = serde_json::json!({"by_cell_x_b1only_b2only": by_cell_x.iter().map(|(k, v)| format!("{k}:{}/{}", v[0], v[1])).collect::<Vec<_>>(), "by_cell_z_b1only_b2only": by_cell_z.iter().map(|(k, v)| format!("{k}:{}/{}", v[0], v[1])).collect::<Vec<_>>(), "b2only_nearest_b1only_lt_0_001_lt_0_02_lt_0_25_else": near});
        let report = serde_json::json!({
            "key": key, "windows": names, "view_row2": v, "ring_format": format!("{:?}", ring.textures()[0].format()), "ring_bytes": ring.resident_bytes(),
            "constants_rows_differing_from_packet": cb_diff_rows,
            "aligned": {"origin": k, "b1_records": b1[0].1.len(), "b2_records": ra.len(), "only_b1": s1.difference(&sa).count(), "only_b2": sa.difference(&s1).count(), "ring_blocks_differing": ring_bad_aligned, "xz": aligned_xz},
            "non_aligned": {"origin": o, "b2_records": rn.len(), "interior_b1_union_xz": union_in.len(), "interior_b2_xz": frame_in.len(), "xz_only_b1_union": union_in.difference(&frame_in).count(), "xz_only_b2": frame_in.difference(&union_in).count(), "ring_blocks_differing": ring_bad_nonaligned, "where": non_aligned_where, "b1_with_frame_centre_rows": centred},
            "b1_records": b1.iter().map(|(n, r)| (n.clone(), r.len())).collect::<HashMap<_, _>>(),
            "ring_counts": *ring.counts.lock().unwrap(),
        });
        println!("B2AB {report}");
        std::fs::write(out.join(format!("b2ab-{key}.json")), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        assert_eq!(cb_diff_rows.into_iter().collect::<Vec<_>>(), vec!["cb0[3]".to_string()], "frame CBs differ from the packet only in CB10[3] (ring origin)");
        assert_eq!((ring_bad_aligned, ring_bad_nonaligned), (0, 0), "frame ring blocks");
    }

    #[test]
    fn host_cb11_and_live_bank_wind_override_initial_template() {
        let mut dst = vec![1u8; 256];
        let host = vec![7u8; 256];
        apply_host_cb11(&mut dst, &host);
        assert_eq!(dst, host);

        let fallback = [1.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.3, 1.3];
        let mut bank = vec![0u8; 28 * ROOT];
        // Zeroed bank falls back cleanly.
        assert_eq!(live_wind_from_bank(&bank, fallback), fallback);
        // Live wind row in CB10[55] overrides wind[0..4] while preserving CB10[57].
        let live = [0.0f32, 0.0, -1.0, 1.5];
        let at = 10 * ROOT + 55 * 16;
        for (i, v) in live.iter().enumerate() {
            bank[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(live_wind_from_bank(&bank, fallback), [0.0, 0.0, -1.0, 1.5, 1.0, 1.0, 1.3, 1.3]);
        // Calm indoor wind (scale 0.0 with valid unit direction) is preserved rather than replaced.
        bank[at + 12..at + 16].copy_from_slice(&0.0f32.to_le_bytes());
        assert_eq!(live_wind_from_bank(&bank, fallback), [0.0, 0.0, -1.0, 0.0, 1.0, 1.0, 1.3, 1.3]);
    }
}
