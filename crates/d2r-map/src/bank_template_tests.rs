//! bank_template CPU tests. The game files come from the installed game (`D2R_GAME_FILES`); the private inputs
//! (outside git, their tests are ignored) are read from their paths:
//! * the capture: `$D2R_RESIDUE` or `<root>/artifacts/synchronous-water/pond19/base-packet.bin`;
//! * the d3dcompiler read sets from the reference file under `<root>`.
//! `<root>` = `$D2R_ROOT`, else the repository of this crate.
use super::*;
use d2r_assets::prepared::{Cache, GameSource, InstalledGame, Mode};
use std::path::PathBuf;

const CAPTURE: &str = "artifacts/synchronous-water/pond19/base-packet.bin";

fn root() -> PathBuf {
    std::env::var_os("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
}
fn game() -> InstalledGame {
    d2r_assets::gamefiles::require();
    InstalledGame
}
fn read_game(src: &InstalledGame, rel: &str) -> Option<Vec<u8>> {
    src.read(rel).ok().flatten().map(|b| b.to_vec())
}
fn need_game(src: &InstalledGame, files: &[&str]) {
    for f in files {
        assert!(read_game(src, f).is_some(), "game file {f} not found in {}", src.label());
    }
}

/// Capture root constants and its global entries `(slot, entry bytes)` (slots 35/36 dropped as
/// in `BasePacket::parse`).
struct Capture {
    cb: Vec<u8>,
    globals: Vec<(u32, Vec<u8>)>,
}
fn capture() -> Capture {
    let p = match std::env::var_os("D2R_RESIDUE") {
        Some(r) if !r.is_empty() => PathBuf::from(r).join(CAPTURE),
        _ => root().join(CAPTURE),
    };
    let b = std::fs::read(&p).unwrap_or_else(|e| panic!("capture {} absent ({e}; set D2R_ROOT or D2R_RESIDUE)", p.display()));
    let u = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let (nv, ni) = (u(16), u(20));
    let cb = b[24..24 + BANK_BYTES].to_vec();
    let mut at = 24 + BANK_BYTES + nv * 28 + ni * 4;
    let nt = u(at);
    at += 4;
    let mut globals = vec![];
    for _ in 0..nt {
        let start = at;
        let head: Vec<usize> = (0..8).map(|i| u(at + 4 * i)).collect();
        at += 32;
        let parts = if head[2] == 3 { head[6] } else { head[5] * head[6] };
        for _ in 0..parts {
            at += 8 + u64::from_le_bytes(b[at..at + 8].try_into().unwrap()) as usize;
        }
        if head[1] != 35 && head[1] != 36 {
            globals.push((head[1] as u32, b[start..at].to_vec()));
        }
    }
    Capture { cb, globals }
}

/// "equal / total, first difference" line; returns equal == total == both lengths.
fn compare(name: &str, computed: &[u8], captured: &[u8]) -> bool {
    let total = computed.len().max(captured.len());
    let equal = computed.iter().zip(captured).filter(|(a, b)| a == b).count();
    let first = computed.iter().zip(captured).position(|(a, b)| a != b).or((computed.len() != captured.len()).then(|| computed.len().min(captured.len())));
    match first {
        None => eprintln!("{name}: {equal} / {total} bytes equal, no difference"),
        Some(i) => eprintln!(
            "{name}: {equal} / {total} bytes equal, first difference at byte {i} (computed {:?}, capture {:?}; lengths {} / {})",
            computed.get(i),
            captured.get(i),
            computed.len(),
            captured.len()
        ),
    }
    first.is_none()
}

fn row_floats(b: &[u8], at: usize) -> [f32; 4] {
    std::array::from_fn(|i| f32::from_le_bytes(b[at + 4 * i..at + 4 * i + 4].try_into().unwrap()))
}

// ------------------------------------------------------------------ no files ----
#[test]
fn default_pixel_spot_matrix_block_is_reserved_and_zero() {
    let bank = template(&Feed::viewer([1., 0., 0., 0.5]));
    let block = 20 * BLOCK..21 * BLOCK;
    assert_eq!(row_at(1, 6, 0), block.start);
    assert_eq!(&bank[block.clone()], &[0; BLOCK]);
    for (range, writer) in written_elsewhere() {
        assert!(range.end <= block.start || range.start >= block.end, "{writer}");
    }
}

#[test]
fn constants_and_wind_operations() {
    assert_eq!(CB10_57_BITS.map(f32::from_bits), [1.0, 1.0, 1.3f32, 1.3f32]);
    assert_eq!(wind_row([1.0, 0.0, 0.0], 0.5), [1.0, 0.0, 0.0, 0.5]);
    let w = wind_row([3.0, 0.0, 4.0], 0.25);
    assert_eq!(w, [3.0 * (1.0f32 / 5.0), 0.0, 4.0 * (1.0f32 / 5.0), 0.25]);
    let t = template(&Feed::viewer([1.0, 0.0, 0.0, 0.5]));
    assert_eq!(t.len(), 43008);
    for stage in 0..2 {
        assert_eq!(row_floats(&t, row_at(stage, 10, 55)), [1.0, 0.0, 0.0, 0.5]);
        assert_eq!(row_floats(&t, row_at(stage, 10, 57)), [1.0, 1.0, 1.3, 1.3]);
        assert_eq!(&t[row_at(stage, 10, 13)..row_at(stage, 10, 14)], &[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    }
    for stage in 0..2 {
        assert_eq!(row_floats(&t, row_at(stage, 3, 3)), [1.0, 1.0, 1.0, 1.0]);
    }
    let written: usize = 5 * 2 * 16;
    assert_eq!(t.iter().filter(|b| **b != 0).count() <= written, true);
}

// ----------------------------------------------------------------- game files ----
/// Every Act I outdoor visual profile carries the same wind, so CB10[55] does not depend on the
/// time-of-day blend there.
#[test]
fn act1_outdoor_profiles_share_one_wind() {
    let src = game();
    let names = ["dawn1", "dawn2", "day", "dusk1", "dusk2", "night", "desecrated", "interior01_vis"];
    let files: Vec<String> = names.iter().map(|n| format!("data/hd/env/vis/act1_outdoors_{n}.json")).collect();
    need_game(&src, &files.iter().map(String::as_str).collect::<Vec<_>>());
    for f in &files {
        let w = profile_wind(&read_game(&src, f).unwrap()).unwrap();
        eprintln!("{f}: CB10[55] = {w:?}");
        assert_eq!(w, [1.0, 0.0, 0.0, 0.5], "{f}");
    }
}

/// The dead rows are unread by every tile-path program; the rows the template produces are read.
#[test]
fn tile_programs_read_set() {
    tile_programs_read_set_with(None);
}

/// The token walker's immediate read set matches an external reference read-set file program by program.
#[test]
#[ignore = "reads external constant-buffer read sets from D2R_BANK_READS_ORACLE outside git"]
fn tile_programs_read_set_equals_the_reference() {
    let path = std::path::PathBuf::from(std::env::var_os("D2R_BANK_READS_ORACLE").expect("D2R_BANK_READS_ORACLE"));
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    tile_programs_read_set_with(Some(serde_json::from_slice(&bytes).unwrap()));
}

fn tile_programs_read_set_with(oracle: Option<serde_json::Value>) {
    let src = game();
    let paths: Vec<&str> = TILE_PROGRAMS.iter().map(|p| p.0).collect();
    need_game(&src, &paths);
    let mut programs = vec![];
    for (path, key, stage, bank) in TILE_PROGRAMS {
        let bytes = read_game(&src, path).unwrap();
        let res = d2r_assets::shader_container::ShaderResource::parse(&bytes).unwrap();
        let dxbc = res.dxbc(key).unwrap();
        let reads = constant_reads(dxbc).unwrap();
        let sha = d2r_assets::prepared::sha256_hex(dxbc);
        eprintln!("{path}:{key} dxbc {} rows {} relative {:?}", &sha[..8], reads.rows.len(), reads.relative);
        if let Some(o) = &oracle {
            let name = format!("{}:{key}", path.rsplit('/').next().unwrap());
            let want: BTreeSet<String> = o[&name]["reads"].as_object().unwrap().keys().cloned().collect();
            let got: BTreeSet<String> = reads.rows.iter().map(|(c, r)| format!("cb{c}[{r}]")).collect();
            assert_eq!(got, want, "{name}: token walker vs reference read set");
            assert_eq!(o[&name]["sha"].as_str().unwrap(), &sha[..8], "{name} sha");
        }
        programs.push((stage, bank, reads));
    }
    if oracle.is_none() {
        eprintln!("note: external read-set oracle absent, reference cross-check not run");
    }
    let read = bank_rows_read(&programs).unwrap();
    // CB3[3] is unread by these programs, but the reflection family takes PS CB3[3].xy from the
    // bank, so the template produces the game value; it is listed here as a read-set fact only.
    for (blk, row, what) in [(3, 3, "VS CB3[3]"), (17, 3, "PS CB3[3]"), (10, 53, "VS CB10[53]"), (24, 53, "PS CB10[53]"), (10, 0, "VS CB10[0]"), (10, 13, "VS CB10[13]"), (10, 86, "VS CB10[86]")] {
        assert!(!read.contains(&(blk, row)), "{what} is read");
        eprintln!("{what}: unread by the {} tile programs", programs.len());
    }
    for (blk, row, what) in [(10, 55, "VS CB10[55] wind"), (10, 57, "VS CB10[57] wind constants"), (24, 13, "PS CB10[13] light grid"), (24, 86, "PS CB10[86] light volume")] {
        assert!(read.contains(&(blk, row)), "{what} is not read");
    }
    // PS CB10[0] is read (.x exposure only, written by the setter): CB10[0].yzw unread is a
    // component fact of the shader bytecode (cb10[0].x); recorded, not asserted here.
    assert!(read.contains(&(24, 0)));
}

/// t34 / t37 from the biome cubemap and the split-sum LUT, byte for byte against the capture.
#[test]
#[ignore = "reads the pond19 base packet capture outside git (D2R_ROOT or D2R_RESIDUE)"]
fn ibl_globals_equal_the_capture() {
    let src = game();
    need_game(&src, &[ACT1_OUTDOORS_BIOME, SPLITSUM_DDS, ACT1_OUTDOORS_DAY]);
    let mut read = |rel: &str| read_game(&src, rel).ok_or_else(|| Error(format!("{rel} absent")));
    let b = base_packet(&mut read, ACT1_OUTDOORS_BIOME, ACT1_OUTDOORS_DAY).unwrap();
    let cap = capture();
    assert_eq!(b.count, 2);
    assert_eq!(cap.globals.iter().map(|g| g.0).collect::<Vec<_>>(), vec![34, 37], "capture kept globals");
    let cube = parse_dds(&read_game(&src, &biome_cubemap(&read_game(&src, ACT1_OUTDOORS_BIOME).unwrap()).unwrap()).unwrap()).unwrap();
    let t34_len = 32 + cube.parts.iter().map(|r| 8 + r.len()).sum::<usize>();
    let ok34 = compare("t34 (biome cubemap, 6 x 9 parts)", &b.globals[..t34_len], &cap.globals[0].1);
    let ok37 = compare("t37 (splitsum.dds level 0)", &b.globals[t34_len..], &cap.globals[1].1);
    let all: Vec<u8> = cap.globals.iter().flat_map(|g| g.1.clone()).collect();
    let ok = compare("globals (t34 + t37)", &b.globals, &all);
    assert!(ok34 && ok37 && ok);
}

/// Template rows against the capture at the capture's own state: ranges other code writes are
/// masked in both; every remaining difference must be an explained row.
#[test]
#[ignore = "reads the pond19 base packet capture outside git (D2R_ROOT or D2R_RESIDUE)"]
fn template_rows_against_the_capture() {
    let src = game();
    need_game(&src, &[ACT1_OUTDOORS_DAY]);
    let cap = capture();
    let wind = profile_wind(&read_game(&src, ACT1_OUTDOORS_DAY).unwrap()).unwrap();
    let mut t = template(&Feed::viewer(wind));
    let mut c = cap.cb.clone();
    let mut masked = 0;
    for (r, _) in written_elsewhere() {
        masked += r.len();
        t[r.clone()].fill(0);
        c[r].fill(0);
    }
    let explained: BTreeMap<(usize, usize), &str> = [
        ((3, 3), "GAME-DIFFERS: VS CB3[3].zw, capture 0, game view writer w/W' = 1 (unread by the tile programs)"),
        ((17, 3), "GAME-DIFFERS: PS CB3[3].zw, capture 0, game view writer w/W' = 1 (reflections take .xy, equal)"),
        ((10, 13), "DEAD: VS CB10[13] unread by every tile VS (the capture set only the PS copy; the game writes one CB10 for both)"),
        ((10, 53), "DEAD: VS CB10[53] unread (the game writes the linear-depth range here)"),
        ((24, 53), "DEAD: PS CB10[53] unread (the game writes the linear-depth range here)"),
        ((10, 55), "GAME-DIFFERS: wind, capture strength 0, game = profile windDirection / windScale"),
        ((24, 55), "GAME-DIFFERS: wind (PS copy, unread by the tile PS)"),
        ((10, 57), "GAME-DIFFERS: wind constants, capture 0, game = .rdata (1, 1, 1.3, 1.3)"),
        ((24, 57), "GAME-DIFFERS: wind constants (PS copy, unread by the tile PS)"),
    ]
    .into_iter()
    .collect();
    let (mut equal_rows, mut diff_rows, mut unexplained) = (0, 0, vec![]);
    for blk in 0..28 {
        for row in 0..96 {
            let at = blk * BLOCK + row * 16;
            if t[at..at + 16] == c[at..at + 16] {
                equal_rows += 1;
                continue;
            }
            diff_rows += 1;
            let why = explained.get(&(blk, row)).copied().unwrap_or("UNEXPLAINED");
            eprintln!("row block {blk} ({}) row {row}: computed {:?} capture {:?} -> {why}", if blk < 14 { format!("VS b{blk}") } else { format!("PS b{}", blk - 14) }, row_floats(&t, at), row_floats(&c, at));
            if why == "UNEXPLAINED" {
                unexplained.push((blk, row));
            }
        }
    }
    eprintln!("rows: {equal_rows} equal, {diff_rows} differ of {} ({masked} bytes masked as written elsewhere)", 28 * 96);
    compare("template vs capture (masked)", &t, &c);
    assert!(unexplained.is_empty(), "unexplained rows {unexplained:?}");
}

/// The Preparer through the prep cache gives the same bytes as the direct computation.
#[test]
fn preparer_entry() {
    let src = game();
    need_game(&src, &[ACT1_OUTDOORS_BIOME, SPLITSUM_DDS, ACT1_OUTDOORS_DAY]);
    let dir = std::env::temp_dir().join(format!("bank-prepared-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = Cache::open(&dir, Mode::On).unwrap();
    let p = BaseConstants::default();
    let e = cache.ensure(&p, &src).unwrap();
    let mut read = |rel: &str| read_game(&src, rel).ok_or_else(|| Error(format!("{rel} absent")));
    let b = base_packet(&mut read, &p.biome, &p.profile).unwrap();
    assert_eq!(e.read("cb.bin").unwrap(), b.cb);
    assert_eq!(e.read("globals.bin").unwrap(), b.globals);
    assert_eq!(e.read("count.bin").unwrap(), 2u32.to_le_bytes());
    let again = cache.ensure(&p, &src).unwrap();
    assert_eq!(again.digest(), e.digest());
    let _ = std::fs::remove_dir_all(&dir);
}

/// dlsskeys DS1: one setter run reads one previous VP although the frame thread rewrites it meanwhile.
#[test]
fn frozen_previous_vp_holds_inside_one_run() {
    let a = [1.0f32; 16];
    let b = [2.0f32; 16];
    set_viewer_previous_vp(Some(a));
    let (inside, nested) = with_frozen_previous_vp(|| {
        set_viewer_previous_vp(Some(b)); // the frame thread's next frame
        let first = viewer_previous_vp();
        let nested = with_frozen_previous_vp(viewer_previous_vp);
        (first, nested)
    });
    assert_eq!(inside, Some(a));
    assert_eq!(nested, Some(a));
    assert_eq!(viewer_previous_vp(), Some(b), "outside the run the live value");
    set_viewer_previous_vp(None);
}
