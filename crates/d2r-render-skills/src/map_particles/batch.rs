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
/// Bytes of one VFX76 vertex (position float4 at 0).
pub const VFX76: usize = 76;
/// Stream bytes of one particle covered by [`FIELDS`].
pub const PARTICLE: usize = 256;
/// The model-view page of the bank (rows written by `export_frame_at` at 80).
const MODEL: std::ops::Range<usize> = 80..144;

pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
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

/// A record draw that can join a batch: a billboard quad (words 30/31/32 = 0/1/1), capacity-1 stream words, no atlas
/// TextureID or vertex displacement (words 65/71/72 = 0), no stream bytes past the 19 fields, no own vertices, and the
/// shared geometry is one quad (4 VFX76 vertices, 6 u32 indices).
pub fn batchable(bank: &[u8], stream: &[u8], own_vertices: bool, shared_vb: &[u8], shared_ib: &[u8]) -> bool {
    !own_vertices
        && shared_vb.len() == 4 * VFX76
        && shared_ib.len() == 6 * 4
        && (word_at(bank, 30), word_at(bank, 31), word_at(bank, 32)) == (0, 1, 1)
        && FIELDS.iter().all(|f| word_at(bank, f.2) as usize == f.0 / f.3)
        && [65, 71, 72].iter().all(|&w| word_at(bank, w) == 0)
        && stream.len() >= PARTICLE
        && stream[PARTICLE..].iter().all(|&b| b == 0)
}

/// Two record banks draw alike in one batch: equal outside the model-view page.
pub fn same_draw(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a[..MODEL.start] == b[..MODEL.start] && a[MODEL.end..] == b[MODEL.end..]
}

/// The quad transform of a record (stream bytes 0..64, written by `export_frame_at`).
fn transform(stream: &[u8]) -> M4 {
    std::array::from_fn(|i| f32::from_le_bytes(stream[4 * i..4 * i + 4].try_into().unwrap()))
}

/// Row vector (x, y, z, 1) times `m` (the `map_particles::mat` convention), f32 left to right.
fn point(p: [f32; 3], m: &M4) -> [f32; 3] {
    std::array::from_fn(|j| {
        let mut v = p[0] * m[j];
        v = v + p[1] * m[4 + j];
        v = v + p[2] * m[8 + j];
        v + m[12 + j]
    })
}

/// One batch of N record draws (`members` = (bank, stream) of each, the first member's bank for the others) over the
/// shared quad (`shared_vb`, `shared_ib`) under the instance model-view `mv`:
/// (bank, structure-of-arrays stream of N particles, 4N vertices, 6N indices).
pub fn build(members: &[(&[u8], &[u8])], shared_vb: &[u8], shared_ib: &[u8], mv: &M4) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> {
    let n = members.len();
    need(n >= 1 && n <= crate::prepared::packaging::DRAW_LIMIT, "batch size 1..=DRAW_LIMIT")?;
    need(shared_vb.len() == 4 * VFX76 && shared_ib.len() == 6 * 4, "shared quad: 4 VFX76 vertices, 6 indices")?;
    let mut bank = members[0].0.to_vec();
    let model = mat(mv, &scale([1., 1., -1.]));
    for (i, x) in model.iter().enumerate() {
        bank[MODEL.start + 4 * i..MODEL.start + 4 * i + 4].copy_from_slice(&x.to_le_bytes());
    }
    for f in FIELDS {
        set_word(&mut bank, f.2, (f.0 * n / f.3) as u32);
    }
    set_word(&mut bank, 31, n as u32);
    set_word(&mut bank, 32, n as u32);
    let base_verts: [&[u8]; 4] = std::array::from_fn(|c| &shared_vb[c * VFX76..(c + 1) * VFX76]);
    let base_pos: [[f32; 3]; 4] = std::array::from_fn(|c| {
        let v = base_verts[c];
        std::array::from_fn(|k| f32::from_le_bytes(v[4 * k..4 * k + 4].try_into().unwrap()))
    });
    let mut base_idx = [0u32; 6];
    for (k, ix) in shared_ib.chunks_exact(4).enumerate() {
        let val = u32::from_le_bytes(ix.try_into().unwrap());
        need(val < 4, "shared quad index")?;
        base_idx[k] = val;
    }
    let mut soa = vec![0u8; PARTICLE * n];
    let mut vertices = Vec::with_capacity(4 * VFX76 * n);
    let mut indices = Vec::with_capacity(6 * 4 * n);
    for (i, (_, stream)) in members.iter().enumerate() {
        need(stream.len() >= PARTICLE, "record stream")?;
        for (offset, width, _, _) in FIELDS {
            soa[offset * n + width * i..offset * n + width * (i + 1)].copy_from_slice(&stream[offset..offset + width]);
        }
        let tr = transform(stream);
        for c in 0..4 {
            for x in point(base_pos[c], &tr) {
                vertices.extend_from_slice(&x.to_le_bytes());
            }
            vertices.extend_from_slice(&base_verts[c][12..]);
        }
        let base_v = 4 * i as u32;
        for ix in base_idx {
            indices.extend_from_slice(&(ix + base_v).to_le_bytes());
        }
    }
    Ok((bank, soa, vertices, indices))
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
        assert!(!batchable(&bank, &stream, true, &vb, &ib), "own vertices (atlas tile, bend, ribbon nodes)");
        let mut atlas = bank.clone();
        set_word(&mut atlas, 65, 256);
        assert!(!batchable(&atlas, &stream, false, &vb, &ib), "atlas TextureID");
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
        other[1300] ^= 1;
        assert!(!same_draw(&bank, &other), "material differs");
        // Verify out-of-range shared quad index is rejected.
        let bad_ib: Vec<u8> = [0u32, 1, 2, 2, 4, 0].iter().flat_map(|i| i.to_le_bytes()).collect();
        assert!(build(&[(&bank[..], &stream[..])], &vb, &bad_ib, &tr_of(0)).is_err());
    }
}
