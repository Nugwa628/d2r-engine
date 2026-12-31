use super::*;
use crate::map_particles::castapi::Straight;
use d2r_particles::pvm::EffectProgram;

/// The registries are process-wide.
static ONE: Mutex<()> = Mutex::new(());

struct Reset(std::sync::MutexGuard<'static, ()>);
impl Reset {
    fn take() -> Self {
        let g = Self(ONE.lock().unwrap_or_else(|p| p.into_inner()));
        retire();
        g
    }
}
impl Drop for Reset {
    fn drop(&mut self) {
        retire();
    }
}

fn expect(program: &str, urgent: bool) {
    owner().expect(program, urgent);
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
fn a_moving_effect_catches_up_with_its_path_unseen() {
    let _one = Reset::take();
    let (ticket, mut fx) = late("late/moving", 10.);
    fx.step_at(&VIEW, 10.0).unwrap();
    ticket.set(bound());
    let mut now = 10.3; // 18 ticks behind, more than one frame may run
    fx.step_at(&VIEW, now).unwrap();
    assert!(fx.turn_hidden(), "not where it belongs yet");
    while fx.turn_hidden() {
        now += 1. / 60.;
        assert!(now < 10.4, "still {} ticks", fx.report.live_ticks);
        fx.step_at(&VIEW, now).unwrap();
    }
    assert!((f64::from(fx.position[2]) - (now - 10.0) * 10.).abs() < 0.2, "{:?} at {now}", fx.position);
}

#[test]
fn no_light_shines_before_its_effect() {
    let _one = Reset::take();
    let (ticket, mut fx) = late("late/light", 10.);
    fx.light = true;
    ticket.set(bound());
    fx.step_at(&VIEW, 10.0).unwrap();
    fx.step_at(&VIEW, 10.05).unwrap();
    fx.frames.push((0, crate::map_particles::ParticleFrame { sample: [0; crate::map_particles::SAMPLE], side: BTreeMap::new() }));
    assert!(fx.report.live_ticks > 0 && fx.light_input().is_none(), "its records are not on the GPU");
    gpu_failed("late/light");
    assert!(fx.light_input().is_none(), "nor will they be");
    settled("late/light");
    assert!(fx.light_input().is_some());
}

#[test]
fn an_unbound_effect_is_stepped_off_screen() {
    let _one = Reset::take();
    let (_ticket, mut fx) = late("late/aura", 0.);
    (fx.range_s, fx.overlay, fx.equipment) = (f32::INFINITY, true, true);
    assert!(!fx.tick_cull_eligible());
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
        assert!(!coming("late/gpu") && undrawable("late/gpu"));
        assert!(!has_lazy_gpu() && owner().catalogue.is_empty(), "nothing retries it by itself");
        used(None, "late/gpu", &effect);
        assert!(coming("late/gpu"));
        assert_eq!(std::mem::take(&mut owner().catalogue).len(), 1);
    }
    gpu_failed("late/gpu");
    used(None, "late/gpu", &effect);
    assert!(!coming("late/gpu") && owner().catalogue.is_empty());
    retire();
    assert!(!undrawable("late/gpu"), "a new world, or device, starts afresh");
}

#[test]
fn a_cast_never_waits_for_effects_prepared_ahead() {
    let _one = Reset::take();
    let effect = NativeEffect::pending();
    for i in 0..9 {
        owner().submit(format!("q{i}"), effect.effect.clone(), false);
    }
    let sent = std::mem::take(&mut owner().catalogue);
    owner().gpu.extend(sent);
    assert!(take_gpu(true).is_empty());
    assert_eq!(take_gpu(false).keys().collect::<Vec<_>>(), ["q0"], "one at a time");
    // Bound already, still waiting for the GPU: the real cast moves it to the other lane.
    used(None, "q7", &effect);
    used(None, "q3", &effect);
    assert_eq!(take_gpu(true).keys().collect::<Vec<_>>(), ["q3", "q7"]);
    assert_eq!(take_gpu(false).len(), 1);
}

/// A lazy table that refuses every program (its session is never opened).
fn refusing(programs: &[&str]) -> Arc<LazyDirect> {
    Arc::new(LazyDirect {
        repo: PathBuf::new(),
        legacy: PathBuf::new(),
        specs: Default::default(),
        failed: Mutex::new(programs.iter().map(|p| (p.to_string(), "refused".to_string())).collect()),
        bound: Default::default(),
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
    assert_eq!(first_use_waiting(), 0);
    assert!(owner().jobs.is_empty());
}

#[test]
fn a_retired_world_answers_its_casts_and_passes_nothing_on() {
    let _one = Reset::take();
    let lazy = refusing(&[]);
    let old = world();
    owner().running = true; // the worker is busy with another program
    let ticket = request(&lazy, "late/queued", true);
    enqueue_lazy_effect("late/bound".into(), NativeEffect::pending().effect);
    owner().prefetched.insert(47);
    retire();
    assert!(ticket.get().is_some_and(|r| r.is_err()));
    let g = owner();
    assert!(g.world != old && !g.installed && !g.running);
    assert!(g.jobs.is_empty() && g.open.is_empty() && g.entries.is_empty() && g.catalogue.is_empty() && g.gpu.is_empty() && g.prefetched.is_empty());
}

#[test]
fn a_program_bound_after_its_world_closed_goes_nowhere() {
    let _one = Reset::take();
    let lazy = refusing(&[]);
    let old = world();
    expect("late/gone", true);
    retire();
    let native = NativeEffect::pending();
    deliver(old, &lazy, "late/gone", native.effect.clone(), Arc::new(native));
    assert_eq!(first_use_waiting(), 0);
    assert!(shared_effect("late/gone").is_none() && owner().catalogue.is_empty());
    assert!(!enqueue_lazy_effect_of(old, "late/gone".into(), NativeEffect::pending().effect));
    assert!(owner().catalogue.is_empty());
}

#[test]
fn a_program_bound_in_an_earlier_world_is_only_built_again() {
    let _one = Reset::take();
    let lazy = refusing(&[]);
    let native = Arc::new(NativeEffect::pending());
    lazy.bound.lock().unwrap().insert("late/known".into(), (native.effect.clone(), native.clone()));
    let mut state = State { plans: BTreeMap::new(), timelines: None, effects: BTreeMap::new(), announced: BTreeSet::new(), missiles: None, lazy: Some(lazy) };
    assert!(matches!(state.ensure_effect("late/known"), Ok(Bound::Ready(_))));
    assert!(coming("late/known"), "not on this world's GPU yet");
    for _ in 0..64 {
        state.ensure_effect("late/known").unwrap();
    }
    assert_eq!(owner().catalogue.len(), 1, "sent once");
}

#[test]
fn a_gpu_stream_closed_with_its_world_leaves_no_cast_waiting() {
    let _one = Reset::take();
    expect("late/streaming", true);
    drop(crate::map_particles::particle_gpu::stream::Stream::of(["late/streaming".to_string()].into()));
    assert!(!coming("late/streaming"));
}

#[test]
fn the_classic_picture_ends_waiting_casts_and_quiet_work() {
    let _one = Reset::take();
    let lazy = refusing(&[]);
    owner().running = true;
    let quiet = request(&lazy, "late/quiet", false);
    let (_t, fx) = late("late/cast", 0.);
    let (_u, mut aura) = late("late/worn", 0.);
    aura.range_s = f32::INFINITY;
    let mut casts = [fx, aura];
    pause_first_use(&mut casts);
    assert!(casts[0].report.finished && !casts[1].report.finished);
    assert!(quiet.get().is_some_and(|r| r.is_err()) && !coming("late/quiet"));
    owner().running = false;
}
