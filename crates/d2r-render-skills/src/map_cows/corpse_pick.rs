//! Select the front drawn monster under the cursor from the last presented pose.
use super::{Cows, DrawState};
use crate::corpse::{CorpseHandle, LivingHandle, drawn_handle, drawn_living};
use crate::map_viewer::{M4, mul, transform};

#[derive(Clone, Copy, PartialEq, Debug)]
enum BodyPick {
    Corpse,
    LivingHostile,
    Friendly,
    MonsterTitle,
    External,
}

impl Cows {
    pub fn corpse_at(
        &self,
        skill: u32,
        vp: &M4,
        pixel: [i32; 2],
        size: [f32; 2],
    ) -> Option<CorpseHandle> {
        self.pick_displayed(vp, pixel, size, BodyPick::Corpse, |id| {
            if crate::ragdoll::is_corpse_airborne(id) {
                return None;
            }
            drawn_handle(skill, id)
        })
    }

    pub fn living_hostile_at(
        &self,
        vp: &M4,
        pixel: [i32; 2],
        size: [f32; 2],
    ) -> Option<LivingHandle> {
        self.pick_displayed(vp, pixel, size, BodyPick::LivingHostile, drawn_living)
    }

    /// Select the foremost living monster or settled corpse independently of the current skill.
    pub fn monster_title_at(&self, vp: &M4, pixel: [i32; 2], size: [f32; 2]) -> Option<(u64, u64)> {
        self.pick_displayed(vp, pixel, size, BodyPick::MonsterTitle, |id| {
            if crate::ragdoll::is_corpse_airborne(id) {
                return None;
            }
            Some((id, crate::corpse::displayed_identity(id)?))
        })
    }

    pub fn friendly_at(&self, vp: &M4, pixel: [i32; 2], size: [f32; 2]) -> Option<[f32; 3]> {
        let id = self.pick_displayed(vp, pixel, size, BodyPick::Friendly, |id| {
            if id & super::companions::FRIENDLY_BIT != 0 {
                Some(id)
            } else {
                crate::map_units::with_units(|reg| {
                    reg.unit(id).filter(|unit| unit.converted() && unit.targetable()).map(|_| id)
                })
            }
        })?;
        let cow = self.kinds.iter().find_map(|kind| kind.cows.get(&id))?;
        Some([cow.pick_world[12], cow.pick_world[13], cow.pick_world[14]])
    }

    /// Supplier keys hit in the last drawn pose. The connected client applies its server-unit
    /// selection flags, lifecycle and object priority to these hits.
    pub fn external_hits(&self, vp: &M4, pixel: [i32; 2], size: [f32; 2]) -> Vec<u64> {
        let mut keys = Vec::new();
        self.pick_displayed_with(
            vp,
            pixel,
            size,
            BodyPick::External,
            |id| {
                if crate::ragdoll::is_corpse_airborne(id) {
                    return None;
                }
                crate::map_external_units::external_key(id)
            },
            |key| keys.push(key),
        );
        keys
    }

    fn pick_displayed<T: Copy>(
        &self,
        vp: &M4,
        pixel: [i32; 2],
        size: [f32; 2],
        pick: BodyPick,
        eligible: impl Fn(u64) -> Option<T>,
    ) -> Option<T> {
        self.pick_displayed_with(vp, pixel, size, pick, eligible, |_| {})
    }

    fn pick_displayed_with<T: Copy>(
        &self,
        vp: &M4,
        pixel: [i32; 2],
        size: [f32; 2],
        pick: BodyPick,
        eligible: impl Fn(u64) -> Option<T>,
        mut on_hit: impl FnMut(T),
    ) -> Option<T> {
        let ndc = [
            2. * (pixel[0] as f32 + 0.5) / size[0] - 1.,
            1. - 2. * (pixel[1] as f32 + 0.5) / size[1],
        ];
        if ndc.iter().any(|v| v.abs() > 1.) {
            return None;
        }
        let mut bodies = Vec::new();
        for kind in &self.kinds {
            for &(id, state) in &kind.states {
                if state != DrawState::Ready {
                    continue;
                }
                if pick == BodyPick::External && crate::map_external_units::external_key(id).is_none() {
                    continue;
                }
                // A Ready id without a drawn body is skipped; it no longer ends the whole pick.
                let Some(cow) = kind.cows.get(&id) else {
                    continue;
                };
                let Some((clip, t)) = cow.skinned else {
                    continue;
                };
                let half = kind.view_h;
                let bounds =
                    [-half, half].map(|d| std::array::from_fn(|i| cow.pick_world[12 + i] + d));
                let body_hit = ray_meets_box(vp, bounds, ndc);
                let item = if matches!(pick, BodyPick::LivingHostile | BodyPick::MonsterTitle | BodyPick::External) {
                    cow.pick_items
                        .iter()
                        .filter_map(|(wi, mi, world)| {
                            let weapon = &kind.weapons[*wi];
                            let mvp = mul(world, vp);
                            if !ray_meets_box(&mvp, weapon.pick_bounds[*mi]?, ndc) {
                                return None;
                            }
                            crate::ground_item::pick::nearest(
                                weapon.models.drawable_meshes(*mi),
                                &mvp,
                                ndc,
                            )
                        })
                        .min_by(f32::total_cmp)
                } else {
                    None
                };
                // The classic facing-independent cursor box (COF bounds or monstats2 hit box).
                let pivot = [cow.pick_world[12], cow.pick_world[13], cow.pick_world[14]];
                // The connected client's units (`External`) take the box too. They had the posed mesh
                // only (user report on zip 19: "Warriv has a way bigger hover box in the game; ours only on his
                // model"); `D2R_HOVER_BOX=0` is the mesh only, as for every pick.
                let classic = kind.hover.hit(clip, pivot, vp, ndc, size);
                if !body_hit && item.is_none() && classic.is_none() {
                    continue;
                }
                let matches = match pick {
                    BodyPick::MonsterTitle => id < 1 << 63 && clip != "death",
                    BodyPick::External => true,
                    BodyPick::Friendly => !matches!(clip, "death" | "dead"),
                    BodyPick::Corpse => id < 1 << 63 && clip == "dead",
                    BodyPick::LivingHostile => id < 1 << 63 && !matches!(clip, "death" | "dead"),
                };
                let handle = if matches { eligible(id) } else { None };
                bodies.push((id, kind, cow, clip, t, handle, body_hit, item, classic));
            }
        }
        if !bodies.iter().any(|body| body.5.is_some()) {
            return None;
        }
        // Every candidate of a monster-title pick.
        let trace = pick == BodyPick::MonsterTitle && hover_trace();
        let mut seen = Vec::new();
        let mut closest = None;
        let fast_pick = crate::map_actor::corpse_pick::fast_cursor_hits_on();
        for (id, kind, cow, clip, t, handle, body_hit, item, classic) in bodies {
            let body = if body_hit && (trace || !fast_pick || (item.is_none() && classic.is_none())) {
                let mvp = mul(&cow.pick_world, vp);
                if fast_pick {
                    if let Some(skin) = cow.pose_skin.as_deref() {
                        kind.set.pick_hit_fast(skin, &mvp, ndc, !trace)
                    } else if clip == "dead" {
                        kind.set
                            .pose_matrices("dead", 0.)
                            .ok()
                            .and_then(|p| kind.set.pick_hit_fast(&p.skin, &mvp, ndc, !trace))
                    } else {
                        kind.set
                            .pose_matrices(clip, f32::from_bits(t))
                            .ok()
                            .and_then(|p| kind.set.pick_hit_fast(&p.skin, &mvp, ndc, !trace))
                    }
                } else {
                    let moving;
                    let pose = if clip == "dead" {
                        kind.dead_pick
                            .get_or_init(|| kind.set.pick_pose("dead", 0.))
                            .as_ref()
                    } else {
                        moving = kind.set.pick_pose(clip, f32::from_bits(t));
                        moving.as_ref()
                    };
                    // A body without a pick pose loses only its mesh candidate (its item and classic box
                    // still count); before, it ended the whole pick, so no other body under the cursor got the title.
                    pose.and_then(|pose| kind.set.pick_depth(pose, &mvp, ndc))
                }
            } else {
                None
            };
            // The bodies hit under the cursor compete by the NDC depth of their pivot (the feet), the order
            // in which the classic game sorts unit sprites for drawing (HYPOTHESIS for the hover choice). The clip w
            // the mesh, weapon and box tests return is 1 for every body under the orthographic on-foot camera, so
            // ordering by it left the highest id to win any overlap. Both viewer projections are reversed-Z (near = 1):
            // a nearer pivot has the larger z / w, so the key is -(z / w).
            let pivot = transform([cow.pick_world[12], cow.pick_world[13], cow.pick_world[14], 1.], vp);
            let key = -(pivot[2] / pivot[3]);
            if trace {
                let at = super::hover_box::pixel_ratio([cow.pick_world[12], cow.pick_world[13], cow.pick_world[14]], vp, size).map(|(_, o, _)| [o[0].round(), o[1].round()]);
                seen.push(format!("{{id {id} {} clip {clip} mesh {body:?} weapon {item:?} box {classic:?} eligible {} pivot px {at:?} key {key:.5}}}", kind.monstats, handle.is_some()));
            }
            let hit = body.is_some() || item.is_some() || classic.is_some();
            if hit && key.is_finite() {
                if let Some(handle) = handle {
                    on_hit(handle);
                }
                if closest.is_none_or(|(depth, old_id, _)| key < depth || (key == depth && id > old_id)) {
                    closest = Some((key, id, handle));
                }
            }
        }
        if trace {
            println!("906 hover-pick {pixel:?}: winner {:?}; candidates {}", closest.map(|(w, id, _)| (id, w)), seen.join(" "));
        }
        closest?.2
    }
}

/// paladin verification trace switch (`D2R_HOVER_TRACE=1`; off by default).
fn hover_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_HOVER_TRACE").is_ok_and(|v| v == "1"))
}

pub(super) fn rigid_bounds(
    meshes: &[crate::map_actor::ActorMesh],
) -> Option<[[f32; 3]; 2]> {
    let mut bounds = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for mesh in meshes.iter().filter(|mesh| !mesh.groups.is_empty()) {
        for row in mesh.raw20.chunks_exact(20) {
            let point = d2r_map::caster_bounds::raw20_position(row);
            for (a, value) in point.into_iter().enumerate() {
                bounds[0][a] = bounds[0][a].min(value);
                bounds[1][a] = bounds[1][a].max(value);
            }
        }
    }
    bounds[0][0].is_finite().then_some(bounds)
}

impl Cows {
    /// paladin verification aid (AUTHORED, scripted hover only): the drawn living monster nearest to
    /// `near` ([x, z]; `kind` = monstats id or "any") and the pixel at `classic` pixels from its pivot
    /// (x right, y down, classic pixels scaled like the hover box), with the mesh and box results there.
    pub fn hover_probe(&self, vp: &M4, size: [f32; 2], near: [f32; 2], kind: &str, classic: [f32; 2]) -> Option<super::hover_box::HoverProbe> {
        let mut best: Option<(f32, u64, &super::KindActors, &super::Cow, &'static str, u32)> = None;
        for k in &self.kinds {
            if kind != "any" && !k.monstats.eq_ignore_ascii_case(kind) {
                continue;
            }
            for &(id, state) in &k.states {
                if state != DrawState::Ready || id >= 1 << 63 {
                    continue;
                }
                let Some(cow) = k.cows.get(&id) else { continue };
                let Some((clip, t)) = cow.skinned else { continue };
                if matches!(clip, "death" | "dead") {
                    continue;
                }
                let d = (cow.pick_world[12] - near[0]).hypot(cow.pick_world[14] - near[1]);
                if best.as_ref().map_or(true, |b| d < b.0) {
                    best = Some((d, id, k, cow, clip, t));
                }
            }
        }
        let (_, id, k, cow, clip, t) = best?;
        let pivot = [cow.pick_world[12], cow.pick_world[13], cow.pick_world[14]];
        let (ratio, origin, _) = super::hover_box::pixel_ratio(pivot, vp, size)?;
        let pixel = [origin[0] + classic[0] * ratio, origin[1] + classic[1] * ratio].map(|p| p.floor() as i32);
        let ndc = [2. * (pixel[0] as f32 + 0.5) / size[0] - 1., 1. - 2. * (pixel[1] as f32 + 0.5) / size[1]];
        let half = k.view_h;
        let bounds = [-half, half].map(|d| std::array::from_fn(|i| cow.pick_world[12 + i] + d));
        let mesh = ray_meets_box(vp, bounds, ndc)
            && k.set.pick_pose(clip, f32::from_bits(t)).as_ref().and_then(|pose| k.set.pick_depth(pose, &mul(&cow.pick_world, vp), ndc)).is_some();
        let classic_hit = k.hover.box_for(clip).and_then(|b| super::hover_box::screen_box_hit(b, pivot, vp, ndc, size)).is_some();
        Some(super::hover_box::HoverProbe {
            id,
            monstats: k.monstats.clone(),
            clip,
            yaw_deg: cow.pick_world[8].atan2(cow.pick_world[10]).to_degrees(),
            pixel,
            mesh,
            classic: classic_hit,
        })
    }
}

fn ray_meets_box(vp: &M4, bounds: [[f32; 3]; 2], ndc: [f32; 2]) -> bool {
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for i in 0..8 {
        let p: [f32; 3] = std::array::from_fn(|a| bounds[(i >> a) & 1][a]);
        let [x, y, _, w] = transform([p[0], p[1], p[2], 1.], vp);
        for (i, d) in [x - ndc[0] * w, y - ndc[1] * w].into_iter().enumerate() {
            min[i] = min[i].min(d);
            max[i] = max[i].max(d);
        }
    }
    (0..2).all(|i| min[i] <= 0. && max[i] >= 0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_units::{UnitKind, UnitRegistry};
    use crate::map_viewer::{DepthConvention, FlyCamera, ORIGINAL_VFOV_DEG, perspective};

    /// Two overlapping living monsters under the orthographic on-foot camera (clip w = 1 for both):
    /// a cursor inside both bodies' classic boxes titles the one whose feet are lower on screen (the front one),
    /// whichever id is larger. Installed Hell Bovine COF boxes.
    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn title_goes_to_the_front_body_under_the_orthographic_camera() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let sheet = |p| String::from_utf8(read(p).unwrap()).unwrap();
        let (kind, _) = crate::map_monsters::kind_from_tables(
            UnitKind::hell_bovine(),
            &sheet("data/global/excel/monstats.txt"),
            &sheet("data/global/excel/monstats2.txt"),
        );
        let (mut actors, kind) = Cows::load(&read, kind, 32).unwrap();
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(kind);
        let focus = [80., 0., 80.];
        let cam = FlyCamera::original_pose(focus);
        let size = [1920., 1080.];
        let vp = mul(&cam.view(), &crate::camera::foot_projection(size[0], size[1], crate::map_viewer::ORIGINAL_MODE1_DISTANCE));
        let screen = |p: [f32; 3]| {
            let [x, y, _, w] = transform([p[0], p[1], p[2], 1.], &vp);
            assert_eq!(w, 1., "orthographic");
            [(x + 1.) * 0.5 * size[0], (1. - y) * 0.5 * size[1]]
        };
        // Both orders of the ids: the front body wins either way.
        for swap in [false, true] {
            let mut positions = [[80., 0., 80.], [84., 0., 84.]];
            if swap {
                positions.swap(0, 1);
            }
            let ids = positions.map(|pos| reg.spawn(k, pos, 0.));
            actors.kinds[0].states.clear();
            actors.kinds[0].cows.clear();
            for (id, pos) in ids.into_iter().zip(positions) {
                actors.kinds[0].states.push((id, DrawState::Ready));
                let pick_world = actors.kinds[0].world(0., pos).unwrap();
                actors.kinds[0].cows.insert(id, super::super::Cow { pick_world, skinned: Some(("neutral", 0)), ..Default::default() });
            }
            let feet = positions.map(screen);
            let front = if feet[0][1] > feet[1][1] { ids[0] } else { ids[1] };
            // A pixel inside both classic boxes: between the two feet, a little above the upper one.
            let pixel = [((feet[0][0] + feet[1][0]) * 0.5) as i32, (feet[0][1].min(feet[1][1]) - 8.) as i32];
            let ndc = [2. * (pixel[0] as f32 + 0.5) / size[0] - 1., 1. - 2. * (pixel[1] as f32 + 0.5) / size[1]];
            for (id, pos) in ids.into_iter().zip(positions) {
                assert!(actors.kinds[0].hover.hit("neutral", pos, &vp, ndc, size).is_some(), "box of {id} at {pixel:?}");
            }
            let title = actors.pick_displayed(&vp, pixel, size, BodyPick::MonsterTitle, Some);
            assert_eq!(title, Some(front), "feet {feet:?} ids {ids:?}");
        }
    }

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn corpse_installed_body_picks_front_registered_death() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let sheet = |p| String::from_utf8(read(p).unwrap()).unwrap();
        let (kind, _) = crate::map_monsters::kind_from_tables(
            UnitKind::hell_bovine(),
            &sheet("data/global/excel/monstats.txt"),
            &sheet("data/global/excel/monstats2.txt"),
        );
        let (mut actors, kind) = Cows::load(&read, kind, 32).unwrap();
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(kind);
        let pos = [80., 0., 80.];
        let [a, b] = std::array::from_fn(|_| reg.spawn(k, pos, 0.));
        let world = actors.kinds[0].world(0., pos).unwrap();
        let cam = FlyCamera::original_pose(pos);
        let vp = mul(
            &cam.view(),
            &perspective(ORIGINAL_VFOV_DEG, DepthConvention::ReversedInfinite),
        );
        let size = [1920., 1080.];
        for id in [a, b] {
            actors.kinds[0].states.push((id, DrawState::Ready));
            actors.kinds[0].cows.insert(
                id,
                super::super::Cow {
                    pick_world: world,
                    skinned: Some(("neutral", 0)),
                    ..Default::default()
                },
            );
        }
        let pick = |r: &UnitRegistry, actors: &Cows, pixel| {
            actors.pick_displayed(&vp, pixel, size, BodyPick::Corpse, |id| crate::corpse::handle_for(r, 74, id))
        };
        assert!(pick(&reg, &actors, [960, 540]).is_none());
        for id in [a, b] {
            reg.damage(id, i32::MAX / 256, "weapon", None);
            actors.kinds[0].cows.get_mut(&id).unwrap().skinned = Some(("dead", 0));
        }
        reg.advance(5.);
        let front = crate::corpse::handle_for(&reg, 74, b).unwrap();
        let mut pixel = None;
        // Search around the projected corpse's feet at the native output extent.
        let [x, y, _, w] = transform([pos[0], pos[1], pos[2], 1.], &vp);
        let anchor = [
            ((1. + x / w) * size[0] * 0.5) as i32,
            ((1. - y / w) * size[1] * 0.5) as i32,
        ];
        'search: for r in 0..16 {
            for i in -r..=r {
                for (dx, dy) in [(i, -r), (i, r), (-r, i), (r, i)] {
                    let p = [anchor[0] + dx * 3, anchor[1] + dy * 3];
                    if pick(&reg, &actors, p) == Some(front) {
                        pixel = Some(p);
                        break 'search;
                    }
                }
            }
        }
        let p = pixel.expect("the installed posed body must be pickable");
        assert!(pick(&reg, &actors, [0, 0]).is_none());
        assert!(crate::corpse::consume_if(&mut reg, 74, front, |_| true));
        assert!(pick(&reg, &actors, p).is_none()); // spent foreground still in the displayed frame
        actors.kinds[0].states.retain(|(id, _)| *id != b);
        let back = crate::corpse::handle_for(&reg, 74, a).unwrap();
        assert_eq!(pick(&reg, &actors, p), Some(back));
        // A spent Revive remains visibly in front of the fresh body.
        let retired = b | (1 << 63);
        let actor = actors.kinds[0].cows.remove(&b).unwrap();
        actors.kinds[0].cows.insert(retired, actor);
        actors.kinds[0].states.push((retired, DrawState::Ready));
        assert_eq!(pick(&reg, &actors, p), None);
        actors.kinds[0].states.retain(|(id, _)| *id != retired);
        assert_eq!(pick(&reg, &actors, p), Some(back));
        let poison_pick = |reg: &UnitRegistry, pixel| {
            actors.pick_displayed(&vp, pixel, size, BodyPick::Corpse, |id| crate::corpse::handle_for(reg, 83, id))
        };
        assert_eq!(poison_pick(&reg, [0, 0]), None);
        let pressed = crate::corpse::with_press(poison_pick(&reg, p).map(|h| (83, h)), || crate::corpse::pressed(83));
        assert_eq!(pressed, Some(back));
        assert!(crate::corpse::consume_if(&mut reg, 83, back, |_| true));
        assert!(reg.unit(a).is_some());
        assert_eq!(poison_pick(&reg, p), None);
        println!(
            "corpse installed hellbovine triangles native-output pixel {p:?}, foreground {front:?}, rear {back:?}"
        );
    }

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn attract_installed_overlapping_poses_and_empty_ground() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let sheet = |p| String::from_utf8(read(p).unwrap()).unwrap();
        let (kind, _) = crate::map_monsters::kind_from_tables(
            UnitKind::hell_bovine(),
            &sheet("data/global/excel/monstats.txt"),
            &sheet("data/global/excel/monstats2.txt"),
        );
        let (mut actors, kind) = Cows::load(&read, kind, 32).unwrap();
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(kind);
        let pos = [80., 0., 80.];
        let cam = FlyCamera::original_pose(pos);
        let near = std::array::from_fn(|i| pos[i] + (cam.eye[i] - pos[i]) * 0.15);
        let front = reg.spawn(k, near, 0.);
        let back = reg.spawn(k, pos, 0.);
        let live = |reg: &UnitRegistry, id| {
            let handle = LivingHandle {
                id,
                life_generation: reg.unit(id)?.life_generation,
            };
            crate::corpse::resolve_living(reg, handle).map(|_| handle)
        };
        let front_handle = live(&reg, front).unwrap();
        let back_handle = live(&reg, back).unwrap();
        let vp = mul(
            &cam.view(),
            &perspective(ORIGINAL_VFOV_DEG, DepthConvention::ReversedInfinite),
        );
        let size = [1920., 1080.];
        let kind = &mut actors.kinds[0];
        for (id, at) in [(front, near), (back, pos)] {
            kind.states.push((id, DrawState::Ready));
            kind.cows.insert(
                id,
                super::super::Cow {
                    pick_world: kind.world(0., at).unwrap(),
                    skinned: Some(("neutral", 0)),
                    ..Default::default()
                },
            );
        }
        // Locate a ray that intersects both installed neutral poses AND the foreground dead pose.
        let model = &kind.set;
        let standing = model.pick_pose("neutral", 0.).unwrap();
        let dead = model.pick_pose("dead", 0.).unwrap();
        let near_vp = mul(&kind.cows[&front].pick_world, &vp);
        let far_vp = mul(&kind.cows[&back].pick_world, &vp);
        let [x, y, _, w] = transform([pos[0], pos[1], pos[2], 1.], &vp);
        let center = [
            ((1. + x / w) * size[0] * 0.5) as i32,
            ((1. - y / w) * size[1] * 0.5) as i32,
        ];
        let p = (0i32..32)
            .flat_map(|r| (-r..=r).flat_map(move |i| [(i, -r), (i, r), (-r, i), (r, i)]))
            .map(|(dx, dy)| [center[0] + 3 * dx, center[1] + 3 * dy])
            .find(|p| {
                let ndc = [
                    2. * (p[0] as f32 + 0.5) / size[0] - 1.,
                    1. - 2. * (p[1] as f32 + 0.5) / size[1],
                ];
                let Some(rear) = model.pick_depth(&standing, &far_vp, ndc) else {
                    return false;
                };
                model
                    .pick_depth(&standing, &near_vp, ndc)
                    .is_some_and(|d| d < rear)
                    && model
                        .pick_depth(&dead, &near_vp, ndc)
                        .is_some_and(|d| d < rear)
            })
            .expect("a common ray through both installed body poses");
        let pick = |actors: &Cows, reg: &UnitRegistry, p| {
            actors.pick_displayed(&vp, p, size, BodyPick::LivingHostile, |id| live(reg, id))
        };
        assert_eq!(pick(&actors, &reg, p), Some(front_handle));
        // A halberd extends beyond the skinned body. Pick an actual drawn triangle at its
        // original neutral socket, outside both bodies, using the normal perspective camera.
        let kind = &actors.kinds[0];
        let wi = kind
            .weapons
            .iter()
            .position(|w| w.variant == "hal")
            .unwrap();
        let weapon = &kind.weapons[wi];
        let bone = &kind.set.pose_matrices("neutral", 0.).unwrap().world[weapon.socket];
        let world = mul(&mul(&weapon.local, bone), &kind.cows[&front].pick_world);
        let mvp = mul(&world, &vp);
        let mut points = Vec::new();
        for mesh in weapon.models.drawable_meshes(0) {
            for g in mesh.groups.iter() {
                let first = g.first_index as usize;
                for tri in mesh.indices[first..first + g.index_count as usize].chunks_exact(3) {
                    let mut centroid = [0.; 2];
                    for index in tri {
                        let i = *index as usize * 20;
                        let [x, y, z] =
                            d2r_map::caster_bounds::raw20_position(&mesh.raw20[i..i + 20]);
                        let [x, y, _, w] = transform([x, y, z, 1.], &mvp);
                        centroid[0] += (1. + x / w) * size[0] / 6.;
                        centroid[1] += (1. - y / w) * size[1] / 6.;
                    }
                    points.push(centroid.map(|v| v as i32));
                }
            }
        }
        points.sort_unstable_by_key(|q| {
            std::cmp::Reverse((q[0] - center[0]).pow(2) + (q[1] - center[1]).pow(2))
        });
        points.dedup();
        let blades: Vec<[i32; 2]> = points
            .into_iter()
            .filter(|q| {
                let ndc = [
                    2. * (q[0] as f32 + 0.5) / size[0] - 1.,
                    1. - 2. * (q[1] as f32 + 0.5) / size[1],
                ];
                crate::ground_item::pick::nearest(weapon.models.drawable_meshes(0), &mvp, ndc)
                    .is_some()
                    && kind.set.pick_depth(&standing, &near_vp, ndc).is_none()
                    && kind.set.pick_depth(&standing, &far_vp, ndc).is_none()
            })
            .collect();
        assert!(!blades.is_empty(), "visible original halberd triangle outside both body silhouettes");
        // The classic hover box (approved v0.0.133) is the COF bound of the whole sprite, weapon included.
        // Where it covers every such blade pixel the body is selected there without the weapon; the weapon-only path
        // is then checked only when a blade pixel lies outside both boxes.
        let outside = blades.iter().copied().find(|q| pick(&actors, &reg, *q).is_none());
        if let Some(blade) = outside {
            assert_eq!(pick(&actors, &reg, blade), None);
            actors.kinds[0]
                .cows
                .get_mut(&front)
                .unwrap()
                .pick_items
                .push((wi, 0, world));
            assert_eq!(pick(&actors, &reg, blade), Some(front_handle));
            assert_eq!(
                actors.pick_displayed(&vp, blade, size, BodyPick::MonsterTitle, |id| live(
                    &reg, id
                )),
                Some(front_handle)
            );
            actors.kinds[0]
                .cows
                .get_mut(&front)
                .unwrap()
                .pick_items
                .clear();
            println!("Installed weapon-only selection at {blade:?}: unit {front}, skill and hover");
        } else {
            for blade in &blades {
                assert_eq!(pick(&actors, &reg, *blade), Some(front_handle), "box covers the blade {blade:?}");
            }
            println!("Installed halberd: all {} blade pixels outside the bodies lie inside the front hover box (weapon-only path covered by the box)", blades.len());
        }
        crate::corpse::with_living_press(73, pick(&actors, &reg, p), || {
            assert_eq!(crate::corpse::pressed_living(73), Some(front_handle));
            assert_eq!(crate::corpse::pressed_living(86), None);
        });
        assert_eq!(pick(&actors, &reg, [0, 0]), None);
        reg.damage(front, i32::MAX / 256, "weapon", None);
        reg.advance(5.);
        assert_eq!(pick(&actors, &reg, p), None); // old foreground draw still occludes
        actors.kinds[0].cows.get_mut(&front).unwrap().skinned = Some(("dead", 0));
        assert_eq!(pick(&actors, &reg, p), None);
        let corpse = actors.pick_displayed(&vp, p, size, BodyPick::Corpse, |id| {
            crate::corpse::handle_for(&reg, 74, id)
        });
        assert_eq!(corpse.unwrap().id, front);
        actors.kinds[0].states.retain(|(id, _)| *id != front);
        assert_eq!(pick(&actors, &reg, p), Some(back_handle));
        println!(
            "Attract installed posed overlap at {p:?}: front {front_handle:?}, corpse blocks, exposed rear {back_handle:?}"
        );
    }

    #[test]
    fn charsi_pick_pose_bounds() {
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let sheet = |p| String::from_utf8(read(p).unwrap()).unwrap();
        let (kind, _) = crate::map_monsters::kind_from_tables(
            UnitKind::blank("charsi", "npc/charsi"),
            &sheet("data/global/excel/monstats.txt"),
            &sheet("data/global/excel/monstats2.txt"),
        );
        let (k, _) = super::super::KindActors::load_tier_body_at(
            &read,
            kind,
            0,
            true,
            "data/hd/character/npc/charsi.json".into(),
        )
        .map_err(|e| e.into_reason())
        .unwrap();
        println!("charsi view_h={} hover={}", k.view_h, k.hover.summary());
        for clip in ["neutral", "skill1", "walk"] {
            if let Ok(d) = k.set.duration(clip) {
                let mut gmin = [f32::INFINITY; 3];
                let mut gmax = [f32::NEG_INFINITY; 3];
                let mut far_meshes = Vec::new();
                for step in 0..=20 {
                    let t = d * step as f32 / 20.0;
                    if let Some(pose) = k.set.pick_pose(clip, t) {
                        for (mi, verts) in pose.0.iter().enumerate() {
                            let mut mn = [f32::INFINITY; 3];
                            let mut mx = [f32::NEG_INFINITY; 3];
                            for v in verts {
                                for a in 0..3 {
                                    mn[a] = mn[a].min(v[a]);
                                    mx[a] = mx[a].max(v[a]);
                                    gmin[a] = gmin[a].min(v[a]);
                                    gmax[a] = gmax[a].max(v[a]);
                                }
                            }
                            if step == 0 || mn[1] < -2.0 || mx[1] > 12.0 || mn[0].abs() > 10.0 || mx[0].abs() > 10.0 || mn[2].abs() > 10.0 || mx[2].abs() > 10.0 {
                                far_meshes.push((step, mi, mn, mx));
                            }
                        }
                    }
                }
                println!("clip={clip} dur={d:.3} global min={gmin:?} max={gmax:?} outlier_samples={}", far_meshes.len());
                for (step, mi, mn, mx) in far_meshes.iter().take(25) {
                    println!("  step={step} mesh[{mi}]: min={mn:?} max={mx:?}");
                }
            }
        }
        // Regression: sweeping pixels 150..500 px below Charsi's feet must NEVER hit her collapsed neutral Sword_meshShape.
        let focus = [80., 0., 80.];
        let cam = FlyCamera::original_pose(focus);
        let size = [1920., 1080.];
        let vp = mul(&cam.view(), &crate::camera::foot_projection(size[0], size[1], crate::map_viewer::ORIGINAL_MODE1_DISTANCE));
        let world = k.world(0., focus).unwrap();
        let mvp = mul(&world, &vp);
        let pose = k.set.pick_pose("neutral", 0.5).unwrap();
        let [px, py, _, pw] = transform([focus[0], focus[1], focus[2], 1.], &vp);
        let origin = [(px / pw + 1.) * 0.5 * size[0], (1. - py / pw) * 0.5 * size[1]];
        for dy in (120..=480).step_by(20) {
            for dx in (-200..=200).step_by(20) {
                let x = origin[0] + dx as f32;
                let y = origin[1] + dy as f32;
                let ndc = [2. * (x + 0.5) / size[0] - 1., 1. - 2. * (y + 0.5) / size[1]];
                assert!(
                    k.set.pick_depth(&pose, &mvp, ndc).is_none(),
                    "false Charsi mesh hit at offset ({dx}, {dy}) px below feet"
                );
            }
        }
    }
}
