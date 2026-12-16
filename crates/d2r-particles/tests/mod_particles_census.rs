//! Mod `.particles` VM census: every effect referenced by an HD entity JSON must bind and run 600 frames.
use d2r_particles::pvm::probe_host::ProbeHost;
use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TICKS: usize = 600;

fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

fn norm(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_ascii_lowercase()
}

fn collect_strings(v: &serde_json::Value, out: &mut BTreeSet<String>) {
    match v {
        serde_json::Value::String(s) if s.to_ascii_lowercase().ends_with(".particles") => {
            out.insert(norm(s));
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        serde_json::Value::Object(o) => o.values().for_each(|x| collect_strings(x, out)),
        _ => {}
    }
}

/// Normalized `.particles` paths named anywhere in a JSON document; invalid JSON yields none.
fn scan_particles_refs(json: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(json) {
        collect_strings(&v, &mut out);
    }
    out
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Pass { probe_host: bool },
    Fail(String),
}

#[derive(Debug, PartialEq)]
struct Verdict {
    gate_failures: Vec<String>,
    warnings: Vec<String>,
}

/// Failures of referenced files gate the test; failures of unreferenced files only warn.
fn classify(results: &[(String, Outcome)], referenced: &BTreeSet<String>) -> Verdict {
    let mut v = Verdict { gate_failures: vec![], warnings: vec![] };
    for (rel, o) in results {
        if let Outcome::Fail(why) = o {
            let line = format!("{rel}: {why}");
            if referenced.contains(&norm(rel)) { v.gate_failures.push(line) } else { v.warnings.push(line) }
        }
    }
    v
}

fn census_one(bytes: &[u8]) -> Outcome {
    let program = match EffectProgram::bind(bytes) {
        Ok(p) => Arc::new(p),
        Err(e) => return Outcome::Fail(format!("bind: {}", e.0)),
    };
    if !program.unresolved_functions.is_empty() {
        return Outcome::Fail(format!("unported: {:?}", program.unresolved_functions));
    }
    let cfg = InstanceConfig { allow_reference_stubs: true, ..Default::default() };
    let probe_host = !program.probe_host_functions.is_empty();
    let made = if probe_host {
        EffectInstance::new_probe_host(program, cfg, ProbeHost::skull_capture(None))
    } else {
        EffectInstance::new(program, cfg)
    };
    let mut inst = match made {
        Ok(i) => i,
        Err(e) => return Outcome::Fail(format!("instance: {}", e.0)),
    };
    for _ in 0..TICKS {
        if let Err(e) = inst.tick_frame(1.0 / 60.0) {
            return Outcome::Fail(format!("run: {}", e.0));
        }
    }
    Outcome::Pass { probe_host }
}

#[test]
fn json_scanner_and_gate_classification() {
    let json = r#"{"a":{"fx":"data\\HD\\vfx\\A.particles"},"b":["data/hd/vfx/b.particles","x.txt"],"n":3}"#;
    let refs = scan_particles_refs(json);
    assert_eq!(refs, BTreeSet::from(["data/hd/vfx/a.particles".to_string(), "data/hd/vfx/b.particles".to_string()]));
    assert!(scan_particles_refs("not json").is_empty());

    let results = vec![
        ("data/hd/vfx/A.particles".to_string(), Outcome::Fail("run: boom".into())),
        ("data/hd/vfx/dead.particles".to_string(), Outcome::Fail("bind: bad".into())),
        ("data/hd/vfx/b.particles".to_string(), Outcome::Pass { probe_host: true }),
    ];
    let v = classify(&results, &refs);
    assert_eq!(v.gate_failures, vec!["data/hd/vfx/A.particles: run: boom".to_string()]);
    assert_eq!(v.warnings, vec!["data/hd/vfx/dead.particles: bind: bad".to_string()]);
}

#[test]
#[ignore = "needs D2R_MOD_DIR"]
fn mod_particles_census() {
    let root = PathBuf::from(std::env::var("D2R_MOD_DIR").expect("set D2R_MOD_DIR"));
    let mut jsons = Vec::new();
    walk(&root.join("data/hd"), "json", &mut jsons);
    let mut referenced = BTreeSet::new();
    for j in &jsons {
        if let Ok(s) = std::fs::read_to_string(j) {
            referenced.extend(scan_particles_refs(&s));
        }
    }
    let mut files = Vec::new();
    walk(&root.join("data"), "particles", &mut files);
    files.sort();
    assert!(!files.is_empty(), "no .particles under {}/data", root.display());

    let mut results = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let bytes = std::fs::read(f).unwrap();
        results.push((rel, census_one(&bytes)));
    }
    let v = classify(&results, &referenced);
    let total = results.len();
    let is_ref = |r: &str| referenced.contains(&norm(r));
    let n_ref = results.iter().filter(|(r, _)| is_ref(r)).count();
    let passed = results.iter().filter(|(_, o)| matches!(o, Outcome::Pass { .. })).count();
    let probe = results.iter().filter(|(_, o)| matches!(o, Outcome::Pass { probe_host: true })).count();
    let missing_files = referenced.iter().filter(|r| !results.iter().any(|(p, _)| norm(p) == **r)).count();
    println!("{:<34}{:>8}", "metric", "count");
    for (k, n) in [
        ("json files scanned", jsons.len()),
        ("particles total", total),
        ("referenced by hd json", n_ref),
        ("passed", passed),
        ("passed via probe host", probe),
        ("referenced failures (gate)", v.gate_failures.len()),
        ("unreferenced failures (warn)", v.warnings.len()),
        ("referenced paths without file", missing_files),
    ] {
        println!("{k:<34}{n:>8}");
    }
    for w in &v.warnings {
        println!("WARN unreferenced: {w}");
    }
    assert!(v.gate_failures.is_empty(), "referenced .particles failed:\n{}", v.gate_failures.join("\n"));
}
