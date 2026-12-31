// Included from critter_frames to share the real world host and frame stepping.
#[test]
#[ignore = "DX12 under gpu_run, installed assets and translator, native 1920x1080 D32, VeryHigh or Low"]
fn dx12_lut_gholein_lantern_tier_pixels() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(lantern_frames)
        .expect("world thread")
        .join()
        .expect("world thread panicked")
        .expect("lantern glass");
}

fn lantern_frames() -> Result<(), String> {
    use crate::world_host::glass::lantern::Probe;
    use d2r_game::units::HD_UNITS_PER_SUBTILE;
    use d2r_map::generation::collision::SUBTILES_PER_TILE;

    d2r_assets::gamefiles::require();
    let mut host = WorldScene::open(WorldOpenOptions {
        root: d2r_assets::casc::CascSource::locate_game(),
        extent: [1920, 1080],
        backend: "dx12".into(),
        seed: 688935003,
        level: "40".into(),
        difficulty: "0".into(),
    })?;
    let result = (|| -> Result<(), String> {
        host.set_fixed_dt(Some(DT));
        host.install_monsters(&[], 16)?;
        // The street lanterns hang on either side of the stall at this act subtile.
        let plan = std::array::from_fn(|i| {
            let subtile =
                [5112, 5100][i] - i64::from(host.plan_origin_tiles[i]) * SUBTILES_PER_TILE;
            (subtile as f32 + 0.5) * HD_UNITS_PER_SUBTILE
        });
        place(&mut host, plan);
        let mut present = present_into(std::rc::Rc::new(std::cell::RefCell::new(Grab::default())));
        let start = Instant::now();
        host.frame(&mut present)?;
        while !host.resident() || host.scene.glass.pass.is_none() || host.scene.glass.env.is_none()
        {
            if start.elapsed() > Duration::from_secs(90) {
                return Err("lantern scene or glass load timeout".into());
            }
            host.frame(&mut present)?;
        }
        frames(&mut host, &mut present, SETTLE)?;
        for zoom in [-2., 2.] {
            host.rig.reset_view();
            host.rig.zoom(zoom);
            frames(&mut host, &mut present, 25)?;
            let distance = host.rig.foot_distance;
            let probe = Probe::new(host.device(), &host.scene.dev.queue);
            host.scene.glass.lantern_probe = Some(probe);
            host.frame(&mut present)?;
            let probe = host.scene.glass.lantern_probe.take().unwrap();
            probe.check(host.device(), distance);
        }
        Ok(())
    })();
    let closed = host.close();
    result.and(closed)
}
