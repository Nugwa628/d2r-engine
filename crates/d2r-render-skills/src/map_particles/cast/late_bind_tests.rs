use super::*;
use crate::map_particles::castapi::Straight;
use d2r_particles::pvm::EffectProgram;

/// The registries are process-wide.
static ONE: Mutex<()> = Mutex::new(());

struct Reset(std::sync::MutexGuard<'static, ()>);
impl Reset {
    fn take() -> Self {
        let g = Self(ONE.lock().unwrap_or_else(|p| p.into_inner()));
        g.clear();
        g
    }
    fn clear(&self) {
        COMING.lock().unwrap_or_else(|p| p.into_inner()).clear();
        COMING_N.store(0, Ordering::Release);
        FAILED.lock().unwrap_or_else(|p| p.into_inner()).clear();
        ANY_FAILED.store(false, Ordering::Release);
    }
}
impl Drop for Reset {
    fn drop(&mut self) {
        self.clear();
    }
}

const VIEW: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

fn unit(program: &str, speed: f32) -> EffectUnit {
    EffectUnit {
        missile: None, program: program.into(), anchor: [0.; 3], delay_s: 0., life_s: 0.5, offset: [0.; 3], track: None,
        missile_frames: None, motion: Arc::new(Straight { dir: [0., 0., 1.], speed, range_s: 0.5 }), running_for_life: true,
        hide_at_end: false, light: false, label: "late test".into(), host_ints: Vec::new(), seed: None, policies: Vec::new(),
        model_missile: false,
    }
}

fn late(program: &str, speed: f32) -> (Arc<Ticket>, CastFx) {
    let ticket = Arc::new(Ticket { program: program.into(), out: Mutex::new(None), done: Condvar::new() });
    expect(program, true);
    let release = Release { time: 0., bone: String::new(), offset: [0.; 3] };
    let fx = CastFx::from_unit(Bound::Late(ticket.clone()), unit(program, speed), &release, None, 0, 1, true).unwrap();
    (ticket, fx)
}

fn bound() -> Bind {
    let mut n = NativeEffect::pending();
    let mut program = EffectProgram::empty();
    program.child_rsm = Some(0);
    n.program = Arc::new(program);
    Ok(Arc::new(n))
}

#[test]
fn a_standing_effect_starts_whole_when_it_can_be_drawn() {
    let _one = Reset::take();
    let (ticket, mut fx) = late("late/standing", 0.);
    fx.step_at(&VIEW, 10.0).unwrap();
    fx.step_at(&VIEW, 10.1).unwrap();
    assert!(fx.late.is_some() && fx.report.live_ticks == 0 && !fx.report.finished);
    ticket.set(bound());
    fx.step_at(&VIEW, 10.2).unwrap();
    assert!(fx.late.is_none() && fx.report.live_ticks == 0, "bound, but its records are not on the GPU");
    settled("late/standing");
    fx.step_at(&VIEW, 10.3).unwrap();
    assert!((1..=7).contains(&fx.report.live_ticks), "begins now, not 0.3 s into its life: {}", fx.report.live_ticks);
}

#[test]
fn a_moving_effect_stays_on_its_path() {
    let _one = Reset::take();
    let (ticket, mut fx) = late("late/moving", 10.);
    fx.step_at(&VIEW, 10.0).unwrap();
    ticket.set(bound());
    fx.step_at(&VIEW, 10.05).unwrap();
    assert_eq!(fx.report.live_ticks, 4, "it does not wait for the GPU");
    assert!((fx.position[2] - 0.5).abs() < 0.02, "{:?}", fx.position);
}

#[test]
fn nothing_waits_for_ever() {
    let _one = Reset::take();
    let (ticket, mut fx) = late("late/stuck", 0.);
    fx.step_at(&VIEW, 10.0).unwrap();
    ticket.set(bound());
    fx.step_at(&VIEW, 10.5).unwrap();
    assert_eq!(fx.report.live_ticks, 0);
    fx.step_at(&VIEW, 10.0 + HOLD_S + 0.01).unwrap();
    assert!(fx.report.live_ticks > 0, "the GPU never answered");
}

#[test]
fn a_failed_bind_ends_the_effect() {
    let _one = Reset::take();
    let (ticket, mut fx) = late("late/failed", 0.);
    fx.step_at(&VIEW, 10.0).unwrap();
    ticket.set(Err("no such program".into()));
    assert!(fx.step_at(&VIEW, 10.1).unwrap_err().to_string().contains("no such program"));
}

#[test]
fn a_failed_gpu_build_is_tried_again_by_later_casts_only_so_often() {
    let _one = Reset::take();
    let effect = NativeEffect::pending();
    for _ in 1..GPU_TRIES {
        gpu_failed("late/gpu");
        assert!(!coming("late/gpu"));
        retry_gpu("late/gpu", &effect);
        assert!(coming("late/gpu"));
    }
    gpu_failed("late/gpu");
    retry_gpu("late/gpu", &effect);
    assert!(!coming("late/gpu"));
    PENDING_CATALOGUE.lock().unwrap().retain(|(k, _)| k != "late/gpu");
}

#[test]
fn waiting_casts_go_to_the_gpu_first() {
    let _one = Reset::take();
    let effect = NativeEffect::pending().effect;
    let mut pending: BTreeMap<String, Arc<ParticleEffect>> = (0..9).map(|i| (format!("q{i}"), effect.clone())).collect();
    pending.keys().for_each(|k| expect(k, false));
    expect("q7", true);
    assert_eq!(next_batch(&mut pending).keys().collect::<Vec<_>>(), ["q7"]);
    assert_eq!(next_batch(&mut pending).len(), QUIET_BATCH);
    assert_eq!(next_batch(&mut pending).len(), QUIET_BATCH);
    assert!(pending.is_empty());
}

/// A lazy table that refuses every program (its session is never opened).
fn refusing(programs: &[&str]) -> Arc<LazyDirect> {
    Arc::new(LazyDirect {
        repo: PathBuf::new(),
        legacy: PathBuf::new(),
        specs: Default::default(),
        failed: Mutex::new(programs.iter().map(|p| (p.to_string(), "refused".to_string())).collect()),
        prefetched: Mutex::new(BTreeSet::new()),
    })
}

#[test]
fn the_worker_answers_every_request_and_leaves_nothing_behind() {
    let _one = Reset::take();
    let lazy = refusing(&["late/a", "late/b", "late/c"]);
    let tickets: Vec<_> = ["late/a", "late/b", "late/c", "late/b"].iter().enumerate().map(|(i, p)| request(&lazy, p, i % 2 == 0)).collect();
    for t in &tickets {
        assert!(t.wait().is_err());
    }
    assert!(!coming("late/a") && !coming("late/b") && !coming("late/c"));
    assert!(queue().jobs.is_empty());
}
