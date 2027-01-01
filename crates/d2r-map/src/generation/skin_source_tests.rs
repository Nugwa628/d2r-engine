use super::*;
use crate::generation::object_pose::{skin_meshes, SkinMesh};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 23) as f32 - 1.
    }
}

fn matrix(r: &mut Rng, reach: f32) -> Matrix {
    let q: [f32; 4] = std::array::from_fn(|_| r.unit());
    let l = q.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-3);
    let [x, y, z, w] = q.map(|v| v / l);
    let s: [f32; 3] = std::array::from_fn(|_| 1. + r.unit() * 0.3);
    let rows = [
        [1. - 2. * (y * y + z * z), 2. * (x * y + w * z), 2. * (x * z - w * y)],
        [2. * (x * y - w * z), 1. - 2. * (x * x + z * z), 2. * (y * z + w * x)],
        [2. * (x * z + w * y), 2. * (y * z - w * x), 1. - 2. * (x * x + y * y)],
    ];
    let mut m = [0f32; 16];
    for i in 0..3 {
        for c in 0..3 {
            m[i * 4 + c] = rows[i][c] * s[i];
        }
        m[12 + i] = r.unit() * reach;
    }
    m[15] = 1.;
    m
}

fn mesh(r: &mut Rng, vertices: usize, joints: usize, size: f32) -> SkinSource {
    let mut verts = vec![];
    let mut weights = vec![];
    for i in 0..vertices {
        let mut unit = || {
            let v: [f32; 3] = std::array::from_fn(|_| (r.next() as i8 as f32 / 127.).max(-1.));
            v
        };
        let (normal, tangent) = (unit(), unit());
        verts.push(PreparedSkinVertex {
            pos: std::array::from_fn(|_| r.unit() * size),
            normal: if i % 97 == 0 { [0.; 3] } else { normal },
            tangent,
            nw: r.next() as u8,
            tw: r.next() as u8,
            uv: (r.next() as u32).to_le_bytes(),
        });
        let used = 1 + i % 4;
        let mut w = [0f32; 4];
        (0..used).for_each(|c| w[c] = 0.05 + r.unit().abs());
        let sum: f32 = w.iter().sum();
        let w = if used == 1 { [1., 0., 0., 0.] } else { w.map(|x| (x / sum * 255.).round() / 255.) };
        weights.push((std::array::from_fn(|c| if c < used { r.next() as u32 % joints as u32 } else { 70_000 }), w));
    }
    SkinSource::new(verts, weights, joints)
}

fn rows(source: &SkinSource, skins: &[Matrix]) -> Vec<u8> {
    let m = SkinMesh { name: "m", verts: &source.verts, weights: &source.weights, skins: skins.to_vec(), source: None };
    skin_meshes(&[m], 1., &mut Default::default(), &|_, work| work()).unwrap().remove(0)
}

#[test]
fn joint_box_contains_every_posed_vertex() {
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut grown, mut calm) = (0f32, 0f32);
    for round in 0..400 {
        let joints = 1 + round % 9;
        let size = [0.01, 1., 90.][round % 3];
        let source = mesh(&mut r, 5 + round % 300, joints, size);
        assert_eq!(source.unfit(), None);
        let mut skins: Vec<Matrix> = (0..joints).map(|_| matrix(&mut r, size)).collect();
        if round % 2 == 1 {
            let one = skins[0];
            skins.iter_mut().for_each(|m| *m = std::array::from_fn(|i| if i % 4 == 3 { one[i] } else { one[i] + 0.05 * r.unit() * if i > 11 { size } else { 1. } }));
        }
        let world = matrix(&mut r, 3000.);
        let bytes = rows(&source, &skins);
        for w in [world, d2r_animation::identity()] {
            let real = crate::caster_bounds::raw20_world_aabb(&bytes, &w).unwrap();
            let ours = source.drawn_box(&skins, &w).unwrap();
            for c in 0..3 {
                assert!(ours[0][c] <= real[0][c] && ours[1][c] >= real[1][c], "round {round} axis {c}: {ours:?} around {real:?}");
            }
        }
        let theirs = i16::from_le_bytes([bytes[6], bytes[7]]);
        let (ours, _) = source.scale(&skins).unwrap();
        assert!(ours >= theirs, "round {round}: {ours} below {theirs}");
        let most = if round % 2 == 1 { &mut calm } else { &mut grown };
        *most = most.max(exponent_scale(ours) / exponent_scale(theirs));
    }
    assert!(grown < 6. && calm < 2., "{grown} {calm}");
}

#[test]
fn unfit_mesh_reports_reason() {
    let mut r = Rng(7);
    let good = mesh(&mut r, 9, 3, 1.);
    let with = |change: &dyn Fn(&mut Vec<PreparedSkinVertex>, &mut Vec<([u32; 4], [f32; 4])>)| {
        let (mut v, mut w) = (good.verts.clone(), good.weights.clone());
        change(&mut v, &mut w);
        SkinSource::new(v, w, 3)
    };
    assert!(with(&|_, _| ()).unfit().is_none());
    assert!(with(&|v, _| v.clear()).unfit().is_some());
    assert!(with(&|v, _| v[2].pos[1] = f32::NAN).unfit().is_some());
    assert!(with(&|_, w| w[0].1[0] = -0.5).unfit().is_some());
    assert!(with(&|_, w| w[0].0[0] = 3).unfit().is_some());
    let skins = vec![d2r_animation::identity(); 3];
    assert!(good.scale(&skins).is_some());
    assert!(good.scale(&skins[..2]).is_none(), "mismatched palette");
    let mut broken = skins.clone();
    broken[1][5] = f32::NAN;
    assert!(good.pose_words(&broken, &mut vec![]).is_none());
    let mut words = vec![];
    good.pose_words(&skins, &mut words).unwrap();
    assert_eq!((words.len(), good.card_words().len()), (good.pose_len(), 9 * VERTEX_WORDS));
}
