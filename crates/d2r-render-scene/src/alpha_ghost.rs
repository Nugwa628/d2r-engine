//! Alpha-tested roof sections use the window's ordinary surface inputs, with a
//! private material row for opacity and settling. The host owns the shared layer.
use super::*;
use std::collections::BTreeSet;

type Values = BTreeMap<usize, (f32, f32, u32)>;
pub(super) type Groups = (Vec<Arc<wgpu::BindGroup>>, u32);

// Resource constructors report validation errors through the device, even
// when the surrounding binder returns Ok. Resolve them before publishing a slot.
pub(super) fn checked<T>(device: &wgpu::Device, build: impl FnOnce() -> Result<T>) -> Result<T> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = build();
    if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
        return Err(bad(format!("AlphaThreshold roof validation: {e}")));
    }
    result
}

pub(super) fn cache_group(group: usize, dynamic: bool, private: bool) -> bool {
    group == 1 && dynamic && !private
}

// The physical row follows successful binds, independently of mesh sort order.
pub(super) fn bind_slot<T>(slots: &mut BTreeMap<usize, T>, mesh: usize, bind: impl FnOnce(u64) -> Result<T>) -> Result<()> {
    need(!slots.contains_key(&mesh), "duplicate roof mesh")?;
    let slot = bind((slots.len() * 1536) as u64)?;
    slots.insert(mesh, slot);
    Ok(())
}

pub(super) struct Programs {
    pub weighted: at::ColourPair,
    pub dither: Option<PreparedGraphics>,
}

fn pixel(path: &str, defines: &[(&str, &str)]) -> Result<d2r_shader_iridia::SourceShader> {
    let game = d2r_assets::gamefiles::active().ok_or_else(|| bad("GameFiles inactive"))?;
    let raw = game.read(path).map_err(|e| bad(e.0))?;
    let key = d2r_assets::shader_container::ShaderResource::parse(&raw)
        .and_then(|r| r.key(defines))
        .map_err(|e| bad(e.0))?;
    at::source(path, &raw, key, Stage::Fragment).map_err(bad)
}

pub(crate) fn prepare_dither(
    shadows: &d2r_shader_iridia::SourceShader,
    target: &TargetContract,
) -> std::result::Result<(PreparedGraphics, d2r_shader_iridia::resource_contract::CallerContract), String> {
    let ps = pixel("data/hd/shaders/ps_ghost_depth_dither_p.bin", &[("ALPHA_THRESHOLD", "1")]).map_err(|e| e.to_string())?;
    let contract = at::contract(&ps, 1)?;
    let pair = d2r_shader_iridia::prepare_controlled_graphics(
        "map-alpha-threshold-ghost-dither-v1",
        shadows,
        &ps,
        &at::contract(shadows, 0)?,
        &contract,
        &at::triangle_list(),
        target,
        None,
    )
    .map_err(|e| e.to_string())?;
    pair.validate_artifact().map_err(|e| e.to_string())?;
    Ok((pair, contract))
}

impl Programs {
    pub fn prepare(
        shadows: &d2r_shader_iridia::SourceShader,
        models: &d2r_shader_iridia::SourceShader,
        target: &TargetContract,
        opaque: &at::ColourPair,
    ) -> Result<Self> {
        let ps = pixel(at::COLOUR_PS_BIN, &[("ALPHA_THRESHOLD", "1"), ("ALPHA_BLEND", "1")])?;
        // Match the effective opaque projection, including any receiver fallback.
        let variant = at::ColourVariant {
            decals: !opaque.null_images.contains(&30),
            shadows: shadow_receiver_pair(&opaque.null_images),
        };
        let weighted = at::prepare_colour_variant(models, &ps, target, variant).map_err(bad)?;
        need(
            weighted.null_images == opaque.null_images,
            "roof colour projection differs from opaque",
        )?;
        weighted.pair.validate_artifact().map_err(bad)?;
        let prepare_dither = || -> Result<PreparedGraphics> {
            let ps = pixel("data/hd/shaders/ps_ghost_depth_dither_p.bin", &[("ALPHA_THRESHOLD", "1")])?;
            let pair = d2r_shader_iridia::prepare_controlled_graphics(
                "map-alpha-threshold-ghost-dither-v1",
                shadows,
                &ps,
                &at::contract(shadows, 0).map_err(bad)?,
                &at::contract(&ps, 1).map_err(bad)?,
                &at::triangle_list(),
                target,
                None,
            )
            .map_err(bad)?;
            pair.validate_artifact().map_err(bad)?;
            Ok(pair)
        };
        let dither = prepare_dither()
            .map_err(|e| eprintln!("AlphaThreshold roof dither withheld: {e}"))
            .ok();
        Ok(Self { weighted, dither })
    }
}

pub(super) struct Pipes {
    depth: PassGpu,
    pub weighted: PassGpu,
    pub dither: Option<PassGpu>,
}
impl Pipes {
    pub fn new(owner: &ps::PreciseOwner, prepass: &PreparedGraphics, programs: &Programs, colour: &PassGpu) -> Result<Self> {
        // The camera prepass pair still performs the cutout. Only its targets
        // and depth state change, so the existing prepass groups are compatible.
        let depth = pass_gpu(owner, prepass, &[], PassKind::RoofLayer, "AlphaThreshold roof layer")?;
        let weighted = pass_gpu(
            owner,
            &programs.weighted.pair,
            &programs.weighted.null_images,
            PassKind::RoofWeighted,
            "AlphaThreshold roof weighted",
        )?;
        need(
            weighted.decals == colour.decals && weighted.shadows == colour.shadows,
            "roof receiver mismatch",
        )?;
        let dither = programs
            .dither
            .as_ref()
            .filter(|_| owner.device().features().contains(wgpu::Features::FLOAT32_BLENDABLE))
            .and_then(|pair| {
                checked(owner.device(), || pass_gpu(owner, pair, &[], PassKind::RoofDither, "AlphaThreshold roof dither"))
                    .map_err(|e| eprintln!("AlphaThreshold roof dither withheld: {e}"))
                    .ok()
            });
        Ok(Self { depth, weighted, dither })
    }
}

struct Row {
    pipelines: [wgpu::RenderPipeline; 3],
    offsets: Vec<Source>,
}
impl From<&PassGpu> for Row {
    fn from(pass: &PassGpu) -> Self {
        Self {
            pipelines: pass.pipelines.clone(),
            offsets: pass.dyn_g0.clone(),
        }
    }
}

pub(super) struct Slot {
    pub model: usize,
    pub offset: u64,
    pub settling: Groups,
    pub weighted: Groups,
    pub dither: Option<Groups>,
}

pub(super) struct WindowRows {
    depth: Row,
    weighted: Row,
    dither: Option<Row>,
    pub roots: wgpu::Buffer,
    pub banks: Option<wgpu::Buffer>,
    pub slots: BTreeMap<usize, Slot>,
    values: Values,
}

impl WindowRows {
    pub fn new(device: &wgpu::Device, pipes: &Pipes, count: usize, groups: usize) -> Self {
        let buffer = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                mapped_at_creation: false,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            })
        };
        Self {
            depth: Row::from(&pipes.depth),
            weighted: Row::from(&pipes.weighted),
            dither: pipes.dither.as_ref().map(Row::from),
            roots: buffer("AlphaThreshold roof materials", count * 1536),
            banks: pipes
                .dither
                .as_ref()
                .and_then(|_| {
                    checked(device, || Ok(buffer("AlphaThreshold roof dither frames", groups.max(1) * BANK_BYTES)))
                        .map_err(|e| eprintln!("AlphaThreshold roof dither frames withheld: {e}"))
                        .ok()
                }),
            slots: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }
}

fn select(values: &Values, known: impl Fn(usize) -> bool) -> Values {
    values
        .iter()
        .filter_map(|(&mesh, &(fade, settle, group))| {
            // Host has already applied the roof opacity cutoff and event mask.
            (known(mesh) && fade > 0. && fade <= 1. && (0.0..=1.0).contains(&settle) && (fade < 1. || settle < 1.))
                .then_some((mesh, (fade, settle, group)))
        })
        .collect()
}

fn material(mut composed: Vec<u8>, fade: f32, settle: f32) -> Vec<u8> {
    crate::map_standard::ghost_root16(&mut composed, fade, settle);
    composed
}

impl AlphaThresholdWindow {
    /// Replace the previous frame, including an empty clear on loss of readiness.
    pub fn set_ghost(&mut self, values: &BTreeMap<usize, (f32, f32, u32)>) -> bool {
        let Some(g) = self.ghost.as_mut() else { return false };
        let next = select(values, |m| g.slots.contains_key(&m));
        if next == g.values {
            return false;
        }
        g.values = next;
        true
    }

    /// Compose after placement masks even when the numeric fade did not change.
    pub fn write_ghost(&self, queue: &wgpu::Queue, standard: &StandardWindow) {
        let Some(g) = &self.ghost else { return };
        for (mesh, &(fade, settle, _)) in &g.values {
            let slot = &g.slots[mesh];
            let row = material(standard.ghost_root16_row(slot.model), fade, settle);
            queue.write_buffer(&g.roots, slot.offset, &row);
        }
    }

    pub fn has_ghost(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 < 1.))
    }

    pub fn ghost_groups(&self) -> BTreeSet<u32> {
        self.ghost
            .iter()
            .flat_map(|g| g.values.values())
            .filter(|v| v.0 < 1.)
            .map(|v| v.2)
            .collect()
    }

    pub(super) fn settling(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.values.values().any(|v| v.0 == 1.))
    }

    pub(super) fn colour_groups<'a>(&'a self, d: &'a DrawGpu) -> (&'a [Arc<wgpu::BindGroup>], u32) {
        if let Some(g) = &self.ghost {
            if g.values.get(&d.mesh).is_some_and(|v| v.0 == 1.) {
                let (groups, id) = &g.slots[&d.mesh].settling;
                return (groups, *id);
            }
        }
        (&d.colour, d.colour_g1_id)
    }

    /// For each sort group, the host records all families' layer draws before colour.
    pub fn record_ghost(&self, pass: &mut wgpu::RenderPass<'_>, group: u32, layer: bool) -> usize {
        let Some(g) = &self.ghost else { return 0 };
        let row = if layer { &g.depth } else { &g.weighted };
        self.record_with(
            pass,
            &row.pipelines,
            &row.offsets,
            None,
            |d| {
                let &(fade, _, sort) = g.values.get(&d.mesh)?;
                if fade >= 1. || sort != group {
                    return None;
                }
                if layer {
                    Some((&d.prepass, d.prepass_g1_id))
                } else {
                    let (groups, id) = &g.slots[&d.mesh].weighted;
                    Some((groups.as_slice(), *id))
                }
            },
            |_| true,
        )
    }

    pub fn stage_ghost_dither(&self, standard: &StandardWindow, camera_row: &[u8], range_row: [f32; 4]) -> bool {
        self.has_ghost()
            && self
                .ghost
                .as_ref()
                .and_then(|g| g.banks.as_ref())
                .is_some_and(|b| standard.write_dither_banks(b, camera_row, range_row))
    }

    /// Only call after successful staging for this frame.
    pub fn record_ghost_dither(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let Some(g) = &self.ghost else { return 0 };
        let Some(row) = &g.dither else { return 0 };
        self.record_with(
            pass,
            &row.pipelines,
            &row.offsets,
            None,
            |d| {
                if g.values.get(&d.mesh)?.0 >= 1. {
                    return None;
                }
                let (groups, id) = g.slots[&d.mesh].dither.as_ref()?;
                Some((groups.as_slice(), *id))
            },
            |_| true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_roof_binding_preserves_offsets_and_ordinary_cache() {
        let mut slots = BTreeMap::new();
        bind_slot(&mut slots, 17, Ok).unwrap();
        assert!(bind_slot(&mut slots, 8, |_| Err(bad("missing view"))).is_err());
        bind_slot(&mut slots, 2, Ok).unwrap();
        assert!(bind_slot(&mut slots, 17, Ok).is_err());
        assert_eq!(slots, BTreeMap::from([(17, 0u64), (2, 1536)]));
        for dynamic in [false, true] {
            assert_eq!(cache_group(1, dynamic, false), dynamic);
            assert!(!cache_group(1, dynamic, true));
            assert!(!cache_group(0, dynamic, false));
        }
    }

    #[test]
    fn roof_slots_use_only_bound_fractional_and_settling_requests() {
        let v = BTreeMap::from([
            (9, (0.2, 1., 7)),
            (4, (0.4, 1., 7)),
            (2, (1., 0.4, 3)),
            (3, (1., 1., 0)),
            (11, (0., 1., 4)),
            (12, (f32::NAN, 1., 4)),
            (13, (0.2, f32::NAN, 4)),
        ]);
        assert_eq!(select(&v, |m| m != 4), BTreeMap::from([(2, (1., 0.4, 3)), (9, (0.2, 1., 7))]));
        assert!(select(&Values::new(), |_| true).is_empty());
    }

    #[test]
    fn private_roof_material_preserves_every_other_word() {
        let seed: Vec<_> = (0..1536).map(|i| (i % 251) as u8).collect();
        for (f, s) in [(0.375_f32, 1_f32), (1., 0.25)] {
            let mut expected = seed.clone();
            expected[312..316].copy_from_slice(&f.to_le_bytes());
            expected[344..348].copy_from_slice(&s.to_le_bytes());
            assert_eq!(material(seed.clone(), f, s), expected);
        }
    }

    #[test]
    fn installed_roof_layouts_keep_threshold_and_receiver_sources() {
        d2r_assets::gamefiles::require();
        let p = AlphaThresholdPrograms::prepare("vulkan").unwrap();
        let ghost = p.ghost.as_ref().expect("roof programs");
        assert_eq!(ghost.weighted.null_images, p.colour.null_images);
        for (pair, nulls) in [
            (&ghost.weighted.pair, ghost.weighted.null_images.as_slice()),
            (ghost.dither.as_ref().expect("roof dither"), &[][..]),
        ] {
            let vs = ps::StagePayload::from_shader_payload(pair.vertex.payload()).unwrap();
            let fs = ps::StagePayload::from_shader_payload(pair.fragment.payload()).unwrap();
            raw20_attributes(&vs).unwrap();
            let sources: Vec<_> = vs
                .bindings()
                .iter()
                .chain(fs.bindings())
                .map(|b| binding_source(b.group, b.binding, &b.kind, nulls).unwrap())
                .collect();
            for src in [
                Source::BankRoot(18),
                Source::Root16,
                Source::Image(10),
                Source::FrameRoot(17),
                Source::FrameRoot(24),
            ] {
                assert!(sources.contains(&src), "{src:?}");
            }
            for src in sources {
                if let Source::Image(t) = src {
                    assert!(crate::map_standard::PS_IMAGES.contains(&t));
                }
            }
        }
    }
}
