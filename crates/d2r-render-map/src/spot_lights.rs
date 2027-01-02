//! Authored `SpotLightDefinitionComponent`s of the front-end stage pieces as original Spot records of
//! the world host's light grid.
//!
//! Sources:
//! - record (64 bytes, SOURCE, the original Spot photometry writer): +00 float3 view-space position; +0C power / (2 pi (1 - cos(angle / 2))); +10 float3 colour
//!   times that power; +1C distance (range); +20 signed shadow index; +24 local +Z through world and view,
//!   octahedral SNORM16x2; +28 diffuse | specular UNORM16 (clamp, truncation); +2C cos-half UNORM16 pair; +30
//!   attenuation; +34 sin-half; +38..3F zero. The same writer as the ES Bestiary Cinematic's character-select
//!   spot records (`bestiary_cinematic::spot_record`, read only), which the engine already draws;
//! - shadow index: the Spot runtime initializer sets -1, and only a `shadowCaster` definition sets 0 (SOURCE). So
//!   a non-casting spot is its original record, and a casting spot needs the spot shadow pass (CB6 matrix, t40
//!   layer). With the front-end spot shadow pass on ([`enable_shadows`], `world_host::frontend::
//!   spot_shadow`) a casting spot is admitted with its slot (record index = CB6 slot = t40 layer, the slot
//!   numbering is permutation-invariant) and reaches ONLY the private grid of that pass's receivers; the shared grid
//!   (terrain, props, foliage, grass, particles: no CB6 / t40 of this pass) never carries it, because an index in
//!   0..3 there would read an unwritten CB6 (full light) or a NULL t40 (no light). Without the pass casting spots
//!   stay WITHHELD (index -1 for them would be an invented deviation);
//! - grid order (SOURCE, cs_light_bin_c): decals, points, spots (t8 base 7D + 3P + 4k), unit; t4 count bits
//!   16..23 = spot count;
//! - zero-power spots are dropped silently, as the camp path does (the original gather rejects zero RGB).
//!
//! HOST POLICY: each spotlight is conservatively binned into the screen tiles its view-space cone and range can
//! reach (outside its cone and range a spot adds exactly zero: `max(1 - (d/range)^a, 0)^2` and the saturated cone
//! term). Spots count against the host light buffer ([`crate::map_lights::T8_BYTES`]); spots that do not fit are
//! WITHHELD with a line (AUTHORED host limit).
//!
//! Front-end stages use enable() and keep their casters private. Gameplay packs nearby
//! plain spots and selected world-pass casters when both spotlight switches allow it.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use d2r_map::generation::assembled::AssembledPiece;
use serde_json::{Value, json};

use crate::map_lights::{GRID_BYTES, LightGrid, MIN_DATA_BYTES, MapLightSources, T8_BYTES};

/// Bytes of one original Spot record in t8.
pub const SPOT_RECORD: usize = 64;

static ON: AtomicBool = AtomicBool::new(false);
static SHADOWS: AtomicBool = AtomicBool::new(false);
/// Spot shadow slots of the source pass (t40 layers 0..3; CB6 rows 0..15).
pub const SPOT_SLOTS: usize = 4;
/// Casting spots the host draws (AUTHORED host limit: the caster view ring of `map_shadows` holds 3 light views).
pub const CASTER_SLOTS: usize = 3;
static PRINTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn say_once(line: String) {
    if PRINTED.lock().is_ok_and(|mut p| p.insert(line.clone())) {
        println!("{line}");
    }
}

/// Enables the spot path for this process (the front-end stage host). `D2R_SPOTS=0`: off.
pub fn enable() {
    if std::env::var("D2R_SPOTS").map_or(true, |v| v != "0") {
        ON.store(true, Ordering::Relaxed);
    }
}

pub fn leave() {
    disable_shadows();
    ON.store(false, Ordering::Release);
}

/// Batch 16A, generic-facing-angles-hadriel-and-river-statues:
/// Enable non-casting `SpotLightDefinitionComponent`s across gameplay worlds (e.g. River of Flame
/// knight statue red spotlights, dungeon fill spotlights). Casting spots stay safely withheld in
/// gameplay worlds (`shadows()` is only enabled on front-end stages). Off: `D2R_WORLD_SPOTS=0`.
pub fn world_spots_on() -> bool {
    std::env::var("D2R_WORLD_SPOTS").map_or(true, |v| v.trim() != "0")
        && std::env::var("D2R_SPOTS").map_or(true, |v| v.trim() != "0")
}

/// Maximum nearby non-casting spotlights packed per frame in gameplay worlds (keeps tile shader cost tiny).
pub const MAX_WORLD_SPOTS: usize = 32;

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed) || world_spots_on()
}

/// Admits the `shadowCaster` spots (with a slot) for the front-end spot shadow pass. Called by the stage host before
/// its scene syncs the stage pieces, only when the device can sample the original spot shadow maps.
/// `D2R_SPOT_SHADOW=0`: off (the casting spots stay WITHHELD).
pub fn enable_shadows() -> bool {
    let on = enabled() && std::env::var("D2R_SPOT_SHADOW").map_or(true, |v| v != "0");
    SHADOWS.store(on, Ordering::Relaxed);
    on
}

/// The stage closed: the casting spots are WITHHELD again.
pub fn disable_shadows() {
    SHADOWS.store(false, Ordering::Relaxed);
}

pub fn shadows() -> bool {
    enabled() && SHADOWS.load(Ordering::Relaxed)
}

/// One authored spot light at its composed world placement.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSpotLight {
    pub label: String,
    pub position: [f32; 3],
    /// The entity's local +Z in world space (not normalized).
    pub direction: [f32; 3],
    /// Normalized power: power / (2 pi (1 - cos(angle / 2))).
    pub power: f32,
    pub color: [f32; 3],
    pub distance: f32,
    pub attenuation: f32,
    pub cos_half: f32,
    pub sin_half: f32,
    pub diffuse: f32,
    pub specular: f32,
    /// The composed placement (row-vector rows: local X, Y, Z, translation), for the shadow view.
    pub world: [[f32; 4]; 4],
    pub light_mask: u32,
    /// `shadowCaster`: the source shadow slot (record +20, CB6 slot, t40 layer); None = -1.
    pub slot: Option<u32>,
}

/// What the grid does with one authored spot component.
#[derive(Debug, PartialEq)]
pub enum Spot {
    Admit(WorldSpotLight),
    /// Zero power (dropped silently).
    Drop,
    Withhold(String),
}

fn num(c: &Value, k: &str) -> Result<f32, String> {
    c[k].as_f64().filter(|v| v.is_finite()).map(|v| v as f32).ok_or_else(|| k.to_string())
}

/// Whether the spot path admits this component (the camp path then skips its own WITHHELD line).
pub fn admits(c: &Value) -> bool {
    enabled() && (c["shadowCaster"] != true || shadows())
}

/// Converts one `SpotLightDefinitionComponent` placed by `world` (row-vector, row 2 = local +Z, row 3 = translation).
/// A `shadowCaster` is admitted only with the spot shadow pass on ([`shadows`]); its slot is assigned by
/// [`piece_spots`].
pub fn spot(label: &str, c: &Value, world: &[[f64; 4]; 4]) -> Spot {
    spot_with(label, c, world, shadows())
}

fn spot_with(label: &str, c: &Value, world: &[[f64; 4]; 4], shadows: bool) -> Spot {
    let fields = || -> Result<Option<WorldSpotLight>, String> {
        let power = num(c, "power")?;
        if power <= 0.0 {
            return Ok(None);
        }
        let half = num(c, "angle")?.to_radians() * 0.5;
        let (sin_half, cos_half) = half.sin_cos();
        let solid = std::f32::consts::TAU * (1.0 - cos_half);
        if !(solid > 0.0) {
            return Err("angle".into());
        }
        let power = power / solid;
        let color = [num(&c["color"], "x")?, num(&c["color"], "y")?, num(&c["color"], "z")?];
        Ok(Some(WorldSpotLight {
            label: label.to_string(),
            position: [world[3][0] as f32, world[3][1] as f32, world[3][2] as f32],
            direction: [world[2][0] as f32, world[2][1] as f32, world[2][2] as f32],
            power,
            color,
            distance: num(c, "distance")?,
            attenuation: num(c, "attenuation")?,
            cos_half,
            sin_half,
            diffuse: num(c, "diffuseContribution")?,
            specular: num(c, "specularContribution")?,
            world: world.map(|r| r.map(|v| v as f32)),
            light_mask: c["lightMask"].as_u64().filter(|m| *m <= u64::from(u32::MAX)).ok_or("lightMask")? as u32,
            slot: None,
        }))
    };
    if c["shadowCaster"] == true && shadows {
        return match fields() {
            Ok(Some(s)) => Spot::Admit(WorldSpotLight { slot: Some(0), ..s }),
            Ok(None) => Spot::Drop,
            Err(field) => Spot::Withhold(format!("field {field} missing or not finite")),
        };
    }
    if c["shadowCaster"] == true && casters_unshadowed_diag() {
        // shadow-proxy DIAGNOSTIC (not source behaviour, default off): the casting spot without its shadow map
        // (index -1), only to measure what the WITHHELD spots add to a frame (the tavern floor question).
        return match fields() {
            Ok(Some(s)) => Spot::Admit(s),
            Ok(None) => Spot::Drop,
            Err(field) => Spot::Withhold(format!("field {field} missing or not finite")),
        };
    }
    if c["shadowCaster"] == true {
        return match num(c, "power") {
            Ok(p) if p <= 0.0 => Spot::Drop,
            _ => Spot::Withhold("shadowCaster: its source shadow index 0 reads the spot shadow map (CB6 matrix, t40 layer 0), \
                which the world host does not render; UNRESOLVED until the spot shadow pass".into()),
        };
    }
    match fields() {
        Ok(Some(s)) => Spot::Admit(s),
        Ok(None) => Spot::Drop,
        Err(field) => Spot::Withhold(format!("field {field} missing or not finite")),
    }
}

/// shadow-proxy DIAGNOSTIC: `D2R_SPOT_CASTERS_UNSHADOWED_DIAG=1` admits the `shadowCaster` spots of a host
/// without the spot shadow pass as plain spots (index -1, no shadow). Not source behaviour; default off; one line.
pub fn casters_unshadowed_diag() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_SPOT_CASTERS_UNSHADOWED_DIAG").is_ok_and(|v| v.trim() == "1");
        if on {
            println!("1211 DIAGNOSTIC: shadowCaster spots admitted WITHOUT their spot shadow map (index -1; not source behaviour)");
        }
        on
    })
}

/// `view * diag(1, 1, -1, 1)` of a row-vector camera view (the grid's view space, as `map_lights::pack`).
fn view_flip(view: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| view[i] * if i % 4 == 2 { -1.0 } else { 1.0 })
}

impl WorldSpotLight {
    /// The 64-byte record for the row-vector camera `view` (before the source flip).
    pub fn record(&self, view: &[f32; 16]) -> crate::Result<[u8; SPOT_RECORD]> {
        let vr = view_flip(view);
        let v = [self.position[0], self.position[1], self.position[2], 1.0];
        let p: [f32; 4] = std::array::from_fn(|c| ((v[0] * vr[c] + v[1] * vr[4 + c]) + v[2] * vr[8 + c]) + v[3] * vr[12 + c]);
        crate::need(p.iter().all(|v| v.is_finite()) && p[3] != 0.0, "finite homogeneous spot position")?;
        let d: [f32; 3] = std::array::from_fn(|c| (self.direction[0] * vr[c] + self.direction[1] * vr[4 + c]) + self.direction[2] * vr[8 + c]);
        let l1 = d[0].abs() + d[1].abs() + d[2].abs();
        crate::need(l1.is_finite() && l1 > 0.0, "spot direction")?;
        let [mut x, mut y, z] = d.map(|v| v / l1);
        if z < 0.0 {
            [x, y] = [(1.0 - y.abs()) * x.signum(), (1.0 - x.abs()) * y.signum()];
        }
        let snorm = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16 as u16 as u32;
        let unorm = |v: f32| (v.clamp(0.0, 1.0) * 65535.0) as u32;
        let f = f32::to_bits;
        let [r, g, b] = self.color.map(|c| c * self.power);
        let words = [
            f(p[0] / p[3]), f(p[1] / p[3]), f(p[2] / p[3]), f(self.power),
            f(r), f(g), f(b), f(self.distance),
            self.slot.unwrap_or(u32::MAX), snorm(x) | (snorm(y) << 16), unorm(self.diffuse) | (unorm(self.specular) << 16), unorm(self.cos_half) | (unorm(self.cos_half) << 16),
            f(self.attenuation), f(self.sin_half), 0, 0,
        ];
        let mut out = [0u8; SPOT_RECORD];
        for (dst, w) in out.chunks_exact_mut(4).zip(words) {
            dst.copy_from_slice(&w.to_le_bytes());
        }
        Ok(out)
    }
}

#[cfg(feature = "map-shadow")]
impl WorldSpotLight {
    /// The source spot shadow view-projection (ES `bestiary_cinematic_shadow::spot_clip`, read only, the same
    /// original writer): basis rows (-X, Y, -Z of the normalized placement axes, translation), view = its inverse,
    /// a reverse-infinite projection (near 1) whose cotangent comes from the packed UNORM16 cone cosine.
    /// Row-vector (`p * clip`).
    pub fn shadow_clip(&self) -> crate::Result<[f32; 16]> {
        use crate::map_shadows as sh;
        let axis = |r: usize, s: f32| -> crate::Result<[f32; 4]> {
            let a = [self.world[r][0], self.world[r][1], self.world[r][2]];
            let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            crate::need(l.is_finite() && l > 0.0, "spot placement axis")?;
            Ok([s * a[0] / l, s * a[1] / l, s * a[2] / l, 0.0])
        };
        let [x, y, z] = [axis(0, -1.0)?, axis(1, 1.0)?, axis(2, -1.0)?];
        let t = [self.world[3][0], self.world[3][1], self.world[3][2], 1.0];
        let basis: [f32; 16] = std::array::from_fn(|i| [x, y, z, t][i / 4][i % 4]);
        let view = sh::inverse(&basis).ok_or_else(|| crate::Error::Invalid("spot shadow basis".into()))?;
        let cosine = (self.cos_half * 65535.0).floor() / 65535.0;
        crate::need(cosine > 0.0 && cosine < 1.0, "spot shadow cone below 180 degrees")?;
        let cot = cosine / (1.0 - cosine * cosine).sqrt();
        let projection = [cot, 0., 0., 0., 0., cot, 0., 0., 0., 0., 0., -1., 0., 0., 1., 0.];
        let clip = sh::mul(&view, &projection);
        crate::need(clip.iter().all(|v| v.is_finite()), "finite spot shadow clip")?;
        Ok(clip)
    }
}

/// Conservative view-space (unflipped, input to `projection`) bounds decoded from a packed 64-byte spotlight record.
pub(crate) struct SpotViewBounds {
    pub sphere_center: [f32; 3],
    pub sphere_radius: f32,
    pub vertices: [[f32; 3]; 9],
    pub vertex_count: usize,
}

/// Decodes a packed 64-byte spotlight record into conservative unflipped view-space cone bounds, or `None` for fallback.
pub(crate) fn decode_view_bounds(record: &[u8; SPOT_RECORD]) -> Option<SpotViewBounds> {
    let w = |i: usize| u32::from_le_bytes(record[i * 4..i * 4 + 4].try_into().unwrap());
    let fl = |i: usize| f32::from_bits(w(i));
    let pos_vf = [fl(0), fl(1), fl(2)];
    let range = fl(7);
    let atten = fl(12);
    let sin_rec = fl(13);
    if !pos_vf.iter().all(|v| v.is_finite()) || !range.is_finite() || range < 0.0 || !atten.is_finite() || !(atten > 0.0) {
        return None;
    }
    let pos = [pos_vf[0], pos_vf[1], -pos_vf[2]];
    let r = range * 1.001;
    if !r.is_finite() {
        return None;
    }
    let w9 = w(9);
    let ex = ((w9 & 0xffff) as i16 as f32 / 32767.0).clamp(-1.0, 1.0);
    let ey = (((w9 >> 16) & 0xffff) as i16 as f32 / 32767.0).clamp(-1.0, 1.0);
    let ez = 1.0 - ex.abs() - ey.abs();
    let (dx, dy) = if ez < 0.0 {
        let sx = if ex >= 0.0 { 1.0 } else { -1.0 };
        let sy = if ey >= 0.0 { 1.0 } else { -1.0 };
        ((1.0 - ey.abs()) * sx, (1.0 - ex.abs()) * sy)
    } else {
        (ex, ey)
    };
    let dlen = (dx * dx + dy * dy + ez * ez).sqrt();
    let w11 = w(11);
    let cos_outer = ((w11 & 0xffff) as f32 / 65535.0).min(((w11 >> 16) & 0xffff) as f32 / 65535.0);
    if dlen.is_finite() && dlen > 1e-6 && cos_outer > 1e-4 && sin_rec.is_finite() {
        let theta_cos = cos_outer.clamp(0.0, 1.0).acos();
        let theta_sin = if (0.0..=1.0).contains(&sin_rec) { sin_rec.asin() } else { std::f32::consts::FRAC_PI_2 };
        // Angular pad absorbs SNORM16 octahedral direction and UNORM16 cosine quantization.
        let theta = theta_cos.max(theta_sin) + 0.002;
        if theta < std::f32::consts::FRAC_PI_2 - 1e-4 {
            let dir = [dx / dlen, dy / dlen, -ez / dlen];
            let ref_v = if dir[0].abs() < 0.9 { [1.0f32, 0.0, 0.0] } else { [0.0f32, 1.0, 0.0] };
            let cx = dir[1] * ref_v[2] - dir[2] * ref_v[1];
            let cy = dir[2] * ref_v[0] - dir[0] * ref_v[2];
            let cz = dir[0] * ref_v[1] - dir[1] * ref_v[0];
            let clen = (cx * cx + cy * cy + cz * cz).sqrt();
            if clen.is_finite() && clen > 1e-6 {
                let u = [cx / clen, cy / clen, cz / clen];
                let v = [
                    dir[1] * u[2] - dir[2] * u[1],
                    dir[2] * u[0] - dir[0] * u[2],
                    dir[0] * u[1] - dir[1] * u[0],
                ];
                let (sin_t, cos_t) = theta.sin_cos();
                let tan_half_t = sin_t / (1.0 + cos_t);
                let mid = [pos[0] + r * cos_t * dir[0], pos[1] + r * cos_t * dir[1], pos[2] + r * cos_t * dir[2]];
                let tip = [pos[0] + r * dir[0], pos[1] + r * dir[1], pos[2] + r * dir[2]];
                let hm = r * sin_t;
                let ht = r * tan_half_t;
                let corner = |c: [f32; 3], h: f32, su: f32, sv: f32| {
                    [
                        c[0] + h * (su * u[0] + sv * v[0]),
                        c[1] + h * (su * u[1] + sv * v[1]),
                        c[2] + h * (su * u[2] + sv * v[2]),
                    ]
                };
                let vertices = [
                    pos,
                    corner(mid, hm, -1.0, -1.0),
                    corner(mid, hm, 1.0, -1.0),
                    corner(mid, hm, -1.0, 1.0),
                    corner(mid, hm, 1.0, 1.0),
                    corner(tip, ht, -1.0, -1.0),
                    corner(tip, ht, 1.0, -1.0),
                    corner(tip, ht, -1.0, 1.0),
                    corner(tip, ht, 1.0, 1.0),
                ];
                let (sphere_center, sphere_radius) = if cos_t >= std::f32::consts::FRAC_1_SQRT_2 {
                    let rs = r / (2.0 * cos_t);
                    ([pos[0] + rs * dir[0], pos[1] + rs * dir[1], pos[2] + rs * dir[2]], rs)
                } else {
                    (mid, hm)
                };
                if sphere_center.iter().all(|x| x.is_finite())
                    && sphere_radius.is_finite()
                    && vertices.iter().flatten().all(|x| x.is_finite())
                {
                    return Some(SpotViewBounds { sphere_center, sphere_radius, vertices, vertex_count: 9 });
                }
            }
        }
    }
    let mut vertices = [[0.0f32; 3]; 9];
    for k in 0..8 {
        vertices[k] = [
            pos[0] + if k & 1 == 0 { -r } else { r },
            pos[1] + if k & 2 == 0 { -r } else { r },
            pos[2] + if k & 4 == 0 { -r } else { r },
        ];
    }
    if !vertices[..8].iter().flatten().all(|x| x.is_finite()) {
        return None;
    }
    Some(SpotViewBounds { sphere_center: pos, sphere_radius: r, vertices, vertex_count: 8 })
}

fn stable_spot_key(s: &WorldSpotLight) -> (&str, [i64; 3]) {
    let q = |v: f32| if v.is_finite() { (v * 4.0).round() as i64 } else { i64::MAX };
    (&s.label, [q(s.position[0]), q(s.position[1]), q(s.position[2])])
}

/// Inserts the non-casting `spots` into a packed one-cell grid between its points and its unit record (SOURCE
/// order): the shared grid of the world host. Casting spots (a slot) never enter it (module notes). No admitted
/// spot leaves the grid unchanged.
pub fn insert(grid: &mut LightGrid, spots: &[WorldSpotLight], view: &[f32; 16]) -> crate::Result<()> {
    let plain: Vec<&WorldSpotLight> = spots.iter().filter(|s| s.slot.is_none()).collect();
    insert_records(grid, &plain, view)
}

/// Inserts nearby non-casting gameplay world `spots` sorted by proximity to the camera's view ray
/// (which passes directly through the hero in gameplay framing), filtered to lights whose range can
/// reach within `120 HD` of the view ray and capped at [`MAX_WORLD_SPOTS`].
pub fn insert_world<'a>(
    grid: &mut LightGrid,
    spots: impl IntoIterator<Item = &'a WorldSpotLight>,
    view: &[f32; 16],
) -> crate::Result<()> {
    let mut near: Vec<(f32, &WorldSpotLight)> = Vec::new();
    for s in spots.into_iter().filter(|s| s.slot.is_none()) {
        let v = [s.position[0], s.position[1], s.position[2], 1.0];
        let px = v[0] * view[0] + v[1] * view[4] + v[2] * view[8] + view[12];
        let py = v[0] * view[1] + v[1] * view[5] + v[2] * view[9] + view[13];
        if !(px.is_finite() && py.is_finite()) {
            continue;
        }
        let d2 = px * px + py * py;
        let reach = s.distance.max(0.0) + 120.0;
        if d2 <= reach * reach {
            near.push((d2, s));
        }
    }
    if near.is_empty() {
        return Ok(());
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| stable_spot_key(a.1).cmp(&stable_spot_key(b.1))));
    near.truncate(MAX_WORLD_SPOTS);
    near.sort_by(|a, b| stable_spot_key(a.1).cmp(&stable_spot_key(b.1)));
    let list: Vec<&WorldSpotLight> = near.into_iter().map(|(_, s)| s).collect();
    insert_records(grid, &list, view)
}

/// The private grid of the spot shadow receivers: the casting `spots` after the spots `grid` already carries.
pub fn insert_casters(grid: &mut LightGrid, spots: &[WorldSpotLight], view: &[f32; 16]) -> crate::Result<()> {
    let casters: Vec<&WorldSpotLight> = spots.iter().filter(|s| s.slot.is_some()).collect();
    insert_records(grid, &casters, view)
}

/// Appends `spots` after the grid's spots (before its unit record). Spots beyond the host light buffer are WITHHELD.
fn insert_records(grid: &mut LightGrid, spots: &[&WorldSpotLight], view: &[f32; 16]) -> crate::Result<()> {
    if spots.is_empty() {
        return Ok(());
    }
    let word = u32::from_le_bytes(grid.count);
    let (d, n, s0, units) = ((word & 63) as usize, ((word >> 6) & 1023) as usize, ((word >> 16) & 255) as usize, (word >> 24) as usize);
    crate::need(grid.grid.len() == GRID_BYTES, "a one-cell grid")?;
    let pend = 16 * (7 * d + 3 * n) + SPOT_RECORD * s0;
    let used = pend + 64 * units;
    crate::need(used <= grid.data.len(), "unit records inside the grid data")?;
    let room = (T8_BYTES as usize).saturating_sub(used) / SPOT_RECORD;
    let fit = spots.len().min(room).min((GRID_BYTES / 4).saturating_sub(d + n + s0 + units)).min(255 - s0);
    for s in &spots[fit..] {
        say_once(format!("realm spot light {} WITHHELD (AUTHORED host limit: the light buffer holds {fit} more spots next to {n} points and {s0} spots)", s.label));
    }
    let spots = &spots[..fit];
    let s = spots.len();
    let mut data = Vec::with_capacity(used + s * SPOT_RECORD);
    data.extend_from_slice(&grid.data[..pend]);
    for spot in spots {
        data.extend_from_slice(&spot.record(view)?);
    }
    data.extend_from_slice(&grid.data[pend..used]);
    if data.len() < MIN_DATA_BYTES {
        data.resize(MIN_DATA_BYTES, 0);
    }
    let entry = |i: usize| u32::from_le_bytes(grid.grid[i * 4..i * 4 + 4].try_into().unwrap());
    let mut g = grid.grid.clone();
    for u in 0..units {
        let at = (d + n + s0 + s + u) * 4;
        g[at..at + 4].copy_from_slice(&(entry(d + n + s0 + u) + 4 * s as u32).to_le_bytes());
    }
    for k in s0..s0 + s {
        let at = (d + n + k) * 4;
        g[at..at + 4].copy_from_slice(&((7 * d + 3 * n + 4 * k) as u32).to_le_bytes());
    }
    *grid = LightGrid { count: ((word & !0x00ff_0000) | ((s0 + s) as u32) << 16).to_le_bytes(), grid: g, data };
    Ok(())
}

type Lookup = dyn Fn(i64) -> Result<Option<Arc<AssembledPiece>>, String>;

/// Rebuilds `sources.spots` from the spot components of the `resident` pieces (call when the resident set
/// changed). Off unless [`enable`]. `anchor`: the preset anchor of the map VFX placements (as the camp lights).
pub fn sync(resident: &[i64], assembly: &Lookup, anchor: Option<[f64; 3]>, sources: &mut MapLightSources) {
    if !enabled() {
        return;
    }
    let Some(anchor) = anchor else { return };
    sources.spots.clear();
    for &p in resident {
        let a = match assembly(p) {
            Ok(Some(a)) => a,
            Ok(None) => continue,
            Err(e) => {
                say_once(format!("realm spot lights of piece {p} WITHHELD (assembly: {e})"));
                continue;
            }
        };
        match piece_spots(p, &a, anchor) {
            Ok(list) => { sources.spots.insert(p, list); }
            Err(e) => say_once(format!("realm spot lights of piece {p} WITHHELD ({e})")),
        }
    }
}

/// The admitted spots of one piece (the camp lights' transform composition: `map_vfx::decode_assembly` over a
/// one-component stand-in row per light).
pub fn piece_spots(piece: i64, a: &AssembledPiece, anchor: [f64; 3]) -> Result<Vec<WorldSpotLight>, String> {
    let is_spot = |c: &Value| c["type"] == "SpotLightDefinitionComponent";
    let (mut rows, mut comps) = (vec![], vec![]);
    for e in a.entities.iter().filter(|e| e.row.components.iter().any(is_spot)) {
        for c in e.row.components.iter().filter(|c| is_spot(c)) {
            let mut v = e.to_value();
            v["components"] = json!([{"type": "VfxDefinitionComponent", "filename": "realm-spot.particles"}]);
            rows.push(v);
            comps.push((e.row.source.to_string(), e.row.entity.as_str().unwrap_or("").to_owned(), c.clone()));
        }
    }
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let placed = d2r_map::map_vfx::decode_assembly(&json!({ "entities": rows }), anchor).map_err(|e| format!("piece {piece} spot transforms: {e}"))?;
    if placed.len() != comps.len() {
        return Err(format!("piece {piece}: {} spot transforms for {} components", placed.len(), comps.len()));
    }
    let mut out = vec![];
    let mut slots = 0u32;
    for (p, (source, entity, c)) in placed.iter().zip(comps) {
        let name = source.rsplit('/').next().unwrap_or(&source).to_owned();
        let label = format!("{name}:{entity}");
        match spot(&label, &c, &p.world) {
            Spot::Admit(mut s) => {
                if s.slot.is_some() {
                    // Slots in source order of the casting spots; a caster beyond the host's caster views is WITHHELD.
                    if slots as usize >= CASTER_SLOTS {
                        say_once(format!("realm spot light piece {piece} {label} WITHHELD (AUTHORED host limit: shadowCaster beyond the {CASTER_SLOTS} caster views)"));
                        continue;
                    }
                    s.slot = Some(slots);
                    slots += 1;
                }
                say_once(format!("realm spot light piece {piece} {label} power {} angle {} distance {} lightMask {} -> normalized power {:.2} at ({:.2}, {:.2}, {:.2}){}",
                    c["power"], c["angle"], c["distance"], s.light_mask, s.power, s.position[0], s.position[1], s.position[2],
                    s.slot.map_or(String::new(), |k| format!(", shadow slot {k} (spot shadow receivers only)"))));
                out.push(s);
            }
            Spot::Drop => {}
            Spot::Withhold(r) => say_once(format!("realm spot light piece {piece} {label} WITHHELD ({r})")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_lights::{POINT_RECORD, UNIT_RECORD, WorldPointLight, pack};

    const IDENT: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

    fn comp(power: f64, angle: f64, shadow: bool) -> Value {
        json!({"type": "SpotLightDefinitionComponent", "color": {"x": 1.0, "y": 0.5, "z": 0.25}, "power": power, "angle": angle,
            "distance": 30.0, "attenuation": 4.0, "shadowCaster": shadow, "lightMask": 1, "diffuseContribution": 1.0, "specularContribution": 0.5})
    }

    fn world(at: [f64; 3], z: [f64; 3]) -> [[f64; 4]; 4] {
        [[1., 0., 0., 0.], [0., 1., 0., 0.], [z[0], z[1], z[2], 0.], [at[0], at[1], at[2], 1.]]
    }

    #[test]
    fn spot_record_follows_the_original_writer() {
        let Spot::Admit(s) = spot("a", &comp(65.0, 45.0, false), &world([10., 2., 20.], [0., 0., 1.])) else { panic!() };
        // 65 / (2 pi (1 - cos 22.5 deg)).
        let want = 65.0 / (std::f32::consts::TAU * (1.0 - 22.5f32.to_radians().cos()));
        assert!((s.power - want).abs() < 1e-3, "{}", s.power);
        let r = s.record(&IDENT).unwrap();
        let w = |i: usize| u32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().unwrap());
        let fl = |i: usize| f32::from_bits(w(i));
        // View-space position with the source z flip; colour times the normalized power.
        assert_eq!([fl(0), fl(1), fl(2)], [10., 2., -20.]);
        assert_eq!([fl(4), fl(5), fl(6)], [s.power, s.power * 0.5, s.power * 0.25]);
        assert_eq!((fl(7), w(8), fl(12)), (30.0, u32::MAX, 4.0));
        // Local +Z flipped to view -Z: the octahedral fold of (0, 0, -1) is (+1, +1).
        assert_eq!(w(9), 32767 | (32767 << 16));
        assert_eq!(w(10), 65535 | (32767 << 16));
        let c = (22.5f32.to_radians().cos() * 65535.0) as u32;
        assert_eq!(w(11), c | (c << 16));
        assert_eq!(fl(13), 22.5f32.to_radians().sin());
        assert_eq!((w(14), w(15)), (0, 0));
        assert_eq!(spot("b", &comp(0.0, 45.0, false), &world([0.; 3], [0., 0., 1.])), Spot::Drop);
        assert!(matches!(spot_with("c", &comp(750.0, 60.0, true), &world([0.; 3], [0., 0., 1.]), false), Spot::Withhold(_)));
        assert_eq!(spot_with("d", &comp(0.0, 60.0, true), &world([0.; 3], [0., 0., 1.]), false), Spot::Drop);
        // With the spot shadow pass a caster is admitted with a slot, and its record carries the slot.
        let Spot::Admit(mut c) = spot_with("e", &comp(750.0, 60.0, true), &world([0.; 3], [0., 0., 1.]), true) else { panic!() };
        assert_eq!((c.slot, c.light_mask), (Some(0), 1));
        c.slot = Some(2);
        assert_eq!(u32::from_le_bytes(c.record(&IDENT).unwrap()[32..36].try_into().unwrap()), 2);
    }

    #[cfg(feature = "map-shadow")]
    #[test]
    fn shadow_clip_is_the_source_reverse_infinite_cone() {
        let Spot::Admit(s) = spot_with("k", &comp(750.0, 90.0, true), &world([0.; 3], [0., 0., 1.]), true) else { panic!() };
        let clip = s.shadow_clip().unwrap();
        let at = |p: [f32; 3]| -> [f32; 4] { std::array::from_fn(|c| p[0] * clip[c] + p[1] * clip[4 + c] + p[2] * clip[8 + c] + clip[12 + c]) };
        // On the cone axis (local +Z): depth 1 / d (near 1, reverse infinite), centred.
        for d in [1.0f32, 2.0, 8.0] {
            let h = at([0., 0., d]);
            assert!(h[3] > 0.0 && (h[2] / h[3] - 1.0 / d).abs() < 1e-6 && h[0].abs() < 1e-6 && h[1].abs() < 1e-6, "{h:?}");
        }
        // Behind the light: w < 0 (clipped).
        assert!(at([0., 0., -1.])[3] < 0.0);
        // The cone edge (45 degrees) on local +X lands at x = -1 (right is local -X); +Y at y = +1.
        let cot = { let c = ((45f32.to_radians().cos() * 65535.0).floor()) / 65535.0; c / (1.0 - c * c).sqrt() };
        let h = at([4., 0., 4.]);
        assert!((h[0] / h[3] + cot).abs() < 1e-5, "{h:?}");
        let h = at([0., 4., 4.]);
        assert!((h[1] / h[3] - cot).abs() < 1e-5, "{h:?}");
        // Translation and scale of the placement do not change the cone.
        let mut w = world([3., 2., 1.], [0., 0., 5.]);
        w[0] = [2., 0., 0., 0.];
        let Spot::Admit(m) = spot_with("m", &comp(750.0, 90.0, true), &w, true) else { panic!() };
        let mc = m.shadow_clip().unwrap();
        let h: [f32; 4] = std::array::from_fn(|c| 3. * mc[c] + 2. * mc[4 + c] + 3. * mc[8 + c] + mc[12 + c]);
        assert!((h[2] / h[3] - 0.5).abs() < 1e-5, "{h:?}");
    }

    #[test]
    fn only_world_pass_casters_join_the_shared_world_grid() {
        let Spot::Admit(plain) = spot("lamp", &comp(50., 50., false), &world([1.; 3], [0., -1., 0.])) else { panic!() };
        let mut sources = crate::map_lights::MapLightSources::default();
        sources.spots.insert(1, vec![plain.clone(), WorldSpotLight { slot: Some(0), ..plain.clone() }]);
        sources.world_casters.push(WorldSpotLight { slot: Some(2), ..plain.clone() });
        let world_grid = sources.pack(&IDENT).unwrap();
        let mut expected = crate::map_lights::pack(&[], None, &IDENT).unwrap();
        insert(&mut expected, &[plain], &IDENT).unwrap();
        let switch = |key: &str| std::env::var(key).unwrap_or_else(|_| "1".into());
        let global = switch("D2R_SPOTS");
        let world = switch("D2R_WORLD_SPOTS");
        let enabled = global.trim() != "0" && world.trim() != "0";
        eprintln!("D2R_SPOTS={global:?} D2R_WORLD_SPOTS={world:?} enabled={enabled}");
        assert_eq!(world_spots_on(), enabled);
        let empty = crate::map_lights::pack(&[], None, &IDENT).unwrap();
        if enabled {
            assert_eq!(world_grid.spots(), 2);
            assert_eq!(&world_grid.data[32..36], &(-1i32).to_le_bytes());
            assert_eq!(&world_grid.data[SPOT_RECORD + 32..SPOT_RECORD + 36], &2i32.to_le_bytes());
        } else {
            assert_eq!(world_grid, empty);
        }
        let selected = std::mem::take(&mut sources.world_casters);
        let unselected = sources.pack(&IDENT).unwrap();
        assert_eq!(&unselected, if enabled { &expected } else { &empty });
        sources.world_casters = selected;
        sources.active_spot_piece = Some(1);
        assert_eq!(sources.pack(&IDENT).unwrap(), expected);
    }

    #[test]
    fn insert_puts_spots_between_points_and_unit() {
        let points: Vec<WorldPointLight> = (0..3).map(|i| {
            let d = crate::map_lights::PointLightDefinition { color: [1., 1., 1.], power: 100., radius: 10., attenuation: 4., diffuse_contribution: 1., specular_contribution: 1. };
            WorldPointLight { owner: crate::map_lights::LightOwner::Object, label: format!("p{i}"), record: crate::map_lights::point_light_record([i as f32, 0., 0.], &d).unwrap() }
        }).collect();
        let unit = crate::map_lights::player_unit_light([0., 0., 0.]);
        let base = pack(&points, Some(&unit), &IDENT).unwrap();
        let mut same = base.clone();
        insert(&mut same, &[], &IDENT).unwrap();
        assert_eq!(same, base, "no spots: the grid is unchanged");
        let spots: Vec<_> = (0..2).map(|i| match spot(&format!("s{i}"), &comp(50.0, 50.0, false), &world([i as f64, 1., 1.], [0., -1., 0.])) {
            Spot::Admit(s) => s,
            o => panic!("{o:?}"),
        }).collect();
        let mut g = base.clone();
        insert(&mut g, &spots, &IDENT).unwrap();
        let word = u32::from_le_bytes(g.count);
        assert_eq!(word, u32::from_le_bytes(base.count) | (2 << 16));
        let e = |i: usize| u32::from_le_bytes(g.grid[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!((0..6).map(e).collect::<Vec<_>>(), vec![0, 3, 6, 9, 13, 17], "points 3P, spots 9 + 4k, unit after the spots");
        let p_end = 3 * POINT_RECORD;
        assert_eq!(&g.data[..p_end], &base.data[..p_end]);
        assert_eq!(&g.data[p_end..p_end + 64], &spots[0].record(&IDENT).unwrap());
        assert_eq!(&g.data[p_end + 128..p_end + 128 + UNIT_RECORD], &base.data[p_end..p_end + UNIT_RECORD]);
        // Casters never enter the shared grid; the private grid appends them after the spots, before the unit.
        let mut caster = spots[1].clone();
        caster.slot = Some(0);
        let mut shared = g.clone();
        insert(&mut shared, std::slice::from_ref(&caster), &IDENT).unwrap();
        assert_eq!(shared, g, "a caster is not in the shared grid");
        let mut private = g.clone();
        insert_casters(&mut private, &[spots[0].clone(), caster.clone()], &IDENT).unwrap();
        let pw = u32::from_le_bytes(private.count);
        assert_eq!((pw >> 16) & 255, 3);
        let pe = |i: usize| u32::from_le_bytes(private.grid[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!((0..7).map(pe).collect::<Vec<_>>(), vec![0, 3, 6, 9, 13, 17, 21]);
        assert_eq!(&private.data[..p_end + 128], &g.data[..p_end + 128]);
        assert_eq!(&private.data[p_end + 128..p_end + 192], &caster.record(&IDENT).unwrap());
        assert_eq!(&private.data[p_end + 192..p_end + 192 + UNIT_RECORD], &base.data[p_end..p_end + UNIT_RECORD]);
        // The tiled lists keep the order: points of the tile, every spot, the unit.
        let t = crate::map_lights::tile_lights(&g, &points, &IDENT, &IDENT, [3200, 2000], false).unwrap();
        let c = u32::from_le_bytes(t.count[0..4].try_into().unwrap());
        assert_eq!((c >> 16) & 255, 2);
        assert_eq!(c >> 24, 1);
        let pl = ((c >> 6) & 1023) as usize;
        let row = |j: usize| u32::from_le_bytes(t.rows[j * 4..j * 4 + 4].try_into().unwrap());
        assert_eq!((row(pl), row(pl + 1), row(pl + 2)), (9, 13, 17));
        // Without spots the tiled output is the former one.
        let plain = crate::map_lights::tile_lights(&base, &points, &IDENT, &IDENT, [3200, 2000], false).unwrap();
        assert_eq!(u32::from_le_bytes(plain.count[0..4].try_into().unwrap()) & 0x00ff_0000, 0);
    }

    #[test]
    fn insert_world_keeps_stable_slot_order_across_small_camera_nudges() {
        let spots: Vec<WorldSpotLight> = (0..40)
            .map(|i| {
                let x = (i as f64 - 19.5) * 4.0;
                let z = if i % 2 == 0 { 2.0 } else { -2.0 };
                match spot(&format!("world_spot_{i:02}"), &comp(50.0, 60.0, false), &world([x, 8.0, z], [0.0, -1.0, 0.0])) {
                    Spot::Admit(s) => s,
                    o => panic!("{o:?}"),
                }
            })
            .collect();
        let mut view_a = IDENT;
        view_a[12] = -0.5;
        let mut view_b = IDENT;
        view_b[12] = 0.5;
        let mut ga = pack(&[], None, &view_a).unwrap();
        let mut gb = pack(&[], None, &view_b).unwrap();
        insert_world(&mut ga, spots.iter(), &view_a).unwrap();
        insert_world(&mut gb, spots.iter(), &view_b).unwrap();
        assert_eq!((ga.spots(), gb.spots()), (MAX_WORLD_SPOTS as u32, MAX_WORLD_SPOTS as u32));
        // View X shift moves every spot by +1.0 in view space; matching slots must differ by exactly +1.0 on X.
        for k in 0..MAX_WORLD_SPOTS {
            let off = k * SPOT_RECORD;
            let xa = f32::from_le_bytes(ga.data[off..off + 4].try_into().unwrap());
            let xb = f32::from_le_bytes(gb.data[off..off + 4].try_into().unwrap());
            assert!((xb - xa - 1.0).abs() < 1e-4, "slot {k} reordered across camera nudge: xa={xa} xb={xb}");
        }
    }
}
