//! A unit's palette uploads packed off the frame thread, with the pose they come from.
//!
//! A moving unit rewrites its body, fur and slice-1 caster palettes every frame. The bytes depend only on the new
//! pose, the pose written before and the unit's fixed buffer plans ([`BufferPlan`]), so the worker that poses the unit
//! packs them too, straight into upload belt space reserved for it ([`crate::upload::Belt::reserve`]). The stage then
//! only records the copies, at the points and in the order where it would have written the same bytes.
//!
//! A set is used only when the unit still holds the plans and the previous pose the job was given; otherwise, and for
//! an unchanged pose or one that does not pack, the stage writes that set itself as before.
use crate::palette_pack::{BufferPlan, PREV};
use crate::upload::{Region, Writer};
use crate::Result;
use std::ops::Range;
use std::sync::Arc;

/// The skin matrices of one pose, shared by every palette set written from it.
pub type Skin = Arc<Vec<[f32; 16]>>;

/// The palette sets of a unit, in upload order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    Body,
    Fur,
    Caster,
}
const SETS: usize = 3;

/// One set to pack: its buffers and the pose they hold as current.
struct Planned {
    buffers: Arc<Vec<BufferPlan>>,
    /// None: the previous rows are the current ones (the key-4 body).
    previous: Option<Skin>,
}

/// The sets one unit rewrites when its pose changes.
#[derive(Default)]
pub struct Plan {
    sets: [Option<Planned>; SETS],
}

impl Plan {
    /// Adds `set` with its `buffers`; `previous` is the pose they hold as current (None for the body, whose previous
    /// rows equal its current ones).
    pub fn add(&mut self, set: Set, buffers: &Arc<Vec<BufferPlan>>, previous: Option<&Skin>) {
        self.sets[set as usize] = Some(Planned { buffers: buffers.clone(), previous: previous.cloned() });
    }

    /// Bytes [`Self::pack`] writes at most.
    pub fn bytes(&self) -> usize {
        self.sets.iter().flatten().map(|p| p.buffers.iter().map(|b| b.extent).sum::<usize>() * if p.previous.is_some() { 2 } else { 1 }).sum()
    }

    /// Packs every set for the pose `skin` into `out` (cleared first).
    pub fn pack(self, skin: &[[f32; 16]], out: &mut Vec<u8>) -> Packed {
        out.clear();
        let starts = std::array::from_fn(|i| {
            let start = out.len();
            let packed = self.sets[i].as_ref().is_some_and(|p| match p.pack(skin, out) {
                Ok(moved) => moved,
                Err(_) => false,
            });
            if !packed {
                out.truncate(start);
            }
            packed.then_some(start)
        });
        Packed { plan: self, starts, region: None }
    }
}

impl Planned {
    /// False (nothing to copy) when the pose did not move.
    fn pack(&self, skin: &[[f32; 16]], out: &mut Vec<u8>) -> Result<bool> {
        if self.previous.as_ref().is_some_and(|p| p[..] == *skin) {
            return Ok(false);
        }
        for buffer in self.buffers.iter().filter(|b| b.extent != 0) {
            for pose in [Some(skin), self.previous.as_ref().map(|p| &p[..])].into_iter().flatten() {
                let at = out.len();
                out.resize(at + buffer.extent, 0);
                buffer.pack(pose, &mut out[at..])?;
            }
        }
        Ok(true)
    }
}

/// The packed sets of one pose and where their bytes are.
pub struct Packed {
    plan: Plan,
    /// Start of each set's bytes; None: not packed.
    starts: [Option<usize>; SETS],
    region: Option<Region>,
}

impl Packed {
    /// The packed bytes were written to `region`.
    pub fn at(mut self, region: Region) -> Self {
        self.region = Some(region);
        self
    }

    /// The writes of `set` in the order the serial writer makes them: (buffer index, buffer offset, packed bytes).
    /// None when the set was not packed for exactly these `buffers` and `previous` pose.
    pub fn writes(&self, set: Set, buffers: &Arc<Vec<BufferPlan>>, previous: Option<&Skin>) -> Option<impl Iterator<Item = (usize, u64, Range<usize>)> + '_> {
        let mut at = self.starts[set as usize]?;
        let planned = self.plan.sets[set as usize].as_ref()?;
        let same_pose = match (&planned.previous, previous) {
            (None, None) => true,
            (Some(planned), Some(held)) => Arc::ptr_eq(planned, held),
            _ => false,
        };
        if !same_pose || !Arc::ptr_eq(&planned.buffers, buffers) {
            return None;
        }
        let own_previous = planned.previous.is_some();
        Some(planned.buffers.iter().enumerate().filter(|(_, b)| b.extent != 0).flat_map(move |(i, b)| {
            let current = at..at + b.extent;
            let previous = if own_previous { current.end..current.end + b.extent } else { current.clone() };
            at = previous.end;
            [(i, 0, current), (i, PREV as u64, previous)]
        }))
    }

    /// Records the copies of `set` to `targets` (one per buffer of the plan). False: nothing was recorded and the
    /// caller writes the set itself.
    pub fn copy<'t>(&self, up: &mut Writer<'_>, set: Set, buffers: &Arc<Vec<BufferPlan>>, previous: Option<&Skin>, targets: impl Fn(usize) -> &'t wgpu::Buffer) -> bool {
        let (Some(region), Some(writes)) = (&self.region, self.writes(set, buffers, previous)) else { return false };
        for (i, offset, bytes) in writes {
            up.copy(targets(i), offset, region, bytes);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upload::{Belt, Write};
    use std::collections::BTreeMap;

    fn device() -> (wgpu::Device, wgpu::Queue) {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::NOOP;
        desc.backend_options.noop.enable = true;
        let adapter = crate::block_on(wgpu::Instance::new(desc).request_adapter(&Default::default())).expect("noop adapter");
        crate::block_on(adapter.request_device(&Default::default())).expect("noop device")
    }

    fn pose(unit: u64, step: u32) -> Vec<[f32; 16]> {
        (0..40).map(|b| std::array::from_fn(|i| (unit * 1000 + step as u64 * 100 + b) as f32 + i as f32 * 0.25)).collect()
    }

    /// The buffer plans of three monster kinds: packed with fur, one buffer per mesh, and one with an empty buffer.
    fn kinds() -> Vec<[Option<Arc<Vec<BufferPlan>>>; SETS]> {
        let single = |bones: &[u32]| BufferPlan::single(bones);
        let packed = BufferPlan { entries: vec![(vec![0, 3, 7], 0), (vec![2, 39], 256)], extent: 256 + 96, size: 256 + crate::palette_pack::WINDOW };
        let plans = |b: Vec<BufferPlan>| Some(Arc::new(b));
        vec![
            [plans(vec![packed.clone()]), plans(vec![single(&[1, 5]), single(&[8])]), plans(vec![packed.clone(), single(&[4])])],
            [plans(vec![single(&[0, 1]), single(&[2, 3, 4])]), None, plans(vec![single(&[0, 1, 2])])],
            [plans(vec![packed, single(&[6])]), None, plans(vec![single(&[]), single(&[9, 10])])],
        ]
    }

    struct Unit {
        kind: usize,
        targets: Vec<Vec<wgpu::Buffer>>,
        previous: [Option<Skin>; SETS],
    }

    struct Crowd {
        belt: Option<Belt>,
        units: BTreeMap<u64, Unit>,
    }

    const ORDER: [Set; SETS] = [Set::Body, Set::Fur, Set::Caster];

    impl Crowd {
        fn spawn(&mut self, device: &wgpu::Device, id: u64) {
            let kind = id as usize % 3;
            let targets = kinds()[kind].iter().map(|set| {
                set.iter().flat_map(|b| b.iter()).map(|b| {
                    device.create_buffer(&wgpu::BufferDescriptor { label: None, size: b.size as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false })
                }).collect()
            }).collect();
            self.units.insert(id, Unit { kind, targets, previous: [const { None }; SETS] });
        }

        /// Poses and uploads one frame; `ahead` packs on the workers first. Returns the sets taken from them.
        fn frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, kinds: &[[Option<Arc<Vec<BufferPlan>>>; SETS]], poses: &BTreeMap<u64, Skin>, ahead: bool, stale: Option<u64>) -> usize {
            let mut jobs: Vec<(u64, Option<(Plan, crate::upload::Reserved)>, Option<Packed>)> = Vec::new();
            if let Some(belt) = self.belt.as_mut().filter(|_| ahead) {
                for (&id, u) in &self.units {
                    let mut plan = Plan::default();
                    for set in ORDER {
                        let previous = u.previous[set as usize].as_ref();
                        if let Some(b) = kinds[u.kind][set as usize].as_ref().filter(|_| set == Set::Body || previous.is_some()) {
                            plan.add(set, b, previous.filter(|_| set != Set::Body));
                        }
                    }
                    let space = belt.reserve(plan.bytes() as u64).unwrap();
                    jobs.push((id, Some((plan, space)), None));
                }
                let r = crate::workers::steal_each(8, &mut jobs, &|(id, job, out)| {
                    let (plan, space) = job.take().unwrap();
                    let mut bytes = vec![0xAA; 7];
                    let packed = plan.pack(&poses[id], &mut bytes);
                    *out = Some(packed.at(space.fill(&bytes)));
                });
                assert!(!r.panicked);
            }
            if let Some(u) = stale.and_then(|id| self.units.get_mut(&id)) {
                u.previous = u.previous.clone().map(|p| p.map(|p| Arc::new(p.to_vec())));
            }
            let mut taken = 0;
            let mut up = Writer::open(&mut self.belt, device, queue);
            for (&id, u) in &mut self.units {
                let packed = jobs.iter().find(|j| j.0 == id).and_then(|j| j.2.as_ref());
                for set in ORDER {
                    let i = set as usize;
                    let Some(plans) = &kinds[u.kind][i] else { continue };
                    let previous = u.previous[i].as_ref().filter(|_| set != Set::Body);
                    let skin = &poses[&id];
                    if packed.is_some_and(|p| p.copy(&mut up, set, plans, previous, |b| &u.targets[i][b])) {
                        taken += 1;
                    } else {
                        for (plan, target) in plans.iter().zip(&u.targets[i]).filter(|(p, _)| p.extent != 0) {
                            let mut current = vec![0; plan.extent];
                            if plan.pack(skin, &mut current).is_err() {
                                break;
                            }
                            let mut before = current.clone();
                            if let Some(p) = previous {
                                plan.pack(p, &mut before).unwrap();
                            }
                            up.write(target, 0, &current);
                            up.write(target, PREV as u64, &before);
                        }
                    }
                    if skin.len() == 40 {
                        u.previous[i] = Some(skin.clone());
                    }
                }
            }
            up.finish(queue);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            taken
        }

        fn contents(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<(u64, Vec<u8>)> {
            let mut out = Vec::new();
            for (&id, u) in &self.units {
                for b in u.targets.iter().flatten() {
                    let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: b.size(), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
                    let mut e = device.create_command_encoder(&Default::default());
                    e.copy_buffer_to_buffer(b, 0, &read, 0, b.size());
                    queue.submit([e.finish()]);
                    read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
                    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    out.push((id, read.slice(..).get_mapped_range().unwrap().to_vec()));
                }
            }
            out
        }
    }

    /// A mixed crowd with spawns, deaths, held poses, a unit whose pose lacks bones and a job made stale before its
    /// stage: every palette buffer holds the same bytes after every frame whether the workers packed it or not.
    #[test]
    fn packed_ahead_crowd_uploads_the_serial_bytes() {
        let (device, queue) = device();
        let kinds = kinds();
        let crowd = || Crowd { belt: Some(Belt::new(&device)), units: BTreeMap::new() };
        let (mut serial, mut ahead) = (crowd(), crowd());
        let mut taken = 0;
        for frame in 0..14u32 {
            for c in [&mut serial, &mut ahead] {
                if frame == 0 {
                    (0..20).for_each(|id| c.spawn(&device, id));
                }
                if frame % 3 == 1 {
                    c.spawn(&device, 100 + frame as u64);
                    c.units.remove(&(frame as u64 / 3));
                }
            }
            let poses: BTreeMap<u64, Skin> = serial.units.keys().map(|&id| {
                let step = if id % 5 == 0 { frame / 3 } else { frame };
                let mut p = pose(id, step);
                if id == 7 && frame % 4 == 2 {
                    p.truncate(3);
                }
                if id == 8 && frame % 4 == 3 {
                    p[7][2] = f32::NAN;
                }
                (id, Arc::new(p))
            }).collect();
            let stale = (frame % 2 == 1).then_some(11);
            assert_eq!(serial.frame(&device, &queue, &kinds, &poses, false, stale), 0);
            taken += ahead.frame(&device, &queue, &kinds, &poses, true, stale);
            let (want, got) = (serial.contents(&device, &queue), ahead.contents(&device, &queue));
            assert!(want.iter().any(|(_, b)| b.iter().any(|&b| b != 0)), "the test device keeps buffer contents");
            assert!(want == got, "frame {frame}");
        }
        assert!(taken > 400, "{taken} sets came from the workers");
    }

    #[test]
    fn a_set_is_used_only_for_its_own_plans_and_previous_pose() {
        let kind = &kinds()[0];
        let (body, caster) = (kind[0].as_ref().unwrap(), kind[2].as_ref().unwrap());
        let previous = Arc::new(pose(1, 0));
        let plan = || {
            let mut plan = Plan::default();
            plan.add(Set::Body, body, None);
            plan.add(Set::Caster, caster, Some(&previous));
            plan
        };
        let mut bytes = Vec::new();
        assert_eq!(plan().bytes(), body[0].extent + 2 * (caster[0].extent + caster[1].extent));
        let packed = plan().pack(&pose(1, 1), &mut bytes);
        assert_eq!(bytes.len(), plan().bytes());
        assert!(packed.writes(Set::Body, body, None).is_some());
        assert!(packed.writes(Set::Caster, caster, Some(&previous)).is_some());
        assert!(packed.writes(Set::Fur, body, None).is_none(), "never planned");
        assert!(packed.writes(Set::Caster, &Arc::new(caster.to_vec()), Some(&previous)).is_none(), "another plan");
        assert!(packed.writes(Set::Caster, caster, Some(&Arc::new(previous.to_vec()))).is_none(), "another previous pose");
        assert!(packed.writes(Set::Caster, caster, None).is_none(), "no previous pose held");
        let still = plan().pack(&previous, &mut bytes);
        assert!(still.writes(Set::Caster, caster, Some(&previous)).is_none(), "an unchanged pose settles on the stage");
        assert_eq!(bytes.len(), body[0].extent);
    }
}
