//! Continuous original simulation for map-placed effects (887 milestone 2c).
//!
//! The original particle program runs live in `particle_probe` (the unchanged 867 CPU
//! reference probe plus a lockstep mode: one stdin line per tick, the unchanged
//! `captureFrame` JSON flushed per tick, `LIVE <frame>` acknowledgements).
//! Its first 600 frames are byte-identical to the 867 recordings (CPU control).
//! Each captured frame is converted with an exact Rust port of the 862 builder
//! per-frame sample construction and the package/sidecar per-frame
//! sidecars, and appended to the record's `ParticleFrameStore`. The port reproduces
//! every recorded sample and sidecar byte (CPU test).
//!
//! Milestone 3 (bounded state): ONE simulation per resident instance, started
//! when its window becomes resident and killed on eviction. The recorded
//! 600-frame prefix stays shared and immutable (`ParticleRecord::store`); a live
//! simulation re-verifies it and keeps only a small ring of frames ahead of the
//! displayed frame. Seeds and prewarm are hooks (`SeedSource`, `Prewarm`)
//! for lane 887r; the defaults are the probe fixed seed and no prewarm (native
//! rules UNRESOLVED).
//!
//! 878d: the product keeps only the 862-builder port, the seed word, the sub-step
//! rule and `ParticleSource` here; the probe process path moved to the reference-test
//! module `particle_probe` (the product runs `native_particles`).
use super::*;
use d2r_particles::pvm::bind::ids::{EBaseTypeID::BaseType_Int2, EBillboardMode::*, ERendererInput::{self, *}, ERibbonMode};
use serde_json::Value;

pub const ACT2_GUSTS: &str = "data/hd/vfx/particles/env/ui/fx_uifrontendact2_gusts_30x30.particles";

const FIELDS: [(usize, usize, &str); 18] = [
    (64, 4, "Color.Color"), (80, 4, "Blend.BaseUVScaleAndOffset"), (96, 4, "Blend.BlendUVScaleAndOffset"), (112, 4, "BlendMask.BlendMaskUVScaleAndOffset"),
    (128, 4, "AlphaMask.AlphaMaskUVScaleAndOffset"), (144, 1, "Blend.BaseContribution"), (148, 1, "Blend.BlendContribution"), (152, 1, "MonsterFade.Fade"),
    (156, 1, "Exposure.ExposureMultiplier"), (160, 1, "Exposure.PhysicalIntensity"), (168, 2, "GradientRemap.GradientCursor"), (176, 1, "Fresnel.FresnelCursor"),
    (192, 4, "UVDistortion.BlendDistortUVScaleAndOffset"), (208, 4, "UVDistortion.MaskDistortUVScaleAndOffset"), (224, 4, "AlphaRemap.DissolveUVScaleAndOffset"),
    (240, 1, "UVDistortion.BlendDistortIntensity"), (244, 1, "UVDistortion.MaskDistortIntensity"), (248, 2, "AlphaRemap.AlphaCursor"),
];
// owned_builder.py helpers, f64 like Python.
fn bnorm(v: [f64; 3]) -> [f64; 3] {
    let n = (0.0 + v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n > 1e-8 { [v[0] / n, v[1] / n, v[2] / n] } else { [0.; 3] }
}
fn bcross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn quat(right: [f64; 3], up: [f64; 3]) -> [f64; 4] {
    let r = bnorm(right);
    let u = bnorm(up);
    let n = bnorm(bcross(r, u));
    let m = [r[0], u[0], n[0], r[1], u[1], n[1], r[2], u[2], n[2]];
    let t = m[0] + m[4] + m[8];
    if t > 0. {
        let s = (t + 1.).sqrt() * 2.;
        return [(m[7] - m[5]) / s, (m[2] - m[6]) / s, (m[3] - m[1]) / s, s / 4.];
    }
    let mut i = 0;
    for k in 1..3 {
        if m[k * 3 + k] > m[i * 3 + i] {
            i = k;
        }
    }
    let (j, k) = ((i + 1) % 3, (i + 2) % 3);
    let s = (0f64.max(1. + m[i * 3 + i] - m[j * 3 + j] - m[k * 3 + k])).sqrt() * 2.;
    if s < 1e-8 {
        return [0., 0., 0., 1.];
    }
    let mut q = [0.; 4];
    q[i] = s / 4.;
    q[j] = (m[i * 3 + j] + m[j * 3 + i]) / s;
    q[k] = (m[i * 3 + k] + m[k * 3 + i]) / s;
    q[3] = (m[k * 3 + j] - m[j * 3 + k]) / s;
    q
}
/// tools/particle_atlas.py `grid_tile` corners (f32 arithmetic like the source).
fn grid_corners(texture_id: f64, cols: u32, rows: u32) -> Result<[f32; 8]> {
    let value = texture_id as f32;
    need(value.is_finite(), "Texture ID must be a finite float32")?;
    let count = cols * rows;
    let index = (value.abs() as f64).min((count - 1) as f32 as f64) as u32;
    need(index < count, "atlas lookup")?;
    let (x, y) = (index % cols, index / cols);
    let (dx, dy) = ((1.0f64 / cols as f64) as f32, (1.0f64 / rows as f64) as f32);
    let (u0, v0) = (x as f32 * dx, y as f32 * dy);
    let (u1, v1) = (u0 + dx, v0 + dy);
    Ok([u0, v1, u1, v1, u1, v0, u0, v0])
}

/// Read source `Size2D` (semantic 7) on every `General.EnableSize2D=1` mode-0
/// screen-aligned billboard (not only `ACT2_GUSTS`), fixing Arcane Sanctuary `stars.particles` (whose 8
/// starfield/nebula quads use `EnableSize2D=1` + `BillboardingMode=0` and previously fell back to `[1, 1]`).
/// `D2R_SCREEN_SIZE2D=0` restores the former `ACT2_GUSTS`-only gate.
pub fn screen_size2d_on() -> bool {
    std::env::var("D2R_SCREEN_SIZE2D").map_or(true, |v| v.trim() != "0")
}

/// The semantic-2 `Enabled` gate of the converted rows (`D2R_PARTICLE_SEM2_ENABLED=0` off), read once.
fn enabled_input_gate_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_PARTICLE_SEM2_ENABLED").is_none_or(|v| v != "0"))
}

/// The water mesh tint of the converted rows (`D2R_WATER_MESH_TINT=0` off), read once.
fn water_mesh_tint_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_WATER_MESH_TINT").is_none_or(|v| v != "0"))
}

/// Per-record conversion configuration (from the bundle and the capture's renderer).
#[derive(Clone, Debug)]
pub struct ConversionConfig {
    pub layer: usize,
    pub renderer: u64,
    pub particle: usize,
    pub atlas: Option<(u32, u32)>,
    pub mode: u32,
    pub size2d: bool,
    /// The Act II gust renderer supplies independent screen-aligned half-extents.
    pub screen_size2d: bool,
    pub screen_aligned: bool,
    pub plane5: bool,
    /// 904: owned_builder `isQuad == false` (General.Mesh set): the sample keeps the source
    /// position/size/rotation (no inspection-camera billboard expansion).
    pub mesh: bool,
    /// 904: package `VertexDisplacement` records: per-frame `vertex-displacement.d12`
    /// (DisplacementUVScaleAndOffset xyzw, DisplacementDistance).
    pub displacement: bool,
    /// Per-frame `axis-camera.d12` (D2BAX201 rows): the resolved Axis0 input (semantic 4) xyz of the record's
    /// particle, zeros when absent (149/168 restore rule for AxisAligned records; nova_worker_axial precedent).
    pub axis_camera: bool,
    /// 168 restore rule (`restore_birth.py` / `restore_slow.py`) for `Default_Billboard.pkma` renderers in
    /// billboarding mode 2: every frame (particle present or not) writes the resolved `Diffuse.Color` (else 0)
    /// at raw offset 64 and `MonsterFade.Fade` (else 1) at raw offset 152 of the sample.
    pub default_billboard: bool,
    /// A Default-mesh adapter record (`default_mesh::bound_record`): the raw fields are
    /// `default_mesh::FIELDS` (standard_mesh_material.py) instead of the Uber `FIELDS`.
    pub default_mesh: bool,
    /// GR2 `WaterMaterial` RGBA tint
    /// (`water_materials::read_water_model` words 4..8) written to `raw[64..80]` (`sample[112..128]`, `Color.Color`)
    /// during both pack-time baking and live `native_particles` simulation. Off: `D2R_WATER_MESH_TINT=0`.
    pub water_tint: Option<[f32; 4]>,
}
/// One renderer input of one captured particle (the `captureFrame` input row fields the 862
/// builder reads). Produced from probe JSON (`convert`) or by the native runtime (899).
#[derive(Clone, Copy, Debug)]
pub struct InputRow<'a> {
    pub renderer: Option<u64>,
    pub semantic: u64,
    pub name: &'a str,
    pub resolved: bool,
    pub words: [u32; 4],
}
fn fwords(w: &[u32; 4]) -> [f64; 4] {
    std::array::from_fn(|i| f32::from_bits(w[i]) as f64)
}
/// One converted frame: sample + per-frame sidecars in package byte layout.
pub fn convert(c: &ConversionConfig, frame: &Value) -> Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    let pp = frame["layers"][c.layer]["particles"].as_array().ok_or_else(|| bad("frame particles"))?;
    let rows: Vec<InputRow> = pp
        .get(c.particle)
        .and_then(|p| p["inputs"].as_array())
        .map(|a| {
            a.iter()
                .map(|i| {
                    let w = i["words"].as_array().map(|a| a.iter().map(|x| x.as_u64().unwrap_or(0) as u32).collect::<Vec<_>>()).unwrap_or_default();
                    InputRow {
                        renderer: i["renderer"].as_u64(),
                        semantic: i["semantic"].as_u64().unwrap_or(u64::MAX),
                        name: i["name"].as_str().unwrap_or(""),
                        resolved: i["resolved"].as_bool().unwrap_or(false),
                        words: std::array::from_fn(|k| w.get(k).copied().unwrap_or(0)),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    convert_rows(c, &rows)
}
/// Stack-allocated `convert_rows` avoiding per-particle `BTreeMap` / `Vec` heap
/// allocations on 600+ particle weather/ambient emitters (`D2R_CONVERT_FAST=0`: legacy path).
pub fn convert_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| convert_fast_for(std::env::var("D2R_CONVERT_FAST").ok().as_deref()))
}

fn convert_fast_for(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// Pre-resolved source for one renderer input of a [`RecordPackPlan`].
#[derive(Clone, Copy, Debug)]
enum PackInputSource {
    Slot(u16),
    Const([u32; 4]),
    IdentitySelfId { semantic: u32 },
    IdentityOptional { semantic: u32 },
    Unresolved,
}
impl PackInputSource {
    #[inline]
    fn resolve(
        self,
        ext: &[d2r_particles::pvm::vm::Rv],
        identity: Option<(u64, u64)>,
        self_id: u64,
        parent_self_id: u64,
    ) -> Option<[u32; 4]> {
        match self {
            PackInputSource::Slot(s) => ext.get(s as usize).map(|rv| rv.l),
            PackInputSource::Const(k) => Some(k),
            PackInputSource::IdentitySelfId { semantic } => {
                let id = if let Some((s, pa)) = identity {
                    if semantic == Input_Ribbon_SelfID { s } else { pa }
                } else if semantic == Input_Ribbon_SelfID {
                    self_id
                } else {
                    parent_self_id
                };
                Some([id as u32, (id >> 32) as u32, 0, 0])
            }
            PackInputSource::IdentityOptional { semantic } => {
                let (s, pa) = identity?;
                let id = if semantic == Input_Ribbon_SelfID { s } else { pa };
                Some([id as u32, (id >> 32) as u32, 0, 0])
            }
            PackInputSource::Unresolved => None,
        }
    }
    #[inline]
    fn words_or_zero(
        self,
        ext: &[d2r_particles::pvm::vm::Rv],
        identity: Option<(u64, u64)>,
        self_id: u64,
        parent_self_id: u64,
    ) -> [u32; 4] {
        self.resolve(ext, identity, self_id, parent_self_id).unwrap_or([0; 4])
    }
}

/// One dynamically-bound material field written into `sample[48..304]`.
#[derive(Clone, Copy, Debug)]
struct BoundRawField {
    off: u16,
    count: u8,
    src: PackInputSource,
    clamp_1e6: bool,
}

/// Precompiled per-record packaging plan built once at effect load from `ConversionConfig` and
/// `LayerPlan`, eliminating per-particle `Vec<InputRow>`, linear field-name scans, and temporary
/// sample/sidecar allocations while preserving byte-identical `convert_rows` output.
#[derive(Clone, Debug)]
pub(super) struct RecordPackPlan {
    pub(super) layer_ext_count: usize,
    has_any: bool,
    has_always_unresolved: bool,
    needs_source_identity: bool,
    enabled_sources: Vec<PackInputSource>,
    sem: [Option<PackInputSource>; 16],
    raw_template: [u8; 256],
    bound_fields: Vec<BoundRawField>,
    atlas_id: Option<PackInputSource>,
    disp_uv: Option<PackInputSource>,
    disp_dist: Option<PackInputSource>,
    db_color: Option<PackInputSource>,
    db_fade: Option<PackInputSource>,
}

fn uber_field_default(name: &str) -> [f64; 4] {
    if name.contains("UVScale") {
        [1., 1., 0., 0.]
    } else if matches!(name, "Color.Color" | "Blend.BaseContribution" | "MonsterFade.Fade" | "Exposure.ExposureMultiplier") {
        [1.; 4]
    } else {
        [0.; 4]
    }
}

impl RecordPackPlan {
    pub(super) fn compile(
        c: &ConversionConfig,
        plan: &d2r_particles::pvm::capture::LayerPlan,
        layer_ext_count: usize,
        selfid: bool,
    ) -> Self {
        let mut has_any = false;
        let mut has_always_unresolved = false;
        let mut needs_source_identity = false;
        let mut enabled_sources: Vec<PackInputSource> = Vec::new();
        let mut sem: [Option<PackInputSource>; 16] = [None; 16];
        let mut named_last: Vec<(&str, PackInputSource)> = Vec::new();
        let mut db_color: Option<PackInputSource> = None;
        let mut db_fade: Option<PackInputSource> = None;

        for inp in &plan.inputs {
            if inp.renderer as u64 != c.renderer {
                continue;
            }
            has_any = true;
            let slot = inp.slot.filter(|s| (*s as usize) < layer_ext_count);
            let is_identity = inp.native_type == BaseType_Int2 && matches!(inp.semantic, ERendererInput::Input_Ribbon_SelfID | ERendererInput::Input_Ribbon_ParentID);
            let src = match (slot, inp.constant) {
                (Some(s), _) => PackInputSource::Slot(s),
                (None, Some(k)) => PackInputSource::Const(k),
                (None, None) if is_identity && selfid => PackInputSource::IdentitySelfId { semantic: inp.semantic },
                (None, None) if is_identity => {
                    needs_source_identity = true;
                    PackInputSource::IdentityOptional { semantic: inp.semantic }
                }
                (None, None) => {
                    has_always_unresolved = true;
                    PackInputSource::Unresolved
                }
            };
            if inp.name.is_empty() && inp.semantic == Input_Enabled {
                enabled_sources.push(src);
            }
            if matches!(src, PackInputSource::Unresolved) {
                continue;
            }
            if inp.name.is_empty() {
                if (inp.semantic as usize) < sem.len() {
                    sem[inp.semantic as usize] = Some(src);
                }
            } else {
                if inp.name == "Diffuse.Color" && db_color.is_none() {
                    db_color = Some(src);
                }
                if inp.name == "MonsterFade.Fade" && db_fade.is_none() {
                    db_fade = Some(src);
                }
                if let Some(entry) = named_last.iter_mut().find(|(n, _)| *n == inp.name.as_str()) {
                    entry.1 = src;
                } else {
                    named_last.push((inp.name.as_str(), src));
                }
            }
        }

        let find_named = |name: &str| -> Option<PackInputSource> {
            named_last.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
        };
        let atlas_id = find_named("Atlas.TextureID");
        let disp_uv = find_named("VertexDisplacement.DisplacementUVScaleAndOffset");
        let disp_dist = find_named("VertexDisplacement.DisplacementDistance");

        let mut raw_template = [0u8; 256];
        let mut bound_fields = Vec::new();
        if c.default_mesh {
            for (off, count, name, fallback) in super::default_mesh::FIELDS {
                for k in 0..count {
                    raw_template[off + k * 4..off + k * 4 + 4].copy_from_slice(&(fallback[k] as f32).to_le_bytes());
                }
                if let Some(src) = find_named(name) {
                    match src {
                        PackInputSource::Const(words) => {
                            let vals = fwords(&words);
                            if vals[..count].iter().all(|x| x.is_finite()) {
                                for k in 0..count {
                                    raw_template[off + k * 4..off + k * 4 + 4]
                                        .copy_from_slice(&(vals[k] as f32).to_le_bytes());
                                }
                            }
                        }
                        _ => bound_fields.push(BoundRawField {
                            off: off as u16,
                            count: count as u8,
                            src,
                            clamp_1e6: false,
                        }),
                    }
                }
            }
        } else {
            for (off, count, name) in FIELDS {
                let default = uber_field_default(name);
                for k in 0..count {
                    raw_template[off + k * 4..off + k * 4 + 4].copy_from_slice(&(default[k] as f32).to_le_bytes());
                }
                if let Some(src) = find_named(name) {
                    match src {
                        PackInputSource::Const(words) => {
                            let vals = fwords(&words);
                            if vals[..count].iter().all(|x| x.is_finite() && x.abs() < 1e6) {
                                for k in 0..count {
                                    raw_template[off + k * 4..off + k * 4 + 4]
                                        .copy_from_slice(&(vals[k] as f32).to_le_bytes());
                                }
                            }
                        }
                        _ => bound_fields.push(BoundRawField {
                            off: off as u16,
                            count: count as u8,
                            src,
                            clamp_1e6: true,
                        }),
                    }
                }
            }
        }
        bound_fields.shrink_to_fit();
        enabled_sources.shrink_to_fit();

        Self {
            layer_ext_count,
            has_any,
            has_always_unresolved,
            needs_source_identity,
            enabled_sources,
            sem,
            raw_template,
            bound_fields,
            atlas_id,
            disp_uv,
            disp_dist,
            db_color,
            db_fade,
        }
    }
}

/// Package an absent particle slot (`convert_rows(c, &[])`) directly into a `ParticleFrame`.
pub(super) fn pack_empty_frame(c: &ConversionConfig) -> ParticleFrame {
    let mut sample = [0u8; SAMPLE];
    if c.default_billboard {
        sample[48 + 152..48 + 156].copy_from_slice(&1.0f32.to_le_bytes());
    }
    let mut side: BTreeMap<&'static str, SharedBytes> = BTreeMap::new();
    if c.screen_aligned {
        side.insert("screen-aligned.d12", SharedBytes::from([0u8; 4]));
    }
    if c.plane5 {
        side.insert("source-plane5.d12", SharedBytes::from([0u8; 28]));
        if c.size2d {
            side.insert(PLANE5_SIZE2D, SharedBytes::from([0u8; 8]));
        }
    }
    if c.displacement {
        side.insert("vertex-displacement.d12", SharedBytes::from([0u8; 20]));
    }
    if c.atlas.is_some() {
        side.insert("atlas.d12", SharedBytes::from([0u8; 36]));
    }
    if c.axis_camera {
        side.insert("axis-camera.d12", SharedBytes::from([0u8; 12]));
    }
    ParticleFrame { sample, side }
}

/// Package one live particle directly from its external slot slice using a precompiled [`RecordPackPlan`].
/// When `skip_disabled` is true, returns `Ok(None)` without building sidecars once all validation
/// checks pass and the sample would be disabled (`sample[304..308] == [0; 4]`).
pub(super) fn pack_particle_frame(
    c: &ConversionConfig,
    plan: &RecordPackPlan,
    ext: &[d2r_particles::pvm::vm::Rv],
    identity: Option<(u64, u64)>,
    self_id: u64,
    parent_self_id: u64,
    skip_disabled: bool,
) -> Result<Option<ParticleFrame>> {
    let read_f4 = |opt: Option<PackInputSource>| -> Option<[f64; 4]> {
        opt.and_then(|s| s.resolve(ext, identity, self_id, parent_self_id)).map(|w| fwords(&w))
    };

    let mut disp_v = [0f32; 5];
    if c.displacement && plan.has_any {
        let uv = read_f4(plan.disp_uv)
            .ok_or_else(|| bad("vertex displacement input VertexDisplacement.DisplacementUVScaleAndOffset"))?;
        let d = read_f4(plan.disp_dist)
            .ok_or_else(|| bad("vertex displacement input VertexDisplacement.DisplacementDistance"))?;
        disp_v = [uv[0] as f32, uv[1] as f32, uv[2] as f32, uv[3] as f32, d[0] as f32];
    }

    let all_resolved = !plan.has_always_unresolved && (!plan.needs_source_identity || identity.is_some());
    let disabled_by_input = !plan.enabled_sources.is_empty()
        && enabled_input_gate_on()
        && plan
            .enabled_sources
            .iter()
            .any(|s| s.words_or_zero(ext, identity, self_id, parent_self_id)[0] == 0);
    let ok = plan.has_any && all_resolved && !disabled_by_input;

    let size2d = if c.size2d && (c.plane5 || (c.mode == BillboardMode_ScreenAligned && c.screen_aligned && c.screen_size2d)) {
        let size = if ok {
            read_f4(plan.sem[Input_Billboard_SizeScale2 as usize]).ok_or_else(|| bad("billboard missing source Size2D"))?
        } else {
            [0.; 4]
        };
        Some(size)
    } else {
        None
    };

    let mut atlas_frame = [0f32; 9];
    if ok {
        if let Some((cols, rows)) = c.atlas {
            let id = read_f4(plan.atlas_id)
                .ok_or_else(|| bad("Atlas renderer missing source TextureID"))?[0];
            let corners = grid_corners(id, cols, rows)?;
            atlas_frame[..8].copy_from_slice(&corners);
            atlas_frame[8] = id as f32;
        }
    }

    let mut sample = [0u8; SAMPLE];
    let mut enabled = false;
    if ok {
        let pos = read_f4(plan.sem[Input_Position as usize]).unwrap_or([0.; 4]);
        let mut size = size2d.or_else(|| read_f4(plan.sem[Input_SizeScale as usize])).unwrap_or([1., 1., 1., 0.]);
        let mut rotation = read_f4(plan.sem[Input_Mesh_Orientation as usize]).unwrap_or([0., 0., 0., 1.]);
        if pos.iter().chain(&size).chain(&rotation).all(|x| x.is_finite() && x.abs() < 1e5) {
            enabled = true;
            if !c.mesh {
                let axis0 = read_f4(plan.sem[Input_Billboard_Axis0 as usize]).map(|a| [a[0], a[1], a[2]]).unwrap_or([0., 1., 0.]);
                let axis1 = read_f4(plan.sem[Input_Billboard_Axis1 as usize]).map(|a| [a[0], a[1], a[2]]).unwrap_or([0.; 3]);
                let toward = bnorm([3. - pos[0], 2. - pos[1], -8. - pos[2]]);
                let mut right = bnorm(bcross([0., 1., 0.], toward));
                let mut up = bnorm(bcross(toward, right));
                let sx = size[0];
                let mut sy = if c.size2d { size[1] } else { size[0] };
                let x = bcross(axis0, axis1);
                if c.mode == BillboardMode_PlaneAligned && x[0] * x[0] + x[1] * x[1] + x[2] * x[2] > 1e-8 {
                    right = bnorm(x);
                    up = bcross(axis1, right);
                    sy *= (0.0 + up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt();
                    up = bnorm(up);
                } else if is_axis_aligned(c.mode) && axis0[0] * axis0[0] + axis0[1] * axis0[1] + axis0[2] * axis0[2] > 1e-8 {
                    up = bnorm(axis0);
                    right = bnorm(bcross(up, toward));
                }
                let a = read_f4(plan.sem[Input_Billboard_Rotation as usize]).map(|w| w[0]).unwrap_or(0.);
                let (co, si) = (a.cos(), a.sin());
                let (r, u) = (right, up);
                right = std::array::from_fn(|i| co * r[i] - si * u[i]);
                up = std::array::from_fn(|i| si * r[i] + co * u[i]);
                rotation = quat(right, up);
                size = [sx * 2., sy * 2., 1., 0.];
            }
            for (k, v) in pos.iter().chain(&size).chain(&rotation).enumerate() {
                sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
            }
            sample[48..304].copy_from_slice(&plan.raw_template);
            for bf in &plan.bound_fields {
                if let Some(words) = bf.src.resolve(ext, identity, self_id, parent_self_id) {
                    let valid = if bf.clamp_1e6 {
                        (0..bf.count as usize).all(|k| {
                            let v = f32::from_bits(words[k]);
                            v.is_finite() && v.abs() < 1e6
                        })
                    } else {
                        (0..bf.count as usize).all(|k| f32::from_bits(words[k]).is_finite())
                    };
                    if valid {
                        let base = 48 + bf.off as usize;
                        for k in 0..bf.count as usize {
                            sample[base + k * 4..base + k * 4 + 4].copy_from_slice(&words[k].to_le_bytes());
                        }
                    }
                }
            }
            if let Some(rgba) = c.water_tint
                && water_mesh_tint_on()
            {
                for (k, v) in rgba.into_iter().enumerate() {
                    sample[48 + 64 + k * 4..48 + 68 + k * 4].copy_from_slice(&v.to_le_bytes());
                }
            }
            sample[304..308].copy_from_slice(&1u32.to_le_bytes());
        }
    }
    if skip_disabled && !enabled {
        return Ok(None);
    }

    if c.default_billboard {
        let color = read_f4(plan.db_color).unwrap_or([0.; 4]);
        for k in 0..4 {
            sample[48 + 64 + k * 4..48 + 68 + k * 4].copy_from_slice(&(color[k] as f32).to_le_bytes());
        }
        let fade = read_f4(plan.db_fade).map(|w| w[0]).unwrap_or(1.);
        sample[48 + 152..48 + 156].copy_from_slice(&(fade as f32).to_le_bytes());
    }

    let mut side: BTreeMap<&'static str, SharedBytes> = BTreeMap::new();
    let angle = if c.screen_aligned || c.plane5 {
        read_f4(plan.sem[Input_Billboard_Rotation as usize]).map(|w| w[0]).unwrap_or(0.)
    } else {
        0.
    };
    if c.screen_aligned {
        side.insert("screen-aligned.d12", SharedBytes::from((angle as f32).to_le_bytes()));
    }
    if c.plane5 {
        let a = read_f4(plan.sem[Input_Billboard_Axis0 as usize]).unwrap_or([0.; 4]);
        let b = read_f4(plan.sem[Input_Billboard_Axis1 as usize]).unwrap_or([0.; 4]);
        side.insert(
            "source-plane5.d12",
            [a[0], a[1], a[2], b[0], b[1], b[2], angle]
                .iter()
                .flat_map(|x| (*x as f32).to_le_bytes())
                .collect(),
        );
        if let Some(size) = size2d {
            side.insert(PLANE5_SIZE2D, size[..2].iter().flat_map(|v| (*v as f32).to_le_bytes()).collect());
        }
    }
    if c.displacement {
        side.insert("vertex-displacement.d12", disp_v.iter().flat_map(|x| x.to_le_bytes()).collect());
    }
    if c.atlas.is_some() {
        side.insert("atlas.d12", atlas_frame.iter().flat_map(|x| x.to_le_bytes()).collect());
    }
    if c.axis_camera {
        let a = read_f4(plan.sem[Input_Billboard_Axis0 as usize]).unwrap_or([0.; 4]);
        side.insert("axis-camera.d12", a[..3].iter().flat_map(|x| (*x as f32).to_le_bytes()).collect());
    }
    Ok(Some(ParticleFrame { sample, side }))
}

/// `convert` on input rows (shared by the probe JSON path and the native 899 runtime).
pub fn convert_rows(c: &ConversionConfig, all: &[InputRow]) -> Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    if convert_fast_on() {
        convert_rows_fast(c, all)
    } else {
        convert_rows_legacy(c, all)
    }
}

fn convert_rows_fast(c: &ConversionConfig, all: &[InputRow]) -> Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    // Stack-allocated single-pass scan over renderer inputs: semantics 0..16 in a direct array,
    // named inputs in a small stack buffer (falls back to Vec only if > 32 named inputs).
    let mut sem = [None::<[f64; 4]>; 16];
    let mut named_stack: [(&str, [f64; 4]); 32] = [("", [0.; 4]); 32];
    let mut named_len = 0usize;
    let mut named_overflow: Vec<(&str, [f64; 4])> = Vec::new();
    let mut has_any = false;
    let mut all_resolved = true;
    // int-z23 merge: drharro Batch 23 semantic-2 `Enabled` gate (see `convert_rows_legacy`), same rule here.
    let mut disabled_by_input = false;
    for i in all {
        if i.renderer != Some(c.renderer) {
            continue;
        }
        has_any = true;
        if i.name.is_empty() && i.semantic == u64::from(Input_Enabled) && i.words[0] == 0 {
            disabled_by_input = true;
        }
        if !i.resolved {
            all_resolved = false;
            continue;
        }
        let val = fwords(&i.words);
        if i.name.is_empty() {
            if (i.semantic as usize) < sem.len() {
                sem[i.semantic as usize] = Some(val);
            }
        } else {
            // Preserve BTreeMap insert (last-wins) semantics for duplicate names.
            if let Some(slot) = named_stack[..named_len].iter_mut().find(|(n, _)| *n == i.name) {
                slot.1 = val;
            } else if let Some(slot) = named_overflow.iter_mut().find(|(n, _)| *n == i.name) {
                slot.1 = val;
            } else if named_len < named_stack.len() {
                named_stack[named_len] = (i.name, val);
                named_len += 1;
            } else {
                named_overflow.push((i.name, val));
            }
        }
    }
    let find_named = |name: &str| -> Option<[f64; 4]> {
        for &(n, v) in &named_stack[..named_len] {
            if n == name {
                return Some(v);
            }
        }
        for &(n, v) in &named_overflow {
            if n == name {
                return Some(v);
            }
        }
        None
    };
    let angle = sem[Input_Billboard_Rotation as usize].map(|w| w[0]).unwrap_or(0.);
    let mut side: Vec<(&'static str, Vec<u8>)> = Vec::new();
    if c.screen_aligned {
        side.push(("screen-aligned.d12", (angle as f32).to_le_bytes().to_vec()));
    }
    if c.plane5 {
        let a = sem[Input_Billboard_Axis0 as usize].unwrap_or([0.; 4]);
        let b = sem[Input_Billboard_Axis1 as usize].unwrap_or([0.; 4]);
        side.push(("source-plane5.d12", [a[0], a[1], a[2], b[0], b[1], b[2], angle].iter().flat_map(|x| (*x as f32).to_le_bytes()).collect()));
    }
    if c.displacement {
        let mut v = [0f32; 5];
        if has_any {
            let uv = find_named("VertexDisplacement.DisplacementUVScaleAndOffset")
                .ok_or_else(|| bad("vertex displacement input VertexDisplacement.DisplacementUVScaleAndOffset"))?;
            let d = find_named("VertexDisplacement.DisplacementDistance")
                .ok_or_else(|| bad("vertex displacement input VertexDisplacement.DisplacementDistance"))?;
            v = [uv[0] as f32, uv[1] as f32, uv[2] as f32, uv[3] as f32, d[0] as f32];
        }
        side.push(("vertex-displacement.d12", v.iter().flat_map(|x| x.to_le_bytes()).collect()));
    }
    let mut atlas_frame = [0f32; 9];
    let mut sample = [0u8; SAMPLE];
    let enabled_input_gate_on = enabled_input_gate_on();
    let ok = has_any && all_resolved && !(enabled_input_gate_on && disabled_by_input);
    let size2d = if c.size2d && (c.plane5 || (c.mode == BillboardMode_ScreenAligned && c.screen_aligned && c.screen_size2d)) {
        let size = if ok {
            sem[Input_Billboard_SizeScale2 as usize].ok_or_else(|| bad("billboard missing source Size2D"))?
        } else {
            [0.; 4]
        };
        if c.plane5 {
            side.push((PLANE5_SIZE2D, size[..2].iter().flat_map(|v| (*v as f32).to_le_bytes()).collect()));
        }
        Some(size)
    } else {
        None
    };
    if ok {
        if let Some((cols, rows)) = c.atlas {
            let id = find_named("Atlas.TextureID").ok_or_else(|| bad("Atlas renderer missing source TextureID"))?[0];
            let corners = grid_corners(id, cols, rows)?;
            atlas_frame[..8].copy_from_slice(&corners);
            atlas_frame[8] = id as f32;
        }
        let pos = sem[Input_Position as usize].unwrap_or([0.; 4]);
        let mut size = size2d.or(sem[Input_SizeScale as usize]).unwrap_or([1., 1., 1., 0.]);
        let mut rotation = sem[Input_Mesh_Orientation as usize].unwrap_or([0., 0., 0., 1.]);
        let mut raw = [0u8; 256];
        if c.default_mesh {
            let mut named_map = BTreeMap::<&str, [f64; 4]>::new();
            for &(n, v) in named_stack[..named_len].iter().chain(&named_overflow) {
                named_map.insert(n, v);
            }
            super::default_mesh::write_raw_fields(&named_map, &mut raw);
        } else {
            for (off, count, name) in FIELDS {
                let default: [f64; 4] = if name.contains("UVScale") {
                    [1., 1., 0., 0.]
                } else if matches!(name, "Color.Color" | "Blend.BaseContribution" | "MonsterFade.Fade" | "Exposure.ExposureMultiplier") {
                    [1.; 4]
                } else {
                    [0.; 4]
                };
                let mut vals = find_named(name).unwrap_or(default);
                if !vals[..count].iter().all(|x| x.is_finite() && x.abs() < 1e6) {
                    vals = default;
                }
                for k in 0..count {
                    raw[off + k * 4..off + k * 4 + 4].copy_from_slice(&(vals[k] as f32).to_le_bytes());
                }
            }
        }
        if let Some(rgba) = c.water_tint
            && water_mesh_tint_on()
        {
            for (k, v) in rgba.into_iter().enumerate() {
                raw[64 + k * 4..64 + k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        if c.mesh && pos.iter().chain(&size).chain(&rotation).all(|x| x.is_finite() && x.abs() < 1e5) {
            for (k, v) in pos.iter().chain(&size).chain(&rotation).enumerate() {
                sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
            }
            sample[48..304].copy_from_slice(&raw);
            sample[304..308].copy_from_slice(&1u32.to_le_bytes());
        } else if pos.iter().chain(&size).chain(&rotation).all(|x| x.is_finite() && x.abs() < 1e5) {
            let axis0 = sem[Input_Billboard_Axis0 as usize].map(|a| [a[0], a[1], a[2]]).unwrap_or([0., 1., 0.]);
            let axis1 = sem[Input_Billboard_Axis1 as usize].map(|a| [a[0], a[1], a[2]]).unwrap_or([0.; 3]);
            let toward = bnorm([3. - pos[0], 2. - pos[1], -8. - pos[2]]);
            let mut right = bnorm(bcross([0., 1., 0.], toward));
            let mut up = bnorm(bcross(toward, right));
            let sx = size[0];
            let mut sy = if c.size2d { size[1] } else { size[0] };
            let x = bcross(axis0, axis1);
            if c.mode == BillboardMode_PlaneAligned && x[0] * x[0] + x[1] * x[1] + x[2] * x[2] > 1e-8 {
                right = bnorm(x);
                up = bcross(axis1, right);
                sy *= (0.0 + up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt();
                up = bnorm(up);
            } else if is_axis_aligned(c.mode) && axis0[0] * axis0[0] + axis0[1] * axis0[1] + axis0[2] * axis0[2] > 1e-8 {
                up = bnorm(axis0);
                right = bnorm(bcross(up, toward));
            }
            let a = sem[Input_Billboard_Rotation as usize].map(|w| w[0]).unwrap_or(0.);
            let (co, si) = (a.cos(), a.sin());
            let (r, u) = (right, up);
            right = std::array::from_fn(|i| co * r[i] - si * u[i]);
            up = std::array::from_fn(|i| si * r[i] + co * u[i]);
            rotation = quat(right, up);
            size = [sx * 2., sy * 2., 1., 0.];
            for (k, v) in pos.iter().chain(&size).chain(&rotation).enumerate() {
                sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
            }
            sample[48..304].copy_from_slice(&raw);
            sample[304..308].copy_from_slice(&1u32.to_le_bytes());
        }
    }
    if c.atlas.is_some() {
        side.push(("atlas.d12", atlas_frame.iter().flat_map(|x| x.to_le_bytes()).collect()));
    }
    if c.axis_camera {
        let a = sem[Input_Billboard_Axis0 as usize].unwrap_or([0.; 4]);
        side.push(("axis-camera.d12", a[..3].iter().flat_map(|x| (*x as f32).to_le_bytes()).collect()));
    }
    if c.default_billboard {
        // Legacy uses `.find()` (first matching resolved input); scan `all` directly to match first-wins.
        let find_first = |n: &str| all.iter().find(|i| i.renderer == Some(c.renderer) && i.name == n && i.resolved).map(|i| fwords(&i.words));
        let color = find_first("Diffuse.Color").unwrap_or([0.; 4]);
        for k in 0..4 {
            sample[48 + 64 + k * 4..48 + 68 + k * 4].copy_from_slice(&(color[k] as f32).to_le_bytes());
        }
        let fade = find_first("MonsterFade.Fade").map(|w| w[0]).unwrap_or(1.);
        sample[48 + 152..48 + 156].copy_from_slice(&(fade as f32).to_le_bytes());
    }
    if side.len() > 1 {
        side.sort_by_key(|(n, _)| PER_FRAME.iter().position(|r| r.0 == *n));
    }
    Ok((sample.to_vec(), side))
}

fn convert_rows_legacy(c: &ConversionConfig, all: &[InputRow]) -> Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    // package sidecar view: resolved unnamed inputs of this renderer.
    let mut sem_side = BTreeMap::<u64, [f64; 4]>::new();
    for i in all {
        if i.renderer == Some(c.renderer) && i.name.is_empty() && i.resolved {
            sem_side.insert(i.semantic, fwords(&i.words));
        }
    }
    let angle = sem_side.get(&u64::from(Input_Billboard_Rotation)).map(|w| w[0]).unwrap_or(0.);
    let mut side: Vec<(&'static str, Vec<u8>)> = Vec::new();
    if c.screen_aligned {
        side.push(("screen-aligned.d12", (angle as f32).to_le_bytes().to_vec()));
    }
    if c.plane5 {
        let a = sem_side.get(&u64::from(Input_Billboard_Axis0)).copied().unwrap_or([0.; 4]);
        let b = sem_side.get(&u64::from(Input_Billboard_Axis1)).copied().unwrap_or([0.; 4]);
        side.push(("source-plane5.d12", [a[0], a[1], a[2], b[0], b[1], b[2], angle].iter().flat_map(|x| (*x as f32).to_le_bytes()).collect()));
    }
    // owned_builder per-frame sample.
    let inputs: Vec<&InputRow> = all.iter().filter(|i| i.renderer == Some(c.renderer)).collect();
    if c.displacement {
        // package: zeros when the record's particle is absent, else the resolved named inputs.
        let mut v = [0f32; 5];
        if !inputs.is_empty() {
            let named = |n: &str| inputs.iter().find(|i| i.name == n && i.resolved).map(|i| fwords(&i.words)).ok_or_else(|| bad(format!("vertex displacement input {n}")));
            let uv = named("VertexDisplacement.DisplacementUVScaleAndOffset")?;
            let d = named("VertexDisplacement.DisplacementDistance")?;
            v = [uv[0] as f32, uv[1] as f32, uv[2] as f32, uv[3] as f32, d[0] as f32];
        }
        side.push(("vertex-displacement.d12", v.iter().flat_map(|x| x.to_le_bytes()).collect()));
    }
    let mut atlas_frame = [0f32; 9];
    let mut sample = vec![0u8; SAMPLE];
    // Respect PopcornFX's
    // per-renderer unnamed semantic 2 (`Enabled`, Core rule: `words[0] != 0`, matching
    // `live_skull.rs:307` and `standard_body.rs:133`). Shared Health/Mana shrine templates
    // (`vfx_health_shrine_caves_act_1`, `vfx_shrine_health_sewer`, etc.) contain BOTH
    // `vfx_shrine_health_water.model` (crimson) and `vfx_shrine_mana_water.model` (blue) toggled by
    // `__a_Health` -> semantic 2; ignoring semantic 2 caused the disabled blue mana pool to overdraw
    // the crimson health pool! Rollback: `D2R_PARTICLE_SEM2_ENABLED=0`.
    let enabled_input_gate_on = enabled_input_gate_on();
    let enabled_by_input = !enabled_input_gate_on
        || !inputs.iter().any(|i| i.name.is_empty() && i.semantic == u64::from(Input_Enabled) && i.words[0] == 0);
    let ok = !inputs.is_empty() && inputs.iter().all(|i| i.resolved) && enabled_by_input;
    let size2d = if c.size2d && c.plane5 {
        let size = if ok {
            *sem_side.get(&u64::from(Input_Billboard_SizeScale2)).ok_or_else(|| bad("billboard missing source Size2D"))?
        } else {
            [0.; 4]
        };
        side.push((PLANE5_SIZE2D, size[..2].iter().flat_map(|v| (*v as f32).to_le_bytes()).collect()));
        Some(size)
    } else if c.size2d && c.mode == BillboardMode_ScreenAligned && c.screen_aligned && c.screen_size2d {
        if ok {
            sem_side.get(&u64::from(Input_Billboard_SizeScale2)).copied()
        } else {
            Some([0.; 4])
        }
    } else {
        None
    };
    if ok {
        let mut named = BTreeMap::<&str, [f64; 4]>::new(); // Borrowed names, no String per input
        let mut sem = BTreeMap::<u64, [f64; 4]>::new();
        for i in &inputs {
            if i.name.is_empty() {
                sem.insert(i.semantic, fwords(&i.words));
            } else {
                named.insert(i.name, fwords(&i.words));
            }
        }
        if let Some((cols, rows)) = c.atlas {
            let id = named.get("Atlas.TextureID").ok_or_else(|| bad("Atlas renderer missing source TextureID"))?[0];
            let corners = grid_corners(id, cols, rows)?;
            atlas_frame[..8].copy_from_slice(&corners);
            atlas_frame[8] = id as f32;
        }
        let pos = sem.get(&u64::from(Input_Position)).copied().unwrap_or([0.; 4]);
        let mut size = size2d.or_else(|| sem.get(&u64::from(Input_SizeScale)).copied()).unwrap_or([1., 1., 1., 0.]);
        let mut rotation = sem.get(&u64::from(Input_Mesh_Orientation)).copied().unwrap_or([0., 0., 0., 1.]);
        let mut raw = [0u8; 256];
        for (off, count, name) in FIELDS {
            let default: [f64; 4] = if name.contains("UVScale") { [1., 1., 0., 0.] } else if ["Color.Color", "Blend.BaseContribution", "MonsterFade.Fade", "Exposure.ExposureMultiplier"].contains(&name) { [1.; 4] } else { [0.; 4] };
            let mut vals = named.get(name).copied().unwrap_or(default);
            if !vals[..count].iter().all(|x| x.is_finite() && x.abs() < 1e6) {
                vals = default;
            }
            for k in 0..count {
                raw[off + k * 4..off + k * 4 + 4].copy_from_slice(&(vals[k] as f32).to_le_bytes());
            }
        }
        if c.default_mesh {
            // standard_mesh_material.py fields only.
            raw = [0u8; 256];
            super::default_mesh::write_raw_fields(&named, &mut raw);
        }
        if let Some(rgba) = c.water_tint
            && water_mesh_tint_on()
        {
            for (k, v) in rgba.into_iter().enumerate() {
                raw[64 + k * 4..64 + k * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        if c.mesh && pos.iter().chain(&size).chain(&rotation).all(|x| x.is_finite() && x.abs() < 1e5) {
            // owned_builder mesh records (not quad, not ribbon): source pos/size/rotation as captured.
            for (k, v) in pos.iter().chain(&size).chain(&rotation).enumerate() {
                sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
            }
            sample[48..304].copy_from_slice(&raw);
            sample[304..308].copy_from_slice(&1u32.to_le_bytes());
        } else if pos.iter().chain(&size).chain(&rotation).all(|x| x.is_finite() && x.abs() < 1e5) {
            // isQuad, not ribbon (the placed records): fixed inspection-camera billboard expansion.
            let axis0 = sem.get(&u64::from(Input_Billboard_Axis0)).map(|a| [a[0], a[1], a[2]]).unwrap_or([0., 1., 0.]);
            let axis1 = sem.get(&u64::from(Input_Billboard_Axis1)).map(|a| [a[0], a[1], a[2]]).unwrap_or([0.; 3]);
            let toward = bnorm([3. - pos[0], 2. - pos[1], -8. - pos[2]]);
            let mut right = bnorm(bcross([0., 1., 0.], toward));
            let mut up = bnorm(bcross(toward, right));
            let sx = size[0];
            let mut sy = if c.size2d { size[1] } else { size[0] };
            let x = bcross(axis0, axis1);
            if c.mode == BillboardMode_PlaneAligned && x[0] * x[0] + x[1] * x[1] + x[2] * x[2] > 1e-8 {
                right = bnorm(x);
                up = bcross(axis1, right);
                sy *= (0.0 + up[0] * up[0] + up[1] * up[1] + up[2] * up[2]).sqrt();
                up = bnorm(up);
            } else if is_axis_aligned(c.mode) && axis0[0] * axis0[0] + axis0[1] * axis0[1] + axis0[2] * axis0[2] > 1e-8 {
                up = bnorm(axis0);
                right = bnorm(bcross(up, toward));
            }
            let a = sem.get(&u64::from(Input_Billboard_Rotation)).map(|w| w[0]).unwrap_or(0.);
            let (co, si) = (a.cos(), a.sin());
            let (r, u) = (right, up);
            right = std::array::from_fn(|i| co * r[i] - si * u[i]);
            up = std::array::from_fn(|i| si * r[i] + co * u[i]);
            rotation = quat(right, up);
            size = [sx * 2., sy * 2., 1., 0.];
            for (k, v) in pos.iter().chain(&size).chain(&rotation).enumerate() {
                sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
            }
            sample[48..304].copy_from_slice(&raw);
            sample[304..308].copy_from_slice(&1u32.to_le_bytes());
        }
    }
    if c.atlas.is_some() {
        side.push(("atlas.d12", atlas_frame.iter().flat_map(|x| x.to_le_bytes()).collect()));
    }
    if c.axis_camera {
        let a = sem_side.get(&u64::from(Input_Billboard_Axis0)).copied().unwrap_or([0.; 4]);
        side.push(("axis-camera.d12", a[..3].iter().flat_map(|x| (*x as f32).to_le_bytes()).collect()));
    }
    if c.default_billboard {
        let named = |n: &str| inputs.iter().find(|i| i.name == n && i.resolved).map(|i| fwords(&i.words));
        let color = named("Diffuse.Color").unwrap_or([0.; 4]);
        for k in 0..4 {
            sample[48 + 64 + k * 4..48 + 68 + k * 4].copy_from_slice(&(color[k] as f32).to_le_bytes());
        }
        let fade = named("MonsterFade.Fade").map(|w| w[0]).unwrap_or(1.);
        sample[48 + 152..48 + 156].copy_from_slice(&(fade as f32).to_le_bytes());
    }
    // Store order is the PER_FRAME name order.
    side.sort_by_key(|(n, _)| PER_FRAME.iter().position(|r| r.0 == *n));
    Ok((sample, side))
}
/// ribbon: one ribbon segment of a frame (tools/source_ribbon_segments.py `segment_frames`).
#[derive(Clone, Debug, PartialEq)]
pub struct RibbonSeg {
    /// Index (in the frame's point list) of the older endpoint `a`: its inputs give the material fields.
    pub a: usize,
    /// pos (midpoint, w 0), size (length, 2 x width of a, 1, 0), rotation quat(right, up).
    pub transform: [f64; 12],
    /// `CustomTextureU.TextureU` of a and b, when both have it.
    pub uv: Option<(f64, f64)>,
    /// Point indices [older neighbour of a (a at the chain end), a, b, newer neighbour of b
    /// (b at the chain end)] in the parent's selfId order: the nodes of the original per-node strip.
    pub chain: [usize; 4],
}
/// A live particle of a ribbon renderer: (selfId, parentSelfId, its input rows), in captureFrame order.
pub type RibbonPoint<'r, 'a> = (u64, u64, &'r [InputRow<'a>]);
fn is_ribbon_identity(semantic: u64) -> bool {
    semantic == u64::from(Input_Ribbon_SelfID) || semantic == u64::from(Input_Ribbon_ParentID)
}

/// The ribbon segments of renderer `renderer` in one frame, in the compact `live-segments-v1` slot order
/// (sorted by the endpoint selfIds). source_ribbon_segments.py `segment_frames` with
/// `ribbon_mode_policy='source-modes-v1'`:
/// - a point takes part when every input of the renderer except SelfID/ParentID (semantics 9, 10) is
///   resolved and it has position (0) and size (1), plus axis (8) unless `mode` is 0;
/// - points are grouped by parentSelfId and sorted by selfId; each consecutive pair is a segment;
/// - right = normalised b - a (pairs closer than 1e-7 are skipped); up by `General.BillboardingMode`:
///   0 = normalised cross(right, a - camera) (`camera`: effect space, the view the simulation used),
///   1 = normalised cross(axis of a, right), 2 = normalised axis of a; other modes are refused;
///   a segment whose up is degenerate (|up|^2 < 0.5) is skipped.
///
/// The second value is the number of joined point pairs before those two skips: the slot capacity a
/// packager reserves (ribbon). A missile ribbon whose points span the path from the emission point to
/// the moving effect collapses to zero-length pairs under a static simulation, yet draws once it moves.
pub fn ribbon_segments(points: &[RibbonPoint], renderer: u64, mode: u32, camera: [f64; 3]) -> Result<(Vec<RibbonSeg>, usize)> {
    struct P {
        i: usize,
        id: u64,
        pos: [f64; 3],
        width: f64,
        axis: Option<[f64; 3]>,
        u: Option<f64>,
    }
    let mut groups: BTreeMap<u64, Vec<P>> = BTreeMap::new();
    for (i, (id, parent, rows)) in points.iter().enumerate() {
        let rows: Vec<&InputRow> = rows.iter().filter(|r| r.renderer == Some(renderer)).collect();
        if rows.iter().any(|r| !r.resolved && !is_ribbon_identity(r.semantic)) {
            continue;
        }
        // Python dicts: the last row of a semantic/name wins; unresolved rows carry no words.
        let sem = |s: u64| rows.iter().rev().find(|r| r.resolved && r.name.is_empty() && r.semantic == s).map(|r| fwords(&r.words));
        let (Some(p0), Some(p1)) = (sem(u64::from(Input_Position)), sem(u64::from(Input_SizeScale))) else { continue };
        let axis = sem(u64::from(Input_Ribbon_Axis)).map(|a| [a[0], a[1], a[2]]);
        if mode != ERibbonMode::RibbonMode_ViewposAligned && axis.is_none() {
            continue;
        }
        let u = rows.iter().rev().find(|r| r.resolved && r.name == "CustomTextureU.TextureU").map(|r| fwords(&r.words)[0]);
        groups.entry(*parent).or_default().push(P { i, id: *id, pos: [p0[0], p0[1], p0[2]], width: p1[0], axis, u });
    }
    let mut out = Vec::new();
    let mut pairs = 0;
    for g in groups.values_mut() {
        g.sort_by_key(|p| p.id);
        pairs += g.len().saturating_sub(1);
        for (k, w) in g.windows(2).enumerate() {
            let (a, b) = (&w[0], &w[1]);
            let chain = [g[k.saturating_sub(1)].i, a.i, b.i, g[(k + 2).min(g.len() - 1)].i];
            let delta: [f64; 3] = std::array::from_fn(|k| b.pos[k] - a.pos[k]);
            let length = (0.0 + delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
            if length < 1e-7 {
                continue;
            }
            let right = bnorm(delta);
            let up = match (mode, a.axis) {
                (ERibbonMode::RibbonMode_ViewposAligned, _) => bnorm(bcross(right, std::array::from_fn(|k| a.pos[k] - camera[k]))),
                (ERibbonMode::RibbonMode_NormalAxisAligned, Some(x)) => bnorm(bcross(x, right)),
                (ERibbonMode::RibbonMode_SideAxisAligned, Some(x)) => bnorm(x),
                _ => return Err(bad(format!("ribbon billboarding mode {mode} outside source-modes-v1 (0, 1, 2)"))),
            };
            if 0.0 + up[0] * up[0] + up[1] * up[1] + up[2] * up[2] < 0.5 {
                continue;
            }
            let q = quat(right, up);
            let mid: [f64; 3] = std::array::from_fn(|k| (a.pos[k] + b.pos[k]) / 2.);
            let transform = [mid[0], mid[1], mid[2], 0., length, 2. * a.width, 1., 0., q[0], q[1], q[2], q[3]];
            out.push(((a.id, b.id), RibbonSeg { a: a.i, transform, uv: a.u.zip(b.u), chain }));
        }
    }
    out.sort_by_key(|s| s.0);
    Ok((out.into_iter().map(|s| s.1).collect(), pairs))
}
/// ribbon: the sample of ribbon segment `seg` (owned_builder `isRibbon`): the 862-builder sample of
/// endpoint a's inputs without SelfID/ParentID (`rows`), its pos/size/rotation replaced by the segment and,
/// with `CustomTextureU`, the four UV scale/offset fields (raw 80, 96, 112, 128) remapped to [ua, ub]
/// along the segment. `None` (no segment in this slot this frame) = the absent-particle sample.
pub fn convert_ribbon(c: &ConversionConfig, rows: &[InputRow], seg: Option<&RibbonSeg>) -> Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    need(c.atlas.is_none() && !c.screen_aligned && !c.plane5 && !c.axis_camera && !c.default_billboard && !c.displacement, "ribbon record with a quad sidecar")?;
    let Some(seg) = seg else { return convert_rows(c, &[]) };
    let own: Vec<InputRow> = rows.iter().filter(|r| !is_ribbon_identity(r.semantic)).map(|r| InputRow { name: r.name, ..*r }).collect();
    // The mesh sample keeps the source transform; owned_builder then replaces it (same finite check).
    let (mut sample, side) = convert_rows(&ConversionConfig { mesh: true, ..c.clone() }, &own)?;
    if sample[304..308] == [0; 4] {
        return Ok((sample, side));
    }
    for (k, v) in seg.transform.iter().enumerate() {
        sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
    }
    if let Some((ua, ub)) = seg.uv {
        for off in [80, 96, 112, 128] {
            let at = 48 + off;
            let f = |k: usize| f32::from_le_bytes(sample[at + k * 4..at + k * 4 + 4].try_into().unwrap()) as f64;
            let (sx, sy, ox, oy) = (f(0), f(1), f(2), f(3));
            for (k, v) in [sx * (ub - ua), sy, ox + sx * ua, oy].into_iter().enumerate() {
                sample[at + k * 4..at + k * 4 + 4].copy_from_slice(&(v as f32).to_le_bytes());
            }
        }
    }
    Ok((sample, side))
}
fn unpack(field: &Value) -> Vec<u32> {
    let h = field["hex"].as_str().unwrap_or("");
    (0..h.len() / 8).map(|i| u32::from_str_radix(&h[i * 8..i * 8 + 8], 16).map(u32::swap_bytes).unwrap_or(0)).collect()
}
/// Build the per-record conversion configs from the capture objects and the bundle metadata.
pub fn live_configs(objects: &BTreeMap<String, BTreeMap<String, Value>>, first_frame: &Value, effect: &ParticleEffect) -> Result<Vec<ConversionConfig>> {
    let meta: Value = serde_json::from_slice(&pack::read_file(&effect.bundle.join("effect.json"))?).map_err(bad)?; // In-entry packs
    let mut out = Vec::new();
    for (r, rec) in meta["records"].as_array().ok_or_else(|| bad("records"))?.iter().enumerate() {
        let (li, ri, pi) = (rec["layer"].as_u64().unwrap() as usize, rec["renderer"].as_u64().unwrap(), rec["particleIndex"].as_u64().unwrap() as usize);
        need(rec["ribbon"] == false, "live conversion covers non-ribbon records only")?;
        let uid = first_frame["layers"][li]["sourceUid"].as_str().ok_or_else(|| bad("layer uid"))?;
        let rids = unpack(&objects[uid]["Renderers"]);
        let rid = rids[ri as usize + 1];
        let rr = &objects[&format!("${rid:08X}")];
        let mut props = BTreeMap::new();
        for u in unpack(&rr["Properties"]).into_iter().skip(1) {
            let o = &objects[&format!("${u:08X}")];
            props.insert(o["PropertyName"]["string"].as_str().unwrap_or("").to_owned(), o.clone());
        }
        let num = |k: &str| props.get(k).and_then(|p| p.get("PropertyValueNumeric")).map(|f| unpack(f)[0]).unwrap_or(0);
        let atlas = rec["atlas"].as_array().map(|a| (a[0].as_u64().unwrap() as u32, a[1].as_u64().unwrap() as u32));
        let names = effect.records[r].store.sidecar_names();
        let water_tint = rec["waterTint1204"].as_array().filter(|a| a.len() == 4).and_then(|a| {
            Some([a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32, a[3].as_f64()? as f32])
        });
        out.push(ConversionConfig { layer: li, renderer: ri, particle: pi, atlas, mode: num("General.BillboardingMode"), size2d: num("General.EnableSize2D") != 0,
            screen_size2d: effect.key == ACT2_GUSTS || screen_size2d_on(),
            screen_aligned: names.iter().any(|n| n == "screen-aligned.d12"), plane5: names.iter().any(|n| n == "source-plane5.d12"),
            mesh: rec["quad"] != true, displacement: names.iter().any(|n| n == "vertex-displacement.d12"),
            axis_camera: names.iter().any(|n| n == "axis-camera.d12"), default_billboard: uses_default_billboard(rec, num("General.BillboardingMode")),
            default_mesh: super::default_mesh::bound_record(rec),
            water_tint });
    }
    Ok(out)
}
/// The 168 restore rule's record selection: feature set `Default_Billboard.pkma` and billboarding mode 2.
/// Also a mode-0 record packed with the default pair (effect.json `defaultBillboard`).
pub fn uses_default_billboard(rec: &Value, mode: u32) -> bool {
    (rec["featureSetPath"].as_str().is_some_and(|p| p.ends_with("Default_Billboard.pkma")) && mode == BillboardMode_AxisAligned)
        || rec["defaultBillboard"].as_str() == Some(crate::prepared::packaging::DEFAULT_PAIR0)
}
/// Parse a capture's object rows (`kind == object`) into uid -> field name -> field.
pub fn object_row(row: &Value, objects: &mut BTreeMap<String, BTreeMap<String, Value>>) {
    let mut f = BTreeMap::new();
    for x in row["fields"].as_array().into_iter().flatten() {
        f.insert(x["name"].as_str().unwrap_or("").to_owned(), x.clone());
    }
    objects.insert(row["uid"].as_str().unwrap_or("").to_owned(), f);
}

/// The native root word comes from an unresolved per-worker
/// provider, so the root word is a labelled HOST POLICY, deterministic per instance:
/// FNV-1a 32 of the stable placement key (source preset, entity id, world x/z). The child
/// rule is native (probe_b D2R_NATIVE_SEED: parentWord + RandomSeedModifier + 111).
/// The reference runtime's effectId hash is not used.
pub struct PlacementSeed;
impl PlacementSeed {
    pub fn word(instance: &ParticleInstance) -> u32 {
        let key = format!("{}#{}@{:.3},{:.3}", instance.source, instance.entity_id, instance.world[12], instance.world[14]);
        key.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
    }
}
/// Native per-frame sub-step count (887r B.2, NATIVE-EXEC):
/// n = clamp(ceil(dt / max(MaxTickDelta, 1e-12)), 1, MaxTickCount); n = MaxTickCount when it is <= 1;
/// the ceiling is `-(round_even(-0.5 - 2x) >> 1)` with x clamped to [0, 2^30]. Each step uses dt * (1/n).
pub fn substeps(max_tick_delta: f32, max_tick_count: u32, subdividable: bool, preferred: u32, dts: &[f32]) -> u32 {
    if !subdividable || preferred == 2 {
        return 1;
    }
    if max_tick_count <= 1 {
        return max_tick_count;
    }
    let dt = dts.iter().copied().fold(0f32, f32::max);
    let x = (dt / max_tick_delta.max(1e-12)).clamp(0., 1_073_741_824.);
    let n = -((((-0.5f32 - 2. * x).round_ties_even()) as i32) >> 1);
    n.clamp(1, max_tick_count as i32) as u32
}
/// What the renderer draws for one record of an instance this frame.
pub enum ParticleSource {
    /// The shared immutable recorded frame.
    Recorded(usize),
    /// A live frame of this instance (`hold` = the wanted frame is not simulated yet).
    Live { frame: ParticleFrame, hold: bool },
    /// Nothing simulated yet (seeded instance without shared prefix).
    Pending,
}
#[cfg(test)]
mod tests {
    use super::*;
    // 878b integration: repository root from D2R_ROOT (default: this checkout).
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    /// The Rust port of the 862 builder per-frame sample and the package/sidecar
    /// sidecars reproduces every recorded byte of all four placed records (600 frames).
    #[test]
    #[ignore = "reads the local 887 captures/bundles; CPU only"]
    fn builder_port_reproduces_recorded_frames() {
        let keys = BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
        let catalogue = Catalogue::load(&repo(), &keys).unwrap();
        for (key, name) in [(BUNDLES[0].0, "fog20"), (BUNDLES[1].0, "mist30"), (BUNDLES[2].0, "fogbase")] {
            let effect = &catalogue.effects[key];
            let text = std::fs::read_to_string(repo().join(format!("S/particles887/livecheck/{name}/fixed.txt.jsonl"))).unwrap();
            let mut objects = BTreeMap::new();
            let mut configs = None;
            let mut n = 0;
            for line in text.lines() {
                let row: Value = serde_json::from_str(line).unwrap();
                match row["kind"].as_str() {
                    Some("object") => object_row(&row, &mut objects),
                    Some("frame") => {
                        let cs = configs.get_or_insert_with(|| live_configs(&objects, &row, effect).unwrap());
                        let f = row["frame"].as_u64().unwrap() as usize;
                        for (rec, c) in effect.records.iter().zip(cs.iter()) {
                            let (sample, side) = convert(c, &row).unwrap();
                            let old = rec.store.frame(f).unwrap();
                            assert_eq!(&old.sample[..], &sample[..], "{name} part {} frame {f} sample", rec.part);
                            assert_eq!(old.side.len(), side.len(), "{name} sidecar set");
                            for (k, b) in &side {
                                assert_eq!(old.side.get(k).map(|v| &v[..]), Some(&b[..]), "{name} part {} frame {f} {k}", rec.part);
                            }
                        }
                        n += 1;
                    }
                    _ => {}
                }
            }
            assert_eq!(n, 600);
        }
    }
    /// Keep the existing test filter. The default cases use integer time units,
    /// with the external comparison in substeps_reference.
    #[test]
    fn substeps_match_native_vectors() {
        // Each unit is exactly 1/64 s. Count whole and partial ticks in integers.
        for tick in [3u32, 8, 11] {
            let limit = tick as f32 / 64.0;
            for units in 0..=16 * tick {
                let dt = units as f32 / 64.0;
                for cap in [0u32, 1, 2, 7, 16] {
                    let want = units.div_ceil(tick).max(1).min(cap);
                    let dts = [dt / 2.0, dt, dt / 4.0];
                    assert_eq!(substeps(limit, cap, true, 0, &dts), want, "{tick} {units} {cap}");
                }
            }
        }
        let tick = 0.125f32;
        for (dt, want) in [(tick.next_down(), 1), (tick, 1), (tick.next_up(), 2)] {
            assert_eq!(substeps(tick, 4, true, 0, &[dt]), want);
        }
        assert_eq!(substeps(tick, 4, true, 0, &[]), 1);
        assert_eq!(substeps(tick, 4, true, 0, &[0.375, tick]), 3);
        assert_eq!(substeps(tick, 4, true, 0, &[tick, 0.375]), 3);
        assert_eq!(substeps(0.0, 4, true, 0, &[1.5e-12]), 2);
        assert_eq!(substeps(0.0, 4, true, 0, &[0.375]), 4);
        assert_eq!(substeps(tick, 4, true, 2, &[0.375]), 1);
        assert_eq!(substeps(tick, 4, false, 0, &[0.375]), 1);
    }

    #[test]
    #[ignore = "requires D2R_SUBSTEPS_REFERENCE and D2R_SUBSTEPS_SHA256"]
    fn substeps_reference() {
        let path = std::env::var_os("D2R_SUBSTEPS_REFERENCE").expect("substep reference path");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(d2r_assets::prepared::sha256_hex(&bytes), std::env::var("D2R_SUBSTEPS_SHA256").unwrap());
        // Tick limit and frame deltas are IEEE 754 binary32 words.
        type Case = (u32, u32, bool, u32, Vec<u32>, u32);
        let cases: [Case; 15] = serde_json::from_slice(&bytes).unwrap();
        for (index, (limit, cap, enabled, preferred, words, want)) in cases.into_iter().enumerate() {
            let dts: Vec<_> = words.into_iter().map(f32::from_bits).collect();
            assert_eq!(substeps(f32::from_bits(limit), cap, enabled, preferred, &dts), want, "case {index}");
        }
    }

    #[test]
    fn renderer_ids_distinguish_axes_and_ribbon_identity() {
        for mode in 0..=6 {
            assert_eq!(is_axis_aligned(mode), (2..=4).contains(&mode));
        }
        assert!(!is_axis_aligned(u32::MAX));
        for semantic in 0..=14 {
            assert_eq!(is_ribbon_identity(semantic), matches!(semantic, 9 | 10));
        }
        assert!(!is_ribbon_identity((1 << 32) + 9));
    }

    #[test]
    fn convert_fast_gate_and_matches_legacy_exact() {
        assert!(convert_fast_for(None));
        assert!(convert_fast_for(Some("1")));
        assert!(!convert_fast_for(Some("0")));
        assert!(!convert_fast_for(Some(" 0 ")));
        let f4 = |a: [f32; 4]| a.map(f32::to_bits);
        let rows = vec![
            InputRow { renderer: Some(0), name: "", semantic: 0, resolved: true, words: f4([1.5, 2.25, -3.75, 0.0]) },
            InputRow { renderer: Some(0), name: "", semantic: 1, resolved: true, words: f4([0.5, 0.75, 1.0, 0.0]) },
            InputRow { renderer: Some(0), name: "", semantic: 4, resolved: true, words: f4([0.0, 1.0, 0.0, 0.0]) },
            InputRow { renderer: Some(0), name: "", semantic: 5, resolved: true, words: f4([1.0, 0.0, 0.0, 0.0]) },
            InputRow { renderer: Some(0), name: "", semantic: 6, resolved: true, words: f4([0.4, 0.0, 0.0, 0.0]) },
            InputRow { renderer: Some(0), name: "", semantic: 7, resolved: true, words: f4([0.6, 1.2, 0.0, 0.0]) },
            InputRow { renderer: Some(0), name: "", semantic: 14, resolved: true, words: f4([0.0, 0.0, 0.0, 1.0]) },
            InputRow { renderer: Some(0), name: "Color.Color", semantic: 0, resolved: true, words: f4([0.9, 0.8, 0.7, 0.5]) },
            InputRow { renderer: Some(0), name: "Atlas.TextureID", semantic: 0, resolved: true, words: f4([3.0, 0.0, 0.0, 0.0]) },
            InputRow { renderer: Some(0), name: "Diffuse.Color", semantic: 0, resolved: true, words: f4([0.2, 0.3, 0.4, 1.0]) },
            InputRow { renderer: Some(0), name: "MonsterFade.Fade", semantic: 0, resolved: true, words: f4([0.75, 0.0, 0.0, 0.0]) },
            InputRow { renderer: Some(1), name: "Color.Color", semantic: 0, resolved: false, words: f4([0.0; 4]) },
        ];
        for (mode, mesh, plane5, screen_aligned, size2d, atlas, axis_camera, default_billboard) in [
            (0u32, false, false, false, false, None, false, false),
            (2, false, false, true, false, Some((4, 4)), true, false),
            (5, false, true, false, true, Some((2, 2)), false, true),
            (0, true, false, false, false, None, false, false),
        ] {
            let c = ConversionConfig {
                layer: 0, renderer: 0, particle: 0, mode, mesh, plane5, screen_aligned,
                size2d, screen_size2d: false, atlas, axis_camera, displacement: false,
                default_billboard, default_mesh: false, water_tint: None,
            };
            let leg = convert_rows_legacy(&c, &rows).unwrap();
            let fast = convert_rows_fast(&c, &rows).unwrap();
            assert_eq!(leg, fast, "mode={mode} mesh={mesh} plane5={plane5}");
            if mesh {
                let ct = ConversionConfig { water_tint: Some([0.6, 0.05, 0.05, 0.9]), ..c };
                assert_eq!(convert_rows_legacy(&ct, &rows).unwrap(), convert_rows_fast(&ct, &rows).unwrap(), "water_tint parity");
            }
        }
    }

    #[test]
    fn record_pack_plan_matches_convert_rows_exact() {
        use d2r_particles::pvm::vm::Rv;
        use d2r_particles::pvm::capture::{InputPlan, LayerPlan};

        let f4 = |a: [f32; 4]| a.map(f32::to_bits);
        let rv = |a: [f32; 4]| Rv { l: f4(a), n: 4, b: 0 };
        let ext = vec![
            rv([1.5, 2.25, -3.75, 0.0]),         // 0: pos
            rv([0.5, 0.75, 1.0, 0.0]),           // 1: size
            rv([0.0, 1.0, 0.0, 0.0]),            // 2: axis0
            rv([1.0, 0.0, 0.0, 0.0]),            // 3: axis1
            rv([0.4, 0.0, 0.0, 0.0]),            // 4: angle
            rv([0.6, 1.2, 0.0, 0.0]),            // 5: size2d
            rv([0.0, 1.0, 0.0, 0.0]),            // 6: non-identity mesh rotation
            rv([0.9, 0.8, 0.7, 0.5]),            // 7: Color.Color
            rv([3.0, 0.0, 0.0, 0.0]),            // 8: Atlas.TextureID
            rv([0.2, 0.3, 0.4, 1.0]),            // 9: Diffuse.Color (first)
            rv([0.75, 0.0, 0.0, 0.0]),           // 10: MonsterFade.Fade
            rv([2.0, 2.0, 0.1, 0.2]),            // 11: DisplacementUV
            rv([0.35, 0.0, 0.0, 0.0]),           // 12: DisplacementDistance
            rv([1.0, 0.0, 0.0, 0.0]),            // 13: sem2 enabled
            rv([0.9, 0.1, 0.2, 0.8]),            // 14: Diffuse.Color (second, tests first vs last wins)
        ];
        let inp = |renderer: usize, semantic: u32, name: &str, slot: Option<u16>, constant: Option<[u32; 4]>| InputPlan {
            renderer,
            semantic,
            storage: 0,
            name: name.into(),
            field: String::new(),
            native_type: 31,
            slot,
            constant,
        };
        let layer_plan = LayerPlan {
            inputs: vec![
                inp(0, 0, "", Some(0), None),
                inp(0, 1, "", Some(1), None),
                inp(0, 2, "", Some(13), None),
                inp(0, 4, "", Some(2), None),
                inp(0, 5, "", Some(3), None),
                inp(0, 6, "", Some(4), None),
                inp(0, 7, "", Some(5), None),
                inp(0, 12, "", None, Some(f4([1.0, 0.0, 0.0, 0.0]))),
                inp(0, 14, "", Some(6), None),
                inp(0, 0, "Color.Color", Some(7), None),
                inp(0, 0, "Atlas.TextureID", Some(8), None),
                inp(0, 0, "Diffuse.Color", Some(9), None),
                inp(0, 0, "Diffuse.Color", Some(14), None),
                inp(0, 0, "MonsterFade.Fade", Some(10), None),
                inp(0, 0, "VertexDisplacement.DisplacementUVScaleAndOffset", Some(11), None),
                inp(0, 0, "VertexDisplacement.DisplacementDistance", Some(12), None),
                inp(0, 0, "Exposure.ExposureMultiplier", None, Some(f4([2.5, 0.0, 0.0, 0.0]))),
                inp(1, 0, "Color.Color", None, None),
            ],
            inv_life: None,
            fields: vec![],
        };
        let rows: Vec<InputRow> = layer_plan
            .inputs
            .iter()
            .map(|i| {
                let words = match (i.slot, i.constant) {
                    (Some(s), _) => ext[s as usize].l,
                    (None, Some(k)) => k,
                    _ => [0; 4],
                };
                InputRow {
                    renderer: Some(i.renderer as u64),
                    semantic: i.semantic as u64,
                    name: &i.name,
                    resolved: i.slot.is_some() || i.constant.is_some(),
                    words,
                }
            })
            .collect();

        for (mode, mesh, plane5, screen_aligned, size2d, atlas, axis_camera, displacement, default_billboard, default_mesh, water_tint) in [
            (0u32, false, false, false, false, None, false, false, false, false, None),
            (2, false, false, true, false, Some((4, 4)), true, false, false, false, None),
            (5, false, true, false, true, Some((2, 2)), false, true, true, false, None),
            (0, true, false, false, false, None, false, true, false, true, None),
            (0, true, false, false, false, None, false, false, false, false, Some([0.6, 0.05, 0.05, 0.9])),
        ] {
            let c = ConversionConfig {
                layer: 0,
                renderer: 0,
                particle: 0,
                mode,
                mesh,
                plane5,
                screen_aligned,
                size2d,
                screen_size2d: false,
                atlas,
                axis_camera,
                displacement,
                default_billboard,
                default_mesh,
                water_tint,
            };
            let plan = RecordPackPlan::compile(&c, &layer_plan, ext.len(), false);
            let (want_sample, want_side) = convert_rows_fast(&c, &rows).unwrap();
            let want_side_map = shared_side(want_side);
            let got = pack_particle_frame(&c, &plan, &ext, None, 1, 0, false).unwrap().unwrap();
            assert_eq!(&got.sample[..], &want_sample[..], "sample mismatch mode={mode} mesh={mesh} dm={default_mesh}");
            assert_eq!(got.side, want_side_map, "side mismatch mode={mode} mesh={mesh} dm={default_mesh}");

            if mesh {
                // Read the D2R quaternion from semantic 14 even when a distinct
                // quaternion is present at semantic 12.
                let orientation: [f32; 4] = std::array::from_fn(|i| {
                    let offset = 32 + 4 * i;
                    f32::from_le_bytes(got.sample[offset..offset + 4].try_into().unwrap())
                });
                assert_eq!(orientation, [0.0, 1.0, 0.0, 0.0]);
                assert_eq!(&convert_rows_legacy(&c, &rows).unwrap().0[32..48], &got.sample[32..48]);
            }

            // Empty frame parity.
            let (empty_sample, empty_side) = convert_rows_fast(&c, &[]).unwrap();
            let empty_got = pack_empty_frame(&c);
            assert_eq!(&empty_got.sample[..], &empty_sample[..], "empty sample mismatch");
            assert_eq!(empty_got.side, shared_side(empty_side), "empty side mismatch");
        }

        // Disabled particle (sem2 == 0) skips frame when skip_disabled == true.
        let mut ext_off = ext.clone();
        ext_off[13] = Rv { l: [0; 4], n: 1, b: 0 };
        let c = ConversionConfig {
            layer: 0, renderer: 0, particle: 0, mode: 0, mesh: false, plane5: false,
            screen_aligned: true, size2d: false, screen_size2d: false, atlas: None,
            axis_camera: false, displacement: false, default_billboard: true,
            default_mesh: false, water_tint: None,
        };
        let plan = RecordPackPlan::compile(&c, &layer_plan, ext_off.len(), false);
        assert!(pack_particle_frame(&c, &plan, &ext_off, None, 1, 0, true).unwrap().is_none());
        let disabled = pack_particle_frame(&c, &plan, &ext_off, None, 1, 0, false).unwrap().unwrap();
        assert_eq!(disabled.sample[304..308], [0; 4]);
        // Truncated `ext` slice must not panic (bounds-checked slot lookup).
        let short_ext = &ext[..2];
        assert!(pack_particle_frame(&c, &plan, short_ext, None, 1, 0, true).is_ok());
    }

    #[test]
    fn water_tint_writes_color_at_sample_112_128() {
        let tint = [0.65f32, 0.04, 0.02, 0.92];
        let c = ConversionConfig {
            layer: 0,
            renderer: 0,
            particle: 0,
            atlas: None,
            mode: 0,
            size2d: false,
            screen_size2d: false,
            screen_aligned: false,
            plane5: false,
            mesh: true,
            displacement: false,
            axis_camera: false,
            default_billboard: false,
            default_mesh: false,
            water_tint: Some(tint),
        };
        let w = |v: [f32; 4]| v.map(f32::to_bits);
        let rows = [
            InputRow { renderer: Some(0), semantic: 0, name: "", resolved: true, words: w([0., 1., 0., 0.]) },
            InputRow { renderer: Some(0), semantic: 1, name: "", resolved: true, words: w([1., 1., 1., 0.]) },
            InputRow { renderer: Some(0), semantic: 14, name: "", resolved: true, words: w([0., 0., 0., 1.]) },
        ];
        let (sample, _) = convert_rows(&c, &rows).unwrap();
        assert_eq!(sample[304..308], 1u32.to_le_bytes());
        let got: [f32; 4] = std::array::from_fn(|k| f32::from_le_bytes(sample[112 + k * 4..116 + k * 4].try_into().unwrap()));
        assert_eq!(got, tint, "water_tint must land at sample[112..128] (raw[64..80] Color.Color)");
        let wrong_slot: [f32; 4] = std::array::from_fn(|k| f32::from_le_bytes(sample[64 + k * 4..68 + k * 4].try_into().unwrap()));
        assert_eq!(wrong_slot, [0.0; 4], "must not overwrite unused sample[64..80]");
    }

    #[test]
    fn health_vs_mana_shrine_particles_respect_sem2_enabled() {
        // Synthetic semantic-2 gate check.
        let c = ConversionConfig {
            layer: 0, renderer: 0, particle: 0, atlas: None, mode: 0,
            size2d: false, screen_size2d: false, screen_aligned: false, plane5: false,
            mesh: true, displacement: false, axis_camera: false, default_billboard: false,
            default_mesh: false, water_tint: Some([0.05, 0.1, 0.8, 0.9]),
        };
        let w = |v: [f32; 4]| v.map(f32::to_bits);
        let disabled_rows = [
            InputRow { renderer: Some(0), semantic: 0, name: "", resolved: true, words: w([0., 1., 0., 0.]) },
            InputRow { renderer: Some(0), semantic: 1, name: "", resolved: true, words: w([1., 1., 1., 0.]) },
            InputRow { renderer: Some(0), semantic: 2, name: "", resolved: true, words: [0, 0, 0, 0] },
            InputRow { renderer: Some(0), semantic: 14, name: "", resolved: true, words: w([0., 0., 0., 1.]) },
        ];
        let (off_sample, _) = convert_rows(&c, &disabled_rows).unwrap();
        assert_eq!(off_sample[304..308], 0u32.to_le_bytes(), "semantic 2 == 0 must disable particle");
        let enabled_rows = [
            InputRow { renderer: Some(0), semantic: 0, name: "", resolved: true, words: w([0., 1., 0., 0.]) },
            InputRow { renderer: Some(0), semantic: 1, name: "", resolved: true, words: w([1., 1., 1., 0.]) },
            InputRow { renderer: Some(0), semantic: 2, name: "", resolved: true, words: [u32::MAX, 0, 0, 0] },
            InputRow { renderer: Some(0), semantic: 14, name: "", resolved: true, words: w([0., 0., 0., 1.]) },
        ];
        let (on_sample, _) = convert_rows(&c, &enabled_rows).unwrap();
        assert_eq!(on_sample[304..308], 1u32.to_le_bytes(), "semantic 2 != 0 must enable particle");

        // Real CASC verification across Cave & Sewer Health/Mana shrines.
        let game = d2r_assets::gamefiles::require();
        for (rel, expect_health) in [
            ("data/hd/vfx/particles/objects/shrines_healthmana/health_shrine_caves_act_1/vfx_health_shrine_caves_act_1.particles", true),
            ("data/hd/vfx/particles/objects/shrines_healthmana/mana_shrine_caves_act_1/vfx_mana_shrine_caves_act_1.particles", false),
            ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health_sewer/vfx_shrine_health_sewer.particles", true),
            ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana_sewer/vfx_shrine_mana_sewer.particles", false),
        ] {
            let bytes = game.read(rel).unwrap_or_else(|e| panic!("{rel}: {}", e.0));
            let prog = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap());
            let mut inst = d2r_particles::pvm::EffectInstance::new(
                prog.clone(),
                d2r_particles::pvm::InstanceConfig {
                    object_state: Some(0),
                    allow_reference_stubs: true,
                    ..Default::default()
                },
            ).unwrap();
            for _ in 0..30 {
                inst.tick_frame(1.0 / 60.0).unwrap();
            }
            let plans = d2r_particles::pvm::capture::plan(&prog).unwrap();
            let model = prog.model();
            let mut health_live = 0usize;
            let mut mana_live = 0usize;
            for (li, layer) in prog.layers.iter().enumerate() {
                let pool = &inst.pools[li];
                let ec = pool.ext_count;
                let live: Vec<usize> = pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).map(|(i, _)| i).collect();
                let Some(cache) = model.objects.iter().find(|o| o.uid_is(&layer.source_uid)) else { continue };
                for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                    let Some(rr) = model.object(rid) else { continue };
                    let mut mesh = String::new();
                    for u in rr.links("Properties") {
                        if let Some(pr) = model.object(u) {
                            if pr.string("PropertyName") == "General.Mesh" {
                                mesh = pr.string("PropertyValueStr").to_string();
                            }
                        }
                    }
                    if !mesh.contains("vfx_shrine_") { continue; }
                    for &pi in &live {
                        let particle = &pool.particles[pi];
                        let ext = &pool.ext[pi * ec..(pi + 1) * ec];
                        let rows: Vec<InputRow> = plans[li].inputs.iter().filter(|inp| inp.renderer == ri).map(|inp| {
                            let words = crate::map_particles::live_skull::input_words(inp, ext, particle.source_identity);
                            InputRow {
                                renderer: Some(ri as u64),
                                semantic: inp.semantic as u64,
                                name: &inp.name,
                                resolved: words.is_some(),
                                words: words.unwrap_or([0; 4]),
                            }
                        }).collect();
                        let cc = ConversionConfig { layer: li, renderer: ri as u64, particle: pi, mesh: true, ..c.clone() };
                        let (smp, _) = convert_rows(&cc, &rows).unwrap();
                        let on = smp[304..308] != [0; 4];
                        if on && mesh.contains("health_water") { health_live += 1; }
                        if on && mesh.contains("mana_water") { mana_live += 1; }
                    }
                }
            }
            if expect_health {
                assert!(health_live > 0 && mana_live == 0, "{rel}: expected ONLY health water live, got health={health_live} mana={mana_live}");
            } else {
                assert!(mana_live > 0 && health_live == 0, "{rel}: expected ONLY mana water live, got health={health_live} mana={mana_live}");
            }
        }
    }
}
