//! Frustum culling helpers and cached donor lookup for forward-rendered map water and glass sections.
use crate::map_actor::{TerrainWindows, donor};
use crate::map_standard::StandardWindow;
use crate::map_viewer::M4;
use serde_json::Value;
use std::collections::BTreeMap;

pub type Box3 = [[f32; 3]; 2];

const ROOM: f32 = 1.;
const WAVE_ROOM: f32 = 4.;

pub fn section_box(points: &[[f32; 3]], indices: &[u32]) -> Option<Box3> {
    let mut b: Option<Box3> = None;
    for i in indices {
        let p = *points.get(*i as usize)?;
        let [lo, hi] = b.get_or_insert([p, p]);
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    b
}

pub fn placed_box(w: &[f32; 16], b: &Box3, reach: f32) -> Box3 {
    let mut r = [[f32::MAX; 3], [f32::MIN; 3]];
    for c in 0..8 {
        let p: [f32; 3] = std::array::from_fn(|k| b[(c >> k) & 1][k]);
        for k in 0..3 {
            let v = p[0] * w[k] + p[1] * w[4 + k] + p[2] * w[8 + k] + w[12 + k];
            r[0][k] = r[0][k].min(v);
            r[1][k] = r[1][k].max(v);
        }
    }
    let grow = reach + ROOM;
    [r[0].map(|v| v - grow), r[1].map(|v| v + grow)]
}

pub fn field_peak(stats: &Value) -> Option<f32> {
    if stats["nonfinite_words"].as_u64()? != 0 {
        return None;
    }
    let mut peak = 0f64;
    for side in ["min", "max"] {
        for v in stats[side].as_array()?.iter().take(3) {
            peak = peak.max(v.as_f64()?.abs());
        }
    }
    Some(peak as f32)
}

pub fn wave_reach(displacement_scale: f32, peak: Option<f32>, w: &[f32; 16]) -> Option<f32> {
    if displacement_scale == 0. {
        return Some(0.);
    }
    let axis = (0..3)
        .map(|r| (w[r * 4].powi(2) + w[r * 4 + 1].powi(2) + w[r * 4 + 2].powi(2)).sqrt())
        .fold(1f32, f32::max);
    Some(WAVE_ROOM * displacement_scale.abs() * peak? * axis).filter(|v| v.is_finite())
}

pub fn seen(b: &Option<Box3>, clip: Option<&M4>) -> bool {
    match (b, clip) {
        (Some(b), Some(clip)) => crate::map_shadows::box_in_clip(b, clip),
        _ => true,
    }
}

#[derive(Default)]
pub struct Donors {
    last: Option<((i32, i32), Option<String>, Option<String>)>,
}

impl Donors {
    pub fn of(
        &mut self,
        at: [f32; 3],
        current: Option<&str>,
        windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows,
    ) -> Option<&str> {
        self.of_with(at, current, || donor(at, current, windows, terrain))
    }

    fn of_with(
        &mut self,
        at: [f32; 3],
        current: Option<&str>,
        find: impl FnOnce() -> Option<String>,
    ) -> Option<&str> {
        let own = d2r_map::map_vfx::owner_window([at[0] as f64, 0., at[2] as f64]);
        if !self.last.as_ref().is_some_and(|(o, c, _)| *o == own && c.as_deref() == current) {
            self.last = Some((own, current.map(str::to_owned), find()));
        }
        self.last.as_ref().and_then(|l| l.2.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turned(k: usize) -> [f32; 16] {
        let (s, c) = (k as f32 * 0.7).sin_cos();
        let (a, m) = (0.6 + k as f32 * 0.3, if k % 2 == 1 { -1. } else { 1. });
        [
            c * a * m, 0., -s * a, 0.,
            0., a, 0., 0.,
            s * a, 0., c * a, 0.,
            40. * k as f32, 2. - k as f32, -30. * k as f32, 1.,
        ]
    }

    #[test]
    fn placed_box_holds_every_point_of_section() {
        let points: Vec<[f32; 3]> = (0..40)
            .map(|i| {
                let i = i as f32;
                [(i * 1.7).sin() * 9., (i * 0.9).cos() * 2., (i * 2.3).sin() * 14.]
            })
            .collect();
        let indices: Vec<u32> = (6..30).collect();
        let b = section_box(&points, &indices).unwrap();
        for k in 0..6 {
            let w = turned(k);
            let placed = placed_box(&w, &b, 0.5);
            for i in &indices {
                let p = points[*i as usize];
                for a in 0..3 {
                    let v = p[0] * w[a] + p[1] * w[4 + a] + p[2] * w[8 + a] + w[12 + a];
                    assert!(
                        placed[0][a] <= v - 1.4 && v + 1.4 <= placed[1][a],
                        "world {k} point {i} axis {a}"
                    );
                }
            }
        }
        assert!(section_box(&points, &[]).is_none() && section_box(&points, &[3, 40]).is_none());
    }

    #[test]
    fn nothing_on_screen_is_left_out_and_most_of_envelope_is_culled() {
        let focus = [2310., 0.5, 205.];
        let f = crate::map_terrain::OriginalCamera::gameplay(focus).unwrap().frame(focus, 0.);
        let clip = d2r_animation::multiply(&f.view, &f.projection);
        let on_screen = |p: [f32; 3]| {
            let q = crate::map_viewer::transform([p[0], p[1], p[2], 1.], &clip);
            q[0].abs() <= q[3] && q[1].abs() <= q[3] && q[2] >= 0. && q[2] <= q[3]
        };
        let (mut all, mut drawn) = (0, 0);
        for x in -32..32 {
            for z in -32..32 {
                let mut w = turned(((x + z) as usize) % 6);
                (w[12], w[13], w[14]) = (focus[0] + x as f32 * 8., 0., focus[2] + z as f32 * 8.);
                let b = [[-4., -0.5, -4.], [4., 0.5, 4.]];
                let is_seen = seen(&Some(placed_box(&w, &b, 0.)), Some(&clip));
                let shown = (0..=8).any(|i| {
                    (0..=8).any(|j| {
                        let p = [i as f32 - 4., 0., j as f32 - 4.];
                        on_screen(std::array::from_fn(|k| {
                            p[0] * w[k] + p[1] * w[4 + k] + p[2] * w[8 + k] + w[12 + k]
                        }))
                    })
                });
                assert!(is_seen || !shown, "a piece at {x}, {z} is on screen and was left out");
                all += 1;
                drawn += usize::from(is_seen);
            }
        }
        assert!(drawn > 20 && drawn * 5 < all, "{drawn} of {all}");
        assert!(seen(&None, Some(&clip)) && seen(&Some([[1e6; 3]; 2]), None));
    }

    #[test]
    fn waves_grow_box_and_unknown_field_draws_always() {
        let stats = serde_json::json!({
            "min": [-1.5, 0.02, -1.4, 1.0],
            "max": [-0.1, 0.6, -0.1, 9.0],
            "nonfinite_words": 0
        });
        assert_eq!(field_peak(&stats), Some(1.5));
        assert_eq!(field_peak(&Value::Null), None);
        assert_eq!(
            field_peak(&serde_json::json!({
                "min": [0.0, 0.0, 0.0, 0.0],
                "max": [0.0, 0.0, 0.0, 0.0],
                "nonfinite_words": 1
            })),
            None
        );
        let mut w = turned(0);
        assert_eq!(wave_reach(0.5, Some(1.5), &w), Some(3.));
        w[5] = 2.;
        assert_eq!(wave_reach(-0.5, Some(1.5), &w), Some(6.));
        assert_eq!(wave_reach(0., None, &w), Some(0.));
        assert_eq!(wave_reach(0.5, None, &w), None);
        assert_eq!(wave_reach(f32::NAN, Some(1.5), &w), None);
    }

    #[test]
    fn donor_is_looked_up_again_for_another_window_or_donor() {
        let mut d = Donors::default();
        let looked = std::cell::Cell::new(0);
        let mut ask = |x: f32, current: Option<&str>, answer: Option<&str>| {
            d.of_with([x, 0., 10.], current, || {
                looked.set(looked.get() + 1);
                answer.map(str::to_owned)
            })
            .map(str::to_owned)
        };
        assert_eq!(ask(10., None, Some("a")).as_deref(), Some("a"));
        assert_eq!(ask(150., None, Some("x")).as_deref(), Some("a"));
        assert_eq!(looked.get(), 1);
        assert_eq!(ask(170., None, Some("b")).as_deref(), Some("b"));
        assert_eq!(ask(170., Some("b"), Some("c")).as_deref(), Some("c"));
        assert_eq!(ask(170., Some("c"), None), None);
        assert_eq!(ask(170., Some("c"), Some("x")), None);
        assert_eq!(looked.get(), 4);
    }
}
