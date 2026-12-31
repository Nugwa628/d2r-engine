//! Prepare one CPU model set after an Armageddon ticker has been accepted.
//! GPU binding and the first visible pose use the normal scene cache miss.
use super::{ARMAGEDDON_PROGRAM as PROGRAM, Bodies, load_set};
use crate::host_jobs::{self, Job, WorkerOwner};
use d2r_assets::source::ExtractedFolder;
use std::path::Path;
use std::sync::{Arc, Weak};

pub(in crate::map_particles) const MODEL: &str =
    "data/hd/vfx/meshes/lit_mesh/armageddon_rock/fx_mesh_armageddon_rock_lod0.model";
type Loaded = (crate::map_actor::ModelInstances, usize, Vec<String>);

fn matching_body(b: &Bodies) -> bool {
    b.bodies
        .iter()
        .any(|body| body.model == MODEL && body.set == MODEL && body.anim.is_none())
}

// NativeEffect only populates standard_bodies for routed programs. Never
// trigger lazy program binding or infer eligibility from a filename alone.
pub(in crate::map_particles) fn bound(
    program: &str,
    effect: Option<&crate::map_particles::native_particles::NativeEffect>,
) -> bool {
    PROGRAM.eq_ignore_ascii_case(program)
        && effect.is_some_and(|e| {
            e.effect.key.eq_ignore_ascii_case(program)
                && e.standard_bodies.as_ref().is_some_and(matching_body)
        })
}

/// Equipment and class selection can route the local hero through the
/// shared actor renderer. Its unit ID must still match the local owner.
pub(in crate::map_particles) fn local_lead(other: Option<u32>, local: Option<u32>, delay: f32) -> bool {
    (other.is_none() || other == local) && delay.is_finite() && delay > 0.
}

fn prepare(root: &Path) -> Result<Loaded, String> {
    let _span = d2r_assets::hitch::span(format!("standard-body CPU ahead {MODEL}"));
    let mut source = ExtractedFolder::new(root).map_err(|e| e.to_string())?;
    let loaded = load_set(&mut source, MODEL)?;
    if loaded.1 != 1
        || loaded.0.index(MODEL).is_none()
        || loaded.2.iter().any(|line| line.contains("WITHHELD"))
    {
        return Err("incomplete static Armageddon model".into());
    }
    Ok(loaded)
}

fn enabled(v: Option<&str>) -> bool {
    v.is_none_or(|s| s.trim() != "0")
}

enum State<T> {
    Armed,
    Pending {
        job: Job<Option<T>>,
        _scene: Arc<()>,
    },
    Closed,
}

impl<T> State<T> {
    fn request(&mut self, spawn: impl FnOnce(Weak<()>) -> std::io::Result<Job<Option<T>>>) {
        if !matches!(self, Self::Armed) {
            return;
        }
        let token = Arc::new(());
        *self = match spawn(Arc::downgrade(&token)) {
            Ok(job) => Self::Pending { job, _scene: token },
            Err(_) => Self::Closed,
        };
    }

    fn take(&mut self, key: &str) -> Option<T> {
        if key != MODEL {
            return None;
        }
        // The first real miss closes this slot, even if a different effect
        // requested exactly this set or the worker could not finish in time.
        let Self::Pending { job, .. } = std::mem::replace(self, Self::Closed) else {
            return None;
        };
        // Attached jobs publish their result before setting the done flag.
        // Never join an OS thread here. Late or failed work loads inline.
        if !matches!(&job, Job::Attached { .. }) || !job.is_finished() {
            return None;
        }
        job.join().ok().flatten()
    }
}

/// One scene-owned attempt. Set D2R_STANDARD_ROCK_AHEAD=0 to load inline.
pub struct RockAhead(State<Loaded>);

impl Default for RockAhead {
    fn default() -> Self {
        Self(
            if enabled(std::env::var("D2R_STANDARD_ROCK_AHEAD").ok().as_deref()) {
                State::Armed
            } else {
                State::Closed
            },
        )
    }
}

impl RockAhead {
    pub fn request(
        &mut self,
        root: &Path,
        streamer: &mut crate::map_particles::ParticleStreamer,
        frame: u64,
    ) {
        if !std::mem::take(&mut streamer.armageddon_pending) {
            return;
        }
        self.0.request(|scene| {
            let owner = WorkerOwner::capture();
            if owner.monitor().is_none() || owner.closed() || d2r_assets::stop::requested() {
                return Err(std::io::Error::other("no active scene"));
            }
            let extracted = root.join(".local/extracted");
            let job = owner.spawn("falling rock ahead".into(), move || {
                let cancelled = || {
                    scene.strong_count() == 0
                        || host_jobs::closing()
                        || d2r_assets::stop::requested()
                };
                if cancelled() {
                    return None;
                }
                let models = prepare(&extracted).ok()?;
                (!cancelled()).then_some(models)
            })?;
            println!("906 standard-body CPU request {MODEL} Ticker frame {frame}");
            Ok(job)
        });
    }

    pub fn take(&mut self, key: &str) -> Option<Loaded> {
        self.0.take(key)
    }
    pub fn cancel(&mut self) {
        self.0 = State::Closed;
    }
}

#[cfg(test)]
mod tests {
    use super::super::Body;
    use super::*;
    use std::sync::{Mutex, atomic::AtomicBool, mpsc};

    #[test]
    fn exact_program_delay_and_static_set_only() {
        assert!(enabled(None));
        assert!(enabled(Some("1")));
        assert!(!enabled(Some(" 0 ")));
        assert!(local_lead(None, None, 0.4));
        assert!(local_lead(None, Some(1), 0.4));
        assert!(local_lead(Some(1), Some(1), 0.4));
        assert!(!local_lead(Some(7), Some(1), 0.4));
        assert!(!local_lead(Some(7), None, 0.4));
        for delay in [0., -1., f32::NAN, f32::INFINITY] {
            assert!(!local_lead(None, None, delay));
            assert!(!local_lead(Some(1), Some(1), delay));
        }
        let mut b = Bodies {
            bodies: vec![Body {
                layer: 0,
                renderer: 0,
                model: MODEL,
                set: MODEL,
                anim: None,
                inputs: vec![],
            }],
        };
        assert!(matching_body(&b));
        b.bodies[0].set = "animated";
        assert!(!matching_body(&b));
        b.bodies[0].set = MODEL;
        b.bodies[0].model = "different";
        assert!(!matching_body(&b));
    }

    #[test]
    fn exactly_one_delivery_no_wait_on_miss_race_or_shutdown() {
        let mut state = State::<u8>::Armed;
        assert_eq!(state.take(MODEL), None);
        state.request(|_| panic!("already demanded"));
        for mode in 0..5 {
            let mut token = Weak::new();
            let mut state = State::<u8>::Armed;
            let (tx, rx) = mpsc::channel();
            state.request(|w| {
                token = w;
                if mode == 0 {
                    return Err(std::io::Error::other("sealed"));
                }
                if mode != 3 {
                    tx.send(Ok((mode != 4).then_some(42))).unwrap();
                }
                Ok(Job::Attached {
                    result: Mutex::new(rx),
                    done: Arc::new(AtomicBool::new(mode != 3)),
                })
            });
            state.request(|_| panic!("duplicate"));
            assert_eq!(state.take("unrelated"), None);
            assert_eq!(state.take(&format!("{MODEL}|animated")), None);
            if mode == 1 {
                state = State::Closed;
            }
            assert_eq!(state.take(MODEL), (mode == 2).then_some(42));
            assert!(token.upgrade().is_none());
            assert!(tx.send(Ok(Some(7))).is_err());
            assert_eq!(state.take(MODEL), None);
            state.request(|_| panic!("retried"));
        }
    }

    #[test]
    #[ignore = "installed Armageddon program, mesh and materials"]
    fn installed_static_armageddon_body_and_materials() {
        let game = d2r_assets::gamefiles::require();
        let program = super::super::EffectProgram::bind(&game.read(PROGRAM).unwrap()).unwrap();
        let bodies = Bodies::find(&program, |_, _| false, |p| game.contains(p)).unwrap();
        assert!(bodies.as_ref().is_some_and(matching_body));
        let (models, n, _) = prepare(game.mirror()).unwrap();
        assert_eq!(n, 1);
        let meshes = models.drawable_meshes(models.index(MODEL).unwrap());
        assert!(meshes.iter().any(|m| !m.groups.is_empty()));
    }
}
