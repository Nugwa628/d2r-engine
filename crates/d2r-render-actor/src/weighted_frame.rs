//! Single-pass weighted translucent accumulation and resolve per frame.
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::thread::ThreadId;

type Targets = [wgpu::Texture; 2];

struct State<T> {
    now: Option<Shared<T>>,
    encoders: Vec<u64>,
    broken: Option<&'static str>,
}

struct Shared<T> {
    targets: T,
    thread: ThreadId,
    cleared: bool,
    draws: usize,
}

impl<T> State<T> {
    fn begin(&mut self, targets: Option<T>) {
        self.encoders.clear();
        self.now = targets.filter(|_| self.broken.is_none()).map(|targets| Shared {
            targets,
            thread: std::thread::current().id(),
            cleared: false,
            draws: 0,
        });
    }

    fn breach(&mut self, why: &'static str) {
        if self.broken.is_none() {
            self.broken = Some(why);
            eprintln!("weighted frame resolve: OFF for this run ({why}); every pass resolves for itself");
        }
    }

    fn at(&mut self, encoder: u64) -> Option<&mut Shared<T>> {
        if self.now.as_ref()?.thread != std::thread::current().id() {
            self.breach("a pass was recorded on another thread");
            self.now = None;
            return None;
        }
        match self.encoders.iter().position(|e| *e == encoder) {
            None => self.encoders.push(encoder),
            Some(i) if i + 1 < self.encoders.len() => {
                self.breach("a pass went into an earlier encoder than the one before it");
            }
            Some(_) => {}
        }
        self.now.as_mut()
    }

    fn join(&mut self, encoder: u64) -> Option<bool> {
        self.at(encoder).map(|s| std::mem::replace(&mut s.cleared, true))
    }

    fn waits(&mut self, encoder: u64) -> bool {
        self.at(encoder).is_some_and(|s| s.draws > 0)
    }

    fn resolved(&mut self, encoder: u64) -> bool {
        self.at(encoder).is_some_and(|s| {
            s.cleared = false;
            std::mem::take(&mut s.draws) > 0
        })
    }

    fn pushed(&mut self, encoder: u64) {
        if let Some(i) = self.encoders.iter().position(|e| *e == encoder) {
            if i > 0 {
                self.breach("the encoders were handed over in another order than they were recorded in");
            }
            self.encoders.remove(i);
        }
    }
}

static STATE: Mutex<State<Targets>> =
    Mutex::new(State { now: None, encoders: Vec::new(), broken: None });

fn state() -> std::sync::MutexGuard<'static, State<Targets>> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

fn state_of(
    sum: &wgpu::TextureView,
    reveal: &wgpu::TextureView,
    hdr: &wgpu::Texture,
) -> Option<std::sync::MutexGuard<'static, State<Targets>>> {
    let state = state();
    let [s, r] = &state.now.as_ref()?.targets;
    (s == sum.texture() && r == reveal.texture() && crate::hdr_pair::index_of(hdr).is_some())
        .then_some(state)
}

fn id(encoder: &wgpu::CommandEncoder) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    encoder.hash(&mut h);
    h.finish()
}

pub fn join(
    encoder: &wgpu::CommandEncoder,
    sum: &wgpu::TextureView,
    reveal: &wgpu::TextureView,
    hdr: &wgpu::Texture,
) -> Option<[wgpu::LoadOp<wgpu::Color>; 2]> {
    state_of(sum, reveal, hdr)?.join(id(encoder)).map(loads)
}

fn loads(cleared: bool) -> [wgpu::LoadOp<wgpu::Color>; 2] {
    if cleared {
        [wgpu::LoadOp::Load; 2]
    } else {
        [wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]
    }
}

pub fn drawn(draws: usize) {
    if let Some(s) = state().now.as_mut() {
        s.draws += draws;
    }
}

pub fn waits(
    encoder: &wgpu::CommandEncoder,
    sum: &wgpu::TextureView,
    reveal: &wgpu::TextureView,
    hdr: &wgpu::Texture,
) -> bool {
    state_of(sum, reveal, hdr).is_some_and(|mut s| s.waits(id(encoder)))
}

pub fn resolved(
    encoder: &wgpu::CommandEncoder,
    sum: &wgpu::TextureView,
    reveal: &wgpu::TextureView,
    hdr: &wgpu::Texture,
) {
    if let Some(mut s) = state_of(sum, reveal, hdr) {
        s.resolved(id(encoder));
    }
}

pub fn pushed(encoder: &wgpu::CommandEncoder) {
    let mut s = state();
    if !s.encoders.is_empty() {
        s.pushed(id(encoder));
    }
}

#[cfg(all(feature = "map-shadow", feature = "map-particles"))]
#[derive(Default)]
pub struct WeightedFrame {
    targets: Option<crate::map_hair_weighted::WeightedTargets>,
    failed: bool,
}

#[cfg(all(feature = "map-shadow", feature = "map-particles"))]
impl WeightedFrame {
    pub fn begin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, hdr: &wgpu::Texture) {
        state().begin(None);
        if self.failed || crate::hdr_pair::index_of(hdr).is_none() {
            return;
        }
        let extent = [hdr.width(), hdr.height()];
        if self.targets.as_ref().is_none_or(|t| t.extent != extent) {
            use crate::map_hair_weighted::{WeightedTargets, resolve_wgsl};
            let made = resolve_wgsl().and_then(|(vs, ps, source)| {
                WeightedTargets::new(device, queue, extent, (&vs, &ps, &source))
                    .map_err(|e| format!("{e:?}"))
            });
            match made {
                Ok(t) => self.targets = Some(t),
                Err(e) => {
                    self.failed = true;
                    eprintln!("weighted frame resolve: OFF ({e})");
                    return;
                }
            }
        }
        state().begin(
            self.targets
                .as_ref()
                .map(|t| [t.sum_view.texture().clone(), t.reveal_view.texture().clone()]),
        );
    }

    pub fn flush(&self, encoder: &mut wgpu::CommandEncoder) -> crate::Result<()> {
        let waits = state().resolved(id(encoder));
        let (Some(t), Some((hdr, view))) =
            (self.targets.as_ref().filter(|_| waits), crate::hdr_pair::current())
        else {
            return Ok(());
        };
        t.resolve.encode(encoder, &hdr, &view)
    }

    pub fn end(&self, encoder: &mut wgpu::CommandEncoder) -> crate::Result<()> {
        let r = self.flush(encoder);
        state().now = None;
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_first_weighted_pass_of_frame_clears() {
        assert!(matches!(
            loads(false),
            [wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), wgpu::LoadOp::Clear(wgpu::Color::WHITE)]
        ));
        assert!(matches!(loads(true), [wgpu::LoadOp::Load, wgpu::LoadOp::Load]));
    }

    fn frame() -> State<()> {
        let mut s = State { now: None, encoders: vec![], broken: None };
        s.begin(Some(()));
        s
    }

    fn draw(s: &mut State<()>, encoder: u64, draws: usize) -> bool {
        let cleared = s.join(encoder).expect("joins");
        s.now.as_mut().unwrap().draws += draws;
        cleared
    }

    #[test]
    fn frame_in_order_is_shared_and_resolved_once() {
        let mut s = frame();
        for _ in 0..3 {
            s.begin(Some(()));
            assert!(!draw(&mut s, 1, 2));
            assert!(draw(&mut s, 1, 1));
            s.pushed(1);
            s.pushed(7);
            assert!(draw(&mut s, 2, 0));
            assert!(s.waits(2));
            assert!(s.resolved(2));
            assert!(!s.waits(2) && !s.resolved(2));
            assert!(!draw(&mut s, 2, 1));
            assert!(s.resolved(2));
            s.now = None;
            s.pushed(2);
            assert!(s.encoders.is_empty() && s.broken.is_none());
        }
    }

    #[test]
    fn waiting_draws_persist_until_resolve_recorded() {
        let mut s = frame();
        draw(&mut s, 1, 3);
        assert!(s.waits(1) && s.waits(1));
        assert_eq!(s.join(1), Some(true));
        assert!(s.resolved(1));
        draw(&mut s, 1, 0);
        assert!(!s.waits(1) && !s.resolved(1));
    }

    #[test]
    fn encoders_out_of_order_disable_sharing() {
        let mut s = frame();
        draw(&mut s, 1, 1);
        draw(&mut s, 2, 1);
        s.pushed(2);
        assert!(s.broken.is_some());
        assert!(s.resolved(2));
        s.begin(Some(()));
        assert!(s.join(3).is_none() && !s.resolved(3));

        let mut s = frame();
        draw(&mut s, 1, 1);
        draw(&mut s, 2, 1);
        assert!(draw(&mut s, 1, 1));
        assert!(s.broken.is_some());
    }

    #[test]
    fn pass_on_another_thread_does_not_join() {
        let mut s = frame();
        draw(&mut s, 1, 1);
        std::thread::scope(|t| t.spawn(|| assert!(s.join(1).is_none())).join().unwrap());
        assert!(s.broken.is_some() && s.join(1).is_none());
        s.begin(Some(()));
        assert!(s.join(1).is_none());
    }
}
