//! The foliage shared state and pipelines created beside the scene build, on the foliage pair threads
//! instead of the frame thread (AUTHORED host scheduling; no source value changes). Covers every `Scene` host: the
//! front-end stages and the client world.
//!
//! Measured (GPU run 33, select act 1): the frame that received the prepared foliage pairs blocked 6.7 s in the
//! scene's `bind` phase. On the frame thread the pair arrival created the shared foliage state
//! ([`FoliageShared::new_with_rows`]: stage modules, the weighted pipeline, the original resolve, OIT targets),
//! the other mesh kind's pipeline ([`FoliageShared::attach_other`]), the raw24 prepass/opaque passes
//! (`map_foliage_opaque::create`) and the raw24 shadow casters (`map_foliage_shadow::create`).
//!
//! Here each pair thread creates the same objects from the same prepared pairs right after the translation
//! ([`Pipes::prebuild`]), in the frame thread's order:
//! - raw24: the opaque passes first, then `map_foliage_opaque::arm`, so the weighted raw24 pipeline gets the
//!   same depth test (EQUAL only when the passes exist), then the casters;
//! - the first thread with a prepared pair is the founder and creates the whole shared state; the other creates
//!   only its kind's pipeline and sends its pair after the founder's, so the frame thread founds with the
//!   founder's pair as before.
//!
//! The frame thread takes the objects (`realm HOOK` lines in `scene.rs`), replaces the shared state's
//! admission rows by the environment's rows (as the inline path), resizes the OIT targets when the render extent
//! changed, and binds as before. A missing or failed prebuild falls back to the former inline creation.
//! Off: `D2R_FOLIAGE_PIPES=0`.
use crate::map_foliage::SetterRows;
use crate::map_foliage_stream::{FoliagePair, FoliageShared};
use crate::map_foliage_gpu as g;
use crate::precise_stage::PreciseOwner;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The prebuild runs unless `D2R_FOLIAGE_PIPES=0`.
pub fn on() -> bool {
    std::env::var("D2R_FOLIAGE_PIPES").map_or(true, |v| v != "0")
}

/// AUTHORED cap of the non-founder's wait for the founder's send (the founder always sends; this only bounds a
/// stuck founder).
const FOUNDER_WAIT: Duration = Duration::from_secs(120);

type Shared = (bool, [u32; 2], Result<FoliageShared, String>, f64);

#[derive(Default)]
struct State {
    /// The kind whose thread founds the shared state.
    founder: Option<bool>,
    founder_sent: bool,
    shared: Option<Shared>,
    other: Option<(bool, Result<g::FoliagePipeline, String>, f64)>,
    opaque: [Option<(Result<Vec<g::ExtraPass>, String>, f64)>; 2],
    casters: Option<(Result<g::FoliageCasters, String>, f64)>,
}

/// One scene's prebuilt foliage objects.
pub struct Pipes {
    owner: Arc<PreciseOwner>,
    queue: wgpu::Queue,
    root: PathBuf,
    route: String,
    depth: crate::map_shadows::DepthPolicy,
    view_cb: wgpu::Buffer,
    rows: Arc<SetterRows>,
    on: bool,
    state: Mutex<State>,
    sent: Condvar,
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

fn invalid(e: String) -> crate::Error {
    crate::Error::Invalid(e)
}

impl Pipes {
    /// `rows`: the worker's admission rows (stored by the shared state until the frame thread replaces them).
    #[allow(clippy::too_many_arguments)]
    pub fn new(owner: Arc<PreciseOwner>, queue: wgpu::Queue, root: PathBuf, route: String, depth: crate::map_shadows::DepthPolicy, view_cb: wgpu::Buffer, rows: SetterRows) -> Arc<Self> {
        let on = on();
        println!("realm foliage pipelines: {} (D2R_FOLIAGE_PIPES=0 off)", if on { "created on the pair threads beside the scene build" } else { "created on the frame thread (off)" });
        Arc::new(Self { owner, queue, root, route, depth, view_cb, rows: Arc::new(rows), on, state: Mutex::new(State::default()), sent: Condvar::new() })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Pair thread, after the translations and before the stashes and the send: creates this kind's objects.
    /// A non-founder returns after the founder's send ([`Self::sent`]).
    pub fn prebuild(
        &self,
        kind: bool,
        pair: Option<&Result<FoliagePair, String>>,
        opaque: Option<&crate::Result<Option<crate::map_foliage_opaque::OpaquePairs>>>,
        casters: Option<&crate::Result<Option<crate::map_foliage_shadow::CasterPair>>>,
    ) {
        if !self.on {
            return;
        }
        let device = self.owner.device();
        let t = Instant::now();
        let created = match opaque {
            Some(Ok(Some(p))) => Some(crate::map_foliage_opaque::create(&self.owner, p).map_err(|e| e.to_string())),
            _ => None,
        };
        let armed = matches!(&created, Some(Ok(_)));
        if let Some(c) = created {
            self.lock().opaque[usize::from(kind)] = Some((c, ms(t)));
        }
        if !kind {
            crate::map_foliage_opaque::arm(armed);
            let t = Instant::now();
            if let Some(Ok(Some(p))) = casters {
                let c = crate::map_foliage_shadow::create(&self.owner, p, self.depth, &self.view_cb).map_err(|e| e.to_string());
                self.lock().casters = Some((c, ms(t)));
            }
        }
        let Some(Ok(pair)) = pair else { return };
        let founder = {
            let mut s = self.lock();
            match s.founder {
                None => {
                    s.founder = Some(kind);
                    true
                }
                Some(k) => k == kind,
            }
        };
        let t = Instant::now();
        if founder {
            let extent = crate::world_host::extent::scene_ext();
            let extent = [extent[0], extent[1]];
            let _h = d2r_assets::hitch::span("realm foliage shared (pair thread)");
            let fs = FoliageShared::new_with_rows(&self.owner, device, &self.queue, &self.root, pair, &self.route, extent, self.rows.clone()).map_err(|e| e.to_string());
            self.lock().shared = Some((kind, extent, fs, ms(t)));
        } else {
            let _h = d2r_assets::hitch::span("realm foliage other kind (pair thread)");
            let p = FoliageShared::pipeline_of(&self.owner, device, pair, pair.foliage20).map_err(|e| e.to_string());
            let mut s = self.lock();
            s.other = Some((kind, p, ms(t)));
            let w = Instant::now();
            while !s.founder_sent && w.elapsed() < FOUNDER_WAIT {
                s = self.sent.wait_timeout(s, FOUNDER_WAIT.saturating_sub(w.elapsed())).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }

    /// Pair thread, after the send of `kind`'s pair.
    pub fn sent(&self, kind: bool) {
        let mut s = self.lock();
        if s.founder == Some(kind) {
            s.founder_sent = true;
            self.sent.notify_all();
        }
    }

    pub fn opaque(&self, inline: impl FnOnce() -> crate::Result<Vec<g::ExtraPass>>) -> crate::Result<Vec<g::ExtraPass>> {
        self.opaque_for(false, inline)
    }

    pub fn opaque_for(&self, kind: bool, inline: impl FnOnce() -> crate::Result<Vec<g::ExtraPass>>) -> crate::Result<Vec<g::ExtraPass>> {
        match self.lock().opaque[usize::from(kind)].take() {
            Some((r, ms)) => {
                println!("realm foliage passes: created on the pair thread in {ms:.0} ms (foliage20 {kind})");
                r.map_err(invalid)
            }
            None => inline(),
        }
    }

    /// Frame thread: the raw24 shadow casters, prebuilt or created by `inline`.
    pub fn casters(&self, inline: impl FnOnce() -> crate::Result<g::FoliageCasters>) -> crate::Result<g::FoliageCasters> {
        match self.lock().casters.take() {
            Some((r, ms)) => {
                println!("realm foliage raw24 casters: created on the pair thread in {ms:.0} ms");
                r.map_err(invalid)
            }
            None => inline(),
        }
    }

    /// Frame thread, founding with `kind`'s pair: the prebuilt shared state with `rows` (the environment's rows,
    /// as the inline path) at `extent`, or the state created by `inline`.
    pub fn shared(&self, kind: bool, device: &wgpu::Device, extent: [u32; 2], rows: Arc<SetterRows>, inline: impl FnOnce(Arc<SetterRows>) -> crate::Result<FoliageShared>) -> crate::Result<FoliageShared> {
        let taken = {
            let mut s = self.lock();
            if s.shared.as_ref().is_some_and(|x| x.0 == kind) { s.shared.take() } else { None }
        };
        let Some((_, built_at, fs, ms)) = taken else {
            // The frame thread founds with a kind the pair threads did not found with.
            let founder = self.lock().founder;
            eprintln!("realm foliage shared state: no prebuilt state for foliage20 {kind} (pair-thread founder {founder:?}); created on the frame thread");
            return inline(rows).inspect_err(|e| eprintln!("realm foliage shared state: the frame-thread creation for foliage20 {kind} FAILED: {e}"));
        };
        let mut fs = match fs {
            Ok(fs) => fs,
            Err(e) => {
                println!("realm foliage shared state: the pair thread's creation failed ({e}); created on the frame thread");
                return inline(rows);
            }
        };
        fs.rows = rows;
        if built_at != extent {
            fs.resize(device, extent)?;
        }
        println!("realm foliage shared state: created on the pair thread in {ms:.0} ms (foliage20 {kind}){}", if built_at != extent { ", OIT targets resized" } else { "" });
        Ok(fs)
    }

    /// Frame thread, attaching `kind`'s pair to the founded state: the prebuilt pipeline, or `attach_other`.
    pub fn other(&self, fs: &FoliageShared, kind: bool, pair: &FoliagePair) -> crate::Result<()> {
        let taken = {
            let mut s = self.lock();
            if s.other.as_ref().is_some_and(|x| x.0 == kind) { s.other.take() } else { None }
        };
        match taken {
            Some((_, Ok(p), ms)) => {
                println!("realm foliage other kind pipeline: created on the pair thread in {ms:.0} ms (foliage20 {kind})");
                fs.attach_built(pair, p)
            }
            _ => fs.attach_other(&self.owner, self.owner.device(), pair),
        }
    }
}
