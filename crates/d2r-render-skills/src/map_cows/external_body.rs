//! Opt-in CPU evidence for one external supplier in a completed monster stage.
use super::{Cows, DrawState};
use crate::map_actor::ActorMesh;
use crate::map_external_units::{external_id, with_external_units};
use crate::map_viewer::{M4, mul, transform};
use crate::world_frame::server_key;
use crate::world_host::extent::ext;
use std::sync::atomic::{AtomicU64, Ordering};

pub const ENV: &str = "D2R_EXTERNAL_BODY_GEOMETRY";

/// Issued before the host's Scene::frame call. Keep with that call's world and frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTicket {
    host_frame: u64,
    serial: u64,
}

impl FrameTicket {
    /// Renderer-issued ordinal of this specific staged redraw.
    pub fn render_frame_serial(&self) -> u64 {
        self.serial
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct StageView {
    ticket: FrameTicket,
    vp: M4,
    extent: [u32; 2],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Stage {
    view: StageView,
    renderer_frame: u64,
    revision: u64,
    suppliers: usize,
}

#[derive(Default)]
pub(super) enum Probe {
    #[default]
    Off,
    Armed(FrameTicket),
    Viewed(StageView),
    Complete(Stage),
}

impl Probe {
    fn arm(&mut self, host_frame: u64, enabled: bool) -> Option<FrameTicket> {
        *self = Self::Off;
        if !enabled {
            return None;
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let serial = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        let ticket = FrameTicket { host_frame, serial };
        *self = Self::Armed(ticket);
        Some(ticket)
    }

    pub(super) fn view(&mut self, view: &M4, projection: &M4) {
        if let Self::Armed(ticket) = *self {
            let vp = mul(view, projection);
            let extent = ext();
            if vp.iter().all(|n| n.is_finite()) && !extent.contains(&0) {
                *self = Self::Viewed(StageView { ticket, vp, extent });
                return;
            }
        }
        *self = Self::Off;
    }

    pub(super) fn start_stage(&mut self) -> Option<StageView> {
        match std::mem::take(self) {
            Self::Viewed(view) => Some(view),
            _ => None,
        }
    }

    pub(super) fn finish(
        &mut self,
        view: StageView,
        renderer_frame: u64,
        revision: u64,
        suppliers: usize,
    ) {
        if view.extent == ext() {
            *self = Self::Complete(Stage {
                view,
                renderer_frame,
                revision,
                suppliers,
            });
        }
    }
}

/// Pixel bounds are unoccluded CPU projections in [left, top, width, height].
#[derive(Debug)]
pub struct Surface {
    pub world_bounds: [[f32; 3]; 2],
    pub pixel_bounds: [f32; 4],
    pub triangles: usize,
    /// Replayed raw20 mesh ray, sampled at the pixel centre, in clip w.
    pub cursor_hit_w: Option<f32>,
}

#[derive(Debug)]
pub struct Attachment {
    pub slot: usize,
    pub part: String,
    pub variant: String,
    pub model: String,
    pub socket: String,
    pub world: M4,
    pub surface: Surface,
}

#[derive(Debug)]
pub struct Body {
    pub monstats: String,
    pub entity: String,
    pub clip: &'static str,
    pub clip_seconds: f32,
    pub actor_world: M4,
    pub actor_root_pixel: [f32; 2],
    /// Present only for one identifiable parentless bone with a retained staged pose.
    pub rig_root: Option<(String, M4, [f32; 2])>,
    /// Reconstructed Standard body groups, with the instance's actual appearance mask.
    pub standard: Surface,
    pub attachments: Vec<Attachment>,
    pub pick_cube_half: f32,
    pub pick_cube_pixel: [f32; 4],
}

#[derive(Debug)]
pub enum Observation {
    EmptyExternalStore,
    NoStagedBody,
    Body(Box<Body>),
}

#[derive(Debug)]
pub struct Readout {
    pub host_frame: u64,
    pub renderer_frame: u64,
    pub supplier_revision: u64,
    pub supplier_key: u64,
    pub renderer_id: u64,
    pub guid: u32,
    pub generation: u32,
    pub view_projection: M4,
    pub extent: [u32; 2],
    pub cursor: Option<[u32; 2]>,
    pub observation: Observation,
}

impl Cows {
    pub fn begin_external_body_frame(&mut self, host_frame: u64) -> Option<FrameTicket> {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let enabled = *ENABLED.get_or_init(|| std::env::var(ENV).as_deref() == Ok("1"));
        self.external_body_probe.arm(host_frame, enabled)
    }

    /// Supply the selected external key and the independently resolved town/registry owner.
    /// Call while this renderer still holds the stage associated with the copied host frame.
    #[allow(clippy::too_many_arguments)]
    pub fn external_body_geometry(
        &self,
        ticket: FrameTicket,
        host_frame: u64,
        supplier_key: u64,
        guid: u32,
        generation: u32,
        vp: &M4,
        extent: [u32; 2],
        cursor: Option<[u32; 2]>,
    ) -> Option<Readout> {
        let Probe::Complete(stage) = self.external_body_probe else {
            return None;
        };
        if ticket != stage.view.ticket
            || ticket.host_frame != host_frame
            || stage.renderer_frame != self.frame
            || extent != stage.view.extent
            || extent != ext()
            || vp.map(f32::to_bits) != stage.view.vp.map(f32::to_bits)
            || server_key(generation, guid)? != supplier_key
            || cursor.is_some_and(|p| p[0] >= extent[0] || p[1] >= extent[1])
        {
            return None;
        }
        let id = external_id(supplier_key)?;
        let kind_name = with_external_units(|store| {
            (store.revision() == stage.revision)
                .then(|| store.get(supplier_key).map(|u| u.monstats.clone()))
        })?;
        let observation = if stage.suppliers == 0 {
            Observation::EmptyExternalStore
        } else {
            let kind_name = kind_name?;
            let mut rows = self.kinds.iter().flat_map(|k| {
                k.states
                    .iter()
                    .filter(move |(row_id, _)| *row_id == id)
                    .map(move |(_, state)| (k, *state))
            });
            match rows.next() {
                Some((k, _))
                    if rows.next().is_some() || k.monstats != kind_name || k.body_tier != 0 =>
                {
                    return None;
                }
                Some((k, DrawState::Ready)) => {
                    let skip = self.appearance.skip(&kind_name, id);
                    Observation::Body(Box::new(staged_body(k, id, skip, vp, extent, cursor)?))
                }
                _ => Observation::NoStagedBody,
            }
        };
        // A producer can replace even the same supplier key while the selected pose is reconstructed.
        if !with_external_units(|store| store.revision() == stage.revision) || extent != ext() {
            return None;
        }
        Some(Readout {
            host_frame,
            renderer_frame: stage.renderer_frame,
            supplier_revision: stage.revision,
            supplier_key,
            renderer_id: id,
            guid,
            generation,
            view_projection: *vp,
            extent,
            cursor,
            observation,
        })
    }
}

fn staged_body(
    k: &super::KindActors,
    id: u64,
    skip: &[(usize, u32)],
    vp: &M4,
    extent: [u32; 2],
    cursor: Option<[u32; 2]>,
) -> Option<Body> {
    let cow = k.cows.get(&id)?;
    cow.gpu.as_ref()?;
    cow.staged?;
    let (clip, bits) = cow.skinned?;
    let seconds = f32::from_bits(bits);
    if !seconds.is_finite()
        || !affine(&cow.pick_world)
        || !k.view_h.is_finite()
        || k.view_h <= 0.
    {
        return None;
    }
    let world = cow.pick_world;
    let root = [world[12], world[13], world[14]];
    let root_px = project(root, vp, extent)?;
    let bounds = [-k.view_h, k.view_h].map(|d| root.map(|x| x + d));
    let mut cube = Bounds::<2>::new();
    for i in 0..8 {
        cube.add(project(
            std::array::from_fn(|a| bounds[(i >> a) & 1][a]),
            vp,
            extent,
        )?)?;
    }
    let ndc = cursor.map(|[x, y]| {
        [
            2. * (x as f32 + 0.5) / extent[0] as f32 - 1.,
            1. - 2. * (y as f32 + 0.5) / extent[1] as f32,
        ]
    });
    let mut pose = k.set.pose(clip, seconds).ok()?;

    for (i, mesh) in pose.meshes.iter_mut().enumerate() {
        std::sync::Arc::make_mut(&mut mesh.groups).retain(|g| !skip.contains(&(i, g.first_index)));
    }
    let standard = surface(&pose.meshes, &world, vp, extent, ndc)?;
    let mut attachments = Vec::with_capacity(cow.pick_items.len());
    for &(wi, mi, world) in &cow.pick_items {
        let weapon = k.weapons.get(wi)?;
        let model = weapon.model_paths.get(mi)?;
        let surface = surface(weapon.models.drawable_meshes(mi), &world, vp, extent, ndc)?;
        attachments.push(Attachment {
            slot: weapon.slot,
            part: weapon.part.clone(),
            variant: weapon.variant.clone(),
            model: model.clone(),
            socket: weapon.socket_name.clone(),
            world,
            surface,
        });
    }
    let rig_root = cow.pose_world.as_ref().and_then(|bones| {
        let skeleton = k.set.skeleton();
        if bones.len() != skeleton.bones.len() {
            return None;
        }
        let mut roots = skeleton
            .bones
            .iter()
            .enumerate()
            .filter(|(_, b)| b.parent == -1);
        let (i, bone) = roots.next()?;
        if roots.next().is_some() || !affine(&bones[i]) {
            return None;
        }
        let m = mul(&bones[i], &world);
        if !affine(&m) {
            return None;
        }
        Some((
            bone.name.clone(),
            m,
            project([m[12], m[13], m[14]], vp, extent)?,
        ))
    });
    Some(Body {
        monstats: k.monstats.clone(),
        entity: k.set.entity.clone(),
        clip,
        clip_seconds: seconds,
        actor_world: world,
        actor_root_pixel: root_px,
        rig_root,
        standard,
        attachments,
        pick_cube_half: k.view_h,
        pick_cube_pixel: cube.rect()?,
    })
}

fn affine(m: &M4) -> bool {
    m.iter().all(|v| v.is_finite()) && [m[3], m[7], m[11], m[15]] == [0., 0., 0., 1.]
}

fn project(p: [f32; 3], vp: &M4, size: [u32; 2]) -> Option<[f32; 2]> {
    let q = transform([p[0], p[1], p[2], 1.], vp);
    if !q.iter().all(|n| n.is_finite()) || q[3] <= 0. {
        return None;
    }
    let px = [
        (q[0] / q[3] + 1.) * 0.5 * size[0] as f32,
        (1. - q[1] / q[3]) * 0.5 * size[1] as f32,
    ];
    px.iter().all(|n| n.is_finite()).then_some(px)
}

struct Bounds<const N: usize>([f32; N], [f32; N]);
impl<const N: usize> Bounds<N> {
    fn new() -> Self {
        Self([f32::INFINITY; N], [f32::NEG_INFINITY; N])
    }
    fn add(&mut self, p: [f32; N]) -> Option<()> {
        for (i, x) in p.into_iter().enumerate() {
            if !x.is_finite() {
                return None;
            }
            self.0[i] = self.0[i].min(x);
            self.1[i] = self.1[i].max(x);
        }
        Some(())
    }
}
impl Bounds<2> {
    fn rect(self) -> Option<[f32; 4]> {
        let [x, y] = self.0;
        let r = [x, y, self.1[0] - x, self.1[1] - y];
        r.iter().all(|v| v.is_finite()).then_some(r)
    }
}

fn surface(
    meshes: &[ActorMesh],
    world: &M4,
    vp: &M4,
    extent: [u32; 2],
    ndc: Option<[f32; 2]>,
) -> Option<Surface> {
    if !affine(world) {
        return None;
    }
    let mvp = mul(world, vp);
    if !mvp.iter().all(|n| n.is_finite()) {
        return None;
    }
    let mut bounds = Bounds::<3>::new();
    let mut pixels = Bounds::<2>::new();
    let mut triangles = 0usize;
    for mesh in meshes {
        for group in mesh.groups.iter() {
            let first = group.first_index as usize;
            let count = group.index_count as usize;
            if count % 3 != 0 || mesh.raw20.len() % 20 != 0 {
                return None;
            }
            for &i in mesh.indices.get(first..first.checked_add(count)?)? {
                let start = (i as usize).checked_mul(20)?;
                let vertex = mesh.raw20.get(start..start.checked_add(20)?)?;
                let [x, y, z] = d2r_map::caster_bounds::raw20_position(vertex);
                let [wx, wy, wz, _] = transform([x, y, z, 1.], world);
                bounds.add([wx, wy, wz])?;
                pixels.add(project([x, y, z], &mvp, extent)?)?;
            }
            triangles += count / 3;
        }
    }
    let pixel_bounds = pixels.rect()?;
    let cursor_hit_w = ndc.and_then(|ray| crate::ground_item::pick::nearest(meshes, &mvp, ray));
    Some(Surface {
        world_bounds: [bounds.0, bounds.1],
        pixel_bounds,
        triangles,
        cursor_hit_w,
    })
}
