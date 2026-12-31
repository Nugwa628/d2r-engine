//! The shared exact-eval algorithm is compiled twice: inside iridia against primase-naga
//! (`iridia/src/precision/exact_eval.rs` of the iridia fork's `d2r` branch) and inside
//! d2r-shader-iridia against naga (`src/iridia_exact_eval.rs`, included by `#[path]` from
//! `exact_move_carrier.rs`, `sample_import.rs` and `unary_carrier.rs`). After adapting the cast syntax, the copy must equal the
//! file of the iridia package Cargo builds (git pin or a local fork checkout). The comparison is of the code: CR,
//! trailing blanks and whole-line comments are ignored, so a comment edit on one side needs no fork revision.
use std::path::PathBuf;
use std::process::Command;

#[test]
fn iridia_exact_eval_copy_matches_the_built_iridia() {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--offline", "--manifest-path"])
        .arg(here.join("../../Cargo.toml"))
        .output()
        .expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&out.stderr));
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cargo metadata JSON");
    let manifest = meta["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == "iridia"))
        .and_then(|p| p["manifest_path"].as_str())
        .expect("iridia in the workspace graph");
    let built_path = PathBuf::from(manifest).parent().unwrap().join("src/precision/exact_eval.rs");
    let built = std::fs::read(&built_path).unwrap_or_else(|e| panic!("{}: {e}", built_path.display()));
    let copy = std::fs::read(here.join("../d2r-shader-iridia/src/iridia_exact_eval.rs")).expect("the copy");
    let code = |b: Vec<u8>| -> Vec<String> {
        String::from_utf8_lossy(&b)
            .lines()
            .map(|l| l.trim_end().to_owned())
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect()
    };
    // The pinned producer uses As(convert: None) for bit reinterpretation.
    // The consumer separates it from numeric conversion and permits packed
    // bitcasts, so only propagate equal-width, nonempty 32-bit lane vectors.
    let mut expected = code(built).join("\n");
    for (from, to) in [
        (
            "E::As {\n                    expr,\n                    convert: None,\n                    ..\n                } => self.val(expr)?,",
            "E::Bitcast { expr, .. } if n != 0 && n == self.widths[&expr.index()] => self.val(expr)?,",
        ),
        (
            "E::As {\n                    expr,\n                    convert: Some(_),\n                    ..\n                } => {",
            "E::As { expr, .. } => {",
        ),
        (
            "E::As {\n                expr,\n                convert: None,\n                ..\n            } => global(m, *expr, depth + 1)?,",
            "E::Bitcast { expr, .. } => global(m, *expr, depth + 1)?,",
        ),
    ] {
        assert_eq!(expected.matches(from).count(), 1, "unexpected cast shape in {}", built_path.display());
        expected = expected.replacen(from, to, 1);
    }
    assert!(
        expected == code(copy).join("\n"),
        "crates/d2r-shader-iridia/src/iridia_exact_eval.rs differs from the adapted {}",
        built_path.display()
    );
}
