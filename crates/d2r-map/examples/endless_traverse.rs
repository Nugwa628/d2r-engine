//! 908 headless generation traversal (CPU): a camera moves along +x through
//! the unbounded piece corridor; the background producer generates layout and
//! assembly on demand. Reports missing pieces at entry, per-piece generation
//! time and process memory. Not a render: window packets are a later stage.
//!
//! cargo run --profile iter -p d2r-map --example endless_traverse -- \
//!   [--distance HD] [--speed HD_per_s] [--start-piece I] [--workers N] [--no-assembly] [--out report.json]
use d2r_map::generation::assembly::{InstalledCatalog, PresetFiles, Roots};
use d2r_map::generation::layout::LayoutTables;
use d2r_map::generation::world::*;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Default)]
struct Pmc {
    cb: u32,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    qpp: usize,
    qp: usize,
    qnpp: usize,
    qnp: usize,
    pagefile: usize,
    peak_pagefile: usize,
}
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(p: isize, c: *mut Pmc, cb: u32) -> i32;
}
fn memory() -> (usize, usize, usize) {
    #[cfg(windows)]
    {
        let mut c = Pmc { cb: std::mem::size_of::<Pmc>() as u32, ..Default::default() };
        // SAFETY: documented Win32 call writing into a correctly sized struct.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        (c.ws, c.peak_ws, c.pagefile)
    }
    #[cfg(not(windows))]
    (0, 0, 0)
}
fn pct(v: &mut Vec<f64>, p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    let distance: f64 = arg("--distance").map(|s| s.parse()).transpose()?.unwrap_or(5000.0);
    let speed: f64 = arg("--speed").map(|s| s.parse()).transpose()?.unwrap_or(400.0);
    let start: i64 = arg("--start-piece").map(|s| s.parse()).transpose()?.unwrap_or(0);
    let with_assembly = !args.iter().any(|a| a == "--no-assembly");
    let root = PathBuf::from(std::env::var("D2R_WINDOW_FIXTURE_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into()));
    let game = root.join("artifacts/blood-moor-map-worker/source");
    let t0 = Instant::now();
    let tables = Arc::new(LayoutTables::load(&mut Roots::layout(&root)?)?);
    let shared = Arc::new(AssemblyShared {
        catalog: InstalledCatalog::from_catalog_json(&std::fs::read(root.join(".local/catalog.json"))?)?,
        presets: PresetFiles::from_lvlprest_txt(&std::fs::read_to_string(game.join("data/global/excel/lvlprest.txt"))?)?,
    });
    let workers: usize = arg("--workers").map(|s| s.parse()).transpose()?.unwrap_or(3);
    Roots::from_window_sources(&root)?; // fail early if a root is missing
    let load_ms = t0.elapsed().as_secs_f64() * 1e3;
    let cfg = WorldConfig::default();
    let r2 = root.clone();
    let producer = Producer::start(tables, shared, move || Roots::from_window_sources(&r2).expect("roots"), cfg, with_assembly, workers);
    // Camera: x from the start piece origin, constant speed, simulated 60 Hz
    // ticks paced in real time (the producer runs concurrently).
    // Warm-up (loading screen): the start piece and the next one must exist
    // before the camera moves; later entries count as missing if not ready.
    let warm = Instant::now();
    producer.demand(vec![start, start + 1, start + 2]);
    while producer.get(start).is_none() || producer.get(start + 1).is_none() {
        for i in [start, start + 1] {
            if let Some(e) = producer.failure(i) {
                return Err(format!("piece {i} failed: {e}").into());
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let warm_ms = warm.elapsed().as_secs_f64() * 1e3;
    let x0 = (start * PIECE_HD) as f64 + 1.0;
    let dt = 1.0 / 60.0;
    let mut x = x0;
    let mut missing = Vec::new();
    let mut entered = Vec::new();
    let mut waits_ms = Vec::new();
    let mut last_piece = i64::MIN;
    let wall = Instant::now();
    let mut tick = 0u64;
    let mut peak = (0usize, 0usize);
    while x - x0 < distance {
        let piece = (x as i64).div_euclid(PIECE_HD);
        // Demand: current, next three ahead, one behind (nearest first).
        producer.demand(vec![piece, piece + 1, piece + 2, piece + 3, piece - 1]);
        if piece != last_piece {
            let t = Instant::now();
            let ready = producer.get(piece).is_some();
            if !ready {
                missing.push(piece);
                // Block (escalation) until the piece exists so traversal continues.
                while producer.get(piece).is_none() {
                    if let Some(e) = producer.failure(piece) {
                        return Err(format!("piece {piece} failed: {e}").into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                waits_ms.push(t.elapsed().as_secs_f64() * 1e3);
            }
            let rec = producer.get(piece).unwrap();
            entered.push(json!({"piece": piece, "seed": rec.layout_seed, "attempt": rec.attempt,
                "layoutSHA256": rec.layout_sha256, "readyAtEntry": ready,
                "placements": rec.assembly.as_ref().map(|a| a.placements.len())}));
            last_piece = piece;
        }
        let (ws, pk, _) = memory();
        peak = (peak.0.max(ws), pk);
        x += speed * dt;
        tick += 1;
        // Real-time pacing.
        let target = Duration::from_secs_f64(tick as f64 * dt);
        if let Some(s) = target.checked_sub(wall.elapsed()) {
            std::thread::sleep(s);
        }
    }
    let s = producer.stats();
    let (mut l, mut a) = (s.layout_ms.clone(), s.assembly_ms.clone());
    let report = json!({
        "schema": "d2r-endless908-traverse/v1",
        "worldSeed": cfg.world_seed, "startPiece": start, "distanceHD": distance, "speedHDps": speed,
        "withAssembly": with_assembly, "workers": workers, "tablesLoadMs": load_ms, "warmupMs": warm_ms,
        "wallSeconds": wall.elapsed().as_secs_f64(),
        "piecesEntered": entered.len(), "missingAtEntry": missing, "escalationWaitsMs": waits_ms,
        "produced": s.produced, "evicted": s.evicted, "maxPiecesResident": cfg.max_pieces,
        "layoutMs": {"p50": pct(&mut l, 0.5), "p95": pct(&mut l, 0.95), "max": pct(&mut l, 1.0)},
        "assemblyMs": {"p50": pct(&mut a, 0.5), "p95": pct(&mut a, 0.95), "max": pct(&mut a, 1.0)},
        "attempts": s.attempts,
        "workingSetPeakBytes": peak.1, "workingSetMaxSampledBytes": peak.0,
        "pieces": entered,
        "qualification": "CPU generation traversal: original layout generator + assembly per piece under the authored corridor policy; no window packets, GPU compute or rendering."
    });
    let text = serde_json::to_string_pretty(&report)?;
    if let Some(p) = arg("--out") {
        std::fs::write(p, &text)?;
    }
    println!("{}", serde_json::to_string(&json!({"pieces": report["piecesEntered"], "missing": report["missingAtEntry"],
        "layoutMs": report["layoutMs"], "assemblyMs": report["assemblyMs"], "peakWS": report["workingSetPeakBytes"],
        "wall": report["wallSeconds"]}))?);
    Ok(())
}
