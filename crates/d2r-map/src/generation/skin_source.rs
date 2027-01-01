//! Shared animated mesh skinning source for GPU compute posing and joint-derived bounds.
use super::object_pose::{exponent_scale, position_exponent, PreparedSkinVertex};

type Matrix = [f32; 16];
pub type Box3 = [[f32; 3]; 2];

pub const VERTEX_WORDS: usize = 12;
pub const POSE_HEAD_WORDS: usize = 4;
pub const JOINT_WORDS: usize = 12;

// Room for single-precision rounding across up to 8 sum terms (~6e-8 each).
const ROUNDING: f32 = 4e-6;

#[derive(Debug)]
pub struct SkinSource {
    pub verts: Vec<PreparedSkinVertex>,
    pub weights: Vec<([u32; 4], [f32; 4])>,
    joints: usize,
    parts: Vec<(usize, Box3)>,
    sums: [f32; 2],
    unfit: Option<&'static str>,
}

impl SkinSource {
    pub fn new(verts: Vec<PreparedSkinVertex>, weights: Vec<([u32; 4], [f32; 4])>, joints: usize) -> Self {
        let mut boxes = vec![[[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]]; joints];
        let mut sums = [f32::INFINITY, f32::NEG_INFINITY];
        let mut unfit = None;
        if verts.is_empty() || verts.len() != weights.len() {
            unfit = Some("no vertices, or not one set of weights each");
        } else if joints > usize::from(u16::MAX) {
            unfit = Some("too many joints");
        }
        for (v, (ids, w)) in verts.iter().zip(&weights) {
            if !v.pos.iter().all(|x| x.is_finite()) || !w.iter().all(|w| *w >= 0. && w.is_finite()) {
                unfit = Some("a position or weight that is no number, or a weight below zero");
                break;
            }
            let sum = w[0] + w[1] + w[2] + w[3];
            sums = [sums[0].min(sum), sums[1].max(sum)];
            for (&id, _) in ids.iter().zip(w).filter(|(_, w)| **w != 0.) {
                let Some(b) = boxes.get_mut(id as usize) else {
                    unfit = Some("a joint outside the mesh's list");
                    continue;
                };
                for c in 0..3 {
                    b[0][c] = b[0][c].min(v.pos[c]);
                    b[1][c] = b[1][c].max(v.pos[c]);
                }
            }
        }
        let parts = boxes.into_iter().enumerate().filter(|(_, b)| b[0][0] <= b[1][0]).collect::<Vec<_>>();
        if unfit.is_none() && parts.is_empty() {
            unfit = Some("no joint moves it");
        }
        Self { verts, weights, joints, parts, sums, unfit }
    }

    pub fn unfit(&self) -> Option<&'static str> {
        self.unfit
    }

    pub fn posed_box(&self, skins: &[Matrix], world: &Matrix) -> Option<Box3> {
        if self.unfit.is_some() || skins.len() != self.joints {
            return None;
        }
        let mut out = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        let mut size = [0f32; 3];
        for (j, b) in &self.parts {
            let m = d2r_animation::multiply(&skins[*j], world);
            for c in 0..3 {
                let (mut mid, mut reach, mut terms) = (m[12 + c], 0., m[12 + c].abs());
                for r in 0..3 {
                    let k = m[r * 4 + c];
                    mid += (b[0][r] + b[1][r]) * 0.5 * k;
                    reach += (b[1][r] - b[0][r]) * 0.5 * k.abs();
                    terms += b[0][r].abs().max(b[1][r].abs()) * k.abs();
                }
                if !(mid.is_finite() && reach.is_finite()) {
                    return None;
                }
                out[0][c] = out[0][c].min(mid - reach);
                out[1][c] = out[1][c].max(mid + reach);
                size[c] = size[c].max(terms);
            }
        }
        for c in 0..3 {
            // Non-unit weight sums pull vertices toward or away from the posed mesh origin.
            let at = world[12 + c];
            let stretched = |v: f32| self.sums.map(|s| s * v + (1. - s) * at);
            let ([a, b], [d, e]) = (stretched(out[0][c]), stretched(out[1][c]));
            let room = (size[c] + at.abs()) * ROUNDING * self.sums[1].max(1.);
            (out[0][c], out[1][c]) = (a.min(b) - room, d.max(e) + room);
        }
        out.iter().flatten().all(|v| v.is_finite()).then_some(out)
    }

    pub fn scale(&self, skins: &[Matrix]) -> Option<(i16, f32)> {
        let b = self.posed_box(skins, &d2r_animation::identity())?;
        let max = b.iter().flatten().fold(0f32, |a, x| a.max(x.abs()));
        let w = position_exponent(max);
        let k = exponent_scale(w);
        (k >= max).then_some((w, k))
    }

    pub fn drawn_box(&self, skins: &[Matrix], world: &Matrix) -> Option<Box3> {
        let mut b = self.posed_box(skins, world)?;
        let step = self.scale(skins)?.1 / 32767.;
        for c in 0..3 {
            let room = (0..3).map(|r| world[r * 4 + c].abs()).sum::<f32>() * step;
            b[0][c] -= room;
            b[1][c] += room;
        }
        Some(b)
    }

    pub fn card_words(&self) -> Vec<u32> {
        let byte = |x: f32| (x * 127.).round() as i8 as u8;
        let mut out = Vec::with_capacity(self.card_len());
        for (v, (ids, w)) in self.verts.iter().zip(&self.weights) {
            out.extend(v.pos.map(f32::to_bits));
            for (n, last) in [(v.normal, v.nw), (v.tangent, v.tw)] {
                out.push(u32::from_le_bytes([byte(n[0]), byte(n[1]), byte(n[2]), last]));
            }
            out.push(u32::from_le_bytes(v.uv));
            out.extend(w.map(f32::to_bits));
            // Zero-weight joint slots may hold arbitrary indices; clamp to 0 because the GPU still reads them.
            let id: [u32; 4] = std::array::from_fn(|c| if w[c] == 0. { 0 } else { ids[c] });
            out.extend([id[0] | id[1] << 16, id[2] | id[3] << 16]);
        }
        out
    }

    pub fn card_len(&self) -> usize {
        self.verts.len() * VERTEX_WORDS
    }

    pub fn pose_len(&self) -> usize {
        POSE_HEAD_WORDS + self.joints * JOINT_WORDS
    }

    pub fn pose_words(&self, skins: &[Matrix], out: &mut Vec<u32>) -> Option<()> {
        let (w, k) = self.scale(skins)?;
        out.extend([self.verts.len() as u32, u32::from(w as u16), k.to_bits(), 0]);
        for m in skins {
            for c in 0..3 {
                out.extend([m[c], m[4 + c], m[8 + c], m[12 + c]].map(f32::to_bits));
            }
        }
        Some(())
    }
}

#[cfg(test)]
#[path = "skin_source_tests.rs"]
mod tests;
