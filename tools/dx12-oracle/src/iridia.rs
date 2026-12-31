//! A separately versioned, exact Iridia Ice case. No legacy cache identity.
use crate::{
    Result, need,
    paired::{Fixture, PairedPrograms},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
pub const CASE: &str = "d2r-oracle55-iridia-ice-core06-resources06-v1";
pub const PAIR_SHA: &str = "d59ca88600bea1c64e7063771e79fa31f2f4aa006b08a92bf433de8a868b6e98";
const PROFILE: &str = "ice-bolt-original-mesh-snapshot-profile1";
const VS: &str = "2babfc57080b5033e58490aef43f90eb1952207599a55b2353b864f07b237cc0";
const PS: &str = "cb1a5b1b09ec5059f94b74173781dfff6b1092ccae8a872c09026c40696037bd";
fn hash(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
fn checksum(v: &Value) -> Result<String> {
    Ok(hash(&serde_json::to_vec(v)?))
}
fn expected_source(vertex: bool) -> Value {
    if vertex {
        json!({"path":"data/hd/shaders/vs_popcorn_uber_mesh_v.bin","resource_sha256":"f0d42cec62e831f91be554efec73dd5b1cca5ddea8d51b0a57f9e94f724c8c88","resource_bytes":11160780,"offset":8352384,"byte_count":3868,"dxbc_sha256":VS,"stage":"vertex"})
    } else {
        json!({"path":"data/hd/shaders/ps_popcorn_uber_mesh_p.bin","resource_sha256":"e5a8b7faba59e4adcc3f7fba58afc9cd8a6877853bee51cc8572aea30c323a2b","resource_bytes":26001380,"offset":19259764,"byte_count":4560,"dxbc_sha256":PS,"stage":"fragment"})
    }
}
fn expected_resources(vertex: bool) -> Value {
    let group = if vertex { 0 } else { 1 };
    let mut rows = vec![];
    for (register, size) in if vertex {
        vec![(3, 272), (4, 288), (10, 16)]
    } else {
        vec![(4, 112), (10, 224)]
    } {
        rows.push(json!({"class":"constant_buffer","register":register,"space":0,"count":1,"group":group,"binding":register,"resource":{"kind":"constant_buffer","bound_bytes":size}}));
    }
    if vertex {
        rows.push(json!({"class":"shader_resource","register":4,"space":0,"count":1,"group":0,"binding":36,"resource":{"kind":"raw_buffer","view":{"source_first_element":0,"source_num_elements":128,"source_stride_bytes":4,"source_resource_bytes":512}}}));
    } else {
        for register in [5, 6, 7, 8, 10] {
            rows.push(json!({"class":"sampler","register":register,"space":0,"count":1,"group":1,"binding":64+register,"resource":{"kind":"sampler","comparison":false}}));
        }
        for register in [10, 11, 12, 13, 17] {
            rows.push(json!({"class":"shader_resource","register":register,"space":0,"count":1,"group":1,"binding":32+register,"resource":{"kind":"texture","dimension":"d2","arrayed":false,"multisampled":false,"sample":"float"}}));
        }
    }
    json!({"revision":"d2r-iridia-explicit-resources52-v1","resources":rows})
}
fn target() -> Value {
    json!({"revision":"d2r-iridia50-target-v1","backend":"dx12","max_bind_groups":4,"max_bindings_per_bind_group":1000,"max_uniform_buffer_binding_size":65536,"max_storage_buffer_binding_size":134217728})
}
pub(crate) fn validate_device(device: &wgpu::Device, info: &wgpu::AdapterInfo) -> Result<()> {
    let l = device.limits();
    need(
        info.backend == wgpu::Backend::Dx12
            && l.max_bind_groups >= 4
            && l.max_bindings_per_bind_group >= 1000
            && l.max_uniform_buffer_binding_size >= 65536
            && l.max_storage_buffer_binding_size >= 134217728,
        "Actual Iridia55 device does not satisfy frozen DX12 target contract",
    )
}
fn draw() -> Value {
    json!({"revision":"d2r-iridia-explicit-first-instance52-v1","topology":"triangle-list","base_group":0,"base_binding":127})
}
fn draw_manifest() -> Value {
    json!({"revision":"d2r-iridia-explicit-first-instance52-v1","group":0,"binding":127,"uniform_bytes":16,"first_instance_offset":0,"source_body_unchanged":true,"normalization":"wrapping-u32(instance_index-first_instance)"})
}
fn array<'a>(
    module: &'a naga::Module,
    mut ty: naga::Handle<naga::Type>,
) -> Result<&'a naga::TypeInner> {
    for _ in 0..3 {
        match &module.types[ty].inner {
            naga::TypeInner::Struct { members, .. }
                if members.len() == 1 && members[0].offset == 0 =>
            {
                ty = members[0].ty
            }
            other => return Ok(other),
        }
    }
    Err("Unsupported nested candidate buffer representation".into())
}
fn validate_wgsl(text: &str, vertex: bool) -> Result<Value> {
    let m = naga::front::wgsl::parse_str(text).map_err(|e| e.emit_to_string(text))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&m)
    .map_err(|e| e.to_string())?;
    need(
        m.entry_points.len() == 1
            && m.entry_points[0].name == "main"
            && m.entry_points[0].stage
                == if vertex {
                    naga::ShaderStage::Vertex
                } else {
                    naga::ShaderStage::Fragment
                },
        "Candidate exact main entry/stage differs",
    )?;
    let expected: BTreeMap<u32, (&str, u32)> = if vertex {
        [
            (3, ("cb", 272)),
            (4, ("cb", 288)),
            (10, ("cb", 16)),
            (36, ("raw", 512)),
            (127, ("cb", 16)),
        ]
        .into()
    } else {
        [
            (4, ("cb", 112)),
            (10, ("cb", 224)),
            (42, ("image", 0)),
            (43, ("image", 0)),
            (44, ("image", 0)),
            (45, ("image", 0)),
            (49, ("image", 0)),
            (69, ("sampler", 0)),
            (70, ("sampler", 0)),
            (71, ("sampler", 0)),
            (72, ("sampler", 0)),
            (74, ("sampler", 0)),
        ]
        .into()
    };
    let mut seen = BTreeSet::new();
    let mut rows = vec![];
    for (_, g) in m.global_variables.iter() {
        let Some(b) = &g.binding else { continue };
        need(
            b.group == if vertex { 0 } else { 1 },
            "Candidate group differs from exact bound case",
        )?;
        need(seen.insert(b.binding), "Duplicate candidate binding")?;
        let (kind, size) = expected
            .get(&b.binding)
            .ok_or("Unexpected candidate source binding")?;
        let valid = match *kind {
            "cb" => {
                g.space == naga::AddressSpace::Uniform
                    && matches!(array(&m,g.ty)?,naga::TypeInner::Array{base,size:naga::ArraySize::Constant(n),stride:16}if n.get()*16==*size&&matches!(m.types[*base].inner,naga::TypeInner::Vector{size:naga::VectorSize::Quad,scalar:naga::Scalar{kind:naga::ScalarKind::Uint,width:4}}))
            }
            "raw" => {
                g.space
                    == naga::AddressSpace::Storage {
                        access: naga::StorageAccess::LOAD,
                    }
                    && matches!(array(&m,g.ty)?,naga::TypeInner::Array{base,size:naga::ArraySize::Dynamic,stride:4}if m.types[*base].inner==naga::TypeInner::Scalar(naga::Scalar::U32))
            }
            "image" => matches!(
                m.types[g.ty].inner,
                naga::TypeInner::Image {
                    dim: naga::ImageDimension::D2,
                    arrayed: false,
                    class: naga::ImageClass::Sampled {
                        kind: naga::ScalarKind::Float,
                        multi: false
                    }
                }
            ),
            "sampler" => m.types[g.ty].inner == naga::TypeInner::Sampler { comparison: false },
            _ => false,
        };
        need(
            valid,
            "Candidate WGSL buffer extent/type or image/sampler class differs",
        )?;
        rows.push(
            json!({"group":b.group,"binding":b.binding,"kind":kind,"source_bound_bytes":size}),
        );
    }
    need(
        seen == expected.keys().copied().collect(),
        "Candidate omitted required bound resource",
    )?;
    Ok(
        json!({"stock_naga_validated":true,"entry_point":"main","resources":rows,"shader_stage":if vertex{"vertex"}else{"fragment"}}),
    )
}
fn validate_contents(pair: &Value, data: &BTreeMap<String, Vec<u8>>) -> Result<Value> {
    need(
        pair["schema"] == "d2r-iridia50-linked-pair-v1" && pair["profile"] == PROFILE,
        "Unrecognized candidate provider/profile; no legacy identity accepted",
    )?;
    need(
        pair.as_object().is_some_and(|o| o.len() == 5),
        "Candidate pair unknown/missing top-level fields",
    )?;
    let link = &pair["linkage"];
    need(
        link["revision"] == "d2r-iridia-no-padding-semantic-link52-v1"
            && link["topology"] == "triangle-list"
            && link["padding_allowed"] == false
            && link["emitted_notes"] == json!([])
            && link["consumed"].as_array().is_some_and(|a| a.len() == 11),
        "Candidate source linkage/approximation differs",
    )?;
    let mut reports = vec![];
    for vertex in [true, false] {
        let s = &pair[if vertex { "vertex" } else { "fragment" }];
        let id = &s["identity"];
        let resources = expected_resources(vertex);
        let caller = json!({"profile":PROFILE,"resources":resources,"draw":if vertex{draw()}else{Value::Null}});
        need(
            id["schema"] == "d2r-iridia50-cache-v1" && id["source"] == expected_source(vertex),
            "Candidate original resource/permutation/stage identity differs",
        )?;
        let name = if vertex {
            "original-vs.dxbc"
        } else {
            "original-ps.dxbc"
        };
        need(
            data.get(name).is_some_and(|bytes| {
                hash(bytes) == id["source"]["dxbc_sha256"].as_str().unwrap_or("")
            }),
            "Candidate source differs from native original bytes",
        )?;
        need(
            id["iridia_version"] == "0.5.0"
                && id["decoder_version"] == "0.5.0"
                && id["iridia_naga_version"] == "30.0.1"
                && id["stock_naga_version"] == "31.0.0"
                && id["adapter_revision"] == "d2r-iridia50-source-boundary-v1",
            "Unknown Iridia converter revision",
        )?;
        need(
            s["caller_contract"] == caller
                && s["target_capabilities"] == target()
                && s["linked_interface"] == *link,
            "Candidate caller/target/linked interface differs from exact case",
        )?;
        for (field, value) in [
            ("caller_contract_sha256", &s["caller_contract"]),
            ("linked_interface_sha256", &s["linked_interface"]),
            ("target_capabilities_sha256", &s["target_capabilities"]),
        ] {
            need(
                id[field] == checksum(value)?,
                "Candidate metadata checksum differs",
            )?;
        }
        let manifest = &s["manifest"];
        need(
            manifest["stage"] == if vertex { "vertex" } else { "fragment" }
                && manifest["entry_point"] == "main"
                && manifest["stock_naga_validated"] == true
                && manifest["gpu_verified"] == false
                && manifest["outstanding_notes"] == json!([])
                && manifest["draw"] == if vertex { draw_manifest() } else { Value::Null },
            "Candidate stage/draw/unresolved-note receipt differs",
        )?;
        let bindings = &manifest["bindings"];
        need(
            bindings["revision"] == "d2r-iridia-explicit-resources52-v1"
                && bindings["standalone_exact_view_rebase_required"] == true
                && bindings["host_resource_presence_proved"] == false,
            "Candidate resource receipt qualifier differs",
        )?;
        let mut actual = bindings["resources"]
            .as_array()
            .ok_or("Candidate binding rows absent")?
            .clone();
        for row in &mut actual {
            let o = row.as_object_mut().ok_or("Binding row not object")?;
            need(
                o.remove("source_resource_id").is_some(),
                "Source resource id absent",
            )?;
            o.insert("count".into(), json!(1));
        }
        let mut expected = resources["resources"].as_array().unwrap().clone();
        let key = |v: &Value| (v["group"].as_u64(), v["binding"].as_u64());
        actual.sort_by_key(&key);
        expected.sort_by_key(&key);
        need(
            actual == expected,
            "Candidate source-register binding/view manifest differs",
        )?;
        let wgsl = s["wgsl"].as_str().ok_or("Candidate WGSL absent")?;
        need(
            wgsl.len() <= 1024 * 1024 && s["wgsl_sha256"] == hash(wgsl.as_bytes()),
            "Candidate WGSL checksum/extent differs",
        )?;
        reports.push(validate_wgsl(wgsl, vertex)?);
    }
    Ok(
        json!({"case":CASE,"provider":"iridia","new_cache_identity":true,"legacy_identity_constructed":false,"exact_source_views_checked":true,"pre_device_stock_naga":reports,"GPU_used":false,"host_resource_presence_is_separate_oracle_obligation":true}),
    )
}
fn programs(path: &Path, data: &BTreeMap<String, Vec<u8>>) -> Result<(PairedPrograms, String)> {
    need(
        std::fs::metadata(path)?.len() <= 1024 * 1024,
        "Candidate file bound",
    )?;
    let bytes = std::fs::read(path)?;
    need(
        hash(&bytes) == PAIR_SHA,
        "Only exact core-freeze06 Ice candidate admitted by oracle55 case; original cache identities cannot substitute",
    )?;
    let p: Value = serde_json::from_slice(&bytes)?;
    let proof = validate_contents(&p, data)?;
    let stage = |name: &str, field: &str| p[name][field].as_str().unwrap().to_owned();
    Ok((
        PairedPrograms {
            key: format!("{CASE}:{PAIR_SHA}"),
            vertex_wgsl: stage("vertex", "wgsl"),
            fragment_wgsl: stage("fragment", "wgsl"),
            vertex_wgsl_sha256: stage("vertex", "wgsl_sha256"),
            fragment_wgsl_sha256: stage("fragment", "wgsl_sha256"),
            vertex_entry: "main".into(),
            fragment_entry: "main".into(),
            provider: json!({"schema":CASE,"pair_sha256":PAIR_SHA,"pre_device_exact_pair_hash_checked":true,"runtime_device_target_contract_required":target(),"vertex_identity":p["vertex"]["identity"],"fragment_identity":p["fragment"]["identity"],"CPU_contract":proof}),
        },
        PAIR_SHA.into(),
    ))
}
pub fn command(args: &[String]) -> Result<()> {
    let mut values = BTreeMap::new();
    let mut cpu = false;
    let mut i = 0;
    while i < args.len() {
        let key = &args[i];
        if key == "--cpu-check" {
            need(!cpu, "Duplicate CPU switch")?;
            cpu = true;
            i += 1;
            continue;
        }
        need(
            ["--fixture", "--candidate", "--oracle", "--output"].contains(&key.as_str())
                && i + 1 < args.len(),
            "Unknown/missing Iridia55 option",
        )?;
        need(
            values
                .insert(key.clone(), PathBuf::from(&args[i + 1]))
                .is_none(),
            "Repeated Iridia55 option",
        )?;
        i += 2;
    }
    let get = |key: &str| values.get(key).ok_or_else(|| format!("Missing {key}"));
    let f = Fixture::load_with_programs(get("--fixture")?, get("--oracle")?, |data| {
        programs(get("--candidate")?, data)
    })?;
    let output = get("--output")?;
    #[cfg(not(windows))]
    need(
        cpu,
        "Original native DXBC oracle55 GPU execution requires Windows",
    )?;
    if cpu {
        crate::new_output(output)?;
        crate::write_receipt(&output.join("cpu-inputs.json"), &f.cpu_receipt())
    } else {
        crate::paired::execute(&f, output)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn real() -> (Value, BTreeMap<String, Vec<u8>>) {
        let path = std::env::var("D2R_ORACLE_TEST_PAIR")
            .expect("Real frozen core pair required; do not invent positive test WGSL");
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(hash(&bytes), PAIR_SHA);
        let p = serde_json::from_slice(&bytes).unwrap();
        let dir = PathBuf::from(
            std::env::var("D2R_ORACLE_TEST_FIXTURE").expect("Real accepted fixture required"),
        );
        let data = ["original-vs.dxbc", "original-ps.dxbc"]
            .into_iter()
            .map(|n| (n.into(), std::fs::read(dir.join(n)).unwrap()))
            .collect();
        (p, data)
    }
    #[test]
    #[ignore = "Requires exact private core-freeze06 pair and original Ice fixture; run explicitly"]
    fn real_core_pair_contract_and_naga() {
        let (p, d) = real();
        validate_contents(&p, &d).unwrap();
    }
    #[test]
    #[ignore = "Requires exact private core-freeze06 pair and original Ice fixture; run explicitly"]
    fn real_candidate_mutations_are_rejected() {
        let (p, d) = real();
        let mut controls = vec![];
        let mut x = p.clone();
        x["vertex"]["identity"]["source"]["dxbc_sha256"] = json!(PS);
        controls.push(x);
        let mut x = p.clone();
        x["vertex"]["identity"]["source"]["offset"] = json!(0);
        controls.push(x);
        let mut x = p.clone();
        x["vertex"]["caller_contract"]["resources"]["resources"][0]["resource"]["bound_bytes"] =
            json!(4096);
        controls.push(x);
        let mut x = p.clone();
        x["vertex"]["manifest"]["draw"]["first_instance_offset"] = json!(4);
        controls.push(x);
        let mut x = p.clone();
        x["linkage"]["padding_allowed"] = json!(true);
        controls.push(x);
        let mut x = p.clone();
        x["fragment"]["manifest"]["outstanding_notes"] = json!(["unresolved"]);
        controls.push(x);
        let mut x = p.clone();
        x["schema"] = json!("legacy-linked-pair");
        controls.push(x);
        for x in controls {
            assert!(validate_contents(&x, &d).is_err());
        }
    }
    #[test]
    #[ignore = "Requires exact private core-freeze06 pair and original Ice fixture; run explicitly"]
    fn shader_binding_change_rejected_even_with_new_payload_hash() {
        let (mut p, d) = real();
        let s = p["vertex"]["wgsl"]
            .as_str()
            .unwrap()
            .replace("@binding(36)", "@binding(35)");
        p["vertex"]["wgsl_sha256"] = json!(hash(s.as_bytes()));
        p["vertex"]["wgsl"] = json!(s);
        assert!(validate_contents(&p, &d).is_err());
    }
}
