//! parts B1.2b: the world AABB of one raw20 draw, as `map_shadows::caster_bounds` computes
//! it for the shadow casters. One copy shared by the renderer (packet route) and the thin bank
//! packet producer (bank_template), which writes the AABB into the model reference record because
//! the GPU asset cache keeps no CPU vertex bytes.
//!
//! Arithmetic (must stay bit-identical to the renderer's former inline code):
//! - position: snorm16 x/y/z scaled by `exp2(13 * snorm16 w)`, each snorm `max(-1)`;
//! - world: the first 16 f32 of the draw's root-0 bank bytes (row-vector convention,
//!   `p.x*m[c] + p.y*m[4+c] + p.z*m[8+c] + m[12+c]`, evaluated left to right);
//! - AABB: f32 min/max over every vertex; every bound must be finite.

/// Bytes per raw20 vertex.
pub const RAW20_STRIDE: usize = 20;

/// Object-space position of one raw20 vertex (its first 8 bytes).
pub fn raw20_position(v: &[u8]) -> [f32; 3] {
    let s = |i: usize| (i16::from_le_bytes([v[i * 2], v[i * 2 + 1]]) as f32 / 32767.).max(-1.);
    let k = (13. * s(3)).exp2();
    [s(0) * k, s(1) * k, s(2) * k]
}

/// The world matrix of a draw: the first 16 f32 of its root-0 bank bytes.
pub fn root0_world(root0: &[u8]) -> Result<[f32; 16], String> {
    if root0.len() < 64 {
        return Err(format!("root 0 holds {} bytes, a world matrix needs 64", root0.len()));
    }
    Ok(std::array::from_fn(|k| f32::from_le_bytes(root0[k * 4..k * 4 + 4].try_into().unwrap())))
}

/// Decodes every raw20 vertex position once so repeated placements of the same mesh avoid redundant
/// `ByteView` reads and `exp2` exponent scaling.
pub fn decode_raw20_positions(vertices: &[u8]) -> Result<Vec<[f32; 3]>, String> {
    if vertices.is_empty() || vertices.len() % RAW20_STRIDE != 0 {
        return Err("raw20 caster vertices".into());
    }
    Ok(vertices.chunks_exact(RAW20_STRIDE).map(raw20_position).collect())
}

/// Splits a row-vector 4x4 world matrix into its upper 3x3 linear rows (with exact bit keys) and
/// translation row.
pub fn split_world_linear(world: &[f32; 16]) -> ([f32; 9], [u32; 9], [f32; 3]) {
    let linear = [
        world[0], world[1], world[2],
        world[4], world[5], world[6],
        world[8], world[9], world[10],
    ];
    let bits = linear.map(f32::to_bits);
    let translation = [world[12], world[13], world[14]];
    (linear, bits, translation)
}

/// Oriented AABB `[lo, hi]` of decoded object-space positions under a row-vector 3x3 linear part
/// (translation omitted). Adding the translation afterwards is bit-identical to [`raw20_world_aabb`]
/// for all finite inputs because IEEE-754 float addition is monotonic.
pub fn linear3x3_aabb(positions: &[[f32; 3]], linear: &[f32; 9]) -> Result<[[f32; 3]; 2], String> {
    if positions.is_empty() {
        return Err("raw20 caster vertices".into());
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in positions {
        for c in 0..3 {
            let w = p[0] * linear[c] + p[1] * linear[3 + c] + p[2] * linear[6 + c];
            lo[c] = lo[c].min(w);
            hi[c] = hi[c].max(w);
        }
    }
    if !lo.iter().chain(&hi).all(|x| x.is_finite()) {
        return Err("finite caster bounds".into());
    }
    Ok([lo, hi])
}

/// Translates an oriented AABB by the world translation row, preserving finite-bounds validation.
pub fn translate_aabb(bounds: [[f32; 3]; 2], translation: [f32; 3]) -> Result<[[f32; 3]; 2], String> {
    let lo = std::array::from_fn(|c| bounds[0][c] + translation[c]);
    let hi = std::array::from_fn(|c| bounds[1][c] + translation[c]);
    if !lo.iter().chain(&hi).all(|x| x.is_finite()) {
        return Err("finite caster bounds".into());
    }
    Ok([lo, hi])
}

/// World AABB `[lo, hi]` of raw20 `vertices` under `world`.
pub fn raw20_world_aabb(vertices: &[u8], world: &[f32; 16]) -> Result<[[f32; 3]; 2], String> {
    if vertices.is_empty() || vertices.len() % RAW20_STRIDE != 0 {
        return Err("raw20 caster vertices".into());
    }
    let row = |r: usize| -> [f32; 4] { std::array::from_fn(|c| world[r * 4 + c]) };
    let (x, y, z, at) = (row(0), row(1), row(2), row(3));
    let (mut lo, mut hi) = ([f32::INFINITY; 4], [f32::NEG_INFINITY; 4]);
    let (mut exponent, mut k) = ([0u8; 2], 1f32);
    for v in vertices.chunks_exact(RAW20_STRIDE) {
        let v: &[u8; 8] = v[..8].try_into().expect("a raw20 vertex");
        if [v[6], v[7]] != exponent {
            exponent = [v[6], v[7]];
            k = (13. * (i16::from_le_bytes(exponent) as f32 / 32767.).max(-1.)).exp2();
        }
        let p: [f32; 4] = std::array::from_fn(|i| i32::from(i16::from_le_bytes([v[i * 2], v[i * 2 + 1]])) as f32);
        let p = p.map(|s| s / 32767.).map(|s| if s < -1. { -1. } else { s }).map(|s| s * k);
        let w: [f32; 4] = std::array::from_fn(|c| p[0] * x[c] + p[1] * y[c] + p[2] * z[c] + at[c]);
        lo = std::array::from_fn(|c| if w[c] < lo[c] { w[c] } else { lo[c] });
        hi = std::array::from_fn(|c| if w[c] > hi[c] { w[c] } else { hi[c] });
    }
    let (lo, hi): ([f32; 3], [f32; 3]) = ([lo[0], lo[1], lo[2]], [hi[0], hi[1], hi[2]]);
    if !lo.iter().chain(&hi).all(|x| x.is_finite()) {
        return Err("finite caster bounds".into());
    }
    Ok([lo, hi])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_by_one(vertices: &[u8], world: &[f32; 16]) -> Option<[[f32; 3]; 2]> {
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for v in vertices.chunks_exact(RAW20_STRIDE) {
            let p = raw20_position(v);
            for c in 0..3 {
                let w = p[0] * world[c] + p[1] * world[4 + c] + p[2] * world[8 + c] + world[12 + c];
                lo[c] = lo[c].min(w);
                hi[c] = hi[c].max(w);
            }
        }
        lo.iter().chain(&hi).all(|x| x.is_finite()).then_some([lo, hi])
    }

    #[test]
    fn four_lane_bounds_match_scalar_bit_for_bit() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..600usize {
            let count = 1 + round % 41;
            let mut v = vec![0u8; count * RAW20_STRIDE];
            v.iter_mut().for_each(|b| *b = next() as u8);
            let shared = (next() as i16).to_le_bytes();
            for (i, row) in v.chunks_exact_mut(RAW20_STRIDE).enumerate() {
                match round % 3 {
                    0 => row[6..8].copy_from_slice(&shared),
                    1 => row[6..8].copy_from_slice(&[shared[0].wrapping_add((i / 11) as u8), shared[1]]),
                    _ => {}
                }
                if i % 7 == 0 {
                    row[0..2].copy_from_slice(&i16::MIN.to_le_bytes());
                }
            }
            let mut world: [f32; 16] = std::array::from_fn(|_| (next() % 20001) as f32 / 1000. - 10.);
            if round % 50 == 49 {
                world[13] = f32::NAN;
            }
            let bits = |b: Option<[[f32; 3]; 2]>| b.map(|b| b.map(|p| p.map(|x| (x + 0.).to_bits())));
            assert_eq!(bits(raw20_world_aabb(&v, &world).ok()), bits(one_by_one(&v, &world)), "round {round}, {count} vertices");
        }
    }

    #[test]
    fn identity_world_bounds_the_decoded_positions() {
        let mut v = vec![0u8; 40];
        // vertex 0: x = 1.0 (32767), scale exponent 0; vertex 1: y = -1.0 (-32768 clamps to -1).
        v[0..2].copy_from_slice(&32767i16.to_le_bytes());
        v[22..24].copy_from_slice(&(-32768i16).to_le_bytes());
        let id: [f32; 16] = std::array::from_fn(|k| if k % 5 == 0 { 1. } else { 0. });
        assert_eq!(raw20_world_aabb(&v, &id).unwrap(), [[0., -1., 0.], [1., 0., 0.]]);
        assert!(raw20_world_aabb(&v[..30], &id).is_err());
        assert!(root0_world(&[0; 63]).is_err());
    }

    #[test]
    fn cached_oriented_aabb_matches_raw20_world_aabb_exactly() {
        let mut verts = Vec::with_capacity(RAW20_STRIDE * 64);
        let mut seed = 0x517c_c1b7_2722_0a95u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 48) as i16
        };
        for _ in 0..64 {
            let mut row = [0u8; RAW20_STRIDE];
            for i in 0..4 {
                let s = if i == 3 { next() / 4 } else { next() };
                row[i * 2..i * 2 + 2].copy_from_slice(&s.to_le_bytes());
            }
            verts.extend_from_slice(&row);
        }
        let positions = decode_raw20_positions(&verts).unwrap();
        let matrices: [[f32; 16]; 4] = [
            [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 1234.5, -18.25, 9876.125, 1.],
            [0., 0., -1., 0., 0., 1., 0., 0., 1., 0., 0., 0., -500.75, 42.0, 310.5, 1.],
            [0.6, 0.8, 0., 0., -0.8, 0.6, 0., 0., 0., 0., -1.5, 0., 77.33, -99.1, 0.0, 1.],
            [-2.25, 0.3, -0.7, 0., 0.1, 1.4, 0.9, 0., 0.5, -0.4, 0.8, 0., -12.5, 0.001, 444.4, 1.],
        ];
        for world in &matrices {
            let direct = raw20_world_aabb(&verts, world).unwrap();
            let (linear, _bits, translation) = split_world_linear(world);
            let oriented = linear3x3_aabb(&positions, &linear).unwrap();
            let shifted = translate_aabb(oriented, translation).unwrap();
            assert_eq!(shifted, direct);
        }
        let mut bad_world = matrices[0];
        bad_world[12] = f32::NAN;
        let (linear, _, translation) = split_world_linear(&bad_world);
        let oriented = linear3x3_aabb(&positions, &linear).unwrap();
        assert!(translate_aabb(oriented, translation).is_err());
        assert!(raw20_world_aabb(&verts, &bad_world).is_err());
    }
}
