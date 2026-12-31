//! 908 step C phase 2 diagnostic runner: the original terrain cache compute shader on BMTC1101 ring
//! packets, compared with the original DXBC outputs (from_window_sources region-5 `ring-X-Z/gpu/u4..u7.d12`).
//!
//! The GPU work is `d2r_render::terrain_cache_compute` (bindings, dispatch and readback of the D3D12
//! reference host `tiles23/BloodMoorComposite23.cpp`). Variants select the D3D12 shader compiler:
//! `sdk-dxc-od` (default; SDK DXC `-Od`, byte-equal to the original), `sdk-dxc` (optimising DXC,
//! fast-math reassociation, not equal) and `default` (wgpu Auto = FXC here, not equal).
//!
//! Usage:
//!   endless-terrain-compute --repo REPO --out FRESH --cpu
//!   endless-terrain-compute --repo REPO --out FRESH [--variant sdk-dxc-od|sdk-dxc|default]... --window 288-16 [--window ...]
//! `--cpu` lifts the payload only (no device) and also writes a diagnostic HLSL with the reference
//! host's registers (cause search: offline DXC/FXC builds dispatched by the reference host).
// pretrans (featgate1177): as in lib.rs, the shader API resolves to the GPL-free client
// (cross-process calls into dxbc-shader-translator).
#[cfg(feature = "map-display")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "map-display")]
mod imp {
    use d2r_render::terrain_cache_compute::{self as tc, Compiler, RingFormat, TerrainCacheGpu};
    use d2r_shader_iridia::shader_payload::ShaderPayload;
    use d2r_shader_iridia::PreparedShader;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    type Any = Box<dyn std::error::Error>;
    use tc::{PROFILE, SAMPLERS, SRV_SLOTS, contract, prepare, target};
    const DXBC_SHA: &str = tc::DXBC_SHA;

    fn sha(b: &[u8]) -> String {
        format!("{:x}", Sha256::digest(b))
    }
    fn write_payload(out: &Path, p: &PreparedShader) -> Result<Value, Any> {
        let kind = match p.payload() {
            ShaderPayload::Wgsl { .. } => {
                let t = p.wgsl().map_err(|e| format!("{e:?}"))?;
                std::fs::write(out.join("terrain-cache-cs-908.wgsl"), t.as_bytes())?;
                json!({"kind":"wgsl","bytes":t.len(),"sha256":sha(t.as_bytes())})
            }
            ShaderPayload::ControlledSpirv { words, .. } => {
                let b: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                std::fs::write(out.join("terrain-cache-cs-908.spv"), &b)?;
                json!({"kind":"controlled-spirv","bytes":b.len(),"sha256":sha(&b)})
            }
            #[allow(unreachable_patterns)]
            _ => return Err("unexpected compute payload".into()),
        };
        std::fs::write(out.join("terrain-cache-cs-908.manifest.json"), serde_json::to_vec_pretty(p.manifest())?)?;
        std::fs::write(out.join("terrain-cache-cs-908.caller.json"), serde_json::to_vec_pretty(&contract())?)?;
        Ok(json!({"payload":kind,"bindings":p.manifest()["bindings"],"compute_contract":p.manifest()["compute_contract"]}))
    }
    /// Diagnostic only (cause search, never a runtime path): the payload written as HLSL by naga
    /// with the D3D12 reference host's registers (b4/b7, t10..t34, u4..u7, space 0), so the same
    /// lifted program can be compiled offline and dispatched by the reference host itself.
    /// Samplers stay in naga's sampler-heap form (`nagaSamplerHeap[index[s]]`, index = DXBC
    /// register); the offline step rewrites those three declarations to static samplers s0/s1/s3.
    /// Diagnostic only (cause search, never a runtime path): the payload written as HLSL by naga
    /// with the D3D12 reference host's registers (b4/b7, t10..t34, u4..u7, space 0), so the same
    /// lifted program can be compiled offline and dispatched by the reference host itself.
    /// Samplers stay in naga's sampler-heap form (`nagaSamplerHeap[index[s]]`, index = DXBC
    /// register); the offline step rewrites those three declarations to static samplers s0/s1/s3.
    fn write_host_hlsl(out: &Path, p: &PreparedShader) -> Result<Value, Any> {
        use naga::back::hlsl;
        let wgsl = p.wgsl().map_err(|e| format!("host hlsl needs a WGSL payload: {e:?}"))?;
        let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| format!("payload WGSL: {e}"))?;
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .map_err(|e| format!("payload validation: {e:?}"))?;
        let target = |space: u8, register: u32| hlsl::BindTarget {
            space,
            register,
            binding_array_size: None,
            dynamic_storage_buffer_offsets_index: None,
            restrict_indexing: false,
        };
        let mut binding_map = hlsl::BindingMap::new();
        let mut bind = |group, binding, register| binding_map.insert(naga::ResourceBinding { group, binding }, target(0, register));
        bind(0, 4, 4);
        bind(0, 7, 7);
        for (s, _) in SAMPLERS {
            bind(1, 64 + s, s);
        }
        for t in SRV_SLOTS {
            bind(1, t, t);
        }
        for u in 4..8 {
            bind(2, u, u);
        }
        let options = hlsl::Options {
            shader_model: hlsl::ShaderModel::V6_0,
            binding_map,
            fake_missing_bindings: false,
            sampler_heap_target: hlsl::SamplerHeapBindTargets { standard_samplers: target(9, 0), comparison_samplers: target(10, 0) },
            sampler_buffer_binding_map: [(hlsl::SamplerIndexBufferKey { group: 1 }, target(9, 0))].into_iter().collect(),
            ..Default::default()
        };
        let mut text = String::new();
        hlsl::Writer::new(&mut text, &options, &hlsl::PipelineOptions { entry_point: None, multisampled: false })
            .write(&module, &info, None)
            .map_err(|e| format!("naga hlsl: {e:?}"))?;
        std::fs::write(out.join("terrain-cache-cs-908.host.hlsl"), text.as_bytes())?;
        Ok(json!({"bytes":text.len(),"sha256":sha(text.as_bytes()),"shader_model":"6.0","purpose":"diagnostic cause search; not a runtime path"}))
    }
    fn f32_ulp_key(bits: u32) -> i64 {
        // Monotonic integer ordering of IEEE-754 single bits.
        if bits & 0x8000_0000 != 0 { -((bits & 0x7fff_ffff) as i64) } else { bits as i64 }
    }
    fn compare(got: &[u8], want: &[u8]) -> Value {
        if got.len() != want.len() {
            return json!({"equal":false,"reason":"length","got":got.len(),"want":want.len()});
        }
        if got == want {
            return json!({"equal":true});
        }
        let (mut diff, mut max_abs, mut max_ulp, mut nan) = ([0u64; 4], 0f64, 0i64, 0u64);
        let mut first = None;
        let mut hist = [0u64; 6]; // ulp <=1, <=4, <=16, <=256, <=65536, more
        for (i, (g, w)) in got[16..].chunks_exact(4).zip(want[16..].chunks_exact(4)).enumerate() {
            if g == w {
                continue;
            }
            let (gb, wb) = (u32::from_le_bytes(g.try_into().unwrap()), u32::from_le_bytes(w.try_into().unwrap()));
            let (gf, wf) = (f32::from_bits(gb), f32::from_bits(wb));
            diff[i % 4] += 1;
            first.get_or_insert(i);
            if gf.is_nan() || wf.is_nan() {
                nan += 1;
                continue;
            }
            max_abs = max_abs.max((gf as f64 - wf as f64).abs());
            let u = (f32_ulp_key(gb) - f32_ulp_key(wb)).abs();
            max_ulp = max_ulp.max(u);
            hist[match u {
                0..=1 => 0,
                2..=4 => 1,
                5..=16 => 2,
                17..=256 => 3,
                257..=65536 => 4,
                _ => 5,
            }] += 1;
        }
        let w = u32::from_le_bytes(want[8..12].try_into().unwrap()) as usize;
        let first = first.map(|i| json!({"float":i,"x":(i/4)%w,"y":(i/4)/w,"channel":i%4}));
        json!({"equal":false,"header_equal":got[..16]==want[..16],"differing_floats_per_channel":diff,"max_abs_diff":max_abs,
               "max_ulp":max_ulp,"nan_mismatches":nan,"ulp_histogram_le_1_4_16_256_65536_more":hist,"first":first})
    }

    struct Window {
        key: String,
        packet: PathBuf,
        oracle: PathBuf,
        phase: [u32; 2],
    }
    fn run_window(g: &TerrainCacheGpu, w: &Window, out: &Path) -> Result<Value, Any> {
        let bytes = std::fs::read(&w.packet)?;
        let run = g.compute_files(&bytes)?;
        let dir = out.join(&w.key);
        std::fs::create_dir_all(&dir)?;
        let mut results = serde_json::Map::new();
        for (i, file) in run.files.iter().enumerate() {
            let wd = u32::from_le_bytes(file[8..12].try_into().unwrap());
            let floats = file[16..].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()));
            let nonfinite = floats.filter(|v| !v.is_finite()).count();
            let name = format!("u{}.d12", i + 4);
            let path = dir.join(&name);
            if path.exists() {
                return Err("preserve existing output".into());
            }
            std::fs::write(&path, file)?;
            let mut r = json!({"bytes":file.len(),"sha256":sha(file),"nonfinite":nonfinite});
            if i == 0 {
                let rgb_nonzero = file[16..].chunks_exact(16).flat_map(|p| p[..12].chunks_exact(4)).filter(|c| f32::from_le_bytes((*c).try_into().unwrap()) != 0.0).count();
                r["u4_rgb_nonzero"] = json!(rgb_nonzero);
                write_albedo(&dir.join("albedo-u4.png"), file, wd, w.phase)?;
            }
            let oracle = w.oracle.join(&name);
            if oracle.exists() {
                let want = std::fs::read(&oracle)?;
                r["oracle_sha256"] = json!(sha(&want));
                r["compare"] = compare(file, &want);
            }
            results.insert(name, r);
        }
        Ok(json!({"window":w.key,"packet":w.packet,"packet_sha256":run.packet_sha256,"null_srv_slots":run.null_srv_slots,"dispatches":run.dispatches,
                  "groups":[16,16,1],"prepare_ms":run.prepare_ms,"submit_to_readback_ms":run.submit_to_readback_ms,"outputs":results}))
    }
    /// Dephased (ring phase removed), sRGB-encoded 576^2 box-filtered view of u4 RGB for inspection.
    fn write_albedo(path: &Path, file: &[u8], w: u32, phase: [u32; 2]) -> Result<(), Any> {
        let n = w as usize;
        let s = n / 576;
        let px = |x: usize, y: usize, c: usize| {
            let (sx, sy) = ((x + phase[0] as usize % 18 * 128) % n, (y + phase[1] as usize % 18 * 128) % n);
            let at = 16 + ((sy * n + sx) * 4 + c) * 4;
            f32::from_le_bytes(file[at..at + 4].try_into().unwrap())
        };
        let mut rgb = vec![0u8; 576 * 576 * 3];
        for y in 0..576 {
            for x in 0..576 {
                for c in 0..3 {
                    let mut v = 0f32;
                    for dy in 0..s {
                        for dx in 0..s {
                            v += px(x * s + dx, y * s + dy, c).clamp(0.0, 1.0);
                        }
                    }
                    v /= (s * s) as f32;
                    let e = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
                    rgb[(y * 576 + x) * 3 + c] = (e * 255.0 + 0.5) as u8;
                }
            }
        }
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), 576, 576);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&rgb)?;
        Ok(())
    }

    fn run_variant(repo: &Path, out: &Path, variant: &str, windows: &[String]) -> Result<Value, Any> {
        // Byte comparison with the from_window_sources RGBA32F captures: the RGBA32F UAV form.
        let g = TerrainCacheGpu::new_for(repo, Compiler::parse(variant)?, RingFormat::Rgba32Float)?;
        let mut r = json!({"device": g.info.clone()});
        // R1: a stored passthrough DXIL has no lift; the probe needs one.
        r["probe"] = match &g.prepared { Some(p) => write_payload(out, p)?, None => json!("prepared DXIL (no lift parsed)") };
        let region = repo.join("artifacts/blood-moor-endless151/pipeline17/region-5/terrain");
        let mut runs = vec![];
        for key in windows {
            let (x, z) = key.split_once('-').ok_or("window key X-Z")?;
            let (x, z): (i64, i64) = (x.parse()?, z.parse()?);
            let dir = region.join(format!("ring-{key}"));
            let w = Window { key: key.clone(), packet: dir.join("packet.bin"), oracle: dir.join("gpu"), phase: [x.rem_euclid(18) as u32, z.rem_euclid(18) as u32] };
            let wr = run_window(&g, &w, out).unwrap_or_else(|e| json!({"window":key,"error":e.to_string()}));
            eprintln!("{}", serde_json::to_string(&wr)?);
            runs.push(wr);
        }
        r["windows"] = json!(runs);
        r["validation_errors"] = json!(g.errors());
        Ok(r)
    }

    pub fn main() -> Result<(), Any> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let (mut repo, mut out, mut cpu, mut variants, mut windows) = (None, None, false, Vec::<String>::new(), vec![]);
        let mut i = 0;
        while i < args.len() {
            let v = || args.get(i + 1).cloned().ok_or(format!("{} needs a value", args[i]));
            match args[i].as_str() {
                "--repo" => repo = Some(PathBuf::from(v()?)),
                "--out" => out = Some(PathBuf::from(v()?)),
                "--output" => out = Some(PathBuf::from(v()?)),
                "--variant" => variants.push(v()?),
                "--window" => windows.push(v()?),
                "--cpu" => {
                    cpu = true;
                    i += 1;
                    continue;
                }
                a => return Err(format!("unknown argument {a}").into()),
            }
            i += 2;
        }
        let repo = repo.ok_or("--repo required")?;
        let out = out.ok_or("--out required")?;
        if out.join("RECEIPTTC.json").exists() {
            return Err("preserve existing output".into());
        }
        std::fs::create_dir_all(&out)?;
        let started = Instant::now();
        let mut receipt = json!({"schema":"endless908-terrain-compute-v1","profile":PROFILE,"dxbc_sha256":DXBC_SHA,
            "iridia_adapter_revision":d2r_shader_iridia::ADAPTER_REVISION,"gpu_executed":!cpu,"human_approval":false});
        if cpu {
            let limits = wgpu::Limits::default();
            let t = Instant::now();
            let p = prepare(&repo, &limits)?;
            receipt["prepare_ms"] = json!(t.elapsed().as_secs_f64() * 1e3);
            receipt["probe"] = write_payload(&out, &p)?;
            receipt["host_hlsl"] = write_host_hlsl(&out, &p)?;
            receipt["target"] = serde_json::to_value(target(&limits))?;
        } else {
            if variants.is_empty() {
                variants.push("sdk-dxc-od".into());
            }
            let mut all = vec![];
            for variant in &variants {
                let vout = out.join(variant);
                std::fs::create_dir_all(&vout)?;
                let r = run_variant(&repo, &vout, variant, &windows).unwrap_or_else(|e| json!({"variant":variant,"error":e.to_string()}));
                eprintln!("{}", serde_json::to_string(&r)?);
                all.push(r);
            }
            receipt["variants"] = json!(all);
        }
        receipt["wall_ms"] = json!(started.elapsed().as_secs_f64() * 1e3);
        std::fs::write(out.join("RECEIPTTC.json"), serde_json::to_vec_pretty(&receipt)?)?;
        println!("{}", serde_json::to_string(&receipt)?);
        Ok(())
    }
}

#[cfg(feature = "map-display")]
fn main() {
    if let Err(e) = imp::main() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
#[cfg(not(feature = "map-display"))]
fn main() {
    eprintln!("endless-terrain-compute requires --features map-display885");
    std::process::exit(2);
}
