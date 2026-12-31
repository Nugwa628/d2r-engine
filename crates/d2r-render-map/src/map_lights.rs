//! Shared Grid26 light-grid builder for the streamed map (886).
//!
//! One builder for every map light owner: effects/particles (887: Light layers
//! of map-placed VFX), objects (shrines, torches, waypoints) and the player
//! unit. Owners hand in ORIGINAL world-space records; this module only does the
//! original one-cell Update packing (same algebra as
//! `d2r_shader::light_grid_selection::pack`): world -> view*diag(1,1,-1,1)
//! position, records in submission order, t5 offsets `i*3` (float4 units),
//! t4 count word `(n << 6) | (unit << 24)`.
//!
//! Each owner produces its records, including the power, RGB and contribution
//! calculations for the 56-byte point-light path. This module never invents a light.
//! With no sources it yields the zero-count grid, which is the original state
//! of the 8 streamed windows:
//! their placed VFX (fog_20x20, mist_30x30, FogBase) have no Light layer and the
//! assembly has no Point/Spot light component (object instances: unresolved).
use crate::{Result, need};

/// Bytes of one packed point record (view position + original payload).
pub const POINT_RECORD: usize = 48;
/// Bytes of the unit (player) light record.
pub const UNIT_RECORD: usize = 64;
/// t5 holds 256 u32 offsets.
pub const GRID_BYTES: usize = 1024;
/// Minimum t8 allocation kept by the original Update path (`light_grid_selection`).
pub const MIN_DATA_BYTES: usize = 160;
/// Point lights the host light buffers are sized for (camp: 5 PointLight entities + 19
/// torches + bonfire). The original bins up to 256 entries per 32x20 tile; the viewer binds one
/// cell (CB10[13].zw = 1,1) listing every light, which gives the same per-pixel sum (each
/// point's attenuation `max(1 - (d/r)^e, 0)^2` is exactly 0 beyond its range) at a cost linear
/// in the count. AUTHORED (host limit), not a game value; the original admission budget is
/// UNRESOLVED.
pub const MAX_POINTS: usize = 128;
/// Dedicated spot-light room in the shared t8 buffer so up to 32 nearby gameplay
/// `SpotLightDefinitionComponent` entries always fit alongside `MAX_POINTS` point lights
/// (e.g. River of Flame lava/knight-statue spotlights when 64 lava point lights are active).
pub const MAX_SPOTS: usize = 32;
/// T8 bytes for [`MAX_POINTS`] point records + [`MAX_SPOTS`] spot records
/// (64 bytes each) + the unit record.
pub const T8_BYTES: u64 = (UNIT_RECORD + POINT_RECORD * MAX_POINTS + 64 * MAX_SPOTS) as u64;
/// Allocated bytes of every shared t8 (terrain, Standard, grass, lit particles): the lit particle PS binds 1024 float4.
pub const T8_ALLOC_BYTES: u64 = if T8_BYTES > 16384 { T8_BYTES } else { 16384 };
/// light1124: the original 48-byte particle light pool record of one live particle of a
/// `GeometryLight` renderer stores +00 position, +0C Light.Power * f32 bits 0x3DA2F983, +10 Light.Color *
/// that scaled power, +1C LightAttenuation.Range, +20 AttenuationSteepness * 8, +24 factors
/// 0xFFFFFFFF (pool initializer), +28 0xFFFFFFFF, +2C class byte (zero; the original class 0/2
/// from the material path flag is not read by the point shading rows). None when a value is not
/// finite or the scaled power or range is not positive (the gather rejects zero RGB).
/// The one writer of particle light records (camp fires and skill casts).
pub fn particle_light_record(pos: [f32; 3], color: [f32; 3], power: f32, range: f32, steepness: f32) -> Option<[u8; POINT_RECORD]> {
    let scaled = power * f32::from_bits(0x3DA2_F983);
    let v = [pos[0], pos[1], pos[2], scaled, color[0] * scaled, color[1] * scaled, color[2] * scaled, range, steepness * 8.0];
    if !v.iter().all(|x| x.is_finite()) || !(scaled > 0.0 && range > 0.0) {
        return None;
    }
    let mut words = [0u32; 12];
    for (i, x) in v.iter().enumerate() {
        words[i] = x.to_bits();
    }
    words[9] = u32::MAX;
    words[10] = u32::MAX;
    let mut out = [0u8; POINT_RECORD];
    for (i, w) in words.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    Some(out)
}

/// Point records that fit a bound t8 of `t8_bytes` next to the unit record (capped at [`MAX_POINTS`]
/// so [`MAX_SPOTS`] spot-light slots remain available in [`T8_BYTES`]).
pub fn points_capacity(t8_bytes: u64) -> usize {
    ((t8_bytes.saturating_sub(UNIT_RECORD as u64) / POINT_RECORD as u64) as usize).min(MAX_POINTS)
}

/// Who produced a light (for receipts; does not change packing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum LightOwner {
    Particle,
    Object,
    Unit,
}

static VFX_LIGHTING_QUALITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

/// Current VFX Lighting Quality tier (`0..=3`: Low, Medium, High, Ultra).
/// Reads `D2R_VFX_LIGHTING_QUALITY` on first access, defaulting to Ultra (3).
pub fn vfx_lighting_quality() -> d2r_quality::vfx_lighting::Tier {
    use d2r_quality::vfx_lighting::{ENV, Tier};
    use std::sync::atomic::Ordering::Relaxed;
    match VFX_LIGHTING_QUALITY.load(Relaxed) {
        u8::MAX => {
            let (tier, unknown) = Tier::from_env();
            if let Some(v) = unknown {
                println!("VFX Lighting Quality: {ENV}={v:?} ignored (low / medium / high / ultra / 0..3); Ultra");
            }
            match VFX_LIGHTING_QUALITY.compare_exchange(u8::MAX, tier.0, Relaxed, Relaxed) {
                Ok(_) => {
                    if tier != Tier::VIEWER_DEFAULT {
                        println!(
                            "VFX Lighting Quality {} ({ENV}): particle light admission budgets class0={} class2={} (host cap {})",
                            tier.word(),
                            tier.budget(d2r_quality::vfx_lighting::LightClass::Default),
                            tier.budget(d2r_quality::vfx_lighting::LightClass::Environment),
                            MAX_POINTS
                        );
                    }
                    tier
                }
                Err(existing) => Tier::from_stored(existing as i64),
            }
        }
        v => Tier::from_stored(v as i64),
    }
}

/// Live VFX Lighting Quality stored level (`0..=3`).
pub fn vfx_lighting_quality_level() -> u8 {
    vfx_lighting_quality().0
}

/// Live seam for the VFX Lighting Quality option (`0..=3`: Low, Medium, High, Ultra).
pub fn set_vfx_lighting_quality(tier: d2r_quality::vfx_lighting::Tier) {
    let tier = d2r_quality::vfx_lighting::Tier::from_stored(tier.0 as i64);
    let prev = VFX_LIGHTING_QUALITY.swap(tier.0, std::sync::atomic::Ordering::Relaxed);
    if prev != tier.0 {
        println!(
            "VFX Lighting Quality {} (live): particle light admission budgets class0={} class2={} (host cap {})",
            tier.word(),
            tier.budget(d2r_quality::vfx_lighting::LightClass::Default),
            tier.budget(d2r_quality::vfx_lighting::LightClass::Environment),
            MAX_POINTS
        );
    }
}

/// Live seam taking the raw stored level (`0..=3`).
pub fn set_vfx_lighting_quality_level(level: u8) {
    set_vfx_lighting_quality(d2r_quality::vfx_lighting::Tier::from_stored(level as i64));
}

/// Maps a particle light label to the original gather light class (class 2 for environment/object
/// lights such as camp fires and lanterns, class 0 for skill casts and other particle lights).
pub fn particle_light_class(label: &str) -> d2r_quality::vfx_lighting::LightClass {
    if label.starts_with("camp ") {
        d2r_quality::vfx_lighting::LightClass::Environment
    } else {
        d2r_quality::vfx_lighting::LightClass::Default
    }
}

/// One original world-space point record (48 bytes, position at 0..12).
#[derive(Clone, Debug)]
pub struct WorldPointLight {
    pub owner: LightOwner,
    pub label: String,
    pub record: [u8; POINT_RECORD],
}

/// Packed t4/t5/t8 payloads for one frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightGrid {
    pub count: [u8; 4],
    pub grid: Vec<u8>,
    pub data: Vec<u8>,
}
impl LightGrid {
    pub fn points(&self) -> u32 {
        (u32::from_le_bytes(self.count) >> 6) & 0x3ff
    }
    pub fn spots(&self) -> u32 {
        (u32::from_le_bytes(self.count) >> 16) & 0xff
    }
    pub fn has_unit(&self) -> bool {
        u32::from_le_bytes(self.count) & (1 << 24) != 0
    }
    /// diablo D3: decal records in the grid (t4 count bits 0..5).
    pub fn decals(&self) -> u32 {
        u32::from_le_bytes(self.count) & 63
    }
}

fn vr(view: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.; 16];
    for row in 0..4 {
        for col in 0..4 {
            // view * diag(1,1,-1,1)
            out[row * 4 + col] = view[row * 4 + col] * if col == 2 { -1. } else { 1. };
        }
    }
    out
}
fn transform(data: &mut [u8], at: usize, vr: &[f32; 16]) -> Result<()> {
    let read = |c: usize| f32::from_le_bytes(data[at + c * 4..at + c * 4 + 4].try_into().unwrap());
    let v = [read(0), read(1), read(2), 1.];
    let p: [f32; 4] = std::array::from_fn(|c| ((v[0] * vr[c] + v[1] * vr[4 + c]) + v[2] * vr[8 + c]) + v[3] * vr[12 + c]);
    need(p.iter().all(|v| v.is_finite()) && p[3] != 0., "finite homogeneous light position")?;
    for c in 0..3 {
        data[at + c * 4..at + c * 4 + 4].copy_from_slice(&(p[c] / p[3]).to_bits().to_le_bytes());
    }
    Ok(())
}

/// Original one-cell packing of `points` (+ optional unit record) for `view`
/// (row-vector camera view BEFORE the diag(1,1,-1,1) source flip).
pub fn pack(points: &[WorldPointLight], unit: Option<&[u8; UNIT_RECORD]>, view: &[f32; 16]) -> Result<LightGrid> {
    pack_decals(&[], points, unit, view)
}

/// diablo D3 (monfx decal plan): bytes of one legacy decal record (`d2r_particles::decal`).
pub const DECAL_RECORD: usize = 112;
/// t4 count bits 0..5 (SOURCE, cs_light_bin_c packed count fields 6 / 10 / 8 / 8, saturation 63).
pub const MAX_DECALS: usize = 63;
/// t8 bytes when the grid also carries [`MAX_DECALS`] decal records (receivers that bind decals size t8 by this).
pub const T8_BYTES_DECALS: u64 = T8_BYTES + (DECAL_RECORD * MAX_DECALS) as u64;

/// diablo D3: the attachment matrix the legacy decal update composes into its record
/// (`d2r_particles::decal::write_record`). HYPOTHESIS (decal plan item 1): the original callback's context
/// carries world -> view; the gather copies legacy decal records verbatim, and this grid's view-space points use the
/// same `view * diag(1,1,-1,1)`. UNRESOLVED until captured.
pub fn decal_attachment(view: &[f32; 16]) -> [[f32; 4]; 4] {
    let m = vr(view);
    std::array::from_fn(|r| std::array::from_fn(|c| m[r * 4 + c]))
}

/// diablo D3: one-cell packing with decal records first (SOURCE category order of cs_light_bin_c: decal 7 float4,
/// point 3, Spot 4, unit 4). Decal i at t8 float4 base 7i, points at 7D + 3i, the unit after them; t4 count
/// `D | (n << 6) | (unit << 24)`. Decal records are copied verbatim (SOURCE: the gather copies legacy records as is);
/// they were written with [`decal_attachment`]. D == 0 yields exactly the bytes of the point-only packing.
pub fn pack_decals(
    decals: &[[u8; DECAL_RECORD]],
    points: &[WorldPointLight],
    unit: Option<&[u8; UNIT_RECORD]>,
    view: &[f32; 16],
) -> Result<LightGrid> {
    let d = decals.len();
    let n = points.len();
    need(d <= MAX_DECALS, "at most 63 decals (t4 count bits 0..5)")?;
    need(d + n + unit.is_some() as usize <= GRID_BYTES / 4, "at most 256 grid entries")?;
    let vr = vr(view);
    let base = d * DECAL_RECORD;
    let used = base + n * POINT_RECORD + unit.map_or(0, |_| UNIT_RECORD);
    let mut data = vec![0u8; used.max(MIN_DATA_BYTES)];
    let mut grid = vec![0u8; GRID_BYTES];
    for (i, r) in decals.iter().enumerate() {
        data[i * DECAL_RECORD..(i + 1) * DECAL_RECORD].copy_from_slice(r);
        grid[i * 4..i * 4 + 4].copy_from_slice(&((i * 7) as u32).to_le_bytes());
    }
    for (i, p) in points.iter().enumerate() {
        let at = base + i * POINT_RECORD;
        data[at..at + POINT_RECORD].copy_from_slice(&p.record);
        transform(&mut data, at, &vr)?;
        grid[(d + i) * 4..(d + i) * 4 + 4].copy_from_slice(&((7 * d + i * 3) as u32).to_le_bytes());
    }
    if let Some(u) = unit {
        let at = base + n * POINT_RECORD;
        data[at..at + UNIT_RECORD].copy_from_slice(u);
        transform(&mut data, at, &vr)?;
        transform(&mut data, at + 32, &vr)?;
        grid[(d + n) * 4..(d + n) * 4 + 4].copy_from_slice(&((7 * d + n * 3) as u32).to_le_bytes());
    }
    let count = d as u32 | ((n as u32) << 6) | if unit.is_some() { 1 << 24 } else { 0 };
    Ok(LightGrid { count: count.to_le_bytes(), grid, data })
}

/// Player unit light record (64-byte GPU form, world positions; `pack` transforms offsets 0/32 by
/// the view). Original values (EMULATED + CPU; STATIC):
/// power playerUnitLightPower 2000 * 1/4pi = 159.154938, RGB white * power,
/// range 26 * distanceScaler 1.333 = 34.657997, shadow slot -1 outdoors (indoor flag 0: no point
/// shadow), attenuation 5.5, contributions u16 65535 (diffuse) | 43646 (specular) << 16; light at the
/// unit ground point + (0, 8, 0), specular position light + (0, 12, 0) = ground + (0, 20, 0).
/// Base class, no item/state radius bonus (UNRESOLVED for other characters).
pub fn player_unit_light(ground: [f32; 3]) -> [u8; UNIT_RECORD] {
    let power = 159.154_94f32;
    let words: [u32; 16] = [
        ground[0].to_bits(), (ground[1] + 8.).to_bits(), ground[2].to_bits(), power.to_bits(),
        power.to_bits(), power.to_bits(), power.to_bits(), crate::player_light::range().to_bits(), // = 34.657997 without stat 89
        ground[0].to_bits(), (ground[1] + 20.).to_bits(), ground[2].to_bits(), u32::MAX,
        5.5f32.to_bits(), 0xaa7e_ffff, 0, 0,
    ];
    let mut out = [0u8; UNIT_RECORD];
    for (i, w) in words.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// Original point-light definition fields (PointLightDefinitionComponent, 952g contract):
/// colour RGB, power, radius (world HD units), attenuation exponent, diffuse / specular
/// contribution (0..1).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PointLightDefinition {
    pub color: [f32; 3],
    pub power: f32,
    pub radius: f32,
    pub attenuation: f32,
    pub diffuse_contribution: f32,
    pub specular_contribution: f32,
}
/// The 48-byte world point record of a definition at `position` (world, Y up), the
/// definition -> Point56 writer of the 952g contract restricted to packed bytes 0..48:
/// +0x0C power * 0x3DA2F983 (1/4pi), +0x10..0x1C RGB = that scaled power * each colour
/// (separate f32 multiplies), +0x1C radius and +0x20 attenuation raw, +0x24/+0x26 u16
/// contributions (clamp 0..1, * 65535, truncate), +0x28 = -1, +0x2C = 0. The lightMask
/// (+0x34) lies outside the packed record. Flicker or animation is the producer's: re-make
/// the record per frame; [`MapLightSources::pack`] re-uploads changed bytes.
pub fn point_light_record(position: [f32; 3], d: &PointLightDefinition) -> Result<[u8; POINT_RECORD]> {
    let all = [position[0], position[1], position[2], d.power, d.radius, d.attenuation, d.diffuse_contribution, d.specular_contribution, d.color[0], d.color[1], d.color[2]];
    need(all.iter().all(|v| v.is_finite()), "finite point-light definition")?;
    let scaled = d.power * f32::from_bits(0x3da2_f983);
    let u16c = |x: f32| (x.clamp(0., 1.) * 65535.) as i32 as u32 & 0xffff;
    let words: [u32; 12] = [
        position[0].to_bits(), position[1].to_bits(), position[2].to_bits(), scaled.to_bits(),
        (scaled * d.color[0]).to_bits(), (scaled * d.color[1]).to_bits(), (scaled * d.color[2]).to_bits(), d.radius.to_bits(),
        d.attenuation.to_bits(), u16c(d.diffuse_contribution) | u16c(d.specular_contribution) << 16, u32::MAX, 0,
    ];
    let mut out = [0u8; POINT_RECORD];
    for (i, w) in words.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    Ok(out)
}

/// 1124 DIAGNOSTIC (`D2R_LIGHT_TEST=x,y,z,n,ring`): n point records on a ring of radius
/// `ring` around world (x, y + 8, z), each with the player unit light's original photometry
/// (playerUnitLightPower 2000, white, range 34.657997, attenuation 5.5, specular 43646/65535).
/// Positions are AUTHORED test placements; never on unless the variable is set.
pub fn diagnostic_ring(v: &str) -> Result<Vec<WorldPointLight>> {
    let f: Vec<f32> = v.split(',').map(|x| x.trim().parse::<f32>()).collect::<std::result::Result<_, _>>().map_err(|_| crate::Error::Invalid(format!("D2R_LIGHT_TEST={v}: x,y,z,n,ring")))?;
    need(f.len() == 5 && f.iter().all(|x| x.is_finite()) && f[3] >= 1. && f[3] <= 255., "D2R_LIGHT_TEST: x,y,z,n (1..255),ring")?;
    let d = PointLightDefinition { color: [1., 1., 1.], power: 2000., radius: 34.657_997, attenuation: 5.5, diffuse_contribution: 1., specular_contribution: 43646. / 65535. };
    let n = f[3] as usize;
    (0..n)
        .map(|k| {
            let a = k as f32 / n as f32 * std::f32::consts::TAU;
            let pos = [f[0] + f[4] * a.cos(), f[1] + 8., f[2] + f[4] * a.sin()];
            Ok(WorldPointLight { owner: LightOwner::Object, label: format!("DIAGNOSTIC-{k}"), record: point_light_record(pos, &d)? })
        })
        .collect()
}

/// Priority tier for dynamic point-light scheduling when visible lights compete for `MAX_POINTS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LightPriorityClass {
    /// Static world/preset accent lights (`camp piece`, `camp obj`).
    StaticWorld,
    /// Environmental fires, torches, braziers, campfires, waypoints, and lanterns.
    FireAndTorch,
    /// Interactive objects: shrines, portals, Cairn Stones, hovered exit warps.
    Interactive,
    /// Active gameplay skill casts (Fireball, Meteor, Frozen Orb, Lightning, Blessed Hammer, auras, Warlock spells).
    SpellCast,
}

impl LightPriorityClass {
    /// Classifies a point light from its owner and label.
    pub fn classify(owner: LightOwner, label: &str) -> Self {
        if label.starts_with("cast ") {
            Self::SpellCast
        } else if label.starts_with("warplight")
            || label.starts_with("objfx light ")
            || label.starts_with("serverobj ")
        {
            Self::Interactive
        } else if label.starts_with("camp fire ") || label.starts_with("camp lightonly ") {
            Self::FireAndTorch
        } else if owner == LightOwner::Particle {
            Self::FireAndTorch
        } else {
            Self::StaticWorld
        }
    }

    /// Priority weight multiplier favoring near-hero transient gameplay lights over distant static accents.
    pub fn weight(self) -> f32 {
        match self {
            Self::StaticWorld => 1.0,
            Self::FireAndTorch => 1.25,
            Self::Interactive => 1.8,
            Self::SpellCast => 2.5,
        }
    }
}

/// Hysteresis multiplier granted to lights that held a slot on the previous frame to suppress slot thrashing.
pub const LIGHT_RETAIN_HYSTERESIS: f32 = 1.12;
/// Outer fraction of the active eviction horizon over which lights smoothly attenuate toward zero.
pub const LIGHT_EDGE_FADE_START: f32 = 0.85;

/// Reads world-space XYZ position from a packed 48-byte point record.
pub fn light_record_position(record: &[u8; POINT_RECORD]) -> [f32; 3] {
    [
        f32::from_le_bytes(record[0..4].try_into().unwrap()),
        f32::from_le_bytes(record[4..8].try_into().unwrap()),
        f32::from_le_bytes(record[8..12].try_into().unwrap()),
    ]
}

/// Reads scaled power (`power / (4 * pi)`) from a packed 48-byte point record.
pub fn light_record_scaled_power(record: &[u8; POINT_RECORD]) -> f32 {
    f32::from_le_bytes(record[12..16].try_into().unwrap())
}

/// Reads attenuation range (radius) from a packed 48-byte point record.
pub fn light_record_range(record: &[u8; POINT_RECORD]) -> f32 {
    f32::from_le_bytes(record[28..32].try_into().unwrap())
}

/// Scales a packed 48-byte point record's power and RGB intensity in-place by `factor` (clamped to `[0.0, 1.0]`).
pub fn scale_point_record_intensity(record: &mut [u8; POINT_RECORD], factor: f32) {
    let f = if factor.is_finite() { factor.clamp(0.0, 1.0) } else { 0.0 };
    if (f - 1.0).abs() <= f32::EPSILON {
        return;
    }
    for word in 3..7 {
        let v = f32::from_le_bytes(record[word * 4..word * 4 + 4].try_into().unwrap());
        let scaled = if v.is_finite() { v * f } else { 0.0 };
        record[word * 4..word * 4 + 4].copy_from_slice(&scaled.to_bits().to_le_bytes());
    }
}

/// Distance from `anchor` to `pos`, or `f32::INFINITY` if non-finite.
fn anchor_distance(pos: [f32; 3], anchor: [f32; 3]) -> f32 {
    let dx = pos[0] - anchor[0];
    let dy = pos[1] - anchor[1];
    let dz = pos[2] - anchor[2];
    let d2 = dx * dx + dy * dy + dz * dz;
    if d2.is_finite() { d2.sqrt() } else { f32::INFINITY }
}

/// Deterministic distance + intensity priority score anchored to `anchor` (hero / camera focus).
/// Returns `0.0` for non-finite or non-positive lights.
pub fn point_light_priority_score(light: &WorldPointLight, anchor: [f32; 3], retained: bool) -> f32 {
    let pos = light_record_position(&light.record);
    let power = light_record_scaled_power(&light.record);
    let range = light_record_range(&light.record);
    if !pos.iter().all(|v| v.is_finite())
        || !anchor.iter().all(|v| v.is_finite())
        || !power.is_finite()
        || !range.is_finite()
        || !(power > 0.0 && range > 0.0)
    {
        return 0.0;
    }
    let dist = anchor_distance(pos, anchor);
    if !dist.is_finite() {
        return 0.0;
    }
    let effective_dist = (dist - range * 0.5).max(0.0);
    let atten = 1.0 / (1.0 + 0.01 * effective_dist * effective_dist);
    let intensity = (power * (1.0 + range * 0.05)).sqrt();
    let class_w = LightPriorityClass::classify(light.owner, &light.label).weight();
    let hyst = if retained { LIGHT_RETAIN_HYSTERESIS } else { 1.0 };
    let score = intensity * atten * class_w * hyst;
    if score.is_finite() { score } else { 0.0 }
}

/// Smooth fade-out factor in `[0.0, 1.0]` as a light's effective distance approaches an eviction `horizon`.
/// Lights overlapping the anchor (`dist <= range`) or inside `horizon * LIGHT_EDGE_FADE_START` stay at `1.0`.
pub fn smooth_edge_fade_factor(dist: f32, range: f32, horizon: f32) -> f32 {
    if !dist.is_finite() || !range.is_finite() || !horizon.is_finite() || horizon <= 0.0 {
        return 1.0;
    }
    if dist <= range {
        return 1.0;
    }
    let effective = (dist - range * 0.5).max(0.0);
    let start = horizon * LIGHT_EDGE_FADE_START;
    if effective <= start || horizon <= start {
        return 1.0;
    }
    let t = ((effective - start) / (horizon - start)).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    (1.0 - smooth).clamp(0.0, 1.0)
}

fn stable_point_light_key(light: &WorldPointLight) -> (&str, u8, [i64; 3]) {
    let owner_ord = match light.owner {
        LightOwner::Particle => 0,
        LightOwner::Object => 1,
        LightOwner::Unit => 2,
    };
    let pos = light_record_position(&light.record);
    let q = |v: f32| if v.is_finite() { (v * 4.0).round() as i64 } else { i64::MAX };
    (&light.label, owner_ord, [q(pos[0]), q(pos[1]), q(pos[2])])
}

/// Light sources of the drawn streamed windows, gathered from their owners.
#[derive(Default)]
pub struct MapLightSources {
    pub points: Vec<WorldPointLight>,
    pub unit: Option<[u8; UNIT_RECORD]>,
    /// Owner census for receipts (owner, evidence).
    pub census: Vec<(String, String)>,
    /// Lights not carried, (label, reason); each was printed once as
    /// `906 light <label> WITHHELD (<reason>)`.
    pub withheld: Vec<(String, String)>,
    /// Authored spot lights (front-end stages only, `spot_lights`; empty elsewhere).
    pub spots: std::collections::BTreeMap<i64, Vec<crate::spot_lights::WorldSpotLight>>,
    pub active_spot_piece: Option<i64>,
    /// The casting spots of the world spot shadow pass this frame (slot = CB6 slot = t72
    /// layer), set by the scene's world spot pass; packed after the non-casting world spots.
    pub world_casters: Vec<crate::spot_lights::WorldSpotLight>,
    /// Labels of point lights active on the previous scheduled frame (hysteresis anti-thrashing).
    prev_active_labels: std::collections::BTreeSet<String>,
}
impl MapLightSources {
    /// Census of the 8 streamed Blood Moor windows (CPU evidence, 887 + assembly).
    pub fn streamed_blood_moor() -> Self {
        let mut s = Self::streamed_blood_moor_census();
        if let Ok(v) = std::env::var("D2R_LIGHT_TEST") {
            match diagnostic_ring(&v) {
                Ok(lights) => {
                    for l in lights {
                        println!("906 light {} admitted (DIAGNOSTIC D2R_LIGHT_TEST: player-light photometry, AUTHORED ring position)", l.label);
                        s.admit_point(l, T8_BYTES);
                    }
                }
                Err(e) => println!("906 light DIAGNOSTIC D2R_LIGHT_TEST ignored: {e}"),
            }
        }
        s
    }
    fn streamed_blood_moor_census() -> Self {
        Self {
            points: vec![],
            unit: None,
            withheld: vec![],
            spots: Default::default(),
            active_spot_piece: None,
            world_casters: vec![],
            prev_active_labels: Default::default(),
            census: vec![
                ("particles 887".into(), "25 placed VFX (fog_20x20 x11, mist_30x30 x11, FogBase x3): probe layers Root/EventMultiplier only, no Light layer".into()),
                ("map presets".into(), "region-5 assembly: no PointLight/SpotLight definition components".into()),
                ("objects".into(), "2 shrines (id 81) in window 240-32: object light records UNRESOLVED (objects owner)".into()),
                ("player unit".into(), "player unit light at the camera focus (set per frame by the host); SourceBank45 unit-light flag ON for terrain/Standard".into()),
            ],
        }
    }
    /// Records a light the original structure cannot carry (prints and counts it).
    pub fn withhold(&mut self, label: &str, reason: &str) {
        println!("906 light {label} WITHHELD ({reason})");
        self.withheld.push((label.to_string(), reason.to_string()));
    }
    /// Adds a point light if the active VFX Lighting Quality budget (for `LightOwner::Particle`)
    /// and the bound t8 (`t8_bytes`, the smallest light buffer of the passes that read the grid)
    /// allow it. Returns whether it was added.
    pub fn admit_point(&mut self, light: WorldPointLight, t8_bytes: u64) -> bool {
        self.admit_point_with_vfx_lighting(light, t8_bytes, vfx_lighting_quality())
    }

    /// [`Self::admit_point`] with an explicit VFX Lighting Quality tier (used by tests and callers
    /// verifying per-tier admission rules without mutating process-wide state).
    pub fn admit_point_with_vfx_lighting(
        &mut self,
        light: WorldPointLight,
        t8_bytes: u64,
        vfx_lighting: d2r_quality::vfx_lighting::Tier,
    ) -> bool {
        if light.owner == LightOwner::Particle {
            let budget = vfx_lighting.budget(particle_light_class(&light.label));
            let particle_count = self.points.iter().filter(|p| p.owner == LightOwner::Particle).count();
            if particle_count >= budget {
                return false;
            }
        }
        let cap = points_capacity(t8_bytes).min(GRID_BYTES / 4 - 1);
        if self.points.len() < cap {
            self.points.push(light);
            true
        } else {
            let reason = format!("AUTHORED host limit: light buffers hold {cap} point records next to the unit light (t8 {t8_bytes} B)");
            self.withhold(&light.label, &reason);
            false
        }
    }
    /// Clears every transient and world light slot (used on act transition / scene teardown so no stale
    /// lights survive across level loads or spell expiry).
    pub fn clear_all(&mut self) {
        self.points.clear();
        self.unit = None;
        self.spots.clear();
        self.active_spot_piece = None;
        self.world_casters.clear();
        self.prev_active_labels.clear();
    }
    /// Clears all non-diagnostic point lights and hysteresis memory.
    pub fn clear_dynamic(&mut self) {
        self.points.retain(|l| l.label.starts_with("DIAGNOSTIC-"));
        self.prev_active_labels.clear();
    }
    /// Priority-sorted, hysteresis-stabilized point-light selection anchored to `anchor` (hero / camera focus).
    ///
    /// Replaces non-diagnostic point lights with the highest-priority visible candidates up to `points_capacity(t8_bytes)`,
    /// honoring `vfx_lighting` per-class budgets and smoothly fading lights near the eviction horizon when candidates
    /// exceed capacity. Returns the count of evicted overflow candidates.
    pub fn schedule_frame_lights(
        &mut self,
        candidates: Vec<WorldPointLight>,
        anchor: [f32; 3],
        t8_bytes: u64,
        vfx_lighting: d2r_quality::vfx_lighting::Tier,
    ) -> usize {
        let cap = points_capacity(t8_bytes).min(GRID_BYTES / 4 - 1);
        let mut selected: Vec<WorldPointLight> = self
            .points
            .drain(..)
            .filter(|l| l.label.starts_with("DIAGNOSTIC-"))
            .take(cap)
            .collect();
        let diag_count = selected.len();
        let mut scored: Vec<(f32, f32, f32, WorldPointLight)> = candidates
            .into_iter()
            .filter_map(|light| {
                let retained = self.prev_active_labels.contains(&light.label);
                let score = point_light_priority_score(&light, anchor, retained);
                if !(score > 0.0) {
                    return None;
                }
                let pos = light_record_position(&light.record);
                let dist = anchor_distance(pos, anchor);
                let range = light_record_range(&light.record);
                Some((score, dist, range, light))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.3.label.cmp(&b.3.label)));

        let mut particle_count = selected.iter().filter(|p| p.owner == LightOwner::Particle).count();
        let mut eligible: Vec<(f32, f32, WorldPointLight)> = Vec::with_capacity(scored.len());
        for (_, dist, range, light) in scored {
            if light.owner == LightOwner::Particle {
                let budget = vfx_lighting.budget(particle_light_class(&light.label));
                if particle_count >= budget {
                    continue;
                }
                particle_count += 1;
            }
            eligible.push((dist, range, light));
        }

        let room = cap.saturating_sub(selected.len());
        let evicted = eligible.len().saturating_sub(room);
        let horizon = if evicted > 0 && room > 0 {
            eligible[..room]
                .iter()
                .map(|(dist, range, _)| (dist - range * 0.5).max(0.0))
                .fold(0.0f32, f32::max)
                .max(1.0)
        } else {
            0.0
        };

        let mut next_active = std::collections::BTreeSet::new();
        for (dist, range, mut light) in eligible.into_iter().take(room) {
            if evicted > 0 && horizon > 0.0 {
                let fade = smooth_edge_fade_factor(dist, range, horizon);
                if fade < 1.0 {
                    scale_point_record_intensity(&mut light.record, fade);
                }
            }
            next_active.insert(light.label.clone());
            selected.push(light);
        }
        // Keep admitted slot order invariant to flickering power so t5 tile rows stay stable.
        selected[diag_count..].sort_by(|a, b| stable_point_light_key(a).cmp(&stable_point_light_key(b)));
        self.points = selected;
        self.prev_active_labels = next_active;
        evicted
    }
    /// Each front-end piece numbers its own shadow slots from zero.
    pub fn active_spots(&self) -> &[crate::spot_lights::WorldSpotLight] {
        self.active_spot_piece.and_then(|piece| self.spots.get(&piece)).map_or(&[], Vec::as_slice)
    }
    pub fn pack(&self, view: &[f32; 16]) -> Result<LightGrid> {
        // perf sprint DIAGNOSTIC: `D2R_LIGHT_CAP=N` keeps the first N point lights (cost of the
        // one-cell light list per lit pixel); a line whenever the admitted count changes.
        static CAP: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        static LAST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
        let cap = *CAP.get_or_init(|| std::env::var("D2R_LIGHT_CAP").ok().and_then(|v| v.parse().ok()));
        let n = cap.map_or(self.points.len(), |c| c.min(self.points.len()));
        if LAST.swap(self.points.len() << 8 | n, std::sync::atomic::Ordering::Relaxed) != self.points.len() << 8 | n {
            println!("perf LIGHTS {} point lights admitted, {} packed into the one cell (unit light {})", self.points.len(), n, self.unit.is_some());
        }
        let mut grid = pack(&self.points[..n], self.unit.as_ref(), view)?;
        if self.active_spot_piece.is_some() {
            crate::spot_lights::insert(&mut grid, self.active_spots(), view)?; // Front-end stage piece
        } else if crate::spot_lights::world_spots_on() && !self.spots.is_empty() {
            crate::spot_lights::insert_world(&mut grid, self.spots.values().flatten(), view)?; // Gameplay world non-casting spotlights
            crate::spot_lights::insert_casters(&mut grid, &self.world_casters, view)?; // World spot shadow pass
        }
        Ok(grid)
    }
}

// ------------------------------------------------------------------ perf: light tiles ----
/// Tiles of the light grid (the game's CB10[13].zw, STATIC, `d2r_map::bank_template::GAME_LIGHT_GRID`).
pub const TILES: [u32; 2] = d2r_map::bank_template::GAME_LIGHT_GRID;
pub const TILE_COUNT: usize = (TILES[0] * TILES[1]) as usize;
/// T4 / t5 bytes of the tiled grid (one count word and one 1024-byte row per tile).
pub const TILED_T4_BYTES: u64 = (TILE_COUNT * 4) as u64;
pub const TILED_T5_BYTES: u64 = (TILE_COUNT * GRID_BYTES) as u64;
/// Pixels a light's screen bound is widened by (sub-pixel jitter of the AA passes, f32 rounding of
/// the PS tile index). AUTHORED host margin; a wider bound only lists a light in tiles where it adds zeros.
pub const TILE_PAD_PX: f32 = 4.0;

/// Whether the viewer lists lights per screen tile (default ON; `D2R_LIGHT_TILES=0` = the former
/// one cell with every light). The first call fixes the mode and sets the CB10[13].zw the bank setters write,
/// so call it before the first bank is built. Only the map viewer calls it: every other program keeps one cell.
pub fn tiles() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_LIGHT_TILES").map_or(true, |v| v != "0");
        if on {
            d2r_map::bank_template::set_viewer_light_grid(TILES);
        }
        println!(
            "perf TILES light grid: {}",
            if on { "32 x 20 screen tiles (the game's CB10[13].zw), CPU-binned range spheres; D2R_LIGHT_TILES=0 = one cell" } else { "one cell with every light (D2R_LIGHT_TILES=0)" }
        );
        on
    })
}

/// Per-tile light lists of one frame (t4 count words, t5 rows; t8 is the one-cell pack's data).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TiledLights {
    /// `TILE_COUNT` count words: `(points in the tile << 6) | unit bits` of the one-cell word.
    pub count: Vec<u8>,
    /// `TILE_COUNT` rows of 256 u32 offsets into t8 (float4 units): the tile's points in submission
    /// order, then the unit entry. Bytes after a row's entries are zero and unread.
    pub rows: Vec<u8>,
    /// Entries of each row that the shader can read (points + unit).
    pub used: Vec<u16>,
    /// Largest point count of a tile, and the sum over all tiles (receipt / log).
    pub max_points: u32,
    pub sum_points: u32,
}

/// Reuse `TileScratch` + double-buffered `TiledLights` across frames
/// (zero 655 KiB alloc/memset/memcmp + 640 Vec allocs per frame). Off: `D2R_LIGHT_TILE_SCRATCH=0`.
pub fn light_tile_scratch_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_LIGHT_TILE_SCRATCH").map_or(true, |v| v.trim() != "0"))
}

/// Reusable per-frame scratch for [`tile_into`] / [`tile_decals_into`].
#[derive(Default)]
pub struct TileScratch {
    decal_lists: Vec<Vec<u32>>,
    lists: Vec<Vec<u32>>,
    spot_lists: Vec<Vec<u32>>,
}

impl TiledLights {
    /// Allocate an empty zeroed tile buffer sized for [`TILE_COUNT`].
    pub fn empty() -> Self {
        Self {
            count: vec![0; TILE_COUNT * 4],
            rows: vec![0; TILE_COUNT * GRID_BYTES],
            used: vec![0; TILE_COUNT],
            max_points: 0,
            sum_points: 0,
        }
    }

    /// Compare only `count`, `used`, and the active `used[t] * 4` bytes of each tile row
    /// (identical semantics to `PartialEq` on zero-padded `TiledLights`, without scanning
    /// ~640 KiB of unused trailing zeroes every frame).
    pub fn eq_used(&self, other: &Self) -> bool {
        if self.max_points != other.max_points
            || self.sum_points != other.sum_points
            || self.count != other.count
            || self.used != other.used
        {
            return false;
        }
        for t in 0..self.used.len() {
            let len = self.used[t] as usize * 4;
            if len != 0 {
                let at = t * GRID_BYTES;
                if self.rows[at..at + len] != other.rows[at..at + len] {
                    return false;
                }
            }
        }
        true
    }
}

/// Reject false-positive corner tiles of point-light spheres using conservative diagonal
/// clip-space separating planes when `planes` tiling is enabled (`D2R_LIGHT_TILE_CORNERS=0`
/// restores the axis-aligned rectangle path).
pub fn light_tile_corners_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_LIGHT_TILE_CORNERS").map_or(true, |v| v.trim() != "0"))
}

/// Pixel-space slopes `tan(theta)` for the 6 diagonal direction pairs (`+-22.5`, `+-45`, `+-67.5` deg)
/// that together with the 4 axis-aligned tile planes form a conservative 16-gon around each projected
/// light sphere.
const CORNER_DIAG_COUNT: usize = 6;
const CORNER_DIAG_SLOPES: [f64; CORNER_DIAG_COUNT] = [
    std::f64::consts::SQRT_2 - 1.0,
    1.0,
    std::f64::consts::SQRT_2 + 1.0,
    -(std::f64::consts::SQRT_2 - 1.0),
    -1.0,
    -(std::f64::consts::SQRT_2 + 1.0),
];

/// Precomputed per-frame data for one diagonal separating-plane family `u + beta * v = const`
/// (equivalent to pixel-space `sx + slope * sy = const`).
struct CornerDiag {
    slope: f64,
    beta: f64,
    /// World-space linear part `A = col0(vp) + beta * col1(vp)` of `clip_x + beta * clip_y`.
    a: [f64; 3],
    /// `dot(A, col3(vp))`.
    ab: f64,
    /// `||A x col3(vp)||^2 >= 0` (Lagrange identity for `||A||^2 ||B||^2 - (A . B)^2`).
    ab_cross2: f64,
}

/// Per-frame hoisted clip-space diagonal separating planes for conservative corner-tile rejection.
///
/// Under the existing world-space range sphere `||Q - pos||_2 <= r`, any visible point `Q` has
/// `clip_w(Q) > 0` and NDC `(u, v) = (clip_x(Q)/clip_w(Q), clip_y(Q)/clip_w(Q))`. Whenever the
/// sphere lies strictly in front of the `clip_w = 0` plane (`clip_w(pos) > r * ||col3(vp)||_2`),
/// the quadratic `(s_c - m * w_c)^2 = r^2 * ||A - m * B||_2^2` has exact roots `m_min <= m_max`
/// proving `m_min <= u(Q) + beta * v(Q) <= m_max` for every `Q` in the sphere with `clip_w(Q) > 0`.
/// Converting `[m_min, m_max]` to pixel-space bounds on `sx + slope * sy` clips each tile row
/// analytically against tile bounds widened by `TILE_PAD_PX`.
struct CornerClipGrid {
    vp_x: [f64; 4],
    vp_y: [f64; 4],
    vp_w: [f64; 4],
    bb: f64,
    len_w: f64,
    half_w: f64,
    ch: f64,
    inv_cw: f64,
    diags: [CornerDiag; CORNER_DIAG_COUNT],
}

impl CornerClipGrid {
    fn new(view: &[f32; 16], projection: &[f32; 16], extent: [u32; 2], stretch: f32) -> Option<Self> {
        if extent[0] == 0 || extent[1] == 0 || !stretch.is_finite() || stretch <= 1e-6 {
            return None;
        }
        if !view.iter().all(|v| v.is_finite()) || !projection.iter().all(|v| v.is_finite()) {
            return None;
        }
        let col = |c: usize| -> [f64; 4] {
            std::array::from_fn(|r| (0..4).map(|k| view[r * 4 + k] as f64 * projection[k * 4 + c] as f64).sum())
        };
        let vp_x = col(0);
        let vp_y = col(1);
        let vp_w = col(3);
        if !vp_x.iter().chain(&vp_y).chain(&vp_w).all(|v| v.is_finite()) {
            return None;
        }
        let bb = vp_w[0] * vp_w[0] + vp_w[1] * vp_w[1] + vp_w[2] * vp_w[2];
        let len_w = bb.sqrt();
        if !bb.is_finite() || !len_w.is_finite() {
            return None;
        }
        let w = extent[0] as f64;
        let h = extent[1] as f64;
        let [tw, th] = TILES.map(|v| v as f64);
        let cw = w / tw;
        let ch = h / th;
        let inv_cw = 1.0 / cw;
        let aspect_inv = h / w;
        if !(cw > 0.0 && ch > 0.0 && inv_cw.is_finite() && aspect_inv.is_finite()) {
            return None;
        }
        let mut ok = true;
        let diags = std::array::from_fn(|k| {
            let slope = CORNER_DIAG_SLOPES[k];
            let beta = -slope * aspect_inv;
            let a = [vp_x[0] + beta * vp_y[0], vp_x[1] + beta * vp_y[1], vp_x[2] + beta * vp_y[2]];
            let ab = a[0] * vp_w[0] + a[1] * vp_w[1] + a[2] * vp_w[2];
            let cx = a[1] * vp_w[2] - a[2] * vp_w[1];
            let cy = a[2] * vp_w[0] - a[0] * vp_w[2];
            let cz = a[0] * vp_w[1] - a[1] * vp_w[0];
            let ab_cross2 = cx * cx + cy * cy + cz * cz;
            if !(beta.is_finite() && a.iter().all(|v| v.is_finite()) && ab.is_finite() && ab_cross2.is_finite()) {
                ok = false;
            }
            CornerDiag { slope, beta, a, ab, ab_cross2 }
        });
        ok.then_some(Self {
            vp_x,
            vp_y,
            vp_w,
            bb,
            len_w,
            half_w: 0.5 * w,
            ch,
            inv_cw,
            diags,
        })
    }

    /// Pushes `light_index` into every tile in `(x0..=x1, y0..=y1)` not separated from the light's
    /// world sphere `(pos, r)` by any diagonal halfspace. Returns `false` without mutating `lists`
    /// when the sphere cannot be safely bounded, so the caller falls back to the rectangle.
    #[allow(clippy::too_many_arguments)]
    fn push_point(
        &self,
        lists: &mut [Vec<u32>],
        tw: usize,
        light_index: u32,
        pos: [f32; 3],
        r: f32,
        x0: usize,
        x1: usize,
        y0: usize,
        y1: usize,
    ) -> bool {
        if !r.is_finite() || r < 0.0 || !pos.iter().all(|v| v.is_finite()) {
            return false;
        }
        let (px, py, pz) = (pos[0] as f64, pos[1] as f64, pos[2] as f64);
        let cc_x = px * self.vp_x[0] + py * self.vp_x[1] + pz * self.vp_x[2] + self.vp_x[3];
        let cc_y = px * self.vp_y[0] + py * self.vp_y[1] + pz * self.vp_y[2] + self.vp_y[3];
        let cc_w = px * self.vp_w[0] + py * self.vp_w[1] + pz * self.vp_w[2] + self.vp_w[3];
        if !(cc_x.is_finite() && cc_y.is_finite() && cc_w.is_finite()) {
            return false;
        }
        // Small relative safety factor absorbs floating-point rounding and keeps `qa > 0` well-conditioned.
        let r_safe = (r as f64) * (1.0 + 1e-6);
        if !(cc_w > 1e-4 && cc_w > r_safe * self.len_w * (1.0 + 1e-5)) {
            return false;
        }
        let r2 = r_safe * r_safe;
        let qa = cc_w * cc_w - r2 * self.bb;
        if !(qa > 0.0 && qa.is_finite()) {
            return false;
        }
        let inv_qa = 1.0 / qa;
        if !inv_qa.is_finite() {
            return false;
        }

        let mut l_min = [0.0f64; CORNER_DIAG_COUNT];
        let mut l_max = [0.0f64; CORNER_DIAG_COUNT];
        for (k, d) in self.diags.iter().enumerate() {
            let s_c = cc_x + d.beta * cc_y;
            let qb = s_c * cc_w - r2 * d.ab;
            let vx = cc_w * d.a[0] - s_c * self.vp_w[0];
            let vy = cc_w * d.a[1] - s_c * self.vp_w[1];
            let vz = cc_w * d.a[2] - s_c * self.vp_w[2];
            let v2 = vx * vx + vy * vy + vz * vz;
            let inner = (v2 - r2 * d.ab_cross2).max(0.0);
            let rad = r_safe * inner.sqrt();
            let m_min = (qb - rad) * inv_qa;
            let m_max = (qb + rad) * inv_qa;
            if !(m_min.is_finite() && m_max.is_finite() && m_min <= m_max) {
                return false;
            }
            let lo = self.half_w * (m_min + 1.0 - d.beta) - 1e-5;
            let hi = self.half_w * (m_max + 1.0 - d.beta) + 1e-5;
            if !(lo.is_finite() && hi.is_finite()) {
                return false;
            }
            l_min[k] = lo;
            l_max[k] = hi;
        }

        let pad = TILE_PAD_PX as f64;
        for y in y0..=y1 {
            let mut rx0 = x0 as isize;
            let mut rx1 = x1 as isize;
            let py0 = y as f64 * self.ch - pad;
            let py1 = (y + 1) as f64 * self.ch + pad;
            for (k, d) in self.diags.iter().enumerate() {
                let s = d.slope;
                let (sy_lo, sy_hi) = if s >= 0.0 { (s * py0, s * py1) } else { (s * py1, s * py0) };
                let v_lo = (l_min[k] - pad - sy_hi) * self.inv_cw;
                let v_hi = (l_max[k] + pad - sy_lo) * self.inv_cw;
                if v_lo > (rx0 + 1) as f64 {
                    if v_lo > (rx1 + 1) as f64 {
                        rx0 = rx1 + 1;
                        break;
                    }
                    rx0 = v_lo.ceil() as isize - 1;
                }
                if v_hi < rx1 as f64 {
                    if v_hi < rx0 as f64 {
                        rx0 = rx1 + 1;
                        break;
                    }
                    rx1 = v_hi.floor() as isize;
                }
            }
            if rx0 <= rx1 {
                let base = y * tw;
                for x in (rx0 as usize)..=(rx1 as usize) {
                    lists[base + x].push(light_index);
                }
            }
        }
        true
    }
}

/// Zero-allocation [`tile_lights`] writing into reusable `scratch` and `out`.
pub fn tile_into(
    one: &LightGrid,
    points: &[WorldPointLight],
    view: &[f32; 16],
    projection: &[f32; 16],
    extent: [u32; 2],
    planes: bool,
    scratch: &mut TileScratch,
    out: &mut TiledLights,
) -> Result<()> {
    tile_decals_into(one, &[], points, view, projection, extent, planes, scratch, out)
}

/// Zero-allocation [`tile_decals`] writing into reusable `scratch` and `out`
/// (clears shrunk row tails so `out` stays byte-for-byte identical to a fresh [`tile_decals`]).
#[allow(clippy::too_many_arguments)]
pub fn tile_decals_into(
    one: &LightGrid,
    decal_corners: &[[[f32; 3]; 8]],
    points: &[WorldPointLight],
    view: &[f32; 16],
    projection: &[f32; 16],
    extent: [u32; 2],
    planes: bool,
    scratch: &mut TileScratch,
    out: &mut TiledLights,
) -> Result<()> {
    tile_decals_into_with_corners(one, decal_corners, points, view, projection, extent, planes, light_tile_corners_on(), scratch, out)
}

#[allow(clippy::too_many_arguments)]
fn tile_decals_into_with_corners(
    one: &LightGrid,
    decal_corners: &[[[f32; 3]; 8]],
    points: &[WorldPointLight],
    view: &[f32; 16],
    projection: &[f32; 16],
    extent: [u32; 2],
    planes: bool,
    corners: bool,
    scratch: &mut TileScratch,
    out: &mut TiledLights,
) -> Result<()> {
    let d = one.decals() as usize;
    let n = one.points() as usize;
    let spots = one.spots() as usize;
    let word = u32::from_le_bytes(one.count);
    let unit_bits = word & 0xff00_0000;
    let units = (word >> 24) as usize;
    need(n <= points.len() && d + n + spots + units <= GRID_BYTES / 4 && one.grid.len() == GRID_BYTES, "one-cell pack of these points")?;
    need(decal_corners.len() == d, "one box per decal entry of the one-cell pack")?;
    let [tw, th] = TILES.map(|v| v as usize);
    let tiles = tw * th;
    let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum()) };
    let norm = |a: f32, b: f32, c: f32| (a * a + b * b + c * c).sqrt();
    let stretch = (0..3).map(|i| norm(view[i * 4], view[i * 4 + 1], view[i * 4 + 2]).min(norm(view[i], view[4 + i], view[8 + i]))).fold(f32::MAX, f32::min);
    let (w, h) = (extent[0] as f32, extent[1] as f32);
    let vp: [f32; 16] = std::array::from_fn(|i| (0..4).map(|j| view[(i / 4) * 4 + j] * projection[j * 4 + i % 4]).sum());

    if d > 0 {
        if scratch.decal_lists.len() != tiles {
            scratch.decal_lists.resize_with(tiles, Vec::new);
        }
        for l in &mut scratch.decal_lists {
            l.clear();
        }
        for (i, corners) in decal_corners.iter().enumerate() {
            let (mut lo, mut hi, mut all) = ([f32::MAX; 2], [f32::MIN; 2], false);
            for v in corners {
                let c = mul([v[0], v[1], -v[2], 1.0], projection);
                if !(c[3] > 1e-4) || !c.iter().all(|v| v.is_finite()) {
                    all = true;
                    break;
                }
                let s = [(c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h];
                for a in 0..2 {
                    lo[a] = lo[a].min(s[a]);
                    hi[a] = hi[a].max(s[a]);
                }
            }
            let (x0, x1, y0, y1) = if all {
                (0, tw - 1, 0, th - 1)
            } else {
                if hi[0] + TILE_PAD_PX < 0.0 || hi[1] + TILE_PAD_PX < 0.0 || lo[0] - TILE_PAD_PX >= w || lo[1] - TILE_PAD_PX >= h {
                    continue;
                }
                let t = |v: f32, size: f32, tiles: usize| (((v / size) * tiles as f32).floor().max(0.0) as usize).min(tiles - 1);
                (t(lo[0] - TILE_PAD_PX, w, tw), t(hi[0] + TILE_PAD_PX, w, tw), t(lo[1] - TILE_PAD_PX, h, th), t(hi[1] + TILE_PAD_PX, h, th))
            };
            for y in y0..=y1 {
                for x in x0..=x1 {
                    scratch.decal_lists[y * tw + x].push(i as u32);
                }
            }
        }
    }

    if scratch.lists.len() != tiles {
        scratch.lists.resize_with(tiles, Vec::new);
    }
    for l in &mut scratch.lists {
        l.clear();
    }
    let corner_grid = if planes && corners && n > 0 {
        CornerClipGrid::new(view, projection, extent, stretch)
    } else {
        None
    };
    for (i, p) in points[..n].iter().enumerate() {
        let f = |c: usize| f32::from_le_bytes(p.record[c * 4..c * 4 + 4].try_into().unwrap());
        let (pos, range) = ([f(0), f(1), f(2)], f(7));
        let r = range / stretch * 1.001;
        let (mut lo, mut hi, mut all) = ([f32::MAX; 2], [f32::MIN; 2], !(r.is_finite() && r >= 0.0 && stretch > 1e-6));
        if !all {
            if light_tile_batch_on() {
                // Project 8 box corners from precomputed vp (center +/- r * row[0..2])
                // instead of 16 mat4-vec4 multiplies per point light.
                let cc = mul([pos[0], pos[1], pos[2], 1.0], &vp);
                let rx = [r * vp[0], r * vp[1], r * vp[2], r * vp[3]];
                let ry = [r * vp[4], r * vp[5], r * vp[6], r * vp[7]];
                let rz = [r * vp[8], r * vp[9], r * vp[10], r * vp[11]];
                for k in 0..8 {
                    let sx = if k & 1 == 0 { -1.0_f32 } else { 1.0_f32 };
                    let sy = if k & 2 == 0 { -1.0_f32 } else { 1.0_f32 };
                    let sz = if k & 4 == 0 { -1.0_f32 } else { 1.0_f32 };
                    let c = [
                        cc[0] + sx * rx[0] + sy * ry[0] + sz * rz[0],
                        cc[1] + sx * rx[1] + sy * ry[1] + sz * rz[1],
                        cc[2] + sx * rx[2] + sy * ry[2] + sz * rz[2],
                        cc[3] + sx * rx[3] + sy * ry[3] + sz * rz[3],
                    ];
                    if !(c[3] > 1e-4) || !c.iter().all(|v| v.is_finite()) {
                        all = true;
                        break;
                    }
                    let s = [(c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h];
                    for a in 0..2 {
                        lo[a] = lo[a].min(s[a]);
                        hi[a] = hi[a].max(s[a]);
                    }
                }
            } else {
                for k in 0..8 {
                    let c = mul(
                        mul([pos[0] + if k & 1 == 0 { -r } else { r }, pos[1] + if k & 2 == 0 { -r } else { r }, pos[2] + if k & 4 == 0 { -r } else { r }, 1.0], view),
                        projection,
                    );
                    if !(c[3] > 1e-4) || !c.iter().all(|v| v.is_finite()) {
                        all = true;
                        break;
                    }
                    let s = [(c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h];
                    for a in 0..2 {
                        lo[a] = lo[a].min(s[a]);
                        hi[a] = hi[a].max(s[a]);
                    }
                }
            }
        }
        let (x0, x1, y0, y1) = if all {
            (0, tw - 1, 0, th - 1)
        } else {
            if hi[0] + TILE_PAD_PX < 0.0 || hi[1] + TILE_PAD_PX < 0.0 || lo[0] - TILE_PAD_PX >= w || lo[1] - TILE_PAD_PX >= h {
                continue;
            }
            let t = |v: f32, size: f32, tiles: usize| (((v / size) * tiles as f32).floor().max(0.0) as usize).min(tiles - 1);
            (t(lo[0] - TILE_PAD_PX, w, tw), t(hi[0] + TILE_PAD_PX, w, tw), t(lo[1] - TILE_PAD_PX, h, th), t(hi[1] + TILE_PAD_PX, h, th))
        };
        let (mut x0, mut x1, mut y0, mut y1) = (x0, x1, y0, y1);
        if planes && r.is_finite() && r >= 0.0 {
            let side = |axis: usize, px: f32| -> Option<f32> {
                let a = if axis == 0 { px / w * 2.0 - 1.0 } else { 1.0 - px / h * 2.0 };
                let c: [f32; 4] = std::array::from_fn(|k| vp[k * 4 + axis] - a * vp[k * 4 + 3]);
                let len = norm(c[0], c[1], c[2]);
                let d = (c[0] * pos[0] + c[1] * pos[1] + c[2] * pos[2] + c[3]) / len;
                (len > 1e-12 && d.is_finite()).then_some(if axis == 0 { d } else { -d })
            };
            let (cw, ch) = (w / tw as f32, h / th as f32);
            while x0 < x1 && side(0, (x0 + 1) as f32 * cw + TILE_PAD_PX).is_some_and(|d| d > r) {
                x0 += 1;
            }
            while x0 < x1 && side(0, x1 as f32 * cw - TILE_PAD_PX).is_some_and(|d| d < -r) {
                x1 -= 1;
            }
            while y0 < y1 && side(1, (y0 + 1) as f32 * ch + TILE_PAD_PX).is_some_and(|d| d > r) {
                y0 += 1;
            }
            while y0 < y1 && side(1, y1 as f32 * ch - TILE_PAD_PX).is_some_and(|d| d < -r) {
                y1 -= 1;
            }
        }
        if !corner_grid.as_ref().is_some_and(|cg| cg.push_point(&mut scratch.lists, tw, i as u32, pos, r, x0, x1, y0, y1)) {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    scratch.lists[y * tw + x].push(i as u32);
                }
            }
        }
    }

    let entry = |i: usize| -> [u8; 4] { one.grid[i * 4..i * 4 + 4].try_into().unwrap() };
    if spots > 0 {
        if scratch.spot_lists.len() != tiles {
            scratch.spot_lists.resize_with(tiles, Vec::new);
        }
        for l in &mut scratch.spot_lists {
            l.clear();
        }
        let spot_corner_grid = if planes && corners {
            const IDENT: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
            CornerClipGrid::new(&IDENT, projection, extent, 1.0)
        } else {
            None
        };
        for k in 0..spots {
            let f4_base = u32::from_le_bytes(entry(d + n + k)) as usize;
            let bounds_opt = f4_base
                .checked_mul(16)
                .and_then(|b| one.data.get(b..b + crate::spot_lights::SPOT_RECORD))
                .and_then(|s| <[u8; crate::spot_lights::SPOT_RECORD]>::try_from(s).ok())
                .and_then(|rec| crate::spot_lights::decode_view_bounds(&rec));
            let Some(bounds) = bounds_opt else {
                for list in &mut scratch.spot_lists {
                    list.push(k as u32);
                }
                continue;
            };
            let (mut lo, mut hi, mut all, mut all_behind) = ([f32::MAX; 2], [f32::MIN; 2], false, true);
            for v in &bounds.vertices[..bounds.vertex_count] {
                let c = mul([v[0], v[1], v[2], 1.0], projection);
                if !c.iter().all(|x| x.is_finite()) {
                    all = true;
                    all_behind = false;
                    break;
                }
                if c[3] > 0.0 {
                    all_behind = false;
                }
                if !(c[3] > 1e-4) {
                    all = true;
                    continue;
                }
                if !all {
                    let s = [(c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h];
                    if !s[0].is_finite() || !s[1].is_finite() {
                        all = true;
                        continue;
                    }
                    for a in 0..2 {
                        lo[a] = lo[a].min(s[a]);
                        hi[a] = hi[a].max(s[a]);
                    }
                }
            }
            if all_behind {
                continue;
            }
            let (mut x0, mut x1, mut y0, mut y1) = if all {
                (0, tw - 1, 0, th - 1)
            } else {
                if hi[0] + TILE_PAD_PX < 0.0 || hi[1] + TILE_PAD_PX < 0.0 || lo[0] - TILE_PAD_PX >= w || lo[1] - TILE_PAD_PX >= h {
                    continue;
                }
                let t = |v: f32, size: f32, tiles: usize| (((v / size) * tiles as f32).floor().max(0.0) as usize).min(tiles - 1);
                (t(lo[0] - TILE_PAD_PX, w, tw), t(hi[0] + TILE_PAD_PX, w, tw), t(lo[1] - TILE_PAD_PX, h, th), t(hi[1] + TILE_PAD_PX, h, th))
            };
            let sc = bounds.sphere_center;
            let sr = bounds.sphere_radius;
            if planes && sr.is_finite() && sr >= 0.0 {
                let side = |axis: usize, px: f32| -> Option<f32> {
                    let a = if axis == 0 { px / w * 2.0 - 1.0 } else { 1.0 - px / h * 2.0 };
                    let c: [f32; 4] = std::array::from_fn(|r| projection[r * 4 + axis] - a * projection[r * 4 + 3]);
                    let len = norm(c[0], c[1], c[2]);
                    let dist = (c[0] * sc[0] + c[1] * sc[1] + c[2] * sc[2] + c[3]) / len;
                    (len > 1e-12 && dist.is_finite()).then_some(if axis == 0 { dist } else { -dist })
                };
                if side(0, w + TILE_PAD_PX).is_some_and(|d| d > sr)
                    || side(0, -TILE_PAD_PX).is_some_and(|d| d < -sr)
                    || side(1, h + TILE_PAD_PX).is_some_and(|d| d > sr)
                    || side(1, -TILE_PAD_PX).is_some_and(|d| d < -sr)
                {
                    continue;
                }
                let (cw, ch) = (w / tw as f32, h / th as f32);
                while x0 < x1 && side(0, (x0 + 1) as f32 * cw + TILE_PAD_PX).is_some_and(|d| d > sr) {
                    x0 += 1;
                }
                while x0 < x1 && side(0, x1 as f32 * cw - TILE_PAD_PX).is_some_and(|d| d < -sr) {
                    x1 -= 1;
                }
                while y0 < y1 && side(1, (y0 + 1) as f32 * ch + TILE_PAD_PX).is_some_and(|d| d > sr) {
                    y0 += 1;
                }
                while y0 < y1 && side(1, y1 as f32 * ch - TILE_PAD_PX).is_some_and(|d| d < -sr) {
                    y1 -= 1;
                }
            }
            if !spot_corner_grid.as_ref().is_some_and(|cg| cg.push_point(&mut scratch.spot_lists, tw, k as u32, sc, sr, x0, x1, y0, y1)) {
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        scratch.spot_lists[y * tw + x].push(k as u32);
                    }
                }
            }
        }
    }

    if out.count.len() != tiles * 4 {
        out.count.resize(tiles * 4, 0);
    }
    if out.rows.len() != tiles * GRID_BYTES {
        out.rows.resize(tiles * GRID_BYTES, 0);
    }
    if out.used.len() != tiles {
        out.used.resize(tiles, 0);
    }
    out.max_points = 0;
    out.sum_points = 0;
    for (t, list) in scratch.lists.iter().enumerate() {
        let decals = if d > 0 { scratch.decal_lists[t].as_slice() } else { &[] };
        let tile_spots = if spots > 0 { scratch.spot_lists[t].as_slice() } else { &[] };
        let (dl, pl, sl) = (decals.len(), list.len(), tile_spots.len());
        let new_used = dl + pl + sl + units;
        need(dl <= MAX_DECALS && sl <= 255 && new_used <= GRID_BYTES / 4, "at most 63 decals and 256 entries per tile")?;
        out.count[t * 4..t * 4 + 4].copy_from_slice(&(dl as u32 | ((pl as u32) << 6) | ((sl as u32) << 16) | unit_bits).to_le_bytes());
        let row = &mut out.rows[t * GRID_BYTES..(t + 1) * GRID_BYTES];
        for (j, i) in decals.iter().enumerate() {
            row[j * 4..j * 4 + 4].copy_from_slice(&entry(*i as usize));
        }
        for (j, i) in list.iter().enumerate() {
            row[(dl + j) * 4..(dl + j) * 4 + 4].copy_from_slice(&entry(d + *i as usize));
        }
        for (j, k) in tile_spots.iter().enumerate() {
            row[(dl + pl + j) * 4..(dl + pl + j) * 4 + 4].copy_from_slice(&entry(d + n + *k as usize));
        }
        for u in 0..units {
            let (j, e) = (dl + pl + sl + u, d + n + spots + u);
            row[j * 4..j * 4 + 4].copy_from_slice(&entry(e));
        }
        let prev_used = out.used[t] as usize;
        if prev_used > new_used {
            row[new_used * 4..prev_used * 4].fill(0);
        }
        out.used[t] = new_used as u16;
        out.max_points = out.max_points.max(pl as u32);
        out.sum_points += pl as u32;
    }
    Ok(())
}

/// Bins the points of the one-cell pack `one` into the 32 x 20 screen tiles the original lighting
/// programs address (`tile = min(uint((SV_Position.xy - CB3[2].xy) * CB3[1].zw * CB10[13].zw), CB10[13].zw - 1)`,
/// row `tile.y * CB10[13].z + tile.x`; STATIC, every lit PS). A point is listed in every tile its range sphere
/// can touch: the screen box of the 8 corners of the world box `position +- range / view scale`, widened by
/// [`TILE_PAD_PX`]; all tiles when a corner is not in front of the camera. Outside its range a point adds
/// exact zeros (`max(1 - (d/r)^e, 0)^2`), and the order inside a tile is the submission order, so each pixel's
/// light sum keeps the same terms in the same order as with the one cell. The unit light stays in every tile.
/// `view` / `projection`: row-vector camera matrices of the frame (as `rect::project_box`); `extent`: the
/// target size the setters write to CB3[1].
/// `planes` (default on in the viewer, `D2R_TILE_PLANES=0` off): the tile rectangle of the box is then
/// narrowed by the range sphere against the tile boundary planes (`clip.x - a * clip.w = 0` and the same for y, in
/// world space): a column or row is dropped when the whole sphere lies beyond its boundary, widened by the same
/// pad. Unless `D2R_LIGHT_TILE_CORNERS=0`, diagonal clip-space separating planes then clip false-positive corner
/// tiles per row against the widened tile bounds. The box corners over-list by the projected box diagonal; the
/// sphere planes list a subset of those tiles and still every tile the range can touch.
pub fn tile_lights(one: &LightGrid, points: &[WorldPointLight], view: &[f32; 16], projection: &[f32; 16], extent: [u32; 2], planes: bool) -> Result<TiledLights> {
    tile_decals(one, &[], points, view, projection, extent, planes)
}

/// diablo D4 (HOOK in perf's tiling, rebased by perf onto the plane narrowing): [`tile_lights`] with the
/// decal records of `one` binned too. SOURCE (cleanup reading of `light_bin_c`; terrain PS loop order): one bin
/// per tile, decal entries first (count bits 0..5), points from entry D (bits 6..), unit after them.
/// `decal_corners`: the 8 view-space corners of each decal's unit box (see [`decal_corners`]), in the order of
/// `one`'s decal entries. A decal is listed in every tile the screen box of its corners (widened by
/// [`TILE_PAD_PX`]) can touch, all tiles when a corner is not in front of the camera; outside its box a decal
/// adds nothing (the receiver accepts |local xyz| <= 0.5), so a wider list only adds zero terms. AUTHORED host
/// bound: the original's own decal bound test is not read (U). D == 0 gives exactly the former tile_lights output.
pub fn tile_decals(
    one: &LightGrid,
    decal_corners: &[[[f32; 3]; 8]],
    points: &[WorldPointLight],
    view: &[f32; 16],
    projection: &[f32; 16],
    extent: [u32; 2],
    planes: bool,
) -> Result<TiledLights> {
    tile_decals_with_corners(one, decal_corners, points, view, projection, extent, planes, light_tile_corners_on())
}

#[allow(clippy::too_many_arguments)]
fn tile_decals_with_corners(
    one: &LightGrid,
    decal_corners: &[[[f32; 3]; 8]],
    points: &[WorldPointLight],
    view: &[f32; 16],
    projection: &[f32; 16],
    extent: [u32; 2],
    planes: bool,
    corners: bool,
) -> Result<TiledLights> {
    let mut scratch = TileScratch::default();
    let mut out = TiledLights::empty();
    tile_decals_into_with_corners(one, decal_corners, points, view, projection, extent, planes, corners, &mut scratch, &mut out)?;
    Ok(out)
}

/// diablo D4: the 8 view-space corners of a legacy decal record's unit box. The record's +00..2F are columns 0..2
/// of inverse(F) (SOURCE, decal lift); F is affine (row 3 = translation), so local = p * L + t with L the upper
/// 3 x 3 and t row 3 of those columns, and p = (local - t) * inverse(L) for local in {-0.5, 0.5}^3.
pub fn decal_corners(record: &[u8; DECAL_RECORD]) -> Result<[[f32; 3]; 8]> {
    let m = |r: usize, c: usize| f32::from_le_bytes(record[(c * 4 + r) * 4..(c * 4 + r) * 4 + 4].try_into().unwrap()) as f64;
    let l = [[m(0, 0), m(0, 1), m(0, 2)], [m(1, 0), m(1, 1), m(1, 2)], [m(2, 0), m(2, 1), m(2, 2)]];
    let t = [m(3, 0), m(3, 1), m(3, 2)];
    let det = l[0][0] * (l[1][1] * l[2][2] - l[1][2] * l[2][1]) - l[0][1] * (l[1][0] * l[2][2] - l[1][2] * l[2][0])
        + l[0][2] * (l[1][0] * l[2][1] - l[1][1] * l[2][0]);
    need(det.is_finite() && det.abs() > 1e-30, "invertible decal record basis")?;
    // inverse(L)[r][c] = cofactor(c, r) / det.
    let inv = |r: usize, c: usize| {
        let (a, b) = ((c + 1) % 3, (c + 2) % 3);
        let (x, y) = ((r + 1) % 3, (r + 2) % 3);
        (l[a][x] * l[b][y] - l[a][y] * l[b][x]) / det
    };
    Ok(std::array::from_fn(|k| {
        let local = [if k & 1 == 0 { -0.5 } else { 0.5 }, if k & 2 == 0 { -0.5 } else { 0.5 }, if k & 4 == 0 { -0.5 } else { 0.5 }];
        let q = [local[0] - t[0], local[1] - t[1], local[2] - t[2]];
        std::array::from_fn(|c| (0..3).map(|r| q[r] * inv(r, c)).sum::<f64>() as f32)
    }))
}

/// Precompute tiled light diff runs ONCE per frame across all consumers + fast `vp`
/// light AABB corner projection (`D2R_LIGHT_TILE_BATCH=0`: legacy per-consumer scan).
pub fn light_tile_batch_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_LIGHT_TILE_BATCH").map_or(true, |v| v.trim() != "0"))
}

/// Precomputed diff between `new` and `old` tiled lights (exact same upload byte
/// ranges and stats as [`write_tiled`], computed once per frame for all consumers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileDiff {
    pub count_changed: bool,
    /// Byte ranges `(start, end)` into `new.rows` for each merged run of changed tile rows.
    pub runs: Vec<(usize, usize)>,
    pub changed_rows: u32,
    pub total_bytes: u32,
}

impl TileDiff {
    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.count_changed && self.runs.is_empty()
    }
}

/// Largest distance in rows between two changed rows that still share one upload run (2 bridges a single unchanged row).
pub const RUN_BRIDGE_ROWS: usize = 2;

/// Computes the exact upload runs of [`write_tiled`] in a single pass over `0..TILE_COUNT`.
pub fn diff_tiled(new: &TiledLights, old: Option<&TiledLights>) -> TileDiff {
    let count_changed = old.map_or(true, |o| o.count != new.count);
    let mut runs = Vec::new();
    let mut changed_rows = 0u32;
    let mut total_bytes = 0u32;
    let row_changed = |t: usize| -> bool {
        let len = new.used[t] as usize * 4;
        if len == 0 {
            return false;
        }
        let at = t * GRID_BYTES;
        old.map_or(true, |o| o.used[t] != new.used[t] || o.rows[at..at + len] != new.rows[at..at + len])
    };
    let mut t = 0;
    while t < TILE_COUNT {
        if !row_changed(t) {
            t += 1;
            continue;
        }
        let first = t;
        let mut last = t;
        let mut run_changed = 1u32;
        let mut u = t + 1;
        while u < TILE_COUNT && u - last <= RUN_BRIDGE_ROWS {
            if row_changed(u) {
                last = u;
                run_changed += 1;
            }
            u += 1;
        }
        let a = first * GRID_BYTES;
        let b = last * GRID_BYTES + new.used[last] as usize * 4;
        runs.push((a, b));
        changed_rows += run_changed;
        total_bytes += (b - a) as u32;
        t = last + 1;
    }
    TileDiff { count_changed, runs, changed_rows, total_bytes }
}

/// Appends a `(t4, t5, t8)` consumer set if not already present, merging `fresh` when shared.
pub fn push_unique_light_set<T: PartialEq>(sets: &mut Vec<([T; 3], bool)>, buffers: [T; 3], fresh: bool) {
    if let Some(existing) = sets.iter_mut().find(|(b, _)| *b == buffers) {
        existing.1 |= fresh;
    } else {
        sets.push((buffers, fresh));
    }
}

/// Writes `new` into one consumer's light buffers using a precomputed [`TileDiff`].
pub fn write_tiled_with_diff(queue: &wgpu::Queue, buffers: [&wgpu::Buffer; 3], new: &TiledLights, diff: &TileDiff, data: Option<&[u8]>) -> Result<[u32; 2]> {
    need(buffers[0].size() >= TILED_T4_BYTES && buffers[1].size() >= TILED_T5_BYTES, "light buffers sized for the tiled grid")?;
    if diff.count_changed {
        crate::frame_upload::write(queue, buffers[0], 0, &new.count);
    }
    for &(a, b) in &diff.runs {
        crate::frame_upload::write(queue, buffers[1], a as u64, &new.rows[a..b]);
    }
    if let Some(d) = data {
        need(d.len() as u64 <= buffers[2].size() && d.len() % 4 == 0, "light records fit the bound t8")?;
        crate::frame_upload::write(queue, buffers[2], 0, d);
    }
    Ok([diff.changed_rows, diff.total_bytes])
}

/// Writes a frame's tiled lists and the t8 records into one consumer's light buffers (t4, t5, t8;
/// sized [`TILED_T4_BYTES`], [`TILED_T5_BYTES`], t8). Of t5 only the rows whose readable entries differ
/// from `old` (what these buffers hold; None = nothing written yet) are written, as one copy per run of changed
/// rows within [`RUN_BRIDGE_ROWS`] (rows are zero past their entries, so the bytes between two changed rows are this
/// frame's rows too). Returns [changed rows, bytes written to t5].
pub fn write_tiled(queue: &wgpu::Queue, buffers: [&wgpu::Buffer; 3], new: &TiledLights, old: Option<&TiledLights>, data: Option<&[u8]>) -> Result<[u32; 2]> {
    write_tiled_with_diff(queue, buffers, new, &diff_tiled(new, old), data)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A point is listed exactly in the tiles its range box covers, in submission order, the unit
    /// entry follows in every tile, and a point behind the camera or with a corner behind it goes everywhere.
    #[test]
    fn tiles_list_each_point_where_its_range_can_reach() {
        // Orthographic-like camera: clip = world, w = 1; the target spans world x, y in [-1, 1].
        let id = ident();
        let mut a = light([-0.5, 0.5, 0.0], 1); // upper left quarter centre
        a.record[28..32].copy_from_slice(&0.1f32.to_le_bytes());
        let mut b = light([0.5, -0.5, 0.0], 2);
        b.record[28..32].copy_from_slice(&0.05f32.to_le_bytes());
        let mut off = light([3.0, 0.0, 0.0], 3); // right of the target
        off.record[28..32].copy_from_slice(&0.5f32.to_le_bytes());
        let pts = [a, off, b];
        let unit = [7u8; UNIT_RECORD];
        let one = pack(&pts, Some(&unit), &id).unwrap();
        let w = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        let tile = |x: usize, y: usize| y * 32 + x;
        // a: centre px (800, 500), box +-0.1001 world = +-160.2 x / +-100.1 y px, + 4 px pad -> x 635.8..964.2, y 395.9..604.1.
        // Without planes, the full 4x4 box (6..=9, 3..=6) is listed; with planes and corner rejection,
        // the 4 outer corners (6,3), (9,3), (6,6), (9,6) lie beyond a's range sphere even with TILE_PAD_PX.
        for planes in [false, true] {
            let t = tile_lights(&one, &pts, &id, &id, [3200, 2000], planes).unwrap(); // 100 px tiles
            let drop_corners = planes && light_tile_corners_on();
            for y in 0..20 {
                for x in 0..32 {
                    let ia_box = (6..=9).contains(&x) && (3..=6).contains(&y);
                    let ia_corner = (x == 6 || x == 9) && (y == 3 || y == 6);
                    let ia = ia_box && !(drop_corners && ia_corner);
                    let ib = (23..=24).contains(&x) && (14..=15).contains(&y);
                    let c = w(&t.count, tile(x, y));
                    assert_eq!(c, ((ia as u32 + ib as u32) << 6) | (1 << 24), "planes={planes} tile {x},{y}");
                    let row = &t.rows[tile(x, y) * GRID_BYTES..];
                    let mut want = vec![];
                    if ia { want.push(0) } // a = point 0 -> offset 0
                    if ib { want.push(6) } // b = point 2 -> offset 6
                    want.push(9); // unit after 3 points
                    assert_eq!((0..want.len()).map(|j| w(row, j)).collect::<Vec<_>>(), want, "planes={planes} row {x},{y}");
                    assert_eq!(t.used[tile(x, y)] as usize, want.len());
                }
            }
            assert_eq!((t.max_points, t.sum_points), (1, if drop_corners { 12 + 4 } else { 16 + 4 }));
        }
        // A corner at w <= 0: every tile lists the point.
        let mut persp = id;
        persp[11] = 1.0; // w = z
        persp[15] = 0.0;
        let mut near = light([0.0, 0.0, 0.05], 4);
        near.record[28..32].copy_from_slice(&0.1f32.to_le_bytes());
        let one = pack(std::slice::from_ref(&near), None, &id).unwrap();
        let t = tile_lights(&one, std::slice::from_ref(&near), &id, &persp, [3200, 2000], true).unwrap();
        assert!((0..640).all(|i| w(&t.count, i) == 1 << 6) && t.sum_points == 640);
        // No points: the count words carry only the unit bit, the unit entry is the row's first.
        let one = pack(&[], Some(&unit), &id).unwrap();
        let t = tile_lights(&one, &[], &id, &id, [3200, 2000], true).unwrap();
        assert!((0..640).all(|i| w(&t.count, i) == 1 << 24 && w(&t.rows[i * GRID_BYTES..], 0) == 0 && t.used[i] == 1));
    }

    /// perf sprint: with the boundary planes, every point of a light's range that lands on the target is in a
    /// tile that lists the light, and the planes list fewer tiles than the box corners under a turned camera.
    #[test]
    fn tiles_planes_keep_every_tile_the_range_sphere_touches() {
        // Row-vector camera: yaw 45 degrees about z, pitch 55 degrees about x, pushed back along view z; w = view z.
        let (sy, cy, sp, cp) = (0.70710678f32, 0.70710678f32, 0.81915204f32, 0.57357644f32);
        let yaw = [cy, sy, 0.0, 0.0, -sy, cy, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let pitch = [1.0, 0.0, 0.0, 0.0, 0.0, cp, sp, 0.0, 0.0, -sp, cp, 0.0, 0.0, 0.0, 40.0, 1.0];
        let mm = |a: &[f32; 16], b: &[f32; 16]| -> [f32; 16] { std::array::from_fn(|i| (0..4).map(|j| a[(i / 4) * 4 + j] * b[j * 4 + i % 4]).sum()) };
        let view = mm(&yaw, &pitch);
        let mut proj = [0.0f32; 16];
        (proj[0], proj[5], proj[10], proj[11], proj[14]) = (2.0, 3.2, 1.0, 1.0, -0.1);
        let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum()) };
        let (mut box_sum, mut plane_sum) = (0, 0);
        for (n, (pos, range)) in [([0.0f32, 0.0, 0.0], 6.0f32), ([9.0, -4.0, 1.0], 3.0), ([-14.0, 10.0, 0.5], 8.0), ([3.0, 22.0, 2.0], 5.0), ([0.0, -30.0, 0.0], 12.0), ([5.0, 5.0, 30.0], 9.5), ([-60.0, 0.0, 0.0], 4.0)].into_iter().enumerate() {
            let mut l = light(pos, n as u8 + 1);
            l.record[28..32].copy_from_slice(&range.to_le_bytes());
            let one = pack(std::slice::from_ref(&l), None, &ident()).unwrap();
            let boxed = tile_lights(&one, std::slice::from_ref(&l), &view, &proj, [3200, 2000], false).unwrap();
            let t = tile_lights(&one, std::slice::from_ref(&l), &view, &proj, [3200, 2000], true).unwrap();
            let listed = |t: &TiledLights, i: usize| u32::from_le_bytes(t.count[i * 4..i * 4 + 4].try_into().unwrap()) >> 6 == 1;
            assert!((0..640).all(|i| !listed(&t, i) || listed(&boxed, i)), "light {n}: the planes only drop tiles");
            box_sum += boxed.sum_points;
            plane_sum += t.sum_points;
            // Points on and inside the range sphere (a 24 x 48 direction grid, 4 radii).
            for a in 0..24 {
                for b in 0..48 {
                    let (th, ph) = ((a as f32 + 0.5) / 24.0 * std::f32::consts::PI, b as f32 / 48.0 * std::f32::consts::TAU);
                    let d = [th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()];
                    for s in [1.0f32, 0.75, 0.4, 0.05] {
                        let p = [pos[0] + d[0] * range * s, pos[1] + d[1] * range * s, pos[2] + d[2] * range * s, 1.0];
                        let c = mul(mul(p, &view), &proj);
                        if c[3] <= 1e-3 {
                            continue;
                        }
                        let (px, py) = ((c[0] / c[3] * 0.5 + 0.5) * 3200.0, (0.5 - c[1] / c[3] * 0.5) * 2000.0);
                        if (0.0..3200.0).contains(&px) && (0.0..2000.0).contains(&py) {
                            let i = (py / 100.0) as usize * 32 + (px / 100.0) as usize;
                            assert!(listed(&t, i), "light {n}: range point at pixel {px:.1}, {py:.1} is in an unlisted tile");
                        }
                    }
                }
            }
        }
        assert!(plane_sum < box_sum, "planes {plane_sum} tiles, box {box_sum} tiles");
    }
    /// diablo D4: decals bin first in each tile, points continue from entry D, D == 0 equals tile_lights (with and
    /// without the plane narrowing), and the record corners invert the record basis.
    #[test]
    fn decals_bin_first_per_tile_and_corners_invert_the_record() {
        let id = ident();
        let mut a = light([-0.5, 0.5, 0.0], 1);
        a.record[28..32].copy_from_slice(&0.1f32.to_le_bytes());
        let unit = [7u8; UNIT_RECORD];
        let pts = [a];
        // Decal record: inverse(F) of F = scale 0.2 + translation (0.5, -0.5, 0): local = (p - t) / 0.2.
        let mut rec = [0u8; DECAL_RECORD];
        let put = |rec: &mut [u8; DECAL_RECORD], r: usize, c: usize, v: f32| rec[(c * 4 + r) * 4..(c * 4 + r) * 4 + 4].copy_from_slice(&v.to_le_bytes());
        for c in 0..3 {
            put(&mut rec, c, c, 5.0);
        }
        put(&mut rec, 3, 0, -2.5);
        put(&mut rec, 3, 1, 2.5);
        let corners = decal_corners(&rec).unwrap();
        assert_eq!((corners[0], corners[7]), ([0.4, -0.6, -0.1], [0.6, -0.4, 0.1]));
        let one = pack_decals(&[rec], &pts, Some(&unit), &id).unwrap();
        for planes in [false, true] {
            let t = tile_decals(&one, &[corners], &pts, &id, &id, [3200, 2000], planes).unwrap();
            let w = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            // Decal: px x 2240..2560 +- 4, y 1400..1600 +- 4 -> tiles x 22..25, y 13..16.
            let tile = 14 * 32 + 23;
            assert_eq!(w(&t.count, tile), 1 | (1 << 24));
            assert_eq!((w(&t.rows[tile * GRID_BYTES..], 0), w(&t.rows[tile * GRID_BYTES..], 1)), (0, 7 + 3));
            let pt = 4 * 32 + 7; // the point's tile: entry offset 7 (after the decal), then the unit
            assert_eq!(w(&t.count, pt), (1 << 6) | (1 << 24));
            assert_eq!((w(&t.rows[pt * GRID_BYTES..], 0), w(&t.rows[pt * GRID_BYTES..], 1)), (7, 10));
            assert!(t.count.chunks(4).all(|c| u32::from_le_bytes(c.try_into().unwrap()) & 63 <= 1));
            assert_eq!(t.count.chunks(4).filter(|c| u32::from_le_bytes((*c).try_into().unwrap()) & 63 == 1).count(), 16);
            // D == 0: identical to tile_lights.
            let plain = pack(&pts, Some(&unit), &id).unwrap();
            assert_eq!(tile_decals(&plain, &[], &pts, &id, &id, [3200, 2000], planes).unwrap(), tile_lights(&plain, &pts, &id, &id, [3200, 2000], planes).unwrap());
            assert!(tile_decals(&one, &[], &pts, &id, &id, [3200, 2000], planes).is_err(), "decal boxes must match the pack");
        }
    }
    fn ident() -> [f32; 16] {
        std::array::from_fn(|i| if i % 5 == 0 { 1. } else { 0. })
    }
    fn light(p: [f32; 3], tag: u8) -> WorldPointLight {
        let mut record = [tag; POINT_RECORD];
        for (c, v) in p.iter().enumerate() {
            record[c * 4..c * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        WorldPointLight { owner: LightOwner::Particle, label: String::new(), record }
    }
    /// Recorded CPU reference for subtile (1227.25, 210.5), ground y 0, camera mode 1.
    /// The packed 64-byte GPU record must match exactly except for view-space positions (within 1e-3).
    #[test]
    #[cfg(feature = "map-traversal")]
    fn player_unit_light_matches_the_reference_vector() {
        let c = crate::map_terrain::OriginalCamera::gameplay([2454.5, 0., 421.]).unwrap();
        let g = pack(&[], Some(&player_unit_light([2454.5, 0., 421.])), &c.view).unwrap();
        assert!(g.has_unit() && g.points() == 0);
        let hex = "89f858b7a954f440ed465cc4aa271f43aa271f43aa271f43aa271f43caa10a4289f852b79c389041edc65ac4ffffffff0000b040ffff7eaa0000000000000000";
        let want: Vec<u8> = (0..64).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).collect();
        let f = |b: &[u8], k: usize| f32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap());
        for k in 0..16 {
            if [0usize, 1, 2, 8, 9, 10].contains(&k) {
                assert!((f(&g.data, k) - f(&want, k)).abs() < 1e-3, "word {k}: {} vs {}", f(&g.data, k), f(&want, k));
            } else {
                assert_eq!(g.data[k * 4..k * 4 + 4], want[k * 4..k * 4 + 4], "word {k}");
            }
        }
    }
    /// The definition writer reproduces the player unit light's power/RGB/contribution words
    /// (playerUnitLightPower 2000, white, specular 43646/65535) and the 952g packed fields.
    #[test]
    fn point_light_record_matches_the_reference_layout() {
        let d = PointLightDefinition { color: [1., 1., 1.], power: 2000., radius: 34.657_997, attenuation: 5.5, diffuse_contribution: 1., specular_contribution: 43646. / 65535. };
        let r = point_light_record([1., 2., 3.], &d).unwrap();
        let u = player_unit_light([1., 0., 3.]);
        let w = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        for (ri, ui) in [(3, 3), (4, 4), (5, 5), (6, 6), (7, 7), (8, 12), (9, 13)] {
            assert_eq!(w(&r, ri), w(&u, ui), "record word {ri} vs unit word {ui}");
        }
        assert_eq!([w(&r, 10), w(&r, 11)], [u32::MAX, 0]);
        let c = point_light_record([0.; 3], &PointLightDefinition { color: [1., 0.5, 0.25], diffuse_contribution: 2., specular_contribution: -1., ..d }).unwrap();
        assert_eq!(w(&c, 9), 0xffff);
        assert_eq!(f32::from_bits(w(&c, 5)), f32::from_bits(w(&c, 3)) * 0.5);
        assert!(point_light_record([f32::NAN, 0., 0.], &d).is_err());
    }
    #[test]
    fn admission_follows_the_bound_buffer() {
        assert_eq!((MAX_POINTS, T8_BYTES, T8_BYTES / 16), (128, 8256, 516));
        assert_eq!((points_capacity(160), points_capacity(304), points_capacity(T8_BYTES)), (2, 5, MAX_POINTS));
        let mut s = MapLightSources::streamed_blood_moor();
        for i in 0..4 {
            let mut l = light([i as f32, 0., 0.], 1);
            l.label = format!("p{i}");
            assert_eq!(s.admit_point(l, 160), i < 2);
        }
        assert_eq!((s.points.len(), s.withheld.len(), s.withheld[0].0.as_str()), (2, 2, "p2"));
        s.unit = Some(player_unit_light([0.; 3]));
        assert_eq!(s.pack(&ident()).unwrap().data.len(), 160);
        let r = diagnostic_ring("91,0,91,3,40").unwrap();
        assert_eq!((r.len(), r[0].label.as_str()), (3, "DIAGNOSTIC-0"));
        assert!(diagnostic_ring("1,2,3").is_err() && diagnostic_ring("0,0,0,0,1").is_err());
    }
    #[test]
    fn empty_sources_match_the_bound_zero_grid() {
        let g = MapLightSources::streamed_blood_moor().pack(&ident()).unwrap();
        assert_eq!((g.count, g.grid.len(), g.data.len()), ([0; 4], 1024, 160));
        assert!(g.grid.iter().chain(&g.data).all(|b| *b == 0));
    }
    #[test]
    fn packing_layout_matches_original_update_algebra() {
        let mut view = ident();
        view[12] = 10.; // translation x
        let unit = [7u8; UNIT_RECORD];
        let g = pack(&[light([1., 2., 3.], 1), light([4., 5., 6.], 2)], Some(&unit), &view).unwrap();
        assert_eq!(u32::from_le_bytes(g.count), (2 << 6) | (1 << 24));
        assert_eq!((g.points(), g.has_unit()), (2, true));
        let w = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([w(&g.grid, 0), w(&g.grid, 1), w(&g.grid, 2), w(&g.grid, 3)], [0, 3, 6, 0]);
        let f = |i: usize| f32::from_le_bytes(g.data[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!([f(0), f(1), f(2)], [11., 2., -3.]); // view*diag(1,1,-1,1)
        assert_eq!([f(12), f(13), f(14)], [14., 5., -6.]);
        assert_eq!(&g.data[12..48], &[1u8; 36][..], "non-position payload preserved");
        assert_eq!(g.data.len(), 160);
    }
    /// diablo D3: decals first (bases 7i), points shifted to 7D + 3i, count bits 0..5; D == 0 unchanged.
    #[test]
    fn decals_pack_before_points_and_zero_decals_change_nothing() {
        let mut view = ident();
        view[12] = 10.;
        let unit = [7u8; UNIT_RECORD];
        let pts = [light([1., 2., 3.], 1), light([4., 5., 6.], 2)];
        let plain = pack(&pts, Some(&unit), &view).unwrap();
        assert_eq!(pack_decals(&[], &pts, Some(&unit), &view).unwrap(), plain);
        let decals = [[0xd1u8; DECAL_RECORD], [0xd2u8; DECAL_RECORD]];
        let g = pack_decals(&decals, &pts, Some(&unit), &view).unwrap();
        assert_eq!(u32::from_le_bytes(g.count), 2 | (2 << 6) | (1 << 24));
        assert_eq!((g.decals(), g.points(), g.has_unit()), (2, 2, true));
        let w = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!((0..6).map(|i| w(&g.grid, i)).collect::<Vec<_>>(), [0, 7, 14, 17, 20, 0]);
        assert_eq!(&g.data[..112], &[0xd1u8; 112][..], "decal record verbatim");
        assert_eq!(&g.data[224..224 + 96], &plain.data[..96], "points follow the decals unchanged");
        assert_eq!(&g.data[320..384], &plain.data[96..160], "unit record after the points");
        let a = decal_attachment(&view);
        assert_eq!((a[2][2], a[3][0]), (-1., 10.));
        assert!(pack_decals(&[[0u8; DECAL_RECORD]; 64], &[], None, &view).is_err());
    }

    #[test]
    fn tile_into_matches_tile_verbatim_across_shrinking_frames() {
        let id = ident();
        let mut a = light([-0.5, 0.5, 0.0], 1);
        a.record[28..32].copy_from_slice(&0.35f32.to_le_bytes());
        let mut b = light([0.5, -0.5, 0.0], 2);
        b.record[28..32].copy_from_slice(&0.25f32.to_le_bytes());
        let unit = [7u8; UNIT_RECORD];
        let mut scratch = TileScratch::default();
        let mut reused = TiledLights::empty();

        // Frame 1: two lights + unit
        let pts2 = [a.clone(), b];
        let one2 = pack(&pts2, Some(&unit), &id).unwrap();
        let want2 = tile_lights(&one2, &pts2, &id, &id, [3200, 2000], true).unwrap();
        tile_into(&one2, &pts2, &id, &id, [3200, 2000], true, &mut scratch, &mut reused).unwrap();
        assert_eq!(reused, want2);
        assert!(reused.eq_used(&want2));

        // Frame 2: shrink to one light + unit (verifies shrunk tails are zeroed identically)
        let pts1 = [a];
        let one1 = pack(&pts1, Some(&unit), &id).unwrap();
        let want1 = tile_lights(&one1, &pts1, &id, &id, [3200, 2000], true).unwrap();
        assert!(!reused.eq_used(&want1));
        tile_into(&one1, &pts1, &id, &id, [3200, 2000], true, &mut scratch, &mut reused).unwrap();
        assert_eq!(reused, want1);
        assert!(reused.eq_used(&want1));
    }

    #[test]
    fn tile_diff_batch_matches_write_tiled() {
        let id = ident();
        let mut a = light([-0.5, 0.5, 0.0], 1);
        a.record[28..32].copy_from_slice(&0.35f32.to_le_bytes());
        let mut b = light([0.5, -0.5, 0.0], 2);
        b.record[28..32].copy_from_slice(&0.25f32.to_le_bytes());
        let unit = [7u8; UNIT_RECORD];
        let one1 = pack(&[a.clone()], Some(&unit), &id).unwrap();
        let t1 = tile_lights(&one1, &[a.clone()], &id, &id, [1920, 1080], true).unwrap();
        let one2 = pack(&[a.clone(), b.clone()], Some(&unit), &id).unwrap();
        let t2 = tile_lights(&one2, &[a, b], &id, &id, [1920, 1080], true).unwrap();

        // Check diff_tiled against the exact legacy run-merging algorithm.
        for (new, old) in [(&t1, None), (&t2, Some(&t1)), (&t2, Some(&t2)), (&t1, Some(&t2))] {
            let diff = diff_tiled(new, old);
            let changed = |t: usize| {
                let (len, at) = (new.used[t] as usize * 4, t * GRID_BYTES);
                len != 0 && old.map_or(true, |o| o.used[t] != new.used[t] || o.rows[at..at + len] != new.rows[at..at + len])
            };
            let mut want_runs = Vec::new();
            let mut want_rows = 0u32;
            let mut want_bytes = 0u32;
            let mut t = 0;
            while t < TILE_COUNT {
                if !changed(t) {
                    t += 1;
                    continue;
                }
                let (first, mut last, mut u) = (t, t, t + 1);
                while u < TILE_COUNT && u - last <= RUN_BRIDGE_ROWS {
                    if changed(u) {
                        last = u;
                    }
                    u += 1;
                }
                let (lo, hi) = (first * GRID_BYTES, last * GRID_BYTES + new.used[last] as usize * 4);
                want_runs.push((lo, hi));
                want_rows += (first..=last).filter(|&i| changed(i)).count() as u32;
                want_bytes += (hi - lo) as u32;
                t = last + 1;
            }
            assert_eq!(diff.count_changed, old.map_or(true, |o| o.count != new.count));
            assert_eq!(diff.runs, want_runs);
            assert_eq!(diff.changed_rows, want_rows);
            assert_eq!(diff.total_bytes, want_bytes);
        }
        assert!(diff_tiled(&t2, Some(&t2)).is_empty());
    }

    fn tiled_with_entries(rows: &[(usize, u16, u8)]) -> TiledLights {
        let mut t = TiledLights::empty();
        for &(tile, used, tag) in rows {
            t.used[tile] = used;
            t.rows[tile * GRID_BYTES..tile * GRID_BYTES + used as usize * 4].fill(tag);
        }
        t
    }

    /// Bytes of `diff` replayed on a copy of `old` (the GPU buffer), compared on every readable row of `new`.
    fn replay_covers_every_readable_row(new: &TiledLights, old: &TiledLights, diff: &TileDiff) -> bool {
        let mut gpu = old.rows.clone();
        for &(a, b) in &diff.runs {
            gpu[a..b].copy_from_slice(&new.rows[a..b]);
        }
        (0..TILE_COUNT).all(|t| {
            let (at, len) = (t * GRID_BYTES, new.used[t] as usize * 4);
            gpu[at..at + len] == new.rows[at..at + len]
        })
    }

    #[test]
    fn diff_tiled_bridges_at_most_one_unchanged_row_and_never_skips_a_changed_row() {
        assert_eq!(RUN_BRIDGE_ROWS, 2);
        // A moving combat projectile light: changed rows 100, 102 (one unchanged between), 105 (two between), 106 and 140.
        let still: Vec<_> = [100, 101, 102, 103, 104, 105, 106, 140].iter().map(|&t| (t, 8u16, 1u8)).collect();
        let old = tiled_with_entries(&still);
        let moved: Vec<_> = still.iter().map(|&(t, u, tag)| (t, u, if [100, 102, 105, 106, 140].contains(&t) { 2 } else { tag })).collect();
        let new = tiled_with_entries(&moved);
        let diff = diff_tiled(&new, Some(&old));
        let at = |t: usize| t * GRID_BYTES;
        assert_eq!(diff.runs, vec![(at(100), at(102) + 32), (at(105), at(106) + 32), (at(140), at(140) + 32)]);
        assert_eq!(diff.changed_rows, 5);
        // Only row 101 is uploaded without a change; rows 103 and 104 are left out.
        assert_eq!(diff.total_bytes as usize, (2 * GRID_BYTES + 32) + (GRID_BYTES + 32) + 32);
        assert!(replay_covers_every_readable_row(&new, &old, &diff));
    }

    #[test]
    fn diff_tiled_uploads_fewer_unchanged_rows_than_a_four_row_bridge_for_sparse_rows() {
        let mut rng = 0x9e37_79b9u32;
        let mut next = move |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng as usize % n
        };
        let (mut tight, mut wide, mut changed_total) = (0usize, 0usize, 0usize);
        for _ in 0..200 {
            let mut base = Vec::new();
            for t in 0..TILE_COUNT {
                if next(3) == 0 {
                    base.push((t, 1 + next(32) as u16, 1u8));
                }
            }
            let old = tiled_with_entries(&base);
            let flips: std::collections::BTreeSet<usize> = (0..8).map(|_| base[next(base.len())].0).collect();
            let moved: Vec<_> = base.iter().map(|&(t, u, tag)| (t, u, if flips.contains(&t) { 2 } else { tag })).collect();
            let new = tiled_with_entries(&moved);
            let diff = diff_tiled(&new, Some(&old));
            assert!(replay_covers_every_readable_row(&new, &old, &diff), "a changed row was not uploaded");
            assert_eq!(diff.changed_rows as usize, flips.len());
            assert!(diff.runs.windows(2).all(|w| w[0].1 <= w[1].0), "runs overlap");
            let legacy = legacy_run_bytes(&new, Some(&old), 4);
            assert!(diff.total_bytes as usize <= legacy, "{} > {legacy}", diff.total_bytes);
            tight += diff.total_bytes as usize;
            wide += legacy;
            changed_total += flips.len();
        }
        assert!(changed_total > 0 && tight < wide, "tight {tight} wide {wide}");
    }

    /// The former run merge with an explicit bridge distance, as reference bytes.
    fn legacy_run_bytes(new: &TiledLights, old: Option<&TiledLights>, bridge: usize) -> usize {
        let changed = |t: usize| {
            let (len, at) = (new.used[t] as usize * 4, t * GRID_BYTES);
            len != 0 && old.map_or(true, |o| o.used[t] != new.used[t] || o.rows[at..at + len] != new.rows[at..at + len])
        };
        let (mut bytes, mut t) = (0, 0);
        while t < TILE_COUNT {
            if !changed(t) {
                t += 1;
                continue;
            }
            let (first, mut last, mut u) = (t, t, t + 1);
            while u < TILE_COUNT && u - last <= bridge {
                if changed(u) {
                    last = u;
                }
                u += 1;
            }
            bytes += last * GRID_BYTES + new.used[last] as usize * 4 - first * GRID_BYTES;
            t = last + 1;
        }
        bytes
    }

    #[test]
    fn tile_into_vp_fast_matches_legacy() {
        // Non-trivial rotated/translated view + perspective projection.
        let view = [
            0.70710677, -0.4082483, 0.57735026, 0.0,
            0.0, 0.8164966, 0.57735026, 0.0,
            -0.70710677, -0.4082483, 0.57735026, 0.0,
            -12.0, -8.0, 45.0, 1.0,
        ];
        let proj = [
            1.2, 0.0, 0.0, 0.0,
            0.0, 2.1333, 0.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
            0.0, 0.0, 1.0, 0.0,
        ];
        let mut pts = Vec::new();
        for i in 0..12 {
            let mut p = light([-15.0 + i as f32 * 3.1, 1.5, -10.0 + (i % 4) as f32 * 5.0], i as u8 + 1);
            p.record[28..32].copy_from_slice(&(6.0 + (i % 3) as f32 * 4.0).to_le_bytes());
            pts.push(p);
        }
        let unit = [9u8; UNIT_RECORD];
        let one = pack(&pts, Some(&unit), &view).unwrap();
        let mut scratch = TileScratch::default();
        let mut fast = TiledLights::empty();
        tile_into(&one, &pts, &view, &proj, [1920, 1080], true, &mut scratch, &mut fast).unwrap();
        // Verify fast vp projection produces identical clip coordinates within float rounding (<= 1e-3)
        // and exact same tile counts against legacy two-step mul(mul(v, view), proj).
        let mul4 = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] {
            std::array::from_fn(|c| (0..4).map(|r| v[r] * m[r * 4 + c]).sum())
        };
        let vp: [f32; 16] = std::array::from_fn(|i| {
            let (r, c) = (i / 4, i % 4);
            (0..4).map(|k| view[r * 4 + k] * proj[k * 4 + c]).sum()
        });
        for p in &pts {
            let f = |c: usize| f32::from_le_bytes(p.record[c * 4..c * 4 + 4].try_into().unwrap());
            let (pos, r) = ([f(0), f(1), f(2)], f(7) * 1.001);
            let cc = mul4([pos[0], pos[1], pos[2], 1.0], &vp);
            let rx = [r * vp[0], r * vp[1], r * vp[2], r * vp[3]];
            let ry = [r * vp[4], r * vp[5], r * vp[6], r * vp[7]];
            let rz = [r * vp[8], r * vp[9], r * vp[10], r * vp[11]];
            for k in 0..8 {
                let legacy = mul4(
                    mul4([pos[0] + if k & 1 == 0 { -r } else { r }, pos[1] + if k & 2 == 0 { -r } else { r }, pos[2] + if k & 4 == 0 { -r } else { r }, 1.0], &view),
                    &proj,
                );
                let sx = if k & 1 == 0 { -1.0_f32 } else { 1.0_f32 };
                let sy = if k & 2 == 0 { -1.0_f32 } else { 1.0_f32 };
                let sz = if k & 4 == 0 { -1.0_f32 } else { 1.0_f32 };
                let got = [
                    cc[0] + sx * rx[0] + sy * ry[0] + sz * rz[0],
                    cc[1] + sx * rx[1] + sy * ry[1] + sz * rz[1],
                    cc[2] + sx * rx[2] + sy * ry[2] + sz * rz[2],
                    cc[3] + sx * rx[3] + sy * ry[3] + sz * rz[3],
                ];
                for c in 0..4 {
                    assert!((got[c] - legacy[c]).abs() < 1e-3, "corner {k} comp {c}: got={} legacy={}", got[c], legacy[c]);
                }
            }
        }
        assert!(fast.sum_points > 0);
    }

    #[test]
    fn vfx_lighting_quality_gates_particle_lights_by_class() {
        use d2r_quality::vfx_lighting::Tier;

        // Low (budget 0/0): rejects all particle lights while keeping object lights intact.
        let mut low = MapLightSources::streamed_blood_moor();
        let mut camp = light([1., 0., 0.], 1);
        camp.label = "camp fire #1".into();
        let mut cast = light([2., 0., 0.], 2);
        cast.label = "cast firebolt #0".into();
        let mut obj = light([3., 0., 0.], 3);
        obj.owner = LightOwner::Object;
        obj.label = "camp obj torch".into();
        assert!(!low.admit_point_with_vfx_lighting(camp.clone(), T8_BYTES, Tier::LOW));
        assert!(!low.admit_point_with_vfx_lighting(cast.clone(), T8_BYTES, Tier::LOW));
        assert!(low.admit_point_with_vfx_lighting(obj.clone(), T8_BYTES, Tier::LOW));
        assert_eq!(low.points.len(), 1);
        assert!(low.withheld.is_empty(), "tier gating does not spam per-frame withhold log");

        // Medium (class 0 = 24, class 2 = 48, shared particle counter):
        let mut med = MapLightSources::streamed_blood_moor();
        for i in 0..30 {
            let mut l = cast.clone();
            l.label = format!("cast firebolt #{i}");
            assert_eq!(med.admit_point_with_vfx_lighting(l, T8_BYTES, Tier::MEDIUM), i < 24, "cast {i}");
        }
        assert_eq!(med.points.len(), 24);
        // Shared counter is at 24: environment lights (class 2, budget 48) can still admit 24 more (up to 48).
        for i in 0..30 {
            let mut l = camp.clone();
            l.label = format!("camp fire #{i}");
            assert_eq!(med.admit_point_with_vfx_lighting(l, T8_BYTES, Tier::MEDIUM), i < 24, "camp {i}");
        }
        assert_eq!(med.points.len(), 48);
        // Object lights are unaffected by the particle light budget and fit up to MAX_POINTS (128).
        assert!(med.admit_point_with_vfx_lighting(obj, T8_BYTES, Tier::MEDIUM));
        assert_eq!(med.points.len(), 49);

        // High and Ultra admit particle lights up to the host grid cap (MAX_POINTS).
        for tier in [Tier::HIGH, Tier::ULTRA] {
            let mut s = MapLightSources::streamed_blood_moor();
            for i in 0..MAX_POINTS {
                let mut l = cast.clone();
                l.label = format!("cast #{i}");
                assert!(s.admit_point_with_vfx_lighting(l, T8_BYTES, tier), "{tier:?} #{i}");
            }
            assert_eq!(s.points.len(), MAX_POINTS);
        }
    }

    fn make_real_light(owner: LightOwner, label: &str, pos: [f32; 3], power: f32, range: f32) -> WorldPointLight {
        let def = PointLightDefinition {
            color: [1.0, 0.6, 0.2],
            power,
            radius: range,
            attenuation: 4.0,
            diffuse_contribution: 1.0,
            specular_contribution: 1.0,
        };
        WorldPointLight {
            owner,
            label: label.to_owned(),
            record: point_light_record(pos, &def).unwrap(),
        }
    }

    #[test]
    fn priority_scheduler_prevents_static_lights_from_starving_spells_and_torches() {
        use d2r_quality::vfx_lighting::Tier;
        let anchor = [0.0, 0.0, 0.0];
        let mut sources = MapLightSources::default();
        let mut candidates = Vec::new();
        // 144 static world lights spread from 15..303 units away (more than MAX_POINTS = 128).
        let static_count = MAX_POINTS + 16;
        for i in 0..static_count {
            let d = 15.0 + i as f32 * 2.0;
            candidates.push(make_real_light(
                LightOwner::Object,
                &format!("camp piece 0 static_{i:03}"),
                [d, 2.0, 0.0],
                200.0,
                20.0,
            ));
        }
        // Near-hero spells (Fireball, Meteor, Warlock eldritch) + torch + shrine.
        candidates.push(make_real_light(LightOwner::Particle, "cast fireball #0", [6.0, 2.0, 0.0], 5000.0, 20.0));
        candidates.push(make_real_light(LightOwner::Particle, "cast meteor #1", [10.0, 2.0, 0.0], 8000.0, 30.0));
        candidates.push(make_real_light(LightOwner::Particle, "camp fire #10", [8.0, 2.0, 0.0], 1000.0, 25.0));
        candidates.push(make_real_light(LightOwner::Particle, "objfx light #20", [12.0, 2.0, 0.0], 1500.0, 22.0));

        let evicted = sources.schedule_frame_lights(candidates, anchor, T8_BYTES, Tier::ULTRA);
        assert_eq!(sources.points.len(), MAX_POINTS);
        assert_eq!(evicted, 20);
        // Spells, campfire, and shrine MUST win slots ahead of far static lights.
        assert!(sources.points.iter().any(|l| l.label == "cast fireball #0"));
        assert!(sources.points.iter().any(|l| l.label == "cast meteor #1"));
        assert!(sources.points.iter().any(|l| l.label == "camp fire #10"));
        assert!(sources.points.iter().any(|l| l.label == "objfx light #20"));
        // Farthest static light evicted cleanly.
        assert!(sources.points.iter().all(|l| l.label != format!("camp piece 0 static_{:03}", static_count - 1)));
        // Near-hero spell keeps exact un-attenuated photometry.
        let fb = sources.points.iter().find(|l| l.label == "cast fireball #0").unwrap();
        let expected_power = 5000.0f32 * f32::from_bits(0x3da2_f983);
        assert!((light_record_scaled_power(&fb.record) - expected_power).abs() < 1e-3);
    }

    #[test]
    fn priority_scheduler_hysteresis_stabilizes_boundary_lights_and_clears_on_teardown() {
        use d2r_quality::vfx_lighting::Tier;
        let anchor = [0.0, 0.0, 0.0];
        let mut sources = MapLightSources::default();
        // Small t8 budget holding 2 point lights (t8 = 160 bytes -> cap = 2).
        let a = make_real_light(LightOwner::Object, "camp piece 0 a", [30.0, 0.0, 0.0], 500.0, 15.0);
        let b = make_real_light(LightOwner::Object, "camp piece 0 b", [31.0, 0.0, 0.0], 500.0, 15.0);
        let c = make_real_light(LightOwner::Object, "camp piece 0 c", [31.5, 0.0, 0.0], 500.0, 15.0);
        let evicted = sources.schedule_frame_lights(vec![a.clone(), b.clone(), c.clone()], anchor, 160, Tier::ULTRA);
        assert_eq!(evicted, 1);
        assert_eq!(sources.points.len(), 2);
        assert!(sources.points.iter().any(|l| l.label == "camp piece 0 b"));

        // On frame 2, `c` moves slightly closer than `b` (within hysteresis band): `b` keeps its slot without thrashing!
        let c_nudge = make_real_light(LightOwner::Object, "camp piece 0 c", [30.5, 0.0, 0.0], 500.0, 15.0);
        sources.schedule_frame_lights(vec![a, b, c_nudge], anchor, 160, Tier::ULTRA);
        assert!(sources.points.iter().any(|l| l.label == "camp piece 0 b"), "retained light must hold slot across minor jitter");

        // Degenerate zero-power/NaN lights are filtered out and teardown clear leaves zero stale lights.
        let mut bad = make_real_light(LightOwner::Particle, "cast broken", [1.0, 0.0, 0.0], 0.0, 10.0);
        bad.record[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
        sources.schedule_frame_lights(vec![bad], anchor, T8_BYTES, Tier::ULTRA);
        assert!(sources.points.is_empty(), "non-finite/zero-power light must be rejected");

        sources.unit = Some(player_unit_light([0.0; 3]));
        sources.clear_all();
        assert!(sources.points.is_empty() && sources.unit.is_none() && sources.spots.is_empty() && sources.world_casters.is_empty());
    }

    fn gameplay_test_view(focus: [f32; 3]) -> [f32; 16] {
        // Fixed 45 deg yaw / 30 deg pitch gameplay rotation (`GAMEPLAY_NATIVE_ROTATION`), flipped Z.
        let rot: [f32; 9] = [
            0.707_106_83, -0.353_553_44, 0.612_372_46,
            2.980_232_2e-8, 0.866_025_5, 0.5,
            -0.707_106_83, -0.353_553_38, 0.612_372_46,
        ];
        let mut view = [0.0f32; 16];
        for r in 0..3 {
            for c in 0..3 {
                view[r * 4 + c] = rot[r * 3 + c] * if c == 2 { -1.0 } else { 1.0 };
            }
        }
        let eye = [
            focus[0] - 885.0 * view[2],
            focus[1] - 885.0 * view[6],
            focus[2] - 885.0 * view[10],
        ];
        for c in 0..3 {
            view[12 + c] = -(eye[0] * view[c] + eye[1] * view[4 + c] + eye[2] * view[8 + c]);
        }
        view[15] = 1.0;
        view
    }

    fn gameplay_test_ortho_proj() -> [f32; 16] {
        // 16:9 mode-1 gameplay orthographic extent: 94.281 x 53.033 HD units.
        let mut proj = [0.0f32; 16];
        proj[0] = 2.0 / 94.281;
        proj[5] = 2.0 / 53.033;
        proj[15] = 1.0;
        proj
    }

    fn gameplay_test_persp_proj() -> [f32; 16] {
        // 16:9 reversed infinite gameplay perspective projection.
        let mut proj = [0.0f32; 16];
        proj[0] = 18.750_002;
        proj[5] = 33.333_336;
        proj[11] = 1.0;
        proj[14] = 10.0;
        proj
    }

    fn tile_point_entries(t: &TiledLights, tile_idx: usize) -> Vec<u32> {
        let word = u32::from_le_bytes(t.count[tile_idx * 4..tile_idx * 4 + 4].try_into().unwrap());
        let decals = (word & 63) as usize;
        let pts = ((word >> 6) & 1023) as usize;
        let row = &t.rows[tile_idx * GRID_BYTES..];
        (0..pts)
            .map(|j| u32::from_le_bytes(row[(decals + j) * 4..(decals + j) * 4 + 4].try_into().unwrap()))
            .collect()
    }

    #[test]
    fn tile_corner_rejection_conservatively_covers_projected_samples() {
        let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] {
            std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum())
        };
        let norm = |a: f32, b: f32, c: f32| (a * a + b * b + c * c).sqrt();
        let assert_case = |label: &str, view: &[f32; 16], proj: &[f32; 16], extent: [u32; 2], specs: &[([f32; 3], f32)]| -> (u32, u32) {
            let pts: Vec<WorldPointLight> = specs
                .iter()
                .enumerate()
                .map(|(k, &(pos, range))| {
                    let mut l = light(pos, (k % 250 + 1) as u8);
                    l.record[28..32].copy_from_slice(&range.to_le_bytes());
                    l
                })
                .collect();
            let unit = [7u8; UNIT_RECORD];
            let one = pack(&pts, Some(&unit), view).unwrap();
            let rect = tile_decals_with_corners(&one, &[], &pts, view, proj, extent, true, false).unwrap();
            let clipped = tile_decals_with_corners(&one, &[], &pts, view, proj, extent, true, true).unwrap();

            // Clipped lists must be exact order-preserving subsequences of the rectangle lists.
            for t in 0..TILE_COUNT {
                let r_entries = tile_point_entries(&rect, t);
                let c_entries = tile_point_entries(&clipped, t);
                let mut ri = 0usize;
                for &ce in &c_entries {
                    while ri < r_entries.len() && r_entries[ri] != ce {
                        ri += 1;
                    }
                    assert!(ri < r_entries.len(), "{label}: tile {t} entry {ce} missing or out of order");
                    ri += 1;
                }
                // Unit entry follows at the end of every tile row unchanged.
                let r_unit = u32::from_le_bytes(rect.rows[t * GRID_BYTES + (rect.used[t] as usize - 1) * 4..t * GRID_BYTES + rect.used[t] as usize * 4].try_into().unwrap());
                let c_unit = u32::from_le_bytes(clipped.rows[t * GRID_BYTES + (clipped.used[t] as usize - 1) * 4..t * GRID_BYTES + clipped.used[t] as usize * 4].try_into().unwrap());
                assert_eq!(c_unit, r_unit, "{label}: tile {t} unit entry");
            }

            // Every projected point inside each light's conservative world range sphere must be listed.
            let stretch = (0..3)
                .map(|i| norm(view[i * 4], view[i * 4 + 1], view[i * 4 + 2]).min(norm(view[i], view[4 + i], view[8 + i])))
                .fold(f32::MAX, f32::min);
            let (w, h) = (extent[0] as f32, extent[1] as f32);
            let [tw, th] = TILES.map(|v| v as usize);
            let (cw, ch) = (w / tw as f32, h / th as f32);
            for (idx, &(pos, range)) in specs.iter().enumerate() {
                let want_entry = (idx * 3) as u32;
                let world_r = range / stretch;
                let check_pt = |p: [f32; 3]| {
                    let c = mul(mul([p[0], p[1], p[2], 1.0], view), proj);
                    if c[3] <= 1e-3 || !c.iter().all(|v| v.is_finite()) {
                        return;
                    }
                    let (px, py) = ((c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h);
                    if (0.0..w).contains(&px) && (0.0..h).contains(&py) {
                        let tx = ((px / cw) as usize).min(tw - 1);
                        let ty = ((py / ch) as usize).min(th - 1);
                        let entries = tile_point_entries(&clipped, ty * tw + tx);
                        assert!(
                            entries.contains(&want_entry),
                            "{label}: light {idx} sample at pixel ({px:.1}, {py:.1}) missed tile ({tx}, {ty})"
                        );
                    }
                };
                check_pt(pos);
                for a in 0..20 {
                    let th_ang = (a as f32 + 0.5) / 20.0 * std::f32::consts::PI;
                    let (st, ct) = th_ang.sin_cos();
                    for b in 0..40 {
                        let ph_ang = b as f32 / 40.0 * std::f32::consts::TAU;
                        let (sp, cp) = ph_ang.sin_cos();
                        let dir = [st * cp, st * sp, ct];
                        for s in [1.0f32, 0.85, 0.5, 0.1] {
                            check_pt([
                                pos[0] + dir[0] * world_r * s,
                                pos[1] + dir[1] * world_r * s,
                                pos[2] + dir[2] * world_r * s,
                            ]);
                        }
                    }
                }
            }
            (rect.sum_points, clipped.sum_points)
        };

        // 1 & 2: 4K gameplay orthographic and perspective cameras with 24 overlapping cast lights.
        let focus = [2454.5f32, 0.0, 421.0];
        let view_g = gameplay_test_view(focus);
        let cast_lights: Vec<([f32; 3], f32)> = (0..24)
            .map(|i| {
                let ang = i as f32 * 0.71;
                let dist = (i % 7) as f32 * 5.5;
                let pos = [focus[0] + dist * ang.cos(), focus[1] + (i % 4) as f32 * 1.5, focus[2] + dist * ang.sin()];
                let range = 8.0 + (i % 6) as f32 * 4.5;
                (pos, range)
            })
            .collect();
        let (rect_ortho, clip_ortho) = assert_case("4K gameplay ortho", &view_g, &gameplay_test_ortho_proj(), [3840, 2160], &cast_lights);
        assert!(clip_ortho < rect_ortho, "4K ortho must reject false-positive corners: {clip_ortho} vs {rect_ortho}");
        let (rect_persp, clip_persp) = assert_case("4K gameplay persp", &view_g, &gameplay_test_persp_proj(), [3840, 2160], &cast_lights);
        assert!(clip_persp < rect_persp, "4K persp must reject false-positive corners: {clip_persp} vs {rect_persp}");

        // 3: Wide perspective camera at oblique yaw/pitch.
        let (sy, cy, sp, cp) = (0.70710678f32, 0.70710678f32, 0.81915204f32, 0.57357644f32);
        let yaw = [cy, sy, 0.0, 0.0, -sy, cy, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        let pitch = [1.0, 0.0, 0.0, 0.0, 0.0, cp, sp, 0.0, 0.0, -sp, cp, 0.0, 0.0, 0.0, 40.0, 1.0];
        let mm = |a: &[f32; 16], b: &[f32; 16]| -> [f32; 16] { std::array::from_fn(|i| (0..4).map(|j| a[(i / 4) * 4 + j] * b[j * 4 + i % 4]).sum()) };
        let view_wide = mm(&yaw, &pitch);
        let mut proj_wide = [0.0f32; 16];
        (proj_wide[0], proj_wide[5], proj_wide[10], proj_wide[11], proj_wide[14]) = (2.0, 3.2, 1.0, 1.0, -0.1);
        let wide_lights = [
            ([0.0, 0.0, 0.0], 6.0),
            ([9.0, -4.0, 1.0], 3.0),
            ([-14.0, 10.0, 0.5], 8.0),
            ([3.0, 22.0, 2.0], 5.0),
            ([0.0, -30.0, 0.0], 12.0),
            ([5.0, 5.0, 30.0], 9.5),
            ([-60.0, 0.0, 0.0], 4.0),
        ];
        let (rect_wide, clip_wide) = assert_case("wide persp", &view_wide, &proj_wide, [3200, 2000], &wide_lights);
        assert!(clip_wide < rect_wide, "wide persp must reject corners: {clip_wide} vs {rect_wide}");

        // 4: Extreme 90 deg FOV perspective camera.
        let mut view_fov90 = ident();
        view_fov90[14] = 20.0;
        let mut proj_fov90 = [0.0f32; 16];
        (proj_fov90[0], proj_fov90[5], proj_fov90[10], proj_fov90[11], proj_fov90[14]) = (1.0, 16.0 / 9.0, 0.0, 1.0, 0.5);
        let fov90_lights = [
            ([0.0, 0.0, 0.0], 7.0),
            ([8.0, 4.0, 2.0], 6.0),
            ([-12.0, -6.0, 5.0], 8.0),
            ([18.0, 10.0, 0.0], 6.5),
        ];
        let (rect_90, clip_90) = assert_case("90deg persp", &view_fov90, &proj_fov90, [1920, 1080], &fov90_lights);
        assert!(clip_90 < rect_90, "90deg persp must reject corners: {clip_90} vs {rect_90}");

        // 5: Reflected and non-uniformly scaled view matrix (`stretch = 2.0`, det < 0).
        let view_scaled = [
            -2.0, 0.0, 0.0, 0.0,
            0.0, 3.0, 0.0, 0.0,
            0.0, 0.0, 2.0, 0.0,
            0.0, 0.0, 40.0, 1.0,
        ];
        let mut proj_scaled = [0.0f32; 16];
        (proj_scaled[0], proj_scaled[5], proj_scaled[11], proj_scaled[14]) = (1.5, 2.4, 1.0, 0.5);
        let scaled_lights = [([0.0, 0.0, 0.0], 14.0), ([4.0, -2.0, 3.0], 10.0), ([-6.0, 3.0, -2.0], 12.0)];
        let (rect_sc, clip_sc) = assert_case("reflected scaled view", &view_scaled, &proj_scaled, [1920, 1080], &scaled_lights);
        assert!(clip_sc < rect_sc, "reflected scaled view must reject corners: {clip_sc} vs {rect_sc}");
    }

    #[test]
    fn tile_corner_rejection_edge_cases_and_fallbacks() {
        let id = ident();
        let make = |pos: [f32; 3], range: f32, tag: u8| {
            let mut l = light(pos, tag);
            l.record[28..32].copy_from_slice(&range.to_le_bytes());
            l
        };

        // 1. `planes = false` never invokes corner rejection.
        let a = make([-0.5, 0.5, 0.0], 0.1, 1);
        let one_a = pack(std::slice::from_ref(&a), None, &id).unwrap();
        let no_planes_off = tile_decals_with_corners(&one_a, &[], std::slice::from_ref(&a), &id, &id, [3200, 2000], false, false).unwrap();
        let no_planes_on = tile_decals_with_corners(&one_a, &[], std::slice::from_ref(&a), &id, &id, [3200, 2000], false, true).unwrap();
        assert_eq!(no_planes_on, no_planes_off);

        // 2. Zero-range light still lists its center tile.
        let zero = make([0.0, 0.0, 0.0], 0.0, 2);
        let one_zero = pack(std::slice::from_ref(&zero), None, &id).unwrap();
        let t_zero = tile_decals_with_corners(&one_zero, &[], std::slice::from_ref(&zero), &id, &id, [3200, 2000], true, true).unwrap();
        assert!(t_zero.sum_points >= 1);
        assert!(!tile_point_entries(&t_zero, 10 * 32 + 16).is_empty());

        // 3. Sphere crossing clip_w = 0 falls back cleanly to the rectangle (all 640 tiles).
        let mut persp = id;
        persp[11] = 1.0;
        persp[15] = 0.0;
        let near = make([0.0, 0.0, 0.05], 0.1, 3);
        let one_near = pack(std::slice::from_ref(&near), None, &id).unwrap();
        let near_rect = tile_decals_with_corners(&one_near, &[], std::slice::from_ref(&near), &id, &persp, [3200, 2000], true, false).unwrap();
        let near_clip = tile_decals_with_corners(&one_near, &[], std::slice::from_ref(&near), &id, &persp, [3200, 2000], true, true).unwrap();
        assert_eq!(near_clip, near_rect);
        assert_eq!(near_clip.sum_points, 640);

        // 4. AABB corner pokes behind clip_w = 0 (`all = true`) while the sphere itself is strictly in front.
        // Forward axis is (1, 1, 1)/sqrt(3): sphere at z_view = 13 with r = 10 has min z_view = +3 > 0,
        // while AABB corner (-r, -r, -r) has z_view = 13 - 10*sqrt(3) = -4.32 < 0.
        let inv_s2 = std::f32::consts::FRAC_1_SQRT_2;
        let inv_s3 = 1.0f32 / 3.0f32.sqrt();
        let inv_s6 = 1.0f32 / 6.0f32.sqrt();
        let view_diag = [
            inv_s2, -inv_s6, inv_s3, 0.0,
            -inv_s2, -inv_s6, inv_s3, 0.0,
            0.0, 2.0 * inv_s6, inv_s3, 0.0,
            0.0, 0.0, 13.0, 1.0,
        ];
        let mut proj_diag = [0.0f32; 16];
        (proj_diag[0], proj_diag[5], proj_diag[11], proj_diag[14]) = (0.6, 1.0, 1.0, 0.5);
        let corner_behind = make([0.0, 0.0, 0.0], 10.0, 4);
        let one_cb = pack(std::slice::from_ref(&corner_behind), None, &view_diag).unwrap();
        let cb_rect = tile_decals_with_corners(&one_cb, &[], std::slice::from_ref(&corner_behind), &view_diag, &proj_diag, [1920, 1080], true, false).unwrap();
        let cb_clip = tile_decals_with_corners(&one_cb, &[], std::slice::from_ref(&corner_behind), &view_diag, &proj_diag, [1920, 1080], true, true).unwrap();
        assert!(cb_clip.sum_points < cb_rect.sum_points, "all-fallback sphere should still reject corners: {} vs {}", cb_clip.sum_points, cb_rect.sum_points);
        let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum()) };
        for a_i in 0..16 {
            let th_ang = (a_i as f32 + 0.5) / 16.0 * std::f32::consts::PI;
            for b_i in 0..32 {
                let ph_ang = b_i as f32 / 32.0 * std::f32::consts::TAU;
                let p = [10.0 * th_ang.sin() * ph_ang.cos(), 10.0 * th_ang.sin() * ph_ang.sin(), 10.0 * th_ang.cos(), 1.0];
                let c = mul(mul(p, &view_diag), &proj_diag);
                if c[3] <= 1e-3 { continue; }
                let (px, py) = ((c[0] / c[3] * 0.5 + 0.5) * 1920.0, (0.5 - c[1] / c[3] * 0.5) * 1080.0);
                if (0.0..1920.0).contains(&px) && (0.0..1080.0).contains(&py) {
                    let tx = ((px / (1920.0 / 32.0)) as usize).min(31);
                    let ty = ((py / (1080.0 / 20.0)) as usize).min(19);
                    assert!(!tile_point_entries(&cb_clip, ty * 32 + tx).is_empty(), "all-fallback sphere sample missed ({tx}, {ty})");
                }
            }
        }

        // 5. Out-of-view light stays empty.
        let off = make([5.0, 0.0, 0.0], 0.5, 5);
        let one_off = pack(std::slice::from_ref(&off), None, &id).unwrap();
        assert_eq!(tile_decals_with_corners(&one_off, &[], std::slice::from_ref(&off), &id, &id, [3200, 2000], true, true).unwrap().sum_points, 0);

        // 6. Off-screen corner light whose AABB overlaps tile (31, 19) but whose sphere misses widened (31, 19).
        let corner_off = make([1.08, -1.12, 0.0], 0.125, 6);
        let one_co = pack(std::slice::from_ref(&corner_off), None, &id).unwrap();
        let co_rect = tile_decals_with_corners(&one_co, &[], std::slice::from_ref(&corner_off), &id, &id, [3200, 2000], true, false).unwrap();
        let co_clip = tile_decals_with_corners(&one_co, &[], std::slice::from_ref(&corner_off), &id, &id, [3200, 2000], true, true).unwrap();
        assert!(co_rect.sum_points >= 1, "axis-aligned box should include corner tile (31, 19)");
        assert_eq!(co_clip.sum_points, 0, "diagonal separating plane should reject off-screen corner sphere");

        // 7. Degenerate/invalid inputs fall back cleanly to the rectangle path without panicking.
        for bad_extent in [[0, 1080], [1920, 0]] {
            let r0 = tile_decals_with_corners(&one_a, &[], std::slice::from_ref(&a), &id, &id, bad_extent, true, false).unwrap();
            let r1 = tile_decals_with_corners(&one_a, &[], std::slice::from_ref(&a), &id, &id, bad_extent, true, true).unwrap();
            assert_eq!(r1, r0, "zero extent fallback {bad_extent:?}");
        }
        let mut nan_view = id;
        nan_view[0] = f32::NAN;
        assert!(CornerClipGrid::new(&nan_view, &id, [1920, 1080], 1.0).is_none());
        let mut inf_proj = id;
        inf_proj[5] = f32::INFINITY;
        assert!(CornerClipGrid::new(&id, &inf_proj, [1920, 1080], 1.0).is_none());
        assert!(CornerClipGrid::new(&id, &id, [1920, 1080], 1e-8).is_none());

        let neg_range = make([0.0, 0.0, 0.0], -2.0, 7);
        let one_neg = pack(std::slice::from_ref(&neg_range), None, &id).unwrap();
        let neg_rect = tile_decals_with_corners(&one_neg, &[], std::slice::from_ref(&neg_range), &id, &id, [3200, 2000], true, false).unwrap();
        let neg_clip = tile_decals_with_corners(&one_neg, &[], std::slice::from_ref(&neg_range), &id, &id, [3200, 2000], true, true).unwrap();
        assert_eq!(neg_clip, neg_rect);
    }

    #[test]
    fn tile_into_and_tile_lights_match_verbatim_with_corner_rejection() {
        let focus = [2454.5f32, 0.0, 421.0];
        let view = gameplay_test_view(focus);
        let unit = [7u8; UNIT_RECORD];
        let mut pts = Vec::new();
        for i in 0..8 {
            let ang = i as f32 * 0.85;
            let dist = (i % 4) as f32 * 6.0;
            let mut l = light([focus[0] + dist * ang.cos(), focus[1] + 2.0, focus[2] + dist * ang.sin()], i as u8 + 1);
            l.record[28..32].copy_from_slice(&(10.0 + (i % 3) as f32 * 6.0).to_le_bytes());
            pts.push(l);
        }
        // One simple decal record (same layout as `decals_bin_first_per_tile_and_corners_invert_the_record`).
        let mut rec = [0u8; DECAL_RECORD];
        for c in 0..3 {
            rec[(c * 4 + c) * 4..(c * 4 + c) * 4 + 4].copy_from_slice(&5.0f32.to_le_bytes());
        }
        let corners = decal_corners(&rec).unwrap();

        let mut scratch = TileScratch::default();
        let mut reused = TiledLights::empty();
        for (label, proj) in [("4K ortho", gameplay_test_ortho_proj()), ("4K persp", gameplay_test_persp_proj())] {
            for use_corners in [false, true] {
                // Full batch with decal + 8 lights + unit.
                let one_full = pack_decals(&[rec], &pts, Some(&unit), &view).unwrap();
                let fresh_full = tile_decals_with_corners(&one_full, &[corners], &pts, &view, &proj, [3840, 2160], true, use_corners).unwrap();
                tile_decals_into_with_corners(&one_full, &[corners], &pts, &view, &proj, [3840, 2160], true, use_corners, &mut scratch, &mut reused).unwrap();
                assert_eq!(reused, fresh_full, "{label} full corners={use_corners}");
                assert!(reused.eq_used(&fresh_full), "{label} full eq_used corners={use_corners}");

                // Shrinking frame (3 lights, no decals) verifies tail zeroing matches verbatim.
                let one_small = pack(&pts[..3], Some(&unit), &view).unwrap();
                let fresh_small = tile_decals_with_corners(&one_small, &[], &pts[..3], &view, &proj, [3840, 2160], true, use_corners).unwrap();
                tile_decals_into_with_corners(&one_small, &[], &pts[..3], &view, &proj, [3840, 2160], true, use_corners, &mut scratch, &mut reused).unwrap();
                assert_eq!(reused, fresh_small, "{label} small corners={use_corners}");
                assert!(reused.eq_used(&fresh_small), "{label} small eq_used corners={use_corners}");
            }
            // Public entrypoints stay equal too.
            let one_pub = pack(&pts, Some(&unit), &view).unwrap();
            let pub_fresh = tile_lights(&one_pub, &pts, &view, &proj, [3840, 2160], true).unwrap();
            tile_into(&one_pub, &pts, &view, &proj, [3840, 2160], true, &mut scratch, &mut reused).unwrap();
            assert_eq!(reused, pub_fresh, "{label} public tile_into == tile_lights");
        }
    }

    fn make_test_spot(label: &str, pos: [f32; 3], dir: [f32; 3], distance: f32, angle_deg: f32) -> crate::spot_lights::WorldSpotLight {
        let half = angle_deg.to_radians() * 0.5;
        let (sin_half, cos_half) = half.sin_cos();
        let solid = (std::f32::consts::TAU * (1.0 - cos_half)).max(1e-4);
        crate::spot_lights::WorldSpotLight {
            label: label.to_owned(),
            position: pos,
            direction: dir,
            power: 500.0 / solid,
            color: [1.0, 0.7, 0.4],
            distance,
            attenuation: 4.0,
            cos_half,
            sin_half,
            diffuse: 1.0,
            specular: 0.5,
            world: [[1., 0., 0., 0.], [0., 1., 0., 0.], [dir[0], dir[1], dir[2], 0.], [pos[0], pos[1], pos[2], 1.]],
            light_mask: 1,
            slot: None,
        }
    }

    fn tile_spot_entries(t: &TiledLights, tile_idx: usize) -> Vec<u32> {
        let word = u32::from_le_bytes(t.count[tile_idx * 4..tile_idx * 4 + 4].try_into().unwrap());
        let decals = (word & 63) as usize;
        let pts = ((word >> 6) & 0x3ff) as usize;
        let spots = ((word >> 16) & 0xff) as usize;
        let row = &t.rows[tile_idx * GRID_BYTES..];
        (0..spots)
            .map(|j| u32::from_le_bytes(row[(decals + pts + j) * 4..(decals + pts + j) * 4 + 4].try_into().unwrap()))
            .collect()
    }

    #[test]
    fn light_grid_points_mask_excludes_spot_count_bits() {
        let id = ident();
        let pts: Vec<WorldPointLight> = (0..5).map(|i| make_real_light(LightOwner::Object, &format!("p{i}"), [i as f32, 0.0, 0.0], 100.0, 10.0)).collect();
        let unit = player_unit_light([0.0, 0.0, 0.0]);
        let mut g = pack(&pts, Some(&unit), &id).unwrap();
        let spots: Vec<_> = (0..17).map(|i| make_test_spot(&format!("s{i}"), [i as f32, 2.0, 5.0], [0.0, -1.0, 0.0], 12.0, 50.0)).collect();
        crate::spot_lights::insert(&mut g, &spots, &id).unwrap();
        assert_eq!(g.decals(), 0);
        assert_eq!(g.points(), 5);
        assert_eq!(g.spots(), 17);
        assert!(g.has_unit());

        let synthetic = LightGrid {
            count: (63u32 | (1023u32 << 6) | (255u32 << 16) | (1u32 << 24)).to_le_bytes(),
            grid: vec![0; GRID_BYTES],
            data: vec![0; MIN_DATA_BYTES],
        };
        assert_eq!((synthetic.decals(), synthetic.points(), synthetic.spots(), synthetic.has_unit()), (63, 1023, 255, true));
        let zero_pts = LightGrid {
            count: (32u32 << 16).to_le_bytes(),
            grid: vec![0; GRID_BYTES],
            data: vec![0; MIN_DATA_BYTES],
        };
        assert_eq!((zero_pts.points(), zero_pts.spots(), zero_pts.has_unit()), (0, 32, false));
    }

    #[test]
    fn spotlights_conservatively_bin_cone_volumes_and_cull_outside_tiles() {
        let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] {
            std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum())
        };
        // Directional separation check: two spotlights at the same center pointing left vs right.
        let id = ident();
        let left_spot = make_test_spot("left", [0.0, 0.0, 0.0], [-1.0, 0.0, 0.0], 0.45, 40.0);
        let right_spot = make_test_spot("right", [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 0.45, 40.0);
        let off_spot = make_test_spot("off", [3.0, 0.0, 0.0], [1.0, 0.0, 0.0], 0.4, 50.0);
        let unit = [7u8; UNIT_RECORD];
        let mut dir_grid = pack(&[], Some(&unit), &id).unwrap();
        crate::spot_lights::insert(&mut dir_grid, &[left_spot, right_spot, off_spot], &id).unwrap();
        let t_dir = tile_lights(&dir_grid, &[], &id, &id, [3200, 2000], true).unwrap();
        let left_tile = 10 * 32 + 12;
        let right_tile = 10 * 32 + 20;
        let far_tile = 0;
        assert_eq!(tile_spot_entries(&t_dir, left_tile), vec![0]);
        assert_eq!(tile_spot_entries(&t_dir, right_tile), vec![4]);
        assert!(tile_spot_entries(&t_dir, far_tile).is_empty());
        // Unit offset (12) still follows immediately after each tile's spot list.
        for tile_idx in [left_tile, right_tile, far_tile] {
            let last = t_dir.used[tile_idx] as usize - 1;
            let row = &t_dir.rows[tile_idx * GRID_BYTES..];
            assert_eq!(u32::from_le_bytes(row[last * 4..last * 4 + 4].try_into().unwrap()), 12);
        }

        // Dense volumetric coverage + culling check across 32 distributed spotlights on gameplay cameras.
        let focus = [2454.5f32, 0.0, 421.0];
        let view_g = gameplay_test_view(focus);
        let mut spots = Vec::new();
        for i in 0..32 {
            let gx = (i % 8) as f32 - 3.5;
            let gz = (i / 8) as f32 - 1.5;
            let pos = [focus[0] + gx * 12.0, focus[1] + 5.0, focus[2] + gz * 12.0];
            let yaw = i as f32 * 0.61;
            let dir = [yaw.cos() * 0.45, -0.89, yaw.sin() * 0.45];
            let angle = [30.0, 45.0, 65.0, 110.0][i % 4];
            let dist = 9.0 + (i % 3) as f32 * 3.0;
            spots.push(make_test_spot(&format!("s{i:02}"), pos, dir, dist, angle));
        }
        let mut one = pack(&[], Some(&unit), &view_g).unwrap();
        crate::spot_lights::insert(&mut one, &spots, &view_g).unwrap();
        assert_eq!(one.spots(), 32);

        let mut scratch = TileScratch::default();
        let mut reused = TiledLights::empty();
        for (label, proj) in [("4K ortho", gameplay_test_ortho_proj()), ("4K persp", gameplay_test_persp_proj())] {
            let t_box = tile_lights(&one, &[], &view_g, &proj, [3840, 2160], false).unwrap();
            let t_planes = tile_lights(&one, &[], &view_g, &proj, [3840, 2160], true).unwrap();
            tile_into(&one, &[], &view_g, &proj, [3840, 2160], true, &mut scratch, &mut reused).unwrap();
            assert_eq!(reused, t_planes, "{label}: tile_into must match tile_lights verbatim");

            let box_sum: usize = (0..TILE_COUNT).map(|t| tile_spot_entries(&t_box, t).len()).sum();
            let plane_sum: usize = (0..TILE_COUNT).map(|t| tile_spot_entries(&t_planes, t).len()).sum();
            assert!(plane_sum <= box_sum, "{label}: planes ({plane_sum}) must not exceed box ({box_sum})");
            let avg_spots = plane_sum as f32 / TILE_COUNT as f32;
            assert!(avg_spots < 6.0, "{label}: expected sparse spotlight binning (< 6/tile), got {avg_spots:.2}");

            // Every sampled point inside every spotlight's view-space cone and range must be listed.
            let (w, h) = (3840.0f32, 2160.0f32);
            let [tw, th] = TILES.map(|v| v as usize);
            let (cw, ch) = (w / tw as f32, h / th as f32);
            for (k, s) in spots.iter().enumerate() {
                let want_entry = (k * 4) as u32;
                let pv = mul([s.position[0], s.position[1], s.position[2], 1.0], &view_g);
                let dv_raw = [
                    s.direction[0] * view_g[0] + s.direction[1] * view_g[4] + s.direction[2] * view_g[8],
                    s.direction[0] * view_g[1] + s.direction[1] * view_g[5] + s.direction[2] * view_g[9],
                    s.direction[0] * view_g[2] + s.direction[1] * view_g[6] + s.direction[2] * view_g[10],
                ];
                let dlen = (dv_raw[0] * dv_raw[0] + dv_raw[1] * dv_raw[1] + dv_raw[2] * dv_raw[2]).sqrt();
                let dv = [dv_raw[0] / dlen, dv_raw[1] / dlen, dv_raw[2] / dlen];
                let ref_v = if dv[0].abs() < 0.9 { [1.0f32, 0.0, 0.0] } else { [0.0f32, 1.0, 0.0] };
                let u_raw = [dv[1] * ref_v[2] - dv[2] * ref_v[1], dv[2] * ref_v[0] - dv[0] * ref_v[2], dv[0] * ref_v[1] - dv[1] * ref_v[0]];
                let ulen = (u_raw[0] * u_raw[0] + u_raw[1] * u_raw[1] + u_raw[2] * u_raw[2]).sqrt();
                let u = [u_raw[0] / ulen, u_raw[1] / ulen, u_raw[2] / ulen];
                let v = [dv[1] * u[2] - dv[2] * u[1], dv[2] * u[0] - dv[0] * u[2], dv[0] * u[1] - dv[1] * u[0]];
                let half = s.cos_half.clamp(-1.0, 1.0).acos();
                for &rho_frac in &[0.0f32, 0.25, 0.65, 1.0] {
                    let rho = s.distance * rho_frac;
                    for &ang_frac in &[0.0f32, 0.5, 1.0] {
                        let phi = half * ang_frac;
                        let (sp, cp) = phi.sin_cos();
                        let az_steps = if rho_frac == 0.0 || ang_frac == 0.0 { 1 } else { 16 };
                        for az in 0..az_steps {
                            let a = az as f32 / az_steps as f32 * std::f32::consts::TAU;
                            let (sa, ca) = a.sin_cos();
                            let q = [
                                pv[0] + rho * (cp * dv[0] + sp * (ca * u[0] + sa * v[0])),
                                pv[1] + rho * (cp * dv[1] + sp * (ca * u[1] + sa * v[1])),
                                pv[2] + rho * (cp * dv[2] + sp * (ca * u[2] + sa * v[2])),
                                1.0,
                            ];
                            let c = mul(q, &proj);
                            if c[3] <= 1e-3 || !c.iter().all(|x| x.is_finite()) {
                                continue;
                            }
                            let (px, py) = ((c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h);
                            if (0.0..w).contains(&px) && (0.0..h).contains(&py) {
                                let tx = ((px / cw) as usize).min(tw - 1);
                                let ty = ((py / ch) as usize).min(th - 1);
                                let entries = tile_spot_entries(&t_planes, ty * tw + tx);
                                assert!(
                                    entries.contains(&want_entry),
                                    "{label}: spot {k} sample at pixel ({px:.1}, {py:.1}) missed tile ({tx}, {ty})"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn spotlight_tile_binning_fallbacks_cover_near_plane_camera_inside_and_unbounded() {
        let id = ident();
        let mut persp = [0.0f32; 16];
        (persp[0], persp[5], persp[11], persp[14]) = (1.5, 2.4, 1.0, 0.5);

        // 1. Camera inside cone: apex behind eye at z = -5 pointing along +Z through the camera with range 25.
        let cam_inside = make_test_spot("cam_inside", [0.0, 0.0, -5.0], [0.0, 0.0, 1.0], 25.0, 60.0);
        let mut g_in = pack(&[], None, &id).unwrap();
        crate::spot_lights::insert(&mut g_in, &[cam_inside], &id).unwrap();
        let t_in = tile_lights(&g_in, &[], &id, &persp, [1920, 1080], true).unwrap();
        assert_eq!((0..TILE_COUNT).filter(|&t| !tile_spot_entries(&t_in, t).is_empty()).count(), TILE_COUNT);

        // 2. Spotlight strictly behind the camera pointing away: culled from all tiles.
        let behind = make_test_spot("behind", [0.0, 0.0, -30.0], [0.0, 0.0, -1.0], 10.0, 50.0);
        let mut g_behind = pack(&[], None, &id).unwrap();
        crate::spot_lights::insert(&mut g_behind, &[behind], &id).unwrap();
        let t_behind = tile_lights(&g_behind, &[], &id, &persp, [1920, 1080], true).unwrap();
        assert_eq!((0..TILE_COUNT).map(|t| tile_spot_entries(&t_behind, t).len()).sum::<usize>(), 0);

        // 3. Wide >180 deg cone (cos_half < 0, clamped to 0 in UNORM16): falls back to full range sphere, not hemisphere.
        let wide = make_test_spot("wide", [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], 0.25, 210.0);
        let mut g_wide = pack(&[], None, &id).unwrap();
        crate::spot_lights::insert(&mut g_wide, &[wide], &id).unwrap();
        let t_wide = tile_lights(&g_wide, &[], &id, &id, [3200, 2000], true).unwrap();
        // Back hemisphere point (-0.2, 0, 0) lands at tile x = 12, y = 10 and must stay listed, while corner (0, 0) is culled.
        assert_eq!(tile_spot_entries(&t_wide, 10 * 32 + 12), vec![0]);
        assert!(tile_spot_entries(&t_wide, 0).is_empty());

        // 4. Unbounded / non-finite range falls back cleanly to all tiles without panicking.
        let mut bad_rec = g_wide.clone();
        bad_rec.data[28..32].copy_from_slice(&f32::INFINITY.to_le_bytes());
        let t_bad = tile_lights(&bad_rec, &[], &id, &id, [3200, 2000], true).unwrap();
        assert_eq!((0..TILE_COUNT).filter(|&t| !tile_spot_entries(&t_bad, t).is_empty()).count(), TILE_COUNT);
    }

    #[test]
    fn stable_point_light_order_produces_zero_t5_diff_under_power_flicker() {
        use d2r_quality::vfx_lighting::Tier;

        let focus = [2454.5f32, 0.0, 421.0];
        let view = gameplay_test_view(focus);
        let proj = gameplay_test_persp_proj();
        let unit = player_unit_light(focus);
        let mut sources = MapLightSources::default();
        sources.unit = Some(unit);
        let mut scratch = TileScratch::default();

        // Keep sixteen evictions at the current grid capacity, including the two shared-label lights.
        const CANDIDATES: usize = MAX_POINTS + 16;
        let make_frame = |frame: usize| -> Vec<WorldPointLight> {
            let mut cands = Vec::with_capacity(CANDIDATES);
            for i in 0..18 {
                let ang = i as f32 * 0.35;
                let dist = 4.0 + (i % 5) as f32 * 2.5;
                let pos = [focus[0] + dist * ang.cos(), focus[1] + 2.0, focus[2] + dist * ang.sin()];
                let flicker = 300.0 + (((frame * 7 + i * 13) % 19) as f32) * 220.0;
                cands.push(make_real_light(LightOwner::Particle, &format!("camp fire #{i:02}"), pos, flicker, 16.0));
            }
            // Two lights sharing one label at distinct positions test the quantized-position tiebreaker.
            let p_a = if frame % 2 == 0 { 1200.0 } else { 400.0 };
            let p_b = if frame % 2 == 0 { 400.0 } else { 1200.0 };
            cands.push(make_real_light(LightOwner::Object, "shared_brazier", [focus[0] - 5.0, focus[1] + 2.0, focus[2]], p_a, 14.0));
            cands.push(make_real_light(LightOwner::Object, "shared_brazier", [focus[0] + 5.0, focus[1] + 2.0, focus[2]], p_b, 14.0));
            for i in 0..(CANDIDATES - cands.len()) {
                let ang = i as f32 * 0.11;
                let dist = 25.0 + i as f32 * 2.0;
                let pos = [focus[0] + dist * ang.cos(), focus[1] + 2.0, focus[2] + dist * ang.sin()];
                cands.push(make_real_light(LightOwner::Object, &format!("camp piece 0 static_{i:02}"), pos, 250.0, 18.0));
            }
            cands
        };

        let evicted0 = sources.schedule_frame_lights(make_frame(0), focus, T8_BYTES, Tier::ULTRA);
        assert_eq!(sources.points.len(), MAX_POINTS);
        assert_eq!(evicted0, 16);
        let order0: Vec<(String, [f32; 3])> = sources.points.iter().map(|l| (l.label.clone(), light_record_position(&l.record))).collect();
        let grid0 = sources.pack(&view).unwrap();
        let mut tiled0 = TiledLights::empty();
        tile_into(&grid0, &sources.points, &view, &proj, [1920, 1080], true, &mut scratch, &mut tiled0).unwrap();

        let mut tiled_next = TiledLights::empty();
        for frame in 1..=8 {
            let evicted = sources.schedule_frame_lights(make_frame(frame), focus, T8_BYTES, Tier::ULTRA);
            assert_eq!(evicted, evicted0);
            let order_n: Vec<(String, [f32; 3])> = sources.points.iter().map(|l| (l.label.clone(), light_record_position(&l.record))).collect();
            assert_eq!(order_n, order0, "frame {frame}: flickering power must not permute admitted slots");
            let grid_n = sources.pack(&view).unwrap();
            tile_into(&grid_n, &sources.points, &view, &proj, [1920, 1080], true, &mut scratch, &mut tiled_next).unwrap();
            let diff = diff_tiled(&tiled_next, Some(&tiled0));
            assert_eq!(diff.changed_rows, 0, "frame {frame}: expected 0 changed t5 tile rows");
            assert_eq!(diff.total_bytes, 0, "frame {frame}: expected 0 t5 upload bytes");
            assert!(diff.is_empty(), "frame {frame}: expected empty tile diff");
        }
    }

    #[test]
    fn push_unique_light_set_deduplicates_and_merges_fresh() {
        let mut sets = Vec::new();
        push_unique_light_set(&mut sets, [1u32, 2, 3], false);
        push_unique_light_set(&mut sets, [1, 2, 3], false);
        push_unique_light_set(&mut sets, [4, 5, 6], false);
        push_unique_light_set(&mut sets, [1, 2, 3], true);
        push_unique_light_set(&mut sets, [7, 8, 9], true);
        assert_eq!(sets, vec![([1, 2, 3], true), ([4, 5, 6], false), ([7, 8, 9], true)]);
    }

    #[test]
    fn unjittered_projection_avoids_jitter_tile_churn_while_covering_jittered_samples() {
        let extent = [1600u32, 900u32];
        let id = ident();
        let tile_w = extent[0] as f32 / TILES[0] as f32;
        let border_px = 5.0 * tile_w;
        let half_span_px = 100.0f32;
        let center_px = border_px + half_span_px + TILE_PAD_PX;
        let ndc_x = center_px / extent[0] as f32 * 2.0 - 1.0;
        let range = half_span_px / (extent[0] as f32 * 0.5) / 1.001;
        let mut pt = light([ndc_x, 0.0, 0.0], 1);
        pt.record[28..32].copy_from_slice(&range.to_le_bytes());
        let pts = [pt];
        let one = pack(&pts, None, &id).unwrap();

        let jitter_proj = |dx_px: f32, dy_px: f32| -> [f32; 16] {
            let mut p = id;
            p[12] = dx_px * 2.0 / extent[0] as f32;
            p[13] = -dy_px * 2.0 / extent[1] as f32;
            p
        };
        let p_a = jitter_proj(-0.25, 0.25);
        let p_b = jitter_proj(0.25, -0.25);

        let mut scratch = TileScratch::default();
        let mut t_a = TiledLights::empty();
        let mut t_b = TiledLights::empty();
        tile_into(&one, &pts, &id, &p_a, extent, false, &mut scratch, &mut t_a).unwrap();
        tile_into(&one, &pts, &id, &p_b, extent, false, &mut scratch, &mut t_b).unwrap();
        assert!(!diff_tiled(&t_b, Some(&t_a)).is_empty(), "alternating SMAA jitter churns boundary tiles");

        let mut u_a = TiledLights::empty();
        let mut u_b = TiledLights::empty();
        tile_into(&one, &pts, &id, &id, extent, true, &mut scratch, &mut u_a).unwrap();
        tile_into(&one, &pts, &id, &id, extent, true, &mut scratch, &mut u_b).unwrap();
        let u_diff = diff_tiled(&u_b, Some(&u_a));
        assert!(u_diff.is_empty() && u_diff.changed_rows == 0 && u_diff.total_bytes == 0);

        for p_j in [&p_a, &p_b] {
            for sign in [-1.0f32, 0.0, 1.0] {
                let px_ndc = ndc_x + sign * range + p_j[12];
                let py_ndc = p_j[13];
                let sx = (px_ndc * 0.5 + 0.5) * extent[0] as f32;
                let sy = (0.5 - py_ndc * 0.5) * extent[1] as f32;
                let tx = ((sx / tile_w) as usize).min(TILES[0] as usize - 1);
                let ty = ((sy / (extent[1] as f32 / TILES[1] as f32)) as usize).min(TILES[1] as usize - 1);
                assert!(tile_point_entries(&u_a, ty * TILES[0] as usize + tx).contains(&0));
            }
        }
    }
}
