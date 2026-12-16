//! Host `scene.intersect` raycast provider for world-contact particle collision.
//!
//! Answers PopcornFX `scene.intersect(origin, direction, length, [enable], [filter], SceneCtx)`
//! queries against horizontal terrain ground planes (`y = ground_y`) in the effect's simulation
//! coordinate space (Y-up).

/// Contact result of one `scene.intersect` raycast against host world geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneHit {
    /// Hit distance along the unit ray direction from `origin` to the contact point (in `[0, length]`).
    pub distance: f32,
    /// Contact point `[x, ground_y, z]` in the effect's simulation space.
    pub point: [f32; 3],
    /// Unit surface normal at the contact point (`[0.0, 1.0, 0.0]` for a horizontal ground plane).
    pub normal: [f32; 3],
}

/// Host world collision geometry answered by `scene.intersect` inside the particle VM.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SceneCollider {
    /// Horizontal ground plane `y = ground_y` in the effect's simulation coordinate space,
    /// with upward surface normal `[0.0, 1.0, 0.0]`.
    GroundPlane { ground_y: f32 },
}

impl SceneCollider {
    /// Bitwise equality matching `InstanceConfig` identity checks.
    pub fn same_bits(a: Option<Self>, b: Option<Self>) -> bool {
        match (a, b) {
            (None, None) => true,
            (
                Some(Self::GroundPlane { ground_y: ay }),
                Some(Self::GroundPlane { ground_y: by }),
            ) => ay.to_bits() == by.to_bits(),
            _ => false,
        }
    }

    /// Intersect the ray segment `origin + t * normalize(direction)` for `t in [0, length]`.
    ///
    /// Returns `Some(SceneHit)` only when the ray segment actually crosses the ground plane
    /// from above (`origin[1] >= ground_y` and moving downward `dir[1] < 0`) within `[0, length]`.
    /// Rays staying above ground, moving upward or parallel, degenerate rays, or rays starting
    /// below the ground plane return `None` (miss).
    pub fn intersect(&self, origin: [f32; 3], direction: [f32; 3], length: f32) -> Option<SceneHit> {
        if !length.is_finite()
            || length <= 0.0
            || !origin.iter().all(|v| v.is_finite())
            || !direction.iter().all(|v| v.is_finite())
        {
            return None;
        }
        let d_len_sq =
            direction[0] * direction[0] + direction[1] * direction[1] + direction[2] * direction[2];
        if !d_len_sq.is_finite() || d_len_sq < 1e-12 {
            return None;
        }
        let inv_len = 1.0 / d_len_sq.sqrt();
        let dir = [
            direction[0] * inv_len,
            direction[1] * inv_len,
            direction[2] * inv_len,
        ];
        match *self {
            Self::GroundPlane { ground_y } => {
                if !ground_y.is_finite() {
                    return None;
                }
                // Only downward-traveling rays can strike the top face of the horizontal plane.
                if dir[1] >= -1e-7 {
                    return None;
                }
                // Rays starting below the ground plane do not cross from above.
                if origin[1] < ground_y {
                    return None;
                }
                let t = (ground_y - origin[1]) / dir[1];
                if !t.is_finite() || t < 0.0 || t > length {
                    return None;
                }
                let point = [origin[0] + dir[0] * t, ground_y, origin[2] + dir[2] * t];
                Some(SceneHit {
                    distance: t,
                    point,
                    normal: [0.0, 1.0, 0.0],
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pvm::{
        bind::{FunctionBinding, LayerProgram, Program},
        funcs::FnKind,
        runtime::Particle,
        vm::{self, Ins, OwnerHost, Run, Rv, Scratch, TickHost, bank},
    };

    const fn encode_reg(bank: u8, local: u16) -> u32 {
        ((bank as u32) << 24) | (1u32 << 16) | (local as u32)
    }

    #[test]
    fn rays_above_ground_return_miss() {
        let collider = SceneCollider::GroundPlane { ground_y: -2.0 };
        // Downward ray that stops short of y = -2.0.
        assert_eq!(collider.intersect([1.0, 0.0, 3.0], [0.0, -1.0, 0.0], 1.5), None);
        // Horizontal ray above ground.
        assert_eq!(collider.intersect([1.0, 0.5, 3.0], [1.0, 0.0, 0.0], 10.0), None);
        // Upward ray above ground.
        assert_eq!(collider.intersect([1.0, -1.0, 3.0], [0.0, 1.0, 0.0], 10.0), None);
        // Upward ray starting exactly on the ground plane.
        assert_eq!(collider.intersect([1.0, -2.0, 3.0], [0.0, 1.0, 0.0], 5.0), None);
        // Ray starting below ground moving down or up.
        assert_eq!(collider.intersect([1.0, -2.5, 3.0], [0.0, -1.0, 0.0], 5.0), None);
        assert_eq!(collider.intersect([1.0, -2.5, 3.0], [0.0, 1.0, 0.0], 5.0), None);
        // Zero length / zero direction / NaN inputs.
        assert_eq!(collider.intersect([0.0, 0.0, 0.0], [0.0, -1.0, 0.0], 0.0), None);
        assert_eq!(collider.intersect([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 5.0), None);
        assert_eq!(collider.intersect([0.0, f32::NAN, 0.0], [0.0, -1.0, 0.0], 5.0), None);
    }

    #[test]
    fn rays_crossing_ground_return_exact_distance_point_and_normal() {
        let collider = SceneCollider::GroundPlane { ground_y: -2.0 };

        // Vertical downward crossing.
        let hit = collider
            .intersect([4.0, -1.25, -3.0], [0.0, -1.0, 0.0], 1.0)
            .expect("vertical ray crossing y = -2.0 must hit");
        assert!((hit.distance - 0.75).abs() < 1e-6, "got {}", hit.distance);
        assert_eq!(hit.normal, [0.0, 1.0, 0.0]);
        assert!((hit.point[0] - 4.0).abs() < 1e-6);
        assert_eq!(hit.point[1], -2.0);
        assert!((hit.point[2] - (-3.0)).abs() < 1e-6);

        // Angled downward crossing (3-4-5 triangle: dx = 3, dy = -4 -> unit [0.6, -0.8, 0]).
        let hit = collider
            .intersect([1.0, -0.4, 2.0], [3.0, -4.0, 0.0], 2.5)
            .expect("angled ray crossing y = -2.0 must hit");
        // Drop is 1.6 along dy = -0.8 => distance = 2.0, contact x = 1.0 + 0.6 * 2.0 = 2.2.
        assert!((hit.distance - 2.0).abs() < 1e-5, "got {}", hit.distance);
        assert_eq!(hit.normal, [0.0, 1.0, 0.0]);
        assert!((hit.point[0] - 2.2).abs() < 1e-5, "got {:?}", hit.point);
        assert_eq!(hit.point[1], -2.0);
        assert!((hit.point[2] - 2.0).abs() < 1e-5);

        // Positive world ground elevation (e.g., elevated terrace y = 3.5).
        let terrace = SceneCollider::GroundPlane { ground_y: 3.5 };
        let hit = terrace
            .intersect([0.0, 4.0, 0.0], [0.0, -1.0, 0.0], 0.5)
            .expect("exact endpoint touch at y = 3.5 must hit");
        assert!((hit.distance - 0.5).abs() < 1e-6);
        assert_eq!(hit.point, [0.0, 3.5, 0.0]);
        assert_eq!(hit.normal, [0.0, 1.0, 0.0]);
    }

    fn run_vm_scene_intersect(
        host: &TickHost,
        origin: [f32; 3],
        dir: [f32; 3],
        length: f32,
        enable: bool,
    ) -> [f32; 4] {
        let r_ret = encode_reg(bank::FLOAT4, 0);
        let r_origin = encode_reg(bank::FLOAT3, 1);
        let r_dir = encode_reg(bank::FLOAT3, 2);
        let r_len = encode_reg(bank::FLOAT, 3);
        let r_en = encode_reg(bank::BOOL, 4);
        let r_filter = encode_reg(bank::INT, 5);

        let ins = Ins {
            op: 0x53,
            argc: 5,
            o: [0, u32::MAX, 0, 5, r_ret],
            extra: vec![
                0, r_origin, 0, r_dir, 0, r_len, 0, r_en, 0, r_filter,
            ],
            sampler_index: None,
        };
        let prog = Program {
            has_code: true,
            instructions: vec![ins],
            functions: vec![FunctionBinding {
                symbol: "scene.intersect_float3_float3_float_bool_int_SceneCtx".into(),
                kind: FnKind::SceneIntersect,
            }],
            ..Default::default()
        };
        let layer = LayerProgram::default();

        let mut regs: [Vec<Rv>; 4] = [
            Vec::new(),
            vec![Rv::default(); 6],
            Vec::new(),
            Vec::new(),
        ];
        let mut rv_origin = Rv::typed(bank::FLOAT3, 3);
        let mut rv_dir = Rv::typed(bank::FLOAT3, 3);
        for c in 0..3 {
            rv_origin.setf(c, origin[c]);
            rv_dir.setf(c, dir[c]);
        }
        let mut particle = Particle::new([0, 0, 0, 0]);
        let mut ext = Vec::new();
        let mut scratch = Scratch::default();
        let mut lights = Default::default();
        let mut decals = Default::default();
        let mut models = Default::default();
        let owner = OwnerHost {
            scale: 1.0,
            has_owner: false,
            q: [0.0, 0.0, 0.0, 1.0],
            velocity: [0.0; 3],
            posed: false,
            cur: Default::default(),
            prev: Default::default(),
            step_dt: 1.0 / 60.0,
        };

        let mut run = Run {
            lane: 0,
            source: None,
            context: None,
            payload: None,
            prog: &prog,
            layer: &layer,
            regs: &mut regs,
            ext: &mut ext,
            p: &mut particle,
            s: &mut scratch,
            host,
            owner: &owner,
            lights: &mut lights,
            decals: &mut decals,
            models: &mut models,
            effect_id: 1,
            queue: None,
            in_init: false,
            probe_state: None,
            update_context: Default::default(),
        };
        run.write(r_origin, rv_origin).unwrap();
        run.write(r_dir, rv_dir).unwrap();
        run.write(r_len, Rv::scalar(length)).unwrap();
        let mut rv_en = Rv::typed(bank::BOOL, 1);
        rv_en.seti(0, if enable { -1 } else { 0 });
        run.write(r_en, rv_en).unwrap();
        run.write(r_filter, Rv::scalar_i(0)).unwrap();

        vm::run(&prog.instructions, &mut run).unwrap();
        let out = run.read(r_ret).unwrap();
        [out.f(0), out.f(1), out.f(2), out.f(3)]
    }

    fn base_host(no_scene_hit: bool, scene_collider: Option<SceneCollider>) -> TickHost {
        TickHost {
            source_scene_side: None,
            effect_age: 0.0,
            effect_is_running: true,
            scene_l2w: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            camera_position: [0.0, 5.0, -10.0],
            camera_basis: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            teleported: false,
            owner_teleporting: false,
            native_axes: true,
            no_scene_hit,
            scene_collider,
        }
    }

    #[test]
    fn vm_scene_intersect_uses_ground_collider_and_respects_mask_and_no_hit() {
        let host = base_host(false, Some(SceneCollider::GroundPlane { ground_y: -1.5 }));
        // Mid-air ray above y = -1.5 returns miss (+inf).
        let miss = run_vm_scene_intersect(&host, [0.0, 0.0, 0.0], [0.0, -1.0, 0.0], 1.0, true);
        assert!(miss[3].is_infinite() && miss[3].is_sign_positive(), "expected +inf miss, got {miss:?}");

        // Ray crossing y = -1.5 returns exact hit distance + normal [0, 1, 0].
        let hit = run_vm_scene_intersect(&host, [0.0, -1.0, 0.0], [0.0, -1.0, 0.0], 1.0, true);
        assert_eq!([hit[0], hit[1], hit[2]], [0.0, 1.0, 0.0]);
        assert!((hit[3] - 0.5).abs() < 1e-6, "expected 0.5, got {hit:?}");

        // Disabled lane (bool = false) returns miss even when crossing ground.
        let masked = run_vm_scene_intersect(&host, [0.0, -1.0, 0.0], [0.0, -1.0, 0.0], 1.0, false);
        assert!(masked[3].is_infinite() && masked[3].is_sign_positive(), "expected +inf for masked lane, got {masked:?}");

        // Explicit no_scene_hit takes precedence over collider.
        let no_hit_host = base_host(true, Some(SceneCollider::GroundPlane { ground_y: -1.5 }));
        let no_hit = run_vm_scene_intersect(&no_hit_host, [0.0, -1.0, 0.0], [0.0, -1.0, 0.0], 1.0, true);
        assert!(no_hit[3].is_infinite() && no_hit[3].is_sign_positive());

        // Legacy reference stub (no collider, no_scene_hit = false) stays zero.
        let stub_host = base_host(false, None);
        let stub = run_vm_scene_intersect(&stub_host, [0.0, 0.0, 0.0], [0.0, -1.0, 0.0], 1.0, true);
        assert_eq!(stub, [0.0, 0.0, 0.0, 0.0]);
    }

    /// Reads an installed particle program's decal layer positions (world-Y in simulation space)
    /// when simulated above a horizontal ground plane `y = ground_y`.
    fn collect_decal_ys(
        program: std::sync::Arc<crate::pvm::EffectProgram>,
        decal_layer: usize,
        cfg: crate::pvm::InstanceConfig,
        host_int: Option<(&str, i32)>,
        ticks: usize,
    ) -> Vec<(usize, f32)> {
        let plans = crate::pvm::capture::plan(&program).unwrap();
        let pos_slot = plans[decal_layer]
            .inputs
            .iter()
            .find(|p| p.semantic == 0 && p.name.is_empty())
            .and_then(|p| p.slot)
            .expect("decal Position slot (semantic 0)") as usize;
        let mut vm = crate::pvm::EffectInstance::new(program, cfg).unwrap();
        if let Some((k, v)) = host_int {
            vm.set_host_int(k, v).unwrap();
        }
        let mut out = Vec::new();
        for tick in 1..=ticks {
            vm.tick_frame(1.0 / 60.0).unwrap();
            let pool = &vm.pools[decal_layer];
            for (i, p) in pool.particles.iter().enumerate() {
                if !p.is_dead() {
                    let y = pool.ext[i * pool.ext_count + pos_slot].f(1);
                    out.push((tick, y));
                }
            }
        }
        out
    }

    #[test]
    fn installed_ground_plane_contact_emits_decals_on_ground_not_mid_air() {
        let files = d2r_assets::gamefiles::require();

        // 1. Maggot Baby Attack 2: layer 4 slime decal emits only when spray hits y = ground_y.
        let maggot_bytes = files
            .read("data/hd/vfx/particles/character/enemy/maggotbaby1/vfx_maggotbaby1_attack2.particles")
            .unwrap();
        let maggot_prog = std::sync::Arc::new(crate::pvm::EffectProgram::bind(&maggot_bytes).unwrap());
        let maggot_ground_y = -1.5f32;
        let maggot_decals = collect_decal_ys(
            maggot_prog.clone(),
            4,
            crate::pvm::InstanceConfig {
                native_axes: true,
                scene_collider: Some(SceneCollider::GroundPlane {
                    ground_y: maggot_ground_y,
                }),
                ..Default::default()
            },
            None,
            120,
        );
        assert!(
            !maggot_decals.is_empty(),
            "maggotbaby1 attack2 layer 4 slime decals should emit on ground contact"
        );
        // Must not spawn mid-air at the head (y ~ 0.0) on tick 1..2; decals must sit near ground_y.
        let maggot_first_tick = maggot_decals[0].0;
        let maggot_min_y = maggot_decals.iter().map(|&(_, y)| y).fold(f32::INFINITY, f32::min);
        let maggot_max_y = maggot_decals.iter().map(|&(_, y)| y).fold(f32::NEG_INFINITY, f32::max);
        println!(
            "maggotbaby1_attack2 L4 decals: {} samples, first_tick={maggot_first_tick}, y=[{maggot_min_y:.3}, {maggot_max_y:.3}] (ground_y={maggot_ground_y})",
            maggot_decals.len()
        );
        assert!(
            maggot_first_tick > 2,
            "maggotbaby1 layer 4 decal spawned too early (tick {maggot_first_tick}), likely mid-air"
        );
        for &(tick, y) in &maggot_decals {
            assert!(
                (y - maggot_ground_y).abs() < 0.35,
                "maggotbaby1 layer 4 decal at tick {tick} landed at y={y:.3}, expected near ground_y={maggot_ground_y}"
            );
        }
        // Contrast with no_scene_hit = true: zero layer-4 decals.
        let maggot_no_hit = collect_decal_ys(
            maggot_prog,
            4,
            crate::pvm::InstanceConfig {
                native_axes: true,
                no_scene_hit: true,
                ..Default::default()
            },
            None,
            120,
        );
        assert!(maggot_no_hit.is_empty(), "no_scene_hit must suppress layer 4 slime decals");

        // 2. Fallen Bloodspray: layer 5 blood decal emits on ground contact y = -2.0 instead of neck y = 0.0.
        let fallen_bytes = files
            .read("data/hd/vfx/particles/character/enemy/fallen1/death/vfx_fallen_bloodspray.particles")
            .unwrap();
        let fallen_prog = std::sync::Arc::new(crate::pvm::EffectProgram::bind(&fallen_bytes).unwrap());
        let fallen_ground_y = -2.0f32;
        let fallen_decals = collect_decal_ys(
            fallen_prog,
            5,
            crate::pvm::InstanceConfig {
                native_axes: true,
                scene_collider: Some(SceneCollider::GroundPlane {
                    ground_y: fallen_ground_y,
                }),
                ..Default::default()
            },
            None,
            120,
        );
        assert!(
            !fallen_decals.is_empty(),
            "fallen bloodspray layer 5 decals should emit on ground contact"
        );
        let fallen_first_tick = fallen_decals[0].0;
        let fallen_min_y = fallen_decals.iter().map(|&(_, y)| y).fold(f32::INFINITY, f32::min);
        let fallen_max_y = fallen_decals.iter().map(|&(_, y)| y).fold(f32::NEG_INFINITY, f32::max);
        println!(
            "fallen_bloodspray L5 decals: {} samples, first_tick={fallen_first_tick}, y=[{fallen_min_y:.3}, {fallen_max_y:.3}] (ground_y={fallen_ground_y})",
            fallen_decals.len()
        );
        assert!(
            fallen_first_tick > 2,
            "fallen bloodspray layer 5 decal spawned too early (tick {fallen_first_tick}), likely mid-air"
        );
        for &(tick, y) in &fallen_decals {
            assert!(
                (y - fallen_ground_y).abs() < 0.35,
                "fallen bloodspray layer 5 decal at tick {tick} landed at y={y:.3}, expected near ground_y={fallen_ground_y}"
            );
        }

        // 3. Duriel Death & Duriel Death Gush simulate cleanly with ground-plane collision.
        for (path, host_int, ground_y) in [
            (
                "data/hd/vfx/particles/character/enemy/duriel/duriel_death.particles",
                Some(("__a_MonsterState", 0)),
                0.0f32,
            ),
            (
                "data/hd/vfx/particles/character/enemy/duriel/duriel_death_gush.particles",
                None,
                -3.0f32,
            ),
        ] {
            let bytes = files.read(path).unwrap();
            let prog = std::sync::Arc::new(crate::pvm::EffectProgram::bind(&bytes).unwrap());
            let mut vm = crate::pvm::EffectInstance::new(
                prog,
                crate::pvm::InstanceConfig {
                    native_axes: true,
                    scene_collider: Some(SceneCollider::GroundPlane { ground_y }),
                    ..Default::default()
                },
            )
            .unwrap();
            if let Some((k, v)) = host_int {
                vm.set_host_int(k, v).unwrap();
            }
            let mut max_live = 0usize;
            for _ in 0..90 {
                vm.tick_frame(1.0 / 60.0).unwrap();
                max_live = max_live.max(
                    vm.pools
                        .iter()
                        .map(|p| p.particles.iter().filter(|q| !q.is_dead()).count())
                        .sum(),
                );
            }
            assert!(max_live > 0, "{path} should simulate live particles under GroundPlane collider");
        }
    }
}
