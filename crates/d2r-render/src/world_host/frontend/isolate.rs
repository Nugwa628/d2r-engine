//! The front-end stage's atmosphere mode, and isolation cases for the select stage's sky and tower
//! brightness (`frontend-stage --isolate`).
//! - The stage applies the atmosphere in the original oFrontEnd height-fog mode 2 (permutations 10/25, world Y from
//!   the scene depth; `AtmospherePrograms::prepare_frontend`): entering oFrontEnd sets the renderer's height-fog
//!   mode to 2 (STATIC), and a retail Act II
//!   character-select capture runs `ps_atmosphere_apply` permutation 25. Default ON since report 29; `D2R_FE_FOG2=0` keeps the gameplay mode 1 of the shared scene,
//!   whose height map is a cleared stand-in, so its height-fog term drops out.
//! - Isolation cases (diagnosis only, nothing tuned): `asis` (the stage default), `fog1` / `fog2` (that mode),
//! - `noclouds` / `nofx`: the stage's clouds particle program / every particle program not drawn (the stash of
//!   `--fx-off`).
//! - `nobloom` / `noatmo`: the display chain without the 13 bloom draws / without the atmosphere apply
//!   (`map_display::STAGES`, the runtime form of the `D2R_DISPLAY_STAGES` toggles).
//! - `noibl`: the environment setter rows with IBL intensity 0 (the widget profile's 0.4), for every draw that reads
//!   them (`map_environment::NOIBL`): is the sky's excess the IBL ambient on its lightMask-0 draw?
//! The grading LUT is not a case: the installed `default.dds` is an identity cube (CPU check, report 28).
use crate::map_atmosphere::{AtmospherePrograms, MapAtmosphere};
use std::sync::atomic::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Case {
    /// Some(true): mode 2, Some(false): mode 1, None: the stage default.
    pub fog2: Option<bool>,
    pub nobloom: bool,
    pub noatmo: bool,
    /// The stage's clouds particle program (`*_clouds`) not drawn.
    pub noclouds: bool,
    /// No particle program drawn.
    pub nofx: bool,
    /// IBL intensity 0 in the environment rows.
    pub noibl: bool,
}

impl Case {
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut c = Self::default();
        for w in s.split('+').filter(|w| !w.is_empty() && *w != "asis") {
            match w {
                "fog2" => c.fog2 = Some(true),
                "fog1" => c.fog2 = Some(false),
                "nobloom" => c.nobloom = true,
                "noatmo" => c.noatmo = true,
                "noclouds" => c.noclouds = true,
                "nofx" => c.nofx = true,
                "noibl" => c.noibl = true,
                _ => return Err(format!("--isolate: unknown case word {w:?} (asis, fog1, fog2, nobloom, noatmo, noclouds, nofx, noibl)")),
            }
        }
        Ok(c)
    }
}

/// `D2R_FE_FOG2=0`: the stage keeps the gameplay height-fog mode 1 (the state before report 29).
pub fn stage_fog2() -> bool {
    std::env::var("D2R_FE_FOG2").map_or(true, |v| v != "0")
}

/// The atmosphere not in use: the gameplay one while `fog2` holds, else the mode-2 one once it was built.
#[derive(Default)]
pub struct Isolate {
    other: Option<MapAtmosphere>,
    fog2: bool,
}

impl Isolate {
    /// Whether the active front-end atmosphere is oFrontEnd height-fog mode 2.
    pub fn fog2(&self) -> bool {
        self.fog2
    }

    /// Re-synchronizes isolation state after a live resize replaces `scene.atmosphere`.
    pub fn reset_after_resize(&mut self, fog2: bool) {
        self.other = None;
        self.fog2 = fog2;
    }

    /// The stage's own mode at the open: mode 2 unless `D2R_FE_FOG2=0`.
    pub fn open(&mut self, scene: &mut crate::world_host::scene::Scene) -> Result<(), String> {
        let on = stage_fog2();
        println!("realm front-end atmosphere: height-fog mode {} (oFrontEnd mode 2 {}; D2R_FE_FOG2=0 off)",
            if on { 2 } else { 1 }, if on { "ON" } else { "OFF" });
        self.apply(scene, Case::default())
    }

    pub fn apply(&mut self, scene: &mut crate::world_host::scene::Scene, case: Case) -> Result<(), String> {
        crate::map_display::STAGES.store(u8::from(case.nobloom) | u8::from(case.noatmo) << 1, Ordering::Relaxed);
        if crate::map_environment::NOIBL.swap(case.noibl, Ordering::Relaxed) != case.noibl {
            crate::map_environment::NOIBL_DIRTY.store(true, Ordering::Relaxed);
        }
        let fog2 = case.fog2.unwrap_or_else(stage_fog2);
        if fog2 == self.fog2 {
            return Ok(());
        }
        if self.other.is_none() {
            let t = std::time::Instant::now();
            let device = &scene.dev.device;
            let programs = AtmospherePrograms::prepare_frontend(&scene.args.root, &device.limits()).map_err(|e| e.to_string())?;
            let a = MapAtmosphere::new(device, &scene.dev.queue, &programs, &scene.depth_v, scene.atmosphere.size, scene.display.bloom_scene.format()).map_err(|e| e.to_string())?;
            println!("realm isolate: oFrontEnd height-fog mode 2 atmosphere built in {:.2} s", t.elapsed().as_secs_f32());
            self.other = Some(a);
        }
        std::mem::swap(&mut scene.atmosphere, self.other.as_mut().expect("built"));
        self.fog2 = fog2;
        Ok(())
    }
}
