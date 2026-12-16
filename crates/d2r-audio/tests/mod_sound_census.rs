//! Live census: every sounds.txt row a mod adds or changes resolves to a decodable asset, and every FLAC the mod ships decodes.
//! Run: `D2R_MOD_DIR=<mod> D2R_GAME=<install> D2R_GAME_FILES=<cache> cargo test -p d2r-audio --test mod_sound_census -- --ignored --nocapture`
use d2r_assets::gamefiles::{self, GameFiles};
use d2r_audio::decode::{decode, hash};
use d2r_audio::tables::{Bank, Tsv, SOUNDS_TXT};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn mount(g: &GameFiles, mod_dir: &Path) {
    let manifest = d2_mod::ModManifest::load_from_file(&mod_dir.join("mod.toml")).expect("mod.toml");
    let roots = d2_mod::resolve_asset_overlays([(mod_dir, &manifest)]).expect("overlay roots");
    assert!(!roots.is_empty(), "mod declares no asset overlay");
    g.mount_overlays(&roots).expect("mount overlays");
}

/// Decode one asset through GameFiles; returns (rate, channels, frames) or the failure text.
fn decode_asset(g: &GameFiles, rel: &str) -> Result<(u32, usize, usize), String> {
    let bytes = g.read(rel).map_err(|e| e.0)?;
    let pcm = decode(bytes.clone(), &hash(&bytes)).map_err(|e| format!("{e:?}"))?;
    if pcm.frames() == 0 || pcm.rate() == 0 || pcm.channels() == 0 {
        return Err(format!("empty or degenerate PCM ({} frames, {} Hz, {} ch)", pcm.frames(), pcm.rate(), pcm.channels()));
    }
    Ok((pcm.rate(), pcm.channels(), pcm.frames()))
}

#[test]
#[ignore = "live: needs D2R_MOD_DIR, D2R_GAME and D2R_GAME_FILES"]
fn mod_sounds_resolve_and_every_flac_decodes() {
    let mod_dir = PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR is not set"));
    assert!(std::env::var_os("D2R_GAME").is_some(), "D2R_GAME is not set");
    let g = gamefiles::require();

    // installed baseline first: overlays are fixed once mounted
    let base = Tsv::parse(&g.read_base(SOUNDS_TXT).expect("installed sounds.txt"));
    let base_rows: BTreeMap<String, Vec<String>> = base.rows.iter().map(|r| (base.get(r, "Sound").to_owned(), r.clone())).collect();
    mount(g, &mod_dir);

    let read = |p: &str| g.read(p).map_err(|e| e.0);
    let bank = Bank::load(&read).expect("sounds bank over the mounted mod");
    let table = Tsv::parse(&g.read(SOUNDS_TXT).expect("mod sounds.txt"));
    assert_eq!(table.rows.len(), bank.rows.len());
    let changed: BTreeSet<usize> = table.rows.iter().enumerate()
        .filter(|(_, r)| base_rows.get(table.get(r, "Sound")) != Some(*r)).map(|(i, _)| i).collect();

    let (mut audio_rows, mut redirect_rows, mut resolved, mut both_trees) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    let mut referenced = BTreeSet::new();
    for (i, row) in bank.rows.iter().enumerate() {
        if row.file_name.is_empty() {
            if changed.contains(&i) {
                redirect_rows += 1;
            }
            continue;
        }
        let present: Vec<String> = row.paths().into_iter().filter(|p| g.contains(p)).collect();
        referenced.extend(row.paths());
        if !changed.contains(&i) {
            continue;
        }
        audio_rows += 1;
        if present.is_empty() {
            failures.push(format!("line {} {:?}: no asset at {:?}", row.line, row.sound, row.paths()));
            continue;
        }
        both_trees += usize::from(present.len() == 2);
        let before = failures.len();
        for p in &present {
            match decode_asset(g, p) {
                Ok((rate, ch, frames)) => assert!(frames > 0 && rate >= 8000 && (1..=2).contains(&ch)),
                Err(e) => failures.push(format!("line {} {:?}: {p}: {e}", row.line, row.sound)),
            }
        }
        resolved += usize::from(failures.len() == before);
    }

    let mut files = Vec::new();
    walk(&mod_dir.join("data"), &mut files);
    let flacs: Vec<String> = files.iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac")))
        .map(|p| p.strip_prefix(&mod_dir).unwrap().to_string_lossy().replace('\\', "/").to_ascii_lowercase()).collect();
    let (mut decoded, mut unreferenced) = (0, Vec::new());
    for rel in &flacs {
        match decode_asset(g, rel) {
            Ok(_) => decoded += 1,
            Err(e) => failures.push(format!("{rel}: {e}")),
        }
        if !referenced.contains(rel) {
            unreferenced.push(rel.clone());
        }
    }

    println!("sounds.txt rows: {} total, {} added/changed ({} audio rows, {} redirect-only)", table.rows.len(), changed.len(), audio_rows, redirect_rows);
    println!("changed audio rows resolved and decoded: {resolved}/{audio_rows} ({both_trees} present in both legacy and HD trees)");
    println!("flac files under mod data: {} total, {decoded} decoded", flacs.len());
    println!("flac files not referenced by any sounds.txt row: {}", unreferenced.len());
    for u in &unreferenced {
        println!("  unreferenced: {u}");
    }
    for f in &failures {
        println!("  FAIL: {f}");
    }
    assert!(failures.is_empty(), "{} census failures", failures.len());
    assert_eq!(decoded, flacs.len());
}
