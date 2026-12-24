//! Background CPU preparation of one vine pod death set. The scene still owns all staging.
use super::{ANIM_SEP, Bodies, EffectProgram, anim_on, load_set, routed};
use crate::host_jobs::{self, Job};
use d2r_assets::{gamefiles::read_under, source::ExtractedFolder};
use std::path::Path;
use std::sync::{Arc, Weak};

const PROGRAM: &str =
    "data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles";
const MODEL: &str = "data/hd/vfx/meshes/missiles/vine_beast/vine_beast_lod0.model";
const DEATH: &str = "data/hd/vfx/meshes/missiles/vine_beast/animation/vine_beast_death.animation";

type Loaded = (crate::map_actor::ModelInstances, usize, Vec<String>);
type Delivery<T> = Result<(&'static str, T), String>;

// Only split_key's animated set keys. A static bind pose is not a request for animation.
fn vine_clip(set: &str) -> Option<&str> {
    let mut fields = set.split(ANIM_SEP);
    (fields.next()? == MODEL).then_some(())?;
    fields.nth(1)
}

fn death_set(extracted: &Path) -> Result<&'static str, String> {
    let select = |bodies: &Bodies| {
        bodies
            .bodies
            .iter()
            .find(|b| vine_clip(b.set) == Some(DEATH))
            .map(|b| b.set)
    };
    // Prefer the actual routed renderer (including its clip validation). The cast catalogue
    // may still be loading. In that case bind just the installed pod program as native_particles does.
    let set = if let Some(effect) = crate::map_particles::cast::bound_effect(PROGRAM) {
        effect.standard_bodies.as_ref().and_then(select)
    } else {
        let bytes = read_under(extracted, PROGRAM).map_err(|e| e.to_string())?;
        let program = EffectProgram::bind(&bytes).map_err(|e| format!("{e:?}"))?;
        // Routed Standard meshes are omitted from the pack. load_set reads and validates
        // the clip duration itself. A live bind-pose fallback will never match this key.
        Bodies::find(&program, |_, _| false, |p| read_under(extracted, p).is_ok())?
            .as_ref()
            .and_then(select)
    };
    set.ok_or_else(|| format!("{PROGRAM}: no animated vine death body"))
}

fn prepare(extracted: &Path, scene: Weak<()>) -> Delivery<Loaded> {
    let cancelled = || {
        scene.strong_count() == 0 || host_jobs::closing() || d2r_assets::stop::requested()
    };
    if cancelled() {
        return Err("cancelled".into());
    }
    let set = death_set(extracted)?;
    if cancelled() {
        return Err("cancelled".into());
    }
    let _span = d2r_assets::hitch::span(format!("standard-body CPU ahead {set}"));
    let mut src = ExtractedFolder::new(extracted).map_err(|e| e.to_string())?;
    Ok((set, load_set(&mut src, set)?))
}

fn env_on(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

/// One per scene. Enabled by default; disable at scene creation with `D2R_VINE_DEATH_AHEAD=0`.
pub struct VineDeathAhead(State<Loaded>);

impl VineDeathAhead {
    fn from_flags(env: Option<&str>, is_routed: bool, anim: bool) -> Self {
        let on = env_on(env) && is_routed && anim;
        Self(if on { State::Armed } else { State::Closed })
    }
}

impl Default for VineDeathAhead {
    fn default() -> Self {
        let val = std::env::var("D2R_VINE_DEATH_AHEAD").ok();
        Self::from_flags(val.as_deref(), routed(PROGRAM), anim_on())
    }
}

impl VineDeathAhead {
    /// Pass this frame's live Standard set keys after split_key, before the cache-miss loop.
    pub fn request<'a>(&mut self, root: &Path, live: impl Iterator<Item = &'a str>) {
        if matches!(self.0, State::Armed) && crate::map_particles::model_ahead::wanted(|s| vine_clip(s) == Some(DEATH)) {
            self.0 = State::Closed; // Its effect is bound: `model_ahead` loads the set
            return;
        }
        self.0.request(live, |scene| {
            let extracted = root.join(".local/extracted");
            host_jobs::Builder::new()
                .name("vine death ahead".into())
                .spawn(move || prepare(&extracted, scene))
        });
    }

    /// On a cache miss, use the whole result or run the original synchronous load immediately.
    /// No speculative failure ever enters the scene cache.
    pub fn take(&mut self, set: &str) -> Option<Loaded> {
        self.0.take(set)
    }
}

enum State<T> {
    Armed,
    Pending {
        job: Job<Delivery<T>>,
        _scene: Arc<()>,
    },
    Closed,
}

impl<T> State<T> {
    fn request<'a>(
        &mut self,
        live: impl Iterator<Item = &'a str>,
        start: impl FnOnce(Weak<()>) -> std::io::Result<Job<Delivery<T>>>,
    ) {
        if !matches!(self, Self::Armed) {
            return;
        }
        let mut vine = false;
        for clip in live.filter_map(vine_clip) {
            if clip == DEATH {
                // Already due, even if a different vine pose is also live this frame.
                *self = Self::Closed;
                return;
            }
            vine = true;
        }
        if vine {
            let scene = Arc::new(());
            *self = match start(Arc::downgrade(&scene)) {
                Ok(job) => Self::Pending { job, _scene: scene },
                Err(e) => {
                    println!("906 vine death ahead: no worker ({e})");
                    Self::Closed
                }
            };
        }
    }

    fn take(&mut self, set: &str) -> Option<T> {
        if !matches!(self, Self::Pending { .. }) || vine_clip(set) != Some(DEATH) {
            return None;
        }
        let Self::Pending { job, .. } = std::mem::replace(self, Self::Closed) else {
            unreachable!()
        };
        // Dropping a late receipt or the scene never joins. A load already inside load_set
        // can finish, but its result cannot reach this or any later scene.
        if !job.is_finished() {
            println!("906 vine death ahead: late, loading inline");
            return None;
        }
        match job.join() {
            Ok(Ok((key, loaded))) if key == set => {
                println!("906 vine death ahead: adopted {key}");
                Some(loaded)
            }
            Ok(Err(e)) => {
                println!("906 vine death ahead: {e}, loading inline");
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, atomic::AtomicBool, mpsc};

    fn live() -> String {
        format!("{MODEL}|skeleton|neutral.animation|1|1")
    }

    fn death() -> &'static str {
        super::super::intern(format!("{MODEL}|skeleton|{DEATH}|1|1"))
    }

    // Model both sides of the host's done.store without sleeps or real thread scheduling.
    fn receipt(result: Delivery<u8>, finished: bool) -> Job<Delivery<u8>> {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Ok(result)).unwrap();
        Job::Attached {
            result: Mutex::new(rx),
            done: Arc::new(AtomicBool::new(finished)),
        }
    }

    #[test]
    fn default_enabled_and_zero_opts_out() {
        assert!(env_on(None));
        assert!(env_on(Some("")));
        assert!(env_on(Some("1")));
        assert!(env_on(Some(" 1 ")));
        assert!(!env_on(Some("0")));
        assert!(!env_on(Some(" 0 ")));

        assert!(matches!(VineDeathAhead::from_flags(None, true, true).0, State::Armed));
        assert!(matches!(VineDeathAhead::from_flags(Some("1"), true, true).0, State::Armed));
        assert!(matches!(VineDeathAhead::from_flags(Some("0"), true, true).0, State::Closed));
        assert!(matches!(VineDeathAhead::from_flags(Some(" 0 "), true, true).0, State::Closed));
        assert!(matches!(VineDeathAhead::from_flags(None, false, true).0, State::Closed));
        assert!(matches!(VineDeathAhead::from_flags(None, true, false).0, State::Closed));

        if std::env::var_os("D2R_VINE_DEATH_AHEAD").is_none()
            && routed(PROGRAM)
            && anim_on()
        {
            assert!(matches!(VineDeathAhead::default().0, State::Armed));
        }
    }

    #[test]
    fn starts_once_and_delivers_only_on_death() {
        let mut state = State::Armed;
        let live = live();
        state.request([MODEL, "other|sk|walk|1|1"].into_iter(), |_| {
            panic!("unrelated")
        });
        state.request([live.as_str(); 2].into_iter(), |_| {
            Ok(receipt(Ok((death(), 55)), true))
        });
        state.request([live.as_str()].into_iter(), |_| panic!("second start"));
        assert_eq!(state.take(&live), None);
        assert_eq!(state.take(death()), Some(55));
        assert_eq!(state.take(death()), None);
        state.request([live.as_str()].into_iter(), |_| panic!("restarted"));
    }

    #[test]
    fn disabled_or_already_due_never_starts() {
        let mut state: State<u8> = State::Armed;
        state.request([live().as_str(), death()].into_iter(), |_| {
            panic!("already due")
        });
        state.request([live().as_str()].into_iter(), |_| panic!("closed"));
        assert_eq!(state.take(death()), None);
    }

    #[test]
    fn refusal_failure_and_key_mismatch_fall_back() {
        let mut state: State<u8> = State::Armed;
        state.request([live().as_str()].into_iter(), |_| {
            Err(std::io::Error::other("closed"))
        });
        state.request([live().as_str()].into_iter(), |_| panic!("retried"));
        assert_eq!(state.take(death()), None);
        let different_loops = format!("{MODEL}|skeleton|{DEATH}|1|0");
        for (result, key) in [
            (Err("missing clip".into()), death()),
            (Ok((death(), 55)), different_loops.as_str()),
        ] {
            let mut state = State::Armed;
            state.request([live().as_str()].into_iter(), |_| Ok(receipt(result, true)));
            assert_eq!(state.take(key), None);
            assert_eq!(state.take(death()), None);
        }
    }

    #[test]
    fn early_demand_or_drop_retires_unfinished_work() {
        for demand in [true, false] {
            let mut state = State::Armed;
            let mut token = Weak::new();
            state.request([live().as_str()].into_iter(), |scene| {
                token = scene;
                Ok(receipt(Ok((death(), 55)), false))
            });
            assert!(token.upgrade().is_some());
            if demand {
                assert_eq!(state.take(death()), None);
                assert!(token.upgrade().is_none());
            }
            drop(state);
            assert!(token.upgrade().is_none());
        }
    }

    #[test]
    fn installed_pod_death_matches_r31() {
        let game = d2r_assets::gamefiles::require();
        let scene = Arc::new(());
        let (set, (models, n, _)) = prepare(game.mirror(), Arc::downgrade(&scene)).unwrap();
        assert_eq!(n, 55);
        assert!(models.index(MODEL).is_some());
        assert_eq!(
            set,
            format!(
                "{MODEL}|data/hd/vfx/meshes/missiles/vine_beast/skeleton/vine_beast.skeleton|{DEATH}|1|1"
            )
        );
    }
}
