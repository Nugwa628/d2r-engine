//! diablo D4 (monfx decal plan): the terrain DECAL RECEIVER. The original Terrain PS re-projected with t39
//! and the decal arrays t30 / t31 / t32 physical (`terrain_scene::decal`), drawn in place of the 895 shadow
//! receiver when decals are ON and the frame packs at least one decal (D > 0).
//!
//! The terrain PS runs the decal loop only when `cb2[20].x & 16` is nonzero. It visits the `t4 & 63` decal
//! entries of the pixel's light bin. Record i occupies 7 float4 values at t8 base 7i (`map_lights::pack_decals`).
//! The loop samples the three arrays with `sample_d` through s1.
//! With bit 16 clear or D == 0 the program reads nothing more than the 895 receiver, so D == 0 keeps the 895
//! pipeline and pays nothing (HOST POLICY: no extra pipeline switch, no arrays allocated).
//! Group 3 = 895's (t39 depth array 0, s3 1, s6 comparison 2) + t30 3, t31 4, t32 5 (float 2D arrays) + the
//! receiver's own light grid t4 6, t5 7, t8 8 (the shared grid keeps D == 0: Foliage23 seals the low 6 count bits to
//! zero, and every other consumer binds the shared buffers). Groups 0..2 are the 878 terrain layouts unchanged, so
//! the 878 window bind groups serve both pipelines (this program does not read their t4 / t5 / t8 entries).
//! The receiver is lazy. `D2R_DECALS=0` disables it.
use crate::{Error, Result, need};
use std::path::Path;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(s.to_string())
}

/// Byte offset of the PS `cb2[20].x` flag word inside the 878 terrain bank (same word `check_flags` reads).
pub const BANK_FLAG_OFFSET: usize = 16 * 1536 + 320;
/// SOURCE: bit 16 gates the decal loop.
pub const DECAL_FLAG: u32 = 16;
/// Group-3 bindings of t30 / t31 / t32 (translator `decal::DECAL_BINDINGS`).
pub const DECAL_BINDINGS: [u32; 3] = [3, 4, 5];
/// Group-3 bindings of the receiver's t4 / t5 / t8 (translator `decal::DECAL_GRID_BINDINGS`).
pub const DECAL_GRID_BINDINGS: [u32; 3] = [6, 7, 8];
/// Extents of the receiver's grid: the perf tiled t4 / t5 and t8 with room for 63 decal records.
pub const DECAL_GRID_BYTES: [u64; 3] = [crate::map_lights::TILED_T4_BYTES, crate::map_lights::TILED_T5_BYTES, crate::map_lights::T8_BYTES_DECALS];

/// The resident-terrain route can be disabled independently of the particle producer.
pub fn decals_enabled() -> bool {
    std::env::var_os("D2R_DECALS").is_none_or(|v| v != "0")
}

/// The paired-frame proof changes this bit alone. Both arms prepare and bind the same receiver.
pub fn bank_bit() -> bool {
    std::env::var_os("D2R_DECAL_BANK16").is_none_or(|v| v != "0")
}

/// Sets / clears the decal gate in a staged terrain bank. Called only for banks drawn with the decal receiver; the
/// 878 setter leaves the bit off (its `check_flags` stays the guard for the 878 and 895 pipelines).
pub fn set_decal_flag(bank: &mut [u8], on: bool) -> Result<()> {
    need(bank.len() >= BANK_FLAG_OFFSET + 4, "terrain bank holds the cb2 flag word")?;
    let at = BANK_FLAG_OFFSET..BANK_FLAG_OFFSET + 4;
    let mut w = u32::from_le_bytes(bank[at.clone()].try_into().unwrap());
    if on {
        w |= DECAL_FLAG;
    } else {
        w &= !DECAL_FLAG;
    }
    bank[at].copy_from_slice(&w.to_le_bytes());
    Ok(())
}

/// Re-projected terrain decal receiver program (CPU).
pub struct TerrainDecalProgram {
    pub pixel_wgsl: String,
    pub receipt: serde_json::Value,
}
impl TerrainDecalProgram {
    pub fn prepare(root: &Path, shadow: bool) -> Result<Self> {
        use d2r_iridia_terrain::terrain_iridia as terrain_backend;
        let source_root = d2r_assets::gamefiles::root_or(root.join("artifacts/synchronous-water/native08/source"));
        let sources = terrain_backend::Sources::load(|p| Ok(d2r_assets::gamefiles::read_under(&source_root, p)?))?;
        let p = if crate::map_terrain::witness_check() {
            let witness = terrain_backend::terrain_scene::load_manifest(&sources, &root.join(crate::map_terrain::TERRAIN_SCENE_WITNESS))?;
            terrain_backend::terrain_scene::decal::prepare_decal_pixel(&sources, &witness, shadow)?
        } else {
            terrain_backend::terrain_scene::decal::prepare_decal_pixel_from_sources(&sources, shadow)?
        };
        need(p.source_math_control_preserved && !p.physical_null_substitutes && !p.current_world_or_gpu_authority, "decal pixel authority")?;
        need(p.projection["physical_decal_samples"].as_u64() == Some(8) && p.projection["physical_t39_samples"].as_u64() == Some(if shadow { 50 } else { 0 }), "decal receiver keeps the 8 decal and 50 t39 samples")?;
        let receipt = serde_json::json!({"revision": p.revision, "preparation_key": p.preparation_key, "wgsl_sha256": p.wgsl_sha256,
            "physical_t39_samples": p.projection["physical_t39_samples"], "physical_decal_samples": p.projection["physical_decal_samples"],
            "projected_sites": p.projection["sites"].as_array().map(|a| a.len()), "pixel_route": crate::map_terrain::pixel_route()});
        Ok(Self { pixel_wgsl: p.wgsl, receipt })
    }
}

/// decal-receiver 1211 GPU PROBE (DIAGNOSTIC, off by default): `D2R_DECAL_PROBE=stages|local` rewrites the
/// receiver PS colour output to show where the decal loop of each pixel stops. `stages`: red = the bin's decal
/// count (`t4 & 63`) is non-zero, green = the bank gate (`cb2[20].x & 16`) is set, blue = some record has the
/// pixel inside its unit box. `local`: red / green / blue = |x| / |y| / |z| <= 0.5 of the record nearest to
/// containing the pixel. `alpha`: red = raw alpha sample, green = alpha after the fades and the angle window,
/// blue = accumulated coverage (all maxima over the loop). Any missing anchor leaves the program unchanged (logged).
fn probe(wgsl: &str) -> String {
    let Ok(mode) = std::env::var("D2R_DECAL_PROBE") else { return wgsl.to_owned() };
    match probe_rewrite(wgsl, &mode) {
        Ok(out) => { eprintln!("decal-receiver 1211 PROBE {mode}: receiver PS colour replaced"); out }
        Err(e) => { eprintln!("decal-receiver 1211 PROBE {mode} not applied: {e}"); wgsl.to_owned() }
    }
}

fn probe_rewrite(wgsl: &str, mode: &str) -> std::result::Result<String, String> {
    fn line_of(s: &str, needle: &str) -> std::result::Result<(usize, usize), String> {
        let at = s.find(needle).ok_or_else(|| format!("anchor {needle:?} missing"))?;
        if s[at + needle.len()..].contains(needle) { return Err(format!("anchor {needle:?} not unique")); }
        let start = s[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = s[at..].find('\n').map_or(s.len(), |i| at + i);
        Ok((start, end))
    }
    fn lhs(line: &str) -> std::result::Result<String, String> {
        let t = line.trim().trim_start_matches("let ");
        t.split(" = ").next().map(str::to_owned).ok_or_else(|| format!("no assignment in {line:?}"))
    }
    let mut s = wgsl.to_owned();
    let mut inserts: Vec<(usize, String)> = Vec::new();
    let (_, e) = line_of(&s, " & 63u);")?;
    let count = lhs(&s[..e][s[..e].rfind('\n').map_or(0, |i| i + 1)..])?;
    inserts.push((e, format!("\n    dbg.x = f32({count});")));
    let (b, e) = line_of(&s, "& vec2<u32>(16u, 2u));")?;
    let gate = lhs(&s[b..e])?;
    inserts.push((e, format!("\n    dbg.y = select(0f, 1f, {gate}.x != 0u);")));
    let needle = "(vec3<f32>(0.5f, 0.5f, 0.5f) >= abs(bitcast<vec3<f32>>(";
    let (b, e) = line_of(&s, needle)?;
    let line = s[b..e].to_owned();
    let inside = lhs(&line)?;
    let at = line.find(needle).unwrap() + needle.len();
    let local = line[at..].split('.').next().ok_or("no local operand")?.to_owned();
    inserts.push((e, format!("\n    {{ let l1211 = abs(bitcast<vec3<f32>>({local}.xyz)); let m1211 = max(l1211.x, max(l1211.y, l1211.z)); \
        dbg.z = max(dbg.z, select(0f, 1f, all({inside} != vec3(0u)))); \
        if (m1211 < dbg.w) {{ dbg.w = m1211; dbgl = l1211; }} }}")));
    // Alpha after the fades and the angle window (before the flag branches), and the accumulated coverage.
    let (b, _) = line_of(&s, "& vec4<u32>(64u, 8u, 16u, 32u));")?;
    inserts.push((b, "    dbga.y = max(dbga.y, bitcast<f32>(r11_.z));\n".to_owned()));
    let (b, e) = line_of(&s, ">= 1f));")?;
    let acc = s[b..e].split("bitcast<f32>(").nth(1).and_then(|t| t.split(')').next()).ok_or("coverage operand")?.to_owned();
    inserts.push((e, format!("\n    dbga.z = max(dbga.z, bitcast<f32>({acc}));")));
    let sample = "textureSampleGrad(t32_, s1_, ";
    let at = s.find(sample).ok_or("alpha sample missing")?;
    let e = s[at..].find('\n').map_or(s.len(), |i| at + i);
    let b = s[..at].rfind('\n').map_or(0, |i| i + 1);
    let raw = lhs(&s[b..e])?;
    inserts.push((e, format!("\n    dbga.x = max(dbga.x, {raw}.x);")));
    let (b, e) = line_of(&s, "return Out(bitcast<vec4<f32>>(")?;
    let colour = match mode {
        "alpha" => "vec4<f32>(4f * dbga.x, 4f * dbga.y, 4f * dbga.z, 1f)",
        "local" => "vec4<f32>(select(0f, 4f, dbgl.x <= 0.5f), select(0f, 4f, dbgl.y <= 0.5f), select(0f, 4f, dbgl.z <= 0.5f), 1f)",
        _ => "vec4<f32>(select(0f, 4f, dbg.x > 0f), 4f * dbg.y, 4f * dbg.z, 1f)",
    };
    let ret = s[b..e].to_owned();
    let second = ret.find("), bitcast<vec4<f32>>(").ok_or("return shape")?;
    let new_ret = format!("    return Out({colour}{}", &ret[second + 1..]);
    inserts.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    for (at, text) in &inserts { s.insert_str(*at, text); }
    let (b, e) = line_of(&s, "return Out(bitcast<vec4<f32>>(")?;
    s.replace_range(b..e, &new_ret);
    let fragment = s.find("@fragment").ok_or("no @fragment")?;
    s.insert_str(fragment, "var<private> dbg: vec4<f32> = vec4<f32>(0f, 0f, 0f, 1e9f);\nvar<private> dbgl: vec3<f32> = vec3<f32>(1e9f, 1e9f, 1e9f);\nvar<private> dbga: vec3<f32> = vec3<f32>(0f, 0f, 0f);\n");
    Ok(s)
}

/// Group-3 layout entries: 895's three plus the decal arrays.
pub fn group3_entries() -> Vec<wgpu::BindGroupLayoutEntry> {
    let fs = wgpu::ShaderStages::FRAGMENT;
    let mut e = vec![
        wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: fs,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false },
            count: None,
        },
        wgpu::BindGroupLayoutEntry { binding: 1, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering), count: None },
        wgpu::BindGroupLayoutEntry { binding: 2, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison), count: None },
    ];
    for b in DECAL_BINDINGS {
        e.push(wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: fs,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false },
            count: None,
        });
    }
    // Same kinds and minimum sizes as the 878 group-1 entries 36 / 37 / 40.
    for (b, min) in DECAL_GRID_BINDINGS.into_iter().zip([4u64, 1024, 160]) {
        e.push(wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: fs,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(min) },
            count: None,
        });
    }
    e
}

/// Allocates one `(t4, t5, t8)` storage buffer triple sized for [`DECAL_GRID_BYTES`].
pub fn create_decal_grid(device: &wgpu::Device) -> [wgpu::Buffer; 3] {
    DECAL_GRID_BYTES.map(|size| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("1160 decal receiver light grid"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    })
}

/// Terrain decal receiver pipeline: 878 layouts g0..g2 + group 3 ([`group3_entries`]).
pub struct TerrainDecalPipeline {
    pub pipeline: wgpu::RenderPipeline,
    pub decal_group: wgpu::BindGroup,
    /// The receiver's t4 / t5 / t8 ([`DECAL_GRID_BYTES`]).
    pub grid: [wgpu::Buffer; 3],
}
impl TerrainDecalPipeline {
    /// `last` as in `TerrainShadowPipeline::new_order` (terrainlast colour pass state).
    pub fn new_order(
        device: &wgpu::Device,
        terrain: &crate::map_terrain::TerrainPipeline,
        program: &TerrainDecalProgram,
        shadow: Option<&crate::map_shadows::ShadowTargets>,
        arrays: &crate::decal_arrays::DecalArrays,
    ) -> Result<Self> {
        Self::new_order_with_grid(device, terrain, program, shadow, arrays, create_decal_grid(device))
    }

    /// Like [`Self::new_order`], binding a caller-supplied shared decal light grid.
    pub fn new_order_with_grid(
        device: &wgpu::Device,
        terrain: &crate::map_terrain::TerrainPipeline,
        program: &TerrainDecalProgram,
        shadow: Option<&crate::map_shadows::ShadowTargets>,
        arrays: &crate::decal_arrays::DecalArrays,
        grid: [wgpu::Buffer; 3],
    ) -> Result<Self> {
        let vertex = &terrain.vertex;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let fragment = crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor { label: Some("1160 original Terrain PS, t39 + t30..t32 physical"), source: wgpu::ShaderSource::Wgsl(probe(&program.pixel_wgsl).into()) });
        let mut entries = crate::map_shadows::terrain_layout_entries();
        entries.push(group3_entries().into_iter().filter(|e| shadow.is_some() || e.binding >= 3).collect());
        let layouts: Vec<wgpu::BindGroupLayout> = entries.iter().map(|e| device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("878 Terrain exact group"), entries: e })).collect();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("1160 Terrain decal receiver layout"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1]), Some(&layouts[2]), Some(&layouts[3])],
            immediate_size: 0,
        });
        let targets = crate::formats::opaque_formats().map(|format| Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL }));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("1160 Original Terrain PS with shadows and decals"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: vertex, entry_point: Some("main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Cw, cull_mode: None, ..Default::default() },
            depth_stencil: Some(crate::map_terrain::terrain_colour_depth_state_for_format(crate::scene_marks::scene_depth_format(device), terrain.colour_last)),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &fragment, entry_point: Some("main"), compilation_options: Default::default(), targets: &targets }),
            multiview_mask: None,
            cache: None,
        });
        for (buf, min) in grid.iter().zip(DECAL_GRID_BYTES) {
            need(buf.size() >= min && buf.usage().contains(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST), "shared decal grid meets size and usage")?;
        }
        let mut bindings = Vec::new();
        if let Some(shadow) = shadow {
            bindings.extend([
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&shadow.array_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&shadow.s3) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&shadow.s6) },
            ]);
        }
        for (binding, view) in DECAL_BINDINGS.into_iter().zip(&arrays.views) {
            bindings.push(wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(view) });
        }
        for (binding, buffer) in DECAL_GRID_BINDINGS.into_iter().zip(&grid) {
            bindings.push(wgpu::BindGroupEntry { binding, resource: buffer.as_entire_binding() });
        }
        let decal_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Original terrain decal resources"), layout: &layouts[3], entries: &bindings,
        });
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(bad(format!("terrain decal receiver pipeline validation: {e}")));
        }
        Ok(Self { pipeline, decal_group, grid })
    }
    /// Uploads this frame's decal-carrying grid (`map_lights::tile_decals` count / grid, `pack_decals` data).
    pub fn write_grid(&self, queue: &wgpu::Queue, count: &[u8], grid: &[u8], data: &[u8]) -> Result<()> {
        crate::map_terrain::write_light_buffers(queue, &self.grid, count, grid, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probe_rewrite_validates() {
        let src = "struct Out { @location(0) a: vec4<f32>, @location(1) b: vec4<f32>, }\n\
@group(3) @binding(5) var t32_: texture_2d_array<f32>;\n\
@group(1) @binding(129) var s1_: sampler;\n\
@fragment\n\
fn main(@builtin(position) p: vec4<f32>) -> Out {\n\
    var r3_: vec4<u32>;\n\
    var r14_: vec4<u32> = vec4<u32>(0u);\n\
    let _e655 = vec4<u32>(3u);\n\
    r3_.x = (_e655.w & 63u);\n\
    let _e664 = vec4<u32>(16u);\n\
    let _e669 = (_e664.xx & vec2<u32>(16u, 2u));\n\
    let _e918 = r14_;\n\
    let _e927 = select(vec3(0u), vec3(4294967295u), (vec3<f32>(0.5f, 0.5f, 0.5f) >= abs(bitcast<vec3<f32>>(_e918.xyz))));\n\
    var r11_: vec4<u32> = vec4<u32>(0u);\n\
    var r6_: vec4<u32> = vec4<u32>(0u);\n\
    let _e1471 = textureSampleGrad(t32_, s1_, vec2<f32>(0.5f), 0u, vec2<f32>(0f), vec2<f32>(0f));\n\
    let _e1820 = r11_;\n\
    let _e5 = (_e1820.wwww & vec4<u32>(64u, 8u, 16u, 32u));\n\
    let _e3094 = r6_;\n\
    let _e6 = select(0u, 4294967295u, (bitcast<f32>(_e3094.w) >= 1f));\n\
    let _e1 = vec4<u32>(0u);\n\
    let _e2 = vec4<u32>(0u);\n\
    return Out(bitcast<vec4<f32>>(_e1.xyzw), bitcast<vec4<f32>>(_e2.xyzw));\n\
}\n";
        for mode in ["stages", "local", "alpha"] {
            let out = probe_rewrite(src, mode).unwrap();
            assert!(out.contains("dbg.x = f32(r3_.x);") && out.contains("_e669.x != 0u") && out.contains("all(_e927 != vec3(0u))"), "{out}");
            assert!(out.contains("bitcast<vec4<f32>>(_e2.xyzw));") && !out.contains("bitcast<vec4<f32>>(_e1.xyzw)"), "{out}");
            let module = naga::front::wgsl::parse_str(&out).unwrap_or_else(|e| panic!("{}\n{out}", e.emit_to_string(&out)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        }
        assert!(probe_rewrite("@fragment fn main() {}", "stages").is_err());
    }
    #[test]
    fn decal_flag_and_receiver_choice() {
        let mut bank = vec![0u8; BANK_FLAG_OFFSET + 4];
        bank[BANK_FLAG_OFFSET] = 2; // unit light bit stays
        set_decal_flag(&mut bank, true).unwrap();
        assert_eq!(u32::from_le_bytes(bank[BANK_FLAG_OFFSET..].try_into().unwrap()), 18);
        set_decal_flag(&mut bank, false).unwrap();
        assert_eq!(u32::from_le_bytes(bank[BANK_FLAG_OFFSET..].try_into().unwrap()), 2);
        assert!(set_decal_flag(&mut [0u8; 8], true).is_err());
        let g3 = group3_entries();
        assert_eq!(g3.iter().map(|e| e.binding).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(DECAL_GRID_BYTES[2], crate::map_lights::T8_BYTES + 112 * 63);
    }
}
