//! Deterministic, narrowly supported original-shader conversion.
//!
//! Source bytecode is never bundled. CPU validation does not establish GPU parity.

#[cfg(feature = "in-process")]
pub mod actor;
#[cfg(feature = "in-process")]
pub mod cache;
#[cfg(feature = "in-process")]
mod cache_wgsl;
pub mod compiler;
#[cfg(feature = "in-process")]
pub mod display;
#[cfg(feature = "in-process")]
pub mod display_apply_registers;
#[cfg(feature = "in-process")]
pub mod display_pair_input;
#[cfg(feature = "in-process")]
pub mod display_storage;
#[cfg(feature = "in-process")]
pub mod draw;
#[cfg(feature = "in-process")]
pub mod fluid;
#[cfg(feature = "in-process")]
pub mod fluid_registers;
#[cfg(feature = "in-process")]
pub mod fluid_storage;
#[cfg(feature = "in-process")]
pub mod integer;
#[cfg(feature = "in-process")]
pub mod light_grid_selection;
pub mod isnan;
pub mod image_coordinate_types;
#[cfg(feature = "in-process")]
pub mod link;
pub mod lower;
#[cfg(feature = "in-process")]
pub mod null_srv;
pub mod reflection;
#[cfg(feature = "in-process")]
pub mod resolve;
#[cfg(feature = "in-process")]
mod source_attestation;
#[cfg(feature = "in-process")]
pub mod standard_rock;
#[cfg(feature = "in-process")]
pub mod standard_rock_instance;
#[cfg(feature = "in-process")]
pub mod standard_rock_relational;
#[cfg(feature = "in-process")]
pub mod standard_rock_unit;
#[cfg(feature = "in-process")]
pub mod standard_rock_unit_ir;
pub mod terrain;
#[cfg(feature = "in-process")]
pub mod terrain_compare;
mod terrain_compose;
#[cfg(feature = "in-process")]
pub mod terrain_compute;
#[cfg(feature = "in-process")]
pub mod terrain_fixture;
#[cfg(feature = "in-process")]
pub mod terrain_pixel;
#[cfg(feature = "in-process")]
pub mod terrain_scene;
mod terrain_tokens;
#[cfg(feature = "in-process")]
pub mod topology;
#[cfg(feature = "in-process")]
pub mod typed_buffer;
#[cfg(feature = "in-process")]
pub mod water;
#[cfg(feature = "in-process")]
pub mod water_mixed;
#[cfg(feature = "in-process")]
pub mod water_waves;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const CONVERTER_REVISION: &str = "d2r-shader192-buffer-draw-int-tri-actor-null-v3";
pub const NAGA_VERSION: &str = "31.0.0";

#[derive(Debug, Error)]
pub enum ShaderError {
    #[error("invalid shader: {0}")]
    Invalid(String),
    #[error("unsupported shader construct: {0}")]
    Unsupported(String),
    #[error("shader validation: {0}")]
    Validation(String),
    #[error("shader I/O: {0}")]
    Io(#[from] std::io::Error),
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BufferBinding {
    pub group: u32,
    pub binding: u32,
    pub original_register: String,
    /// A declared source resource-view contract, not inferred from Unknown format.
    pub format: String,
}

#[cfg(feature = "in-process")]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversionOptions {
    pub r32_uint_bindings: Vec<BufferBinding>,
    pub draw_base_instance: Option<draw::DrawBaseInstanceBinding>,
    pub triangle_list_only: bool,
}

#[cfg(feature = "in-process")]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConvertedShader {
    pub converter_revision: String,
    pub naga_version: String,
    pub input_sha256: String,
    pub lowered_sha256: String,
    pub wgsl_sha256: String,
    pub wgsl: String,
    pub lowering: lower::LoweringReport,
    pub draw_lowering: Option<draw::DrawLoweringReport>,
    pub integer_legalization: integer::IntegerReport,
    pub point_size_lowering: Option<topology::PointSizeReport>,
    #[serde(default)]
    pub typed_buffer_lowering: Option<typed_buffer::TypedBufferReport>,
    #[serde(default)]
    pub null_srv_lowering: Option<null_srv::NullSrvReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_null_srv_lowerings: Vec<null_srv::NullSrvReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_entrypoint_resource_usage: Vec<reflection::ResourceUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_storage_lowering: Option<display_storage::StorageFormatReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_register_lowering: Option<display_apply_registers::Report>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_storage_lowering: Option<fluid_storage::FluidStorageReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_register_lowering: Option<fluid_registers::FluidRegisterReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_rock_relational: Option<standard_rock_relational::Report>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standard_rock_null_lowerings: Vec<null_srv::NullSrvReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_rock_unit_lowering: Option<standard_rock_unit_ir::Report>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub water_null_lowerings: Vec<null_srv::NullSrvReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[serde(rename = "water_waves26_lowering")]
    pub water_waves_lowering: Option<water_waves::Report>,
    pub layout: reflection::ShaderLayout,
    pub cpu_validated: bool,
    pub gpu_equivalence_proved: bool,
}

#[cfg(feature = "in-process")]
pub fn convert_spirv(
    bytes: &[u8],
    options: &ConversionOptions,
) -> Result<(ConvertedShader, Vec<u8>), ShaderError> {
    convert_spirv_with_buffer_views(bytes, options, &[])
}
#[cfg(feature = "in-process")]
pub fn convert_spirv_with_buffer_views(
    bytes: &[u8],
    options: &ConversionOptions,
    views: &[typed_buffer::StorageView],
) -> Result<(ConvertedShader, Vec<u8>), ShaderError> {
    convert_inner(bytes, options, views, None, false)
}

#[cfg(feature = "in-process")]
/// Explicit same-input accepted-host null fixture; never inferred from absence.
pub fn convert_actor_with_null_fixture(
    bytes: &[u8],
    profile: &compiler::OriginalProfile,
    options: &ConversionOptions,
    views: &[typed_buffer::StorageView],
    fixture: &null_srv::NullSrvFixture,
) -> Result<(ConvertedShader, Vec<u8>), ShaderError> {
    let (specialized, report) = null_srv::lower(bytes, profile, fixture)?;
    let (mut artifact, lowered) = convert_inner(&specialized, options, views, Some(report), false)?;
    artifact.input_sha256 = sha256(bytes);
    Ok((artifact, lowered))
}

#[cfg(feature = "in-process")]
/// Complete explicit accepted-host null image capabilities for the four exact
/// reviewed material stages, ready for a Bevy source-material extension.
pub fn convert_actor_with_material_null_fixtures(
    bytes: &[u8],
    profile: &compiler::OriginalProfile,
    options: &ConversionOptions,
    views: &[typed_buffer::StorageView],
    primary: &null_srv::NullSrvFixture,
    additional: &[null_srv::NullSrvFixture],
) -> Result<(ConvertedShader, Vec<u8>), ShaderError> {
    let (specialized, first, reports) = null_srv::lower_all(bytes, profile, primary, additional)?;
    let (mut artifact, lowered) = convert_inner(&specialized, options, views, Some(first), true)?;
    artifact.input_sha256 = sha256(bytes);
    artifact.additional_null_srv_lowerings = reports;
    Ok((artifact, lowered))
}

#[cfg(feature = "in-process")]
fn convert_inner(
    bytes: &[u8],
    options: &ConversionOptions,
    views: &[typed_buffer::StorageView],
    null_report: Option<null_srv::NullSrvReport>,
    collect_material_usage: bool,
) -> Result<(ConvertedShader, Vec<u8>), ShaderError> {
    let (initial, typed_report) = if views.is_empty() {
        (bytes.to_vec(), None)
    } else {
        let (data, report) = typed_buffer::lower(bytes, views)?;
        (data, Some(report))
    };
    let (lowered, report) = lower::lower_r32_uint_x_only(&initial, &options.r32_uint_bindings)?;
    let (lowered, draw_report) =
        draw::lower_base_instance(&lowered, options.draw_base_instance.as_ref())?;
    let (lowered, integer_report) = integer::legalize_integer_kinds(&lowered)?;
    let (lowered, point_report) = topology::lower_point_size(&lowered, options.triangle_list_only)?;
    let compiler::FinalSpirvEmission { module, wgsl } = compiler::emit_final_spirv(&lowered)?;
    let mut layout = reflection::reflect(&module)?;
    for binding in &report.bindings {
        if let Some(resource) = layout
            .resources
            .iter_mut()
            .find(|r| r.group == binding.source.group && r.binding == binding.source.binding)
        {
            resource.source_view_format = Some(binding.source.format.clone());
        }
    }
    if let Some(typed) = &typed_report {
        for binding in &typed.views {
            if let Some(resource) = layout
                .resources
                .iter_mut()
                .find(|r| r.group == binding.view.group && r.binding == binding.view.binding)
            {
                resource.source_view_format = Some(format!("{:?}", binding.view.format));
            }
        }
    }
    let reparsed = naga::front::wgsl::parse_str(&wgsl)
        .map_err(|e| ShaderError::Validation(format!("WGSL reparse: {e:?}")))?;
    let revalidated = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&reparsed)
    .map_err(|e| ShaderError::Validation(format!("WGSL revalidation: {e:?}")))?;
    let usage = if collect_material_usage {
        reflection::entrypoint_resource_usage(&reparsed, &revalidated)?
    } else {
        Vec::new()
    };
    Ok((
        ConvertedShader {
            converter_revision: CONVERTER_REVISION.into(),
            naga_version: NAGA_VERSION.into(),
            input_sha256: sha256(bytes),
            lowered_sha256: sha256(&lowered),
            wgsl_sha256: sha256(wgsl.as_bytes()),
            wgsl,
            lowering: report,
            draw_lowering: draw_report,
            integer_legalization: integer_report,
            point_size_lowering: point_report,
            typed_buffer_lowering: typed_report,
            null_srv_lowering: null_report,
            additional_null_srv_lowerings: Vec::new(),
            material_entrypoint_resource_usage: usage,
            display_storage_lowering: None,
            display_register_lowering: None,
            fluid_storage_lowering: None,
            fluid_register_lowering: None,
            standard_rock_relational: None,
            standard_rock_null_lowerings: Vec::new(),
            standard_rock_unit_lowering: None,
            water_null_lowerings: Vec::new(),
            water_waves_lowering: None,
            layout,
            cpu_validated: true,
            gpu_equivalence_proved: false,
        },
        lowered,
    ))
}

#[cfg(test)]
mod display_tests;
#[cfg(test)]
mod fluid_tests;
#[cfg(test)]
mod null_srv_tests;
#[cfg(test)]
mod resolve_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod typed_buffer_tests;
#[cfg(test)]
mod water_tests;
#[cfg(test)]
mod water_waves_tests;

#[cfg(test)]
mod standard_rock_tests;

#[cfg(test)]
mod standard_rock_unit_tests;

#[cfg(test)]
mod cache_wgsl_tests;

#[cfg(test)]
mod source_attestation_tests;

#[cfg(test)]
mod terrain_tests;
