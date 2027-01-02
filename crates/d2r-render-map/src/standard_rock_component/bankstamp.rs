//! d2r bundles cut 9 (local authored, where / when only): the streamed-map SourceBank setter
//! (`patch_map_bank45`) computes its frame-shared rows once per frame and stamps them into every
//! later bank of the same frame.
//!
//! Why: the setter writes two kinds of bytes into each 43 KB bank.
//! - Frame-shared bytes depend only on the frame inputs (camera, clock-blended light rows, exposure,
//!   DLSS hooks): CB3 rows (size, view x reflect, its inverse, projection, VP, previous VP), CB10
//!   exposure / time / LOD bias, PS CB0 day + SH, PS CB1 day rows + view-space key light.
//! - Source-dependent bytes are only the root 0 normal rows (transpose(inverse(world)) x view x
//!   reflect) and the root 16 unit-light flag.
//!
//! The first bank of a frame runs the canonical setter (`patch_bank45_numerical`, unchanged). Its
//! frame-shared ranges are kept. Every later bank with the same frame inputs copies its source,
//! copies those ranges, and computes only its root 0 rows and flag with the setter's own operations.
//! The bytes are the same as the setter's; the setter's checks run in the same order. The
//! unchanged-outside-ranges guard holds by construction (only the patch ranges are written).
//!
//! The original writes the camera block (CB3, view writer) once per view and the frame block (CB10)
//! once per frame, not once per object.
//!
//! ON by default; `D2R_BANK_STAMP=0` runs the setter for every bank (read once).
//! `D2R_BANK_AB=<n>` (timeline) alternates on / off in blocks of `n` frames.

use super::{AuthoredFrame, BankInversePolicy, need, patch_bank45_numerical, patch_ranges, read_matrix, write_floats};
use crate::Result;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const BANK: usize = 28 * 1536;
const FLAGS_AT: usize = 16 * 1536 + 320;
/// Root 0 normal rows written by the setter (3 rows of 3 floats plus a zero pad each).
const NORMAL: Range<usize> = 128..176;
/// The CB10[13].y LOD bias words (VS root 10, PS root 24), written only when the bias is not 0.
const BIAS_AT: [usize; 2] = [10 * 1536 + 212, 24 * 1536 + 212];
/// The CB10[13].zw light-grid words (perf light tiles, VS root 10, PS root 24), written only when the
/// viewer's light grid is not the default one cell (otherwise the source bytes stay).
const GRID_AT: [usize; 2] = [10 * 1536 + 216, 24 * 1536 + 216];

static OFF: AtomicBool = AtomicBool::new(false);
/// A stamp's first bank differed from the setter's: off for the run.
static FAILED: AtomicBool = AtomicBool::new(false);
/// Banks built from a stamp / by a full setter run while the stamp was on (all threads).
static STAMPED: AtomicU64 = AtomicU64::new(0);
static SETTER: AtomicU64 = AtomicU64::new(0);

/// (stamped banks, full setter runs) since the last call.
pub fn take_counts() -> (u64, u64) {
    (STAMPED.swap(0, Ordering::Relaxed), SETTER.swap(0, Ordering::Relaxed))
}

/// In-run A/B (timeline): turns the stamp off for the following frames.
pub fn set_bank_stamp_off(off: bool) {
    OFF.store(off, Ordering::Relaxed);
}

/// True unless `D2R_BANK_STAMP=0` or the in-run A/B turned it off.
pub fn bank_stamp() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("D2R_BANK_STAMP").map_or(true, |v| v.trim() != "0");
        println!("906 bankstamp: frame-shared bank rows computed once per frame and stamped per bank {} (D2R_BANK_STAMP=0 off)", if on { "ON" } else { "OFF" });
        on
    });
    on && !OFF.load(Ordering::Relaxed) && !FAILED.load(Ordering::Relaxed)
}

/// The setter's inputs that decide the frame-shared bytes.
struct Key {
    width: u32,
    height: u32,
    seconds: u32,
    view: [u32; 16],
    projection: [u32; 16],
    sh: [u8; 144],
    day: [u8; 80],
    exposure: Vec<u8>,
    previous_vp: Option<[u32; 16]>,
    lod_bias: u32,
    light_grid: [u32; 2],
}
fn bits(m: &[f32; 16]) -> [u32; 16] {
    std::array::from_fn(|i| m[i].to_bits())
}
impl Key {
    fn new(frame: &AuthoredFrame, sh: &[u8; 144], day: &[u8; 80], exposure: &[u8; 1568], previous_vp: Option<[f32; 16]>, lod_bias: f32, light_grid: [u32; 2]) -> Self {
        Self {
            width: frame.width,
            height: frame.height,
            seconds: frame.seconds.to_bits(),
            view: bits(&frame.view),
            projection: bits(&frame.projection),
            sh: *sh,
            day: *day,
            exposure: exposure.to_vec(),
            previous_vp: previous_vp.as_ref().map(bits),
            lod_bias: lod_bias.to_bits(),
            light_grid,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn matches(&self, frame: &AuthoredFrame, sh: &[u8; 144], day: &[u8; 80], exposure: &[u8; 1568], previous_vp: &Option<[f32; 16]>, lod_bias: f32, light_grid: [u32; 2]) -> bool {
        self.width == frame.width
            && self.height == frame.height
            && self.seconds == frame.seconds.to_bits()
            && self.view == bits(&frame.view)
            && self.projection == bits(&frame.projection)
            && self.lod_bias == lod_bias.to_bits()
            && self.light_grid == light_grid
            && self.previous_vp == previous_vp.as_ref().map(bits)
            && self.sh == *sh
            && self.day == *day
            && self.exposure[..] == exposure[..]
    }
}

/// The frame-shared bytes of one frame, taken from a canonical setter run.
struct Stamp {
    key: Key,
    /// view x reflectZ, as the setter computes it.
    vr: [f32; 16],
    /// The canonical bank the ranges are copied from.
    bank: Vec<u8>,
    ranges: Vec<Range<usize>>,
    /// The first bank built from this stamp was compared with a full setter run.
    checked: bool,
}
impl Stamp {
    fn new(key: Key, frame: &AuthoredFrame, bank: Vec<u8>) -> Self {
        let mut reflected = d2r_animation::identity();
        reflected[10] = -1.;
        let vr = d2r_animation::multiply(&frame.view, &reflected);
        // Words the setter writes only under a condition stay the source's otherwise: the LOD bias
        // (bias not 0) and the light grid (not the default one cell). They are cut out of the copied ranges.
        let mut holes: Vec<Range<usize>> = vec![];
        if f32::from_bits(key.lod_bias) == 0. {
            holes.extend(BIAS_AT.iter().map(|&a| a..a + 4));
        }
        if key.light_grid == d2r_map::bank_template::VIEWER_LIGHT_GRID {
            holes.extend(GRID_AT.iter().map(|&a| a..a + 8));
        }
        let mut ranges = vec![];
        for r in patch_ranges().into_iter().filter(|r| *r != NORMAL && r.start != FLAGS_AT) {
            let mut start = r.start;
            let mut cut: Vec<&Range<usize>> = holes.iter().filter(|h| h.start < r.end && h.end > r.start).collect();
            cut.sort_by_key(|h| h.start);
            for h in cut {
                if h.start > start {
                    ranges.push(start..h.start);
                }
                start = start.max(h.end);
            }
            if start < r.end {
                ranges.push(start..r.end);
            }
        }
        Self { key, vr, bank, ranges, checked: false }
    }
    /// The setter's result for `source` under this stamp's frame inputs.
    fn apply(&self, source: &[u8], unit_enabled: bool) -> Result<Vec<u8>> {
        // Source-dependent part, in the setter's order: world, its inverse, the normal rows.
        let mut world = read_matrix(source, 0)?;
        world[12..16].copy_from_slice(&[0., 0., 0., 1.]);
        let inv_world = BankInversePolicy::LegacyRock.inverse(&world)?;
        let transpose: [f32; 16] = std::array::from_fn(|i| inv_world[(i % 4) * 4 + i / 4]);
        let normal = d2r_animation::multiply(&transpose, &self.vr);
        // vr, vp and proj passed this check in the stamp's setter run.
        need(normal.iter().all(|v| v.is_finite()), "Rock frame transform overflow")?;
        let mut out = source.to_vec();
        let flags = u32::from_le_bytes(out[FLAGS_AT..FLAGS_AT + 4].try_into().unwrap()) | if unit_enabled { 2 } else { 0 };
        out[FLAGS_AT..FLAGS_AT + 4].copy_from_slice(&flags.to_le_bytes());
        for row in 0..3 {
            write_floats(&mut out, 128 + row * 16, &normal[row * 4..row * 4 + 3])?;
            out[140 + row * 16..144 + row * 16].fill(0);
        }
        for r in &self.ranges {
            out[r.clone()].copy_from_slice(&self.bank[r.clone()]);
        }
        Ok(out)
    }
}

/// Stamps kept per thread. Banks of one frame can carry different light rows (the environment blends
/// sh / day / exposure per window), so one frame may need several stamps; older frames' stamps never
/// match again and fall out first.
const SLOTS: usize = 8;

thread_local! {
    static STAMP: RefCell<Vec<Stamp>> = const { RefCell::new(Vec::new()) };
}

/// `patch_bank45_numerical(source, .., LegacyRock)` for the streamed map, with the frame-shared rows
/// stamped from the frame's first setter run. The caller checked the source length and the extent.
pub(super) fn patch(source: &[u8], frame: &AuthoredFrame, sh: &[u8; 144], day: &[u8; 80], exposure: &[u8; 1568], unit_enabled: bool) -> Result<Vec<u8>> {
    debug_assert_eq!(source.len(), BANK);
    let previous_vp = d2r_map::bank_template::viewer_previous_vp();
    let lod_bias = d2r_map::bank_template::viewer_lod_bias();
    let light_grid = d2r_map::bank_template::viewer_light_grid();
    STAMP.with(|cell| {
        let mut cell = cell.borrow_mut();
        if let Some(stamp) = cell.iter_mut().rev().find(|s| s.key.matches(frame, sh, day, exposure, &previous_vp, lod_bias, light_grid)) {
            let out = stamp.apply(source, unit_enabled)?;
            debug_assert!(super::unchanged_outside_patch_ranges(source, &out));
            if !stamp.checked {
                // Runtime check (once per stamp): the first stamped bank equals a full setter run, so a setter
                // input or write the stamp does not know turns the stamp off instead of drawing wrong bytes.
                let full = patch_bank45_numerical(source, frame, sh, day, exposure, unit_enabled, BankInversePolicy::LegacyRock)?;
                if full != out {
                    let at = full.iter().zip(&out).position(|(a, b)| a != b).unwrap_or(0);
                    FAILED.store(true, Ordering::Relaxed);
                    cell.clear();
                    println!("906 bankstamp: OFF (a stamped bank differs from the setter at byte {at}, root {}); every bank runs the full setter", at / 1536);
                    SETTER.fetch_add(1, Ordering::Relaxed);
                    return Ok(full);
                }
                stamp.checked = true;
            }
            STAMPED.fetch_add(1, Ordering::Relaxed);
            return Ok(out);
        }
        SETTER.fetch_add(1, Ordering::Relaxed);
        let bank = patch_bank45_numerical(source, frame, sh, day, exposure, unit_enabled, BankInversePolicy::LegacyRock)?;
        // Keep the stamp only when the DLSS hook values did not change during the setter run.
        let (previous_after, bias_after) = (d2r_map::bank_template::viewer_previous_vp(), d2r_map::bank_template::viewer_lod_bias());
        if previous_after == previous_vp && bias_after.to_bits() == lod_bias.to_bits() && d2r_map::bank_template::viewer_light_grid() == light_grid {
            if cell.len() == SLOTS {
                cell.remove(0);
            }
            cell.push(Stamp::new(Key::new(frame, sh, day, exposure, previous_vp, lod_bias, light_grid), frame, bank.clone()));
        }
        Ok(bank)
    })
}

#[cfg(test)]
mod tests {
    use super::super::patch_map_bank45;
    use super::*;

    fn frame(i: u32) -> AuthoredFrame {
        let cam = crate::map_terrain::OriginalCamera::gameplay([2300., 2., 220.]).unwrap();
        cam.frame([2300. + i as f32 * 3.5, 2., 220. - i as f32], i as f32 / 60.)
    }
    fn rows(i: u32) -> ([u8; 144], [u8; 80], [u8; 1568]) {
        let f = |k: usize| (((k as u32).wrapping_mul(2654435761) ^ i) % 1000) as f32 / 250. - 2.;
        let mut sh = [0u8; 144];
        let mut day = [0u8; 80];
        let mut exposure = [0u8; 1568];
        for (k, c) in sh.chunks_exact_mut(4).enumerate() {
            c.copy_from_slice(&f(k).to_le_bytes());
        }
        for (k, c) in day.chunks_exact_mut(4).enumerate() {
            c.copy_from_slice(&f(k + 100).to_le_bytes());
        }
        for (k, c) in exposure.chunks_exact_mut(4).enumerate() {
            c.copy_from_slice(&f(k + 200).abs().to_le_bytes());
        }
        (sh, day, exposure)
    }
    /// A source bank with a scaled, rotated (for odd `k` mirrored) world and pseudo-random bytes elsewhere.
    fn source(k: u32) -> Vec<u8> {
        let mut b: Vec<u8> = (0..BANK as u32).map(|i| (i.wrapping_mul(31).wrapping_add(k * 7919) >> 3) as u8).collect();
        let (s, c) = ((k as f32 * 0.37).sin(), (k as f32 * 0.37).cos());
        let m = if k % 2 == 1 { -1. } else { 1. };
        let world = [c * m * 1.3, 0., -s, 0., 0., 0.9, 0., 0., s, 0., c * 1.1, 0., 100. + k as f32, 2., -40., 1.];
        for (i, v) in world.iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    /// bundles cut 9: the stamped banks equal the canonical setter's, byte for byte, over many sources,
    /// frames, unit flags, light rows, both DLSS hook states (previous VP, LOD bias) and both light grids
    /// (default one cell, the game's tiles); the runtime check never trips; setter errors
    /// (singular and nonfinite worlds) are the same. CPU only.
    #[test]
    fn bank_stamp_equals_setter() {
        // This test mutates process-wide viewer hooks and deliberately trips the stamp
        // fallback. Isolate the writer from every concurrent bank reader and counter.
        let module = module_path!().split_once("::").unwrap().1;
        let name = format!("{module}::bank_stamp_equals_setter");
        let args = ["--exact", name.as_str(), "--test-threads=1", "--nocapture"];
        const CHILD: &str = "D2R_TEST_BANK_STAMP_CHILD";
        const DONE: &str = "bank stamp comparison complete";
        if let Some(value) = std::env::var_os(CHILD) {
            assert_eq!(value, "1");
            assert!(std::env::args_os().skip(1).eq(args.map(std::ffi::OsString::from)));
            compare_banks();
            eprintln!("{DONE}");
            return;
        }

        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args(args)
            .output()
            .expect("run the isolated bank comparison");
        let log = String::from_utf8_lossy(&child.stderr);
        assert!(
            child.status.success() && log.lines().any(|line| line == DONE),
            "bank comparison did not finish: {}\n{}\n{log}",
            child.status,
            String::from_utf8_lossy(&child.stdout),
        );
    }

    fn compare_banks() {
        type Rows = ([u8; 144], [u8; 80], [u8; 1568]);
        let canonical = |s: &[u8], f: &AuthoredFrame, r: &Rows, unit: bool| {
            patch_bank45_numerical(s, f, &r.0, &r.1, &r.2, unit, BankInversePolicy::LegacyRock).map_err(|e| e.to_string())
        };
        let stamped = |s: &[u8], f: &AuthoredFrame, r: &Rows, unit: bool| {
            set_bank_stamp_off(false);
            patch(s, f, &r.0, &r.1, &r.2, unit).map_err(|e| e.to_string())
        };
        FAILED.store(false, Ordering::Relaxed);
        let mut compared = 0;
        let mut stamped_runs = 0;
        let (one, game) = (d2r_map::bank_template::VIEWER_LIGHT_GRID, d2r_map::bank_template::GAME_LIGHT_GRID);
        for (dlss, grid) in [(false, one), (true, one), (false, game), (true, game)] {
            d2r_map::bank_template::set_viewer_light_grid(grid);
            if dlss {
                d2r_map::bank_template::set_viewer_previous_vp(Some(std::array::from_fn(|i| i as f32 * 0.25 - 1.)));
                d2r_map::bank_template::set_viewer_lod_bias(-1.5);
            } else {
                d2r_map::bank_template::set_viewer_previous_vp(None);
                d2r_map::bank_template::set_viewer_lod_bias(0.);
            }
            for fi in 0..6 {
                let f = frame(fi);
                let r = rows(fi / 2);
                for k in 0..24 {
                    let s = source(k);
                    let unit = k % 3 == 0;
                    let with_stamp = STAMP.with(|c| c.borrow().iter().any(|st| st.key.matches(&f, &r.0, &r.1, &r.2, &d2r_map::bank_template::viewer_previous_vp(), d2r_map::bank_template::viewer_lod_bias(), grid)));
                    let a = canonical(&s, &f, &r, unit).unwrap();
                    let b = stamped(&s, &f, &r, unit).unwrap();
                    assert!(a == b, "dlss {dlss} grid {grid:?} frame {fi} source {k}: stamped bank differs");
                    assert!(!FAILED.load(Ordering::Relaxed), "dlss {dlss} grid {grid:?} frame {fi} source {k}: the runtime check tripped");
                    compared += 1;
                    stamped_runs += with_stamp as usize;
                }
                // Error parity: singular and nonfinite worlds (with this frame's stamp present).
                let mut singular = source(1);
                singular[0..64].fill(0);
                let mut nonfinite = source(2);
                nonfinite[20..24].copy_from_slice(&f32::NAN.to_le_bytes());
                for bad in [singular, nonfinite] {
                    assert_eq!(canonical(&bad, &f, &r, false).unwrap_err(), stamped(&bad, &f, &r, false).unwrap_err());
                }
            }
        }
        d2r_map::bank_template::set_viewer_previous_vp(None);
        d2r_map::bank_template::set_viewer_lod_bias(0.);
        d2r_map::bank_template::set_viewer_light_grid(one);
        // Each frame's first bank runs the setter; the other 23 use the stamp.
        assert_eq!(stamped_runs, compared - 24, "stamped banks");
        // Two light-row sets interleaved within one frame (environment windows): one setter run per set.
        let (f, ra, rb) = (frame(7), rows(7), rows(8));
        let before = STAMP.with(|c| c.borrow().len());
        take_counts(); // reset
        for k in 0..16 {
            let r = if k % 2 == 0 { &ra } else { &rb };
            let s = source(k);
            assert!(canonical(&s, &f, r, false).unwrap() == stamped(&s, &f, r, false).unwrap(), "interleaved rows, source {k}");
        }
        let (hits, misses) = take_counts();
        assert_eq!((hits, misses), (14, 2), "interleaved rows: stamped / setter runs");
        assert!(STAMP.with(|c| c.borrow().len()) <= SLOTS && before <= SLOTS);
        // Through the public entry as well (the hook in patch_map_bank45).
        let (f, r) = (frame(9), rows(9));
        for k in 0..4 {
            let s = source(k);
            assert!(canonical(&s, &f, &r, true).unwrap() == patch_map_bank45(&s, &f, &r.0, &r.1, &r.2, true).unwrap(), "public entry, source {k}");
        }
        assert!(!FAILED.load(Ordering::Relaxed), "the runtime check never trips");
        // The runtime check: a stamp whose bytes do not match the setter turns the stamp off for the run
        // and returns the setter's bank.
        let (f, r) = (frame(11), rows(11));
        let _ = stamped(&source(3), &f, &r, false).unwrap();
        STAMP.with(|c| {
            let mut c = c.borrow_mut();
            let st = c.last_mut().unwrap();
            let at = st.ranges[0].start;
            st.bank[at] ^= 1;
        });
        let s = source(4);
        assert!(canonical(&s, &f, &r, false).unwrap() == stamped(&s, &f, &r, false).unwrap(), "a tripped check returns the setter bank");
        assert!(FAILED.load(Ordering::Relaxed) && !bank_stamp(), "a tripped check turns the stamp off");
        FAILED.store(false, Ordering::Relaxed);
        eprintln!("bankstamp: {compared} banks compared, {stamped_runs} stamped");
    }
}
