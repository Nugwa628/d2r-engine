//! paladin liquid: the original `Diablo_Liquid.pkma` receiver of the cast path (monster death sprays,
//! hit reactions, blood missiles). The prepared pack has no liquid receiver, so with this receiver on the pack
//! omits every liquid renderer and this module draws them from the live cast instance instead: the original
//! `vs_popcorn_liquid_v` / `ps_popcorn_liquid_billboard_p` pair, the renderer's own textures and material words
//! (`liquid_billboard`, generalized from the Duriel adapter), quads expanded on the CPU by the native billboarder
//! (modes 0, 2, 3 and 5), drawn in the scene's weighted accumulation pass before the original resolve with the scene's
//! shared lit particle inputs. A renderer outside the ported request (features, other modes, transparency types)
//! is refused (UNRESOLVED, counted, one console line per program), never replaced.
//! `D2R_LIQUID=0` off: the former pack (clip and Corpse Explosion liquid omitted, the rest packed as Uber).
use super::{M4, bad};
use super::liquid_billboard::{
    Dissolve, LightAbi, LiquidBillboardParticle, LiquidDraw, LiquidFrameBindings, LiquidPacket, LiquidPipeline, LiquidSources,
    LiquidTextureCache, MAX_QUADS, MapLit, Plane5Liquid,
};
use super::liquid_billboard::ribbon::{NodeFields, RibbonNode, chains};
use crate::{Result, need};
use d2r_particles::pvm::{EffectInstance, EffectProgram, capture};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[path = "liquid_billboard/vine_trace.rs"]
mod vine_trace;
use vine_trace::{Stage, Trace};

pub const ENV: &str = "D2R_LIQUID";
pub const FEATURE_SET: &str = "vfx/materials/Diablo_Liquid.pkma";

/// The receiver switch (read once). Default on.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(ENV).map_or(true, |v| !matches!(v.trim(), "0" | "off")))
}

/// The stored Transparency Quality (3..5) of the process settings, read once: a source's DrawResolution class
/// draws at full resolution when it maps to level 0 there (every class at Ultra, the default).
pub fn transparency_quality() -> u8 {
    static Q: OnceLock<u8> = OnceLock::new();
    *Q.get_or_init(|| d2r_quality::QualitySettings::from_process_env().transparency_quality)
}

/// `D2R_LIQUID_RIBBON=0` leaves the liquid ribbons undrawn (the former state: the pack omits
/// them, `packaging::omit_liquid_ribbon_on`). Default on. The receiver draws the ribbons only while the pack omits
/// them, so one switch never draws a ribbon twice.
pub const RIBBON_ENV: &str = "D2R_LIQUID_RIBBON";

/// `D2R_LIQUID_RIBBON_LOG=1` prints one diagnostic line per drawn ribbon renderer and frame
/// (chains, nodes, quads and the NDC bounds of the nodes). Off by default.
pub fn ribbon_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_LIQUID_RIBBON_LOG").is_ok_and(|v| v == "1"))
}

/// vfx-ribbons DIAGNOSTIC ONLY (never a render default): `D2R_LIQUID_RIBBON_DIAG` = comma list of `nomask`
/// (White.texture as the ribbon LiquidMask), `noremap` (the ribbon request without ALPHA_REMAP), `thr0` (node alpha
/// threshold 0) and `nodepth` (ribbon depth test ALWAYS), to find which input leaves a drawn ribbon without pixels.
pub fn ribbon_diag(flag: &str) -> bool {
    static ON: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var("D2R_LIQUID_RIBBON_DIAG").map(|v| v.split(',').map(|s| s.trim().to_owned()).collect()).unwrap_or_default())
        .iter()
        .any(|f| f == flag)
}

/// The liquid ribbon receiver switch (read once) under the pack's ribbon omission.
pub fn ribbon_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::prepared::packaging::omit_liquid_ribbon_on()
            && std::env::var(RIBBON_ENV).map_or(true, |v| !matches!(v.trim(), "0" | "off"))
    })
}

/// Cast entry cache-key token: the pack omits every liquid renderer while the receiver is on.
pub fn pack_params() -> &'static str {
    if on() { " liquid-receiver2" } else { "" }
}

/// True while a liquid layer of this program (receiver on) holds a live particle. The layer
/// list is cached per program key.
pub fn live(key: &str, inst: &EffectInstance) -> bool {
    static LAYERS: OnceLock<std::sync::Mutex<BTreeMap<String, Arc<Vec<usize>>>>> = OnceLock::new();
    if !on() {
        return false;
    }
    let layers = {
        let mut m = LAYERS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        m.entry(key.to_owned())
            .or_insert_with(|| {
                let mut l: Vec<usize> = liquid_renderers(&inst.program).into_iter().map(|(l, _)| l).collect();
                l.dedup();
                Arc::new(l)
            })
            .clone()
    };
    layers.iter().any(|&l| inst.pools.get(l).is_some_and(|p| p.particles.iter().any(|x| !x.is_dead())))
}

/// The 15 renderer inputs (17 with the UV_DISTORTION request) the receiver reads per live particle: (semantic, field name, native type). Semantic 2
/// enables a particle; 0, 1, 4 position, size, Axis0 (screen quads use Rotation 6 instead); the rest the eleven liquid streams.
const COLUMNS: [(u32, &str, u32); 17] = [
    (2, "", 1), (0, "", 33), (1, "", 31), (4, "", 33),
    (105, "Liquid.Roughness", 31), (102, "Liquid.NormalIntensity", 31),
    (101, "Liquid.SpeckleIntensity", 31), (106, "Liquid.CubemapIntensity", 31),
    (103, "Liquid.AlphaThreshold", 31), (104, "Liquid.LiquidHardness", 31),
    (108, "Liquid.EdgeControl", 31), (107, "Liquid.EdgeHardness", 31),
    (100, "Liquid.LiquidBaseUVScaleAndOffset", 34), (110, "Liquid.EdgeColor", 33),
    (109, "Liquid.CenterColor", 33),
    // liquid: the UV_DISTORTION request's two fields (bound only for a UV renderer; else constant zero).
    (114, "UVDistortion.MaskDistortUVScaleAndOffset", 34), (113, "UVDistortion.MaskDistortIntensity", 31),
];
const UV_COLUMNS: usize = 2;
/// Mode 5 (plane aligned): Axis1, Rotation and Size2D (semantics 5, 6, 7).
const PLANE5_AXIS1: (u32, &str, u32) = (5, "", 33);
const ROTATION: (u32, &str, u32) = (6, "", 31);
const PLANE5_SIZE2D: (u32, &str, u32) = (7, "", 32);

/// The ribbon inputs in place of the billboard ones (enabled 2, position 0, half width 1, axis 8),
/// and the ribbon request fields: (semantic, field name, native type, request) with request 0 = always, 1 = axis
/// (modes 1 and 2), 2 = UV_DISTORTION, 3 = ALPHA_REMAP, 4 = LIQUID_COLOR_MAP, 5 = CustomTextureU (optional). Named
/// fields are matched by name (their semantics are the renderer's input ordinals); the type is checked by the reader
/// width only.
const RIBBON_COLUMNS: [(u32, &str, u32, u8); 7] = [
    (8, "", 33, 1),
    (115, "AlphaRemap.AlphaCursor", 32, 3),
    (116, "AlphaRemap.DissolveUVScaleAndOffset", 34, 3),
    (117, "LiquidColorMap.ColorMapUVScaleAndOffset", 34, 4),
    (0, "CustomTextureU.TextureU", 31, 5),
    (0, "", 0, 0),
    (0, "", 0, 0),
];

#[derive(Clone, Copy, Debug)]
enum Input {
    Slot(usize),
    Constant([u32; 4]),
}

/// The bound VM inputs of one liquid renderer.
#[derive(Clone, Debug)]
pub struct Renderer {
    pub layer: usize,
    pub renderer: usize,
    inputs: [Input; COLUMNS.len()],
    /// Mode 5: Axis1, Rotation, Size2D and EnableSize2D.
    plane5: Option<([Input; 3], bool)>,
    /// The two live VM slots of the audited UV + dissolve planes, in cursor, UV order.
    dissolve_slots: Option<[usize; 2]>,
    /// The ribbon inputs of `RIBBON_COLUMNS` (None: not bound / not requested).
    ribbon: Option<[Option<Input>; RIBBON_COLUMNS.len()]>,
}

/// (layer, renderer) of every `Diablo_Liquid.pkma` renderer of `program`.
pub fn liquid_renderers(program: &EffectProgram) -> Vec<(usize, usize)> {
    let model = program.model();
    let mut out = Vec::new();
    for (li, lp) in program.layers.iter().enumerate() {
        let Some(cache) = model.objects.iter().find(|o| o.uid_string() == lp.source_uid) else { continue };
        for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
            let family = model.object(rid).map(|r| r.string("FeatureSetPath"));
            if family == Some(FEATURE_SET) || (family == Some(super::liquid_billboard::RIBBON_FAMILY) && ribbon_on()) {
                out.push((li, ri));
            }
        }
    }
    out
}

impl Renderer {
    pub(super) fn bind_source(plans: &[capture::LayerPlan], s: &LiquidSources) -> Result<Self> {
        let (layer, renderer) = s.at;
        let screen = s.mode == 0 && s.ribbon.is_none();
        if screen {
            need(s.uv && s.registers == [10, 11, 12, 13, 16], "expected screen distortion liquid material")?;
        }
        let mut bound = Self::bind_columns(
            plans,
            layer,
            renderer,
            s.uv,
            (s.mode == 5).then_some(s.size2d),
            s.ribbon.as_ref(),
            screen,
        )?;
        if s.dissolve_plane() {
            need(s.mode == 5 && s.uv, "liquid dissolve requires a UV plane")?;
            let slot = |semantic: u32, name: &str, ty: u32| {
                plans[layer]
                    .inputs
                    .iter()
                    .find(|p| p.renderer == renderer && p.semantic == semantic && p.name == name && p.native_type == ty)
                    .and_then(|p| p.slot)
                    .map(usize::from)
                    .ok_or_else(|| {
                        bad(format!(
                            "unbound liquid dissolve input {layer}/{renderer} {semantic} {name} (type {ty})"
                        ))
                    })
            };
            bound.dissolve_slots = Some([
                slot(115, "AlphaRemap.AlphaCursor", 32)?,
                slot(116, "AlphaRemap.DissolveUVScaleAndOffset", 34)?,
            ]);
        }
        Ok(bound)
    }

    /// `plane5` = Some(EnableSize2D) for a mode 5 renderer.
    pub fn bind(plans: &[capture::LayerPlan], layer: usize, renderer: usize, uv: bool, plane5: Option<bool>) -> Result<Self> {
        Self::bind_with_ribbon(plans, layer, renderer, uv, plane5, None)
    }

    /// [`Self::bind`] for a liquid billboard (`ribbon` None) or a liquid ribbon of `ribbon`'s request.
    /// A ribbon reads its half width as semantic 1 (the billboard Size column) and its axis as semantic 8 in place of
    /// Axis0; a CustomTextureU field is matched by name (its semantic follows the renderer's input ordinals).
    /// `plane5` = Some(EnableSize2D) for a mode 5 billboard (never a ribbon: ribbon modes are 0, 1 and 2).
    pub fn bind_with_ribbon(plans: &[capture::LayerPlan], layer: usize, renderer: usize, uv: bool, plane5: Option<bool>, ribbon: Option<&super::liquid_billboard::ribbon::RibbonRequest>) -> Result<Self> {
        Self::bind_columns(plans, layer, renderer, uv, plane5, ribbon, false)
    }

    fn bind_columns(plans: &[capture::LayerPlan], layer: usize, renderer: usize, uv: bool, plane5: Option<bool>, ribbon: Option<&super::liquid_billboard::ribbon::RibbonRequest>, screen: bool) -> Result<Self> {
        let plan = plans.get(layer).ok_or_else(|| bad(format!("liquid layer {layer} plan")))?;
        let find = |semantic: u32, name: &str, ty: u32, by_name: bool| {
            plan.inputs
                .iter()
                .find(|p| p.renderer == renderer && p.name == name && (by_name || (p.semantic == semantic && p.native_type == ty)))
                .and_then(|p| p.slot.map(|s| Input::Slot(usize::from(s))).or(p.constant.map(Input::Constant)))
        };
        let mut inputs = [Input::Constant([0; 4]); COLUMNS.len()];
        let mut columns = COLUMNS;
        if screen {
            columns[3] = ROTATION;
        }
        for (i, (binding, (semantic, name, ty))) in inputs.iter_mut().zip(columns).take(COLUMNS.len() - if uv { 0 } else { UV_COLUMNS }).enumerate() {
            // The ribbon has no Axis0 (column 3): its axis is the ribbon column of semantic 8.
            if ribbon.is_some() && i == 3 {
                continue;
            }
            *binding = find(semantic, name, ty, false).ok_or_else(|| bad(format!("unbound liquid renderer input {layer}/{renderer} {semantic} {name} (type {ty})")))?;
        }
        let required = |(semantic, name, ty): (u32, &str, u32)| {
            find(semantic, name, ty, false).ok_or_else(|| bad(format!("unbound liquid renderer input {layer}/{renderer} {semantic} {name} (type {ty})")))
        };
        // Mode 5: an unbound Rotation is the zero angle, as in the generic billboard path.
        let plane5 = match plane5 {
            Some(size2d) => Some(([
                required(PLANE5_AXIS1)?,
                find(ROTATION.0, ROTATION.1, ROTATION.2, false).unwrap_or(Input::Constant([0; 4])),
                if size2d { required(PLANE5_SIZE2D)? } else { Input::Constant([0; 4]) },
            ], size2d)),
            None => None,
        };
        let ribbon = match ribbon {
            None => None,
            Some(r) => {
                let mut out = [None; RIBBON_COLUMNS.len()];
                for (slot, (semantic, name, ty, request)) in out.iter_mut().zip(RIBBON_COLUMNS) {
                    let wanted = match request {
                        1 => r.mode != 0,
                        3 => r.alpha_remap,
                        4 => r.color_map,
                        5 => true,
                        _ => false,
                    };
                    if !wanted {
                        continue;
                    }
                    *slot = find(semantic, name, ty, request >= 2);
                    // Optional: CustomTextureU (the kernel default applies when unbound).
                    if slot.is_none() && request != 5 {
                        return Err(bad(format!("unbound liquid ribbon input {layer}/{renderer} {semantic} {name} (type {ty})")));
                    }
                }
                Some(out)
            }
        };
        Ok(Self {
            layer,
            renderer,
            inputs,
            plane5,
            dissolve_slots: None,
            ribbon,
        })
    }

    /// The enabled live points of this ribbon renderer's layer (selfId, parentSelfId and fields).
    pub fn nodes(&self, inst: &EffectInstance, request: &super::liquid_billboard::ribbon::RibbonRequest, out: &mut Vec<RibbonNode>) -> Result<()> {
        out.clear();
        let columns = self.ribbon.as_ref().ok_or_else(|| bad("liquid ribbon inputs not bound"))?;
        let pool = inst.pools.get(self.layer).ok_or_else(|| bad("liquid layer pool"))?;
        let mut rows = Vec::with_capacity(1);
        for (p, particle) in pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()) {
            let ext = &pool.ext[p * pool.ext_count..(p + 1) * pool.ext_count];
            let read = |input: Input| -> Result<[u32; 4]> {
                Ok(match input {
                    Input::Slot(s) => ext.get(s).ok_or_else(|| bad("missing live liquid slot"))?.l,
                    Input::Constant(words) => words,
                })
            };
            self.row(ext, &mut rows)?;
            let Some(mut fields) = rows.pop() else { continue };
            let col = |i: usize| -> Result<Option<[f32; 4]>> { columns[i].map(|c| read(c).map(|w| w.map(f32::from_bits))).transpose() };
            if let Some(a) = col(0)? {
                fields.axis0 = [a[0], a[1], a[2]];
            }
            let cursor = col(1)?.unwrap_or_default();
            out.push(RibbonNode {
                self_id: particle.self_id,
                parent: particle.parent_self_id,
                fields,
                extra: NodeFields {
                    uv: request.uv,
                    alpha_remap: request.alpha_remap,
                    color_map: request.color_map,
                    alpha_cursor: [cursor[0], cursor[1]],
                    dissolve_uv: col(2)?.unwrap_or_default(),
                    color_map_uv: col(3)?.unwrap_or_default(),
                },
                texture_u: col(4)?.map(|u| u[0]),
            });
        }
        Ok(())
    }

    /// The enabled live particles of this renderer's layer, in pool order.
    pub fn rows(&self, inst: &EffectInstance, out: &mut Vec<LiquidBillboardParticle>) -> Result<()> {
        out.clear();
        let pool = inst.pools.get(self.layer).ok_or_else(|| bad("liquid layer pool"))?;
        for (p, _) in pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()) {
            let ext = &pool.ext[p * pool.ext_count..(p + 1) * pool.ext_count];
            self.row(ext, out)?;
        }
        Ok(())
    }

    /// The billboard fields of one live particle (`ext` = its slots), pushed when enabled.
    fn row(&self, ext: &[d2r_particles::pvm::vm::Rv], out: &mut Vec<LiquidBillboardParticle>) -> Result<()> {
        {
            let mut fields = [[0u32; 4]; COLUMNS.len()];
            for (field, input) in fields.iter_mut().zip(self.inputs) {
                *field = match input {
                    Input::Slot(s) => ext.get(s).ok_or_else(|| bad("missing live liquid slot"))?.l,
                    Input::Constant(words) => words,
                };
            }
            let [enabled, pos, size, axis, roughness, normal, speckle, cubemap, alpha, hardness, edge, edge_hardness, uv, edge_color, center_color, mask_uv, mask_intensity] = fields;
            if enabled[0] == 0 {
                return Ok(());
            }
            let xyz = |v: [u32; 4]| [v[0], v[1], v[2]].map(f32::from_bits);
            let scalar = |v: [u32; 4]| f32::from_bits(v[0]);
            let plane5 = match self.plane5 {
                Some((columns, size2d)) => {
                    let mut w = [[0u32; 4]; 3];
                    for (field, input) in w.iter_mut().zip(columns) {
                        *field = match input {
                            Input::Slot(s) => ext.get(s).ok_or_else(|| bad("missing live liquid slot"))?.l,
                            Input::Constant(words) => words,
                        };
                    }
                    let half = if size2d { [scalar(w[2]), f32::from_bits(w[2][1])] } else { [scalar(size); 2] };
                    let dissolve = match self.dissolve_slots {
                        Some([cursor, uv]) => {
                            let cursor = ext.get(cursor).ok_or_else(|| bad("missing liquid alpha cursor"))?.l;
                            let uv = ext.get(uv).ok_or_else(|| bad("missing liquid dissolve UV"))?.l;
                            Some(Dissolve {
                                cursor: [cursor[0], cursor[1]].map(f32::from_bits),
                                uv: uv.map(f32::from_bits),
                            })
                        }
                        None => None,
                    };
                    Some(Plane5Liquid {
                        axis1: xyz(w[0]),
                        rotation: scalar(w[1]),
                        half_extents: half,
                        dissolve,
                    })
                }
                None => None,
            };
            out.push(LiquidBillboardParticle {
                position: xyz(pos), size: scalar(size), axis0: xyz(axis), roughness: scalar(roughness),
                normal_intensity: scalar(normal), speckle_intensity: scalar(speckle), cubemap_intensity: scalar(cubemap),
                alpha_threshold: scalar(alpha), liquid_hardness: scalar(hardness), edge_control: scalar(edge),
                edge_hardness: scalar(edge_hardness), base_uv_scale_and_offset: uv.map(f32::from_bits),
                edge_color: xyz(edge_color), center_color: xyz(center_color),
                mask_distort: { let m = mask_uv.map(f32::from_bits); [m[0], m[1], m[2], m[3], scalar(mask_intensity)] },
                plane5,
            });
        }
        Ok(())
    }
}

/// The two screen-aligned liquid layers use scalar Size, Rotation and a
/// per-particle color-map transform. They have no Axis0 or ribbon chain.
pub struct ScreenColorRenderer {
    base: Renderer,
    rotation: Input,
    color_uv: Input,
}

impl ScreenColorRenderer {
    pub fn bind(plans: &[capture::LayerPlan], sources: &LiquidSources) -> Result<Self> {
        let (layer, renderer) = sources.at;
        need(sources.mode == 0 && sources.ribbon.is_none() && !sources.uv
            && sources.registers == [10, 11, 12, 13, 14], "screen color liquid material")?;
        let plan = plans.get(layer).ok_or_else(|| bad("screen color liquid layer"))?;
        let bind = |(semantic, name, ty): (u32, &str, u32)| {
            plan.inputs.iter()
                .find(|i| i.renderer == renderer && i.name == name && i.semantic == semantic && i.native_type == ty)
                .and_then(|i| i.slot.map(|s| Input::Slot(usize::from(s))).or(i.constant.map(Input::Constant)))
                .ok_or_else(|| bad(format!("unbound screen liquid input {layer}/{renderer} {semantic} {name}")))
        };
        let mut inputs = [Input::Constant([0; 4]); COLUMNS.len()];
        for (i, column) in COLUMNS.into_iter().take(COLUMNS.len() - UV_COLUMNS).enumerate() {
            if column.0 != 4 { inputs[i] = bind(column)?; }
        }
        Ok(Self {
            base: Renderer { layer, renderer, inputs, plane5: None, dissolve_slots: None, ribbon: None },
            rotation: bind(ROTATION)?,
            color_uv: bind((111, "LiquidColorMap.ColorMapUVScaleAndOffset", 34))?,
        })
    }

    pub fn rows(&self, inst: &EffectInstance, out: &mut Vec<super::liquid_billboard::ScreenColorRow>) -> Result<()> {
        out.clear();
        let pool = inst.pools.get(self.base.layer).ok_or_else(|| bad("screen liquid pool"))?;
        let mut enabled = Vec::with_capacity(1);
        for (i, _) in pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()) {
            let ext = &pool.ext[i * pool.ext_count..(i + 1) * pool.ext_count];
            self.base.row(ext, &mut enabled)?;
            let Some(fields) = enabled.pop() else { continue };
            let read = |input| -> Result<[f32; 4]> {
                let words = match input {
                    Input::Slot(slot) => ext.get(slot).ok_or_else(|| bad("missing screen liquid slot"))?.l,
                    Input::Constant(words) => words,
                };
                Ok(words.map(f32::from_bits))
            };
            out.push(super::liquid_billboard::ScreenColorRow {
                fields, rotation: read(self.rotation)?[0], color_uv: read(self.color_uv)?,
            });
        }
        Ok(())
    }
}

struct Loaded {
    cpu: Renderer,
    sources: LiquidSources,
    pipeline: LiquidPipeline,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Renderers drawn this frame, their draw commands and quads.
    pub renderers: usize,
    pub draws: usize,
    pub quads: usize,
    /// Live liquid renderers refused this frame (UNRESOLVED request or no lit scene inputs).
    pub refused: usize,
    /// Programs loaded so far and the time spent loading them.
    pub programs: usize,
    pub load_ms: f64,
}

// A refusal's detail is printed at load. Keep its source coordinates for live diagnostics.
type Renderers = Vec<std::result::Result<Arc<Loaded>, (usize, usize)>>;
/// cast-stability 1212: the ahead worker's keys in order (with the catalogue's direct program), computed on the worker.
pub type AheadKeys = Box<dyn FnOnce() -> Vec<(String, Option<Arc<EffectProgram>>)> + Send>;

/// cast-stability 1212: the liquid programs of the hero's class and of the shared effects (monster death sprays,
/// hit reactions, blood missiles) are loaded ahead on one worker thread, in the cast stream's order
/// (`classpre::order`), instead of on the frame of their first sight. Same load call, same renderers,
/// pipelines and textures; only the thread and the time change (AUTHORED host scheduling). The frame takes a
/// program the worker finished and never waits: a program seen before that goes to the worker next, and its liquid
/// is drawn from the frame it arrives.
/// Measured before: the first Corpse Explosion held one frame for 511 ms (cast-stability hold s0, 1080p, Necromancer:
/// the liquid shader pair compiled and the renderer textures read on the frame thread).
/// `D2R_LIQUID_AHEAD=0` restores the load on first sight only, on the frame.
pub const AHEAD_ENV: &str = "D2R_LIQUID_AHEAD";
pub fn ahead_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(AHEAD_ENV).map_or(true, |v| v.trim() != "0"))
}

/// hitch-prewarm 1212: `D2R_LIQUID_REST=1` adds the rest of the catalogue after the hero's class
/// and the shared effects (`D2R_LIQUID_REST=0`: those two groups only, as cast-stability 1212).
pub const REST_ENV: &str = "D2R_LIQUID_REST";
pub fn rest_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(REST_ENV).is_ok_and(|v| v.trim() == "1"))
}

/// What the ahead worker and the frame share: which programs are claimed (by either), the one being loaded on the
/// worker, and the worker's finished programs not taken by the frame yet.
#[derive(Default)]
struct AheadState {
    claimed: std::collections::BTreeSet<String>,
    busy: Option<String>,
    /// Shown already and not loaded: the worker takes these before its batch.
    want: std::collections::VecDeque<(String, Arc<EffectProgram>)>,
    done: BTreeMap<String, (Renderers, f64)>,
    /// Programs loaded ahead, with liquid renderers, and the worker's load time (ms).
    loaded: usize,
    with_liquid: usize,
    ms: f64,
}
#[derive(Default)]
struct Ahead {
    state: Mutex<AheadState>,
    cancel: std::sync::atomic::AtomicBool,
}

/// The receiver of one map scene: per program its liquid renderers (loaded ahead or on first sight), the shared
/// texture views, and this frame's prepared draws.
pub struct Receiver {
    extracted: PathBuf,
    repo: PathBuf,
    compare: wgpu::CompareFunction,
    programs: BTreeMap<String, Renderers>,
    textures: Arc<Mutex<LiquidTextureCache>>,
    frame: Vec<(Arc<Loaded>, LiquidFrameBindings, Vec<LiquidDraw>, Option<Trace>)>,
    rows: Vec<LiquidBillboardParticle>,
    nodes: Vec<RibbonNode>,
    pub stats: Stats,
    /// cast-stability 1212: the ahead worker's shared state and the program keys it loads (started on the first
    /// update, when the bound cast programs are installed).
    ahead: Arc<Ahead>,
    // The connected client can install another catalogue before the first update or
    // while a previous batch is running. One worker owns the single busy key at a time.
    ahead_keys: std::collections::VecDeque<AheadKeys>,
    ahead_job: Option<crate::host_jobs::Job<()>>,
    /// The worker's thread did not start: programs load on their first sight.
    no_worker: bool,
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.ahead.cancel.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Loads every liquid renderer of `program` (the former first-sight load of [`Receiver`]).
#[allow(clippy::too_many_arguments)]
fn load_renderers(device: &wgpu::Device, queue: &wgpu::Queue, extracted: &Path, repo: &Path, compare: wgpu::CompareFunction, textures: &Mutex<LiquidTextureCache>, key: &str, program: &EffectProgram, ahead: bool) -> Renderers {
    let found = liquid_renderers(program);
    let mut loaded = Vec::with_capacity(found.len());
    if found.is_empty() {
        return loaded;
    }
    let _h = d2r_assets::hitch::span(format!("liquid renderers {key}"));
    let plans = capture::plan(program).map_err(|e| format!("{e:?}"));
    let mut assets = d2r_assets::source::ExtractedFolder::new(extracted).map_err(|e| e.to_string());
    let how = if ahead { " (loaded ahead, cast-stability 1212)" } else { "" };
    for &(layer, renderer) in &found {
        let one = (|| -> std::result::Result<Arc<Loaded>, String> {
            let plans = plans.as_ref().map_err(Clone::clone)?;
            let assets = assets.as_mut().map_err(|e| e.clone())?;
            let sources = LiquidSources::load_renderer(assets, key, layer, renderer, LightAbi::Scene).map_err(|e| e.to_string())?;
            let cpu = Renderer::bind_source(plans, &sources).map_err(|e| e.to_string())?;
            // A source whose DrawResolution class draws on a reduced level at this Transparency Quality goes
            // to the transp levels, which the receiver does not feed: UNRESOLVED, refused.
            sources.full_resolution_material_at(transparency_quality(), 3).map_err(|e| format!("{e}: UNRESOLVED (receiver draws full resolution)"))?;
            let compare = if sources.ribbon.is_some() && ribbon_diag("nodepth") { wgpu::CompareFunction::Always } else { compare };
            let mut textures = textures.lock().unwrap_or_else(|e| e.into_inner());
            let pipeline = LiquidPipeline::new_shared(device, queue, repo, &sources, crate::scene_marks::scene_depth_format(device), compare, &mut textures)
                .map_err(|e| e.to_string())?;
            Ok(Arc::new(Loaded { cpu, sources, pipeline }))
        })();
        match &one {
            Ok(l) if l.sources.ribbon.is_some() => println!("906 liquid {key} renderer {layer}/{renderer}: original liquid ribbon receiver (vfx-ribbons) {:?}{how}", l.sources.ribbon),
            Ok(_) => println!("906 liquid {key} renderer {layer}/{renderer}: original liquid receiver{how}"),
            Err(e) => println!("906 liquid {key} renderer {layer}/{renderer} REFUSED{how}: {e}"),
        }
        loaded.push(one.map_err(|_| (layer, renderer)));
    }
    loaded
}

/// [`load_renderers`] whose panic or GPU error refuses this program alone.
#[allow(clippy::too_many_arguments)]
fn checked_renderers(device: &wgpu::Device, queue: &wgpu::Queue, extracted: &Path, repo: &Path, compare: wgpu::CompareFunction, textures: &Mutex<LiquidTextureCache>, key: &str, program: &EffectProgram, ahead: bool) -> Renderers {
    let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::OutOfMemory, wgpu::ErrorFilter::Internal].map(|f| device.push_error_scope(f));
    let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_renderers(device, queue, extracted, repo, compare, textures, key, program, ahead)));
    let mut errors: Vec<String> = scopes.into_iter().rev().filter_map(|s| crate::map_terrain::pollster_block(s.pop())).map(|e| e.to_string()).collect();
    match loaded {
        Ok(l) if errors.is_empty() => return l,
        Ok(_) => {}
        Err(_) => errors.push("the load panicked".into()),
    }
    println!("906 liquid {key} REFUSED: {}", errors.join("; "));
    liquid_renderers(program).into_iter().map(Err).collect()
}

/// cast-stability 1212: the ahead worker: every key in order that neither side claimed yet, through the program the
/// casts draw: the catalogue's direct program, else the bound cast program (never waiting for one), else the
/// installed file bound as `NativeEffect::load` binds it.
#[allow(clippy::too_many_arguments)]
fn ahead_worker(ahead: Arc<Ahead>, device: wgpu::Device, queue: wgpu::Queue, extracted: PathBuf, repo: PathBuf, compare: wgpu::CompareFunction, textures: Arc<Mutex<LiquidTextureCache>>, keys: Vec<(String, Option<Arc<EffectProgram>>)>) {
    use std::sync::atomic::Ordering;
    let t0 = std::time::Instant::now();
    println!("906 liquid ahead: worker over {} cast programs in this batch", keys.len());
    let mut keys = keys.into_iter();
    loop {
        let wanted = ahead.state.lock().unwrap_or_else(|e| e.into_inner()).want.pop_front();
        let Some((key, direct)) = wanted.map(|(k, p)| (k, Some(p))).or_else(|| keys.next()) else { break };
        if ahead.cancel.load(Ordering::Acquire) || crate::host_jobs::closing() {
            return;
        }
        if ahead.state.lock().unwrap_or_else(|e| e.into_inner()).claimed.contains(&key) {
            continue;
        }
        let program = match direct.or_else(|| super::cast::shared_effect(&key).map(|e| e.program.clone())) {
            Some(p) => p,
            None => match d2r_assets::gamefiles::read_under(&extracted, &key).map_err(|e| e.to_string()).and_then(|b| EffectProgram::bind(&b).map_err(|e| format!("{e:?}"))) {
                Ok(p) => Arc::new(p),
                Err(_) => continue, // the first-sight load reports it
            },
        };
        if liquid_renderers(&program).is_empty() {
            continue;
        }
        {
            let mut st = ahead.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.claimed.insert(key.clone()) {
                continue;
            }
            st.busy = Some(key.clone());
        }
        let t = std::time::Instant::now();
        let loaded = checked_renderers(&device, &queue, &extracted, &repo, compare, &textures, &key, &program, true);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let mut st = ahead.state.lock().unwrap_or_else(|e| e.into_inner());
        st.busy = None;
        st.loaded += 1;
        st.with_liquid += usize::from(!loaded.is_empty());
        st.ms += ms;
        st.done.insert(key, (loaded, ms));
    }
    let st = ahead.state.lock().unwrap_or_else(|e| e.into_inner());
    println!("906 liquid ahead (cast-stability 1212, {AHEAD_ENV}=0 off): {} liquid programs loaded on the worker in total, {:.0} ms of load in total, batch done {:.1} s after its start", st.with_liquid, st.ms, t0.elapsed().as_secs_f64());
}

impl Receiver {
    pub fn new(repo: &Path, compare: wgpu::CompareFunction) -> Self {
        Self {
            extracted: repo.join(".local/extracted"),
            repo: repo.to_path_buf(),
            compare,
            programs: BTreeMap::new(),
            textures: Default::default(),
            frame: Vec::new(),
            rows: Vec::new(),
            nodes: Vec::new(),
            stats: Stats::default(),
            ahead: Default::default(),
            ahead_keys: Default::default(),
            ahead_job: None,
            no_worker: false,
        }
    }

    /// cast-stability 1212: the program keys the ahead worker loads, in order (the hero's class, then the shared
    /// effects, then any additional programs), with the catalogue's direct program when it has one.
    /// The next idle update starts the oldest queued batch.
    pub fn ahead(&mut self, keys: AheadKeys) {
        if ahead_on() && on() {
            self.ahead_keys.push_back(keys);
        }
    }

    fn start_ahead(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.no_worker || self.ahead_job.as_ref().is_some_and(|job| !job.is_finished()) {
            return;
        }
        let keys = match self.ahead_keys.pop_front() {
            Some(keys) => keys,
            None if !self.ahead.state.lock().unwrap_or_else(|e| e.into_inner()).want.is_empty() => Box::new(Vec::new),
            None => return,
        };
        let (ahead, device, queue, extracted, repo, compare, textures) =
            (self.ahead.clone(), device.clone(), queue.clone(), self.extracted.clone(), self.repo.clone(), self.compare, self.textures.clone());
        match crate::host_jobs::Builder::new().name("liquid ahead".into()).spawn(move || ahead_worker(ahead, device, queue, extracted, repo, compare, textures, keys())) {
            Ok(job) => self.ahead_job = Some(job),
            Err(e) => {
                self.no_worker = !crate::host_jobs::closing();
                println!("906 liquid ahead: no worker ({e}); first-sight loads");
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.frame.is_empty()
    }

    /// The program's liquid renderers are in `programs` (`false`: the worker still loads them).
    fn load(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, key: &str, program: &Arc<EffectProgram>) -> bool {
        if self.programs.contains_key(key) {
            return true;
        }
        let t0 = std::time::Instant::now();
        let loaded = if liquid_renderers(program).is_empty() {
            Vec::new()
        } else if ahead_on() && !self.no_worker {
            let mut st = self.ahead.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some((loaded, _)) = st.done.remove(key) else {
                if !st.claimed.contains(key) && !st.want.iter().any(|(k, _)| k == key) {
                    st.want.push_back((key.to_owned(), program.clone()));
                }
                return false;
            };
            loaded
        } else {
            checked_renderers(device, queue, &self.extracted, &self.repo, self.compare, &self.textures, key, program, false)
        };
        self.stats.programs += 1;
        self.stats.load_ms += t0.elapsed().as_secs_f64() * 1e3;
        self.programs.insert(key.to_owned(), loaded);
        true
    }

    /// This frame's draws: for every shown cast instance (key, live instance, draw world), every liquid renderer
    /// with live particles. `lit` = the scene's shared lit particle inputs (None: nothing drawn, refusals counted).
    pub fn update<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        casts: impl Iterator<Item = (&'a str, &'a EffectInstance, M4)>,
        view: &M4,
        projection: &M4,
        lit: Option<&MapLit<'_>>,
        effective_aa: u32,
    ) -> Result<()> {
        self.frame.clear();
        let (programs, load_ms) = (self.stats.programs, self.stats.load_ms);
        self.stats = Stats { programs, load_ms, ..Default::default() };
        if !on() {
            return Ok(());
        }
        self.start_ahead(device, queue);
        let mut rows = std::mem::take(&mut self.rows);
        for (key, inst, world) in casts {
            if !self.load(device, queue, key, &inst.program) {
                continue;
            }
            let renderers = self.programs[key].clone();
            let serial = vine_trace::begin(key);
            for r in renderers {
                let r = match r {
                    Ok(r) => r,
                    Err(at) => {
                        if let Some(serial) = serial {
                            Trace { serial, rows: 0 }.log(at, Stage::Refused);
                        }
                        self.stats.refused += 1;
                        continue;
                    }
                };
                if let Some(request) = &r.sources.ribbon {
                    // One packet per chain (of at most MAX_QUADS nodes).
                    let mut nodes = std::mem::take(&mut self.nodes);
                    r.cpu.nodes(inst, request, &mut nodes)?;
                    if ribbon_diag("thr0") {
                        nodes.iter_mut().for_each(|n| n.fields.alpha_threshold = 0.);
                    }
                    let chains = chains(&nodes);
                    self.nodes = nodes;
                    if chains.is_empty() {
                        continue;
                    }
                    let Some(lit) = lit else {
                        self.stats.refused += 1;
                        continue;
                    };
                    let material = r.sources.full_resolution_material(effective_aa)?;
                    let bindings = r.pipeline.prepare_frame_map(device, lit, &material)?;
                    let mut draws = Vec::new();
                    let mut quads = 0;
                    for chain in &chains {
                        for packet in LiquidPacket::ribbon(chain, request, &world, view, projection, &material)? {
                            quads += packet.ribbon.len() / 4;
                            draws.push(r.pipeline.prepare_draw(device, &packet)?);
                        }
                    }
                    if ribbon_log() {
                        // Diagnostic only: the NDC bounds of the chain nodes (world, view, projection as the VS
                        // composes them; the two Z flips cancel).
                        let wvp = super::mat(&super::mat(&world, view), projection);
                        let (mut lo, mut hi, mut behind) = ([f32::MAX; 2], [f32::MIN; 2], 0usize);
                        for n in chains.iter().flat_map(|c| c.iter()) {
                            let p = n.fields.position;
                            let c: [f32; 4] = std::array::from_fn(|j| p[0] * wvp[j] + p[1] * wvp[4 + j] + p[2] * wvp[8 + j] + wvp[12 + j]);
                            if c[3] <= 0. {
                                behind += 1;
                                continue;
                            }
                            for k in 0..2 {
                                lo[k] = lo[k].min(c[k] / c[3]);
                                hi[k] = hi[k].max(c[k] / c[3]);
                            }
                        }
                        let all = || chains.iter().flat_map(|c| c.iter());
                        let w = all().map(|n| n.fields.size).fold(0f32, f32::max);
                        let range = |f: &dyn Fn(&RibbonNode) -> f32| all().map(f).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
                        let (at0, at1) = range(&|n| n.fields.alpha_threshold);
                        let (ac0, ac1) = range(&|n| n.extra.alpha_cursor[0]);
                        let (tu0, tu1) = range(&|n| n.texture_u.unwrap_or(f32::NAN));
                        let (uv0, uv1) = draws_uv(&chains, request, &world, view, projection, &material);
                        println!(
                            "906 liquid ribbon {key} L{}: {} chains, {} nodes, {quads} quads, {} draws; NDC x {:.3}..{:.3} y {:.3}..{:.3}, {behind} behind; max half width {w:.3}; alpha threshold {at0:.3}..{at1:.3}; alpha cursor x {ac0:.3}..{ac1:.3}; TextureU {tu0:.3}..{tu1:.3}; vertex uv {uv0:?}..{uv1:?}",
                            r.cpu.layer, chains.len(), all().count(), draws.len(), lo[0], hi[0], lo[1], hi[1]
                        );
                    }
                    self.stats.renderers += 1;
                    self.stats.draws += draws.len();
                    self.stats.quads += quads;
                    self.frame.push((r.clone(), bindings, draws, None));
                    continue;
                }
                r.cpu.rows(inst, &mut rows)?;
                let trace = serial.map(|serial| Trace { serial, rows: rows.len() });
                if rows.is_empty() {
                    if let Some(t) = trace {
                        t.log(r.sources.at, Stage::Empty);
                    }
                    continue;
                }
                let Some(lit) = lit else {
                    if let Some(t) = trace {
                        t.log(r.sources.at, Stage::MissingLight);
                    }
                    self.stats.refused += 1;
                    continue;
                };
                let material = r.sources.full_resolution_material_at(transparency_quality(), effective_aa)?;
                let bindings = r.pipeline.prepare_frame_map(device, lit, &material)?;
                let mut draws = Vec::new();
                for chunk in rows.chunks(MAX_QUADS) {
                    let packet = LiquidPacket::build(chunk, &world, view, projection, &material)?.ok_or_else(|| bad("empty populated liquid chunk"))?;
                    draws.push(r.pipeline.prepare_draw(device, &packet)?);
                }
                self.stats.renderers += 1;
                self.stats.draws += draws.len();
                self.stats.quads += rows.len();
                if let Some(t) = trace {
                    t.log(r.sources.at, Stage::Prepared(draws.len()));
                }
                self.frame.push((r.clone(), bindings, draws, trace));
            }
        }
        self.rows = rows;
        if !self.ahead.state.lock().unwrap_or_else(|e| e.into_inner()).want.is_empty() {
            self.start_ahead(device, queue); // a program first seen in this frame
        }
        need(self.frame.len() == self.stats.renderers, "liquid frame bookkeeping")?;
        Ok(())
    }

    /// Record this frame's draws into the open weighted accumulation pass. Returns the draw commands recorded.
    pub fn encode(&self, pass: &mut wgpu::RenderPass<'_>) -> usize {
        let mut n = 0;
        for (r, bindings, draws, trace) in &self.frame {
            let mut totals = vine_trace::Totals::default();
            for d in draws {
                let counts = r.pipeline.encode(pass, bindings, d);
                #[cfg(all(test, feature = "map-viewer"))]
                tests::ENCODED_DRAWS.with(|probe| {
                    if let Some(draws) = probe.borrow_mut().as_mut() {
                        draws.push((r.sources.at, counts.quads, counts.indices));
                    }
                });
                if trace.is_some() {
                    totals.add(counts);
                }
                n += 1;
            }
            if let Some(t) = trace {
                t.log(r.sources.at, Stage::Encoded(draws.len(), totals));
            }
        }
        n
    }
}

/// vfx-ribbons diagnostic: the min and max vertex UV of the ribbon packets of `chains`.
fn draws_uv(chains: &[Vec<RibbonNode>], request: &super::liquid_billboard::ribbon::RibbonRequest, world: &M4, view: &M4, projection: &M4, material: &super::liquid_billboard::LiquidMaterial) -> ([f32; 2], [f32; 2]) {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for c in chains {
        for p in LiquidPacket::ribbon(c, request, world, view, projection, material).unwrap_or_default() {
            for v in &p.ribbon {
                for k in 0..2 {
                    lo[k] = lo[k].min(v.uv[k]);
                    hi[k] = hi[k].max(v.uv[k]);
                }
            }
        }
    }
    (lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Observe the actual draw_indexed return values only on the fixture thread.
    #[cfg(feature = "map-viewer")]
    thread_local! {
        pub(super) static ENCODED_DRAWS: std::cell::RefCell<Option<Vec<((usize, usize), u32, u32)>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Count enabled VM particles independently of the receiver's row extraction.
    #[cfg(feature = "map-viewer")]
    fn enabled_quads(inst: &EffectInstance, plans: &[capture::LayerPlan], layer: usize) -> u32 {
        use crate::map_particles::live_skull::input_words;
        let input = plans[layer].inputs.iter()
            .find(|i| i.renderer == 0 && i.semantic == 2 && i.name.is_empty()).unwrap();
        assert_eq!(input.native_type, 1);
        let pool = &inst.pools[layer];
        let mut quads = 0u32;
        for (i, p) in pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()) {
            let ext = &pool.ext[i * pool.ext_count..(i + 1) * pool.ext_count];
            quads += u32::from(input_words(input, ext, p.source_identity).unwrap()[0] != 0);
        }
        quads
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "requires gpu_run, installed vine program, and the product shader translator"]
    fn installed_vine_liquid_submission() {
        use crate::map_particles::{diablo::CLASSIC_HZ, liquid_billboard::{VS_PATH, PS_PATH}};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};

        const KEY: &str = "data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles";
        let game = d2r_assets::gamefiles::require();
        assert!(on(), "liquid receiver disabled");
        assert!(!d2r_assets::gamefiles::mirror_enabled(), "requires direct installed CASC");
        let bytes = game.read(KEY).unwrap();
        assert!(game.holds_bytes(KEY, &bytes));
        assert!(!bytes.is_empty());
        let digest = d2r_assets::prepared::sha256_hex(&bytes);
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = capture::plan(&program).unwrap();
        assert_eq!(liquid_renderers(&program), [(8, 0), (9, 0), (13, 0)]);
        let mut inst = EffectInstance::new(
            program,
            InstanceConfig {
                seed: SeedPolicy::Native { root_word: 3 },
                slot_rule: SlotRule::Native,
                native_axes: true,
                allow_reference_stubs: true,
                missile_frames: Some((51., CLASSIC_HZ)),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!inst.cfg.no_scene_hit);
        for _ in 0..16 {
            inst.tick_frame(1. / 60.).unwrap();
        }
        assert_eq!(inst.alive(13), 0);
        let expected = [8usize, 9].map(|layer| {
            let quads = enabled_quads(&inst, &plans, layer);
            assert!((1..=MAX_QUADS).contains(&(quads as usize)), "L{layer} enabled={quads}");
            ((layer, 0usize), quads, 6 * quads)
        });
        submit_liquid(KEY, &inst, &expected, "PODSUBMIT", &digest, 16, |receiver| {
            for ((loaded, _, _, _), mask) in receiver.frame.iter().zip([
                "mask/T_FX_FlatBottomGradient.texture", "fluid/T_FX_BloodDroplet_03_Mono.texture",
            ]) {
                let s = &loaded.sources;
                assert_eq!(s.mode, 5);
                assert!(s.uv && !s.size2d && s.dissolve_plane());
                assert_eq!(s.registers, [10, 11, 12, 13, 16, 18]);
                assert_eq!(s.textures[1].0, format!("data/hd/vfx/textures/{mask}"));
                let material = s.full_resolution_material_at(transparency_quality(), 3).unwrap();
                assert_eq!((material.words()[24], material.words()[26]), (1, 0));
                assert_eq!(s.shaders.each_ref().map(|id| id.path.as_str()), [VS_PATH, PS_PATH]);
                assert_eq!(s.shaders.each_ref().map(|id| id.dxbc_sha256.as_str()), [
                    "2800ccefd5ddf98cb24a2becdfc2931f11b23437905334f4699b0fed992f412f",
                    "554917329a0cb9b2be24196f3a9916291977cf1c7f4bd0585ce6d7009ef6aa06",
                ]);
            }
        });
    }

    const MAGGOT_SPIT: &str =
        "data/hd/vfx/particles/missiles/sand_maggot_goo_spit/sand_maggot_goo_spit.particles";

    /// Follow the actual missile row and HD entity until the VM emits the first
    /// enabled droplet. Neither the VM pool nor the event queue is injected.
    #[cfg(feature = "map-viewer")]
    fn sand_maggot_frame() -> (EffectInstance, String, u32, u32) {
        use crate::map_particles::{cast, diablo::heading_quat};
        assert!(on(), "liquid receiver disabled");
        assert!(!d2r_assets::gamefiles::mirror_enabled(), "requires direct installed CASC");
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let missiles = cast::tsv_rows(&read(cast::MISSILES_TXT).unwrap());
        let row = missiles.iter().find(|r| r["Missile"] == "goospit5").unwrap();
        let map = cast::json_of(&read, cast::MISSILES_JSON).unwrap();
        let plan = cast::missile_unit_plan(&read, &map, row, 0, "goospit5", cast::Creation::Single, 0).unwrap();
        assert!(plan.program.eq_ignore_ascii_case(MAGGOT_SPIT));
        assert_eq!((plan.vel, plan.accel, plan.range_frames), (10, 0, 24.));
        let bytes = game.read(MAGGOT_SPIT).unwrap();
        assert!(game.holds_bytes(MAGGOT_SPIT, &bytes));
        let digest = d2r_assets::prepared::sha256_hex(&bytes);
        let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
        let plans = capture::plan(&program).unwrap();
        assert!(liquid_renderers(&program).contains(&(9, 0)));
        let cfg = cast::missile_instance_config(3, 0, plan.range_frames);
        let mut inst = cast::new_instance(program, cfg).unwrap();
        let speed = plan.speed_world_per_s;
        let range = plan.range_s();
        let hard_kill = cast::missile_hard_kill_end(MAGGOT_SPIT);
        let heading = heading_quat([0., 0., 1.]);
        let mut peak = 0;
        for tick in 1..=240 {
            let t = (tick - 1) as f32 / 60.;
            if t >= range && hard_kill {
                break;
            }
            inst.set_owner_velocity([0., 0., if t < range { speed } else { 0. }]);
            inst.set_owner_pose([0., 0., speed * t.min(range)], heading);
            inst.tick_frame(1. / 60.).unwrap();
            peak = peak.max(inst.alive(9));
            let n = enabled_quads(&inst, &plans, 9);
            if n > 0 {
                assert!(n as usize <= MAX_QUADS);
                println!("MAGGOTFRAME program={digest} seed=3 tick={tick} speed={speed} range={range} enabled={n}");
                return (inst, digest, tick, n);
            }
        }
        panic!("no enabled Sand Maggot spit L9/R0 droplet, peak live={peak}, hard_kill={hard_kill}");
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "reads the installed Sand Maggot missile row, entity and particle program"]
    fn installed_sand_maggot_spit_frame() {
        let _ = sand_maggot_frame();
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "requires gpu_run, D2R_LIQUID_RIBBON=0, installed game and product shader translator"]
    fn installed_sand_maggot_spit_submission() {
        use crate::map_particles::liquid_billboard::{VS_PATH, PS_PATH};
        assert!(!ribbon_on(), "set D2R_LIQUID_RIBBON=0 to isolate the L9 billboard");
        assert_eq!(transparency_quality(), 5);
        let (inst, digest, tick, n) = sand_maggot_frame();
        assert_eq!(liquid_renderers(&inst.program), [(9, 0)]);
        submit_liquid(MAGGOT_SPIT, &inst, &[((9, 0), n, n * 6)], "MAGGOTSUBMIT", &digest, tick, |receiver| {
            let s = &receiver.frame[0].0.sources;
            assert_eq!(s.mode, 0);
            assert!(s.uv && !s.size2d && s.ribbon.is_none());
            assert_eq!(s.registers, [10, 11, 12, 13, 16]);
            assert!(s.textures[1].0.ends_with("T_FX_BloodDroplet_Mono.texture"));
            assert!(s.textures[4].0.ends_with("T_FX_goopy_distortion_02.texture"));
            let material = s.full_resolution_material_at(transparency_quality(), 3).unwrap();
            assert_eq!((material.words()[24], material.words()[26]), (0, 1));
            assert_eq!(s.shaders.each_ref().map(|id| id.path.as_str()), [VS_PATH, PS_PATH]);
            println!("MAGGOTPAIR quality={} VS={} PS={}", transparency_quality(),
                s.shaders[0].dxbc_sha256, s.shaders[1].dxbc_sha256);
        });
    }

    /// One isolated weighted pass. Zero light inputs exercise binding and submission only.
    #[cfg(feature = "map-viewer")]
    fn submit_liquid(
        key: &str,
        inst: &EffectInstance,
        expected: &[((usize, usize), u32, u32)],
        marker: &str,
        digest: &str,
        tick: u32,
        check: impl FnOnce(&Receiver),
    ) {
        use crate::map_particles::{particle_gpu, ident, translate};
        use crate::world_device::{open_world_device, plain_vulkan_owner};
        use wgpu::{BufferUsages, TextureDimension, TextureFormat, TextureUsages, TextureViewDimension};
        let game = d2r_assets::gamefiles::require();
        let world = open_world_device("dx12", false, "liquid submission", &plain_vulkan_owner).unwrap();
        assert_eq!(world.info.backend, wgpu::Backend::Dx12);
        let (device, queue) = (&world.device, &world.queue);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let buffer = |size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let env = buffer(particle_gpu::LIT_ENV_BYTES, BufferUsages::UNIFORM);
        let lights = [
            crate::map_lights::TILED_T4_BYTES,
            crate::map_lights::TILED_T5_BYTES,
            particle_gpu::T8_ELEMENTS * 16,
        ]
        .map(|size| buffer(size, BufferUsages::STORAGE));
        let texture = |format, usage, dimension, layers| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format,
                usage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
        };
        let rgba = TextureFormat::Rgba16Float;
        let sampled = |dim, layers| texture(rgba, TextureUsages::TEXTURE_BINDING, dim, layers);
        let cube = sampled(TextureDimension::D2, 6).create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(TextureViewDimension::Cube),
            ..Default::default()
        });
        let brdf = sampled(TextureDimension::D2, 1).create_view(&Default::default());
        let volume = sampled(TextureDimension::D3, 1).create_view(&Default::default());
        let lit = MapLit {
            env: &env,
            lights: lights.each_ref(),
            environment: &cube,
            brdf: &brdf,
            zero_volume: &volume,
            camera_rows: [0; 208],
        };
        let mut receiver = Receiver::new(game.mirror(), wgpu::CompareFunction::LessEqual);
        receiver.extracted = game.mirror().to_path_buf();
        // The worker loads the program after its first sight; no frame waits for it.
        for frame in 0..1000 {
            receiver
                .update(
                    device,
                    queue,
                    std::iter::once((key, inst, ident())),
                    &translate([0., -1., -12.]),
                    &ident(),
                    Some(&lit),
                    3,
                )
                .unwrap();
            if receiver.stats.programs > 0 {
                assert!(frame > 0);
                break;
            }
            assert!(receiver.frame.is_empty());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(receiver.stats.refused, 0);
        let prepared: Vec<_> = receiver
            .frame
            .iter()
            .map(|(r, _, draws, _)| (r.sources.at, draws.len()))
            .collect();
        assert_eq!(prepared, expected.iter().map(|x| (x.0, 1)).collect::<Vec<_>>());
        assert_eq!((receiver.stats.programs, receiver.stats.renderers, receiver.stats.draws), (1, expected.len(), expected.len()));
        assert_eq!(receiver.stats.quads, expected.iter().map(|x| x.1 as usize).sum::<usize>());
        check(&receiver);

        let target = |format| {
            texture(format, TextureUsages::RENDER_ATTACHMENT, TextureDimension::D2, 1).create_view(&Default::default())
        };
        let (sum, reveal, depth) = (
            target(rgba),
            target(rgba),
            target(crate::scene_marks::scene_depth_format(&device)),
        );
        let colors = [(&sum, wgpu::Color::TRANSPARENT), (&reveal, wgpu::Color::WHITE)].map(|(view, clear)| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let encoded = {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("liquid submission"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: None,
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            ENCODED_DRAWS.with(|p| assert!(p.replace(Some(Vec::new())).is_none()));
            receiver.encode(&mut pass)
        };
        let observed = ENCODED_DRAWS.with(|p| p.take().unwrap());
        assert_eq!(encoded, expected.len());
        assert_eq!(observed, expected, "layer, quads and indices must match live VM inputs");
        let submission = queue.submit([encoder.finish()]).expect("GPU test submission failed");
        let receipt = format!("{submission:?}");
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(60)),
            })
            .unwrap();
        if let Some(error) = crate::block_on(scope.pop()) {
            panic!("{key} liquid submission {receipt}: {error}");
        }
        println!(
            "{marker} completed={receipt} program={digest} seed=3 tick={tick} prepared={prepared:?} indexed={observed:?} draws={encoded} quads={}",
            receiver.stats.quads
        );
    }

    /// The installed game files (`D2R_GAME_FILES`) as the receiver's asset source.
    struct Installed(&'static d2r_assets::gamefiles::GameFiles);
    impl d2r_assets::source::AssetSource for Installed {
        fn read(&mut self, original_path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
            Ok(d2r_assets::source::AssetBytes::new(original_path, self.0.read(original_path)?))
        }
    }

    /// Every installed particle program (lower-case storage path), sorted.
    fn particle_programs(game: &d2r_assets::gamefiles::GameFiles) -> Vec<String> {
        let mut out: Vec<String> = game.paths().filter(|p| p.starts_with("data/hd/vfx/particles/") && p.ends_with(".particles")).map(str::to_owned).collect();
        out.sort();
        out
    }

    /// The default receiver switch and its cast entry token.
    #[test]
    fn receiver_default_on_and_keyed() {
        if std::env::var_os(ENV).is_some() {
            return; // an explicit switch decides
        }
        assert!(on());
        assert_eq!(pack_params(), " liquid-receiver2");
    }

    /// Every installed liquid renderer through the receiver's CPU path (bind the 15 inputs, read the original
    /// material and request, translate the original pair for the scene light ABI). `D2R_LIQUID_WORDS=<out.json>`
    /// writes the Rust material words of each loaded renderer for the private original-writer comparison.
    #[test]
    #[ignore = "reads every installed particle program and translates the original liquid pair"]
    fn installed_cast_liquid_receivers() {
        let game = d2r_assets::gamefiles::require();
        let files = particle_programs(game);
        let mut assets = Installed(game);
        let (mut ok, mut refused, mut programs) = (Vec::new(), BTreeMap::<String, Vec<String>>::new(), 0);
        let mut words = Vec::new();
        for f in &files {
            let bytes = game.read(f).unwrap();
            if !bytes.windows(13).any(|w| w == b"Diablo_Liquid") {
                continue;
            }
            let rel = f.clone();
            let program = EffectProgram::bind(&bytes).unwrap();
            let found = liquid_renderers(&program);
            if found.is_empty() {
                continue;
            }
            programs += 1;
            let plans = capture::plan(&program).unwrap();
            for (layer, renderer) in found {
                // The source request checks first (mode, type, features), then the 15 live inputs.
                let r = LiquidSources::load_renderer(&mut assets, &rel, layer, renderer, LightAbi::Scene)
                    .and_then(|s| {
                        Ok((
                            s.full_resolution_material(3)?,
                            Renderer::bind_source(&plans, &s)?,
                            s.ribbon,
                        ))
                    });
                match r {
                    Ok((m, _, ribbon)) => {
                        words.push(format!("{{\"source\":\"{rel}\",\"layer\":{layer},\"renderer\":{renderer},\"mode\":{},\"words\":{:?}}}", m.mode(), m.words()));
                        ok.push(format!("{rel} {layer}/{renderer} mode {}{}", m.mode(), ribbon.map_or(String::new(), |r| format!(" RIBBON {r:?}"))));
                    }
                    Err(e) => {
                        let e = e.to_string();
                        let reason = e.split(": UNRESOLVED").next().unwrap_or(&e).to_owned();
                        refused.entry(reason).or_default().push(format!("{rel} {layer}/{renderer}"));
                    }
                }
            }
        }
        if let Ok(out) = std::env::var("D2R_LIQUID_WORDS") {
            std::fs::write(out, format!("[\n{}\n]\n", words.join(",\n"))).unwrap();
        }
        for (reason, rows) in &refused {
            println!("LIQUID REFUSED {} x {reason}: {}", rows.len(), rows.iter().take(6).cloned().collect::<Vec<_>>().join(", "));
        }
        for row in &ok {
            println!("LIQUID OK {row}");
        }
        println!("LIQUID RECEIVER: {programs} programs, {} renderers loaded, {} refused", ok.len(), refused.values().map(Vec::len).sum::<usize>());
        assert!(!ok.is_empty());
        // The installed ribbon renderers the receiver draws load as ribbons.
        if ribbon_on() {
            for (program, layers) in RIBBON_PROGRAMS {
                for layer in layers {
                    assert!(ok.iter().any(|r| r.starts_with(&format!("{program} {layer}/0 ")) && r.contains(" RIBBON ")), "{program} {layer}/0");
                }
            }
        }
    }

    /// The installed programs with a `Diablo_Liquid_Ribbon.pkma` renderer on a bound layer that the
    /// receiver draws (installed game files, census of [`installed_ribbon_and_stencil_families`]).
    const RIBBON_PROGRAMS: [(&str, &[usize]); 4] = [
        ("data/hd/vfx/particles/character/enemy/nihlathakboss/vfx_nihlathakboss_death_blood.particles", &[8]),
        ("data/hd/vfx/particles/env/act3/travincal/fx_act3travincal_bloodslide.particles", &[4, 5]),
        ("data/hd/vfx/particles/missiles/poison_left/poison_ball_left.particles", &[2]),
        (MAGGOT_SPIT, &[5]),
    ];

    /// The installed liquid ribbons the receiver refuses (they stay omitted with the pack's ribbon
    /// omission). Three materials request BackfaceCulling, whose cull mode and winding are UNRESOLVED; Duriel's rear
    /// overlay drives General.DrawResolution without a stored constant, which the common liquid reader does not
    /// read (UNRESOLVED).
    const RIBBON_REFUSED: [(&str, usize, &str); 4] = [
        ("data/hd/vfx/particles/missiles/frog_poison_missile/frog_poison_missile.particles", 5, "BackfaceCulling"),
        ("data/hd/vfx/particles/missiles/frog_poison_missile/vfx_frog_poison_missile_tentaclegoo.particles", 5, "BackfaceCulling"),
        ("data/hd/vfx/particles/missiles/slug_missile/regurgitator_slug_missile.particles", 13, "BackfaceCulling"),
        ("data/hd/vfx/particles/overlays/common/durieldead_rear/durieldead_rear.particles", 3, "draw resolution constant slot"),
    ];

    /// The census of both renderer families of the vfx-ribbons lane over every installed program
    /// (the programs naming the material, the renderers on bound layers with their source properties), then every
    /// ribbon program simulated on the CPU (the pack's reference configuration) for 4 s: per frame the receiver's
    /// nodes, chains and packets (finite vertices, words 30..32). Prints `RIBBON SIM` and `STENCIL` lines.
    #[test]
    #[ignore = "reads every installed particle program and translates the original liquid pair"]
    fn installed_ribbon_and_stencil_families() {
        use super::super::liquid_billboard::ribbon::RibbonRequest;
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let game = d2r_assets::gamefiles::require();
        let files = particle_programs(game);
        let mut ribbon_layers: Vec<(String, usize)> = Vec::new();
        for (family, needle) in [("ribbon", "Diablo_Liquid_Ribbon"), ("stencil", "Diablo_Stencil_Mesh")] {
            let (mut named, mut bound) = (0, 0);
            for f in &files {
                let bytes = game.read(f).unwrap();
                if !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                    continue;
                }
                named += 1;
                let rel = f.clone();
                let program = EffectProgram::bind(&bytes).unwrap();
                let model = program.model();
                let mut rows = Vec::new();
                for (li, lp) in program.layers.iter().enumerate() {
                    let Some(cache) = model.objects.iter().find(|o| o.uid_string() == lp.source_uid) else { continue };
                    for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                        let Some(rr) = model.object(rid) else { continue };
                        if !rr.string("FeatureSetPath").contains(needle) {
                            continue;
                        }
                        let mut props = Vec::new();
                        for u in rr.links("Properties") {
                            let Some(o) = model.object(u) else { continue };
                            let num: Vec<u32> = o.bytes("PropertyValueNumeric").chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                            let path = o.string("PropertyValueStr");
                            if !num.is_empty() || !path.is_empty() {
                                props.push(format!("{}={}{}", o.string("PropertyName"), path, if num.is_empty() { String::new() } else { format!("{num:?}") }));
                            }
                        }
                        rows.push(format!("L{li}/R{ri} {}", props.join(" ")));
                        if family == "ribbon" {
                            ribbon_layers.push((rel.clone(), li));
                        }
                    }
                }
                bound += usize::from(!rows.is_empty());
                println!("{} {rel}: {} renderers on bound layers", family.to_uppercase(), rows.len());
                for r in rows {
                    println!("    {r}");
                }
            }
            println!("{} CENSUS: {named} programs name {needle}, {bound} with a renderer on a bound layer", family.to_uppercase());
            assert!(bound > 0, "{family}");
        }
        // Every censused ribbon renderer is either drawn or refused for a recorded reason.
        let mut listed: Vec<(String, usize)> = RIBBON_PROGRAMS.iter().flat_map(|(r, ls)| ls.iter().map(move |&l| (r.to_string(), l))).collect();
        listed.extend(RIBBON_REFUSED.iter().map(|&(r, l, _)| (r.to_string(), l)));
        listed.sort();
        ribbon_layers.sort();
        assert_eq!(ribbon_layers, listed, "census vs RIBBON_PROGRAMS + RIBBON_REFUSED");
        if !ribbon_on() {
            return;
        }
        let mut assets = Installed(game);
        for (rel, layer, reason) in RIBBON_REFUSED {
            let e = LiquidSources::load_renderer(&mut assets, rel, layer, 0, LightAbi::Scene).err().expect("refused");
            println!("RIBBON REFUSED {rel} L{layer}/R0: {e}");
            assert!(e.to_string().contains(reason), "{rel}: {e}");
        }
        let (world, view, projection) = (crate::map_particles::ident(), crate::map_particles::translate([0., -1., -12.]), crate::map_particles::ident());
        for (rel, layers) in RIBBON_PROGRAMS {
            let program = Arc::new(EffectProgram::bind(&game.read(rel).unwrap()).unwrap());
            let plans = capture::plan(&program).unwrap();
            let loaded: Vec<(Renderer, RibbonRequest, super::super::liquid_billboard::LiquidMaterial)> = layers
                .iter()
                .map(|&layer| {
                    let s = LiquidSources::load_renderer(&mut assets, rel, layer, 0, LightAbi::Scene).unwrap();
                    let request = s.ribbon.expect("ribbon request");
                    if request.alpha_remap {
                        assert_eq!(s.alpha_remap_sampler_index(), 1, "{rel} L{layer} AlphaRemap.Sample clamp");
                    }
                    (Renderer::bind_with_ribbon(&plans, layer, 0, s.uv, None, Some(&request)).unwrap(), request, s.full_resolution_material(3).unwrap())
                })
                .collect();
            let cfg = InstanceConfig { seed: SeedPolicy::Reference, slot_rule: SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
            let mut nodes = Vec::new();
            // Owner motion is a CPU test input (static, then 6 units/s along +x): trail emitters of missiles may
            // spawn their nodes by distance, so a resting owner can draw no chain.
            for (cpu, request, material) in &loaded {
              for speed in [0.0f32, 6.0] {
                let (mut frames_drawn, mut max_nodes, mut max_chains, mut packets, mut quads) = (0, 0, 0, 0, 0);
                let mut first = None;
                let mut inst = EffectInstance::new(program.clone(), cfg.clone()).unwrap();
                for frame in 0..240 {
                    let x = speed * frame as f32 / 60.0;
                    inst.set_owner_pose([x, 0., 0.], [0., 0., 0., 1.]);
                    inst.set_owner_velocity([speed, 0., 0.]);
                    inst.tick_frame(1.0 / 60.0).unwrap();
                    cpu.nodes(&inst, request, &mut nodes).unwrap();
                    max_nodes = max_nodes.max(nodes.len());
                    let chains = chains(&nodes);
                    max_chains = max_chains.max(chains.len());
                    if chains.is_empty() {
                        continue;
                    }
                    frames_drawn += 1;
                    first.get_or_insert(frame);
                    for chain in &chains {
                        for p in LiquidPacket::ribbon(chain, request, &world, &view, &projection, material).unwrap() {
                            assert_eq!(p.material[30], 1);
                            assert!(p.material[31] >= 2 && p.material[31] as usize <= MAX_QUADS);
                            assert_eq!(p.ribbon.len(), (p.material[31] as usize - 1) * 4);
                            packets += 1;
                            quads += p.ribbon.len() / 4;
                        }
                    }
                }
                println!(
                    "RIBBON SIM {rel} L{}/R0 mode {} uv_mode {} owner {speed} u/s: {frames_drawn}/240 frames with chains (first {first:?}), max {max_nodes} nodes, max {max_chains} chains, {packets} packets, {quads} quads",
                    cpu.layer, request.mode, request.uv_mode
                );
              }
            }
        }
    }

    /// Every bundle of a prepared cast entry (`D2R_LIQUID_ENTRY` = the entry folder) loads as the viewer loads it;
    /// the liquid-only Fallen death sprays load with zero records (their renderers belong to the receiver).
    #[test]
    #[ignore = "reads a prepared cast entry (D2R_LIQUID_ENTRY)"]
    fn prepared_entry_bundles_load() {
        let entry = std::path::PathBuf::from(std::env::var_os("D2R_LIQUID_ENTRY").expect("D2R_LIQUID_ENTRY"));
        let mut names: Vec<String> = std::fs::read_dir(entry.join("bundles")).unwrap().filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().trim_end_matches(".pack").to_owned()).collect();
        names.sort();
        names.dedup();
        let (mut ok, mut failed, mut empty) = (0, Vec::new(), Vec::new());
        for name in &names {
            match crate::map_particles::ParticleEffect::load(name, &entry.join("bundles").join(name), &entry) {
                Ok(e) if e.records.is_empty() => empty.push(name.clone()),
                Ok(_) => ok += 1,
                Err(e) => failed.push(format!("{name}: {e}")),
            }
        }
        println!("LIQUID ENTRY: {} bundles, {ok} with records, {} empty {empty:?}, {} failed {failed:?}", names.len(), empty.len(), failed.len());
        assert!(failed.is_empty());
        for spray in ["fx-1137clip-vfx_fallen_bloodspray", "fx-1137clip-vfx_fallenshaman_bloodspray"] {
            assert!(empty.iter().any(|n| n == spray), "{spray}");
        }
    }
}
