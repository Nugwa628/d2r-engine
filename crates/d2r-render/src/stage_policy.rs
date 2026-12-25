//! Host policies of the front-end stage process (character select / create), off everywhere else.
//!
//! - Clutter (HOST POLICY): the front-end stage skips the terrain-layer Clutter domain
//!   (`map_clutter_draw`), whose build took 12.1 s of the stage open in GPU run 26.
//!   - Clutter draws only inside a bound grass window (`map_grass::GrassWindow`).
//!   - The stage window's grass bind is refused (run 26: `grass height: uploaded terrain Vertex buffer absent`),
//!     so the domain was built but never drawn, and skipping it does not change the frame.
//!   - UNRESOLVED: whether the retail create and select stages draw grass or clutter on the `act1_outdoors` biome
//!     base.
//!   - `D2R_FE_CLUTTER=1` builds the domain again.
//! - Map particles (HOST POLICY): the scene catalogue loads
//!   the Blood Moor placed bundles (`map_particles::BUNDLES`) and the camp programs (`camp_fx::PROGRAMS`) for
//!   the map host. GPU run 27 spent 5.1 s and 3.1 s on them, plus their pipelines.
//!   - The front-end stage keeps a placed bundle only when one of its preset's VFX rows places that program, and
//!     the camp programs only when its preset places one of them.
//!   - SOURCE (installed presets): `charactercreate.json` places only the five `env/ui` create programs, so character
//!     create loads neither set. `frontendact2.json` places two camp programs (`fx_ambienthaze_low_10x10`,
//!     `vfx_tikitorch1_opened`) in some acts, so
//!     a select stage with it keeps the camp programs as before.
//!   - `D2R_FE_MAP_PARTICLES=1` loads both sets on the stage again.
//! - The exclusive host scope keeps stage policy active through stage close, including open-error cleanup.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// `1`: the front-end stage builds the Clutter domain as the map host does.
pub const CLUTTER_ENV: &str = "D2R_FE_CLUTTER";
/// `1`: the front-end stage loads the map host's placed and camp particle programs.
pub const PARTICLES_ENV: &str = "D2R_FE_MAP_PARTICLES";

use crate::host_kind::HOST;
pub(crate) use crate::host_kind::{Host, world_active};

/// Non-cloneable ownership across open, use and close, including the cleanup after a failed open.
pub(crate) struct HostScope(Host, Option<crate::host_jobs::Scope>);

impl HostScope {
    pub(crate) fn acquire(host: Host) -> Result<Self, String> {
        HOST.compare_exchange(0, host as u8, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "a renderer host is still opening, active or closing".to_string())?;
        Ok(Self(host, None))
    }
}

impl HostScope {
    pub(crate) fn own_jobs(&mut self) {
        assert!(self.0 != Host::Prepare && self.1.is_none());
        self.1 = Some(crate::host_jobs::Scope::begin());
    }
    pub(crate) fn checked_stage_registry(&self) -> Result<(), String> {
        if self.0 == Host::Stage && self.1.is_some() { Ok(()) }
        else { Err("Stage has no worker generation".into()) }
    }
    pub(crate) fn seal_jobs(&self) { if let Some(g) = &self.1 { g.seal(); } }
    pub(crate) fn uploads_after_poll(&self, poll: impl Fn() -> Result<(), String>) -> Result<(), String> { self.1.as_ref().map_or(Ok(()), |g| g.uploads_after_poll(poll)) }
    pub(crate) fn finish_jobs(&self) -> Result<(), String> {
        let Some(g) = &self.1 else { return Ok(()) };
        g.seal();
        #[cfg(feature = "map-viewer")]
        if self.0 == Host::World { crate::world_host::client::discard_ahead(); }
        let joined = g.finish();
        #[cfg(feature = "map-viewer")]
        if self.0 == Host::World {
            crate::shapeshift::discard_pending();
            crate::itemstate::discard_pending();
        }
        #[cfg(feature = "map-particles")]
        crate::map_particles::castbg::retire_delivery();
        joined
    }
}
impl Drop for HostScope {
    fn drop(&mut self) {
        let _ = self.finish_jobs();
        #[cfg(feature = "map-viewer")]
        if self.0 != Host::Prepare {
            crate::world_host::scene::reset_session_render_state(crate::world_host::client::keep_device_caches_live());
        }
        if self.0 != Host::World {
            PROGRAMS.lock().unwrap_or_else(|e| e.into_inner()).clear();
            SAID.store(false, Ordering::Relaxed);
        }
        if let Some(g) = &self.1 { g.leave(); }
        HOST.store(0, Ordering::Release);
    }
}

pub(crate) fn stage_active() -> bool {
    HOST.load(Ordering::Acquire) == Host::Stage as u8
}
static SAID: AtomicBool = AtomicBool::new(false);
/// The `.particles` programs the stage presets place (lowercase).
static PROGRAMS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Programs placed by a stage's preset VFX rows (called per stage build, before the scene catalogue).
pub fn add_programs(programs: impl IntoIterator<Item = String>) {
    if let Ok(mut p) = PROGRAMS.lock() {
        p.extend(programs.into_iter().map(|s| s.to_ascii_lowercase()));
    }
}

/// The programs the built stages place (empty before a stage build).
pub fn placed_programs() -> BTreeSet<String> {
    PROGRAMS.lock().map(|p| p.clone()).unwrap_or_default()
}

fn skip(stage: bool, env: Option<&str>) -> bool {
    stage && env != Some("1")
}

/// True when the Clutter domain is skipped (the front-end stage is open and `D2R_FE_CLUTTER` is not 1). Prints
/// the policy once.
pub fn skip_clutter() -> bool {
    let s = skip(stage_active(), std::env::var(CLUTTER_ENV).ok().as_deref());
    if s && !SAID.swap(true, Ordering::Relaxed) {
        println!("realm clutter domain skipped on the front-end stage (HOST POLICY: the stage window binds no grass, so its clutter never draws; {CLUTTER_ENV}=1 builds it)");
    }
    s
}

/// The rule: off the stage everything loads; on it a placed key stays when the stage places it, and the camp set
/// loads when the stage places one of its programs. Returns (kept keys, camp set loads).
fn retain(stage: bool, env: Option<&str>, placed: &BTreeSet<String>, keys: &mut BTreeSet<String>, camp: &[String]) -> bool {
    if !skip(stage, env) {
        return true;
    }
    keys.retain(|k| placed.contains(&k.to_ascii_lowercase()));
    camp.iter().any(|c| placed.contains(&c.to_ascii_lowercase()))
}

/// The server object effects (town portals, shrines; 84 programs, 0.6 GiB of recorded
/// samples read in 0.4 to 1.5 s) are spawned by game server units only, and the front-end stage has none, so its
/// catalogue leaves them out. Always true off the stage. `D2R_FE_OBJECT_FX=1`: loaded on the stage too, as before.
pub fn object_fx_wanted() -> bool {
    !stage_active() || std::env::var("D2R_FE_OBJECT_FX").is_ok_and(|v| v.trim() == "1")
}

/// Drops the placed bundle keys the front-end stage does not place and returns whether the camp
/// programs load (always true off the stage). Prints the policy on the stage.
pub fn retain_map_particles<'a>(keys: &mut BTreeSet<String>, camp: impl IntoIterator<Item = &'a str>) -> bool {
    let stage = stage_active();
    let env = std::env::var(PARTICLES_ENV).ok();
    let camp: Vec<String> = camp.into_iter().map(str::to_owned).collect();
    let placed = placed_programs();
    let before = keys.len();
    let load_camp = retain(stage, env.as_deref(), &placed, keys, &camp);
    if skip(stage, env.as_deref()) {
        println!("realm front-end map particles: {} of {before} placed bundles and the camp programs {} (HOST POLICY: only programs the stage presets place, {} placed; {PARTICLES_ENV}=1 loads all)",
            keys.len(), if load_camp { "kept" } else { "skipped" }, placed.len());
    }
    load_camp
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The policy is off outside the front-end stage and with the off switch; on in the stage by default.
    #[test]
    fn clutter_skip_only_on_the_stage() {
        assert!(!skip(false, None));
        assert!(!skip(false, Some("0")));
        assert!(skip(true, None));
        assert!(skip(true, Some("0")));
        assert!(!skip(true, Some("1")));
    }

    /// Placed keys and the camp set stay off the stage and with the switch; on the stage only placed programs stay.
    #[test]
    fn map_particles_only_what_the_stage_places() {
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let keys = set(&["a/fog.particles", "a/altar.particles"]);
        let camp = vec!["c/Torch.particles".to_string(), "c/fire.particles".to_string()];
        let placed = set(&["ui/create_fire.particles"]);
        for (stage, env) in [(false, None), (true, Some("1"))] {
            let mut k = keys.clone();
            assert!(retain(stage, env, &placed, &mut k, &camp));
            assert_eq!(k, keys);
        }
        let mut k = keys.clone();
        assert!(!retain(true, None, &placed, &mut k, &camp));
        assert!(k.is_empty());
        let placed = set(&["a/fog.particles", "c/torch.particles"]);
        let mut k = keys.clone();
        assert!(retain(true, Some("0"), &placed, &mut k, &camp));
        assert_eq!(k, set(&["a/fog.particles"]));
    }
}
