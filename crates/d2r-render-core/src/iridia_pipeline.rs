//! Shader modules from translated original shaders (`ShaderPayload`) on the renderer's own device.
use crate::{need,Error,Result};
use d2r_shader_iridia::shader_payload::ShaderPayload;
use std::borrow::Cow;
fn bad(e:impl ToString)->Error {Error::Invalid(e.to_string())}
/// The shader-module factory of the renderer stages that consume translated original shaders.
/// Imported final stock IR goes directly through safe wgpu validation; no WGSL conversion.
pub fn create_shader_module(device:&wgpu::Device,payload:&ShaderPayload,stage:naga::ShaderStage,entry:&str)->Result<wgpu::ShaderModule>{
    payload.validate().map_err(bad)?;
    let m=payload.module().map_err(bad)?;
    need(m.entry_points.len()==1&&m.entry_points[0].stage==stage&&m.entry_points[0].name==entry,"final module stage/entry mismatch")?;
    if stage==naga::ShaderStage::Compute {
        let size=m.entry_points[0].workgroup_size;let l=device.limits();
        need(size[0]<=l.max_compute_workgroup_size_x&&size[1]<=l.max_compute_workgroup_size_y&&size[2]<=l.max_compute_workgroup_size_z&&size.iter().map(|n|u64::from(*n)).product::<u64>()<=u64::from(l.max_compute_invocations_per_workgroup),"actual device workgroup limits")?;
    }
    Ok(crate::shader_checks::game_module(device,wgpu::ShaderModuleDescriptor{label:Some("iridia104 final reflected module"),source:wgpu::ShaderSource::Naga(Cow::Owned(m))}))
}
