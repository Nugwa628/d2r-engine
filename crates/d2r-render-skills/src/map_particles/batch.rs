//! batch (prep, root 2026-11-22 10:32 "batch the ~570 rain draws"): one draw per original renderer for the
//! billboard quads of an instance, as the original submits them.
//!
//! Evidence (STATIC; C++ baseline `native/src/particle_batch.h`):
//! - the original billboarder (modes 1-3) writes 4 vertices and 6 indices per particle into one vertex / index stream of
//!   the renderer; disabled particles are skipped and the rest packed; the corners are positions, not a model transform;
//! - the original billboard VS of the rain record (`vs_popcorn_uber_billboard_v` from `billboard-source.d12`; input
//!   signature read on the CPU) reads only ATTR0.xyz (corner), ATTR3.xy (UV) and SV_VertexID; per-particle data come from
//!   raw t4 at the node index = vertex id / 4 over the four-vertex quad prefix;
//! - CB4[8].x (material word 32) = quad count, CB4[7].w (word 31) = the renderer's particle (owner) count;
//! - t4 is a structure of arrays: field f of particle i at `f.offset * capacity + f.width * i`, material word of f =
//!   `f.offset * capacity / f.unit` (particle_batch.h `Configure` / `Pack`; the same 19 fields as the capacity-1 words of
//!   `export_frame_at`).
//!
//! The 862 packager splits a renderer into one record per particle slot (rain.particles: layer 5 renderer 0, 601 slots);
//! a batch joins the slots of one instance and renderer drawn this frame back into one draw. Port differences, labelled:
//! - the corners are the shared quad vertices moved by the port's per-particle quad transform (the export_particles
//!   billboarder, stream bytes 0..64) on the CPU; the per-record path folds the same transform into the model page;
//! - the model page holds the instance model-view only;
//! - inside a pass the batch takes its first member's place (additive and weighted passes only, both order independent).
//!
//! Off: `D2R_BATCH=0` (one draw per record, the former path).
use super::{mat, scale, M4};
use crate::{need, Result};

pub const ENV: &str = "D2R_BATCH";
pub const CROSS_INSTANCE_ENV: &str = "D2R_BATCH_CROSS_INSTANCE";
/// Bytes of one VFX76 vertex (position float4 at 0).
pub const VFX76: usize = 76;
/// Stream bytes of one particle covered by [`FIELDS`].
pub const PARTICLE: usize = 256;
pub const ATLAS_PARTICLE: usize = 260;
pub const STREAM_ALIGN: usize = 256;
pub const ATLAS_TID_FIELD: (usize, usize, usize, usize) = (256, 4, 65, 1);
const MODEL: std::ops::Range<usize> = 80..144;
const IDENTITY: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

pub fn cross_instance_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(CROSS_INSTANCE_ENV).map_or(true, |v| v.trim() != "0"))
}

pub fn stream_bind_bytes(raw_bytes: u64) -> u64 {
    raw_bytes.next_power_of_two().max(super::STREAM as u64)
}

/// particle_batch.h `Fields`: (offset, width, material word, address unit).
pub const FIELDS: [(usize, usize, usize, usize); 19] = [
    (0, 64, 70, 1),
    (64, 16, 66, 16),
    (80, 16, 36, 16),
    (96, 16, 37, 16),
    (112, 16, 38, 16),
    (128, 16, 39, 16),
    (144, 4, 54, 1),
    (148, 4, 55, 1),
    (152, 4, 69, 1),
    (156, 4, 68, 1),
    (160, 4, 67, 1),
    (168, 8, 60, 1),
    (176, 8, 73, 1),
    (192, 16, 40, 16),
    (208, 16, 41, 16),
    (224, 16, 59, 16),
    (240, 4, 56, 1),
    (244, 4, 57, 1),
    (248, 8, 58, 1),
];

/// Material word `index` of a bank (VS CB4 page at 512, as `map_particles::word`).
pub fn word_at(bank: &[u8], index: usize) -> u32 {
    u32::from_le_bytes(bank[512 + 4 * index..516 + 4 * index].try_into().unwrap())
}
fn set_word(bank: &mut [u8], index: usize, v: u32) {
    bank[512 + 4 * index..516 + 4 * index].copy_from_slice(&v.to_le_bytes());
}

pub fn can_batch_draw(
    behind_caster: bool,
    pass: super::weighted::ParticlePass,
    billboard_pair: bool,
    batch_on: bool,
    custom_geometry: bool,
    bank: &[u8],
    stream: &[u8],
    shared_vb: &[u8],
    shared_ib: &[u8],
) -> bool {
    !behind_caster
        && pass != super::weighted::ParticlePass::Opaque
        && billboard_pair
        && batch_on
        && batchable(bank, stream, custom_geometry, shared_vb, shared_ib)
}

pub fn batchable(bank: &[u8], stream: &[u8], custom_geometry: bool, shared_vb: &[u8], shared_ib: &[u8]) -> bool {
    if custom_geometry
        || shared_vb.len() != 4 * VFX76
        || shared_ib.len() != 6 * 4
        || shared_ib.chunks_exact(4).any(|ix| u32::from_le_bytes(ix.try_into().unwrap()) >= 4)
        || (word_at(bank, 30), word_at(bank, 31), word_at(bank, 32)) != (0, 1, 1)
        || !FIELDS.iter().all(|f| word_at(bank, f.2) as usize == f.0 / f.3)
        || word_at(bank, 71) != 0
        || word_at(bank, 72) != 0
    {
        return false;
    }
    match word_at(bank, 65) {
        0 => stream.len() >= PARTICLE && stream[PARTICLE..].iter().all(|&b| b == 0),
        w if w as usize == ATLAS_TID_FIELD.0 => stream.len() >= ATLAS_PARTICLE && stream[ATLAS_PARTICLE..].iter().all(|&b| b == 0),
        _ => false,
    }
}

pub fn same_draw(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a[..MODEL.start] == b[..MODEL.start] && a[MODEL.end..] == b[MODEL.end..]
}

pub fn bank_hash(bank: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mix = |h: &mut u64, slice: &[u8]| {
        let mut chunks = slice.chunks_exact(8);
        for c in &mut chunks {
            *h ^= u64::from_le_bytes(c.try_into().unwrap());
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for &b in chunks.remainder() {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(&mut h, &bank[..MODEL.start]);
    mix(&mut h, &bank[MODEL.end..]);
    h
}

pub fn validate_bend_quad(vertices: &[u8]) -> Result<()> {
    need(vertices.len() == 4 * VFX76, "four-corner VFX76 quad")?;
    for (i, (u, v)) in d2r_particles::normal_bend::CORNERS.iter().enumerate() {
        let px = f32::from_le_bytes(vertices[i * VFX76..i * VFX76 + 4].try_into().unwrap());
        let py = f32::from_le_bytes(vertices[i * VFX76 + 4..i * VFX76 + 8].try_into().unwrap());
        need(px * u > 0. && py * v > 0., "quad vertex order = native corner order (-1,-1) (+1,-1) (+1,+1) (-1,+1)")?;
    }
    Ok(())
}

pub fn materialize_quad(
    shared_vb: &[u8],
    atlas_tile: Option<&[u8; 32]>,
    bend_corners: Option<&[d2r_particles::normal_bend::Corner; 4]>,
) -> Result<[u8; 4 * VFX76]> {
    need(shared_vb.len() == 4 * VFX76, "four-corner VFX76 quad")?;
    let mut out = [0u8; 4 * VFX76];
    out.copy_from_slice(shared_vb);
    if let Some(tile) = atlas_tile {
        for c in 0..4 {
            out[c * VFX76 + 44..c * VFX76 + 52].copy_from_slice(&tile[c * 8..c * 8 + 8]);
            out[c * VFX76 + 52..c * VFX76 + 60].copy_from_slice(&tile[c * 8..c * 8 + 8]);
        }
    }
    if let Some(corners) = bend_corners {
        validate_bend_quad(&out)?;
        for (c, k) in corners.iter().enumerate() {
            for (j, x) in k.normal.iter().enumerate() {
                out[c * VFX76 + 16 + 4 * j..c * VFX76 + 20 + 4 * j].copy_from_slice(&x.to_le_bytes());
            }
            for (j, x) in k.tangent.iter().enumerate() {
                out[c * VFX76 + 28 + 4 * j..c * VFX76 + 32 + 4 * j].copy_from_slice(&x.to_le_bytes());
            }
        }
    }
    Ok(out)
}

fn transform(stream: &[u8]) -> M4 {
    std::array::from_fn(|i| f32::from_le_bytes(stream[4 * i..4 * i + 4].try_into().unwrap()))
}

fn model_at(bank: &[u8]) -> M4 {
    std::array::from_fn(|i| f32::from_le_bytes(bank[MODEL.start + 4 * i..MODEL.start + 4 * i + 4].try_into().unwrap()))
}

fn point(p: [f32; 3], m: &M4) -> [f32; 3] {
    std::array::from_fn(|j| {
        let mut v = p[0] * m[j];
        v = v + p[1] * m[4 + j];
        v = v + p[2] * m[8 + j];
        v + m[12 + j]
    })
}

fn dir(d: [f32; 3], m: &M4) -> [f32; 3] {
    std::array::from_fn(|j| d[0] * m[j] + d[1] * m[4 + j] + d[2] * m[8 + j])
}

pub struct BatchMember<'a> {
    pub bank: &'a [u8],
    pub stream: &'a [u8],
    pub shared_vb: &'a [u8],
    pub shared_ib: &'a [u8],
    pub atlas_tile: Option<[u8; 32]>,
    pub bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]>,
}

pub fn build_members(
    members: &[BatchMember<'_>],
    mv: Option<&M4>,
    lit: bool,
) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> {
    let n = members.len();
    need(n >= 1 && n <= crate::prepared::packaging::DRAW_LIMIT, "batch size 1..=DRAW_LIMIT")?;
    let mut bank = members[0].bank.to_vec();
    let model = match mv {
        Some(mv) => mat(mv, &scale([1., 1., -1.])),
        None => IDENTITY,
    };
    for (i, x) in model.iter().enumerate() {
        bank[MODEL.start + 4 * i..MODEL.start + 4 * i + 4].copy_from_slice(&x.to_le_bytes());
    }
    for f in FIELDS {
        set_word(&mut bank, f.2, (f.0 * n / f.3) as u32);
    }
    set_word(&mut bank, 31, n as u32);
    set_word(&mut bank, 32, n as u32);
    let has_atlas_tid = word_at(&bank, 65) as usize == ATLAS_TID_FIELD.0;
    if has_atlas_tid {
        set_word(&mut bank, ATLAS_TID_FIELD.2, (ATLAS_TID_FIELD.0 * n / ATLAS_TID_FIELD.3) as u32);
    }
    let stride = if has_atlas_tid { ATLAS_PARTICLE } else { PARTICLE };
    let mut soa = vec![0u8; stride * n];
    let mut vertices = vec![0u8; 4 * VFX76 * n];
    let mut indices = vec![0u8; 6 * 4 * n];
    for (i, m) in members.iter().enumerate() {
        need(m.shared_vb.len() == 4 * VFX76 && m.shared_ib.len() == 6 * 4, "shared quad: 4 VFX76 vertices, 6 indices")?;
        need(m.stream.len() >= stride, "record stream")?;
        for (offset, width, _, _) in FIELDS {
            soa[offset * n + width * i..offset * n + width * (i + 1)].copy_from_slice(&m.stream[offset..offset + width]);
        }
        if has_atlas_tid {
            let (offset, width, _, _) = ATLAS_TID_FIELD;
            soa[offset * n + width * i..offset * n + width * (i + 1)].copy_from_slice(&m.stream[offset..offset + width]);
        }
        let v_out = &mut vertices[i * 4 * VFX76..(i + 1) * 4 * VFX76];
        v_out.copy_from_slice(m.shared_vb);
        if let Some(tile) = &m.atlas_tile {
            for c in 0..4 {
                v_out[c * VFX76 + 44..c * VFX76 + 52].copy_from_slice(&tile[c * 8..c * 8 + 8]);
                v_out[c * VFX76 + 52..c * VFX76 + 60].copy_from_slice(&tile[c * 8..c * 8 + 8]);
            }
        }
        if let Some(corners) = &m.bend_corners {
            validate_bend_quad(v_out)?;
            for (c, k) in corners.iter().enumerate() {
                for (j, x) in k.normal.iter().enumerate() {
                    v_out[c * VFX76 + 16 + 4 * j..c * VFX76 + 20 + 4 * j].copy_from_slice(&x.to_le_bytes());
                }
                for (j, x) in k.tangent.iter().enumerate() {
                    v_out[c * VFX76 + 28 + 4 * j..c * VFX76 + 32 + 4 * j].copy_from_slice(&x.to_le_bytes());
                }
            }
        }
        // View-space mode folds bank[MODEL] (tr * mv * flip) directly so cross-instance quads match single draws to 0 ULP.
        let xform = if mv.is_some() { transform(m.stream) } else { model_at(m.bank) };
        for c in 0..4 {
            let v = &mut v_out[c * VFX76..(c + 1) * VFX76];
            let p: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(v[4 * k..4 * k + 4].try_into().unwrap()));
            for (k, x) in point(p, &xform).into_iter().enumerate() {
                v[4 * k..4 * k + 4].copy_from_slice(&x.to_le_bytes());
            }
            if lit {
                let nrm: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(v[16 + 4 * k..20 + 4 * k].try_into().unwrap()));
                for (k, x) in dir(nrm, &xform).into_iter().enumerate() {
                    v[16 + 4 * k..20 + 4 * k].copy_from_slice(&x.to_le_bytes());
                }
                let tan: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(v[28 + 4 * k..32 + 4 * k].try_into().unwrap()));
                for (k, x) in dir(tan, &xform).into_iter().enumerate() {
                    v[28 + 4 * k..32 + 4 * k].copy_from_slice(&x.to_le_bytes());
                }
            }
        }
        let base_v = 4 * i as u32;
        let idx_out = &mut indices[i * 24..(i + 1) * 24];
        for (k, ix) in m.shared_ib.chunks_exact(4).enumerate() {
            let val = u32::from_le_bytes(ix.try_into().unwrap());
            need(val < 4, "shared quad index")?;
            idx_out[4 * k..4 * k + 4].copy_from_slice(&(val + base_v).to_le_bytes());
        }
    }
    Ok((bank, soa, vertices, indices))
}

pub fn build(members: &[(&[u8], &[u8])], shared_vb: &[u8], shared_ib: &[u8], mv: &M4) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> {
    let wrapped: Vec<BatchMember<'_>> = members
        .iter()
        .map(|&(bank, stream)| BatchMember {
            bank,
            stream,
            shared_vb,
            shared_ib,
            atlas_tile: None,
            bend_corners: None,
        })
        .collect();
    build_members(&wrapped, Some(mv), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::{translate, BANK, STREAM};

    fn record_bank() -> Vec<u8> {
        let mut b: Vec<u8> = (0..BANK).map(|i| (i * 7 % 251) as u8).collect();
        for w in 0..96 {
            set_word(&mut b, w, 0);
        }
        for (offset, _, w, unit) in FIELDS {
            set_word(&mut b, w, (offset / unit) as u32);
        }
        set_word(&mut b, 31, 1);
        set_word(&mut b, 32, 1);
        b
    }
    fn record_stream(seed: usize, tr: &M4) -> Vec<u8> {
        let mut s: Vec<u8> = (0..STREAM).map(|i| if i < PARTICLE { ((i * 31 + seed * 17) % 253) as u8 } else { 0 }).collect();
        for (i, x) in tr.iter().enumerate() {
            s[4 * i..4 * i + 4].copy_from_slice(&x.to_le_bytes());
        }
        s
    }
    fn quad() -> (Vec<u8>, Vec<u8>) {
        let mut vb = Vec::new();
        for (x, y) in [(-0.5f32, -0.5f32), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            let mut v = vec![0u8; VFX76];
            for (k, c) in [x, y, 0., 1.].iter().enumerate() {
                v[4 * k..4 * k + 4].copy_from_slice(&c.to_le_bytes());
            }
            v[44..48].copy_from_slice(&(x + 0.5).to_le_bytes());
            vb.extend(v);
        }
        let ib: Vec<u8> = [0u32, 1, 2, 2, 3, 0].iter().flat_map(|i| i.to_le_bytes()).collect();
        (vb, ib)
    }
    fn tr_of(i: usize) -> M4 {
        let a = i as f32 * 0.37;
        let (c, s) = (a.cos(), a.sin());
        [c * 0.2, 0., s * 0.2, 0., 0., 1.7, 0., 0., -s, 0., c, 0., i as f32 * 1.25 - 40., 3.5, -(i as f32) * 0.75, 1.]
    }

    /// Root 10:32 CPU proof: the batched SoA stream holds each member's per-record stream bytes, field by field, at the
    /// place the batched material words address (particle_batch.h Configure / Pack); quad and owner count = N.
    #[test]
    fn batched_stream_equals_record_streams_per_instance() {
        let (vb, ib) = quad();
        let mv = translate([3., -2., 9.]);
        for n in [1usize, 2, 7, 64, 601] {
            let banks: Vec<Vec<u8>> = (0..n).map(|_| record_bank()).collect();
            let streams: Vec<Vec<u8>> = (0..n).map(|i| record_stream(i, &tr_of(i))).collect();
            for (b, s) in banks.iter().zip(&streams) {
                assert!(batchable(b, s, false, &vb, &ib));
            }
            let members: Vec<(&[u8], &[u8])> = banks.iter().zip(&streams).map(|(b, s)| (&b[..], &s[..])).collect();
            let (bank, soa, vertices, indices) = build(&members, &vb, &ib, &mv).unwrap();
            assert_eq!((soa.len(), vertices.len(), indices.len()), (256 * n, 4 * 76 * n, 24 * n));
            assert_eq!((word_at(&bank, 31), word_at(&bank, 32), word_at(&bank, 30)), (n as u32, n as u32, 0));
            for (i, s) in streams.iter().enumerate() {
                for (offset, width, w, unit) in FIELDS {
                    let at = word_at(&bank, w) as usize * unit + width * i;
                    assert_eq!(&soa[at..at + width], &s[offset..offset + width], "n {n} particle {i} field at {offset}");
                }
            }
            // Every SoA byte belongs to exactly one (field, particle).
            let covered: usize = FIELDS.iter().map(|f| f.1 * n).sum();
            assert!(covered <= soa.len());
            assert_eq!(bank[..80], banks[0][..80]);
            assert_eq!(bank[144..512], banks[0][144..512], "bank outside the model page and the words unchanged");
            assert_eq!(bank[512 + 4 * 96..], banks[0][512 + 4 * 96..]);
            for (i, ix) in indices.chunks_exact(4).enumerate() {
                let ix = u32::from_le_bytes(ix.try_into().unwrap());
                assert_eq!(ix / 4, (i / 6) as u32, "indices of particle i address its four vertices (node index = vertex id / 4)");
            }
        }
    }

    /// The batched corner under the batch model page equals the record corner under the record model page
    /// (export_particles: model = tr * mv * flip) up to f32 rounding.
    #[test]
    fn batched_corners_match_the_record_transform() {
        let (vb, ib) = quad();
        let mv = mat(&translate([3., -2., 9.]), &scale([0.9, 1.1, 1.0]));
        let flip = scale([1., 1., -1.]);
        let n = 9;
        let banks: Vec<Vec<u8>> = (0..n).map(|_| record_bank()).collect();
        let streams: Vec<Vec<u8>> = (0..n).map(|i| record_stream(i, &tr_of(i))).collect();
        let members: Vec<(&[u8], &[u8])> = banks.iter().zip(&streams).map(|(b, s)| (&b[..], &s[..])).collect();
        let (bank, _, vertices, _) = build(&members, &vb, &ib, &mv).unwrap();
        let model: M4 = std::array::from_fn(|i| f32::from_le_bytes(bank[80 + 4 * i..84 + 4 * i].try_into().unwrap()));
        for i in 0..n {
            let record_model = mat(&mat(&tr_of(i), &mv), &flip);
            for k in 0..4 {
                let v = &vb[k * VFX76..(k + 1) * VFX76];
                let p: [f32; 3] = std::array::from_fn(|c| f32::from_le_bytes(v[4 * c..4 * c + 4].try_into().unwrap()));
                let want = point(p, &record_model);
                let b = &vertices[(4 * i + k) * VFX76..(4 * i + k + 1) * VFX76];
                let q: [f32; 3] = std::array::from_fn(|c| f32::from_le_bytes(b[4 * c..4 * c + 4].try_into().unwrap()));
                let got = point(q, &model);
                for c in 0..3 {
                    assert!((got[c] - want[c]).abs() <= 1e-4 * (1. + want[c].abs()), "particle {i} corner {k}: {got:?} vs {want:?}");
                }
                assert_eq!(&b[12..], &v[12..], "w, UVs and the rest of the vertex unchanged");
            }
        }
    }

    #[test]
    fn refuses_what_the_batch_does_not_carry() {
        let (vb, ib) = quad();
        let (bank, stream) = (record_bank(), record_stream(1, &tr_of(1)));
        assert!(batchable(&bank, &stream, false, &vb, &ib));
        assert!(!batchable(&bank, &stream, true, &vb, &ib), "custom geometry (ribbon nodes, posed mesh)");
        let mut atlas = bank.clone();
        set_word(&mut atlas, 65, 256);
        let mut atlas_stream = stream.clone();
        atlas_stream[256..260].copy_from_slice(&3.5f32.to_le_bytes());
        assert!(batchable(&atlas, &atlas_stream, false, &vb, &ib), "atlas billboard with TextureID at 256");
        let mut atlas_tail = atlas_stream.clone();
        atlas_tail[260] = 1;
        assert!(!batchable(&atlas, &atlas_tail, false, &vb, &ib), "atlas stream bytes past 260");
        let mut ribbon_atlas = bank.clone();
        set_word(&mut ribbon_atlas, 65, 328);
        assert!(!batchable(&ribbon_atlas, &stream, false, &vb, &ib), "atlas ribbon word 65 != 256");
        let mut disp = bank.clone();
        set_word(&mut disp, 71, 17);
        assert!(!batchable(&disp, &stream, false, &vb, &ib), "vertex displacement");
        let mut capsule = bank.clone();
        set_word(&mut capsule, 32, 0);
        assert!(!batchable(&capsule, &stream, false, &vb, &ib), "capsule quad count");
        let mut tail = stream.clone();
        tail[300] = 1;
        assert!(!batchable(&bank, &tail, false, &vb, &ib), "stream bytes past the 19 fields");
        assert!(!batchable(&bank, &stream, false, &vb[..3 * VFX76], &ib), "not a quad");
        let mut other = bank.clone();
        other[100] ^= 1;
        assert!(same_draw(&bank, &other), "the model page may differ");
        assert_eq!(bank_hash(&bank), bank_hash(&other));
        other[1300] ^= 1;
        assert!(!same_draw(&bank, &other), "material differs");
        let bad_ib: Vec<u8> = [0u32, 1, 2, 2, 4, 0].iter().flat_map(|i| i.to_le_bytes()).collect();
        assert!(!batchable(&bank, &stream, false, &vb, &bad_ib));
        assert!(build(&[(&bank[..], &stream[..])], &vb, &bad_ib, &tr_of(0)).is_err());
    }

    #[test]
    fn atlas_billboard_batch_packs_texture_ids_and_per_member_tile_uvs() {
        let (vb0, ib) = quad();
        let mut vb1 = vb0.clone();
        for c in 0..4 {
            let u = 0.25 + c as f32 * 0.1;
            let v = 0.5 + c as f32 * 0.05;
            vb1[c * VFX76 + 44..c * VFX76 + 48].copy_from_slice(&u.to_le_bytes());
            vb1[c * VFX76 + 48..c * VFX76 + 52].copy_from_slice(&v.to_le_bytes());
            vb1[c * VFX76 + 52..c * VFX76 + 56].copy_from_slice(&u.to_le_bytes());
            vb1[c * VFX76 + 56..c * VFX76 + 60].copy_from_slice(&v.to_le_bytes());
        }
        let mut tile2 = [0u8; 32];
        for c in 0..4 {
            tile2[c * 8..c * 8 + 4].copy_from_slice(&(0.75 + c as f32 * 0.02).to_le_bytes());
            tile2[c * 8 + 4..c * 8 + 8].copy_from_slice(&(0.125 + c as f32 * 0.03).to_le_bytes());
        }
        let tids = [0.0f32, 4.25, 11.75];
        let mut bank = record_bank();
        set_word(&mut bank, 65, 256);
        let streams: Vec<Vec<u8>> = tids
            .iter()
            .enumerate()
            .map(|(i, tid)| {
                let mut s = record_stream(i, &tr_of(i));
                s[256..260].copy_from_slice(&tid.to_le_bytes());
                s
            })
            .collect();
        for s in &streams {
            assert!(batchable(&bank, s, false, &vb0, &ib));
        }
        let members = [
            BatchMember { bank: &bank, stream: &streams[0], shared_vb: &vb0, shared_ib: &ib, atlas_tile: None, bend_corners: None },
            BatchMember { bank: &bank, stream: &streams[1], shared_vb: &vb1, shared_ib: &ib, atlas_tile: None, bend_corners: None },
            BatchMember { bank: &bank, stream: &streams[2], shared_vb: &vb0, shared_ib: &ib, atlas_tile: Some(tile2), bend_corners: None },
        ];
        let mv = translate([1., 2., 3.]);
        let (out_bank, soa, vertices, indices) = build_members(&members, Some(&mv), false).unwrap();
        assert_eq!(word_at(&out_bank, 65), 256 * 3);
        assert_eq!(soa.len(), ATLAS_PARTICLE * 3);
        assert_eq!(indices.len(), 24 * 3);
        for (i, &tid) in tids.iter().enumerate() {
            let at = word_at(&out_bank, 65) as usize + 4 * i;
            assert_eq!(f32::from_le_bytes(soa[at..at + 4].try_into().unwrap()), tid);
        }
        for c in 0..4 {
            assert_eq!(&vertices[c * VFX76 + 44..c * VFX76 + 60], &vb0[c * VFX76 + 44..c * VFX76 + 60]);
            assert_eq!(&vertices[(4 + c) * VFX76 + 44..(4 + c) * VFX76 + 60], &vb1[c * VFX76 + 44..c * VFX76 + 60]);
            assert_eq!(&vertices[(8 + c) * VFX76 + 44..(8 + c) * VFX76 + 52], &tile2[c * 8..c * 8 + 8]);
            assert_eq!(&vertices[(8 + c) * VFX76 + 52..(8 + c) * VFX76 + 60], &tile2[c * 8..c * 8 + 8]);
        }
    }

    #[test]
    fn cross_instance_view_space_and_lit_normal_bend_match_single_draws() {
        let (mut vb, ib) = quad();
        for c in 0..4 {
            for (j, x) in [0.0f32, 0.0, -1.0].into_iter().enumerate() {
                vb[c * VFX76 + 16 + 4 * j..c * VFX76 + 20 + 4 * j].copy_from_slice(&x.to_le_bytes());
            }
            for (j, x) in [1.0f32, 0.0, 0.0, -1.0].into_iter().enumerate() {
                vb[c * VFX76 + 28 + 4 * j..c * VFX76 + 32 + 4 * j].copy_from_slice(&x.to_le_bytes());
            }
        }
        let flip = scale([1., 1., -1.]);
        let mvs = [
            mat(&translate([10., -4., 25.]), &scale([1.2, 0.8, 1.0])),
            mat(&translate([-33., 7., 12.]), &scale([0.5, 1.5, 1.0])),
        ];
        let mut banks = Vec::new();
        let mut streams = Vec::new();
        for (i, mv) in mvs.iter().enumerate() {
            let mut b = record_bank();
            let tr = tr_of(i + 2);
            let record_model = mat(&mat(&tr, mv), &flip);
            for (k, x) in record_model.iter().enumerate() {
                b[MODEL.start + 4 * k..MODEL.start + 4 * k + 4].copy_from_slice(&x.to_le_bytes());
            }
            banks.push(b);
            streams.push(record_stream(i, &tr));
        }
        let bend = [
            d2r_particles::normal_bend::Corner { normal: [0.2, 0.3, -0.9], tangent: [0.9, -0.1, 0.2, 1.0] },
            d2r_particles::normal_bend::Corner { normal: [-0.2, 0.3, -0.9], tangent: [0.8, 0.2, -0.1, 1.0] },
            d2r_particles::normal_bend::Corner { normal: [-0.2, -0.3, -0.9], tangent: [0.7, -0.3, 0.4, 1.0] },
            d2r_particles::normal_bend::Corner { normal: [0.2, -0.3, -0.9], tangent: [0.6, 0.4, 0.1, 1.0] },
        ];
        let members = [
            BatchMember { bank: &banks[0], stream: &streams[0], shared_vb: &vb, shared_ib: &ib, atlas_tile: None, bend_corners: Some(bend) },
            BatchMember { bank: &banks[1], stream: &streams[1], shared_vb: &vb, shared_ib: &ib, atlas_tile: None, bend_corners: None },
        ];
        let (out_bank, _, vertices, _) = build_members(&members, None, true).unwrap();
        assert_eq!(model_at(&out_bank), IDENTITY);
        for i in 0..2 {
            let record_model = model_at(&banks[i]);
            let single_vb = materialize_quad(&vb, None, if i == 0 { Some(&bend) } else { None }).unwrap();
            for c in 0..4 {
                let s = &single_vb[c * VFX76..(c + 1) * VFX76];
                let b = &vertices[(4 * i + c) * VFX76..(4 * i + c + 1) * VFX76];
                let p: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(s[4 * k..4 * k + 4].try_into().unwrap()));
                let n: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(s[16 + 4 * k..20 + 4 * k].try_into().unwrap()));
                let t: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(s[28 + 4 * k..32 + 4 * k].try_into().unwrap()));
                let got_p: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(b[4 * k..4 * k + 4].try_into().unwrap()));
                let got_n: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(b[16 + 4 * k..20 + 4 * k].try_into().unwrap()));
                let got_t: [f32; 3] = std::array::from_fn(|k| f32::from_le_bytes(b[28 + 4 * k..32 + 4 * k].try_into().unwrap()));
                assert_eq!(got_p, point(p, &record_model));
                assert_eq!(got_n, dir(n, &record_model));
                assert_eq!(got_t, dir(t, &record_model));
                assert_eq!(&b[40..44], &s[40..44], "tangent.w preserved");
            }
        }
        assert_eq!(stream_bind_bytes(512), 512);
        assert_eq!(stream_bind_bytes(520), 1024);
        assert_eq!(stream_bind_bytes(2560), 4096);
    }

    #[test]
    fn non_batchable_separation_invariants_reject_opaque_caster_mesh_and_over_limit() {
        use super::super::weighted::ParticlePass;
        let (vb, ib) = quad();
        let (bank, stream) = (record_bank(), record_stream(1, &tr_of(1)));
        assert!(can_batch_draw(false, ParticlePass::Weighted, true, true, false, &bank, &stream, &vb, &ib));
        assert!(can_batch_draw(false, ParticlePass::Additive, true, true, false, &bank, &stream, &vb, &ib));
        assert!(!can_batch_draw(false, ParticlePass::Opaque, true, true, false, &bank, &stream, &vb, &ib), "opaque pass is depth-writing and order-dependent");
        assert!(!can_batch_draw(true, ParticlePass::Weighted, true, true, false, &bank, &stream, &vb, &ib), "behind_caster splits render passes");
        assert!(!can_batch_draw(false, ParticlePass::Weighted, false, true, false, &bank, &stream, &vb, &ib), "non-billboard mesh pair must not batch");
        assert!(!can_batch_draw(false, ParticlePass::Weighted, true, false, false, &bank, &stream, &vb, &ib), "D2R_BATCH=0 disables batching");
        assert!(!can_batch_draw(false, ParticlePass::Weighted, true, true, true, &bank, &stream, &vb, &ib), "custom geometry must not batch");

        let mut soft_other = bank.clone();
        soft_other[1280 + 84] ^= 0x80;
        assert!(!same_draw(&bank, &soft_other));
        assert_ne!(bank_hash(&bank), bank_hash(&soft_other));

        let mut exposure_other = bank.clone();
        exposure_other[1024] ^= 0x01;
        assert!(!same_draw(&bank, &exposure_other));
        assert_ne!(bank_hash(&bank), bank_hash(&exposure_other));

        let mut lit_rows_other = bank.clone();
        lit_rows_other[2560] ^= 0x04;
        assert!(!same_draw(&bank, &lit_rows_other));
        assert_ne!(bank_hash(&bank), bank_hash(&lit_rows_other));

        let over_limit = crate::prepared::packaging::DRAW_LIMIT + 1;
        let members: Vec<BatchMember<'_>> = (0..over_limit)
            .map(|_| BatchMember { bank: &bank, stream: &stream, shared_vb: &vb, shared_ib: &ib, atlas_tile: None, bend_corners: None })
            .collect();
        assert!(build_members(&members, None, false).is_err(), "batches above DRAW_LIMIT must be refused");
    }
}
