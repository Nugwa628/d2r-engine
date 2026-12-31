//! Duriel death gush, L2/R0. One packet contains the live quads of one socket use.
use super::{M4, axial, bad, cross, flare, inverse, mat, norm, put, scale};
use crate::{Result, need};
use bytemuck::{Pod, Zeroable};

mod gpu;
pub mod ribbon;
mod source;
pub use gpu::{LiquidDraw, LiquidDrawCounts, LiquidFrameBindings, LiquidPipeline};
pub use gpu::{LiquidTextureCache, MapLit};
pub use source::{FEATURES, LightAbi, LiquidMaterial, LiquidSources, PROGRAM, PS_PATH, RIBBON_FAMILY, VS_PATH};

// Host allocation unit. The original VS addresses quads by SV_VertexID / 4.
// A larger use may submit successive chunks with local vertex IDs starting at zero.
pub const MAX_QUADS: usize = 64;
pub const STREAM_BYTES: usize = MAX_QUADS * 72;
/// liquid: the UV_DISTORTION request adds a float4 and a float per quad after the eleven Duriel fields.
pub const STREAM_BYTES_UV: usize = MAX_QUADS * 92;
/// UV distortion plus a float2 alpha cursor and a float4 dissolve UV transform.
const STREAM_BYTES_DISSOLVE: usize = MAX_QUADS * 116;
/// The liquid ribbon requests append AlphaRemap.AlphaCursor (float2) and
/// AlphaRemap.DissolveUVScaleAndOffset (float4) after the UV_DISTORTION fields, then
/// LiquidColorMap.ColorMapUVScaleAndOffset (float4): 132 bytes per node at the largest request.
pub const STREAM_BYTES_MAX: usize = MAX_QUADS * 132;
pub const MATERIAL_BYTES: usize = 296;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidBillboardParticle {
    pub position: [f32; 3],
    /// Scalar half width, also the half height for screen-aligned quads.
    pub size: f32,
    /// Orientation column. Screen distortion quads bind scalar Rotation in
    /// lane 0 instead of Axis0. The remaining lanes are unused in that mode.
    pub axis0: [f32; 3],
    pub roughness: f32,
    pub normal_intensity: f32,
    pub speckle_intensity: f32,
    pub cubemap_intensity: f32,
    pub alpha_threshold: f32,
    pub liquid_hardness: f32,
    pub edge_control: f32,
    pub edge_hardness: f32,
    pub base_uv_scale_and_offset: [f32; 4],
    pub edge_color: [f32; 3],
    pub center_color: [f32; 3],
    /// liquid: UVDistortion.MaskDistortUVScaleAndOffset (4) and UVDistortion.MaskDistortIntensity (1); read only by
    /// the UV_DISTORTION request (zero otherwise).
    pub mask_distort: [f32; 5],
    /// Mode 5 only: the plane inputs.
    pub plane5: Option<Plane5Liquid>,
}

/// Mode 5 (plane aligned) inputs of one liquid particle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane5Liquid {
    pub axis1: [f32; 3],
    /// Radians.
    pub rotation: f32,
    /// Size2D, or the scalar Size twice without EnableSize2D.
    pub half_extents: [f32; 2],
    pub dissolve: Option<Dissolve>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dissolve {
    pub cursor: [f32; 2],
    pub uv: [f32; 4],
}

/// Mode 5 corner rows (right, up) scaled by the half extents: the generic billboard kernel's plane basis
/// (cross(Axis0, Axis1) normalized, cross(Axis1, right), with the zero-width fallback), turned by the rotation.
/// The up row keeps Axis1's length.
pub fn plane5_rows(axis0: [f32; 3], p: &Plane5Liquid) -> Result<([f32; 3], [f32; 3])> {
    let (rr, up) = match flare::zero_axis(axis0, p.axis1) {
        Some(b) => b,
        None => {
            let rr = norm(cross(axis0, p.axis1)).map_err(|_| bad("liquid mode 5 axes span no plane"))?;
            (rr, cross(p.axis1, rr))
        }
    };
    let c = (p.rotation as f64).cos();
    let s = (p.rotation as f64).sin();
    let right: [f32; 3] = std::array::from_fn(|i| (rr[i] as f64 * c - up[i] as f64 * s) as f32);
    let up: [f32; 3] = std::array::from_fn(|i| (up[i] as f64 * c + rr[i] as f64 * s) as f32);
    Ok((right.map(|v| v * p.half_extents[0]), up.map(|v| v * p.half_extents[1])))
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct LiquidVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 4],
    pub uv: [f32; 2],
}
const _: () = assert!(size_of::<LiquidVertex>() == 48);

pub struct LiquidPacket {
    pub vertices: Vec<LiquidVertex>,
    /// Eleven SoA fields in shader request order. Fixed pitch permits sharing one translation.
    pub stream: Box<[u8; STREAM_BYTES_MAX]>,
    /// The vertices of a liquid ribbon packet (empty for a billboard packet, which uses `vertices`).
    pub ribbon: Vec<ribbon::RibbonVertex>,
    pub material: [u32; MATERIAL_BYTES / 4],
    pub vertex_camera: [u8; 512],
}

/// Mode 0 has Rotation in place of the axial input. The color map has
/// its own UV transform, independent of LiquidBaseUVScaleAndOffset.
#[derive(Clone, Copy, Debug)]
pub struct ScreenColorRow {
    pub fields: LiquidBillboardParticle,
    pub rotation: f32,
    pub color_uv: [f32; 4],
}

impl LiquidPacket {
    pub fn screen_color(rows: &[ScreenColorRow], world: &M4, view: &M4, projection: &M4,
        material: &LiquidMaterial) -> Result<Option<Self>>
    {
        need(material.mode() == 0 && !material.2, "expected screen color liquid material")?;
        Self::screen(rows.iter().map(|r| (&r.fields, r.rotation, Some(r.color_uv))), world, view, projection, material)
    }

    fn screen<'a>(
        rows: impl ExactSizeIterator<Item = (&'a LiquidBillboardParticle, f32, Option<[f32; 4]>)>,
        world: &M4, view: &M4, projection: &M4, material: &LiquidMaterial,
    ) -> Result<Option<Self>> {
        use d2r_particles::normal_bend::{CORNERS, billboard};
        if rows.len() == 0 { return Ok(None); }
        need(rows.len() <= MAX_QUADS, "screen liquid quad limit")?;
        let (vertex_camera, _) = vertex_camera(world, view, projection)?;
        let inv = inverse(&mat(world, view))?;
        let a = norm([inv[0], inv[1], inv[2]])?;
        let b = norm([inv[4], inv[5], inv[6]])?;
        let c = norm(cross(a, b))?;
        let mut packet = Self {
            vertices: Vec::with_capacity(rows.len() * 4),
            stream: Box::new([0; STREAM_BYTES_MAX]),
            ribbon: Vec::new(),
            material: material.0,
            vertex_camera,
        };
        packet.material[30] = 0;
        packet.material[31] = rows.len() as u32;
        packet.material[32] = rows.len() as u32;
        for (i, (p, rotation, color_uv)) in rows.enumerate() {
            // Same inverse-view rows, scalar half-extent and rotation as
            // export_frame. This request has NormalBend disabled.
            let (sin, cos) = (rotation as f64).sin_cos();
            let (s, t) = (sin as f32, cos as f32);
            let right: [f32; 3] = std::array::from_fn(|j| (a[j] as f64 * t as f64 + b[j] as f64 * s as f64) as f32);
            let up: [f32; 3] = std::array::from_fn(|j| (b[j] as f64 * t as f64 - a[j] as f64 * s as f64) as f32);
            for ((x, y), corner) in CORNERS.into_iter().zip(billboard(a, b, c, 0., rotation, 1.)) {
                packet.vertices.push(LiquidVertex {
                    position: std::array::from_fn(|j| p.position[j] + p.size * (x * right[j] + y * up[j])),
                    normal: corner.normal,
                    tangent: corner.tangent,
                    uv: [(x + 1.) * 0.5, (1. - y) * 0.5],
                });
            }
            // Screen quads reuse the ribbon writer's VS offsets. Distortion
            // uses words 41/57, while a color map uses word 51.
            let extra = ribbon::NodeFields {
                uv: material.2,
                color_map: color_uv.is_some(),
                color_map_uv: color_uv.unwrap_or_default(),
                ..Default::default()
            };
            put_entry(&mut packet.material, &mut packet.stream[..], i, p, Some(&extra));
        }
        Ok(Some(packet))
    }
}

/// The current viewer matrices follow the row-vector map particle convention.
/// `world` locates the VM's particle coordinates (one birth-relative translation).
/// An empty row slice produces no packet and no draw.
impl LiquidPacket {
    pub fn build(
        rows: &[LiquidBillboardParticle],
        world: &M4,
        view: &M4,
        projection: &M4,
        material: &LiquidMaterial,
    ) -> Result<Option<Self>> {
        if material.mode() == 0 && material.2 {
            return Self::screen(rows.iter().map(|p| (p, p.axis0[0], None)), world, view, projection, material);
        }
        Self::pack_mode(rows, world, view, projection, material.0, material.1, material.2)
    }

    #[cfg(test)]
    fn pack(
        rows: &[LiquidBillboardParticle],
        world: &M4,
        view: &M4,
        projection: &M4,
        material: [u32; MATERIAL_BYTES / 4],
    ) -> Result<Option<Self>> {
        Self::pack_mode(rows, world, view, projection, material, 2, false)
    }

    /// liquid: the quads of authored billboarding `mode` (2 Duriel, 3 the monster sprays, 5 plane aligned).
    fn pack_mode(
        rows: &[LiquidBillboardParticle],
        world: &M4,
        view: &M4,
        projection: &M4,
        material: [u32; MATERIAL_BYTES / 4],
        mode: u32,
        uv: bool,
    ) -> Result<Option<Self>> {
        if rows.is_empty() {
            return Ok(None);
        }
        need(
            rows.len() <= MAX_QUADS,
            "liquid packet exceeds the host quad allocation",
        )?;
        let mv = mat(world, view);
        let inv = inverse(&mv)?;
        let eye = [inv[12], inv[13], inv[14]];
        let flip = scale([1., 1., -1.]);
        let mut vertex_camera = [0; 512];
        put(&mut vertex_camera, 80, &mat(&mv, &flip));
        put(&mut vertex_camera, 208, &mat(&flip, projection));
        let mut packet = Self {
            vertices: Vec::with_capacity(rows.len() * 4),
            stream: Box::new([0; STREAM_BYTES_MAX]),
            ribbon: Vec::new(),
            material,
            vertex_camera,
        };
        packet.material[31] = rows.len() as u32;
        packet.material[32] = rows.len() as u32;
        for (i, p) in rows.iter().enumerate() {
            if mode == 5 {
                // Mode 5: corners P +- right +- up; the vertex normal is the raw Axis1 and the tangent the turned
                // unit right row, as the plane billboard vertex writer stores them.
                let plane = p.plane5.ok_or_else(|| bad("liquid mode 5 particle without plane inputs"))?;
                let (right, up) = plane5_rows(p.axis0, &plane)?;
                let side = norm(right)?;
                for (x, y) in d2r_particles::normal_bend::CORNERS {
                    packet.vertices.push(LiquidVertex {
                        position: std::array::from_fn(|k| p.position[k] + x * right[k] + y * up[k]),
                        normal: plane.axis1,
                        tangent: [side[0], side[1], side[2], 1.],
                        uv: [(x + 1.) * 0.5, (1. - y) * 0.5],
                    });
                }
            } else {
                // Compute the unsigned unit tangent separately so zero and negative authored
                // widths preserve both the original field and its original vertex basis.
                let (side, up) = axial(mode, p.position, p.axis0, 0.5, eye)?;
                let normal = norm(std::array::from_fn(|k| eye[k] - p.position[k]))?;
                let tangent = [side[0], side[1], side[2], 1.];
                // liquid: mode 3 (native billboarder, emulated): the up row depends on the particle size, so the
                // corners come from the full rows of this particle's own Size. The normal (unit particle-to-eye) and
                // tangent (unit side row) follow the mode-2 writer: the mode-3 normal/tangent writer is not traced
                // (UNRESOLVED, HYPOTHESIS).
                let rows3 = if mode == 3 { Some(axial(3, p.position, p.axis0, p.size, eye)?) } else { None };
                for (x, y) in d2r_particles::normal_bend::CORNERS {
                    packet.vertices.push(LiquidVertex {
                        position: match rows3 {
                            Some((w, h)) => std::array::from_fn(|k| p.position[k] + x * 0.5 * w[k] + y * 0.5 * h[k]),
                            None => std::array::from_fn(|k| p.position[k] + x * p.size * side[k] + y * 0.5 * up[k]),
                        },
                        normal,
                        tangent,
                        uv: [(x + 1.) * 0.5, (1. - y) * 0.5],
                    });
                }
            }
            // VS key 5 has the same raw t4 layout as the shared liquid writer. Word 30
            // stays zero for billboard addressing. Only the dissolve request uses 58/59.
            let mut extra = ribbon::NodeFields {
                uv,
                ..Default::default()
            };
            if material[24] != 0 {
                need(uv && mode == 5, "liquid dissolve requires a UV plane")?;
                let d = p
                    .plane5
                    .and_then(|plane| plane.dissolve)
                    .ok_or_else(|| bad("liquid dissolve plane without alpha inputs"))?;
                extra.alpha_remap = true;
                extra.alpha_cursor = d.cursor;
                extra.dissolve_uv = d.uv;
            }
            put_entry(&mut packet.material, &mut packet.stream[..], i, p, uv.then_some(&extra));
        }
        Ok(Some(packet))
    }
}

/// The vertex-camera tail (b3) of a packet: the model-view (z flipped) and the projection rows, and
/// the eye in the particle space.
pub(crate) fn vertex_camera(world: &M4, view: &M4, projection: &M4) -> Result<([u8; 512], [f32; 3])> {
    let mv = mat(world, view);
    let inv = inverse(&mv)?;
    let flip = scale([1., 1., -1.]);
    let mut vertex_camera = [0; 512];
    put(&mut vertex_camera, 80, &mat(&mv, &flip));
    put(&mut vertex_camera, 208, &mat(&flip, projection));
    Ok((vertex_camera, [inv[12], inv[13], inv[14]]))
}

/// The stream fields of entry `i` (a billboard quad or a ribbon node) and their material words, in
/// the request order of the original stream descriptor: the eleven base fields (words 42..53), the UV_DISTORTION pair
/// (words 41, 57), the ALPHA_REMAP pair (words 58, 59) and the LIQUID_COLOR_MAP field (word 51). Float4 words count
/// 16-byte elements, the others bytes (the original VS address arithmetic).
pub(crate) fn put_entry(material: &mut [u32; MATERIAL_BYTES / 4], stream: &mut [u8], i: usize, p: &LiquidBillboardParticle, extra: Option<&ribbon::NodeFields>) {
    let scalars = [
        p.roughness,
        p.normal_intensity,
        p.speckle_intensity,
        p.cubemap_intensity,
        p.alpha_threshold,
        p.liquid_hardness,
        p.edge_control,
        p.edge_hardness,
    ];
    for (j, value) in scalars.iter().enumerate() {
        let offset = j * 4 * MAX_QUADS;
        material[42 + j] = offset as u32;
        put(stream, offset + i * 4, std::slice::from_ref(value));
    }
    for (word, base, unit, values) in [
        (50, 32 * MAX_QUADS, 16, p.base_uv_scale_and_offset.as_slice()),
        (52, 48 * MAX_QUADS, 1, p.edge_color.as_slice()),
        (53, 60 * MAX_QUADS, 1, p.center_color.as_slice()),
    ] {
        material[word] = (base / unit) as u32;
        put(stream, base + i * size_of_val(values), values);
    }
    let Some(x) = extra else { return };
    let fields: [(bool, usize, usize, usize, &[f32]); 5] = [
        (x.uv, 41, 72 * MAX_QUADS, 16, &p.mask_distort[..4]),
        (x.uv, 57, 88 * MAX_QUADS, 1, &p.mask_distort[4..]),
        (x.alpha_remap, 58, 92 * MAX_QUADS, 1, &x.alpha_cursor),
        (x.alpha_remap, 59, 100 * MAX_QUADS, 16, &x.dissolve_uv),
        (x.color_map, 51, 116 * MAX_QUADS, 16, &x.color_map_uv),
    ];
    for (on, word, base, unit, values) in fields {
        if on {
            material[word] = (base / unit) as u32;
            put(stream, base + i * size_of_val(values), values);
        }
    }
}

#[cfg(test)]
#[test]
fn screen_liquid_color_stream() {
    use crate::map_particles::{floats, ident};
    let fields = LiquidBillboardParticle {
        position: [1., 2., 3.], size: 2., axis0: [0.; 3], roughness: 0.1, normal_intensity: 1.,
        speckle_intensity: 0., cubemap_intensity: 0., alpha_threshold: 0., liquid_hardness: 0.,
        edge_control: 0., edge_hardness: 0., base_uv_scale_and_offset: [1., 1., 0., 0.],
        edge_color: [1.; 3], center_color: [1.; 3], mask_distort: [0.; 5], plane5: None,
    };
    let rows: Vec<_> = (0..=MAX_QUADS).map(|i| ScreenColorRow {
        fields, rotation: if i == 0 { 0. } else { std::f32::consts::FRAC_PI_2 },
        color_uv: [1., 2., i as f32, 4.],
    }).collect();
    let pack = |n, mode| LiquidPacket::screen_color(&rows[..n], &ident(), &ident(), &ident(),
        &LiquidMaterial([0; MATERIAL_BYTES / 4], mode, false));
    assert!(pack(0, 0).unwrap().is_none());
    assert!(pack(MAX_QUADS + 1, 0).is_err());
    assert!(pack(1, 3).is_err());
    let packet = pack(MAX_QUADS, 0).unwrap().unwrap();
    assert_eq!(packet.vertices.len(), MAX_QUADS * 4);
    assert_eq!(&packet.material[30..33], &[0, MAX_QUADS as u32, MAX_QUADS as u32]);
    assert_eq!(packet.vertices[0].position, [-1., 0., 3.]);
    assert_eq!(packet.vertices[0].normal, [0., 0., 1.]);
    assert_eq!(packet.vertices[0].tangent, [1., 0., 0., 1.]);
    assert_eq!(packet.vertices[0].uv, [0., 1.]);
    assert!((packet.vertices[4].position[0] - 3.).abs() < 1e-5);
    assert!(packet.vertices[4].position[1].abs() < 1e-5);
    assert!((packet.vertices[4].tangent[1] - 1.).abs() < 1e-5);
    for (i, row) in rows[..MAX_QUADS].iter().enumerate() {
        let field = |word: usize| floats::<4>(&packet.stream[..], (packet.material[word] as usize + i) * 16).unwrap();
        assert_eq!(field(50), row.fields.base_uv_scale_and_offset);
        assert_eq!(field(51), row.color_uv);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod census;
