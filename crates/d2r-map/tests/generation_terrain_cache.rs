//! 908 step C (terrain compute inputs) vs from_window_sources region-5 ring packets.
//! Reads original/derived data from the main repo at run time; skips if absent.
use d2r_map::generation::assembly::Roots;
use d2r_map::generation::floors::{FloorReader, FloorTables, ensure_preset_rooms, piece_floors};
use d2r_map::generation::layout::LayoutTables;
use d2r_map::generation::terrain_cache::*;
use d2r_assets::source::AssetSource;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const WINDOWS: [[i64; 2]; 9] =
    [[224, 16], [224, 32], [240, 16], [240, 32], [256, 16], [256, 32], [272, 16], [272, 32], [288, 16]];

fn root() -> PathBuf {
    PathBuf::from(std::env::var("D2R_WINDOW_FIXTURE_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into()))
}
fn region() -> PathBuf {
    root().join("artifacts/blood-moor-endless151/pipeline17/region-5")
}
fn read_json(p: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))).unwrap()
}
fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// Streams packet bytes against an oracle file: first mismatch offset and SHA-256.
struct Compare {
    oracle: std::io::BufReader<std::fs::File>,
    pos: u64,
    first_diff: Option<u64>,
    hash: Sha256,
    buf: Vec<u8>,
}
impl Write for Compare {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.hash.update(b);
        self.buf.resize(b.len(), 0);
        let mut got = 0;
        while got < b.len() {
            let n = self.oracle.read(&mut self.buf[got..])?;
            if n == 0 {
                break;
            }
            got += n;
        }
        if self.first_diff.is_none() {
            if let Some(i) = (0..b.len()).find(|&i| i >= got || self.buf[i] != b[i]) {
                self.first_diff = Some(self.pos + i as u64);
            }
        }
        self.pos += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn compare(packet: &RingPacket, oracle: &Path) -> (Option<u64>, String) {
    let file = std::fs::File::open(oracle).unwrap();
    let len = file.metadata().unwrap().len();
    let mut c = Compare {
        oracle: std::io::BufReader::with_capacity(1 << 20, file),
        pos: 0,
        first_diff: None,
        hash: Sha256::new(),
        buf: vec![],
    };
    packet.write_to(&mut c).unwrap();
    let diff = c.first_diff.or((c.pos != len).then_some(c.pos.min(len)));
    (diff, hex(&c.hash.finalize()))
}

struct Fixture {
    base: Arc<BasePacket>,
    index: StampIndex,
}
fn fixture() -> Fixture {
    let r = root();
    let base = r.join("artifacts/blood-moor-map-worker/region24/cache-packet.bin");
    assert!(
        base.exists() && region().join("terrain/ring-288-16/packet.bin").exists(),
        "missing private input: region-5 ring packets or base packet under {}",
        r.display()
    );
    let t = Instant::now();
    let bytes: Arc<[u8]> = std::fs::read(&base).unwrap().into();
    assert_eq!(
        hex(&Sha256::digest(&bytes)),
        "5b68e4cae401e9a4c292c7aa0a368c2ca973a881d39c91764fd4a8da11900030",
        "retained base packet identity"
    );
    let base = Arc::new(BasePacket::parse(bytes).unwrap());
    let slots: Vec<u32> = base.arrays.iter().map(|a| a.slot).collect();
    assert_eq!(slots, [10, 11, 12, 13, 32, 34]);
    let index = StampIndex::from_json(&std::fs::read(region().join("terrain/stamp-windows.json")).unwrap()).unwrap();
    assert_eq!(index.origin_tile, [1024, 1024]);
    eprintln!("base packet + stamp index loaded in {:?}", t.elapsed());
    Fixture { base, index }
}
fn window_stamps(f: &Fixture, w: [i64; 2]) -> WindowStamps {
    let win = f.index.window(w).unwrap();
    let grid = std::fs::read(region().join(&win.file)).unwrap();
    assert_eq!(hex(&Sha256::digest(&grid)), win.sha256, "stamp grid {w:?}");
    WindowStamps::from_index(&f.index, w, grid.into()).unwrap()
}

#[test]
fn bc4_palette_rounding() {
    // a > b: 8-level palette with rounded sevenths; index 2 for all texels.
    let mut block = [200u8, 10, 0, 0, 0, 0, 0, 0];
    let idx: u64 = (0..16).fold(0, |a, k| a | (2u64 << (3 * k)));
    block[2..8].copy_from_slice(&idx.to_le_bytes()[..6]);
    let px = mips::bc4_rgba(&block, 4, 4).unwrap();
    assert_eq!(&px[..4], &[((6 * 200 + 10 + 3) / 7) as u8, 0, 0, 255]);
}

#[test]
#[ignore = "reads the retained region-5 ring packets and base packet outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn mask_decode_matches_importer_cache() {
    fixture();
    let r = root();
    let mut roots = Roots::from_window_sources(&r).unwrap();
    let (mut chains, mut levels) = (0, 0);
    let mut seen = std::collections::HashSet::new();
    for w in WINDOWS {
        let proof = read_json(&region().join(format!("terrain/ring-{}-{}/proof.json", w[0], w[1])));
        for (path, rec) in proof["sourceReceipts"].as_object().unwrap() {
            if !seen.insert(path.clone()) {
                continue;
            }
            let src = roots.read(path).unwrap();
            assert_eq!(src.sha256_hex(), rec["sha256"].as_str().unwrap(), "{path} source identity");
            let want = mips::read_d2mips(&std::fs::read(r.join(rec["decoded"].as_str().unwrap())).unwrap()).unwrap();
            let got = mips::decode_texture(src.bytes()).unwrap();
            assert_eq!(got.len(), want.len(), "{path} level count");
            for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                assert_eq!((g.width, g.height), (w.width, w.height), "{path} level {i} size");
                assert!(g.rgba() == w.rgba(), "{path} level {i} RGBA differs from Importer decode");
            }
            chains += 1;
            levels += got.len();
        }
    }
    eprintln!("mask chains equal to Importer source-mips: {chains} chains, {levels} levels");
}

#[test]
#[ignore = "reads the retained region-5 ring packets and base packet outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn ring_packets_match_region5() {
    let f = fixture();
    let r = root();
    let floors: Vec<Value> = read_json(&region().join("floors/combined-floor-records.json")).as_array().unwrap().clone();
    let mut lookup = FloorLookup::new();
    for v in &floors {
        let t = &v["tile"];
        let rec = &v["record"];
        lookup.insert(
            [t[0].as_i64().unwrap(), t[1].as_i64().unwrap()],
            std::array::from_fn(|i| rec[i].as_u64().unwrap() as u32),
        );
    }
    let masks = SourceMasks::new(Roots::from_window_sources(&r).unwrap());
    let mut equal = 0;
    for w in WINDOWS {
        let dir = region().join(format!("terrain/ring-{}-{}", w[0], w[1]));
        let proof = read_json(&dir.join("proof.json"));
        let stamps = window_stamps(&f, w);
        let t = Instant::now();
        let packet = build_ring_packet(&f.base, f.index.origin_tile, &stamps, &lookup, &masks).unwrap();
        let built = t.elapsed();
        let want_paths: Vec<&str> = proof["maskPaths"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(packet.masks.paths, want_paths, "{w:?} mask paths");
        assert_eq!([packet.masks.width, packet.masks.height, packet.masks.mips], [512, 512, proof["maskMips"].as_u64().unwrap() as u32]);
        assert_eq!(packet.byte_len(), std::fs::metadata(dir.join("packet.bin")).unwrap().len(), "{w:?} packet length");
        let t = Instant::now();
        let (diff, sha) = compare(&packet, &dir.join("packet.bin"));
        assert_eq!(diff, None, "{w:?} first differing byte");
        assert_eq!(sha, proof["packetSHA256"].as_str().unwrap(), "{w:?} packet SHA-256");
        equal += 1;
        eprintln!(
            "ring {}-{}: {} B, {} masks, SHA {}..; byte-equal; build {built:?} (decoded chains cached {}), compare {:?}",
            w[0],
            w[1],
            packet.byte_len(),
            packet.masks.paths.len(),
            &sha[..16],
            masks.len(),
            t.elapsed()
        );
    }
    assert_eq!(equal, WINDOWS.len());
    // Ring phase: a negative window reuses the euclidean ring position.
    let mut stamps = window_stamps(&f, [288, 16]);
    stamps.offset = [-18 * 3 + 288 % 18, 16];
    let neg = build_ring_packet(&f.base, f.index.origin_tile, &stamps, &FloorLookup::new(), &masks).unwrap();
    let rec = neg.tile_record(0);
    let i = |a: usize| i32::from_le_bytes(rec[a..a + 4].try_into().unwrap());
    assert_eq!([i(0), i(4), i(8), i(12)], [1024 - 54 + 0, 1040, 0, 16]);
}

#[test]
#[ignore = "reads the retained region-5 ring packets and base packet outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn ring_packets_from_rust_floors() {
    let f = fixture();
    let r = root();
    let e = r.join("artifacts/blood-moor-endless151");
    let mut roots = Roots::from_window_sources(&r).unwrap();
    let tables = FloorTables::load(&mut roots).unwrap();
    let layout_tables = LayoutTables::load(&mut Roots::layout(&r).unwrap()).unwrap();
    let mut reader = FloorReader::new(&mut roots);
    let mut records = vec![];
    let t = Instant::now();
    for i in 3..5i64 {
        let chunk = read_json(&e.join(format!("pipeline17/source-world/pieces/chunk-{i}.json")));
        let layout = ensure_preset_rooms(&chunk["layout"], &layout_tables).unwrap();
        records.extend(piece_floors(&layout, i, f.index.origin_tile, &tables, &mut reader).unwrap().combined);
    }
    let lookup = floor_lookup(&records);
    eprintln!("Rust floors pieces 3..4: {} records in {:?}", records.len(), t.elapsed());
    let masks = SourceMasks::new(Roots::from_window_sources(&r).unwrap());
    for w in [[288, 16], [240, 16], [256, 32]] {
        let dir = region().join(format!("terrain/ring-{}-{}", w[0], w[1]));
        let t = Instant::now();
        let packet = build_ring_packet(&f.base, f.index.origin_tile, &window_stamps(&f, w), &lookup, &masks).unwrap();
        let built = t.elapsed();
        let (diff, sha) = compare(&packet, &dir.join("packet.bin"));
        assert_eq!(diff, None, "{w:?} first differing byte (Rust floors)");
        eprintln!("ring {}-{} from Rust floors: byte-equal, SHA {}.., build {built:?}", w[0], w[1], &sha[..16]);
    }
}
