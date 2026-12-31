//! Exact reviewed legacy source/capability domains -> actual final program.
//! No shader math is rewritten. Source presence, live inputs and GPU authority
//! remain independent; unprofiled generic integrity is not original attestation.
use crate::{
    ConvertedShader, ShaderError,
    cache::CacheIdentity,
    compiler::{self, OriginalProfile, Stage},
};
fn bad(s: &str) -> ShaderError {
    ShaderError::Unsupported(format!("original-final attestation: {s}"))
}
struct Pin {
    raw: &'static str,
    final_program: &'static str,
    domain: &'static str,
}
fn pin(profile: &str, stage: &str) -> Option<Pin> {
    match (profile, stage) {
        ("ice-bolt-original-mesh-snapshot-profile1", "vs") => Some(Pin {
            raw: "995eb81fd725c7da405e73af0bc716e14b9bf71567b39f289438600a712849a3",
            final_program: "3c10ee8137e2d31d76411249c3132b09df35f975241c131204b624fca27e7935",
            domain: "ff6dc348018ed6b538166d1859696cad5ede7d8afea478f006722674cc19f9e2",
        }),
        ("ice-bolt-original-mesh-snapshot-profile1", "ps") => Some(Pin {
            raw: "d8763b80a8450da0f003f03620380acac6c21a21fed202e57d76423842f83796",
            final_program: "d8763b80a8450da0f003f03620380acac6c21a21fed202e57d76423842f83796",
            domain: "ab5a914cb33e92b88c25573f107590c92d7f459d62648e9b16d0c13fef1c6823",
        }),
        ("actor177-ActorSkin152-v1", "ps") => Some(Pin {
            raw: "eac3021979bc0e308ac1fe1224d68ef4f5edcc1a63f7f264e4ba93baed9236f9",
            final_program: "7ea0a342b904a00e0eff754ba7b6bff50a0a15da235ebbd639b8fdf0321cef92",
            domain: "682ef164f2809c0a2464b0f9e3bec52efd694348bef80265fdc617a57739f253",
        }),
        ("actor177-HairOpaque6-v1", "ps") => Some(Pin {
            raw: "e3bd8f1ee7398868fbd663c6b0d541f1eecd52905db053369f7d49341756a89d",
            final_program: "ea47f3abbfec8f19e8b7a9fecbc26ceafcae6f7db162b5d54af8bd73c26960ca",
            domain: "22e642d8611a3e26908501b838874cc50e5fd02ea5422990ff9c0d3495f707c4",
        }),
        ("actor177-ActorBody104-v1", "ps") => Some(Pin {
            raw: "b1642370253f4626ec6e7a1719838d734bb411f263395164fb1b90499000bb65",
            final_program: "9f424326ebab18c8b2f1d56640b48fa0bc5a25612f270f556b0cc980fdb5df9c",
            domain: "b29309ece7013f1e90f3e38e72849361072b448f7a6243d880bdcbb29a2b06af",
        }),
        ("actor177-HairWeighted7-v1", "ps") => Some(Pin {
            raw: "355e7e0d028f527aa82ebdc97d22b993903252338898bd9d3573286f6ae455a0",
            final_program: "9faed1fad045448b36e90d71742267773754dd4c7c0726535902e679ff2ebc86",
            domain: "0f43b2f8a32747597b1cbbc3dc13e7ae83629791b404937d75e7fd13d4525df1",
        }),
        ("accepted177-display-fullscreen0-v1", "vs") => Some(Pin {
            raw: "31d35a5cbf3004a1d6c365908278d39526a81d63c57abfdfa675951d277aa413",
            final_program: "85484cd94bae748e6457ee586a3ad73db281bb5b79456d57d781e5facb9b5dcc",
            domain: "a4ff7a75f36d949cb35776262a3fcb0e14cfad369ced2d15b4ed72c62f7523d2",
        }),
        ("accepted177-display-bloom-cutoff0-v1", "ps") => Some(Pin {
            raw: "0e4a7ad550189e3d10329c6b38aec1ab8ebc02c5952863caa55f0c7f66cf420d",
            final_program: "0e4a7ad550189e3d10329c6b38aec1ab8ebc02c5952863caa55f0c7f66cf420d",
            domain: "957db98f0b8944503c72ea64ea257851d9468cddcaec692bc9c71357de1470ef",
        }),
        ("accepted177-display-bloom-downsample1-v1", "ps") => Some(Pin {
            raw: "b0e0f902b9507476813d49d9c75b24487ae21b669548f6e2d531da4de538486e",
            final_program: "b0e0f902b9507476813d49d9c75b24487ae21b669548f6e2d531da4de538486e",
            domain: "056c2ec7937bb8bfc63036df5f54c916488257b39acc90792a2d87f23b7e12c9",
        }),
        ("accepted177-display-lut-combine1-v1", "cs") => Some(Pin {
            raw: "982b56bfbcf677430d6a41da8fa2ae30683b7f0281e01453548e9d00c61a95ba",
            final_program: "af8014c2a9b6ae55587d9e4e57ca6ef7c17d26590a67be9f1d5456d5d60e360d",
            domain: "c7ed6c1395647489102eb7e0b9ee48f172e336e578b9ff61093e3b82d31a3488",
        }),
        ("accepted177-display-tonemap0-v1", "ps") => Some(Pin {
            raw: "1e01f98fa722ac7fa8cd521be52cb542d30e2eaed6bff4d638c9e2ca606d0a7a",
            final_program: "1e01f98fa722ac7fa8cd521be52cb542d30e2eaed6bff4d638c9e2ca606d0a7a",
            domain: "bb5f78d35d5f19914df3bde9ddf34f70d864ad0cb4067bd60c622b9eeee8df3d",
        }),
        ("accepted177-transparent-resolve0-v1", "vs") => Some(Pin {
            raw: "31fbeca628dee9f1bd99c222a946e14bcb515844fcf93738edf29a53929d0331",
            final_program: "70b65dbe6ecd8ece4786a0c1efbc7f05f6ac801384f017e49f990514d505e2c0",
            domain: "6e00d4d3368409630c5fadd6d36aa5646306bbb77c58d4f86bb53e4cde1c9679",
        }),
        ("accepted177-transparent-resolve0-v1", "ps") => Some(Pin {
            raw: "8a3924506f4fd7ea6b24676dd87ec9427fa213f56bd0d3559f6bb693a405b8e4",
            final_program: "8a3924506f4fd7ea6b24676dd87ec9427fa213f56bd0d3559f6bb693a405b8e4",
            domain: "ad69ee877c1c01d2f543683763332d1d45d74d92f5dffd2e78534f78951d81bc",
        }),
        _ => None,
    }
}
fn stage(i: &CacheIdentity) -> Result<Stage, ShaderError> {
    match i.source_stage.as_str() {
        "vs" => Ok(Stage::Vertex),
        "ps" => Ok(Stage::Fragment),
        _ => Err(bad("known graphics stage")),
    }
}
fn common(i: &CacheIdentity) -> Result<(), ShaderError> {
    if i.schema != 1
        || i.converter_revision != crate::CONVERTER_REVISION
        || i.naga_version != crate::NAGA_VERSION
        || i.target != crate::cache::WGSL_TARGET
        || i.compiler.version != "vkd3d-shader 2.1"
        || i.compiler.declared_upstream_archive_sha256 != compiler::VKD3D_SOURCE_ARCHIVE_SHA256
    {
        return Err(bad("source compiler/target revision"));
    }
    if i.standard_rock_inputs.is_some()
        || i.standard_rock_unit_input.is_some()
        || i.water_mixed_inputs.is_some()
        || i.water_inputs.is_some()
        || i.water_waves_inputs.is_some()
        || i.fluid_domain.is_some()
        || i.fluid_lowering_revision.is_some()
        || i.display_register_revision.is_some()
    {
        return Err(bad("foreign source domain capability"));
    }
    Ok(())
}
fn source(i: &CacheIdentity, p: &OriginalProfile, raw: &str) -> Result<(), ShaderError> {
    if i.source_profile != p.identity
        || i.source_stage != p.stage.name()
        || i.original_resource_sha256 != p.resource_sha256
        || i.original_dxbc_sha256 != p.dxbc_sha256
        || i.source_uri != format!("d2rvs://{}/{}.dxbc", p.identity, p.stage.name())
        || i.translated_spirv_sha256 != raw
        || i.descriptor_remap_revision != compiler::descriptor_remap_revision(p)
    {
        return Err(bad("exact original profile/source/URI/remap"));
    }
    Ok(())
}
fn empty_images(i: &CacheIdentity) -> bool {
    i.null_srv_fixture.is_none()
        && i.additional_null_srv_fixtures.is_empty()
        && i.lut_storage_view.is_none()
}
fn plain_graphics(i: &CacheIdentity) -> bool {
    i.options.r32_uint_bindings.is_empty()
        && i.options.draw_base_instance.is_none()
        && i.options.triangle_list_only
}
fn material_views() -> Vec<crate::typed_buffer::StorageView> {
    use crate::typed_buffer::{StorageView, ViewFormat};
    [
        (4, ViewFormat::RawUintX, 1, 4, 4),
        (5, ViewFormat::RawUintX, 1, 1024, 1024),
        (8, ViewFormat::Float4, 512, 16, 8192),
    ]
    .into_iter()
    .map(|(slot, format, count, stride, bytes)| StorageView {
        group: 1,
        binding: 32 + slot,
        original_register: format!("ps:t{slot}"),
        format,
        source_first_element: 0,
        source_num_elements: count,
        source_stride_bytes: stride,
        source_resource_bytes: bytes,
    })
    .collect()
}
// A known code identity cannot evade its domain guard by renaming the profile.
// Other sources still delegate without a new original-provenance assertion.
fn known_code_identity(i: &CacheIdentity) -> bool {
    let mut profiles = vec![
        compiler::selected_ice_profile(Stage::Vertex),
        compiler::selected_ice_profile(Stage::Fragment),
        crate::resolve::profile(Stage::Vertex),
        crate::resolve::profile(Stage::Fragment),
    ];
    profiles.extend(
        [
            crate::actor::ActorShader::ActorSkin152,
            crate::actor::ActorShader::ActorBody104,
            crate::actor::ActorShader::HairOpaque6,
            crate::actor::ActorShader::HairWeighted7,
        ]
        .into_iter()
        .map(crate::actor::profile),
    );
    profiles.extend(
        [
            crate::display::DisplayGraphics::Fullscreen0,
            crate::display::DisplayGraphics::BloomCutoff0,
            crate::display::DisplayGraphics::BloomDownsample1,
            crate::display::DisplayGraphics::Tonemap0,
        ]
        .into_iter()
        .map(crate::display::profile),
    );
    profiles.iter().any(|p| {
        i.original_dxbc_sha256 == p.dxbc_sha256
            || pin(&p.identity, p.stage.name()).is_some_and(|v| v.raw == i.translated_spirv_sha256)
    }) || i.original_dxbc_sha256 == crate::display::compute_profile().dxbc_sha256
        || i.translated_spirv_sha256 == crate::display_storage::INPUT_SHA
}
/// Full canonical-domain audit fingerprint complements readable source predicates.
/// The module SHA stays in the real cache key/loader approval, not this portable
/// semantic pin. A new Apple library is NOT attested merely by matching metadata.
fn domain_hash(i: &CacheIdentity) -> Result<String, ShaderError> {
    let mut v = serde_json::to_value(i).map_err(|e| ShaderError::Invalid(e.to_string()))?;
    v.get_mut("compiler")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| bad("compiler identity shape"))?
        .remove("module_sha256");
    // validate_compute_identity has already required this repeated transport field
    // to equal compiler.module_sha256. Keep that equality and both real cache-key
    // fields, while excluding the platform binary from the semantic fingerprint.
    if let Some(view) = v
        .get_mut("lut_storage_view")
        .and_then(|v| v.as_object_mut())
    {
        view.remove("compiler_module_sha256");
    }
    Ok(crate::sha256(
        &serde_json::to_vec(&v).map_err(|e| ShaderError::Invalid(e.to_string()))?,
    ))
}
/// true means this exact13-domain slice attested a known final program. false
/// delegates other existing families to their current guards; it makes NO new
/// source-provenance claim for unprofiled/generic cache integrity.
pub(crate) fn verify_known_final(
    i: &CacheIdentity,
    a: &ConvertedShader,
    actual: &[u8],
) -> Result<bool, ShaderError> {
    let ice = compiler::selected_ice_profile(Stage::Vertex).identity;
    let material = [
        crate::actor::ActorShader::ActorSkin152,
        crate::actor::ActorShader::ActorBody104,
        crate::actor::ActorShader::HairOpaque6,
        crate::actor::ActorShader::HairWeighted7,
    ]
    .into_iter()
    .map(crate::actor::profile)
    .find(|p| p.identity == i.source_profile);
    let display = crate::display::graphics_for_identity(&i.source_profile)
        .filter(|s| *s != crate::display::DisplayGraphics::BloomApply2);
    let affected = i.source_profile == ice
        || material.is_some()
        || display.is_some()
        || i.source_profile == crate::display::compute_profile().identity
        || i.source_profile == crate::resolve::PROFILE_ID;
    if !affected {
        if known_code_identity(i) {
            return Err(bad("known code identity with unreviewed profile domain"));
        }
        return Ok(false);
    }
    common(i)?;
    let expected = pin(&i.source_profile, &i.source_stage)
        .ok_or_else(|| bad("unreviewed known-family stage/domain"))?;
    if i.source_profile == ice {
        let s = stage(i)?;
        source(i, &compiler::selected_ice_profile(s), expected.raw)?;
        if !i.typed_buffer_views.is_empty() || !empty_images(i) || !i.options.triangle_list_only {
            return Err(bad("selected Ice source capabilities"));
        }
        match s {
            Stage::Vertex => {
                let bindings = vec![crate::BufferBinding {
                    group: 0,
                    binding: 36,
                    original_register: "vs:t4".into(),
                    format: "R32_UINT".into(),
                }];
                if i.options.r32_uint_bindings != bindings
                    || i.options
                        .draw_base_instance
                        .as_ref()
                        .map(|b| (b.group, b.binding))
                        != Some((0, 127))
                {
                    return Err(bad("exact Ice raw/draw transport"));
                }
            }
            Stage::Fragment => {
                if !plain_graphics(i) {
                    return Err(bad("exact Ice fragment options"));
                }
            }
        }
    } else if let Some(p) = material {
        source(i, &p, expected.raw)?;
        if !plain_graphics(i)
            || i.typed_buffer_views != material_views()
            || i.lut_storage_view.is_some()
        {
            return Err(bad("exact retained material views/options"));
        }
        let primary = i
            .null_srv_fixture
            .as_ref()
            .ok_or_else(|| bad("primary NULL absent"))?;
        primary.validate()?;
        if primary.profile != p.identity
            || primary.rule_revision != crate::null_srv::REVISION
            || primary.binding != 71
        {
            return Err(bad("primary source NULL domain"));
        }
        crate::null_srv::validate_additional_set(&p.identity, &i.additional_null_srv_fixtures)?;
    } else if let Some(s) = display {
        let p = crate::display::profile(s);
        source(i, &p, expected.raw)?;
        crate::display::validate_graphics_identity(i)?;
    } else if i.source_profile == crate::resolve::PROFILE_ID {
        let p = crate::resolve::profile(stage(i)?);
        source(i, &p, expected.raw)?;
        crate::resolve::validate_identity(i)?;
    } else {
        crate::display::validate_compute_identity(i)?;
        if i.translated_spirv_sha256 != expected.raw {
            return Err(bad("exact original compute program"));
        }
    }
    if domain_hash(i)? != expected.domain {
        return Err(bad("unreviewed full source/transport domain"));
    }
    if a.lowered_sha256 != expected.final_program || crate::sha256(actual) != expected.final_program
    {
        return Err(bad(
            "actual final bytes differ from reviewed normal source conversion",
        ));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_cover_only_exact_reviewed_stage_domains() {
        let names = [
            ("ice-bolt-original-mesh-snapshot-profile1", "vs"),
            ("ice-bolt-original-mesh-snapshot-profile1", "ps"),
            ("actor177-ActorSkin152-v1", "ps"),
            ("actor177-ActorBody104-v1", "ps"),
            ("actor177-HairOpaque6-v1", "ps"),
            ("actor177-HairWeighted7-v1", "ps"),
            ("accepted177-display-fullscreen0-v1", "vs"),
            ("accepted177-display-bloom-cutoff0-v1", "ps"),
            ("accepted177-display-bloom-downsample1-v1", "ps"),
            ("accepted177-display-tonemap0-v1", "ps"),
            ("accepted177-display-lut-combine1-v1", "cs"),
            ("accepted177-transparent-resolve0-v1", "vs"),
            ("accepted177-transparent-resolve0-v1", "ps"),
        ];
        let mut domains = std::collections::BTreeSet::new();
        for (profile, stage) in names {
            let p = pin(profile, stage).unwrap();
            assert!(domains.insert(p.domain));
            for h in [p.raw, p.final_program, p.domain] {
                assert_eq!(h.len(), 64);
                assert!(
                    h.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                );
            }
            assert!(pin(profile, "gs").is_none());
            assert!(pin(profile, "hs").is_none());
        }
        assert_eq!(domains.len(), 13);
        assert!(pin("unknown-source", "ps").is_none());
    }
}
