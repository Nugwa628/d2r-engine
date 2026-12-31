//! Admission census of the original Sorceress StandardHair programs (CPU). Each retained
//! original DXBC (vs_models_v key 4, ps_hair_p keys 6/7/11, velocity/shadow
//! hair pixel programs) is lifted, validated and carried to SPIR-V with every precision join;
//! the first refusal of each stage is reported. Nothing here admits a program for rendering.
use crate::precision_carrier::prepare_spirv;

#[test]
#[ignore = "requires D2R_HAIR_DIR (retained original hair DXBC, private)"]
fn hair_programs_admission_census() {
    use sha2::Digest;
    let dir = std::path::PathBuf::from(std::env::var_os("D2R_HAIR_DIR").expect("D2R_HAIR_DIR"));
    let mut rows = vec![];
    for name in ["vs_models_v-4", "ps_hair_p-6", "ps_hair_p-7", "ps_hair_p-11", "ps_hair_velocity_p-0", "ps_hair_shadows_p-0", "ps_transparent_resolve-0", "cs_generate_hair_mips_c-0"] {
        let Ok(bytes) = std::fs::read(dir.join(format!("{name}.dxbc"))) else {
            rows.push(format!("{name}: no retained DXBC"));
            continue;
        };
        let sha = format!("{:x}", sha2::Sha256::digest(&bytes));
        let row = match iridia_dxbc::lift(&bytes) {
            Err(e) => format!("LIFT_REFUSED {e}"),
            Ok(p) => match p.validate() {
                Err(e) => {
                    // Locate the refused sample: its image, image type and level expression type.
                    let f = &p.module.entry_points[0].function;
                    let mut detail = String::new();
                    for (h, ex) in f.expressions.iter() {
                        if let iridia_naga::Expression::ImageSample { image, level: iridia_naga::SampleLevel::Exact(l), depth_ref, .. } = ex {
                            let it = match &f.expressions[*image] {
                                iridia_naga::Expression::GlobalVariable(g) => format!("{:?} {:?}", p.module.global_variables[*g].name, p.module.types[p.module.global_variables[*g].ty].inner),
                                other => format!("{other:?}"),
                            };
                            detail += &format!("
    sample {h:?} exact level {:?} depth_ref {} image {it}", f.expressions[*l], depth_ref.is_some());
                        }
                    }
                    format!("VALIDATE_REFUSED {e:?}{detail}")
                }
                Ok(_) => match prepare_spirv(&p, &Default::default()) {
                    Err(e) => format!("CARRIER_REFUSED {e}"),
                    Ok(c) => format!("CARRIED spirv_words={} raw582={} samples648={}", c.words().len(), c.raw_loads().len(), c.joined_samples().len()),
                },
            },
        };
        rows.push(format!("{name} {}: {row}", &sha[..16]));
    }
    for r in &rows {
        println!("HAIR1121 {r}");
    }
}

/// Words of the SHEX/SHDR chunk and their byte offset in the container.
fn code_at(bytes: &[u8]) -> (usize, Vec<u32>) {
    let parts = dxbc_reader::parts(bytes).unwrap();
    let chunk = dxbc_reader::chunk(&parts, b"SHEX").or_else(|_| dxbc_reader::chunk(&parts, b"SHDR")).unwrap();
    let at = chunk.as_ptr() as usize - bytes.as_ptr() as usize;
    (at, dxbc_reader::code(bytes).unwrap())
}

/// Every `sample_l` of the Depth-class t39 in an original program: (first word, word count).
fn depth_sample_l(words: &[u32]) -> Vec<(usize, usize)> {
    let d = dxbc_reader::decode::decode(words).unwrap();
    d.instructions
        .iter()
        .filter(|i| i.name().starts_with("sample_l") && i.operands.get(2).is_some_and(|o| o.indices.first().is_some_and(|x| x.base == 39)))
        .map(|i| (i.word, ((words[i.word] >> 24) & 0x7f) as usize))
        .collect()
}

/// Admission of `sample_l` with an immediate +0.0 level on the Depth-class Texture2DArray t39
/// (ps_hair_p keys 6/7/11): the original sample count is carried 1:1 as level-0 depth samples whose
/// scalar reaches only lane x of the D3D float view (d, 0, 0, 1); the imported module (the
/// runtime `ShaderSource::Naga` input) validates and its HLSL (the wgpu DX12 writer) samples t39
/// with SampleLevel(.., 0). Mutated originals (level 1.0, -0.0, lane y) are refused.
#[test]
#[ignore = "requires D2R_HAIR_DIR (retained original hair DXBC, private)"]
fn hair_ps_depth_sample_l_level0_admission() {
    use naga::{Expression as E, Literal as L, SampleLevel as S};
    let dir = std::path::PathBuf::from(std::env::var_os("D2R_HAIR_DIR").expect("D2R_HAIR_DIR"));
    for name in ["ps_hair_p-6", "ps_hair_p-7", "ps_hair_p-11"] {
        let bytes = std::fs::read(dir.join(format!("{name}.dxbc"))).unwrap();
        let (at, words) = code_at(&bytes);
        let originals = depth_sample_l(&words);
        assert!(!originals.is_empty(), "{name}: t39 sample_l present");
        for &(w, len) in &originals {
            // sample_l_indexable dest, coord, t39.swizzle, s3, l(0.0): t39 index at len-5, s3 index at len-3, level last.
            assert_eq!((words[w + len - 5], words[w + len - 3], words[w + len - 1]), (39, 3, 0), "{name} word {w} layout");
        }
        let p = iridia_dxbc::lift(&bytes).unwrap_or_else(|e| panic!("{name}: lift {e}"));
        p.validate().unwrap_or_else(|e| panic!("{name}: validate {e:?}"));
        let c = prepare_spirv(&p, &Default::default()).unwrap_or_else(|e| panic!("{name}: carrier {e}"));
        let m = c.imported_module();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(m).unwrap_or_else(|e| panic!("{name}: imported validate {e:?}"));
        let mut depth_plain = 0;
        for f in std::iter::once(&m.entry_points[0].function).chain(m.functions.iter().map(|(_, x)| x)) {
            for (h, ex) in f.expressions.iter() {
                let E::ImageSample { image, level, depth_ref: None, offset, array_index, .. } = ex else { continue };
                let E::GlobalVariable(g) = f.expressions[*image] else { panic!("{name}: sample of a non-global image") };
                let naga::TypeInner::Image { class: naga::ImageClass::Depth { .. }, arrayed, dim } = m.types[m.global_variables[g].ty].inner else { continue };
                depth_plain += 1;
                assert_eq!(m.global_variables[g].name.as_deref(), Some("t39"), "{name}: the depth image is t39");
                assert!(arrayed && dim == naga::ImageDimension::D2, "{name}: Texture2DArray");
                // Level: an integer cast chain (spv-in re-imports the explicit float LOD) ending in literal 0 / +0.0.
                fn level0(m: &naga::Module, f: &naga::Function, h: naga::Handle<naga::Expression>) -> bool {
                    match &f.expressions[h] {
                        E::Literal(L::I32(0) | L::U32(0)) => true,
                        E::Literal(L::F32(x)) => x.to_bits() == 0,
                        E::As { expr, .. } | E::Bitcast { expr, .. } => level0(m, f, *expr),
                        E::Constant(c) => matches!(m.global_expressions[m.constants[*c].init], E::Literal(L::I32(0) | L::U32(0))) || matches!(m.global_expressions[m.constants[*c].init], E::Literal(L::F32(x)) if x.to_bits() == 0),
                        _ => false,
                    }
                }
                let S::Exact(l) = level else { panic!("{name}: level {level:?}") };
                assert!(level0(m, f, *l), "{name}: level 0, got {:?}", f.expressions[*l]);
                assert!(offset.is_none() && array_index.is_some(), "{name}: plain arrayed sample");
                // spv-in re-imports the SPIR-V vec4 result of a depth sample as a splat of the scalar;
                // only lane x of it may be read (the D3D float view's depth lane).
                for (u, ue) in f.expressions.iter() {
                    let uses_h = match ue {
                        E::Splat { value, .. } => *value == h,
                        E::ImageSample { .. } => false,
                        other => format!("{other:?}").contains(&format!("[{}]", h.index())) && !matches!(other, E::Splat { .. }),
                    };
                    if !uses_h {
                        continue;
                    }
                    assert!(matches!(ue, E::Splat { .. }), "{name}: depth sample used directly {ue:?}");
                    for (_, ve) in f.expressions.iter() {
                        match ve {
                            E::AccessIndex { base, index } if *base == u => assert_eq!(*index, 0, "{name}: only x read"),
                            E::Swizzle { vector, pattern, size } if *vector == u => assert!(pattern[..*size as usize].iter().all(|c| *c == naga::SwizzleComponent::X), "{name}: only x read"),
                            E::Access { base, .. } if *base == u => panic!("{name}: dynamic lane read of the depth sample"),
                            _ => {}
                        }
                    }
                }
            }
        }
        // Lifted module (iridia IR before SPIR-V): every plain t39 sample enters lane x of (d, 0, 0, 1).
        {
            use iridia_naga::{Expression as IE, Literal as IL};
            let lf = &p.module.entry_points[0].function;
            let mut lifted = 0;
            for (h, ex) in lf.expressions.iter() {
                let IE::ImageSample { image, depth_ref: None, level, .. } = ex else { continue };
                let IE::GlobalVariable(g) = lf.expressions[*image] else { continue };
                if p.module.global_variables[g].name.as_deref() != Some("t39") {
                    continue;
                }
                lifted += 1;
                let iridia_naga::SampleLevel::Exact(l) = level else { panic!("{name}: lifted level {level:?}") };
                assert!(matches!(lf.expressions[*l], IE::Literal(IL::I32(0))), "{name}: lifted level literal i32 0");
                let composes: Vec<_> = lf.expressions.iter().filter_map(|(_, x)| match x { IE::Compose { components, .. } if components.contains(&h) => Some(components.clone()), _ => None }).collect();
                assert_eq!(composes.len(), 1, "{name}: one float-view compose");
                let c = &composes[0];
                assert!(c[0] == h && matches!((&lf.expressions[c[1]], &lf.expressions[c[2]], &lf.expressions[c[3]]), (IE::Literal(IL::F32(a)), IE::Literal(IL::F32(b)), IE::Literal(IL::F32(d))) if *a == 0. && *b == 0. && *d == 1.), "{name}: (d, 0, 0, 1)");
            }
            assert_eq!(lifted, originals.len(), "{name}: lifted plain t39 samples");
        }
        assert_eq!(depth_plain, originals.len(), "{name}: one carried level-0 depth sample per original sample_l");
        // wgpu DX12 route: naga HLSL writer on the same module.
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(m).unwrap();
        let mut hlsl = String::new();
        let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V6_0, ..Default::default() };
        let popts = naga::back::hlsl::PipelineOptions::default();
        let mut wr = naga::back::hlsl::Writer::new(&mut hlsl, &opts, &popts);
        wr.write(m, &info, None).unwrap_or_else(|e| panic!("{name}: hlsl {e:?}"));
        let lines: Vec<&str> = hlsl.lines().filter(|l| l.contains("SampleLevel(") && l.contains("t39")).collect();
        let decl: Vec<&str> = hlsl.lines().filter(|l| l.contains("t39") && l.contains("Texture2DArray")).collect();
        println!("HAIR1121 {name}: {} t39 sample_l -> {} level-0 depth samples; HLSL decl {:?}; first {:?}", originals.len(), depth_plain, decl, lines.first());
        assert_eq!(lines.len(), originals.len(), "{name}: HLSL t39 SampleLevel count");
        assert!(lines.iter().all(|l| l.trim_end().ends_with(", naga_f2i32(float(int(0))));")), "{name}: level 0 in HLSL {lines:?}");
        // wgpu Vulkan route: SPIR-V of the same module (and the carrier's payload words) hold one
        // OpImageSampleExplicitLod per original on a Depth=1, Arrayed=1 image.
        let spv = naga::back::spv::write_vec(m, &info, &naga::back::spv::Options::default(), None).unwrap_or_else(|e| panic!("{name}: spv {e:?}"));
        for (route, w) in [("payload", c.words().to_vec()), ("spv-out", spv)] {
            let n = depth_explicit_lod(&w);
            println!("HAIR1121 {name}: {route} OpImageSampleExplicitLod on depth arrayed images = {n}");
            assert_eq!(n, originals.len(), "{name}: {route} explicit-LOD depth samples");
        }
        // Refusals on mutated originals (first t39 sample_l).
        let (w, len) = originals[0];
        for (what, word, value) in [("level 1.0", w + len - 1, 0x3f80_0000u32), ("level -0.0", w + len - 1, 0x8000_0000), ("lane y", w + len - 6, words[w + len - 6] ^ (1 << 10))] {
            let mut m2 = bytes.clone();
            m2[at + 4 * word..at + 4 * word + 4].copy_from_slice(&value.to_le_bytes());
            match iridia_dxbc::lift(&m2) {
                Ok(p2) => assert!(p2.validate().is_err(), "{name}: {what} must be refused"),
                Err(e) => {
                    let s = e.to_string();
                    assert!(s.contains("sample_l of a depth texture"), "{name}: {what} refused for another reason: {s}");
                    println!("HAIR1121 {name}: {what} refused: {s}");
                }
            }
        }
    }
}

/// Count of OpImageSampleExplicitLod (88) whose sampled image is a Depth=1, Arrayed=1 OpTypeImage.
fn depth_explicit_lod(words: &[u32]) -> usize {
    use std::collections::HashMap;
    let (mut image_ty, mut sampled_ty, mut value_ty) = (HashMap::new(), HashMap::new(), HashMap::new());
    let mut samples = vec![];
    let mut i = 5;
    while i < words.len() {
        let (len, op) = ((words[i] >> 16) as usize, words[i] & 0xffff);
        let w = &words[i..i + len];
        match op {
            25 => { image_ty.insert(w[1], w[4] == 1 && w[5] == 1); } // OpTypeImage: id, sampled, dim, depth, arrayed
            27 => { sampled_ty.insert(w[1], w[2]); } // OpTypeSampledImage
            86 => { value_ty.insert(w[2], w[1]); } // OpSampledImage: result type, id
            88 => samples.push(w[3]),
            _ => {}
        }
        i += len.max(1);
    }
    samples.iter().filter(|si| value_ty.get(si).and_then(|t| sampled_ty.get(t)).and_then(|im| image_ty.get(im)).copied().unwrap_or(false)).count()
}
