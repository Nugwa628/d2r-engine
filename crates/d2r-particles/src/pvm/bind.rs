//! Binding of an original `.particles` container into immutable, shareable layer programs:
//! exact port of the reference `EffectBinder` (baked layer graph, programs, renderers, samplers,
//! events, attribute defaults, external canonicalisation) plus the probe's `D2RSourceDefaults::install`
//! (D2R_SOURCE_INTEGER_DEFAULTS + stored render-field constants).
pub mod ids;

use ids::{EBaseTypeID::*, ERendererClass::Renderer_Billboard, ERendererInput::Input_Position, field_flags};
use super::asset::{Model, Object};
use super::funcs::{self, FnKind};
use super::vm::Ins;
use crate::{Error, Result, fail};

#[derive(Clone, Debug)]
pub struct ExternalBinding {
    pub slot: u16,
    pub canonical: u16,
    pub name: String,
    pub native_type: u32,
}
impl ExternalBinding {
    /// `resolveExternalSlot`
    #[inline]
    pub fn resolved_slot(&self) -> u16 {
        if self.canonical == 0 && self.slot != 0 { self.slot } else { self.canonical }
    }
}
#[derive(Clone, Debug)]
pub struct FunctionBinding {
    pub symbol: String,
    pub kind: FnKind,
}
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub has_code: bool,
    pub instructions: Vec<Ins>,
    pub constants: Vec<u8>,
    /// Pre-decoded 4-word constant entries (`constants[i * 32 .. i * 32 + 16]`).
    pub const_words: Vec<[u32; 4]>,
    pub externals: Vec<ExternalBinding>,
    /// Pre-resolved external slot indices parallel to `externals`.
    pub ext_resolved: Vec<u16>,
    pub functions: Vec<FunctionBinding>,
    pub register_counts: [u32; 5],
}
impl Program {
    /// True when this program never touches shared per-instance mutable pools
    /// (`lights`, `decals`, `models`), so live particles in a layer can evolve concurrently
    /// with per-worker `Scratch` and local event queues merged in particle-slot order.
    pub fn is_pure_parallel_evolve(&self) -> bool {
        self.has_code
            && !self.functions.iter().any(|f| {
                matches!(
                    f.kind,
                    FnKind::LightAlloc
                        | FnKind::LightKill
                        | FnKind::LightUpdate
                        | FnKind::TeleportLightUpdate
                        | FnKind::DecalAlloc
                        | FnKind::DecalKill
                        | FnKind::DecalUpdate
                        | FnKind::ModelCreate
                        | FnKind::ModelDestroy
                        | FnKind::Unported(_)
                )
            })
    }
}
/// Compiled stream metadata retained after the source fields are released.
/// The storage index and shader register are distinct number spaces.
#[derive(Clone, Debug)]
pub struct CLayerCompileCacheRendererParticleInput {
    /// Semantic, interpreted in the context of the renderer class.
    pub semantic: u32,
    /// IndexInStorage of the source field.
    #[doc(alias = "IndexInStorage")]
    pub storage: u32,
    /// AdditionalFieldName, empty for built-in inputs.
    #[doc(alias = "AdditionalFieldName")]
    pub name: String,
    /// Preserve omitted, unknown and signed AdditionalFieldType values.
    #[doc(alias = "AdditionalFieldType")]
    pub additional_field_type: Option<i32>,
}
pub use CLayerCompileCacheRendererParticleInput as RendererInput;

impl CLayerCompileCacheRendererParticleInput {
    fn read(s: &Object) -> Self {
        Self {
            semantic: s.uint("Semantic").unwrap_or(Input_Position),
            storage: s.uint("IndexInStorage").unwrap_or(0),
            name: s.string("AdditionalFieldName").to_owned(),
            additional_field_type: s.int("AdditionalFieldType"),
        }
    }
}

/// Borrowed view of the five serialized fields. Numeric payloads are little-endian
/// bytes so that an omitted value stays distinguishable from a stored zero.
#[allow(non_snake_case)]
pub struct CLayerCompileCacheRendererProperty<'a> {
    pub PropertyName: &'a str,
    pub PropertyType: Option<i32>,
    pub PropertyValueNumeric: &'a [u8],
    pub PropertyValueStr: &'a str,
    pub PropertySemantic: Option<i32>,
}
impl<'a> CLayerCompileCacheRendererProperty<'a> {
    pub fn read(o: &'a Object) -> Self {
        Self {
            PropertyName: o.string("PropertyName"),
            PropertyType: o.int("PropertyType"),
            PropertyValueNumeric: o.bytes("PropertyValueNumeric"),
            PropertyValueStr: o.string("PropertyValueStr"),
            PropertySemantic: o.int("PropertySemantic"),
        }
    }
}

/// Bound subset of a CLayerCompileCacheRenderer.
#[doc(alias = "CLayerCompileCacheRenderer")]
#[derive(Clone, Debug, Default)]
pub struct Renderer {
    #[doc(alias = "RendererClass")]
    pub class: i32,
    #[doc(alias = "Streams")]
    pub inputs: Vec<RendererInput>,
    /// A GeometryMesh renderer (model renderer of `vvCreateAnimatedModelInstance_SI`); true = it
    /// draws the context model (empty `General.Mesh`, HYPOTHESIS for the native flag).
    pub model: Option<bool>,
}
#[derive(Clone, Debug, Default)]
pub struct Curve {
    pub times: Vec<f32>,
    pub values: Vec<f32>,
    pub tangents: Vec<f32>,
    pub components: u8,
    pub looped: bool,
}
impl Curve {
    fn locate(&self, t: f32) -> (u8, usize, f32) {
        let ts = &self.times;
        if ts.is_empty() || t <= ts[0] {
            return (0, 0, 0.0);
        }
        if t >= *ts.last().unwrap() {
            return (1, ts.len() - 1, 0.0);
        }
        for i in 1..ts.len() {
            if t < ts[i] {
                let span = ts[i] - ts[i - 1];
                let u = if span > 0.0 { (t - ts[i - 1]) / span } else { 0.0 };
                return (2, i, u);
            }
        }
        (1, ts.len() - 1, 0.0)
    }
    /// `evalSamplerCurveVec` with outLen 4.
    pub fn eval_vec(&self, t: f32, out: &mut [f32; 4]) -> u8 {
        let c = self.components as usize;
        if c == 0 || c > 4 || self.times.is_empty() || self.values.len() < self.times.len() * c {
            return 0;
        }
        let (kind, i, u) = self.locate(t);
        if kind != 2 {
            for l in 0..4 {
                out[l] = if l < c { self.values[i * c + l] } else { 0.0 };
            }
            return c as u8;
        }
        let (b0, b1) = ((i - 1) * c, i * c);
        let hermite = !self.tangents.is_empty() && self.tangents.len() >= 2 * self.values.len();
        let (mo, mi) = ((2 * (i - 1) + 1) * c, (2 * i) * c);
        let u2 = u * u;
        let u3 = u2 * u;
        let (h00, h10, h01, h11) = (2.0 * u3 - 3.0 * u2 + 1.0, u3 - 2.0 * u2 + u, -2.0 * u3 + 3.0 * u2, u3 - u2);
        for l in 0..4 {
            if l >= c {
                out[l] = 0.0;
                continue;
            }
            let (v0, v1) = (self.values[b0 + l], self.values[b1 + l]);
            out[l] = if hermite { h00 * v0 + h10 * self.tangents[mo + l] + h01 * v1 + h11 * self.tangents[mi + l] } else { v0 + (v1 - v0) * u };
        }
        c as u8
    }
}
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub shape_type: i32,
    pub dimensionality: u32,
    pub radius: f32,
    pub inner_radius: f32,
    pub height: f32,
    pub transform_translate: bool,
    pub transform_rotate: bool,
    pub box_dimensions: [f32; 3],
    pub position: [f32; 3],
    pub euler: [f32; 3],
    pub non_uniform_scale: [f32; 3],
    /// ComplexEllipsoid upper half only (reference `Hemisphere`).
    pub hemisphere: bool,
    /// shape_frame: the graph's CoordinateSystem is native selector 0 (Right +X / Up +Y / Forward -Z, tuple
    /// `(1,3,4)`). The reference sampling returns right-handed Z-up points; samplePosition
    /// then hands them over in the graph's Y-up frame. `D2R_SHAPE_FRAME=0` = reference frame.
    pub y_up: bool,
}
/// shape_frame: Shape samples handed over in the graph's Y-up frame (default); `D2R_SHAPE_FRAME=0` keeps the
/// reference Z-up frame. Read at bind time, so every program bound in this process follows one frame.
pub fn shape_frame_on() -> bool {
    std::env::var_os("D2R_SHAPE_FRAME").is_none_or(|s| s != "0")
}
/// Cache-identity tag of persistent packages that bake simulated Shape samples (sizing captures, packed records):
/// empty in the default frame, `" shapeframe-off"` under `D2R_SHAPE_FRAME=0`. Appended to a preparer's
/// `params()`, it gives the former frame its own entry, so neither frame replays the other's cached geometry.
pub fn shape_frame_tag() -> &'static str {
    if shape_frame_on() { "" } else { " shapeframe-off" }
}

/// An exported attribute takes the effect's own
/// `CParticleAttributeDeclaration` default ahead of the layer compile cache `AttrDefaultValueF4/I4`.
///
/// Source evidence (CPU, `decl_census` over all 2206 installed `.particles`): 587 attribute defaults in 228
/// programs differ between the two. The layer caches of every well and shrine liquid carry one shared template's
/// values (`__a_StartingPosition` (-0.538, 1.425, -0.4), `__a_LiquidStartingScale` 1.8: the
/// `personal/narmstrong/vfx_health_shrine_template_test` template), while each program declares its own
/// (`vfx_fountain_5` (1.9, 0.85, 0.1) / 3.25, `vfx_well_temple` (-1.25, 2.8, -1.45) / 3.18). Cache first drew every
/// well's water at the template's place and size. Declaration first as the PopcornFX runtime rule is a HYPOTHESIS
/// (the per-effect declarations are the only authored per-well values; the D2R definitions carry no overrides).
/// `D2R_PVM_DECL_FIRST=0`: cache first as before (needs `D2R_PVM_DECL_DEFAULTS` on to have any effect).
pub fn decl_first() -> bool {
    std::env::var("D2R_PVM_DECL_FIRST").map_or(true, |v| v.trim() != "0")
}
/// Scope of [`decl_first`] (root 2026-12-09: no unverified global binder change before ZIP 48): only effects
/// whose bytes name `ObjectState` (the object-state programs: wells, fountains, health/mana shrines). Installed census
/// (`decl_census`, 2206 effects): 78 effects bind a different default under declaration first; the 56 that name
/// `ObjectState` are all `objects/` programs, the other 22 (Warlock cleave / enchant / psychic casts / bind demon,
/// chaos miasma, rebound, hydra decal: `Duration`, `SkillParam1`, `WeaponState`, `MonsterSize`, `MonsterState`) keep
/// cache first, unchanged. `D2R_PVM_DECL_FIRST_SCOPE=0`: every effect (unverified for the 22).
pub fn decl_first_scope(bytes: &[u8]) -> bool {
    std::env::var("D2R_PVM_DECL_FIRST_SCOPE").is_ok_and(|v| v.trim() == "0") || bytes.windows(11).any(|w| w == b"ObjectState")
}
/// Prepared-entry parameter tag of [`decl_first`] (empty in the default).
pub fn decl_first_tag() -> &'static str {
    if decl_first() { "" } else { " declfirst-off" }
}
#[derive(Clone, Debug)]
pub enum SamplerKind {
    None,
    Curve(Curve),
    Shape(Shape),
    EventStream(Vec<f32>),
    /// `CParticleNodeSamplerData_Turbulence` (904).
    Turbulence(super::turbulence::Turbulence),
    Unsupported(String),
}
#[derive(Clone, Debug)]
pub struct Sampler {
    pub name: String,
    pub kind: SamplerKind,
}
/// Borrowed immutable source resource, kept in its actual EffectProgram owner.
/// Resource range.second is LAST stored Times, empty is exact +0.
pub(crate) struct EventStreamResource<'a> {
    receiver: &'a Sampler,
}
impl EventStreamResource<'_> {
    pub(crate) fn times(&self) -> &[f32] {
        match &self.receiver.kind {
            SamplerKind::EventStream(times) => times,
            _ => unreachable!("validated EventStream resource"),
        }
    }
    pub(crate) fn duration(&self) -> f32 {
        self.times().last().copied().unwrap_or(0.0)
    }
}
#[derive(Clone, Debug, Default)]
pub struct PayloadElement {
    pub name_id: u32,
    pub width: u8,
}
#[derive(Clone, Debug)]
pub struct KickedEvent {
    pub channel: String,
    pub elements: Vec<PayloadElement>,
}
/// Standard per-tick host attribute names resolved once per layer in [`derive_layout`].
pub(crate) const STD_HOST_ATTR_NAMES: [&str; 7] = [
    "effect.dt",
    "__a_ObjectState",
    "__a_ColorVariantIndex",
    "__a_MissileFrames",
    "__a_MissileSlowFactor",
    "__a_MissileCurrentFrame",
    "__a_MissileRange",
];

#[derive(Clone, Debug, Default)]
pub struct LayerProgram {
    pub id: u32,
    pub source_uid: String,
    pub init: Program,
    pub physics: Program,
    pub time_fixed: Program,
    pub time_varying: Program,
    pub renderers: Vec<Renderer>,
    pub render_field_count: usize,
    pub samplers: Vec<Sampler>,
    /// Ordered `attributeDefaults` (name, 4 lane words) after `D2RSourceDefaults::install`.
    pub attribute_defaults: Vec<(String, [u32; 4])>,
    pub event_externals: Vec<(String, u32)>,
    pub kicked_events: Vec<KickedEvent>,
    pub root_event: Vec<PayloadElement>,
    // derived layout
    pub external_count: usize,
    pub registers_per_bank: [usize; 4],
    pub inv_life_slot: Option<u16>,
    pub life_ratio_slot: Option<u16>,
    /// physics/timeFixed/timeVarying canonical slots of `scene.dt` / `scene.time`.
    pub scene_dt_slots: Vec<u16>,
    pub scene_time_slots: Vec<u16>,
    pub init_scene_time_slot: Option<u16>,
    /// Pre-resolved `(resolved_slot, event_id as i32)` for `event_externals`.
    pub event_external_slots: Vec<(u16, i32)>,
    /// Pre-resolved `(resolved_slot, native_type)` for [`STD_HOST_ATTR_NAMES`] (`Some` after `derive_layout`).
    pub std_host_slots: Option<[Option<(u16, u32)>; 7]>,
}
impl LayerProgram {
    pub fn scopes(&self) -> [&Program; 4] {
        [&self.init, &self.physics, &self.time_fixed, &self.time_varying]
    }
    pub fn evolve(&self) -> &Program {
        if self.physics.has_code {
            &self.physics
        } else if self.time_fixed.has_code {
            &self.time_fixed
        } else {
            &self.time_varying
        }
    }
    /// `findBindingAcrossScopes`
    pub fn binding(&self, name: &str) -> Option<&ExternalBinding> {
        self.scopes().into_iter().find_map(|s| s.externals.iter().find(|b| b.name == name))
    }
}
#[derive(Clone, Debug)]
pub struct Route {
    pub channel: String,
    pub target: u32,
    pub global_event: u32,
}
/// Immutable bound effect (shared by every instance of the same `.particles`).
#[derive(Clone, Debug)]
pub struct EffectProgram {
    pub layers: Vec<LayerProgram>,
    pub routes: Vec<Route>,
    /// Uniform `RandomSeedModifier` of the effect (probe_b D2R_NATIVE_SEED precondition).
    pub child_rsm: Option<u32>,
    /// Uniform PrewarmMaxTickDelta / PrewarmMaxTickCount (887r B.2), `None` = absent, Err = non-uniform.
    pub max_tick_delta: std::result::Result<Option<f32>, ()>,
    pub max_tick_count: std::result::Result<Option<u32>, ()>,
    /// Native types by name (host attribute type checks).
    pub unresolved_functions: Vec<String>,
    /// Reference warn-and-zero stubs the program calls (`funcs::VERIFIED_REFERENCE_STUBS`); instances need
    /// `InstanceConfig::allow_reference_stubs` (904). D2R values UNRESOLVED.
    pub reference_stubs: Vec<String>,
    /// Functions only the probe host profile evaluates (`probe_host`); instances without the
    /// profile refuse the program.
    pub probe_host_functions: Vec<String>,
    pub(crate) model: Model,
}

fn program_from_blob(model: &Model, blob: &Object) -> Result<Program> {
    let mut p = Program::default();
    let raw = blob.bytes("Blob");
    if raw.len() < 4 {
        return Ok(p);
    }
    let count = u32::from_le_bytes(raw[..4].try_into().unwrap()) as usize;
    if count * 4 + 4 != raw.len() {
        return fail("blob array bounds");
    }
    let body = &raw[4..];
    if body.len() < 36 {
        return Ok(p);
    }
    let w = |i: usize| u32::from_le_bytes(body[i..i + 4].try_into().unwrap()) as usize;
    let code_end = 36 + w(4);
    let const_end = code_end + w(12);
    let (Some(code), Some(constants)) = (body.get(36..code_end), body.get(code_end..const_end)) else { return fail("blob code/constants truncated") };
    if code.is_empty() {
        return Ok(p);
    }
    p.has_code = true;
    let decoded = crate::bytecode::decode(code)?;
    p.instructions = decoded
        .into_iter()
        .map(|i| {
            let mut o = [0u32; 5];
            for (k, v) in i.operands.iter().take(5).enumerate() {
                o[k] = *v;
            }
            Ins { op: i.opcode, argc: i.operands.len() as u8, sampler_index: None, o, extra: i.extra }
        })
        .collect();
    p.constants = constants.to_vec();
    p.const_words = decode_const_words(&p.constants);
    p.register_counts = std::array::from_fn(|i| w(16 + i * 4) as u32);
    let names = blob.strings("RuntimeExternalNames");
    let meta = blob.uints("RuntimeExternalsBlob");
    for (i, name) in names.iter().enumerate() {
        if name.is_empty() {
            continue;
        }
        let native_type = meta.get(i * 5 + 1).copied().filter(|_| i * 5 + 5 <= meta.len()).unwrap_or(0);
        p.externals.push(ExternalBinding { slot: i as u16, canonical: i as u16, name: name.clone(), native_type });
    }
    for sym in blob.strings("RuntimeExternalMangledCalls") {
        p.functions.push(FunctionBinding { symbol: sym.clone(), kind: funcs::resolve(sym) });
    }
    let _ = model;
    Ok(p)
}

fn renderer(model: &Model, r: &Object) -> Renderer {
    let mut out = Renderer { class: r.int("RendererClass").unwrap_or(Renderer_Billboard), ..Default::default() };
    // Model renderers (GeometryMesh on) and whether General.Mesh is empty.
    let (mut geometry_mesh, mut mesh_path) = (false, String::new());
    for uid in r.links("Properties") {
        let Some(o) = model.object(uid) else { continue };
        match o.string("PropertyName") {
            "GeometryMesh" => geometry_mesh = o.bytes("PropertyValueNumeric").get(..4).is_some_and(|b| u32::from_le_bytes(b.try_into().unwrap()) != 0),
            "General.Mesh" => mesh_path = o.string("PropertyValueStr").to_owned(),
            _ => {}
        }
    }
    if geometry_mesh {
        out.model = Some(mesh_path.is_empty());
    }
    for uid in r.links("Streams") {
        let Some(s) = model.object(uid).filter(|o| o.kind == "CLayerCompileCacheRendererParticleInput") else { continue };
        out.inputs.push(RendererInput::read(s));
    }
    out
}
fn field3(o: &Object, name: &str, dst: &mut [f32; 3]) {
    let b = o.bytes(name);
    if b.len() >= 12 {
        for i in 0..3 {
            dst[i] = f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        }
    }
}
fn sampler(model: &Model, s: &Object) -> Sampler {
    let name = s.string("SamplerName").to_owned();
    let Some(d) = s.link("Sampler").and_then(|u| model.object(u)) else { return Sampler { name, kind: SamplerKind::None } };
    let kind = match d.kind.as_ref() {
        "CParticleNodeSamplerData_Curve" | "CSamplerCurve" => {
            let mut c = Curve { times: d.floats("Times"), values: d.floats("FloatValues"), tangents: d.floats("FloatTangents"), ..Default::default() };
            let vt = d.uint("ValueType").unwrap_or(0);
            let mut comps = 0u8;
            if (1..=4).contains(&vt) {
                comps = vt as u8;
            } else if !c.times.is_empty() {
                let derived = c.values.len() / c.times.len();
                if (1..=4).contains(&derived) {
                    comps = derived as u8;
                }
            }
            c.components = if comps > 0 { comps } else { 1 };
            c.looped = d.bool_("IsLoopedCurve").unwrap_or(false);
            SamplerKind::Curve(c)
        }
        "CParticleNodeSamplerData_Shape" => {
            let mut sh = Shape {
                shape_type: d.int("ShapeType").unwrap_or(0),
                dimensionality: d.uint("SampleDimensionality").unwrap_or(2),
                radius: d.float("Radius").unwrap_or(1.0),
                inner_radius: d.float("InnerRadius").unwrap_or(0.0),
                height: d.float("Height").unwrap_or(0.0),
                transform_translate: d.bool_("TransformTranslate").unwrap_or(true),
                transform_rotate: d.bool_("TransformRotate").unwrap_or(true),
                hemisphere: d.bool_("Hemisphere").unwrap_or(false),
                box_dimensions: [0.5; 3],
                position: [0.0; 3],
                euler: [0.0; 3],
                non_uniform_scale: [1.0; 3],
                y_up: false,
            };
            field3(d, "BoxDimensions", &mut sh.box_dimensions);
            field3(d, "Position", &mut sh.position);
            // Native registration name `Orientation` (euler degrees); `EulerOrientation` is the v25 reference name.
            field3(d, "EulerOrientation", &mut sh.euler);
            field3(d, "Orientation", &mut sh.euler);
            field3(d, "NonUniformScale", &mut sh.non_uniform_scale);
            const DEG: f32 = 0.01745329252;
            for e in &mut sh.euler {
                *e *= DEG;
            }
            let py = sh.position[1];
            sh.position[1] = -sh.position[2];
            sh.position[2] = py;
            sh.non_uniform_scale.swap(1, 2);
            sh.box_dimensions.swap(1, 2);
            SamplerKind::Shape(sh)
        }
        "CParticleNodeSamplerData_EventStream" => SamplerKind::EventStream(d.floats("Times")),
        "CParticleNodeSamplerData_Turbulence" => SamplerKind::Turbulence(super::turbulence::Turbulence::bind(d)),
        other => SamplerKind::Unsupported(other.to_owned()),
    };
    Sampler { name, kind }
}
fn payload(model: &Model, ev: &Object) -> Vec<PayloadElement> {
    ev.links("EventPayload")
        .into_iter()
        .map(|u| {
            let mut e = PayloadElement::default();
            if let Some(pl) = model.object(u).filter(|o| o.kind == "CLayerCompileCacheEventPayload") {
                let t = pl.uint("PayloadType").unwrap_or(0);
                if (BaseType_Float..=BaseType_Float4).contains(&t) {
                    e.width = (t - BaseType_Float + 1) as u8;
                } else if t == BaseType_Quaternion {
                    e.width = 4;
                }
                e.name_id = funcs::payload_name_id(pl.string("PayloadName"));
            }
            e
        })
        .collect()
}

fn build_layer(model: &Model, cache: &Object, id: u32, bind_samplers: bool) -> Result<LayerProgram> {
    let mut lp = LayerProgram { id, source_uid: cache.uid_string(), ..Default::default() };
    for uid in cache.links("BlobCache_Backends") {
        let Some(blob) = model.object(uid).filter(|o| o.kind == "CCompilerBlobCache") else { continue };
        let ident = blob.uint("Identifier").unwrap_or(0);
        let d = program_from_blob(model, blob)?;
        let dst = match ident {
            0 => &mut lp.init,
            3 => &mut lp.physics,
            4 => &mut lp.time_fixed,
            5 => &mut lp.time_varying,
            _ => continue,
        };
        if !dst.has_code {
            *dst = d;
        }
    }
    lp.render_field_count = cache.links("Fields").len();
    for uid in cache.links("Renderers") {
        if let Some(r) = model.object(uid).filter(|o| o.kind == "CLayerCompileCacheRenderer") {
            lp.renderers.push(renderer(model, r));
        }
    }
    for uid in cache.links("Samplers") {
        if let Some(s) = model.object(uid).filter(|o| o.kind == "CLayerCompileCacheSampler") {
            lp.samplers.push(sampler(model, s));
        }
    }
    if !cache.links("SpatialLayers").is_empty() {
        return fail("spatial layers not ported (UNRESOLVED)");
    }
    for uid in cache.links("Attribs") {
        let Some(a) = model.object(uid).filter(|o| o.kind == "CLayerCompileCacheAttrib") else { continue };
        let b = a.bytes("AttrDefaultValueF4");
        let mut v = [0u32; 4];
        if b.len() >= 16 {
            for i in 0..4 {
                v[i] = u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            }
        }
        lp.attribute_defaults.push((a.string("AttrName").to_owned(), v));
    }
    for uid in cache.links("Events") {
        if let Some(ev) = model.object(uid).filter(|o| o.kind == "CLayerCompileCacheEvent") {
            lp.kicked_events.push(KickedEvent { channel: ev.string("EventName").to_owned(), elements: payload(model, ev) });
        }
    }
    if let Some(root) = cache.link("RootEvent").and_then(|u| model.object(u)).filter(|o| o.kind == "CLayerCompileCacheEvent") {
        lp.root_event = payload(model, root);
    }
    // canonicaliseLayerExternals: 1-based name index over init, physics, timeFixed, timeVarying.
    let mut names: Vec<String> = Vec::new();
    for p in [&mut lp.init, &mut lp.physics, &mut lp.time_fixed, &mut lp.time_varying] {
        for b in &mut p.externals {
            let idx = match names.iter().position(|n| *n == b.name) {
                Some(i) => i + 1,
                None => {
                    names.push(b.name.clone());
                    names.len()
                }
            };
            b.canonical = idx as u16;
        }
        if bind_samplers && !lp.samplers.is_empty() {
            for ins in &mut p.instructions {
                if ins.op != 0x53 || ins.o[1] == u32::MAX {
                    continue;
                }
                let Some(binding) = p.externals.iter().find(|b| b.slot == ins.o[1] as u16) else { continue };
                if binding.name.is_empty() {
                    continue;
                }
                if let Some(index) = lp.samplers.iter().position(|s| s.name == binding.name) {
                    ins.sampler_index = u16::try_from(index + 1).ok().and_then(std::num::NonZeroU16::new);
                }
            }
        }
    }
    Ok(lp)
}

/// `LayerTickHarness::externalStorageSizeFor` and register layout, life slots, scene slots.
fn derive_layout(lp: &mut LayerProgram) {
    let mut needed = 0usize;
    let mut saw = false;
    let mut fallback = false;
    for s in lp.scopes() {
        if !s.externals.is_empty() {
            saw = true;
            needed = needed.max(s.externals.len());
            for b in &s.externals {
                needed = needed.max(b.resolved_slot() as usize + 1);
            }
        }
        for i in &s.instructions {
            let byte_slot = match i.op {
                0x43 | 0x44 if i.argc >= 2 => i.o[1],
                0x6B if i.argc >= 1 => i.o[0],
                _ => continue,
            };
            saw = true;
            needed = needed.max(byte_slot as u16 as usize + 1);
        }
        if s.has_code && s.instructions.is_empty() {
            fallback = true;
        }
    }
    lp.external_count = if fallback || !saw { 1024 } else { needed.min(1024) };
    let mut per = [0usize; 4];
    let mut any = false;
    for s in lp.scopes() {
        for b in 0..4 {
            let c = s.register_counts[b + 1] as usize;
            if c > per[b] {
                per[b] = c;
                any = true;
            }
        }
    }
    lp.registers_per_bank = if any { per } else { [1024; 4] };
    let find = |p: &Program, n: &str| p.externals.iter().find(|b| b.name == n).map(|b| b.canonical);
    lp.inv_life_slot = find(&lp.init, "self.invLife").or_else(|| find(&lp.physics, "self.invLife"));
    lp.life_ratio_slot = find(&lp.physics, "self.lifeRatio").or_else(|| find(&lp.time_fixed, "self.lifeRatio")).or_else(|| find(&lp.time_varying, "self.lifeRatio")).or_else(|| find(&lp.init, "self.lifeRatio"));
    let scene = |n: &str| {
        let mut v: Vec<u16> = Vec::new();
        for p in [&lp.physics, &lp.time_fixed, &lp.time_varying] {
            if let Some(c) = find(p, n) {
                if !v.contains(&c) {
                    v.push(c);
                }
            }
        }
        v
    };
    lp.scene_dt_slots = scene("scene.dt");
    lp.scene_time_slots = scene("scene.time");
    lp.init_scene_time_slot = lp.init.externals.iter().find(|b| b.name == "scene.time").map(|b| b.resolved_slot());
    lp.event_external_slots = lp
        .event_externals
        .iter()
        .filter_map(|(name, g)| lp.binding(name).map(|b| (b.resolved_slot(), *g as i32)))
        .collect();
    lp.std_host_slots = Some(std::array::from_fn(|k| {
        lp.binding(STD_HOST_ATTR_NAMES[k]).map(|b| (b.resolved_slot(), b.native_type))
    }));
    for p in [&mut lp.init, &mut lp.physics, &mut lp.time_fixed, &mut lp.time_varying] {
        p.ext_resolved = p.externals.iter().map(ExternalBinding::resolved_slot).collect();
    }
}

fn decode_const_words(constants: &[u8]) -> Vec<[u32; 4]> {
    let count = if constants.len() >= 16 { (constants.len() - 16) / 32 + 1 } else { 0 };
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let off = idx * 32;
        let c = &constants[off..off + 16];
        out.push(std::array::from_fn(|i| u32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap())));
    }
    out
}

fn words16(b: &[u8]) -> [u32; 4] {
    std::array::from_fn(|i| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))
}
/// AttrDefaultValueI4 is also the cache storage for a scalar bool. Accept
/// that encoding only when the binding, cache and exported bool agree.
/// The cache stores 0/1, while the VM uses an all-bits-set true mask.
fn cached_i4_default(
    attr: &Object,
    native_type: u32,
    raw: &[u8],
    objects: &[Object],
    bool_defaults: bool,
) -> Result<[u32; 4]> {
    if raw.len() != 16 || attr.uint("AttrType") != Some(native_type) {
        return fail("Integer attribute type mismatch");
    }
    let value = words16(raw);
    if (BaseType_I32..=BaseType_Int4).contains(&native_type) {
        return Ok(value);
    }
    if native_type != BaseType_Bool || attr.field("AttrDefaultValueF4").is_some() || !matches!(value, [0 | 1, 0, 0, 0]) {
        return fail("Integer attribute type mismatch");
    }
    let Some(name) = attr.string("AttrName").strip_prefix("__a_").filter(|s| !s.is_empty()) else {
        return fail("Missing boolean attribute name");
    };
    let mut declarations = objects
        .iter()
        .filter(|o| o.kind == "CParticleAttributeDeclaration" && o.string("ExportedName") == name);
    let Some(decl) = declarations.next() else {
        return fail("Missing boolean attribute declaration");
    };
    if declarations.next().is_some()
        || decl.int("ExportedType") != Some(BaseType_Bool as i32)
        || decl.bytes("DefaultValueB4") != [value[0] as u8, 0, 0, 0]
    {
        return fail("Boolean attribute declaration mismatch");
    }
    let mask = if bool_defaults && value[0] == 1 { u32::MAX } else { 0 };
    Ok([mask, 0, 0, 0])
}

fn u32f(o: &Object, name: &str) -> Option<u32> {
    o.field(name).filter(|f| f.bytes.len() >= 4).map(|f| u32::from_le_bytes(f.bytes[..4].try_into().unwrap()))
}
fn storage_field<'a>(model: &'a Model, cache: &Object, index: usize) -> Option<&'a Object> {
    model.object(*cache.links("Fields").get(index)?)
}
/// probe `d2rRenderField`: compiler external name of render storage field `index` (+ native type).
pub(crate) fn render_field(model: &Model, cache: &Object, lp: &LayerProgram, index: usize) -> (String, u32) {
    let Some(f) = storage_field(model, cache, index) else { return (String::new(), 0) };
    let (Some(idf), Some(tf)) = (f.field("FieldNameID"), f.field("FieldType")) else { return (String::new(), 0) };
    if idf.bytes.len() != 4 || tf.bytes.len() != 4 {
        return (String::new(), 0);
    }
    let native = u32::from_le_bytes(tf.bytes[..4].try_into().unwrap());
    let id = u32::from_le_bytes(idf.bytes[..4].try_into().unwrap());
    if id == 0x8000_0001 {
        // D2R_SOURCE_COMPAT built-in inverse life.
        let ok = lp.binding("self.invLife").is_some_and(|b| b.native_type == native);
        return (if ok { "self.invLife".into() } else { String::new() }, native);
    }
    if id & 0x8000_0000 == 0 || (id & 0x7FFF_FFFF) < 7 {
        return (String::new(), native);
    }
    let name = format!("{:X}", (id & 0x7FFF_FFFF) - 7);
    match lp.binding(&name) {
        Some(b) if b.native_type == native => (name, native),
        _ => (String::new(), native),
    }
}
// The installed Color.Color (Semantic 106), Light.Color and Diffuse.Color (Semantic 100) inputs can use a cyclic
// three-word RGB pattern in a 32-byte source slot (`[R, G, B, R, G, B, R, G]`). Their declared value
// is still four words (`FieldType == 34`, `FieldStorageSize == 16`, `FieldFlags == 5`).
fn cyclic_color_input(model: &Model, cache: &Object, index: usize) -> bool {
    let mut select = cache.links("Renderers").into_iter()
        .filter_map(|uid| model.object(uid).filter(|r| r.kind == "CLayerCompileCacheRenderer"))
        .flat_map(|renderer| renderer.links("Streams"))
        .filter_map(|uid| model.object(uid).filter(|s| s.kind == "CLayerCompileCacheRendererParticleInput"))
        .filter(|input| input.uint("IndexInStorage").map(|i| i as usize) == Some(index));
    let Some(input) = select.next() else { return false };
    let color_field = (input.uint("Semantic") == Some(106) && input.string("AdditionalFieldName") == "Color.Color")
        || (input.uint("Semantic") == Some(100) && matches!(input.string("AdditionalFieldName"), "Light.Color" | "Diffuse.Color"));
    color_field
        && input.int("AdditionalFieldType") == Some(BaseType_Float4 as i32)
        && select.next().is_none()
}

/// The refusal of an effect file without layers: the game ships some empty ones, and they draw nothing.
pub const NO_LAYERS: &str = "no bound layers";

/// probe `storedConstant`.
pub(crate) fn stored_constant(model: &Model, cache: &Object, index: usize) -> Result<Option<[u32; 4]>> {
    let Some(f) = storage_field(model, cache, index) else { return Ok(None) };
    let Some(flags) = u32f(f, "FieldFlags") else { return Ok(None) };
    if flags & field_flags::Constant == 0 {
        return Ok(None);
    }
    let slot = u32f(f, "FieldConstantSlot").unwrap_or(0) as usize;
    let data = cache.field("ConstantData").map(|f| f.bytes.as_slice()).unwrap_or(&[]);
    let off = 4 + slot * 32;
    if off + 32 > data.len() {
        return fail("Constant field outside source ConstantData");
    }
    let size = u32f(f, "FieldStorageSize").unwrap_or(16);
    let width = (size / 4).max(1) as usize;
    if width > 4 {
        return fail("Unsupported constant component width");
    }
    let w = |i: usize| u32::from_le_bytes(data[off + 4 * i..off + 4 * i + 4].try_into().unwrap());
    if (width..8).any(|i| w(i) != w(i % width)) {
        let cyclic_color = flags == (field_flags::Used | field_flags::Constant)
            && u32f(f, "FieldStorageSize") == Some(16)
            && u32f(f, "FieldType") == Some(BaseType_Float4)
            && (3..8).all(|i| w(i) == w(i % 3))
            && cyclic_color_input(model, cache, index);
        if !cyclic_color {
            return fail("Unsupported constant lane layout");
        }
    }
    Ok(Some(words16(&data[off..off + 16])))
}

impl EffectProgram {
    /// Strict source receiver resolution. Unlike the legacy optional sampler
    /// lookup, a required missing/ambiguous object is an error, never source0.
    pub(crate) fn event_stream_resource<'a>(&'a self, layer: &'a LayerProgram, scope: &'a Program, instruction: &'a Ins) -> Result<EventStreamResource<'a>> {
        let bad = |why: &str| Error(format!("duration layer {} UID {} object {}: {why}", layer.id, layer.source_uid, instruction.o[1]));
        if !self.layers.iter().any(|l| std::ptr::eq(l, layer))
            || !layer.scopes().iter().any(|s| std::ptr::eq(*s, scope))
            || !scope.instructions.iter().any(|i| std::ptr::eq(i, instruction)) {
            return Err(bad("foreign program/layer/scope/instruction owner"));
        }
        if instruction.op != 0x53 || instruction.o[3] != 1 || instruction.extra.len() != 2
            || !scope.functions.get(instruction.o[2] as usize).is_some_and(|f| f.kind == FnKind::Duration && f.symbol == "samplerEventStream:duration_pCtxI") {
            return Err(bad("not an actual bound duration call"));
        }
        let slot = u16::try_from(instruction.o[1]).map_err(|_| bad("required receiver absent/outside object slot domain"))?;
        let mut bindings = scope.externals.iter().filter(|b| b.slot == slot);
        let binding = bindings.next().ok_or_else(|| bad("required receiver external missing"))?;
        if bindings.next().is_some() || binding.name.is_empty() {
            return Err(bad("ambiguous/unnamed receiver external"));
        }
        // Same external-name -> layer sampler join used by target_sampler().
        let mut receivers = layer.samplers.iter().filter(|s| s.name == binding.name);
        let receiver = receivers.next().ok_or_else(|| bad("required bound sampler missing"))?;
        if receivers.next().is_some() {
            return Err(bad("ambiguous bound sampler name"));
        }
        let SamplerKind::EventStream(times) = &receiver.kind else {
            return Err(bad("receiver is not an EventStream resource"));
        };
        if times.iter().any(|v| !v.is_finite()) {
            return Err(bad("nonfinite Times outside supported Rust duration domain"));
        }
        Ok(EventStreamResource { receiver })
    }
    pub(crate) fn event_stream_generate<'a>(&'a self, layer: &'a LayerProgram, scope: &'a Program, instruction: &'a Ins) -> Result<EventStreamResource<'a>> {
        let bad = |why: &str| Error(format!("generate layer {} UID {} object {}: {why}", layer.id, layer.source_uid, instruction.o[1]));
        if !self.layers.iter().any(|l| std::ptr::eq(l, layer))
            || !layer.scopes().iter().any(|s| std::ptr::eq(*s, scope))
            || !scope.instructions.iter().any(|i| std::ptr::eq(i, instruction)) {
            return Err(bad("foreign program/layer/scope/instruction owner"));
        }
        if instruction.op != 0x53 || instruction.o[3] != 6 || instruction.extra.len() != 12
            || !scope.functions.get(instruction.o[2] as usize).is_some_and(|f| f.kind == FnKind::Generate
                && f.symbol == "samplerEventStream:generate_int2_float_float_float_float_pCtxS") {
            return Err(bad("not the characterized EventStream generate signature"));
        }
        let slot = u16::try_from(instruction.o[1]).map_err(|_| bad("required receiver outside slot domain"))?;
        let mut bindings = scope.externals.iter().filter(|b| b.slot == slot);
        let binding = bindings.next().ok_or_else(|| bad("required receiver external missing"))?;
        if bindings.next().is_some() || binding.name.is_empty() { return Err(bad("ambiguous/unnamed receiver external")); }
        let mut receivers = layer.samplers.iter().filter(|s| s.name == binding.name);
        let receiver = receivers.next().ok_or_else(|| bad("required bound sampler missing"))?;
        if receivers.next().is_some() { return Err(bad("ambiguous bound sampler name")); }
        let SamplerKind::EventStream(times) = &receiver.kind else { return Err(bad("wrong receiver resource kind")); };
        if times.iter().any(|t| !t.is_finite()) { return Err(bad("nonfinite Times outside supported Rust domain")); }
        Ok(EventStreamResource { receiver })
    }
    pub fn bind(bytes: &[u8]) -> Result<EffectProgram> {
        let bind_samplers = std::env::var_os("D2R_PVM_SAMPLER").is_none_or(|s| s != "0");
        let mut model = Model::read(bytes)?;
        if model.version != (2, 9, 5) || model.revision != 8000 {
            return fail("D2R adapter only validated for 2.9.5 revision 8000");
        }
        let effect = model.objects.iter().find(|o| o.kind == "CParticleEffect").ok_or_else(|| Error("no CParticleEffect".into()))?;
        let graph = match effect.link("LayerGraphCompileCache") {
            Some(u) => model.object(u),
            None => {
                let mut g: Option<&Object> = None;
                for u in effect.links("LayerGraphCompileCaches") {
                    let Some(o) = model.object(u).filter(|o| o.kind == "CLayerGraphCompileCache") else { continue };
                    if g.is_none() {
                        g = Some(o);
                    }
                    if o.string("BuildVersionName") == "PC" {
                        g = Some(o);
                        break;
                    }
                }
                g
            }
        };
        let graph = graph.filter(|g| g.kind == "CLayerGraphCompileCache").ok_or_else(|| Error("no baked layer graph (node-graph fallback not ported)".into()))?;
        // shape_frame: CoordinateSystem first three words (1,3,4) = native selector 0, right-handed Y-up.
        let graph_y_up = shape_frame_on() && {
            let b = graph.bytes("CoordinateSystem");
            b.len() >= 12 && (0..3).map(|i| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())).eq([1, 3, 4])
        };
        let slot_uids = graph.links("LayerSlots");
        let mut ev_uids = graph.links("EventSlots");
        if ev_uids.is_empty() {
            ev_uids = graph.uints("EventSlots");
        }
        let events: Vec<(String, Vec<u32>)> = ev_uids
            .iter()
            .map(|&u| match model.object(u).filter(|o| o.kind == "CLayerGraphCompileCache_EventSlot") {
                Some(e) => (e.string("EventName").to_owned(), e.uints("LayerTargets")),
                None => (String::new(), Vec::new()),
            })
            .collect();
        let mut layers = Vec::new();
        for &su in &slot_uids {
            let Some(slot) = model.object(su) else { continue };
            let Some(cache) = slot.link("LayerCache").and_then(|u| model.object(u)).filter(|o| o.kind == "CLayerCompileCache") else { continue };
            let mut lp = build_layer(&model, cache, layers.len() as u32, bind_samplers)?;
            if graph_y_up {
                for s in &mut lp.samplers {
                    if let SamplerKind::Shape(sh) = &mut s.kind {
                        sh.y_up = true;
                    }
                }
            }
            for gid in slot.uints("EventSlots") {
                if let Some(e) = events.get(gid as usize) {
                    lp.event_externals.push((e.0.clone(), gid));
                }
            }
            layers.push(lp);
        }
        if layers.is_empty() {
            return fail(NO_LAYERS);
        }
        let mut routes = Vec::new();
        for (g, (name, targets)) in events.iter().enumerate() {
            for &t in targets {
                if (t as usize) < layers.len() {
                    routes.push(Route { channel: name.clone(), target: layers[t as usize].id, global_event: g as u32 });
                }
            }
        }
        // Collect exported attribute defaults from `CParticleAttributeDeclaration`
        // (`DefaultValueB1..B4` for bool `1..=4`, `DefaultValueI1..I4` for int `25..=28`, `DefaultValueF1..F4` /
        // `DefaultValueF3C/D/S` / `DefaultValueF4C` for float `31..=34`).
        // `CLayerCompileCacheAttrib` omits `AttrDefaultValueB4` completely (e.g. `__a_Health/Mana = true` on Health
        // Shrines) and omits `AttrDefaultValueF4`/`AttrDefaultValueI4` on 56 `__a_LightPosition` and 19
        // `__a_ObjectState` bindings across all 250 installed object `.particles`.
        // Rollback: `D2R_PVM_BOOL_DEFAULTS=0` (bools), `D2R_PVM_DECL_DEFAULTS=0` (int/float fallback).
        let bool_defaults = std::env::var_os("D2R_PVM_BOOL_DEFAULTS").is_none_or(|s| s != "0");
        let decl_defaults = std::env::var_os("D2R_PVM_DECL_DEFAULTS").is_none_or(|s| s != "0");
        let decl_first_on = decl_first() && decl_first_scope(bytes);
        let mut decl_defaults_map: std::collections::BTreeMap<String, (u32, [u32; 4])> = std::collections::BTreeMap::new();
        if bool_defaults || decl_defaults {
            for o in &model.objects {
                if o.kind != "CParticleAttributeDeclaration" {
                    continue;
                }
                // PopcornFX omits `ExportedType` when it equals the default
                // scalar float type (`31`, observed on 541 `env/`/`items/`/`overlays/` declarations
                // including `rain.particles`, `snow.particles`, and `Fade` attributes).
                let ty = u32f(o, "ExportedType").unwrap_or(BaseType_Float);
                let name = o.string("ExportedName");
                if name.is_empty() {
                    continue;
                }
                if bool_defaults && (BaseType_Bool..=BaseType_Bool4).contains(&ty) {
                    let raw = o.field("DefaultValueB1")
                        .or_else(|| o.field("DefaultValueB2"))
                        .or_else(|| o.field("DefaultValueB3"))
                        .or_else(|| o.field("DefaultValueB4"));
                    if let Some(f) = raw {
                        let mut v = [0u32; 4];
                        for (i, &byte) in f.bytes.iter().take(4).enumerate() {
                            if byte != 0 {
                                v[i] = u32::MAX;
                            }
                        }
                        decl_defaults_map.insert(format!("__a_{name}"), (ty, v));
                    }
                } else if decl_defaults && (BaseType_I32..=BaseType_Int4).contains(&ty) {
                    let raw = o.field("DefaultValueI1")
                        .or_else(|| o.field("DefaultValueI2"))
                        .or_else(|| o.field("DefaultValueI3"))
                        .or_else(|| o.field("DefaultValueI4"));
                    if let Some(f) = raw {
                        let mut v = [0u32; 4];
                        for (i, chunk) in f.bytes.chunks_exact(4).take(4).enumerate() {
                            v[i] = u32::from_le_bytes(chunk.try_into().unwrap());
                        }
                        decl_defaults_map.insert(format!("__a_{name}"), (ty, v));
                    }
                } else if decl_defaults && (BaseType_Float..=BaseType_Float4).contains(&ty) {
                    let raw = o.field("DefaultValueF1")
                        .or_else(|| o.field("DefaultValueF2"))
                        .or_else(|| o.field("DefaultValueF3"))
                        .or_else(|| o.field("DefaultValueF4"))
                        .or_else(|| o.field("DefaultValueF3C"))
                        .or_else(|| o.field("DefaultValueF3D"))
                        .or_else(|| o.field("DefaultValueF3S"))
                        .or_else(|| o.field("DefaultValueF4C"));
                    if let Some(f) = raw {
                        let mut v = [0u32; 4];
                        for (i, chunk) in f.bytes.chunks_exact(4).take(4).enumerate() {
                            v[i] = u32::from_le_bytes(chunk.try_into().unwrap());
                        }
                        decl_defaults_map.insert(format!("__a_{name}"), (ty, v));
                    }
                }
            }
        }
        // D2RSourceDefaults::install (D2R_SOURCE_INTEGER_DEFAULTS + render-field constants).
        for lp in &mut layers {
            let cache = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).unwrap();
            let mut dest = lp.attribute_defaults.clone();
            for uid in cache.links("Attribs") {
                let Some(a) = model.object(uid) else { continue };
                let Some(name) = a.field("AttrName") else { continue };
                let Some(b) = lp.binding(&name.string) else { continue };
                let ty = u32f(a, "AttrType");
                let has_cache_f4 = a.field("AttrDefaultValueF4").is_some_and(|f| f.bytes.len() >= 16);
                // The effect's own declaration default, when it has one of the bound type.
                let decl_first = decl_first_on
                    .then(|| decl_defaults_map.get(name.string.as_str()))
                    .flatten()
                    .filter(|&&(dty, _)| dty == b.native_type && ty == Some(b.native_type))
                    .map(|&(_, v)| v);
                if let Some(raw) = a.field("AttrDefaultValueI4") {
                    let cached = cached_i4_default(a, b.native_type, &raw.bytes, &model.objects, bool_defaults)?;
                    let v = decl_first.unwrap_or(cached);
                    match dest.iter_mut().find(|d| d.0 == name.string.as_str()) {
                        Some(d) => d.1 = v,
                        None => dest.push((name.string.as_str().to_owned(), v)),
                    }
                } else if has_cache_f4 && let Some(v) = decl_first {
                    match dest.iter_mut().find(|d| d.0 == name.string.as_str()) {
                        Some(d) => d.1 = v,
                        None => dest.push((name.string.as_str().to_owned(), v)),
                    }
                } else if !has_cache_f4
                    && ty == Some(b.native_type)
                    && let Some(&(dty, v)) = decl_defaults_map.get(name.string.as_str())
                    && dty == b.native_type
                {
                    match dest.iter_mut().find(|d| d.0 == name.string.as_str()) {
                        Some(d) => d.1 = v,
                        None => dest.push((name.string.as_str().to_owned(), v)),
                    }
                }
            }
            for i in 0..lp.render_field_count {
                let (name, _) = render_field(&model, cache, lp, i);
                if name.is_empty() {
                    continue;
                }
                if let Some(bits) = stored_constant(&model, cache, i)? {
                    dest.push((name, bits));
                }
            }
            lp.attribute_defaults = dest;
            derive_layout(lp);
        }
        // main.cpp 887b scans: uniform RandomSeedModifier, PrewarmMaxTickDelta/Count.
        let mut rsm: Option<u32> = None;
        let mut rsm_bad = false;
        let mut mtd: std::result::Result<Option<f32>, ()> = Ok(None);
        let mut mtc: std::result::Result<Option<u32>, ()> = Ok(None);
        for o in &model.objects {
            for f in o.fields.iter().filter(|f| f.bytes.len() == 4) {
                let v = u32::from_le_bytes(f.bytes[..4].try_into().unwrap());
                match f.name {
                    "RandomSeedModifier" => {
                        if rsm.is_some_and(|r| r != v) {
                            rsm_bad = true;
                        }
                        rsm = Some(v);
                    }
                    "PrewarmMaxTickDelta" => {
                        mtd = match mtd {
                            Ok(Some(x)) if x != f32::from_bits(v) => Err(()),
                            Err(()) => Err(()),
                            _ => Ok(Some(f32::from_bits(v))),
                        }
                    }
                    "PrewarmMaxTickCount" => {
                        mtc = match mtc {
                            Ok(Some(x)) if x != v => Err(()),
                            Err(()) => Err(()),
                            _ => Ok(Some(v)),
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut unresolved = Vec::new();
        let mut stubs = Vec::new();
        let mut probe_host = Vec::new();
        for lp in &layers {
            for p in lp.scopes() {
                for f in &p.functions {
                    let (list, n) = match &f.kind {
                        FnKind::Unported(n) => (&mut unresolved, n),
                        FnKind::ReferenceStub(n) => (&mut stubs, n),
                        FnKind::XformW2L { .. } | FnKind::DxformdtW2L => (&mut probe_host, &f.symbol),
                        _ => continue,
                    };
                    if !list.contains(n) {
                        list.push(n.clone());
                    }
                }
            }
        }
        model.strip_decoded_blobs();
        for lp in &mut layers {
            lp.attribute_defaults.shrink_to_fit();
            lp.renderers.shrink_to_fit();
            lp.samplers.shrink_to_fit();
            for p in [&mut lp.init, &mut lp.physics, &mut lp.time_fixed, &mut lp.time_varying] {
                p.instructions.shrink_to_fit();
                p.constants.shrink_to_fit();
                p.const_words.shrink_to_fit();
                p.externals.shrink_to_fit();
                p.ext_resolved.shrink_to_fit();
                p.functions.shrink_to_fit();
            }
        }
        layers.shrink_to_fit();
        routes.shrink_to_fit();
        Ok(EffectProgram { layers, routes, child_rsm: if rsm_bad { None } else { rsm }, max_tick_delta: mtd, max_tick_count: mtc, unresolved_functions: unresolved, reference_stubs: stubs, probe_host_functions: probe_host, model })
    }
    /// `isKickTarget`
    pub fn is_kick_target(&self, id: u32) -> bool {
        self.routes.iter().any(|r| r.target == id && !r.channel.is_empty())
    }
    pub(crate) fn cache(&self, layer: usize) -> &Object {
        let uid = &self.layers[layer].source_uid;
        self.model.objects.iter().find(|o| o.uid_is(uid)).unwrap()
    }
    /// The native animated-model constructor chooses the supplied object
    /// context before its General.Mesh asset lookup.
    pub fn bind_object_model(&mut self) -> Result<()> {
        let mut renderers = self.layers.iter_mut().flat_map(|layer| &mut layer.renderers)
            .filter(|renderer| renderer.model.is_some());
        let renderer = renderers.next().ok_or_else(|| crate::Error("ObjectFX model renderer absent".into()))?;
        if renderers.next().is_some() || !renderer.inputs.iter().any(|input|
            input.name == "ModelInstanceTracking.AnimatedModelInstanceIds")
        {
            return fail("expected one Original ObjectFX animated-model renderer");
        }
        renderer.model = Some(true);
        Ok(())
    }

    pub fn model(&self) -> &Model {
        &self.model
    }
    pub fn from_layers_and_model(layers: Vec<LayerProgram>, model: Model) -> Self {
        Self {
            layers,
            routes: Vec::new(),
            child_rsm: None,
            max_tick_delta: Ok(Some(0.2)),
            max_tick_count: Ok(Some(10)),
            unresolved_functions: Vec::new(),
            reference_stubs: Vec::new(),
            probe_host_functions: Vec::new(),
            model,
        }
    }

    /// Empty bound program with zero layers for unit tests and synthetic host instances.
    pub fn empty() -> Self {
        EffectProgram {
            layers: Vec::new(),
            routes: Vec::new(),
            child_rsm: None,
            max_tick_delta: Ok(None),
            max_tick_count: Ok(None),
            unresolved_functions: Vec::new(),
            reference_stubs: Vec::new(),
            probe_host_functions: Vec::new(),
            model: Model { version: (0, 0, 0), revision: 0, objects: Vec::new() },
        }
    }
}

#[cfg(test)]
mod cached_i4_tests {
    use super::super::asset::Field;
    use super::*;

    fn field(name: &'static str, kind: &'static str, bytes: &[u8], text: &str) -> Field {
        Field::new(name, kind, bytes, text, Vec::new())
    }

    #[test]
    fn renderer_input_keeps_unknown_and_missing_field_types_distinct() {
        let mut input = Object {
            uid: 1,
            kind: "CLayerCompileCacheRendererParticleInput".into(),
            fields: vec![
                field("Semantic", "uint", &106u32.to_le_bytes(), ""),
                field("IndexInStorage", "uint", &9u32.to_le_bytes(), ""),
                field("AdditionalFieldName", "string", &[], "Color.Color"),
            ],
        };
        assert_eq!(RendererInput::read(&input).additional_field_type, None);
        for id in [-1, 0, 34, 900] {
            input.fields.push(field("AdditionalFieldType", "int", &i32::to_le_bytes(id), ""));
            let v = RendererInput::read(&input);
            assert_eq!((v.semantic, v.storage, v.name.as_str(), v.additional_field_type), (106, 9, "Color.Color", Some(id)));
            input.fields.pop();
        }
    }

    fn attr(ty: u32) -> Object {
        Object {
            uid: 1,
            kind: "CLayerCompileCacheAttrib".into(),
            fields: vec![
                field("AttrType", "uint", &ty.to_le_bytes(), ""),
                field("AttrName", "string", &[], "__a_Flag"),
            ],
        }
    }

    fn declaration(value: u8) -> Object {
        Object {
            uid: 2,
            kind: "CParticleAttributeDeclaration".into(),
            fields: vec![
                field("ExportedName", "string", &[], "Flag"),
                field("ExportedType", "int", &1i32.to_le_bytes(), ""),
                field("DefaultValueB4", "bool4", &[value, 0, 0, 0], ""),
            ],
        }
    }

    #[test]
    fn cached_i4_keeps_integers_and_converts_only_verified_scalar_bools() {
        let on = 1u128.to_le_bytes();
        let mask = [u32::MAX, 0, 0, 0];
        assert_eq!(
            cached_i4_default(&attr(1), 1, &on, &[declaration(1)], true).unwrap(),
            mask
        );
        assert_eq!(
            cached_i4_default(&attr(1), 1, &on, &[declaration(1)], false).unwrap(),
            [0; 4]
        );
        assert_eq!(
            cached_i4_default(&attr(1), 1, &[0; 16], &[declaration(0)], true).unwrap(),
            [0; 4]
        );
        for ty in 25..=28 {
            assert_eq!(cached_i4_default(&attr(ty), ty, &on, &[], true).unwrap(), [1, 0, 0, 0]);
            assert_eq!(
                cached_i4_default(&attr(ty), ty, &[255; 16], &[], false).unwrap(),
                [u32::MAX; 4]
            );
        }
    }

    #[test]
    fn cached_i4_rejects_bad_types_sizes_values_and_declarations() {
        let on = 1u128.to_le_bytes();
        let decl = [declaration(1)];
        for (cache, bound) in [(25, 1), (1, 25), (25, 26), (31, 31), (0, 0), (2, 2), (4, 4)] {
            assert!(cached_i4_default(&attr(cache), bound, &on, &decl, true).is_err());
        }
        for ty in [1, 25] {
            for len in [0, 4, 15, 17, 32] {
                assert!(cached_i4_default(&attr(ty), ty, &vec![0; len], &decl, true).is_err());
            }
        }
        for word in [2u128, 0xffff_ffff, 1 << 32, 1 << 96] {
            assert!(cached_i4_default(&attr(1), 1, &word.to_le_bytes(), &decl, true).is_err());
        }
        let mut wrong_type = declaration(1);
        wrong_type.fields[1].bytes = 25i32.to_le_bytes().as_slice().into();
        let mut wrong_name = declaration(1);
        wrong_name.fields[0].string = "Other".into();
        for bad in [
            vec![],
            vec![wrong_type],
            vec![wrong_name],
            vec![declaration(0)],
            vec![declaration(1), declaration(1)],
        ] {
            assert!(cached_i4_default(&attr(1), 1, &on, &bad, false).is_err());
        }
        let mut both = attr(1);
        both.fields.push(field("AttrDefaultValueF4", "float4", &[0; 16], ""));
        assert!(cached_i4_default(&both, 1, &on, &decl, true).is_err());
    }

    #[test]
    fn cached_i4_installed_miasma_and_abyss_bind_bool_masks() {
        let game = d2r_assets::gamefiles::require();
        let enabled = std::env::var_os("D2R_PVM_BOOL_DEFAULTS").is_none_or(|s| s != "0");
        for (file, name) in [
            ("chaos_miasma/vfx_chaos_miasma_bolt_missile", "__a_EDITOR_Infinite"),
            ("chaos_miasma/vfx_chaos_miasma_bolt_chain", "__a_MissileSourceIsStatic"),
            ("chaos_abyss/vfx_chaos_abyss_hole", "__a_EDITOR_Mask"),
        ] {
            let path = format!("data/hd/vfx/particles/missiles/{file}.particles");
            let bytes = game.read(&path).unwrap();
            let effect = EffectProgram::bind(&bytes).unwrap_or_else(|e| panic!("{file}: {e}"));
            let mut found = false;
            for (i, layer) in effect.layers.iter().enumerate() {
                let Some(binding) = layer.binding(name) else { continue };
                for uid in effect.cache(i).links("Attribs") {
                    let attr = effect.model().object(uid).unwrap();
                    if attr.string("AttrName") != name || attr.field("AttrDefaultValueI4").is_none() {
                        continue;
                    }
                    found = true;
                    assert_eq!(binding.native_type, 1);
                    assert_eq!(attr.uint("AttrType"), Some(1));
                    assert_eq!(attr.bytes("AttrDefaultValueI4"), 1u128.to_le_bytes());
                    let value = layer.attribute_defaults.iter().find(|d| d.0 == name).unwrap().1;
                    assert_eq!(value, [if enabled { u32::MAX } else { 0 }, 0, 0, 0], "{file} layer {i}");
                }
            }
            assert!(found, "missing bound I4 bool {name} in {file}");
        }
    }
}

#[cfg(test)]
#[path = "duration_tests.rs"]
mod duration_tests;
