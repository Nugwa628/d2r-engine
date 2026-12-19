//! Ribbon batch: the node segments of one ribbon renderer drawn as one strip draw instead of one draw per segment.
//!
//! A node segment draw (`enchant::export_nodes`, `enchant::node_vb`) has two points in its SoA stream, four own
//! vertices and the triangles (0, 1, 2) (2, 1, 3). The original ribbon VS addresses the stream by
//! `min((SV_VertexID + 2) >> 2, count - 1)` (material word 31 = count): vertices 0 and 1 of quad k read point k,
//! vertices 2 and 3 point k + 1, and the UV_MODE 1 pair reads the corner from `SV_VertexID & 3`. A strip of Q quads
//! therefore carries Q + 1 points in which a segment's older point is the next segment's newer point.
//!
//! The batch lays the segments of a frame out as such strips:
//! - segments that share an end point (equal SoA bytes) form one run, in strip order, whatever the arrival order: a
//!   chain that arrives oldest first is laid out reversed, chains of several emitters may arrive interleaved, and a
//!   segment that bridges two open runs stitches them;
//! - between two runs one gap quad (zero vertices, no indices) keeps the points of both runs apart, so no triangle
//!   ever joins two runs;
//! - the indices stay in draw order, four vertices per segment at `4 * slot`, so every vertex addresses exactly the
//!   point and corner it addressed in its own draw.
//!
//! `D2R_RIBBON_BATCH=0`: one draw per segment (the former path).
use super::batch::{set_word, word_at, BatchScratch, VFX76};
use super::enchant::{pack_soa, SOA, SOA_WORDS};
use super::STREAM;
use crate::{need, Result};
use std::collections::{HashMap, VecDeque};

pub const ENV: &str = "D2R_RIBBON_BATCH";
/// Bytes of the own vertices of one segment (four VFX76 vertices).
const QUAD: usize = 4 * VFX76;
/// The original ribbon triangles of a quad (`enchant::node_geometry`).
const TRIANGLES: [u32; 6] = [0, 1, 2, 2, 1, 3];

/// ON unless `D2R_RIBBON_BATCH=0` (read once).
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).map_or(true, |v| v.trim() != "0" && v.trim() != "off"))
}

/// The raw sample of one node: its SoA fields at their sample places, the rest zero.
type Point = [u8; 256];

/// The (newer, older) points of a segment draw's two-point SoA stream (`enchant::pack_soa`).
fn points(stream: &[u8]) -> [Point; 2] {
    std::array::from_fn(|i| {
        let mut p = [0u8; 256];
        for (off, size) in SOA {
            p[off..off + size].copy_from_slice(&stream[off * 2 + i * size..off * 2 + (i + 1) * size]);
        }
        p
    })
}

/// Whether the stream of a two-point draw holds nothing outside the SoA fields of its two points (`pack_soa` leaves the
/// gaps between the fields zero; the fields of `SOA` ascend).
fn only_fields(stream: &[u8]) -> bool {
    let mut at = 0;
    for (off, size) in SOA {
        if !stream.get(at..2 * off).is_some_and(|gap| gap.iter().all(|&b| b == 0)) {
            return false;
        }
        at = 2 * (off + size);
    }
    stream.get(at..).is_some_and(|gap| gap.iter().all(|&b| b == 0))
}

/// A node segment draw that can join a ribbon batch: the node record's words (30/31/32 = 1/2/2 and the SoA places of two
/// points), no atlas TextureID or vertex displacement (words 65/71/72 = 0), a stream that holds nothing but the two points
/// and exactly the four own vertices of the segment.
pub fn batchable(bank: &[u8], stream: &[u8], own: Option<&[u8]>) -> bool {
    own.is_some_and(|v| v.len() == QUAD)
        && stream.len() == STREAM
        && bank.len() >= super::BANK
        && (word_at(bank, 30), word_at(bank, 31), word_at(bank, 32)) == (1, 2, 2)
        && SOA_WORDS.iter().all(|&(index, place)| word_at(bank, index) == place * 2)
        && [65, 71, 72].iter().all(|&w| word_at(bank, w) == 0)
        && only_fields(stream)
}

/// One ribbon batch of N segment draws (`members` = (bank, stream) of each, `own` = their four vertices) under the first
/// member's bank (the members of a batch draw alike: equal banks), written to `out` (every buffer cleared first): bank,
/// structure-of-arrays stream of the strip points, vertices of the strip quads, indices of the N segments in member order.
pub fn build<O: AsRef<[u8]>>(members: &[(&[u8], &[u8])], own: &[O], out: &mut BatchScratch) -> Result<()> {
    out.clear();
    let n = members.len();
    need(n >= 1 && n == own.len() && n <= crate::prepared::packaging::DRAW_LIMIT, "ribbon batch size 1..=DRAW_LIMIT")?;
    need(own.iter().all(|v| v.as_ref().len() == QUAD) && members.iter().all(|m| m.1.len() == STREAM), "ribbon batch member layout")?;
    let ends: Vec<[Point; 2]> = members.iter().map(|m| points(m.1)).collect();
    // Open runs by the older point at their back and the newer point at their front (a duplicate point keeps the latest run).
    let mut runs: Vec<Option<VecDeque<usize>>> = Vec::new();
    let (mut back, mut front): (HashMap<&Point, usize>, HashMap<&Point, usize>) = (HashMap::new(), HashMap::new());
    for i in 0..n {
        let (newer, older) = (&ends[i][0], &ends[i][1]);
        match (back.get(newer).copied(), front.get(older).copied()) {
            (Some(a), Some(b)) if a != b => {
                let mut tail = runs[b].take().expect("an open run");
                (back.remove(newer), front.remove(older));
                back.insert(&ends[*tail.back().expect("a run holds a segment")][1], a);
                let run = runs[a].as_mut().expect("an open run");
                run.push_back(i);
                run.append(&mut tail);
            }
            (Some(a), _) => {
                runs[a].as_mut().expect("an open run").push_back(i);
                back.remove(newer);
                back.insert(older, a);
            }
            (None, Some(b)) => {
                runs[b].as_mut().expect("an open run").push_front(i);
                front.remove(older);
                front.insert(newer, b);
            }
            (None, None) => {
                back.insert(older, runs.len());
                front.insert(newer, runs.len());
                runs.push(Some(VecDeque::from([i])));
            }
        }
    }
    let (mut slot, mut quads, mut strip): (Vec<usize>, usize, Vec<&Point>) = (vec![0; n], 0, Vec::new());
    let BatchScratch { bank, soa, vertices, indices } = out;
    vertices.reserve(QUAD * (n + runs.len()));
    for (r, run) in runs.iter().flatten().enumerate() {
        if r > 0 {
            vertices.extend_from_slice(&[0u8; QUAD]);
            quads += 1;
        }
        strip.push(&ends[run[0]][0]);
        for &i in run {
            slot[i] = quads;
            vertices.extend_from_slice(own[i].as_ref());
            strip.push(&ends[i][1]);
            quads += 1;
        }
    }
    let count = strip.len();
    soa.extend_from_slice(&pack_soa(&strip.iter().map(|p| &p[..]).collect::<Vec<_>>()));
    bank.extend_from_slice(members[0].0);
    set_word(bank, 31, count as u32);
    set_word(bank, 32, count as u32);
    for (index, place) in SOA_WORDS {
        set_word(bank, index, place * count as u32);
    }
    indices.reserve(TRIANGLES.len() * 4 * n);
    for &s in &slot {
        indices.extend(TRIANGLES.iter().flat_map(|t| (4 * s as u32 + t).to_le_bytes()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::enchant::{export_nodes, node_vb, NODES};
    use super::super::{ParticleFrame, BANK};
    use super::*;

    const NODE_BYTES: usize = 512 + 4 * 20 + 16;

    /// The raw sample of node `k`: every SoA field distinct per node.
    fn sample(k: u8) -> Vec<u8> {
        (0..256).map(|i| (i as u8).wrapping_mul(7).wrapping_add(k.wrapping_mul(29)).wrapping_add(1)).collect()
    }
    /// A node side entry (`enchant::nodes` layout) of the segment from node `newer` to node `older` with its own geometry.
    fn side(newer: u8, older: u8) -> Vec<u8> {
        let mut v = sample(newer);
        v.extend(sample(older));
        for k in 0..4 {
            for j in 0..5 {
                v.extend_from_slice(&(newer as f32 * 100. + older as f32 + k as f32 * 0.25 + j as f32 * 0.0625).to_le_bytes());
            }
        }
        for j in 0..4 {
            v.extend_from_slice(&(newer as f32 + j as f32 * 0.5).to_le_bytes());
        }
        assert_eq!(v.len(), NODE_BYTES);
        v
    }
    /// (bank, stream, own vertices) of the draw of segment `newer -> older`, as `draw_particle` hands them to the batch.
    fn draw(newer: u8, older: u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let n = side(newer, older);
        let (mut bank, mut stream) = (vec![0u8; BANK], vec![0u8; STREAM]);
        bank[1280..1392].fill(0x5a); // the record's material page
        export_nodes(&n, &mut bank, &mut stream).unwrap();
        let fr = ParticleFrame { sample: [0; 308], side: [(NODES, n.into())].into_iter().collect() };
        (bank, stream, node_vb(&fr).unwrap())
    }
    /// `build` into a fresh scratch as (bank, stream, vertices, indices).
    fn build_tuple(members: &[(&[u8], &[u8])], own: &[Vec<u8>]) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)> {
        let mut out = BatchScratch::default();
        build(members, own, &mut out)?;
        Ok((out.bank, out.soa, out.vertices, out.indices))
    }
    fn batch(segs: &[(u8, u8)]) -> (Vec<(Vec<u8>, Vec<u8>, Vec<u8>)>, (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)) {
        let draws: Vec<_> = segs.iter().map(|&(a, b)| draw(a, b)).collect();
        let members: Vec<(&[u8], &[u8])> = draws.iter().map(|d| (&d.0[..], &d.1[..])).collect();
        let own: Vec<Vec<u8>> = draws.iter().map(|d| d.2.clone()).collect();
        let built = build_tuple(&members, &own).unwrap();
        (draws, built)
    }
    fn u32s(b: &[u8]) -> Vec<u32> {
        b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
    }
    /// The SoA field bytes the VS reads for vertex id `v` of a draw of `count` points: (field offset, bytes) per field.
    fn fetch(bank: &[u8], soa: &[u8], v: usize) -> Vec<(usize, Vec<u8>)> {
        let count = word_at(bank, 31) as usize;
        let point = ((v + 2) >> 2).min(count - 1);
        SOA.iter().map(|&(off, size)| (off, soa[off * count + point * size..off * count + (point + 1) * size].to_vec())).collect()
    }
    /// Every index of every member reads, in the batch, the fields, the vertex and the corner it read in its own draw.
    fn assert_parity(draws: &[(Vec<u8>, Vec<u8>, Vec<u8>)], built: &(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)) {
        let (bank, soa, vertices, indices) = built;
        let ix = u32s(indices);
        assert_eq!(ix.len(), 6 * draws.len());
        assert_eq!(vertices.len() % QUAD, 0);
        assert_eq!(word_at(bank, 30), 1);
        assert_eq!(word_at(bank, 31), word_at(bank, 32));
        let count = word_at(bank, 31) as usize;
        assert_eq!(soa.len(), 256 * count);
        assert_eq!(count, vertices.len() / QUAD + 1, "one point per strip node");
        for (index, place) in SOA_WORDS {
            assert_eq!(word_at(bank, index), place * count as u32, "word {index}");
        }
        for (m, d) in draws.iter().enumerate() {
            for (t, &id) in ix[6 * m..6 * m + 6].iter().enumerate() {
                let corner = [0usize, 1, 2, 2, 1, 3][t];
                let id = id as usize;
                assert_eq!(id & 3, corner, "member {m}: the corner is the vertex id & 3");
                assert_eq!(&vertices[id * VFX76..(id + 1) * VFX76], &d.2[corner * VFX76..(corner + 1) * VFX76], "member {m} vertex {corner}");
                assert_eq!(fetch(bank, soa, id), fetch(&d.0, &d.1, corner), "member {m} vertex {corner}: the point it read in its own draw");
            }
        }
    }

    #[test]
    fn a_single_segment_is_its_own_draw() {
        let (draws, built) = batch(&[(5, 4)]);
        let (bank, soa, vertices, indices) = &built;
        assert_eq!((soa.len(), vertices.len(), indices.len()), (2 * 256, QUAD, 24));
        assert_eq!(u32s(indices), [0, 1, 2, 2, 1, 3]);
        assert_eq!(vertices, &draws[0].2);
        assert_eq!(soa, &draws[0].1);
        assert_eq!(bank, &draws[0].0);
        assert_parity(&draws, &built);
    }

    #[test]
    fn a_newest_first_chain_shares_its_points() {
        let (draws, built) = batch(&[(9, 8), (8, 7), (7, 6), (6, 5)]);
        assert_eq!((built.1.len(), built.2.len(), built.3.len()), (5 * 256, 4 * QUAD, 4 * 24));
        assert_eq!(u32s(&built.3), (0..4u32).flat_map(|s| [0, 1, 2, 2, 1, 3].map(|t| 4 * s + t)).collect::<Vec<_>>());
        assert_parity(&draws, &built);
    }

    #[test]
    fn an_oldest_first_chain_is_laid_out_reversed() {
        let (draws, built) = batch(&[(6, 5), (7, 6), (8, 7), (9, 8)]);
        assert_eq!((built.1.len(), built.2.len()), (5 * 256, 4 * QUAD), "5 points for 4 quads, as the newest-first chain");
        let ix = u32s(&built.3);
        assert_eq!(&ix[..6], &[12, 13, 14, 14, 13, 15], "the oldest segment draws first from the last quad");
        assert_eq!(&ix[18..], &[0, 1, 2, 2, 1, 3]);
        assert_parity(&draws, &built);
    }

    #[test]
    fn a_break_keeps_the_runs_apart_with_a_gap_quad_and_no_bridge_triangle() {
        let (draws, built) = batch(&[(9, 8), (8, 7), (20, 19), (19, 18), (18, 17)]);
        let (soa, vertices, indices) = (&built.1, &built.2, u32s(&built.3));
        assert_eq!(vertices.len(), 6 * QUAD, "5 segments and one gap quad");
        assert_eq!(soa.len(), 7 * 256, "gap quad = a point pair of its own");
        assert_eq!(&vertices[2 * QUAD..3 * QUAD], &[0u8; QUAD], "the gap quad has no vertices");
        let used: std::collections::BTreeSet<u32> = indices.iter().map(|i| i / 4).collect();
        assert_eq!(used.into_iter().collect::<Vec<_>>(), vec![0, 1, 3, 4, 5], "no index addresses the gap quad (slot 2)");
        assert_parity(&draws, &built);
    }

    #[test]
    fn separate_emitters_with_no_shared_points_never_connect() {
        let (draws, built) = batch(&[(2, 1), (12, 11), (22, 21)]);
        assert_eq!(built.2.len(), 5 * QUAD, "three segments, two gap quads");
        assert_eq!(built.1.len(), 6 * 256);
        let slots: Vec<u32> = u32s(&built.3).chunks(6).map(|c| c[0] / 4).collect();
        assert_eq!(slots, [0, 2, 4]);
        assert_parity(&draws, &built);
    }

    #[test]
    fn mixed_direction_runs_and_repeated_segments_keep_parity() {
        let (draws, built) = batch(&[(3, 2), (2, 1), (1, 0), (10, 9), (11, 10), (3, 2)]);
        assert_parity(&draws, &built);
    }

    #[test]
    fn segments_whose_points_only_look_alike_are_not_joined() {
        let mut a = draw(5, 4);
        let b = draw(4, 3);
        let mut other = sample(4);
        other[64] ^= 1; // older point of `a` differs from the newer point of `b` in one SoA byte
        let (mut n, mut stream) = (side(5, 4), vec![0u8; STREAM]);
        n[256..512].copy_from_slice(&other);
        export_nodes(&n, &mut a.0, &mut stream).unwrap();
        a.1 = stream;
        let members: Vec<(&[u8], &[u8])> = vec![(&a.0[..], &a.1[..]), (&b.0[..], &b.1[..])];
        let built = build_tuple(&members, &[a.2.clone(), b.2.clone()]).unwrap();
        assert_eq!(built.2.len(), 3 * QUAD, "two segments and a gap quad");
        assert_parity(&[a, b], &built);
    }

    #[test]
    fn the_strip_stays_inside_the_u32_index_and_draw_limits() {
        let segs: Vec<(u8, u8)> = (0..200u8).map(|k| (k.wrapping_add(1), k)).collect();
        let (draws, built) = batch(&segs);
        assert!(built.2.len() / QUAD <= 2 * segs.len());
        assert!(u32s(&built.3).iter().all(|&i| (i as usize) < built.2.len() / VFX76));
        assert_parity(&draws, &built);
        let many: Vec<(&[u8], &[u8])> = vec![(&draws[0].0[..], &draws[0].1[..]); crate::prepared::packaging::DRAW_LIMIT + 1];
        let own = vec![draws[0].2.clone(); crate::prepared::packaging::DRAW_LIMIT + 1];
        assert!(build_tuple(&many, &own).is_err());
        assert!(build_tuple(&[], &[]).is_err());
    }

    #[test]
    fn refuses_what_the_batch_does_not_carry() {
        let (bank, stream, own) = draw(5, 4);
        assert!(batchable(&bank, &stream, Some(&own)));
        assert!(!batchable(&bank, &stream, None), "no own vertices: the quad draw");
        assert!(!batchable(&bank, &stream, Some(&own[..QUAD - 1])));
        let mut quad = bank.clone();
        set_word(&mut quad, 30, 0);
        assert!(!batchable(&quad, &stream, Some(&own)), "not the ribbon addressing");
        let mut places = bank.clone();
        set_word(&mut places, 36, 9);
        assert!(!batchable(&places, &stream, Some(&own)), "SoA place of another layout");
        for w in [65, 71, 72] {
            let mut x = bank.clone();
            set_word(&mut x, w, 256);
            assert!(!batchable(&x, &stream, Some(&own)), "word {w} (atlas TextureID / vertex displacement)");
        }
        let mut stray = stream.clone();
        let hole = (0..STREAM).find(|i| !SOA.iter().any(|&(off, size)| (0..2).any(|k| (off * 2 + k * size..off * 2 + (k + 1) * size).contains(i)))).expect("the fields leave holes");
        stray[hole] = 1;
        assert!(!batchable(&bank, &stray, Some(&own)));
    }

    #[test]
    fn draws_of_another_state_or_kind_are_not_merged() {
        use super::super::batch::{classify, same_bank, Kind};
        use super::super::weighted::ParticlePass::{Additive, Opaque};
        let (vb, ib) = (vec![0u8; QUAD], vec![0u8; 24]);
        let (bank, stream, own) = draw(5, 4);
        let kind = |behind, pass, lit, on, own: Option<&[u8]>| classify(behind, pass, false, lit, on, &bank, &stream, own, &vb, &ib);
        assert_eq!(kind(false, Additive, false, true, Some(&own)), Some(Kind::Ribbon));
        assert_eq!(kind(false, Additive, false, true, None), None, "a ribbon bank without its own vertices draws alone");
        assert_eq!(kind(true, Additive, false, true, Some(&own)), None, "behind the caster");
        assert_eq!(kind(false, Opaque, false, true, Some(&own)), None, "opaque pass");
        assert_eq!(kind(false, Additive, true, true, Some(&own)), None, "lit");
        assert_eq!(kind(false, Additive, false, false, Some(&own)), None, "batching off");
        assert!(same_bank(Kind::Ribbon, &bank, &draw(9, 8).0));
        let mut material = bank.clone();
        material[1300] ^= 1;
        assert!(!same_bank(Kind::Ribbon, &bank, &material), "another material");
        let mut model = bank.clone();
        model[100] ^= 1;
        assert!(!same_bank(Kind::Ribbon, &bank, &model), "another instance model page");
        let mut word = bank.clone();
        set_word(&mut word, 16, 1);
        assert!(!same_bank(Kind::Ribbon, &bank, &word), "another material word");
        let one: [(&[u8], &[u8]); 1] = [(&bank[..], &stream[..])];
        assert!(build_tuple(&one, &[own.clone()]).is_ok(), "a ribbon batch reads no shared quad");
        assert!(Kind::Quad < Kind::Ribbon, "kinds key separate batches");
    }

    #[test]
    fn interleaved_chains_of_several_emitters_coalesce_into_one_run_each() {
        let (draws, built) = batch(&[(2, 1), (12, 11), (3, 2), (13, 12), (4, 3), (14, 13)]);
        assert_eq!(built.2.len(), 7 * QUAD, "six segments and one gap quad");
        assert_eq!(built.1.len(), 8 * 256, "4 points per chain, none duplicated");
        let slots: Vec<u32> = u32s(&built.3).chunks(6).map(|c| c[0] / 4).collect();
        assert_eq!(slots, [2, 6, 1, 5, 0, 4], "chain A reversed in slots 0..3, the gap quad in 3, chain B in 4..7");
        assert_parity(&draws, &built);
        let (draws, built) = batch(&[(9, 8), (19, 18), (8, 7), (18, 17), (7, 6), (17, 16), (6, 5), (16, 15)]);
        assert_eq!((built.2.len(), built.1.len()), (9 * QUAD, 10 * 256));
        assert_parity(&draws, &built);
    }

    #[test]
    fn a_segment_that_bridges_two_open_runs_stitches_them() {
        let (draws, built) = batch(&[(4, 3), (2, 1), (3, 2)]);
        assert_eq!((built.2.len(), built.1.len()), (3 * QUAD, 4 * 256), "one run: no gap quad, no duplicate point");
        let slots: Vec<u32> = u32s(&built.3).chunks(6).map(|c| c[0] / 4).collect();
        assert_eq!(slots, [0, 2, 1], "indices stay in draw order");
        assert_parity(&draws, &built);
        let (draws, built) = batch(&[(4, 3), (14, 13), (2, 1), (12, 11), (3, 2), (13, 12), (1, 0)]);
        assert_eq!((built.2.len(), built.1.len()), (8 * QUAD, 9 * 256), "two chains, one gap quad");
        assert_parity(&draws, &built);
    }

    #[test]
    fn a_closed_loop_of_segments_keeps_parity() {
        let (draws, built) = batch(&[(2, 1), (3, 2), (1, 3)]);
        assert_parity(&draws, &built);
    }

    /// The former test: the two points unpacked and packed again equal the stream.
    fn round_trips(stream: &[u8]) -> bool {
        let [newer, older] = points(stream);
        pack_soa(&[&newer, &older]) == stream
    }

    #[test]
    fn the_zero_gap_check_equals_the_pack_round_trip() {
        let (bank, stream, own) = draw(5, 4);
        assert!(round_trips(&stream) && only_fields(&stream));
        for at in 0..STREAM {
            for v in [0u8, 1, 0xff] {
                let mut x = stream.clone();
                x[at] = v;
                assert_eq!(only_fields(&x), round_trips(&x), "byte {at} = {v}");
                assert_eq!(batchable(&bank, &x, Some(&own)), round_trips(&x), "byte {at} = {v}");
            }
        }
    }

    #[test]
    fn a_truncated_bank_is_refused_not_a_panic() {
        let (bank, stream, own) = draw(5, 4);
        for len in [0, 100, 512 + 4 * 73, BANK - 1] {
            assert!(!batchable(&bank[..len], &stream, Some(&own)), "bank of {len} bytes");
        }
        assert!(batchable(&bank, &stream, Some(&own)));
    }
}
