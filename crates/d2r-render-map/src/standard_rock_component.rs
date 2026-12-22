//! SourceBank host-f32 setters and the authored frame shared by the map renderer.
//!
//! The old Standard rock Bevy component, capture and command were
//! removed with Bevy. The setter arithmetic, ranges and tests below are unchanged.
use crate::{Result, need};
use serde::Serialize;
use std::ops::Range;

pub const BANK_BYTES: usize = 28 * 1536;

fn invalid(message: impl Into<String>) -> crate::Error {
    crate::Error::Invalid(message.into())
}


/// SourceBank pure HOST-f32 bank setters only. Caller authenticates original
/// source/profile and snapshot ownership; this does not mint any shader, World,
/// light-buffer, residency, or current-frame capability. No Water-only setters.
pub(crate) fn patch_source_banks(
    source: &[u8],
    frame: &AuthoredFrame,
    sh: &[u8; 144],
    day: &[u8; 80],
    exposure: &[u8; 1568],
    unit_enabled: bool,
) -> Result<Vec<u8>> {
    need(
        source.len() == 28 * 1536,
        "SourceBank45 requires all28 complete banks",
    )?;
    frame.validate()?;
    patch_bank45_numerical(
        source,
        frame,
        sh,
        day,
        exposure,
        unit_enabled,
        BankInversePolicy::LegacyRock,
    )
}

pub mod bankstamp; // bundles HOOK cut 9 (frame-shared setter rows stamped per bank)

/// 923: the same SourceBank setter for the streamed-map domains at any
/// admitted output extent (`AuthoredFrame::validate_map_extent`). Identical
/// arithmetic; Rock/background callers keep the native1080 entry above.
pub fn patch_map_bank45(
    source: &[u8],
    frame: &AuthoredFrame,
    sh: &[u8; 144],
    day: &[u8; 80],
    exposure: &[u8; 1568],
    unit_enabled: bool,
) -> Result<Vec<u8>> {
    need(
        source.len() == 28 * 1536,
        "SourceBank45 requires all28 complete banks",
    )?;
    frame.validate_map_extent()?;
    // perf trace (timing only): builds per frame and their time.
    let _trace = BankTrace(std::time::Instant::now());
    // bundles HOOK cut 9: frame-shared rows computed once per frame, stamped per bank (same bytes).
    if bankstamp::bank_stamp() {
        return bankstamp::patch(source, frame, sh, day, exposure, unit_enabled);
    }
    patch_bank45_numerical(
        source,
        frame,
        sh,
        day,
        exposure,
        unit_enabled,
        BankInversePolicy::LegacyRock,
    )
}

/// Finite frozen background extents, independent of Rock/UNIT consumer admission.
/// This enum and the pure setter grant no resource, shader or current-host authority.
/// 906 (free cameras): the camera-independent factor of root 0's normal rows,
/// transpose(inverse(world with zero translation)), exactly as
/// `patch_bank45_numerical` (LegacyRock inverse) computes it.
pub fn source_bank_normal_transpose(source: &[u8]) -> Result<[f32; 16]> {
    let mut world = read_matrix(source, 0)?;
    world[12..16].copy_from_slice(&[0., 0., 0., 1.]);
    let inv_world = inverse(&world)?;
    Ok(std::array::from_fn(|i| inv_world[(i % 4) * 4 + i / 4]))
}
/// 906: root 0 of the canonical SourceBank setter for `view` from the source
/// root 0 and its cached `source_bank_normal_transpose`, with the setter's own
/// operations (normal = transpose x view x reflectZ; rows 0..2 at +128, pad 0).
/// The setter writes nothing else into root 0.
pub fn source_bank_root0(source_root0: &[u8], transpose: &[f32; 16], view: &[f32; 16]) -> Result<Vec<u8>> {
    need(source_root0.len() == 1536, "one source root")?;
    let mut reflected = d2r_animation::identity();
    reflected[10] = -1.;
    let vr = d2r_animation::multiply(view, &reflected);
    let normal = d2r_animation::multiply(transpose, &vr);
    need(normal.iter().all(|v| v.is_finite()), "Rock frame transform overflow")?;
    let mut out = source_root0.to_vec();
    for row in 0..3 {
        write_floats(&mut out, 128 + row * 16, &normal[row * 4..row * 4 + 3])?;
        out[140 + row * 16..144 + row * 16].fill(0);
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackgroundBankExtent {
    Native4k,
    Native1080,
}
impl BackgroundBankExtent {
    fn size(self) -> (u32, u32) {
        match self {
            Self::Native4k => (3840, 2160),
            Self::Native1080 => (1920, 1080),
        }
    }
}

/// Explicit background-only numerical entry. UNIT override is always disabled.
/// Existing Rock callers continue through patch_source_banks/validate.
pub(crate) fn patch_background_bank(
    source: &[u8],
    frame: &AuthoredFrame,
    expected: BackgroundBankExtent,
    sh: &[u8; 144],
    day: &[u8; 80],
    exposure: &[u8; 1568],
) -> Result<Vec<u8>> {
    need(
        source.len() == 28 * 1536,
        "SourceBank45 requires all28 complete banks",
    )?;
    frame.validate_background_bank(expected)?;
    need(
        source[16 * 1536 + 320..16 * 1536 + 324] == [0; 4],
        "Background requires retained zero light/shadow mask",
    )?;
    patch_bank45_numerical(
        source,
        frame,
        sh,
        day,
        exposure,
        false,
        BankInversePolicy::BackgroundReference,
    )
}

// Selected only by the two checked source entries above, never by a caller,
// serialized value, arbitrary function pointer, resource handle or runtime bool.
#[derive(Clone, Copy)]
enum BankInversePolicy {
    LegacyRock,
    BackgroundReference,
}
impl BankInversePolicy {
    fn inverse(self, matrix: &[f32; 16]) -> Result<[f32; 16]> {
        match self {
            Self::LegacyRock => inverse(matrix),
            Self::BackgroundReference => crate::background_inverse::inverse_checked(matrix),
        }
    }
}

/// Counts one setter build and its time into the frame trace when dropped.
struct BankTrace(std::time::Instant);
impl Drop for BankTrace {
    fn drop(&mut self) {
        crate::frame_trace::add(crate::frame_trace::Slot::BankBuilds, 1);
        crate::frame_trace::add_since(crate::frame_trace::Slot::BankNs, self.0);
    }
}

// One unchanged arithmetic body, shared only after the respective caller's
// numeric/extent qualification. Keep operand order and the existing inverse.
fn patch_bank45_numerical(
    source: &[u8],
    frame: &AuthoredFrame,
    sh: &[u8; 144],
    day: &[u8; 80],
    exposure: &[u8; 1568],
    unit_enabled: bool,
    inverse_policy: BankInversePolicy,
) -> Result<Vec<u8>> {
    let inverse = |matrix: &[f32; 16]| inverse_policy.inverse(matrix);
    let e = read_f32(exposure.as_slice(), 1552)?;
    need(e.is_finite(), "Rock source exposure is nonfinite")?;
    for bytes in [sh.as_slice(), day.as_slice()] {
        need(
            bytes
                .chunks_exact(4)
                .all(|v| f32::from_le_bytes(v.try_into().unwrap()).is_finite()),
            "Rock source lighting rows are nonfinite",
        )?;
    }
    let mut reflected = d2r_animation::identity();
    reflected[10] = -1.;
    let vr = d2r_animation::multiply(&frame.view, &reflected);
    let vp = d2r_animation::multiply(&frame.view, &frame.projection);
    // CB3 rows 13..16 = projection of the reflected view space (STATED layout,
    // 0xD0 = P), so that rows 5..8 x rows
    // 13..16 = rows 21..24. vs_clutter_v projects through these rows; zero rows left every
    // clutter clip position at 0. reflected x reflected = identity.
    let proj = d2r_animation::multiply(&reflected, &frame.projection);
    let iv = inverse(&vr)?;
    let mut world = read_matrix(source, 0)?;
    world[12..16].copy_from_slice(&[0., 0., 0., 1.]);
    let inv_world = inverse(&world)?;
    let transpose = std::array::from_fn(|i| inv_world[(i % 4) * 4 + i / 4]);
    let normal = d2r_animation::multiply(&transpose, &vr);
    need(
        normal
            .iter()
            .chain(vr.iter())
            .chain(vp.iter())
            .chain(proj.iter())
            .all(|v| v.is_finite()),
        "Rock frame transform overflow",
    )?;
    let mut final_bank = source.to_vec();
    let flags_at = 16 * 1536 + 320;
    let flags = u32::from_le_bytes(final_bank[flags_at..flags_at + 4].try_into().unwrap())
        | if unit_enabled { 2 } else { 0 };
    final_bank[flags_at..flags_at + 4].copy_from_slice(&flags.to_le_bytes());
    for row in 0..3 {
        write_floats(
            &mut final_bank,
            128 + row * 16,
            &normal[row * 4..row * 4 + 3],
        )?;
        final_bank[140 + row * 16..144 + row * 16].fill(0);
    }
    for stage in 0..2 {
        let base = (stage * 14 + 3) * 1536;
        // CB3[29..32] = previous jittered VP while the viewer runs the
        // original velocity pass for DLSS SR; otherwise the current VP as before.
        let previous_vp = d2r_map::bank_template::viewer_previous_vp();
        let vp_prev = previous_vp.as_ref().unwrap_or(&vp);
        for (offset, matrix) in [(80, &vr), (144, &iv), (208, &proj), (336, &vp), (464, vp_prev)] {
            write_floats(&mut final_bank, base + offset, matrix)?;
        }
        let size = [
            frame.width as f32,
            frame.height as f32,
            1. / frame.width as f32,
            1. / frame.height as f32,
        ];
        write_floats(&mut final_bank, base, &size)?;
        write_floats(&mut final_bank, base + 16, &size)?;
        write_floats(
            &mut final_bank,
            (stage * 14 + 10) * 1536 + 44,
            &[frame.seconds],
        )?;
        final_bank[(stage * 14 + 10) * 1536..(stage * 14 + 10) * 1536 + 4]
            .copy_from_slice(&exposure.as_slice()[1552..1556]);
        // CB10[13].y texture LOD bias while DLSS SR runs (the game writes it per
        // frame when its DLSS object exists). 0 = the source bytes stay.
        let bias = d2r_map::bank_template::viewer_lod_bias();
        if bias != 0. {
            write_floats(&mut final_bank, (stage * 14 + 10) * 1536 + 212, &[bias])?;
        }
        // CB10[13].zw = the light-grid size the bound light buffers carry
        // (the game writes 32, 20). One cell (default) = the source bytes stay.
        let tiles = d2r_map::bank_template::viewer_light_grid();
        if tiles != d2r_map::bank_template::VIEWER_LIGHT_GRID {
            let at = (stage * 14 + 10) * 1536 + 216;
            final_bank[at..at + 4].copy_from_slice(&tiles[0].to_le_bytes());
            final_bank[at + 4..at + 8].copy_from_slice(&tiles[1].to_le_bytes());
        }
    }
    final_bank[14 * 1536..14 * 1536 + 16].copy_from_slice(&day.as_slice()[..16]);
    final_bank[14 * 1536 + 16..14 * 1536 + 160].copy_from_slice(sh.as_slice());
    final_bank[15 * 1536..15 * 1536 + 64].copy_from_slice(&day.as_slice()[16..80]);
    let light = transform4([-0.434260965728, -0.737277284500, 0.517532156637, 0.], &vr);
    write_floats(&mut final_bank, 15 * 1536 + 48, &light)?;
    need(
        unchanged_outside_patch_ranges(source, &final_bank),
        "Rock final bank modified a byte outside source setters",
    )?;
    Ok(final_bank)
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoredFrame {
    pub width: u32,
    pub height: u32,
    pub seconds: f32,
    /// Row-vector matrices; explicitly authored, not the game camera.
    pub view: [f32; 16],
    pub projection: [f32; 16],
}
impl AuthoredFrame {
    pub fn validate(&self) -> Result<()> {
        need(
            self.width == 1920
                && self.height == 1080
                && self.seconds.is_finite()
                && self.seconds >= 0.,
            "Rock authored diagnostic requires explicit native1080/time",
        )?;
        self.validate_bank_matrices()
    }
    /// Validates a map frame at any runtime extent (`check_runtime_extent`, 1..=4096 per axis).
    pub fn validate_map_extent(&self) -> Result<()> {
        d2r_map::renderer_prep::check_runtime_extent([self.width, self.height])
            .map_err(|e| invalid(format!("map frame extent: {e}")))?;
        need(self.seconds.is_finite() && self.seconds >= 0., "map frame requires finite nonnegative time")?;
        self.validate_bank_matrices()
    }
    fn validate_background_bank(&self, expected: BackgroundBankExtent) -> Result<()> {
        need(
            (self.width, self.height) == expected.size(),
            "Background frame differs from explicit frozen extent",
        )?;
        need(
            self.seconds.is_finite() && self.seconds >= 0.,
            "Background requires finite nonnegative time",
        )?;
        self.validate_bank_matrices()
    }
    fn validate_bank_matrices(&self) -> Result<()> {
        need(
            self.view
                .iter()
                .chain(self.projection.iter())
                .all(|v| v.is_finite()),
            "Rock source frame nonfinite",
        )?;
        need(
            self.view[3] == 0. && self.view[7] == 0. && self.view[11] == 0. && self.view[15] == 1.,
            "Rock authored camera view is not affine",
        )?;
        inverse(&self.view)?;
        inverse(&self.projection)?;
        Ok(())
    }
}
fn read_f32(bytes: &[u8], offset: usize) -> Result<f32> {
    Ok(f32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or_else(|| invalid("Rock float range"))?
            .try_into()
            .unwrap(),
    ))
}
fn read_matrix(bytes: &[u8], offset: usize) -> Result<[f32; 16]> {
    let mut matrix = [0.; 16];
    for (i, v) in matrix.iter_mut().enumerate() {
        *v = read_f32(bytes, offset + i * 4)?;
    }
    need(
        matrix.iter().all(|v| v.is_finite()),
        "Rock source matrix nonfinite",
    )?;
    Ok(matrix)
}
fn inverse(matrix: &[f32; 16]) -> Result<[f32; 16]> {
    let m = glam::Mat4::from_cols_array(matrix);
    need(
        m.determinant().is_finite() && m.determinant() != 0.,
        "Rock source matrix singular",
    )?;
    let inverse = m.inverse().to_cols_array();
    need(
        inverse.iter().all(|v| v.is_finite()),
        "Rock source inverse overflow",
    )?;
    Ok(inverse)
}
fn transform4(value: [f32; 4], matrix: &[f32; 16]) -> [f32; 4] {
    std::array::from_fn(|column| {
        value[0] * matrix[column]
            + value[1] * matrix[4 + column]
            + value[2] * matrix[8 + column]
            + value[3] * matrix[12 + column]
    })
}
fn write_floats(bytes: &mut [u8], offset: usize, values: &[f32]) -> Result<()> {
    need(
        values.iter().all(|v| v.is_finite()),
        "Rock source setter nonfinite result",
    )?;
    let end = offset
        .checked_add(values.len() * 4)
        .ok_or_else(|| invalid("Rock setter overflow"))?;
    let target = bytes
        .get_mut(offset..end)
        .ok_or_else(|| invalid("Rock setter range"))?;
    for (v, b) in values.iter().zip(target.chunks_exact_mut(4)) {
        b.copy_from_slice(&v.to_le_bytes());
    }
    Ok(())
}
/// The setters' guard (every byte outside `patch_ranges()` equals the source) as
/// slice comparisons of the gaps between the sorted ranges; same result as the per-byte form
/// `source.iter().zip(patched).enumerate().all(|(i, (a, b))| a == b || ranges.iter().any(|r|
/// r.contains(&i)))`, without a range Vec per call (the streamed-map setter runs ~100 times
/// per viewer frame).
fn unchanged_outside_patch_ranges(source: &[u8], patched: &[u8]) -> bool {
    static SORTED: std::sync::OnceLock<Vec<Range<usize>>> = std::sync::OnceLock::new();
    if source.len() != patched.len() {
        return false;
    }
    let ranges = SORTED.get_or_init(|| {
        let mut r = patch_ranges();
        r.sort_by_key(|r| r.start);
        r
    });
    let n = source.len();
    let mut at = 0;
    for r in ranges {
        let end = r.start.min(n);
        if end > at && source[at..end] != patched[at..end] {
            return false;
        }
        at = at.max(r.end.min(n));
    }
    source[at..] == patched[at..]
}

fn patch_ranges() -> Vec<Range<usize>> {
    let mut ranges = vec![
        128..176,
        16 * 1536 + 320..16 * 1536 + 324,
        14 * 1536..14 * 1536 + 160,
        15 * 1536..15 * 1536 + 64,
    ];
    for stage in 0..2 {
        let base = (stage * 14 + 3) * 1536;
        ranges.extend([
            base..base + 32,
            base + 80..base + 272,
            base + 336..base + 400,
            base + 464..base + 528,
            (stage * 14 + 10) * 1536..(stage * 14 + 10) * 1536 + 4,
            (stage * 14 + 10) * 1536 + 44..(stage * 14 + 10) * 1536 + 48,
            (stage * 14 + 10) * 1536 + 212..(stage * 14 + 10) * 1536 + 224, // CB10[13].y; perf HOOK:.zw light tiles
        ]);
    }
    ranges
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authored_frame_and_patch_ranges_are_bounded() {
        let frame = AuthoredFrame {
            width: 1920,
            height: 1080,
            seconds: 0.,
            view: d2r_animation::identity(),
            projection: d2r_animation::identity(),
        };
        frame.validate().unwrap();
        for width in [0, 960, 3840] {
            let mut bad = frame.clone();
            bad.width = width;
            assert!(bad.validate().is_err());
        }
        let mut bad = frame.clone();
        bad.view[0] = f32::NAN;
        assert!(bad.validate().is_err());
        let mut bad = frame.clone();
        bad.view[0] = 0.;
        assert!(bad.validate().is_err());
        let mut bad = frame;
        bad.seconds = -1.;
        assert!(bad.validate().is_err());
        assert!(
            patch_ranges()
                .iter()
                .all(|r| r.start < r.end && r.end <= BANK_BYTES)
        );
        // The slice guard equals the per-byte guard for one changed byte at every
        // range edge and on a stride over the bank.
        let ranges = patch_ranges();
        let source = vec![0u8; BANK_BYTES];
        let mut probes: Vec<usize> = (0..BANK_BYTES).step_by(7).collect();
        for r in &ranges {
            probes.extend([r.start.saturating_sub(1), r.start, r.end - 1, r.end.min(BANK_BYTES - 1)]);
        }
        for i in probes {
            let mut patched = source.clone();
            patched[i] = 1;
            let per_byte = source
                .iter()
                .zip(&patched)
                .enumerate()
                .all(|(i, (a, b))| a == b || ranges.iter().any(|r| r.contains(&i)));
            assert_eq!(unchanged_outside_patch_ranges(&source, &patched), per_byte, "byte {i}");
        }
        assert!(unchanged_outside_patch_ranges(&source, &source));
        assert!(
            !patch_ranges()
                .iter()
                .any(|r| r.contains(&((14 + 10) * 1536 + 1372))
                    || r.contains(&((14 + 10) * 1536 + 1388)))
        );
    }
    #[test]
    fn bank_inverse_policy_preserves_old_native1080_qualification_and_numerics() {
        let mut source = vec![0; BANK_BYTES];
        write_floats(&mut source, 0, &d2r_animation::identity()).unwrap();
        let mut frame = AuthoredFrame {
            width: 1920,
            height: 1080,
            seconds: 1.,
            view: {
                let mut m = d2r_animation::identity();
                m[10] = -1.;
                m
            },
            projection: d2r_animation::identity(),
        };
        let new = |f: &AuthoredFrame, extent| {
            patch_background_bank(&source, f, extent, &[0; 144], &[0; 80], &[0; 1568])
        };
        let original =
            patch_source_banks(&source, &frame, &[0; 144], &[0; 80], &[0; 1568], false)
                .unwrap();
        let reference1080 = new(&frame, BackgroundBankExtent::Native1080).unwrap();
        // Existing Rock keeps its original glam inverse, including negative zero.
        // The new background entry alone selects the accepted reference schedule.
        let mut reflection = d2r_animation::identity();
        reflection[10] = -1.;
        let vr = d2r_animation::multiply(&frame.view, &reflection);
        let legacy_inverse = inverse(&vr).unwrap();
        for base in [3 * 1536 + 144, 17 * 1536 + 144] {
            for (i, v) in legacy_inverse.iter().enumerate() {
                assert_eq!(&original[base + i * 4..base + i * 4 + 4], &v.to_le_bytes());
            }
            assert_eq!(
                u32::from_le_bytes(original[base + 12..base + 16].try_into().unwrap()),
                0x80000000
            );
            assert_eq!(&reference1080[base + 12..base + 16], &0u32.to_le_bytes());
        }
        assert!(
            original
                .iter()
                .zip(&reference1080)
                .enumerate()
                .all(|(at, (a, b))| a == b
                    || [
                        3 * 1536 + 144..3 * 1536 + 208,
                        17 * 1536 + 144..17 * 1536 + 208
                    ]
                    .iter()
                    .any(|r| r.contains(&at)))
        );
        assert!(new(&frame, BackgroundBankExtent::Native4k).is_err());
        frame.width = 3840;
        frame.height = 2160;
        let native = new(&frame, BackgroundBankExtent::Native4k).unwrap();
        assert!(new(&frame, BackgroundBankExtent::Native1080).is_err());
        assert_eq!(
            frame.validate().unwrap_err().to_string(),
            "render input: Rock authored diagnostic requires explicit native1080/time"
        );
        for unit in [false, true] {
            assert!(
                patch_source_banks(&source, &frame, &[0; 144], &[0; 80], &[0; 1568], unit)
                    .is_err()
            );
        }
        // Same arithmetic at both extents: only the two viewport rows in each
        // stage's b3 may differ. This synthetic test is not native parity.
        let changed = reference1080
            .chunks_exact(4)
            .zip(native.chunks_exact(4))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| i * 4)
            .collect::<Vec<_>>();
        let expected = [3 * 1536, 17 * 1536]
            .into_iter()
            .flat_map(|at| (at..at + 32).step_by(4))
            .collect::<Vec<_>>();
        assert_eq!(changed, expected);
        assert_eq!(&native[16 * 1536 + 320..16 * 1536 + 324], &[0; 4]);
    }
    #[test]
    fn bank_numeric_validation_refuses_invalid_inputs_without_old_admission_widening() {
        let mut source = vec![0; BANK_BYTES];
        write_floats(&mut source, 0, &d2r_animation::identity()).unwrap();
        for (width, height, extent) in [
            (3840, 2160, BackgroundBankExtent::Native4k),
            (1920, 1080, BackgroundBankExtent::Native1080),
        ] {
            let frame = AuthoredFrame {
                width,
                height,
                seconds: 0.,
                view: d2r_animation::identity(),
                projection: d2r_animation::identity(),
            };
            let check = |f: &AuthoredFrame| {
                patch_background_bank(&source, f, extent, &[0; 144], &[0; 80], &[0; 1568])
            };
            check(&frame).unwrap();
            for (w, h) in [(0, 0), (3840, 1080), (1920, 2160), (4096, 2160), (960, 540)] {
                let mut bad = frame.clone();
                bad.width = w;
                bad.height = h;
                assert!(check(&bad).is_err());
                assert!(bad.validate().is_err());
            }
            for seconds in [-1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut bad = frame.clone();
                bad.seconds = seconds;
                assert!(check(&bad).is_err());
                assert!(
                    patch_source_banks(
                        &source, &bad, &[0; 144], &[0; 80], &[0; 1568], false
                    )
                    .is_err()
                );
            }
            for index in 0..16 {
                let mut bad = frame.clone();
                bad.view[index] = f32::NAN;
                assert!(check(&bad).is_err());
                let mut bad = frame.clone();
                bad.projection[index] = f32::INFINITY;
                assert!(check(&bad).is_err());
            }
            for index in [3, 7, 11, 15] {
                let mut bad = frame.clone();
                bad.view[index] = if index == 15 { 0. } else { 1. };
                assert!(check(&bad).is_err());
            }
            for projection in [false, true] {
                let mut bad = frame.clone();
                if projection {
                    bad.projection = [0.; 16]
                } else {
                    bad.view[0] = 0.;
                }
                assert!(check(&bad).is_err());
            }
            assert!(
                patch_background_bank(
                    &source[..BANK_BYTES - 1],
                    &frame,
                    extent,
                    &[0; 144],
                    &[0; 80],
                    &[0; 1568]
                )
                .is_err()
            );
            let mut sh = [0; 144];
            sh[..4].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(
                patch_background_bank(&source, &frame, extent, &sh, &[0; 80], &[0; 1568])
                    .is_err()
            );
            let mut day = [0; 80];
            day[..4].copy_from_slice(&f32::INFINITY.to_le_bytes());
            assert!(
                patch_background_bank(&source, &frame, extent, &[0; 144], &day, &[0; 1568])
                    .is_err()
            );
            let mut exposure = [0; 1568];
            exposure[1552..1556].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(
                patch_background_bank(&source, &frame, extent, &[0; 144], &[0; 80], &exposure)
                    .is_err()
            );
        }
        let mut nonzero = source;
        nonzero[16 * 1536 + 320] = 2;
        let f = AuthoredFrame {
            width: 1920,
            height: 1080,
            seconds: 0.,
            view: d2r_animation::identity(),
            projection: d2r_animation::identity(),
        };
        assert!(
            patch_background_bank(
                &nonzero,
                &f,
                BackgroundBankExtent::Native1080,
                &[0; 144],
                &[0; 80],
                &[0; 1568]
            )
            .is_err()
        );
        assert!(
            patch_source_banks(&nonzero, &f, &[0; 144], &[0; 80], &[0; 1568], false).is_ok()
        );
    }
    #[test]
    fn shared_bank_helper_keeps_packed_words_and_optional_unit_flag_separate() {
        let frame = AuthoredFrame {
            width: 1920,
            height: 1080,
            seconds: 1.9,
            view: d2r_animation::identity(),
            projection: d2r_animation::identity(),
        };
        let mut source = vec![0; BANK_BYTES];
        write_floats(&mut source, 0, &d2r_animation::identity()).unwrap();
        let packed = 20 * 1536 + 1000;
        source[packed..packed + 4].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
        let off = 16 * 1536 + 320;
        source[off..off + 4].copy_from_slice(&0x1000_0010u32.to_le_bytes());
        let disabled =
            patch_source_banks(&source, &frame, &[0; 144], &[0; 80], &[0; 1568], false)
                .unwrap();
        let enabled =
            patch_source_banks(&source, &frame, &[0; 144], &[0; 80], &[0; 1568], true)
                .unwrap();
        assert_eq!(&disabled[packed..packed + 4], &source[packed..packed + 4]);
        assert_eq!(&disabled[off..off + 4], &0x1000_0010u32.to_le_bytes());
        assert_eq!(&enabled[off..off + 4], &0x1000_0012u32.to_le_bytes());
        assert!(
            disabled
                .iter()
                .zip(&enabled)
                .enumerate()
                .all(|(i, (a, b))| a == b || i == off)
        );
    }
    #[test]
    fn shared_bank_helper_rejects_incomplete_and_nonfinite_consumed_inputs() {
        let frame = AuthoredFrame {
            width: 1920,
            height: 1080,
            seconds: 0.,
            view: d2r_animation::identity(),
            projection: d2r_animation::identity(),
        };
        let mut source = vec![0; BANK_BYTES];
        write_floats(&mut source, 0, &d2r_animation::identity()).unwrap();
        assert!(
            patch_source_banks(
                &source[..BANK_BYTES - 1],
                &frame,
                &[0; 144],
                &[0; 80],
                &[0; 1568],
                true
            )
            .is_err()
        );
        let mut sh = [0; 144];
        sh[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(
            patch_source_banks(&source, &frame, &sh, &[0; 80], &[0; 1568], true).is_err()
        );
        let mut exposure = [0; 1568];
        exposure[1552..1556].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(
            patch_source_banks(&source, &frame, &[0; 144], &[0; 80], &exposure, true)
                .is_err()
        );
        write_floats(&mut source, 0, &[0.; 16]).unwrap();
        assert!(
            patch_source_banks(&source, &frame, &[0; 144], &[0; 80], &[0; 1568], true)
                .is_err()
        );
    }
    #[test]
    fn map_extent_validation_accepts_arbitrary_aspects_and_rejects_out_of_bounds() {
        let base = AuthoredFrame {
            width: 1920,
            height: 1080,
            seconds: 0.,
            view: d2r_animation::identity(),
            projection: d2r_animation::identity(),
        };
        let mut source = vec![0; BANK_BYTES];
        write_floats(&mut source, 0, &d2r_animation::identity()).unwrap();
        for (width, height) in [
            (2560, 1600),
            (2560, 1369),
            (1366, 768),
            (1280, 960),
            (3440, 1440),
            (1920, 1080),
            (3840, 2160),
            (4096, 4096),
        ] {
            let f = AuthoredFrame { width, height, ..base.clone() };
            assert!(f.validate_map_extent().is_ok(), "expected {width}x{height} to be accepted");
            assert!(patch_map_bank45(&source, &f, &[0; 144], &[0; 80], &[0; 1568], false).is_ok());
            if (width, height) != (1920, 1080) {
                assert!(f.validate().is_err(), "diagnostic validate() must stay native1080");
            }
        }
        for (width, height) in [
            (0, 1080),
            (1920, 0),
            (0, 0),
            (5120, 1440),
            (5120, 2880),
            (4097, 1080),
            (1920, 4097),
        ] {
            let f = AuthoredFrame { width, height, ..base.clone() };
            assert!(f.validate_map_extent().is_err(), "expected {width}x{height} to be rejected");
        }
    }
}
