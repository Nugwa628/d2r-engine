//! enchant: Enchant (52) spiral as in the corrected Enchant captures (user bug zip -19, 2026-11-20: "the
//! spirals were way too big ... we had it correct before").
//!
//! Cause (SOURCE, code read): the Trail layer of `vfx_enchant.particles` stores its spawn position P in init
//! (`xform_l2w_f_masked(0, 17)` with the spawn payload) and adds `xform_l2w_f_masked(0, 17)` again in every evolve.
//! The viewer VM took the saved spawn payload path in evolve too, so the drawn position was 2P: spiral radius 10 -> 6
//! instead of 5 -> 3, height 1.5 + 16 h(q) instead of .75 + 8 h(q) (the Continuation state of the wiki page).
//!
//! PORT: the Enchant occupied-update gate (wiki Skills/Sorceress/052-Enchant.md Continuation; the gate of the probe that captured enchant/121 and the moving
//! Walk/Cast162 and Run/Cast previews, `D2R_ENCHANT_OCCUPIED_CONTEXT=1` in their capture commands; human
//! approval of Walk/Cast162 "Looks fabulous" covers the body animation clip that shows this effect). Outside the
//! init scope a point masked transform with mask 17 uses the emitter transform instead of the spawn payload
//! (`EffectInstance::set_update_context(UpdateContext::Update)`, the neutral d2r-particles field shared with
//! sorclight's ShockhitSm native19 switch; on this program the one predicate `!inInitScope` gives the same
//! output as the probe's narrower `isPoint && mask == 17 && !inInitScope`, because vfx_enchant calls the masked
//! transform outside init only as point mask 17). Scope: this program only (root 15:34). Native newborn-update
//! scheduling and payload lifetime stay HYPOTHESIS as on the wiki; the moving-owner composition (owner now +
//! stored P) is the one of the 163 capture (PORT of that fixture, native UNRESOLVED).
//!
//! `D2R_ENCHANT=0` restores the former path.
use d2r_particles::pvm::{EffectInstance, UpdateContext};

/// The Enchant state cast overlay program (states.txt enchant castoverlay -> data/hd/overlays/sorceress/enchant.json).
pub const PROGRAM: &str = "data/hd/vfx/particles/overlays/sorceress/enchant/vfx_enchant.particles";
pub const ENV: &str = "D2R_ENCHANT";

/// ON unless `D2R_ENCHANT=0`.
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// The programs that run with the Enchant occupied-update gate.
pub fn gated(program: &str) -> bool {
    program.replace('\\', "/").eq_ignore_ascii_case(PROGRAM)
}

/// The gate on the Enchant program. Returns the
/// policy line when it applies.
pub fn host(program: &str, inst: &mut EffectInstance) -> Option<String> {
    if !gated(program) {
        return None;
    }
    let on = on();
    if on {
        inst.set_update_context(UpdateContext::Update);
    }
    Some(if on {
        "PORT enchant: Enchant occupied-update context (Trail evolve without the spawn payload, wiki Continuation); D2R_ENCHANT=0 restores the doubled origin".to_string()
    } else {
        "enchant OFF (D2R_ENCHANT=0): Trail evolve adds the spawn payload again (doubled origin, Continuation state)".to_string()
    })
}

// ---- ribbon UV orientation (root 18:53 follow-up: "ours are narrow striped bands").
//
// CPU comparison (the reference uses the original mode-0 ribbon vertices and
// CustomU UVs of the accepted Enchant render, produced by the original kernels on the ids-on capture records):
// - half width: original = semantic-1 width of each endpoint, the same as `ribbon_segments` (2 x width): equal.
//   No 0.6 actor or HD factor in either path.
// - FIRST DIFFERING FIELD: the vertex UV. Original Trail corners (0, 1 - U), (1, 1 - U) at each node (across in x,
//   along in y, U = CustomTextureU.TextureU); the viewer's segment quad (prepared `mesh::quad`, uv = (x + 0.5,
//   0.5 - y)) puts U along x and the across value in y. The flame texture is turned 90 degrees and the
//   Blend.BaseUVScaleAndOffset scale 0.2 lands on the along axis instead of the across axis: the striped bands.
// - smaller: the viewer quad takes the older endpoint's width, up and colour for the whole segment; the original
//   uses each node's own (half width median ratio 1.015, alpha median ratio 1.000, up median 3.9 degrees). Not
//   changed here (one sample per quad; UNRESOLVED per-node draw).
//
// SOURCE: the original float2 CustomU kernel (96 controls,
// artifacts/nova-worker/reinvestigation/resume3/class1-output01/float2-custom-u-original-output-proof.json) writes
// per segment, for the source U of its two nodes and orientation flags (a, b, c):
//   c = 0: (a ? 1 - U : U, b ? 1 - s : s)      c = 1: (a ? 1 - s : s, b ? U : 1 - U)
// with s = 0 / 1 the two sides of a node. Flags (SOURCE, property-defaults contract):
// ((E && FlipU) ^ legacyFlipUVs, (E && FlipV) ^ legacyFlipUVs, E && RotateTexture), E = TextureUVs.
// legacyFlipUVs = 0 as in the accepted packets' fixture (its native producer UNRESOLVED). vfx_enchant Trail: (0, 0, 1),
// the packet's `kernelFlags`. The side s = 0 lies on the viewer's +up side in all 2225 compared Enchant segments.

/// `D2R_RIBBON_UV=0`: former ribbon UVs (flags ignored); `enchant`: only the Enchant program; default: every
/// ribbon renderer whose source flags are not (0, 0, 0).
pub const RIBBON_ENV: &str = "D2R_RIBBON_UV";

/// 0 off, 1 Enchant only, 2 every program.
fn ribbon_scope() -> u8 {
    static S: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *S.get_or_init(|| match std::env::var(RIBBON_ENV).map(|v| v.trim().to_ascii_lowercase()) {
        Ok(v) if v == "0" || v == "off" => 0,
        Ok(v) if v == "enchant" => 1,
        _ => 2,
    })
}

/// Orientation flags (FlipU, FlipV, Rotate) of the original CustomU ribbon kernel from the renderer properties
/// (`native_particles::renderer_properties`: first numeric word, 0 when the property has no value).
pub fn ribbon_flags(props: &std::collections::BTreeMap<String, u32>) -> [bool; 3] {
    let on = |k: &str| props.get(k).copied().unwrap_or(0) != 0;
    let e = on("TextureUVs");
    let legacy = false; // legacyFlipUVs: fixture 0 of the accepted packets (UNRESOLVED producer)
    [(e && on("TextureUVs.FlipU")) ^ legacy, (e && on("TextureUVs.FlipV")) ^ legacy, e && on("TextureUVs.RotateTexture")]
}

/// Per record, the kernel flags of a ribbon record when they are not
/// (0, 0, 0) and the switch admits the program; `None` keeps `live_particles::convert_ribbon` unchanged.
pub fn ribbon_uv_flags(program: &d2r_particles::pvm::EffectProgram, key: &str, configs: &[super::live_particles::ConversionConfig], ribbons: &[Option<u32>]) -> Vec<Option<[bool; 3]>> {
    let scope = ribbon_scope();
    configs
        .iter()
        .zip(ribbons)
        .map(|(c, mode)| {
            if mode.is_none() || scope == 0 || (scope == 1 && !gated(key)) {
                return None;
            }
            let props = super::native_particles::renderer_properties(program, c.layer, c.renderer).ok()?;
            let f = ribbon_flags(&props);
            f.iter().any(|&x| x).then_some(f)
        })
        .collect()
}

/// The kernel's (u, v) at corner `(x, y)` of a ribbon segment quad in the viewer frame of `ribbon_segments`
/// (x along a -> b, y along up, both in [-0.5, 0.5]), from the endpoint values `ua` (a, older) and `ub` (b, newer).
pub fn kernel_uv(flags: [bool; 3], ua: f64, ub: f64, x: f64, y: f64) -> (f64, f64) {
    let [a, b, c] = flags;
    let u = if x < 0.0 { ua } else { ub };
    let s = if y > 0.0 { 0.0 } else { 1.0 };
    if c {
        (if a { 1.0 - s } else { s }, if b { u } else { 1.0 - u })
    } else {
        (if a { 1.0 - u } else { u }, if b { 1.0 - s } else { s })
    }
}

/// The segment transform and UV scale/offset fields that make the viewer quad (uv = (x + 0.5, 0.5 - y), affine
/// `uv * scale + offset` per field) reproduce `kernel_uv` at its four corners. `t` = `RibbonSeg::transform`
/// (pos, 0, size (length, 2 width, 1, 0), quat xyzw); `fields` = (sx, sy, ox, oy) of each remapped field. Rotate:
/// the quad frame turns by -90 degrees about its normal (local x -> -up, local y -> a -> b), size (2 width, length):
/// the same four world corners, normal unchanged.
pub fn orient(flags: [bool; 3], ua: f64, ub: f64, t: &mut [f64; 12], fields: &mut [[f64; 4]]) {
    let [a, b, c] = flags;
    if c {
        let (qx, qy, qz, qw) = (t[8], t[9], t[10], t[11]);
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let (pz, pw) = (-h, h);
        t[8] = qx * pw + qy * pz;
        t[9] = -qx * pz + qy * pw;
        t[10] = qw * pz + qz * pw;
        t[11] = qw * pw - qz * pz;
        t.swap(4, 5);
        // along on local y (+0.5 at b: uv.y 0 at b, 1 at a)
        let (ta, tb) = if b { (ua, ub) } else { (1.0 - ua, 1.0 - ub) };
        for f in fields.iter_mut() {
            let [sx, sy, ox, oy] = *f;
            let (sx2, ox2) = if a { (-sx, ox + sx) } else { (sx, ox) };
            *f = [sx2, sy * (ta - tb), ox2, oy + sy * tb];
        }
    } else {
        let (ta, tb) = if a { (1.0 - ua, 1.0 - ub) } else { (ua, ub) };
        for f in fields.iter_mut() {
            let [sx, sy, ox, oy] = *f;
            let (sy2, oy2) = if b { (-sy, oy + sy) } else { (sy, oy) };
            *f = [sx * (tb - ta), sy2, ox + sx * ta, oy2];
        }
    }
}

/// `live_particles::convert_ribbon`, then for kernel
/// flags other than (0, 0, 0) and a segment with CustomTextureU the oriented transform and UV fields (the same
/// four fields at raw 80, 96, 112, 128 that convert_ribbon remaps). `flags == None` = convert_ribbon.
pub fn convert_ribbon(c: &super::live_particles::ConversionConfig, rows: &[super::live_particles::InputRow], seg: Option<&super::live_particles::RibbonSeg>, flags: Option<[bool; 3]>) -> crate::Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    let (Some(flags), Some(s), Some((ua, ub))) = (flags, seg, seg.and_then(|s| s.uv)) else {
        return super::live_particles::convert_ribbon(c, rows, seg);
    };
    let plain = super::live_particles::RibbonSeg { uv: None, ..s.clone() };
    let (mut sample, side) = super::live_particles::convert_ribbon(c, rows, Some(&plain))?;
    if sample.len() < 48 + 144 || sample[304..308] == [0; 4] {
        return Ok((sample, side));
    }
    let rd = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as f64;
    let mut fields: Vec<[f64; 4]> = [80usize, 96, 112, 128].iter().map(|off| std::array::from_fn(|k| rd(&sample, 48 + off + k * 4))).collect();
    let mut t = s.transform;
    orient(flags, ua, ub, &mut t, &mut fields);
    for (k, v) in t.iter().enumerate() {
        sample[k * 4..k * 4 + 4].copy_from_slice(&(*v as f32).to_le_bytes());
    }
    for (off, f) in [80usize, 96, 112, 128].iter().zip(&fields) {
        for (k, v) in f.iter().enumerate() {
            let at = 48 + off + k * 4;
            sample[at..at + 4].copy_from_slice(&(*v as f32).to_le_bytes());
        }
    }
    Ok((sample, side))
}

// ------------------------------------------------------------------------------------------------------------
// nodes: the original ribbon draw (user 2026-11-20 20:12 on the zip -20 candidate: "visible cracks in the
// fire spirals and also doesn't look like real flames like in the accepted enchant from earlier").
//
// The accepted Enchant frames (enchant / Run/Cast) draw the Trail with the ORIGINAL RIBBON PAIR
// (vs/ps_popcorn_uber_billboard, ribbon branch of the VS: material word 30 = 1, word 31 = point count) on a
// continuous per-node strip, the per-node material fields read from a SoA stream and interpolated along each
// segment (tools/synchronous_source_ribbon_package.py + native ice_blast_source_ribbon.h). The viewer drew one
// independent mesh-family quad per point pair with the older endpoint's width, side vector and fields, and with
// TextureU baked into four of the seven UV scale/offset fields only.
//
// PORT (STATIC: enchant packets/trail.d12, the original mode-0 position kernel output, 2225 segments):
// * neighbouring segments share their node vertices exactly (2010 joins, gap 0.0);
// * node side vector = normalize(cross(newer neighbour - older neighbour, node - eye)), a chain end takes the node
//   itself for the missing neighbour (max 5.1e-7 against the packet); half width = the node's own Size;
// * vertex order per segment: newer node side 0, newer node side 1, older node side 0, older node side 1 (side 0 at
//   +side vector), triangles (0, 1, 2) (2, 1, 3); vertex UV = the CustomU kernel (`kernel_uv`);
// * per-point SoA stream: field `off` (size s) of point i at `off * n + i * s` (the 18 fields of `SOA`).
// One draw per segment with n = 2 points: the 512-byte draw stream holds exactly two points, the VS point index
// min((vertex + 2) >> 2, n - 1) gives the newer node for vertices 0, 1 and the older node for 2, 3.
// Billboarding mode 1: side = normalize(cross(node axis, newer neighbour - older neighbour)). STATIC: the accepted
// cold cast packets (original mode-1 kernel output on fx_ice_cast_1 layer 10, fx_ice_cast_2 layer 4, fx_ice_cast_3
// layer 5; `cold_cast_nodes_equal_the_original_packets`: 6338 segments, position max 3.3e-7, UV exact, joins
// gap 0.0). Mode 2 (the node's axis): the documented source rule of `ribbon_segments`, HYPOTHESIS (no original
// packet of that mode compared). Ribbons without CustomTextureU keep U 0 at the older and 1 at the newer node
// (the former viewer rule; original kernel of that case UNRESOLVED).
//
// deform (user 2026-11-20 22:38 on zip -20: the cold casts "all have those gaps that enchant spirals also had").
// A CorrectDeformation ribbon (fx_ice_cast_2: Frost Nova, Shiver Armor, Glacial Spike) selects the original pair
// with UV_MODE 1 (accepted packager: tools/synchronous_source_ribbon_package.py `features['UV_MODE']='1'`,
// packet D2RBN002 of tools/synchronous_shiver_deformation.py). STATIC (the pair's VS): the corner comes from
// vertex id & 3 = (0,0) (0,1) (1,0) (1,1), ATTR5 = the segment's CustomU coefficients C, ATTR6 = the quad's edge
// ratios R; corner' = corner / R.xy (corner.x + corner.y < 1) or 1 - (1 - corner) / R.zw; uv = corner' * C.xy + C.zw.
// The accepted native loads C at the VFX76 tangent (28) and R at the colour (60). PORT: `affine` (SOURCE: the
// executed controls of the original coefficient kernel) and `ratios` (SOURCE: the original ratio kernel's
// documented output) per segment; against the accepted fx_ice_cast_2 packet: coefficients max 3.8e-9, ratios 2.3e-7
// relative. Node quads are stored in the original vertex order with the original triangles (0, 1, 2) (2, 1, 3)
// (`node_geometry`), so the vertex id is the original one for both pairs.
// Kept on the former quads: CorrectDeformation without CustomTextureU (the accepted packager asserts it; the
// kernel of that case is not read), Atlas ribbons, ribbons with the lit pair.
// `D2R_RIBBON_DEFORM=0`: CorrectDeformation ribbons draw the former quads (mesh pair).
//
// `D2R_RIBBON_NODES=0`: the former quads (mesh pair). Packs without the `ribbon-source.d12` sidecar draw the
// former quads too. A frame of a node record without node data (recorded pack frames, an endpoint without a
// sample) draws the former segment quad with the original pair as one point (the VS billboard branch).

pub const NODES_ENV: &str = "D2R_RIBBON_NODES";
/// Pack sidecar of a ribbon record: D2NVB101 + frame count + the original ribbon VS and PS.
pub const RIBBON_SOURCE: &str = "ribbon-source.d12";
/// Live frame side entry of a node segment: raw 256 of the newer node, raw 256 of the older node, the four
/// vertices (position xyz, uv) in the original order, then the segment's CustomU coefficients (`affine`).
pub const NODES: &str = "ribbon-nodes";
const NODES_BYTES: usize = 512 + 4 * 20 + 16;
/// `D2R_RIBBON_DEFORM=0`: CorrectDeformation ribbon records keep the former quads.
pub const DEFORM_ENV: &str = "D2R_RIBBON_DEFORM";
/// Pack sidecar of a CorrectDeformation ribbon record: the original ribbon pair with UV_MODE 1 (layout of
/// `RIBBON_SOURCE`).
pub const RIBBON_DEFORM: &str = "ribbon-deform-source.d12";

/// ON unless `D2R_RIBBON_DEFORM=0`.
pub fn deform_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(DEFORM_ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off"))
}

/// ON unless `D2R_RIBBON_NODES=0`.
pub fn nodes_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(NODES_ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off"))
}

/// The raw fields of a renderer sample (offset, bytes): `live_particles` FIELDS, the fields the original VS reads.
pub const SOA: [(usize, usize); 18] =
    [(64, 16), (80, 16), (96, 16), (112, 16), (128, 16), (144, 4), (148, 4), (152, 4), (156, 4), (160, 4), (168, 8), (176, 4), (192, 16), (208, 16), (224, 16), (240, 4), (244, 4), (248, 8)];
/// Material words that hold a SoA field place (word index, place of the field for one point):
/// native `SourceRibbonMaterial(m, n)` = these places times n (plus word 73, the Fresnel cursor of
/// `export_frame_at`, by the same rule).
pub const SOA_WORDS: [(usize, u32); 18] =
    [(36, 5), (37, 6), (38, 7), (39, 8), (40, 12), (41, 13), (54, 144), (55, 148), (56, 240), (57, 244), (58, 248), (59, 14), (60, 168), (66, 4), (67, 160), (68, 156), (69, 152), (73, 176)];

/// The per-point SoA stream of `points` raw 256-byte samples (accepted packet layout).
pub fn pack_soa(points: &[&[u8]]) -> Vec<u8> {
    let n = points.len();
    let mut out = vec![0u8; 256 * n];
    for (off, size) in SOA {
        for (i, p) in points.iter().enumerate() {
            out[off * n + i * size..off * n + (i + 1) * size].copy_from_slice(&p[off..off + size]);
        }
    }
    out
}

/// The `ribbon-source.d12` sidecar of a ribbon record: the original ribbon pair by the accepted
/// packager's selection (`builder.shader(features, billboard=True)`, the six feature flags + POPCORN_ADDITIVE).
/// A CorrectDeformation ribbon with CustomTextureU gets the UV_MODE 1 pair under `RIBBON_DEFORM`.
/// `None` (the record keeps the former quads): Atlas, CorrectDeformation without CustomTextureU, or `lit` (the
/// record gets the POPCORN_LIGHTING pair: the node vertices carry no normals; prep review).
pub fn ribbon_source<E>(num: &dyn Fn(&str) -> u32, additive: bool, lit: bool, frames: usize, select: &dyn Fn(&crate::prepared::shaders::Features) -> std::result::Result<[(Vec<u8>, crate::prepared::shaders::Selected); 2], E>) -> std::result::Result<Option<(&'static str, Vec<u8>)>, E> {
    let deform = num("CorrectDeformation") != 0;
    if num("Atlas") != 0 || lit || (deform && num("CustomTextureU") == 0) {
        return Ok(None);
    }
    let mut f: crate::prepared::shaders::Features =
        [("GRADIENT_REMAP", "GradientRemap"), ("FRESNEL", "Fresnel"), ("UV_DISTORTION", "UVDistortion"), ("ALPHA_REMAP", "AlphaRemap"), ("POPCORN_BLEND", "Blend"), ("POPCORN_BLEND_MASK", "BlendMask")]
            .iter()
            .filter(|(_, p)| num(p) != 0)
            .map(|(f, _)| (f.to_string(), "1".to_string()))
            .collect();
    if additive {
        f.insert("POPCORN_ADDITIVE".into(), "1".into());
    }
    if deform {
        f.insert("UV_MODE".into(), "1".into());
    }
    let sel = select(&f)?;
    let mut v = b"D2NVB101".to_vec();
    v.extend_from_slice(&(frames as u32).to_le_bytes());
    for (b, _) in &sel {
        v.extend_from_slice(&(b.len() as u32).to_le_bytes());
        v.extend_from_slice(b);
    }
    Ok(Some((if deform { RIBBON_DEFORM } else { RIBBON_SOURCE }, v)))
}

/// The (VS, PS) blob places of the ribbon sidecar when the node path
/// is on and the record carries it.
pub fn ribbon_pair(files: &std::collections::BTreeMap<String, std::sync::Arc<[u8]>>, frames: usize) -> crate::Result<Option<([(usize, usize, String); 2], &'static str)>> {
    if !nodes_on() {
        return Ok(None);
    }
    let plain = files.get(RIBBON_SOURCE).map(|s| (s, RIBBON_SOURCE));
    let plain = plain.or_else(|| files.get(super::atlasribbon::RIBBON_ATLAS).filter(|_| super::atlasribbon::atlas_on()).map(|s| (s, super::atlasribbon::RIBBON_ATLAS))); // The UV_MODE 2 atlas ribbon pair
    let Some((side, name)) = plain.or_else(|| files.get(RIBBON_DEFORM).filter(|_| deform_on()).map(|s| (s, RIBBON_DEFORM))) else { return Ok(None) };
    crate::need(side.len() > 12 && &side[..8] == b"D2NVB101" && super::u32_at(side, 8)? as usize == frames, "ribbon source layout")?;
    let mut at = 12;
    let vs = super::blob(side, &mut at)?;
    let ps = super::blob(side, &mut at)?;
    Ok(Some(([vs, ps], name)))
}

/// A record that draws the original ribbon pair (its shader container is a ribbon sidecar).
pub fn node_record(rec: &super::ParticleRecord) -> bool {
    rec.container.file_name().is_some_and(|n| n == RIBBON_SOURCE || n == RIBBON_DEFORM || n == super::atlasribbon::RIBBON_ATLAS) // Atlas ribbon records
}
/// A node record of a CorrectDeformation ribbon (UV_MODE 1 pair).
pub fn deform_record(rec: &super::ParticleRecord) -> bool {
    rec.container.file_name().is_some_and(|n| n == RIBBON_DEFORM)
}

/// The UV_MODE 1 ribbon pair (its source is the deform sidecar) reads ATTR5 =
/// coefficients at the VFX76 tangent (28) and ATTR6 = ratios at the colour (60), as the accepted native loads
/// them. The unlit billboard layout has both at 28; every other pair keeps it.
pub fn deform_attributes(source: &str, attrs: &mut [wgpu::VertexAttribute]) {
    if source.ends_with(RIBBON_DEFORM) && attrs.len() == 5 {
        attrs[4].offset = 60;
    }
}

/// SOURCE: the original CustomU coefficient kernel (the two-point controls of
/// artifacts/nova-worker/reinvestigation/resume3/class1-output01/custom-u-original-output-proof.json): one float4
/// per segment from the source U of its first (newer) node `u0` and its next (older) node `u1`, d = u1 - u0,
/// orientation flags (a, b, c) as in `kernel_uv`:
///   c = 0: (a ? -d : d, b ? -1 : 1, a ? 1 - u0 : u0, b ? 1 : 0)
///   c = 1: (a ? -1 : 1, b ? d : -d, a ? 1 : 0, b ? u0 : 1 - u0)
pub fn affine(flags: [bool; 3], u0: f32, u1: f32) -> [f32; 4] {
    let [a, b, c] = flags;
    let d = u1 - u0;
    if c {
        [if a { -1. } else { 1. }, if b { d } else { -d }, if a { 1. } else { 0. }, if b { u0 } else { 1. - u0 }]
    } else {
        [if a { -d } else { d }, if b { -1. } else { 1. }, if a { 1. - u0 } else { u0 }, if b { 1. } else { 0. }]
    }
}

/// SOURCE: the original deformation ratio kernel (contract
/// artifacts/synchronous-ice/armor-ribbon-outputs/deformation/ratio-control): with the quad's edge lengths
/// A = |p3 - p1|, B = |p3 - p2|, C = |p2 - p0|, D = |p1 - p0|, x = A / C, y = B / D the four records are
/// (1, 1, 1, 1), (x, 1, 1, 1 / y), (1, y, 1 / x, 1), (1, 1, 1, 1). No repair of a degenerate quad (the original
/// keeps its non-finite words). f32 arithmetic here; the original uses a reciprocal estimate with one refinement.
pub fn ratios(p: &[[f32; 3]; 4]) -> [[f32; 4]; 4] {
    let len = |i: usize, j: usize| (0..3).map(|k| (p[i][k] - p[j][k]) * (p[i][k] - p[j][k])).sum::<f32>().sqrt();
    let (x, y) = (len(3, 1) / len(2, 0), len(3, 2) / len(1, 0));
    [[1.; 4], [x, 1., 1., 1. / y], [1., y, 1. / x, 1.], [1.; 4]]
}

/// The shared quad of a node record in the original vertex order (the
/// vertex whose uv is corner k = (0,0) (0,1) (1,0) (1,1) at place k) with the original triangles (0, 1, 2)
/// (2, 1, 3), returned as the record's index bytes. Tangent (1, 1, 0, 0) and colour 1: a frame without node data
/// draws the former segment quad, and the UV_MODE 1 VS then gives uv = corner. `None`: not a node record's quad.
pub fn node_geometry(rec: &super::ParticleRecord, vertex: &mut [u8]) -> Option<Vec<u8>> {
    if !node_record(rec) || vertex.len() != 4 * 76 {
        return None;
    }
    let old = vertex.to_vec();
    let uv = |i: usize| [f32::from_le_bytes(old[i * 76 + 44..i * 76 + 48].try_into().unwrap()), f32::from_le_bytes(old[i * 76 + 48..i * 76 + 52].try_into().unwrap())];
    let mut place = [0usize; 4];
    for (k, corner) in [[0f32, 0.], [0., 1.], [1., 0.], [1., 1.]].into_iter().enumerate() {
        place[k] = (0..4).find(|&i| uv(i) == corner)?;
    }
    for (k, &i) in place.iter().enumerate() {
        let at = k * 76;
        vertex[at..at + 76].copy_from_slice(&old[i * 76..i * 76 + 76]);
        for (j, x) in [1f32, 1., 0., 0.].into_iter().enumerate() {
            vertex[at + 28 + j * 4..at + 32 + j * 4].copy_from_slice(&x.to_le_bytes());
            vertex[at + 60 + j * 4..at + 64 + j * 4].copy_from_slice(&1f32.to_le_bytes());
        }
    }
    Some([0u32, 1, 2, 2, 1, 3].into_iter().flat_map(|i| i.to_le_bytes()).collect())
}

fn len_sq(v: [f64; 3]) -> f64 {
    v[0] * v[0] + v[1] * v[1] + v[2] * v[2]
}
fn unit(v: [f64; 3]) -> [f64; 3] {
    let n = len_sq(v).sqrt();
    if n > 1e-8 { [v[0] / n, v[1] / n, v[2] / n] } else { [0.; 3] }
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
/// Side vector of node `x` between its newer (`hi`) and older (`lo`) neighbours (the node itself at a chain end).
pub fn node_side(mode: u32, hi: [f64; 3], lo: [f64; 3], x: [f64; 3], axis: Option<[f64; 3]>, eye: [f64; 3]) -> [f64; 3] {
    let along: [f64; 3] = std::array::from_fn(|k| hi[k] - lo[k]);
    match (mode, axis) {
        (0, _) => unit(cross(along, std::array::from_fn(|k| x[k] - eye[k]))),
        (1, Some(a)) => unit(cross(a, along)),
        (2, Some(a)) => unit(a),
        _ => [0.; 3],
    }
}

/// Deterministic unit vector perpendicular to `dir` (and `hint` when collinear) so an edge-on
/// or axis-collinear ribbon node never collapses its width to zero or emits NaN/Inf UV ratios.
fn fallback_side(dir: [f64; 3], hint: Option<[f64; 3]>) -> [f64; 3] {
    if let Some(h) = hint {
        let s = unit(cross(h, dir));
        if len_sq(s) >= 0.25 {
            return s;
        }
    }
    let d = unit(dir);
    if len_sq(d) >= 0.25 {
        let basis = if d[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
        let s = unit(cross(basis, d));
        if len_sq(s) >= 0.25 {
            return s;
        }
    }
    if let Some(h) = hint {
        let u = unit(h);
        if len_sq(u) >= 0.25 {
            let basis = if u[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
            let s = unit(cross(basis, u));
            if len_sq(s) >= 0.25 {
                return s;
            }
        }
    }
    [1.0, 0.0, 0.0]
}

/// Side vectors `(side_b, side_a)` for segment `a -> b` (chain `lo, a, b, hi`).
/// Matches `node_side` bit-for-bit on non-degenerate nodes; when a node tangent is collinear with
/// the view ray (mode 0 viewed edge-on) or axis (mode 1), falls back to the segment-local tangent,
/// then the paired endpoint's valid side vector, then a deterministic orthogonal unit vector so
/// ribbon quads never pinch to a zero-width seam.
#[allow(clippy::too_many_arguments)]
pub fn segment_node_sides(
    mode: u32,
    lo: [f64; 3],
    a: [f64; 3],
    b: [f64; 3],
    hi: [f64; 3],
    axis_a: Option<[f64; 3]>,
    axis_b: Option<[f64; 3]>,
    eye: [f64; 3],
) -> ([f64; 3], [f64; 3]) {
    let mut side_b = node_side(mode, hi, a, b, axis_b, eye);
    let mut side_a = node_side(mode, b, lo, a, axis_a, eye);
    if len_sq(side_b) < 0.25 {
        let local = node_side(mode, b, a, b, axis_b, eye);
        if len_sq(local) >= 0.25 {
            side_b = local;
        }
    }
    if len_sq(side_a) < 0.25 {
        let local = node_side(mode, b, a, a, axis_a, eye);
        if len_sq(local) >= 0.25 {
            side_a = local;
        }
    }
    if len_sq(side_b) < 0.25 && len_sq(side_a) >= 0.25 {
        side_b = side_a;
    } else if len_sq(side_a) < 0.25 && len_sq(side_b) >= 0.25 {
        side_a = side_b;
    } else if len_sq(side_b) < 0.25 && len_sq(side_a) < 0.25 {
        let seg_dir: [f64; 3] = std::array::from_fn(|k| b[k] - a[k]);
        let fb = match mode {
            2 => axis_b.or(axis_a).map(unit).filter(|v| len_sq(*v) >= 0.25).unwrap_or([1.0, 0.0, 0.0]),
            1 => fallback_side(seg_dir, axis_b.or(axis_a)),
            _ => {
                let to_eye: [f64; 3] = std::array::from_fn(|k| 0.5 * (a[k] + b[k]) - eye[k]);
                fallback_side(seg_dir, Some(to_eye))
            }
        };
        side_b = fb;
        side_a = fb;
    }
    (side_b, side_a)
}

/// A ribbon point's position, half width, axis and TextureU from its input rows (the `ribbon_segments` reader:
/// the last resolved row of a semantic / name wins).
fn node_inputs(rows: &[super::live_particles::InputRow], renderer: u64) -> Option<([f64; 3], f64, Option<[f64; 3]>, Option<f64>)> {
    let f = |w: &[u32; 4]| -> [f64; 4] { std::array::from_fn(|i| f32::from_bits(w[i]) as f64) };
    let own = |r: &&super::live_particles::InputRow| r.renderer == Some(renderer) && r.resolved;
    let sem = |s: u64| rows.iter().rev().filter(own).find(|r| r.name.is_empty() && r.semantic == s).map(|r| f(&r.words));
    let (p, w) = (sem(0)?, sem(1)?);
    let u = rows.iter().rev().filter(own).find(|r| r.name == "CustomTextureU.TextureU").map(|r| f(&r.words)[0]);
    Some(([p[0], p[1], p[2]], w[0], sem(8).map(|a| [a[0], a[1], a[2]]), u))
}

/// The four vertices (position, uv) of segment `seg` in the original order: newer node side 0, newer node side 1,
/// older node side 0, older node side 1. `points` = (position, half width, axis, TextureU) by point index.
pub fn node_vertices(points: &dyn Fn(usize) -> Option<([f64; 3], f64, Option<[f64; 3]>, Option<f64>)>, seg: &super::live_particles::RibbonSeg, mode: u32, eye: [f64; 3], flags: [bool; 3]) -> Option<[[f64; 5]; 4]> {
    let [lo, a, b, hi] = seg.chain;
    let (pl, pa, pb, ph) = (points(lo)?, points(a)?, points(b)?, points(hi)?);
    // TextureU: both endpoints or the former 0 (older) .. 1 (newer).
    let (ua, ub) = pa.3.zip(pb.3).unwrap_or((0.0, 1.0));
    let (side_b, side_a) = segment_node_sides(mode, pl.0, pa.0, pb.0, ph.0, pa.2, pb.2, eye);
    let mut out = [[0f64; 5]; 4];
    for (k, (p, side, w, x)) in [(pb.0, side_b, pb.1, 0.5), (pb.0, side_b, pb.1, 0.5), (pa.0, side_a, pa.1, -0.5), (pa.0, side_a, pa.1, -0.5)].into_iter().enumerate() {
        let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
        let (u, v) = kernel_uv(flags, ua, ub, x, 0.5 * sign);
        out[k] = [p[0] + sign * side[0] * w, p[1] + sign * side[1] * w, p[2] + sign * side[2] * w, u, v];
    }
    Some(out)
}

/// The former sample of the slot's segment
/// (`convert_ribbon`) and, for a record that draws the original ribbon pair, the node side entry.
#[allow(clippy::too_many_arguments)]
pub fn ribbon_frame(
    rec: &super::ParticleRecord,
    c: &super::live_particles::ConversionConfig,
    rows: &[Vec<super::live_particles::InputRow>],
    segs: &[super::live_particles::RibbonSeg],
    mode: u32,
    eye: [f64; 3],
    flags: Option<[bool; 3]>,
) -> crate::Result<(Vec<u8>, Vec<(&'static str, Vec<u8>)>)> {
    let seg = segs.get(c.particle);
    let (sample, mut side) = convert_ribbon(c, seg.map_or(&[][..], |s| &rows[s.a][..]), seg, flags)?;
    if let (true, Some(s)) = (node_record(rec) && sample.len() >= 308 && sample[304..308] != [0; 4], seg) {
        if let Some(mut n) = nodes(c, rows, s, mode, eye, flags.unwrap_or([false; 3]))? {
            if let Some(a) = super::atlasribbon::nodes(rec, c.renderer, rows, s, flags.unwrap_or([false; 3]), &mut n) { side.push((super::atlasribbon::ATLAS_SIDE, a)); } // Atlas kernel uv / uv2 / TextureID
            side.push((NODES, n));
        }
    }
    Ok((sample, side))
}

/// The node side entry of segment `seg` (`NODES`), `None` when an endpoint has no sample.
pub fn nodes(c: &super::live_particles::ConversionConfig, rows: &[Vec<super::live_particles::InputRow>], seg: &super::live_particles::RibbonSeg, mode: u32, eye: [f64; 3], flags: [bool; 3]) -> crate::Result<Option<Vec<u8>>> {
    let [_, a, b, _] = seg.chain;
    let mut out = Vec::with_capacity(NODES_BYTES);
    for i in [b, a] {
        // The node's own renderer sample (convert_ribbon's endpoint sample: SelfID / ParentID rows dropped).
        let own: Vec<super::live_particles::InputRow> = rows[i].iter().filter(|r| r.semantic != 9 && r.semantic != 10).map(|r| super::live_particles::InputRow { name: r.name, ..*r }).collect();
        let (sample, _) = super::live_particles::convert_rows(&super::live_particles::ConversionConfig { mesh: true, ..c.clone() }, &own)?;
        if sample.len() < 308 || sample[304..308] == [0; 4] {
            return Ok(None);
        }
        out.extend_from_slice(&sample[48..304]);
    }
    let Some(v) = node_vertices(&|i| node_inputs(&rows[i], c.renderer), seg, mode, eye, flags) else { return Ok(None) };
    for x in v.iter().flatten() {
        out.extend_from_slice(&(*x as f32).to_le_bytes());
    }
    // CustomU coefficients of the segment (first node = the newer one), the U rule of `node_vertices`.
    let u = |i: usize| node_inputs(&rows[i], c.renderer).and_then(|p| p.3);
    let (ua, ub) = u(a).zip(u(b)).unwrap_or((0.0, 1.0));
    for x in affine(flags, ub as f32, ua as f32) {
        out.extend_from_slice(&x.to_le_bytes());
    }
    Ok(Some(out))
}

/// The 2-point SoA stream and the material words of a node segment
/// (native `SourceRibbonMaterial(m, 2)`); positions are effect space, so the caller's world is the effect's.
pub fn export_nodes(nodes: &[u8], cb: &mut [u8], stream: &mut [u8]) -> crate::Result<()> {
    crate::need(nodes.len() == NODES_BYTES && stream.len() == super::STREAM, "ribbon node side entry")?;
    stream.copy_from_slice(&pack_soa(&[&nodes[..256], &nodes[256..512]]));
    super::word(cb, 30, 1);
    super::word(cb, 31, 2);
    super::word(cb, 32, 2);
    for (index, place) in SOA_WORDS {
        super::word(cb, index, place * 2);
    }
    Ok(())
}

// ---- Sparks (layer 3 of vfx_enchant, 110 BillboardingMode 4 capsule records). The accepted bundle draws them
// (parts 0..109 of fx-e11ca5700120). The cast pack carries the capsules of every cast program since cast entry
// version 18 (sorcfire HOOK in cast `pack_specs`: packaging's capsule path, the original 6-vertex
// capsule expansion; default UVs HYPOTHESIS as documented there), so nothing is packed here.
// `D2R_ENCHANT_SPARKS=0`: the Enchant Sparks are not drawn (the pack keeps them).
pub const SPARKS_ENV: &str = "D2R_ENCHANT_SPARKS";
/// The Enchant capsules with the switch off.
pub fn sparks_off(rec: &super::ParticleRecord) -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var(SPARKS_ENV).is_ok_and(|v| v.trim() == "0" || v.trim() == "off")) && rec.folder.components().any(|c| c.as_os_str().to_string_lossy().contains("enchant_castoverlay"))
}

// ---- Sparks colour (user 23:26 on the fix sheet: "the smaller particles that look like confetti of enchant at
// the end of the effect are orange / red ingame, but in your enchant fix they are white").
// Cause 1 (STATIC, CPU print `sparks_colour_reaches_the_sample`): the Sparks renderer's material is
// Default_Billboard: its colour input is named `Diffuse.Color`. The sample conversion writes the Uber name
// `Color.Color` (default 1, 1, 1, 1 when the particle has no such input) and applies the 168 restore rule
// (`Diffuse.Color` at raw 64, `MonsterFade.Fade` at raw 152) to billboarding mode 2 only: a mode-4 capsule drew
// white. PORT: the accepted Sparks packet keeps the source `Diffuse.Color` at offset 64 and the fade at 152
// (Original Default capsule GPU control).
// Cause 2 (PORT of the accepted count binding): the original
// class-0 VS takes the quad count from material word 32 and places capsules after the quads; a pure capsule draw
// with count 1 reads node 1 for its last two vertices (the tips): with one node, the next field of the stream.
// Count 0 reads node 0 for all six. The record covers the Default VS and one Uber VS; other Uber variants are
// the same shader family (HYPOTHESIS for those).
// Open difference: the record's Sparks pair is the original Default pair; the cast pack still gives these
// records the Uber billboard pair (pack change, not done here).
/// `D2R_SPARKS_COLOR=0`: Default_Billboard capsules keep the former colour 1, 1, 1, 1.
pub const SPARKS_COLOR_ENV: &str = "D2R_SPARKS_COLOR";
/// `D2R_CAPSULE_COUNT=0`: capsule draws keep the former quad count 1.
pub const CAPSULE_COUNT_ENV: &str = "D2R_CAPSULE_COUNT";
/// The records the colour rule covers: Default_Billboard material with Diffuse, billboarding mode 4 (mode 2 is
/// the 168 rule's own selection, `live_particles::uses_default_billboard`).
pub fn capsule_color_rule(feature_set: Option<&str>, mode: u32, diffuse: u32) -> bool {
    feature_set.is_some_and(|p| p.ends_with("Default_Billboard.pkma")) && mode == 4 && diffuse != 0
}
/// `capsule_color_rule` unless `D2R_SPARKS_COLOR=0`.
pub fn capsule_color(feature_set: Option<&str>, mode: u32, diffuse: u32) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(SPARKS_COLOR_ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off")) && capsule_color_rule(feature_set, mode, diffuse)
}
/// The quad count (material word 32) of a pure capsule
/// draw: 0, or the former 1 with `D2R_CAPSULE_COUNT=0`.
pub fn capsule_quad_count() -> u32 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var(CAPSULE_COUNT_ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off")) { 0 } else { 1 }
}

/// The VFX76 vertices of a node segment in the original order (newer side 0, newer
/// side 1, older side 0, older side 1) for the node record's indices (0, 1, 2, 2, 1, 3) of `node_geometry`:
/// vertices 0, 1 at the newer node and 2, 3 at the older (the VS point index), vertex id & 3 = the corner of the
/// UV_MODE 1 VS. Position at 0 (w 1), uv at 44 and 52, the segment's coefficients at the tangent (28) and the
/// quad's ratios at the colour (60) as the accepted native loads them (read by the UV_MODE 1 VS only).
pub fn node_vb(fr: &super::ParticleFrame) -> Option<Vec<u8>> {
    let n = fr.side.get(NODES).filter(|n| n.len() == NODES_BYTES)?;
    let f = |at: usize| f32::from_le_bytes(n[at..at + 4].try_into().unwrap());
    let p: [[f32; 3]; 4] = std::array::from_fn(|k| std::array::from_fn(|i| f(512 + k * 20 + i * 4)));
    let r = ratios(&p);
    let mut out = vec![0u8; 4 * 76];
    for k in 0..4 {
        let (v, at) = (&n[512 + k * 20..512 + k * 20 + 20], k * 76);
        out[at..at + 12].copy_from_slice(&v[..12]);
        out[at + 12..at + 16].copy_from_slice(&1f32.to_le_bytes());
        out[at + 28..at + 44].copy_from_slice(&n[592..608]);
        out[at + 44..at + 52].copy_from_slice(&v[12..20]);
        out[at + 52..at + 60].copy_from_slice(&v[12..20]);
        for (i, x) in r[k].iter().enumerate() {
            out[at + 60 + i * 4..at + 64 + i * 4].copy_from_slice(&x.to_le_bytes());
        }
    }
    super::atlasribbon::second_uv(fr, &mut out); // Atlas ribbon uv2 = the following tile
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_particles::pvm::{capture, EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    fn read(rel: &str) -> Vec<u8> {
        d2r_assets::gamefiles::require().read_io(rel).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
    fn word(v: &serde_json::Value) -> f32 {
        f32::from_bits(v.as_u64().unwrap() as u32)
    }
    /// The probe settings of the enchant captures (reference seed, reference slot rule, stubs allowed, identity
    /// owner, 60 Hz, 180 frames, particle limit 256): Trail (layer 4) renderer-0 positions per frame, in the order
    /// of the capture (parent self id, position).
    fn trail(program: &Arc<EffectProgram>, ctx: UpdateContext, frames: u64) -> Vec<Vec<(u64, [f32; 3])>> {
        let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
        let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
        inst.set_update_context(ctx);
        let plans = capture::plan(program).unwrap();
        let mut out = Vec::new();
        // ENCHANT_DUMP=<dir>: the frame lines as <dir>/on.jsonl / off.jsonl (byte comparison with the probe
        // captures with IDs enabled and disabled).
        let mut dump = std::env::var("ENCHANT_DUMP").ok().map(|d| std::fs::File::create(Path::new(&d).join(format!("{ctx:?}.jsonl"))).unwrap());
        for n in 0..frames {
            inst.tick_frame(1.0 / 60.0).unwrap();
            let line = inst.frame_json(&plans, n, 256);
            if let Some(f) = dump.as_mut() {
                use std::io::Write;
                writeln!(f, "{line}").unwrap();
            }
            let j: serde_json::Value = serde_json::from_str(&line).unwrap();
            let mut f = Vec::new();
            for p in j["layers"][4]["particles"].as_array().unwrap() {
                for i in p["inputs"].as_array().unwrap() {
                    if i["renderer"] == 0 && i["semantic"] == 0 {
                        let w = i["words"].as_array().unwrap();
                        f.push((p["parentSelfId"].as_u64().unwrap(), [word(&w[0]), word(&w[1]), word(&w[2])]));
                    }
                }
            }
            out.push(f);
        }
        out
    }
    fn bounds(frames: &[Vec<(u64, [f32; 3])>]) -> (usize, f32, f32, f32, f32, usize) {
        let (mut n, mut rmin, mut rmax, mut ymin, mut ymax, mut dup) = (0, f32::MAX, 0f32, f32::MAX, f32::MIN, 0);
        for f in frames {
            for (k, (par, p)) in f.iter().enumerate() {
                n += 1;
                let r = (p[0] * p[0] + p[2] * p[2]).sqrt();
                rmin = rmin.min(r);
                rmax = rmax.max(r);
                ymin = ymin.min(p[1]);
                ymax = ymax.max(p[1]);
                if k > 0 && f[k - 1].0 == *par && f[k - 1].1 == *p {
                    dup += 1;
                }
            }
        }
        (n, rmin, rmax, ymin, ymax, dup)
    }

    /// Accepted fixture artifacts/synchronous-sorc101/enchant120/ids-on (probe gate ON, 180 frames): 2450 Trail
    /// positions, radius at most 4.954649, height 0.787222 .. 8.631741, no duplicate neighbouring positions (119
    /// event-fraction transport). Source algebra: radius (5 - 2q), height .75 + 8 h(q).
    /// The former path (enchant/off, the viewer before this fix): radius up to 9.909297, height 1.574445 ..
    /// 17.263481 (exactly 2x). Fails on int12 53fa207a / 43ad8840 (no gate: the viewer drew the 2x positions).
    #[test]
    #[ignore = "reads the installed vfx_enchant.particles"]
    fn enchant_trail_spiral_is_the_accepted_fixture() {
        let program = Arc::new(EffectProgram::bind(&read(PROGRAM)).unwrap());
        let on = trail(&program, UpdateContext::Update, 180);
        let (n, rmin, rmax, ymin, ymax, dup) = bounds(&on);
        println!("ON  n {n} r {rmin}..{rmax} y {ymin}..{ymax} dup {dup}");
        assert_eq!(n, 2450, "Trail sampled positions of the fixture");
        assert_eq!(dup, 0, "duplicate neighbouring Trail positions (119 event fractions)");
        assert!(rmax <= 4.954649 + 1e-4 && rmin >= 3.0 - 1e-3, "spiral radius {rmin}..{rmax}, fixture <= 4.954649, source 5 -> 3");
        assert!((ymin - 0.787222).abs() < 1e-3 && (ymax - 8.631741).abs() < 1e-3, "spiral height {ymin}..{ymax}, fixture 0.787222 .. 8.631741");
        let off = trail(&program, UpdateContext::Off, 180);
        let (_, _, rmax_off, _, ymax_off, _) = bounds(&off);
        println!("OFF r ..{rmax_off} y ..{ymax_off}");
        assert!((rmax_off - 9.909297).abs() < 1e-3 && (ymax_off - 17.263481).abs() < 1e-3, "former path = enchant/off fixture (2x)");
        // Every gated position is exactly half of the former one (C = P instead of 2P), same particles.
        for (a, b) in on.iter().zip(&off) {
            assert_eq!(a.len(), b.len());
            for ((pa, x), (pb, y)) in a.iter().zip(b) {
                assert_eq!(pa, pb);
                for c in 0..3 {
                    assert_eq!(x[c] * 2.0, y[c], "C = P vs 2P");
                }
            }
        }
    }

    /// The viewer hook applies the gate to the Enchant program only, and the switch turns it off.
    #[test]
    fn hook_scope_is_enchant_only() {
        assert!(gated(PROGRAM));
        assert!(gated("data\\hd\\vfx\\particles\\overlays\\sorceress\\enchant\\VFX_ENCHANT.particles"));
        assert!(!gated("data/hd/vfx/particles/overlays/sorceress/energyshield/energyshield_Overlay.particles"));
        assert!(!gated("data/hd/vfx/particles/missiles/fire_bolt/firebolt_missile.particles"));
    }

    // frame_json mirrors probe formatting, including bare non-finite floats. Only self.invLife
    // can emit these for a live particle. Preserve each spelling for the layer diff, leaving
    // the original byte comparisons and all other JSON validation intact.
    fn scan_frame(line: &str, rel: &str, frame: u64, mode: &str) -> serde_json::Result<serde_json::Value> {
        const INV_LIFE: &str = r#"{"field":"self.invLife","slot":"#;
        let mut json = String::new();
        let mut copied = 0;
        for (start, _) in line.match_indices(INV_LIFE) {
            let meta = start + INV_LIFE.len();
            let Some((field, _)) = line[meta..].split_once('}') else { continue };
            let Some((slots, token)) = field.split_once(r#","value":"#) else { continue };
            if !matches!(token, "inf" | "-inf" | "nan" | "-nan(ind)") {
                continue;
            }
            let Some((slot, canonical)) = slots.split_once(r#","canonical":"#) else { continue };
            if slot.parse::<u16>().is_err() || canonical.parse::<u16>().is_err() {
                continue;
            }
            let end = meta + field.len();
            let at = end - token.len();
            if copied == 0 {
                eprintln!("{rel} frame {frame} {mode}: self.invLife {token} at byte {at}");
            }
            json.push_str(&line[copied..at]);
            json.push('"');
            json.push_str(token);
            json.push('"');
            copied = end;
        }
        if copied == 0 {
            return serde_json::from_str(line);
        }
        json.push_str(&line[copied..]);
        serde_json::from_str(&json)
    }

    #[test]
    fn scan_preserves_probe_inverse_life_tokens() {
        let field = |token: &str| format!(r#"{{"field":"self.invLife","slot":0,"canonical":1,"value":{token}}}"#);
        let frame = |value: &str| format!(r#"{{"layers":[[{}],[{}]]}}"#, field("0.5"), field(value));
        for x in [f32::INFINITY, f32::NEG_INFINITY, f32::from_bits(0x7fc0_0000), f32::from_bits(0xffc0_0000)] {
            let token = capture::fmt_g6(x);
            let line = frame(&token);
            assert!(serde_json::from_str::<serde_json::Value>(&line).is_err());
            let parsed = scan_frame(&line, "probe", 0, "Off").unwrap();
            assert_eq!(parsed["layers"][0][0]["value"], 0.5);
            assert_eq!(parsed["layers"][1][0]["value"], token);
        }
        let label = serde_json::to_string(&field("inf")).unwrap();
        assert_eq!(scan_frame(&label, "probe", 0, "Off").unwrap(), field("inf"));
        let both = format!("[{},{}]", field("inf"), field("-inf"));
        let pair = scan_frame(&both, "probe", 0, "Update").unwrap();
        assert_ne!(pair[0], pair[1]);
        assert!(scan_frame(&frame("inf").replace("canonical", "unknown"), "probe", 0, "Off").is_err());
        assert!(scan_frame(&frame("infinite"), "probe", 0, "Off").is_err());
        assert!(scan_frame(&frame("inf").replace("self.invLife", "other"), "probe", 0, "Off").is_err());
    }

    /// Root 15:34 / 15:41: with the field unset every installed program's output is byte-equal to `Off` (the
    /// former path), and the scan lists the programs whose output each predicate changes (they take the masked
    /// transform with a spawn payload outside init). Writes ENCHANT_SCAN (a file path) when set.
    #[test]
    #[ignore = "reads every installed .particles program (slow)"]
    fn scan_installed_programs_for_the_doubled_payload() {
        let base = repo().join(".local/extracted");
        let mut files = Vec::new();
        let mut stack = vec![base.join("data/hd/vfx/particles")];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("particles")) {
                    files.push(p.strip_prefix(&base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        files.sort();
        let frames = 180u64;
        let (mut changed, mut same, mut refused) = (Vec::new(), 0usize, Vec::new());
        for rel in &files {
            let program = match EffectProgram::bind(&read(rel)) {
                Ok(p) => Arc::new(p),
                Err(e) => {
                    refused.push(format!("{rel}: bind {e:?}"));
                    continue;
                }
            };
            let plans = match capture::plan(&program) {
                Ok(p) => p,
                Err(e) => {
                    refused.push(format!("{rel}: plan {e:?}"));
                    continue;
                }
            };
            let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, no_scene_hit: true, ..Default::default() };
            let mut insts = Vec::new();
            let mut bad = None;
            for c in [None, Some(UpdateContext::Off), Some(UpdateContext::Update)] {
                match EffectInstance::new(program.clone(), cfg.clone()) {
                    Ok(mut i) => {
                        if let Some(c) = c {
                            i.set_update_context(c);
                        }
                        insts.push(i);
                    }
                    Err(e) => bad = Some(e.0),
                }
            }
            if let Some(e) = bad {
                refused.push(format!("{rel}: instance {e}"));
                continue;
            }
            let mut first: Option<(u64, Vec<usize>)> = None;
            let mut err = None;
            'frames: for n in 0..frames {
                let mut js = Vec::new();
                for i in insts.iter_mut() {
                    if let Err(e) = i.tick_frame(1.0 / 60.0) {
                        err = Some(format!("{rel}: tick {n}: {}", e.0));
                        break 'frames;
                    }
                    js.push(i.frame_json(&plans, n, 256));
                }
                assert_eq!(js[0], js[1], "{rel} frame {n}: field unset vs Off must be byte-equal");
                if first.is_none() && js[0] != js[2] {
                    let parse = |line: &str, mode: &str| scan_frame(line, rel, n, mode).unwrap_or_else(|e| panic!("{rel} frame {n} {mode}: {e}"));
                    let va = parse(&js[0], "unset");
                    let vb = parse(&js[2], "Update");
                    let layers = (0..va["layers"].as_array().map_or(0, Vec::len)).filter(|&l| va["layers"][l] != vb["layers"][l]).collect();
                    first = Some((n, layers));
                }
            }
            if let Some(e) = err {
                refused.push(e);
            }
            match first {
                Some((n, layers)) => changed.push(format!("{rel}: first change frame {n}, layers {layers:?}")),
                None => same += 1,
            }
        }
        let report = format!(
            "enchant scan ({frames} frames, reference seed, identity owner): {} installed programs, {} unchanged\n\
             CHANGED by UpdateContext::Update (!inInit): {}\n{}\n\
             REFUSED/STOPPED (frames before the stop still compared): {}\n{}\n",
            files.len(),
            same,
            changed.len(),
            changed.join("\n"),
            refused.len(),
            refused.join("\n")
        );
        println!("{report}");
        if let Ok(p) = std::env::var("ENCHANT_SCAN") {
            std::fs::write(p, &report).unwrap();
        }
        assert!(changed.iter().any(|c| c.starts_with(PROGRAM)), "the Enchant program must be among the changed ones");
    }

    // ---- ribbon UV orientation (root 18:53).

    fn rot(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
        let u = [q[0], q[1], q[2]];
        let cr = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let t = cr(u, v).map(|x| 2.0 * x);
        let c = cr(u, t);
        std::array::from_fn(|i| v[i] + q[3] * t[i] + c[i])
    }
    /// World corner and texcoord of local quad corner (x, y) of transform `t` with fields `f` (sx, sy, ox, oy).
    fn corner(t: &[f64; 12], f: [f64; 4], x: f64, y: f64) -> ([f64; 3], (f64, f64)) {
        let r = rot([t[8], t[9], t[10], t[11]], [x * t[4], y * t[5], 0.0]);
        ([t[0] + r[0], t[1] + r[1], t[2] + r[2]], ((x + 0.5) * f[0] + f[2], (0.5 - y) * f[1] + f[3]))
    }

    /// The original float2 CustomU kernel controls (float2-custom-u-original-output-proof.json,
    /// source U 0.125 / 0.75): per flags (a, b, c) the four records (node 0 side 0, node 0 side 1, node 1 side 0,
    /// node 1 side 1).
    #[test]
    fn kernel_table_is_the_original_controls() {
        let table: [([u8; 3], [[f64; 2]; 4]); 8] = [
            ([0, 0, 0], [[0.125, 0.0], [0.125, 1.0], [0.75, 0.0], [0.75, 1.0]]),
            ([0, 0, 1], [[0.0, 0.875], [1.0, 0.875], [0.0, 0.25], [1.0, 0.25]]),
            ([0, 1, 0], [[0.125, 1.0], [0.125, 0.0], [0.75, 1.0], [0.75, 0.0]]),
            ([0, 1, 1], [[0.0, 0.125], [1.0, 0.125], [0.0, 0.75], [1.0, 0.75]]),
            ([1, 0, 0], [[0.875, 0.0], [0.875, 1.0], [0.25, 0.0], [0.25, 1.0]]),
            ([1, 0, 1], [[1.0, 0.875], [0.0, 0.875], [1.0, 0.25], [0.0, 0.25]]),
            ([1, 1, 0], [[0.875, 1.0], [0.875, 0.0], [0.25, 1.0], [0.25, 0.0]]),
            ([1, 1, 1], [[1.0, 0.125], [0.0, 0.125], [1.0, 0.75], [0.0, 0.75]]),
        ];
        for (f, recs) in table {
            let flags = f.map(|x| x != 0);
            // node 0 = x -0.5 (ua), node 1 = x +0.5 (ub); side 0 = y +0.5
            for (k, (x, y)) in [(-0.5, 0.5), (-0.5, -0.5), (0.5, 0.5), (0.5, -0.5)].into_iter().enumerate() {
                let (u, v) = kernel_uv(flags, 0.125, 0.75, x, y);
                assert_eq!([u, v], recs[k], "flags {f:?} record {k}");
            }
        }
    }

    /// For all eight flag sets: the oriented quad has the same four world corners as the `ribbon_segments` quad,
    /// and its texcoords (`uv * scale + offset`) equal the kernel's at each corner. (0, 0, 0) is bit-equal to the
    /// former `convert_ribbon` remap.
    #[test]
    fn orient_reproduces_the_kernel_at_the_quad_corners() {
        let right = [0.6f64, 0.0, 0.8];
        let up = [0.0f64, 1.0, 0.0];
        let n = [right[1] * up[2] - right[2] * up[1], right[2] * up[0] - right[0] * up[2], right[0] * up[1] - right[1] * up[0]];
        // quat of columns (right, up, n) (live_particles `quat`, trace > 0 branch)
        let m = [right[0], up[0], n[0], right[1], up[1], n[1], right[2], up[2], n[2]];
        let s = (m[0] + m[4] + m[8] + 1.0f64).sqrt() * 2.0;
        let q = [(m[7] - m[5]) / s, (m[2] - m[6]) / s, (m[3] - m[1]) / s, s / 4.0];
        let (len, w) = (0.7, 0.4);
        let t0 = [1.0, 2.0, 3.0, 0.0, len, 2.0 * w, 1.0, 0.0, q[0], q[1], q[2], q[3]];
        let f0 = [0.2, 1.0, 0.25, 0.43];
        let (ua, ub) = (0.2, 0.0667);
        for bits in 0..8u8 {
            let flags = [bits & 4 != 0, bits & 2 != 0, bits & 1 != 0];
            let mut t = t0;
            let mut f = [f0];
            orient(flags, ua, ub, &mut t, &mut f);
            if flags == [false; 3] {
                assert_eq!(t, t0);
                assert_eq!(f[0], [f0[0] * (ub - ua), f0[1], f0[2] + f0[0] * ua, f0[3]], "former convert_ribbon remap");
            }
            for (x, y) in [(-0.5, 0.5), (-0.5, -0.5), (0.5, 0.5), (0.5, -0.5)] {
                let want_pos: [f64; 3] = std::array::from_fn(|i| t0[i] + right[i] * x * len + up[i] * y * 2.0 * w);
                let (ku, kv) = kernel_uv(flags, ua, ub, x, y);
                let want_tex = (ku * f0[0] + f0[2], kv * f0[1] + f0[3]);
                let hit = [(-0.5, 0.5), (-0.5, -0.5), (0.5, 0.5), (0.5, -0.5)]
                    .into_iter()
                    .map(|(a, b)| corner(&t, f[0], a, b))
                    .find(|(p, _)| (0..3).all(|i| (p[i] - want_pos[i]).abs() < 1e-9))
                    .unwrap_or_else(|| panic!("flags {flags:?}: corner {x} {y} not on the oriented quad"));
                assert!((hit.1 .0 - want_tex.0).abs() < 1e-12 && (hit.1 .1 - want_tex.1).abs() < 1e-12, "flags {flags:?} corner ({x}, {y}): {:?} vs kernel {want_tex:?}", hit.1);
            }
        }
    }

    /// Oracle: the accepted Enchant render's Trail vertices (enchant packets/trail.d12, D2RBN001, the original
    /// mode-0 ribbon and CustomU kernels on the ids-on capture records). The viewer's segments (`ribbon_segments`
    /// on the same records, camera = the packet's effect-local eye) give per corner the texcoord of the
    /// Blend.BaseUVScaleAndOffset field: oriented (flags of the source renderer) = the packet; former = not.
    /// The fixture supplies the inputs to renderer 0 of layer 4.
    #[test]
    #[ignore = "reads the enchant artifacts and the lane fixture"]
    fn enchant_trail_texcoords_equal_the_original_packet() {
        use super::super::live_particles::{ribbon_segments, InputRow};
        let path = std::env::var("ENCHANT_RIB").map(PathBuf::from).unwrap_or_else(|_| repo().join("S/enchant1166/rib/trail120-points.json"));
        let fx: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let pk = std::fs::read(repo().join("artifacts/synchronous-sorc101/enchant120/packets/trail.d12")).unwrap();
        assert_eq!(&pk[..8], b"D2RBN001");
        let rd_u = |o: usize| u32::from_le_bytes(pk[o..o + 4].try_into().unwrap());
        let rd_f = |o: usize| f32::from_le_bytes(pk[o..o + 4].try_into().unwrap()) as f64;
        let cam: [f64; 3] = std::array::from_fn(|i| fx["camera"][i].as_f64().unwrap());
        let flags = [0, 1, 2].map(|i| fx["kernelFlags"][i].as_u64().unwrap() != 0);
        assert_eq!(flags, [false, false, true], "vfx_enchant Trail kernel flags (RotateTexture)");
        let blend: [f64; 4] = std::array::from_fn(|i| f32::from_bits(fx["blend"][i].as_u64().unwrap() as u32) as f64);
        let (count, mut o) = (rd_u(8) as usize, 16usize);
        let (mut segs_n, mut worst_new, mut worst_old, mut worst_geo) = (0usize, 0f64, 0f64, 0f64);
        for f in 0..count {
            let (pts, nv, nb) = (rd_u(o) as usize, rd_u(o + 4) as usize, rd_u(o + 8) as usize);
            o += 12;
            let verts: Vec<[f64; 6]> = (0..nv).map(|i| std::array::from_fn(|k| rd_f(o + 24 * i + 4 * k))).collect();
            o += 24 * nv + nb;
            if pts == 0 {
                continue;
            }
            let recs = fx["frames"][f].as_array().unwrap();
            let wd = |v: &serde_json::Value| v.as_u64().unwrap() as u32;
            let rows: Vec<Vec<InputRow>> = recs
                .iter()
                .map(|r| {
                    vec![
                        InputRow { renderer: Some(0), semantic: 0, name: "", resolved: true, words: [wd(&r[2][0]), wd(&r[2][1]), wd(&r[2][2]), 0] },
                        InputRow { renderer: Some(0), semantic: 1, name: "", resolved: true, words: [wd(&r[3]), 0, 0, 0] },
                        InputRow { renderer: Some(0), semantic: 116, name: "CustomTextureU.TextureU", resolved: true, words: [wd(&r[4]), 0, 0, 0] },
                    ]
                })
                .collect();
            let points: Vec<_> = recs.iter().zip(&rows).map(|(r, rw)| (r[0].as_u64().unwrap(), r[1].as_u64().unwrap(), &rw[..])).collect();
            let (segs, _) = ribbon_segments(&points, 0, 0, cam).unwrap();
            let pos = |i: usize| -> [f64; 3] { std::array::from_fn(|k| f32::from_bits(rows[i][0].words[k]) as f64) };
            for quad in verts.chunks(4) {
                let mid = |p: &[f64; 6], q: &[f64; 6]| -> [f64; 3] { std::array::from_fn(|k| (p[k] + q[k]) / 2.0) };
                let (ea, eb) = (mid(&quad[0], &quad[1]), mid(&quad[2], &quad[3]));
                if (0..3).all(|k| quad[0][k] == quad[1][k]) {
                    continue; // original masked zero quad (parent change)
                }
                // the original runs newest -> oldest: its first node is our b, its second our a
                let seg = segs
                    .iter()
                    .find(|s| {
                        let a = pos(s.a);
                        let b: [f64; 3] = std::array::from_fn(|k| 2.0 * s.transform[k] - a[k]);
                        (0..3).all(|k| (a[k] - eb[k]).abs() < 1e-4 && (b[k] - ea[k]).abs() < 1e-4)
                    })
                    .unwrap_or_else(|| panic!("frame {f}: original segment without a viewer segment"));
                let (ua, ub) = seg.uv.unwrap();
                segs_n += 1;
                for (orient, worst) in [(flags, &mut worst_new), ([false; 3], &mut worst_old)] {
                    let mut t = seg.transform;
                    let mut fl = [blend];
                    super::orient(orient, ua, ub, &mut t, &mut fl);
                    // logical corners: original v0 (our b, +up), v1 (b, -up), v2 (a, +up), v3 (a, -up)
                    for (k, (x, y)) in [(0.5, 0.5), (0.5, -0.5), (-0.5, 0.5), (-0.5, -0.5)].into_iter().enumerate() {
                        let want = (quad[k][4] * blend[0] + blend[2], quad[k][5] * blend[1] + blend[3]);
                        let (p0, _) = corner(&seg.transform, blend, x, y);
                        let (p, tex) = [(-0.5, 0.5), (-0.5, -0.5), (0.5, 0.5), (0.5, -0.5)]
                            .into_iter()
                            .map(|(a, b)| corner(&t, fl[0], a, b))
                            .min_by(|l, r| {
                                let d = |p: &[f64; 3]| (0..3).map(|i| (p[i] - p0[i]).powi(2)).sum::<f64>();
                                d(&l.0).total_cmp(&d(&r.0))
                            })
                            .unwrap();
                        worst_geo = worst_geo.max((0..3).map(|i| (p[i] - p0[i]).abs()).fold(0.0, f64::max));
                        *worst = worst.max((tex.0 - want.0).abs()).max((tex.1 - want.1).abs());
                    }
                }
            }
        }
        println!("enchant ribbon UV: {segs_n} segments; max |texcoord - original| oriented {worst_new:.3e}, former {worst_old:.3e}; oriented corners vs former corners max {worst_geo:.3e}");
        assert!(segs_n > 2000);
        assert!(worst_geo < 1e-5, "orientation moved a corner");
        assert!(worst_new < 1e-5, "oriented texcoords differ from the original packet");
        assert!(worst_old > 0.1, "the former path must differ (detects the fault)");
    }

    /// nodes oracle: the accepted Enchant Trail packet (enchant packets/trail.d12, D2RBN001: per frame the
    /// original mode-0 strip vertices and the per-point SoA stream). The viewer's node path on the same capture
    /// records (`ribbon_segments` chain -> `node_vertices`, `convert_rows` samples -> `pack_soa`) must give
    /// the packet: every segment's four vertices (position, uv) in the packet order and every SoA field.
    /// The fixture contains every input row for renderer 0 of layer 4.
    #[test]
    #[ignore = "reads the enchant artifacts and the lane fixture"]
    fn enchant_trail_nodes_equal_the_original_packet() {
        use super::super::live_particles::{convert_rows, ribbon_segments, ConversionConfig, InputRow};
        let path = std::env::var("ENCHANT_ROWS").map(PathBuf::from).unwrap_or_else(|_| repo().join("S/enchant1166/rib/trail120-rows.json"));
        let fx: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let pk = std::fs::read(repo().join("artifacts/synchronous-sorc101/enchant120/packets/trail.d12")).unwrap();
        assert_eq!(&pk[..8], b"D2RBN001");
        let rd_u = |o: usize| u32::from_le_bytes(pk[o..o + 4].try_into().unwrap());
        let rd_f = |o: usize| f32::from_le_bytes(pk[o..o + 4].try_into().unwrap()) as f64;
        let eye: [f64; 3] = std::array::from_fn(|i| fx["camera"][i].as_f64().unwrap());
        let flags = [0, 1, 2].map(|i| fx["kernelFlags"][i].as_u64().unwrap() != 0);
        let names: Vec<String> = fx["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
        let c = ConversionConfig { layer: 4, renderer: 0, particle: 0, atlas: None, mode: 0, size2d: false, screen_size2d: false, screen_aligned: false, plane5: false, mesh: true, displacement: false, axis_camera: false, default_billboard: false, default_mesh: false, water_tint: None };
        let (count, mut o) = (rd_u(8) as usize, 16usize);
        let (mut segs_n, mut joins, mut worst_pos, mut worst_uv, mut worst_quad, mut soa_points, mut soa_bytes_off) = (0usize, 0usize, 0f64, 0f64, 0f64, 0usize, 0usize);
        let mut worst_field = [0f64; 18];
        for f in 0..count {
            let (pts, nv, nb) = (rd_u(o) as usize, rd_u(o + 4) as usize, rd_u(o + 8) as usize);
            o += 12;
            let verts: Vec<[f64; 6]> = (0..nv).map(|i| std::array::from_fn(|k| rd_f(o + 24 * i + 4 * k))).collect();
            let soa = &pk[o + 24 * nv..o + 24 * nv + nb];
            o += 24 * nv + nb;
            if pts == 0 {
                continue;
            }
            let recs = fx["frames"][f].as_array().unwrap();
            assert_eq!(recs.len(), pts, "frame {f} point count");
            assert_eq!(nb, 256 * pts, "frame {f} SoA bytes");
            let rows: Vec<Vec<InputRow>> = recs
                .iter()
                .map(|r| {
                    r[2].as_array()
                        .unwrap()
                        .iter()
                        .map(|w| InputRow { renderer: Some(0), semantic: w[0].as_u64().unwrap(), name: &names[w[1].as_u64().unwrap() as usize], resolved: true, words: std::array::from_fn(|k| w[2 + k].as_u64().unwrap() as u32) })
                        .collect()
                })
                .collect();
            let points: Vec<_> = recs.iter().zip(&rows).map(|(r, rw)| (r[0].as_u64().unwrap(), r[1].as_u64().unwrap(), &rw[..])).collect();
            // packet order: parent ascending, selfId descending (newest first)
            let mut order: Vec<usize> = (0..pts).collect();
            order.sort_by_key(|&i| (points[i].1, std::cmp::Reverse(points[i].0)));
            let place: std::collections::BTreeMap<usize, usize> = order.iter().enumerate().map(|(k, &i)| (i, k)).collect();
            // SoA: every point's own sample in the packet order
            let samples: Vec<Vec<u8>> = order
                .iter()
                .map(|&i| {
                    let own: Vec<InputRow> = rows[i].iter().filter(|r| r.semantic != 9 && r.semantic != 10).copied().collect();
                    convert_rows(&c, &own).unwrap().0[48..304].to_vec()
                })
                .collect();
            let ours = pack_soa(&samples.iter().map(|s| &s[..]).collect::<Vec<_>>());
            soa_points += pts;
            for (fi, (off, size)) in SOA.into_iter().enumerate() {
                let (a, b) = (&ours[off * pts..off * pts + size * pts], &soa[off * pts..off * pts + size * pts]);
                soa_bytes_off += a.iter().zip(b).filter(|(x, y)| x != y).count();
                for k in (0..a.len()).step_by(4) {
                    let d = (f32::from_le_bytes(a[k..k + 4].try_into().unwrap()) as f64 - f32::from_le_bytes(b[k..k + 4].try_into().unwrap()) as f64).abs();
                    worst_field[fi] = worst_field[fi].max(d);
                }
            }
            // vertices
            let (segs, _) = ribbon_segments(&points, 0, 0, eye).unwrap();
            let node = |i: usize| node_inputs(&rows[i], 0);
            let mut by_newer = std::collections::BTreeMap::<usize, [[f64; 5]; 4]>::new();
            for s in &segs {
                let v = node_vertices(&node, s, 0, eye, flags).unwrap();
                let k = place[&s.chain[2]];
                assert_eq!(place[&s.chain[1]], k + 1, "frame {f}: the older node follows the newer in the packet");
                let quad = &verts[4 * k..4 * k + 4];
                segs_n += 1;
                for (ours, want) in v.iter().zip(quad) {
                    worst_pos = worst_pos.max((0..3).map(|i| (ours[i] - want[i]).abs()).fold(0.0, f64::max));
                    worst_uv = worst_uv.max((ours[3] - want[4]).abs()).max((ours[4] - want[5]).abs());
                }
                by_newer.insert(s.chain[2], v);
            }
            // a segment's older node is the newer node of the segment before it in the chain: same two vertices
            for s in &segs {
                if let (Some(v), Some(pv)) = (by_newer.get(&s.chain[2]), by_newer.get(&s.chain[1])) {
                    joins += 1;
                    for (x, y) in [(2, 0), (3, 1)] {
                        worst_quad = worst_quad.max((0..5).map(|i| (v[x][i] - pv[y][i]).abs()).fold(0.0, f64::max));
                    }
                }
            }
        }
        println!("enchant nodes: {segs_n} segments; max |position - packet| {worst_pos:.3e}, max |uv - packet| {worst_uv:.3e}; {joins} joins, max gap between neighbours {worst_quad:.3e}; SoA {soa_points} points, bytes differing {soa_bytes_off}, per field max {worst_field:.1?}");
        assert!(segs_n > 2000 && joins > 1900);
        assert!(worst_pos < 2e-6, "node vertices differ from the original packet");
        assert!(worst_uv < 1e-6, "node uvs differ from the original packet");
        assert_eq!(worst_quad, 0.0, "neighbouring segments must share their node vertices");
        assert!(worst_field.iter().all(|&d| d < 1e-6), "SoA fields differ from the original packet");
    }

    // As in native_particles::native_records, effect.json includes omitted Standard meshes. Match the loaded
    // draws by original part, using the row position only for legacy records without a part.
    fn cast_scene_rows<'a>(key: &str, rows: &'a [serde_json::Value], parts: impl Iterator<Item = u32>) -> Result<Vec<&'a serde_json::Value>, String> {
        let by_part: std::collections::BTreeMap<_, _> = rows.iter().filter_map(|row| row["part"].as_u64().map(|part| (part, row))).collect();
        parts.enumerate().map(|(i, part)| {
            by_part.get(&u64::from(part)).copied()
                .or_else(|| rows.get(i).filter(|row| row["part"].is_null()))
                .ok_or_else(|| format!("{key} draw {i}: missing metadata for part {part}"))
        }).collect()
    }

    #[test]
    fn cast_scene_rows_match_original_parts() {
        let rows = serde_json::json!([{"part": 0}, {"part": 5, "ribbon": true}, {"part": 2, "layer": 3}]);
        let rows = rows.as_array().unwrap();
        let draws = cast_scene_rows("test", rows, [2, 5].into_iter()).unwrap();
        assert_eq!(draws, [&rows[2], &rows[1]]);
        assert!(cast_scene_rows("test", rows, [1].into_iter()).is_err());
        let legacy = [serde_json::json!({"ribbon": true})];
        assert_eq!(cast_scene_rows("test", &legacy, [7].into_iter()).unwrap(), [&legacy[0]]);
    }

    /// The viewer's cast pack (same cache and game source environment as the viewer: `Cache::from_env`, run with
    /// the hold script's D2R_PREPARED_DIR to convert it before a GPU hold): the Enchant overlay bundle carries the
    /// original ribbon pair on its 80 Trail slots and the 110 Sparks capsule records are no longer withheld.
    #[test]
    #[ignore = "packs the installed programs into the prepared cache of the environment"]
    fn cast_pack_carries_the_ribbon_pair_and_the_sparks() -> Result<(), String> {
        use super::super::cast::{admitted, CastSorc};
        let cache = d2r_assets::prepared::Cache::from_env().unwrap().expect("preparation on");
        let source = d2r_assets::prepared::source_or(vec![repo().join(".local/extracted")]);
        let entry = cache.ensure(&CastSorc(admitted()), source.as_ref()).unwrap();
        println!("enchant cast pack: {}", entry.dir.display());
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let (mut seen, mut pairs, mut ribbons) = (false, std::collections::BTreeMap::<String, usize>::new(), 0usize);
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            let e = crate::map_particles::ParticleEffect::load(source, &bundle, &entry.dir).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&crate::map_particles::pack::read_file(&bundle.join("effect.json")).unwrap()).unwrap();
            let rows = json["records"].as_array().unwrap();
            let recs = cast_scene_rows(key, rows, e.records.iter().map(|rec| rec.part))?;
            let rib: Vec<usize> = recs.iter().enumerate().filter(|(_, x)| x["ribbon"] == true).map(|(i, _)| i).collect();
            assert_eq!(rib.len(), rows.iter().filter(|x| x["ribbon"] == true).count(), "{key}: every ribbon must have a draw");
            assert_eq!(e.geometry.len(), recs.len(), "{key}: geometry per draw");
            let node = rib.iter().filter(|&&i| node_record(&e.records[i])).count();
            let deform = rib.iter().filter(|&&i| deform_record(&e.records[i])).count();
            ribbons += rib.len();
            if !rib.is_empty() {
                pairs.insert(format!("{key}: {node} of {} ribbon slots with the original pair ({deform} CorrectDeformation, UV_MODE 1)", rib.len()), 0);
            }
            for &i in rib.iter().filter(|&&i| node_record(&e.records[i])) {
                let want: Vec<u8> = [0u32, 1, 2, 2, 1, 3].into_iter().flat_map(|x| x.to_le_bytes()).collect();
                assert_eq!(&e.geometry[i].1[..], &want[..], "{key} record {i}: node quad in the original vertex order");
            }
            if key.ends_with("castice_cast_2") {
                assert_eq!((node, deform), (rib.len(), rib.len()), "fx_ice_cast_2: every ribbon slot on the UV_MODE 1 pair");
            }
            if source.eq_ignore_ascii_case(PROGRAM) {
                seen = true;
                let sparks = recs.iter().filter(|x| x["layer"] == 3).count();
                assert_eq!(sparks, rows.iter().filter(|x| x["layer"] == 3).count(), "{key}: every Spark must have a draw");
                println!("enchant Enchant bundle {key}: {} records, {} Trail slots ({node} original pair), {sparks} Sparks records, withheld {}", recs.len(), rib.len(), json["withheld1121"].as_array().map_or(0, |w| w.len()));
                assert_eq!((rib.len(), node), (80, 80));
                assert!(sparks >= 110, "Sparks slots: 110 before the sampled variant slots of cast entry 21 (varcov), 112 with them");
                assert!(json["withheld1121"].is_null());
                assert!(rib.iter().all(|&i| e.records[i].billboard()));
                // Sparks colour: the live configs of the 110 Sparks records take the Diffuse.Color rule, and the draw
                // data of a capsule carries the sample colour at stream offset 64 and the quad count 0 (word 32).
                let program = EffectProgram::bind(&read(PROGRAM)).unwrap();
                let (configs, _) = super::super::native_particles::native_records(&program, &e).unwrap();
                assert_eq!(configs.len(), recs.len(), "{key}: live config per draw");
                let sparks_at: Vec<usize> = recs.iter().enumerate().filter(|(_, x)| x["layer"] == 3).map(|(i, _)| i).collect();
                println!("enchant Sparks records: feature set {:?}, {} of {} live configs with the Diffuse.Color rule", recs[sparks_at[0]]["featureSetPath"], sparks_at.iter().filter(|&&i| configs[i].default_billboard).count(), sparks_at.len());
                assert!(sparks_at.iter().all(|&i| configs[i].default_billboard && configs[i].mode == 4 && configs[i].axis_camera));
                let mut sample = [0u8; 308];
                for (k, v) in [0f32, 0., 5., 1., 0.25, 0.25, 1., 0., 0., 0., 0., 1.].iter().enumerate() {
                    sample[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
                for (k, v) in [1f32, 0.5387294, 0.0750353, 0.75].iter().enumerate() {
                    sample[48 + 64 + k * 4..48 + 68 + k * 4].copy_from_slice(&v.to_le_bytes());
                }
                sample[304] = 1;
                let axis: Vec<u8> = [0f32, 1., 0.].iter().flat_map(|x| x.to_le_bytes()).collect();
                let fr = super::super::ParticleFrame { sample, side: super::super::shared_side([("axis-camera.d12", axis)]) };
                let unit: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
                let (cb, stream) = super::super::export_frame(&e.records[sparks_at[0]], &fr, &unit, &unit, &unit).unwrap();
                let w = |i: usize| u32::from_le_bytes(cb[512 + 4 * i..516 + 4 * i].try_into().unwrap());
                let colour: [f32; 4] = std::array::from_fn(|k| f32::from_le_bytes(stream[64 + 4 * k..68 + 4 * k].try_into().unwrap()));
                println!("enchant Sparks draw data: words 30 / 31 / 32 = {} / {} / {}, colour word 66 = {} (x 16 = stream offset), stream colour {colour:?}", w(30), w(31), w(32), w(66));
                assert_eq!((w(30), w(31), w(32), w(66)), (0, 1, capsule_quad_count(), 4));
                assert_eq!(colour, [1.0, 0.5387294, 0.0750353, 0.75]);
            }
        }
        for k in pairs.keys() {
            println!("enchant pack: {k}");
        }
        println!("enchant pack: {ribbons} ribbon slots in the cast pack");
        assert!(seen, "the cast pack has the Enchant overlay bundle");
        Ok(())
    }

    /// CPU only (hold h5 follow-up): every (VS, PS) pair of the cast bundles that carry ribbon slots goes through the
    /// scene's controlled preparation (`prepare_pairs`, in-process translation, pair cache off): the original
    /// ribbon pairs of the node records translate and validate, none is refused, and the time is printed.
    #[test]
    #[ignore = "reads the cast pack of the prepared cache of the environment"]
    fn cast_pack_ribbon_pairs_prepare() {
        use super::super::cast::{admitted, CastSorc};
        let cache = d2r_assets::prepared::Cache::from_env().unwrap().expect("preparation on");
        let source = d2r_assets::prepared::source_or(vec![repo().join(".local/extracted")]);
        let entry = cache.ensure(&CastSorc(admitted()), source.as_ref()).unwrap();
        let report: Vec<serde_json::Value> = serde_json::from_slice(&entry.read("cast-report.json").unwrap()).unwrap();
        let mut effects = std::collections::BTreeMap::new();
        let mut node_pairs = std::collections::BTreeSet::new();
        for r in report.iter().filter(|r| r["refused"].is_null()) {
            let (Some(key), Some(source)) = (r["key"].as_str(), r["source"].as_str()) else { continue };
            let e = crate::map_particles::ParticleEffect::load(source, &entry.dir.join("bundles").join(format!("fx-{key}")), &entry.dir).unwrap();
            let before = node_pairs.len();
            node_pairs.extend(e.records.iter().filter(|r| node_record(r)).map(|r| (r.vs.2.clone(), r.ps.2.clone())));
            if node_pairs.len() > before || source.eq_ignore_ascii_case(PROGRAM) {
                effects.insert(key.to_string(), e);
            }
        }
        let catalogue = crate::map_particles::Catalogue { effects };
        let started = std::time::Instant::now();
        let (pairs, of_record, receipt) = super::super::particle_gpu::prepare_pairs(&catalogue, &repo()).unwrap();
        let withheld = receipt["pairs"].as_array().unwrap().iter().filter(|r| r["withheld"] == true).count();
        println!(
            "enchant pairs: {} bundles, {} records, {} pairs prepared ({} original ribbon pairs of node records), {withheld} withheld, {:.1} s",
            catalogue.effects.len(),
            of_record.len(),
            pairs.len(),
            node_pairs.len(),
            started.elapsed().as_secs_f64()
        );
        assert_eq!(withheld, 0);
        for (key, e) in &catalogue.effects {
            for (r, rec) in e.records.iter().enumerate().filter(|(_, r)| node_record(r)) {
                let p = &pairs[of_record[&(key.clone(), r)]];
                assert!(p.billboard && matches!(p.validated, Some(Ok(()))), "{key} record {r}: the original ribbon pair is prepared and validated");
            }
        }
    }

    /// The colour rule's selection, and the sample of one capsule particle with and without it: the simulation's
    /// `Diffuse.Color` at raw 64 with the rule, the Uber default 1, 1, 1, 1 without; the fade at raw 152 both ways.
    #[test]
    fn capsule_colour_rule() {
        use super::super::live_particles::{convert_rows, ConversionConfig, InputRow};
        assert!(capsule_color_rule(Some("Library/PopcornFXCore/Materials/Default_Billboard.pkma"), 4, 1));
        assert!(!capsule_color_rule(Some("Library/PopcornFXCore/Materials/Default_Billboard.pkma"), 2, 1), "mode 2: the 168 rule's own selection");
        assert!(!capsule_color_rule(Some("Library/PopcornFXCore/Materials/Default_Billboard.pkma"), 4, 0), "no Diffuse: no Diffuse.Color input");
        assert!(!capsule_color_rule(Some("Library/D2R/Materials/Uber_Billboard.pkma"), 4, 1));
        assert!(!capsule_color_rule(None, 4, 1));
        let w = |v: [f32; 4]| v.map(f32::to_bits);
        let colour = [1.0f32, 0.5387294, 0.0750353, 0.75];
        let row = |semantic: u64, name: &'static str, v: [f32; 4]| InputRow { renderer: Some(0), semantic, name, resolved: true, words: w(v) };
        let rows = [row(0, "", [1., 2., 3., 0.]), row(1, "", [0.25, 0., 0., 0.]), row(4, "", [0., 1., 0., 0.]), row(u64::MAX, "Diffuse.Color", colour), row(u64::MAX, "MonsterFade.Fade", [0.5, 0., 0., 0.])];
        let config = |default_billboard: bool| ConversionConfig { layer: 3, renderer: 0, particle: 0, atlas: None, mode: 4, size2d: false, screen_size2d: false, screen_aligned: false, plane5: false, mesh: false, displacement: false, axis_camera: true, default_billboard, default_mesh: false, water_tint: None };
        let f = |s: &[u8], at: usize| f32::from_le_bytes(s[at..at + 4].try_into().unwrap());
        let (on, side) = convert_rows(&config(true), &rows).unwrap();
        let (off, _) = convert_rows(&config(false), &rows).unwrap();
        assert_eq!(std::array::from_fn::<f32, 4, _>(|k| f(&on, 48 + 64 + 4 * k)), colour);
        assert_eq!(std::array::from_fn::<f32, 4, _>(|k| f(&off, 48 + 64 + 4 * k)), [1.0; 4]);
        assert_eq!([f(&on, 48 + 152), f(&off, 48 + 152)], [0.5, 0.5]);
        assert_eq!(on[304], 1);
        assert!(side.iter().any(|(n, _)| *n == "axis-camera.d12"));
    }

    /// Root 23:28: "Print the per-particle colour the simulation gives against what the draw receives". The Enchant
    /// Sparks layer (3) under the probe settings of the enchant captures, 180 frames: every live Sparks particle's
    /// `Diffuse.Color` input against raw 64 of its sample without the rule (the former draw: 1, 1, 1, 1) and with it.
    #[test]
    #[ignore = "reads the installed vfx_enchant.particles"]
    fn sparks_colour_reaches_the_sample() {
        use super::super::live_particles::{convert, ConversionConfig};
        let program = Arc::new(EffectProgram::bind(&read(PROGRAM)).unwrap());
        let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
        let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
        inst.set_update_context(UpdateContext::Update);
        let plans = capture::plan(&program).unwrap();
        let f = |s: &[u8], at: usize| f32::from_le_bytes(s[at..at + 4].try_into().unwrap());
        let (mut n, mut printed, mut lo, mut hi, mut fades, mut renderer) = (0usize, 0usize, [f32::MAX; 4], [f32::MIN; 4], [f32::MAX, f32::MIN], None);
        for frame in 0..180u64 {
            inst.tick_frame(1.0 / 60.0).unwrap();
            let j: serde_json::Value = serde_json::from_str(&inst.frame_json(&plans, frame, 256)).unwrap();
            for (k, p) in j["layers"][3]["particles"].as_array().unwrap().iter().enumerate() {
                let inputs = p["inputs"].as_array().unwrap();
                let Some(c) = inputs.iter().find(|i| i["name"] == "Diffuse.Color") else { continue };
                assert_eq!(c["resolved"], true, "frame {frame} particle {k}: Diffuse.Color resolved");
                let ri = c["renderer"].as_u64().unwrap();
                renderer = Some(ri);
                let sim: [f32; 4] = std::array::from_fn(|x| word(&c["words"][x]));
                let fade = inputs.iter().find(|i| i["name"] == "MonsterFade.Fade" && i["renderer"] == ri).map(|i| word(&i["words"][0]));
                let config = |default_billboard: bool| ConversionConfig { layer: 3, renderer: ri, particle: k, atlas: None, mode: 4, size2d: false, screen_size2d: false, screen_aligned: false, plane5: false, mesh: false, displacement: false, axis_camera: true, default_billboard, default_mesh: false, water_tint: None };
                let (on, _) = convert(&config(true), &j).unwrap();
                let (off, _) = convert(&config(false), &j).unwrap();
                let got_on: [f32; 4] = std::array::from_fn(|x| f(&on, 48 + 64 + 4 * x));
                let got_off: [f32; 4] = std::array::from_fn(|x| f(&off, 48 + 64 + 4 * x));
                if off[304] == 0 {
                    continue; // an input of this particle is unresolved: the record is not drawn this frame
                }
                n += 1;
                assert_eq!(got_on, sim, "frame {frame} particle {k}: the sample carries the simulation colour");
                assert_eq!(got_off, [1.0; 4], "frame {frame} particle {k}: the former sample colour");
                assert_eq!(Some(f(&on, 48 + 152)), fade, "frame {frame} particle {k}: fade");
                for x in 0..4 {
                    lo[x] = lo[x].min(sim[x]);
                    hi[x] = hi[x].max(sim[x]);
                }
                if let Some(v) = fade {
                    fades = [fades[0].min(v), fades[1].max(v)];
                }
                if printed < 8 && (n == 1 || n % 97 == 0) {
                    printed += 1;
                    println!("enchant Sparks frame {frame} particle {k}: simulation Diffuse.Color {sim:?} fade {fade:?} | former draw colour {got_off:?} | draw colour with the rule {got_on:?}");
                }
            }
        }
        let ri = renderer.expect("the Sparks layer has a Diffuse.Color input");
        let props = super::super::native_particles::renderer_properties(&program, 3, ri).unwrap();
        let num = |k: &str| props.get(k).copied();
        println!(
            "enchant Sparks renderer 3/{ri}: BillboardingMode {:?} Diffuse {:?} MonsterFade {:?} Transparent {:?} Transparent.Type {:?} Emissive {:?}",
            num("General.BillboardingMode"), num("Diffuse"), num("MonsterFade"), num("Transparent"), num("Transparent.Type"), num("Emissive")
        );
        println!("enchant Sparks: {n} drawn particle samples in 180 frames; simulation Diffuse.Color min {lo:?} max {hi:?}; fade {fades:?}; former draw colour [1, 1, 1, 1] on every one");
        assert!(n > 0);
        assert_eq!(num("General.BillboardingMode"), Some(4));
        assert!(capsule_color_rule(Some("Default_Billboard.pkma"), 4, num("Diffuse").unwrap_or(0)));
    }

    #[test]
    fn soa_and_vertex_order() {
        // SoA: field `off` of point i at off * n + i * size
        let (mut p0, mut p1) = ([0u8; 256], [0u8; 256]);
        for (off, size) in SOA {
            p0[off..off + size].fill(off as u8);
            p1[off..off + size].fill(off as u8 ^ 0xff);
        }
        let s = pack_soa(&[&p0, &p1]);
        assert_eq!(s.len(), super::super::STREAM);
        for (off, size) in SOA {
            assert!(s[2 * off..2 * off + size].iter().all(|&b| b == off as u8) && s[2 * off + size..2 * off + 2 * size].iter().all(|&b| b == off as u8 ^ 0xff), "field {off}");
        }
        // material words: native SourceRibbonMaterial(m, 2)
        let mut nodes = Vec::new();
        nodes.extend_from_slice(&p0);
        nodes.extend_from_slice(&p1);
        for k in 0..20 {
            nodes.extend_from_slice(&(k as f32).to_le_bytes());
        }
        for k in 0..4 {
            nodes.extend_from_slice(&(100.0 + k as f32).to_le_bytes());
        }
        let (mut cb, mut stream) = (vec![0u8; super::super::BANK], vec![0u8; super::super::STREAM]);
        export_nodes(&nodes, &mut cb, &mut stream).unwrap();
        assert_eq!(stream, s);
        let w = |i: usize| u32::from_le_bytes(cb[512 + 4 * i..516 + 4 * i].try_into().unwrap());
        assert_eq!([w(30), w(31), w(32), w(36), w(39), w(40), w(41), w(54), w(56), w(58), w(59), w(60), w(66), w(67), w(68), w(69)], [1, 2, 2, 10, 16, 24, 26, 288, 480, 496, 28, 336, 8, 320, 312, 304]);
        // draw vertices: the original order (indices (0, 1, 2, 2, 1, 3) of node_geometry), coefficients at the
        // tangent, the quad's ratios at the colour
        let fr = super::super::ParticleFrame { sample: [0; 308], side: super::super::shared_side([(NODES, nodes.clone())]) };
        let vb = node_vb(&fr).unwrap();
        let x = |k: usize| f32::from_le_bytes(vb[76 * k..76 * k + 4].try_into().unwrap());
        assert_eq!([x(0), x(1), x(2), x(3)], [0.0, 5.0, 10.0, 15.0]);
        let u = |k: usize, at: usize| f32::from_le_bytes(vb[76 * k + at..76 * k + at + 4].try_into().unwrap());
        assert_eq!([u(0, 44), u(0, 48), u(0, 52), u(3, 44), u(3, 12)], [3.0, 4.0, 3.0, 18.0, 1.0]);
        assert_eq!([u(0, 28), u(2, 32), u(3, 36), u(1, 40)], [100.0, 101.0, 102.0, 103.0]);
        // the four vertices lie on one line with equal steps: x = y = 1
        assert_eq!([u(0, 60), u(1, 60), u(1, 72), u(2, 64), u(2, 68), u(3, 72)], [1.0; 6]);
    }

    /// The coefficient kernel's eight two-point controls (source U 0.125 then 0.75) and the ratio records of a
    /// trapezoid; the node quad's shared geometry in the original corner order.
    #[test]
    fn affine_ratios_and_node_geometry() {
        let table: [([u8; 3], [f32; 4]); 8] = [
            ([0, 0, 0], [0.625, 1.0, 0.125, 0.0]),
            ([0, 0, 1], [1.0, -0.625, 0.0, 0.875]),
            ([0, 1, 0], [0.625, -1.0, 0.125, 1.0]),
            ([0, 1, 1], [1.0, 0.625, 0.0, 0.125]),
            ([1, 0, 0], [-0.625, 1.0, 0.875, 0.0]),
            ([1, 0, 1], [-1.0, -0.625, 1.0, 0.875]),
            ([1, 1, 0], [-0.625, -1.0, 0.875, 1.0]),
            ([1, 1, 1], [-1.0, 0.625, 1.0, 0.125]),
        ];
        for (f, want) in table {
            assert_eq!(affine(f.map(|x| x != 0), 0.125, 0.75), want, "flags {f:?}");
        }
        // c = 0: uv = corner * C.xy + C.zw is the float2 kernel at the four corners (node 0 = corner x 0)
        for f in [[false, false, false], [true, false, false], [false, true, false], [true, true, false]] {
            let c = affine(f, 0.125, 0.75);
            for (k, (x, y)) in [(-0.5, 0.5), (-0.5, -0.5), (0.5, 0.5), (0.5, -0.5)].into_iter().enumerate() {
                let (u, v) = kernel_uv(f, 0.125, 0.75, x, y);
                let corner = [(k / 2) as f32, (k % 2) as f32];
                assert_eq!([(corner[0] * c[0] + c[2]) as f64, (corner[1] * c[1] + c[3]) as f64], [u, v], "flags {f:?} corner {k}");
            }
        }
        // p0, p1 = newer node (width 2), p2, p3 = older node (width 4), edges p0-p2 length 4 and p1-p3 length 4.472
        let r = ratios(&[[0., 1., 0.], [0., -1., 0.], [4., 1., 0.], [4., -3., 0.]]);
        let (x, y) = (20f32.sqrt() / 4.0, 2.0f32);
        assert_eq!(r, [[1.; 4], [x, 1., 1., 1. / y], [1., y, 1. / x, 1.], [1.; 4]]);
    }

    /// CPU oracle of the cold casts (user 2026-11-20 22:38): the accepted packets of fx_ice_cast_1 (layer 10),
    /// fx_ice_cast_3 (layer 5) and fx_ice_cast_2 (layer 4, float2 and deformed D2RBN002), each the original mode-1
    /// kernel output on its ids capture. The viewer's node path on the same capture records must give the packet:
    /// positions, UVs (or coefficients and ratios), and neighbours sharing their node vertices exactly.
    /// Each cold cast has its own set of captured input rows.
    #[test]
    #[ignore = "reads the accepted cold cast packets and the lane fixtures"]
    fn cold_cast_nodes_equal_the_original_packets() {
        use super::super::live_particles::{ribbon_segments, InputRow};
        let mut total = 0usize;
        for (rows_file, packet, deformed) in [
            ("S/enchant1166/rib/cast1-rows.json", "artifacts/ice-blast-worker/beta-correction14/ice-cast-mode1-native-outputs.d12", false),
            ("S/enchant1166/rib/cast3-rows.json", "artifacts/synchronous-ice/armor-ribbon-outputs/cast3-layer5-native-outputs.d12", false),
            ("S/enchant1166/rib/cast2-rows.json", "artifacts/synchronous-ice/armor-ribbon-outputs/cast2-layer4-native-outputs.d12", false),
            ("S/enchant1166/rib/cast2-rows.json", "artifacts/synchronous-ice/armor-ribbon-outputs/cast2-deformed-native-outputs.d12", true),
        ] {
            let fx: serde_json::Value = serde_json::from_slice(&std::fs::read(repo().join(rows_file)).unwrap()).unwrap();
            let pk = std::fs::read(repo().join(packet)).unwrap();
            assert_eq!(&pk[..8], if deformed { b"D2RBN002" } else { b"D2RBN001" });
            let rd_u = |o: usize| u32::from_le_bytes(pk[o..o + 4].try_into().unwrap());
            let rd_f = |o: usize| f32::from_le_bytes(pk[o..o + 4].try_into().unwrap()) as f64;
            let names: Vec<String> = fx["names"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
            let stride = if deformed { 48 } else { 24 };
            let (count, mut o) = (rd_u(8) as usize, 16usize);
            let (mut segs_n, mut joins, mut nonfinite, mut worst_pos, mut worst_uv, mut worst_quad, mut worst_aff, mut worst_rat) = (0usize, 0usize, 0usize, 0f64, 0f64, 0f64, 0f64, 0f64);
            for f in 0..count {
                let (pts, nv, nb) = (rd_u(o) as usize, rd_u(o + 4) as usize, rd_u(o + 8) as usize);
                o += 12;
                let verts: Vec<Vec<f64>> = (0..nv).map(|i| (0..stride / 4).map(|k| rd_f(o + stride * i + 4 * k)).collect()).collect();
                o += stride * nv + nb;
                let recs = fx["frames"][f].as_array().unwrap();
                assert_eq!(recs.len(), pts, "frame {f} point count");
                if pts < 2 {
                    continue;
                }
                let rows: Vec<Vec<InputRow>> = recs
                    .iter()
                    .map(|r| {
                        r[2].as_array()
                            .unwrap()
                            .iter()
                            .map(|w| InputRow { renderer: w[0].as_u64(), semantic: w[1].as_u64().unwrap(), name: &names[w[2].as_u64().unwrap() as usize], resolved: true, words: std::array::from_fn(|k| w[3 + k].as_u64().unwrap() as u32) })
                            .collect()
                    })
                    .collect();
                let points: Vec<_> = recs.iter().zip(&rows).map(|(r, rw)| (r[0].as_u64().unwrap(), r[1].as_u64().unwrap(), &rw[..])).collect();
                // packet order: parent ascending, selfId descending (newest first)
                let mut order: Vec<usize> = (0..pts).collect();
                order.sort_by_key(|&i| (points[i].1, std::cmp::Reverse(points[i].0)));
                let place: std::collections::BTreeMap<usize, usize> = order.iter().enumerate().map(|(k, &i)| (i, k)).collect();
                let (segs, _) = ribbon_segments(&points, 0, 1, [0.; 3]).unwrap();
                let node = |i: usize| node_inputs(&rows[i], 0);
                let mut by_newer = std::collections::BTreeMap::<usize, [[f64; 5]; 4]>::new();
                for s in &segs {
                    let Some(v) = node_vertices(&node, s, 1, [0.; 3], [false; 3]) else { continue };
                    let k = place[&s.chain[2]];
                    assert_eq!(place[&s.chain[1]], k + 1, "frame {f}: the older node follows the newer in the packet");
                    let quad = &verts[4 * k..4 * k + 4];
                    if quad.iter().any(|q| q[..3].iter().any(|x| !x.is_finite())) {
                        nonfinite += 1; // the original keeps its non-finite words (a node without a usable axis)
                        continue;
                    }
                    segs_n += 1;
                    for (ours, want) in v.iter().zip(quad) {
                        worst_pos = worst_pos.max((0..3).map(|i| (ours[i] - want[i]).abs()).fold(0.0, f64::max));
                        if !deformed {
                            worst_uv = worst_uv.max((ours[3] - want[4]).abs()).max((ours[4] - want[5]).abs());
                        }
                    }
                    if deformed {
                        let (ua, ub) = (node(s.chain[1]).unwrap().3.unwrap(), node(s.chain[2]).unwrap().3.unwrap());
                        let c = affine([false; 3], ub as f32, ua as f32);
                        let r = ratios(&std::array::from_fn(|x| std::array::from_fn(|i| v[x][i] as f32)));
                        for (x, want) in quad.iter().enumerate() {
                            for i in 0..4 {
                                worst_aff = worst_aff.max((c[i] as f64 - want[4 + i]).abs());
                                worst_rat = worst_rat.max((r[x][i] as f64 - want[8 + i]).abs() / want[8 + i].abs().max(1.0));
                            }
                        }
                    }
                    by_newer.insert(s.chain[2], v);
                }
                for s in &segs {
                    if let (Some(v), Some(pv)) = (by_newer.get(&s.chain[2]), by_newer.get(&s.chain[1])) {
                        joins += 1;
                        for (x, y) in [(2, 0), (3, 1)] {
                            worst_quad = worst_quad.max((0..3).map(|i| (v[x][i] - pv[y][i]).abs()).fold(0.0, f64::max));
                        }
                    }
                }
            }
            assert_eq!(o, pk.len());
            println!("enchant cold {packet}: {segs_n} segments ({nonfinite} skipped: non-finite in the packet); max |position - packet| {worst_pos:.3e}, max |uv - packet| {worst_uv:.3e}, coefficients {worst_aff:.3e}, ratios (relative) {worst_rat:.3e}; {joins} joins, max gap between neighbours {worst_quad:.3e}");
            assert!(segs_n > 1500 && joins > 1500);
            assert!(worst_pos < 2e-6, "node vertices differ from the original packet");
            assert!(worst_uv < 1e-6, "node uvs differ from the original packet");
            assert_eq!(worst_quad, 0.0, "neighbouring segments must share their node vertices");
            assert!(worst_aff < 1e-6 && worst_rat < 1e-3, "deformation streams differ from the original packet");
            total += segs_n;
        }
        println!("enchant cold: {total} segments in the four packets");
    }

    /// Ribbon renderers of the installed programs whose source kernel flags are not (0, 0, 0) (the records this
    /// change reaches with the default scope). ENCHANT_RIBSCAN = output file.
    #[test]
    #[ignore = "reads every installed .particles program"]
    fn scan_ribbon_uv_flags() {
        let base = repo().join(".local/extracted");
        let mut files = Vec::new();
        let mut stack = vec![base.join("data/hd/vfx/particles")];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("particles")) {
                    files.push(p.strip_prefix(&base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        files.sort();
        let (mut ribbons, mut flagged, mut lines) = (0usize, 0usize, Vec::new());
        for rel in &files {
            let Ok(program) = EffectProgram::bind(&read(rel)) else { continue };
            for li in 0..program.layers.len() {
                for ri in 0..16u64 {
                    let Ok(props) = super::super::native_particles::renderer_properties(&program, li, ri) else { break };
                    if props.get("GeometryRibbon").copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    ribbons += 1;
                    let f = ribbon_flags(&props);
                    let custom = props.contains_key("CustomTextureU");
                    if f.iter().any(|&x| x) {
                        flagged += 1;
                        lines.push(format!("{rel} layer {li} renderer {ri}: flags (FlipU {}, FlipV {}, Rotate {}), CustomTextureU {custom}", f[0] as u8, f[1] as u8, f[2] as u8));
                    }
                }
            }
        }
        let report = format!("enchant ribbon UV flags: {} programs, {ribbons} ribbon renderers, {flagged} with flags != (0, 0, 0):\n{}\n", files.len(), lines.join("\n"));
        println!("{report}");
        if let Ok(p) = std::env::var("ENCHANT_RIBSCAN") {
            std::fs::write(p, &report).unwrap();
        }
        assert!(lines.iter().any(|l| l.starts_with(PROGRAM)));
    }

    /// Census (prep review point 3, root 22:41): every ribbon renderer of the installed programs with the
    /// properties `ribbon_source` decides on. Written to ENCHANT_RIBCOVER when set.
    #[test]
    #[ignore = "reads every installed .particles program"]
    fn scan_ribbon_node_coverage() {
        let base = repo().join(".local/extracted");
        let mut files = Vec::new();
        let mut stack = vec![base.join("data/hd/vfx/particles")];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("particles")) {
                    files.push(p.strip_prefix(&base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        files.sort();
        let mut count = std::collections::BTreeMap::<String, usize>::new();
        let mut lines = Vec::new();
        for rel in &files {
            let Ok(program) = EffectProgram::bind(&read(rel)) else { continue };
            for li in 0..program.layers.len() {
                for ri in 0..16u64 {
                    let Ok(props) = super::super::native_particles::renderer_properties(&program, li, ri) else { break };
                    let on = |k: &str| props.get(k).copied().unwrap_or(0) != 0;
                    if !on("GeometryRibbon") {
                        continue;
                    }
                    let f = ribbon_flags(&props);
                    let mode = props.iter().find(|(k, _)| k.ends_with("BillboardingMode")).map_or(0, |(_, v)| *v);
                    let (deform, atlas, lit, custom) = (on("CorrectDeformation"), on("Atlas"), on("FastLit") || on("FullLit"), on("CustomTextureU"));
                    let class = if atlas {
                        "former quads: Atlas"
                    } else if deform && custom {
                        "node strip: CorrectDeformation (UV_MODE 1 pair)"
                    } else if deform {
                        "former quads: CorrectDeformation without CustomTextureU"
                    } else {
                        "node strip"
                    };
                    *count.entry(class.to_string()).or_default() += 1;
                    if lit {
                        *count.entry(format!("FastLit/FullLit property ({class})")).or_default() += 1;
                    }
                    if deform && !custom {
                        *count.entry("CorrectDeformation without CustomTextureU".to_string()).or_default() += 1;
                    }
                    if deform && f[2] {
                        *count.entry("CorrectDeformation with RotateTexture".to_string()).or_default() += 1;
                    }
                    if !custom && !deform && !atlas {
                        *count.entry("node strip without CustomTextureU (U 0 older .. 1 newer)".to_string()).or_default() += 1;
                    }
                    lines.push(format!("{rel} layer {li} renderer {ri}: {class}; mode {mode}, CustomTextureU {}, flags ({}, {}, {}), lit property {}", custom as u8, f[0] as u8, f[1] as u8, f[2] as u8, lit as u8));
                }
            }
        }
        let totals: Vec<String> = count.iter().map(|(k, v)| format!("{v} {k}")).collect();
        let report = format!("enchant ribbon node coverage: {} programs, {} ribbon renderers\n{}\n{}\n", files.len(), lines.len(), totals.join("\n"), lines.join("\n"));
        println!("{}", totals.join("\n"));
        for l in lines.iter().filter(|l| l.contains("/sorceress/") || l.contains("CorrectDeformation")) {
            println!("{l}");
        }
        if let Ok(p) = std::env::var("ENCHANT_RIBCOVER") {
            std::fs::write(p, &report).unwrap();
        }
        assert!(lines.iter().any(|l| l.starts_with(PROGRAM) && l.contains("node strip")));
    }

    #[test]
    fn edge_on_and_collinear_ribbon_sides_stay_unit_and_non_degenerate() {
        // Mode 0 head-on along the view ray: `node_side` alone collapses to zero,
        // while `segment_node_sides` produces unit side vectors orthogonal to the segment.
        let eye = [0.0, 0.0, -10.0];
        let lo = [0.0, 0.0, 0.0];
        let a = [0.0, 0.0, 1.0];
        let b = [0.0, 0.0, 2.0];
        let hi = [0.0, 0.0, 3.0];
        assert_eq!(node_side(0, hi, a, b, None, eye), [0.0; 3]);
        let (sb, sa) = segment_node_sides(0, lo, a, b, hi, None, None, eye);
        assert!((len_sq(sb) - 1.0).abs() < 1e-12 && (len_sq(sa) - 1.0).abs() < 1e-12);
        assert!((sb[2]).abs() < 1e-12 && (sa[2]).abs() < 1e-12);

        // Mode 1 moving vertically along its vertical axis: never collapses to zero width.
        let axis = Some([0.0, 1.0, 0.0]);
        let (sb1, sa1) = segment_node_sides(1, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 2.0, 0.0], [0.0, 3.0, 0.0], axis, axis, eye);
        assert!((len_sq(sb1) - 1.0).abs() < 1e-12 && (len_sq(sa1) - 1.0).abs() < 1e-12);
        assert!(sb1[1].abs() < 1e-12 && sa1[1].abs() < 1e-12);

        // Non-degenerate segment matches `node_side` bit-for-bit.
        let (sb_ok, sa_ok) = segment_node_sides(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.5, 0.0], [3.0, 1.0, 0.0], None, None, eye);
        assert_eq!(sb_ok, node_side(0, [3.0, 1.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.5, 0.0], None, eye));
        assert_eq!(sa_ok, node_side(0, [2.0, 0.5, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], None, eye));
    }
}
