//! Versioned immutable local conversion cache. Game-derived payloads stay local.
//! Checksums detect corruption, not malicious replacement by a trusted user.
use crate::{
    CONVERTER_REVISION, ConversionOptions, ConvertedShader, NAGA_VERSION, ShaderError,
    compiler::{CompilerIdentity, OriginalProfile},
    sha256,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

pub(crate) const WGSL_TARGET: &str = "wgsl-validated-naga31";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheIdentity {
    pub schema: u32,
    pub original_resource_sha256: String,
    pub original_dxbc_sha256: String,
    pub source_uri: String,
    pub source_profile: String,
    pub source_stage: String,
    pub compiler: CompilerIdentity,
    pub translated_spirv_sha256: String,
    pub descriptor_remap_revision: String,
    pub converter_revision: String,
    pub naga_version: String,
    pub target: String,
    pub options: ConversionOptions,
    #[serde(default)]
    pub typed_buffer_views: Vec<crate::typed_buffer::StorageView>,
    #[serde(default)]
    pub null_srv_fixture: Option<crate::null_srv::NullSrvFixture>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_null_srv_fixtures: Vec<crate::null_srv::NullSrvFixture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut_storage_view: Option<crate::display_storage::LutStorageView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_register_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_domain: Option<crate::fluid::FluidDomain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_lowering_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_rock_inputs: Option<crate::standard_rock::Inputs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_rock_unit_input: Option<crate::standard_rock_unit::Summary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_inputs: Option<crate::water::WaterInputs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_mixed_inputs: Option<crate::water_mixed::Domain>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "water_waves26_inputs")]
    pub water_waves_inputs: Option<crate::water_waves::Inputs>,
}
impl CacheIdentity {
    /// Same exact source program, with the separately sealed actual source46 association.
    pub fn original_standard_rock_instance_wgsl(
        p: &OriginalProfile,
        c: &CompilerIdentity,
        b: &[u8],
        o: &ConversionOptions,
        w: &crate::standard_rock_instance::InstanceWitness,
    ) -> Result<Self, ShaderError> {
        if w.unit().source_instance().is_none() {
            return Err(ShaderError::Unsupported(
                "actual named instance owner absent".into(),
            ));
        }
        Self::original_standard_rock_unit_wgsl(p, c, b, o, w.unit())
    }
    pub fn original_standard_rock_unit_wgsl(
        p: &OriginalProfile,
        c: &CompilerIdentity,
        b: &[u8],
        o: &ConversionOptions,
        w: &crate::standard_rock_unit::UnitWitness,
    ) -> Result<Self, ShaderError> {
        if !crate::standard_rock_unit::is_profile(p) {
            return Err(ShaderError::Unsupported(
                "exact UNIT original container/slice profile".into(),
            ));
        }
        let mut i = Self::original_wgsl(p, c, b, o);
        i.standard_rock_unit_input = Some(w.summary().clone());
        if p.stage == crate::compiler::Stage::Fragment {
            i.typed_buffer_views = w.summary().views.clone()
        }
        crate::standard_rock_unit::validate_identity(&i)?;
        Ok(i)
    }

    pub fn original_standard_rock_wgsl(
        p: &OriginalProfile,
        c: &CompilerIdentity,
        b: &[u8],
        o: &ConversionOptions,
        input: &crate::standard_rock::Inputs,
    ) -> Result<Self, ShaderError> {
        let mut i = Self::original_wgsl(p, c, b, o);
        i.typed_buffer_views = input.views.clone();
        i.standard_rock_inputs = Some(input.clone());
        crate::standard_rock::validate_identity(&i)?;
        Ok(i)
    }
    pub fn original_water_waves_wgsl(
        profile: &OriginalProfile,
        compiler: &CompilerIdentity,
        spirv: &[u8],
        options: &ConversionOptions,
        inputs: &crate::water_waves::Inputs,
    ) -> Result<Self, ShaderError> {
        let mut result = Self::original_wgsl(profile, compiler, spirv, options);
        result.water_waves_inputs = Some(inputs.clone());
        crate::water_waves::validate_identity(&result)?;
        Ok(result)
    }
    pub fn original_water_mixed_wgsl(
        profile: &OriginalProfile,
        compiler: &CompilerIdentity,
        spirv: &[u8],
        options: &ConversionOptions,
        witness: &crate::water_mixed::SourceWitness,
    ) -> Result<Self, ShaderError> {
        if !crate::water_mixed::is_profile(profile) {
            return Err(ShaderError::Unsupported(
                "exact mixed Water source profile".into(),
            ));
        }
        let mut result = Self::original_wgsl(profile, compiler, spirv, options);
        let domain = witness.domain(profile.stage);
        result.typed_buffer_views = domain.views.clone();
        result.water_mixed_inputs = Some(domain);
        crate::water_mixed::validate_identity(&result)?;
        Ok(result)
    }
    pub fn original_water_wgsl(
        profile: &OriginalProfile,
        compiler: &CompilerIdentity,
        spirv: &[u8],
        options: &ConversionOptions,
        inputs: &crate::water::WaterInputs,
    ) -> Result<Self, ShaderError> {
        let mut result = Self::original_wgsl(profile, compiler, spirv, options);
        result.typed_buffer_views = inputs.views.clone();
        result.water_inputs = Some(inputs.clone());
        crate::water::validate_identity(&result)?;
        Ok(result)
    }
    pub fn original_wgsl(
        profile: &OriginalProfile,
        compiler: &CompilerIdentity,
        spirv: &[u8],
        options: &ConversionOptions,
    ) -> Self {
        Self {
            schema: 1,
            original_resource_sha256: profile.resource_sha256.clone(),
            original_dxbc_sha256: profile.dxbc_sha256.clone(),
            source_uri: format!("d2rvs://{}/{}.dxbc", profile.identity, profile.stage.name()),
            source_profile: profile.identity.clone(),
            source_stage: profile.stage.name().into(),
            compiler: compiler.clone(),
            translated_spirv_sha256: sha256(spirv),
            descriptor_remap_revision: crate::compiler::descriptor_remap_revision(profile).into(),
            converter_revision: CONVERTER_REVISION.into(),
            naga_version: NAGA_VERSION.into(),
            target: WGSL_TARGET.into(),
            options: options.clone(),
            typed_buffer_views: Vec::new(),
            null_srv_fixture: None,
            additional_null_srv_fixtures: Vec::new(),
            lut_storage_view: None,
            display_register_revision: (*profile
                == crate::display::profile(crate::display::DisplayGraphics::BloomApply2))
            .then(|| crate::display_apply_registers::REVISION.into()),
            fluid_domain: None,
            fluid_lowering_revision: None,
            standard_rock_inputs: None,
            standard_rock_unit_input: None,
            water_inputs: None,
            water_mixed_inputs: None,
            water_waves_inputs: None,
        }
    }
    pub fn original_compute_wgsl(
        profile: &crate::compiler::OriginalComputeProfile,
        compiler: &CompilerIdentity,
        spirv: &[u8],
        view: &crate::display_storage::LutStorageView,
    ) -> Result<Self, ShaderError> {
        crate::display::validate_compute_profile(profile)?;
        view.validate(compiler)?;
        let i = Self {
            schema: 1,
            original_resource_sha256: profile.resource_sha256.clone(),
            original_dxbc_sha256: profile.dxbc_sha256.clone(),
            source_uri: format!("d2rvs://{}/cs.dxbc", profile.identity),
            source_profile: profile.identity.clone(),
            source_stage: "cs".into(),
            compiler: compiler.clone(),
            translated_spirv_sha256: sha256(spirv),
            descriptor_remap_revision: crate::compiler::COMPUTE_REMAP_REVISION.into(),
            converter_revision: CONVERTER_REVISION.into(),
            naga_version: NAGA_VERSION.into(),
            target: WGSL_TARGET.into(),
            options: ConversionOptions {
                r32_uint_bindings: vec![],
                draw_base_instance: None,
                triangle_list_only: false,
            },
            typed_buffer_views: Vec::new(),
            null_srv_fixture: None,
            additional_null_srv_fixtures: Vec::new(),
            lut_storage_view: Some(view.clone()),
            display_register_revision: None,
            fluid_domain: None,
            fluid_lowering_revision: None,
            standard_rock_inputs: None,
            standard_rock_unit_input: None,
            water_inputs: None,
            water_mixed_inputs: None,
            water_waves_inputs: None,
        };
        crate::display::validate_compute_identity(&i)?;
        Ok(i)
    }
    pub fn original_fluid_wgsl(
        profile: &crate::compiler::OriginalComputeProfile,
        compiler: &CompilerIdentity,
        spirv: &[u8],
        domain: &crate::fluid::FluidDomain,
    ) -> Result<Self, ShaderError> {
        let stage = crate::fluid::stage_for(profile)?;
        domain.validate(stage)?;
        let i = Self {
            schema: 1,
            original_resource_sha256: profile.resource_sha256.clone(),
            original_dxbc_sha256: profile.dxbc_sha256.clone(),
            source_uri: format!("d2rvs://{}/cs.dxbc", profile.identity),
            source_profile: profile.identity.clone(),
            source_stage: "cs".into(),
            compiler: compiler.clone(),
            translated_spirv_sha256: sha256(spirv),
            descriptor_remap_revision: crate::compiler::COMPUTE_REMAP_REVISION.into(),
            converter_revision: CONVERTER_REVISION.into(),
            naga_version: NAGA_VERSION.into(),
            target: WGSL_TARGET.into(),
            options: ConversionOptions {
                r32_uint_bindings: vec![],
                draw_base_instance: None,
                triangle_list_only: false,
            },
            typed_buffer_views: vec![],
            null_srv_fixture: None,
            additional_null_srv_fixtures: vec![],
            lut_storage_view: None,
            display_register_revision: None,
            fluid_domain: Some(domain.clone()),
            fluid_lowering_revision: Some(crate::fluid::REVISION.into()),
            standard_rock_inputs: None,
            standard_rock_unit_input: None,
            water_inputs: None,
            water_mixed_inputs: None,
            water_waves_inputs: None,
        };
        crate::fluid::validate_identity(&i)?;
        Ok(i)
    }
    fn canonical(&self) -> Result<Self, ShaderError> {
        if self.source_profile == crate::terrain_fixture::PROFILE
            || self.source_profile == crate::terrain_scene::PROFILE
        {
            return Err(ShaderError::Unsupported(
                "Terrain fixture requires its source-reconstructing cache and actual owned inputs"
                    .into(),
            ));
        }
        if self.schema != 1
            || self.converter_revision != CONVERTER_REVISION
            || self.naga_version != NAGA_VERSION
            || self.target != WGSL_TARGET
        {
            return Err(ShaderError::Unsupported(
                "cache schema/converter/target version".into(),
            ));
        }
        for hash in [
            &self.original_resource_sha256,
            &self.original_dxbc_sha256,
            &self.compiler.module_sha256,
            &self.compiler.declared_upstream_archive_sha256,
            &self.translated_spirv_sha256,
        ] {
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            {
                return Err(ShaderError::Invalid("cache identity SHA-256".into()));
            }
        }
        let mut result = self.clone();
        if result.source_profile == crate::standard_rock_unit::PROFILE_ID {
            crate::standard_rock_unit::validate_identity(&result)?;
        } else if result.standard_rock_unit_input.is_some() {
            return Err(ShaderError::Unsupported(
                "UNIT capability on unrelated source".into(),
            ));
        }

        if result.source_profile == crate::standard_rock::PROFILE_ID {
            crate::standard_rock::validate_identity(&result)?;
        } else if result.standard_rock_inputs.is_some() {
            return Err(ShaderError::Unsupported(
                "Standard rock capabilities on unrelated source".into(),
            ));
        }
        if result.source_profile == crate::water_waves::PROFILE_ID {
            crate::water_waves::validate_identity(&result)?;
        } else if result.water_waves_inputs.is_some() {
            return Err(ShaderError::Unsupported(
                "Waves26 capability on unrelated source".into(),
            ));
        }
        if result.source_profile == crate::water_mixed::PROFILE_ID {
            crate::water_mixed::validate_identity(&result)?;
        } else if result.water_mixed_inputs.is_some() {
            return Err(ShaderError::Unsupported(
                "mixed Water capability on unrelated source".into(),
            ));
        }
        if result.source_profile == crate::water::PROFILE_ID {
            crate::water::validate_identity(&result)?;
        } else if result.water_inputs.is_some() {
            return Err(ShaderError::Unsupported(
                "Water inputs on unrelated source".into(),
            ));
        }
        if result.display_register_revision.is_some()
            && result.source_profile
                != crate::display::profile(crate::display::DisplayGraphics::BloomApply2).identity
        {
            return Err(ShaderError::Unsupported(
                "Apply2 register revision on unrelated profile".into(),
            ));
        }
        if result.source_profile.starts_with("original-fluid-") {
            crate::fluid::validate_identity(&result)?;
        } else if result.fluid_domain.is_some() || result.fluid_lowering_revision.is_some() {
            return Err(ShaderError::Unsupported(
                "fluid capability on unrelated source".into(),
            ));
        }
        if result.source_profile == crate::resolve::PROFILE_ID {
            crate::resolve::validate_identity(&result)?;
        }
        if result.source_profile == crate::display::compute_profile().identity {
            crate::display::validate_compute_identity(&result)?;
        } else if result.source_profile.starts_with("accepted177-display-") {
            crate::display::validate_graphics_identity(&result)?;
        } else if result.lut_storage_view.is_some() {
            return Err(ShaderError::Unsupported(
                "LUT descriptor on unrelated profile".into(),
            ));
        }
        result
            .additional_null_srv_fixtures
            .sort_by_key(|f| (f.group, f.binding));
        if !result.additional_null_srv_fixtures.is_empty() {
            crate::null_srv::validate_additional_set(
                &result.source_profile,
                &result.additional_null_srv_fixtures,
            )?;
            if result.null_srv_fixture.is_none() {
                return Err(ShaderError::Invalid("primary null fixture required".into()));
            }
        }
        if let Some(fixture) = &result.null_srv_fixture {
            fixture.validate()?;
            if fixture.rule_revision != crate::null_srv::REVISION {
                return Err(ShaderError::Invalid(
                    "primary null fixture must use t39 rule".into(),
                ));
            }
            let profile = crate::null_srv::material_profile(&fixture.profile)?;
            if fixture.profile != result.source_profile
                || fixture.original_dxbc_sha256 != result.original_dxbc_sha256
                || result.original_resource_sha256 != profile.resource_sha256
                || result.source_stage != "ps"
                || result.source_uri != format!("d2rvs://{}/ps.dxbc", profile.identity)
                || result.translated_spirv_sha256
                    != crate::null_srv::expected_spirv(&profile.identity)
                || result.descriptor_remap_revision
                    != crate::compiler::descriptor_remap_revision(&profile)
            {
                return Err(ShaderError::Invalid(
                    "cache null fixture source mismatch".into(),
                ));
            }
        }
        result
            .typed_buffer_views
            .sort_by_key(|v| (v.group, v.binding));
        if result
            .typed_buffer_views
            .windows(2)
            .any(|v| (v[0].group, v[0].binding) == (v[1].group, v[1].binding))
        {
            return Err(ShaderError::Invalid("duplicate typed source views".into()));
        }
        for view in &result.typed_buffer_views {
            view.range()?;
        }
        result
            .options
            .r32_uint_bindings
            .sort_by_key(|b| (b.group, b.binding));
        if result
            .options
            .r32_uint_bindings
            .windows(2)
            .any(|b| (b[0].group, b[0].binding) == (b[1].group, b[1].binding))
        {
            return Err(ShaderError::Invalid(
                "duplicate source view contracts".into(),
            ));
        }
        Ok(result)
    }
    pub fn key(&self) -> Result<String, ShaderError> {
        Ok(sha256(
            &serde_json::to_vec(&self.canonical()?)
                .map_err(|e| ShaderError::Invalid(e.to_string()))?,
        ))
    }
}
#[derive(Serialize, Deserialize)]
struct Payload {
    identity: CacheIdentity,
    artifact: ConvertedShader,
    lowered: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
struct Envelope {
    payload_sha256: String,
    payload: Vec<u8>,
}
pub(crate) fn validate(
    identity: &CacheIdentity,
    artifact: &ConvertedShader,
    lowered: &[u8],
) -> Result<(), ShaderError> {
    let canonical = identity.canonical()?;
    crate::source_attestation::verify_known_final(&canonical, artifact, lowered)?;
    if identity.standard_rock_unit_input.is_some() {
        crate::standard_rock_unit::validate_artifact(identity, artifact, lowered)?;
    } else if artifact.standard_rock_unit_lowering.is_some() {
        return Err(ShaderError::Unsupported(
            "UNIT report on unrelated source".into(),
        ));
    }
    if identity.standard_rock_inputs.is_some() {
        crate::standard_rock::validate_artifact(identity, artifact, lowered)?;
    } else if identity.standard_rock_unit_input.is_none()
        && (artifact.standard_rock_relational.is_some()
            || !artifact.standard_rock_null_lowerings.is_empty())
    {
        return Err(ShaderError::Invalid(
            "Standard rock report on unrelated source".into(),
        ));
    }
    match (
        &identity.water_waves_inputs,
        &artifact.water_waves_lowering,
    ) {
        (None, None) => {}
        (Some(_), Some(_)) => crate::water_waves::validate_artifact(identity, artifact, lowered)?,
        _ => {
            return Err(ShaderError::Invalid(
                "Waves26 identity/report presence".into(),
            ));
        }
    }
    if identity.water_mixed_inputs.is_some() {
        crate::water_mixed::validate_artifact(identity, artifact, lowered)?;
    } else if identity.water_inputs.is_some() {
        crate::water::validate_artifact(identity, artifact, lowered)?;
    } else if !artifact.water_null_lowerings.is_empty() {
        return Err(ShaderError::Invalid(
            "Water reports on unrelated source".into(),
        ));
    }
    match (
        &identity.fluid_domain,
        &artifact.fluid_storage_lowering,
        &artifact.fluid_register_lowering,
    ) {
        (None, None, None) => {}
        (Some(domain), Some(storage), Some(registers)) => {
            crate::fluid::validate_reports(domain.stage, storage, registers)?;
            if artifact.lowered_sha256 != crate::fluid::expected_lowered(domain.stage) {
                return Err(ShaderError::Invalid(
                    "exact fluid final lowered hash".into(),
                ));
            }
            if &storage.domain != domain
                || storage.revision != crate::fluid_storage::REVISION
                || registers.revision != crate::fluid_registers::REVISION
                || storage.input_sha256 != identity.translated_spirv_sha256
                || storage.output_sha256 != registers.input_sha256
                || registers.input_sha256 != crate::fluid_registers::input_sha(domain.stage)
                || registers.storage_class != 6
                || !storage.original_numeric_control_shared_memory_unchanged
                || artifact.integer_legalization.floating_instructions_changed != 0
            {
                return Err(ShaderError::Invalid(
                    "fluid source/domain/transport report chain".into(),
                ));
            }
            let expected = match domain.stage {
                crate::fluid::FluidStage::Update0 => [64, 1, 1],
                _ => [8, 8, 1],
            };
            if artifact.layout.entry_points.len() != 1
                || artifact.layout.entry_points[0].stage != "Compute"
                || artifact.layout.entry_points[0].workgroup_size != Some(expected)
            {
                return Err(ShaderError::Invalid(
                    "original fluid workgroup mismatch".into(),
                ));
            }
        }
        _ => {
            return Err(ShaderError::Invalid(
                "fluid capability/report presence mismatch".into(),
            ));
        }
    }
    match (
        &identity.display_register_revision,
        &artifact.display_register_lowering,
    ) {
        (None, None) => {}
        (Some(revision), Some(report)) => {
            report.validate()?;
            if revision != crate::display_apply_registers::REVISION
                || report.revision != *revision
                || report.original_sha != identity.translated_spirv_sha256
                || report.original_sha != crate::display_apply_registers::SOURCE
                || report.candidate_sha != crate::display_apply_registers::OUTPUT
                || artifact.lowered_sha256 != report.candidate_sha
                || report.private_variables != [8, 9, 10, 11, 27]
                || report.cloned_types.len() != 7
                || report.casts.len() != 19
                || report.protected_operations.len() != 5
                || report.output_rgb_stores.len() != 3
                || report.skipped_self_writeback != Some((33, 3))
                || report.original_private_storage_class != 6
                || !report.source_numeric_operations_unchanged
            {
                return Err(ShaderError::Invalid(
                    "Apply2 register identity/report mismatch".into(),
                ));
            }
        }
        _ => {
            return Err(ShaderError::Invalid(
                "Apply2 register revision/report presence mismatch".into(),
            ));
        }
    }
    if artifact.null_srv_lowering.as_ref().map(|r| &r.fixture) != identity.null_srv_fixture.as_ref()
        || artifact
            .null_srv_lowering
            .as_ref()
            .is_some_and(|r| r.input_sha256 != identity.translated_spirv_sha256)
    {
        return Err(ShaderError::Invalid("cache null fixture mismatch".into()));
    }
    let report_fixtures = artifact
        .additional_null_srv_lowerings
        .iter()
        .map(|r| r.fixture.clone())
        .collect::<Vec<_>>();
    if report_fixtures != identity.canonical()?.additional_null_srv_fixtures {
        return Err(ShaderError::Invalid(
            "cache additional null-image fixtures mismatch".into(),
        ));
    }
    if !report_fixtures.is_empty() {
        let mut previous = &artifact
            .null_srv_lowering
            .as_ref()
            .ok_or_else(|| ShaderError::Invalid("primary null report absent".into()))?
            .output_sha256;
        for r in &artifact.additional_null_srv_lowerings {
            if &r.input_sha256 != previous {
                return Err(ShaderError::Invalid(
                    "null-image report chain mismatch".into(),
                ));
            }
            previous = &r.output_sha256;
        }
    }
    let mut report_views = artifact
        .typed_buffer_lowering
        .as_ref()
        .map(|r| r.views.iter().map(|v| v.view.clone()).collect::<Vec<_>>())
        .unwrap_or_default();
    report_views.sort_by_key(|v| (v.group, v.binding));
    if report_views != identity.canonical()?.typed_buffer_views {
        return Err(ShaderError::Invalid(
            "cache typed source-view contract mismatch".into(),
        ));
    }
    if artifact.converter_revision != identity.converter_revision
        || artifact.naga_version != identity.naga_version
        || artifact.input_sha256 != identity.translated_spirv_sha256
        || artifact.lowered_sha256 != sha256(lowered)
        || artifact.wgsl_sha256 != sha256(artifact.wgsl.as_bytes())
        || !artifact.cpu_validated
        || artifact.gpu_equivalence_proved
    {
        return Err(ShaderError::Invalid(
            "cache artifact identity/hash/unsupported GPU claim".into(),
        ));
    }
    // Scope is accepted-lowered -> WGSL. Keep every original/family/variant
    // admission gate above; this is not universal DXBC provenance attestation.
    crate::cache_wgsl::verify(lowered, &artifact.wgsl)?;
    let module = naga::front::wgsl::parse_str(&artifact.wgsl)
        .map_err(|e| ShaderError::Validation(format!("cached WGSL: {e:?}")))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| ShaderError::Validation(format!("cached WGSL validation: {e:?}")))?;
    let usage = if identity.additional_null_srv_fixtures.is_empty()
        && identity.source_profile != crate::resolve::PROFILE_ID
        && !identity.source_profile.starts_with("accepted177-display-")
        && !identity.source_profile.starts_with("original-fluid-")
        && identity.source_profile != crate::standard_rock::PROFILE_ID
        && identity.source_profile != crate::standard_rock_unit::PROFILE_ID
        && identity.source_profile != crate::water_mixed::PROFILE_ID
        && identity.source_profile != crate::water::PROFILE_ID
        && identity.source_profile != crate::water_waves::PROFILE_ID
    {
        Vec::new()
    } else {
        crate::reflection::entrypoint_resource_usage(&module, &info)?
    };
    if artifact.material_entrypoint_resource_usage != usage {
        return Err(ShaderError::Invalid(
            "cache material entrypoint usage mismatch".into(),
        ));
    }
    if identity.standard_rock_inputs.is_some()
        || identity.standard_rock_unit_input.is_some()
        || identity.fluid_domain.is_some()
        || identity.water_mixed_inputs.is_some()
        || identity.water_inputs.is_some()
        || identity.water_waves_inputs.is_some()
    {
        let mut actual = crate::reflection::reflect(&module)?;
        let mut declared = artifact.layout.clone();
        if let Some(inputs) = &identity.water_mixed_inputs {
            for view in &inputs.views {
                let r = actual
                    .resources
                    .iter_mut()
                    .find(|r| r.group == view.group && r.binding == view.binding)
                    .ok_or_else(|| ShaderError::Invalid("mixed Water view absent".into()))?;
                r.source_view_format = Some(format!("{:?}", view.format));
            }
        }
        if let Some(inputs) = &identity.water_inputs {
            for view in &inputs.views {
                let resource = actual
                    .resources
                    .iter_mut()
                    .find(|r| r.group == view.group && r.binding == view.binding)
                    .ok_or_else(|| ShaderError::Invalid("Water view reflection absent".into()))?;
                resource.source_view_format = Some(format!("{:?}", view.format));
            }
        }
        if let Some(inputs) = &identity.standard_rock_inputs {
            for view in &inputs.views {
                let r = actual
                    .resources
                    .iter_mut()
                    .find(|r| r.group == view.group && r.binding == view.binding)
                    .ok_or_else(|| ShaderError::Invalid("Standard rock view absent".into()))?;
                r.source_view_format = Some(format!("{:?}", view.format));
            }
        }
        if let Some(inputs) = &identity.standard_rock_unit_input {
            for view in &identity.typed_buffer_views {
                let r = actual
                    .resources
                    .iter_mut()
                    .find(|r| r.group == view.group && r.binding == view.binding)
                    .ok_or_else(|| ShaderError::Invalid("UNIT view absent".into()))?;
                r.source_view_format = Some(format!("{:?}", view.format));
            }
            let _ = inputs;
        }
        for r in &mut actual.resources {
            r.name = None
        }
        for r in &mut declared.resources {
            r.name = None
        }
        if serde_json::to_value(&actual).map_err(|e| ShaderError::Invalid(e.to_string()))?
            != serde_json::to_value(&declared).map_err(|e| ShaderError::Invalid(e.to_string()))?
        {
            return Err(ShaderError::Invalid(
                "source reflected resources/interface mismatch".into(),
            ));
        }
    }
    match (
        &identity.lut_storage_view,
        &artifact.display_storage_lowering,
    ) {
        (None, None) => {}
        (Some(view), Some(report)) => {
            view.validate(&identity.compiler)?;
            if &report.view != view
                || report.input_sha256 != identity.translated_spirv_sha256
                || report.output_sha256
                    != "af8014c2a9b6ae55587d9e4e57ca6ef7c17d26590a67be9f1d5456d5d60e360d"
                || report.original_instructions != 2190
                || report.other_instructions_unchanged != 2188
                || report.image_type_id != 25
                || report.variable_id != 27
                || report.load_id != 1621
                || report.write_count != 1
                || report.image_format_from != 0
                || report.image_format_to != 2
                || report.capability_removed != 56
                || !report.arithmetic_controlflow_and_bounds_unchanged
            {
                return Err(ShaderError::Invalid(
                    "compute storage declaration report mismatch".into(),
                ));
            }
            let mut actual = crate::reflection::reflect(&module)?;
            let mut declared = artifact.layout.clone();
            // Naga's WGSL writer sanitizes debug global names (adds '_').
            // Resource identity is group/binding/type/size, never that label.
            for r in &mut actual.resources {
                r.name = None
            }
            for r in &mut declared.resources {
                r.name = None
            }
            if serde_json::to_value(&actual).map_err(|e| ShaderError::Invalid(e.to_string()))?
                != serde_json::to_value(&declared)
                    .map_err(|e| ShaderError::Invalid(e.to_string()))?
                || actual.entry_points.len() != 1
                || actual.entry_points[0].stage != "Compute"
                || actual.entry_points[0].workgroup_size != Some([8, 8, 8])
            {
                return Err(ShaderError::Invalid(
                    "compute reflected layout/workgroup mismatch".into(),
                ));
            }
        }
        _ => {
            return Err(ShaderError::Invalid(
                "compute storage capability/report presence mismatch".into(),
            ));
        }
    }
    Ok(())
}
/// Atomic, no-overwrite publication via a same-directory temporary hard link.
/// A filesystem without hard links returns an error; partial cache data is not used.
pub fn store(
    directory: &Path,
    identity: &CacheIdentity,
    artifact: &ConvertedShader,
    lowered: &[u8],
) -> Result<(), ShaderError> {
    validate(identity, artifact, lowered)?;
    let key = identity.key()?;
    fs::create_dir_all(directory)?;
    let final_path = directory.join(format!("{key}.json"));
    if final_path.exists() {
        let _ = load(directory, identity)?
            .ok_or_else(|| ShaderError::Invalid("cache disappeared".into()))?;
        return Ok(());
    }
    let payload = serde_json::to_vec(&Payload {
        identity: identity.canonical()?,
        artifact: artifact.clone(),
        lowered: lowered.to_vec(),
    })
    .map_err(|e| ShaderError::Invalid(e.to_string()))?;
    let encoded = serde_json::to_vec(&Envelope {
        payload_sha256: sha256(&payload),
        payload,
    })
    .map_err(|e| ShaderError::Invalid(e.to_string()))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| ShaderError::Invalid(e.to_string()))?
        .as_nanos();
    let temporary = directory.join(format!(".{key}-{}-{nonce}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&encoded)?;
        file.sync_all()?;
        drop(file);
        match fs::hard_link(&temporary, &final_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = load(directory, identity)?
                    .ok_or_else(|| ShaderError::Invalid("cache disappeared".into()))?;
                Ok(())
            }
            Err(e) => Err(ShaderError::Io(e)),
        }
    })();
    let _ = fs::remove_file(&temporary);
    result
}
pub fn load(
    directory: &Path,
    identity: &CacheIdentity,
) -> Result<Option<(ConvertedShader, Vec<u8>)>, ShaderError> {
    let path = directory.join(format!("{}.json", identity.key()?));
    let metadata = match fs::metadata(&path) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if metadata.len() > 32 * 1024 * 1024 {
        return Err(ShaderError::Invalid("cache extent".into()));
    }
    let envelope: Envelope = serde_json::from_slice(&fs::read(path)?)
        .map_err(|e| ShaderError::Invalid(format!("cache envelope: {e}")))?;
    if envelope.payload_sha256 != sha256(&envelope.payload) {
        return Err(ShaderError::Invalid("cache payload checksum".into()));
    }
    let payload: Payload = serde_json::from_slice(&envelope.payload)
        .map_err(|e| ShaderError::Invalid(format!("cache payload: {e}")))?;
    if payload.identity.key()? != identity.key()? {
        return Err(ShaderError::Invalid("cache identity mismatch".into()));
    }
    validate(identity, &payload.artifact, &payload.lowered)?;
    Ok(Some((payload.artifact, payload.lowered)))
}
