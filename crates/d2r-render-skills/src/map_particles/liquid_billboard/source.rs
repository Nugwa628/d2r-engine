use super::{MATERIAL_BYTES, STREAM_BYTES, STREAM_BYTES_DISSOLVE, STREAM_BYTES_MAX, STREAM_BYTES_UV, bad};
use crate::{Result, need};
use d2r_assets::{shader_container::ShaderResource, source::AssetSource, texture::Texture};
use d2r_particles::pvm::EffectProgram;
use d2r_shader_iridia::{
    PreparedGraphics, SourceIdentity, SourceShader, Stage,
    resource_contract::{BufferView, ResourceContractKind as K},
    stage_link::{DRAW_REVISION, DrawContract},
};

pub const PROGRAM: &str = "data/hd/vfx/particles/character/enemy/duriel/duriel_death_gush.particles";
pub const VS_PATH: &str = "data/hd/shaders/vs_popcorn_liquid_v.bin";
pub const PS_PATH: &str = "data/hd/shaders/ps_popcorn_liquid_billboard_p.bin";
/// The liquid ribbon family (`packaging::LIQUID_RIBBON_FAMILY`).
pub const RIBBON_FAMILY: &str = "vfx/materials/Diablo_Liquid_Ribbon.pkma";
const PROFILE: &str = "duriel-death/liquid-billboard-0";
// Only these two plane renderers and these exact installed shader permutations have been checked.
const VINE_DEATH_PROGRAM: &str =
    "data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles";
const BAAL_MOUTHFLUIDS_PROGRAM: &str =
    "data/hd/vfx/particles/character/enemy/baalcrab/baal_mouthfluids.particles";
pub(super) const MAGGOT_SPIT_PROGRAM: &str =
    "data/hd/vfx/particles/missiles/sand_maggot_goo_spit/sand_maggot_goo_spit.particles";
const DISSOLVE_VS: &str = "2800ccefd5ddf98cb24a2becdfc2931f11b23437905334f4699b0fed992f412f";
const DISSOLVE_PS: &str = "554917329a0cb9b2be24196f3a9916291977cf1c7f4bd0585ce6d7009ef6aa06";
const TEXTURE_PROPERTIES: [&str; 4] = [
    "Liquid.LiquidBase",
    "Liquid.LiquidMask",
    "Liquid.NormalMap",
    "Liquid.SpeckleMap",
];

/// liquid: the light-grid ABI of the prepared PS contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightAbi {
    /// Bestiary: one packed light cell (t4 one word, t5 one 1024-byte row).
    OneCell,
    /// Map scene: the shared lit particle grid of particle_gpu (`shader_caller` tile counts, perf tiles).
    Scene,
}

/// liquid: the feature properties of `Diablo_Liquid.pkma` read for the shader request, and the symbol each
/// enables. SOURCE: the original reader turns
/// `UVDistortion` into request option 5 (UV_DISTORTION); the other rows follow the same feature-name convention
/// as the Uber reader and are checked against the original reader on every installed renderer (CPU census).
pub const FEATURES: [(&str, &str); 4] = [
    ("UVDistortion", "UV_DISTORTION"),
    ("GradientRemap", "GRADIENT_REMAP"),
    ("AlphaRemap", "ALPHA_REMAP"),
    ("LiquidColorMap", "LIQUID_COLOR_MAP"),
];

/// Keep the opt-in for the audited planes separate from the common billboard requests.
pub(super) fn billboard_supported(on: &[&str], audited_plane: bool) -> bool {
    matches!(on, [] | ["UV_DISTORTION"]) || (audited_plane && on == ["UV_DISTORTION", "ALPHA_REMAP"])
}

pub struct LiquidSources {
    pub shaders: [SourceIdentity; 2],
    /// Texture-vector slots 0..3 (t10..t13: base, mask, normal, speckle) and, for the UV_DISTORTION request, slot 6
    /// (t16: UVDistortion.MaskDistort). ALPHA_REMAP adds slot 8 (t18: AlphaRemap.AlphaMap).
    pub textures: Vec<(String, Texture)>,
    pub prepared: PreparedGraphics,
    pub(super) material: [u32; MATERIAL_BYTES / 4],
    /// liquid: authored `General.BillboardingMode` (0 screen aligned, 2 Duriel, 3 monster sprays, 5 plane aligned).
    pub mode: u32,
    /// Mode 5 only: `General.EnableSize2D` (the quad takes the Size2D half extents instead of the scalar Size).
    pub size2d: bool,
    /// liquid: (layer, renderer) of the source renderer.
    pub at: (usize, usize),
    /// liquid: the renderer enables UVDistortion (request option 5 = UV_DISTORTION).
    pub uv: bool,
    /// The PS texture register of each entry of `textures` (t10..t13, then t16 / t14 / t18).
    pub registers: Vec<u32>,
    /// The request of a `Diablo_Liquid_Ribbon.pkma` renderer (None: a liquid billboard).
    pub ribbon: Option<super::ribbon::RibbonRequest>,
    /// True when `AlphaRemap.Sample` low byte is 1 (WRAP); false selects CLAMP (default 0).
    pub alpha_remap_wrap: bool,
}

/// Source material constants after the current graphics settings are applied.
pub struct LiquidMaterial(pub(super) [u32; MATERIAL_BYTES / 4], pub(super) u32, pub(super) bool);

impl LiquidMaterial {
    /// liquid: the 296-byte material words (CB4 prefix and the VS camera tail).
    pub fn words(&self) -> &[u32; MATERIAL_BYTES / 4] {
        &self.0
    }
    /// liquid: the authored billboarding mode (0, 2, 3 or 5).
    pub fn mode(&self) -> u32 {
        self.1
    }
}

pub(super) fn quality_mip_bias(
    authored: f32,
    draw_resolution: u32,
    transparency_quality: u32,
    effective_aa: u32,
) -> Result<f32> {
    need(
        draw_resolution <= 2 && (3..=5).contains(&transparency_quality) && effective_aa <= 3,
        "liquid draw resolution, transparency quality or AA outside the original range",
    )?;
    let reduction = (draw_resolution as i32 - transparency_quality as i32 + 3).clamp(0, 2);
    Ok(authored - reduction as f32 - if effective_aa == 3 { 0.5 } else { 0. })
}

/// Whether a liquid source of DrawResolution class `draw_resolution` draws on the full-resolution level under
/// Transparency Quality `transparency_quality` (stored 3..5); a reduced level is refused (UNRESOLVED here).
pub(super) fn full_resolution_level(draw_resolution: u32, transparency_quality: u8) -> Result<()> {
    let level = d2r_quality::transparency::Tier::from_stored(transparency_quality).level(draw_resolution);
    need(level == 0, &format!("liquid receiver requires a full-resolution draw (DrawResolution {draw_resolution} draws on level {level} at Transparency Quality {transparency_quality})"))
}

fn shader(source: &mut dyn AssetSource, path: &str, stage: Stage, digest: &str) -> Result<SourceShader> {
    shader_for(source, path, stage, &[], Some(digest)).map(|(s, _)| s)
}

/// liquid: the permutation of `path` with `on` symbols at 1 and every other symbol at 0. With `digest`, the
/// selected slice must match it (the observed Duriel stage hashes); else the installed slice is taken as selected.
fn shader_for(source: &mut dyn AssetSource, path: &str, stage: Stage, on: &[&str], digest: Option<&str>) -> Result<(SourceShader, u32)> {
    let asset = source.read(path)?;
    let bytes = asset.bytes();
    let resource = ShaderResource::parse(bytes)?;
    let options: Vec<_> = resource.symbols.iter().map(|s| (s.name.as_str(), if on.contains(&s.name.as_str()) { "1" } else { "0" })).collect();
    for name in on {
        need(resource.symbols.iter().any(|s| s.name == *name), &format!("liquid {path}: no symbol {name}"))?;
    }
    let key = resource.key(&options)?;
    need(digest.is_none() || key == 0, "Duriel liquid shader request requires permutation zero")?;
    let code = resource.dxbc(key)?;
    let digest = match digest {
        Some(d) => d.to_owned(),
        None => sha256_hex(code),
    };
    let id = SourceIdentity {
        path: path.into(),
        resource_sha256: asset.sha256_hex(),
        resource_bytes: bytes.len() as u64,
        offset: (code.as_ptr() as usize - bytes.as_ptr() as usize) as u64,
        byte_count: code.len() as u64,
        dxbc_sha256: digest,
        stage,
    };
    // Check the original selected slice against its independently observed stage hash.
    d2r_shader_iridia::SourceShader::from_authenticated_slice(id, code.into()).map_err(bad).map(|s| (s, key))
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Sampler table index for particle register `s9` from `AlphaRemap.Sample`:
/// low byte 1 selects WRAP (`table[0]`), any other value (including default 0) selects CLAMP (`table[1]`).
pub(super) fn alpha_remap_sampler_index(sample_word: u32) -> usize {
    if sample_word & 0xff == 1 { 0 } else { 1 }
}

impl LiquidSources {
    pub(in crate::map_particles) fn dissolve_plane(&self) -> bool {
        self.ribbon.is_none() && self.material[24] != 0
    }

    /// Original particle sampler table index for `s9` (`0` = linear/aniso WRAP, `1` = linear/aniso CLAMP).
    pub fn alpha_remap_sampler_index(&self) -> usize {
        if self.alpha_remap_wrap { 0 } else { 1 }
    }

    /// Apply live effective AA and Transparency Quality without reloading a single asset.
    pub fn material_for_frame(&self, transparency_quality: u32, effective_aa: u32) -> Result<LiquidMaterial> {
        let mut words = self.material;
        words[25] =
            quality_mip_bias(f32::from_bits(words[25]), words[26], transparency_quality, effective_aa)?.to_bits();
        Ok(LiquidMaterial(words, self.mode, self.uv))
    }

    /// For a full-resolution source all three supported transparency settings yield exactly
    /// the same bias. This receiver needs only the active AA setting in that case.
    pub fn full_resolution_material(&self, effective_aa: u32) -> Result<LiquidMaterial> {
        need(self.material[26] == 0, "liquid receiver requires a full-resolution source")?;
        self.material_for_frame(3, effective_aa)
    }

    /// The material under Transparency Quality `transparency_quality` (stored 3..5) when this source draws at
    /// full resolution there: its DrawResolution class maps to level 0 (`d2r_quality::transparency`), which
    /// at Ultra holds for every class. A source on a reduced level draws in the transp level targets, which
    /// this receiver does not feed: refused.
    pub fn full_resolution_material_at(&self, transparency_quality: u8, effective_aa: u32) -> Result<LiquidMaterial> {
        full_resolution_level(self.material[26], transparency_quality)?;
        self.material_for_frame(u32::from(transparency_quality.clamp(3, 5)), effective_aa)
    }

    /// Read the original renderer, texture blocks and stage-specific containers once for all uses.
    pub fn load(source: &mut dyn AssetSource) -> Result<Self> {
        Self::load_renderer(source, PROGRAM, 2, 0, LightAbi::OneCell)
    }

    /// liquid: the original receiver inputs of liquid renderer (`layer`, `renderer`) of `program`: the Duriel
    /// adapter's reader and material writer, generalized over the installed renderers whose request the original
    /// reader settles. Refused
    /// (UNRESOLVED, nothing drawn) for a feature, billboarding mode or transparency type outside that set.
    pub fn load_renderer(source: &mut dyn AssetSource, program_path: &str, layer: usize, renderer_index: usize, abi: LightAbi) -> Result<Self> {
        Self::load_request(source, program_path, layer, renderer_index, abi, false)
    }

    /// Opt in only for the two verified scalar, screen-aligned color-map
    /// billboards. Keep the general cast path on its existing input contracts.
    pub fn load_screen_color(source: &mut dyn AssetSource, program_path: &str, layer: usize) -> Result<Self> {
        Self::load_request(source, program_path, layer, 0, LightAbi::OneCell, true)
    }

    fn load_request(source: &mut dyn AssetSource, program_path: &str, layer: usize, renderer_index: usize,
        abi: LightAbi, screen_color: bool) -> Result<Self>
    {
        let bytes = source.read(program_path)?;
        if screen_color {
            need(
                matches!((layer, renderer_index), (3 | 5, 0))
                    && program_path.eq_ignore_ascii_case(BAAL_MOUTHFLUIDS_PROGRAM),
                "unverified screen liquid request",
            )?;
        }
        let duriel = program_path.eq_ignore_ascii_case(PROGRAM);
        let program = EffectProgram::bind(bytes.bytes()).map_err(bad)?;
        let model = program.model();
        let uid = program.layers.get(layer).map(|l| l.source_uid.clone()).ok_or_else(|| bad(format!("liquid L{layer}")))?;
        let cache = model
            .objects
            .iter()
            .find(|obj| obj.uid_is(&uid))
            .ok_or_else(|| bad(format!("liquid L{layer} cache")))?;
        let renderer = cache
            .links("Renderers")
            .get(renderer_index)
            .and_then(|uid| model.object(*uid))
            .ok_or_else(|| bad(format!("liquid R{renderer_index}")))?;
        // The ribbon family builds the same liquid material class (factory prefix `Diablo_Liquid`).
        let ribbon = renderer.string("FeatureSetPath") == RIBBON_FAMILY;
        need(
            ribbon || renderer.string("FeatureSetPath") == "vfx/materials/Diablo_Liquid.pkma",
            "liquid material",
        )?;
        let properties: std::collections::BTreeMap<_, _> = renderer
            .links("Properties")
            .into_iter()
            .filter_map(|uid| model.object(uid))
            .map(|prop| (prop.string("PropertyName"), prop))
            .collect();
        let property = |name: &str| {
            properties
                .get(name)
                .copied()
                .ok_or_else(|| bad(format!("missing {name}")))
        };
        let word = |name: &str| -> u32 {
            properties.get(name).map(|p| p.bytes("PropertyValueNumeric")).and_then(|b| b.get(..4)).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()))
        };
        let mode = word("General.BillboardingMode");
        // The spit droplets are screen aligned, but use the scene grid and a
        // distortion mask, not the one-cell color-map material.
        let screen_uv = abi == LightAbi::Scene && !ribbon && mode == 0
            && (layer, renderer_index) == (9, 0) && program_path.eq_ignore_ascii_case(MAGGOT_SPIT_PROGRAM);
        if ribbon {
            // Ribbon geometry with the node chain of the Uber ribbon node path (modes 0, 1, 2).
            need(word("GeometryRibbon") != 0, "liquid ribbon renderer without ribbon geometry")?;
            need(mode <= 2, &format!("liquid ribbon billboarding mode {mode}: UNRESOLVED (ribbon modes 0, 1, 2)"))?;
        } else {
            // liquid: billboard geometry with an expansion ported from the native billboarder (modes 2, 3 and 5).
            need(word("GeometryBillboard") != 0, "liquid renderer without billboard geometry: UNRESOLVED (receiver ports billboards)")?;
            need(matches!(mode, 2 | 3 | 5) || screen_uv || (screen_color && mode == 0), &format!("liquid billboarding mode {mode}: UNRESOLVED (unsupported billboard request)"))?;
        }
        let size2d = !ribbon && mode == 5 && word("General.EnableSize2D") != 0;
        // The common Type conversion is ported for Transparent.Type 2 (native material mode 3) only.
        need(word("Transparent.Type") == 2, &format!("liquid Transparent.Type {}: UNRESOLVED (receiver ports type 2)", word("Transparent.Type")))?;
        let mut on: Vec<&str> = FEATURES.iter().filter(|(p, _)| word(p) != 0).map(|(_, s)| *s).collect();
        if screen_uv {
            need(on == ["UV_DISTORTION"] && word("General.EnableSize2D") == 0 && word("NormalBend") == 0
                && word("CorrectDeformation") == 0 && word("Liquid.LiquidBaseOp") == 0,
                "unexpected screen distortion liquid flags")?;
        }
        if duriel {
            need(!ribbon && mode == 2 && on.is_empty(), "unexpected Duriel death gush renderer flags")?;
        }
        if screen_color {
            need(!ribbon && mode == 0 && on == ["LIQUID_COLOR_MAP"] && word("General.EnableSize2D") == 0
                && word("NormalBend") == 0 && word("LiquidColorMap.ColorMapOp") == 0
                && word("LiquidColorMap.ColorMapInvert") == 0, "unexpected screen liquid flags")?;
        }
        if ribbon && super::super::liquid::ribbon_diag("noremap") {
            on.retain(|s| *s != "ALPHA_REMAP"); // DIAGNOSTIC ONLY
        }
        // The installed vine planes use the dissolve branch only. Keep other combined requests withheld.
        let uv = on.contains(&"UV_DISTORTION");
        let (alpha_remap, color_map) = (on.contains(&"ALPHA_REMAP"), on.contains(&"LIQUID_COLOR_MAP"));
        let dissolve_plane = !ribbon && alpha_remap;
        if ribbon {
            // The ribbon requests (UV_DISTORTION, ALPHA_REMAP, LIQUID_COLOR_MAP in any combination;
            // stream words and texture slots read from the original VS / PS permutations). GRADIENT_REMAP: UNRESOLVED.
            need(!on.contains(&"GRADIENT_REMAP"), &format!("liquid ribbon features {on:?}: UNRESOLVED (GRADIENT_REMAP not ported)"))?;
        } else {
            let audited_plane = dissolve_plane
                && matches!((layer, renderer_index), (8 | 9, 0))
                && mode == 5
                && !size2d
                && word("AlphaRemap.Dissolve") != 0
                && word("AlphaRemap.Sample") == 0
                && program_path.eq_ignore_ascii_case(VINE_DEATH_PROGRAM);
            need(
                screen_color || billboard_supported(&on, audited_plane),
                &format!(
                    "liquid features {on:?}: UNRESOLVED (unsupported billboard request at {layer}/{renderer_index})"
                ),
            )?;
        }
        need(word("BackfaceCulling") == 0, "liquid BackfaceCulling: UNRESOLVED (receiver draws without culling)")?;
        let mut textures = Vec::new();
        let mut registers = Vec::new();
        // The original texture vector: base, mask, normal, speckle (slots 0..3 = t10..t13), slot 4 = t14
        // LiquidColorMap.ColorMap, slot 6 = t16 UVDistortion.MaskDistort, slot 8 = t18 AlphaRemap.AlphaMap (the
        // registers each permutation declares).
        let extra: [(bool, &str, u32); 3] = [(uv, "UVDistortion.MaskDistort", 16), (color_map, "LiquidColorMap.ColorMap", 14), (alpha_remap, "AlphaRemap.AlphaMap", 18)];
        let names = TEXTURE_PROPERTIES.iter().zip(10..).map(|(n, r)| (*n, r)).chain(extra.iter().filter(|e| e.0).map(|e| (e.1, e.2)));
        for (name, register) in names {
            let path: String = if ribbon && name == "Liquid.LiquidMask" && super::super::liquid::ribbon_diag("nomask") {
                "data/hd/vfx/textures/default/White.texture".to_owned() // DIAGNOSTIC ONLY
            } else {
                property(name)?.string("PropertyValueStr").to_string()
            };
            let path = path.as_str();
            let texture = d2r_assets::texture::read_texture(source.read(path)?.bytes())?;
            texture.source_view_format()?;
            textures.push((path.to_owned(), texture));
            registers.push(register);
        }
        let headlight = property("Liquid.HeadlightContribution")?.bytes("PropertyValueNumeric");
        let mut material = [0; MATERIAL_BYTES / 4];
        material[1] = 3; // Transparent.Type 2 becomes native material mode 3.
        material[23] = 3;
        // liquid: the original writer stores NormalWrap.WrapFactor's first word at word 22 (0 when the property is
        // absent; original-writer control over all 310 installed liquid renderers).
        material[22] = word("NormalWrap.WrapFactor");
        // liquid: word 8 = Liquid.LiquidBaseInvert as 0/1 (original-writer control: the stored bool word
        // 0xFFFFFFFF is written as 1; checked on every loaded renderer by the census comparison).
        material[8] = u32::from(word("Liquid.LiquidBaseInvert") != 0);
        // PS key 10 uses the dissolve UVs and cursor.x for t18/s9 only with word 24 set.
        if dissolve_plane {
            material[24] = 1;
        }
        if ribbon {
            // vfx-ribbons HYPOTHESIS (name pattern; the original writer of these words was not run): word 24 =
            // AlphaRemap.Dissolve as 0/1 (the PS dissolve branch `if_nz cb4[6].x`, the Uber writer's word 24), words
            // 5 / 9 = LiquidColorMap.ColorMapOp / ColorMapInvert (read beside the LiquidBaseOp / LiquidBaseInvert
            // words 4 / 8 as cb4[1].y / cb4[2].y). Every installed ribbon renderer leaves Op / Invert unset (0).
            material[24] = u32::from(alpha_remap && word("AlphaRemap.Dissolve") != 0);
            material[5] = if color_map { word("LiquidColorMap.ColorMapOp") } else { 0 };
            material[9] = u32::from(color_map && word("LiquidColorMap.ColorMapInvert") != 0);
        }
        // The source explicitly declares General.MipBias with its implicit zero numeric value.
        let raw_bias = property("General.MipBias")?.bytes("PropertyValueNumeric");
        if !raw_bias.is_empty() {
            material[25] = super::super::u32_at(raw_bias, 0)?;
        }
        // The original common reader gets this value from the field's stored constant,
        // even though the VM also binds an external with this field name.
        let input = program.layers[layer].renderers.get(renderer_index).ok_or_else(|| bad("liquid renderer inputs"))?
            .inputs
            .iter()
            // liquid: semantics are the renderer's input ordinals (111 for the base request, 115 after the four
            // UVDistortion inputs), so the field is found by its name.
            .find(|i| i.name == "General.DrawResolution")
            .ok_or_else(|| bad("liquid draw resolution input"))?;
        let field = cache
            .links("Fields")
            .get(input.storage as usize)
            .and_then(|uid| model.object(*uid))
            .ok_or_else(|| bad("liquid draw resolution field"))?;
        need(
            field.uint("FieldType") == Some(25) && field.uint("FieldStorageSize") == Some(4),
            "liquid draw resolution int field",
        )?;
        // These two flags-5 fields omit slot zero, as in pvm::bind::stored_constant.
        // An explicit negative or malformed slot must never fall back to zero.
        let slot =
            if dissolve_plane && field.uint("FieldFlags") == Some(5) && field.field("FieldConstantSlot").is_none() {
                0
            } else {
                field
                    .int("FieldConstantSlot")
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| bad("liquid draw resolution constant slot"))?
            };
        material[26] = super::super::u32_at(cache.bytes("ConstantData"), 4 + slot * 32)?;
        need(material[26] <= 2, "unsupported liquid draw resolution constant")?;
        material[34] = super::super::u32_at(headlight, 0)?;
        material[35] = super::super::u32_at(headlight, 4)?;

        let (vs, ps) = if duriel {
            (
                shader(source, VS_PATH, Stage::Vertex, "ce8dac711ade558920f53473979ff135e2980e7c56a898f631a3008f82c6d472")?,
                shader(source, PS_PATH, Stage::Fragment, "cee8de6f7e4f3360440891e57351b32a3ae73507034e9cd2d5a7850489612942")?,
            )
        } else {
            // CorrectDeformation selects UV_MODE 1 (the Uber ribbon pair rule, `ribbon_source`).
            let mut on = on.clone();
            if ribbon && word("CorrectDeformation") != 0 {
                on.push("UV_MODE");
            }
            (shader_for(source, VS_PATH, Stage::Vertex, &on, None)?.0, shader_for(source, PS_PATH, Stage::Fragment, &on, None)?.0)
        };
        if dissolve_plane {
            need(
                vs.identity().dxbc_sha256 == DISSOLVE_VS && ps.identity().dxbc_sha256 == DISSOLVE_PS,
                "liquid dissolve billboard: unrecognized shader pair",
            )?;
        }
        if screen_color {
            need(vs.identity().dxbc_sha256 == "67be05ce5bee6d7034f9486cc835e5e97cbf99692af9f050332fad987b265f7c"
                && ps.identity().dxbc_sha256 == "a5dcf8568fa9c832b7a6cf9a0705306d8afcfc8ed04790c0cb2e627e21294046",
                "unrecognized screen liquid shader pair")?;
        }
        let ribbon_request = ribbon.then(|| {
            let numbers: std::collections::BTreeMap<String, u32> = properties.keys().map(|k| (k.to_string(), word(k))).collect();
            super::ribbon::RibbonRequest {
                mode,
                uv_mode: word("CorrectDeformation") != 0,
                flags: crate::map_particles::enchant::ribbon_flags(&numbers),
                uv,
                alpha_remap,
                color_map,
            }
        });
        // The color-map transform uses the last float4 array of the shared stream.
        let stream_bytes = if ribbon || screen_color {
            STREAM_BYTES_MAX
        } else if dissolve_plane {
            STREAM_BYTES_DISSOLVE
        } else if uv {
            STREAM_BYTES_UV
        } else {
            STREAM_BYTES
        };
        let mut cv = super::super::particle_gpu::shader_caller(&vs)?;
        let mut cp = super::super::particle_gpu::shader_caller(&ps)?;
        let raw = cv
            .resources
            .iter_mut()
            .find(|r| matches!(r.resource, K::RawBuffer { .. }) && r.register == 4)
            .ok_or_else(|| bad("missing original VS raw t4"))?;
        raw.resource = K::RawBuffer {
            view: BufferView {
                source_first_element: 0,
                source_num_elements: (stream_bytes / 4) as u64,
                source_stride_bytes: 4,
                source_resource_bytes: stream_bytes as u64,
            },
        };
        // Bestiary supplies one actual Grid26 cell. Keep the complete 1024-byte t5 row.
        // liquid: the map scene binds its shared tiled grid with the shader_caller tile counts unchanged.
        for r in cp.resources.iter_mut().filter(|_| abi == LightAbi::OneCell) {
            if let K::StructuredBuffer { stride_bytes, view } = &mut r.resource {
                need(
                    matches!((r.register, *stride_bytes), (4, 4) | (5, 1024)),
                    "liquid light grid ABI",
                )?;
                view.source_num_elements = 1;
                view.source_resource_bytes = view.source_stride_bytes;
            }
        }
        let draw = DrawContract {
            revision: DRAW_REVISION.into(),
            topology: "triangle-list".into(),
            base_group: 0,
            base_binding: 127,
        };
        let target = crate::background_iridia::background_target();
        let dir = super::super::pair_cache::current();
        let profile = match abi {
            LightAbi::OneCell => PROFILE,
            LightAbi::Scene => "liquid/scene-grid",
        };
        let cache = super::super::pair_cache::entry(dir.as_deref(), profile, &vs, &ps, &cv, &cp, &draw, &target);
        let prepared = match cache.as_ref().and_then(|entry| entry.load(profile, &vs, &ps)) {
            Some(p) => p,
            None => {
                let p = d2r_shader_iridia::prepare_controlled_graphics(
                    profile, &vs, &ps, &cv, &cp, &draw, &target, None,
                )
                .map_err(bad)?;
                p.validate_for_profile(profile, vs.identity(), ps.identity())
                    .map_err(bad)?;
                if let Some(entry) = cache {
                    entry.store(&p);
                }
                p
            }
        };
        Ok(Self {
            shaders: [vs.identity().clone(), ps.identity().clone()],
            prepared,
            material,
            mode,
            size2d,
            at: (layer, renderer_index),
            uv: uv,
            textures,
            registers,
            ribbon: ribbon_request,
            alpha_remap_wrap: alpha_remap_sampler_index(word("AlphaRemap.Sample")) == 0,
        })
    }
}
