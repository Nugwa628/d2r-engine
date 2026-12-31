//! One output per program, even when several weapon motions or monster
//! effects share the same missile name. Resolve names before journal lookup.
use super::{Job, Value, prepared_program_key};
use std::collections::BTreeSet;

pub(super) fn assign(jobs: &mut [Job], rows: &mut [Value]) {
    assert_eq!(jobs.len(), rows.len());
    // Reserve all original names, including those of later jobs. The first
    // claimant keeps its path and remains eligible for cross-catalogue reuse.
    let mut reserved: BTreeSet<_> = jobs
        .iter()
        .map(|(spec, _)| spec.key.to_ascii_lowercase())
        .collect();
    let mut seen = BTreeSet::new();
    for ((spec, _), row) in jobs.iter_mut().zip(rows) {
        let base = spec.key.to_ascii_lowercase();
        if seen.insert(base.clone()) {
            continue;
        }
        let digest = d2r_assets::prepared::sha256_hex(spec.source.as_bytes());
        let stem = format!("{base}-{}", &digest[..16]);
        let mut key = stem.clone();
        let mut index = 1;
        while !reserved.insert(key.clone()) {
            key = format!("{stem}-{index}");
            index += 1;
        }
        row["key"] = Value::String(key.clone());
        spec.key = key;
    }
}

/// Older catalogues can omit a row. Never fall back to another program's
/// output, or resurrect an explicitly refused source through that path.
pub(super) fn resolve(
    report: &[Value],
    source: &str,
    fallback: impl FnOnce() -> String,
) -> Option<String> {
    if let Some(key) = prepared_program_key(report, source) {
        return Some(key.to_owned());
    }
    let key = fallback();
    let taken = report.iter().any(|row| {
        row["source"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(source))
            || row["key"]
                .as_str()
                .is_some_and(|k| k.eq_ignore_ascii_case(&key))
    });
    (!taken).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::cast::{CasterPlan, caster_spec};
    use serde_json::json;

    fn job(key: &str, program: &str) -> Job {
        let mut spec = caster_spec(&CasterPlan {
            overlay: key.into(),
            program: program.into(),
            definition: String::new(),
            offset: [0.; 3],
            hard_kill_on_destroy: false,
        });
        spec.key = key.into();
        (spec, Default::default())
    }

    #[test]
    fn distinct_sources_keep_unique_paths_and_reports_across_retries() {
        let hash = d2r_assets::prepared::sha256_hex(b"left.particles");
        let reserved = format!("swing-{}", &hash[..16]);
        let initial = vec![
            job("swing", "base.particles"),
            job("Swing", "left.particles"),
            job("swing", "staff.particles"),
            job(&reserved, "other.particles"),
        ];
        let run = || {
            let mut jobs = initial.clone();
            let mut rows: Vec<_> = jobs
                .iter()
                .map(|(s, _)| json!({"key": s.key, "source": s.source}))
                .collect();
            assign(&mut jobs, &mut rows);
            assert_eq!(jobs[0].0.key, "swing");
            assert_eq!(jobs[3].0.key, reserved);
            let mut keys = BTreeSet::new();
            for (spec, _) in jobs {
                assert!(keys.insert(spec.key.to_ascii_lowercase()));
                assert_eq!(
                    resolve(&rows, &spec.source.to_ascii_uppercase(), || panic!()),
                    Some(spec.key)
                );
            }
            rows
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn fallback_cannot_borrow_a_sibling_or_a_refused_program() {
        let rows = [
            json!({"key":"fire", "source":"meteor"}),
            json!({"source":"cloud", "refused":"missing"}),
        ];
        assert_eq!(resolve(&rows, "ground", || "FIRE".into()), None);
        assert_eq!(resolve(&rows, "CLOUD", || "free".into()), None);
        assert_eq!(
            resolve(&rows, "other", || "free".into()).as_deref(),
            Some("free")
        );
    }
}
